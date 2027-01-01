# Persistence

## What it is

With a `[persistence]` table a node keeps its KV store and its consensus acceptor memory on disk, as a write-ahead
log and a periodic snapshot, and a restart recovers both. A write is applied to the store and then handed to the
log, never the reverse. What a write's acknowledgement means is the sync mode: under `Flush` the record is
`fdatasync`ed first, while the other modes buffer. Consensus commits and leases are synced in every mode. A node
refuses to start over persisted state it cannot read (under `on_unreadable = "refuse"`, the default), and a failed append stops the writer until a snapshot has
repaired the log, so an acknowledged record never sits behind a torn one. A failed sync stops it the same way.

The log's writer **commits what is queued under one sync**: it takes the records already waiting behind the one it
is handed (at most 4 096, or about 4 MiB), writes them in one write, syncs once if any of them needs it, and only then
acknowledges each. So a write that must be synced waits for the batch in progress and its own, not for one sync per
record ahead of it. No acknowledgement means anything different, the files are byte for byte what one-at-a-time
writing produced, and a failure fails every record in its batch. There is no setting: the writer never waits for more
records to arrive. Records the node receives from peers join those batches too: under `Flush` the connection reader
queues each one and goes on to its next frame instead of waiting for that record's sync.

## When to use it, and when not

- **Use it when** a node's data or its votes must survive a restart: a node that votes in an electorate, decides
  grants or counts for the fleet does not start without it, and the secure profile requires `Flush`.
- **Not when** you need replication to survive the loss of the node's disk: persistence is local, and other nodes
  hold copies only as gossip and anti-entropy deliver them ([durability receipts](durability-receipts.md)).

## Turn it on

Set the table. The two-domain scaffold's [`kitchen-gw.toml`](../../templates/two-domains/nodes/kitchen-gw.toml), which
CI's two-domains job starts, sets `[persistence]` with `sync_mode = "Flush"`.

