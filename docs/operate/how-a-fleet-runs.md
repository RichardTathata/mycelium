---
theme: operate
---

# How a fleet runs, with nobody in charge

```mermaid
flowchart TB
  accTitle: Equal nodes, and what you run around them
  accDescr: Four nodes are connected to each other and none is in charge. Two of them are written in the others' configuration as first contacts. Your platform starts and stops the processes, and your monitoring reads each node. Neither is part of Mycelium.
  subgraph FLEET["the fleet"]
    A(("node, first contact")) --- B(("node, first contact"))
    A --- C(("node"))
    B --- D(("node"))
    C --- D
  end
  P["your platform<br/>starts and stops processes"] --> FLEET
  M["your monitoring<br/>reads every node"] --> FLEET
```

## What it is

A fleet is a number of nodes that can reach each other. There is no server behind them, and no node is in charge. Each one
has the whole shared state, decides for itself, and passes on what it hears.

Mycelium is a library. It does not start processes, move them, or update them. Your platform does that: systemd, Docker,
Kubernetes, or a person.

## Why it matters

The co-op in Riverside has nodes in six buildings. When the line to one of them is cut on Friday, that building goes on
working with what it knows, and so do the other five. On Saturday the line is back and the two sides put their news
together. Nobody had to choose a new server at night.

## When to use it, and when not

- **Use it** when parts must go on working while others cannot be reached.
- **Not** when you look for something that runs your programs for you. That is an orchestrator; run the nodes on it.
- **Not** to keep data that is too large for the memory of each node. Every node holds all of it.

## How

### What you run, and what runs by itself

| You do | The fleet does |
|---|---|
| start and stop processes, and restart a dead one | notice that a node is gone, and stop using it |
| give each node an address and a certificate | tell every node about every other node |
| say what should exist, in files that the nodes read ([unit files](../reference/unit-file.md)) | install and keep what you declared, if you run hosts made for that ([stems](../features/stem.md)) |
| collect numbers and logs | give numbers and logs, one set for each node |
| choose when to upgrade | |

### First contacts

A new node needs the address of at least one node that is up: `bootstrap_peers`. It learns the rest from there. Such a first
contact, also called a seed, has no special task, and the fleet does not need it once all know each other. Name two or three.
More is on [membership and topology](membership-and-topology.md).

### What a restart does

A node that comes back contacts its first contacts again and takes over the state from them. It offers its services again.
Two things must be on a disk that stays:

- its certificate and key. Without them it is another node, or none;
- its data, if [`persistence`](../operations/deployment.md#persistence-modes) is on.

While it was away its offers ran out. Until then, callers could still choose it and wait in vain. It also stays counted as a
member of its groups while it is away.

### What you lose when everything stops

The state is in the memory of the nodes. As long as one of them runs, all that has reached it is safe. What a node
wrote just before it crashed may not have reached another. If all of them stop and none has
persistence on, it is gone.

### Give the fleet a name

Set `cluster_name`, for example to `riverside`. It appears in `/stats` and as the label `cluster` on every number, so that
you can tell two fleets apart. It does not decide who belongs to the fleet. Two nodes with different names that reach each
other are one fleet.

### Change a setting

Most settings need a restart; [the reference](../reference/configuration.md) says which. Some that matter under load can be
changed while the node runs: see [tuning and scaling](tuning-and-scaling.md).

## Limitations

- **Limitation:** there is no one place that knows the state of the fleet. Each node tells you what it sees, and two nodes can
  differ for a moment ([diagnosing](diagnosing.md)).
- **Limitation:** there is no command that upgrades or restarts a fleet. Your platform does it, node by node, or all at once
  if the two releases do not speak to each other ([upgrades](../operations/deployment.md#rolling-upgrades)).
- **Limitation:** every node holds all state, so the smallest machine sets the limit
  ([`max_store_entries`](../reference/configuration.md#max_store_entries)).
- **Limitation:** runs with many nodes are tested in one place, on one machine
  ([what is proven: the 100-node cluster](../operations/what-is-proven.md#100-node-cluster)).

## Examples that show this

- [Three stems install a service](../examples/first-stem-fleet.md#step-5): a node is stopped, and the others put things right
  with no operator.
- [`observed_fleet`](../../examples/README.md#the-capability-matrix): three equal nodes to look at from a browser.

## Reference

- [Why it is built this way](../philosophy.md), and [who can say what about a fleet](../sovereignty.md).
- [Get a node and start it](get-and-start-a-node.md).
- [Who is responsible for what](../operations/shared-responsibility-matrix.md), for an audit.
