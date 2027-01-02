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
  every decision that lets an action run is journalled, fsynced, before the action is dispatched. A refusal lets none run: it
  is answered at once, and its record follows. The promise holds under `EvidenceProfile::Strict`; under
  `Lenient` a dispatch proceeds without the acknowledged record, so the report reads the guarantee `not_configured`
  and a profile that requires it refuses the node
  ([§223](../guide/deprecations.md#223-a-lenient-evidence-journal-no-longer-reads-as-enforcing-aerecorded_before_dispatch-2430),
  [§254](../guide/deprecations.md#254-a-refusal-is-not-always-recorded-under-a-flood-it-is-answered-and-counted-300-1079)).
- **A record says why, as the caller was told**: the evaluator's `reason`, and in `errors` what it could not establish. A revoked mandate is a `deny`, and the reason names it.
  Of `errors` it keeps at most 16 lines of 256 bytes and says how many more there were; a character that does not show is written as its number
  (`the_record_of_a_mandate_that_does_not_stand_says_why`, `the_errors_on_a_record_are_bounded_and_show_every_character`,
  `src/agent/action_evaluator.rs`). What an evaluator of your own puts in them is in the journal: no argument's value, and no policy text.
- **Not built:** evidence does not survive the loss of the node's disk (the journal is node-local by design), and the
  chain's reference proves a record matches its hash, not that every decision was recorded or exported: what a consumer sees
  of a gap, and what only the node's counters show, is in
  [audit § 10](../operations/audit.md#10-evidence-export--what-a-gap-looks-like-to-the-consumer).
- **A slow disk is seen**: an append that waited over a second is counted and logged (`/stats` `evidence_slow_appends`,
  `mycelium_journal_slow_appends_total{journal}`), and so is one the journal stopped waiting for (`evidence_append_timeouts`,
  `mycelium_journal_append_timeouts_total{journal}`), each with what held it: the disk, or a process with no thread or CPU for
  the journal (`held_by`, `evidence_waits_not_the_disk`; "disk" is the time inside the write and sync calls). The write and its sync run on a thread of the blocking pool, so a disk
  that does not answer holds no worker of the runtime, and a permit is still never answered before its record is on disk
  (`a_sync_that_waits_leaves_the_worker_free_and_the_append_unanswered`, `src/agent/journal_repair_tests.rs`).
- **A record counts only in the file a start will read.** Where the journal's file is moved away, or another put in its place, while the node
  runs, the next append is refused and so is every later one until a restart. So do not rotate it under a running node; read it
  with `read_evidence_journal_from`. A copy that shortens the file in place (`copytruncate`) is not noticed.
- **The file is the node's user's alone** (mode 0600, where the platform has modes; set again at each start), so whatever reads it from disk runs as that user
  ([who else can](../guide/deprecations.md#298-what-a-node-keeps-on-disk-is-its-own-users-alone-to-read-300)).
- **After a crash the start cuts away what was never finished**, and only that: a frame cut short, or a part of the last write that never reached
  the disk. No decision had been answered on it. The node says so in its audit log, one record with the target `journal/cut/ae/journal`
  that names the place and the length. Any other damage refuses the start, by record and place. The one case it cannot tell from a crash:
  [the disk loses the last write after it was acknowledged](../operations/what-is-proven.md#journal-last-group-zeroed).
- **Records that wait together share one sync.** The writer takes those already waiting behind the one it has, at most 256 or about
  1 MiB, and waits for none. A decision is answered after the sync that holds its record, as it is alone. One failed write or sync refuses
  every decision whose record was in it, and the journal takes no more until it is opened again
  ([the measurement](../operations/what-is-proven.md#journal-group-commit)).
- **A flood of refusals does not stop the permits.** At most 32 refusals wait for the disk at a time, at all doors together, a
  provider's included; what else waits is not counted for that. One more is answered as it would be otherwise and is **not
  recorded**: no journal record, no reference in the audit chain, no attempt in the actor's history, under either profile. It is
  counted (`/stats` `evidence_refusals_not_recorded`; `mycelium_evidence_refusals_not_recorded_total{reason}`) and warned of
  once a minute. So few, because the permits need the rest of the queue, and because these are what a crash can lose unseen. A permit
  behind all 32 waits for two syncs at most, the one under way and its own, and they have to be done
  within [`evidence_ack_timeout_ms`](../reference/configuration.md#evidence_ack_timeout_ms).
- **A presenter's refusals are recorded up to a budget**, 600 in a minute at a gateway, all its doors together
  ([`evidence_refusals_per_minute`](../reference/configuration.md#evidence_refusals_per_minute); `0` for no bound). The presenter
  is who sent the request: the caller, or the bearer that relayed a signed decision, never the decider it names. Callers without
  an identity are one presenter. The first refusal past the budget is recorded with a line that says so; the others in
  that minute are answered and counted by presenter, and the presenter's next record says how many were left out. So a caller
  that floods its own refusals out of the record is named in it. A permit and an execution are always recorded.
- **Who was left out:** `GossipAgent::evidence_refusals_not_recorded`, and `refusals_not_recorded` in `GET /gateway/audit` (scope
  `audit:read`), name each presenter with its counts, by why, for a day after its last one, **or until the node restarts: the counts are in
  memory**. `/stats` has the totals and no names. At `point` `provider` the name is what the gateway that sent the call says, and any
  member can be one.
- **The table is bounded:** 4,096 presenters have a budget of their own. Those past them share one, so a flood of new names can use it
  up for other new names, never for a presenter that has a place, which it keeps for a minute after its first refusal in it, or a day where
  refusals were left out. A caller that comes back after its minute can find the places taken.
- **A provider's refusals are under no budget:** the caller's name comes there from the gateway that sent the call, and one gateway
  could spend another's. They count for the 32 places, and in a table of their own, so the names one gateway makes up take no place from the
  callers of another.
- **What a budget does not hold back:** many presenters together, 4,096 of them with 601 records a minute each; and a rule that counts
  an actor's refusals counts recorded ones, so for a caller in the shared budget it may never reach even a low threshold.
- **Refusals can still be hidden on purpose, for a short time.** A presenter within its budget, many of them, or a gateway that sends
  a provider what it will refuse, can keep the 32 places taken for as long as the disk needs to write them, and refusals that come then,
  another caller's too, leave no record. Whoever is **permitted** often enough can do it as well: a place comes free only
  when the group that holds its record is on disk, and his records fill the groups, and no budget is on permits. The counts say whose were left out, and the journal whose took the places.
- **A refusal just answered can be missing after a crash**, or after a shutdown that ran out of time: up to 32, whose records had not
  reached the disk. Nothing shows it. A permit is never missing so: its action waits for the record.
- **While the evidence disk does not answer, a stop takes its full bound** (5 s by default): it waits for the refusals whose records are
  still to be written.
- **A flood of permits still stops permits**, and so does a flood at a door under the `observe` profile, which lets run what it
  records as refused: both kinds of record are waited for, and take their places like any permit.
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
