---
theme: develop
---

# The whole library in one picture

```mermaid
flowchart TB
  accTitle: What is in the library, what you add, and what stands around it
  accDescr: Your program contains a node. The node has shared state at the bottom, signals above it, and agreement on top. Capabilities, calls, mandates and records are built from these. Other nodes are connected directly. A workflow engine, a model and your monitoring stand outside and are yours.
  subgraph YOU["your program"]
    CODE["your code"]
    subgraph NODE["the node"]
      BUILT["offers, calls, needs, authority, records"]
      AG["agreement, where you ask for it"]
      SIG["signals"]
      ST["shared state"]
      BUILT --- AG --- SIG --- ST
    end
    CODE --> BUILT
  end
  NODE <--> OTHER(("other nodes,<br/>the same inside"))
  AROUND["yours: workflow engine, models,<br/>databases, monitoring, platform"] --- CODE
```

## What it is

Mycelium is a library that you put into your own programs. Each running copy is a node, and the nodes find each other and work
together without a server between them.

Inside are three layers. At the bottom every node holds the same [shared state](sharing-state.md). Above it,
[signals](events-and-scopes.md) travel between the nodes. On top, a group can [agree](agreeing.md) on one answer, where you ask
for it. All the rest is made of these three: [offers and calls](service-calls.md), [needs](a-fleet-that-grows.md), authority,
and the records of what was decided.

## Why it matters

The co-op in Riverside already has software: a shop, a stock list, a program that plans the week. What it lacks is the part in
between. Who can weigh this now? Who takes the crates at four? Was this agent allowed to order that? If each program answers
these questions in its own way, nobody can say afterwards what happened. This is the part the library does.

## When to use it, and when not

- **Use it** when several programs or agents must work together, come and go, and nobody should have to run a broker for them.
- **Use it** when you must be able to say which agent did something, and by whose permission.
- **Not** to call a model a few times in a row, or to send work from one program to a few workers. A plain program does that.
- **Not** if you already have a broker or a workflow engine that does all you need.
- **Not** for a process with fixed steps, deadlines and refunds. Keep that in a workflow engine, and let one of its steps use the
  fleet.

## How

### See which part is for you

| You have | Take | Start with |
|---|---|---|
| a program in Rust | the library `mycelium` | [Installation](../guide/installation.md) |
| a program in Python or TypeScript | a ready-made node, and the SDK that talks to it over HTTP | [The first hour](first-hour.md) |
| components that the fleet should install by itself | `mycelium-stem`, a host without a task of its own | [A fleet that grows](a-fleet-that-grows.md) |
| only shared state and signals to share | the smaller crate `mycelium-core` | [Shared state](sharing-state.md#take-only-this-layer) |

### Know what stays yours

Mycelium gives you the points where something can be checked, and the records. What is right in your house is for you to say.

| | In the library | Yours |
|---|---|---|
| Approval | a call can be made to wait for a signed grant; a group can be asked to agree | who approves what, and the screen they do it on |
| Permission | offers and mandates that end, certificates for nodes, rights for callers | who has which job, and where passwords are kept |
| Records | signed records of decisions, and their export | how long you keep them, and the system that reads them |
| Mending | a job in the queue that was not finished goes to somebody else; a repeat that the receiver can recognise | undoing what was already done in another system |
| Quality | counters, limits, and a place for your own checks | whether an answer is good |

Most of this does something only when you build it in and set it up. Each [feature page](../features/README.md) says what it
needs.

### Put it next to a workflow engine

Let the engine hold what never changes: the steps, the deadlines, the refunds. One of its steps then calls the fleet, through
[the gateway](../features/http-gateway.md) or an [SDK](sdks-and-frameworks.md). Inside the step the agents share the
work among themselves, within the limits you set, and the step gets one answer back.

### Remember who decides

No node is in charge, and there is no process called "control plane" to install. Each node decides what it does itself, from what
it sees. That is why the fleet goes on when any one of them stops. It is also why no node can tell you for certain what all the
others are doing.

## Limitations

- **Limitation:** every node holds all shared state, so the smallest machine sets how much there can be
  ([gossip KV](../features/gossip-kv.md#what-it-is)).
- **Limitation:** what nodes read can be a moment old. Where that is not good enough, you must ask for an
  [agreement](agreeing.md), and pay for it in time ([gossip KV](../features/gossip-kv.md#what-it-guarantees-and-what-it-does-not)).
- **Limitation:** nothing here undoes what was done in another system ([side effects](../features/side-effects.md)).
- **Limitation:** what a caller may do is checked only where you set up a check
  ([what a node enforces](../features/guarantee-report.md)).

## Examples that show this

- [Three stems install a service](../examples/first-stem-fleet.md): offers, needs and a call, on four equal nodes.
- [Six food pickups](../examples/redistribution-cn.md): work that is shared without a dispatcher, with a record of who did what.

## Reference

- [Words and what they mean](../guide/00-concepts.md).
- [Every feature](../features/README.md), and [what is shown to work, and how](../operations/what-is-proven.md).
- [Why it is built this way](../philosophy.md), and [questions people ask](../guide/faq.md).
