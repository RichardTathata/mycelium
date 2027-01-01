//! Content-addressed payload tier — the storage half the LangGraph checkpointer consumes.
//!
//! Metadata gossips everywhere (KV); **payloads do not** — they live in a content-addressed
//! store and are fetched from whichever peer holds them. A blob's id *is* its SHA-256, so
//! every fetch (disk or mesh) is verified against the address and dedup across immutable
//! checkpoints falls out for free.
//!
//! v1 limit, stated honestly: one blob ≤ [`MAX_BLOB_BYTES`] (a single-frame RPC reply);
//! chunked transfer via `ServiceHandle::bulk_call` is the named follow-up. `FsBlobStore`
//! copies the artifact library's `FsLibrarySource` semantics (temp-write + rename,
//! verify-on-read) and swaps out for the extracted artifact-library crate when that ships —
//! it is re-implemented here only because `mycelium-wasm-host` carries wasmtime
//! unconditionally.

use std::collections::HashMap;
use std::fmt;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use bytes::Bytes;
use mycelium::{CapFilter, Capability, CapabilityReg, GossipAgent, RpcError};
use sha2::{Digest, Sha256};
use tracing::{debug, warn};

/// Hard per-blob ceiling: a blob must fit one RPC reply frame (KV/signal frames are
/// size-gated at ~9.94 MiB; 8 MiB leaves envelope headroom).
pub const MAX_BLOB_BYTES: usize = 8 * 1024 * 1024;

/// The default bound on what one [`FsBlobStore`] holds in total: **1 GiB** (128 blobs at the per-blob
/// ceiling). A store with no bound grew without limit under `PUT /gateway/reason/blob` and the mesh
/// write-back (post-360 row H); [`FsBlobStore::open_with_quota`] sets another, and `u64::MAX` is no
/// bound. The bound is the store's — the gateway answers **507 `quota_exceeded`** when a put would pass it.
pub const DEFAULT_BLOB_QUOTA_BYTES: u64 = 1024 * 1024 * 1024;

/// What one file costs the quota at least: **4 KiB**, the common filesystem block. The quota bounds what
/// the directory takes on disk and the entries the store's account holds in memory, not just payload
/// bytes — an 8-byte blob still takes a block, an inode and an account entry, so without a floor a
/// 160,000-byte quota admitted 20,000 files (#609's review, round 2). A filesystem with larger blocks
/// (or per-file overhead past one block) is under-counted by the difference; one with smaller blocks
/// over-counts, which is safe.
pub const BLOB_FILE_MIN_COST: u64 = 4096;

/// The bytes a blob of `len` costs the quota: its length, and at least [`BLOB_FILE_MIN_COST`].
fn file_cost(len: u64) -> u64 {
    len.max(BLOB_FILE_MIN_COST)
}

/// RPC kind for peer blob fetch: 32-byte id in, blob bytes (or empty for miss) out.
pub const BLOB_FETCH_KIND: &str = "reason.blob.fetch";

/// Capability advertised by nodes running [`spawn_blob_server`].
const BLOB_CAP_NS: &str = "reason";
const BLOB_CAP_NAME: &str = "blob-cache";

// ── Identity ─────────────────────────────────────────────────────────────────

/// Content address of a blob — its SHA-256. Equality of ids is equality of bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct BlobId(pub [u8; 32]);

impl BlobId {
    /// The content address of `bytes`.
    pub fn of(bytes: &[u8]) -> Self {
        Self(Sha256::digest(bytes).into())
    }

    /// Lowercase 64-hex form (also the on-disk filename).
    pub fn to_hex(&self) -> String {
        self.0.iter().map(|b| format!("{b:02x}")).collect()
    }

    /// Parse a 64-hex string; `None` on wrong length or non-hex.
    pub fn from_hex(s: &str) -> Option<Self> {
        if s.len() != 64 {
            return None;
        }
        let mut out = [0u8; 32];
        for (i, chunk) in s.as_bytes().chunks(2).enumerate() {
            let hi = (chunk[0] as char).to_digit(16)?;
            let lo = (chunk[1] as char).to_digit(16)?;
            out[i] = ((hi << 4) | lo) as u8;
        }
        Some(Self(out))
    }
}

impl fmt::Display for BlobId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.to_hex())
    }
}

// ── Local store ──────────────────────────────────────────────────────────────

/// What one node's disk holds for a blob id.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum LocalRead {
    /// No file for it.
    Absent,
    /// A copy that matches its content address.
    Valid(Bytes),
    /// A copy that no longer matches its address — damage at rest (or a partial legacy write).
    Damaged(Bytes),
}

