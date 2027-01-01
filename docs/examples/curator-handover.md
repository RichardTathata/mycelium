---
source: mycelium-wiki/examples/curator_handover.rs
scene: docs/examples/scenes/curator-handover.scene.jsonl
chapter: 6
themes: [secure, audit]
features: [mandates, wiki-substrate]
patterns: [P14, P15]
ci: "✓"
---

# Hand over a job, and refuse the one who had it

## In brief

A council in Riverside keeps its minutes in a wiki, and one curator at a time may change them. When the council appoints
a new curator, the one before may not have heard. Perhaps a text is half written and about to be saved.

If a program first checks who is curator and then saves, the appointment can change in between. Here both happen in one
step: the text is saved only if the appointment still stands, and otherwise nothing is saved at all.

In this example you will:

- appoint a curator in the same repository that holds the minutes;
- refuse somebody who writes before being appointed;
- appoint a successor who has read what the one before left;
- refuse the old curator, who does not know yet, and see that the page was not changed.

<div class="flow-player" id="curator-flow"
     data-flow-renderer="generic"
     data-flow-scene="examples/scenes/curator-handover.scene.jsonl"
     data-flow-label="A council hands a wiki from one curator to the next">
<p>On the documentation site an animated diagram plays here. The figure below shows the same six steps.</p>
</div>

```mermaid
flowchart LR
  accTitle: The old curator writes once more, and nothing is written
  accDescr: A council appoints a curator for its wiki by setting a reference in the wiki's own repository. Every write checks that reference in the same transaction. When the council appoints somebody else, a write by the one before is refused and leaves nothing behind.
  c_c["#gt;_ council"]
  c_a(("Curator A"))
  c_w[("wiki repository")]
  c_b(("Curator B"))
  c_c -->|"① appoint A"| c_w
  c_a -->|"② A writes"| c_w
  c_b --x|"③ B, too early (refused: MandateRevoked)"| c_w
  c_c -->|"③ B, too early"| c_w
  c_a --x|"④ A writes again (refused: MandateRevoked)"| c_w
  c_b -->|"⑤ B writes"| c_w
  c_w -->|"⑥ who wrote what"| c_c
```

[How to read the diagrams](reading-the-diagrams.md) explains the shapes and colours.

## Run it

You need a Rust toolchain (the repository pins it in `rust-toolchain.toml`). You also need `git`. From the repository root:

```bash
cargo run -p mycelium-wiki --example curator_handover --features git-store
```

**You should see** seven numbered parts. This is from part 4, where the old curator writes again, shortened at `…`:

<!-- output: examples::curator_handover -->
```text
4. curator A writes again — refused, and nothing is written
   refused: write refused by the mandate fence: refs/mycelium/mandate/norfolk holds d1322c5e165b…, this writer was appointed under 7f0f3cdc4b59…
…
     content before : "Agreed: repair café on Saturdays."
     content after  : "Agreed: repair café on Saturdays."
     HEAD before    : d1322c5e165b
     HEAD after     : d1322c5e165b
```

## What this run shows, and what it does not

**What it asserts.** The run stops with an error unless each of these holds. The appointed curator can write. Somebody
who is not appointed yet is refused. A successor who has not read the notes, or whose history has a hole, is not ready.
After the handover the old curator is refused, and the refusal says that the appointment has changed, and not that
somebody else was faster. The text and the history are the same before and after the refused write. The new curator can
write. Each accepted write keeps its author.

**What is a stand-in.** One program plays the council and both curators, one after the other. The appointments are set
with plain `git` commands.

**What was in force.** A real git repository in a temporary folder. No node runs, and nothing is sent to another
machine.

**What it does not exercise.**

