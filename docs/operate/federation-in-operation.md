---
theme: operate
---

# Run a link to another organisation

```mermaid
flowchart LR
  accTitle: A link between two fleets that stay separate
  accDescr: The Riverside fleet and the food bank's fleet are separate. Riverside's client calls the food bank's edge over HTTPS with a signed credential. The edge looks at its list of partners and grants, and passes the call to one of its own nodes. No node of one fleet becomes a member of the other.
  subgraph R["Riverside's fleet"]
    RC["client"]
  end
  subgraph F["the food bank's fleet"]
    FE["edge:<br/>who, and what?"] --> FN(("a node"))
  end
  RC -->|"HTTPS, one signed<br/>credential per call"| FE
```

## What it is

Two fleets can use each other's services without becoming one. One side opens an **edge** and says which partner may call what. The
other side has a **client** for that partner. Both are parts of your own nodes. No node joins the other fleet, no data is copied, and neither side votes with the other.

If the partner has a bad day, calls to it fail. Your own fleet does not get slower, larger or differently governed.

## Why it matters

Riverside wants to book collections at the food bank. Neither will give the other a place in its network. They agree on one thing:
Riverside may call `delivery.book`. Each can end that on its own, at any time.

## When to use it, and when not

- **Use it** between organisations, or between parts of one that must be able to part.
- **Not** between two sites of one organisation that trust each other fully. Make one fleet.
- **Not** to be found by strangers. That is [AgentFacts](../features/agentfacts.md).

## How

### Agree with the partner

Over a channel that is not the link itself, both sides exchange:

1. **The name of each domain,** letter by letter. A credential is made for one name, and the edge refuses any other.
2. **The public half of each signing key.** `mycelium init fed-keys --template two-domains` makes a program that creates them. The
   private half stays on your gateway.
3. **The address of the gateway and the fingerprint of its TLS key,** the pin.

Give test and production different names and different keys. Otherwise a credential from one is good in the other.

### Open your side

Every node of both fleets has `domain_profile = "enforced"`, which asks for certificates and for `swim_failure_detector = false`.

In your program, you say who may call what. What is not in the list is refused:

<!-- snippet: examples/federation_trust_is_not_transitive.rs#grants -->
```rust title="examples/federation_trust_is_not_transitive.rs"
let policy = DomainPolicy {
    domain: alpha.clone(),
    revision: 3,
    grants: vec![(beta.clone(), "delivery.book".into())],
};
```

The edge takes your key, the services, the grants, the partners with their public keys, and a limit for calls at the same time.
**Without this limit, a partner may send as many as it likes:**

<!-- snippet: examples/federation_trust_is_not_transitive.rs#edge -->
```rust title="examples/federation_trust_is_not_transitive.rs"
let mut metered = CallPolicy::default();
metered.max_in_flight_per_partner = 1;
let edge = std::sync::Arc::new(FederationEdge::new(
    alpha.clone(),
    keypair(1).0,
    ["delivery.book"],
    DomainPolicy { domain: alpha.clone(), revision: 3, grants: vec![] },
    TrustBundle::trusting([(beta.clone(), beta_vk), (gamma.clone(), gamma_vk)]),
    metered,
));
```

Hand it to the node with `with_a2a()` and `with_federation_edge`, before the start. Raise `revision` with every change of the grants.
The limit counts for each gateway: with three gateways, a partner can have three times as many calls running.

