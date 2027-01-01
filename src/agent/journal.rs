//! A node-local, append-only, fsynced journal that is never gossiped — the mechanism.
//!
//! # Why this is its own module (item 4 PR 3a)
//!
//! The AE evidence journal ([`super::evidence_journal`]) was the first thing in the substrate that
//! needed a durable record on *this* node that must **not** enter the gossip medium. The rights
//! ledger (`docs/design/adaptive-stability.md` §4) is the second: an allocated right that gossiped
//! would evaporate with its holder's discovery entry and be issued twice, and an LWW medium would
//! let a later writer overwrite it. Two fsynced append-only journals side by side is how guarantees
//! drift — so the mechanism lives here and each user is a thin profile over it. It was gated on its
//! first user's features until the ledger landed (PR 3) and gave it a user in every build: a module
//! with no user in a build is dead code there, and the `--no-default-features` clippy said so.
//!
//! Nothing here knows what a record means. Bytes in; a content hash, a sequence number and item 1's
//! receipt out.
//!
//! # The receipt is item 1's, not a new one
//!
//! [`append`](Journal::append) returns [`LocalDurability`]: `OnDisk` only after the record is
//! fsynced, `Failed` when durability was not established. `Buffered` is never produced — every
//! append forces a sync, because a record that is merely in the page cache cannot gate an effect
//! (an AE dispatch, a reservation of a right). Reusing the vocabulary is deliberate: a second
//! durability language would be item 1's whole argument, repeated wrongly.
//!
//! # What waits together is synced together
//!
//! The writer takes the appends already waiting behind the one it has, up to a bound, writes their frames at once and syncs once
//! ([`gather`]). It waits for none: an append that is alone goes alone, at the cost it had. An acknowledgement means what it
//! meant, for each is sent after the sync that holds its record; one failed sync fails every append of its group.
//!
//! # Failure is a decision, not a log line
//!
//! Three failures, each named ([`JournalError`]): a full queue is **refused, never silently
//! dropped**; a persistence failure is reported; a lost acknowledgement is *unknown*, which is a
//! different claim from failure. What a caller does with each is the caller's profile — the AE
//! journal's `Strict`/`Lenient`, the ledger's always-strict — and not this module's.
//!
//! # Stream identity
//!
//! The bounded queue's `try_send` is routed through the replay seam, and the inventory's rule is
//! *stream identity per destination*: the AE journal records as `ae/journal`, the rights ledger as
//! its own stream, so a replay of one cannot hand the other its verdict. The stream is therefore a
//! parameter of [`open`](Journal::open), not a constant.
//!
//! # Ownership and repair (realignment repairs R1)
//!
//! An acknowledged record is only as durable as the file in front of it. Two things used to break
//! that. A crash mid-append leaves a **torn tail** — a partial length prefix, or a prefix whose body
//! never fully landed — and `open` used to count past it and append *behind* it, so the torn frame's
//! claimed length swallowed the next acknowledged record: no reader returned it, and once enough had
//! been appended every consumer that folds its journal on open refused to start. And nothing stopped
//! **two owners** — two handles, or two processes — opening one path and each issuing the same
//! sequence numbers. Now `open` takes an exclusive OS lock on `<path>.lock` first, scans to the last
//! complete frame and truncates there (synced, directory too), and only then spawns the writer; each
//! frame is one write, with checksums of its length and its record in front, so a byte that was changed is refused by its place; and a failed append **poisons** the writer, which refuses every later append
//! by name until a reopen repairs the file. The torn-tail witnesses are in `journal_repair_tests.rs`.
//!
//! # A durable name (external review 2026-10-31 F7, plan row R6)
//!
//! A record fsynced into a file whose directory entry is not durable can survive a power loss with
//! no name to find it by. So `open` syncs each directory it creates in the one above it, and the
//! directory holding the file once the file exists, before the writer is spawned — on every open,
//! not only the first. The order is witnessed in `journal_repair_tests.rs` from a trace the journal
//! reports; the power-loss property itself needs a filesystem fault adapter the journal does not go
//! through, and is not shown.
//!
//! # What the checksums show, and what not
//!
//! Each frame has checksums of its header and of its record (the layout is at `HEADER`), so a byte that was changed is refused by its place: a header
//! at the open, a record by whoever reads it, and the last one at the open too. **A frame that is missing from the middle, or is there twice, is not
//! noticed**: no frame names the one before it. What has to show that carries it in its records, as the audit log does with its links. Nor is a changed
//! file told from a failing disk: the checksums have no key, and whoever can write the file can write them.
//!
//! **A 2.x node empties a journal of 3.0 when it starts on it**: it reads the marker as a length the file does not have, takes the whole file for a torn tail
//! and cuts it to nothing. Nothing written here can prevent that (`docs/operations/deployment.md`, *Rolling upgrades*).
//!
//! # Five-part statement
//!
//! *Guarantee:* a record this journal acknowledges with `OnDisk` is on this node's disk, fsynced,
//! before the acknowledgement returns, in a file whose directory entry `open` synced, **and readable after a
//! restart**; one owner at a time; and
//! nothing written here is gossiped. *Assumptions:* the journal directory is on durable local storage
//! the node owns, `fsync` means what the filesystem says it means, and the OS honours its file locks.
//! *Enforcing component:* [`Journal::open`] (ownership, repair) and [`Journal::append`] with its
//! writer task. *Failure behaviour:* the three named errors; a full queue is refused rather than
//! dropped, a lost acknowledgement is reported as unknown rather than as failure, a second owner is
//! refused with `WouldBlock`, and a failed append poisons the writer. *Detecting tests:* this
//! module's `tests`, one per failure plus the round-trip, restart and reader cases, and
//! `repair_tests`. *Strength:* `SelfImposedPrevention` over this node's own records; it prevents
//! nothing at a resource.

use mycelium_core::local_wait::{LocalWait, WaitLog};
use mycelium_core::persistence::OwnershipLock;
use mycelium_core::receipt::LocalDurability;
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio::sync::{mpsc, oneshot};

/// How long an append may take before its acknowledgement is treated as lost.
///
/// Generous relative to an fsync, tight relative to a client's patience: past this the honest
/// statement is that the record's fate is *unknown*, which is a different claim from failure and
/// a caller's profile treats it as such.
///
/// The default, and every journal's but the evidence journal's, which its node may set
/// (`GossipConfig::evidence_ack_timeout_ms`, [`Journal::set_ack_timeout_ms`]).
pub(crate) const ACK_TIMEOUT: std::time::Duration =
    std::time::Duration::from_millis(mycelium_core::config::DEFAULT_EVIDENCE_ACK_TIMEOUT_MS);

/// Queue depth. Bounded on purpose: an unbounded queue turns memory pressure into the failure mode
/// instead of the one the operator chose.
const QUEUE_DEPTH: usize = 1024;

/// The most records one sync carries, and the most bytes of them past which no more are taken. Every record of a group waits
/// for the group's sync and falls with it, so a group is bounded and the next one takes what is left.
const GROUP_RECORDS: usize = 256;
const GROUP_BYTES: usize = 1024 * 1024;

/// Why an append did not establish durability.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum JournalError {
    /// The queue was full. The record was **not** written and **not** silently dropped.
    Saturated,
    /// The writer reported a persistence failure.
    Failed(String),
    /// The acknowledgement never arrived. The record's fate is genuinely unknown: it may be on
    /// disk. Never reported as a failure, which would claim knowledge nobody has.
    DeliveryUnknown,
    /// The journal's writer task is gone.
    Closed,
}

impl std::fmt::Display for JournalError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            JournalError::Saturated => write!(f, "the journal's queue is full"),
            JournalError::Failed(e) => write!(f, "the journal could not persist: {e}"),
            JournalError::DeliveryUnknown => {
                write!(f, "the journal did not acknowledge in time; the record's fate is unknown")
            }
            JournalError::Closed => write!(f, "the journal's writer is gone"),
        }
    }
}
impl std::error::Error for JournalError {}

/// An accepted append: the record is on this node's disk, and this is how to cite it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Appended {
    /// The record's content hash — what a caller may cite elsewhere (the AE chain's reference
    /// record carries it), and the only part of the record that is allowed to leave this node.
    pub content_hash: [u8; 32],
    /// Its position in this node's journal.
    pub seq: u64,
    /// The receipt, in item 1's vocabulary. Always `OnDisk` when this value exists.
    pub durability: LocalDurability,
}

fn default_bound() -> std::sync::atomic::AtomicU64 {
    std::sync::atomic::AtomicU64::new(ACK_TIMEOUT.as_millis() as u64)
}

/// How long a journal's writer has been inside the write and sync calls, finished ones and the one it is in. Read before
/// and after a wait, the difference is the part of that wait the disk accounts for, whichever record it was busy with.
#[derive(Default)]
struct DiskTime {
    finished_ns: std::sync::atomic::AtomicU64,
    /// When the call it is in began, on [`clock_ns`]; `0`: in none.
    since_ns: std::sync::atomic::AtomicU64,
}

/// Nanoseconds since the first reading, at least 1. Not a recorded clock, as the journal's disk is not a recorded effect: a
/// trace holds what was handed over, and how long this host's disk took is not a choice of the run
/// (`tests/replay-corpus/` was recorded without it).
pub(crate) fn clock_ns() -> u64 {
    static STARTED: std::sync::LazyLock<std::time::Instant> = std::sync::LazyLock::new(mycelium_core::sim_seam::mono_instant);
    mycelium_core::sim_seam::mono_instant().saturating_duration_since(*STARTED).as_nanos() as u64 + 1
}

impl DiskTime {
    fn at_the_disk<T>(&self, call: impl FnOnce() -> T) -> T {
        use std::sync::atomic::Ordering::SeqCst;
        let began = clock_ns();
        self.since_ns.store(began, SeqCst);
        let out = call();
        // Left before it is added: a reader between the two sees too little disk, never the same call twice.
        self.since_ns.store(0, SeqCst);
        self.finished_ns.fetch_add(clock_ns().saturating_sub(began), SeqCst);
        out
    }

    fn so_far_ns(&self) -> u64 {
        use std::sync::atomic::Ordering::SeqCst;
        let finished = self.finished_ns.load(SeqCst);
        match self.since_ns.load(SeqCst) {
            0 => finished,
            since => finished.saturating_add(clock_ns().saturating_sub(since)),
        }
    }
}

/// What held a slow append up, by where most of its wait went.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum HeldBy {
    /// The write and sync calls: the disk, or the kernel's queue in front of it.
    Disk,
    /// Everything else: the writer had no thread, or this process no CPU, to run it or to read its answer.
    Process,
}

impl HeldBy {
    fn of(waited: std::time::Duration, disk: std::time::Duration) -> Self {
        if disk * 2 >= waited { HeldBy::Disk } else { HeldBy::Process }
    }

    /// The `held_by` label of the metrics and the word in the log line.
    pub(crate) fn label(self) -> &'static str {
        match self {
            HeldBy::Disk => "disk",
            HeldBy::Process => "process",
        }
    }
}

/// A share in a journal's ownership ([`Journal::lock`]).
type Owned = Arc<OwnershipLock>;

/// The writer's answer to one append: its sequence number, or why it is not on disk.
type Appending = Result<(u64, LocalDurability), String>;

pub(crate) enum Msg {
    Append { bytes: Vec<u8>, ack: oneshot::Sender<Appending>, owner: Option<Owned> },
    /// Replace the file with the records `keep` answers `true` for ([`Journal::rewrite`]).
    // Its one sender, the identity journal's compaction, is in builds with `tls`.
    #[cfg_attr(not(feature = "tls"), allow(dead_code))]
    Rewrite { keep: KeepRecord, ack: oneshot::Sender<Result<RewriteOutcome, String>>, owner: Option<Owned> },
}

/// A compaction's choice, record by record, made **inside the writer** — after every append acknowledged before it,
/// before any queued behind it.
pub(crate) type KeepRecord = Box<dyn FnMut(&[u8]) -> bool + Send>;

/// What a [`Journal::rewrite`] did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Rewritten {
    /// Records the journal holds now.
    pub kept: u64,
    /// Records the rewrite left out. `0` means the file was not touched.
    pub dropped: u64,
}

/// How a [`Journal::rewrite`] the writer ran ended, when the journal is still sound.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum RewriteOutcome {
    /// The journal is the records kept (or was left alone because nothing was dropped).
    Done(Rewritten),
    /// The rewrite failed **before its rename**: the journal is exactly what it was, and the writer goes on. The
    /// caller's bookkeeping of what the journal holds is still true.
    Unchanged(String),
}

/// The name a compaction writes the live set under before it is renamed over the journal. A crash before the rename
/// leaves it beside an untouched journal, and the next [`Journal::open`] removes it.
fn compact_path(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_os_string();
    name.push(".compact");
    PathBuf::from(name)
}

/// What answers an append: its sequence number and durability, or why it failed.
type AppendAck = oneshot::Receiver<Result<(u64, LocalDurability), String>>;

/// A record in the writer's queue, not yet acknowledged ([`Journal::append_later`]).
#[cfg_attr(not(all(feature = "gateway", feature = "tls")), allow(dead_code))] // the evidence profile's
pub(crate) struct Pending {
    journal: Arc<Journal>,
    content_hash: [u8; 32],
    ack_rx: AppendAck,
}

