---
theme: develop
---

# Keep a log, and change its format later

```mermaid
flowchart LR
  accTitle: Two gardens append to one log, and a new reader understands old entries
  accDescr: The north and the south garden append entries to one log, which every node orders the same way. A reader that knows version two asks for the registered step from version one to version two and reads the old entries too.
  N(("north garden")) -->|"append, v1"| L[("garden/harvest")]
  S(("south garden")) -->|"append, v2"| L
  L -->|"v1 entry"| M{{"step v1 to v2"}}
  M --> R(("reader of v2"))
  L -->|"v2 entry"| R
```

## What it is

A log is a list that nodes append to. It is kept in [the shared state](sharing-state.md), so every node has all of it.
Every node puts the entries in the same order: by the clock of the node that wrote them, then by the name of that node.

A schema says what an entry, a request or an answer looks like. Schemas and the steps from one version to the next are
kept in the shared state too, so a node can look up a format it has not seen before.

## Why it matters

The allotments in Riverside note what they harvest. If all of them wrote one key, the last one would win and the rest
would be lost. In a log every entry stays. Two years later somebody renames `crop` to `plant`. The old entries are still
there, and half of the nodes still run the old program. Without a registered step, a new reader fails on an old entry or,
worse, reads it wrongly.

## When to use it, and when not

