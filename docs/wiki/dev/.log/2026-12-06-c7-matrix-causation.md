## [2026-12-06] ingest | the C7 bypass matrix, its refusals caused by the revocation

- `test_c7_the_bypass_matrix_no_door_runs_revoked_work` (`src/lib_tests.rs`) gave a client and a member two
  different `depot` epoch-1 grants on one node. `GrantVerifier::check` (`src/mandate/grant.rs`) records each verified
  grant's digest per scope and epoch and answers a second, different one `ConflictingAppointments` from then on, so
  the member's direct calls and the SDK serve stream were refused on the conflict. With the revoking checkpoint
  removed the test still passed; with the client's plant removed too, the member's tool ran.
- Restructured: two arms (control and revoked) at the same checkpoint seq 2; in each, node C holds only the client's
  appointment and node M only the member's; every revocation row has a plant; the revoked arm asserts the verdict
  `the appointment is revoked` (the three streamed `/a2a` sends carry only `authority not established`) and never
  `ConflictingAppointments`. Review round 2: node C's evidence journal shows which point decided each door — under the
  revocation the gateway refused `/mcp`, the `/a2a` sends and the federated call and C's provider decided nothing — and
  a client's mandate in the gateway's envelope is sent straight to C's provider as a row of its own. Without that, a
  gateway that skipped its refusal passed: the provider refused instead, with the same answer. Route-level refusals (C1 and its siblings,
  `rpc/respond`'s `unserved_request`) are asserted in both arms and labelled as not revocation evidence. Added:
  `scatter`, `mailbox/deliver`, `shard/emit`, `overlay/emit_reliable`, `GET /gateway/mailbox/{kind}`,
  `GET /gateway/rpc/serve/mcp.invoke` and `…/skill.invoke`, the gateway half of `/gateway/federation/call`, and
  `/gateway/llm/*` probed absent without `llm`.
- Corrected on evidence: the closure plan's C7 row (§8) and `what-is-proven.md`'s *every door runs nothing* row.
- Lesson, on [verification-policy](../testing/verification-policy.md)'s evidence table: a refusal test needs a plant,
  a control that differs only in the cause, and the verdict asserted by name. Two grants for one scope and epoch on
  one node conflict: give each appointment its own node, scope or epoch.
