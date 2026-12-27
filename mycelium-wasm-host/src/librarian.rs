//! The **librarian** — a node fronting a durable artifact library for the cluster
//! (`docs/design/artifact-library.md` §2, §6). It does three things: **serves** the library's
//! blobs over the `artifact.fetch` RPC, **advertises** the `artifact/librarian` capability so
//! pullers can *discover* a holder through the capability ring (no hardcoded provider lists),
//! and **reconciles** the gossiped `installable/` catalogue to the library's manifest — the
//! library's source of truth.
//!
//! A librarian is a **role, not a daemon** (invariant L3): any node holding a durable
//! [`ArtifactSource`] can take it, several may front the same store, none is elected or special,
//! and no read ever *requires* one — peers that have pulled an artifact serve the same
//! content-verified bytes. Failover transfers nothing: a new librarian resumes against the same
//! store and manifest.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use mycelium::sig::KeyId;
use mycelium::{CapFilter, Capability, CapabilityReg, GossipAgent};

use crate::artifact::ArtifactSource;
use crate::catalog::{publish_installable, InstallableEntry, Manifest, ManifestError, INSTALLABLE_PREFIX};
use crate::mesh_source::serve_artifacts;

/// Capability namespace/name a librarian advertises. One advertisement per serving node — never
/// per artifact (per-hash ads would flood the capability namespace; misses cost one RPC and
/// `pull_artifact` handles them cleanly).
pub const LIBRARIAN_NS: &str = "artifact";
pub const LIBRARIAN_NAME: &str = "librarian";

/// The filter a puller resolves to discover librarian nodes — see
/// `MeshArtifactSource::resolving`.
pub fn librarian_filter() -> CapFilter {
    CapFilter::new(LIBRARIAN_NS, LIBRARIAN_NAME)
}

/// How often the librarian capability advertisement re-asserts.
const LIBRARIAN_ADVERTISE_INTERVAL: Duration = Duration::from_secs(5);

/// Configuration for [`spawn_librarian`].
///
/// `#[non_exhaustive]` since 3.0.0, so a setting added later breaks no caller: outside this crate, start from
/// `LibrarianConfig::new(manifest_path, publisher, sync_interval)` and assign what differs (`docs/guide/deprecations.md` §266).
#[non_exhaustive]
pub struct LibrarianConfig {
    /// Path to the library's manifest ([`Manifest`] line-hex format). Updating the manifest is
    /// the *library's* concern (CI adds a blob + a signed entry row); the librarian only reads.
    pub manifest_path: PathBuf,
    /// The id of the library's publisher key (`pair:<64 hex>` in a unit file). Catalogue reconciliation is
    /// **scoped to entries signed by this key**: the librarian publishes and tombstones only its
    /// own publisher's announcements — a library removal never clobbers another publisher's
    /// entry (design §2). Manifest rows signed by other keys are ignored.
    pub publisher: KeyId,
    /// Manifest poll / reconcile interval.
    pub sync_interval: Duration,
    /// Where the manifest is read from on each pass. `None` reads the file at `manifest_path`;
    /// `Some` reads from a store (an object-store library, D14 — the manifest lives at
    /// `<prefix>/manifest` beside the blobs, so nothing has to sync it down).
    pub manifest_source: Option<Arc<dyn ManifestSource>>,
}

impl LibrarianConfig {
    /// A librarian for `publisher`'s entries that reads the manifest file at `manifest_path` every `sync_interval`.
    pub fn new(manifest_path: impl Into<PathBuf>, publisher: KeyId, sync_interval: Duration) -> Self {
        Self { manifest_path: manifest_path.into(), publisher, sync_interval, manifest_source: None }
    }
}

/// Where a librarian reads its manifest from — a file by default, an object store when the
/// library lives in one. A source that cannot be read reports the error; the librarian then
/// skips the pass and keeps serving (detection, not prevention: the catalogue keeps its
/// last-good state until the source heals).
#[async_trait::async_trait]
pub trait ManifestSource: Send + Sync {
    async fn load_manifest(&self) -> Result<Manifest, ManifestError>;

