## [2026-12-21] ingest | #995 — an audit slot holding anything but the node's record is held; a node-local head journal

- **Bug family:** "a slot whose content fails to read as valid is treated as absent, and absent as free" — the
  owner-signed-records rule's *absence fails closed*, missed at the one reader that allocates. `recover_chain_head`
  and `seal_and_write` read a planted value, undecodable bytes, a record naming another seq or node, and a tombstone
  as a free slot. Since #994 a seal `Superseded` by a planted value is still mirrored, so after a restart the next seal
  reused the `seq` and the sink held two validly signed records at one `seq`.
- **Decision (the lead, Promise Theory):** the node promises a sink consumer one record per `seq`; once it may have
  signed and offered a record at a `seq` it never signs another there. Every slot holding something else is held.
- **Review round 1 (#1073):** the held-slot rule still rested on the shared store — a store write lost at a crash (the
  seal does not wait for its WAL append), a tombstone swept by its own stamp (the deleter's choice), a pruned stream
  whose checkpoint a member removed. Ruling: a promise about the node's own signing rests on the node alone. The sink
  drain appends `(seq, hash)` to a node-local journal, fsynced, before it offers a record (the `authz.durable_epochs`
  precedent); recovery resumes past it and links to it. Without `[persistence]` the promise says nothing across a
  restart.
- **Round 2:** a store that lost its tail left the records after it unverified for good. In the node's own stream an
  empty slot at or below the journal's high-water is crossable, like a held slot; such a record is *linked across a
  gap* (`linked_across_gap`, renamed from `linked_across_held`), skips the hash-link check by design, and is counted —
  alert on it. The node's own prune tombstones below its newest checkpoint are not held.
- **Round 3:** a refused journal append poisons the writer and stops mirroring until a restart — visible as a one-time
  `error` and `/stats` `audit_head_journal_failed`; `/stats` `audit_linked_across_gap` is the count as last computed
  (start, and each segment-by-segment read). Follow-ups: #1074 (a doctor check), #1088 (reopen in place; flag only
  `JournalError::Failed`).
- **Pages touched:** [owner-signed-records](../owner-signed-records.md) (the audit-record row; the chain-head row:
  reuse closed, truncation not); `docs/operations/what-is-proven.md` (the row moved to proven);
  `docs/design/revocation-authority.md` (N-C's "garbage occupies nothing", superseded). The feature's own contract —
  `docs/operations/audit.md`, `docs/guide/deprecations.md` §245, `docs/features/audit-trail.md` — changed in #1073.
