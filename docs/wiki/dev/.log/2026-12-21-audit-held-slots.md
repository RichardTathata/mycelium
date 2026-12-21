## [2026-12-21] ingest | #995 — an audit slot holding anything but the node's record is held; a node-local head journal

- **Bug family:** "a slot whose content fails to read as valid is treated as absent, and absent as free" — the
  owner-signed-records rule's *absence fails closed*, missed at the one reader that allocates. `recover_chain_head`
  and `seal_and_write` read a planted value, undecodable bytes, a record naming another seq or node, and a tombstone
  as a free slot. Since #994 a seal `Superseded` by a planted value is still mirrored, so after a restart the next seal
  reused the `seq` and the sink held two validly signed records at one `seq`.
- **Decision (the lead, Promise Theory):** the node promises a sink consumer one record per `seq`; once it may have
  signed and offered a record at a `seq` it never signs another there. Every slot holding something else is held. Not
  the alternatives (a consumer that reconciles; not mirroring a superseded record, which then exists nowhere).
- **Round 1 of #1073's review** showed the held-slot rule still rested on the shared store: a store write lost at a
  crash (the seal does not wait for its WAL append, and mirrors at once), a tombstone swept by its own stamp — which
  the deleter chooses, so an old record's tombstone can be swept at once — and a pruned stream whose checkpoint a
  member removed all left an empty slot, read free. The lead's rule: a promise about the node's own signing rests on
  the node alone. So the sink drain appends `(seq, hash)` to a node-local journal, fsynced, before it offers a record
  (the `authz.durable_epochs` precedent), and recovery resumes past it and links to it. Without `[persistence]` the
  promise says nothing across a restart.
- **The chain stays linear:** the record after a superseded seal links to the superseded record (in memory, and after
  a restart through the journal), so the sink's export is one chain; the node's own stream reads it as *linked across
  a held slot* — signed by the node, every slot between held — counted apart, every other link check strict.
- **What changed:** `Slot { Free, Record, Held }`, `first_free` (bounded: 256 runs recorded per look-ahead, the rest
  counted) and `HeadJournal` in `src/agent/audit.rs`; the run lists capped at 1 024 with an overflow count; held slots
  counted anywhere in the stream at recovery (not the node's own pruned tombstones below its anchor). A superseded
  seal now happens only in the race between the seal's choice of slot and its write (test hook
  `audit::test_hooks::PLANT_BEFORE_WRITE`).
- **Pages touched:** [owner-signed-records](../owner-signed-records.md) (the audit record row, and the chain-head row:
  reuse closed, truncation not); `docs/operations/audit.md` (§1, §4, §6, §10), `docs/guide/deprecations.md` §225 and
  §245, `docs/features/audit-trail.md`, `docs/operations/what-is-proven.md` (the row moved to proven),
  `docs/design/revocation-authority.md` (N-C's "garbage occupies nothing").
