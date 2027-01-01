---
source: examples/foodbank_federation.rs
scene: docs/examples/scenes/foodbank-federation.scene.jsonl
chapter: 7
spine: 9
themes: [secure, operate]
capabilities: [SE15, SE16]
patterns: [P23]
ci: "✓"
---

# A food bank and a kitchen, each in its own house

## In brief

In Riverside the Food Bank books deliveries, and the Community Kitchen needs them. One way is to put the kitchen's machines
into the bank's fleet. Then the kitchen sees all that the bank's nodes say to each other, and both have to trust all of it.
Here each keeps its own fleet. The bank opens one service to the kitchen at its gateway, and nothing else crosses.

In this example you will:

- open one of two services to one partner;
- book a delivery over HTTPS, and see who the office is told has asked;
- knock as a friend of the partner, and meet somebody else at the partner's address;
- end the link.

<div class="flow-player" id="link-flow"
     data-flow-renderer="generic"
     data-flow-scene="examples/scenes/foodbank-federation.scene.jsonl"
     data-flow-label="The kitchen books at the food bank">
<p>On the documentation site, an animated diagram plays here. The diagram below shows the same steps.</p>
</div>

```mermaid
flowchart LR
  accTitle: Two organisations, one service between them
  accDescr: The food bank shows the kitchen the one service it may use, and books a delivery for it. A friend of the kitchen is a stranger to the bank. Another gateway at the bank's address is asked nothing. When the bank ends the link, the next call is refused.
  subgraph c_db["the food bank's fleet"]
    c_g{{"bank's gateway"}}
    c_b(("bank's office"))
  end
  c_k["kitchen"]
  c_c["garden club"]
  c_o{{"somebody else"}}
  c_k -->|"① shown: call"| c_g
  c_g -->|"① shown: answer"| c_k
  c_k -->|"② booked: call"| c_g
  c_g -->|"② booked: call"| c_b
  c_b -->|"② booked: answer"| c_g
  c_g -->|"② booked: answer"| c_k
  c_c --x|"③ a stranger (refused: UnknownDomain)"| c_g
  c_k --x|"④ not them (refused: PinMismatch)"| c_o
  c_k --x|"⑤ the end (refused: UnknownDomain)"| c_g
```

## Run it

You need the repository and a Rust toolchain. From the repository root:

```bash
cargo run --example foodbank_federation --features tls,a2a
```

**You should see**:

<!-- output: examples::foodbank_federation -->
```text
shown      the kitchen sees ["delivery/book"], and is not told that there is a stock list too
booked     the bank's office answers: booked for federation:kitchen.example/dana
a stranger the garden club is refused: …
not them   another gateway answers, and its key is not the one written down: the kitchen asks it nothing
the end    the bank takes the kitchen off its list: …

foodbank_federation: PASS
```

## What this run shows, and what it does not

**What it asserts.** The program stops with an error unless: the kitchen is shown `delivery/book` and nothing else; the office
is told that `federation:kitchen.example/dana` asks; the garden club is refused; the client turns away from another gateway
because of its key; and after the link has ended, no second booking reaches the office.

**What is a stand-in.** Both organisations run in one process, on loopback, and the kitchen is only a client here. In life it
would call through a gateway of its own. The three signing keys are made from fixed numbers that anybody can read.

**What was in force.** HTTPS with a pinned key, a signature on every call, and the bank's two lists: whom it knows, and what
each may use. The build needs the features `tls` and `a2a`.

**What it does not exercise.**

- **Limitation:** how the keys get from one operator to the other. They must come by a way that both trust. Whoever can change
  them on the way can take the partner's place ([federation](../features/federation.md)).
- **Limitation:** a line that fails while a booking is under way. The caller is then told that the outcome is not known
  ([federation in operation](../operate/federation-in-operation.md)).
