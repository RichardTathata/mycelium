//! The signing envelope's tests: the golden vectors (`tests/fixtures/sig-v3/`, signed by OpenSSL), every pair of
//! domains, every changed byte, the hint and the pair, strict Ed25519, and a recorded run.

use super::forge::{self, Forged};
use super::*;
use proptest::prelude::*;
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::Path;

const ED_SEED: [u8; 32] = [7; 32];
const ML_SEED: [u8; 32] = [9; 32];

fn fleet(n: u8) -> FleetId {
    FleetId::from_bytes([n; 32]).unwrap()
}

fn unhex(s: &str) -> Vec<u8> {
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap()).collect()
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn ed_key(seed: [u8; 32]) -> SecretKey {
    SecretKey::ed25519(&SigningKey::from_bytes(&seed))
}

fn pair_key(ed: [u8; 32], ml: [u8; 32]) -> SecretKey {
    SecretKey::pair(&SigningKey::from_bytes(&ed), &ml).unwrap()
}

/// The PKCS#8 form of a P-256 scalar and its point.
fn p256_pkcs8(scalar: &[u8], point: &[u8]) -> Vec<u8> {
    let mut der = unhex("308187020100301306072a8648ce3d020106082a8648ce3d030107046d306b0201010420");
    der.extend_from_slice(scalar);
    der.extend_from_slice(&unhex("a144034200"));
    der.extend_from_slice(point);
    der
}

fn p256_key() -> SecretKey {
    let file = vector_file("grant__decision-consent");
    let secret = unhex(file["secret_hex"]["p256"].as_str().unwrap());
    SecretKey::p256_pkcs8(&p256_pkcs8(&secret, &unb64(&file["public_key"]))).expect("a P-256 key")
}

fn key_for(suite: Suite) -> SecretKey {
    match suite {
        Suite::Ed25519 => ed_key(ED_SEED),
        Suite::P256 => p256_key(),
        Suite::Pair => pair_key(ED_SEED, ML_SEED),
    }
}

/// A registry row as the bytes see it, so a test can walk the whole table.
fn row_context(row: &DomainInfo, id: [u8; 32]) -> Context<'static> {
    let scope_id = if row.scope == ScopeKind::Unscoped { [0; 32] } else { id };
    Context { suite: row.suite.byte(), domain: Cow::Borrowed(row.name), scope_kind: row.scope.byte(), scope_id }
}

// ── The vectors ──────────────────────────────────────────────────────────────────────────────

fn vector_dir() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../tests/fixtures/sig-v3")
}

fn vector_file(stem: &str) -> serde_json::Value {
    serde_json::from_str(&std::fs::read_to_string(vector_dir().join(format!("{stem}.json"))).unwrap()).unwrap()
}

fn vector_files() -> BTreeMap<String, serde_json::Value> {
    let mut out = BTreeMap::new();
    for entry in std::fs::read_dir(vector_dir()).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_some_and(|e| e == "json") {
            let file = vector_file(path.file_stem().unwrap().to_str().unwrap());
            out.insert(file["domain"].as_str().unwrap().to_string(), file);
        }
    }
    out
}

fn unb64(v: &serde_json::Value) -> Vec<u8> {
    use base64::Engine;
    base64::engine::general_purpose::STANDARD.decode(v.as_str().unwrap()).unwrap()
}

fn id32(v: &serde_json::Value) -> [u8; 32] {
    unhex(v.as_str().unwrap()).try_into().unwrap()
}

/// The registry and the generator's own table hold the same names, suites and scopes. A new domain without vectors
/// fails here.
#[test]
fn the_registry_and_the_vectors_agree() {
    let here: BTreeSet<(String, u8, u8)> = registry().iter().map(|r| (r.name.to_string(), r.suite.byte(), r.scope.byte())).collect();
    let there: BTreeSet<(String, u8, u8)> = vector_files()
        .into_iter()
        .filter(|(name, _)| !name.starts_with("app/"))
        .map(|(name, f)| (name, f["suite"].as_u64().unwrap() as u8, f["scope_kind"].as_u64().unwrap() as u8))
        .collect();
    assert_eq!(here, there);
    assert_eq!(here.len(), registry().len(), "a domain name is used once");
}

