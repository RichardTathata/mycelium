# 06 — MCP Tool Discovery: the LLM finds tools at call time

## Concept

The chat demo inverts the usual MCP model. Rather than the LLM having a static
list of tools, it queries the gossip KV store at the start of each planning
cycle to see what tools are currently available. Start a new tool node and the
LLM discovers it on the next message — no restart, no config file change, no
coordinator.

Tools are registered under `tools/{name}/{node_id}` in the KV store. Any node
that writes this key (with a JSON Schema as the value) becomes discoverable.
The planner calls `discover_tools()` which is just `scan_prefix("tools/")` —
a local read from the gossip-replicated store.

```mermaid
graph LR
    TA["tool-a node<br/>tools/weather/7000<br/>tools/web_fetch/7000"]
    TB["tool-b node<br/>tools/calculate/7001<br/>tools/wiki/7001"]
    TSF["tool-sf node<br/>tools/sf_lookup/7004<br/>(joins live)"]
    LLM["llm node<br/>scan_prefix('tools/')→<br/>weather, web_fetch,<br/>calculate, wiki,<br/>sf_lookup"]

    TA -->|gossip| LLM
    TB -->|gossip| LLM
    TSF -->|gossip| LLM
```

This pattern is useful when:
- Tools are maintained by different teams or processes
- Tool availability varies (some tools only run on certain hardware)
- You want to add tool capabilities to a running system without redeploying

**Verifier as pipeline guard.** The chat demo includes a `verifier` node
(powered by a separate LLM, default `llama3.1:8b`) that intercepts draft
answers after tool use. It decomposes the draft into atomic claims and removes
any not grounded in the tool results. The verifier runs automatically in the
planning cycle — it is deliberately filtered from the LLM's visible tool list
so the LLM cannot call it directly.

---

## The Example

`examples/three_node_demo.rs` is a single binary with 7 roles. `demo.sh`
starts a base cluster (tool-a, tool-b, llm, mgmt, verifier), then adds
tool-sf and tool-book live to show dynamic discovery.

**Prerequisites**

```bash
cargo build --example three_node_demo
ollama serve            # in a separate terminal
ollama pull llama3.2
ollama pull llama3.1:8b  # verifier (optional; falls back to llama3.2)
```

**Run — automated demo**

```bash
cd examples/chat
./demo.sh
```

**Run — manual cluster**

```bash
cd examples/chat
./start.sh
# Open: http://localhost:8080
```

**What to try in the chat UI**

```
"what's the weather in Tokyo?"          → routes to weather (tool-a)
"what is 330 times 1024?"               → routes to calculate (tool-b)
"how does Dan Simmons fit into 1990s SF?" → routes to sf_lookup (tool-sf)
"what happens in Hyperion?"             → routes to book_plot (tool-book)
```

The `GET /mesh` endpoint shows the current tool list and model:

```bash
curl http://localhost:8080/mesh
# {"tools":[{"name":"weather","description":"..."},...],"model":"llama3.2"}
```

**Mesh dashboard**: http://localhost:8090

---

## How It Works

**Registering a tool** uses a helper in `three_node_demo.rs`:

```rust
// examples/three_node_demo.rs — register helper
fn register(
    agent:    &Arc<GossipAgent>,
    name:     &str,
    desc:     &str,
    schema:   Value,          // JSON Schema for parameters
    handler:  Arc<dyn Fn(Value) -> BoxFuture<'static, Result<Value, String>> + Send + Sync>,
) -> CapabilityReg {
    // writes tools/{name}/{node_id} → schema bytes
    // returns handle — drop to deregister
}
```

**Discovering tools** at planning time:

```rust
// three_node_demo.rs:discover_tools
fn discover_tools(agent: &GossipAgent) -> Vec<(String, Value)> {
    agent.kv().scan_prefix("tools/")
        .into_iter()
        .filter_map(|(key, val)| {
            let name = key.split('/').nth(1)?.to_string();
            let schema = serde_json::from_slice(&val).ok()?;
            Some((name, schema))
        })
        .collect()
}
```

**Planning cycle** (`three_node_demo.rs:planning_cycle`):
1. Discover current tools from KV
2. Build message history
3. Send to Ollama with tool schemas
4. Parse `tool_calls` from response; dispatch each to the right node via RPC
5. After final answer: if verifier is on mesh and tool evidence exists, call
   `verify_answer` automatically
6. Emit verified answer to SSE stream

**Verifier integration** — the verifier node:
1. Advertises `role/verifier` capability
2. Registers `verify_answer` tool (with a description discouraging direct LLM use)
3. `planning_cycle` filters it from the LLM's visible tool list
4. After `LlmStep::Answer(draft)`, the cycle calls it if evidence is non-empty:

```rust
// three_node_demo.rs:planning_cycle
if !tool_evidence.is_empty() {
    if let Some((verifier_id, _)) = agent.capabilities().resolve(&CapFilter::new("role","verifier"))
                                         .into_iter().next() {
        // call verify_answer — graceful fallback if absent or timeout
    }
}
```

---

## Dev Notes

**Adding a new tool node live.** Write a handler function and register it:

```rust
async fn my_tool(args: Value) -> Result<Value, String> {
    let query = args["query"].as_str().unwrap_or("");
    // ... do the work ...
    Ok(json!({"result": "..."}))
}

let _handle = register(
    &agent, "my_tool",
    "Describe what my_tool does for the LLM planner",
    json!({"type":"object","properties":{"query":{"type":"string"}},"required":["query"]}),
    Arc::new(|args| Box::pin(my_tool(args))),
);
```

Start the node; the LLM discovers it on the next planning cycle. Drop
`_handle` or stop the node to remove it.

**Tool description quality.** The LLM routes based on tool descriptions.
Write descriptions as "Use this when the user asks about X" rather than
technical descriptions of what the code does. The verifier's description
deliberately begins "INTERNAL PIPELINE GUARD — do NOT call this directly"
to prevent the LLM from invoking it.

**OLLAMA_MODEL and VERIFIER_MODEL.** The main LLM model is `OLLAMA_MODEL`
(default `llama3.2`). The verifier uses `VERIFIER_MODEL` (default `llama3.1:8b`).
Set these independently:

```bash
OLLAMA_MODEL=llama3.2 VERIFIER_MODEL=llama3.1:8b ./start.sh
```

**RPC timeout for slow backends.** Tool handlers called via RPC default to a
60-second timeout. If your tool calls a slow external API or runs heavy
computation, increase this in the `rpc_call` invocation in `planning_cycle`.

## Providing a tool from an SDK application

