/// Seen-set split into independent shards to reduce CAS contention when many
/// connection-handler tasks insert nonces concurrently.
///
/// Each nonce is routed to a shard by its low bits. Nonces are random u64s so
/// the distribution is uniform. Shards are independent `papaya::HashMap`s —
/// readers and writers on different shards never share a cache line or a hazard
/// pointer epoch.
pub struct ShardedSeen {
    shards: Box<[papaya::HashMap<u64, SeenEntry>]>,
    /// `n_shards - 1`; shard selection is `nonce & mask` (cheap bitwise AND).
    mask: usize,
    /// What a proven write's entry is hashed with ([`Self::signed_entry`], [`Self::record_entry`]): drawn at start, so nobody else can work one out.
    proven: std::hash::RandomState,
    /// When a reader that waits for room may next clear the old ones out, by [`now_ms`]: one of them, every five seconds, since it looks at each nonce held.
    clears_at: std::sync::atomic::AtomicU64,
    /// What each member has brought in its minute: since when, and how many frames.
    brought: papaya::HashMap<u64, (u64, u64)>,
    /// [`AT_MOST`], and less in a test that fills it.
    at_most: std::sync::atomic::AtomicUsize,
}

/// How many nonces are held at the most, or twice `max_seen_entries` if that is more: some 70 bytes each, 300 MB. **Past it no connection is read until the
/// oldest are a minute old**: a nonce is not forgotten early and a frame is not dropped, its sender waits. An honest fleet does not come near: it takes
/// 40,000 new frames a second for the 100 s between two ticks.
const AT_MOST: usize = 4_194_304;

/// What one member may bring in a minute, over all its connections, once half of that is held: the one that fills the memory waits before the others do.
const FROM_ONE: u64 = 262_144;

/// What a member may bring in a minute and is always read: a vote, a revocation or a cancel does not wait for another member's flood.
const LITTLE: u64 = 4_096;

/// A connection looks whether it must wait each time it has read so many frames.
pub const LOOK_EVERY: u64 = 256;


/// **How long a nonce is remembered at the least**, under any flood and any configuration. A node takes one frame of a nonce in that time; what
/// [`busy`](crate::busy) says rests on it.
pub const AT_LEAST_MS: u64 = 60_000;

/// The seen-set's clock: milliseconds of this process's monotonic one. Not the wall clock, which can be set forward and make every nonce old at once; and not the
/// last value of the HLC, which stands still on a quiet node, so that a nonce was old when it came.
pub fn now_ms() -> u64 {
    crate::sim_seam::mono_now_ns() / 1_000_000 + 1
}

/// One seen-set entry: the receive timestamp eviction reads, and for a signal the hop budget its first copy was passed
/// on with (RG5 step 1). 16 bytes against the 8 of a bare timestamp: 8 bytes more per held nonce, so about
/// 8 B × `max_seen_entries` — a soft bound, enforced at the GC tick, not on insert, as the set's own is.
#[derive(Clone, Copy, Debug)]
pub struct SeenEntry {
    ts: u64,
    /// The clamped hop budget the first copy was passed on with; `None` when no signal copy recorded one (a local
    /// emit, a `Data` frame, a frame addressed to this node).
    first_budget: Option<u8>,
    /// A later copy with more hops than `first_budget` has been counted for this nonce.
    counted: bool,
}

/// What [`ShardedSeen::mark_signal`] found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum SignalMark {
    /// The nonce was not held: a first copy.
    First,
    /// A later copy, the first of this nonce to carry more hops than the first copy was passed on with.
    /// `spent_first`: the first copy had no hops left (a budget of 1 or less), so it was relayed to no one.
    LaterWithMoreHops { spent_first: bool },
    /// Any other later copy.
    Duplicate,
}

impl SignalMark {
    /// `true` for a later copy (the caller drops it).
    pub fn is_duplicate(self) -> bool {
        !matches!(self, SignalMark::First)
    }
}

/// The frames one connection has brought, charged to its member at each [`LOOK_EVERY`]th and, what is left, when the connection ends, however it ends. A member
/// that connects anew for every few frames is charged what it brought, and no more.
pub(crate) struct Brought {
    seen: std::sync::Arc<ShardedSeen>,
    who: u64,
    pub(crate) frames: u64,
    charged: u64,
}

impl Brought {
    pub(crate) fn new(seen: std::sync::Arc<ShardedSeen>, who: u64) -> Self { Self { seen, who, frames: 0, charged: 0 } }

