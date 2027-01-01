# Run a fleet

There is no server to look after. You run your own nodes, and each node can tell you what it sees, what it enforces
and what it is missing.

```mermaid
flowchart TB
  accTitle: The work of running a fleet
  accDescr: Check a node before it starts, bring the fleet up, watch it, find out why something is missing, and change it while it runs.
  A["check: doctor"] --> B["bring up"] --> C["watch"]
  C --> D["find out why"] --> E["change"] --> C
```

## Where to go

| You want to | Read | See it |
|---|---|---|
| Understand what runs, and what does not | [How a fleet runs](how-a-fleet-runs.md) | [`observed_fleet`](../../examples/observed_fleet.rs) |
| Check a node before it starts | [Get and start a node](get-and-start-a-node.md#ask-before-you-start), [before go-live](../operations/production-readiness.md) | [The first hour](../guide/tutorials/07-the-first-hour.md) |
| Bring a fleet up | [Get and start a node](get-and-start-a-node.md), [deployment](../operations/deployment.md) |
| Choose first contacts, and grow | [Membership and topology](membership-and-topology.md) | [`hello_mesh`](../../examples/hello_mesh.rs) |
| Bring it up in the cloud | [On Kubernetes and in the cloud](get-and-start-a-node.md#on-kubernetes-and-in-the-cloud) | [Kubernetes](../../deploy/kubernetes/README.md), [Terraform](../../deploy/terraform/README.md) |
| Watch it | [Observability](watching-the-fleet.md), [metrics](../operations/metrics.md) | [The Ops Console](../../examples/ops_console/README.md) |
| Find out why something is missing | [Diagnostics](../operations/diagnostics.md) | [Food-Rescue Co-op, `diagnostics`](../../examples/coop/README.md) |
| Keep a capability available | [Capability lifecycle](../operations/capability-lifecycle.md) | [A stem fleet](../examples/first-stem-fleet.md#step-6) |
| Back up and restore | [Backup and restore](../operations/deployment.md#backup--restore) | |
| Tune and scale | [Tuning](../operations/tuning.md), [scaling](../operations/dynamic-scaling.md) | |
| Upgrade | [Releases](../releases.md) | |

All runbooks are on [the operations page](../operations/README.md).
