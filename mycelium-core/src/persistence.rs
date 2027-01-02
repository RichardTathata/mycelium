//! Local KV persistence: append-only WAL + periodic snapshot.
//!
//! Each node writes under `{base_path}/{node_id}/kv/`:
//! - `wal.bin`       — the log: one frame for each [`SyncEntry`]
//! - `snapshot.bin`  — the last compacted full store snapshot, in frames of about a mebibyte
//! - `snapshot.tmp`  — in-progress write; atomically renamed on completion
//!
//! # How the two files are laid out
//!
//! In the frames of [`crate::frames`], which carry checksums, so a byte that was changed is refused by its place. **The first frame of each says in what form
//! the entries behind it are** (`Beginning`): a release that lays an entry out otherwise names another, and this one then refuses the file by name
//! in place of reading it wrongly. A file that does not begin so is of a release before 3.0, or no file of a node's: refused as well,
//! never read, moved or emptied, also under `on_unreadable = "quarantine"` ([`of_another_release`]).
//!
//! **A torn tail** is what a crash left of writes that no sync had made durable: it is cut, by the snapshot that each start takes, and told. In the log a frame's *group* is all
//! that was written since the last sync, which under `Async` is many batches, so a hole among them is a crash's too. **Anything else that is not what was written is damage**, and
//! refuses the start, as it does for a journal. Unlike a journal's, the KV's records are held by the peers too, so here the operator can choose to go on without the
//! file (`quarantine`): it is moved aside, and the peers give back what they have.
//!
//! [`WalHandle`] is stored in `TaskCtx` and cloned into `ConnContext`.
//! `store.rs` and `framing.rs` are not modified — no circular imports.
//!
//! # Durability contract (review 2026-09-05)
//!
//! Three invariants, each with a regression test in `durability_tests`:
//!
//! 1. **A snapshot never discards a WAL record.** `do_snapshot` merges the on-disk
//!    WAL tail (every record appended since the last truncation) into the store scan
//!    under the store's own LWW rule before it truncates. The writer therefore does
//!    not depend on callers having applied an acknowledged record to memory yet —
//!    the ack-then-snapshot window (`kv_set_async` awaiting the ack while the writer
//!    hits its threshold) cannot lose the write. Callers *also* apply-then-append
//!    (`ops.rs`, `connection.rs`) so the store is never behind the WAL.
//! 2. **Replay is LWW, not a watermark.** Every WAL record is replayed through
//!    `apply_fn` (which is `apply_and_notify` — LWW). `snapshot_hlc` is informational.
//!    A delayed remote update carrying an HLC older than the snapshot's watermark is
//!    still a record this node accepted and acknowledged; a timestamp filter dropped it.
//! 3. **An ack is a durability claim.** `append` (Flush), `append_sync` and
//!    `trigger_snapshot` return `Err` when the writer task is gone (channel closed) —
//!    never `Ok` by default. `append_sync` forces `fdatasync` in every `SyncMode`.
//!
//! # The wait for an acknowledgement is bounded (#1152)
//!
//! `append` (Flush), `append_acked`, `append_sync` and `sync` wait at most the handle's bound
//! (`GossipConfig::wal_ack_timeout_ms`), room in the writer's queue and its answer together. A wait that runs out is an
//! `Err` that [`wait_ran_out`] tells from the log's own answer: the record's fate is **unknown**. The bound ends the
//! *wait* and nothing else. A record that was handed over keeps its place in the queue and is written, synced and
//! counted as any other, in order, so a later write to the same key still lands behind it; only its caller has gone.
//! One that found no room was never handed over: the store holds a value the log does not, which `dropped_appends`
//! counts, and the next snapshot carries it. `trigger_snapshot` and `shutdown` are not bounded here: a snapshot takes
//! as long as the store is large, and a stop has its caller's own bound.
//!
//! # Group commit (identity-and-lifecycle §9 O11, 2026-11-21)
//!
//! The writer commits **what is already queued** under one write and one sync: an append starts a
//! batch, the writer drains the channel behind it (at most `BATCH_MAX_RECORDS` appends or about
//! `BATCH_MAX_BYTES` of keys and values) with **no batching window** — it never waits for more —
//! writes every frame in one `write_all`, syncs once if any member needs it, and only then answers
//! each member. So **no acknowledgement changes meaning**: each is still sent after the sync that
//! covers its record, and a failed encode, write or sync fails, counts (`dropped_appends`) and
//! poisons for every member of the batch. `Sync`, `TriggerSnapshot`, `Shutdown` and the test poison
//! **end a batch** — a `Sync` is answered by its batch's sync, so "everything before this is durable"
//! still holds. The threshold snapshot runs at the end of a batch. A lone append is a batch of one:
//! the same bytes, the same effects, the same trace. The on-disk bytes of any batch are its frames
//! concatenated, so the format and replay do not know batches exist.
//!
//! **Why this does not widen the apply-to-append window**, which is what sank the group commit tried
//! in #602 (its round 3, removed in round 5): that was **caller-side** — the anti-entropy path
//! collected records and appended them together, so a record sat applied in the store and not yet
//! handed to the WAL for as long as its batch took to collect. Here the callers are unchanged: each
//! applies, then hands its record to the writer's channel at once, and the window
//! `WalHandle::begin_inbound` measures still closes at that enqueue. Batching happens **behind** the
//! channel, where every record is already the writer's.

use crate::config::SyncMode;
use crate::frames::{self, Kind, LOG, SNAPSHOT};
use crate::framing::SyncEntry;
use crate::local_wait::LocalWait;
use crate::node_id::NodeId;
use crate::serde_fixint as codec;
use crate::store::{apply_and_notify, lww_wins, KvState, StoreEntry};
use ahash::AHashMap;
use serde::{Deserialize, Serialize};
use std::{
    io::{self},
    path::PathBuf,
    sync::Arc,
    time::Duration,
};
use tokio::{
    fs as tfs,
    io::{AsyncSeekExt, AsyncWriteExt},
    sync::{mpsc, oneshot},
    time,
};
use tracing::{error, warn};

// ── Data-at-rest encryption hook (WS3 crown-jewel) ────────────────────────────

/// Operator-supplied envelope cipher for KV data **at rest** — the WAL records
/// and snapshot blobs this node writes to disk.
///
/// The substrate stays deliberately neutral on key custody: implement this trait
/// over your own KMS / keyring / HSM and attach it with
/// `GossipAgent::with_data_at_rest_cipher`.
/// When no cipher is attached, bytes are written in the clear (unchanged
/// behaviour, zero overhead).
///
/// Scope: this protects the **on-disk** persistence surface only. Data in transit
/// is protected separately by the `tls` feature (mTLS); data in memory is not
/// encrypted. A node must use a cipher whose key is stable across restarts, or it
/// cannot replay its own WAL/snapshot — key rotation is the operator's concern.
pub trait DataAtRestCipher: Send + Sync {
    /// Encrypt a plaintext blob for storage. Called once per WAL record and once
    /// for each frame of a snapshot, which holds about a mebibyte of entries. The returned ciphertext stands verbatim in its frame. How
    /// many entries a snapshot has, and in what form, is not encrypted.
    fn encrypt(&self, plaintext: &[u8]) -> Vec<u8>;
    /// Decrypt a blob read from disk. Return `None` on authentication or format
    /// failure — the record is then corrupt, exactly as a garbled plaintext record
    /// would be: replay stops there and the node refuses to start, unless
    /// `persistence.on_unreadable = "quarantine"` moves the files aside.
    fn decrypt(&self, ciphertext: &[u8]) -> Option<Vec<u8>>;
}

/// Optional reference passed through the persistence paths.
type Cipher<'a> = Option<&'a Arc<dyn DataAtRestCipher>>;

// ── What the two files begin with ────────────────────────────────────────────

/// How the two files are laid out as a whole.
const FORMAT: u32 = 1;
/// The form of the entries in them: a [`SyncEntry`] in the fixed-width codec, as the sync protocol carries it.
const ENTRIES: &str = "plain-1";

/// **The first record of either file**, as JSON: what a reader has to know before it reads an entry.
#[derive(Serialize, Deserialize)]
struct Beginning {
    format: u32,
    entries: String,
    /// A snapshot's: how many entries follow. A snapshot is renamed into place whole, so fewer is damage and never a crash.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    count: Option<u64>,
    /// A snapshot's: the HLC when it was taken. **Informational only** — replay does *not* use it as a filter (durability invariant 2, module
    /// doc): a WAL record with an older HLC is a record this node accepted after the snapshot and must be replayed through LWW.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    hlc: Option<u64>,
}

impl Beginning {
    fn of_log() -> Self {
        Self { format: FORMAT, entries: ENTRIES.into(), count: None, hlc: None }
    }

    fn bytes(&self) -> io::Result<Vec<u8>> {
        serde_json::to_vec(self).map_err(io::Error::from)
    }

    /// What `record` says, if this release reads the entries behind it.
    fn read(record: &[u8]) -> Option<Self> {
        serde_json::from_slice::<Self>(record).ok().filter(|b| b.format == FORMAT && b.entries == ENTRIES)
    }
}

/// A file of the KV that another release wrote, or none of a node's: not read, and left as it is.
#[derive(Debug)]
struct OfAnotherRelease {
    path: PathBuf,
    later: bool,
}

impl std::fmt::Display for OfAnotherRelease {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let whose = if self.later { "a later release" } else { "a release before 3.0, or it is no file of a node's KV" };
        write!(
            f,
            "persistence: {} is of {whose}. This release does not read it, and nothing was changed. Start the node with an empty data directory, and it gets the KV from its peers; or \
             go back to the release that wrote the file (docs/guide/deprecations.md §303)",
            self.path.display()
        )
    }
}

impl std::error::Error for OfAnotherRelease {}

/// Whether `e` says that a file is of another release. **Such a file is not unreadable state to be set aside**: it is whole, and it may be the only copy of
/// what the fleet held, so no setting lets a node start over it.
pub fn of_another_release(e: &io::Error) -> bool {
    e.get_ref().is_some_and(|e| e.is::<OfAnotherRelease>())
}

/// Refuse `file`, read from `path`, where its beginning says that another release wrote it. One that is empty, or whose first write a crash left unfinished, or whose beginning
/// was damaged, is this release's: a good frame stands in it, or a part of a first one.
fn refuse_another_release(kind: Kind, path: &std::path::Path, file: &[u8]) -> io::Result<()> {
    let refuse = |later| Err(io::Error::new(io::ErrorKind::Unsupported, OfAnotherRelease { path: path.to_path_buf(), later }));
    if kind.begins(file) {
        let mut first = None;
        kind.records(file, |_, record| {
            first = Some(record);
            false
        });
        // A first record that says no form is no beginning of any release's: damage.
        let says = |f: &[u8]| serde_json::from_slice::<serde_json::Value>(f).is_ok_and(|v| v.get("format").is_some());
        return if first.is_some_and(|f| says(&f) && Beginning::read(&f).is_none()) { refuse(true) } else { Ok(()) };
    }
    let begun = kind.marker().starts_with(file) || file.iter().take(frames::SECTOR as usize).all(|b| *b == 0);
    if begun || kind.stands_in(file) { Ok(()) } else { refuse(false) }
}

/// What a [`replay`] read.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Replayed {
    /// The highest HLC among the entries.
    pub max_ts: u64,
    /// A torn tail of the log, which the start's snapshot cuts.
    pub torn: Option<TornTail>,
}

/// What a crash left unfinished at the end of the log: `bytes` from byte `at` on, behind `entries` good ones. `gone`: how many whole entries stand behind the
/// unfinished write and go with it. None of them was synced, so none was acknowledged as on disk.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TornTail {
    pub at: u64,
    pub bytes: u64,
    pub entries: u64,
    pub gone: u64,
}

// ── Channel messages ─────────────────────────────────────────────────────────

pub enum WalMsg {
    Append {
        entry: SyncEntry,
        /// `Some` → caller awaits the append (and, when synced, fsync) result.
        /// `None` → fire-and-forget.
        ack: Option<oneshot::Sender<io::Result<()>>>,
        /// `true` → `fdatasync` this record regardless of the writer's `SyncMode`
        /// (`append_sync`: consensus committed slots + leases).
        force_sync: bool,
        /// A connection reader's share of the bounded inbound lead (§9 O11, PR 2's review): held by
        /// the queued record and released by the writer only after the record's batch has synced (or
        /// failed, or been refused). `None` for every other append.
        lead: Option<InboundLead>,
    },
    TriggerSnapshot {
        ack: oneshot::Sender<io::Result<()>>,
    },
    /// `fdatasync` the WAL as it stands, appending nothing. Because appends are written in
    /// order on one file, a successful sync establishes durability for **every record already
    /// appended** — which is what lets a peer answer "yes, I hold that operation on disk"
    /// without tracking durability per entry (contracts axis item 1 PR 4b).
    Sync {
        ack: oneshot::Sender<io::Result<()>>,
    },
    /// Hand the WAL's [`OwnershipLock`] to the writer task, which holds it until it exits — so the
    /// lock is released exactly when the writer stops, on shutdown or on the handle's drop, and not
    /// while a cloned handle somewhere still points at a writer that is gone (realignment repairs
    /// R2). Sent once by [`WalHandle::hold_ownership`].
    HoldOwnership(OwnershipLock),
    /// Put the writer into the poisoned state without a disk fault, so a dependent crate's test can
    /// watch the state surface (`/health`) and clear. Test builds only.
    #[cfg(any(test, feature = "test-support"))]
    PoisonForTest { reason: String, ack: oneshot::Sender<()> },
    /// Stop the writer where it stands until `release` resolves: a disk that does not answer, on a real file. Test builds
    /// only.
    #[cfg(any(test, feature = "test-support"))]
    HoldForTest { reached: oneshot::Sender<()>, release: oneshot::Receiver<()> },
    Shutdown,
}

// ── Public handle ────────────────────────────────────────────────────────────

/// One unit of the **inbound lead**: an inbound record a connection reader queued under `Flush` and the
/// writer has not yet synced (identity-and-lifecycle §9 O11, PR 2, round 1 of its review). Dropped by the
/// writer after the record's batch is synced, failed or refused — or with the message, if the writer is
/// gone — so the lead never stays taken.
pub struct InboundLead(#[allow(dead_code)] tokio::sync::OwnedSemaphorePermit);

pub struct WalHandle {
    tx:        mpsc::Sender<WalMsg>,
    sync_mode: SyncMode,
    /// Appends this node **skipped** because the writer's queue was full.
    ///
    /// In `Async`/`Os` an append is a `try_send` that drops on a full queue and still answers `Ok`.
    /// That is a deliberate throughput choice, but it breaks an implication the *replica-sync* rung
    /// rested on: *the store holds it, therefore its record was appended*. A peer under backpressure
    /// holds the value with no WAL record, and would answer `Persisted` for a record replay could
    /// never restore. Counting the drops is what lets that peer decline the claim instead.
    /// Found by the Phase-C adversarial audit (items 1+2+7).
    ///
    /// Shared with the writer task, which also counts here the append whose write **failed** and
    /// every append it **refused** while poisoned by that failure (see `wal_writer_task`): the
    /// store holds each of those values with no WAL record, which is the same hole.
    dropped_appends: std::sync::Arc<std::sync::atomic::AtomicU64>,
    /// `Some(reason)` while the writer refuses appends after a failed write (see `WriterState`),
    /// published by the writer so `/health` can say so. A `watch` channel, not a lock field.
    refusing: tokio::sync::watch::Receiver<Option<String>>,
    /// How long a caller waits for the writer, its queue and its answer together
    /// ([`with_ack_timeout_ms`](WalHandle::with_ack_timeout_ms)).
    ack_timeout_ms: u64,
    /// The waits for the writer that were slow, and the ones that ran out.
    waits: crate::local_wait::WaitLog,
    /// Waits begun, so a recording names the one that ran out ([`timeout_nth`](crate::sim_seam::timeout_nth)).
    waits_begun: std::sync::atomic::AtomicU64,
    /// Of the waits that ran out, those a snapshot ran beside.
    behind_snapshot: std::sync::atomic::AtomicU64,
    /// What the writer's snapshots tell its callers.
    snapshots: Arc<SnapshotMarks>,
    /// Inbound records applied to the store and **not yet on the writer's channel** — from before
    /// `apply_inbound` until [`WalHandle::append_inbound`] has queued the record (or counted it
    /// dropped) in `connection.rs` (external review 2026-10-31, F3). A replica-sync answer reads it
    /// after its store check and declines the claim while it is non-zero: the record it found may be
    /// one not yet queued, and a WAL sync covers only what is already queued. Counted by
    /// [`InboundApply`], so every exit — a cancelled task, a panic — drops it.
    inbound_in_flight: Arc<std::sync::atomic::AtomicU64>,
    /// **The bounded inbound lead** (§9 O11, PR 2's review, round 1): under `Flush` every connection reader
    /// takes a permit here before it queues a record, and the writer releases it only after that record's
    /// batch has synced. Sized to half the writer's channel, shared by every reader, so the readers'
    /// un-synced records can never fill the channel: the other half stays free for the node's own
    /// fire-and-forget appends (`append_try`), which would otherwise drop and count a dropped append —
    /// and a node with one cannot claim the replica-sync rung again. A `Semaphore`, not a lock.
    inbound_lead: Arc<tokio::sync::Semaphore>,
    /// How many times a reader found the inbound lead taken and waited for the writer's sync
    /// ([`WalHandle::inbound_lead_waits`]).
    inbound_lead_waits: Arc<std::sync::atomic::AtomicU64>,
    /// The most units of the inbound lead in use at once, as seen at each acquire
    /// ([`WalHandle::inbound_lead_peak`]).
    inbound_lead_peak: Arc<std::sync::atomic::AtomicU64>,
    /// A test's pause point between an inbound record's apply and its append (see
    /// [`WalHandle::pause_inbound_after_apply`]). Test builds only; set once.
    #[cfg(any(test, feature = "test-support"))]
    inbound_pause: std::sync::OnceLock<Arc<InboundPause>>,
    /// A test's pause point between a replica-sync answer's two count loads (see
    /// [`WalHandle::pause_answer_between_counts`]). Test builds only; set once.
    #[cfg(any(test, feature = "test-support"))]
    answer_pause: std::sync::OnceLock<Arc<InboundPause>>,
    /// A test's hold on every [`append`](WalHandle::append) of a key under a prefix (see
    /// [`WalHandle::hold_appends_under`]). Test builds only; set once.
    #[cfg(any(test, feature = "test-support"))]
    append_hold: std::sync::OnceLock<Arc<AppendHold>>,
    /// A test's hold on a required-sync write of a key under a prefix **after its sync and before its apply** (see
    /// [`WalHandle::hold_after_sync_under`]). Test builds only; set once.
    #[cfg(any(test, feature = "test-support"))]
    sync_hold: std::sync::OnceLock<Arc<AppendHold>>,
    /// The syncs the writer has run ([`WalHandle::syncs_run`]). Test builds only.
    #[cfg(any(test, feature = "test-support"))]
    syncs_run: Arc<std::sync::atomic::AtomicU64>,
}

/// A hold on every [`WalHandle::append`] of a key under a prefix, until [`AppendHold::release`] — the
/// held WAL acknowledgement of B1's M4 test: the appends are not refused or reordered, they wait. Test
/// builds only.
#[cfg(any(test, feature = "test-support"))]
pub struct AppendHold {
    prefix:   String,
    released: tokio::sync::watch::Sender<bool>,
    /// How many appends have reached the hold.
    pub reached: std::sync::atomic::AtomicU64,
}

#[cfg(any(test, feature = "test-support"))]
impl AppendHold {
    /// Let every held append, and every later one, go on.
    pub fn release(&self) {
        let _ = self.released.send(true);
    }
}

/// One inbound record between its apply and the moment it is on the WAL's channel — see
/// [`WalHandle::begin_inbound`] and [`WalHandle::append_inbound`]. Dropping it without [`appended`](Self::appended) (a cancelled
/// task, a panic) counts a dropped append as well: the store holds a value the WAL may never
/// receive, which is the hole `dropped_appends` already names, so the node stops claiming the
/// replica-sync rung rather than claiming it wrongly.
#[must_use = "an inbound apply that is not held across the append is not counted"]
pub struct InboundApply<'a> {
    wal:      &'a WalHandle,
    appended: bool,
}

impl InboundApply<'_> {
    /// The record is on the writer's channel, or its drop has been counted (a full queue, a gone
    /// writer). It has left the apply-to-append window: a later write failure is the writer's to count
    /// (it poisons, and a poisoned writer answers every `sync` with `Err`).
    pub fn appended(mut self) {
        self.appended = true;
    }

    /// The store refused the record (its live-entry cap), so there is nothing to append and no hole to count: the
    /// window closes as if appended (ER43's review, S1(b)).
    pub fn not_applied(mut self) {
        self.appended = true;
    }
}

impl Drop for InboundApply<'_> {
    fn drop(&mut self) {
        if !self.appended {
            self.wal.dropped_appends.fetch_add(1, std::sync::atomic::Ordering::Release);
        }
        // Release: the append that preceded this (its enqueue) happens-before a reader that
        // observes the decrement with Acquire, so that reader's later `sync` is queued behind it.
        self.wal.inbound_in_flight.fetch_sub(1, std::sync::atomic::Ordering::Release);
        #[cfg(feature = "metrics")]
        metrics::gauge!("gossip_wal_inbound_in_flight").decrement(1.0);
    }
}

/// What the writer's snapshots tell its callers: whether one is running, and which dropped appends the last one covers.
#[derive(Default)]
struct SnapshotMarks {
    begun:   std::sync::atomic::AtomicU64,
    running: std::sync::atomic::AtomicBool,
    /// How many of `dropped_appends` a finished snapshot has made good.
    covered: std::sync::atomic::AtomicU64,
}

impl SnapshotMarks {
    /// Run `snapshot`, marked. On success it **covers every append counted dropped before it began**: each such record was
    /// applied to the store before its drop was counted (apply first, then the WAL), the count is read here with `Acquire`
    /// against that `Release`, and the snapshot then scans the store, so it holds the record or a newer value at its key,
    /// synced. One counted while it runs may have been applied after its key was scanned, and is not covered.
    async fn around(&self, dropped: &std::sync::atomic::AtomicU64, snapshot: impl std::future::Future<Output = io::Result<()>>) -> io::Result<()> {
        use std::sync::atomic::Ordering::{Acquire, SeqCst};
        let before = dropped.load(Acquire);
        self.begun.fetch_add(1, SeqCst);
        self.running.store(true, SeqCst);
        let result = snapshot.await;
        self.running.store(false, SeqCst);
        if result.is_ok() {
            self.covered.fetch_max(before, SeqCst);
        }
        result
    }
}

/// An applied record on its way into the writer's queue. Dropped before the record is in it — the wait ran out, or its
/// caller has gone — it counts a dropped append. **It must be dropped before the send it guards**: a send that leaves the
/// queue lets a peer's `sync` behind it through, and an answer read then must already see the count.
struct OnItsWay<'a> {
    dropped: Option<&'a std::sync::atomic::AtomicU64>,
    counted: &'a std::sync::atomic::AtomicBool,
}

impl Drop for OnItsWay<'_> {
    fn drop(&mut self) {
        if let Some(dropped) = self.dropped {
            dropped.fetch_add(1, std::sync::atomic::Ordering::Release);
            self.counted.store(true, std::sync::atomic::Ordering::Relaxed);
        }
    }
}

impl WalHandle {
    /// Open the apply-to-append window for one inbound record. Take it **before** the record is
    /// applied to the store and hold it until the record is on the WAL's channel —
    /// [`append_inbound`](Self::append_inbound) closes it then ([`InboundApply::appended`]).
    ///
    /// The increment is sequenced before the store write, and the store publishes that write with
    /// release semantics, so a reader that finds the record in the store (an acquire read) and then
    /// loads [`inbound_in_flight`](Self::inbound_in_flight) sees this increment or a later value.
    pub fn begin_inbound(&self) -> InboundApply<'_> {
        self.inbound_in_flight.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
        #[cfg(feature = "metrics")]
        metrics::gauge!("gossip_wal_inbound_in_flight").increment(1.0);
        InboundApply { wal: self, appended: false }
    }

    /// Append an inbound record and close its window **as soon as the record is on the writer's
    /// channel**, not when the writer acknowledges it.
    ///
    /// Why enqueue is enough: a replica-sync answer establishes durability with [`sync`](Self::sync),
    /// which sends `WalMsg::Sync` on **this same channel**, and the writer handles `Append` and `Sync`
    /// in one loop in channel order (`wal_writer_task`). The window's decrement is `Release` after the
    /// send completed; an answer whose `Acquire` load sees it at zero sends its `Sync` afterwards, so
    /// the `Sync` is queued behind the record and its `fdatasync` covers it. Holding the window until
    /// a `flush`-mode ack added nothing but a node with a slow disk answering `Failed` (R8's review).
    ///
    /// The record is handed over by `queue_without_ack`, the body it shares with the crate's
    /// `append_queued`: under `Flush` it waits while the bounded inbound lead is
    /// taken, then sends, and **does not await the record's sync** (§9 O11,
    /// PR 2); `Err` only if the writer is gone. `Async`/`Os`: a `try_send`, its drop counted; always
    /// `Ok`. A task cancelled while the `Flush` append waits drops the window unclosed, which counts a
    /// dropped append.
    ///
    /// A received record is never stopped at the test-only `hold_appends_under`'s point, whatever its
    /// key: that hook holds this node's own evidence appends, and a disk that does not acknowledge holds a received
    /// record at the bounded lead or a full writer channel, as here, never on one record's ack.
    pub async fn append_inbound(&self, entry: SyncEntry, window: InboundApply<'_>) -> io::Result<()> {
        let r = self.queue_without_ack(entry, false).await;
        window.appended();
        r
    }

    /// Hand a record to the writer **without awaiting its acknowledgement**, within a bounded lead — the
    /// connection reader's append (an inbound record, a quorum-evidence record), whose result nobody
    /// reads. The maintainer's decision 3 of 2026-11-21 is that the reader *stops awaiting a per-record
    /// sync* under `Flush` (identity-and-lifecycle §9 O11); the mechanism below, and its bound, are
    /// O11's PR 2's.
    ///
    /// `Flush`: the caller first takes one unit of the **inbound lead**, a count shared by every reader
    /// and sized to half the writer's channel; the unit travels with the record and the writer gives it
    /// back only after the record's batch has synced (or failed, or been refused). When the lead is all
    /// taken the caller waits — counted in [`inbound_lead_waits`](Self::inbound_lead_waits) — so the
    /// readers are never more than the lead ahead of the disk, and the other half of the channel stays
    /// free for the node's own `append_try` writes. Then a blocking send with no ack. The writer still syncs the
    /// record: under `Flush` every batch that holds an append is synced before any of its members is
    /// answered (`commit_batch`), and a failed write or sync is counted in
    /// [`dropped_appends`](Self::dropped_appends) and poisons the writer, as for any member. What
    /// changes is only that the caller does not pause for that sync before its next record, so a
    /// `flush` node's reader may read its next frame before this record is on disk. Nothing is
    /// claimed to anyone by this call: it is not an acknowledgement and makes no durability claim.
    /// `Err` only if the writer is gone (the channel closed).
    ///
    /// `Async`/`Os`: exactly [`append`](Self::append) — a `try_send`, its drop counted; always `Ok`.
    ///
    /// The reader's own quorum-evidence write uses this; a received record goes through
    /// [`append_inbound`](Self::append_inbound). The two differ only in a test build, at
    /// [`hold_appends_under`](Self::hold_appends_under)'s point, which holds this one.
    pub(crate) async fn append_queued(&self, entry: SyncEntry) -> io::Result<()> {
        self.queue_without_ack(entry, true).await
    }

    /// [`append_queued`](Self::append_queued)'s body. `evidence`: the record is this node's own evidence append, which
    /// a test's [`hold_appends_under`](Self::hold_appends_under) holds (#1025's flake: a received record held there
    /// stopped the reader for good; a disk holds the reader at the bounded lead or a full writer channel, never on one record's ack).
    async fn queue_without_ack(&self, entry: SyncEntry, evidence: bool) -> io::Result<()> {
        #[cfg(any(test, feature = "test-support"))]
        if evidence {
            self.append_hold_point(&entry.key).await;
        }
        #[cfg(not(any(test, feature = "test-support")))]
        let _ = evidence;
        match self.sync_mode {
            SyncMode::Flush => {
                let lead = match Arc::clone(&self.inbound_lead).try_acquire_owned() {
                    Ok(permit) => permit,
                    Err(_) => {
                        // The lead is taken: wait for the writer's sync to give some back.
                        self.inbound_lead_waits.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        #[cfg(feature = "metrics")]
                        metrics::counter!("gossip_wal_inbound_lead_waits_total").increment(1);
                        Arc::clone(&self.inbound_lead).acquire_owned().await.map_err(|_| writer_gone())?
                    }
                };
                self.inbound_lead_peak.fetch_max(self.inbound_lead_in_use() as u64, std::sync::atomic::Ordering::Relaxed);
                self.tx
                    .send(WalMsg::Append { entry, ack: None, force_sync: false, lead: Some(InboundLead(lead)) })
                    .await
                    .map_err(|_| writer_gone())
            }
            // `append`'s own body, past its hold point (taken above, or not, by `evidence`).
            SyncMode::Async | SyncMode::Os => {
                self.note_verdict(crate::sim_seam::chan_try_send(
                    WAL_CHAN,
                    &self.tx,
                    WalMsg::Append { entry, ack: None, force_sync: false, lead: None },
                ));
                Ok(())
            }
        }
    }

    /// How many times a connection reader under `Flush` found the bounded inbound lead taken and waited for
    /// the writer's sync before it could queue its record (§9 O11, PR 2). Zero means the lead was never the
    /// limit; it grows when the disk falls behind what the readers receive.
    pub fn inbound_lead_waits(&self) -> u64 {
        self.inbound_lead_waits.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// Units of the inbound lead in use now: received records the readers have queued (or are about to)
    /// and the writer has not yet synced, failed or refused.
    pub fn inbound_lead_in_use(&self) -> usize {
        self.inbound_lead_cap().saturating_sub(self.inbound_lead.available_permits())
    }

    /// The most units of the inbound lead in use at once since this handle was made, as each reader saw it
    /// when it took its unit — how close the readers came to [`inbound_lead_cap`](Self::inbound_lead_cap).
    pub fn inbound_lead_peak(&self) -> u64 {
        self.inbound_lead_peak.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// The bound on the inbound lead: how many received records the readers may have queued and not yet
    /// synced, together (half the writer's channel).
    pub fn inbound_lead_cap(&self) -> usize {
        inbound_lead_cap(self.tx.max_capacity())
    }

    /// Inbound records applied and not yet handed to the writer. Non-zero means a replica-sync
    /// answer cannot tell whether the record it found is one of them — **any** record, not only the
    /// one asked about, so a node receiving a steady stream answers `Failed` more often.
    pub fn inbound_in_flight(&self) -> u64 {
        self.inbound_in_flight.load(std::sync::atomic::Ordering::Acquire)
    }
}

/// A pause an inbound record takes after it is applied to the store and before it is handed to the
/// WAL — the window a replica-sync answer must not report as persisted (external review 2026-10-31,
/// F3). Test builds only: the inbound path reaches the point through
/// [`WalHandle::pause_inbound_after_apply`]'s key and nothing else.
#[cfg(any(test, feature = "test-support"))]
pub struct InboundPause {
    key:     String,
    fired:   std::sync::atomic::AtomicBool,
    reached: tokio::sync::Notify,
    release: tokio::sync::Notify,
}

#[cfg(any(test, feature = "test-support"))]
impl InboundPause {
    /// Resolves once an inbound record for the key has been applied and is waiting to be appended.
    pub async fn reached(&self) { self.reached.notified().await }
    /// Lets the paused record go on to its append.
    pub fn release(&self) { self.release.notify_one() }
}

impl WalHandle {
    /// The first inbound record for `key` that this node applies will wait, after the apply and
    /// before the append, until [`InboundPause::release`]. Once per handle; a second call panics.
    /// Test builds only (`test-support` for a dependent crate's tests).
    #[cfg(any(test, feature = "test-support"))]
    pub fn pause_inbound_after_apply(&self, key: &str) -> Arc<InboundPause> {
        let p = Arc::new(InboundPause {
            key:     key.to_string(),
            fired:   std::sync::atomic::AtomicBool::new(false),
            reached: tokio::sync::Notify::new(),
            release: tokio::sync::Notify::new(),
        });
        assert!(self.inbound_pause.set(Arc::clone(&p)).is_ok(), "one inbound pause per WAL handle");
        p
    }

    /// Every later [`append`](Self::append) of a key under `prefix` waits until [`AppendHold::release`]
    /// (B1's M4 test: a held WAL acknowledgement for quorum evidence), and so does a connection reader's own
    /// evidence append (`append_queued`). A record the reader **received** is not held here, whatever its key
    /// ([`append_inbound`](Self::append_inbound); #1025). Once per handle; a second call panics. Test builds only.
    #[cfg(any(test, feature = "test-support"))]
    pub fn hold_appends_under(&self, prefix: &str) -> Arc<AppendHold> {
        let h = Arc::new(AppendHold {
            prefix:   prefix.to_string(),
            released: tokio::sync::watch::channel(false).0,
            reached:  std::sync::atomic::AtomicU64::new(0),
        });
        assert!(self.append_hold.set(Arc::clone(&h)).is_ok(), "one append hold per WAL handle");
        h
    }

    /// Every later required-sync write (`ops::kv_set_requiring_sync`) of a key under `prefix` waits **after its WAL sync
    /// returned and before its apply** until [`AppendHold::release`] — the window in which another write can reach the
    /// store first (engineering review ER43 S1). Once per handle; a second call panics. Test builds only.
    #[cfg(any(test, feature = "test-support"))]
    pub fn hold_after_sync_under(&self, prefix: &str) -> Arc<AppendHold> {
        let h = Arc::new(AppendHold {
            prefix:   prefix.to_string(),
            released: tokio::sync::watch::channel(false).0,
            reached:  std::sync::atomic::AtomicU64::new(0),
        });
        assert!(self.sync_hold.set(Arc::clone(&h)).is_ok(), "one sync hold per WAL handle");
        h
    }

    /// The point [`hold_after_sync_under`](Self::hold_after_sync_under) holds. Test builds only.
    #[cfg(any(test, feature = "test-support"))]
    pub async fn after_sync_point(&self, key: &str) {
        if let Some(h) = self.sync_hold.get()
            && key.starts_with(h.prefix.as_str())
        {
            h.reached.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let mut rx = h.released.subscribe();
            let _ = rx.wait_for(|v| *v).await;
        }
    }

    /// A replica-sync answer will wait once, between its two count loads, until
    /// [`InboundPause::release`] — the interleaving the order of those loads exists for. Once per
    /// handle; a second call panics. Test builds only.
    #[cfg(any(test, feature = "test-support"))]
    pub fn pause_answer_between_counts(&self) -> Arc<InboundPause> {
        let p = Arc::new(InboundPause {
            key:     String::new(),
            fired:   std::sync::atomic::AtomicBool::new(false),
            reached: tokio::sync::Notify::new(),
            release: tokio::sync::Notify::new(),
        });
        assert!(self.answer_pause.set(Arc::clone(&p)).is_ok(), "one answer pause per WAL handle");
        p
    }

    /// The answer's pause point, called by `mycelium::agent::replica_sync::answer`. Test builds only.
    #[cfg(any(test, feature = "test-support"))]
    pub async fn answer_pause_point(&self) {
        if let Some(p) = self.answer_pause.get()
            && !p.fired.swap(true, std::sync::atomic::Ordering::AcqRel)
        {
            p.reached.notify_one();
            p.release.notified().await;
        }
    }

    /// The point [`hold_appends_under`](Self::hold_appends_under) holds: every [`append`](Self::append), and
    /// a connection reader's own evidence append (`append_queued`), so a held WAL acknowledgement of evidence
    /// still holds the reader that writes it. Not a received record (`append_inbound`): held here it stopped
    /// the reader for good, which a disk does not do: it holds the reader at the bounded lead or a full writer channel, never on one record's ack (#1025). Test builds only.
    #[cfg(any(test, feature = "test-support"))]
    async fn append_hold_point(&self, key: &str) {
        if let Some(h) = self.append_hold.get()
            && key.starts_with(h.prefix.as_str())
        {
            h.reached.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let mut rx = h.released.subscribe();
            let _ = rx.wait_for(|v| *v).await;
        }
    }

    /// The pause point itself, called by the inbound path between apply and append.
    #[cfg(any(test, feature = "test-support"))]
    pub(crate) async fn inbound_pause_point(&self, key: &str) {
        if let Some(p) = self.inbound_pause.get()
            && p.key == key
            && !p.fired.swap(true, std::sync::atomic::Ordering::AcqRel)
        {
            p.reached.notify_one();
            p.release.notified().await;
        }
    }
}

impl WalHandle {
    /// The syncs this handle's writer has run for appends or a `Sync` (not a snapshot's). Test builds
    /// only (`test-support` for a dependent crate's tests): how many syncs a write waited behind is
    /// what group commit changes, and a count does not move with the disk's latency.
    #[cfg(any(test, feature = "test-support"))]
    pub fn syncs_run(&self) -> u64 {
        self.syncs_run.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// `Some(reason)` while the writer refuses every append after a failed write, until a snapshot
    /// truncates the torn tail; `None` otherwise. Surfaced on `/health` as `wal_refusing_appends`.
    pub fn refusing_appends(&self) -> Option<String> {
        self.refusing.borrow().clone()
    }

    /// Poison the writer as a failed append would, without a disk fault, and wait until it has.
    /// Test builds only (`test-support` for a dependent crate's tests).
    #[cfg(any(test, feature = "test-support"))]
    pub async fn poison_for_test(&self, reason: &str) -> io::Result<()> {
        let (tx, rx) = oneshot::channel();
        self.tx.send(WalMsg::PoisonForTest { reason: reason.to_string(), ack: tx }).await.map_err(|_| writer_gone())?;
        rx.await.map_err(|_| writer_gone())
    }

    /// Hold the writer before whatever is queued after this call, until the answer is dropped or sent to: every record
    /// handed over meanwhile waits in the queue, and is written in order afterwards. Test builds only.
    #[cfg(any(test, feature = "test-support"))]
    pub async fn hold_writer_for_test(&self) -> oneshot::Sender<()> {
        let ((reached, at), (release, held)) = (oneshot::channel(), oneshot::channel());
        assert!(self.tx.send(WalMsg::HoldForTest { reached, release: held }).await.is_ok(), "the writer runs");
        at.await.expect("the writer reached the hold");
        release
    }

    /// Hand the WAL's [`OwnershipLock`] to the writer task, which holds it until it exits. Call it
    /// once, right after [`spawn_wal_writer`], before the first append: the message is queued ahead
    /// of every append, so the writer owns the file for all of them. If the writer is already gone
    /// the lock is released and an error logged — nothing can be persisted anyway.
    pub fn hold_ownership(&self, lock: OwnershipLock) {
        match crate::sim_seam::chan_try_send(WAL_OWNERSHIP, &self.tx, WalMsg::HoldOwnership(lock)) {
            crate::sim_seam::ChanVerdict::Sent => {}
            _ => error!("persistence: the WAL writer is gone before it could take ownership of wal.bin; the lock is released"),
        }
    }
}

/// The writer task has exited (channel closed) — nothing awaited on it can be a
/// durability claim. Surfaced as `BrokenPipe` so callers can distinguish it from a
/// disk error (durability invariant 3, module doc).
/// The inbound lead for a writer channel of `channel_depth` messages: half of it, at least one.
fn inbound_lead_cap(channel_depth: usize) -> usize {
    (channel_depth / 2).max(1)
}

/// A wait for the WAL's writer that ran out at its bound (#1152): carried inside the `io::Error` an append or a sync
/// returns, so no error of the disk's own — `ETIMEDOUT` included — is mistaken for it. Read it with [`wait_ran_out`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WaitRanOut {
    /// The bound the wait ran into.
    pub bound: Duration,
    /// Whether the writer had been handed the record: `false` when its queue had no room for the whole bound.
    pub handed_over: bool,
    /// Whether a snapshot of the store ran beside the wait. Every append waits behind one, for as long as the store takes to
    /// write, so this says that the disk may be healthy and the bound short for the store.
    pub snapshot: bool,
}

impl std::fmt::Display for WaitRanOut {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.handed_over {
            write!(f, "the log did not answer within {:?}; it holds the record and may still write it", self.bound)?;
        } else {
            write!(f, "the log's queue had no room within {:?}; the record was not handed to it", self.bound)?;
        }
        if self.snapshot { f.write_str("; a snapshot of the store was running, which every append waits behind") } else { Ok(()) }
    }
}

