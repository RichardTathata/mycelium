# LangChain and AutoGen agents that call a fleet

Agents made with LangChain or AutoGen find out what a fleet can do, and use it as tools. They contain nothing of Mycelium: they speak A2A, and so does the fleet's gateway.

You need the [shared setup](../README.md#shared-setup) with Ollama and Python. From the repository root:

```bash
cargo build --bin skillrunner --features a2a      # without `a2a` there is no such door
(cd examples/community && ./start.sh)             # the fleet; its gateway is at port 9050
pip install -r examples/a2a_langchain/requirements.txt

python examples/a2a_langchain/langchain_agent.py
python examples/a2a_langchain/autogen_agent.py
(cd examples/community && ./stop.sh)
```

You see the list of skills that was found, and then how the agent calls one of them. One question takes a minute or more on a machine without a graphics card.

| To change | Set |
|---|---|
| the question | `QUERY` |
| the model | `OLLAMA_MODEL`. Small models sometimes choose the wrong tool. `qwen3:14b` was reliable. Or set `OPENAI_API_KEY` |
| the fleet | `MYCELIUM_URL` |

Start another skill while it runs, with `skillrunner --skill my_skill.toml`. The next time an agent looks, it is on the list.

How the door works, and how to close it, is in [tools and agents](../../docs/develop/tools-and-agents.md#open-the-doors-to-the-outside) and
[two doors](../../docs/examples/two-doors.md).
