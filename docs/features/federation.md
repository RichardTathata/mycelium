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
- [`FederationEdge::new`](../../src/federation/edge.rs) with this domain, its exports (A2A skill ids), a `DomainPolicy`,
  a `TrustBundle` and a `CallPolicy`; `.with_signing_key` to sign the catalogue; then `with_a2a().with_federation_edge(edge)`
  before `start()`. `CallPolicy::max_in_flight_per_partner` caps a partner's concurrent calls. The edge accepts only
  credentials made for the domain it was given, so tell partners that name exactly.
- [`FederationClient::new`](../../src/federation/client.rs) on the consumer: `partner` is that name. With `.with_partner_key` to refuse an
  unsigned or misaddressed catalogue and `.with_tls_pins` to refuse an endpoint that is not the partner's.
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
- **A verified catalogue is an answer to the request made.** A signed one dated more than 30 seconds before the client
  asked, or after the answer came, is refused, and so is one with an older policy revision than the client has verified.
  Within those 30 seconds an earlier one of the same revision can be served again.
- **Every call binds its body.** The credential carries the digest of the bytes sent; a call without one is refused
  (`BodyNotBound`), and so is a body changed on the way (`BodyMismatch`).
- **Each signature is about one thing.** Credentials, catalogues and descriptors are signed in the
  [signing envelope](signing-envelope.md) as `federation/call`, `federation/catalogue` and `federation/descriptor`, so
  one is never accepted as another.
- **A credential is one call** (#696): `/a2a` serves the same signed bytes once per gateway, held in memory until
  they expire, so a replayed credential is refused under any profile — per gateway, and forgotten at a restart. A door
  built on `FederationEdge::authorize` alone is replay-blind and must claim the credential itself
  ([federation § A credential is one call](../operations/federation.md#a-credential-is-one-call-replays)).
- **Key exchange:** the edge's pinned client offers `X25519MLKEM768` first, on the mesh's provider, so a partner gateway
  of this release negotiates it (`the_pinned_client_negotiates_the_hybrid_group`, in
  [`src/federation/pinning.rs`](../../src/federation/pinning.rs); [post-quantum plan PQ1](../plans/post-quantum.md#pq1)).
  Post-quantum confidentiality in transit only: the pins, the bundles and every signature are classical.
- **Not built:** a per-partner cap across gateways — the cap is per gateway, so N gateways allow N × cap, and it bounds
  concurrency, not rate; streaming under a federated credential (calls are unary); a pool with health memory — retire
  a replaced gateway with `retire_gateway`; a catalogue that must be signed — an edge without a signing key serves an
  unsigned one, and a client without the partner's key relies on it, and says so in its log, as the word of whoever
  answered. The [multi-domain profile](multi-domain-profile.md) requires both keys.
- **Evidence:** the ledger rows
  [two meshes do not merge with the link cut](../operations/what-is-proven.md#two-mesh-federation-does-merge-link) and
  [trust does not compose across three domains](../operations/what-is-proven.md#trust-does-compose-across-three-federated),
  [a credential is good at one domain](../operations/what-is-proven.md#federation-credential-names-its-destination).

## Go deeper

- **Guide:** [17 § Part 2 · Federated domains](../guide/17-federation.md#part-2--federated-domains--who-may-invoke-what).
- **Runbook:** [federation](../operations/federation.md).
- **Design:** [`design/federated-domains.md`](../design/federated-domains.md).
- **Code:** [`src/federation.rs`](../../src/federation.rs) and [`src/federation/`](../../src/federation/edge.rs)
  (`catalog.rs`, `call.rs`, `gateway.rs`, `session.rs`, `edge.rs`, `client.rs`, `pinning.rs`).
