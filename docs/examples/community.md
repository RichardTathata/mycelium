---
source: examples/community
members: [examples/invoke_skill.rs]
scene: docs/examples/scenes/community.scene.jsonl
chapter: 5
themes: [develop]
capabilities: [GC20]
patterns: [P11]
ci: "✓"
---

# Let one agent ask two others for help, by name

## In brief

The newsletter of Riverside needs an article. Nobody wants one large prompt that does everything. So there are three
small agents: one collects findings, one writes, and one gets the two to work together. A fourth can check claims. Each
is a text file with a prompt in it, and each runs on a node of its own.

The agent in charge knows the other two only by what they do. It does not know where they run. An agent like this is
called a skill.

In this example you will:

- start four skills from four files, without writing code;
- ask one of them for an article, from outside;
- see it call a researcher and a writer as its tools;
- do all this with a stand-in for the model, or with a model of your own.

<div class="flow-player" id="skills-flow"
     data-flow-renderer="generic"
     data-flow-scene="examples/scenes/community.scene.jsonl"
     data-flow-label="A client asks an orchestrator, which calls a researcher and a writer">
<p>On the documentation site an animated diagram plays here. The figure below shows the same five steps.</p>
</div>

```mermaid
flowchart LR
  accTitle: Four skills in four files, and one asks two others for help
  accDescr: Four skills run on four nodes and announce themselves. A client asks the orchestrator for an article. Its model asks for two tools, and each one is a skill on another node: the researcher, then the writer.
  c_u["you"]
  c_o{{"orchestrator"}}
  c_r(("researcher"))
  c_w(("writer"))
  c_v(("verifier"))
  c_r -->|"① four skills"| c_o
  c_w -->|"① four skills"| c_o
  c_v -->|"① four skills"| c_o
  c_u -->|"② ask"| c_o
  c_o -->|"③ research: call"| c_r
  c_r -->|"③ research: answer"| c_o
  c_o -->|"④ write: call"| c_w
  c_w -->|"④ write: answer"| c_o
  c_o -->|"⑤ answer"| c_u
```

[How to read the diagrams](reading-the-diagrams.md) explains the shapes and colours.

## Run it

You need a Rust toolchain (the repository pins it in `rust-toolchain.toml`). You also need Python 3 and `curl`, and no model. The first command builds the program that runs a skill, the
second starts the four skills with a stand-in model, asks for an article and stops them. From the repository root:

```bash
cargo build --bin skillrunner --features a2a
./examples/community/ci_smoke.sh
```

**You should see**, after a line that names the test case:

<!-- output: examples/community/ci_smoke.sh::community-demo -->
```text
✓ mock LLM serving on :14434
✓ 4 skills + 8 schemas converged on the mesh
✓ agent card lists 4 skills with inputSchema + descriptions
✓ A2A routes and management dashboard coexist
✓ orchestrator pipeline completed through researcher → writer (mock-verified string content)
✓ all skillrunners exited on SIGTERM

demo smoke: ALL PASS
```

