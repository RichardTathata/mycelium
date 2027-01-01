---
theme: operate
---

# Who is in the fleet, and who talks to whom

```mermaid
flowchart LR
  accTitle: A new node finds the fleet through a first contact
  accDescr: A new node calls a first contact that it has in its configuration. The contact checks its certificate and tells it about the other nodes. Then the new node connects to some of them directly.
  N(("new node")) -->|"① calls, shows its certificate"| S(("first contact"))
  S -->|"② names the others"| N
  N -->|"③ connects to some"| A(("node"))
  N -->|"③"| B(("node"))
  A --- C(("node"))
  B --- C
```

## What it is

There is no list of members that somebody keeps. A node is in the fleet when two things are true:

1. it can reach a node that is in;
2. if the fleet uses certificates, it has one from the fleet's own authority.

Without `[tls]` only the first counts: whoever reaches the port and speaks the same version is in.

## Why it matters

A volunteer in Riverside sets up a node for a test at home and copies the configuration of the real fleet. Without
certificates, the test node is now in the real fleet, and its test data is on every node. To give it another
`cluster_name` would not help: the name is a label.

## When to use it, and when not

Read this page when you choose first contacts, when a fleet grows past about twenty nodes, or when it spans several places.

- **To keep two fleets apart,** give each its own authority or its own network, not only another name.
- **To let two organisations work together,** do not make one fleet of them. [Link them](federation-in-operation.md).

## How

### Choose first contacts

`bootstrap_peers` is a short list of addresses. A node reads it when it starts. It contacts all of them. One that answers
is enough: the node learns the others from it. Once the fleet knows itself, a first contact is a node like any other.

| Your fleet | First contacts |
|---|---|
| a test on your desk | one |
| anything you depend on | two, on different machines |
| more than about twenty nodes, or several sites | three, one in each site if you can |
| three to five fixed nodes | each names all the others |

- If all first contacts are down, no new node can join. The nodes that are in go on.
- Choose nodes that stay up. Do not choose workers that are started and stopped with the load.
- They need no more memory or disk than the others.

Start a first contact before the rest where you can. If you cannot, a node that is early tries again by itself, every few
seconds ([`reconnect_backoff_secs`](../reference/configuration.md#reconnect_backoff_secs)).

### How many connections a node keeps

Up to nine nodes, each is connected to every other. In a larger fleet, a node passes news on to only some of the others, and
a change reaches everybody in a few steps. The number grows slowly: about 14 in a fleet of 100.

What you must avoid in a large fleet is that every node is connected to every other. That happens if you set
[`gossip_fanout`](../reference/configuration.md#gossip_fanout) to a high number. A ceiling protects you from it:
[`max_active_connections`](../reference/configuration.md#max_active_connections). Set it to 12 to 20 before you reach
about fifty nodes on one Docker network. The usual Docker network slows down with the number of connections, and at some
point new ones fail without a clear error. Some connections do not count under this ceiling, such as an answer to a node
that has just called.

| Nodes | First contacts | `max_active_connections` | [`writer_channel_depth`](../reference/configuration.md#writer_channel_depth) |
|---|---|---|---|
| up to 20 | 2 | leave it | leave it (1024) |
| 21 to 100 | 2 or 3 | 12 | leave it |
| 101 to 500 | 3 | 15 to 20 | 2048 |
| more | 3 to 5 | 20 | 4096 |

These depths are for ordinary traffic. If one node writes thousands of keys at once, set `writer_channel_depth` to 4096 or
more in a fleet of any size. Then look at `dropped_frames` in [`/stats`](../operations/metrics.md#reading-stats). If it keeps rising, the queues
are too short for your traffic.

### How a dead node is noticed

Nodes check each other with small UDP messages on `bind_port`. Open that port for UDP as well as TCP. A node that does not
answer is suspected first, and declared dead after about half a minute at most. [Failure detection](../features/failure-detector.md)
says what sets that time.

Its offers run out by themselves, and a node that stops in order takes them back at once.

### When the network is cut

Both sides go on with what they have. When the line is back, they compare and repair, usually within half a minute. If both
changed the same key, the later change stays. You do not have to do anything.

What needs [an agreement](../develop/agreeing.md) goes on only on the side that has more than half of the voters, if
the voters [are fixed](../develop/agreeing.md#fix-who-may-vote). Without a fixed list, each side counts the nodes it still
sees, and both can decide.

### Say where a node is

With [`locality_path`](../reference/configuration.md#locality_path) a node says where it stands, such as
`["riverside", "north", "shed-2"]`. Callers can then [prefer somebody near](../develop/service-calls.md#prefer-somebody-near).

### Groups

A group is a name for some of the nodes. It decides who acts on [a signal](../develop/events-and-scopes.md) and who votes.

| You want to know | Ask |
|---|---|
| who is in a group | `agent.mesh().group_members(name)`, or the keys under `grp/<name>/` |
| how large each group is | `group_sizes` in `GET /gateway/fleet` |
| whether a group has the size you asked for | `governed_groups` in `GET /gateway/fleet` |

These count the entries of members. A node that crashed stays counted until its entry is removed, and a group without
members is missing from the list, not shown as 0.

### Take a node out for good

Stop it, and [remove its identity](../operations/cert-rotation.md). If you only stop it, a copy of its key can still come
back.

## Limitations

- **Limitation:** without certificates there is no check at the door
  ([mesh TLS](../features/mesh-mtls.md#what-it-guarantees-and-what-it-does-not)).
- **Limitation:** a fleet whose state is larger than one node can hold is not possible. Every node has all of it
  ([gossip KV](../features/gossip-kv.md#what-it-is)).
- **Limitation:** a first contact in a large fleet is kept reachable by three of the other nodes. If all three fail at the same
  time, it hears no signals until the next three take over
  ([what is proven: first contacts](../operations/what-is-proven.md#seed-inbound-route-residual)).
- **Limitation:** the numbers in the table above come from tests with containers on one network. Measure your own
  ([what is proven: the 100-node cluster](../operations/what-is-proven.md#100-node-cluster)).

## Examples that show this

- [Three fridges, one list](../examples/fridge-board.md#step-1): two nodes are told of a third, and all three know each
  other. Later one loses power, and the others notice.
- [Three stems install a service](../examples/first-stem-fleet.md#step-4): three nodes start with the address of one, and find
  each other.
- [`hello_mesh`](../../examples/README.md#the-capability-matrix): the smallest fleet, two nodes.

## Reference

- [Configuration](../reference/configuration.md): `bootstrap_peers`, `gossip_fanout`, `max_active_connections` and the rest.
- [Tuning](tuning-and-scaling.md): larger fleets, and two nodes that call each other all the time.
- [Failure detector](../features/failure-detector.md), [mesh TLS](../features/mesh-mtls.md),
  [governed membership](../features/governed-membership.md), [locality](../features/locality.md).
