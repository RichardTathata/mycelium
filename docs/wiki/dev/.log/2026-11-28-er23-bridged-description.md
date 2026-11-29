## [2026-11-28] ingest | A bridged MCP server's tool keeps its description

`src/agent/mcp_handle.rs` `connect_mcp_server` wrote `tool.inputSchema` alone under `tools/{name}/{node}`; the gateway's
`tools/list` reads a tool's description from the value's top-level `description`, so a bridged tool was listed with
none. The server's own `description` is now inserted there when the schema is an object — the shape ER23 gave hosted
WASM tools. Test: `agent::mcp::tests::a_bridged_servers_tool_keeps_its_description`.

Pages: `docs/features/mcp-tools.md`, `CHANGELOG.md`.