#[test]
fn the_bytes_the_keys_and_the_signatures_are_the_vectors() {
    for (domain, file) in vector_files() {
        let suite = Suite::from_byte(file["suite"].as_u64().unwrap() as u8).unwrap();
        let context = Context {
            suite: suite.byte(),
            domain: Cow::Owned(domain.clone()),
            scope_kind: file["scope_kind"].as_u64().unwrap() as u8,
            scope_id: id32(&file["scope_id_hex"]),
        };
        let public = PublicKey::from_bytes(suite, &unb64(&file["public_key"])).unwrap();
        assert_eq!(public.id().to_string(), file["key_id_hex"].as_str().unwrap(), "{domain}");
        let secret = |half: &str| -> [u8; 32] { id32(&file["secret_hex"][half]) };
        let key = match suite {
            Suite::Ed25519 => ed_key(secret("ed25519")),
            Suite::P256 => p256_key(),
            Suite::Pair => pair_key(secret("ed25519"), secret("ml-dsa-65")),
        };
        assert_eq!(key.public(), &public, "{domain}: the key the seed makes");
        for vector in file["vectors"].as_array().unwrap() {
            let payload = unhex(vector["payload_hex"].as_str().unwrap());
            assert_eq!(hex(&context.signed_bytes(public.id(), &payload)), vector["signed_bytes_hex"].as_str().unwrap(), "{domain}");
            let theirs = Signature::from_base64(vector["signature"].as_str().unwrap()).unwrap();
            assert_eq!(theirs.to_base64(), vector["signature"].as_str().unwrap());
            let candidates = [public.clone()];
            assert_eq!(verify_in(suite, &context, &candidates, &payload, &theirs), Ok(&public), "{domain}: OpenSSL's signature");
            let ours = sign_in(suite, &context, &key, &payload).unwrap();
            assert_eq!(verify_in(suite, &context, &candidates, &payload, &ours), Ok(&public), "{domain}: our own");
            // Ed25519 is deterministic, alone and as half of a pair; the other two are only verified.
            let same = match suite {
                Suite::Ed25519 => ours == theirs,
                Suite::P256 => true,
                Suite::Pair => ours.bytes[..ED25519_SIG] == theirs.bytes[..ED25519_SIG],
            };
            assert!(same, "{domain}: the Ed25519 signature is reproduced");
        }
    }
}

#[test]
fn every_changed_vector_is_refused_by_the_name_it_states() {
    let mut names = HashSet::new();
    for (domain, file) in vector_files() {
        let suite = Suite::from_byte(file["suite"].as_u64().unwrap() as u8).unwrap();
        let candidates = [PublicKey::from_bytes(suite, &unb64(&file["public_key"])).unwrap()];
        let carried: Vec<Vec<u8>> = file["vectors"].as_array().unwrap().iter().map(|v| unb64(&v["signature"])).collect();
        for case in file["cases"].as_array().unwrap() {
            let context = Context {
                suite: suite.byte(),
                domain: Cow::Owned(case.get("domain").unwrap_or(&file["domain"]).as_str().unwrap().to_string()),
                scope_kind: file["scope_kind"].as_u64().unwrap() as u8,
                scope_id: id32(case.get("scope_id_hex").unwrap_or(&file["scope_id_hex"])),
            };
            let payload = unhex(case.get("payload_hex").unwrap_or(&file["vectors"][0]["payload_hex"]).as_str().unwrap());
            let bytes = match case.get("carried") {
                None => carried[0].clone(),
                Some(pieces) => pieces.as_array().unwrap().iter().flat_map(|p| piece(p, &carried)).collect(),
            };
            let got = Signature::from_bytes(&bytes).and_then(|s| verify_in(suite, &context, &candidates, &payload, &s).map(|_| ()));
            let expect = case["expect"].as_str().unwrap();
            assert_eq!(got.map_err(Refusal::code), Err(expect), "{domain}: {}", case["name"]);
            names.insert(expect.to_string());
        }
    }
    for name in ["key_hint", "pair_half_missing", "pair_half_repeated", "pair_halves_swapped", "pair_ed25519_half", "pair_ml_dsa_half"] {
        assert!(names.contains(name), "no vector is refused as {name}");
    }
}

fn piece(p: &serde_json::Value, carried: &[Vec<u8>]) -> Vec<u8> {
    match p.get("hex") {
        Some(h) => unhex(h.as_str().unwrap()),
        None => {
            let n = |k: &str| p.get(k).map_or(0, |v| v.as_u64().unwrap() as usize);
            carried[n("of")][n("at")..n("at") + n("len")].to_vec()
        }
    }
}

// ── Cross-use ────────────────────────────────────────────────────────────────────────────────

