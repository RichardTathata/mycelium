# Metrics reference

↑ [Operations](README.md)

The canonical, complete list of every Prometheus metric a Mycelium node emits.
[observability.md](observability.md) covers *how* to scrape; this is *what* the
series mean and *what to watch for*.

**What emits them.** All series appear on the node's `GET /metrics` endpoint, which
exists only when the node is built with the **`metrics`** feature (it installs the
Prometheus recorder — without it every emit below is a no-op). Some families come from
companion crates (`mycelium-wasm-host`, `mycelium-guardrails`, `mycelium-reason`) whose
metric calls are always compiled but stay silent until *the node* has that recorder; a
couple additionally need another feature or an env toggle, called out per family. Every
series carries a `cluster="<name>"` label when `GOSSIP_CLUSTER_NAME` is set
([observability.md](observability.md#naming-environments--monitoring-many-clusters)), and
Prometheus adds the usual `instance` label per node — so `sum by (cluster) (…)` aggregates
a fleet and `by (instance)` breaks it down per node.

The families:

| Family | Prefix | Source crate | Needs beyond `metrics` |
|---|---|---|---|
| [Gossip transport](#gossip-transport) | `gossip_*` | `mycelium-core` | — |
| [Emergent / diagnosis](#emergent--diagnosis) | `mycelium_emergent_*` | node (`src/agent/emergent.rs`) | detector loop on |
| [Consensus / locks](#consensus--locks) | `mycelium_consensus_*`, `mycelium_schema_mismatch` | node (`src/consensus.rs`, `src/agent/emergent.rs`) | `consensus`; detector loop for the two gauges |
| [Governor](#governor) | `mycelium_governor_*` | node (`src/agent/tuning_governor.rs`) | — |
| [Node lifecycle](#node-lifecycle) | `mycelium_locality_*` | node (`src/agent/lifecycle.rs`) | — |
| [Declared MCP bridges](#declared-mcp-bridges) | `mycelium_mcp_bridge_*` | node (`src/agent/mcp_declared.rs`) | `gateway` |
| [Artifact library](#artifact-library) | `mycelium_artifact_*` | `mycelium-wasm-host` | — |
| [Guardrails](#guardrails) | `mycelium_guardrails_*` | `mycelium-guardrails` | `compliance` (the Tier-C gate) |
| [Reason routing](#reason-routing) | `mycelium_reason_route_*` | `mycelium-reason` | — |

---

## Gossip transport

The hot-path layer-I/II counters and gauges from `mycelium-core`. The
[Grafana dashboard](../../dashboards/mycelium-grafana.json) visualises this whole family.

| Metric | Type | Labels | Meaning | Watch for / alert |
|---|---|---|---|---|
| `gossip_store_entries` | gauge | — | live KV entries held by this node — tombstones are not counted (until [deprecations §188](../guide/deprecations.md) they were); set where an application changes the store and at the GC sweep (mirrors `/stats` `store_entries`, `SystemStats::store_entries`) | unbounded growth = a writer looping, or a cap (`max_store_entries`) coming |
| `gossip_store_tombstones` | gauge | — | tombstones held by this node, beside `gossip_store_entries`, until the GC sweep collects them after the propagation window (mirrors `/stats` `store_tombstones`; §188) | growth that the sweep never brings down = tombstones not GC'd |
| `gossip_peers_connected` | gauge | — | live outbound data writers, set where the writer map changes and at the GC sweep (mirrors `SystemStats::cached_connections`, which `/stats` does not carry; the *view* is `mycelium_emergent_peers_known`). A live writer is one per peer whether it holds a connected socket, is still dialling or sits in its reconnect backoff — the peers whose writer holds a socket now are `GossipAgent::connected_peers` (ER36, R11-09; [deprecations §217](../guide/deprecations.md)); control lanes are not counted (`gossip_control_lanes_connected`) | `0` while `peers_known > 0` = this node can see peers it cannot reach; a sawtooth = writers idling out and re-dialling |
| `gossip_inbound_signal_silent_rounds` | gauge | — | consecutive health ticks on which no signal frame arrived from any peer while this node knew one; `0` the tick after one arrives (mirrors `/stats` `inbound_signal_silent_rounds`; #917). The node's own reading of whether anyone forwards to it. It counts any signal frame: An Individual frame sent directly to a pinned peer (`connect_peer`) or a brief re-add on a SWIM BecameAlive also resets it, so a pinned RPC pair can hide the #917 condition while Cluster and Group frames still miss the node. | rising on a seed while the rest of the fleet is signalling = the seed is in no peer's forwarding set (its rendezvous keepers have all lost it from their views, `what-is-proven.md` § seed-inbound-route-residual); rising everywhere at once = the fleet sends no signal. **Process-global** like the other `set`-style gauges: several agents in one process show whichever wrote last |
| `gossip_kv_writes_total` | counter | — | KV writes this node applied to its own store — every local writer: the `KvHandle` verbs, the gateway's routes (zero-ack included), soft-state registrations and refreshes, consensus, mailbox, opacity, membership and `sys/quorum/` evidence (`mycelium_core::ops::count_local_write`; until [deprecations §191](../guide/deprecations.md) the direct writers were not counted). Not inbound gossip; not a write the store refused at its cap, except from a writer that does not read the refusal (ER43's *not built*) | a sudden spike locates a hot writer |
| `gossip_wal_append_failures_total` | counter | — | WAL appends whose write or sync failed at the disk (`ENOSPC`, `EIO`): since the writer's group commit (identity-and-lifecycle §9 O11) a failure is a batch's, and **every member of the failed batch counts** — each is an append with no WAL record, so totals match the one-at-a-time writer's; a failed `sync()` with no append in its batch counts one. Each failure poisons the writer, and the members are counted in `dropped_appends` too (deprecations §170) | **any value = this node's WAL is refusing appends until a snapshot repairs it** — `/health` says so (`persistence.wal_refusing_appends`); check the disk |
| `gossip_dir_syncs_passed_over_total` | counter | — | directory syncs passed over on a pre-existing ancestor of a journal, a companion WAL or the `[persistence]` directory — its filesystem does not do directory fsync (`EINVAL`, `ENOTSUP`) or the process may not read it (mirrors `SystemStats::dir_syncs_passed_over`; external review 2026-10-31 R6). Process-wide | `> 0` = an entry above the data directory may not survive a power loss; the first case's `warn` names the directory — expected on a read-only root (squashfs) under a writable data mount, unexpected on the data filesystem itself |
| `gossip_wal_inbound_in_flight` | gauge | — | inbound records applied to the store and not yet on the WAL's channel (mirrors `/health` `persistence.inbound_in_flight`); while it is non-zero this node answers a replica-sync query `failed` (external review 2026-10-31, F3) | persistently non-zero = the WAL channel is full under `flush` and inbound sends wait on it — replica-sync receipts will name this node `missing`; a short spike per frame is normal. **Process-global:** the recorder is one per process (`src/agent/http/mod.rs`) and the series has no node label, and this gauge moves by increment and decrement — so several agents in one process (tests, an in-process fleet) **sum** into it, where the `set`-style gauges beside it (`gossip_store_entries`, `gossip_peers_connected`) show whichever agent wrote last. Per agent, read `/health` |
| `gossip_wal_appends_refused_total` | counter | — | appends refused by a poisoned WAL writer (no WAL record; a caller awaiting an ack was told `failed`) | rising while `wal_append_failures_total` is flat = the repairing snapshot keeps failing too; read its `warn` line |
| `gossip_wal_syncs_total` | counter | — | `fdatasync`s the KV WAL's writer ran for appends and for `sync()` (not a snapshot's own); since group commit one covers a whole batch (identity-and-lifecycle §9 O11) | under `sync_mode = "flush"` (every append syncs) well below `gossip_wal_batch_appends_total` under load = batches are sharing syncs, equal to it = every append synced alone (a quiet node, or a serial producer). Under the default `async`/`os` only required-sync appends and `sync()` sync, so it is below the appends with or without group commit: compare it with the required-sync writes instead (a mint is two) |
| `gossip_wal_batches_total` | counter | — | batches the KV WAL's writer committed (one write each) | `gossip_wal_batch_appends_total / gossip_wal_batches_total` is the mean batch: 1 on a quiet node, up to 4 096 under a burst |
| `gossip_wal_batch_appends_total` | counter | — | appends the KV WAL's writer committed in those batches | — |
| `gossip_wal_inbound_lead_waits_total` | counter | — | times a connection reader under `sync_mode = "flush"` found the bounded inbound lead all taken — its received records queued and not yet synced, shared by every reader, half the WAL writer's channel (`2 × snapshot_wal_threshold`, at least 512: 20 000 by default) — and waited for the writer's sync before queueing its next record (mirrors `WalHandle::inbound_lead_waits`; identity-and-lifecycle §9 O11, PR 2, `deprecations.md` §207) | rising = the disk is behind what the readers receive: the receive path is slowed to the disk, as designed, and the node's own writes keep the other half of the channel; steadily rising = check the disk's sync latency |
| `gossip_kv_deletes_total` | counter | — | KV deletes (tombstones) this node applied to its own store, by every local writer, as `gossip_kv_writes_total` (§191) | — |
| `gossip_anti_entropy_rounds_total` | counter | — | Merkle anti-entropy reconciliation rounds run — counted at the receiver of each `StateResponse`, so **at a provider each control-lane warm-up from a gateway also counts one** (the lane's empty first frame, and its keepalive each idle window while cancellable calls keep coming, the last one up to 30 s after they stop; #952, [deprecations §209](../guide/deprecations.md#209-a-gateway-opens-its-control-lane-to-a-provider-when-it-dispatches-a-cancellable-call-not-at-the-calls-cancel-2430-952)) | flat-lining while peers are up = anti-entropy stalled; **while cancellable calls flow, a provider's warm-ups keep it rising, which can mask an anti-entropy stall** there — read it beside `gossip_control_lanes_connected` at the gateways |
| `mycelium_kv_future_stamps_total` | counter | `door` ∈ `anti_entropy` · `data` · `signed_data` | inbound KV entries stamped beyond this node's wall clock plus `max_clock_drift_ms`, by the door they came through — **counted and still applied** (mirrors `/stats` `kv_future_stamps_by_door`, `SystemStats::kv_future_stamps`; critique plan CR13, step 1). Never emitted with the bound at `0` | any value = **a far-future stamp is in circulation; the count does not say who sent it**. Three causes: a sender's clock ahead; this node's clock behind; and honest senders with good clocks whose own clocks were pulled to the limit by a stamp they heard, so their next writes count everywhere. Entries, not incidents: a held entry is recounted by anti-entropy while its bucket differs, and a member can raise the figure at will. An entry so stamped holds its key until the wall clock passes it — read [observability](observability.md#reading-stats) before acting on it |
| `gossip_anti_entropy_replies_skipped_total` | counter | — | `StateRequest`s not answered because this node's reply to the same peer was still in flight — at most one per peer (2.32, row B; mirrors `SystemStats::anti_entropy_replies_skipped`) | rising for one peer = that peer accepts and does not read. With SWIM on (default) the requester re-syncs on its resync cooldown; with SWIM off it asks only on first contact or a bootstrap peer's return, so a skip waits for that |
| `gossip_inbound_frames_stalled_total` | counter | — | inbound gossip connections closed because a frame **being received** stopped moving: no byte for `peer_read_stall_timeout_ms`, or below `peer_min_rate_bytes_per_sec` (1 KiB/s by default) after it (2.32, #602's review; mirrors `SystemStats::inbound_frames_stalled`) | a burst = sockets that start a frame and stop; steady with a healthy peer = its link (shared among its senders) is slower than the floor |
| `gossip_inbound_per_source_refused_total` | counter | — | inbound connections refused because their source IP was already at `max_connections_per_source` (opt-in; 2.32; mirrors `SystemStats::inbound_per_source_refused`) | rising = one address opening more connections than the cap; behind a NAT, raise the cap |
| `gossip_outbound_stalls_total` | counter | — | outbound writer connections failed because the peer accepted no byte for `peer_write_stall_timeout_ms` (2.32, #602's re-review; mirrors `SystemStats::outbound_stalls`) | rising for one peer = it accepts and does not read (or applies a chunk slower than the bound — see `configuration.md`) |
| `gossip_outbound_self_connects_total` | counter | — | outbound dials (a peer data writer's or a control lane's) refused because the socket connected to itself: a dial to a closed port on this host whose ephemeral source port equalled the destination port (TCP simultaneous open, Linux). The socket is dropped before a byte is written, releasing the port the down peer binds to come back (#895; mirrors `SystemStats::outbound_self_connects_refused`, `/stats` `outbound_self_connects_refused`) | any value = a peer on this host was down while this node dialled it; rare per dial, so a steady rate means many dials to a down local peer |
| `gossip_removed_member_frames_refused_total` | counter | `frame` ∈ `ping` · `state_request` · `signal` · `data` · `signed_data` | frames the gossip read loop refused because their origin (for `signed_data`, its signer too) is a removed member — closure plan C5, **refused as before, now counted** (mirrors `/stats` `removed_member_frames_refused_by_frame`, `SystemStats::removed_member_frames_refused`; `deprecations.md` §204) | any sustained rate = **a removed member still sending**: on a session it opened before its removal, until the removal closes it (a short window, counted in `gossip_sessions_closed_by_removal_total`); otherwise on a session without TLS; or forwarded by a member that has not applied the removal. Frames, not members; a member can raise it by naming a removed member as an unsigned frame's origin. On a TLS mesh read it beside `gossip_mesh_handshakes_refused_total{reason="removed"}` |
| `gossip_mesh_handshakes_refused_total` | counter | `reason` ∈ `removed` · `no_identity_key` · `unreadable_names` · `client` · `consent` · `revoked` | mesh TLS handshakes refused by the fleet's own certificate checks after the CA chain verified, either side (mirrors `/stats` `mesh_handshakes_refused_by_reason`, `SystemStats::mesh_handshakes_refused`; `deprecations.md` §204) | `removed` rising = **a removed member redialling** (the TLS door); `client`/`consent` = a service or consent key offered to the gossip port; `revoked` = a revoked key still in use. Handshakes, not peers. A foreign chain is not counted |
| `gossip_sessions_closed_by_removal_total` | counter | — | inbound mesh TLS sessions closed because the peer their certificate names was removed while they were open, on the session's next frame (C5; mirrors `/stats` `sessions_closed_by_removal`, `SystemStats::sessions_closed_by_removal`; `deprecations.md` §204) | one per session (a member usually holds two: its data writer and its control lane); judged by the certificate, never a frame's origin. Afterwards a redialling removed member shows in `gossip_mesh_handshakes_refused_total{reason="removed"}` |
| `gossip_signal_ttl_clamped_total` | counter | — | received signals whose hop budget (`ttl`) exceeded this node's `default_ttl`, relayed with it clamped to that, as a received KV write's always was (#960; mirrors `/stats` `signal_ttl_clamped`; `deprecations.md` §212) | 0 in a fleet that shares one `default_ttl`; a rising count = a peer configured with a larger `default_ttl` (a mixed fleet, whose larger senders lose reach here) or a hand-built frame |
| `gossip_signal_later_copies_more_hops_total` | counter | `first` ∈ `spent` · `relayed` | received messages a later copy of which carried more hops left (clamped budgets compared) than the copy this node first passed on, and was dropped as already seen — once per message, not per copy (RG5 step 1; mirrors `/stats` `signal_later_copies_more_hops` and, for `first="spent"`, `signal_later_copies_more_hops_spent_first`). `spent`: the first copy had no hops left, so this node relayed the message to no one; `relayed`: it relayed it, less far than the later copy would have | detection only. `spent` rising = members first reached at the end of the hop budget while a copy with budget left was on its way (#1008's full-mesh case); read beside `signal_relays_hops_spent`. Either rising in steady state = first arrivals by long paths: `default_ttl` short for the chains of first arrivals, or slow direct paths |
| `gossip_control_lanes_connected` | gauge | — | live control-lane writers (B1, `docs/design/control-lane.md`): second connections to peers for the closed set of control kinds, set where the lane map changes and at the GC sweep (mirrors `SystemStats::control_lanes_open`). **Not** counted in `gossip_peers_connected` | non-zero while no control kind is in use = a bug; at most one per peer with control traffic in the last `writer_idle_timeout_secs` |
| `gossip_control_lane_sent_total` | counter | — | control-frame copies that entered a lane; each frame also went by the shared path (B1; mirrors `SystemStats::control_lane_sent`) | — |
| `gossip_control_lane_full_total` | counter | — | copies refused because the peer's lane (64 frames) was full; the shared copy went (mirrors `control_lane_full`) | rising = more control frames to one peer than the lane's depth; a PR that adds a control kind states its rate |
| `gossip_control_lane_connect_failed_total` | counter | — | lane connects that failed (mirrors `control_lane_connect_failed`). A handshake refused after the TCP connect — a per-source cap's accept-and-close — starts a 300 s backoff for that peer's lane; a failed TCP connect (the peer down) or a handshake timeout waits only the reconnect backoff | rising under TLS = a peer's `max_connections_per_source` refuses the second connection: raise it to 2 per node behind one address, or set `control_lane = false` on the senders |
| `gossip_control_lane_yielded_total` | counter | — | lanes closed because the peer's data writer is not connected (mirrors `control_lane_yielded`), each lane once — by whichever of its own tick or batch check and a control frame closes it first; a lane that stopped idle or on a failed connect or write is not counted, even if a control frame meets it as it stops (#944). A lane yields at once when a control frame finds the data writer unconnected, else within its tick (a quarter of the reconnect backoff, 50 ms–1 s). Under a per-source cap of 1, a lane opened while the peer had no data writer (or an exited one) can cost **each** new data writer one refused connect and one reconnect backoff, during which its frames are dropped (at `reconnect_backoff_secs = 0`, retries within the 50 ms tick) | rising with `gossip_inbound_per_source_refused_total` at the peer = its cap is 1 per address; raise it to 2 |
| `gossip_control_lane_dropped_total` | counter | — | copies a lane took and did not write (a failed connect or write, a yield, an eviction or shutdown — a batch of unknown fate included, #867); not in `gossip_frames_dropped_total` (mirrors `control_lane_dropped`) | rising over plaintext with `connect_failed` flat = a per-source refusal plaintext cannot see |
| `gossip_control_late_duplicates_total` | counter | — | requests of a control kind refused as caller-envelope replays — the slow twin of a lane's dual send; counted here instead of `caller_envelopes_replayed` (mirrors `control_late_duplicates`) | — |
| `gossip_control_lane_connect_ms` | histogram | — | how long each successful lane connect (TCP + TLS handshake) took, in ms, in buckets from 1 ms to 30 s (a summary until [deprecations §189](../guide/deprecations.md)); the first control frame to a peer pays it (`SystemStats::control_lane_last_connect_ms` holds the latest) | high on a WAN or a loaded node = the first cancel to a peer is late by this much |
| `gossip_swim_local_health_multiplier` | gauge | — | the SWIM failure detector's local health multiplier, 1 to 4: this node's probe and suspicion timeouts are stretched by it because its own timers ran late or answers arrived after their probes timed out (once per probe) (identity-and-lifecycle §9 O15, #868; mirrors `/stats` `swim_local_health_multiplier`); set once a protocol period | above 1 = this node, or its path to a peer, is slow, and it is discounting its own evidence; a peer really gone is declared `Dead` up to 4× later |
| `gossip_swim_suspicions_held_by_traffic_total` | counter | — | SWIM suspects not promoted to `Dead` at their deadline because frames from them were read within the window, once per suspicion (§9 O15; mirrors `/stats` `swim_suspicions_held_by_traffic`) | rising = probe acks lost while the peer's connections carry traffic — a UDP path blocked one way, or this node reading acks late |
| `gossip_swim_gossiped_dead_held_total` | counter | — | `Dead` facts gossiped by another member that this node took as its own suspicion, because it had accepted a frame from the member within its own window (§9 O15; mirrors `/stats` `swim_gossiped_dead_held`) | rising = members disagree about a peer; one of them cannot hear what this node still hears |
| `gossip_inbound_connections_timed_out_total` | counter | — | inbound gossip connections closed because the TLS handshake or the first frame's first byte missed `handshake_timeout_ms`, or the connection was silent for `inbound_idle_timeout_secs` (2.32, row B; mirrors `SystemStats::inbound_connections_timed_out`) | a burst = sockets that connect and never speak; a steady rate with healthy peers = `inbound_idle_timeout_secs` not above the fleet's `writer_idle_timeout_secs` |
| `gateway_connections_timed_out_total` | counter | — | gateway connections (`http_port`) closed because the TLS handshake or the request's preface missed `handshake_timeout_ms` (external review 2026-10-31, R5; mirrors `SystemStats::gateway_connections_timed_out`) | a burst = sockets that connect to the gateway and never speak |
| `gateway_connection_cap_waits_total` | counter | — | times the gateway's accept loop found every `gateway_max_connections` permit held and stopped accepting until one returned (R5; mirrors `SystemStats::gateway_connection_cap_waits`) | rising = the cap is reached: long-lived streams, a flood, or a cap below the load — and `/health` / `/ready` wait meanwhile |
| `gateway_connections_open` | gauge | — | gateway connections open now, each holding a `gateway_max_connections` permit (R5; mirrors `SystemStats::gateway_connections_open`) | near the cap = raise `gateway_max_connections` or find what holds connections |
| `gossip_messages_received_total` | counter | — | gossip frames received from peers | zero on a node that should have peers = isolation/partition |
| `gossip_frames_dropped_total` | counter | — | outbound frames a peer data writer accepted and that never left: taken during its reconnect backoff, held through a failed connect or connect timeout, oversize `FrameTooLarge`, or queued when it stopped (#867) | sustained growth = raise `GOSSIP_WRITER_CHANNEL_DEPTH` ([tuning.md](tuning.md)), or a peer that is down; `/stats` `dropped_frames` holds these plus what this metric does not count: the shard and writer `Full` drops, a write refused by a dead shard (local or a received write's forward), and a shard copy no writer took or a respawned writer closed at once (#953; none counted during a clean shutdown) |
| `gossip_frames_fate_unknown_total` | counter | — | frames of a peer data writer's batch whose write failed (I/O error, the write stall) or was interrupted by an eviction or shutdown: some may have reached the peer, so they are **neither delivered nor dropped**, and not in `gossip_frames_dropped_total` (#867; mirrors `/stats` `frames_fate_unknown`, per writer `WriterEntry::fate_unknown`) | rising beside `gossip_outbound_stalls_total` = a peer that stops reading; alone = connections reset under writes |
| `gossip_frames_dropped_on_evict_total` | counter | — | frames that never left a peer data writer because it stopped — evicted (SWIM, de-pin, shuffle, reconcile, C5 removal), shut down, idled out as a frame was accepted, or lost its spawn race; also in `gossip_frames_dropped_total` (#867; mirrors `/stats` `frames_dropped_on_evict`) | rising with membership churn is expected; rising on a quiet fleet = writers evicted while busy |
| `gossip_electorate_routes` | gauge | — | electorate routes this node holds: direct routes to the proposers of `Group(g)` proposals its consensus listener admitted, with `g` ≤ its resolved fan-out `k`, opened only while `consensus_votes_to_proposer` is on (#874 PR 3a; mirrors `/stats` `electorate_routes`, `SystemStats::electorate_routes`; [deprecations §227](../guide/deprecations.md#227-electorate-routes-a-voter-holds-a-direct-route-to-a-proposer-it-heard-while-consensus_votes_to_proposer-is-on-2440)). Set when a route opens or is removed (released at the health tick, or replaced by a new route), so the series is **absent** until the first route opens, and reads `0` only after routes have drained. At most `k`, `k` as resolved when each entry opened; it does not shrink when `k` falls, it drains as entries release. **Process-global** like the other `set`-style gauges | absent with the switch on while this node votes in small groups = no route opened yet: no proposer admitted, every group larger than `k`, or every proposer already a forwarding target or pinned (no route needed); `0` = routes opened and all released since; held at `k` = the set is full and new routes are refused unless an entry is replaceable — read `gossip_electorate_route_floods_total` beside it |
| `gossip_electorate_route_floods_total` | counter | — | `Individual` frames (votes, promises, refusals, RPC) to a peer with an electorate route that flooded because the route's writer was not connected — dialling, backing off or gone; for a peer that is also a forwarding target or pinned, its writer backing off (§227; mirrors `/stats` `electorate_route_floods`, `SystemStats::electorate_route_floods`). Each is also counted in `/stats` `individual_flood_fallbacks`; the frame still reaches the proposer through relays | a few as each route warms (the promise races the dial) are expected; **a sustained rise beside `individual_flood_fallbacks` = the routes are not holding**: proposers this node cannot dial, or that refuse it at `max_connections` / `max_connections_per_source` — [tuning.md](tuning.md#electorate-routes-consensus_votes_to_proposer) |
| `gossip_signals_emitted_total` | counter | `scope` | signals emitted, by admission scope | — |
| `gossip_signals_delivered_total` | counter | `kind` | signals delivered to a local subscriber, by kind | — |
| `gossip_signals_rejected_total` | counter | — | signals rejected at delivery: a suppressed kind, and (2.41.0; `deprecations.md` §182) a Cluster, Group or Groups signal **shed under load** — received from a peer, or emitted by this node — before any subscriber saw it (mirrors `/stats` `signals_shed_inbound` + `signals_shed_local` plus suppressions). Before the consensus drop counters only a suppression reached it | a rising rate = admission or opacity is suppressing signals; a shed consensus message is not re-sent inside its ballot — read `/stats` `consensus_signal_drops` for which kind |
| `gossip_signal_client_evictions_total` | counter | — | client serve streams (`GET /gateway/rpc/serve/{kind}`) closed because a receiver this node serves the kind with itself registered for it — each told with a terminal `evicted` event (post-360 row R; mirrors `SystemStats::signal_client_evictions` and `/stats`). A transient listener (`signal_once`, a request's reply) never evicts | rising = an SDK worker and an in-process handler contend for one kind on this node; serve it one way ([rbac](rbac.md)) |
| `gossip_signal_handler_drops_total` | counter | — | signals dropped because a local subscriber's channel was full — that subscriber's own loss (2.32, row B; mirrors `SystemStats::signal_handler_drops`). Since 2.32 the kind's fill is its least-full **work-bearing** subscriber: a full one no longer holds the kind at 1.0 for the others, and an SSE tap is never counted | rising = an SSE client, serve stream or `signal_rx` loop is not reading; the others of its kind are unaffected |
| `gossip_signal_log_kinds_evicted_total` | counter | — | signal kinds the sender log evicted, least recently seen first, to make room at `SIGNAL_LOG_MAX_KINDS` (4096); subscribed or queried kinds are never evicted (2.32; mirrors `SystemStats::signal_log_kinds_evicted`) | any value = some sender is inventing kinds, or the fleet uses more than 4096 |
| `gossip_signal_log_kinds_refused_total` | counter | — | new signal kinds refused because every tracked kind was exempt from eviction (subscribed or queried) (2.32; mirrors `SystemStats::signal_log_kinds_refused`) | any value = this node subscribes to or queries more than 4096 kinds |
| `gossip_quorum_evidence_skipped_total` | counter | — | `sys/quorum/` evidence writes skipped: a kind past 1024 senders with evidence, or more than 4096 distinct `(kind, sender)` writes within one second (2.32, #602's round 3) | any value = a sender flood on a kind this node works on |
| `gossip_rpc_latency_ms` | histogram | — | request→response RPC latency (ms), in buckets from 1 ms to 30 s (exported as a summary, with no `_bucket` series, until [deprecations §189](../guide/deprecations.md)). The buckets are set by the recorder the library installs; an application with its own `PrometheusBuilder` applies `mycelium::metrics_buckets::LATENCY_BUCKETS_MS` to each of `metrics_buckets::HISTOGRAM_METRICS`, or gets summaries | use `histogram_quantile(0.99, sum(rate(…_bucket[5m])) by (le))`; p99 climbing = peers slow/opaque |

## Emergent / diagnosis

Node-local pathology gauges for the Legible-Emergence diagnosis surface. Each is the
alertable scalar behind a [diagnostics.md](diagnostics.md) pathology; the snapshot
(`/gateway/fleet`) carries the relational detail and `/gateway/diagnose` the action.

**Emitted only when the detector loop runs** — `GossipConfig::emergent_detectors_enabled`
(env `GOSSIP_EMERGENT_DETECTORS=1`), off by default. Without the loop these gauges are
absent (the snapshot/diagnosis still work; see
[diagnostics.md §Turning it on](diagnostics.md#turning-it-on)). All are gauges with no
extra labels.

| Metric | Type | Meaning | Watch for / alert |
|---|---|---|---|
| `mycelium_emergent_governed_group_conflicts` | gauge | groups whose live membership is outside the governor band | → [governed-group conflict / thrash](diagnostics.md#governed-group-conflict--thrash-the-56-pattern) |
| `mycelium_emergent_membership_flaps` | gauge | governed groups whose membership is *flapping* (`>0` with a conflict ⇒ thrash) | → [same recipe](diagnostics.md#governed-group-conflict--thrash-the-56-pattern) — the thrash escalation |
| `mycelium_emergent_opaque_node_pct` | gauge | percent of nodes opaque (overloaded / shedding); ≥ 34 = storm | → [fleet-opacity storm](diagnostics.md#fleet-opacity-storm) |
| `mycelium_emergent_capability_coverage_gaps` | gauge | demands (`req/…`) with no fresh provider visible from here | → [capability-coverage gap](diagnostics.md#capability-coverage-gap) |
| `mycelium_emergent_role_concentration_pct` | gauge | **percent** of the fleet's live single-writer roles held by one node (`0` = too few roles/holders to say) | → [a coordinator by accretion](diagnostics.md#a-coordinator-by-accretion-p10) — a *percentage*, because a raw count fires on a small well-spread fleet |
| `mycelium_emergent_opacity_oscillations` | gauge | node/kind pairs flipping in/out of overload (unstable back-pressure) | → [opacity oscillation](diagnostics.md#opacity-oscillation) |
| `mycelium_emergent_max_staleness_ms` | gauge | oldest peer view this observer holds (ms). **No sample while it hears no peer** — staleness is then unknown, not `0` ([deprecations §190](../guide/deprecations.md)) | high = this observer's inputs are stale; qualifies its diagnoses. Absent with `_peers_heard` at `0` = an isolated observer: alert on that |
| `mycelium_emergent_peers_heard` | gauge | peers this observer is currently hearing | pair with `_peers_known` to qualify a partial view (RT1/RT2) |
| `mycelium_emergent_peers_known` | gauge | peers this observer knows exist | `_peers_heard ≪ _peers_known` = partial view → cross-check from another node |

The full per-pathology PromQL alert recipes (including the `_peers_heard`/`_peers_known`
partial-view qualifier) live in
[diagnostics.md §Prometheus alert recipes](diagnostics.md#prometheus-alert-recipes) — not
duplicated here.

## Consensus / locks

The Layer-III / distributed-lock surface. Consensus is a **CP** overlay: when quorum is
unavailable it *blocks* (a `propose` returns `ConsensusResult::Timeout`; a `consistent_get`
serves the last committed value) — it never fabricates a commit. These series make that
blocking, plus the two detection-not-prevention tripwires, alertable. The two `*_conflicts` /
`_mismatch` gauges mirror the `/stats` scalars onto Prometheus (set on the emergent detector
tick — so they need `GOSSIP_EMERGENT_DETECTORS=1`, like the emergent family; the `/stats`
scalars themselves are always present). `_timeouts_total` is event-emitted at each no-quorum
exit and needs only `consensus` + `metrics`. Distributed locks are
consensus slots (`lock/{name}`), so they ride these metrics — there is deliberately **no
per-lock gauge** (cardinality); inspect an individual lock with `GET /consensus/lock/{name}` (the route
captures the path tail, so the hierarchical slot is typed as-is; bearer when a token is set —
`consensus:read`; a lock's and a leader's slots stay readable there, a component's slot is refused,
[deprecations.md §102](../guide/deprecations.md)).

| Metric | Type | Labels | Meaning | Watch for / alert |
|---|---|---|---|---|
| `mycelium_consensus_timeouts_total` | counter | `reason` | consensus rounds that timed out without committing (no quorum) | `rate > 0` outside `reason="contended"` = the overlay is blocking → [consensus stalled](diagnostics.md#consensus-stalled--quorum-unavailable). `reason` — what other acceptors answered on the last attempt (2.31.0): `no_voters` (none — a partition, or mid-upgrade every acceptor older than 2.30.0), `promise_short` (some promised, too few), `contended` (another proposer ahead), `blocked` (top acceptance known only by digest), `quorum_short` (members heard but quorum not met — overload / quorum set too high), `all_opaque` (every member shedding load), `empty_groups` (misuse), `ballot_exhausted` (the slot's next ballot would exceed `u64::MAX` — a decided floor or ballot key at the ceiling, most likely forged; also `/stats` `consensus_ballot_space_exhausted`; 2026-10-10) |
| `mycelium_consensus_commit_conflicts` | gauge | — | cumulative split-brain double-commits (mirrors `/stats` `commit_conflicts`) | `delta > 0` = a slot was committed twice → [consensus commit conflict](diagnostics.md#consensus-commit-conflict) |
| `mycelium_consensus_decided_floor_anomalies_total` | counter | — | slots whose decided floor (`consensus/decided/{slot}`) or ballot key (`consensus/ballot/{slot}`) this node found more than `2^32` above every ballot it has itself observed for the slot (its promise, verified COMMIT ballots) — counted once per slot (mirrors `/stats` `consensus_decided_floor_anomalies`; 2026-10-10). The floor is still obeyed | `> 0` = a member likely wrote a forged floor (`u64::MAX` makes every prepare on the slot refuse); the `warn!` names the slot — find the writer of `consensus/decided/{slot}` |
| `mycelium_schema_mismatch` | gauge | — | cumulative capability payloads routed around for schema version skew (mirrors `/stats` `schema_mismatch`) | `delta > 0` = a provider has an unmigrated schema version → [schema mismatch](diagnostics.md#schema-mismatch) |

**What this node lost of the consensus messages** (2.41.0; `/stats` only — no metric family matches, beside the
shed doors' share of `gossip_signals_rejected_total`). `consensus_signal_drops` is `{kind: {door: n}}` for
`consensus.propose`, `consensus.vote`, `consensus.commit` and `consensus.nack`, by door: `shed_inbound` (received and
shed by the load-adaptive boundary) and `shed_local` (emitted and shed before this node's own listener) — **both
structurally 0 since consensus kinds are never shed** (`deprecations.md` §183; the totals `signals_shed_inbound` and
`signals_shed_local` still count every other kind; the two columns stay so a node from before the exemption reads the
same shape), `forward_full` (a relay refused by a full gossip shard), `forward_closed` (a relay refused by a dead
gossip shard — one whose task exited while the node runs; not counted during a clean shutdown; #953), `handler_full` (a full listener or proposer
channel — not always a loss to a ballot: the full channel can be a subscriber the message was not for, such as another
proposal's `vote_rx`, a carry's `page_rx`, or an SSE tap), `outbound_unqueued` (an emit not queued — a full shard, or
shutdown; every emitter, the ordered and control emits and a request answered `not_sent` included). The totals over every kind are
`signals_shed_inbound`, `signals_shed_local`, `signal_forwards_dropped`, `signal_forwards_closed` (`/stats` only),
`signal_emits_unqueued` and
`signal_handler_drops` (also on `SystemStats`). `consensus_messages_refused` is `{unverified, abstained}`: messages the
engine could not decode or verify (once per message, however many proposals here decoded it — strictly, distinct
nonces: a sender reusing a nonce after the transport seen-set's TTL is counted once until the counted set clears at
4096; every such message is still dropped), and proposals skipped
under `abstain_when_opaque`. A consensus message lost at any
of these doors is not re-sent inside its ballot; the protocol's recovery is the proposer's next ballot, so a loss
shows as a ballot that timed out (`mycelium_consensus_timeouts_total`) — or, with `max_ballots = 1`, as the
proposal's timeout. Beside the doors: `signal_relays_hops_spent` (`/stats` only, #953) counts received signals of
every kind that arrived with their hop budget spent (TTL ≤ 1) and were relayed to no one. For a Cluster or Group
signal that is not a loss when other routes cover the rest; for an Individual frame addressed to another node it can
be the frame's only copy, so a delivery failure. Rising in steady state means `default_ttl` is short for the mesh's
diameter, or the direct paths are slow enough that a signal first arrives by a long one. Beside it,
`signal_later_copies_more_hops` (and its share `signal_later_copies_more_hops_spent_first`; metric
`gossip_signal_later_copies_more_hops_total{first}`, RG5 step 1) counts messages a later copy of which, dropped as
already seen, carried more hops than the copy this node first passed on — what the spent count cannot tell apart from a
budget whose later copies were spent too.

The `*_conflicts` / `_mismatch` gauges are cumulative running totals surfaced as gauges (the
underlying `/stats` scalars only ever increment), so alert with `delta(metric[10m]) > 0`, not
`increase()`.

## Governor

Effective per-node state of the WS-C tuning governor (`/gateway/govern`), re-emitted after
every mutation and reconcile so a scrape always reflects the live governor without polling
the HTTP snapshot. See [dynamic-scaling.md](dynamic-scaling.md).

| Metric | Type | Labels | Meaning | Watch for / alert |
|---|---|---|---|---|
| `mycelium_governor_auto_enabled` | gauge | — | `1` if auto-governing is enabled on this node, else `0` | a node reading `0` you expected to auto-scale is pinned off |
| `mycelium_governor_floor` | gauge | `param` | governed floor for the hot param (`0` = no floor) | — |
| `mycelium_governor_ceiling` | gauge | `param` | governed ceiling (`-1` = unbounded) | a low ceiling capping a param under load explains a scaling stall |
| `mycelium_governor_ratchet` | gauge | `param` | ratchet direction/state (encoded `u8`) | — |
| `mycelium_governor_locally_pinned` | gauge | `param` | `1` if this param is locally pinned (a local pin wins over fleet intent) | a pinned param won't follow a `/gateway/govern` intent — expected, but explains "why didn't it move" |

## Node lifecycle

Counters the node (`mycelium`) emits about its own start and the records it keeps about itself.

| Metric | Type | Labels | Meaning | Watch for / alert |
|---|---|---|---|---|
| `mycelium_locality_withdrawals_total` | counter | — | times this node, with no `locality_path` configured, withdrew its own `cap/{self}/locality/self` — its previous run's record, restored at start or sent back by a peer — counted when the tombstone is applied; a check that finds nothing live, or a tombstone a higher-stamped copy beat, is not counted (beside `/stats` `locality_withdrawals`, `SystemStats::locality_withdrawals`, which count one node's; `deprecations.md` §220). The series counts withdrawals made after the metrics recorder is installed, summed over every node in the process. A withdrawal at start comes before the recorder and appears only on `/stats`. | a few after a restart that dropped the locality, from copies peers send back (the start-time withdrawal itself is on `/stats` only); a sustained rate = a peer keeps writing this node's locality key |

## Declared MCP bridges

Per `[[mcp_bridge]]` (`bridge` is its index in the configuration), from the node's bridge supervisor. `/stats`
`mcp_bridges` carries the same counts. Listed here are the two name counters; the feature page,
[mcp-tools.md](../features/mcp-tools.md), lists the bridge's other series.

| Metric | Type | Labels | Meaning | Watch for / alert |
|---|---|---|---|---|
| `mycelium_mcp_bridge_names_refused_total` | counter | `bridge` | names a declared `[[mcp_bridge]]`'s server listed that a connect did not register: another source on this node holds the name, or past the bridge's caps (256 names, 128 bytes each); also `/stats` `mcp_bridges[].names_refused` (`metrics` builds) | a steady rise on one bridge = its server lists a name the node already serves; see `docs/features/mcp-tools.md` |
| `mycelium_mcp_bridge_names_displaced_total` | counter | `bridge` | names a declared `[[mcp_bridge]]` registered over an installed catalogue tool of the same name (SR10: the operator's declaration outranks the install, which keeps its `cap.invoke` kind); also `/stats` `mcp_bridges[].names_displaced` (`metrics` builds) | a rise = a published tool shares a name with a declared bridge's; rename one |

## Contracts axis — receipts, control envelope, authorisation

The v3 contracts axis' counters. Every label here is a **closed set**; none is labelled by principal,
operation, resource or group. Narrative and alerting guidance:
[observability.md](observability.md#the-contracts-axis--five-counters).

| Metric | Type | Labels | Meaning | Watch for / alert |
|---|---|---|---|---|
| `mycelium_kv_receipts_total` | counter | `local_durability` ∈ `on_disk` · `buffered` · `not_configured` · `failed` | the durability rung a receipt-returning write actually reached | a large `buffered` share under `Async` is *expected* — decide deliberately that it is what you want. Any `failed` is a disk or writer fault |
| `mycelium_ae_decisions_total` | counter | `verdict` ∈ `permit` · `deny` · `indeterminate`; `mapping` ∈ `mapped` · `unmapped` · `ambiguous` | **every** authorisation decision at the gateway, permits included | the denominator for a denial *rate*. **`permit` with `unmapped` should always be zero** — non-zero is a defect, not a policy question |
| `mycelium_effects_refusals_total` | counter | `kind` ∈ `conflict` · `failed` · `delivery_unknown` · `unauthorised` · `external`, `leg` (`attribution` · `authority` for `unauthorised`; the contract's reason — `retry_without_probe` · `second_retry` · `retry_not_idempotent` · `probe_budget_exhausted` · `unresolved` · `irreversible_unobservable` · `leave_of_observable` · `egress_denied` · `wrong_state` · `no_compensation` · `compensation_not_permitted` · `declaration_mismatch` · `not_recorded` · `ledger` — for `external`; `-` otherwise) | the substrate's `metrics` feature (the counter is `mycelium::effects::counting` since adopter-surface X9; the companion's `metrics` feature forwards to it): the destination's refusals and, since adopter-surface X5, the side-effect contract's | a rising `probe_budget_exhausted` is effects whose fate no one could establish — each is an escalation waiting on a human; a rising `retry_without_probe` is a caller skipping the contract; `egress_denied` is a destination the allow-list does not name |
| `mycelium_grants_requested_total` · `mycelium_grants_verified_total` · `mycelium_grants_expired_total` · `mycelium_grants_issued_total` · `mycelium_grants_refused_total` · `mycelium_grants_revoked_total` (a grant revoked at its issuer, `POST …/revoke`) | counter | — | the grant mode (adopter-surface X3): requests an agent wrote, grants it verified, requests that expired unanswered, answers a supervisor issued or refused | `requested − issued − refused − expired` rising is supervisors not answering; `expired` rising is the agent's `grant_window` too short for the humans behind it |
| `mycelium_grants_pending` | gauge | — | open grant requests at this node, set on every request and answer | a value that stays up is work waiting on a human |
| `mycelium_grant_use_reads_total` | counter | `reading` (`tombstone` · `unverifiable` · `legacy` · `release_elsewhere` · `release_forged` · `release_replayed` · `superseded` · `not_stored`) | what a door found at a grant's use-marker key that was neither a verified marker nor *never written* — each read as **used** — and, `superseded`, its own marker or release write that lost to a newer value at the key (or a release not written because the key no longer held its marker), and `not_stored`, its marker write refused by the node's store (critique plan row CR2; `deprecations.md` §106). Also on `GET /stats` as `grant_use` | any of `tombstone`, `unverifiable`, `release_forged`, `release_replayed`, `superseded` above zero on a fleet at one version: a member wrote a marker key it does not own. `release_elsewhere` rising: clients retry a refused call at another gateway than the one that released it. `legacy`: doors older than 2.41 still run |
| `mycelium_ae_preflight_refusals_total` | counter | `reason` ∈ `action_denied` · `authority_not_established` · `evidence_not_recorded` | authorisation refusals, by kind | page on `evidence_not_recorded`: the action was refused *although permitted*, because it could not be recorded. Rising `authority_not_established` is usually a stale policy revision or an unmapped operation |
| `mycelium_control_decisions_total` | counter | `decision` ∈ `proceed` · `held` · `would-hold`; `class` ∈ the five action classes | the control envelope, per class | under `observe`, `would-hold` is the number you watch before stepping the profile ladder up ([control-profiles.md](control-profiles.md)) |
| `mycelium_gateway_call_cancel_receipts_total` | counter | `class` ∈ `stopped` · `stop_requested` · `unbounded` · `not_running` · `forgotten` · `not_registered` · `not_held` · `refused` · `delivery_unknown` · `not_forwarded` | a gateway's cancel receipts, by what the provider answered for its own stop (`GET /stats` `call_cancel_receipts`; I4) | `delivery_unknown` is never a negative: the revocation also reaches the provider by the KV. A share that rises with load is the outbound path, read beside the two counters below. `forgotten` is not known either (#956): the provider no longer keeps how the call ended, or a repeated cancel's or re-send's `not_running`, which the gateway cannot tell from that |
| `mycelium_gateway_call_cancel_forward_attempts_total` | counter | `attempt` ∈ `first` · `retry` | every cancel-forward request this gateway sent: the first of each forward, and each re-send of one not yet answered (on a back-off from 500 ms, doubling to 30 s, at most 16 — §9 O14; `GET /stats` `call_cancel_forwards.attempts`, `.retries`; I4 §9 O13) | a provider that waits for its work to end (up to 1 s) before it answers draws a re-send or two with nothing lost; read `retry` with the outcome counter below, not alone |
| `mycelium_gateway_call_cancel_forwards_total` | counter | `outcome` ∈ `answered_first` · `answered_on_retry` · `answered_after_receipt` · `unanswered` · `superseded` | how each cancel-forward ended: answered on its first attempt, first answered on a re-send (the first attempt or its answer was lost or slower), answered only after its receipt said `delivery_unknown`, not answered by its window, its attempt bound or shutdown, or replaced, settled and still re-sending, by a newer cancel of the same term (`GET /stats` `call_cancel_forwards`, which also counts cancels that `joined` a term's running forward and, as a provider, repeats that joined an answer in progress, `provider_joined`) | `answered_on_retry` and `answered_after_receipt` are the evidence for a lane of its own for control signals (§9 O13's deferred option B): sustained, the gateway's outbound queues are dropping its cancels |
| `mycelium_provider_call_cancel_exact_repeats_total` | counter | `outcome` ∈ `answered` · `unanswered` · `promoted` | as a provider: cancel-forward frames byte-identical to one it verified, met before the receive boundary — answered from its own answer (given or in progress) with no verify and no new work, or dropped unanswered (from a sender other than the envelope's `via`, a removed member, an unseen nonce past 32 for one frame, past eight waiters on one answer, no answer within the wait, or waiting on an abandoned lead) (`GET /stats` `call_cancel_forwards.provider_exact_repeats`, `.provider_exact_repeats_unanswered`; `.provider_exact_repeats_not_held` counts accepted frames not remembered, the set full — then the provider behaves as an older one; `promoted` (and `.provider_exact_repeats_promoted`) counts copies of an abandoned lead processed afresh, through the provider's check as a lead is; I4 §9 O14) | `answered` is a gateway's re-sends meeting a provider that already answered: rising with `answered_after_receipt` at the gateway, the provider is slow, not losing frames. `unanswered` above zero: a replay from another sender, or a provider whose answers stall |
| `mycelium_gateway_caller_refusals_total` | counter | `reason` | a gateway caller context that failed verification | never a fall-back to running the call as the node — any sustained rate is a misconfigured or outdated provider |

**Label stability is pinned by tests.** The decision and mapping labels are asserted to equal the
evidence document's serialised form, so a dashboard and an evidence record use the same strings and
neither can drift alone. A rename breaks both at once, which is the intent.

## Artifact library

Install lifecycle + librarian metrics for the durable artifact library, emitted by
`mycelium-wasm-host` on the node that hosts/provisions artifacts. See
[artifacts.md](artifacts.md). All counters.

| Metric | Type | Labels | Meaning | Watch for / alert |
|---|---|---|---|---|
| `mycelium_artifact_installs_started_total` | counter | — | install attempts begun on this node | — |
| `mycelium_artifact_installs_completed_total` | counter | — | installs that finished successfully | started ≫ completed+failed = installs wedged mid-flight |
| `mycelium_artifact_installs_failed_total` | counter | `stage` | installs that errored, labelled by the failing stage: `fetch` / `verify` / `place` / `activation` / `resources` / `host`, `deadline` for an install still running at its deadline (`[hosts].install_deadline_secs`, ER4-F1), and `panicked` for an install task that panicked (ER4-F2) | a rising rate at one `stage` pinpoints where provisioning breaks |
| `mycelium_artifact_tool_name_held_total` | counter | — | installed `tool/{name}` components not bridged as an MCP tool because the name was held on this node by a registration that is not the catalogue's — the operator's `[[mcp_bridge]]`, the application's native tool, a gateway-hosted tool (SR10). The install still serves `cap.invoke/tool/{name}` | a rise = a published tool shares a name with one the node already serves; rename one, or drop the node's own if the installed one should answer |
| `mycelium_artifact_catalog_lines_refused_total` | counter | `reason` | gossiped catalogue lines refused at load: `reason` = `shadow_name`, a capability name ending `.shadow` (the shadow lane's; ER4-F2) | a steady rise = a publisher keeps gossiping a line named for the shadow lane, re-read at every catalogue refresh |
| `mycelium_artifact_ineligible_skips_total` | counter | `reason` | eligibility skips: `reason` ∈ `reserved_namespace` / `kind_not_declared` / `no_runtime` / `budget` / `memory` / `disk` | rising `memory`/`disk` = this node can't host what the fleet is asking it to; `kind_not_declared` = an entry of a kind outside the stem's `[hosts].kinds`; `no_runtime` = missing runtime for the artifact kind. A presence floor counts every ineligible line it tries before the one it installs, so a steady rise on a healthy fleet can be a floor seeing cheaper lines it cannot run, not a fault |
| `mycelium_artifact_trust_list_refused_total` | counter | `setter` | calls to `Provisioner::require_provenance` / `require_reviewers` refused because the provisioner had already run its first round — the list is unchanged (SR7, [deprecations §238](../guide/deprecations.md#238-a-provisioners-trust-lists-are-fixed-after-its-first-round-unreleased-sr7)) | any — an embedder tried to change a trust list in process; with `setter="require_provenance"` and a provisioner that never set one, it runs with an empty list, which accepts any signer |
| `mycelium_artifact_presence_sheds_total` | counter | — | installs this node withdrew because a `[[presence]]` band was above its ceiling and it ranked beyond it (`prov.shed`, 2.27.0) — the decision trace names the band and the rank | a steady rate on a band = its ceiling and floor fight, or providers keep arriving above it; see *Presence ceilings* in [capability-lifecycle.md](capability-lifecycle.md) |
| `mycelium_artifact_presence_unranked_departures_total` | counter | — | providers without a `prov-shed` mark (unmarked for two advertise intervals) that left a band which then fell below its ceiling, **as observed by this node**, so summing it across stems counts one departure once per stem that saw it — and a stem counts it only if its own reconcile round saw the band above its ceiling within the 20 s before (four advertise intervals): one whose rounds are further apart (a long `--tick-ms`, a stalled round) counts none. Correlate stems by band, provider id and time; do not sum or expect every stem to agree (ER35, R18-01). During a rolling upgrade: a stem older than 2.26.0 withdrawing by its own draw; otherwise a crash, a provider registered in code that stopped (2.28.0), or a current stem that withdrew in rank before its `prov-shed` mark reached this node (a late view, within the bound in *Presence ceilings*; ER36) | an increase during a roll = upgrade the band's stems together, or raise its ceiling for the roll; outside one, check the named providers' health; see *Presence ceilings* in [capability-lifecycle.md](capability-lifecycle.md) |
| `mycelium_artifact_librarian_published_total` | counter | — | artifacts the local librarian published into the durable library | — |
| `mycelium_artifact_librarian_tombstoned_total` | counter | — | library entries the librarian tombstoned (retired) | — |
| `mycelium_artifact_librarian_manifest_absent_total` | counter | — | reconcile passes skipped because the manifest was absent while the catalogue held this publisher's rows (ER18; nothing is tombstoned on an absence) | any — a wrong `--librarian` path, an unmounted volume or an unwritten store manifest |
| `mycelium_artifact_stage_parts_swept_total` | counter | — | half-written `.part` files of an earlier process removed when a stage directory was opened (ER18) | — |
| `mycelium_artifact_probe_withdrawals_total` | counter | — | install probes withdrawn (a candidate backed out before committing) | a steady stream = artifacts repeatedly probing then withdrawing (resource churn) |

## Guardrails

Tier-C invoke-time gate counters from `mycelium-guardrails` (guide
[16 · Guardrails](../guide/16-guardrails.md)). The gate — and its tamper-evident denial
seal — needs the **`compliance`** feature (which pulls `tls`); the metric emit itself is
unconditional but only fires when the gate runs. Both counters.

| Metric | Type | Meaning | Watch for / alert |
|---|---|---|---|
| `mycelium_guardrails_admits_total` | counter | callers the Tier-C gate admitted (authorized invocations) | — (the healthy baseline) |
| `mycelium_guardrails_denials_sealed_total` | counter | unauthorized invocations the gate stopped (and sealed as an `Invoke`/`Denied` audit record) | **a rising value = unauthorized invocations are being stopped fleet-wide** — investigate the caller; each denial is provable via [audit.md §8 · Proving a guardrail stopped an agent](audit.md#8-proving-a-guardrail-stopped-an-agent) |

## Reason routing

Inference-router metrics from `mycelium-reason` (`route.rs`) — the call side that picks a
model provider and fails over. Counters, plus one gauge (0.6.0).

| Metric | Type | Meaning | Watch for / alert |
|---|---|---|---|
| `mycelium_reason_route_attempts_total` | counter | routing attempts (a provider was selected and tried) | — (the baseline) |
| `mycelium_reason_route_failovers_total` | counter | attempts that failed over from one provider to the next | **a rising value = inference providers dying or going opaque** — the router is working around them; check which providers dropped out |
| `mycelium_reason_route_no_provider_total` | counter | routes that found no eligible provider at all | rising = no provider advertises the requested capability — a coverage gap in inference |
| `mycelium_reason_route_exhausted_total` | counter | routes that tried every provider and still failed | rising = *all* providers for a request are failing — an inference outage, not a single dead node |
| `mycelium_reason_route_inflight` | gauge | calls this node's router currently has open (its local reservations, summed over providers) | a value that stays high while `attempts_total` stalls = providers holding calls open (parked or slow); per-provider detail is `InferenceRouter::inflight(node)` |

---

*Alert recipes for the emergent family: [diagnostics.md](diagnostics.md#prometheus-alert-recipes).
Reading `/stats` tripwires (not Prometheus): [observability.md](observability.md#reading-stats).*