impl Pending {
    /// Wait for the record as [`Journal::append`] does, and no longer.
    #[cfg_attr(not(all(feature = "gateway", feature = "tls")), allow(dead_code))] // the evidence profile's
    pub(crate) async fn written(&mut self) -> Result<Appended, JournalError> {
        let (seq, durability) = self.journal.answer(&mut self.ack_rx).await?;
        Ok(Appended { content_hash: self.content_hash, seq, durability })
    }

    /// Wait until the writer is done with the record: written, refused, or dropped. After [`written`](Self::written) has
    /// stopped waiting the record is still in the queue.
    #[cfg_attr(not(all(feature = "gateway", feature = "tls")), allow(dead_code))] // the evidence profile's
    pub(crate) async fn left_the_queue(mut self) {
        // An answer already taken reads as closed here, and asking such a receiver again would panic.
        if matches!(self.ack_rx.try_recv(), Err(oneshot::error::TryRecvError::Empty)) {
            let _ = self.ack_rx.await;
        }
    }
}

/// What an open cut off the end of a journal: `bytes` from byte `at` on, behind `records` good records.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(not(feature = "compliance"), allow(dead_code))] // told in the audit
pub(crate) struct Cut {
    pub(crate) at: u64,
    pub(crate) bytes: u64,
    pub(crate) records: u64,
}

/// The journal handle.
pub struct Journal {
    tx:     mpsc::Sender<Msg>,
    /// The replay-seam stream this journal's queue records under — per destination.
    stream: &'static str,
    path:   PathBuf,
    /// The exclusive OS lock on `<path>.lock`, held for this handle's lifetime **and by every message its writer has not
    /// finished with**: a write still at the disk when the handle goes keeps the file owned until it is done, so no
    /// second owner scans and truncates under it. `None` only for the test-only handles that own no file.
    lock:   Option<Owned>,
    /// The appends that waited long for their acknowledgement, and those that stopped waiting (#1160).
    waits:  WaitLog,
    /// How long an append waits for its acknowledgement, in milliseconds ([`ACK_TIMEOUT`] unless set).
    ack_timeout_ms: std::sync::atomic::AtomicU64,
    /// The time this journal's writer has spent at the disk.
    disk:   Arc<DiskTime>,
    /// Of the slow and the abandoned waits, those the disk does not explain ([`HeldBy::Process`]).
    not_the_disk: std::sync::atomic::AtomicU64,
    /// Whether `open` truncated the file: records past the cut — a torn tail, or a frame damaged mid-file
    /// that the scan stopped at — are gone, and a reader that folds the journal cannot see which. Read by the
    /// evidence profile's history (gateway + tls), so unread in a build without it.
    #[cfg_attr(not(all(feature = "gateway", feature = "tls")), allow(dead_code))]
    truncated_at_open: Option<Cut>,
    /// [`truncated_at_open`](Self::truncated_at_open) has been told in the audit.
    #[cfg_attr(not(feature = "compliance"), allow(dead_code))] // there is no audit without it
    cut_told: std::sync::atomic::AtomicBool,
    /// Which file it writes to, for a new start after this handle is gone.
    #[cfg_attr(not(feature = "compliance"), allow(dead_code))] // the audit head journal's
    which: Arc<Which>,
}

/// What `recover` found: how many complete frames the file holds, where the last one ends, and
/// how long the file is. `valid_end < file_len` means a torn tail — a partial length prefix or a
/// frame whose body the file does not contain — that `open` removes before anything is appended.
struct Recovered {
    records:   u64,
    valid_end: u64,
    file_len:  u64,
}

impl Journal {
    /// Open (or create) the journal at `path` and spawn its writer. `stream` names its queue in
    /// the replay trace and must be distinct per journal.
    ///
    /// Append-only. The file is opened once and kept open; each record is length-prefixed so a
    /// reader can walk it without parsing the payload to find boundaries.
    ///
    /// **Ownership first, repair second, writes last** (`docs/plans/realignment-repairs.md` R1).
    /// An exclusive OS lock on `<path>.lock` is taken before anything is read, and a second owner —
    /// another handle in this process or another process — is refused with
    /// [`WouldBlock`](std::io::ErrorKind::WouldBlock) naming the path. Then the file is scanned to
    /// its last complete frame and **truncated there**, synced along with its directory, so a
    /// crash mid-append (a partial length prefix, or a body shorter than its prefix claims) can
    /// never sit in front of a later acknowledged record. Only then is the writer spawned.
    pub fn open(path: impl AsRef<Path>, stream: &'static str) -> Result<Arc<Self>, std::io::Error> {
        Self::open_inner(path.as_ref(), stream, Hooks::default())
    }

    /// **Start the journal at `path` anew, holding `records` and nothing else**, for a consumer whose writer a failed append
    /// has poisoned and which knows what the journal must still say (the audit head journal, #1088).
    ///
    /// The old file is not read, not repaired and not appended to. After a failed fsync the system may have dropped the pages
    /// it could not write and call them clean: a frame that still reads back can be gone after a power loss, and an
    /// acknowledged one behind it with it. The records are written beside it, synced, renamed over it, and the directory is
    /// synced, all under the journal's lock. A failure before the rename leaves the old file as it was.
    ///
    /// **Only over a journal that is there.** It creates no directory, and refuses where the old file is missing: a volume that
    /// was unmounted leaves an empty mount point, and a journal begun there is another one, which the old one outlives. And refuses
    /// where the file there is not `which`, the one the old handle wrote to ([`Journal::which`]): one that a start without the
    /// volume left under the mount point. A volume that comes back under another device number is another one too, until a restart.
    ///
    /// **Blocking, and it can hang before it has the lock.** `wanted` is asked under the lock, just before the rename: a call that
    /// wakes when nobody waits for it any more must not put its records over what a later owner has written.
    #[cfg(feature = "compliance")]
    pub(crate) fn open_anew(
        path: &Path, stream: &'static str, records: &[Vec<u8>], hooks: Hooks, wanted: &std::sync::atomic::AtomicBool, which: &Arc<Which>,
    ) -> std::io::Result<Arc<Self>> {
        there(path, which.get())?;
        Self::open_with(path, stream, hooks, Some((records, wanted, which)))
    }

    /// Which file this journal writes to, through every rename of its own: for [`open_anew`](Self::open_anew).
    #[cfg(feature = "compliance")]
    pub(crate) fn which(&self) -> &Arc<Which> {
        &self.which
    }

    fn open_inner(
        path: &Path,
        stream: &'static str,
        hooks: Hooks,
    ) -> Result<Arc<Self>, std::io::Error> {
        Self::open_with(path, stream, hooks, None)
    }

    fn open_with(path: &Path, stream: &'static str, hooks: Hooks, anew: Option<Anew<'_>>) -> std::io::Result<Arc<Self>> {
        let Hooks { fault, stall, trace, crash, hold, alone, sync_takes, largest } = hooks;
        let path = path.to_path_buf();
        // Every directory this creates has its entry synced in the one above it, and once the file
        // exists the directory naming it is synced — on every open, before the writer is spawned, so
        // the first record acknowledged `OnDisk` has a name that survives a power loss as its bytes
        // do (the review's F7, plan row R6). Reopening syncs again: cheap, and it covers a file an
        // earlier version created without the sync on a machine that has not lost power since.
        if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty() && anew.is_none()) {
            mycelium_core::persistence::create_dir_all_synced_observed(parent, &mut |d| {
                note(trace.as_ref(), "dir.sync", d)
            })?;
        }
        let lock = acquire_ownership(&path)?;
        // A compaction that crashed before its rename left its temporary beside a journal it never touched: the journal
        // stands as it was, and the temporary — possibly half written — is removed, under the lock, before anything else.
        remove_stale_compaction(&path, trace.as_ref())?;
        let which = anew.map_or_else(Arc::default, |(.., which)| Arc::clone(which));
        if let Some((records, wanted, _)) = anew {
            let (tmp, fresh) = write_beside(&path, records, trace.as_ref())?;
            let go = if wanted.load(std::sync::atomic::Ordering::SeqCst) { there(&path, which.get()) } else { Err(std::io::Error::other("nobody waits for this start any more")) };
            go.inspect_err(|_| drop(std::fs::remove_file(&tmp)))?;
            std::fs::rename(&tmp, &path).inspect_err(|_| drop(std::fs::remove_file(&tmp)))?;
            // At once: what fails from here on leaves this file there, and the next try is to know it.
            which.set(fresh);
            note(trace.as_ref(), "anew.rename", &path);
            #[cfg(test)]
            renumber(&path, crash.as_deref())?;
            if crash.as_ref().is_some_and(|c| c.load(std::sync::atomic::Ordering::SeqCst) == 2) {
                return Err(std::io::Error::other("a test stopped the new start after its rename"));
            }
        }
        // Opened first, so that a new start that fails after its rename has left word which file that is. What the open file says
        // counts, as in `rewrite_file`: a file system may give a file another number with another name. The lock is held.
        let file = for_its_owner(std::fs::OpenOptions::new().create(anew.is_none()).append(true)).open(&path)?;
        close_to_others(&file, &path);
        which.set(id_of(&file.metadata()?));
        let recovered = recover(&path)?;
        let torn = recovered.valid_end < recovered.file_len;
        if torn {
            // Nothing in it was ever acknowledged: an append is acknowledged only after its whole group is fsynced, and the scan stops at the
            // first frame that is not complete. Removing it is what makes the next append land where every reader will find
            // it; leaving it was F02 (an acknowledged record behind a torn frame that no reader
            // returned, then every folding consumer refusing to open).
            file.set_len(recovered.valid_end)?;
        }
        // **At every open, and before the writer starts: what was just read may not be on the disk.** A process killed between a write and its
        // sync leaves a whole group in the system's memory, where this open finds it good. Without this sync the next group would be written,
        // synced and acknowledged behind it, and a power loss then could leave a hole in the older one with a later one behind: damage, by
        // the rule that a later group begins only once the one before it is synced, though nobody was ever answered on it.
        file.sync_all()?;
        note(trace.as_ref(), "file.sync", &path);
        fsync_parent(&path, trace.as_ref())?;
        if torn {
            tracing::warn!(
                journal = %path.display(),
                at = recovered.valid_end,
                dropped_bytes = recovered.file_len - recovered.valid_end,
                records = recovered.records,
                "journal: cut away a torn tail, left by a crash mid-append, before the first append: `dropped_bytes` from byte `at`"
            );
        }
        // Where the existing journal ends is where this node's sequence resumes; counting records
        // rather than assuming an empty file means a restart does not renumber history.
        let seq = recovered.records;

        let (tx, mut rx) = mpsc::channel::<Msg>(QUEUE_DEPTH);
        let disk = Arc::<DiskTime>::default();
        let mut writer = Writer { file, path: path.clone(), seq, poisoned: None, disk: Arc::clone(&disk), which: Arc::clone(&which), fault, stall, trace, crash, hold, sync_takes, largest };
        tokio::spawn(async move {
            while let Some(first) = rx.recv().await {
                // How many wait here is a fact of the schedule and is not recorded, as nothing of this journal's disk is
                // ([`clock_ns`]): the group decides neither a record's number nor its answer.
                let group = if alone { vec![first] } else { gather(first, &mut rx) };
                // Each write and its sync run on the blocking pool, one at a time and in order (#1160): a disk that does
                // not answer holds that thread, never a runtime worker and the tasks and timers on it.
                writer = match tokio::task::spawn_blocking(move || { writer.take(group); writer }).await {
                    Ok(writer) => writer,
                    // The runtime is stopping, or the write panicked: the queue closes, and every later append is refused.
                    Err(e) => return tracing::error!(error = %e, "journal: the writer has stopped"),
                };
            }
        });