/// For every ordered pair of domains, a signature made in one is refused in the other, under the same key and scope id.
#[test]
fn a_signature_of_one_domain_is_refused_in_every_other() {
    let mut rows = registry().to_vec();
    let app = |name| DomainInfo { name, suite: Suite::Ed25519, scope: ScopeKind::Fleet, judging: KeyJudging::Live };
    rows.extend([app("app/a"), app("app/b")]);
    let keys: Vec<SecretKey> = [Suite::Ed25519, Suite::P256, Suite::Pair].into_iter().map(key_for).collect();
    let all: Vec<PublicKey> = keys.iter().map(|k| k.public().clone()).collect();
    for from in &rows {
        let key = keys.iter().find(|k| k.public().suite() == from.suite).unwrap();
        let signature = sign_in(from.suite, &row_context(from, [5; 32]), key, b"one payload").unwrap();
        for to in &rows {
            let got = verify_in(to.suite, &row_context(to, [5; 32]), &all, b"one payload", &signature).map(|_| ());
            let want = if from.name == to.name {
                Ok(())
            } else if from.suite != to.suite {
                Err(Refusal::SuiteUnexpected)
            } else {
                Err(Refusal::Signature)
            };
            assert_eq!(got, want, "signed as {}, read as {}", from.name, to.name);
        }
    }
}

/// The typed doors, not the table: another fleet, another scope kind over the same 32 bytes, another application name.
#[test]
fn a_signature_of_one_fleet_scope_or_application_is_refused_in_another() {
    let key = ed_key(ED_SEED);
    let keys = [key.public().clone()];
    let (a, b) = (fleet(1), fleet(2));
    let in_a = sign(&domain::IDENTITY_ROLE, a, &key, b"p").unwrap();
    assert_eq!(verify(&domain::IDENTITY_ROLE, a, &keys, b"p", &in_a), Ok(&keys[0]));
    assert_eq!(verify(&domain::IDENTITY_ROLE, b, &keys, b"p", &in_a), Err(Refusal::Signature));
    let from_a = sign(&domain::FACTS_DOCUMENT, OriginFleet(a), &key, b"p").unwrap();
    assert_eq!(verify(&domain::FACTS_DOCUMENT, OriginFleet(a), &keys, b"p", &from_a), Ok(&keys[0]));
    assert_eq!(verify(&domain::FACTS_DOCUMENT, OriginFleet(b), &keys, b"p", &from_a), Err(Refusal::Signature));
    let unscoped = sign(&domain::FEDERATION_CALL, (), &key, b"p").unwrap();
    assert_eq!(verify(&domain::FEDERATION_CALL, (), &keys, b"p", &unscoped), Ok(&keys[0]));
    // Each scope kind over the same name and the same 32 bytes.
    let forged = |scope_kind| Forged { suite: 1, domain: "identity/role", scope_kind, scope_id: [1; 32], key_id: None, payload: b"p" };
    assert_eq!(verify(&domain::IDENTITY_ROLE, a, &keys, b"p", &forged(1).sign(&key)), Ok(&keys[0]), "the forge makes the real form");
    for kind in [0, 2, 3, 255] {
        assert_eq!(verify(&domain::IDENTITY_ROLE, a, &keys, b"p", &forged(kind).sign(&key)), Err(Refusal::Signature), "scope kind {kind}");
    }
    let (x, y) = (AppName::new("x").unwrap(), AppName::new("y").unwrap());
    let app = sign_app(a, &x, &key, b"p").unwrap();
    assert_eq!(verify_app(a, &x, &keys, b"p", &app), Ok(&keys[0]));
    assert_eq!(verify_app(a, &y, &keys, b"p", &app), Err(Refusal::Signature));
    assert_eq!(verify_app(b, &x, &keys, b"p", &app), Err(Refusal::Signature));
}

/// The suite byte of a record only refuses. Relabelled as another suite, with that suite's own valid bytes and a key of
/// it on offer, a record still fails: the domain decides.
#[test]
fn a_records_suite_byte_selects_nothing() {
    for wanted in [Suite::Ed25519, Suite::P256, Suite::Pair] {
        let row = registry().iter().find(|r| r.suite == wanted).unwrap();
        for offered in [Suite::Ed25519, Suite::P256, Suite::Pair].into_iter().filter(|s| *s != wanted) {
            let key = key_for(offered);
            // Signed by the offered suite's key over bytes that name either suite.
            for byte in [wanted.byte(), offered.byte()] {
                let context = row_context(row, [5; 32]);
                let forged = Forged { suite: byte, domain: row.name, scope_kind: context.scope_kind, scope_id: context.scope_id, key_id: None, payload: b"p" };
                let keys = [key.public().clone(), key_for(wanted).public().clone()];
                assert_eq!(verify_in(wanted, &context, &keys, b"p", &forged.sign(&key)), Err(Refusal::SuiteUnexpected));
            }
        }
    }
    // Half of a pair, relabelled as a single signature by the same Ed25519 key.
    let pair = pair_key(ED_SEED, ML_SEED);
    let row = DomainInfo { name: "test/x", suite: Suite::Pair, scope: ScopeKind::Fleet, judging: KeyJudging::Live };
    let signed = sign_in(Suite::Pair, &row_context(&row, [5; 32]), &pair, b"p").unwrap();
    let single = ed_key(ED_SEED);
    let half = forge::carry(Suite::Ed25519, single.public().id().hint(), &signed.bytes[..ED25519_SIG]);
    let as_single = DomainInfo { suite: Suite::Ed25519, ..row };
    assert_eq!(verify_in(Suite::Ed25519, &row_context(&as_single, [5; 32]), &[single.public().clone()], b"p", &half), Err(Refusal::Signature));
}

