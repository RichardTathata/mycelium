---
theme: audit
---

# Play a run again

```mermaid
flowchart LR
  accTitle: Record a run, and play it again with the same or with changed code
  accDescr: A run is recorded with everything it read from outside, such as the clock. The recording is played again. With the same code the same decisions come out. With changed code the replay stops at the first decision that differs.
  R["a run"] -->|"each clock reading,<br/>each random number,<br/>each file access"| B[("the bundle")]
  B --> S["the same code"] --> Y["the same decisions"]
  B --> C["changed code"] --> N["stops at the first<br/>that differs"]
```

## What it is

A program decides by what it reads: the clock, a random number, a file, an answer from outside. A recording keeps each of these in
order, in a folder called a bundle. Later the program runs again and is handed the recorded values instead of new ones. So it goes
through the same decisions, on any machine, and a changed program shows where it first takes another way.

## Why it matters

The depot refused the vegetables last night, and today the same code takes them. "It works for me" is the end of most such
conversations, because last night's clock is gone. With a recording, it is the beginning of one.

## When to use it, and when not

- **Use it** to hand a failure to somebody else, who can then see it too.
- **Use it** to show that a change mends just this case, or to find the decision that it alters.
- **Not** as evidence of what happened in production. A normal build records nothing, and nobody signs a bundle. That is what
  [the decisions](decisions-and-evidence.md) are for.
- **Not** for the interplay of several nodes: a recording holds one.

## How

### Record

Your program reads the clock and the rest through `seams`:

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

Then it can be recorded, and written down with the sentence that was expected to hold:

<!-- snippet: mycelium-sim/examples/replay_a_bundle.rs#record -->
```rust title="mycelium-sim/examples/replay_a_bundle.rs"
let (kernel, that_evening) = evening(Kernel::recording(), GRACE_MS);
let that_evening = that_evening.expect("a recording departs from nothing");
Bundle::new(kernel.trace().clone())
    .witnessed_by("a van may be half a minute late", None::<String>)
    .write(&folder)
    .expect("the folder is written");
```

**A random seed alone is not a recording.** With the same seed, changed code draws the same numbers and uses them for other things. The
bundle keeps what was asked and what was answered, and so notices.

### Play it again

<!-- snippet: mycelium-sim/examples/replay_a_bundle.rs#replay -->
```rust title="mycelium-sim/examples/replay_a_bundle.rs"
let bundle = Bundle::read(&folder).expect("the folder reads back");
let (kernel, again) = evening(Kernel::replaying(bundle.trace.clone()), GRACE_MS);
assert_eq!(again.as_ref().ok(), Some(&that_evening), "the same decisions, and the same answer");
assert_eq!(kernel.position(), bundle.trace.len(), "every recorded decision was used");
```

Now with a change in the code:

<!-- snippet: mycelium-sim/examples/replay_a_bundle.rs#mistake -->
```rust title="mycelium-sim/examples/replay_a_bundle.rs"
// Somebody forgets that a van may be late.
let (_, changed) = evening(Kernel::replaying(bundle.trace.clone()), 0);
let first = changed.expect_err("the log of the evening comes out differently");
```

The error names the first decision that differs, with both sides of it. The replay does not go on after that, since everything behind it
could be a consequence.

[The example](../examples/replay-a-bundle.md) has both, step by step.

### Record a whole node

This needs a program built for it. In a normal build the recording is not there at all:

```bash
cargo build --features cli,sim
GOSSIP_RECORD_BUNDLE_DIR=./bundle ./target/debug/mycelium -c node.toml
```

The bundle is written when the node is stopped. If the node keeps a [decision trace](decisions-and-evidence.md#ask-the-node-about-its-own-choices),
it is in there too, and two runs can be compared decision by decision.

### Read a bundle that somebody gives you

| Look at | Because |
|---|---|
| the build in `build.json` | only with the same build is it a replay. With another one it is a test of that one on old values |
| the sentence in `witness.json` | without one, the bundle shows a run in which nothing went wrong. A green replay then proves nothing |
| whether there is a `decisions.jsonl` | without it, the decisions are not known. That is not the same as "none" |

A bundle is made to be handed on, and it holds settings and what came in from outside. The program that makes it has to take secrets
out. So read it before you send it to somebody.

## Limitations

- **Limitation:** one node, and not a fleet. Which of two messages of different nodes came first is not replayed
  ([replay bundles](../features/replay.md#what-it-guarantees-and-what-it-does-not)).
- **Limitation:** what does not go through the seams is not recorded. In your own code that is up to you
  ([replay bundles](../features/replay.md)).
- **Limitation:** a node that keeps its state on disk cannot be replayed decision by decision yet
  ([what is proven](../operations/what-is-proven.md#persisted-node-s-recording-replays-decision)).

## Examples that show this

- [Play an evening again](../examples/replay-a-bundle.md): a recording, a mistake, and the decision it changes.
- `mycelium test --faults replay units/` records a small fleet of yours and plays it again. It needs the same special build
  ([the faults](../features/test-faults.md)).

## Reference

- [Replay bundles](../features/replay.md), and [what goes through the seams](../design/replay-nondeterminism-inventory.md).
- [Diagnosing](../operate/diagnosing.md).