/// Filesystem content-addressed blob store. One file per blob, named by its hex id.
///
/// No locks: writes are **complete-or-absent** (uniquely-named temp file + rename — the
/// `FsLibrarySource` discipline), so a concurrent reader never observes a partial blob — though not
/// crash-durable (no fsync; a crash can leave a short file, which reads as damaged and is repaired by
/// the next put of the right bytes),
/// and reads verify the hash: [`get`](FsBlobStore::get) never returns bad data, and [`read`](FsBlobStore::read)
/// says when a copy on disk is damaged rather than absent.
///
/// **Bounded.** The store holds at most [`quota_bytes`](FsBlobStore::quota_bytes) in total
/// ([`DEFAULT_BLOB_QUOTA_BYTES`] unless [`open_with_quota`](FsBlobStore::open_with_quota) says
/// otherwise), accounted **per digest**: every blob-named file at open, plus each new digest put since,
/// counted once, each at its length and at least `BLOB_FILE_MIN_COST` (4096 bytes, one block). A digest is reserved before its first write — a put of a digest already on disk or
/// already being written by another put reserves nothing — so concurrent puts of one blob count it once,
/// and puts of different blobs cannot together pass the bound; a reservation that never reached the disk
/// is released on every failure path. A put that would pass the bound is refused with
/// `ErrorKind::QuotaExceeded` before anything is written. Replacing a damaged copy costs its growth — and a repair
/// that does not grow usage is admitted even past the bound — and a failed repair gives its growth back.
///
/// **What the account does not see.** A file added or deleted behind the store's back is credited at the
/// next open, not before: the account is a view of what *this store* wrote, rescanned only at open (a
/// rescan on every refusal would make each put at the bound a directory walk). One store per directory —
/// `.tmp-*` files are removed at open as abandoned, which would fail another live store's write. Nothing
/// here evicts: what to drop is the operator's decision, and the files are named by their content address.
#[derive(Debug)]
pub struct FsBlobStore {
    dir: PathBuf,
    quota_bytes: u64,
    /// The per-digest account (lock-order row 58): a leaf, held for a map update, never across I/O.
    account: Mutex<Account>,
}

/// What the store has counted against its quota.
#[derive(Debug, Default)]
struct Account {
    /// The bytes counted: the sum of every entry's `len`.
    used: u64,
    held: HashMap<BlobId, Held>,
}

/// One digest's place in the account.
#[derive(Debug, Clone, Copy)]
struct Held {
    /// The bytes counted for it: its [`file_cost`], at least one block.
    len: u64,
    /// Puts writing it now.
    writers: u32,
    /// A put of it has reached the disk (or it was there at open).
    on_disk: bool,
    /// The bytes counted for the copy on disk ([`file_cost`] of it), `0` while none is: what `len` falls back to
    /// when the last writer leaves — a failed repair leaves the damaged copy where it was, and releases the growth
    /// it reserved over it (the engineering review of 2026-11-26, §9, R23).
    disk_len: u64,
}

impl FsBlobStore {
    /// Open a blob directory, creating it (and parents) if absent, bounded at
    /// [`DEFAULT_BLOB_QUOTA_BYTES`].
    pub fn open(dir: impl Into<PathBuf>) -> std::io::Result<Self> {
        Self::open_with_quota(dir, DEFAULT_BLOB_QUOTA_BYTES)
    }

