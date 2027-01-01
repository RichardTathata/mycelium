# The knowledge layer

## What it is

The knowledge layer keeps what a fleet knows as immutable records of four kinds — claims, observations,
[assessments](../guide/00-concepts.md#assessment) and acceptance decisions — joined by six link kinds. A record's id is
derived from its content and names its issuer, so there is no edit, only a further record. A record received from
anyone else is verified on the way in (`put_signed`): its signature checked against a key from the reader's own view,
never the record's. A reader resolves a question by its own policy: only assessments count as evidence, an issuer's
own record never supports itself, two issuers in one control group are one voice, and a retracted record stops
counting. Attribution — and a record dropping out when its issuer's key is revoked — holds for verified records; an
unchecked one (stored with `put`) still counts under the default `ReaderPolicy` (`UncheckedRule::Count`) unless the
reader sets `UncheckedRule::Exclude`. Competing statements survive side by side — heads live in the gossip medium and records in an
authorised store, so a later write cannot erase an earlier one — and `Conflicted` is a real answer.

## When to use it, and when not

- **Use it when** agents' findings must stay attributable and correctable — a basis retracted, and what was built on it
  told — and a reader needs to know whether something is supported, not only who said it last.
- **Not when** you want the layer to decide what is true: it attributes and classifies; it is not a truth oracle, and a
  signature says who said it, not whether they were right.

## Turn it on

This feature is turned on in code, in a build with `tls` (`mycelium::knowledge` verifies Ed25519 signatures).
`mycelium-reason`'s `knowledge` feature adds an adapter that turns its reasoning traces into observation records.

- [`KnowledgeRecord`](../../src/knowledge.rs), with its [`RecordKind`](../../src/knowledge.rs) and
  [`LinkKind`](../../src/knowledge.rs).
- [`classify`](../../src/knowledge/resolution.rs) with a [`ReaderPolicy`](../../src/knowledge/resolution.rs): a reader's
  verdict on a question; set its `unchecked` to `Exclude`, a variant of [`UncheckedRule`](../../src/knowledge/resolution.rs), so that
  only verified records count; nothing sets it for you.
- `put_signed` on the [`KnowledgeStore`](../../src/knowledge/store.rs) or the `DurableKnowledgeStore` for any record
  from another node; `put` keeps one unverified.
- `GossipAgent::sign_knowledge_record` and `sign_knowledge_head` (feature `compliance`): this node signs its own, for its fleet, and holds
  the newest head of each stream. **After a rotation and after a start, send `own_knowledge_heads()` again**: the same heads under the
  present key ([why](#after-a-rotation-and-after-a-start)). An
  outside issuer signs with [`SignedRecord::sign`](../../src/knowledge/store.rs) and its own key.
- [`DurableKnowledgeStore`](../../src/knowledge/durable.rs): the records on the node-local journal; the semantic gate is
  [`src/knowledge/gate.rs`](../../src/knowledge/gate.rs).
- [`observations`](../../mycelium-reason/src/knowledge.rs) (`mycelium-reason`, `knowledge`): trace events as observation
  records, with `derived_from` links only where the caller asserts them.
  A record's body is the event's RFC 8785 form, so its id is the same on every node; an event holding a number of 2^53
  or more is refused, skipped and counted by the batch form: record such a number as a string
  (`the_record_body_is_its_rfc_8785_bytes`, `an_event_holding_an_unsafe_number_is_refused`).
- `two_issuers_in_one_control_group_are_not_two_independent_voices`, in
  [`src/knowledge/resolution.rs`](../../src/knowledge/resolution.rs).

## See it work

The [example index](../../examples/README.md#the-capability-matrix) lists
[`knowledge_layer`](../../examples/README.md#the-capability-matrix): claims and observations arrive, an assessment
judges them, a reader resolves by its policy, a basis is retracted and the correction reaches what was built on it,
and a competing statement survives. CI runs it, but it prints each verdict and asserts none, so a regression changes
its output without failing CI; the check is the semantic gate, `make gate-knowledge`, which CI runs in its own step.

## What it guarantees, and what it does not

- No guarantee or rule id of its own: the knowledge layer registers nothing in the
  [guarantee catalogue](../reference/guarantee-catalogue.md); a verified record whose key is revoked after it was stored
  stops counting ([node identity](node-identity.md) for revocation).
- **A member's record, head or cohort declaration counts in one fleet**, the one it was signed for. An outside issuer's record
  counts wherever a reader has configured its key. A reader with no `[tls]` is in no fleet: it reads outside issuers' records and no
  member's (`a_members_record_does_not_count_in_another_fleet`, `an_outside_issuers_record_reads_the_same_in_every_fleet`).
- **A replaced key and a stolen one differ.** A record under a [replaced key](../operations/cert-rotation.md) counts if it is dated up to the
  replacement, and is refused as `after_key_ended` if later (`a_replaced_keys_record_counts_up_to_the_replacement`). A head or a cohort
  declaration says how things are now, and needs the present key (`a_head_needs_the_present_key_and_links_those_before_it`,
  `a_declaration_under_a_replaced_key_is_refused`). What a stolen key signed counts for nothing, whatever date it bears: a record's date is
  its signer's word, and a thief would write an earlier one. An honest node must [sign its records again](#after-a-key-is-stolen)
  (`a_record_signed_again_takes_the_new_signature_and_no_worse_one`).
- **After a theft an honest node goes on.** Its head under the new key replaces a checkpoint the thief had moved
  (`a_checkpoint_a_thief_moved_gives_way_to_the_present_key`), which the reader remembers; and support it had withdrawn stays out at a reader that held the withdrawal before (`a_withdrawal_under_a_key_since_stolen_keeps_support_out`),
  though no warning is taken away so (`a_withdrawal_under_a_key_since_stolen_takes_no_warning_away`).
- **Keys are asked again only in `classify_eligible`.** `classify`, `standing` and the context selector go by what was found when a record was stored.
- **A back-dated record under a replaced key counts.** A replaced key is not a stolen one. Whoever fears that somebody kept a copy
  [calls it stolen](../operations/cert-rotation.md) and signs its records again.
- **Not built:** sending heads — a node signs them, and the application sends them; attribution for records stored with `put` — the default reader policy counts them; evidence that
  resolving this way improves outcomes — a research question, not a deliverable;
  protection against a dishonest issuer beyond attribution; last-writer-wins, deliberately
  ([work with what others say](../develop/meaning-and-knowledge.md)).
- **Evidence:** the [what-is-proven](../operations/what-is-proven.md) ledger has no row for the knowledge layer; its CI
  evidence is the semantic gate (`make gate-knowledge`) and the resolution tests, among them
  `a_key_revoked_after_storage_removes_the_record_from_the_count`.

### After a rotation, and after a start

A record says what was so when it was made. A head says how a stream stands **now**, and somebody who has left cannot say that. So:

| Under a key its node has replaced | A reader |
|---|---|
| a record dated up to the replacement | counts it |
| a record dated later | refuses it, `after_key_ended`, when it is stored and in `classify_eligible` |
| a head | refuses it, `SignedUnderRetiredKey`. The records it points at are not affected |
| a head below one under the present key | takes it as a link: the newer head names it by digest |
| a member's cohort declaration | refuses it |

A node holds the newest head of each of its streams, on its disk where it has `[persistence]`, and gives them all under its present key.
**It does not send them**: Mycelium has no transport for heads, and the application that sent them first sends them again at two moments.

```rust
agent.rotate_identity(propagation).await?;
for head in agent.own_knowledge_heads().await? { publish(head); }     // after a rotation

agent.start().await?;
for head in agent.own_knowledge_heads().await? { publish(head); }     // after a start, which can take a new key too
```

**Where keys are asked again:** `classify_eligible` asks of each record whether its key counts now. `classify`, `standing` and the context selector
go by what was found when the record was stored, and `put_signed` answers `Ok` for a record it holds, whatever has become of its key.

Until then readers keep the checkpoint they had and do not move on. The node gives only heads it made and held, never one it finds in the
shared store: somebody with its old key could have put one there. Without `[persistence]` a restarted node holds none; the
application signs its newest heads anew. **After a loss take the last head from your own records, never from the shared store.** A node
cannot see from inside that its file `knowledge/own-heads.journal` is gone, or that an older backup was put back: it would sign a head
that forks its stream. An outside issuer's heads count under the keys its readers are configured with.

**A back-dated record under a replaced key counts.** Its date is its signer's word, and nothing in it shows that it was made later. A
replaced key is not a stolen one: whoever fears that somebody kept a copy calls the key stolen, as below, and then nothing it signed
counts.

### After a key is stolen

A record under a key its node [called stolen](../operations/cert-rotation.md) counts for nothing, also one dated long before the theft.
It is kept, and is still that node's as history. The date cannot help: the signer writes it, and a thief would write an
earlier one. Nor can its neighbours, as in a chain: each knowledge record stands alone, so nothing shows that it was there before
the theft.

So an honest node signs again, under its new key, what should still count:

1. **Take the records from what you know you made**, not from a shared store: the thief's may lie there under your name. That is why
   there is no call that signs everything again.
2. **Sign first your withdrawals and replacements**: the records with a `Retracts` or `Supersedes` link. They fall with the stolen key like
   any other, and what they had withdrawn would count again.
3. **Sign each of the others and send it as before.** It is the same record, with the same id, so links to it stand.

   ```rust
   for record in made_by_me {
       let signature = agent.sign_knowledge_record(&record)?;
       publish(SignedRecord { record, signature });             // however you sent it the first time
   }
   ```

   A reader that holds it puts it through `put_signed` again. The new signature takes the place of the one that no longer counts,
   on disk too in a `DurableKnowledgeStore`.
4. **Send your streams' heads again**: `own_knowledge_heads()` gives the newest of each under the new key, and it names the older ones by
   digest.

**What readers do until then.** Support you had withdrawn stays out at a reader that held the withdrawal before it learned of the theft, with
the reason `WithdrawnUnderStolenKey`: the withdrawal may be yours or the thief's, and the reader takes the more careful reading. A thief can
withdraw good support of yours this way before the theft is known: `WithdrawnUnderStolenKey { by }` names its record, and you lift it, or
publish the support anew in a new record. By the same reading a
challenge, or a provider's word against its own release, counts again, whoever withdrew it. A withdrawal that arrives after the theft is
known does nothing. Two readers can therefore differ, by what each held before. To lift one the thief made, withdraw it: a record of
yours with a `Retracts` link to the thief's. Signing the withdrawn record again does not lift it. A lift lasts over your next planned
rotation, unless the withdrawal is dated later than the lift: a thief can date one far ahead. Then
publish a new lift under the new key. To take a lift back, sign the first withdrawal again.

**A stream the thief moved goes on.** A reader that took the thief's head holds it as its checkpoint. Once the key is called stolen, your
head under the new key takes its place, whatever the two numbers; the reader answers `ReplacedAfterTheft` and counts it. The records the thief's
head pointed at were signed with the stolen key, so they count for nothing there. They stay as history.

**Your readers remember that it happened.** An issuer could do the same to its own stream: call its key stolen and offer a new first head, so that
what it published before seems not to exist. So a reader keeps what it held before, over restarts (`replaced`), and marks a fork it had noted there as
from before the theft. [Tenure rules](../guide/21-mandates.md) decide nothing from such a stream until its heads pass the earlier checkpoint
again, or the reader is given a baseline.

An outside issuer does the same after a change of key; its readers `untrust` the name and `trust` the new key. After a
planned replacement of a node's key only its newest heads are sent again.

### Cohorts and budgets

A **cohort** is a population declared *at admission* by an operator — `CohortDeclaration { operator,
cohort, seq, members, valid_from_ms, valid_until_ms }`, signed for one fleet (`SignedCohortDeclaration::sign`) — and read through a
`CohortView::trusting([operator])`. Two things use it: challenge admission (a threshold *by group*,
not by member, so a colluding population inside every member's own cap is still one population) and
the **cohort budget** at a provider: `CohortBudget::new(per_cohort, undeclared)` returns an `Arc`;
`admit(..)` hands back an RAII slot or refuses; strangers share the `undeclared` pool. On the
provider: `agent.with_cohort_budget(budget, view, external)` then `offer_cohort_declaration(..)`;
watch `cohort_budget_refusals()`. Design record: [`knowledge-cohorts.md`](../design/knowledge-cohorts.md).

### Durable stores

`DurableKnowledgeStore::open(path)` and `DurableHeadCheckpoints::open(path)` persist through the
node-local journal — **persist, then apply** — so a restart does not forget a verified record or a
signed stream head. Both are files an operator backs up beside `auto_cert_dir`; neither is gossiped. A record journal that a 2.x
release wrote does not open, and the error says so: move the file away, and have its issuers sign their records again.

## Go deeper

- **Guide:** [work with what others say](../develop/meaning-and-knowledge.md).
- **Runbook:** [companions](../operations/companions.md).
- **Design:** [`design/knowledge-layer.md`](../design/knowledge-layer.md).
- **Code:** [`src/knowledge.rs`](../../src/knowledge.rs) and [`src/knowledge/`](../../src/knowledge/resolution.rs);
  the trace adapter in [`mycelium-reason/src/knowledge.rs`](../../mycelium-reason/src/knowledge.rs).
