## [2026-12-16] ingest | #874 PR 3a, electorate routes: the operator docs #1013 deferred

- **Configuration.** `consensus_votes_to_proposer` (`docs/reference/configuration.md`, the field's doc comment in
  `mycelium-core/src/config.rs`) now says that with it on a voter opens electorate routes to proposers of `Group(g)`
  proposals with `g` ≤ `k`, which recover the one-send vote in a partial mesh (`deprecations.md` §227).
- **Owner-signed records.** The `grp/{group}/{node}` row names `warm_electorate_route` (`src/consensus.rs`) as an
  *Outside: availability* reader: a voter admits a `Group(g)` proposal only while its own `grp/{g}/{self}` key is live
  (its signal boundary follows the key). The per-node bound (`k`) holds; the per-proposer bound holds only for a
  verified electorate. For a roster group without `[tls]`, forged two-member groups plus forged `PREPARE`s can direct
  up to one route per node at a proposer (about N, bounded by its `max_connections`); whether `[tls]` closes it is
  under investigation (#1014's review).
- **Operations.** `docs/operations/tuning.md` § *Electorate routes*: a rising `electorate_route_floods` = routes to
  proposers this node cannot keep connected (undialable, or refused at their `max_connections` /
  `max_connections_per_source`); every route flood is also an `individual_flood_fallbacks`; what the difference holds is
  listed below (no route, a target or pin backing off, and frames sent with no forwarding targets). `metrics.md` lists `gossip_electorate_routes` (gauge, set on open and removal) and
  `gossip_electorate_route_floods_total`.
- **The bound, made exact (*code*: `ElectorateRoutes::warm`, `release_stale`, `stale`, `remove_if_stamp`;
  `writer_for!` in `run_gossip_shard`).** A removal — a replacement or the tick's release — judges an entry once; a
  writer to its peer can start (the flood's hand-off spawns one) or redial before the removal, and then connects
  belonging to no entry, keeping its socket until it idles out. Route sockets are at most `k` plus one per such
  removal: brief (in practice `k + 1`) with a non-zero `writer_idle_timeout_secs`; with `0` they persist until an
  eviction and can accumulate. §227 and design note §8.2 point 4 say so.
- **The fallback difference (*code*: `run_gossip_shard`).** `individual_flood_fallbacks − electorate_route_floods` is
  not "no route": it also holds a target or pin backing off (§226) and every `Individual` frame sent with no
  forwarding targets (counted, not flooded, no `note_flood`). tuning.md lists the three.
- **Deprecations index:** §228's row (#1009 added the section without it).