#[test]
fn a_key_of_another_suite_neither_signs_nor_verifies() {
    let (ed, pair) = (ed_key(ED_SEED), pair_key(ED_SEED, ML_SEED));
    assert_eq!(sign(&domain::IDENTITY_ROLE, fleet(1), &pair, b"p"), Err(SignError::KeyKind));
    assert_eq!(sign(&domain::AUDIT_CHECKPOINT, fleet(1), &ed, b"p"), Err(SignError::KeyKind));
    let signed = sign(&domain::IDENTITY_ROLE, fleet(1), &ed, b"p").unwrap();
    assert_eq!(verify(&domain::IDENTITY_ROLE, fleet(1), &[pair.public().clone()], b"p", &signed), Err(Refusal::KeyKind));
    assert_eq!(verify(&domain::IDENTITY_ROLE, fleet(1), &[], b"p", &signed), Err(Refusal::NoKey));
}

// ── Every byte ───────────────────────────────────────────────────────────────────────────────

/// One byte changed anywhere — in the carried signature, the payload, the domain name, the scope id or the key — is a
/// refusal, for each suite.
#[test]
fn every_single_byte_change_is_refused() {
    for suite in [Suite::Ed25519, Suite::P256, Suite::Pair] {
        let row = registry().iter().find(|r| r.suite == suite).unwrap();
        let context = row_context(row, [5; 32]);
        let key = key_for(suite);
        let keys = [key.public().clone()];
        let payload = b"a short payload".to_vec();
        let signature = sign_in(suite, &context, &key, &payload).unwrap();
        assert!(verify_in(suite, &context, &keys, &payload, &signature).is_ok());

        let carried = signature.to_bytes();
        // Every value of every byte for a single signature; one bit of every byte for the 3 KB of a pair.
        let changes: Vec<u8> = if suite == Suite::Ed25519 { (1..=255).collect() } else { vec![1, 0x80] };
        for at in 0..carried.len() {
            for change in &changes {
                let mut bytes = carried.clone();
                bytes[at] ^= change;
                let got = Signature::from_bytes(&bytes).and_then(|s| verify_in(suite, &context, &keys, &payload, &s).map(|_| ()));
                assert!(got.is_err(), "{suite:?}: byte {at} ^ {change:#x} of the signature");
                if (1..HEADER).contains(&at) {
                    assert_eq!(got, Err(Refusal::KeyHint));
                }
            }
        }
        for at in 0..payload.len() {
            let mut p = payload.clone();
            p[at] ^= 1;
            assert!(verify_in(suite, &context, &keys, &p, &signature).is_err(), "{suite:?}: payload byte {at}");
        }
        for shorter in 0..payload.len() {
            assert!(verify_in(suite, &context, &keys, &payload[..shorter], &signature).is_err());
        }
        for at in 0..32 {
            let mut c = row_context(row, [5; 32]);
            c.scope_id[at] ^= 1;
            assert!(verify_in(suite, &c, &keys, &payload, &signature).is_err(), "{suite:?}: scope id byte {at}");
        }
        for at in 0..row.name.len() {
            let mut name = row.name.as_bytes().to_vec();
            name[at] ^= 1;
            let c = Context { domain: Cow::Owned(String::from_utf8(name).unwrap()), ..row_context(row, [5; 32]) };
            assert!(verify_in(suite, &c, &keys, &payload, &signature).is_err(), "{suite:?}: name byte {at}");
        }
    }
}

/// The key id is inside the signed bytes: a signature over bytes that name another key is refused under the key that
/// made it, although the raw signature is that key's.
#[test]
fn the_signed_bytes_name_the_key() {
    let key = ed_key(ED_SEED);
    let other = ed_key([8; 32]);
    let forged = Forged { suite: 1, domain: "identity/role", scope_kind: 1, scope_id: [1; 32], key_id: Some(*other.public().id().as_bytes()), payload: b"p" };
    let keys = [key.public().clone(), other.public().clone()];
    assert_eq!(verify(&domain::IDENTITY_ROLE, fleet(1), &keys, b"p", &forged.sign(&key)), Err(Refusal::Signature));
}

// ── The hint ─────────────────────────────────────────────────────────────────────────────────

