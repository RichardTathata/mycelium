# mycelium-tuple-space — the pull-based pipeline buffer

↑ [companions](companions.md) · sibling: [blackboard](blackboard.md)

Linda-style **generative decoupling + blocking pull**, NOT associative template matching.
Design: `docs/plans/mycelium-tuple-space.md`. Key facts:

- **Pattern:** workers `take()` when ready — readiness is self-announcing, so push-predict
  staleness/misroute cannot occur. The space removes the central *decision-maker*; the data
  path keeps its own failover. This crate is Paper 2a's pull-vs-push evidence.
- **Lanes, not matching:** named per-stage FIFO lanes; payloads opaque; `complete` is an
  atomic lane-to-lane move; per-lane depth is the pressure signal; content-style routing is
  encoded in lane names (`stage-b.high`). **Fan-in joins** are expressible via keyed
  exact-match take (M13): `put_keyed`/`take_by_key`/`complete_keyed` — O(1) keyed index +
  keyed-waiter map, WAL v2 records, gateway + py/ts SDKs. A lane for each key, in arrival order, workers too.
- **On the [item ledger](item-ledger.md)** (2027-01-01): the store, its log, the [roles](item-ledger-roles.md) and the [driver](item-ledger-driver.md) are the ledger's. What
  is the tuple space's own: `queues.rs` (lanes, takes that wait, counts), `rpc.rs`, `http.rs`.
- **The store says what is true, the queues in what order.** A ticket whose item went on is passed over when it comes up; nothing is searched for. The
  counts are kept beside (`Place`), exact at rest: an item that ended at another store is told by `Companion::arrived`'s `ended`.
- **A take that ends takes its item back itself** (`Wait`'s drop, under the queues' lock), so none sits in a lease whose worker has gone. That holds
  inside one node. Between nodes a lost answer still keeps the item until its lease ends.
- **So a caller asks a node that it has not heard from something harmless first** (`item_ledger::caller`, the kind `reach`). A new primary may have no way back to a
  client whose only peer was the old one: the first take after a failover got its item and lost the answer, and the item was away for
  300 s. And a request to a primary that just died is then known not to have been done, so it can be made again.
- **A space is made before its node is started** where a gateway serves its routes. Until then a node has no identity, no peers and nobody to ask: the
  driver looks only once the node runs (`runs`). A store that looked before would find itself alone.
- **The log names no fleet.** Made before the start, a space does not know its fleet yet, and a log must read the same whichever way round the two are made.
  It cannot be put in afterwards in place: every record's checksum covers the fleet, so it would take a rewrite of the log under the new name.
- **Roles** (`TupleRole`): `Primary`, `Secondary`, `Auto` are the ledger's parts; `Client` holds no store and finds the primary by
  `who_serves`. **In a gossip-visibility failure detector, absence at birth is not failure**: require one sighting before absence counts.
- **Discovery-wait is symmetric across the API** (#162, Run 41's API finding): every pipeline
  op (`put`/`put_keyed`/`take`/`take_by_key`/`complete`/`complete_keyed`/`ack`) resolves the
  primary via the bounded blocking path (ten `cap_refresh`; a take its own timeout) — `BackpressureMode::Raise` means
  "don't block on a *saturated* primary", never "race capability gossip". Only `depth` is
  fail-fast, deliberately: it *is* the discovery probe monitors poll. Gate:
  `client_ops_wait_for_discovery_under_default_config` (`tests/failover.rs`).
- **Naming/prefixes:** capability segments must not contain `/` → flat
  `{ns}.{life}.store`. Owns `tuple/inflight/{ns}/{id}.{hop}` +
  `sys/tuple/{node}/{ns}/…` (backpressure pheromone — deliberately NOT `sys/load/` opacity:
  hiding the primary under load would look like its death).
- **Gates:** `cargo test -p mycelium-tuple-space --features gateway` (+ clippy
  `--all-targets -D warnings`); integration scenario 13; `redistribution` example
  (staged `intake→sorted→routed` pipeline — single-copy `take` + atomic `complete`,
  exactly-once assertion); SDKs `mycelium-py/src/mycelium/tuple.py`,
  `mycelium-ts/src/tuple.ts`.
