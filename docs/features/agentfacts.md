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
- [`publish_field`](../../mycelium-agentfacts/src/crdt.rs) to add a signed field to the domain board — republish it within
  `ttl_secs`, or it drops off the board as stale;
  [`read_verified_fields`](../../mycelium-agentfacts/src/crdt.rs) and [`domain_facts`](../../mycelium-agentfacts/src/crdt.rs)
  to read it verified.
- On the fetching side, [`SignedFacts::verify`](../../mycelium-agentfacts/src/lib.rs); [`claim`](../../mycelium-agentfacts/src/knowledge.rs)
  turns a verified document into a [knowledge-layer](knowledge-layer.md) claim issued by its key.
- `a_tampered_document_produces_no_record`, in [`mycelium-agentfacts/src/knowledge.rs`](../../mycelium-agentfacts/src/knowledge.rs).
- **The signature's form** (#933, [deprecations §248](../guide/deprecations.md#248-agentfacts-signatures-verify-over-rfc-8785-as-well-as-the-legacy-form-counted-the-trace-anchor-hashes-its-records-as-stored-and-names-its-form-unreleased-933)): a document and a
  field verify over RFC 8785 (JCS, [`canonical_json_exact`](../../src/agent/client_sig.rs)) or over serde_json's
  rendering, the legacy form, which is what this release still signs so a reader on 2.44 verifies it. The legacy form
  is tried only where its bytes differ (an integral or large float such as `2.0` or `1e16`). **Read the value the
  verified bytes say:** JCS writes `2` and `2.0` alike, so [`read_verified_fields`](../../mycelium-agentfacts/src/crdt.rs),
  [`domain_facts`](../../mycelium-agentfacts/src/crdt.rs) and [`SignedField::verified_value`](../../mycelium-agentfacts/src/crdt.rs) return the value parsed
  from them, and [`SignedFacts::verified_document`](../../mycelium-agentfacts/src/lib.rs) the document — a signed `2`
  rewritten to `2.0` comes back `2`. Each legacy-form verification is counted, a rate rather than a number of records,
  by why: [`legacy_form_verified`](../../mycelium-agentfacts/src/lib.rs) and
  `mycelium_agentfacts_legacy_form_verified_total{record,reason}`, `reason="legacy_signed"` (non-zero this release:
  every signer signs legacy) or `reason="no_jcs_form"` (a value holding an integer beyond ±(2^53 − 1), which has no JCS form, so
  a JCS signature cannot be moved onto a neighbouring integer). Tests: `a_document_signed_over_its_jcs_form_verifies`,
  `a_field_signed_over_its_jcs_form_verifies`, `a_jcs_signed_field_is_read_and_on_the_board`,
  `a_signed_integer_rewritten_as_a_float_is_read_as_the_integer`,
  `a_rewritten_document_is_read_as_the_bytes_that_verified`,
  `a_document_signed_over_the_legacy_form_still_verifies_and_is_counted`,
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
  R8-08). Signing the JCS form (the next release) and refusing the legacy form (the one after) (#1104, §248).
- **Evidence:** the ledger row
  [a key a node has revoked stops verifying](../operations/what-is-proven.md#key-node-has-revoked-stops-verifying),
  whose tests include the domain board's: a field signed by a key written into the raw identity record does not verify.

## Go deeper

- **Guide:** [17 § Part 1 · Public discovery — AgentFacts](../guide/17-federation.md#part-1--public-discovery--agentfacts).
- **Runbook:** no runbook of its own; [companions](../operations/companions.md).
- **Design:** no design record; the guide is the record.
- **Code:** [`mycelium-agentfacts/src/`](../../mycelium-agentfacts/src/lib.rs) (`lib.rs`, `http.rs`, `crdt.rs`,
  `knowledge.rs`).
