## [2026-12-06] ingest | #892: a chain of seamed waits drifted in the recording and not in the replay

**`the_replay_class_replays_the_fleet_decision_for_decision`** (`tests/faults_replay.rs`) diverged once in 75 runs on
#890's head. The divergence was at seq 66: `recorded: faults/settle sleep(2500ms)`, `replayed: ae/tally-heartbeat-grace
sleep(100ms)`. The tally heartbeat's grace (`fleet_history::start_heartbeat`) chained `sleep_ms(…, 100)` while the node
had no peer. On the paused clock its k-th step ends at `k·100` ms. On the recording's wall it ends at `k·100` plus every
earlier step's lateness. Once that sum exceeded the arbiter's patience (about 64 ms of paused time, `ARBITER_STALL_ROUNDS`),
the replay took a step the recording had not reached. The issue's open question was why the arbiter did not settle the
tie. The answer is that there was no tie to settle: the two runs were a whole step apart.

Reproduced by holding the thread after each grace step, in both runs (a plant, not committed). Main failed 20 of 20 at
40 ms and 20 of 20 at 50 ms. With the fix, 0 of 20 at each. Unplanted, main had 0 failures in 150 runs, as the issue
saw on main.

Fixed with `sim_seam::SleepGrid` (`sleep_grid_ms`). Each step waits to `anchor + k·step` and records `sleep(step)`, so
the trace reads as before. The grace uses it. Unit pin: `a_chain_of_waits_on_a_grid_replays_whatever_its_recording_lost_to_lateness`
(written against the chained form first; it diverged with the issue's shape, `recorded one sleep(2500ms)`, `replayed
chain sleep(100ms)`), plus its plant. The other fixed-step chains are enumerated in the
inventory's §3.1.5; of them only `shutdown-flush` (2 ms steps) is on a recorded path. The grace racing shutdown
(#892's second symptom) is split out as #913.

Durable knowledge: the [replay page](../replay.md) § The scheduler seam's first arm, and
`docs/design/replay-nondeterminism-inventory.md` §3.1.5.
