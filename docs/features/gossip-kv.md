# Gossip KV

## What it is

Layer I: every node holds a replica of one key-value store and gossips its writes to its peers, which forward them
on. Conflicts resolve by last-writer-wins on a hybrid logical clock, so "last" means causally last, and a
periodic, chunked anti-entropy exchange repairs whatever a round missed, including for a node that joins late. A read
is local and makes no network call; the replica is eventually consistent, so a read can be stale. A write is
size-capped, a delete is a tombstone collected after a window, and the store never enforces a higher layer's rule on
what is written.

## When to use it, and when not

- **Use it when** state every node should see — advertisements, presence, configuration, application keys — can
  tolerate a brief stale read and settles by last write.
- **Not when** two writers must agree on one value: last-writer-wins keeps one of them silently;
  [consensus](consensus-electorates.md) decides instead.

## Turn it on

This feature is turned on in code: every node has it from [`GossipAgent::new`](../../src/agent/mod.rs) and `start()`.
The two-domain scaffold's [`kitchen-gw.toml`](../../templates/two-domains/nodes/kitchen-gw.toml), which CI's
two-domains job starts, sets the listening address.

- [`bind_address`](../reference/configuration.md#bind_address) and [`bind_port`](../reference/configuration.md#bind_port):
  where the node gossips.
- [`bootstrap_peers`](../reference/configuration.md#bootstrap_peers): the peers it dials first.
- [`default_ttl`](../reference/configuration.md#default_ttl): how many hops an update is forwarded, not how long an
  entry lives — an entry has no lifetime of its own.
- [`propagation_window_secs`](../reference/configuration.md#propagation_window_secs): a tombstone is collected once it
  is older than `default_ttl × propagation_window_secs × 10` seconds — about 50 minutes at the defaults — measured on
  the wall clock by the GC tick, not through the replay seam.
- [`KvHandle`](../../mycelium-core/src/kv_handle.rs), from `agent.kv()`: `set`, `get`, `delete`, `scan_prefix`,
  `subscribe` and `subscribe_prefix`; the receipt methods are [durability receipts](durability-receipts.md).
- `lww_equal_timestamp_concurrent_data_converges`, in [`mycelium-core/src/store.rs`](../../mycelium-core/src/store.rs):
  two writes with the same timestamp, applied in either order, leave the same value.

## See it work

[`fridge_board`](../../examples/README.md#the-capability-matrix), which is
[three fridges, one list](../examples/fridge-board.md): a change spreads, the later of two wins, and a node that was off
catches up. CI runs it. In the [example index](../../examples/README.md#the-capability-matrix), [`conway`](../../examples/README.md#the-capability-matrix) is a grid of nodes each reading its neighbours from its
local replica, in a browser.

## What it guarantees, and what it does not

- **Rule:** [`kv.propagation`](../reference/rule-catalogue.md#kvpropagation) — every update converges by
  last-writer-wins; a frame too large, a bad signature or a removed sender is refused, and a TLS node refuses an
  unsigned KV write frame or one in the bare pre-2.33 signature form (rule revision 2;
  [`mesh.signed_writes`](mesh-mtls.md)).
- **Rule:** [`kv.expiry`](../reference/rule-catalogue.md#kvexpiry) — no entry carries a TTL. A capability or
  requirement advertisement its writer stopped refreshing stays in the store until overwritten or tombstoned; every
  reader skips it once it is older than three refresh intervals ([`CapEntry::is_fresh`](../../src/capability.rs)) —
  resolve, watch, wiring, demand, coverage gaps, role concentration, the A2A provider resolution and card, the
  membership governor's eligibility, the gateway's resolve, demand, shard and LLM lookups, the group projection and
  agent facts (rule revision 3; until it, the A2A, governor and gateway readers did not). A node judges its **own**
  entries on staleness only — the provider preflight, the group projection, its own eligibility and its agent facts
  (revision 4) — so a clock that reads its own stamp as ahead does not cost it its own skill; a peer's entry is judged
  both ways. An own entry stamped far ahead and persisted before a clock correction therefore stays live until the
  wall clock catches up with its stamp. A
  tombstone is collected by the sweep (revision 2 replaced a function and tests the tree does not have).
- **An identical tombstone is not a change**: re-applying the delete a key already holds (anti-entropy re-sends a
  divergent bucket's tombstones) is `AlreadyCurrent` and wakes no subscriber or prefix watcher (engineering review
  ER17); an equal-stamp tombstone over live data still wins.
- **A dial that connects to itself is never a connection** (#895): on Linux a dial to a closed port on the same host
  can return a socket connected to itself. A peer writer or control lane resets it before writing a byte, so it does
  not hold the down peer's port, and counts it (`outbound_self_connects_refused` on
  [`/stats`](../operations/metrics.md#reading-stats); `gossip_outbound_self_connects_total`). **Not built:**
  keeping a down peer's port free of a legitimate connection that drew it as an ephemeral source port, or of two
  writers' cross-connect; keeping peer ports out of the ephemeral range does (#904).
- **A frame dropped on the way in is repaired by a later pull, with SWIM or without** (#927): each node pulls state on
  a resync window, `health_check_interval_secs × peer_eviction_intervals` (30 s at the defaults) — under SWIM from every
  member of its forwarding set, without SWIM from one member per window, in turn, plus a newly added member at once.
  A write a peer refused or never received — a signed write that beat its signer's identity, a frame lost in a writer's
  reconnect backoff or on a full queue — arrives about one window plus a tick **after a pull that is answered, from a
  member that holds it**; a queued pull can still be dropped or skipped by the responder's cooldown. A `kv_write_local`
  reaches only nodes that forward to its writer, and from them onward. The repaired entry arrives by anti-entropy,
  unsigned: readers of security-bearing records verify it under the owner-signed rule. When the stores agree the
  exchange is empty. Until #927 a node without SWIM pulled only at startup, on a first ping and when a peer joined its
  forwarding set, so a frame dropped between two settled peers was never repaired.
- **A prefix scan** (`scan_prefix`, `GET /gateway/kv/keys?prefix=`) returns every live key that starts with the
  prefix, byte for byte. A prefix containing a `/` reads one bucket of the store's first-segment index; one without a
  `/` (including the empty prefix) reads the whole store, so it costs O(store) — pass a `/`-terminated prefix when you
  mean a namespace (engineering review ER16).
- **Not built:** agreement between writers; authenticated anti-entropy (a state reply's entries carry no author, the
  [mesh mTLS](mesh-mtls.md) page's limit); the store enforces no ownership of a namespace — the doors do, and the
  `sys/` tripwire counts rather than refuses. An inbound entry stamped beyond the receiver's drift bound
  ([`max_clock_drift_ms`](../reference/configuration.md#max_clock_drift_ms)) is counted and still applied
  (`kv_future_stamps` on [`/stats`](../operations/metrics.md#reading-stats)): it holds its key until the
  wall clock passes its stamp, and nothing refuses it
  ([the ledger row](../operations/what-is-proven.md#far-future-stamp-holds-its-key)).
- **Evidence:** the ledger rows [a TLS node refuses unsigned KV frames](../operations/what-is-proven.md#tls-node-refuses-unsigned-kv-frames),
  [the 100-node cluster](../operations/what-is-proven.md#100-node-cluster) and the
  [hot-path costs](../operations/what-is-proven.md#hot-path-cost).

## Go deeper

- **Guide:** [share state between nodes](../develop/sharing-state.md).
- **Runbook:** [deployment § Seeds and bootstrapping](../operations/deployment.md#seeds--bootstrapping) and
  [tuning and scaling](../operate/tuning-and-scaling.md).
- **Design:** the [runtime invariants](../wiki/dev/architecture/runtime-invariants.md); the HLC's design and limits
  are the module doc of [`mycelium-core/src/hlc.rs`](../../mycelium-core/src/hlc.rs).
- **Code:** [`mycelium-core/src/store.rs`](../../mycelium-core/src/store.rs) (LWW, the tombstone sweep),
  [`mycelium-core/src/connection.rs`](../../mycelium-core/src/connection.rs) (frames and anti-entropy),
  [`mycelium-core/src/kv_handle.rs`](../../mycelium-core/src/kv_handle.rs).
