# Build on the library

**A fleet that grows the capabilities it lacks, under rules it can show it kept.**

Mycelium is an embedded library for agent fleets with no coordinator. Generic nodes install signed capabilities when demand goes unmet and re-heal what they declared when a provider dies. Where you configure an enforcement point, it checks authority before work runs and records what it decided; a recorded run replays.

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

## Start here: five steps

<!-- path:start -->
1. **[`first_fleet`](../examples/first-fleet.md)** — from the published programs, with no compiler: a spare machine installs a component you signed, because somebody asks for it, and a second one takes over when it stops.
2. **[`fridge_board`](../examples/fridge-board.md)** — in a program of your own: three nodes keep one list with nobody in charge of it, and one that was switched off catches up.
3. **[`provisioning`](../../examples/coop/README.md#04--provisioning--the-flagship)** — work waits while no depot can do it; a depot installs what is missing, the work goes through, and another depot takes over when that one is stopped.
4. **[guide 20](../guide/20-authorising-actions.md) with [`authority_drain`](../examples/authority-drain.md)** — what an agent may do, checked where the work happens, and stopped when its authority lapses.
5. **[`what-is-proven.md`](../operations/what-is-proven.md)** — what CI proves on every merge, what is demonstrated with its bound stated, and what is not yet shown.
<!-- path:end -->

## Where to go

| You want to | Read | See it |
|---|---|---|
| Know whether this is for you | [Questions others had](../guide/faq.md), [the philosophy](../philosophy.md) | |
| See what is in the library, and what is not | [The library in one picture](one-picture.md), [every capability](../capabilities.md) | |
| Put the library in a program | [Installation](../guide/installation.md), then [get and start a node](../operate/get-and-start-a-node.md) | [A stem fleet](../examples/first-stem-fleet.md) |
| Share state between nodes | [Share state](sharing-state.md) | [Three fridges, one list](../examples/fridge-board.md) |
| Tell other nodes that something happened | [Events and scopes](events-and-scopes.md) | [Tell everybody, some, or one](../examples/ride-share-signals.md) |
| Keep a history, and change its format later | [Logs and schemas](logs-and-schemas.md) | [Six food pickups](../examples/redistribution-cn.md#step-2) |
| Find a service and call it | [Service calls](service-calls.md) | [Ask one library or all of them](../examples/seed-exchange-calls.md) |
| Let the fleet install what it lacks | [A fleet that grows](a-fleet-that-grows.md) | [A stem fleet](../examples/first-stem-fleet.md) |
| Agree on a leader, a lock or a value | [Agreement](agreeing.md) | [Who steers the battery](../examples/battery-dispatch.md) |
| Know what an answer proves | [Contracts and receipts](../guide/18-contracts-and-receipts.md) | [Six food pickups](../examples/redistribution-cn.md#step-4) |
| Use Python, TypeScript or a framework | [SDKs and frameworks](sdks-and-frameworks.md) | [The first hour](first-hour.md) |
| Give agents tools, and connect agents | [Tools and agents](tools-and-agents.md) | [LangGraph](../../examples/langgraph/README.md) |
| Keep what others say, and judge it | [Meaning and knowledge](meaning-and-knowledge.md) | [`knowledge_layer`](../../examples/knowledge_layer.rs) |
| Handle errors, and test with several nodes | [Errors, tests and habits](building-on-it.md) | [The co-op's examples](../../examples/coop/README.md) |
| Let only the right ones act | [Authorising actions](../guide/20-authorising-actions.md), [mandates](../guide/21-mandates.md), [guardrails](../guide/16-guardrails.md) | [`authority_drain`](../../examples/authority_drain.rs) |
| Work with another organisation | [Federation](../guide/17-federation.md) | [`two-domains`](../../templates/two-domains/README.md) |
| Play a run again | [Replay and simulation](../guide/19-replay-and-simulation.md) | [`replay_a_bundle`](../../mycelium-sim/examples/replay_a_bundle.rs) |
| Look up a word | [Words](../guide/00-concepts.md) | |
| Keep up with changes | [What goes away, and what replaces it](../guide/deprecations.md) | |

## Which way to share work

| The work | Use | See it |
|---|---|---|
| Comes in stages, and any free worker may take the next item | The tuple space | [Tuple-space examples](../../mycelium-tuple-space/examples/README.md) |
| Is a fact that many read and one may use up | The blackboard | [A microgrid with no dispatcher](../examples/microgrid.md) |
| Needs somebody who says "I can do this, on these terms" | The contract net | [Six food pickups](../examples/redistribution-cn.md) |
| Is a flow through many stages, with workers that move to where it piles up | [Pipelines](../guide/07-pipelines.md) | [`fluid_pipeline`](../../examples/fluid_pipeline/README.md) |
| Needs one owner at a time | A lock or a leader | [Agreement](agreeing.md) |

[The contract net](../guide/24-commitments.md) has a page of its own, and so have the
[mistakes that others made](../guide/14-patterns-and-pitfalls.md).

## Lessons, in order

Each answers one question with something you run. Except for the last one you need Rust, and no lesson needs a model or a key. The
first build of the component host takes a while.

| Lesson | The question |
|---|---|
| [Your first stem fleet](../guide/tutorials/01-first-stem-fleet.md) | How does a node get a capability that it lacks? |
| [Declaring a fleet](../operate/declaring-a-fleet.md) | What can move out of the program into a file? |
| [Capability lifecycle](../operate/capability-lifecycle.md) | When may new code do real work? |
| [Authority at every boundary](../guide/tutorials/04-authority-boundaries.md) | If the gateway said yes, is that enough? |
| [Replay a decision](../guide/tutorials/05-replay-a-decision.md) | What must be recorded so that it can be played again? |
| [Declared versus observed](../guide/tutorials/06-declared-versus-observed.md) | Is the fleet what the files say? |
| [The first hour](first-hour.md) | How far do I get without Rust? |

What is shown by test, and what is not, stands in [what is proven](../operations/what-is-proven.md). If you write the program of
another team, begin with [the contract for integrators](../guide/building-on-mycelium.md).
