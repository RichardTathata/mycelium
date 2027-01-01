---
source: examples/strict_eligibility.rs
scene: docs/examples/scenes/strict-eligibility.scene.jsonl
chapter: 6
themes: [secure, audit]
capabilities: [GA5]
patterns: [P14, P17]
ci: "✓"
---

# Work out who may coordinate next, and say so when you cannot

## In brief

The Food-Rescue Co-op of Riverside passes the job of coordinator round. Nobody may do it for more than two terms in a
row, or three in all, so that more people learn it. Before each term somebody has to work out who may take it.

That takes the whole history. If one record is missing, a person who has done the job for two terms looks like a person
who has done it for one. A check that does not notice the hole says yes when it should not. The check shown here has a
third answer: not known.

In this example you will:

- follow a chain of signed appointments;
- get a yes and a no for two people;
- take one record away, and get "not known" in place of a wrong yes;
- see why being allowed to begin is not the same as being ready.

<div class="flow-player" id="eligibility-flow"
     data-flow-renderer="generic"
     data-flow-scene="examples/scenes/strict-eligibility.scene.jsonl"
     data-flow-label="A node with the whole history answers, and one with a hole does not">
<p>On the documentation site an animated diagram plays here. The figure below shows the same six steps.</p>
</div>

```mermaid
flowchart LR
  accTitle: Who may coordinate next, and who cannot say
  accDescr: An assembly signs each appointment and chains it to the one before. A node that holds the whole chain can say who may take the next term. A node with a hole in its chain says that it does not know, and never says yes.
  c_a["members' assembly"]
  c_s[("appointments")]
  c_p(("pantry"))
  c_b(("bakery"))
  c_o[("handover journal")]
  c_i["bea"]
  c_a -->|"① six appointments: seal"| c_s
  c_s -->|"① six appointments: take out"| c_p
  c_p -->|"② bea may"| c_p
  c_p -->|"③ dana may not"| c_p
  c_s -->|"④ a hole"| c_b
  c_a -->|"⑤ an old key ends"| c_a
  c_o -->|"⑥ read, then begin"| c_i
```

[How to read the diagrams](reading-the-diagrams.md) explains the shapes and colours.

## Run it

You need a Rust toolchain (the repository pins it in `rust-toolchain.toml`). From the repository root:

```bash
cargo run --example strict_eligibility --features tls
```

**You should see** seven numbered parts. Here are parts 2 and 3, and the beginning of part 4, shortened at `…`.
The line that begins with `coverage` says how much of the history the node can vouch for. Here it is one term, and not
back to the first:

<!-- output: examples::strict_eligibility -->
```text
2. bea, who coordinated terms 2–3 and has rested since, is eligible
   bea: consecutive terms → Eligible
        cumulative tenure → Eligible
…

3. dana, who coordinated terms 5 and 6, is not eligible for a third in a row
   dana: consecutive terms → Ineligible(ConsecutiveTerms { served: 2, limit: 2 })
         cumulative tenure → Eligible
   two in a row meets the limit; someone else learns the role this time.

4. unknown is never eligible
   (a) the bakery's node follows the same stream, but term 5's appointment record never reached it
   coverage: Coverage { continuous_suffix: 1, from_genesis: false, from_baseline: false, through_head: true }
   lenient check over the records it holds: Ok(()) — one visible term, so yes
   dana (strict): consecutive terms → Unknown("consecutive terms: the run reaches the start of the verified history, …
```

The last line is `All assertions passed.`

## What this run shows, and what it does not

**What it asserts.** The run stops with an error unless each of these holds. The whole chain verifies back to the first
term. One person is allowed and one is not, each for the stated reason. With a record missing, a simple check says yes
and the strict one says not known; when the record arrives, the strict one says no. A node that has not followed the
chain itself does not take somebody else's word for how it ends. After a key is revoked the history still counts.
Somebody who has not read the handover journal is not ready.

**What is a stand-in.** No node runs. The pantry, the bakery and the others are values in one program, and records are
handed from one to the other directly. The keys are made from fixed numbers.

**What was in force.** Two rules: at most two terms in a row, and at most three in all. The revoked key is put into the
program's own list of keys by hand. The records are signed, and signatures are in a build with the `tls` feature only.

**What it does not exercise.**

