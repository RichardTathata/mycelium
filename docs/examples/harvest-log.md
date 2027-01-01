---
source: examples/harvest_log.rs
scene: docs/examples/scenes/harvest-log.scene.jsonl
chapter: 2
themes: [develop, operate]
capabilities: [KV7, KV8, KV9]
patterns: [P1]
ci: "✓"
---

# Keep one log that everybody writes into

## In brief

The allotments of Riverside write down what they pick: twelve kilos of potatoes in the north, three of beans in the
south. The pantry wants to read it all, in an order that everybody agrees on, and as it happens. There is no machine
that keeps the book. Every node has a copy, and each may add to it.

After a while the book needs some care. Somebody wants to note down more than before, and the old entries should still
be readable. And the oldest can go.

In this example you will:

- let two plots write into one log, and read it in the same order everywhere;
- follow the log, and pass on a place in it from one reader to the next;
- change the form of an entry, and read old entries in the new form;
- see from any node that a plot is missing, and drop old entries.

<div class="flow-player" id="harvest-flow"
     data-flow-renderer="generic"
     data-flow-scene="examples/scenes/harvest-log.scene.jsonl"
     data-flow-label="Plots write into one log and a pantry reads it">
<p>On the documentation site an animated diagram plays here. The figure below shows the same six steps.</p>
</div>

```mermaid
flowchart LR
  accTitle: Everybody writes into one log, and everybody reads the same one
  accDescr: Two plots write down what they pick. Every node reads the entries in the same order. One reader follows the log, and a group of readers passes its place on. Later the form of an entry changes, a missing plot is noticed, and old entries are dropped.
  c_n(("north"))
  c_s(("south"))
  c_l[("harvest log")]
  c_p(("pantry"))
  c_n -->|"① write it down"| c_l
  c_s -->|"① write it down"| c_l
  c_s -->|"② follow it: put in"| c_l
  c_l -->|"② follow it: take out"| c_p
  c_l -->|"③ take turns: take out"| c_p
  c_s -->|"③ take turns: put in"| c_l
  c_l -->|"③ take turns: take out"| c_n
  c_n -->|"④ a new form: gossip"| c_p
  c_l -->|"④ a new form: take out"| c_p
  c_p -->|"⑤ who is missing"| c_n
  c_p -->|"⑥ clear out"| c_l
```

[How to read the diagrams](reading-the-diagrams.md) explains the shapes and colours.

## Run it

You need a Rust toolchain (the repository pins it in `rust-toolchain.toml`) and permission to open loopback sockets. From the repository root:

```bash
cargo run --example harvest_log
```

**You should see** a line for each of the six parts, with its number in front, and at the end `All assertions passed.`

## What this run shows, and what it does not

**What it asserts.** The run stops with an error unless each of these holds. All three nodes read the same entries in the
same order. Somebody who follows the log gets a new entry, and none of those before it. One reader of a group takes four
entries, and the next one, on another node, gets the fifth and no other. Five old entries can be read in the new form,
and their weights add up to 48. An entry in a form that no rule speaks of gives an error, and a node that knows a
published form refuses another under its name. When a plot stops, another node sees that one is missing. After clearing out, two entries are left on both
nodes that still run.

**What is a stand-in.** The three nodes run in one process, each with its own port. The harvests are written in the
program.

**What was in force.** No TLS, and nothing on disk: the log is gone when the last node stops.

**What it does not exercise.**

