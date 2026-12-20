## [2026-12-20] ingest | The mint's re-assertion wake is ordered before the revoke where the KV is the claim (#1054)

`a_gateway_crash_between_the_forward_and_the_sync_…` asserted that the restarted gateway held no record of the
revocation; only timing kept the mint's re-assertion wake from being drained after `begin_revoke` and writing seq 2 to
the KV and, by `append_try`, the WAL (the residual #1053's review left).

- **Seam (new, test builds only):** `call_issuer::test_hooks::reassertion_drained(ctx, at_least)` — the watcher's
  wakes queued (by its prefix watch) and taken (each re-asserted, or covered by the lagged walk) are equal, and at
  least `at_least`. A test that asserts on the KV under a held or refused revoke waits for it before the cancel.
- **Applied to:** the crash test, `a_cancel_the_disk_refuses_still_stops_the_call_and_cancel_call_says_not_durable`,
  and `call_cancel_lane_tests::a_cancel_that_overtakes_its_call_refuses_the_call` (found by grepping
  `hold_revoke_writes(`, `poison_for_test`, `sabotage_exit_snapshot(` and KV checkpoint reads in `src/agent/call_*tests.rs`).
- **Fail-first:** with the drain planted to wait until a term was revoked, the old crash and disk-refusal tests
  failed (the lane test passed: the KV refuses the call too, so it would hide a lane regression, not fail); with a
  1.5 s planted delay, the old crash test failed and all three new forms passed.
- The crash test's two 300 ms sleeps before a same-port restart became a poll that the ports bind again.

Pages: `dev/testing/testing.md` (*After the release, the KV proves nothing about the write either*).
