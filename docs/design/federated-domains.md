# Federated domains — what a domain is, and what federation is allowed to be (ADR, item 2 PR 1)

**Status:** adopted 2026-09-17 · **item 2 PR 1** of `docs/plans/v3-contracts-axis.md` §5 (decisions D5, D6, D7,
D25). A contract, not an API. It cites [`threat-model.md`](../threat-model.md) (item 8) as the boundary model
every claim here is stated against, and sits beside [`contracts-receipts.md`](contracts-receipts.md) (item 1,
for `DeliveryUnknown` and the acknowledgement ladder) and [`action-envelope-ae0.md`](action-envelope-ae0.md)
(the AE slice, for who-may-do-what at a gateway).

> **Posture, once.** Every guarantee below is stated at the strength it has. Federation is an **edge between
> meshes**, never a widening of one. The library ships mechanism; the isolation an operator gets is the
> deployment's claim, not the library's (§10). Nothing here changes the wire — v1 federates over HTTPS at
> gateways, which is a correction to our own earlier record (§11).

## 1. What a domain is

A **domain** is one independently admitted gossip mesh. It owns, separately from every other domain:

- its **membership** (who is in the mesh),
- its **replication and dissemination** (what gossips to whom),
- its **policy** (what is allowed inside it),
- its **electorate** (who votes in consensus).

Admission is the existing per-node CA trust root — `mycelium-core/src/tls.rs` builds a `RootCertStore` per node
(l. 410) — not a name. **`cluster_name` remains a cosmetic label** with no isolation meaning, exactly as
`CLAUDE.md` already states; a domain is emergent from *admission*, and `DomainId` is what names it.

## 2. What federation is not

Federation connects **explicitly exported services** between meshes. It never joins the transports. Concretely,
a foreign node never enters:

| | Why it matters |
|---|---|
| membership | a foreign node in `peers` is a node the failure detector, fan-out and quorum sizing all count |
| the native `cap/` · `grp/` · `sys/` · `consensus/` namespaces | these are the medium; foreign state in them is indistinguishable from local state afterwards |
| anti-entropy state | the Merkle digest is a claim about *this* mesh's contents |
| a quorum | consensus is decided by an electorate, and the electorate is the domain |

**This is the whole invariant.** Everything else in this record is a consequence of it.

## 3. Three trust relationships, kept apart

Collapsing any two of these is how federation becomes a second membership system.

1. **Membership trust** — may this node be *in* my mesh? Per-node CA root, as today.
2. **Federation identity** — is this partner who it says it is? The signed `DomainDescriptor`, verified
   bilaterally.
3. **Service authorization** — may this partner invoke *this* export? The revisioned `DomainPolicy`, evaluated
   at the gateway.

A partner that authenticates (2) is not thereby authorized (3), and is never admitted (1).

## 4. Identity and policy objects

- **`DomainId`** — the stable name of a domain.
- **`DomainDescriptor`** — signed; carries the domain's identity and its **exported** surface. Its *public*
  subset is an AgentFacts profile (§7), not a second well-known document.
  Signed as `federation/descriptor` in the [signing envelope](../reference/signatures.md).
- **`DomainPolicy`** — an operator's own configuration, never sent and never signed. **Revisioned**, so "which rules were in force" is answerable after the fact rather than
  inferred. A policy revision is the unit an evidence record names.

Foreign observations — what a partner's catalogue said, and when — are **attributable per-gateway
observations**, held in the companion's cache. They are not facts about the fleet; they are things a particular
gateway saw at a particular time, and the type says so.

## 5. D5 — the invocation edge is A2A, not a second protocol

**Decided: the federation call *is* A2A, with domain-bound origin credentials. There is no
`POST /federation/v1/call`.**

The plan (§5) left this open: *"Either the federation call is A2A with domain-bound origin credentials, or the
ADR states why `POST /federation/v1/call` must exist."* This record takes the first branch, for three reasons.

1. **The edge already exists and is already enforced.** `src/agent/a2a.rs` serves
   `GET /.well-known/agent.json` and `/a2a`, and both dispatch paths run the AE preflight under
   `gateway:a2a` (v2.6.0). A second edge starts at zero on authentication, authorization, evidence and rate
   limiting.