        let truncated_at_open = (recovered.valid_end < recovered.file_len).then(|| Cut { at: recovered.valid_end, bytes: recovered.file_len - recovered.valid_end, records: recovered.records });
        Ok(Arc::new(Self { tx, stream, path, lock: Some(Arc::new(lock)), waits: WaitLog::default(), ack_timeout_ms: default_bound(), disk, which, not_the_disk: Default::default(), truncated_at_open, cut_told: Default::default() }))
    }

    /// Where the journal lives.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Whether `open` truncated the file, dropping whatever lay past the last complete frame.
    #[cfg(all(feature = "gateway", feature = "tls"))]
    pub(crate) fn truncated_at_open(&self) -> bool {
        self.truncated_at_open.is_some()
    }

    /// The replay-seam name of this journal, and what `open` cut away, if anything; once.
    #[cfg(feature = "compliance")]
    pub(crate) fn untold_cut(&self) -> Option<(&'static str, Cut)> {
        self.truncated_at_open.filter(|_| !self.cut_told.swap(true, std::sync::atomic::Ordering::SeqCst)).map(|cut| (self.stream, cut))
    }

    /// Append one record, returning only once it is fsynced.
    ///
    /// The content hash is computed here, over the exact bytes written, so a citation cannot name
    /// something other than what landed.
    pub async fn append(&self, bytes: Vec<u8>) -> Result<Appended, JournalError> {
        let (content_hash, mut ack_rx) = self.hand_over(bytes, true)?;
        let (seq, durability) = self.answer(&mut ack_rx).await?;
        Ok(Appended { content_hash, seq, durability })
    }

    /// Put one record in the writer's queue, for a caller that does not wait for it here; [`Pending::written`] does. In the queue it
    /// has its place among the others. `room`: whether the caller's own bound, beside the queue's, lets it; `false` is
    /// [`Saturated`](JournalError::Saturated).
    #[cfg_attr(not(all(feature = "gateway", feature = "tls")), allow(dead_code))] // the evidence profile's
    pub(crate) fn append_later(self: &Arc<Self>, bytes: Vec<u8>, room: bool) -> Result<Pending, JournalError> {
        let (content_hash, ack_rx) = self.hand_over(bytes, room)?;
        Ok(Pending { journal: Arc::clone(self), content_hash, ack_rx })
    }

    fn hand_over(&self, bytes: Vec<u8>, room: bool) -> Result<([u8; 32], AppendAck), JournalError> {
        let content_hash: [u8; 32] = Sha256::digest(&bytes).into();
        let (ack_tx, ack_rx) = oneshot::channel();

        // `try_send`, not `send`: waiting on a full queue would turn saturation into latency and
        // hide the very condition a caller's profile is supposed to decide about.
        // Routed through the replay seam (item 6 PR 3). This queue's saturation behaviour is a
        // *stated guarantee* — a full queue is refused, never silently dropped — so being able to
        // replay the saturation is how that guarantee gets tested rather than asserted.
        match mycelium_core::sim_seam::chan_try_send_within(
            self.stream,
            &self.tx,
            Msg::Append { bytes, ack: ack_tx, owner: self.lock.clone() },
            room,
        ) {
            mycelium_core::sim_seam::ChanVerdict::Sent => {}
            mycelium_core::sim_seam::ChanVerdict::Full => return Err(JournalError::Saturated),
            mycelium_core::sim_seam::ChanVerdict::Closed => return Err(JournalError::Closed),
        }

        Ok((content_hash, ack_rx))
    }

    /// **Compact the journal:** replace the file with the records `keep` answers `true` for, in their order
    /// (identity-and-lifecycle I2, the maintainer's decision of 2026-11-17: the kept-anchor budget counts what a node
    /// keeps now, not what it ever kept).
    ///
    /// Crash-safe, in the order the persistence invariants require: the live set is written to `<path>.compact` and
    /// **fsynced**, that file is **renamed** over the journal, and the **directory is fsynced**. A crash before the
    /// rename leaves the journal exactly as it was (the temporary is removed at the next open); a crash after it leaves
    /// the compacted journal, whole. When nothing is dropped the file is not touched.
    ///
    /// `keep` runs inside the writer, so it sees every record acknowledged before the rewrite and none queued behind
    /// it; those are appended to the new file. A failure before the rename changes nothing and says so
    /// ([`RewriteOutcome::Unchanged`]); one after it is an `Err` and poisons the writer as a failed append does, because
    /// the open handle may name the replaced file. On any `Err` — a poisoned writer, a lost acknowledgement — the caller
    /// does not know which file the journal is.
    ///
    /// **Only for a journal its consumer folds as a set.** Sequence numbers restart at the kept count, as a restart
    /// would number them, so a journal whose records are cited by position or chained by hash (the evidence journal)
    /// must never be rewritten; this is `pub(crate)`, and its callers are the identity journal and the grant-decision
    /// journal (`grant_spent`, identity-and-lifecycle I7-S), both folded as sets.
    #[cfg_attr(not(feature = "tls"), allow(dead_code))] // both callers, the identity ledger and the decision memory, are under `tls`
    pub(crate) async fn rewrite(&self, keep: KeepRecord) -> Result<RewriteOutcome, JournalError> {
        let (ack_tx, mut ack_rx) = oneshot::channel();
        match mycelium_core::sim_seam::chan_try_send(self.stream, &self.tx, Msg::Rewrite { keep, ack: ack_tx, owner: self.lock.clone() }) {
            mycelium_core::sim_seam::ChanVerdict::Sent => {}
            mycelium_core::sim_seam::ChanVerdict::Full => return Err(JournalError::Saturated),
            mycelium_core::sim_seam::ChanVerdict::Closed => return Err(JournalError::Closed),
        }
        self.answer(&mut ack_rx).await
    }

    /// How long an append of this journal waits, from here on.
    #[cfg_attr(not(all(feature = "gateway", feature = "tls")), allow(dead_code))] // the evidence profile's
    pub(crate) fn set_ack_timeout_ms(&self, ms: u64) {
        self.ack_timeout_ms.store(ms.max(1), std::sync::atomic::Ordering::Relaxed);
    }

    /// The bound an append waits now: the journal's, or a minute for the default in a test build on one thread.
    pub(crate) fn ack_timeout(&self) -> std::time::Duration {
        let bound = std::time::Duration::from_millis(self.ack_timeout_ms.load(std::sync::atomic::Ordering::Relaxed));
        if bound == ACK_TIMEOUT { mycelium_core::local_wait::bound_outside_one_thread_tests(bound) } else { bound }
    }

    /// Wait for `call`, at most `bound`; `None` when it ran out. Outside the recorder, as [`clock_ns`] is and for its reason: what a
    /// journal waits for here is this host's disk.
    #[cfg(any(feature = "compliance", all(feature = "gateway", feature = "tls")))]
    pub(crate) async fn within<T>(bound: std::time::Duration, call: impl std::future::Future<Output = T>) -> Option<T> {
        tokio::time::timeout(bound, call).await.ok()
    }

    /// Wait for the writer's answer: its result, or `DeliveryUnknown` when none arrives within
    /// [`ack_timeout`](Self::ack_timeout) or the writer dropped the acknowledgement. A wait over a second is counted and
    /// logged, answered or not, with **what held it** (#1160): it is what a caller of a node that answers only once its
    /// record is on disk sees as a slow call.
    async fn answer<T>(&self, ack_rx: &mut oneshot::Receiver<Result<T, String>>) -> Result<T, JournalError> {
        let (started, disk_before) = (clock_ns(), self.disk.so_far_ns());
        let bound = self.ack_timeout();
        let answered = tokio::time::timeout(bound, ack_rx).await;
        let waited = std::time::Duration::from_nanos(clock_ns().saturating_sub(started));
        if waited > mycelium_core::local_wait::SLOW_WAIT || answered.is_err() {
            self.note_wait(waited, disk_before, answered.is_err().then_some(bound));
        }
        match answered {
            Ok(Ok(Ok(done))) => Ok(done),
            Ok(Ok(Err(e))) => Err(JournalError::Failed(e)),
            // None in time, or the writer dropped the ack without replying.
            Ok(Err(_)) | Err(_) => Err(JournalError::DeliveryUnknown),
        }
    }

    /// Count and log one slow wait, or one that ran out at `ran_out`.
    fn note_wait(&self, waited: std::time::Duration, disk_before: u64, ran_out: Option<std::time::Duration>) {
        let disk = std::time::Duration::from_nanos(self.disk.so_far_ns().saturating_sub(disk_before)).min(waited);
        let held_by = HeldBy::of(waited, disk);
        if held_by == HeldBy::Process {
            self.not_the_disk.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
        let what = format!("{}, held by the {}: {disk:?} of {waited:?} in the write and sync calls", self.stream, held_by.label());
        match ran_out {
            Some(bound) => self.waits.ran_out(LocalWait::JournalAppend, &what, bound),
            None => { self.waits.completed(LocalWait::JournalAppend, &what, waited); }
        }
        #[cfg(feature = "metrics")]
        if ran_out.is_some() {
            metrics::counter!("mycelium_journal_append_timeouts_total", "journal" => self.stream, "held_by" => held_by.label()).increment(1);
        } else {
            metrics::counter!("mycelium_journal_slow_appends_total", "journal" => self.stream, "held_by" => held_by.label()).increment(1);
        }
    }

    /// Of the slow and the abandoned waits, how many the disk does not explain.
    #[cfg_attr(not(all(feature = "gateway", feature = "tls")), allow(dead_code))] // its reader is the evidence profile
    pub(crate) fn waits_not_the_disk(&self) -> u64 {
        self.not_the_disk.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// The waits for this journal's acknowledgement ([`LocalWait::JournalAppend`]): slow ones, and ones that ran out.
    #[cfg_attr(not(all(feature = "gateway", feature = "tls")), allow(dead_code))] // its reader is the evidence profile
    pub(crate) fn waits(&self) -> &WaitLog {
        &self.waits
    }

    /// Whether a message handed to the writer is not finished with: the file stays owned until it is.
    pub(crate) fn writing(&self) -> bool {
        self.lock.as_ref().is_some_and(|l| Arc::strong_count(l) > 1)
    }
}

/// `first` and what waits behind it, as far as one sync can serve them: appends, up to the bounds of a group. A rewrite ends a
/// group: it sees every append acknowledged before it and none queued behind it. Nothing is waited for, so an append that is
/// alone goes alone.
fn gather(first: Msg, rx: &mut mpsc::Receiver<Msg>) -> Vec<Msg> {
    let mut group = vec![first];
    let mut bytes = 0;
    while let Some(Msg::Append { bytes: last, .. }) = group.last() {
        bytes += last.len();
        if group.len() >= GROUP_RECORDS || bytes >= GROUP_BYTES {
            break;
        }
        let Ok(next) = rx.try_recv() else { break };
        group.push(next);
    }
    group
}

/// The journal's writer: the file, where its numbering stands, and why it refuses, if it does. Moved to the blocking pool
/// for each group of messages and back.
struct Writer {
    file:     std::fs::File,
    /// The journal's own path: a rewrite replaces the file there, and a test's trace names it.
    path:     PathBuf,
    seq:      u64,
    /// After a failed append the file's end is unknown — part of a frame may be on disk — and the writer must not put an
    /// acknowledged record behind it. It refuses every later append by name until a reopen scans and repairs the file
    /// (F02's second half).
    poisoned: Option<String>,
    disk:     Arc<DiskTime>,
    which:    Arc<Which>,
    fault:    Option<Arc<std::sync::atomic::AtomicBool>>,
    stall:    Option<Arc<std::sync::atomic::AtomicU32>>,
    trace:    Option<Trace>,
    crash:    Option<Arc<CrashAt>>,
    hold:     Option<Arc<HeldSync>>,
    sync_takes: Option<std::time::Duration>,
    largest:  Option<usize>,
}

impl Writer {
    /// Do what the messages of one group ask, in their order, and answer them. **Blocking.** A message's share of the ownership
    /// is let go before its answer, so a caller that has it and drops the handle finds the file free.
    fn take(&mut self, group: Vec<Msg>) {
        let mut appends = Vec::with_capacity(group.len());
        for msg in group {
            match msg {
                Msg::Append { bytes, ack, owner } => {
                    // A test's stall (#1088): the append is dropped unanswered and nothing is written, so the caller reads
                    // `DeliveryUnknown` at once and the writer stays healthy. Checked first, so a stalled append neither
                    // consumes a set `fault` nor reaches the poisoned refusal.
                    let stalled = self.stall.as_deref().is_some_and(|s| {
                        s.fetch_update(std::sync::atomic::Ordering::SeqCst, std::sync::atomic::Ordering::SeqCst, |n| n.checked_sub(1)).is_ok()
                    });
                    if !stalled {
                        appends.push((bytes, ack, owner));
                    }
                }
                Msg::Rewrite { mut keep, ack, owner } => {
                    self.append_all(std::mem::take(&mut appends));
                    let reply = self.rewrite(&mut keep);
                    drop(owner);
                    let _ = ack.send(reply);
                }
            }
        }
        self.append_all(appends);
    }

    /// Write `appends` under one sync and answer each. **An answer says what it said of an append alone**: `OnDisk` only after the
    /// sync that holds its record. One failed write or sync fails every append of the group, since none of them is known to be on
    /// disk, and poisons the writer. So does a file that is no longer the one of the journal's name: no start would read what
    /// is written to it.
    fn append_all(&mut self, appends: Vec<(Vec<u8>, oneshot::Sender<Appending>, Option<Owned>)>) {
        if appends.is_empty() {
            return;
        }
        let mut frames = Vec::with_capacity(appends.iter().map(|(bytes, ..)| HEADER + bytes.len()).sum());
        let mut held = 0;
        // Each append with its place in the group; `None` for one too large for a frame, of which nothing is written.
        let placed: Vec<_> = appends.into_iter().map(|(bytes, ack, owner)| {
            let fits = self.largest.is_none_or(|largest| bytes.len() <= largest);
            let place = u32::try_from(frames.len()).ok().filter(|_| fits).and_then(|before| frame_in_group(&bytes, before).ok()).map(|frame| {
                frames.extend_from_slice(&frame);
                held += 1;
                held - 1
            });
            (place, ack, owner)
        }).collect();
        let first = self.seq;
        let written = match &self.poisoned {
            Some(why) => Err(format!("the journal is poisoned by an earlier failed append and refuses until it is reopened and repaired: {why}")),
            None if held == 0 => Ok(()),
            None => match self.write_frames(&frames) {
                Ok(()) => {
                    self.seq += held;
                    Ok(())
                }
                Err(e) => {
                    self.poisoned = Some(format!("seq {first}: {e}"));
                    Err(e.to_string())
                }
            },
        };
        // Every share of the ownership before any answer: the caller answered first must find the file as free as the last.
        let (answers, owners): (Vec<_>, Vec<_>) = placed.into_iter().map(|(place, ack, owner)| ((place, ack), owner)).unzip();
        drop(owners);
        for (place, ack) in answers {
            let answer = match (&written, place) {
                (Err(why), _) => Err(why.clone()),
                (Ok(()), None) => Err("record too large".to_string()),
                (Ok(()), Some(place)) => Ok((first + place, LocalDurability::OnDisk)),
            };
            // The caller may have timed out and gone; that is their `DeliveryUnknown`, and from
            // here the record is on disk regardless.
            let _ = ack.send(answer);
        }
    }

    /// Write whole frames, with one write, and fsync them. One write, so that a failure leaves at most one frame without its body, at
    /// the end, where a reopen finds it. `fault`, set only by a test, turns this call into a short write
    /// followed by an error — the failure shape a full disk or a pulled cable produces.
    fn write_frames(&mut self, frames: &[u8]) -> std::io::Result<()> {
        use std::io::Write as _;
        if self.fault.as_deref().is_some_and(|f| f.swap(false, std::sync::atomic::Ordering::SeqCst)) {
            self.file.write_all(&frames[..4])?;
            return Err(std::io::Error::other("injected write failure after a partial frame"));
        }
        // `OnDisk` is a claim, and this is what makes it true. Without it the receipt would say
        // durable and mean "in the page cache".
        let Self { file, path, which, hold, disk, sync_takes, .. } = self;
        disk.at_the_disk(|| {
            file.write_all(frames)?;
            if let Some(hold) = hold {
                wait_at(hold);
            }
            match sync_takes {
                Some(takes) => std::thread::sleep(*takes),
                None => file.sync_data()?,
            }
            // On disk, and under the name a start reads? A file moved away, or another in its place, takes the records with it.
            there(path, which.get())
        })?;
        note(self.trace.as_ref(), "append.sync", &self.path);
        Ok(())
    }

    fn rewrite(&mut self, keep: &mut KeepRecord) -> Result<RewriteOutcome, String> {
        if let Some(why) = &self.poisoned {
            return Err(format!("the journal is poisoned by an earlier failure and refuses until it is reopened and repaired: {why}"));
        }
        let Self { path, file, disk, which, trace, crash, .. } = self;
        match disk.at_the_disk(|| rewrite_file(path, file, which, keep, trace.as_ref(), crash.as_deref())) {
            Ok(done) => {
                self.seq = done.kept;
                Ok(RewriteOutcome::Done(done))
            }
            Err(RewriteError { poison: false, why }) => Ok(RewriteOutcome::Unchanged(why)),
            Err(RewriteError { poison: true, why }) => {
                self.poisoned = Some(format!("compaction: {why}"));
                Err(why)
            }
        }
    }
}

/// Why a rewrite did not finish, and whether the writer may go on appending.
struct RewriteError {
    /// The journal's name may now be the new file while the open handle is the old one: no append is safe.
    poison: bool,
    why: String,
}

/// Where a test stops a rewrite, as a crash would: `1` after the temporary is written and synced, before the rename;
/// `2` after the rename, before the directory sync and the reopen. `3` stops nothing ([`renumber`]). Production passes none.
type CrashAt = std::sync::atomic::AtomicU8;

/// What [`Journal::open_anew`] is given beside the path: the records, whether anybody waits, and which file is to be replaced.
type Anew<'a> = (&'a [Vec<u8>], &'a std::sync::atomic::AtomicBool, &'a Arc<Which>);

