## [2026-12-27] ingest | One fence at shutdown for every recorded loop (#1107)

- `sim_seam::fence` at two places of `shutdown_with_timeout`; the tally heartbeat's own stop (#913) is gone. Inventory §3.1.6, `replay.md`.
- **The order of the trace is the register.** No loop is registered and none can be forgotten at run time; what can be forgotten is looking at the
  stop first, and `scripts/check-stop-races.py` reads that from the source. It found thirteen loops.
- **Two things the arbiter did not do before:** wait longer than 64 paused ms for a choice that falls due later, and hold a wait whose stream has nothing
  left. The second is what lets a loop be stopped by a signal that comes later in the replay than its next tick.
- **Corpora:** y2 was recorded again. What changed, and why: `shutdown/begin` stands where the heartbeat's `stop` stood; `shutdown/stop` is new before
  the last wall reading, which moves by one; `grant/start-tag` is a random number of the operating system, another one each time; `build.json` has the version it
  was recorded with. Any other
  changed line in a re-recording is a divergence that the PR has to explain. x9 has no shutdown and is unchanged.
- **y2 once more, for the caller marker's first wait:** `caller-context-marker-grace` (200 ms steps) is a new stream; `grant/start-tag` is drawn anew, so
  not every other stream holds the same values, as that commit's message says; and the wall and monotonic readings and the steps of
  `ae/tally-heartbeat-grace` and `sched/close` differ in number. Compare by stream, not by line.
- **A plant that stopped failing:** #892's chain of drifting waits replays now, by the arbiter's patience, and is a pin of that.
