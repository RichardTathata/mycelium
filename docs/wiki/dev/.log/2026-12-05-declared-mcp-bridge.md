## [2026-12-05] ingest | A declared MCP bridge, `[[mcp_bridge]]`

- `GossipConfig::mcp_bridge` (`mycelium-core/src/config.rs`, `McpBridgeConfig`, `validate_mcp_bridges`): the
  configuration form of `connect_mcp_server`, so the `mycelium` binary bridges an external MCP server with no code.
  Started by `start()` (`src/agent/mcp_declared.rs`), refused by `preflight()` in a build without `gateway`.
- **Reuse, not a fork:** `connect_mcp_server` and the declared bridge both call `McpHandle::connect_bridged`, and the
  same `run_mcp_client_task` serves the tools — the door (auth, `mcp:invoke`, preflight, caller context, provider
  enforcement, `door_cannot_stop`, the node's own stop) is the bridged server's door unchanged. Requests go through
  `mcp::BridgeTransport`: the egress-policed client, or, with a `credential`, the egress gate (placeholder only;
  the answer masked with the binding's `Redactor` before it is parsed).
- **Who promises what:** the node claims the server's tools while the server answers its probe (`tools/list`, every
  `probe_interval_secs`), withdraws them when it does not, and re-bridges with backoff (1 s doubling to 60 s,
  `sim_seam::sleep_ms`); a changed list is re-bridged at once, new registration before the old drop (ER10).
- **No lock added** (statuses are atomics behind a `OnceLock`), so the lock-order table gains no row; `tools/{name}/{node}`
  is written as before and still does not hold the owner-signed rule (`owner-signed-records.md`, unchanged).
- Tests: `src/agent/mcp_declared_tests.rs` (listed and forwarded; refused calls never reach the stub; the credential
  reaches the stub and no log line, `/stats` field or KV value; down → withdrawn → re-bridged; a changed list; shutdown
  withdraws; start-time refusals) and the loader's in `mycelium-core/src/config.rs`.

Pages: `docs/features/mcp-tools.md`, `docs/features/credentials-at-egress.md`, `docs/reference/configuration.md`,
`docs/guide/06-tool-discovery.md`, `docs/wiki/dev/security.md`, `CHANGELOG.md`.