[Each step, with the code](../features/federation.md#standing-a-partner-up).

### Call the partner

A node with a [client for the partner](../features/federation.md#letting-local-clients-call-a-partner-the-consumer-side) gives your
programs `/gateway/federation/call`, and the SDKs `agent.federation()`. Three things to settle before:

- The partner sees **which of your callers** it was. Without tokens on your gateway, it sees `anonymous`.
- The right `federation:invoke` lets somebody act in your name. Give it to few.
- `repeatable` says that a second run does no harm. Only then is a silent gateway's call sent to another one.

### Watch the link

| On `/stats` | Look when | It means |
|---|---|---|
| `federation_wrong_destination_refused` | it rises | a partner's credential was made for another name |
| `federation_replays_refused` | it rises | the same signed call came twice. Somebody may have copied it |
| `federation_replays_undecidable` | it rises | a partner calls faster than the memory for used credentials holds |
| `federation_catalogues_refused`, at the caller | it rises | the partner's list was not signed by the key you hold |

### Understand an answer

| Answer | It means | Do |
|---|---|---|
| `Completed` | it ran | |
| `Refused` | the partner said no, with the reason | [read which](../features/federation.md#reading-a-refusal) |
| `NoCapacity` | too many calls are running at your side | wait; nothing was sent |
| `DeliveryUnknown` | no answer came | **it may have run.** Ask the partner before you repeat it |
| `OutcomeUnknown` | an answer came, but the partner does not know either | the same |

A program that uses an SDK sees two fields, `sent` and `delivery`, and a separate error for `unknown`. When `sent` is `false`, nothing
left your side. A wrong TLS pin is such a case: as long as only one gateway was tried, the partner received nothing.

The two refusals that are most often confused: `BadSignature` says that the key does not fit, and `NotPermitted` that the service was
not granted.

### Change a key

The order matters. Doing step 3 before step 2 stops the link.

1. The side that changes makes the new key and sends the public half. It still signs with the old one.
2. The partner takes the new key beside the old one, and restarts its gateways. For a signing key it also sets a **deadline**, after
   which the old one no longer counts. Put it well after step 3.
3. When **every** partner has said that it is done, the first side changes over, one gateway at a time.
4. The partners remove the old key. A TLS pin has no deadline, so until this is done the old key still opens a connection.

The details are there for [signing keys](../features/federation.md#rotation-signing-keys) and for
[TLS pins](../features/federation.md#rotating-a-tls-key-without-a-flag-day). For a key that was stolen, skip the time with both: every
partner replaces it at once.

### End it

Revoke the partner in **three** places: in the list of partners, at the edge, and at the client. Each stops something else
([revocation](../features/federation.md#revocation)). This works in memory. **Also take the partner out of your program or its
configuration,** or it is back after the next restart.

### Upgrade it

Both sides run the same major release. Agree on a time, since the link is down from the first side's upgrade to the last one's
([the steps](../features/federation.md#partners-upgrade-together)).

## Limitations

- **Limitation:** a call that somebody copied can be used once more at another of your gateways, or after a restart, until it expires
  ([one credential, one call](../features/federation.md#a-credential-is-one-call-replays)).
- **Limitation:** the limit for calls is for those at the same time, and not for how many in a minute
  ([bounding a partner](../features/federation.md#bounding-what-a-partner-can-send-you)).
- **Limitation:** trust does not pass on. Your partner's partner is a stranger to you
  ([a node between two partners](../features/federation.md#a-node-between-two-partners)).
- **Limitation:** a balancer that sends a call a second time can run it twice. Turn that off for `POST`
  ([reading a refusal from an SDK](../features/federation.md#reading-a-refusal-from-an-sdk)).
- **Limitation:** nothing tells you whether the partner runs its side well
  ([the profile](../features/multi-domain-profile.md)).

## Examples that show this

- [The index](../../examples/README.md#the-capability-matrix): `federation_trust_is_not_transitive` is the program above, with three
  domains. [A food bank and a kitchen](../examples/foodbank-federation.md) goes from the first key to the end of the link.
- [`two-domains`](../../templates/two-domains/README.md): a project with two fleets that call each other, ready to change.

## Reference

- [Federated domains](../features/federation.md): every step, every refusal, every limit.
- [`secure-multi-domain`](../features/multi-domain-profile.md): refuse to start when your side is not closed.
- [The chapter for developers](../guide/17-federation.md).
