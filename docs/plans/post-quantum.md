# Post-quantum cryptography — hybrid key exchange now, crypto agility designed, hybrid signatures blocked

**Status:** agreed with the maintainer on 2026-12-08 (rev 0.1). Three rows: **PQ1** (hybrid `X25519MLKEM768` key
exchange on every TLS path) is built in this file's first PR; **PQ2** (crypto agility: algorithm-tagged signatures and
keys, wire v13) is *design* — an ADR draft, [`docs/design/crypto-agility.md`](../design/crypto-agility.md), not
buildable; **PQ3** (hybrid Ed25519 + ML-DSA-65 signatures) is *blocked* upstream. It turns the Rust ecosystem watch's
row [W5](rust-ecosystem-watch.md#w5-hybrid-post-quantum-key-exchange-in-tls) into plan rows. The ids PQ1–PQ3 were
unused in `docs/` when this plan was written; the scope was read on `main` at `580dcb50`.

## 0 · The claim, exactly

**After PQ1, Mycelium has post-quantum *confidentiality in transit* for sessions that negotiate the hybrid group.**
A session recorded today between two PQ1 nodes (or a PQ1 gateway and a client that offers the group) cannot be
decrypted later by a quantum adversary through its key exchange. **Identity, authority and signatures remain classical**
(Ed25519 for nodes, the fleet CA, signed writes and records; ECDSA P-256 for consent keys) until PQ3: a quantum adversary
able to forge Ed25519 could impersonate a node or forge a record, and PQ1 does nothing about that. A session with a
classical-only peer negotiates X25519 and has no post-quantum property. No page says Mycelium is "post-quantum secure",
and none may.

## 1 · Decisions (taken 2026-12-08, in PQ1's PR; D9 and the revised D5–D7 from its review, rounds 1 and 2)

| # | Decision | Taken |
|---|---|---|
| D1 | The provider | **rustls's aws-lc-rs provider**, with `X25519MLKEM768` moved to the front of its groups (`mycelium_core::tls::crypto_provider`). `ring`'s provider has no ML-KEM. aws-lc-rs was already compiled into every `tls` build (tokio-rustls's default features), so no new C build. |
| D2 | Explicit provider, not the process default | **Every config Mycelium builds names the provider** (`builder_with_provider`). The node promises its peers a key-exchange floor; who installed the process default first — an embedder, a dependency — is not a party to that promise and should not lower it. Before PQ1 the mesh and gateway configs read the process default. |
| D3 | The process default | **Still installed if none is** (`ensure_crypto_provider`), now with D1's provider instead of `ring`, so an embedder's `ClientConfig::builder()` that relied on Mycelium's install keeps working. A host that installed its own first keeps it; Mycelium never overwrites it. |
| D4 | Classical peers | **Accepted.** X25519, P-256 and P-384 stay offered after the hybrid group; a pre-PQ1 node or a classical HTTP client connects on X25519. The wire is unchanged (v12). A mode that *requires* the hybrid group is not built (a later profile decision, after a counter shows how many sessions are classical). |
| D5 | A `ring` opt-out feature | **Not built.** Cargo features unify across the graph, so any crate in an embedder's tree could enable it and silently lower every node's floor — the outcome D2 exists to prevent. `ring` is no longer the provider Mycelium's configs use; it stays a *crate* (rcgen needs it; the consent key's P-256 signing, the erasure helper's AES-GCM and one SHA-256 digest call it directly), and rustls's `ring` provider is still compiled in a build with reqwest (`rustls-tls-manual-roots`, reqwest's own fallback). |
| D6 | FIPS or another provider | An embedder that enables rustls's `fips` feature gets aws-lc-rs's FIPS groups; `X25519MLKEM768` is among them (ML-KEM first, SP 800-56C), so it stays offered first. **X25519 is not**: a pre-PQ1 peer (which offers an X25519 key share first) then reaches P-256 through a HelloRetryRequest, one more round trip. And a `fips` build does not make Mycelium FIPS-validated: its direct `ring` uses (the consent key's P-256 signing, the erasure helper's AES-GCM, one SHA-256 digest) are not FIPS-module code. An **embedder-supplied provider** (an HSM, a different library) is *not built*: there is no field for it. The `#[non_exhaustive]` `TlsConfig` (§109) can take one later without a source break. |
| D7 | Clients other code builds | **Outside PQ1's promise.** Mycelium's reqwest clients — the `mycelium` CLI's calls to its fleet's own gateway (`declare`, `dev consent`, which carry `cap:write` / `llm:write` bearers) and a node's LLM, A2A, MCP-bridge, egress and OIDC clients — run on reqwest's **default backend, native-tls** (`Cargo.toml` leaves reqwest's default features on): OpenSSL on Linux, Security.framework on macOS. Their key exchange is that library's: OpenSSL 3.5 and later offers ML-KEM hybrids by default, older OpenSSL (the release image's Debian bookworm ships 3.0) and native-tls's Security.framework path do not. The rustls process default never reaches them. Making them hybrid is row [PQ1b](#pq1b). `install_process_default` (which `main` calls) is an embedder helper: it gives a rustls client that reads the process default — a `ClientConfig::builder()`, a reqwest client on its rustls backend — the hybrid provider; harmless in the binary, it does not touch native-tls. Also outside: the `skillrunner` binary (`src/bin/skillrunner`), the wasm host's blob and object-store fetches, companion crates' clients. |
| D8 | A negotiated-group counter | **Not built in PQ1's PR**: counting needs a hook at each of the three handshake sites (the mesh's accept and dial, the gateway's listener), which PR #939 is changing at the same time, and a `SystemStats` field (a struct-literal break). A follow-up row, before any D4 refusal. |
| D9 | The signatures a node verifies, and the keys it signs with | **Exactly `ring`'s former sets.** Verification: `CLASSICAL_SIGNATURE_ALGORITHMS` — aws-lc-rs's own list adds ML-DSA-44/65/87, ECDSA P-521 and P-256/P-384 with SHA-512, which the provider swap would otherwise have accepted silently on every verifier (#940's review, round 1). Signing keys: the provider's `key_provider` refuses at load any key that cannot sign with one of those schemes (P-521, ML-DSA) and RSA outside `ring`'s 2048–4096 bits (the verification set keeps RSA at 2048–8192 bits because `ring` did: it verified RSA signatures up to 8192 bits but loaded signing keys only up to 4096) — aws-lc-rs loads all of them, so an operator's gateway would have started and failed at handshake (round 2). PQ1 changes key exchange only; PQ3 widens both deliberately. |

## 2 · The rows

<a id="pq1"></a>

### PQ1 · Hybrid `X25519MLKEM768` key exchange on the mesh, the gateway, the bulk fetch and the federation edge

**State:** *built* (#940, merged as `58ea6aaf`; `main`'s CI green), released in v2.42.0; each promise's code and test
checked present by the v2.42.0 release's §5b read. Closes when an independent reviewer has checked each promise
below against the code and the test (verification policy rule 2).

**Promises**, each with where it is delivered:

1. **The mesh negotiates `X25519MLKEM768`, both ways**, between two PQ1 nodes —
   `build_rustls_configs` in `mycelium-core/src/tls.rs` builds the server config, the client config and both
   certificate verifiers on `crypto_provider()`; test `tls::provider::tests::the_mesh_negotiates_the_hybrid_group_both_ways`.
2. **The gateway negotiates it on both certificate paths** (the node's own certificate, resolved live; an operator's
   PEM pair) with a client that offers it — `live_gateway_server_config`, `gateway_server_config_from_pem`, and the
   gateway signing key loaded through the provider's `key_provider`; test
   `tls::provider::tests::the_gateway_negotiates_the_hybrid_group_on_both_certificate_paths`.
3. **The bulk fetch client negotiates it** with a peer's gateway — `bulk_tls_client_config`, `install_bulk_trust` and
   `check_bulk_trust` in `src/agent/bulk.rs`; test `agent::bulk::tests::the_bulk_fetch_client_negotiates_the_hybrid_group`.
4. **The federation edge's pinned client negotiates it** with a partner gateway — `pinned_client_config` in
   `src/federation/pinning.rs`; test `federation::pinning::tests::the_pinned_client_negotiates_the_hybrid_group`.
5. **A classical-only peer still connects, on X25519**: a pre-PQ1 node (`ring`'s provider) dialling a PQ1 node and
   accepting from one, and a classical HTTP client at the gateway — test
   `tls::provider::tests::a_classical_only_peer_still_connects_on_x25519`.
6. **An embedder's classical process default does not lower the node's key exchange**, and the node leaves that
   default as it was — test `an_embedders_classical_process_default_does_not_lower_the_nodes_key_exchange`
   (`mycelium-core/tests/tls_process_default.rs`, its own process).
7. **Every direct `ring` use on a TLS path follows the provider** — the enumeration in the PR body (the grep and every
   hit, classified). What stays on `ring`: signature and AEAD code outside TLS (`consent_key.rs`, `erasure.rs`, the
   P-256 verify and SHA-256 digest in `tls.rs`), and test-only constructions of a pre-PQ1 peer; on the key-load path,
   `rsa_loads_on_ring` (`tls/provider.rs`), which only asks whether `ring` would parse an RSA key (D9's bound); and the
   test-build P-256 signer `sign_consent_p256_in_test_build`.
8. **The identity, revocation and removal handshake tests pass under the new provider** — the `tls.rs` suites
   (`ca_race_tests`, `succession_tests`, the revoked-key and removed-member handshakes) and `lib_tests.rs`'s
   `a_revoked_keys_certificate_is_refused_at_a_peers_handshake`, run in CI's TLS lines.
9. **The claim stays exact** (§0) on every page this PR touches: the CHANGELOG, `deprecations.md` §205, the mesh mTLS,
   gateway TLS and federation feature pages, the gateway TLS runbook, the guide's security chapter and the wiki.
10. **The verification set is unchanged from `ring`'s**, on every config and verifier (the provider carries it) — test
    `every_verifier_accepts_exactly_rings_former_signature_algorithms` (entry for entry against `ring`'s list) and
    `a_p521_chain_is_refused_as_it_was_on_ring` (a server-certificate and a client-certificate check, and a handshake
    each way, refuse a P-521 / ECDSA-SHA512 chain). Seen failing first on the PR's first head (576b7930): the chain was
    accepted.
11. **`install_process_default` installs the provider where no default is installed, and never replaces one** — tests
    `mycelium-core/tests/tls_install_default.rs` (its own process) and the helper's `false` in
    `tls_process_default.rs`. It promises nothing about the binary's reqwest clients (D7, [PQ1b](#pq1b)).
12. **A signing key `ring` did not load is refused at load** (P-521, ML-DSA, RSA above 4096 bits), on every load path
    (the provider's `key_provider`), and the keys `ring` loaded still load — tests
    `a_signing_key_ring_did_not_load_is_refused_at_load` and `the_signing_keys_ring_loaded_still_load`. Seen failing
    first on 9124d0c7: the P-521 key loaded.

**Seen failing first:** promises 1, 2 and 6 on the configs before PQ1 (each read `X25519`); 3 and 4 with the bulk
and federation clients restored to `ring` (each read `X25519`). The record is in the PR body.

**Not built:** D4's required-hybrid mode, D6's embedder-supplied provider, D8's counter, [PQ1b](#pq1b); D7's clients are
outside the promise.

<a id="pq1b"></a>

### PQ1b · Hybrid key exchange on Mycelium's own reqwest clients

**State (2026-12-08):** *buildable after a decision* — the root-store choice below, a dependency decision for the
maintainer. Found in PQ1's review (round 2).

**What today lacks.** reqwest's default backend is native-tls, so these clients' key exchange is the platform
library's, not `crypto_provider()`'s:

- the `mycelium` CLI's clients to its fleet's own gateway: `src/declare.rs` (the declare loop's client, `cap:write`)
  and `src/dev_consent.rs` (`llm:write`);
- a node's outbound clients: `src/agent/llm.rs`, `src/agent/a2a.rs`, `src/agent/mcp.rs` (and the declared MCP bridge),
  `src/agent/egress_client.rs`, and the OIDC discovery and JWKS fetch.

**What it would do.** Build each on `reqwest::ClientBuilder::use_preconfigured_tls` over a rustls `ClientConfig` made on
`crypto_provider()`, as the bulk fetch and the federation edge already are, keeping each client's own redirect, timeout
and egress-gate settings.

**The decision it needs: which roots** a client to a third party trusts once it no longer uses the platform's.
- `webpki-roots`: Mozilla's set compiled in. Reproducible, but updated only by a release.
- `rustls-native-certs`: the OS store, read at start. It follows the host's trust, as native-tls does today.
- Operator-supplied roots only: explicit, but a change of configuration for every deployment.
- The gateway-facing CLI clients could instead trust the fleet CA (or `bulk_ca_pem_path`), as the bulk fetch does.

Each choice adds or drops a dependency, and turning off reqwest's `default-tls` changes every embedder's build.
Promises are to be written when the choice is made.

<a id="pq2"></a>

### PQ2 · Crypto agility: algorithm-tagged signatures and keys, wire v13

**State (2026-12-08):** *design*, not buildable. The ADR draft is
[`docs/design/crypto-agility.md`](../design/crypto-agility.md) (status: proposed). Buildable once the maintainer adopts
it; its first PR would be the inventory and the v13 readers.

**What it would promise** (to be closed on evidence when built):

1. Every signature and every key outside an X.509 structure carries a one-byte algorithm id, signed over with the
   domain tag; an unknown id is refused, fail closed, and counted.
2. Wire v13 (`PREV_WIRE_VERSION = 12`) carries a tagged signature in the KV write frame, read beside v12's.
3. A size budget for ML-DSA-65 (signature 3309 B, public key 1952 B) measured against `MAX_KV_WRITE_BYTES`, the
   anti-entropy reply's chunking, the handshake's certificate flight and the signed capabilities, before any writer emits
   one; the ADR's §4 holds the estimates the measurement replaces.
4. An upgrade order with dual-accept: readers first, tagged writers next, the new algorithm accepted, then required by
   profile — never the global default in the same release.
5. A re-signing pass for long-lived records: the CA (by I2's succession), certificates, identity records and proofs,
   revocations, the catalogue, the audit chain's checkpoints.
6. The companions (`mycelium-py`, `mycelium-ts`, `mycelium-agentfacts`, `mycelium-reason`) read and write the tag, and
   Q5's cross-language golden vectors carry every algorithm id before an SDK ships one.

<a id="pq3"></a>

### PQ3 · Hybrid Ed25519 + ML-DSA-65 signatures

**State (2026-12-08):** *blocked*. Needs PQ2 built, and upstream:

- **Composite certificate issuance in rcgen** (checked 2026-12-26 against rcgen 0.14.12 in `Cargo.lock`). It signs certificates
  with ML-DSA-44/65/87 alone, behind its `aws_lc_rs` feature, which Mycelium does not enable (`ring` is the backend); it
  has no Ed25519 + ML-DSA composite. *Verification* is not the
  blocker: rustls-webpki 0.103.16 and rustls 0.23.46's aws-lc-rs provider already verify ML-DSA-44/65/87; PQ1 keeps
  them out of Mycelium's verification set (D9), and PQ3 enables them deliberately when it is built.
- **The IETF LAMPS composite-signature drafts** (Ed25519 + ML-DSA-65 composites for X.509), not yet an RFC: Mycelium
  should not mint certificates in an encoding that may change.

**What it would do:** composite Ed25519 + ML-DSA-65 signatures for the long-lived families PQ2's §4 names (the fleet CA,
certificates, identity records, revocations, signed capabilities, the audit chain's checkpoints), Ed25519 alone kept for
high-rate short-lived signatures until measured. **SLH-DSA** (FIPS 205; hash-based, larger and slower, with no lattice
assumption) is considered for a long-lived root CA, whose signatures are few and whose life is longest.

**Outside Mycelium's control**, named so no row claims them:

- **Consent keys** are ECDSA P-256 because that is what a Secure Enclave and other platform authenticators hold
  (identity-and-lifecycle I7); they move when the platforms offer a post-quantum key.
- **An OIDC IdP's token-signing algorithm** is the IdP's choice; Mycelium verifies what it is given (RS256 / ES256
  today, `jsonwebtoken`), and can only refuse, by profile, once PQ2's tag exists.

## 3 · Where the rows ride

PQ1 changes no public type, no configuration and no wire byte; it changes the provider (a behaviour change for an
embedder, `deprecations.md` §205) and so rides in v2.42.0. PQ2 and PQ3 ride nowhere until they are buildable.
