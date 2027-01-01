# mycelium-py

Python SDK for [Mycelium](https://github.com/RichardTathata/mycelium) — **A fleet that grows the capabilities it lacks, under rules it can show it kept.**

Mycelium is an embedded library for agent fleets with no coordinator. Generic nodes install signed capabilities when demand goes unmet and re-heal what they declared when a provider dies. Where you configure an enforcement point, it checks authority before work runs and records what it decided; a recorded run replays.

Connects to a running Rust Mycelium node over loopback HTTP. No native extension —
gateway overhead depends on workload and deployment; see the [gateway benchmark](../benches/gateway_overhead.rs).
Choose and pin your node and SDK together using [installation and integration modes](../docs/guide/installation.md).

## Installation

No toolchain is needed. The node is a [published release](../docs/guide/installation.md#the-published-node), and
`mycelium init` writes a Python project that already runs an agent against it — the node, a declared unit, a write
the gateway refuses by scope ([the first hour](../docs/guide/tutorials/07-the-first-hour.md)):

With `mycelium` on your `PATH` (`install -m 0755 mycelium-<ver>-<arch>/mycelium /usr/local/bin/`, as the tutorial's
step 1 does):

```sh
TAG="v$(mycelium --version | cut -d' ' -f2)"             # the release your binary came from; the SDK pins to it
mycelium init my-fleet --template governed-call-py      # the project; pinned to the binary's release
pip install "https://github.com/RichardTathata/mycelium/archive/refs/tags/$TAG.tar.gz#subdirectory=mycelium-py"
cd my-fleet && MYCELIUM_BIN=mycelium python3 main.py
```

The fallback, for developing the SDK itself or pinning to an unreleased commit, is a checkout:

```sh
cd mycelium-py
pip install -e ".[dev]"
```

**Requires Python ≥ 3.10** and a running Mycelium node with `http_port` set.

### Where the node runs

The SDK talks to a node over HTTP. The node talks to the other nodes by itself, and from there on it asks for certificates:

| Your node runs | What it needs to start |
|---|---|
| on your own machine, with no node elsewhere | nothing more. It listens on `127.0.0.1`, and the project above is such a node |
| on several machines | a certificate for each. `mycelium init my-fleet --template lan-fleet` makes the whole fleet, with its CA |
| in a container of our image | `GOSSIP_ADVERTISE_ADDRESS`, the address the others reach it at, which is its name in the fleet; and a certificate for that address, in `[tls]` or `GOSSIP_TLS_CA_CERT_PEM`, `GOSSIP_TLS_CERT_PEM` and `GOSSIP_TLS_KEY_PEM` |

**Without a certificate a node does not start** as soon as its address, or that of its first contact, is not on its own machine. If
the network itself keeps strangers out, `GOSSIP_ALLOW_PLAINTEXT_MESH=1` says so. Whoever reaches the gossip port is then a member of
the fleet. `mycelium doctor node.toml` tells you beforehand whether the node would start
([what it needs](../docs/features/mesh-mtls.md#turn-it-on)).

Those certificates are for the nodes among themselves. Your program reaches the gateway on the node's own machine as before. From
another machine or container, the node needs `http_addr` and a token, and the SDK `token=` and, for HTTPS, `scheme="https"`
([below](#authentication-gateway-bearer)).

## Quick start

```python
import asyncio
from mycelium import MyceliumAgent

async def main():
    agent = MyceliumAgent("127.0.0.1", 8300)

    # Advertise a capability; drop the handle to retract it
    with agent.advertise_capability("compute", "gpu", attributes={"model": "A100"}):
        providers = agent.resolve_capability("compute", "gpu")
        print(providers)  # [{"node_id": "...", "ns": "compute", "name": "gpu", "attributes": {...}}]

        # Subscribe first: the node registers the subscription when the stream opens, and a
        # signal emitted before that is not delivered to it.
        signals = agent.on_signal("render-job")
        first = asyncio.create_task(anext(signals))   # opens the stream
        await asyncio.sleep(0.1)                      # let the node register it
        agent.emit("render-job", b"payload", scope="cluster")
        sig = await first
        print(sig.kind, sig.sender, sig.payload)
        await signals.aclose()

asyncio.run(main())
```

## API reference

### `MyceliumAgent(host, port, timeout, *, token=None, scheme="http", ca_file=None)`

| Parameter | Default | Description |
|-----------|---------|-------------|
| `host` | `"127.0.0.1"` | Gateway host |
| `port` | `7946` | HTTP port the Mycelium node listens on |
| `timeout` | `30.0` | Default request timeout (seconds). Unless you set it, `consistent_set`, `distributed_lock`, `elect_leader` and `cross_group_propose` wait 45 s: the gateway answers them within 39 s with the node's defaults, and a client that gives up first does not learn who won |
| `token` | `None` | Gateway bearer; `MYCELIUM_GATEWAY_TOKEN` when unset ([below](#authentication-gateway-bearer)) |
| `scheme` | `"http"` | `"https"` for a gateway serving TLS ([below](#reaching-a-gateway-over-tls)) |
| `ca_file` | `None` | PEM bundle of a private fleet CA to trust; verification stays on |

---

### Which nodes it speaks to

mycelium-py 1.x speaks to nodes of Mycelium 3.x. Before its first call a handle reads `api` from the node's public `GET /health`: the
generation of the HTTP API, a number that moves with a major version. Another generation is refused with `IncompatibleNodeError`, which names this
package's version and what the node said (`.node_version`), and nothing was sent. Where a node names no generation, the SDK
asks `GET /gateway/guarantees` for its version, and where the token may not read that (`fleet:read`) it says *older than 3.0*. `health()` is never
refused.

**Silence is no mismatch.** Where `/health` cannot be read, behind a proxy that keeps it back, say, or within 5 s, nothing is refused, and the call gives
its own error.

**One look serves a whole process.** An address is asked once, for every handle on it. After a connection that failed it is asked again, at most once in
5 s. A node that is replaced behind the same address while no connection fails is not noticed until your program starts again.

Every request says `User-Agent: mycelium-py/<version>`, for your logs. Anyone can send it, and no decision at a node rests on it.

---

### Authentication (gateway bearer)

A node with `gateway_auth_token` (or scoped tokens / OIDC) set answers every `/gateway/*` route
with `401` unless the request carries `Authorization: Bearer <token>`. Every handle in this
package takes `token=`; when omitted, the `MYCELIUM_GATEWAY_TOKEN` environment variable is used.
No token → no header (a loopback node with no token model is unchanged).

```python
agent = MyceliumAgent("10.0.0.5", 8300, token="…")          # explicit
agent = MyceliumAgent("10.0.0.5", 8300)                     # MYCELIUM_GATEWAY_TOKEN, if set
Wiki("10.0.0.5", 8300, "council", token="…")                # companions too — same option
```

The header rides the pooled clients *and* the dedicated SSE/stream clients (`on_signal`,
`rpc_serve`, `mailbox`, `subscribe_log*`, A2A streaming). Under scoped tokens the token must
carry the route's scope **by name** (`kv:read`, `mesh:write`, `wiki:read` / `wiki:write`, … — a
family wildcard such as `wiki:*` is refused by the node's `validate()`; the table is the node's
`docs/operations/rbac.md`). Since 0.2.4.

### Reaching a gateway over TLS

A gateway serving HTTPS — the node's own `gateway_tls` (`docs/operations/gateway-tls.md`) or a
TLS-terminating proxy in front of it — is reached with `scheme="https"`. Every handle takes it
(`MyceliumAgent`, `Wiki`, `TupleSpace`, `Blackboard`, `PromptSkillClient`, `ReasonClient`,
`Federation`, `Artifacts`; `A2aClient` takes a full URL, so the scheme is in it). The default is
`"http"`, so an existing loopback deployment is unchanged. Certificate verification — chain and
hostname — is **on** and has no off switch; a private fleet CA is trusted with `ca_file=` (in the
node-cert mode of `gateway_tls` that is the cluster CA's `ca-cert.pem`, whose certificate carries an
IP SAN, so connect by the IP it names). The file is read at construction and a missing one is
refused there; an empty `ca_file` means none, like `None`. The scheme is case-insensitive, and an
IPv6 host is bracketed for you (`"::1"` → `https://[::1]:9443`). Both options ride the pooled
clients and the dedicated SSE/stream clients.

```python
agent = MyceliumAgent("10.0.0.5", 9443, scheme="https", token="…")                      # system trust store
agent = MyceliumAgent("10.0.0.5", 9443, scheme="https", ca_file="mycelium-tls/ca-cert.pem")  # pinned fleet CA
a2a   = A2aClient("https://10.0.0.5:9443", ca_file="mycelium-tls/ca-cert.pem")
```

Since 0.2.9 — before it every handle hard-coded `http://`, so a TLS gateway was unreachable from
this package and the bearer travelled in cleartext off loopback. `mycelium.base_url(host, port,
scheme)` is the one place the URL is built.

**Who the provider sees (core v3 item 7).** A call this client makes through the gateway
(`rpc_call`, `scatter_gather`, `PromptSkillClient.call`, `/mcp` `tools/call`, A2A `send`) reaches the provider with a
node-attested caller context: the provider's `authorized_callers` judges *this client's principal*
(`token:<issuer>/legacy` for `gateway_auth_token`, `token:<issuer>/<name>` for a named token,
`token:<issuer>/#i` for the i-th positional scoped token, `oidc:<idp issuer>/<sub>` for a JWT,
`anonymous` with no token; `<issuer>` is the gateway's `gateway_identity_issuer` or its node id) — never
the gateway node. Raw emissions (`emit`, shard emit, mailbox deliver) carry no principal and cannot reach
an RPC provider as the node. On the serving side, `rpc_serve` requests
carry it as `RpcRequest.caller` (`{"principal", "via", "scopes", "attested"}`; `None` for a direct
in-mesh call). Two new gateway refusals, both meaning "the node will not impersonate": HTTP `412` /
JSON-RPC `-32021` `provider_without_caller_context` (a target you named whose caller-context marker the
gateway does not hold: not yet arrived — retry — or a node that predates item 7 — upgrade it; where the gateway chooses the provider, `/mcp`, `/a2a` and the
LLM doors pass such a provider over and answer their "no provider" instead, #802) and `-32020`
`caller_context_missing`. The `A2aClient` sends its `token` on `/a2a` too; without one the skill
sees `anonymous`. Operator page: `docs/operations/rbac.md` §7.

### Capability advertisement

#### `advertise_capability(ns, name, *, interval_secs, attributes, authorized_callers) → CapabilityHandle`

Advertises a capability on the mesh. Re-asserted every `interval_secs` so late joiners
discover it. Returns a `CapabilityHandle`; call `.drop()` or use as a context manager to retract.

```python
handle = agent.advertise_capability(
    "compute", "gpu",
    interval_secs=30,
    attributes={"model": "A100", "vram_gb": 80},
    authorized_callers=["orchestrator"],  # empty = unrestricted
)
handle.drop()  # tombstones the KV entry

# or
with agent.advertise_capability("compute", "gpu") as h:
    ...  # live inside the block
```

#### `resolve_capability(ns, name, *, caller_id) → list[dict]`

Returns all live providers matching `(ns, name)`. Pass `caller_id` to respect
`authorized_callers` restrictions.

```python
providers = agent.resolve_capability("compute", "gpu", caller_id="orchestrator")
# [{"node_id": "127.0.0.1:57001", "ns": "compute", "name": "gpu", "attributes": {...}}]
```

#### `demand(ns, name) → DemandStatus`

Returns demand pressure: `DemandStatus(ns, name, providers, requirers, demand_pressure)`.
`demand_pressure > 1.0` signals a supply gap.

#### `declare_units(toml_text, *, interval_secs=30, lease_secs=None)` / `declare_from(path, **kwargs) → UnitHandle`

Hands a unit file's text to the node, which validates it and declares its capabilities,
requirements and groups under one handle. Hosting sections (`[hosts]`, `[[presence]]`,
`[[activation]]`, `[[serve]]`) are refused (422); `[[lane]]`, `[[mandate]]`, `[[rule]]` come back in
`not_enforced`.

```python
with agent.declare_from("units/matcher.toml") as unit:   # a food co-op's matcher unit
    print(unit.principal, unit.declared, unit.not_enforced)
# drop() on exit retracts the whole unit
```

See [guide 10 — Declaring a unit file](../docs/guide/10-language-bridges.md#declaring-a-unit-file-from-python-or-typescript).

---

### Signal mesh

#### `emit(kind, payload, *, scope) → bool`

Fires a signal into the mesh.

- `scope`: `"cluster"` (default), `"group:NAME"`, or `"node:IP:PORT"`
- Returns `True` if queued for gossip; `False` if the gossip shard was full (local delivery still occurred).

#### `on_signal(kind) → AsyncIterator[Signal]`

Async generator yielding admitted signals of `kind` as SSE events.

```python
async for sig in agent.on_signal("render-job"):
    print(sig.kind, sig.sender, sig.payload, sig.nonce)
    break
```

`Signal` fields: `kind: str`, `sender: str`, `payload: bytes`, `nonce: int`.

---

### Presenting a mandate (Boundary H, A1)

A gateway with an execution authority establishes a mandate you present, so policy rules that require one
can be satisfied. You hold a grant signed by the appointing authority, and sign a possession proof with your
own key over the exact request bytes. A `ClientSigner` holding your key does it
(`prove_possession(grant, operation, resource, arguments)`); the bytes are `mandate_request_bytes` inside
`possession_payload`, signed for one fleet and pinned by `tests/fixtures/possession/vector.json`:

```python
from mycelium import A2aClient, ClientSigner

# client-fleet-dispatcher.json: whom the certificate names and the id of its fleet, written by `mycelium tls issue`
signer = ClientSigner.from_client_file(key_pem, open("client-fleet-dispatcher.json").read())
mandate = signer.prove_possession(grant, "skill.invoke", "skill:depot/dispatch", {"text": message})
client.send("depot/dispatch", message, mandate=mandate)
```

### A service's own key: signed calls and its own grants

A service with a client certificate (`mycelium tls issue --client <name> --issuer <issuer>`, published at
`POST /gateway/identity/client-cert`) signs every call with its key: give the clients its `ClientSigner`
(`pip install 'mycelium-py[sign]'`). **A signer signs for one fleet**: `from_client_file` reads the principal and the fleet's id from the
`client-<issuer>-<name>.json` that `tls issue` writes beside the key, and `ClientSigner(key, principal, fleet_id)` takes them as
they are. The certificate lasts a year: the operator
[renews it](../docs/operations/cert-rotation.md#once-a-year) and publishes it again, and the service keeps its key. Never ask a gateway for the id: it could name another fleet. What is
signed for no fleet is refused `request_malformed`. `McpClient(url, signer=…).call_tool(name, arguments)` sends a `tools/call` to
`/mcp` with `params._meta.cs`/`cn`; `A2aClient(url, signer=…)` signs every `send` and `stream`. A tool that needs a
grant is called under one the service holds:

```python
from mycelium import ClientSigner, McpClient

signer = ClientSigner.from_client_file(key_pem, open("client-fleet-forecaster.json").read())
mcp = McpClient("https://gw:8300", token=token, signer=signer)
asked = mcp.request_grant("weather.forecast", {"city": "Lyon"})   # POST /gateway/grants/request (mcp:invoke)
answer = mcp.wait_for_grant(asked["request"])                     # GET /gateway/grants/request/{request}
mcp.call_tool("weather.forecast", {"city": "Lyon"}, grant=answer["grant"])   # possession proved for this call
```

`wait_for_grant` raises `GrantNotIssuedError` naming the state a request ended in (`refused`, `revoked`,
`expired`, or `pending` on timeout), and ends within its timeout. A grant binds the arguments' RFC 8785 digest — the
same in Python, TypeScript and the gateway since identity-and-lifecycle I3 — so a float in exponent form binds. A
number of magnitude 2**53 or more cannot be bound exactly: `arguments_digest` raises `ValueError`, the request door
answers `400 unsafe_integer`, and a call presenting a grant over it is refused at the gateway and the provider
(`MandateRefusal::UnsafeInteger`); send it as a string.

**Refusals, and which to retry.** A refused `tools/call` raises `ActionRefusedError` for the evaluator's three answers
(`.reason`: `action_denied` is final; `authority_not_established` means nobody decided — a grant not yet established,
a revoked or used one, or a possession proof that did not verify; `evidence_not_recorded` is worth a retry) and
`McpError` otherwise, with the provider's reason in `.reason`, and in `.mandate_cause` why it did not take the call's own mandate (`barred`: the call may have been cancelled, and did not run). Reasons: `client_key_unknown` (the gateway has not read
the certificate yet — retry), `client_key_superseded`, `client_signature_wrong_fleet`, `client_signature_invalid`, `client_signature_unsafe_integer`
(final). A replayed `cn` is dropped unanswered, so it surfaces as a timeout. The grant door refuses with an HTTP
status, raised as `httpx.HTTPStatusError` whose JSON body names `error`: `not_a_client_holder` (publish the
certificate first), `too_many_pending` (retry after an answer or an expiry), `not_durable` (retry), `no_provider`.
A possession proof the gateway cannot verify is reported as `WrongHolder` inside `authority_not_established` — a
wrong key and a proof over other arguments look the same to the gateway, which sees only the proof.

### The supervisor's grants, and a task's lifecycle (0.2.13)

`grants_pending()` reads `GET /gateway/grants/pending` (`grant:read`) — every unanswered request this node holds — the records gossip, so the fleet's, not only this node's agents' —
oldest first — and `grant_decide(record, "issue" | "refuse", ttl_secs=…, reason=…)` posts the answer to
`POST /gateway/grants/{agent}/{request}` (`grant:issue`), `record` a row of `grants_pending()` or a `grant_request`
event: the decision **names what it was made on** — the record's tool, resource, digest and expiry
(`shown_from_record`) — and the node refuses it if its own record says otherwise (`decision_names_another_request`).
Issuing is itself an action the node's evaluator decides,
so a refusal is the route's 403, and 409 `not_a_member` names an agent on no member node this gateway knows. `grants_issued(request)` says what became of a
request, one row for each holder (`live`, `ended`, `revoked`, `barred`, `issued_elsewhere` …), for a supervisor about to revoke. Two refusals of an issue are not for a retry:
`malformed_request_id` and `revocation_key_taken`; after the second the agent asks again. A node's
grant is presented by its holder, the agent's node; a client's own grant by the client (above). `grant_revoke(agent, request, reason=…)` revokes at the issuing
node, and `grants_stream()` is the requests as they come (an async iterator of `grant_request` and `grant_answered`
events). **Pass `signer=` (a `ClientSigner`) to both verbs: the gateway refuses a decision without one**
(403 `decision_unsigned`, whichever scope the bearer holds). The decision is then signed: the node records the signer as its actor, so the client's own bearer needs only `grant:relay`; the addressed node
is read from `GET /health` unless `node=` is given, and `agent` is the holder's principal as the pending list names it.
A signed decision is refused 403 `decision_wrong_fleet`, `not_the_decider`, `decision_retargeted`, `decider_lacks_scope` or `stale`, and 409
`not_addressed_here`. `A2aClient.get_task(id)` and `cancel(id)` are `tasks/get`
and `tasks/cancel`: the task as the node holds it, readable and cancellable by the identity that created it; a
cancel records the task `canceled`, which its send, its stream and `get_task` then read too, and stops the work only on a
gateway that mints `call:` mandates and where the provider's agent promised to stop; a terminal task raises
`A2aError` (adopter-surface X7, the adapter contract). A `send` whose task was cancelled raises `TaskCanceledError`
(an `A2aError`, `code` `0`, `task_id`), never `""`; a send or stream whose cancel was not recorded, or whose outcome the
gateway does not know, gets the cancel's `-32603` (`A2aError`; `.reason` is `cancel_not_standing` where the cancel is made and another member writes over its record: cancel again) or a final event with no `status` (engineering review
ER26).

### A refused signal stream is an error you can catch (0.2.14)

`on_signal` checks the response before it reads events, as `rpc_serve` has since 0.2.12: a stream the gateway refuses
raises `httpx.HTTPStatusError` — a companion's kind (`blackboard.*`, `tuple.*`, `wiki.*`) needs the family's `:read`
on the signal streams from mycelium v2.39.0 (`mycelium-py` 0.2.14) — and a protected kind raises `ProtectedKindError`. Earlier
versions surfaced any `403` there as httpx-sse's content-type `SSEError`. `mailbox` checks the same way from 0.2.16.

The gateway also answers `403 protected_kind` — `ProtectedKindError` here —
for **the substrate's own kinds** at every door that takes a kind (`on_signal`, `mailbox`, `rpc_serve`, `emit`,
`rpc_call`, `deliver_event`, …): `consensus.propose`, `consensus.vote`, `consensus.commit`, `consensus.nack`,
`sys.explain`, `sys.replica-sync.v1`, `invoke.bulk` and anything starting `consensus.` or `sys.`; for the reply
kinds `rpc.result` and `bulk.result` when sent (answer a served request with `rpc_respond`); and, on `on_signal`,
`mailbox` and the send verbs, for a hosted capability's `cap.invoke/…` (call a component as a tool through
`McpClient`). Name your own kinds outside those prefixes. These cases are stub-tested here, not in the live suite
([what a scope admits](../docs/operations/rbac.md#2-scope-vocabulary-gateway-acls)).

### The causal fields (0.2.13)

Every verb that starts governed work takes `correlation=` (the run's id, one key segment) and `parent=` (the content
hash of the record this call depends on): `A2aClient.send`/`send_subscribe`, `PromptSkillClient.call`,
`Federation.call` and `MyceliumAgent.set`, whose `KvReceipt` echoes them. They ride in the request body's `_meta`
(the application payload, never a header) and onto every evidence record the gateway writes for the call;
`mycelium explain --correlation <id> <evidence.log>` reads the run back as one chain. A malformed value is refused
(`request_malformed`, `400` on `set`). Substrate X4, `docs/features/causal-records.md`.

```python
client.send("depot/dispatch", message, correlation="run-7", parent=decision_hash)
```

### RPC

#### `rpc_call(target, method, payload, *, timeout_secs) → bytes`

Blocking point-to-point RPC call. Raises `TimeoutError` if no reply arrives, and `CalleeRestartedError`, a
`TimeoutError` too, if the target restarted meanwhile. Either way the call may have run.
`CalleeBusyError` says that the target was full and did **not** run it: send it again after a pause, longer each time. The SDK has no call that does so by itself.
`CalleeRefusedError` says that the target's node refused the call, with its `reason`: nothing ran, unless `may_have_run` is true (the call was stopped while it ran).

```python
result = agent.rpc_call("127.0.0.1:57001", "echo", b"hello", timeout_secs=5)
```

#### `rpc_serve(kind) → AsyncIterator[RpcRequest]`

Async generator yielding incoming RPC requests of `kind`. For each request, call
`rpc_respond` to complete the round-trip.

```python
async for req in agent.rpc_serve("echo"):
    agent.rpc_respond(req, req.payload + b"-reply")
```

`RpcRequest` fields: `kind: str`, `nonce_hex: str`, `sender: str`, `payload: bytes`.

#### `rpc_respond(request, result)`

Sends a reply to an in-flight RPC request.

#### `schedule_runs(decl, on_status=None) → AsyncIterator[ScheduleRun]` / `schedule_ack(run, error=None)`

Declare a `[[schedule]]` through the gateway and receive its runs (adopter-surface Y12, scope `schedule:run`). The node
this agent is connected to stands in the schedule's holder band while the stream is open, so it must match `holders`:

```python
from mycelium import ScheduleDeclaration

band = agent.advertise_capability("ledger", "closer", interval_secs=5)  # put the node in the band
decl = ScheduleDeclaration("close-day", 86_400, ("ledger", "closer"), on_missed="run_once")
async for run in agent.schedule_runs(decl):
    close_the_day(run.operation_id)  # the key every effect of the run carries
    agent.schedule_ack(run)          # or schedule_ack(run, error="…") for the work's failure
```

Answer every run within one period. A run you never answer — the stream closed, the process went away — is traced
`unacknowledged` and its slot is not recorded, so the next holder decides it. A second answer, or one from another
principal, raises `UnservedRunError`; a declaration the loader refuses, or an id the node already runs, raises
`ScheduleRefusedError` — as is a static token on a gateway without a fleet-wide `gateway_identity_issuer`
(`issuer_not_fleet_wide`). A client that stays connected but stalls makes its node stand down for ten periods so another
node holds; `on_status` is told why a stream hands out nothing (`not_eligible`: the node does not match `holders`;
`warming_up`; `not_holder`; `stood_down`). A partition runs a slot on each side under one key: carry `operation_id` to
a destination that deduplicates. Values are written as TOML basic strings (`toml_basic_string`).

`schedule_last(id)` (0.2.16) answers your own schedule's last run as the connected node has it — a list of
`{"node", "slot", "period_ms", "phase_ms"}`, one per node that has held it, empty before the first acknowledged
run. It is the read: `get("sched/…")` raises `ProtectedKeyError`. The entry is an unsigned record any
admitted member can write or tombstone, reported as the node stores it: use it to observe, not as proof that a slot
ran. It carries every parsable entry, including ones the schedule loop ignores (another period or phase, or more than
64 slots ahead).

#### `scatter_gather(targets, method, payload, *, min_ok, timeout_secs) → list[dict]`

Fan-out RPC to multiple targets; waits for at least `min_ok` replies. Raises `TimeoutError`
if the threshold is not met. `min_ok` defaults to **1** — the gateway's own default, and `mycelium-ts`'s
since 0.2.4: the call returns at the first reply and the other targets are cancelled. Pass
`min_ok=len(targets)` to hear from every target. `timeout_secs` defaults to 10.

```python
replies = agent.scatter_gather(
    ["127.0.0.1:57001", "127.0.0.1:57002"],
    "vote",
    b"proposal",
    min_ok=2,
    timeout_secs=5,
)
# [{"sender": "127.0.0.1:57001", "result": b"yes"}, ...]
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

```python
async for call in agent.serve_tool("lookup", {"type": "object", "properties": {"q": {"type": "string"}}},
                                   description="Look a thing up"):
    await agent.arespond_tool(call, {"found": find(call.arguments["q"])})
    # or: await agent.arespond_tool(call, error="nothing found")   (respond_tool: the blocking form)
```

Leaving the loop closes the stream: the node withdraws the tool, and a call you held is answered an
error. Calls come one at a time; the node stops waiting for an answer after 25 s (`cancel`,
`timed_out`). A new `serve_tool` of the name by the same principal takes the name over (a reconnect
after a dropped connection): the old stream ends. When the node ends a stream the loop raises
`ToolWithdrawnError` (`.reason`: `taken_over`, `superseded`, `overflowed`, `shutting_down`, or
`stream_ended` when the connection closed) — reconnect by calling `serve_tool` again. A name another
node provides, or another principal holds on the node, raises `ToolNameHeldError` (`409`); your own
open still in flight `ToolNameSettlingError` (`409`, retry); other refusals `ToolProvideRefusedError`
(`400`, `413`, `429` — at most 16 streams per principal, 256 per node, 60 opens a minute — `503`) or `ToolProvideForbiddenError` (`403`: the scope
missing, or another principal's call). `respond_tool` raises `UnknownToolCallError` for a call
answered, cancelled or ended. With `stops_on_cancel=True` you declare that you stop a call's work on
its `cancel` (`call.cancelled`, seen while the loop waits for the next call, so run the work as a
task); without it, a call under a cancellable rule is refused before it reaches you.

### KV store

```python
rcpt  = agent.set("my/key", b"value")      # write + gossip → KvReceipt (rung 1; rung 2 as .local_durability)
val   = agent.get("my/key")               # → bytes | None
agent.delete("my/key")                    # tombstone + gossip
keys  = agent.keys(prefix="my/")          # → list[str]
data  = agent.scan_prefix("my/")          # → dict[str, bytes]
```

All writes are gossiped to peers with last-write-wins (HLC) semantics.

These routes write **application keys**: your own namespaces, plus `ckpt/`, `ckptw/`, `manifest/`, `schemas/` and an application's `agent/{node}/provision/…` report. Every other namespace in [`src/lib.rs` § KV namespace ownership](https://github.com/RichardTathata/mycelium/blob/main/src/lib.rs) is owned — including names an application might take for its own, such as `agent/`, `tools/`, `facts/`, `knowledge/`, `svc/`, `comp/`, `tuple/` and `rights/`.
A key in a namespace the substrate or a companion owns — `sys/`, `grp/`, `cap/`, `prompts/`, `log/`,
`mailbox/`, … — is refused: `set`, `delete`, `set_with_min_acks` and `consistent_set` raise
`ProtectedKeyError`, whose message names the route that writes it ([Errors](#errors)).

**Reads are application keys only as well ([the gateway's rules](../docs/features/http-gateway.md#what-it-guarantees-and-what-it-does-not)).** `get`, `consistent_get` and `scan_prefix` raise it too, and `keys` for a prefix inside a namespace whose names the gateway hides (`grant/`, `mailbox/`, `audit/`, `sys/audit/`, `sys/audit-checkpoint/`, `sys/client-cert/`, `mandate/`, `rights/`, `sched/`, `call/`); `keys` otherwise lists names without those, and without a component's log streams' (`log/cn/`, `log/wiki/`, `log/reason/` and the same three under `clog/`; a prefix inside one raises it too). The message names the route that reads the namespace — `GET /gateway/audit` for the audit trail,
`GET /gateway/grants/pending` for grants.

#### `set_with_min_acks(key, value, min_acks, *, timeout_secs=5.0) → int`

Write `value` and wait for peer acknowledgements. Since the substrate's item 1 PR 4b the gateway **asks** each peer whether it holds the operation, so this now succeeds: `acks_received` counts peers whose store holds this exact write and whose WAL `fdatasync` returned `Ok`. Peers that do not answer are reported as **unknown**, never as "did not persist" — a timeout is not evidence the write failed.
With `min_acks=0` it is an ordinary local write and returns `0`. Returns the peer count on success; raises
`TimeoutError` on timeout.
The write is **not** rolled back on timeout.

```python
# Wait for 2 peers to confirm before continuing.
n = agent.set_with_min_acks("config/endpoint", b"https://api.v2/", min_acks=2)
print(f"{n} peers confirmed")

# Immediate local-only write (no peer confirmation required).
agent.set_with_min_acks("key", b"value", min_acks=0)
```

---

### Mailbox (Actor/Event delivery)

#### `deliver_event(target, kind, payload)`

Delivers a mailbox event to `target`'s mailbox at key
`mailbox/{target}/{kind}/{hlc_ts}/{sender}`. Gossiped to all peers; at-least-once — the event stays in the KV until it is
delivered.

```python
agent.deliver_event("127.0.0.1:57001", "task.result", b"done")
```

#### `mailbox(kind) → AsyncIterator[MailboxEvent]`

Streams events of `kind` addressed to this node. Events are delivered in HLC-causal
order and tombstoned on delivery (won't reappear after a restart).

```python
async for event in agent.mailbox("task.result"):
    print(event.sender, event.kind, event.payload)
```

`MailboxEvent` fields: `kind: str`, `sender: str`, `payload: bytes`.

---

### Introspection

```python
agent.health()  # → {"status": "ok", "api": 3, "node_id": "...", "persistence": {...}, "certificate": {...}}: the whole answer
agent.node_id   # → "IP:PORT" — this node's id, read once from /health and cached (since 0.2.6)
agent.stats()   # → {"node_id": "...", "store_entries": N, "dropped_frames": N}
```

#### `audit(*, node=None, limit=None) → dict`

`GET /gateway/audit` (`audit:read`, a node built with `compliance`): the audit streams this node holds. A record's `standing` says whether it
counts, on what basis, and why not ([the table](https://github.com/RichardTathata/mycelium/blob/main/docs/operations/audit.md#3-verifying-evidence)):

```python
from mycelium import audit_stands

for stream in agent.audit(limit=100)["streams"]:
    print(stream["node"], stream["standing"])              # {"attested:current_key": 98, "unattested:key_stolen": 2}
    for r in stream["records"]:
        if not audit_stands(r):
            print(r["seq"], r["standing"]["why"])
```

---

### Consistency & Ordering Overlay

Opt-in strong guarantees layered on top of the epidemic substrate. Requires a node built with the
`consensus` feature — on by default, so the plain `mycelium` binary qualifies (`MYCELIUM_ROLE` is only a
`three_node_demo` role switch).

#### Receipts — what an acknowledgement proves (and what it does not)

Every write verb here answers a question, and **the four questions are different facts, not degrees
of confidence on one scale**. Nothing infers a higher rung from a lower one:

| Rung | Question | What reports it from Python |
|---|---|---|
| 1 | did *this node* apply it? | `set` returning a `KvReceipt` (its `operation_id`) |
| 2 | did *this exact write* cross that node's persistence barrier? | `KvReceipt.local_durability` for `set`; `CommitResult.local_durability` for the consensus verbs |
| 3 | do named, distinct **peers** hold it on disk? | `set_with_min_acks` |
| 4 | did a **destination** commit the business change? | not a KV verb — an effect adapter's receipt |

Applied is not on-disk. On-disk on one node is not replica sync. Three replicas are not a
destination commit. The full argument is [guide 18](../docs/guide/18-contracts-and-receipts.md);
what matters at the SDK boundary is that the fields below are already this vocabulary.

```python
rcpt = agent.set("config/endpoint", b"https://api.v2/")   # since 0.2.5: the receipt, not None
rcpt.operation_id        # rung 1: the write's stable identity on the gateway node
rcpt.local_durability    # rung 2: "on_disk" | "buffered" | "not_configured" | "failed" | "unknown" (None on a pre-v2.16.0 gateway)
rcpt.on_disk             # True ONLY for "on_disk"

res = agent.consistent_set("config/endpoint", b"https://api.v2/")

res.local_durability     # rung 2: "on_disk" | "buffered" | "not_configured" | "failed" | "unknown"
res.on_disk              # True ONLY for "on_disk" — the one state that establishes durability
res.local_durability_error   # why, when it is "failed"
res.local_durability_detail  # which wait ran out, when it is "unknown"
```

Read each state precisely, because each is a different operational fact:

- **`on_disk`** — the forced `fdatasync` returned. Durability established.
- **`buffered`** — the log took it and the bytes are in the OS page cache: it **survives a process
  crash and is lost to a power failure**. Not a softer way of saying `on_disk`.
- **`not_configured`** — that node has no persistence. Nothing was promised, so nothing is claimed.
  Not a failure, and not on disk.
- **`failed`** — durability was **not established**. That is not the same as *the record is
  absent*: the log writes before it syncs, so the bytes may or may not be there and a replay may
  restore them. Nothing is promised in either direction.
- **`unknown`** — that node's log **had not answered** when the write stopped waiting for it. The record may be on disk,
  or reach it later. Neither durable nor failed: `local_durability_detail` says which wait ran out.

**A timeout is not a negative.** `set_with_min_acks` raising `TimeoutError` means fewer peers
*answered* in time — unreachable, mid-restart, or already holding a newer value all look the same
from here. The write was applied locally and gossiped either way, and **is not rolled back**; do not
retry it on the strength of a timeout. The same rule crosses a domain boundary as
`DeliveryUnknown` in `mycelium.federation`.

#### `consistent_set(key, value)` / `consistent_get(key) → bytes | None`

Ballot-serialized (consensus-durable) write: runs a consensus round before writing. Of two concurrent
writes of different values to one key, at most one succeeds; the other raises `SupersededError` (409
`superseded`, 0.2.8 — still an `httpx.HTTPStatusError`) or times out (504), and a timeout does not mean its value
lost — read the key (substrate ≥ 2.30.0). `cross_group_propose`, `distributed_lock` and `elect_leader` raise
`SupersededError` the same way. `consistent_get` is a local read
and may lag by up to one anti-entropy round.

```python
rcpt = agent.set("config/endpoint", b"https://api.v2/")   # since 0.2.5: the receipt, not None
rcpt.operation_id        # rung 1: the write's stable identity on the gateway node
rcpt.local_durability    # rung 2: "on_disk" | "buffered" | "not_configured" | "failed" | "unknown" (None on a pre-v2.16.0 gateway)
rcpt.on_disk             # True ONLY for "on_disk"

res = agent.consistent_set("config/endpoint", b"https://api.v2/")
val = agent.consistent_get("config/endpoint")  # → b"https://api.v2/"
res.local_durability   # "on_disk" · "not_configured": that node promises nothing · "failed": committed, but
                       # that node's WAL append failed (its peers repair it after a restart)
```

`consistent_set` and `cross_group_propose` return a `CommitResult`. The commit is cluster-wide either
way: `local_durability` is the *gateway node's* disk, the same receipt the Rust API reports. The result has no
truth value — `if res:` raises `TypeError` — because "committed", "on disk" and "nothing was promised" are three
questions.

**`cross_group_propose` proposes on application slots only ([the gateway's rules](../docs/features/http-gateway.md#what-it-guarantees-and-what-it-does-not)).** A
slot in a family a component or one of the substrate's own verbs proposes in — `cn/` (a commitment's award),
`clog/` (a consumer group's claim), `electorate/`, `ae-seat/`, `lock/`, `leader/`, `consistent/` —
raises `ProtectedSlotError` ([Errors](#errors)) before anything is proposed; its message names the route to use
(`distributed_lock`, `elect_leader` and `consistent_set` for the last three).

#### `distributed_lock(name, *, ttl_secs=30) → LockGuard`

Acquires a named cluster lock via consensus. Returns a `LockGuard`; use as a context
manager or call `.release()`. The `.token` field is a monotonic fencing token.

```python
with agent.distributed_lock("job-42", ttl_secs=30) as lock:
    print("fencing token:", lock.token)
    # exclusive work here
# released automatically on __exit__

# async context manager also available:
async with agent.distributed_lock("job-42") as lock:
    ...
```

#### `elect_leader(group) → str`

One-shot election for `group`. Returns the elected node's `"ip:port"` string.
All nodes calling concurrently converge on the same winner.
Since substrate 2.32.0 the leadership is **leased** (30 s): the leader keeps it by calling again (every
~10 s); a leader that stops — or dies — is no longer reported once the lease lapses. The gateway route
also takes `"permanent": true`, and `DELETE /gateway/overlay/elect/{group}` steps down;
this SDK does not wrap either yet.

```python
leader = agent.elect_leader("shard-0")
if leader == agent.node_id:   # this node's id, read once from /health and cached
    start_serving()
```

#### `elect_leader_receipt(group, *, ttl_secs=None) → Leadership`

The same election, and **until when** it holds. The lease that was decided can have begun with an earlier call, so a leader
that counts from its own call can outlast it. `Leadership.deadline` is on `time.monotonic()` and not past the lease's end,
unless the gateway node's clock was set back while it answered, or your machine slept since; `seconds_left` and `is_over` read it. `epoch` is the fencing token, `basis` is `"decided"` or `"observed"`. Needs a 3.0.0
gateway. With an older one it raises `RuntimeError`, after the election: the gateway's node may have become the leader all the same.

```python
l = agent.elect_leader_receipt("shard-0", ttl_secs=30)
while l.leader == agent.node_id and not l.is_over:
    serve_one(fence=l.epoch)
    if l.seconds_left < 20:
        l = agent.elect_leader_receipt("shard-0", ttl_secs=30)   # renew
```

#### `append(stream, value) → int`

Appends `value` to the named log stream. Returns the HLC timestamp (use as a cursor
for `scan_log` or `subscribe_log`).

```python
hlc = agent.append("events", b"order-placed")
```

#### `scan_log(stream, *, from_hlc=0, to_hlc=2**64-1) → list[LogEntry]`

Range scan over a log stream. Returns `LogEntry(hlc, value)` objects sorted by HLC.

**Application streams only ([the gateway's rules](../docs/features/http-gateway.md#what-it-guarantees-and-what-it-does-not)).** A stream under `cn/`, `wiki/` or
`reason/` belongs to a component, and the gateway does not read it through the log routes: `scan_log`,
`subscribe_log` and `subscribe_log_group` raise `ProtectedStreamError` ([Errors](#errors)), the two subscriptions
before yielding anything. Read a trace with `ReasonClient.trace(run_id)`; a commitment's records and a wiki's
proposals are read in process, by the application that embeds the component.

```python
entries = agent.scan_log("events")                   # full log
recent  = agent.scan_log("events", from_hlc=cursor)  # since cursor
```

#### `compact_log(stream, before_hlc)`

Tombstones all entries with `hlc < before_hlc`. Gossips the tombstones to peers.

A stream under `cn/`, `wiki/` or `reason/` belongs to a component (the commitment net, a wiki,
`mycelium-reason`): `append` and `compact_log` raise `ProtectedStreamError` for it ([Errors](#errors)).

```python
agent.compact_log("events", checkpoint_hlc)
```

#### `subscribe_log(stream, *, since_hlc=0) → AsyncIterator[LogEntry]`

Live SSE subscription. Yields new entries as they arrive, starting from `since_hlc`.

```python
async for entry in agent.subscribe_log("events"):
    print(entry.hlc, entry.value)
```

#### `subscribe_log_group(stream, group) → AsyncIterator[LogEntry]`

Consumer-group subscription: at most one consumer per group processes an entry at a time.
The offset is persisted in the gossip KV so any node can take over if the holder fails.

**The stream ends, without an error, when the consumer's lease does** (a renewal that did not come through in time, a lost
claim, a node that shuts down), so a worker subscribes again. For up to 30 s after a renewal was cut off nobody may hold the claim,
and no entry is delivered. The position moves when the gateway hands an entry to the connection: one lost on the way to you is
not sent again. An error of your
handler, or a refusal such as a 401, leaves the loop below; the entry in hand is not sent again either.

A client that vanishes without closing its connection holds the claim until the gateway's system gives the connection up, on Linux
about 15 minutes by default, and the position moves past what is sent to it meanwhile.

```python
while True:
    async with contextlib.aclosing(agent.subscribe_log_group("events", "workers")) as entries:
        while True:
            try:
                entry = await anext(entries)
            except (StopAsyncIteration, httpx.TransportError):  # the end, or a connection that failed; a refusal goes out
                break
            process(entry)  # outside the try: its errors go out
    await asyncio.sleep(1)
```

#### `emit_reliable(target, kind, payload=b"", *, timeout_secs=5) → str`

Sends `payload` to `target` and waits for an explicit application-level ACK
(the receiver calls `rpc_respond`). Returns `"acknowledged"` or `"timeout"`.

```python
ack = agent.emit_reliable("127.0.0.1:57001", "task.assign", b"payload")
if ack == "timeout":
    retry_or_fail()
```

#### Dataclasses

```python
from mycelium import LogEntry, LockGuard

# LogEntry
entry.hlc    # int — HLC timestamp, use as cursor
entry.value  # bytes

# LockGuard
guard.guard_id  # str — opaque ID used to release via HTTP
guard.token     # int — monotonic fencing token (consensus ballot)
guard.release()           # sync release
await guard.arelease()    # async release
```

### Federated domains

A **domain** is one independently admitted mesh. Federation is one domain calling a service
another has explicitly *exported* to it — the two meshes never merge, and neither learns the
other's members.

These verbs drive **your own node**, which holds the domain's signing key and the partner's trust
bundle. The SDK never speaks the cross-domain protocol itself; the node must be started with
`with_federation_clients([...])` for a partner, or the verbs answer *no client is configured*.

```python
fed = agent.federation()

fed.domain()                       # {"configured": True, "domain": "…", "exports": [...], …}
fed.partners()                     # [{"domain": …, "link": "ready", "last_catalogue": [...]}]
fed.catalog("partner.example")     # the LAST OBSERVED catalogue — no network
fed.connect("partner.example")     # go and ask; returns the exports granted to us
reply = fed.call("partner.example", "invoice.status", "INV-42")
```

**Who the partner sees.** The credential names *the principal your bearer resolved to at your own
gateway* — never the node, never a service account. With no token model configured that principal
is `anonymous`, which is honest and usually not what you want in a partner's records.

**The partner's name matters.** Your node signs the name it was given for the partner into every credential, and the
partner refuses any name but its own. That, like a partner on another major release, arrives as `refused` with
`partner_status` 400 or 401 in the body and the partner's reason in the detail: a setting for your operator, not a retry. So is `catalogue` from
`connect`: the answer was not signed by the key your node holds for that partner, and nothing in it was relied on.

**Reading a refusal** — two fields, not the message:

```python
from mycelium import DeliveryUnknown, FederationError

try:
    fed.call("partner.example", "invoice.submit", body)
except DeliveryUnknown as e:
    # The call MAY HAVE RUN. Not a failure — nobody can say. Retrying it retries the effect.
    print("attempted via", e.attempted_via)
except FederationError as e:
    if e.nothing_was_sent:                 # refused at our own gateway; nothing crossed
        retry_later()
```

`e.partner_status` and `e.partner_code` are the HTTP status and the JSON-RPC code the partner answered with, `None` where no answer of it is behind the error;
a partner's edge that refused the credential or a catalogue request says so there. `e.attempted_via` is on every refusal that names gateways.

`e.delivery` is `none` · `refused` · `completed` · `unknown`, and `e.sent` is false only
when no byte can have reached the partner. `unknown` is a gateway that went silent, or a partner that does not know itself. `repeatable=True` on `call` states that *your* effect tolerates being run
twice — it is the only thing that lets a silent gateway be retried elsewhere, and it defaults to
`False`.

---

### A serve stream refused (0.2.12)

`rpc_serve(kind)` raises `ProtectedKindError` (naming the kind) when the node refuses the stream: `403 protected_kind`
for `mcp.invoke`, `skill.invoke` and `llm.invoke`, and `403 served_in_process` for any kind the node already serves
with a receiver of its own (substrate post-360 row R). Before 0.2.12 both surfaced as an SSE content-type error. A
stream the node later closes because a receiver of its own took the kind raises `ServeEvictedError` (a
`ProtectedKindError`) — the `async for` never just ends.

### Timer periods (0.2.11)

- **`interval_secs` and `lease_secs` are whole seconds in `1..=3600`** (`advertise_capability`, `declare_units`),
  as the node now requires (post-360 row E, 2.33.0 — `MAX_TIMER_PERIOD_SECS`; the gateway answers 400
  `timer_out_of_range` naming the field otherwise). A fraction rounds **up**; `0` or a value past 3600 raises
  `ValueError` naming the parameter, before any request. Before 0.2.11 `interval_secs` was sent as given, and the
  gateway read `0.5` or `"30"` as its 30 s default and any `u64` as a period.

### Timeouts, path segments and streams (0.2.10)

- **Timeouts are whole seconds.** The routes below read `timeout_secs` as an integer (`set_with_min_acks`'s
  `/gateway/kv/quorum` reads a float and is sent as given). `rpc_call`, `scatter_gather`,
  `emit_reliable` and `Wiki.ingest` round a fraction **up**, never below 1; `TupleSpace.take` / `take_by_key`
  round up too, but keep `0` — there it is the poll that answers at once. Before 0.2.10 a fraction on `rpc_call`
  or `scatter_gather` was silently replaced by the route's 30 s / 10 s default while this client gave up at
  `t + 5`, `emit_reliable` and `ingest` were refused 422, and `take(0.3)` sent `int(0.3)` — a zero-second park.
  The same rounding applies to `lease_secs` (`advertise_capability`, `declare_units` — a fraction left the advert
  unleased) and `ttl_secs` (`distributed_lock` — refused 422). A negative, `nan`, infinite or past-`u64` value
  raises `ValueError` naming the parameter, before any request.
- **Caller-supplied path segments are escaped.** A signal kind, a prompt's `ns`/`name`, a run or blob id, a
  federation domain, a capability handle or lock guard id is percent-encoded as **one** path segment, so a `/`,
  `?` or `#` in it stays in it. A value that cannot be one segment raises `ValueError` ("cannot travel as a URL
  path segment") before any request: `.` or `..`, which a URL parser resolves as a dot segment, encoded or not;
  the empty string; a string with a lone surrogate (no UTF-8 encoding). Each would reach a different route. Before 0.2.10
  these were interpolated raw (`mycelium-ts` already encoded most of them).
- **A dropped stream is not resumed — not built: the gateway has no resume point.** No SSE route sends an
  event `id:` or reads `Last-Event-ID`, so there is nothing for a client to resume *from*, and this SDK does not
  reconnect: when the connection drops, `on_signal`, `rpc_serve`, `mailbox`, `subscribe_log` and
  `subscribe_log_group` end (or raise the transport's `httpx` error). What to do today is re-open the stream
  in a loop, knowing what each one loses in the gap:
  - `on_signal` — signals emitted while no stream is open are **not** delivered later; signals are
    best-effort. Use a mailbox or a log for anything that must arrive.
  - `rpc_serve` — a request that arrives in the gap reaches no server; its caller times out (and must treat
    the timeout as *unknown*, not *not done*).
  - `mailbox` — the gateway deletes each event as its stream hands it to the HTTP connection (since post-360
    row E; before, as it queued it, up to 256 ahead of your loop), so a re-opened stream delivers everything
    still queued when it dropped, and two streams of one kind never get the same event — though a connected but
    stalled stream holds the events it has claimed from its siblings until it reads them or its connection drops. What the connection had
    already accepted — written to the socket, not yet read by you — is gone. An event that must not be lost needs an acknowledgement of your own — the sender
    keeps it until the receiver confirms — or a log or tuple space instead of a mailbox.
  - `subscribe_log` — pass `since_hlc` = the last handled entry's `hlc + 1` (the cursor is inclusive; the
    gateway's own cursor advances the same way).
  - `subscribe_log_group` — re-subscribing contends for the group's claim again and resumes from the
    group's recorded position, which moves when the gateway's stream hands an entry to the HTTP connection
    (since post-360 row E; before, as it queued it), not when you finish it: entries still queued when the
    stream dropped are sent again; one the connection had already accepted is not.

### Errors

Four gateway answers are raised as typed errors. The three refusals are each a `PermissionError` carrying the
gateway's `message`, which names the route to use instead; `SupersededError` is a lost consensus write. An ordinary scope refusal (`403` without one of
these codes) stays an `httpx.HTTPStatusError`.

| Error | Gateway answer | Raised by | Attribute |
|---|---|---|---|
| `ProtectedKindError` | `403 protected_kind` — `mcp.invoke`, `skill.invoke`, `llm.invoke` (and operator-listed kinds) on a raw mesh route | `rpc_call`, `scatter_gather`, `emit`, `deliver_event`, `emit_sharded`, `emit_reliable` (0.2.7) | `.kind` |
| `ProtectedKeyError` (since 0.2.7; reads since 0.2.16) | `403 protected_key` — a key in a namespace the substrate or a companion owns | `set`, `delete`, `set_with_min_acks`, `consistent_set`; `get`, `consistent_get`, `scan_prefix`, `keys` (a prefix inside a hidden namespace) | `.key`, `.message`, `.response` |
| `ProtectedStreamError` (since 0.2.7; reads since 0.2.16) | `403 protected_stream` — a log stream under `cn/`, `wiki/`, `reason/` | `append`, `compact_log`; `scan_log`, `subscribe_log`, `subscribe_log_group` (raised before any entry) | `.stream`, `.message`, `.response` |
| `ProtectedSlotError` | `403 protected_slot` — a consensus slot in a family a component or one of the substrate's own verbs proposes in (`cn/`, `clog/`, `electorate/`, `ae-seat/`, `lock/`, `leader/`, `consistent/`) | `cross_group_propose` (raised before anything is proposed) | `.slot`, `.message`, `.response` |
| `IncompatibleNodeError` | another generation of the HTTP API ([above](#which-nodes-it-speaks-to)) | every verb but `health` | `.sdk_version`, `.node_version` |
| `SupersededError` (since 0.2.8) | `409 superseded` — the slot was decided for another value (a concurrent writer, holder or leader won) | `consistent_set`, `cross_group_propose`, `distributed_lock`, `elect_leader` | `.response` |

A tuple-space or blackboard payload, name or answer that is too long is a `400` or `413` with the node's text, which names the limit: no type of its own.

`ProtectedKeyError` and `ProtectedStreamError` are also `httpx.HTTPStatusError`s — what these verbs
raised for the same `403` before 0.2.7 — so an existing `except httpx.HTTPStatusError` still catches them.

```python
from mycelium import ProtectedKeyError

try:
    agent.set("prompts/ai/chat", template_bytes)
except ProtectedKeyError as e:
    print(e.key, "→", e.message)   # "prompt templates are written through /gateway/prompts/{ns}/{name} (llm:write)"
```

---

## Running the tests

`pytest tests/ -v` with no node configured runs the node-free tests (they mock the transport) and skips the
live ones: the suites in `tests/live/` skip without `MYCELIUM_TEST_HOST`, and `test_reason.py` and
`test_typed.py` without `MYCELIUM_TEST_PORT` (a reason node — CI sets `MYCELIUM_REASON_LIVE_REQUIRED` there so
a lost port fails instead). The suites in `tests/live/` need a plain node; the recipe CI uses (`MYCELIUM_LIVE_REQUIRED=1` turns a missing node into an error rather than a run
that skips everything):

```sh
# The node: the published binary (docs/guide/installation.md § The published node — no toolchain), or from source
# with `cargo build --bin mycelium` and `./target/debug/mycelium` in its place.
GOSSIP_HTTP_PORT=9312 mycelium --port 9302 &
# wait until the node has published its caller-context marker (the gateway is then dispatching)
until curl -sf "http://127.0.0.1:9312/gateway/kv/keys?prefix=sys/caller-context/" | grep -q caller-context; do sleep 1; done
# a tuple space and a blackboard behind one gateway, from source
cargo run --example companions_node --features gateway -- 9322 9323 &
until curl -sf http://127.0.0.1:9323/gateway/bb/depth > /dev/null && curl -sf http://127.0.0.1:9323/gateway/tuple/depth > /dev/null; do sleep 1; done

cd mycelium-py
pip install -e ".[dev]"
MYCELIUM_LIVE_REQUIRED=1 MYCELIUM_TEST_HOST=127.0.0.1 MYCELIUM_TEST_PORT=9312 MYCELIUM_COMPANIONS_PORT=9323 pytest tests/live -v
```

Run `tests/live` on its own. A whole-directory `pytest tests/` with `MYCELIUM_TEST_HOST` set also runs the
reason suites (`test_reason.py`, `test_typed.py`), which read `MYCELIUM_TEST_PORT` for a **reason** node — point
both variables at the node each suite expects, or run them separately.

## Gateway endpoint reference

All methods talk to the embedded HTTP gateway on the Rust node:

| Method | Endpoint | Description |
|--------|----------|-------------|
| `advertise_capability` | `POST /gateway/capability/advertise` | |
| `resolve_capability` | `GET /gateway/capability/resolve` | |
| `emit` | `POST /gateway/signal/emit` | |
| `on_signal` | `GET /gateway/signal/sse/{kind}` | SSE stream |
| `demand` | `GET /gateway/demand` | |
| `rpc_call` | `POST /gateway/rpc/call` | |
| `rpc_serve` | `GET /gateway/rpc/serve/{kind}` | SSE stream |
| `rpc_respond` | `POST /gateway/rpc/respond` | |
| `serve_tool` | `POST /gateway/mcp/provide` | SSE stream (`mcp:provide`) |
| `respond_tool`, `arespond_tool` | `POST /gateway/mcp/provide/respond` | |
| `scatter_gather` | `POST /gateway/scatter` | |
| `get` | `GET /gateway/kv?key=K` | |
| `set` | `POST /gateway/kv` | |
| `delete` | `DELETE /gateway/kv?key=K` | |
| `keys` | `GET /gateway/kv/keys?prefix=P` | |
| `set_with_min_acks` | `POST /gateway/kv/quorum` | |
| `mailbox` | `GET /gateway/mailbox/{kind}` | SSE stream |
| `deliver_event` | `POST /gateway/mailbox/deliver` | |
| `health` | `GET /health` | |
| `audit` | `GET /gateway/audit` | |
| `grants_issued` | `GET /gateway/grants/issued/{request}` | |
| `stats` | `GET /stats` | |
| `consistent_set` | `POST /gateway/overlay/consistent/set` | |
| `consistent_get` | `GET /gateway/overlay/consistent/get` | |
| `distributed_lock` | `POST /gateway/overlay/lock/acquire` | |
| *(lock release)* | `DELETE /gateway/overlay/lock/{id}` | |
| `elect_leader`, `elect_leader_receipt` | `POST /gateway/overlay/elect` | |
| `append` | `POST /gateway/overlay/log/append` | |
| `scan_log` | `GET /gateway/overlay/log/scan` | |
| `compact_log` | `POST /gateway/overlay/log/compact` | |
| `subscribe_log` | `GET /gateway/overlay/log/subscribe` | SSE stream |
| `subscribe_log_group` | `GET /gateway/overlay/log/group/subscribe` | SSE stream |
| `emit_reliable` | `POST /gateway/overlay/emit_reliable` | |
| `declare_from` / `declare_units` | `POST /gateway/units/declare` | `cap:write` — a unit file's capabilities, requirements and groups under one handle (plan Q2) |
| `artifacts().publish` | `POST /gateway/artifacts/publish` | `artifact:publish` — one already-signed catalogue line (plan A3) |
| `federation().domain` | `GET /gateway/federation/domain` | `federation:read` |
| `federation().partners` | `GET /gateway/federation/partners` | `federation:read` |
| `federation().catalog` | `GET /gateway/federation/catalog/{domain}` | last observation, no network |
| `federation().connect` | `POST /gateway/federation/connect` | `federation:invoke` |
| `federation().call` | `POST /gateway/federation/call` | `federation:invoke` |

## What this does not establish

The SDK is a client of one gateway; it carries what the doors it calls carry, and nothing it does not send
([the adapter contract](../docs/reference/adapter-contract.md)):

- **No cancellation of running work, in general.** `A2aClient.cancel` reaches `tasks/cancel`, which records the task
  `canceled` and stops its work only on a gateway that mints `call:` mandates, where the provider's agent promised to
  stop; `tools/call` has no cancel; ending a stream closes the client's
  side only, and a dropped stream is not resumed (no resume point at the gateway).
- **Presenting a grant.** A node's grant is presented by the node; this SDK presents only a grant its own client
  certificate's principal holds (`McpClient.call_tool(…, grant=…)`).
- **Identity is the bearer's.** The principal the gateway resolves is the token's; a `ClientSigner` adds the client's
  own signature, which the provider checks against the principal's current key. The SDK clients are tested against a
  recording stub, not a live node.
- **A receipt names the gateway node's rung and nothing above it** — never replication, never a peer's state.
- **Raw emissions carry no principal** (`emit`, shard emit, mailbox deliver) and cannot reach a protected kind.
- **No session.** The SDK keeps nothing between calls; the LangGraph checkpointer and the Strands store are the
  session adapters.
