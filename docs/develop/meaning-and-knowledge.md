---
theme: develop
---

# Work with what others say

```mermaid
flowchart LR
  accTitle: Statements are kept side by side, and each reader judges for itself
  accDescr: A provider says that its model is good. One lab supports this, another lab challenges it. All three statements stay. A reader with its own rules reads them and comes to one of four answers, and conflicted is one of them.
  P(("provider")) -->|"claims"| R[("statements<br/>about one subject")]
  A(("lab A")) -->|"supports"| R
  B(("lab B")) -->|"challenges"| R
  R --> J{{"your rules"}}
  J --> V["accepted · rejected ·<br/>not enough · conflicted"]
```

## What it is

In a fleet of several teams, two things go wrong easily. Two programs use the same name and mean different things. And two agents
say different things about the same subject.

For the first there are [schema versions](logs-and-schemas.md): an offer says which format it speaks, and a caller asks for that
one. For the second there is the knowledge layer: a statement is kept with its author, nothing overwrites anything, and each
reader decides for itself what to believe.

## Why it matters

Two allotments in Riverside tested the same soil app. One found it good, the other found that it reads wet samples wrongly. If the
later report replaced the earlier one, the kitchen would see one opinion and take it for the truth. With both on the table, it sees
a disagreement and asks.

## When to use it, and when not

- **Use schema versions** whenever programs of different teams call each other.
- **Use the knowledge layer** when several parties judge the same thing, when statements can be withdrawn, or when somebody will ask
  on what a decision rested.
- **Not** for facts that have one owner. Write [a key](sharing-state.md).
- **Not** for one agreed text that a team keeps up to date. That is a wiki: [`mycelium-wiki`](../features/wiki-substrate.md).
- **Not** to find out who is right. The layer shows the disagreement.

## How

### Say what you mean when you offer and call

Give an offer a schema id, and let callers ask for it
([how](logs-and-schemas.md#say-which-version-a-service-speaks)). A provider that names no schema is not found by a caller that asks
for one. Silence is not agreement.

### Do not let strangers put words into your agent's mouth

An agent that reads signals as instructions can be misled by any node that sends one. `signal_rx_from(kind, trusted)` passes on only
signals under the names you list. An empty list means everybody. The name in a signal is not signed, so this stops mistakes and not
an attacker in the fleet; for that, [check authority where the work runs](../features/provider-enforcement.md).

### Keep statements with their author

There are four kinds of record:

| Kind | Means | Counts as support? |
|---|---|---|
| Claim | the author says so | no |
| Observation | the author saw it | no |
| Assessment | the author judges somebody else's statement | yes |
| Decision | a reader accepted something | no |

Nobody can support themselves: a judgement about one's own statement does not count. A record can point to others. It supports one,
challenges one, was derived from one, replaces one, takes back one of its own, or adopts one. You cannot take back what somebody
else said.

### Judge by your own rules

<!-- snippet: examples/knowledge_layer.rs#judge -->
```rust title="examples/knowledge_layer.rs"
let mut policy = ReaderPolicy::default();
policy.min_supporting = 2;
policy.min_independent = 2;
let verdict = classify(&store, &release, &provider, &policy, 1_300);
```

A reader says how many judgements it wants, and from how many independent sides. If it knows that two labs belong together, it says
so in `control_groups`, and they count as one. Other readers may see that differently.

The answer is one of four:

| Answer | It means |
|---|---|
| `Accepted` | enough support, and no challenge |
| `Rejected` | there is only a challenge, or a decisive one, or the provider took it back. The reasons are listed |
| `InsufficientEvidence` | we do not know. This is not a no |
| `Conflicted` | there is support and there is a challenge, and both stand |

Unless you say otherwise, one challenge is enough to turn support into a conflict, however much support there is. With
`min_challenge_groups` you can ask for challenges from more than one side. A challenge without any support is a rejection, and so is
one from a source that you named as decisive:

<!-- snippet: examples/knowledge_layer.rs#challenge -->
```rust title="examples/knowledge_layer.rs"
store.put(record(
    "waveney-growers",
    RecordKind::Assessment,
    1_400,
    &subject,
    "misreads waterlogged samples; we stopped using it",
    vec![Link {
        kind: LinkKind::Challenges,
        target: RecordId { issuer: provider.clone(), digest: [1u8; 32] },
    }],
));
let verdict = classify(&store, &release, &provider, &policy, 1_500);
```

### Notice when the ground is gone

If a statement is taken back, what was derived from it does not disappear. It is marked as `BasisWithdrawn`: its author may have
other reasons, and the reader should look again. Nothing is erased.

### Know who said it

A record can be signed: by a node of the fleet with its own key, or by somebody outside whose key you have named as trusted. Take
records in with `put_signed`, which checks them. Plain `put` checks nothing, **and what came in that way still counts as evidence**,
unless the reader sets `unchecked: UncheckedRule::Exclude`. Set it as soon as records come from anybody but yourself. Evidence does
not grow old by itself either: set `max_evidence_age_ms`. What happens to records when a key is replaced or stolen is in
[the reference](../features/knowledge-layer.md#after-a-key-is-stolen).

### Give an agent what it may read

Before an agent starts, choose what it gets to see: `Selector::select` returns records, not a summary. Each comes with its author
and its standing, and only those that the agent's mandate allows. If you write a summary, it goes back in as a record of its own that
names its sources, and it falls with them ([context selection](../features/context-selection.md)).

## Limitations

- **Limitation:** a signature says who said something, not whether it is true
  ([knowledge layer](../features/knowledge-layer.md#what-it-guarantees-and-what-it-does-not)).
- **Limitation:** we do not claim that decisions get better this way. We show only that some mistakes cannot happen: support that
  erases a challenge, old evidence that looks fresh, and evidence that gives a right
  ([knowledge layer](../features/knowledge-layer.md#what-it-guarantees-and-what-it-does-not)).
- **Limitation:** the layer does not send records from node to node. Your program does that
  ([after a rotation](../features/knowledge-layer.md#after-a-rotation-and-after-a-start)).
- **Limitation:** the library does not check a request against a schema for you
  ([logs and schemas](logs-and-schemas.md#limitations)).

## Examples that show this

- [`knowledge_layer`](../../examples/README.md#the-capability-matrix): a claim, two judgements, a challenge, and something taken
  back. Run `cargo run --example knowledge_layer --features tls`.
- <a id="semantic-coordination"></a>[`semantic_coordination`](../../examples/semantic_coordination.rs): two teams offer `compute/gpu`
  and mean different things; the caller finds the right one. Run `cargo run --example semantic_coordination`.

## Reference

- [Knowledge layer](../features/knowledge-layer.md), [context selection](../features/context-selection.md),
  [the wiki](../features/wiki-substrate.md).
- [What a knowledge record signs](../reference/signatures.md#what-a-knowledge-record-signs).
