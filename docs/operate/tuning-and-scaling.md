---
theme: operate
---

# Settings that matter when the fleet grows

```mermaid
flowchart LR
  accTitle: Look at a number, change one setting, look again
  accDescr: Read the numbers of a node. If one of them is not well, find the setting behind it, change that one on every node, and read the numbers again. Most fleets never need to.
  LOOK["read /stats"] --> Q{"one number<br/>not well?"}
  Q -->|"no"| LEAVE["leave it"]
  Q -->|"yes"| ONE["change one setting,<br/>on every node"] --> LOOK
```

## What it is

Most settings are right as they come, for up to about twenty nodes. Beyond that a few of them should grow with the fleet, and
some of those you can change while the nodes run.

## Why it matters

The fleet in Riverside grew from six nodes to eighty over a year. Nobody changed a setting. Then one Monday somebody loaded
ten thousand new keys on one node, and half of the changes were dropped on their way and only arrived with the next repair.

## When to use it, and when not

- **Use it** before you pass fifty nodes, when you write thousands of keys at once, or when a number in
  [what to look at first](watching-the-fleet.md#what-to-look-at-first) is not well.
- **Not** to make a small fleet faster. Measure first.
- **If a service is short of hands,** you need more providers, not other settings:
  [a fleet that grows](../develop/a-fleet-that-grows.md).

## How

### Start from your size

| Nodes | What to set |
|---|---|
| up to 20 | nothing |
| 20 to 100 | `max_active_connections = 12`, `default_ttl = 7` |
| 100 to 1000 | the file below |

<!-- snippet: tests/fixtures/pages/hundreds-of-nodes.toml#hundreds -->
```toml title="tests/fixtures/pages/hundreds-of-nodes.toml"
# For 100 to 1000 nodes. The same values on every node.
health_check_interval_secs = 30
reconnect_backoff_secs     = 10
propagation_window_secs    = 180
default_ttl                = 10
max_active_connections     = 20
writer_channel_depth       = 4096
gossip_channel_capacity    = 4096
max_seen_entries           = 1000000
```

`GossipConfig::auto()` works out some of these from the number of first contacts that a node knows. It works for each node
alone, so nodes with lists of different length can come to different results. In a large fleet write `default_ttl` down.

### Keep these rules

A node writes a warning for the first two and starts all the same. Nothing checks the others.

| Rule | If you break it |
|---|---|
| `reconnect_backoff_secs` is at least 3 less than `health_check_interval_secs` | a node that comes back catches up late |
| `propagation_window_secs` is at least `health_check_interval_secs` × `peer_eviction_intervals` | deleted values can come back |
| `default_ttl` is the same on every node, and 2 to the power of it is at least the number of nodes | news does not reach the far side; each node passes on with its own limit, so the smallest one counts |
| `health_check_interval_secs` × `peer_eviction_intervals` is longer than your machines need to restart, 30 seconds as they come | a machine that restarts slowly is treated as a new one. It matters with `swim_failure_detector` off |
| `swim_failure_detector` is the same on every node | nodes that have it on declare those that have it off dead |
| time limits of clients are longer than `wal_ack_timeout_ms` and `gossip_room_timeout_ms` together, 7 seconds as they come | the client gives up before the answer |

### Find the setting behind a number

| You see | Change |
|---|---|
| `dropped_frames` rises after many writes | `writer_channel_depth` up, to 4096. If the log says `Gossip shard N full`, `gossip_channel_capacity` too |
| `dead_shards` above 0 | no setting: restart the node |
| `peers` is well below the number of nodes, for long | first look for blocked UDP, a wrong address or a certificate. With more than about 150 nodes: `swim_probe_interval_ms` down to 400 and `swim_gossip_updates` up to 15 |
| nodes are declared dead and come back, on a bad network | `swim_suspicion_timeout_ms` up to 8000 |
| one node floods the others | `max_inbound_frames_per_sec` to a limit |
| large calls end in `Timeout`, and the provider's log says `bulk_serve: handler concurrency limit reached` | `max_concurrent_bulk_handlers` up, on the provider |
| `individual_flood_fallbacks` rises for the same two nodes | no setting: in your program, keep a connection between them with [`connect_peer`](../features/service-calls.md#two-nodes-that-call-each-other-all-the-time) |
| `electorate_route_floods` rises | no setting: a voter cannot reach the node that proposes ([what to check](../features/consensus-electorates.md#electorate-routes)) |

<a id="wal-ack-timeout-sizing"></a>`local_write_wait_timeouts` above 0 has one more cause than a slow disk. While a node writes
a full copy of its state to disk, other writes wait. So
[`wal_ack_timeout_ms`](../reference/configuration.md#wal_ack_timeout_ms) must be longer than that takes: the size of
`snapshot.bin` divided by the speed of the disk, and twice that if others use the disk.

| State on disk | At 125 MB/s | At 500 MB/s |
|---|---|---|
| 100 MB | 0.8 s | 0.2 s |
| 600 MB | 4.8 s, about what the setting allows | 1.2 s |
| 2 GB | 16 s | 4 s |

### Change it while the node runs

Five settings need no restart:

<!-- snippet: tests/operate_pages.rs#live-tuning -->
```rust title="tests/operate_pages.rs"
agent.set_writer_channel_depth(4096);                  // for connections made from now on
agent.set_max_inbound_frames_per_sec(500);             // from each peer; 0 is no limit
agent.set_health_check_interval_secs(30)?;             // refused above 3600, and then nothing changes
agent.set_reconnect_backoff_secs(10)?;                 // refused above 300
```

The fifth is `set_max_concurrent_bulk_handlers`. A value you set like this stays until the node restarts, and wishes for the
whole fleet no longer change it on this node.

For the whole fleet, publish a wish at any one gateway: `POST /gateway/govern/tuning` with
`{"params":[{"param":"writer_depth","floor":4096}]}`. Each node takes it for itself, if it runs the governor
(`start_governor_reconciler()`) and has no value of its own. The wish ends five minutes after you last sent it
([all routes](../features/intents.md#the-routes-of-an-operator)).

### Grow and shrink the number of providers

- A group: ask for a size with `POST /gateway/govern/membership` and `{"group":"rush-pool","min":2,"max":3}`. Nodes join and
  leave by themselves until it fits. Repeat the wish within five minutes, for as long as you mean it
  ([how it works](../develop/a-fleet-that-grows.md#keep-a-group-at-a-size)). `drain` takes nodes out by name.
- A service on stems: change `min_providers` and `max_providers` [in the unit files](../reference/unit-file.md#presence).
- More machines: start them with the same first contacts. Nothing else is needed. Starting machines is the work of your
  platform; Mycelium has no part that does it.

### When UDP is blocked

Nodes check each other over UDP. If your network does not let it through, set `swim_failure_detector = false` on **every**
node. They then use their normal connections for it, which is slower and costs more connections. Do not change it node by
node: stop the fleet, change it, start the fleet.

## Limitations

- **Limitation:** these values come from fleets of up to 100 nodes in containers on one network. What is written for more is
  calculated, not measured ([what is proven: performance under load](../operations/what-is-proven.md#performance-under-load)).
- **Limitation:** a wish is not a command. A node can keep its own value, and nothing tells you which nodes followed. Read
  `GET /gateway/govern` on each ([intents](../features/intents.md#what-it-guarantees-and-what-it-does-not)).
- **Limitation:** searching a prefix gets slower as it holds more keys
  ([what is proven: hot-path costs](../operations/what-is-proven.md#hot-path-cost)).

## Examples that show this

- [`elastic_intent`](../../examples/README.md#the-capability-matrix): ask for two or three helpers, take the operator away,
  stop a helper, and see the number come back. Run `cargo run -p mycelium-coop-examples --bin elastic_intent`.

## Reference

- [Configuration](../reference/configuration.md): every setting, its limits and its variable.
- [Intents](../features/intents.md), [failure detector](../features/failure-detector.md),
  [governed membership](../features/governed-membership.md).