- [`persistence`](../reference/configuration.md#persistence): `base_path`, under which the node writes
  `{node_id}/kv/{wal.bin,snapshot.bin}`; `sync_mode` (`Flush`, `Async` the default, or `Os`, which the writer treats
  as `Async`); `snapshot_wal_threshold` and `snapshot_interval_secs`, which bound replay time; `on_unreadable`
  (`refuse`, the default, or `quarantine`, which moves unreadable files aside and starts; the node then
  [votes no more under its name](../operations/deployment.md#persistence-modes)).
- Each record of both files has checksums. Writes that a crash left unfinished at the end of the log are cut at the start; anything else that is not what was written
  refuses it ([how to tell, and what to do](../operations/deployment.md#persistence-modes)). A file of another release is refused under `quarantine` too.
- [`wal_ack_timeout_ms`](../reference/configuration.md#wal_ack_timeout_ms), beside the table: how long a write waits for the
  log to answer, five seconds by default. Raise it for a large store, whose snapshots
  hold every write behind them ([sizing](../operations/tuning.md#wal-ack-timeout-sizing)), and on a disk known to be slow; raise the
  clients' own timeouts with it.
- **A node whose word others act on after it has restarted does not start without the table**: one that `consensus_electorate`
  tells which electorate it votes in, one that issues call mandates (`gateway_mint_call_mandates`), one with an execution
  authority, one whose gateway issues grants (`gateway_consent_principals`, or a token with the scope `grant:issue` beside an evaluator), and one whose policy counts across the fleet (`HistoryScope::FleetConsensus`, `FleetTally`). The refusal says
  which (`a_node_that_decides_for_others_does_not_start_without_persistence`). Not seen, and so not refused: that an OIDC role may issue grants. A token that may do everything, beside an evaluator, is warned
  about, at the start and by `mycelium doctor`. Attached after the start, it is a warning. An
  electorate that the node learns of later is refused at each door ([electorates](consensus-electorates.md)).
- A directory that cannot be created, or one another process owns, refuses the start by name. So does a
  `<base_path>/<node>/` that holds files and nothing a node writes: it is somebody else's, and nothing in it is touched.
- **Never start 2.x on a directory that 3.0 has used**: it empties the journals in it. Back the directory up before the upgrade
  ([upgrades](../operations/deployment.md#rolling-upgrades)).
- `a_torn_wal_tail_is_repaired_at_start_before_the_first_acknowledged_append`, in
  [`src/lib_tests.rs`](../../src/lib_tests.rs).

## See it work

No runnable example exists: the [example index](../../examples/README.md#the-capability-matrix) has no row for it;
[`receipt_ladder`](../../examples/README.md#the-capability-matrix) shows what each sync rung means to a write. The
end-to-end run is a test in [`mycelium-core/src/persistence.rs`](../../mycelium-core/src/persistence.rs):
`a_failed_append_poisons_the_writer_until_a_snapshot_truncates_the_torn_tail`; group commit's are beside it, among
them `concurrent_append_syncs_share_one_sync_and_none_is_acknowledged_before_it`; the receive path's are in
[`mycelium-core/src/connection.rs`](../../mycelium-core/src/connection.rs)
(`under_flush_every_record_the_reader_applied_is_on_disk_after_its_batchs_sync`) and [`src/lib_tests.rs`](../../src/lib_tests.rs)
(`under_flush_the_reader_takes_another_origins_frame_while_a_burst_waits_for_its_sync`; and, for the log holding only
what the store applied, `quorum_evidence_the_store_refuses_at_its_cap_is_not_appended_or_gossiped`).

## What it guarantees, and what it does not

- **Guarantees:** [`persist.configured`](../reference/guarantee-catalogue.md#persist.configured) — a restart recovers
  the KV and acceptor memory; [`persist.sync_mode`](../reference/guarantee-catalogue.md#persist.sync_mode) — a WAL
  acknowledgement is a durability claim, only under `Flush`;
  [`persist.unreadable_refused`](../reference/guarantee-catalogue.md#persist.unreadable_refused) — no start over
  state the node could not read.
- **What reaches the WAL:** every write through `KvHandle` and the gateway's KV, log and consistent doors, the
  agent state machine's records, a consumed mailbox event's delete and a registration's withdrawal (engineering
  review ER1, ER11). Soft state refreshed on a timer and aged at read (`cap/`, `req/`, `gcap/` re-asserts) is not
  appended by design: its writer re-asserts it after a restart.
- **A snapshot does not carry its own opacity mark** (`sys/load/{self}/persistence`, raised around the snapshot and
  never handed to the WAL): it is left out of the snapshot, so a restart from it does not find the node opaque (the ER11
  enumeration's F3).
- **A node's own opacity marks are not replayed from its own disk**: a requirement's and the opacity governor's
  `sys/load/{self}/…` marks are soft state with no WAL record, and a snapshot can catch one raised; at start, after
  replay and before the startup snapshot, the node clears every `sys/load/{self}/…` it holds and lets the owners derive
  them again (F1). A mark written before `start()` is cleared with them.
- **A disk that does not answer holds no write for longer than the bound**: a receipt says `unknown`, a write that required
  the sync is refused, an acceptor does not vote. The records keep their place in the log and are written when the disk
  answers ([durability receipts](durability-receipts.md)). Not bounded: the snapshot `start()` waits for, whose length is the
  store's, and the connection readers' wait at the lead below, which is backpressure on peers.
- **A node without the table that is asked to vote forgets its votes at a restart**, and then a second value can be decided where the first stood. A proposal to the whole cluster asks every node that runs a
  consensus listener, which none can know at its start, so it is not refused: the node says so at its first vote and counts each, `consensus_votes_without_persistence` on `/stats`. Give each node that
  votes the table, or name an electorate with fixed members, in which a node without it does not vote.
- **`base_path` is the node's user's alone to write.** The node follows links there, a link to a data volume for one, so whoever else can write in it decides what the node reads and overwrites.
- **A node's directory bears its name**, its address and port. One whose address changes, as a container's may, begins with an empty directory: give it an address that stays (`advertise_address`).
- **Not built:** directory fsync is assumed honoured (ext4, XFS, btrfs); on macOS `fsync` does not force the drive's
  write cache, so a laptop is development only; a plain `set` under `Flush` logs a writer failure rather than
  returning it, and a receipt is the way to ask ([deployment § Persistence modes](../operations/deployment.md#persistence-modes));
  under `Flush` a node's connection reader queues each record it receives and does not wait for that record's sync
  before it reads the next frame (identity-and-lifecycle §9 O11, PR 2; `deprecations.md` §207): every received record
  is still synced, by the writer's batch, and the readers together run at most a **bounded lead** ahead of the disk
  — half the writer's channel (`2 × snapshot_wal_threshold`, at least 512: 20 000 by default), each record holding
  its share until its batch has synced, so the other half stays free for the node's own writes. Within that lead a
  `Flush` node can apply and forward frames before the records ahead of them on that connection are on its disk; a
  reader that reaches it waits for the writer's sync (counted, `WalHandle::inbound_lead_waits`,
  `gossip_wal_inbound_lead_waits_total`).
- **Evidence:** the ledger rows
  [persisted state is repaired before the first acknowledged append](../operations/what-is-proven.md#persisted-state-repaired-before-first-acknowledged)
  and [a failed WAL append is never followed by an acknowledged one](../operations/what-is-proven.md#failed-wal-append-never-followed-acknowledged).

## Go deeper

- **Guide:** [18, contracts and receipts](../guide/18-contracts-and-receipts.md), for what an acknowledgement proves.
- **Runbook:** [deployment § Persistence modes](../operations/deployment.md#persistence-modes),
  [§ Choosing a sync mode](../operations/deployment.md#choosing-a-sync-mode-with-the-receipt-contract-in-hand) and
  [§ Backup and restore](../operations/deployment.md#backup--restore).
- **Design:** the persistence invariants in
  [runtime-invariants § Persistence](../wiki/dev/architecture/runtime-invariants.md#persistence-the-store-is-never-behind-the-wal-and-a-snapshot-never-discards-a-wal-record);
  the contract is [`contracts-receipts.md`](../design/contracts-receipts.md).
- **Code:** [`mycelium-core/src/persistence.rs`](../../mycelium-core/src/persistence.rs) (the WAL, snapshots, replay,
  repair).
