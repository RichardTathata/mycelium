## [2026-12-13] ingest | the locality withdrawal is counted (ER38 R11-05's follow-up)

- `withdraw_own_locality` (`src/agent/lifecycle.rs`) — the one writer of this node's locality tombstone, called at
  start and by the watcher in `advertise_locality` (`grep -n "withdraw_own_locality(" src`: those two callers) — counts
  each withdrawal that writes on `TaskCtx::locality_withdrawals` (`SystemStats`, `/stats`,
  `mycelium_locality_withdrawals_total`), before applying the tombstone; a check that finds nothing live counts
  nothing. Its log line is rate-limited to once per 10 s per process, the capauthz warning's pattern (#971).
  `deprecations.md` §220 (a `SystemStats` literal gains the field).
- Detection, not prevention: the count is what makes a peer that keeps writing this node's locality key visible; the
  withdrawal itself is unchanged.
