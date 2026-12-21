## [2026-12-21] ingest | #995 — an audit slot holding anything but the node's record is held, never sealed at

- **Bug family:** "a slot whose content fails to read as valid is treated as absent, and absent as free" — the
  owner-signed-records rule's *absence fails closed*, missed at the one reader that allocates. `recover_chain_head`
  and `seal_and_write` read a planted value, undecodable bytes, a record naming another seq or node, and a tombstone
  as a free slot. Since #994 a seal `Superseded` by a planted value is still mirrored, so after a restart the next seal
  reused the `seq` and the sink held two validly signed records at one `seq`.
- **Decision (the lead, Promise Theory):** the node promises a sink consumer one record per `seq`; once it may have
  signed and offered a record at a `seq` it never signs another there. It cannot tell from a slot holding something
  else whether it did, so every such slot is held. Not the alternatives (a consumer that reconciles; not mirroring a
  superseded record, which then exists nowhere).
- **What changed:** `Slot { Free, Record, Held }` and `first_free` in `src/agent/audit.rs` are the one rule recovery
  and the seal both use; recovery moves the head past the contiguous occupied run after it; held slots are counted
  (`/stats` `audit_held_slots`) and logged at `start()`. `audit.sink` rev 3. A superseded seal now happens only in the
  race between the seal's choice of slot and its write (test hook `audit::test_hooks::PLANT_BEFORE_WRITE`).
- **Residual:** a tombstone that ages out before a restart leaves an empty slot, which reads free.
- **Pages touched:** [owner-signed-records](../owner-signed-records.md) (the audit record row);
  `docs/operations/audit.md` (§1, §4, §6, §10), `docs/guide/deprecations.md` §225 and §245,
  `docs/features/audit-trail.md`, `docs/operations/what-is-proven.md` (the row moved to proven),
  `docs/design/revocation-authority.md` (N-C's "garbage occupies nothing").
