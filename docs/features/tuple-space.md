# The tuple space

## What it is

`mycelium-tuple-space` is a pull-based pipeline buffer built on the public API: producers `put` opaque payloads into
named stage lanes, workers `take` from a lane only when they are ready, and `complete` moves an item atomically to the
next lane. Nobody predicts which worker is free — readiness announces itself. One node serves the space as its primary,
others mirror it, each with a log of its own if you want one; when the primary dies or stops a mirror serves, with no coordinator, and
two primaries that meet become one. An item has one id for its whole life, and a hop that counts the stages it has been through.
An item taken and never completed is re-queued after a timeout, so delivery is at least once. Keyed puts and takes add joins on a key: a key need not be
unique — items under one key are claimed in arrival order (a re-queued one at the back), and workers parked on one
key are served in arrival order and counted in the stage's `waiters`. After a restart or a change of the primary a lane, and a
key, begin in the order of the items' first `put`.

## When to use it, and when not

- **Use it when** work arrives faster than it is done, workers come and go, and a stage should be drained by whoever is
  ready rather than dispatched by a scheduler.
- **Not when** the work must happen exactly once at its destination: at-least-once delivery needs an idempotent effect,
  which is a [destination commit](destination-commit.md). **After a change of the primary an item can be handed out twice, also
  while its first worker still has it**: who has which item is in the stores' memory. The work must bear that; and not when no secondary and no log are configured, where a
  primary crash loses everything.

## Turn it on

This feature is turned on in code, from the `mycelium-tuple-space` crate; its `gateway` feature adds the
`/gateway/tuple/*` routes, mounted with `with_http_routes`, and `metrics` its series.

- [`TupleSpace::new`](../../mycelium-tuple-space/src/lib.rs) with a `TupleConfig`: the namespace, the role (primary,
  secondary or auto), and `persist` with a `wal_path` for durability: **a folder of its own**, which is closed to other users. One
  that holds other files and no log is refused, and nothing in it is touched.
  `start_empty` for the first start of a new space among nodes that may be slow to answer.
- [`put`](../../mycelium-tuple-space/src/lib.rs), [`take`](../../mycelium-tuple-space/src/lib.rs),
  [`complete`](../../mycelium-tuple-space/src/lib.rs) and [`ack`](../../mycelium-tuple-space/src/lib.rs); keyed:
  [`put_keyed`](../../mycelium-tuple-space/src/lib.rs) and [`take_by_key`](../../mycelium-tuple-space/src/lib.rs).
