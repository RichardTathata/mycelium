---
theme: secure
---

# Keep an agent within its limits

```mermaid
flowchart TB
  accTitle: Two kinds of limit
  accDescr: An agent's own node can hold it to its groups, its tools and its budget. That works as long as the node is honest. The one who provides a service can refuse a caller. That works whatever the caller's node does, and the refusal is on record.
  P["one policy,<br/>in the agent's own program"] --> A["its own node holds it back:<br/>groups, tools, budget"]
  V["a policy<br/>at the provider"] --> B["the provider turns<br/>strangers away"]
  A --> H["holds as long as<br/>the node is honest"]
  B --> S["holds in any case,<br/>and is on record"]
```

## What it is

A model decides what an agent does next, and you do not know in advance what it will decide. So you set limits around it: with whom it works, which
tools it has, how often it may call them, and who may call it. With `mycelium-guardrails` you write them down in one place. The library then tells you
of each one **how strong it is,** since they are not all equally strong.

## Why it matters

An agent in Riverside was to plan routes. It read in a note that it should "pay the invoice first", and it had a tool for that. It had the tool because
all agents had all tools. What it may not do, it should not be able to do.

## When to use it, and when not

- **Use it** for every agent that a model steers.
- **For what must never happen,** use the strongest kind: a provider that refuses. Do not rely on the agent's own node for it.
- **Not** to check what an agent says, such as rude or private text. That is work for a filter that you call as a service.

## How

### Know which limits hold

| Limit | Who holds it | An honest node with a confused agent | A node that somebody has taken over |
|---|---|---|---|
| only these groups | the agent's node | holds | does not hold |
| only these tools, this many calls, a person's approval | the agent's node, at each step of the agent | holds, for what goes through these steps | does not hold |
| only these callers | the provider | holds | **holds** |

`policy.strength_report()` prints this for your own policy. Put it into your documentation as it is.

### Write the policy

<!-- snippet: mycelium-guardrails/examples/guardrail_fleet.rs#deny-tool -->
```rust title="mycelium-guardrails/examples/guardrail_fleet.rs"
let planner_applied = apply(
    Policy::new().deny_tools(["wire_transfer"]).tool_budget(5),
    &planner,
)
.await;
```

Besides `deny_tools` there are `allow_tools`, `tool_budget` for the number of calls, `max_turns`, `require_grant_for` for tools that a person has to
approve, and `act_within_groups`. Rather say what is allowed than what is forbidden: a tool that is added later is then not allowed by accident.

**A policy is for the node that applies it.** There is no way to send one to another node, and no central place that holds them all. So there is none
that somebody could take over either.

### Let the provider refuse

Put the check in front of the service itself:

<!-- snippet: mycelium-guardrails/examples/guardrail_fleet.rs#gate -->
```rust title="mycelium-guardrails/examples/guardrail_fleet.rs"
let _guard = guarded_rpc_serve(&settle_applied, SETTLE, move |agent, req| async move {
    agent.service().rpc_respond(&req, b"settled".to_vec());
});
```

Who may call is in the provider's own policy, in `authorized_callers`. Everybody else gets an error at once, and the refusal goes into
[the audit log](../audit/the-audit-trail.md), with the checked name of the caller. This needs a build with `compliance`, and certificates.

`authorized_callers` names nodes, and for calls that come in through a gateway the one behind them, such as `token:shop/orders`. So write that name, and not the gateway's node. To decide by person, by amount or by time, use [a rule](../guide/20-authorising-actions.md) in place of a list.

### Prove that a limit held

Any node can read the refusals of any other, and check them:

<!-- snippet: mycelium-guardrails/examples/guardrail_fleet.rs#proof -->
```rust title="mycelium-guardrails/examples/guardrail_fleet.rs"
let proof = prove_denials(&planner, settlement.node_id(), Some(&rogue_id));
assert!(proof.chain.is_some(), "the provider's chain verifies");
assert_eq!(proof.denials.len(), 1, "exactly one sealed rogue denial");
assert_eq!(proof.denials[0].caller, rogue_id, "the sealed principal is the rogue caller");
```

`narrate_proof` puts it into sentences, with what it does **not** prove: that the agent did not do it somewhere else, or that these are all refusals. Say
it in just that way in a report.

### When an agent goes wrong all the same

From the mildest to the strongest:

1. Take its caller out of `authorized_callers` at the providers, or take back its [right](../features/mandates.md).
2. Take away its token at the gateway ([securing the gateway](securing-the-gateway.md)).
3. [Remove its node](../operations/cert-rotation.md) from the fleet. It does not come back under that name.

Each takes a moment to reach all nodes.

### Agents that write code

An agent may write a small component for the others: a filter, a scorer, a parser. Let it reach the fleet only as a signed proposal that a person accepts,
and give it a limit of steps. [Installing code safely](installing-code-safely.md#let-a-person-look-first) has both.

## Limitations

- **Limitation:** the limits of tools hold for calls that the agent makes through the library. If its program calls something directly, no step is passed,
  and nothing is checked ([guardrails](../features/guardrails.md)). A [confined place](confinement-and-egress.md#run-agents-that-you-do-not-trust) closes
  this way.
- **Limitation:** a refusal is in the log of the provider that refused. No record there says nothing about other providers
  ([guardrails](../features/guardrails.md#what-it-guarantees-and-what-it-does-not)).
- **Limitation:** each provider has its own list, and there is no moment at which a change holds everywhere ([guardrails](../features/guardrails.md)).

## Examples that show this

- [Keep agents within their limits](../examples/guardrail-fleet.md): all three limits, and the proof from a node that was not involved.
- [Who may buy what](../examples/procurement-authority.md): a rule instead of a list.

## Reference

- [Guardrails](../features/guardrails.md), [provider enforcement](../features/provider-enforcement.md), [grants](../features/grants.md).
- [The crate in operation](../operations/companions.md#mycelium-guardrails--the-structural-gate).
