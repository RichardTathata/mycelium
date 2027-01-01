---
source: examples/eve_fleet_node.rs
scene: docs/examples/scenes/eve-weather.scene.jsonl
chapter: 10
themes: [develop, secure]
capabilities: [SE4, EX15]
patterns: [P11, P14, P17]
ci: "✓"
---

# Use a tool that was written for something else

## In brief

Somebody in Riverside has written a small agent with Eve, a TypeScript library for agents. It has one tool, which tells
the weather. The Community Garden would like to use that tool from its own fleet, and without changing the agent: it
belongs to somebody else, and it should go on working where it is.

Here one node takes the tool in and offers it to the others. From then on the fleet's own rules say who may call it.

In this example you will:

- load an agent's folder as it is;
- offer its tool to three nodes;
- call it as somebody who may, and as somebody who may not;
- ask afterwards why the second call was refused.

<div class="flow-player" id="eve-flow"
     data-flow-renderer="generic"
     data-flow-scene="examples/scenes/eve-weather.scene.jsonl"
     data-flow-label="A fleet uses a tool from an agent that was written for Eve">
<p>On the documentation site an animated diagram plays here. The figure below shows the same four steps.</p>
</div>

```mermaid
flowchart LR
  accTitle: An agent written for something else, used by a whole fleet
  accDescr: An agent that was written for Eve has one tool, which tells the weather. One node takes the tool in and offers it to the others. A forecaster calls it through another node. A visitor may not, and the refusal is on the record.
  c_f["forecaster"]
  c_v["visitor"]
  c_g{{"node 1"}}
  c_p(("node 3"))
  c_e["Eve's agent"]
  c_j[("evidence journal")]
  c_e -->|"① take the tool in: put in"| c_p
  c_p -->|"① take the tool in: gossip"| c_g
  c_f -->|"② allowed: call"| c_g
  c_g -->|"② allowed: call"| c_p
  c_p -->|"② allowed: call"| c_e
  c_e -->|"② allowed: answer"| c_p
  c_p -->|"② allowed: answer"| c_g
  c_g -->|"② allowed: answer"| c_f
  c_g -->|"② allowed: seal"| c_j
  c_v --x|"③ refused: call (refused: indeterminate)"| c_g
  c_g -->|"③ refused: seal"| c_j
  c_j -->|"④ ask why"| c_g
```

[How to read the diagrams](reading-the-diagrams.md) explains the shapes and colours.

## Run it

You need a Rust toolchain (the repository pins it in `rust-toolchain.toml`). You also need Node.js 24 or later. You need no model and no key. From the repository root:

```bash
npm ci --prefix examples/eve_weather
npm ci --prefix mycelium-ts && npm run build --prefix mycelium-ts
cargo build --example eve_fleet_node --features compliance,llm
cargo build --bin mycelium --features cli,tls,compliance,llm
node examples/eve_weather/run_demo.mjs
```

**You should see** a line for each step. These are some of them, shortened at `…`:

<!-- output: examples::eve_fleet_node -->
```text
unchanged: agent/ is eve 0.80.0's README example, agent/instructions.md, agent/tools/get_weather.ts, agent/agent.ts
loaded: weather (eve 0.80.0) — tools get_weather; skills instructions; model openai/gpt-5.4-mini read, not routed
fleet: three nodes ready; get_weather served from 127.0.0.1:9453
…
forecaster get_weather: PERMITTED — {"city":"Leeds","condition":"Sunny","temperatureF":72}
visitor get_weather: REFUSED — authority not established under policy rev-eve-weather: no allowance matches this action; the allow-list does not cover it
…
explained: the visitor's call refused at the gateway — authority not established, execution none — and the forecaster's permitted, each on the deciding gateway's record
…
EVE FLEET OK
```

## What this run shows, and what it does not

**What it asserts.** The script stops with an error unless each of these holds. The three files are the same, byte for
byte, as the example that Eve itself ships. The tool is listed on a node that does not run it. The forecaster gets its
answer, and the visitor gets a refusal. The journal has both, and says of the refusal that nothing was carried out. Last,
a test of the library runs over the same tool with a rule that asks for a person's approval: without it the tool is
refused, and an approval still counts after a restart.

**What is a stand-in.** The tool always says that it is sunny. No model runs: the script calls the tool itself, as an
agent's model would.

**What was in force.** The nodes talk over TLS, and each caller has a password of its own. The nodes are built with the
`compliance` feature. Without it a gateway does not check what a password is good for. The loader reads one version of
Eve, 0.80.0, and refuses others.

**What it does not exercise.**