/// A file's device and inode; `None` on a platform that does not say (not Unix), where a journal is known by its name only.
type FileId = Option<(u64, u64)>;

#[cfg(unix)]
fn id_of(file: &std::fs::Metadata) -> FileId {
    use std::os::unix::fs::MetadataExt as _;
    Some((file.dev(), file.ino()))
}
#[cfg(not(unix))]
fn id_of(_: &std::fs::Metadata) -> FileId {
    None
}

/// Which file a journal is: the one its writer has open, set again with each rename of its own.
#[derive(Default)]
pub(crate) struct Which(std::sync::Mutex<FileId>);

impl Which {
    fn get(&self) -> FileId {
        *self.0.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }
    fn set(&self, id: FileId) {
        *self.0.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = id;
    }
}

fn another(path: &Path) -> std::io::Error {
    std::io::Error::other(format!("another file is there, not the one this journal wrote to ({}): is its volume mounted?", path.display()))
}

/// That the journal at `path` is there and is `which`: asked before it is replaced, and before a record in it is said to be on disk.
fn there(path: &Path, which: FileId) -> std::io::Result<()> {
    if let Ok(file) = std::fs::metadata(path)
        && file.is_file()
    {
        return if which.is_none() || id_of(&file) == which { Ok(()) } else { Err(another(path)) };
    }
    let what = if path.parent().is_some_and(Path::is_dir) { "the journal is" } else { "the journal's directory is" };
    Err(std::io::Error::new(std::io::ErrorKind::NotFound, format!("{what} not there ({}): is its volume mounted?", path.display())))
}

/// Write `records` as a journal beside the one at `path`, synced, for a rename over it; the file's name, and which it is. Nothing is left
/// where it fails.
fn write_beside(path: &Path, records: &[Vec<u8>], trace: Option<&Trace>) -> std::io::Result<(PathBuf, FileId)> {
    use std::io::Write as _;
    let tmp = compact_path(path);
    let written = (|| -> std::io::Result<FileId> {
        let mut out = for_its_owner(std::fs::OpenOptions::new().create(true).write(true).truncate(true)).open(&tmp)?;
        close_to_others(&out, &tmp);
        for r in records {
            out.write_all(&frame(r)?)?;
        }
        // The new journal's bytes are durable before its name is: a rename of an unsynced file can survive a power
        // loss as a name for nothing.
        out.sync_all().map(|()| note(trace, "compact.sync", &tmp))?;
        Ok(id_of(&out.metadata()?))
    })();
    let id = written.inspect_err(|_| drop(std::fs::remove_file(&tmp)))?;
    Ok((tmp, id))
}

/// The compaction itself ([`Journal::rewrite`]), run by the writer between appends.
fn rewrite_file(
    path: &Path,
    file: &mut std::fs::File,
    which: &Which,
    keep: &mut KeepRecord,
    trace: Option<&Trace>,
    crash: Option<&CrashAt>,
) -> Result<Rewritten, RewriteError> {
    let unchanged = |e: std::io::Error| RewriteError { poison: false, why: e.to_string() };
    // Only the file this writer writes to: another of that name, under the mount point of an unmounted volume, is not its to replace.
    there(path, which.get()).map_err(unchanged)?;
    let records = read_journal(path).map_err(unchanged)?;
    let total = records.len() as u64;
    let live: Vec<Vec<u8>> = records.into_iter().filter(|r| keep(r)).collect();
    let done = Rewritten { kept: live.len() as u64, dropped: total - live.len() as u64 };
    if done.dropped == 0 {
        return Ok(done);
    }
    let (tmp, fresh) = write_beside(path, &live, trace).map_err(unchanged)?;
    let stopped = |at: u8| crash.is_some_and(|c| c.load(std::sync::atomic::Ordering::SeqCst) == at);
    if stopped(1) {
        return Err(RewriteError { poison: true, why: "a test stopped the compaction before its rename".into() });
    }
    if let Err(e) = there(path, which.get()).and_then(|()| std::fs::rename(&tmp, path)) {
        let _ = std::fs::remove_file(&tmp);
        return Err(unchanged(e));
    }
    which.set(fresh);
    note(trace, "compact.rename", path);
    #[cfg(test)]
    renumber(path, crash).map_err(|e| RewriteError { poison: true, why: e.to_string() })?;
    // From here the journal's name is the new file and `file` is the old one: any failure poisons the writer.
    let replaced = |e: std::io::Error| RewriteError { poison: true, why: e.to_string() };
    if stopped(2) {
        return Err(RewriteError { poison: true, why: "a test stopped the compaction after its rename".into() });
    }
    fsync_parent(path, trace).map_err(replaced)?;
    let opened = std::fs::OpenOptions::new().append(true).open(path).map_err(replaced)?;
    // What the open file says: a network filesystem may give a file another inode with another name, and the journal is no less this one.
    which.set(id_of(&opened.metadata().map_err(replaced)?));
    *file = opened;
    Ok(done)
}

/// Remove the temporary a compaction left when it stopped before its rename, and sync the directory so the removal
/// holds. Absent is the usual case and touches nothing.
fn remove_stale_compaction(path: &Path, trace: Option<&Trace>) -> std::io::Result<()> {
    let tmp = compact_path(path);
    match std::fs::remove_file(&tmp) {
        Ok(()) => {
            tracing::warn!(journal = %path.display(), "journal: removed the temporary of a compaction that stopped before its rename; the journal is as it was");
            fsync_parent(path, trace)
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        // Something this journal did not leave (not a file, or not removable): no reason to refuse the journal's own
        // open. A later compaction truncates it or fails unchanged, by name.
        Err(e) => {
            tracing::warn!(journal = %path.display(), error = %e, "journal: a leftover compaction temporary could not be removed; left in place");
            Ok(())
        }
    }
}

/// An in-memory journal's records, by sequence number ([`Journal::in_memory`]).
#[cfg(test)]
type InMemoryRecords = Arc<papaya::HashMap<u64, Vec<u8>>>;

// Test-only helpers live in their own `impl` block, gated at the top level — not as `#[cfg(test)]`
// items inside the production `impl`. The forbidden-call check skips from a `#[cfg(test)]` to the
// next brace at column 0, so a gated *inner* item would hide the rest of the enclosing block from
// it: `append`'s timeout went uncounted the first time these were written inline.
#[cfg(test)]
impl Journal {
    /// A journal whose writer accepts nothing, so every append ends as
    /// [`DeliveryUnknown`](JournalError::DeliveryUnknown).
    ///
    /// It exists because a failing journal is otherwise very hard to arrange from outside this
    /// module — the behaviour that matters (does the *caller* refuse?) lives with the caller.
    pub(crate) fn stalled(stream: &'static str) -> Arc<Self> {
        let (tx, mut rx) = mpsc::channel::<Msg>(4);
        tokio::spawn(async move {
            while let Some(Msg::Append { ack, .. }) = rx.recv().await {
                drop(ack);
            }
        });
        Arc::new(Self { tx, stream, path: PathBuf::from("<stalled>"), lock: None, waits: WaitLog::default(), ack_timeout_ms: default_bound(), disk: Arc::default(), which: Arc::default(), not_the_disk: Default::default(), truncated_at_open: None, cut_told: Default::default() })
    }

    /// A journal whose queue has no room, so every append ends as [`Saturated`](JournalError::Saturated).
    pub(crate) fn full(stream: &'static str) -> Arc<Self> {
        let j = Self::stalled(stream);
        let (tx, rx) = mpsc::channel::<Msg>(1);
        // Kept, and never read: one message fills it.
        std::mem::forget(rx);
        let (ack, _) = oneshot::channel();
        let _ = tx.try_send(Msg::Append { bytes: Vec::new(), ack, owner: None });
        Arc::new(Self { tx, ..Arc::into_inner(j).expect("just made") })
    }

    /// **A journal whose disk is never slow** (#926): its writer keeps each record in memory and
    /// acknowledges it at once, in order, with the next sequence number — no file, no fsync. A
    /// rewrite is answered [`RewriteOutcome::Unchanged`].
    ///
    /// For tests whose subject is **not** durability — the fleet-history tests, whose verdicts are
    /// decided on the journal's acknowledged records and so, with a real file, on fsync finishing
    /// inside [`ACK_TIMEOUT`]. Its acknowledgement says [`LocalDurability::OnDisk`], which is a
    /// stand-in, not a claim: **never use it where durability, ordering on disk or a lost
    /// acknowledgement is the subject.** Those are tested on real files in this module's tests and
    /// with [`Journal::stalled`].
    ///
    /// Its path is `<in-memory:N>`, unique per journal and never a file, so a reader of the path
    /// finds nothing (`HistoryIndex::load` reads that as an empty history); the records are read
    /// with [`Journal::in_memory_records`].
    pub(crate) fn in_memory(stream: &'static str) -> Arc<Self> {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let path = PathBuf::from(format!("<in-memory:{}>", NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)));
        let records: InMemoryRecords = Arc::new(papaya::HashMap::new());
        Self::in_memory_registry().pin().insert(path.clone(), Arc::clone(&records));
        let (tx, mut rx) = mpsc::channel::<Msg>(QUEUE_DEPTH);
        tokio::spawn(async move {
            let mut seq = 0u64;
            while let Some(msg) = rx.recv().await {
                match msg {
                    Msg::Append { bytes, ack, .. } => {
                        // Stored before the acknowledgement, as a real append is on disk before it: a
                        // reader after an `Ok` finds the record.
                        records.pin().insert(seq, bytes);
                        let _ = ack.send(Ok((seq, LocalDurability::OnDisk)));
                        seq += 1;
                    }
                    Msg::Rewrite { ack, .. } => {
                        let _ = ack.send(Ok(RewriteOutcome::Unchanged("an in-memory journal is never rewritten".into())));
                    }
                }
            }
        });
        Arc::new(Self { tx, stream, path, lock: None, waits: WaitLog::default(), ack_timeout_ms: default_bound(), disk: Arc::default(), which: Arc::default(), not_the_disk: Default::default(), truncated_at_open: None, cut_told: Default::default() })
    }

    /// The records an [`in_memory`](Self::in_memory) journal has acknowledged, in sequence order;
    /// `None` for any other journal.
    pub(crate) fn in_memory_records(&self) -> Option<Vec<Vec<u8>>> {
        let registry = Self::in_memory_registry().pin();
        let records = registry.get(&self.path)?.pin();
        let mut ordered: Vec<(u64, Vec<u8>)> = records.iter().map(|(s, b)| (*s, b.clone())).collect();
        ordered.sort_unstable_by_key(|(s, _)| *s);
        Some(ordered.into_iter().map(|(_, b)| b).collect())
    }

    /// Every in-memory journal's records, by its path. A test-only registry (papaya, insert-only, so
    /// it needs no lock-order row), kept out of the production struct.
    fn in_memory_registry() -> &'static papaya::HashMap<PathBuf, InMemoryRecords> {
        static REGISTRY: std::sync::OnceLock<papaya::HashMap<PathBuf, InMemoryRecords>> = std::sync::OnceLock::new();
        REGISTRY.get_or_init(papaya::HashMap::new)
    }

    /// A real journal whose writer fails the next append **after writing part of its frame**
    /// whenever `fault` is set (and clears it). How a test arranges the one failure the production
    /// path cannot otherwise be made to produce on demand: a short write followed by an error.
    pub(crate) fn open_with_fault(
        path: impl AsRef<Path>,
        stream: &'static str,
        fault: Arc<std::sync::atomic::AtomicBool>,
    ) -> Result<Arc<Self>, std::io::Error> {
        Self::open_inner(path.as_ref(), stream, Hooks { fault: Some(fault), ..Hooks::default() })
    }

    /// A real journal with both append hooks (#1088): `fault` as [`open_with_fault`](Self::open_with_fault), and
    /// `stall`, a count of appends the writer drops unanswered without writing — each ends as
    /// [`DeliveryUnknown`](JournalError::DeliveryUnknown) at once, and the next append is written as usual. Unlike
    /// [`stalled`](Self::stalled), the writer recovers. **Precedence when both are set:** the stall is checked first,
    /// so a stalled append writes nothing and leaves `fault` set for the next append that is not stalled.
    #[cfg_attr(not(feature = "compliance"), allow(dead_code))] // its caller, the audit head journal, is under `compliance`
    pub(crate) fn open_with_hooks(
        path: impl AsRef<Path>,
        stream: &'static str,
        fault: Option<Arc<std::sync::atomic::AtomicBool>>,
        stall: Option<Arc<std::sync::atomic::AtomicU32>>,
    ) -> Result<Arc<Self>, std::io::Error> {
        Self::open_inner(path.as_ref(), stream, Hooks { fault, stall, ..Hooks::default() })
    }

    /// A real journal that reports the storage steps it takes, in order, on `trace`: `dir.sync`
    /// for each directory whose new entry `open` synced, `parent.sync` for the directory holding
    /// the journal file, `append.sync` after each append's `sync_data`. The journal's syncs go
    /// through `std::fs`, not the sim seam, so this is the ordering witness (R6).
    pub(crate) fn open_traced(
        path: impl AsRef<Path>,
        stream: &'static str,
        trace: Trace,
    ) -> Result<Arc<Self>, std::io::Error> {
        Self::open_inner(path.as_ref(), stream, Hooks { trace: Some(trace), ..Hooks::default() })
    }

    /// A real journal whose next rewrite stops where `crash` says ([`CrashAt`]), reporting its storage steps on
    /// `trace`: how the compaction's two crash windows are arranged.
    pub(crate) fn open_with_crash(
        path: impl AsRef<Path>,
        stream: &'static str,
        crash: Arc<CrashAt>,
        trace: Option<Trace>,
    ) -> Result<Arc<Self>, std::io::Error> {
        Self::open_inner(path.as_ref(), stream, Hooks { trace, crash: Some(crash), ..Hooks::default() })
    }

    /// A real journal whose next sync waits in the disk's place until the test lets it go ([`HeldSync`]).
    pub(crate) fn open_with_held_sync(
        path: impl AsRef<Path>, stream: &'static str, hold: Arc<HeldSync>,
    ) -> Result<Arc<Self>, std::io::Error> {
        Self::open_inner(path.as_ref(), stream, Hooks { hold: Some(hold), ..Hooks::default() })
    }

    /// A real journal whose every sync is a wait of `takes`.
    #[cfg_attr(not(all(feature = "gateway", feature = "tls", feature = "compliance")), allow(dead_code))] // the evidence door's tests
    pub(crate) fn open_with_slow_sync(
        path: impl AsRef<Path>, stream: &'static str, takes: std::time::Duration,
    ) -> Result<Arc<Self>, std::io::Error> {
        Self::open_inner(path.as_ref(), stream, Hooks { sync_takes: Some(takes), ..Hooks::default() })
    }

    /// The replay-seam stream this journal records under. Production never asks a journal its
    /// stream; it names one at `open`.
    pub(crate) fn stream(&self) -> &'static str {
        self.stream
    }
}

