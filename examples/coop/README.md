# The Food-Rescue Co-op

Depots collect food that would be thrown away and bring it to kitchens. Nobody is in charge: each depot says what it can do, and takes work when it is free. Each of these programs shows one thing in this world.

| In the co-op | With you |
|---|---|
| a depot | a site, a service, a worker |
| a donation | a request, a job |
| a kitchen | a customer, or a system that uses your results |
| a limit for purchases | authority that somebody has been given |
| another co-op | a partner with systems of its own |
| a depot goes quiet | a machine or a line fails |

## Run them

With the [shared setup](../README.md#shared-setup), one of them:

```bash
cargo run -p mycelium-coop-examples --bin stigmergy
```

or all that need no model, as CI does: `./ci_smoke.sh`, in this directory. While a program runs, each depot answers questions about itself at the port it prints: `curl http://127.0.0.1:<port>/.well-known/agent-facts.json`.

| | Program | Shows |
|---|---|---|
| 01 | `mailbox_llm` | [hand a question to one node, and get the answer back](../../docs/examples/mailbox-llm.md) |
| 02 | `stigmergy` | [pass over a depot that is full, without asking it](../../docs/examples/stigmergy.md) |
| 03 | `elastic_intent` | [keep two or three depots on the morning rush](../../docs/examples/elastic-intent.md) |
| 04 | `provisioning` | [what is missing is installed, and comes back when its host is gone](#04--provisioning--the-flagship) |
| 05 | `federation_facts` | [find a service in another organisation](#05--federation_facts) |
| 06 | `rotation` | [give a node a new key while it works](#06--rotation) |
| 07 | `consensus` | [two groups have to agree, each for itself](#07--consensus) |
| 08 | `llm_pipeline` | [agents pass work on through stages](#08--llm_pipeline) |
| 09 | `mcp_toolgrowth` | [an agent gets a tool that nobody had](#09--mcp_toolgrowth) |
| 10 | `llm_council` | [different agents make one plan together](#10--llm_council) |
| 11 | `catalog` | [install a tool after the library it came from is gone](../../docs/examples/catalog.md) |
| 12 | `diagnostics` | [ask any node what is wrong](../../docs/examples/diagnostics.md) |
| 13 | `procurement_authority` | [let an agent buy for the kitchen, up to a limit](../../docs/examples/procurement-authority.md) |
| 14 | `card_feed` | [report which card an agent runs under, from every copy](../../docs/examples/card-feed.md) |
| | `model_deploy`, `reheal_deploy` | [with a real model](#with-a-real-model) |

## Browser showcases

Four of them can be watched in a browser, until you stop them:

| Program | Open | Run |
|---|---|---|
| `stigmergy_viz` | `http://127.0.0.1:8092/` | `cargo run -p mycelium-coop-examples --bin stigmergy_viz --features metrics` |
| `llm_council_viz` | `http://127.0.0.1:8094/` | `cargo run -p mycelium-coop-examples --bin llm_council_viz --features metrics` |
| `catalog_viz` | `http://127.0.0.1:8098/` | `cargo run -p mycelium-coop-examples --features wasm,metrics --bin catalog_viz` |
| `provisioning_viz` | `http://127.0.0.1:8101/` | `cargo run -p mycelium-coop-examples --features wasm,metrics --bin provisioning_viz` |

### 04 — `provisioning` ⭐ (the flagship)

```bash
cargo run -p mycelium-coop-examples --features wasm --bin provisioning
```

Donations need a route, and no depot can plan one. They wait in a queue. A depot sees that something is asked for, installs the planner, and the queue empties. Then this depot is stopped. New donations wait, a second depot installs the
planner, and they go through as well. In a third part, a new version runs beside the old one until a person accepts it ([try it in the shadow](../../docs/operate/capability-lifecycle.md#try-it-in-the-shadow)). The planner is a
stand-in that hands back what it gets.

### 05 — `federation_facts`

```bash
cargo run -p mycelium-coop-examples --bin federation_facts
```

Two co-ops, each with a fleet and a certificate authority of its own. One reads what the other says of itself, checks the signature, and sees that the other can plan routes. A copy that somebody has changed is noticed
([AgentFacts](../../docs/features/agentfacts.md)).

### 06 — `rotation`

```bash
cargo run -p mycelium-coop-examples --bin rotation
```

A depot says something about itself and signs it. Then it gets a new key. At the other depot, what stands under the old key no longer counts, and what the depot signs anew does ([certificates](../../docs/operations/cert-rotation.md)).

### 07 — `consensus`

```bash
cargo run -p mycelium-coop-examples --bin consensus
```

A large donation needs cold rooms in the north and in the south. Each side has to agree with a majority of its own. With a third group that has no voters, nothing is decided, as nobody can speak for it. At last, a decision that was
made for a short time runs out ([agreement](../../docs/develop/agreeing.md)).

### 08 — `llm_pipeline`

```bash
cargo run -p mycelium-coop-examples --bin llm_pipeline
```

Two agents, two stages. Each agent takes an item from the longer queue, asks its model, and passes the item on. The model is a stand-in that repeats its question, so you can see in the result that the item went through both stages
([share out work](../../docs/develop/coordinating-work.md)).

### 09 — `mcp_toolgrowth`

```bash
cargo run -p mycelium-coop-examples --features wasm --bin mcp_toolgrowth
```

In the middle of its work an agent needs to turn kilograms into tonnes, and no node has a tool for it. It says what it needs. A host fetches the signed component, checks it, starts it, and offers it as an MCP tool. The agent finds it, calls
it, and goes on. The sum is done in the component that has just arrived, and nowhere in this program.

### 10 — `llm_council`

```bash
cargo run -p mycelium-coop-examples --bin llm_council
```

Three agents each look at a donation from their own side: how long it keeps, how to bring it there, who must not eat it. A fourth makes a plan of the three. A fifth finds fault with it, and sends it back until it is good enough. They never
speak to each other. Each only takes from its queue.

One agent puts the three parts together, and remembers them until all are there. To have several of those, give the parts that belong together one key, and fetch them with `take_by_key`.

## With a real model

These two need Ollama and a model file in the GGUF format, and CI does not run them.

```bash
curl -L -o /tmp/stories15M-q4_0.gguf https://huggingface.co/ggml-org/models/resolve/main/tinyllamas/stories15M-q4_0.gguf      # 19 MB
MODEL_GGUF=/tmp/stories15M-q4_0.gguf cargo run -p mycelium-coop-examples --features wasm --bin model_deploy
MODEL_GGUF=/tmp/stories15M-q4_0.gguf cargo run -p mycelium-coop-examples --features wasm --bin reheal_deploy
```

`model_deploy` puts the model and its settings into a library, as two signed files. A host with enough room fetches both, loads them into Ollama, and answers with real text. `reheal_deploy` then stops that host, and another one takes over.
The same with a stand-in for the model, in CI, is [the last of the LangGraph examples](../langgraph/README.md).

[Errors, tests and habits](../../docs/develop/building-on-it.md) says what these programs do alike, such as how they wait for each other.
