# Show, prove and replay

A fleet can keep a record of what it decided and why. This section says what those records show, what they do not,
and how to check them without trusting the node that wrote them.

```mermaid
flowchart TB
  accTitle: From a decision to a proof
  accDescr: A decision is recorded, sealed into a signed chain, exported, and checked or replayed by somebody else.
  D["decision"] --> S["sealed in a chain"] --> X["exported"]
  X --> V["checked by somebody else"]
  X --> R["replayed"]
```

## Where to go

| You want to | Read | See it |
|---|---|---|
| Keep a trail that shows when it was changed | [The audit trail](../operations/audit.md) | |
| Know who decided, and by which rule | [The decision trace](../features/rule-catalogue-and-decision-trace.md), [all rules](../reference/rule-catalogue.md) | [A stem fleet](../examples/first-stem-fleet.md#step-2) |
| Know who promised, who did it and who signed off | [Commitments](../guide/24-commitments.md) | [Six food pickups](../examples/redistribution-cn.md#step-6) |
| Know what "done" means | [Contracts and receipts](../guide/18-contracts-and-receipts.md) | [Six food pickups](../examples/redistribution-cn.md#step-4) |
| Replay a run | [Replay and simulation](../guide/19-replay-and-simulation.md) | [Replay a decision](../guide/tutorials/05-replay-a-decision.md) |
| Compare what was declared with what was seen | [Declared versus observed](../guide/tutorials/06-declared-versus-observed.md) | |
| Erase a person's data | [Erasure](../operations/data-erasure.md) | |

[What is proven](../operations/what-is-proven.md) says for each claim of this library what has been shown, where, and
what has not.
