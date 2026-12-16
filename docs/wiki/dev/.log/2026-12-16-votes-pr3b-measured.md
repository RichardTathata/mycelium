## [2026-12-16] ingest | #874 PR 3b, electorate routes measured: every §8.6 cell (design note §8.10)

- **Result.** `vote_sends_with_electorate_routes_are_at_or_below_group_scope` (`#[ignore]`d, run by hand) ran every
  §8.6 cell on `main` after #1016. Every cell passes its criterion. A routed vote costs about one send plus about one
  warm-up `Ping` per voter and proposer: 4.1–14.4 sends a ballot against 512–4 036 at the group's scope, N = 30 and 64,
  both placements, 1 and `g` in flight, TLS, sparse ballots, a 122 s run with the shuffle. Cap, many groups (22
  refusals, at most `k` routes), restart (direct again 8 s after the proposer came back), cluster and the roster
  control (no route) pass too. Four scope arms are *not measured*, each a vote lost to a writer's eviction, named.
- **Undialable, as first stated, was not met** (three runs). Both arms are full floods, whose reach varied by about 30
  sends a frame, against a margin of one send a vote. The lead restated the criterion to count the promise itself:
  copies to a routed, unconnected writer per send, at most one per originated vote frame and none relayed. Measured:
  72 originated, 0 relayed, at most 1. Seen failing first with the copy rule planted back to every routed node (48
  relayed). **Lesson:** a criterion whose margin is smaller than the noise of what it compares cannot decide; count the
  promised quantity directly.
- **Harness lessons** (`src/consensus_vote_cost_tests.rs`):
  - pair arms that share configuration on one mesh, and interleave them per ballot when the margin is small (mesh
    drift moved a flood's cost by 10 % within one half);
  - an electorate member needs `[persistence]`, and under `[tls]` each node needs its own root (the identity journals
    sit there, one owner each);
  - an undialable-peer fault must spare the relays' dials: with every node's dial paused, the relays' writers closed
    one by one under the shuffle and no vote reached the peer after about 30 s;
  - a partial mesh's lost vote is *not measured* with its doors named, as #1012 does for the full mesh.
- **Test-only hooks added:** `consensus::TEST_ROUTE_CAP`, `writer::TEST_DIALS` and `TEST_CONNECT_PAUSE_FROM_MS` (per
  source and peer), a `copy|originated|relayed` tally in `run_gossip_shard`, `ElectorateRoutes::{peers, clear}`.
- **Open, outside the row:** at g = 15 > k a last-placed electorate paid 4 % more unrouted than at scope (one pair);
  the interleaved Undialable run's routes ballots cost less than its no-route ones, unexplained.
