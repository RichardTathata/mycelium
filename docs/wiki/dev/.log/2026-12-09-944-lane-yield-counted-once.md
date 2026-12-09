## [2026-12-09] ingest | #944 — a control lane's yield is counted once

- `control_lane_yielded` / `gossip_control_lane_yielded_total` could count one yield twice: the lane's task (tick or
  per-batch check) and a control frame's `ControlLane::may_open` (which evicts the lane beside an unconnected data
  writer) each counted it, in either order — window (a) the task counted and its entry stayed live through its stop
  path; window (b) `may_open` counted while the task was past its `select!` and before its check.
- Fixed with one `Arc<AtomicBool>` per lane, `WriterEntry::yielded`, made at the claim and shared with the task as
  `connected` is; every counting site counts on `!swap(true, AcqRel)`. `may_open` counts against the entry its
  `compute` removed, outside the closure. Chosen over "count only at the party that removes the entry": the task
  never removes its own entry (the reap does), so that rule would have changed the lane's map lifecycle.
- Review round 1 (#945): the flag is claimed on **every** stop, not only a yield — a lane stopping idle or on a failed
  write was counted as a yield by a `may_open` that met it in its stop path. The task stores the flag as it leaves its
  loop; only a yield or `may_open`'s eviction counts. A per-batch twin hold (`TEST_BATCH_YIELD_CHECK_HOLD`) pins that
  site's claim; a test-only `TEST_STOP_HOLD` holds any stop.
- The tick's yield check now runs after its `select!` ends (the select yields `None` for a tick), so a test hold there
  is past the select; two test holds, `writer::TEST_YIELD_CHECK_HOLD` and `TEST_YIELD_EXIT_HOLD`.
- Pages: [lock-free-and-atomics](../concurrency/lock-free-and-atomics.md) (count-once claims, in the ordering policy);
  `docs/operations/metrics.md`; `deprecations.md` §206.
