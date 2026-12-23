## [2026-12-23] ingest | The relay test's line waited out a start-up jitter as long as its poll (#1135)

`lib_tests::test_individual_signal_reaches_unpeered_target_via_relay` failed on CI's strict compliance line (run
51173045374, on a PR touching only the wasm host) at `poll_until`'s timeout: the A → B → C line did not form in 5 s.

- **Cause:** SWIM is off in the test, so a link forms only when the dialler's health monitor sends its hello Ping,
  after the `health/jitter` wait (`src/agent/tasks.rs`, `run_health_monitor`). The test left
  `health_check_max_jitter_ms` at 0, so the wait is drawn from `[0, health_check_interval_secs × 500)` ms = up to 5 s,
  the poll's whole budget. A draw near the top, plus a little scheduling delay on a loaded runner, failed the poll.
- **Not the cause:** A's cap of one connection. Without SWIM the health monitor keeps the bootstrap peer while the
  node knows fewer than `AUTO_FANOUT_FLOOR` (8) peers (`retain_bootstrap`), and the trim never drops a bootstrap peer
  then; the connection handler adds a new sender to the forwarding set only below `k`. Nothing evicts B from A.
- **Fail-first:** with the jitter planted at the top of its default range (`max_jitter`), the unfixed test failed 6
  of 6 runs at `src/lib_tests.rs:450`, CI's panic site; with the test's cap of 50 ms under the same plant it passed
  3 of 3 (0.08 s). Plant removed and the file touched before the repeat runs.
- **Siblings:** every SWIM-off setup without a jitter cap was listed; the others' peer-ready budgets are 10 s or more
  (`control_lane_tests::a_relay_never_puts_a_received_frame_on_a_lane` 10 s, which passes under the plant in 5.2 s;
  `request_room_tests` 15 s; the secure-node and guarantee helpers 30 s), and `consensus_votes_to_proposer_tests`'
  `Nodes::start` caps the jitter for every node.

Pages: `dev/testing/testing.md` (§ Structural polling, *With SWIM off, a link waits out the start-up jitter*).
