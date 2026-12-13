## [2026-12-13] ingest | the locality withdrawal is counted (ER38 R11-05's follow-up)

- `withdraw_own_locality` (`src/agent/lifecycle.rs`) — the no-locality withdrawal, called at start and by the watcher
  in `advertise_locality` (`grep -n "withdraw_own_locality(" src`: those two callers), through `withdraw_locality_at` —
  counts each tombstone the store reports **applied** on `TaskCtx::locality_withdrawals` (`SystemStats`, `/stats`,
  `mycelium_locality_withdrawals_total`); a check that finds nothing live, or a tombstone a higher-stamped copy beat
  under LWW, counts nothing (#979's review). It is not the key's only tombstone writer: the shutdown sweep of
  `cap/{self}/` (`shutdown_with_timeout`) tombstones it too, uncounted, intended — that is the node retracting its own
  state at shutdown, not withdrawing a stale record. Its log line is rate-limited to once per 10 s per process, the capauthz warning's pattern (#971).
  `deprecations.md` §220 (a `SystemStats` literal gains the field). The owner-signed-records row for the key now
  names the counter as the no-locality case's detection.
- Detection, not prevention: the count is what makes a peer that keeps writing this node's locality key visible; the
  withdrawal itself is unchanged.
