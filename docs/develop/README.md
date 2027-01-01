# Build on the library

Mycelium is a library that you put in your own program. Each copy of your program is a node. The nodes share state,
call each other by what they can do, and agree where one answer is needed.

```mermaid
flowchart LR
  accTitle: What a program that embeds Mycelium uses
  accDescr: Your program holds a node. The node gives it shared state, signals, agreement and capabilities. Nodes talk to each other directly.
  subgraph N["your program, one node"]
    APP["your code"] --> STATE["shared state"]
    APP --> SIGNAL["signals"]
    APP --> AGREE["agreement"]
    APP --> CAP["capabilities"]
  end
  N <--> M["the same program, another node"]
  N <--> O["another node"]
```

## Where to go

| You want to | Read | See it |
|---|---|---|
| Put the library in a program | [Installation](../guide/installation.md), then [the developer guide](../guide/README.md) | [A stem fleet](../examples/first-stem-fleet.md) |
| Share state between nodes | [Gossip KV](../guide/01-gossip-kv.md) | [`hello_mesh`](../../examples/hello_mesh.rs) |
| Find and call a capability | [Capabilities](../guide/02-capabilities.md) | [`hello_capability`](../../examples/hello_capability.rs) |
| Know what an answer proves | [Contracts and receipts](../guide/18-contracts-and-receipts.md) | [Six food pickups](../examples/redistribution-cn.md#step-4) |
| Use Python or TypeScript | [Python](../../mycelium-py/README.md), [TypeScript](../../mycelium-ts/README.md) | [The first hour](../guide/tutorials/07-the-first-hour.md) |
| Connect tools and agents | [MCP](../guide/06-tool-discovery.md), [A2A](../guide/08-a2a-interop.md), [reasoning](../guide/15-reasoning-and-langgraph.md) | [LangGraph](../../examples/langgraph/README.md) |

## Which way to share work

| The work | Use | See it |
|---|---|---|
| Comes in stages, and any free worker may take the next item | The tuple space | [Tuple-space examples](../../mycelium-tuple-space/examples/README.md) |
| Is a fact that many read and one may use up | The blackboard | [A microgrid with no dispatcher](../examples/microgrid.md) |
| Needs somebody who says "I can do this, on these terms" | The contract net | [Six food pickups](../examples/redistribution-cn.md) |
| Needs one owner at a time | A lock or a leader | [Consensus](../guide/04-consensus.md) |
