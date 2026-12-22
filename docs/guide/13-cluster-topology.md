# Chapter 13 — Cluster Topology and Seed Configuration

How nodes find each other, how the gossip mesh forms, and how to size and
structure the seed set for different deployment shapes.

---

## What actually makes a node part of a cluster

There is **no cluster object, no join API, and no registry** — membership is *emergent*. A node
is part of a cluster if two things hold:

1. **It can reach and gossip with the cluster's nodes.** You bootstrap by connecting to
   `bootstrap_peers`; gossip **peer-exchange** then spreads the full membership (nodes learn
   about peers they were never told about). You're in the cluster if the gossip reaches you.
2. **It passes admission** — with the `tls` feature, a peer is admitted only if it presents a
   certificate signed by the cluster's **CA** (`tls.ca_cert`). *That CA is the real definition
   of "this cluster"*: the set of mutually-reachable nodes holding a cert from the same CA.
   Without TLS there is no cryptographic gate — any node that can reach the port and speak wire
   v12 joins.

> **`cluster_name` does NOT define membership.** It is a **label only** — surfaced on `/stats`,
> as a `/metrics` `cluster` label, and in AgentFacts. It has *no effect on gossip or identity*.
> Two nodes with **different** `cluster_name`s on the same reachable network still form **one**
> cluster; the **same** `cluster_name` does **not** join two nodes that can't reach or
> authenticate each other. To *isolate* clusters, run a **separate mesh** — its own CA (or an
> unreachable network) — **not** a different name. (The cluster is also the data-isolation
> boundary: KV floods every node in it. See the guide on [security](09-security.md).)
>
> **Setting it** (optional; default = unlabelled): set it **in code** —
> `cfg.cluster_name = Some("prod-eu".into())` on a `GossipConfig::default()` — or via the env var
> `GOSSIP_CLUSTER_NAME=prod-eu`. ⚠️ **The env var only takes effect if your binary calls
> `cfg.apply_env_overrides()`** after building the config — like *every* `GOSSIP_*` knob, it is a
> deliberate opt-in, not automatic. A `GOSSIP_CLUSTER_NAME` that "does nothing" almost always means
> `apply_env_overrides()` was never called (build `GossipConfig` → `cfg.apply_env_overrides()` →
> `GossipAgent::new`). Read it back with `agent.cluster_name()`. Its whole job is telling *one*
> Prometheus/Grafana apart from several Mycelium environments (the `cluster="prod-eu"` metric label) — see
> [operations/observability](../operations/observability.md#naming-environments--monitoring-many-clusters).

## Scope vocabulary: `Cluster · Group · Individual`

The mesh has exactly three addressing scopes — a nesting, all → subset → one — used by both
signals (`SignalScope`) and consensus:

| Scope | Reaches | Signal | Consensus |
|---|---|---|---|
| **`Cluster`** | every node in the cluster | `SignalScope::Cluster` | `cluster_propose` |
| **`Group(name)`** | only nodes that joined the named group | `SignalScope::Group` | `group_propose` / `cross_group_propose` |
| **`Individual(node)`** | one specific node (RPC, votes) | `SignalScope::Individual` | — |

The relationship: `node ∈ group(s) ⊆ cluster`. **Cluster-scope = the whole cluster** — it is an
*addressing mode*, not a fourth topology level; there is nothing between cluster and group.

**Why one vocabulary for both signals and consensus?** Reach is reach: "this concerns the whole
cluster / this group / one node" is the same question whether you are *emitting a signal* or
*proposing a consensus value*. Sharing the three scopes across `SignalScope` and the `*_propose`
family — rather than inventing two parallel sets — is what lets you reason about addressing once and
apply it everywhere.

**Defining and monitoring a group** (who's in it, is it healthy): see the cookbook recipe
[*"How do I define a group, and monitor who's in it?"*](cookbook.md#how-do-i-define-a-group-and-monitor-whos-in-it)
— `join_group` / `define_capability_group` to define; `mesh().group_members(name)`,
`capabilities().resolve(filter)`, `fleet_snapshot().governed_groups` and `fleet_snapshot().group_sizes` (every
group's size, governed or not) to monitor.
**Monitoring the whole cluster** is `/stats` · `/metrics` · `/gateway/fleet` · `/gateway/diagnose`
→ [operations/observability](../operations/observability.md).

> **Note on "system".** Before 2026-07-10 cluster-scope was called `System` (`SignalScope::System`,
> `system_propose`, scope string `"system"`) — renamed to `Cluster` because it kept getting
> confused with the *cluster*. The old names still work: `system_propose` is a `#[deprecated]`
> alias, and the gateway/SDKs still accept `"system"`. The **one** surviving "system" is
> `system_stats()` — that is deliberate: it reports *this node's* runtime/protocol state, which is
> node-local, not a scope.

---

## How bootstrap works

`bootstrap_peers` is not a coordinator or a single point of truth. It is
a **contact list** — the addresses of a few well-known nodes a new node
dials immediately on startup to introduce itself. Once a handshake completes,
the new node learns the rest of the cluster through piggybacked peer lists
in Ping messages. From that point the seed nodes are peers like any other.

```
Node D starts
  │
  ├── dials seed-1:7947  →  receives Ping with known_peers: [seed-2, A, B, C]
  └── dials seed-2:7947  →  confirms topology
        │
        └── D dials A, B, C … topology converges over several ping rounds
```

**The bootstrap_peers list is read exactly once, at startup.** It has no
effect after `start()` returns. A seed node crashing after the cluster is
fully formed is invisible to existing members.

---

## Topology shapes

### 1 — Single seed (simplest, not HA)

```rust
config.bootstrap_peers = vec![NodeId::new("seed.internal", 7947)?];
```

Every worker dials the seed. Once membership propagates, workers discover
each other. Up to 9 nodes they form a full mesh; beyond that the default auto
fan-out (`gossip_fanout = 0`, `k ≈ 2·⌈log2 N⌉`) makes it a partial mesh, which
`max_active_connections` can bound further.

**Use when:** development, single-datacenter demos, clusters of ≤ 10 nodes.

**Risk:** if the seed is down when a new node starts, the new node cannot
join. Existing members are unaffected — they already know each other.

---

### 2 — Two seeds (recommended minimum for production)

```rust
config.bootstrap_peers = vec![
    NodeId::new("seed-1.internal", 7947)?,
    NodeId::new("seed-2.internal", 7947)?,
];
```

A joining node tries both in parallel; one reachable seed is sufficient.
The two seeds should be on separate hosts (or failure domains) so a single
failure does not block new joins.

**Use when:** production deployments of any size where new nodes may join
at any time.

---

### 3 — Three seeds (recommended for large or long-lived clusters)

Three seeds tolerate one seed being down for maintenance while still
providing redundancy. This matches typical Consul/etcd seed patterns and
is the right choice for clusters that need to survive rolling restarts of
the seed set itself.

```
GOSSIP_BOOTSTRAP_PEERS=seed-1:7947,seed-2:7947,seed-3:7947
```

**Use when:** clusters > 20 nodes, multi-AZ deployments, long-lived
production clusters.

---

### 4 — The stem fleet (identical nodes that load what the declarations call for)

Start with [Your first stem fleet](tutorials/01-first-stem-fleet.md) for a runnable,
model-free introduction before choosing deployment topology.

A fleet of one image: every node is `mycelium-stem --units <unit.toml>` (the `mycelium-wasm-host`
crate, feature `stem`) with the same unit file, a `[hosts]` table naming the kinds it can run, and
`[[presence]]` floors for the capabilities that must exist. One node also takes the librarian role
over the library (`--librarian`). Nothing application-specific is in the image; a node that sees a
presence floor below its count, or a `req/` entry with no provider, self-elects, pulls the artifact
from the catalogue, verifies and runs it. Kill a host and a standby does the same. Seeds are chosen as
in shapes 1–3; the stem shape is about *what the nodes hold*, not how they find each other.

**Where the bytes come from** is one flag, and since v2.22.0 it has three answers:

```sh
mycelium-stem --units host.toml                                   # the mesh: pull from whoever advertises the librarian
mycelium-stem --units host.toml --library /lib                    # a directory on the node (a mounted volume)
mycelium-stem --units host.toml --library s3://bucket/prefix      # an object store, by URL (feature object_store)
```

All three stage what they pull to disk under `<placement_root>/stage-<node>` (`--stage-dir` overrides) and
verify it before the runtime reads it: a component arrives in one `artifact.fetch`, a blob past the
10 MiB frame cap arrives in `artifact.fetch_range` pieces of 4 MiB, so a model host no longer needs a
mounted library. A host that staged something re-serves it to peers — in ranges too — so one node
with store credentials can feed a fleet that has none. The store form takes its credentials from the
environment (`AWS_*`, `GOOGLE_*`), is gated by the node's egress policy on the **endpoint host it
dials** — list `s3.<region>.amazonaws.com` (or `.amazonaws.com`), not the bucket
([artifacts.md § Remote blob stores](../operations/artifacts.md)) — and gives the librarian its
manifest from the store (`--librarian <unused> --manifest-source s3://bucket/prefix`), where it mirrors
what the manifest names. The `catalog_store` profile of the stem-examples suite is the whole shape
against S3Mock (`examples/units/catalog/README.md`).

A keyed `[[serve]]` endpoint names its **variable**, never its secret:

```toml
[[serve]]
name        = "inference"
endpoint    = "https://api.example/v1"
model       = "coop-storyteller"
api_key_env = "COOP_INFERENCE_KEY"      # read once at stem start; unset → the stem refuses to start, naming the section
```

so the unit directory stays safe to commit (`reference/unit-file.md` § `[[serve]]`).

**Its limits, on the tin** (`docs/plans/design-time-tooling.md` §13): only WASM components and
blobs load dynamically (a `blob` runtime needs its native consumer on the node); the catalogue is the
supply chain, so the publisher keys in `[hosts].trusted_publishers` and the namespaces `[hosts].publisher_namespaces`
binds each to are the posture to review; and
which host installs a given artifact is decided at runtime — the offline check says a host *exists*,
never which. The in-process fleet test `the_stem_fleet_fills_a_presence_floor_and_reheals` (three
stems, one librarian, a floor of two, a kill and a re-heal, and the checker's declaration compared with
what bound) is the shape's gate. The Docker cut runs too: the stem-examples suite (`make
test-stem-examples`, `docker/docker-compose.stem-examples.yml`) runs kill-and-reheal as stem
containers from one image — the `provisioning` profile kills the active provider and a standby stem
takes over, and the `reheal_deploy` profile kills the host serving a real model and the survivor
installs, activates and serves it.

### 5 — Full bootstrap mesh (all nodes listed as seeds)

```rust
// Every node lists every other node
config.bootstrap_peers = vec![
    NodeId::new("node-a", 7947)?,
    NodeId::new("node-b", 7947)?,
    NodeId::new("node-c", 7947)?,
];
```

Each node immediately connects to all others. There is no dependency on a
subset of long-lived seeds. This works well for **static, small clusters**
where the full address list is known at build time (e.g. a 3- or 5-node
embedded appliance, a fixed edge cluster).

**Implications:**
- Topology is fixed at the bootstrap list — no dynamic discovery needed.
- If any node is temporarily down, others do not notice during their own
  startup because they reach the remaining nodes.
- Set `max_active_connections = 0` (no ceiling) and `max_peers = cluster_size`
  to keep the topology exactly as configured and prevent the health monitor
  from adding transient peers.

**Do not use for dynamic clusters** — adding a new node requires redeploying
config to every existing node, which is operationally expensive.

---

### 6 — Partial seeds with `max_active_connections` (large dynamic clusters)

For clusters of 20+ nodes, O(N²) connections become expensive. The gossip
still propagates cluster-wide with fewer connections because Ping messages
carry piggybacked peer lists — nodes learn the full topology even without
connecting to every peer.

```rust
config.bootstrap_peers = vec![
    NodeId::new("seed-1", 7947)?,
    NodeId::new("seed-2", 7947)?,
];
config.max_active_connections = 12;  // each node's active set: at most 12 peers
```

The cap bounds the **active set** — the peers a node forwards gossip to (and,
with SWIM off, pings), whose writers it keeps warm. It does not bound every
outbound connection. Among the writers outside it: the connection handler
(`mycelium-core/src/connection.rs`) answers a new sender's `Ping` with a
ping-back and an anti-entropy pull, and a `StateRequest` with a `StateResponse`;
with SWIM off, the health monitor sends its start-up hello and pull to each
bootstrap peer, and a pull to a bootstrap peer that reappears; and pins
(`connect_peer`), control lanes and electorate routes. Such a writer to a peer
outside the active set idle-closes after `writer_idle_timeout_secs` (30 s by
default).

Bootstrap peers are not always in the active set. Under SWIM (the default) a
seed is an ordinary candidate (except at its keepers, which pin it at any size) while a node knows no more than
`k + k/3` peers.
Past that the node de-pins its bootstrap peers every health tick, keeping a
bootstrap peer only if it is one of the `BOOTSTRAP_KEEPERS` (3) members nearest
that peer by rendezvous rank in its own view (#917), and keeping at most
`k − 1` bootstrap peers in all. The remaining slots are filled from discovered
peers. With SWIM off, bootstrap peers are retained while the node knows fewer
than 8 peers.

Gossip propagation with K active connections per node reaches the full
cluster in ≈ `log(N) / log(K)` hops. At K=12 this is ≤ 4 hops for N up to
20 000 nodes.

**Environment variable:** `GOSSIP_MAX_ACTIVE_CONNECTIONS=12`

---

## The role of seed nodes in practice

| Property | Detail |
|---|---|
| **Seeds are not coordinators** | They hold no special state. Any node can be a seed for any other node. |
| **Seeds are soft-coordinators for joins** | If all seeds are unreachable, new nodes cannot join. Existing members continue operating. |
| **Seeds do not need persistence** | A seed that restarts re-joins normally via its own bootstrap peers and receives full state via anti-entropy within one ping round. |
| **Seeds should be long-lived** | Use dedicated seed nodes (not workers) that start before workers and outlive them. They need minimal CPU/RAM — they carry the same KV state as any other node. |
| **Seeds should not be the sole persistence nodes** | Any node with `persistence` configured survives a clean restart. You do not need to route persistence through seeds. |

---

## Key configuration parameters

| Parameter | Default | When to change |
|---|---|---|
| `bootstrap_peers` | `[]` | Always set in production |
| `max_active_connections` | `0` (no ceiling) | Set to 12–20 for clusters of 20+ nodes |
| `max_peers` | unlimited | Cap for fixed-topology clusters; leave unlimited for dynamic |
| `max_forwarding_peers` | unlimited | Set to `bootstrap_peers.len()` to pin topology to the seed mesh |
| `ping_peer_sample_size` | 20 | SWIM off: raise to 32 on large clusters for faster topology convergence. Under SWIM membership travels on its UDP gossip (`swim_gossip_updates`); this only sizes the sample a ping-back carries |
| `writer_channel_depth` | 1024 | Covers `N × fanout` up to N=256 at fan-out 4; raise beyond that or for bulk-write bursts |
| `reconnect_backoff_secs` | 5 | Raise to 30–60 on large clusters to avoid reconnect storms after partitions |
| `health_check_interval_secs` | 10 | SWIM off: how quickly dead peers are detected and evicted. Under SWIM the failure detector evicts (`swim_probe_interval_ms`, `swim_suspicion_timeout_ms`); this still sets the health tick (active-set reconcile; × `peer_eviction_intervals`, the anti-entropy resync window) |
| `peer_eviction_intervals` | 3 | SWIM off: evict after this many missed pings (30 s at the 10 s default). Under SWIM the failure detector evicts, and this sizes the anti-entropy resync window ([tuning: transport modes](../operations/tuning.md#gossip-transport-modes--swim-default-vs-legacy-tcp-ping)) |

All parameters are settable via environment variables (prefix: `GOSSIP_`).
See `GossipConfig::apply_env_overrides` or run with `RUST_LOG=debug` to
log the resolved config at startup.

---

## Cluster startup ordering

**Recommended startup order:**

1. Start seed nodes first and wait for them to bind their TCP ports.
2. Start worker nodes. Each worker dials at least one seed and joins.

There is no strict requirement — nodes retry bootstrap dials with exponential
backoff until they succeed. However, if workers start before any seed is up,
they will retry for up to `reconnect_backoff_secs` seconds per attempt and
may log connection errors during this window.

**In Docker Compose** use `depends_on` with a health check on the seed's
`/ready` HTTP endpoint:

```yaml
worker:
  depends_on:
    seed:
      condition: service_healthy
seed:
  healthcheck:
    test: ["CMD", "curl", "-sf", "http://localhost:8081/ready"]
    interval: 2s
    retries: 10
```

---

## Partition and recovery behaviour

When a network partition heals:
- The TCP connection to the peer is re-established (with `reconnect_backoff_secs` jitter).
- Immediately on reconnect, `request_state()` fires an anti-entropy `StateRequest` to the peer.
- The peer responds with all KV keys that the rejoining node is missing.
- Convergence completes within one round-trip after the connection is restored.

**Partition-isolated seeds do not cause data loss.** Seeds hold a copy of the
KV store like every other node. During a partition, both sides continue operating
independently. On heal, LWW resolution converges each key to the highest-HLC
write. No coordinator is required; no recovery procedure is needed.

---

## Sizing worksheet

| Cluster size | Seeds | `max_active_connections` | `writer_channel_depth` | Notes |
|---|---|---|---|---|
| 1–5 nodes | N/A | 0 (no ceiling) | 1024 (default) | Full mesh by default |
| 6–20 nodes | 2 | 0 (no ceiling) | 1024 (default) | Monitor `dropped_frames` |
| 21–50 nodes | 2–3 | 12 | 1024 (default) | Partial mesh |
| 51–100 nodes | 2–3 | 12 | 1024 (default) | Set `max_active_connections` **before** 50 — see cliff note below |
| 101–500 nodes | 3 | 15–20 | 2048 | Raise `ping_peer_sample_size` to 32 |
| 500+ nodes | 3–5 | 20 | 4096 | Consider multi-datacenter seed placement |

### The O(N²) TCP connection cliff

In a full mesh each node opens one outbound TCP connection to every peer it
knows about. For a cluster of N nodes this produces N×(N−1)/2 total connections
across the cluster. The default auto fan-out (`gossip_fanout = 0`,
`k ≈ 2·⌈log2 N⌉`, at least 8) is a full mesh only up to 9 nodes; a fixed
`gossip_fanout` of N − 1 or more with no `max_active_connections` is a full mesh
at any size:

| N | Total TCP connections (full mesh) | Docker bridge iptables FORWARD entries |
|---|---|---|
| 10 | 45 | ~45 |
| 20 | 190 | ~190 |
| 50 | 1 225 | ~1 225 — marginal on default bridge |
| 100 | 4 950 | **saturates** — new SYN packets dropped |
| 200 | 19 900 | well beyond Linux bridge default limits |

**The cliff is at approximately 50 nodes under Docker's default bridge driver.**
Above that, new TCP connections start timing out at the OS level (errno 110,
~2 min). This is not a Mycelium bug — it is a Linux bridge iptables FORWARD
chain limitation. The mitigation is `max_active_connections`:

```rust
// Each node's active set (forwarding targets; with SWIM off, also ping targets) holds at most K peers
config.max_active_connections = 12;
```

With K=12, gossip still propagates cluster-wide in ≈ `log(N) / log(K)` hops
(≤ 4 for N up to 20 000). Capability advertisements and anti-entropy are
equally unaffected because they use the existing connection pool.

**Set `max_active_connections` before your cluster reaches 50 nodes, not after.**
Once the iptables chain saturates, new connections start silently failing.

Alternative infrastructure fixes that remove the cliff entirely:
- Switch Docker network driver to `macvlan` (bypasses bridge iptables)
- Enable Linux `nftables` (hash-table replacement for the linear iptables chain)

The structural fix, the SWIM-style hybrid TCP/UDP transport, ships and is on
by default (`swim_failure_detector = true`): liveness probes are UDP and leave
no conntrack or iptables FORWARD state, and each node keeps about `2k`
persistent TCP connections ([tuning: transport modes](../operations/tuning.md#gossip-transport-modes--swim-default-vs-legacy-tcp-ping)).

---

## Avoiding common mistakes

**Listing workers as seeds** — Workers that restart or scale to zero will
cause join failures for other nodes. Use dedicated, long-lived seed processes.

**Single seed in production** — One seed going down for maintenance blocks
all new joins. Use at least two seeds on separate hosts.

**A full mesh on a large cluster** — O(N²) TCP connections saturate
the Linux bridge iptables FORWARD chain at ~50 nodes in Docker. Set
`max_active_connections = 12` for any cluster that may exceed 20 nodes.

**`writer_channel_depth` too small** — The default of 1024 covers `N × fanout`
up to N=256 at the default fan-out of 4. Size up beyond that, and for
bulk-write bursts (thousands of keys in one window) go to 4096+ — the
entry-volume scale test recorded drops at 4096 under a 5 000-key burst.
Monitor `system_stats().dropped_frames`; a non-zero value means frames are
being silently discarded.

**No persistence on seeds** — Seeds that restart with no persistence re-join
and receive state via anti-entropy, but there is a brief window where
joining nodes learn from a seed that has not yet converged. Give seeds
persistence (`SyncMode::Flush`) to eliminate this window:

```rust
seed_config.persistence = Some(PersistenceConfig {
    base_path:              "/data/mycelium".into(),   // {base_path}/{node_id}/kv/
    sync_mode:              SyncMode::Flush,
    snapshot_wal_threshold: 10_000,
    snapshot_interval_secs: 300,
    on_unreadable:          Default::default(),   // "refuse" (2.20.0; the struct has no Default)
});
```

---

## Reference — the Docker integration-test cluster as a developer template

*Moved from the repo README (2026-07-10).*

The overlay scenarios in `tests/overlay/` are designed as copy-paste templates:

| Scenario | Pattern demonstrated |
|---|---|
| [`s11_task_auction.py`](../../tests/overlay/scenarios/s11_task_auction.py) | Exact-once task delivery — coordinator queues work, workers race via `subscribe_log_group` |
| [`s12_leader_election.py`](../../tests/overlay/scenarios/s12_leader_election.py) | Leader election + consensus-durable config — 3 concurrent `elect_leader` calls must converge, winner writes `consistent_set` |
| [`s13_shared_reasoning_log.py`](../../tests/overlay/scenarios/s13_shared_reasoning_log.py) | Multi-writer append — 3 nodes each write observations, all verify HLC ordering and gossip convergence |

```sh
make test-overlay   # 3-node Docker cluster, runs all three scenarios (~3 min on warm cache)
```

See [`tests/overlay/README.md`](../../tests/overlay/README.md) for the full developer guide.

---
