## [2026-12-19] ingest | A held revoke write is not an empty KV (PR #1050's CI flake)

`a_call_cancelled_before_sent_answers_within_the_bound` failed PR #1050's strict `compliance,a2a` lib run (run
50539545674, a docs-only branch) at "not yet on record": the term was already revoked in the gateway's KV while its
revoke write was held at the gate. First sighting in CI since the test landed with §9 O17 (2026-12-17).

- **Cause:** the re-assertion (`call_issuer::reassert`), woken by the mint's own checkpoint write and drained after
  `begin_revoke`, found the first checkpoint in the KV under the revoking one held as issued and wrote that over it
  without an fsync. By design: it cannot tell its stale wake from a member writing the first checkpoint back (#775's
  H1), and `begin_revoke` documents the KV may hold the revoking checkpoint before its sync (#794's review, K1).
  Test defect, not product.
- **Rule (new):** "not yet on record" for a held revoke reads `Issued::durable_seq`
  (`call_issuer::test_hooks::seq_and_durable_seq`), not the KV; a test whose mint is close to its revoke drives the
  late drain itself (`reassert` called directly).
- **Fail-first:** `reassert` planted before the old assertion reproduced the CI failure every run; the rewritten test
  fails with the revoke planted back inline in `cancelled_before_sent` and passes otherwise.

Pages: `dev/testing/testing.md` (*A held write needs no disk under it*, the new paragraph *A held revoke write is not
an empty KV*).
