---
source: examples/coop/src/bin/card_feed.rs
scene: docs/examples/scenes/card-feed.scene.jsonl
chapter: 8
themes: [operate, audit]
features: [agentfacts]
patterns: [P17]
ci: "✓"
---

# Report which card an agent runs under, from every copy

## In brief

The kitchen's buying agent runs as several copies in Riverside. Copies start and stop during the day. Each agent has a
card: a small document that says what the agent is and what it may call. Somebody who keeps an eye on all agents wants to
know which card this one runs under.

That somebody is outside the fleet: a tool in which people approve agents and keep their cards. It cannot fetch the card,
because there is no fixed address to fetch it from. So the fleet sends it. Each copy reports the
card, and the fleet signs the reports.

In this example you will:

- report one card for three copies of an agent;
- see that three reports name one card, and not three;
- sign the reports together;
- see a card that is too large refused before it is sent.

<div class="flow-player" id="card-flow"
     data-flow-renderer="generic"
     data-flow-scene="examples/scenes/card-feed.scene.jsonl"
     data-flow-label="Three copies of an agent report one card">
<p>On the documentation site an animated diagram plays here. The figure below shows the same four steps.</p>
</div>

```mermaid
flowchart LR
  accTitle: Three copies of an agent, and one card
  accDescr: An agent runs as three copies that come and go. The fleet writes one report for each copy. All three carry the same card, and the fleet signs them together.
  c_c1(("buyer-copy-1"))
  c_c2(("buyer-copy-2"))
  c_c3(("buyer-copy-3"))
  c_f(("the fleet"))
  c_b[("signed batch")]
  c_c1 -->|"① one card"| c_f
  c_c2 -->|"① one card"| c_f
  c_c3 -->|"① one card"| c_f
  c_f -->|"② a report for each"| c_b
  c_f -->|"③ one signature"| c_b
  c_b -->|"④ too large"| c_b
```

[How to read the diagrams](reading-the-diagrams.md) explains the shapes and colours.

## Run it

You need a Rust toolchain (the repository pins it in `rust-toolchain.toml`). From the repository root:

```bash
cargo run -p mycelium-coop-examples --bin card_feed
```

**You should see** the reports in two formats, each with its size and its fingerprint. The run ends with this line:

<!-- output: examples/coop/ci_smoke.sh::card_feed -->
```text
All assertions passed — one card from many copies, signed by the fleet, never applied by a report.
```

## What this run shows, and what it does not

**What it asserts.** The run stops with an error unless each of these holds. Three copies give three reports with one
fingerprint. The signature verifies. The same agent described in the other format has another fingerprint. A signed card
and the same card without a signature have the same one. A card that is too large is refused with the remedy, and so is a
copy that is named twice.

**What is a stand-in.** No fleet runs, and the program uses nothing of Mycelium itself: it shows how a fleet would build
such a report. The names of the three copies are written in the program. Nothing is sent. The key is one that anybody
can read in the source.

**What was in force.** The rules of one such tool, for which the program was written: 64 KiB for one report, and two
formats, because agents come with either. One is an A2A card, the other an AgentFacts document with more fields.

**What it does not exercise.**

- **Limitation:** whether a copy behaves as its card says. The card is what the fleet says about itself
  ([AgentFacts: what it guarantees, and what it does not](../features/agentfacts.md#what-it-guarantees-and-what-it-does-not)).
- **Limitation:** what the receiver does with a report. That is up to the receiver, and a person there may still have to
  agree to the card. A client that can reach a node reads its card there ([A2A](../features/a2a.md)).
- **Limitation:** which copies really run. The program takes the list as it is given. A fleet would read it from its own
  members ([capability discovery](../features/capability-discovery.md)).

## Walkthrough

### ① One agent, three copies

<a class="flow-step" id="step-1" href="#card-flow" data-flow-step="1">▶ Show this step</a>

The program has the agent's card and the names of three copies. In the diagram they are drawn as nodes.

### ② A report for each copy

<a class="flow-step" id="step-2" href="#card-flow" data-flow-step="2">▶ Show this step</a>

`report` builds the card, one report for each copy, and the signed whole:

<!-- snippet: examples/coop/src/bin/card_feed.rs#report -->
```rust title="examples/coop/src/bin/card_feed.rs"
let (card, batch) = card_feed::report(&agent, format, Some(&key), &reporter, &running, &key)
    .expect("the report builds");
```

The fingerprint is worked out from the card's contents in a fixed order. So the same card always has the same one, and
the receiver can count copies and cards apart.

<!-- snippet: examples/coop/src/bin/card_feed.rs#one-card -->
```rust title="examples/coop/src/bin/card_feed.rs"
assert_eq!(one.len(), 1, "every copy names the same card");
assert_eq!(records.len(), running.len(), "one record per copy");
```

### ③ One signature over all of it

<a class="flow-step" id="step-3" href="#card-flow" data-flow-step="3">▶ Show this step</a>

The card can carry a signature of its own. The reports are always signed, together. Without the card's own signature the
card is still the same card:

<!-- snippet: examples/coop/src/bin/card_feed.rs#unsigned -->
```rust title="examples/coop/src/bin/card_feed.rs"
let (card, batch) = card_feed::report(&agent, CardFormat::A2a, None, &reporter, &running, &key)
    .expect("an unsigned card still travels in a signed batch");
check(&card, &batch, &running).expect("the report checks");
assert_eq!(card.digest, digests[0], "a card and its signed copy share a digest");
```

### ④ A card that is too large

<a class="flow-step" id="step-4" href="#card-flow" data-flow-step="4">▶ Show this step</a>

The program makes a card with 400 long names in it. The refusal comes here, and not from the receiver after the reports
have been sent.

<!-- snippet: examples/coop/src/bin/card_feed.rs#too-big -->
```rust title="examples/coop/src/bin/card_feed.rs"
let refused = card_feed::report(&big, CardFormat::A2a, None, &reporter, &running, &key)
    .expect_err("a card over the record bound is refused");
assert!(refused.contains("upload it"), "the refusal names the fix: {refused}");
```

## What to try next

- Name four copies in place of three. There are four reports, and still one fingerprint.
- Write the reports to a file in place of running the demonstration. The top of the source lists the options. The
  program never writes over a file that exists, so that a batch can be sent again unchanged.

## Where this matters

- [Operations](../operate/README.md): tell others what runs when nothing has a fixed address.
- [Audit](../audit/README.md): a signed statement of which card was in use, and by how many copies.
- Go deeper: [AgentFacts](../features/agentfacts.md), the document in which a node describes itself.
- Before: [ask any node what is wrong](diagnostics.md).

## Tested by

- The CI job **Food-Rescue Co-op example suite** runs this example on every change (✓), and fails when an assertion
  does.
- The diagram's names are checked against the code (`scripts/check-scene-names.py`), and the code on this page is a
  copy that is compared with the example (`scripts/sync-snippets.py`).
