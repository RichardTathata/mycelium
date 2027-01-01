# 10 — Language Bridges: Python and TypeScript

Choose and pin the source with [installation and integration modes](installation.md).

## Concept

Mycelium is a Rust library, but most AI/ML work happens in Python, and much
of the tooling ecosystem is JavaScript/TypeScript. The language bridges solve
this with a **sidecar pattern**: a Rust `GossipAgent` runs as a thin sidecar
process alongside your Python or TypeScript code, exposing the full Mycelium
API over a local HTTP gateway. Your non-Rust code talks to the sidecar over
loopback (measure overhead with [`gateway_overhead`](../../benches/gateway_overhead.rs)) and gets access to every primitive: KV, signals,
capabilities, RPC, consensus, mailboxes.

```mermaid
graph LR
    subgraph "Your process"
        PY["Python / TypeScript<br/>MyceliumAgent('127.0.0.1', 8300)"]
    end
    subgraph "Sidecar (Rust)"
        GW["GossipAgent<br/>HTTP gateway :8300<br/>gossip TCP :57000"]
    end
    subgraph "Mesh"
        N1["Node B"]
        N2["Node C"]
    end

    PY -->|HTTP loopback| GW
    GW <-->|TCP gossip| N1
    GW <-->|TCP gossip| N2
```

No PyO3 FFI, no native extension, no version matrix. The sidecar is a
standalone binary (`three_node_demo` in the demo binary or a dedicated
`GossipAgent` in your application). The Python/TypeScript client is a thin
HTTP wrapper — under 500 lines in both cases.

This pattern is demonstrated in `examples/fluid_pipeline/`: 10 Python
workers each connect to their own Mycelium sidecar, advertise capabilities,
and serve RPC calls — all from pure Python.

---

## Python bridge (`mycelium-py`)

### Install

```bash
cd mycelium-py
pip install -e ".[dev]"
# or from PyPI once published:
pip install mycelium-py
```

### Connect

The sidecar must already be running with `MYCELIUM_HTTP_PORT` set (or
`http_port` in a skill TOML). Point the Python agent at its HTTP port:

```python
from mycelium import MyceliumAgent

agent = MyceliumAgent("127.0.0.1", 8300)
```

### Full API

