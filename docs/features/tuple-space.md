# The tuple space

## What it is

`mycelium-tuple-space` is a pull-based pipeline buffer built on the public API: producers `put` opaque payloads into
named stage lanes, workers `take` from a lane only when they are ready, and `complete` moves an item atomically to the
next lane. Nobody predicts which worker is free — readiness announces itself. One node holds the space as primary,
mirrored to a secondary, with an optional write-ahead log; when the primary dies, the secondary promotes itself by the
same capability-freshness election any provider uses, with no coordinator. An item taken and never completed is
re-queued after a timeout, so delivery is at least once. Keyed puts and takes add joins on a key: a key need not be
unique — items under one key are claimed in arrival order (a re-queued one at the back, on the primary that re-queued
it: a requeue is not logged, so after a restart or a failover a key's items are in id order), and workers parked on one
key are served in arrival order and counted in the stage's `waiters`. One limit, in a lane or under a key: an item whose
hand-off to a worker failed (the worker had just timed out) is re-queued at the front, so two such hand-offs at once may
come back reversed relative to each other.

## When to use it, and when not

- **Use it when** work arrives faster than it is done, workers come and go, and a stage should be drained by whoever is
  ready rather than dispatched by a scheduler.
- **Not when** the work must happen exactly once at its destination: at-least-once delivery needs an idempotent effect,
  which is a [destination commit](destination-commit.md). **After a change of the primary an item can be handed out twice, also
  while its first worker still has it**: who has which item is in the primary's memory. The work must bear that; and not when no secondary and no WAL are configured, where a
  primary crash loses everything.

## Turn it on

This feature is turned on in code, from the `mycelium-tuple-space` crate; its `gateway` feature adds the
`/gateway/tuple/*` routes, mounted with `with_http_routes`, and `metrics` its series.

- [`TupleSpace::new`](../../mycelium-tuple-space/src/lib.rs) with a `TupleConfig`: the namespace, the role (primary,
  secondary or auto), and `persist` with a `wal_path` for durability.
- [`put`](../../mycelium-tuple-space/src/lib.rs), [`take`](../../mycelium-tuple-space/src/lib.rs),
  [`complete`](../../mycelium-tuple-space/src/lib.rs) and [`ack`](../../mycelium-tuple-space/src/lib.rs); keyed:
  [`put_keyed`](../../mycelium-tuple-space/src/lib.rs) and [`take_by_key`](../../mycelium-tuple-space/src/lib.rs).
- [`http_router`](../../mycelium-tuple-space/src/http.rs) (`gateway`): the routes, under `tuple:read` and
  `tuple:write`; a raw route's `tuple.{ns}.{op}` kind needs the family scope. Scopes are checked only where the node is built with
  `compliance`: the crate depends on `mycelium` without default features, so the scope wall is your build's, and
  without it any valid bearer reaches the routes ([what-is-proven](../operations/what-is-proven.md#companion-s-rpc-kind-needs-family)).
- Settings to size: `worker_timeout_secs` (default 300), `high_watermark` (500), `mirror_payload_limit` (1 MiB),
  `replay_chunk_bytes` (5 MiB, also the most a primary serves) and `cap_refresh` (10 s) ([companions § mycelium-tuple-space](../operations/companions.md#mycelium-tuple-space--staged-pull-pipelines)).
- `rpc_roundtrip_two_nodes`, in [`mycelium-tuple-space/tests/rpc_roundtrip.rs`](../../mycelium-tuple-space/tests/rpc_roundtrip.rs).

## See it work

The [example index](../../examples/README.md#the-capability-matrix) lists
[`llm_pipeline`](../../examples/README.md#the-capability-matrix): two LLM workers drain a two-stage donation pipeline,
each pulling from the deepest pending lane. CI runs it. That a secondary promotes when the primary goes is
`succession_chain_late_secondary_joins_promoted_primary`, in
[`mycelium-tuple-space/tests/failover.rs`](../../mycelium-tuple-space/tests/failover.rs).

## What it guarantees, and what it does not

- No guarantee or rule id of its own; a take, claim or emit door can hold work under the
  [exposure policy](exposure-policy.md).
- **Not built:** exactly-once delivery; an item put with a payload above `mirror_payload_limit` is not
  live-replicated: a mirror has it only from a sync, or from the primary's log at a promotion if that node answers; the first promotion on a fresh cluster can take about 100 s (the orphan grace); one owner per `wal_path`, and a
  WAL with a corrupt middle record refuses the open rather than truncating.
- **A mirror copies a space however many items it holds**, in chunks of at most half a frame or one whole item, and is then
  sent each write as it is made, except an item put with a payload over `mirror_payload_limit`. **An item no frame can carry**
  (a little over 10.4 MB) is refused when it is put on a space with a mirror, or from another node
  (`TupleError::ItemTooLarge`, with the limit; HTTP 413). One stored before is left out of the sync, named in a warning and
  counted. A stage or key over 65 535 bytes is always refused (`TupleError::NameTooLong`; HTTP 400). A mirror whose sync
  fails warns once, naming the space and the primary, and counts each failure; the counts are in the overview and in
  [the metrics](../operations/metrics.md#companion-syncs)
  ([what a mirror's sync can carry](../operations/companions.md#what-a-mirrors-sync-can-carry)).
- **An item's id is not reissued, under one assumption** (ER3). A space with no id history — transient, or a WAL that is
  missing or empty — starts its ids at the wall clock (ms × 1024) plus a discriminator below 1 024, so a restarted space does not reuse the ids of its
  previous life, which [destination commit](destination-commit.md) keys effects on; a WAL with history fences at its
  highest id + 1, and a primary that serves from one starts further on (below). **The limit:** two fresh starts of one namespace whose clocks read within
  *N*/1024 ms of each other (*N* the ids the earlier one issued, plus up to 1 023 for the discriminators) can overlap —
  a clock stepped back, or a device with no real-time clock booting at a repeatable time; two primaries of one namespace started in the same millisecond start at different ids (1 in 1 024 at the same one), and their ids overlap once either has issued as many as their discriminators are apart — under 1 024, about 341 on average; that needs two fresh starts at once, and no healed split: both serve, and one id then names two of their items; in one process the bump is 1 024 per store, so a store that issued
  more than 1 024 ids and is recreated within milliseconds can overlap, and *N* stores created in one process put the
  last base about *N* ms ahead of the clock. Ids stay below 2^53: a record naming an id with no next id below 2^53 is refused and
  counted, and a store whose counter reaches that edge refuses to issue (`TupleError::IdSpaceExhausted`) rather than
  issue an id a mirror would refuse (ER3-F1)
  ([the ledger row](../operations/what-is-proven.md#fresh-id-space-not-reissued)). **Limits (ER3-F1, stated):** only the primary names the refusal — over RPC it is the generic error status, so a remote client sees `TupleError::Rpc("primary returned error status")` (an HTTP 502 at the gateway), not the exhaustion; a named status is a follow-up (a wire change, for a decision). And the edge is reachable by any member that can send a replicate: one forged record at `ID_LIMIT - 2` (2^53 − 2) moves a mirror's counter there, and once that mirror is promoted the namespace issues nothing new for good — availability, not integrity (no id is reissued); recovery (a new namespace, or a WAL rewritten below the edge) is not documented.
- **A promoted mirror does not reissue an id the primary acked** (ER6-T, the fence half). A mirror fences its ids past
  every id a replicated or replayed record names — an `Ack`, a `Take`, a `Complete`'s old id — not only a `Put`'s, and
  a transient primary's last state chunk ends with a lone `Take` naming the last id it issued — a record that changes
  no liveness when a mirror applies it; a mirror that persists the fence just after the item's own `Put` may requeue
  that item once on a restart (at-least-once). **Not built** (ER6-T's
  other forms, to be reproduced before they are ranked): a mirror away for an ack the primary then compacted away is
  never told of it; a transient primary's state chunk carries no acked ids; a restarted mirror's index is not seeded
  from its WAL; and a replicated `Ack` lost in flight to a running mirror, with no restart, is never repaired — the
  mirror re-drains the primary only after a record of its own was refused (`mirror_gap`), so it keeps the item queued
  ([the ledger row](../operations/what-is-proven.md#board-failover-retires-acked)).
- **Not built: two primaries of one namespace do not become one.** Nodes that elected, or promoted, without seeing each
  other both serve, each with items the other does not hold, until an operator moves the work of one and restarts it. Each
  primary detects the other once it sees it alive, logs it and counts it (`TupleSpace::rivals`). The first election waits for a
  view that holds still, and for a peer to be heard, up to a bound, which makes this rarer. While a clock in the cluster is
  more than two `cap_refresh` ahead, no node elects itself or promotes.
  A node whose own clock is more than 5 minutes ahead is the exception: it sees nobody, may lead beside a living primary,
  and neither counts the other.
  [What to do](../operations/companions.md#two-primaries-of-one-namespace).
- **A new primary does not go on from ids another may be issuing.** A promoted mirror, and a primary reopened from a log,
  start at least 2^20 past the last id they know, or at the clock's base if that is higher. **The limits:** another primary
  that issues more than those 2^20 ids, with a clock ahead of this one's, reaches them; and two that start at the same moment
  from copies of one log, each a random step on, meet with a chance of about *n* / 2^25 once each has issued *n*. Each such
  start uses up about 33 s of the clock's base on average, so a node that restarts more often than that runs ahead of the
  clock; if its log is then deleted, it issues ids again that it has issued before.
- **Evidence:** the ledger row
  [a failed WAL append is never followed by an acknowledged one](../operations/what-is-proven.md#failed-wal-append-never-followed-acknowledged),
  both companions' WALs included.

## Go deeper

- **Guide:** [share out work](../develop/coordinating-work.md).
- **Runbook:** [companions § mycelium-tuple-space](../operations/companions.md#mycelium-tuple-space--staged-pull-pipelines)
  and [admission control](../operate/stability-and-control.md).
- **Design:** [`design/exactly-once-effect.md`](../design/exactly-once-effect.md) on why the space does not provide one.
- **Code:** [`mycelium-tuple-space/src/`](../../mycelium-tuple-space/src/lib.rs) (`lib.rs`, `store.rs`, `http.rs`, `rpc.rs`).