- **Limitation:** an appointment that the assembly never published. The chain shows what it holds, and not what was left
  out of it ([mandates: what this does not establish](../guide/21-mandates.md#what-this-does-not-establish)).
- **Limitation:** news that has not arrived. A node answers as of the last record it has followed
  ([eligibility, in the guide](../guide/21-mandates.md#eligibility-unknown-history-is-never-eligible-2240)).
- **Limitation:** records that travel between nodes, and a revoked key that a node learns of by itself
  ([the knowledge layer](../features/knowledge-layer.md)).

## Walkthrough

### ① A chain of appointments

<a class="flow-step" id="step-1" href="#eligibility-flow" data-flow-step="1">▶ Show this step</a>

The members have agreed on two rules:

<!-- snippet: examples/strict_eligibility.rs#rules -->
```rust title="examples/strict_eligibility.rs"
let mut rules = IncumbencyRules::default();
rules.max_consecutive_terms = Some(2);
rules.max_cumulative_ms = Some(3 * TERM);
```

The pantry's node has followed the chain to its end. From there it walks back, record by record, and checks each
signature and each link. What it can vouch for becomes the history:

<!-- snippet: examples/strict_eligibility.rs#history -->
```rust title="examples/strict_eligibility.rs"
let history = pantry.history(&assembly, &published.heads, &keys);
```

### ② One person may

<a class="flow-step" id="step-2" href="#eligibility-flow" data-flow-step="2">▶ Show this step</a>

The history goes back to the first term, so the number of terms in all is known too.

<!-- snippet: examples/strict_eligibility.rs#rested -->
```rust title="examples/strict_eligibility.rs"
let bea = eligible_strict(&rules, &history, &pid("bea"), now);
show("bea", &bea);
assert_eq!(bea.verdict(), RuleVerdict::Eligible);
```

### ③ One person may not

<a class="flow-step" id="step-3" href="#eligibility-flow" data-flow-step="3">▶ Show this step</a>

<!-- snippet: examples/strict_eligibility.rs#two-terms -->
```rust title="examples/strict_eligibility.rs"
let dana = eligible_strict(&rules, &history, &pid("dana"), now);
show("dana", &dana);
assert_eq!(dana.verdict(), RuleVerdict::Ineligible(Ineligible::ConsecutiveTerms { served: 2, limit: 2 }));
```

### ④ A hole in the history

<a class="flow-step" id="step-4" href="#eligibility-flow" data-flow-step="4">▶ Show this step</a>

The bakery's node did not get the record of term 5. A simple check counts the records that are there. It finds one term
for dana and says yes:

<!-- snippet: examples/strict_eligibility.rs#lenient -->
```rust title="examples/strict_eligibility.rs"
let lenient = eligible(&rules, &held, &pid("dana"), now);
```

The strict check gets a history that ends at the hole. It asks whether an earlier term could change the answer. Here it
could, so the answer is that it does not know.

<!-- snippet: examples/strict_eligibility.rs#gap -->
```rust title="examples/strict_eligibility.rs"
let dana_gapped = eligible_strict(&rules, &gapped, &pid("dana"), now);
```

<!-- snippet: examples/strict_eligibility.rs#gap-answer -->
```rust title="examples/strict_eligibility.rs"
assert!(matches!(dana_gapped.verdict(), RuleVerdict::Unknown(_)), "her run reaches the gap: an earlier term may extend it");
```

### ⑤ A key is revoked

<a class="flow-step" id="step-5" href="#eligibility-flow" data-flow-step="5">▶ Show this step</a>

A laptop with the assembly's first key is lost, and the key is revoked. What that key signed would no longer count by
itself. But a later record, signed with the new key, names the earlier ones by their fingerprints.

<!-- snippet: examples/strict_eligibility.rs#revoked -->
```rust title="examples/strict_eligibility.rs"
let after_revocation = assembly.key_view(&[&assembly.first_key]);
let history = pantry.history(&assembly, &published.heads, &after_revocation);
```

### ⑥ Allowed, and ready

<a class="flow-step" id="step-6" href="#eligibility-flow" data-flow-step="6">▶ Show this step</a>

The one who goes leaves notes for the one who comes. Being allowed is one condition and having read the notes is the
other.

<!-- snippet: examples/strict_eligibility.rs#ready -->
```rust title="examples/strict_eligibility.rs"
let unread = ready(&incoming, &journal, &bea);
note(format!("before reading: {:?}", unread.as_ref().map_err(ToString::to_string)));
assert!(matches!(unread, Err(NotReadyStrict::Unread(_))), "reading comes first");
incoming.read_through(journal.len());
let ok = ready(&incoming, &journal, &bea);
```

## What to try next

- Set `max_consecutive_terms` to 3. dana may now go on, and the run stops at the assertion that says no.
- Leave out term 2 in place of term 5 for the bakery. Both of dana's terms are then known, so the hole no longer matters
  for dana, and the run stops where it expects only one term after the hole.

## Where this matters

- [Security](../secure/README.md): authority that is passed on by rule, and never by a guess.
- [Audit](../audit/README.md): an answer says what it rests on, and when it rests on nothing.
- Go deeper: [the guide on mandates](../guide/21-mandates.md) and [mandates](../features/mandates.md).
- Next: [hand over a job, and refuse the one who had it](curator-handover.md).

## Tested by

- The CI job **Test (core, binaries, integration, examples)** runs this example on every change (✓), and fails when an assertion does.
- The diagram's names are checked against the code (`scripts/check-scene-names.py`), and the code on this page is a
  copy that is compared with the example (`scripts/sync-snippets.py`).
