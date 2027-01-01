# Deploying Mycelium

**Mycelium is a library, not a platform** — there is no control plane or orchestrator to deploy — **with several deployment modes.** Embed it in a Rust application, run a gateway process for Python/TypeScript clients, or run generic `mycelium-stem` hosts from unit declarations. Each mode operates mesh nodes without an obligatory central coordinator. Choose a mode and pin its source in [installation and integration modes](../guide/installation.md), then follow the port, identity, persistence and recovery guidance below.

> Audience: **DevOps**. The developer-side "how do I embed it" is in the
> [cookbook](../guide/cookbook.md).

## Get the node

Every `v*` tag publishes `mycelium`, `mycelium-stem` and `mycelium-artifact` for Linux x86_64, Linux aarch64 and
macOS aarch64, with `SHA256SUMS`, and the image `ghcr.io/richardtathata/mycelium` (tagged by version and `latest`,
`linux/amd64` and `linux/arm64`). The download block and the feature sets are in
[installation.md § The published node](../guide/installation.md#the-published-node); the image runs as a non-root
user with `/var/lib/mycelium` as its working directory (mount persistence there) and exposes the default gossip port;
publish the gateway port your configuration sets. The image sets `GOSSIP_BIND_ADDRESS=0.0.0.0` so the gossip
listener is reachable from outside the container (loopback inside a container reaches nothing). **Environment
overrides apply after the file** (`GossipConfig::load_from_file` parses the file, then `apply_env_overrides`), so inside
the image the gossip listener binds every address **whatever the file's `bind_address` says** — pass
`-e GOSSIP_BIND_ADDRESS=…` to change it. A node is known by its address and port, and `0.0.0.0` is nobody's: **give each container `GOSSIP_ADVERTISE_ADDRESS`**, the
address the others reach it at (the machine's, where the port is published on it), or it does not start. Its certificate is issued for that address. **On any address but loopback a node starts only with `[tls]`**, in the file or
from `GOSSIP_TLS_CA_CERT_PEM`, `GOSSIP_TLS_CERT_PEM` and `GOSSIP_TLS_KEY_PEM`; `GOSSIP_ALLOW_PLAINTEXT_MESH=1` waives that
on a network that is itself the boundary. The gateway is separate: it binds loopback unless the file sets `http_addr`, and
off loopback it refuses to start without a credential (`gateway_auth_token`, or under `compliance` a
`[[gateway_named_tokens]]` or `[[gateway_scoped_tokens]]` table, or `[oidc]`) unless `gateway_allow_unauthenticated`
(2.32.0). A first run, with a file — set `MYCELIUM_RELEASE_TAG` as in
[installation § Pin the source](../guide/installation.md); v2.37.0 is the first release with an image:

```sh
docker run --rm -p 8080:8080/tcp -p 8080:8080/udp -p 8300:8300 \
  -e GOSSIP_ADVERTISE_ADDRESS=10.0.0.5 \
  -v "$PWD/node.toml:/etc/mycelium/node.toml:ro" -v mycelium-data:/var/lib/mycelium \
  "ghcr.io/richardtathata/mycelium:${MYCELIUM_RELEASE_TAG#v}" -c /etc/mycelium/node.toml   # the image tag has no v
```

where `node.toml` sets `http_port = 8300`, `http_addr = "0.0.0.0"`, a token table and `[tls]`.
Linux binaries need glibc 2.36+ and `libssl3`. From the first tag after security-operations SO3 each tarball, the
sums and the image carry a verified build-provenance attestation; check it with `gh attestation verify`
([installation § The published node](../guide/installation.md#the-published-node); [what-is-proven](what-is-proven.md#binary-provenance)).

## The minimum

```rust
let mut cfg = GossipConfig::default();
cfg.bind_address = "10.0.0.5".into();                  // the address the others reach this node at
cfg.bind_port = 7946;                                  // gossip (TCP)
cfg.bootstrap_peers = vec![NodeId::new("10.0.0.4", 7946)?];
cfg.tls = Some(tls);                                   // its certificate: beyond one machine the node needs it
let node = NodeId::new(&cfg.bind_address, cfg.bind_port)?;
let agent = Arc::new(GossipAgent::new(node, cfg));
agent.start().await?;
```

A node needs: a **gossip port** and at least one **bootstrap peer** to find the
mesh (a seed needs none). Everything else is optional.

> **Some of the fleet's capabilities will be in no image.** A unit that runs a provisioner installs
> what the declarations call for from the catalogue at runtime, and a fleet can be nothing but such
> hosts. How a deployment is declared, checked before anything runs, deployed, published to, watched
> and read back — for capabilities you deploy *and* for the ones the fleet installs — is one page:
> [capability-lifecycle.md](capability-lifecycle.md). Before deploying anything, run
> `mycelium wire-check <units-dir> --library <artifacts-dir> --schemas <schemas-dir>`: it applies the
> mesh's own match rule to the declarations and exits 1 naming what could not bind, which is cheaper
> than reading `sys/load/*/req/` after the fact. It says *would bind*, never *is bound*.

## Ports

| Config | Purpose | Default |
|---|---|---|
| `bind_port` | gossip transport (TCP, and SWIM UDP if enabled) — node-to-node | required |
| `http_port` | the embedded gateway (diagnostics, AgentFacts, `/gateway/*`) — needs a build with the `gateway` feature; without it `start()` refuses the setting by name (2.25.0) | `None` (off) |
| `http_addr` | interface the gateway binds — an IP literal; off loopback it needs a credential (below) | `127.0.0.1` |

`http_port` must differ from `bind_port`. Leave `http_port = None` for a
headless node; set it (and `http_addr = "0.0.0.0"`) to expose the gateway — **with a credential**
(`gateway_auth_token`, or under `compliance` a token table or `[oidc]`): a non-loopback `http_addr`
with none refuses to start, naming `http_addr`, unless `gateway_allow_unauthenticated = true`
(`GOSSIP_GATEWAY_ALLOW_UNAUTHENTICATED=1`) says the network in front of the port is the boundary. See
[observability.md](observability.md) for what the gateway serves.

## Seeds & bootstrapping

There is no special "master." A **seed** is just a node others list in their
`bootstrap_peers`; it has no extra role and can fail without electing a
replacement (peers re-bootstrap off any reachable member). Run 2–3 seeds for
redundancy and point everyone at all of them. Topology, sizing, and partition
recovery: [guide 13 · Cluster topology](../guide/13-cluster-topology.md).

## TLS / identity (recommended)

This snippet sets up the **development posture**: the fleet CA's private key sits in `auto_cert_dir` on every node,
so one compromised host can mint a certificate for every node, and the node warns at start unless it runs
`profile = "dev"`. For production, issue node certificates on a separate CA host (`mycelium tls issue`) and give
each node `[tls] cert_pem` + `key_pem` ([cert-rotation](cert-rotation.md), [production readiness](production-readiness.md)).

```rust
let mut tls = TlsConfig::default(); // `#[non_exhaustive]`: default() plus assignment
tls.auto_cert_dir = "/var/lib/mycelium/tls".into();
cfg.tls = Some(tls);
```

With `tls` set, the node generates an Ed25519 identity + a CA-signed cert into
`auto_cert_dir` on first start, and all gossip is mTLS. **Every node of one
fleet must have the same CA**: point development nodes at one shared `auto_cert_dir`, or copy both `ca-cert.pem` and
`ca-key.pem` before their first start. Nodes left to make their own are each a fleet of one and refuse each other
(`other_fleet`). The same key is the
node's identity for signed KV, consensus, audit, and AgentFacts. Rotation
without disruption: [cert-rotation.md](cert-rotation.md). Compliance features
(RBAC, audit, OIDC) build on this: [rbac.md](rbac.md), [audit.md](audit.md),
[sso.md](sso.md).

## Naming the cluster

Set `GOSSIP_CLUSTER_NAME` (or `GossipConfig::cluster_name`) to label the
environment — `prod-eu`, `staging`, … It is a pure operator label (no effect on
gossip, identity, or membership) that flows to `/stats`, the `/metrics` `cluster`
label, and AgentFacts, so one monitoring stack can tell environments apart. See
[observability.md](observability.md#naming-environments--monitoring-many-clusters).

## Containers / Compose

No special base image — it's your Rust binary. Expose `bind_port` (and
`http_port` if used), give each node a stable address its peers can reach, and
mount a volume for `auto_cert_dir` (so identity survives restarts) and for the
WAL/persistence path if enabled. Reference multi-node setups:
[`examples/community`](../../examples/community/) (skillrunner cluster) and the
`tests/integration/docker-compose.*.yml` files.

## Cloud / Kubernetes / bare metal

Mycelium ships **no Helm chart** and no opinionated, hardened product packaging — and that
is deliberate: a node is just a binary/container, and packaging would only track cloud churn
while every org's topology differs. It *does* ship **reference deployment scaffolding** to
copy and adapt: Kubernetes manifests —
[`deploy/kubernetes/`](../../deploy/kubernetes/) (`kubectl apply -k deploy/kubernetes`): a
seed StatefulSet + headless Service, a scalable worker StatefulSet, and a mgmt dashboard,
wired for the *topology* this section describes — **as an ephemeral demonstration**: no PVCs,
no TLS (waived by name in each manifest), no gateway auth, a demo image (its README lists exactly what it leaves out) — and
Terraform for the cluster itself —
[`deploy/terraform/`](../../deploy/terraform/) (EKS + ECR, or GKE + Artifact Registry), so
the whole path is `terraform apply` → push image → `kubectl apply -k`. Deploy it (or your
own) like any **stateful** service, minding two requirements that follow from the design:

1. **Stable network identity.** A node's `node_id` is its `host:port`; peers
   bootstrap to it by address. Each node needs an address that survives a restart
   (a static IP, a DNS name, or a Kubernetes *headless Service* + StatefulSet pod
   DNS like `node-0.gossip.svc`). Don't put gossip behind a round-robin load
   balancer — peers must reach *specific* nodes.
2. **Persistent identity + WAL.** Mount a durable volume for `auto_cert_dir` (so
   the Ed25519 identity survives restarts) and, if persistence is on, the WAL path
   (so state replays). On k8s that's a `volumeClaimTemplates` PVC per pod — **never one shared
   read-write-many volume**: a replacement pod that starts while the old one still holds
   `wal.bin.lock` is refused until the old process exits (above, *Persistence start refusals*).

**Kubernetes:** a **StatefulSet** (stable pod identity + per-pod PVC) behind a
**headless Service** (stable per-pod DNS for bootstrap) is the natural fit; set
`GOSSIP_BOOTSTRAP_PEERS` (or the demo image's `MYCELIUM_PEERS`) to a seed pod's DNS
name, `readinessProbe` → `/ready`, `livenessProbe` → `/health`, and
`GOSSIP_CLUSTER_NAME` to the environment. Scrape `/metrics` with a `ServiceMonitor`.
The manifests in [`deploy/kubernetes/`](../../deploy/kubernetes/) give you the StatefulSet,
headless Service, probes and scrape annotations — **and stop there**: they mount no volume,
gossip without TLS, and leave the gateway unauthenticated, so they are the demonstration
profile, not this section's persistent one. Start from them and add the two requirements
above plus [production-readiness.md](production-readiness.md)'s gates; and see
[`deploy/terraform/`](../../deploy/terraform/) to provision the EKS/GKE cluster they run on. **AWS/GCP/bare metal:** an instance/ECS-task
per node with a stable address (Elastic IP / internal DNS) + a durable disk (EBS /
PD) for `auto_cert_dir` + WAL; a sample systemd unit is just `ExecStart=mycelium`
with the `GOSSIP_*` env in the unit's `Environment=`. Elastic membership (add/remove
nodes) is then driven by [dynamic-scaling.md](dynamic-scaling.md) — the governors
self-heal the count; the substrate needs no orchestrator hook.

## Sizing & tuning

Most defaults auto-derive from cluster size (WS-C). For large clusters or
constrained nodes, [tuning.md](tuning.md) covers `gossip_shards`,
`writer_channel_depth`, health/anti-entropy intervals, and
`GOSSIP_MAX_ACTIVE_CONNECTIONS` (the partial-mesh cap that avoids the O(N²)
connection ceiling). These can be set live — see [dynamic-scaling.md](dynamic-scaling.md).

## Restart behaviour

A restarted node re-bootstraps, re-learns the full KV state via anti-entropy,
and re-advertises its capabilities — there is no rejoin ceremony. With a
persisted `auto_cert_dir` it keeps its identity; with persistence enabled it
replays its WAL. Capability advertisements evaporate while a node is down and
reappear on restart (see [00 · Concepts](../guide/00-concepts.md) on evaporation).

### Stopping a node

**SIGTERM and SIGINT both stop a node in order** — the `mycelium` binary, `mycelium-stem` and the demo images
(`mycelium::shutdown::ShutdownSignal`, 2.31.0; before it the stem and the demo images did not handle SIGTERM —
killed outright, or, as a container's PID 1, left running until the grace period ended in SIGKILL). So
`docker stop`, a Kubernetes pod stop and `systemctl stop` are the ordinary way to stop one. The handlers are installed before the node binds, so a stop during startup is
orderly too. A stem first stops its provisioner (withdrawing its installs) and writes its `--trace-dir`
output; then every node runs the substrate's shutdown (`GossipAgent::shutdown`, `src/agent/lifecycle.rs`):

1. tombstones this node's own advertisements — `sys/load/`, capabilities, requirements, locality — so peers
   stop routing to it rather than waiting for them to evaporate;
2. stops every background task, waiting **up to 5 s** and then aborting the rest (a `warn` line counts them);
3. stops the WAL writer last — its final snapshot, then the directory's ownership lock released — waiting
   **up to 5 s** more (`the WAL writer did not exit` if not).

**Give it the time.** Up to ~10 s of the substrate's own, plus whatever your application does around it —
Docker's default stop timeout is 10 s (`docker stop -t`), Kubernetes' `terminationGracePeriodSeconds` 30 s
(the reference manifests set 10 for the memory-only demo). A node with persistence on deserves more than the
bare minimum.

**A second SIGINT or SIGTERM exits at once**, with `128 + signal` (130, 143): the way out of a shutdown that
hangs, and **SIGKILL-equivalent** — records the WAL writer has not yet written out are lost, the final snapshot
is not taken (the next start replays what reached the file and truncates a torn tail), and a stem's trace
can be left truncated. A supervisor that re-sends the signal to hurry a stop gets that exit, not a faster orderly one
([deprecations §22](../guide/deprecations.md#22-consensus-timeout-reasons-say-who-answered-a-second-stop-signal-exits-a-lost-write-is-typed-2310)).
`mycelium -i` (interactive) installs no handler: Ctrl-C keeps its default and kills it.

### Persistence modes

`PersistenceConfig` (`base_path` · `sync_mode` · `snapshot_wal_threshold`, default 10 000 ·
`snapshot_interval_secs`, default 300) writes `{base_path}/{node_id}/kv/{wal.bin,snapshot.bin}`.
What a write acknowledgement means is the one operator decision:

| `sync_mode` | Meaning of an acked write | Cost |
|---|---|---|
| `Flush` | the write returns after the record's `fdatasync`; a stopped WAL writer or disk error is **logged at `warn`** — plain `set`/`set_async` do not surface it (their `bool` is the gossip-queue result). Consensus commits and leases *do* surface it, on the commit's receipt, and **any write can ask for a receipt** — see below. Records the node *receives* are synced too, by the writer's batch, but its connection reader does not wait for that sync before the next frame | ~1 ms/write on SSD |
| `Async` (default) | OS-buffered; the last few writes can be lost on power failure | none |
| `Os` | no explicit sync — development only; the writer treats it exactly as `Async`, so the guarantee `persist.sync_mode` reads `not_configured` and `secure-single-domain` refuses it | none |

In every mode: **consensus committed slots and leases are fsynced** (`append_sync` forces it) and
the commit's receipt says so (`LocalDurability`; gateway JSON `"local_durability"`): `on_disk`; `failed`, with
`"local_durability_error"` — committed cluster-wide but not established on this node's disk, logged at `error`,
repaired from peers by anti-entropy after a restart: treat a run of them as a disk or writer fault on that node;
`unknown`, with `"local_durability_detail"` — committed, and the log had not answered within `wal_ack_timeout_ms`; or
`not_configured`, on a node **without** persistence, which promised nothing. Only `on_disk` says the slot is on that
node's disk. A snapshot merges
the on-disk WAL tail before truncating, so it never discards a record, and the snapshot rename is
fsynced at the directory before the WAL is truncated, so a power loss cannot leave an old snapshot
beside an emptied WAL; replay is last-writer-wins over every record. **Storage assumptions:** directory
fsync honoured (ext4, XFS, btrfs — the deployment targets); on **macOS** `fsync` does not force the
drive's write cache (`F_FULLFSYNC` would), so a laptop's power-loss durability is weaker than Linux's for
every sync in the WAL, not only this one — development only. Tune `snapshot_interval_secs` / `snapshot_wal_threshold` so replay time is
bounded; the snapshot pass raises the node's opacity for its duration. Since v2.4.2
(`CHANGELOG § [2.4.2]`); the invariants are canon in `mycelium-core/src/persistence.rs`.

**A disk that does not answer holds nobody for long.** Every wait for the log is bounded by
[`wal_ack_timeout_ms`](../reference/configuration.md#wal_ack_timeout_ms) (5 s). Past it a receipt says
`local_durability: "unknown"`, a write that required the sync is refused, and a consensus acceptor does not answer; the log
keeps the records it has taken and writes them when the disk is back. Set every client's and load balancer's timeout above it and
[`gossip_room_timeout_ms`](../reference/configuration.md#gossip_room_timeout_ms) together, 7 s with the defaults, or the
answer never arrives. A snapshot of a large store does the same on a healthy
disk: [size the bound for the store](tuning.md#wal-ack-timeout-sizing). Alert on `gossip_local_write_wait_timeouts_total`.

**A failed append stops the writer** (since 2026-10-09): after a write error (`ENOSPC`, `EIO`) the WAL
writer refuses every later append — `Err` to a caller awaiting one, `local_durability: "failed"` on a
receipt, a count in the fire-and-forget path — until a snapshot truncates the torn frame the failed
write left, which it tries at once and on every snapshot after (log line `the WAL writer refuses
appends after a failed write`; recovery is logged too). It used to append behind the torn frame, which
the next restart read as corruption. A snapshot that fails is logged at `warn` with its reason and no
longer leaves the node marked self-opaque.

**What a crash leaves is cut; damage refuses the start.** Each record of `wal.bin` and `snapshot.bin` has checksums.

- **A torn tail**: writes at the end of `wal.bin` that no sync had made durable. A power loss can leave a hole among them, and whole entries behind the hole. The start
  keeps what stands before, cuts the rest before it takes a write, and says so in the log and in the audit (`journal/cut/kv/wal`): how many
  entries it kept, and how many whole ones went. If a crash left it, none of those was on disk when it was answered; a disk that damaged the last writes later looks the
  same. The peers give back those they hold.
  What is cut could hold a vote, and the node votes on: after a cut that no crash explains, take the disk for failing and the node for one that set its files aside.
- **Anything else is damage**, and the node refuses to start and names the file and the byte. A wrong at-rest key reads the same. A snapshot that meets
  damage in the log stops, and cuts nothing.
- `on_unreadable = "quarantine"` is the operator's choice to go on without the files: they are moved aside as `*.unreadable-N`, never deleted, and the
  node starts from what it could read. The peers give back what they have. The audit says what was set aside (`kv/set-aside`).
  **The node then takes part in no vote under its name, now and after every restart**: what it promised and accepted as a voter was in those files, and
  no peer can give it back. It answers no proposer, and proposes nothing: a lock, an election or an electorate's step asked of it fails at once. It serves
  everything else. `GET /stats` says so in `votes_withheld`, and a file of that name in its KV directory keeps it so. To have a voter in its place,
  retire the node and take in a new one under a new name ([electorates](../guide/04-consensus.md#discovery-is-not-an-electorate)).
  A crash after the files were moved and before the node has written its first snapshot leaves both aside, and what it had read of them is gone from its store
  too. Each start of such a node names the files that lie there.
  What else such a node has lost is what no peer had yet:
  - an event it had consumed may be delivered to it again, and a person may be asked a second time for the same approval;
  - a write it had confirmed as on its disk may be there no more;
  - a declarer that kept no award of its own can give work twice;
  - its clock goes on from the highest time it could still read in either file, `max_clock_drift_ms` ahead of the wall clock at most. Start it with a right
    clock, or what it writes next can be older than what it wrote before, and lose;
  - its own count of a fleet-wide limit (`HistoryScope::FleetTally`) is in the KV: until its peers have given that back it can admit more than the limit.

  Not lost, since each stands in a file of its own that is not moved: which members were removed and who may provide a capability, as listed keys signed it;
  the uses and answers of grants; revocations; and the log of a tuple space or a blackboard. Those two go on serving: who serves is not decided by a vote.
- **A file of another release is not damage.** A 2.x file, or one of a later release, is refused under `quarantine` too, and nothing is changed
  ([what to do](../guide/deprecations.md#303-the-kvs-log-and-snapshot-carry-checksums-and-2x-files-are-refused-300)).

The startup report resolves `persist.unreadable_refused` from `on_unreadable`. The key stands in the `[persistence]` table; at the top level it is
ignored without a word:

```toml
[persistence]
base_path = "/var/lib/mynode"
on_unreadable = "quarantine"   # default "refuse"
```

**Persistence start refusals.** Each is `InvalidField { field: "persistence" }` at `start()`, naming
the path; the node does not start in a degraded mode for any of them.

| The message says | Cause | Do |
|---|---|---|
| `the persistence directory … cannot be created` (2.24.0) | `base_path` not creatable by the node's user — a read-only mount, a missing parent, a file where the directory should be | fix the path or its permissions; before 2.24.0 the node ran **in memory** and lost every write at restart |
| `the files that cannot be read could not be set aside …` | the directory takes no change, under `quarantine` | fix the directory (permissions, a read-only mount). Nothing was written over; the node votes no more all the same |
| `cannot read …/votes-withheld`, `cannot write …/votes-withheld` | the file that says whether this node may vote cannot be read, or not be written before files are set aside | fix the directory (space, permissions). Do not delete the file: the node would vote as one that never voted |
| `… is owned by another handle or process (lock file …/wal.bin.lock); one agent per persistence directory` (2.23.0) | a second agent on the same `{base_path}/{node_id}`, or the previous process still running | stop the other owner; **do not delete the lock file** — the lock is the OS's and is released when its holder exits |
| `the startup snapshot that repairs the WAL failed …` | the snapshot that truncates a torn WAL tail could not be written | fix the directory (space, permissions); `on_unreadable = "quarantine"` starts without the repair: appends before the next good snapshot may not survive a restart, and so the node takes part in no vote any more. If the log ends torn, a later start under `refuse` can be refused again |
| `… is corrupt: …`, `… holds a corrupt record at byte …` | damage, or the wrong at-rest key | try the right key first; then the paragraph above, one node at a time |
| `… is of a release before 3.0 …`, `… is of a later release …` | the directory of another release | start on an empty data directory, or go back to that release |

**Every node refuses its files.** A power loss alone does not do this: what it leaves is cut. It means that the disks lost or changed what they had said was
written, or that every node has the wrong at-rest key. `quarantine` on all nodes at once would leave nobody to give the KV back. So:

1. Change no setting yet. Copy each node's `<base_path>/<node>/` to somewhere else.
2. Read which file each node names. A node that names only `wal.bin` has a whole snapshot, and lacks only what was written since.
3. On one such node, the one with the newest `snapshot.bin`, set `on_unreadable = "quarantine"` and start it: it has the snapshot and its log up to the damage. If no snapshot reads either, there is no good copy left on
   these disks: restore a backup on that node.
4. Look at what it holds. Then set it on the others too and start them one at a time, while that node runs. Take the setting back afterwards.
5. None of these nodes votes again under its name. Where they are the majority of a group or an electorate, nothing is decided there any more: take in new nodes
   under new names, and found a new electorate with them.

The node-local journals (`DurableEpochs`, the evidence journal, the rights ledger) follow the same two
rules in their own `open`: one owner per file — a second opener gets `WouldBlock` naming the path, so give
each its own path — and **a failed append poisons the writer**, which refuses every later append
(`the journal is poisoned by an earlier failed append …`) until the journal is reopened, i.e. until the
node restarts after the disk is fixed. The companion WALs (`mycelium-tuple-space`, `mycelium-blackboard`)
follow both rules too, recovering from the poison by a compaction rather than a restart, and refuse an
open over a corrupt record with data after it (`operations/companions.md`).

### Choosing a sync mode with the receipt contract in hand

Since v2.5.0 the sync mode is no longer the *only* lever, because a caller can ask per write what it
actually got. That changes the operator decision: you are choosing the **default** each write reports,
not the ceiling.

| A write made with | Reports | Costs you |
|---|---|---|
| `set` | a bool meaning *queued for gossip*. **`false` is ambiguous** — the local store may still have been updated | nothing |
| `set_with_receipt` | whichever rung was actually reached under this node's `sync_mode` | one receipt allocation |
| `set_requiring_sync` | `OnDisk`, or it **refuses** | an `fdatasync` per write, whatever the mode |

The middle row is where `Async` bites. Under `Async` a receipt honestly reports **`Buffered`**: the
record survives a process crash and is **lost to a power failure** until the next sync or snapshot.
That is a different claim from `OnDisk`, not a weaker one, and a caller that needs the stronger claim
has to ask.

**`set_requiring_sync` is the one place the substrate prevents rather than detects.** When durability
cannot be established it applies nothing and gossips nothing, so no reader, subscriber or peer sees
the value from that call. Read the limit precisely: it does *not* promise the value can never appear
here, because the log writes before it syncs and a later replay may restore bytes from a failed sync.

**Operator consequence.** You do not need `Flush` cluster-wide to get durable writes for the few
operations that need them. Leave the default and let those callers use `set_requiring_sync`; reach for
`Flush` when *most* writes need the guarantee and you would rather pay it once in configuration.

A timeout on any of these is `DeliveryUnknown`, never a failure. Do not page on it as an error and do
not retry an at-most-once operation on the strength of it. Full contract:
[guide 18 · Contracts & receipts](../guide/18-contracts-and-receipts.md).

## Rolling upgrades

A node speaks one version of the mesh's frames, `WIRE_VERSION` in `mycelium-core/src/framing.rs`, and refuses every other.
So whether a fleet can be upgraded a node at a time depends on the two releases:

- **The same wire version:** node by node. Replace one node's binary, restart it, and it learns the state again from its
  peers (the [restart](#restart-behaviour) path). Read its `GET /stats` before the next: `dropped_frames` steady, and it
  hears its peers. There is no cluster-wide upgrade command: rolling a fleet is your orchestrator's job.
  With an audit log (`compliance`) and no `[persistence]`, also wait until the node has the others' audit logs again, or records are lost
  ([how to tell](audit.md#two-branches)).
- **Another wire version:** stop the whole fleet and start it on the new release. The two do not talk to each other, and
  a fleet that is half upgraded is two fleets.

**From 2.x to 3.0 is of the second kind**, and a 3.0 fleet is also founded again, with a new CA and empty data directories
([upgrade note](../guide/deprecations.md#268-a-fleet-has-an-id-and-30-takes-only-a-ca-and-keys-made-for-it-300)).
If its hosts install artifacts, each publisher and reviewer also makes a new key and signs again, before the first host starts
([upgrade note](../guide/deprecations.md#282-a-catalogue-line-is-signed-by-a-key-pair-and-expires-and-an-acceptance-names-its-fleets-300)).

**Never start 2.x on a directory that 3.0 has used.** It empties the node's journals and runs on: what was revoked, which grants were used, the evidence, and
what the node remembers of the audit logs. A 2.x node takes each of them for one torn record and cuts the file to nothing; all it says is a `warn`, `journal: truncated a torn tail …`. Before the first start of 3.0,
[back up](#backup--restore) the persistence directory, the certificate directory and every journal kept elsewhere. To go back to 2.x, stop the node and put that
backup in place of the directories; do not start it on the ones 3.0 has written.

**If a node of another version is still running**, both sides refuse it and neither stores or passes on anything of the
other's. With `[tls]` the handshake fails first, since the CA is another. Without, the connection is closed at its first
frame, and the failure detector's datagrams are dropped. This node counts each in `GET /stats` `wire_version_refused`, with
the door in `wire_version_refused_by_door`, and warns at most once a minute:

```
WARN refused a peer of another wire version: the peer runs Mycelium 2.x or is not a Mycelium node; no 2.x node joins a 3.0
fleet: stop it, and start it on 3.0 with a certificate of the new CA and without its 2.x data (docs/guide/deprecations.md
§268, §276) (0 more refused since the last warning) from=10.0.0.7:7946 door="frame" received=12 spoken=13
```

`from` is the address to look at. For a frame its port is the connection's, not the peer's own; for a datagram it is the
peer's gossip port. The count climbs for as long as that node runs and is configured to reach this one.

**If the versions agree and messages still cannot be read**, `GET /stats` `wire_unreadable` rises, by door in
`wire_unreadable_by_door`, and the log names a peer at most once a minute. Compare `wire_digest` on the two nodes, on `/stats`
or in the line `Gossip agent started`: two builds with different digests mean different bytes by one version, or sign
different ones (then a signed record is refused `bad_signature` and nothing is unreadable), and need to be the same build. Equal digests leave a damaged or hand-made message. A consensus message that cannot be read raises no
counter and shows as proposals that time out: compare the digests then too. A call whose caller envelope cannot be read is
answered, `malformed`, so it is not counted here either: the gateway's client has the refusal and the provider's log the reason.

**Client-facing changes that are not wire changes** still need a plan. Since 2.14.0 a
`POST /gateway/kv` without `value_b64` answers **400 and writes nothing** (it used to store an empty
value); an HTTP client or an old SDK that relied on the silent default breaks at upgrade, not at the
wire. The list is [deprecations.md](../guide/deprecations.md) (§12 for this one). Two more of this kind:
since 2.26.0 the `/gateway/govern/*` intent routes answer **400** to a loose body (unknown field, wrong type),
and the KV doors answer **403** `protected_key` for `sys/`/`consensus/` keys; since 2.27.0 for every owned
namespace, with the log routes refusing `cn/`, `wiki/` and `reason/` streams (`protected_stream`) (§18, §19);
the read side of both followed — the raw KV reads (§99) and the log scan and subscribes (§101) — and the two
routes that take a consensus slot name refuse a component's slot, to read and to propose (`protected_slot`, §102).
Since 2.29.0 a governed group's membership moves only through `/gateway/govern/group` (§20).

**Consensus across 2.30.0.** An upgraded proposer runs a prepare phase that older acceptors ignore, so its
proposals **time out** until a quorum of each consensus group's acceptors runs 2.30.0 or later — and of the
whole cluster for cluster-scope calls (`consistent_set`, locks, leader election); older proposers
keep committing, without the guarantee ([deprecations.md](../guide/deprecations.md) §21). Upgrade every
consensus group's members within one window, expect `mycelium_consensus_timeouts_total` (a `metrics` build) from
upgraded nodes — reason `no_voters` while no acceptor answers the prepare phase, `promise_short` once some
do — until a quorum is upgraded, and **do not downgrade a node mid-slot** — an older node reads
the new acceptor record as no record and forgets its promises.
Before upgrading, grep client code for raw KV writes outside your own prefixes.

**Behaviour changes that refuse a start.** These upgrades make `start()` refuse a node that used to start
degraded — each was running without the protection it was configured for, so check before upgrading:

| From | A node now refuses to start when | It used to |
|---|---|---|
| 2.18.1 | a token table or `[oidc]` is set without `compliance`; `[tls]` / `[gateway_tls]` without `tls` | run an open gateway, or plaintext |
| 2.20.0 | persisted state is unreadable (or the at-rest key is wrong); the gateway cannot bind or load its certificate; the OIDC issuer is not on the egress list; an audit sink has no `[tls]` | start empty, or with a dead gateway behind a ready node |
| 2.23.0 | a second agent owns the persistence directory; the startup snapshot that repairs a torn WAL fails | share a WAL, or append behind a torn frame |
| 2.24.0 | the persistence directory cannot be created | run in memory and lose every write at restart |
| 2.25.0 | `http_port` or `[gateway_tls]` is set in a build without `gateway` | run no gateway while advertising its port |
| 3.0.0 | `bind_address` or a bootstrap peer is not a loopback address, there is no `[tls]` and `allow_plaintext_mesh` is unset; `/a2a` is served beyond loopback with no action evaluator; `<base_path>/<node>/` holds files and nothing of a node's; there is no `[persistence]` on a node that votes in the electorate `consensus_electorate` names, issues call mandates, decides grants or limits across the fleet | run a mesh of which anyone who reached the port was a member; run skills for anyone who reached the gateway; forget at a restart what it had promised |
| 2.32.0 | the gateway binds a non-loopback `http_addr` (`0.0.0.0`, `::`, a LAN address) with no credential model and `gateway_allow_unauthenticated` unset | serve every gateway route to anyone who could reach the port |

Each refusal names the setting; the Dev view is [error-handling.md](../guide/error-handling.md) §
*Start refusals*, the persistence ones are [above](#persistence-modes).

## Backup & restore

Persistence is a **WAL + periodic snapshot** in the node's data directory, and identity is
the Ed25519 key/cert under `auto_cert_dir`. Both are plain on-disk state — but *"plain on-disk
state"* is not *"copy it whenever"*, and an earlier version of this section said it was.

**Do not copy the directories while the node runs.** The snapshot writer merges the WAL tail into
a new snapshot, renames it into place, and *then* truncates the WAL — each step durable on its
own. A copier that reads `snapshot.bin` before the rename and `wal.bin` after the truncation gets
the **old** snapshot and an **empty** tail: every record that was in the tail is in neither file
it took. The WAL makes a *single* file consistent under a torn write; it does not make two files
consistent with each other across a compaction. (External readiness review, 2026-09-26.)

**Run the backup as the node's user, or as root:** nobody else can read what a node keeps
([which files](../guide/deprecations.md#298-what-a-node-keeps-on-disk-is-its-own-users-alone-to-read-300)).

**Supported backup, pick one:**

1. **Quiesced copy.** Stop the node (or `SIGTERM` and wait for `/health` to go away), copy the
   persistence dir and `auto_cert_dir`, start it. The node re-learns anything it missed from
   peers via anti-entropy on rejoin, so a quiesced node costs nothing but its own absence.
2. **Filesystem snapshot** covering *both* directories in one atomic point in time — LVM, ZFS,
   an EBS/PD volume snapshot of the one volume that holds both. A volume snapshot of two volumes
   is two points in time, and is the live-copy problem again.

**Back up together, or not at all.** A restore that brings back some of this state at an older
point than the rest is the failure the review named *"put the directories back"*. The set, per
node, and what an older copy of each does on its own:

| State | Where | An older copy alone… |
|---|---|---|
| KV WAL + snapshot | persistence dir `kv/` | application keys are re-learned from peers; **this node's own consensus acceptor records are re-learned into the files, not into the running acceptor** (`sys/consensus-accepted/{node}/{slot}` — the memory is loaded once at start by `prewarm_accepted`; a peer's copy arriving later waits for the next restart, and the node's first own answer overwrites it by LWW). For a member of an electorate group an older copy lets it promise below what it promised and forget what it accepted — two decided values. Restore the **latest** copy, or retire the member: [cert-rotation.md § A member that goes down](cert-rotation.md#a-member-that-goes-down-restore-it-with-its-state-or-retire-it--never-reissue-it-empty) |
| The mark `votes-withheld` | persistence dir `kv/` | a copy from before the files were set aside has no mark, so the node **votes again**, as one that remembers less than it said: do not restore one over such a node. A copy with the mark carries it along: a new member needs an **empty** directory, not a copy of this one |
| Node identity | `auto_cert_dir` | a *different* node to the mesh if the key changed; if an operator removed the old identity, its removal record still stands. **A copy older than a year holds a certificate that has ended**, and the node refuses to start: put the present certificate file back, or [renew it](cert-rotation.md#renewing-a-certificate) |
| Revocation epochs, mandate floors | the `DurableEpochs` journal (when attached) | **resurrects revoked authority** — never restore this older than the identity |
| Evidence journal | the `with_evidence_journal` path | records the consumer already has re-send under the same ids (safe); records after the copy are **gone**, and the exporter's cursor must be reset with it |
| Companion stores (tuple-space WAL, blackboard, wiki store) | each companion's own dir | [companions.md](companions.md) — each has its own replay rule |
| A private companion's outbox | its dir | sequences reissue under a stale copy unless the outbox's *generation* is bumped after the restore — the companion documents the call |

**Restore** = stop the node, put **all** of the above back from the **same** point in time, and
start it. On boot it loads the latest snapshot and replays the WAL tail on top (last-writer-wins
per key, every record), re-bootstraps, and re-learns any newer KV from peers via anti-entropy —
but its own acceptor memory is loaded from the restored files at start and not refilled from peers
until the next restart (the row above): for an electorate member, the restore is the latest copy or it
is a retirement, never a reissued identity over an empty directory.
Then verify: `/ready` answers, `/stats` shows it hearing peers, and — if an evaluator or authority
is attached — a **revoked** mandate is still refused (the check that a restore did not resurrect
authority; `examples/authority_drain` is the shape of it).

**What is tested.** The WAL/snapshot replay path has golden fixtures replayed in CI
(`tests/fixtures/persistence/`). The two backup procedures above are **not** exercised by CI — they
are a filesystem and an operator, and this page says so rather than implying a green suite covers
them.
