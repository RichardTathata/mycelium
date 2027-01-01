---
source: mycelium-wasm-host/examples/why_not_installed.rs
scene: docs/examples/scenes/why-not-installed.scene.jsonl
chapter: 9
themes: [audit, operate, secure]
capabilities: [AU2]
patterns: [P12]
ci: "✓"
---

# Ask a host why it did not install something

## In brief

Each branch of Riverside's seed library should be able to hold the planting calendar. Somebody publishes it, and
nothing happens. There is no error. The hosts are doing what they were told, and the question is only what that was.

A host that installs things by itself decides many times a minute. It can keep a trace of these decisions: the rule, the
answer, the reason, and what it looked at. So one can ask it afterwards, and does not have to guess.

In this example you will:

- start two branches that do not install the calendar, and find a different reason in each;
- turn a trace into sentences;
- mend one unit file, and see the calendar arrive;
- see that the other branch still does not install it, and that this is right.

<div class="flow-player" id="why-flow"
     data-flow-renderer="generic"
     data-flow-scene="examples/scenes/why-not-installed.scene.jsonl"
     data-flow-label="Two branches say why they did not install a calendar">
<p>On the documentation site an animated diagram plays here. The figure below shows the same five steps.</p>
</div>

```mermaid
flowchart LR
  accTitle: Two hosts do not install a file, and each says why
  accDescr: Two branches of a seed library should hold a calendar, and neither installs it. Each host keeps a trace of its decisions. The north says that it does not trust the signer, and the trace of the south names a limit. When the unit file of the north is mended, it installs the calendar, and the south decides that one copy is enough.
  c_l[("library")]
  c_n(("north"))
  c_s(("south"))
  c_t[("trace")]
  c_l --x|"① ask the north (refused: provenance_rejected)"| c_n
  c_l --x|"② ask the south (refused: budget)"| c_s
  c_n -->|"③ read the trace"| c_t
  c_l -->|"④ mend the file"| c_n
  c_n -->|"⑤ one is enough"| c_s
```

[How to read the diagrams](reading-the-diagrams.md) explains the shapes and colours.

## Run it

You need a Rust toolchain (the repository pins it in `rust-toolchain.toml`) and permission to open loopback sockets. The first build takes a few minutes, because it includes a WebAssembly runtime. From the repository root:

```bash
cargo run -p mycelium-wasm-host --example why_not_installed
```

**You should see** a line for each of the five parts, with its number in front, and at the end `All assertions passed.`

<!-- output: examples::why_not_installed -->
```text
1. north did not install it: provenance_rejected
2. south did not install it: budget
3. in words: prov.presence_floor → refusal provenance_rejected …
4. with the right key in its file, north installs it
5. south still has none, and now for another reason: floor_met
All assertions passed.
```

## What this run shows, and what it does not

**What it asserts.** The run stops with an error unless each of these holds. The north gives the reason
`provenance_rejected`, the south gives `budget`, and neither holds the calendar. The sentences made from the trace name
the rule and the reason, and say what the rule is for. Some decisions in the trace looked at something that other nodes
had told the host, and the run finds that number above zero. With the right key the north installs the calendar. After
that the last decision of the south is `floor_met`, and the south still holds nothing.

**What is a stand-in.** All nodes run in one process. The keys are fixed test keys, and the calendar has three lines.

**What was in force.** Signatures are checked at the install. The nodes talk without TLS, and the traces are kept in
memory.

**What it does not exercise.**