/// A public key whose id begins with `hint`, for a collision nobody has to search for.
fn with_hint(key: &PublicKey, hint: [u8; HINT]) -> PublicKey {
    let mut key = key.clone();
    key.id.0[..HINT].copy_from_slice(&hint);
    key
}

#[test]
fn a_changed_hint_is_refused_though_the_signature_verifies() {
    let (key, other) = (ed_key(ED_SEED), ed_key([8; 32]));
    let keys = [other.public().clone(), key.public().clone()];
    let signed = sign(&domain::IDENTITY_ROLE, fleet(1), &key, b"p").unwrap();
    assert_eq!(verify(&domain::IDENTITY_ROLE, fleet(1), &keys, b"p", &signed), Ok(&keys[1]));
    // The other allowed key's hint, and one that fits no key.
    for hint in [other.public().id().hint(), [0; HINT]] {
        let relabelled = forge::carry(Suite::Ed25519, hint, &signed.bytes);
        let want = if hint == [0; HINT] { Refusal::KeyHint } else { Refusal::Signature };
        assert_eq!(verify(&domain::IDENTITY_ROLE, fleet(1), &keys, b"p", &relabelled), Err(want));
    }
    // Allowed keys decide: the signer's key is not a candidate here, whatever the hint says.
    assert_eq!(verify(&domain::IDENTITY_ROLE, fleet(1), &keys[..1], b"p", &signed), Err(Refusal::KeyHint));
}

/// Several of the author's keys fit one hint: each is tried, whatever the order, and at most [`MAX_KEYS_TRIED`].
#[test]
fn every_key_that_fits_the_hint_is_tried_up_to_the_cap() {
    let hint = [3; HINT];
    let signer = SecretKey { public: with_hint(ed_key(ED_SEED).public(), hint), ..ed_key(ED_SEED) };
    let decoys: Vec<PublicKey> = (100..100 + MAX_KEYS_TRIED as u8).map(|s| with_hint(ed_key([s; 32]).public(), hint)).collect();
    let signed = sign(&domain::IDENTITY_ROLE, fleet(1), &signer, b"p").unwrap();
    let check = |keys: &[PublicKey]| verify(&domain::IDENTITY_ROLE, fleet(1), keys, b"p", &signed).cloned();
    for place in 0..MAX_KEYS_TRIED {
        let mut keys = decoys[1..].to_vec();
        keys.insert(place, signer.public().clone());
        assert_eq!(check(&keys).as_ref(), Ok(signer.public()), "in place {place}");
    }
    let mut keys = decoys.clone();
    assert_eq!(check(&keys), Err(Refusal::Signature));
    keys.push(signer.public().clone());
    assert_eq!(check(&keys), Err(Refusal::TooManyKeys), "the seventeenth");
    // A key listed twice counts once, and keys that do not fit the hint count not at all.
    let mut keys = vec![decoys[0].clone(); 40];
    keys.extend((0..40).map(|s| ed_key([s; 32]).public().clone()));
    keys.push(signer.public().clone());
    assert_eq!(check(&keys).as_ref(), Ok(signer.public()));
}

// ── The pair ─────────────────────────────────────────────────────────────────────────────────

#[test]
fn a_pair_verifies_only_when_both_halves_do_over_the_same_bytes() {
    let key = pair_key(ED_SEED, ML_SEED);
    let keys = [key.public().clone()];
    let signed = |payload: &[u8]| sign(&domain::AUDIT_CHECKPOINT, fleet(1), &key, payload).unwrap().bytes;
    let (a, b) = (signed(b"a"), signed(b"b"));
    let halves = |x: &[u8]| (x[..ED25519_SIG].to_vec(), x[ED25519_SIG..].to_vec());
    let ((ed_a, ml_a), (ed_b, ml_b)) = (halves(&a), halves(&b));
    let read = |parts: &[&[u8]]| {
        let signature = forge::carry(Suite::Pair, key.public().id().hint(), &parts.concat());
        verify(&domain::AUDIT_CHECKPOINT, fleet(1), &keys, b"a", &signature).map(|_| ())
    };
    assert_eq!(read(&[&ed_a, &ml_a]), Ok(()));
    assert_eq!(read(&[&ed_a]), Err(Refusal::PairHalfMissing));
    assert_eq!(read(&[&ml_a]), Err(Refusal::PairHalfMissing));
    assert_eq!(read(&[&ed_a, &ed_a]), Err(Refusal::PairHalfRepeated));
    assert_eq!(read(&[&ml_a, &ml_a]), Err(Refusal::PairHalfRepeated));
    assert_eq!(read(&[&ml_a, &ed_a]), Err(Refusal::PairHalvesSwapped));
    assert_eq!(read(&[&ed_b, &ml_a]), Err(Refusal::PairEd25519Half));
    assert_eq!(read(&[&ed_a, &ml_b]), Err(Refusal::PairMlDsaHalf));
    assert_eq!(read(&[&ed_b, &ml_b]), Err(Refusal::Signature));
    assert_eq!(read(&[&ed_a, &vec![0; ML_DSA_65_SIG]]), Err(Refusal::PairMlDsaHalf), "a missing half padded with zeros");
    assert_eq!(read(&[&[0; ED25519_SIG], &ml_a]), Err(Refusal::PairEd25519Half));
    assert_eq!(read(&[&ed_a, &ml_a, &[0]]), Err(Refusal::SignatureLength));
    assert_eq!(read(&[&a[..PAIR_SIG - 1]]), Err(Refusal::SignatureLength));
}