    /// [`load_manifest`](Self::load_manifest), telling an **absent** manifest (`Ok(None)`) from an empty one.
    /// The librarian reconciles to an empty manifest — the library withdrew everything — but skips a pass on an
    /// absent one while the catalogue holds its rows (ER18, R13-02). The default cannot tell them apart and
    /// reports every manifest present; a source that can (the object store does) overrides it.
    async fn load_manifest_present(&self) -> Result<Option<Manifest>, ManifestError> {
        self.load_manifest().await.map(Some)
    }
}

/// A running librarian. Dropping it stops serving, retracts the capability advertisement, and
/// stops the manifest sync. Already-published catalogue entries persist (they are ordinary KV)
/// — the next librarian, on any node, resumes against the same store + manifest.
pub struct LibrarianHandle {
    _cap:  CapabilityReg,
    serve: tokio::task::JoinHandle<()>,
    sync:  tokio::task::JoinHandle<()>,
}

impl Drop for LibrarianHandle {
    fn drop(&mut self) {
        self.serve.abort();
        self.sync.abort();
    }
}

/// Take the librarian role: serve `source` to the cluster, advertise `artifact/librarian`, and
/// keep the gossiped catalogue reconciled to the manifest on `cfg.sync_interval`.
pub fn spawn_librarian(
    agent: Arc<GossipAgent>,
    source: Arc<dyn ArtifactSource + Send + Sync>,
    cfg: LibrarianConfig,
) -> LibrarianHandle {
    let serve = serve_artifacts(Arc::clone(&agent), source);
    let cap = agent.capabilities().advertise_capability(
        Capability::new(LIBRARIAN_NS, LIBRARIAN_NAME),
        LIBRARIAN_ADVERTISE_INTERVAL,
    );
    let sync = tokio::spawn(async move {
        loop {
            sync_once(&agent, &cfg).await;
            tokio::time::sleep(cfg.sync_interval).await;
        }
    });
    LibrarianHandle { _cap: cap, serve, sync }
}

