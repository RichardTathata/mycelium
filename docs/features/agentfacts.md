# AgentFacts

## What it is

[AgentFacts](../guide/00-concepts.md#agentfacts) are a node's public, self-signed description of itself — its advertised
capabilities, its Ed25519 identity key, an optional locality and its public endpoints — served as JSON-LD at
`GET /.well-known/agent-facts.json`. A fetcher in another domain verifies the signature with `public_key_b64` and
`fleet`, the key and the fleet id served beside the document. The key must also be the one the document names in its own `certification.publicKey`
(`a_document_naming_another_key_inside_is_refused`); there is no shared authority to consult, so two domains under separate CAs discover each other without sharing a
root, and trust stays the fetcher's decision. A second route, `/.well-known/agent-facts/domain.json`, serves the whole
domain's board: every node publishes per-field signed facts that gossip inside the domain, and a field is listed only if
it verifies against a key the serving node trusts for its author now — a revoked key's fields drop out. A document and a
field are two kinds of record in the [signing envelope](signing-envelope.md), so neither verifies as the other, and a field names
its node and its fleet, so it is read at that node's place only. A tampered copy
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
  (`endpoints`, `locality`, `ttl_secs`, an optional `revocation` head), before `start()`. `ttl_secs` is both routes'
  `max-age` and the age past which a field leaves the board: 300 unless you assign it, and `0` is an empty board
  (`the_default_options_serve_a_board_with_its_fields`, `a_zero_ttl_serves_an_empty_board`, in
  [`mycelium-agentfacts/src/http.rs`](../../mycelium-agentfacts/src/http.rs)). Both routes are **declared
  public** with their reasons ([`agent_facts_routes`](../../mycelium-agentfacts/src/http.rs), SR1's `DeclaredRoutes`,
  handed over with `with_declared_routes`), so they answer without a bearer even on a gateway with a credential model,
  and sit outside the `/gateway` scope wall: no token is needed. A router merged with `with_http_routes` would be gated
  instead ([deprecations §233](../guide/deprecations.md#233-every-gateway-route-is-closed-unless-declared-public-2440-sr1)).
  **What an anonymous caller learns:** `domain.json` discloses every publishing node's gossip address (its node id)
  and Ed25519 identity key, as it did before SR1. That is opt-in — nothing is served until the routes are mounted — and
  is now declared.
- **The board is rendered at most about once a second** however many ask, off the async workers, since rendering verifies every
  field (about 80 ms for 2,000). One that takes longer than a third of a second answers for three times as long as it took. A field
  published in that time shows after it; a key no longer trusted takes its fields off with
  the next request (`requests_within_the_window_share_one_rendering`, `a_slow_rendering_is_shared_by_those_who_waited_for_it`,
  `a_revoked_keys_field_leaves_the_kept_board_with_the_next_request`, in
  [`mycelium-agentfacts/src/http.rs`](../../mycelium-agentfacts/src/http.rs)).
- `on_a_credentialed_gateway_each_public_route_answers_without_a_bearer` and
  `every_route_is_declared_public_with_a_reason`, in [`mycelium-agentfacts/src/http.rs`](../../mycelium-agentfacts/src/http.rs).
- [`try_publish_field`](../../mycelium-agentfacts/src/crdt.rs) to add a signed field to the domain board — republish it within
  `ttl_secs`, or it drops off the board as stale;
  [`read_verified_fields`](../../mycelium-agentfacts/src/crdt.rs) and [`domain_facts`](../../mycelium-agentfacts/src/crdt.rs)
  to read it verified.
- **On the fetching side, in Rust,** [`SignedFacts::from_served`](../../mycelium-agentfacts/src/lib.rs) then
  [`SignedFacts::verified_as_stated`](../../mycelium-agentfacts/src/lib.rs); for a board,
  [`SignedField::from_served`](../../mycelium-agentfacts/src/crdt.rs) then `SignedField::verified_as_stated`, with the entry's `node` and
  the key you trust for it. *As stated* means the fleet and the key are the record's own claim. Inside a fleet,
  [`SignedField::verified_in`](../../mycelium-agentfacts/src/crdt.rs) takes your own fleet, the place the field stood at and the keys you
  trust for the node. What is refused says why and what to do ([`FactsRefused`](../../mycelium-agentfacts/src/refused.rs)):
  a record without `fleet` is one no 3.x node made: its node must be upgraded. [`claim`](../../mycelium-agentfacts/src/knowledge.rs)
  turns a verified document into a [knowledge-layer](knowledge-layer.md) claim issued by its key.
- `a_tampered_document_produces_no_record`, in [`mycelium-agentfacts/src/knowledge.rs`](../../mycelium-agentfacts/src/knowledge.rs).
- **In any other language,** a reader needs only what it fetched: the key (`public_key_b64`), the fleet id (`fleet`), and
  [these steps](../reference/signatures.md#checking-agentfacts-from-outside-the-fleet). A plain Ed25519 check of the JSON fails: the
  signed bytes are the envelope's, around the RFC 8785 form (JCS) of the document or the field
  ([upgrade note](../guide/deprecations.md#279-agentfacts-are-signed-in-the-signing-envelope-and-every-outside-reader-builds-it-300)). The Python and TypeScript suites check
  [one shared file](../../tests/fixtures/agentfacts/vector.json) by those steps.
- **To know whose facts they are,** get each node's public key from the fleet's operator beforehand, and compare the one for
  the node the record names with `public_key_b64`: any key of the fleet will not do, or one node could sign for another. Anybody can sign, with a key of their own, a document or a board that names your node and your fleet's id, and it
  verifies (`only_a_pinned_key_tells_whose_a_record_is`): the fleet id is a filter, not a proof. The operator reads a node's key
  with [`identity_public_key`](../../src/agent/mod.rs), or from its own `agent-facts.json` inside the fleet.
- **Judge the age by your own clock:** a document is good for `ttl` seconds from `issuedAt`; for a field, set a bound on
  `issued_at_ms`.
- **One form is read:** a record signed over anything else does not verify.
- **Send a number of 2^53 or more as a string.** JCS cannot bind one exactly, so a verifier refuses a record holding one, and
  [`try_publish_field`](../../mycelium-agentfacts/src/crdt.rs) refuses the field, saying so in its
  [`FactsSignError`](../../mycelium-agentfacts/src/lib.rs), and writes nothing. In the node's own document,
  a capability schema holding one is carried as its source text, a JSON string; one anywhere else (a `ttl_secs` of
  `u64::MAX`) refuses the document, and the route answers `503`. Counted: [`unsafe_numbers`](../../mycelium-agentfacts/src/lib.rs)
  and `mycelium_agentfacts_unsafe_number_total{outcome}`.
- **Keep a value under 123 levels of nesting.** A reader's JSON parser stops at 127 and the board takes five, so
  `try_publish_field` refuses a deeper one (`TooDeep`), and a schema past 123 is carried as its source text; both are
  counted with the numbers (`a_value_too_deep_to_be_read_back_is_refused`,
  `a_schema_too_deep_to_be_read_back_is_carried_as_text`).
- **Read the value the verified bytes say:** JCS writes `2` and `2.0` alike, so
  [`read_verified_fields`](../../mycelium-agentfacts/src/crdt.rs) and
  `SignedField::verified_as_stated` and `verified_in` return the value parsed from them, and
  `SignedFacts::verified_as_stated` the document: `2` for either, so
  read a number with `as_f64`. The board serves that value too.
- **A field is read only at its own key:** `facts/{node}/{field}`, where `{field}` is the signed name and `{node}` the
  node whose trusted keys sign it and which the field names. A genuine field copied to another key is read as absent
  (`a_field_copied_to_another_key_is_absent`), also between two nodes that hold one key
  (`a_field_of_one_node_is_not_read_at_another_with_the_same_key`), and so is one made in another fleet
  (`a_field_of_another_fleet_is_absent`).
- **Watch what does not verify:** [`refused_records`](../../mycelium-agentfacts/src/lib.rs) and
  `mycelium_agentfacts_records_refused_total{record,reason}` count a document or a field read as absent, by the reason's
  [`code`](../../mycelium-agentfacts/src/refused.rs): forged or altered, another node's or another fleet's, in another form.
  It is a rate of reads: one bad field on the board counts at every
  rendering, about one a second under load. A stale field, or one of a node whose keys are not known here, is not counted. Tests, in
  [`lib.rs`](../../mycelium-agentfacts/src/lib.rs) and [`crdt.rs`](../../mycelium-agentfacts/src/crdt.rs):
  `a_field_does_not_verify_as_a_document`, `a_document_in_another_form_is_refused_by_name`,
  `a_field_in_another_form_is_refused_by_name`, `every_changed_vector_is_refused_by_name`,
  `a_document_signed_over_the_serde_json_form_is_refused`, `a_field_signed_over_the_serde_json_form_is_absent`,
  `a_bare_integer_beyond_2_53_never_appears_in_verified_bytes`,
  `publishing_signs_the_rfc_8785_form_and_refuses_an_unsafe_number`,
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
- **A signature verifies as one kind of record, of one fleet**; for a field, of one node and one name.
- **Not built:** a certificate for the key inside the record, so an outside reader has the CA's word for whose key it is — a valid
  signature says which key wrote the facts, not that the key, the node or the fleet id belongs to who you think,
  nor that the capabilities work; revocation for an outside fetcher, for whom a stolen key goes on signing until it stops
  trusting that key, beyond the optional
  revocation head it can check against the node's transparency endpoint; a document is a snapshot, re-pulled after
  `ttl_secs`. On `domain.json` the `Cache-Control: max-age={ttl_secs}` bounds how long a cache keeps the board, not
  how old its fields are: a field is admitted while under `ttl_secs` old at the request, so a cached board can hold
  one nearly twice `ttl_secs` old — a puller that needs the bound reads each field's signed `issued_at_ms` (ER35,
  R8-08). A field's signature says when its value was issued, not that it is the latest: an older genuine value put back
  at its key by a member is read until it is `ttl_secs` old
  (`an_older_value_of_the_same_field_is_read_until_it_is_stale`), so keep `ttl_secs` short. The board gives one key for a
  node, so a field signed before the node changed keys fails for an outside reader until it is published again.
- **Evidence:** the ledger row
  [a key a node has revoked stops verifying](../operations/what-is-proven.md#key-node-has-revoked-stops-verifying),
  whose tests include the domain board's: a field signed by a key written into the raw identity record does not verify.

## Go deeper

- **Guide:** [17 § Part 1 · Public discovery — AgentFacts](../guide/17-federation.md#part-1--public-discovery--agentfacts).
- **Reference:** [the signed bytes and the steps to check them](../reference/signatures.md#checking-agentfacts-from-outside-the-fleet).
- **Runbook:** no runbook of its own; [companions](../operations/companions.md).
- **Design:** no design record; the guide is the record.
- **Code:** [`mycelium-agentfacts/src/`](../../mycelium-agentfacts/src/lib.rs) (`lib.rs`, `http.rs`, `crdt.rs`,
  `knowledge.rs`, `refused.rs`).
