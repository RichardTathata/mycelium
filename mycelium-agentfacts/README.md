# mycelium-agentfacts

WS-F **M16-A**: self-certified **AgentFacts** emission for a Mycelium domain — the "sovereign
patch" a NANDA-style agent-discovery quilt **pulls** at the edge. Built entirely on Mycelium's
public API (companion-crate contract, same as `mycelium-tuple-space` / `mycelium-wasm-host`).

## What it does

A domain self-elects to publish (run-dark by default). [`try_signed_agent_facts`] builds a document
from **live substrate state** (this node's `cap/` capabilities + schemas, locality, identity) and
**self-signs it with the node Ed25519 identity** in Mycelium's signing envelope (`GossipAgent::sign_origin`). A fetcher
verifies it with the public key and the fleet id served beside it
([the steps, for any language](../docs/reference/signatures.md#checking-agentfacts-from-outside-the-fleet); a document that
names another key inside is refused) — **self-certified, no issuer/TRS authority**
(Core Principle 1; trust is the fetcher's decision). It is a superset of the A2A Agent Card.

## Decoupled from NANDA's churning field names

`AgentFacts` is a **stable, substrate-shaped** struct (our names: `capabilities`, `locality`,
`identity_pubkey`, `ttl_secs`). The NANDA JSON-LD mapping lives in **one place** — `to_nanda_jsonld`.
When the moving v0.3 spec renames a field (AgentFacts may even become "Agent Metadata Layer"), only
that serializer changes; the substrate-derived core never does. (ROADMAP §16 precursor rule:
"never couple to AgentFacts field/schema names".)

## Edge endpoint

`mount_agent_facts(&agent, opts)` declares `GET /.well-known/agent-facts.json` (and the domain board) **public** on
the agent's embedded gateway (SR1's `DeclaredRoutes`, via `with_declared_routes`, so it answers without a bearer even
on a gateway with a credential model; `agent_facts_routes` returns the declared routes unmounted) and serves the freshly-built signed document
with `Cache-Control: max-age=<ttl>` — the TTL-scoped `facts_url` the quilt **pulls**. Deliberately
outside the `/gateway` scope wall (publicly fetchable + cryptographically verified, never
token-gated). Run-dark: nothing is published until the operator mounts it.

```rust,ignore
let mut opts = FactsOptions::default();
opts.endpoints = vec![..];
opts.locality = Some("eu-west".into());
opts.ttl_secs = 300;   // the default; publish each board field again within it
mycelium_agentfacts::mount_agent_facts(&agent, opts);   // agent: Arc<GossipAgent>
agent.start().await?;   // GET /.well-known/agent-facts.json
```

## M16-B — the CRDT update layer (intra-domain, PUSH)

NANDA names a "CRDT-based update protocol" its v0.3 body doesn't deliver, because whole-document
signing is in tension with field-level merge. Mycelium's substrate *is* that protocol: each field
is an independently **node-signed** KV entry at `facts/{node}/{field}`, and **LWW + HLC +
anti-entropy** is the convergent, concurrent-safe merge.

- `try_publish_field(agent, field, value)` — self-sign one field, gossip it (LWW by HLC; distinct
  fields never conflict, same-field newest-wins).
- `read_verified_fields(agent, node, ttl_ms)` — read + **verify** a node's fields against its
  identity key, drop forged, misplaced or stale ones (a field names its node and its fleet), return the merged `{field: value}`. A forged
  `facts/{node}/…` write (LWW-accepted by the substrate — detection-not-prevention) reads back as
  absent. Late joiners catch up via anti-entropy. **Push intra-domain; pull at the edge.**

## Status

- **M16-A complete:** model + `from_agent` builder + `to_nanda_jsonld` + `SignedFacts`/`verified_as_stated` +
  edge endpoint (`mount_agent_facts`, `agent_facts_routes`).
- **M16-B complete:** per-field signed CRDT layer (`try_publish_field` / `read_verified_fields`),
  proven single-node (LWW + forgery rejection) and **cross-node** (intra-domain gossip + verify).
- **Edge ⇄ CRDT integration:** `GET /.well-known/agent-facts/domain.json` serves the
  **converged, multi-author CRDT board** (`domain_facts`) — every node's per-field-signed facts as
  they've gossiped, each field independently verifiable against the owning node's key + identity.
  Ties PUSH (intra-domain) → PULL (edge): the quilt pulls one URL and gets the whole patch. Its
  `max-age=<ttl>` bounds how long a cache keeps the board, not its fields' age: a field admitted just
  under `ttl` old can be served from a cache for `ttl` more, so age each field by its `issued_at_ms`.
- **Remaining WS-F:** schema-registry runtime migrations. (OR-Map evaluated → keep LWW+HLC.)

`evaluations`/`telemetry` provenance (when added) cites the WS2 audit trail's stable `content_hash`
— *self-attested-with-audit*, per the ROADMAP precursor criterion.

## Build / test

```bash
cargo test  -p mycelium-agentfacts
cargo clippy -p mycelium-agentfacts --all-targets -- -D warnings
```

[`try_signed_agent_facts`]: src/lib.rs

## What this does not establish

- **Truth of a fact.** A field is verifiable against the owning node's key and identity; that it is *true* is the
  owner's claim, and `evaluations`/`telemetry` provenance (when added) cites the audit trail's `content_hash` —
  self-attested-with-audit, never a third party's attestation.
- **A revoked signer, retroactively.** A field signed before its key was revoked verified then; the revocation
  stops it verifying now (post-360 row Q), and says nothing about whether it was true.
- **Cross-domain convergence.** The CRDT board converges within a domain by gossip; the edge endpoint serves one
  domain's quilt, and a federated reader pulls it as a document, not as a merge.
- **Schema-registry runtime migrations** (WS-F): not built.