    pub(crate) fn charge(&mut self) {
        let more = self.frames - std::mem::replace(&mut self.charged, self.frames);
        if more > 0 { self.seen.brought_by(now_ms(), self.who, more); }
    }
}

impl Drop for Brought {
    fn drop(&mut self) { self.charge(); }
}

impl ShardedSeen {
    /// Create a new `ShardedSeen`. `n` is rounded up to the nearest power of two.
    pub fn new(n: usize) -> Self {
        let n = n.max(1).next_power_of_two();
        Self {
            shards: (0..n)
                .map(|_| papaya::HashMap::new())
                .collect::<Vec<_>>()
                .into_boxed_slice(),
            mask: n - 1,
            // Not through the replay seam: it says where an entry lies, and no outcome differs by it.
            proven: std::hash::RandomState::new(),
            clears_at: std::sync::atomic::AtomicU64::new(0),
            brought: papaya::HashMap::new(),
            at_most: std::sync::atomic::AtomicUsize::new(AT_MOST),
        }
    }

    /// Where a write is kept whose signature has been checked: by its nonce, its signer **and the signature**. A nonce is no secret: whoever passes a
    /// write on reads it, and can send a good write of its own under it. So a write is a copy of another only if the signature is the same,
    /// which nobody else can make for what it says. Never marked for a frame whose signature was not checked: anybody can copy one.
    pub fn signed_entry(&self, nonce: u64, signer: u64, signature: &([u8; 32], [u8; 32])) -> u64 {
        std::hash::BuildHasher::hash_one(&self.proven, (0u8, nonce, signer, signature))
    }

    /// Where a record is kept that proved itself, whoever sent it: by the nonce and all it says. **Not by the frame's signature**, which was not good and may
    /// be copied from another write. A signed write is not kept so: that would cost a hash of its whole value for each copy, where the signature says as much.
    /// The time to live is left out, as in what is signed.
    pub fn record_entry(&self, u: &crate::framing::GossipUpdate) -> u64 {
        std::hash::BuildHasher::hash_one(&self.proven, (1u8, u.nonce, u.sender, u.is_tombstone, u.timestamp, &*u.key, &u.value[..]))
    }

    #[inline]
    fn shard(&self, nonce: u64) -> &papaya::HashMap<u64, SeenEntry> {
        &self.shards[(nonce as usize) & self.mask]
    }

    /// Records `nonce` with receive timestamp `ts`.
    /// Returns `true` if the nonce was **already present** (duplicate — caller should drop).
    #[inline]
    pub fn mark_and_check(&self, nonce: u64, ts: u64) -> bool {
        self.shard(nonce).pin().insert(nonce, SeenEntry { ts, first_budget: None, counted: false }).is_some()
    }

    /// The signal reader's mark (RG5 step 1): records `nonce` with receive timestamp `ts` and, for a first copy, the
    /// hop budget it is passed on with (`budget`, the clamped TTL; `None` for a frame addressed to this node, whose
    /// route ends here). A later copy is a duplicate as with [`Self::mark_and_check`] (its timestamp refreshed the
    /// same way); the outcome says whether it is the first later copy to carry **more** hops than the first was
    /// passed on with. Detection only: the caller drops every later copy, as before.
    ///
    /// One `compute` whose closure reads only its input (retry-safe): the recorded budget is never changed by a
    /// later copy, and the `counted` flag is raised once, so of racing later copies at most one sees
    /// [`SignalMark::LaterWithMoreHops`] — the count is messages, not copies. The budget lives in the seen-set's own
    /// entry, so it is evicted with the nonce by the same tick and the same emergency trim, and adds no lifetime of
    /// its own. An entry made by [`Self::mark_and_check`] (a local emit, a `Data` frame) records no budget, so an
    /// echo of this node's own emit is never counted.
    pub fn mark_signal(&self, nonce: u64, ts: u64, budget: Option<u8>) -> SignalMark {
        let guard = self.shard(nonce).pin();
        let result = guard.compute(nonce, |existing| match existing {
            None => papaya::Operation::Insert::<SeenEntry, ()>(SeenEntry { ts, first_budget: budget, counted: false }),
            Some((_, e)) => {
                let more = matches!((e.first_budget, budget), (Some(first), Some(later)) if later > first);
                papaya::Operation::Insert(SeenEntry { ts, first_budget: e.first_budget, counted: e.counted || more })
            }
        });
        match result {
            papaya::Compute::Inserted(..) => SignalMark::First,
            papaya::Compute::Updated { old: (_, old), new: (_, new) } if new.counted && !old.counted => {
                SignalMark::LaterWithMoreHops { spent_first: old.first_budget.is_some_and(|b| b <= 1) }
            }
            _ => SignalMark::Duplicate,
        }
    }

