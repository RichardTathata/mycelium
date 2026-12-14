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
  **It matters only for a proposer that runs no consensus listener:** a node's own listener votes too, and its
  `VoteForValue` carries the listener engine's locality and replaces the proposer's self entry in the voter map
  (`src/consensus.rs`, the vote arm of `collect_one_ballot`). `the_gateway_self_vote_carries_this_nodes_locality_into_the_gate`
  is the no-listener case (two nodes, the proposer listening to nothing), seen failing with `self_locality` forced to
  `None`; the single-node test did not catch that plant (independent review, mutation).
- **Test harness lore:** a peer named in `bootstrap_peers` is in `peers()` before its connection carries a frame, so
  "the nodes met" polled on `peers()` is trivially true; a membership write sent in that window waits for
  anti-entropy (30 s by default). Poll on a re-written probe key landing on the other node instead. Seen with
  `locality_path` set on both nodes, where start is slower; `consensus_pair`'s `peers()` poll has the same gap.
- **The refusal costs `max_ballots × phase1_timeout`** (15 s on the routes' default config): a quorum that fails the
  gate waits out each ballot for a further voter before ending `TopologyUnsatisfied`.
- **Still not built:** a `CapabilityGroupDef.topology_policy` reaching the gate (either door); `prefer_shared_depth`.
