
## [2027-01-01] ingest | 3.0: a node that set its files aside votes no more

#1246. `quarantine` moved a voter's memory aside and started it as one that never voted; the documentation forbade that for an empty store while the
library did it itself. One flag, read where a forgotten promise was already withheld (`acceptor_guard::withheld`), covers every promise, acceptance
and proposal. Two places it did not cover: the manifest a retired electorate's member reports to the successor, and the electorate's own steps.

- The mark comes before the move, in a file of its own. The moved files are no mark: people clean them up.
- A silent voter is safe, an empty answer is not: "nothing accepted" is a statement others count.

Pages: `docs/operations/{deployment,diagnostics,crown-jewel}.md`, `docs/features/persistence.md`, `docs/design/consensus-electorate.md` §8.5,
`docs/guide/deprecations.md` §310.
