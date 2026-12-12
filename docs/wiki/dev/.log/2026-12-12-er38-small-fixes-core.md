## [2026-12-12] ingest | ER38, the core half: four small fixes and the pin of D5

Engineering-review row ER38 (`docs/plans/external-engineering-review-2026-11-26.md`), split into two PRs by size: this
one the core crate (R7-04, R9-05, R10-10, R11-05, R12-05); the companions and the `fluid_pipeline` example in the
other (R6-07, R9-04, R9-07, R9-11, R11-12, R11-13, R12-07, R13-06, R14-05, R14-06).

- **R7-04** — a mailbox drain awaited to completion before the watcher read its cancel: a watcher blocked on a full
  receiver kept delivering after its handle dropped, and through shutdown. `mailbox_task` races each drain against
  both (`drain_or_stop`); both awaits in `drain_prefix` are safe points (send before tombstone; an acked event dropped
  un-sent releases its key). Enumerated: `grep -n "drain_prefix(" src/agent/mailbox.rs` — the three calls, all in
  `mailbox_task`, shared by the in-process and acked sinks.
- **R9-05** — `SpanCollector::collect` reads the journal first, so an error takes nothing. `collect` is the only reader.
- **R10-10** — quorum evidence was written only on the receive path. The five local-delivery sites in `ops.rs`
  (`grep -n "deliver_locally(" mycelium-core/src/ops.rs`: `emit_signal`, `emit_signal_control`, `emit_request`,
  `emit_signal_ordered`, `emit_signal_async`) now go through `deliver_here`, which writes it for any signal this node
  admits, a claimed reply included. Evidence goes through `apply_quorum_evidence`, `append_evidence_off_caller` and
  `gossip_evidence`, the same helpers the receive path now calls. A relay still writes none.
- **Sibling, routed elsewhere:** `watch_capabilities` has R7-04's shape (ER35, #969).
- **R11-05** — with no locality configured, the node withdraws its own `cap/{self}/locality/self` at start **and
  whenever one lands later** (review round 1: without persistence, the stale copy comes back from a peer after
  start). It uses a watcher on the key, with a tombstone stamped after the record (whose stamp can be ahead of a
  fresh run's clock). Shutdown was already covered by the `cap/{self}/` sweep (the reverify's "retracts only when
  configured" missed it).
- **R12-05 / D5** — doc comments corrected (`AgentPolicy::max_turns`, `Policy::max_turns`, the strength-report clause);
  pinned by `max_turns_n_makes_turn_n_the_final_answer` (both doors) and the guardrails clause test. No behaviour change.
- Pages touched: `dev/architecture/runtime-invariants.md` (where evidence is written), `dev/owner-signed-records.md`
  (the locality row). Outside the wiki: `docs/features/{mailbox,span-export,signal-mesh,guardrails}.md`,
  `docs/reference/configuration.md` (`locality_path`), `deprecations.md` §213, `CHANGELOG.md`.
