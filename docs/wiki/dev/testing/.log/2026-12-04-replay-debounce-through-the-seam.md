## [2026-12-04] ingest | #887: a debounce window on tokio's timer ordered the replay's reads differently from the recording's

**`the_replay_class_replays_the_fleet_decision_for_decision`** (`tests/faults_replay.rs`; CI run 47353717851, the
Gateway-free job, a commit with no Rust change). Divergence at seq 17: `recorded: membership/jitter sleep(56ms)`,
`replayed: wall now_ms()`. The wall read is `reconcile_emergent_groups`, after the emergent watcher's 50 ms debounce
window (`sleep_until`, unrecorded); the governor's 56 ms jitter began about 1.5 ms earlier. On the paused clock the
window always ends first; on a slow runner's wall the jitter can. Not reproduced unplanted (0 of 50, also under
load). With the recording's watcher held 10 ms before its window: 20 of 20 diverged with CI's signature; with the
window through `sim_seam::sleep_ms`, 0 of 20, and 0 of 50 unplanted.

Fixed by routing all six debounce windows (`capability_ops::debounce_window`) and the health monitor's start-up
jitter (`health/jitter`) through the seam; `y2-schedule-run` re-recorded. Also seen, not fixed: under a kernel every
draw on a named RNG stream returns the stream's first value (the counter lives on the per-read `Seams`).

**Review round 1 (#890).** The first re-recorded corpus was six choices short at its end: the two re-held
schedule advertisements' first ticks and their writes. `tests/schedule_replay.rs` stopped the run when a 25 ms poll on
tokio's timer saw the gap decision, and whether the advertisement tasks the deciding tick had just spawned ticked
before `stop()` depended on the poll's phase against the schedule's tick, set by wall time. With the poll replaced by
a yield (a plant), 5 of 5 recordings lost the tail; with the driver waiting for both advertisements to be rewritten
after the work ran, 8 of 8 planted and unplanted recordings kept it, and three clean re-records are byte-identical
(main's recording plus exactly the three `emergent/debounce` entries). The inventory's §3.1.4 now lists every direct
wait its grep finds, with the grep's scope; the RNG defect is #891.

Durable knowledge on the [replay page](../replay.md) § The scheduler seam's first arm, and
`docs/design/replay-nondeterminism-inventory.md` §3.1.4.
