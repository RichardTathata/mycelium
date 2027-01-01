---
source: examples/coop/src/bin/elastic_intent.rs
scene: docs/examples/scenes/elastic-intent.scene.jsonl
chapter: 3
themes: [develop, operate]
capabilities: [SG2, SG4, GC2]
patterns: [P3, P4, P11]
ci: "✓"
---

# Keep two or three depots on the morning rush, and pick nobody

## In brief

Every morning the Food-Rescue Co-op of Riverside needs a few depots for the rush. Two are needed, and more than three
get in each other's way. Any of the five depots can help, and it does not matter which ones do. Somebody could keep a
rota, and would have to change it each time a depot drops out.

Here the coordinator says only how many. The depots see that number, count who is helping, and step in or out by
themselves. Such a published wish is called an intent: it tells nobody what to do, and it runs out if it is not
renewed.

In this example you will:

- describe a pool by what its members can do, and not by their names;
- publish how many members it should have;
- see the pool settle between two and three;
- stop members until one is left, and see others join.

<div class="flow-player" id="pool-flow"
     data-flow-renderer="generic"
     data-flow-scene="examples/scenes/elastic-intent.scene.jsonl"
     data-flow-label="Depots step in and out of a pool until its size fits">
<p>On the documentation site an animated diagram plays here. The figure below shows the same five steps.</p>
</div>

```mermaid
flowchart LR
  accTitle: A pool keeps its size, and nobody picks who is in it
  accDescr: Five depots could work in a pool. The coordinator publishes how many the pool should have: two or three. Depots leave and join by themselves until the number fits, also after members stop.
  subgraph c_pool["rush-pool"]
    c_d0(("depot-0"))
    c_d1(("depot-1"))
    c_d2(("depot-2"))
    c_d3(("depot-3"))
    c_d4(("depot-4"))
  end
  c_o(("coop-operator"))
  c_d0 -->|"① five could do it"| c_o
  c_d2 -->|"① five could do it"| c_o
  c_d4 -->|"① five could do it"| c_o
  c_o -->|"② how many"| c_d0
  c_o -->|"② how many"| c_d1
  c_o -->|"② how many"| c_d2
  c_o -->|"② how many"| c_d3
  c_o -->|"② how many"| c_d4
  c_d0 -->|"③ some step out"| c_d0
  c_d3 -->|"④ members stop"| c_d3
  c_d1 -->|"⑤ another steps in"| c_d1
```

[How to read the diagrams](reading-the-diagrams.md) explains the shapes and colours.

## Run it

You need a Rust toolchain (the repository pins it in `rust-toolchain.toml`) and permission to open loopback sockets. From the repository root:

```bash
cargo run -p mycelium-coop-examples --bin elastic_intent
```

**You should see** a few lines for each of three phases, with the number of members each time. The run can take a minute or two:

<!-- output: examples/coop/ci_smoke.sh::elastic_intent -->
```text
5 candidates eligible for rush-pool; governors on, awaiting intent
…
[operator] intent: keep rush-pool in [2, 3]  (of 5 eligible)
…
[phase 1] pool members: … (band [2, 3], a subset of 5)
…
[operator] going offline — intent stays gossiped within its TTL …
…
[phase 2] operator gone; pool members still: … (band maintained without a controller)
…
[phase 3] stopping …: 1 pool member stays, and the floor is 2
…
[phase 3] after loss, pool self-healed from 1 to: … (>= MIN 2)
…
All assertions passed — elastic band held by intent + local self-election, no coordinator.
```

## What this run shows, and what it does not

**What it asserts.** The run stops with an error unless each of these holds. The pool settles at two or three members,
out of five that could join. Six seconds after the coordinator's own node has been shut down, the number still fits.
Members are then stopped until one is left, and the pool reaches at least two again.

**What is a stand-in.** The six nodes run in one process, each with its own port. The depots do no work: the run is
only about who is in the pool.

**What was in force.** The nodes talk over TLS, with certificates made for this run. The co-op's programs are built with
the library's `tls` feature, which is not in its default build. They look at the pool about every four seconds, which is
faster than the library's own setting. The wish counts for five minutes after it was published.

**What it does not exercise.**