```python
# ── Capabilities ──────────────────────────────────────────────────────────────
handle = agent.advertise_capability("compute", "gpu",
    interval_secs=30, attributes={"model": "A100", "vram_gb": 80})
providers = agent.resolve_capability("compute", "gpu")
# providers: list of {node_id, attributes, ...} dicts
# `handle` keeps the advertisement alive — drop()/context-manage it to retract.
# ⚠️ The refresh loop runs in the NODE, not in your process: if this process
# crashes without drop(), the advert stays live until the node restarts. Bind
# it to YOUR liveness with a lease — the node retracts it unless you heartbeat
# within every lease_secs window (beat at ~lease_secs/3):
leased = agent.advertise_capability("compute", "gpu",
    interval_secs=30, lease_secs=90)
leased.heartbeat()   # every ~30 s from your main loop (async: aheartbeat())

# ── KV store ──────────────────────────────────────────────────────────────────
# Note: no TTL parameter — the store never time-evicts live keys. Liveness
# semantics come from capability evaporation, not from KV expiry.
rcpt  = agent.set("pipeline/job/42", b'{"status": "pending"}')   # KvReceipt: rung 1 always, rung 2 as .local_durability
val   = agent.get("pipeline/job/42")        # bytes | None
items = agent.scan_prefix("pipeline/job/")  # dict[str, bytes]
agent.delete("pipeline/job/42")

# ── RPC ───────────────────────────────────────────────────────────────────────
result = agent.rpc_call(target_node_id, "process", payload_bytes, timeout_secs=30)

async for req in agent.rpc_serve("process"):
    data = json.loads(req.payload)
    response = do_work(data)
    agent.rpc_respond(req, json.dumps(response).encode())

# ── Signals ───────────────────────────────────────────────────────────────────
# Subscribe before emitting: a signal emitted before the stream opens is not delivered to it.
signals = agent.on_signal("task.ready")
first = asyncio.create_task(anext(signals))   # opens the stream
await asyncio.sleep(0.1)                      # let the node register it
agent.emit("task.ready", b"payload", scope="cluster")
agent.emit("task.ready", b"payload", scope="group:workers")   # scope is a string
agent.emit("task.ready", b"payload", scope="node:127.0.0.1:7000")
sig = await first
print(sig.sender, sig.payload)

# ── Mailbox (reliable delivery) ───────────────────────────────────────────────
agent.deliver_event(target_node_id, "task.result", b"done")
async for event in agent.mailbox("task.result"):
    print(event.payload)

# ── Consensus overlay ─────────────────────────────────────────────────────────
agent.consistent_set("config/flag", b"true")   # quorum = majority of peers
val = agent.consistent_get("config/flag")

with agent.distributed_lock("migration-lock", ttl_secs=30) as guard:
    print("fencing token:", guard.token)
    # ... critical section; released on exit (or after TTL on crash) ...

leader  = agent.elect_leader("workers")
hlc     = agent.append("events", b"entry")                  # returns HLC stamp
entries = agent.scan_log("events", from_hlc=0)              # [from_hlc, to_hlc)

# ── A2A / Prompt Skills ───────────────────────────────────────────────────────
from mycelium import A2aClient, PromptSkillClient

a2a    = A2aClient("http://localhost:9050")
card   = a2a.fetch_card()   # the AgentCard dict; card["skills"] is what /a2a can call
result = a2a.send("llm/orchestrator", "gossip protocols", timeout_secs=120)   # message is a string

ps = PromptSkillClient("127.0.0.1", 8300)                # host, then port
reply = await ps.call("demo", "summarizer", "...")      # async: (ns, name, input) → {"output", "provider"}
# A prompt skill is called here (POST /gateway/llm/call, llm:invoke) — never through a2a.send, which refuses it.
```

See [`mycelium-py/README.md`](../../mycelium-py/README.md) for the full API
reference including async variants and error handling.

---

## TypeScript bridge (`mycelium-ts`)

### Install

```bash
cd mycelium-ts
npm install && npm run build
# or from npm once published:
npm install mycelium-ts
```

### Full API

