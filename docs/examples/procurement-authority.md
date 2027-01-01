---
source: examples/coop/src/bin/procurement_authority.rs
scene: docs/examples/scenes/procurement-authority.scene.jsonl
chapter: 6
spine: 6
themes: [secure, audit, develop]
capabilities: [GA1, GA7]
patterns: [P14, P17]
ci: "✓"
---

# Let an agent buy for the kitchen, up to a limit

## In brief

The Community Kitchen of Riverside lets an agent order food. It may buy up to a limit, and nothing else. Every request
passes a gateway, the one door to the supplier, and the gateway asks a set of rules before it lets anything through.

Three answers are possible, and not two. Yes. No, because somebody decided so. And: nobody has decided this. The third
one is also refused, but it must not be reported as if the agent had broken a rule.

In this example you will:

- write three rules for an agent and a steward;
- see one purchase allowed, one denied, and one request that no rule covers;
- see what the records say when a denied purchase happens all the same;
- correct a wrong record without changing it.

<div class="flow-player" id="purchase-flow"
     data-flow-renderer="generic"
     data-flow-scene="examples/scenes/procurement-authority.scene.jsonl"
     data-flow-label="A gateway decides on the requests of a buying agent">
<p>On the documentation site an animated diagram plays here. The figure below shows the same six steps.</p>
</div>

```mermaid
flowchart LR
  accTitle: An agent buys for the kitchen, and a gateway decides what it may do
  accDescr: A buying agent asks a gateway for four things in turn with a steward: one purchase is allowed, one is over the limit and denied, one is covered by no rule and refused for that reason. A denied purchase that ran by another way shows up in the records, and a wrong record is corrected and kept.
  c_b["buying agent"]
  c_s["steward"]
  c_g{{"gateway"}}
  c_p["supplier"]
  c_j[("evidence journal")]
  c_b -->|"① within the limit"| c_g
  c_g -->|"① within the limit"| c_p
  c_b --x|"② over the limit (refused: deny)"| c_g
  c_b --x|"③ no rule (refused: indeterminate)"| c_g
  c_s -->|"④ the steward"| c_g
  c_b -->|"⑤ another way in: call"| c_p
  c_g -->|"⑤ another way in: seal"| c_j
  c_g -->|"⑥ a correction"| c_j
```

[How to read the diagrams](reading-the-diagrams.md) explains the shapes and colours.

## Run it

You need a Rust toolchain (the repository pins it in `rust-toolchain.toml`). From the repository root:

```bash
cargo run -p mycelium-coop-examples --bin procurement_authority
```

**You should see** six numbered parts. The first four have the answer and the reason for it, the last two what the journal
holds. Shortened, it looks like this:

<!-- output: examples/coop/ci_smoke.sh::procurement_authority -->
```text
  1. a £200.00 order, inside the approved ceiling
      seam      : Admitted
…
  2. a £2,500.00 order, over the ceiling
      seam      : Denied
…
  3. selling an asset — no rule covers it
      seam      : NotEstablished
…
  4. the steward halts purchasing — a different principal
      seam      : Admitted
…
5. a misconfigured route — denied, and it ran anyway
…
6. a corrected observation — history kept
…
All assertions passed — a remit enforced at one route, and the gap where it is not.
```

## What this run shows, and what it does not

**What it asserts.** The run stops with an error unless each of these holds. The purchase under the limit is allowed.
The one over it is denied. The request without a rule is refused as not decided, and not as denied. The steward's
request is allowed. The journal on disk holds, for the same purchase, that it was denied and that it was carried out.
After the correction both records are there. The library's own evaluator, the part that applies the rules, passes the
library's tests for evaluators. Those tests bring rules of their own; the kitchen's three are not tested by them.

**What is a stand-in.** No node, no gateway and no supplier run. The program builds each request itself and asks the same
check that a gateway asks. Nobody buys anything, and the program also writes the records of what "happened". The diagram
draws the parts as they would be in a fleet.

**What was in force.** The library's own evaluator, with three rules. The journal is a real file, each record is on
disk before the program goes on, and the file is deleted at the end.

**What it does not exercise.**

