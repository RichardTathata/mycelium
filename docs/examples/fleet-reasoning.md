---
source: mycelium-reason/examples/fleet_reasoning.rs
members: [mycelium-reason/examples/reason_node.rs, mycelium-reason/examples/reheal_node.rs]
scene: docs/examples/scenes/fleet-reasoning.scene.jsonl
chapter: 10
themes: [develop, operate]
capabilities: [GC12, GC15, EX3]
patterns: [P22, P13]
ci: "✓"
---

# Ask for a model, and not for a machine

## In brief

Every evening the Food-Rescue Co-op of Riverside works out which surplus goes to which pantry, and a language model helps
with it. The model runs on two machines. The program that asks should not have to know which two, or notice when one of
them is switched off.

So it asks for the model by name. A router, a part of the program itself, finds who offers it, picks one, and goes to the other when the first is gone.
Afterwards somebody may want to know how an answer came about, so each step is written down.

In this example you will:

- say that a program needs a model, before anybody offers it;
- start two workers that do, and send three questions;
- stop the worker that answered, and ask again;
- read back where each question went.

<div class="flow-player" id="reasoning-flow"
     data-flow-renderer="generic"
     data-flow-scene="examples/scenes/fleet-reasoning.scene.jsonl"
     data-flow-label="Questions go to whichever worker offers the model">
<p>On the documentation site an animated diagram plays here. The figure below shows the same five steps.</p>
</div>

```mermaid
flowchart LR
  accTitle: Ask for a model, and not for a machine
  accDescr: A coordinator needs a model that nobody offers yet. Two workers start to offer it. The coordinator sends its questions to whoever offers the model. When one worker stops, the next question goes to the other. Each step is written into a record that can be read back.
  c_c(("coordinator"))
  c_a(("worker A"))
  c_b(("worker B"))
  c_t[("the record")]
  c_c -->|"① a model is missing"| c_a
  c_c -->|"① a model is missing"| c_b
  c_a -->|"② two offer it"| c_c
  c_b -->|"② two offer it"| c_c
  c_c -->|"③ three questions: call"| c_a
  c_a -->|"③ three questions: answer"| c_c
  c_c -->|"④ one stops: call"| c_b
  c_b -->|"④ one stops: answer"| c_c
  c_c -->|"⑤ read it back"| c_t
```

[How to read the diagrams](reading-the-diagrams.md) explains the shapes and colours.

## Run it

You need a Rust toolchain (the repository pins it in `rust-toolchain.toml`) and permission to open loopback sockets. You need no model and no key. From the repository root:

```bash
cargo run -p mycelium-reason --features llm --example fleet_reasoning
```

**You should see** this. The long number in front of each event, its time stamp, is shortened to `…`:

<!-- output: mycelium-reason/ci_smoke.sh::fleet_reasoning -->
```text
coordinator: model not ready (timed out awaiting a model provider (no install in progress))
coordinator: model ready — fable-mini served by 2 provider(s)
coordinator: routed call → 127.0.0.1:24704 (attempt 1)
coordinator: routed call → 127.0.0.1:24704 (attempt 1)
coordinator: routed call → 127.0.0.1:24704 (attempt 1)
coordinator: failover — call routed to 127.0.0.1:24705 (attempt 1)
trace replay: 9 events
  [hlc …] 127.0.0.1:24706 — resumed with fable-mini (waited 400 ms, 2 provider(s))
  [hlc …] 127.0.0.1:24706 — routed fable-mini → 127.0.0.1:24704 (2 candidate(s))
  [hlc …] 127.0.0.1:24706 — llm call ok on 127.0.0.1:24704 (0 tokens, 0 ms)
  [hlc …] 127.0.0.1:24706 — routed fable-mini → 127.0.0.1:24704 (2 candidate(s))
  [hlc …] 127.0.0.1:24706 — llm call ok on 127.0.0.1:24704 (0 tokens, 0 ms)
  [hlc …] 127.0.0.1:24706 — routed fable-mini → 127.0.0.1:24704 (2 candidate(s))
  [hlc …] 127.0.0.1:24706 — llm call ok on 127.0.0.1:24704 (0 tokens, 0 ms)
  [hlc …] 127.0.0.1:24706 — routed fable-mini → 127.0.0.1:24705 (1 candidate(s))
  [hlc …] 127.0.0.1:24706 — llm call ok on 127.0.0.1:24705 (0 tokens, 0 ms)
fleet_reasoning: OK
```

## What this run shows, and what it does not

**What it asserts.** The run stops with an error unless each of these holds. Before a worker offers the model, the
coordinator is not ready; after that it is. Each of the four questions gets an answer. The fourth one is not answered by
the worker that was stopped. The record has at least nine events.

**What is a stand-in.** The model is an echo: it gives back the text it was sent. No food is matched, and the record
shows no tokens. The three nodes run in one process, each with its own port. The `400 ms` in the record is a number that
the program hands over, and not a measurement.

**What was in force.** No TLS, and nothing on disk. The router waits eight seconds for an answer as long as another worker
is left, and then asks that one. For the last one it waits three seconds.

**What it does not exercise.**