A Python or TypeScript application provides a tool through the gateway (#974). It cannot write
`tools/{name}/{node}` itself (`deprecations.md` §19) or serve `mcp.invoke` on `rpc/serve` (§52): either
would let one client forge another's registration or answer its calls first. Instead it opens a stream,
and **the node registers and serves the tool for it**:

```python
async for call in agent.serve_tool("lookup", {"type": "object", "properties": {"q": {"type": "string"}}},
                                   description="Look a thing up"):
    await agent.arespond_tool(call, {"found": find(call.arguments["q"])})
```

```ts
for await (const call of agent.serveTool("lookup", { schema, description: "Look a thing up" })) {
  await agent.respondTool(call, { found: find(call.arguments) });
}
```

`POST /gateway/mcp/provide` (scope `mcp:provide`; body `{name, schema, description, stops_on_cancel}`,
at most 64 KiB, answered with an event stream) registers the tool through the node's own MCP
registration. The stream receives `{call_id, tool, principal, carried_mandate, arguments}`, and
`POST /gateway/mcp/provide/respond` answers with `{call_id, result}` or `{call_id, error}`.

- **Only through this node's gateway.** The record is marked `x-mycelium-gateway-hosted`. Other nodes'
  `/mcp` neither list nor call it, and their grant door does not name it. The node refuses any call its
  own gateway did not dispatch: a member's direct `mcp.invoke`, or another gateway's (JSON-RPC -32601,
  `data.reason` `gateway_hosted_tool`). "Its own gateway" means every door of this node's gateway that
  dispatches on a client's behalf: `/mcp`, and a route an embedder mounts that calls
  `rpc_call_as(.., "mcp.invoke", ..)` — which runs only the checks that route runs itself. The cost: the
  tool is not reachable from other nodes.
- **Only a name no other node provides.** A name another node provides — a Rust tool, a bridge, a hosted
  component — is refused `409 tool_name_held` at open. A provider whose record arrives after the stream
  opened wins: this node's `tools/call` goes to it and `tools/list` shows its schema, so a stream never
  takes a call another provider would have served; within a second of that record arriving the stream
  is ended (`withdrawn`, `provided_elsewhere`), however busy it is. That holds even while this gateway cannot yet send to that provider (its
  caller-context marker has not arrived): the name's calls then answer `tool not found` until it can.
- **What runs before the stream sees a call**, on `/mcp`. It depends on the build and the node's
  configuration:

  | Check | Runs |
  |---|---|
  | `/mcp`'s `mcp:invoke` scope | in a `compliance` build whose gateway authenticates (scoped or named tokens, or OIDC). A build without `compliance` checks no scope at all — not `mcp:invoke`, not `mcp:provide`: any holder of the legacy token may provide and call tools. An open loopback gateway admits any local process as `anonymous` |
  | the client's signature | `tls` builds, when the client signed the call (`cs`/`cn`); an unsigned call is refused `client_signature_required` when its principal has a client certificate on record (`deprecations.md` §242), and not checked otherwise |
  | evaluator preflight and grants (`tool:{name}@{node}`) | `tls` builds with an evaluator attached |
  | caller-context check | always; signed by the gateway only when the node has a TLS identity (`[tls]` set in a `tls` build) |
  | provider enforcement (`Door::McpTool`) | `tls` builds with provider enforcement on |
  | the call came in through this node's gateway | always; it rests on the frame's sender, which nothing authenticates when the node has no TLS identity — a build without `tls`, or a `tls` build with `[tls]` unset |

  Authorise inside the tool what your node does not check. The call id is 128 random bits: from the
  operating system in a `tls` build, from the simulation seam's generator otherwise.
- **One registrant per name per node.** A name another principal's stream, a Rust tool or a bridge holds
  is refused `409 tool_name_held` (`ToolNameHeldError`). **Your own principal may take its name over**:
  a new stream for the name replaces the old one, open or recently closed, which gets `withdrawn`
  (`taken_over`) and ends. This is how a client reconnects after a dropped or half-open connection.
  While another open of the name by the same principal is still being made, or a closed stream's
  registration still holds the name while it is withdrawn, the answer is `409 tool_name_settling`
  (`ToolNameSettlingError`, `retryable`): retry. A refused open counts against no rate limit. A malformed
  event fails the SDK's iteration with `ToolProtocolError`.
- **Caps.** At most 16 streams per principal and 256 per node (`429 too_many_provided_tools`), and 60
  opens per principal a minute (`429 provide_rate_limited`): each open writes a gossiped record, and
  each close a tombstone.
- **Only your own calls.** An answer is taken only from the principal whose stream was handed the call
  (`403 not_your_stream`); a call answered, cancelled or ended is `404 unknown_call`. A `200` means the
  caller gets this answer.
- **The stream owns the tool.** Close it and the node withdraws the tool; a call it held is answered an
  error at once. The node ends the stream with a last `withdrawn` event naming why: `taken_over`,
  `superseded` (a newer registration of the name on the node, a Rust tool or `connect_mcp_server`),
  `overflowed` (the client stopped reading: 32 events queued in the node once the connection's own
  buffers are full — a backstop, reached only after the socket and the kernel stop taking writes), `provided_elsewhere` or `shutting_down` (after
  a held call's `cancel`). A stream ended while its client is not reading keeps its TCP connection until
  the kernel gives up on it; its tool is withdrawn at once. The SDKs raise it as
  `ToolWithdrawnError`, and a stream that ends without one as `ToolWithdrawnError("stream_ended")`.
- **Cancel.** With `stops_on_cancel`, the stream is served calls under a cancellable rule. It gets a
  `cancel` event (`ToolCall.cancelled`) when the node stops waiting: `cancelled` (by the caller, or the
  call's authority lapsed or was revoked), `timed_out`, or `shutting_down`. Without `stops_on_cancel`,
  such a call is refused `door_cannot_stop`. The node stops waiting five sixths of the dispatcher's own
  wait — 25 s of `/mcp`'s 30 s, or of an embedder route's timeout — after its gateway dispatched the call,
  measured on the node's monotonic clock; the provider's own checks and the calls served before it count
  against it, so the caller receives the tool's own timeout error. A call with no time left, or whose
  dispatcher has stopped waiting, never reaches the stream: the first is refused; the second — and a
  second delivery of the same call — is dropped unanswered, so no error can beat the real answer, and
  counted (`GET /stats` `gateway_hosted_calls_dropped`). **Known limit:** a dispatcher that gives up
  *after* the call was handed to the stream is not noticed until the answer window ends; the stream gets
  its `cancel` (`timed_out`) then. A follow-up would have the handler also wait on the dispatch record's
  removal and send `cancel` at once.
- **One call at a time.** The node runs a tool's calls one after another, as for an in-process tool.

## Bridging an external MCP server

Everything above registers *your* tools for the mesh to discover. The **client** side is the
mirror image: pull a **real external MCP server's** tools (a filesystem server, a GitHub server, …)
into the same `tools/` namespace, so the LLM discovers and calls them by the *identical* mechanism —
it never learns the tool lives outside the mesh.

```rust
// feature = "gateway"
let bridge = agent.mcp().connect_mcp_server("http://localhost:9000/mcp").await?;
// each of the server's tools now appears under tools/{name}/{node_id};
// the planner discovers them next cycle, exactly like a local tool.
```

`connect_mcp_server`:
1. handshakes (`initialize`) and enumerates the server's tools (`tools/list`);
2. writes each tool's schema under `tools/{name}/{node_id}` — the **same KV namespace** this
   chapter's discovery uses, so bridged tools are indistinguishable from local ones to the planner;
3. subscribes to `mcp.invoke` and proxies matching calls out to the server over HTTP (`tools/call`).

Drop the returned `McpClientHandle` to tombstone every bridged entry and stop the proxy task.

**Egress is gated.** The bridge is the "twin reaches an external tool server" boundary, so it passes
through the node-local egress allowlist (`GossipConfig::egress`). A URL the policy doesn't permit is
refused with `McpError::Transport("egress denied by policy: …")` **before any outbound request** —
see [crown-jewel · outbound egress](../operations/crown-jewel.md#2-outbound-egress-allowlist). The
default (empty) allowlist permits all; lock it down in production.

> **Two directions — don't conflate them.** `register_mcp_tool` publishes *your* Skill **as** an MCP
> tool for an outside LLM to call (server role); `connect_mcp_server` pulls an *outside* server's
> tools **into** your mesh (client role). This section is the latter.

### Declaring the bridge in node.toml

The released `mycelium` binary — or any node, since this is a `GossipConfig` field — bridges a server
from its configuration, with no code:

```toml
[egress]
allow_hosts = ["127.0.0.1"]

[[egress_credentials]]               # only if the server wants a credential
name       = "docs-mcp"
host       = "127.0.0.1"
port       = 8500
form       = "header"
header     = "x-api-key"
value_file = "/run/secrets/docs-mcp"  # or value_env = "DOCS_MCP_KEY"; read once at start

[[mcp_bridge]]
url        = "http://127.0.0.1:8500/mcp"
credential = "docs-mcp"               # the binding's name — never the value
# probe_interval_secs = 15
```

At `start()` the node bridges the server exactly as `connect_mcp_server` does — the same task serves
the tools, so the door is the same: the gateway's bearer, `mcp:invoke`, the action preflight, the
caller-context check, provider enforcement, `door_cannot_stop` and the node's own stop. Then it
**keeps** the bridge: every `probe_interval_secs` it asks the server for its tools. A server that does
not answer has its tools **withdrawn** — the node stops claiming tools it cannot serve — and is
re-bridged with backoff (1 s, doubling to 60 s) once it answers again; a server whose list changed is
re-bridged at once (a reordered list has not changed), the new registration before the old one is
retired — a call in flight finishes unless its tool left the list. Each probe also reconciles what
the bridge serves with what the list calls for, and re-bridges on any difference. A forward the server never answers
is abandoned when a probe fails or the node shuts down, its caller told `bridge_withdrawn`; every
forward waits at most 30 s, the `/mcp` door's own wait. Shutdown withdraws
the tools.

**The server proposes names; the node decides.** A name the server lists is registered only if nothing
else on this node serves it — a native tool, another bridge — so a bridged server can never take a
call meant for one of the node's own tools, and of two bridges listing one name the first keeps it. At
most 256 names of at most 128 bytes. A skipped name is counted (`names_refused`) and logged once.

`/stats` reports each bridge under `mcp_bridges` (`url` as `scheme://host:port`, `state`, `tools`,
`connect_attempts`, `connects`, `downs`, `rebridges`, `names_refused`, `last_failure`), and with
`metrics`, `mycelium_mcp_bridge_up{bridge}`, `mycelium_mcp_bridge_connect_attempts_total{bridge,outcome}`
and `mycelium_mcp_bridge_names_refused_total{bridge}`. **The URL's path and query are treated as
secret-bearing:** no log line, caller error or `/stats` field carries them; a failure is named by its
class.

**The credential** is an [`[[egress_credentials]]` binding](../features/credentials-at-egress.md): the
bridge's requests carry only its placeholder, and the egress gate attaches the value on a request to
the binding's host (and port, and path prefix) and refuses it anywhere else. The value is never in
the unit file, a log line, `/stats` or the KV; what the server echoes of it — in a tool's description,
which is gossiped, or in a result — is masked after the answer is parsed, in every decoded string, so
any JSON escape form is covered. An echo the server encoded otherwise (base64, percent-encoding) is
**not** masked. A value under 8 bytes is refused at start: masking one that
short would rewrite ordinary text.

**Refused at load, by index:** an unknown key; a URL that is not `http(s)`, or carries a user or
password; a host `egress.allow_hosts` does not permit (the bridge could reach nothing); a `credential`
naming no binding, or a binding that would not attach to this URL; a `probe_interval_secs` outside
`1..=3600`; one server listed twice (URLs compared normalised). A binding whose value cannot be read refuses the start, as any binding
does, and a build without `gateway` refuses the section. The section is read once: change it and
restart.

**Multi-turn tool calling.** The planning cycle loops until the LLM emits a
final answer (no more tool calls). A `max_turns` limit prevents infinite loops.
The SSE stream emits `Thinking`, `ToolCall`, `ToolResult`, and `Assistant`
events so the browser UI can render intermediate steps live.

→ Next: [07-pipelines.md](07-pipelines.md) — fluid worker pools for multi-stage data pipelines.
