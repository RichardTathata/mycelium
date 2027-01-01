# LangGraph on Mycelium, in seven steps

Each program adds one thing to the one before. The last one is the whole story:
[carry on with a conversation on another machine](../../docs/examples/langgraph.md) shows it as a moving diagram, walks through its code, and says what it does not show.

| Program | What it adds |
|---|---|
| `00_hello_skill.py` | a skill of the fleet is a LangChain `Runnable` |
| `01_typed.py` | an answer in a form that you have defined |
| `02_durable_state.py` | the state of a graph is kept in the fleet |
| `03_cross_node.py` | another node goes on with it |
| `04_routed.py` | a model is asked for by name, and the fleet finds it |
| `05_traces.py` | read afterwards what the graph did, and why |
| `06_deploy_reheal.py` | the node with the model dies, and another one takes over its work. It starts its own nodes |

You need the [shared setup](../README.md#shared-setup) with Python. From the repository root, build the node and install the Python side:

```bash
cargo build -p mycelium-reason --features llm,gateway --example reason_node
pip install './mycelium-py[typed]' ./langgraph-checkpoint-mycelium langgraph httpx
```

Start two nodes, each in a terminal of its own:

```bash
BIND_PORT=7101 HTTP_PORT=8101 MODEL=fable-mini BLOB_DIR=/tmp/blobs-a ./target/debug/examples/reason_node
BIND_PORT=7102 HTTP_PORT=8102 BOOTSTRAP=127.0.0.1:7101 MODEL=fable-mini BLOB_DIR=/tmp/blobs-b ./target/debug/examples/reason_node
```

Then run a step:

```bash
MYCELIUM_TEST_PORT=8101 MYCELIUM_TEST_PORT_B=8102 python examples/langgraph/03_cross_node.py
```

Each ends with `RUNG … OK`. The model is a stand-in that repeats its question, so nothing has to be downloaded, and CI runs all of them. Without the two variables, a program says so and does nothing.

Here LangGraph runs **on** the fleet. For an agent that only **calls** a fleet, see [`a2a_langchain`](../a2a_langchain/README.md).
