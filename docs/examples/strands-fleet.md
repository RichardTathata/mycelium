---
source: examples/strands_fleet_node.rs
scene: docs/examples/scenes/strands-fleet.scene.jsonl
chapter: 10
themes: [develop, secure]
capabilities: [EX13]
patterns: [P14, P1, P17]
ci: "✓"
---

# Several agents, one plan, and one who may send a van

## In brief

Three agents of the Food-Rescue Co-op of Riverside plan the evening run. One collects what bakeries have left and who
needs meals. One makes the plan. One sends the vans. They are written with Strands, a Python library for agents, and
they talk to three nodes.

Only the courier may send a van, because the co-op has appointed it. The planner may well try: an agent does what its
model says. So the node that the agent calls decides, and not the agent. And when that node is switched off, the courier
should remember which van has gone.

In this example you will:

- let two agents plan together, with questions answered on different nodes;
- see the planner refused when it tries to send a van;
- see the courier allowed, with its appointment on the record;
- stop a node, and carry on with the same conversation at another.

<div class="flow-player" id="strands-flow"
     data-flow-renderer="generic"
     data-flow-scene="examples/scenes/strands-fleet.scene.jsonl"
     data-flow-label="Three agents plan a run, and only the one who was appointed sends a van">
<p>On the documentation site an animated diagram plays here. The figure below shows the same four steps.</p>
</div>

```mermaid
flowchart LR
  accTitle: Three agents, three nodes, and one who may send a van
  accDescr: A collector asks a bakery and a kitchen and hands over to a planner. The planner may plan and may not send a van, and is refused. The courier, who was appointed for it, sends one. Then a node stops, and the courier carries on at another with the conversation it had.
  c_co["collector"]
  c_pl["planner"]
  c_cu["courier"]
  c_k{{"kitchen"}}
  c_h{{"hub"}}
  c_d{{"depot"}}
  c_j[("evidence journal")]
  c_co -->|"① plan: call"| c_k
  c_k -->|"① plan: call"| c_h
  c_h -->|"① plan: answer"| c_k
  c_k -->|"① plan: answer"| c_co
  c_pl --x|"② not appointed: call (refused: indeterminate)"| c_h
  c_h -->|"② not appointed: seal"| c_j
  c_cu -->|"③ appointed: call"| c_h
  c_h -->|"③ appointed: call"| c_d
  c_d -->|"③ appointed: answer"| c_h
  c_h -->|"③ appointed: answer"| c_cu
  c_h -->|"③ appointed: seal"| c_j
  c_h -->|"④ the hub stops: gossip"| c_d
  c_cu -->|"④ the hub stops: call"| c_d
  c_d -->|"④ the hub stops: answer"| c_cu
```

[How to read the diagrams](reading-the-diagrams.md) explains the shapes and colours.

## Run it

You need a Rust toolchain (the repository pins it in `rust-toolchain.toml`). You also need Python 3.11 or later, in an environment of its own. You need no model and no key. From the
repository root:

```bash
cargo build --example strands_fleet_node --features tls,a2a,compliance
pip install ./mycelium-py ./strands-session-mycelium cryptography httpx
python examples/strands_fleet/run_demo.py
```

**You should see** a line for each check. These are some of them, shortened at `…`:

<!-- output: examples::strands_fleet_node -->
```text
   ✓ authority up; it appointed the courier to dispatch, and nothing else
…
   ✓ collector handed to planner
   ✓ the collector, through the kitchen node, got the bakery's answer and the kitchen's
…
   ✓ the refusal is in the hub's evidence journal: token:fleet/planner, depot/dispatch, indeterminate, nothing executed
…
   ✓ the depot dispatched van 1
   ✓ the hub permitted it, on the record, naming the appointment it relied on
…
   ✓ hub stopped
   ✓ the courier resumed with the conversation it had (4 messages, van 1 in it)
   ✓ the depot dispatched van 2 — with the hub gone
…
STRANDS FLEET OK
```

## What this run shows, and what it does not

**What it asserts.** The script stops with an error unless each of these holds. The two agents plan, one after the other,
and get the answers from two nodes. The planner is refused, and so it is when it shows the courier's appointment as its
own. Both refusals are in the journal of the node that decided, and nothing was carried out. The courier's calls are
allowed, and the journal names the appointment. After the hub has stopped, the courier has the same conversation as
before, and the plan can still be read.

**What is a stand-in.** The agents follow a script, and no model decides anything. The bakery, the kitchen and the depot
give fixed answers. No van leaves.

**What was in force.** Three nodes run, and the co-op's authority as a fourth program. The nodes talk over TLS. Every
agent has a password of its own, and that is how a node knows which agent calls. The appointment is signed by an
authority of the co-op, and the courier signs each call as well. Each node has a journal on disk. The nodes are built
with the `compliance` feature. Without it a gateway does not check what a password is good for.

**What it does not exercise.**

- **Limitation:** a member of the fleet that calls the depot directly. The rules are applied by the node that takes an
  agent's call from outside. The depot itself sends a van for any node of the fleet that asks, without a rule and
  without a record. A check at the depot is a setting that this example does not turn on
  ([provider enforcement](../features/provider-enforcement.md)).
