## [2026-12-22] ingest | A negative assertion waits on the record it judges (#837)

`fleet_history::tests::a_returning_nodes_newer_records_survive_a_collector` ended in a 2 s sleep, and its two
assertions at the returning node (its heartbeat is the newer one, its `sys/` tripwire counted nothing) were never
really tested.

- **Cause:** the test's `ready()` waited for the owner's new heartbeat at the collector; that heartbeat replaced the
  collector's tombstone there, so anti-entropy had no tombstone left to send. When the tombstone did arrive, the
  owner's heartbeat tick had re-stamped the key already, so a missing `reassert_own` passed.
- **Fix (test only):** the collector drops the owner's heartbeat frames and keeps its tombstone; the owner's heartbeat
  task is held through its once-guard, set before `start()`; the owner drops the key until a
  `WalHandle::pause_inbound_after_apply` is set on it, then asks for anti-entropy until the pause fires (after the apply
  and the tripwire, whatever LWW made of it). The assertions read the state at the pause; then the heartbeat is
  released and must reach the collector. The single-store LWW half moved to its own test, which needs no frame filter.
- **Narrowing:** the live test now needs `test-frame-filter` as well as `gateway` + `tls` (the module's gate), so of
  CI's lib lines only the `tls,metrics,a2a,llm,test-frame-filter,…` line runs it; the strict `compliance,a2a` line no
  longer does. The default-feature line never built the module.
- **Not witnessed:** the sibling key `sys/ae-exposure/{node}`, re-asserted by `exposure::reassert_own`; one pause per
  WAL handle.

Pages: `dev/testing/testing.md` (§ Structural polling, *A negative assertion at a node waits for the record it judges*).