/// What a test can attach to a real journal: a fault for the next append, a count of appends to drop
/// unanswered, and a channel the storage steps are reported on in order. Production attaches none.
#[derive(Default)]
pub(crate) struct Hooks {
    fault: Option<Arc<std::sync::atomic::AtomicBool>>,
    /// Appends the writer drops unanswered, writing nothing, while it is above 0 (each decrements it): a lost
    /// acknowledgement from a writer that is not poisoned (#1088).
    stall: Option<Arc<std::sync::atomic::AtomicU32>>,
    trace: Option<Trace>,
    /// Where a rewrite stops as a crash would ([`CrashAt`]).
    crash: Option<Arc<CrashAt>>,
    /// A disk that does not answer: each sync waits for it.
    hold: Option<Arc<HeldSync>>,
    /// Every append under a sync of its own, for a measurement of what a group saves.
    alone: bool,
    /// Each sync is a wait of this length instead: a disk of a known speed, for a measurement.
    sync_takes: Option<std::time::Duration>,
    /// The largest record a frame takes, in place of the 4 GiB its length can say.
    largest: Option<usize>,
}

#[cfg(all(test, feature = "compliance"))]
impl Hooks {
    /// The two append hooks, for a journal another module opens.
    pub(crate) fn on_append(fault: Option<Arc<std::sync::atomic::AtomicBool>>, stall: Option<Arc<std::sync::atomic::AtomicU32>>) -> Self {
        Self { fault, stall, ..Self::default() }
    }
}

/// A disk that takes a frame and does not answer its sync until told to: `HELD` when set, `REACHED` once a sync waits at
/// it, `0` to let it go, `ONE_THROUGH` to let this one go and hold the next. The wait blocks its thread, as the system call would, for at most ten seconds.
pub(crate) type HeldSync = std::sync::atomic::AtomicU8;
pub(crate) const HELD: u8 = 1;
pub(crate) const REACHED: u8 = 2;
/// Let the sync that waits go, and hold the next one.
pub(crate) const ONE_THROUGH: u8 = 3;