- **Limitation:** the rest of Eve. The loader carries over tools, instructions, skills and schedules. It names what it
  does not know and refuses the folder, and does not leave something out in silence
  ([what lands where](../../examples/eve_weather/README.md#how-each-slot-of-an-eve-agent-directory-lands)).
- **Limitation:** the ways round the rules. They are applied by the node that takes a call from outside, here node 1.
  Another member of the fleet can ask node 3 directly, and node 3 runs the tool without a rule and without a record
  ([provider enforcement](../features/provider-enforcement.md) is the setting for a check there). And the loader's own
  small server answers any program on the same machine ([the Eve
  loader](../features/eve-loader.md#what-it-guarantees-and-what-it-does-not)).
- **Limitation:** a tool that is there by itself. It runs inside the loader, and the fleet has it only while the loader
  and node 3 run ([MCP tools](../features/mcp-tools.md)).
- **Limitation:** an approval on the way through the nodes. The test of the approval runs in a small fleet of its own,
  and does not run Eve's tool
  ([the same page](../features/eve-loader.md#what-it-guarantees-and-what-it-does-not)).

## Walkthrough

The script is [`run_demo.mjs`](../../examples/eve_weather/run_demo.mjs), and the agent is in
[`agent/`](../../examples/eve_weather/agent/tools/get_weather.ts). The code below is from the program that each node runs.

### ① Take the tool in

<a class="flow-step" id="step-1" href="#eve-flow" data-flow-step="1">▶ Show this step</a>

The loader reads the folder and offers what it finds over MCP, a protocol for tools. Node 3 connects to it, which the
code calls a bridge, and from then on offers the tool to the fleet:

<!-- snippet: examples/eve_fleet_node.rs#bridge -->
```rust title="examples/eve_fleet_node.rs"
let _bridge = match std::env::var("EVE_MCP_URL") {
    Ok(url) => {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
        loop {
            match agent.mcp().connect_mcp_server(url.clone()).await {
                Ok(handle) => break Some(handle),
                Err(e) => {
                    assert!(tokio::time::Instant::now() < deadline, "{name} never bridged {url}: {e}");
                    tokio::time::sleep(Duration::from_millis(250)).await;
                }
            }
        }
    }
    Err(_) => None,
};
```

### ② Somebody who may

<a class="flow-step" id="step-2" href="#eve-flow" data-flow-step="2">▶ Show this step</a>

All nodes are started with the same rules, and each applies them to the calls that come in through it. They name one tool
and one caller:

<!-- snippet: examples/eve_fleet_node.rs#policy -->
```rust title="examples/eve_fleet_node.rs"
let policy = ReferenceEvaluator::new("rev-eve-weather")
    .with_catalogue("cat-eve-weather", "1")
    .map_action("tools/call", resource.clone())
    .allow(Rule::new(format!("token:{ISSUER}/{ALLOWED}"), "tools/call", resource));
```

The forecaster asks node 1. That node does not have the tool, and knows who does.

### ③ Somebody who may not

<a class="flow-step" id="step-3" href="#eve-flow" data-flow-step="3">▶ Show this step</a>

There is no rule against visitors. There is none for them either, and that is enough to refuse.

### ④ Ask why

<a class="flow-step" id="step-4" href="#eve-flow" data-flow-step="4">▶ Show this step</a>

Each node writes down what it decides. The two lines that turn this on are:

<!-- snippet: examples/eve_fleet_node.rs#journal -->
```rust title="examples/eve_fleet_node.rs"
agent.with_action_evaluator(Arc::new(policy));
agent.with_evidence_journal(EvidenceJournal::open(data.join("evidence.log"), EvidenceProfile::Strict).expect("the evidence journal"));
```

Each call in the script has a name of its own, such as `eve-refused`. The script runs `mycelium explain` with that name
and the path of the journal, and prints what the journal has about the call. Afterwards it deletes the journal with
everything else; on a fleet of your own you run the same command.

## What to try next

- Let the visitor in: add a second `allow` with `token:fleet/visitor`, pass `resource.clone()` in the first, and build
  again. The script then stops where it
  expects a refusal.
- Run `node examples/eve_weather/run_client_grant.mjs`. The same tool now needs the approval of a person for each call,
  and the caller and the person both sign. The [directory](../../examples/eve_weather/README.md) says what to build
  first.

## Where this matters

- [Developer](../develop/README.md): use tools that others have written, in the language they chose.
- [Security](../secure/README.md): rules for a tool that knows nothing of them.
- Go deeper: [the Eve loader](../features/eve-loader.md), [MCP tools](../features/mcp-tools.md) and
  [authorising actions](../features/action-authorisation.md).

## Tested by

- The CI job **Eve fleet (an Eve agent directory, unchanged, on three nodes)** runs this example on every change (✓), and
  fails when a check in it does.
- The diagram's names are checked against the code (`scripts/check-scene-names.py`), and the code on this page is a
  copy that is compared with the example (`scripts/sync-snippets.py`).