/// One reconcile pass: **manifest → KV**, idempotent and self-healing. The "old" revision is the
/// *live KV view* filtered to this publisher's entries (not remembered state), so a restarted
/// librarian repairs anything that changed while it was down — removals are re-tombstoned, LWW
/// drift is re-published — with no state carried across restarts.
async fn sync_once(agent: &Arc<GossipAgent>, cfg: &LibrarianConfig) {
    let loaded = match &cfg.manifest_source {
        Some(src) => src.load_manifest_present().await,
        None => Manifest::load_present(&cfg.manifest_path),
    };
    let manifest = match loaded {
        Ok(Some(m)) => m,
        // ER18 (R13-02): an absent manifest is not a library that withdrew everything — a wrong path, an unmounted
        // volume, a store not yet written. While the catalogue holds this publisher's rows the pass is skipped and
        // counted: detection, not prevention; nothing is tombstoned on an absence. With no rows there is nothing to do.
        Ok(None) => {
            let held = agent.kv().scan_prefix(INSTALLABLE_PREFIX).into_iter()
                .filter_map(|(key, bytes)| InstallableEntry::stored_at(&key, &bytes))
                .filter(|e| e.signer_id() == Some(cfg.publisher))
                .count();
            if held > 0 {
                metrics::counter!("mycelium_artifact_librarian_manifest_absent_total").increment(1);
                tracing::warn!(path = ?cfg.manifest_path, held,
                    "librarian manifest absent while the catalogue holds this publisher's rows — skipping the pass, nothing tombstoned");
            }
            return;
        }
        Err(e) => {
            // Unreadable/corrupt manifest: skip the pass, keep serving. Detection, not
            // prevention — the catalogue keeps its last-good state until the manifest heals.
            tracing::warn!(%e, path = ?cfg.manifest_path,
                "librarian manifest unreadable — skipping reconcile pass");
            return;
        }
    };

    let kv = agent.kv();
    let ours = |e: &InstallableEntry| e.signer_id() == Some(cfg.publisher);

    // The cluster's current view of this publisher's announcements (undecodable entries —
    // unknown version/kind, foreign publishers — are simply not ours to manage).
    let in_kv: Vec<InstallableEntry> = kv
        .scan_prefix(INSTALLABLE_PREFIX)
        .into_iter()
        // At its own key only: a copy a member put elsewhere is not this publisher's line, and made every pass write again.
        .filter_map(|(key, bytes)| InstallableEntry::stored_at(&key, &bytes))
        .filter(ours)
        .collect();
    let in_manifest: Vec<InstallableEntry> =
        manifest.entries().iter().filter(|e| ours(e)).cloned().collect();

    let (publish, tombstone) =
        Manifest::diff(&Manifest::from_entries(in_kv), &Manifest::from_entries(in_manifest));
    for entry in &publish {
        publish_installable(&kv, entry);
    }
    for entry in &tombstone {
        let _ = kv.delete(entry.kv_key());
    }
    if !publish.is_empty() || !tombstone.is_empty() {
        metrics::counter!("mycelium_artifact_librarian_published_total")
            .increment(publish.len() as u64);
        metrics::counter!("mycelium_artifact_librarian_tombstoned_total")
            .increment(tombstone.len() as u64);
        tracing::info!(published = publish.len(), tombstoned = tombstone.len(),
            "librarian reconciled the catalogue to the manifest");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::artifact::FsLibrarySource;
    use crate::catalog::{InstallableCatalog, MANIFEST_FILE};
    use crate::mesh_source::MeshArtifactSource;
    use mycelium::PairKey;
    use mycelium::{Capability, NodeId};

    /// The bind-verified, process-unique allocator (#644's round-2 review: a bind-and-drop here raced the
    /// egress tests' port-0 binds).
    fn alloc_port() -> u16 {
        mycelium::test_util::alloc_port()
    }

    async fn agent(port: u16, bootstrap: Option<u16>) -> Arc<GossipAgent> {
        let id = NodeId::new("127.0.0.1", port).unwrap();
        let mut cfg = mycelium::GossipConfig::default();
        cfg.bind_port = port;
        cfg.bootstrap_peers = bootstrap
            .map(|b| vec![NodeId::new("127.0.0.1", b).unwrap()])
            .unwrap_or_default();
        // Anti-entropy rides the health tick; a cross-node test that reads a fresh KV
        // write needs a fast sweep (the rotation demo's lesson — default is 10 s).
        cfg.health_check_interval_secs = 2;
        let a = Arc::new(GossipAgent::new(id, cfg));
        a.start().await.expect("agent start");
        a
    }

    fn scratch_library(tag: &str) -> std::path::PathBuf {
        static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        std::env::temp_dir().join(format!(
            "mycelium-librarian-{tag}-{}-{}",
            std::process::id(),
            SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
        ))
    }

    #[tokio::test]
    async fn reconciles_manifest_to_catalogue_scoped_to_its_own_signer() {
        let a = agent(alloc_port(), None).await;
        let dir = scratch_library("reconcile");
        let lib = Arc::new(FsLibrarySource::open(&dir).unwrap());
        let manifest_path = dir.join(MANIFEST_FILE);

        let ours_key = PairKey::for_demo(21);
        let theirs_key = PairKey::for_demo(22);

        // Library holds one blob, announced by a signed manifest row.
        let id = lib.store(b"deployable bytes").unwrap();
        let entry = InstallableEntry::new(Capability::new("route", "optimize"), id)
            .signed_for_test(&ours_key);
        Manifest::from_entries(vec![entry.clone()]).save(&manifest_path).unwrap();

        // Another publisher's entry already lives in the catalogue — not ours to manage.
        let foreign = InstallableEntry::new(
            Capability::new("vision", "detect"),
            crate::ArtifactId::of(b"someone else's artifact"),
        )
        .signed_for_test(&theirs_key);
        assert!(publish_installable(&a.kv(), &foreign));

        let _librarian = spawn_librarian(
            Arc::clone(&a),
            Arc::clone(&lib) as Arc<_>,
            LibrarianConfig {
                manifest_path: manifest_path.clone(),
                publisher: ours_key.id(),
                sync_interval: Duration::from_millis(100),
                manifest_source: None,
            },
        );

        // The manifest row reaches the catalogue.
        let filter = CapFilter::new("route", "optimize");
        let mut published = false;
        for _ in 0..60 {
            if InstallableCatalog::from_kv(&a.kv()).resolve_best(&filter).is_some() {
                published = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert!(published, "manifest entry is published to the gossiped catalogue");

        // Remove it from the manifest → the librarian tombstones it…
        Manifest::new().save(&manifest_path).unwrap();
        let mut tombstoned = false;
        for _ in 0..60 {
            if InstallableCatalog::from_kv(&a.kv()).resolve_best(&filter).is_none() {
                tombstoned = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert!(tombstoned, "removed manifest entry is tombstoned from the catalogue");

        // …while the foreign publisher's entry is untouched (signature-scoped sync).
        let foreign_still = InstallableCatalog::from_kv(&a.kv())
            .resolve_best(&CapFilter::new("vision", "detect"))
            .is_some();
        assert!(foreign_still, "another publisher's entry survives our library's removal");

        a.shutdown().await;
        std::fs::remove_dir_all(&dir).ok();
    }

    /// ER18 (R13-02): **an absent manifest does not tombstone the publisher's catalogue.** The catalogue holds a
    /// row this librarian's key signed and the manifest file does not exist (a wrong path, an unmounted volume): the
    /// pass is skipped and counted, and the row stays. An *empty* manifest that exists still withdraws it — the
    /// control. Seen failing first: the absent file loaded as an empty manifest and the row was tombstoned.
    #[tokio::test]
    async fn an_absent_manifest_skips_the_pass_and_an_empty_one_withdraws() {
        let a = agent(alloc_port(), None).await;
        let dir = scratch_library("absent");
        std::fs::create_dir_all(&dir).unwrap();
        let key = PairKey::for_demo(31);
        let entry = InstallableEntry::new(Capability::new("route", "optimize"), crate::ArtifactId::of(b"held")).signed_for_test(&key);
        assert!(publish_installable(&a.kv(), &entry));
        let cfg = LibrarianConfig {
            manifest_path: dir.join(MANIFEST_FILE),
            publisher: key.id(),
            sync_interval: Duration::from_secs(60),
            manifest_source: None,
        };
        let held = |a: &GossipAgent| InstallableCatalog::from_kv(&a.kv()).resolve_best(&CapFilter::new("route", "optimize")).is_some();
        sync_once(&a, &cfg).await;
        assert!(held(&a), "an absent manifest tombstoned the publisher's catalogue");
        Manifest::new().save(&cfg.manifest_path).unwrap();
        sync_once(&a, &cfg).await;
        assert!(!held(&a), "the control: an empty manifest that exists withdraws the row");
        a.shutdown().await;
        std::fs::remove_dir_all(&dir).ok();
    }

    #[tokio::test]
    async fn a_puller_provisions_knowing_only_the_catalogue() {
        // The step-3 acceptance test: node B discovers the entry via the gossiped catalogue and
        // the *holder* via the librarian capability — no hardcoded provider node-ids anywhere.
        let a_port = alloc_port();
        let a = agent(a_port, None).await;
        let b = agent(alloc_port(), Some(a_port)).await;
        for _ in 0..80 {
            if !a.peers().is_empty() && !b.peers().is_empty() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }

        let dir = scratch_library("resolve");
        let lib = Arc::new(FsLibrarySource::open(&dir).unwrap());
        let manifest_path = dir.join(MANIFEST_FILE);
        let key = PairKey::for_demo(23);

        let id = lib.store(b"library-served artifact").unwrap();
        let entry =
            InstallableEntry::new(Capability::new("route", "optimize"), id).signed_for_test(&key);
        Manifest::from_entries(vec![entry]).save(&manifest_path).unwrap();

        let _librarian = spawn_librarian(
            Arc::clone(&a),
            Arc::clone(&lib) as Arc<_>,
            LibrarianConfig {
                manifest_path,
                publisher: key.id(),
                sync_interval: Duration::from_millis(100),
                manifest_source: None,
            },
        );

        // B: discover the entry via the catalogue (gossiped KV — arrives on the anti-entropy
        // sweep, so the poll window must cover at least one tick).
        let filter = CapFilter::new("route", "optimize");
        let mut found = None;
        for _ in 0..160 {
            if let Some(e) = InstallableCatalog::from_kv(&b.kv()).resolve_best(&filter) {
                found = Some(e.clone());
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        let entry = found.expect("B discovers the entry through the gossiped catalogue");
        assert!(entry.verify_provenance(&[key.id()]));

        // B: discover the holder via the librarian capability and pull — verified on arrival.
        let mesh = MeshArtifactSource::resolving(
            Arc::clone(&b),
            librarian_filter(),
            Duration::from_secs(2),
        );
        let mut pulled = false;
        for _ in 0..40 {
            if mesh.prefetch(&entry.artifact).await {
                pulled = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert!(pulled, "B pulls from a librarian it discovered — no hardcoded provider");
        assert_eq!(mesh.fetch(&entry.artifact).as_deref(), Some(&b"library-served artifact"[..]));

        a.shutdown().await;
        b.shutdown().await;
        std::fs::remove_dir_all(&dir).ok();
    }

    /// A member's copy of this publisher's line, at a key that is not the line's, makes the librarian write nothing. A line that is
    /// withdrawn, and one the manifest holds.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_copy_at_another_key_makes_the_librarian_write_nothing() {
        let a = agent(alloc_port(), None).await;
        let dir = scratch_library("copy-key");
        std::fs::create_dir_all(&dir).unwrap();
        let key = PairKey::for_demo(31);
        let mk = |n: &str| InstallableEntry::new(Capability::new("route", n), crate::ArtifactId::of(n.as_bytes())).signed_for_test(&key);
        let (kept, withdrawn) = (mk("kept"), mk("withdrawn"));
        Manifest::from_entries(vec![kept.clone()]).save(&dir.join(MANIFEST_FILE)).unwrap();
        let cfg = LibrarianConfig { manifest_path: dir.join(MANIFEST_FILE), publisher: key.id(), sync_interval: Duration::from_secs(60), manifest_source: None };
        sync_once(&a, &cfg).await;
        let mut spoilt = kept.clone();
        spoilt.signature[100] ^= 1;
        for copy in [withdrawn, spoilt] {
            let own = copy.kv_key();
            assert!(a.kv().set("installable/zz/other/key", copy.encode()));
            // Counts every write in the subtree, as it is applied.
            let wrote = a.kv().subscribe_prefix("installable/route/");
            let before = *wrote.borrow();
            sync_once(&a, &cfg).await;
            sync_once(&a, &cfg).await;
            assert_eq!(*wrote.borrow(), before, "a pass wrote for a copy of {own}");
            assert_eq!(a.kv().get(&own).map(|b| b.to_vec()), (copy.artifact == kept.artifact).then(|| kept.encode()));
            assert_eq!(InstallableCatalog::from_kv(&a.kv()).entries(), std::slice::from_ref(&kept));
        }
        a.shutdown().await;
    }
}
