## [2026-12-13] ingest | the kept-anchor budget refused anchors on a slow disk (#926, split from #986)

- **Product defect, fixed.** Appends held in flight while a peer rotated past them counted against its kept-anchor
  budget; the compaction that makes room sees only journaled records, so the next certificate met a full budget with
  nothing to compact and was refused and counted (`identity_anchor_journal_refused`), against §120. `journal_anchor` now
  refuses nothing while an append of a dropped certificate is in flight. Found by a planted 6 s stall before the identity
  journal's first append under `an_often_rotated_peer_…` (8 refused).
- **The bound holds without a new one.** The early return appends and keeps nothing; the budget check before it counts
  in-flight appends (journaled + in flight ≤ 32 per peer) and the kept cap is 16. Pinned by
  `a_peer_rotating_past_a_held_append_never_holds_more_than_the_budget` (400 rotations, the first 200 with no append
  settling); it fails with the budget check removed (33 at rotation 32) and with the early return removed (a refusal).
- **A counter of acknowledged work is not evidence of the work**: `compaction.removed` counts nothing for a rewrite whose
  answer was lost. `an_often_rotated_peer_…` counts dropped anchors in the file, allowing one per append whose answer was
  lost (on disk and not counted as journaled — the design's permitted direction).

Page: [testing](../testing.md) § "A `Strict` evidence journal makes a test's verdict depend on the disk".
