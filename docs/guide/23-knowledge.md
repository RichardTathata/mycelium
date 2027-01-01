# 23 · Knowledge

Chapter 18 was about what an acknowledgement proves. This one is about what a *statement* proves, and
about a system that keeps disagreement instead of resolving it.

It is grounded in [`src/knowledge.rs`](../../src/knowledge.rs) and its three submodules. The design
record is [`docs/design/knowledge-layer.md`](../design/knowledge-layer.md).

Two questions this chapter answers:

- **"Two agents disagree. Which do I store?"** Both. Last-writer-wins would let the later statement
  erase the earlier one, and "the most recent thing anybody said" is not the same as "what is true".
- **"How do I stop an agent citing itself into authority?"** By splitting *recording* from *judging*,
  and by refusing to count a self-assessment.

---

## The honest core: judging is not recording

Four record kinds, and the split between the first three is the whole design:

| Kind | What it is |
|---|---|
| `Claim` | an issuer **asserts** something |
| `Observation` | an issuer **reports what it saw** |
| `Assessment` | an issuer **judges** a claim or observation — a judgement, with an author |
| `AcceptanceDecision` | a reader decides what to do about something |

**Only assessments count as evidence.** A claim is what someone said about themselves; an observation
is a report. Neither is a judgement, and the first two kinds are split from the third precisely so
that a self-issued claim cannot be counted as support for itself.

**And a self-assessment does not count either.** Without that, an agent could assert something, judge
its own assertion favourably, and clear a policy that requires supporting evidence.

The kind is part of the **signed bytes**, so an observation's signature can never authenticate an
assessment. That is the same domain-separation rule the federation objects use: reuse the code, never
the trust.

---

## Six link kinds, and no others

```rust
pub enum LinkKind {
    Supports, Challenges, DerivedFrom, Supersedes, Retracts, Adopts,
}
```

Two carry rules that are easy to miss and load-bearing:

- **`Challenges` is meant to cross issuers.** Disagreement is what the layer preserves, not a
  conflict to be cleaned up.
- **`DerivedFrom` is asserted explicitly and never inferred** from timestamp adjacency. Adjacency is
  an ordering, not a cause, and a system that guessed causation from ordering would build dependency
  chains nobody wrote down.
- **`Retracts` is same-issuer only.** You can withdraw your own statement. You cannot withdraw
  someone else's.

A `RecordId` is content-derived **and names its issuer**, which is what lets self-support be detected
without fetching anything.

---

## Four verdicts, and the pair people collapse

```rust
pub enum Verdict {
    Accepted { supporting, independent },
    Rejected { reasons },                    // never an empty vector
    InsufficientEvidence { have, need, independent, need_independent },
    Conflicted { supporting, challenging },
}
```

**`InsufficientEvidence` is not `Rejected`.** One says *we do not know*; the other says *we looked,
and it is bad*. Collapsing them turns every unknown into a negative, which is the same error chapter
18 spends its length on at the durability layer.

`Rejected` is never returned with an empty reason list, so a rejection always says why.

`Conflicted` is the one that shows the design's intent most clearly: support **and** challenge, both
current, and **not the reader's to silently resolve.** The layer hands you the disagreement rather
than picking a winner.

Independence matters as much as count. The reader's policy names control groups, and `Accepted`
reports both how many assessments supported and how many *independent* groups they came from. Five
assessments from one group is not five independent opinions.

---

## Standing: why a record stopped counting

```rust
pub enum Standing {
    Current,
    Retracted { by },                     // its own issuer withdrew it
    BasisWithdrawn { basis, hops },       // something it was DERIVED FROM was retracted
    Expired { at_ms },
}
```

The middle two are different facts and the distinction is the point:

- **`Retracted`** is the only status that is a judgement *about this record*, and the only one its
  issuer can cause.
- **`BasisWithdrawn`** is a fact about the record's **support**, not a verdict on the record. The
  issuer may well stand by it on other grounds. It carries the *nearest* withdrawn basis and how many
  derivation hops away it is.

Treating a withdrawn basis as a retraction would silently void conclusions their authors still hold.

---

## The semantic gate

```bash
make gate-knowledge
```