```typescript
import { MyceliumAgent } from "mycelium-ts";

const agent = new MyceliumAgent("127.0.0.1", 8300);

// ── Capabilities ──────────────────────────────────────────────────────────────
const handle = await agent.advertiseCapability("compute", "gpu", {
    intervalSecs: 30,
    attributes: { model: "A100", vram_gb: 80 },
});
const providers = await agent.resolveCapability("compute", "gpu");
// Same liveness rule as Python: without a lease the NODE keeps the advert
// alive even if this process crashes. Pass leaseSecs and heartbeat within
// every window (beat at ~leaseSecs/3) to bind it to this process instead:
const leased = await agent.advertiseCapability("compute", "gpu", {
    intervalSecs: 30, leaseSecs: 90 });
await leased.heartbeat();   // a missed window retracts the advert node-side

// ── KV store ──────────────────────────────────────────────────────────────────
// No TTL option — the store never time-evicts live keys.
const rcpt  = await agent.set("pipeline/job/42", Buffer.from('{"status":"pending"}')); // KvReceipt: rung 1, rung 2 as .localDurability
const val   = await agent.get("pipeline/job/42");      // Buffer | null
const items = await agent.scanPrefix("pipeline/job/"); // Record<string, Buffer>
await agent.delete("pipeline/job/42");

// ── RPC ───────────────────────────────────────────────────────────────────────
const reply = await agent.rpcCall(targetNodeId, "process", payload, { timeoutSecs: 30 });

for await (const req of agent.rpcServe("process")) {
    const result = doWork(req.payload);
    await agent.rpcRespond(req, Buffer.from(JSON.stringify(result)));
}

// ── Signals ───────────────────────────────────────────────────────────────────
// Subscribe before emitting: a signal emitted before the stream opens is not delivered to it.
const sub = agent.onSignal("task.ready");
const next = sub.next();                         // opens the stream
await new Promise((r) => setTimeout(r, 100));    // let the node register it
await agent.emit("task.ready", Buffer.from("payload"), { scope: "cluster" });
await agent.emit("task.ready", Buffer.from("payload"), { scope: "group:workers" });
const { value: sig } = await next;
console.log(sig!.sender, sig!.payload.toString());
await sub.return(undefined);

// ── Consensus overlay ─────────────────────────────────────────────────────────
await agent.consistentSet("config/flag", Buffer.from("true")); // quorum = peer majority
const flagVal = await agent.consistentGet("config/flag");
const guard   = await agent.distributedLock("migration-lock", { ttlSecs: 30 });
// ... critical section (guard.token is the fencing token) ...
await guard.release();
const leader  = await agent.electLeader("workers");
const hlc     = await agent.append("events", Buffer.from("entry")); // bigint HLC, exact
const entries = await agent.scanLog("events", { fromHlc: 0n });   // [fromHlc, toHlc)
// 64-bit values are exact from mycelium-ts 0.2.0: an HLC is above 2^53, and earlier versions
// rounded it (two HLCs one tick apart compared equal). Timeouts are whole seconds, rounded up.

// ── A2A / Prompt Skills ───────────────────────────────────────────────────────
import { A2aClient, PromptSkillClient } from "mycelium-ts";

const a2a    = new A2aClient("http://localhost:9050", { timeoutMs: 120_000 });
const card   = await a2a.fetchCard();                  // card.skills: what /a2a can call
const result = await a2a.send("llm/orchestrator", "gossip protocols");   // message is a string

const ps      = new PromptSkillClient("127.0.0.1", 8300);                // host, then port
const summary = await ps.call("demo", "summarizer", "...");               // (ns, name, input)

// ── Clean up ──────────────────────────────────────────────────────────────────
await handle.drop();
```

**Requires Node.js ≥ 18.** See [`mycelium-ts/README.md`](../../mycelium-ts/README.md)
for the full reference including SSE streaming and error types.

---

## Declaring a unit file from Python or TypeScript

A Rust node reads its unit file at start. An SDK agent has no such start, so it hands the file's
text to its node instead. The node parses and validates it with its own loader — the same file
`mycelium wire-check` reads — and declares the unit's `[[capability]]`, `[[requirement]]` and
`[[group]]` sections under **one handle**. The SDKs carry text; neither ships a TOML parser.

The verbs:

| SDK | Call | Returns |
|---|---|---|
| `mycelium-py` | `agent.declare_units(toml_text, *, interval_secs=30, lease_secs=None)` | `UnitHandle` with `principal`, `declared`, `not_enforced` |
| `mycelium-py` | `agent.declare_from(path, **kwargs)` — reads the file, then `declare_units` | the same |
| `mycelium-ts` | `agent.declareUnits(tomlText, { intervalSecs?, leaseSecs? })` — read the file yourself | `UnitHandle` with `principal`, `declared`, `notEnforced` |

Both call `POST /gateway/units/declare`, scope `cap:write`
([rbac.md](../operations/rbac.md)). The body is `{"toml": "…", "interval_secs": n, "lease_secs"?: n}`;
the answer is

```json
{"handle_id": "…", "principal": "coop-matcher",
 "declared": {"capabilities": 1, "requirements": 1, "groups": 0},
 "not_enforced": ["[[lane]]"]}
```

What the node refuses, and what it only records (`gw_units_declare`, `src/agent/http/caps.rs`):

- **400** — the text is not TOML, or the unit file's own `validate()` refuses it (an empty
  `principal`, a bad constraint operator, a `[[mandate]]` with no operations, …). Nothing is
  declared: the node converts every section before it declares any.
- **422** — the file has a hosting section: `[hosts]`, `[[presence]]`, `[[activation]]` or
  `[[serve]]`. Those belong to a stem (`mycelium-stem`); an SDK agent hosts nothing.
