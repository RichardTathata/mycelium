## [2026-12-13] ingest | #974's eighth review: the dispatch record is claimed, not taken

- **Regression fixed.** The seventh review's tool loop removed a gateway-hosted call's dispatch record before the
  provider's checks, so a dispatcher that gave up during an inline check or a deferred seat claim could no longer
  withdraw its call; the handler then handed it out with time apparently left. Now the loop **claims** the record (a
  `taken` flag, `gateway_caller::claim_self_dispatch`); the dispatcher's guard still removes it by token when it gives
  up; and `serve_mcp_call` checks the record is still there just before the handler (`self_dispatch_waiting`),
  dropping the call unanswered if not. A second delivery finds the record taken, or gone, and is dropped.
- **Correction to the seventh review's log** (kept as written): its claim that a second delivery reached the tool loop
  "even in a `tls` build" is wrong. The test's node has no TLS identity (`gateway()` sets no `[tls]`), so its envelopes
  are unsigned, and `ReplayWindows::admit_uncounted` skips unsigned envelopes. **On a node with a TLS identity the
  replay window drops a duplicate (`the_mcp_tool_loop_drops_a_replay_unanswered`); on an unsigned mesh the record's
  claim drops it.** Its "(no-`tls` build)" for the duplicate test is wrong too: that test is `compliance`-gated, so
  `tls` is compiled in — the node simply has no identity.
- **Every such drop is logged with the envelope id and sender, and counted** (`GET /stats`
  `gateway_hosted_calls_dropped`).
- **Envelope-id collision:** ids are the gateway's HLC at framing; two dispatches colliding at the HLC's ceiling share
  one record slot, so the earlier one's call may be claimed against the later record or dropped unanswered — never
  answered twice. Accepted, documented.
- **Not reachable by a lib test:** the no-`tls` serve branch. The `--no-default-features --features gateway` test
  build compiles `tls` in through dev-dependencies, so no lib test run takes that branch.
