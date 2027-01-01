---
theme: audit
---

# Show which rule decided, and on what

```mermaid
flowchart LR
  accTitle: Two records of a decision
  accDescr: A rule of yours decides a call. Under the profile Strict, the decision is written to the node's own disk before the work starts. A short entry with its hash goes into the log that all nodes hold. What the node decides by itself, such as whether to install a component, goes into a separate trace that may lose entries.
  C["a call"] --> R{"your rule"}
  R -->|"written first"| J["evidence journal<br/>on this node's disk"]
  J -->|"who, what, and its hash"| L["audit log,<br/>at every node"]
  R -->|"then"| W["the work"]
  N["the node's own choices"] -->|"as far as there is room"| T["decision trace"]
```

## What it is

A node keeps two kinds of record about decisions, and they are good for different questions.

| | The evidence journal | The decision trace |
|---|---|---|
| Holds | what **your rule** said to a call: who, what, on which version of the rule, and what became of it | what **the node itself** chose: to install, to take a job, to turn a signal away |
| Can entries be missing? | not of a call that was let through, under the profile `Strict` | yes, when its memory is full. It counts them |
| Use it | as evidence | to understand |

## Why it matters

The co-op's kitchen let an order of three hundred portions pass on a Friday. On Monday somebody asks: was there a rule, was it
the right version, and did it see the number? A log line "order accepted" answers none of these. The journal holds the answer,
and it was on the disk before the first pot was filled.

## When to use it, and when not

- **Use the journal** wherever a rule decides calls. A node with a rule and no journal enforces and keeps nothing. It warns
  of that in its own log.
- **Use the trace** to find out [why a node did something, or did not](../operate/diagnosing.md).
- **Never use the trace as evidence.** Nobody signs it, and it may have gaps.

## How

### Keep the journal

The journal is a file of its own on each node that decides. With an [`[authority]`](../reference/configuration.md#authority) table in
the node's file it is there. A program that brings its own rule opens one with `EvidenceJournal::open` and gives it to the node
before the start.

What happens when the disk refuses is your choice, and you make it when you open the file:

| Profile | If the decision cannot be written |
|---|---|
| `Strict` | the call is refused. Nothing runs without its record |
| `Lenient` | the call runs, and the audit log says that its record is missing |

Both production profiles of a node ask for `Strict`. A disk that is merely slow is waited for, five seconds as it comes
([`evidence_ack_timeout_ms`](../reference/configuration.md#evidence_ack_timeout_ms)). **So let callers wait longer than that,** fifteen
seconds for example, or they give up before they hear the reason.

Also tell the node which version of the rules you meant to deploy, with `set_deployed_policy_revision`. Otherwise nobody notices that
a gateway still runs last month's.

### Read what it says

Each record names the one who asked, the operation, the resource, the version of the rule, and the decision. There are three:

| Decision | Meaning | Look at |
|---|---|---|
| `permit` | the rule allows it | |
| `deny` | the rule forbids it | the rule |
| `indeterminate` | the rule could not tell, for example because a number was missing. It is refused like a `deny` | the request |

A second record says what became of the work: `completed`, `failed`, `unknown`. **`unknown` is not "failed".** It says that this
node did not see the end.

A record names the door that decided, in `enforcement_point`. It says nothing of ways that do not lead past this door. **No record is
no all-clear.**

After an `indeterminate`, the record also says what was missing: a number in the request, for example, or that the right behind the call
had been taken back.

### Find one record again

The node's audit log has a short entry for each decision: who asked, what was decided, by which version of the rule, and the hash of
the full record. What the call was about is not in it, because that log goes to every node. With the hash you get the full record
from the node that wrote it:

```bash
curl -H "Authorization: Bearer $TOKEN" "http://127.0.0.1:8300/gateway/records/evidence/$HASH"      # needs the right audit:read
```

Check it yourself: decode `record_b64`, take its SHA-256, and compare. The answer also says where the log of the node points to this
record, and whether that place stands.

If it is not there, the answer says what the node can rule out: never written, or perhaps lost. It does not guess.

### Know what can be missing

Refusals do not wait for the disk, so that nobody can stop the others by asking for what is forbidden. Some can therefore be
missing:

- more than 600 refusals of one caller in a minute at a gateway ([`evidence_refusals_per_minute`](../reference/configuration.md)), or more than 32
  that wait for the disk at once. They are counted in `evidence_refusals_not_recorded` on `/stats`. Whose they were is in
  `GET /gateway/audit`, for a day after the last one, or until the node restarts;
- up to 32 refusals that were answered just before a crash, or before a stop that ran out of time. Nothing shows those.

Read those numbers beside every export.

### Ask the node about its own choices

The trace is off until you give it a place. A stem takes `--trace-dir`, a program hands over a `DecisionSink`. Then:

<!-- snippet: mycelium-wasm-host/examples/why_not_installed.rs#explain -->
```rust title="mycelium-wasm-host/examples/why_not_installed.rs"
let trace = std::fs::read_to_string(&file).unwrap();
let text = explain(&trace, Some(CATALOGUE), Some("seeds/calendar"));
assert!(text.contains("prov.presence_floor → refusal provenance_rejected"), "{text}");
assert!(text.contains("\n  prov.presence_floor — "), "the catalogue says what the rule is for: {text}");
```

On the command line, `mycelium explain decisions.jsonl` does the same. Each line names a rule of
[the catalogue](../reference/rule-catalogue.md) and a fixed word for the reason, so a program can read it too.
[An example asks two depots why they did not install something](../examples/why-not-installed.md).

## Limitations

- **Limitation:** the journal is on one disk. If that is lost, the audit log still shows who asked and what was
  decided, and not on what ([the evidence journal](../features/evidence-journal.md)).
- **Limitation:** a check at the gateway does not see calls that go round it. Check where the work is done as well
  ([provider enforcement](../features/provider-enforcement.md)).
- **Limitation:** the journal is never shortened, and a flood of permitted calls fills the disk
  ([the evidence journal](../features/evidence-journal.md)).
- **Limitation:** do not rotate the file under a running node. If it is moved, the node refuses every decision until it is started
  again. If it is shortened in place, the node does not notice, and the records are gone
  ([the evidence journal](../features/evidence-journal.md)).

## Examples that show this

- [Two doors](../examples/two-doors.md): one rule at two doors, with all three decisions.
- [Why a depot did not install something](../examples/why-not-installed.md): the trace, read step by step.

## Reference

- [The evidence journal](../features/evidence-journal.md), [the decision trace](../features/rule-catalogue-and-decision-trace.md),
  [all rules](../reference/rule-catalogue.md).
- [One run across several nodes](one-run-across-nodes.md).
