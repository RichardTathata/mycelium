## [2026-12-11] ingest | #956: a stop the provider no longer keeps is `forgotten`, and a repeated forward's `not_running` is not decisive

Pages: `docs/wiki/dev/security.md` (*One reading of an A2A task*, a closing paragraph), `docs/wiki/dev/concurrency/lock-order.md`
(rows 43 and 49), `docs/features/mandates.md`, `docs/features/a2a.md`, `docs/operations/metrics.md`,
`docs/operations/what-is-proven.md` (the cancel-forward row's edge), the ER26 row of
`docs/plans/external-engineering-review-2026-11-26.md`; `deprecations.md` §211.

- **The defect** (found by #950's round-3 review). A provider keeps the newest 1 024 stop records
  (`STOP_RECORDS_KEPT`). A call it stopped whose record had aged out read like one that finished on its own:
  registered, nothing running, no record — `not_running`. At `/a2a` a second cancel after a lost forward answer then
  recorded the parked stop text as `completed`.
- **The design** (each party promises only what it knows about itself). The provider counts the stop records it has
  pushed and evicted (`stops_pushed`, `stops_evicted`, written under row 49); a call's window keeps the push count at
  its first registration (`CallWindow::stops_at_registration`). No record, and an eviction since then: `forgotten`
  (`call_stop_may_be_forgotten`). The gateway reads `not_running` only from the first attempt of the term's first
  forward (`read_repeat`): a cancel after the term was revoked (`PendingRevoke::repeat`, i.e. `begin_revoke` did not
  win) or a re-send (attempt index > 0) reads `Forgotten`. Covers providers that predate the class.
- **Wire:** every release with the cancel-forward (2.41.0 on) reads an unknown class as `delivery_unknown`, so an old
  gateway never reads `forgotten` as `not_running`. (2.41.x/2.42.0's `/a2a` recorded the parked answer for any class —
  §208's defect — so the fix there is upgrading the gateway.)
- **The parked answer is not read for a stop:** the node's own stop bodies reach `/a2a` as provider refusals and are
  never parked; a skill's reply is its own bytes.
- **Doors (rule 1):** `/a2a` `tasks/cancel` (the only reader of a class into a task's record, `record_parked_completion`'s
  one caller); `/mcp` `notifications/cancelled` (`cancel_at_door`; the class only gates a further forward, via
  `decisive`); `GossipAgent::cancel_call` (the receipt). No rpc or HTTP route cancels a call. All three share
  `forward_once`, where the reading is applied.
- **Cost:** a call that did complete on its own reads `forgotten` where its answer came only on a repeat or a re-send,
  or where the provider evicted a record since the call registered.
- **Tests,** each seen failing first with the fix planted out (`read_repeat` returning its class, the `forgotten` arm
  removed, or `call_stop_may_be_forgotten` answering `false`): four end to end in `call_cancel_tests.rs` (two at `/a2a`:
  a current provider and a predating one, the test hooks `ExecutionAuthority::evict_stop_records` and
  `ANSWER_AS_PREDATING`), one at the authority, one unit test of `read_repeat`.
