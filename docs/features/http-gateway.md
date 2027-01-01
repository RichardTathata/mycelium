# The HTTP gateway and its credentials

## What it is

The gateway is a node's HTTP edge: the KV, mesh, consensus and MCP routes (and A2A where it is mounted) that SDK clients, browsers and
external frameworks reach, served from `http_port` in a build with the `gateway` feature. Once a credential model is
configured — a shared bearer, or under `compliance` scoped or named tokens with a per-route scope floor, or
[single sign-on](gateway-sso.md) — every non-public route needs it. With none the gateway is open, which it may be
only on loopback: bound beyond it, it refuses to start unless that is explicitly waived. The resolved principal and its granted [scopes](../guide/00-concepts.md#scope) travel to the
handler.

## When to use it, and when not

- **Use it when** a client outside the Rust process — the Python or TypeScript SDK, a browser, an A2A or MCP
  client — needs to reach the fleet.
- **Not when** the client must be authorised per action, not per route: a token's scope admits a route, and what it
  may do there is the [action evaluator](action-authorisation.md)'s decision.

## Turn it on

Build with `gateway` (the published node has it) and set the port; credentials under `compliance` for the token
tables. The two-domain scaffold's [`kitchen-gw.toml`](../../templates/two-domains/nodes/kitchen-gw.toml), which CI's
two-domains job starts, sets a gateway on loopback.

- [`http_port`](../reference/configuration.md#http_port) and [`http_addr`](../reference/configuration.md#http_addr):
  where it listens; a non-loopback address with no credential refuses the start.
- [`gateway_auth_token`](../reference/configuration.md#gateway_auth_token): one shared bearer; a blank one is refused.
- [`gateway_named_tokens`](../reference/configuration.md#gateway_named_tokens) (preferred) and
  [`gateway_scoped_tokens`](../reference/configuration.md#gateway_scoped_tokens): token tables with scopes, under
  `compliance`; a table in a build that cannot enforce it refuses the start.
- [`gateway_allow_unauthenticated`](../reference/configuration.md#gateway_allow_unauthenticated): the explicit,
  insecure waiver for an exposed open gateway.
- [`gateway_max_connections`](../reference/configuration.md#gateway_max_connections) and
  [`gateway_cors_origins`](../reference/configuration.md#gateway_cors_origins): the connection cap and the browser
  origins answered.
- `an_exposed_gateway_with_no_credential_refuses_to_start`, in [`src/lib_tests.rs`](../../src/lib_tests.rs).

## See it work

No runnable example exists for the gateway on its own: the [example index](../../examples/README.md#the-capability-matrix)'s
examples use it as their edge. The end-to-end run of the credential model is a test in
[`src/agent/http/gateway_caller_tests.rs`](../../src/agent/http/gateway_caller_tests.rs):
`named_tokens_alone_still_close_the_gateway` — with only a named-token table, no bearer and an unknown bearer are
refused 401, a named token is admitted to what its scopes allow, and a read token's write is refused 403. That a
token resolves to its own principal is `token_identities_are_qualified_by_the_issuing_gateway`, in the same file.

## What it guarantees, and what it does not

- **Rule:** [`gateway.auth`](../reference/rule-catalogue.md#gatewayauth) — deny by default under `compliance`;
  open only on loopback.
- **Guarantees:** [`gw.not_open`](../reference/guarantee-catalogue.md#gw.not_open),
  [`gw.exposed_closed`](../reference/guarantee-catalogue.md#gw.exposed_closed),
  [`gw.extra_routes_auth`](../reference/guarantee-catalogue.md#gw.extra_routes_auth) (required by both secure
  profiles) and [`gw.token_tables`](../reference/guarantee-catalogue.md#gw.token_tables).
- **Every route is closed unless declared public** (SR1, [deprecations §233](../guide/deprecations.md)). A route
  answers without a bearer only when it is declared public: the library's `/health`, `/ready`, `/stats`, `/metrics`
  and `/bulk/{corr_id}` (a capability URL), and with A2A the two card paths; `POST /a2a` is admitted by its
  evaluator and `/federation/catalog` by the federation credential. An embedder or companion declares its routes
  with `GossipAgent::with_declared_routes` — `DeclaredRoutes::public(path, reason, handler)` or `gated(path, scope,
  handler)` — and a router merged with `with_http_routes` is gated, every route of it and its fallback. The
  default-closed layer decides on the route the router matched (`MatchedPath`), never on the raw path. A public
  wildcard, a public path whose first segment is a parameter, and a parameter under `/.well-known/` are refused at
  registration, so `/.well-known` is never a public prefix; two routers registering one path and method are
  `start()`'s error, before anything is started (an abort at start under `panic = "abort"`). The tests are
  `every_registered_route_is_in_the_public_set_or_closed`, which enumerates the route tables,
  `an_undeclared_merged_route_outside_the_gated_prefixes_answers_401`,
  `a_route_declared_public_answers_without_a_bearer`, `a_merged_routers_fallback_is_gated`,
  `a_route_conflict_between_routers_is_an_error_of_start` and, under `compliance`,
  `a_merged_route_requires_its_declared_scope`, in [`http_tests.rs`](../../src/agent/http/http_tests.rs); and that
  the decision does not follow the raw path, `normalised_and_canonical_urls_get_the_same_decision` and
  `a_fixed_table_of_known_confusions_is_unresolved_or_equal` (SR2,
  [`route_normalisation_tests.rs`](../../src/agent/http/route_normalisation_tests.rs)): a URL spelled another way
  resolves to nothing or to the same route under the same decision.
  **Not covered:** a router merged with `with_http_routes` has no table, so no test enumerates its routes (it is
  closed by construction, and the second test checks one); the `/gateway/*` nest is gated by its own layer and the
  scope table, not by a declaration.
- **The raw KV routes are for application keys, in both directions.** `/gateway/kv`, `/gateway/kv/quorum` and the
  consistent set and get refuse a key in a namespace the substrate or a companion owns — **403** `protected_key`,
  whatever the scopes, naming the route that owns it — so `kv:write` and `kv:read` reach nothing another scope
  guards. `/gateway/kv/keys` lists names only, and not those under `grant/`, `mailbox/`, `audit/`, `sys/audit/`, `sys/audit-checkpoint/`,
  `sys/client-cert/`, `mandate/`, `rights/`, `sched/` or `call/`. One table decides both directions
  (`OWNED_KV_PREFIXES`, in [`authz.rs`](../../src/agent/http/authz.rs)); the tests are
  `the_raw_kv_routes_refuse_governance_intents`, in [`http_tests.rs`](../../src/agent/http/http_tests.rs), and one
  per read door in [`kv_read_tests.rs`](../../src/agent/http/kv_read_tests.rs).
- **The log routes are for application streams, in both directions.** Append and compact, and scan, subscribe and
  group subscribe, refuse a stream under `cn/`, `wiki/` or `reason/` — a commitment's records, a wiki's durable
  proposals, a reasoning trace — **403** `protected_stream`, whatever the scopes and whether or not the stream
  exists; a read's refusal says how the stream is read, and a subscribe is refused before any event is sent or a
  claim proposed. So `consensus:read` and `consensus:write` reach nothing `llm:read` or a component guards. One
  table decides both directions (`OWNED_LOG_STREAMS`, in [`authz.rs`](../../src/agent/http/authz.rs)); the tests
  are one per read door in [`log_read_tests.rs`](../../src/agent/http/log_read_tests.rs) and, for the writes,
  `the_raw_kv_routes_refuse_governance_intents`. The key names follow: `/gateway/kv/keys` leaves out every name
  under `log/cn/`, `log/wiki/`, `log/reason/` and the same three under `clog/`, derived from the same table
  (`the_raw_listing_hides_a_component_streams_key_names`; [deprecations §101](../guide/deprecations.md)).
- **The slot routes are for application slots, in both directions.** `GET /consensus/{slot}` refuses a slot a
  component owns — `cn/` (a commitment's award), `clog/` (a consumer group's claim), `electorate/`, `ae-seat/`,
  `capauthz/`, and `consistent/{key}` for an owned key — **403** `protected_slot`, whatever the scopes, before the
  store is read, so the answer is the same whether or not anything was decided; the refusal says how the decision
  is read (an electorate: `GET /gateway/govern`, `govern:read`). It still reads a lock's slot and a leader's — the
  operator's read of a holder — and every application slot. `POST /gateway/consensus/cross_group_propose`, the one
  route whose body names the slot, refuses a proposal in those families and in `lock/`, `leader/` and
  `consistent/`, naming the route that proposes there, before anything is proposed. So, on these two routes,
  `consensus:read` reads nothing `govern:read` or a component guards, and `consensus:write` decides no award,
  policy, seat or claim. One
  table decides both directions (`SLOT_FAMILIES`, in [`authz.rs`](../../src/agent/http/authz.rs)); the tests are
  one per door in [`slot_guard_tests.rs`](../../src/agent/http/slot_guard_tests.rs), the table's rows pinned
  against the substrate's own family lists, and `a_committed_award_is_not_read_or_proposed_through_the_slot_routes`
  in `mycelium-commitment`. **Not covered:** the slot *names* are still listed by `/gateway/kv/keys` under
  `consensus/` (critique plan row CR24). The signal routes, which take a caller-chosen *kind* and so reached a
  slot's value by another door, refuse the consensus kinds — the next item
  ([rbac](../operations/rbac.md), [deprecations §102](../guide/deprecations.md)).
- **A kind the caller names is never the substrate's own.** Ten doors take a signal kind from the request: the two
  signal streams, the serve stream, the mailbox stream and the six raw send routes. Each refuses the consensus
  protocol's kinds (`consensus.propose`, `consensus.vote`, `consensus.commit`, `consensus.nack`), the node-to-node
  `sys.explain` and `sys.replica-sync.v1`, `sys.call-cancel.v1`, `sys.process-ask.v1`, `sys.process-is.v1`, the bulk transport's ticket `invoke.bulk`, and any kind starting
  `consensus.` or `sys.` — **403** `protected_kind`, for every token. The send routes and the mailbox stream
  refuse the reply kinds `rpc.result` and `bulk.result`; and the signal streams, the mailbox stream and the send
  routes refuse a hosted capability's `cap.invoke/…`, which is called as a tool through `/mcp` (a capability in
  the `tool` namespace; one in another namespace has no gateway route). So `mesh:read` reads no consensus
  proposal and no bulk payload, `mesh:write` sends no commit and no `rpc.result` or `bulk.result` and invokes no component, and neither
  reaches a peer's event ring. One list decides (`SUBSTRATE_KINDS` and `is_substrate_kind`, in
  [`src/agent/mod.rs`](../../src/agent/mod.rs)); the tests are in
  [`substrate_kind_tests.rs`](../../src/agent/http/substrate_kind_tests.rs), five of them the proofs of what the
  doors did before, and one that classifies every kind constant as refused or open by decision and fails on a new
  one. **Not covered:** a kind outside every list is open; the supervisor signals are unsigned (any `mesh:write`
  holder can veto; it fails closed); a tap on an ordinary RPC kind shows its requests' caller envelope and
  mandate; and the mailbox stream refuses these kinds where a *member* filled the mailbox too
  ([rbac](../operations/rbac.md), [deprecations §103](../guide/deprecations.md)).
- **Not built:** on a credentialed node `/health`, `/ready`, `/stats`, `/metrics`, `/bulk/{id}` and the A2A
  descriptor stay public and `/a2a` admits an anonymous caller (the `gw.exposed_closed` row); a bearer crosses the
  wire in cleartext unless the gateway serves [TLS](gateway-tls.md); a reverse proxy in front of the node normalises
  paths its own way, which is the operator's.
- **Evidence:** the [what-is-proven](../operations/what-is-proven.md) ledger's
  [companion RPC kind row](../operations/what-is-proven.md#companion-s-rpc-kind-needs-family).

### What the routes answer, and what they do not

A raw-HTTP client (or an SDK reader checking what a verb really does) needs the routes and their
shapes; the SDK READMEs carry the receipt narrative, this table carries the wire (`src/agent/http/`, one file per route family):

| Route | Body → answer | What it proves |
|---|---|---|
| `GET /gateway/kv?key=K` | → `{"found": true, "value_b64": "…"}` or `{"found": false}`; **403** `{"ok": false, "error": "protected_key", "message"}` for a key in a namespace the substrate or a companion owns, the message naming the route that reads it | a local read of an application key |
| `POST /gateway/kv` | `{"key", "value_b64"}` → `{"ok": true, "operation_id", "local_durability", "local_durability_error"?}` | the write's **receipt**: rung 1, and rung 2 as `local_durability` (`on_disk` · `buffered` · `not_configured` · `failed`, the SDKs' vocabulary) |
| `POST /gateway/kv/quorum` | `{"key", "value_b64", "min_acks", "timeout_secs"}` → `{"ok", "acks_received"}` or `{"ok": false, "error": "timeout", "acks_received", "unknown_peers"}` | rung 3: `unknown_peers` is *silence*, not refusal — `DeliveryUnknown` in the receipt vocabulary |
| consensus commits (`/gateway/overlay/consistent/set`, …) | → `{"ok": true, "local_durability", "local_durability_error"?}` | rung 2 for the commit: `on_disk`, `not_configured` (nothing was promised) or `failed` (committed, not established on that node's disk; the error says why). Not committed: **409** `{"ok": false, "error": "superseded"}` (`SupersededError` in both SDKs) (the slot was decided for another value — the normal answer to a concurrent loser), 409 `topology_unsatisfied` (and `electorate_unavailable` from lock and elect), **504** on a timeout |
| `GET /gateway/signal/sse/{kind}` | SSE; event name = the kind; data `{"kind", "sender", "payload_b64", "nonce"}` | delivered to **this** subscriber. The node holds at most 256 undelivered signals per subscription and drops past that, logging `Signal handler channel full; signal dropped` — signals are best-effort |
| `GET /signals/{kind}` | the same event; data `{"kind", "sender", "payload_b64", "nonce", "payload"}` — `payload` is the same base64 as `payload_b64`, kept for readers of the older shape | as above |

Scopes: `kv:read` for the GET, `kv:write` for both POSTs; `mesh:read` for the two signal streams
([rbac.md §2](../operations/rbac.md)).

**What an SDK raises on a 403 refusal.** `protected_kind` raises `ProtectedKindError` in both SDKs, from every verb
that names a kind — `emit`, `rpc_call` / `rpcCall`, `deliver_event` / `deliverEvent`, `emit_reliable` /
`emitReliable`, `rpc_serve` / `rpcServe`, `on_signal` / `onSignal` and `mailbox`. The gateway answers it for protected work
(`mcp.invoke`, `skill.invoke`, `llm.invoke`, `protected_rpc_kinds`), for **the substrate's own kinds** — the four
`consensus.*` kinds, `sys.explain`, `sys.replica-sync.v1`, `sys.call-cancel.v1`, `sys.process-ask.v1`, `sys.process-is.v1`, `invoke.bulk` and anything starting `consensus.` or
`sys.` — at every one of those doors, for the reply kinds `rpc.result` and `bulk.result` (answer a served request
with `rpc_respond` / `rpcRespond`), and for a hosted capability's `cap.invoke/…` on the signal and mailbox
streams and the send verbs (call a component as a tool through `/mcp`). No scope opens them. These cases are stub-tested in both SDKs; no
live suite exercises them.
`protected_key` raises `ProtectedKeyError` (`.key`) and `protected_stream` `ProtectedStreamError` (`.stream`),
each carrying the gateway's message. The read verbs raise the same two:
`ProtectedKeyError` from the raw KV reads and `ProtectedStreamError` from `scan_log` / `scanLog`, `subscribe_log` /
`subscribeLog` and `subscribe_log_group` / `subscribeLogGroup`, the subscriptions before any entry. No scope fixes either refusal: use the route the message names. `cross_group_propose` / `crossGroupPropose` raise a third,
`ProtectedSlotError`, for a slot in a family a component or one of the substrate's own verbs proposes in — a
commitment's award, a lock, a leader, a consistent write (same SDK versions).

**A dropped stream is not resumed — not built: the gateway has no resume point.** No SSE route
(`/gateway/signal/sse/{kind}`, `/signals/{kind}`, `/gateway/rpc/serve/{kind}`, `/gateway/mailbox/{kind}`,
`/gateway/overlay/log/subscribe`, `/gateway/overlay/log/group/subscribe`) sends an event `id:` or reads
`Last-Event-ID`, so neither SDK reconnects: the stream ends, or raises the transport's error, when the
connection drops. A client re-opens it in a loop, and what it misses in the gap depends on the stream:

| Stream | On re-open |
|---|---|
| signals (`on_signal` / `onSignal`, `/signals/{kind}`) | nothing emitted in the gap is delivered later — signals are best-effort |
| `rpc_serve` / `rpcServe` | a request that arrived in the gap reached no server; its caller timed out, which is *unknown*, not *not done* |
| `mailbox` | the gateway deletes each event as its stream **hands it to the HTTP connection** (`src/agent/http/mesh.rs`, `open_mailbox_acked`), so the re-opened stream delivers everything still queued at the drop; two streams of one kind never hand out the same event (one in-flight set per kind), and what one dropped holding goes to the other. A connected but stalled stream holds the events it has claimed from its siblings until it reads them or its connection drops. What the connection had accepted — written to the socket, in the kernel's buffers, not yet read — is gone: handed to the connection is not received. An event that must not be lost needs an application-level acknowledgement, or a log or tuple space instead |
| `subscribe_log` / `subscribeLog` | resume with `since` = the highest `hlc` handled (not the most recent, which can be lower), and expect that stamp's entries again — `since` is an inclusive floor, not a resume token, and `hlc + 1` skips a sibling at that stamp that arrives later. An entry stamped below `since` that arrived in the gap, or arrives after, is not delivered: a lossless resume reads the gap with `scan_log` and drops what it has handled |
| `subscribe_log_group` / `subscribeLogGroup` | ends without an error when the consumer's lease does, so re-open it in a loop; contends for the group's claim again and resumes from the group's recorded position — the last entry's `(hlc, key)` — which moves when the stream **hands the entry to the HTTP connection**, not when the client finishes it: entries still queued at the drop are sent again, one the connection had accepted is not |

**Timeouts and path segments.** The routes that read `timeout_secs`, `lease_secs`, `interval_secs` or `ttl_secs` as an integer
(`rpc/call`, `scatter`, `overlay/emit_reliable`, `wiki/ingest`, the tuple `take`s, `capability/advertise`,
`units/declare`, `overlay/lock/acquire`) get whole seconds from both SDKs, a fraction rounded up (the tuple `take` keeps `0`, its poll); a negative, non-finite or past-`u64`
value is refused by name before any request. `capability/advertise` and `units/declare` hold `interval_secs` and
`lease_secs` to `1..=3600` (both SDKs refuse `0` and a larger value locally) and answer **400 `timer_out_of_range`** naming the field otherwise — a value that is
not a whole number included. Both answer **400** to a
capability or requirement whose `ns` or `name` is empty or holds a `/`, or is `locality`/`self` (the node's own
locality entry); `capability/advertise` names it `invalid_capability_name`, and `units/declare` refuses the file,
which also refuses a group name holding a `/`. `/gateway/kv/quorum` reads `timeout_secs` as a float and is sent as
given. A caller-supplied value that becomes one path segment — a kind, a prompt's `ns`/`name`, a run or blob id,
a domain, a handle or guard id — is percent-encoded, and a value that cannot be one segment (`.`, `..`, empty, a
lone surrogate) is refused before any request. `scatter_gather` / `scatterGather` wait for **one** reply unless told otherwise
(`min_ok` / `minOk`), the gateway's own default.

## Go deeper

- **Guide:** [09, security](../guide/09-security.md) and [use Python, TypeScript or an agent framework](../develop/sdks-and-frameworks.md)
  for the SDK clients.
- **Runbook:** [rbac](../operations/rbac.md) (build, the scope vocabulary, verification, failure modes) and
  [production readiness](../operations/production-readiness.md).
- **Design:** no design record; [`plans/post-360-hardening.md`](../plans/post-360-hardening.md) row P1 is the record
  of the refusal of an exposed open gateway.
- **Code:** [`src/agent/http/`](../../src/agent/http/mod.rs), one file per route family; `gateway_auth` and
  `required_scope` in [`authz.rs`](../../src/agent/http/authz.rs).
