---
source: examples/langgraph
scene: docs/examples/scenes/langgraph.scene.jsonl
chapter: 10
themes: [develop, operate]
features: [reason-router, model-serving]
patterns: [P1, P12, P13]
ci: "✓"
---

# Carry on with a conversation on another machine

## In brief

The Seed Library of Riverside has an assistant written with LangGraph, a Python library in which a program is a graph of
steps. A conversation with it can last for days. If the machine it runs against is switched off in between, the
conversation should go on elsewhere, and not start again.

Two things have to be there for that: the state of the conversation, and the model that the next step needs. Here both
are on a second machine before the first one stops.

In this example you will:

- run a graph and let it stop before it asks a model;
- see its saved state arrive on a second node;
- see the model arrive there too;
- stop the first node, and finish the graph on the second.

<div class="flow-player" id="graph-flow"
     data-flow-renderer="generic"
     data-flow-scene="examples/scenes/langgraph.scene.jsonl"
     data-flow-label="A program moves from one node to another with its state and its model">
<p>On the documentation site an animated diagram plays here. The figure below shows the same five steps.</p>
</div>

```mermaid
flowchart LR
  accTitle: Carry on with a conversation on another machine
  accDescr: A program saves where it is through node A, just before it asks a model. The saved state and the model reach node B. Node A stops. The program carries on through node B, from the saved place, with the model that is there now.
  c_p["your program"]
  c_a{{"node A"}}
  c_b{{"node B"}}
  c_p -->|"① save"| c_a
  c_a -->|"② it reaches B"| c_b
  c_a -->|"③ the model too"| c_b
  c_a -->|"④ A stops"| c_a
  c_p -->|"⑤ carry on at B: call"| c_b
  c_b -->|"⑤ carry on at B: answer"| c_p
```

[How to read the diagrams](reading-the-diagrams.md) explains the shapes and colours.

## Run it

You need a Rust toolchain (the repository pins it in `rust-toolchain.toml`). You also need Python 3.11 or later, in an environment of its own. You need no model and no key. From the
repository root:

```bash
pip install './mycelium-py[typed]' ./langgraph-checkpoint-mycelium langgraph httpx
cargo build -p mycelium-reason --features llm,gateway --example reheal_node
python examples/langgraph/06_deploy_reheal.py
```

**You should see** this, shortened at `…`. What the text calls a saved state is a checkpoint here:

<!-- output: examples/langgraph::06_deploy_reheal -->
```text
✓ mesh up: A serves reheal-demo, B will reheal it
✓ checkpointed on A (before speak)
✓ checkpoint gossiped to B
✓ B fetched + bridged the model from the mesh (A still alive)
✓ node A down
✓ model rehealed on B — routes land on 127.0.0.1:7302 (A is dead)
✓ resumed on B — routed inference produced: 'echo: hello from the flagship'
  routed inference landed on provider 127.0.0.1:7302 (node B — A is dead)
  trace: [hlc …] 127.0.0.1:7302 — reheal (…)
FLAGSHIP OK
```

## What this run shows, and what it does not

**What it asserts.** The script stops with an error unless each of these holds. The state is saved through node A. The
same saved state can be read through node B within a minute. Node B offers the model before node A is stopped. After
that, a question to the model is answered by node B. The graph finishes on node B, and its answer has the text in it that
was saved before.

**What is a stand-in.** The model is an echo: it gives back the text it was sent, after `echo:`. What travels from node A
to node B as "the model" is a file of 37 bytes. It is fetched and checked as a real one would be, and the echo on node B
does not use it.

**What was in force.** Two nodes run as programs of their own on one machine, without TLS and without a password. Each
writes the contents of what is saved to a folder. The entries that say where they belong are kept in memory only. The script starts both and stops both.

**What it does not exercise.**

