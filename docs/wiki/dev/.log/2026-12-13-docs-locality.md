## [2026-12-13] ingest | Topology locality: a feature page, and what is not built

The rule-5 gap #979 named (locality had no feature page), closed in one docs-surface PR (`docs-locality`).

- **What reads `cap/{node}/locality/self`** (via the `peer_localities` cache, `mycelium-core/src/store.rs`): the
  `_with_locality` resolve and wiring calls (`src/agent/wiring.rs` `locality_depth`, `apply_locality_pref`), and the
  ordering of `epidemic_extra_peers` non-members for a group-scoped frame (`src/agent/tasks.rs`). The Hard topology
  gate does **not** read the KV record: it reads the locality each voter puts in its own bound vote, `VoteForValue` (`src/consensus.rs` `collect_one_ballot`); the
  legacy `VoteWithLocality` is sent only for a proposer predating `VoteForValue`, and an upgraded proposer ignores it.
  The gate compares the one segment at `spread_depth`, not the prefix: `["eu","az1"]` and `["us","az1"]` are one domain at depth 1.
- **Not built, found while writing the page:** `GroupTopologyPolicy::prefer_shared_depth` has no reader (its doc
  comment claimed it biased fan-out and leader selection), so `Soft` enforcement has no effect; a
  `CapabilityGroupDef`'s `topology_policy` (the unit file's `[[group]] topology_policy`) is gossiped but never reaches
  `ConsensusEngine::topology_check`, which gets only `config.topology_policies[group]` (`group_propose`);
  `cluster_propose` passes no policy, and no HTTP route applies the gate (`overlay_make_engine` builds its engine with
  `topology_policy: None`, so the gateway's `409 topology_unsatisfied` arms cannot answer; a gateway fix is its own PR).
  No multi-node test runs locality-aware resolution or the Hard gate end to end.
- **Found, not changed (for the lead):** `ae.recorded_before_dispatch` resolves `Enforced` for an evidence journal of
  either profile, but under `EvidenceProfile::Lenient` a dispatch proceeds when its record could not be established
  (full queue, failure, lost ack). Every append fsyncs under both profiles; the gap is the proceed, not the fsync.
