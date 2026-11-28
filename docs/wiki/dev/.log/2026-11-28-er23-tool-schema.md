## [2026-11-28] ingest | ER23: a hosted tool's `tools/` value is its arguments' schema; results classed by outcome

`mycelium-wasm-host/src/runtime.rs`: `tool_schema` builds the registered value (the component's `inputSchema`, its
description as the schema's top-level `description`; generic `{"type": "object"}` otherwise), and `bridged_result`
classes a bridged answer by the call's outcome — the serve loop's `Asked::Bridge` now carries `Result<out, err>`, set
from `InvocationOutcome::Completed`. The mesh `cap.invoke` reply keeps its `component-error:` / `host-error:` prefixes
(that wire's convention). `src/agent/http/mcp_bridge.rs` `tools/list` unwraps a value whose `inputSchema` is an object
(an older host's envelope). The project's pin in `provisioner::tests::a_tool_component_publishes_its_own_schema` changed
in the open; `examples/coop` reads the flat value. Not changed: `examples/llm_agent.rs` and `three_node_demo.rs` still
write and read the envelope between themselves (the gateway now lists them right); a bridged MCP server's tools
(`mcp_handle.rs`) register the flat `inputSchema` and carry no description.

Pages: `docs/features/mcp-tools.md`, `docs/reference/unit-file.md` § Tool components, `docs/guide/deprecations.md`
§TBD-ER23, `CHANGELOG.md`.
