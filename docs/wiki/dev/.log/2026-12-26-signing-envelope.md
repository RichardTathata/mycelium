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
- **After review:** P-256 has two values of `s` that verify, so the low one is made and the other refused; an Ed25519 key
  with a part of small order is refused when read. The public functions are tied to OpenSSL's vectors, scope by scope: a
  function that writes the wrong scope agrees with itself, so signing and verifying a record is not a test of it.
- **Clippy matches a method by its trait**, so each trait of the `signature` crate is a line of its own in the list, and so
  is every digest, algorithm and context form of ring and aws-lc-rs. `rcgen` 0.14 added one: `KeyPair`, which holds the CA key, signs any
  bytes through `rcgen::SigningKey`. The self-test plants eighteen.
