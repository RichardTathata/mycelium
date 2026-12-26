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
  keyed-waiter map, WAL v2 records, gateway + py/ts SDKs. **A FIFO queue per key, for items and
  for waiters** (ER7, 2026-11-27; `store.rs` `StageInner`): every keyed insert (put, complete,
  mirror apply, requeue, WAL replay) pushes, a take pops, an empty entry is removed; a
  keyed take that times out or is **dropped** (a cancelled task, a gateway client gone) has its
  registration pruned under the stage lock by the `KeyedWait` drop guard (a cold per-job key
  leaves nothing). Keyed waiters count in `waiters`. An undone hand-off (a failed send)
  re-queues at the **front**; order is arrival order except that concurrent undone hand-offs may
  come back reversed relative to each other (no sequence number, by choice). The per-key order is the live primary's: a
  requeue is not logged, so replay and `state_chunk` give id order. `take_total` is counted once,
  where an item enters in flight (`dispatch`/`dispatch_keyed` on a successful send, and the
  buffered pops after their `Take` is logged) — never by the woken taker; `metrics_snapshot`
  loads `hot_total` (Acquire, against Release increments) before `take_total`. Template matching stays the
  blackboard's territory.
- **Roles** (`TupleRole`): `Primary` serves; `Secondary` mirrors (replicate RPCs +
  heartbeat) and promotes when the primary's capability evaporates — the ring *is* the
  failure detector; `Auto` elects (lowest-candidate-id tie-break); `Client` never serves.
  **"Evaporated" requires prior sight** (#158): an empty resolve before the watch has ever
  *seen* the primary's advertisement is startup propagation lag, not failure — on a
  CPU-starved host the first sighting can take many intervals, and a promoted node never
  demotes, so promoting on lag is *permanent split-brain* (takes 408 off the impostor's
  empty mirror while puts land on the real primary — the hosted-CI S13 signature, #150).
  Seen-then-empty×2 promotes (unchanged failover latency); never-seen promotes only after
  a 10-interval orphan grace (bounded availability for a primary that died first). Gates:
  `secondary_startup_lag_is_not_evaporation` (fails on pre-fix code),
  `never_seen_primary_promotes_after_orphan_grace` (both `tests/failover.rs`). The reusable
  lesson generalizes: **in a gossip-visibility failure detector, absence-at-birth is not
  failure** — require one positive observation before treating absence as evaporation.
- **Durability:** single-lock hot path (no waiter/store TOCTOU); WAL with indivisible
  `Complete` records; compaction bumps a WAL *epoch* so a secondary's byte-offset cursor
  can't dangle. **WAL integrity (row C, 2026-10-10)** — the core's rules, mirrored in
  `store.rs` `WalWriter`: `OwnershipLock` on `<wal>.lock` (one owner); a failed append sets
  `WalInner::poison` and every later append is refused until `compact` (which
  `wants_compaction` then asks for) or a reopen; `scan_frame` tells a torn final frame
  (truncated, file + dir synced) from a corrupt one with data after it (open refused,
  `InvalidData`); compaction folds the log itself (`fold_wal`, never a memory snapshot — a
  put appends before it applies) and installs with `sync_data → rename → fsync_parent`. Limit: no checksum, so
  a length prefix corrupted past EOF reads as torn. **Maintenance runs on every WAL
  holder** (`spawn_wal_maintenance`, from `init_store`) — a primary-only repair left a
  poisoned secondary refusing every mirrored record (#597 review); a refused mirror apply
  sets `mirror_gap` and the backfill re-drains. Compaction keeps the id high-water mark. **A store with no id history starts at the clock** (ER3, 2026-11-27): `fresh_id_base` (`store.rs`, wall ms << 10 via `sim_seam`, +1024 per store in-process) for a transient store and a WAL that names no id; a WAL with history fences at `max_id + 1`. Ids are the effect identity (`tuple/{ns}/{stage}/{id}`), the in-flight key and the mirror's `admit` key, so reissuing one after a restart made new work `Replayed`. The clock assumption is [what-is-proven § fresh-id-space-not-reissued](../../../operations/what-is-proven.md#fresh-id-space-not-reissued). **A joining secondary backfills** (2026-07-10): live replication only ships
  records put while the secondary is present, so a late joiner drives the paginated
  `wal_replay` RPC at join (WAL-backed primary → WAL pages; transient primary → *state
  chunks*: live items as `Put` records, id-cursor pagination; `apply_records` dedupes overlap
  with concurrent replicates). Without this, a succession chain (A dies → B promotes → C
  joins → B dies) silently lost the pre-join backlog — redundancy looked restored but never
  was. Gate: `succession_chain_late_secondary_joins_promoted_primary` (`tests/failover.rs`),
  which also executes the full ring-driven re-pairing (C pins promoted B, ops through C,
  C's own promotion) that was previously asserted only from code-reading. **The mirror's id
  fence covers every record id** (ER6-T fence half, 2026-11-28): `apply_records` fenced only
  through `put_with_id`, so a compacted primary's `[Put 0, Ack 2]` left a mirror at 1 and a
  promotion reissued an acked id. `TupleStore::fence_past` (persisted as a lone `Take`, which
  never terminates an item) runs for `Ack`, `Take` and `Complete`'s old id; the last state
  chunk ends with a lone `Take { next_id - 1 }`. **Not an `Ack`**, as the design proposed: an
  `Ack` for the newest id removes it from the mirror when it is live in the same chunk, and
  marks it acked in the mirror index so its replicated `Put` is refused. ER6-T's other forms
  (compaction drops `Ack`s, the state chunk carries no acked ids, the mirror index unseeded at
  restart, and a replicated `Ack` lost to a running mirror with no restart — a re-drain fires
  only on `mirror_gap`) are not built.
- **Two primaries do not become one** (#1176, open). What there is (2026-12-26), in both companions, the rules pure in
  `src/election.rs`: `FirstLook` (after `settle`, elect on a view that held still, after a foreign `cap/` write *since the
  candidacy began*, both under one bound) and `RivalWatch` (another primary counts once its advertisement is written again
  after it was first seen: a dead one's lingers three refreshes). Every primary with a past, promoted or reopened from a
  log, jumps the id fence (`leave_the_old_primarys_ids`): from one fence two primaries give one id to two items, and a
  shared mirror drops the one when the other is acked. **Never read "I resolve nobody" as "I am alone"**: with a clock more
  than three refreshes ahead no advertisement resolves anywhere, a node's own included, and between three and four each does
  for part of its refresh. Counting oneself regardless split every namespace, and the promotion watch had the same fault;
  `ClockWatch` holds both back, by the stamp on the node's own advertisement. `src/two_primaries_tests.rs` performs the runbook's recovery.
- **A sync chunk is the primary's to bound** (#1180): `SYNC_CHUNK_BYTES`, half a frame, whatever the mirror asks, and always
  one whole record. A record over `MAX_RECORD_BYTES` goes as a stand-in (`encode_or_stand_in`: a `Take` naming its id, and for a
  `Complete` the `Ack` of the item it finished) — dropping it in silence would leave that item live on a mirror. Both
  limits derive from `mycelium::MAX_FRAME_BYTES`. The replay loop has no chunk limit; an offset that stands still, or more than 16
  epoch restarts, fails the attempt.
- **A promoted mirror applies nothing more** (`MirrorGate`, both crates; the review of #1183): the promotion's own replay made the
  node "joining", the old primary went on replicating to it, and with equal next ids that primary's `Ack` removed an item
  accepted here. The gate closes, and waits out an apply in progress, before anything is accepted; `mirrors()` skips a node that
  advertises primary.
- **A `Complete` is replicated whatever its size.** Only a `Put` obeys `mirror_payload_limit`. Sending the `Ack` without the
  successor was rejected: the mirror would then hold neither, where today's fault at least ran the work again.
- **Discovery-wait is symmetric across the API** (#162, Run 41's API finding): every pipeline
  op (`put`/`put_keyed`/`take`/`take_by_key`/`complete`/`complete_keyed`/`ack`) resolves the
  primary via the bounded blocking path (3× `cap_refresh`) — `BackpressureMode::Raise` means
  "don't block on a *saturated* primary", never "race capability gossip". Only `depth` is
  fail-fast, deliberately: it *is* the discovery probe monitors poll. Gate:
  `client_ops_wait_for_discovery_under_default_config` (`tests/failover.rs`).
- **Naming/prefixes:** capability segments must not contain `/` → flat
  `{ns}.primary|secondary|candidate`. Owns `tuple/inflight/{ns}/{id}` +
  `sys/tuple/{node}/{ns}/…` (backpressure pheromone — deliberately NOT `sys/load/` opacity:
  hiding the primary from `resolve` under load would false-trigger promotion).
- **Gates:** `cargo test -p mycelium-tuple-space --features gateway` (+ clippy
  `--all-targets -D warnings`); integration scenario 13; `redistribution` example
  (staged `intake→sorted→routed` pipeline — single-copy `take` + atomic `complete`,
  exactly-once assertion); SDKs `mycelium-py/src/mycelium/tuple.py`,
  `mycelium-ts/src/tuple.ts`.
