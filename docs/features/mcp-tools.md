# MCP tools

## What it is

An [MCP tool](../guide/00-concepts.md#mcp-tool) is a function a node registers with a JSON Schema; the registration is
written under `tools/{name}/{node}` and gossiped, so any node discovers the fleet's tools with a local scan and calls
one as `mcp.invoke` to the node that serves it. A node that starts or stops serving a tool changes what every planner
sees on its next cycle, with no restart. The gateway serves the same tools to an outside MCP client at `/mcp`
(`tools/list`, `tools/call`), and a node can pull an external MCP server's tools into the same namespace, so they are
discovered and called the same way. `mcp.invoke` is a protected kind: the gateway's action preflight decides each
`tools/call`, and a provider with enforcement on decides it again.

## When to use it, and when not

- **Use it when** an agent should call functions — an API, a lookup, a computation — that other teams or nodes supply,
  and the set changes over time.
- **Not when** the callee is itself a reasoning step with a role: that is a [skill](skills.md); and not when you need a
  tool decided per argument without an evaluator — a gateway with none runs any tool a token's `mcp:invoke` reaches.

## Turn it on

This feature is turned on in code; `/mcp` needs `gateway` and an `http_port`.

- [`register_mcp_tool`](../../src/agent/mcp_handle.rs): a name, a description, a JSON Schema and a handler;
  [`register_mcp_tool_with_principal`](../../src/agent/mcp_handle.rs) and
  [`register_mcp_tool_with_call`](../../src/agent/mcp_handle.rs) give the handler the verified caller or the whole call.
- [`connect_mcp_server`](../../src/agent/mcp_handle.rs) (`gateway`): bridge an external MCP server's tools; its URL and
  every redirect are checked against the [egress allow-list](egress-allow-list.md).
- `/mcp` under `mcp:invoke` — a scope checked only in a build with `compliance` (the published node has it); without it
  any valid bearer reaches `/mcp` — with an [action evaluator](action-authorisation.md) to decide which tools a caller
  may run.
- **Replacing a tool** ([§137](../guide/deprecations.md)): register the new version under the same name before
  dropping the old handle. On one node the newest registration's schema is the one `tools/{name}/{node}` carries and
  its handler the only one that serves the name; dropping the old handle writes nothing, dropping the newest writes the
  older one's schema back, and only the last tombstones the key. A bridged server's tools take part in the same way.
- **The `tools/` value is the arguments' JSON Schema**, its top-level `description` the tool's. A WASM host before
  ER23 (R22) wrote a `{description, inputSchema}` envelope there; `tools/list` lists what such an envelope wraps, so a
  mixed fleet lists both right (`test_mcp_tools_list_unwraps_an_older_hosts_envelope`). A hosted tool's result is
  classed by how its call ended, never by its first bytes (R12-04). A bridged MCP server's tool registers the same
  shape: its `inputSchema`, with the server's own `description` for the tool at the top level, so `tools/list` shows it
  (`a_bridged_servers_tool_keeps_its_description`).
- `test_mcp_tools_call_round_trip`, in [`src/agent/http/http_tests.rs`](../../src/agent/http/http_tests.rs).

## See it work

The [example index](../../examples/README.md#the-capability-matrix) lists
[`three_node_demo`](../../examples/README.md#the-capability-matrix), the chat demo: tool nodes join live and the model
discovers their tools on its next message. The chat needs a real model, so CI runs this binary's nodes only in other
smokes, never the chat; CI does run [`mcp_tool_authority`](../../examples/README.md#the-capability-matrix), where an
evaluator decides which tools an agent may call through `/mcp`. And [`mcp_toolgrowth`](../../examples/README.md#the-capability-matrix)
grows a tool on demand ([hosted components](hosted-components.md)).

## What it guarantees, and what it does not

- No guarantee or rule id of its own: `tools/call` is [`ae.preflight`](../reference/rule-catalogue.md#aepreflight)'s at
  the gateway and [`provider.enforcement`](../reference/rule-catalogue.md#providerenforcement)'s at a provider that
  turns it on.
- **Not built:** a tool registration is a claim, not proof the tool does what its description says; a bridged external
  server's own behaviour is outside the node; discovery is as fresh as gossip. A call that arrives at the instant a
  replacement is registered or dropped may be served by the outgoing registration, or, if both look in the same
  instant, by neither (the caller times out); `tools/{name}/{node}` is written once and not refreshed; what a registration's drop leaves there (a successor's schema, or the tombstone) reaches the WAL as the first write does (engineering review ER11). **A bridged server's tool, and a tool
  registered with `register_mcp_tool_unstoppable`, refuse a call under a cancellable rule** (`door_cannot_stop`,
  [§110](../guide/deprecations.md)): neither can stop a call once it runs, and a bridged server cannot promise
  through the node (the maintainer's decision (C) of 2026-11-16, I4's PR 3b). **Under any other rule, a bridged call
  whose authority lapses while it runs gets the node's own stop** ([§116](../guide/deprecations.md)): the node
  stops waiting, answers the requester `cancelled` (`data.door` `bridged_mcp`), sends the server
  `notifications/cancelled` for the id the bridge forwarded under — its own (`mycelium-bridge-{node}-{token}-{n}`), one
  per forward, never the requester's
  — and never reads its reply — and promises nothing about the work in
  the server, so a cancel's receipt says `Unbounded`. **A call the gateway could not hand on** — its queue to the
  provider full of its own gossip until the dispatch's 30 s — is answered **`-32028` `not_sent`**: nothing left the
  gateway, so nothing ran; a grant's use is given back and a minted term revoked. A call handed on and unanswered is
  still `-32000` timeout, unknown ([service calls](service-calls.md#a-request-the-node-could-not-send), #864,
  [§178](../guide/deprecations.md)). **`notifications/cancelled`** at `/mcp` cancels the caller's own in-flight `tools/call` of that
  `requestId` on a gateway that mints `call:` mandates, and is answered `202` with no body
  ([§114](../guide/deprecations.md); another principal's finds nothing and is counted, `mcp_cancels.unmatched`). **The gateway issues no
  `Mcp-Session-Id`**, so the cancel is keyed by principal and request id: clients that share one token can cancel
  each other's calls — give each its own token. **A tool registered with
  the default `register_mcp_tool` is presumed stoppable**: dropping its handler's future stops what that future
  does, not work the handler spawned for itself.
- **Evidence:** the ledger row
  [after a revocation every door runs nothing](../operations/what-is-proven.md#revocation-every-door-runs-nothing), `/mcp`
  among the doors.

## Go deeper

- **Guide:** [06, tool discovery](../guide/06-tool-discovery.md), including
  [§ Bridging an external MCP server](../guide/06-tool-discovery.md#bridging-an-external-mcp-server);
  [20 § Which tools an agent may actually call](../guide/20-authorising-actions.md#which-tools-an-agent-may-actually-call).
- **Runbook:** [rbac](../operations/rbac.md) for `mcp:invoke`.
- **Design:** no design record; the guide is the record.
- **Code:** [`src/agent/mcp_handle.rs`](../../src/agent/mcp_handle.rs) and [`src/agent/mcp.rs`](../../src/agent/mcp.rs);
  the gateway's `/mcp` in [`src/agent/http/`](../../src/agent/http/mod.rs).
