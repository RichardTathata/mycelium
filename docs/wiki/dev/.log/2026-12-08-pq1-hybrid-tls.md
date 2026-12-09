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
- Review round 1 (#940): the provider swap had widened every verifier (aws-lc-rs adds ML-DSA, P-521, ECDSA-SHA512);
  the provider now carries `ring`'s former set, pinned by a test and a P-521 fixture
  (`mycelium-core/tests/fixtures/p521/`). The `mycelium` binary installs the provider in `main`, so its reqwest clients
  are hybrid too. PQ3's blocker corrected: ML-DSA verification exists upstream; issuance (rcgen) and the LAMPS drafts
  remain.
- Review round 2: Mycelium's reqwest clients are native-tls (reqwest's default features), so the rustls process default
  never reached them — the claim corrected, row PQ1b added (a root-store decision). The key loader now refuses keys
  `ring` did not load (P-521, ML-DSA, RSA > 4096), fixtures in `mycelium-core/tests/fixtures/keys/`.
