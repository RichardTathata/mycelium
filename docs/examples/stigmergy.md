---
source: examples/coop/src/bin/stigmergy.rs
members: [examples/coop/src/bin/stigmergy_viz.rs]
scene: docs/examples/scenes/stigmergy.scene.jsonl
chapter: 3
themes: [develop, operate]
capabilities: [SG3]
patterns: [P6, P11]
ci: "✓"
---

# Pass over a depot that is full, without asking it

## In brief

The Food-Rescue Co-op of Riverside has three depots that take in donated food, and one that hands out the work. On a
busy morning one depot has more crates than hands. Somebody has to send the next van elsewhere. Without help, the
dispatcher would have to ring round, or keep sending vans to a depot that cannot cope.

Here the busy depot leaves a mark where everybody can see it, as an ant leaves a trail. The dispatcher looks at the
marks before it chooses. Working through marks that others leave behind is called stigmergy.

In this example you will:

- start three depots that each offer to take in food;
- fill the queue of one of them and see it mark itself as busy;
- see the dispatcher pass it over, without a question: each node has its own copy of what all nodes share;
- empty the queue and see the depot come back by itself.

<div class="flow-player" id="depots-flow"
     data-flow-renderer="generic"
     data-flow-scene="examples/scenes/stigmergy.scene.jsonl"
     data-flow-label="A full depot leaves a mark and the dispatcher passes it over">
<p>On the documentation site an animated diagram plays here. The figure below shows the same four steps.</p>
</div>

```mermaid
flowchart LR
  accTitle: A full depot is passed over, and nobody was told
  accDescr: Three depots offer to take in food. One fills up and leaves a mark in the shared state; the dispatcher reads its own copy of the mark and passes that depot over. When the queue is empty again, the mark goes and the depot is back.
  c_d(("depot-dispatch"))
  c_a(("depot-camden"))
  c_b(("depot-hackney"))
  c_c(("depot-islington"))
  c_a -->|"① three depots"| c_d
  c_b -->|"① three depots"| c_d
  c_c -->|"① three depots"| c_d
  c_a -->|"② one fills up"| c_a
  c_a -->|"③ the mark"| c_b
  c_a -->|"③ the mark"| c_d
  c_a -->|"④ the mark goes"| c_b
  c_a -->|"④ the mark goes"| c_d
```

[How to read the diagrams](reading-the-diagrams.md) explains the shapes and colours.

## Run it

You need a Rust toolchain (the repository pins it in `rust-toolchain.toml`) and permission to open loopback sockets.
From the repository root:

```bash
cargo run -p mycelium-coop-examples --bin stigmergy
```

**You should see** the run go through three phases:

<!-- output: examples/coop/ci_smoke.sh::stigmergy -->
```text
[phase 1] eligible for intake: 3 depots
…
[phase 2] depot-camden hits a local intake backlog …
…
[phase 2] camden is opaque (self-reported via pheromone); eligible now: 2 depots → […]
…
[phase 3] draining depot-camden's queue …
…
[phase 3] camden recovered; eligible again: 3 depots
…
All assertions passed — backpressure shed and recovered via pheromone alone, no coordinator.
```

The program calls the mark a pheromone.

## What this run shows, and what it does not

**What it asserts.** The run stops with an error unless each of these holds. The dispatcher finds all three depots. With
empty queues, all three are free to choose. After one queue is filled, the dispatcher reads that depot as busy, and is
left with the other two. After the queue is emptied, it reads the depot as free again, and has three.

**What is a stand-in.** The four nodes run in one process, each with its own port. The work is eight empty messages that
the busy depot sends to itself, and no food is routed: the dispatcher works out which depots it could choose, and stops
there.

**What was in force.** The nodes talk over TLS, with certificates made for this run. The co-op's programs are built with
the library's `tls` feature, which is not in its default build. The depot's queue holds eight messages. The watcher uses
the library's own settings: it marks the depot when the queue is about three quarters full, or earlier when it fills
quickly, and takes the mark away when it is well below that.

**What it does not exercise.**

