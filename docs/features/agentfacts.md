# AgentFacts

## What it is

[AgentFacts](../guide/00-concepts.md#agentfacts) are a node's public, self-signed description of itself — its advertised
capabilities, its Ed25519 identity key, an optional locality and its public endpoints — served as JSON-LD at
`GET /.well-known/agent-facts.json`. A fetcher in another domain verifies the signature against the key the document
embeds; there is no shared authority to consult, so two domains under separate CAs discover each other without sharing a
root, and trust stays the fetcher's decision. A second route, `/.well-known/agent-facts/domain.json`, serves the whole
domain's board: every node publishes per-field signed facts that gossip inside the domain, and a field is listed only if
it verifies against a key the serving node trusts for its author now — a revoked key's fields drop out. A tampered copy
fails verification: detection, not prevention.

## When to use it, and when not

- **Use it when** agents in other organisations should find what your fleet offers — a neighbouring co-op discovering
  your `route/optimize` — with no registry between you.
- **Not when** the other domain should be allowed to call you: that is [federation](federation.md), bilateral and
  credentialed; AgentFacts grant nothing, and are public by design.

## Turn it on

This feature is turned on in code, from the `mycelium-agentfacts` crate, on a node with a `tls` identity — without one
`agent-facts.json` answers `503`; `domain.json` is served either way, listing the board's verified fields.

- [`mount_agent_facts`](../../mycelium-agentfacts/src/http.rs) with [`FactsOptions`](../../mycelium-agentfacts/src/lib.rs)
  (`endpoints`, `locality`, `ttl_secs`, an optional `revocation` head), before `start()`. Both routes are **declared
  public** with their reasons ([`agent_facts_routes`](../../mycelium-agentfacts/src/http.rs), SR1's `DeclaredRoutes`,
  handed over with `with_declared_routes`), so they answer without a bearer even on a gateway with a credential model,
  and sit outside the `/gateway` scope wall: no token is needed. A router merged with `with_http_routes` would be gated
  instead ([deprecations §233](../guide/deprecations.md#233-every-gateway-route-is-closed-unless-declared-public-2440-sr1)).
  **What an anonymous caller learns:** `domain.json` discloses every publishing node's gossip address (its node id)
  and Ed25519 identity key, as it did before SR1. That is opt-in — nothing is served until the routes are mounted — and
  is now declared.
- `on_a_credentialed_gateway_each_public_route_answers_without_a_bearer` and
  `every_route_is_declared_public_with_a_reason`, in [`mycelium-agentfacts/src/http.rs`](../../mycelium-agentfacts/src/http.rs).
- [`try_publish_field`](../../mycelium-agentfacts/src/crdt.rs) to add a signed field to the domain board — republish it within
  `ttl_secs`, or it drops off the board as stale;
  [`read_verified_fields`](../../mycelium-agentfacts/src/crdt.rs) and [`domain_facts`](../../mycelium-agentfacts/src/crdt.rs)
  to read it verified.
- On the fetching side, [`SignedFacts::from_served`](../../mycelium-agentfacts/src/lib.rs) and
  [`SignedFacts::verify`](../../mycelium-agentfacts/src/lib.rs); [`claim`](../../mycelium-agentfacts/src/knowledge.rs)
  turns a verified document into a [knowledge-layer](knowledge-layer.md) claim issued by its key.
- `a_tampered_document_produces_no_record`, in [`mycelium-agentfacts/src/knowledge.rs`](../../mycelium-agentfacts/src/knowledge.rs).
- **Two signatures** ([upgrade note](../guide/deprecations.md#258-agentfacts-are-signed-over-rfc-8785-beside-the-legacy-form-a-number-of-253-or-more-is-refused-by-name-2460-1104)):
  a document and a field each carry one over RFC 8785 (JCS, [`canonical_json`](../../src/agent/client_sig.rs)) and one
  over serde_json's rendering, the legacy form, for a fetcher that does not read the first. A reader tries the JCS
  signature first and still accepts a record signed over the legacy form alone.
- **Send a number of 2^53 or more as a string.** JCS cannot bind one exactly, so
  [`try_publish_field`](../../mycelium-agentfacts/src/crdt.rs) refuses the field, saying so in its
  [`FactsSignError`](../../mycelium-agentfacts/src/lib.rs), and writes nothing. In the node's own document,
  a capability schema holding one is carried as its source text, a JSON string; one anywhere else (a `ttl_secs` of
  `u64::MAX`) refuses the document, and the route answers `503`. Counted: [`unsafe_numbers`](../../mycelium-agentfacts/src/lib.rs)
  and `mycelium_agentfacts_unsafe_number_total{outcome}`.
- **Read the value the verified bytes say:** JCS writes `2` and `2.0` alike, so
  [`read_verified_fields`](../../mycelium-agentfacts/src/crdt.rs) and
  [`SignedField::verified_value`](../../mycelium-agentfacts/src/crdt.rs) return the value parsed from them, and
  [`SignedFacts::verified_document`](../../mycelium-agentfacts/src/lib.rs) the document: `2` for either where the JCS
  signature verified. A record carrying the legacy one alone reads back as signed, so read a number with `as_f64`. The board
  serves the value as stored where the legacy signature covers it, so both signatures verify for whoever pulls it.
- **Watch the legacy count go flat:** [`legacy_form_verified`](../../mycelium-agentfacts/src/lib.rs) and
  `mycelium_agentfacts_legacy_form_verified_total{record,reason}`, a rate of verifications. `reason="legacy_signed"` is a
  record with no JCS signature: a signer that has not been upgraded, or a node that has not, serving the board and
  dropping the member it does not know. Flat does not prove every signer upgraded, since a record whose two forms are the
  same bytes is never counted; `reason="no_jcs_form"` a value holding a number of 2^53 or more, which only an older
  signer signs. Tests, in [`lib.rs`](../../mycelium-agentfacts/src/lib.rs) and
  [`crdt.rs`](../../mycelium-agentfacts/src/crdt.rs): `publishing_signs_both_forms_and_refuses_an_unsafe_number`,
  `a_dual_signed_document_verifies_over_jcs_and_for_an_older_fetcher`,
  `a_dual_signed_field_verifies_over_jcs_and_for_an_older_reader`,
  `the_board_serves_a_value_the_legacy_signature_covers`,
  `an_unsafe_schema_is_embedded_as_text_and_an_unsafe_ttl_refuses_the_document`,
  `an_unsignable_document_answers_503_with_the_reason` (in [`http.rs`](../../mycelium-agentfacts/src/http.rs)),
  `a_signed_integer_rewritten_as_a_float_is_read_as_the_integer`,
  `a_jcs_signature_does_not_verify_a_swapped_unsafe_integer`.

## See it work

The [example index](../../examples/README.md#the-capability-matrix) lists
[`federation_facts`](../../examples/README.md#the-capability-matrix): two clusters that never peer — one advertises,
the other pulls, verifies, routes its overflow there, and a tampered copy fails. CI runs it.

## What it guarantees, and what it does not

- No guarantee or rule id of its own.
- **Not built:** trust — a valid signature says which key wrote the facts, not that the key belongs to who you think,
  nor that the capabilities work; revocation for an outside fetcher of a single node's document, beyond the optional
  revocation head it can check against the node's transparency endpoint; a document is a snapshot, re-pulled after
  `ttl_secs`. On `domain.json` the `Cache-Control: max-age={ttl_secs}` bounds how long a cache keeps the board, not
  how old its fields are: a field is admitted while under `ttl_secs` old at the request, so a cached board can hold
  one nearly twice `ttl_secs` old — a puller that needs the bound reads each field's signed `issued_at_ms` (ER35,
  R8-08). Refusing the legacy form.
- **Evidence:** the ledger row
  [a key a node has revoked stops verifying](../operations/what-is-proven.md#key-node-has-revoked-stops-verifying),
  whose tests include the domain board's: a field signed by a key written into the raw identity record does not verify.

## Go deeper

- **Guide:** [17 § Part 1 · Public discovery — AgentFacts](../guide/17-federation.md#part-1--public-discovery--agentfacts).
- **Runbook:** no runbook of its own; [companions](../operations/companions.md).
- **Design:** no design record; the guide is the record.
- **Code:** [`mycelium-agentfacts/src/`](../../mycelium-agentfacts/src/lib.rs) (`lib.rs`, `http.rs`, `crdt.rs`,
  `knowledge.rs`).
