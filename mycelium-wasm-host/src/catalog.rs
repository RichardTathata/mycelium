//! M15 — **the selection step**: resolve a requirement against a catalog of *installable*
//! artifacts and pick which to pull, rather than pulling by hard-coded name (the OBR-resolver
//! role OSGi has and the live `resolve` does not — it matches against the *running* set).
//!
//! ## One hop, not a constraint solver (design contract)
//!
//! This resolves only **install-time artifact selection**: which artifact's *declared-provide*
//! satisfies a requirement. It deliberately does **not** compute a transitive install closure —
//! *service/capability* dependencies (skill A calls skill B) are **runtime-mesh-resolved** by the
//! live resolver, re-resolved on every relevant change, never frozen into a deployment set. A
//! component imports the mesh (see the WIT world), so anything that is a *call* bottoms out at the
//! mesh, not here. Going deeper would link-time-bind what the mesh already resolves at call time.
//! This is the architecture declining OSGi's NP-hard part because the mesh dissolved it.
//!
//! The match itself is the **same `CapFilter::matches`** the live resolver uses — pointed at the
//! `Capability` an artifact *would* provide once installed, instead of a live `cap/` entry.

use mycelium::{CapFilter, Capability, KvHandle};

use crate::artifact::{ArtifactId, ArtifactKind};

/// KV prefix owned by the cluster-wide installable catalog: `installable/{ns}/{name}/{artifact-hex}`.
/// Entries are gossiped like any KV value, so any node can publish an installable artifact and every
/// provisioner can build its catalog from the cluster view.
pub const INSTALLABLE_PREFIX: &str = "installable/";

/// Format version of the [`InstallableEntry`] encoding. A decoder rejects versions it does not
/// know (an entry from the future is invisible, and counted by the caller — detection, not
/// prevention). Clean-slate v1 per `docs/design/artifact-library.md` §4.1 — the catalogue had no
/// field deployments when the kind axis landed, so there is no pre-version format to accept.
pub const ENTRY_FORMAT_VERSION: u8 = 1;

/// Format version of an entry that carries D20's fields — `proposed` and a reviewer's
/// acceptance. An entry with neither still encodes as v1, byte for byte, so nothing already
/// published changes; a v1 decoder does not see a v2 entry (invisible, counted), which is the
/// safe direction — an un-upgraded provisioner cannot load a proposed entry for real.
pub const ENTRY_FORMAT_VERSION_V2: u8 = 2;

/// A reviewer's co-signature on a proposed entry (plan D20): the award's shape — a record naming
/// the party, verifiable against that party's key, over the publisher's signed content. A name
/// without a signature is a claim; a signature under a key the host does not list is a stranger's.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Acceptance {
    pub reviewer:  [u8; 32],
    pub signature: [u8; 64],
}

/// Publisher-declared **resource requirements** for hosting an artifact — what installing it
/// actually consumes on a node, as opposed to the *ranking hints* (`size_bytes` is transfer
/// cost). `0` = undeclared (no check). A node's provisioner refuses to self-elect for an entry
/// whose requirements exceed its headroom (`docs/design/artifact-library.md` §4.4); only the
/// publisher knows these numbers (a 4 GB quantised model can want 5 GB+ of RAM activated), so
/// they travel in the entry — **inside the provenance signature**: a requirement is an
/// install-safety claim, and a tampered one (mem lowered to 0) would make trusting nodes OOM
/// themselves.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ResourceRequirements {
    /// Bytes of disk the placed artifact occupies at the runtime's placement root.
    pub disk_bytes: u64,
    /// Bytes of memory hosting the artifact consumes once live (instance / activated model).
    pub mem_bytes:  u64,
}

/// One installable artifact in the catalog: the [`Capability`] it would provide once installed,
/// the [`ArtifactKind`] that selects *how* a node installs it, plus the content address
/// ([`ArtifactId`]) to pull. The declared-provide is a full `Capability` so the live resolver's
/// `CapFilter::matches` works unchanged against not-yet-installed artifacts.
// `Capability` is `PartialEq` but not `Eq`, so neither is this.
#[derive(Clone, Debug, PartialEq)]
pub struct InstallableEntry {
    /// What this artifact would advertise once installed (the resolver-matchable declared-provide).
    pub provides:          Capability,
    /// How a node installs it: instantiate (`WasmComponent`) vs place-and-probe (`Blob`).
    pub kind:              ArtifactKind,
    /// Content address of the artifact bytes to pull (hand to `WasmHost::provision`).
    pub artifact:          ArtifactId,
    /// Optional ranking hints (0 = unknown): bytes to pull, estimated install seconds.
    pub size_bytes:        u64,
    pub est_install_secs:  u64,
    /// Publisher-declared hosting requirements (0 = undeclared). Signed — see
    /// [`ResourceRequirements`].
    pub requires:          ResourceRequirements,
    /// Optional **provenance**: an Ed25519 signature by a publisher over the *entry* — version,
    /// kind, content address, and declared-provide (see the private `provenance_message`). Empty = unsigned.
    /// The content hash gives *integrity* (the bytes are what the catalog named); this gives
    /// *provenance* (a trusted publisher vouched for these bytes **as** this capability and kind —
    /// a signed artifact cannot be re-labeled under a different capability or kind and still
    /// verify). Cost hints stay outside the signature: they are ranking hints, not security claims.
    pub signer:            Vec<u8>, // 32-byte verifying key, or empty
    pub signature:         Vec<u8>, // 64-byte signature over provenance_message(), or empty
    /// D20: published as a *proposal* — loadable only into a shadow lane until a reviewer
    /// accepts it. Inside the publisher's signature (a proposal cannot be promoted by flipping a
    /// byte); the whole entry then encodes as v2.
    pub proposed:          bool,
    /// D20: the reviewer's acceptance, if any — outside the publisher's signature, over it.
    pub acceptance:        Option<Acceptance>,
}

impl InstallableEntry {
    /// A catalog entry for `provides`, pulled from `artifact`. Defaults to
    /// [`ArtifactKind::WasmComponent`]; see [`with_kind`](Self::with_kind).
    pub fn new(provides: Capability, artifact: ArtifactId) -> Self {
        Self {
            provides,
            kind: ArtifactKind::WasmComponent,
            artifact,
            size_bytes: 0,
            est_install_secs: 0,
            requires: ResourceRequirements::default(),
            signer: Vec::new(),
            signature: Vec::new(),
            proposed: false,
            acceptance: None,
        }
    }

    /// D20: mark the entry as a proposal (an agent-published entry that must be accepted before
    /// it loads for real). Call **before** [`signed_by`](Self::signed_by) — it is inside the
    /// signature.
    pub fn as_proposed(mut self) -> Self {
        self.proposed = true;
        self
    }

    /// Set the artifact kind (install dispatch — `docs/design/artifact-library.md` §4).
    pub fn with_kind(mut self, kind: ArtifactKind) -> Self {
        self.kind = kind;
        self
    }

    /// Attach ranking hints used by [`InstallableCatalog::resolve_best`].
    pub fn with_cost(mut self, size_bytes: u64, est_install_secs: u64) -> Self {
        self.size_bytes = size_bytes;
        self.est_install_secs = est_install_secs;
        self
    }

    /// Declare hosting requirements (disk at the placement root, memory once live). Call
    /// **before** [`signed_by`](Self::signed_by) — requirements are inside the signature.
    pub fn with_requirements(mut self, disk_bytes: u64, mem_bytes: u64) -> Self {
        self.requires = ResourceRequirements { disk_bytes, mem_bytes };
        self
    }

    /// The domain-separated message provenance signs: binds the signature to the whole entry —
    /// format version, kind, content address, **hosting requirements**, and declared-provide
    /// capability. Signing only the content address would let anyone re-publish a trusted
    /// publisher's artifact under a different capability or kind with provenance still
    /// verifying; leaving requirements unsigned would let a tampered entry (mem lowered to 0)
    /// make trusting nodes install something that OOMs them. Cost *hints* stay outside — they
    /// are ranking inputs, not safety claims.
    fn provenance_message(&self) -> Vec<u8> {
        let cap = self.provides.encode();
        let mut m = Vec::with_capacity(33 + 2 + 32 + 16 + cap.len());
        // A proposal signs under its own domain, so a proposed entry and an accepted one with
        // the same content never share a signature; an accepted entry's message is the v1
        // message, byte for byte.
        m.extend_from_slice(if self.proposed { b"mycelium-installable-proposed-v1".as_slice() } else { b"mycelium-installable-v1" });
        m.push(ENTRY_FORMAT_VERSION);
        m.push(self.kind.as_u8());
        m.extend_from_slice(self.artifact.as_bytes());
        m.extend_from_slice(&self.requires.disk_bytes.to_le_bytes());
        m.extend_from_slice(&self.requires.mem_bytes.to_le_bytes());
        m.extend_from_slice(&cap);
        m
    }

    /// Sign the entry with `signing_key`, attaching publisher provenance. A provisioner
    /// configured with the matching verifying key (see `Provisioner::require_provenance`) then only
    /// installs artifacts a trusted publisher vouched for. Call **after** `with_kind` /
    /// `with_requirements` — the signature covers the kind, requirements, and declared-provide
    /// (not the cost hints).
    pub fn signed_by(mut self, signing_key: &ed25519_dalek::SigningKey) -> Self {
        use ed25519_dalek::Signer;
        let sig = signing_key.sign(&self.provenance_message());
        self.signer = signing_key.verifying_key().to_bytes().to_vec();
        self.signature = sig.to_bytes().to_vec();
        self
    }

