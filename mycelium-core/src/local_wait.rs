//! The waits a node's own write makes on its own process, bounded, counted and logged (#1152).
//!
//! A write waits here for two things and nothing else: the **WAL writer**'s acknowledgement ([`LocalWait::WalQueue`],
//! [`LocalWait::WalAck`], [`LocalWait::WalSync`]) and room in a **gossip shard's queue** ([`LocalWait::ShardRoom`]).
//! Neither is a peer: a slow disk or a stopped shard holds them. Each ends at a configured bound —
//! `GossipConfig::wal_ack_timeout_ms`, `GossipConfig::gossip_room_timeout_ms` — and **a wait that ran out is unknown,
//! never a negative** (`docs/design/contracts-receipts.md` §2, rule 3): the record may still reach the disk.
//!
//! [`WaitLog`] keeps, per wait, how many were slow (over [`SLOW_WAIT`]) and how many ran out, and logs them at a bounded
//! rate. A node-local journal of the `mycelium` crate keeps one of its own ([`LocalWait::JournalAppend`]), with metrics
//! that name the journal.

use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::time::Duration;

/// How long one local wait may take before it is counted as slow, and logged.
pub const SLOW_WAIT: Duration = Duration::from_secs(1);

/// The least time between two log lines of one wait and one outcome. The line after it says how many it stands for.
pub const LOG_EVERY: Duration = Duration::from_secs(60);

/// What a local write was waiting for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LocalWait {
    /// Room in the WAL writer's queue. The record was not handed over.
    WalQueue,
    /// The WAL writer's acknowledgement of a record it was handed (under `flush`, the `fdatasync` included).
    WalAck,
    /// The same for a record that asked for a sync whatever the mode, or for a sync alone.
    WalSync,
    /// Room in a gossip shard's queue.
    ShardRoom,
    /// A node-local journal's acknowledgement of an append.
    JournalAppend,
}

impl LocalWait {
    const COUNT: usize = 5;

    /// The wait's stable name: the `wait` label of the metrics and the field of the log line.
    pub fn label(self) -> &'static str {
        match self {
            LocalWait::WalQueue => "wal_queue",
            LocalWait::WalAck => "wal_ack",
            LocalWait::WalSync => "wal_sync",
            LocalWait::ShardRoom => "shard_room",
            LocalWait::JournalAppend => "journal_append",
        }
    }
}

/// One wait's count and what limits its log lines.
#[derive(Debug, Default)]
struct Slot {
    seen: AtomicU64,
    suppressed: AtomicU64,
    /// The monotonic reading of the last line, at least 1; `0`: none yet.
    logged_at: AtomicU64,
}

impl Slot {
    /// Count one. `Some(n)` when it is to be logged, for itself and the `n` before it that were not.
    fn admit(&self, now_ns: u64) -> Option<u64> {
        self.seen.fetch_add(1, Relaxed);
        let (now, last) = (now_ns.max(1), self.logged_at.load(Relaxed));
        let due = last == 0 || now.saturating_sub(last) >= LOG_EVERY.as_nanos() as u64;
        // One of several callers past the interval at once takes the line; the rest are counted into the next.
        if due && self.logged_at.compare_exchange(last, now, Relaxed, Relaxed).is_ok() {
            return Some(self.suppressed.swap(0, Relaxed));
        }
        self.suppressed.fetch_add(1, Relaxed);
        None
    }
}

/// The clock the log lines are spaced by. **Not recorded**: it decides which lines are written and nothing a replay
/// compares, so a slow disk while recording, or while replaying, adds no choice to a trace.
fn log_clock_ns() -> u64 {
    static STARTED: std::sync::LazyLock<std::time::Instant> = std::sync::LazyLock::new(crate::sim_seam::mono_instant);
    crate::sim_seam::mono_instant().saturating_duration_since(*STARTED).as_nanos() as u64
}

/// The slow and the abandoned waits of one queue, counted and logged at a bounded rate. Lock-free.
#[derive(Debug, Default)]
pub struct WaitLog {
    slow: [Slot; LocalWait::COUNT],
    timed_out: [Slot; LocalWait::COUNT],
}

impl WaitLog {
    /// A wait that **completed** after `waited`: counted and logged if that is longer than [`SLOW_WAIT`]. `what` names the
    /// write (its key, or the journal). Returns whether it was slow.
    pub fn completed(&self, wait: LocalWait, what: &str, waited: Duration) -> bool {
        if waited <= SLOW_WAIT {
            return false;
        }
        #[cfg(feature = "metrics")]
        if wait != LocalWait::JournalAppend {
            metrics::counter!("gossip_local_write_slow_waits_total", "wait" => wait.label()).increment(1);
        }
        if let Some(suppressed) = self.slow[wait as usize].admit(log_clock_ns()) {
            tracing::warn!(
                wait = wait.label(), what, waited_ms = waited.as_millis() as u64, suppressed,
                "a local write waited {waited:?} at {} (over {SLOW_WAIT:?}); {suppressed} earlier ones were not logged",
                wait.label()
            );
        }
        true
    }

