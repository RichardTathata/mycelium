# Crypto agility — algorithm-tagged signatures and keys, and room for ML-DSA (ADR draft, post-quantum plan PQ2)

**Status:** **draft, proposed 2026-12-08** — not adopted, nothing built. **§3 and §5 are overtaken:** wire 13 is
3.0's, a node speaks no other version beside it, and a signature names its suite in the
[signing envelope](../reference/signatures.md), so there is no dual-accept order. The design row PQ2 of
[`docs/plans/post-quantum.md`](../plans/post-quantum.md); its state is *design*, not *buildable*. It becomes buildable
when the maintainer adopts this record and PQ3's upstream blockers (§7) have a date. Figures marked *estimate* are
arithmetic from the algorithms' published sizes, not measurements; the first PR measures them.

**What this record is for.** PQ1 gave the mesh, the gateway and the federation edge post-quantum *confidentiality in
transit* for sessions that negotiate `X25519MLKEM768`. It changed no signature. Every signature Mycelium makes or
checks — the node identity, the fleet CA, signed KV writes, signed records, capabilities, consent certificates — is
classical (Ed25519; ECDSA P-256 for consent keys), and **the wire and the records cannot say otherwise**: an Ed25519
signature is a bare 64 bytes and a key a bare 32, with the algorithm implied by the field. Moving to a post-quantum or
hybrid signature (PQ3) first needs every signed thing to name its algorithm. That is this record: agility first, the
new algorithm second.

## 1. Context — where a signature or key lives today

The inventory is the first PR's first job; this list is where it starts, from `grep -rlE "\[u8; ?64\]"` over
`mycelium-core/src` and `src` (2026-12-08) and the certificate code:

| Where | What is signed or carried | Today's shape |
|---|---|---|
| `mycelium-core/src/framing.rs` `WireMessage::SignedData` | every KV write frame on a TLS mesh | `signer: u64` (an id hash), `signature: ([u8;32],[u8;32])` |
| `mycelium-core/src/tls.rs` | node and client certificates, the fleet CA, `sign_bytes` / `verify_bytes`, the consent-certificate P-256 path | X.509 (the algorithm *is* named, in the certificate), raw Ed25519 elsewhere |
| `src/agent/client_sig.rs`, `gateway_caller.rs` | a gateway client's signature, a caller context | 64-byte Ed25519 |
| `src/agent/revocation.rs`, `src/agent/mod.rs` (`sys/identity`, proofs) | identity records, key revocations, proofs | 32-byte key, 64-byte signature, in record bodies |
| `src/agent/grant_decision.rs`, `src/mandate/protected.rs` | grant decisions, mandates | 64-byte Ed25519 in record bodies |
| `src/agent/knowledge_keys.rs` | knowledge-layer issuer keys | 32-byte keys |
| `src/capability_config.rs` (`trusted_publishers`, `operator_publishers`); `mycelium-wasm-host/src/{catalog,artifact,librarian}.rs` | publisher keys, signed catalogue entries and artifacts | a pair, Ed25519 and ML-DSA-65, since 3.0.0; a key is named by its id, `pair:<64 hex>`, and a stem refuses any other |
| the audit chain (`compliance`) | one signature per sealed record | Ed25519 |
| companions: `mycelium-py`, `mycelium-ts`, `mycelium-agentfacts`, `mycelium-reason` | client signatures, signed documents, trace anchors | Ed25519; golden vectors pin the bytes (Q5) |

Three places already name an algorithm: the publisher keys above, X.509 certificates (the SPKI and the signature algorithm) and TLS itself. The
domain-tagged signing rule ([wiki § every signature is domain-tagged](../wiki/dev/security.md)) tags the *purpose*, not
the algorithm.

## 2. Decision (proposed) — every signature and key carries an algorithm tag

1. **A one-byte algorithm id** beside every signature and every key that is not inside an X.509 structure:
   `0x01 = Ed25519`, `0x02 = ECDSA P-256 (SHA-256)`, `0x10 = ML-DSA-65`, `0x20 = Ed25519 + ML-DSA-65 composite`
   (the IETF LAMPS composite encoding, §7). Values are assigned in one registry in `mycelium-core` and never reused.
2. **Variable-length signatures and keys on the wire.** `SignedData` gains a tagged signature
   (`alg: u8, signature: Bytes`) in a new variant, so a v12 frame is still read; a key in a record body becomes
   `{alg, key}`. The domain tag stays and is signed over together with the algorithm id, so a signature cannot be
   re-read under another algorithm (an algorithm-substitution guard).
3. **Readers dispatch on the tag and refuse an unknown one** (fail closed, counted) — never a fall-through to Ed25519.
4. **A node's accepted-algorithm set is configuration**, defaulting to what its release can verify; a profile can
   later require a post-quantum or composite signature on a given record family (PQ3), the way `domain_profile`
   requires other things.

**Why tag rather than infer from length.** Ed25519 (64), ECDSA P-256 DER (70–72) and ML-DSA-65 (3309) differ in length
today, but a composite and a future parameter set would not stay distinguishable, and inference is exactly the
ambiguity an algorithm-substitution attack uses.

## 3. Wire v13

The tag changes the KV write frame, so it is a wire version: **v13**, `PREV_WIRE_VERSION = 12`, under the policy at
the top of `mycelium-core/src/framing.rs`. v13 is already the version the anti-entropy authentication item names
([mesh mTLS § not built](../features/mesh-mtls.md)); the two should share one bump if they are built together,
because an authenticated anti-entropy entry is a signed entry and should be born tagged.