    /// Verify provenance: the entry is signed, the signer is in `trusted`, and the signature is a
    /// valid Ed25519 signature over the entry's provenance message (the private `provenance_message`). An unsigned
    /// entry is **not** trusted; neither is a signed entry whose kind, artifact, or
    /// declared-provide was altered after signing.
    pub fn verify_provenance(&self, trusted: &[[u8; 32]]) -> bool {
        use ed25519_dalek::{Signature, Verifier, VerifyingKey};
        let (Ok(signer), Ok(sig_bytes)) =
            (<[u8; 32]>::try_from(self.signer.as_slice()), <[u8; 64]>::try_from(self.signature.as_slice()))
        else {
            return false;
        };
        if !trusted.contains(&signer) {
            return false;
        }
        let Ok(vk) = VerifyingKey::from_bytes(&signer) else { return false };
        vk.verify(&self.provenance_message(), &Signature::from_bytes(&sig_bytes)).is_ok()
    }

    /// The domain-separated message a reviewer's acceptance signs (D20): the publisher's signed
    /// content **and** the publisher's signature, so an acceptance names one specific proposal
    /// under one specific publisher key and nothing else.
    fn acceptance_message(&self) -> Vec<u8> {
        let mut m = b"mycelium-installable-accept-v1".to_vec();
        m.extend_from_slice(&self.provenance_message());
        m.extend_from_slice(&self.signature);
        m
    }

    /// D20: a reviewer accepts a proposed, signed entry with `reviewer_key`. Refused by name when
    /// the entry is not a proposal (nothing to accept) or carries no publisher signature (an
    /// acceptance over an unsigned proposal would vouch for bytes nobody claimed).
    pub fn accepted_by(mut self, reviewer_key: &ed25519_dalek::SigningKey) -> Result<Self, String> {
        use ed25519_dalek::Signer;
        if !self.proposed {
            return Err("not a proposal: an entry the publisher did not mark proposed needs no acceptance".into());
        }
        if self.signature.len() != 64 || self.signer.len() != 32 {
            return Err("unsigned proposal: an acceptance signs over the publisher's signature, and there is none".into());
        }
        let sig = reviewer_key.sign(&self.acceptance_message());
        self.acceptance = Some(Acceptance { reviewer: reviewer_key.verifying_key().to_bytes(), signature: sig.to_bytes() });
        Ok(self)
    }

    /// D20: is the acceptance genuine — present, by a reviewer in `reviewers`, and a valid
    /// signature over this proposal under its publisher's signature? A forged acceptance (a
    /// stranger's key, or a reviewer's name without their signature) is `false`.
    pub fn verify_acceptance(&self, reviewers: &[[u8; 32]]) -> bool {
        use ed25519_dalek::{Signature, Verifier, VerifyingKey};
        let Some(a) = &self.acceptance else { return false };
        if !self.proposed || !reviewers.contains(&a.reviewer) {
            return false;
        }
        let Ok(vk) = VerifyingKey::from_bytes(&a.reviewer) else { return false };
        vk.verify(&self.acceptance_message(), &Signature::from_bytes(&a.signature)).is_ok()
    }

    /// D20: may a provisioner load this entry for real (advertise it under its own name and take
    /// demand)? An entry that is not a proposal always may; a proposal only once a listed
    /// reviewer's acceptance verifies. A proposal that is not loadable may still be loaded into a
    /// **shadow lane** (`Provisioner`), which takes no demand.
    pub fn is_loadable(&self, reviewers: &[[u8; 32]]) -> bool {
        !self.proposed || self.verify_acceptance(reviewers)
    }

    /// Serialize for gossip: `[1B version][1B kind][32B artifact][8B size][8B est]
    /// [8B req_disk][8B req_mem][1B signed][32B signer + 64B sig if signed]` then, for v2 only,
    /// `[1B proposed][1B accepted][32B reviewer + 64B sig if accepted]`, then `[Capability
    /// bytes]`. An entry with neither D20 field set encodes as v1 (byte-identical to before).
    /// Built on the public `Capability::encode` (no internal codec).
    pub fn encode(&self) -> Vec<u8> {
        let cap = self.provides.encode();
        let signed = self.signer.len() == 32 && self.signature.len() == 64;
        let v2 = self.proposed || self.acceptance.is_some();
        let mut out = Vec::with_capacity(67 + if signed { 96 } else { 0 } + if v2 { 98 } else { 0 } + cap.len());
        out.push(if v2 { ENTRY_FORMAT_VERSION_V2 } else { ENTRY_FORMAT_VERSION });
        out.push(self.kind.as_u8());
        out.extend_from_slice(self.artifact.as_bytes());
        out.extend_from_slice(&self.size_bytes.to_le_bytes());
        out.extend_from_slice(&self.est_install_secs.to_le_bytes());
        out.extend_from_slice(&self.requires.disk_bytes.to_le_bytes());
        out.extend_from_slice(&self.requires.mem_bytes.to_le_bytes());
        out.push(signed as u8);
        if signed {
            out.extend_from_slice(&self.signer);
            out.extend_from_slice(&self.signature);
        }
        if v2 {
            out.push(self.proposed as u8);
            match &self.acceptance {
                Some(a) => {
                    out.push(1);
                    out.extend_from_slice(&a.reviewer);
                    out.extend_from_slice(&a.signature);
                }
                None => out.push(0),
            }
        }
        out.extend_from_slice(&cap);
        out
    }

    /// Inverse of [`encode`](Self::encode). `None` for an unknown format version or kind byte —
    /// a node never guesses at an entry it cannot fully name (the caller counts the rejection).
    pub fn decode(bytes: &[u8]) -> Option<Self> {
        if bytes.len() < 67 || !(bytes[0] == ENTRY_FORMAT_VERSION || bytes[0] == ENTRY_FORMAT_VERSION_V2) {
            return None;
        }
        let v2 = bytes[0] == ENTRY_FORMAT_VERSION_V2;
        let kind = ArtifactKind::from_u8(bytes[1])?;
        let mut id = [0u8; 32];
        id.copy_from_slice(&bytes[2..34]);
        let size_bytes = u64::from_le_bytes(bytes[34..42].try_into().ok()?);
        let est_install_secs = u64::from_le_bytes(bytes[42..50].try_into().ok()?);
        let requires = ResourceRequirements {
            disk_bytes: u64::from_le_bytes(bytes[50..58].try_into().ok()?),
            mem_bytes:  u64::from_le_bytes(bytes[58..66].try_into().ok()?),
        };
        let signed = bytes[66] == 1;
        let mut off = 67;
        let (signer, signature) = if signed {
            if bytes.len() < off + 96 {
                return None;
            }
            let signer = bytes[off..off + 32].to_vec();
            let signature = bytes[off + 32..off + 96].to_vec();
            off += 96;
            (signer, signature)
        } else {
            (Vec::new(), Vec::new())
        };
        let (proposed, acceptance) = if v2 {
            if bytes.len() < off + 2 {
                return None;
            }
            let proposed = match bytes[off] {
                0 => false,
                1 => true,
                _ => return None,
            };
            let accepted = match bytes[off + 1] {
                0 => false,
                1 => true,
                _ => return None,
            };
            off += 2;
            let acceptance = if accepted {
                if bytes.len() < off + 96 {
                    return None;
                }
                let mut reviewer = [0u8; 32];
                reviewer.copy_from_slice(&bytes[off..off + 32]);
                let mut signature = [0u8; 64];
                signature.copy_from_slice(&bytes[off + 32..off + 96]);
                off += 96;
                Some(Acceptance { reviewer, signature })
            } else {
                None
            };
            (proposed, acceptance)
        } else {
            (false, None)
        };
        let provides = Capability::decode(&bytes[off..])?;
        Some(Self {
            provides,
            kind,
            artifact: ArtifactId::from_bytes(id),
            size_bytes,
            est_install_secs,
            requires,
            signer,
            signature,
            proposed,
            acceptance,
        })
    }

    /// The KV key this entry is published under (`installable/{ns}/{name}/{artifact-hex}`).
    pub fn kv_key(&self) -> String {
        format!(
            "{INSTALLABLE_PREFIX}{}/{}/{}",
            self.provides.namespace,
            self.provides.name,
            self.artifact.to_hex()
        )
    }
}

/// Publish an installable artifact to the cluster-wide catalog (gossiped KV). Any node may do this;
/// every provisioner that builds its catalog via [`InstallableCatalog::from_kv`] then sees it.
pub fn publish_installable(kv: &KvHandle, entry: &InstallableEntry) -> bool {
    kv.set(entry.kv_key(), entry.encode())
}

/// Conventional filename of a library's manifest inside its blob directory. Not 64-hex, so
/// `FsLibrarySource::list` never mistakes it for a blob.
pub const MANIFEST_FILE: &str = "manifest";

/// The library's own catalogue file — what makes a blob directory **self-describing**
/// (`docs/design/artifact-library.md` §2). One [`InstallableEntry`] per line, lowercase hex of
/// the canonical [`InstallableEntry::encode`] — signatures included, because entries are signed
/// when *added to the library* (by CI holding the publisher key), so librarian nodes serve
/// pre-signed entries and never hold signing keys.
///
/// The manifest is the **library's source of truth**; the gossiped `installable/` catalogue is
/// the *cluster's view* of it. A librarian keeps the view current by diffing manifest revisions
/// ([`Manifest::diff`]) — publishing added entries, tombstoning removed ones — scoped to its own
/// publisher's entries, so a library removal never clobbers another publisher's announcement.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Manifest {
    entries: Vec<InstallableEntry>,
}

impl Manifest {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn from_entries(entries: Vec<InstallableEntry>) -> Self {
        Self { entries }
    }

    pub fn entries(&self) -> &[InstallableEntry] {
        &self.entries
    }

    pub fn add(&mut self, entry: InstallableEntry) {
        self.entries.push(entry);
    }

