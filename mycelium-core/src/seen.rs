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

    /// Tick-level eviction. Removes nonces whose receive timestamp is at or
    /// before the chosen cutoff. If the total entry count exceeds `max_entries`
    /// the more aggressive `half_window` cutoff is used; otherwise `seen_cutoff`.
    ///
    /// Returns `true` if the set **still** exceeds `max_entries` after eviction,
    /// signalling that the caller should run `emergency_trim`.
    ///
    /// **Clock-jump safety.** Timestamps stored here are physical milliseconds
    /// (extracted from the HLC via `crate::hlc::physical_ms` at insert time).
    /// A wall-clock backward jump keeps stored ts values ahead of any
    /// freshly-computed cutoff — the `<= cutoff` check is false, no
    /// entries evict spuriously. A wall-clock forward jump moves the cutoff
    /// suddenly ahead and may evict the entire set; the only consequence is
    /// a brief window where duplicate frames are admitted until peer traffic
    /// repopulates the seen-set. Documented in `crate::hlc`'s module
    /// header.
    pub fn evict(&self, max_entries: usize, seen_cutoff: u64, half_window: u64) -> bool {
        let len_before = self.len();
        let cutoff = if len_before > max_entries { half_window } else { seen_cutoff };
        let removed = self.evict_below(cutoff);
        len_before.saturating_sub(removed) > max_entries
    }

    /// Emergency trim: remove all entries with timestamp at or before `cutoff`.
    /// Called when normal eviction still leaves the set over the size limit.
    pub fn emergency_trim(&self, cutoff: u64) {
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
        // The tick: `evict` at a cutoff past the entry's timestamp.
        assert_eq!(seen.mark_signal(7, 100, Some(1)), SignalMark::First);
        assert_eq!(seen.first_budget(7), Some(1));
        assert!(!seen.evict(1_000, 100, 50), "under the limit after eviction");
        assert_eq!(seen.first_budget(7), None, "the tick evicted the budget with the nonce");
        assert!(seen.is_empty());
        assert_eq!(seen.mark_signal(7, 200, Some(5)), SignalMark::First, "after the tick, a first copy again");
        // The emergency trim.
        assert_eq!(seen.mark_signal(8, 300, Some(2)), SignalMark::First);
        seen.emergency_trim(300);
        assert_eq!(seen.first_budget(8), None, "the trim evicted the budget with the nonce");
        assert_eq!(seen.mark_signal(8, 400, Some(5)), SignalMark::First, "after the trim, a first copy again");
        // An entry the cutoff does not reach keeps its budget.
        assert_eq!(seen.mark_signal(9, 900, Some(3)), SignalMark::First);
        seen.emergency_trim(500);
        assert_eq!(seen.first_budget(9), Some(3));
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
