# Mycelium — RBAC / Identity Operations Runbook

Operator-facing configuration and verification for the WS1 RBAC subset
(`compliance` feature). Concept and API: [`docs/guide/09-security.md`](../guide/09-security.md)
§Role-based access control. Architecture invariants: `CLAUDE.md` §RBAC / identity.

The `compliance` feature is `["gateway", "tls"]`. **TLS is a hard prerequisite** —
roles are Ed25519-signed by the node's TLS identity key, so a node with no
`GossipConfig::tls` cannot advertise roles (`advertise_roles` returns
`InvalidField { field: "tls" }`).

---

## 1. Build & enable

```bash
cargo build --features compliance        # library / embedding
cargo build --bin skillrunner --features compliance
```

```rust
let mut cfg = GossipConfig::default();
cfg.tls = Some(TlsConfig::default());    // required: signs roles, mTLS transport
// gateway ACLs (optional):
cfg.gateway_scoped_tokens = vec![
    GatewayToken::new("orchestrator", vec!["kv:read".into(), "kv:write".into(), "mesh:write".into()]),
    GatewayToken::new("readonly", vec!["kv:read".into()]),
];
// Prefer NAMED tokens (2.13.0): the principal a provider sees is `token:{issuer}/{name}`
// instead of a positional `token:{issuer}/#{i}`, so rotating one token does not renumber
// the rest. Fields: name · token · scopes (`GatewayNamedToken`, mycelium-core/src/config.rs).
cfg.gateway_named_tokens = vec![
    GatewayNamedToken::new("ci-bot", "…", vec!["mcp:invoke".into()]),
    GatewayNamedToken::new("skill-server", "…", vec!["mesh:serve".into()]),   // serves RPC kinds; cannot call them
];
// From the environment: GOSSIP_GATEWAY_NAMED_TOKENS="ci-bot|…|mcp:invoke;skill-server|…|mesh:serve"
// (entries `;`, fields `|`, scopes `,`; a malformed entry refuses the whole variable at startup).
// Or the TOML file `GossipConfig::load_from_file` reads. The issuer prefix is
// `gateway_identity_issuer` (default: this node's id). Scopes match exactly or "*": a scope such
// as `llm:*` is refused by `validate()` rather than silently admitting nothing.
```

**Both token tables need a `compliance` build.** `gateway_named_tokens` and `gateway_scoped_tokens`
are enforced only when the node is built with `--features compliance`. A build without it — the
default `mycelium` binary and the demo images — **refuses to start** with either table set, naming
the field and the feature. Before that fix (2026-10-02) such a build parsed the table, ignored it,
and with no `gateway_auth_token` served every gateway route to an anonymous caller. **Check any
deployment that sets a token table**: an unauthenticated `GET /gateway/kv/keys` must answer 401,
and a node that now refuses to start was running open. The positional `gateway_auth_token` works
in every build, as full access. **The same holds for an `[oidc]` table** ([sso.md](sso.md)): without
`compliance` it was silently dropped at parse time; a build without the feature now refuses to start
with one set. And **`[tls]` / `[gateway_tls]` need a `tls` build** — without it they were accepted and
ignored (plaintext gossip, bearers in cleartext); such a build now refuses them by name.

Every node must be of one fleet, under one CA: make it with `mycelium tls ca` and issue each node its certificate
([cert-rotation.md](cert-rotation.md#issuing-node-certificates-off-node--the-ca-key-stays-with-you-idca_key_off_node)).

---

## 2. Scope vocabulary (gateway ACLs)

Coarse `resource:verb` families. A route admits a token holding the required
scope **or** `"*"`. Unmapped routes require `admin` (deny-by-default).

| Scope | Grants |
|---|---|
| `kv:read` / `kv:write` | `GET /gateway/kv*` / `POST`,`DELETE /gateway/kv*`, `/kv/quorum` — **application keys only** (2.27.0): a key in any namespace the substrate or a companion owns (`src/lib.rs` § KV namespace ownership: `sys/`, `consensus/`, `grp/`, `cap/`, `req/`, `prompts/`, `log/`, `mailbox/`, `installable/`, the companions' …) is refused **403** `protected_key` whatever the scopes, naming its route where it has one; the LangGraph checkpointer's `ckpt/`/`ckptw/` rows, the mesh manifest (`manifest/`), the schema registry (`schemas/`) and an application's `agent/{node}/provision/…` report stay writable; the log routes refuse a stream under `cn/`, `wiki/` or `reason/`, which those components own. So `kv:write` no longer reaches what `govern:write`, `llm:write`, `mesh:write`, `cap:write` or `consensus:write` guard. **Reads follow the same table** (the kv:read decision, 2026-11-12; [deprecations §99](../guide/deprecations.md)): `GET /gateway/kv?key=` of an owned key is **403** `protected_key`, naming the route that reads it, so `kv:read` no longer reaches what `grant:read`, `audit:read`, `govern:read`, `llm:read` or `consensus:read` guard; `GET /gateway/kv/keys` lists key **names**, leaving out a component's log streams' (`log/cn/`, `log/wiki/`, `log/reason/` and the same three under `clog/`, [§101](../guide/deprecations.md)) and those of `grant/`, `mailbox/`, `audit/`, `sys/audit/`, `sys/audit-checkpoint/`, `sys/client-cert/`, `mandate/`, `rights/`, `sched/` and `call/` (a `prefix` inside one of them is 403 `protected_key`) and listing every other namespace's |
| `grant:read` / `grant:issue` | `GET /gateway/grants/pending`, `GET /gateway/grants/issued/{request}` (what became of a request, with the signed grant: every holder's, as `pending` lists every holder's requests) and `GET /gateway/grants/stream` (SSE) / `POST /gateway/grants/{agent}/{request}` / `POST /gateway/grants/{agent}/{request}/revoke` — a supervisor's door to the grant requests agents wrote. `grant:issue` opens the issue and revoke routes to a decision its decider signed (an unsigned body is `403 decision_unsigned`), and is what the decider itself must hold here; **the evaluator decides who may grant, refuse or revoke** (`grant.issue` · `grant.refuse` · `grant.revoke` on `tool:{tool}@{agent}`, the caller as the actor), so the scope is not itself an approval; a grant is revoked at the node that issued it |
| `grant:relay` | `POST /gateway/grants/{agent}/{request}` and `.../revoke` **carrying a decision a decider signed**: the route admits `grant:issue` **or** `grant:relay`, and refuses an unsigned body under either, `403 decision_unsigned`. The relay decides nothing: the decider — a client-certificate holder holding `grant:issue` here — is the actor. An older gateway refuses the scope at the route, so it admits nothing there. |
| `cap:read` / `cap:write` | capability resolve, shard owner / advertise, drop; `POST /gateway/units/declare` (an SDK agent's unit file, under one handle) is `cap:write`. A `cap:write` client can advertise **any** capability, a companion's `{ns}.primary` role included — that is `cap:write`'s meaning and is not gated by the companion scopes; what it is then *sent* is gated at the serve door (`mesh:serve` plus the family's `:write`) |
| `fleet:read` | `GET /gateway/fleet`, `/gateway/explain`, `/gateway/diagnose` (legible emergence) and `GET /gateway/guarantees` (the startup report, recomputed live) |
| `govern:read` / `govern:write` | `GET /gateway/govern` / `POST /gateway/govern/{tuning,timing,membership,profile,topology-override,group}` (and `DELETE /gateway/govern/group`) — the governors' admission contract and the control profile ladder (`control-profiles.md`) |
| *(none)* — `/a2a` | **No scope is required on this route.** Auth is *optional*: a federation credential names the partner; a bearer resolves to a principal but its **scopes are dropped**; nothing presented is anonymous. Authority here comes from an `ActionEvaluator`, not the scope table — and with no evaluator attached an anonymous caller reaches skill dispatch. `with_a2a()` warns in that configuration. Since 2.32.0 a task is **owned by the identity that created it**: `tasks/get`, `tasks/cancel` and a re-send under an existing id answer only that principal (`-32004` otherwise; an anonymous task is answered only on the response that created it) |
| `mesh:serve` | the RPC serve stream (`/gateway/rpc/serve/{kind}`) and `/gateway/rpc/respond`: **serving without the power to call**. **Serving a companion's kind** (`blackboard.*`, `tuple.*`, `wiki.*`) **also needs the family's `:write`** — answering a board's requests is writing the board, whatever the verb — refused `403 insufficient scope` naming it; a declared skill naming a companion kind reaches this door and is gated the same (external review 2026-10-31 F1, #714's review). Since 2.32.0 `rpc/respond` is also bound to the request: it answers only a nonce *this principal's own* serve stream delivered and has not yet answered (`403 unserved_request` otherwise) — the scope alone bound neither a kind nor a request, so any holder could pre-empt any in-flight call by nonce. A repeat answer from the same principal (a replicated serve loop) is `200 {"duplicate": true}` and dropped. Added 2026-09-25 (closure plan C1). The one-release window that admitted a `mesh:read` or `mesh:write` token here closed in 2.18.2: such a token now gets `403 {"required_scope": "mesh:serve"}` — reissue it |
| `schedule:run` | `GET /gateway/schedules/run` (SSE), `POST /gateway/schedules/ack` and `GET /gateway/schedules/last?id=` (the caller's own schedule's last run, per node that held it — the read the raw KV routes refuse; an unsigned record any admitted member can write or tombstone, reported as the loop reads it, without the loop's period, phase and 64-slots-ahead rules) (adopter-surface Y12): declare one `[[schedule]]` and receive its runs — the node stands in the schedule's holder band for the client while the stream is open — and answer each run. Its own scope, not `mesh:serve`: the stream makes the node a candidate and records slots in `sched/`. A run is answered only by the principal it was handed to and by its unguessable run id (`403 unserved_run` otherwise); the node must match the schedule's `holders`, which `cap:write` advertises. **A schedule is its principal's**: it runs as `{id}~{principal}`, so a token cannot reach an application's schedule or another principal's of the same id — and **every client presenting the same token (or, on an open gateway, every client: `anonymous`) shares one namespace**, so give each client that must not touch another's schedules its own token. **A static token (legacy, positional or named) needs `gateway_identity_issuer`**, the same on every gateway: its principal is `token:{issuer}/…`, and unset the issuer is each node's own id, so the stream refuses it (`422 issuer_not_fleet_wide`); OIDC and an open gateway's `anonymous` need nothing. **A `GET` that changes state**, as `rpc/serve/{kind}` is: opening the stream makes the node a candidate, so on an open gateway (loopback only, unless `gateway_allow_unauthenticated`) any local process — a web page's request included — can open one |
| `mcp:provide` | `POST /gateway/mcp/provide` (body `{name, schema, description, stops_on_cancel}`, at most 64 KiB; answered with an event stream) and `POST /gateway/mcp/provide/respond` (#974): **provide an MCP tool from a client's stream**. The node registers `tools/{name}/{node}` for the stream, marked gateway-hosted, and serves the tool itself; it withdraws the tool when the stream ends. **The tool is callable only through this node's gateway**: other nodes' `/mcp` and grant door pass it over, and this node refuses a call its gateway did not dispatch (`gateway_hosted_tool`); a name another node provides is refused `409` at open, and a provider whose record arrives later is chosen over the stream. A call reaches the stream through `/mcp` after what this node runs: `mcp:invoke` in a `compliance` build whose gateway authenticates (without `compliance` no scope is checked, this one and `mcp:provide` included); the client's signature (`tls`, when the client signed); the evaluator preflight and grants (`tls`, an evaluator attached); the caller-context check (signed only when the node has a TLS identity); provider enforcement (`tls`, enforcement on) — authorise in the tool what the node does not. An embedder's route calling `rpc_call_as(.., "mcp.invoke", ..)` also reaches it, with only that route's checks. A call nobody waits for any more — a second delivery, or one whose dispatcher gave up — is dropped unanswered and counted (`GET /stats` `gateway_hosted_calls_dropped`, beside `caller_envelopes_replayed`). A name another principal, a Rust tool or a bridge holds on the node is `409 tool_name_held`; **the same principal's new stream takes its own name over** (a reconnect). At most 16 streams per principal and 256 per node (`429 too_many_provided_tools`), 60 opens per principal a minute (`429 provide_rate_limited`); `409 tool_name_settling` (retry) while the same principal's own open of the name is in flight. An answer is taken only for a call handed to a stream **the same principal** opened (`403 not_your_stream`; `404 unknown_call` once answered, cancelled or ended) — so processes sharing one token can answer, and take over, each other's: give each its own token. Its own scope, not `mesh:serve`: providing a tool is a different power from serving raw kinds, and `rpc/serve/mcp.invoke` stays refused (§52), as do raw `tools/` writes (§19) |
| `mesh:read` / `mesh:write` | signal SSE (`/gateway/signal/sse/{kind}` **and** the node-level `/signals/{kind}` — never a protected kind, which both refuse `403 protected_kind` since 2.32.0, **nor one of the substrate's own kinds (`consensus.*`, `sys.*`, `invoke.bulk`), an RPC reply kind or a hosted capability's `cap.invoke/…` kind** ([deprecations.md §103](../guide/deprecations.md)) — the raw send routes refuse the same kinds; **a companion's kind on either stream also needs the family's `:read`** — `board:read`, `tuple:read`, `wiki:read` — whatever the kind's verb, because a tap receives every frame of the kind, payload included, and observing a board's `post` frames is reading the board; refused `403 insufficient scope` naming it), mailbox subscribe (`/gateway/mailbox/{kind}` — **a companion's kind here needs the family's `:read` too**, since delivering one is gated the family's `:write` at `mailbox/deliver`), demand / signal emit, rpc call, scatter, mailbox deliver, shard emit — **a companion's kind on these raw routes also needs that companion's family scope** (external review 2026-10-31 F1): `rpc/call`, `scatter`, `signal/emit`, `mailbox/deliver`, `shard/emit` and `overlay/emit_reliable` map a kind of the form `blackboard.{ns}.{op}`, `tuple.{ns}.{op}` or `wiki.{group}.{op}` to `board:*`, `tuple:*` or `wiki:*` (the read verbs `read`/`depth`/`snapshot`, `depth`/`wal_replay`, `access` to `:read` — `snapshot` and `wal_replay` are the replica-sync reads that answer a board's every fact and a space's items; every other verb under the prefix to `:write`) and refuse `403 {"error": "insufficient scope", "required_scope": "board:write", "kind": …}` a caller whose token lacks it — before this, `mesh:write` alone posted to a board its holder had no `board:write` for — **group membership of a plain group** (`GET`/`POST`/`DELETE /gateway/mesh/group` — a node joins or leaves *itself*; there is no verb for enrolling another node; a group under a membership intent refuses these **403** `governed_group` — its membership moves through `/gateway/govern/group` under `govern:write`, 2.29.0) |
| `consensus:read` / `consensus:write` | overlay log scan, consistent get, **`/consensus/{*slot}` inspection** / consistent set, lock, elect (and `DELETE /gateway/overlay/elect/{group}`, stepping down — node-wide: any `consensus:write` principal may step **this node** down from any group it leads, or elect it with any `ttl_secs` or `"permanent": true`), log append, cross-group propose — consistent set and get refuse every owned-namespace key as the KV routes do (403 `protected_key`), and the log routes are for **application streams only**, in both directions: append and compact, and scan, subscribe and group subscribe, refuse a stream under `cn/`, `wiki/` or `reason/` (403 `protected_stream`) — a commitment's records, a wiki's proposals and a reasoning trace, the last read through `GET /gateway/reason/trace/{run_id}` under `llm:read`. `consensus:read` does not read them. **The slot routes are for application slots, in both directions**: `GET /consensus/{slot}` refuses a component's slot — `cn/` (a commitment's award), `clog/` (a consumer group's claim), `electorate/` (read through `GET /gateway/govern`, `govern:read`), `ae-seat/`, and `consistent/{key}` for an owned key — 403 `protected_slot`, whatever the scopes and whether or not the slot was decided; it **does** read a lock's slot (`lock/{name}`) and a leader's (`leader/{group}`): the holder's or the leader's node id, the operator's read. `POST /gateway/consensus/cross_group_propose` refuses a proposal in those five families and in `lock/`, `leader/` and `consistent/` (403 `protected_slot`, naming the route that proposes in the family), so `consensus:write` decides no award, policy, seat or claim and takes no lock around the lock route. **Not covered:** the slot *names* are still listed by `GET /gateway/kv/keys?prefix=consensus/` under `kv:read` |
| `mcp:invoke` | `POST /mcp` — the MCP JSON-RPC bridge (`initialize`, `tools/list`, `tools/call`); `POST /gateway/grants/request` and `GET /gateway/grants/request/{request}` — a client principal asking for a grant and reading its answer (identity-and-lifecycle I1) |
| `llm:read` / `llm:write` / `llm:invoke` | prompt get/list / prompt put,delete / llm call,stream |
| `audit:read` / `transparency:read` | audit-trail query, and a record by its hash (`GET /gateway/records/{decision,evidence}/{sha256}` — the record a span names, its bytes and its verification, `audit.md` §3a) / revocation transparency log, and the list of keys nodes have ended (`GET /gateway/identity/revoked`) |
| `identity:write` | calling one of this node's earlier keys stolen (`POST /gateway/identity/revoke`; `GET` lists this node's keys and which one is in use); carrying in a revocation the fleet's CA made (`POST /gateway/identity/carry`: it counts by the CA's signature, not by this scope); carrying in what an authority signed, a member's removal or a policy over a capability (`POST /gateway/authority/carry`: the same, by the authority's); publishing a service's client certificate (`POST /gateway/identity/client-cert`, since I1) |
| `federation:read` / `federation:invoke` | federation's **consumer** side (item 2 row 11): `GET /gateway/federation/domain`, `/partners`, `/catalog/{domain}` / `POST /gateway/federation/connect`, `/call`. Split because they are different powers — reading which partners exist is operator information; `connect` and `call` spend this domain's credential on a partner's gateway, under the caller's own name |
| `*` | everything (the legacy `gateway_auth_token` is equivalent) |
| `llm:read` / `llm:write` / `llm:invoke` (companion) | `mycelium-reason`: trace, blob GET, `/v1/models` / blob PUT / `/reason/route`, `/reason/v1/chat/completions` — both routed **as the client** since 0.8.0 (the provider's `request_principal` is the bearer's principal under the secure profile) and behind the action evaluator (`403 policy`), as `/gateway/llm/call` is |
| `wiki:read` / `wiki:write` | `mycelium-wiki`: `/wiki/read`, `/wiki/query` / `/wiki/propose`, `/wiki/ingest` — and the wiki's RPC kinds on the raw mesh routes (`wiki.{group}.access` under `wiki:read`, `wiki.{group}.ingest` under `wiki:write`), which require this scope as well as the route's own; the wiki's handlers judge the *node* that sent the request, which through a raw route is the gateway itself |
| `board:read` / `board:write` | `mycelium-blackboard`: `/bb/read`, `/bb/depth` / `/bb/post`, `claim`, `ack`, `release` — and the same operations as RPC kinds (`blackboard.{ns}.{op}`) on the raw mesh routes, which require this scope **as well as** the route's own (`mesh:write`, or `consensus:write` on `overlay/emit_reliable`) |
| `tuple:read` / `tuple:write` | `mycelium-tuple-space`: `/tuple/depth`, `/tuple/overview` (the cluster-wide monitoring document — `/api/tuple` until 2.32.0, which sat outside the gateway prefix and answered without a bearer; the old path is 404) / `put`, `take`, `take_by_key`, `complete`, `ack` — and the same operations as RPC kinds (`tuple.{ns}.{op}`) on the raw mesh routes, which require this scope as well as the route's own |
| `artifact:publish` | `mycelium-wasm-host` (feature `gateway`): `POST /gateway/artifacts/publish` — one **already-signed** catalogue line, verified against the node's `[hosts].trusted_publishers` **and their bindings** (`[hosts].publisher_namespaces`) and written to `installable/`; refused 403 by name, among others `reserved_namespace` (a substrate namespace or a plumbing mark) and `namespace_not_bound` (a signer bound elsewhere, or bound nowhere). Its own family, not `kv:write`, because it is a narrower power with a check the raw KV route does not make; the raw KV routes refuse `installable/`, and the defence that holds in every case — including a peer writing through Layer I — is still the provisioner's `require_provenance` together with `bind_publishers` |
| `admin` | the deny-by-default fallback for any route not in the table — including any companion path not listed above |

> **Every route is closed unless declared public** (`gw.extra_routes_auth`, SR1; [deprecations
> §233](../guide/deprecations.md)). A route handed to the gateway answers without a bearer only when it is
> declared public, with its reason, through `GossipAgent::with_declared_routes` and `DeclaredRoutes::public`. A
> router merged with `with_http_routes` declares nothing, so every route it brings, and its fallback, is gated: a bearer, and the
> scope `required_scope` names for it — deny-by-default `admin` for a path not in the table above. A route
> declared with `DeclaredRoutes::gated(path, scope, …)` requires that scope instead, and a `403` names it. The
> layer decides on the route the router matched (`MatchedPath`), never on how the request's path is spelled; a
> property test holds the two together — a URL spelled another way resolves to nothing or to the same route under
> the same decision (`normalised_and_canonical_urls_get_the_same_decision`, SR2).
> Until SR1 the gate's reach was a path prefix, and a merged route outside `/gateway/`, `/a2a` and
> `/federation/` answered without a bearer. A reverse proxy in front of the node normalises paths its own
> way; that is the operator's.

> **Since 2026-09-04** companion routes (merged via `with_http_routes`) sit behind this gate at
> all. Before, they answered without a bearer even when the library's own routes demanded one.
> A scoped-token deployment that used companion routes must now grant the family scopes above.

> **Since 2026-09-05** the node-level `/mcp`, `/signals/{kind}` and `/consensus/{*slot}` sit behind
> the same bearer-then-scope boundary as `/gateway/*`. Before, they answered without a bearer even
> with `gateway_auth_token` set — `POST /mcp` `tools/call` invoked any tool in the cluster **with
> the node's own identity**. A scoped-token deployment must now grant `mcp:invoke` to MCP clients
> (e.g. an LLM host's `Authorization: Bearer …` header), `mesh:read` for the SSE stream and
> `consensus:read` for slot inspection; a legacy `gateway_auth_token` grants all of them.
> **SDK clients:** `mycelium-py` ≥ 0.2.4 and `mycelium-ts` ≥ 0.1.1 take the bearer at construction
> (`token=` / `{ token }`) or from `MYCELIUM_GATEWAY_TOKEN`; earlier versions cannot present one.

> **Since 2026-09-23** a deployment whose **only** credential model was `gateway_named_tokens`
> was running an *open* gateway: the auth layer's "is a token model configured?" test counted
> `gateway_auth_token` and `gateway_scoped_tokens` and not the named table, so no bearer was
> required at all and every route was granted exactly the scope it asked for. The tokens
> themselves worked, which is what hid it — presenting one was admitted, and so was presenting
> nothing. Shipped in 2.10.0 and fixed here; **check any deployment on 2.10.0–2.12.0 that
> configures named tokens only** (a request with no `Authorization` header should now be 401).
> `gateway_scoped_tokens`-only and `gateway_auth_token` deployments were never affected.

**Protected RPC kinds are refused on the raw routes** (closure plan C1, 2026-09-25). `rpc/call`, `scatter`,
`signal/emit`, `mailbox/deliver`, `shard/emit` and `overlay/emit_reliable` take an RPC kind from the request body.
`mcp.invoke`, `skill.invoke`, `llm.invoke`, and any kind in `protected_rpc_kinds` (`GOSSIP_PROTECTED_RPC_KINDS`), are
refused there `403` with `{"error": "protected_kind", "kind": …, "message": …}` naming the door to use, whatever the
token's scopes and whether or not `compliance` is built. Before this, a client with `mesh:write` could send
`mcp.invoke` or `skill.invoke` straight to a provider and skip the action evaluator and mandate checks that `/mcp`
and `/a2a` run. The SDKs raise `ProtectedKindError`. **The two signal streams refuse a protected kind the same way**
(`/signals/{kind}`, `/gateway/signal/sse/{kind}`; since 2.32.0): a `mesh:read` holder cannot *observe* protected work.
The streams register on the handler table `rpc/serve` and the native MCP tools register on, and a signal fans to every
receiver, so opening `/signals/mcp.invoke` read every tool call's whole frame — the caller envelope, the carried mandate
and possession proof, the correlation nonce — while the raw routes refused to send that kind. They refuse the
reply kinds `rpc.result` and `bulk.result` too: a reply the caller did not claim (late, or misrouted) fell through to
them, carrying tool and LLM output.

**The substrate's own kinds are refused at every door that takes a kind**
([deprecations.md §103](../guide/deprecations.md), the decision of 2026-11-13). The consensus protocol's four kinds
(`consensus.propose`, `consensus.vote`, `consensus.commit`, `consensus.nack`), the node-to-node calls `sys.explain`
and `sys.replica-sync.v1`, `sys.call-cancel.v1`, the bulk transport's ticket `invoke.bulk`, any kind starting `consensus.` or `sys.`, and what two stores of a
companion say to each other, `tuple.{ns}.store`
(`mycelium::SUBSTRATE_KINDS`, `is_substrate_kind`) answer `403 protected_kind` for every token — `"*"` included —
and in every build:

| Door | Refuses |
|---|---|
| `GET /signals/{kind}`, `GET /gateway/signal/sse/{kind}` (observe) | a substrate kind; an RPC reply kind; a protected kind; **a hosted capability's `cap.invoke/{namespace}/{name}`** |
| `GET /gateway/rpc/serve/{kind}` (serve) | a substrate kind, **whether or not a receiver is registered**; an RPC reply kind; a built-in protected kind |
| `GET /gateway/mailbox/{kind}` | what `mailbox/deliver` refuses: a substrate kind, an RPC reply kind, a protected kind, a hosted capability's kind — **also where a member filled the mailbox** (`ServiceHandle::deliver_event` checks no kind): rename such a mailbox's kind |
| `rpc/call`, `scatter`, `signal/emit`, `mailbox/deliver`, `shard/emit`, `overlay/emit_reliable` (send) | a substrate kind; **an RPC reply kind (`rpc.result`, `bulk.result`)**; a protected kind; **a hosted capability's `cap.invoke/{namespace}/{name}`** — its door is `/mcp` (`mcp:invoke`, the preflight), for a capability in the `tool` namespace; one in another namespace has no gateway route |

Why, each reproduced by a test that failed first (`src/agent/http/substrate_kind_tests.rs`): a `mesh:read` tap on
`consensus.propose` or `consensus.commit` received every proposal and commit in the node's scope, the slot's name
and the value — a commitment's award, an electorate's record, a lock's holder; on a mesh without `[tls]` a
`mesh:write` holder's `consensus.commit` frame on `signal/emit` was written as a slot's decision on every node (a
consensus frame is signed only under `[tls]`, and a learner writes a commit without a quorum certificate); and a
client holding `mesh:read` and `mesh:write` on a provider's own gateway read a call's correlation nonce from a tap
and emitted the `rpc.result` its caller then took as the provider's answer. A `mesh:read` tap on `invoke.bulk`
showed a bulk call's ticket, whose nonce fetched the caller's staged payload from the public `GET /bulk/{nonce}`.
A `mesh:write` token, refused at `/mcp`, got a hosted capability's answer through `rpc/call`. `sys.explain`
through `rpc/call` read a peer's event ring under `mesh:write`, where `GET /gateway/explain` asks `fleet:read`. There is no scope that
opens these kinds and no debugging exception: a decided slot is read through `GET /consensus/{slot}`, and a node's
consensus health through `/stats` and `GET /gateway/explain`. **An application's own kind must not start `sys.`
or `consensus.`.**

**What `mesh:read` and `mesh:write` still reach, stated as it stands** (not changed by §103; critique plan rows
CR26–CR29):
- **Supervisor signals are unsigned.** `agent.approve` and `agent.veto` are ordinary signals, so any `mesh:write`
  holder can emit `agent.veto` for a tool and veto a pending approval, and any `mesh:read` holder sees which
  approvals are asked. It **fails closed**: a veto refuses, and nothing can be approved by a signal (silence
  approves). Give `mesh:write` only to principals you would let veto.
- **A tap on an ordinary RPC kind shows each request's whole frame** — the correlation nonce, the caller envelope
  and a carried mandate with its possession proof. An RPC kind whose calls carry authority belongs in
  `protected_rpc_kinds`, which closes both streams to it.
- **The other kinds the library speaks are observable under `mesh:read` and sendable under `mesh:write`**:
  `boundary.opaque` / `boundary.transparent`, `agent.state`, `artifact.fetch` / `artifact.size` /
  `artifact.fetch_range` and `reason.blob.fetch` (a tap shows the ids asked for, never a reply; a call fetches
  the artifact or blob for an id the caller knows), and a component's `comp/{namespace}/…`. Each is a row marked
  *open by decision* in the test that classifies every kind constant; **a kind outside every list is open**.
- **A member can still answer another member's call**: the reply claim is a nonce and a sender, and a member
  writes its own. The forged reply is closed for a gateway client only, and only for `rpc_call`, `scatter` and
  `bulk_call`, whose reply kinds (`rpc.result`, `bulk.result`) the gateway refuses to send.
- **A reply to `MeshHandle::request` can be forged by a gateway client.** `request` waits on a result kind the
  application chooses (`invoke.result` by convention) and claims a reply on its nonce alone — no sender check. A
  holder of `mesh:read` and `mesh:write` taps the request kind, reads the nonce and emits the result kind, from
  any gateway in scope. No library code calls `request`; an application that does, and acts on the reply, should
  use `rpc_call`, or list both kinds in `protected_rpc_kinds` (critique plan row CR27).
- **A hosted capability outside the `tool` namespace has no gateway route** (*not built*, critique plan row
  CR29): only `cap.invoke/tool/{name}` is bridged to `/mcp`.
- **A signed consensus frame is not bound to its sender or a time.** No gateway route replays one now; a member
  can still re-send another member's.

**What a `mesh:serve` stream sees** (by design): `GET /gateway/rpc/serve/{kind}` streams every request of that kind
this node receives — for an operator-listed protected kind the whole frame, caller envelope and carried mandate
included, after the provider check (C3) has admitted it. That is the serving agent's job: it is the provider, and the
provider is where the mandate is verified. Grant `mesh:serve` only to the agents that serve those kinds.

**Which kinds a stream may hold** (post-360 row R, #643): a signal fans out to every receiver of its kind, so a client
stream beside one of the node's own receivers would see every request and could answer it first. Therefore:
- `mcp.invoke`, `skill.invoke`, `llm.invoke`, `rpc.result` and `bulk.result` are never streamed — `403 protected_kind`;
  the node serves the first three itself (MCP tools, skills, prompt skills).
- The substrate's own kinds (`consensus.*`, `sys.*`) are never streamed either — `403 protected_kind`, whether or
  not this node has a receiver for them (§103): before, `consensus.vote` was served between two proposals, and
  every consensus kind on a node that had not started its listener.
- Any kind the node already serves **in process** — a hosted component's `cap.invoke` kind, an embedder's `rpc_rx` — is
  refused `403 served_in_process`, naming the kind.
- The reverse order: when an in-process receiver registers for a kind client streams hold, those streams are **closed**
  with a terminal `evicted` event naming the kind, so the kind is never shared. Counted: `signal_client_evictions` on
  `GET /stats` and `SystemStats`, and `gossip_signal_client_evictions_total` on `/metrics`.
- A **transient** listener — the node waiting for a signal (`signal_once`) or for a request's reply (`request`)
  — neither closes a client stream nor is a reason to refuse one: it waits, it does not serve, and the
  client already receives that kind's traffic. A node that answers what it receives serves the kind, with a
  long-lived receiver (`rpc_rx`), which is in-process.
- Several client streams may hold one kind together (scaled-out SDK workers); each gets every request. SSE observers
  (`/signals/{kind}`) neither block a stream nor are closed by one.
- The SDKs raise `ProtectedKindError` for both refusals, and `ServeEvictedError` (a `ProtectedKindError`) when a stream
  is closed by eviction — never a quiet end of the loop (`mycelium-py` 0.2.12, `mycelium-ts` 0.2.6).

**Public, never scope-gated** (M16 edge criterion): `/health`, `/ready`, `/stats`, `/metrics`,
the A2A descriptor (`/.well-known/agent-card.json`, and `/.well-known/agent.json` for one release), `POST /a2a` (an A2A peer needs no Mycelium
credential — but a bearer *presented* on it is resolved, and an unrecognised one is 401; §7), and
`GET /bulk/{id}` — a **capability URL**: the 64-bit random per-call nonce is the credential, and
the serving peer fetches it node-to-node with no shared bearer. **That is the whole public
surface the library mounts, and it is a table, not a list kept beside the router** (SR1): each route is
registered with its policy — public with its reason, gated with its scope, or admitted by an evaluator (`/a2a`,
`/federation/catalog`) — and the gate decides on that table. The A2A card paths are declared one by one;
`/.well-known` is never a public prefix, because a public wildcard, a parameter under `/.well-known/` and a parameter
in a public path's first segment are refused at registration. The public set is
logged at start from the same table. The test `every_registered_route_is_in_the_public_set_or_closed`
enumerates the tables against a running gateway with a bearer set: each public route answers without one, and
every other registered route answers 401. A router merged with `with_http_routes` has no table and cannot be
enumerated, but it is closed by construction: an undeclared route is never in the public set
(`an_undeclared_merged_route_outside_the_gated_prefixes_answers_401`). skillrunner's `/mgmt` dashboard is such a
route, so it needs a bearer. A companion that publishes a route to callers with no Mycelium credential declares it
public: `mycelium-agentfacts`' `GET /.well-known/agent-facts.json` and `GET /.well-known/agent-facts/domain.json`
are declared public, each with its reason (`agent_facts_routes`, mounted by `mount_agent_facts`), and answer without a
bearer on a credentialed gateway.

### Cross-origin reads: what a listed page can see

`gateway_cors_origins` (adopter-surface Y3), off by default, lets a browser page on a listed origin *read* the
answers of the read-only routes (`GET`/`HEAD` only; `CORS_READ_PATHS` and `admits_path` in
`src/agent/http/cors.rs`). Only its preflight is answered before `gateway_auth`; the read itself passes the bearer
and its scopes like any other request, so on a gateway with a credential model a listed origin with no bearer
reads a 401, and the setting decides which pages a browser lets read an answer, not who may obtain one. **On a
gateway with no credential model it is wider**: that gateway answers anyone who reaches it, the operator's browser
does, so a listed page's script reads every listed route — which is why `start()` refuses a non-loopback origin
there ([observability § Cross-origin reads](observability.md#cross-origin-reads-gateway_cors_origins)). What a page
holding a bearer with each route's scope can read:

| Route | Scope | What it discloses |
|---|---|---|
| `/health`, `/ready` | public | liveness and readiness |
| `/stats`, `/metrics` | public | runtime and tripwire counters, Prometheus series (public already, to any client) |
| `/gateway/fleet`, `/gateway/diagnose` | `fleet:read` | the members this node sees, their load, opacity and convergence; the narrative over them |
| `/gateway/guarantees` | `fleet:read` | the node's build features, its profile, each guarantee's resolution and the setting each names |
| `/gateway/govern` | `govern:read` | the governors' state, each declared electorate's members by node id, and the groups whose topology override is engaged (an unsigned record any admitted member can write or tombstone, reported as the consensus gate reads it) |
| `/gateway/kv/keys` | `kv:read` | the key **names** under the prefix asked (names, not values) — application keys and the owned namespaces whose names are listed (`grp/`, `sys/identity`, `cap/`, `consensus/` …); never a name under `grant/`, `mailbox/`, `audit/`, `sys/audit/`, `sys/audit-checkpoint/`, `sys/client-cert/`, `mandate/`, `rights/`, `sched/` or `call/`, nor one of a component's log streams (`log/cn/`, `log/wiki/`, `log/reason/` and the same three under `clog/`), which the route leaves out for every caller |
| `/gateway/kv` | `kv:read` | the **value** of one key under `ui/` only — the `ui/viz` link — and of no other key (the layer's rule; the route itself reads application keys only) |
| `/gateway/audit` | `audit:read` | the signed audit trail: each record's principal, action, target, outcome and detail |
| `/gateway/audit/evidence` | `audit:read` | a node's audit stream as an evidence file, with the certificates and notes that check it |
| `/gateway/audit/note` | `audit:write` | asks three other nodes to note this node's audit stream now; it changes nothing else |
| `/gateway/audit/branch` | `identity:write` | says in this node's log that a second history of it was its own too, and why ([when](audit.md#two-branches)) |
| `/gateway/tuple/overview` | `tuple:read` | the tuple space's stages, depths and roles per node |

Grant a token for a page with only the scopes its panels need; a token without `audit:read` reads the Audit tab
`unauthorized`.

---

**Scopes match exactly, or `*`.** `scope_admits` accepts the literal scope or the single wildcard
`"*"`; a token scoped `llm:*` admits **nothing** — the runbooks' phrase *"the `llm:*` family"* is
prose for `llm:read` · `llm:write` · `llm:invoke`, each listed by name.

## 2a. Answering grants — the supervisor's runbook

A [grant](../features/grants.md) is approval that is default-deny: for a tool in an agent's `require_grant_for`, the
call waits for a supervisor's grant and is refused on silence. Running it needs:

- **The build and the node.** A `compliance` build (the member keys a grant's checkpoint is verified against), `[tls]`
  on the agent's node (it signs the grant and proves possession), and `[persistence]` if a pending request and its
  grant must survive a restart.
- **Who may answer.** `grant:issue` lets a token reach the route; it does not make the caller an approver. Issuing,
  refusing and revoking are actions the node's evaluator decides with the caller as the actor — write rules admitting
  the supervisor's principal to `grant.issue`, `grant.refuse` and `grant.revoke` on `tool:<name>@<agent node>`. With
  no evaluator attached nothing can be answered (`403 no_evaluator`). In a declaration, `mycelium wire-check` warns
  `unissuable grant` for a grant-required rule nobody may issue.
- **Reading the requests.** `GET /gateway/grants/pending` (`grant:read`) lists every unanswered, unexpired request the
  node holds — the `grant/` records gossip, so that is the fleet's, not only this node's. `GET /gateway/grants/stream`
  pushes them as server-sent events: `grant_request` once each, `grant_answered` for each issue, refusal or
  revocation, `grant_expired` for one that lapses unanswered.
- **Answering.** `POST /gateway/grants/{agent}/{request}` with `{"decision": "issue" | "refuse", "ttl_secs": …,
  "reason": …, "signed": {…}}` — the decider's signature, over the terms and over what it read from the pending row
  (`signed.shown`: the tool, resource, arguments digest and expiry). The SDKs build it from the row, given a signer.
  Without `signed` the answer is `403 decision_unsigned`; signed naming nothing, `403 decision_names_nothing`.
  `ttl_secs` defaults to 300 and is capped at 3 600. The door's own refusals: `404 unknown_request`,
  `409 already_answered`, `409 not_a_member` (an agent on no member node this gateway knows), `410 expired`.
- **Signed decisions.** A supervisor with a client certificate signs its answer (`"signed": {...}`, the SDKs'
  `signer=`), and the node records the signer as the actor; a client carrying it needs only `grant:relay`. The
  refusals, in the order checked: `403 decision_wrong_fleet`, `403 not_the_decider`, `403 decision_retargeted`, `409 not_addressed_here`,
  `403 stale`, `403 decider_lacks_scope`. **An unsigned decision is refused `403 decision_unsigned`, whichever scope
  the bearer holds** ([upgrade note](../guide/deprecations.md#259-a-grant-decision-without-its-deciders-signature-is-refused-whichever-scope-the-bearer-holds-2460-1068)): issue every
  supervisor a certificate (`mycelium tls issue --client`), and publish it, before the upgrade.
- **A decision names what it was made on** (identity-and-lifecycle I7-S, 2.41.0). An issue or refusal names the
  request record's tool, resource, digest and expiry — inside `signed` (the
  SDKs' `grant_decide(record, …)` with a `signer`) — and the node refuses one its own record contradicts (`409
  decision_names_another_request`) or one naming nothing (`403 decision_names_nothing`; [grants](../features/grants.md)).
- **A person's consent** (identity-and-lifecycle I7; in every build since the registered IANA PEN 67762, `deprecations.md` §196). A developer's
  [consent principal](../features/consent-certificates.md), `consent:{issuer}/{name}`, signs decisions with a P-256
  key and holds `grant:issue` only through
  [`gateway_consent_principals`](../reference/configuration.md#gateway_consent_principals) — its own table, so the
  person's `token:` principal and their consent are granted and revoked apart. The deciding node's evidence journal
  carries `signed_with`: the key's kind, the grade, `grade_source` and the certificate the grade was read from (the
  copy on a refusal's or revocation's KV record is unsigned: do not audit from it). A consent grade is what the operator who issued the
  certificate was told about the key, not something a node observed; a rule may accept a set of grades
  (`signed_with` in a `[[rule]]`). Each table entry also names the one grade the gateway accepts for the principal
  (`signed_with = "tty"`, required): the door admits a decision only when the signed body, the certificate and the
  entry agree, so re-certifying a key at another grade means updating the entry. The door's refusals for the grade:
  `403 decision_grade_not_accepted` (the entry names another grade), `403 decision_grade_missing`,
  `403 decision_grade_mismatch`, `400 decision_grade_empty`, `403 recording_grade_outside_sim`, and for a certificate whose
  grade sits under the retired documentation-PEN arc (or with a test's gate closed) `422 consent_grade_oid_provisional`. `GET /stats` counts `consent_grades_not_accepted`, `consent_grades_unread`
  (decisions refused because a current consent key's newest certificate was not at its path — an older one was
  written back, or the newest never arrived) and `consent_certificates_provisional`.
- **Revoking.** `POST /gateway/grants/{agent}/{request}/revoke` (`grant:issue`), **at the node that issued it** —
  elsewhere `409 not_the_issuer`. A person with a consent key does it with
  [`mycelium dev consent revoke`](../features/consent-certificates.md). Work already admitted under the grant is stopped within the execution authority's
  drain bound. Which nodes' grants an agent's node accepts is its entitlement table: its own (`entitle_grants`) or
  every fleet member's (`entitle_grants_from_fleet`).
- **Limits to plan for.** A streamed A2A task waits for a grant at most 120 s, whatever `grant_window` says. Records
  under `grant/` are never reclaimed — watch KV growth. The counters and the pending gauge, with alert readings, are in
  [metrics.md](metrics.md) (`mycelium_grants_*`). `mycelium test --faults grant` drives the declaration's own grant on
  an in-process fleet before it carries work ([diagnostics](diagnostics.md#before-the-fleet-carries-anything-mycelium-test---faults)).

## 3. Advertise & verify roles

```rust
agent.advertise_roles(["admin".into(), "orchestrator".into()], /* clearance L3 */ 3)?;
```

- `clearance` is the L1/L2/L3 data-classification level (0–255; 1/2/3 by convention).
- The claim persists at `sys/role/{node}` and anti-entropy-syncs like any KV entry;
  re-call to update.
- Other nodes read it **verified**: `agent.roles_of(&node)` returns `Some` only if
  a key that the node's certificate names has signed it. What another node writes there
  reads back as `None`.
- **A node gives itself its roles.** What that leaves open, and what to use instead, is in
  [the security guide](../guide/09-security.md#a-role-is-self-declared).

Capability providers gate invocations with `authorized_callers` (empty = open):

```toml
# in a .skill.toml — SkillRunner enforces this automatically under compliance
[policy]
authorized_callers = ["orchestrator", "127.0.0.1:8080"]   # role names or NodeIds
```

---

## 4. Verification checklist

```bash
# Gateway ACL — expect 200 / 403 / 401
curl -s -o /dev/null -w '%{http_code}\n' -H 'Authorization: Bearer readonly' \
     http://NODE:PORT/gateway/kv/keys            # 200 (kv:read)
