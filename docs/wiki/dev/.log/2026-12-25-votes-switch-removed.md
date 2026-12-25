## [2026-12-25] ingest | the votes-to-proposer switch and the second vote form are removed (3.0.0, #874)

- `consensus_votes_to_proposer` is gone; `ConsensusEngine::phase2_vote_scope` applies the 2.44.0 rule on every node
  (`deprecations.md` §TBD-votes). Nothing else changed address: a plain group, and an electorate larger than `k` with no
  direct route, still vote at the group's scope.
- `VoteWithLocality` had one sender (the listener, after `VoteForValue`) and no reader: `collect_one_ballot`,
  `cross_propose_inner` and the certificate check read `VoteForValue` alone, and the Hard topology gate takes the
  locality from it.
- **A `ConsensusMsg` variant's number is its place in the enum.** Deleting one from the middle renumbers every later
  message, so the place is held by `Retired4`, which `decode_consensus_msg` answers `None` for.
- **A removed setting is refused, an unknown one is warned about** (`GossipConfig::REMOVED_SETTINGS`): an unknown key may
  be a newer release's, a removed one is known. Add the next removed setting to that table.
- The vote-cost measurement keeps its scope arm through the test-only `TEST_VOTES_AT_PROPOSAL_SCOPE`. The figures in the
  design note count two frames a vote.
