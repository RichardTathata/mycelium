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
| Keep a log that shows when it was changed | [The audit trail](the-audit-trail.md) | |
| Know what to do when it shows something | [When the log warns](when-the-log-warns.md) | |
| Know who decided, by which rule, and why | [Decisions and evidence](decisions-and-evidence.md), [all rules](../reference/rule-catalogue.md) | [Why a depot did not install something](../examples/why-not-installed.md) |
| Follow one piece of work through several nodes | [One run across nodes](one-run-across-nodes.md) | |
| Know who promised, who did it and who signed off | [Commitments](../guide/24-commitments.md) | [Six food pickups](../examples/redistribution-cn.md#step-6) |
| Know what an "ok" proves | [What an "ok" proves](what-an-ack-proves.md) | [Six food pickups](../examples/redistribution-cn.md#step-4) |
| Know how a right ended, and when the work stopped | [Endings on the record](endings-on-the-record.md) | [A right ends while work runs](../examples/authority-drain.md) |
| See the same decision again | [Play a run again](replaying-a-decision.md) | [An evening, played again](../examples/replay-a-bundle.md) |
| Compare what was declared with what is there | [Declared versus observed](declared-versus-observed.md) | |
| Say which protections are on, node by node | [What a node enforces](what-a-node-enforces.md) | |
| Send records outside, shorten the log, delete a person's data | [Keep, give away, delete](export-retention-erasure.md) | |

[What is proven](../operations/what-is-proven.md) says for each claim of this library what has been shown, where, and
what has not.
