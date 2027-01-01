---
source: examples/coordinator_by_accretion.rs
members: [examples/coordination_viz.rs]
scene: docs/examples/scenes/coordinator-by-accretion.scene.jsonl
chapter: 4
themes: [develop, operate]
features: [consensus-electorates, tuple-space]
patterns: [P9]
ci: "✓"
---

# See one node end up with every job, and spread them out

## In brief

The co-operatives of Riverside share a work queue, a notice board and a wiki. Each of the three needs one machine that
writes for it, and every machine in town could do each job. Nobody hands the jobs out. Every machine works out from the
same list who holds which, so they agree without asking each other.

If all three jobs use the same rule, they also pick the same machine. That machine now carries everything. Nothing looks
wrong, until the day it is switched off.

In this example you will:

- name three jobs and three nodes that could do them;
- use the simplest rule, and see one node win every job;
- let the name of the job count, and see the jobs spread;
- see why this makes the problem rare, and not impossible.

<div class="flow-player" id="jobs-flow"
     data-flow-renderer="generic"
     data-flow-scene="examples/scenes/coordinator-by-accretion.scene.jsonl"
     data-flow-label="Three jobs are given to three nodes by two different rules">
<p>On the documentation site an animated diagram plays here. The figure below shows the same three steps.</p>
</div>

```mermaid
flowchart LR
  accTitle: Three jobs, three nodes, and who ends up with them
  accDescr: Three jobs each need one holder, and all three nodes stand for each of them. If every job takes the node with the lowest name, one node gets all three. If the name of the job counts in the choice, the jobs spread.
  c_n0(("127.0.0.1:57400"))
  c_n1(("127.0.0.1:57401"))
  c_n2(("127.0.0.1:57402"))
  c_q[("the queue")]
  c_b[("the board")]
  c_w[("the wiki")]
  c_n0 -->|"① three jobs"| c_q
  c_n1 -->|"① three jobs"| c_b
  c_n2 -->|"① three jobs"| c_w
  c_q -->|"② the lowest name"| c_n0
  c_b -->|"② the lowest name"| c_n0
  c_w -->|"② the lowest name"| c_n0
  c_q -->|"③ the job's name counts"| c_n1
  c_b -->|"③ the job's name counts"| c_n2
  c_w -->|"③ the job's name counts"| c_n1
```

[How to read the diagrams](reading-the-diagrams.md) explains the shapes and colours.

## Run it

You need a Rust toolchain (the repository pins it in `rust-toolchain.toml`). From the repository root:

```bash
cargo run --example coordinator_by_accretion
```

**You should see** this first part, and after it a few lines that say what the run does not claim. The program calls a job
a ring, and the second rule rendezvous. P2 and P6 are two of the checks that a node runs on its fleet: whether jobs change
hands too often, and whether a job has nobody. Neither notices that one node has all of them.

<!-- output: examples::coordinator_by_accretion -->
```text
Three nodes, all equally capable, each running every companion:
   127.0.0.1:57400
   127.0.0.1:57401
   127.0.0.1:57402

── A · lowest candidate id wins ──
   tuple/depot.primary          → 127.0.0.1:57400
   blackboard/depot.primary     → 127.0.0.1:57400
   wiki/depot.curator           → 127.0.0.1:57400
   → 1 distinct holder(s); concentration 100%
   ⚠ one node holds every single-writer role — and P2 (churn) and P6 (gaps)
     both read this fleet as healthy, because neither looks at this axis

── B · rendezvous: hash(ring, node) ──
   tuple/depot.primary          → 127.0.0.1:57401
   blackboard/depot.primary     → 127.0.0.1:57402
   wiki/depot.curator           → 127.0.0.1:57401
   → 2 distinct holder(s); concentration 66%
   ✓ the same candidates, spread — because the ring name participates in the order
```

## What this run shows, and what it does not

**What it asserts.** The run stops with an error unless each of these holds. Under the first rule one node holds all
three jobs. Under the second rule more than one node holds them, and the busiest node holds a smaller share than before.

**What is a stand-in.** No node is started. The program makes a list of three names and asks the library's election
function, the same one the queue, the board and the wiki use, who wins.

**What was in force.** The second rule is the one a fleet uses today. Nodes agree on the rule as they agree on the
winner: each says which rules it knows, and the newest one that all of them know counts.

**What it does not exercise.**

