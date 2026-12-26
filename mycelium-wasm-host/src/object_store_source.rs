//! The **object-store adapter** — S3, GCS and local, through one crate
//! (`docs/plans/design-time-tooling.md` §11, D11–D14; phases S2/S3).
//!
//! [`ObjectStoreFetcher`] wraps an `object_store` store selected by URL — `s3://bucket/prefix`,
//! `gs://bucket/prefix`, `file:///dir`, or an `https://` URL that `object_store` reads as S3 (a host
//! ending `amazonaws.com` or `r2.cloudflarestorage.com`) — and implements both
//! [`BlobFetcher`] (whole-object, bounded by the in-memory bound) and [`RangedBlobFetcher`]
//! (`head` for the size, `get_range` for a piece), so a large artifact stages to disk through
//! [`DiskStagedSource`](crate::DiskStagedSource) in pieces exactly as it does from HTTP.
//!
//! **Credentials are the node's cloud identity** (D13): the builders read the environment —
//! `AWS_ACCESS_KEY_ID`/`AWS_SECRET_ACCESS_KEY` or an instance/task role, `GOOGLE_SERVICE_ACCOUNT`
//! or the metadata server, `AWS_ENDPOINT` + `AWS_ALLOW_HTTP=true` for an S3-compatible store
//! such as MinIO — never a unit file, a description or a manifest. Every request is gated by the
//! node's [`EgressPolicy`] on **the endpoint the store dials** — derived from the URL and the same
//! option keys `object_store` reads ([`dial_hosts`]) — **before** a client is built. It used to
//! be gated on the store URL, whose host for `s3://bucket/…` is the bucket name, not a host anyone
//! dials (realignment repairs R3b). An endpoint this adapter does not model (S3 Express) is
//! refused under a non-empty allow-list rather than guessed at.
//!
//! **Built with `object_store`'s `aws` and `gcp` features only** (ER22, decision D8): an Azure URL
//! (`az://…`, or `https://` on a `*.core.windows.net` host) and a plain HTTPS store (`https://` on any
//! other host) are refused when the store is opened, by `object_store`'s *feature not enabled*. Blobs on
//! a plain HTTP(S) server are read with [`HttpLibrarySource`](crate::HttpLibrarySource) instead, which
//! is not this adapter and does not publish.
//!
//! **Not covered:** the credential traffic of the node's cloud identity (the instance-metadata
//! address, STS), and redirects inside `object_store`'s own HTTP client, which this adapter does not
//! build.
//!
//! **The manifest lives in the store too** (D14): `<prefix>/manifest`, the same line-hex text a
//! library directory carries, so a librarian fronting a remote store reads it from the store
//! ([`ManifestSource`]) and `mycelium-artifact publish --library s3://…` writes blob and manifest
//! through the same adapter.

use std::sync::Arc;

use bytes::Bytes;
use mycelium::EgressPolicy;
use object_store::path::Path as StorePath;
use object_store::{parse_url_opts, DynObjectStore, Error as StoreError, ObjectStoreExt, PutPayload};

use crate::artifact::ArtifactId;
use crate::catalog::{Manifest, ManifestError, MANIFEST_FILE};
use crate::http_source::{BlobFetcher, RangedBlobFetcher, DEFAULT_MAX_IN_MEMORY_BYTES};
use crate::librarian::ManifestSource;

/// A content-addressed library in an object store: blobs at `<prefix>/<hex>`, the manifest at
/// `<prefix>/manifest`.
pub struct ObjectStoreFetcher {
    store:     Arc<DynObjectStore>,
    prefix:    StorePath,
    url:       String,
    egress:    EgressPolicy,
    /// The hosts the store dials ([`dial_hosts`]), each checked against `egress` on every request.
    endpoints: Vec<String>,
    max_bytes: u64,
}

