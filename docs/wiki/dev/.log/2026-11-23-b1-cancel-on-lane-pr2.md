## [2026-11-23] ingest | B1 PR 2: the cancel-forward and its reply on the control lane

The cancel-forward rides the control lane (`rpc_call_ctx_control`); the provider's answer rides it back
(`rpc_respond_control`) only for a request that passed the receive boundary signed as its own sender — a reply's
target is the frame's unauthenticated `sender`, so a refusal goes by the shared path only. Durable knowledge: a cancel
can overtake its call (the provider holds the revocation of an unregistered term and refuses the call `revoked`);
the lane's yield tick follows the smaller of the live and start reconnect backoff; M4's off-reader evidence append
covers `rpc.result`. Evidence: the mints test on main without #824, 28/30 debug (two setup failures before any
cancel) and 10/10 release, the stop 10.8 to 35 ms after the cancel.

Pages touched: none in the wiki beyond this log (the runtime-invariants line from PR 1 stands). Outside it:
`docs/design/control-lane.md`, `docs/features/mandates.md`, `docs/features/signal-mesh.md`, `docs/guide/deprecations.md`
§169, `docs/operations/what-is-proven.md` (`call-cancel-forward-resent`, `call-cancel-behind-collector`).

**2026-11-30, the PR's CI flakes root-caused.** (1) T4c async: under CPU load the provider's cancel serve loop falls
behind 256 cancels at once, the gateway's 500 ms re-sends (~4× the requests) overflow the provider's 256-deep
subscriber channel (`handler_drops` in the hundreds), and some receipts say `DeliveryUnknown`; every such forward is
answered afterwards (`answered_after_receipt`). The test asserted a receipt window's throughput; it now asserts every
forward answered. Open for the maintainer: re-sends displace other terms' first attempts at a slow provider. (2)
`test_competitive_response_group_scope`: the unstarted agent's `join_group` frame keeps a shard at fill 1/1024, so a
single Group emit is shed locally about once in a thousand runs (measured 11 and 27 in 20 000) — the 2026-10-02
precedent's mechanism; the test re-emits, bounded.