- **403 `governed_group`** — a `[[group]]` whose name is under a live membership intent (2.29.0): its
  definition decides whom the governor can elect, so this route does not redefine it. Nothing is declared.
- **The causal fields** — every SDK verb that starts governed work (`A2aClient.send`, the prompt-skill `call`, the
  federation `call`, `set`) takes `correlation` and `parent`, sent in the body's `_meta` and carried onto the
  gateway's evidence records ([causal records](../features/causal-records.md)); `mycelium-py` 0.2.13,
  `mycelium-ts` 0.2.7.
- **Accepted, not enforced** — `[[lane]]`, `[[mandate]]` and `[[rule]]` are taken as declarations
  and named in `not_enforced`. They inform `wire-check`; the node does not act on them.
- A `[[capability]]`'s `probe_url` is not run on this path: the capability is advertised as
  declared, for as long as the handle lives.

`drop()` sends `DELETE /gateway/capability/{handle_id}` and retracts the whole unit — every
capability, requirement and group it declared. Without `lease_secs` the node keeps re-asserting the
unit until that `DELETE` or a node restart, even if your process dies. With `lease_secs`, call
`heartbeat()` within every window (about a third of it is a safe beat); a missed window retracts
the unit as `DELETE` would.

A food-redistribution co-op's matcher, as a unit file (`units/matcher.toml`):

```toml
principal = "coop-matcher"

[[capability]]
ns = "food"
name = "match"
ttl_secs = 30
  [capability.attrs]
  region = "north"

[[requirement]]
ns = "food"
name = "surplus-feed"
  [requirement.attrs]
  region = "north"

[[lane]]
name = "pickups"
role = "produces"
```

From Python:

```python
from mycelium import MyceliumAgent

agent = MyceliumAgent("127.0.0.1", 8300)
with agent.declare_from("units/matcher.toml", lease_secs=30) as unit:
    print(unit.principal, unit.declared, unit.not_enforced)
    # coop-matcher {'capabilities': 1, 'requirements': 1, 'groups': 0} ['[[lane]]']
    ...  # do the work; call unit.heartbeat() about every 10 s
# leaving the block calls unit.drop(): the whole unit is retracted
```

From TypeScript:

```ts
import { readFile } from "node:fs/promises";
import { MyceliumAgent } from "mycelium-ts";

const agent = new MyceliumAgent("127.0.0.1", 8300);
const unit = await agent.declareUnits(await readFile("units/matcher.toml", "utf8"), { leaseSecs: 30 });
console.log(unit.principal, unit.declared, unit.notEnforced);
const beat = setInterval(() => void unit.heartbeat(), 10_000);
// … on shutdown:
clearInterval(beat);
await unit.drop();
```

The unit-file sections are described in [the unit-file reference](../reference/unit-file.md); how a
unit file is checked, deployed and watched is
[the capability lifecycle](../operations/capability-lifecycle.md).

## The HTTP surface behind the SDKs — and what it does not return

A raw-HTTP client (or an SDK reader checking what a verb really does) needs the routes and their
shapes; the SDK READMEs carry the receipt narrative, this table carries the wire (`src/agent/http/`, one file per route family):

