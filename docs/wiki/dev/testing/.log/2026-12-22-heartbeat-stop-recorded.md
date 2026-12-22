## [2026-12-22] ingest | A loop's stop is a recorded choice, recorded where it is asked (#913, #892)

The tally heartbeat's grace decided "one more step, or stop" by a `biased` select against shutdown, on the recording's
wall, and nothing recorded the decision; a replay on the paused clock ran the race on another timeline. #892's first
symptom (the chained grace drifting) was fixed by #910's `SleepGrid`; this was its second.

- **Cause:** an unrecorded race between a loop's wait and its stop. A step the recording took just before shutdown was
  dropped by the replay's stop, or met the sweep's strict reads, or outlasted the arbiter's patience at `shutdown-flush`.
- **Fix:** `sim_seam::stop_point(stream)` at the stopper's ask, with no await between them, and
  `SleepGrid::step_or_stop` / `Ticker::tick_or_stop` in the loop. A replay's loop reads its stream's next choice
  (`Kernel::next_own`). A replay's stopper waits for the loop's `decided` before the point; no other stopper waits.
- **Two wrong forms:** the stopper waiting while recording too (other tasks' overdue choices enter its synchronous
  section; a failing unit test), and the loop recording its own stop when next polled (the faults replay class put it
  between a `swim/probe` tick and a wall read, and the replay's read came first; seen unplanted, no committed test).
- **Promises:** shutdown records the ask; the heartbeat takes no wait after it.
- **Limit:** the stop point is a strict check, so another loop's wait that the replay reaches late (a driver's unrecorded
  wait over ~600 ms before shutdown) is reported at the heartbeat's stop. Not a regression; #1107.
- **Fail-first:** the `before_913_*` unit plants diverge or leave the trace unexhausted. A production plant (thread held
  150 ms, then an unrecorded 5 ms wait, at the top of shutdown) made the faults replay class diverge 10/10 on main and
  pass 10/10 with the fix. The y2 corpus was re-recorded; three further re-records each replayed 10/10.
- **Left:** the other recorded loops that race shutdown (inventory §3.1.6), in one follow-up issue, #1107.

Pages: `dev/testing/replay.md`; design `docs/design/replay-nondeterminism-inventory.md` §3.1.6; feature `docs/features/replay.md`.