    /// Render to the line-hex format (one encoded entry per line).
    pub fn render(&self) -> String {
        let mut out = String::new();
        for e in &self.entries {
            for b in e.encode() {
                use std::fmt::Write;
                let _ = write!(out, "{b:02x}");
            }
            out.push('\n');
        }
        out
    }

    /// Parse the line-hex format. A malformed line is an **error**, not a skip — the manifest is
    /// the library's source of truth, and silent corruption is exactly what must be detected.
    pub fn parse(text: &str) -> Result<Self, ManifestError> {
        let mut entries = Vec::new();
        for (lineno, line) in text.lines().enumerate() {
            let line = line.trim();
            if line.is_empty() {
                continue;
            }
            let bytes = hex_line(line).ok_or(ManifestError::BadLine(lineno + 1))?;
            let entry =
                InstallableEntry::decode(&bytes).ok_or(ManifestError::BadLine(lineno + 1))?;
            entries.push(entry);
        }
        Ok(Self { entries })
    }

    /// Load from `path`. A missing file is an empty manifest (a new library); a malformed one is
    /// an error.
    pub fn load(path: &std::path::Path) -> Result<Self, ManifestError> {
        Ok(Self::load_present(path)?.unwrap_or_default())
    }

    /// [`load`](Self::load), telling a missing file (`None`) from an empty one — what a librarian needs,
    /// since an absent manifest is not a library that withdrew everything (ER18, R13-02).
    pub fn load_present(path: &std::path::Path) -> Result<Option<Self>, ManifestError> {
        match std::fs::read_to_string(path) {
            Ok(text) => Self::parse(&text).map(Some),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(ManifestError::Io(e)),
        }
    }

    /// Save to `path`, complete-or-absent (temp write + rename — a concurrent reader never
    /// observes a torn manifest).
    pub fn save(&self, path: &std::path::Path) -> Result<(), ManifestError> {
        let dir = path.parent().unwrap_or_else(|| std::path::Path::new("."));
        static TMP_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let tmp = dir.join(format!(
            ".tmp-manifest-{}-{}",
            std::process::id(),
            TMP_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
        ));
        std::fs::write(&tmp, self.render()).map_err(ManifestError::Io)?;
        std::fs::rename(&tmp, path).map_err(ManifestError::Io)
    }

    /// The CI **publish step**: load the manifest at `path` (missing = new library), add
    /// `entry` — replacing any existing row with the same KV key (`{ns}/{name}/{artifact-hex}`)
    /// — and save it back (torn-read-safe). Together with `FsLibrarySource::store` this is the
    /// whole publish operation; a running librarian picks the change up on its next reconcile
    /// pass. Single-publisher discipline: concurrent publishers race the load-modify-save
    /// (whole-file last-write-wins) — serialize publish jobs per library.
    pub fn append_entry(
        path: &std::path::Path,
        entry: InstallableEntry,
    ) -> Result<(), ManifestError> {
        let mut m = Self::load(path)?;
        m.upsert(entry);
        m.save(path)
    }

    /// Add `entry`, replacing any existing row with the same KV key — the in-memory half of
    /// [`append_entry`](Self::append_entry), for a manifest that lives somewhere other than a file
    /// (an object store, S2).
    pub fn upsert(&mut self, entry: InstallableEntry) {
        let key = entry.kv_key();
        if let Some(existing) = self.entries.iter_mut().find(|e| e.kv_key() == key) {
            *existing = entry;
        } else {
            self.entries.push(entry);
        }
    }

    /// [`upsert`](Self::upsert) for a **republish** (ER21, R19 publish retry): when the row this entry replaces
    /// carries a reviewer's acceptance and the new entry is the same signed content byte for byte, the acceptance is
    /// carried onto it — after it is verified again over the new entry — so re-running a publish does not undo a
    /// review. Any other change drops the acceptance, as it must: the reviewer accepted other content. Returns the
    /// reviewer whose acceptance was kept.
    pub fn upsert_republished(&mut self, entry: InstallableEntry) -> Option<[u8; 32]> {
        let key = entry.kv_key();
        let carried = match self.entries.iter().find(|e| e.kv_key() == key) {
            Some(old) if entry.acceptance.is_none() => old.acceptance.as_ref().and_then(|a| {
                let mut bare = old.clone();
                bare.acceptance = None;
                if bare.encode() != entry.encode() {
                    return None;
                }
                let mut carried = entry.clone();
                carried.acceptance = Some(a.clone());
                carried.verify_acceptance(&[a.reviewer]).then_some(carried)
            }),
            _ => None,
        };
        let kept = carried.as_ref().and_then(|c| c.acceptance.as_ref().map(|a| a.reviewer));
        // A republished row moves to the end, so the manifest's last row of a capability is the one published last —
        // what `verify --descriptions` reads as the newest, a rollback (v1, v2, v1 again) included (ER21, review round 1).
        self.entries.retain(|e| e.kv_key() != key);
        self.entries.push(carried.unwrap_or(entry));
        kept
    }

    /// Diff two manifest revisions into the librarian's sync actions:
    /// `(to_publish, to_tombstone)`. An entry is *published* when its KV key is new **or** its
    /// encoded value changed (LWW republish overwrites in place); *tombstoned* when its key
    /// disappeared. Keys are [`InstallableEntry::kv_key`]. A key `new` carries on more than one line is
    /// read as its **last** line, as the KV keeps the last write (ER18, R13-05): until ER18 every line was
    /// published, the KV kept the last, and the next pass saw the first differ and published again, every pass.
    pub fn diff(old: &Manifest, new: &Manifest) -> (Vec<InstallableEntry>, Vec<InstallableEntry>) {
        use std::collections::HashMap;
        let old_by_key: HashMap<String, &InstallableEntry> =
            old.entries.iter().map(|e| (e.kv_key(), e)).collect();
        let mut new_by_key: HashMap<String, &InstallableEntry> = HashMap::new();
        let mut new_order: Vec<String> = Vec::new();
        for e in &new.entries {
            if new_by_key.insert(e.kv_key(), e).is_none() {
                new_order.push(e.kv_key());
            }
        }
        let new_keys: std::collections::HashSet<&String> = new_by_key.keys().collect();

        let to_publish = new_order
            .iter()
            .map(|k| new_by_key[k])
            .filter(|e| old_by_key.get(&e.kv_key()).is_none_or(|o| o.encode() != e.encode()))
            .cloned()
            .collect();
        let to_tombstone = old
            .entries
            .iter()
            .filter(|e| !new_keys.contains(&e.kv_key()))
            .cloned()
            .collect();
        (to_publish, to_tombstone)
    }
}

/// Why a [`Manifest`] failed to load or save.
#[derive(Debug)]
pub enum ManifestError {
    /// Line `n` (1-indexed) is not a hex-encoded, decodable [`InstallableEntry`].
    BadLine(usize),
    Io(std::io::Error),
}

impl std::fmt::Display for ManifestError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::BadLine(n) => write!(f, "manifest line {n} is not a valid installable entry"),
            Self::Io(e) => write!(f, "manifest io error: {e}"),
        }
    }
}

impl std::error::Error for ManifestError {}

/// Decode one even-length lowercase/uppercase hex line, whitespace at either end ignored.
///
/// The one hex-line decoder in this crate (post-360 row J, 2026-10-12): `gateway.rs` carried its
/// own copy that trimmed, while this one did not — [`Manifest::parse`] trims each line before
/// calling it, so both callers always saw trimmed input, and the two agreed by accident of their
/// callers rather than by definition. Trimming lives here now; interior whitespace is still a
/// malformed line.
pub(crate) fn hex_line(s: &str) -> Option<Vec<u8>> {
    let s = s.trim();
    if !s.len().is_multiple_of(2) {
        return None;
    }
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(s.len() / 2);
    for i in (0..b.len()).step_by(2) {
        let hi = hex_nibble(b[i])?;
        let lo = hex_nibble(b[i + 1])?;
        out.push((hi << 4) | lo);
    }
    Some(out)
}

fn hex_nibble(c: u8) -> Option<u8> {
    match c {
        b'0'..=b'9' => Some(c - b'0'),
        b'a'..=b'f' => Some(c - b'a' + 10),
        b'A'..=b'F' => Some(c - b'A' + 10),
        _ => None,
    }
}

/// A catalog of installable artifacts to resolve requirements against.
///
/// v0 is an in-memory set (an embedder populates it, or it is built from the cluster's gossiped
/// `installable` entries — that population path is the integration follow-up). The resolver logic
/// is identical regardless of how the catalog was filled.
/// The suffix the shadow lane serves a proposal under (`provisioner::shadow_name`, D20).
pub const SHADOW_SUFFIX: &str = ".shadow";

/// Does `name` end with the shadow lane's suffix (ER4-F2)? Such a name is reserved: a catalogue line providing `x.shadow`
/// would hold the name a proposal of `x` is served under, so the two would block each other. Refused at
/// [`InstallableCatalog::from_kv`] and by `provision_round`.
pub fn names_the_shadow_lane(name: &str) -> bool {
    name.ends_with(SHADOW_SUFFIX)
}

/// Is `namespace` one the shadow lane keeps its state in (SR6)? A proposal of `ns/x` in the shadow lane reads and writes
/// `comp/{node}/{ns}.shadow/…` and emits under `comp/{ns}.shadow/…` (`provisioner::shadow_namespace`), so a catalogue line
/// providing a capability in `{ns}.shadow` would share the shadow's subtree and signal family. Such a namespace is
/// reserved as the name suffix is: refused at [`InstallableCatalog::from_kv`] and by `provision_round`.
pub fn in_a_shadow_namespace(namespace: &str) -> bool {
    namespace.ends_with(SHADOW_SUFFIX)
}

#[derive(Default, Clone)]
pub struct InstallableCatalog {
    entries: Vec<InstallableEntry>,
}

impl InstallableCatalog {
    pub fn new() -> Self {
        Self::default()
    }

