# Who is in, who may act, what is confined

Three questions, asked in this order. A default node is made for development: it trusts its peers and encrypts
nothing. A profile turns the checks on, and a node that cannot meet its profile does not start.

```mermaid
flowchart TB
  accTitle: The checks a call passes
  accDescr: A caller is identified at the gateway, its authority is checked there and again where the work runs, and what runs is confined. Each decision is recorded.
  CALLER["caller"] -->|"who is it?"| GW{{"gateway"}}
  GW -->|"may it do this?"| P(("provider"))
  P -->|"what can it reach?"| W["confined work"]
  GW --> R[("record")]
  P --> R
```

## Where to go

| You want to | Read | See it |
|---|---|---|
| Know what an attacker could do | [Threat model](../threat-model.md) | |
| Decide which nodes are in | [Security in the library](../guide/09-security.md), [certificates](../operations/cert-rotation.md) | |
| Protect the gateway | [Secure the gateway](securing-the-gateway.md) | [Two doors](../examples/two-doors.md) |
| Know which shared records count | [Records you can trust](records-you-can-trust.md) | [A curator hands over](../examples/curator-handover.md) |
| Decide what an agent may do | [Authorising actions](../guide/20-authorising-actions.md), [mandates](../guide/21-mandates.md), [limits for an agent](guardrails.md) | [Food-Rescue Co-op, `procurement_authority`](../../examples/coop/README.md) |
| Install only code you trust | [Installing code safely](installing-code-safely.md) | [A stem fleet](../examples/first-stem-fleet.md#step-3) |
| Limit what work can reach | [What work can reach](confinement-and-egress.md) | [Who repairs what](../examples/repair-manuals.md) |
| Work with another organisation | [Federation](../guide/17-federation.md) | [Two domains](../../templates/two-domains/README.md) |

## Which profile

| Your fleet | Start from |
|---|---|
| A laptop or a demonstration | The defaults |
| One organisation, in production | [`secure-single-domain`](../features/guarantee-report.md) |
| Several organisations | [The multi-domain profile](../features/multi-domain-profile.md) |

To report a weakness, see [the security policy](../../SECURITY.md).
