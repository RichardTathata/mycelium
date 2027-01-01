# Metrics reference

↑ [Operations](../operate/README.md)

The canonical, complete list of every Prometheus metric a Mycelium node emits.
[watching the fleet](../operate/watching-the-fleet.md) covers *how* to scrape; this is *what* the
series mean and *what to watch for*.

**What emits them.** All series appear on the node's `GET /metrics` endpoint, which
exists only when the node is built with the **`metrics`** feature (it installs the
Prometheus recorder — without it every emit below is a no-op). Some families come from
companion crates (`mycelium-wasm-host`, `mycelium-guardrails`, `mycelium-reason`, `mycelium-tuple-space`,
`mycelium-blackboard`) whose
metric calls are always compiled but stay silent until *the node* has that recorder; a
couple additionally need another feature or an env toggle, called out per family. A
second primary of a tuple-space or blackboard namespace is not among them: it shows in the companions' own counters
([companions](companions.md#two-primaries-of-one-namespace)). Every
series carries a `cluster="<name>"` label when `GOSSIP_CLUSTER_NAME` is set
([how a fleet runs](../operate/how-a-fleet-runs.md#give-the-fleet-a-name)), and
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
| [Companion syncs](#companion-syncs) | `mycelium_tuple_sync_*`, `mycelium_blackboard_sync_*` | `mycelium-tuple-space`, `mycelium-blackboard` | — |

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
| `gossip_local_write_slow_waits_total` | counter | `wait` ∈ `wal_ack` · `wal_sync` · `shard_room` | this node's own writes that waited over a second for the log's answer or for room in a gossip shard, and got it (`/stats` `local_write_slow_waits` is the sum; logged at `warn`, one line a minute for each wait) | `wal_*` rising = a slow disk; `shard_room` = a process without CPU |
| `gossip_local_write_wait_timeouts_total` | counter | `wait` ∈ `wal_queue` · `wal_ack` · `wal_sync` · `shard_room` | this node's own writes that stopped waiting at `wal_ack_timeout_ms` or `gossip_room_timeout_ms` (`/stats` `local_write_wait_timeouts` is the sum) | any value = a receipt answered `unknown` or a frame not queued: look at the disk (`wal_*`; `wal_queue` = the log's queue stayed full as well) or at the shard's task (`shard_room`) |
| `gossip_wal_wait_timeouts_behind_snapshot_total` | counter | — | of the `wal_*` waits above that ran out, those a snapshot of the store ran beside (`/stats` `local_write_wait_timeouts_behind_snapshot`) | rising with each snapshot on a healthy disk = `wal_ack_timeout_ms` is too short for the store ([sizing](../operate/tuning-and-scaling.md#wal-ack-timeout-sizing)) |
| `gossip_wal_appends_refused_total` | counter | — | appends refused by a poisoned WAL writer (no WAL record; a caller awaiting an ack was told `failed`) | rising while `wal_append_failures_total` is flat = the repairing snapshot keeps failing too; read its `warn` line |
| `gossip_wal_syncs_total` | counter | — | `fdatasync`s the KV WAL's writer ran for appends and for `sync()` (not a snapshot's own); since group commit one covers a whole batch (identity-and-lifecycle §9 O11) | under `sync_mode = "flush"` (every append syncs) well below `gossip_wal_batch_appends_total` under load = batches are sharing syncs, equal to it = every append synced alone (a quiet node, or a serial producer). Under the default `async`/`os` only required-sync appends and `sync()` sync, so it is below the appends with or without group commit: compare it with the required-sync writes instead (a mint is two) |
| `gossip_wal_batches_total` | counter | — | batches the KV WAL's writer committed (one write each) | `gossip_wal_batch_appends_total / gossip_wal_batches_total` is the mean batch: 1 on a quiet node, up to 4 096 under a burst |
| `gossip_wal_batch_appends_total` | counter | — | appends the KV WAL's writer committed in those batches | — |
| `gossip_wal_inbound_lead_waits_total` | counter | — | times a connection reader under `sync_mode = "flush"` found the bounded inbound lead all taken — its received records queued and not yet synced, shared by every reader, half the WAL writer's channel (`2 × snapshot_wal_threshold`, at least 512: 20 000 by default) — and waited for the writer's sync before queueing its next record (mirrors `WalHandle::inbound_lead_waits`; identity-and-lifecycle §9 O11, PR 2, `deprecations.md` §207) | rising = the disk is behind what the readers receive: the receive path is slowed to the disk, as designed, and the node's own writes keep the other half of the channel; steadily rising = check the disk's sync latency |
| `gossip_kv_deletes_total` | counter | — | KV deletes (tombstones) this node applied to its own store, by every local writer, as `gossip_kv_writes_total` (§191) | — |
| `gossip_anti_entropy_rounds_total` | counter | — | Merkle anti-entropy reconciliation rounds run — counted at the receiver of each `StateResponse`, so **at a provider each control-lane warm-up from a gateway also counts one** (the lane's empty first frame, and its keepalive each idle window while cancellable calls keep coming, the last one up to 30 s after they stop; #952, [deprecations §209](../guide/deprecations.md#209-a-gateway-opens-its-control-lane-to-a-provider-when-it-dispatches-a-cancellable-call-not-at-the-calls-cancel-2430-952)) | flat-lining while peers are up = anti-entropy stalled; **while cancellable calls flow, a provider's warm-ups keep it rising, which can mask an anti-entropy stall** there — read it beside `gossip_control_lanes_connected` at the gateways |
| `mycelium_kv_future_stamps_total` | counter | `door` ∈ `anti_entropy` · `data` · `signed_data` | inbound KV entries stamped beyond this node's wall clock plus `max_clock_drift_ms`, by the door they came through — **counted and still applied** (mirrors `/stats` `kv_future_stamps_by_door`, `SystemStats::kv_future_stamps`). Never emitted with the bound at `0` | any value = **a far-future stamp is in circulation; the count does not say who sent it**. Three causes: a sender's clock ahead; this node's clock behind; and honest senders with good clocks whose own clocks were pulled to the limit by a stamp they heard, so their next writes count everywhere. Entries, not incidents: a held entry is recounted by anti-entropy while its bucket differs, and a member can raise the figure at will. An entry so stamped holds its key until the wall clock passes it — read [reading `/stats`](#reading-stats) before acting on it |
| `gossip_anti_entropy_replies_skipped_total` | counter | — | `StateRequest`s not answered because this node's reply to the same peer was still in flight — at most one per peer (2.32, row B; mirrors `SystemStats::anti_entropy_replies_skipped`) | rising for one peer = that peer accepts and does not read. With SWIM on (default) the requester re-syncs on its resync cooldown; with SWIM off it asks only on first contact or a bootstrap peer's return, so a skip waits for that |
| `gossip_inbound_frames_stalled_total` | counter | — | inbound gossip connections closed because a frame **being received** stopped moving: no byte for `peer_read_stall_timeout_ms`, or below `peer_min_rate_bytes_per_sec` (1 KiB/s by default) after it (2.32, #602's review; mirrors `SystemStats::inbound_frames_stalled`) | a burst = sockets that start a frame and stop; steady with a healthy peer = its link (shared among its senders) is slower than the floor |
| `gossip_inbound_per_source_refused_total` | counter | — | inbound connections refused because their source IP was already at `max_connections_per_source` (opt-in; 2.32; mirrors `SystemStats::inbound_per_source_refused`) | rising = one address opening more connections than the cap; behind a NAT, raise the cap |
| `gossip_outbound_stalls_total` | counter | — | outbound writer connections failed because the peer accepted no byte for `peer_write_stall_timeout_ms` (2.32, #602's re-review; mirrors `SystemStats::outbound_stalls`) | rising for one peer = it accepts and does not read (or applies a chunk slower than the bound — see `configuration.md`) |
| `gossip_outbound_self_connects_total` | counter | — | outbound dials (a peer data writer's or a control lane's) refused because the socket connected to itself: a dial to a closed port on this host whose ephemeral source port equalled the destination port (TCP simultaneous open, Linux). The socket is dropped before a byte is written, releasing the port the down peer binds to come back (#895; mirrors `SystemStats::outbound_self_connects_refused`, `/stats` `outbound_self_connects_refused`) | any value = a peer on this host was down while this node dialled it; rare per dial, so a steady rate means many dials to a down local peer |
| `gossip_removed_member_frames_refused_total` | counter | `frame` ∈ `ping` · `state_request` · `signal` · `data` · `signed_data` | frames the gossip read loop refused because their origin (for `signed_data`, its signer too) is a removed member — closure plan C5, **refused as before, now counted** (mirrors `/stats` `removed_member_frames_refused_by_frame`, `SystemStats::removed_member_frames_refused`; `deprecations.md` §204) | any sustained rate = **a removed member still sending**: on a session it opened before its removal, until the removal closes it (a short window, counted in `gossip_sessions_closed_by_removal_total`); otherwise on a session without TLS; or forwarded by a member that has not applied the removal. Frames, not members; a member can raise it by naming a removed member as an unsigned frame's origin. On a TLS mesh read it beside `gossip_mesh_handshakes_refused_total{reason="removed"}` |
| `gossip_mesh_handshakes_refused_total` | counter | `reason` ∈ `removed` · `no_identity_key` · `unreadable_names` · `client` · `consent` · `revoked` · `other_fleet` · `ended` | mesh TLS handshakes refused by the fleet's own certificate checks after the CA chain verified, either side (mirrors `/stats` `mesh_handshakes_refused_by_reason`, `SystemStats::mesh_handshakes_refused`) | `removed` rising = **a removed member redialling** (the TLS door); `client`/`consent` = a service or consent key offered to the gossip port; `revoked` = a revoked key still in use; `ended` = [a certificate to renew](cert-rotation.md#renewing-a-certificate). Handshakes, not peers. A foreign chain is not counted |
| `gossip_identity_cert_days_left` | gauge | — | whole days until this node's certificate ends, negative once it has; set at each round of the identity upkeep. Alert below 60: [renew it](cert-rotation.md#renewing-a-certificate) (`tls`) |
| `mycelium_signatures_refused_total` | counter | `domain` = a name of [the registry](../reference/signatures.md#the-registry-of-domains), `app` for every application's, `unread` for one that is not a signature; `reason` = [the refusal's name](../reference/signatures.md#refusals) | signatures in the signing envelope that were refused. Signed in it so far: caller envelopes (`call/envelope`), the windows of `call:` mandates (`call/window`), grant-use records (`grant/use`), grants (`mandate/grant`), revocation checkpoints (`mandate/checkpoint`), proofs of possession (`mandate/possession`), clients' calls (`call/client`), decisions on grants (`grant/decision-service`, `grant/decision-consent`), the federation's credentials, catalogues and descriptors, the consensus messages, AgentFacts documents and fields, the contract net's announcements, offers, closes, awards, reports and assessments, knowledge records, stream heads and cohort declarations, rights heads, and an application's own data | rising = data signed by a key the reader does not allow, for another fleet or name, or altered. `federation/call` = a credential naming a partner the trust bundle knows, that none of that partner's usable keys signed: a forgery, a key changed on one side only, or no usable key in the bundle. Anyone who can reach `/a2a` can raise it. `consensus/message` = a peer this node holds no key for yet, or a message made in another fleet or altered. Not here: a credential of an unknown domain, or a genuine one made for another domain (`GET /stats` `federation_wrong_destination_refused`) |
| `gossip_sessions_closed_by_removal_total` | counter | — | inbound mesh TLS sessions closed because the peer their certificate names was removed while they were open, on the session's next frame (C5; mirrors `/stats` `sessions_closed_by_removal`, `SystemStats::sessions_closed_by_removal`; `deprecations.md` §204) | one per session (a member usually holds two: its data writer and its control lane); judged by the certificate, never a frame's origin. Afterwards a redialling removed member shows in `gossip_mesh_handshakes_refused_total{reason="removed"}` |
| `gossip_wire_version_refused_total` | counter | `door` ∈ `frame` · `datagram` | peers of another wire version refused before anything of theirs was decoded: a connection closed at its first frame, a failure-detector datagram dropped (mirrors `/stats` `wire_version_refused_by_door`, `SystemStats::wire_version_refused`) | 0 in a healthy fleet; rising = a node of another version is configured to reach this one: the log names its address once a minute ([deployment § Rolling upgrades](deployment.md#rolling-upgrades)). On a TLS mesh a 2.x node fails the handshake first and is not counted here |
| `gossip_wire_unreadable_total` | counter | `door` ∈ `frame` · `datagram` | messages of this node's own wire version that could not be read, and were dropped (mirrors `/stats` `wire_unreadable_by_door`) | 0 in a healthy fleet; rising = a peer whose build means other bytes by the same version (compare `wire_digest` on both `/stats`), or a damaged or hand-made message |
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
| `gossip_frames_dropped_total` | counter | — | outbound frames a peer data writer accepted and that never left: taken during its reconnect backoff, held through a failed connect or connect timeout, oversize `FrameTooLarge`, or queued when it stopped | sustained growth = raise `GOSSIP_WRITER_CHANNEL_DEPTH` ([tuning and scaling](../operate/tuning-and-scaling.md)), or a peer that is down; `/stats` `dropped_frames` holds these plus what this metric does not count: the shard and writer `Full` drops, a write refused by a dead shard (local or a received write's forward), and a shard copy no writer took or a respawned writer closed at once |
| `gossip_frames_fate_unknown_total` | counter | — | frames of a peer data writer's batch whose write failed (I/O error, the write stall) or was interrupted by an eviction or shutdown: some may have reached the peer, so they are **neither delivered nor dropped**, and not in `gossip_frames_dropped_total` (#867; mirrors `/stats` `frames_fate_unknown`, per writer `WriterEntry::fate_unknown`) | rising beside `gossip_outbound_stalls_total` = a peer that stops reading; alone = connections reset under writes |
| `gossip_frames_dropped_on_evict_total` | counter | — | frames that never left a peer data writer because it stopped — evicted (a member SWIM calls dead, C5 removal, a peer gone silent), shut down, idled out as a frame was accepted, lost its spawn race, or past its time to finish after it left the forwarding set; also in `gossip_frames_dropped_total` (mirrors `/stats` `frames_dropped_on_evict`) | rising as members die is expected; rising on a quiet fleet = writers evicted while busy |
| `gossip_individual_frames_dropped_total` | counter | `door` | copies of `Individual` frames — requests, replies, votes — this node dropped, by where: `no_route` (its own, held for a peer to give it to), `relay_no_route` (another node's, nobody further to pass it to), `shard_full`, `writer_full`, `backoff`, `dial_failed`, `writer_stopped`, `fate_unknown` (its write failed: it may have arrived), `hops_spent`, `oversize`, `rate_limited`, `unnamed` (its own, held ten seconds for the name of the target's process, which never came; or another node's that names none, which no honest node sends), `question` (the question for the name of a peer's process, or its answer, lost at any of the other doors: nobody's work, and asked again), `left_to_relays` (not handed to a writer that is backing off: relays have it, and the peer may be alive) (mirrors `/stats` `individual_frames_dropped`) | a frame none of whose copies arrived is a timeout at its sender. `dial_failed` and `backoff` = a peer that is down; `writer_full` or `shard_full` = more traffic than the queues hold; `no_route` = this node knows no one; each door logs a warning at most every 10 s, with the number since the last. **Not here:** a frame the peer never read off a connection it closed (`gossip_connections_closed_by_peer_total`), and one a handler's full queue refused (`gossip_signal_handler_drops_total` at the target) |
| `gossip_other_process_refused_total` | counter | — | signals to this node that were for another process of it, or, under `[tls]`, that a relay brought with no name: not run, and answered with this process's name (mirrors `/stats` `process_names.refused`) | some after a restart, as the callers learn the new name. Without a restart: a second node at the same address, or a relay that changes frames |
| `gossip_connections_closed_by_peer_total` | counter | — | connections of this node's peer writers that the peer closed: it stopped, restarted or refused this node (mirrors `/stats` `connections_closed_by_peer`) | what was written just before may not have been read, and this node cannot tell; a few when a peer restarts, steady = a peer that keeps closing them |
| `gossip_electorate_routes` | gauge | — | electorate routes this node holds: direct routes to the proposers of `Group(g)` proposals its consensus listener admitted, with `g` ≤ its resolved fan-out `k` (mirrors `/stats` `electorate_routes`, `SystemStats::electorate_routes`). Set when a route opens or is removed (released at the health tick, or replaced by a new route), so the series is **absent** until the first route opens, and reads `0` only after routes have drained. At most `k`, `k` as resolved when each entry opened; it does not shrink when `k` falls, it drains as entries release. **Process-global** like the other `set`-style gauges | absent while this node votes in small groups = no route opened yet: no proposer admitted, every group larger than `k`, or every proposer already a forwarding target or pinned (no route needed); `0` = routes opened and all released since; held at `k` = the set is full and new routes are refused unless an entry is replaceable — read `gossip_electorate_route_floods_total` beside it |
| `gossip_electorate_route_floods_total` | counter | — | `Individual` frames (votes, promises, refusals, RPC) to a peer with an electorate route that flooded because the route's writer was not connected — dialling, backing off or gone; for a peer that is also a forwarding target or pinned, its writer backing off (mirrors `/stats` `electorate_route_floods`, `SystemStats::electorate_route_floods`). Each is also counted in `/stats` `individual_flood_fallbacks`; the frame still reaches the proposer through relays | a few as each route warms (the promise races the dial) are expected; **a sustained rise beside `individual_flood_fallbacks` = the routes are not holding**: proposers this node cannot dial, or that refuse it at `max_connections` / `max_connections_per_source` — [tuning.md](../features/consensus-electorates.md#electorate-routes) |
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
alertable scalar behind a [diagnosing](../operate/diagnosing.md) pathology; the snapshot
(`/gateway/fleet`) carries the relational detail and `/gateway/diagnose` the action.

**Emitted only when the detector loop runs** — `GossipConfig::emergent_detectors_enabled`
(env `GOSSIP_EMERGENT_DETECTORS=1`), off by default. Without the loop these gauges are
absent (the snapshot/diagnosis still work; see
[diagnosing](../operate/diagnosing.md#ask-a-node)). All are gauges with no
extra labels.

| Metric | Type | Meaning | Watch for / alert |
|---|---|---|---|
| `mycelium_emergent_governed_group_conflicts` | gauge | groups whose live membership is outside the governor band | → [governed-group conflict / thrash](../operate/diagnosing.md#a-group-has-the-wrong-size) |
| `mycelium_emergent_membership_flaps` | gauge | governed groups whose membership is *flapping* (`>0` with a conflict ⇒ thrash) | → [same recipe](../operate/diagnosing.md#a-group-has-the-wrong-size) — the thrash escalation |
| `mycelium_emergent_opaque_node_pct` | gauge | percent of nodes opaque (overloaded / shedding); ≥ 34 = storm | → [fleet-opacity storm](../operate/diagnosing.md#many-nodes-are-too-busy) |
| `mycelium_emergent_capability_coverage_gaps` | gauge | demands (`req/…`) with no fresh provider visible from here | → [capability-coverage gap](../operate/diagnosing.md#a-service-is-not-found) |
| `mycelium_emergent_role_concentration_pct` | gauge | **percent** of the fleet's live single-writer roles held by one node (`0` = too few roles/holders to say) | → [a coordinator by accretion](../operate/diagnosing.md#one-node-does-everything) — a *percentage*, because a raw count fires on a small well-spread fleet |
| `mycelium_emergent_opacity_oscillations` | gauge | node/kind pairs flipping in/out of overload (unstable back-pressure) | → [opacity oscillation](../operate/diagnosing.md#many-nodes-are-too-busy) |
| `mycelium_emergent_max_staleness_ms` | gauge | oldest peer view this observer holds (ms). **No sample while it hears no peer** — staleness is then unknown, not `0` ([deprecations §190](../guide/deprecations.md)) | high = this observer's inputs are stale; qualifies its diagnoses. Absent with `_peers_heard` at `0` = an isolated observer: alert on that |
| `mycelium_emergent_peers_heard` | gauge | peers this observer is currently hearing | pair with `_peers_known` to qualify a partial view (RT1/RT2) |
| `mycelium_emergent_peers_known` | gauge | peers this observer knows exist | `_peers_heard ≪ _peers_known` = partial view → cross-check from another node |

The full per-pathology PromQL alert recipes (including the `_peers_heard`/`_peers_known`
partial-view qualifier) live in
[alert recipes](#prometheus-alert-recipes) — not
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
| `mycelium_consensus_timeouts_total` | counter | `reason` | consensus rounds that timed out without committing (no quorum) | `rate > 0` outside `reason="contended"` = the overlay is blocking → [consensus stalled](../operate/diagnosing.md#an-agreement-does-not-come-about). `reason` — what other acceptors answered on the last attempt: `no_voters` (none — a partition), `promise_short` (some promised, too few), `contended` (another proposer ahead), `blocked` (top acceptance known only by digest), `quorum_short` (members heard but quorum not met — overload / quorum set too high), `all_opaque` (every member shedding load), `unrecorded` (this node could not make its own promise or vote durable), `empty_groups` (misuse), `ballot_exhausted` (the slot's next ballot would exceed `u64::MAX` — a decided floor or ballot key at the ceiling, most likely forged; also `/stats` `consensus_ballot_space_exhausted`) |
| `mycelium_consensus_commit_conflicts` | gauge | — | cumulative split-brain double-commits (mirrors `/stats` `commit_conflicts`) | `delta > 0` = a slot was committed twice → [consensus commit conflict](../operate/diagnosing.md#two-answers-were-decided) |
| `mycelium_consensus_split_decisions` | gauge | `kind` | split decisions this node confirmed: it held two live decided values for one `consensus/life/` slot. `kind` ∈ `above_live` (confirmed after a grace) · `same_ballot` · `against_own_acceptance` (an electorate's slot, at once) · `outside_safety_profile` (one ballot, two decisions, elsewhere). Every series is set to 0 when the consensus listener starts and on each collector tick. Detection only: nothing is refused. Mirrors `/stats` `consensus_split_decisions` and `consensus_split_decisions_by_kind` | `delta > 0` → [consensus split decision](../features/consensus-electorates.md#two-live-decisions-for-one-slot); read the kind and the cause first. Expected trips include two merged defaults, a healed partition, and a clock lagging past `max_clock_drift_ms` |
| `mycelium_consensus_split_undeterminable` | gauge | — | split rows this node could not judge, each counted once: a lower lease in the drift window of the arrival (with the default 300 s bound, every plant over a leadership lease or short lock), a lease past its expiry plus the bound with no marker seen, a replay of a record this node collected, and an acceptance known only by digest. Never confirmed. Mirrors `/stats` `consensus_split_undeterminable` | a report, not an alarm: honest failovers after a holder died raise it |
| `mycelium_consensus_same_value_other_identity` | gauge | — | the same value under another proposer or lineage above a live record. Not a split. Mirrors `SystemStats::consensus_same_value_other_identity` | not alerted; the lower holder's release cannot end the higher record |
| `mycelium_consensus_split_decisions_pending` | gauge | — | `above_live` rows waiting out their grace now | a rising value with no confirmation is marker lag |
| `mycelium_consensus_decided_floor_anomalies_total` | counter | — | slots whose decided floor (`consensus/decided/{slot}`) or ballot key (`consensus/ballot/{slot}`) this node found more than `2^32` above every ballot it has itself observed for the slot (its promise, verified COMMIT ballots) — counted once per slot (mirrors `/stats` `consensus_decided_floor_anomalies`; 2026-10-10). The floor is still obeyed | `> 0` = a member likely wrote a forged floor (`u64::MAX` makes every prepare on the slot refuse); the `warn!` names the slot — find the writer of `consensus/decided/{slot}` |
| `mycelium_schema_mismatch` | gauge | — | cumulative capability payloads routed around for schema version skew (mirrors `/stats` `schema_mismatch`) | `delta > 0` = a provider has an unmigrated schema version → [schema mismatch](../operate/diagnosing.md#schema-mismatch) |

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
the HTTP snapshot. See [tuning and scaling](../operate/tuning-and-scaling.md).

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
[watching the fleet](../operate/watching-the-fleet.md).

| Metric | Type | Labels | Meaning | Watch for / alert |
|---|---|---|---|---|
| `mycelium_kv_receipts_total` | counter | `local_durability` ∈ `on_disk` · `buffered` · `not_configured` · `failed` · `unknown` | the durability rung a receipt-returning write actually reached | a large `buffered` share under `Async` is *expected* — decide deliberately that it is what you want. Any `failed` is a disk or writer fault |
| `mycelium_journal_slow_appends_total` | counter | `journal` (the journal's stream name; `ae/journal` is the evidence journal); `held_by` ∈ `disk` · `process` (where most of the wait went: inside the write and sync calls, or outside them) | node-local journal appends that waited over a second for the disk and were acknowledged (`/stats` `evidence_slow_appends` for the evidence journal) | rising = callers of an enforcing provider wait this long for each answer; `held_by="process"` = no thread or CPU for the journal, not the disk |
| `mycelium_evidence_refusals_not_recorded_total` | counter | `reason`: `queue_room`, `rate` | refusals answered and not recorded. `rate`: the presenter had more than `evidence_refusals_per_minute` refused in that minute. `queue_room`: 32 refusals already waited for the evidence journal's disk. Neither the journal nor the audit chain holds them; a record lost to a failed write is not counted here. Alert above 0: a flood, a slow disk, or somebody who hides refusals; `GET /gateway/audit` names whose were left out |
| `mycelium_journal_append_timeouts_total` | counter | `journal`, `held_by`, as above | node-local journal appends not acknowledged within the bound (five seconds; the evidence journal's is `evidence_ack_timeout_ms`): the record's fate is unknown (`/stats` `evidence_append_timeouts` for the evidence journal) | `held_by="disk"` = a stalled disk; under `Strict` each is an `evidence_not_recorded` refusal |
| `mycelium_ae_decisions_total` | counter | `verdict` ∈ `permit` · `deny` · `indeterminate`; `mapping` ∈ `mapped` · `unmapped` · `ambiguous` | **every** authorisation decision at the gateway, permits included | the denominator for a denial *rate*. **`permit` with `unmapped` should always be zero** — non-zero is a defect, not a policy question |
| `mycelium_effects_refusals_total` | counter | `kind` ∈ `conflict` · `failed` · `delivery_unknown` · `unauthorised` · `external`, `leg` (`attribution` · `authority` for `unauthorised`; the contract's reason — `retry_without_probe` · `second_retry` · `retry_not_idempotent` · `probe_budget_exhausted` · `unresolved` · `irreversible_unobservable` · `leave_of_observable` · `egress_denied` · `wrong_state` · `no_compensation` · `compensation_not_permitted` · `declaration_mismatch` · `not_recorded` · `ledger` — for `external`; `-` otherwise) | the substrate's `metrics` feature (the counter is `mycelium::effects::counting` since adopter-surface X9; the companion's `metrics` feature forwards to it): the destination's refusals and, since adopter-surface X5, the side-effect contract's | a rising `probe_budget_exhausted` is effects whose fate no one could establish — each is an escalation waiting on a human; a rising `retry_without_probe` is a caller skipping the contract; `egress_denied` is a destination the allow-list does not name |
| `mycelium_grants_requested_total` · `mycelium_grants_verified_total` · `mycelium_grants_expired_total` · `mycelium_grants_issued_total` · `mycelium_grants_refused_total` · `mycelium_grants_revoked_total` (a grant revoked at its issuer, `POST …/revoke`) · `mycelium_grant_decision_refusals_total{code}` (a decision the decision or revoke route refused on authority grounds before the evaluator, by refusal code — each one an evidence record too, except `not_a_member`) | counter | `code` (the refusal codes, a closed set) | the grant mode: requests an agent wrote, grants it verified, requests that expired unanswered, answers a supervisor issued or refused, decisions refused before the evaluator | `requested − issued − refused − expired` rising is supervisors not answering; `expired` rising is the agent's `grant_window` too short for the humans behind it; `grant_decision_refusals_total{code="not_the_decider"}` or `{code="decision_predates_start"}` rising is forged or replayed decisions — the records name the bearer that sent them |
| `mycelium_grant_request_refusals_total{code}` | counter | `code` (`tool_name_too_long` · `store_full`, a closed set) | a grant request the agent's `transition_invoking` refused at once instead of writing it: a tool name over 1 KiB, which no decision could answer under the decision routes' body limit, or a store at its live-entry cap. Also on `GET /stats` as `grant_requests_refused` | `tool_name_too_long` above zero: an operator's `require_grant_for` names a tool longer than a grant may be asked for; `store_full`: raise `max_store_entries` or find what fills the store |
| `mycelium_grants_pending` | gauge | — | open grant requests at this node, set on every request and answer | a value that stays up is work waiting on a human |
| `mycelium_grant_use_reads_total` | counter | `reading` (`tombstone` · `unverifiable` · `release_elsewhere` · `release_forged` · `release_replayed` · `superseded` · `not_stored`) | what a door found at a grant's use-marker key that was neither a verified marker nor *never written* — each read as **used** — and, `superseded`, its own marker or release write that lost to a newer value at the key (or a release not written because the key did not hold its marker), and `not_stored`, its marker write refused by the node's store. Also on `GET /stats` as `grant_use` | any of `tombstone`, `unverifiable`, `release_forged`, `release_replayed`, `superseded` above zero: a member wrote a marker key it does not own, or, for `unverifiable`, another door made the use before its node replaced its identity key. A node's own markers and releases stay its own over a rotation, and not once it calls the key stolen. `release_elsewhere` rising: clients retry a refused call at another gateway than the one that released it |
| `mycelium_ae_preflight_refusals_total` | counter | `reason` ∈ `action_denied` · `authority_not_established` · `evidence_not_recorded` | authorisation refusals, by kind | page on `evidence_not_recorded`: the action was refused *although permitted*, because it could not be recorded. Rising `authority_not_established` is usually a stale policy revision or an unmapped operation |
| `mycelium_control_decisions_total` | counter | `decision` ∈ `proceed` · `held` · `would-hold`; `class` ∈ the five action classes | the control envelope, per class | under `observe`, `would-hold` is the number you watch before stepping the profile ladder up ([stability and control](../operate/stability-and-control.md)) |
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
| `mycelium_artifact_catalog_lines_refused_total` | counter | `reason` | gossiped catalogue lines refused at load: `reason` ∈ `shadow_name` / `shadow_namespace`, a name or namespace ending `.shadow` (the shadow lane's), `old_format`, a line of 2.x, and `wrong_key`, a line at another key than its own (counted by a librarian too) | a steady rise = such a line is in the catalogue, and is counted again at every refresh. `wrong_key` is a copy some member put there: it installs nothing |
| `mycelium_artifact_lines_expiring` | gauge | — | catalogue lines by publishers this node trusts that are due for renewal, by this node's clock | above 0 = the publisher runs `mycelium-artifact publish` again ([keys, fleets and expiry](artifacts.md#keys-fleets-and-expiry)); the log names each line once |
| `mycelium_artifact_lines_expired` | gauge | — | catalogue lines by publishers this node trusts that have expired, by this node's clock: nothing installs from them, and what they installed does not come back once it stops | above 0 = publish again now, or take the line out of the manifest; on one node alone, look at its clock |
| `mycelium_artifact_acceptances_for_other_fleets` | gauge | — | proposals a listed reviewer accepted for other fleets and not for this node's: each stays in the shadow lane here | above 0 = the reviewer accepts the line for this fleet too, if that was meant |
| `mycelium_artifact_ineligible_skips_total` | counter | `reason` | eligibility skips: `reason` ∈ `reserved_namespace` / `kind_not_declared` / `no_runtime` / `budget` / `memory` / `disk` | rising `memory`/`disk` = this node can't host what the fleet is asking it to; `kind_not_declared` = an entry of a kind outside the stem's `[hosts].kinds`; `no_runtime` = missing runtime for the artifact kind. A presence floor counts every ineligible line it tries before the one it installs, so a steady rise on a healthy fleet can be a floor seeing cheaper lines it cannot run, not a fault |
| `mycelium_artifact_publisher_unbound_total` | counter | `at` | lines **refused** `namespace_not_bound` because their trusted signer has no publisher binding (`[hosts].publisher_namespaces`; `Provisioner::bind_publishers`) — `at` ∈ `demand` / `presence` (once per line per round this node would act on it) / `publish` (the gateway route's 403); each is also counted in `mycelium_artifact_namespace_not_bound_total` (its [upgrade note](../guide/deprecations.md#243-a-trusted-publisher-key-no-binding-names-is-refused-2450-1060-sr5)) | any — a key this node trusts provides nothing until it is bound: bind it, or take it out of `trusted_publishers` |
| `mycelium_artifact_namespace_not_bound_total` | counter | `pass` | lines refused `namespace_not_bound`: the signer is bound, but not to the line's namespace or name, or bound nowhere (that part also `mycelium_artifact_publisher_unbound_total`) — `pass` ∈ `demand` / `presence` (once per line per round this node would act on it) / `publish` (the gateway route's 403) | any — a publisher is signing outside the namespaces this node accepts from it, or the binding is narrower than meant |
| `mycelium_artifact_publisher_contested_total` | counter | `pass` | lines not installed because a bound key earlier in `trusted_publishers` holds their name — `pass` ∈ `demand` / `presence` (SR5) | steady = two bound publishers both provide one name, and a new install takes the first in the trusted list's line (a node already holding the name keeps what it holds); narrow one binding to an `ns/name` if that is not meant |
| `mycelium_artifact_trust_list_refused_total` | counter | `setter` | calls to `Provisioner::require_provenance` / `require_reviewers` / `bind_publishers` refused because the provisioner had already run its first round — the list is unchanged (SR7, [deprecations §238](../guide/deprecations.md#238-a-provisioners-trust-lists-are-fixed-after-its-first-round-2440-sr7)) | any — an embedder tried to change a trust list in process; with `setter="require_provenance"` and a provisioner that never set one, it runs with an empty list, which accepts any signer |
| `mycelium_artifact_presence_sheds_total` | counter | — | installs this node withdrew because a `[[presence]]` band was above its ceiling and it ranked beyond it (`prov.shed`, 2.27.0) — the decision trace names the band and the rank | a steady rate on a band = its ceiling and floor fight, or providers keep arriving above it; see *Presence ceilings* in [capability lifecycle](../operate/capability-lifecycle.md) |
| `mycelium_artifact_presence_unranked_departures_total` | counter | — | providers without a `prov-shed` mark (unmarked for two advertise intervals) that left a band which then fell below its ceiling, **as observed by this node**, so summing it across stems counts one departure once per stem that saw it — and a stem counts it only if its own reconcile round saw the band above its ceiling within the 20 s before (four advertise intervals): one whose rounds are further apart (a long `--tick-ms`, a stalled round) counts none. Correlate stems by band, provider id and time; do not sum or expect every stem to agree (ER35, R18-01). During a rolling upgrade: a stem older than 2.26.0 withdrawing by its own draw; otherwise a crash, a provider registered in code that stopped, or a current stem that withdrew in rank before its `prov-shed` mark reached this node (a late view, within the bound in *Presence ceilings*; ER36) | an increase during a roll = upgrade the band's stems together, or raise its ceiling for the roll; outside one, check the named providers' health; see *Presence ceilings* in [capability lifecycle](../operate/capability-lifecycle.md) |
| `mycelium_artifact_librarian_published_total` | counter | — | artifacts the local librarian published into the durable library | — |
| `mycelium_artifact_librarian_tombstoned_total` | counter | — | library entries the librarian tombstoned (retired) | — |
| `mycelium_artifact_holder_wrong_bytes_total` | counter | — | times a peer that said it held an artifact gave fewer bytes than were asked for, or others | any = a member's stage or library is damaged, or the member lies; the log names it |
| `mycelium_artifact_stage_refused_total` | counter | `reason` ∈ `size_not_the_lines` · `size_past_ceiling` · `stage_full` | artifacts not staged, before a byte was asked for: a holder names another size than the signed line, or one past the stage's largest, or the whole stage would pass its limit | `stage_full` = raise `--stage-limit-gib`, or withdraw lines this stem need not hold |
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

## Companion syncs

A mirror's copy of its primary, from `mycelium-tuple-space` and `mycelium-blackboard`
([what a sync can carry](companions.md#what-a-mirrors-sync-can-carry)). A series appears with its first event.

| Metric | Type | Labels | Meaning | Watch for / alert |
|---|---|---|---|---|
| `mycelium_tuple_sync_failures_total` | counter | `ns` | on a mirror: attempts to sync from the tuple space's primary that failed | **rising = the mirror holds only part of the space**, and a promotion would serve only that; its log names the primary and the reason |
| `mycelium_blackboard_sync_failures_total` | counter | `ns` | the same for a board's mirror | as above |
| `mycelium_tuple_sync_oversized_total` | counter | `ns` | on a primary: times an item too large for a frame was left out of a sync | above 0 = an item only this node holds; its log names it |
| `mycelium_blackboard_sync_oversized_total` | counter | `ns` | the same for a fact | as above |

---

## Prometheus alert recipes

Requires the `metrics` feature. Every series carries a `cluster` label when `cluster_name` is set,
so these generalise across environments. The `_peers_heard`/`_peers_known` gauges let you **qualify**
an alert by the observer's own view health (the same caveat, in PromQL). In the JSON
(`/stats`, `/gateway/fleet`) the same caveat is `view_confidence.staleness_known`: when `false`, no peer was
heard inside the window and `max_staleness_ms` is a placeholder `0` — read it as *unknown*, never as fresh. On
`/metrics` the same node exports **no** `mycelium_emergent_max_staleness_ms` sample at all:
`mycelium_emergent_peers_heard == 0` is the alert for it.

```yaml
groups:
- name: mycelium-emergent
  rules:
  # Governed-group thrash — a conflict that is ALSO flapping. Critical.
  - alert: MyceliumGovernedGroupThrash
    expr: mycelium_emergent_governed_group_conflicts > 0 and mycelium_emergent_membership_flaps > 0
    for: 2m
    labels: { severity: critical }
    annotations:
      summary: "Governor-vs-auto-join thrash on {{ $labels.cluster }}"
      runbook: "docs/operate/diagnosing.md#a-group-has-the-wrong-size"

  # Steady governed-group conflict (intent vs reality) — warning.
  - alert: MyceliumGovernedGroupConflict
    expr: mycelium_emergent_governed_group_conflicts > 0 and mycelium_emergent_membership_flaps == 0
    for: 5m
    labels: { severity: warning }

  # A coordinator by accretion — one node holding most single-writer roles. Warning, and a long
  # `for:` on purpose: this is a standing structural condition, not an incident, and it should not
  # page. It is the thing you want noticed at the next review rather than at 3am.
  - alert: MyceliumCoordinatorByAccretion
    expr: mycelium_emergent_role_concentration_pct >= 60
    for: 30m
    labels: { severity: warning }
    annotations:
      summary: "One node holds {{ $value }}% of single-writer roles on {{ $labels.cluster }}"
      runbook: "docs/operate/diagnosing.md#one-node-does-everything"

  # Fleet-opacity storm — a third or more of the fleet shedding load. Critical.
  - alert: MyceliumOpacityStorm
    expr: mycelium_emergent_opaque_node_pct >= 34
    for: 2m
    labels: { severity: critical }

  # Capability-coverage gap — a demand with no provider, sustained.
  - alert: MyceliumCoverageGap
    expr: mycelium_emergent_capability_coverage_gaps > 0
    for: 5m
    labels: { severity: warning }

  # Unstable back-pressure — opacity oscillating.
  - alert: MyceliumOpacityOscillation
    expr: mycelium_emergent_opacity_oscillations > 0
    for: 5m
    labels: { severity: warning }

  # A node whose own view is badly partial — its diagnoses are a floor, not the whole
  # picture. Not a fleet pathology; a signal to cross-check, or that THIS node is the partitioned one.
  - alert: MyceliumObserverPartialView
    expr: mycelium_emergent_peers_heard < mycelium_emergent_peers_known * 0.5
    for: 5m
    labels: { severity: info }
    annotations:
      summary: "{{ $labels.instance }} hears < half its peers — diagnoses from here are partial"

- name: mycelium-consensus
  rules:
  # Consensus rounds timing out — the CP overlay is blocking (no quorum). Partition if reason=no_voters / promise_short.
  # `contended` is left out: another proposer was ahead — contention, not a stall.
  - alert: MyceliumConsensusStalled
    expr: rate(mycelium_consensus_timeouts_total{reason!="contended"}[5m]) > 0
    for: 3m
    labels: { severity: warning }
    annotations:
      summary: "Consensus timing out on {{ $labels.cluster }} (reason={{ $labels.reason }})"
      runbook: "docs/operate/diagnosing.md#an-agreement-does-not-come-about"

  # Two live decisions for one slot: a gauge per split kind, at 0 from the listener's start, so the
  # first split is seen. Same-value and undeterminable rows have their own gauges, outside this alert.
  - alert: MyceliumConsensusSplitDecision
    expr: delta(mycelium_consensus_split_decisions[10m]) > 0
    for: 1m
    labels: { severity: warning }
    annotations:
      summary: "Split consensus decision on {{ $labels.instance }} (kind={{ $labels.kind }})"
      runbook: "docs/operate/diagnosing.md#two-answers-were-decided"

  # Split-brain double-commit (healed partition). Gauge mirrors the /stats scalar → alert on delta.
  - alert: MyceliumCommitConflict
    expr: delta(mycelium_consensus_commit_conflicts[10m]) > 0
    for: 1m
    labels: { severity: warning }
    annotations:
      runbook: "docs/operate/diagnosing.md#two-answers-were-decided"

  # Schema version skew — a provider is being routed around.
  - alert: MyceliumSchemaMismatch
    expr: delta(mycelium_schema_mismatch[10m]) > 0
    for: 2m
    labels: { severity: warning }
    annotations:
      runbook: "docs/operate/diagnosing.md#schema-mismatch"
```

Because the diagnosis is coordinator-free, **scrape every node** and let the `cluster` label group
them: at convergence the findings agree, and a *disagreement* between nodes is itself the signal that
one of them is partitioned.

## Reading `/stats`

`GET /stats` on a node's gateway answers JSON about that node alone, with no credential. Its numbers start at 0 when the
node starts. Besides the ones below it has `node_id`, `cluster_name` and `peers`.

Three more facts are in `GossipAgent::system_stats()` only, for a program that holds the node: `gc_alive` and
`health_monitor_alive`, which are `true` on a running node, and `dead_shards`, which is 0. With any other value a part of the
node has stopped: restart it, and report it.

These are in `system_stats()` too, and not in `/stats`:

- `swim_local_health_multiplier` — 1 to 4: what this node's SWIM probe and suspicion timeouts are multiplied by,
  because its own timers have been firing late or answers reached it after their probes timed out. Above 1 = this node, or its path to a peer, is slow (CPU starvation, a
  blocked runtime, a slow or lossy path), and it is discounting its own evidence; a peer really gone is then declared
  `Dead` up to 4× later (18.9 s at the defaults). Always 1 without SWIM.
- `swim_suspicions_held_by_traffic` — suspects not declared `Dead` at their deadline because accepted frames from them
  were read within the window (once per suspicion). Rising = probe acks lost while the peer's connections carry
  traffic (a UDP path blocked one way, or this node reading acks late).
- `swim_gossiped_dead_held` — `Dead` facts gossiped by another member that this node took as its own suspicion,
  because it had accepted a frame from the member within its own window. Rising = members disagree about a peer:
  one of them (often a starved one) cannot hear what this node still hears.

In `/stats`:

- `store_entries` — live KV keys. Steady within an order of magnitude of your
  working set; unbounded growth means a writer is looping. Tombstones are not entries:
  `store_tombstones` counts them beside it, and growth the GC sweep never brings down means
  tombstones aren't being collected.
- `dropped_frames` — backpressure. Non-zero after a burst is informative, not
  fatal; sustained growth means raise `GOSSIP_WRITER_CHANNEL_DEPTH` ([tuning and scaling](../operate/tuning-and-scaling.md)).
  It also holds every frame a peer writer accepted that never left — a failed connect, a peer down, a
  writer evicted or shut down with frames queued; `frames_dropped_on_evict` is that last door.
- `local_write_slow_waits`, `local_write_wait_timeouts` — this node's own writes that waited over a second for its log or for
  room in a gossip shard, and those that stopped waiting at the bound (`wal_ack_timeout_ms`, `gossip_room_timeout_ms`): each of
  the second was answered `local_durability: unknown`, or was not queued for gossip. Neither is a peer's doing: look at the
  disk first, unless `local_write_wait_timeouts_behind_snapshot` counts them too: then the store is large for
  `wal_ack_timeout_ms` ([sizing](../operate/tuning-and-scaling.md#wal-ack-timeout-sizing)). By wait, on `gossip_local_write_wait_timeouts_total{wait}`. `evidence_slow_appends` and
  `evidence_append_timeouts` are the same two for the evidence journal, and `evidence_waits_not_the_disk` says how many of
  them the disk does not explain.
- `frames_fate_unknown` — frames of a writer batch whose write failed or was interrupted: some may
  have arrived, so they are neither delivered nor dropped. Rising beside the metric `gossip_outbound_stalls_total` = a
  peer that stops reading.
- `individual_frames_dropped` — copies of requests, replies and votes this node dropped, by door: `no_route`,
  `relay_no_route`, `shard_full`, `writer_full`, `backoff`, `dial_failed`, `writer_stopped`, `fate_unknown`, `hops_spent`,
  `oversize`, `rate_limited`, `unnamed`, `left_to_relays`, `question`. Read it first when a call times out: the sender sees only the timeout, and nothing re-sends
  the frame. It counts copies, and a frame that flooded may have arrived by another. Each door also logs a warning, at most
  one every ten seconds, with the number since the last. A frame lost at its target is counted there: `rate_limited` here,
  or `signal_handler_drops` when the handler's queue was full.
- `process_names` — calls that name a process ([service calls](../features/service-calls.md)): `refused`, here, for another process of this node;
  `turned_away`, this node's calls that a peer refused so, each answered `callee_restarted`; `asked`, questions sent for a name this node did not
  know; `records_refused`, records of a name that their node had not signed (`[tls]`), read as absent. All stand still in a fleet where
  nothing restarts; `records_refused` that rises steadily is a member that writes another's record.
- `connections_closed_by_peer` — connections the peer closed under this node's writers. What was written just before may not
  have been read; this node cannot tell, so no frame is counted lost. A few when a peer restarts is expected.
- `outbound_self_connects_refused` — dials to a down peer on this host that connected to themselves (Linux, TCP
  simultaneous open with the ephemeral source port) and were reset before a byte was written, so they do not hold the
  peer's port. Any value means a local peer was down while this node dialled it; each refusal is also a
  failed connect, with the reconnect backoff.
- `removed_member_frames_refused` — frames the gossip read loop refused because their origin is a **removed member** and `removed_member_frames_refused_by_frame` the same by frame: `ping`,
  `state_request`, `signal`, `data`, `signed_data` (for `signed_data`, a removed signer too). Rising = a removed member that does not know it was removed is still sending — on a session it
  opened before its removal, until the removal closes it (a short window: that session's next frame, counted in
  `sessions_closed_by_removal`); otherwise on a session without TLS; or through a member that has not yet applied the
  removal and forwards its frames. Frames, not
  members, and not authenticated: on an unsigned frame any member can name a removed member as the origin. A removed
  member's SWIM datagrams are counted apart (`SwimState::removed_refused`, not on `/stats`).
- `sessions_closed_by_removal` — inbound mesh TLS sessions this node closed because the peer **its certificate names**
  was removed while the session was open: judged by the key the handshake authenticated,
  on the session's next frame after the removal — never by a frame's origin, so a member forwarding a removed member's
  frame keeps its session. One per session (a member usually holds two: its data writer and its control lane); after it, the member's redials show in
  `mesh_handshakes_refused` (`removed`). A silent session is closed by `inbound_idle_timeout_secs` (300 s by default) (0 = never: such a session stays until the peer closes it),
  not counted here. A session without TLS has no authenticated peer and is never closed so.
- `locality_withdrawals` — times this node, with no `locality_path` configured, withdrew its own
  `cap/{self}/locality/self`: its previous run's record restored at
  start, or a copy arriving back from a peer. A check that finds nothing live, or a tombstone that lost under last-writer-wins, is not counted. A handful after a restart
  that dropped the locality is expected; one that keeps rising means a peer keeps writing this node's locality key.
  Logged at most once per 10 s per process. On `/metrics` as `mycelium_locality_withdrawals_total`. The series counts withdrawals made after the metrics recorder is installed, summed over every node in the process. A withdrawal at start comes before the recorder and appears only on `/stats`.
- `wire_version_refused` — peers of another wire version, refused before anything of theirs was decoded;
  `wire_version_refused_by_door` splits it: `frame` (a connection closed at its first frame) and `datagram` (a
  failure-detector datagram dropped). 0 in a healthy fleet; rising = a node of another version still runs and is configured
  to reach this one ([deployment § Rolling upgrades](deployment.md#rolling-upgrades)).
- `wire_version` and `wire_digest` — the version of the mesh's messages this node speaks, and a short digest of what its build
  means by it. Two nodes of one fleet show the same two.
- `wire_unreadable` — messages of this node's own version that could not be read, dropped; `wire_unreadable_by_door` splits it
  as above. 0 in a healthy fleet; rising = a peer of another build (its `wire_digest` differs), or a damaged message.
- `signal_ttl_clamped` — received signals that asked for more hops than this node's `default_ttl` and were relayed with it, as a received KV write always was. Detection: the clamp is what limits the
  relay. 0 in a fleet that shares one `default_ttl`; rising = a peer with a larger one, whose signals lose reach here, or a
  hand-built frame. A frame addressed to this node is never counted: it ends here.
- `mesh_handshakes_refused` — mesh TLS handshakes refused by the fleet's own certificate checks, run after the CA chain
  verified, on either side (a peer dialling in, a peer this node dials); `mesh_handshakes_refused_by_reason` splits it:
  `removed` (a removed member's key — **on a TLS mesh, where a removed member that keeps redialling shows**),
  `no_identity_key` (no Ed25519 key: no member's certificate), `unreadable_names`, `client` / `consent` (a client or
  consent certificate offered to the mesh), `revoked` (a key its node revoked, by a revocation this node counted),
  `other_fleet` (a certificate another fleet's CA issued: a node in the wrong fleet, or an address that is another
  fleet's), `ended` (a certificate of this fleet that has ended: [renew it](cert-rotation.md#renewing-a-certificate); the log
  names whose, once a minute at the most). Handshakes, not peers; a redialling peer counts once a dial. Any other chain the fleet CA did not issue is not
  counted (rustls's own refusal). Steady `removed` = a removed member still running; `client`/`consent` = a service or person
  key pointed at the gossip port; `revoked` = a key its node retired or called stolen, still in use.
- `task_count` — Tokio tasks in the JoinSet (~17–20 on a 3-node cluster).
  Unbounded growth = a task leak (usually a per-peer writer not exiting).
- `individual_flood_fallbacks` — Individual-scoped frames (RPC, consensus promises and refusals, and the phase-2 votes
  addressed to their proposer) that had **no direct
  route** and fell back to flooding. Persistent growth on a stable topology means an
  RPC-heavy pair isn't directly peered — the node also logs
  `Individual-scoped frame has no direct route; flooding via relay (topology pressure …)`.
  Remedy: pin the pair with `GossipAgent::connect_peer` — see
  [tuning §RPC-heavy pairs](../features/service-calls.md#two-nodes-that-call-each-other-all-the-time).
  It also counts a frame whose direct route's writer is **backing off** (logged
  `…direct route is in its reconnect backoff; flooding via relay`: this node's dials to the peer time out, or it is still a member after refusing them for as long as
  a dead one takes to be declared dead; pinning is not the remedy), and, on a node with no forwarding targets, a frame handed to a
  backing-off pin's writer alone (logged `…no forwarding targets and its pin's writer is in its reconnect backoff…`),
  which floods nothing ([tuning](../features/service-calls.md#two-nodes-that-call-each-other-all-the-time)).
- `grant_use` — what this node's doors found at a grant's use-marker key (`grant/…/used/{door}`) that was
  neither a verified marker nor *never written*, by reading: `tombstone`, `unverifiable`,
  `release_elsewhere`, `release_forged`, `release_replayed` — **each read as used, so none re-arms a grant** —
  and `superseded`, this door's own marker or release write that lost to a newer value (the call refused
  `grant_use_superseded`, or the grant left spent), and `not_stored`, its marker write refused by the node's
  store at `max_store_entries` (the call refused `grant_use_not_stored`). In memory; zero after a restart. On a fleet at one version
  a non-zero `tombstone`, `unverifiable`, `release_forged` or `release_replayed` means a member wrote a marker
  key that is not its own, but for one case: a use another door made before its node replaced its identity key reads `unverifiable`
  here, and used, as it is (a node's own markers and releases stay its own over a rotation); `release_elsewhere` is ordinary when a client retries a refused call at another
  gateway than the one that released it. With
  `metrics`: `mycelium_grant_use_reads_total{reading}`.
- `grant_decisions_refused` — grant decisions the decision and revoke routes (`POST /gateway/grants/{agent}/{request}`,
  `…/revoke`) refused on authority grounds before the evaluator ran, by refusal code (`not_the_decider`,
  `decision_predates_start`, `decision_names_nothing`, `already_answered`, …; the closed set is in
  [grants](../features/grants.md)). Each is also an evidence record where an action evaluator is attached, except
  `not_a_member`. In memory; zero after a restart. A rising `not_the_decider` or `decision_predates_start` is forged or
  replayed decisions — the records name the bearer. With `metrics`: `mycelium_grant_decision_refusals_total{code}`.
- `grant_requests_refused` — grant requests this node's agent (`transition_invoking`) refused at once instead of
  writing them, by code: `tool_name_too_long` (a tool name over 1 KiB, which no decision could answer under the
  decision routes' 64 KiB body limit) and `store_full` (the store at `max_store_entries`). In memory; zero after a
  restart. Non-zero `tool_name_too_long`: the operator's `require_grant_for` names a tool longer than a grant may be
  asked for. The HTTP door's refusals are answered to its caller and not counted here. With `metrics`:
  `mycelium_grant_request_refusals_total{code}`.
- `kv_future_stamps` — inbound KV entries whose stamp was **beyond this node's drift bound**: physical
  time past this node's wall clock plus `max_clock_drift_ms` (300 s by default). **Counted and still
  applied**: under last-writer-wins such an entry holds its key until the wall clock passes its stamp, and
  nothing refuses it. `kv_future_stamps_by_door` splits the count by where the entry came in —
  `anti_entropy`, `data` (a live unsigned frame), `signed_data`. Always `0` with
  `max_clock_drift_ms = 0`.

  **What it is evidence of: that a far-future stamp is in circulation, not who sent it.** Three causes:
  1. **A sender's clock is ahead** by more than the bound: every receiver counts that sender's writes
     (each logs `remote HLC stamp exceeds the clock-drift bound` at most once every ten seconds).
  2. **This node's clock is behind**: this node counts the fleet's ordinary writes. Not only when it is
     more than the bound behind — the margin is the bound *minus* the furthest any member's stamps run
     ahead, so with one peer four minutes ahead (inside the bound, uncounted) a node 61 s behind counts.
  3. **Honest senders with good clocks, after any node has heard a stamp at or past the bound.** A node
     that hears such a stamp keeps its own clock at its limit. When the stamp's logical counter is full
     (`u64::MAX`, or a member's choice) its **next local write is stamped a millisecond past that
     limit**, so every peer whose clock is not ahead of it counts it; with a lower counter its next
     writes are *on* the limit, which a peer with the same clock does not count and a peer even a
     millisecond behind does. One far-future
     frame therefore makes many nodes count many senders; and a member can cause it with frames stamped
     exactly *on* the bound with a full logical counter, which are themselves never counted
     (`an_honest_write_after_an_observed_future_stamp_is_reported_by_a_peer`, `mycelium-core/src/hlc.rs`).
     "Every node counts, for many senders" is this case, not a fleet of bad clocks.

  **What the figure is not.** It is entries, not keys, senders or incidents, and **a member can raise
  it at will**: any number of frames stamped `u64::MAX`, or unsolicited `StateResponse` entries, which
  are unsigned and applied even by a `[tls]` node (existing behaviour, the
  [mesh mTLS](../features/mesh-mtls.md) page's limit). An entry the fleet **already holds** is counted
  again at `anti_entropy` on every round in which its bucket differs from a peer's — anti-entropy
  sends a differing bucket whole — so with ordinary churn the count keeps rising, on every node, after
  the sender's clock is fixed: the rate then reflects churn, not arrivals. A frame refused **before**
  the clamp — unsigned on a `[tls]` node, a removed member's, a repeated nonce, a failed or unknown
  signature — is not counted: it was not applied and moved no clock. Entries a node reads back from its
  own WAL or snapshot at start are not counted.
- `commit_conflicts` / `sys_namespace_violations` — the **detection-not-prevention
  tripwires**. A non-zero value means someone wrote to a `consensus/` slot or a
  `sys/{identity,identity-signed,identity-proof,load,role,tuple,caller-context,consensus-accepted}/{node}`
  key they don't own; the write was *applied* per LWW but flagged. `consensus_decided_floor_anomalies` counts slots whose decided floor or ballot key sits implausibly far (more than `2^32`)
  above every ballot this node has itself seen — a forged `consensus/decided/` or `consensus/ballot/`
  entry; still obeyed, so prepares on that slot keep refusing until it is dealt with.
  `consensus_ballot_space_exhausted` counts proposals this node ended because such a slot had no
  ballot left (a `Timeout`, reason `ballot_exhausted`). Investigate the offending node — see
  [00 · Concepts](../guide/00-concepts.md) on promise- vs mechanism-strength.
- `governance_changes` / `governance_unaudited` — governance writes this gateway accepted (`/gateway/govern/*`,
  `identity/revoke`), and those of them that left no audit record. A plain group's `mesh:write` join is audited, not counted.
- `cap_authz_violations`, `cap_authz_unsigned_policies` — offers left out because their node lacks the role a policy asks for,
  and reads that met a policy nobody you trust has signed.
- `schema_mismatch` — see [diagnosing](../operate/diagnosing.md#schema-mismatch).
- `inbound_signal_silent_rounds` — health ticks in a row with no signal frame from a peer. Any signal frame resets it, so a
  pinned RPC pair (`connect_peer`) can hide that signals for groups and for the fleet miss this node.
- `federation_wrong_destination_refused`, `federation_replays_refused`, `federation_replays_undecidable`,
  `federation_credentials_already_answered` — calls of partners that this node's edge refused, and why; always 0 without an edge.
  `federation_catalogues_refused` — lists of partners that this node's clients did not accept
  ([what each means](../operate/federation-in-operation.md#watch-the-link)).
