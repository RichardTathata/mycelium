## [2026-11-28] ingest | ER33: the simulator's bundle writer — and why R10-06 is not built

R10-08, R10-09 built; R10-06 not built.

- **R10-08.** `Bundle::write` into a used directory left the old `witness.json` (and old attachments, initial images
  and inputs) under the new trace, so a re-recorded bundle with no witness read back as one that could prove a failure.
  It now removes what the format owns, then writes; other files are left. Refusing a used directory was rejected: the
  corpus re-records (`MYCELIUM_RECORD_CORPUS=1`, `-- --ignored record_the_schedule_run_into_the_corpus`) write over
  their own checked-in bundle. Not atomic.
- **R10-09.** A choice field holding `\n`, `\r` or `\t` was written raw into the one-line, tab-separated trace and read
  back as a different trace. `Trace::try_to_text` refuses it by choice and field (`TraceError::Unwritable`), and
  `Bundle::write` writes through it, before touching the directory.
- **R10-06, not built.** The core adapter (`sim_seam::installed::with_seams`) builds a `Seams` per call, and `Seams`
  held the per-stream draw counter, so every draw of a named stream was its first: a recording's nonces are all one
  value, a shuffle's steps all one draw, and `http/mesh.rs`'s two-draw `u128` id has equal halves. Moving the counter
  into `Sources` (which lives as long as the `SimContext`) makes draws differ — and makes
  `tests/faults_replay.rs::the_replay_class_replays_the_fleet_decision_for_decision` (record then replay in one
  process, seed 11) diverge at choice 36 on every run (3 of 3: recorded `membership/tick tick(1000ms)`, replayed
  `swim/probe tick(500ms)`); with the counter put back it passes. The paused-clock replay does not reproduce the
  recording's interleaving once the `jitter` stream's sleeps differ from one another. That is a replay-harness question
  (is the replay class's interleaving guarantee meant to survive distinct jitters?) and is left to whoever owns the
  harness; the fix is one field plus `Sources::next_rng_index`. The checked-in corpora replay from recorded values and
  would not need re-recording for the counter itself: `faults_recovery_replay`, `decision_trace_replay` and
  `mycelium-effects`'s `external_replay` passed with it.

Tests (seen failing first): `bundle::tests::a_bundle_written_over_a_used_directory_replaces_it`,
`bundle::tests::a_trace_that_cannot_be_written_as_lines_is_refused_at_write`. The R10-06 test
(`a named stream draws a new value each call`) failed first (four equal draws) and is not committed with the row.

**Update, same day — R10-06 built (the maintainer's decision).** The divergence was not a corpus to re-record:
`faults_replay` records and replays in one process. Cause, confirmed: the health monitor (`tasks.rs`, `JITTER_STREAM`)
and the membership governor both drew from stream `jitter` with the identical request `draw(u64)`, and a replay hands
a stream's recorded values out in the order tasks ask, so with distinct values the two tasks could swap theirs and the
paused-clock timers then fired in another order (recorded `membership/tick`, replayed `ae/tally-heartbeat-grace`). With
the counter fix alone the replay diverged at seq 37; with the governor on its own `membership/jitter` stream it passes.
Corpora: none re-recorded — no checked-in trace contains `membership/jitter`, and the one recorded draw (`y2-schedule-run`
seq 8, the health monitor's) is its stream's first, unchanged. Other streams shared by more than one caller remain
(`nonce`: `mcp.rs`, `http/mesh.rs`, `federation/client.rs`); a swap there changes an id, not a timer — listed, not fixed.

**Reverted, 2026-11-29 (the independent review).** R10-06 is out of this bucket again. With the counter in `Sources`
and the governor on its own stream, CI's `mycelium test --faults replay tests/fixtures/units/coop --library
tests/fixtures/units/artifacts` (the `cli,sim` binary) diverged on timer order on 3 of 3 runs (recorded
`membership/jitter sleep(167ms)`, replayed `health/tick`): splitting the streams changes the paused-clock interleaving
that fixture's replay depends on. R10-06 needs the co-op fixture re-designed or re-recorded with the replay harness's
owner, and every shared stream split: `jitter` (health monitor, membership governor), `consensus.ballot_jitter`,
`consensus/collect*`, `nonce`.