/// The hosts an `object_store` store opened from `url` with `options` will dial — the egress gate's
/// subject (realignment repairs R3b). The options are the same key/value pairs `parse_url_opts`
/// receives, lower-cased the way it matches them.
///
/// - `file://`, `memory://`: none.
/// - `s3://`, `s3a://`: `aws_endpoint_url_s3`, else `aws_endpoint_url` / `aws_endpoint` /
///   `endpoint_url` / `endpoint`, else `s3.<region>.amazonaws.com` (`<bucket>.s3.<region>…` with
///   virtual-hosted addressing), the region from `aws_region` / `region` / `aws_default_region` /
///   `default_region`, default `us-east-1`. S3 Express is refused: its endpoint is not modelled.
/// - `gs://`: `google_base_url` / `base_url`, else `storage.googleapis.com`.
/// - `http(s)://`: the URL's host, **and** any endpoint option present, since the builder applies
///   the options after the URL.
/// - Azure and anything else: refused, naming the scheme. (An Azure store cannot be opened in any case:
///   the crate is built without `object_store`'s `azure` feature, ER22.)
pub fn dial_hosts(url: &reqwest::Url, options: impl IntoIterator<Item = (String, String)>) -> Result<Vec<String>, String> {
    let o: std::collections::HashMap<String, String> =
        options.into_iter().map(|(k, v)| (k.to_ascii_lowercase(), v)).collect();
    let get = |keys: &[&str]| keys.iter().find_map(|k| o.get(*k).cloned());
    let host_of = |v: &str| -> Result<String, String> {
        mycelium::config::host_of_url(v).ok_or_else(|| format!("the endpoint {v:?} names no host"))
    };
    const S3_ENDPOINT: &[&str] = &["aws_endpoint_url", "aws_endpoint", "endpoint_url", "endpoint"];
    match url.scheme() {
        "file" | "memory" => Ok(Vec::new()),
        "s3" | "s3a" => {
            if let Some(e) = get(&["aws_endpoint_url_s3"]).or_else(|| get(S3_ENDPOINT)) {
                return Ok(vec![host_of(&e)?]);
            }
            if get(&["aws_s3_express", "s3_express"]).is_some_and(|v| v.eq_ignore_ascii_case("true")) {
                return Err("an S3 Express endpoint is not modelled by this adapter".into());
            }
            let region = get(&["aws_region", "region", "aws_default_region", "default_region"])
                .unwrap_or_else(|| "us-east-1".into());
            let virtual_hosted = get(&["aws_virtual_hosted_style_request", "virtual_hosted_style_request"])
                .is_some_and(|v| v.eq_ignore_ascii_case("true"));
            let bucket = url.host_str().unwrap_or_default();
            Ok(vec![if virtual_hosted {
                format!("{bucket}.s3.{region}.amazonaws.com")
            } else {
                format!("s3.{region}.amazonaws.com")
            }])
        }
        "gs" => Ok(vec![match get(&["google_base_url", "base_url"]) {
            Some(b) => host_of(&b)?,
            None => "storage.googleapis.com".into(),
        }]),
        "http" | "https" => {
            let mut hosts = vec![url.host_str().ok_or("the store URL names no host")?.to_string()];
            for e in [get(&["aws_endpoint_url_s3"]), get(S3_ENDPOINT), get(&["google_base_url", "base_url"]), get(&["azure_storage_endpoint", "azure_endpoint"])]
                .into_iter()
                .flatten()
            {
                let h = host_of(&e)?;
                if !hosts.contains(&h) {
                    hosts.push(h);
                }
            }
            Ok(hosts)
        }
        other => Err(format!("the endpoint of a {other}:// store is not modelled by this adapter")),
    }
}

impl std::fmt::Debug for ObjectStoreFetcher {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ObjectStoreFetcher").field("url", &self.url).finish()
    }
}

fn store_err(what: &str, e: StoreError) -> String {
    format!("{what}: {e}")
}

impl ObjectStoreFetcher {
    /// Open the store `url` names, with the builder options taken from the process environment.
    /// Refused **before** a client is built when `egress` does not permit the URL.
    pub fn from_url(url: &str, egress: EgressPolicy) -> Result<Self, String> {
        let parsed = reqwest::Url::parse(url).map_err(|e| format!("{url}: {e}"))?;
        // Gate on the endpoint the store dials, not the URL (R3b). With an empty allow-list nothing
        // is gated, as before; with one, an endpoint that cannot be derived is refused.
        let endpoints = if egress.allow_hosts.is_empty() {
            Vec::new()
        } else {
            dial_hosts(&parsed, std::env::vars()).map_err(|why| format!("egress policy cannot gate {url}: {why}"))?
        };
        if let Some(denied) = endpoints.iter().find(|h| !egress.permits_host(h)) {
            return Err(format!("egress policy denies {url}: the store dials {denied}"));
        }
        let (store, prefix) = parse_url_opts(&parsed, std::env::vars()).map_err(|e| format!("{url}: {e}"))?;
        Ok(Self { store: Arc::from(store), prefix, url: url.to_string(), egress, endpoints, max_bytes: DEFAULT_MAX_IN_MEMORY_BYTES })
    }

    /// The most bytes [`fetch_remote`](BlobFetcher::fetch_remote) will hold for one artifact.
    pub fn with_max_bytes(mut self, max_bytes: u64) -> Self {
        self.max_bytes = max_bytes.max(1);
        self
    }

    /// The URL this store was opened from.
    pub fn url(&self) -> &str {
        &self.url
    }

    fn gate(&self) -> Result<(), String> {
        match self.endpoints.iter().find(|h| !self.egress.permits_host(h)) {
            None => Ok(()),
            Some(h) => Err(format!("egress policy denies {}: the store dials {h}", self.url)),
        }
    }

