---
source: examples/coop/src/bin/diagnostics.rs
scene: docs/examples/scenes/diagnostics.scene.jsonl
chapter: 8
themes: [operate]
capabilities: [OP3]
patterns: [P1, P13]
ci: "✓"
---

# Ask any node what is wrong

## In brief

On a busy morning somebody at the Food-Rescue Co-op of Riverside notices that the number of depots on the rush looks
odd. They do not know what was asked for, or by whom. There is no machine that watches all the others and could tell
them.

They do not need one. What was asked for and who takes part are both in the state that all nodes share. So each depot
can compare the two, and say what does not fit.

In this example you will:

- ask at one depot for a pool of one or two;
- put four members into the pool;
- ask another depot what is wrong;
- get an answer that names the pool, the numbers and a remedy.

<div class="flow-player" id="diagnosis-flow"
     data-flow-renderer="generic"
     data-flow-scene="examples/scenes/diagnostics.scene.jsonl"
     data-flow-label="A depot says what is wrong from its own copy of the state">
<p>On the documentation site an animated diagram plays here. The figure below shows the same four steps.</p>
</div>

```mermaid
flowchart LR
  accTitle: Ask any node what is wrong
  accDescr: A coordinator asks at one depot for a pool of one or two. Four are registered in it. Somebody asks another depot what is wrong, and it answers from what it already holds: the pool, the wish, the count and what to do.
  c_c["#gt;_ coordinator"]
  c_a(("depot-a"))
  c_b(("depot-b"))
  c_o["#gt;_ on call"]
  c_c -->|"① a wish: command"| c_a
  c_a -->|"① a wish: gossip"| c_b
  c_a -->|"② four are in"| c_b
  c_o -->|"③ ask"| c_b
  c_b -->|"④ the answer"| c_o
```

[How to read the diagrams](reading-the-diagrams.md) explains the shapes and colours.

## Run it

You need a Rust toolchain (the repository pins it in `rust-toolchain.toml`) and permission to open loopback sockets. From the repository root:

```bash
cargo run -p mycelium-coop-examples --bin diagnostics
```

**You should see** the wish, the count, and then the answer with something to do:

<!-- output: examples/coop/ci_smoke.sh::diagnostics -->
```text
[coordinator @ depot-a] intent: keep 'rush-pool' in [1, 2] for the hand-off
…
[reality] 4 depots are actually serving 'rush-pool' — over the cap of 2
…
[on-call @ depot-b] asking depot-b to diagnose the fleet (its local view only) …
…
│ • [Warning] Group 'rush-pool': live membership 4 is outside the governor's band [1, 2] (steady, not flapping). Action: reconcile the governor intent with the actual pool size.
…
All assertions passed — depot-b diagnosed the governed-group conflict on 'rush-pool' from its own local view, with no collector and no control plane.
```

## What this run shows, and what it does not

**What it asserts.** The run stops with an error unless each of these holds. The second depot, which was told nothing,
finds the conflict within 25 seconds. Its answer names the pool, the wish of one to two, and the four it counts. The
answer includes something to do.

**What is a stand-in.** Two depots run, in one process. The four members of the pool do not: the program writes four
entries that say they are in it. So the run shows that a mismatch is found, and not how one comes about.

**What was in force.** The nodes talk over TLS, with certificates made for this run. The co-op's programs are built with
the library's `tls` feature, which is not in its default build. No depot tries to bring the pool back to its size: that
part of a node is not started here.

**What it does not exercise.**

- **Limitation:** a repair. The answer is advice, and nothing is done about it
  ([keep two or three depots on the morning rush](elastic-intent.md) shows nodes that act).
- **Limitation:** a node that is cut off. It answers from what it holds, which may be old. The answer may say that it sees
  only part of the fleet, and after a while it may no longer say so. Ask a second node and compare
  ([diagnosing](../operate/diagnosing.md)).