- **Limitation:** the right number at every moment. Two and three are a target that the depots work towards, and for a
  while the number can be outside it
  ([groups and governed membership](../features/governed-membership.md#what-it-guarantees-and-what-it-does-not)).
- **Limitation:** a wish that runs out. After its five minutes without renewal the pool is open again to everybody who
  fits ([intents](../features/intents.md#what-it-is)).
- **Limitation:** who may publish a wish. Any member of this fleet can write one
  ([intents: what it guarantees, and what it does not](../features/intents.md#what-it-guarantees-and-what-it-does-not)).
- **Limitation:** a cut network, where each half counts only the members it can see
  ([control loops, in what is proven](../operations/what-is-proven.md#hysteresis-control-loops-load-bearing)).

## Walkthrough

### ① Five depots could help

<a class="flow-step" id="step-1" href="#pool-flow" data-flow-step="1">▶ Show this step</a>

Each depot says that it can help in the rush. Then it starts its governor: a small loop in the node that looks at the pool
every few seconds and decides whether this node steps in or out.

<!-- snippet: examples/coop/src/bin/elastic_intent.rs#offer -->
```rust title="examples/coop/src/bin/elastic_intent.rs"
_regs.push(depot.agent.capabilities()
    .advertise_capability(Capability::new("rush", "worker"), Duration::from_secs(30)));
depot.agent.start_membership_governor();
candidates.push(depot);
```

The pool is described once, by what a member has to offer. Nobody is on a list.

<!-- snippet: examples/coop/src/bin/elastic_intent.rs#group -->
```rust title="examples/coop/src/bin/elastic_intent.rs"
let _grp = operator.agent.capabilities().define_capability_group(
    GROUP,
    CapabilityGroupDef {
        filter: CapFilter::new("rush", "worker"),
        topology_policy: None,
        provides: vec![],
        requires: vec![],
    },
    Duration::from_secs(60),
);
```

### ② The coordinator says how many

<a class="flow-step" id="step-2" href="#pool-flow" data-flow-step="2">▶ Show this step</a>

`MIN` is two and `MAX` is three. The coordinator publishes that once. Its node also keeps the description of the pool fresh, as long as it runs.

<!-- snippet: examples/coop/src/bin/elastic_intent.rs#band -->
```rust title="examples/coop/src/bin/elastic_intent.rs"
let _ = operator.agent
    .publish_membership_intent(MembershipIntent::new(GROUP, MIN, Some(MAX)));
```

### ③ Some step out

<a class="flow-step" id="step-3" href="#pool-flow" data-flow-step="3">▶ Show this step</a>

All five may be in the pool, and that is too many. Each member throws dice to decide whether to leave. The more members
there are above three, the more likely each one is to go. The dice keep them from all leaving at once.

The program waits until the number fits. It reads it from the depots themselves.

<!-- snippet: examples/coop/src/bin/elastic_intent.rs#in-the-band -->
```rust title="examples/coop/src/bin/elastic_intent.rs"
let converged = wait_until(60, || (MIN..=MAX).contains(&members(&candidates))).await;
let m1 = members(&candidates);
```

### ④ Members stop

<a class="flow-step" id="step-4" href="#pool-flow" data-flow-step="4">▶ Show this step</a>

The program stops all members but one. Now the pool is too small, whatever size it had settled at.

<!-- snippet: examples/coop/src/bin/elastic_intent.rs#lose -->
```rust title="examples/coop/src/bin/elastic_intent.rs"
let left = members(&candidates);
println!("[phase 3] stopping {}: {left} pool member stays, and the floor is {MIN}",
    leaving.iter().map(|d| d.name.as_str()).collect::<Vec<_>>().join(" and "));
assert!(left < MIN, "the pool must fall below MIN, or nothing has to heal — {left} left");
for d in &leaving {
    d.shutdown().await;
}
```

### ⑤ Others step in

<a class="flow-step" id="step-5" href="#pool-flow" data-flow-step="5">▶ Show this step</a>

The remaining depots count again. Those outside the pool throw dice to decide whether to join, and keep on doing so
until there are enough.

<!-- snippet: examples/coop/src/bin/elastic_intent.rs#heal -->
```rust title="examples/coop/src/bin/elastic_intent.rs"
let healed = wait_until(90, || members(&candidates) >= MIN).await;
let m3 = members(&candidates);
```

## What to try next

- Set `MIN` and `MAX` both to 4. The pool settles at four, and after the members stop there are only two depots left, so
  the run stops where it waits for the pool to heal.
- Leave out the line that publishes the wish. All five depots stay in the pool, and the run stops at the first
  assertion on the number.

## Where this matters

- [Developer](../develop/README.md): say what you want and let each node work out what to do about it.
- [Operations](../operate/README.md): change the size of a pool without naming machines.
- Go deeper: [intents](../features/intents.md), [governed membership](../features/governed-membership.md) and
  [stability and control](../operate/stability-and-control.md).
- Before: [pass over a depot that is full](stigmergy.md). Next:
  [hand a question to one node](mailbox-llm.md).

## Tested by

- The CI job **Food-Rescue Co-op example suite** runs this example on every change (✓), and fails when an assertion
  does.
- The diagram's names are checked against the code (`scripts/check-scene-names.py`), and the code on this page is a
  copy that is compared with the example (`scripts/sync-snippets.py`).