curl -s -w '%{http_code}\n' -H 'Authorization: Bearer readonly' \
     -H 'Content-Type: application/json' -X POST http://NODE:PORT/gateway/kv -d '{"key":"k","value_b64":"dg=="}'   # 403 + {"required_scope":"kv:write"}
curl -s -o /dev/null -w '%{http_code}\n' http://NODE:PORT/gateway/kv/keys   # 401 (no token)
curl -s -o /dev/null -w '%{http_code}\n' -H 'Authorization: Bearer readonly' \
     'http://NODE:PORT/gateway/kv?key=sys/audit/x' # 403 protected_key (kv:read reads application keys only)
curl -s -o /dev/null -w '%{http_code}\n' -H 'Authorization: Bearer CONSENSUS_READ_TOKEN' \
     'http://NODE:PORT/gateway/overlay/log/scan?stream=cn/x/offers' # 403 protected_stream (consensus:read reads application streams only)
curl -s -o /dev/null -w '%{http_code}\n' http://NODE:PORT/health             # 200 (public)
```

---

## 5. The `sys/` namespace tripwire

Core diagnostic (present even without `compliance`). A **remote** write naming
this node in a self-owned `sys/` prefix (`identity`, `load`, `role`, `tuple`)
is flagged — detection, not prevention (the write still applies per LWW).

```bash
curl -s http://NODE:PORT/stats | jq '.sys_namespace_violations'
```

- **Steady-state value: `0`.** Any non-zero value warrants investigation: a peer
  is writing keys only this node should own (misconfiguration, a buggy client,
  or a hostile node in the mesh).
- Each detection also emits a `warn!` naming the offending key.
- `sys/quorum/` is intentionally **not** flagged — peers legitimately write
  quorum evidence naming the node they observed.

Pair with `commit_conflicts` (the consensus tripwire) on the same `/stats`
endpoint as the two "promise-strength namespace violated" signals.

---

## 6. Failure modes

| Symptom | Cause | Fix |
|---|---|---|
| `advertise_roles` → `InvalidField { field: "tls" }` | no `GossipConfig::tls` | enable TLS; roles require the identity key |
| `roles_of(peer)` always `None` | the peer's certificate has not arrived here, or is from another CA | confirm peering + that the CA cert is distributed |
| every gateway request → 401 | token not in `gateway_scoped_tokens` / no `Bearer` header | check the token list and header |
| legitimate route → 403 | scope not granted; or route is unmapped (needs `admin`) | grant the scope shown in `required_scope`, or `"*"` |
| KV write → 403 `protected_key` / log append or compact → 403 `protected_stream` (after upgrading to 2.26.0 / 2.27.0) | the key's namespace (or the stream) is owned by the substrate or a companion; no scope, not even `"*"`, admits it | send the write through the route the response's `message` names ([deprecations.md §18–§19](../guide/deprecations.md)) |
| Log read → 403 `protected_stream` (`GET /gateway/overlay/log/scan`, `/log/subscribe`, `/log/group/subscribe`) | the stream is under `cn/`, `wiki/` or `reason/`: a component's. No scope, not even `"*"`, admits it, and the answer is the same whether or not the stream exists. A subscribe answers it as JSON, not as an event stream | a trace: `GET /gateway/reason/trace/{run_id}` (`llm:read`); a commitment's records and a wiki's proposals are read in process ([deprecations.md §101](../guide/deprecations.md)) |
| KV read → 403 `protected_key` (`GET /gateway/kv`, `/gateway/kv/keys?prefix=`, `/gateway/overlay/consistent/get`) | the key (or the prefix) is in a namespace the substrate or a companion owns; a prefix is refused only inside a namespace whose names are hidden, or inside a component's log stream (`log/cn/…`, `clog/reason/…`). No scope, not even `"*"`, admits it | read through the route the response's `message` names ([deprecations.md §99](../guide/deprecations.md)) |
| The `skillrunner` binary, built without `compliance`, serves its own invocation records | `GET /gateway/skillrunner/invocations` returns the count and the ten newest unsigned `audit/` records (caller, skill, tools, duration), read in process. It is guarded by the gateway's bearer and nothing finer: that build has no scope table, so no scope separates this read from any other power | build `skillrunner` with `compliance` — the route is then not mounted, and `GET /gateway/audit` needs `audit:read` |
| A hidden namespace's activity is still visible as a count | `/stats` is public and `store_entries` counts every live key, the hidden namespaces' included, and `store_tombstones` every deleted key not yet collected (so deletes show too, [deprecations §188](../guide/deprecations.md#188-the-entry-figure-counts-live-entries-and-tombstones-are-counted-beside-it-2420-engineering-review-2026-11-26-9-r27)); the listing hides names, not the fact that the store grew or shrank | nothing to configure: a limit of the names-hidden rule. Put `/stats` behind a network boundary if a key count is sensitive in your deployment |
| `sys_namespace_violations` climbing | a peer clobbering this node's owned keys | identify the source from the `warn!` log; treat as a trust-boundary incident |

---

## 7. Gateway caller identity — who a provider sees behind a gateway call

*v3 contracts axis item 7 (`docs/plans/v3-contracts-axis.md` §6.4, D27); shipped on the 2.x line, wire
v12 unchanged.*

**The gap it closes.** Every gateway-originated dispatch — `POST /mcp` `tools/call`, `POST /a2a`,
`/gateway/rpc/call`, `/gateway/scatter`, `/gateway/overlay/emit_reliable`, `/gateway/llm/*` — used to run
under the **node's** identity: the provider's `authorized_callers` saw the gateway node, never the
Python/TypeScript client. Listing the gateway node in an allowlist therefore admitted *every* client behind
it. That is the confused deputy §2's 2026-09-05 note describes; putting `/mcp` behind auth did not tell the
provider who called.

**What a provider now sees.** On every gateway dispatch the auth layer constructs a `GatewayCaller` and
the node attests it:

| Field | Meaning | Source |
|---|---|---|
| `principal` | the originating client, **qualified by its issuing authority** | `oidc:{idp issuer}/{subject}` (OIDC bearer) · `token:{issuer}/{name}` (a `gateway_named_tokens` entry — prefer these) · `token:{issuer}/#{i}` (the i-th `gateway_scoped_tokens` entry — by position, so reordering moves the identity) · `token:{issuer}/legacy` (`gateway_auth_token`) · `anonymous` (open gateway, or `/a2a` without a bearer — carries no issuer). `{issuer}` is `gateway_identity_issuer`, or this gateway's node id: two gateways never mint the same identity unless the operator gives them the same issuer on purpose |
| `via` | the gateway node acting for it | this node; the provider checks it equals the frame's signature-verified sender |
| `scopes` | the authority granted for *this* request | the credential's scopes ∩ the route's required scope — a `*` token yields exactly the route's scope, never `*`; empty on `/a2a` (no scope required) |
| `attestation` | how it was verified | `Signed { signer }` — Ed25519 by the gateway's identity key over `principal ‖ via ‖ scopes ‖ issued_at ‖ sha256(payload)`, verified against the keys the provider knows for `via` (`sys/identity`, anchors, minus revocations) — under `tls`; `UnauthenticatedMesh` on a mesh without a `tls` identity (then the context is exactly as strong as the frame's sender: honoured, promise-strength) |
| `mandate` | the mandate the caller presented, **carried, not verified** (Boundary H closure plan C2) | a gateway client's `params._meta.mandate` on `/mcp` `tools/call` and `/a2a` (send and stream), or a member's own grant sent with `rpc_call_with_mandate`. Not covered by the gateway's signature, and needs not be: the grant is authority-signed and the possession proof holder-signed over this call, so stripping it only causes a refusal and swapping it fails verification. Read it with `agent.presented_mandate(&req)` and **verify it before relying on it** (closure plan C3 does this for you). Absent from the envelope when none was presented |
| `resource` | the resource the call claims to act on (closure plan C3), e.g. `skill:depot/dispatch@{provider}` | set by the gateway from what it resolved, or named by a member in `rpc_call_with_mandate`. A **claim**: a provider with enforcement on uses it only where the payload cannot name the resource (skills, operator kinds), and only after confirming it names this node and something this node serves |

The context rides inside the RPC payload after the nonce. `RpcRequest::payload()` strips it, so an
existing provider loop sees exactly the application bytes. Read it with
`agent.request_principal(&req)` (→ `RequestPrincipal::Client(GatewayCaller)` or `::Node(NodeId)` for a
direct in-mesh call) and authorise with **`agent.request_authorized(&req, &allow)`** (`compliance`):

```rust
// inside a provider's rpc_rx serve loop — replaces caller_authorized(req.sender(), …)
match agent.request_authorized(&req, &authorized_callers) {
    Ok(true)  => { /* serve */ }
    Ok(false) => { /* deny: principal not listed */ }
    Err(e)    => { /* deny: forged / unsigned / mis-attributed context — never fall back to the node */ }
}
```

`mycelium-guardrails` (`check_caller`, `guarded_rpc_serve`) and SkillRunner already do this; their
`Denied` seals name the client principal and carry `via`. MCP tools that need the caller register with
`McpHandle::register_mcp_tool_with_principal`; a Python/TypeScript handler served through
`/gateway/rpc/serve/{kind}` receives it as the event's optional `caller` object
(`{principal, via, scopes, attested}`).

**Allowlists.** `authorized_callers` entries name node ids or roles (direct calls) **and principals**
(gateway clients): `["oidc:https://idp.example/alice", "token:gw-a/ci-bot", "orchestrator"]`. To admit
unauthenticated gateway clients on an open gateway, list `anonymous` explicitly (it admits every
gateway's anonymous clients). An empty list stays open.

**The receive boundary verifies for you.** `ServiceHandle::rpc_rx` verifies every request's caller
context before yielding it: a forged, unsigned-on-a-`tls`-mesh, malformed, mis-attributed or *missing*
context is refused by name (`RpcError::Refused`; a `403` at a gateway) and never reaches the loop — in this
crate and in every companion. The built-in MCP tool task, the LLM prompt skills and the explain
responder verify the same way. What stays the loop's job is authorising the **verified** principal
(`request_authorized`).

**A node's own calls say that they are its own.** Under `[tls]` a provider takes a call for its sender's act only where the sender is
[shown](../guide/09-security.md#whose-call-it-is): by the connection it came on, or by a signature. A node that runs a gateway signs each of its own
`rpc_call`s. So a **raw emission** through `/gateway/signal/emit` or `/gateway/shard/emit` that happens to look like a call says
nothing of the kind and is refused as `CallerError::Missing`, whatever the provider has heard of the gateway; those routes take no payload that says
so. Plain signal consumers are unaffected: the routes emit exactly the bytes given. Without `[tls]` a provider knows a gateway by its entry
`sys/caller-context/{node}` alone, which any member can write over: while that is missing, such bytes are read as the node's own call, so grant `mesh:write`
accordingly.

<a id="a-caller-without-a-key"></a>**A client without a key of its own is only as certain as the node that names it:** the provider does not check that this
node is a gateway, so a member in the wrong hands can speak for a client that has shown only a token. For tool and skill calls, a client that
signs them with [its own certificate](../features/client-certificates.md) is safe from this
([what is proven](what-is-proven.md#key-less-principal-is-bound-to-its-gateway)).

**The gateway refuses rather than impersonates.** No setting makes a door in the list above dispatch a client's call as the node.
The cases are CI-gated (`gateway_caller_tests`, `src/agent/http/gateway_caller_tests.rs`):

| Case | Where | Answer |
|---|---|---|
| a client-supplied (forged) context — anything in `params`, `_meta`, a `caller` block | ignored at the gateway; an envelope that a node makes in another node's name fails verification at the provider | provider sees the auth layer's principal; a mesh forgery is a `CallerError` denial (MCP `-32022`) |
| a token of one gateway, `token:{node}/…`, named by another node | the provider's receive boundary | `CallerError::TokenOfAnotherGateway` (code `token_of_another_gateway`) — refused and answered, before anything runs. If the sender is a gateway of yours, its `gateway_identity_issuer` is another node's id: give it a name |
| a client named by a node that is not in the provider's [`gateways`](../reference/configuration.md#gateways) | the provider's receive boundary | `CallerError::NotANamedGateway` (code `not_a_named_gateway`) — refused and answered, before anything runs, and counted by node (`calls_from_unnamed_gateways` on `/stats`). Without the list, a provider with provider enforcement on refuses them all; any other takes the call, counts it and warns. If the sender is a gateway of yours, add its id |
| a missing context falling back to the node | the dispatch site | `-32020` / HTTP `412` `caller_context_missing` — never dispatched as the node |
| a gateway asserting more scope than the credential holds | the auth layer | `scopes` is the intersection; `*` is never carried |
| a provider whose promise to enforce the context the gateway does not hold — no `sys/caller-context/{provider}` marker here: not yet arrived (gossip may deliver a tool or capability first), or never (an older provider) | the gateway, before dispatch | a door that **chooses** its provider (`/mcp`, the grant door, `/a2a`, the LLM doors, the reason router's client routes) passes it over and, with none left, answers its own "no provider" (`-32601 tool not found`, `skill not found`, `404 no_provider`, with `data.reason` `provider_not_promised`), counted on `/stats` as `providers_passed_over_unpromised` by door — #802, `deprecations.md` §115; a **named** target (`/gateway/rpc/call`, `/gateway/overlay/emit_reliable`, `rpc_call_as`) is `-32021` / HTTP `412` `provider_without_caller_context`, naming the provider; `/gateway/scatter` lists such targets under `refused` |
| a malformed or oversized frame (truncated header, length over 8 KiB, unsupported version, bad envelope) | the provider's receive boundary | `CallerError::Malformed` — refused, never read as an unframed node call; the producer refuses a principal or scope set that would not fit (`-32023` / HTTP `413` `caller_context_too_large`) rather than truncating |
| RPC-shaped bytes through a raw emission route | the provider's receive boundary | under `[tls]` always `CallerError::Missing`. Without, only while the provider holds the gateway's marker; otherwise they are read as the node's own call |
| a call that is not signed and came on a connection other than its sender's, or on one whose key has ended | the provider's receive boundary | `CallerError::NotShown` (code `sender_not_shown`); an honest caller sends it again, signed |
| a replayed or re-dated envelope — issued more than 300 s (`CALLER_CONTEXT_MAX_AGE_MS`) plus `max_clock_drift_ms` before the provider reads it, or more than `max_clock_drift_ms` ahead (`max_clock_drift_ms = 0`, no drift bound: the 300 s alone, and at most 300 s ahead) | the provider's receive boundary | `CallerError::Stale` (code `stale`) — the issue time is inside the signature under `tls`, so it cannot be moved (post-360 row E, `a_stale_or_future_envelope_is_refused`) |
| a replay — the same signed envelope received again inside the freshness window, or one signed for another provider | the provider's receive boundary (`gateway_caller::verify_received`: `rpc_rx`, the MCP tool loop and bridge, the SDK serve stream, `llm.invoke`, the explain responder; `GossipAgent::receive_gateway_caller` for an embedder's own loop) | `CallerError::Replayed` / `Misaddressed` — dropped **unanswered** and counted (`caller_envelopes_replayed`) (`a_caller_envelope_is_for_one_provider_and_one_fleet`); an unsigned mesh keeps no window |
| an envelope that names no provider or has no id | the provider's receive boundary | `CallerError::Malformed`, on a mesh with or without `[tls]` |
| an envelope signed in another fleet, also by the same key under the same node name | the provider's receive boundary | `CallerError::BadSignature` (code `bad_signature`) |

Every node running this release writes `sys/caller-context/{self} = b"1"` at start (self-owned under the
`sys/` tripwire, §5). The marker is what a gateway checks: it sends a client's call only to a provider whose marker it holds
(#802). A node without it is a pre-item-7 provider that would hand the framed bytes to its handler as if they were
the payload — or a current one whose marker has not reached this gateway yet.

**`gateway_caller_profile` is not a setting.** A node whose file or environment (`GOSSIP_GATEWAY_CALLER_PROFILE`)
names `legacy`, or any value but `secure`, does not start, and says why; `secure` is what every gateway does, so it is
accepted and logged as having no effect. Metric:
`mycelium_gateway_caller_refusals_total{reason}` for what a gateway did not send, and
`mycelium_provider_caller_refusals_total{reason}` for what a provider refused, by the codes above (`calls_refused_by_caller` on `GET /stats`).

**Deployments to re-check:** any provider allowlist that named the *gateway node* to admit HTTP clients of the
doors in the list above. Replace it with the clients' principals. **Keep the gateway node in a wiki
`Membership::Allowlist`:** it holds node ids only, and the curator sees the gateway node behind `/gateway/wiki/ingest`.

## 8. The action evaluator — authorising *what* a verified caller may do

Section 7 establishes **who** is asking. This is the separate question of whether *this* operation on
*this* resource is allowed, checked as a preflight before dispatch. Developer view:
[guide 20](../guide/20-authorising-actions.md); decision record
[`design/action-envelope-ae0.md`](../design/action-envelope-ae0.md).

**Three attachments, and a node is misconfigured without all three.**

| Attach | If you don't |
|---|---|
| an `ActionEvaluator` | nothing is evaluated; the gateway is inert, exactly as before |
| an `EvidenceJournal` | **the node enforces and records nothing**, and warns at attach time. Treat that warning as a failed deployment |
| the deployed `policy.revision` | the stale-policy check **has nothing to compare against and never fires** — so a gateway running a superseded policy is undetectable, which is the condition the check exists for |

Set the revision to the same string your **deployment report** carries. The report is attributable
testimony about activation — policy digest, enforcement points, activation and effective times,
issuer, route coverage — and it is **never proof of coverage**. Missing, conflicting or stale reports
are explicit rather than assumed away.

### What the three verdicts do at the gateway

- **`Permit`** — dispatch proceeds, and the permit is recorded. Recording only refusals would leave
  the interesting half invisible: an evidence stream that omits its permits cannot support any
  statement about what an agent was *allowed* to do.
- **`Deny`** — refused as `-32030` `action_denied`. The policy establishes the refusal, or the mandate presented does not admit the
  call: it is revoked (`data.detail` `mandate_revoked`), used, superseded, out of its window or for other arguments.
- **`Indeterminate`** — refused as `-32031` `authority_not_established`. **Never treated as permit.**
  Nothing says the action is forbidden; only that nothing says it is allowed.

**`Indeterminate` is also what an evaluator *error* produces**, along with an unsupported policy
clause, an unmapped operation, a stale revision and an expired envelope. A `Decision` carrying
evaluation errors alongside a `Permit` verdict is a contradiction, and the seam resolves it to
`Indeterminate` rather than letting it through. Operationally: **a rising
`authority_not_established` is a policy or deployment problem**, not an attack — a stale revision, an
operation outside your reviewed catalogue, or a declared argument callers are not sending.

### The refusal that surprises people

`-32032` `evidence_not_recorded` refuses the action **even when the policy permitted it**, because
the decision could not be written down. Enforcement without attribution is an unlogged gate, so
refusing is the honest failure mode — and it is visible rather than silent.

Which failure you get is the **evidence profile**:

| Profile | When evidence cannot be recorded |
|---|---|
| `Strict` | the dispatch is refused. Enforcement and attribution stand or fall together |
| `Lenient` | the dispatch proceeds, and the evidence records that it was produced under a profile that does not gate — weaker, and **legible as weaker** |

Alert on `mycelium_ae_preflight_refusals_total{reason="evidence_not_recorded"}`. It is a storage or
journal fault presenting as an authorisation outage, and it will not look like one in a dashboard of
denials.

### What a gateway check does and does not promise

It is **self-imposed prevention for the routes this gateway fronts, and nothing for routes it does
not**. Only a check inside the resource's own effect boundary earns hard prevention. The evidence
says so itself: `coverage.complete: false` names the routes the enforcement point cannot see. **Never
read silence as an all-clear.**

## Who may provide a capability

Any member can advertise any capability. A **policy** says which roles a node needs to provide one, and every resolver passes over an
advertiser without them. It counts because an *authority* signed it, a key pair that the node's configuration lists; the same kind of
key as [for removals](cert-rotation.md#removing-a-member), and it may be the same one.

```toml
capability_authorities = ["pair:…"]     # every node; read at the start
```

```bash
mycelium authority capability-policy --authority authority/ --capability grid/forecast --role forecaster \
  --reason "agreed on 3 May" --out forecast.txt
