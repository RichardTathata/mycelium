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
  present key ([why](../guide/23-knowledge.md#after-a-rotation-and-after-a-start)). An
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
  replacement, and is refused as `after_key_ended` if later (`a_replaced_keys_record_counts_up_to_the_replacement`). So does one under a key
  whose certificate has ended, as of a member that left (`a_members_records_outlive_its_certificate`). A head or a cohort
  declaration says how things are now, and needs the present key (`a_head_needs_the_present_key_and_links_those_before_it`,
  `a_declaration_under_a_replaced_key_is_refused`). What a stolen key signed counts for nothing, whatever date it bears: a record's date is
  its signer's word, and a thief would write an earlier one. An honest node must [sign its records again](../guide/23-knowledge.md#after-a-key-is-stolen)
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
  ([guide 23 § What this does not establish](../guide/23-knowledge.md#what-this-does-not-establish)).
- **Evidence:** the [what-is-proven](../operations/what-is-proven.md) ledger has no row for the knowledge layer; its CI
  evidence is the semantic gate (`make gate-knowledge`) and the resolution tests, among them
  `a_key_revoked_after_storage_removes_the_record_from_the_count`.

## Go deeper

- **Guide:** [23, knowledge](../guide/23-knowledge.md).
- **Runbook:** [companions](../operations/companions.md).
- **Design:** [`design/knowledge-layer.md`](../design/knowledge-layer.md).
- **Code:** [`src/knowledge.rs`](../../src/knowledge.rs) and [`src/knowledge/`](../../src/knowledge/resolution.rs);
  the trace adapter in [`mycelium-reason/src/knowledge.rs`](../../mycelium-reason/src/knowledge.rs).
