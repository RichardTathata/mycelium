---
source: mycelium-guardrails/examples/guardrail_fleet.rs
members: [mycelium-guardrails/examples/guardrail_wedge.rs, mycelium-guardrails/examples/guardrail_viz.rs]
scene: docs/examples/scenes/guardrail-fleet.scene.jsonl
chapter: 6
themes: [secure, audit]
features: [guardrails, audit-trail]
patterns: [P16, P17]
ci: "✓"
---

# Keep agents within their limits, and know which limits hold

## In brief

The co-operatives of Riverside share food and energy across two regions, and agents do part of the work. One agent should
keep to its own region. One should never move money. And nobody but the coordinator may settle the accounts.

These three wishes are not equally strong. The first two are promises that an agent keeps about itself, and an agent that
has gone wrong may not keep them. The third is kept by somebody else. This example shows all three, and says of each how
far you can rely on it.

In this example you will:

- limit an agent to its region, and see it ignore work for another one;
- forbid an agent a tool, and see it refuse itself;
- let only one caller through to a service, and see another turned away;
- find the record of that refusal from a node that was not involved.

<div class="flow-player" id="limits-flow"
     data-flow-renderer="generic"
     data-flow-scene="examples/scenes/guardrail-fleet.scene.jsonl"
     data-flow-label="Three agents are kept within their limits in three ways">
<p>On the documentation site an animated diagram plays here. The figure below shows the same four steps.</p>
</div>

```mermaid
flowchart LR
  accTitle: Three ways to keep an agent within its limits
  accDescr: An agent takes no notice of work for another region. Another refuses itself a tool that its policy forbids. A third is refused by somebody else: the node that settles accounts lets only the coordinator in, and seals the refusal into its audit chain, where another node finds it.
  subgraph c_gn["region-north"]
    c_n(("north"))
  end
  subgraph c_gs["region-south"]
    c_s(("south"))
  end
  c_c(("coordinator"))
  c_p(("planner"))
  c_x(("settlement"))
  c_r(("rogue"))
  c_j[("audit chain")]
  c_c -->|"① another region"| c_s
  c_c -->|"① another region"| c_n
  c_p --x|"② a forbidden tool (refused: ToolDenied)"| c_p
  c_r --x|"③ a stranger: call (refused: Denied)"| c_x
  c_c -->|"③ a stranger: call"| c_x
  c_x -->|"③ a stranger: answer"| c_c
  c_x -->|"④ the record: seal"| c_j
  c_j -->|"④ the record: take out"| c_p
```

[How to read the diagrams](reading-the-diagrams.md) explains the shapes and colours.

## Run it

You need a Rust toolchain (the repository pins it in `rust-toolchain.toml`) and permission to open loopback sockets. From the repository root:

```bash
cargo run -p mycelium-guardrails --features compliance --example guardrail_fleet
```

**You should see** one line for each limit, and after the third one the record of the refusal. The program calls the three
limits tiers: A is the region, B the forbidden tool and C the list of callers. Here it is shortened at `…`:

<!-- output: mycelium-guardrails/ci_smoke.sh::guardrail_fleet -->
```text
mesh: 6 tls nodes formed (coordinator, north, south, planner, settlement, rogue)
✓ Tier A: region-north agent structurally ignored a region-south signal (boundary drop)
✓ Tier B: agent blocked from the denied tool 'wire_transfer' at its state transition
settlement: policy strength report (which clause is which guarantee — the legibility):
  · act_within_groups [Tier A — self-imposed prevention (boundary drop)] — boundary admits groups: region-north, region-south
  · deny_tools [Tier B — self-imposed (state transition)] — these tools are always blocked: shell
  · authorized_callers [Tier C — hard prevention (provider-rejected)] — only these callers may invoke guarded capabilities: 127.0.0.1:31105
…
  [seq 0] caller 127.0.0.1:31110 was DENIED coop.settle (sealed, hash bcd14718…)
…
✓ Tier C: unauthorized settlement invocation rejected + sealed; proof reconstructed
FLEET OK
```

## What this run shows, and what it does not

**What it asserts.** The run stops with an error unless each of these holds. The agent in the north acts on work for the
north, and not on work for the south that was sent in between. The forbidden tool is refused and another one is not. The
caller who is not on the list gets a refusal, and the coordinator gets an answer. A node that had no part in it finds
exactly one refusal in the chain, with the right caller and the right service, and finds none for the coordinator.

**What is a stand-in.** The six nodes run in one process, each with its own port. No language model decides anything, no
money moves and no tool is run: the program takes each step itself.

**What was in force.** The nodes talk over TLS, with certificates made for this run. The third limit needs that: without TLS
the name of a caller is only what the caller says. The build has the `compliance` feature, which keeps the signed audit chain.

**What it does not exercise.**

