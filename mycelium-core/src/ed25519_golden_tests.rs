//! **Ed25519 golden vectors** (the ed25519-dalek 2 → 3 upgrade, 2026-12-06): every byte this crate's Ed25519 code
//! produces or accepts, pinned in `tests/fixtures/ed25519/vectors.json`, which was written by ed25519-dalek 2.2.0
//! before the upgrade and is read unchanged after it. Ed25519 is deterministic (RFC 8032 §5.1.6), so a fixed seed and
//! a fixed message give one signature; a dependency upgrade that changed any of these bytes would change what a node
//! writes to disk or puts on the wire, and is caught here.
//!
//! Pinned: the RFC 8032 §7.1 vectors; [`sign_bytes`] over fixed seeds and messages; the verifying key of each seed;
//! the PKCS#8 DER a node key is written in (`issue_node_cert`, `tls issue`), and that a DER written by 2.2.0 reads
//! back; and the acceptance table — which edge-case keys and signatures [`verify_bytes`] (strict) and the lax
//! `Verifier::verify` the companions use accept. A change of acceptance is a behaviour change, not a refactor.

use crate::tls::{sign_bytes, verify_bytes};
use ed25519_dalek::{Signature, SigningKey, Verifier, VerifyingKey};

const FIXTURE: &str = include_str!("../../tests/fixtures/ed25519/vectors.json");

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn unhex(s: &str) -> Vec<u8> {
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap()).collect()
}

/// Compare every computed `(name, hex)` with the fixture; report all mismatches and all missing names at once, with
/// the computed value, so a failure says which site moved. **Both ways** (#915's review, L3): a fixture entry under one
/// of `owned` prefixes that this test did not compute is reported too (`UNCHECKED`), so a pinned vector cannot sit in
/// the file with nothing reading it.
pub(crate) fn check_against_fixture(fixture: &str, owned: &[&str], computed: &[(String, String)]) {
    let pinned: serde_json::Value = serde_json::from_str(fixture).expect("vectors.json parses");
    let mut bad = Vec::new();
    for name in pinned.as_object().expect("vectors.json is an object").keys() {
        if owned.iter().any(|p| name.starts_with(p)) && !computed.iter().any(|(n, _)| n == name) {
            bad.push(format!("UNCHECKED {name}: pinned, but this test computes no such entry"));
        }
    }
    for (name, got) in computed {
        match pinned.get(name).and_then(|v| v.as_str()) {
            Some(want) if want == got => {}
            Some(want) => bad.push(format!("CHANGED {name}: pinned {want}, now {got}")),
            None => bad.push(format!("MISSING \"{name}\": \"{got}\",")),
        }
    }
    assert!(bad.is_empty(), "{} Ed25519 golden vector(s) differ:\n{}", bad.len(), bad.join("\n"));
}