    /// Add a catalog entry.
    pub fn add(&mut self, entry: InstallableEntry) {
        self.entries.push(entry);
    }

    /// All catalog entries.
    pub fn entries(&self) -> &[InstallableEntry] {
        &self.entries
    }

    /// Build a catalog from the cluster's gossiped installable entries (the `installable/` KV
    /// prefix). This is the real, cluster-wide catalog: it reflects whatever any node has published
    /// via [`publish_installable`], decoded from the local gossip view.
    ///
    /// A line whose capability name ends `.shadow` is **refused here, by name** (ER4-F2): that suffix is the shadow
    /// lane's (`names_the_shadow_lane`, which this crate does not export), so such a line would hold the name a proposal of `x` is served under. It is
    /// counted (`mycelium_artifact_catalog_lines_refused_total{reason="shadow_name"}`) and logged at debug — a stem
    /// reloads the catalogue every tick — and `provision_round` refuses one in a catalogue built in code. A line whose
    /// **namespace** ends `.shadow` is refused the same way (SR6, `in_a_shadow_namespace`, not exported either): the shadow
    /// lane keeps its state in `{ns}.shadow` ([`shadow_namespace`](crate::shadow_namespace)). Counted
    /// `{reason="shadow_namespace"}`.
    pub fn from_kv(kv: &KvHandle) -> Self {
        let mut cat = Self::new();
        for (_key, bytes) in kv.scan_prefix(INSTALLABLE_PREFIX) {
            if let Some(entry) = InstallableEntry::decode(&bytes) {
                if names_the_shadow_lane(&entry.provides.name) {
                    metrics::counter!("mycelium_artifact_catalog_lines_refused_total", "reason" => "shadow_name").increment(1);
                    tracing::debug!(ns = %entry.provides.namespace, name = %entry.provides.name, artifact = %entry.artifact,
                        "catalogue line refused: a name ending `.shadow` is the shadow lane's");
                    continue;
                }
                if in_a_shadow_namespace(&entry.provides.namespace) {
                    metrics::counter!("mycelium_artifact_catalog_lines_refused_total", "reason" => "shadow_namespace").increment(1);
                    tracing::debug!(ns = %entry.provides.namespace, name = %entry.provides.name, artifact = %entry.artifact,
                        "catalogue line refused: a namespace ending `.shadow` holds the shadow lane's state");
                    continue;
                }
                cat.add(entry);
            }
        }
        cat
    }

    /// **The M15 selection step.** Every catalog entry whose declared-provide matches `filter` —
    /// the same `CapFilter::matches` the live resolver uses, pointed at not-yet-installed artifacts.
    pub fn resolve(&self, filter: &CapFilter) -> Vec<&InstallableEntry> {
        self.entries.iter().filter(|e| filter.matches(&e.provides)).collect()
    }

    /// Resolve, then pick the single cheapest candidate: lowest `size_bytes`, then lowest
    /// `est_install_secs`. `None` if nothing satisfies the requirement.
    ///
    /// **It checks nothing** (SR8): not provenance, not a proposal's acceptance, not a name the provisioner refuses.
    /// The ranking hints are outside the publisher's signature and any admitted member can gossip a line, so the line it
    /// returns is whichever is cheapest, a decoy included. To choose a line to *install*, use
    /// [`resolve_bound`](Self::resolve_bound), which checks before it chooses, or run a `Provisioner`. This is for
    /// asking whether the catalogue names a capability at all, and for ranking lines already checked.
    pub fn resolve_best(&self, filter: &CapFilter) -> Option<&InstallableEntry> {
        cheapest(self.resolve(filter))
    }

    /// **The chooser that checks before it chooses** (SR8): of the lines matching `filter`, keep only those a
    /// `Provisioner` holding these lists would load for real — provenance verifies under `trusted`
    /// ([`InstallableEntry::verify_provenance`]), and the line is loadable (not a proposal, or one a reviewer in
    /// `reviewers` accepted: [`InstallableEntry::is_loadable`]) — and whose name and namespace the provisioner does not
    /// refuse for every node: not the shadow lane's (a name or a namespace ending `.shadow`) and not the substrate's
    /// (`mycelium::capability::is_reserved_for_the_substrate`, SR9). Then the cheapest, ranked as
    /// [`resolve_best`](Self::resolve_best) ranks. `None` when no line passes.
    ///
    /// Checking first is the point: a choice made before the check (`resolve_best`, then `verify_provenance` on the one
    /// line it returned) lets any member's unsigned line with a smaller `size_bytes` be the one chosen, and the trusted
    /// line is never reached (#736's defect, fixed in the provisioner's presence pass the same way).
    ///
    /// **An empty `trusted` chooses nothing** — unlike a `Provisioner` with no `require_provenance`, which installs any
    /// line; a caller that means to take unsigned lines has [`resolve_best`](Self::resolve_best), which says it checks
    /// nothing. An unaccepted proposal is never returned: a provisioner loads one only into its shadow lane, which a
    /// hand-wired install does not have. **Not checked here**, because they depend on the node and not on the line: the
    /// eligibility a provisioner reads (a runtime for the line's kind, the install budget, resource headroom, the memory
    /// cap) — a hand-wired caller installs one kind on one host, so it narrows the catalogue to that
    /// [`InstallableEntry::kind`] *before* calling this (a kind checked after the choice lets a cheaper trusted line of
    /// another kind win every time).
    /// **Nor is currency:** a validly signed line its publisher has since withdrawn still verifies, any member can
    /// gossip it again with a smaller `size_bytes` (a hint outside the signature), and this may then choose it — a
    /// `Provisioner` shares that residual, which is CR7 item 3's.
    ///
    /// It reads no publisher binding: it is [`resolve_bound`](Self::resolve_bound) with none. **From 2.45.0 a trusted
    /// key no binding names is refused** (#1060, `deprecations.md` §243), so with no binding every trusted key is unbound
    /// and this chooses nothing: it is deprecated for `resolve_bound` with the operator's bindings.
    #[deprecated(
        since = "2.45.0",
        note = "it reads no publisher binding, and a trusted key no binding names is refused from 2.45.0 (deprecations.md §243), so it chooses nothing: call `resolve_bound(filter, trusted, &bindings, reviewers)` with the operator's `PublisherBindings`"
    )]
    pub fn resolve_trusted(&self, filter: &CapFilter, trusted: &[[u8; 32]], reviewers: &[[u8; 32]]) -> Option<&InstallableEntry> {
        self.resolve_bound(filter, trusted, &PublisherBindings::default(), reviewers)
    }

    /// **The chooser for a hand-wired install**: the checks [`resolve_trusted`](Self::resolve_trusted) describes, **with
    /// the operator's publisher bindings** (SR5): a line is chosen only where its signer is bound to the line's namespace
    /// or name — a signer bound elsewhere, or **a trusted key `bindings` does not name** (refused from 2.45.0, #1060,
    /// `deprecations.md` §243: an unbound key has promised no namespace), is never chosen; and where a bound key holds a
    /// line for the filter's `ns/name`, only the lines of the bound key that comes first in `trusted` are candidates —
    /// another key's line for the name is *contested* and not chosen, whatever its hints say. (A choice among lines: what
    /// an install already running holds is not re-decided here.) Then the cheapest, as
    /// [`resolve_best`](Self::resolve_best) ranks, which is then a choice among one publisher's lines — where critique
    /// plan CR7's per-(publisher, name) sequence will be compared. The contest is decided on
    /// the lines the filter's name has, before any filter attribute: the provisioner decides it per name, so the two
    /// agree.
    pub fn resolve_bound(
        &self,
        filter: &CapFilter,
        trusted: &[[u8; 32]],
        bindings: &PublisherBindings,
        reviewers: &[[u8; 32]],
    ) -> Option<&InstallableEntry> {
        let checked = |e: &&InstallableEntry| {
            !names_the_shadow_lane(&e.provides.name)
                && !in_a_shadow_namespace(&e.provides.namespace)
                && !mycelium::capability::is_reserved_for_the_substrate(&e.provides.namespace, &e.provides.name)
                && e.verify_provenance(trusted)
                && e.is_loadable(reviewers)
                && !bindings.standing(trusted, e).refuses()
        };
        let named = CapFilter::new(filter.namespace.clone(), filter.name.clone());
        let winner = bindings.first_bound(trusted, self.resolve(&named).into_iter().filter(checked));
        cheapest(
            self.resolve(filter)
                .into_iter()
                .filter(checked)
                .filter(|e| winner.is_none_or(|rank| bindings.standing(trusted, e) == PublisherStanding::Bound { rank })),
        )
    }
}

/// The catalogue's one ranking: lowest `size_bytes`, then lowest `est_install_secs` (cheapest to bring live).
fn cheapest<'a>(lines: impl IntoIterator<Item = &'a InstallableEntry>) -> Option<&'a InstallableEntry> {
    lines.into_iter().min_by_key(|e| (e.size_bytes, e.est_install_secs))
}

/// **Whom this node accepts for which namespace** (SR5, `docs/plans/external-security-review-2026-12-17.md`): each
/// bound publisher key with the namespaces, or `ns/name` patterns, it may provide here. A publisher's signature is its
/// promise about its own bytes ("these bytes, as `ns/name`"); it cannot grant itself a namespace. Whom the node accepts
/// for a namespace is the **operator's** promise about its own node — node-local configuration read at the receiver
/// (a stem's `[hosts].publisher_namespaces`), never a field of the signed line.
///
/// Read only for a line whose provenance verified under the node's trusted keys: a key bound here that is not trusted
/// binds nothing, and with no trust list (`accept_unsigned`) there is no verified signer to bind.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PublisherBindings {
    bound: Vec<([u8; 32], Vec<mycelium::capability::NamespacePattern>)>,
}