| Route | Body → answer | What it proves |
|---|---|---|
| `GET /gateway/kv?key=K` | → `{"found": true, "value_b64": "…"}` or `{"found": false}`; **403** `{"ok": false, "error": "protected_key", "message"}` for a key in a namespace the substrate or a companion owns, the message naming the route that reads it ([deprecations §99](deprecations.md)) | a local read of an application key |
| `POST /gateway/kv` | `{"key", "value_b64"}` → `{"ok": true, "operation_id", "local_durability", "local_durability_error"?}` | the write's **receipt**: rung 1, and rung 2 as `local_durability` (`on_disk` · `buffered` · `not_configured` · `failed`, the SDKs' vocabulary) — added 2026-09-26; before it the route answered a bare `{"ok": true}`; a missing `value_b64` is **400 and no mutation** since 2.14.0; `""` writes an empty value. A key in a namespace the substrate or a companion owns (`src/lib.rs` § KV namespace ownership; `ckpt/`, `ckptw/`, `manifest/`, `schemas/` and `agent/{node}/provision/…` excepted) is **403** `{"error": "protected_key", "message": <the route that owns it>}` whatever the token (2.27.0; `sys/`/`consensus/` since 2.26.0) — the same for `DELETE`, `/kv/quorum` and `consistent/set` |
| `POST /gateway/kv/quorum` | `{"key", "value_b64", "min_acks", "timeout_secs"}` → `{"ok", "acks_received"}` or `{"ok": false, "error": "timeout", "acks_received", "unknown_peers", "peers_without_persistence", "detail"}`; the same with `"too_few_replicas"` once fewer than `min_acks` known peers could confirm for a second. With either the write was made, and is not to be sent again. `"superseded"` at once where a newer value stood at the key already. It answers at the `min_acks`-th peer | rung 3: `unknown_peers` is *silence*, not refusal — `DeliveryUnknown` in the receipt vocabulary |
| consensus commits (`/gateway/overlay/consistent/set`, …) | → `{"ok": true, "local_durability", "local_durability_error"?}` | rung 2 for the commit: `on_disk`, `not_configured` (nothing was promised) or `failed` (committed, not established on that node's disk; the error says why). Not committed: **409** `{"ok": false, "error": "superseded"}` (`SupersededError` in both SDKs) (the slot was decided for another value — the normal answer to a concurrent loser), 409 `topology_unsatisfied` (and `electorate_unavailable` from lock and elect), **504** on a timeout |
| `GET /gateway/signal/sse/{kind}` | SSE; event name = the kind; data `{"kind", "sender", "payload_b64", "nonce"}` (`kind` in the data since 2.24.0; `nonce` is a u64 — parse it losslessly) | delivered to **this** subscriber. The node holds at most 256 undelivered signals per subscription and drops past that, logging `Signal handler channel full; signal dropped` — signals are best-effort |
| `GET /signals/{kind}` | the same event; data `{"kind", "sender", "payload_b64", "nonce", "payload"}` — `payload` is the same base64 as `payload_b64`, kept for readers of the older shape (2.26.0) | as above |

Scopes: `kv:read` for the GET, `kv:write` for both POSTs; `mesh:read` for the two signal streams
([rbac.md §2](../operations/rbac.md)).

**What an SDK raises on a 403 refusal.** `protected_kind` raises `ProtectedKindError` in both SDKs, from every verb
that names a kind — `emit`, `rpc_call` / `rpcCall`, `deliver_event` / `deliverEvent`, `emit_reliable` /
`emitReliable`, `rpc_serve` / `rpcServe`, `on_signal` / `onSignal` and `mailbox` (the last in both, and `onSignal`
in TypeScript, since `mycelium-py` 0.2.16 and `mycelium-ts` 0.2.10). The gateway answers it for protected work
(`mcp.invoke`, `skill.invoke`, `llm.invoke`, `protected_rpc_kinds`), for **the substrate's own kinds** — the four
`consensus.*` kinds, `sys.explain`, `sys.replica-sync.v1`, `sys.call-cancel.v1`, `sys.process-ask.v1`, `sys.process-is.v1`, `invoke.bulk` and anything starting `consensus.` or
`sys.` — at every one of those doors, for the reply kinds `rpc.result` and `bulk.result` (answer a served request
with `rpc_respond` / `rpcRespond`), and for a hosted capability's `cap.invoke/…` on the signal and mailbox
streams and the send verbs (call a component as a tool through `/mcp`)
([deprecations.md §103](deprecations.md)). No scope opens them. These cases are stub-tested in both SDKs; no
live suite exercises them.
`protected_key` raises `ProtectedKeyError` (`.key`) and `protected_stream` `ProtectedStreamError` (`.stream`),
each carrying the gateway's message (`mycelium-py` 0.2.7, where each is also the `httpx.HTTPStatusError` it raised
before; `mycelium-ts` 0.2.2, where `delete()` now carries the body too). The read verbs raise the same two:
`ProtectedKeyError` from the raw KV reads and `ProtectedStreamError` from `scan_log` / `scanLog`, `subscribe_log` /
`subscribeLog` and `subscribe_log_group` / `subscribeLogGroup`, the subscriptions before any entry (`mycelium-py`
0.2.16, `mycelium-ts` 0.2.10). No scope fixes either refusal: use the route the message names
([deprecations.md §19, §99, §101](deprecations.md)). `cross_group_propose` / `crossGroupPropose` raise a third,
`ProtectedSlotError`, for a slot in a family a component or one of the substrate's own verbs proposes in — a
commitment's award, a lock, a leader, a consistent write (same SDK versions; [§102](deprecations.md)).