- **Limitation:** an entry that arrives late. A group does not go back: an entry that sorts before its place, and
  reaches the node after the group has passed there, is never read by the group. Somebody who follows the log alone does
  get it ([what is proven: a log group and a late entry](../operations/what-is-proven.md#log-group-skips-a-late-row)).
- **Limitation:** two readers of one group at the same moment. In a program like this one both get the same entries:
  nothing makes them take turns, and here one stops before the other starts
  ([the log: what it guarantees, and what it does not](../features/log-overlay.md#what-it-guarantees-and-what-it-does-not)).
- **Limitation:** two forms under one name, published on two nodes at the same moment. Both may be accepted, and one of
  them wins. So let one place publish them ([logs and schemas](../develop/logs-and-schemas.md)).
- **Limitation:** an old entry that arrives after the clearing out. `compact_log` drops what the node holds at that
  moment, and what comes later stays ([logs and schemas](../develop/logs-and-schemas.md)).
- **Limitation:** who wrote an entry. Entries are not signed, and any member of the fleet can add, change or delete one
  ([the same page](../features/log-overlay.md#what-it-guarantees-and-what-it-does-not)).
- **Limitation:** work that exactly one of many should do. A log is for reading; a queue is for that
  ([the tuple space](../features/tuple-space.md)).

## Walkthrough

### ① Write it down

<a class="flow-step" id="step-1" href="#harvest-flow" data-flow-step="1">▶ Show this step</a>

`append` adds an entry to the log named in `LOG`. It needs no answer from the other nodes.

<!-- snippet: examples/harvest_log.rs#append -->
```rust title="examples/harvest_log.rs"
north.kv().append(LOG, picked("potatoes", "12"));
south.kv().append(LOG, picked("beans", "3"));
north.kv().append(LOG, picked("leeks", "5"));
```

Each entry has a time stamp and the name of the node that wrote it. All nodes sort by these two, so all read the same
order:

<!-- snippet: examples/harvest_log.rs#one-order -->
```rust title="examples/harvest_log.rs"
let order = crops(&pantry);
assert_eq!(crops(&north), order, "the plot in the north reads the same order");
assert_eq!(crops(&south), order, "and so does the plot in the south");
```

### ② Follow it

<a class="flow-step" id="step-2" href="#harvest-flow" data-flow-step="2">▶ Show this step</a>

`subscribe_log` sends each entry from a given time stamp on. Here that is just after the last one, so only new ones come.

<!-- snippet: examples/harvest_log.rs#follow -->
```rust title="examples/harvest_log.rs"
let from = pantry.kv().scan_log(LOG, 0, u64::MAX).last().unwrap().hlc + 1;
let mut live = pantry.kv().subscribe_log(LOG, from);
south.kv().append(LOG, picked("plums", "8"));
assert_eq!(crop(&next(&mut live).await), "plums", "the new entry, and none of the earlier ones");
```

### ③ Take turns

<a class="flow-step" id="step-3" href="#harvest-flow" data-flow-step="3">▶ Show this step</a>

A group has a name and one place in the log. The place moves on with each entry that is handed over.

<!-- snippet: examples/harvest_log.rs#first-reader -->
```rust title="examples/harvest_log.rs"
let mut reader = pantry.kv().subscribe_log_group(LOG, GROUP).await;
for expected in &order {
    assert_eq!(&crop(&next(&mut reader).await), expected);
}
drop(reader);
```

The place is an entry as well, so other nodes know it. When the first reader has stopped and the place has arrived in the
north, somebody there can go on:

<!-- snippet: examples/harvest_log.rs#second-reader -->
```rust title="examples/harvest_log.rs"
let mut reader = north.kv().subscribe_log_group(LOG, GROUP).await;
let entry = next(&mut reader).await;
assert_eq!(crop(&entry), "apples", "the second reader goes on, and does not begin again");
assert!(entry.hlc > last);
```

### ④ A new form

<a class="flow-step" id="step-4" href="#harvest-flow" data-flow-step="4">▶ Show this step</a>

Each form has a name with a version in it. A node that knows a form refuses another one under the same name:

<!-- snippet: examples/harvest_log.rs#publish -->
```rust title="examples/harvest_log.rs"
let schemas = north.schemas();
let old = br#"{"type":"object","required":["what","kg"]}"#;
let new = br#"{"type":"object","required":["crop","kg","plot"]}"#;
assert!(matches!(schemas.publish_schema(V1, old).await, Ok(SchemaPublishResult::Published)));
assert!(matches!(schemas.publish_schema(V2, new).await, Ok(SchemaPublishResult::Published)));
assert!(matches!(schemas.publish_schema(V1, new).await, Ok(SchemaPublishResult::Conflict { .. })), "v1 stays what it was");
```

The step from one version to the next is a list of small rules. They are data, and no program is sent around:

<!-- snippet: examples/harvest_log.rs#rules -->
```rust title="examples/harvest_log.rs"
let published = north.publish_migration(&SchemaMigration {
    from: V1.into(),
    to: V2.into(),
    rules: vec![
        MigrationRule::Rename { from: "what".into(), to: "crop".into() },
        MigrationRule::Coerce { path: "kg".into(), to_type: "number".into() },
        MigrationRule::Default { path: "plot".into(), value: json!("not noted") },
    ],
});
assert!(published);
```

A reader asks for an entry in the form it knows. The entry in the log stays as it is.

<!-- snippet: examples/harvest_log.rs#migrate -->
```rust title="examples/harvest_log.rs"
let mut kg = HashMap::new();
for e in pantry.kv().scan_log(LOG, 0, u64::MAX) {
    let harvest = pantry.migrate_payload(V1, V2, &e.value).expect("there is a rule for this step");
    assert_eq!(harvest["plot"], "not noted");
    kg.insert(harvest["crop"].as_str().unwrap().to_string(), harvest["kg"].as_u64().expect("the weight is a number now"));
}
```

Without a rule there is no answer, and the library does not guess:

<!-- snippet: examples/harvest_log.rs#no-rule -->
```rust title="examples/harvest_log.rs"
let no_rule = pantry.migrate_payload("riverside/harvest/v0", V2, &picked("kale", "1"));
assert!(matches!(no_rule, Err(MigrationError::NoMigrationPath { .. })), "an error, and not a guess");
```

### ⑤ Who is missing

<a class="flow-step" id="step-5" href="#harvest-flow" data-flow-step="5">▶ Show this step</a>

A plan says how many of each kind there should be. It is kept with everything else, and every node can read it.

<!-- snippet: examples/harvest_log.rs#manifest -->
```rust title="examples/harvest_log.rs"
let plan = br#"
    [mesh]
    name = "riverside-allotments"
    version = "1.0.0"
    [[group]]
    name = "plots"
    min_agents = 2
    [[group.capability]]
    ns = "allotment"
    name = "plot"
"#;
assert!(pantry.kv().set(manifest_keys::CURRENT, plan.to_vec()));
```

Any node can compare the plan with what it sees. The plan starts nothing and repairs nothing.

<!-- snippet: examples/harvest_log.rs#compare -->
```rust title="examples/harvest_log.rs"
let missing = |at: &GossipAgent| {
    let plan = MeshManifest::from_toml_bytes(&at.kv().get(manifest_keys::CURRENT)?)?;
    Some(plan.check_status(at).total_deficit())
};
until("both plots seen from the north", || missing(&north) == Some(0)).await;
south.shutdown_with_timeout(Duration::from_secs(5)).await;
until("one plot missing, seen from the north", || missing(&north) == Some(1)).await;
```

### ⑥ Clear out

<a class="flow-step" id="step-6" href="#harvest-flow" data-flow-step="6">▶ Show this step</a>

`compact_log` drops the entries before a time stamp. Whoever has not read them by then will not.

<!-- snippet: examples/harvest_log.rs#compact -->
```rust title="examples/harvest_log.rs"
let keep_from = pantry.kv().scan_log(LOG, 0, u64::MAX)[3].hlc;
pantry.kv().compact_log(LOG, keep_from);
until("two entries left on both nodes", || crops(&pantry).len() == 2 && crops(&north) == crops(&pantry)).await;
```

## What to try next

- Take out the rule that turns the weight into a number. The run stops where it reads the weight as one.
- Let the second reader name another group in place of `GROUP`. It has no place in the log yet, so it begins with the
  first entry, and the run stops where it expects apples.

## Where this matters

- [Developer](../develop/README.md): keep a record that many write and many read, without a server for it.
- [Operations](../operate/README.md): see from any node what should be there and is not.
- Go deeper: [the log](../features/log-overlay.md) and [logs and schemas](../develop/logs-and-schemas.md).

## Tested by

- The CI job **Test (core, binaries, integration, examples)** runs this example on every change (✓), and fails when an
  assertion does.
- The diagram's names are checked against the code (`scripts/check-scene-names.py`), and the code on this page is a
  copy that is compared with the example (`scripts/sync-snippets.py`).