/// Where a line's verified signer stands under [`PublisherBindings`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum PublisherStanding {
    /// The signer is not a trusted key (or no key is trusted): bindings say nothing about it.
    Untrusted,
    /// A trusted key the operator has not bound: it has promised no namespace here, so its line is refused,
    /// `namespace_not_bound`, as a [`NotBound`](Self::NotBound) line is ([`refuses`](Self::refuses); from 2.45.0,
    /// #1060, `deprecations.md` §243 — in 2.44.0 it was installed, counted and warned, §240).
    Unbound,
    /// A trusted key bound to this line's namespace or name; `rank` is its place in the trusted list, which decides
    /// between two bound keys' lines for one name (the first wins).
    Bound {
        /// The key's index in the trusted list.
        rank: usize,
    },
    /// A trusted key bound, but not to this line's namespace or name: refused, `namespace_not_bound`.
    NotBound,
}

impl PublisherStanding {
    /// Whether a line of this standing is refused `namespace_not_bound` — its signer is trusted and bound elsewhere
    /// ([`NotBound`](Self::NotBound)) or bound nowhere ([`Unbound`](Self::Unbound), from 2.45.0, `deprecations.md`
    /// §243). The one predicate every door reads: both provisioning passes, a stem's staging, the gateway's publish
    /// route and [`InstallableCatalog::resolve_bound`]. [`Untrusted`](Self::Untrusted) is not refused here: bindings
    /// say nothing about a key the node does not trust (provenance decides it, before this is read).
    pub fn refuses(self) -> bool {
        matches!(self, Self::NotBound | Self::Unbound)
    }

    /// #1060: whether `entry`, a line of this standing, is refused `namespace_not_bound` at install — its signer bound
    /// elsewhere or nowhere ([`refuses`](Self::refuses)) — **unless the line is in a substrate namespace or names a
    /// plumbing mark**, which eligibility refuses `reserved_namespace` for every publisher (SR9): the refusal no binding
    /// could lift is the one named. The one rule both provisioning passes read and `mycelium-artifact verify --unit`
    /// reports (#1081), so the offline verdict is the host's.
    pub fn refuses_install(self, entry: &InstallableEntry) -> bool {
        self.refuses() && !mycelium::capability::is_reserved_for_the_substrate(&entry.provides.namespace, &entry.provides.name)
    }
}

impl PublisherBindings {
    /// No key bound.
    pub fn new() -> Self {
        Self::default()
    }

