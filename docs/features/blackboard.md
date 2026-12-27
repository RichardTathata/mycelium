# The blackboard

## What it is

`mycelium-blackboard` is shared working memory for agents: agents post typed facts — attributes and a payload — and
others react to the facts whose attributes match a predicate. Reading is unconditional and concurrent; consuming is
competitive. When several agents' predicates match a finite fact, they race for an atomic claim and exactly one wins;
the winner acks the fact when done, and a claim not acked within its timeout is re-queued, so a winner that dies does
not lose the fact. Where the tuple space routes work by lane, the blackboard routes by content: the predicate is the
capability attribute-filter grammar. Like the tuple space, it runs as a primary mirrored to a secondary, with an
optional write-ahead log and failover with no coordinator.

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
  with a `wal_path`.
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
- `two_claims_over_one_finite_fact_exactly_one_wins`, in [`mycelium-blackboard/src/store.rs`](../../mycelium-blackboard/src/store.rs).

## See it work

The [example index](../../examples/README.md#the-capability-matrix) lists
[`microgrid`](../../examples/README.md#the-capability-matrix): a community microgrid's agents post and claim energy facts;
CI runs it, and [`microgrid_viz`](../../examples/README.md#the-capability-matrix) is the browser view. That an
in-flight claim survives a primary's failover is `inflight_claim_survives_primary_failover`, in
[`mycelium-blackboard/tests/board_failover.rs`](../../mycelium-blackboard/tests/board_failover.rs); that a completed
fact stays completed, and its id unused, across one is `a_returning_mirror_retires_facts_completed_during_its_absence`
and `a_new_mirror_preserves_the_highest_allocated_fact_id_on_promotion`, in the same file.

## What it guarantees, and what it does not

- **A predicate is conjunctive, per key too**: `eq` and `present` on one key both hold (the equality implies the
  presence), and two different equalities on one key match nothing (engineering review ER29).

- No guarantee or rule id of its own; a claim door can hold work under the [exposure policy](exposure-policy.md).
- **Not built:** exactly-once processing — one claimer wins, but a re-queued claim can be processed again, and after a change
  of the primary a fact can be claimed twice, also while its first claimer still has it, so the effect
  must be idempotent ([destination commit](destination-commit.md)); expiry or eviction of facts; durability of the
  last ~1 s at a clean shutdown, which does not fsync the WAL ([companions § mycelium-blackboard](../operations/companions.md#mycelium-blackboard--shared-fact-pool)).
- **A fact's id is not reissued, under one assumption** (ER3): a board with no id history (transient, or a missing or
  empty WAL) starts its ids at the wall clock (ms × 1024) plus a discriminator below 1 024, a WAL with history at its
  highest id + 1, and a primary that serves from one starts further on (below). **The limit**, as for the [tuple space](tuple-space.md): fresh starts within *N*/1024 ms of each
  other can overlap (*N* plus up to 1 023 for the discriminators), two primaries of one namespace started in the same millisecond start at different ids (1 in 1 024 at the same one), and their ids overlap once either has issued as many as their discriminators are apart — under 1 024, about 341 on average; that needs two fresh starts at once, and no healed split: both serve, and one id then names two of their facts, the in-process bump
  is 1 024 per board, and *N* boards created in one process put the last base about *N* ms ahead of the clock
  ([the ledger row](../operations/what-is-proven.md#fresh-id-space-not-reissued)). A replicated record naming an id with
  no next id below 2^53 is refused and counted, never wrapped, and a board whose counter reaches that edge refuses to
  post (`BlackboardError::IdSpaceExhausted`) rather than post an id a mirror would refuse (ER3-F1). **Limits (ER3-F1, stated):** only the primary names the refusal — over RPC it is the generic error status, so a remote client sees `BlackboardError::Rpc("board primary returned error")` (an HTTP 502 at the gateway), not the exhaustion; a named status is a follow-up (a wire change, for a decision). And the edge is reachable by any member that can send a replicate: one forged record at `ID_LIMIT - 2` (2^53 − 2) moves a mirror's counter there, and once that mirror is promoted the namespace issues nothing new for good — availability, not integrity (no id is reissued); recovery (a new namespace, or a WAL rewritten below the edge) is not documented.
- **A failover does not bring back, or reuse, what was completed** (ER6). The primary remembers the ids it acked (up
  to 100 000 in memory, the newest 16 384 through a compaction and a reopen) and sends them, with the id it issues
  next, on the snapshot a mirror syncs from. The mirror discards a fact the primary names acked — one completed while
  the mirror was away, restored from its own WAL — refuses a replicated `Post` of an acked id (counted,
  `Blackboard::mirror_refused_acked`), and fences its ids past the primary's next one, so a promoted mirror never
  issues an id the old primary already did. **Positive evidence, never absence:** a fact the snapshot lacks and does
  not name acked is kept and counted (`Blackboard::mirror_unvouched`). A running mirror compares a digest of its facts
  with the primary's every three `cap_refresh` and re-syncs after four consecutive mismatched probes — within about two minutes of the first mismatch at the default `cap_refresh` of 10 s (4 probes × 3 × `cap_refresh`, the first mismatch seen up to one probe interval after the loss)
  (`Blackboard::mirror_digest_resyncs`), so a lost replicated `Post` or `Ack` is repaired without a restart, under
  steady writes too. Replication still in flight at probe time also mismatches, and no sync cures that: a sync that
  retired nothing and refetched nothing issued before the mismatches began doubles the threshold, up to 32 probes;
  a sync that repairs something resets it to 4. **The bounds:** a lost `Post` or `Ack` is repaired within 4 probes
  (about 2 minutes at the default `cap_refresh`) when the threshold is at rest, and within 32 (about 16 minutes)
  after a back-off; on a board whose replication is always behind the probe, the steady cost is one needless
  whole-board sync per mirror every 32 probes (about 16 minutes). An `Ack` in flight during a sync counts as a
  repair and resets the threshold — so on a board that both posts and acks under steady load, the normal workload,
  the back-off rarely engages and the cost is closer to one whole-board sync per mirror every 4 probes (about
  2 minutes). Cost, not correctness; deciding the threshold at the next probe is a follow-up. An id the primary holds live that the mirror refuses as acked (its `Ack` was lost before an old primary died)
  is counted in `mirror_refused_acked` at each full sync and folded into the mirror's digest, so it does not start
  syncs. **A board syncs however many facts it holds**, in pages of at most half a frame in id
  order, each at least one whole fact. A fact claimed or released between two pages is still carried, one posted is on a
  later page, and one acked is discarded at the end, because the acked ids come with the last page. **A fact no frame can
  carry** (a little over 10.4 MB) is refused when it is posted to a board with a mirror, or from another node
  (`BlackboardError::FactTooLarge`, with the limit; HTTP 413); one stored before is left out, named in a warning and
  counted. An attribute name or value over 65 535 bytes, or more than 65 535 attributes, is always refused, in a predicate
  too (`BlackboardError::AttributesTooLong`; HTTP 400). A mirror whose sync fails warns once, naming the board and the
  primary, and counts each failure; both counts are [metrics](../operations/metrics.md#companion-syncs)
  ([what a mirror's sync can carry](../operations/companions.md#what-a-mirrors-sync-can-carry)). **Not
  built:** `read` still answers every match in one frame, so from another node a `read` of more than about 10 MB of facts
  times out; narrow the predicate. A mirror refuses a trailer that names more ids than a board remembers, or a next id above
  2^53, and applies nothing more from that sync. **A healed split-brain:** two primaries of one namespace that issued the same ids
  (ER3-F1: fresh starts in one millisecond, narrowed by a discriminator but not closed) can retire each other's facts — the other primary's trailer names an id
  acked that is this mirror's own live fact. **Not built, and older than ER6:** a mirror does not check that a
  `replicate` or a snapshot answer comes from the primary — any member that reaches the RPC kinds can forge one. **Not
  built:** an ack older than the tombstone memory (forgotten, so such a fact on a mirror that was away longer is kept
  as unvouched and can be served again after a promotion); an ack lost within the last probe interval, which a
  promotion in that window does not see; and unvouched facts on a returning node, kept by design (at-least-once)
  ([the ledger row](../operations/what-is-proven.md#board-failover-retires-acked)).
- **Not built: two primaries of one namespace do not become one.** Nodes that elected, or promoted, without seeing each
  other both serve, each with facts the other does not hold, until an operator moves the work of one and restarts it. Each
  primary detects the other once it sees it alive, logs it and counts it (`Blackboard::rivals`). The first election waits for a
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

- **Guide:** no guide chapter; the [examples README](../../mycelium-blackboard/examples/README.md) walks the microgrid.
- **Runbook:** [companions § mycelium-blackboard](../operations/companions.md#mycelium-blackboard--shared-fact-pool).
- **Design:** [`plans/mycelium-blackboard.md`](../plans/mycelium-blackboard.md).
- **Code:** [`mycelium-blackboard/src/`](../../mycelium-blackboard/src/lib.rs) (`lib.rs`, `store.rs`, `wal.rs`, `http.rs`).