/// Halves by two holders, each valid under half of the key: the key's id is over both halves, so neither half's bytes
/// are those the pair signed.
#[test]
fn halves_made_under_two_pairs_that_share_a_half_do_not_combine() {
    let (key, other) = (pair_key(ED_SEED, ML_SEED), pair_key(ED_SEED, [10; 32]));
    let theirs = sign(&domain::AUDIT_CHECKPOINT, fleet(1), &other, b"a").unwrap().bytes;
    let ours = sign(&domain::AUDIT_CHECKPOINT, fleet(1), &key, b"a").unwrap().bytes;
    let mixed = [&theirs[..ED25519_SIG], &ours[ED25519_SIG..]].concat();
    let signature = forge::carry(Suite::Pair, key.public().id().hint(), &mixed);
    assert_eq!(verify(&domain::AUDIT_CHECKPOINT, fleet(1), &[key.public().clone()], b"a", &signature), Err(Refusal::PairEd25519Half));
}

// ── Keys, and strict Ed25519 ─────────────────────────────────────────────────────────────────

/// Every encoding of a point of small order, canonical or not, and the non-canonical encodings of other points.
#[test]
fn a_small_order_or_non_canonical_ed25519_key_is_refused() {
    let canonical = [
        "0100000000000000000000000000000000000000000000000000000000000000", // order 1
        "ecffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff7f", // order 2
        "0000000000000000000000000000000000000000000000000000000000000000", // order 4, and its negative
        "0000000000000000000000000000000000000000000000000000000000000080",
        "26e8958fc2b227b045c3f489f2ef98f0d5dfac05d3c63339b13802886d53fc05", // order 8, four of them
        "26e8958fc2b227b045c3f489f2ef98f0d5dfac05d3c63339b13802886d53fc85",
        "c7176a703d4dd84fba3c0b760d10670f2a2053fa2c39ccc64ec7fd7792ac037a",
        "c7176a703d4dd84fba3c0b760d10670f2a2053fa2c39ccc64ec7fd7792ac03fa",
    ];
    for key in canonical {
        assert_eq!(PublicKey::from_bytes(Suite::Ed25519, &unhex(key)), Err(KeyRefused::SmallOrder), "{key}");
        let mut pair = unhex(key);
        pair.extend_from_slice(&[1; ML_DSA_65_KEY]);
        assert_eq!(PublicKey::from_bytes(Suite::Pair, &pair), Err(KeyRefused::SmallOrder), "{key} in a pair");
    }
    // y = p + n for n in 0..19, with either sign bit; and x = 0 with the sign bit set.
    let mut read = 0;
    for n in 0..19u8 {
        for sign in [0, 0x80] {
            let mut key = [0xff; 32];
            key[0] = 0xed + n;
            key[31] = 0x7f | sign;
            assert_eq!(PublicKey::from_bytes(Suite::Ed25519, &key), Err(KeyRefused::Encoding), "p + {n}, sign {sign:#x}");
            read += u8::from(VerifyingKey::from_bytes(&key).is_ok());
        }
    }
    assert!(read > 4, "the library itself reads several of these, so the check above is ours");
    for negative_zero in ["0100000000000000000000000000000000000000000000000000000000000080", "ecffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff"] {
        assert_eq!(PublicKey::from_bytes(Suite::Ed25519, &unhex(negative_zero)), Err(KeyRefused::Encoding));
    }
    assert_eq!(PublicKey::from_bytes(Suite::Ed25519, &[2; 31]), Err(KeyRefused::Length));
}

