# The multi-domain profile

## What it is

`secure-multi-domain` is a [guarantee profile](../guide/00-concepts.md#guarantee-report) for a node of one of
several federating [domains](../guide/00-concepts.md#domain): `start()` refuses unless every guarantee
`secure-single-domain` requires holds, and the federation family too. The family is ten guarantees. Seven are facts this
node can check, and three only the partner could show, so the report lists those three and never counts them. A node
that faces no partner, with no federation edge and no client attached, reads the side-specific ones `not_applicable`,
as a node with no gateway reads the gateway's, and the start log and `doctor` say in one line that the node faces no
partner. No side is required: a member of a federating domain need not face a partner itself.

## When to use it, and when not

- **Use it when** a node serves federated calls (an edge), calls a partner (clients), or is a member of a domain
  that federates, and you want it refused at start unless its side of the edge is pinned, body-bound, metered,
  attributed, signed and confined to the partner's hosts.
- **Not when** you need to know the partner is honest: nothing here checks the partner's posture, non-merger or clock
  agreement, which are `not_verifiable_here` ([what each guarantee asks for](#what-each-guarantee-asks-for)).
  Also not for `mycelium doctor nodes/<node>.toml` alone: the edge and the clients are code attachments, which a node
  built from a file never has — `mycelium::doctor::run_attached` is the same doctor over the node as a program builds it.

## Turn it on

This feature is turned on in code.

- [`profile`](../reference/configuration.md#profile): `"secure-multi-domain"`, or `GOSSIP_PROFILE`.
- [`domain_profile`](../reference/configuration.md#domain_profile): `"enforced"` on every member, with SWIM off and `[tls]`.
- [`with_federation_edge`](../../src/agent/mod.rs): the edge, built with `FederationEdge::new` and a
  `CallPolicy` that sets `max_in_flight_per_partner`. Any edge and any client
  meets `fed.body_bound` and `fed.catalogue_signed`: neither can be built otherwise.
- [`with_federation_clients`](../../src/agent/mod.rs): one client per partner, each with its pins and the partner's key.
- [`PartnerTrust`](../../src/federation.rs): the partner's entry, which its client is built from, with its TLS key pinned in
  `tls_spki_sha256`.
- [`egress`](../reference/configuration.md#egress): `allow_hosts` names every partner endpoint's host.
- [`SECURE_MULTI_DOMAIN`](../../src/agent/guarantee.rs): the required set, rev 4 (rev 2 added `gw.extra_routes_auth`, SR1; rev 3 the capability host's three `host.*` ids and the stem's two `stem.activation_*` ids, SR3; rev 4 `host.install_namespaced`, #1076). Attach the edge and the clients
  **before** `start()`: under this profile — and only this one — one attached after it is ignored with a warning, and
  counted.
- `a_node_providing_every_requirement_starts_under_the_multi_domain_profile`, in
  [`src/lib_tests.rs`](../../src/lib_tests.rs): attaches an edge and a client set as above to a node meeting every
  other requirement, and the node starts under the profile with every `fed.*` node fact enforced.

## See it work

No runnable example exists: the [example index's capability matrix](../../examples/README.md#the-capability-matrix)
has no row for this feature, and the suite's harness binary is not a row either. A scaffold does:
`mycelium init <dir> --template two-domains` writes two fleets of two nodes, each its own domain under this profile,
calling each other across one edge ([`templates/two-domains`](../../templates/two-domains/README.md)); CI's
`Scaffold` job runs it — the calls, each gateway's report, and the refusals under a wrong pin, a rewritten body and
a full slot count. `make test-federation` runs the
mesh nodes of two domains under this profile in Docker ([`examples/federation_node.rs`](../../examples/federation_node.rs),
[`docker/docker-compose.federation.yml`](../../docker/docker-compose.federation.yml),
[`tests/integration/run_federation.sh`](../../tests/integration/run_federation.sh): legs 0, 2 and 10 read the
profile). The per-guarantee runs are tests in [`src/agent/guarantee.rs`](../../src/agent/guarantee.rs),
one per required federation guarantee but `fed.body_bound` and `fed.catalogue_signed`, each dropping one setting from a node that has every other and showing `start()`
refuses naming that guarantee and no other in the family: `multi_domain_refuses_naming_fed_domain_enforced`,
`multi_domain_refuses_naming_fed_pinned`,
`multi_domain_refuses_naming_fed_partner_slots`, `multi_domain_refuses_naming_fed_caller_named` and `multi_domain_refuses_naming_fed_partner_egress`. A late attachment left inert is
`a_federation_attachment_after_start_is_inert_under_the_multi_domain_profile`, in
[`src/lib_tests.rs`](../../src/lib_tests.rs). `doctor`'s
rendering of the family is `doctor_prints_the_federation_family_under_the_multi_domain_profile`, in
[`src/doctor.rs`](../../src/doctor.rs).

## What it guarantees, and what it does not

- **Required, on this node:** [`fed.domain_enforced`](../reference/guarantee-catalogue.md#fed.domain_enforced), [`fed.pinned`](../reference/guarantee-catalogue.md#fed.pinned), [`fed.body_bound`](../reference/guarantee-catalogue.md#fed.body_bound), [`fed.partner_slots`](../reference/guarantee-catalogue.md#fed.partner_slots),
  [`fed.caller_named`](../reference/guarantee-catalogue.md#fed.caller_named), [`fed.catalogue_signed`](../reference/guarantee-catalogue.md#fed.catalogue_signed) and [`fed.partner_egress`](../reference/guarantee-catalogue.md#fed.partner_egress),
  with the twenty-seven of `secure-single-domain` rev 8 — among them the five SR3 added and `host.install_namespaced`
  (#1076), which a node that hosts no component and runs no activation reads `not_applicable`.
- **Listed, never counted:** [`fed.partner_posture`](../reference/guarantee-catalogue.md#fed.partner_posture), [`fed.non_merger`](../reference/guarantee-catalogue.md#fed.non_merger) and [`fed.clock_agreement`](../reference/guarantee-catalogue.md#fed.clock_agreement).
  Nothing this node checks makes the partner honest.
- `fed.caller_named` is `gw.not_open`'s check restated for the federation routes; `fed.partner_egress` holds for a
  `.suffix` entry, which admits every host under it, so name the partner's host exactly to confine calls to it.
- `fed.partner_slots` bounds what one gateway carries: a domain running N gateways admits N times the cap
  ([federation § Bounding what a partner can send you](federation.md#bounding-what-a-partner-can-send-you)).
- **Its mesh nodes run under it, across real processes:** the two-mesh Docker suite (`make test-federation`, CI job
  `federation`) starts every mesh node of both domains under this profile — certificates issued off-node, one volume
  per node, HTTPS gateways the consumer pins, the authority, audit, persistence and electorate settings — reads each
  node's `GET /gateway/guarantees` for the profile met, shows the evaluator and the body binding refusing, and starts
  one node with its CA key on-node, which is refused naming `id.ca_key_off_node`
  ([federation § Starting under `secure-multi-domain`](#what-each-guarantee-asks-for)).
  **Not its consumer:** that is a bare `FederationClient`, not a node, so the client side's `fed.pinned`,
  `fed.caller_named` and `fed.partner_egress` as a node's facts are not shown there.
  **Not exercised there either** (plan row Y7): `fed.partner_slots` is configured and reported but never filled — the
  skill answers at once, so four slots would need a slow provider — and no electorate is declared, so the consensus
  leg shows the refusal outside one, not a decision inside one.
- **Both sides run under it, in the two-domain scaffold** (Y8): each gateway runs an edge and holds a client for the
  other, and its own `GET /gateway/guarantees` reads all seven `fed.*` node facts `enforced` while it runs —
  `fed.pinned`, `fed.caller_named` and `fed.partner_egress` among them (CI job `Scaffold`). Four processes on one host,
  not containers.
- **A replayed credential is refused at `/a2a`**, under any profile — the same signed bytes served once a gateway,
  in memory, until they expire; per gateway, and forgotten at a restart; a door built on `FederationEdge::authorize`
  alone must claim, or it is replay-blind
  ([federation § A credential is one call](federation.md#a-credential-is-one-call-replays)). No guarantee
  id: it is not a setting, so there is nothing for the report to resolve.
- `mycelium doctor <file>` cannot report the edge's or the clients' facts; `doctor::run_attached` can, over the
  program's own attachments, and the scaffold's `doctor` is that. The upgrade
  notes are [deprecations § 66](../guide/deprecations.md#66-a-third-guarantee-profile-secure-multi-domain-ten-fed-guarantees-in-every-report-guaranteereportunresolved-lists-only-what-applies-2390-adopter-surface-y7).
- **Evidence:** the ledger row [two domains under `secure-multi-domain` call each other across a pinned edge](../operations/what-is-proven.md#two-domains-under-secure-multi-domain).

### What each guarantee asks for

| Guarantee | On | Met by |
|---|---|---|
| `fed.domain_enforced` | every member | `domain_profile = "enforced"`: TLS required, SWIM off (its datagrams are unauthenticated UDP) |
| `fed.pinned` | a node with clients | a TLS pin in the partner entry of every client — [Encrypting the link](federation.md#encrypting-the-link-tls-pinning) |
| `fed.body_bound` | a node with an edge | the edge itself: every edge requires it |
| `fed.partner_slots` | a node with an edge | `CallPolicy::max_in_flight_per_partner > 0` — [Bounding what a partner can send you](federation.md#bounding-what-a-partner-can-send-you) |
| `fed.caller_named` | a gateway with clients | a gateway credential model, so a call names the local caller, not `anonymous` (`gw.not_open`'s check, restated) |
| `fed.catalogue_signed` | either side | the edge and the client themselves: neither can be built without its key |
| `fed.partner_egress` | a node with clients | `egress.allow_hosts` permitting every partner endpoint's host — name it exactly; a `.suffix` entry admits every host under it |

A member that attaches neither an edge nor a client reads the six side-specific ones `not_applicable` and starts on
the rest; the start log and `doctor` say in one line that it faces no partner. **Attach the edge and the clients
before `start()`:** under this profile one attached after it is ignored with a warning (counted in `late_attachments`),
because the check at start never saw it. Under `dev` and `secure-single-domain` a late attachment applies as before. Three more are listed `not_verifiable_here` and never counted: `fed.partner_posture` (the partner's
own report, under the same profile, exchanged out of band), `fed.non_merger` (a fact about both domains) and
`fed.clock_agreement` (a credential's window is wall-clock across the edge). Nothing this node checks makes the
partner honest.

The edge and the clients are attached in code, so `mycelium doctor`, which builds a node from a file, reports the
six as `not_applicable`; read the running node's `GET /gateway/guarantees` or `guarantee_report()` after attaching
them, or run `mycelium::doctor::run_attached` — the same doctor, over the node as your program builds it, never
started. A refusal names each one unmet, as `[fed.pinned: not_configured — …]` after `rev 4:`.

**A fleet whose mesh nodes run under it.** The two-mesh Docker suite (`make test-federation`, CI job `federation`)
starts every mesh node of both domains under this profile: a one-shot issuer per domain mints the CA in a volume no
node mounts and issues each node's certificate into that node's own volume (`mycelium::issue_node_cert`, what
`mycelium tls issue` runs), the gateways serve HTTPS on the node identity and the consumer pins each one's SPKI, the
egress allow-list names the partner's endpoint hosts, and each node carries the authority, audit, persistence and
electorate settings the readiness checklist lists — `examples/federation_node.rs` and the comment at the top of
`docker/docker-compose.federation.yml` say which setting meets which guarantee. The runner reads each node's own
`GET /gateway/guarantees` for the profile met, finds only each node's own key on its filesystem, shows the evaluator
and the body binding refusing calls the catalogue granted, and starts one more node with its CA key on-node, which
refuses to start naming `id.ca_key_off_node` alone. **Its consumer is not a node:** it is a bare `FederationClient`, so
the client side's facts — `fed.pinned`, `fed.caller_named`, `fed.partner_egress` on a node holding clients — read
`not_applicable` on every node there and are shown by the in-process tests only (the two-domain scaffold, Y8, is where
a client node runs under the profile). It is a test fleet: its keys and gateway token are fixtures in the clear.

**A deployment to start from: the two-domain scaffold.** `mycelium init <dir> --template two-domains` writes two
fleets of two nodes — a food bank that exports `pantry/stock` and `pantry/reserve`, a kitchen that exports
`menu/today` — each under this profile, each gateway running an edge and holding a client for the other, with the
operator's steps in `fleet.sh`: `mycelium tls ca` mints each domain's CA, `mycelium tls issue` each node's certificate,
`mycelium tls pin` each gateway's key for the partner's client to pin, and the domain signing keys, named tokens and
egress lists are made or named there. Each gateway's own `GET /gateway/guarantees` reads all seven `fed.*` node facts
`enforced`, the client side's among them; a call names `federation:kitchen.example/token:kitchen/planner` at the food
bank's provider, and the other way `…/token:foodbank/steward` at the kitchen's; a wrong pin, a rewritten body and a
third concurrent call against a cap of two are each refused, and so is the same credential and body sent a second time — CI's `Scaffold` job runs every line
([`templates/two-domains`](../../templates/two-domains/README.md)). Its four nodes share one host, so the separation of
`ca/` from each node's `certs/<node>/` is shown by layout, not enforced by the host.

**A credential presented twice** is refused at the gateway that served it ([§ A credential is one
call](federation.md#a-credential-is-one-call-replays)); the scaffold's `cargo run -- replay kitchen-gw pantry/stock` shows it. What is
left is that section's limits: **anyone who holds a captured credential and its body** — on the path, at a proxy that
terminates TLS, in a log that kept a request — can still have it served once at each other gateway of the domain, or
once more after the serving gateway restarts, inside its lifetime; an at-most-once effect that must hold across those
still needs its own idempotency key at the provider ([side effects](side-effects.md)).

## Go deeper

- **Runbook:** [federation § Starting under `secure-multi-domain`](#what-each-guarantee-asks-for)
  and the [readiness checklist](../operate/before-go-live.md).
- **Guide:** [17 · Federation](../guide/17-federation.md).
- **Design:** [`federated-domains.md`](../design/federated-domains.md); the plan row is Y7 of
  [`adopter-surface.md`](../plans/adopter-surface.md), decision D25 (rev 0.13 adds `fed.domain_enforced` as the seventh required guarantee, agreed with the maintainer 2026-10-26).
