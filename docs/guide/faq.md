# Questions others had

Short answers, each with the page that says more.

## Is Mycelium for me?

**A fleet that grows the capabilities it lacks, under rules it can show it kept.**

Mycelium is an embedded library for agent fleets with no coordinator. Generic nodes install signed capabilities when demand goes unmet and re-heal what they declared when a provider dies. Where you configure an enforcement point, it checks authority before work runs and records what it decided; a recorded run replays.

**Probably yes,** if you have several agents or machines that have to work together, and nobody should have to run a server in the middle for it. Examples are machines at many sites, a fleet that must go on
when the line is cut, or agents that come and go.

**Probably not,** if one program calls a few models in a row, if one process may well steer everything, or if you already run a database or a queue and are content with it. Then those are simpler.

[The philosophy](../philosophy.md) says why there is no coordinator.

## Why not LangGraph / Temporal / NATS / …?

| You look at | It gives you | The difference |
|---|---|---|
| LangGraph, AutoGen | a graph of steps that one process runs | here no process holds the graph. You can have both: [a LangGraph graph on Mycelium](../examples/langgraph.md) goes on at another node when the first one dies |
| Temporal and other workflow engines | a durable scheduler | you run that scheduler. Here there is none |
| NATS, Kafka and other brokers | a service in the middle that carries messages | you run that service. Here the nodes talk to each other |
| Erlang/OTP, Akka | processes that supervise each other, in one managed cluster | closest in spirit. Here a node is found by what it can do, and the receiver decides what it lets in |

If your problem has a natural middle, and you are happy to run it, one of these is the simpler choice.

## What do I have to run?

Nothing beside your own programs. Mycelium is a library, and each program that contains it is a node. If you do not write Rust, one ready-made program, the published node, runs next to yours, and you talk to it over HTTP
([get and start a node](../operate/get-and-start-a-node.md)). Each node is a member like any other, and none is in charge.

## Where do I start?

- With nothing but a terminal: [a fleet that grows, in fifteen minutes](../examples/first-fleet.md).
- With Python or TypeScript: [the first hour](../develop/first-hour.md).
- With Rust: `cargo run --example fridge_board` in the repository, [three fridges and one list](../examples/fridge-board.md).
- To look for what is near your problem: [all examples](../../examples/README.md), by what they show.
- To write into your own project what it may rely on: [the contract for integrators](building-on-mycelium.md).

## Which part do I need?

[The library in one picture](../develop/one-picture.md) shows the parts. [The Developer pages](../develop/README.md#where-to-go) begin with what you want to do. If you only want shared state and messages, the crate
`mycelium-core` is enough.

## What do people trip over?

- **Call `shutdown()`.** A node that is only dropped leaves its offers and its own tasks behind for a while.
- **The gateway on your machine is open, and only there.** As soon as others can reach it, the node does not start without [tokens](../secure/securing-the-gateway.md).
- **A value you wrote is not at the others yet.** It is there a moment later. If you need one answer for all, say so: [agreement](../develop/agreeing.md).
- **A timeout is not a no.** The work may have been done ([what an answer means](../develop/what-an-answer-means.md#when-no-answer-comes)).
- **You cannot mark a node as "down".** Each node says itself how busy it is, and the others go round it ([events and scopes](../develop/events-and-scopes.md#leave-a-busy-node-alone)).

More of them are in [errors, tests and habits](../develop/building-on-it.md).

## Can two nodes both believe that they hold the lock?

Not if it is decided by a fixed list of voters, and you set [`consensus_require_electorate`](../reference/configuration.md#consensus_require_electorate). Then a lock without such a list is refused. Who is in the fleet may change all the time, and who votes
does not. To change the voters, you make a new list and retire the old one ([fix who may vote](../develop/agreeing.md#fix-who-may-vote)).

Two more things belong to it. Let the place that the lock protects check the number that comes with it. And bring a voter back only with its own, latest data, or not at all
([restore](../operate/persistence-and-recovery.md#restore)).

## Can I update a running fleet?

From one 3.x release to the next, node by node, if both speak the same wire version; the release notes say so. Nodes that speak different ones refuse each other. Then you stop the fleet and start it again
([rolling upgrades](../operations/deployment.md#rolling-upgrades)).

## What has been shown, and what not?

[What is proven](../operations/what-is-proven.md) has a line for each claim: the test that shows it, and what has not been shown. Read it before you rely on a claim of ours.

## How do I build it, and change it?

`cargo build --release` builds it. `make check` is the check before you push. [Contributing](../../CONTRIBUTING.md) has the rest.