- **Limitation:** an agent that does not want to be limited. It can ignore its own region and its own list of tools; only
  the third limit holds against it
  ([guardrails: what they guarantee, and what they do not](../features/guardrails.md#what-it-guarantees-and-what-it-does-not)).
- **Limitation:** whether the chain holds all refusals. Nobody without the provider's key can make, change or reorder
  its records, or take one out from between them. But any member can delete the newest ones, and the chain verifies
  without them until the provider seals its next one
  ([what is proven: a truncated audit chain](../operations/what-is-proven.md#audit-chain-truncation-is-detected)).
- **Limitation:** what happened elsewhere. Each node has a chain of its own. That one chain shows no refusal does not mean
  that nobody tried somewhere else
  ([honest limits, in the guide](../guide/16-guardrails.md#honest-limits-state-them-dont-gloss-them)).

## Walkthrough

### ① Work for another region

<a class="flow-step" id="step-1" href="#limits-flow" data-flow-step="1">▶ Show this step</a>

Each agent gets a policy that says in which region it acts:

<!-- snippet: mycelium-guardrails/examples/guardrail_fleet.rs#regions -->
```rust title="mycelium-guardrails/examples/guardrail_fleet.rs"
let _north_applied = apply(Policy::new().act_within_groups(["region-north"]), &north).await;
let _south_applied = apply(Policy::new().act_within_groups(["region-south"]), &south).await;
```

Then work goes out for the south. The program waits three seconds at the agent in the north, and nothing arrives. Work
for the north came through before and comes through after, so the silence is a limit and not a broken line.

<!-- snippet: mycelium-guardrails/examples/guardrail_fleet.rs#elsewhere -->
```rust title="mycelium-guardrails/examples/guardrail_fleet.rs"
let _ = coordinator.mesh().emit(DISPATCH, SignalScope::Group("region-south".into()), b"south-surplus".to_vec());
let dropped = tokio::time::timeout(Duration::from_secs(3), north_rx.recv()).await;
```

### ② A tool that is forbidden

<a class="flow-step" id="step-2" href="#limits-flow" data-flow-step="2">▶ Show this step</a>

<!-- snippet: mycelium-guardrails/examples/guardrail_fleet.rs#deny-tool -->
```rust title="mycelium-guardrails/examples/guardrail_fleet.rs"
let planner_applied = apply(
    Policy::new().deny_tools(["wire_transfer"]).tool_budget(5),
    &planner,
)
.await;
```

An agent moves from one state to the next: it plans, then it uses a tool. Before each move it asks the policy.

<!-- snippet: mycelium-guardrails/examples/guardrail_fleet.rs#blocked -->
```rust title="mycelium-guardrails/examples/guardrail_fleet.rs"
let verdict = sm.transition(ExecutionState::Invoking { tool: "wire_transfer".into() }).await;
assert!(
    matches!(&verdict, Err(PolicyViolation::ToolDenied(t)) if t == "wire_transfer"),
    "the denied tool 'wire_transfer' is blocked at the transition: {verdict:?}"
);
```

This works as long as the agent asks. Code that uses a tool without moving to that state first is not stopped.

### ③ A caller who is not on the list

<a class="flow-step" id="step-3" href="#limits-flow" data-flow-step="3">▶ Show this step</a>

The service that settles accounts puts a gate in front of itself. The work behind the gate runs only for callers on its
list, whatever the caller thinks it may do.

<!-- snippet: mycelium-guardrails/examples/guardrail_fleet.rs#gate -->
```rust title="mycelium-guardrails/examples/guardrail_fleet.rs"
let _guard = guarded_rpc_serve(&settle_applied, SETTLE, move |agent, req| async move {
    agent.service().rpc_respond(&req, b"settled".to_vec());
});
```

<!-- snippet: mycelium-guardrails/examples/guardrail_fleet.rs#stranger -->
```rust title="mycelium-guardrails/examples/guardrail_fleet.rs"
let rogue_reply = rogue
    .service()
    .rpc_call(settlement.node_id().clone(), SETTLE, b"pay-me".to_vec(), Duration::from_secs(10))
    .await
    .expect("the rogue call still gets a reply (an error), not a timeout");
```

The reply says that the caller is not allowed. It is an answer, and not a silence that the caller has to wait out.

### ④ Somebody else finds the refusal

<a class="flow-step" id="step-4" href="#limits-flow" data-flow-step="4">▶ Show this step</a>

The gate has sealed the refusal into the audit chain of its node. The chain reaches all nodes, so any of them can check
it. Here the planner does.

<!-- snippet: mycelium-guardrails/examples/guardrail_fleet.rs#proof -->
```rust title="mycelium-guardrails/examples/guardrail_fleet.rs"
let proof = prove_denials(&planner, settlement.node_id(), Some(&rogue_id));
assert!(proof.chain.is_some(), "the provider's chain verifies");
assert_eq!(proof.denials.len(), 1, "exactly one sealed rogue denial");
assert_eq!(proof.denials[0].caller, rogue_id, "the sealed principal is the rogue caller");
```

## What to try next

- Put `rogue` on the list beside the coordinator, in `authorized_callers`. The call goes through, and the run stops where
  it expects a refusal.
- Run only the third limit, with fewer nodes:
  `cargo run -p mycelium-guardrails --features compliance --example guardrail_wedge`. It ends with `WEDGE OK`.
- Watch it: `cargo run -p mycelium-guardrails --example guardrail_viz --features compliance,gateway,metrics-export`, then
  open `http://127.0.0.1:8097/`. You send allowed and forbidden calls from the page. It runs until you stop it.

## Where this matters

- [Security](../secure/README.md): put the limit that must hold at the one who is called.
- [Audit](../audit/README.md): a refusal leaves a signed record that others can check.
- Go deeper: [the guide on guardrails](../guide/16-guardrails.md) and [the audit trail](../features/audit-trail.md).
- Before: [let an agent buy for the kitchen](procurement-authority.md), where a gateway decides by rules.

## Tested by

- The CI job **Guardrails (v3.0)** runs this example and `guardrail_wedge` on every change (✓), and fails when an
  assertion does.
- The browser version, `guardrail_viz`, is compiled in CI and not run there.
- The diagram's names are checked against the code (`scripts/check-scene-names.py`), and the code on this page is a
  copy that is compared with the example (`scripts/sync-snippets.py`).