- **Limitation:** a call that somebody copied. Until it expires, it can be used once more at another gateway of the bank, or
  after a restart ([federation in operation](../operate/federation-in-operation.md#limitations)).
- **Limitation:** many calls at once. `CallPolicy::default()` sets no limit on a partner's calls at the same time; set
  `max_in_flight_per_partner` ([federation in operation](../operate/federation-in-operation.md)).
- **Limitation:** two fleets on a real network. A test with two meshes in Docker cuts the link between them and checks that
  they never merge ([what is proven](../operations/what-is-proven.md)).

## Walkthrough

### ① The kitchen is shown one service

<a class="flow-step" id="step-1" href="#link-flow" data-flow-step="1">▶ Show this step</a>

The bank says what it offers, to whom, and by which key it knows them:

<!-- snippet: examples/foodbank_federation.rs#edge -->
```rust title="examples/foodbank_federation.rs"
let edge = Arc::new(FederationEdge::new(
    bank.clone(),
    bank_key.clone(),
    ["delivery/book", "stock/list"], // what it offers to partners at all
    DomainPolicy { domain: bank.clone(), revision: 1, grants: vec![(kitchen.clone(), "delivery/book".into())] }, // to whom
    TrustBundle::trusting([(kitchen.clone(), kitchen_key.verifying_key().to_bytes())]), // and by which key it knows them
    CallPolicy::default(),
));
```

1. The first list is all that partners can ever be given.
2. `grants` gives the kitchen one of the two. The other is left out of what the kitchen is shown, not shown as forbidden.
3. `TrustBundle` is the bank's own list of keys. No partner can add to it.

The kitchen needs the bank's address and two keys of the bank:

<!-- snippet: examples/foodbank_federation.rs#client -->
```rust title="examples/foodbank_federation.rs"
// Two things the food bank's operator handed over, by a way of its own: the public half of its signing key, and the
// fingerprint of the key its gateway shows on HTTPS.
let mut trusts = TrustBundle::trusting([(bank.clone(), bank_key.verifying_key().to_bytes())]);
assert!(trusts.pin_tls(&bank, pin(&bank_node)));
let partner = trusts.partners[0].clone();
let link = |who: &DomainId, principal: &str, key: &SigningKey, url: &str| {
    let gateway = vec![GatewayEndpoint { id: "gate-1".into(), base_url: url.into() }];
    FederationClient::new(who.clone(), principal, key.clone(), partner.clone(), gateway, 2, Duration::from_secs(30)).expect("a usable partner")
};
let to_the_bank = link(&kitchen, "dana", &kitchen_key, &bank_url);
```

### ② A delivery is booked

<a class="flow-step" id="step-2" href="#link-flow" data-flow-step="2">▶ Show this step</a>

<!-- snippet: examples/foodbank_federation.rs#call -->
```rust title="examples/foodbank_federation.rs"
let mut answer = to_the_bank.call("delivery/book", "six crates, Friday", Repeatability::AtMostOnce).await;
```

The client signs a credential for this one call. It names the kitchen, the bank, the service and a digest of the request. If
somebody passes it on to another organisation, or changes a word of the request, it is refused there.

`AtMostOnce` says that a booking must not be made twice. If the line fails, the client then does not try another gateway.

<!-- snippet: examples/foodbank_federation.rs#serve -->
```rust title="examples/foodbank_federation.rs"
let booked = Arc::new(AtomicUsize::new(0));
let _offer = bank_node.capabilities().advertise_capability(Capability::new("delivery", "book"), Duration::from_secs(30));
let mut requests = bank_node.service().rpc_rx("skill.invoke");
let (office, count) = (Arc::clone(&bank_node), Arc::clone(&booked));
tokio::spawn(async move {
    while let Some(request) = requests.recv().await {
        let who = office.request_principal(&request).map_or_else(|e| format!("refused: {e}"), |p| p.name());
        count.fetch_add(1, Ordering::SeqCst);
        office.service().rpc_respond(&request, format!("booked for {who}").into_bytes());
    }
});
```

`request_principal` tells the office who asks: the partner, and the person the partner names.

### ③ A friend of a partner is a stranger

<a class="flow-step" id="step-3" href="#link-flow" data-flow-step="3">▶ Show this step</a>

<!-- snippet: examples/foodbank_federation.rs#stranger -->
```rust title="examples/foodbank_federation.rs"
// The garden club is a friend of the kitchen. It has the bank's address, and signs honestly with a key of its own.
let stranger = link(&club, "sam", &club_key, &bank_url);
let refused = stranger.connect().await.expect_err("the bank does not know the garden club");
```

Whom the kitchen trusts is the kitchen's affair. The bank has its own list, and the club is not on it.

### ④ Somebody else at the address

<a class="flow-step" id="step-4" href="#link-flow" data-flow-step="4">▶ Show this step</a>

<!-- snippet: examples/foodbank_federation.rs#impostor -->
```rust title="examples/foodbank_federation.rs"
let (other_node, other_url, other_certs) = open("other", None).await;
let misled = link(&kitchen, "dana", &kitchen_key, &other_url);
let refused = misled.connect().await.expect_err("it is not the bank that answers");
assert!(matches!(refused, ClientError::Tls(TlsRefusal::PinMismatch { .. })), "{refused}");
```

No authority is asked whether the certificate is good. The kitchen compares the key with the one written down. If it is
another, the connection ends before a request is sent.

### ⑤ The bank ends the link

<a class="flow-step" id="step-5" href="#link-flow" data-flow-step="5">▶ Show this step</a>

<!-- snippet: examples/foodbank_federation.rs#revoke -->
```rust title="examples/foodbank_federation.rs"
edge.revoke(&kitchen);
let refused = to_the_bank.call("delivery/book", "two crates, Monday", Repeatability::AtMostOnce).await;
```

It holds from the next call on, and the kitchen does not have to agree. It is held in memory: also take the partner out of the
program, or it is back after a restart.

## What to try next

- Add `(kitchen.clone(), "stock/list".into())` to the grants, and see what the kitchen is shown.
- Run three organisations, where one passes on what it was given:
  `cargo run --example federation_trust_is_not_transitive --features tls`.
- Start two real fleets, four nodes in all, from the [two-domains project](../../templates/two-domains/README.md).

## Where this matters

Use this between organisations that have each their own people, rules and machines. Inside one organisation, one fleet with
[roles](../operations/rbac.md) is simpler. For security, [the Security pages](../secure/README.md) say who is in a fleet and
what a partner may reach. For operators, [federation in operation](../operate/federation-in-operation.md) has the changes of
keys and the numbers to watch, and [the Operations pages](../operate/README.md) the rest.

## Tested by

CI runs this program on every change, in the job `Test`, and compares what it prints with this page.