    /// [`open`](Self::open) with a total bound of `quota_bytes` (`u64::MAX` for none). A quota of `0`
    /// is refused by name (`InvalidInput`): it would store nothing, and *no bound* is spelled
    /// `u64::MAX`, not `0`. Counts what the directory already holds — every file named by a blob id
    /// — so a reopened store starts from its real size; a put past the bound is
    /// `ErrorKind::QuotaExceeded`.
    pub fn open_with_quota(dir: impl Into<PathBuf>, quota_bytes: u64) -> std::io::Result<Self> {
        if quota_bytes == 0 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "a blob quota of 0 stores nothing; pass u64::MAX for no bound",
            ));
        }
        let dir = dir.into();
        mycelium::owner_only::create_dir_all(&dir)?;
        let mut account = Account::default();
        for entry in std::fs::read_dir(&dir)? {
            let entry = entry?;
            let Ok(m) = entry.metadata() else { continue };
            if !m.is_file() {
                continue;
            }
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if name.starts_with(".tmp-") {
                // A temp file at open was left by a write that never renamed it (a crash): abandoned by
                // definition. Removed; counted only if it cannot be.
                if std::fs::remove_file(entry.path()).is_err() {
                    account.used = account.used.saturating_add(file_cost(m.len()));
                }
            } else if let Some(id) = BlobId::from_hex(&name) {
                account.used = account.used.saturating_add(file_cost(m.len()));
                account.held.insert(id, Held { len: file_cost(m.len()), writers: 0, on_disk: true, disk_len: file_cost(m.len()) });
            }
        }
        mycelium::owner_only::close_files(&dir, |name| BlobId::from_hex(name).is_some());
        Ok(Self { dir, quota_bytes, account: Mutex::new(account) })
    }

    /// The total bound, in bytes (`u64::MAX` is none).
    pub fn quota_bytes(&self) -> u64 {
        self.quota_bytes
    }

    /// The bytes held, as the store accounts them: the files at open plus each digest put since, once.
    pub fn used_bytes(&self) -> u64 {
        self.lock_account().used
    }

    fn lock_account(&self) -> MutexGuard<'_, Account> {
        self.account.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Join the writers of `id`, reserving what it adds to the account: its length for a digest the
    /// account does not hold, its growth for a copy being repaired, nothing for one already held or
    /// already being written. `Err(used)` when that would pass the bound — and then nothing is joined. A write
    /// that adds nothing is never refused, even past the bound (a smaller quota at reopen): a repair that does not
    /// grow usage leaves the store no fuller, and refusing it left the damage in place (R23).
    fn begin_write(&self, id: BlobId, len: u64) -> Result<(), u64> {
        let mut a = self.lock_account();
        let counted = a.held.get(&id).map_or(0, |h| h.len);
        let growth = len.saturating_sub(counted);
        if growth > 0 {
            a.used = a.used.checked_add(growth).filter(|t| *t <= self.quota_bytes).ok_or(a.used)?;
        }
        let h = a.held.entry(id).or_insert(Held { len: 0, writers: 0, on_disk: false, disk_len: 0 });
        h.len = h.len.max(len);
        h.writers += 1;
        Ok(())
    }

    /// Leave the writers of `id`. On success the digest is on disk, counted at its length. When the last writer
    /// leaves, the account comes back to what is on disk: a digest that never reached it releases its whole
    /// reservation; one that did — a repair, failed or not — is counted at the copy there, so a failed repair
    /// releases the growth it reserved and a larger damaged copy replaced gives back the difference.
    fn end_write(&self, id: BlobId, len: u64, ok: bool) {
        let mut a = self.lock_account();
        let Some(mut h) = a.held.get(&id).copied() else { return };
        h.writers = h.writers.saturating_sub(1);
        if ok {
            h.on_disk = true;
            h.disk_len = len;
        }
        if h.writers == 0 {
            if !h.on_disk {
                a.used = a.used.saturating_sub(h.len);
                a.held.remove(&id);
                return;
            }
            if h.len > h.disk_len {
                a.used = a.used.saturating_sub(h.len - h.disk_len);
                h.len = h.disk_len;
            }
        }
        a.held.insert(id, h);
    }

    fn path_of(&self, id: &BlobId) -> PathBuf {
        self.dir.join(id.to_hex())
    }

    /// Store `bytes`, returning their content address. Idempotent — storing bytes the store already
    /// holds is a no-op returning the same id, at the cost of reading the existing copy to compare (a
    /// copy that differs is damaged and is replaced). Rejects blobs over
    /// [`MAX_BLOB_BYTES`] with `InvalidInput` (they could never travel the mesh), and a blob that
    /// would take the store past its quota with `QuotaExceeded` — before anything is written. The
    /// account is per digest (see the type's doc): racing puts of one blob count it once.
    pub fn put(&self, bytes: &[u8]) -> std::io::Result<BlobId> {
        if bytes.len() > MAX_BLOB_BYTES {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                format!("blob is {} bytes; the single-frame ceiling is {MAX_BLOB_BYTES}", bytes.len()),
            ));
        }
        let id = BlobId::of(bytes);
        let path = self.path_of(&id);
        // A copy holding exactly these bytes is a no-op. Anything else at the path — damaged, truncated,
        // unreadable — is replaced: returning early because a file existed left damage unrepairable (S5).
        // The check compares the length first and the bytes only on a match — no second hash.
        let existing = std::fs::metadata(&path).ok().filter(|m| m.is_file()).map(|m| m.len());
        if existing == Some(bytes.len() as u64) && std::fs::read(&path).is_ok_and(|existing| existing == bytes) {
            return Ok(id);
        }
        // Reserved per digest before the write (nothing for a digest held or being written), released by
        // the last failing writer of a digest that never reached the disk.
        let len = bytes.len() as u64;
        let cost = file_cost(len);
        if let Err(used) = self.begin_write(id, cost) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::QuotaExceeded,
                format!("blob is {len} bytes; the store holds {used} of its {} byte quota", self.quota_bytes),
            ));
        }
        static TMP_SEQ: AtomicU64 = AtomicU64::new(0);
        let tmp = self.dir.join(format!(
            ".tmp-{}-{}-{}",
            id.to_hex(),
            std::process::id(),
            TMP_SEQ.fetch_add(1, Ordering::Relaxed),
        ));
        let written = mycelium::owner_only::write(&tmp, bytes).and_then(|()| std::fs::rename(&tmp, &path));
        if written.is_err() {
            let _ = std::fs::remove_file(&tmp);
        }
        self.end_write(id, cost, written.is_ok());
        written.map(|()| id)
    }

    /// Read the blob for `id`, verifying the content address. A hash mismatch (disk
    /// corruption, partial legacy write) is a miss — `None` + a warning, never bad bytes.
    /// [`read`](Self::read) says which.
    pub fn get(&self, id: &BlobId) -> Option<Bytes> {
        match self.read(id) {
            LocalRead::Valid(bytes) => Some(bytes),
            LocalRead::Absent | LocalRead::Damaged(_) => None,
        }
    }

    /// Read the blob for `id`, saying whether a copy is absent, valid, or **damaged** — present on disk
    /// but no longer matching its content address. Damage is not absence: it is evidence a reader must be
    /// able to see (realignment repairs S5).
    pub fn read(&self, id: &BlobId) -> LocalRead {
        let bytes = match std::fs::read(self.path_of(id)) {
            Ok(b) => b,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return LocalRead::Absent,
            // EIO, EACCES, a directory where the file should be: the copy is there and cannot be read —
            // damage at rest, not absence (an `Absent` would be the retriable miss, forever).
            Err(e) => {
                warn!(id = %id, error = %e, "blob present but unreadable — damaged at rest");
                return LocalRead::Damaged(Bytes::new());
            }
        };
        if BlobId::of(&bytes) != *id {
            warn!(id = %id, "blob failed content verification on read — damaged at rest");
            return LocalRead::Damaged(Bytes::from(bytes));
        }
        LocalRead::Valid(Bytes::from(bytes))
    }

    /// Whether a file for `id` exists (unverified presence check).
    pub fn contains(&self, id: &BlobId) -> bool {
        self.path_of(id).exists()
    }
}

// ── Mesh serving ─────────────────────────────────────────────────────────────