2. **Two invocation edges with different auth models is the drift we just cleaned up.** v2.4.1 and v2.4.2 were
   both spent putting merged routers and unguarded endpoints behind gateway auth. Adding a second call surface
   would re-create the shape those releases removed, in the one place where the caller is by construction not
   ours.
3. **A capability invocation maps onto an A2A skill without loss.** The resolver turns a `RemoteCapability` into
   a skill on the partner's gateway; `origin` is preserved to the provider through the federation-aware adapter
   rather than being flattened into "the gateway called me".

**What would reopen it.** If a federation call needs a property A2A cannot express — streaming semantics
incompatible with `tasks/sendSubscribe`, or a request shape that cannot carry the domain-bound credential
without abusing a field — that is an argument for a second protocol, and it belongs here as a revision rather
than in code as a fait accompli.

## 6. D6 — reuse the cryptography, never the trust

`src/agent/oidc.rs` already owns the verification machinery: `jsonwebtoken`, a JWKS cache, and an explicit
algorithm allowlist (`ALLOWED_ALGS`, l. 32 — RS/ES/PS families, no `none`, no mixed-family list). Federation
**shares that code** and **shares none of its trust policy**.

Federation objects carry their own **issuer, audience, object type and authority rules**, so a token valid for
one purpose is never valid for another by passing through the same verifier. This is the rule the register
states as *"reuse the code, never the trust"* (D6), and it is the reason the two must not share a `Validation`
construction path.

Source-side egress is the **existing** `EgressPolicy::allow_hosts` extended, not a new rule — one place where an
operator says where this node may talk to.

## 7. D25 — the NANDA boundary

`mycelium-agentfacts` is already Mycelium's NANDA edge: self-certified, publicly fetchable, pulled rather than
pushed, its two routes declared public (SR1's `DeclaredRoutes`, so they answer without a credential on a credentialed
gateway), with NANDA's field names isolated in one serializer. `FACTS_PREFIX` is `facts/`
(`mycelium-agentfacts/src/crdt.rs`, l. 24).

Federation must not become a second discovery edge:

- the `DomainDescriptor`'s **public subset is an AgentFacts profile** through the existing serializer —
  **no second well-known document**;
- **trust bundles are bilateral operator configuration** — no registry, no trust-registry service;
- item 3's assessments reach AgentFacts `certification` only through **explicit export projections**.

The line, stated once: **NANDA is what a domain says about itself, verifiable by any fetcher. Federation is who
may invoke what, between partners.** If NANDA later standardises attestations or cross-registry federation, the
projection adapts — edges are adopted, not competed with.

## 8. D7 — no `federation/` KV prefix, as a checked invariant

Foreign observations live in the companion's cache and **never** in the gossip KV namespace. There is no
`federation/` prefix, and there must not be one.

Verified at adoption: no `"federation/"` literal exists in `src/` or `mycelium-core/src/`. The registry of
legitimate prefixes is `kv_ns` (`mycelium-core/src/signal.rs`, l. 860).

**The check now exists.** `scripts/check-kv-namespaces.sh` fails the build if a forbidden prefix literal
appears in production code, naming the file, the line and the record that forbids it; it runs in `make check`
and in CI. The plan said *"the wiki lint's namespace sweep checks it"* — **it did not**, as of this ADR being
written, and an invariant nothing runs is a sentence. Test code is exempt for the same reason it is in the
forbidden-call check: a test naming the prefix to prove it absent is doing its job. Both directions were
verified by planting a violation in production code (caught, with the citation) and in a test module (correctly
ignored). **This is the invariant most likely to be violated by accident**, because
putting a foreign observation in KV is the shortest path to making it visible everywhere — which is precisely
the thing §2 forbids.

## 9. The enforced v1 profile

**SWIM is off in the enforced profile.** The reason is specific and verified rather than precautionary: SWIM's
control datagrams are **unauthenticated UDP**. `mycelium-core/src/swim.rs` signs nothing — the only occurrence
of the string `sign` in that module is the word *signal*, in a doc comment. A membership protocol that any
host on the path can forge is not one to expose at a federation boundary.

