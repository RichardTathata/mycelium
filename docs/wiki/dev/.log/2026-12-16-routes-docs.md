## [2026-12-16] ingest | #874 PR 3a, electorate routes: the operator docs #1013 deferred

- **Configuration.** `consensus_votes_to_proposer` (`docs/reference/configuration.md`, the field's doc comment in
  `mycelium-core/src/config.rs`) now says that with it on a voter opens electorate routes to proposers of `Group(g)`
  proposals with `g` ≤ `k`, which recover the one-send vote in a partial mesh (`deprecations.md` §227).
- **Owner-signed records.** The `grp/{group}/{node}` row names `warm_electorate_route` (`src/consensus.rs`) as an
  *Outside: availability* reader: a voter admits a `Group(g)` proposal only while its own `grp/{g}/{self}` key is live
  (its signal boundary follows the key), so deflating or forging the roster cannot produce O(N) fan-in, and forged
  inflation of the routes is bounded by `k` at a time.
- **Operations.** `docs/operations/tuning.md` § *Electorate routes*: a rising `electorate_route_floods` = routes to
  proposers this node cannot keep connected (undialable, or refused at their `max_connections` /
  `max_connections_per_source`); every route flood is also an `individual_flood_fallbacks`, so the difference is what
  flooded with no route at all. `metrics.md` lists `gossip_electorate_routes` (gauge, set on open and removal) and
  `gossip_electorate_route_floods_total`.
- **The bound, made exact (*code*: `ElectorateRoutes::warm`, `stale`, `remove_if_stamp`).** A replacement judged once
  can remove an entry whose writer connected in that window; the writer keeps its socket, with no route, until it idles
  out (`writer_idle_timeout_secs`; never at `0`, short of an eviction). Route sockets are at most `k` plus one per such
  replacement: briefly `k + 1`. §227 and design note §8.2 point 4 say so.
- **Deprecations index:** §228's row (#1009 added the section without it).