- **Limitation:** a depot that stays full. The mark is written once, when the queue fills. This dispatcher looks only
  at marks up to ten seconds old, so a depot that is full for longer looks free to it again
  ([opacity: what it is](../features/opacity.md#what-it-is)).
- **Limitation:** a depot that says nothing, or says something false. Each depot reports about itself, and nobody checks
  it ([opacity: what it guarantees, and what it does not](../features/opacity.md#what-it-guarantees-and-what-it-does-not)).
- **Limitation:** a dispatcher that does not look. The mark is advice: a message for one named node reaches that node,
  busy or not ([the same page](../features/opacity.md#what-it-guarantees-and-what-it-does-not)).
- **Limitation:** many depots and a steady stream of work
  ([what is proven: performance under load](../operations/what-is-proven.md#performance-under-load)).

## Walkthrough

### ① Three depots offer to take in food

<a class="flow-step" id="step-1" href="#depots-flow" data-flow-step="1">▶ Show this step</a>

Each depot opens a queue for incoming work, starts a watcher on that queue, and says what it can do. The last line is
what the dispatcher will find.

<!-- snippet: examples/coop/src/bin/stigmergy.rs#worker -->
```rust title="examples/coop/src/bin/stigmergy.rs"
// Hold an (undrained) queue for WORK so flooding it raises the fill ratio.
let work_rx = depot.agent.mesh().signal_rx_with_capacity(WORK, QUEUE_CAP);
// The adaptive governor: it writes the is_opaque pheromone once fill crosses threshold.
let _gov = depot.agent.capabilities().manage_opacity(WORK, SignalScope::Cluster, OpacityHint::default());
// Advertise the capability the dispatcher resolves.
let _advert = depot.agent.capabilities()
    .advertise_capability(Capability::new("depot", "intake"), Duration::from_secs(30));
```

### ② One of them fills up

<a class="flow-step" id="step-2" href="#depots-flow" data-flow-step="2">▶ Show this step</a>

The depot named `depot-camden` gets eight messages and reads none of them. It sends them to itself, because what counts
is work that has arrived and is not done.

<!-- snippet: examples/coop/src/bin/stigmergy.rs#backlog -->
```rust title="examples/coop/src/bin/stigmergy.rs"
for _ in 0..QUEUE_CAP {
    let _ = camden.depot.agent.mesh().emit(WORK, SignalScope::Individual(camden_id.clone()), Bytes::new());
}
```

### ③ It leaves a mark, and the dispatcher reads it

<a class="flow-step" id="step-3" href="#depots-flow" data-flow-step="3">▶ Show this step</a>

The depot's own watcher writes the mark into the shared state, and the mark spreads to every node. To choose a depot,
the dispatcher reads two things from its own copy: who offers to take in food, and who has marked itself as busy.

<!-- snippet: examples/coop/src/bin/stigmergy.rs#eligible -->
```rust title="examples/coop/src/bin/stigmergy.rs"
fn eligible(dispatch: &Arc<GossipAgent>, candidates: &[NodeId]) -> Vec<NodeId> {
    let providers = dispatch.capabilities().resolve(&CapFilter::new("depot", "intake"));
    let provider_ids: Vec<NodeId> = providers.into_iter().map(|(id, _)| id).collect();
    candidates
        .iter()
        .filter(|id| provider_ids.contains(id))
        .filter(|id| !dispatch.capabilities().is_node_opaque(id, WORK, Duration::from_secs(10)))
        .cloned()
        .collect()
}
```

1. `resolve` answers with every depot that offers the work. It does not leave out busy ones.
2. `is_node_opaque` is the look at the mark. The last argument is the age above which a mark no longer counts.

<!-- snippet: examples/coop/src/bin/stigmergy.rs#rerouted -->
```rust title="examples/coop/src/bin/stigmergy.rs"
assert_eq!(phase2.len(), 2, "the busy depot drops out of the eligible set");
assert!(!phase2.contains(&camden_id), "dispatch routes around camden — without asking it anything");
```

### ④ The queue empties and the mark goes

<a class="flow-step" id="step-4" href="#depots-flow" data-flow-step="4">▶ Show this step</a>

The depot takes its messages out of the queue. Its watcher sees the queue go down and deletes the mark. Nobody tells
the dispatcher that the depot is back: at the next look it is simply there.

<!-- snippet: examples/coop/src/bin/stigmergy.rs#drain -->
```rust title="examples/coop/src/bin/stigmergy.rs"
for _ in 0..QUEUE_CAP {
    let _ = time::timeout(Duration::from_millis(50), camden.work_rx.recv()).await;
}
```

## What to try next

- Send two messages instead of eight in step ②. The queue is a quarter full, no mark is written, and the run stops where
  it asserts that the depot reads as busy.
- Leave out the loop that empties the queue in step ④. The run stops where it waits for the mark to go.
- Watch it: `cargo run -p mycelium-coop-examples --bin stigmergy_viz --features metrics`, then open
  `http://127.0.0.1:8092/`. It runs until you stop it.

## Where this matters

- [Developer](../develop/README.md): choose among several providers of the same work without a load balancer.
- [Operations](../operate/README.md): a node that is overloaded says so itself.
- Go deeper: [signals, and who acts on them](../develop/events-and-scopes.md) and [the feature page on opacity](../features/opacity.md).
- Next: [hand a question to one node, and get the answer back](mailbox-llm.md).

## Tested by

- The CI job **Food-Rescue Co-op example suite** runs this example on every change (✓), and fails when an assertion
  does.
- The browser version, `stigmergy_viz`, is compiled in CI and not run there.
- The diagram's names are checked against the code (`scripts/check-scene-names.py`), and the code on this page is a
  copy that is compared with the example (`scripts/sync-snippets.py`).