/// RAII handle for a running blob server. Dropping it retracts the `reason/blob-cache`
/// capability and aborts the fetch loop.
pub struct BlobServerHandle {
    _cap: CapabilityReg,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for BlobServerHandle {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// What the stock blob server answers for a copy that is damaged on its disk: non-empty, and the content
/// address of nothing a blob id could name, so a requester reads it as corrupt evidence (S5).
pub const DAMAGED_REPLY: &[u8] = b"mycelium-reason: the holder's copy of this blob is damaged at rest";

/// Advertise this node as a blob provider and serve [`BLOB_FETCH_KIND`] RPCs against
/// `store`. Reply is the blob bytes, [`DAMAGED_REPLY`] for a copy damaged on disk, or **empty bytes**
/// for a miss / malformed id —
/// unambiguous because the one blob whose bytes ARE empty (id = SHA-256 of `""`) is
/// never fetched over the mesh: [`MeshBlobStore::get`] answers it from the content
/// address alone (the LangGraph checkpointer stores `None` channel values as exactly
/// this blob, so the degenerate case is a real path, not a curiosity).
pub fn spawn_blob_server(agent: &Arc<GossipAgent>, store: Arc<FsBlobStore>) -> BlobServerHandle {
    let cap = agent
        .capabilities()
        .advertise_capability(Capability::new(BLOB_CAP_NS, BLOB_CAP_NAME), Duration::from_secs(30));
    let service = agent.service();
    let mut rx = service.rpc_rx(BLOB_FETCH_KIND);
    let task = tokio::spawn(async move {
        while let Some(req) = rx.recv().await {
            let payload = req.payload();
            // A damaged copy is answered with `DAMAGED_REPLY`, which no content address matches, so the
            // requester counts it as corrupt rather than as a miss — whatever the damage left behind (a file
            // truncated to nothing would otherwise be the empty "miss"; one grown past the frame cap would
            // never arrive). An absent copy is the empty reply, as before (S5).
            let reply = match <[u8; 32]>::try_from(payload.as_ref()) {
                Ok(id) => match store.read(&BlobId(id)) {
                    LocalRead::Valid(bytes) => bytes,
                    LocalRead::Damaged(_) => Bytes::from_static(DAMAGED_REPLY),
                    LocalRead::Absent => Bytes::new(),
                },
                Err(_) => Bytes::new(),
            };
            service.rpc_respond(&req, reply);
        }
    });
    BlobServerHandle { _cap: cap, task }
}

// ── Mesh fetching ────────────────────────────────────────────────────────────

/// What one provider's reply to a blob fetch says.
#[derive(Clone, Debug, PartialEq, Eq)]
enum ReplyOutcome {
    /// The blob: its bytes match the content address.
    Valid,
    /// Empty: the provider does not hold it.
    Miss,
    /// Bytes that fail the content address — a damaged copy ([`DAMAGED_REPLY`]) or a forgery.
    Corrupt,
}

/// Refusal reasons that waiting does not undo: an envelope that is malformed, mismatched, unsigned or badly signed; a
/// removed member; a denied action or authority not established; a malformed call. Any other reason — an unknown signer
/// or a marker not yet gossiped, capacity, a timeout, a reason this version does not know — is
/// treated as transient: retried within the caller's deadline rather than ending the wait (#564's review).
const PERMANENT_REFUSALS: &[&str] = &[
    "malformed", "via_mismatch", "unsigned", "bad_signature", "removed",
    "action_denied", "authority_not_established", "malformed_call", "caller_context_too_large",
];

/// Whether a refusal passes by itself.
fn transient(reason: &str) -> bool {
    !PERMANENT_REFUSALS.contains(&reason)
}

/// Classify one reply, by its content address. A holder's refusal is no reply: it comes as [`RpcError::Refused`].
fn reply_outcome(bytes: &[u8], id: &BlobId) -> ReplyOutcome {
    if bytes.is_empty() {
        ReplyOutcome::Miss
    } else if BlobId::of(bytes) == *id {
        ReplyOutcome::Valid
    } else {
        ReplyOutcome::Corrupt
    }
}

/// Why [`MeshBlobStore::fetch`] did not return a blob.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BlobMiss {
    /// No provider holds it — every one answered *miss*, or there is none. Transient while blobs propagate.
    NotFound,
    /// At least one provider could not be reached (timeout or transport error) or refused for now (its RPC layer
    /// answered for it with a transient reason, #564), and none served it. Transient.
    Unavailable,
    /// Every copy anyone could serve — local or a provider's reply — fails the content address, and no
    /// provider was unreachable or merely lacked it. Not transient: damage or forgery, which waiting does
    /// not undo.
    Corrupt,
    /// Every holder that could be asked refused, for a reason waiting does not undo (a removed member, a denied
    /// action, a bad envelope — the private `PERMANENT_REFUSALS`), and none could not be reached or merely lacked it. Not
    /// transient; the route answers 403 `refused` (#564's review: *authorization refusal stays distinguishable*).
    Refused,
}

impl BlobMiss {
    fn classify(corrupt: usize, unreachable: usize, missed: usize, refused: usize) -> Self {
        if unreachable > 0 {
            Self::Unavailable
        } else if missed > 0 {
            Self::NotFound
        } else if refused > 0 {
            Self::Refused // a refusing holder may hold a good copy, so a refusal outranks corrupt evidence
        } else if corrupt > 0 {
            Self::Corrupt
        } else {
            Self::NotFound
        }
    }

    /// The wire name the gateway route answers with.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::NotFound => "not_found",
            Self::Unavailable => "unavailable",
            Self::Corrupt => "corrupt",
            Self::Refused => "refused",
        }
    }
}

/// Local-first, mesh-fallback blob store: `get` serves a local hit, else asks each
/// `reason/blob-cache` provider in turn, verifies the reply against the content
/// address, and write-back caches it locally.
#[derive(Clone)]
pub struct MeshBlobStore {
    agent: Arc<GossipAgent>,
    local: Arc<FsBlobStore>,
    fetch_timeout: Duration,
}

impl MeshBlobStore {
    pub fn new(agent: Arc<GossipAgent>, local: Arc<FsBlobStore>, fetch_timeout: Duration) -> Self {
        Self { agent, local, fetch_timeout }
    }

    /// The local tier (write-back cache target).
    pub fn local(&self) -> &Arc<FsBlobStore> {
        &self.local
    }