- **Limitation:** sharing the work out. Only one question is under way at a time, so no worker is ever busy, and the same
  one is picked each time ([the reason
  router](../features/reason-router.md#what-it-guarantees-and-what-it-does-not)).
- **Limitation:** a worker that fails in the middle of an answer. The worker here says goodbye before the next question,
  so that question had one place to go and needed no second try
  ([the same page](../features/reason-router.md#what-it-guarantees-and-what-it-does-not)).
- **Limitation:** one answer for one question. A worker that is too slow may still be at work when the router asks the
  next one. With a real model the question is then answered twice, and paid for twice ([the same
  page](../features/reason-router.md#what-it-guarantees-and-what-it-does-not)).
- **Limitation:** proof. The record is what the coordinator wrote about itself, and it is not signed in this build
  ([the audit trail](../features/audit-trail.md)).

## Walkthrough

### ① A model is missing

<a class="flow-step" id="step-1" href="#reasoning-flow" data-flow-step="1">▶ Show this step</a>

The coordinator says what it needs. The other nodes can see that too: a node that could install the model would know
that somebody waits for it. Here nobody can, and after 400 milliseconds the coordinator gives up for the moment.

<!-- snippet: mycelium-reason/examples/fleet_reasoning.rs#need -->
```rust title="mycelium-reason/examples/fleet_reasoning.rs"
let dep = require_model(&coord, "fable-mini", Duration::from_millis(500));
match dep.await_ready(Duration::from_millis(400)).await {
    Ok(_) => unreachable!("nothing serves the model yet"),
    Err(e) => println!("coordinator: model not ready ({e})"),
}
```

### ② Two workers offer it

<a class="flow-step" id="step-2" href="#reasoning-flow" data-flow-step="2">▶ Show this step</a>

`serve_model` offers a model under its name. The coordinator has asked for it all the time and is ready as soon as it
hears of one.

<!-- snippet: mycelium-reason/examples/fleet_reasoning.rs#serve -->
```rust title="mycelium-reason/examples/fleet_reasoning.rs"
let _reg_a = serve_model(&worker_a, profile(), template(), Arc::new(EchoBackend)).await.unwrap();
let _reg_b = serve_model(&worker_b, profile(), template(), Arc::new(EchoBackend)).await.unwrap();
let providers = dep.await_ready(Duration::from_secs(30)).await.unwrap();
```

### ③ Three questions

<a class="flow-step" id="step-3" href="#reasoning-flow" data-flow-step="3">▶ Show this step</a>

<!-- snippet: mycelium-reason/examples/fleet_reasoning.rs#router -->
```rust title="mycelium-reason/examples/fleet_reasoning.rs"
let router = InferenceRouter::new(
    Arc::clone(&coord),
    { let mut router_cfg = RouterConfig::default(); router_cfg.call_timeout = Duration::from_secs(3); router_cfg },
);
```

A question names the model, and the answer says who gave it:

<!-- snippet: mycelium-reason/examples/fleet_reasoning.rs#calls -->
```rust title="mycelium-reason/examples/fleet_reasoning.rs"
for input in inputs {
    let routed = router.call(&q, input, &HashMap::new(), Some(&trace)).await.unwrap();
    println!("coordinator: routed call → {} (attempt {})", routed.provider, routed.attempt);
    last_provider = Some(routed.provider);
}
```

### ④ One worker stops

<a class="flow-step" id="step-4" href="#reasoning-flow" data-flow-step="4">▶ Show this step</a>

The program stops the worker that answered last, and asks the same router again.

<!-- snippet: mycelium-reason/examples/fleet_reasoning.rs#other -->
```rust title="mycelium-reason/examples/fleet_reasoning.rs"
let routed = router
    .call(&q, "match 8 trays of eggs from coop-1 to pantries", &HashMap::new(), Some(&trace))
    .await
    .unwrap();
assert_ne!(routed.provider, dead, "the dead worker cannot have answered");
```

### ⑤ Read the record back

<a class="flow-step" id="step-5" href="#reasoning-flow" data-flow-step="5">▶ Show this step</a>

The router wrote each choice and each result into the shared state, under the name of this run. `replay` collects them
in order of time. It does not run anything again.

<!-- snippet: mycelium-reason/examples/fleet_reasoning.rs#record -->
```rust title="mycelium-reason/examples/fleet_reasoning.rs"
let events = replay(&coord, "surplus-run-1");
assert!(events.len() >= 9, "the full run is in the trace (got {})", events.len());
```

## What to try next

- Start only one worker. The coordinator is ready with one. After that worker stops, nobody offers the model, and the
  last question ends with an error.
- Keep a node running that other programs can ask over HTTP: `reason_node`. `reheal_node` is the same with a model that
  moves to another node. [Carry on with a conversation on another machine](langgraph.md) uses both.

## Where this matters

- [Developer](../develop/README.md): name the model that you need, and let the fleet find it.
- [Operations](../operate/README.md): switch a model server off without telling the programs that use it.
- Go deeper: [the reason router](../features/reason-router.md) and
  [the guide on reasoning](../guide/15-reasoning-and-langgraph.md).

## Tested by

- The CI job **Reason (v3.0 Tier-3)** runs this example on every change (✓), and fails when an assertion does. The job
  **Python SDK + LangGraph checkpointer** runs `reason_node` and `reheal_node`.
- The diagram's names are checked against the code (`scripts/check-scene-names.py`), and the code on this page is a
  copy that is compared with the example (`scripts/sync-snippets.py`).
