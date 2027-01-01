---
theme: develop
---

# Call a service by what it does

```mermaid
sequenceDiagram
  accTitle: A node finds a provider in its own copy and calls it
  accDescr: The north garden offers garden weigh, and the offer spreads to the kitchen by gossip. The kitchen looks in its own copy, finds the north garden, calls it and gets an answer. If no answer comes in time, the kitchen does not know whether the work was done.
  participant G as north garden
  participant K as kitchen
  G->>K: offer garden/weigh (gossip)
  K->>K: resolve: who offers it?
  K->>G: call
  G->>K: answer
  Note over K: No answer in time means<br/>"I do not know", not "no"
```

## What it is

A node says what it can do, as a name in two parts: `garden/weigh`. This is a
[capability](../guide/00-concepts.md#capability). The offer spreads like all [shared state](sharing-state.md), so every
node can look up who offers something without asking anybody. Then it calls that node directly and waits for the answer.

The offer and the call are two things. The offer says who can do it. The call goes to a kind, a name that caller and
provider have agreed on, such as `garden.weigh`.

## Why it matters

The kitchen in Riverside needs something weighed. It could keep the address of the scales in a file; then somebody has to
change that file each time the scales move. Here the kitchen asks for "something that can weigh", and gets whoever offers
it today.

## When to use it, and when not

- **Use it** when you need an answer and can wait for it.
- **Not** when the other side may be away and the request must wait for it. Use
  [a mailbox](events-and-scopes.md#when-it-must-not-be-lost).
- **Not** for one fixed node that everybody knows, such as the first contact of a new node. Write down its address.
- **Not** when something must happen exactly once, unless the provider recognises a repeat. See
  [what an answer proves](../guide/18-contracts-and-receipts.md).

## How

### Offer and serve

<!-- snippet: tests/develop_pages.rs#serve -->
```rust title="tests/develop_pages.rs"
// Listen before you offer, so that the first caller finds somebody at home.
let mut requests = agent.service().rpc_rx("garden.weigh");
let service = agent.service();
tokio::spawn(async move {
    while let Some(request) = requests.recv().await {
        let crates: u32 = std::str::from_utf8(&request.payload()).ok().and_then(|s| s.parse().ok()).unwrap_or(0);
        service.rpc_respond(&request, format!("{} kg", crates * 12));
    }
});

// The offer. Keep the handle: when it is dropped, the offer is taken back.
let _offer = agent.capabilities().advertise_capability(
    Capability::new("garden", "weigh").with("max_kg", CapValue::Integer(200)),
    Duration::from_secs(30),
);
```

The last argument of `advertise_capability` is how often the offer is renewed. A reader ignores an offer that is older
than three times that. So when a provider crashes, it disappears from view after at most 90 seconds here. A node that
stops in order takes its offers back at once. For helpers that come and go quickly, renew every 5 to 10 seconds.

An offer with a stamp too far in the future is ignored in the same way, so a node whose clock is wrong is not found.

An offer made through [the HTTP gateway](../features/http-gateway.md) is renewed by the node, also after your own program
has crashed. Give it a lease with `lease_secs` and renew that, so that the offer ends with your program
([other languages](sdks-and-frameworks.md)).

### Find and call

<!-- snippet: tests/develop_pages.rs#find-and-call -->
```rust title="tests/develop_pages.rs"
// Who can weigh at least 100 kg? The answer comes from this node's own copy of the offers.
let heavy = CapFilter::new("garden", "weigh").with("max_kg", CapConstraint::Gte(CapValue::Integer(100)));
let (provider, _offer_seen) = agent.capabilities().resolve(&heavy).into_iter().next().ok_or("nobody offers it")?;

let answer = agent.service().rpc_call(provider, "garden.weigh", "6", Duration::from_secs(5)).await;
match answer {
    Ok(weight) => assert_eq!(&weight[..], b"72 kg"),
    Err(RpcError::NotSent) => return Err("nothing left this node, so nothing ran: try again".into()),
    Err(e) => return Err(format!("it may have run, or not: {e:?}").into()),
}
```

A filter may ask for values: equal, not equal, more, less. The type matters. If the offer has a
`Float` and you ask with an `Integer`, the offer does not match, whatever the question, even "not equal". It
may also name [a schema version](logs-and-schemas.md#say-which-version-a-service-speaks), an order of preference, or, with
`max_age`, a stricter limit for the age of an offer.

`watch_capabilities` tells you when a provider comes or goes.

### Read how it ended

| You get | What it means | What to do |
|---|---|---|
| an answer | the provider answered. A refusal is an answer as well: read it | |
| `NotSent` | nothing left this node, so nothing ran | try again |
| `Timeout` | nobody knows. It may have run | try again only if a repeat does no harm |
| `CalleeRestarted` | nobody knows, and you hear it sooner. The provider has started again since; before that, it may have run the call | the same |
| `ContextTooLarge` | the call carried [a mandate](../guide/21-mandates.md) and became too large. Nothing was sent | send less |

### Ask many at once

<!-- snippet: tests/develop_pages.rs#ask-many -->
```rust title="tests/develop_pages.rs"
let everyone = agent.capabilities().resolve(&filter).into_iter().map(|(id, _)| id).collect();
let answers = agent.service().scatter_gather(everyone, "garden.weigh", "2", Duration::from_secs(5), 1).await?;
assert_eq!(&answers[0].payload[..], b"24 kg");   // and answers[0].node_id says who sent it
```

The last argument is how many answers you need. The call returns as soon as it has them and gives up the rest. Providers
that were not waited for may still do the work. A refusal counts as an answer here too.

### Always send one key to one provider

`emit_sharded` picks one provider for a key, the same one each time and on each node that sees the same providers. Use it
when a provider keeps something in memory for a customer. It sends a signal and gets no answer; `shard_for` only tells you
the provider, and you can call it. When providers come or go, some keys move.

### Prefer somebody near

Tell each node where it is, from large to small, with
[`locality_path`](../reference/configuration.md#locality_path): `["riverside", "north", "shed-2"]`.
`resolve_with_locality` then puts the providers that share most of that path with you first. With
`LocalityPreference::Strict(n)` it returns only those that share at least `n` parts, which may be none. Plain `resolve`
does not look at the path.

### Send something large

A call travels inside one message. For a large payload use `bulk_call`, and `bulk_serve` on the other side: the caller
keeps the data and sends only a short note that says where it is. The provider fetches it over HTTP. The caller needs an
[`http_port`](../reference/configuration.md#http_port). The limit is
[`max_bulk_payload_bytes`](../reference/configuration.md#max_bulk_payload_bytes), 64 MiB unless you change it.

## Limitations

- **Limitation:** an offer is a claim. Nothing checks that the node can do it, or that it may
  ([capability discovery](../features/capability-discovery.md#what-it-guarantees-and-what-it-does-not)). What a caller may
  do is decided [where the work runs](../features/provider-enforcement.md), if you turn that on.
- **Limitation:** a provider that has crashed can still be found for up to three renewals
  ([capability discovery](../features/capability-discovery.md#what-it-guarantees-and-what-it-does-not)).
- **Limitation:** `resolve` does not leave out a busy provider. Look at
  [its mark](events-and-scopes.md#leave-a-busy-node-alone) yourself
  ([opacity](../features/opacity.md#what-it-guarantees-and-what-it-does-not)).
- **Limitation:** a request can be lost on its way, and then ends as `Timeout`. The library does not send it again
  ([what is proven: requests](../operations/what-is-proven.md#rpc-request-not-dropped)).
- **Limitation:** a provider that refuses to fetch a large payload sends no reason. You get `Timeout`
  ([service calls](../features/service-calls.md#otherwise)).

## Examples that show this

- [Ask one library or all of them, and know when you do not know](../examples/seed-exchange-calls.md): one call, many at once, a large
  payload, the nearest first, and a provider that stops in the middle.
- [Three stems install a service](../examples/first-stem-fleet.md#step-4): a node finds a provider by name, calls it, and
  checks the answer.
- [`hello_capability`](../../examples/hello_capability.rs): two nodes. One offers `math/double`; the other finds it
  without knowing any address of it, and calls it. Run `cargo run --example hello_capability`.

## Reference

- [Service calls](../features/service-calls.md), [capability discovery](../features/capability-discovery.md) and
  [locality](../features/locality.md): the features, their settings and their HTTP routes.
- [`ServiceHandle`](../../src/agent/service_handle.rs) and
  [`CapabilitiesHandle`](../../src/agent/capability_handle.rs): every call.
- The rule [`cap.match`](../reference/rule-catalogue.md#capmatch): when a filter matches an offer.