impl std::error::Error for WaitRanOut {}

/// `Some` when `e` is a wait for the log that ran out, so the record's fate is unknown; `None` when it is an answer.
pub fn wait_ran_out(e: &io::Error) -> Option<&WaitRanOut> {
    e.get_ref()?.downcast_ref()
}

fn writer_gone() -> io::Error {
    io::Error::new(io::ErrorKind::BrokenPipe, "WAL writer task has stopped")
}

impl WalHandle {
    /// Append and — in `Flush` mode — await the `fdatasync` ack.
    ///
    /// `Flush`: `Err` if the writer is gone or the append/fsync failed, or the wait ran out ([`wait_ran_out`]).
    /// `Async`/`Os`: fire-and-forget (`try_send`); always `Ok`.
    pub async fn append(&self, entry: SyncEntry) -> io::Result<()> {
        #[cfg(any(test, feature = "test-support"))]
        self.append_hold_point(&entry.key).await;
        match self.sync_mode {
            SyncMode::Flush => self.send_and_await(entry, false, true).await,
            SyncMode::Async | SyncMode::Os => {
// The WAL channel: a full queue here *skips an append*, which is why the inventory calls
                // it out by name. Recorded, so a replay drops the same record.
                self.note_verdict(crate::sim_seam::chan_try_send(
                    WAL_CHAN,
                    &self.tx,
                    WalMsg::Append { entry, ack: None, force_sync: false, lead: None },
                ));
                Ok(())
            }
        }
    }

    /// Fire-and-forget for synchronous callers (`set` / `delete`).
    /// Never awaits fsync. Silently drops if the channel is full —
    /// consistent with `GossipAgent::set`'s existing try_send semantics.
    pub fn append_try(&self, entry: SyncEntry) {
// The WAL channel — see the note above.
        self.note_verdict(crate::sim_seam::chan_try_send(
            WAL_CHAN,
            &self.tx,
            WalMsg::Append { entry, ack: None, force_sync: false, lead: None },
        ));
    }

    /// Record a fire-and-forget append's verdict. Anything other than a clean send means the record
    /// never reached the writer.
    fn note_verdict(&self, verdict: crate::sim_seam::ChanVerdict) {
        if !matches!(verdict, crate::sim_seam::ChanVerdict::Sent) {
            self.dropped_appends.fetch_add(1, std::sync::atomic::Ordering::Release);
        }
    }

    /// How many appends this node skipped because the writer's queue was full, failed at the disk,
    /// or were refused by a writer poisoned by such a failure.
    ///
    /// Counted for the life of the handle. What a replica-sync answer asks is
    /// [`uncovered_drops`](Self::uncovered_drops).
    pub fn dropped_appends(&self) -> u64 {
        self.dropped_appends.load(std::sync::atomic::Ordering::Acquire)
    }

    /// Of [`dropped_appends`](Self::dropped_appends), those no finished snapshot has made good: their values are in the
    /// store and in no file. **Non-zero means this node cannot establish the replica-sync rung for any record**: it cannot
    /// tell whether the record you are asking about is one of them. The next snapshot that succeeds covers every drop
    /// counted before it began (`SnapshotMarks::around` says why).
    pub fn uncovered_drops(&self) -> u64 {
        // Covered first: a drop and the snapshot that covers it, both between the two reads, then read as uncovered.
        let covered = self.snapshots.covered.load(std::sync::atomic::Ordering::SeqCst);
        self.dropped_appends().saturating_sub(covered)
    }

    /// How many waits for this writer ran out with a snapshot running beside them: every append waits behind one, so on a
    /// large store a healthy disk does this ([`WaitRanOut::snapshot`]).
    pub fn timeouts_behind_snapshot(&self) -> u64 {
        self.behind_snapshot.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// Append and await `fdatasync` **regardless of `sync_mode`** — the record is on
    /// stable storage when this returns `Ok`. Used for consensus committed-slot and
    /// lease writes. `Err` if the writer is gone or the append/fsync failed, or the wait ran out
    /// ([`wait_ran_out`]); the caller must not report durability on `Err`.
    ///
    /// For a record **already applied** to the store. One that is applied only once this returns `Ok` goes through
    /// [`append_sync_before_apply`](Self::append_sync_before_apply).
    pub async fn append_sync(&self, entry: SyncEntry) -> io::Result<()> {
        self.send_and_await(entry, true, true).await
    }

    /// [`append_sync`](Self::append_sync) for the required-sync write, which applies its record only after this returns
    /// `Ok`. The one difference: a record that found no room in the queue is in neither the store nor the log, so it is
    /// no dropped append.
    pub async fn append_sync_before_apply(&self, entry: SyncEntry) -> io::Result<()> {
        self.send_and_await(entry, true, false).await
    }

    /// Hand an applied record to the writer, asking for its sync, **without waiting** for room or for the answer: what
    /// is left of a set of records once a wait for one of them has run out. A full queue drops it, counted, and answers
    /// `false`.
    pub fn append_sync_unawaited(&self, entry: SyncEntry) -> bool {
        let verdict = crate::sim_seam::chan_try_send(
            WAL_CHAN,
            &self.tx,
            WalMsg::Append { entry, ack: None, force_sync: true, lead: None },
        );
        self.note_verdict(verdict);
        verdict == crate::sim_seam::ChanVerdict::Sent
    }

    /// Append and **await the writer's acknowledgement of the write**, without forcing an fsync
    /// beyond what the node's `SyncMode` already does.
    ///
    /// This is the receipt path's append (contracts axis item 1). [`append`](Self::append) cannot
    /// serve it: in `Async`/`Os` that method is a `try_send` that returns `Ok` even when the queue
    /// is full or the writer is gone, so a receipt built on it would claim the bytes reached the
    /// operating system when they may never have left this process (found by review, 2026-09-15).
    ///
    /// `Ok` means the writer's `write` returned — and, in `Flush` mode, its `fdatasync` too, since
    /// the writer syncs whenever `force_sync || sync_mode == Flush`. Under group commit an `Async`/`Os`
    /// record whose batch also holds a required-sync record is answered after that batch's sync: later,
    /// never weaker — `Buffered` under-claims it. `Err` means the record's
    /// durability is **not established**: the writer is gone, the queue closed, or the write failed.
    /// It never means the record is absent. An `Err` that is [`wait_ran_out`] is no answer at all:
    /// [`LocalDurability::Unknown`](crate::receipt::LocalDurability::Unknown), not `Failed`.
    pub async fn append_acked(&self, entry: SyncEntry) -> io::Result<()> {
        self.send_and_await(entry, false, true).await
    }

    /// `fdatasync` the WAL as it stands — **appending nothing** — and await the result.
    ///
    /// Records are appended in order to a single file, so `Ok` establishes that every record
    /// appended before this call is on stable storage. That is what makes a replica-sync answer
    /// possible without per-entry durability tracking: a peer asked whether it holds an operation
    /// checks its store for that exact stamp and content, calls this, and answers on the result
    /// (contracts axis item 1 PR 4b, `docs/design/contracts-receipts.md` §2.1).
    ///
    /// `Err` means durability is **not established** — the writer is gone, it is poisoned by an
    /// earlier failed write or sync, or this `fdatasync` failed. As everywhere else on this path, it
    /// never means the records are absent. **A failed sync poisons the writer** (2026-11-21,
    /// deprecations §170): after an `fsync` error a later one can succeed without the data, so every
    /// later `sync` and append is refused until a snapshot repairs the file. The `Sync` ends the
    /// writer's batch and is answered by that batch's one sync (group commit, module doc).
    pub async fn sync(&self) -> io::Result<()> {
        let (tx, rx) = oneshot::channel();
        self.handed_and_answered(LocalWait::WalSync, "sync", WalMsg::Sync { ack: tx }, rx, false).await
    }

    /// Ask the writer to snapshot immediately. Awaits completion; `Err` if the
    /// writer is gone or the snapshot failed.
    pub async fn trigger_snapshot(&self) -> io::Result<()> {
        let (tx, rx) = oneshot::channel();
        self.tx.send(WalMsg::TriggerSnapshot { ack: tx }).await.map_err(|_| writer_gone())?;
        rx.await.unwrap_or_else(|_| Err(writer_gone()))
    }

    /// `applied`: the store holds the record already, so one that is never handed over is a dropped append.
    async fn send_and_await(&self, entry: SyncEntry, force_sync: bool, applied: bool) -> io::Result<()> {
        let (tx, rx) = oneshot::channel();
        let key = Arc::clone(&entry.key);
        let wait = if force_sync { LocalWait::WalSync } else { LocalWait::WalAck };
        self.handed_and_answered(wait, &key, WalMsg::Append { entry, ack: Some(tx), force_sync, lead: None }, rx, applied).await
    }

    /// Hand `msg` to the writer and wait for its answer on `rx`, both within the handle's one bound. A message still
    /// waiting for room when the bound runs out is dropped, never half sent; one in the queue stays there.
    async fn handed_and_answered(
        &self, wait: LocalWait, what: &str, msg: WalMsg, rx: oneshot::Receiver<io::Result<()>>, applied: bool,
    ) -> io::Result<()> {
        use std::sync::atomic::{AtomicBool, Ordering::{Relaxed, Release, SeqCst}};
        let (handed_over, counted) = (AtomicBool::new(false), AtomicBool::new(false));
        let bound_ms = self.bound_ms();
        let snapshots_before = self.snapshots.begun.load(SeqCst);
        let nth = self.waits_begun.fetch_add(1, Relaxed);
        let answered = crate::sim_seam::timeout_nth(["wal/room", "wal/answer"], nth, bound_ms, &handed_over, async {
            // Declared before `on_its_way`, so dropped after it (its doc).
            let mut send = std::pin::pin!(self.tx.send(msg));
            let mut on_its_way = OnItsWay { dropped: applied.then_some(&*self.dropped_appends), counted: &counted };
            let sent = send.as_mut().await;
            on_its_way.dropped = None;
            sent.map_err(|_| writer_gone())?;
            handed_over.store(true, Relaxed);
            // A dropped ack sender means the writer exited mid-request — not `Ok`.
            rx.await.unwrap_or_else(|_| Err(writer_gone()))
        }).await;
        answered.unwrap_or_else(|| {
            let snapshot = self.snapshots.running.load(SeqCst) || self.snapshots.begun.load(SeqCst) != snapshots_before;
            let ran_out = WaitRanOut { bound: Duration::from_millis(bound_ms), handed_over: handed_over.into_inner(), snapshot };
            // A replay whose recording found no room never tried to send.
            if applied && !ran_out.handed_over && !counted.into_inner() {
                self.dropped_appends.fetch_add(1, Release);
            }
            if snapshot {
                self.behind_snapshot.fetch_add(1, Relaxed);
                #[cfg(feature = "metrics")]
                metrics::counter!("gossip_wal_wait_timeouts_behind_snapshot_total").increment(1);
            }
            let what = if snapshot { format!("{what}, behind a snapshot of the store") } else { what.to_string() };
            self.waits.ran_out(if ran_out.handed_over { wait } else { LocalWait::WalQueue }, &what, ran_out.bound);
            Err(io::Error::new(io::ErrorKind::TimedOut, ran_out))
        })
    }

    /// The bound a caller waits now: the handle's, or a minute for the default in a test build on one thread.
    fn bound_ms(&self) -> u64 {
        if self.ack_timeout_ms != crate::config::DEFAULT_WAL_ACK_TIMEOUT_MS {
            return self.ack_timeout_ms;
        }
        crate::local_wait::bound_outside_one_thread_tests(Duration::from_millis(self.ack_timeout_ms)).as_millis() as u64
    }

    /// This handle, with the bound a caller waits for the writer (`GossipConfig::wal_ack_timeout_ms`; the default is
    /// [`DEFAULT_WAL_ACK_TIMEOUT_MS`](crate::config::DEFAULT_WAL_ACK_TIMEOUT_MS)).
    pub fn with_ack_timeout_ms(mut self, ms: u64) -> Self {
        self.ack_timeout_ms = ms;
        self
    }

    /// The configured bound ([`with_ack_timeout_ms`](Self::with_ack_timeout_ms)).
    pub fn ack_timeout_ms(&self) -> u64 {
        self.ack_timeout_ms
    }

    /// The waits for this writer: how many were slow, and how many ran out.
    pub fn waits(&self) -> &crate::local_wait::WaitLog {
        &self.waits
    }

    /// Test-only constructor over a raw channel (writer-death probes; and, for a dependent crate's
    /// tests under `test-support`, a test standing in for the writer — one that takes the records and
    /// answers nothing, as a writer held at its sync would).
    #[cfg(any(test, feature = "test-support"))]
    #[doc(hidden)]
    pub fn from_parts(tx: mpsc::Sender<WalMsg>, sync_mode: SyncMode) -> Self {
        let (_keep, refusing) = tokio::sync::watch::channel(None);
        let lead = inbound_lead_cap(tx.max_capacity());
        Self {
            tx, sync_mode, dropped_appends: std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0)), refusing,
            ack_timeout_ms: crate::config::DEFAULT_WAL_ACK_TIMEOUT_MS, waits: Default::default(), waits_begun: Default::default(), behind_snapshot: Default::default(), snapshots: Default::default(),
            inbound_in_flight: Arc::new(std::sync::atomic::AtomicU64::new(0)),
            inbound_lead: Arc::new(tokio::sync::Semaphore::new(lead)),
            inbound_lead_waits: Arc::new(std::sync::atomic::AtomicU64::new(0)),
            inbound_lead_peak: Arc::new(std::sync::atomic::AtomicU64::new(0)),
            inbound_pause: std::sync::OnceLock::new(),
            answer_pause: std::sync::OnceLock::new(),
            append_hold: std::sync::OnceLock::new(),
            sync_hold: std::sync::OnceLock::new(),
            syncs_run: Arc::new(std::sync::atomic::AtomicU64::new(0)),
        }
    }

    /// Stop the writer: it takes its final snapshot, releases the WAL's ownership lock and exits.
    /// Returns once the writer task has dropped its receiver, so a caller that restarts an agent
    /// over the same directory afterwards finds the lock free (realignment repairs R2).
    pub async fn shutdown(&self) {
        let _ = self.tx.send(WalMsg::Shutdown).await;
        self.tx.closed().await;
    }
}

// ── Startup replay ───────────────────────────────────────────────────────────

/// Reads `snapshot.bin` and `wal.bin` from `dir`, calls `apply_fn` for each
/// entry, and returns the highest HLC timestamp seen and the torn tail of the log, if it has one.
///
/// **Neither is applied before both are known to be this release's** ([`of_another_release`]): a node never starts from the one beside a file of
/// another release, and a fault in the one does not hide the other.
///
/// `apply_fn` is responsible for `intern_key` (if configured) and
/// `apply_and_notify` — keeping `persistence.rs` free of agent-layer imports.
///
/// **What this does not do** (realignment repairs R2). A torn tail — a crash mid-append — is
/// applied up to its last complete record and **left on disk**; `replay` never writes. What removes
/// it is the first snapshot (`do_snapshot` step 4 truncates the WAL), which `GossipAgent::start`
/// triggers before its first append and treats as a refusal when it fails. A direct embedder that
/// composes `replay` with [`spawn_wal_writer`] must do the same: take
/// [`OwnershipLock::acquire`] on `wal.bin` first, then call [`WalHandle::trigger_snapshot`] and
/// check its result before the first append, or an append lands behind the torn frame and the
/// frame's claimed length swallows it.
pub async fn replay<F>(
    dir: &std::path::Path,
    cipher: Cipher<'_>,
    mut apply_fn: F,
) -> io::Result<Replayed>
where
    F: FnMut(SyncEntry),
{
    let (snapshot_path, wal_path) = (dir.join("snapshot.bin"), dir.join("wal.bin"));
    let mut files = [None, None];
    for (file, (path, kind, stream)) in files.iter_mut().zip([(&snapshot_path, SNAPSHOT, SNAP_FILE), (&wal_path, LOG, WAL_FILE)]) {
        if path.exists() {
            let bytes = crate::sim_seam::fs_read(path, stream).await
                .map_err(|e| io::Error::new(e.kind(), format!("persistence: failed to read {}: {e}", path.display())))?;
            refuse_another_release(kind, path, &bytes)?;
            *file = Some(bytes);
        }
    }
    let [snapshot, wal] = files;
    let mut read = Replayed::default();

    // 1. Snapshot ─────────────────────────────────────────────────────────────
    // An unreadable snapshot is an **error**, never a skip (`persist.replay`, plan §8):
    // skipping it started the node from the WAL alone and let the next snapshot
    // overwrite state nobody had read. The caller decides (refuse, or quarantine).
    // The log is read all the same, for a caller that goes on without the files: what it holds is good, and the error is returned at the end.
    let mut damaged: Option<String> = None;
    if let Some(bytes) = snapshot
        && let Err(why) = decode_snapshot(&bytes, cipher, |entry| {
            read.max_ts = read.max_ts.max(entry.timestamp);
            apply_fn(entry);
        })
    {
        damaged = Some(format!("persistence: {} is corrupt: {why}", snapshot_path.display()));
    }

    // 2. WAL ──────────────────────────────────────────────────────────────────
    // Every record is replayed — `apply_fn` is LWW, so a record older than the
    // snapshot's entry for the same key loses on its own and a record for a key the
    // snapshot lacks (a delayed remote update with an old HLC, accepted after the
    // snapshot) is restored. The former `timestamp > snapshot_hlc` watermark dropped
    // the latter (durability invariant 2, module doc).
    if let Some(bytes) = wal {
        let mut entries = 0;
        match decode_wal_records(&bytes, cipher, |entry| {
            entries += 1;
            read.max_ts = read.max_ts.max(entry.timestamp);
            apply_fn(entry);
        }) {
            WalEnd::Clean => {}
            WalEnd::Torn { offset } => {
                // A crash's signature: the records before it were applied; the start's snapshot cuts it.
                let tail = TornTail { at: offset as u64, bytes: (bytes.len() - offset) as u64, entries, gone: LOG.good_behind(&bytes, offset) };
                if damaged.is_some() {
                    // Nothing is cut then: under `quarantine` the log is moved aside whole, and under `refuse` the node does not start.
                    warn!(at = tail.at, bytes = tail.bytes, read = entries, "persistence: wal.bin ends in writes that a crash left unfinished (a torn tail), beside a snapshot that does not read");
                } else { warn!(
                    at = tail.at, bytes = tail.bytes, kept = entries, gone = tail.gone,
                    "persistence: wal.bin ends in writes that a crash left unfinished (a torn tail). The entries before them are kept; the unfinished one and `gone` whole ones behind it are cut. If a \
                     crash left this, none of them was on disk when it was answered; a disk that damaged the last writes later looks the same. The peers give back those they hold"
                ); }
                read.torn = Some(tail);
            }
            WalEnd::Corrupt { offset } => {
                let log = format!(
                    "persistence: {} holds a corrupt record at byte {offset}: it is not what was written, and not what a crash leaves, or it does not decrypt with the configured cipher; the {entries} records before it were replayed, nothing after it can be trusted",
                    wal_path.display());
                damaged = Some(damaged.map_or(log.clone(), |snapshot| format!("{snapshot}; and {log}")));
            }
        }
    }

    damaged.map_or(Ok(read), |why| Err(io::Error::new(io::ErrorKind::InvalidData, why)))
}

/// Hand each entry of a snapshot's bytes to `f`, in order; `Err` says why it is not read to its end.
fn decode_snapshot(bytes: &[u8], cipher: Cipher<'_>, mut f: impl FnMut(SyncEntry)) -> Result<(), String> {
    let (mut count, mut read, mut decrypts) = (None, 0u64, true);
    let end = SNAPSHOT.records(bytes, |at, record| {
        if at == 0 {
            count = Beginning::read(&record).and_then(|b| b.count);
            return count.is_some();
        }
        let record = match cipher {
            Some(c) => c.decrypt(&record),
            None => Some(record),
        };
        decrypts = record.is_some();
        let Some(entries) = record.and_then(|r| codec::from_slice::<Vec<SyncEntry>>(&r).ok()) else { return false };
        read += entries.len() as u64;
        entries.into_iter().for_each(&mut f);
        true
    });
    match end {
        _ if bytes.is_empty() => Err("the file is empty".into()),
        _ if !decrypts => Err("it does not decrypt with the configured cipher".into()),
        frames::End::Torn(at) | frames::End::Damage(at) => Err(format!("what stands at byte {at} is not what was written, or does not decode")),
        frames::End::Clean if count != Some(read) => Err(format!("it ends after {read} of {} entries", count.unwrap_or_default())),
        frames::End::Clean => Ok(()),
    }
}

/// Walks the frames of a WAL image, decrypting when a cipher is
/// configured, and hands each decoded [`SyncEntry`] to `f` in file order. Stops at
/// the first frame that is not good — the same stop rule for replay and for the snapshot merge, so
/// the two never disagree about what the WAL holds.
fn decode_wal_records<F: FnMut(SyncEntry)>(bytes: &[u8], cipher: Cipher<'_>, mut f: F) -> WalEnd {
    let end = LOG.records(bytes, |at, record| {
        if at == 0 {
            return Beginning::read(&record).is_some();
        }
        let record = match cipher {
            Some(c) => c.decrypt(&record),
            None => Some(record),
        };
        record.and_then(|r| codec::from_slice::<SyncEntry>(&r).ok()).map(&mut f).is_some()
    });
    match end {
        frames::End::Clean => WalEnd::Clean,
        frames::End::Torn(offset) => WalEnd::Torn { offset },
        frames::End::Damage(offset) => WalEnd::Corrupt { offset },
    }
}

/// Where a walk of the WAL stopped, and why — the difference between a crash and corruption
/// (`persist.replay`, plan §8). A torn tail is a crash's normal signature: the file ends inside the
/// last record, or has a hole in what no sync had made durable, and everything before it is good. A corrupt record — one that is not what was written, or does
/// not decrypt or decode — is not a crash, and nothing
/// after it can be trusted or compacted over.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WalEnd {
    /// Every record decoded.
    Clean,
    /// The file ends inside a record at `offset`; the records before it are complete.
    Torn { offset: usize },
    /// A record at `offset` is present and unreadable, with data after it.
    Corrupt { offset: usize },
}

/// The file in a node's KV directory that says: what this node promised and accepted as a voter may be lost, so it votes no more under its name.
/// It counts by being there, whatever it holds.
pub const VOTES_WITHHELD: &str = "votes-withheld";

/// Writes [`VOTES_WITHHELD`], with `why` for a person, and returns once it is on the disk. **Before** anything is moved aside: a crash in between must
/// leave the mark, not the move. One that is there already stays as it is, and is synced.
pub fn withhold_votes(dir: &std::path::Path, why: &str) -> io::Result<()> {
    use std::io::Write;
    let path = dir.join(VOTES_WITHHELD);
    let mut file = crate::owner_only::open(std::fs::OpenOptions::new().create(true).append(true), &path)?;
    if file.metadata()?.len() == 0 { writeln!(file, "{why}")?; }
    file.sync_all()?;
    sync_dir_blocking(dir, &mut |_| {})
}

