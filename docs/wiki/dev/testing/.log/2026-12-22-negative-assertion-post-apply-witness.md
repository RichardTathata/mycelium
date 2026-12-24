## [2026-12-22] ingest | A negative assertion waits on the record it judges (#837)

`fleet_history::tests::a_returning_nodes_newer_records_survive_a_collector` ended in a 2 s sleep, and its two
assertions at the returning node (its heartbeat is the newer one, its `sys/` tripwire counted nothing) were never
really tested.

- **Cause:** the test's `ready()` waited for the owner's new heartbeat at the collector; that heartbeat replaced the
  collector's tombstone there, so anti-entropy had no tombstone left to send. When the tombstone did arrive, the
  owner's heartbeat tick had re-stamped the key already, so a missing `reassert_own` passed.
- **Fix (test only):** the collector drops the owner's heartbeat frames and keeps its tombstone; the owner's heartbeat
  task is held through its once-guard, set before `start()`; the owner drops the key until a
  `WalHandle::pause_inbound_after_apply` is set on it, then the two ask each other for anti-entropy until the pause fires
  (after the apply and the tripwire, whatever LWW made of it); the collector's pull is what makes its filter
  load-bearing (with the filter planted off the pause never fires). The assertions read the state at the pause; then the heartbeat is
  released and must reach the collector. At the pause the collector must still hold its tombstone at the stamp it
  wrote, which checks the filter's premise. The single-store LWW half moved to its own test, which needs no frame
  filter and now also applies an old-stamped tombstone and checks the newer write stands. `node_with` is now
  `unstarted_with` plus `start()`, so the restarted node is built by the one builder.
- **Which CI lines run it:** the live test needs `test-frame-filter` as well as `gateway` + `tls` (the module's gate),
  so it left the strict `compliance,a2a` line. It runs in the flake tier on the `tls,metrics,a2a,llm,test-frame-filter,…`
  lib line, and **strict, by name**, in its own step on that line's features (`CI_RETEST_STRICT=1
  ./scripts/ci-retest.sh --lib --features tls,metrics,a2a,llm,test-frame-filter,provisional-… -- --exact …`, which must
  report `ok`), so a pass on retry fails CI. The default-feature line
  never built the module.
- **Not checked:** that `reassert_own` runs before the connections come up (the receiver's gate holds the key back until
  the pause is set, so the test would pass if it ran just after); and the sibling key `sys/ae-exposure/{node}`,
  re-asserted by `exposure::reassert_own` (one pause per WAL handle, set on the heartbeat).

Pages: `dev/testing/testing.md` (§ Structural polling, *A negative assertion at a node waits for the record it judges*).
