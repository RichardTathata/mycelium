# mycelium-ts

TypeScript SDK for [Mycelium](https://github.com/RichardTathata/mycelium) — **A fleet that grows the capabilities it lacks, under rules it can show it kept.**

Mycelium is an embedded library for agent fleets with no coordinator. Generic nodes install signed capabilities when demand goes unmet and re-heal what they declared when a provider dies. Where you configure an enforcement point, it checks authority before work runs and records what it decided; a recorded run replays.

Connects to a running Rust Mycelium node over loopback HTTP. No native extension —
gateway overhead depends on workload and deployment; see the [gateway benchmark](../benches/gateway_overhead.rs).
Choose and pin your node and SDK together using [installation and integration modes](../docs/guide/installation.md).

## Installation

No toolchain is needed for the node: it is a [published release](../docs/guide/installation.md#the-published-node).
The scaffolds `mycelium init` writes are Rust and Python today ([the first hour](../docs/guide/tutorials/07-the-first-hour.md)
walks the Python one); a TypeScript agent starts from the Python scaffold's `node.toml` and this SDK:

```sh
mycelium init my-fleet --template governed-call-py      # node.toml with a named-token table, and a unit to declare
mycelium -c my-fleet/node.toml &                         # the published node
```

The SDK, from a checkout of the chosen release (also the fallback for developing it):

```sh
cd mycelium-ts
npm install
npm run build
```

**Requires Node.js ≥ 18** and a running Mycelium node with `http_port` set.

### Where the node runs

The SDK talks to a node over HTTP. The node talks to the other nodes by itself, and from there on it asks for certificates:

| Your node runs | What it needs to start |
|---|---|
| on your own machine, with no node elsewhere | nothing more. It listens on `127.0.0.1`, and the node above is such a one |
| on several machines | a certificate for each. `mycelium init my-fleet --template lan-fleet` makes the whole fleet, with its CA |
| in a container of our image | `GOSSIP_ADVERTISE_ADDRESS`, the address the others reach it at, which is its name in the fleet; and a certificate for that address, in `[tls]` or `GOSSIP_TLS_CA_CERT_PEM`, `GOSSIP_TLS_CERT_PEM` and `GOSSIP_TLS_KEY_PEM` |

**Without a certificate a node does not start** as soon as its address, or that of its first contact, is not on its own machine. If
the network itself keeps strangers out, `GOSSIP_ALLOW_PLAINTEXT_MESH=1` says so. Whoever reaches the gossip port is then a member of
the fleet. `mycelium doctor node.toml` tells you beforehand whether the node would start
([what it needs](../docs/features/mesh-mtls.md#turn-it-on)).

Those certificates are for the nodes among themselves. Your program reaches the gateway on the node's own machine as before. From
another machine or container, the node needs `http_addr` and a token, and the SDK the options
`token` and, for HTTPS, `scheme: "https"` ([below](#api-reference)).

## Quick start

```typescript
import { MyceliumAgent } from "mycelium-ts";

const agent = new MyceliumAgent("127.0.0.1", 8300);

// Advertise a capability; call .drop() to retract it
const handle = await agent.advertiseCapability("compute", "gpu", {
  attributes: { model: "A100" },
});

const providers = await agent.resolveCapability("compute", "gpu");
console.log(providers); // [{ node_id: "...", ns: "compute", name: "gpu", ... }]

// Subscribe first: the node registers the subscription when the stream opens, and a signal emitted
// before that is not delivered to it.
const sub = agent.onSignal("render-job");
const first = sub.next();                      // opens the stream
await new Promise((r) => setTimeout(r, 100));  // let the node register it
await agent.emit("render-job", Buffer.from("payload"), { scope: "cluster" });
const { value: sig } = await first;
console.log(sig!.kind, sig!.sender, sig!.payload);
await sub.return(undefined);

await handle.drop();
```

## API reference

### `new MyceliumAgent(host, port, timeout, { token, scheme })`

| Parameter | Default | Description |
|-----------|---------|-------------|
| `host` | `"127.0.0.1"` | Gateway host |
| `port` | `7946` | HTTP port the Mycelium node listens on |
| `timeout` | `30_000` | Default request timeout (milliseconds). Unless you set it, `consistentSet`, `distributedLock`, `electLeader` and `crossGroupPropose` wait 45 s: the gateway answers them within 39 s with the node's defaults, and a client that gives up first does not learn who won |
| `token` | — | Gateway bearer; `MYCELIUM_GATEWAY_TOKEN` when unset ([below](#authentication-gateway-bearer)) |
| `scheme` | `"http"` | `"https"` for a gateway serving TLS ([below](#reaching-a-gateway-over-tls)) |

---

### Which nodes it speaks to

mycelium-ts 1.x speaks to nodes of Mycelium 3.x. Before its first call a client reads `api` from the node's public `GET /health`: the
generation of the HTTP API, a number that moves with a major version. Another generation is refused with `IncompatibleNodeError`, which names this
package's version and what the node said (`.nodeVersion`), and nothing was sent. Where a node names no generation, the SDK
asks `GET /gateway/guarantees` for its version, and where the token may not read that (`fleet:read`) it says *older than 3.0*. `health()` is never
refused.

**Silence is no mismatch.** Where `/health` cannot be read, behind a proxy that keeps it back, say, or within 5 s, nothing is refused, and the call gives
its own error.

**One look serves a whole process.** An address is asked once, for every handle on it. After a connection that failed it is asked again, at most once in
5 s. A node that is replaced behind the same address while no connection fails is not noticed until your program starts again.

Every request says `User-Agent: mycelium-ts/<version>` (a browser sends its own), for your logs. Anyone can send it, and no decision at a node rests on it.

---

### Authentication (gateway bearer)

A node with `gateway_auth_token` (or scoped tokens / OIDC) set answers every `/gateway/*` route
with `401` unless the request carries `Authorization: Bearer <token>`. Every client class takes a
trailing `{ token }` option; when omitted, `MYCELIUM_GATEWAY_TOKEN` is read from `process.env`
(Node only — in a browser pass it explicitly). No token → no header.

```ts
const agent = new MyceliumAgent("10.0.0.5", 8300, 30_000, { token: "…" });
const wiki  = new Wiki("10.0.0.5", 8300, "council", { token: "…" });
const a2a   = new A2aClient("http://10.0.0.5:8300", { token: "…" });
```

The header rides every request including the SSE streams (`onSignal`, `rpcServe`, `mailbox`,
`subscribeLog*`). Under scoped tokens the token must carry the route's scope **by name** (`kv:read`,
`mesh:write`, `wiki:read` / `wiki:write`, … — a family wildcard such as `wiki:*` is refused by the
node's `validate()`; the table is the node's `docs/operations/rbac.md`). Since 0.1.1; the
`auth.test.ts` suite runs without a node and is CI-gated.

### Reaching a gateway over TLS

A gateway serving HTTPS — the node's own `gateway_tls` (`docs/operations/gateway-tls.md`) or a
TLS-terminating proxy in front of it — is reached with `{ scheme: "https" }`. Every client class
takes it in its trailing options (`MyceliumAgent`, `Wiki`, `TupleSpace`, `Blackboard`,
`PromptSkillClient`; `A2aClient` takes a full URL, so the scheme is in it). The default is
`"http"`, so an existing loopback deployment is unchanged; it is case-insensitive at run time, and an
IPv6 host is bracketed for you (`"::1"` → `https://[::1]:9443`).

Certificate verification is Node's own and stays **on** — this SDK has no option to turn it off. A
private fleet CA (in the node-cert mode of `gateway_tls`, the cluster CA's `ca-cert.pem`, whose
certificate carries an IP SAN, so connect by the IP it names) is trusted by starting the process
with it in `NODE_EXTRA_CA_CERTS`; the built-in `fetch` takes no per-call CA option without a
dependency on `undici`, which this SDK deliberately does not add.

```ts
const agent = new MyceliumAgent("10.0.0.5", 9443, 30_000, { scheme: "https", token: "…" });
const wiki  = new Wiki("10.0.0.5", 9443, "council", { scheme: "https" });
const a2a   = new A2aClient("https://10.0.0.5:9443");
```
```sh
NODE_EXTRA_CA_CERTS=mycelium-tls/ca-cert.pem node app.js     # a pinned fleet CA
```

Since 0.2.3 — before it every client hard-coded `http://`, so a TLS gateway was unreachable from
this package and the bearer travelled in cleartext off loopback. `baseUrl(host, port, scheme)` is
the one place the URL is built; `scheme.test.ts` runs without a node.

**Who the provider sees (core v3 item 7).** A call this client makes through the gateway
(`rpcCall`, `scatterGather`, `PromptSkillClient.call`, `/mcp` `tools/call`, A2A `send`) reaches the provider with a
node-attested caller context: the provider's `authorized_callers` judges *this client's principal*
(`token:<issuer>/legacy` for `gateway_auth_token`, `token:<issuer>/<name>` for a named token,
`token:<issuer>/#i` for the i-th positional scoped token, `oidc:<idp issuer>/<sub>` for a JWT,
`anonymous` with no token; `<issuer>` is the gateway's `gateway_identity_issuer` or its node id) — never
the gateway node. Raw emissions (`emit`, shard emit, mailbox deliver) carry no principal and cannot reach
an RPC provider as the node. On the serving side, `rpcServe` requests
carry it as `RpcRequest.caller` (`{ principal, via, scopes, attested }`; absent for a direct
in-mesh call). Two new gateway refusals, both meaning "the node will not impersonate": HTTP `412` /
JSON-RPC `-32021` `provider_without_caller_context` (a target you named whose caller-context marker the
gateway does not hold: not yet arrived — retry — or a node that predates item 7 — upgrade it; where the gateway chooses the provider, `/mcp`, `/a2a` and the
LLM doors pass such a provider over and answer their "no provider" instead, #802) and `-32020`
`caller_context_missing`. The `A2aClient` sends its `token` on `/a2a` too; without one the skill
sees `anonymous`. Operator page: `docs/operations/rbac.md` §7.

### Capability advertisement

#### `advertiseCapability(ns, name, options?) → Promise<CapabilityHandle>`

Advertises a capability on the mesh. Re-asserted every `intervalSecs` so late joiners
discover it. Returns a `CapabilityHandle`; call `.drop()` or use `await using` to retract.

```typescript
const handle = await agent.advertiseCapability("compute", "gpu", {
  intervalSecs: 30,
  attributes: { model: "A100", vramGb: 80 },
  authorizedCallers: ["orchestrator"],  // empty = unrestricted
});

await handle.drop();  // tombstones the KV entry

// or with Symbol.asyncDispose:
await using h = await agent.advertiseCapability("compute", "gpu");
// retracted automatically when the block exits
```

#### `resolveCapability(ns, name, options?) → Promise<object[]>`

Returns all live providers matching `(ns, name)`. Pass `callerId` to respect
`authorizedCallers` restrictions.

```typescript
const providers = await agent.resolveCapability("compute", "gpu", {
  callerId: "orchestrator",
});
// [{ node_id: "127.0.0.1:57001", ns: "compute", name: "gpu", attributes: {...} }]
```

#### `demand(ns, name) → Promise<DemandStatus>`

Returns demand pressure. `demandPressure > 1.0` signals a supply gap.

#### `declareUnits(tomlText, { intervalSecs?, leaseSecs? }) → Promise<UnitHandle>`

Hands a unit file's text to the node, which validates it and declares its capabilities,
requirements and groups under one handle. Hosting sections (`[hosts]`, `[[presence]]`,
`[[activation]]`, `[[serve]]`) are refused (422); `[[lane]]`, `[[mandate]]`, `[[rule]]` come back in
`notEnforced`.

```typescript
import { readFile } from "node:fs/promises";
const unit = await agent.declareUnits(await readFile("units/matcher.toml", "utf8")); // a food co-op's matcher
console.log(unit.principal, unit.declared, unit.notEnforced);
await unit.drop();  // retracts the whole unit
```

See [guide 10 — Declaring a unit file](../docs/guide/10-language-bridges.md#declaring-a-unit-file-from-python-or-typescript).

---

### Signal mesh

#### `emit(kind, payload?, options?) → Promise<boolean>`

Fires a signal into the mesh.

- `options.scope`: `"cluster"` (default), `"group:NAME"`, or `"node:IP:PORT"`
- Returns the gateway's `ok`: `true` when the signal was handed to local delivery and queued for gossip
  fan-out, `false` when the gossip queue was full (local delivery still occurred). It does not say any
  subscriber ran. Before 0.2.0 this always returned `undefined` (it read a field the gateway never sends).

#### `onSignal(kind) → AsyncGenerator<Signal>`

Async generator yielding admitted signals of `kind`.

```typescript
for await (const sig of agent.onSignal("render-job")) {
  console.log(sig.kind, sig.sender, sig.payload, sig.nonce);
  break;
}
```

`Signal` fields: `kind: string` (from the event's data on a 2.24.0+ gateway, else the SSE event name), `sender: string`, `payload: Buffer`,
`nonce: bigint` (exact — see *64-bit values* below).

---

### RPC

#### `rpcCall(target, method, payload?, options?) → Promise<Buffer>`

Blocking point-to-point RPC call. Throws an error named `TimeoutError` if no reply arrives — the
gateway answers an expired deadline with 504 (0.2.1; before it, a plain `Error` naming the 504). <!-- history-ok: which SDK version answers so -->
If the target
restarted meanwhile it is a `CalleeRestartedError`, of the same name. Either way the call may have run. A
`CalleeBusyError` says that the target was full and did **not** run it: send it again after a pause, longer each time. The SDK has no call that does so by itself.
`CalleeRefusedError` says that the target's node refused the call, with its `reason`: nothing ran, unless `mayHaveRun` is true (the call was stopped while it ran).

```typescript
const result = await agent.rpcCall("127.0.0.1:57001", "echo", Buffer.from("hello"), {
  timeoutSecs: 5,
});
```

#### `rpcServe(kind) → AsyncGenerator<RpcRequest>`

Async generator yielding incoming RPC requests of `kind`.

```typescript
for await (const req of agent.rpcServe("echo")) {
  await agent.rpcRespond(req, req.payload);
}
```

`RpcRequest` fields: `kind: string`, `nonceHex: string`, `sender: string`, `payload: Buffer`.

#### `rpcRespond(request, result?) → Promise<void>`

Sends a reply to an in-flight RPC request.

#### `scheduleRuns(decl, { signal?, onStatus? }) → AsyncGenerator<ScheduleRun>` / `scheduleAck(run, error?)` / `runSchedule(decl, work, { signal?, onStatus?, onAckError? })`

Declare a `[[schedule]]` through the gateway and receive its runs (adopter-surface Y12, scope `schedule:run`). The node
this agent is connected to stands in the schedule's holder band while the stream is open, so it must match `holders`:

```typescript
await agent.advertiseCapability("ledger", "closer", { intervalSecs: 5 }); // put the node in the band
await agent.runSchedule(
  { id: "close-day", periodSecs: 86_400, onMissed: "run_once", holders: { ns: "ledger", name: "closer" } },
  async (run) => closeTheDay(run.operationId), // the key every effect of the run carries
);
```

Answer every run within one period (`runSchedule` does: resolved is done, thrown is the work's failure). A run you
never answer — the stream closed, the process went away — is traced `unacknowledged` and its slot is not recorded, so
the next holder decides it. A second answer, or one from another principal, throws `UnservedRunError`; a declaration
the loader refuses, or an id the node already runs, throws `ScheduleRefusedError`. A static-token gateway needs `gateway_identity_issuer`
set fleet-wide, or the stream is refused (`ScheduleRefusedError`, `issuer_not_fleet_wide`). In `runSchedule` an answer that
does not land (refused, or lost to the network) is a missed run, given to `onAckError`, and the schedule goes on. A
client that stays connected but stalls makes its node stand down for ten periods (at most ten minutes) so another node
holds — only while another candidate is in view. `onStatus` is
told why a stream hands out nothing (`not_eligible`: the node does not match `holders`; `warming_up`; `not_holder`;
`stood_down`). A partition runs a slot on each side under one key: carry `operationId` to a destination that
deduplicates. Values are written as TOML basic strings (`tomlBasicString`).

`scheduleLast(id)` (0.2.10) resolves to your own schedule's last run as the connected node has it —
`ScheduleLast[]` (`node`, `slot`, `periodMs`, `phaseMs`), one per node that has held it, empty before the first
acknowledged run. It is the read: `get("sched/…")` throws `ProtectedKeyError`. The entry is an unsigned record any
admitted member can write or tombstone, reported as the node stores it: use it to observe, not as proof that a slot
ran. It carries every parsable entry, including ones the schedule loop ignores (another period or phase, or more than
64 slots ahead).

#### `scatterGather(targets, method, payload?, options?) → Promise<Array<{sender, result}>>`

Fan-out RPC to multiple targets; waits for at least `minOk` replies, and throws `TimeoutError` when
fewer arrive. `minOk` defaults to **1** and `timeoutSecs` to 10 — the gateway's own defaults and the Python
SDK's: the call returns at the first reply and the other targets are cancelled. Pass
`minOk: targets.length` to hear from every target. **Changed in 0.2.4:** this SDK alone defaulted to every
target and 5 s. **Fixed in 0.2.1:** every call before it was refused with 400 `missing method` — the
SDK sent the method under `kind`, which the gateway does not read.

```typescript
const replies = await agent.scatterGather(
  ["127.0.0.1:57001", "127.0.0.1:57002"],
  "vote",
  Buffer.from("proposal"),
  { minOk: 2, timeoutSecs: 5 },
);
// [{ sender: "127.0.0.1:57001", result: Buffer }, ...]
```

---

### Providing an MCP tool (#974)

Provide a tool from this process: the node registers `tools/{name}/{node}` and serves the tool itself,
and hands you each call **its own gateway** admitted. Which checks ran first depends on the node: `/mcp`
checks the `mcp:invoke` scope in a `compliance` build whose gateway authenticates (without
`compliance` no scope is checked, `mcp:provide` included); a `tls` build also checks the client's
signature when the client signed, and runs the evaluator preflight and grants when an evaluator is
attached; the node then verifies the caller context (signed only with a TLS identity), and runs provider
enforcement when it is on. An embedder's own route can also reach the tool, with only its own checks. Authorise inside the tool what your node does not. The tool
is **callable only through the connected node's gateway**: other nodes' gateways do not list or call it,
and the node refuses a member's direct `mcp.invoke` of it. A name another node provides is refused:
a stream provides only a name nobody else does. Scope `mcp:provide`.

```ts
const schema = { type: "object", properties: { q: { type: "string" } } };
for await (const call of agent.serveTool("lookup", { schema, description: "Look a thing up" })) {
  await agent.respondTool(call, { found: find((call.arguments as { q: string }).q) });
  // or: await agent.respondTool(call, undefined, "nothing found");
}
```

Ending the loop (or `signal`) closes the stream: the node withdraws the tool, and a call you held is
answered an error. Calls come one at a time; the node stops waiting for an answer after 25 s
(`cancel`, `timed_out`). A new `serveTool` of the name by the same principal takes the name over (a
reconnect after a dropped connection): the old stream ends. When the node ends a stream the loop throws
`ToolWithdrawnError` (`.reason`: `taken_over`, `superseded`, `overflowed`, `shutting_down`, or
`stream_ended` when the connection closed; not when you break or abort) — reconnect by calling
`serveTool` again. A name another node provides, or another principal holds on the node, throws
`ToolNameHeldError` (`409`); your own open still in flight `ToolNameSettlingError` (`409`, retry);
other refusals `ToolProvideRefusedError` (`400`, `413`, `429` — at most 16 streams per principal, 256
per node, 60 opens a minute — `503`) or `ToolProvideForbiddenError` (`403`: the
scope missing, or another principal's call). `respondTool` throws `UnknownToolCallError` for a call
answered, cancelled or ended. With `stopsOnCancel: true` you declare that you stop a call's work on its
`cancel` (`call.cancelled`, seen while the loop waits for the next call, so run the work concurrently);
without it, a call under a cancellable rule is refused before it reaches you.

### KV store

```typescript
const rcpt = await agent.set("my/key", Buffer.from("value")); // write + gossip → KvReceipt (rung 1; rung 2 as .localDurability)
const val = await agent.get("my/key");             // → Buffer | null
await agent.delete("my/key");                      // tombstone + gossip
const keys = await agent.keys("my/");              // → string[]
const data = await agent.scanPrefix("my/");        // → Record<string, Buffer>
```

All writes are gossiped to peers with last-write-wins (HLC) semantics.

These routes write **application keys**: your own namespaces, plus `ckpt/`, `ckptw/`, `manifest/`, `schemas/` and an application's `agent/{node}/provision/…` report. Every other namespace in [`src/lib.rs` § KV namespace ownership](https://github.com/RichardTathata/mycelium/blob/main/src/lib.rs) is owned — including names an application might take for its own, such as `agent/`, `tools/`, `facts/`, `knowledge/`, `svc/`, `comp/`, `tuple/` and `rights/`.
A key in a namespace the substrate or a companion owns — `sys/`, `grp/`, `cap/`, `prompts/`, `log/`,
`mailbox/`, … — is refused: `set`, `delete`, `setWithMinAcks` and `consistentSet` throw
`ProtectedKeyError`, whose message names the route that writes it ([Errors](#errors)).

**Reads are application keys only as well ([the gateway's rules](../docs/features/http-gateway.md#what-it-guarantees-and-what-it-does-not)).** `get`, `consistentGet` and `scanPrefix` throw it too, and `keys` for a prefix inside a namespace whose names the gateway hides (`grant/`, `mailbox/`, `audit/`, `sys/audit/`, `sys/audit-checkpoint/`, `sys/client-cert/`, `mandate/`, `rights/`, `sched/`, `call/`); `keys` otherwise lists names without those, and without a component's log streams' (`log/cn/`, `log/wiki/`, `log/reason/` and the same three under `clog/`; a prefix inside one raises it too). The message names the route that reads the namespace — `GET /gateway/audit` for the audit trail,
`GET /gateway/grants/pending` for grants.

#### `setWithMinAcks(key, value, minAcks, options?) → Promise<number>`

Write `value` and wait for peer acknowledgements. Since the substrate's item 1 PR 4b the gateway **asks** each peer whether it holds the operation, so this now succeeds: `acks_received` counts peers whose store holds this exact write and whose WAL `fdatasync` returned `Ok`. Peers that do not answer are reported as **unknown**, never as "did not persist" — a timeout is not evidence the write failed.
With `minAcks: 0` it is an ordinary local write and returns `0`. Returns the peer count; throws
`TimeoutError` on timeout.

```typescript
const n = await agent.setWithMinAcks("config/endpoint", Buffer.from("https://api.v2/"), 2);
console.log(`${n} peers confirmed`);
```

---

### Mailbox (Actor/Event delivery)

#### `deliverEvent(target, kind, payload?) → Promise<void>`

Delivers a mailbox event to `target`'s mailbox. At-least-once within TTL.

#### `mailbox(kind) → AsyncGenerator<MailboxEvent>`

Streams events of `kind` addressed to this node.

```typescript
for await (const event of agent.mailbox("task.result")) {
  console.log(event.sender, event.payload);
}
```

`MailboxEvent` fields: `kind: string`, `sender: string`, `payload: Buffer`.

---

### Introspection

```typescript
await agent.health();  // → { status: "ok", api: 3, node_id: "...", persistence: {...}, certificate: {...} }: the whole answer
await agent.stats();   // → { node_id: "...", store_entries: N, ... }
const id = await agent.nodeId;  // cached property
```

#### `audit({ node?, limit? }) → Promise<AuditAnswer>`

`GET /gateway/audit` (`audit:read`, a node built with `compliance`): the audit streams this node holds. A record's `standing` says whether it
counts, on what basis, and why not ([the table](https://github.com/RichardTathata/mycelium/blob/main/docs/operations/audit.md#3-verifying-evidence)):

```typescript
import { auditStands } from "mycelium-ts";

for (const stream of (await agent.audit({ limit: 100 })).streams) {
  console.log(stream.node, stream.standing);               // { "attested:current_key": 98, "unattested:key_stolen": 2 }
  for (const r of stream.records) if (!auditStands(r)) console.log(r.seq, r.standing.why);
}
```

---

### Consistency & Ordering Overlay

#### Receipts — what an acknowledgement proves (and what it does not)

Every write verb answers a question, and **the four questions are different facts, not degrees of
confidence on one scale**. Nothing infers a higher rung from a lower one:

| Rung | Question | What reports it from TypeScript |
|---|---|---|
| 1 | did *this node* apply it? | `set` resolving to a `KvReceipt` (its `operationId`) |
| 2 | did *this exact write* cross that node's persistence barrier? | `KvReceipt.localDurability` for `set`; `CommitResult.localDurability` for the consensus verbs |
| 3 | do named, distinct **peers** hold it on disk? | `setWithMinAcks` |
| 4 | did a **destination** commit the business change? | not a KV verb — an effect adapter's receipt |

Applied is not on-disk. On-disk on one node is not replica sync. Three replicas are not a
destination commit. The full argument is [guide 18](../docs/guide/18-contracts-and-receipts.md);
what matters at the SDK boundary is that the fields below are already this vocabulary.

```ts
const rcpt = await agent.set("config/endpoint", Buffer.from("https://api.v2/")); // since 0.1.2: the receipt, not void
rcpt.operationId;        // rung 1: the write's stable identity on the gateway node
rcpt.localDurability;    // rung 2: "on_disk" | "buffered" | "not_configured" | "failed" | "unknown" (null on a pre-v2.16.0 gateway)

const res = await agent.consistentSet("config/endpoint", Buffer.from("https://api.v2/"));

res.localDurability;      // rung 2: "on_disk" | "buffered" | "not_configured" | "failed" | "unknown"
res.localDurabilityError; // why, when it is "failed"
res.localDurabilityDetail; // which wait ran out, when it is "unknown"
```

Read each state precisely, because each is a different operational fact:

- **`on_disk`** — the forced `fdatasync` returned. Durability established.
- **`buffered`** — the log took it and the bytes are in the OS page cache: it **survives a process
  crash and is lost to a power failure**. Not a softer way of saying `on_disk`.
- **`not_configured`** — that node has no persistence. Nothing was promised, so nothing is claimed.
  Not a failure, and not on disk.
- **`failed`** — durability was **not established**, which is not the same as *the record is
  absent*: the log writes before it syncs, so a replay may restore it. Nothing is promised either
  way.
- **`unknown`** — that node's log **had not answered** when the write stopped waiting for it. The record may be on disk,
  or reach it later. Neither durable nor failed: `localDurabilityDetail` says which wait ran out.

**A timeout is not a negative.** `setWithMinAcks` timing out means fewer peers *answered* in time —
unreachable, mid-restart, or already holding a newer value all look the same from here. The write
was applied locally and gossiped either way and **is not rolled back**; do not retry it on the
strength of a timeout. The same rule crosses a domain boundary as `DeliveryUnknownError` in
`federation()`.

#### `consistentSet(key, value)` / `consistentGet(key) → Promise<Buffer | null>`

Linearizable KV: runs a consensus round before writing.

```typescript
const res = await agent.consistentSet("config/endpoint", Buffer.from("https://api.v2/"));
const val = await agent.consistentGet("config/endpoint");
res.localDurability;  // "on_disk" · "not_configured": that node promises nothing · "failed": committed, but
                      // that node's WAL append failed (its peers repair it after a restart)
```

`consistentSet` and `crossGroupPropose` resolve to a `CommitResult`. The commit is cluster-wide either
way: `localDurability` is the *gateway node's* disk, the same receipt the Rust API reports.

Of two concurrent writes of different values to one key, at most one succeeds; the other throws
`SupersededError` (409 `superseded`, 0.2.4 — a plain `Error` before) or times out (504, a `TimeoutError`),
and a timeout does not mean its value lost — read the key (substrate ≥ 2.30.0). `crossGroupPropose`,
`distributedLock` and `electLeader` throw `SupersededError` the same way; a 409 `topology_unsatisfied` stays
a plain `Error`.

**`crossGroupPropose` proposes on application slots only ([the gateway's rules](../docs/features/http-gateway.md#what-it-guarantees-and-what-it-does-not)).** A
slot in a family a component or one of the substrate's own verbs proposes in — `cn/` (a commitment's award),
`clog/` (a consumer group's claim), `electorate/`, `ae-seat/`, `lock/`, `leader/`, `consistent/` —
throws `ProtectedSlotError` ([Errors](#errors)) before anything is proposed; its message names the route to use
(`distributedLock`, `electLeader` and `consistentSet` for the last three).

#### `distributedLock(name, options?) → Promise<LockGuard>`

Acquires a named cluster lock via consensus.

```typescript
const lock = await agent.distributedLock("job-42", { ttlSecs: 30 });
console.log("fencing token:", lock.token);
await lock.release();

// or with Symbol.asyncDispose:
await using lock = await agent.distributedLock("job-42");
// released automatically
```

`LockGuard` fields: `guardId: string`, `token: bigint`, `release()`, `[Symbol.asyncDispose]()`.

#### `electLeader(group) → Promise<string>`

One-shot election for `group`. Returns the elected node's `"ip:port"` string. A group with no members
is refused (`electorate_unavailable`, thrown): absence is not authority.
Since substrate 2.32.0 the leadership is **leased** (30 s): the leader keeps it by calling again (every
~10 s); a leader that stops — or dies — is no longer reported once the lease lapses. The gateway route
also takes `"permanent": true`, and `DELETE /gateway/overlay/elect/{group}` steps down;
this SDK does not wrap either yet.

#### `electLeaderReceipt(group, options?) → Promise<Leadership>`

The same election, and **until when** it holds; `options.ttlSecs` is the lease asked for (30). The lease that was decided can
have begun with an earlier call, so a leader that counts from its own call can outlast it. `Leadership.deadline` is on
`performance.now()` and not past the lease's end, unless the gateway node's clock was set back while it answered, or your machine
slept since; `msLeft()` and `isOver()` read it. `epoch` (`bigint`) is the fencing
token, `basis` is `"decided"` or `"observed"`. Needs a 3.0.0 gateway. With an older one it rejects, after the
election: the gateway's node may have become the leader all the same.

```ts
let l = await agent.electLeaderReceipt("shard-0", { ttlSecs: 30 });
while (l.leader === (await agent.nodeId) && !l.isOver()) {
  await serveOne({ fence: l.epoch });
  if (l.msLeft() < 20_000) l = await agent.electLeaderReceipt("shard-0", { ttlSecs: 30 });   // renew
}
```

#### `append(stream, value?) → Promise<bigint>`

Appends `value` to the named log stream. Returns the HLC timestamp, exactly.

#### `scanLog(stream, options?) → Promise<LogEntry[]>`

Range scan over a log stream, `[fromHlc, toHlc)`. Returns `LogEntry[]` sorted by HLC. Before 0.2.0 the
bounds were sent under names the gateway ignores, so every scan covered the whole stream, and the
reply could not be read.

`LogEntry` fields: `hlc: bigint`, `value: Buffer`.

#### `compactLog(stream, beforeHlc) → Promise<void>`

Tombstones all entries with `hlc < beforeHlc`. `beforeHlc` is sent as an exact JSON integer.

A stream under `cn/`, `wiki/` or `reason/` belongs to a component (the commitment net, a wiki,
`mycelium-reason`): `append` and `compactLog` throw `ProtectedStreamError` for it ([Errors](#errors)).

**Reads are application streams only as well ([the gateway's rules](../docs/features/http-gateway.md#what-it-guarantees-and-what-it-does-not)).** The gateway does
not read a component's stream through the log routes: `scanLog`, `subscribeLog` and `subscribeLogGroup` throw
`ProtectedStreamError`, the two subscriptions before yielding anything. A trace is read through
`GET /gateway/reason/trace/{run_id}` (`llm:read`); a commitment's records and a wiki's proposals are read in
process, by the application that embeds the component.

#### `subscribeLog(stream, options?) → AsyncGenerator<LogEntry>`

Live SSE subscription from `options.sinceHlc`, **inclusive** — the gateway yields entries with
`hlc >= sinceHlc`, so to resume after an entry you handled pass `entry.hlc + 1n`. Before 0.2.0 the cursor was sent under a name the
gateway ignores, so every resume replayed the stream from the beginning.

#### `subscribeLogGroup(stream, group) → AsyncGenerator<LogEntry>`

Consumer-group subscription: at most one consumer per group per entry.

**The stream ends, without an error, when the consumer's lease does** (a renewal that did not come through in time, a lost
claim, a node that shuts down), so a worker subscribes again. For up to 30 s after a renewal was cut off nobody may hold the claim,
and no entry is delivered. The position moves when the gateway hands an entry to the connection: one lost on the way to you is
not sent again. An error of your
handler, or a refusal such as a 401, leaves the loop below; the entry in hand is not sent again either.

A client that vanishes without closing its connection holds the claim until the gateway's system gives the connection up, on Linux
about 15 minutes by default, and the position moves past what is sent to it meanwhile.

```ts
for (;;) {
  const entries = agent.subscribeLogGroup("events", "workers");
  try {
    for (;;) {
      let next;
      try {
        next = await entries.next();
      } catch (e) {
        if ((e as Error).name === "TypeError") break; // fetch's, for a connection that failed; a refusal goes out
        throw e;
      }
      if (next.done) break;
      await handle(next.value); // outside the try: its errors go out
    }
  } finally {
    await entries.return(undefined);
  }
  await new Promise((r) => setTimeout(r, 1000));
}
```

#### `emitReliable(target, kind, payload?, options?) → Promise<"acknowledged" | "timeout">`

Sends `payload` and waits for an explicit application-level ACK. A refusal — an unknown target, a
protected kind — is thrown, never reported as `"timeout"`.

### 64-bit values, timeouts and streams (0.2.0)

- **64-bit values are exact.** The gateway sends HLCs, signal nonces and lock tokens as JSON numbers;
  an HLC is about 1.2 × 10¹⁷, above 2⁵³, so a plain `JSON.parse` rounds it and two HLCs one tick
  apart come back equal. The SDK parses every response losslessly and returns these as `bigint`;
  it writes a `bigint` in a request body as an exact JSON integer.
- **So are the numbers of a tool call.** In what `callTool` returns, in the `arguments` `serveTool` hands your tool, and in a grant's answer, an
  integer beyond ±(2⁵³ − 1) is a **string** of its digits; any smaller one is a number. To send one, pass a `bigint`. A call you sign takes none.
- **Timeouts are whole seconds** for `rpcCall`, `scatterGather` and `emitReliable`: a fraction is
  rounded up (minimum 1). The gateway reads these as integers — it refused a fraction with 422 on
  `emitReliable` and silently replaced it with a 10–30 s default on the other two.
- **A stream ends when you stop reading it.** `onSignal`, `subscribeLog`, `mailbox`, `rpcServe` and
  the rest read on demand and close the connection when the loop ends (`break`, `return()`, an error).
  Before 0.2.0 the connection and a background reader kept running after the loop ended, buffering
  every later event. Reading on demand means a slow consumer applies backpressure to the connection;
  **upstream, the node holds at most 256 undelivered signals per subscription, and past that it drops
  the signal** and logs `Signal handler channel full; signal dropped` — the client is not told, so use
  `subscribeLog` or a mailbox for anything that must not be lost. `SseOverflowError` (exported, with
  `sseStream`) bounds only the events parsed from a single network read (`maxPending`, default 1024,
  when you call `sseStream` yourself).

### The supervisor's grants, and a task's lifecycle (0.2.7)

`grantsPending()` reads `GET /gateway/grants/pending` (`grant:read`) and `grantDecide(record, "issue" | "refuse", {
ttlSecs, reason })` posts the answer to `POST /gateway/grants/{agent}/{request}` (`grant:issue`), `record` a row of
`grantsPending()` or a `grant_request` event: the decision **names what it was made on** — the record's
tool, resource, digest and expiry (`shownFromRecord`) — and the node refuses it if its own record says otherwise
(`decision_names_another_request`).
Issuing is itself an action the node's evaluator decides, so a refusal is the route's 403, and 409 `not_a_member`
names an agent on no member node this gateway knows. `grantsIssued(request)` says what became of a request, one row for each holder (`live`, `ended`,
`revoked`, `barred`, `issued_elsewhere` …), for a supervisor about to revoke. Two refusals of an issue are not for a retry: `malformed_request_id` and
`revocation_key_taken`; after the second the agent asks again. A node's grant is presented by its holder, the agent's node; a client's own grant by the client (below). `grantRevoke(agent, request, {
reason })` revokes at the issuing node, and `grantsStream()` is the requests as they come (an async generator of
`grant_request`, `grant_answered` and `grant_expired` events). **Pass `{ signer }` (a `ClientSigner`) to both verbs: the
gateway refuses a decision without one** (403 `decision_unsigned`, whichever scope the bearer holds). The
decision is then signed: the node records the signer as its actor, so the client's own
bearer needs only `grant:relay`; the addressed node is read from `GET /health` unless `node` is given, and `agent` is
the holder's principal as the pending list names it. A signed decision is refused 403 `decision_wrong_fleet`, `not_the_decider`,
`decision_retargeted`, `decider_lacks_scope` or `stale`, and 409 `not_addressed_here`.
`A2aClient.getTask(id)` and `cancel(id)` are `tasks/get` and `tasks/cancel`: the task as the node holds it, readable
and cancellable by the identity that created it; a cancel records the task `canceled`, which its send, its
stream and `getTask` then read too, and stops the work only on a gateway that mints `call:` mandates and where the
provider's agent promised to stop; a terminal task throws (adopter-surface X7, the adapter contract). A `send` whose
task was cancelled rejects with `TaskCanceledError` (an `A2aError`, `code` `0`, `taskId`), never `""`; a send or
stream whose cancel was not recorded, or whose outcome the gateway does not know, gets the cancel's `-32603`
(`A2aError`; `reason` is `cancel_not_standing` where the cancel is made and another member writes over its record: cancel again) or a final event with no `status`, which ends the stream. **Type change:**
`TaskStatusUpdate.status` is optional for that event, so under `strictNullChecks` read `event.status?.state`.

### A service's own key: signed calls and its own grants

A service with a client certificate (`mycelium tls issue --client <name> --issuer <issuer>`, published at
`POST /gateway/identity/client-cert`) signs every call with its key: give the clients its `ClientSigner`. **A signer signs for one
fleet**: `ClientSigner.fromClientFile(key, text)` reads the principal and the fleet's id from the `client-<issuer>-<name>.json` that
`tls issue` writes beside the key, and `new ClientSigner(key, principal, fleetId)` takes them as they are. The certificate lasts a year: the operator
[renews it](../docs/operations/cert-rotation.md#once-a-year) and publishes it again, and the service keeps its key. Never ask a gateway for
the id: it could name another fleet. What is signed for no fleet is refused
`request_malformed`.
`new McpClient(url, { signer }).callTool(name, args)` sends a `tools/call` to `/mcp` with `params._meta.cs`/`cn`;
`new A2aClient(url, { signer })` signs every `send` and `stream`. A tool that needs a grant is called under one the
service holds:

```typescript
const signer = ClientSigner.fromClientFile(keyPem, readFileSync("client-fleet-forecaster.json", "utf8"));
const mcp = new McpClient("https://gw:8300", { token, signer });
const asked = await mcp.requestGrant("weather.forecast", { city: "Lyon" });   // POST /gateway/grants/request
const answer = await mcp.waitForGrant(asked.request);                         // GET /gateway/grants/request/{request}
await mcp.callTool("weather.forecast", { city: "Lyon" }, { grant: answer.grant });   // possession proved for this call
```

`waitForGrant` throws `GrantNotIssuedError` naming the state a request ended in. `signer.provePossession(grant,
operation, resource, args)` makes a `{grant, possession}` for any door (`A2aClient.send(…, { mandate })`), pinned by
`tests/fixtures/possession/vector.json`. The proof binds the gateway's mandate digest, `mandateArgumentsDigest`, which
is RFC 8785 — the same as the signature's `argumentsDigest` since identity-and-lifecycle I3 — so a float in exponent
form binds. A number of magnitude 2^53 or more cannot be bound exactly: `mandateArgumentsDigest` throws, the request
door answers `400 unsafe_integer`, and a call presenting a grant over it is refused at the gateway and the provider
(`MandateRefusal::UnsafeInteger`); send it as a string. `waitForGrant` ends within its timeout.

**Refusals, and which to retry.** A refused `tools/call` throws `ActionRefusedError` for the evaluator's three answers
(`.reason`: `action_denied` is final; `authority_not_established` means nobody decided — a grant not yet established,
a revoked or used one, or a possession proof that did not verify; `evidence_not_recorded` is worth a retry) and
`McpError` otherwise, with the provider's reason in `reason`, and in `mandateCause` why it did not take the call's own mandate (`barred`: the call may have been cancelled, and did not run). Reasons: `client_key_unknown` (the gateway has not read
the certificate yet — retry), `client_key_superseded`, `client_signature_wrong_fleet`, `client_signature_invalid`, `client_signature_unsafe_integer`
(final). A replayed `cn` is dropped unanswered, so it surfaces as a timeout. The grant door refuses with an HTTP
status, thrown as an `Error` whose message names the status and `error`: `not_a_client_holder` (publish the
certificate first), `too_many_pending` (retry after an answer or an expiry), `not_durable` (retry), `no_provider`.
A possession proof the gateway cannot verify is reported as `WrongHolder` inside `authority_not_established` — a
wrong key and a proof over other arguments look the same to the gateway, which sees only the proof.

### The causal fields (0.2.7)

Every verb that starts governed work takes `correlation` (the run's id, one key segment) and `parent` (the content hash
of the record this call depends on): `A2aClient.send`/`stream` (`SendOptions`), `PromptSkillClient.call`'s last
argument, `Federation.call`'s options and `set(key, value, { correlation, parent })`, whose `KvReceipt` echoes them.
They ride in the request body's `_meta` — the application payload, never a header — and onto every evidence record
the gateway writes for the call; `mycelium explain --correlation <id> <evidence.log>` reads the run back as one
chain. A malformed value is refused (`request_malformed`; `400` on `set`). Substrate X4,
`docs/features/causal-records.md`.

### An Eve agent directory (0.2.8)

`loadEveAgent(dir)` reads an [Eve](https://www.npmjs.com/package/eve) `agent/` directory installed beside the one
`eve` version the loader pins, **0.80.0**, and refuses a directory beside any other version (adopter-surface Y6). It is a
demonstration, not a compatibility promise. Every slot of the directory has a status in `EVE_SLOTS`, and a slot the
loader does not load is refused by name: `EveRefusedError.refused` lists every one. `sandbox/` and `hooks/` are among
them, and so is a tool with `approval`, which points to the `[[rule]]` with `requires_grant` to declare instead.

- **Tools:** `serveEveTools(agent)` serves the tools as an MCP server on loopback. A node bridges it
  (`connect_mcp_server`), so the fleet's `/mcp` door decides each call before the tool's `execute` runs. Arguments are
  checked with the tool's own Standard Schema.
- **Instructions and skills:** `declareEveAgent(agent, { mycelium, prompts })` declares the unit (`eveUnitToml`,
  `runtime = "typescript"`) and writes the instructions and each Markdown skill as a prompt skill
  `<agent>/<name>`.
- **Schedules (Y12):** each `schedules/<name>.md` or `.ts` whose cron is a period and a phase in UTC (`cronAsPeriod`)
  is a schedule `<agent>.<name>`; `runEveSchedules(agent, mycelium, { onMarkdown, signal })` runs them through the
  gateway (`scheduleRuns`, below), the node in the band the unit's `eve/<agent>` capability names. A `run` handler is
  called with Eve's `waitUntil` and a `to` that throws (channels are not built); a Markdown schedule's prompt goes to
  `onMarkdown`, without which its schedules are refused by name. Another cron, a nested schedule or a key the loader
  does not read is refused by name.

Importing a `.ts` tool uses Node's own type stripping, and Eve 0.80.0 needs Node 24. The run, and the table of every
slot, are in [`examples/eve_weather/README.md`](../examples/eve_weather/README.md).

### A serve stream refused or closed (0.2.6)

`rpcServe(kind)` throws `ProtectedKindError` (naming the kind) when the node refuses the stream: `403 protected_kind`
for `mcp.invoke`, `skill.invoke` and `llm.invoke`, and `403 served_in_process` for any kind the node already serves
with a receiver of its own (substrate post-360 row R). Before 0.2.6 both surfaced as `SSE request failed: 403`. A
stream the node later closes because a receiver of its own took the kind throws `ServeEvictedError` (a
`ProtectedKindError`) — the `for await` never just ends.

### Timer periods (0.2.5)

- **`intervalSecs` and `leaseSecs` are whole seconds in `1..=3600`** (`advertiseCapability`, `declareUnits`),
  as the node now requires (post-360 row E, 2.33.0 — `MAX_TIMER_PERIOD_SECS`, exported; the gateway answers 400
  `timer_out_of_range` naming the field otherwise). A fraction rounds **up**; `0` or a value past 3600 throws,
  naming the option, before any request. Before 0.2.5 `intervalSecs` was sent as given, and the gateway read a
  fraction as its 30 s default and any `u64` as a period.

### Timeouts, path segments and streams (0.2.4)

- **Every timeout is whole seconds now**, as `rpcCall`, `scatterGather` and `emitReliable` have been since
  0.2.0: `TupleSpace.take` / `takeByKey` and `Wiki.ingest` round a fraction **up** too (`take` keeps `0`, the
  poll that answers at once), and so do `leaseSecs` (`advertiseCapability`, `declareUnits` — a fraction left the
  advert unleased) and `ttlSecs` (`distributedLock` — refused 422). Before 0.2.4 a fraction on the takes, `ingest`
  and `ttlSecs` was refused 422. A negative, `NaN`, infinite or past-`u64` value throws, naming the option,
  before any request. (`setWithMinAcks`'s `/gateway/kv/quorum` reads a float and is sent as given.)
- **Caller-supplied path segments are escaped.** A prompt's `ns`/`name` and a capability handle or lock guard id
  are percent-encoded as **one** path segment, as signal kinds, shard names and federation domains already were.
  A value that cannot be one segment throws ("cannot travel as a URL path segment") before any request, on every
  such route: `.` or `..`, which the URL parser resolves as a dot segment even when encoded (WHATWG reads `%2e%2e`
  as `..`); the empty string; a string with a lone surrogate. Each would reach a different route.
- **A dropped stream is not resumed — not built: the gateway has no resume point.** No SSE route sends an
  event `id:` or reads `Last-Event-ID`, so there is nothing for a client to resume *from*, and this SDK does not
  reconnect: when the connection drops, `onSignal`, `rpcServe`, `mailbox`, `subscribeLog` and
  `subscribeLogGroup` end (or throw the network error). What to do today is re-open the stream in a loop,
  knowing what each one loses in the gap:
  - `onSignal` — signals emitted while no stream is open are **not** delivered later; signals are
    best-effort. Use a mailbox or a log for anything that must arrive.
  - `rpcServe` — a request that arrives in the gap reaches no server; its caller times out (and must treat
    the timeout as *unknown*, not *not done*).
  - `mailbox` — the gateway deletes each event as its stream hands it to the HTTP connection (since post-360
    row E; before, as it queued it, up to 256 ahead of your loop), so a re-opened stream delivers everything
    still queued when it dropped, and two streams of one kind never get the same event — though a connected but
    stalled stream holds the events it has claimed from its siblings until it reads them or its connection drops. What the connection had
    already accepted — written to the socket, not yet read by you — is gone. An event that must not be lost needs an acknowledgement of your own — the sender
    keeps it until the receiver confirms — or a log or tuple space instead of a mailbox.
  - `subscribeLog` — pass `sinceHlc: entry.hlc + 1n` for the last handled entry (the cursor is inclusive).
  - `subscribeLogGroup` — re-subscribing contends for the group's claim again and resumes from the group's
    recorded position, which moves when the gateway's stream hands an entry to the HTTP connection (since
    post-360 row E; before, as it queued it), not when you finish it: entries still queued when the stream
    dropped are sent again; one the connection had already accepted is not.

### Migrating from 0.1.x

| Verb | 0.1.x | 0.2.x |
|---|---|---|
| `get(key)` | threw for an absent key | `null` for an absent key |
| `resolveCapability` | the `{ providers }` envelope | the providers array |
| `emit` | `undefined` | the gateway's `ok` (`boolean`) |
| `emitReliable` | `undefined` | `"acknowledged"` / `"timeout"`; a refusal throws |
| `scanLog` / `subscribeLog` | bounds and resume cursor ignored | `fromHlc`/`toHlc`, `sinceHlc` honoured |
| HLCs, nonces, lock tokens | `number` (rounded above 2⁵³) | `bigint`, exact |
| timeouts | fractions refused or replaced by a default | whole seconds, rounded up |
| `scatterGather` | refused 400 by every gateway | works (0.2.1) |
| `RpcRequest.kind` from `rpcServe` | `undefined` | the kind (0.2.1) |
| an RPC or scatter timeout | a plain `Error` naming 504 | an error named `TimeoutError` (0.2.1) |
| `scatterGather` with no `minOk` | waited for every target, 5 s | waits for one reply, 10 s (0.2.4) — pass `minOk: targets.length` for all |
| a lost consensus write (409 `superseded`) | a plain `Error` naming 409 | `SupersededError` (0.2.4) |

### Federated domains

A **domain** is one independently admitted mesh. Federation is one domain calling a service
another has explicitly *exported* to it — the two meshes never merge, and neither learns the
other's members.

These verbs drive **your own node**, which holds the domain's signing key and the partner's trust
bundle; the SDK never speaks the cross-domain protocol itself. The node must be started with
`with_federation_clients([...])` for a partner, or the verbs answer *no client is configured*.

```ts
const fed = agent.federation();

await fed.domain();                     // { configured: true, domain: "…", exports: [...] }
await fed.partners();                   // [{ domain, link: "ready", last_catalogue }]
await fed.catalog("partner.example");   // the LAST OBSERVED catalogue — no network
await fed.connect("partner.example");   // go and ask; returns the exports granted to us
const reply = await fed.call("partner.example", "invoice.status", "INV-42");
```

**Who the partner sees.** The credential names *the principal your bearer resolved to at your own
gateway* — never the node, never a service account. With no token model configured that principal
is `anonymous`, which is honest and usually not what you want in a partner's records.

**The partner's name matters.** Your node signs the name it was given for the partner into every credential, and the
partner refuses any name but its own. That, like a partner on another major release, arrives as `refused` with
`partner_status` 400 or 401 in the body and the partner's reason in the detail: a setting for your operator, not a retry. So is `catalogue` from
`connect`: the answer was not signed by the key your node holds for that partner, and nothing in it was relied on.

**Reading a refusal** — two fields, not the message:

```ts
import { DeliveryUnknownError, FederationError } from "mycelium-ts";

try {
  await fed.call("partner.example", "invoice.submit", body);
} catch (e) {
  if (e instanceof DeliveryUnknownError) {
    // The call MAY HAVE RUN. Not a failure — nobody can say. Retrying it retries the effect.
    console.warn("attempted via", e.attemptedVia);
  } else if (e instanceof FederationError && e.nothingWasSent) {
    await retryLater();                  // refused at our own gateway; nothing crossed
  }
}
```

`e.partnerStatus` and `e.partnerCode` are the HTTP status and the JSON-RPC code the partner answered with, `null` where no answer of it is behind the error;
a partner's edge that refused the credential or a catalogue request says so there. `e.attemptedVia` is on every refusal that names gateways.

`e.delivery` is `none` · `refused` · `completed` · `unknown`, and `e.sent` is false only
when no byte can have reached the partner. `unknown` is a gateway that went silent, or a partner that does not know itself. `{ repeatable: true }` on `call` states that *your* effect tolerates being run
twice — it is the only thing that lets a silent gateway be retried elsewhere, and it defaults to
`false`.

---

### Errors

Four gateway answers are thrown as typed errors. The three refusals are each an `Error` whose `message` is the
gateway's, naming the route to use instead; `SupersededError` is a lost consensus write. Any other non-2xx
answer to a write is an `Error` naming the method, path, status and response body. A tuple-space or blackboard payload, name or answer that is too long
is such an error (`400` or `413`), and the node's text names the limit.

| Error | Gateway answer | Thrown by | Fields |
|---|---|---|---|
| `ProtectedKindError` | `403 protected_kind` — `mcp.invoke`, `skill.invoke`, `llm.invoke` (and operator-listed kinds) on a raw mesh route; also the substrate's own kinds (`consensus.*`, `sys.*`) at every door that takes a kind, the reply kinds `rpc.result` / `bulk.result` when sent, and a hosted capability's `cap.invoke/…` ([what a scope admits](../docs/operations/rbac.md#2-scope-vocabulary-gateway-acls)); also `invoke.bulk`, and a hosted capability's `cap.invoke/…` on the send verbs and `mailbox` (call a component as a tool through `/mcp`). Stub-tested, not in the live suite | `rpcCall`, `scatterGather`, `emit`, `deliverEvent`, `emitSharded`, `emitReliable`, `rpcServe`, `onSignal`, `mailbox` | `kind` |
| `ProtectedKeyError` (0.2.2; reads since 0.2.10) | `403 protected_key` — a key in a namespace the substrate or a companion owns | `set`, `delete`, `setWithMinAcks`, `consistentSet`; `get`, `consistentGet`, `scanPrefix`, `keys` (a prefix inside a hidden namespace) | `key`, `status` |
| `ProtectedStreamError` (0.2.2; reads since 0.2.10) | `403 protected_stream` — a log stream under `cn/`, `wiki/`, `reason/` | `append`, `compactLog`; `scanLog`, `subscribeLog`, `subscribeLogGroup` (thrown before any entry) | `stream`, `status` |
| `ProtectedSlotError` | `403 protected_slot` — a consensus slot in a family a component or one of the substrate's own verbs proposes in (`cn/`, `clog/`, `electorate/`, `ae-seat/`, `lock/`, `leader/`, `consistent/`) | `crossGroupPropose` (thrown before anything is proposed) | `slot`, `status` |
| `IncompatibleNodeError` | another generation of the HTTP API ([above](#which-nodes-it-speaks-to)) | every verb but `health` | `sdkVersion`, `nodeVersion` |
| `SupersededError` (0.2.4) | `409 superseded` — the slot was decided for another value (a concurrent writer, holder or leader won) | `consistentSet`, `crossGroupPropose`, `distributedLock`, `electLeader` | `status` |

```typescript
import { ProtectedKeyError } from "mycelium-ts";

try {
  await agent.set("prompts/ai/chat", template);
} catch (e) {
  if (e instanceof ProtectedKeyError) console.log(e.key, "→", e.message);
  else throw e;
}
```

Before 0.2.2 `delete` threw `DELETE /gateway/kv failed: 403` and dropped the response body; it now
carries the body like every other verb.

---

## Running the tests

`npm test` runs the node-free suites, including `tests/contract.test.ts`, which pins every request and
response shape against the gateway's handlers with a mocked `fetch`. The live suite needs a node, and
runs in CI against one:

```sh
# Start a node: gossip on 9301, gateway on 9311 — the published binary (docs/guide/installation.md § The published
# node, no toolchain); from source, `GOSSIP_HTTP_PORT=9311 cargo run --bin mycelium -- --port 9301` instead
GOSSIP_HTTP_PORT=9311 mycelium --port 9301

cd mycelium-ts
npm ci
MYCELIUM_LIVE_REQUIRED=1 MYCELIUM_TEST_HOST=127.0.0.1 MYCELIUM_TEST_PORT=9311 MYCELIUM_COMPANIONS_PORT=9335 npx jest tests/live
```

## Gateway endpoint reference

| Method | Endpoint | Description |
|--------|----------|-------------|
| `advertiseCapability` | `POST /gateway/capability/advertise` | |
| `resolveCapability` | `GET /gateway/capability/resolve` | |
| `emit` | `POST /gateway/signal/emit` | |
| `onSignal` | `GET /gateway/signal/sse/{kind}` | SSE stream |
| `demand` | `GET /gateway/demand` | |
| `rpcCall` | `POST /gateway/rpc/call` | |
| `rpcServe` | `GET /gateway/rpc/serve/{kind}` | SSE stream |
| `rpcRespond` | `POST /gateway/rpc/respond` | |
| `serveTool` | `POST /gateway/mcp/provide` | SSE stream (`mcp:provide`) |
| `respondTool` | `POST /gateway/mcp/provide/respond` | |
| `scatterGather` | `POST /gateway/scatter` | |
| `get` | `GET /gateway/kv?key=K` | |
| `set` | `POST /gateway/kv` | |
| `delete` | `DELETE /gateway/kv?key=K` | |
| `keys` | `GET /gateway/kv/keys?prefix=P` | |
| `setWithMinAcks` | `POST /gateway/kv/quorum` | |
| `mailbox` | `GET /gateway/mailbox/{kind}` | SSE stream |
| `deliverEvent` | `POST /gateway/mailbox/deliver` | |
| `health` | `GET /health` | |
| `audit` | `GET /gateway/audit` | |
| `grantsIssued` | `GET /gateway/grants/issued/{request}` | |
| `stats` | `GET /stats` | |
| `consistentSet` | `POST /gateway/overlay/consistent/set` | |
| `consistentGet` | `GET /gateway/overlay/consistent/get` | |
| `distributedLock` | `POST /gateway/overlay/lock/acquire` | |
| *(lock release)* | `DELETE /gateway/overlay/lock/{id}` | |
| `electLeader`, `electLeaderReceipt` | `POST /gateway/overlay/elect` | |
| `append` | `POST /gateway/overlay/log/append` | |
| `scanLog` | `GET /gateway/overlay/log/scan` | |
| `compactLog` | `POST /gateway/overlay/log/compact` | |
| `subscribeLog` | `GET /gateway/overlay/log/subscribe` | SSE stream |
| `subscribeLogGroup` | `GET /gateway/overlay/log/group/subscribe` | SSE stream |
| `emitReliable` | `POST /gateway/overlay/emit_reliable` | |
| `federation().domain` | `GET /gateway/federation/domain` | `federation:read` |
| `federation().partners` | `GET /gateway/federation/partners` | `federation:read` |
| `federation().catalog` | `GET /gateway/federation/catalog/{domain}` | last observation, no network |
| `federation().connect` | `POST /gateway/federation/connect` | `federation:invoke` |
| `federation().call` | `POST /gateway/federation/call` | `federation:invoke` |
| `declareUnits` | `POST /gateway/units/declare` | `cap:write` — a unit file's capabilities, requirements and groups under one handle (plan Q2) |
| `artifacts().publish` | `POST /gateway/artifacts/publish` | `artifact:publish` — one already-signed catalogue line (plan A3) |

## What this does not establish

The SDK is a client of one gateway; it carries what the doors it calls carry, and nothing it does not send
([the adapter contract](../docs/reference/adapter-contract.md)):

- **No cancellation of running work, in general.** `A2aClient.cancel` reaches `tasks/cancel`, which records the task
  `canceled` and stops its work only on a gateway that mints `call:` mandates, where the provider's agent promised to
  stop; `tools/call` has no cancel; ending an `sseStream` generator closes
  the client's side only, and a dropped stream is not resumed.
- **Presenting a grant.** A grant's holder is the agent's node, so this SDK's client — a bearer, not the node — cannot
  present one: the supervisor's verbs are carried, the presenting side is the node's own (adopter-surface X3).
- **Identity is the bearer's.** The principal the gateway resolves is the token's; a `ClientSigner` adds the client's
  own signature, which the provider checks against the principal's current key.
- **A receipt names the gateway node's rung and nothing above it** — never replication, never a peer's state.
- **64-bit values are exact and the shapes match the gateway's** (0.2.0); what the gateway does not return — a
  provider's own record, a peer's durability — this SDK cannot show.
- **No session.** The SDK keeps nothing between calls.
- **The Eve loader runs no Eve runtime** (adopter-surface Y6). A tool's `execute` gets an empty context, the
  `agent.ts` model is read and not routed, and a slot the loader does not load is refused by name, never translated.
  The server `serveEveTools` runs decides nothing; the bridging node's `/mcp` door does. One Eve version is read,
  0.80.0. The rest is in [`examples/eve_weather/README.md`](../examples/eve_weather/README.md) § What this does not
  establish.