Three things the gate establishes are **impossible**, replayed in CI: misleading evidence cannot
silently erase a conflicting observation, cannot refresh expired evidence, and cannot confer
authority.

It also carries a positive control, named for what it guards against:

> `the_gate_is_not_satisfied_by_refusing_everything`

**A resolver that rejects everything looks safe while being useless.** Any gate of this shape needs
that control, or it measures caution rather than correctness.

---

## Who signed it: issuer binding (Boundary H, 2.14.0)

A record's issuer is a **claim** until the record is *signed* by that issuer and the signature is
verified against a key the reader trusts. Two kinds of issuer, two key sources:

- a **member** — `IssuerId::for_node(&node_id)` — signs with its mesh identity, verified through
  the `sys/identity` records the substrate already gossips (`MemberKeys`);
- an **external** issuer (an operator, a partner, a catalogue owner) — a name you trust explicitly:
  `TrustedExternalIssuers::trust(issuer, key)`; a `node:`-namespaced name is refused there, so an
  external key can never impersonate a member.

```rust
let signature = agent.sign_knowledge_record(&record)?;       // this node, as a member, for its fleet
let signed = SignedRecord { record, signature };

// At a reader: its own fleet, and its own view of whose key is whose.
let (fleet, members) = (reader.fleet_id(), reader.knowledge_member_keys());
let attribution = store.put_signed(signed, fleet, &members, &external)?;  // verified, or a PutRefusal
// `store.refusal_counts()` tells you what was refused and why, by class.

// An outside issuer, with its own key. It is in no fleet, and signs once for every reader.
let signed = SignedRecord::sign(record, &SecretKey::ed25519(&key), None)?;
```

