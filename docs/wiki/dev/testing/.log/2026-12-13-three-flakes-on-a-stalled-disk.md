## [2026-12-13] ingest | three flakes on one stalled CI disk (run 49096523411, PR #980), #926's family

One job's disk stalled and three tests failed that #980 could not reach. None is a product defect in #980.

- **The I4 soak** (`a_thousand_cancellable_calls_…`): `soak_node` opened its evidence journal `Strict`; an append past
  the journal's 5 s `ACK_TIMEOUT` refused a call `evidence_not_recorded`. The first observed flake at a site #926
  listed. Now `Lenient` (the tests are of cancellation; none reads the journal). Plant: 6 s before the evidence
  journal's fifth append, failing before and passing after. `call_mint_tests`' `node` had the same exposure and is
  `Lenient` too: under a stall before the first append, 8 of 21 failed under `Strict` and 1 under `Lenient`. That one,
  the issuer-down test, has a 2 s window, which `Lenient`'s 5 s ack wait outlasts. `Lenient` removes the refusal, not
  the wait.
- **The collector-backlog test** (`a_cancel_is_on_disk_inside_bound_1_…`): it collected at `n.now()` after a quiet phase
  of five mints, and a slow phase aged the quiet calls past their floors (1 002 against 1 000). Now it collects at the
  instant the backlog's wait ended. Plant: 2.5 s after the quiet revokes, 1 010 against 1 000 before, passing after.
  The ignored WAL-burst measurement takes the same shape.
- **The change-of-roots compaction test** (`a_change_of_roots_compacts_…`): a compaction rewrite past the 5 s ack
  counted `compaction.failed`, and `change_roots` answered `Ok` with the kept anchor not journaled. **Fixed by a
  current-thread runtime.** The fold runs synchronously on the caller (`refresh_answers` → `fold.run_for`), so no second
  worker is needed (the first diagnosis said one was, and the review refuted it). On one thread the writer's blocking
  rewrite acks before `await_ack`'s timeout is polled. 30 of 30 unplanted; 5 of 5 under a 6 s rewrite stall that fails
  it on two workers; still failing with the compaction skipped in `change_roots`. Four siblings whose subject is not
  concurrency moved to one thread. `an_often_rotated_peer_…` stays on two workers (the watcher's fold beside the test's,
  the 2026-11-21 livelock) and stays exposed. Every anchor-journal durability assertion prints the ledger's counters.
- Comments in `revocation.rs` and `grant_spent.rs` claimed that any error from a rewrite refuses appends until a
  reopen. They now say that only a `Failed` answer poisons the writer; `DeliveryUnknown` and `Saturated` poison nothing.

**Open question, for I2's PR 2b:** should `change_roots` answer `Ok` (a warning and a counter) when a kept anchor is
not durable, including when only the ack was lost and the rewrite may have finished? The alternatives are to refuse,
or to say how durable the anchors are. I2's PR 2b is to persist a Narrowed phase on that answer (`src/agent/mod.rs`,
`change_roots`' R4 comment).
Page: [testing](../testing.md) § "A `Strict` evidence journal makes a test's verdict depend on the disk".
