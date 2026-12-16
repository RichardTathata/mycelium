## [2026-12-16] ingest | #874 PR 4: votes to the proposer by default, only where measured cheaper

`GossipConfig::consensus_votes_to_proposer` is `true` by default from 2.44.0 (`deprecations.md` §229, with §197 and
§227 amended to point to it; design note §9). The maintainer's decision of 2026-12-16 narrowed what it does: a vote
goes `Individual` to the proposer only for a `Cluster` or `Groups` proposal, or a `Group` proposal of a verified
electorate the voter holds; a plain group's vote stays at the group's scope. The one place the scope is chosen is
`ConsensusEngine::phase2_vote_scope` (`src/consensus.rs`). Pages changed: [runtime-invariants](../architecture/runtime-invariants.md)
§ Individual-scope routing.

Durable knowledge:
- **Send `Individual` only where something carries it cheaper.** Routes open for verified electorates only (#1016),
  so a plain group's `Individual` vote floods, and in a partial mesh it measured dearer than the group's scope (§6.2,
  §8.10's no-route arms). §6.4's precondition for the flip ("no electorate pays more than today") holds only where a
  route can hold. The choice is the voter's alone: the proposer counts a vote whatever its scope, so differing views
  (a voter that has not adopted the electorate; a genesis ballot, voted before anyone holds it) still commit.
- **"Where a route can carry the vote" reuses the routes' own tests** (#1003's review, round 2): an electorate's vote
  goes `Individual` only when `electorate_routes::group_fits(g, k)` or `ElectorateRoutes::direct_otherwise(proposer)`
  holds, so an electorate larger than `k` keeps the group's scope unless the proposer is already a target or pin. The
  direct-route clause matters: in a full mesh `k = N − 1`, so an electorate of every node has `g > k`, and only the
  clause keeps its one-send votes. A proposer's own listener addresses its vote to itself.
- **A `GossipConfig` field must not carry a field-level `#[serde(default)]`.** The struct is `#[serde(default)]`, which
  fills a missing key from `GossipConfig::default()`; a field-level one fills it from the type's default, so a `bool`
  that defaults to `true` reads `false` from a file that never names it. `an_empty_configuration_file_is_the_default_configuration`
  (`mycelium-core/src/config.rs`) now holds every field; the attribute is gone from `consensus_votes_to_proposer` and
  `consensus_record_acceptance_group`.
- **A test written for the old behaviour pins it.** `test_individual_consumers_over_random_partial_meshes` pins the
  switch off; PR 1/2's tests that sent votes `Individual` on a `Group` proposal now declare it an electorate, and the
  cost harness's roster control forces the plain-group `Individual` address with a `#[cfg(test)]` hook.
- **The default has stated degraded cases.** For a verified electorate, a proposer its voters cannot dial costs about
  1.7× the group scope's sends (§8.10, unpaired), and a full route set about 4 % more (the Cap cell).
