## [2026-12-26] ingest | AgentFacts signed in the signing envelope

- A document is `facts/document` and a stored field `facts/field` (`mycelium-agentfacts`), signed through the new
  `GossipAgent::sign_origin`. Behaviour and upgrade: `deprecations.md` §279. Pages: [security](../security.md), the signing
  sections; [owner-signed-records](../owner-signed-records.md), the `facts/` row.
- **Two faults, reproduced first:** a field's signature verified as a document of the same shape; a field of node X, stored at
  node Y's path, was read as Y's where the two hold one key (a copied key file, certified for both).
- **An origin record is the odd one of the three scopes:** `sig::verify` takes the fleet the record states, so a reader inside a
  fleet must compare first. Found while writing the reader, not by a type.
- **Review:** the first text told an outside reader to pin the key *or the fleet id*. The fleet id in an origin record is the
  signer's claim, and the reviewer forged a document and a board under it. Only the key tells who signed; the methods that take the
  stated fleet are now named `…_as_stated`, and the vectors hold another signer's records.
- **A 2.x record says what it is by what it lacks**, a `fleet`. That is what lets the refusal say *upgrade that node* rather
  than *bad signature*.
- The shared vector is written by `tests/fixtures/sig-v3/generate.py`, with OpenSSL and hand-written RFC 8785 text. The Rust test
  holds the served and stored text to it byte for byte, so the SDK suites check what a node serves.
- **Not touched:** trace anchors in `mycelium-reason` and the card feed's own envelope in `examples/coop` share no signing code
  with this crate.
