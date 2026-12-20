## [2026-12-19] ingest | A held revoke write is not an empty KV (PR #1050's CI flake)

`a_call_cancelled_before_sent_answers_within_the_bound` failed PR #1050's strict `compliance,a2a` lib run (run
50539545674, a docs-only branch) at "not yet on record": the term was already revoked in the gateway's KV while its
revoke write was held at the gate. First sighting in CI since the test landed with §9 O17 (2026-12-17).

- **Cause:** the re-assertion (`call_issuer::reassert`), woken by the mint's own checkpoint write and drained after
  `begin_revoke`, found the first checkpoint in the KV under the revoking one held as issued and wrote that over it
  without an fsync. By design: it cannot tell its stale wake from a member writing the first checkpoint back (#775's
  H1), and `begin_revoke` documents the KV may hold the revoking checkpoint before its sync (#794's review, K1).
  Test defect, not product.
- **Rule (new):** "not yet on disk" for a held revoke reads `Issued::durable_seq`, not the KV, and drives the late
  drain itself (`call_issuer::test_hooks::durable_around_a_late_reassertion`). Nothing orders the drain before the
  revoke in any test, so all seven assertions of the old shape moved (five "nothing in the gateway's KV before the
  sync" in `call_cancel_tests.rs` and `a_not_sent_dispatch_answers_within_the_bound`'s, beside this one) (#1053's
  review). After the release, each waits for `durable_seq` too; "reaches the provider" (#1028's M4) is read by HLC
  stamp, since the re-assertion's bytes are the released write's. Residual, timing only: the crash test's "no record
  after the restart" (a late re-assertion would reach the WAL by `append_try`).
- **Fail-first:** `reassert` planted before the old assertion reproduced the CI failure every run, and failed
  `mcp_notifications_cancelled_answers_202_while_the_write_is_held` and
  `a_cancel_whose_record_is_held_past_the_bound_answers_delivery_unknown` too; the new form passes. The rewritten
  main test fails with the revoke planted back inline in `cancelled_before_sent`. With `finish_revoke` planted to
  return `NotDurable` at the gate, all eight held-write tests fail at a post-release check; with it planted to apply
  locally and never forward, the MCP test fails at "reaches the provider" (the a2a sibling does not: the substrate
  converged it).

Pages: `dev/testing/testing.md` (*A held write needs no disk under it*, the new paragraph *A held revoke write is not
an empty KV*).