#[test]
fn ed25519_signatures_are_verified_strictly() {
    // The group order L, little-endian, added to S: the same scalar, not reduced.
    let l = unhex("edd3f55c1a631258d69cf7a2def9de1400000000000000000000000000000010");
    let key = ed_key(ED_SEED);
    let good = forge::raw(&key, b"m");
    let mut plus_l = good.clone();
    let mut carry = 0u16;
    for i in 0..32 {
        let v = u16::from(good[32 + i]) + u16::from(l[i]) + carry;
        plus_l[32 + i] = v as u8;
        carry = v >> 8;
    }
    assert!(ed25519_verify(key.public().as_bytes(), b"m", &good));
    assert!(!ed25519_verify(key.public().as_bytes(), b"m", &plus_l), "S + L");
    // The identity as key and as R with S = 0 satisfies the equation for every message; a lax verifier accepts it.
    let mut identity = [0; 32];
    identity[0] = 1;
    let everything = [identity, [0; 32]].concat();
    #[allow(clippy::disallowed_methods)] // shows what the strict rule refuses
    let lax = ed25519_dalek::Verifier::verify(
        &VerifyingKey::from_bytes(&identity).unwrap(),
        b"any",
        &ed25519_dalek::Signature::from_slice(&everything).unwrap(),
    );
    assert!(lax.is_ok());
    assert!(!ed25519_verify(&identity, b"any", &everything));
}

#[test]
fn a_p256_key_must_be_an_uncompressed_point_on_the_curve() {
    let good = p256_key().public().as_bytes().to_vec();
    let mut off = good.clone();
    off[64] ^= 1;
    assert_eq!(PublicKey::from_bytes(Suite::P256, &off), Err(KeyRefused::Encoding));
    let mut compressed = vec![2 + (good[64] & 1)];
    compressed.extend_from_slice(&good[1..33]);
    assert_eq!(PublicKey::from_bytes(Suite::P256, &compressed), Err(KeyRefused::Length));
    let mut hybrid = good.clone();
    hybrid[0] = 6 + (good[64] & 1);
    assert_eq!(PublicKey::from_bytes(Suite::P256, &hybrid), Err(KeyRefused::Encoding));
    assert_eq!(PublicKey::from_bytes(Suite::P256, &good).unwrap().as_bytes(), good);
}

// ── Carrying ─────────────────────────────────────────────────────────────────────────────────

#[test]
fn a_signature_has_one_text_and_one_binary_form() {
    let key = ed_key(ED_SEED);
    let signed = sign(&domain::IDENTITY_ROLE, fleet(1), &key, b"p").unwrap();
    assert_eq!(signed.to_bytes().len(), HEADER + ED25519_SIG);
    let json = serde_json::to_string(&signed).unwrap();
    assert_eq!(json, format!("\"{}\"", signed.to_base64()));
    assert_eq!(serde_json::from_str::<Signature>(&json).unwrap(), signed);
    let binary = crate::serde_fixint::to_vec(&signed).unwrap();
    assert_eq!(crate::serde_fixint::from_slice::<Signature>(&binary).unwrap(), signed);
    let text = signed.to_base64();
    // 73 bytes end in `==`: four bits of the last character are unused and must be zero.
    let last = text.trim_end_matches('=').len() - 1;
    let respelt: String = text.char_indices().map(|(i, c)| if i == last { char::from(c as u8 + 1) } else { c }).collect();
    for wrong in [text.trim_end_matches('=').to_string(), format!("{text}\n"), respelt, format!(" {text}")] {
        assert_eq!(Signature::from_base64(&wrong), Err(Refusal::Encoding), "{wrong:?}");
    }
    assert_eq!(Signature::from_bytes(&[]), Err(Refusal::SignatureLength));
    assert_eq!(Signature::from_bytes(&vec![3; MAX_SIGNATURE + 1]), Err(Refusal::SignatureLength));
    assert_eq!(Signature::from_base64(&"A".repeat(40_000)), Err(Refusal::SignatureLength));
}

// ── The registry ─────────────────────────────────────────────────────────────────────────────

#[test]
fn the_registrys_names_are_well_formed_and_apart() {
    let mut seen = HashSet::new();
    for name in registry().iter().map(|r| r.name).chain(RESERVED_DOMAIN_NAMES.iter().copied()) {
        assert!(seen.insert(name), "{name} twice, or registered and still reserved");
        assert!(!name.starts_with("app/"), "{name} is an application's");
        assert!((1..=64).contains(&name.len()) && name.bytes().all(|b| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'/' | b'-')), "{name}");
    }
}

#[test]
fn an_application_name_cannot_reach_a_registered_domain() {
    for bad in ["", "A", "a/b", "../identity", "a b", "é", "a\0", "a_b", &"a".repeat(65)] {
        assert_eq!(AppName::new(bad), None, "{bad:?}");
    }
    for good in ["a", "orders.v1", "x-1", &"a".repeat(64)] {
        assert_eq!(AppName::new(good).unwrap().domain(), format!("app/{good}"));
    }
}

#[test]
fn a_fleet_id_of_zeros_is_none() {
    assert_eq!(FleetId::from_bytes([0; 32]), None);
}

// ── Injectivity ──────────────────────────────────────────────────────────────────────────────