    /// Bind `key` to `patterns`. Refused: an empty list (a key bound to nothing would provide nothing — take it out of
    /// the trusted list instead), and a key bound twice.
    pub fn bind(&mut self, key: [u8; 32], patterns: Vec<mycelium::capability::NamespacePattern>) -> Result<(), &'static str> {
        if patterns.is_empty() {
            return Err("a key bound to no namespace provides nothing: leave it out of the trusted list instead");
        }
        if self.bound.iter().any(|(k, _)| *k == key) {
            return Err("a key is bound once: list every namespace it may provide in one binding");
        }
        self.bound.push((key, patterns));
        Ok(())
    }

    /// The bindings a `[hosts]` table names (`publisher_namespaces`), each key parsed as `ed25519:<64 hex>` and each
    /// pattern as [`mycelium::capability::NamespacePattern`]. `NodeCapabilityConfig::validate` has already refused a key
    /// outside `trusted_publishers`, one bound twice or to nothing and a malformed pattern. A table built in code and
    /// never validated gets some of those refusals here, by name — a key that does not parse, a malformed pattern, a key
    /// bound to nothing or twice — but **not** a key absent from the trusted list: that binding is never read, and the
    /// provisioner's first round warns once for it.
    pub fn from_hosts(h: &mycelium::HostsDecl) -> Result<Self, String> {
        let mut bindings = Self::new();
        for (k, patterns) in &h.publisher_namespaces {
            let key = crate::tools::publisher_from_str(k).map_err(|e| format!("hosts.publisher_namespaces: {e}"))?;
            let parsed = patterns
                .iter()
                .map(|p| mycelium::capability::NamespacePattern::parse(p).map_err(|why| format!("hosts.publisher_namespaces: {k:?}: the pattern {p:?} is refused: {why}")))
                .collect::<Result<Vec<_>, _>>()?;
            bindings.bind(key, parsed).map_err(|why| format!("hosts.publisher_namespaces: {k:?}: {why}"))?;
        }
        Ok(bindings)
    }

    /// Whether no key is bound.
    pub fn is_empty(&self) -> bool {
        self.bound.is_empty()
    }

    /// The patterns `key` is bound to, if it is bound.
    pub fn patterns(&self, key: &[u8; 32]) -> Option<&[mycelium::capability::NamespacePattern]> {
        self.bound.iter().find(|(k, _)| k == key).map(|(_, p)| p.as_slice())
    }

    /// Every bound key with its patterns, in the order bound.
    pub fn bound(&self) -> impl Iterator<Item = (&[u8; 32], &[mycelium::capability::NamespacePattern])> {
        self.bound.iter().map(|(k, p)| (k, p.as_slice()))
    }

    /// The trusted keys no binding names, in trusted order — each provides nothing here: its lines are refused
    /// `namespace_not_bound` (from 2.45.0, `deprecations.md` §243).
    pub fn unbound<'a>(&'a self, trusted: &'a [[u8; 32]]) -> impl Iterator<Item = &'a [u8; 32]> + 'a {
        trusted.iter().filter(|k| self.patterns(k).is_none())
    }

    /// Where `entry`'s signer stands. It reads the signer field only: call it on a line whose provenance verified
    /// under `trusted` (an unverified line's signer is a claim).
    pub fn standing(&self, trusted: &[[u8; 32]], entry: &InstallableEntry) -> PublisherStanding {
        let Some(rank) = trusted.iter().position(|k| k.as_slice() == entry.signer.as_slice()) else {
            return PublisherStanding::Untrusted;
        };
        match self.patterns(&trusted[rank]) {
            None => PublisherStanding::Unbound,
            Some(p) if p.iter().any(|p| p.covers(&entry.provides.namespace, &entry.provides.name)) => PublisherStanding::Bound { rank },
            Some(_) => PublisherStanding::NotBound,
        }
    }

    /// Of `lines` (checked lines for one name), the rank of the first bound key holding one — the key whose line a new
    /// install takes — or `None` when no bound key does (then no line for the name is chosen: an unbound key's is
    /// refused, §243). It
    /// decides a choice, not what a node already runs: a provisioner keeps a name it holds from another key's line.
    pub fn first_bound<'a>(&self, trusted: &[[u8; 32]], lines: impl IntoIterator<Item = &'a InstallableEntry>) -> Option<usize> {
        lines
            .into_iter()
            .filter_map(|e| match self.standing(trusted, e) {
                PublisherStanding::Bound { rank } => Some(rank),
                _ => None,
            })
            .min()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The one hex-line decoder's contract (post-360 row J): whitespace at either end is
    /// ignored — the manifest reader trims its lines and the gateway's `entry_hex` may carry a
    /// trailing newline — while interior whitespace, an odd length and a non-hex digit are each
    /// a malformed line; both cases are accepted.
    #[test]
    fn hex_line_ignores_edge_whitespace_and_refuses_everything_else() {
        assert_eq!(hex_line("0aFF"), Some(vec![0x0a, 0xff]));
        assert_eq!(hex_line("  0aff\n"), Some(vec![0x0a, 0xff]), "edge whitespace is ignored");
        assert_eq!(hex_line("\t0AFF \r\n"), Some(vec![0x0a, 0xff]));
        assert_eq!(hex_line("0a  ff"), None, "interior whitespace is malformed (even length, so not the odd-length refusal)");
        assert_eq!(hex_line("0af"), None, "odd length is malformed");
        assert_eq!(hex_line("0agg"), None, "a non-hex digit is malformed");
        assert_eq!(hex_line(""), Some(Vec::new()), "the empty line decodes to nothing; the caller refuses it");
    }

    fn cap(ns: &str, name: &str) -> Capability {
        Capability::new(ns, name)
    }
    fn art(seed: &[u8]) -> ArtifactId {
        ArtifactId::of(seed)
    }

    #[test]
    fn resolve_matches_declared_provides_by_filter() {
        let mut cat = InstallableCatalog::new();
        cat.add(InstallableEntry::new(cap("llm", "summarize"), art(b"summarizer.wasm")));
        cat.add(InstallableEntry::new(cap("vision", "detect"), art(b"detector.wasm")));

        let hits = cat.resolve(&CapFilter::new("llm", "summarize"));
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].provides.name.as_ref(), "summarize");

        // A requirement nothing in the catalog provides resolves to empty (loop simply won't fire).
        assert!(cat.resolve(&CapFilter::new("audio", "transcribe")).is_empty());
    }

    #[test]
    fn provenance_signs_and_verifies_against_trusted_keys() {
        use ed25519_dalek::SigningKey;
        let sk = SigningKey::from_bytes(&[7u8; 32]);
        let vk = sk.verifying_key().to_bytes();
        let entry = InstallableEntry::new(cap("llm", "summarize"), art(b"a.wasm")).signed_by(&sk);

        assert!(entry.verify_provenance(&[vk]), "trusted signer accepted");

        let other = SigningKey::from_bytes(&[8u8; 32]).verifying_key().to_bytes();
        assert!(!entry.verify_provenance(&[other]), "untrusted signer rejected");

        let unsigned = InstallableEntry::new(cap("llm", "summarize"), art(b"a.wasm"));
        assert!(!unsigned.verify_provenance(&[vk]), "unsigned entry is never trusted");

        // A signature is over the content address — pointing the entry at different bytes breaks it.
        let mut tampered = entry.clone();
        tampered.artifact = art(b"evil.wasm");
        assert!(!tampered.verify_provenance(&[vk]), "swapped artifact fails the signature");
    }

    #[test]
    fn signed_entry_encode_decode_round_trips() {
        use ed25519_dalek::SigningKey;
        let sk = SigningKey::from_bytes(&[9u8; 32]);
        let vk = sk.verifying_key().to_bytes();
        let e = InstallableEntry::new(cap("v", "d"), art(b"x")).with_cost(10, 2).signed_by(&sk);
        let back = InstallableEntry::decode(&e.encode()).expect("decode signed");
        assert_eq!(back.signer, e.signer);
        assert_eq!(back.signature, e.signature);
        assert_eq!(back.size_bytes, 10);
        assert!(back.verify_provenance(&[vk]), "provenance survives encode/decode");
    }

    #[test]
    fn entry_encode_decode_round_trips() {
        let e = InstallableEntry::new(cap("llm", "summarize"), art(b"x.wasm")).with_cost(4096, 42);
        let back = InstallableEntry::decode(&e.encode()).expect("decode");
        assert_eq!(back.provides.namespace.as_ref(), "llm");
        assert_eq!(back.provides.name.as_ref(), "summarize");
        assert_eq!(back.artifact, e.artifact);
        assert_eq!(back.size_bytes, 4096);
        assert_eq!(back.est_install_secs, 42);
        assert!(InstallableEntry::decode(b"too short").is_none());
    }

    #[tokio::test]
    async fn from_kv_builds_the_catalog_from_gossiped_entries() {
        use mycelium::{GossipAgent, GossipConfig, NodeId};
        use std::sync::Arc;

        let agent = {
            let mut a = None;
            for _ in 0..16 {
                let port = mycelium::test_util::alloc_port();
                let id = NodeId::new("127.0.0.1", port).unwrap();
                let mut cfg = GossipConfig::default();
                cfg.bind_port = port;
                let agent = Arc::new(GossipAgent::new(id, cfg));
                if agent.start().await.is_ok() {
                    a = Some(agent);
                    break;
                }
            }
            a.expect("bind")
        };

        // Publish two installable artifacts to the cluster catalog.
        super::publish_installable(
            &agent.kv(),
            &InstallableEntry::new(cap("llm", "summarize"), art(b"sum")).with_cost(10, 1),
        );
        super::publish_installable(
            &agent.kv(),
            &InstallableEntry::new(cap("vision", "detect"), art(b"det")),
        );

        // Build the catalog from the gossiped KV view and resolve against it.
        let cat = InstallableCatalog::from_kv(&agent.kv());
        assert_eq!(cat.entries().len(), 2);
        let hit = cat.resolve_best(&CapFilter::new("llm", "summarize")).expect("resolved");
        assert_eq!(hit.artifact, art(b"sum"));
        assert_eq!(hit.size_bytes, 10);
        assert!(cat.resolve(&CapFilter::new("audio", "x")).is_empty());

        agent.shutdown().await;
    }

    #[test]
    fn resolve_best_picks_the_cheapest_candidate() {
        let mut cat = InstallableCatalog::new();
        cat.add(InstallableEntry::new(cap("llm", "summarize"), art(b"big")).with_cost(9_000, 120));
        cat.add(InstallableEntry::new(cap("llm", "summarize"), art(b"small")).with_cost(1_000, 30));
        cat.add(InstallableEntry::new(cap("llm", "summarize"), art(b"mid")).with_cost(1_000, 90));

        let best = cat.resolve_best(&CapFilter::new("llm", "summarize")).unwrap();
        assert_eq!(best.artifact, art(b"small"), "lowest size, then lowest est time");

        assert!(cat.resolve_best(&CapFilter::new("nope", "nope")).is_none());
    }

    #[test]
    fn kind_round_trips_and_defaults_to_wasm_component() {
        use crate::artifact::ArtifactKind;
        let e = InstallableEntry::new(cap("llm", "weights"), art(b"model.onnx"));
        assert_eq!(e.kind, ArtifactKind::WasmComponent, "default kind");

        let blob = e.with_kind(ArtifactKind::Blob);
        let back = InstallableEntry::decode(&blob.encode()).expect("decode blob entry");
        assert_eq!(back.kind, ArtifactKind::Blob);
        assert_eq!(back.provides.name.as_ref(), "weights");
    }

    #[test]
    fn decode_rejects_unknown_version_and_unknown_kind() {
        let good = InstallableEntry::new(cap("v", "d"), art(b"x")).encode();

        let mut wrong_version = good.clone();
        wrong_version[0] = ENTRY_FORMAT_VERSION + 1;
        assert!(InstallableEntry::decode(&wrong_version).is_none(), "future version invisible");

        let mut wrong_kind = good;
        wrong_kind[1] = 0xEE;
        assert!(InstallableEntry::decode(&wrong_kind).is_none(), "unknown kind invisible");
    }

    #[test]
    fn provenance_binds_the_whole_entry_not_just_the_bytes() {
        use crate::artifact::ArtifactKind;
        use ed25519_dalek::SigningKey;
        let sk = SigningKey::from_bytes(&[11u8; 32]);
        let vk = sk.verifying_key().to_bytes();
        let entry = InstallableEntry::new(cap("llm", "summarize"), art(b"a.wasm"))
            .with_kind(ArtifactKind::WasmComponent)
            .signed_by(&sk);
        assert!(entry.verify_provenance(&[vk]));

        // Re-labeling a signed artifact under a different capability must break provenance…
        let mut relabeled = entry.clone();
        relabeled.provides = cap("admin", "root-shell");
        assert!(!relabeled.verify_provenance(&[vk]), "capability re-label fails the signature");

        // …and so must flipping the kind (install method) after signing.
        let mut rekinded = entry.clone();
        rekinded.kind = ArtifactKind::Blob;
        assert!(!rekinded.verify_provenance(&[vk]), "kind flip fails the signature");

        // Cost hints are outside the signature (ranking hints, not security claims).
        let mut rehinted = entry;
        rehinted.size_bytes = 999;
        assert!(rehinted.verify_provenance(&[vk]), "cost hints may be updated without re-signing");
    }

    #[test]
    fn requirements_round_trip_and_are_bound_by_provenance() {
        use ed25519_dalek::SigningKey;
        let sk = SigningKey::from_bytes(&[17u8; 32]);
        let vk = sk.verifying_key().to_bytes();

        let entry = InstallableEntry::new(cap("llm", "weights"), art(b"model"))
            .with_kind(crate::artifact::ArtifactKind::Blob)
            .with_requirements(4_000_000_000, 5_000_000_000)
            .signed_by(&sk);

        // Round trip through the wire encoding.
        let back = InstallableEntry::decode(&entry.encode()).expect("decode");
        assert_eq!(back.requires.disk_bytes, 4_000_000_000);
        assert_eq!(back.requires.mem_bytes, 5_000_000_000);
        assert!(back.verify_provenance(&[vk]), "requirements survive encode/decode signed");

        // Requirements are safety claims: lowering them after signing breaks provenance.
        let mut starved = entry.clone();
        starved.requires.mem_bytes = 0;
        assert!(!starved.verify_provenance(&[vk]), "tampered mem requirement fails the signature");
        let mut shrunk = entry;
        shrunk.requires.disk_bytes = 1;
        assert!(!shrunk.verify_provenance(&[vk]), "tampered disk requirement fails the signature");
    }

    fn scratch_manifest_path(tag: &str) -> std::path::PathBuf {
        static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!(
            "mycelium-manifest-{tag}-{}-{}",
            std::process::id(),
            SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir.join(MANIFEST_FILE)
    }

    #[test]
    fn manifest_saves_loads_and_preserves_signatures() {
        use ed25519_dalek::SigningKey;
        let sk = SigningKey::from_bytes(&[13u8; 32]);
        let vk = sk.verifying_key().to_bytes();

        let mut m = Manifest::new();
        m.add(InstallableEntry::new(cap("route", "optimize"), art(b"opt")).with_cost(10, 1).signed_by(&sk));
        m.add(InstallableEntry::new(cap("llm", "weights"), art(b"w"))
            .with_kind(crate::artifact::ArtifactKind::Blob));

        let path = scratch_manifest_path("roundtrip");
        m.save(&path).expect("save");
        let back = Manifest::load(&path).expect("load");
        assert_eq!(back, m, "line-hex round trip is lossless");
        assert!(back.entries()[0].verify_provenance(&[vk]), "signature survives the manifest");

        // A missing manifest is an empty (new) library; a corrupt one is an error, not a skip.
        let missing = Manifest::load(&path.with_file_name("nonexistent")).expect("missing = empty");
        assert!(missing.entries().is_empty());
        std::fs::write(&path, "deadbeef-not-an-entry\n").unwrap();
        assert!(matches!(Manifest::load(&path), Err(ManifestError::BadLine(1))));

        std::fs::remove_dir_all(path.parent().unwrap()).ok();
    }

    #[test]
    fn manifest_append_entry_is_the_one_call_publish_step() {
        use crate::artifact::ArtifactKind;
        let path = scratch_manifest_path("append");

        // First publish into a not-yet-existing manifest (a new library).
        let v1 = InstallableEntry::new(cap("llm", "weights"), art(b"model-v1"))
            .with_kind(ArtifactKind::Blob)
            .with_requirements(4_000, 5_000);
        Manifest::append_entry(&path, v1.clone()).expect("first publish");
        let m = Manifest::load(&path).unwrap();
        assert_eq!(m.entries().len(), 1);
        assert_eq!(m.entries()[0].requires.mem_bytes, 5_000, "footprint travels in the manifest");

        // A second, different artifact appends…
        let other = InstallableEntry::new(cap("route", "optimize"), art(b"opt"));
        Manifest::append_entry(&path, other).expect("second publish");
        assert_eq!(Manifest::load(&path).unwrap().entries().len(), 2);

        // …while re-publishing the same key (same capability + artifact, new metadata)
        // replaces in place instead of duplicating.
        let v1_retuned = v1.with_requirements(4_000, 6_000);
        Manifest::append_entry(&path, v1_retuned).expect("republish");
        let m = Manifest::load(&path).unwrap();
        assert_eq!(m.entries().len(), 2, "same kv_key replaces, never duplicates");
        let row = m.entries().iter().find(|e| e.provides.name.as_ref() == "weights").unwrap();
        assert_eq!(row.requires.mem_bytes, 6_000);

        std::fs::remove_dir_all(path.parent().unwrap()).ok();
    }

    /// M2 Run-38 falsification probe (Test Architecture), kept as a permanent property test:
    /// the entry decoder and manifest parser must be TOTAL over hostile input — every
    /// truncation of a valid encoding, and a spray of single-byte corruptions, must return
    /// None/Err, never panic, never misdecode into a different-but-valid entry silently
    /// accepted by provenance.
    #[test]
    fn decode_and_manifest_parse_are_total_over_adversarial_bytes() {
        use ed25519_dalek::SigningKey;
        let sk = SigningKey::from_bytes(&[3u8; 32]);
        let vk = sk.verifying_key().to_bytes();
        let entry = InstallableEntry::new(cap("llm", "weights"), art(b"payload"))
            .with_kind(crate::artifact::ArtifactKind::Blob)
            .with_cost(123, 4)
            .with_requirements(1_000, 2_000)
            .signed_by(&sk);
        let good = entry.encode();

        // Every truncation: no panic, and never a decode that still passes provenance.
        for cut in 0..good.len() {
            if let Some(d) = InstallableEntry::decode(&good[..cut]) {
                assert!(!d.verify_provenance(&[vk]),
                    "a truncated encoding must never verify as the publisher's entry (cut={cut})");
            }
        }
        // Single-byte corruption at every offset: no panic; if it still decodes, provenance
        // must reject it (the signature covers version/kind/artifact/requirements/capability;
        // only the unsigned cost-hint bytes may mutate and still verify — by design).
        const HINTS: std::ops::Range<usize> = 34..50; // size_bytes + est_install_secs
        for i in 0..good.len() {
            let mut bad = good.clone();
            bad[i] ^= 0xA5;
            if let Some(d) = InstallableEntry::decode(&bad)
                && d.verify_provenance(&[vk])
            {
                assert!(HINTS.contains(&i),
                    "corruption at offset {i} decoded AND passed provenance outside the unsigned hint bytes");
            }
        }
        // Manifest lines: odd-length hex, non-hex, and corrupted-entry lines all error (never
        // panic, never silently skip).
        for text in ["abc\n", "zz zz\n", "deadbeef\n"] {
            assert!(Manifest::parse(text).is_err(), "malformed line must be an error: {text:?}");
        }
        let mut hexline = String::new();
        for b in &good { use std::fmt::Write; let _ = write!(hexline, "{b:02x}"); }
        hexline.replace_range(0..2, "ff"); // unknown format version
        assert!(Manifest::parse(&format!("{hexline}\n")).is_err(),
            "an undecodable entry line is an error, not a skip");
    }

    #[test]
    fn a_repeated_manifest_key_is_read_as_its_last_line_and_settles() {
        // ER18 (R13-05): two lines with one KV key (one artifact, two cost hints). The KV keeps the last write, so
        // the diff reads the last line too. Seen failing first: both lines were published on every pass.
        let first = InstallableEntry::new(cap("llm", "summarize"), art(b"x.wasm")).with_cost(1, 1);
        let last = InstallableEntry::new(cap("llm", "summarize"), art(b"x.wasm")).with_cost(2, 2);
        let manifest = Manifest::from_entries(vec![first.clone(), last.clone()]);
        let (publish, tombstone) = Manifest::diff(&Manifest::new(), &manifest);
        assert_eq!(publish.iter().map(|e| e.encode()).collect::<Vec<_>>(), vec![last.encode()], "one write, the last line");
        assert!(tombstone.is_empty());
        let (publish, tombstone) = Manifest::diff(&Manifest::from_entries(vec![last]), &manifest);
        assert!(publish.is_empty() && tombstone.is_empty(), "settled: the next pass writes nothing");
    }

    #[test]
    fn manifest_diff_yields_publish_and_tombstone_sets() {
        let a = InstallableEntry::new(cap("route", "optimize"), art(b"opt-v1"));
        let b = InstallableEntry::new(cap("llm", "weights"), art(b"w"));
        let c = InstallableEntry::new(cap("vision", "detect"), art(b"d"));
        let old = Manifest::from_entries(vec![a.clone(), b.clone()]);

        // c added, a's hints changed in place (same key), b removed.
        let a_rehinted = a.clone().with_cost(5_000, 2);
        let new = Manifest::from_entries(vec![a_rehinted.clone(), c.clone()]);

        let (publish, tombstone) = Manifest::diff(&old, &new);
        let publish_keys: Vec<String> = publish.iter().map(|e| e.kv_key()).collect();
        assert!(publish_keys.contains(&c.kv_key()), "new entry published");
        assert!(publish_keys.contains(&a_rehinted.kv_key()), "changed entry republished (LWW)");
        assert_eq!(publish.len(), 2);
        assert_eq!(tombstone.len(), 1);
        assert_eq!(tombstone[0].kv_key(), b.kv_key(), "removed entry tombstoned");

        // Identical revisions are a no-op sync.
        let (p2, t2) = Manifest::diff(&new, &new);
        assert!(p2.is_empty() && t2.is_empty());
    }
}

