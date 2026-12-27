# Evidence journal

## What it is

The [evidence journal](../guide/00-concepts.md#evidence-journal) is where an enforcement point records what it
decided and what became of the action. It is node-local, append-only and fsynced, and it never gossips. What
enters the tamper-evident audit chain is a reference carrying the journal record's content hash, so the chain still
covers the evidence while the evidence itself stays on the node until an exporter reads it. It is one profile of the
node-local [journal](../guide/00-concepts.md#journal), not a replay bundle.

## When to use it, and when not

- **Use it when** a node has an [action evaluator](action-authorisation.md) attached: without a journal the evaluator
  enforces but does not record, and warns at attach time.
- **Not when** you want a fleet-wide record: the journal is one node's, and evidence leaves it only through an
  exporter or the by-hash read ([audit § 10](../operations/audit.md#10-evidence-export--what-a-gap-looks-like-to-the-consumer)).

## Turn it on

This feature is turned on in code, in a build with `gateway` and `tls`.

- [`EvidenceJournal::open`](../../src/agent/evidence_journal.rs): open or create the journal at a path, with a
  failure profile.
- [`EvidenceProfile`](../../src/agent/evidence_journal.rs): `Strict` refuses a dispatch whose decision could not be
  recorded; `Lenient` lets it proceed without an acknowledged record, and under `compliance` the chain's reference
  says which: `Unknown` when the journal did not acknowledge in time (the record may exist), `NotEstablished` when
  it reported a failure or its queue was full.
- [`evidence_ack_timeout_ms`](../reference/configuration.md#evidence_ack_timeout_ms) (5 s): how long a record is waited for;
  the profile decides what happens past it. **A caller's timeout must be longer**, under either profile: a decision is
  answered once its record is on disk or that bound has passed
  ([guide 20](../guide/20-authorising-actions.md#the-two-evidence-profiles)).
- [`with_evidence_journal`](../../src/agent/mod.rs): attach it before `start()`; a second journal is ignored with a
  warning.
- [`read_evidence_journal_from`](../../src/agent/evidence_journal.rs): a bounded page from a cursor, the exporter's
  read.
- `a_failing_journal_refuses_under_strict_and_is_declared_under_lenient`, in
  [`src/agent/http/ae_seam_tests.rs`](../../src/agent/http/ae_seam_tests.rs): both profiles against a journal whose
  writer accepts nothing.

## See it work

No runnable example exists: the [example index](../../examples/README.md#the-capability-matrix) has no row for the
journal on its own; the examples that attach one do so beside an evaluator. The end-to-end run is a test in
[`src/agent/http/ae_seam_tests.rs`](../../src/agent/http/ae_seam_tests.rs):
`evidence_goes_to_the_journal_and_only_a_reference_gossips`, which reads the journal and the gossiped chain after a
gateway call. Reading one record back by its hash is
`an_evidence_record_is_served_from_the_journal_and_verified_against_the_chain`, in
[`src/agent/http/record_read_tests.rs`](../../src/agent/http/record_read_tests.rs).

## What it guarantees, and what it does not

- **Guarantee:** [`ae.recorded_before_dispatch`](../reference/guarantee-catalogue.md#ae.recorded_before_dispatch) —
  every decision journalled, fsynced, before dispatch. The promise holds under `EvidenceProfile::Strict`; under
  `Lenient` a dispatch proceeds without the acknowledged record, so the report reads the guarantee `not_configured`
  and a profile that requires it refuses the node (rev 2,
  [§223](../guide/deprecations.md#223-a-lenient-evidence-journal-no-longer-reads-as-enforcing-aerecorded_before_dispatch-2430)).
- **Not built:** evidence does not survive the loss of the node's disk (the journal is node-local by design), and the
  chain's reference proves a record matches its hash, not that every decision was exported — a gap is visible to
  the consumer, as [audit § 10](../operations/audit.md#10-evidence-export--what-a-gap-looks-like-to-the-consumer)
  describes.
- **A slow disk is seen**: an append that waited over a second is counted and logged (`/stats` `evidence_slow_appends`,
  `mycelium_journal_slow_appends_total{journal}`), and so is one the journal stopped waiting for (`evidence_append_timeouts`,
  `mycelium_journal_append_timeouts_total{journal}`), each with what held it: the disk, or a process with no thread or CPU for
  the journal (`held_by`, `evidence_waits_not_the_disk`; "disk" is the time inside the write and sync calls). The write and its sync run on a thread of the blocking pool, so a disk
  that does not answer holds no worker of the runtime, and a permit is still never answered before its record is on disk
  (`a_sync_that_waits_leaves_the_worker_free_and_the_append_unanswered`, `src/agent/journal_repair_tests.rs`).
- **A flood of refusals does not stop the permits.** The journal takes 1,024 records waiting for the disk, and a refusal's
  record only while fewer than 128 wait; the other places are for the records an action waits for, a permit's and an
  execution's. So few, because a permit's record is written after those ahead of it and must be on disk within the journal's
  bound, five seconds by default: a disk that takes more than about 39 ms for each sync can still be too slow behind them.
  A refusal without a place is answered as it would be otherwise and is **not recorded**: no journal record, no
  reference in the audit chain, and no attempt in the actor's history, so a rule that counts refusals counts too few then. It is
  counted (`/stats` `evidence_refusals_not_recorded`, by why; `mycelium_evidence_refusals_not_recorded_total{reason}`) and
  warned of once a minute. This holds at every door that records, a provider's included
  (`a_flood_of_refusals_leaves_room_for_a_permit`, `src/agent/http/ae_seam_tests.rs`).
- **A presenter's refusals are recorded up to a budget**, 600 in a minute at a gateway, all its doors together
  ([`evidence_refusals_per_minute`](../reference/configuration.md#evidence_refusals_per_minute); `0` for no bound). The presenter
  is who sent the request: the caller, or the bearer that relayed a signed decision, never the decider it names. Callers without
  an identity are one presenter. The first refusal past the budget is recorded with a line that says so; the others in
  that minute are answered and counted by presenter, and the presenter's next record says how many were left out. So a caller
  that floods its own refusals out of the record is named in it. A permit and an execution are always recorded.
- **Who was left out:** `GossipAgent::evidence_refusals_not_recorded`, and `refusals_not_recorded` in `GET /gateway/audit` (scope
  `audit:read`), name each presenter with its counts, by why, for a day after its last one. `/stats` has the totals and no names.
- **The table is bounded:** 4,096 presenters have a budget of their own. Those past them share one, so a flood of new names can use it
  up for other new names, never for a presenter that has a place already; a place is free again a minute after its last use, or
  a day where refusals were left out.
- **A provider's refusals are under no budget:** the caller's name comes there from the gateway that sent the call, and one gateway
  could spend another's. The room kept for permits holds there too.
- **Not bounded:** the size of the journal. Permits and executions are always recorded, a provider's refusals as fast as its disk
  takes them, and the journal is never rewritten.
- **Evidence:** the [what-is-proven](../operations/what-is-proven.md) ledger has no row for the journal on its own;
  its authority rows rest on it.

## Go deeper

- **Guide:** [20 § Wiring it up](../guide/20-authorising-actions.md#wiring-it-up) and
  [§ The two evidence profiles](../guide/20-authorising-actions.md#the-two-evidence-profiles).
- **Runbook:** [audit § 3a, A record by its hash](../operations/audit.md#3a-a-record-by-its-hash-the-spans-reference)
  and [§ 10, Evidence export](../operations/audit.md#10-evidence-export--what-a-gap-looks-like-to-the-consumer).
- **Design:** [`action-envelope-ae0.md`](../design/action-envelope-ae0.md) §5.
- **Code:** [`src/agent/evidence_journal.rs`](../../src/agent/evidence_journal.rs) (the profile) over
  [`src/agent/journal.rs`](../../src/agent/journal.rs) (the mechanism).