The profile is therefore: TLS between admitted nodes, SWIM disabled, federation over HTTPS at gateways, and
separate CA roots per domain.

## 10. Gateways, failure, and partition

- **At least two replaceable gateways, with no federation leader.** A leader would be a new coordination
  dependency, which is the thing the substrate exists not to need.
- **Failover only for repeatable exports.** An export that is not safe to retry is not failed over; the caller
  gets `DeliveryUnknown` (item 1's vocabulary — a timeout is never a negative).
- **Fixed per-gateway quota slots**, so one partner cannot consume another's budget through a shared gateway.
- **On disconnect:** discovery **expires**, calls fail **explicitly**, and authority already issued lasts only
  to its stated expiry. Nothing is silently extended.
- **On reconnect:** discovery refreshes **before** new work is admitted, and **the meshes never merge** — the
  §2 invariant holds across the whole partition/reconnect cycle, not just at steady state.

**Process isolation between domains is the example deployment's claim, not the library's.** The library gives a
domain its own admission, namespaces and electorate; it does not give it its own address space. Every document
about federation holds this line.

## 11. Corrections to our own record

**"Domains are the one item likely to touch the wire" — withdrawn.** v1 federates over HTTPS at gateways, with
separate CA roots and SWIM off. The gossip wire is untouched; `WIRE_VERSION` stays 12. The only protocol change
anywhere on this axis remains item 2's *deferred* authenticated, domain-bound SWIM/handshake, which is not in
v1 and is not decided here.

**"There is a `federation_facts.rs`" — withdrawn** (already corrected in the plan on 2026-09-13). The starting
point is the `mycelium-agentfacts` crate and [guide 17](../guide/17-federation.md).

## 12. What this record refuses

- **A federation leader**, an election among gateways, or any single point that must be up for two healthy
  domains to keep working.
- **A trust registry or TRS.** Trust bundles are bilateral operator configuration. "Trust is the fetcher's
  decision" holds on both sides of the boundary.
- **A second public descriptor.** One well-known document, one serializer, one place NANDA's field names live.
- **A `federation/` KV prefix**, now or later (§8).
- **Merging on reconnect.** A partition that heals is two domains that can talk again, not one domain.
- **Any claim about process isolation on the library's behalf** (§10).

## 13. What lands next

Per §5's sequence, and gated in that order:

| PR | Contents |
|---|---|
| **1** *(this record)* | the domain ADR, the enforced profile, the two-mesh harness |
| 2 | identity, trust bundles, typed policy, test vectors |
| 3 | filtered catalogs + the remote resolver |
| 4 | authenticated unary calls + the provider adapter |
| 5 | two-gateway operation, budgets, outcomes |
| 6 | partition / reconnect, revocation, rotation |
| 7 | example, SDKs, diagnostics, docs |
| **8** *(2026-09-18)* | the transport's first arm: `federation/edge.rs` (the credential as one header on `/a2a`; authenticate at the auth layer, authorise in the handler; `GET /federation/catalog`), `federation/client.rs` (link → resolver → pool → HTTP), and the two-mesh test that re-runs PR 1's never-merged assertions *after* a call has crossed |
| **9** *(2026-09-18)* | the gate's choreography over that transport, in one process under the enforced profile and two CAs (`lib_tests.rs` → `the_release_gates_choreography_over_the_transport`): lose the only gateway, sever every link, keep working locally, change the grant mid-partition, replace the gateway, reconnect; the *traces* leg from each node's connection table (`connected_peers`); `GatewayPool::retire` |
| **10a** *(2026-09-18)* | the signed catalogue reply: `CatalogReply` carries the domain, **the partner it was filtered for**, the policy revision and an issue time under `TAG_CATALOG`; `FederationEdge::with_signing_key` signs, `FederationClient::with_partner_key` requires and verifies (unsigned, forged, wrong-domain or misaddressed → `ClientError::Catalogue`, link `Down`) |
| **10b** *(2026-09-18)* | the two-mesh **Docker** suite — one container per node, two CAs, the federation link cut with `docker network disconnect` and restored: `make test-federation`, CI job `federation` (`examples/federation_node.rs`, `docker/docker-compose.federation.yml`, `tests/integration/run_federation.sh`) |
| 11 | SDK verbs (py/ts) (**closed** 2026-09-23); a hostile network between domains (**closed** — integrity 2026-09-22, confidentiality 2026-09-23); more than two domains (**closed** 2026-09-23) |

**Release gate** (§5): the two-mesh demonstration — discover, invoke, lose a gateway, sever every link, keep
working locally, change permissions mid-partition, reconnect — and prove **from membership tables, consensus
state and traces** that the meshes never merged. Not from a narrative: from the three places that would show it
if they had.

**Where the gate stands after PR 9.** Met in its in-process form. The choreography runs over the PR 8
transport with every node under the §9 profile and each mesh under its own auto-generated CA: discover,
invoke, a consensus round in each mesh, lose the only gateway (explicit `DeliveryUnknown`s, discovery cannot
refresh, the link is `Down`), keep working locally (gossip and consensus on both sides), change the grant while
no link exists, bring up a replacement gateway, reconnect (refused until discovery refreshes, and the refreshed
catalogue is the changed grant), retire the dead gateway, honour a credential issued before the partition to
its expiry and refuse one past it. Non-merger is asserted **from three places** before, during and after: the
membership tables (`peers`), the native and consensus namespaces (`cap/ grp/ sys/ consensus/`, keys *and*
values, plus explicit `consensus_get` cross-checks of each mesh's slots), and the connection tables
(`connected_peers` — where bytes actually went). A node holding B's CA cannot join A (a timing-bounded
negative, with gw2's join as its positive control).

**What "in-process" left open, and where it was closed.** Process isolation and a real network severance are
the two-mesh **Docker** suite's claim (row 10b, landed the same day): one container per node, and the
federation link cut with `docker network disconnect` rather than by stopping a gateway. Run it with
`make test-federation`; CI gates it as the `federation` job. With that, **the gate is met without a caveat** —
the same choreography and the same three legs of non-merger, over real processes and a real severance.

What is still *not* claimed, stated so the gate is not read as more than it is. The catalogue reply is signed
and bound to its asker when the edge holds the domain's key (10a); a client that does not hold the partner's
key still relies on it only as an observation attributed to the gateway asked. Streaming is refused rather than
federated. The *traces* leg is each node's own connection table, not a packet capture — it is the record the
transport keeps of whom it wrote to, which is what a trace would show if it were taken. The federation edge
itself is plain HTTP in both suites (intra-mesh traffic is TLS under each domain's CA, which is what the
enforced profile requires) — pinned TLS on the edge shipped separately, below, and is gated by its own
end-to-end test rather than by these suites; more than two domains and the SDK verbs are row 11.

**Row 11's integrity half, closed 2026-09-22.** *"A hostile network between domains"* turned out to name two
different problems, and the worse one needed no TLS at all. The credential's signature covered the origin
domain, the principal, the export and the validity window — **and nothing about the payload**. An on-path
attacker could rewrite a call's body, leave the header untouched, and this gateway would accept the altered
call as authentic, then run the AE preflight and record an evidence decision about the attacker's text. The
credential said *this principal may call this export* and stayed true while the call became a different call.

`FederatedCaller::body_sha256` is inside the signature now; `FederationEdge::authorize` takes the request body
and `POST /a2a` reads it as bytes before parsing, because a digest over a re-serialisation compares our
encoder against theirs. Stripping the binding is a `BadSignature`, not a downgrade, since presence is signed.
The rolling-upgrade switch this came with, `CallPolicy::require_body_binding`, is gone in 3.0.0: every call binds its
body.

**The destination, 3.0.0.** The credential said who asked, for which export and with which body, and not **of whom**. A
partner receives genuine credentials all day, signed by a key other domains may trust too, so partner B could present one
at partner C, which trusts the same origin and exports the same name, and be served as the caller; the body binding does
not help, since B holds the body. `FederatedCaller::destination_domain` is in the signed bytes and an edge refuses one
that is not its own `DomainId` (`WrongDestination`), after the signature and before the export. It is one string and not a
list: a credential is one call to one partner. All three signed objects are made in the
[signing envelope](../reference/signatures.md) with no fleet in it, because a partner is known by its domain name and key;
**what that leaves** is a second deployment with the same name and keys, which nothing in the credential can tell from the
first. Partners upgrade together: there is no form both releases accept. The
catalogue lost its optional signature at the same time: the edge is built with its key and the client with the partner's,
and *attributed to the gateway asked* is no longer enough to act on.

**Row 11's confidentiality half, closed 2026-09-23 — and the anchor decision it forced.** An on-path observer
could still *read* every federated call, and closing that needed TLS, which needs a trust anchor. Partner trust
here is an Ed25519 key in the `TrustBundle` with no X.509 material anywhere, so there were three candidates and
the choice is recorded rather than defaulted:

| Anchor | Why not / why |
|---|---|
| Public Web PKI | Installs a trust root **larger than the relationship** under a design whose whole point is that the relationship is bilateral: anyone a public CA will issue for becomes a possible endpoint. It also demands a publicly resolvable name and a renewed public certificate from every partner gateway. |
| Exchange each domain's CA | Workable, and strictly more machinery — a CA per domain, a second rotation story, and a document whose compromise is total, since a CA signs *any* name. What it buys is delegation, which a two-party link does not need. |
| **Pin the SPKI in the bundle** | **Chosen.** The anchor is the decision the operator already made, nothing new is distributed, and a compromise costs one endpoint rather than a namespace. It is also this record's own rule for descriptors, one layer down: *the bundle decides which key, never the document.* |

`PartnerTrust::tls_spki_sha256` is a **list** (`pin_tls`/`unpin_tls`), for the reason `retiring` is: one pin
makes a TLS key change a flag day. A `FederationClient` built from an entry with pins has a rustls verifier whose entire
trust decision is that list — no chain, no name, no expiry, because there is no authority here to check them
against. Two refusals, both meaning **nothing was sent**, and neither a `DeliveryUnknown` (which would say *it
may have run* and bar an at-most-once caller from retrying): `Tls(PinMismatch)` and `Tls(PlaintextEndpoint)`,
the latter because pins configured against an `http://` URL are refused rather than silently downgraded.

The design note worth carrying: the SPKI is read from its **structural position** by the X.509 parser rustls
already uses. `mycelium_core::tls::ed25519_key_from_cert_der` *scanned* for the Ed25519 SPKI prefix, argued
sound because its input is CA-validated first — a premise absent at a pinning verifier, whose input is
attacker-chosen, and (post-360 plan row F) false inside the mesh as well, so it reads structurally too now. A plant puts the victim's key bytes in an attacker-signed certificate's serial number and
asserts the scan is fooled while the structural read is not. Gate:
`a_pinned_federation_link_talks_only_to_the_key_the_bundle_names`, two gateways running the same edge and
differing only in their TLS key. Still **not** claimed: caller authentication stays the credential (a second
auth model at one edge is the drift v2.4.1/v2.4.2 removed), and nothing here helps against an attacker holding
the partner's private key.

**The per-partner budget's other half, closed 2026-09-23 — the Phase-C audit's last finding.** The
audit's *"the per-partner budget is enforced consumer-side only (the edge has no slot accounting)"*
was left as a decision rather than a patch, and this is the decision.

`GatewayPool` has metered per-partner slots since PR 5: it bounds what *we send* a partner. Nothing
bounded what a partner sends *us*. The realistic threat is not an anonymous flood — the credential
gate stops that — it is a **compromised or simply buggy partner**, whose credentials are by
construction minted by *them*, holding this gateway's whole capacity.

Three shapes were available:

| Shape | Why not / why |
|---|---|
| Accept it; the operator's ingress is the answer | True as far as it goes, and it leaves the two sides of one edge asymmetric with no mechanism on the side that faces a party we do not control. |
| **Shared observation, local decision** (the `rate` module's M7 pattern, applied to partner domains) | Catches a partner fanning out across several of our gateways — and puts **foreign domain names into `sys/`**, which is what D7 exists to prevent, and tells every node in the mesh which partners exist and how hard each is calling. It is also unbuildable without a local counter to clamp: M7's own design is a per-peer limit *first*, aggregate observation second. |
| **A per-partner in-flight cap at the edge** | **Chosen.** The mirror of `GatewayPool` on the other side of the same edge: fixed slots per partner, refused rather than queued, node-local, nothing foreign entering the medium. And it is the prerequisite for the second shape rather than a competitor to it, should a deployment ever need one. |

`CallPolicy::max_in_flight_per_partner` (**0 = unlimited**, so no deployment acquires a cap by
upgrading); `FederationEdge::admit` returns a `PartnerSlot` **RAII guard** whose `Drop` releases —
because a release that a handler has to remember is a release it will miss on an early return or an
unwind, and a leaked slot is a partner permanently short of capacity with nothing saying so.
Refused with `CallRefusal::AtCapacity { partner, limit }` and a distinct JSON-RPC code (**-32004**),
kept apart from `NotPermitted`/-32003 on purpose: *not permitted* is a standing answer about
authority that a retry will not change, this is a transient one about load that a retry probably
will, and merging them tells a partner to go and ask their operator about a grant they already have.

**Capacity is asked after authority**, never before: a caller we would refuse on authority must not
be able to occupy a slot, or an unauthorised partner could exhaust an authorised one's allowance —
turning an access-control refusal into a denial of service against the partner who was in the right.

**What it does not do, stated because the asymmetry is now smaller rather than gone.** The count is
*one gateway's*: a domain running N gateways admits up to **N × cap** from one partner in
aggregate, because there is no cross-gateway counter, by the D7 reasoning above. And it bounds
**concurrency, not rate** — a partner making brief calls in a tight loop stays under any in-flight
cap. Rate remains the operator's ingress. Gates: `lib_tests.rs` →
`the_edge_meters_calls_per_partner_and_refuses_rather_than_queues` (per-partner isolation, the
guard's release, unlimited by default) and
`the_per_partner_cap_refuses_a_concurrent_call_at_the_live_gateway` (two concurrent calls through a
real gateway against a provider that blocks until released — with an instant provider the first
call finishes before the second arrives and the cap is never consulted).

**Row 11's SDK half, closed 2026-09-23 — and the rule it had to carry.** A federated call could
only be made from Rust: `FederationClient` was the only consumer, and the example had to hand-roll
a control API around one. The question "what is an SDK verb here?" had three answers and only one
of them is compatible with this record:

| Shape | Why not / why |
|---|---|
| The SDK speaks the edge protocol | Puts credential minting, catalogue verification and TLS pinning into two more languages, and the **domain's signing key into an SDK process**. Three implementations of one trust story, diverging on their own schedules. |
| Read-only verbs | Cheap, and leaves the actual gap open: an SDK application still cannot call a partner. |
| **The node is the consumer; the SDK drives the node** | **Chosen.** One implementation of the trust decisions, in the crate that already holds the key. The SDK holds a bearer, which it already had. |

So `with_federation_clients` attaches one `FederationClient` per partner to the node, and five
gateway routes expose them: `domain`, `partners`, `catalog/{domain}` (`federation:read`) and
`connect`, `call` (`federation:invoke`). The scopes are split because the powers are: reading which
partners exist is operator information, while `connect` and `call` **spend this domain's
credential** on a partner's gateway.

The rule the shape forced, and the reason it is stated here rather than in the runbook: **the
credential names the local caller, resolved by our own auth layer, and never anything in the
request body.** A gateway holds the domain's key and the partner's trust; the client calling it has
neither. Minting under the gateway's own configured principal would record a service account in the
partner's evidence for work it never asked for — §5's confused deputy, one boundary further out
again — and reading the principal from the body would let any local holder of `federation:invoke`
have this domain vouch for an identity nothing authenticated. `FederationClient::call_as` is the
whole mechanism, and `src/agent/http/federation_routes.rs` is the only caller of it in this crate.

What the SDKs carry beyond the reply is the pair of fields a refusal needs: `sent` (did any byte
cross) and `delivery` (`none` · `refused` · `completed` · `unknown`). Both raise a distinct type for
`unknown`, so the outcome that must not be blindly retried cannot be caught alongside ordinary
failures. Gate: `the_gateway_verbs_carry_the_local_caller_across_the_boundary` — two domains, a real
gateway, and the partner's provider reporting the caller's principal while a body naming another one
changes nothing.

**Row 11's third domain, closed 2026-09-23 — and what two could not state.** Every test before this
ran with exactly two domains, where three distinct properties are indistinguishable: a catalogue
*filtered for the asker* looks the same as the export list; a grant to one partner looks the same as
a grant; and *trust is not transitive* cannot be expressed at all, because there is no third party
for it to fail to reach.

The topology is a chain, because a chain is what would break if trust composed: alpha grants
`demo/whoami` to beta, beta grants `demo/relay` to gamma, and alpha has no relationship with gamma
in either direction. **beta is a provider and a consumer at once** — the case two domains cannot
produce, and what a hub deployment is made of. Five claims, all in
`three_domains_compose_without_trust_composing`:

1. Each link works on its own terms, and each provider is told its *own* partner's principal.
2. **Trust does not compose.** gamma's client to alpha is refused `UnknownDomain` at the auth layer
   — a 401 before any catalogue is computed, so gamma cannot even learn what alpha exports. No
   amount of *alpha trusts beta* and *beta trusts gamma* makes it otherwise.
3. **A grant is not re-exported.** beta's catalogue to gamma names beta's own export and nothing it
   holds from alpha, so transitive *reach* cannot arrive by accident through a hub that is merely
   honest about what it can do.
4. **One catalogue per asker, with three parties to tell apart:** alpha exports two skills, grants
   one, and beta sees exactly one — and a planted credential for the ungranted export is refused at
   alpha's edge without reaching a provider.
5. **Non-merger is asserted pairwise over all three meshes**, not only over the pair that exchanged
   bytes; a domain joined through a third would otherwise pass.

A sixth, cheap and worth stating: **slots are per partner** (`GatewayPool`), so one partner
saturating its allowance at a hub's gateway does not refuse another's work — with two domains, "per
partner" and "per gateway" are the same number.

**The star, as well as the chain (added 2026-09-25).** The chain above has one partner per edge. With one
partner configured, "the key for the claimed origin" and "the only key in the bundle" are the same key, so
every per-partner claim in this record was indistinguishable from a claim about the edge as a whole.
`three_domains_one_edge_and_the_middle_domain_is_not_a_bridge` gives alpha **two** partners, beta and gamma,
who have no relationship with each other. It adds four edge tests, and no production change:
- each partner's catalogue is its own grants (a union would tell beta that gamma's export exists);
- the other partner's grant is not yours;
- **a trusted partner cannot mint a credential in another trusted partner's name**;
- revoking one leaves the other working;
- **the common neighbour is not a bridge**: non-merger holds for all three pairs, beta and gamma included.

The plant that shows why: make `TrustBundle::acceptable_keys` return every key in the bundle instead of the
claimed origin's. All 24 federation tests that existed when this was written (2026-09-23) stayed green, and a
call forged by beta in gamma's name answered **200**, so it ran. That is a complete authentication bypass
between partners, which the new gate catches.

**Row 11 is closed.**

## Appendix — anchors verified at adoption (2026-09-17)

| Claim | Where |
|---|---|
| SWIM control datagrams are unauthenticated | `mycelium-core/src/swim.rs` — signs nothing |
| intra-domain admission is a per-node CA root | `mycelium-core/src/tls.rs:410` (`RootCertStore`) |
| the A2A edge exists and is enforced | `src/agent/a2a.rs` — `/.well-known/agent.json`, `/a2a` |
| OIDC owns the verifier and its allowlist | `src/agent/oidc.rs:24,32` (`jsonwebtoken`, `ALLOWED_ALGS`) |
| the egress rule already exists | `EgressPolicy::allow_hosts` (`mycelium-core/src/config.rs:202`; used in `mcp.rs`, `llm.rs`) |
| AgentFacts is the public descriptor | `mycelium-agentfacts/src/crdt.rs:24` (`FACTS_PREFIX = "facts/"`) |
| no `federation/` KV prefix exists today | no such literal in `src/` or `mycelium-core/src/` |
| the KV namespace registry | `mycelium-core/src/signal.rs:860` (`kv_ns`) |
