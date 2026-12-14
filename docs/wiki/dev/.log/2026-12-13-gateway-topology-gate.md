## [2026-12-13] ingest | The gateway applies the node's topology gate (§224)

Closes the "no HTTP route applies the gate" item of `2026-12-13-docs-locality.md` (branch `gateway-topology-gate`).

- **One source of truth.** The gate's policy comes only from `GossipConfig::topology_policies[group]`. The library
  reads it in `ConsensusHandle::group_propose` (`src/agent/consensus_handle.rs`); the gateway now reads it in
  `overlay_make_engine(ctx, group)` (`src/agent/http/overlay.rs`), which delegates to the same constructor
  (`helpers::make_consensus_engine_ctx`). `overlay_group_propose` passes `Some(group)`; the cluster and cross-group
  paths pass `None`, as `cluster_propose` and `cross_group_propose` do.
- **The proposer's self-vote carries its locality into the gate** (`ConsensusEngine::self_locality`, inserted into the
  voter map before the first ballot, `src/consensus.rs`). The gateway engine had `self_locality: None`; a policy
  without it would have counted the proposer as no domain, a stricter gate than the library's. Both are now set.
- **The refusal costs `max_ballots × phase1_timeout`** (15 s on the routes' default config): a quorum that fails the
  gate waits out each ballot for a further voter before ending `TopologyUnsatisfied`.
- **Still not built:** a `CapabilityGroupDef.topology_policy` reaching the gate (either door); `prefer_shared_depth`.
