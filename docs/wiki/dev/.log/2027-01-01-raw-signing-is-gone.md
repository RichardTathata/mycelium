## [2027-01-01] ingest | nothing signs bytes it is handed

- **`GossipAgent::sign_with_identity` is gone** (§309). A function that signs what it is given makes its caller answer for what the signature says.
- **The three records outside the envelope have a function each** (`mycelium-core/src/unenveloped.rs`): typed fields in, the tag put there by the function. A test for
  each that a record of another kind is refused.
- **Two crates have no private between them.** They are public, hidden from the documentation, and watched: `check-signature-sites.py` fails on a new caller.
- **Left:** `tls::sign_bytes` and `tls::verify_bytes` become private once the role claim is in the envelope.
- Pages: `docs/reference/signatures.md`, `docs/features/signing-envelope.md`, `docs/guide/deprecations.md` §309.
