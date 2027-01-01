## [2027-01-01] ingest | a node decides by its own clock

- **A floor of other nodes' stamps under a clock is a door.** The HLC follows them so that writes have an order. Read as the time by which mandates end, it let
  whoever chooses a stamp choose the time. `Hlc::decision_now_ms` is the node's own highest wall reading now (`mycelium-core/src/decision_clock.rs`).
- **"What time is it" is three questions.** What ends: the highest reading. What begins, and what is issued: the wall clock as it is, or a clock that stands
  ahead makes what it issues last longer. What may be forgotten: as an end, but not in the two hours after a leap, or a clock that is wrong for a moment takes the memory
  of used and revoked grants with it. `Hlc::moment` answers all three from one reading.
- **A memory that refuses when it is full cannot wait.** Held back for two hours after each silent day, the windows of calls and tokens ran full at a tenth of the
  rate they are made for (found in review). What came after the leap goes as it ends: `Moment::may_forget`. It rests on what is held lasting less than the two hours,
  so a grant's memory, for which that is not so, waits; no table of grants refuses.
- **A journal that drops entries says by when** (`Dropped`), or a start after the clock was set back takes what was dropped for alive.
- **A test that passes for the wrong reason:** the tests of revocations ended their work by this clock and not by the revocation (#1242).
- **History windows are counted back from the clock that dates their entries.** Counted from the highest reading after a clock was ahead, a limit would
  have seen none of them.
- Pages: `docs/guide/deprecations.md` §312, `docs/operations/confined-fleet.md`, `docs/operations/observability.md`, `docs/operations/what-is-proven.md`.
