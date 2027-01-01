---
theme: operate
---

# See what the fleet is doing

```mermaid
flowchart LR
  accTitle: Each node answers for itself, and your tools put the answers together
  accDescr: Three nodes each offer their state at their own gateway. Prometheus collects the numbers from every node, and a page in your browser reads every node directly. No part of Mycelium collects for the whole fleet.
  A(("node")) -->|"/metrics"| P["Prometheus, Grafana"]
  B(("node")) -->|"/metrics"| P
  C(("node")) -->|"/metrics"| P
  A -->|"/stats, /gateway/fleet"| O["the Ops Console,<br/>in your browser"]
  B --> O
  C --> O
```

## What it is

Every node answers questions about itself and about what it sees of the others, at its own gateway. Nothing in Mycelium
collects these answers for the whole fleet. Your monitoring does that, or a page in your browser.

## Why it matters

On Monday a driver in Riverside says that the app was slow on Saturday. If nobody kept the numbers of Saturday, there is
nothing to look at. And if only one node was read, its answer may be "I see everybody", while another one was alone all day.

## When to use it, and when not

- **Use this page** to set up monitoring, and to look at a fleet that seems well.
- **When something is wrong,** go to [diagnosing](diagnosing.md).
- **When you must prove later what happened,** numbers are not enough. Use [the audit trail](../operations/audit.md).

## How

