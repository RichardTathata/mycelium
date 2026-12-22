## [2026-12-22] ingest | a grant request's tool name is bounded where the request is written

**What (#1089, follow-up to #1078):** the agent's `await_grant` refuses a tool name over `MAX_GRANT_TOOL_NAME_BYTES`
(1 KiB) before it writes the request, with `GrantNotPresented(… tool_name_too_long …)`, and counts it
(`grant_requests_refused` on `/stats`, `mycelium_grant_request_refusals_total{code}`, with the ER43 `store_full`
refusal at the same site). The constant and the check (`grant_tool_name_too_long`) moved to
`src/agent/state_machine.rs` beside `grant_request_record`, and `POST /gateway/grants/request` uses them, so both
writers of a grant request make one check. Pages touched: `docs/features/grants.md`, `docs/operations/metrics.md`,
`docs/guide/deprecations.md` §247.

**Durable knowledge:**
- **A bound on a record a decision must echo lives where the record is written, at every writer.** The decision
  routes' 64 KiB body limit makes any request whose decision would exceed it unanswerable; the door was bounded by
  #1078 and the agent was not. The registration path was the issue's first proposal, but it is not the trigger:
  `transition_invoking` asks for the names in `require_grant_for` and never reads `tools/`.
- **It is a writer's promise, not a reader's invariant.** Any admitted member can write a request record under
  `grant/`; an over-long one harms only its writer, so no reader-side guard was added.