**A dropped stream is not resumed — not built: the gateway has no resume point.** No SSE route
(`/gateway/signal/sse/{kind}`, `/signals/{kind}`, `/gateway/rpc/serve/{kind}`, `/gateway/mailbox/{kind}`,
`/gateway/overlay/log/subscribe`, `/gateway/overlay/log/group/subscribe`) sends an event `id:` or reads
`Last-Event-ID`, so neither SDK reconnects: the stream ends, or raises the transport's error, when the
connection drops. A client re-opens it in a loop, and what it misses in the gap depends on the stream:

| Stream | On re-open |
|---|---|
| signals (`on_signal` / `onSignal`, `/signals/{kind}`) | nothing emitted in the gap is delivered later — signals are best-effort |
| `rpc_serve` / `rpcServe` | a request that arrived in the gap reached no server; its caller timed out, which is *unknown*, not *not done* |
| `mailbox` | the gateway deletes each event as its stream **hands it to the HTTP connection** (`src/agent/http/mesh.rs`, `open_mailbox_acked`; since post-360 row E — before, as it queued it, up to 256 ahead of the client), so the re-opened stream delivers everything still queued at the drop; two streams of one kind never hand out the same event (one in-flight set per kind), and what one dropped holding goes to the other. A connected but stalled stream holds the events it has claimed from its siblings until it reads them or its connection drops. What the connection had accepted — written to the socket, in the kernel's buffers, not yet read — is gone: handed to the connection is not received. An event that must not be lost needs an application-level acknowledgement, or a log or tuple space instead |
| `subscribe_log` / `subscribeLog` | resume with `since` = the highest `hlc` handled (not the most recent, which can be lower), and expect that stamp's entries again — `since` is an inclusive floor, not a resume token, and `hlc + 1` skips a sibling at that stamp that arrives later. An entry stamped below `since` that arrived in the gap, or arrives after, is not delivered: a lossless resume reads the gap with `scan_log` and drops what it has handled (engineering review ER8) |
| `subscribe_log_group` / `subscribeLogGroup` | ends without an error when the consumer's lease does, so re-open it in a loop; contends for the group's claim again and resumes from the group's recorded position — the last entry's `(hlc, key)` — which moves when the stream **hands the entry to the HTTP connection**, not when the client finishes it: entries still queued at the drop are sent again, one the connection had accepted is not |

Building reconnect means a resume point first — an event id per stream that the gateway can serve from
— which is a gateway feature with a compatibility window, not an SDK patch (post-360 hardening plan,
row G and decision D4).

