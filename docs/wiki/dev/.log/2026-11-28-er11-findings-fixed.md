## [2026-11-28] ingest | ER11's findings: F3 fixed in the bucket

The maintainer's amendment of 2026-11-28 (significant sibling defects are fixed in the bucket).

- **F3, fixed.** `persistence::snapshot_body` scanned the whole store while `do_snapshot`'s own
  `sys/load/{self}/persistence` mark was raised, so the snapshot held it raised; the lowering is applied only. A node
  restarted from that snapshot read itself opaque — `is_self_opaque` does not age it — until its next snapshot. The scan
  now leaves that one key out (node-local, never in the WAL, so absence is its lowered state). Test:
  `persistence::durability_tests::a_snapshot_does_not_carry_its_own_raised_mark` (failed first: the replayed store held
  the mark). The ER11 entry called F3 an inference; it is reproduced.
- **F1, deferred — needs a decision.** The requirement's and the governor's own opacity marks replay raised after an
  abrupt exit when a snapshot caught them; the fix is a start-time sweep of the node's own replayed marks, and which
  marks it sweeps (and what happens to a requirement declared before replay) is a design choice.
- **F2, listed (not significant).** A stale emergent `grp/{g}/{self}` can replay; admission is local, so peers forward
  group signals a node then does not admit — bounded waste, no wrong delivery.
