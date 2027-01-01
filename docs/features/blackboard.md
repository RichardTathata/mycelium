# The blackboard

## What it is

`mycelium-blackboard` is shared working memory for agents: agents post typed facts — attributes and a payload — and
others react to the facts whose attributes match a predicate. Reading is unconditional and concurrent; consuming is
competitive. When several agents' predicates match a finite fact, they race for an atomic claim and exactly one wins;
the winner acks the fact when done, and a claim not acked within its timeout is re-queued, so a winner that dies does
not lose the fact. Where the tuple space routes work by lane, the blackboard routes by content: the predicate is the
capability attribute-filter grammar. Like the tuple space, one node serves a board, others mirror it, each with a log of its own if you
want one; when the primary dies or stops a mirror serves, with no coordinator, and two primaries that meet become one.

## When to use it, and when not

- **Use it when** agents should take up work by what it is — a surplus here, a deficit there — and each fact must be
  acted on by one of them.
- **Not when** facts must expire: a fact lives until it is claimed and acked, so an undrained board grows without bound
  unless `BoardConfig::high_watermark` is set (by default it is not), which then refuses a `post` as `Backpressure`;
  and not when the work is a staged pipeline, which the [tuple space](tuple-space.md) fits better.

## Turn it on

This feature is turned on in code, from the `mycelium-blackboard` crate; its `gateway` feature adds the
`/gateway/bb/*` routes, mounted with `with_http_routes`, and `metrics` its series.

- [`Blackboard::new`](../../mycelium-blackboard/src/lib.rs) with a `BoardConfig`: the namespace, the role, and `persist`
  with a `wal_path`: **a folder of its own**, which is closed to other users; one that
  holds other files and no log is refused. `start_empty` for the first start of a new board among
  nodes that may be slow to answer.
- [`post`](../../mycelium-blackboard/src/lib.rs), [`read`](../../mycelium-blackboard/src/lib.rs),
  [`claim`](../../mycelium-blackboard/src/lib.rs), [`ack`](../../mycelium-blackboard/src/lib.rs) and
  [`release`](../../mycelium-blackboard/src/lib.rs), with a [`Predicate`](../../mycelium-blackboard/src/lib.rs) built
  from `eq` and `present`.