    /// The hop budget recorded for `nonce`'s first copy, if the nonce is held and its first copy recorded one.
    #[cfg(any(test, feature = "test-support"))]
    pub fn first_budget(&self, nonce: u64) -> Option<u8> {
        self.shard(nonce).pin().get(&nonce).and_then(|e| e.first_budget)
    }

    /// Whether `nonce` is held, read without marking it: a test's receipt that a frame reached this node's reader (#1084). The reader of a
    /// node with `[tls]` notes every write's nonce for that, in test builds only, and decides nothing by it (a proven write's own entry does).
    pub fn contains(&self, nonce: u64) -> bool {
        self.shard(nonce).pin().contains_key(&nonce)
    }

    /// Total number of entries across all shards.
    pub fn len(&self) -> usize {
        self.shards.iter().map(|s| s.len()).sum()
    }

    /// `true` when no shard holds any entry.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The tick's eviction, at `now` ([`now_ms`]): forgets the nonces last seen longer ago than `window_ms`; half of that if more than `max_entries` are
    /// held, and [`AT_LEAST_MS`] if there still are. **Never one seen within [`AT_LEAST_MS`]**, however many there are and whatever the window is set to.
    ///
    /// Returns `true` if it came to the last.
    pub fn collect(&self, now: u64, max_entries: usize, window_ms: u64) -> bool {
        let brought = self.brought.pin();
        let over: Vec<u64> = brought.iter().filter(|(_, (since, _))| now.saturating_sub(*since) >= AT_LEAST_MS).map(|(who, _)| *who).collect();
        for who in over { brought.remove(&who); }
        let older_than = |ms: u64| now.saturating_sub(ms.max(AT_LEAST_MS));
        let over = self.len() > max_entries;
        self.evict_below(older_than(if over { window_ms / 2 } else { window_ms }));
        let over = over && self.len() > max_entries;
        if over { self.evict_below(older_than(AT_LEAST_MS)); }
        over
    }

    /// `who` has brought `more` frames: how many in its minute.
    fn brought_by(&self, now: u64, who: u64, more: u64) -> u64 {
        self.brought.pin().update_or_insert(who, |(since, n)| if now.saturating_sub(*since) >= AT_LEAST_MS { (now, more) } else { (*since, n + more) }, (now, more)).1
    }

    /// Whether a connection of the member `who` that has read `more` frames must wait before the next: too many nonces are held, or many, and that member has
    /// brought more than its share. Asked again with `more` 0 while it waits; it clears out what is old enough meanwhile.
    pub fn must_wait(&self, now: u64, who: u64, more: u64, max_entries: usize) -> bool {
        let brought = self.brought_by(now, who, more);
        let at_most = self.at_most.load(std::sync::atomic::Ordering::Relaxed).max(max_entries.saturating_mul(2));
        let held = self.len();
        if held < at_most / 2 || brought <= if held < at_most { FROM_ONE } else { LITTLE } { return false; }
        use std::sync::atomic::Ordering::Relaxed;
        let due = self.clears_at.load(Relaxed);
        if now >= due && self.clears_at.compare_exchange(due, now + 5_000, Relaxed, Relaxed).is_ok() { self.collect(now, 0, 0); }
        true
    }

    /// **Test-only:** holds no more than this, or twice `max_seen_entries`.
    #[cfg(any(test, feature = "test-support"))]
    pub fn hold_at_most(&self, n: usize) {
        self.at_most.store(n, std::sync::atomic::Ordering::Relaxed);
    }

    /// **Test-only:** forgets every nonce last seen at or before `cutoff`, as no tick does.
    #[cfg(any(test, feature = "test-support"))]
    pub fn forget_before(&self, cutoff: u64) {
        self.evict_below(cutoff);
    }