    fn location(&self, id: &ArtifactId) -> StorePath {
        self.prefix.clone().join(id.to_hex())
    }

    fn manifest_location(&self) -> StorePath {
        self.prefix.clone().join(MANIFEST_FILE)
    }

    /// Store `bytes` content-addressed; returns their id. Idempotent: the same bytes land at the
    /// same key.
    pub async fn put_blob(&self, bytes: Bytes) -> Result<ArtifactId, String> {
        self.gate()?;
        let id = ArtifactId::of(&bytes);
        self.store
            .put(&self.location(&id), PutPayload::from(bytes))
            .await
            .map_err(|e| store_err("put", e))?;
        Ok(id)
    }

    /// The manifest at `<prefix>/manifest`; absent = an empty manifest (a new library).
    pub async fn read_manifest(&self) -> Result<Manifest, ManifestError> {
        Ok(self.read_manifest_present().await?.unwrap_or_default())
    }

    /// [`read_manifest`](Self::read_manifest), with an absent manifest as `None` (ER18: the librarian skips a
    /// pass on an absent manifest rather than tombstone its catalogue).
    pub async fn read_manifest_present(&self) -> Result<Option<Manifest>, ManifestError> {
        self.gate().map_err(|e| ManifestError::Io(std::io::Error::other(e)))?;
        match self.store.get(&self.manifest_location()).await {
            Ok(r) => {
                let bytes = r.bytes().await.map_err(|e| ManifestError::Io(std::io::Error::other(e.to_string())))?;
                Manifest::parse(&String::from_utf8_lossy(&bytes)).map(Some)
            }
            Err(StoreError::NotFound { .. }) => Ok(None),
            Err(e) => Err(ManifestError::Io(std::io::Error::other(e.to_string()))),
        }
    }

    /// Write the manifest to `<prefix>/manifest` (an object put is atomic on every backend).
    pub async fn write_manifest(&self, manifest: &Manifest) -> Result<(), String> {
        self.gate()?;
        self.store
            .put(&self.manifest_location(), PutPayload::from(Bytes::from(manifest.render())))
            .await
            .map_err(|e| store_err("put manifest", e))?;
        Ok(())
    }

    /// Hash an object by streaming it in `chunk` pieces — never materialised — and compare with
    /// its address. `Ok(None)` for a miss.
    pub async fn hash_matches(&self, id: &ArtifactId, chunk: u64) -> Result<Option<bool>, String> {
        use sha2::{Digest, Sha256};
        let Some(total) = self.size(id).await? else { return Ok(None) };
        let mut h = Sha256::new();
        let mut off = 0u64;
        while off < total {
            let want = chunk.max(1).min(total - off);
            let Some(piece) = self.fetch_range(id, off, want).await? else { return Ok(None) };
            if piece.is_empty() {
                return Err(format!("empty range at {off}/{total}"));
            }
            h.update(&piece);
            off += piece.len() as u64;
        }
        let actual = ArtifactId::from_hex(&format!("{:x}", h.finalize())).map_err(|e| e.to_string())?;
        Ok(Some(actual == *id))
    }
}

#[async_trait::async_trait]
impl BlobFetcher for ObjectStoreFetcher {
    /// Whole-object read, bounded: the size is checked first and a larger object is refused by
    /// name — it belongs to the ranged path.
    async fn fetch_remote(&self, id: &ArtifactId) -> Result<Option<Bytes>, String> {
        self.gate()?;
        let Some(size) = self.size(id).await? else { return Ok(None) };
        if size > self.max_bytes {
            return Err(format!(
                "{}: object is {size} B, past the in-memory bound of {} B — stage it to disk",
                id, self.max_bytes
            ));
        }
        match self.store.get(&self.location(id)).await {
            Ok(r) => Ok(Some(r.bytes().await.map_err(|e| store_err("read", e))?)),
            Err(StoreError::NotFound { .. }) => Ok(None),
            Err(e) => Err(store_err("get", e)),
        }
    }
}

#[async_trait::async_trait]
impl RangedBlobFetcher for ObjectStoreFetcher {
    async fn size(&self, id: &ArtifactId) -> Result<Option<u64>, String> {
        self.gate()?;
        match self.store.head(&self.location(id)).await {
            Ok(meta) => Ok(Some(meta.size)),
            Err(StoreError::NotFound { .. }) => Ok(None),
            Err(e) => Err(store_err("head", e)),
        }
    }

