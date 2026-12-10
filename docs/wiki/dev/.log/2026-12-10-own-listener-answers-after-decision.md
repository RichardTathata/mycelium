## [2026-12-10] ingest | #951: the vote-cost test's flake, a proposer's own listener answering after its node decided

- **Flake:** `consensus_vote_cost_tests::vote_sends_in_a_full_mesh_are_the_models` failed on CI at
  *"the proposer's own listener votes both forms"*, one ballot's two own frames short (g=3 and g=7, `individual`).
  Under load it also failed in the `group` arm: 6 of 58 runs locally, before the fix.
- **Cause, a model expectation wrong in one interleaving and not a product defect.** The proposer counts itself, commits on
  `⌊g/2⌋` remote votes and records the decided floor before returning. Its own listener answers the same `PROPOSE` from
  its queue. When that runs late, `claim` (`ballot > floor`) refuses, and the listener sends a refusal (`PromiseTerm` + `Nack`) to
  itself and no vote. A refusal at the decided ballot is the floor's rule. The test's settle did not wait for the proposer's own
  answer either.
- **Fix, in the test:**
  - the settle waits for the proposer's own answer, both vote forms or the `Nack` (`answers`, `answer`);
  - the model pins own votes `= 2 × (1 − own refusals)`.
  - A first version also waited for every member's late answer. It never settled in 5 of 200 runs during a load spike,
    with a remote frame lost on the way, so it was dropped. The residual is #953.
  - Fail-first: `consensus::hold_proposals` (test-only, an RAII guard with a `reached` count) holds a listener before its claim. The new test
    `a_proposers_own_listener_that_hears_its_proposal_after_the_decision_refuses_it` failed with CI's message on the
    old assertions.
  - After the fix: 199 of 200 under the same load, with no own-vote failure. The one failure is #953: a relay lost
    under load, with no writer drop. The settle's message now names the frames lost on each door.
- **Sibling (rule 1):** `Nodes::proposer_heard` in `consensus_votes_to_proposer_tests.rs` waited for both vote forms
  from members the quorum did not need. It now waits for an answer and returns the voters.
  `a_member_that_hears_the_proposal_after_the_decision_refuses_it_and_is_not_waited_for` failed first on the old wait.
  The relay test holds B, so A's relayed vote is the one the quorum needs.
- Pages: [testing](../testing/testing.md) § "A member can answer after the decision, with a refusal";
  `docs/design/consensus-votes-individual.md` §6.1; `docs/plans/post-360-hardening.md` §3.6.
