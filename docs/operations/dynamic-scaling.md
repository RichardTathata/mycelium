# Dynamic scaling

How a Mycelium cluster grows and shrinks itself — and how to *see* it. The model
is **management = intent + local reconcile**: you publish a desired-state
*intent* (evaporating soft-state, not a command), and nodes self-elect locally to
satisfy it. There is no controller; if the operator vanishes, the cluster keeps
running on the last intent and self-heals.

> Audience: **DevOps**. The mechanism's design is in
> [00 · Concepts](../guide/00-concepts.md) (Intent, MembershipGovernor) and the
> philosophy doc.

## See it in 30 seconds

```bash
cargo run -p mycelium-coop-examples --bin elastic_intent
```

This runs the whole story locally: an operator publishes "keep `rush-pool` in
`[2, 3]` depots", five candidates self-elect into a *subset* in the band, the
**operator is then killed** and the band still holds, and finally a pool member
is killed and the governors **self-heal** the count back to the minimum. Watch
the printed member counts move. (Walkthrough:
[`examples/coop/README.md`](../../examples/coop/README.md) §03.)

## Elastic membership (groups)

A `MembershipGovernor` on each node reconciles a group's live size toward a
band. Publish the intent over the gateway:

```bash
curl -X POST http://node:8080/gateway/govern/membership \
  -H "Authorization: Bearer $GOVERN_TOKEN" -H 'Content-Type: application/json' \
  -d '{"group":"rush-pool","min":2,"max":3}'
```

- The intent gossips to every node and **evaporates five minutes after it was last
  published**. Nothing renews it by itself: POST the same body again, every minute or
  two, through any gateway (`govern:write`), from a scheduled job that does not stand
  or fall with one operator. In code, call `publish_membership_intent` again.
- **Once the band has evaporated, every node that matches the group's filter joins it,
  with no upper bound.** The group's definition does not evaporate, so the group goes on
  as an emergent one, and the governors do nothing. Where more members than `max` would
  do harm, alert on the renewal job, not only on the count. Publishing the band again
  brings the group back into it.
- Nodes **self-elect** probabilistically (idle nodes join first; busy nodes shed
  first), so the count converges without a thundering herd and without a
  coordinator picking who.
- `drain: [node, …]` cooperatively removes named nodes (they leave and stay out).
- **Bounds are convergence targets, not guarantees** — a node's sovereign veto
  wins, and an exact/guaranteed count would imply a coordinator (that's a Tier-3
  consensus escalation, not this Tier-2 governor).

> Requires the group to be governor-owned (a live intent); the emergent-join
> watcher defers to the governor — see the
> [patterns chapter](../guide/14-patterns-and-pitfalls.md) §6.

## Elastic capacity (provisioning)

Membership bounds *who is in a group*; **provisioning** bounds *how many
providers of a capability exist*. An unmet requirement is demand a provisioner
re-satisfies (scale up); a `supervise_band(filter, min, max)` policy sheds
providers over `max` (scale down). This is the autonomic loop in the
[`provisioning`](../../examples/coop/src/bin/provisioning.rs) and
[`catalog`](../../examples/coop/src/bin/catalog.rs) demos —
[operations/artifacts.md](artifacts.md).

## Budgets that are actually enforceable (allocated rights)

Everything above converges on *soft* state: a membership intent evaporates, a capability
advertisement goes stale, a provider that goes quiet disappears from discovery. That is the right
shape for an **observation**, and the wrong shape for a **right**.

> An allocation that vanished with its holder would be **issued twice**.

So when a governor must not exceed a ceiling, the ceiling is backed by a **right** in a node-local,
append-only, fsynced journal that is **never gossiped**. Only a bounded, signed head leaves the node.

Three rules an operator should know, because each shows up as a refusal:

- **Persisted before acting.** A right that did not reach disk means *nothing happened*, and the
  refusal carries the journal's own reason — including *unknown*, which is a different claim from
  failure.
- **Never reclaimed because an owner vanished from discovery.** Going quiet is not releasing. If you
  need the units back, release, expire or revoke them explicitly.
- **A rejected admission is a recorded outcome**, written *before* the refusal returns. A rejection
  nobody recorded is a silence, and a silence is indistinguishable from work nobody asked for.

Units are **resource-native** — never money. A bound expressed in money depends on a rate card the
node does not hold, at a time it cannot pin, which makes it a bound the node cannot enforce.

**Every state counts against the budget**, including `Unknown` — which is what the ledger says after
a crash mid-transition or a reconcile that timed out. It is a state, not a zero.

### Which rung of enforcement you are on

Only the top profile ties a ceiling to allocated rights. Below it a bound is self-imposed, and the
runbook for stepping up is [control-profiles.md](control-profiles.md):

| Profile | What a bound means |
|---|---|
| `legacy` | the predicate is not consulted at all |
| `observe` | holds are **recorded**, nothing is held — watch `would-hold` before stepping up |
| `enforce-local` | budgets on this node's own actuators; **not** a hard bound |
| `enforce-allocated` | ceilings backed by allocated rights |

A hard bound is hard prevention **only when backed by exclusive, durably accounted rights**. Without
those it is not a hard bound however it is labelled. Watch
`mycelium_control_decisions_total{decision,class}` ([metrics.md](metrics.md)) to see what the
envelope is actually doing before and after a step.

## Live tuning (config, not size)

The same intent transport tunes config scalars without a restart — the WS-C
tuning governor:

```bash
curl -X POST http://node:8080/gateway/govern/tuning \
  -H "Authorization: Bearer $GOVERN_TOKEN" -H 'Content-Type: application/json' \
  -d '{"params":[{"param":"writer_depth","floor":4096}]}'   # keys: inbound_fps · writer_depth · bulk_handlers
curl -s http://node:8080/gateway/govern        # this node's effective tuning snapshot, and `.control`
curl -X POST http://node:8080/gateway/govern/profile \
  -H "Authorization: Bearer $GOVERN_TOKEN" -H 'Content-Type: application/json' \
  -d '{"profile":"observe"}'   # step the control profile (§7 ladder)
```

Each node clamps its *own* scalar (local-pin beats fleet intent), so a per-node
override sticks. Full knob reference: [tuning.md](tuning.md). The control profile — which promises
the governors enforce, `legacy` → `observe` → `enforce-local` → `enforce-allocated` — is per node too;
the rollout is [control-profiles.md](control-profiles.md).

## Auth

`/gateway/govern*` is scope-gated (`govern:read` / `govern:write`,
deny-by-default) and audited (WS2). Issue a token with those scopes — see
[rbac.md](rbac.md). The public observability endpoints
([observability.md](observability.md)) stay uncredentialed.

## What "no coordinator" means here

There is no autoscaler process to run or keep alive. The intent is a row in the
gossip KV store; the governors are loops on the nodes themselves. Kill the
operator, the management API, even most of the cluster — the survivors keep
reconciling toward the last intent until it evaporates, five minutes after it was last
published; from then on the group has no upper bound. The litmus: *if
management vanishes, does the cluster keep working?* — demonstrated by killing the
operator in the `elastic_intent` demo.