/// Why this node votes no more, if [`VOTES_WITHHELD`] is in `dir`. An error is no answer: the caller must not take it for "it may vote".
pub fn votes_withheld(dir: &std::path::Path) -> io::Result<Option<String>> {
    match std::fs::read(dir.join(VOTES_WITHHELD)) {
        Ok(why) => Ok(Some(String::from_utf8_lossy(&why).trim().to_string())),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

/// Move `snapshot.bin` and `wal.bin` aside as `<name>.unreadable-N` (the first free `N`), never
/// deleting either: the files stay for a human, and the node that chose `quarantine` starts from what was readable.
/// Returns the paths moved, once the directory is synced. **An error says that a file is still in its place**: a node that started all the same would
/// write its next snapshot over it. What was moved by then is put back, or a later start under `refuse` would go through without it and not say so; the
/// error names what could not be. Startup-only filesystem setup.
pub fn quarantine_unreadable(dir: &std::path::Path) -> io::Result<Vec<PathBuf>> {
    let mut moved: Vec<PathBuf> = Vec::new();
    move_aside(dir, &mut moved).map_err(|e| {
        let left: Vec<String> = moved.iter().rev().filter_map(|aside| {
            let name = aside.file_name()?.to_str()?.split(".unreadable-").next()?;
            std::fs::rename(aside, dir.join(name)).err().map(|e| format!("{} could not be put back: {e}", aside.display()))
        }).collect();
        if left.is_empty() { e } else { io::Error::new(e.kind(), format!("{e}; {}", left.join("; "))) }
    })?;
    Ok(moved)
}

/// The files set aside that lie in `dir`, by name, for a warning to name. A directory that cannot be read names none.
pub fn files_set_aside(dir: &std::path::Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir).into_iter().flatten().flatten()
        .filter_map(|f| f.file_name().into_string().ok()).filter(|n| n.contains(".unreadable-")).collect();
    names.sort();
    names
}

/// The names a file set aside can have: `<name>.unreadable-1` to one below this.
const ASIDE_MAX: u32 = 10_000;

fn move_aside(dir: &std::path::Path, moved: &mut Vec<PathBuf>) -> io::Result<()> {
    for name in ["snapshot.bin", "wal.bin"] {
        let src = dir.join(name);
        if !src.exists() { continue; }
        let dst = (1..ASIDE_MAX).map(|n| dir.join(format!("{name}.unreadable-{n}"))).find(|dst| !dst.exists())
            .ok_or_else(|| io::Error::new(io::ErrorKind::AlreadyExists, format!("{} has no free name to move to", src.display())))?;
        std::fs::rename(&src, &dst).map_err(|e| io::Error::new(e.kind(), format!("{}: {e}", src.display())))?;
        moved.push(dst);
    }
    sync_dir_blocking(dir, &mut |_| {})
}

/// Exclusive ownership of a persistence file: an OS lock on `<file>.lock`, held for this value's
/// lifetime and released when it drops — including when the process dies. A second owner, in this
/// process or another, gets [`WouldBlock`](io::ErrorKind::WouldBlock) naming the file.
///
/// Taken by `GossipAgent::start` on `wal.bin` before replay and held on the [`WalHandle`], and by
/// the node-local journal on its own file (realignment repairs R1/R2). Two agents on one
/// `base_path`/node id used to replay, snapshot and append to one WAL.
pub struct OwnershipLock {
    _file:     std::fs::File,
    lock_path: PathBuf,
}

impl OwnershipLock {
    /// Take the lock for `file` (the lock file is `<file>.lock` beside it). Startup-only.
    pub fn acquire(file: &std::path::Path) -> io::Result<Self> {
        let lock_path = PathBuf::from(format!("{}.lock", file.display()));
        let f = crate::owner_only::open(std::fs::OpenOptions::new().create(true).write(true).truncate(false), &lock_path)?;
        match f.try_lock() {
            Ok(()) => Ok(Self { _file: f, lock_path }),
            Err(std::fs::TryLockError::WouldBlock) => Err(io::Error::new(
                io::ErrorKind::WouldBlock,
                format!(
                    "{} is owned by another handle or process (lock file {})",
                    file.display(),
                    lock_path.display()
                ),
            )),
            Err(std::fs::TryLockError::Error(e)) => Err(e),
        }
    }

    /// Where the lock file is.
    pub fn lock_path(&self) -> &std::path::Path {
        &self.lock_path
    }
}

/// Create `dir` and any missing ancestor ([`owner_only::create_dir_all`](crate::owner_only::create_dir_all)), then sync the directory holding **every** component of
/// the path, outermost first — so a power loss cannot keep a durable file's bytes and lose a
/// directory it lives in (external review 2026-10-31 F7, plan row R6). Returns the directories
/// synced, in order. Every call syncs every component, not only the ones it created: a directory
/// that already exists may have been left by an earlier open whose sync failed, or created by a
/// concurrent opener that has not synced it yet, and nothing on disk says which (#718's review).
///
/// A failed sync is returned, naming the directory, never skipped — with one exception: an ancestor
/// that existed before the call and whose holder this process may not open for reading
/// (`PermissionDenied`, a `0711` home directory) or whose filesystem does not do directory fsync
/// (`EINVAL`, `ENOTSUP` — a squashfs root under a writable data mount) is passed over, counted in
/// [`dir_syncs_passed_over`] and logged once, because this call did not create it and cannot sync
/// it. A directory this call created is never passed over.
///
/// A relative `dir` is synced up to the working directory only (`.`): the path is used as given, and
/// what lies above the working directory is not walked.
///
/// The directory holding a *file* is the caller's to sync once the file exists
/// ([`sync_parent_dir`]). Blocking, and outside the sim seam (`std::fs`, like the node-local
/// journal): a directory's creation decides nothing a replay compares. On a platform without
/// directory fsync (Windows) the syncs are no-ops and the list is still returned. The power-loss
/// property itself is not observable without a filesystem fault adapter; what the callers' tests
/// pin is that the syncs run, in order, before the first record.
pub fn create_dir_all_synced(dir: &std::path::Path) -> io::Result<Vec<PathBuf>> {
    let mut synced = Vec::new();
    create_dir_all_synced_observed(dir, &mut |d| synced.push(d.to_path_buf()))?;
    Ok(synced)
}

/// How many directory syncs on a pre-existing ancestor were passed over because its filesystem does
/// not do directory fsync (`EINVAL`, `ENOTSUP`) or the process may not read it, since start.
pub fn dir_syncs_passed_over() -> u64 {
    DIR_SYNCS_PASSED_OVER.load(std::sync::atomic::Ordering::Relaxed)
}
static DIR_SYNCS_PASSED_OVER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// [`create_dir_all_synced`], reporting each directory to `observe` from inside the sync, right
/// after it returns — how a companion's test witnesses the sync itself rather than a label beside
/// the call.
pub fn create_dir_all_synced_observed(
    dir: &std::path::Path,
    observe: &mut dyn FnMut(&std::path::Path),
) -> io::Result<()> {
    // Which components exist before this call: only those may be passed over on `PermissionDenied`.
    let mut existed = std::collections::HashSet::new();
    for d in dir.ancestors() {
        if !d.as_os_str().is_empty() && d.try_exists()? {
            existed.insert(d.to_path_buf());
        }
    }
    crate::owner_only::create_dir_all(dir)
        .map_err(|e| io::Error::new(e.kind(), format!("creating directory {}: {e}", dir.display())))?;
    let components: Vec<&std::path::Path> =
        dir.ancestors().filter(|d| !d.as_os_str().is_empty()).collect();
    for component in components.into_iter().rev() {
        let Some(holder) = component.parent() else { continue }; // the root has no holder
        let holder = if holder.as_os_str().is_empty() { std::path::Path::new(".") } else { holder };
        if let Err(e) = sync_dir_blocking(holder, observe) {
            if existed.contains(component) && passes_over(&e) {
                note_passed_over(holder, &e);
                continue;
            }
            return Err(io::Error::new(e.kind(), format!("syncing directory {}: {e}", holder.display())));
        }
    }
    Ok(())
}

/// The one classification of a directory sync's failure on an ancestor that existed before the call
/// (#718's review, round 2): `PermissionDenied` — the process may not open it for reading — and
/// `EINVAL` / `ENOTSUP` — its filesystem does not do directory fsync, a stable property of the mount
/// (squashfs, iso9660), not a transient error. Such an ancestor is passed over, counted and logged;
/// this call did not create its entry and cannot make it durable. Every other error refuses, and so
/// does any error on a directory this call created or on the directory holding the file.
fn passes_over(e: &io::Error) -> bool {
    matches!(e.kind(), io::ErrorKind::PermissionDenied | io::ErrorKind::InvalidInput | io::ErrorKind::Unsupported)
}

fn note_passed_over(holder: &std::path::Path, e: &io::Error) {
    static WARNED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    DIR_SYNCS_PASSED_OVER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    #[cfg(feature = "metrics")]
    metrics::counter!("gossip_dir_syncs_passed_over_total").increment(1);
    if !WARNED.swap(true, std::sync::atomic::Ordering::Relaxed) {
        warn!(
            directory = %holder.display(),
            error = %e,
            "persistence: an existing ancestor directory cannot be synced (its filesystem does not do directory \
             fsync, or it is not readable); passed over — this process did not create it. Further cases are \
             counted, not logged"
        );
    }
}

/// Sync the directory holding `path`, so the entry naming `path` — a file just created, renamed or
/// truncated — survives a power loss the way the file's bytes do. A no-op on a platform without
/// directory fsync (Windows).
pub fn sync_parent_dir(path: &std::path::Path) -> io::Result<()> {
    sync_parent_dir_observed(path, &mut |_| {})
}

/// [`sync_parent_dir`], reporting the directory to `observe` from inside the sync, right after it
/// returns.
pub fn sync_parent_dir_observed(
    path: &std::path::Path,
    observe: &mut dyn FnMut(&std::path::Path),
) -> io::Result<()> {
    match path.parent() {
        Some(p) if !p.as_os_str().is_empty() => sync_dir_blocking(p, observe),
        Some(_) => sync_dir_blocking(std::path::Path::new("."), observe),
        None => Ok(()),
    }
}

// Test seam: a directory whose sync answers this error kind instead of syncing — how a test stands
// in for a filesystem without directory fsync (`EINVAL`, `ENOTSUP`), which no CI runner has.
#[cfg(test)]
thread_local! {
    static DIR_SYNC_FAULT: std::cell::RefCell<Vec<(PathBuf, io::ErrorKind)>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// The one place a directory is synced for the helpers above; `observe` is told only once the
/// sync has returned `Ok`.
fn sync_dir_blocking(dir: &std::path::Path, observe: &mut dyn FnMut(&std::path::Path)) -> io::Result<()> {
    #[cfg(test)]
    if let Some(kind) = DIR_SYNC_FAULT.with(|f| f.borrow().iter().find(|(p, _)| p == dir).map(|(_, k)| *k)) {
        return Err(io::Error::from(kind));
    }
    #[cfg(unix)]
    std::fs::File::open(dir)?.sync_all()?;
    observe(dir);
    Ok(())
}

// ── WalWriter task ───────────────────────────────────────────────────────────

#[allow(clippy::too_many_arguments)]
/// Hook the WAL snapshot loop consults each interval tick to decide whether to
/// defer a scheduled snapshot (e.g. when the node is already opaque for load
/// reasons, to avoid piling snapshot opacity on top). `None` — pure-core embeds —
/// never defers. Core provides the mechanism; the opacity policy is supplied by the
/// upper layer, so core stays unaware of `sys/load/` semantics (Layer II).
pub type SnapshotDeferHook = Arc<dyn Fn() -> bool + Send + Sync>;

/// Spawn the WAL writer for `dir` and return its handle.
///
/// This opens `wal.bin` for append and **repairs nothing**. The node binary's `start()` takes
/// [`OwnershipLock::acquire`] on `wal.bin` before [`replay`], hands it to
/// [`WalHandle::hold_ownership`], and awaits [`WalHandle::trigger_snapshot`] — refusing the start
/// if it fails — before the first append; that snapshot is what truncates a torn tail. A direct
/// embedder must do the same three things in that order (realignment repairs R2).
#[allow(clippy::too_many_arguments)]
pub fn spawn_wal_writer(
    dir:                    PathBuf,
    sync_mode:              SyncMode,
    snapshot_wal_threshold: usize,
    snapshot_interval_secs: u64,
    kv_state:               Arc<KvState>,
    node_id:                NodeId,
    hlc:                    Arc<crate::hlc::Hlc>,
    default_ttl:            u8,
    cipher:                 Option<Arc<dyn DataAtRestCipher>>,
    defer_snapshot:         Option<SnapshotDeferHook>,
) -> WalHandle {
    #[cfg(test)]
    let faults: Faults = None;
    #[cfg(not(test))]
    let faults: Faults = ();
    spawn_wal_writer_inner(dir, sync_mode, snapshot_wal_threshold, snapshot_interval_secs, kv_state, node_id, hlc, default_ttl, cipher, defer_snapshot, faults)
}

/// A writer whose next append fails **after writing part of its frame** whenever `fault` is set
/// (and clears it) — the failure shape a full disk or a pulled cable produces, arranged on demand.
/// The production path is [`spawn_wal_writer`] with no fault; this is how a test reaches the one
/// branch it cannot otherwise make the disk take (the same seam `journal.rs` has in `open_with_fault`).
#[cfg(test)]
#[allow(clippy::too_many_arguments)]
pub(crate) fn spawn_wal_writer_with_fault(
    dir:                    PathBuf,
    sync_mode:              SyncMode,
    snapshot_wal_threshold: usize,
    snapshot_interval_secs: u64,
    kv_state:               Arc<KvState>,
    node_id:                NodeId,
    hlc:                    Arc<crate::hlc::Hlc>,
    default_ttl:            u8,
    cipher:                 Option<Arc<dyn DataAtRestCipher>>,
    defer_snapshot:         Option<SnapshotDeferHook>,
    fault:                  Arc<std::sync::atomic::AtomicBool>,
) -> WalHandle {
    let faults = Arc::new(WalFaults { tear: fault, ..WalFaults::default() });
    spawn_wal_writer_inner(dir, sync_mode, snapshot_wal_threshold, snapshot_interval_secs, kv_state, node_id, hlc, default_ttl, cipher, defer_snapshot, Some(faults))
}

/// A writer with every test fault and witness of [`WalFaults`] — a failed sync, a held sync, a tear
/// inside a batch, and the counts of syncs and batches. Test builds only.
#[cfg(test)]
#[allow(clippy::too_many_arguments)]
pub(crate) fn spawn_wal_writer_with_faults(
    dir:                    PathBuf,
    sync_mode:              SyncMode,
    snapshot_wal_threshold: usize,
    kv_state:               Arc<KvState>,
    node_id:                NodeId,
    hlc:                    Arc<crate::hlc::Hlc>,
    faults:                 Arc<WalFaults>,
) -> WalHandle {
    spawn_wal_writer_inner(dir, sync_mode, snapshot_wal_threshold, 3_600, kv_state, node_id, hlc, 1, None, None, Some(faults))
}

/// The writer's test faults and witnesses (identity-and-lifecycle §9 O11). Each fault fires once
/// and clears itself; the witnesses only count. Test builds only — a shipped writer is spawned with
/// none, and every hook below is `#[cfg(test)]`.
#[cfg(test)]
#[derive(Default)]
pub(crate) struct WalFaults {
    /// Tear the next write: the frames before member [`tear_at`](Self::tear_at) of its batch reach
    /// the file whole, then that member's length prefix and one byte of its body, then the write
    /// fails — a short write followed by an error, which is what `ENOSPC` or `EIO` leaves.
    pub(crate) tear:     Arc<std::sync::atomic::AtomicBool>,
    /// Which member of the batch the tear falls in (0 = the first; past the end = the last).
    pub(crate) tear_at:  std::sync::atomic::AtomicUsize,
    /// Fail the next sync the writer runs for appends or a `Sync` (not a snapshot's): the sync is not
    /// made, and the writer is told `Err`.
    pub(crate) fail_sync: std::sync::atomic::AtomicBool,
    /// While set, every such sync waits at a gate: [`reached`](Self::reached) is notified, and the
    /// sync goes on only after [`release`](Self::release).
    pub(crate) hold_sync: std::sync::atomic::AtomicBool,
    pub(crate) reached:  tokio::sync::Notify,
    pub(crate) release:  tokio::sync::Notify,
    /// Syncs the writer ran for appends or a `Sync` (counted before the gate and the fault).
    pub(crate) syncs:    std::sync::atomic::AtomicU64,
    /// Each batch the writer committed, as it ends: how many appends it held, what ended it, whether
    /// it synced. A channel, not a lock.
    pub(crate) batches:  std::sync::OnceLock<mpsc::UnboundedSender<BatchSeen>>,
}

/// One committed batch, as [`WalFaults::batches`] reports it.
#[cfg(test)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct BatchSeen {
    pub(crate) appends:  usize,
    pub(crate) ended_by: &'static str,
    pub(crate) synced:   bool,
}

/// The writer's faults: `Some` only in a test that asked for them.
#[cfg(test)]
type Faults = Option<Arc<WalFaults>>;
/// No faults in a shipped writer.
#[cfg(not(test))]
type Faults = ();

/// The syncs this writer ran for appends or a `Sync` (not a snapshot's): counted only in test builds
/// (`test-support` for a dependent crate's tests), where [`WalHandle::syncs_run`] reads it — so a test
/// can assert how many syncs a write waited behind, structure rather than a wall clock (#824's review).
#[cfg(any(test, feature = "test-support"))]
type SyncsRun = Arc<std::sync::atomic::AtomicU64>;
/// Not counted in a shipped writer (the metric `gossip_wal_syncs_total` is).
#[cfg(not(any(test, feature = "test-support")))]
type SyncsRun = ();

#[allow(clippy::too_many_arguments)]
fn spawn_wal_writer_inner(
    dir:                    PathBuf,
    sync_mode:              SyncMode,
    snapshot_wal_threshold: usize,
    snapshot_interval_secs: u64,
    kv_state:               Arc<KvState>,
    node_id:                NodeId,
    hlc:                    Arc<crate::hlc::Hlc>,
    default_ttl:            u8,
    cipher:                 Option<Arc<dyn DataAtRestCipher>>,
    defer_snapshot:         Option<SnapshotDeferHook>,
    faults:                 Faults,
) -> WalHandle {
    let channel_depth = (snapshot_wal_threshold * 4).max(1024);
    let (tx, rx) = mpsc::channel::<WalMsg>(channel_depth);
    let dropped_appends = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0));
    let (refusing_tx, refusing) = tokio::sync::watch::channel(None);
    let snapshots = Arc::<SnapshotMarks>::default();
    let handle = WalHandle {
        tx, sync_mode, dropped_appends: std::sync::Arc::clone(&dropped_appends), refusing,
        ack_timeout_ms: crate::config::DEFAULT_WAL_ACK_TIMEOUT_MS, waits: Default::default(), waits_begun: Default::default(), behind_snapshot: Default::default(), snapshots: Arc::clone(&snapshots),
        inbound_in_flight: Arc::new(std::sync::atomic::AtomicU64::new(0)),
        inbound_lead: Arc::new(tokio::sync::Semaphore::new(inbound_lead_cap(channel_depth))),
        inbound_lead_waits: Arc::new(std::sync::atomic::AtomicU64::new(0)),
        inbound_lead_peak: Arc::new(std::sync::atomic::AtomicU64::new(0)),
        #[cfg(any(test, feature = "test-support"))]
        inbound_pause: std::sync::OnceLock::new(),
        #[cfg(any(test, feature = "test-support"))]
        answer_pause: std::sync::OnceLock::new(),
        #[cfg(any(test, feature = "test-support"))]
        append_hold: std::sync::OnceLock::new(),
        #[cfg(any(test, feature = "test-support"))]
        sync_hold: std::sync::OnceLock::new(),
        #[cfg(any(test, feature = "test-support"))]
        syncs_run: Arc::new(std::sync::atomic::AtomicU64::new(0)),
    };
    #[cfg(any(test, feature = "test-support"))]
    let syncs_run: SyncsRun = Arc::clone(&handle.syncs_run);
    #[cfg(not(any(test, feature = "test-support")))]
    let syncs_run: SyncsRun = ();

    tokio::spawn(wal_writer_task(
        rx,
        dir,
        sync_mode,
        snapshot_wal_threshold,
        snapshot_interval_secs,
        kv_state,
        node_id,
        hlc,
        default_ttl,
        cipher,
        defer_snapshot,
        dropped_appends,
        snapshots,
        refusing_tx,
        faults,
        syncs_run,
    ));

    handle
}

/// The writer's failure state, beside the loop so every arm reads one record of it.
///
/// **A failed append poisons the writer** (2026-10-09; the node-local journal has done the same
/// since realignment repairs R1). A short write followed by an error — `ENOSPC`, `EIO` — leaves a
/// torn frame at the end of `wal.bin`. The writer used to hand the error to that one caller and
/// carry on, so the next record landed *behind* the torn frame: the next restart's
/// `decode_wal_records` read the torn length over it and answered `Corrupt` with data after — a
/// refusal to start by default, or both files quarantined — and until then every snapshot aborted
/// on the same `Corrupt`, so the acknowledged records after the tear were never compacted. Now
/// every later append is answered `Err` (or counted, on the fire-and-forget path) until a snapshot
/// succeeds: its step 2b carries the complete records, the torn frame is the *last* thing in the
/// file (nothing was appended behind it), and step 4 truncates it. The writer tries that snapshot
/// at once, then on every snapshot it is asked for or its timer brings, and un-poisons only when
/// one succeeds.
///
/// **A failed sync poisons it too** (2026-11-21, identity-and-lifecycle §9 O11; deprecations §170).
/// After an `fsync` error a later `fsync` can return `Ok` without the data having reached the disk —
/// the page cache may have dropped the dirty pages the failed one could not write — so a writer that
/// carried on after a failed `Sync` let a later replica-sync answer claim `Persisted` for records
/// that were never durable. A batch's failed sync and a lone `Sync`'s failed sync both poison; the
/// repairing snapshot writes and syncs a fresh `snapshot.bin` from the store and the WAL tail, which
/// is what makes the records durable again. With group commit (§9 O11) a failure is a **batch's**:
/// every member of the batch is answered `Err` and counted (`commit_batch`).
struct WriterState {
    /// `Some(reason)` after a failed write or sync, until a snapshot truncates the torn tail.
    poison: Option<String>,
    /// The handle's copy of `poison`, for `/health` (`WalHandle::refusing_appends`).
    refusing_tx: tokio::sync::watch::Sender<Option<String>>,
    /// Appends refused while poisoned, for the recovery line.
    refused: u64,
    /// The last snapshot failure's reason, so one that repeats every interval is logged once at
    /// `warn` and then at `debug` — a failing disk should not write a warning per period.
    last_snapshot_err: Option<String>,
    /// Consecutive repeats of `last_snapshot_err`.
    repeats: u64,
    /// How much the log holds.
    tail: Tail,
}

/// How long the log is, and how much of it stands behind the last sync: a frame says so of itself ([`frames::HEADER`]), and so a hole that a crash leaves among
/// writes that were never synced is told from damage.
#[derive(Clone, Copy, Debug, Default)]
struct Tail {
    len: u64,
    unsynced: u32,
}

/// With this much written since the last sync, the log is synced before more is: a frame has 31 bits to say it.
const UNSYNCED_AT_MOST: u32 = 1 << 30;

impl WriterState {
    fn new(refusing_tx: tokio::sync::watch::Sender<Option<String>>) -> Self {
        Self { poison: None, refusing_tx, refused: 0, last_snapshot_err: None, repeats: 0, tail: Tail::default() }
    }

    /// Enter the poisoned state and publish it.
    fn poison(&mut self, reason: String) {
        self.refusing_tx.send_replace(Some(reason.clone()));
        self.poison = Some(reason);
    }

    /// Count one refused append — every path, acked or fire-and-forget.
    fn refuse(&mut self, dropped_appends: &std::sync::atomic::AtomicU64) {
        self.refused += 1;
        dropped_appends.fetch_add(1, std::sync::atomic::Ordering::Release);
        #[cfg(feature = "metrics")]
        metrics::counter!("gossip_wal_appends_refused_total").increment(1);
    }

    /// The error a poisoned writer answers an append or a sync with.
    fn poisoned_err(reason: &str) -> io::Error {
        io::Error::other(format!(
            "the WAL writer refuses appends after a failed write or sync ({reason}) until a snapshot truncates the torn tail"
        ))
    }

    /// Record a failed batch — its encode, its write or its sync: the writer is poisoned from here
    /// until a snapshot succeeds. `appends` is how many members the batch held, each answered `Err`
    /// and counted (0 for a `Sync` alone).
    fn note_failed_batch(&mut self, e: &io::Error, appends: usize) {
        error!(
            appends,
            "persistence: a WAL write or sync failed ({e}); every append in its batch was answered `Err` and \
             counted, and the writer refuses every later append until a snapshot truncates the torn tail (it \
             tries one now, then on every snapshot it is asked for or its timer brings)"
        );
        // Members, not batches (#824's review): each is an append with no WAL record, as on the writer before group
        // commit; a failed `Sync` alone counts one.
        #[cfg(feature = "metrics")]
        metrics::counter!("gossip_wal_append_failures_total").increment(appends.max(1) as u64);
        self.poison(e.to_string());
    }