pub(crate) fn wait_at(hold: &HeldSync) {
    use std::sync::atomic::Ordering::SeqCst;
    if hold.load(SeqCst) == 0 {
        return;
    }
    hold.store(REACHED, SeqCst);
    for _ in 0..10_000 {
        if hold.load(SeqCst) == 0 || hold.compare_exchange(ONE_THROUGH, HELD, SeqCst, SeqCst).is_ok() {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
}

/// Give the file at `path` another number under its name, where `crash` is `3`: what some network and overlay file systems do at a rename.
#[cfg(test)]
fn renumber(path: &Path, crash: Option<&CrashAt>) -> std::io::Result<()> {
    if crash.is_none_or(|c| c.load(std::sync::atomic::Ordering::SeqCst) != 3) {
        return Ok(());
    }
    let copy = path.with_extension("renumbered");
    std::fs::copy(path, &copy)?;
    std::fs::rename(&copy, path)
}

/// Report one storage step to a test's trace, if one is attached.
fn note(trace: Option<&Trace>, op: &'static str, dir: &Path) {
    if let Some(t) = trace {
        let _ = t.send((op, dir.to_path_buf()));
    }
}

/// A test's trace: each storage step, with the directory it synced (or the file, for an append).
type Trace = std::sync::mpsc::Sender<(&'static str, PathBuf)>;

/// Take the exclusive OS lock on `<path>.lock` — the same [`OwnershipLock`] the KV WAL holds, so a
/// second owner of either file is refused the same way. Held by the handle for its lifetime;
/// released by the OS when it closes, including when the process dies.
fn acquire_ownership(path: &Path) -> std::io::Result<OwnershipLock> {
    OwnershipLock::acquire(path)
}

/// Fsync the directory holding `path`, so the file's entry — created, or truncated — survives a
/// crash the way the file does.
///
/// A test's trace is told `parent.sync` from inside the sync, once it has returned — so the witness
/// records the call itself, and removing a call fails it (#718's review, finding 1).
fn fsync_parent(path: &Path, trace: Option<&Trace>) -> std::io::Result<()> {
    mycelium_core::persistence::sync_parent_dir_observed(path, &mut |d| note(trace, "parent.sync", d))
}

/// A file these `options` make is its owner's alone to read and write, where the platform has modes: a journal names who did what, and in
/// some of them stands what a caller sent.
fn for_its_owner(options: &mut std::fs::OpenOptions) -> &mut std::fs::OpenOptions {
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(options, 0o600);
    options
}

/// The same for a file that was there already, which an earlier release left readable by every user of the machine. One whose mode cannot be changed is
/// logged and used: refusing it would keep the node from starting over a file system without modes.
fn close_to_others(file: &std::fs::File, path: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let Ok(mode) = file.metadata().map(|m| m.permissions().mode()) else { return };
        if mode & 0o077 != 0
            && let Err(e) = file.set_permissions(std::fs::Permissions::from_mode(0o600))
        {
            tracing::warn!(journal = %path.display(), mode = format!("{:o}", mode & 0o777), error = %e, "journal: other users of this machine may read this file, and its mode could not be changed");
        }
    }
    #[cfg(not(unix))]
    let _ = (file, path);
}

/// Put `contents` in the place of the file at `path`, whole or not at all: written beside it, synced, renamed over it, and the
/// directory synced. `0600`, as the journals beside it are.
#[cfg(feature = "tls")]
pub(super) fn replace_file(path: &Path, contents: &[u8]) -> std::io::Result<()> {
    use std::io::Write as _;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("tmp");
    let mut file = for_its_owner(std::fs::OpenOptions::new().write(true).create(true).truncate(true)).open(&tmp)?;
    file.write_all(contents)?;
    file.sync_all()?;
    std::fs::rename(&tmp, path)?;
    fsync_parent(path, None)
}

/// What stands before each record, little-endian:
///
/// | Bytes | What |
/// |---|---|
/// | 8 | [`MARKER`] |
/// | 4 | the record's length |
/// | 4 | how many bytes of its **group** stand before this frame (31 bits), and in the top bit whether the record is laid out in hex ([`IN_HEX`]) |
/// | 4 | the start of the SHA-256 of those eight |
/// | 8 | the start of the SHA-256 of the record |
///
/// The length has a sum of its own, or a changed one would read as a frame the file does not complete, and `open` would cut away all that follows. A group is the
/// frames one sync makes durable together; each append is one of its own, so the field is 0. It is there for a reader to tell the last group, which a power
/// loss can leave with a hole in it, from an earlier one, which was synced.
const HEADER: usize = 28;

/// **Where this stands in a journal, a frame begins**, whoever chose what the records say: [`frame`] sees to it. Its first byte is in it once, so the end of
/// one frame and the start of the next form none.
const MARKER: [u8; 8] = *b"\xffMYCJNL\x01";

/// Whether `file` begins as a journal does.
pub(crate) fn begins_as_one(file: &[u8]) -> bool {
    file.starts_with(&MARKER)
}

/// The record is laid out in hex, twice as long: laid out as it is, it would have put a [`MARKER`] into the frame. It is not refused for that. Certificates are in
/// these journals, whose owners choose a part of them, and one could keep the revocation of its key out of the journal.
const IN_HEX: u32 = 1 << 31;

/// A record as the file holds it: **the one place that lays a frame out**, for an append, a compaction and a journal started anew.
pub(crate) fn frame(bytes: &[u8]) -> std::io::Result<Vec<u8>> {
    frame_in_group(bytes, 0)
}

/// [`frame`], with `before` bytes of its group before it.
fn frame_in_group(bytes: &[u8], before: u32) -> std::io::Result<Vec<u8>> {
    let len = u32::try_from(bytes.len()).ok().filter(|_| before < IN_HEX).ok_or_else(|| std::io::Error::other("record too large"))?;
    let laid_out = |field: u32, body: &[u8]| {
        let head = [len.to_le_bytes(), field.to_le_bytes()].concat();
        [&MARKER[..], &head, &Sha256::digest(&head)[..4], &Sha256::digest(bytes)[..8], body].concat()
    };
    let plain = laid_out(before, bytes);
    // In all of the frame: the end of the header and the first bytes of the record could form one together.
    if !plain[1..].windows(MARKER.len()).any(|w| w == MARKER) {
        return Ok(plain);
    }
    let hex: Vec<u8> = bytes.iter().flat_map(|b| [b >> 4, b & 15]).map(|n| b"0123456789abcdef"[n as usize]).collect();
    Ok(laid_out(before | IN_HEX, &hex))
}

/// What a header says.
#[derive(Clone, Copy)]
struct Head {
    /// The record's length.
    len: usize,
    /// How many bytes of its group stand before the header.
    before: u32,
    in_hex: bool,
    sum: [u8; 8],
}

impl Head {
    /// The header at `offset`, if it is what was written. No group begins before the file does.
    fn read(header: &[u8; HEADER], offset: u64) -> Option<Self> {
        let of = |at: usize| u32::from_le_bytes(header[at..at + 4].try_into().expect("four bytes"));
        let good = header[..8] == MARKER && Sha256::digest(&header[8..16])[..4] == header[16..20] && u64::from(of(12) & !IN_HEX) <= offset;
        good.then(|| Self { len: of(8) as usize, before: of(12) & !IN_HEX, in_hex: of(12) & IN_HEX != 0, sum: header[20..].try_into().expect("eight bytes") })
    }

    /// How many bytes of the file the record takes.
    fn takes(&self) -> usize {
        if self.in_hex { self.len.saturating_mul(2) } else { self.len }
    }

    /// The record itself, if it is what was written.
    fn record(&self, stored: Vec<u8>) -> Option<Vec<u8>> {
        let record = if self.in_hex {
            let digit = |b: u8| (b as char).to_digit(16).filter(|_| !b.is_ascii_uppercase()).map(|d| d as u8);
            stored.chunks(2).map(|two| Some(digit(two[0])? << 4 | digit(*two.get(1)?)?)).collect::<Option<Vec<u8>>>()?
        } else {
            stored
        };
        (Sha256::digest(&record)[..8] == self.sum).then_some(record)
    }
}

/// The header of record `seq`, at `offset`, of a file of `file_len` bytes; `f` stands behind it then. `None` where the complete frames end there: at the end of the
/// file, or at a torn tail.
fn next_head(f: &mut (impl std::io::Read + std::io::Seek), path: &Path, seq: u64, offset: u64, file_len: u64) -> std::io::Result<Option<Head>> {
    let mut header = [0u8; HEADER];
    let there = file_len.saturating_sub(offset).min(HEADER as u64) as usize;
    f.seek(std::io::SeekFrom::Start(offset))?;
    match f.read_exact(&mut header[..there]) {
        Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(None),
        read => read?,
    }
    let begun = &header[..there.min(MARKER.len())];
    if there < HEADER && MARKER.starts_with(begun) {
        return Ok(None);
    }
    match Head::read(&header, offset).filter(|_| there == HEADER) {
        // The writer appends a header and then exactly the bytes it promises, so one the file cannot satisfy is a torn tail. Asked before
        // anything is allocated for it.
        Some(head) => Ok(record_fits(head.takes(), offset, file_len).then_some(head)),
        None => torn_tail_or_damage(f, path, seq, offset, offset + HEADER as u64).map(|()| None),
    }
}

/// The least that a disk writes or leaves out: a part of a write that never arrived reads as zeros from its start, or from a multiple of
/// this, to the next one.
const SECTOR: u64 = 512;

/// **What a frame that is not good means**, for the open and for a reader alike: `Ok` where it was never acknowledged, `Err` for damage. The frame begins
/// at `offset`, and `end` is where it ends, or its header where that is not good.
///
/// **Never acknowledged: a part of the last group that never arrived.** A group is written at once and answered after its sync. A power loss before that can
/// leave the file at its new length with a hole in it, which reads as zeros, and good frames behind the hole. So both are asked for: zeros where the
/// frame should be, and that no frame of a later group stands behind it. A later group was begun only after this one was synced, and
/// then its zeros are damage to records that were acknowledged.
///
/// **What the records say decides nothing here.** The search takes for a frame only what begins with a [`MARKER`], which stands in no record. So nobody
/// who chooses a record can put a later group behind a hole, which would keep the node from starting. Nor can he make later groups
/// disappear, which would have acknowledged records cut away.
///
/// **The price:** an acknowledged record of the last group, or the one last record, whose end the disk turned into zeros later looks the same, and is
/// cut. So is one with a changed byte that holds a whole sector of zeros of its own. So each cut is told, with its place and length, in the log and in the audit.
fn torn_tail_or_damage(f: &mut (impl std::io::Read + std::io::Seek), path: &Path, seq: u64, offset: u64, end: u64) -> std::io::Result<()> {
    if hole(f, offset, end)? && !a_later_group_follows(f, offset)? {
        return Ok(());
    }
    Err(damaged(path, seq, offset))
}

/// Whether a part of the frame at `offset` never arrived: zeros up to the end of a sector or of the file, and that from
/// - the frame's start, or a sector's start within it;
/// - the end of a good header, `end` being then the end of the record;
/// - within a header that is not good, if it begins as one and its last eight bytes are zeros too, which no header's are.
fn hole(f: &mut (impl std::io::Read + std::io::Seek), offset: u64, end: u64) -> std::io::Result<bool> {
    use std::io::Read as _;
    // `at` to the end of its sector.
    let mut rest = |at: u64| -> std::io::Result<Vec<u8>> {
        let mut rest = Vec::new();
        f.seek(std::io::SeekFrom::Start(at))?;
        std::io::Read::take(&mut *f, SECTOR - at % SECTOR).read_to_end(&mut rest)?;
        Ok(rest)
    };
    let zeros = |bytes: &[u8]| !bytes.is_empty() && bytes.iter().all(|b| *b == 0);
    let head = offset + HEADER as u64;
    if end > head && zeros(&rest(head)?) {
        return Ok(true);
    }
    if end == head {
        let mut header = rest(offset)?;
        if header.len() < HEADER {
            header.extend(rest(offset + header.len() as u64)?);
        }
        let begun = header.iter().rposition(|b| *b != 0).map_or(0, |last| last + 1);
        if begun <= HEADER - 8 && header.len() > begun && header[..begun.min(MARKER.len())] == MARKER[..begun.min(MARKER.len())] {
            return Ok(true);
        }
    }
    let mut at = offset;
    while at < end {
        if zeros(&rest(at)?) {
            return Ok(true);
        }
        at = (at / SECTOR + 1) * SECTOR;
    }
    Ok(false)
}

/// Whether a good frame behind `offset` belongs to a group that began behind it. It is looked for to the end of the file, a piece at a time: a hole
/// can be as long as the largest record.
fn a_later_group_follows(f: &mut (impl std::io::Read + std::io::Seek), offset: u64) -> std::io::Result<bool> {
    use std::io::Read as _;
    const PIECE: u64 = 1024 * 1024;
    // What is read and not yet searched, from byte `at` of the file.
    let (mut at, mut piece) = (offset + 1, Vec::new());
    loop {
        f.seek(std::io::SeekFrom::Start(at + piece.len() as u64))?;
        let read = std::io::Read::take(&mut *f, PIECE).read_to_end(&mut piece)?;
        let mut from = 0;
        while let Some(found) = piece[from..].windows(MARKER.len()).position(|w| w == MARKER) {
            let here = from + found;
            let frame = at + here as u64;
            if let Some(header) = piece[here..].first_chunk::<HEADER>()
                && let Some(head) = Head::read(header, frame)
                && frame - u64::from(head.before) > offset
            {
                return Ok(true);
            }
            from = here + 1;
        }
        if read == 0 {
            return Ok(false);
        }
        // A header can lie across two pieces.
        let searched = piece.len().saturating_sub(HEADER - 1);
        piece.drain(..searched);
        at += searched as u64;
    }
}

fn damaged(path: &Path, seq: u64, offset: u64) -> std::io::Error {
    let why = format!(
        "{}: record {seq}, at byte {offset}, is not what was written: the file was changed or the disk is failing, or a release before 3.0 or a later release wrote it. \
         The records before it are good. Nothing was changed; keep the file, and put a good copy in its place or move it away",
        path.display()
    );
    std::io::Error::new(std::io::ErrorKind::InvalidData, why)
}

/// Walk the file frame by frame to its last complete record. A missing file is an empty journal.
///
/// A crash mid-append leaves a torn tail: a header the file holds only part of, a body shorter than its header
/// claims, or a hole in the last group ([`torn_tail_or_damage`]). The scan stops at the first of these and reports where the complete frames end, which is where `open` truncates to.
/// The landing position is computed from the lengths, never from a seek's `Ok` — **seeking past the end of a file is
/// legal and succeeds**, which is how an earlier version counted a torn tail as a record.
///
/// A header that is all there and whose length is not the one that was written is **damage, not a torn tail**, and refuses the open:
/// what follows it is acknowledged records. So is a record of the last group that is not what was written and is no hole. The records before the last
/// group are checked by whoever reads them ([`read_journal_from`]), so an open costs the headers and one group, and not the file.
fn recover(path: &Path) -> std::io::Result<Recovered> {
    let mut f = match std::fs::File::open(path) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Ok(Recovered { records: 0, valid_end: 0, file_len: 0 });
        }
        Err(e) => return Err(e),
    };
    let file_len = f.metadata()?.len();
    let mut records = 0u64;
    let mut pos = 0u64;
    let mut group = JournalCursor::default();
    while let Some(head) = next_head(&mut f, path, records, pos, file_len)? {
        if head.before == 0 {
            group = JournalCursor { offset: pos, seq: records };
        }
        pos += (HEADER + head.takes()) as u64;
        records += 1;
    }
    // The last group's records too: a hole can lie inside one, between two good headers.
    while group.seq < records {
        let page = read_journal_from(path, group, 1, usize::MAX)?;
        if page.entries.is_empty() {
            (records, pos) = (group.seq, group.offset);
        }
        group = page.next;
    }
    Ok(Recovered { records, valid_end: pos, file_len })
}

/// The records of a file as a 2.x node laid them out, a length and the record: for a refusal that says so, and for nothing else. None where the file begins as
/// one of 3.0's, or cannot be read.
#[cfg_attr(not(all(feature = "gateway", feature = "tls")), allow(dead_code))] // the grant journals' refusal
pub(crate) fn read_as_2_x(path: &Path) -> Vec<Vec<u8>> {
    let file = std::fs::read(path).unwrap_or_default();
    let mut left = if file.starts_with(&MARKER) { &[][..] } else { &file[..] };
    let mut records = Vec::new();
    while let Some((len, rest)) = left.split_first_chunk::<4>()
        && let Some((record, rest)) = rest.split_at_checked(u32::from_le_bytes(*len) as usize)
    {
        records.push(record.to_vec());
        left = rest;
    }
    records
}

/// How many length-prefixed records the file already holds — the complete ones.
#[cfg(test)]
fn count_records(path: &Path) -> std::io::Result<u64> {
    Ok(recover(path)?.records)
}

/// Where a reader has got to. Opaque-ish on purpose: an exporter stores it and hands it back.
///
/// The byte offset is what makes resuming cheap — a reader that had to re-walk the file to find its
/// place would get slower for exactly as long as the node kept producing records, which is the
/// wrong shape for something that runs forever.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct JournalCursor {
    /// Byte offset of the next record's header.
    pub offset: u64,
    /// The sequence number the next record will carry.
    pub seq:    u64,
}

/// One record, as a reader sees it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JournalEntry {
    /// Position in this node's journal.
    pub seq:          u64,
    /// The record's content hash — the same value [`Appended::content_hash`] reported when it was
    /// written, which is what lets a reader correlate what it holds with what was cited.
    pub content_hash: [u8; 32],
    /// The record itself.
    pub bytes:        Vec<u8>,
}

/// One page of the journal, and where to resume.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JournalPage {
    /// The records read, in order.
    pub entries: Vec<JournalEntry>,
    /// Where the next read starts. Unchanged from the cursor passed in when nothing was read.
    pub next:    JournalCursor,
    /// Whether the read stopped at a bound rather than at the end of the file — so a caller knows
    /// to come back rather than concluding it is caught up.
    pub more:    bool,
}

/// Read a bounded page of the journal from `cursor`.
///
/// **The exporter's shape** (§6.7's outbox): batch, ship, advance — never re-read from the start,
/// and never hold the whole journal in memory to find the end of it.
///
/// Bounds are the caller's, because only the caller knows what its consumer accepts; both are
/// honoured, and `more` says whether the stop was a bound or the end of the file. A record larger
/// than `max_bytes` is still returned **alone** rather than skipped: silently dropping a record
/// because it is inconveniently large is the failure mode this mechanism exists to avoid.
///
/// **A record that is not what was written is an error**, by its number and place, and the page with it: nothing behind it is read as if it were all.
///
/// A truncated tail ends the page cleanly and leaves the cursor before it. Live, that is a record
/// the writer is still completing, and a later read picks it up. After a crash nothing completes
/// it: the next [`Journal::open`] truncates it before the next append, and the cursor is still
/// right, because the next record lands exactly where the torn one began.
pub fn read_journal_from(
    path: &Path,
    cursor: JournalCursor,
    max_records: usize,
    max_bytes: usize,
) -> std::io::Result<JournalPage> {
    use std::io::Read as _;

    let mut f = match std::fs::File::open(path) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Ok(JournalPage { entries: Vec::new(), next: cursor, more: false });
        }
        Err(e) => return Err(e),
    };
    let file_len = f.metadata()?.len();

    let mut page = JournalPage { entries: Vec::new(), next: cursor, more: false };
    let mut bytes_read = 0usize;
    loop {
        if page.entries.len() >= max_records {
            page.more = true;
            break;
        }
        let Some(head) = next_head(&mut f, path, page.next.seq, page.next.offset, file_len)? else { break };
        let mut stored = vec![0u8; head.takes()];
        if f.read_exact(&mut stored).is_err() {
            // Truncated tail. Leave the cursor before it; the record is not lost, it is not
            // finished.
            break;
        }
        let Some(buf) = head.record(stored) else {
            let end = page.next.offset + (HEADER + head.takes()) as u64;
            torn_tail_or_damage(&mut f, path, page.next.seq, page.next.offset, end)?;
            break;
        };
        // The size bound is checked *after* the first record, so one oversized record still travels
        // rather than wedging the reader forever.
        if !page.entries.is_empty() && bytes_read + buf.len() > max_bytes {
            page.more = true;
            break;
        }
        bytes_read += buf.len();
        page.next = JournalCursor {
            offset: page.next.offset + (HEADER + head.takes()) as u64,
            seq:    page.next.seq + 1,
        };
        page.entries.push(JournalEntry {
            seq:          page.next.seq - 1,
            content_hash: Sha256::digest(&buf).into(),
            bytes:        buf,
        });
    }
    Ok(page)
}