- **Use a log** for a history that many write and many read: harvests, decisions, the steps of a job.
- **Not** to hand each item to one of many workers. Use [a queue or a board](README.md#which-way-to-share-work).
- **Not** without a plan to shorten it. Each entry stays in the memory of every node until you compact the log.
- **Use a schema** as soon as two programs that are not released together read the same data.

## How

### Append and read

<!-- snippet: tests/develop_pages.rs#log -->
```rust title="tests/develop_pages.rs"
let kv = agent.kv();
let first = kv.append("garden/harvest", "3 kg beans");
kv.append("garden/harvest", "5 kg potatoes");

// Read what is there now, in order. The two bounds are stamps: from this one, up to but not with that one.
let all = kv.scan_log("garden/harvest", 0, u64::MAX);
assert_eq!(all.len(), 2);
assert_eq!(all[0].hlc, first);

// Or follow it: first what is there, then each new entry as it reaches this node.
let mut live = kv.subscribe_log("garden/harvest", 0);
assert_eq!(&live.recv().await.expect("open").value[..], b"3 kg beans");
assert_eq!(&live.recv().await.expect("open").value[..], b"5 kg potatoes");
kv.append("garden/harvest", "1 kg garlic");
assert_eq!(&live.recv().await.expect("open").value[..], b"1 kg garlic");

// Drop the entries before a stamp, on every node. Nothing else removes them.
kv.compact_log("garden/harvest", all[1].hlc);
assert_eq!(kv.scan_log("garden/harvest", 0, u64::MAX).len(), 2);
```

`scan_log` reads a range once. `subscribe_log` gives you every entry from a stamp on, each one once. An entry from a node
that was cut off can arrive late, with a lower stamp than one you already have; you still get it, when it arrives.

To continue after a restart, begin again at the highest stamp you handled. You see the entries with that stamp again. An
entry with a lower stamp that arrived while you were away is not among them: read that stretch with `scan_log`, and skip
what you know.

### Share the reading

With `subscribe_log_group` the members of a named group read a log together, one of them at a time. The group remembers
its place, so another member goes on when the first one stops. Entries do not go to whoever is free.

Two rules keep you safe:

- Make the handling bear a repeat. Inside one program the turn is taken without asking the others, so two nodes can be
  active for a short time. Through [the HTTP gateway](../features/log-overlay.md#what-it-guarantees-and-what-it-does-not) the
  turn is agreed, and after it changes hands an entry may still come again. A client that vanishes without closing its
  connection can keep the turn for about 15 minutes, and what is sent to it in that time is lost to the group.
- The place moves on when an entry is handed to you, not when you are done. Entries that wait in your channel when you
  drop it are lost to the group.

### Publish a schema

Give it an id with a version at the end, such as `garden/harvest/v1`. An id keeps its meaning for ever. A change that
breaks a reader gets a new version.

<!-- snippet: tests/develop_pages.rs#publish-schema -->
```rust title="tests/develop_pages.rs"
let schemas = agent.schemas();
let v1 = br#"{"type": "object", "required": ["crop", "kg"]}"#;
assert_eq!(schemas.publish_schema("garden/harvest/v1", v1).await?, SchemaPublishResult::Published);
assert_eq!(schemas.publish_schema("garden/harvest/v1", v1).await?, SchemaPublishResult::Unchanged);

// Other content under the same id is not written. Publish it as v2 instead.
let other = br#"{"type": "object", "required": ["crop", "grams"]}"#;
match schemas.publish_schema("garden/harvest/v1", other).await? {
    SchemaPublishResult::Conflict { existing } => assert_eq!(&existing[..], &v1[..]),
    result => panic!("expected a conflict, got {result:?}"),
}
```

Keep the schemas as files beside your code, and publish the directory from one place, such as your build. Let the build
fail on a conflict:

<!-- snippet: tests/develop_pages.rs#seed-schemas -->
```rust title="tests/develop_pages.rs"
// `garden/harvest/v1.json` in the directory becomes the id `garden/harvest/v1`.
let mut refused = Vec::new();
for (id, result) in agent.schemas().seed_schemas_from_dir(&dir).await {
    match result {
        Ok(SchemaPublishResult::Published | SchemaPublishResult::Unchanged) => {}
        Ok(other) => refused.push(format!("{id}: {other:?}")),   // a conflict: give it a new version
        Err(e) => refused.push(format!("{id}: {e}")),
    }
}
assert!(refused.is_empty(), "{refused:?}");
```

`force_publish_schema` overwrites without asking. It is for a fleet on your own desk.

### Say which version a service speaks

<!-- snippet: tests/develop_pages.rs#use-schema -->
```rust title="tests/develop_pages.rs"
let _reg = agent.capabilities().advertise_capability(
    Capability::new("garden", "weigh").with_schema_id("garden/harvest/v1"),
    Duration::from_secs(30),
);
let v1_only = CapFilter::new("garden", "weigh").with_schema("garden/harvest/v1");
let v2_only = CapFilter::new("garden", "weigh").with_schema("garden/harvest/v2");
```

A filter with a schema finds only providers that name exactly this id. Providers without a schema are left out. While you
move from v1 to v2, run providers of both; let the callers change their filter; then stop the old ones.

`with_input_schema` and `with_output_schema` put the text of the schema into the offer itself, so that a caller needs no
second look-up. `mycelium wire-check <units> --schemas <dir>` compares the versions in your unit files before you start
anything ([wire-check](../features/unit-files-and-wire-check.md)).

### Read an older version

Some changes need nothing. A JSON reader that ignores fields it does not know, and has a default for fields that are
missing, can take entries from both sides of a change that only adds an optional field.

A renamed field or another type needs a step:

<!-- snippet: tests/develop_pages.rs#migrate -->
```rust title="tests/develop_pages.rs"
use mycelium::schema_evolution::{MigrationError, MigrationRule, SchemaMigration};

// One node publishes the step from v1 to v2. It is data, not code, and it spreads like any other key.
let _ = agent.publish_migration(&SchemaMigration {
    from: "garden/harvest/v1".into(),
    to: "garden/harvest/v2".into(),
    rules: vec![
        MigrationRule::Rename { from: "crop".into(), to: "plant".into() },
        MigrationRule::Default { path: "bed".into(), value: serde_json::json!("unknown") },
    ],
});

// A reader that wants v2 asks for the move, before it parses.
let old = br#"{"crop": "beans", "kg": 3}"#;
let new = agent.migrate_payload("garden/harvest/v1", "garden/harvest/v2", old)?;
assert_eq!(new, serde_json::json!({"plant": "beans", "kg": 3, "bed": "unknown"}));

// With no registered way from one to the other there is an error, and never a guess.
let none = agent.migrate_payload("garden/harvest/v1", "garden/harvest/v9", old);
assert!(matches!(none, Err(MigrationError::NoMigrationPath { .. })));
```

Steps are joined: with v1 to v2 and v2 to v3 registered, you can ask for v1 to v3. There are four rules.

| Rule | What it does | When it cannot |
|---|---|---|
| `Rename` | moves a value to another name | the new name is taken: error, and nothing is lost |
| `Default` | fills a field that is missing | the place cannot hold a field: error |
| `Drop` | removes a field | the field is not there: nothing happens |
| `Coerce` | turns text, number and true/false into each other | it does not fit: the value stays as it was |

If one rule fails, you get an error and no half-changed data. Each such failure counts up
[`schema_mismatch`](../operate/diagnosing.md#schema-mismatch) on the node.

## Limitations

- **Limitation:** a group that reads a log does not get an entry that arrives after its place has passed it. A single
  reader does ([what is proven: a late entry](../operations/what-is-proven.md#log-group-skips-a-late-row)).
- **Limitation:** an entry is not signed. Every member can add one or delete one, and can write any name into it
  ([log overlay](../features/log-overlay.md#what-it-guarantees-and-what-it-does-not)).
- **Limitation:** nothing limits the length of a log
  ([log overlay](../features/log-overlay.md#what-it-guarantees-and-what-it-does-not)).
- **Limitation:** two nodes that publish different schemas under one id at the same moment may both be told
  `Published`. One of the two stays. Publish from one place
  ([`SchemaPublishResult`](../../mycelium-core/src/schema_handle.rs)).
- **Limitation:** publishing a schema checks that it is a JSON object, and no more. The library does not check your
  entries or requests against it ([`SchemaHandle`](../../mycelium-core/src/schema_handle.rs)).
- **Limitation:** schemas live as long as the shared state does. If the whole fleet stops and no node
  [keeps its state on disk](../features/persistence.md), publish them again.

## Examples that show this

- [Keep one log that everybody writes into](../examples/harvest-log.md): one order for everybody, readers that take
  turns, an entry in a new form, and old entries dropped.
- [Six food pickups](../examples/redistribution-cn.md#step-2): the offers for one pickup are a log, and
  [step 7](../examples/redistribution-cn.md#step-7) appends a false one.
- [`tests/develop_pages.rs`](../../tests/develop_pages.rs): the code on this page, as tests you can run with
  `cargo test --test develop_pages`.

## Reference

- [Log overlay](../features/log-overlay.md): the feature, its HTTP routes and the calls of the Python and TypeScript
  SDKs.
- [`KvHandle`](../../mycelium-core/src/kv_handle.rs), [`SchemaHandle`](../../mycelium-core/src/schema_handle.rs) and
  [`schema_evolution`](../../src/schema_evolution.rs): every call.
- [Unit files and wire-check](../features/unit-files-and-wire-check.md).