- **Limitation:** a way around the gateway. The gateway decides about what passes through it, and can neither see nor
  stop the rest. Step ⑤ shows what is left then: a record
  ([what this does not establish](../guide/20-authorising-actions.md#what-this-does-not-establish)).
- **Limitation:** a check where the work is done. That is a second check, at the node that does the work
  ([provider enforcement](../features/provider-enforcement.md)).
- **Limitation:** what the rules do not ask about. They see the values that the request states, and here the program
  itself states whether the amount is over the limit
  ([authorising actions](../features/action-authorisation.md)).
- **Limitation:** the loss of the disk. The journal is on one node
  ([evidence journal: what it guarantees, and what it does not](../features/evidence-journal.md#what-it-guarantees-and-what-it-does-not)).

## Walkthrough

### ① A purchase within the limit

<a class="flow-step" id="step-1" href="#purchase-flow" data-flow-step="1">▶ Show this step</a>

These are all the rules. Two allow something: to the agent, buying, and to the steward, stopping all purchases. The
third one forbids, and it comes before the others: nobody buys over the limit.

<!-- snippet: examples/coop/src/bin/procurement_authority.rs#policy -->
```rust title="examples/coop/src/bin/procurement_authority.rs"
ReferenceEvaluator::new(POLICY_REVISION)
    .allow(Rule::new(BUYER, "tools/call", PURCHASE).requiring_scopes(["mcp:invoke"]))
    .allow(Rule::new(STEWARD, "tools/call", HALT).requiring_scopes(["mcp:invoke"]))
    // Over the approved ceiling: refused by name, whoever asks.
    .prohibit(Rule::new("*", "tools/call", PURCHASE).requiring_value(
        "over_ceiling",
        serde_json::Value::Bool(true),
    )),
```

A request says who asks, what for, and with which values. It has to say `over_ceiling` every time, also when the answer is
no: a rule that asks for a value also applies to a request that leaves the value out. Forget it, and the rule against
large purchases refuses every purchase. This one is under the limit, and says so:

<!-- snippet: examples/coop/src/bin/procurement_authority.rs#within -->
```rust title="examples/coop/src/bin/procurement_authority.rs"
let within = purchase("a-1", 20_000, ceiling);
let (o1, d1) = ae_contract::outcome_of(&policy, &within, now);
say("1. a £200.00 order, inside the approved ceiling", &o1, d1.as_ref());
assert_eq!(o1, Expected::Admitted);
```

### ② A purchase over the limit

<a class="flow-step" id="step-2" href="#purchase-flow" data-flow-step="2">▶ Show this step</a>

The agent may buy, but the third rule forbids this amount. The answer is a decision: somebody thought about this case
and said no.

<!-- snippet: examples/coop/src/bin/procurement_authority.rs#over -->
```rust title="examples/coop/src/bin/procurement_authority.rs"
let over = purchase("a-2", 250_000, ceiling);
let (o2, d2) = ae_contract::outcome_of(&policy, &over, now);
say("2. a £2,500.00 order, over the ceiling", &o2, d2.as_ref());
assert_eq!(o2, Expected::Denied, "a ceiling is a prohibition: an authority decided no");
```

### ③ A request that no rule covers

<a class="flow-step" id="step-3" href="#purchase-flow" data-flow-step="3">▶ Show this step</a>

Nobody wrote a rule about selling. The request is refused, and the answer is "not established": no authority for it is
known. Whoever reads the records later can tell this from a broken rule.

<!-- snippet: examples/coop/src/bin/procurement_authority.rs#no-rule -->
```rust title="examples/coop/src/bin/procurement_authority.rs"
let unruled = envelope(BUYER, "tool:sell_asset@procurement", "op-sell", "a-3");
let (o3, d3) = ae_contract::outcome_of(&policy, &unruled, now);
```

### ④ The steward steps in

<a class="flow-step" id="step-4" href="#purchase-flow" data-flow-step="4">▶ Show this step</a>

The steward is another person, with a rule of their own. What the agent may do does not matter here.

<!-- snippet: examples/coop/src/bin/procurement_authority.rs#steward -->
```rust title="examples/coop/src/bin/procurement_authority.rs"
let halt = envelope(STEWARD, HALT, "op-intervene", "i-1");
let (o4, d4) = ae_contract::outcome_of(&policy, &halt, now);
```

### ⑤ Denied, and it happened anyway

<a class="flow-step" id="step-5" href="#purchase-flow" data-flow-step="5">▶ Show this step</a>

Suppose somebody set up the supplier so that it can also be reached without the gateway. The purchase from step ② is
carried out. The program writes two records, as a gateway and a report from the supplier would:

<!-- snippet: examples/coop/src/bin/procurement_authority.rs#gap -->
```rust title="examples/coop/src/bin/procurement_authority.rs"
let mut gap_decided = AeEvidence::for_decision(&over, &denial, Execution::None, ENFORCEMENT_POINT);
gap_decided.kind = RecordKind::Decided;
let mut gap_ran = AeEvidence::for_decision(&over, &denial, Execution::Completed, ENFORCEMENT_POINT);
gap_ran.kind = RecordKind::Execution;
```

Neither record is changed to fit the other. Together they show an operator that there is a second way in.

### ⑥ A wrong record is corrected

<a class="flow-step" id="step-6" href="#purchase-flow" data-flow-step="6">▶ Show this step</a>

The purchase from step ① was reported as done. Later it turns out that it failed. The new record names the old one by
its fingerprint.

<!-- snippet: examples/coop/src/bin/procurement_authority.rs#correct -->
```rust title="examples/coop/src/bin/procurement_authority.rs"
let mut corrected =
    AeEvidence::for_decision(&within, &permit, Execution::Failed, ENFORCEMENT_POINT);
corrected.kind = RecordKind::Execution;
let corrected = corrected.correcting(&first_hash);
```

An evaluator is the part that applies rules to a request. At the end the program runs the library's tests for evaluators
on the one it used. If you write an evaluator of your own, run them on it before you trust it:

<!-- snippet: examples/coop/src/bin/procurement_authority.rs#contract -->
```rust title="examples/coop/src/bin/procurement_authority.rs"
let report = ae_contract::run(&ReferenceUnderTest);
```

## What to try next

- Set `ceiling` to 250,000, which is in pence. The purchase of step ② is allowed, and the run stops at the
  assertion that expects a denial.
- Take out the first `allow`. The purchase of step ① is then refused as not decided, in the same way as step ③, and the
  run stops there.

## Where this matters

- [Security](../secure/README.md): say what an agent may do, and keep "no" apart from "nobody said".
- [Audit](../audit/README.md): the records show a way around the gateway, and how a mistake was corrected.
- [Developer](../develop/README.md): test an evaluator of your own against the library's cases.
- Go deeper: [the guide on authorising actions](../guide/20-authorising-actions.md) and
  [the evidence journal](../features/evidence-journal.md).
- Next: [stop an agent at the door of the work](guardrail-fleet.md).

## Tested by

- The CI job **Food-Rescue Co-op example suite** runs this example on every change (✓), and fails when an assertion
  does.
- The diagram's names are checked against the code (`scripts/check-scene-names.py`), and the code on this page is a
  copy that is compared with the example (`scripts/sync-snippets.py`).
