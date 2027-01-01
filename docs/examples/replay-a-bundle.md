---
source: mycelium-sim/examples/replay_a_bundle.rs
scene: docs/examples/scenes/replay-a-bundle.scene.jsonl
chapter: 9
spine: 12
themes: [audit, develop]
capabilities: [AU3]
patterns: [P18]
ci: "✓"
---

# Play an evening again

## In brief

Each evening the depot of the Food-Rescue Co-op in Riverside goes through its offers: what can still be collected, and what is
too old? The answer depends on the clock. If somebody asks next week why the vegetables were kept, that evening is over. But
it was recorded, so it can be played again, as often as you like, and also with changed code.

In this example you will:

- record what a piece of code was told and what it did;
- play the recording again, and get the same decisions;
- put a mistake into the code, and see the first decision that differs.

<div class="flow-player" id="replay-flow"
     data-flow-renderer="generic"
     data-flow-scene="examples/scenes/replay-a-bundle.scene.jsonl"
     data-flow-label="An evening round, recorded and played again">
<p>On the documentation site, an animated diagram plays here. The diagram below shows the same steps.</p>
</div>

```mermaid
flowchart LR
  accTitle: An evening, played again
  accDescr: A depot's evening round is recorded in a folder. Played again from the folder it decides the same. With a mistake in the code, the replay stops at the first decision that differs.
  c_run(("the evening"))
  c_f[("folder")]
  c_again(("played again"))
  c_run -->|"① record"| c_f
  c_f -->|"② keep"| c_f
  c_f -->|"③ again"| c_again
  c_f -->|"④ a mistake"| c_again
```

## Run it

You need the repository and a Rust toolchain. From the repository root:

```bash
cargo run -p mycelium-sim --example replay_a_bundle
```

**You should see**:

<!-- output: examples::replay_a_bundle -->
```text
recorded  4 decisions: bread: collect, vegetables: collect, tins: collect
kept      build.json, choices.trace, config.json, witness.json
again     the same 4 decisions, from the folder: no clock was read
a mistake the first decision that differs is number 2, the line about the vegetables
mended    the same folder plays through again

replay_a_bundle: PASS
```

## What this run shows, and what it does not

**What it asserts.** The program stops with an error unless the replay uses every recorded decision and comes to the same
answer, the code with the mistake departs at decision number 2 (they are counted from 0), and the mended code plays through.

**What is a stand-in.** The clock of that evening is a number in the program, and the log is not written to a disk. The round
is one function, not a node.

**What was in force.** The crate `mycelium-sim`. The library records through it in a build with the feature `sim`, which no
published build has.

**What it does not exercise.**

- **Limitation:** what goes past the recorder. Code that reads the clock by itself is not recorded, and its replay can differ
  without a word ([replay](../features/replay.md)).
- **Limitation:** several nodes. This recording is of one piece of code
  ([replay and simulation](../guide/19-replay-and-simulation.md)).
- **Limitation:** a mistake that changes nothing the recorder sees. The replay then finds nothing. For that, a recording names
  what it is there to show, and a test has to check it ([what is proven](../operations/what-is-proven.md)).

## Walkthrough

### ① The evening is recorded

<a class="flow-step" id="step-1" href="#replay-flow" data-flow-step="1">▶ Show this step</a>

<!-- snippet: mycelium-sim/examples/replay_a_bundle.rs#sweep -->
```rust title="mycelium-sim/examples/replay_a_bundle.rs"
/// The evening's round. What it decides by comes in through `seams`, and what it does goes out through them.
fn sweep(seams: &mut Seams<'_>, grace_ms: u64) -> Result<Vec<String>, Divergence> {
    let now = seams.wall_now_ms()?;
    let mut lines = Vec::new();
    for offer in &OFFERS {
        let in_time = now <= offer.collect_by_ms + grace_ms;
        let line = format!("{}: {}", offer.what, if in_time { "collect" } else { "too old" });
        seams.fs("evening.log", "write_all", line.as_bytes(), 0, false, || FsOutcome::Ok(line.len()))?;
        lines.push(line);
    }
    Ok(lines)
}
```