#[cfg(test)]
mod d20_tests {
    use super::*;
    use ed25519_dalek::SigningKey;

    fn entry() -> InstallableEntry {
        InstallableEntry::new(Capability::new("route", "optimize"), ArtifactId::of(b"optimizer bytes"))
            .with_cost(10, 1)
            .with_requirements(0, 64)
    }

    #[test]
    fn an_entry_with_neither_d20_field_still_encodes_as_v1_byte_for_byte() {
        let publisher = SigningKey::from_bytes(&[3u8; 32]);
        let e = entry().signed_by(&publisher);
        let bytes = e.encode();
        assert_eq!(bytes[0], ENTRY_FORMAT_VERSION);
        assert_eq!(bytes.len(), 67 + 96 + e.provides.encode().len(), "no v2 tail");
        let back = InstallableEntry::decode(&bytes).unwrap();
        assert_eq!(back, e);
        assert!(!back.proposed && back.acceptance.is_none());
        assert!(back.verify_provenance(&[publisher.verifying_key().to_bytes()]));
    }

    #[test]
    fn a_proposal_round_trips_as_v2_and_its_signature_is_its_own() {
        let publisher = SigningKey::from_bytes(&[3u8; 32]);
        let proposed = entry().as_proposed().signed_by(&publisher);
        let accepted_form = entry().signed_by(&publisher);
        assert_ne!(proposed.signature, accepted_form.signature, "a proposal signs under its own domain");
        let bytes = proposed.encode();
        assert_eq!(bytes[0], ENTRY_FORMAT_VERSION_V2);
        let back = InstallableEntry::decode(&bytes).unwrap();
        assert_eq!(back, proposed);
        assert!(back.proposed && back.acceptance.is_none());
        assert!(back.verify_provenance(&[publisher.verifying_key().to_bytes()]));
        // Flipping the byte does not promote it: the publisher's signature no longer verifies.
        let mut flipped = back.clone();
        flipped.proposed = false;
        assert!(!flipped.verify_provenance(&[publisher.verifying_key().to_bytes()]));
    }

    #[test]
    fn acceptance_is_verifiable_by_a_listed_reviewer_and_a_forged_one_fails_by_name() {
        let publisher = SigningKey::from_bytes(&[3u8; 32]);
        let reviewer = SigningKey::from_bytes(&[4u8; 32]);
        let stranger = SigningKey::from_bytes(&[5u8; 32]);
        let reviewers = [reviewer.verifying_key().to_bytes()];

        let proposed = entry().as_proposed().signed_by(&publisher);
        assert!(!proposed.is_loadable(&reviewers), "a proposal is not loadable before acceptance");

        let accepted = proposed.clone().accepted_by(&reviewer).unwrap();
        assert!(accepted.verify_acceptance(&reviewers));
        assert!(accepted.is_loadable(&reviewers));
        let bytes = accepted.encode();
        let back = InstallableEntry::decode(&bytes).unwrap();
        assert_eq!(back, accepted);
        assert!(back.is_loadable(&reviewers));
        assert!(back.verify_provenance(&[publisher.verifying_key().to_bytes()]), "the publisher's signature is untouched");
        assert_eq!(back.kv_key(), proposed.kv_key(), "same key: the librarian republishes in place");

        // A stranger's acceptance: verifies as a signature, fails as an acceptance.
        let by_stranger = proposed.clone().accepted_by(&stranger).unwrap();
        assert!(!by_stranger.verify_acceptance(&reviewers));
        assert!(!by_stranger.is_loadable(&reviewers));
        // A reviewer's name without their signature.
        let mut forged = proposed.clone();
        forged.acceptance = Some(Acceptance { reviewer: reviewer.verifying_key().to_bytes(), signature: [7u8; 64] });
        assert!(!forged.verify_acceptance(&reviewers));
        // An acceptance moved onto a different proposal (different *signed* content — the cost
        // hints are outside the signature, so a proposal differing only there is the same claim).
        let other = entry().with_requirements(0, 65).as_proposed().signed_by(&publisher);
        let mut moved = other.clone();
        moved.acceptance = accepted.acceptance.clone();
        assert!(!moved.verify_acceptance(&reviewers), "an acceptance names one proposal");

        // Nothing to accept / nothing signed, refused by name.
        assert!(entry().signed_by(&publisher).accepted_by(&reviewer).unwrap_err().contains("not a proposal"));
        assert!(entry().as_proposed().accepted_by(&reviewer).unwrap_err().contains("unsigned proposal"));
        assert!(entry().signed_by(&publisher).is_loadable(&[]), "an entry that is not a proposal always loads");
    }

