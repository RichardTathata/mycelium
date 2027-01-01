---
theme: audit
---

# Show what a node enforces

```mermaid
flowchart LR
  accTitle: Each promise has one of five states
  accDescr: A node goes through the list of promises of the library. Each one is enforced, or the node says which setting is missing, which part was not built in, that it does not apply here, or that the node cannot see it. What it cannot see is left to you.
  L["the list<br/>of promises"] --> N(("this node,<br/>as built and set up"))
  N --> A["enforced"]
  N --> B["not configured,<br/>and which setting"]
  N --> C["not in this build,<br/>and which feature"]
  N --> D["does not apply here,<br/>and why"]
  N --> E["cannot be seen<br/>from here"]
  E --> Y["you have to show it"]
```

## What it is

The library makes a fixed list of promises, each with a name, such as `mesh.tls` or `audit.chain`. Every node can go through the list and say
of itself which of them it keeps, and why not the others. It is a statement of the program about its own settings, and not a certificate.

## Why it matters

"Is the traffic encrypted?" In Riverside three people answered yes, because it was in the plan. On one machine it was switched off, from the
time of the trial. A list that the node makes itself does not know the plan. It knows what is switched on.

## When to use it, and when not

- **Use it** to answer "what protects this node?" with the same words for every node.
- **Use it** to have a node refuse to start when something is missing.
- **Not** as proof of security as a whole. The strongest sentence in it is: what this node can check by itself is in place.

## How

### Ask

| | |
|---|---|
| before the start | `mycelium doctor node.toml --format json` |
| a running node | `curl -H "Authorization: Bearer $TOKEN" http://127.0.0.1:8300/gateway/guarantees`. The token needs `fleet:read` |
| in a program | `agent.guarantee_report()` |

The running node is the better witness. The doctor reads the file, and does not see what a program attaches in code. Each node also writes the
report into its log when it starts.

**Each node speaks only for itself.** To show something about the fleet, ask every node, and say in your report if one did not answer.

### Read the answer

| State | Say in your report |
|---|---|
| `enforced` | the node keeps this promise. What exactly it promises is in [the list](../reference/guarantee-catalogue.md) |
| `not_configured` | it does not. The missing setting is named |
| `not_in_build` | it cannot. The program was built without this part |
| `not_applicable` | there is nothing to protect here, for example no gateway. The reason is given. **This is no exception that somebody has granted** |
| `not_verifiable_here` | the node cannot know. **Show it another way** |

A promise has a number for its version, since its wording can become stricter. Put the number in your report too.

### Show what the node cannot see

These stay with you, and a report without them is not complete:

| | How to show it |
|---|---|
| `net.confinement`: programs reach nothing but their gateway | the rules of your network, and a try from inside ([confined fleet](../operations/confined-fleet.md)) |
| `clock.sync`: the clocks agree | your time service. All rights that end at a time rest on this |
| `host.os_bounded`: hosted components cannot use up the machine | the limits that your platform sets for the process |
| the three about partners: `fed.partner_posture`, `fed.non_merger`, `fed.clock_agreement` | the partner's own report, and an agreement ([federation](../operate/federation-in-operation.md)) |

[Who is responsible for what](../operations/shared-responsibility-matrix.md) has a line for each promise, and says which part is the library's,
which is yours, and which you share.

### Make it binding

Set `profile = "secure-single-domain"` in the file of the node. It then does not start until everything in the profile is `enforced`, or does
not apply. The refusal names each thing that is missing. So for a node that runs under a profile, one look at the profile answers most
questions, and [the list of what it requires](../reference/guarantee-catalogue.md) is public.

[Before you go live](../operate/before-go-live.md) goes through it step by step. The profile `dev`, or none, requires nothing.

### Ask whether a promise is true

That a setting is on does not show that the code behind it works. For this there is a second list:
[what is proven](../operations/what-is-proven.md). For each claim of the library it says which test shows it, and what was **not** shown. Cite both:
the node says that it is on, and the list says what has been tested.

## Limitations

- **Limitation:** the report is not signed, and whoever can change the program can change it
  ([the guarantee report](../features/guarantee-report.md)).
- **Limitation:** something that a program attaches after the start is not in the log entry of the start. Ask the running node
  ([the guarantee report](../features/guarantee-report.md)).
- **Limitation:** promises of your own or of a companion are checked by the code that registered them, and by nobody else
  ([the guarantee report](../features/guarantee-report.md)).

## Examples that show this

- [An operator's morning](../examples/operators-morning.md): the doctor reads a file, a strict profile refuses it, and running nodes are asked.

## Reference

- [Every promise](../reference/guarantee-catalogue.md), and [the report](../features/guarantee-report.md).
- [The doctor](../features/doctor.md), [its output as JSON](../reference/cli-json.md).
