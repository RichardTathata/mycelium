## [2026-12-08] ingest | post-quantum plan PQ1: hybrid X25519MLKEM768 on every TLS path

- New plan `docs/plans/post-quantum.md` (PQ1 built, PQ2 design — ADR draft `docs/design/crypto-agility.md`, PQ3
  blocked); watch row W5 → `plan`.
- Every rustls config is built on `mycelium_core::tls::crypto_provider()` (aws-lc-rs, `X25519MLKEM768` first), never the
  process default: the mesh, the gateway (both certificate paths), the bulk fetch client, the federation pinned client.
  `ensure_crypto_provider` installs it (was `ring`) only if no default is installed. Classical peers connect on X25519.
- Found on the way: aws-lc-rs was already compiled in the minimal `mycelium-core --features tls` build (tokio-rustls's
  default features), so both providers were compiled before PQ1; the change adds no crate.
- The claim kept exact: confidentiality in transit only; identity and signatures classical until PQ3.
- Pages: `security.md` (new section, the rule and its grep), `dev.md` (folder note).