To read a real article, install [Ollama](https://ollama.com), fetch the model `llama3.2`, and run
`./examples/community/demo.sh`. While it runs, `http://localhost:9050/mgmt` shows the skills. Stop it with
`./examples/community/stop.sh`.

## What this run shows, and what it does not

**What it asserts.** The script stops with an error unless each of these holds. All four skills are visible to the
orchestrator, and so are eight descriptions of what they take and give. The list that the orchestrator shows to clients
names all four, and says for the orchestrator which fields a request has. A request for an article comes back completed, with the article in it. All four programs stop when they are told
to.

**What is a stand-in.** The model is a small Python program. It always asks for the researcher first and then for the
writer, and it always gives the same article. So the run shows that the skills work together, and not that a model
chooses well. The nodes run as separate programs on one machine.

**What was in force.** No TLS and no password: the skills listen on this machine only. Each file sets how many calls its
skill takes at once, and lets anybody call it.

**What it does not exercise.**

- **Limitation:** what a real model does. It may leave out a tool, or call one with the wrong fields
  ([skills: what it is](../features/skills.md#what-it-is)).
- **Limitation:** two skills that offer the same thing. The orchestrator takes one that it finds and does not share the
  work out between them ([skills: when to use it, and when not](../features/skills.md#when-to-use-it-and-when-not)).
- **Limitation:** who may call a skill. The files have a list for it, `authorized_callers`. **In the build on this page
  nobody checks that list**, whatever you write into it: the check is only in a build with the `compliance` feature.
  Nor can `skillrunner` be given a password for its HTTP side, or rules to check a call against
  ([skills: what it guarantees, and what it does not](../features/skills.md#what-it-guarantees-and-what-it-does-not)).
- **Limitation:** a tool that fails. The error goes back to the model as text, and the model may still write an article.
  The task then comes back as completed ([skills: what it is](../features/skills.md#what-it-is)).

## Walkthrough

### ① Four files, four nodes

<a class="flow-step" id="step-1" href="#skills-flow" data-flow-step="1">▶ Show this step</a>

A skill's file has a part that says what it offers. This is the researcher's:

<!-- snippet: examples/community/researcher.skill.toml#offer -->
```toml title="examples/community/researcher.skill.toml"
[capability]
ns          = "llm"
name        = "researcher"
description = "Researches a topic and returns structured findings"
ttl_secs    = 60
```

Further down come the fields it takes, the prompt, and the address of the model. `skillrunner --skill` with the name of
the file starts a node that offers the skill until it is stopped.

### ② Ask for an article

<a class="flow-step" id="step-2" href="#skills-flow" data-flow-step="2">▶ Show this step</a>

The orchestrator has an HTTP side. It speaks A2A, a protocol with which agents of different makers call each other. Any
client that knows it can send a task:

<!-- snippet: examples/community/ci_smoke.sh#ask -->
```bash title="examples/community/ci_smoke.sh"
RESP=$(curl -sf -X POST "$GATEWAY/a2a" -H 'Content-Type: application/json' \
    --max-time 150 -d '{
      "jsonrpc":"2.0","id":1,"method":"tasks/send",
      "params":{"skillId":"llm/orchestrator","message":{"role":"user","parts":[
        {"type":"text","text":"{\"topic\":\"ci smoke topic\",\"style\":\"technical\"}"}]}}}') \
    || fail "tasks/send transport failure"
```

### ③ It asks the researcher

<a class="flow-step" id="step-3" href="#skills-flow" data-flow-step="3">▶ Show this step</a>

The orchestrator's file lists two tools, by what they do:

<!-- snippet: examples/community/orchestrator.skill.toml#tools -->
```toml title="examples/community/orchestrator.skill.toml"
tools = ["llm/researcher", "llm/writer"]
```

For each call, `skillrunner` looks up a node that offers the tool, and tells the model which fields the tool takes. When
the model asks for the tool, `skillrunner` sends the call there and hands the answer back to the model.

### ④ It asks the writer

<a class="flow-step" id="step-4" href="#skills-flow" data-flow-step="4">▶ Show this step</a>

The findings are in the conversation now. The model asks for the writer and passes them on. Nothing in the program says
that the researcher comes first: the prompt does.

### ⑤ The article comes back

<a class="flow-step" id="step-5" href="#skills-flow" data-flow-step="5">▶ Show this step</a>

The model's last answer has no more tool calls in it, so it is the result. The verifier was running all the time, and
nobody called it, because it is not in the list of tools.

## What to try next

- Put `"llm/verifier"` into the orchestrator's list of tools, and tell the prompt to have the article checked before it
  is returned. You need a real model for this: the stand-in asks for the first two only.
- Write a skill of your own. Copy `examples/skills/hello.skill.toml`, change the name and the prompt, give it a port
  that is free (the file has 7950, which the orchestrator uses) and `127.0.0.1:7950` as a peer, and start it with `skillrunner --skill` while the demo runs.
- Call one skill from a small Rust program, `examples/invoke_skill.rs`. `examples/community/invoke.sh` uses it when the
  Python package is not installed.

## Where this matters

- [Developer](../develop/README.md): give each agent one task, and let agents find each other by what they do.
- Go deeper: [the guide on skills](../develop/tools-and-agents.md), [skills](../features/skills.md) and
  [A2A](../features/a2a.md).
- Before: [hand a question to one node](mailbox-llm.md), where the prompt lives in a Rust program.

## Tested by

- The CI job **Demo smoke (community cluster + mock LLM)** runs `examples/community/ci_smoke.sh` on every change (✓), and
  fails when a check in it does. It starts the four files with the model's address replaced by the stand-in's.
- `demo.sh`, which needs a real model, and `invoke_skill.rs` are not run in CI.
- The diagram's names are checked against the code (`scripts/check-scene-names.py`), and the code on this page is a
  copy that is compared with the example (`scripts/sync-snippets.py`).