- **Limitation:** a trace that lasts. The memory for it has a limit. When it is full, the newest decisions
  are counted and not kept. This
  program writes the trace down itself. `mycelium-stem --trace-dir` does it when the host is stopped
  ([the decision trace: what it guarantees, and what it does
  not](../features/rule-catalogue-and-decision-trace.md#what-it-guarantees-and-what-it-does-not)).
- **Limitation:** which key it was. The north says that it does not trust the signer, and the trace does not name the key
  ([the same page](../features/rule-catalogue-and-decision-trace.md#what-it-guarantees-and-what-it-does-not)).
- **Limitation:** proof. The trace is what a host says of itself. Nobody signs it, and whoever runs the host can change
  the file ([the same page](../features/rule-catalogue-and-decision-trace.md#what-it-guarantees-and-what-it-does-not)).
- **Limitation:** who was allowed to do what. That is a question for the audit trail, and this run does not look at it
  ([the audit trail](../features/audit-trail.md)).
- **Limitation:** a host that you cannot reach. Each host holds its own trace, and this run has all of them in one place
  ([the decision trace](../features/rule-catalogue-and-decision-trace.md)).

## Walkthrough

### ① Ask the north

<a class="flow-step" id="step-1" href="#why-flow" data-flow-step="1">▶ Show this step</a>

A host keeps a trace when somebody gives it a place to write to:

<!-- snippet: mycelium-wasm-host/examples/why_not_installed.rs#trace -->
```rust title="mycelium-wasm-host/examples/why_not_installed.rs"
let decisions = Arc::new(DecisionSink::default());
let mut opts = StemOptions::default();
opts.trace = Some(Arc::clone(&decisions));
```

The unit file is the same for both branches, apart from the key and the number of bytes:

<!-- snippet: mycelium-wasm-host/examples/why_not_installed.rs#unit -->
```rust title="mycelium-wasm-host/examples/why_not_installed.rs"
    let units = format!(
        r#"[hosts]
kinds = ["blob"]
trusted_publishers = ["pair:{key}"]
publisher_namespaces = {{ "pair:{key}" = ["seeds"] }}
install_budget_bytes = {budget}
placement_root = "{dir}"

[[presence]]
ns = "seeds"
name = "calendar"
min_providers = 1
"#,
        key = trusts.id(),
        dir = dir.display(),
    );
```

The north still trusts the key of a former publisher, and the south may install ten bytes:

<!-- snippet: mycelium-wasm-host/examples/why_not_installed.rs#branches -->
```rust title="mycelium-wasm-host/examples/why_not_installed.rs"
let north = branch(&desk, &dir.join("north"), &former_publisher, 1_000).await;
let south = branch(&desk, &dir.join("south"), &publisher, 10).await;
```

`decided` looks through the trace for a rule and a reason. Both are fixed words from
[the rule catalogue](../reference/rule-catalogue.md), so a program can ask for them:

<!-- snippet: mycelium-wasm-host/examples/why_not_installed.rs#north -->
```rust title="mycelium-wasm-host/examples/why_not_installed.rs"
until("the north branch gives its reason", || north.decided("prov.presence_floor", "provenance_rejected")).await;
```

### ② Ask the south

<a class="flow-step" id="step-2" href="#why-flow" data-flow-step="2">▶ Show this step</a>

The south trusts the right key and comes one step further, to the question whether the file fits:

<!-- snippet: mycelium-wasm-host/examples/why_not_installed.rs#south -->
```rust title="mycelium-wasm-host/examples/why_not_installed.rs"
until("the south branch gives its reason", || south.decided("prov.eligible", "budget")).await;
```

### ③ Read the trace

<a class="flow-step" id="step-3" href="#why-flow" data-flow-step="3">▶ Show this step</a>

A trace is written with one line of JSON for each decision:

<!-- snippet: mycelium-wasm-host/examples/why_not_installed.rs#write -->
```rust title="mycelium-wasm-host/examples/why_not_installed.rs"
let file = dir.join("decisions.jsonl");
std::fs::write(&file, north.decisions.to_jsonl()).unwrap();
```

`explain` makes sentences of it, and takes what each rule is for from the catalogue. The command `mycelium explain` does
the same with a file:

<!-- snippet: mycelium-wasm-host/examples/why_not_installed.rs#explain -->
```rust title="mycelium-wasm-host/examples/why_not_installed.rs"
let trace = std::fs::read_to_string(&file).unwrap();
let text = explain(&trace, Some(CATALOGUE), Some("seeds/calendar"));
assert!(text.contains("prov.presence_floor → refusal provenance_rejected"), "{text}");
assert!(text.contains("\n  prov.presence_floor — "), "the catalogue says what the rule is for: {text}");
```

A host counts the copies by what the other nodes have told it. Such a decision cannot be repeated later from the trace
alone, because nobody knows any more what the others had said. The explanation counts these decisions:

<!-- snippet: mycelium-wasm-host/examples/why_not_installed.rs#told -->
```rust title="mycelium-wasm-host/examples/why_not_installed.rs"
let counts = explain_json(&trace, None, Some("seeds/calendar"))["counts"].clone();
assert!(counts["unattributable"].as_u64().unwrap() > 0, "how many copies there are is what others have told it");
```

### ④ Mend the file

<a class="flow-step" id="step-4" href="#why-flow" data-flow-step="4">▶ Show this step</a>

The reason says what to change. With the publisher's key in its unit file, a new host for the north installs the
calendar:

<!-- snippet: mycelium-wasm-host/examples/why_not_installed.rs#mended -->
```rust title="mycelium-wasm-host/examples/why_not_installed.rs"
let north = branch(&desk, &dir.join("north-again"), &publisher, 1_000).await;
until("the north branch has installed it", || north.stem.hosted_count() == 1).await;
```

### ⑤ One is enough

<a class="flow-step" id="step-5" href="#why-flow" data-flow-step="5">▶ Show this step</a>

The south still has a limit of ten bytes, but that is not its reason any more. The branches want one copy between them,
and there is one. Not every host without the calendar needs mending:

<!-- snippet: mycelium-wasm-host/examples/why_not_installed.rs#enough -->
```rust title="mycelium-wasm-host/examples/why_not_installed.rs"
until("the south branch sees the copy", || south.decided("prov.presence_floor", "floor_met")).await;
let last = south.decisions.snapshot().into_iter().rev().find(|d| d.rule == "prov.presence_floor").unwrap();
assert_eq!(last.reason, "floor_met", "one copy was asked for, and there is one");
assert_eq!(south.stem.hosted_count(), 0);
```

## What to try next

- Give the south 1000 bytes as well. It installs the calendar, and the run stops after a minute of waiting for a reason
  that does not come.
- Write `min_providers = 2`. In step ⑤ the floor is not met by one copy, and the run stops there after a minute.
- Take out the last `remove_dir_all`, which deletes the folder, and print `dir`. Then read the trace with
  `cargo run --bin mycelium -- explain <folder>/decisions.jsonl`.

## Where this matters

- [Security](../secure/README.md): [whose code a host may install](../secure/installing-code-safely.md), and what it says when it does not.
- [Audit](../audit/README.md): every automatic decision has a rule and a reason that somebody can look up.
- [Operations](../operate/README.md): when nothing happens, ask the host before you change something.
- Go deeper: [rules and the decision trace](../features/rule-catalogue-and-decision-trace.md) and
  [the rule catalogue](../reference/rule-catalogue.md).
- Before: [Install a file, and keep its set-up on a short lead](repair-manuals.md).

## Tested by

- The CI job **WASM host (WS-E M12)** runs this example on every change (✓), and fails when an assertion does.
- The diagram's names are checked against the code (`scripts/check-scene-names.py`), and the code on this page is a
  copy that is compared with the example (`scripts/sync-snippets.py`).
