---
theme: audit
---

# Follow one run through several nodes

```mermaid
flowchart LR
  accTitle: One id and one parent lead from record to record
  accDescr: A caller puts an id for the whole run into its request. The gateway writes it into its decision, and sends the hash of that decision along as the parent. The node that does the work writes both into its own record. A reader with both files puts the chain together.
  A["caller<br/>run-1"] -->|"run-1"| G{{"gateway"}}
  G -->|"run-1, and the hash<br/>of its decision"| P(("the node<br/>that works"))
  G --> F1[("its journal")]
  P --> F2[("its journal")]
  F1 --> R["mycelium explain"]
  F2 --> R
```

## What it is

A piece of work often needs several calls on several nodes, and each node writes down only its own part. Two fields tie the parts
together. `correlation` is a name that you choose for the whole run. `parent` is the hash of the record that this work rests on. A
reader puts the chain together from the files, and says where a link is missing.

## Why it matters

An order for thirty portions came in through the gateway, was checked at the kitchen, and was booked at the store. Three nodes, three
files, and three times "permitted". Whether these were three parts of one order or three orders, nobody can tell from the times
alone. Clocks differ, and two orders can come in the same second.

## When to use it, and when not

- **Use it** when an agent works in several steps and you will want to read them as one.
- **Use it** when a call acts on an earlier decision, so that the record says on which.
- **Not** without an [evidence journal](decisions-and-evidence.md): the hash that `parent` names is that of a record in one.
- **Not** to order things by time across nodes.

## How

### Give the run a name

Put the fields into the request, under `_meta` of its parameters:

```json
{"jsonrpc": "2.0", "id": 1, "method": "tools/call",
 "params": {"name": "kitchen.order", "arguments": {"portions": 30},
            "_meta": {"correlation": "run-1"}}}
```

A name has at most 128 bytes, and no `/` and no space in it. Choose one that means nothing to others, since it goes wherever the
records go. **Do not put a person's name in it.**

A field that is malformed is refused, and never corrected. A field in a header or anywhere else is not read, and is counted in
`causal_fields_misplaced` on `/stats`. Only what stands in the request itself is covered by its signature.

You do not have to pass on the parent at the gateway: for an MCP call it sends the hash of its own decision along by itself.

With the SDKs, the calls that start work take `correlation` and `parent` as options.

### Read one run

Copy the journals of the nodes to one place, and name them all:

```bash
mycelium explain --correlation run-1 gateway/evidence.log kitchen/evidence.log
```

Each line says how it got there:

| Mark | Meaning |
|---|---|
| `captured` | the record carries the name itself |
| `reconstructed` | it does not, but it belongs to the same attempt of the same operation as one that does |
| `unattributable` | nothing in it says where it belongs |

### Find everything that rests on one record

One decision turns out to be wrong. What was done because of it?

```bash
mycelium explain --closure 9f86d081 gateway/evidence.log kitchen/evidence.log store/evidence.log --fleet 3
```

Give the hash, or its first eight characters or more. You get every record that names it as its parent, and those that name these, and
so on. `--fleet 3` says how many nodes there are, so that the answer can tell you whether a file is missing.

**A gap is named, and never filled.** If a record names a parent that is in none of the files, the answer says so: you did not give that
journal, or a full trace dropped the record. At the border to another organisation the chain ends, and the border is marked. Their
journals are theirs.

### See runs beside your other traces

If you have an OpenTelemetry collector, a program can send each record there as a span, with the build feature `otel`. A span holds the
name of the run, the parent, the rule, the outcome and the hash. It does not hold what the call was about.

**A span is a signpost, and not the evidence.** Take its `mycelium.record_sha256` to the node that wrote it, and
[read the record there](decisions-and-evidence.md#find-one-record-again).

## Limitations

- **Limitation:** the one who calls chooses the name, and can choose one that somebody else uses. The chain by `parent` is the stronger
  one, since it goes by hashes ([causal records](../features/causal-records.md)).
- **Limitation:** the node that works writes down what it decided, and not that the work was finished. The gateway writes that
  ([causal records](../features/causal-records.md#what-it-guarantees-and-what-it-does-not)).
- **Limitation:** an A2A call carries its text only, so the record at the node that works begins a chain of its own
  ([causal records](../features/causal-records.md#what-it-guarantees-and-what-it-does-not)).
- **Limitation:** a span can get lost on the way, and nobody counts all of them ([span export](../features/span-export.md)).

## Examples that show this

- The project that `mycelium init --template governed-call` writes names its run `run-1`, and its README reads the chain back
  ([start a project](../features/init.md)).
- [A right ends while work runs under it](../examples/authority-drain.md): a gateway and a node that checks for itself.

## Reference

- [Causal records](../features/causal-records.md), [span export](../features/span-export.md).
- [What `explain` prints as JSON](../reference/cli-json.md).
- [When an answer was lost](../features/selective-recovery.md): the same chain, used to repair.