Everything here needs the gateway: set [`http_port`](../reference/configuration.md#http_port).

### Ask one node

| Address | What it says | Who may ask |
|---|---|---|
| `/health` | the process lives; with certificates and a disk, also how long the certificate lasts and whether the log can be written | anybody |
| `/ready` | the node has started | anybody |
| `/stats` | the numbers of this node | anybody |
| `/metrics` | the same and more, for Prometheus; in a build with `metrics`, as the ready-made program is | anybody |
| `/gateway/fleet` | what this node sees of the fleet: members, load, groups | needs the right `fleet:read` |
| `/gateway/diagnose` | the same as findings in words | needs the right `fleet:read` |

**The first four need no password, by design,** so that probes and collectors work without one. If others can reach the port,
put a proxy or a network rule in front of it.

`/health` answers 200 as long as the process lives, also when the certificate has ended or the disk refuses. Read its body for
those.

### Collect the numbers

Let Prometheus read `/metrics` on every node. Set [`cluster_name`](../reference/configuration.md#cluster_name) on each node;
it becomes the label `cluster` on every number, so one Prometheus can hold several fleets.
[The Grafana dashboard](../../dashboards/mycelium-grafana.json) in the repository is a start: it shows the state, the traffic
between nodes and the calls. [Every number](../operations/metrics.md) is explained in the reference.

### What to look at first

| Look at | It is well when | If not |
|---|---|---|
| `peers` in `/stats` | about the same on every node, and not 0 | [who is in the fleet](membership-and-topology.md) |
| `dropped_frames` | it stands still | the queues are short, or a node is gone: [tuning and scaling](tuning-and-scaling.md) |
| `store_entries` | it stays about the same size | some program writes new keys for ever |
| `individual_frames_dropped` | it stands still | look here first when calls time out: [each reason](../operations/metrics.md#reading-stats) |
| `local_write_wait_timeouts` | 0 | the disk does not answer in time |
| `wire_version_refused`, `wire_unreadable` | 0 | a node of another release is running |
| `mesh_handshakes_refused` | 0 | a wrong, ended or removed certificate |
| `commit_conflicts` | 0 | one question was decided twice: [what to do](diagnosing.md#two-answers-were-decided) |
| `sys_namespace_violations` | 0 | a node wrote a record that is not its own. Find out which |
| `frames_fate_unknown` | it stands still | another node may have stopped reading what this one sends |
| `task_count` | about the same | if it grows without end, restart the node and report it |

One number that is not 0 after a busy minute is no alarm. One that keeps rising is.
[Alerts for Prometheus](../operations/metrics.md#prometheus-alert-recipes) are ready to copy.

If your gateway [decides who may do what](../guide/20-authorising-actions.md), it counts its decisions
(`mycelium_ae_decisions_total`) and its refusals (`mycelium_ae_preflight_refusals_total`). Divide the second by the first, or
the alarm will ring when there is simply more work. Wake somebody for `evidence_not_recorded`: the action was allowed, and was refused
only because the decision could not be written down. That is a disk, not a policy. And `permit` together with
`mapping="unmapped"` must always be 0. If it is not, report it.

### Look at all nodes at once

The Ops Console is a page that runs in your browser and reads each node itself. Try it with three nodes:

```sh
cargo run --example observed_fleet --features metrics
python3 -m http.server 8099 --bind 127.0.0.1 --directory examples/ops_console
```

Then open `http://127.0.0.1:8099/?nodes=127.0.0.1:9061,127.0.0.1:9062,127.0.0.1:9063`.

For your own nodes, name the address of the page on every node, in
[`gateway_cors_origins`](../reference/configuration.md#gateway_cors_origins). A browser does not show the page anything from a
node that does not name it. Only reading is opened, and only for a few addresses
([which, and what they give away](../operations/rbac.md#cross-origin-reads-what-a-listed-page-can-see)). If the gateway asks
for a token, type it into the page. A gateway without one may name only pages on the same machine.

### Read the log

The programs log at the level INFO. Set `RUST_LOG` to change it, and name the usual level too:
`RUST_LOG=info,mycelium_core=debug`. What you write replaces the default, so `RUST_LOG=mycelium_core=debug` alone silences
all the rest, and a slip such as `RUST_LOG=inf` silences everything.

`Signal handler channel full; signal dropped` means that a listener is too slow. Often it is a Python or TypeScript program on
a stream. It is not told. Let it read faster, or use [a log or a mailbox](../develop/events-and-scopes.md#when-it-must-not-be-lost).

To follow a request through several nodes, send traces to your collector: [metrics and tracing](../features/metrics-and-tracing.md).

### Show the outside what a node is

With the crate `mycelium-agentfacts` a node publishes a signed description of itself, at
`/.well-known/agent-facts.json`. Anybody can read and check it. [AgentFacts](../features/agentfacts.md) says what it gives away.

## Limitations

- **Limitation:** there is no console for the whole fleet with a memory. History lives in your Prometheus
  ([the Ops Console](../features/ops-console.md#what-it-guarantees-and-what-it-does-not)).
- **Limitation:** each node tells you what it sees. Right after a change, two nodes can differ
  ([gossip KV](../features/gossip-kv.md#what-it-guarantees-and-what-it-does-not)).
- **Limitation:** the numbers in `/stats` are in memory and begin again at 0 after a restart
  ([reading `/stats`](../operations/metrics.md#reading-stats)).
- **Limitation:** a node's own numbers are not signed, and a broken node can report nonsense about itself
  ([`kv_future_stamps`](../operations/metrics.md#reading-stats) is one that any member can push up).
- **Limitation:** some browsers refuse a public page that reads a private address. Serve the page from the network of the
  nodes ([cross-origin reads](../operations/rbac.md#cross-origin-reads-what-a-listed-page-can-see)).

## Examples that show this

- [Look after a fleet with what it says about itself](../examples/operators-morning.md): a configuration, three nodes and two faults.
- [`observed_fleet`](../../examples/README.md#the-capability-matrix): three nodes for the Ops Console, as above.
- [`diagnostics`](../../examples/coop/README.md#12--diagnostics): a fleet with a fault, and how its nodes describe it.

## Reference

- [Metrics](../operations/metrics.md): every number, and [`/stats`](../operations/metrics.md#reading-stats).
- [The Ops Console](../features/ops-console.md) and [its page](../../examples/ops_console/README.md).
- [Metrics and tracing](../features/metrics-and-tracing.md).
