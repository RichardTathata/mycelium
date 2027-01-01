---
source: examples/sdk_quickstart
scene: docs/examples/scenes/sdk-quickstart.scene.jsonl
chapter: 10
themes: [develop]
capabilities: [SG10, EX10, EX11, EX16]
patterns: [P1, P4]
ci: "✓"
---

# Write a fleet program in Python or TypeScript

## In brief

A bakery in Riverside has bread left in the evening, and a pantry needs some. Each has a small program. One of the
people who write them knows Python, the other TypeScript, and neither wants to learn Rust for it.

They do not have to. Each program has a node next to it, and talks to it with a small library, the SDK. The nodes do
the rest. The same example is here twice, once in each language, and does the same five things.

In this example you will:

- start two nodes and connect a program to each;
- write something at one node and read it at the other;
- offer a service, call it, and see who called;
- send a message, and see a node refuse what a token does not allow.

<div class="flow-player" id="sdk-flow"
     data-flow-renderer="generic"
     data-flow-scene="examples/scenes/sdk-quickstart.scene.jsonl"
     data-flow-label="A bakery and a pantry, each with a program and a node">
<p>On the documentation site an animated diagram plays here. The figure below shows the same five steps.</p>
</div>

```mermaid
flowchart LR
  accTitle: Two programs, two nodes, and one fleet
  accDescr: A bakery and a pantry run programs in Python or TypeScript, each with a node next to it. The pantry writes what it needs, and the bakery reads it. The pantry asks for bread and the bakery sees who asked. The bakery says that the bread is ready. At last its node refuses a write that its token does not allow.
  c_b["bakery"]
  c_x{{"its node"}}
  c_y{{"its node"}}
  c_p["pantry"]
  c_b -->|"① connect"| c_x
  c_p -->|"① connect"| c_y
  c_p -->|"② share: command"| c_y
  c_y -->|"② share: gossip"| c_x
  c_x -->|"② share: command"| c_b
  c_p -->|"③ ask: command"| c_y
  c_y -->|"③ ask: call"| c_x
  c_x -->|"③ ask: command"| c_b
  c_x -->|"③ ask: answer"| c_y
  c_b -->|"④ say it: command"| c_x
  c_x -->|"④ say it: signal"| c_y
  c_y -->|"④ say it: command"| c_p
  c_b --x|"⑤ refuse (refused: FORBIDDEN)"| c_x
```

[How to read the diagrams](reading-the-diagrams.md) explains the shapes and colours.

## Run it

You need a Rust toolchain for the node (the repository pins it in `rust-toolchain.toml`), `curl`, and permission to open
loopback sockets. Python needs version 3.10 or later:

```bash
cargo build --bin mycelium --features compliance
pip install ./mycelium-py
./examples/sdk_quickstart/with_two_nodes.sh python3 examples/sdk_quickstart/quickstart.py
```

TypeScript needs Node.js 24 here, which runs the file as it is. The SDK itself works from version 18:

```bash
npm ci --prefix mycelium-ts
npm run build --prefix mycelium-ts
./examples/sdk_quickstart/with_two_nodes.sh node examples/sdk_quickstart/quickstart.mts
```

**You should see** a line for each of the five parts, with its number in front, and at the end `PYTHON QUICKSTART OK`
or `TYPESCRIPT QUICKSTART OK`. This is the one in Python:

<!-- output: examples/sdk_quickstart::python -->
```text
1. each program has reached the node next to it
2. the pantry wrote that it needs bread, and the bakery read it at its own node
3. the pantry asked for 9 crates and got 6; the bakery saw that the pantry had asked
4. the bakery said that the bread is ready, and the pantry heard it
5. the bakery's token may not write, and its node refused
PYTHON QUICKSTART OK
```

## What this run shows, and what it does not

**What it asserts.** Each program stops with an error unless all of these hold. What the pantry writes at its node, the
bakery reads at the other one. The pantry finds the bakery by what it offers, asks for nine crates, and is told six. The
bakery sees the name of the pantry's token with the question. The pantry hears the bakery's message, and it says which
node sent it. The bakery's node answers 403 when the bakery tries to write, and the pantry's note is unchanged.

**What is a stand-in.** The bakery and the pantry are one program, so that it can check both. The two nodes run on one
machine.

