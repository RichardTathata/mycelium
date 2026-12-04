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

Durable knowledge on the [replay page](../replay.md) § The scheduler seam's first arm, and
`docs/design/replay-nondeterminism-inventory.md` §3.1.4.
