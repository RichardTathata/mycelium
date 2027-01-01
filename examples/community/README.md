# Skills: agents in files

[Let one agent ask two others for help, by name](../../docs/examples/community.md) shows this example as a moving diagram,
walks through its files, and says what it does not show. Start there.

| File | What it is | Port |
|---|---|---|
| [`orchestrator.skill.toml`](orchestrator.skill.toml) | asks the researcher and the writer; HTTP on 9050 | 7950 |
| [`researcher.skill.toml`](researcher.skill.toml) | collects findings on a topic | 7952 |
| [`writer.skill.toml`](writer.skill.toml) | writes an article from findings | 7953 |
| [`verifier.skill.toml`](verifier.skill.toml) | checks claims against sources; no other skill here calls it | 7955 |
| [`ci_smoke.sh`](ci_smoke.sh), [`mock_llm.py`](mock_llm.py) | the run in CI, and its stand-in for the model | 14434 |
| [`demo.sh`](demo.sh) | the run with a real model, and a second researcher that joins | |
| [`sample-output/`](sample-output/gossip-protocols.md) | articles from runs with a real model | |

## Manual

The toolchain and Ollama are in the [shared setup](../README.md#shared-setup).

```bash
cargo build --bin skillrunner
cd examples/community
./start.sh                                        # the four skills; logs are in logs/
./invoke.sh "gossip protocols"                    # a topic
./invoke.sh "Rust ownership" casual 8             # a style, and how many findings
./stop.sh
```

While it runs, `http://localhost:9050/mgmt` lists the skills and the last calls.

What a skill file may say is in [the guide on skills](../../docs/develop/tools-and-agents.md#make-an-agent-a-node) and
[the manual](../../docs/reference/skillrunner.html).