- **Limitation:** two curators who write at the same moment. The run does one thing after the other; that git checks and
  writes in one transaction is what keeps them apart
  ([the fence, in the guide](../guide/21-mandates.md#the-fence-is-one-transaction-not-two-operations)).
- **Limitation:** a program that does not ask for the check. It is an option of each writer. Whoever opens the same
  repository without it, or uses `git` directly, writes without being checked
  ([mandates: what this does not establish](../guide/21-mandates.md#what-this-does-not-establish)).
- **Limitation:** a refused text that was confidential. The page and the history do not change, but `git` has stored the
  text as a loose object before the refusal, and keeps it until it cleans up
  ([the wiki](../features/wiki-substrate.md)).
- **Limitation:** who may appoint. Anybody who can write to the repository can move the reference
  ([mandates: what this does not establish](../guide/21-mandates.md#what-this-does-not-establish)).
- **Limitation:** a copy of the repository on another machine. The same check goes along when changes are sent there, and
  this run does not show it ([the wiki](../features/wiki-substrate.md)).

## Walkthrough

### ① The council appoints a curator

<a class="flow-step" id="step-1" href="#curator-flow" data-flow-step="1">▶ Show this step</a>

An appointment is a reference in the wiki's own repository: a name that points at one commit, as a branch does. To
appoint somebody else is to let the name point at another commit.

<!-- snippet: mycelium-wiki/examples/curator_handover.rs#appoint -->
```rust title="mycelium-wiki/examples/curator_handover.rs"
git(&dir, &["update-ref", MANDATE_REF, &appointment_a]);
```

### ② The curator writes

<a class="flow-step" id="step-2" href="#curator-flow" data-flow-step="2">▶ Show this step</a>

A curator opens the wiki with a name and with the appointment they believe they have:

<!-- snippet: mycelium-wiki/examples/curator_handover.rs#store -->
```rust title="mycelium-wiki/examples/curator_handover.rs"
fn store_for(dir: &Path, curator: &str, expected_mandate: &str) -> GitStore {
    let mut cfg = GitStoreConfig::for_group(dir, COUNCIL);
    cfg.author_name = curator.to_string();
    cfg.mandate = Some(MandateFence {
        refname: MANDATE_REF.to_string(),
        expected: expected_mandate.to_string(),
    });
    GitStore::open(cfg).expect("the store opens")
}
```

From then on each write checks the appointment and stores the text in one git transaction. Both happen, or neither.

<!-- snippet: mycelium-wiki/examples/curator_handover.rs#first-write -->
```rust title="mycelium-wiki/examples/curator_handover.rs"
let curator_a = store_for(&dir, "Curator A", &appointment_a);
let v = current_version(&curator_a);
curator_a.write_section("minutes", &section("Agreed: repair café on Saturdays."), v).expect("the appointed curator writes");
```

### ③ A successor, not too early

<a class="flow-step" id="step-3" href="#curator-flow" data-flow-step="3">▶ Show this step</a>

Curator A leaves two notes for the next one. The council's rule is that nobody is curator twice in a row, and it has to
know the history to apply that. At first a record is missing and the notes are unread:

<!-- snippet: mycelium-wiki/examples/curator_handover.rs#not-ready -->
```rust title="mycelium-wiki/examples/curator_handover.rs"
let verdict = ready(&successor, &journal, &early);
assert!(verdict.is_err(), "not ready: the history has a hole, and nothing was read");
```

Curator B writes all the same. The wiki refuses, because the appointment there is not B's:

<!-- snippet: mycelium-wiki/examples/curator_handover.rs#too-early -->
```rust title="mycelium-wiki/examples/curator_handover.rs"
let refused = curator_b_early
    .write_section("minutes", &section("B, before the appointment."), current_version(&curator_b_early))
    .expect_err("a curator who is not appointed yet does not write");
assert!(refused.as_mandate_revoked().is_some(), "refused by the appointment, and for no other reason: {refused}");
```

Then the missing record arrives, B reads the notes, and the council moves the appointment:

<!-- snippet: mycelium-wiki/examples/curator_handover.rs#reappoint -->
```rust title="mycelium-wiki/examples/curator_handover.rs"
git(&dir, &["update-ref", MANDATE_REF, &appointment_b]);
```

### ④ The old curator writes again

<a class="flow-step" id="step-4" href="#curator-flow" data-flow-step="4">▶ Show this step</a>

Nobody told Curator A. The write is right in every way but one: the appointment behind it has changed.

<!-- snippet: mycelium-wiki/examples/curator_handover.rs#refused -->
```rust title="mycelium-wiki/examples/curator_handover.rs"
let e = curator_a
    .write_section("minutes", &section("Agreed: sell the hall."), v)
    .expect_err("a curator whose appointment has moved does not write");
let revoked = e.as_mandate_revoked().expect("refused as a revocation, not as a conflict");
```

The refusal is not the one you get when somebody else has changed the page first. Then you would read it again and
retry. Here it never helps to retry. And the page and its history are what they were:

<!-- snippet: mycelium-wiki/examples/curator_handover.rs#nothing-left -->
```rust title="mycelium-wiki/examples/curator_handover.rs"
assert_eq!((read_body(&dir), head_after), (before, head_before), "a refused write leaves nothing behind");
```

### ⑤ The new curator writes

<a class="flow-step" id="step-5" href="#curator-flow" data-flow-step="5">▶ Show this step</a>

Curator B opens the wiki with the new appointment, and the write is stored.

### ⑥ The history says who wrote what

<a class="flow-step" id="step-6" href="#curator-flow" data-flow-step="6">▶ Show this step</a>

<!-- snippet: mycelium-wiki/examples/curator_handover.rs#authors -->
```rust title="mycelium-wiki/examples/curator_handover.rs"
let authors: Vec<&str> = log.lines().filter_map(|l| l.split(" — ").next()).collect();
assert_eq!(authors, ["Curator B", "Curator A", "Council"], "each accepted write keeps its author");
```

## What to try next

- Leave out the line that moves the appointment in step ③. The old curator is then still the curator, and the run stops
  where it expects a refusal.
- Leave out the line in which the successor reads the notes, `read_through`. The history alone is not enough, and the
  run stops where it expects B to be ready.

## Where this matters

- [Security](../secure/README.md): check authority where the change is made, and not a moment before.
- [Audit](../audit/README.md): a handover changes who may write next, and not what was written.
- Go deeper: [the guide on mandates](../guide/21-mandates.md) and [the wiki](../features/wiki-substrate.md).
- Before: [work out who may coordinate next](strict-eligibility.md).

## Tested by

- The CI job **Wiki (data plane)** runs this example on every change (✓), and fails when an assertion does.
- The diagram's names are checked against the code (`scripts/check-scene-names.py`), and the code on this page is a
  copy that is compared with the example (`scripts/sync-snippets.py`).