- [`http_router`](../../mycelium-blackboard/src/http.rs) (`gateway`): the routes under `board:read` and `board:write`; a
  raw route's `blackboard.{ns}.{op}` kind needs the family scope. Scopes are checked only where the node is built with
  `compliance`: the crate depends on `mycelium` without default features, so the scope wall is your build's, and
  without it any valid bearer reaches the routes ([what-is-proven](../operations/what-is-proven.md#companion-s-rpc-kind-needs-family)).
- `high_watermark` (default none) refuses a `post` above that many available facts, counted in `BoardStats::rejected`;
  `claim_timeout_secs` (default 300) re-queues an in-flight claim; neither is eviction
  ([companions § mycelium-blackboard](../operations/companions.md#mycelium-blackboard--shared-fact-pool)).
- [`status`](../../mycelium-blackboard/src/lib.rs): how this node's store stands, whom it waits for, and what may be lost.
- `claimers_that_race_never_get_the_same_fact`, in [`mycelium-blackboard/src/fact_tests.rs`](../../mycelium-blackboard/src/fact_tests.rs).

## See it work

The [example index](../../examples/README.md#the-capability-matrix) lists
[`microgrid`](../../examples/README.md#the-capability-matrix): a community microgrid's agents post and claim energy facts;
CI runs it, and [`microgrid_viz`](../../examples/README.md#the-capability-matrix) is the browser view. That a claim goes with the role is
`a_claim_goes_with_the_role`, in [`mycelium-blackboard/tests/board_failover.rs`](../../mycelium-blackboard/tests/board_failover.rs); crashes, lost
logs and two primaries are in [`tests/board_stores.rs`](../../mycelium-blackboard/tests/board_stores.rs).

## What it guarantees, and what it does not

- **A predicate is conjunctive, per key too**: `eq` and `present` on one key both hold (the equality implies the
  presence), and two different equalities on one key match nothing (engineering review ER29).

- No guarantee or rule id of its own; a claim door can hold work under the [exposure policy](exposure-policy.md).
- **Not built:** exactly-once processing — one claimer wins, but a re-queued claim can be processed again, and after a change
  of the primary a fact can be claimed twice, also while its first claimer still has it, so the effect
  must be idempotent ([destination commit](destination-commit.md)); expiry or eviction of facts.
- **If two claimed one fact, the first ack counts.** A claimer whose time was up can still ack its fact, also while another has it: both did the work, and the
  second to ack is told `NotFound` (HTTP 404) and has changed nothing. **An ack shows a claim:** `claim` gives a [`ClaimId`](../../mycelium-blackboard/src/lib.rs), the
  fact's id with a number, and the id that every reader knows is refused. The number tells a claimer, a late one too, from a reader; it begins at random in each life of each node. It
  is no secret: a made-up one is noticed for a fact that was posted at this node and that nobody has claimed (`NotFound`), and otherwise not. A claim that came with the role from another
  node is released by any number, until the fact is claimed anew. Who may ack at all is the scope `board:write`, which a reader with `board:read` does not have.
- **An accepted fact is lost only with every store that has it.** `post` answers when the primary holds the fact, and with a log has written it; its mirrors have it a
  moment later, and the disk within about a second. A primary that dies in that moment takes the last changes with it, until it is back with its
  log. So use a mirror, a log, or both.
- **The answer says nothing about a mirror.** `post` and `ack` do not wait for one. "A moment later" holds for a healthy network: in simulated runs where about a third of the messages
  came late, a mirror was a minute or more behind. If the primary is **lost for good** in that time, its disk with it, what its mirrors did not have yet is gone: a fact that was posted
  since is lost, and one that was acked can be claimed again. Compare `held` in the `status()` of the nodes to see that a mirror keeps up. For facts that must not be lost, let the poster
  keep them until their effect is [at its destination](destination-commit.md).
- **A primary that is back does not hide what its mirror has.** Before it opens it makes a pass over the mirrors in sight, also when its log was lost, or is older, so
  no acked fact comes back. One whose log was damaged lets a mirror that lost nothing serve, and the status says that its last changes may be lost.
- **Two primaries become one**, whether a partition made them or a slow start. No fact is lost, and what one of them acked stays acked. **Until they
  meet, a fact can be claimed at both**, also for a moment when two begin to serve at once. So work that must not run twice carries the fact's id to the place that can
  refuse a second one: a [destination that keeps it](destination-commit.md), or a receiver that knows what it has done. After a partition, or after the death of a primary whose last acks its mirror did not have, both claimers can have been told that their ack is accepted: both did the work. Nothing is
  dropped, as a fact is never changed after it was posted. (Two contents under one id, which takes a machine that was copied while it ran, are
  reported as a `Conflict` and counted: `facts_dropped()`, `mycelium_blackboard_conflicts_total`.)
- **A change of the primary takes about 13 s after a death, and well under a second after a stop**, with `cap_refresh` at 3 s; on a busy machine up to some 20 s. Calls
  wait for the next primary, for ten `cap_refresh`; `depth` does not wait. A call that was under way at the one that died ends in an error: whether it was
  done is not known.
- **The first start of a board among other nodes waits for them**: an empty primary that was given peers, or that a peer has found, first looks for a
  store that holds something, for up to 20 s at the defaults where nobody is found, and some 25 s where a peer never answers. `start_empty` is for a board that you know to be new.
- **A fact that no message could carry is refused** wherever it is posted (`BlackboardError::FactTooLarge`, with the limit, about 10.4 MB with its attributes; HTTP 413).
  An attribute name or value over 65 535 bytes, or more than 65 535 attributes, is refused too, in a predicate as well (`BlackboardError::AttributesTooLong`;
  HTTP 400). **A `read` has to fit one answer** when it is asked from another node, about 10 MB: a larger one is refused (`BlackboardError::AnswerTooLarge`; HTTP 413).
- **Who may serve** is the [capability policy](../operations/rbac.md#who-may-provide-a-capability) on `blackboard/{ns}.store`, signed by an authority that every node lists: a node without the role is not asked and not followed by
  others. It can still serve the callers on itself, and logs a warning.
  **Where nodes list an authority, sign a policy for this name in any case**, if need be one with `--open`: a record there that no authority signed shuts every store out, and any member can
  write one. Then no store is asked or followed by another node, and each mirror takes the role for itself.
- **A primary whose log did not take an ack gives out no claim** for 5 s, and none at all while the log refuses every change: the work would be done for nothing.
- **An id is a string of 32 hexadecimal digits**, in every language, and is not given out twice. A number, as Mycelium 2.x gave, is refused with a 400 that says so.
- **A log of Mycelium 2.x is refused by name** and left as it is ([upgrade](../guide/deprecations.md#302-the-blackboard-stands-on-the-item-ledger-300-1176-1181)).
- **One store of a board on a node, and one process on a folder.** A second is refused at its start.
- **Evidence:** the ledger row [two primaries become one](../operations/what-is-proven.md#two-primaries-become-one).

## Go deeper

- **Guide:** no guide chapter; the [examples README](../../mycelium-blackboard/examples/README.md) walks the microgrid.
- **Runbook:** [companions § mycelium-blackboard](../operations/companions.md#mycelium-blackboard--shared-fact-pool).
- **Design:** [`plans/mycelium-blackboard.md`](../plans/mycelium-blackboard.md).
- **Code:** [`mycelium-blackboard/src/`](../../mycelium-blackboard/src/lib.rs) (`lib.rs`, `facts.rs`, `rpc.rs`, `http.rs`) on [`src/item_ledger/`](../../src/item_ledger/mod.rs).
