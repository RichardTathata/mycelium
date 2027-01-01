# Federated domains

## What it is

A [domain](../guide/00-concepts.md#domain) is one fleet under one authority. Federation lets two domains call each other
without merging: a partner's nodes never enter your membership, your `cap/`, `grp/`, `sys/` or `consensus/` namespaces,
your anti-entropy or a quorum, and there is no `federation/` key prefix — a CI sweep enforces its absence. Each side
holds a bilateral trust bundle naming the other's key. The provider's federation edge publishes a signed catalogue
filtered per partner — what that partner may see is what it is granted — and authorises each call on `/a2a` against
its policy, with a credential bound to the caller, to the domain it is made for, to the export and to the body as
received. The consumer's `FederationClient` fetches the catalogue, meters its slots per partner, and turns a silent gateway into
`DeliveryUnknown`, or a failover where the export is repeatable.

## When to use it, and when not

- **Use it when** two organisations' fleets should invoke named skills of each other's, each keeping its own CA,
  membership and policy, with every call attributed to the calling domain and principal.
- **Not when** you want the fleets to become one: that is one domain under one CA; and not for open discovery between
  strangers, which is [AgentFacts](agentfacts.md) — trust here does not compose, so a grant you hold is not re-exported.

## Turn it on

This feature is turned on in code: the provider side needs `tls` and `a2a`, the consumer side `gateway` and `tls`. The
published node mounts neither `/a2a` nor an edge.

- [`domain_profile`](../reference/configuration.md#domain_profile) `= DomainProfile::Enforced` (or
  `GOSSIP_DOMAIN_PROFILE=enforced`) on every node of a federating domain: `validate()` then requires
  [`tls`](../reference/configuration.md#tls) and refuses
  [`swim_failure_detector`](../reference/configuration.md#swim_failure_detector), which is on by default — set it
  `false`, or the node does not start.
- [`FederationEdge::new`](../../src/federation/edge.rs) with this domain's name, its exports (A2A skill ids), a `DomainPolicy`,
  a `TrustBundle`, a `CallPolicy` and the domain's signing key, which signs the catalogue; then
  `with_a2a().with_federation_edge(edge)`
  before `start()`. `CallPolicy::max_in_flight_per_partner` caps a partner's concurrent calls. The edge accepts only
  credentials made for the domain it was given, so tell partners that name exactly.
- [`FederationClient::new`](../../src/federation/client.rs) on the consumer: it takes the partner's `PartnerTrust`
  entry, the one a trust bundle holds: that name, the public half of that domain's signing key, and the TLS pins that refuse
  an endpoint that is not the partner's. Without a usable key there is no client: `new` answers `PartnerRefused`, naming the
  partner. `.with_clock_tolerance` (30 seconds unless set) bounds a catalogue's date.
- `with_federation_clients` exposes the client to SDKs under `federation:read` and `federation:invoke` — scopes checked
  only in a build with `compliance`; without it any valid bearer reaches those routes. The credential names the local
  caller, never the node.
- To have `start()` refuse a node whose side of the edge is loose, run it under the
  [multi-domain profile](multi-domain-profile.md).
- `three_domains_compose_without_trust_composing` and `a_credential_made_for_one_partner_is_refused_at_another`, in
  [`src/lib_tests.rs`](../../src/lib_tests.rs).

## See it work

The [example index](../../examples/README.md#the-capability-matrix) lists
[`federated_domains`](../../examples/README.md#the-capability-matrix): the lifecycle in one process — descriptors,
trust, the filtered catalogue, a call, the same credential at another domain, a revocation. CI runs it, and
[`federation_trust_is_not_transitive`](../../examples/README.md#the-capability-matrix). The second panics on any wrong
outcome — trust arriving through a third domain, a grant re-exported, a credential spent at a domain it was not made
for — so CI fails if it breaks; [`federated_domains`](../../examples/README.md#the-capability-matrix)
prints each decision and asserts none, so its checks are the tests, `three_domains_compose_without_trust_composing` in
[`src/lib_tests.rs`](../../src/lib_tests.rs) among them. The two-mesh Docker suite,
`make test-federation`, cuts the link at the network layer and asserts the meshes never merge.

## What it guarantees, and what it does not

- The `fed.*` guarantees are the [multi-domain profile](multi-domain-profile.md)'s — for example
  [`fed.non_merger`](../reference/guarantee-catalogue.md#fed.non_merger) and
  [`fed.catalogue_signed`](../reference/guarantee-catalogue.md#fed.catalogue_signed); under the default `dev` profile a
  node reports them and refuses nothing.
- **A credential is good at one domain.** It names the partner it is made for inside its signed bytes, and an edge
  refuses one made for any other name (`WrongDestination`, HTTP 401, `federation_wrong_destination_refused` on
  `GET /stats`). A partner that receives your credential cannot use it at another domain that trusts you, even one that
  exports the same name. The name is all it goes by: a second deployment with the same domain name and a bundle holding
  the same key accepts it too, so give each environment its own name and keys.
- **A client relies only on a catalogue its partner signed, for it, in answer to its request.** One that is unsigned
  (`Unsigned`), signed by another key (`BadSignature`), from or for another domain, dated further before the client
  asked, or after the answer came, than its clock tolerance (`NotCurrent`), or of an older policy revision than one already accepted
  (`StaleRevision`) is refused by that name, is counted in `federation_catalogues_refused` on `GET /stats`,
  and sends the client to the partner's next gateway. So does an HTTP error, and a reply that is no catalogue at all; neither
  is counted here. With no good catalogue the link is down, and the answer is the first of the most telling kind: a refused
  catalogue, an HTTP error, a reply that is no catalogue, no reply. A gateway with a TLS key that is not pinned ends the
  search at once. No setting relaxes it, and no edge exists without a signing key. Within the
  tolerance an earlier catalogue of the same revision can be served again.
- **A domain changes its signing key without an outage.** An entry accepts the old key beside the new one until a deadline,
  for the partner's credentials and its catalogues alike ([the order of
  steps](#rotation-signing-keys)).
- **Every call binds its body.** The credential carries the digest of the bytes sent; a call without one is refused
  (`BodyNotBound`), and so is a body changed on the way (`BodyMismatch`).
- **Each signature is about one thing.** Credentials, catalogues and descriptors are signed in the
  [signing envelope](signing-envelope.md) as `federation/call`, `federation/catalogue` and `federation/descriptor`, so
  one is never accepted as another.
- **A credential is one call** (#696): `/a2a` serves the same signed bytes once per gateway, held in memory until
  they expire, so a replayed credential is refused under any profile — per gateway, and forgotten at a restart. A door
  built on `FederationEdge::authorize` alone is replay-blind: use `authorize_and_claim`
  ([federation § A credential is one call](#a-credential-is-one-call-replays)).
- **What the partner does not know is not a refusal.** An answer reads as `Refused` only if this release knows that it is
  given before anything runs. A provider that did not answer in time, a call withdrawn while it ran, a code or an HTTP status
  not known here: each is `OutcomeUnknown`, recorded `unknown` and answered `delivery: "unknown"`, which both SDKs raise as
  their own type (`a_partners_unknown_outcome_arrives_as_unknown`, two gateways, in
  [`src/federation_call_tests.rs`](../../src/federation_call_tests.rs)). A refusal is believed. So a skill
  that has had its effect and then returns exactly the fields `error`, `reason` and `data` reads as one that refused.
- **Key exchange:** the edge's pinned client offers `X25519MLKEM768` first, on the mesh's provider, so a partner gateway
  of this release negotiates it (`the_pinned_client_negotiates_the_hybrid_group`, in
  [`src/federation/pinning.rs`](../../src/federation/pinning.rs); [post-quantum plan PQ1](../plans/post-quantum.md#pq1)).
  Post-quantum confidentiality in transit only: the pins, the bundles and every signature are classical.
- **Not built:** a per-partner cap across gateways — the cap is per gateway, so N gateways allow N × cap, and it bounds
  concurrency, not rate; streaming under a federated credential (calls are unary); a pool with health memory — retire
  a replaced gateway with `retire_gateway`.
- **Evidence:** the ledger rows
  [two meshes do not merge with the link cut](../operations/what-is-proven.md#two-mesh-federation-does-merge-link) and
  [trust does not compose across three domains](../operations/what-is-proven.md#trust-does-compose-across-three-federated),
  [a credential is good at one domain](../operations/what-is-proven.md#federation-credential-names-its-destination) and
  [a catalogue is the partner's own](../operations/what-is-proven.md#partner-catalogue-signed).

### What the edge exports, and what it never does

| Exports | Never |
|---|---|
| services you named in the policy's grants | anything not granted, and never by wildcard |
| a **filtered** catalogue, per partner | the full export list |
| the calling principal, preserved across the boundary | "the gateway called me" |

`federation.catalog` is a **reserved export name**. A domain that exports a real service under it has
made a naming mistake and the edge refuses to serve it. A call credential cannot fetch a catalogue,
and a catalogue credential cannot make a call.

### Standing a partner up

**Step 0 — the enforced domain profile, on every node.** A federated domain runs
`GossipConfig.domain_profile = DomainProfile::Enforced` (env `GOSSIP_DOMAIN_PROFILE=enforced`;
`mycelium-core/src/config.rs`). The default, `Open`, changes nothing and is what you get if you
skip this: under `Enforced`, `validate()` refuses a node without TLS, and the threat model's
Boundary D assumes every node of the domain is under it. Nothing in the three pieces below
turns it on for you.

Three pieces, in this order.

```rust
// 1. Who you trust. Populate deliberately — there is no registry and no discovery of trust.
let mut bundle = TrustBundle::trusting([(partner_domain.clone(), partner_public_key)]);

// 2. What they may call. Absence is denial: no inheritance, no wildcard, no default-allow.
let policy = DomainPolicy {
    domain: our_domain.clone(),
    revision: 7,
    grants: vec![(partner_domain.clone(), "surplus-food/collection".into())],
};

// 3. The edge itself. `with_federation_edge` CONSUMES the agent and returns it, and must be
//    called BEFORE start() — the catalogue route is merged into the gateway's routes at start.
//    `our_domain` is the name partners must make their credentials for.
//    `our_signing_key` signs the catalogue: partners need its public half before they can connect.
let edge = FederationEdge::new(our_domain, our_signing_key, exports, policy, bundle, CallPolicy::default());
let agent = agent.with_federation_edge(Arc::new(edge));
agent.start().await?;
```

**Exchange the domain name with the key, and spell it the same on both sides.** A partner's client is built with your
`DomainId`, signs it into every credential, and your edge refuses any other name (`WrongDestination`). To change
a domain's name, change both sides together.

**Give every environment its own domain name and its own keys.** A staging copy that keeps production's domain name and
trust bundle accepts credentials made for production.

A second `with_federation_edge` call **keeps the first edge and warns**. If you are attaching
conditionally, build the edge you want once rather than layering calls.

**Bump `revision` whenever `grants` changes.** Partners read it, and a catalogue reply carries it;
leaving it stale makes a real change invisible to the far side.

**Read the log when the edge is built.** It warns of a partner listed twice in the bundle (only the first entry is used),
of a key that cannot be used, and of a policy whose domain is not the edge's own name.

**Every domain has a signing key, one that only provides included**, and gives its public half to each partner before the
first connection. The two-domain scaffold makes one, with nothing else set up:

```bash
mycelium init fed-keys --template two-domains && cd fed-keys
cargo run -- keys shop.example      # prints the public halves; writes secrets/shop.example.seed (hex, owner-only) and exchange/shop.example.pub
```

`shop.example.seed` is the seed `ed25519_dalek::SigningKey::from_bytes` takes; it stays on your gateway. Send partners the
**signing** key's public half, over a channel that is not the link, and never the seed: both are 32 bytes. (The command
also makes an operator key, for mandates, which federation does not use.) Read `federation_catalogues_refused` on `GET /stats` at the consumer: it rises when a partner's
catalogue is not signed by the key you were given.

### Letting local clients call a partner (the consumer side)

The edge above is the direction *in*. Calling *out* needs a `FederationClient` per partner, and
attaching it to the node is what turns on `/gateway/federation/*` — and with it the Python and
TypeScript verbs, which have no other way to reach a partner.

```rust
// The partner's entry in your trust bundle. It must be there: a partner you do not know has none.
let entry = bundle.partners.iter().find(|p| p.domain == partner_domain).expect("a known partner").clone();
let client = FederationClient::new(
    our_domain.clone(), "svc/discovery", our_signing_key,
    entry,                                                  // its key, its TLS pins: only a catalogue it signed is relied on
    vec![GatewayEndpoint { id: "gw-1".into(), base_url: "https://gw1.partner.example".into() }],
    /* slots per partner */ 2, Duration::from_secs(60),
)?;                                                         // no usable partner key, no client: the error names the partner

let agent = agent.with_federation_clients([Arc::new(client)]);   // before start(), like the edge
```

`with_federation_clients` applies the node's `egress.allow_hosts` to each client: a partner `base_url`
outside the list fails before any byte with `ClientError::Egress` (the enum is `#[non_exhaustive]` —
match with `_` and fail closed). A client built elsewhere opts in with `with_egress`.

Then, from any local client holding a bearer:

```bash
curl -sX POST localhost:7946/gateway/federation/connect -H "Authorization: Bearer $TOKEN" \
     -H 'Content-Type: application/json' -d '{"domain":"partner.example"}'                         # federation:invoke
curl -s localhost:7946/gateway/federation/partners -H "Authorization: Bearer $TOKEN"   # federation:read
curl -sX POST localhost:7946/gateway/federation/call -H "Authorization: Bearer $TOKEN" \
     -H 'Content-Type: application/json' -d '{"domain":"partner.example","export":"surplus-food/collection","text":"…"}'
```

```python
fed = agent.federation()
fed.connect("partner.example")
fed.call("partner.example", "surplus-food/collection", "…")
```

**Three things to get right before you expose this.**

1. **The principal the partner sees is the local caller's**, resolved by your own gateway's auth
   layer — not the node, and not the client's configured principal (that one is used only for
   discovery). On a gateway with **no token model** it is `anonymous`, and your partner's evidence
   will say so. If attribution matters to them, configure tokens *before* connecting the two.
2. **`federation:invoke` is the power to spend your domain's credential.** Grant it to the
   services that need it, not to everything holding a read scope — the split exists for this.
3. **`repeatable` is the caller's statement about their own effect**, and the only thing that lets
   a silent gateway be retried elsewhere. It defaults to false in both SDKs.

The consumer side is independent of the edge: a node may call out without exporting anything, or
export without calling out. `GET /gateway/federation/domain` answers `{"configured": false}` on a
node with no edge, which is the quickest way to tell the two halves apart in a deployment.

### Bounding what a partner can send you

The consumer side has always metered slots per partner (`FederationClient`'s pool bounds what you
send). The provider side does now too, and it is **off unless you set it**:

```rust
let mut calls = CallPolicy::default();
calls.max_in_flight_per_partner = 8;     // 0 (the default) is unlimited
let edge = FederationEdge::new(our_domain, our_signing_key, exports, policy, bundle, calls);
```

A call over the cap is refused with `AtCapacity` and JSON-RPC **-32004**, not queued. Partners
should treat -32004 as *retry shortly* and -32003 as *talk to your operator* — the two are kept
apart precisely so a transient load answer is not read as a standing authority answer.

**Sizing it, and the three things to know before you do.**

1. **The cap is per gateway.** Running N gateways means one partner can have up to **N × cap** in
   flight against your domain. Divide your intended aggregate by the number of gateways you run,
   and accept that a gateway which is down leaves its share unused — there is deliberately no
   cross-gateway counter (it would need either a coordinator or partner names gossiped through
   `sys/`, which the design forbids).
2. **It bounds concurrency, not rate.** A partner making brief calls in a tight loop stays under any
   in-flight cap. If rate is your problem, that is your ingress' job.
3. **Capacity is checked after authority**, so a partner you would refuse anyway cannot occupy a
   slot belonging to one you would admit.

Read the current occupancy with `FederationEdge::in_flight_for(&partner)` — the map holds only
partners with work in flight, so an empty read means idle, not unconfigured.

### A credential is one call (replays)

`/a2a` remembers the federated credentials it has served and refuses one presented again: the same signed bytes a
second time are a **replay**, refused with `Replayed` and JSON-RPC **-32003**, before any slot is taken or anything is
dispatched, and counted as `federation_replays_refused` on `GET /stats`. There is nothing to configure. A body
binding does not do this on its own: the copy of a captured call carries the same body, so without this guard anyone
holding a captured credential — on the path, or a log that kept the header — could send it again inside its lifetime
and the provider would act again. The key is the credential's signed bytes. **Any answer spends a credential.** A call refused before it was dispatched — the
partner at its slot cap (-32004), a task id another caller owns, a skill that does not resolve, the evaluator's
refusal — ends its credential too: sent again, it is refused -32003 `AlreadyAnswered` (*already_answered*), never
served, and counted as `federation_credentials_already_answered`, not as a replay, because a caller retrying with the
same header is not an attacker. A retry needs a fresh credential. Were a refused credential given back, a captured
copy could be served after the caller had retried with a fresh one — the effect twice — and a call its caller was
told was refused could take effect later. An honest client never trips it: `FederationClient` puts a
fresh random JSON-RPC `id` in every call's body, which the credential binds, so two identical calls — from one client
or from two gateways of one domain — are two credentials.

The guard is `/a2a`'s, through `FederationEdge::authorize_and_claim`. `FederationEdge::authorize` on its own is
**replay-blind**: a door you build uses `authorize_and_claim`, or it serves replays.

What it does not do, and the window it leaves:

1. **Per gateway.** A domain that runs N gateways serves one credential up to N times, once at each — no shared set,
   for the reason the slot cap has none.
2. **In memory.** A restart forgets what was served, so a credential captured before a restart can be served once
   more after it, inside its lifetime — 300 s at most by default (`CallPolicy::max_lifetime`; shorten it to shorten
   the window). A credential that asks for longer is refused `LifetimeTooLong`, and a Mycelium client asks for 60 s:
   below that, each partner's client sets `FederationClient::with_credential_lifetime` to match.
3. **Kept until the credential expires**, plus the 30 s skew tolerance, by the gateway's clock; a wall clock stepped
   back further than the skew tolerance re-opens what it forgot.
4. **Bounded**, 65 536 credentials a partner by default (`FederationEdge::with_replay_window_per_partner`) — about 198
   calls a second sustained at the default 330 s an entry is kept. Full, the window forgets the credential expiring
   first and refuses every credential expiring no later than it as `ReplayUndecidable` (JSON-RPC **-32004**,
   `federation_replays_undecidable`): fail closed, never a replay served. A fresh credential is served, so the partner's
   caller resolves it by calling again (`FederationClient` mints a fresh credential for each call; it does not retry
   by itself). The window is the partner's, not a principal's: one principal calling fast enough to fill it raises the
   floor for all of that partner's principals, so another's credential that expires sooner is refused as undecidable
   until the floor passes. A rising count means the partner calls faster than the window holds; the fix is a larger
   window or a shorter lifetime.

The catalogue `GET` is not guarded: it changes nothing, and its reply is signed for the asker.

### Encrypting the link (TLS pinning)

Federated calls are signed, not encrypted: without this step an on-path observer reads every call
and every reply. Turning it on is two decisions on each side.

**The partner's side — serve TLS and publish a pin.** Run the gateway behind `gateway_tls`, then
publish the sha256 of the endpoint's `SubjectPublicKeyInfo`:

```bash
# From a certificate file:
openssl x509 -in gateway.pem -pubkey -noout | openssl pkey -pubin -outform der | sha256sum
```

On the node-cert reuse path (`GatewayTlsConfig::default()`) there is no certificate file to read —
the certificate is regenerated at every startup — but the identity key behind it is stable, so
publish `federation::pinning::ed25519_spki_sha256(&identity_key)` instead. The value is the same;
`the_two_ways_to_compute_a_pin_agree` is the test that keeps it so.

**Your side — pin it and require https.**

```rust
bundle.pin_tls(&partner_domain, pin);                     // beside their signing key, before the client is built
let entry = bundle.partners.iter().find(|p| p.domain == partner_domain).expect("a known partner").clone();
let client = FederationClient::new(our_domain, "svc/discovery", our_signing_key, entry, endpoints, 2, freshness)?;
assert!(client.tls_pinned());                             // an entry without a pin gives a client without one
```

The pins are read from the entry when the client is built, and nothing changes them after: `pin_tls` and `unpin_tls` take
effect at the next build, so restart the gateways that hold a client.

Send the pin over a channel that is not the link you are securing (the same call anyone would make
about a signing key), and **verify it with the partner before installing it** — a pin accepted from
whoever is currently answering is not a trust decision, it is a record of who answered.

Once pins are set, an `http://` endpoint for that partner is refused rather than dialled
(`Tls(PlaintextEndpoint)`), so fix the URLs in the same change.

#### Rotating a TLS key without a flag day

The pin list is a list for this reason. In order:

1. The partner generates the new key and publishes its pin **before** using it.
2. Every counterparty runs `bundle.pin_tls(&partner, new_pin)` and rebuilds its client — both pins now verify.
3. The partner swaps its endpoint to the new key. Nothing is refused, on either side.
4. Every counterparty runs `bundle.unpin_tls(&partner, &old_pin)` and rebuilds its client. **The window is not closed until
   this step runs** — until then the retired key still opens a connection.

Doing 3 before 2 is the outage: every counterparty refuses the endpoint with `Tls(PinMismatch)`, and
the refusal names the digest that arrived, which is the new one. That is the symptom to recognise —
a `PinMismatch` whose `presented` value matches the partner's *new* published pin means step 2 was
skipped, not that anyone is being attacked.

### Partners upgrade together

**Both sides of a link run the same major release.** The two sign and read one form, and there is no mixed mode and no
switch for one.

1. Before the time you agree: every domain has a signing key, and each partner holds its public half. One that only
   provides may never have needed one.
2. Agree a time with every partner. Each link is down from the first side's upgrade to the last's; nothing else is.
3. Upgrade your gateways and every process that holds a `FederationClient`. Keys, domain names, pins and policies stay.
   What changes in code is in the release's [upgrade notes](../guide/deprecations.md).
4. Check that each partner's client names your domain exactly as your edge does.
5. Reconnect each link (`POST /gateway/federation/connect`) and make one call each way.

While one side is behind, the newer gateway answers the older caller HTTP 400, *upgrade the calling domain to 3.0*; an
older gateway answers the newer caller HTTP 401, *signature does not verify*, which does not name the cause.

### Rotation (signing keys)

One key signs a domain's credentials **and** its catalogues, so changing it touches every partner, whichever of the two
sides it is on. A partner entry holds two keys for a while: the current one, and the retiring one until a deadline. The
edge's trust bundle and the client take the same entry, so one change serves both.

```rust
bundle.rotate(&partner_domain, new_key, overlap_until_ms);          // before the edge and the client are built from it
let entry = bundle.partners.iter().find(|p| p.domain == partner_domain).expect("a known partner").clone();
let client = FederationClient::new(our_domain, "svc/discovery", our_signing_key, entry, endpoints, 2, freshness)?;
```

In order:

1. The domain that changes its key makes the new one and sends its public half to every partner. It goes on signing with
   the old one.
2. Every partner rotates its entry, with a deadline past step 3, and restarts its gateways: edges and clients read the
   entry when they are built.
3. **Only when every partner has said so**, the domain restarts its gateways with the new key, one at a time. Partners
   accept both, so nothing is refused.
4. After the deadline the old key verifies nothing. Partners drop `retiring` at their next change.

Doing 3 before 2 is the outage: that partner refuses the catalogue as `BadSignature` and your calls to it are refused the
same way. For a key that was stolen there is no overlap: every partner replaces the entry at once.

This is a different key from the TLS pin above and rotates independently: one signs credentials and
catalogues, the other terminates connections, and an operator may well hold them in different
places. Revocation, below, covers both — a revoked partner's pins stop being returned too.

### Revocation

```rust
bundle.revoke(&partner_domain);   // trust side
edge.revoke(&partner_domain);     // grant side
client.revoke();                  // calls out: the client for that partner
```

Do **all three**. Revoking trust stops you accepting their credentials; revoking the grant stops you
serving them; revoking the client stops you calling them. A client keeps its own copy of the entry it was
built from, so the bundle does not reach it. After `client.revoke()` no call is admitted, whatever the partner answers.
A client built later from the revoked entry is refused (`PartnerRefused::Revoked`).

`is_revoked` is the check to assert in a post-change smoke test.

**Revocation is per partner**, and so is everything else on this page. One edge serves any number of
partners from one bundle and one policy: each gets a catalogue filtered to its own grants, each is
authenticated against **its own** key (a partner's key never authenticates a credential naming another
partner), and revoking one leaves the others serving. Gated by
`three_domains_one_edge_and_the_middle_domain_is_not_a_bridge` and four edge tests.

Capacity is per partner too: `max_in_flight_per_partner` (above) holds each partner to its own share of
the edge, so one partner's burst does not refuse another's calls.

### Partitions, and why some answers are "unknown"

A federated call returns one of five things. Three are the interesting ones:

| Outcome | What it means operationally |
|---|---|
| `Completed` | it ran and answered |
| `Refused(..)` | the verifier said no, with a reason — **look at which reason** |
| `DeliveryUnknown { attempted_via, reason }` | a gateway stopped answering. **Nothing was learned** about whether the far side ran it |
| `OutcomeUnknown { status, code, message, attempted_via }` | the partner answered, and **the call may have run**: its provider did not answer in time, or stopped a call that was running; or the answer is not one this release knows to be a refusal |
| `NoCapacity { partner, slots_per_partner }` | every gateway's slots for that partner were full. Refused, **not queued** |

`DeliveryUnknown` carries the gateways it tried, in order, so you can go and look at the right one.

**Repeatability decides failover.** A `Repeatable` call may be retried through another gateway. An
`AtMostOnce` call is **never failed over** — an unknown outcome stays unknown, because retrying it
elsewhere could run it twice.

A blackholed gateway returns `DeliveryUnknown` **within a bound** rather than hanging. That was a
real defect found by the two-mesh demonstration: the in-process test could not have caught it,
because severing by stopping a gateway produces a refusal, and a refusal fails fast. The client's
defaults are a 5-second connect and a 30-second total; `with_timeouts` changes them.

Retire a gateway you are taking out of service with `retire_gateway`, so in-flight accounting drains
rather than stranding slots.

### Reading a refusal

Refusals are typed so they route you to the right file. Two pairs matter most:

- **`BadSignature` is not `NotPermitted`.** The first says somebody is forging; the second says a
  partner asked for something you chose not to grant. Reading a forgery as a policy gap sends you to
  edit the wrong file.
- **`WrongDestination { made_for, this_domain }`** (401) is a genuine credential of a partner you trust, made for
  another domain. The text quotes both names; compare them character by character, a trailing dot included.
  - `this_domain` is not your name: your edge was built with the wrong one. Correct it.
  - `made_for` is a misspelling or an old name of yours: the partner's client has the wrong name for you. Tell them.
  - `made_for` is **another organisation**: either the partner's client for that organisation has your endpoint's address,
    or somebody who received the credential is presenting it here. Tell the partner, who can tell the two apart.

  `GET /stats` counts these as `federation_wrong_destination_refused`. Only a credential a trusted partner's key signed
  counts, so a stranger cannot raise it, and a mistaken client raises it at every attempt. It stays 0 when all names
  match: alert when it rises.
- **`KeyUnusable { partner, why }`** is **your** configuration: your trust bundle holds no usable public key for that
  partner, usually because it was mistyped. The caller is told only that the fault is at your side; the reason is in your
  log, written when the edge is built. While the partner has another key that works, an unusable one beside it is only
  logged, and a wrong signature is `BadSignature`. On the consumer's side the same mistake is `PartnerRefused::KeyUnusable`, and the client is not made. It may be the private half: if it is, that
  partner must make a new key.
- **`Catalogue(Unsigned)`** and **`Catalogue(BadSignature)`**: the answer is not your partner's word. Compare the key you
  hold with the partner over another channel. If they match, something else is answering at that endpoint; if not, one side
  has changed its key.
- **`Catalogue(NotCurrent)`** is a signed catalogue dated further before you asked, or after the answer came, than your
  client allows: 30 seconds, or `FederationClient::with_clock_tolerance`. The text states the difference. It is one kept
  from another time, or two clocks too far apart: check both clocks first. The provider's `CallPolicy::skew_tolerance` is
  another setting, for your credentials: a partner whose clock runs 40 seconds ahead accepts your calls while you refuse
  its catalogue. Where a clock cannot be corrected, raise both.
- **`BodyNotBound`** is a caller that minted a credential without the body's digest. `FederationClient` always sets it, so
  this is a hand-written signer: set `body_sha256`.
- **HTTP 400, *the federation credential does not name the domain it is made for*** — the calling domain runs an
  older major release. It must upgrade ([partners upgrade together](#partners-upgrade-together)): no setting accepts it.
- **`Replayed` is not `ReplayUndecidable`.** The first is this exact credential served before — someone
  holds a captured call; the second is a partner window full, which a fresh credential resolves.
- **`WrongExport` on a catalogue path** means a credential crossed the catalogue/call boundary,
  which is a partner-side bug rather than a permissions question.

`LifetimeTooLong` is about **your** `CallPolicy`, not their credential: they claimed a lifetime longer
than you accept. Defaults are a 300-second maximum lifetime and 30 seconds of clock-skew tolerance.

- **`Tls(PinMismatch)` is not `DeliveryUnknown`.** A pin mismatch means the handshake never
  completed, so that gateway received nothing and even an at-most-once call is safe to retry once the
  cause is fixed. Do not treat it as a possible execution, unless `attempted_via` names more than one gateway: then an
  earlier one went silent, and may have run the call. The same holds for `Egress`. Check it against the rotation order above
  before assuming an attack.

### Reading a refusal from an SDK

The gateway routes carry the same distinctions the Rust API does, in two fields on every refusal
body, because an SDK caller cannot see `ClientError`:

| Field | Values | What you do with it |
|---|---|---|
| `sent` | `true` / `false` | `false` means the refusal happened at **your** gateway and nothing crossed — safe to retry |
| `delivery` | `none` · `refused` · `completed` · `unknown` | `unknown` is *we cannot say whether it ran*, never a failure |

Both SDKs raise a distinct type for `unknown` (`DeliveryUnknown` in Python,
`DeliveryUnknownError` in TypeScript) precisely so it cannot be caught by accident alongside
ordinary failures and retried.

An `error` of `outcome-unknown` is a partner that answered without knowing whether the call ran: `partner_status` and
`partner_code` say what it answered. Its log and its evidence say more. Which answers are refusals is one table,
`src/federation/answer.rs`: an HTTP status whose body holds the edge's own `reason` (`federation_credential_refused`, say),
and the JSON-RPC codes a door answers before it dispatches. Everything else is unknown, a proxy's bare 403, 413, 429 or 502
included. `attempted_via` names the gateways tried, in order.

**Not covered: a balancer that sends the call again.** If it passes the POST to a second gateway after the first timed out, the
second answers for itself. The first may have run the call, and nothing in the answer says so. Set it not to retry a POST.

### A node between two partners

A node can provide to one partner and call another (`three_domains_compose_without_trust_composing`). Trust is **not** transitive: your partner's
partners are strangers to you, and a call from one is refused before any catalogue is computed. A grant you *hold* is never
re-exported by holding it. If a third party should reach something, that is a grant you write, in your own policy.

## Go deeper

- **Guide:** [17 § Part 2 · Federated domains](../guide/17-federation.md#part-2--federated-domains--who-may-invoke-what).
- **Runbook:** [federation](../operate/federation-in-operation.md).
- **Design:** [`design/federated-domains.md`](../design/federated-domains.md).
- **Code:** [`src/federation.rs`](../../src/federation.rs) and [`src/federation/`](../../src/federation/edge.rs)
  (`catalog.rs`, `call.rs`, `gateway.rs`, `session.rs`, `edge.rs`, `client.rs`, `pinning.rs`).
