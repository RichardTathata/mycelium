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
| Check a node before it starts | [Get and start a node](get-and-start-a-node.md#ask-before-you-start), [before go-live](before-go-live.md) | [The first hour](../develop/first-hour.md) |
| Bring a fleet up | [Get and start a node](get-and-start-a-node.md), [deployment](../operations/deployment.md) | |
| Choose first contacts, and grow | [Membership and topology](membership-and-topology.md) | [`hello_mesh`](../../examples/hello_mesh.rs) |
| Bring it up in the cloud | [On Kubernetes and in the cloud](get-and-start-a-node.md#on-kubernetes-and-in-the-cloud) | [Kubernetes](../../deploy/kubernetes/README.md), [Terraform](../../deploy/terraform/README.md) |
| Watch it | [Watching the fleet](watching-the-fleet.md), [metrics](../operations/metrics.md) | [The Ops Console](../../examples/ops_console/README.md) |
| Find out why something is missing | [Diagnosing](diagnosing.md) | [Ask any node what is wrong](../examples/diagnostics.md) |
| Write down what should exist, and check it | [Declaring a fleet](declaring-a-fleet.md) | [The units of the examples](../../examples/units/README.md) |
| Bring in a new version, and take out an old one | [Capability lifecycle](capability-lifecycle.md) | [Food-Rescue Co-op, `provisioning`](../../examples/coop/README.md) |
| Back up and restore | [Backup and restore](../operations/deployment.md#backup--restore) | |
| Run a link to another organisation | [Federation in operation](federation-in-operation.md) | [`two-domains`](../../templates/two-domains/README.md) |
| Tune and scale | [Tuning and scaling](tuning-and-scaling.md) | [Food-Rescue Co-op, `elastic_intent`](../../examples/coop/README.md) |
| Keep it from overreacting | [Stability and control](stability-and-control.md) | [`control_envelope_viz`](../../examples/control_envelope_viz.rs) |
| Upgrade | [Releases](../releases.md) | |

All runbooks are on [the operations page](../operations/README.md).
