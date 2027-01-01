# The signing envelope

## What it is

One form for a signature. The signed bytes say what kind of record it is, which fleet it belongs to and which key made it,
so a signature made for one purpose is refused for every other. An application can sign its own data with a node's
identity key in this form, under a name of its own.

**Signed in it today:** a gateway's statement of who is calling ([gateway caller identity](gateway-caller-identity.md)), and
the end of the window it gives a call; a door's record that a [grant](grants.md) was used; a
[mandate](mandates.md)'s grant, its holder's proof of possession, and an authority's statement of what it revoked; a
[client's](client-certificates.md) signature on its call; a supervisor's or a [person's](consent-certificates.md) decision on a
grant; the
[federation](federation.md) records — a call's credential, a partner's catalogue, a domain's descriptor —; the
[consensus](consensus-electorates.md) messages; the CA's endorsement of a node's key; [AgentFacts](agentfacts.md), a
node's document and each field; the [contract net's](contract-net.md) announcements, offers, closes, awards, reports and assessments;
the [knowledge layer's](knowledge-layer.md) records, stream heads and cohort declarations; the head of a node's
[rights ledger](adaptive-stability.md); and an application's own data.
**Not built yet:** every other record of the substrate. Each kind moves over in a change of its own.

## When to use it, and when not

- **Use it when** an application needs a node to vouch for its data and a reader to check which node did.
- **Not when** the reader is outside the fleet and checks a plain Ed25519 signature: it must build the envelope's bytes
  first ([the format](../reference/signatures.md), [the steps for AgentFacts](../reference/signatures.md#checking-agentfacts-from-outside-the-fleet)).

## Turn it on

This feature is turned on in code, in a build with `tls`, on a node with an identity.

- [`sign_app`](../../src/agent/mod.rs) — signs bytes as `app/{name}` in the node's own fleet.
- [`verify_app`](../../mycelium-core/src/sig.rs) — checks them against the keys the reader allows for that node, which
  [`trusted_identity_keys`](../../src/agent/mod.rs) gives.
- [`fleet_id`](../../src/agent/mod.rs) — the fleet's 32-byte id, from the node's CA certificate; a reader verifies under its own
  ([node identity](node-identity.md)).
- `an_application_signs_under_its_own_name_alone`, in
  [`src/lib_tests.rs`](../../src/lib_tests.rs).

## See it work

No runnable example exists. The tests are in
[`mycelium-core/src/sig/envelope_tests.rs`](../../mycelium-core/src/sig/envelope_tests.rs):
`the_bytes_the_keys_and_the_signatures_are_the_vectors`, over signatures OpenSSL made, and
`a_signature_of_one_domain_is_refused_in_every_other`.

## What it guarantees, and what it does not

- **A signature verifies only as what it was made for:** the same kind of record, fleet, key and bytes. It is refused by
  name otherwise ([refusals](../reference/signatures.md#refusals)).
- **A pair, Ed25519 with ML-DSA-65, needs both halves.** The format has pairs and nothing in use is signed with one yet.
- **It does not stop a replay.** The same signed bytes verify again; put a time or a sequence in the payload and check it.
- **It does not say a key is trusted.** The reader brings the keys.
- **Three signatures are not in it:** a KV write's in gossip, a node's identity proof, and the DPoP proof an outside identity provider
  reads. Each is made by a function that takes the record's fields and no bytes to sign
  ([`unenveloped.rs`](../../mycelium-core/src/unenveloped.rs)). That file and the two raw functions under it are public, and hidden from the documentation,
  because the library is two crates. An application that calls them signs with a key it holds itself.

## Go deeper

- **Reference:** [the format, the registry of domains and the refusals](../reference/signatures.md).
- **Metric:** [`mycelium_signatures_refused_total`](../operations/metrics.md).
- **Code:** [`mycelium-core/src/sig.rs`](../../mycelium-core/src/sig.rs). No design record.