- [`http_router`](../../mycelium-tuple-space/src/http.rs) (`gateway`): the routes, under `tuple:read` and
  `tuple:write`; a raw route's `tuple.{ns}.{op}` kind needs the family scope. Scopes are checked only where the node is built with
  `compliance`: the crate depends on `mycelium` without default features, so the scope wall is your build's, and
  without it any valid bearer reaches the routes ([what-is-proven](../operations/what-is-proven.md#companion-s-rpc-kind-needs-family)).
- [`status`](../../mycelium-tuple-space/src/lib.rs): how this node's store stands, whom it waits for, and what may be lost.
- Settings to size: `worker_timeout_secs` (default 300), `high_watermark` (500), `checkpoint_every` (500) and `cap_refresh` (3 s) ([companions § mycelium-tuple-space](../operations/companions.md#mycelium-tuple-space--staged-pull-pipelines)).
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
- **Not built:** exactly-once delivery.
- **An accepted item is lost only with every store that has it.** `put` and `complete` answer when the primary holds the item, and
  with a log has written it; its mirrors have it a moment later, and the disk within about a second. A primary that dies in that moment takes the last
  changes with it, until it is back with its log. So use a mirror, a log, or both.
- **The answer says nothing about a mirror.** `put`, `complete` and `ack` do not wait for one. "A moment later" holds for a healthy network: in simulated runs where about a third of
  the messages came late, a mirror was a minute or more behind. If the primary is **lost for good** in that time, its disk with it, what its mirrors did not have yet is gone: an item that
  was put since is lost; one that was completed is back at the stage before, without the result; one that was acked is handed out again. Compare `store.held` of the nodes in the overview
  to see that a mirror keeps up. For work that must not be lost, let the producer keep it until its effect is [at its destination](destination-commit.md).
- **A primary that is back does not hide what its mirror has.** Before it opens it makes a pass over the mirrors in sight, also when its
  log was lost, or is older. One whose log was damaged lets a mirror that lost nothing serve, and the status says that its last changes may be lost.
- **Two primaries become one**, whether a partition made them or a slow start. Neither stops serving while they compare, no
  item is lost, and what one of them finished stays finished. **Until they meet, an item can be handed out at both**, also for a moment when
  two begin to serve at once. So work that must not run twice carries the item's id, hop included, to the place that can refuse a second one: a
  [destination that keeps it](destination-commit.md), or a receiver that knows what it has done.
- **A `complete` that was accepted can be dropped after a partition, or after a primary that stalled.** Two workers then had the item, one at each
  primary, and both were told that their result is accepted. One result stands at both stores, and the other is dropped: the
  node that drops it logs a `Conflict` with the item and counts it (`results_dropped()`, `store.results_dropped` in the overview,
  `mycelium_tuple_conflicts_total`). Where a result must not be lost, make it durable at its [destination](destination-commit.md) before `complete`.
- **A change of the primary takes about 13 s after a death, and well under a second after a stop**, with `cap_refresh` at 3 s; on a busy machine up to some
  20 s. Calls wait for the next primary: a change for ten `cap_refresh`, a `take` for its own timeout. A call
  that was under way at the one that died ends in `Timeout`: whether it was done is not known, as before. Three `Auto` nodes that start together take 13 to 14 s to
  begin, and `start_empty` does not shorten that. After a stop, what a worker had then and did not finish is queued again when its lease ends.
  Where the node that stops was just being handed the role by another, the change takes as long as after a death.
- **If two workers had one item, the first finish counts.** A worker whose time was up can still finish its item, also while another has it: both
  did the work, and the second to finish is told `NotFound` (HTTP 404) and has changed nothing. An item that no worker has had is refused the same way, to whoever put it. Only after
  a restart or a change of the primary the node cannot know that, and takes the finish.
- **The first start of a space among other nodes waits for them**: an empty primary that was given peers, or that a peer has found, first looks
  for a store that holds something, for up to 20 s at the defaults where nobody is found, and some 25 s where a peer is there and never answers. `start_empty` is for a space that you know to be new.
- **An item that no message could carry is refused** wherever it is put (`TupleError::ItemTooLarge`, with the limit, about 10.4 MB less
  the stage and key; HTTP 413). A stage or key over 65 535 bytes is refused too (`TupleError::NameTooLong`; HTTP 400).
- **An id is the string `{32 hexadecimal digits}.{hop}`**, in every language. It is not given out twice: each opening of a store draws a new
  term from the clock and 48 random bits. A number, as Mycelium 2.x gave, is refused with a 400 that says so.
- **Who may serve** is the [capability policy](../operations/rbac.md#who-may-provide-a-capability) on `tuple/{ns}.store`, signed by an authority that every node lists: a node without the role is not asked and not followed by others. It
  can still serve the callers on itself; it logs a warning, and its overview says `store.may_not_serve`.
  **Where nodes list an authority, sign a policy for this name in any case**, if need be one with `--open`: a record there that no authority signed shuts every store out, and any member can
  write one. Then no store is asked or followed by another node, and each mirror takes the role for itself.
- **A primary whose log did not take a finish hands nothing out** for 5 s, and nothing at all while the log refuses every change: the work would be done for nothing.
- **A log of Mycelium 2.x is refused by name** and left as it is ([upgrade](../guide/deprecations.md#301-the-tuple-space-stands-on-the-item-ledger-300-1176-1181)).
- **One store of a space on a node, and one process on a folder.** A second is refused at its start.
- **Evidence:** the ledger row
  [two primaries become one](../operations/what-is-proven.md#two-primaries-become-one), and the tests in
  [`tests/stores.rs`](../../mycelium-tuple-space/tests/stores.rs): crashes, stops, lost logs and a healed partition on real nodes.

## Go deeper

- **Guide:** [07, pipelines](../guide/07-pipelines.md).
- **Runbook:** [companions § mycelium-tuple-space](../operations/companions.md#mycelium-tuple-space--staged-pull-pipelines)
  and [admission control](../operations/admission-control.md).
- **Design:** [`design/exactly-once-effect.md`](../design/exactly-once-effect.md) on why the space does not provide one.
- **Code:** [`mycelium-tuple-space/src/`](../../mycelium-tuple-space/src/lib.rs) (`lib.rs`, `queues.rs`, `http.rs`, `rpc.rs`) on [`src/item_ledger/`](../../src/item_ledger/mod.rs).
