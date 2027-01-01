# Durability receipts

## What it is

A [receipt](../guide/00-concepts.md#receipt) says what a write's acknowledgement proves, by rung, and nothing above
it: local application, local sync, replica sync, and destination commit, which only a destination can give. Every
receipt is keyed by a caller-minted [`operation_id`](../guide/00-concepts.md#operation-id), stable across retries,
with an attempt id per try; a retry through a retry verb with different content under the same id is a conflict. A timeout answers
[`DeliveryUnknown`](../guide/00-concepts.md#delivery-unknown) — the rungs reached so far, then unknown, never a
negative. Local sync has five states, and [`Buffered`](../guide/00-concepts.md#buffered) — survives a process crash,
lost to a power failure — is a different claim from on-disk, not a weaker one. `Unknown` is no claim at all: the node's log
had not answered when the write stopped waiting for it, so the record is neither durable nor failed as far as anyone knows.

## When to use it, and when not

- **Use it when** a caller must know whether a write is on this node's disk, or on other nodes' disks, before it
  acts on it — rather than reading a `bool` that says the write was queued.
- **Not when** you need to know a business effect happened: that is rung 4, a [destination commit](destination-commit.md).

## Turn it on

This feature is turned on in code: the receipt methods are on every node's KV handle; what they can establish
depends on [persistence](persistence.md) and its sync mode.

- [`set_with_receipt`](../../mycelium-core/src/kv_handle.rs): the write and its [`WriteReceipt`](../../mycelium-core/src/receipt.rs),
  whose [`LocalDurability`](../../mycelium-core/src/receipt.rs) is the rung-2 state.
- [`set_requiring_sync`](../../mycelium-core/src/kv_handle.rs): the one write the substrate refuses unless it is
  synced.
- Retrying: [`retry_with_receipt`](../../mycelium-core/src/kv_handle.rs) and
  [`retry_requiring_sync`](../../mycelium-core/src/kv_handle.rs) reuse the prior receipt's stamp, so the retry ranks
  as the same operation, and refuse different content under its id as a `Conflict`;
  [`prepare_write`](../../mycelium-core/src/kv_handle.rs) then [`commit_prepared`](../../mycelium-core/src/kv_handle.rs)
  (or `commit_prepared_requiring_sync`) mint the identity before anything is sent, so it survives the caller's own
  restart if the caller persists the prepared token. Calling `set_with_receipt`
  again is not a retry: it ticks a fresh stamp and the write ranks differently.
- [`set_with_replica_sync`](../../src/agent/kv_quorum_ext.rs): rung 3 — which peers have persisted the record,
  with the ones that did not answer kept apart as missing. It returns when every peer has answered that it has, or at the
  timeout, so one dead peer costs the whole of it: choose a timeout the caller can wait each time.
- `POST /gateway/kv/quorum` (`set_with_min_acks`, `setWithMinAcks`): rung 3 for a number of peers. It answers when `min_acks` of them hold
  the write on disk, and waits for no other. Where fewer are known that could, because the rest have no `[persistence]` or there are not so many, it
  says `too_few_replicas` after a second and not `timeout` at the end; the write stands either way. A write that found a newer value at its key is not `ok`: `superseded`, at once (`src/agent/http/min_acks_tests.rs`).
- [`persistence`](../reference/configuration.md#persistence): without it rung 2 is `NotConfigured`.
- [`wal_ack_timeout_ms`](../reference/configuration.md#wal_ack_timeout_ms) (5 s) and
  [`gossip_room_timeout_ms`](../reference/configuration.md#gossip_room_timeout_ms) (2 s): how long a write waits for its own
  log and for room in a gossip shard. **A client's timeout must be longer than the two together.**
- `a_receipt_names_its_rung_and_nothing_above_it`, in [`mycelium-core/src/receipt.rs`](../../mycelium-core/src/receipt.rs).

## See it work

The [example index](../../examples/README.md#the-capability-matrix) lists
[`receipt_ladder`](../../examples/README.md#the-capability-matrix): one write climbing the rungs, each receipt saying
what it proves, run in CI.

## What it guarantees, and what it does not

- **A write this node's own store refuses climbs no rung** (engineering review ER43): at the live-entry cap
  ([`max_store_entries`](../reference/configuration.md#max_store_entries)) `set_with_receipt`, `commit_prepared` and
  the required-sync verbs answer `ReceiptError::StoreFull` — nothing applied, appended to the WAL or gossiped. The
  required-sync path holds a live-entry slot from before its WAL sync to its apply, so the record it synced is the one
  applied and a concurrent new key is the one refused; a peer's record the store refuses is not appended either. So a
  value answered `StoreFull` is on no WAL of this node. **Replay applies no cap** (ER43's review round 2): it restores
  what the store applied, whatever the WAL's order, so a write acknowledged `on_disk` is held after a crash unless a
  later write replaced it (`a_synced_write_keeps_its_slot_and_a_crash_restores_exactly_what_was_acknowledged`,
  `replay_restores_an_acknowledged_write_whatever_the_wal_order_of_the_slot_it_took`). Two consequences, by design: a
  value one of the substrate's own writers appended though the store refused it (the *not built* list below) loads at
  restart — its peers hold it anyway; and a cap lowered between runs is loaded over, not enforced by dropping entries
  at random — new keys are then refused until the store falls below it. Over HTTP the KV doors answer
  `507 store_full` with `application: refused`, and a 200 from `POST /gateway/kv`, `/gateway/kv/quorum`,
  `govern/topology-override` and the prompt `PUT` names rung 1 as `application`.
- No guarantee or rule id of its own: rung 2's meaning under each sync mode is
  [`persist.sync_mode`](../reference/guarantee-catalogue.md#persist.sync_mode), on the [persistence](persistence.md) page, and the regression floor pins today's `bool`s.
- **A receipt write never waits without a bound.** Past the log's bound it answers `unknown`, with
  `local_durability_detail` over HTTP and never `local_durability_error`; past the shard's, `queued_for_gossip: false`, and
  anti-entropy carries the value. The bound ends the wait, not the write: the log writes a record it holds in its place, so a
  later write to the key still wins after a restart; one that found no room in the log's queue is counted as a dropped append
  and carried by the next snapshot, and until then this node confirms no record to a peer that asks for replica sync. A snapshot
  holds every write behind it, so a large store needs a longer bound ([sizing](../operations/tuning.md#wal-ack-timeout-sizing)).
  A required-sync write is refused having applied nothing, and its record can still come
  back at a restart. Each wait that ran out is counted (`/stats` `local_write_wait_timeouts`,
  `gossip_local_write_wait_timeouts_total{wait}`) and logged, one line a minute for each wait
  (`a_stalled_wal_writer_answers_unknown_and_never_hangs` and its siblings, `src/agent/http/local_wait_tests.rs`;
  `a_record_whose_caller_stopped_waiting_is_written_in_its_place`, `mycelium-core/src/persistence.rs`).
- **A commit's receipt keeps four answers apart** ([`cluster_propose_receipt`](../../src/agent/consensus_handle.rs),
  its group, cross-group and exclusive siblings, and the gateway's `consistent/set` and `cross_group_propose`):
  `on_disk`; `failed`, committed but not established on this node's disk, a node configured to persist whose WAL is not
  open included; `unknown`, committed and the log has not answered for its records within the bound (one bound, not one a
  record; the detail says whether it was handed them all); and `not_configured`, nothing was promised. `ConsensusResult::Committed` says only what was decided
  ([upgrade note](../guide/deprecations.md#263-a-commits-durability-is-on-its-receipt-alone-persisted-is-removed-300)). Tests:
  `a_commit_whose_wal_refuses_the_decision_is_failed_at_every_door`,
  `floor_a_commit_with_no_persistence_reads_not_configured` (`src/lib_tests.rs`).
- **Not built:** a receipt never proves that a lower rung implies a higher one, that an operation did not happen,
  that a silent peer refused, or that the business effect landed
  ([guide 18 § What a receipt never proves](../guide/18-contracts-and-receipts.md#what-a-receipt-never-proves)).
  Rung 3 since row R8 of the [external review plan](../plans/external-review-2026-10-31.md) counts a record a peer
  has applied but not yet handed to its WAL as not persisted; what R8 left is no per-record tracking (a busy peer
  answers `Failed` for any record while any inbound record is in flight, and is asked again) and the same
  apply-to-append window for a node's own local writes.
- **Evidence:** the ledger row
  [an acknowledgement names its rung and nothing above it](../operations/what-is-proven.md#ack-names-its-rung).

## Go deeper

- **Guide:** [18, contracts and receipts](../guide/18-contracts-and-receipts.md).
- **Runbook:** [deployment § Choosing a sync mode with the receipt contract in hand](../operations/deployment.md#choosing-a-sync-mode-with-the-receipt-contract-in-hand).
- **Design:** [`contracts-receipts.md`](../design/contracts-receipts.md).
- **Code:** [`mycelium-core/src/receipt.rs`](../../mycelium-core/src/receipt.rs) and
  [`mycelium-core/src/kv_handle.rs`](../../mycelium-core/src/kv_handle.rs);
  [`src/agent/replica_sync.rs`](../../src/agent/replica_sync.rs) for rung 3.
