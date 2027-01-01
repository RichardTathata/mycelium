## [2027-01-01] ingest | a proposer compares clocks before it proposes

- The end of a lease is a time inside the value, so no rule on an entry's stamp reaches it. Found by a probe after [the rule on stamps](2027-01-01-no-entry-from-far-ahead.md).
- **Why the proposer and not the acceptor refuses:** a proposer accepts its own envelope, so a later one must carry it; acceptors that refuse it then stop the slot.
- Whose envelope it is decides, not `Phase1Choice::Keep`: its own value, until its own acceptor has it (`ConsensusEngine::asks_clocks`).
- The end is fixed when the proposal begins, so the clock is looked at again before the vote (`clock_still_fits`).