/// Can a record of `want` bytes actually be in this file, given that its length prefix started at
/// `prefix_offset`?
///
/// The writer appends a header with the length and then exactly that many bytes, so a length the file cannot
/// satisfy is a torn or corrupt tail rather than a record. Consulting this **before** allocating is
/// the whole point: `read_exact` would fail on such a record anyway, but only after
/// `vec![0u8; want]` had reserved and zeroed `want` bytes, and `want` is four bytes wide — a single
/// flipped bit in a length prefix asks for up to 4 GiB.
///
/// The journal is node-local, so this is corruption and disk error rather than an attacker. A
/// corrupt journal should be reported by the reader that finds it, not resolved by the allocator.
/// Found by the §12.6 trust-edge fuzz work.
fn record_fits(want: usize, prefix_offset: u64, file_len: u64) -> bool {
    let record_start = prefix_offset.saturating_add(HEADER as u64);
    want as u64 <= file_len.saturating_sub(record_start)
}

/// Read every record back, in order. **An exporter should prefer [`read_journal_from`]** — this
/// one is for tests and for small one-shot inspections, and it reads the whole file into memory.
pub fn read_journal(path: &Path) -> std::io::Result<Vec<Vec<u8>>> {
    let mut out = Vec::new();
    let mut cursor = JournalCursor::default();
    loop {
        let page = read_journal_from(path, cursor, 4096, usize::MAX)?;
        let done = !page.more;
        cursor = page.next;
        out.extend(page.entries.into_iter().map(|e| e.bytes));
        if done {
            break;
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let p = std::env::temp_dir().join(format!("journal-{name}-{}", fastrand::u64(..)));
        let _ = std::fs::remove_dir_all(&p);
        p.join("evidence.log")
    }

    #[tokio::test]
    async fn an_acknowledged_record_is_on_disk_and_its_hash_names_it() {
        let path = temp("roundtrip");
        let j = Journal::open(&path, "test/journal").unwrap();

        let a = j.append(b"first".to_vec()).await.expect("appended");
        let b = j.append(b"second".to_vec()).await.expect("appended");
        assert_eq!(a.durability, LocalDurability::OnDisk);
        assert_eq!((a.seq, b.seq), (0, 1));

        let records = read_journal(&path).unwrap();
        assert_eq!(records, vec![b"first".to_vec(), b"second".to_vec()]);
        // The cited hash is the hash of what actually landed — the property the chain's reference
        // record depends on to mean anything.
        assert_eq!(a.content_hash, <[u8; 32]>::from(Sha256::digest(b"first")));
    }

    /// The test-only in-memory journal (#926) keeps the promises a test that is not about durability relies on: each
    /// append is acknowledged, in order, with seq `0..n`; its records read back in that order; a rewrite changes nothing;
    /// and it is never a file a reader of its path would find.
    #[tokio::test]
    async fn an_in_memory_journal_acknowledges_in_order_and_reads_back_its_records() {
        let j = Journal::in_memory("test/journal");
        let other = Journal::in_memory("test/journal");
        let mut seqs = Vec::new();
        for i in 0..5u8 {
            let a = j.append(vec![i]).await.expect("acknowledged");
            assert_eq!(a.content_hash, <[u8; 32]>::from(Sha256::digest([i])));
            seqs.push(a.seq);
        }
        assert_eq!(seqs, vec![0, 1, 2, 3, 4]);
        assert_eq!(j.in_memory_records(), Some((0..5u8).map(|i| vec![i]).collect()));
        assert_eq!(other.in_memory_records(), Some(vec![]), "each in-memory journal keeps its own records");
        assert_ne!(j.path(), other.path());
        assert!(!j.path().exists(), "an in-memory journal is not a file");
        assert!(matches!(j.rewrite(Box::new(|_| false)).await, Ok(RewriteOutcome::Unchanged(_))));
        assert_eq!(j.in_memory_records().map(|r| r.len()), Some(5), "a rewrite drops nothing");
        assert_eq!(j.append(b"after".to_vec()).await.expect("acknowledged").seq, 5);
        assert_eq!(Journal::stalled("test/journal").in_memory_records(), None);
    }

    /// **Failure 1 of 3.** A full queue is refused, never silently dropped: a dropped evidence
    /// record and a decision nobody made are indistinguishable afterwards.
    #[tokio::test]
    async fn a_full_queue_is_refused_rather_than_dropped() {
        let path = temp("saturation");
        // A writer that never drains, so the queue fills and stays full.
        let (tx, _held) = mpsc::channel::<Msg>(1);
        let j = Journal { tx, stream: "test/journal", path: path.clone(), lock: None, waits: WaitLog::default(), ack_timeout_ms: default_bound(), disk: Arc::default(), which: Arc::default(), not_the_disk: Default::default(), truncated_at_open: None, cut_told: Default::default() };

        // Fill the one slot, then the next append has nowhere to go.
        let first = j.append(b"a".to_vec());
        tokio::pin!(first);
        // Drive it far enough to occupy the slot without awaiting its (never-coming) ack.
        let _ = tokio::time::timeout(std::time::Duration::from_millis(50), &mut first).await;

        assert_eq!(j.append(b"b".to_vec()).await, Err(JournalError::Saturated));
        // Nothing reached the disk, and the caller was told so rather than left to assume.
        assert!(read_journal(&path).unwrap().is_empty());
    }

    /// **Failure 2 of 3.** Persistence failure is reported as failure, and the record is not
    /// claimed. Here the "file" is a directory, so every write fails.
    #[tokio::test]
    async fn a_persistence_failure_is_reported_not_swallowed() {
        let dir = std::env::temp_dir().join(format!("journal-fail-{}", fastrand::u64(..)));
        std::fs::create_dir_all(dir.join("evidence.log")).unwrap();
        // Opening a directory as an append-only file fails on every platform we support.
        let opened = Journal::open(dir.join("evidence.log"), "test/journal");
        assert!(opened.is_err(), "a journal that cannot be opened must not pretend to exist");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// **Failure 3 of 3.** A lost acknowledgement is `DeliveryUnknown`, never `Failed`: the record
    /// may well be on disk, and saying "failed" would claim knowledge nobody has.
    #[tokio::test]
    async fn a_lost_acknowledgement_is_unknown_not_failed() {
        // A writer that accepts the message and then drops the ack channel without replying.
        let j = Journal::stalled("test/journal");
        assert_eq!(j.append(b"x".to_vec()).await, Err(JournalError::DeliveryUnknown));
        assert_eq!(j.stream(), "test/journal");
    }

    #[tokio::test]
    async fn a_restart_resumes_the_sequence_instead_of_renumbering_history() {
        let path = temp("resume");
        let j = Journal::open(&path, "test/journal").unwrap();
        j.append(b"one".to_vec()).await.unwrap();
        j.append(b"two".to_vec()).await.unwrap();
        drop(j);

        let j = Journal::open(&path, "test/journal").unwrap();
        let third = j.append(b"three".to_vec()).await.unwrap();
        assert_eq!(third.seq, 2, "a restart continues the journal, it does not restart it");
        assert_eq!(read_journal(&path).unwrap().len(), 3);
    }

    #[tokio::test]
    async fn a_reader_resumes_from_its_cursor_instead_of_re_reading() {
        let path = temp("cursor");
        let j = Journal::open(&path, "test/journal").unwrap();
        for i in 0..5u8 {
            j.append(vec![b'a' + i]).await.unwrap();
        }

        let first = read_journal_from(&path, JournalCursor::default(), 2, usize::MAX)
            .unwrap();
        assert_eq!(first.entries.len(), 2);
        assert!(first.more, "stopping at a bound must say there is more");
        assert_eq!(first.entries[0].seq, 0);

        let second = read_journal_from(&path, first.next, 2, usize::MAX).unwrap();
        assert_eq!(second.entries.iter().map(|e| e.seq).collect::<Vec<_>>(), vec![2, 3]);

        let third = read_journal_from(&path, second.next, 10, usize::MAX).unwrap();
        assert_eq!(third.entries.len(), 1);
        assert!(!third.more, "reaching the end is not the same as hitting a bound");

        // Caught up: reading again returns nothing and does not move.
        let again = read_journal_from(&path, third.next, 10, usize::MAX).unwrap();
        assert!(again.entries.is_empty());
        assert_eq!(again.next, third.next);
    }

    /// The hash a reader computes is the hash the chain's reference cites — the correlation the
    /// whole split depends on. If these ever diverge, evidence and its chain record stop being
    /// about each other and nobody can tell.
    #[tokio::test]
    async fn the_readers_hash_is_the_one_the_append_acknowledged() {
        let path = temp("hashmatch");
        let j = Journal::open(&path, "test/journal").unwrap();
        let a = j.append(b"decided-1".to_vec()).await.unwrap();
        let b = j.append(b"decided-2".to_vec()).await.unwrap();

        let page =
            read_journal_from(&path, JournalCursor::default(), 10, usize::MAX).unwrap();
        assert_eq!(page.entries[0].content_hash, a.content_hash);
        assert_eq!(page.entries[1].content_hash, b.content_hash);
        assert_eq!((page.entries[0].seq, page.entries[1].seq), (a.seq, b.seq));
    }

    #[tokio::test]
    async fn a_byte_bound_splits_the_page_but_never_drops_a_record() {
        let path = temp("bytebound");
        let j = Journal::open(&path, "test/journal").unwrap();
        for _ in 0..4 {
            j.append(vec![b'x'; 100]).await.unwrap();
        }

        let mut cursor = JournalCursor::default();
        let mut seen = 0;
        loop {
            let page = read_journal_from(&path, cursor, 100, 150).unwrap();
            if page.entries.is_empty() {
                break;
            }
            // 150 bytes fits one 100-byte record, never two.
            assert_eq!(page.entries.len(), 1);
            seen += page.entries.len();
            cursor = page.next;
        }
        assert_eq!(seen, 4, "every record is read, just across more pages");
    }

    /// A record bigger than the caller's byte bound still travels, alone. Skipping it would be the
    /// silent drop the journal exists to make impossible.
    #[tokio::test]
    async fn an_oversized_record_is_returned_alone_rather_than_skipped() {
        let path = temp("oversized");
        let j = Journal::open(&path, "test/journal").unwrap();
        j.append(vec![b'y'; 5000]).await.unwrap();
        j.append(b"small".to_vec()).await.unwrap();

        let page = read_journal_from(&path, JournalCursor::default(), 10, 64).unwrap();
        assert_eq!(page.entries.len(), 1);
        assert_eq!(page.entries[0].bytes.len(), 5000);
        assert!(page.more);
        let next = read_journal_from(&path, page.next, 10, 64).unwrap();
        assert_eq!(next.entries[0].bytes, b"small".to_vec());
    }

    /// A crash landed mid-record. The page ends cleanly *before* it and the cursor does not move
    /// past it, so when the writer finishes the record a later read picks it up.
    #[tokio::test]
    async fn a_truncated_tail_ends_the_page_without_losing_the_record() {
        let path = temp("tornread");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        // One complete record, then a length prefix whose body never arrived.
        let mut bytes = frame(b"one").unwrap();
        bytes.extend_from_slice(&frame(b"hi, all 9").unwrap()[..HEADER + 2]);
        std::fs::write(&path, bytes).unwrap();

        let page =
            read_journal_from(&path, JournalCursor::default(), 10, usize::MAX).unwrap();
        assert_eq!(page.entries.len(), 1);
        assert_eq!(page.entries[0].bytes, b"one".to_vec());
        assert_eq!(page.next.offset, HEADER as u64 + 3, "the cursor stops before the torn record");
    }

    #[tokio::test]
    async fn a_journal_that_does_not_exist_yet_reads_as_empty_not_as_an_error() {
        let path = temp("absent");
        let page =
            read_journal_from(&path, JournalCursor::default(), 10, usize::MAX).unwrap();
        assert!(page.entries.is_empty());
        assert!(!page.more);
    }

    /// Where a crash landed mid-record. The node must still open, still append — refusing to start
    /// would turn a partial write into an outage — **and the append must be readable afterwards**.
    /// The first version of this test asserted only that the append returned `Ok`, which pinned
    /// the F02 defect: the record was acknowledged behind the torn frame and no reader ever
    /// returned it (`docs/plans/realignment-repairs.md` R1).
    #[tokio::test]
    async fn a_truncated_tail_does_not_stop_the_node_from_starting() {
        let path = temp("truncated");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, &frame(b"hi, all 9").unwrap()[..HEADER + 2]).unwrap();

        let j = Journal::open(&path, "test/journal").unwrap();
        let a = j.append(b"after".to_vec()).await.expect("the node appends after a torn tail");
        assert_eq!(a.seq, 0, "the fragment was never a record");
        assert_eq!(read_journal(&path).unwrap(), vec![b"after".to_vec()], "and the append is readable");
    }
}

#[cfg(test)]
#[path = "journal_repair_tests.rs"]
mod repair_tests;


#[cfg(test)]
mod torn_tail_tests {
    use super::*;

    /// Build a journal: `good` as a complete record, then a header claiming `claims` bytes with nothing
    /// behind it — the shape a crash mid-append leaves.
    fn journal_with_torn_tail(dir: &std::path::Path, claims: u32) -> std::path::PathBuf {
        let path = dir.join("journal.log");
        let good = b"the-one-complete-record";
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&frame(good).unwrap());
        bytes.extend_from_slice(&MARKER);
        let head = [claims.to_le_bytes(), [0; 4]].concat();
        bytes.extend_from_slice(&head);
        bytes.extend_from_slice(&Sha256::digest(&head)[..4]);
        bytes.extend_from_slice(&[0; 8]);
        std::fs::write(&path, &bytes).expect("write the journal");
        path
    }

    fn tmpdir(tag: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir()
            .join(format!("mycelium-journal-{tag}-{}-{:?}", std::process::id(), std::thread::current().id()));
        std::fs::create_dir_all(&d).expect("create temp dir");
        d
    }

    /// The two readers agree about how many records a torn journal holds.
    ///
    /// `count_records` decided a record was complete by seeking past it and checking only that the
    /// seek returned `Ok` — but **seeking past the end of a file is legal and succeeds**, so a torn
    /// tail whose length prefix outran the file counted as a record. `read_journal_from` stops *at*
    /// the torn record, so the two disagreed: the next append took a sequence number one higher
    /// than any reader would ever hand out, and a cursor-based exporter reading the journal would
    /// see that seq go missing.
    ///
    /// What this does NOT prove: nothing here says the torn record is recoverable. It is not, and
    /// it should not be — the point is that both readers call it what it is.
    #[test]
    fn a_torn_tail_is_not_counted_as_a_record() {
        let dir = tmpdir("torn");
        let path = journal_with_torn_tail(&dir, 256 * 1024 * 1024);

        let page = read_journal_from(&path, JournalCursor::default(), 4096, usize::MAX)
            .expect("a torn tail is not an error");
        assert_eq!(page.entries.len(), 1, "the file holds exactly one complete record");

        assert_eq!(
            count_records(&path).expect("count"),
            1,
            "count_records must not count a torn tail -- a seek past EOF succeeds, so the \
             landing position has to be checked, not the seek's Ok",
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A length prefix the file cannot satisfy reads as a torn tail rather than an error.
    ///
    /// **What this test does not prove, stated because it is easy to assume otherwise:** it does
    /// *not* detect the allocation itself. Deleting the bound leaves every assertion here passing.
    /// `vec![0u8; want]` goes through `alloc_zeroed`, which the OS satisfies with lazy zero pages —
    /// so a 4 GiB request succeeds instantly, the following `read_exact` fails, and the function
    /// returns exactly what it returns with the bound in place. The observable outcome is identical
    /// by construction; only the allocator sees the difference, and gating that would mean swapping
    /// a counting global allocator into the whole test binary.
    ///
    /// So the bound is gated at the level it can be: [`record_fits`] is tested directly below, and
    /// this test pins the *behaviour* the reader must keep while it is enforced. The call site
    /// itself rests on review. That is a weaker claim than the other tests here make, and it is
    /// written down rather than left to be inferred from a green run.
    #[test]
    fn a_length_the_file_cannot_contain_reads_as_a_torn_tail() {
        let dir = tmpdir("huge");
        let path = journal_with_torn_tail(&dir, u32::MAX);

        let page = read_journal_from(&path, JournalCursor::default(), 4096, usize::MAX)
            .expect("an impossible length is a torn tail, not an error");
        assert_eq!(page.entries.len(), 1, "the one complete record is still returned");
        assert!(!page.more, "there is nothing after the torn tail to come back for");
        assert_eq!(count_records(&path).expect("count"), 1);

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The bound must not refuse a record the file *can* supply, including the last one.
    #[test]
    fn a_record_that_exactly_fills_the_file_is_still_read() {
        let dir = tmpdir("exact");
        let path = dir.join("journal.log");
        let records: [&[u8]; 3] = [b"first", b"second-is-longer", b"third"];
        let mut bytes = Vec::new();
        for r in records {
            bytes.extend_from_slice(&frame(r).unwrap());
        }
        std::fs::write(&path, &bytes).expect("write");

        let page = read_journal_from(&path, JournalCursor::default(), 4096, usize::MAX).expect("read");
        assert_eq!(page.entries.len(), 3, "every record, including the one ending at EOF");
        assert_eq!(
            page.entries.iter().map(|e| e.bytes.as_slice()).collect::<Vec<_>>(),
            records.to_vec(),
            "and their contents, in order",
        );
        assert_eq!(count_records(&path).expect("count"), 3);

        // Reading again from the returned cursor yields nothing and does not error.
        let tail = read_journal_from(&path, page.next, 4096, usize::MAX).expect("read tail");
        assert!(tail.entries.is_empty(), "the cursor after the last record is the end");

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The bound itself, tested where it can actually be falsified.
    ///
    /// Boundary cases both ways: a record that exactly reaches EOF fits, one byte more does not,
    /// and the arithmetic saturates rather than wrapping on a cursor past the end of the file.
    #[test]
    fn a_record_fits_exactly_when_the_file_can_supply_it() {
        // A header at offset 0, then 10 bytes of record: a file of 38 holds it exactly.
        assert!(record_fits(10, 0, 38), "a record ending at EOF fits");
        assert!(!record_fits(11, 0, 38), "one byte past EOF does not");
        assert!(record_fits(0, 0, 28), "an empty record is still a record");

        // Mid-file, after an earlier record.
        assert!(record_fits(5, 20, 53), "a record ending at EOF fits, wherever it starts");
        assert!(!record_fits(6, 20, 53), "and one byte more does not");

        // A cursor at or past the end cannot admit anything, and must not wrap.
        assert!(!record_fits(1, 100, 50), "a prefix beyond EOF admits nothing");
        assert!(!record_fits(1, u64::MAX, 50), "and the arithmetic saturates");
        assert!(!record_fits(usize::MAX, 0, 14), "the widest possible claim is refused");
    }

    /// **A byte that was changed is refused by its place, wherever it is**, and nothing of the file is cut away or read past it. Each byte of three
    /// records in turn: a reader stops at the record it is in, and an open sees it in any header and in the last record.
    #[tokio::test]
    async fn a_changed_byte_is_refused_by_its_place() {
        let dir = tmpdir("changed");
        let path = dir.join("journal.log");
        let records: [&[u8]; 3] = [b"first", b"second", b"third"];
        let good: Vec<u8> = records.iter().flat_map(|r| frame(r).unwrap()).collect();
        let starts = [0, 33, 67];
        for at in 0..good.len() {
            let mut bytes = good.clone();
            bytes[at] ^= 0x04;
            std::fs::write(&path, &bytes).unwrap();
            let hit = starts.iter().rposition(|s| at >= *s).unwrap();
            let named = format!("record {hit}, at byte {}, is not what was written", starts[hit]);
            let read = read_journal(&path).expect_err("read past a changed byte").to_string();
            assert!(read.contains(&named), "byte {at}: {read}");
            if hit == 2 || at - starts[hit] < 20 {
                let open = Journal::open(&path, "test/journal").map(|_| ()).expect_err("opened over a changed byte").to_string();
                assert!(open.contains(&named), "byte {at}: {open}");
                assert_eq!(std::fs::read(&path).unwrap(), bytes, "byte {at}: the file is as it was");
            }
        }
        // A group that would begin before the file.
        std::fs::write(&path, [frame(b"first").unwrap(), frame_in_group(b"second", 34).unwrap()].concat()).unwrap();
        assert!(read_journal(&path).expect_err("read").to_string().contains("record 1, at byte 33"));
        std::fs::write(&path, [frame(b"first").unwrap(), frame_in_group(b"second", 33).unwrap()].concat()).unwrap();
        assert_eq!(read_journal(&path).unwrap().len(), 2);
        // As 2.x wrote it: a length and the record.
        std::fs::write(&path, [&5u32.to_le_bytes()[..], b"first", &6u32.to_le_bytes(), b"second"].concat()).unwrap();
        let old = Journal::open(&path, "test/journal").map(|_| ()).expect_err("opened a journal of 2.x").to_string();
        assert!(old.contains("a release before 3.0 or a later release wrote it"), "{old}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// **Zeros up to the end are a torn tail**: after a power loss the file can have its new length and not what was to stand there. They are cut away and the
    /// journal goes on. Zeros with anything after them are damage, and refused.
    #[tokio::test]
    async fn zeros_up_to_the_end_are_a_torn_tail_and_zeros_before_a_record_are_not() {
        let dir = tmpdir("zeros");
        let path = dir.join("journal.log");
        let good = frame(b"one").unwrap();
        for zeros in [HEADER - 1, HEADER, HEADER + 5, 20_000] {
            for before in [&good[..], &[]] {
                std::fs::write(&path, [before, &vec![0; zeros]].concat()).unwrap();
                let held = usize::from(!before.is_empty());
                assert_eq!(read_journal(&path).unwrap().len(), held, "{zeros} zeros");
                let j = Journal::open(&path, "test/journal").unwrap();
                assert!(j.truncated_at_open());
                assert_eq!(std::fs::metadata(&path).unwrap().len(), before.len() as u64, "{zeros} zeros are gone");
                assert_eq!(j.append(b"next".to_vec()).await.unwrap().seq, held as u64);
                drop(j);
                assert_eq!(read_journal(&path).unwrap().last().unwrap(), b"next");
            }
            if zeros >= HEADER {
                std::fs::write(&path, [&good[..], &vec![0; zeros], &good].concat()).unwrap();
                assert!(Journal::open(&path, "test/journal").is_err_and(|e| e.to_string().contains("record 1, at byte 31")), "{zeros} zeros before a record");
                assert!(read_journal(&path).is_err());
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// **The marker stands where a frame begins and nowhere else, whatever a record says**, and no record is refused for it: one that would put it into its frame
    /// is laid out in hex, reads back as it was, and is cited by its own hash. Each bit of such a frame that is changed is seen.
    #[tokio::test]
    async fn a_marker_in_a_record_makes_no_frame_and_the_record_is_not_refused() {
        assert_eq!(MARKER.iter().filter(|b| **b == MARKER[0]).count(), 1, "it cannot overlap with itself");
        let dir = tmpdir("marker");
        let path = dir.join("journal.log");
        // The record holds one; a whole frame; one that its last bytes begin and the next frame does not end; one near the size of the largest write.
        let forged = frame(b"forged").unwrap();
        let mut large = vec![7u8; mycelium_core::framing::MAX_KV_WRITE_BYTES];
        large[500_000..500_008].copy_from_slice(&MARKER);
        // The end of its own checksum is the marker's first byte, and it begins with the others.
        let across = (0u32..).map(|n| [&MARKER[1..], &n.to_le_bytes()].concat()).find(|r| Sha256::digest(r)[7] == MARKER[0]).unwrap();
        let records: Vec<Vec<u8>> = vec![b"plain".to_vec(), [b"a", &MARKER[..], b"b"].concat(), forged, [b"end", &MARKER[..7]].concat(), large, across, b"last".to_vec()];
        let j = Journal::open(&path, "test/journal").unwrap();
        for r in &records {
            let cited = j.append(r.clone()).await.unwrap().content_hash;
            assert_eq!(cited, <[u8; 32]>::from(Sha256::digest(r)));
        }
        drop(j);
        let file = std::fs::read(&path).unwrap();
        assert_eq!(file.windows(8).filter(|w| *w == MARKER).count(), records.len(), "one a frame");
        assert_eq!(read_journal(&path).unwrap(), records);
        // A page is measured by the records, not by their frames.
        let large_alone = read_journal_from(&path, JournalCursor::default(), 10, records.iter().map(Vec::len).sum()).unwrap();
        assert_eq!((large_alone.entries.len(), large_alone.more), (records.len(), false));
        assert_eq!(large_alone.entries[4].content_hash, <[u8; 32]>::from(Sha256::digest(&records[4])));
        assert_eq!(Journal::open(&path, "test/journal").unwrap().append(b"more".to_vec()).await.unwrap().seq, records.len() as u64);

        let hexed = frame(&records[1]).unwrap();
        assert_eq!(hexed.len(), HEADER + 2 * records[1].len());
        let after = frame(b"after").unwrap();
        for bit in 0..hexed.len() * 8 {
            let mut bytes = hexed.clone();
            bytes[bit / 8] ^= 1 << (bit % 8);
            std::fs::write(&path, [&bytes[..], &after].concat()).unwrap();
            let read = read_journal(&path).expect_err("read past a changed bit").to_string();
            assert!(read.contains("record 0, at byte 0"), "bit {bit}: {read}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
