# Mycelium — Operational Tuning Reference

This document covers all timing and sizing parameters, the invariants that must
hold between them, and how to scale them safely as cluster size grows.

---

## Quick-reference table

Precedence (lowest → highest): TOML config file (`-c <path>`) → CLI flags → environment
variables (`GOSSIP_<FIELD_NAME>` exists for most fields; [`reference/configuration.md`](../reference/configuration.md)
names each field's variable, which have none, which build it needs, and where a bad value is refused). The authoritative field list with
full doc comments is the rustdoc on `mycelium-core/src/config.rs`; this table is the
operator's working set.

| Parameter | Default | Env var | Unit |
|---|---:|---|---|
| `health_check_interval_secs` | `10` | `GOSSIP_HEALTH_CHECK_INTERVAL_SECS` | s, 1–3600 |
| `reconnect_backoff_secs` | `5` | `GOSSIP_RECONNECT_BACKOFF_SECS` | s, 1–300 |
| `peer_eviction_intervals` | `3` | `GOSSIP_PEER_EVICTION_INTERVALS` | × interval |
| `profile` | *(none → `dev`)* | `GOSSIP_PROFILE` | `dev` \| `secure-single-domain` — the **guarantee profile** (plan `guarantees-and-rule-catalogue.md` I3). `secure-single-domain` makes `start()` **refuse** unless every guarantee it requires resolves `enforced` on this node, naming each unmet one; `dev` requires nothing and the startup log says so. An unknown name is refused by `validate()`. The required set: [production-readiness.md §2](production-readiness.md) |
| `domain_profile` | `open` | `GOSSIP_DOMAIN_PROFILE` | `open` \| `enforced` — a federated domain runs `enforced` on every node (TLS required at `validate()`) |
| `control_max_staleness_ms` | `30000` | `GOSSIP_CONTROL_MAX_STALENESS_MS` | ms — the governors' confidence bound: the stalest heard peer may be at most this old; loosen **on evidence** ([control-profiles.md](control-profiles.md) step 2); `validate()` refuses 0 |
| `control_min_peers_heard` | `1` | `GOSSIP_CONTROL_MIN_PEERS_HEARD` | peers — the other half of the bound; `validate()` refuses 0 |
| `gateway_named_tokens` | `[]` | `GOSSIP_GATEWAY_NAMED_TOKENS` | `name\|token\|scope,scope;…` — the named-token table ([rbac.md §1](rbac.md)); a malformed entry refuses the whole variable at startup. **Enforced only in a `--features compliance` build** — any other build (the default `mycelium` binary, the demo images) refuses to start with the table set, rather than ignore it and run an open gateway (since the 2026-10-02 fix) |
| `propagation_window_secs` | `60` | `GOSSIP_PROPAGATION_WINDOW_SECS` | s |
| `default_ttl` | `5` | `GOSSIP_DEFAULT_TTL` | hops |
| `max_active_connections` | `0` (no ceiling on the fan-out) | `GOSSIP_MAX_ACTIVE_CONNECTIONS` | active-set peers |
| `max_forwarding_peers` | unlimited | `GOSSIP_MAX_FORWARDING_PEERS` | peers |
| `ping_peer_sample_size` | `20` | `GOSSIP_PING_PEER_SAMPLE_SIZE` | peers |
| `max_peers` | unlimited | `GOSSIP_MAX_PEERS` | peers |
| `writer_channel_depth` | `1024` | `GOSSIP_WRITER_CHANNEL_DEPTH` | frames |
| `gossip_channel_capacity` | `1024` | `GOSSIP_GOSSIP_CHANNEL_CAPACITY` | frames |
| `gossip_room_timeout_ms` | `2000` (an awaited write's wait for room in that queue) | `GOSSIP_GOSSIP_ROOM_TIMEOUT_MS` | ms |
| `evidence_ack_timeout_ms` | `5000` (an action's wait for its evidence record; keep it under a gateway's 30 s dispatch, and callers above it) | `GOSSIP_EVIDENCE_ACK_TIMEOUT_MS` | ms |
| `evidence_refusals_per_minute` | `600` (refusals of one presenter a gateway records in a minute; `0`: all) | `GOSSIP_EVIDENCE_REFUSALS_PER_MINUTE` | records |
| `wal_ack_timeout_ms` | `5000` (a write's wait for its own log; [size it](#wal-ack-timeout-sizing) for the store; keep every client's timeout above the two together) | `GOSSIP_WAL_ACK_TIMEOUT_MS` | ms |
| `max_seen_entries` | `100_000` | `GOSSIP_MAX_SEEN_ENTRIES` | nonces |
| `max_inbound_frames_per_sec` | `0` (off) | `GOSSIP_MAX_INBOUND_FRAMES_PER_SEC` | fps |
| `max_concurrent_bulk_handlers` | `64` | `GOSSIP_MAX_CONCURRENT_BULK_HANDLERS` | tasks |
| `gossip_shards` | CPU count (≤16) | — | shards |
| `writer_idle_timeout_secs` | `30` | `GOSSIP_WRITER_IDLE_TIMEOUT_SECS` | s |
| `max_connections_per_source` | `0` (off; an opt-in cap per source IP — a NAT shares one) | `GOSSIP_MAX_CONNECTIONS_PER_SOURCE` | connections |
| `inbound_idle_timeout_secs` | `300` (must exceed `writer_idle_timeout_secs`; `0` = never) | `GOSSIP_INBOUND_IDLE_TIMEOUT_SECS` | s |
| `handshake_timeout_ms` | `10_000` | `GOSSIP_HANDSHAKE_TIMEOUT_MS` | ms |
| `peer_read_stall_timeout_ms` | `60_000` (no byte received within a frame) | `GOSSIP_PEER_READ_STALL_TIMEOUT_MS` | ms |
| `peer_write_stall_timeout_ms` | `1_140_000` (outlasts a `flush` receiver's worst chunk apply as measured at one fsync per entry; stale-high since §9 O11 batches those syncs, to be re-measured) | `GOSSIP_PEER_WRITE_STALL_TIMEOUT_MS` | ms |
| `peer_min_rate_bytes_per_sec` | `1024` (a per-connection read floor; a joiner needs senders × floor of link — 8 senders, 64 kbit/s; `0` = off) | `GOSSIP_PEER_MIN_RATE_BYTES_PER_SEC` | B/s |
| `swim_failure_detector` | `true` | `GOSSIP_SWIM_FAILURE_DETECTOR` | bool |
| `swim_udp_port` | same as `bind_port` | `GOSSIP_SWIM_UDP_PORT` | port |
| `swim_probe_interval_ms` | `500` | `GOSSIP_SWIM_PROBE_INTERVAL_MS` | ms |
| `swim_probe_timeout_ms` | `300` | `GOSSIP_SWIM_PROBE_TIMEOUT_MS` | ms |
| `swim_indirect_probes` | `3` | `GOSSIP_SWIM_INDIRECT_PROBES` | peers |
| `swim_gossip_updates` | `12` | `GOSSIP_SWIM_GOSSIP_UPDATES` | updates/datagram |
| `swim_suspicion_timeout_ms` | `4000` | `GOSSIP_SWIM_SUSPICION_TIMEOUT_MS` | ms |
| `bind_address` | `127.0.0.1` | `GOSSIP_BIND_ADDRESS` | TCP listen address |
| `bind_port` | `8080` | `GOSSIP_BIND_PORT` | TCP listen port |
| `bootstrap_peers` | `[]` | `GOSSIP_BOOTSTRAP_PEERS` | Peers to contact on startup |
| `epidemic_extra_peers` | `3` | `GOSSIP_EPIDEMIC_EXTRA_PEERS` | Extra random non-member peers added to Group-scoped signal fan-out when `group_aware_forwarding = true`. Ensures epidemic coverage beyond the group. Raise to 5–7 for clusters > 1 000 nodes. |
| `group_aware_forwarding` | `true` | `GOSSIP_GROUP_AWARE_FORWARDING` | When true, Group signals are forwarded only to known group members plus `epidemic_extra_peers` random non-members. Set to `false` to revert to pre-v0.2 broadcast forwarding. |
| `signal_window_secs` | `600` | `GOSSIP_SIGNAL_WINDOW_SECS` | Retention window for the in-memory sender log and `quorum_written` rate-limit tracker. |
| `max_store_entries` | `0` (unlimited) | `GOSSIP_MAX_STORE_ENTRIES` | Hard cap on live KV entries. New live writes are silently dropped once reached; tombstones always accepted. |
| `intern_keys` | `true` | `GOSSIP_INTERN_KEYS` | Intern received keys in a process-wide pool so all connection handlers share one `Arc<str>` per distinct key. Disable for workloads with unbounded key spaces (e.g. UUID keys). |
| `intern_max_keys` | `0` (unlimited) | `GOSSIP_INTERN_MAX_KEYS` | Maximum keys in the intern pool. New keys bypass interning once reached. Only meaningful when `intern_keys = true`. |
| `health_check_max_jitter_ms` | `0` | `GOSSIP_HEALTH_CHECK_MAX_JITTER_MS` | Startup jitter cap (ms) before the first health-check ping. `0` = up to `health_check_interval_secs × 500` ms. Set to a small value (e.g. `50`) in test configs. |

<a id="wal-ack-timeout-sizing"></a>**Sizing `wal_ack_timeout_ms`.** The log's writer also writes the snapshots, one thing at a
time, so a write that arrives during one waits until the whole store is on disk. Set the bound above

`bytes in the store ÷ the disk's sequential write rate`, twice over for a disk that others use.

| Store | 125 MB/s | 500 MB/s |
|---|---|---|
| 100 MB | 0.8 s | 0.2 s |
| 600 MB | 4.8 s: the default is about enough | 1.2 s |
| 2 GB | 16 s | 4 s |

The size of `snapshot.bin` is the store's, near enough. A bound that is too short loses no record: the receipts of the writes
behind the snapshot say `unknown`, required-sync writes (grants, call mints) are refused, and an acceptor does not vote until it
is over. Raise every client's timeout with it. Snapshots less often (`snapshot_interval_secs`, `snapshot_wal_threshold`) make
this rarer and no shorter; less in the store makes it shorter.

---

## Auto-derivation — let the cluster size itself (WS-C M8)

Most of the size-dependent knobs above don't need to be set by hand. Construct the
config with [`GossipConfig::auto()`](../../mycelium-core/src/config.rs) (or set any one
field to its `0` "auto" sentinel) and `GossipAgent::new` derives a correct value from a
cluster-size estimate **N** (`bootstrap_peers` + self, a lower bound) at construction
time — before any task spawns, no consensus, no wire change. **An explicit non-zero value
— in code or via `GOSSIP_*` — always wins**, so you can auto-size everything and override
just the one knob you care about.

| Field | Auto formula | Notes |
|---|---|---|
| `default_ttl` | `max(5, ⌈log₂(N+1)⌉)` | covers the gossip diameter (invariant 4). Derived per node from its own bootstrap list, so nodes with lists of different lengths can differ — and a fleet's reach is its smallest value (invariant 4, *one value fleet-wide*) |
| `writer_channel_depth` | `max(1024, N × 4)` | per-peer **node-count** fan-in floor (invariant 5). The *entry-volume* axis is orthogonal — a single node bulk-writing thousands of keys still wants a deeper channel; size that from the write burst, not N. |
| `max_seen_entries` | `max(100_000, N × 1000)` | dedup horizon scales with origin count |
| `ping_peer_sample_size` | `min(N, max(20, ⌊√N⌋))` | bounds Ping fan-in at large N |
| `propagation_window_secs` | `max(60, health_check_interval × peer_eviction_intervals × 2)` | ≥ eviction window (invariant 3) |

Fan-out (`gossip_fanout` / `max_active_connections`) is **already auto by default** — it is
resolved *live* per known-peer count by `resolved_fanout` (`k ≈ 2·⌈log₂ N⌉`, floored at
`AUTO_FANOUT_FLOOR = 8`), so small clusters stay full-mesh and only larger ones are bounded.

`GossipAgent::new` also runs `audit_invariants()`, which logs a `warn!` (detection, not
prevention) if your *explicit* values violate a cross-field invariant below — the config is
still honoured. Inspect the resolved values with `GossipAgent::config()`.

`GOSSIP_<FIELD>=0` is the env-level "auto" for any of these fields; leaving the env unset
keeps the static default in the table above (auto is opt-in via `auto()` or a `0`).

### Live retuning — hot-reload (WS-C M9)

Five params are **hot-reloadable** on a running node, no restart. Three are capacity:
`max_inbound_frames_per_sec` (sampled per inbound frame), `max_concurrent_bulk_handlers` (sampled per
bulk admission), and `writer_channel_depth` (sampled at each *new* writer spawn — existing peers keep
their channel); set them with `GossipAgent::{set_max_inbound_frames_per_sec,
set_max_concurrent_bulk_handlers, set_writer_channel_depth}` and read them with `hot_tunables()`. Two are
timing: `set_health_check_interval_secs` and `set_reconnect_backoff_secs` return
`Result<(), GossipError>` and **refuse a value above 3600 / 300** (`validate()`'s bounds, since 2.25.0 —
a refused value changes nothing); `0` reverts to the static value; a set **pins** the node, so a fleet
`TimingIntent` no longer moves it; read them with `timing_tunables()`. The reconnect backoff applies to
connections established after the change.

For self-tuning, call `GossipAgent::start_cluster_tuner(interval, policy)` — a decentralized,
coordinator-free advisor: each node observes the live peer count, recomputes the M8 formula, and
gossips a recommendation to `sys/config/{param}`; every node applies it **only if its local
`ConfigPolicy` accepts it** (`accept_all()` / `reject_all()` / `clamped(min, max)`, or your own
closure). `start_config_applier(policy)` opts a node into applying without advising. The advisor
*advises*; the node *decides*.

### Governing the auto-tuner (WS-C M9 — management as intent)

Management constrains the auto-tuner through **intents, never commands** (see the
*management-as-intent* design principle). Two control surfaces, both gating the auto-tuner only
(a deliberate manual `set_*` is the operator's own override):

- **Local (sovereign).** On a node: `set_dynamic_tuning(bool)` (master enable/disable),
  `lock_tuning_floor(param, v)` / `lock_tuning_ceiling(param, v)` (low/high watermark),
  `set_tuning_ratchet(param, Ratchet::Up|Down|Off)` (one-way: `Up` never auto-decreases,
  `Down` never auto-increases), `clear_tuning_locks(param)` / `clear_all_tuning_locks()`.
  Inspect with `tuning_governor()`. `param` is a `HotParam` (`InboundFps` / `WriterDepth` /
  `BulkHandlers`).
- **Fleet (advisory, evaporating).** Any entity with a concern (human via gateway, or an agent)
  calls `publish_tuning_intent(GovernIntent)` → gossiped to `sys/govern/fleet`. Nodes running
  `start_governor_reconciler()` apply it **only where they have not locally pinned the param**
  (local always wins) and **only while it is fresh** — re-publish within `GOVERN_INTENT_TTL_MS`
  (5 min) or it evaporates and the node self-heals to its own derivation. Nothing is ever
  permanently locked: a lock/ratchet is just the currently-winning intent, lifted by a newer one.
  A newer intent **replaces** the older: a param it does not name returns to unconstrained and a
  master switch it leaves unset returns to on, as if the old intent had evaporated (ER31; until
  then the old fields stayed applied). The timing intent (`sys/govern/timing`) is the same — a
  field it leaves at `0`, or sets outside the bound, is the node's own value again.

#### Operator surface — HTTP gateway (WS-C Track 3)

The fleet-intent surface is also exposed over the gateway, so a HITL operator (or an
external agent) governs without a Rust dependency. HTTP is **opt-in per node** (the
`gateway` feature); headless nodes still reconcile and self-heal — they just are not an
operator entry point. Publishing is an idempotent LWW KV write, so **any** gateway node
accepts the POST and it gossips to converge — no elected/active endpoint, no forwarding
(want one URL? put an operator-side load balancer in front of the gateway nodes).

| Route | Scope | Body / effect |
|---|---|---|
| `POST /gateway/govern/tuning` | `govern:write` | `{"enabled":bool?, "params":[{"param","floor"?,"ceiling"?,"ratchet":"up\|down\|off"}], "target":NodeId?}` → publishes a `GovernIntent` to `sys/govern/fleet`. **400** (2.26.0) for an unknown field (top level or in a directive), a non-boolean `enabled`, a non-integer `floor`/`ceiling`, or a `target` that is not a node-id string |
| `POST /gateway/govern/timing` | `govern:write` | `{"health_check_interval_secs"?, "reconnect_backoff_secs"?, "target":NodeId?}` (`0`/absent = leave that setting as it is — a value an earlier intent applied stays while any fresh intent stands, and reverts only when none does) → publishes a `TimingIntent`; a node that pinned its timing locally ignores it. Refused **400** (2.26.0; before, each was published and answered `published: true`): a value above 3600 / 300, a field that is not a non-negative integer, a body that is not an object or names an unknown field, an intent that governs neither setting, and a `target` that is not a node id (it was read as *no target* — the whole fleet). To release governance, stop publishing: an intent lapses after its 30 s lease. The KV doors (`/gateway/kv`, `/gateway/kv/quorum`, `/gateway/overlay/consistent/set`) refuse every key in a namespace the substrate or a companion owns **403** `protected_key` (2.27.0; `sys/` and `consensus/` since 2.26.0), the topology override included — it has its own route below — an intent goes through its `govern:write` route. **Not claimed:** a peer writing `sys/govern/…` through Layer I is accepted (detection, not prevention), and the intent's `written_at_ms` is the writer's — a future stamp keeps it fresh until a newer intent replaces it |
| `POST /gateway/govern/membership` | `govern:write` | `{"group", "min", "max"?, "drain":[NodeId]?, "target":NodeId?}` → publishes a `MembershipIntent` to `sys/govern/membership/{group}`. **400** (2.26.0) for a missing or non-integer `min`, a non-integer `max`, an unknown field, or a `target` that is not a node-id string |
| `POST /gateway/govern/topology-override` | `govern:write` | `{"group", "override": bool}` → `true` writes `sys/topology-override/{group}` = `true`, relaxing the group's Hard topology gate; `false` tombstones it. Audited in a `compliance` build with `[tls]` configured. **400** for a missing or `/`-bearing group, a non-boolean `override`, or an unknown field (2.27.0; before, the escape hatch was an unaudited raw `kv:write`) Read which overrides are engaged from `topology_overrides` on `GET /gateway/govern` (`govern:read`) — the raw KV routes refuse `sys/`. The record is unsigned and any admitted member can write or tombstone it; the list reports it as the gate reads it |
| `POST`/`DELETE /gateway/govern/group` | `govern:write` | `{"group"}` (POST) / `?group=G` (DELETE) → **this node** joins or leaves `group`. The route for a **governed** group — one under a live membership intent — whose members decide its elections; `POST`/`DELETE /gateway/mesh/group` (`mesh:write`) refuses such a group **403** `governed_group`. Works for any group; audited. A `DELETE` refuses any parameter but `group` (a `target` is not dropped and applied here). The group stays governed while its intent is re-published within 5 min; `POST /gateway/units/declare` refuses a governed group's `[[group]]` (2.29.0) |
| `POST /gateway/govern/profile` | `govern:write` | `{"profile": "legacy"\|"observe"\|"enforce-local"\|"enforce-allocated"}` → steps **this** node's control profile ([control-profiles.md](control-profiles.md)); an unknown name is **400**, as is a non-object body or any other field (`target` included — 2.27.0; before, it was dropped and the step applied here). Audited like the others |
| `GET /gateway/govern` | `govern:read` | this node's **effective** tuning-governor snapshot (reconciled local pins + fleet intent) |

- **Per-node control without per-node HTTP:** set `target: <NodeId>` on a tuning, timing or membership intent and POST
  it to *any* gateway node — it gossips to everyone (including headless nodes) and only the
  named node applies it (with local veto). Never reach a node's own HTTP for this. (`/govern/profile`
  takes no `target` — it refuses one, 400 — and steps the node that answers.)
- **Scopes are deny-by-default** (`compliance`): `govern:read` / `govern:write` must be granted
  via `gateway_scoped_tokens` (or OIDC group mapping); an unmapped token is 401, an
  insufficient one 403.
- **Provenance:** in a `compliance` build with `[tls]` configured, every governance POST — tuning, timing,
  membership, profile, topology-override, `POST`/`DELETE /gateway/govern/group`, and `POST /gateway/identity/revoke` — is sealed into the WS2
  tamper-evident audit trail (`action = Admin`, principal `gateway/govern`), queryable + verifiable at
  `GET /gateway/audit`. One that leaves no record — no `compliance`, or no `[tls]` identity to seal with (warned) —
  is counted: `/stats` `governance_unaudited` beside `governance_changes` (2.27.0). Alert on it where the audit
  trail is a control.
- **Observability:** per-node Prometheus gauges (`mycelium_governor_auto_enabled`,
  `mycelium_governor_{floor,ceiling,ratchet,locally_pinned}{param=…}`) report **effective**
  state on `/metrics` (`metrics` feature; ceiling `-1` = unbounded, floor `0` = no floor). The
  operator aggregates the fleet view in their own Prometheus/Grafana — *library, not platform*.
  Prometheus carries effective state only; intent history lives in KV + the audit trail.

---

## Gossip transport modes — SWIM (default) vs legacy TCP-ping

Mycelium has two liveness/membership modes. They share the same TCP data plane
(KV/Signal delivery + anti-entropy); they differ only in *how a node learns which
peers exist and which are alive*.

| | **SWIM** (default, `swim_failure_detector = true`) | **Legacy TCP-ping** (`=0`) |
|---|---|---|
| Liveness | UDP failure detector: direct probe → indirect probe (via `k` relays) → suspect → dead | TCP `Ping` heartbeats; a peer not heard from within `health_check_interval × peer_eviction_intervals` is evicted |
| Discovery | Membership gossip piggybacked on every probe (UDP) | Peer list piggybacked on TCP `Ping` (`ping_peer_sample_size`) |
| Connection cost | **~2k** persistent TCP connections per node (k = fan-out), independent of N — UDP probes leave no conntrack/iptables-FORWARD state | **O(N×K)** capped by `max_active_connections`, but every probe is a TCP connection |
| Eviction owner | the failure detector (health-monitor staleness eviction is **disabled**) | the health monitor (staleness eviction) |
| Scales to | ~100+ nodes on a Linux bridge without hitting the iptables FORWARD ceiling | bounded by `max_active_connections`; the connection churn still pressures conntrack |

**Why SWIM is the default.** On a Linux bridge the iptables FORWARD chain grows
O(N²) with persistent TCP connections and the late-joiner/new-connection path
stalls (errno 110) well below 100 nodes. SWIM moves liveness/heartbeats to
connection-free UDP, so the seed and every node hold a flat ~2k TCP connections
regardless of cluster size. Validated over Docker: `seed_established` flat at
N=50 (24) and N=100 (22); 50-worker resilience late-joiner passes (see
`docs/plans/v2-wsb-scale-transport.md`).

**Switching.** Set `GOSSIP_SWIM_FAILURE_DETECTOR=0` to fall back to the legacy
TCP-ping path (e.g. environments where intra-cluster UDP is blocked). The UDP
socket binds the **same port number as the gossip TCP port** by default (one
firewall rule for both); override with `GOSSIP_SWIM_UDP_PORT` only if TCP/UDP must
be separated.

> **⚠ Rolling-upgrade caveat — do not mix modes in one cluster.**
> A SWIM-on node owns liveness and evicts any peer that fails its UDP probes — so
> a SWIM-on node will mark a SWIM-*off* peer (no UDP listener) **Dead** and drop it.
> Flip a whole cluster together. For a staged upgrade, pin
> `GOSSIP_SWIM_FAILURE_DETECTOR=0` on the new binary until every node carries it,
> then restart the cluster into SWIM-on. (Not a concern for fresh clusters.)

### SWIM tuning by environment size

The SWIM defaults (`probe 500 ms`, `12 gossip updates/datagram`) are tuned for
membership to converge **past the de-pin threshold (`> k + k/3`) at ~100 nodes
over a lossy bridge**. The membership-gossip *rate* (`updates × 1000/probe_ms`) is
the knob that matters as N grows — if it is too low, membership stays sparse, the
well-known seed stays over-represented in forwarding sets, and `seed_established`
creeps toward N instead of staying flat.

| Cluster size | SWIM settings | Notes |
|---|---|---|
| ≤ ~30 nodes | defaults | membership converges trivially; nothing to tune |
| ~50–150 nodes | defaults (`probe 500`, `updates 12`) | the validated operating point (G1/G3 green) |
| ~150–500 nodes | `swim_gossip_updates = 12–15`, `swim_probe_interval_ms = 400` | raise the gossip *rate* so membership still crosses the de-pin threshold; keep one datagram under the 512 B MTU (≈ 13 × ~25 B) |
| flaky/lossy network | raise `swim_suspicion_timeout_ms` (e.g. 8000) and/or `swim_indirect_probes` (e.g. 4) | fewer false-positive evictions when probes are dropped |

Diagnostics: `GET /stats` exposes `peers` (SWIM membership view size — should
approach N) and `cached_connections` (live persistent writers — should stay ~k).
A `peers` value well below N at scale means the gossip rate needs raising.

---

## Hard invariants

These relationships must hold or the cluster will oscillate, stall, or produce
spurious anti-entropy storms. They are not enforced by `validate()` — violating
them is legal but pathological.

> **Mode note.** Invariants #1 and #2 (startup `StateRequest` timing and the
> staleness-eviction window) describe the **legacy TCP-ping liveness path**. Under
> the default **SWIM** mode, liveness and eviction are owned by the UDP failure
> detector, not the health monitor — see §"Gossip transport modes". Invariants #3–#5
> (propagation window, TTL, writer-channel depth) and everything below apply to
> both modes; the `max_active_connections` caps in §Scaling remain useful as a hard
> ceiling but are no longer the primary connection-bound under SWIM (which is
> inherently ~2k).

### 1 — Backoff must be shorter than the health-check interval (minus safety margin)

```
reconnect_backoff_secs  <  health_check_interval_secs − 2
```

**Why it matters.**  When a node restarts it sends a startup `StateRequest` to
each bootstrap peer (at t ≈ startup + jitter). The receiver sets an
anti-entropy cooldown equal to `health_check_interval_secs − 1`.  The health
monitor's first tick fires at t ≈ startup + interval, which is the first moment
a *retry* `StateRequest` can be sent.  For that retry to arrive after the
cooldown has expired, the startup `StateRequest` must have landed more than
`interval − 1` seconds earlier — which is only true if the startup request went
out at time  `t < 1 s` into the interval.

Separately, the startup `StateRequest`'s *response* travels from the peer back
via a TCP writer, which may be in reconnect backoff because the node was recently
absent. The response makes that writer dial again, after a gap of at most about a
second and a half; the writes dropped meanwhile come with a later pull.

**Combined constraint:**
```
reconnect_backoff_secs  <  health_check_interval_secs − 2
```

At the defaults (backoff = 5 s, interval = 10 s) the margin is 3 s.
The integration-test demo binary uses backoff = 2 s to maximise convergence
speed; at that value the margin is 7 s and `GOSSIP_RECONNECT_BACKOFF_SECS=2`
is safe.

**If you increase `health_check_interval_secs`** (e.g. to 30 s for a quieter
cluster), you can also raise `reconnect_backoff_secs` up to `interval − 3` s
without violating the invariant.  Raising backoff reduces reconnect-storm
pressure on large clusters (see §Scaling).

---

### 2 — Eviction window must exceed the maximum expected restart gap

```
health_check_interval_secs × peer_eviction_intervals  >  longest_restart_gap_secs
```

`longest_restart_gap_secs` is the wall-clock time from when a node stops to
when it is fully accepting TCP connections again.  For Docker containers this is
typically 3–10 s.  For VMs or bare-metal nodes that must reboot it can be
several minutes.

**Why it matters.**  A peer that is evicted before it comes back loses its
"trusted" status.  The restarted node's startup `StateRequest` will be rejected
by `StateRequest → unknown peer` guards, and it must wait for a full Ping
exchange (one tick = `health_check_interval_secs`) before anti-entropy can
start.  That delay compounds with the backoff invariant above and can push
convergence beyond the operator's expectation.

**Default:** 10 s × 3 = 30 s — sufficient for Docker and most cloud VM restarts.

For bare-metal reboots (60–120 s): set `peer_eviction_intervals = 15` or raise
`health_check_interval_secs` to 20 s and keep intervals at 3 (= 60 s window).

---

### 3 — Propagation window must cover the eviction window

```
propagation_window_secs  ≥  health_check_interval_secs × peer_eviction_intervals
```

`propagation_window_secs` controls two expiry cutoffs:
- Seen-set nonce retention (duplicate suppression).
- Tombstone GC retention.

If the propagation window is shorter than the eviction window, a tombstone can
be GC'd before a restarted node has had a chance to receive it.  On rejoin the
restarted node's store will not have the tombstone, so the value will resurface —
effectively an "undelete" race.

**Default:** 60 s is 2× the default eviction window (30 s), which provides a
2× safety margin.  If you extend the eviction window, raise
`propagation_window_secs` proportionally.

---

### 4 — TTL (hop count) must be at least the gossip diameter

```
default_ttl  ≥  ceil(log₂(N))    where N = cluster size
```

`default_ttl` is a *hop counter*, not a wall-clock expiry.  Each forwarding
hop decrements it by one; a frame with TTL = 1 is applied locally and not
forwarded.  A value that is too low partitions the gossip graph — nodes beyond
`default_ttl` hops never see the update.

| Cluster size | Minimum TTL |
|---:|---:|
| ≤ 4 nodes | 2 |
| ≤ 8 nodes | 3 |
| ≤ 32 nodes | 5 |
| ≤ 256 nodes | 8 |
| ≤ 1 024 nodes | 10 |

The default of **5** is safe up to ~32 nodes.  Large TTL values do not cause
oscillation (the seen-set deduplicates copies), but they do increase the total
message volume.  A broadcast storm cannot happen: each nonce is forwarded at
most once per node regardless of TTL.

**Use one value fleet-wide.** A node relays a received frame with at most its *own* `default_ttl` hops — a KV write
always, a signal since #960 ([deprecations §212](../guide/deprecations.md)) — so a fleet's reach is its smallest
`default_ttl`, not its largest. A sender with a larger value loses reach at the first smaller hop: a signal travels at
most that node's `default_ttl − 1` further hops, and an `Individual` frame (an RPC, a consensus promise or vote) to a
node past that horizon with no direct route does not arrive. A write past it is repaired by anti-entropy; a signal is
not. The node counts each signal it clamps in `/stats` `signal_ttl_clamped` (`gossip_signal_ttl_clamped_total`); 0
when the fleet agrees.

**`auto()` can make a mixed fleet from identical config.** `GossipConfig::auto()` leaves `default_ttl = 0`, and
`derive_unset` fills it per node from that node's own bootstrap list: `max(5, ⌈log₂(N+1)⌉)` with
`N = bootstrap_peers.len() + 1`. Nodes given bootstrap lists of different lengths can therefore derive different
values — once any node lists 31 or more bootstrap peers (it derives 6 or more, the others 5). Set `default_ttl`
explicitly, to the same value on every node, in a fleet that large or whose bootstrap lists differ.

**Ringing / amplification.**  The total message copies for one write is bounded
by `N × fanout` (not `fanout^TTL`) because the seen-set stops re-forwarding.
The amplification factor is therefore `fanout` (typically 4–8 from
`max_forwarding_peers`), not exponential.

---

### 5 — Writer channel depth must cover burst fan-in

```
writer_channel_depth  ≥  N × default_ttl    (approximate; exact = worst-case burst)
```

Each peer-writer has an MPSC channel of depth `writer_channel_depth`.  In a
write burst (e.g. node startup anti-entropy, or a bulk `set` loop), the
intermediate node that receives the most simultaneous forwards can saturate its
inbound processing, causing downstream writers to queue up.  When a writer's
channel fills, frames are **silently dropped** (only visible via
`system_stats().dropped_frames`).

At the defaults (depth = 256, fanout ≤ 4) the queue absorbs bursts of up to
64 simultaneous in-flight writes.  For clusters of >64 nodes with frequent
bulk writes, raise to 1024 or more.

---

## Scaling guidelines by cluster size

### Small cluster (≤ 20 nodes)

Defaults are correct.  No ceiling (`max_active_connections = 0`) is fine: the auto fan-out is a full mesh up to 9
nodes and `2·⌈log₂ N⌉` beyond.

```toml
health_check_interval_secs = 10
reconnect_backoff_secs      = 5
peer_eviction_intervals     = 3
default_ttl                 = 5
max_active_connections      = 0   # no ceiling: the auto fan-out decides
```

### Medium cluster (20–100 nodes)

In a full mesh the O(N²) TCP connection count becomes the binding constraint around 50 nodes
on Linux bridge networks (iptables FORWARD chain saturation — see CLAUDE.md §iptables).
Cap each node's active set (the peers it forwards gossip to and, with SWIM off, pings) to
avoid the cliff; writers outside the active set (see `max_active_connections`' doc) still open.

```toml
health_check_interval_secs = 10
reconnect_backoff_secs      = 5
peer_eviction_intervals     = 3
default_ttl                 = 7         # log₂(100) ≈ 7
max_active_connections      = 16        # √N ≈ 10; use 16 for margin
max_forwarding_peers        = 8
ping_peer_sample_size       = 20        # keep; gossip-discovery still works
writer_channel_depth        = 1024      # default; listed for completeness
max_seen_entries            = 250_000   # 100k × 2.5
```

Gossip diameter at K=16: log(100)/log(16) ≈ 1.7 hops. All nodes are reachable
within 2 hops; TTL = 7 is more than sufficient.

### Large cluster (100–1 000 nodes)

Raise the interval to reduce ping traffic, raise the backoff proportionally to
preserve the invariant, and cap connections aggressively.

```toml
health_check_interval_secs = 30
reconnect_backoff_secs      = 10        # < 30 − 2 = 28 ✓
peer_eviction_intervals     = 3         # eviction window = 90 s
propagation_window_secs     = 180       # ≥ 90 ✓
default_ttl                 = 10        # log₂(1000) ≈ 10
max_active_connections      = 20        # log(N); gossip diameter ≈ 3 hops
max_forwarding_peers        = 6
ping_peer_sample_size       = 20
writer_channel_depth        = 4096      # N × fan-out = 4 000 at N = 1 000
gossip_channel_capacity     = 4096
max_seen_entries            = 1_000_000 # ~24 MB; scale with write rate
max_inbound_frames_per_sec  = 500       # guard against misbehaving peers
```

### Very large cluster (> 1 000 nodes)

At this scale run SWIM, the hybrid TCP/UDP transport, which ships and is on by
default (§"Gossip transport modes"): its probes leave no conntrack state, and each
node keeps about `2k` persistent TCP connections.  Beyond that:

- Use a dedicated seed tier (2–3 long-lived nodes, all others connect only to seeds).
- Set `max_active_connections = bootstrap_peers.len() + 5` to keep each node's
  active set (forwarding targets; with SWIM off, also ping targets) bounded regardless
  of topology discovery. Writers outside the active set still open — among them the
  answers to a new sender's `Ping` and to a `StateRequest`, pins, control lanes and
  electorate routes (the field's doc lists them).
- Accept higher gossip diameter (3–4 hops) and raise TTL accordingly.
- Enable `writer_idle_timeout_secs = 120` so idle connections to transient peers
  are reclaimed, preventing fd exhaustion.
  Keep `inbound_idle_timeout_secs` above it (the default `300` is; `validate()` refuses
  one at or below it): the reader closing a link before the writer does costs that
  writer's next frame.

---

## RPC-heavy pairs & the topology-pressure warn

A call to a peer outside the forwarding set opens a link, which closes after 2 s without a frame. **A pair that calls less often than that pays
for a new connection each time**, there and back: under TLS the call takes 1.5 ms instead of 0.26 ms, and up to 2.4 ms, in
plaintext 0.5 ms (medians of 40, release build, loopback, Apple silicon; add two or three round trips of your network). Pin it. Any other `Individual` signal between two such nodes, and a call no link could be
opened for, goes by relay, and the node tells you:

```
WARN Individual-scoped frame has no direct route; flooding via relay
     (topology pressure — consider peering RPC-heavy pairs directly) target_node=…
```

and `individual_flood_fallbacks` grows on `/stats`. **Remedy:** the side that initiates the
RPCs pins the route — `agent.connect_peer(peer)` (idempotent; also pre-warms the TCP
connection so the first RPC doesn't pay setup on its own deadline; `disconnect_peer`
reverts). One-shot signals never need this — flooding is correct for them; pin only *hot
request-response pairs* (the tuple-space does this automatically for secondary↔primary —
the pattern to copy is its warm-keeper, `mycelium-tuple-space/src/lib.rs`). Background:
[runtime-invariants](../wiki/dev/architecture/runtime-invariants.md).

**Two other causes of the counter, where pinning is not the remedy** (2.44.0, [deprecations
§226](../guide/deprecations.md)). The counter also rises when a frame has a direct route (a forwarding target or
a pin) but that peer's writer is **backing off**, because its last dial timed out, was refused in the handshake, or its last write stalled. The frame then floods
through relays instead of being lost, and the node logs:

```
WARN Individual-scoped frame's direct route is in its reconnect backoff; flooding via relay target_node=… count=…
```

The pair is already pinned or peered, so pinning again changes nothing. Ask why this node cannot reach the peer
directly. The peer may be down: a dead pinned peer costs a bounded flood per frame until the pin is dropped
(`disconnect_peer`), as a tuple-space primary's heartbeat to a dead secondary does. The peer may refuse this
node's certificate, or be at `max_connections` or `max_connections_per_source`, which floods only after
the wait below. Or the path may be
asymmetric: relays reach the peer and this node does not. Such a frame also makes the writer redial, at gaps that grow to
about a second, and the counter stops when a dial succeeds. When a relay took the frame, the writer is given a `Ping` to
redial for rather than the frame (`left_to_relays` in `individual_frames_dropped`). The `Ping` is counted in `dropped_frames`
and `peer_drop_counts` while the dials fail, so for a pinned peer those counts overstate loss.

A peer whose port *refuses* the dial, or that *closes* each connection, is not flooded to at first: that is what a process
that has gone looks like, so the frame waits for this node's next dial, and is counted `dial_failed` or `fate_unknown` if that
fails too. Once the peer would have been declared dead (half a minute and more; 29 to 37 s measured at the
defaults, longer with a longer health tick, 50 s without SWIM) and is still a member, its frames flood as above. **A peer at `max_connections` or
`max_connections_per_source` closes this node's connections, and this node's calls to it fail for that long** ([what is
proven](what-is-proven.md#requests-and-replies-reach-a-restarted-peer)); the time
can start again when the writer is replaced. Under TLS a peer at its cap cuts the handshake off and costs one dial, two to three
seconds; one that refuses the port, or closes after the handshake because it refuses this node's certificate, costs the whole
time there too. Raise the cap on that peer, or mend the certificate.

**A node that many others call** holds one inbound connection for each caller. When the last eighth of its `max_connections` is
taken, it closes the one idle longest among those that carried nothing but calls to it, so its members keep their place. The
caller loses nothing that this node reads within a second, and its next call dials again. `inbound_call_links_closed` counts them; a
steady rise says to raise `max_connections`.

Up to `writer_channel_depth` (1024) frames for one peer wait in memory between two dials, about 1.5 s at most. A request that
waits there can run that long after its caller gave up.

A node with **no forwarding targets at all** (early startup, or one whose only route is a pin) counts every
Individual frame too. If the target is pinned and its writer is backing off, the frame is handed to that writer
alone; there is nothing to flood to, and the frame is lost if the writer's next dial fails:

```
WARN Individual-scoped frame has no forwarding targets: held for a route, or handed to its pin's writer in that
     writer's reconnect backoff target_node=… held=…
```

Otherwise a frame of the node's own is held for up to 10 s, a request no longer than its caller waits, and goes out when
the node learns of a peer; past that it is dropped, counted `no_route` in `individual_frames_dropped`. The remedy there is
membership, not pinning: check that the node has discovered its peers (`GossipAgent::peers()`, the bootstrap list).

### Electorate routes

A node's phase-2 votes go `Individual` to the proposer for a `Cluster` or `Groups`
proposal and for a verified electorate's `Group` proposal when a route can carry them — at most `k` members, or a
proposer already a forwarding target or pinned (a plain group's stay at the group's scope, and so do those of an
electorate larger than `k` at a voter with no direct route: §8.10's g > k cells measured 2 618 against 8 003 first
placed and 5 194 against 5 001 last placed, [not shown cheaper](what-is-proven.md#unrouted-vote-above-group-scope-past-k)),
so in a partial mesh they would pay the flood above. Its
consensus listener therefore opens an **electorate route** to the proposer of each `Group(g)` proposal of a verified
electorate it admits, when `g` is no larger than its resolved fan-out `k` and the proposer is a member, is in
its `peers`, and is neither a forwarding target nor pinned (2.44.0, [deprecations
§227](../guide/deprecations.md#227-electorate-routes-a-voter-holds-a-direct-route-to-a-proposer-it-heard-while-consensus_votes_to_proposer-is-on-2440)).
No pinning is needed for consensus. A node holds at most `k` routes; they sit outside `max_active_connections`, and
each proposer gains up to `g − 1` inbound connections per group it proposes in. `/stats` shows `electorate_routes`
(the set's size) and `electorate_route_floods`; the metrics are `gossip_electorate_routes` and
`gossip_electorate_route_floods_total` ([metrics.md](metrics.md)).

A route is used only while its writer is **connected**. Otherwise the frame floods, is counted in both
`individual_flood_fallbacks` and `electorate_route_floods`, and the writer is handed its copy so it connects or
redials. A few route floods as each route warms are expected: the warm happens when the proposal is admitted, and the
promise usually leaves while the dial is still in flight.

**A rising `electorate_route_floods`** means the routes are not holding: this node keeps routes to proposers it cannot
keep a connection to. Check:

- **Undialable proposers.** The proposer is down, its address in `peers` is wrong, or the path is asymmetric (relays
  reach it, this node does not). The writer's failed-connect warnings (`…; 1 frame dropped`, `Connect to X timed
  out …`) name it. A route whose writer is backing off stays, and
  redials about once per reconnect backoff while votes flow; its copies dropped in the backoff are counted in
  `dropped_frames` and `peer_drop_counts`, which overstates loss — the relays carried the frame.
- **Connection caps at the proposer.** Every voter of a group of `g` members opens one to it. A proposer near
  `max_connections`, or behind one address with `max_connections_per_source` set, refuses some of them: read
  `gossip_inbound_per_source_refused_total` there, and raise the cap or the per-source limit.
- **A certificate refusal** on the proposer's side under `[tls]` (`gossip_mesh_handshakes_refused_total` there).

**What it costs when routes do not hold.** Every vote floods. Measured (design note §8.10, N = 30, g = 5): a proposer
all four voters cannot dial cost about 21 700 sends over 12 ballots against 12 527 at the group's scope, **about
1.7×**, the scope arm unpaired; a full route set (the Cap cell, cap forced to 2) cost 1 646 sends a ballot against
1 585, about 4 % more. Those runs sent two frames a vote; a node
sends one, so read the ratios, not the counts. No setting turns this off: fix the cause above, or move the proposing to
a member the others can dial.

**How it reads beside `individual_flood_fallbacks`.** With routes holding, `individual_flood_fallbacks`
stays low for consensus traffic. Every route flood is also a fallback.
`individual_flood_fallbacks − electorate_route_floods` counts the rest, which is more than the frames with no route:
- frames with no direct route at all: votes in groups larger than `k` (the fleet-wide `consensus_electorate`
  included), `Cluster` and `Groups` proposals, votes whose route was refused because the set was full
  (`gossip_electorate_routes` held at `k`), and RPC between unpinned pairs;
- frames to a forwarding target or a pin, not routed, whose writer is backing off (§226; the same branch,
  `src/agent/tasks.rs`, counts these and route floods);
- frames sent while this node has **no forwarding targets at all**: each `Individual` frame is counted a fallback (with
  no route flood, even to a routed peer) unless its target is pinned and that pin's writer is not backing off; it is
  not flooded — it is handed to a pin's writer, or dropped (above).

So a rising fallback count with route floods flat does not by itself say which: an undialable target or pin gives the
same signature as a missing route. Read the `warn` lines, which name the target and say which branch counted it. They are sampled from the
one shared count (the first and every 256th fallback overall, not per kind), so a rarer kind may not be logged; and the
"direct route is in its reconnect backoff; flooding via relay" line covers both a target or pin backing off and a route
whose writer is not yet connected. Both
counters include frames this node **relays** to a peer it routes to, not only its own.

## Reconnect storm mitigation

After a network partition heals, all partitioned nodes simultaneously try to
reconnect, send Pings, and trigger anti-entropy.  The risk is:

1. **Connect storm** — O(N²) concurrent TCP SYN packets.
2. **Anti-entropy storm** — every node sends a `StateRequest` to every other;
   each receiver schedules a full KV scan.

**Mitigations already in place:**
- `health_check_max_jitter_ms` (default 0) — add 200–2000 ms of random jitter
  to each node's first Ping tick after startup or reconnect.  This staggers the
  reconnect wave across the cluster.
- Anti-entropy cooldown (`health_check_interval_secs − 1` per connection) — each
  connection processes at most one full scan per health-check interval.  The
  rate of full scans cluster-wide is bounded by `N/interval`.
- `max_active_connections` — caps each node's active set (the peers it forwards
  gossip to and, with SWIM off, pings) at K, reducing the burst connection count from
  O(N²) to about O(N × K). It does not cap every outbound connection: among the writers
  outside it, a node answers a new sender's `Ping` with a ping-back and a pull, and a
  `StateRequest` with a `StateResponse` (`mycelium-core/src/connection.rs`); such a
  writer idle-closes after `writer_idle_timeout_secs`.
- Delta sync — `StateRequest` includes the sender's key→timestamp index; the
  receiver only sends keys the requester is missing.  A fully-synced node
  receives an empty `StateResponse` (hash fast-path), costing only a few bytes
  of network I/O.

**Recommended jitter setting for large clusters:**
```toml
health_check_max_jitter_ms = 2000   # stagger up to 2 s across all nodes
```

This spreads the first Ping tick uniformly over a 2-second window, reducing
the peak connection rate by the cluster size factor.

---

## Seen-set and duplicate suppression

Every Data (KV) and Signal frame carries a random nonce.  The seen-set records
each nonce for `propagation_window_secs` and discards frames whose nonce was
already seen.  This is the primary mechanism preventing message ringing.

Under `[tls]` a write is recorded only once its signature is good, and by that
signature, not by its nonce alone.  So a frame somebody else sends under the same
nonce, a good one too, does not take its place, and a write refused before its key was trusted is taken
when it comes by another path.

**Capacity pressure.**  In a cluster of N nodes each emitting F signals/second,
the seen-set fills at rate `N × F × propagation_window_secs` entries.  At
100 nodes × 1 signal/s × 60 s = 6 000 entries — well within the 100 000 default.
At 1 000 nodes × 10 signals/s × 180 s = 1 800 000 entries — raise `max_seen_entries`.

When more than `max_seen_entries` are held, the older ones go first, but none within 60 s of its last
copy. At twice `max_seen_entries`, and never below 4,194,304 (some 300 MB), no more frames are read until
there is room: the senders wait, and nothing is dropped here (`seen_set_waits` on `/stats`). At a sender its queue toward this node
fills and drops what finds no room: a write comes again by anti-entropy, a signal does not. From half of that a
member that brings more than 262,144 frames in a minute, over all its connections, waits first; under TLS a
member is the node its certificate names, else the address it comes from. One that brings no more than 4,096 is always read. A
connection's frames are charged at every 256th and when it ends, so connections open at the same time can together pass the
mark by up to 255 frames each: some 261,000 at the default `max_connections`, and for a moment twice that. A connection that waits
keeps its place among `max_connections`; `max_connections_per_source` bounds how many one address can hold.

**What a flood does to a fleet.** One member alone can fill half the memory. Then every member that brings more than 262,144 frames a
minute is read late, an honest one too. Several together, past 40,000 new frames a second, can fill it: then nodes read all but the
quietest connections late, for up to a
minute at a time, and so learn of writes, revocations and votes that come by those connections late; a write still comes by another
peer or by anti-entropy, and a consensus round can time out and be tried again. Nobody is taken for dead by it.

---

## Tombstone safety window

Tombstones are retained for:
```
default_ttl × propagation_window_secs × 10
```

At defaults: 5 × 60 × 10 = 3 000 seconds (~50 min).  This is intentionally
conservative: a node partitioned for up to 50 minutes will still receive the
tombstone on rejoin and not resurface the deleted value.

The `×10` factor is a hardcoded safety multiplier in the GC task.  If your
partition tolerance requirement is longer than `default_ttl × propagation_window_secs`
seconds, raise `propagation_window_secs` rather than relying on this multiplier.

---

## Monitoring checklist

| Metric / stat | Healthy | Investigate when |
|---|---|---|
| `system_stats().dropped_frames` | stable or 0 | growing — writer channels filling; with `dead_shards` > 0 (log "Gossip shard N … dead", `forward_closed`), a shard task stopped instead (#953, `deprecations.md` §210) |
| `system_stats().local_write_wait_timeouts` | 0 | any value — the disk did not answer a write in `wal_ack_timeout_ms`, or a gossip shard stopped; the receipts say `unknown` or `queued_for_gossip: false` |
| `/stats` `local_write_wait_timeouts_behind_snapshot` | 0 | any value — `wal_ack_timeout_ms` is shorter than a snapshot of this store ([sizing](#wal-ack-timeout-sizing)), or the disk is slow |
| `system_stats().peers` | ≈ cluster size (or K for capped mesh) | 0 — node is isolated |
| `system_stats().store_entries` | matches expected key set | diverging from other nodes |
| `system_stats().gc_alive` | `true` | `false` — GC task crashed |
| `GET /ready` | 200 | non-200 — caps advertised or dead shards |
| `GET /stats` `dropped_frames` | same as above | — |
| `system_stats().electorate_route_floods` | a few as routes warm, then flat | a sustained rise beside `individual_flood_fallbacks` — undialable proposers or their connection caps ([electorate routes](#electorate-routes)) |
| `system_stats().active_bulk_handlers` | 0 or low | at `max_concurrent_bulk_handlers` ceiling — raise limit or reduce bulk call rate |
| Warn log `Write to X failed` | occasional on restart | persistent — peer unreachable |
| Warn log `Gossip shard N full` | none | writer_channel_depth or gossip_channel_capacity too small |
| Warn log `bulk_serve: handler concurrency limit reached` | none | active_bulk_handlers at ceiling — incoming bulk signals being dropped |
| `mycelium_kv_receipts_total{local_durability}` | the split you intended | a large `buffered` share you did **not** intend — under `Async` that is *survives a crash, lost to a power cut*. Any `failed` is a disk or writer fault; any `unknown` a disk that did not answer in time |
| `mycelium_control_decisions_total{decision="would-hold"}` | near 0 once you have stepped up | high while on `observe` means an enforcing profile would be holding a lot — read *which* `class` before stepping up |
| `mycelium_ae_decisions_total{verdict="permit",mapping="unmapped"}` | **always 0** | non-zero is a defect, not a policy question: an unmapped operation cannot be permitted |
| `mycelium_ae_preflight_refusals_total{reason="evidence_not_recorded"}` | 0 | any rate — an action was refused *although permitted*, because it could not be recorded. A journal or disk fault wearing an authorisation costume |

The contracts-axis series above are `metrics`-gated and documented in
[metrics.md](metrics.md); the profile ladder they qualify is
[control-profiles.md](control-profiles.md).

---

## Performance baselines

*Moved from the repo README (2026-07-10).*

Measured on the development machine, release build (`cargo bench`). Local hot-path only — no network I/O. Run `cargo bench` to regenerate on target hardware.

| Benchmark | Median | Notes |
|---|---|---|
| `kv/set` | 151 ns | Local store write + gossip channel dispatch |
| `kv/get` hit | 16 ns | Lock-free papaya read |
| `kv/get` miss | 13 ns | Same path, no allocation |
| `scan_prefix` 100 entries | 332 ns | Typical pheromone-trail store size |
| `scan_prefix` 1,000 entries | 2.7 µs | |
| `scan_prefix` 10,000 entries | 41 µs | |
| `scan_prefix` 100,000 entries | 622 µs | **~1 ms — monitor if store grows here** |
| `signal_fanout` 1 handler | ~700 ns | emit + boundary check + deliver + drain |
| `signal_fanout` 4 handlers | ~1.0 µs | |
| `signal_fanout` 16 handlers | ~1.4 µs | Very flat — mpsc try_send is cheap |

`scan_prefix` uses a prefix index for a fast O(|segment_keys|) path when the prefix segment is known (e.g. `"load/"`, `"grp/"`, `"svc/"`). Unknown prefixes fall back to an O(store_size) full scan. At typical pheromone-trail sizes (100–1,000 entries per segment) the cost is negligible relative to network latency.