    /// SR5: where a signer stands under the bindings — bound with its rank, bound elsewhere at the namespace and at the
    /// `ns/name` grain, unbound, untrusted — and a binding to nothing or a key bound twice refused.
    #[test]
    fn publisher_bindings_read_where_a_signer_stands_and_refuse_an_empty_or_repeated_binding() {
        use mycelium::capability::NamespacePattern;
        let (a, b, c) = (SigningKey::from_bytes(&[81u8; 32]), SigningKey::from_bytes(&[82u8; 32]), SigningKey::from_bytes(&[83u8; 32]));
        let trusted = [a.verifying_key().to_bytes(), b.verifying_key().to_bytes()];
        let mut bindings = PublisherBindings::new();
        assert!(bindings.is_empty());
        bindings.bind(trusted[0], vec![NamespacePattern::parse("route").unwrap(), NamespacePattern::parse("tool/echo").unwrap()]).unwrap();
        assert!(bindings.bind(trusted[0], vec![NamespacePattern::parse("text").unwrap()]).unwrap_err().contains("bound once"));
        assert!(bindings.bind(trusted[1], Vec::new()).unwrap_err().contains("bound to no namespace"));
        let line = |ns: &str, name: &str, k: &SigningKey| InstallableEntry::new(Capability::new(ns, name), ArtifactId::of(b"x")).signed_by(k);
        assert_eq!(bindings.standing(&trusted, &line("route", "optimize", &a)), PublisherStanding::Bound { rank: 0 });
        assert_eq!(bindings.standing(&trusted, &line("tool", "echo", &a)), PublisherStanding::Bound { rank: 0 });
        assert_eq!(bindings.standing(&trusted, &line("tool", "grep", &a)), PublisherStanding::NotBound, "the ns/name grain");
        assert_eq!(bindings.standing(&trusted, &line("text", "echo", &a)), PublisherStanding::NotBound);
        assert_eq!(bindings.standing(&trusted, &line("text", "echo", &b)), PublisherStanding::Unbound);
        assert_eq!(bindings.standing(&trusted, &line("text", "echo", &c)), PublisherStanding::Untrusted);
        assert_eq!(bindings.unbound(&trusted).collect::<Vec<_>>(), vec![&trusted[1]]);
        // #1060: an unbound key is refused as a key bound elsewhere is; an untrusted one is provenance's to refuse.
        assert!(PublisherStanding::Unbound.refuses() && PublisherStanding::NotBound.refuses());
        assert!(!PublisherStanding::Bound { rank: 0 }.refuses() && !PublisherStanding::Untrusted.refuses());
    }

    /// SR8: the chooser checks before it chooses. Beside one line a trusted publisher signed, every cheaper line a
    /// `Provisioner` would refuse — unsigned, signed by a stranger, a trusted proposal no listed reviewer accepted,
    /// a trusted line whose provenance was tampered with — is never the one returned, however small its hint;
    /// `resolve_best` over the same catalogue picks the cheapest of them (it checks nothing). A proposal a listed
    /// reviewer accepted is loadable and so may be chosen; an empty trust list chooses nothing (fail closed); a line in
    /// a name or namespace the provisioner refuses for every node (the shadow lane's, the substrate's) is never chosen.
    /// #1060 moved it from `resolve_trusted` (deprecated: with no binding every key is unbound, so it chooses nothing,
    /// `an_unbound_trusted_publisher_is_refused_at_every_door`) to `resolve_bound`, the publisher bound to `route`.
    #[test]
    fn resolve_bound_never_returns_an_unsigned_or_unaccepted_line_even_when_cheaper() {
        let publisher = SigningKey::from_bytes(&[3u8; 32]);
        let reviewer = SigningKey::from_bytes(&[4u8; 32]);
        let stranger = SigningKey::from_bytes(&[5u8; 32]);
        let trusted = [publisher.verifying_key().to_bytes()];
        let reviewers = [reviewer.verifying_key().to_bytes()];
        let bind = |ns: &str| {
            let mut b = PublisherBindings::new();
            if let Ok(p) = mycelium::capability::NamespacePattern::parse(ns) {
                b.bind(trusted[0], vec![p]).expect("bound once");
            }
            b
        };
        let bindings = bind("route");
        let line = |seed: &[u8], size: u64| {
            InstallableEntry::new(Capability::new("route", "optimize"), ArtifactId::of(seed)).with_cost(size, 1)
        };
        let good = line(b"trusted", 1_000).signed_by(&publisher);
        let mut tampered = line(b"tampered", 2).signed_by(&publisher);
        tampered.artifact = ArtifactId::of(b"something else");

        let mut cat = InstallableCatalog::new();
        cat.add(good.clone());
        cat.add(line(b"unsigned", 1));
        cat.add(line(b"stranger", 1).signed_by(&stranger));
        cat.add(line(b"proposal", 1).as_proposed().signed_by(&publisher));
        cat.add(line(b"accepted by a stranger", 1).as_proposed().signed_by(&publisher).accepted_by(&stranger).unwrap());
        cat.add(tampered);
        let filter = CapFilter::new("route", "optimize");

        assert_eq!(cat.resolve_best(&filter).map(|e| e.size_bytes), Some(1), "resolve_best checks nothing: a decoy wins");
        assert_eq!(cat.resolve_bound(&filter, &trusted, &bindings, &reviewers), Some(&good),
            "only the trusted, loadable line is chosen, though every other line is cheaper");
        assert_eq!(cat.resolve_bound(&filter, &trusted, &bindings, &[]), Some(&good), "no reviewer listed: no proposal is loadable");
        assert_eq!(cat.resolve_bound(&filter, &[], &bindings, &reviewers), None, "an empty trust list chooses nothing");
        assert_eq!(cat.resolve_bound(&CapFilter::new("route", "other"), &trusted, &bindings, &reviewers), None);

        // A proposal a listed reviewer accepted is loadable, and the cheapest trusted line wins as `resolve_best` ranks.
        let accepted = line(b"accepted", 10).as_proposed().signed_by(&publisher).accepted_by(&reviewer).unwrap();
        cat.add(accepted.clone());
        assert_eq!(cat.resolve_bound(&filter, &trusted, &bindings, &reviewers), Some(&accepted));
        assert_eq!(cat.resolve_bound(&filter, &trusted, &bindings, &[]), Some(&good), "unless its reviewer is not listed");

        // Names and namespaces the provisioner refuses for every node, whoever signed the line: the shadow lane's
        // (`names_the_shadow_lane`, `in_a_shadow_namespace` — refused at `from_kv`, but a catalogue built in code
        // holds them) and the substrate's (`is_reserved_for_the_substrate`, SR9).
        for (ns, name) in [("route", "optimize.shadow"), ("route.shadow", "optimize"), ("schedule", "nightly"), ("blackboard", "x.curator")] {
            let mut cat = InstallableCatalog::new();
            cat.add(InstallableEntry::new(Capability::new(ns, name), ArtifactId::of(name.as_bytes())).signed_by(&publisher));
            let filter = CapFilter::new(ns, name);
            assert!(cat.resolve_best(&filter).is_some());
            assert_eq!(cat.resolve_bound(&filter, &trusted, &bindings, &reviewers), None, "{ns}/{name} is never chosen");
        }
    }
}

/// Ed25519 golden vectors (the ed25519-dalek 2 → 3 upgrade, 2026-12-06): a publisher's provenance and a reviewer's
/// acceptance, signed from fixed seeds over a fixed entry, give the signatures ed25519-dalek 2.2.0 gave (pinned in
/// `tests/fixtures/ed25519/vectors.json`) and verify through their readers.
#[cfg(test)]
mod ed25519_golden {
    use super::*;

    #[test]
    fn provenance_and_acceptance_sign_the_pinned_bytes() {
        use ed25519_dalek::SigningKey;
        let (publisher, reviewer) = (SigningKey::from_bytes(&[0x07; 32]), SigningKey::from_bytes(&[0x2a; 32]));
        let mut entry = InstallableEntry::new(Capability::new("llm", "summarize"), ArtifactId::of(b"a.wasm")).signed_by(&publisher);
        assert!(entry.verify_provenance(&[publisher.verifying_key().to_bytes()]));
        let hex = |b: &[u8]| b.iter().map(|x| format!("{x:02x}")).collect::<String>();
        let provenance = hex(&entry.signature);
        entry.proposed = true;
        let entry = entry.signed_by(&publisher).accepted_by(&reviewer).expect("a signed proposal");
        assert!(entry.verify_acceptance(&[reviewer.verifying_key().to_bytes()]));
        let acceptance = hex(&entry.acceptance.as_ref().expect("accepted").signature);
        let pinned: serde_json::Value = serde_json::from_str(include_str!("../../tests/fixtures/ed25519/vectors.json")).unwrap();
        assert_eq!(
            (pinned["wasm_host.catalog_provenance"].as_str(), pinned["wasm_host.catalog_acceptance"].as_str()),
            (Some(provenance.as_str()), Some(acceptance.as_str())),
            "now: wasm_host.catalog_provenance {provenance}, wasm_host.catalog_acceptance {acceptance}"
        );
        let mut mine: Vec<&String> = pinned.as_object().unwrap().keys().filter(|k| k.starts_with("wasm_host.")).collect();
        mine.sort();
        assert_eq!(mine, ["wasm_host.catalog_acceptance", "wasm_host.catalog_provenance"], "a wasm_host.* entry this test does not check");
    }
}