    async fn fetch_range(&self, id: &ArtifactId, offset: u64, len: u64) -> Result<Option<Bytes>, String> {
        self.gate()?;
        if len == 0 {
            return Ok(Some(Bytes::new()));
        }
        match self.store.get_range(&self.location(id), offset..offset + len).await {
            Ok(b) => Ok(Some(b)),
            Err(StoreError::NotFound { .. }) => Ok(None),
            Err(e) => Err(store_err("get_range", e)),
        }
    }
}

#[async_trait::async_trait]
impl ManifestSource for ObjectStoreFetcher {
    async fn load_manifest(&self) -> Result<Manifest, ManifestError> {
        self.read_manifest().await
    }

    async fn load_manifest_present(&self) -> Result<Option<Manifest>, ManifestError> {
        self.read_manifest_present().await
    }
}

// ── the artifact tool over a store ───────────────────────────────────────────────────────────

/// `mycelium-artifact publish` against a store URL: read the description and its bytes, put the
/// blob, build and sign the entry, upsert it into the store's manifest.
pub async fn publish_to_store(
    description: &std::path::Path,
    fetcher: &ObjectStoreFetcher,
    key: &ed25519_dalek::SigningKey,
) -> Result<crate::tools::PublishOutcome, String> {
    let (d, bytes) = crate::tools::read_description_and_bytes(description)?;
    let artifact = fetcher.put_blob(Bytes::from(bytes.clone())).await?;
    let entry = crate::tools::build_entry(&d, &bytes, artifact, key)?;
    let mut manifest = fetcher.read_manifest().await.map_err(|e| format!("manifest: {e}"))?;
    // ER21: a republish of the same signed content keeps a reviewer's verified acceptance.
    manifest.upsert_republished(entry.clone());
    fetcher.write_manifest(&manifest).await?;
    Ok(crate::tools::PublishOutcome {
        artifact,
        provides: entry.provides,
        kind: entry.kind,
        size_bytes: bytes.len() as u64,
        signer: format!("ed25519:{}", key.verifying_key().to_bytes().iter().map(|b| format!("{b:02x}")).collect::<String>()),
        proposed: d.proposed,
    })
}

/// [`crate::tools::accept`] against a store: read the manifest, accept the one entry `selector`
/// names, write the manifest back (whole-object last-write-wins, like publish).
pub async fn accept_in_store(
    fetcher: &ObjectStoreFetcher,
    selector: &str,
    reviewer: &ed25519_dalek::SigningKey,
) -> Result<crate::tools::AcceptOutcome, String> {
    let mut m = fetcher.read_manifest().await.map_err(|e| format!("manifest: {e}"))?;
    let entry = crate::tools::select_entry(&m, selector)?.clone();
    if entry.acceptance.is_some() {
        return Err(format!("{}/{} ({}) is already accepted", entry.provides.namespace, entry.provides.name, &entry.artifact.to_hex()[..12]));
    }
    let accepted = entry.accepted_by(reviewer)?;
    let hex = |b: &[u8]| b.iter().map(|b| format!("{b:02x}")).collect::<String>();
    let out = crate::tools::AcceptOutcome {
        artifact: accepted.artifact,
        provides: accepted.provides.clone(),
        signer: format!("ed25519:{}", hex(&accepted.signer)),
        reviewer: format!("ed25519:{}", hex(&reviewer.verifying_key().to_bytes())),
    };
    m.upsert(accepted);
    fetcher.write_manifest(&m).await?;
    Ok(out)
}

/// The store's manifest, refused by name when absent: a prefix with no manifest holds no library to list or verify
/// (#862's review, S1/N2 — a mistyped prefix read as a library of zero lines, exit 0). The directory form's words.
async fn present_manifest(fetcher: &ObjectStoreFetcher) -> Result<Manifest, String> {
    fetcher
        .read_manifest_present()
        .await
        .map_err(|e| format!("manifest: {e}"))?
        .ok_or_else(|| format!("{}: no manifest here — not a library (publish into it first)", fetcher.url()))
}

/// `mycelium-artifact list` against a store URL. A store with no manifest is refused.
pub async fn list_store(fetcher: &ObjectStoreFetcher) -> Result<String, String> {
    let m = present_manifest(fetcher).await?;
    Ok(m.entries().iter().map(crate::tools::render_entry).collect::<Vec<_>>().join("\n"))
}

/// `mycelium-artifact verify` against a store URL: provenance, presence, and a streamed hash. A store with no
/// manifest is refused, not reported as zero lines. It reads no node's publisher bindings: [`verify_store_against_unit`]
/// does.
pub async fn verify_store(
    fetcher: &ObjectStoreFetcher,
    trusted: &[[u8; 32]],
    reviewers: &[[u8; 32]],
) -> Result<crate::tools::VerifyReport, String> {
    verify_store_lines(fetcher, trusted, reviewers, None).await
}

