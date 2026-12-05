## [2026-12-05] ingest | released docs corrected against the code at 2.41.0

A docs audit (PR #899's builder) found released docs that contradict the code at `d8d1e3cf`; each was checked against
the code first, and in each the code was right.

- **WASM host publish at the entry cap** is `507 store_full` (ER43, `mycelium-wasm-host/src/gateway.rs`), not
  `503 not written`; `503` is left for a write refused before anything was applied (an oversized line). Corrected in
  `docs/features/artifact-library.md`, both SDKs' `artifacts` module docs and their stubbed tests (a `507 store_full`
  case beside the `503`); the 2.41.0 CHANGELOG entry (which also said a `503` names "a newer value kept the key" —
  that is `409 superseded`) and deprecations §141 carry a dated post-release correction. Neither SDK branches on the
  status: both raise `ArtifactError` with the gateway's own `kind` and `status`.
- **Rule revisions on feature pages:** `prov.presence_floor` rev 5 with `reserved_name` (presence-bands), and
  `prov.demand_response` rev 4's `reserved_name` (demand-provisioning). Every other revision a feature page names is
  either current or a historical attribution ("revision N removed…"), checked against `src/rules.rs`,
  `mycelium-wasm-host/src/rules.rs` and `src/agent/guarantee.rs`.
- **`max_store_entries`** (`docs/reference/configuration.md`): `-32027` is a refused call mint's only; the
  fire-and-forget writers that call `apply_and_notify` directly (mailbox, overlay, capability, opacity, consensus,
  emergent groups, `sys/quorum/`) still gossip, and some append, a value the store refused.
- **ER9's "one definition"**: a dated correction on the 2.41.0 entry — `declared_electorate_min`,
  `detect_governed_group_conflicts` and `governed_group_statuses` keep their own reading (ER9-F1).
- **ER6-T's fourth form** (a replicated `Ack` lost to a running mirror, never repaired: a re-drain fires only on
  `mirror_gap`) named in `docs/features/tuple-space.md`, `what-is-proven.md` and `companions/tuple-space.md`.
- **ER3-F1's discriminator** named in `docs/features/destination-commit.md` and `TupleConsumer::operation_id`'s doc.
- **`StateMachine::state`'s doc** said the KV key is "the durable copy, always in sync": it is written at the
  buffered rung at most, can be refused at the cap, and any member can write it.
- **[lock-order](../concurrency/lock-order.md) row 83** gains the emergent-group membership task's `HeldKey` users
  (ER9-F2); **[owner-signed-records](../owner-signed-records.md)**'s line citations refreshed to `d8d1e3cf` — each
  mapped through the diffs since the line was written, then every one checked by the symbol it names (several were
  already stale before the last edit of their row, so the mapping alone was not enough).

Lesson: a line citation that a row's later edit carried along unchanged looks fresh to `git blame`. Verify a citation
by the symbol beside it, not by when its line was last touched.