fn seeds() -> [(&'static str, [u8; 32]); 3] {
    [("seed07", [0x07; 32]), ("seed2a", [0x2a; 32]), ("seedseq", core::array::from_fn(|i| i as u8))]
}

fn messages() -> [(&'static str, Vec<u8>); 3] {
    [("empty", Vec::new()), ("mycelium", b"mycelium".to_vec()), ("kib", (0..1024u32).map(|i| (i * 31 % 251) as u8).collect())]
}

/// RFC 8032 §7.1, TEST 1–3: the specification's own answers, so the pins above are not only self-consistent.
#[test]
fn rfc8032_vectors_sign_and_verify() {
    let cases = [
        (
            "9d61b19deffd5a60ba844af492ec2cc44449c5697b326919703bac031cae7f60",
            "d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a",
            "",
            "e5564300c360ac729086e2cc806e828a84877f1eb8e5d974d873e065224901555fb8821590a33bacc61e39701cf9b46bd25bf5f0595bbe24655141438e7a100b",
        ),
        (
            "4ccd089b28ff96da9db6c346ec114e0f5b8a319f35aba624da8cf6ed4fb8a6fb",
            "3d4017c3e843895a92b70aa74d1b7ebc9c982ccf2ec4968cc0cd55f12af4660c",
            "72",
            "92a009a9f0d4cab8720e820b5f642540a2b27b5416503f8fb3762223ebdb69da085ac1e43e15996e458f3613d0f11d8c387b2eaeb4302aeeb00d291612bb0c00",
        ),
        (
            "c5aa8df43f9f837bedb7442f31dcb7b166d38535076f094b85ce3a2e0b4458f7",
            "fc51cd8e6218a1a38da47ed00230f0580816ed13ba3303ac5deb911548908025",
            "af82",
            "6291d657deec24024827e69c3abe01a30ce548a284743a445e3680d7db5ac3ac18ff9b538d16f290ae67f760984dc6594a7c15e9716ed28dc027beceea1ec40a",
        ),
    ];
    for (sk, pk, msg, sig) in cases {
        let key = SigningKey::from_bytes(&unhex(sk).try_into().unwrap());
        assert_eq!(hex(&key.verifying_key().to_bytes()), pk);
        let msg = unhex(msg);
        assert_eq!(hex(&sign_bytes(&key, &msg)), sig);
        assert!(verify_bytes(&unhex(pk).try_into().unwrap(), &msg, &unhex(sig)));
    }
}

/// Signatures, verifying keys and the on-disk PKCS#8 encoding, byte for byte.
#[test]
fn signatures_keys_and_pkcs8_are_byte_identical_to_the_pinned_vectors() {
    use ed25519_dalek::pkcs8::{DecodePrivateKey, EncodePrivateKey};
    let mut out = Vec::new();
    for (sn, seed) in seeds() {
        let key = SigningKey::from_bytes(&seed);
        out.push((format!("core.vk.{sn}"), hex(&key.verifying_key().to_bytes())));
        let der = key.to_pkcs8_der().expect("encodes");
        out.push((format!("core.pkcs8.{sn}"), hex(der.as_bytes())));
        // What 2.2.0 wrote reads back to the same key (an existing `<node>.key.pem` keeps working).
        let pinned: serde_json::Value = serde_json::from_str(FIXTURE).unwrap();
        if let Some(old) = pinned.get(format!("core.pkcs8.{sn}")).and_then(|v| v.as_str()) {
            let back = SigningKey::from_pkcs8_der(&unhex(old)).expect("the pinned DER parses");
            assert_eq!(back.to_bytes(), seed, "{sn}: the pinned PKCS#8 decodes to its seed");
        }
        for (mn, msg) in messages() {
            let sig = sign_bytes(&key, &msg);
            assert!(verify_bytes(&key.verifying_key().to_bytes(), &msg, &sig));
            out.push((format!("core.sign.{sn}.{mn}"), hex(&sig)));
        }
    }
    check_against_fixture(FIXTURE, &["core.vk.", "core.pkcs8.", "core.sign."], &out);
}

/// The acceptance table: for each edge case, `from_bytes` / strict [`verify_bytes`] / lax `Verifier::verify`, as
/// `1`/`0`. Pinned, so a change in what a node (strict) or a companion (lax) accepts is a visible behaviour change.
#[test]
fn the_strict_and_lax_acceptance_table_is_unchanged() {
    // The group order L, little-endian.
    const L: [u8; 32] = [
        0xed, 0xd3, 0xf5, 0x5c, 0x1a, 0x63, 0x12, 0x58, 0xd6, 0x9c, 0xf7, 0xa2, 0xde, 0xf9, 0xde, 0x14, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0x10,
    ];
    let identity: [u8; 32] = core::array::from_fn(|i| u8::from(i == 0));
    let key = SigningKey::from_bytes(&[0x07; 32]);
    let vk = key.verifying_key().to_bytes();
    let msg = b"mycelium acceptance".to_vec();
    let good = sign_bytes(&key, &msg);

    // S + L: the same scalar, non-canonically encoded (malleability).
    let mut s_plus_l = good;
    let mut carry = 0u16;
    for i in 0..32 {
        let v = u16::from(s_plus_l[32 + i]) + u16::from(L[i]) + carry;
        s_plus_l[32 + i] = v as u8;
        carry = v >> 8;
    }
    // A = the identity (small order), R = the identity, S = 0: [S]B = R + [k]A holds for every message.
    let mut small_sig = [0u8; 64];
    small_sig[..32].copy_from_slice(&identity);
    // The identity's non-canonical encoding y = p + 1 (2^255 − 18).
    let mut y_p1 = [0xffu8; 32];
    y_p1[0] = 0xee;
    y_p1[31] = 0x7f;
    // The identity with the sign bit set ("negative zero": x = 0 but the bit says odd).
    let mut neg_zero = identity;
    neg_zero[31] |= 0x80;
    // A tampered message and a tampered signature.
    let mut flipped = good;
    flipped[5] ^= 0x01;

    /// `(name, public key, message, signature)`.
    type Case = (&'static str, [u8; 32], Vec<u8>, [u8; 64]);
    let cases: Vec<Case> = vec![
        ("valid", vk, msg.clone(), good),
        ("tampered_message", vk, b"mycelium acceptancf".to_vec(), good),
        ("tampered_signature", vk, msg.clone(), flipped),
        ("s_plus_l", vk, msg.clone(), s_plus_l),
        ("small_order_key_identity_sig", identity, msg.clone(), small_sig),
        ("noncanonical_identity_key", y_p1, msg.clone(), small_sig),
        ("negative_zero_key", neg_zero, msg.clone(), small_sig),
        ("all_zero_key", [0u8; 32], msg.clone(), small_sig),
    ];
    let mut out = Vec::new();
    for (name, pk, m, sig) in cases {
        let parsed = VerifyingKey::from_bytes(&pk);
        let weak = parsed.as_ref().map(|k| k.is_weak()).unwrap_or(false);
        let lax = parsed.as_ref().map(|k| k.verify(&m, &Signature::from_bytes(&sig)).is_ok()).unwrap_or(false);
        let strict = verify_bytes(&pk, &m, &sig);
        let row = format!("parse={} weak={} strict={} lax={}", u8::from(parsed.is_ok()), u8::from(weak), u8::from(strict), u8::from(lax));
        out.push((format!("core.accept.{name}"), row));
    }
    check_against_fixture(FIXTURE, &["core.accept."], &out);
}

/// Every entry in the fixture belongs to a test that reads it (#915's review, L3): each prefix below is owned by one
/// test, which fails on an entry under it that it does not compute. A new prefix needs an owner before it is pinned.
#[test]
fn every_fixture_entry_has_an_owning_test() {
    const OWNERS: &[&str] = &[
        "core.vk.", "core.pkcs8.", "core.sign.", // signatures_keys_and_pkcs8_are_byte_identical_to_the_pinned_vectors
        "core.accept.",                          // the_strict_and_lax_acceptance_table_is_unchanged
        "root.",                                 // mycelium: ed25519_golden_tests::every_signing_site_signs_the_pinned_bytes
        "commitment.",                           // mycelium-commitment: ed25519_golden
        "agentfacts.",                           // mycelium-agentfacts: ed25519_golden
        "wasm_host.",                            // mycelium-wasm-host: catalog::ed25519_golden
    ];
    let pinned: serde_json::Value = serde_json::from_str(FIXTURE).unwrap();
    let orphans: Vec<&String> = pinned
        .as_object()
        .unwrap()
        .keys()
        .filter(|k| k.as_str() != "_doc" && !OWNERS.iter().any(|p| k.starts_with(p)))
        .collect();
    assert!(orphans.is_empty(), "fixture entries no test owns: {orphans:?}");
}