/// The fields of one message, as [`read_back`] finds them.
type Fields = (u8, String, u8, [u8; 32], [u8; 32], Vec<u8>);

/// Reads the signed bytes back into their fields: that a reader exists, and that it consumes every byte, is what makes
/// the layout injective.
fn read_back(bytes: &[u8]) -> Option<Fields> {
    let rest = bytes.strip_prefix(PREFIX)?;
    let (&suite, rest) = rest.split_first()?;
    let (&d, rest) = rest.split_first()?;
    let (name, rest) = rest.split_at_checked(d as usize)?;
    let (&kind, rest) = rest.split_first()?;
    let (scope, rest) = rest.split_first_chunk::<32>()?;
    let (key, rest) = rest.split_first_chunk::<32>()?;
    let (n, rest) = rest.split_first_chunk::<8>()?;
    (rest.len() as u64 == u64::from_le_bytes(*n)).then(|| (suite, String::from_utf8(name.to_vec()).unwrap(), kind, *scope, *key, rest.to_vec()))
}

/// Few values for each field, so that two draws often share all but one.
fn fields() -> impl Strategy<Value = Fields> {
    let id = prop_oneof![Just([0u8; 32]), Just([1; 32]), any::<[u8; 32]>()];
    let name = prop_oneof![Just("a".to_string()), Just("aa".to_string()), "[a-z/-]{1,68}"];
    let payload = prop_oneof![Just(vec![]), Just(vec![0]), Just(vec![0, 0]), proptest::collection::vec(any::<u8>(), 0..200)];
    (0..4u8, name, 0..3u8, id.clone(), id, payload)
}

fn lay_out(f: &Fields) -> Vec<u8> {
    Context { suite: f.0, domain: Cow::Borrowed(&f.1), scope_kind: f.2, scope_id: f.3 }.signed_bytes(&KeyId(f.4), &f.5)
}

proptest! {
    #[test]
    fn the_signed_bytes_read_back_to_their_fields(f in fields()) {
        let bytes = lay_out(&f);
        prop_assert_eq!(bytes.len(), 91 + f.1.len() + f.5.len());
        prop_assert!(is_enveloped(&bytes));
        prop_assert_eq!(read_back(&bytes), Some(f));
    }

    #[test]
    fn two_messages_have_the_same_bytes_only_when_they_are_the_same(a in fields(), b in fields()) {
        prop_assert_eq!(a == b, lay_out(&a) == lay_out(&b));
        prop_assert!(!lay_out(&a).starts_with(&lay_out(&b)) || a == b, "no message is the beginning of another");
    }

    #[test]
    fn no_bytes_from_outside_make_the_reader_panic(bytes in proptest::collection::vec(any::<u8>(), 0..200)) {
        if let Ok(s) = Signature::from_bytes(&bytes) {
            prop_assert_eq!(s.to_bytes(), bytes);
        }
    }
}

// ── A recorded run ───────────────────────────────────────────────────────────────────────────

/// ML-DSA and ECDSA draw their randomness inside the backend. A recording holds the signature, a replay returns it, and
/// a replay that signs something else stops.
#[cfg(feature = "sim")]
mod recorded {
    use super::*;
    use crate::sim_seam::{install, take, SimContext};
    use mycelium_sim::{Kernel, Sources};

    fn with(kernel: Kernel) {
        install(SimContext { kernel, sources: Sources::seeded(1, 0), node: "n1".into(), offsets: Default::default() });
    }

    fn sign_both(payload: &[u8]) -> (Signature, Signature) {
        (
            sign(&domain::AUDIT_CHECKPOINT, fleet(1), &key_for(Suite::Pair), payload).unwrap(),
            sign(&domain::GRANT_DECISION_CONSENT, fleet(1), &key_for(Suite::P256), payload).unwrap(),
        )
    }

    #[test]
    fn a_replay_returns_the_recorded_signatures() {
        with(Kernel::recording());
        let recorded = sign_both(b"p");
        let trace = take().unwrap().kernel.trace().clone();
        assert_ne!(sign_both(b"p"), recorded, "signed again, the bytes differ: a replay cannot recompute them");
        with(Kernel::replaying(trace));
        let replayed = sign_both(b"p");
        take();
        assert_eq!(replayed, recorded);
        assert!(verify(&domain::AUDIT_CHECKPOINT, fleet(1), &[key_for(Suite::Pair).public().clone()], b"p", &replayed.0).is_ok());
    }

    #[test]
    #[should_panic(expected = "sig/ml-dsa-65")]
    fn a_replay_that_signs_another_message_stops() {
        with(Kernel::recording());
        sign_both(b"p");
        let trace = take().unwrap().kernel.trace().clone();
        with(Kernel::replaying(trace));
        sign_both(b"q");
    }
}