    /// Store locally. Peers fetch it from here once this node runs [`spawn_blob_server`].
    pub fn put(&self, bytes: &[u8]) -> std::io::Result<BlobId> {
        self.local.put(bytes)
    }

    /// Local hit, else fetch from mesh providers. Every mesh reply is verified against
    /// the content address before being cached or returned — providers are untrusted.
    ///
    /// The **empty blob** (id = SHA-256 of `""`) is answered from the address alone:
    /// its bytes are fully determined by its id, and it *cannot* travel the fetch RPC,
    /// whose empty reply means "miss". Serializers do mint it (a typed `None` payload
    /// serializes to zero bytes), so this is a load-bearing case.
    pub async fn get(&self, id: &BlobId) -> Option<Bytes> {
        self.fetch(id).await.ok()
    }

    /// [`get`](Self::get), saying **why** a blob is not returned (realignment repairs S5: *"absence,
    /// temporary unavailability, authorization refusal and corrupt content stay distinguishable"*).
    ///
    /// **Corrupt** only when every copy currently on offer is bad — this node's and every **advertised**
    /// provider's (a holder offline past its capability lease is not counted): some copy (local, or a provider's
    /// reply) failed the content address, no provider was unreachable, and none merely lacked it. One bad
    /// provider beside an honest one that has not received the blob yet is **not found** — retriable — so
    /// a single faulty or hostile node cannot turn a blob that is still spreading into a permanent failure.
    /// Otherwise **unavailable** if a provider could not be reached, else **not found**.
    pub async fn fetch(&self, id: &BlobId) -> Result<Bytes, BlobMiss> {
        if *id == BlobId::of(&[]) {
            return Ok(Bytes::new());
        }
        // A damaged local copy counts as corrupt evidence, like a provider serving bad bytes.
        let mut corrupt = match self.local.read(id) {
            LocalRead::Valid(bytes) => return Ok(bytes),
            LocalRead::Damaged(_) => 1usize,
            LocalRead::Absent => 0,
        };
        let local_damaged = corrupt > 0;
        let providers = self.agent.capabilities().resolve(&CapFilter::new(BLOB_CAP_NS, BLOB_CAP_NAME));
        let me = self.agent.node_id().clone();
        let (mut unreachable, mut missed, mut refused) = (0usize, 0usize, 0usize);
        let mut asked: Vec<String> = Vec::new(); // who answered what, for the miss log (#563)
        for (node, _) in providers {
            if node == me {
                continue; // self is the local tier, already missed
            }
            let reply = self
                .agent
                .service()
                .rpc_call(node.clone(), BLOB_FETCH_KIND, Bytes::copy_from_slice(&id.0), self.fetch_timeout)
                .await;
            match reply.as_ref().map(|bytes| reply_outcome(bytes, id)) {
                Ok(ReplyOutcome::Valid) => {
                    let bytes = reply.expect("a valid outcome is an Ok reply");
                    if let Err(e) = self.local.put(&bytes) {
                        warn!(id = %id, error = %e, "write-back cache of mesh blob failed");
                    }
                    return Ok(bytes);
                }
                Ok(ReplyOutcome::Corrupt) => {
                    corrupt += 1;
                    asked.push(format!("{node}=corrupt"));
                    warn!(id = %id, provider = %node, "mesh blob failed content verification — trying next provider");
                }
                Err(RpcError::Refused(said)) => {
                    // The holder's node answered for it, so its store was never asked (#564). A refusal that
                    // passes as gossip converges (an unknown signer, a marker not yet seen) is a holder that could
                    // not be asked yet; any other holds until something changes.
                    if transient(&said.reason) { unreachable += 1 } else { refused += 1 }
                    asked.push(format!("{node}=refused({})", said.reason));
                }
                Ok(ReplyOutcome::Miss) => { missed += 1; asked.push(format!("{node}=miss")); } // it does not hold it (yet)
                Err(e) => { unreachable += 1; asked.push(format!("{node}=unreachable({e})")); } // it may
            }
        }
        let miss = BlobMiss::classify(corrupt, unreachable, missed, refused);
        // Which not-found case this was — no other provider resolved, or each answered miss — is what #563 could not
        // tell from a CI failure. Debug: a retriable miss is a state clients poll through, one line per poll per blob.
        debug!(id = %id, reason = miss.as_str(), local_damaged,
               providers = if asked.is_empty() { "none resolved besides this node".to_string() } else { asked.join(", ") },
               "blob fetch missed");
        Err(miss)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mycelium::NodeId;

    fn store() -> (tempfile::TempDir, FsBlobStore) {
        let dir = tempfile::tempdir().unwrap();
        let s = FsBlobStore::open(dir.path()).unwrap();
        (dir, s)
    }

    /// The digest stays what it is, whatever version of `sha2` computes it: taken with 0.10.9.
    #[test]
    fn a_blobs_address_is_pinned() {
        assert_eq!(BlobId::of(b"hello blob").to_hex(), "e997afd18e5f6be004fc193aed2c90291e68ab2c7599a62538c935b7fca6ab0f");
    }

    /// A reply is a blob, a miss or a damaged copy, by its content address alone, whatever words it holds; a refusal is none of them (#564).
    #[test]
    fn a_reply_is_judged_by_its_address_and_a_refusal_by_its_reason() {
        let id = BlobId::of(b"payload");
        assert_eq!(reply_outcome(b"payload", &id), ReplyOutcome::Valid);
        assert_eq!(reply_outcome(b"", &id), ReplyOutcome::Miss);
        assert_eq!(reply_outcome(DAMAGED_REPLY, &id), ReplyOutcome::Corrupt);
        assert_eq!(reply_outcome(b"forged", &id), ReplyOutcome::Corrupt);
        let like_a_refusal = br#"{"error":"caller context refused: removed","reason":"removed"}"#;
        assert_eq!(reply_outcome(like_a_refusal, &id), ReplyOutcome::Corrupt);
        assert_eq!(reply_outcome(like_a_refusal, &BlobId::of(like_a_refusal)), ReplyOutcome::Valid);
        for (reason, passes) in [("unknown_signer", true), ("at_capacity", true), ("removed", false), ("action_denied", false)] {
            assert_eq!(transient(reason), passes, "{reason}");
        }
    }

    /// A holder that refuses for good is named as one by the fetch; one that refuses for now is a holder that could not be asked.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_fetch_tells_a_refusing_holder_from_one_that_cannot_be_asked() {
        let (pa, pb) = (mycelium::test_util::alloc_port(), mycelium::test_util::alloc_port());
        let node = |port: u16, peer: u16| {
            let mut cfg = mycelium::GossipConfig::default();
            cfg.bind_port = port;
            cfg.bootstrap_peers = vec![NodeId::new("127.0.0.1", peer).unwrap()];
            Arc::new(GossipAgent::new(NodeId::new("127.0.0.1", port).unwrap(), cfg))
        };
        let (asker, holder) = (node(pa, pb), node(pb, pa));
        asker.start().await.unwrap();
        holder.start().await.unwrap();
        let _ad = holder.capabilities().advertise_capability(Capability::new(BLOB_CAP_NS, BLOB_CAP_NAME), Duration::from_secs(30));
        let (h, mut rx) = (Arc::clone(&holder), holder.service().rpc_rx(BLOB_FETCH_KIND));
        let (forever, passing) = (BlobId::of(b"forever"), BlobId::of(b"passing"));
        let permanent = forever.0;
        tokio::spawn(async move {
            while let Some(req) = rx.recv().await {
                let reason = if req.payload()[..] == permanent[..] { "action_denied" } else { "at_capacity" };
                h.service().rpc_refuse(&req, reason, "no");
            }
        });
        let (_d, s) = store();
        let mesh = MeshBlobStore::new(Arc::clone(&asker), Arc::new(s), Duration::from_secs(5));
        let mut got = (None, None);
        for _ in 0..200 {
            got = (mesh.fetch(&forever).await.err(), mesh.fetch(&passing).await.err());
            if got.0 != Some(BlobMiss::NotFound) && got.1 != Some(BlobMiss::NotFound) { break; } // the capability has arrived
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        asker.shutdown().await;
        holder.shutdown().await;
        assert_eq!(got, (Some(BlobMiss::Refused), Some(BlobMiss::Unavailable)));
    }

    #[test]
    fn roundtrip_and_idempotency() {
        let (_d, s) = store();
        let id = s.put(b"payload").unwrap();
        assert_eq!(id, BlobId::of(b"payload"));
        assert_eq!(s.get(&id).unwrap().as_ref(), b"payload");
        assert!(s.contains(&id));
        // Idempotent: same bytes, same id, still one file.
        assert_eq!(s.put(b"payload").unwrap(), id);
    }

    #[test]
    fn hex_roundtrip() {
        let id = BlobId::of(b"x");
        assert_eq!(BlobId::from_hex(&id.to_hex()), Some(id));
        assert_eq!(BlobId::from_hex("zz"), None);
        assert_eq!(BlobId::from_hex(&"g".repeat(64)), None);
        assert_eq!(format!("{id}"), id.to_hex());
    }

    /// Post-360 row H: the store is bounded. A put past the quota is refused by name before anything is
    /// written and reserves nothing; a blob already held costs nothing; a reopened store counts its
    /// files; replacing a damaged copy costs only the growth. (Seen failing first as a missing method —
    /// the store had a per-blob ceiling and no total.)
    #[test]
    fn a_store_refuses_a_put_past_its_quota_and_counts_what_it_holds() {
        let dir = tempfile::tempdir().unwrap();
        let s = FsBlobStore::open_with_quota(dir.path(), 10_096).unwrap();
        assert_eq!((s.quota_bytes(), s.used_bytes()), (10_096, 0));
        let a = s.put(&[1u8; 6000]).unwrap();
        assert_eq!(s.used_bytes(), 6000, "a blob above one block costs its length");
        let err = s.put(&[2u8; 5000]).unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::QuotaExceeded, "{err}");
        assert_eq!(s.used_bytes(), 6000, "a refused put reserves nothing");
        assert!(!s.contains(&BlobId::of(&[2u8; 5000])), "and writes nothing");
        assert_eq!(s.put(&[1u8; 6000]).unwrap(), a, "a blob already held costs nothing");
        assert_eq!(s.used_bytes(), 6000);
        assert!(s.put(&[3u8; 100]).is_ok(), "a 100-byte blob costs one block: 6000 + 4096 is exactly the quota");
        assert_eq!(s.used_bytes(), 10_096);
        assert_eq!(s.put(&[4u8; 1]).unwrap_err().kind(), std::io::ErrorKind::QuotaExceeded, "a 1-byte blob still costs a block");

        // Damage a copy behind the store's back; a reopened store counts the files it finds (each at least a
        // block), and repairing the copy costs only the growth.
        std::fs::write(s.path_of(&a), b"rot").unwrap();
        let s2 = FsBlobStore::open_with_quota(dir.path(), 10_096).unwrap();
        assert_eq!(s2.used_bytes(), 2 * 4096, "reopening counts the blob-named files on disk, a block each");
        assert_eq!(s2.put(&[1u8; 6000]).unwrap(), a);
        assert_eq!(s2.used_bytes(), 6000 + 4096, "the repair cost its growth over the block it was counted at");
        assert_eq!(s2.read(&a), LocalRead::Valid(Bytes::from(vec![1u8; 6000])));

        // A zero quota is refused by name; the default is the documented constant; MAX is no bound.
        assert_eq!(FsBlobStore::open_with_quota(dir.path(), 0).unwrap_err().kind(), std::io::ErrorKind::InvalidInput);
        assert_eq!(FsBlobStore::open(dir.path()).unwrap().quota_bytes(), DEFAULT_BLOB_QUOTA_BYTES);
        let unbounded = FsBlobStore::open_with_quota(dir.path(), u64::MAX).unwrap();
        assert!(unbounded.put(&[5u8; 1000]).is_ok());
    }

