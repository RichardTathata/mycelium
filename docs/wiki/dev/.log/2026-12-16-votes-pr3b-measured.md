## [2026-12-16] ingest | #874 PR 3b, electorate routes measured (design note §8.10)

- **Result.** `vote_sends_with_electorate_routes_are_at_or_below_group_scope` (`#[ignore]`d, run by hand) ran every
  §8.6 cell on `main` after #1016. **Every measured cell passes its criterion except Undialable's send criterion**,
  not met by 48 sends of about 21 700 (0.2 %, within one flood's per-frame variance of about ±5 sends); its copy count,
  which measures #1016's promise directly, passes. **4 scope arms are not measured**, each loss explained by counted
  drops. A routed vote costs about one send plus about one warm-up `Ping` per voter and proposer: 4.1–14.4 sends a ballot
  against 512–4 036 at the group's scope (N = 30 and 64, both placements, 1 and `g` in flight, sparse ballots, a 122 s
  run). TLS at g = 7 cost 74.1, not ~14: handshakes outlasted phase 1 and votes flooded (4.64 route floods a ballot).
  Cap, many groups (five groups a node, 22 refusals), restart (direct again 8 s after the proposer was back), cluster and
  the roster control (no route) pass.
- **Lessons:**
  - **A criterion whose margin is smaller than the noise of what it compares cannot decide.** Undialable's "≤ no-route +
    one copy a vote" compares two full floods whose reach varies by about 30 sends a frame across a run. The miss is
    recorded as a miss (the user's decision: no tolerance after the fact), and the promised quantity is counted directly
    beside it.
  - **A fault must be the cell it claims.** Three failures paused every node's dial, the relays' too, so relays stopped
    reaching the proposer; a later "pass" had one voter never undialable (a pause acts only inside a new connect, so a
    connected writer must be evicted). Assert the cell's precondition (here, ≥ 5 non-voters with a connected writer to
    the proposer) and fail setup loudly when it does not hold.
  - **"Not measured" needs a tight rule:** a shortfall is explained only by counted drops, never by hop-budget relays
    (background traffic spends them too); the subject arm must be measured. A planted silent drop of one routed vote
    passed as "not measured" under the loose rule and fails under the tight one.
  - Pair arms that share configuration on one mesh, and interleave them per ballot when the margin is small. An
    electorate member needs `[persistence]`, and under `[tls]` each node its own root.
- **Open, outside the row** (`docs/operations/what-is-proven.md`): an undialable proposer whose inbound forwarding is
  mostly its own voters lost votes at any scope (18 at `Group` scope, 16 with routes; ballots committed), *inferred*;
  at g = 15 > k a last-placed electorate paid 4 % more unrouted than at scope (one pair).
- **Test-only hooks:** `consensus::TEST_ROUTE_CAP`, `writer::TEST_DIALS` and `TEST_CONNECT_PAUSE_FROM_MS` (per source and
  peer), a `copy|originated|relayed` tally in `run_gossip_shard`, `ElectorateRoutes::{peers, clear}`.