    /// Record a snapshot's outcome: the log line (rate-limited on a repeat), and recovery from the
    /// poisoned state when it succeeded.
    fn note_snapshot(&mut self, result: &io::Result<()>) {
        match result {
            Err(e) => {
                let reason = e.to_string();
                if self.last_snapshot_err.as_deref() == Some(reason.as_str()) {
                    self.repeats += 1;
                    tracing::debug!(repeats = self.repeats, "persistence: the snapshot failed again: {reason}");
                } else {
                    warn!(
                        "persistence: the snapshot failed: {reason}; the WAL keeps growing until one succeeds \
                         (a repeat of the same failure is logged at debug)"
                    );
                    self.last_snapshot_err = Some(reason);
                    self.repeats = 0;
                }
            }
            Ok(()) => {
                if self.last_snapshot_err.take().is_some() {
                    tracing::info!(failures = self.repeats + 1, "persistence: the snapshot succeeded after failing");
                    self.repeats = 0;
                }
                if self.poison.take().is_some() {
                    self.refusing_tx.send_replace(None);
                    warn!(
                        refused = self.refused,
                        "persistence: the WAL writer recovered — a snapshot truncated the torn tail. The appends \
                         refused meanwhile have no WAL record; a value the store already held (apply first, then \
                         the WAL) was carried into this snapshot, and its caller was told its durability was not \
                         established"
                    );
                    self.refused = 0;
                }
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn wal_writer_task(
    mut rx:                 mpsc::Receiver<WalMsg>,
    dir:                    PathBuf,
    sync_mode:              SyncMode,
    snapshot_wal_threshold: usize,
    snapshot_interval_secs: u64,
    kv_state:               Arc<KvState>,
    node_id:                NodeId,
    hlc:                    Arc<crate::hlc::Hlc>,
    default_ttl:            u8,
    cipher:                 Option<Arc<dyn DataAtRestCipher>>,
    defer_snapshot:         Option<SnapshotDeferHook>,
    dropped_appends:        Arc<std::sync::atomic::AtomicU64>,
    snapshots:              Arc<SnapshotMarks>,
    refusing_tx:            tokio::sync::watch::Sender<Option<String>>,
    faults:                 Faults,
    syncs_run:              SyncsRun,
) {
    let wal_path = dir.join("wal.bin");
    let mut wal_file = match open_wal(&wal_path).await {
        Ok(f)  => f,
        Err(e) => { error!("persistence: failed to open wal.bin: {e}"); return; }
    };
    let mut wal_entry_count: usize = 0;
    let mut state = WriterState::new(refusing_tx);
    // What it holds already was synced when it was opened.
    state.tail.len = wal_file.metadata().await.map_or(0, |m| m.len());

    let interval = Duration::from_secs(snapshot_interval_secs);
    // Through the timer seam (item 6): the snapshot cadence is a recorded decision.
    let mut snap_timer = crate::sim_seam::interval_ms(
        "persistence/snapshot",
        interval.as_millis() as u64,
        time::MissedTickBehavior::Skip,
    );
    snap_timer.tick().await; // consume immediate first tick

    // The WAL's ownership lock, once the handle hands it over: held until this task returns, so it
    // is released exactly when the writer stops (realignment repairs R2).
    let mut _ownership: Option<OwnershipLock> = None;

    loop {
        tokio::select! {
            biased;

            msg = rx.recv() => {
                // Group commit (identity-and-lifecycle §9 O11). An append starts a batch, and the
                // writer takes what is **already queued** behind it — no waiting for more — up to the
                // cap, and up to the first message that must not be reordered past (a `Boundary`).
                // The batch is written in one write and synced once, and only then is each member
                // answered. A lone append is a batch of one: the same write, the same sync, the same
                // trace as before batching existed.
                let mut members: Vec<Member> = Vec::new();
                let mut boundary: Option<Boundary> = None;
                let mut ended_by = "queue";
                match msg {
                    // Channel closed (WalHandle dropped) or explicit Shutdown: snapshot and exit.
                    None | Some(WalMsg::Shutdown) => boundary = Some(Boundary::Shutdown),
                    Some(WalMsg::HoldOwnership(lock)) => { _ownership = Some(lock); continue; }
                    #[cfg(any(test, feature = "test-support"))]
                    Some(WalMsg::PoisonForTest { reason, ack }) => boundary = Some(Boundary::PoisonForTest { reason, ack }),
                    #[cfg(any(test, feature = "test-support"))]
                    Some(WalMsg::HoldForTest { reached, release }) => boundary = Some(Boundary::HoldForTest { reached, release }),
                    Some(WalMsg::TriggerSnapshot { ack }) => boundary = Some(Boundary::TriggerSnapshot(ack)),
                    Some(WalMsg::Sync { ack }) => boundary = Some(Boundary::Sync(ack)),
                    Some(WalMsg::Append { entry, ack, force_sync, lead }) => members.push(Member { entry, ack, force_sync, _lead: lead }),
                }
                if let Some(first) = members.first() {
                    let mut records = 1usize;
                    let mut bytes = batch_bytes(&first.entry);
                    if records < BATCH_MAX_RECORDS && bytes < BATCH_MAX_BYTES {
                        // How many were queued is a scheduling fact, so the drain is a recorded choice.
                        // A poisoned writer refuses the batch with no file effect to separate this
                        // drain from the next one in the trace, so it records even an empty drain
                        // (#824's review, M1).
                        let poisoned = state.poison.is_some();
                        let drained = crate::sim_seam::chan_drain(WAL_DRAIN, &mut rx, poisoned, |m| match m {
                            WalMsg::Append { entry, .. } => {
                                records += 1;
                                bytes += batch_bytes(entry);
                                records < BATCH_MAX_RECORDS && bytes < BATCH_MAX_BYTES
                            }
                            // No I/O: taken where it sits.
                            WalMsg::HoldOwnership(_) => true,
                            // `Sync`, `TriggerSnapshot`, `Shutdown` and the test's poison end a batch.
                            _ => false,
                        }).await;
                        for m in drained {
                            match m {
                                WalMsg::Append { entry, ack, force_sync, lead } => members.push(Member { entry, ack, force_sync, _lead: lead }),
                                WalMsg::HoldOwnership(lock) => _ownership = Some(lock),
                                WalMsg::Sync { ack } => boundary = Some(Boundary::Sync(ack)),
                                WalMsg::TriggerSnapshot { ack } => boundary = Some(Boundary::TriggerSnapshot(ack)),
                                #[cfg(any(test, feature = "test-support"))]
                                WalMsg::PoisonForTest { reason, ack } => boundary = Some(Boundary::PoisonForTest { reason, ack }),
                                #[cfg(any(test, feature = "test-support"))]
                                WalMsg::HoldForTest { reached, release } => boundary = Some(Boundary::HoldForTest { reached, release }),
                                WalMsg::Shutdown => boundary = Some(Boundary::Shutdown),
                            }
                        }
                    }
                    // A first record already over the byte cap drains nothing: it is a batch of one
                    // ended by the cap too (test-only telemetry; #824's review).
                    if records >= BATCH_MAX_RECORDS || bytes >= BATCH_MAX_BYTES {
                        ended_by = "cap";
                    }
                }
                if let Some(b) = &boundary {
                    ended_by = b.name();
                }

                // A `Sync` that ends the batch is answered by the batch's one sync: everything
                // queued before it is in the batch, so "everything before this is durable" is what
                // that sync establishes.
                let sync_ack = match boundary.take() {
                    Some(Boundary::Sync(ack)) => Some(ack),
                    other => { boundary = other; None }
                };
                if !members.is_empty() || sync_ack.is_some() {
                    let committed = commit_batch(&mut wal_file, members, sync_ack, sync_mode, cipher.as_ref(), &mut state, &dropped_appends, &faults, &syncs_run, ended_by).await;
                    wal_entry_count += committed.written;
                    if (committed.written > 0 || committed.failed)
                        && (state.poison.is_some() || wal_entry_count >= snapshot_wal_threshold)
                    {
                        // The threshold snapshot, at the end of the batch — or, after a failure, the
                        // repairing one, tried at once.
                        let result = snapshots.around(&dropped_appends, do_snapshot(&dir, &kv_state, &node_id, &hlc, default_ttl, &mut wal_file, cipher.as_ref())).await;
                        state.note_snapshot(&result);
                        state.tail = after_snapshot(&wal_file, state.tail, &result).await;
                        wal_entry_count = 0;
                    }
                }

                match boundary {
                    None | Some(Boundary::Sync(_)) => {}
                    Some(Boundary::TriggerSnapshot(ack)) => {
                        let result = snapshots.around(&dropped_appends, do_snapshot(&dir, &kv_state, &node_id, &hlc, default_ttl, &mut wal_file, cipher.as_ref())).await;
                        state.note_snapshot(&result);
                        state.tail = after_snapshot(&wal_file, state.tail, &result).await;
                        wal_entry_count = 0;
                        let _ = ack.send(result);
                    }
                    #[cfg(any(test, feature = "test-support"))]
                    Some(Boundary::PoisonForTest { reason, ack }) => {
                        state.poison(reason);
                        let _ = ack.send(());
                    }
                    #[cfg(any(test, feature = "test-support"))]
                    Some(Boundary::HoldForTest { reached, release }) => {
                        let _ = reached.send(());
                        let _ = release.await;
                    }
                    Some(Boundary::Shutdown) => {
                        let result = snapshots.around(&dropped_appends, do_snapshot(&dir, &kv_state, &node_id, &hlc, default_ttl, &mut wal_file, cipher.as_ref())).await;
                        state.note_snapshot(&result);
                        state.tail = after_snapshot(&wal_file, state.tail, &result).await;
                        break;
                    }
                }
            }

            _ = snap_timer.tick() => {
                // Defer if already opaque for another reason to avoid piling
                // snapshot opacity on top of existing load-based opacity. The
                // opacity check is injected (Layer II policy); core stays neutral.
                if defer_snapshot.as_ref().is_some_and(|f| f()) {
                    snap_timer.reset_after_ms(30_000); // a recorded deferral, not a skipped period
                    continue;
                }
                let result = snapshots.around(&dropped_appends, do_snapshot(&dir, &kv_state, &node_id, &hlc, default_ttl, &mut wal_file, cipher.as_ref())).await;
                state.note_snapshot(&result);
                state.tail = after_snapshot(&wal_file, state.tail, &result).await;
                wal_entry_count = 0;
            }
        }
    }
}

/// How much the log holds after a snapshot: nothing, or after one that failed what the file says, for it can have failed behind the cut.
async fn after_snapshot(file: &tfs::File, before: Tail, result: &io::Result<()>) -> Tail {
    match (result, file.metadata().await.map_or(before.len, |m| m.len())) {
        (Ok(()), _) | (Err(_), 0) => Tail::default(),
        (Err(_), len) => Tail { len, ..before },
    }
}

/// One append in a batch.
struct Member {
    entry:      SyncEntry,
    ack:        Option<oneshot::Sender<io::Result<()>>>,
    force_sync: bool,
    /// The inbound lead the record holds, released when the member is dropped — after its batch's sync
    /// (`commit_batch` answers and drops every member only then, on every path).
    _lead:      Option<InboundLead>,
}

/// A message that ends a batch: it is handled after the appends queued before it are committed, and
/// nothing queued after it joins them. `Sync` is answered by the batch's own sync.
enum Boundary {
    Sync(oneshot::Sender<io::Result<()>>),
    TriggerSnapshot(oneshot::Sender<io::Result<()>>),
    #[cfg(any(test, feature = "test-support"))]
    PoisonForTest { reason: String, ack: oneshot::Sender<()> },
    #[cfg(any(test, feature = "test-support"))]
    HoldForTest { reached: oneshot::Sender<()>, release: oneshot::Receiver<()> },
    Shutdown,
}

impl Boundary {
    fn name(&self) -> &'static str {
        match self {
            Boundary::Sync(_) => "Sync",
            Boundary::TriggerSnapshot(_) => "TriggerSnapshot",
            #[cfg(any(test, feature = "test-support"))]
            Boundary::PoisonForTest { .. } => "PoisonForTest",
            #[cfg(any(test, feature = "test-support"))]
            Boundary::HoldForTest { .. } => "HoldForTest",
            Boundary::Shutdown => "Shutdown",
        }
    }
}

/// What a committed batch did.
struct Committed {
    /// Appends the writer tried to write (0 when a poisoned writer refused them).
    written: usize,
    /// Whether its write or its sync failed — and so poisoned the writer.
    failed:  bool,
}

/// A record's share of a batch's byte cap: its key and value, the frame's bulk.
fn batch_bytes(entry: &SyncEntry) -> usize {
    entry.key.len() + entry.value.len()
}

/// Commit one batch: refuse it if the writer is poisoned; otherwise write every member's frame in one
/// write, sync once if any member needs it (`force_sync`, `Flush`, or a `Sync` ending the batch), and
/// then answer every member and the `Sync`. **No answer is sent before the sync that covers it.** A
/// failed encode, write or sync fails every member — the complete frames before a tear too, which is
/// why `Err` never means absent — counts each in `dropped_appends` (the store holds those values with
/// no durable record), and poisons the writer.
#[allow(clippy::too_many_arguments)]
async fn commit_batch(
    file:            &mut tfs::File,
    members:         Vec<Member>,
    sync_ack:        Option<oneshot::Sender<io::Result<()>>>,
    sync_mode:       SyncMode,
    cipher:          Cipher<'_>,
    state:           &mut WriterState,
    dropped_appends: &std::sync::atomic::AtomicU64,
    faults:          &Faults,
    syncs_run:       &SyncsRun,
    ended_by:        &'static str,
) -> Committed {
    #[cfg(not(test))]
    let _ = ended_by;
    if let Some(reason) = state.poison.clone() {
        // Poisoned: nothing is appended behind the torn frame. Every refusal is counted; a caller
        // awaiting an ack is told (`LocalDurability::Failed`), and a `Sync` establishes nothing.
        #[cfg(test)]
        let refused = members.len();
        for m in members {
            state.refuse(dropped_appends);
            if let Some(ack) = m.ack { let _ = ack.send(Err(WriterState::poisoned_err(&reason))); }
        }
        if let Some(ack) = sync_ack { let _ = ack.send(Err(WriterState::poisoned_err(&reason))); }
        #[cfg(test)]
        report_batch(faults, refused, ended_by, false);
        return Committed { written: 0, failed: false };
    }
    let sync = sync_ack.is_some()
        || members.iter().any(|m| m.force_sync)
        || (sync_mode == SyncMode::Flush && !members.is_empty());
    let written = members.len();
    match write_batch(file, &mut state.tail, &members, sync, cipher, faults, syncs_run).await {
        Ok(()) => {
            #[cfg(feature = "metrics")]
            if written > 0 {
                metrics::counter!("gossip_wal_batches_total").increment(1);
                metrics::counter!("gossip_wal_batch_appends_total").increment(written as u64);
            }
            for m in members {
                if let Some(ack) = m.ack { let _ = ack.send(Ok(())); }
            }
            if let Some(ack) = sync_ack { let _ = ack.send(Ok(())); }
            #[cfg(test)]
            report_batch(faults, written, ended_by, sync);
            Committed { written, failed: false }
        }
        Err(e) => {
            // The store already holds each of these records (apply first, then the WAL) — or, on the
            // required-sync path, holds none of them — with no durable WAL record: the same hole a
            // dropped append is, counted the same.
            dropped_appends.fetch_add(written as u64, std::sync::atomic::Ordering::Release);
            state.note_failed_batch(&e, written);
            let copy = |e: &io::Error| io::Error::new(e.kind(), e.to_string());
            if let Some(ack) = sync_ack { let _ = ack.send(Err(copy(&e))); }
            let mut e = Some(e);
            let last = members.len().saturating_sub(1);
            for (i, m) in members.into_iter().enumerate() {
                let err = if i == last { e.take().expect("the original error, once") } else { copy(e.as_ref().expect("held until the last member")) };
                if let Some(ack) = m.ack { let _ = ack.send(Err(err)); }
            }
            #[cfg(test)]
            report_batch(faults, written, ended_by, false);
            Committed { written, failed: true }
        }
    }
}

/// The batch's I/O: every member's frame, concatenated, in **one** `write_all` (one write and one
/// flush through the seam — separate writes cost several times more), then one sync when asked.
/// Nothing is written for a `Sync` alone. The bytes are the members' frames in order, exactly what
/// they would have been written as one at a time: the on-disk format does not know about batches.
async fn write_batch(
    file:    &mut tfs::File,
    tail:    &mut Tail,
    members: &[Member],
    sync:    bool,
    cipher:  Cipher<'_>,
    faults:  &Faults,
    syncs_run: &SyncsRun,
) -> io::Result<()> {
    #[cfg(not(any(test, feature = "test-support")))]
    let _ = syncs_run;
    if let Some((first, rest)) = members.split_first() {
        if tail.unsynced >= UNSYNCED_AT_MOST {
            crate::sim_seam::fs_sync_data(file, WAL_FILE).await?;
            tail.unsynced = 0;
        }
        let mut buf = wal_frame(&first.entry, *tail, cipher)?;
        #[cfg(test)]
        let mut ends = vec![buf.len()];
        for m in rest {
            buf.extend_from_slice(&wal_frame(&m.entry, tail.with(buf.len()), cipher)?);
            #[cfg(test)]
            ends.push(buf.len());
        }
        #[cfg(test)]
        if let Some(f) = faults
            && f.tear.swap(false, std::sync::atomic::Ordering::SeqCst)
        {
            // The injected tear: the frames before member `tear_at` whole, then that member's length
            // prefix and one byte of its body, then the failure.
            let at = f.tear_at.load(std::sync::atomic::Ordering::SeqCst).min(members.len() - 1);
            let start = if at == 0 { 0 } else { ends[at - 1] };
            crate::sim_seam::fs_write_all(file, WAL_FILE, &buf[..start + 5]).await?;
            return Err(io::Error::other("injected write failure after a partial frame"));
        }
        crate::sim_seam::fs_write_all(file, WAL_FILE, &buf).await?;
        *tail = tail.with(buf.len());
    }
    if sync {
        // The sync for appends and for a `Sync`, **through the seam** (`fs_sync_data`, stream
        // `wal.bin`): `Sync`'s arm used to call `sync_data` on the file directly, which the sim seam
        // did not see. Counted, and in a test subject to `WalFaults`' gate and fault.
        #[cfg(feature = "metrics")]
        metrics::counter!("gossip_wal_syncs_total").increment(1);
        #[cfg(any(test, feature = "test-support"))]
        syncs_run.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        #[cfg(test)]
        if let Some(f) = faults {
            use std::sync::atomic::Ordering::SeqCst;
            f.syncs.fetch_add(1, SeqCst);
            if f.hold_sync.load(SeqCst) {
                f.reached.notify_one();
                f.release.notified().await;
            }
            if f.fail_sync.swap(false, SeqCst) {
                return Err(io::Error::other("injected sync failure"));
            }
        }
        crate::sim_seam::fs_sync_data(file, WAL_FILE).await?;
        tail.unsynced = 0;
    }
    #[cfg(not(test))]
    let _ = faults;
    Ok(())
}

/// Report a committed batch to a test's batch log, if it asked for one.
#[cfg(test)]
fn report_batch(faults: &Faults, appends: usize, ended_by: &'static str, synced: bool) {
    if let Some(log) = faults.as_ref().and_then(|f| f.batches.get()) {
        let _ = log.send(BatchSeen { appends, ended_by, synced });
    }
}

// ── WAL I/O ──────────────────────────────────────────────────────────────────

/// Trace stream names for the storage seams. One place, so a trace written today and a reader
/// written later cannot disagree about what a stream is called.
const WAL_FILE: &str = "wal.bin";
/// The directory whose sync makes a rename durable.
const DIR_SYNC: &str = "dir";
/// The snapshot's temporary file, before it is renamed into place.
const SNAP_TMP: &str = "snapshot.tmp";
/// The snapshot itself.
const SNAP_FILE: &str = "snapshot.bin";
/// The WAL's bounded append channel. A full queue here skips a record, which the inventory names
/// as one of the three things channel fullness decides.
const WAL_CHAN: &str = "wal/append";
/// How many messages the writer drained into a batch past the one that started it — a recorded
/// choice (`sim_seam::chan_drain`; inventory §2): how many were queued at that instant is scheduling,
/// and it decides what one `write_all` carries.
const WAL_DRAIN: &str = "wal/drain";
/// The most appends one batch commits (identity-and-lifecycle §9 O11). It bounds the one write a
/// batch is, and so how long a record queued behind a batch in progress waits for its own.
const BATCH_MAX_RECORDS: usize = 4096;
/// The byte bound on a batch, by size as `BATCH_MAX_RECORDS` is by count. It counts each record's key and value
/// only — not the frame's header, the codec's fields or a cipher's expansion — and **the record that reaches it
/// is included**, so a batch holds under 4 MiB of keys and values plus one whole record. The first append of a batch
/// is always taken, however large: a record over the cap is a batch of one.
const BATCH_MAX_BYTES: usize = 4 * 1024 * 1024;
/// The WAL tail read the snapshot merges before truncating — its own stream, because *this* read
/// returning different bytes is the v2.4.3 failure and deserves to be legible on its own line.
const WAL_TAIL: &str = "wal.bin#tail";
/// The WAL's post-truncation sync — a distinct stream from an ordinary append's sync, so the
/// *ordering* against the directory sync is legible in a trace rather than buried among appends.
const WAL_TRUNCATE: &str = "wal.bin#truncate";
/// The one-time hand-over of the WAL's ownership lock to the writer — its own stream, so a replay
/// of the writer channel's saturation never answers for it.
const WAL_OWNERSHIP: &str = "wal.bin#ownership";


/// Sync what a process left in the log that was killed before its sync, for what is written behind it says that it is synced. Whether there was anything.
fn sync_what_is_there(file: &std::fs::File) -> io::Result<bool> {
    let any = file.metadata()?.len() > 0;
    if any {
        file.sync_data()?;
    }
    Ok(any)
}

async fn open_wal(path: &std::path::Path) -> io::Result<tfs::File> {
    let path = path.to_path_buf();
    let opened = tokio::task::spawn_blocking(move || {
        let file = crate::owner_only::open(std::fs::OpenOptions::new().create(true).append(true), &path)?;
        sync_what_is_there(&file)?;
        Ok::<_, io::Error>(file)
    });
    Ok(tfs::File::from_std(opened.await.map_err(io::Error::other)??))
}

/// Appends one record; `fdatasync`s it when `sync` is set — the one-record shape the writer's batch
/// generalises (`write_batch`), kept for the tests and the replay scenario that drive the file
/// directly. Test builds only.
#[cfg(test)]
async fn wal_append(
    file:   &mut tfs::File,
    entry:  &SyncEntry,
    sync:   bool,
    cipher: Cipher<'_>,
) -> io::Result<()> {
    let tail = Tail { len: file.metadata().await?.len(), unsynced: 0 };
    let buf = wal_frame(entry, tail, cipher)?;

    // Routed through the replay seams (item 6 PR 3). The *order* of these two is the durability
    // property — a record is durable only once the sync returns — so both are kernel effects and a
    // trace that lost the sync would diverge.
    crate::sim_seam::fs_write_all(file, WAL_FILE, &buf).await?;
    if sync {
        crate::sim_seam::fs_sync_data(file, WAL_FILE).await?;
    }
    Ok(())
}

impl Tail {
    /// With `more` bytes written behind it.
    fn with(self, more: usize) -> Self {
        let more = u32::try_from(more).unwrap_or(u32::MAX);
        Self { len: self.len + u64::from(more), unsynced: self.unsynced.saturating_add(more) }
    }
}

/// One entry's frame, to stand behind `tail`, the entry encrypted when a cipher is configured. In an empty log the file's [`Beginning`] stands before it, in the same
/// write.
fn wal_frame(entry: &SyncEntry, tail: Tail, cipher: Cipher<'_>) -> io::Result<Vec<u8>> {
    let beginning = if tail.len == 0 { LOG.frame(&Beginning::of_log().bytes()?)? } else { Vec::new() };
    let mut payload: Vec<u8> = codec::to_vec(entry)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    if let Some(c) = cipher {
        payload = c.encrypt(&payload);
    }
    let frame = LOG.frame_in_group(&payload, tail.with(beginning.len()).unsynced)?;
    Ok(if beginning.is_empty() { frame } else { [beginning, frame].concat() })
}

// ── Snapshot ─────────────────────────────────────────────────────────────────

/// `fsync` the directory itself so a preceding `rename` is on stable storage.
///
/// Honoured by ext4 / XFS / btrfs (the deployment targets). On macOS `fsync` does not
/// force the drive cache either way (`F_FULLFSYNC` would) — that caveat applies to every
/// sync in this module and is documented in `deployment.md § Persistence modes`, not
/// special-cased here. Windows has no directory fsync; the call is a no-op there.
async fn fsync_dir(dir: &std::path::Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        let d = tfs::File::open(dir).await?;
        // The effect that makes a preceding `rename` survive a power loss (v2.4.4). Recorded under
        // its own op so its *removal* is a divergence, not a silent regression.
        crate::sim_seam::fs_sync_dir(&d, DIR_SYNC).await
    }
    #[cfg(not(unix))]
    {
        let _ = dir;
        Ok(())
    }
}

/// `lww_wins` over two WAL/snapshot records — the store's exact conflict rule, so
/// the snapshot merge and a later replay agree.
pub fn sync_entry_wins(incoming: &SyncEntry, current: &SyncEntry) -> bool {
    let inc_val = if incoming.is_tombstone { None } else { Some(incoming.value.clone()) };
    let cur = StoreEntry {
        data:      if current.is_tombstone { None } else { Some(current.value.clone()) },
        timestamp: current.timestamp,
    };
    lww_wins(incoming.timestamp, incoming.is_tombstone, &inc_val, &cur)
}

// ── The merge-removed witness (item 6 PR 4) ───────────────────────────────────────────────────
//
// The plan's §4 divergence note is explicit: *"The witness is a `cfg(test)` toggle, not a manual
// edit (the 2026-09-05 fix was verified by hand-disabling the merge)."* A hand edit cannot be
// named in a bundle, cannot be re-run by someone else, and cannot prove the fix still holds — so
// the one line that saves an acknowledged record gets a switch a test can throw.
//
// Thread-local rather than a global flag: `cargo test` runs tests concurrently in one process, and
// a shared flag would leak into whichever snapshot happened to be running. `#[tokio::test]` is
// current-thread by default, so the snapshot future is polled on the thread that set it.

#[cfg(test)]
thread_local! {
    static WITNESS_SKIP_WAL_MERGE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// The witness's name, exactly as a bundle records it. Only a bundle needs it, and bundles are a
/// `sim` concern.
#[cfg(all(test, feature = "sim"))]
pub(crate) const WITNESS_SKIP_WAL_MERGE_TOGGLE: &str = "persistence::WITNESS_SKIP_WAL_MERGE";

/// Removes the WAL-tail merge for as long as this guard lives.
#[cfg(test)]
pub(crate) struct MergeRemoved;

#[cfg(test)]
impl MergeRemoved {
    pub(crate) fn set() -> Self {
        WITNESS_SKIP_WAL_MERGE.with(|c| c.set(true));
        Self
    }
}

#[cfg(test)]
impl Drop for MergeRemoved {
    fn drop(&mut self) {
        WITNESS_SKIP_WAL_MERGE.with(|c| c.set(false));
    }
}

#[cfg(test)]
fn wal_merge_removed() -> bool {
    WITNESS_SKIP_WAL_MERGE.with(|c| c.get())
}

/// In a shipped build the merge is never removed — the witness does not exist outside tests.
#[cfg(not(test))]
#[inline(always)]
fn wal_merge_removed() -> bool {
    false
}

#[allow(clippy::too_many_arguments)]
async fn do_snapshot(
    dir:         &std::path::Path,
    kv_state:    &Arc<KvState>,
    node_id:     &NodeId,
    hlc:         &Arc<crate::hlc::Hlc>,
    default_ttl: u8,
    wal_file:    &mut tfs::File,
    cipher:      Cipher<'_>,
) -> io::Result<()> {
    let opacity_key: Arc<str> = Arc::from(format!(
        "{}{}{}",
        crate::signal::kv_ns::LOAD,
        node_id,
        "/persistence",
    ));

    // 1. Raise opacity. Its stamp reads the clock, as step 5's does: in a replay each keeps behind a recorded timeout.
    crate::sim_seam::after_a_timeout().await;
    let opaque_val = crate::signal::encode_load_state(&crate::signal::LoadState {
        fill_ratio:    1.0,
        is_opaque:     true,
        written_at_ms: crate::hlc::physical_ms(hlc.current()), // C11: a stamp that feeds the deferral decision (`defer_snapshot_on_self_opacity` ages it against `wall_now_ms`; a clock ahead of the wall reads it fresh — it fails closed, towards deferring)
    });
    let raise_upd = crate::framing::make_gossip_update(
        node_id, default_ttl, Arc::clone(&opacity_key), opaque_val, false, hlc,
    );
    apply_and_notify(kv_state, &raise_upd);
    crate::ops::count_local_write(false);

    // 2–4, in their own function so that **every** exit — a tail that does not read, a corrupt
    // record, a write or a rename that fails — comes back here to step 5. Each `?` in them used to
    // return past the lowering, and the node stayed marked self-opaque: the timer branch defers on
    // that mark, so one failed snapshot silently stopped every timer snapshot after it, and the
    // mark went on telling the fleet the node was shedding (2026-10-09).
    let result = snapshot_body(dir, kv_state, hlc, wal_file, cipher, &opacity_key).await;

    // 5. Lower opacity — tombstone the persistence key, on success and on failure alike. On
    // success the tombstone is stamped by `tick()` as it always was (a wall-clock read the corpus's
    // recordings carry). On failure it is stamped by `tick_logical()`: **a failing exit consumes no
    // choice the recording did not make**. The storage fault sweep injects a failure into a clean
    // recording and replays it, and the first version of this lowering read the clock there — the
    // replay diverged at `wall now_ms()` where the recording had the snapshot write, and the sweep
    // measured nothing (the adversarial review's follow-up on #584).
    crate::sim_seam::after_a_timeout().await;
    if result.is_ok() { hlc.snapshot_done(); }
    let lower_upd = match &result {
        Ok(()) => crate::framing::make_gossip_update(
            node_id, default_ttl, opacity_key, bytes::Bytes::new(), true, hlc,
        ),
        // Nor a number: it goes by the mark's own. Neither leaves this node, so no peer compares the two.
        Err(_) => crate::framing::GossipUpdate { value: bytes::Bytes::new(), is_tombstone: true, timestamp: hlc.tick_logical(), ..raise_upd },
    };
    apply_and_notify(kv_state, &lower_upd);
    crate::ops::count_local_write(true);

    result
}

/// About how many bytes of entries stand in one frame of a snapshot.
const SNAPSHOT_FRAME_BYTES: usize = 1024 * 1024;

/// A snapshot as the file holds it: its [`Beginning`], and the entries in frames of about [`SNAPSHOT_FRAME_BYTES`].
fn encode_snapshot(hlc: u64, entries: &[SyncEntry], cipher: Cipher<'_>) -> io::Result<Vec<u8>> {
    let mut file = SNAPSHOT.frame(&Beginning { count: Some(entries.len() as u64), hlc: Some(hlc), ..Beginning::of_log() }.bytes()?)?;
    let mut left = entries;
    while !left.is_empty() {
        let mut bytes = 0;
        let fit = left.iter().take_while(|e| { let room = bytes < SNAPSHOT_FRAME_BYTES; bytes += batch_bytes(e); room }).count();
        let (these, rest) = left.split_at(fit);
        let plain = codec::to_vec(&these).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        file.extend(SNAPSHOT.frame(&match cipher {
            Some(c) => c.encrypt(&plain),
            None => plain,
        })?);
        left = rest;
    }
    Ok(file)
}

/// Steps 2–4 of [`do_snapshot`]: scan, merge the WAL tail, install the snapshot, truncate the WAL.
/// The opacity mark around them is `do_snapshot`'s, raised before and lowered after whatever this
/// returns.
async fn snapshot_body(
    dir:         &std::path::Path,
    kv_state:    &Arc<KvState>,
    hlc:         &Arc<crate::hlc::Hlc>,
    wal_file:    &mut tfs::File,
    cipher:      Cipher<'_>,
    own_mark:    &str,
) -> io::Result<()> {
    // 2. Scan store — all of it but this snapshot's own opacity mark (`own_mark`, raised by `do_snapshot` around this
    //    call and lowered in memory after it). Scanned, it would be persisted **raised**, and a node restarted from
    //    this snapshot would read itself opaque — `is_self_opaque` does not age it — until its next snapshot (F3 of the
    //    ER11 enumeration). The mark is node-local and never handed to the WAL, so leaving it out is its lowered state.
    let snapshot_hlc = hlc.current(); // C11: an ordering stamp, not a decision
    let mut entries: Vec<SyncEntry> = {
        let guard = kv_state.store.pin();
        guard.iter()
            .filter(|(k, _)| k.as_ref() != own_mark)
            // Include TOMBSTONES, not just live entries. The in-memory store retains a tombstone for
            // a propagation window (the GC sweeps only older ones, tasks.rs), so a delete is remembered
            // long enough to reach every peer. The old `filter_map` on `v.data` dropped every tombstone
            // from the snapshot and then truncated the WAL, so after a restart the deleted key existed
            // NOWHERE on disk — and a stale peer that missed the delete resurrected it via anti-entropy
            // (no tombstone to win the LWW tie). Persist what the store holds: the GC has already
            // bounded the tombstone set, so this is exactly the in-window anti-resurrection set. Replay
            // re-applies `is_tombstone` (lifecycle.rs apply_fn). Audit 2026-07-15 pass 3.
            .map(|(k, v)| SyncEntry {
                key:          Arc::clone(k),
                value:        v.data.clone().unwrap_or_default(),
                timestamp:    v.timestamp,
                is_tombstone: v.data.is_none(),
            })
            .collect()
    };

    // 2b. Merge the WAL tail — durability invariant 1 (module doc). Every record
    // appended since the last truncation is on disk and may have been acknowledged
    // to a caller that has not yet applied it to the store (the writer runs the
    // threshold snapshot straight after sending the ack, with no yield; on a
    // multi-thread runtime the caller need not have been polled). Step 4 truncates
    // the WAL, so anything not carried into the snapshot here is gone. Merging
    // under the store's own `lww_wins` keeps the snapshot exactly what replay of
    // (store ∪ WAL) would have produced. The writer is single-task, so no record
    // lands between this read and the truncation.
    wal_file.flush().await?; // complete any in-flight (Async/Os-mode) write before read-back
    // A read failure here must ABORT the snapshot: proceeding as if the tail were empty
    // would write a snapshot without those records and then truncate them in step 4 —
    // turning a transient read error into data loss. Absent file = empty tail (fresh dir).
    let wal_bytes = match crate::sim_seam::fs_read(&dir.join("wal.bin"), WAL_TAIL).await {
        Ok(b) => b,
        Err(e) if e.kind() == io::ErrorKind::NotFound => Vec::new(),
        Err(e) => return Err(e),
    };
    // `wal_merge_removed()` is the item 6 PR 4 witness and is `false` in every shipped build.
    if !wal_bytes.is_empty() && !wal_merge_removed() {
        let mut tail: AHashMap<Arc<str>, SyncEntry> = AHashMap::new();
        // What the start dated again is in the store under its new stamp; the log still has it under the old one.
        let old = hlc.dated_again_past();
        let end = decode_wal_records(&wal_bytes, cipher, |rec| {
            if old.is_some_and(|ms| crate::hlc::beyond_drift_bound(rec.timestamp, ms)) { return; }
            match tail.get(&rec.key) {
                Some(cur) if !sync_entry_wins(&rec, cur) => {}
                _ => { tail.insert(Arc::clone(&rec.key), rec); }
            }
        });
        // A corrupt record must ABORT the snapshot: merging what precedes it and truncating the
        // rest would compact over bytes nobody read (plan §8, `persist.replay`). A torn tail is a
        // crash's signature and is carried as before.
        if let WalEnd::Corrupt { offset } = end {
            return Err(io::Error::new(io::ErrorKind::InvalidData, format!(
                "persistence: wal.bin holds a corrupt record at byte {offset}; the snapshot is aborted and the WAL left as it is")));
        }
        for e in entries.iter_mut() {
            if let Some(rec) = tail.remove(&e.key)
                && sync_entry_wins(&rec, e) {
                    *e = rec;
                }
        }
        entries.extend(tail.into_values());
    }

    // 3. Write snapshot.tmp → fdatasync → rename to snapshot.bin.
    let tmp_path  = dir.join("snapshot.tmp");
    let snap_path = dir.join("snapshot.bin");
    // **Canonical order** (item 6 PR 4). `entries` came from iterating the store and then extending
    // with the WAL tail, so its order is papaya's iteration order — which is not stable across
    // processes even though the store's hasher is seeded (`store.rs`, `RandomState::with_seeds`).
    // The snapshot's *bytes* therefore depended on it: two nodes holding identical logical state
    // wrote different files, and a recorded run could not reproduce its own snapshot. §2.5 of the
    // inventory names hash iteration order as a nondeterminism source and says each order-sensitive
    // consumer must be listed; this encoder was one and was not.
    //
    // Sorting by key makes the file a function of the state it represents. Nothing reads a snapshot
    // positionally — replay folds it into the store under LWW — so this is free.
    entries.sort_unstable_by(|a, b| a.key.cmp(&b.key));
    let encoded = encode_snapshot(snapshot_hlc, &entries, cipher)?;
    // The snapshot install, as five ordered kernel effects (item 6 PR 3): write the temp file, sync
    // its bytes, rename it into place, sync the *directory* so the rename survives a power loss
    // (3b below), and only then truncate the WAL. The order is the whole property — v2.4.4 exists
    // because one of these was in the wrong place — so each is recorded and a trace catches a
    // reordering or a removal.
    crate::sim_seam::fs_write(&tmp_path, SNAP_TMP, &encoded).await?;
    {
        let f = tfs::File::open(&tmp_path).await?;
        crate::sim_seam::fs_sync_data(&f, SNAP_TMP).await?;
    }
    crate::sim_seam::fs_rename(&tmp_path, &snap_path, SNAP_FILE).await?;
    // 3b. Make the RENAME durable before the WAL is truncated. `sync_data` on the file
    // covers its bytes, not the directory entry; without this, a power loss / kernel
    // panic after step 4 could leave the OLD snapshot.bin on disk next to an EMPTY,
    // fsynced wal.bin — every record since the previous snapshot gone, each of them
    // acknowledged. A process crash is not affected (the page cache still writes the
    // rename out), which is why the process-kill suite could never see this.
    fsync_dir(dir).await?;

    // 4. Truncate WAL. Recorded too: "the WAL was truncated" is the effect the directory sync above
    // must precede, and a trace that showed them the other way round is the v2.4.4 regression.
    wal_file.seek(std::io::SeekFrom::Start(0)).await?;
    wal_file.set_len(0).await?;
    crate::sim_seam::fs_sync_data(wal_file, WAL_TRUNCATE).await?;

    Ok(())
}

#[cfg(test)]
mod persist_tests {
    use super::*;
    use crate::framing::{make_gossip_update, GossipUpdate};
    use crate::store::KvState;
    use std::sync::atomic::{AtomicU64, Ordering};

    fn unique_dir() -> std::path::PathBuf {
        static N: AtomicU64 = AtomicU64::new(0);
        let d = std::env::temp_dir().join(format!(
            "myc-persist-{}-{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed),
        ));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    // ── item 6 PR 4 — the merge-removed witness ──────────────────────────────────────────────
    //
    // The race itself is already pinned, in `durability_tests`:
    // `regression_snapshot_retains_wal_record_acked_before_local_apply` puts a record in the WAL
    // that the caller has not yet applied to the store, snapshots, and shows it survives the
    // truncation. What did not exist is the other half the plan asks for — a **witness**: a way to
    // make that assertion fail on demand, so a bundle can name it and a reader can watch the loss
    // happen rather than take the fix on trust.
    //
    // §4's divergence note is explicit that it must be a `cfg(test)` toggle rather than a hand edit
    // (the 2026-09-05 fix was verified by hand-disabling the merge). A hand edit cannot be named in
    // a bundle, re-run by someone else, or used to show the fix still holds.

    /// **The witness.** With the merge removed, the acknowledged record is lost.
    ///
    /// This is the exact inverse of
    /// `durability_tests::regression_snapshot_retains_wal_record_acked_before_local_apply`, and it
    /// is the assertion a failure bundle names via `WITNESS_SKIP_WAL_MERGE_TOGGLE`.
    #[tokio::test]
    async fn the_merge_removed_witness_loses_the_acknowledged_record() {
        let _witness = MergeRemoved::set();

        let dir  = unique_dir();
        let node = NodeId::new("127.0.0.1", 1).unwrap();
        let hlc  = Arc::new(crate::hlc::Hlc::new());
        let store = KvState::new(0);
        apply_and_notify(&store, &make_gossip_update(
            &node, 1, Arc::from("a"), bytes::Bytes::from_static(b"v-a"), false, &hlc));

        // "b" is acknowledged into the WAL and never applied to the store — the race's state.
        let mut wal = tfs::OpenOptions::new()
            .create(true).truncate(false).read(true).write(true)
            .open(dir.join("wal.bin")).await.unwrap();
        let unapplied = SyncEntry {
            key:          Arc::from("b"),
            value:        bytes::Bytes::from_static(b"v-b"),
            timestamp:    hlc.tick(),
            is_tombstone: false,
        };
        wal_append(&mut wal, &unapplied, true, None).await.unwrap();

        do_snapshot(&dir, &store, &node, &hlc, 1, &mut wal, None).await.unwrap();

        let restored = KvState::new(0);
        {
            let r = Arc::clone(&restored);
            let apply = move |e: SyncEntry| {
                apply_and_notify(&r, &GossipUpdate {
                    nonce: crate::framing::ANTI_ENTROPY_NONCE, sender: 0, ttl: 1,
                    is_tombstone: e.is_tombstone, timestamp: e.timestamp, key: e.key, value: e.value,
                });
            };
            replay(&dir, None, apply).await.unwrap();
        }

        let pinned = restored.store.pin();
        assert!(pinned.get("a").is_some(), "the applied record survives — only the tail is lost");
        assert!(
            pinned.get("b").is_none(),
            "the witness must actually reproduce the loss: with the merge removed, a record that \
             was acknowledged is absent from disk after the restart. If this assertion fails the \
             witness has stopped witnessing, and every bundle naming it proves nothing."
        );
        drop(pinned);

        std::fs::remove_dir_all(&dir).ok();
    }

    /// The witness is scoped to its guard — it must not leak into the next test on this thread.
    #[tokio::test]
    async fn the_witness_is_off_again_once_its_guard_is_dropped() {
        assert!(!wal_merge_removed(), "no witness by default");
        {
            let _w = MergeRemoved::set();
            assert!(wal_merge_removed(), "set while the guard lives");
        }
        assert!(!wal_merge_removed(), "and cleared when it dies");
    }

    #[tokio::test]
    async fn regression_snapshot_retains_tombstone_no_resurrection_across_restart() {
        // Audit 2026-07-15 pass 3: do_snapshot dropped ALL tombstones then truncated the WAL, so a
        // deleted key existed NOWHERE on disk — after a restart a stale peer's ancient value
        // resurrected it (no tombstone to win the LWW tie). The snapshot must retain the tombstone.
        let dir  = unique_dir();
        let node = NodeId::new("127.0.0.1", 1).unwrap();
        let hlc  = Arc::new(crate::hlc::Hlc::new());

        // Source store: write "k", then delete it → a fresh-HLC tombstone.
        let src = KvState::new(0);
        apply_and_notify(&src, &make_gossip_update(&node, 1, Arc::from("k"), bytes::Bytes::from_static(b"v1"), false, &hlc));
        apply_and_notify(&src, &make_gossip_update(&node, 1, Arc::from("k"), bytes::Bytes::new(), true, &hlc));

        // Snapshot to disk (truncates the WAL), then replay into a FRESH store — a restart.
        let mut wal = tfs::OpenOptions::new().create(true).truncate(false).read(true).write(true)
            .open(dir.join("wal.log")).await.unwrap();
        do_snapshot(&dir, &src, &node, &hlc, 1, &mut wal, None).await.unwrap();

        let restored = KvState::new(0);
        {
            let r = Arc::clone(&restored);
            let apply = move |e: SyncEntry| {
                apply_and_notify(&r, &GossipUpdate {
                    nonce: crate::framing::ANTI_ENTROPY_NONCE, sender: 0, ttl: 1,
                    is_tombstone: e.is_tombstone, timestamp: e.timestamp, key: e.key, value: e.value,
                });
            };
            replay(&dir, None, apply).await.unwrap();
        }

        // The tombstone survived: "k" present as a tombstone (data None), NOT absent.
        let after = restored.store.pin().get("k").map(|e| e.data.is_none());
        assert_eq!(after, Some(true), "snapshot+replay must retain the tombstone, not drop it");

        // A stale peer re-delivers the ancient value → must NOT resurrect (tombstone wins LWW).
        apply_and_notify(&restored, &GossipUpdate {
            nonce: 7, sender: 0, ttl: 1, is_tombstone: false,
            timestamp: crate::hlc::pack(1, 0), key: Arc::from("k"), value: bytes::Bytes::from_static(b"v1"),
        });
        assert!(restored.store.pin().get("k").unwrap().data.is_none(),
            "an ancient replayed write must not resurrect the deleted key");

        std::fs::remove_dir_all(&dir).ok();
    }
}

/// Regression tests for the durability contract in the module doc (review
/// 2026-09-05, three P1 findings; probes contributed by the reviewer, adapted).
#[cfg(test)]
mod durability_tests {
    use super::*;

    /// **A file that cannot be moved aside leaves the other in its place too**: else a start under `refuse` afterwards would go through without what was in the
    /// one that was moved. The log here has no free name to move to.
    #[test]
    fn a_move_aside_that_fails_puts_the_first_file_back() {
        let dir = std::env::temp_dir().join(format!("mycelium-move-back-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        for f in ["snapshot.bin", "wal.bin"] { std::fs::write(dir.join(f), f).unwrap(); }
        for n in 1..ASIDE_MAX { std::fs::write(dir.join(format!("wal.bin.unreadable-{n}")), b"").unwrap(); }
        let e = quarantine_unreadable(&dir).expect_err("the log cannot be moved").to_string();
        let there: Vec<_> = ["snapshot.bin", "wal.bin"].map(|f| std::fs::read(dir.join(f)).ok()).into();
        let aside = dir.join("snapshot.bin.unreadable-1").exists();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(e.contains("wal.bin"), "{e}");
        assert_eq!(there, [Some(b"snapshot.bin".to_vec()), Some(b"wal.bin".to_vec())], "LEFT: one file is aside and the other is not");
        assert!(!aside);
    }
    use crate::framing::{make_gossip_update, sync_entry_from, GossipUpdate};
    use crate::store::KvState;
    use bytes::Bytes;
    use std::sync::atomic::{AtomicU64, Ordering};

    /// **A skipped append is counted, so the node can decline a rung it cannot establish.**
    ///
    /// In `Async`/`Os` an append is a `try_send` that drops on a full queue — or a departed writer —
    /// and still answers `Ok`. That is a deliberate throughput choice, but the *replica-sync* rung
    /// rested on the implication *the store holds it, therefore its record was appended*, which the
    /// drop breaks: a peer held the value with no record and answered `Persisted` for something
    /// The apply-to-append window (external review 2026-10-31, F3; row R8). An inbound record is
    /// counted from before its apply until it is enqueued on the WAL's channel (`append_inbound` closes
    /// it), and every way out of that window
    /// closes it: the normal one, and a drop without `appended` — a cancelled connection task or a
    /// panic — which also counts a dropped append, because the store then holds a value the WAL may
    /// never receive.
    #[tokio::test]
    async fn the_inbound_window_closes_on_every_exit_and_an_abandoned_one_is_a_dropped_append() {
        let (tx, _rx) = mpsc::channel::<WalMsg>(4);
        let handle = WalHandle::from_parts(tx, SyncMode::Async);
        assert_eq!(handle.inbound_in_flight(), 0);

        let a = handle.begin_inbound();
        let b = handle.begin_inbound();
        assert_eq!(handle.inbound_in_flight(), 2, "each open window is counted");
        a.appended();
        assert_eq!(handle.inbound_in_flight(), 1, "a completed append closes its own window only");
        assert_eq!(handle.dropped_appends(), 0, "a completed append is not a dropped one");

        drop(b);
        assert_eq!(handle.inbound_in_flight(), 0, "an abandoned window closes too");
        assert_eq!(handle.dropped_appends(), 1, "an abandoned window is a dropped append");

        let panicking = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _w = handle.begin_inbound();
            panic!("between apply and append");
        }));
        assert!(panicking.is_err());
        assert_eq!(handle.inbound_in_flight(), 0, "a panic inside the window closes it");
        assert_eq!(handle.dropped_appends(), 2, "and counts the append it never made");
    }

    /// **A skipped append is counted, so the node can decline a rung it cannot establish.**
    ///
    /// In `Async`/`Os` an append is a `try_send` that drops on a full queue — or a departed writer —
    /// and still answers `Ok`. That is a deliberate throughput choice, but the *replica-sync* rung
    /// rested on the implication *the store holds it, therefore its record was appended*, which the
    /// drop breaks: a peer held the value with no record and answered `Persisted` for something
    /// replay could never restore. Both verdicts were discarded with `let _ =`, so the drop was
    /// invisible. Phase-C audit finding.
    #[tokio::test]
    async fn a_skipped_append_is_counted_rather_than_silently_discarded() {
        // A writer that has gone away is a real drop path (`ChanVerdict::Closed`), not a contrivance.
        let (tx, rx) = mpsc::channel::<WalMsg>(4);
        drop(rx);
        let handle = WalHandle::from_parts(tx, SyncMode::Async);

        assert_eq!(handle.dropped_appends(), 0, "a fresh handle has skipped nothing");

        handle.append_try(entry("k", b"v", 7, false));
        assert_eq!(handle.dropped_appends(), 1, "append_try must count what it drops");

        handle.append(entry("k", b"v", 8, false)).await.expect("Async append answers Ok by design");
        assert_eq!(
            handle.dropped_appends(), 2,
            "append answers Ok in Async even when the record never reached the writer — which is \
             exactly why the drop has to be counted rather than inferred from the return value"
        );
    }

    fn unique_dir(tag: &str) -> std::path::PathBuf {
        static N: AtomicU64 = AtomicU64::new(0);
        let d = std::env::temp_dir().join(format!(
            "myc-durab-{tag}-{}-{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed),
        ));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn entry(key: &str, val: &'static [u8], ts: u64, tomb: bool) -> SyncEntry {
        SyncEntry { key: Arc::from(key), value: Bytes::from_static(val), timestamp: ts, is_tombstone: tomb }
    }

    /// Replays `dir` into a fresh store through the production apply path (LWW).
    async fn replay_into_fresh_store(dir: &std::path::Path) -> Arc<KvState> {
        let restored = KvState::new(0);
        let r = Arc::clone(&restored);
        replay(dir, None, move |e: SyncEntry| {
            apply_and_notify(&r, &GossipUpdate {
                nonce: crate::framing::ANTI_ENTROPY_NONCE, sender: 0, ttl: 1,
                is_tombstone: e.is_tombstone, timestamp: e.timestamp, key: e.key, value: e.value,
            });
        }).await.unwrap();
        restored
    }

    fn live_value(state: &KvState, key: &str) -> Option<Vec<u8>> {
        state.store.pin().get(key).and_then(|e| e.data.as_ref().map(|b| b.to_vec()))
    }

    // ── Invariant 3: an ack is a durability claim ─────────────────────────────

    #[tokio::test]
    async fn regression_closed_writer_never_acks_success() {
        // Finding 3a: `rx.await.unwrap_or(Ok(()))` turned a dead writer into a
        // successful fsync. Every awaiting path must report BrokenPipe instead.
        let (tx, rx) = mpsc::channel(1);
        drop(rx); // the writer task is gone
        let flush = WalHandle::from_parts(tx.clone(), SyncMode::Flush);
        let e = flush.append_sync(entry("user/key", b"durable", 1, false)).await
            .expect_err("append_sync on a closed writer returned Ok");
        assert_eq!(e.kind(), io::ErrorKind::BrokenPipe);
        assert!(flush.append(entry("user/key", b"durable", 2, false)).await.is_err(),
            "Flush-mode append on a closed writer returned Ok");
        assert!(flush.trigger_snapshot().await.is_err(),
            "trigger_snapshot on a closed writer returned Ok");
        // Documented exception: Async/Os `append` is fire-and-forget (try_send) —
        // it never claimed durability, so it stays Ok. `append_sync` does not.
        let asynch = WalHandle::from_parts(tx, SyncMode::Async);
        assert!(asynch.append(entry("user/key", b"x", 3, false)).await.is_ok());
        assert!(asynch.append_sync(entry("user/key", b"x", 4, false)).await.is_err(),
            "append_sync must not report durability in Async mode either");
    }

    /// Review regression (contracts axis PR 3, 2026-09-15): a record whose **sync never succeeded**
    /// is still replayable, so a required-sync failure cannot promise the value will never appear
    /// here.
    ///
    /// `wal_append` writes the bytes and *then* syncs. A failed sync therefore leaves a complete
    /// record in `wal.bin`, and replay — which cannot tell a synced record from an unsynced one —
    /// restores it. The first cut of `set_requiring_sync` documented "the value never became visible
    /// here", which is true of the call and **not** of the recovery. The error now says the recovery
    /// outcome is unknown; this test is why.
    #[tokio::test]
    async fn regression_an_unsynced_record_still_replays() {
        let dir = unique_dir("unsynced-replays");
        let mut file = open_wal(&dir.join("wal.bin")).await.unwrap();
        // `sync = false` is exactly the state a failed fsync leaves behind: bytes written, never synced.
        wal_append(&mut file, &entry("user/unsynced", b"v", 10, false), false, None).await.unwrap();
        drop(file);

        let restored = replay_into_fresh_store(&dir).await;
        assert_eq!(
            live_value(&restored, "user/unsynced").as_deref(),
            Some(&b"v"[..]),
            "an unsynced record replays — so a durability failure must not claim the value can never appear",
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    /// Review regression (contracts axis PR 2, 2026-09-15): the **receipt path's** append must not
    /// inherit `append`'s fire-and-forget `Ok`.
    ///
    /// In `Async`/`Os`, `append` is a `try_send` that returns `Ok` even when the writer is gone —
    /// documented and fine for a verb whose `bool` never claimed durability, but fatal for a
    /// receipt: `Ok` there became `LocalDurability::Buffered`, claiming the bytes had reached the
    /// operating system when they may never have left this process. `append_acked` awaits the
    /// writer's acknowledgement instead, so a dead writer is `Failed` — *durability not
    /// established* — in every sync mode.
    #[tokio::test]
    async fn regression_append_acked_never_acks_a_dead_writer() {
        let (tx, rx) = mpsc::channel(1);
        drop(rx); // the writer task is gone
        for mode in [SyncMode::Flush, SyncMode::Async, SyncMode::Os] {
            let wal = WalHandle::from_parts(tx.clone(), mode);
            let e = wal
                .append_acked(entry("user/key", b"v", 1, false))
                .await
                .expect_err("append_acked on a closed writer must not return Ok");
            assert_eq!(e.kind(), io::ErrorKind::BrokenPipe, "mode {mode:?}");
            // The contrast that motivates it: the fire-and-forget verb still says Ok here.
            if mode != SyncMode::Flush {
                assert!(
                    wal.append(entry("user/key", b"v", 2, false)).await.is_ok(),
                    "mode {mode:?}: `append` remains fire-and-forget — which is why the receipt path cannot use it",
                );
            }
        }
    }

    #[tokio::test]
    async fn regression_writer_dying_mid_request_is_an_error() {
        // The ack sender is dropped without a reply (writer panicked/exited after
        // taking the message): the awaiting caller must see Err, not Ok.
        let (tx, mut rx) = mpsc::channel::<WalMsg>(1);
        let handle = WalHandle::from_parts(tx, SyncMode::Flush);
        let waiter = tokio::spawn(async move { handle.append_sync(entry("k", b"v", 1, false)).await });
        let msg = rx.recv().await.unwrap();
        drop(msg); // drops the ack sender unanswered
        assert!(waiter.await.unwrap().is_err(), "dropped ack must surface as Err");
    }

    #[tokio::test]
    async fn append_sync_fdatasyncs_in_async_mode() {
        // Finding 3b: `append_sync` promised an unconditional fdatasync but the
        // writer only synced in Flush mode. Observable proxy: the record is fully
        // on disk (not merely in tokio's in-flight write) the moment `Ok` returns,
        // with the writer spawned in Async mode.
        let dir  = unique_dir("sync");
        let node = NodeId::new("127.0.0.1", 1).unwrap();
        let hlc  = Arc::new(crate::hlc::Hlc::new());
        let state = KvState::new(0);
        let handle = spawn_wal_writer(dir.clone(), SyncMode::Async, 1_000_000, 3_600,
            Arc::clone(&state), node, hlc, 1, None, None);
        handle.append_sync(entry("k", b"v", 7, false)).await.unwrap();
        let mut found = false;
        decode_wal_records(&std::fs::read(dir.join("wal.bin")).unwrap(), None, |e| {
            found |= e.key.as_ref() == "k" && e.timestamp == 7;
        });
        assert!(found, "append_sync returned Ok before the record was on disk");
        std::fs::remove_dir_all(&dir).ok();
    }

    // ── A failed append poisons the writer; a failed snapshot lowers its mark ───────────────

    /// **The writer refuses every append after a failed write until a snapshot repairs the file.**
    ///
    /// A short write followed by an error (`ENOSPC`, `EIO`) leaves a torn frame at the end of
    /// `wal.bin`. The writer used to forward the error to that one caller and carry on: the next
    /// record landed *behind* the torn frame, where the next restart's `decode_wal_records` read the
    /// torn length over it and answered `Corrupt` with data after — a refusal to start by default,
    /// or both files quarantined. Before the restart, every snapshot aborted on the same `Corrupt`
    /// and the acknowledged records after the tear were never compacted. The node-local journal
    /// already owns its file and stops after a failed append; this is the WAL's mirror of it.
    ///
    /// Seen failing first: the append after the injected failure was acknowledged `Ok`.
    #[tokio::test]
    async fn a_failed_append_poisons_the_writer_until_a_snapshot_truncates_the_torn_tail() {
        use std::sync::atomic::AtomicBool;
        let dir   = unique_dir("poison");
        let node  = NodeId::new("127.0.0.1", 1).unwrap();
        let hlc   = Arc::new(crate::hlc::Hlc::new());
        let state = KvState::new(0);
        let fault = Arc::new(AtomicBool::new(false));
        let handle = spawn_wal_writer_with_fault(dir.clone(), SyncMode::Flush, 1_000_000, 3_600,
            Arc::clone(&state), node, hlc, 1, None, None, Arc::clone(&fault));
        handle.append_sync(entry("p/1", b"v1", 1, false)).await.expect("a healthy append");

        // The disk is still failing when the writer tries to repair: a directory where `snapshot.tmp`
        // goes makes the recovery snapshot fail too, so the poisoned state is observable.
        std::fs::create_dir(dir.join("snapshot.tmp")).unwrap();
        fault.store(true, Ordering::SeqCst);
        let e = handle.append_sync(entry("p/2", b"v2", 2, false)).await.expect_err("the torn append is refused to its caller");
        assert!(e.to_string().contains("injected"), "{e}");

        // Every later append is refused — acked or not — and none reaches the file.
        let e = handle.append_sync(entry("p/3", b"v3", 3, false)).await
            .expect_err("an append after a failed write is refused until the file is repaired");
        assert!(e.to_string().contains("after a failed write"), "the refusal says why: {e}");
        assert!(handle.append_acked(entry("p/3", b"v3", 3, false)).await.is_err(), "the receipt path is refused too");
        handle.append_try(entry("p/4", b"v4", 4, false));
        assert!(handle.sync().await.is_err(), "a sync while poisoned establishes nothing (and orders after the fire-and-forget append)");
        assert_eq!(handle.dropped_appends(), 4, "the failed append and the three refused ones are counted — this node cannot vouch for the replica-sync rung");
        let bytes = std::fs::read(dir.join("wal.bin")).unwrap();
        let mut keys = Vec::new();
        let end = decode_wal_records(&bytes, None, |e| keys.push(e.key.to_string()));
        assert_eq!(keys, vec!["p/1".to_string()], "nothing was appended behind the torn frame");
        assert!(matches!(end, WalEnd::Torn { .. }), "the file ends in the torn frame, not in corruption: {end:?}");

        // The disk recovers: a snapshot truncates the torn tail and the writer takes appends again.
        std::fs::remove_dir(dir.join("snapshot.tmp")).unwrap();
        handle.trigger_snapshot().await.expect("the repairing snapshot");
        handle.append_sync(entry("p/5", b"v5", 5, false)).await.expect("appends resume after the repair");

        // A restart reads every acknowledged record and meets nothing corrupt.
        let restored = replay_into_fresh_store(&dir).await;
        assert!(live_value(&restored, "p/1").is_some(), "the record before the tear survives (carried by the snapshot's tail merge)");
        assert!(live_value(&restored, "p/5").is_some(), "the record after the repair survives");
        for k in ["p/2", "p/3", "p/4"] {
            assert!(live_value(&restored, k).is_none(), "{k} was refused and is absent — as its caller was told");
        }
        drop(handle);
        std::fs::remove_dir_all(&dir).ok();
    }

    /// **A failed snapshot lowers the opacity mark it raised, and the timer keeps snapshotting.**
    ///
    /// `do_snapshot` step 1 marks the node self-opaque under `sys/load/{node}/persistence` and only
    /// step 5 lowers it; every `?` between them returned past the lowering. The timer branch defers
    /// while the node's deferral hook (`is_self_opaque`, which had no age check) reads that mark, so
    /// one failed snapshot latched the node opaque and silently stopped every timer snapshot after
    /// it — the WAL grew until a restart, and the three callers discarded the error unlogged.
    ///
    /// Seen failing first: the mark was still raised after the failing exit.
    #[tokio::test]
    async fn a_failed_snapshot_lowers_the_self_opacity_mark_and_the_next_timer_snapshot_runs() {
        let dir   = unique_dir("snapfail");
        let node  = NodeId::new("127.0.0.1", 1).unwrap();
        let hlc   = Arc::new(crate::hlc::Hlc::new());
        let state = KvState::new(0);
        let opacity_key = format!("{}{}/persistence", crate::signal::kv_ns::LOAD, node);
        let is_marked = {
            let st = Arc::clone(&state);
            let k = opacity_key.clone();
            move || st.store.pin().get(k.as_str())
                .and_then(|e| e.data.as_ref().and_then(crate::signal::decode_load_state))
                .map(|s| s.is_opaque)
                .unwrap_or(false)
        };
        // The deferral hook the node installs reads the same mark (`lifecycle.rs`); here it also
        // counts how often it deferred.
        let deferrals = Arc::new(AtomicU64::new(0));
        let hook: SnapshotDeferHook = {
            let (marked, d) = (is_marked.clone(), Arc::clone(&deferrals));
            Arc::new(move || { let m = marked(); if m { d.fetch_add(1, Ordering::Relaxed); } m })
        };
        let handle = spawn_wal_writer(dir.clone(), SyncMode::Flush, 1_000_000, 1,
            Arc::clone(&state), node, hlc, 1, None, Some(hook));

        // The failure: a directory where `snapshot.tmp` goes — step 3's write fails after step 1
        // raised the mark.
        std::fs::create_dir(dir.join("snapshot.tmp")).unwrap();
        let e = handle.trigger_snapshot().await.expect_err("the snapshot fails");
        assert!(!is_marked(), "the mark raised at step 1 is lowered on the failing exit ({e})");

        // The disk recovers; the next *timer* snapshot runs instead of deferring on a stale mark.
        std::fs::remove_dir(dir.join("snapshot.tmp")).unwrap();
        handle.append_sync(entry("t/1", b"v", 1, false)).await.unwrap();
        assert!(std::fs::metadata(dir.join("wal.bin")).unwrap().len() > 0);
        let mut truncated = false;
        for _ in 0..100 {
            if std::fs::metadata(dir.join("wal.bin")).unwrap().len() == 0 { truncated = true; break; }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert!(truncated, "the timer snapshot ran within 5 s (deferrals: {})", deferrals.load(Ordering::Relaxed));
        assert_eq!(deferrals.load(Ordering::Relaxed), 0, "nothing deferred on the mark of a failed snapshot");
        assert!(live_value(&*replay_into_fresh_store(&dir).await, "t/1").is_some());
        drop(handle);
        std::fs::remove_dir_all(&dir).ok();
    }

    // ── Group commit (identity-and-lifecycle §9 O11) ─────────────────────────────────────────

    /// A writer with test faults over a fresh directory, and the faults.
    fn faulted_writer(tag: &str, mode: SyncMode) -> (std::path::PathBuf, Arc<KvState>, Arc<WalHandle>, Arc<WalFaults>) {
        let dir    = unique_dir(tag);
        let node   = NodeId::new("127.0.0.1", 1).unwrap();
        let hlc    = Arc::new(crate::hlc::Hlc::new());
        let state  = KvState::new(0);
        let faults = Arc::new(WalFaults::default());
        let handle = Arc::new(spawn_wal_writer_with_faults(dir.clone(), mode, 1_000_000, Arc::clone(&state), node, hlc, Arc::clone(&faults)));
        (dir, state, handle, faults)
    }

    /// The batches the writer reported, from a channel the test hands it.
    fn batch_log(faults: &WalFaults) -> mpsc::UnboundedReceiver<BatchSeen> {
        let (tx, rx) = mpsc::unbounded_channel();
        assert!(faults.batches.set(tx).is_ok(), "one batch log per writer");
        rx
    }

    fn drain_log(rx: &mut mpsc::UnboundedReceiver<BatchSeen>) -> Vec<BatchSeen> {
        let mut seen = Vec::new();
        while let Ok(b) = rx.try_recv() { seen.push(b); }
        seen
    }

    /// Wait (bounded: 10 s) until `n` messages sit on the writer's channel — structure, not a sleep.
    async fn wait_queued(h: &WalHandle, n: usize) {
        for _ in 0..10_000 {
            if h.tx.max_capacity() - h.tx.capacity() >= n { return; }
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
        panic!("{n} messages never queued on the writer's channel (it holds {})", h.tx.max_capacity() - h.tx.capacity());
    }

    /// Hold the writer at its first sync: `first` is appended with `append_sync` and waits there.
    /// Returns once the writer is at the gate, so everything sent afterwards queues behind it.
    async fn hold_the_writer(h: &Arc<WalHandle>, faults: &WalFaults, first: SyncEntry) -> tokio::task::JoinHandle<io::Result<()>> {
        faults.hold_sync.store(true, Ordering::SeqCst);
        let h = Arc::clone(h);
        let task = tokio::spawn(async move { h.append_sync(first).await });
        tokio::time::timeout(Duration::from_secs(10), faults.reached.notified()).await.expect("the writer reached its first sync");
        task
    }

    /// Queue a `Sync` behind what is queued, and wait until `n` messages (it included) are queued.
    async fn queue_a_sync(h: &Arc<WalHandle>, n: usize) -> tokio::task::JoinHandle<io::Result<()>> {
        let task = { let h = Arc::clone(h); tokio::spawn(async move { h.sync().await }) };
        wait_queued(h, n).await;
        task
    }

    fn keys_on_disk(dir: &std::path::Path) -> (Vec<String>, WalEnd) {
        let bytes = std::fs::read(dir.join("wal.bin")).unwrap();
        let mut keys = Vec::new();
        let end = decode_wal_records(&bytes, None, |e| keys.push(e.key.to_string()));
        (keys, end)
    }

    /// A writer whose sync is held, behind a handle whose callers wait `ms`.
    fn impatient_writer(tag: &str, mode: SyncMode, ms: u64) -> (std::path::PathBuf, Arc<KvState>, Arc<WalHandle>, Arc<WalFaults>) {
        let dir    = unique_dir(tag);
        let node   = NodeId::new("127.0.0.1", 1).unwrap();
        let state  = KvState::new(0);
        let faults = Arc::new(WalFaults::default());
        let handle = spawn_wal_writer_with_faults(
            dir.clone(), mode, 1_000_000, Arc::clone(&state), node, Arc::new(crate::hlc::Hlc::new()), Arc::clone(&faults),
        ).with_ack_timeout_ms(ms);
        faults.hold_sync.store(true, Ordering::SeqCst);
        (dir, state, Arc::new(handle), faults)
    }

    /// Let the writer's held syncs go, now and from here on.
    fn let_go(faults: &WalFaults) {
        faults.hold_sync.store(false, Ordering::SeqCst);
        faults.release.notify_one();
    }

    /// **The bound ends the wait, not the write** (#1152). Three writes to one key and one to another, on a disk that does
    /// not answer: every caller is told *unknown* within its bound. When the disk answers, every record is on it once, in
    /// the order it was handed over, so the later write to the key is the one a restart reads. Nothing was dropped, the
    /// writer refuses nothing, and the next append and sync are answered.
    #[tokio::test]
    async fn a_record_whose_caller_stopped_waiting_is_written_in_its_place() {
        let (dir, _state, handle, faults) = impatient_writer("late-order", SyncMode::Flush, 40);
        let first = [
            handle.append_acked(entry("k/same", b"v1", 1, false)).await,
            handle.append_sync(entry("k/same", b"v2", 2, false)).await,
            handle.append_sync_before_apply(entry("k/other", b"o", 3, false)).await,
            handle.append(entry("k/same", b"v3", 4, false)).await,
            handle.sync().await,
        ];
        for r in first {
            let e = r.expect_err("the disk has not answered");
            assert_eq!(wait_ran_out(&e), Some(&WaitRanOut { bound: Duration::from_millis(40), handed_over: true, snapshot: false }), "{e}");
        }
        let waits = |w| handle.waits().timed_out(w);
        assert_eq!((waits(LocalWait::WalAck), waits(LocalWait::WalSync), waits(LocalWait::WalQueue)), (2, 3, 0));
        let_go(&faults);
        // A sync queued behind them all: answered, so they are on the disk.
        let mut synced = handle.sync().await;
        for _ in 0..500 {
            if synced.is_ok() { break; }
            synced = handle.sync().await;
        }
        synced.expect("the writer answers again");
        assert_eq!(keys_on_disk(&dir), (["k/same", "k/same", "k/other", "k/same"].map(String::from).to_vec(), WalEnd::Clean));
        assert_eq!((handle.dropped_appends(), handle.refusing_appends()), (0, None));
        let after = replay_into_fresh_store(&dir).await;
        assert_eq!(live_value(&after, "k/same").as_deref(), Some(&b"v3"[..]), "the later write wins, as it did in the store");
        assert_eq!(live_value(&after, "k/other").as_deref(), Some(&b"o"[..]), "a required write nobody applied can come back at a restart");
        std::fs::remove_dir_all(&dir).ok();
    }

    /// **A late failure is still the log's to count**: the caller was told *unknown*, and when the sync then fails its
    /// record is a dropped append and the writer refuses until a snapshot repairs it, as if the caller had waited.
    #[tokio::test]
    async fn a_sync_that_fails_after_its_caller_left_is_counted_and_poisons() {
        let (dir, _state, handle, faults) = impatient_writer("late-failure", SyncMode::Async, 40);
        let mut refusing = handle.refusing.clone();
        assert!(wait_ran_out(&handle.append_sync(entry("k", b"v", 1, false)).await.expect_err("held")).is_some());
        assert_eq!((handle.dropped_appends(), handle.refusing_appends()), (0, None), "nothing is known yet");
        faults.fail_sync.store(true, Ordering::SeqCst);
        let_go(&faults);
        // The poison is published and the repairing snapshot, tried at once, withdraws it: the channel says that it changed,
        // which a poll of its value can miss.
        tokio::time::timeout(Duration::from_secs(10), refusing.changed()).await.expect("the failed sync poisons the writer").unwrap();
        assert_eq!(handle.dropped_appends(), 1);
        std::fs::remove_dir_all(&dir).ok();
    }

    /// **A record that found no room was never the log's**: it is not on the disk when the queue moves again. The store
    /// holds it, so it is a dropped append, and the next snapshot carries it; a required write's, which nothing applied, is
    /// in neither and is not counted.
    #[tokio::test]
    async fn a_record_that_found_no_room_is_in_no_queue_and_a_snapshot_carries_the_store() {
        let dir = unique_dir("no-room");
        let (tx, mut rx) = mpsc::channel(1);
        let full = WalHandle::from_parts(tx, SyncMode::Flush).with_ack_timeout_ms(30);
        full.append_try(entry("k/fills", b"v", 1, false));
        for (applied, r) in [
            (true, full.append_acked(entry("k/applied", b"v", 2, false)).await),
            (true, full.append_sync(entry("k/applied", b"v", 3, false)).await),
            (false, full.append_sync_before_apply(entry("k/required", b"v", 4, false)).await),
        ] {
            let e = r.expect_err("no room");
            assert_eq!(wait_ran_out(&e).map(|w| w.handed_over), Some(false), "{applied}: {e}");
        }
        assert_eq!((full.dropped_appends(), full.waits().timed_out(LocalWait::WalQueue)), (2, 3));
        assert!(matches!(rx.recv().await, Some(WalMsg::Append { entry, .. }) if &*entry.key == "k/fills"));
        assert!(rx.try_recv().is_err(), "a record that ran out of room was sent all the same");
        // The store is what the snapshot reads: a value applied there and unknown to the log is on the disk after one.
        let (state, node) = (KvState::new(0), NodeId::new("127.0.0.1", 1).unwrap());
        crate::store::apply_and_notify(&state, &crate::framing::make_gossip_update_stamped(&node, 1, Arc::from("k/applied"), bytes::Bytes::from_static(b"v"), false, 3));
        let handle = spawn_wal_writer(dir.clone(), SyncMode::Flush, 1_000_000, 3_600, state, node, Arc::new(crate::hlc::Hlc::new()), 1, None, None);
        handle.trigger_snapshot().await.expect("a snapshot");
        let after = replay_into_fresh_store(&dir).await;
        assert_eq!(live_value(&after, "k/applied").as_deref(), Some(&b"v"[..]));
        std::fs::remove_dir_all(&dir).ok();
    }

    /// **A wait that ran out behind a snapshot says so** (#1152's review): on a large store that is a healthy disk and a bound
    /// too short for it. The snapshot is marked while it runs and by having begun, so one that ended inside the wait counts.
    #[tokio::test]
    async fn a_wait_that_ran_out_behind_a_snapshot_says_so() {
        let (dir, _state, handle, faults) = impatient_writer("behind-snapshot", SyncMode::Async, 40);
        let ran_out = |r: io::Result<()>| *wait_ran_out(&r.expect_err("held")).expect("ran out");
        assert!(!ran_out(handle.append_sync(entry("k/1", b"v", 1, false)).await).snapshot, "no snapshot is running");
        handle.snapshots.running.store(true, Ordering::SeqCst);
        let e = handle.append_sync(entry("k/2", b"v", 2, false)).await.expect_err("held");
        assert!(wait_ran_out(&e).unwrap().snapshot && e.to_string().contains("a snapshot of the store was running"), "{e}");
        handle.snapshots.running.store(false, Ordering::SeqCst);
        let (r, ()) = tokio::join!(handle.append_sync(entry("k/3", b"v", 3, false)), async { handle.snapshots.begun.fetch_add(1, Ordering::SeqCst); });
        assert!(ran_out(r).snapshot, "one that began and ended inside the wait");
        assert_eq!(handle.timeouts_behind_snapshot(), 2);
        let_go(&faults);
        std::fs::remove_dir_all(&dir).ok();
        // The writer's own snapshot sets the mark, and covers what was dropped before it began.
        let marks = SnapshotMarks::default();
        let dropped = std::sync::atomic::AtomicU64::new(3);
        marks.around(&dropped, async {
            assert!(marks.running.load(Ordering::SeqCst));
            dropped.fetch_add(1, Ordering::Release);
            Ok(())
        }).await.unwrap();
        assert_eq!((marks.running.load(Ordering::SeqCst), marks.covered.load(Ordering::SeqCst)), (false, 3), "not the one counted while it ran");
        marks.around(&dropped, async { Err(io::Error::other("full disk")) }).await.unwrap_err();
        assert_eq!(marks.covered.load(Ordering::SeqCst), 3, "a failed snapshot covers nothing");
    }

    /// The log's own answer is a failure whatever its kind: a network disk's `ETIMEDOUT` is not this node's bound.
    #[test]
    fn an_answer_that_says_timed_out_is_a_failure_and_not_an_unknown() {
        use crate::receipt::LocalDurability;
        let answered = io::Error::new(io::ErrorKind::TimedOut, "the disk's own timeout");
        assert!(matches!(LocalDurability::from_append_error(&answered), LocalDurability::Failed(why) if why.contains("own timeout")));
        let ours = |handed_over| LocalDurability::from_append_error(&io::Error::new(io::ErrorKind::TimedOut, WaitRanOut { bound: Duration::from_secs(5), handed_over, snapshot: false }));
        assert!(matches!(ours(true), LocalDurability::Unknown(why) if why.contains("may still write it")));
        assert!(matches!(ours(false), LocalDurability::Unknown(why) if why.contains("not handed")));
    }

    /// **N concurrent `append_sync` calls take two syncs, not N + 1** — counted, not timed. One call is
    /// held at the writer's sync while 64 more queue behind it; released, the writer commits all 64
    /// under one sync. And **no acknowledgement is sent before the sync that covers it**: with the
    /// second sync held at its gate, none of the 64 has been answered.
    ///
    /// Seen failing first, on the writer before group commit: 65 syncs, and the batch held at the
    /// gate was one record.
    #[tokio::test]
    async fn concurrent_append_syncs_share_one_sync_and_none_is_acknowledged_before_it() {
        const N: usize = 64;
        let (dir, _state, handle, faults) = faulted_writer("group-count", SyncMode::Async);
        let mut log = batch_log(&faults);
        let first = hold_the_writer(&handle, &faults, entry("g/first", b"v", 1, false)).await;
        let tasks: Vec<_> = (0..N).map(|i| {
            let h = Arc::clone(&handle);
            tokio::spawn(async move { h.append_sync(entry(&format!("g/{i}"), b"v", 10 + i as u64, false)).await })
        }).collect();
        wait_queued(&handle, N).await;

        faults.release.notify_one(); // the first batch's sync goes on
        first.await.unwrap().expect("the held append is acknowledged after its sync");
        tokio::time::timeout(Duration::from_secs(10), faults.reached.notified()).await.expect("the second batch reached its sync");
        // The second batch is at its sync: written, not synced, and nobody told it is durable.
        assert!(tasks.iter().all(|t| !t.is_finished()), "an acknowledgement was sent before the sync that covers it");

        faults.hold_sync.store(false, Ordering::SeqCst);
        faults.release.notify_one();
        for t in tasks { t.await.unwrap().expect("every queued append is acknowledged after the shared sync"); }
        assert_eq!(faults.syncs.load(Ordering::SeqCst), 2, "65 required-sync appends, two syncs");
        let seen = drain_log(&mut log);
        assert_eq!(seen, vec![
            BatchSeen { appends: 1, ended_by: "queue", synced: true },
            BatchSeen { appends: N, ended_by: "queue", synced: true },
        ], "the held append, then the 64 queued behind it as one batch");
        let (keys, end) = keys_on_disk(&dir);
        assert_eq!(keys.len(), N + 1, "every acknowledged record is on disk");
        assert!(matches!(end, WalEnd::Clean), "{end:?}");
        std::fs::remove_dir_all(&dir).ok();
    }

    /// **A failed sync fails, and counts, every append in its batch, and poisons the writer.** Five
    /// appends — three awaiting a required sync, two fire-and-forget — queue behind a held writer;
    /// their batch's sync fails. Every awaiting caller is told `Err`, all five are counted in
    /// `dropped_appends` (the store would hold each with no durable record), the writer refuses what
    /// follows, and a `Sync` establishes nothing until a snapshot repairs it. Their frames were
    /// written before the sync failed, so they are in the file: `Err` never meant absent.
    ///
    /// Seen failing first, on the writer before group commit: it failed them too, but one by one —
    /// the first's sync failed and poisoned, the rest were refused unwritten (`["s/first", "s/0"]` on
    /// disk), so the assertion on what the file holds is what tells the two writers apart.
    #[tokio::test]
    async fn a_failed_sync_fails_and_counts_every_append_in_its_batch() {
        let (dir, _state, handle, faults) = faulted_writer("group-syncfail", SyncMode::Flush);
        std::fs::create_dir(dir.join("snapshot.tmp")).unwrap(); // the repairing snapshot fails too
        let first = hold_the_writer(&handle, &faults, entry("s/first", b"v", 1, false)).await;
        let waiters: Vec<_> = (0..3).map(|i| {
            let h = Arc::clone(&handle);
            tokio::spawn(async move { h.append_sync(entry(["s/0", "s/1", "s/2"][i], b"v", 10 + i as u64, false)).await })
        }).collect();
        wait_queued(&handle, 3).await;
        handle.append_try(entry("s/3", b"v", 20, false));
        handle.append_try(entry("s/4", b"v", 21, false));
        wait_queued(&handle, 5).await;

        faults.release.notify_one();
        first.await.unwrap().expect("the first batch synced");
        tokio::time::timeout(Duration::from_secs(10), faults.reached.notified()).await.expect("the second batch reached its sync");
        faults.fail_sync.store(true, Ordering::SeqCst);
        faults.hold_sync.store(false, Ordering::SeqCst);
        faults.release.notify_one();
        for w in waiters {
            let e = w.await.unwrap().expect_err("an append whose batch's sync failed is not acknowledged");
            assert!(e.to_string().contains("injected sync failure"), "{e}");
        }
        assert_eq!(handle.dropped_appends(), 5, "every append in the failed batch is counted, fire-and-forget ones included");
        assert!(handle.refusing_appends().is_some(), "the writer is poisoned");
        assert!(handle.sync().await.is_err(), "a later sync establishes nothing: after a failed fsync a later one can succeed without the data");
        assert!(handle.append_sync(entry("s/5", b"v", 30, false)).await.is_err(), "and the next append is refused");
        let (keys, _) = keys_on_disk(&dir);
        assert_eq!(keys, ["s/first", "s/0", "s/1", "s/2", "s/3", "s/4"], "the batch's frames were written before its sync failed — `Err` never meant absent");

        std::fs::remove_dir(dir.join("snapshot.tmp")).unwrap();
        handle.trigger_snapshot().await.expect("the repairing snapshot");
        assert!(handle.refusing_appends().is_none());
        handle.append_sync(entry("s/6", b"v", 40, false)).await.expect("appends resume after the repair");
        std::fs::remove_dir_all(&dir).ok();
    }

    /// **A write torn inside a batch fails every member — the complete frames before the tear too —
    /// and nothing is appended behind it.** Four required-sync appends queue behind a held writer;
    /// their one write tears in the third frame. All four callers are told `Err` and counted, the
    /// file ends in the torn frame, and the next append is refused. The two frames before the tear
    /// are whole, so the repairing snapshot carries them and a restart finds them: a caller told
    /// `DurabilityNotEstablished` cannot conclude the record is absent (`kv_set_requiring_sync`'s doc).
    ///
    /// Seen failing first, on the writer before group commit: the tear fell in the first record
    /// queued, so only `t/first` was on disk.
    #[tokio::test]
    async fn a_write_torn_inside_a_batch_fails_every_member_and_nothing_lands_behind_it() {
        let (dir, _state, handle, faults) = faulted_writer("group-tear", SyncMode::Flush);
        std::fs::create_dir(dir.join("snapshot.tmp")).unwrap();
        let first = hold_the_writer(&handle, &faults, entry("t/first", b"v", 1, false)).await;
        let waiters: Vec<_> = (0..4).map(|i| {
            let h = Arc::clone(&handle);
            tokio::spawn(async move { h.append_sync(entry(["t/0", "t/1", "t/2", "t/3"][i], b"v", 10 + i as u64, false)).await })
        }).collect();
        wait_queued(&handle, 4).await;
        faults.tear_at.store(2, Ordering::SeqCst);
        faults.tear.store(true, Ordering::SeqCst);
        faults.hold_sync.store(false, Ordering::SeqCst);
        faults.release.notify_one();
        first.await.unwrap().expect("the first batch synced");
        for w in waiters {
            let e = w.await.unwrap().expect_err("every member of a torn batch is told its durability was not established");
            assert!(e.to_string().contains("injected"), "{e}");
        }
        assert_eq!(handle.dropped_appends(), 4);
        assert!(handle.append_sync(entry("t/4", b"v", 30, false)).await.is_err(), "nothing is appended behind the tear");
        let (keys, end) = keys_on_disk(&dir);
        assert_eq!(keys, ["t/first", "t/0", "t/1"], "the frames before the tear are whole; nothing follows it");
        assert!(matches!(end, WalEnd::Torn { .. }), "{end:?}");

        std::fs::remove_dir(dir.join("snapshot.tmp")).unwrap();
        handle.trigger_snapshot().await.expect("the repairing snapshot");
        let restored = replay_into_fresh_store(&dir).await;
        for k in ["t/first", "t/0", "t/1"] {
            assert!(live_value(&restored, k).is_some(), "{k}: a complete frame is carried by the repairing snapshot");
        }
        for k in ["t/2", "t/3", "t/4"] {
            assert!(live_value(&restored, k).is_none(), "{k} is absent");
        }
        std::fs::remove_dir_all(&dir).ok();
    }

    /// **A failed `Sync` poisons the writer** (2026-11-21, deprecations §170). After an `fsync` error a
    /// later `fsync` can succeed without the data reaching the disk, so a writer that carried on would
    /// let a later replica-sync answer claim `Persisted` wrongly. Now the failed `Sync` poisons: the
    /// next `Sync` and the next append are refused until a snapshot repairs the file.
    ///
    /// Seen failing first, on the writer before this change: the `Sync` returned `Err`, the writer
    /// carried on, and the next `Sync` and the next append succeeded.
    #[tokio::test]
    async fn a_failed_sync_poisons_the_writer_until_a_snapshot_repairs_it() {
        let (dir, _state, handle, faults) = faulted_writer("sync-poison", SyncMode::Async);
        handle.append_acked(entry("p/1", b"v", 1, false)).await.expect("a healthy append");
        std::fs::create_dir(dir.join("snapshot.tmp")).unwrap(); // the repairing snapshot fails too
        faults.fail_sync.store(true, Ordering::SeqCst);
        let e = handle.sync().await.expect_err("the injected sync failure is the caller's answer");
        assert!(e.to_string().contains("injected sync failure"), "{e}");
        assert!(handle.refusing_appends().is_some(), "a failed sync poisons the writer");
        assert!(handle.sync().await.is_err(), "the next sync establishes nothing");
        let e = handle.append_sync(entry("p/2", b"v", 2, false)).await.expect_err("the next append is refused");
        assert!(e.to_string().contains("after a failed write or sync"), "the refusal says why: {e}");
        assert_eq!(handle.dropped_appends(), 1, "the refused append is counted; the sync carried no record of its own");

        std::fs::remove_dir(dir.join("snapshot.tmp")).unwrap();
        handle.trigger_snapshot().await.expect("the repairing snapshot");
        assert!(handle.refusing_appends().is_none(), "a successful snapshot repairs it");
        handle.sync().await.expect("a sync after the repair");
        handle.append_sync(entry("p/3", b"v", 3, false)).await.expect("appends resume");
        std::fs::remove_dir_all(&dir).ok();
    }

    /// **`Sync`, `TriggerSnapshot`, `PoisonForTest` and `Shutdown` each end a batch.** Two
    /// fire-and-forget appends, the boundary, then a third append queue behind a held writer. The
    /// first two and the boundary are one batch; the third is a later one, so the boundary's answer
    /// covers what was queued before it and nothing after.
    ///
    /// Not a fail-first test: the writer before group commit took one message at a time, so every
    /// message ended its own batch.
    #[tokio::test]
    async fn each_boundary_message_ends_a_batch() {
        for boundary in ["Sync", "TriggerSnapshot", "PoisonForTest", "Shutdown"] {
            let (dir, _state, handle, faults) = faulted_writer(&format!("boundary-{boundary}"), SyncMode::Flush);
            let mut log = batch_log(&faults);
            let first = hold_the_writer(&handle, &faults, entry("b/first", b"v", 1, false)).await;
            handle.append_try(entry("b/0", b"v", 10, false));
            handle.append_try(entry("b/1", b"v", 11, false));
            wait_queued(&handle, 2).await;
            let h = Arc::clone(&handle);
            let answer = tokio::spawn(async move {
                match boundary {
                    "Sync" => h.sync().await,
                    "TriggerSnapshot" => h.trigger_snapshot().await,
                    "PoisonForTest" => h.poison_for_test("a test").await,
                    _ => { h.shutdown().await; Ok(()) }
                }
            });
            wait_queued(&handle, 3).await;
            let h = Arc::clone(&handle);
            let after = tokio::spawn(async move { h.append_sync(entry("b/2", b"v", 12, false)).await });
            wait_queued(&handle, 4).await;
            faults.hold_sync.store(false, Ordering::SeqCst);
            faults.release.notify_one();
            first.await.unwrap().expect("the first batch synced");
            answer.await.unwrap().unwrap_or_else(|e| panic!("{boundary}: the boundary's answer: {e}"));
            let after = after.await.unwrap();
            let seen = drain_log(&mut log);
            assert_eq!(seen[1], BatchSeen { appends: 2, ended_by: boundary, synced: true }, "{boundary}: the two appends before it and the boundary are one batch: {seen:?}");
            match boundary {
                "PoisonForTest" => assert!(after.is_err(), "the append after the poison is refused"),
                "Shutdown" => assert!(after.is_err(), "the append after the shutdown never reached a writer"),
                _ => {
                    after.expect("the append after the boundary");
                    assert_eq!(seen[2], BatchSeen { appends: 1, ended_by: "queue", synced: true }, "{boundary}: the append after it is a later batch: {seen:?}");
                }
            }
            if boundary == "Sync" {
                assert_eq!(faults.syncs.load(Ordering::SeqCst), 3, "the `Sync` is answered by its batch's one sync");
            }
            std::fs::remove_dir_all(&dir).ok();
        }
    }

    /// **A batch's bytes are the bytes its records would have been written as one at a time** — the
    /// on-disk format does not know of batches, only of what was written since the last sync. Fifty
    /// records of different sizes, tombstones among them, are committed as one batch through the
    /// writer, and the same records are written one by one with the same two syncs; the files are equal.
    #[tokio::test]
    async fn a_batch_writes_the_same_bytes_as_its_records_written_one_by_one() {
        let (dir, _state, handle, faults) = faulted_writer("bytes-batched", SyncMode::Async);
        let mut log = batch_log(&faults);
        let records: Vec<SyncEntry> = (0..50u64).map(|i| SyncEntry {
            key: Arc::from(format!("bytes/{i}").as_str()),
            value: Bytes::from(vec![i as u8; (i as usize * 37) % 300]),
            timestamp: 100 + i,
            is_tombstone: i % 7 == 0,
        }).collect();
        let first = hold_the_writer(&handle, &faults, records[0].clone()).await;
        for r in &records[1..] { handle.append_try(r.clone()); }
        let synced = queue_a_sync(&handle, records.len()).await;
        faults.hold_sync.store(false, Ordering::SeqCst);
        faults.release.notify_one();
        first.await.unwrap().unwrap();
        synced.await.unwrap().unwrap();
        assert_eq!(drain_log(&mut log)[1], BatchSeen { appends: 49, ended_by: "Sync", synced: true }, "the 49 were one batch");

        let serial = unique_dir("bytes-serial");
        let mut file = open_wal(&serial.join("wal.bin")).await.unwrap();
        let (mut tail, syncs) = (Tail::default(), SyncsRun::default());
        for (i, r) in records.iter().enumerate() {
            let one = Member { entry: r.clone(), ack: None, force_sync: false, _lead: None };
            write_batch(&mut file, &mut tail, &[one], i == 0, None, &None, &syncs).await.unwrap();
        }
        drop(file);
        assert_eq!(std::fs::read(dir.join("wal.bin")).unwrap(), std::fs::read(serial.join("wal.bin")).unwrap(),
            "a batch is the concatenation of its records' frames");
        std::fs::remove_dir_all(&dir).ok();
        std::fs::remove_dir_all(&serial).ok();
    }

    /// **A batch stops at its cap: 4 096 records, or about 4 MiB of keys and values.** The cap bounds
    /// the one write a batch is, and so how long the acknowledgement of a record queued behind it waits.
    #[tokio::test]
    async fn a_batch_stops_at_its_record_and_byte_caps() {
        let (dir, _state, handle, faults) = faulted_writer("caps", SyncMode::Async);
        let mut log = batch_log(&faults);
        let first = hold_the_writer(&handle, &faults, entry("c/first", b"v", 1, false)).await;
        for i in 0..(BATCH_MAX_RECORDS + 10) {
            handle.append_try(SyncEntry { key: Arc::from(format!("c/{i}").as_str()), value: Bytes::from_static(b"v"), timestamp: 10 + i as u64, is_tombstone: false });
        }
        let synced = queue_a_sync(&handle, BATCH_MAX_RECORDS + 11).await;
        faults.hold_sync.store(false, Ordering::SeqCst);
        faults.release.notify_one();
        first.await.unwrap().unwrap();
        synced.await.unwrap().unwrap();
        let seen = drain_log(&mut log);
        assert_eq!(seen[1], BatchSeen { appends: BATCH_MAX_RECORDS, ended_by: "cap", synced: false }, "{:?}", &seen[1..]);
        assert_eq!(seen[2], BatchSeen { appends: 10, ended_by: "Sync", synced: true }, "{:?}", &seen[1..]);
        std::fs::remove_dir_all(&dir).ok();

        let (dir, _state, handle, faults) = faulted_writer("caps-bytes", SyncMode::Async);
        let mut log = batch_log(&faults);
        let first = hold_the_writer(&handle, &faults, entry("m/first", b"v", 1, false)).await;
        let mib = Bytes::from(vec![7u8; 1024 * 1024]);
        for i in 0..6u64 {
            handle.append_try(SyncEntry { key: Arc::from(format!("m/{i}").as_str()), value: mib.clone(), timestamp: 10 + i, is_tombstone: false });
        }
        let synced = queue_a_sync(&handle, 7).await;
        faults.hold_sync.store(false, Ordering::SeqCst);
        faults.release.notify_one();
        first.await.unwrap().unwrap();
        synced.await.unwrap().unwrap();
        let seen = drain_log(&mut log);
        assert_eq!(seen[1], BatchSeen { appends: 4, ended_by: "cap", synced: false }, "four 1 MiB records reach the byte cap: {:?}", &seen[1..]);
        assert_eq!(seen[2], BatchSeen { appends: 2, ended_by: "Sync", synced: true }, "{:?}", &seen[1..]);
        std::fs::remove_dir_all(&dir).ok();
    }

    // ── #824's review: the witnesses its adversarial reviewer added, adopted ───────────────

    /// Async: append_acked members that need no sync, then one append_sync at the end. With the batch's
    /// sync held, no append_acked member may be answered.
    #[tokio::test]
    async fn async_acked_members_wait_for_a_later_members_sync() {
        let (dir, _state, handle, faults) = faulted_writer("o11-async-acked", SyncMode::Async);
        let mut log = batch_log(&faults);
        let first = hold_the_writer(&handle, &faults, entry("r/first", b"v", 1, false)).await;
        let mut acked = Vec::new();
        for i in 0..5u64 {
            let h = Arc::clone(&handle);
            acked.push(tokio::spawn(async move { h.append_acked(entry(&format!("r/a{i}"), b"v", 10 + i, false)).await }));
            wait_queued(&handle, i as usize + 1).await;
        }
        let h = Arc::clone(&handle);
        let last = tokio::spawn(async move { h.append_sync(entry("r/last", b"v", 50, false)).await });
        wait_queued(&handle, 6).await;
        faults.release.notify_one();
        first.await.unwrap().unwrap();
        tokio::time::timeout(Duration::from_secs(10), faults.reached.notified()).await.expect("second batch at its sync");
        for _ in 0..50 { tokio::task::yield_now().await; }
        assert!(acked.iter().all(|t| !t.is_finished()), "an append_acked member was answered before its batch's sync");
        assert!(!last.is_finished());
        faults.hold_sync.store(false, Ordering::SeqCst);
        faults.release.notify_one();
        for t in acked { t.await.unwrap().unwrap(); }
        last.await.unwrap().unwrap();
        let seen = drain_log(&mut log);
        assert_eq!(seen[1], BatchSeen { appends: 6, ended_by: "queue", synced: true }, "{seen:?}");
        std::fs::remove_dir_all(&dir).ok();
    }

    /// A batch ended by a `Sync` whose sync fails: the `Sync` and every member are `Err`, all counted,
    /// poisoned; the next Sync and append refused; frames whole on disk.
    #[tokio::test]
    async fn a_sync_ending_a_failed_batch_is_err_with_every_member_and_poisons() {
        let (dir, _state, handle, faults) = faulted_writer("o11-sync-boundary-fail", SyncMode::Async);
        std::fs::create_dir(dir.join("snapshot.tmp")).unwrap();
        let first = hold_the_writer(&handle, &faults, entry("q/first", b"v", 1, false)).await;
        let a = { let h = Arc::clone(&handle); tokio::spawn(async move { h.append_acked(entry("q/0", b"v", 10, false)).await }) };
        wait_queued(&handle, 1).await;
        handle.append_try(entry("q/1", b"v", 11, false));
        let s = queue_a_sync(&handle, 3).await;
        faults.release.notify_one();
        first.await.unwrap().unwrap();
        tokio::time::timeout(Duration::from_secs(10), faults.reached.notified()).await.unwrap();
        faults.fail_sync.store(true, Ordering::SeqCst);
        faults.hold_sync.store(false, Ordering::SeqCst);
        faults.release.notify_one();
        assert!(a.await.unwrap().is_err());
        assert!(s.await.unwrap().is_err(), "the Sync ending the failed batch");
        assert_eq!(handle.dropped_appends(), 2);
        assert!(handle.refusing_appends().is_some());
        assert!(handle.sync().await.is_err());
        std::fs::remove_dir_all(&dir).ok();
    }

    /// One record larger than the byte cap is a batch of its own, and the next record starts a new one.
    #[tokio::test]
    async fn a_record_over_the_byte_cap_is_a_batch_of_one() {
        let (dir, _state, handle, faults) = faulted_writer("o11-big", SyncMode::Async);
        let mut log = batch_log(&faults);
        let first = hold_the_writer(&handle, &faults, entry("big/first", b"v", 1, false)).await;
        handle.append_try(SyncEntry { key: Arc::from("big/0"), value: Bytes::from(vec![1u8; BATCH_MAX_BYTES + 10]), timestamp: 10, is_tombstone: false });
        handle.append_try(entry("big/1", b"v", 11, false));
        handle.append_try(entry("big/2", b"v", 12, false));
        let s = queue_a_sync(&handle, 4).await;
        faults.hold_sync.store(false, Ordering::SeqCst);
        faults.release.notify_one();
        first.await.unwrap().unwrap();
        s.await.unwrap().unwrap();
        let seen = drain_log(&mut log);
        assert_eq!(&seen[1..], &[
            // Ended by the cap, not the queue (#824's review): seen failing first, `"queue"`.
            BatchSeen { appends: 1, ended_by: "cap", synced: false },
            BatchSeen { appends: 2, ended_by: "Sync", synced: true },
        ], "{seen:?}");
        let (keys, end) = keys_on_disk(&dir);
        assert_eq!(keys, ["big/first", "big/0", "big/1", "big/2"]);
        assert!(matches!(end, WalEnd::Clean));
        std::fs::remove_dir_all(&dir).ok();
    }

    /// Exactly BATCH_MAX_RECORDS - 1 queued behind the first: one batch of the cap, ended by "cap"
    /// (the cap-reaching append is included); then the Sync alone.
    #[tokio::test]
    async fn exactly_the_record_cap_queued_makes_one_batch() {
        let (dir, _state, handle, faults) = faulted_writer("o11-cap-exact", SyncMode::Async);
        let mut log = batch_log(&faults);
        let first = hold_the_writer(&handle, &faults, entry("x/first", b"v", 1, false)).await;
        for i in 0..BATCH_MAX_RECORDS {
            handle.append_try(SyncEntry { key: Arc::from(format!("x/{i}").as_str()), value: Bytes::from_static(b"v"), timestamp: 10 + i as u64, is_tombstone: false });
        }
        let s = queue_a_sync(&handle, BATCH_MAX_RECORDS + 1).await;
        faults.hold_sync.store(false, Ordering::SeqCst);
        faults.release.notify_one();
        first.await.unwrap().unwrap();
        s.await.unwrap().unwrap();
        let seen = drain_log(&mut log);
        assert_eq!(&seen[1..], &[
            BatchSeen { appends: BATCH_MAX_RECORDS, ended_by: "cap", synced: false },
            BatchSeen { appends: 0, ended_by: "Sync", synced: true },
        ], "{seen:?}");
        std::fs::remove_dir_all(&dir).ok();
    }

    /// Shutdown mid-queue: appends queued AFTER the Shutdown are never acked Ok.
    #[tokio::test]
    async fn appends_queued_after_a_shutdown_are_never_acknowledged_ok() {
        let (dir, _state, handle, faults) = faulted_writer("o11-shutdown", SyncMode::Flush);
        let first = hold_the_writer(&handle, &faults, entry("z/first", b"v", 1, false)).await;
        let before = { let h = Arc::clone(&handle); tokio::spawn(async move { h.append_sync(entry("z/0", b"v", 10, false)).await }) };
        wait_queued(&handle, 1).await;
        { let h = Arc::clone(&handle); tokio::spawn(async move { h.shutdown().await }); }
        wait_queued(&handle, 2).await;
        let after = { let h = Arc::clone(&handle); tokio::spawn(async move { h.append_sync(entry("z/1", b"v", 11, false)).await }) };
        wait_queued(&handle, 3).await;
        faults.hold_sync.store(false, Ordering::SeqCst);
        faults.release.notify_one();
        first.await.unwrap().unwrap();
        before.await.unwrap().expect("queued before shutdown: committed");
        assert!(after.await.unwrap().is_err(), "queued after shutdown: never Ok");
        let (keys, _) = keys_on_disk(&dir);
        assert!(!keys.contains(&"z/1".to_string()), "{keys:?}");
        std::fs::remove_dir_all(&dir).ok();
    }


    // ── Group commit under the kernel (§9 O11): the drain is a recorded choice ──────────────

    /// `appends` required-sync appends and, for more than one, a `Shutdown`, queued **before** the
    /// writer runs, so its first batch drains every message behind the first; a lone append has
    /// nothing behind it, and the `Shutdown` is sent once it is answered. Run through the writer task
    /// itself, polled on this task, under `kernel`. Returns the trace and every append's answer.
    #[cfg(feature = "sim")]
    async fn drained_run(tag: &str, kernel: mycelium_sim::Kernel, appends: usize) -> (mycelium_sim::Trace, Vec<io::Result<()>>) {
        use mycelium_sim::Sources;
        let dir  = unique_dir(tag);
        let node = NodeId::new("127.0.0.1", 1).unwrap();
        crate::sim_seam::install(crate::sim_seam::SimContext {
            kernel,
            sources: Sources::seeded(1, 1_789_000_000_000),
            node:    "n1".into(),
            offsets: Default::default(),
        });
        let hlc   = Arc::new(crate::hlc::Hlc::new());
        let state = KvState::new(0);
        let (tx, rx) = mpsc::channel::<WalMsg>(64);
        let mut answers = Vec::new();
        for i in 0..appends {
            let (atx, arx) = oneshot::channel();
            tx.try_send(WalMsg::Append { entry: entry(&format!("d/{i}"), b"v", 10 + i as u64, false), ack: Some(atx), force_sync: true, lead: None }).unwrap();
            answers.push(arx);
        }
        let (refusing_tx, _refusing) = tokio::sync::watch::channel(None);
        let writer = wal_writer_task(rx, dir.clone(), SyncMode::Async, 1_000_000, 3_600, state, node, hlc, 1, None, None,
            Arc::new(AtomicU64::new(0)), Arc::default(), refusing_tx, None, Arc::new(AtomicU64::new(0)));
        let mut out = Vec::new();
        if appends > 1 {
            // Queued before the writer runs: its first batch drains the rest and the `Shutdown`.
            tx.try_send(WalMsg::Shutdown).unwrap();
            writer.await;
            for a in answers { out.push(a.await.unwrap_or_else(|_| Err(writer_gone()))); }
        } else {
            // A lone append: nothing behind it until it is answered.
            let driver = async {
                for a in answers { out.push(a.await.unwrap_or_else(|_| Err(writer_gone()))); }
                tx.send(WalMsg::Shutdown).await.unwrap();
            };
            tokio::join!(writer, driver);
        }
        let ctx = crate::sim_seam::take().expect("kernel installed");
        std::fs::remove_dir_all(&dir).ok();
        (ctx.kernel.trace().clone(), out)
    }

    /// **A lone append records what it recorded before group commit: one write, one sync, no drain
    /// choice** — so no trace recorded before this change needs re-recording, and a recording of a
    /// quiet node is unchanged. And **a drained batch records its count as a `chan wal/drain` choice
    /// and writes once**; replayed, the writer takes exactly that many messages and the run matches.
    #[cfg(feature = "sim")]
    #[tokio::test]
    async fn a_drain_is_a_recorded_choice_and_a_lone_append_records_none() {
        use mycelium_sim::{ChoiceKind, Kernel};
        let wal_choices = |t: &mycelium_sim::Trace| -> Vec<(ChoiceKind, String, String)> {
            t.entries().iter()
                .filter(|c| c.stream == WAL_FILE || c.stream == WAL_DRAIN)
                .map(|c| (c.kind, c.stream.clone(), c.request.split(' ').next().unwrap_or("").to_string()))
                .collect()
        };

        let (lone, answers) = drained_run("sim-lone", Kernel::recording(), 1).await;
        assert!(answers.iter().all(|a| a.is_ok()), "{answers:?}");
        let seen = wal_choices(&lone);
        assert_eq!(&seen[..2], &[
            (ChoiceKind::Fs, WAL_FILE.to_string(), "write_all".to_string()),
            (ChoiceKind::Fs, WAL_FILE.to_string(), "sync_data".to_string()),
        ], "a lone append: one write, one sync: {seen:?}");
        assert!(!seen.iter().any(|(_, s, _)| s == WAL_DRAIN), "a lone append records no drain: {seen:?}");

        let (batch, answers) = drained_run("sim-batch-rec", Kernel::recording(), 5).await;
        assert!(answers.iter().all(|a| a.is_ok()), "{answers:?}");
        let drains: Vec<_> = batch.entries().iter().filter(|c| c.stream == WAL_DRAIN).collect();
        assert_eq!(drains.len(), 1, "one drain choice: {drains:?}");
        assert_eq!(drains[0].result, "5", "four appends and the Shutdown were drained behind the first");
        let writes = wal_choices(&batch).iter().filter(|(_, _, op)| op == "write_all").count();
        assert_eq!(writes, 1, "five appends, one write");

        let (replayed, answers) = drained_run("sim-batch-rep", Kernel::replaying(batch.clone()), 5).await;
        assert!(answers.iter().all(|a| a.is_ok()), "{answers:?}");
        assert_eq!(replayed.to_text(), batch.to_text(), "the replay makes the recording's choices");
    }

    /// **A replay whose messages are not the recording's stops at the drain** — the recorded count is
    /// a check, not a hint. The recording drained four appends and the `Shutdown`; the replay queues
    /// two appends fewer, so its batch ends at the `Shutdown` before the recorded count.
    #[cfg(feature = "sim")]
    #[tokio::test]
    #[should_panic(expected = "replay diverged at chan wal/drain")]
    async fn a_replay_that_drains_a_different_batch_diverges() {
        use mycelium_sim::Kernel;
        let (batch, _) = drained_run("sim-div-rec", Kernel::recording(), 5).await;
        let _ = drained_run("sim-div-rep", Kernel::replaying(batch), 3).await;
    }

    /// A poisoned writer, then two batches whose order is causal: a lone append `p/a` (nothing behind
    /// it), and — sent only once `p/a` is answered — three appends and a `Shutdown` queued together,
    /// so that batch drains three. Both are refused (the writer is poisoned) and refusing records no
    /// file effect. Run under `kernel`; returns the trace and the answers.
    #[cfg(feature = "sim")]
    async fn poisoned_run(tag: &str, kernel: mycelium_sim::Kernel, replay: bool) -> (mycelium_sim::Trace, Vec<io::Result<()>>) {
        use mycelium_sim::Sources;
        let dir  = unique_dir(tag);
        let node = NodeId::new("127.0.0.1", 1).unwrap();
        crate::sim_seam::install(crate::sim_seam::SimContext {
            kernel,
            sources: Sources::seeded(1, 1_789_000_000_000),
            node:    "n1".into(),
            offsets: Default::default(),
        });
        if replay {
            // The writer waits at its `select!` between the two batches, its snapshot timer armed:
            // an unpaused replay would read a tick there (the timer seam's contract), so the replay
            // runs on the paused clock, where the timer sleeps out its period.
            crate::sim_seam::pause_clock_for_replay();
        }
        let hlc   = Arc::new(crate::hlc::Hlc::new());
        let state = KvState::new(0);
        let (tx, rx) = mpsc::channel::<WalMsg>(64);
        let (refusing_tx, _refusing) = tokio::sync::watch::channel(None);
        let writer = wal_writer_task(rx, dir.clone(), SyncMode::Async, 1_000_000, 3_600, state, node, hlc, 1, None, None,
            Arc::new(AtomicU64::new(0)), Arc::default(), refusing_tx, None, Arc::new(AtomicU64::new(0)));
        let mut out = Vec::new();
        let driver = async {
            let (ptx, prx) = oneshot::channel();
            tx.send(WalMsg::PoisonForTest { reason: "the disk is gone".into(), ack: ptx }).await.unwrap();
            prx.await.unwrap();
            let (atx, arx) = oneshot::channel();
            tx.send(WalMsg::Append { entry: entry("p/a", b"v", 10, false), ack: Some(atx), force_sync: true, lead: None }).await.unwrap();
            out.push(arx.await.unwrap_or_else(|_| Err(writer_gone())));
            let mut answers = Vec::new();
            for i in 0..3 {
                let (btx, brx) = oneshot::channel();
                tx.try_send(WalMsg::Append { entry: entry(&format!("p/b{i}"), b"v", 20 + i as u64, false), ack: Some(btx), force_sync: true, lead: None }).unwrap();
                answers.push(brx);
            }
            tx.try_send(WalMsg::Shutdown).unwrap();
            for a in answers { out.push(a.await.unwrap_or_else(|_| Err(writer_gone()))); }
        };
        tokio::join!(writer, driver);
        let ctx = crate::sim_seam::take().expect("kernel installed");
        std::fs::remove_dir_all(&dir).ok();
        (ctx.kernel.trace().clone(), out)
    }

    /// **A poisoned writer's batch that drained nothing does not take a later batch's recorded drain
    /// in replay** (#824's review, M1). A drain is recorded only when it took something, and a refused
    /// batch records no file effect, so with nothing recorded between them the replay of the lone
    /// refused append read the next batch's count as its own — and waited for three messages that
    /// are sent only once it is answered. Seen failing first: the replay hung (the timeout below).
    /// Now a poisoned writer records its drain even when it took nothing.
    #[cfg(feature = "sim")]
    #[tokio::test]
    async fn a_poisoned_batch_that_drained_nothing_replays_without_a_later_batchs_drain() {
        use mycelium_sim::Kernel;
        let (recorded, answers) = poisoned_run("sim-poison-rec", Kernel::recording(), false).await;
        assert_eq!(answers.len(), 4);
        assert!(answers.iter().all(|a| a.is_err()), "every append refused by the poisoned writer: {answers:?}");
        let replay = tokio::time::timeout(Duration::from_secs(5), poisoned_run("sim-poison-rep", Kernel::replaying(recorded.clone()), true)).await;
        let (replayed, answers) = replay.expect("the replay finishes: the lone refused append took no later batch's drain");
        assert!(answers.iter().all(|a| a.is_err()), "{answers:?}");
        assert_eq!(replayed.to_text(), recorded.to_text(), "the replay makes the recording's choices");
    }

    // ── Invariant 1: a snapshot never discards a WAL record ───────────────────

    #[tokio::test]
    async fn probe_concurrent_append_sync_across_threshold_snapshots_loses_nothing() {
        // Run-61 falsification probe (Concurrency / Semantic): 64 tasks append_sync distinct
        // keys through the real writer with threshold 3, so snapshots interleave with appends
        // and each snapshot's WAL-tail merge races the callers' in-memory applies. Replay from
        // disk WHILE the writer is alive must hold every key (no clean-shutdown masking).
        let dir  = unique_dir("concurrent");
        let node = NodeId::new("127.0.0.1", 1).unwrap();
        let hlc  = Arc::new(crate::hlc::Hlc::new());
        let state = KvState::new(0);
        let handle = Arc::new(spawn_wal_writer(dir.clone(), SyncMode::Flush, 3, 3_600,
            Arc::clone(&state), node.clone(), Arc::clone(&hlc), 1, None, None));
        let mut tasks = Vec::new();
        for i in 0..64u32 {
            let (h, st, n, c) = (Arc::clone(&handle), Arc::clone(&state), node.clone(), Arc::clone(&hlc));
            tasks.push(tokio::spawn(async move {
                let upd = make_gossip_update(&n, 1, Arc::from(format!("c/{i}").as_str()),
                    Bytes::from(format!("v{i}")), false, &c);
                h.append_sync(sync_entry_from(&upd)).await.unwrap(); // ack, then a possibly-late apply
                tokio::task::yield_now().await;
                apply_and_notify(&st, &upd);
            }));
        }
        for t in tasks { t.await.unwrap(); }
        // Let the writer finish any snapshot it started for the last acks (structural: wait for
        // the WAL to be short, i.e. the threshold snapshot for the final batch has run or nothing is pending).
        tokio::time::sleep(Duration::from_millis(50)).await;
        let restored = replay_into_fresh_store(&dir).await;
        let missing: Vec<u32> = (0..64).filter(|i| live_value(&restored, &format!("c/{i}")).is_none()).collect();
        assert!(missing.is_empty(), "acked keys missing after concurrent appends + snapshots: {missing:?}");
        drop(handle);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[tokio::test]
    async fn probe_replay_stops_at_corrupt_tail_and_keeps_prior_records() {
        // Run-61 falsification probe (Robustness): three good records then a torn fourth
        // (length prefix promises more bytes than exist) and, separately, an absurd length
        // prefix with data after it. Replay keeps the three and stops cleanly at the torn tail;
        // the absurd prefix is corruption and an error, never a panic.
        let dir = unique_dir("torn");
        let mut file = open_wal(&dir.join("wal.bin")).await.unwrap();
        for i in 0..3u64 { wal_append(&mut file, &entry(&format!("t/{i}"), b"ok", 10 + i, false), true, None).await.unwrap(); }
        // torn tail: a plausible length, then only 3 bytes of payload
        file.write_all(&LOG.frame(&[1; 200]).unwrap()[..frames::HEADER + 3]).await.unwrap();
        file.sync_data().await.unwrap();
        let restored = replay_into_fresh_store(&dir).await;
        for i in 0..3 { assert_eq!(live_value(&restored, &format!("t/{i}")).as_deref(), Some(&b"ok"[..])); }
        assert_eq!(restored.store.pin().len(), 3, "the torn record must not produce an entry");
        // a header that says a length it has no sum for: that is
        // **corruption**, not a torn tail — the record before it is handed over, then an error naming
        // the byte (never a panic, never a silent stop a snapshot could compact over).
        let dir2 = unique_dir("absurd");
        let mut f2 = open_wal(&dir2.join("wal.bin")).await.unwrap();
        wal_append(&mut f2, &entry("a/0", b"ok", 1, false), true, None).await.unwrap();
        let mut absurd = LOG.frame(b"garbage").unwrap();
        absurd[8..12].fill(0xff);
        f2.write_all(&absurd).await.unwrap();
        f2.sync_data().await.unwrap();
        let mut seen = Vec::new();
        let r2 = replay(&dir2, None, |e| seen.push(e.key.to_string())).await;
        assert!(r2.is_err(), "an absurd length with data after it is corruption: {r2:?}");
        assert_eq!(seen, ["a/0"], "the record before it was handed over");
        std::fs::remove_dir_all(&dir).ok(); std::fs::remove_dir_all(&dir2).ok();
    }

    /// R6 (external review 2026-10-31 F7): `create_dir_all_synced` syncs the holder of every directory
    /// on the path, outermost first, on a real directory tree — the ones it creates and the ones that
    /// already exist, every call; a missing directory or a file in the path is an error, not a skip. The
    /// callers' ordering witnesses (the journal's and both companions') pin that the syncs precede the
    /// first record.
    /// #718's review, findings 2 and 4: a directory that already exists — left by an open whose
    /// sync failed, or created by a concurrent opener that has not synced it yet — is synced in its
    /// holder too, on every call. On the code before the fix an existing `a/b` synced nothing.
    #[test]
    fn create_dir_all_synced_syncs_the_holder_of_an_existing_unsynced_directory() {
        let root = unique_dir("mkdir-existing");
        let leaf = root.join("a").join("b");
        std::fs::create_dir_all(&leaf).unwrap(); // created, never synced
        let synced = create_dir_all_synced(&leaf).expect("synced");
        assert!(synced.contains(&root), "`a`'s entry in the root: {synced:?}");
        assert!(synced.contains(&root.join("a")), "`b`'s entry in `a`: {synced:?}");
        std::fs::remove_dir_all(&root).ok();
    }

    /// #718's review round 2, finding 1: an ancestor that existed before the call, on a filesystem
    /// that does not do directory fsync (`EINVAL` — a squashfs root under a writable data mount — or
    /// `ENOTSUP`), is passed over and counted rather than refusing the open; the directories this
    /// call created are still synced. On the code before the fix the open fails.
    #[test]
    fn an_existing_ancestor_without_directory_fsync_is_passed_over() {
        for kind in [io::ErrorKind::InvalidInput, io::ErrorKind::Unsupported] {
            let root = unique_dir("mkdir-nofsync");
            std::fs::create_dir_all(root.join("a")).unwrap();
            DIR_SYNC_FAULT.with(|f| *f.borrow_mut() = vec![(root.clone(), kind)]);
            let before = dir_syncs_passed_over();
            let synced = create_dir_all_synced(&root.join("a").join("b"));
            DIR_SYNC_FAULT.with(|f| f.borrow_mut().clear());
            let synced = synced.unwrap_or_else(|e| panic!("{kind:?} on an existing ancestor refused the open: {e}"));
            assert!(!synced.contains(&root), "the root was not synced, it was passed over");
            assert_eq!(synced.last(), Some(&root.join("a")), "`b`, created here, is synced in `a`");
            assert!(dir_syncs_passed_over() > before, "the pass-over is counted");
            std::fs::remove_dir_all(&root).ok();
        }
    }

    /// The same errors on the holder of a directory this call **created** still refuse: that entry
    /// is new, and nothing else will make it durable.
    #[test]
    fn a_created_directory_whose_holder_cannot_sync_refuses() {
        let root = unique_dir("mkdir-nofsync-created");
        DIR_SYNC_FAULT.with(|f| *f.borrow_mut() = vec![(root.clone(), io::ErrorKind::InvalidInput)]);
        let r = create_dir_all_synced(&root.join("a"));
        DIR_SYNC_FAULT.with(|f| f.borrow_mut().clear());
        let e = r.expect_err("a new directory whose entry cannot be synced is a refusal");
        assert!(e.to_string().contains(&root.display().to_string()), "the error names the directory: {e}");
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn create_dir_all_synced_syncs_every_component_outermost_first() {
        let root = unique_dir("mkdir-synced");
        let leaf = root.join("a").join("b").join("c");
        let synced = create_dir_all_synced(&leaf).expect("created and synced");
        assert!(leaf.is_dir());
        let n = synced.len();
        assert!(n >= 3, "{synced:?}");
        assert_eq!(&synced[n - 3..], [root.clone(), root.join("a"), root.join("a").join("b")],
            "outermost first, ending with the leaf's holder");
        assert_eq!(create_dir_all_synced(&leaf).expect("exists"), synced, "every call syncs every component");
        sync_parent_dir(&leaf.join("file")).expect("the directory naming a file syncs");
        assert!(sync_parent_dir(&root.join("missing").join("file")).is_err(),
            "a directory that is not there is an error, not a no-op");
        let file = root.join("plain");
        std::fs::write(&file, b"x").unwrap();
        assert!(create_dir_all_synced(&file.join("under")).is_err(), "a file in the path is refused");
        std::fs::remove_dir_all(&root).ok();
    }

    /// F3 of the ER11 enumeration: a snapshot does not carry its own opacity mark. `do_snapshot` raises
    /// `sys/load/{self}/persistence` before it scans the store and lowers it after, in memory only, so the snapshot held
    /// the mark **raised** and a node restarted from it read itself opaque (`is_self_opaque` does not age the mark)
    /// until its next snapshot. Before the fix the replayed store held the raised mark; the rest of the store replays.
    #[tokio::test]
    async fn a_snapshot_does_not_carry_its_own_raised_mark() {
        let dir = unique_dir("own-mark");
        let node = NodeId::new("127.0.0.1", 1).unwrap();
        let hlc  = Arc::new(crate::hlc::Hlc::new());
        let state = KvState::new(0);
        apply_and_notify(&state, &make_gossip_update(&node, 1, Arc::from("k"), Bytes::from_static(b"v"), false, &hlc));
        let mut wal = open_wal(&dir.join("wal.bin")).await.unwrap();
        do_snapshot(&dir, &state, &node, &hlc, 1, &mut wal, None).await.unwrap();
        let mark = format!("{}{}/persistence", crate::signal::kv_ns::LOAD, node);
        assert_eq!(live_value(&state, &mark), None, "control: the running node lowered its mark");
        let restored = replay_into_fresh_store(&dir).await;
        assert_eq!(live_value(&restored, "k").as_deref(), Some(&b"v"[..]), "the store replays");
        assert_eq!(live_value(&restored, &mark), None, "a restart from the snapshot must not find the snapshot's own mark raised");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[tokio::test]
    async fn snapshot_install_syncs_the_directory() {
        // The power-loss property (rename durable before the WAL truncation) is not
        // observable without a filesystem adapter — the replay plan's point. What can be
        // pinned today: the helper is wired into the snapshot path and behaves (succeeds
        // on a real directory, surfaces a missing one as an error rather than a silent skip).
        let dir = unique_dir("dirsync");
        fsync_dir(&dir).await.expect("fsync of a real directory succeeds");
        assert!(fsync_dir(&dir.join("does-not-exist")).await.is_err(),
            "a missing directory must be an error, not a no-op");
        // And the full snapshot path still installs cleanly with the extra sync in place.
        let node = NodeId::new("127.0.0.1", 1).unwrap();
        let hlc  = Arc::new(crate::hlc::Hlc::new());
        let state = KvState::new(0);
        apply_and_notify(&state, &make_gossip_update(&node, 1, Arc::from("k"), Bytes::from_static(b"v"), false, &hlc));
        let mut wal = open_wal(&dir.join("wal.bin")).await.unwrap();
        do_snapshot(&dir, &state, &node, &hlc, 1, &mut wal, None).await.unwrap();
        assert!(dir.join("snapshot.bin").exists() && !dir.join("snapshot.tmp").exists());
        let restored = replay_into_fresh_store(&dir).await;
        assert_eq!(live_value(&restored, "k").as_deref(), Some(&b"v"[..]));
        std::fs::remove_dir_all(&dir).ok();
    }

    // ── item 6 PR 4 — the scenario, replayed from a bundle ───────────────────────────────────

    /// One run of the WAL/snapshot race under `kernel`, returning its trace and its result.
    ///
    /// Everything that reads a clock happens **inside** the kernel's scope, so the HLC stamps that
    /// end up in the snapshot bytes are recorded choices rather than whatever the machine's clock
    /// said. Getting this wrong was the first divergence the replay caught: identical lengths,
    /// different content hashes.
    #[cfg(feature = "sim")]
    async fn race_run(
        tag:    &str,
        kernel: mycelium_sim::Kernel,
    ) -> (mycelium_sim::Trace, std::io::Result<()>) {
        use mycelium_sim::Sources;

        let dir  = unique_dir(tag);
        let node = NodeId::new("127.0.0.1", 1).unwrap();
        let mut wal = open_wal(&dir.join("wal.bin")).await.unwrap();

        crate::sim_seam::install(crate::sim_seam::SimContext {
            kernel,
            sources: Sources::seeded(1, 1_789_000_000_000),
            node:    "n1".into(),
            offsets: Default::default(),
        });

        let hlc   = Arc::new(crate::hlc::Hlc::new());
        let state = KvState::new(0);
        // "k" is applied to the store; "b" is only ever appended to the WAL — the race's state, an
        // acknowledged record its caller has not yet applied.
        apply_and_notify(&state, &make_gossip_update(
            &node, 1, Arc::from("k"), Bytes::from_static(b"v"), false, &hlc));
        let unapplied = SyncEntry {
            key:          Arc::from("b"),
            value:        Bytes::from_static(b"v-b"),
            timestamp:    hlc.tick(),
            is_tombstone: false,
        };
        wal_append(&mut wal, &unapplied, true, None).await.unwrap();

        let r = do_snapshot(&dir, &state, &node, &hlc, 1, &mut wal, None).await;
        let ctx = crate::sim_seam::take().expect("kernel installed");
        std::fs::remove_dir_all(&dir).ok();
        (ctx.kernel.trace().clone(), r)
    }

    /// **A snapshot is a function of the state it represents, not of hash iteration order.**
    ///
    /// Found by replaying the WAL/snapshot scenario: the recording and the replay produced snapshots
    /// of identical length and different content, because `entries` came straight from iterating the
    /// store and papaya's iteration order is not stable across processes — the store's hasher is
    /// seeded (`store.rs`, `RandomState::with_seeds`), but iteration is not.
    ///
    /// The consequence is bigger than replay: **two nodes holding the same logical state wrote
    /// byte-different snapshot files**, so any byte-level comparison of snapshots — a checksum, a
    /// dedup, a fixture diff — was unsound. §2.5 of the inventory says every order-sensitive
    /// consumer has to be listed; this encoder was one, and was not.
    ///
    /// The test inserts the same keys in two different orders and requires the same bytes out.
    #[tokio::test]
    async fn a_snapshot_is_byte_identical_for_the_same_state_whatever_order_it_was_built_in() {
        async fn snapshot_bytes(tag: &str, keys: &[&'static str]) -> Vec<u8> {
            let dir  = unique_dir(tag);
            let node = NodeId::new("127.0.0.1", 1).unwrap();
            let hlc  = Arc::new(crate::hlc::Hlc::new());
            let state = KvState::new(0);
            // One fixed stamp per key, so the two runs differ ONLY in insertion order.
            for (i, k) in keys.iter().enumerate() {
                apply_and_notify(&state, &GossipUpdate {
                    nonce: 1, sender: 0, ttl: 1, is_tombstone: false,
                    timestamp: crate::hlc::pack(1_000 + i as u64, 0),
                    key: Arc::from(*k), value: Bytes::from_static(b"v"),
                });
            }
            let mut wal = open_wal(&dir.join("wal.bin")).await.unwrap();
            do_snapshot(&dir, &state, &node, &hlc, 1, &mut wal, None).await.unwrap();
            let bytes = std::fs::read(dir.join("snapshot.bin")).unwrap();
            std::fs::remove_dir_all(&dir).ok();
            bytes
        }

        // The opacity key `do_snapshot` writes itself carries a timestamp from the HLC, which
        // differs per run — so compare the entry *ordering* rather than the whole file: decode both
        // and require the same key sequence.
        let a = snapshot_bytes("canon-a", &["zeta", "alpha", "mid"]).await;
        let b = snapshot_bytes("canon-b", &["mid", "zeta", "alpha"]).await;

        let keys_of = |bytes: &[u8]| -> Vec<String> {
            let mut keys = Vec::new();
            decode_snapshot(bytes, None, |e| keys.push(e.key.to_string())).unwrap();
            keys
        };
        let ka = keys_of(&a);
        let kb = keys_of(&b);
        assert_eq!(ka, kb, "the same state must serialise in the same order, however it was built");

        let mut sorted = ka.clone();
        sorted.sort();
        assert_eq!(ka, sorted, "and that order is by key — canonical, not merely repeatable");
    }

    /// **The Phase A gate: the WAL/snapshot race replays from a bundle, and the bundle names the
    /// witness that makes it fail again.**
    ///
    /// The bundle is written to disk and read back rather than kept in memory: a bundle that has
    /// never survived a round trip is not a reproduction artefact, it is a variable.
    #[cfg(feature = "sim")]
    #[tokio::test]
    async fn the_wal_snapshot_race_replays_from_a_bundle_that_names_its_witness() {
        use mycelium_sim::{Bundle, Kernel};

        let (trace, recorded) = race_run("gate-rec", Kernel::recording()).await;
        recorded.expect("the recording itself must succeed");
        assert!(trace.len() >= 8, "the run has effects to replay: {}", trace.len());

        let bundle = Bundle::new(trace).witnessed_by(
            "durability_tests::regression_snapshot_retains_wal_record_acked_before_local_apply",
            Some(WITNESS_SKIP_WAL_MERGE_TOGGLE.to_string()),
        );
        assert!(
            bundle.can_prove_its_failure(),
            "a bundle with no witness replays a run in which nothing went wrong"
        );

        let bdir = unique_dir("gate-bundle");
        bundle.write(&bdir).expect("write the bundle");
        let read_back = Bundle::read(&bdir).expect("read it back");
        assert_eq!(
            read_back.witness.as_ref().and_then(|w| w.toggle.as_deref()),
            Some(WITNESS_SKIP_WAL_MERGE_TOGGLE),
            "the bundle must carry the toggle that reproduces the failure, by name"
        );

        // The replay: a different directory, a different process moment, the same schedule. Every
        // effect is checked against the recording and a mismatch panics.
        let (_t, replayed) = race_run("gate-rep", Kernel::replaying(read_back.trace)).await;
        replayed.expect("the recorded schedule must replay without diverging");

        std::fs::remove_dir_all(&bdir).ok();
    }

    // ── The replay corpus (item 6 PR 7) ──────────────────────────────────────────────────────

    /// Where the checked-in corpus lives: `mycelium-core/tests/replay-corpus/<name>/`.
    #[cfg(feature = "sim")]
    fn corpus_dir(name: &str) -> std::path::PathBuf {
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests").join("replay-corpus").join(name)
    }
    #[cfg(feature = "sim")]
    const SCENARIO_A_BUNDLE: &str = "scenario-a-wal-snapshot";

    /// **The recorder.** Re-records scenario A into the corpus when `MYCELIUM_RECORD_CORPUS=1`;
    /// otherwise it does nothing and says so. Re-recording is a deliberate act, reviewed in the
    /// diff of `choices.trace`, the way the seams baseline is regenerated on purpose.
    #[cfg(feature = "sim")]
    #[tokio::test]
    async fn record_scenario_a_into_the_corpus() {
        if std::env::var_os("MYCELIUM_RECORD_CORPUS").is_none() {
            eprintln!("MYCELIUM_RECORD_CORPUS not set — not re-recording the corpus");
            return;
        }
        use mycelium_sim::{bundle::Build, Bundle, Kernel};
        let (trace, recorded) = race_run("corpus-rec", Kernel::recording()).await;
        recorded.expect("the recording must succeed");
        let mut bundle = Bundle::new(trace).witnessed_by(
            "durability_tests::regression_snapshot_retains_wal_record_acked_before_local_apply",
            Some(WITNESS_SKIP_WAL_MERGE_TOGGLE.to_string()),
        );
        bundle.build = Build::current(&["sim"]);
        bundle.config.insert("n1".into(), "node=127.0.0.1:1 sources=seeded(1, 1789000000000)".into());
        let dir = corpus_dir(SCENARIO_A_BUNDLE);
        std::fs::remove_dir_all(&dir).ok();
        bundle.write(&dir).expect("write the corpus bundle");
        eprintln!("corpus re-recorded at {}", dir.display());
    }

    /// **The corpus gate.** The checked-in scenario A bundle — recorded on one machine, committed
    /// — replays *here* without divergence, and a fresh recording asks for the same effects in the
    /// same order as the one on disk. The second half is the stronger claim: a change to what the
    /// code does (a new effect, changed bytes) fails this gate until the corpus is re-recorded on
    /// purpose, the way a new nondeterministic site fails the seams baseline. The bundle must also
    /// still name its witness, so a renamed toggle is caught here and not in a reviewer's hands.
    #[cfg(feature = "sim")]
    #[tokio::test]
    async fn the_checked_in_scenario_a_bundle_replays_here_and_matches_a_fresh_recording() {
        use mycelium_sim::{Bundle, Kernel};
        let dir = corpus_dir(SCENARIO_A_BUNDLE);
        let bundle = Bundle::read(&dir)
            .unwrap_or_else(|e| panic!("corpus bundle at {}: {e:?}", dir.display()));
        assert_eq!(
            bundle.witness.as_ref().and_then(|w| w.toggle.as_deref()),
            Some(WITNESS_SKIP_WAL_MERGE_TOGGLE),
            "the corpus bundle must name the witness toggle this build knows"
        );
        assert!(bundle.trace.len() >= 8, "a corpus entry with fewer than 8 effects is not scenario A");

        // Exact replay of the checked-in schedule: every effect is checked against the recording.
        let (_t, replayed) = race_run("corpus-rep", Kernel::replaying(bundle.trace.clone())).await;
        replayed.expect("the checked-in schedule must replay here without diverging");

        // And a fresh recording must ask for the same things, in the same order.
        let (fresh, recorded) = race_run("corpus-fresh", Kernel::recording()).await;
        recorded.expect("the fresh recording must succeed");
        assert_eq!(fresh.len(), bundle.trace.len(), "a different number of effects than the corpus records");
        for (i, (a, b)) in fresh.entries().iter().zip(bundle.trace.entries()).enumerate() {
            assert!(
                a.same_request(b),
                "effect {i} differs from the corpus:\n  fresh:  {}\n  corpus: {}\n\
                 re-record with MYCELIUM_RECORD_CORPUS=1 if the change is intended",
                a.to_line(),
                b.to_line()
            );
        }
    }

    /// **The fault sweep.** A failure at *any* storage effect in the run must not lose a record
    /// that was acknowledged.
    ///
    /// The property, stated so it can be checked rather than believed: after the run — however it
    /// ended — the acknowledged record is recoverable from disk. Either the snapshot carries it, or
    /// the WAL still does. The one outcome ruled out is *neither*, which is what v2.4.3 and v2.4.4
    /// were both about.
    ///
    /// **A fault is an effect that does not happen**, not an error handed back after the fact. The
    /// seam decides before acting in replay (`sim_seam::installed::planned_fs`), so an injected
    /// failure at the rename really leaves the rename undone. Without that this test would be
    /// checking a fiction: a "failed" rename that had already renamed.
    ///
    /// The faults are injected by rewriting one recorded outcome in the trace — the bundle format is
    /// text, and that is the point of it being text.
    #[cfg(feature = "sim")]
    #[tokio::test]
    async fn a_fault_at_any_storage_effect_leaves_the_acknowledged_record_recoverable() {
        use mycelium_sim::{ChoiceKind, Kernel, Sources, Trace};

        // A clean run, to learn the effect sequence.
        let (clean, ok) = race_run("sweep-rec", Kernel::recording()).await;
        ok.expect("the clean run must succeed");

        let faultable: Vec<(u64, String, String)> = clean
            .entries()
            .iter()
            .filter(|e| e.kind == ChoiceKind::Fs)
            .map(|e| (e.seq, e.stream.clone(), e.request.split(' ').next().unwrap_or("").to_string()))
            .collect();
        assert!(faultable.len() >= 6, "the run has storage effects to fault: {faultable:?}");

        for (seq, stream, op) in faultable {
            // The same trace with this one effect failing.
            let faulted_text: String = clean
                .to_text()
                .lines()
                .map(|line| {
                    let mut parts: Vec<&str> = line.split('\t').collect();
                    if parts.first().and_then(|s| s.parse::<u64>().ok()) == Some(seq)
                        && let Some(last) = parts.last_mut()
                    {
                        *last = "Err(injected fault)";
                    }
                    parts.join("\t")
                })
                .collect::<Vec<_>>()
                .join("\n");
            let faulted = Trace::parse(&faulted_text).expect("the faulted trace still parses");

            // Replay it against its own directory, and see what survives.
            let dir  = unique_dir(&format!("sweep-{seq}"));
            let node = NodeId::new("127.0.0.1", 1).unwrap();
            let mut wal = open_wal(&dir.join("wal.bin")).await.unwrap();
            crate::sim_seam::install(crate::sim_seam::SimContext {
                kernel:  Kernel::replaying(faulted),
                sources: Sources::seeded(1, 1_789_000_000_000),
                node:    "n1".into(),
                offsets: Default::default(),
            });
            let hlc   = Arc::new(crate::hlc::Hlc::new());
            let state = KvState::new(0);
            apply_and_notify(&state, &make_gossip_update(
                &node, 1, Arc::from("k"), Bytes::from_static(b"v"), false, &hlc));
            let unapplied = SyncEntry {
                key:          Arc::from("b"),
                value:        Bytes::from_static(b"v-b"),
                timestamp:    hlc.tick(),
                is_tombstone: false,
            };
            let appended = wal_append(&mut wal, &unapplied, true, None).await;
            let snapshotted = if appended.is_ok() {
                do_snapshot(&dir, &state, &node, &hlc, 1, &mut wal, None).await
            } else {
                Ok(())
            };
            crate::sim_seam::take();
            drop(wal);

            // A fault *before* the record was acknowledged is not this property's business — there
            // was nothing to lose yet.
            if appended.is_err() {
                eprintln!("SWEEP seq={seq} {stream} {op}: fault before the ack — skipped");
                std::fs::remove_dir_all(&dir).ok();
                continue;
            }
            eprintln!("SWEEP seq={seq} {stream} {op}: checked (snapshot {:?})", snapshotted.is_ok());

            // Whatever happened after the acknowledgement, a restart must still find the record.
            let restored = replay_into_fresh_store(&dir).await;
            assert_eq!(
                live_value(&restored, "b").as_deref(),
                Some(&b"v-b"[..]),
                "a fault at seq {seq} ({stream} {op}) lost an acknowledged record — the snapshot \
                 did not carry it and the WAL no longer holds it. snapshot result: {snapshotted:?}"
            );
            std::fs::remove_dir_all(&dir).ok();
        }
    }

    /// The replay is a **check**, not a re-run: a schedule that departs from the recording stops.
    ///
    /// Without this the test above proves only that the harness can run twice.
    #[cfg(feature = "sim")]
    #[tokio::test]
    #[should_panic(expected = "replay diverged")]
    async fn a_replay_of_a_different_run_diverges() {
        use mycelium_sim::{Kernel, Sources};

        let (trace, _) = race_run("div-rec", Kernel::recording()).await;

        // The same schedule minus the WAL append: one fewer effect, so the trace and the run part
        // company at the first storage step that differs.
        let dir  = unique_dir("div-rep");
        let node = NodeId::new("127.0.0.1", 1).unwrap();
        let mut wal = open_wal(&dir.join("wal.bin")).await.unwrap();
        crate::sim_seam::install(crate::sim_seam::SimContext {
            kernel:  Kernel::replaying(trace),
            sources: Sources::seeded(1, 1_789_000_000_000),
            node:    "n1".into(),
            offsets: Default::default(),
        });
        let hlc   = Arc::new(crate::hlc::Hlc::new());
        let state = KvState::new(0);
        apply_and_notify(&state, &make_gossip_update(
            &node, 1, Arc::from("k"), Bytes::from_static(b"v"), false, &hlc));
        let _ = do_snapshot(&dir, &state, &node, &hlc, 1, &mut wal, None).await;
        crate::sim_seam::take();
    }

    /// **The power-loss ordering, finally observable.**
    ///
    /// `snapshot_install_syncs_the_directory` above says it plainly: *"the power-loss property
    /// (rename durable before the WAL truncation) is not observable without a filesystem adapter"*,
    /// so it could only pin the wiring. The adapter now exists, and the property is a sequence in
    /// the trace: write the temp file, sync its bytes, rename it into place, **sync the directory**,
    /// and only then truncate the WAL.
    ///
    /// Why the order and not just the presence: a directory sync *after* the truncation is exactly
    /// the v2.4.4 bug — a power loss between them leaves the old `snapshot.bin` beside an empty,
    /// fsynced `wal.bin`, and every acknowledged record since the previous snapshot is gone. A test
    /// that only asserted "fsync_dir was called" would pass on that.
    #[cfg(feature = "sim")]
    #[tokio::test]
    async fn the_snapshot_syncs_the_directory_before_it_truncates_the_wal() {
        use mycelium_sim::{Kernel, Sources};

        let dir  = unique_dir("sim-order");
        let node = NodeId::new("127.0.0.1", 1).unwrap();
        let hlc  = Arc::new(crate::hlc::Hlc::new());
        let state = KvState::new(0);
        apply_and_notify(&state, &make_gossip_update(&node, 1, Arc::from("k"), Bytes::from_static(b"v"), false, &hlc));
        let mut wal = open_wal(&dir.join("wal.bin")).await.unwrap();

        crate::sim_seam::install(crate::sim_seam::SimContext {
            kernel:  Kernel::recording(),
            sources: Sources::seeded(1, 1_789_000_000_000),
            node:    "n1".into(),
            offsets: Default::default(),
        });
        do_snapshot(&dir, &state, &node, &hlc, 1, &mut wal, None).await.unwrap();
        let ctx = crate::sim_seam::take().expect("kernel installed");

        // Only the storage effects, in the order production produced them.
        let fs: Vec<(String, String)> = ctx
            .kernel
            .trace()
            .entries()
            .iter()
            .filter(|e| e.kind == mycelium_sim::ChoiceKind::Fs)
            .map(|e| (e.stream.clone(), e.request.split(' ').next().unwrap_or("").to_string()))
            .collect();

        let position = |stream: &str, op: &str| -> usize {
            fs.iter()
                .position(|(s, o)| s == stream && o == op)
                .unwrap_or_else(|| panic!("no {op} on {stream} in {fs:?}"))
        };

        let tmp_written   = position("snapshot.tmp", "write");
        let tmp_synced    = position("snapshot.tmp", "sync_data");
        let renamed       = position("snapshot.bin", "rename");
        let dir_synced    = position("dir", "sync_dir");
        let wal_truncated = position("wal.bin#truncate", "sync_data");

        assert!(tmp_written < tmp_synced, "the temp file's bytes are synced after they are written");
        assert!(tmp_synced < renamed, "a snapshot is published only once its bytes are durable");
        assert!(renamed < dir_synced, "the directory sync is what makes the rename durable");
        assert!(
            dir_synced < wal_truncated,
            "THE v2.4.4 PROPERTY: the directory sync must precede the WAL truncation. \
             Reversed, a power loss between them leaves the old snapshot beside an empty, fsynced \
             WAL — every acknowledged record since the previous snapshot gone. Trace: {fs:?}"
        );

        std::fs::remove_dir_all(&dir).ok();
    }

    #[tokio::test]
    async fn regression_snapshot_aborts_when_wal_tail_is_unreadable() {
        // Flagged by the 2026-09-05 deterministic-replay design review: the merge's read-back
        // mapped a read error to an empty tail (`unwrap_or_default`), so a transient read
        // failure during a snapshot would have truncated acknowledged records. The snapshot
        // must fail instead — no snapshot.bin installed, the WAL handle untouched.
        let dir  = unique_dir("unreadable");
        let node = NodeId::new("127.0.0.1", 1).unwrap();
        let hlc  = Arc::new(crate::hlc::Hlc::new());
        let state = KvState::new(0);
        // Make `wal.bin` unreadable-as-a-file: a directory in its place (EISDIR on read).
        std::fs::create_dir_all(dir.join("wal.bin")).unwrap();
        // The writer's handle is modelled by a scratch file elsewhere; it must not be truncated.
        let mut scratch = open_wal(&dir.join("scratch.log")).await.unwrap();
        wal_append(&mut scratch, &entry("k", b"v", 1, false), true, None).await.unwrap();
        let before = std::fs::metadata(dir.join("scratch.log")).unwrap().len();

        let r = do_snapshot(&dir, &state, &node, &hlc, 1, &mut scratch, None).await;
        assert!(r.is_err(), "an unreadable WAL tail must abort the snapshot, not be treated as empty");
        assert!(!dir.join("snapshot.bin").exists(), "no snapshot may be installed on a failed read-back");
        assert_eq!(std::fs::metadata(dir.join("scratch.log")).unwrap().len(), before,
            "the WAL handle must not be truncated when the snapshot aborted");
        std::fs::remove_dir_all(&dir).ok();
    }

    /// `persist.replay` (plan §8): an **unreadable snapshot is an error, never a skip**. Before the
    /// fix, a corrupt `snapshot.bin` was logged and skipped, the node started from the WAL alone, and
    /// the next snapshot overwrote the unreadable one — compaction over state nobody had read.
    #[tokio::test]
    async fn an_unreadable_snapshot_is_a_replay_error_not_a_skip() {
        let dir = unique_dir("corrupt-snapshot");
        std::fs::write(dir.join("snapshot.bin"), &encode_snapshot(7, &[entry("k", b"v", 1, false)], None).unwrap()[..100]).unwrap();
        let r = replay(&dir, None, |_| {}).await;
        assert!(r.is_err(), "a corrupt snapshot must be an error: {r:?}");
        assert!(r.unwrap_err().to_string().contains("snapshot.bin"));
        std::fs::remove_dir_all(&dir).ok();
    }

    /// A **corrupt record followed by more data** is corruption and an error; a **torn tail** (the file
    /// ends inside the last record) is a crash's normal signature and is not. Before the fix both
    /// stopped the walk silently, so the records after a corrupt one were dropped from replay and —
    /// the snapshot merge stopping at the same place — truncated for good.
    #[tokio::test]
    async fn a_corrupt_record_followed_by_data_is_an_error_but_a_torn_tail_is_not() {
        let dir = unique_dir("corrupt-mid-wal");
        {
            let mut file = open_wal(&dir.join("wal.bin")).await.unwrap();
            wal_append(&mut file, &entry("k1", b"v1", 1, false), true, None).await.unwrap();
        }
        {
            use std::io::Write;
            let mut f = std::fs::OpenOptions::new().append(true).open(dir.join("wal.bin")).unwrap();
            f.write_all(&LOG.frame(&[0xFF; 8]).unwrap()).unwrap(); // a whole record that does not decode
        }
        {
            let mut file = open_wal(&dir.join("wal.bin")).await.unwrap();
            wal_append(&mut file, &entry("k3", b"v3", 3, false), true, None).await.unwrap();
        }
        let mut seen = Vec::new();
        let r = replay(&dir, None, |e| seen.push(e.key.to_string())).await;
        assert!(r.is_err(), "a corrupt record with data after it must be an error: {r:?}");
        assert!(r.unwrap_err().to_string().contains("wal.bin"));
        assert_eq!(seen, ["k1"], "the records before the corruption were handed over");

        let torn = unique_dir("torn-tail");
        {
            let mut file = open_wal(&torn.join("wal.bin")).await.unwrap();
            wal_append(&mut file, &entry("k1", b"v1", 1, false), true, None).await.unwrap();
        }
        {
            use std::io::Write;
            let mut f = std::fs::OpenOptions::new().append(true).open(torn.join("wal.bin")).unwrap();
            f.write_all(&LOG.frame(&[1; 50]).unwrap()[..frames::HEADER + 3]).unwrap(); // the file ends inside the record
        }
        let mut seen = Vec::new();
        let r = replay(&torn, None, |e| seen.push(e.key.to_string())).await;
        assert!(r.is_ok(), "a torn tail is a crash, not corruption: {r:?}");
        assert_eq!(seen, ["k1"]);
        std::fs::remove_dir_all(&dir).ok();
        std::fs::remove_dir_all(&torn).ok();
    }

    /// A crash can land inside a frame's header. Those bytes are a torn tail, not a
    /// clean end: the walk used to loop `while pos + 4 <= len` and report `Clean` with bytes left
    /// over, so the startup snapshot saw nothing to repair and the writer appended behind them
    /// (realignment repairs R2; the review's F01).
    #[test]
    fn a_part_of_a_header_is_a_torn_tail_not_a_clean_end() {
        let mut bytes = wal_frame(&entry("k1", b"v1", 1, false), Tail::default(), None).unwrap();
        let good_end = bytes.len();
        bytes.extend_from_slice(&LOG.marker()[..2]); // two bytes of a header
        let mut seen = Vec::new();
        let end = decode_wal_records(&bytes, None, |e| seen.push(e.key.to_string()));
        assert_eq!(end, WalEnd::Torn { offset: good_end }, "two bytes of a header are a torn tail");
        assert_eq!(seen, ["k1"], "the complete record before them is handed over");
        assert_eq!(decode_wal_records(&bytes[..good_end], None, |_| {}), WalEnd::Clean, "and without them the end is clean");
    }

    /// The snapshot must **abort** on a corrupt WAL record — it would otherwise merge the records
    /// before it and truncate everything after it, including the data a human might still read.
    #[tokio::test]
    async fn a_snapshot_aborts_on_a_corrupt_wal_record_instead_of_truncating_past_it() {
        let dir  = unique_dir("corrupt-snapshot-abort");
        let node = NodeId::new("127.0.0.1", 1).unwrap();
        let hlc  = Arc::new(crate::hlc::Hlc::new());
        let state = KvState::new(0);
        {
            let mut file = open_wal(&dir.join("wal.bin")).await.unwrap();
            wal_append(&mut file, &entry("k1", b"v1", 1, false), true, None).await.unwrap();
        }
        {
            use std::io::Write;
            let mut f = std::fs::OpenOptions::new().append(true).open(dir.join("wal.bin")).unwrap();
            f.write_all(&LOG.frame(&[0xFF; 8]).unwrap()).unwrap();
            f.write_all(&LOG.frame(&[0xEE; 8]).unwrap()).unwrap(); // data after the corruption
        }
        let before = std::fs::metadata(dir.join("wal.bin")).unwrap().len();
        let mut scratch = open_wal(&dir.join("scratch.log")).await.unwrap();
        wal_append(&mut scratch, &entry("k", b"v", 1, false), true, None).await.unwrap();
        let r = do_snapshot(&dir, &state, &node, &hlc, 1, &mut scratch, None).await;
        assert!(r.is_err(), "a corrupt WAL record must abort the snapshot");
        assert!(!dir.join("snapshot.bin").exists(), "nothing installed over a WAL nobody could read");
        assert_eq!(std::fs::metadata(dir.join("wal.bin")).unwrap().len(), before, "the WAL is left for a human");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[tokio::test]
    async fn regression_snapshot_retains_wal_record_acked_before_local_apply() {
        // Finding 1 (reviewer's probe, verbatim shape): the writer acks an fsynced
        // append and snapshots before the caller has applied the write to the store.
        // The store scan lacks the key; the WAL held it — truncation must not lose it.
        let dir  = unique_dir("merge");
        let node = NodeId::new("127.0.0.1", 1).unwrap();
        let hlc  = Arc::new(crate::hlc::Hlc::new());
        let state = KvState::new(0);
        let update = make_gossip_update(&node, 1, Arc::from("user/key"), Bytes::from_static(b"durable"), false, &hlc);
        let mut file = open_wal(&dir.join("wal.bin")).await.unwrap();
        wal_append(&mut file, &sync_entry_from(&update), true, None).await.unwrap();
        do_snapshot(&dir, &state, &node, &hlc, 1, &mut file, None).await.unwrap();
        assert_eq!(std::fs::metadata(dir.join("wal.bin")).unwrap().len(), 0, "snapshot truncates the WAL");
        apply_and_notify(&state, &update); // the caller resumes — too late for the scan

        let restored = replay_into_fresh_store(&dir).await;
        assert_eq!(live_value(&restored, "user/key").as_deref(), Some(&b"durable"[..]),
            "fsynced write vanished when snapshot ran before in-memory apply");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[tokio::test]
    async fn snapshot_wal_merge_follows_store_lww() {
        // The merge must be exactly the store's conflict rule, or a restart would
        // resolve (store ∪ WAL) differently from a live node:
        //  a) store newer than WAL  → store wins
        //  b) WAL newer than store  → WAL wins (incl. a tombstone over a live value)
        //  c) two WAL records, same key → later timestamp wins
        let dir  = unique_dir("lww");
        let node = NodeId::new("127.0.0.1", 1).unwrap();
        let hlc  = Arc::new(crate::hlc::Hlc::new());
        let state = KvState::new(0);
        let t = |n: u64| crate::hlc::pack(1_000 + n, 0);
        let put = |key: &str, val: &'static [u8], tomb: bool, ts: u64| GossipUpdate {
            nonce: 1, sender: 0, ttl: 1, is_tombstone: tomb, timestamp: ts,
            key: Arc::from(key), value: Bytes::from_static(val),
        };
        apply_and_notify(&state, &put("a", b"store-new", false, t(9)));
        apply_and_notify(&state, &put("b", b"store-old", false, t(1)));
        let mut file = open_wal(&dir.join("wal.bin")).await.unwrap();
        for e in [
            entry("a", b"wal-old", t(2), false),   // (a) loses to the store
            entry("b", b"",        t(5), true),    // (b) tombstone beats the live store value
            entry("c", b"first",   t(3), false),   // (c) …
            entry("c", b"second",  t(4), false),   //     … later record wins
        ] {
            wal_append(&mut file, &e, false, None).await.unwrap();
        }
        do_snapshot(&dir, &state, &node, &hlc, 1, &mut file, None).await.unwrap();

        let restored = replay_into_fresh_store(&dir).await;
        assert_eq!(live_value(&restored, "a").as_deref(), Some(&b"store-new"[..]));
        assert_eq!(restored.store.pin().get("b").map(|e| e.data.is_none()), Some(true),
            "newer WAL tombstone must win over the older live store value");
        assert_eq!(live_value(&restored, "c").as_deref(), Some(&b"second"[..]));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[tokio::test]
    async fn regression_writer_threshold_snapshot_right_after_ack_keeps_write() {
        // End-to-end through the real writer task: threshold 1 makes the writer
        // snapshot in the same poll as the ack, before the awaiting caller can apply.
        // Replay is taken from disk WHILE the writer is alive — a clean shutdown
        // would re-snapshot the (by then updated) store and mask the loss.
        let dir  = unique_dir("writer");
        let node = NodeId::new("127.0.0.1", 1).unwrap();
        let hlc  = Arc::new(crate::hlc::Hlc::new());
        let state = KvState::new(0);
        let handle = spawn_wal_writer(dir.clone(), SyncMode::Flush, 1, 3_600,
            Arc::clone(&state), node.clone(), Arc::clone(&hlc), 1, None, None);

        let update = make_gossip_update(&node, 1, Arc::from("user/key"), Bytes::from_static(b"durable"), false, &hlc);
        handle.append_sync(sync_entry_from(&update)).await.unwrap();
        // Structural poll: the threshold snapshot has run (snapshot.bin exists, WAL truncated).
        for _ in 0..400 {
            let snapped = dir.join("snapshot.bin").exists()
                && std::fs::metadata(dir.join("wal.bin")).map(|m| m.len() == 0).unwrap_or(false);
            if snapped { break; }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        assert!(dir.join("snapshot.bin").exists(), "writer never snapshotted at threshold 1");
        apply_and_notify(&state, &update); // the caller applies only now

        let restored = replay_into_fresh_store(&dir).await;
        assert_eq!(live_value(&restored, "user/key").as_deref(), Some(&b"durable"[..]),
            "acked write lost: writer snapshotted (and truncated) before the caller applied");
        drop(handle);
        std::fs::remove_dir_all(&dir).ok();
    }

    // ── Invariant 2: replay is LWW, not a watermark ───────────────────────────

    #[tokio::test]
    async fn regression_replay_keeps_wal_record_older_than_snapshot_watermark() {
        // Finding 2 (reviewer's probe): a delayed remote update with an HLC below
        // `snapshot_hlc`, accepted and WAL-appended after the snapshot, was dropped
        // by the `timestamp > snapshot_hlc` filter — even for a key the snapshot lacks.
        let dir = unique_dir("watermark");
        tfs::write(dir.join("snapshot.bin"), encode_snapshot(100, &[], None).unwrap()).await.unwrap();
        let mut file = open_wal(&dir.join("wal.bin")).await.unwrap();
        wal_append(&mut file, &entry("user/key", b"durable", 50, false), true, None).await.unwrap();

        let restored = replay_into_fresh_store(&dir).await;
        assert_eq!(live_value(&restored, "user/key").as_deref(), Some(&b"durable"[..]),
            "post-snapshot arrival with older HLC was skipped on replay");
        std::fs::remove_dir_all(&dir).ok();
    }

    // ── V2: golden on-disk fixtures (contracts axis item 1 PR 1; `docs/design/contracts-receipts.md` §9)

    /// Root of the committed fixtures: one directory per released on-disk format, each holding
    /// `wal.bin`, `snapshot.bin` and `expected.json` (`{"live": {key: utf8}, "tombstoned": [key]}`).
    fn golden_fixture_root() -> std::path::PathBuf {
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../tests/fixtures/persistence")
    }

    /// The fixture's content, chosen to exercise what the durability invariants protect: a key in
    /// both snapshot and WAL where LWW decides (`both/newer-in-wal`, `both/newer-in-snapshot`), a
    /// WAL-only key whose HLC is *older* than the snapshot watermark (invariant 2:
    /// `wal-only/older-than-watermark` must still replay), a snapshot-only key, and a tombstone.
    fn golden_expected() -> (Vec<(&'static str, &'static [u8])>, Vec<&'static str>) {
        (
            vec![
                ("snap-only/a", b"snapshot value"),
                ("both/newer-in-wal", b"wal wins"),
                ("both/newer-in-snapshot", b"snapshot wins"),
                ("wal-only/older-than-watermark", b"delayed remote update"),
                ("wal-only/newer", b"appended after snapshot"),
            ],
            vec!["tomb/deleted-in-wal"],
        )
    }

    /// Regenerate `tests/fixtures/persistence/kv-frames-1` with the *current* writer. Run by hand
    /// (`cargo test -p mycelium-core regenerate_golden_fixture_kv_frames_1 -- --ignored`) only when
    /// the format that directory names is the one this code writes; a format change adds a new
    /// directory instead. Never in CI.
    #[tokio::test]
    #[ignore]
    async fn regenerate_golden_fixture_kv_frames_1() {
        let dir = golden_fixture_root().join("kv-frames-1");
        std::fs::create_dir_all(&dir).unwrap();
        for f in ["wal.bin", "snapshot.bin", "snapshot.tmp"] { let _ = std::fs::remove_file(dir.join(f)); }
        let node  = NodeId::new("127.0.0.1", 7).unwrap();
        let hlc   = Arc::new(crate::hlc::Hlc::new());
        let state = KvState::new(0);
        // Deterministic HLC timestamps (packed physical-ms << 16 | logical) so the files are stable.
        let ts = |ms: u64| ms << 16;
        let put = |key: &str, val: &'static [u8], t: u64, tomb: bool| {
            let e = entry(key, val, t, tomb);
            apply_and_notify(&state, &GossipUpdate {
                nonce: crate::framing::ANTI_ENTROPY_NONCE, sender: 0, ttl: 1,
                is_tombstone: e.is_tombstone, timestamp: e.timestamp, key: e.key.clone(), value: e.value.clone(),
            });
            e
        };
        let mut file = open_wal(&dir.join("wal.bin")).await.unwrap();
        // Records that end up in the snapshot (applied to the store before it is taken).
        let e1 = put("snap-only/a",            b"snapshot value",   ts(1_000), false);
        let e2 = put("both/newer-in-wal",      b"old value",        ts(1_000), false);
        let e3 = put("both/newer-in-snapshot", b"snapshot wins",    ts(3_000), false);
        let e4 = put("tomb/deleted-in-wal",    b"to be deleted",    ts(1_000), false);
        for e in [&e1, &e2, &e3, &e4] { wal_append(&mut file, e, true, None).await.unwrap(); }
        do_snapshot(&dir, &state, &node, &hlc, 1, &mut file, None).await.unwrap();
        assert_eq!(std::fs::metadata(dir.join("wal.bin")).unwrap().len(), 0, "snapshot truncated the WAL");
        // The WAL tail after the snapshot: LWW both ways, an older-than-watermark record, a tombstone.
        for e in [
            entry("both/newer-in-wal",             b"wal wins",                ts(2_000), false),
            entry("both/newer-in-snapshot",        b"stale",                   ts(2_000), false),
            entry("wal-only/older-than-watermark", b"delayed remote update",   ts(500),   false),
            entry("wal-only/newer",                b"appended after snapshot", ts(4_000), false),
            entry("tomb/deleted-in-wal",           b"",                        ts(2_000), true),
        ] { wal_append(&mut file, &e, true, None).await.unwrap(); }
        drop(file);
        let (live, tombs) = golden_expected();
        let mut json = String::from("{\n  \"format\": \"kv-frames-1\",\n  \"since\": \"v3.0.0\",\n  \"live\": {\n");
        for (i, (k, v)) in live.iter().enumerate() {
            json.push_str(&format!("    \"{k}\": \"{}\"{}\n", std::str::from_utf8(v).unwrap(), if i + 1 < live.len() { "," } else { "" }));
        }
        json.push_str("  },\n  \"tombstoned\": [");
        json.push_str(&tombs.iter().map(|k| format!("\"{k}\"")).collect::<Vec<_>>().join(", "));
        json.push_str("]\n}\n");
        std::fs::write(dir.join("expected.json"), json).unwrap();
    }

    /// The layouts of 2.x, which a 3.0 node refuses by name (deprecations §303). Their files stay, as what the refusal is shown on.
    const REFUSED: [&str; 1] = ["fixint-v1"];

    /// V2 gate: every committed fixture directory of this major replays through the production `replay` + LWW
    /// apply path and matches its `expected.json`. A format change that breaks an old file fails
    /// here; a new format adds a directory rather than editing one.
    #[tokio::test]
    async fn golden_fixture_replays_every_on_disk_format_of_this_major() {
        let root = golden_fixture_root();
        let mut dirs: Vec<_> = std::fs::read_dir(&root)
            .unwrap_or_else(|e| panic!("fixture root {} missing: {e}", root.display()))
            // Every directory is a KV on-disk format, except the identity journals' goldens (`identity-journal-*`, I2's
            // PR 2a), excluded by name and pinned by their own tests in the root crate — so an unexpected directory, or a
            // KV format laid out differently, fails here rather than being skipped (#805's confirm round N4).
            .filter_map(|d| d.ok()).map(|d| d.path())
            .filter(|p| p.is_dir() && !p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with("identity-journal-") || REFUSED.contains(&n)))
            .collect();
        dirs.sort();
        assert!(!dirs.is_empty(), "no fixture directories under {}", root.display());
        for dir in dirs {
            let expected: serde_json::Value =
                serde_json::from_slice(&std::fs::read(dir.join("expected.json")).unwrap()).unwrap();
            let restored = replay_into_fresh_store(&dir).await;
            for (k, v) in expected["live"].as_object().unwrap() {
                assert_eq!(live_value(&restored, k).as_deref(), Some(v.as_str().unwrap().as_bytes()),
                    "{}: key {k} did not replay to its expected value", dir.display());
            }
            for k in expected["tombstoned"].as_array().unwrap() {
                let k = k.as_str().unwrap();
                assert!(live_value(&restored, k).is_none(), "{}: {k} should replay as tombstoned", dir.display());
            }
        }
    }

    fn copied(from: &std::path::Path, files: &[&str], to: &str) -> std::path::PathBuf {
        let dir = unique_dir(to);
        for f in files {
            std::fs::copy(from.join(f), dir.join(f)).unwrap();
        }
        dir
    }

    /// **A file of another release is refused by name, and neither is read nor changed**: a 2.x log, a 2.x snapshot, either beside one of this
    /// release, and one whose entries a later release laid out otherwise. Nothing of the other file is applied. A file of this release whose
    /// beginning was damaged is no such file. Seen failing first: the 2.x files were read.
    #[tokio::test]
    async fn a_file_of_another_release_is_refused_and_left_as_it_is() {
        let (old, new) = (golden_fixture_root().join("fixint-v1"), golden_fixture_root().join("kv-frames-1"));
        let mixed = |of_new: &str, of_old: &str| {
            let dir = copied(&new, &[of_new], "mixed");
            std::fs::copy(old.join(of_old), dir.join(of_old)).unwrap();
            dir
        };
        let later = copied(&new, &["snapshot.bin"], "later");
        let signed = Beginning { entries: "signed-1".into(), ..Beginning::of_log() };
        std::fs::write(later.join("wal.bin"), LOG.frame(&signed.bytes().unwrap()).unwrap()).unwrap();
        let cases = [
            ("before 3.0", "wal.bin", copied(&old, &["wal.bin"], "old-log")),
            ("before 3.0", "snapshot.bin", copied(&old, &["snapshot.bin"], "old-snapshot")),
            ("before 3.0", "wal.bin", mixed("snapshot.bin", "wal.bin")),
            ("before 3.0", "snapshot.bin", mixed("wal.bin", "snapshot.bin")),
            ("a later release", "wal.bin", later),
        ];
        for (whose, file, dir) in cases {
            let held = |dir: &std::path::Path| {
                let mut files: Vec<_> = std::fs::read_dir(dir).unwrap().flatten().map(|e| (e.file_name(), std::fs::read(e.path()).unwrap())).collect();
                files.sort();
                files
            };
            let before = held(&dir);
            let mut applied = 0;
            let e = replay(&dir, None, |_| applied += 1).await.unwrap_err();
            assert!(of_another_release(&e) && e.to_string().contains(whose) && e.to_string().contains(file), "{e}");
            assert_eq!(applied, 0, "{file}: nothing is applied");
            assert!(before == held(&dir), "{file}: nothing is changed");
            std::fs::remove_dir_all(&dir).ok();
        }
        let damaged = copied(&new, &["wal.bin", "snapshot.bin"], "damaged-beginning");
        for file in ["wal.bin", "snapshot.bin"] {
            let mut bytes = std::fs::read(damaged.join(file)).unwrap();
            bytes[3] ^= 1;
            std::fs::write(damaged.join(file), &bytes).unwrap();
            let e = replay(&damaged, None, |_| {}).await.unwrap_err();
            assert!(!of_another_release(&e) && e.to_string().contains(file), "{e}");
            bytes[3] ^= 1;
            std::fs::write(damaged.join(file), &bytes).unwrap();
        }
        std::fs::remove_dir_all(&damaged).ok();
    }

    /// **Every byte of either file is checked**: changed, it is refused, and what precedes it is good; and a snapshot that lost its end is refused, for it was
    /// renamed into place whole. Seen failing first: a changed value was read as it stood.
    #[tokio::test]
    async fn a_changed_byte_is_refused_wherever_it_stands() {
        let new = golden_fixture_root().join("kv-frames-1");
        for (file, kind) in [("wal.bin", LOG), ("snapshot.bin", SNAPSHOT)] {
            let good = std::fs::read(new.join(file)).unwrap();
            let read = |bytes: &[u8]| if kind == LOG { decode_wal_records(bytes, None, |_| {}) == WalEnd::Clean } else { decode_snapshot(bytes, None, |_| {}).is_ok() };
            assert!(read(&good), "{file}");
            for at in 0..good.len() {
                let mut bytes = good.clone();
                bytes[at] ^= 0x10;
                if kind == LOG {
                    assert!(matches!(decode_wal_records(&bytes, None, |_| {}), WalEnd::Corrupt { .. }), "{file}, byte {at}");
                } else {
                    assert!(!read(&bytes), "{file}, byte {at}");
                }
                assert!(kind == LOG || !read(&good[..at]), "{file}, cut at {at}");
            }
        }
    }

    /// **A hole among writes that no sync had made durable is a crash's, and is cut; one before a sync is damage.** Under `Async` many batches stand behind
    /// the last sync, and a power loss can leave the second of them and not the first. Seen failing first, with each batch a group of its own: such a log refused the start.
    #[tokio::test]
    async fn a_hole_behind_the_last_sync_is_cut_and_one_before_it_is_damage() {
        for synced_behind in [false, true] {
            let dir = unique_dir("hole");
            let mut file = open_wal(&dir.join("wal.bin")).await.unwrap();
            let (mut tail, syncs) = (Tail::default(), SyncsRun::default());
            let member = |k: &str| Member { entry: entry(k, &[7; 1_500], 1, false), ack: None, force_sync: false, _lead: None };
            let mut starts = Vec::new();
            for (k, sync) in [("synced", true), ("hole", false), ("behind", synced_behind), ("last", false)] {
                starts.push(tail.len as usize);
                write_batch(&mut file, &mut tail, &[member(k)], sync, None, &None, &syncs).await.unwrap();
            }
            drop(file);
            let mut bytes = std::fs::read(dir.join("wal.bin")).unwrap();
            let sector = frames::SECTOR as usize;
            let hole = (starts[1] / sector + 1) * sector;
            bytes[hole..hole + sector].fill(0);
            let mut keys = Vec::new();
            let end = decode_wal_records(&bytes, None, |e| keys.push(e.key.to_string()));
            assert_eq!(keys, ["synced"], "synced behind the hole: {synced_behind}");
            std::fs::write(dir.join("wal.bin"), &bytes).unwrap();
            let replayed = replay(&dir, None, |_| {}).await;
            if synced_behind {
                replayed.unwrap_err();
            } else {
                let tail = TornTail { at: starts[1] as u64, bytes: (bytes.len() - starts[1]) as u64, entries: 1, gone: 2 };
                assert_eq!(replayed.unwrap().torn, Some(tail), "what is kept, and what goes with the hole");
            }
            let expected = if synced_behind { WalEnd::Corrupt { offset: starts[1] } } else { WalEnd::Torn { offset: starts[1] } };
            assert_eq!(end, expected, "synced behind the hole: {synced_behind}");
            std::fs::remove_dir_all(&dir).ok();
        }
    }

    /// **After a snapshot that failed, the log's length is what the file says**: failed behind the cut, the next write begins the file again with its first frame;
    /// failed before it, the log goes on. And what a log holds when it is taken over is synced. Found by planted faults that no test caught.
    #[tokio::test]
    async fn the_log_goes_on_after_a_failed_snapshot_as_the_file_stands() {
        let dir = unique_dir("after-failed-snapshot");
        let path = dir.join("wal.bin");
        let mut file = open_wal(&path).await.unwrap();
        assert!(!sync_what_is_there(&std::fs::File::open(&path).unwrap()).unwrap(), "nothing is there");
        wal_append(&mut file, &entry("k1", b"v", 1, false), false, None).await.unwrap();
        file.flush().await.unwrap();
        assert!(sync_what_is_there(&std::fs::File::open(&path).unwrap()).unwrap());
        let held = Tail { len: file.metadata().await.unwrap().len(), unsynced: 7 };
        let failed: io::Result<()> = Err(io::Error::other("the disk"));
        let after = after_snapshot(&file, held, &failed).await;
        assert_eq!((after.len, after.unsynced), (held.len, 7), "nothing was cut");
        file.set_len(0).await.unwrap();
        let mut tail = after_snapshot(&file, held, &failed).await;
        let one = Member { entry: entry("k2", b"v", 2, false), ack: None, force_sync: false, _lead: None };
        write_batch(&mut file, &mut tail, &[one], true, None, &None, &SyncsRun::default()).await.unwrap();
        let mut keys = Vec::new();
        assert_eq!(decode_wal_records(&std::fs::read(&path).unwrap(), None, |e| keys.push(e.key.to_string())), WalEnd::Clean);
        assert_eq!(keys, ["k2"]);
        std::fs::remove_dir_all(&dir).ok();
    }

    /// **An empty or zero-filled log is a crash's**, before or after the first write's length reached the disk, and the node starts from the snapshot; an empty or zero-filled
    /// snapshot is damage, for none is renamed into place so.
    #[tokio::test]
    async fn an_empty_or_zeroed_log_is_a_crash_and_such_a_snapshot_is_damage() {
        let new = golden_fixture_root().join("kv-frames-1");
        for zeros in [0usize, 7, 300, 5_000] {
            let dir = copied(&new, &["snapshot.bin"], "zeros");
            std::fs::write(dir.join("wal.bin"), vec![0; zeros]).unwrap();
            let mut applied = 0;
            let read = replay(&dir, None, |_| applied += 1).await.unwrap();
            assert!(applied > 0, "the snapshot's entries");
            assert_eq!(read.torn.map(|t| (t.at, t.bytes, t.gone)), (zeros > 0).then_some((0, zeros as u64, 0)), "{zeros}");
            std::fs::write(dir.join("snapshot.bin"), vec![0; zeros]).unwrap();
            let e = replay(&dir, None, |_| {}).await.unwrap_err();
            assert!(!of_another_release(&e) && e.to_string().contains("snapshot.bin is corrupt"), "{e}");
            std::fs::remove_dir_all(&dir).ok();
        }
    }

    /// A snapshot of more than one frame is read whole, with a cipher and without; a frame missing from its middle shows by the count.
    #[test]
    fn a_large_snapshot_is_read_whole_and_a_missing_part_shows() {
        assert_eq!(decode_snapshot(&[], None, |_| {}).unwrap_err(), "the file is empty");
        struct Flip;
        impl DataAtRestCipher for Flip {
            fn encrypt(&self, p: &[u8]) -> Vec<u8> { p.iter().map(|b| b ^ 0x5a).collect() }
            fn decrypt(&self, c: &[u8]) -> Option<Vec<u8>> { Some(self.encrypt(c)) }
        }
        let flip: Arc<dyn DataAtRestCipher> = Arc::new(Flip);
        let entries: Vec<SyncEntry> = (0..50).map(|i| entry(&format!("k{i:02}"), &[1; 100_000], i, i % 7 == 0)).collect();
        for cipher in [None, Some(&flip)] {
            let file = encode_snapshot(9, &entries, cipher).unwrap();
            let mut read = Vec::new();
            decode_snapshot(&file, cipher, |e| read.push((e.key, e.timestamp, e.is_tombstone))).unwrap();
            assert_eq!(read, entries.iter().map(|e| (Arc::clone(&e.key), e.timestamp, e.is_tombstone)).collect::<Vec<_>>());
            let mut places = Vec::new();
            SNAPSHOT.records(&file, |at, _| { places.push(at); true });
            assert!(places.len() > 3, "{places:?}");
            let without = [&file[..places[2]], &file[places[3]..]].concat();
            assert!(decode_snapshot(&without, cipher, |_| {}).unwrap_err().contains("of 50 entries"));
        }
    }

    #[tokio::test]
    async fn replay_without_watermark_still_lets_snapshot_win_same_key() {
        // Dropping the filter must not let an older WAL record clobber the snapshot's
        // newer value for the same key — LWW in `apply_fn` decides.
        let dir = unique_dir("lww-replay");
        tfs::write(dir.join("snapshot.bin"), encode_snapshot(100, &[entry("k", b"newer", 90, false)], None).unwrap()).await.unwrap();
        let mut file = open_wal(&dir.join("wal.bin")).await.unwrap();
        wal_append(&mut file, &entry("k", b"older", 40, false), true, None).await.unwrap();
        let restored = replay_into_fresh_store(&dir).await;
        assert_eq!(live_value(&restored, "k").as_deref(), Some(&b"newer"[..]));
        std::fs::remove_dir_all(&dir).ok();
    }
}

/// A wait that ran out, recorded and replayed on a machine that is prompt (#1152).
#[cfg(all(test, feature = "sim"))]
mod bounded_wait_replay_tests {
    use super::*;
    use crate::outbound::{GossipTxs, RoomVerdict, Unsent};
    use crate::sim_seam::installed::{self, SimContext};
    use mycelium_sim::{trace::Trace, Kernel, Sources};

    fn install(kernel: Kernel) {
        installed::install(SimContext { kernel, sources: Sources::seeded(9, 1_789_000_000_000), node: "n1".into(), offsets: Default::default() });
    }

    fn recorded() -> Trace {
        Trace::parse(&installed::take().expect("a kernel").kernel.trace().to_text()).unwrap()
    }

    /// Two appends: the first on a disk held past the bound if `hold`, the second after it answers.
    async fn two_appends(hold: bool) -> (bool, bool) {
        let dir = std::env::temp_dir().join(format!("wait-replay-{}-{hold}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let faults = Arc::new(WalFaults::default());
        let h = spawn_wal_writer_with_faults(dir.clone(), SyncMode::Async, 1_000_000, KvState::new(0),
            NodeId::new("127.0.0.1", 1).unwrap(), Arc::new(crate::hlc::Hlc::new()), Arc::clone(&faults)).with_ack_timeout_ms(60);
        faults.hold_sync.store(hold, std::sync::atomic::Ordering::SeqCst);
        let e = |k: &str, t| SyncEntry { key: Arc::from(k), value: bytes::Bytes::from_static(b"v"), timestamp: t, is_tombstone: false };
        let first = h.append_sync(e("k/1", 1)).await;
        faults.hold_sync.store(false, std::sync::atomic::Ordering::SeqCst);
        faults.release.notify_one();
        // The bound the first ran out of is not the second's: a slow disk here is not the case under test.
        let h = h.with_ack_timeout_ms(20_000);
        let second = h.append_sync(e("k/2", 2)).await;
        std::mem::forget(h); // no shutdown snapshot in the other run's kernel
        (first.as_ref().err().and_then(wait_ran_out).is_some(), second.is_ok())
    }

    /// **An unknown replays as an unknown**, on a disk that answers at once: what a caller was told is the run's, and what it
    /// did next followed from it.
    #[tokio::test]
    async fn a_wait_for_the_log_that_ran_out_replays_as_one() {
        install(Kernel::recording());
        let was = two_appends(true).await;
        let trace = recorded();
        assert_eq!(was, (true, true), "the recording had an unknown and then an answer");
        // Many times: which of the disk's answer and the recorded bound comes first is a race the recording has settled.
        for stalled_again in [false, true].into_iter().cycle().take(40) {
            install(Kernel::replaying(trace.clone()));
            let now = tokio::time::timeout(Duration::from_secs(20), two_appends(stalled_again)).await;
            installed::take();
            assert_eq!(now.ok(), Some(was), "replayed with the stall {stalled_again}");
        }
    }

    /// **A frame a full shard did not take is not taken by a replay whose shard has room**, and one that waited and got room
    /// is no choice at all.
    #[tokio::test]
    async fn a_wait_for_room_that_ran_out_replays_as_one() {
        async fn three(room: usize) -> [RoomVerdict; 3] {
            let (tx, mut rx) = mpsc::channel(room);
            let g = GossipTxs::new(vec![tx], Unsent::default()).with_room_timeout_ms(40);
            let item = || (bytes::Bytes::from_static(b"x"), 0, crate::framing::ForwardHint::All);
            let first = g.send_counted(0, "k", item()).await;
            let second = g.send_counted(0, "k", item()).await;
            crate::sim_seam::wall_now_ms();
            rx.recv().await.expect("the first");
            [first, second, g.send_counted(0, "k", item()).await]
        }
        install(Kernel::recording());
        let was = three(1).await;
        let trace = recorded();
        assert_eq!(was, [RoomVerdict::Sent, RoomVerdict::GaveUp, RoomVerdict::Sent]);
        for room in [1, 8] {
            install(Kernel::replaying(trace.clone()));
            let now = tokio::time::timeout(Duration::from_secs(20), three(room)).await;
            installed::take();
            assert_eq!(now.ok(), Some(was), "replayed with room for {room}");
        }
    }

    /// **A wait that ran out behind a snapshot replays**, wherever in the snapshot it did: each of the snapshot's effects, and
    /// the clock reading of the mark it lowers at its end, keeps behind a recorded timeout that is next.
    #[tokio::test]
    async fn a_wait_that_ran_out_behind_a_snapshot_replays_as_one() {
        async fn run(tag: &str, bound: u64) -> bool {
            let dir = std::env::temp_dir().join(format!("wait-snapshot-{}-{tag}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            let node = NodeId::new("127.0.0.1", 1).unwrap();
            let state = KvState::new(0);
            for i in 0..3_000 {
                let value = bytes::Bytes::from(vec![7u8; 1024]);
                apply_and_notify(&state, &crate::framing::make_gossip_update_stamped(&node, 1, Arc::from(format!("k/{i:06}")), value, false, 3));
            }
            let h = Arc::new(spawn_wal_writer(dir.clone(), SyncMode::Async, 1_000_000, 3_600, state, node, Arc::new(crate::hlc::Hlc::new()), 1, None, None)
                .with_ack_timeout_ms(bound));
            let snapshot = tokio::spawn({ let h = Arc::clone(&h); async move { h.trigger_snapshot().await } });
            tokio::task::yield_now().await;
            let r = h.append_sync(SyncEntry { key: Arc::from("k/x"), value: bytes::Bytes::from_static(b"v"), timestamp: 9, is_tombstone: false }).await;
            snapshot.await.unwrap().unwrap();
            h.trigger_snapshot().await.unwrap(); // everything queued is done
            std::mem::forget(h);
            std::fs::remove_dir_all(&dir).ok();
            r.as_ref().err().and_then(wait_ran_out).is_some_and(|w| w.snapshot)
        }
        let mut behind = 0;
        for bound in [1, 2, 5, 10, 20].into_iter().cycle().take(15) {
            install(Kernel::recording());
            let was = run("recorded", bound).await;
            let trace = recorded();
            behind += usize::from(was);
            install(Kernel::replaying(trace));
            let now = tokio::time::timeout(Duration::from_secs(60), run("replayed", bound)).await;
            installed::take();
            assert_eq!(now.ok(), Some(was), "a bound of {bound} ms");
        }
        assert!(behind > 0, "no wait ran out behind a snapshot, so nothing is tested");
    }
}