- **Limitation:** entries that are wrong. Any member can write that a node is in a pool, and the answer counts what is
  written ([groups and governed
  membership](../features/governed-membership.md#what-it-guarantees-and-what-it-does-not)).

## Walkthrough

### ① A wish is published at one depot

<a class="flow-step" id="step-1" href="#diagnosis-flow" data-flow-step="1">▶ Show this step</a>

<!-- snippet: examples/coop/src/bin/diagnostics.rs#wish -->
```rust title="examples/coop/src/bin/diagnostics.rs"
assert!(a.agent.publish_membership_intent(MembershipIntent::new(GROUP, CAP_MIN, Some(CAP_MAX))),
    "intent published");
```

### ② Four members are in the pool

<a class="flow-step" id="step-2" href="#diagnosis-flow" data-flow-step="2">▶ Show this step</a>

Being in a pool is an entry in the shared state. The program writes four of them by hand.

<!-- snippet: examples/coop/src/bin/diagnostics.rs#members -->
```rust title="examples/coop/src/bin/diagnostics.rs"
for i in 0..ACTIVE {
    assert!(a.agent.kv().set(format!("grp/{GROUP}/127.0.0.1:{}", 15_700 + i), "1"),
        "depot registered in the pool");
}
```

The program waits until all of it has reached `depot-b`. The pieces travel one by one, and with half of them the answer
would be a different one.

<!-- snippet: examples/coop/src/bin/diagnostics.rs#arrived -->
```rust title="examples/coop/src/bin/diagnostics.rs"
let named = wait_until(25, || {
    b.agent.fleet_snapshot().governed_groups.iter()
        .any(|g| g.group == GROUP && g.observed == ACTIVE && g.conflict)
})
.await;
```

### ③ Somebody asks the other depot

<a class="flow-step" id="step-3" href="#diagnosis-flow" data-flow-step="3">▶ Show this step</a>

<!-- snippet: examples/coop/src/bin/diagnostics.rs#ask -->
```rust title="examples/coop/src/bin/diagnostics.rs"
let diagnosis = b.agent.fleet_diagnosis();
```

The same answer is at `GET /gateway/diagnose` on a node with an HTTP side, and in the Ops Console.

### ④ The answer names the cause

<a class="flow-step" id="step-4" href="#diagnosis-flow" data-flow-step="4">▶ Show this step</a>

The program looks for the pool, the wish, the count and a remedy in the answer:

<!-- snippet: examples/coop/src/bin/diagnostics.rs#named -->
```rust title="examples/coop/src/bin/diagnostics.rs"
let f = diagnosis.findings.iter()
    .find(|f| f.pathology.starts_with("governed_group") && f.cause.contains(GROUP))
    .expect("the governed-group conflict is named");
assert!(f.cause.contains("Action:"), "the diagnosis is actionable: {}", f.cause);
assert!(f.cause.contains(&format!("[{CAP_MIN}, {CAP_MAX}]")) && f.cause.contains(&ACTIVE.to_string()),
    "names the band and the observed count: {}", f.cause);
```

## What to try next

- Set `CAP_MAX` to 4. Nothing is wrong any more. The run waits 25 seconds for a conflict, prints the box, and stops at the
  assertion after it.
- Ask `a` instead of `b`. The answer is about the same pool, because both depots hold the same entries.

## Where this matters

- [Operations](../operate/README.md): ask the nearest node, and get a cause and a remedy.
- Go deeper: [diagnosing](../operate/diagnosing.md) lists what a node looks for and what to do about each finding.
- Before: [keep two or three depots on the morning rush](elastic-intent.md), where the wish is carried out.

## Tested by

- The CI job **Food-Rescue Co-op example suite** runs this example on every change (✓), and fails when an assertion
  does.
- The diagram's names are checked against the code (`scripts/check-scene-names.py`), and the code on this page is a
  copy that is compared with the example (`scripts/sync-snippets.py`).
