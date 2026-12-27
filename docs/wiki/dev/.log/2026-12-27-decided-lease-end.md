## [2026-12-27] ingest | A leader and a log group's consumer stop with the lease that was decided (#1201)

Found by reading in the review of #1199; both older than it. `lease_deadline` (`src/consensus.rs`) is now the one rule for when
the holder of a leased decision must stop: a lock's guard, a `Leadership`, the log-group consumer.

- **A leader could not see the end of its lease**, which can be an earlier call's. `Leadership` carries it; the elect route
  answers a duration counted from the request's arrival, which a client adds to the moment it sent the request.
- **The consumer checked its claim every 10 s and at each entry it handed on.** The hole was a renewal that outlasted the lease and
  then won the claim again: the task went on from its position in memory. It ends at the lease's end now, a renewal in flight or not.

Pages: `runtime-invariants.md`, guide 04, `docs/features/consensus-electorates.md`, `deprecations.md` §286.
