## [2026-12-12] ingest | #974: an SDK application provides an MCP tool through the gateway

- **What shipped (unreleased; for v2.43.0):** `GET /gateway/mcp/provide/{name}` (SSE) and
  `POST /gateway/mcp/provide/respond`, scope `mcp:provide`; `mycelium-py` `serve_tool` / `respond_tool`,
  `mycelium-ts` `serveTool` / `respondTool` (`deprecations.md` §218). The replacement for §19's raw `tools/` writes
  and §52's `rpc/serve/mcp.invoke`, both still refused.
- **Rule worth keeping — give a client a door by having the node do the work in process.** The closed doors let a
  client write the registration or receive the signal itself, so a client could forge or pre-empt. The new door
  registers through `McpHandle` (`register_tool_vacant`), so the MCP tool loop verifies the caller and runs provider
  enforcement before a call is handed out — the `mycelium-wasm-host` bridge's shape (`runtime.rs`, `start_serving`).
- **No takeover by registration order.** A vacant-only registration (`HeldKey::register_written_vacant(.., &[])`,
  the declared bridge's check) is checked and taken under one lock, so a second registrant is refused `409
  tool_name_held` rather than becoming the newest registration that serves the name (ER10).
- **Cancel needed no new plumbing.** `provider_enforcement::run` already drops a handler's future when the call's
  authority lapses; a drop guard in the handler (`ClearCall`) removes the call from `HttpCtx::provided_calls` and sends
  the stream its `cancel` event. Calls and cancels share one channel so a cancel never overtakes its call.
- **Settled the open points as the code base does similar things:** the stream's body owns the `McpToolHandle`, as
  `schedules/run` owns its loop's handle; the per-call table is a papaya map in `HttpCtx` keyed by a 128-bit id from
  the stream-id generator (`mesh::random_id`), as `schedule_runs` is, so no lock-order row.
- **Not built:** calls are served one at a time per tool (the tool loop's rule for every tool); the answer is bound to
  the principal, not the stream, so processes sharing a token can answer each other's calls.
- **Pages:** `docs/features/mcp-tools.md`, `docs/guide/06-tool-discovery.md`, `docs/guide/deprecations.md` §218,
  `docs/operations/rbac.md` (scope row), `src/lib.rs` (`tools/` row), the SDK READMEs, `dev/security.md`.
