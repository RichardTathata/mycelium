---
source: examples/bike_depots.rs
scene: docs/examples/scenes/bike-depots.scene.jsonl
chapter: 5
themes: [develop, operate, audit]
capabilities: [GC16, GC17, GC18, GC19]
patterns: [P1]
ci: "✓"
---

# Compare the fleet with its files

## In brief

Riverside lends bikes from three depots. What each depot offers is written in a small file, and so is the evening
round, when somebody brings the bikes back to where they belong. Any depot may take the round, but one is enough.

With the files you can find a mistake before anything runs. Later you can ask what is missing. And when a file
changes, the fleet can learn about it while it runs.

In this example you will:

- check the files of a whole fleet before you start it;
- let the depots settle who takes the round, and stop the one that does;
- find the depot that is in the files and not in the fleet;
- change a file while the fleet runs, and then make a mistake in it.

<div class="flow-player" id="bikes-flow"
     data-flow-renderer="generic"
     data-flow-scene="examples/scenes/bike-depots.scene.jsonl"
     data-flow-label="Three depots start from files and share a round">
<p>On the documentation site an animated diagram plays here. The figure below shows the same five steps.</p>
</div>

```mermaid
flowchart LR
  accTitle: What should be there is in files, and the fleet is compared with them
  accDescr: Three bike depots start from their files. One of them takes the round, and when it stops another goes on. The office compares the files with what it sees, and one depot is missing. Then a file is changed while the fleet runs, and a file with a mistake changes nothing.
  c_f[("unit files")]
  c_o{{"office"}}
  c_a(("depot"))
  c_b(("depot"))
  c_c(("depot"))
  c_k[("book")]
  c_f -->|"① check"| c_f
  c_a -->|"② start"| c_o
  c_b -->|"② start"| c_o
  c_c -->|"② start"| c_o
  c_b -->|"③ take the round"| c_k
  c_a -->|"③ take the round"| c_k
  c_f -->|"④ compare"| c_o
  c_f -->|"⑤ change a file: command"| c_o
  c_o -->|"⑤ change a file: gossip"| c_a
  c_f --x|"⑤ change a file: command (refused: Refused)"| c_o
```

[How to read the diagrams](reading-the-diagrams.md) explains the shapes and colours.

## Run it

You need a Rust toolchain (the repository pins it in `rust-toolchain.toml`) and permission to open loopback sockets. From the repository root:

```bash
cargo run --example bike_depots
```

**You should see** a line for each of the five parts, with its number in front, and at the end `All assertions passed.`

## What this run shows, and what it does not

**What it asserts.** The run stops with an error unless each of these holds. The three files pass the check, and a copy
in which no depot can take the round does not. The office sees the three depots by name. One depot takes the last
three rounds. After it has stopped, another one takes at least two later ones. A round that is written down a second time
changes nothing in the book. The office names the depot that stopped, and no other. New opening hours in a file reach
another node, and a second after a file with a mistake they are as they were.

**What is a stand-in.** The depots and the office run in one process, each node with its own port. The book is a table
in the memory of that process. The "evening" comes every two seconds.

**What was in force.** No TLS, and no token at the office's gateway: whoever reached it could declare something.

**What it does not exercise.**