## 4. Size budget for ML-DSA-65

ML-DSA-65 (FIPS 204): **signature 3309 bytes, public key 1952 bytes**, against Ed25519's 64 and 32. A composite
Ed25519 + ML-DSA-65 is about 3373 and 1984 bytes (*estimate*; the composite draft's encoding adds a few bytes).

| Surface | Today (*estimate*) | With ML-DSA-65 or composite (*estimate*) | Against the limit |
|---|---|---|---|
| A signed KV write frame (`SignedData`) | value + 64 B signature | value + ~3.3 KB | `MAX_KV_WRITE_BYTES` (10 MiB − 64 KiB, `framing.rs`) is not threatened; **overhead is**: a 100-byte write grows ~30×, and every forwarded copy carries it. The gossip fan-out multiplies it. |
| Anti-entropy | `SyncEntry` carries no signature (unauthenticated today) | if entries are authenticated in v13, ~3.3 KB per entry | the state reply is chunked by bucket (`ANTI_ENTROPY_BUCKETS = 256`, `store.rs`); a bucket's reply grows with its entry count, so the chunking must bound bytes, not only buckets — measure first. |
| A node certificate | ~0.4 KB (Ed25519) | ~5.6 KB (ML-DSA-65 key and CA signature) | a TLS handshake carries the chain and a `CertificateVerify`: ~0.9 KB today, ~15 KB with a two-certificate chain — past TCP's initial congestion window (about 14.6 KB), so **one more round trip per handshake**, and the mesh disables resumption (every reconnect is a full handshake). |
| `sys/identity`, revocations, proofs | 32 B key, 64 B signature per record | ~2 KB key, ~3.3 KB signature | each is replicated to every node; the fleet's identity state grows ~50× per node record. |
| Signed capabilities, catalogue entries | 64 B | ~3.3 KB | small beside a WASM component; read at install. |
| Audit chain | 64 B per record | ~3.3 KB per record | storage and `GET /gateway/audit` pages grow ~10× per record at typical sizes; retention (`audit_prune_to_checkpoint`) budgets bytes. |
| Consensus frames that are signed | 64 B | ~3.3 KB per vote | per slot, N votes; measure against the consensus scale suite before enabling. |

**Proposed rule:** ML-DSA (or the composite) is used **where a signature outlives the session** — the CA, certificates,
identity records, revocations, the audit chain, signed capabilities — and Ed25519 stays for high-rate, short-lived
signatures (each KV write frame, consensus votes) until a measurement says the bytes are affordable. A forged KV write
needs a forged signature *at the time of the write*; a forged root or identity record is forged for as long as it is
trusted. This keeps the budget where the long-term risk is.

## 5. Upgrade order — dual-accept, then require

1. **Release A (v13 readers):** every node reads tagged and untagged forms and still writes untagged Ed25519. Nothing
   changes on the wire a v12 node sees. Counters: signatures read per algorithm.
2. **Release B (tagged writers):** nodes write tagged signatures (still Ed25519). A v12 node is refused at the version
   check, as every wire bump does; the CHANGELOG states the mixed-fleet window.
3. **Release C (new algorithm accepted):** readers accept ML-DSA-65 and the composite; writers may emit them for the
   long-lived families of §4, by configuration.
4. **Release D (required, by profile):** a profile can require them on a family; the global default does not flip in
   the same release (the project's refusal-after-a-counter pattern).

## 6. Re-signing long-lived records

A tag does not make an old record post-quantum. Records that live longer than a release — the CA and its succession
records (I2), certificates, `sys/identity` and proofs, revocations, signed capabilities and catalogue entries, the audit
chain's checkpoints — need a **re-signing pass** under the new algorithm: a CA succession (I2's mechanism) to a composite
CA, certificates re-issued, identity records re-sealed (Phase 3b's sealed record), revocations re-signed by their
authority, the catalogue re-published. The audit chain is not re-signed record by record: a checkpoint signed under the
new algorithm vouches for the chain up to it. Each needs its own row once PQ3 is buildable.

## 7. Companions and golden vectors

`mycelium-py` and `mycelium-ts` sign as gateway clients; `mycelium-agentfacts` signs documents; `mycelium-reason` anchors
traces. Each must read and write the tag in the release that makes it required for them, and the **cross-language
golden vectors (design-time tooling Q5)** must carry tagged signatures for every algorithm id before any SDK ships one.
Library availability for ML-DSA in Python and TypeScript is an input to PQ3's schedule, not assumed here.

## 8. Not decided here

- **The post-quantum algorithm itself** — ML-DSA-65 alone, the composite, or SLH-DSA for a long-lived root CA: PQ3,
  blocked on composite certificate issuance in rcgen (0.14.12 issues ML-DSA alone) and the IETF LAMPS composite-signature drafts. Verification is
  already there (rustls-webpki 0.103.16 and the aws-lc-rs provider verify ML-DSA); PQ1 keeps it out of the accepted
  set, and PQ3 enables it deliberately.
- **Keys outside Mycelium's control:** consent keys (ECDSA P-256, held in a Secure Enclave or another platform
  authenticator) and an OIDC IdP's token-signing algorithm. Mycelium can only accept what those parties produce; the tag
  lets it name and, by profile, refuse them.
- **Whether the KV write frame ever moves** off Ed25519 (§4's rule), which waits for a measurement.

## 9. What this record does not claim

After PQ1, Mycelium has post-quantum confidentiality in transit for sessions that negotiate the hybrid group. Identity,
authority and signatures remain classical until PQ3. This record designs the agility PQ3 needs; it changes nothing that
runs.