A member's record is signed for its fleet and counts in no other. `sign_knowledge_head(head).await` does the same for the head of the node's own
stream, and refuses one that does not continue the head it signed last there: a node makes no fork of its own. What exactly is signed, and how to check it without Mycelium, is in the
[signature reference](../reference/signatures.md#what-a-knowledge-record-signs).

`put_signed` is the verified path; the legacy `put` accepts an unsigned record and `classify_eligible`
reports which records may be *presented* to a reader under the configured rules. The strength of the
member path rests on the fleet CA: a member's keys are the ones its certificate records name, so no other member
can add one. Design records: [`knowledge-issuer-binding.md`](../design/knowledge-issuer-binding.md),
[`knowledge-validity.md`](../design/knowledge-validity.md).

### After a rotation, and after a start

A record says what was so when it was made. A head says how a stream stands **now**, and somebody who has left cannot say that. So:

| Under a key its node has replaced, or whose certificate has ended | A reader |
|---|---|
| a record dated up to then | counts it |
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

**What a member said outlives it.** A member that left, and let its certificate end, goes on counting for what it signed before. A reader needs the
certificate record for that, which every member has from the shared store.

**A back-dated record under a replaced key counts,** and one under a key whose certificate has ended: whoever still holds such a key can write an earlier date, until the key is called stolen. Its date is its signer's word, and nothing in it shows that it was made later. A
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
from before the theft. [Tenure rules](21-mandates.md) decide nothing from such a stream until its heads pass the earlier checkpoint
again, or the reader is given a baseline.

An outside issuer does the same after a change of key; its readers `untrust` the name and `trust` the new key. After a
planned replacement of a node's key only its newest heads are sent again.

## Cohorts and budgets

A **cohort** is a population declared *at admission* by an operator — `CohortDeclaration { operator,
cohort, seq, members, valid_from_ms, valid_until_ms }`, signed for one fleet (`SignedCohortDeclaration::sign`) — and read through a
`CohortView::trusting([operator])`. Two things use it: challenge admission (a threshold *by group*,
not by member, so a colluding population inside every member's own cap is still one population) and
the **cohort budget** at a provider: `CohortBudget::new(per_cohort, undeclared)` returns an `Arc`;
`admit(..)` hands back an RAII slot or refuses; strangers share the `undeclared` pool. On the
provider: `agent.with_cohort_budget(budget, view, external)` then `offer_cohort_declaration(..)`;
watch `cohort_budget_refusals()`. Design record: [`knowledge-cohorts.md`](../design/knowledge-cohorts.md).

## Durable stores

`DurableKnowledgeStore::open(path)` and `DurableHeadCheckpoints::open(path)` persist through the
node-local journal — **persist, then apply** — so a restart does not forget a verified record or a
signed stream head. Both are files an operator backs up beside `auto_cert_dir`; neither is gossiped. A record journal that a 2.x
release wrote does not open, and the error says so: move the file away, and have its issuers sign their records again.

## Selecting context for a run (adopter-surface Y1)

An agent about to run wants what is known about its subject. The layer's answer is a **selection, not a
summary** (decision D14): `Selector::select` in [`src/knowledge/selection.rs`](../../src/knowledge/selection.rs)
returns the records themselves, each with its issuer, its attribution, its standing and your verdict for its
subject, placed in one `VerdictClass` — standing first, so a retracted record is `Retracted` whatever its
subject's verdict. Your verdict source is called with a store holding only the records the selection admits whose
standing is current, so a withheld, withdrawn or unverified record never reaches a verdict. You rank them (a closure that scores a candidate, or says it is not relevant); the
selector only orders and cuts. It selects verified records by default (`admit_unchecked` widens it).

It reads through a `ReadScope` built from the caller's mandate — enumerating `knowledge.read`, and only inside the
mandate's window, checked at every use. A record is readable when its subject is the scope or lies beneath it by path
segment (a rule for selection only; a mandate's scope is exact everywhere else), **and** every record it was derived
from is held and readable: a record derived from something you cannot read is withheld, because its text may be
that something.

If you condense a selection, the condensed text is a statement someone made, so it goes back as one:
`write_condensed` takes a claim **signed by its own issuer** under a key not revoked, linked by `DerivedFrom` to every
source, with every source in **one class** — `Rejected` and `InsufficientEvidence` are two, and a `Retracted` or
`BasisWithdrawn` record never sits with live ones — and **about one subject**, the one every source is about, so its
verdict class stays its sources' at every later read. A retracted or expired source is refused (a summary does not
refresh it), and so is an `at_ms` ahead of your clock beyond the drift bound; a record derived from an expired one is
expired. A summary is never fresher than its sources, but it is not always as fresh: it expires on its own `at_ms` or
its oldest ancestor's (down `DerivedFrom`), whichever is first, so one you date before its sources expires before they do. A summary over several subjects stays a selection. The class is re-derived when you write, and a later retraction of a source reaches the
condensation as `BasisWithdrawn`, as it reaches anything derived. The feature page is
[context selection](../features/context-selection.md).

## Run it

```bash
cargo run --example knowledge_layer --features tls     # required-features = ["tls"] — not default
make gate-knowledge                                    # the semantic-gate tests
```

## What this does not establish

- **Not that evidence-aware resolution improves outcomes.** The gate shows three things are
  impossible. Whether reasoning this way produces better decisions is a research question, explicitly
  *not* a deliverable of this axis.
- **Not a truth oracle.** `Conflicted` is a real answer, and the layer returns it rather than
  arbitrating.
- **Not protection against a dishonest issuer** beyond attribution. A signature says who said it, not
  whether they were right.
- **Not last-writer-wins.** Heads live in the gossip medium and records in an authorised store,
  specifically so a later write cannot erase a competing statement.

---

## Where to go next

Boundary H's three design records — [issuer binding](../design/knowledge-issuer-binding.md),
[cohorts](../design/knowledge-cohorts.md), [validity](../design/knowledge-validity.md) — and the
operator's side of the same features in [companions.md § Knowledge](../operations/companions.md).

| You want | Read |
|---|---|
| the decision record: four kinds, the two gates kept apart | [`design/knowledge-layer.md`](../design/knowledge-layer.md) |
| the contract in code | [`src/knowledge.rs`](../../src/knowledge.rs) |
| why an unknown is never a negative, one layer down | [18 · Contracts & receipts](18-contracts-and-receipts.md) |
| the same refusal-typing rule stated generally | [00 · Concepts](00-concepts.md) |
| a curated canon with a single writer, rather than competing claims | the [`mycelium-wiki`](../../mycelium-wiki/) companion and [21 · Mandates](21-mandates.md) |