**Timeouts and path segments.** The routes that read `timeout_secs`, `lease_secs`, `interval_secs` or `ttl_secs` as an integer
(`rpc/call`, `scatter`, `overlay/emit_reliable`, `wiki/ingest`, the tuple `take`s, `capability/advertise`,
`units/declare`, `overlay/lock/acquire`) get whole seconds from both SDKs, a fraction rounded up (`mycelium-py`
0.2.10, `mycelium-ts` 0.2.0/0.2.4; `interval_secs` since post-360 row E, `mycelium-py` 0.2.11 / `mycelium-ts` 0.2.5; the tuple `take` keeps `0`, its poll); a negative, non-finite or past-`u64`
value is refused by name before any request. `capability/advertise` and `units/declare` hold `interval_secs` and
`lease_secs` to `1..=3600` (both SDKs refuse `0` and a larger value locally) and answer **400 `timer_out_of_range`** naming the field otherwise — a value that is
not a whole number included, which they used to replace with 30 s ([deprecations.md §38](deprecations.md)). Both answer **400** to a
capability or requirement whose `ns` or `name` is empty or holds a `/`, or is `locality`/`self` (the node's own
locality entry); `capability/advertise` names it `invalid_capability_name`, and `units/declare` refuses the file,
which also refuses a group name holding a `/` ([deprecations.md §43](deprecations.md)). `/gateway/kv/quorum` reads `timeout_secs` as a float and is sent as
given. A caller-supplied value that becomes one path segment — a kind, a prompt's `ns`/`name`, a run or blob id,
a domain, a handle or guard id — is percent-encoded, and a value that cannot be one segment (`.`, `..`, empty, a
lone surrogate) is refused before any request. `scatter_gather` / `scatterGather` wait for **one** reply unless told otherwise
(`min_ok` / `minOk`), the gateway's own default — `mycelium-ts` before 0.2.4 waited for every target.

## Authenticating to a token-protected gateway

Any node exposed beyond loopback should carry `gateway_auth_token` (or scoped tokens / OIDC —
[operations/rbac.md](../operations/rbac.md)); it then answers every `/gateway/*` route, and the
node-level `/mcp`, `/signals/{kind}`, `/consensus/{slot}`, with `401` unless the request bears
`Authorization: Bearer <token>`. Both bridges take the token at construction and fall back to the
`MYCELIUM_GATEWAY_TOKEN` environment variable; it rides every request, SSE streams included.

```python
agent = MyceliumAgent("10.0.0.5", 8300, token="…")        # mycelium-py ≥ 0.2.4
```
```ts
const agent = new MyceliumAgent("10.0.0.5", 8300, 30_000, { token: "…" }); // mycelium-ts ≥ 0.1.1
```

Companion handles (`Wiki`, `TupleSpace`, `Blackboard`, `PromptSkillClient`, `ReasonClient`,
`A2aClient`) take the same option, and so does the LangGraph checkpointer
(`MyceliumCheckpointSaver(host, port, token="…")`, `langgraph-checkpoint-mycelium` ≥ 0.3.2 — before it
the saver could not present a bearer, so a token-protected gateway answered 401 to every checkpoint;
under scoped tokens it needs `kv:read`, `kv:write`, `llm:read` and `llm:write`). Under scoped tokens, grant the scopes the client's routes
require, **by name** — a family wildcard such as `kv:*` is refused by `validate()` at start (2.16.0;
a scope matches exactly, or is the single `*`): `kv:read` / `kv:write` for the KV verbs, `cap:read` /
`cap:write` for capabilities and `declare`, `mesh:read` / `mesh:write` for signals, mailboxes and
`rpc_call`, `mesh:serve` to serve a kind, `consensus:read` / `consensus:write` for the overlay,
`llm:read` / `llm:write` / `llm:invoke` for prompts and inference (`ReasonClient` included),
`wiki:read` / `wiki:write`, `tuple:read` / `tuple:write`, `board:read` / `board:write`,
`mcp:invoke` for `/mcp`, `federation:read` / `federation:invoke` for the `/gateway/federation/*`
verbs, and `artifact:publish` for `POST /gateway/artifacts/publish`. The route → scope table is `required_scope` in `src/agent/http/authz.rs`, read
through [rbac.md](../operations/rbac.md). Before these versions the bridges could not
present a bearer at all — a token-protected node was unreachable from Python and TypeScript.

## Reaching a gateway over TLS

A gateway serving HTTPS — the node's own `gateway_tls` ([operations/gateway-tls.md](../operations/gateway-tls.md))
or a TLS-terminating proxy — is reached by saying the scheme; the default stays `http`, so a
loopback deployment is unchanged. Verification is on in both SDKs and neither has an off switch.

