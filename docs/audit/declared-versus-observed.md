---
theme: audit
---

# Compare what was declared with what is there

```mermaid
flowchart LR
  accTitle: Two lists and their difference
  accDescr: The unit files say what should be there. A running node says what it sees. A comparison names what is missing and what nobody declared. Both lists are from one moment and from one point of view.
  F["the unit files:<br/>what should be there"] --> C{"compare"}
  O["what one node sees now"] --> C
  C --> M["declared, and not seen"]
  C --> U["seen, and not declared"]
  C --> E["both"]
```

## What it is

[Unit files](../operate/declaring-a-fleet.md) say what each program offers and needs. A running fleet says what is offered right now. This page
lays the two side by side. The result is a list with three parts: what fits, what is missing, and what is there although nobody declared it.

## Why it matters

The plan of the bike-sharing co-op has three depots. Two answer. Nobody noticed, since the two did the work of the third. And in the other
direction: something offers `bikes/helpline` that is in no file. Perhaps a test that somebody forgot, perhaps not.

## When to use it, and when not

- **Use it** as a regular check, and before you sign a statement about what runs.
- **Not** as the alarm for an outage. For that, watch the nodes themselves ([watching the fleet](../operate/watching-the-fleet.md)).
- **Not** to check that the plan fits together. `mycelium wire-check` does that from the files alone, before anything runs.

## How

### Get the first list

```bash
mycelium wire-check units --format json > declared.json
```

The form of this file is [described by a schema](../reference/declaration.schema.json). Check against it before you compare, so that a changed
form does not look like a missing depot.

### Get the second list

Ask a node, and write down **which one you asked and when**. In a program it is a question for everything of a kind:

<!-- snippet: examples/bike_depots.rs#compare -->
```rust title="examples/bike_depots.rs"
until("the office no longer sees it", || !seen(&office).contains(&first)).await;
let missing: Vec<String> = names.difference(&seen(&office)).cloned().collect();
assert_eq!(missing, std::slice::from_ref(&first), "declared, and not there");
```

Over the gateway, `GET /gateway/capability/resolve?ns=bikes&name=depot` gives the same list.

### Match them

An offer names the node it comes from, and a unit file names a unit. **Which node runs which unit is for you to know:** the library does not.
Keep that list with your deployment, and have it reviewed like the unit files. Without it you can compare numbers, and not names.

| You find | First look at |
|---|---|
| declared, and not seen | the node you asked: does it see the others at all? Then the program |
| seen, and not declared | the node that offers it, and who started it |
| more than declared | whether the file states a number that should be there at least. Then more is fine |
| fewer than the file's floor | the host that should have started one, and [its reason](decisions-and-evidence.md#ask-the-node-about-its-own-choices) |

### Try it

An example writes both lists, and a second one compares them. Give it a directory that does not exist yet:

```bash
cargo run -p mycelium-wasm-host --example first_stem_fleet -- /tmp/riverside-snapshot
cargo run --example compare_stem_observations -- /tmp/riverside-snapshot
```

It ends with `schema valid; matched=2, missing=0, unexpected=0, excess=0`. Now take one line out of `observed.json`, or give a unit another name,
and run the second command again. Nothing in the fleet changes by this: you change what was written down, and see how the comparison tells you.

### Say what it shows

One node, at one moment. So write the sentence like this: "at 14:05, as seen from the office, two of three depots offered themselves". The
comparison does not show that an offer **works**, for which you have to call it. Nor does it show that the one who offers **may**. That is
[what the nodes enforce](what-a-node-enforces.md).

If one is missing, ask a second node before you write "down". A node that is cut off sees nobody, and everything looks missing from there.

An offer also stays visible for a while after its node has crashed. How long depends on `ttl_secs` in the unit file
([presence](../features/presence-bands.md)).

## Limitations

- **Limitation:** there is no command that does the comparison. The two lists are there, and the rule of what counts as a difference is yours
  ([unit files and wire-check](../features/unit-files-and-wire-check.md)).
- **Limitation:** any member can offer anything, unless you say who may offer what ([roles](../operations/rbac.md)).
- **Limitation:** the lists say nothing about what happened between two checks. Your monitoring does
  ([watching the fleet](../operate/watching-the-fleet.md)).

## Examples that show this

- [Three bike depots](../examples/bike-depots.md): three files, three depots, one of them stops, and the comparison names it.
- [The index](../../examples/README.md#the-capability-matrix): `first_stem_fleet` and `compare_stem_observations`, the two [above](#try-it).

## Reference

- [Unit files and wire-check](../features/unit-files-and-wire-check.md), [all their keys](../reference/unit-file.md).
- [The form of the exported declaration](../reference/cli-json.md).
- [The life of an offer](../operate/capability-lifecycle.md).