    fn evict_below(&self, cutoff: u64) -> usize {
        let mut removed = 0usize;
        for shard in self.shards.iter() {
            let guard = shard.pin();
            // Two-pass scan: papaya does not expose mutable iteration, so stale keys
            // must be collected into a Vec before removal. At max_seen_entries = 100k
            // this allocates O(max_seen_entries / n_shards) u64s per GC tick.
            // TODO: upstream a papaya `drain_if` / `retain` API to eliminate this Vec.
            let stale: Vec<u64> = guard
                .iter()
                .filter_map(|(&k, v)| if v.ts <= cutoff { Some(k) } else { None })
                .collect();
            for key in stale {
                // Atomic check-and-remove: only evict if the stored timestamp is still
                // ≤ cutoff. A concurrent is_duplicate() that refreshed the timestamp to a
                // newer value aborts the remove rather than evicting a live entry.
                let result = guard.compute(key, |existing| match existing {
                    Some((_, v)) if v.ts <= cutoff => papaya::Operation::Remove,
                    _ => papaya::Operation::Abort(()),
                });
                if matches!(result, papaya::Compute::Removed(..)) {
                    removed += 1;
                }
            }
        }
        removed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// **The recorded budget is evicted with its nonce** (RG5 step 1, promise 3): it lives in the seen-set's own entry,
    /// so the tick's eviction and the emergency trim both take it, and a copy after either is a first copy again, not
    /// a later one with more hops. Seen failing first with eviction planted to pass over an entry that records a
    /// budget (as a map beside the set that eviction did not reach would): `the tick evicted the budget` failed.
    #[test]
    fn the_recorded_budget_is_evicted_with_its_nonce() {
        let seen = ShardedSeen::new(4);
        // The tick, past the entry's window.
        assert_eq!(seen.mark_signal(7, 100, Some(1)), SignalMark::First);
        assert_eq!(seen.first_budget(7), Some(1));
        assert!(!seen.collect(100 + AT_LEAST_MS, 1_000, 50), "under the limit");
        assert_eq!(seen.first_budget(7), None, "the tick evicted the budget with the nonce");
        assert!(seen.is_empty());
        assert_eq!(seen.mark_signal(7, 100, Some(5)), SignalMark::First, "after the tick, a first copy again");
        // The same with more held than may be.
        assert_eq!(seen.mark_signal(8, 300, Some(2)), SignalMark::First);
        assert!(seen.collect(300 + AT_LEAST_MS, 0, 10 * AT_LEAST_MS), "over the limit, and within the window");
        assert_eq!(seen.first_budget(8), None, "the trim evicted the budget with the nonce");
        assert_eq!(seen.mark_signal(8, 400, Some(5)), SignalMark::First, "after the trim, a first copy again");
        // An entry the cutoff does not reach keeps its budget.
        assert_eq!(seen.mark_signal(9, 900, Some(3)), SignalMark::First);
        seen.forget_before(500);
        assert_eq!(seen.first_budget(9), Some(3));
    }

    /// **No flood and no setting has a nonce forgotten within [`AT_LEAST_MS`]**: a call that runs, and 50,000 nonces more than may be held.
    #[test]
    fn a_flood_does_not_have_a_nonce_forgotten_early() {
        for (max, window) in [(0, 0), (1_000, 1), (1_000, 10 * AT_LEAST_MS), (1_000_000, 0)] {
            let seen = ShardedSeen::new(16);
            assert!(!seen.mark_and_check(7, 1_000));
            for n in 0..50_000u64 { seen.mark_and_check(n + 100, 1_000 + n % 1_000); }
            for age in [0, 30_000, AT_LEAST_MS - 1] {
                seen.collect(1_000 + age, max, window);
                assert!(seen.contains(7), "forgotten after {age} ms, at most {max} held, window {window} ms");
            }
            assert_eq!(seen.mark_signal(7, 1_000 + AT_LEAST_MS - 1, None), SignalMark::Duplicate);
            seen.collect(1_000 + 2 * AT_LEAST_MS, 0, window);
            assert!(!seen.contains(7), "in the end it goes");
        }
    }

    /// **The memory has a bound, and nothing is forgotten early for it**: the member that fills it waits first, over all its connections, then every one that
    /// brings much, until the oldest are a minute old. One that brings little is always read.
    #[test]
    fn a_full_memory_has_connections_wait() {
        let (seen, max) = (ShardedSeen::new(16), 1_000);
        let (flood, honest, quiet) = (1, 2, 3);
        let mut n = 0u64;
        let mut fill = |to: usize| while n < to as u64 { n += 1; seen.mark_and_check(n.wrapping_mul(0x9E37_79B9_7F4A_7C15), 1_000); };
        fill(AT_MOST / 2 - 1);
        // A thousand connections of one member, each with no more than one may bring.
        for _ in 0..1_000 { assert!(!seen.must_wait(1_000, flood, FROM_ONE / 500, max), "there is room"); }
        fill(AT_MOST / 2);
        assert!(seen.must_wait(1_000, flood, 0, max), "FLOOD: it brought more than its share");
        assert!(!seen.must_wait(1_000, honest, FROM_ONE, max) && !seen.must_wait(1_000, quiet, LITTLE, max), "the others are read on");
        fill(AT_MOST);
        assert!(seen.must_wait(1_000, honest, 0, max), "FULL: who brings much waits");
        assert!(!seen.must_wait(1_000, quiet, 0, max), "WAITS: one that brings little");
        assert!(!seen.must_wait(1_000, honest, 0, AT_MOST + 1), "a node set to hold more reads on");
        // Shortly before the minute nothing has gone; then all has.
        assert!(seen.must_wait(AT_LEAST_MS + 999, honest, 0, max));
        assert_eq!(seen.len(), AT_MOST, "forgotten early");
        seen.collect(AT_LEAST_MS + 1_000, max, 0);
        assert!(seen.is_empty() && !seen.must_wait(AT_LEAST_MS + 1_000, flood, LOOK_EVERY, max));
        assert_eq!(seen.brought.pin().len(), 1, "what was brought a minute ago is forgotten");
    }

    /// What a frame pays here, and a nonce holds. Release only, by hand.
    #[test]
    #[ignore = "a measurement"]
    fn measure_a_frame_through_the_seen_set() {
        const N: u64 = 2_000_000;
        let rss = || String::from_utf8(std::process::Command::new("ps").args(["-o", "rss=", "-p", &std::process::id().to_string()]).output().unwrap().stdout).unwrap().trim().parse::<u64>().unwrap();
        // The clock it had: the last value of the HLC, one atomic load.
        let last = std::sync::atomic::AtomicU64::new(1 << 20);
        for round in 0..3 {
            for (what, by_load) in [("an atomic load", true), ("the monotonic clock", false)] {
                let seen = ShardedSeen::new(16);
                let (before, t) = (rss(), std::time::Instant::now());
                for n in 0..N {
                    let ts = if by_load { last.load(std::sync::atomic::Ordering::Acquire) >> 16 } else { now_ms() };
                    std::hint::black_box(seen.mark_and_check(n.wrapping_mul(0x9E37_79B9_7F4A_7C15), ts));
                }
                let took = t.elapsed();
                println!("MEASURED {round} by {what}: {:.1} ns a frame, {} bytes a nonce", took.as_nanos() as f64 / N as f64, (rss() - before.min(rss())) * 1024 / N);
            }
        }
    }

    /// The mark's outcomes: more hops counted once per nonce, equal or fewer not, the first budget never raised by a
    /// later copy, and an entry with no recorded budget (a local emit's mark) never counted.
    #[test]
    fn mark_signal_counts_a_later_copy_with_more_hops_once() {
        let seen = ShardedSeen::new(4);
        assert_eq!(seen.mark_signal(1, 10, Some(3)), SignalMark::First);
        assert_eq!(seen.mark_signal(1, 11, Some(3)), SignalMark::Duplicate, "equal");
        assert_eq!(seen.mark_signal(1, 12, Some(2)), SignalMark::Duplicate, "fewer");
        assert_eq!(seen.mark_signal(1, 13, Some(5)), SignalMark::LaterWithMoreHops { spent_first: false });
        assert_eq!(seen.mark_signal(1, 14, Some(5)), SignalMark::Duplicate, "once per nonce");
        assert_eq!(seen.first_budget(1), Some(3), "a later copy does not change the recorded budget");
        assert_eq!(seen.mark_signal(2, 10, Some(1)), SignalMark::First);
        assert_eq!(seen.mark_signal(2, 11, Some(4)), SignalMark::LaterWithMoreHops { spent_first: true });
        assert!(!seen.mark_and_check(3, 10), "a local emit's mark");
        assert_eq!(seen.mark_signal(3, 11, Some(5)), SignalMark::Duplicate, "its echo is not counted");
        assert_eq!(seen.mark_signal(4, 10, None), SignalMark::First, "addressed here: no budget");
        assert_eq!(seen.mark_signal(4, 11, Some(5)), SignalMark::Duplicate);
    }
}