    #[test]
    fn concurrent_puts_of_one_digest_reserve_it_once() {
        let dir = tempfile::tempdir().unwrap();
        let s = Arc::new(FsBlobStore::open_with_quota(dir.path(), u64::MAX).unwrap());
        // 64 rounds of one new 256 KiB blob put by 16 threads released together. One overlap between a
        // presence check and another thread's rename is enough to inflate the account.
        for round in 0..64u32 {
            let blob: Arc<Vec<u8>> = Arc::new((0..256 * 1024u32).map(|i| (i ^ round) as u8).collect());
            let start = Arc::new(std::sync::Barrier::new(16));
            let workers: Vec<_> = (0..16)
                .map(|_| {
                    let (s, blob, start) = (Arc::clone(&s), Arc::clone(&blob), Arc::clone(&start));
                    std::thread::spawn(move || {
                        start.wait();
                        s.put(&blob).unwrap();
                    })
                })
                .collect();
            for w in workers {
                w.join().unwrap();
            }
        }
        let on_disk: u64 = std::fs::read_dir(dir.path())
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_str().and_then(BlobId::from_hex).is_some())
            .map(|e| e.metadata().unwrap().len())
            .sum();
        assert_eq!(on_disk, 64 * 256 * 1024, "one file per blob");
        assert_eq!(s.used_bytes(), on_disk, "the account is what is on disk, not N×len");
    }

    /// Review round 1, finding 2: every failure path releases its reservation. A write into a directory
    /// that refuses it leaves the account where it was. (A pin: 461da69f released on this path too.)
    #[cfg(unix)]
    #[test]
    fn a_failed_write_releases_its_reservation() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let s = FsBlobStore::open_with_quota(dir.path(), 2 * 4096).unwrap();
        s.put(&[1u8; 100]).unwrap();
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o555)).unwrap();
        let failed = s.put(&[2u8; 100]);
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(failed.is_err(), "a read-only directory refuses the write");
        assert_eq!(s.used_bytes(), 4096, "the failed write released what it reserved");
        assert!(s.put(&[2u8; 900]).is_ok(), "and the space is there for the next put");
    }

    /// The engineering review of 2026-11-26, §9 (R23 ×2). A repair is a put over a damaged copy the account
    /// already counts. (1) A failed repair kept the growth it reserved: the account then charged a copy that
    /// never reached the disk. (2) A repair that does not grow usage was refused when the store stood at or
    /// past its quota (a smaller quota at reopen), so damage could not be repaired by writing less.
    /// Growth past the quota is still refused. (Failed first: 6000 after the failed repair, then
    /// `QuotaExceeded` for the shrinking one.)
    #[cfg(unix)]
    #[test]
    fn a_repair_releases_its_growth_on_failure_and_a_shrinking_repair_passes_at_quota() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let s = FsBlobStore::open_with_quota(dir.path(), 3 * 4096).unwrap();
        let a = s.put(&[1u8; 6000]).unwrap();
        std::fs::write(s.path_of(&a), b"rot").unwrap();
        let s = FsBlobStore::open_with_quota(dir.path(), 3 * 4096).unwrap();
        assert_eq!(s.used_bytes(), 4096, "the damaged copy is counted at a block");
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o555)).unwrap();
        let failed = s.put(&[1u8; 6000]);
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(failed.is_err(), "a read-only directory refuses the repair");
        assert_eq!(s.used_bytes(), 4096, "the failed repair released its growth: the damaged copy is what is on disk");
        assert_eq!(s.put(&[1u8; 6000]).unwrap(), a);
        assert_eq!(s.used_bytes(), 6000, "a later repair costs its growth once");

        // A larger damaged copy, reopened under a quota it already passes: the repair writes less, so it passes.
        std::fs::write(s.path_of(&a), vec![9u8; 20_000]).unwrap();
        let s = FsBlobStore::open_with_quota(dir.path(), 3 * 4096).unwrap();
        assert_eq!(s.used_bytes(), 20_000, "past the quota at open");
        assert_eq!(s.put(&[1u8; 6000]).unwrap(), a, "a repair that does not grow usage is not refused");
        assert_eq!(s.used_bytes(), 6000, "and the account shrinks to the repaired copy");
        assert_eq!(s.read(&a), LocalRead::Valid(Bytes::from(vec![1u8; 6000])));
        // Growth past the quota is still refused, fail-closed.
        assert_eq!(s.put(&[2u8; 7000]).unwrap_err().kind(), std::io::ErrorKind::QuotaExceeded);
        assert_eq!(s.used_bytes(), 6000);
    }

    /// Review round 1, finding 7: a `.tmp-*` file left by a crash is abandoned by definition — removed at
    /// open, so it is neither counted against nor hidden from the quota.
    #[test]
    fn an_abandoned_temp_file_is_removed_at_open() {
        let dir = tempfile::tempdir().unwrap();
        let stale = dir.path().join(format!(".tmp-{}-1-0", BlobId::of(b"x").to_hex()));
        std::fs::write(&stale, vec![0u8; 500]).unwrap();
        let s = FsBlobStore::open_with_quota(dir.path(), 1000).unwrap();
        assert!(!stale.exists(), "removed at open");
        assert_eq!(s.used_bytes(), 0);
    }

    /// Round 2 of #609's review, finding 3: an 8-byte blob cost 8 bytes of quota but a disk block, an
    /// inode and an account entry — a 160,000-byte quota admitted 20,000 files. Each file costs at least
    /// one 4 KiB block.
    #[test]
    fn a_tiny_blob_costs_a_block() {
        let (_d, s) = store();
        s.put(&[1u8; 8]).unwrap();
        assert_eq!(s.used_bytes(), 4096, "an 8-byte blob costs a block");
    }

    #[test]
    fn oversize_rejected() {
        let (_d, s) = store();
        let big = vec![0u8; MAX_BLOB_BYTES + 1];
        let err = s.put(&big).unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::InvalidInput);
        // The exact ceiling is accepted.
        assert!(s.put(&vec![0u8; MAX_BLOB_BYTES]).is_ok());
    }

    /// S5: why a blob is missing. Corrupt only when no copy currently on offer could still serve is good — not when one
    /// bad provider sits beside one that simply has not received it (the review of #542, finding 1).
    #[test]
    fn a_miss_is_classified_by_its_worst_evidence() {
        assert_eq!(BlobMiss::classify(0, 0, 0, 0), BlobMiss::NotFound, "no copy and no provider");
        assert_eq!(BlobMiss::classify(0, 0, 2, 0), BlobMiss::NotFound, "every provider answered miss");
        assert_eq!(BlobMiss::classify(0, 2, 0, 0), BlobMiss::Unavailable, "a provider that could not be reached may hold it");
        assert_eq!(BlobMiss::classify(1, 0, 0, 0), BlobMiss::Corrupt, "every copy anyone could serve is bad");
        assert_eq!(BlobMiss::classify(1, 0, 1, 0), BlobMiss::NotFound, "an honest provider may still receive it");
        assert_eq!(BlobMiss::classify(1, 3, 0, 0), BlobMiss::Unavailable, "an unreachable provider may hold a good copy");
        // #564: a permanent refusal from every holder that could be asked is its own answer; a transient one counts
        // with the unreachable; a miss or an unreachable holder beside a refusal keeps the wait going.
        assert_eq!(BlobMiss::classify(0, 0, 0, 2), BlobMiss::Refused, "every holder refused, for good");
        assert_eq!(BlobMiss::classify(1, 0, 0, 1), BlobMiss::Refused, "a refusing holder may hold a good copy");
        assert_eq!(BlobMiss::classify(0, 0, 1, 1), BlobMiss::NotFound, "one lacks it, one refused: it may yet arrive");
        assert_eq!(BlobMiss::classify(0, 1, 0, 1), BlobMiss::Unavailable, "one unreachable (or refused for now)");
        assert_eq!(
            [BlobMiss::NotFound, BlobMiss::Unavailable, BlobMiss::Corrupt, BlobMiss::Refused].map(BlobMiss::as_str),
            ["not_found", "unavailable", "corrupt", "refused"]
        );
    }

    /// The second review of #542, finding 2: damage must be repairable. `put` returned early when a file
    /// existed, so writing the correct bytes over a damaged copy — the mesh write-back, or a client's
    /// re-upload — left the damage in place.
    #[test]
    fn putting_the_right_bytes_repairs_a_damaged_copy() {
        let (_d, s) = store();
        let id = s.put(b"honest bytes").unwrap();
        std::fs::write(s.path_of(&id), b"rot").unwrap();
        assert!(matches!(s.read(&id), LocalRead::Damaged(_)));
        assert_eq!(s.put(b"honest bytes").unwrap(), id);
        assert_eq!(s.read(&id), LocalRead::Valid(Bytes::from_static(b"honest bytes")));
    }

    /// The third review of #542: a copy the disk cannot read (EIO, EACCES — here a directory where the
    /// file should be) is damage at rest, not absence. It read as `Absent`, the retriable miss.
    #[test]
    fn an_unreadable_copy_is_damaged_not_absent() {
        let (_d, s) = store();
        let id = BlobId::of(b"unreadable");
        std::fs::create_dir(s.path_of(&id)).unwrap();
        assert!(matches!(s.read(&id), LocalRead::Damaged(_)));
    }

    #[test]
    fn corruption_returns_none() {
        let (_d, s) = store();
        let id = s.put(b"honest bytes").unwrap();
        // Corrupt the file behind the store's back.
        std::fs::write(s.path_of(&id), b"tampered").unwrap();
        assert!(s.get(&id).is_none(), "verify-on-read catches the tamper");
        assert!(s.contains(&id), "contains() is presence-only, unverified");
    }

    /// A blob is its user's alone to read, and one an earlier release left open is closed when the store is opened. Seen failing first: 0644.
    #[cfg(unix)]
    #[test]
    fn a_blob_is_its_users_alone_to_read() {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = |p: &std::path::Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        let dir = tempfile::tempdir().unwrap();
        let at = dir.path().join("blobs");
        let id = FsBlobStore::open(&at).unwrap().put(b"said").unwrap();
        let blob = at.join(id.to_hex());
        let written = mode(&blob);
        std::fs::set_permissions(&blob, std::fs::Permissions::from_mode(0o644)).unwrap();
        let _ = FsBlobStore::open(&at).unwrap();
        assert_eq!((written, mode(&blob)), (0o600, 0o600));
    }
}