- **Limitation:** an authority that stops. It tells the nodes every second that no appointment has been taken back, and
  they believe that for five seconds. Without it the courier is refused after that, although its appointment holds for
  twelve hours ([mandates: what this does not establish](../guide/21-mandates.md#what-this-does-not-establish)).
- **Limitation:** what a real model would do. The script tries one forbidden thing, and a model may try others. The node
  decides in the same way ([authorising actions](../features/action-authorisation.md)).
- **Limitation:** a node that stops in the middle of a call, or before others have what it wrote. The script waits until
  the depot holds both conversations
  ([what the session store does not
  establish](../../strands-session-mycelium/README.md#what-this-does-not-establish)).
- **Limitation:** an appointment that is taken back. None is here
  ([mandates: what they guarantee, and what they do
  not](../features/mandates.md#what-it-guarantees-and-what-it-does-not)).
- **Limitation:** two appointments for the same job. Each node compares those that it has seen itself, so it is up to the
  authority to give out only one ([mandates: what this does not
  establish](../guide/21-mandates.md#what-this-does-not-establish)).
- **Limitation:** several machines. All of it runs on one
  ([what is proven](../operations/what-is-proven.md#strands-agents-three-nodes-plan-task)).

## Walkthrough

The agents are in [`run_demo.py`](../../examples/strands_fleet/run_demo.py) and
[`fleet.py`](../../examples/strands_fleet/fleet.py). The code below is from the program that each node runs.

### ① Two agents make a plan

<a class="flow-step" id="step-1" href="#strands-flow" data-flow-step="1">▶ Show this step</a>

Each agent has one tool, with which it asks the fleet for something by name. It sends the question to its own node, and
that node finds out who can answer. Each node answers for one thing:

<!-- snippet: examples/strands_fleet_node.rs#serve -->
```rust title="examples/strands_fleet_node.rs"
let reply = answer(&skill, &String::from_utf8_lossy(&req.payload()));
agent.service().rpc_respond(&req, reply.into_bytes());
```

Strands keeps the state of the two agents, and `strands-session-mycelium` puts it into the fleet.

### ② One without an appointment

<a class="flow-step" id="step-2" href="#strands-flow" data-flow-step="2">▶ Show this step</a>

These are the rules. All agents may ask the bakery and the kitchen. For sending a van, the rule asks for an appointment,
whoever calls:

<!-- snippet: examples/strands_fleet_node.rs#policy -->
```rust title="examples/strands_fleet_node.rs"
if skill == MANDATED_SKILL {
    policy = policy.allow(Rule::new("*", "skill.invoke", resource).requiring_mandate(SCOPE));
} else {
    for (agent_name, _, _) in &agents {
        policy = policy.allow(Rule::new(format!("token:{ISSUER}/{agent_name}"), "skill.invoke", resource.clone()));
    }
}
```

The planner has none, so the hub cannot establish that it may. It refuses, and nothing is sent. The journal calls this
`indeterminate`: not forbidden, and not allowed by anybody either
([the three answers](procurement-authority.md)). The planner then tries
with the courier's appointment. That does not help, because the appointment says whose it is.

### ③ One with an appointment

<a class="flow-step" id="step-3" href="#strands-flow" data-flow-step="3">▶ Show this step</a>

The authority made one appointment when it started, from its own settings. It gives out no other, whoever asks.

<!-- snippet: examples/strands_fleet_node.rs#appointment -->
```rust title="examples/strands_fleet_node.rs"
let mandate = Mandate {
    holder: PrincipalId::new(format!("token:{ISSUER}/{}", env("APPOINT"))).unwrap(),
    established_by: PrincipalId::new(AUTHORITY).unwrap(),
    purpose: "dispatch tonight's redistribution runs".into(),
    scope: SCOPE.into(),
    operations: vec![format!("skill.invoke:skill:{MANDATED_SKILL}")],
    epoch: 1,
    term: TermId::new("t1").unwrap(),
    valid_from_ms: 0,
    valid_until_ms: wall_ms() + 12 * 3_600_000,
};
```

The courier sends this along with its call, and a signature of its own that holds for this one call.

### ④ A node stops, and the work goes on

<a class="flow-step" id="step-4" href="#strands-flow" data-flow-step="4">▶ Show this step</a>

Every message of a conversation is claimed before it is written. The nodes agree on each claim, so that two writers do
not write over each other. That is why each node has a vote, and two of three are enough:

<!-- snippet: examples/strands_fleet_node.rs#voter -->
```rust title="examples/strands_fleet_node.rs"
let _voter = agent.consensus().start_consensus_listener(Default::default());
```

The script stops the hub and builds the courier again, at the depot. It reads the conversation from there and goes on
with the second van.

## What to try next

- Appoint the planner in place of the courier: change `APPOINT` in `run_demo.py`. The script stops at its first check,
  which says who was appointed.
- Put a real model into the agents. `ScriptedModel` in `fleet.py` takes the place of one, and any model that Strands
  knows fits there. The plan is then no longer the same each time, and some checks have to change.

## Where this matters

- [Developer](../develop/README.md): keep the conversations of Strands agents in the fleet, and call the fleet from them.
- [Security](../secure/README.md): what an agent may do is decided by the node through which it comes in.
- Go deeper: [the session store](../../strands-session-mycelium/README.md), [A2A](../features/a2a.md) and
  [mandates](../features/mandates.md).
- Another framework: [carry on with a conversation on another machine](langgraph.md).

## Tested by

- The CI job **Strands fleet (three nodes, one plan)** runs this example on every change (✓), and fails when a check in
  it does.
- The diagram's names are checked against the code (`scripts/check-scene-names.py`), and the code on this page is a
  copy that is compared with the example (`scripts/sync-snippets.py`).
