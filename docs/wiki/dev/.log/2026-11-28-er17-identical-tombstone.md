## [2026-11-28] ingest | ER17: an identical tombstone is not a new change

R8-06. `store::lww_wins` returned `true` for any equal-stamp incoming tombstone, so the identical one replaced itself:
`apply_and_notify_reporting` said `Applied`, the key subscribers, prefix watchers and predicate watchers fired, the
group-roster generation moved for `grp/` keys, and `connection::counts_as_foreign_write` counted a relayed copy of a
self-owned `sys/` delete again. Anti-entropy re-sends a divergent bucket's tombstones (`connection.rs`, the
`StateRequest` arm), so this happened every round.

**Fix, in the LWW comparison only:** an equal-stamp tombstone wins only over live data (`curr.data.is_some()`).
Entry points of `lww_wins` (`grep -rn lww_wins mycelium-core/src`): `apply_and_notify_inner` (every apply),
`apply_to_store` (test-only), and `persistence::sync_entry_wins` (the snapshot's WAL-tail merge and replay) — for the
last, keeping the held identical tombstone is the same state, so the golden fixtures replay unchanged. The loser's
outcome is already classified: `lost_to_newer = !(ts == curr.ts && data == val)` reads the identical tombstone as
`AlreadyCurrent`.

**The pin moved in the open:** `store::tests::an_identical_tombstone_is_already_current_and_wakes_no_watcher` is a new
row of the regression floor (`docs/design/contracts-receipts.md` §8); no earlier pin asserted `Applied` for it.
Detection, not prevention, holds: Layer I learned no higher-layer rule; it stopped reporting a non-change as a change.
