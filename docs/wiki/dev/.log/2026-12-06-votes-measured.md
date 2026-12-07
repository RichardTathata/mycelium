## [2026-12-06] ingest | #874 PR 1: what a phase-2 vote costs, measured

- New: `src/consensus_vote_cost_tests.rs`, built on three test-only hooks that no shipped build compiles:
  - a per-node tally of the frames a shard hands to writers (`agent::tasks::send_tally`);
  - a count of each `decode_verify` decode;
  - `consensus::TEST_VOTES_TO_PROPOSER`.
  It holds `vote_sends_in_a_full_mesh_are_the_models` (CI) and `measure_vote_cost_in_a_partial_mesh` (`#[ignore]`,
  by hand). The figures are in `docs/design/consensus-votes-individual.md` §6.
- **Full mesh:** the note's `(g − 1)²` sends per `Group` vote frame is exact; `Individual` costs 1. Correction: a
  ballot has `g` voters, not `g − 1`. The proposer's own listener votes over the wire.
- **Partial mesh, N = 30 and N = 64** (100 and 1 000 not measured): per ballot, `Individual` costs 0.25–0.5× `Group`
  when the electorate's in-degree is high, and **1.2–1.5× at 30 and 2.9–3.2× at 64** when it is low. Per remote frame
  the ratios are higher (up to 4.3×), because they leave out the proposer's own frames, which only `Group` pays for.
  In-degree in a fresh SWIM mesh is skewed toward the nodes that started first. The arms are unpaired, one run per
  cell, and the steady state was not measured. PR 3 (route pinning) comes before the default flips (PR 4).
- **Found:** a seed that every node bootstraps to receives no signal once de-pinning engages, so a ballot it proposes
  times out with 0 votes. Reproduced in #916's review at N = 14, and filed as #917. Added to
  `architecture/runtime-invariants.md` § Individual-scope routing; not changed here.
- **Review fixes (#916):**
  - The vote's scope is one code path in every build, and the hook is a predicate that is constant `false` outside
    tests.
  - The full-mesh end of a case is structural: admissions, shard entries and a per-frame `done|` marker. No quiet
    period.
  - Those conditions, and the figures, are read on one snapshot that holds at one instant. It is a double collect:
    two equal reads in a row of counters that only grow. A late vote, or a frame being handled, cannot be torn
    across it.
- Lesson: reading many monotonic counters one after another is not a snapshot. Read twice and keep the read only if
  the two agree, then compute everything from that read.
- Lesson: a "the target is a forwarding target with probability `k/(N − 1)`" model is wrong for a mesh minutes old.
  Measure the in-degree before reading a routing cost.
