---
theme: develop
---

# Use Python, TypeScript or an agent framework

```mermaid
flowchart LR
  accTitle: Your program talks to a node next to it
  accDescr: A Python or TypeScript program uses the SDK to talk over HTTP to a node on the same machine. That node is part of the fleet, and talks to the other nodes directly. A LangGraph or Strands program uses an adapter that sits on the SDK.
  LG["LangGraph, Strands,<br/>LangChain"] --> AD["adapter"] --> SDK
  APP["your Python or<br/>TypeScript program"] --> SDK["SDK"]
  SDK -->|"HTTP, on the same machine"| N(("your node"))
  N <--> F(("other nodes"))
```

## What it is

The library is written in Rust. From another language you run the ready-made program `mycelium` next to yours, and talk to it over
HTTP with an SDK: [`mycelium-py`](../../mycelium-py/README.md) for Python, [`mycelium-ts`](../../mycelium-ts/README.md) for
TypeScript. Adapters for some agent frameworks sit on top of these.

## Why it matters

The people who write the co-op's planning agent in Riverside know Python and LangGraph. They should not have to learn Rust to put
their agent into the fleet, and their agent should not lose its memory when the machine under it fails.

## When to use it, and when not

- **Use it** when your program is not in Rust.
- **Not** if it is in Rust: put [the library](../guide/installation.md) into it, and save the way over HTTP.
- **If you only want a framework to call what the fleet can do,** you may need no SDK at all. Frameworks that speak A2A or MCP use
  [the two open doors](tools-and-agents.md#open-the-doors-to-the-outside).

## How

### Connect

Start a node with an [`http_port`](../operate/get-and-start-a-node.md), then name its address: `MyceliumAgent("127.0.0.1", 8300)` in
Python, and `new MyceliumAgent("127.0.0.1", 8300)` in TypeScript.

If the gateway asks for a token, pass `token=`, or set `MYCELIUM_GATEWAY_TOKEN`. If it speaks HTTPS, pass `scheme="https"`. For
certificates of your own fleet, Python takes `ca_file=`, and Node.js reads `NODE_EXTRA_CA_CERTS`. The check of the certificate
cannot be turned off.

Two SDKs read each other's data, since the state belongs to the nodes. The names differ only in style: `scan_prefix` is
`scanPrefix`.

### Share state

<!-- snippet: mycelium-py/tests/live/test_pages.py#state -->
```python title="mycelium-py/tests/live/test_pages.py"
receipt = agent.set("pages/north/shelves", b"12")
assert receipt.local_durability is not None      # whether it is on the node's disk, or only in memory
assert agent.get("pages/north/shelves") == b"12"
assert "pages/north/shelves" in agent.scan_prefix("pages/")
agent.delete("pages/north/shelves")
```

### Offer something, and call it

<!-- snippet: mycelium-py/tests/live/test_pages.py#serve -->
```python title="mycelium-py/tests/live/test_pages.py"
async def weigh() -> None:
    async for request in agent.rpc_serve("pages.weigh"):
        crates = int(request.payload)
        agent.rpc_respond(request, f"{crates * 12} kg".encode())
```

<!-- snippet: mycelium-py/tests/live/test_pages.py#offer-and-call -->
```python title="mycelium-py/tests/live/test_pages.py"
with agent.advertise_capability("pages", "weigh", lease_secs=30) as offer:
    offer.heartbeat()                          # again every 10 seconds, or the offer ends
    provider = agent.resolve_capability("pages", "weigh")[0]["node_id"]
    answer = await asyncio.to_thread(agent.rpc_call, provider, "pages.weigh", b"6", timeout_secs=5)
    assert answer == b"72 kg"
```

**Always offer with a lease.** The node renews your offer, not your program. Without `lease_secs`, the offer stays when your program
crashes, and callers wait for somebody who is gone.

A program can also hand its node [a unit file](../features/declare.md#declaring-a-unit-file-from-python-or-typescript) with all that it offers and needs, and
`mycelium declare --watch` does it again on each change.

### Know what a broken connection costs

Streams (`on_signal`, `rpc_serve`, `mailbox`, `subscribe_log`) end when the connection ends. The SDK does not open them again, since
the node cannot say what you missed. Open them in a loop. A log read as a group needs the loop in any case: the stream also ends, without an
error, when your turn in the group is over.

| Stream | After the break |
|---|---|
| signals | what was sent meanwhile is gone |
| serving calls | callers got `Timeout` |
| mailbox | events that still waited come now; one that was already on its way may be lost |
| log | begin at the highest stamp you handled; you see its entries again. Read the gap with `scan_log` |
| log, as a group | you go on where the group is. **An entry that was on its way is not sent again** |

### Keep the memory of a LangGraph agent in the fleet

[`langgraph-checkpoint-mycelium`](../../langgraph-checkpoint-mycelium/README.md) is a checkpointer for LangGraph: the part that saves the state
of an agent after each step, so that it can go on later. The list of
checkpoints goes into the shared state, and the contents into a store that the nodes read from each other. So another node can take
up the thread. It needs a node with `mycelium-reason` mounted, which is a program of your own.

**A checkpoint that was saved is on one node.** `saver.last_receipt` says whether it is on that node's disk, and
`require_on_disk=True` raises `WriteNotOnDisk` if it is not. Neither speaks of a second node. Before you rely on
another node to go on, read the checkpoint there. Reading too early raises `IncompleteCheckpoint`; try again while `e.retriable` is
true. [The examples](../../examples/langgraph/README.md) go from one call to an agent that goes on after its node has been killed.

### Choose the adapter for your framework

| You have | Use |
|---|---|
| LangGraph, and its state should survive the loss of a node | `langgraph-checkpoint-mycelium` |
| Strands Agents, and its session should be in the fleet | [`strands-session-mycelium`](../../strands-session-mycelium/README.md) |
| LangChain, AutoGen or another A2A client that should call the fleet | [A2A](tools-and-agents.md#open-the-doors-to-the-outside), no adapter |
| a program that speaks the OpenAI protocol | the [router's door](../features/reason-router.md#the-openai-compatible-door) |
| Eve agents | [the loader](../features/eve-loader.md) in `mycelium-ts` |

What an adapter carries of a caller's identity and mandates, and what not, is in
[the adapter contract](../features/adapter-contract.md).

## Limitations

- **Limitation:** the checkpoints are not signed. Any member of the fleet can replace the saved state of an agent, and so steer what it
  does next ([the checkpointer](../../langgraph-checkpoint-mycelium/README.md)).
- **Limitation:** the SDKs cannot write to the parts of the state that the library uses for itself. They raise `ProtectedKeyError`,
  and the message names the right call
  ([what the routes answer](../features/http-gateway.md#what-the-routes-answer-and-what-they-do-not)).
- **Limitation:** an interrupted stream cannot be resumed ([the gateway](../features/http-gateway.md)).
- **Limitation:** numbers above 2^53 need care in JavaScript. The SDK returns stamps as `bigint`; if you read the HTTP answers
  yourself, do not parse them as ordinary numbers
  ([what the routes answer](../features/http-gateway.md#what-the-routes-answer-and-what-they-do-not)).
- **Limitation:** one piece of content of a checkpoint may not be larger than 8 MiB
  ([the checkpointer](../../langgraph-checkpoint-mycelium/README.md)).
- **Limitation:** a large payload (`bulk_call`) and hosting components are for Rust programs only
  ([service calls](../features/service-calls.md)).

## Examples that show this

- [`langgraph`](../../examples/langgraph/README.md): seven small scripts, each one step further.
- [`fluid_pipeline`](../../examples/fluid_pipeline/README.md): ten Python workers, each with a node next to it.
- [`strands_fleet`](../../examples/strands_fleet/README.md): three Strands agents plan together.
- [The index](../../examples/README.md#the-capability-matrix) has the rest.

## Reference

- [`mycelium-py`](../../mycelium-py/README.md) and [`mycelium-ts`](../../mycelium-ts/README.md): every call, and the versions of
  Python and Node.js they need.
- [The HTTP gateway](../features/http-gateway.md), and [the right each route asks for](../operations/rbac.md).
