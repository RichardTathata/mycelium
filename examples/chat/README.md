# A chat that finds its tools in the fleet

A model answers questions in a browser, with tools that other nodes offer. It looks for them before each answer. Start another tool while you chat, and the model has it for the next question.

You need the [shared setup](../README.md#shared-setup) with Ollama. From the repository root:

```bash
cargo build --example three_node_demo
ollama pull llama3.1:8b            # optional: a second model that checks the answers
cd examples/chat
./demo.sh                          # starts the fleet, and lets two tools join while it runs
```

Open `http://localhost:8080` for the chat, and `http://localhost:8090` to see the nodes. `./start.sh` and `./stop.sh` start and stop the fleet without the demonstration.

| Ask | Answered by |
|---|---|
| "what's the weather in Tokyo?" | `weather` |
| "what is 330 times 1024?" | `calculate` |
| "what happens in Hyperion?" | `book_plot`, which joins later |
| "how does Dan Simmons fit into 1990s SF?" | `sf_lookup`, which joins later |

One node, the verifier, takes an answer apart and strikes what the tools did not say. The chat cannot call it as a tool. Without its model it uses the first one.

Set `OLLAMA_BASE_URL`, `OLLAMA_MODEL` and `VERIFIER_MODEL` before `start.sh` to use other models, or any service that speaks the OpenAI protocol.

All roles are in one program, [`three_node_demo.rs`](../three_node_demo.rs). To add a tool, write a function there and hand it to `register`. What tools are in a fleet is in
[tools and agents](../../docs/develop/tools-and-agents.md). For agents that call other agents, see [`community`](../community/README.md).
