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
| See what is in the library, and what is not | [The library in one picture](one-picture.md) | |
| Put the library in a program | [Installation](../guide/installation.md), then [the developer guide](../guide/README.md) | [A stem fleet](../examples/first-stem-fleet.md) |
| Share state between nodes | [Share state](sharing-state.md) | [`hello_mesh`](../../examples/hello_mesh.rs) |
| Tell other nodes that something happened | [Events and scopes](events-and-scopes.md) | [Food-Rescue Co-op, `stigmergy`](../../examples/coop/README.md) |
| Keep a history, and change its format later | [Logs and schemas](logs-and-schemas.md) | [Six food pickups](../examples/redistribution-cn.md#step-2) |
| Find a service and call it | [Service calls](service-calls.md) | [`hello_capability`](../../examples/hello_capability.rs) |
| Let the fleet install what it lacks | [A fleet that grows](a-fleet-that-grows.md) | [A stem fleet](../examples/first-stem-fleet.md) |
| Agree on a leader, a lock or a value | [Agreement](agreeing.md) | [`coordination_integrity`](../../examples/coordination_integrity.rs) |
| Know what an answer proves | [Contracts and receipts](../guide/18-contracts-and-receipts.md) | [Six food pickups](../examples/redistribution-cn.md#step-4) |
| Use Python, TypeScript or a framework | [SDKs and frameworks](sdks-and-frameworks.md) | [The first hour](first-hour.md) |
| Give agents tools, and connect agents | [Tools and agents](tools-and-agents.md) | [LangGraph](../../examples/langgraph/README.md) |
| Keep what others say, and judge it | [Meaning and knowledge](meaning-and-knowledge.md) | [`knowledge_layer`](../../examples/knowledge_layer.rs) |
| Handle errors, and test with several nodes | [Errors, tests and habits](building-on-it.md) | [The co-op's examples](../../examples/coop/README.md) |

## Which way to share work

| The work | Use | See it |
|---|---|---|
| Comes in stages, and any free worker may take the next item | The tuple space | [Tuple-space examples](../../mycelium-tuple-space/examples/README.md) |
| Is a fact that many read and one may use up | The blackboard | [A microgrid with no dispatcher](../examples/microgrid.md) |
| Needs somebody who says "I can do this, on these terms" | The contract net | [Six food pickups](../examples/redistribution-cn.md) |
| Needs one owner at a time | A lock or a leader | [Agreement](agreeing.md) |