- **Limitation:** a network that is cut in two. Each half then has a depot that takes the round, and both do it. Only a
  book that knows the key of a round keeps one entry
  ([recurring work: what it guarantees, and what it does not](../features/recurring-work.md#what-it-guarantees-and-what-it-does-not)).
- **Limitation:** a depot that fails. Here it takes its leave. After a failure the next one goes on only when the word of
  the first has expired ([the same page](../features/recurring-work.md#what-it-guarantees-and-what-it-does-not)).
- **Limitation:** clocks that disagree, and a changed period. Two depots with different clocks can give one round two
  keys. And while two versions of a file run, with two periods under one `id`, nobody takes the round
  ([the same page](../features/recurring-work.md#what-it-guarantees-and-what-it-does-not)).
- **Limitation:** rounds that were missed while nobody was there. The files say `skip`, so they are left out. The run
  does not look at this ([the unit file: `on_missed`](../reference/unit-file.md#schedule)).
- **Limitation:** a depot that is started again. The comparison names what is missing, and starts nothing. A fleet that
  fills the gap by itself is in [Grow a capability that the fleet lacks](first-stem-fleet.md).
- **Limitation:** the command `mycelium declare --watch`. The program uses the same code as the command, and asks it
  three times to look at the file ([declare](../features/declare.md)).

## Walkthrough

### ① Check

<a class="flow-step" id="step-1" href="#bikes-flow" data-flow-step="1">▶ Show this step</a>

A unit file says what one node offers and which work it may take. This is the depot in the north. `[[capability]]` says
that there is a depot with twelve places, and `[[schedule]]` declares the evening round and says that any depot may hold
it:

<!-- snippet: examples/units/bike_depots/north.toml#unit -->
```toml title="examples/units/bike_depots/north.toml"
principal = "north"

[[capability]]
ns = "bikes"
name = "depot"
ttl_secs = 5
  [capability.attrs]
  depot = "north"
  places = 12

[[schedule]]
id = "evening-round"
period_secs = 2
on_missed = "skip"
  [schedule.holders]
  ns = "bikes"
  name = "depot"
```

`check` reads all files together. It needs no network, and no node has to run.

<!-- snippet: examples/bike_depots.rs#check -->
```rust title="examples/bike_depots.rs"
let declared = units(Path::new(UNITS));
let report = check(&declared, &[], &CheckOptions::default());
assert_eq!(report.exit_code(), 0, "{}", report.render_text());
```

Nobody in Riverside has a workshop. If the round belonged to one, nobody would ever take it, and nothing would say so
while the fleet runs. The check does:

<!-- snippet: examples/bike_depots.rs#mistake -->
```rust title="examples/bike_depots.rs"
let mut nobody_can = declared.clone();
for unit in &mut nobody_can {
    unit.config.schedules[0].holders.name = "workshop".into();
}
let report = check(&nobody_can, &[], &CheckOptions::default());
assert_ne!(report.exit_code(), 0);
assert!(report.findings.iter().any(|f| f.kind == "schedule without holders"), "{}", report.render_text());
```

On the command line the same check is `mycelium wire-check examples/units/bike_depots`.

### ② Start

<a class="flow-step" id="step-2" href="#bikes-flow" data-flow-step="2">▶ Show this step</a>

A depot starts from its file. `run_capability_probes` announces what the file offers, and `run_schedule` takes part in
the round that the file declares:

<!-- snippet: examples/bike_depots.rs#depot -->
```rust title="examples/bike_depots.rs"
async fn depot(unit: &Unit, office: &GossipAgent, book: &Book) -> Depot {
    let agent = node(Some(office), None).await;
    let paused = Arc::new(AtomicBool::new(false));
    let offers = tokio::spawn(run_capability_probes(Arc::clone(&agent), unit.config.clone(), paused, |_| {}));
    let (name, book) = (unit.name.clone(), Arc::clone(book));
    let round = agent
        .run_schedule(&unit.config.schedules[0], move |run| {
            let (name, book) = (name.clone(), Arc::clone(&book));
            async move {
                write_down(&book, run.operation_id().to_string(), &name, run.slot);
                Ok(())
            }
        })
        .expect("the round is declared well");
    Depot { agent, round, offers }
}
```

### ③ Take the round

<a class="flow-step" id="step-3" href="#bikes-flow" data-flow-step="3">▶ Show this step</a>

Nobody gives out the round. Each depot says that it could take it, and each works out the same order from the names of
the nodes. The first in that order takes it, for as long as the others hear from it.

The run waits until one depot has the last three rounds in the book:

<!-- snippet: examples/bike_depots.rs#holder -->
```rust title="examples/bike_depots.rs"
let newest = |book: &Book| {
    let mut rounds: Vec<(u64, String)> = book.lock().unwrap().values().map(|(who, slot)| (*slot, who.clone())).collect();
    rounds.sort();
    rounds.into_iter().rev().take(3).map(|(_, who)| who).collect::<Vec<_>>()
};
until("the last three rounds by one depot", || {
    let who = newest(&book);
    who.len() == 3 && who.iter().all(|w| *w == who[0])
})
.await;
let first = newest(&book)[0].clone();
```

Then it stops this depot:

<!-- snippet: examples/bike_depots.rs#stop -->
```rust title="examples/bike_depots.rs"
let Depot { agent, round, offers } = depots.remove(&first).unwrap();
drop(round);
offers.abort();
agent.shutdown_with_timeout(Duration::from_secs(5)).await;
```

It takes back what it has said about itself, so the next one in the order goes on at once. After a failure nobody takes
anything back, and the others wait until its last word has expired. For a short time two depots may think that it is
their turn. That is why each round has a key, made from the name of the schedule and the number of the period. The book
looks at the key:

<!-- snippet: examples/bike_depots.rs#book -->
```rust title="examples/bike_depots.rs"
fn write_down(book: &Book, round: String, who: &str, slot: u64) -> bool {
    let mut book = book.lock().unwrap();
    if book.contains_key(&round) {
        return false;
    }
    book.insert(round, (who.to_string(), slot));
    true
}
```

<!-- snippet: examples/bike_depots.rs#one-each -->
```rust title="examples/bike_depots.rs"
let (round, (who, slot)) = book.lock().unwrap().first_key_value().map(|(k, v)| (k.clone(), v.clone())).unwrap();
assert!(!write_down(&book, round.clone(), "somebody else", slot), "the book has this round already");
assert_eq!(book.lock().unwrap()[&round].0, who, "and the first entry stays");
```

### ④ Compare

<a class="flow-step" id="step-4" href="#bikes-flow" data-flow-step="4">▶ Show this step</a>

The names in the files are what should be there. The names that the office sees are what is there. The rest is a
difference of two sets:

<!-- snippet: examples/bike_depots.rs#compare -->
```rust title="examples/bike_depots.rs"
until("the office no longer sees it", || !seen(&office).contains(&first)).await;
let missing: Vec<String> = names.difference(&seen(&office)).cloned().collect();
assert_eq!(missing, std::slice::from_ref(&first), "declared, and not there");
```

### ⑤ Change a file

<a class="flow-step" id="step-5" href="#bikes-flow" data-flow-step="5">▶ Show this step</a>

`Watch` looks at a folder and tells a gateway when a file in it has changed. The office's file holds the hours of a
helpline:

<!-- snippet: examples/bike_depots.rs#declare -->
```rust title="examples/bike_depots.rs"
let mut watch = Watch::new(WatchConfig::new(format!("http://127.0.0.1:{http}"), &project));
write("nine", "");
assert!(matches!(watch.tick().await, Ok(Tick::Declared { units: 1, .. })));
until("the helpline is known", || opens().as_deref() == Some("nine")).await;

write("half past eight", "");
assert!(matches!(watch.tick().await, Ok(Tick::Declared { units: 1, .. })));
until("the new time is known", || opens().as_deref() == Some("half past eight")).await;
```

Before it sends anything, it does the check from the first step. This file asks for a workshop, which nobody offers:

<!-- snippet: examples/bike_depots.rs#refused -->
```rust title="examples/bike_depots.rs"
write("seven", "[[requirement]]\nns = \"bikes\"\nname = \"workshop\"\n");
assert!(matches!(watch.tick().await, Ok(Tick::Refused { .. })), "nobody offers a workshop");
tokio::time::sleep(Duration::from_secs(1)).await;
assert_eq!(opens().as_deref(), Some("half past eight"), "a second later the last good hours still stand");
```

## What to try next

- Write `name = "workshop"` in the `holders` of all three files and run `cargo run --bin mycelium -- wire-check
  examples/units/bike_depots`. It names the error and ends with a failure.
- Take the `drop(round)` and the two lines after it out of the run, so that nobody stops. The run waits a minute for
  another depot to take a round, and then it gives up.

## Where this matters

- [Operations](../operate/README.md): find out what should be there and is not, from files that you keep in git.
- [Developer](../develop/README.md): give a fleet work that is due again and again, without a server that hands it out.
- [Audit](../audit/README.md): say at any time [which of the declared are there](../audit/declared-versus-observed.md).
- Go deeper: [recurring work](../features/recurring-work.md), [unit files and the check](../features/unit-files-and-wire-check.md)
  and [declare](../features/declare.md).

## Tested by

- The CI job **Test (core, binaries, integration, examples)** runs this example on every change (✓), and fails when an
  assertion does.
- The diagram's names are checked against the code (`scripts/check-scene-names.py`), and the code on this page is a
  copy that is compared with the example (`scripts/sync-snippets.py`).
