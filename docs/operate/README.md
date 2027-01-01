# Run a fleet

**A fleet that grows the capabilities it lacks, under rules it can show it kept.**

Mycelium is an embedded library for agent fleets with no coordinator. Generic nodes install signed capabilities when demand goes unmet and re-heal what they declared when a provider dies. Where you configure an enforcement point, it checks authority before work runs and records what it decided; a recorded run replays.

There is no server to look after. You run your own nodes, and each node can tell you what it sees, what it enforces
and what it is missing.

```mermaid
flowchart TB
  accTitle: The work of running a fleet
  accDescr: Check a node before it starts, bring the fleet up, watch it, find out why something is missing, and change it while it runs.
  A["check: doctor"] --> B["bring up"] --> C["watch"]
  C --> D["find out why"] --> E["change"] --> C
```

## Operator journey

1. [Get a node and start it](get-and-start-a-node.md), on your own machines or [in the cloud](../operations/deployment.md).
2. Go through [the checklist before go-live](before-go-live.md).
3. [Watch the fleet](watching-the-fleet.md), and learn what is normal before you change anything.
4. [Find out why](diagnosing.md) something is wrong, and [get the state back](persistence-and-recovery.md).
5. Compare what you see with [what is proven](../operations/what-is-proven.md). For a customer's project, hand over with
   [the engagement kit](../operations/engagement-kit.md).

## Where to go

| You want to | Read | See it |
|---|---|---|
| Understand what runs, and what does not | [How a fleet runs](how-a-fleet-runs.md) | [`observed_fleet`](../../examples/observed_fleet.rs) |
| Check a node before it starts | [Get and start a node](get-and-start-a-node.md#ask-before-you-start), [before go-live](before-go-live.md) | [The first hour](../develop/first-hour.md) |
| Bring a fleet up | [Get and start a node](get-and-start-a-node.md), [deployment](../operations/deployment.md) | |
| Choose first contacts, and grow | [Membership and topology](membership-and-topology.md) | [Three fridges, one list](../examples/fridge-board.md) |
| Bring it up in the cloud | [On Kubernetes and in the cloud](get-and-start-a-node.md#on-kubernetes-and-in-the-cloud) | [Kubernetes](../../deploy/kubernetes/README.md), [Terraform](../../deploy/terraform/README.md) |
| Watch it | [Watching the fleet](watching-the-fleet.md), [metrics](../operations/metrics.md) | [An operator's morning](../examples/operators-morning.md), [the Ops Console](../../examples/ops_console/README.md) |
| Find out why something is missing | [Diagnosing](diagnosing.md) | [Ask any node what is wrong](../examples/diagnostics.md) |
| Write down what should exist, and check it | [Declaring a fleet](declaring-a-fleet.md) | [The units of the examples](../../examples/units/README.md) |
| Bring in a new version, and take out an old one | [Capability lifecycle](capability-lifecycle.md) | [Food-Rescue Co-op, `provisioning`](../../examples/coop/README.md) |
| Keep state on disk, back it up, restore it | [Persistence and recovery](persistence-and-recovery.md) | [`receipt_ladder`](../../examples/receipt_ladder.rs) |
| Run a link to another organisation | [Federation in operation](federation-in-operation.md) | [`two-domains`](../../templates/two-domains/README.md) |
| Tune and scale | [Tuning and scaling](tuning-and-scaling.md) | [Food-Rescue Co-op, `elastic_intent`](../../examples/coop/README.md) |
| Keep it from overreacting | [Stability and control](stability-and-control.md) | [`control_envelope_viz`](../../examples/control_envelope_viz.rs) |
| Upgrade | [Releases](../releases.md) | |

## Look something up

| About | Page |
|---|---|
| Every number a node gives, and the alerts | [Metrics](../operations/metrics.md) |
| Every setting, who reads it, and whether it needs a restart | [Configuration](../reference/configuration.md) |
| Every key of a unit file | [Unit files](../reference/unit-file.md) |
| Every capability, and what can go wrong | [The capability map](../capabilities.md), [the threat model](../threat-model.md) |
| What a node protects | [Ask the node](before-go-live.md#ask-the-node), [every guarantee](../reference/guarantee-catalogue.md), [every rule](../reference/rule-catalogue.md) |
| Signed components: publish, fetch, install | [Artifacts](../operations/artifacts.md) |
| Queues, boards, wikis and the other companions | [Companions](../operations/companions.md) |
| Certificates | [Identity and rotation](../operations/cert-rotation.md) |
| Tokens, rights, single sign-on | [Roles and rights](../operations/rbac.md), [single sign-on](../operations/sso.md), [HTTPS at the gateway](../operations/gateway-tls.md) |
| Agents you do not trust | [A confined fleet](../operations/confined-fleet.md) |
| Encryption on disk, and where nodes may call | [Crown jewels](../operations/crown-jewel.md) |
| The signed record, proof that a guardrail stopped an agent, and deleting personal data | [Audit](../audit/README.md), [erasure](../audit/export-retention-erasure.md#delete-a-persons-data) |
| What you do, and what the library does | [Who is responsible for what](../operations/shared-responsibility-matrix.md) |
| A first project with a customer | [Scope a pilot](../operations/customer-pilot.md), [the pilot kit](../operations/pilot-kit/README.md) |