**What was in force.** Each node knows one token, with a list of what it allows. The node is built with the `compliance`
feature. Without it
a node with such a token does not start. No TLS.

**What it does not exercise.**

- **Limitation:** what another node allows. A token is known to one node, and that node checks it. Nothing here checks
  the pantry's question at the bakery's node ([provider enforcement](../features/provider-enforcement.md)).
- **Limitation:** proof of who it was. Without TLS between the nodes, the name of the caller and the sender of a message
  are what the other node says ([the HTTP gateway](../features/http-gateway.md),
  [TLS between the nodes](../features/mesh-mtls.md)).
- **Limitation:** a stream that breaks. The SDK does not open it again, and messages sent meanwhile are gone
  ([know what a broken connection costs](../develop/sdks-and-frameworks.md#know-what-a-broken-connection-costs)).
- **Limitation:** a program that fails. The offer has a lease of a minute, and the program is done sooner. One that runs
  longer must renew it ([offer something, and call it](../develop/sdks-and-frameworks.md#offer-something-and-call-it)).
- **Limitation:** everything else that an SDK carries or does not carry, such as mandates and cancelling. The table is
  in [the adapter contract](../reference/adapter-contract.md).

## Walkthrough

### ① Connect

<a class="flow-step" id="step-1" href="#sdk-flow" data-flow-step="1">▶ Show this step</a>

The script starts two nodes. The second one is told where the first one is:

<!-- snippet: examples/sdk_quickstart/with_two_nodes.sh#nodes -->
```bash title="examples/sdk_quickstart/with_two_nodes.sh"
GOSSIP_HTTP_PORT=$((base + 10)) GOSSIP_GATEWAY_NAMED_TOKENS="$bakery_token" \
  "$bin" --host 127.0.0.1 --port "$base" > "$logs/bakery.log" 2>&1 &
pids+=($!)
GOSSIP_HTTP_PORT=$((base + 11)) GOSSIP_GATEWAY_NAMED_TOKENS="$pantry_token" \
  "$bin" --host 127.0.0.1 --port $((base + 1)) --peers "127.0.0.1:$base" > "$logs/pantry.log" 2>&1 &
pids+=($!)
```

Each has a token for the program next to it, and a list of what the token allows:

<!-- snippet: examples/sdk_quickstart/with_two_nodes.sh#tokens -->
```bash title="examples/sdk_quickstart/with_two_nodes.sh"
# name|token|scopes: the bakery offers and serves, the pantry writes, listens and calls.
bakery_token="bakery|bakery-token|kv:read,cap:write,mesh:serve,mesh:write"
pantry_token="pantry|pantry-token|kv:read,kv:write,cap:read,mesh:read,mesh:write"
```

In Python:

<!-- snippet: examples/sdk_quickstart/quickstart.py#connect -->
```python title="examples/sdk_quickstart/quickstart.py"
bakery = connect("BAKERY", "bakery-token")
pantry = connect("PANTRY", "pantry-token")
bakery_node, pantry_node = bakery.health()["node_id"], pantry.health()["node_id"]
```

In TypeScript:

<!-- snippet: examples/sdk_quickstart/quickstart.mts#connect -->
```typescript title="examples/sdk_quickstart/quickstart.mts"
const bakery = connect("BAKERY", "bakery-token");
const pantry = connect("PANTRY", "pantry-token");
const bakeryNode = (await bakery.health()).node_id;
const pantryNode = (await pantry.health()).node_id;
```

### ② Share

<a class="flow-step" id="step-2" href="#sdk-flow" data-flow-step="2">▶ Show this step</a>

A program writes and reads at its own node. The value is bytes. It takes a moment to arrive at the other node, so the
bakery looks until it is there.

In Python:

<!-- snippet: examples/sdk_quickstart/quickstart.py#state -->
```python title="examples/sdk_quickstart/quickstart.py"
pantry.set("match/pantry/needs", b"bread")
await until("the bakery reads the need", lambda: bakery.get("match/pantry/needs") == b"bread")
```

In TypeScript:

<!-- snippet: examples/sdk_quickstart/quickstart.mts#state -->
```typescript title="examples/sdk_quickstart/quickstart.mts"
await pantry.set("match/pantry/needs", Buffer.from("bread"));
await until("the bakery reads the need", async () => (await bakery.get("match/pantry/needs"))?.toString() === "bread");
```

### ③ Ask

<a class="flow-step" id="step-3" href="#sdk-flow" data-flow-step="3">▶ Show this step</a>

The bakery reads questions from a stream and answers each one.

In Python:

<!-- snippet: examples/sdk_quickstart/quickstart.py#serve -->
```python title="examples/sdk_quickstart/quickstart.py"
async def serve() -> None:
    async for request in bakery.rpc_serve("match.bread"):
        asked_by.append(request.caller)
        crates = min(int(request.payload), 6)
        await asyncio.to_thread(bakery.rpc_respond, request, f"{crates} crates".encode())
```

In TypeScript:

<!-- snippet: examples/sdk_quickstart/quickstart.mts#serve -->
```typescript title="examples/sdk_quickstart/quickstart.mts"
async function serve(): Promise<void> {
  for await (const request of bakery.rpcServe("match.bread")) {
    askedBy.push(request.caller);
    const crates = Math.min(Number(request.payload), 6);
    await bakery.rpcRespond(request, Buffer.from(`${crates} crates`));
  }
}
```

It offers the service with a lease: when the program is gone, the offer ends. The pantry looks for the offer and not for
an address.

In Python:

<!-- snippet: examples/sdk_quickstart/quickstart.py#offer-and-call -->
```python title="examples/sdk_quickstart/quickstart.py"
with bakery.advertise_capability("match", "bread", lease_secs=60):
    await until("the pantry finds the offer", lambda: pantry.resolve_capability("match", "bread"))
    provider = pantry.resolve_capability("match", "bread")[0]["node_id"]
    assert provider == bakery_node
    assert await ask(pantry, provider, b"9") == b"6 crates"
```

In TypeScript:

<!-- snippet: examples/sdk_quickstart/quickstart.mts#offer-and-call -->
```typescript title="examples/sdk_quickstart/quickstart.mts"
const offer = await bakery.advertiseCapability("match", "bread", { leaseSecs: 60 });
await until("the pantry finds the offer", async () => (await pantry.resolveCapability("match", "bread")).length > 0);
const provider = (await pantry.resolveCapability("match", "bread"))[0]!.node_id as string;
assert.equal(provider, bakeryNode);
assert.equal(await ask(pantry, provider, "9"), "6 crates");
await offer.drop();
```

A question may be refused with 412: the pantry's node has not yet heard from the other node that it checks who calls. Then
nothing was sent, and the same holds for 503 here, so asking again is safe. After a timeout it is not so clear: the
question may have been answered. This one does no harm when it is asked twice:

In Python:

<!-- snippet: examples/sdk_quickstart/quickstart.py#ask -->
```python title="examples/sdk_quickstart/quickstart.py"
async def ask(caller: MyceliumAgent, provider: str, question: bytes) -> bytes:
    """Ask again when nothing was sent, or when no answer comes: this question may be asked twice."""
    for _ in range(10):
        try:
            return await asyncio.to_thread(caller.rpc_call, provider, "match.bread", question, timeout_secs=3)
        except TimeoutError:
            pass
        except httpx.HTTPStatusError as refused:
            if refused.response.status_code not in (412, 503):  # nothing was sent
                raise
            await asyncio.sleep(0.5)
    raise AssertionError("no answer after ten questions")
```

In TypeScript:

<!-- snippet: examples/sdk_quickstart/quickstart.mts#ask -->
```typescript title="examples/sdk_quickstart/quickstart.mts"
/** Ask again when nothing was sent, or when no answer comes: this question may be asked twice. */
async function ask(caller: MyceliumAgent, provider: string, question: string): Promise<string> {
  for (let i = 0; i < 10; i++) {
    try {
      return (await caller.rpcCall(provider, "match.bread", Buffer.from(question), { timeoutSecs: 3 })).toString();
    } catch (e) {
      const notSent = /provider_without_caller_context|not_sent/.test((e as Error).message);
      if (!notSent && (e as Error).name !== "TimeoutError") throw e;
      await sleep(500);
    }
  }
  return assert.fail("no answer after ten questions");
}
```

With each question comes the name of the token that asked. The pantry's node puts it there. With TLS between the nodes it
also signs it:

In Python:

<!-- snippet: examples/sdk_quickstart/quickstart.py#who -->
```python title="examples/sdk_quickstart/quickstart.py"
assert asked_by[-1]["principal"] == f"token:{pantry_node}/pantry"
```

In TypeScript:

<!-- snippet: examples/sdk_quickstart/quickstart.mts#who -->
```typescript title="examples/sdk_quickstart/quickstart.mts"
assert.equal(askedBy.at(-1)?.principal, `token:${pantryNode}/pantry`);
```

### ④ Say it

<a class="flow-step" id="step-4" href="#sdk-flow" data-flow-step="4">▶ Show this step</a>

A signal goes to whoever listens now. Nothing is kept for somebody who comes later, so the bakery says it again until it
is heard.

In Python:

<!-- snippet: examples/sdk_quickstart/quickstart.py#signal -->
```python title="examples/sdk_quickstart/quickstart.py"
async def first_signal():
    async for signal in pantry.on_signal("match.ready"):
        return signal

hearing = asyncio.create_task(first_signal())
for _ in range(20):  # a signal is not kept for a late listener, so say it until it is heard
    await asyncio.to_thread(bakery.emit, "match.ready", b"at the back door", scope=f"node:{pantry_node}")
    done, _ = await asyncio.wait({hearing}, timeout=0.5)
    if done:
        break
signal = await asyncio.wait_for(hearing, 1)
assert (signal.sender, signal.payload) == (bakery_node, b"at the back door")
```

In TypeScript:

<!-- snippet: examples/sdk_quickstart/quickstart.mts#signal -->
```typescript title="examples/sdk_quickstart/quickstart.mts"
let heard: Signal | undefined;
const stop = new AbortController();
const hearing = (async () => {
  for await (const signal of pantry.onSignal("match.ready", { signal: stop.signal })) {
    heard = signal;
    return;
  }
})();
for (let i = 0; i < 20 && !heard; i++) { // a signal is not kept for a late listener, so say it until it is heard
  await bakery.emit("match.ready", Buffer.from("at the back door"), { scope: `node:${pantryNode}` });
  await sleep(500);
}
assert.ok(heard, "the pantry heard nothing in 10 s");
await hearing;
assert.deepEqual([heard.sender, heard.payload.toString()], [bakeryNode, "at the back door"]);
```

### ⑤ Refuse

<a class="flow-step" id="step-5" href="#sdk-flow" data-flow-step="5">▶ Show this step</a>

The list for the bakery's token has `kv:read` and not `kv:write`:

In Python:

<!-- snippet: examples/sdk_quickstart/quickstart.py#refused -->
```python title="examples/sdk_quickstart/quickstart.py"
try:
    bakery.set("match/pantry/needs", b"nothing")
    raise AssertionError("the bakery's token must not write")
except httpx.HTTPStatusError as refused:
    assert refused.response.status_code == 403
assert pantry.get("match/pantry/needs") == b"bread"
```

In TypeScript:

<!-- snippet: examples/sdk_quickstart/quickstart.mts#refused -->
```typescript title="examples/sdk_quickstart/quickstart.mts"
await assert.rejects(bakery.set("match/pantry/needs", Buffer.from("nothing")), /403/);
assert.equal((await pantry.get("match/pantry/needs"))?.toString(), "bread");
```

## What to try next

- Add `kv:write` to the bakery's token in `with_two_nodes.sh`. The last part then stops with an error, because the write
  is accepted.
- Build the node without `--features compliance`. It does not start with such a token, and the script stops after half a
  minute with `no node answers`. The log that it prints names the setting.
- Ask for 3 crates. The program stops, because the answer is `3 crates` and not six.

## Where this matters

- [Developer](../develop/README.md): put a program into the fleet in the language that you know.
- Go deeper: [use Python, TypeScript or an agent framework](../develop/sdks-and-frameworks.md),
  [`mycelium-py`](../../mycelium-py/README.md), [`mycelium-ts`](../../mycelium-ts/README.md) and
  [the right that each route asks for](../operations/rbac.md).
- Next: [Ask one library or all of them](seed-exchange-calls.md), and [several agents, one plan](strands-fleet.md).

## Tested by

- The CI job **Eve fleet (an Eve agent directory, unchanged, on three nodes)** runs both programs on every change (✓),
  and fails when one of them ends with an error.
- The diagram's names are checked against the code (`scripts/check-scene-names.py`), and the code on this page is a
  copy that is compared with the example (`scripts/sync-snippets.py`).