/// [`verify_store`] against one node's unit (#1081), as [`crate::tools::verify_against_unit`] is for a directory.
pub async fn verify_store_against_unit(
    fetcher: &ObjectStoreFetcher,
    unit: &crate::tools::UnitTrust,
) -> Result<crate::tools::VerifyReport, String> {
    verify_store_lines(fetcher, &[], &[], Some(unit)).await
}

async fn verify_store_lines(
    fetcher: &ObjectStoreFetcher,
    trusted: &[[u8; 32]],
    reviewers: &[[u8; 32]],
    unit: Option<&crate::tools::UnitTrust>,
) -> Result<crate::tools::VerifyReport, String> {
    let m = present_manifest(fetcher).await?;
    let mut r = crate::tools::VerifyReport::default();
    for (i, e) in m.entries().iter().enumerate() {
        r.checked += 1;
        let who = format!("line {} ({}/{}, {})", i + 1, e.provides.namespace, e.provides.name, &e.artifact.to_hex()[..12]);
        r.problems.extend(crate::tools::line_problems(e, trusted, reviewers, unit).into_iter().map(|p| format!("{who}: {p}")));
        match fetcher.hash_matches(&e.artifact, crate::http_source::DEFAULT_RANGE_CHUNK_BYTES).await? {
            None => r.problems.push(format!("{who}: bytes are not in the store")),
            Some(false) => r.problems.push(format!("{who}: bytes in the store do not hash to their address")),
            Some(true) => {}
        }
    }
    Ok(r)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http_source::DiskStagedSource;
    use crate::tools::signing_key_from_hex;

    fn scratch(tag: &str) -> std::path::PathBuf {
        static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let d = std::env::temp_dir().join(format!(
            "mycelium-objstore-{tag}-{}-{}",
            std::process::id(),
            SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn file_url(dir: &std::path::Path) -> String {
        format!("file://{}", dir.display())
    }

    /// The store URLs from the environment — `MYCELIUM_S3_TEST_URL=s3://bucket/prefix` (S2; CI
    /// runs an S3-compatible store, Adobe's S3Mock) and `MYCELIUM_GCS_TEST_URL=gs://bucket/prefix`
    /// (S3; CI runs `fake-gcs-server`, reached through `GOOGLE_BASE_URL` with a static
    /// `GOOGLE_BEARER_TOKEN` the emulator ignores — the put path fetches a credential regardless of
    /// `skip_signature` in `object_store` 0.14), each with the builders' credentials beside it. With neither
    /// set, the local `file://` store stands in and the test says so: the adapter is exercised, the
    /// cloud is not. An emulator proves the code path; only a real bucket proves the cloud (S4).
    fn test_store_urls(dir: &std::path::Path) -> Vec<(String, bool)> {
        let mut urls = Vec::new();
        for var in ["MYCELIUM_S3_TEST_URL", "MYCELIUM_GCS_TEST_URL"] {
            if let Ok(u) = std::env::var(var)
                && !u.is_empty()
            {
                urls.push((u, true));
            }
        }
        if urls.is_empty() {
            eprintln!("MYCELIUM_S3_TEST_URL and MYCELIUM_GCS_TEST_URL unset — exercising the adapter over file://, not a bucket");
            urls.push((file_url(dir), false));
        }
        urls
    }

    const DESCRIPTION: &str = "kind = \"blob\"\nbytes = \"weights.bin\"\n[provides]\nns = \"llm\"\nname = \"weights\"\n[requires]\ndisk_bytes = 3145728\nmem_bytes = 0\n";

    /// Zero-gaps Z1 (D1): **a stem reads an object store.** The library is in the store (blob and
    /// manifest, published through the adapter); a librarian stem reads the manifest from the store
    /// and publishes the catalogue; a hosting stem whose source is the store URL stages the blob by
    /// ranged pull and installs it — no library directory, no mesh pull. Written before
    /// `StemSource::Store` existed and seen failing to compile. Runs against every configured store
    /// URL (S3Mock in CI), `file://` otherwise.
    #[cfg(feature = "stem")]
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_store_backed_stem_installs_from_the_bucket() {
        use crate::{spawn_librarian, LibrarianConfig, Stem, StemOptions, StemSource};
        use mycelium::{GossipAgent, NodeCapabilityConfig, NodeId};
        use std::time::Duration;

        fn alloc_port() -> u16 { mycelium::test_util::alloc_port() }
        async fn agent(port: u16, bootstrap: Option<u16>) -> Arc<GossipAgent> {
            let mut cfg = mycelium::GossipConfig::default();
            cfg.bind_port = port;
            cfg.bootstrap_peers = bootstrap.map(|b| vec![NodeId::new("127.0.0.1", b).unwrap()]).unwrap_or_default();
            let a = Arc::new(GossipAgent::new(NodeId::new("127.0.0.1", port).unwrap(), cfg));
            a.start().await.expect("agent start");
            a
        }

        for (i, (url, is_bucket)) in test_store_urls(&scratch("z1-urls").join("store")).into_iter().enumerate() {
            let dir = scratch(&format!("z1-{i}"));
            // A prefix of this test's own: the sibling S2 test publishes to the configured prefix in
            // parallel, and two upserts of one manifest key race (read-modify-write) — a lost entry
            // here looked like a stem that never installed (CI, 2026-10-03).
            let url = if url.starts_with("file://") { file_url(&dir.join("store")) } else { format!("{}/z1-{}", url.trim_end_matches('/'), std::process::id()) };
            // Publish a blob (kind blob, data/pack) through the adapter — library and manifest in the store.
            let bytes: Vec<u8> = (0..2u64 * 1024 * 1024).map(|i| (i.wrapping_mul(7) ^ (i >> 3)) as u8).collect();
            std::fs::write(dir.join("pack.bin"), &bytes).unwrap();
            std::fs::write(dir.join("pack.toml"), "kind = \"blob\"\nbytes = \"pack.bin\"\n[provides]\nns = \"data\"\nname = \"pack\"\n[requires]\ndisk_bytes = 4194304\nmem_bytes = 0\n").unwrap();
            let key = signing_key_from_hex(&format!("{:02x}", 0x61 + i as u8).repeat(32)).unwrap();
            let store = ObjectStoreFetcher::from_url(&url, EgressPolicy::default()).unwrap();
            let out = publish_to_store(&dir.join("pack.toml"), &store, &key).await.unwrap();
            assert_eq!(out.artifact, ArtifactId::of(&bytes));

            // A librarian stem over the store: the manifest from the store, bytes served from what it stages.
            let seed = agent(alloc_port(), None).await;
            let lib_stage = DiskStagedSource::open(Arc::new(ObjectStoreFetcher::from_url(&url, EgressPolicy::default()).unwrap()), dir.join("lib-stage")).unwrap();
            let _librarian = spawn_librarian(
                Arc::clone(&seed),
                Arc::new(lib_stage) as Arc<_>,
                LibrarianConfig {
                    manifest_path: dir.join("unused"),
                    publisher: key.verifying_key().to_bytes(),
                    sync_interval: Duration::from_millis(200),
                    manifest_source: Some(Arc::new(ObjectStoreFetcher::from_url(&url, EgressPolicy::default()).unwrap())),
                },
            );

            // A hosting stem whose source IS the store.
            let publisher_hex: String = key.verifying_key().to_bytes().iter().map(|b| format!("{b:02x}")).collect();
            let place = dir.join("placed");
            let units = NodeCapabilityConfig::from_toml_str(&format!(
                "principal=\"stem\"\n[hosts]\nkinds=[\"blob\"]\ntrusted_publishers=[\"ed25519:{publisher_hex}\"]\npublisher_namespaces={{\"ed25519:{publisher_hex}\"=[\"data\"]}}\nplacement_root=\"{}\"\n[[presence]]\nns=\"data\"\nname=\"pack\"\nmin_providers=1\n",
                place.display()
            )).unwrap();
            let node = agent(alloc_port(), Some(seed.node_id().to_socket_addr().port())).await;
            let opts = StemOptions {
                source: StemSource::Store { url: url.clone() },
                tick: Duration::from_millis(300),
                self_elect_p: 1.0,
                declare_interval: Duration::from_secs(2),
                reprobe_every: Duration::from_millis(500),
                trace: None,
                stage_dir: Some(dir.join("stem-stage")),
                max_stage_bytes: crate::DEFAULT_MAX_STAGE_BYTES,
            };
            let stem = Stem::start(Arc::clone(&node), &units, opts).unwrap();
            let mut hosted = false;
            for _ in 0..600 {
                if stem.hosted_count() == 1 { hosted = true; break; }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
            assert!(hosted, "the stem installs data/pack from the store at {url}");
            assert!(dir.join("stem-stage").join(out.artifact.to_hex()).exists(), "the blob was staged from the store, verified");
            stem.stop().await;
            node.shutdown().await;
            seed.shutdown().await;
            if is_bucket { eprintln!("a store-backed stem installed from {url}"); }
        }
    }

    /// S2's exit gate, and S3's over a second store: publish through the adapter, read the
    /// manifest back from the store, stage the blob by ranged pull to disk, verify provenance and
    /// the streamed hash — once per configured store URL.
    #[tokio::test]
    async fn publish_stage_and_verify_through_the_store() {
        for (i, (url, is_bucket)) in test_store_urls(&scratch("s2-urls").join("store")).into_iter().enumerate() {
            publish_stage_and_verify_over(&url, is_bucket, &format!("s2-{i}")).await;
        }
    }

    async fn publish_stage_and_verify_over(url: &str, is_bucket: bool, tag: &str) {
        let dir = scratch(tag);
        let url = if url.starts_with("file://") { file_url(&dir.join("store")) } else { url.to_string() };
        let url = url.as_str();
        // 3 MiB of generated bytes, larger than the 1 MiB in-memory bound set below.
        let bytes: Vec<u8> = (0..3u64 * 1024 * 1024).map(|i| (i.wrapping_mul(31) ^ (i >> 5)) as u8).collect();
        std::fs::write(dir.join("weights.bin"), &bytes).unwrap();
        std::fs::write(dir.join("weights.toml"), DESCRIPTION).unwrap();
        let key = signing_key_from_hex(&"a5".repeat(32)).unwrap();

        let fetcher = ObjectStoreFetcher::from_url(url, EgressPolicy::default()).unwrap().with_max_bytes(1 << 20);
        let out = publish_to_store(&dir.join("weights.toml"), &fetcher, &key).await.unwrap();
        assert_eq!(out.artifact, ArtifactId::of(&bytes));

        // The manifest is in the store, and a second fetcher over the same URL reads it.
        let again = ObjectStoreFetcher::from_url(url, EgressPolicy::default()).unwrap();
        let m = again.read_manifest().await.unwrap();
        assert_eq!(m.entries().len(), 1);
        assert!(list_store(&again).await.unwrap().contains("llm"));

        // Whole-object is refused past the bound by name; ranged staging works.
        let err = fetcher.fetch_remote(&out.artifact).await.unwrap_err();
        assert!(err.contains("past the in-memory bound"), "{err}");
        let stage = DiskStagedSource::open(Arc::new(fetcher), dir.join("stage")).unwrap().with_chunk_bytes(1 << 20);
        assert!(stage.stage_artifact(&out.artifact).await, "the blob stages by ranged pull");
        assert_eq!(std::fs::read(dir.join("stage").join(out.artifact.to_hex())).unwrap(), bytes);

        // verify: provenance and a streamed hash, over the store.
        let r = verify_store(&again, &[key.verifying_key().to_bytes()], &[]).await.unwrap();
        assert!(r.problems.is_empty(), "{:?}", r.problems);
        let other = signing_key_from_hex(&"5a".repeat(32)).unwrap().verifying_key().to_bytes();
        let r = verify_store(&again, &[other], &[]).await.unwrap();
        assert_eq!(r.problems.len(), 1, "{:?}", r.problems);

        // #1081: against a unit binding the publisher to another namespace, the store's line is named
        // `namespace_not_bound`; bound to `llm`, it is ok. Seen failing first with the binding branch planted out.
        let named = format!("ed25519:{}", key.verifying_key().to_bytes().iter().map(|b| format!("{b:02x}")).collect::<String>());
        let unit = |pattern: &str| {
            crate::tools::UnitTrust::from_unit_str(&format!(
                "[hosts]\nkinds = [\"blob\"]\ntrusted_publishers = [\"{named}\"]\n[hosts.publisher_namespaces]\n\"{named}\" = [\"{pattern}\"]\n"
            ))
            .unwrap()
        };
        let r = verify_store_against_unit(&again, &unit("text")).await.unwrap();
        assert_eq!(r.problems.len(), 1, "{:?}", r.problems);
        assert!(r.problems[0].contains("namespace_not_bound"), "{}", r.problems[0]);
        let r = verify_store_against_unit(&again, &unit("llm")).await.unwrap();
        assert!(r.problems.is_empty(), "{:?}", r.problems);

        // A miss is a miss.
        assert_eq!(again.size(&ArtifactId::of(b"nobody")).await.unwrap(), None);
        assert_eq!(again.fetch_remote(&ArtifactId::of(b"nobody")).await.unwrap(), None);

        if is_bucket {
            eprintln!("the store adapter exercised against {url}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// **Realignment repairs R3b (the review's F03, object-store row).** The gate checked the store
    /// URL, and for `s3://bucket/…` the URL's host is the *bucket name* — not a host anyone dials.
    /// A bucket named like an allowed host passed, and the client then connected to
    /// `s3.<region>.amazonaws.com` (or `AWS_ENDPOINT`), which the list never named. Now the gate is
    /// on the endpoint the store dials.
    #[test]
    fn a_bucket_named_like_an_allowed_host_does_not_open_a_store_on_another_endpoint() {
        let mut gated = EgressPolicy::default();
        gated.allow_hosts = vec!["library.allowed.example".into()];
        let r = ObjectStoreFetcher::from_url("s3://library.allowed.example/prefix", gated);
        let err = r.expect_err("the bucket name is not the endpoint, so the store must be refused");
        assert!(err.contains("egress"), "{err}");
    }

    /// The endpoint each store dials, as the adapter derives it — the same option keys
    /// `object_store` reads, lower-cased the way `parse_url_opts` lower-cases them.
    #[test]
    fn the_dialled_endpoint_is_derived_per_store() {
        let u = |s: &str| reqwest::Url::parse(s).unwrap();
        let o = |kv: &[(&str, &str)]| kv.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect::<Vec<_>>();
        assert_eq!(dial_hosts(&u("s3://b/p"), o(&[])).unwrap(), vec!["s3.us-east-1.amazonaws.com"]);
        assert_eq!(dial_hosts(&u("s3://b/p"), o(&[("AWS_REGION", "eu-west-2")])).unwrap(), vec!["s3.eu-west-2.amazonaws.com"]);
        assert_eq!(
            dial_hosts(&u("s3://b/p"), o(&[("AWS_REGION", "eu-west-2"), ("AWS_VIRTUAL_HOSTED_STYLE_REQUEST", "true")])).unwrap(),
            vec!["b.s3.eu-west-2.amazonaws.com"]
        );
        assert_eq!(dial_hosts(&u("s3://b/p"), o(&[("AWS_ENDPOINT", "http://minio.internal:9000")])).unwrap(), vec!["minio.internal"]);
        assert_eq!(
            dial_hosts(&u("s3://b/p"), o(&[("AWS_ENDPOINT", "http://a.internal"), ("AWS_ENDPOINT_URL_S3", "http://s3.internal")])).unwrap(),
            vec!["s3.internal"],
            "the S3-specific endpoint wins, as it does in the builder"
        );
        assert!(dial_hosts(&u("s3://b/p"), o(&[("AWS_S3_EXPRESS", "true")])).is_err(), "an endpoint this adapter does not model is refused");
        assert_eq!(dial_hosts(&u("gs://b/p"), o(&[])).unwrap(), vec!["storage.googleapis.com"]);
        assert_eq!(dial_hosts(&u("gs://b/p"), o(&[("GOOGLE_BASE_URL", "https://gcs.internal")])).unwrap(), vec!["gcs.internal"]);
        assert_eq!(dial_hosts(&u("https://store.example/p"), o(&[])).unwrap(), vec!["store.example"]);
        assert!(dial_hosts(&u("az://acct/c"), o(&[])).is_err(), "Azure is not modelled, so it is refused under a list");
        assert!(dial_hosts(&u("file:///tmp/lib"), o(&[])).unwrap().is_empty(), "a local store dials nothing");
    }

    /// ER22 (D8): the stores the tools no longer advertise are refused when opened, with no allow-list
    /// in the way — a pin on the build's `object_store` features (`aws`, `gcp`), so a change to them
    /// changes this test and the documents in the open. An `https://` URL on an S3 host still opens.
    #[test]
    fn azure_and_plain_https_stores_are_refused_when_opened() {
        let open = |url: &str| ObjectStoreFetcher::from_url(url, { let mut egress = EgressPolicy::default(); egress.allow_hosts = Vec::new(); egress });
        for url in ["az://account/container", "https://acct.blob.core.windows.net/c/p", "https://store.example/prefix"] {
            let err = open(url).expect_err(url);
            assert!(err.contains("not enabled"), "{url}: {err}");
        }
        assert!(open("https://s3.eu-west-2.amazonaws.com/bucket/prefix").is_ok(), "an S3 host is read as S3");
    }

    #[test]
    fn the_egress_gate_refuses_a_store_host_before_any_client_is_built() {
        let mut gated = EgressPolicy::default();
        gated.allow_hosts = vec!["library.allowed.example".into()];
        let err = ObjectStoreFetcher::from_url("s3://some-bucket/prefix", gated).unwrap_err();
        assert!(err.contains("egress policy denies"), "{err}");
    }

    /// `verify` and `list` against a store URL that holds no manifest — a mistyped prefix — are refused by name,
    /// as the directory form is (#862's review, S1 and N2): they read `verified 0 manifest line(s): ok` and an empty
    /// list, exit 0. Seen failing first: both returned `Ok`.
    #[tokio::test]
    async fn object_store_source_verify_and_list_refuse_a_store_with_no_manifest() {
        let dir = scratch("no-manifest");
        let store = ObjectStoreFetcher::from_url(&file_url(&dir), EgressPolicy::default()).unwrap();
        let e = verify_store(&store, &[], &[]).await.expect_err("no manifest is no library to verify");
        assert!(e.contains("no manifest"), "{e}");
        let e = list_store(&store).await.expect_err("no manifest is no library to list");
        assert!(e.contains("no manifest"), "{e}");
    }
}