mycelium authority carry forecast.txt --gateway <url>
mycelium authority capability-policy --authority authority/ --capability grid/forecast --open --reason "no longer needed" --out open.txt
```

| At a node | What it does |
|---|---|
| a listed authority's policy is known | applies the latest one, whatever is written over it in the shared store, and keeps it over a restart (`[persistence]`) |
| the store holds something there that no listed authority signed | reads it **as absent**, and counts it (`cap_authz_unsigned_policies`) and logs it: no member can close a capability |
| it once counted a policy by a key that is no longer on its list, and no key on its list has spoken of the capability | **nobody qualifies**, over a restart too. It is so after [an authority's key was stolen](cert-rotation.md#the-authoritys-key-was-stolen): sign a policy with the new key, with `--open` if anybody may provide it |
| a listed authority's policy is there, dated ahead of this node's clock, and no other is in force | **nobody qualifies** until that time; the log names it. Set the clock that is wrong, here or where the authority signs |
| no record | everybody may provide it |
| the node lists no authority | **ignores every policy**, and counts those it meets. Otherwise any member could close every capability of a fleet that never used policies |

A node applies a policy once it has read it from the shared store: the **first** one for a capability leaves it open there until then, as
long as gossip takes and a few hundredths of a second more. At the node you carry it to it is in force when the command returns.

**What a member can do** is delete the policy from the shared store. Nodes that have read it keep to it. A node that joins is open until a
node that knows has written the policy back, up to a minute. **For as long as the member goes on deleting, a newcomer may stay open.** So carry
each policy to every node you add, at its own gateway (`mycelium authority carry <file> --gateway <its url>`), before anything relies on it, and
keep the files. With `[persistence]` the node then has it over its restarts as well. And [remove the member](cert-rotation.md#removing-a-member).

The guarantee `cap.provider_policy` is `enforced` at a node that lists an authority, `not_configured` at one that lists none.
