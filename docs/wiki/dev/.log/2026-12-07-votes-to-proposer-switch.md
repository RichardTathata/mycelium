## [2026-12-07] ingest | #874 PR 2: phase-2 votes to the proposer, behind a switch

`GossipConfig::consensus_votes_to_proposer` (off by default; `deprecations.md` §197) makes a node's listener send both
phase-2 vote forms `Individual(proposer)`. Pages changed: [runtime-invariants](../architecture/runtime-invariants.md)
§ Individual-scope routing (the switch changes a vote's address, not its forwarding),
[acceptor-model](../testing/acceptor-model.md) § Votes addressed to the proposer.

Durable knowledge:
- **The slot model's state counts do not move with votes addressed to the proposer** (`acceptor` 7,842,599,
  `reuse_after_lapse` 3,311,813, `reuse_after_release` 4,148,304, every reachability property reached). Two proposers
  never reach phase 2 at one ballot — one promise per ballot, intersecting quorums — so a vote delivered to the other
  proposer never counted. The broadcast delivery was an over-approximation that bought no traces.
- **A cross-group proposer in none of its groups hears votes only with the switch.** A vote at a group's (or groups') scope is
  admitted only where the local boundary holds the group, so such a proposer used to time out with no votes;
  `Individual` admission does not depend on the boundary. (A group proposal from outside the roster is refused
  `NotAMember` before it is sent, so only the cross-group case gains.)
- PR 1's test-only hook (`TEST_VOTES_TO_PROPOSER`) is gone; the measurement runs its `Individual` arm through the
  switch.
