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

Tools are registered in code; an external server can also be bridged from the configuration (below). `/mcp` needs
`gateway` and an `http_port`.

- [`register_mcp_tool`](../../src/agent/mcp_handle.rs): a name, a description, a JSON Schema and a handler;
  [`register_mcp_tool_with_principal`](../../src/agent/mcp_handle.rs) and
  [`register_mcp_tool_with_call`](../../src/agent/mcp_handle.rs) give the handler the verified caller or the whole call.
- **From an SDK application** (#974, [§222](../guide/deprecations.md)): `POST /gateway/mcp/provide` under the scope
  `mcp:provide` — `mycelium-py` `serve_tool` / `respond_tool` / `arespond_tool`, `mycelium-ts` `serveTool` /
  `respondTool`. The node registers and serves the tool for the stream
  ([`src/agent/http/mcp_provide.rs`](../../src/agent/http/mcp_provide.rs)) and hands it each call **its own `/mcp`**
  admitted, as a `call` event; `POST /gateway/mcp/provide/respond` answers it. The tool is **callable only through that
  node's gateway**: its record carries `x-mycelium-gateway-hosted`, other nodes' `/mcp` and grant door pass it over,
  and the node refuses a call its gateway did not dispatch (`gateway_hosted_tool`) — `/mcp`, or an embedder's route
  using `rpc_call_as`. **A stream never takes a name another node provides**: refused `409 tool_name_held` at open, and
  a provider whose record arrives later is chosen over the stream. A name another principal or a Rust tool or bridge
  holds on the node is refused `409 tool_name_held`; the same principal's new stream takes its name over (`409
  tool_name_settling`, retryable, while its own open is in flight). At most 16 streams per principal and 256 per node,
  60 opens per principal a minute (`429`); a request over 64 KiB is `413`. The node ends a stream with `withdrawn`
  (`taken_over`, `superseded`, `overflowed`, `shutting_down`, `provided_elsewhere`), raised by the SDKs as `ToolWithdrawnError`. Which checks run before
  the stream sees a call depends on the build and configuration: the table is in
  [guide 06](#providing-a-tool-from-an-sdk-application). The raw `tools/` write and
  `rpc/serve/mcp.invoke` stay refused.
- [`connect_mcp_server`](../../src/agent/mcp_handle.rs) (`gateway`): bridge an external MCP server's tools; its URL and
  every redirect are checked against the [egress allow-list](egress-allow-list.md).
- `/mcp` under `mcp:invoke` — a scope checked only in a build with `compliance` (the published node has it); without it
  any valid bearer reaches `/mcp` — with an [action evaluator](action-authorisation.md) to decide which tools a caller
  may run.
- **Replacing a tool** ([§137](../guide/deprecations.md)): register the new version under the same name before
  dropping the old handle. On one node the newest registration's schema is the one `tools/{name}/{node}` carries and
  its handler the only one that serves the name; dropping the old handle writes nothing, dropping the newest writes the
  older one's schema back, and only the last tombstones the key. A bridged server's tools take part in the same way.
- **Three doors register only into a vacant name**, so they never take a name this node already serves: a declared
  `[[mcp_bridge]]` (below), a gateway client's `mcp/provide` stream, and, since SR10 ([§236](../guide/deprecations.md)),
  an installed `tool/{name}` component's bridge — [`register_mcp_tool_unstoppable_vacant`](../../src/agent/mcp_handle.rs),
  which checks and registers under one hold of the registrations' lock. An installed tool whose name is held is not
  bridged: the refusal is counted (`mycelium_artifact_tool_name_held_total`), logged and recorded (`prov.activation`,
  `tool_name_held`), the holder keeps answering `tools/call`, and the install still serves its own kind,
  `cap.invoke/tool/{name}`. The catalogue's own earlier registration of the name (a reinstall's predecessor, still
  withdrawing; "own" is by name, per provisioner) does not hold it, and an install that was refused withdraws nothing.
  **One exception, the operator's:** an installed tool's registration is *yielding* — a declared `[[mcp_bridge]]`
  treats it as vacant and registers over it, whichever came first, and then serves the name (below). A native or
  gateway-hosted registration never displaces it. `register_mcp_tool` and `connect_mcp_server` are unconditional: the
  newest serves.
- **The `tools/` value is the arguments' JSON Schema**, its top-level `description` the tool's. A WASM host before
  ER23 (R22) wrote a `{description, inputSchema}` envelope there; `tools/list` lists what such an envelope wraps, so a
  mixed fleet lists both right (`test_mcp_tools_list_unwraps_an_older_hosts_envelope`). A hosted tool's result is
  classed by how its call ended, never by its first bytes (R12-04). A bridged MCP server's tool registers the same
  shape: its `inputSchema`, with the server's own `description` for the tool at the top level, so `tools/list` shows it
  (`a_bridged_servers_tool_keeps_its_description`).
- `test_mcp_tools_call_round_trip`, in [`src/agent/http/http_tests.rs`](../../src/agent/http/http_tests.rs); the
  provide stream's, in [`src/agent/http/mcp_provide_tests.rs`](../../src/agent/http/mcp_provide_tests.rs) (listed and
  called, withdrawn, `409`, another principal, preflight, provider enforcement and cancel, the closures, the scope,
  callable only through its own node's gateway over two nodes, the same principal's takeover, the caps, `413`, the
  answer window, a superseded stream, shutdown).

### Declare a bridge in configuration

[`mcp_bridge`](../reference/configuration.md#mcp_bridge) (`[[mcp_bridge]]`, `url`, optional `credential` and
`probe_interval_secs`; `gateway`) bridges an external MCP server at `start()` through the same machinery as
`connect_mcp_server` — the same task serves the tools, so the door, the provider check and the node's own stop are
those above — and keeps it bridged ([`src/agent/mcp_declared.rs`](../../src/agent/mcp_declared.rs)):

- **The server proposes names; the node decides.** A name the server lists is registered only if no other source on
  this node holds it — a native tool, another bridge — so a bridge never displaces another source and the first
  registered keeps a name; at most 256 names of at most 128 bytes. Each name skipped is counted (`names_refused`, and
  `mycelium_mcp_bridge_names_refused_total{bridge}`) and logged once. **The operator's declaration outranks a catalogue
  install** (SR10, [§236](../guide/deprecations.md)): a name an installed `tool/{name}` holds — even one it took while the
  bridge was still connecting, or down after a failed probe — is registered over and, newest, served by the bridge;
  counted (`names_displaced`, `mycelium_mcp_bridge_names_displaced_total{bridge}`) and logged. The install keeps serving
  `cap.invoke/tool/{name}`, its withdrawal writes nothing over the bridge's, and a later install of the name is refused
  (`a_declared_bridge_takes_a_name_from_an_installed_tool_that_got_there_first`).
- **Re-bridged.** Every `probe_interval_secs` (default 15) the node asks the server for its tools. One that does not
  answer has its tools withdrawn and is re-bridged with backoff, 1 s doubling to 60 s, through the timer seam; a list
  that changed — compared as a set keyed by name, so a reordered list has not changed — is re-bridged at once, the new
  registration before the old is retired; the old task finishes the forward in flight unless its tool left the list.
  Every probe also **reconciles**: if the names the bridge serves differ from those the list calls for (less what
  another source holds), it re-bridges, so it converges whatever sequence diverged it; a retiring predecessor's
  registration is the bridge's own, never another source. A forward the server never answers does not hold the tools: when a probe fails, the node shuts down, or a re-bridge
  drops its tool, the forward is abandoned and its caller answered `-32000` (`data.reason` `bridge_withdrawn`);
  every forward waits at most 30 s. Shutdown withdraws the tools.
- **The credential** names an [`[[egress_credentials]]` binding](credentials-at-egress.md): each request to the
  server — handshake, list, probe, forward, cancel notice — carries only its placeholder, and the egress gate attaches
  the value where the binding authorises and refuses it elsewhere. What the server echoes of the value is masked before
  the node uses the answer — **after parsing**, on every decoded string and key, so any JSON escape form the server
  writes it in (`\"`, `\/`, Go's `\u0026`, `\uXXXX` in either case) is covered — so it reaches neither a gossiped
  `tools/` value nor a caller; an answer that does not parse is the class `not_json` and its bytes go nowhere. A value under 8 bytes is refused at start: masking it would rewrite ordinary
  text.
- **Egress.** The URL must be on [the allow-list](egress-allow-list.md) at load, and every request and redirect hop is
  checked again as it is sent.
- **The URL's path and query are treated as secret-bearing.** A log line, a caller's error and `/stats` name the server
  by `scheme://host:port`, and a failure by its class (`unreachable`, `timed_out`, `unreadable`, `not_json`,
  `no_tool_list`, `egress_denied`, `credential_refused`).
- **Refused by index at load:** an unknown key, a URL that is not `http(s)` or carries a user or password, a host the
  allow-list denies, a `credential` naming no binding or a binding that would not attach to the URL,
  `probe_interval_secs` outside `1..=3600`, one server twice (URLs compared normalised: scheme and host lowercased, the
  default port elided, query and fragment dropped); at start, a binding whose value cannot be read or is under 8
  bytes; in a build without `gateway`, the section (checked by the `--no-default-features` compile only, as for
  `egress_credentials`).
- **Seen:** `/stats` `mcp_bridges` — per bridge its `url` (`scheme://host:port`), `state` (`connecting`, `up`, `down`,
  or `refused` — a credential binding not loaded, which `start()`'s checks make unreachable in practice), `tools`,
  `connect_attempts`, `connects`, `downs`, `rebridges`, `names_refused`, `names_displaced` (cumulative), `last_failure`
  (a class); with `metrics`, `mycelium_mcp_bridge_up{bridge}`, `mycelium_mcp_bridge_connect_attempts_total{bridge,outcome}`,
  `mycelium_mcp_bridge_names_refused_total{bridge}` and `mycelium_mcp_bridge_names_displaced_total{bridge}`.
- **Answers are bounded.** Every answer the bridge reads is read up to one gossip frame (10 MiB), on both paths
  (`connect_mcp_server` too), and every forward waits at most the `/mcp` door's own 30 s ([§192](../guide/deprecations.md)).
- Tests in [`src/agent/mcp_declared_tests.rs`](../../src/agent/mcp_declared_tests.rs):
  `a_declared_bridge_is_listed_and_forwards_only_an_admitted_call`, `an_out_of_scope_call_never_reaches_the_declared_bridge`,
  `the_bridges_credential_reaches_the_server_and_nowhere_else`, `a_json_escaped_echo_of_the_credential_is_masked`,
  `an_echo_in_any_json_escape_form_is_masked`, `a_list_change_lets_an_in_flight_call_finish`,
  `a_refused_redirect_is_classed_egress_denied`, `two_list_changes_during_a_forward_keep_the_tool`,
  `a_server_that_goes_away_and_comes_back_is_rebridged`, `a_changed_tool_list_is_rebridged_without_an_outage`,
  `a_bridged_server_cannot_take_a_name_the_node_already_serves`, `two_bridges_listing_one_name_leave_it_with_the_first`,
  `the_bridge_urls_path_and_query_reach_no_caller_log_or_stats`, `a_hung_forward_does_not_keep_the_bridges_tools_advertised`,
  `a_bridge_registers_at_most_the_capped_number_of_tools`; the loader's refusals in
  `mcp_bridge_entries_load_and_malformed_ones_are_refused_by_index` ([`mycelium-core/src/config.rs`](../../mycelium-core/src/config.rs)).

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
  `requestId` on a gateway that mints `call:` mandates, and is answered `202` with no body **at once** — the revocation
  is forwarded, and its durable write runs on a task of its own, a refusal logged (§9 O17, [§231](../guide/deprecations.md#231-a-cancels-answer-is-bounded-past-the-bound-it-is-delivery_unknown-and-notificationscancelled-answers-at-once-2440-identity-and-lifecycle-9-o17)); a call not sent
  is answered `not_sent` within [`cancel_answer_timeout_ms`](../reference/configuration.md#cancel_answer_timeout_ms)
  while its term's revocation is written ([§114](../guide/deprecations.md); another principal's finds nothing and is counted, `mcp_cancels.unmatched`). **The gateway issues no
  `Mcp-Session-Id`**, so the cancel is keyed by principal and request id: clients that share one token can cancel
  each other's calls — give each its own token. After the gateway has restarted the cancel still works under `[persistence]`
  ([mandates](mandates.md)), for a caller with an identity only. **A tool registered with
  the default `register_mcp_tool` is presumed stoppable**: dropping its handler's future stops what that future
  does, not work the handler spawned for itself. **A declared bridge** sees a server only through its probes: a
  restart between two probes that leaves the tool list as it was is not seen (nothing needs re-establishing — the
  bridge keeps no MCP session), one failed probe withdraws the tools until the server answers again, and the
  section is read once — a change takes a restart. The masking of an echoed credential matches the value's bytes as
  the server's decoded JSON strings carry them; an echo the server encoded otherwise (base64, percent-encoding,
  split across strings) is not masked. A name refused because another source held
  it is not registered later when that source lets it go, until the server's list changes or the bridge re-bridges.
  **A tool provided from an SDK stream** is reachable only through its own node's gateway, not from other nodes. It is
  served one call at a time, like any tool: a slow answer delays the calls behind it, by at most 25 s each, after which
  the node stops waiting (`cancel`, `timed_out`); a `cancel` is the node's own stop and promises nothing about the SDK
  process's work; an answer is bound to the principal, not the stream, so processes sharing one token can answer each
  other's calls. A node that predates the marker still lists the tool and sends it calls, which its node refuses. The
  "no other node provides it" check is a snapshot of the records the node holds.
- **Evidence:** the ledger row
  [after a revocation every door runs nothing](../operations/what-is-proven.md#revocation-every-door-runs-nothing), `/mcp`
  among the doors.

### Providing a tool from an SDK application

A Python or TypeScript application opens a stream, and the node registers and serves the tool for it (`serve_tool` and
`respond_tool` in Python, `serveTool` and `respondTool` in TypeScript). It cannot write `tools/{name}/{node}` itself or serve
`mcp.invoke` on `rpc/serve`: either would let one client forge another's registration or answer its calls first.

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
  | the client's signature | `tls` builds, when the client signed the call (`cs`/`cn`); an unsigned call is refused `client_signature_required` when its principal has a client certificate on record, and not checked otherwise |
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

## Go deeper

- **Guide:** [give agents tools, and let agents call each other](../develop/tools-and-agents.md), including
  [§ Bridging an external MCP server](../develop/tools-and-agents.md#bring-in-the-tools-of-another-server);
  [20 § Which tools an agent may actually call](../guide/20-authorising-actions.md#which-tools-an-agent-may-actually-call).
- **Runbook:** [rbac](../operations/rbac.md) for `mcp:invoke` and `mcp:provide`.
- **Design:** no design record; the guide is the record.
- **Code:** [`src/agent/mcp_handle.rs`](../../src/agent/mcp_handle.rs) and [`src/agent/mcp.rs`](../../src/agent/mcp.rs);
  the gateway's `/mcp` in [`src/agent/http/`](../../src/agent/http/mod.rs).