1. `wall_now_ms` asks for the time. In a recording the answer is kept, in a replay it is handed back.
2. `fs` is the line in the log. What is kept is where it goes, how long it is and a digest of it, not the line.

### ② What is kept

<a class="flow-step" id="step-2" href="#replay-flow" data-flow-step="2">▶ Show this step</a>

<!-- snippet: mycelium-sim/examples/replay_a_bundle.rs#record -->
```rust title="mycelium-sim/examples/replay_a_bundle.rs"
let (kernel, that_evening) = evening(Kernel::recording(), GRACE_MS);
let that_evening = that_evening.expect("a recording departs from nothing");
Bundle::new(kernel.trace().clone())
    .witnessed_by("a van may be half a minute late", None::<String>)
    .write(&folder)
    .expect("the folder is written");
```

`build.json` says which build made the recording. Played with another build, it says something weaker: what that build would
have done. `witness.json` holds the sentence that the recording is there to show.

### ③ Played again

<a class="flow-step" id="step-3" href="#replay-flow" data-flow-step="3">▶ Show this step</a>

<!-- snippet: mycelium-sim/examples/replay_a_bundle.rs#replay -->
```rust title="mycelium-sim/examples/replay_a_bundle.rs"
let bundle = Bundle::read(&folder).expect("the folder reads back");
let (kernel, again) = evening(Kernel::replaying(bundle.trace.clone()), GRACE_MS);
assert_eq!(again.as_ref().ok(), Some(&that_evening), "the same decisions, and the same answer");
assert_eq!(kernel.position(), bundle.trace.len(), "every recorded decision was used");
```

The round does not know that it is a replay. It gets its answers from another place:

<!-- snippet: mycelium-sim/examples/replay_a_bundle.rs#run -->
```rust title="mycelium-sim/examples/replay_a_bundle.rs"
/// One evening under `kernel`, which records what happens or hands back what was recorded.
fn evening(mut kernel: Kernel, grace_ms: u64) -> (Kernel, Result<Vec<String>, Divergence>) {
    let mut sources = Sources::seeded(7, 1_789_000_000_010); // the clock of that evening
    let result = sweep(&mut Seams::new(&mut kernel, &mut sources, "depot"), grace_ms);
    (kernel, result)
}
```

### ④ Played with a mistake

<a class="flow-step" id="step-4" href="#replay-flow" data-flow-step="4">▶ Show this step</a>

<!-- snippet: mycelium-sim/examples/replay_a_bundle.rs#mistake -->
```rust title="mycelium-sim/examples/replay_a_bundle.rs"
// Somebody forgets that a van may be late.
let (_, changed) = evening(Kernel::replaying(bundle.trace.clone()), 0);
let first = changed.expect_err("the log of the evening comes out differently");
```

`Divergence` carries both sides, the recorded decision and the new one. The replay stops there, since what follows would be
neither the old evening nor a new one.

## What to try next

- Change `GRACE_MS` to 5 and run the program. It records the evening anew, so it plays through. Why is that no proof that the
  change is right?
- Record a whole node: [replay and simulation](../guide/19-replay-and-simulation.md#recording-a-node-not-a-function).
- To ask why a running node decided something, without a recording, read
  [the decision trace](../features/rule-catalogue-and-decision-trace.md).

## Where this matters

Use this for a decision that depends on time or on chance, and that somebody may question later. For a function that depends
only on what it is given, a plain test does the same. For auditors, [the Audit pages](../audit/README.md) say which records
a node keeps and how far each can be trusted. For developers, [the Developer pages](../develop/README.md).

## Tested by

CI runs this program on every change, in the job `Test`, and compares what it prints with this page.
