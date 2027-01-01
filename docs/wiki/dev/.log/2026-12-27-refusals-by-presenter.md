## [2026-12-27] ingest | a presenter's refusals are recorded up to a budget

- **#1079, second half.** `RefusalRate` (`src/agent/refusal_rate.rs`): 600 refusals in a minute for each presenter at a gateway. What is left
  out is counted by presenter, and the presenter's next record says how many.
- **The budget is of who sent the request.** A signed decision's refusals are decided under its decider's name and spent from its
  relay's budget; otherwise one bearer could use up another's.
- **Leaving records out gives a flooder a way to hide its own refusals.** So the count names it, in the journal and to a reader with
  `audit:read`; `/stats` is public and has totals only.
- **A table of names needs a bound that inventing names cannot spend.** Past 4,096 new names share one budget; a name that has a place
  keeps it.
- It does not keep one presenter from taking the 32 places for a moment: the budget is for a minute, the places are for the disk.
- **A table with a bound is a thing to be filled**: names that had no budget took places in it, and a member gateway chooses them. Whoever is
  not under the bound does not belong in the table (the review, M1).
- **A budget for a minute needs a clock that does not go back** (M2).
- A provider's refusals are outside: the caller's name there is the sending gateway's word.
- Pages: `docs/features/evidence-journal.md`, `docs/operations/audit.md`, `docs/reference/configuration.md`, `docs/guide/deprecations.md` §254.