    /// A wait that **ran out** at `bound`: counted, and logged however short the bound is.
    pub fn ran_out(&self, wait: LocalWait, what: &str, bound: Duration) {
        #[cfg(feature = "metrics")]
        if wait != LocalWait::JournalAppend {
            metrics::counter!("gossip_local_write_wait_timeouts_total", "wait" => wait.label()).increment(1);
        }
        if let Some(suppressed) = self.timed_out[wait as usize].admit(log_clock_ns()) {
            tracing::warn!(
                wait = wait.label(), what, bound_ms = bound.as_millis() as u64, suppressed,
                "a local write stopped waiting at {} after its bound of {bound:?}: the outcome is unknown, not failed; \
                 {suppressed} earlier ones were not logged",
                wait.label()
            );
        }
    }

    /// How many completed waits of `wait` were slow.
    pub fn slow(&self, wait: LocalWait) -> u64 {
        self.slow[wait as usize].seen.load(Relaxed)
    }

    /// How many waits of `wait` ran out.
    pub fn timed_out(&self, wait: LocalWait) -> u64 {
        self.timed_out[wait as usize].seen.load(Relaxed)
    }

    /// Of `wait`'s slow and abandoned waits, how many no log line has told of yet.
    pub fn unlogged(&self, wait: LocalWait) -> u64 {
        self.slow[wait as usize].suppressed.load(Relaxed) + self.timed_out[wait as usize].suppressed.load(Relaxed)
    }
}

/// `bound`, and a minute in a **test build on a one-thread runtime**.
///
/// A test whose subject is not the disk runs on one thread so that a disk stalled for seconds cannot decide it
/// (`docs/wiki/dev/testing/testing.md`, *A `Strict` evidence journal makes a test's verdict depend on the disk*). That used
/// to follow from the journal's writer blocking the one thread the timeout needed; the writer blocks no runtime thread now.
#[doc(hidden)]
pub fn bound_outside_one_thread_tests(bound: Duration) -> Duration {
    #[cfg(any(test, feature = "test-support"))]
    if tokio::runtime::Handle::try_current().is_ok_and(|h| h.runtime_flavor() == tokio::runtime::RuntimeFlavor::CurrentThread) {
        return bound.max(Duration::from_secs(60));
    }
    bound
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The first line of a wait is logged, a flood inside the interval is counted, and the next line carries the count.
    #[test]
    fn the_first_is_logged_then_one_line_an_interval_with_the_suppressed_count() {
        let s = Slot::default();
        let every = LOG_EVERY.as_nanos() as u64;
        assert_eq!(s.admit(0), Some(0), "the first is logged, even at the clock's zero");
        for i in 1..=500 {
            assert_eq!(s.admit(i), None, "inside the interval");
        }
        assert_eq!(s.admit(every), None, "the first was logged at 1, so the interval ends at 1 + the interval");
        assert_eq!(s.admit(every + 1), Some(501));
        assert_eq!(s.admit(every + 2), None);
        assert_eq!(s.admit(2 * every + 1), Some(1), "the count starts again after a line");
        assert_eq!(s.seen.load(Relaxed), 505, "every one is counted");
    }

    /// Waits are kept apart, and so are slow ones and ones that ran out: a line for one suppresses no other's.
    #[test]
    fn each_wait_and_each_outcome_has_its_own_first_line() {
        let log = WaitLog::default();
        log.ran_out(LocalWait::WalAck, "k", Duration::from_millis(5));
        log.ran_out(LocalWait::WalAck, "k", Duration::from_millis(5));
        log.ran_out(LocalWait::ShardRoom, "k", Duration::from_millis(5));
        assert!(!log.completed(LocalWait::WalAck, "k", SLOW_WAIT), "a prompt wait is not slow");
        assert_eq!((log.timed_out(LocalWait::WalAck), log.unlogged(LocalWait::WalAck)), (2, 1));
        assert_eq!((log.timed_out(LocalWait::ShardRoom), log.unlogged(LocalWait::ShardRoom)), (1, 0));
        assert_eq!((log.slow(LocalWait::WalAck), log.timed_out(LocalWait::WalSync)), (0, 0));
    }
}
