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
  failure detector; `Auto` elects (the ring's negotiated rule, `mycelium::election`); `Client` never serves.
  **"Evaporated" requires prior sight** (#158): an empty resolve before the watch has ever
  *seen* the primary's advertisement is startup propagation lag, not failure — on a
  CPU-starved host the first sighting can take many intervals, and promoting on lag makes a second
  primary (takes 408 off the impostor's empty mirror while puts land on the real primary — the
  hosted-CI S13 signature, #150). It was permanent until #1176; now it heals, below.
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
  chunk ends with a lone `Take { next_id - 1 }` (the index is seeded from the WAL, and a joining mirror asks after what
  it holds, since #1176). **Not an `Ack`**, as the design proposed: an
  `Ack` for the newest id removes it from the mirror when it is live in the same chunk, and
  marks it acked in the mirror index so its replicated `Put` is refused. ER6-T's other forms
  (compaction drops `Ack`s, the state chunk carries no acked ids, and a replicated `Ack` lost to a
  running mirror with no restart — a re-drain fires only on `mirror_gap`, and the mirror's own
  check runs twice after a join) are not closed.
- **Two primaries become one** (#1176, 2026-12-26; both companions, shared half in `src/ring_handover.rs`). Every primary
  runs `watch_rivals`; `election::standing` names the one that stands, over the *holders* (a configured `Primary` is
  pinned and never yields). The loser's `give_way`: hello to the winner first, then `Serving → Draining`, then rounds of
  offer / adopt until one round answers *held* for everything, then the store is emptied and it joins as a mirror.
  Five rules carry it:
  - **An id is not an identity.** Two stores issue the same number: certain after a promotion from one fence with the old
    primary alive, possible after two elections in one instant. An item is `(term, id)` (`Lineage`); a promoted mirror
    begins a new term *and* jumps its ids; a claim's answer carries the term and its ack returns it.
  - **Completions are told, never inferred.** Both sides may have finished shared items during a partition. The primary
    now keeps the acked index too (`ItemIndex`, was the mirror's `mirror_stages`).
  - **Nothing enters a store being emptied.** `Gate` counts running operations: a phase change, then `quiesce`, then the
    last check. A check and a write without it lose the write that passed the check.
  - **In-flight work stays where it was granted** until it ends or its lease does, so late acks land.
  - **A mirror follows one primary** (`following`), and refuses `replicate` from any other: with two in the ring both
    send to every secondary, under numbers that meet. A mirror whose primary died giving way finishes the hand-over (`join`).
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