```python
agent = MyceliumAgent("10.0.0.5", 9443, scheme="https", ca_file="mycelium-tls/ca-cert.pem")  # mycelium-py ≥ 0.2.9
saver = MyceliumCheckpointSaver("10.0.0.5", 9443, scheme="https", ca_file="…")           # checkpointer ≥ 0.3.2
```
```ts
const agent = new MyceliumAgent("10.0.0.5", 9443, 30_000, { scheme: "https" }); // mycelium-ts ≥ 0.2.3
// a private fleet CA: NODE_EXTRA_CA_CERTS=mycelium-tls/ca-cert.pem node app.js
```

Every handle takes the option (`A2aClient` takes a full URL, so the scheme is in it); the scheme is
case-insensitive, and an IPv6 host is bracketed for you (`"::1"` → `https://[::1]:9443`). Python
pins a private fleet CA with `ca_file=` (httpx `verify=`, chain and hostname checked); Node's
`fetch` has no per-call CA option without `undici`, so the TypeScript SDK documents
`NODE_EXTRA_CA_CERTS` rather than add the dependency. In the node-cert mode of `gateway_tls` the
certificate carries an IP SAN only — connect by the IP it names. Before these versions every
client hard-coded `http://`: a TLS gateway was unreachable from the SDKs, and a bearer sent to a
node off loopback travelled in cleartext.

## The sidecar in practice — fluid pipeline

`examples/fluid_pipeline/` is the reference implementation of language bridge
usage at scale. Each Python worker:

1. Starts with `MYCELIUM_PEERS` pointing at the coordinator's gossip port
2. Runs a Mycelium sidecar (embedded in the Docker image)
3. Connects via `MyceliumAgent("127.0.0.1", 8300)`
4. Advertises four capabilities (`advertise_capability("stage_a", "worker")`
   through `("stage_d", "worker")`, each on a 15 s interval)
5. Serves RPC calls via `async for req in agent.rpc_serve(method)`

The coordinator resolves workers via `agent.resolve_capability("stage_a",
"worker")`, dispatches via `agent.rpc_call(...)`, and writes results to the
KV ring — all from Python. The Mycelium substrate handles gossip,
anti-entropy, and capability evaporation transparently.

---

## Dev Notes

**Starting the sidecar.** In `fluid_pipeline`, the sidecar is started as part
of the Docker image entrypoint. For standalone use, run any Mycelium binary
with `MYCELIUM_HTTP_PORT` set and point the SDK at that port. The
`three_node_demo` binary's `node` role is the simplest sidecar — just a
`GossipAgent` with an HTTP gateway and no application logic.

**Port mapping.** The HTTP gateway port is what the SDK connects to. The
gossip TCP port is what mesh peers connect to. Keep them separate:
`MYCELIUM_HTTP_PORT=8300` (SDK) and `MYCELIUM_PORT=57000` (mesh).

**Async patterns.** Both SDKs are async-first. Python uses `asyncio`
(`async for req in agent.rpc_serve(...)`); TypeScript uses `for await`.
For synchronous Python scripts, use `asyncio.run()` or the sync wrappers
where provided.

**When to use the language bridge vs Rust directly.** Use the language bridge
when:
- Your team writes primarily in Python/TypeScript
- You're integrating Mycelium into an existing ML pipeline or web service
- You want to avoid a Rust compilation step in your deployment

Use Rust directly when:
- You need maximum throughput (no HTTP hop, no serialization)
- You're embedding Mycelium inside a larger Rust service
- You need the mutually-authenticated gossip transport (`[tls]` — mTLS is the Rust
  binary's; the gateway's server-side TLS is reachable from the SDKs with `scheme="https"`)

**SDK method count.** `mycelium-py` and `mycelium-ts` each mirror 28+ methods
from the Rust API. Both are maintained in sync with the Rust library and
tested in the integration scenario suite.
