## [2026-12-26] ingest | the signing envelope, its registry and the signature-sites check

- `mycelium-core/src/sig.rs`: the one place that builds, signs and verifies `mycelium/sig/v3` bytes. No record of the
  substrate uses it yet; an application can (`GossipAgent::sign_app`). Page: [security](../security.md), a new first
  section on signatures with the rules a conversion keeps.
- **ML-DSA-65 is in aws-lc-rs 1.18's stable API**, already compiled by every `tls` build through rustls. The dependency is
  named with no features, so rustls still picks the backend (FIPS or not) and nothing post-quantum is switched on.
- **Its randomness cannot be supplied**, so a recording holds the finished signature and a replay returns it.
- **`disallowed_methods` cannot carry a baseline**: it is all or nothing, and an `allow` at a site hides the next one
  beside it. So the list has a clippy configuration of its own, run with `--force-warn` and counted per file and function.
  An entry of that list is checked only where its crate is loaded; clippy says nothing about it elsewhere.
- **No lint had reached** the root examples, `examples/coop` or `templates/`: the new job is the first, for this one lint.
- Vectors: `tests/fixtures/sig-v3/`, signed by OpenSSL 3.6 with no Mycelium code. CI's Node 20 cannot check ML-DSA, so the
  TypeScript test checks a pair's Ed25519 half there; Rust and Python check both.