- **Limitation:** other names and other numbers of nodes. The spread is likely and not certain: with three jobs and
  three nodes, one node still gets all three about one time in nine
  ([how to notice it](../operations/diagnostics.md#a-coordinator-by-accretion-p10)).
- **Limitation:** a holder that stops, and the jobs that move. This run has no nodes that could stop
  ([the tuple space: what it guarantees, and what it does not](../features/tuple-space.md#what-it-guarantees-and-what-it-does-not)).
- **Limitation:** nodes that see different lists for a moment. Until the lists agree, two nodes can each believe that
  they hold a job
  ([check-then-act, in what is proven](../operations/what-is-proven.md#check-then-act-window)).

## Walkthrough

### ① Three jobs, and everybody can do each

<a class="flow-step" id="step-1" href="#jobs-flow" data-flow-step="1">▶ Show this step</a>

Each job is known by a name. In a running fleet it is the name of the queue, board or wiki.

<!-- snippet: examples/coordinator_by_accretion.rs#rings -->
```rust title="examples/coordinator_by_accretion.rs"
const RINGS: [&str; 3] = [
    "tuple/depot.primary",
    "blackboard/depot.primary",
    "wiki/depot.curator",
];
```

For each job, `winner` gets the name of the job, the list of nodes and a rule. It uses nothing else, so every node that
holds the same list gets the same answer.

<!-- snippet: examples/coordinator_by_accretion.rs#choose -->
```rust title="examples/coordinator_by_accretion.rs"
for ring in RINGS {
    let w = winner(ring, nodes, rule).expect("a non-empty candidate set elects").to_string();
    println!("   {ring:28} → {w}");
    holders.push(w);
}
```

### ② The lowest name wins everything

<a class="flow-step" id="step-2" href="#jobs-flow" data-flow-step="2">▶ Show this step</a>

The first rule takes the node with the lowest name. It is a good rule for one job. For three jobs it gives the same
answer three times.

<!-- snippet: examples/coordinator_by_accretion.rs#lowest -->
```rust title="examples/coordinator_by_accretion.rs"
let a = show(Rule::LowestId, &nodes);
let a_pct = concentration_pct(&a);
let a_distinct = a.iter().collect::<std::collections::HashSet<_>>().len();
println!("   → {a_distinct} distinct holder(s); concentration {a_pct}%");

assert_eq!(a_distinct, 1, "the whole point: one rule, one candidate set, one winner");
assert_eq!(a_pct, 100);
```

### ③ The name of the job counts

<a class="flow-step" id="step-3" href="#jobs-flow" data-flow-step="3">▶ Show this step</a>

The second rule computes a number from the name of the job and the name of the node together, and takes the node with
the lowest number. The order is different for each job, and still the same for every node that looks.

<!-- snippet: examples/coordinator_by_accretion.rs#spread -->
```rust title="examples/coordinator_by_accretion.rs"
let b = show(Rule::Rendezvous, &nodes);
let b_pct = concentration_pct(&b);
let b_distinct = b.iter().collect::<std::collections::HashSet<_>>().len();
println!("   → {b_distinct} distinct holder(s); concentration {b_pct}%");

assert!(b_distinct > 1, "rendezvous must not reproduce the single-holder outcome here");
assert!(b_pct < a_pct, "concentration must fall");
```

## What to try next

- Change the port numbers in the list of nodes, 57400 and up. The winners under the second rule change. If you hit a list
  where one node wins all three jobs, the run stops at the assertion that says so: that is the one time in nine.
- Watch it: `cargo run --example coordination_viz --features metrics`, then open `http://127.0.0.1:8100/`. Three real
  nodes switch between the two rules every few seconds. It runs until you stop it.

## Where this matters

- [Developer](../develop/README.md): a rule that everybody can work out needs no one to hand out the jobs.
- [Operations](../operate/README.md): a node that holds most of the jobs is worth knowing about before it stops. The
  share is the metric
  [`mycelium_emergent_role_concentration_pct`](../operations/diagnostics.md#a-coordinator-by-accretion-p10).
- Go deeper: [patterns and pitfalls](../guide/14-patterns-and-pitfalls.md).
- Another way to give out work: [six food pickups](redistribution-cn.md), where nodes offer and one is chosen.

## Tested by

- The CI job **Test (core, binaries, integration, examples)** runs this example on every change (✓), and fails when an assertion does.
- The browser version, `coordination_viz`, is compiled in CI and not run there.
- The diagram's names are checked against the code (`scripts/check-scene-names.py`), and the code on this page is a
  copy that is compared with the example (`scripts/sync-snippets.py`).