- **Limitation:** a move that happens by itself. The script knows that node A has stopped. It builds the graph again and
  gives it the address of node B. Your program has to do that too
  ([what the saver does not establish](../../langgraph-checkpoint-mycelium/README.md#what-this-does-not-establish)).
- **Limitation:** both nodes stopped. The conversation is lost then, unless the nodes are told to keep their entries on
  disk ([persistence](../features/persistence.md)).
- **Limitation:** a node that stops too early. The script waits until the state and the model are on node B. What only
  node A has when it stops is not there for anybody else
  ([what the saver does not establish](../../langgraph-checkpoint-mycelium/README.md#what-this-does-not-establish)).
- **Limitation:** a node that breaks down. Node A is told to stop and says goodbye. One that loses its power is noticed
  later ([the failure detector](../features/failure-detector.md)).
- **Limitation:** two programs that carry on with one conversation at once
  ([the same page of the saver](../../langgraph-checkpoint-mycelium/README.md#what-this-does-not-establish)).
- **Limitation:** a large model. Contents of more than 8 MiB do not travel in this way
  ([the reason router](../features/reason-router.md#what-it-guarantees-and-what-it-does-not)).

## Walkthrough

### ① Save before asking the model

<a class="flow-step" id="step-1" href="#graph-flow" data-flow-step="1">▶ Show this step</a>

The graph has one step, `speak`, which asks the model:

<!-- snippet: examples/langgraph/06_deploy_reheal.py#graph -->
```python title="examples/langgraph/06_deploy_reheal.py"
builder = StateGraph(State)
builder.add_node("speak", speak)
builder.add_edge(START, "speak")
builder.add_edge("speak", END)
return builder
```

`MyceliumCheckpointSaver` takes the place of the saver you would use otherwise. Nothing else in the graph changes.
`interrupt_before` makes it stop and save before the step:

<!-- snippet: examples/langgraph/06_deploy_reheal.py#save -->
```python title="examples/langgraph/06_deploy_reheal.py"
saver_a = MyceliumCheckpointSaver(HOST, A_HTTP)
graph_a = build().compile(checkpointer=saver_a, interrupt_before=["speak"])
graph_a.invoke({"prompt": prompt, "said": []}, config)
head_a = saver_a.get_tuple(config)
```

### ② The saved state reaches the other node

<a class="flow-step" id="step-2" href="#graph-flow" data-flow-step="2">▶ Show this step</a>

The script asks node B again and again until it has the same state. The entry can arrive before its contents. Then the
saver says that it is incomplete, and does not act as if nothing had been saved.

<!-- snippet: examples/langgraph/06_deploy_reheal.py#arrived -->
```python title="examples/langgraph/06_deploy_reheal.py"
try:
    head_b = saver_b.get_tuple(config)
except IncompleteCheckpoint as e:
    if not e.retriable:   # a refused read or a corrupt blob: waiting will not fix it (0.3.0)
        raise
    head_b = None
```

### ③ The model reaches it too

<a class="flow-step" id="step-3" href="#graph-flow" data-flow-step="3">▶ Show this step</a>

Node B is a small Rust program. It says which model it needs:

<!-- snippet: mycelium-reason/examples/reheal_node.rs#need -->
```rust title="mycelium-reason/examples/reheal_node.rs"
let _dep = require_model(&agent, &model, Duration::from_secs(5));
let mesh = MeshBlobStore::new(Arc::clone(&agent), Arc::clone(&store), Duration::from_secs(10));
```

When it has fetched the file, it offers the model under the same name:

<!-- snippet: mycelium-reason/examples/reheal_node.rs#bridge -->
```rust title="mycelium-reason/examples/reheal_node.rs"
let reg = serve_model(
    &agent,
    echo_profile(&model),
    echo_template(),
    Arc::new(EchoBackend) as Arc<dyn LlmBackend>,
)
.await
.expect("bridge serve_model failed");
```

### ④ The first node stops

<a class="flow-step" id="step-4" href="#graph-flow" data-flow-step="4">▶ Show this step</a>

The script stops node A. Then it sends a question to node B until node B answers it itself.

### ⑤ Carry on

<a class="flow-step" id="step-5" href="#graph-flow" data-flow-step="5">▶ Show this step</a>

The same graph is built again, with a saver that talks to node B. `invoke(None, …)` means: go on from what is saved.

<!-- snippet: examples/langgraph/06_deploy_reheal.py#resume -->
```python title="examples/langgraph/06_deploy_reheal.py"
Port.value = B_HTTP
saver_b_resume = MyceliumCheckpointSaver(HOST, B_HTTP)
graph_b = build().compile(checkpointer=saver_b_resume, interrupt_before=["speak"])
final = graph_b.invoke(None, config)
```

## What to try next

Six smaller scripts lead up to this one. Each shows one thing. The
[directory](../../examples/langgraph/README.md) says how to start the two nodes they share.

- `00_hello_skill.py`: use something that a node offers as a step in LangChain.
- `01_typed.py`: get an answer in a shape that is checked.
- `02_durable_state.py`: save, and read it back with a new client.
- `03_cross_node.py`: carry on through another node, with both nodes up.
- `04_routed.py`: see which node answered a question to a model.
- `05_traces.py`: read back what was asked and where it went.

## Where this matters

- [Developer](../develop/README.md): keep the state of a LangGraph program in the fleet by changing one line, and carry
  on elsewhere with a few more.
- [Operations](../operate/README.md): switch a machine off without losing the work that ran against it.
- Go deeper: [the saver](../../langgraph-checkpoint-mycelium/README.md) and
  [the guide on reasoning](../guide/15-reasoning-and-langgraph.md).
- Before: [ask for a model, and not for a machine](fleet-reasoning.md). Another framework:
  [several agents, one plan](strands-fleet.md).

## Tested by

- The CI job **Python SDK + LangGraph checkpointer** runs all seven scripts on every change (✓), and fails when an
  assertion does.
- The diagram's names are checked against the code (`scripts/check-scene-names.py`), and the code on this page is a
  copy that is compared with the example (`scripts/sync-snippets.py`).
