## [2026-12-26] ingest | A proposal that ran out of ballots reads the slot before it answers (#877, #882)

Contending proposers pre-empt one another through all three ballots in a fraction of a second and answered `Timeout`,
without looking whether the slot had been decided meanwhile, for their own value too. Built as decided on 2026-12-22:

- **The engine reads the slot once the ballots are spent** (`ConsensusEngine::settle`, for `propose_receipt` and
  `cross_propose`; not for a carry). It waits only when the last ballot was refused in the prepare phase or at the node's
  own acceptor, for at most `min(phase1_timeout, ConsensusConfig::decision_wait)`.
- **Its own proposal, committed by a rival, is `Committed`**: the slot's live top is this proposal's envelope, token and
  window included, and this node's own acceptor accepted it during the proposal (#1116's rule, now the engine's). The same
  value in any other envelope is `AlreadyDecided`: a renewal keeps its decision's identity, so the identity is not enough.
- **`LockService::lock` tries again after a contended `Timeout`**, with one value for all its tries, so a decision that
  lands for an earlier try is renewed and not waited out as a stranger's lease.
- **Found on the way:** a refusal inside the loop compared the live decision with the value the proposal carried by then.
  A proposer that had adopted a rival's value was told `AlreadyDecided`, "decided for your value", when the rival won.
- **#1125** (a seat claim whose own attempt a rival committed) and **#1127** (a policy decided after a `Timeout`) are cured
  by the same reading; the second also needs `consensus::decided_from_here` when it is called again.

**Measured, 120 elections by every member at once:**

| | 3 members: a `Timeout` / no leader | 5 members: a `Timeout` / no leader |
|---|---|---|
| before | 120 / 42 | 120 / 70 |
| this change | 57 / 44 | 64 / 61 |
| waiting after a refused vote too (not built) | 36 / 36 | 58 / 58 |
| a refused proposer standing back while its acceptor is promised to a rival, at most 500 ms (not built) | 6 / 5 | 8 / 8 |

A member told `Timeout` in a round nobody won now hears it after about 5 s, where it took 0.2 s.
**Not built:** the last two rows. Pages: `acceptor-model.md`, `docs/features/consensus-electorates.md`, guide 04,
`docs/operations/diagnostics.md`.
