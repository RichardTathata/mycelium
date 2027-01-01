//! **Certificate golden vectors**: the exact DER of every certificate shape this crate issues, and the exact text of each
//! key file, over fixed keys, serials and times, in `tests/fixtures/certs/`. Every certificate is signed with Ed25519
//! (RFC 8032 §5.1.6), which is deterministic, so a change that moves one byte fails here, by name.
//!
//! - `fleet/`, `successor/`: two CA directories as the issuing code writes them — a first CA (`tls ca`, or a development
//!   node's own) and its successor at generation 1. **Test keys**: published here, so never a trust anchor for anything.
//! - `node.key.pem`: a node's key file.
//! - `certs.json`: the certificates issued under `fleet/` (one under the successor), name → DER in hex.
//! - `2x/`: what 2.46 wrote, and an operator's own CA made with openssl. None of it is read as a 3.0 file:
//!   `tests/fleet_profile.rs` refuses each at every function that reads one, and here none of its certificates is
//!   accepted.
//!
//! The gateway's HTTPS certificate is no shape of its own: with `gateway_tls` and no operator PEM it is the node's
//! certificate, asserted below; an operator's PEM pair is read, never issued.

use super::imp::{build_rustls_configs, client_cert_under, consent_cert_under, node_cert_under, self_signed_ca, CaKey};
use super::key_file::PairKey;
use super::{ConsentGrade, FleetProfileError, NodeTls};
use crate::config::TlsConfig;
use crate::node_id::NodeId;
use crate::removal::RemovedSet;
use crate::sig::FleetId;
use ed25519_dalek::SigningKey;
use rustls::pki_types::{pem::PemObject, CertificateDer};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use zeroize::Zeroizing;

const CERTS: &str = include_str!("../../tests/fixtures/certs/certs.json");
const NODE_KEY: &str = include_str!("../../tests/fixtures/certs/node.key.pem");
/// `(directory, ca-cert.pem, ca-key.pem, generation, the seeds of its two keys)`.
type CaFixture = (&'static str, &'static str, &'static str, u64, [u8; 2]);
const CAS: [CaFixture; 2] = [
    ("fleet", include_str!("../../tests/fixtures/certs/fleet/ca-cert.pem"), include_str!("../../tests/fixtures/certs/fleet/ca-key.pem"), 0, [0x11, 0x12]),
    ("successor", include_str!("../../tests/fixtures/certs/successor/ca-cert.pem"), include_str!("../../tests/fixtures/certs/successor/ca-key.pem"), 1, [0x21, 0x22]),
];
/// The id of the fleet `fleet/` founds. Computed from its two public keys with openssl alone too.
const FLEET: &str = "d2791bdb95db34ae1ab5e2cba82044fc113ac4f7509f4d2270dbe54bb84119fb";
/// 2.46's CAs and an operator's own.
const OLD_CAS: [(&str, &str); 4] = [
    ("node-own", include_str!("../../tests/fixtures/certs/2x/node-own/ca-cert.pem")),
    ("fleet", include_str!("../../tests/fixtures/certs/2x/fleet/ca-cert.pem")),
    ("successor", include_str!("../../tests/fixtures/certs/2x/successor/ca-cert.pem")),
    ("operator-rsa", include_str!("../../tests/fixtures/certs/2x/operator-rsa/ca-cert.pem")),
];
const OLD_CERTS: &str = include_str!("../../tests/fixtures/certs/2x/certs.json");
/// The issuance time every ordinary golden carries in its serial: 2025-12-26T00:00:00Z.
const ISSUED_MS: u64 = 1_766_707_200_000;
const NODE_SEED: [u8; 32] = [0x07; 32];
const CLIENT_SEED: [u8; 32] = [0x2a; 32];
/// P-256's base point, uncompressed: a fixed point on the curve.
const POINT: &str = "046b17d1f2e12c4247f8bce6e563a440f277037d812deb33a0f4a13945d898c2964fe342e2fe1a7f9b8ee7eb4a7c0f9e162bce33576b315ececbb6406837bf51f5";

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn unhex(s: &str) -> Vec<u8> {
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap()).collect()
}

fn point() -> [u8; 65] {
    unhex(POINT).try_into().unwrap()
}

fn public(seed: [u8; 32]) -> [u8; 32] {
    SigningKey::from_bytes(&seed).verifying_key().to_bytes()
}

fn pair(ed25519: u8, ml_dsa: u8) -> PairKey {
    PairKey::from_seeds(SigningKey::from_bytes(&[ed25519; 32]), Zeroizing::new([ml_dsa; 32])).unwrap()
}

fn der(pem: &str) -> Vec<u8> {
    CertificateDer::from_pem_slice(pem.as_bytes()).unwrap().as_ref().to_vec()
}

/// A fixture CA: its certificate's DER and its key, each read from its file.
fn ca(name: &str) -> (Vec<u8>, CaKey) {
    let (_, cert, key, ..) = CAS.into_iter().find(|c| c.0 == name).unwrap();
    (der(cert), CaKey::new(PairKey::parse(key.as_bytes()).unwrap()).unwrap())
}

/// The pinned certificate `name`.
fn pinned(name: &str) -> Vec<u8> {
    let all: serde_json::Value = serde_json::from_str(CERTS).unwrap();
    unhex(all[name].as_str().unwrap_or_else(|| panic!("certs.json pins {name}")))
}

/// 2099-01-01, the end of every certificate among the fixtures but one.
const ENDS_MS: u64 = 4_070_908_800_000;

fn node_id() -> NodeId {
    NodeId::new("127.0.0.1", 9000).unwrap()
}

/// **Both CA shapes, and the key files, are the bytes on disk**: made again over each fixture's seeds, the certificate
/// and the key file are the files' own text; the profile reads back, and the successor carries the first CA's fleet id.
#[test]
fn each_ca_certificate_and_key_file_is_byte_for_byte_the_fixture() {
    let mut fleet: Option<FleetId> = None;
    for (name, cert_pem, key_pem, generation, [ed25519, ml_dsa]) in CAS {
        let key = CaKey::new(pair(ed25519, ml_dsa)).unwrap();
        let made = self_signed_ca(fleet, generation, &key, ENDS_MS).unwrap();
        assert_eq!(super::imp::cert_der_to_pem(made.as_ref()), cert_pem, "{name}: ca-cert.pem");
        assert_eq!(key.pair.to_pem().unwrap().as_str(), key_pem, "{name}: ca-key.pem");
        let read = super::fleet_profile(&der(cert_pem)).unwrap();
        assert_eq!((read.fleet.to_string().as_str(), read.generation), (FLEET, generation), "{name}");
        assert_eq!(&read.key, ca(name).1.pair.secret().public(), "{name}: the certificate's keys are the key file's");
        fleet = Some(read.fleet);
    }
    assert_eq!(pair(NODE_SEED[0], 0x08).to_pem().unwrap().as_str(), NODE_KEY, "a node's key file");
}

/// **The marker's OID and its encoding, pinned** (`docs/reference/oid-arcs.md`): a certificate that carries it cannot be
/// recalled, so neither ever changes.
#[test]
fn the_fleet_profile_oid_and_its_encoding_are_pinned() {
    assert_eq!(super::FLEET_PROFILE_OID, &[1, 3, 6, 1, 4, 1, 67762, 2, 2]);
    assert_eq!(super::fleet_profile_oid_der(), [0x2B, 0x06, 0x01, 0x04, 0x01, 0x84, 0x91, 0x32, 0x02, 0x02]);
    let key = ca("fleet").1;
    let public = key.pair.secret().public();
    let value = super::fleet_profile_extension_der(&super::first_fleet_id(public).unwrap(), public).unwrap();
    assert_eq!(hex(&value[..9]), "308207c90201030420", "SEQUENCE, INTEGER 3, OCTET STRING (32)");
    assert_eq!(hex(&value[9..41]), FLEET);
    assert_eq!(hex(&value[41..45]), "048207a0", "OCTET STRING (1952)");
    assert_eq!(&value[45..], &public.as_bytes()[32..], "the ML-DSA-65 key, and nothing after it");
}

/// **The first-issue extension's OID and its encoding, pinned** (`docs/reference/oid-arcs.md`), and read back only in that
/// form, once, and no later than the certificate's own issue.
#[test]
fn the_first_issue_oid_and_its_encoding_are_pinned() {
    assert_eq!(super::FIRST_ISSUED_OID, &[1, 3, 6, 1, 4, 1, 67762, 3, 1]);
    assert_eq!(super::oid_der(super::FIRST_ISSUED_OID), [0x2B, 0x06, 0x01, 0x04, 0x01, 0x84, 0x91, 0x32, 0x03, 0x01]);
    assert_eq!(hex(&super::der_u64_bytes(ISSUED_MS)), "0206019b57f48000");
    for n in [0, 0x7f, 0x80, 0xffff, u64::MAX] {
        assert_eq!(super::der_u64(&super::der_u64_bytes(n)), Some(n));
    }
    for (what, bytes) in [
        ("a longer form", vec![0x02, 2, 0, 1]), ("a negative one", vec![0x02, 1, 0x80]), ("something after it", vec![0x02, 1, 1, 0]),
        ("nothing in it", vec![0x02, 0]), ("more than 64 bits", vec![0x02, 9, 1, 0, 0, 0, 0, 0, 0, 0, 0]), ("another type", vec![0x04, 1, 1]),
    ] {
        assert_eq!(super::der_u64(&bytes), None, "{what}");
    }
    let (fleet, key) = ca("fleet");
    let made = |first, now| super::cert_identity(&node_cert_under(&node_id(), &public(NODE_SEED), &fleet, &key.issuer, super::IssuedAt { first, now }).unwrap()).unwrap();
    assert_eq!((made(5, 9).first_issued_ms, made(5, 9).issued_ms), (Some(5), Some(9)));
    assert_eq!(made(10, 9).first_issued_ms, None, "a key certified after its own certificate");
    assert_eq!(made(0, 9).first_issued_ms, None);
}

/// **A record made by this build, pinned**: read by a node of the CA that made it, and by none of another CA. The
/// endorsement cannot be made again byte for byte (ML-DSA-65 signs with fresh randomness), so it is checked and not
/// reproduced.
#[test]
fn the_pinned_node_record_is_read_under_its_own_ca() {
    let record = unhex(include_str!("../../tests/fixtures/certs/node-record.hex").trim());
    let read = super::NodeRecord::parse(&record).unwrap();
    assert_eq!(read.cert, pinned("node/ipv4/under-fleet"));
    assert_eq!(read.pair().as_ref(), Some(pair(NODE_SEED[0], 0x08).secret().public()));
    assert_eq!((record.len() - read.cert.len(), read.first_issued_ms), (5334, ISSUED_MS));
    for (name, ..) in CAS {
        let dir = fresh_dir(&format!("record-{name}"));
        let node = node_over_fixture_ca(&dir, name, &NodeId::new("127.0.0.1", 9001).unwrap());
        assert_eq!(node.verify_node_record(&read).1.is_ok(), name == "fleet", "at a node of {name}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// **Every issued shape is byte for byte the fixture**: node (IPv4, IPv6, under each CA), client, and consent at each
/// grade, the serial's edge values, and a `notAfter` before 2050 (`UTCTime`, where 2099 is `GeneralizedTime`).
#[test]
fn every_issued_certificate_is_byte_for_byte_the_fixture() {
    // The dates are the fixture's, not a year: what is pinned is how a certificate is laid out.
    super::with_not_after_for_test(ENDS_MS, every_issued_shape);
}

fn every_issued_shape() {
    let (fleet, fleet_key) = ca("fleet");
    let fleet_key = &fleet_key.issuer;
    let mut got: Vec<(String, String)> = Vec::new();
    let mut pin = |name: &str, der: CertificateDer<'static>| got.push((name.to_string(), hex(der.as_ref())));

    for (under, ..) in CAS {
        let (der, key) = ca(under);
        pin(&format!("node/ipv4/under-{under}"), node_cert_under(&node_id(), &public(NODE_SEED), &der, &key.issuer, ISSUED_MS.into()).unwrap());
    }
    pin("node/ipv6", node_cert_under(&NodeId::new("::1", 9000).unwrap(), &public(NODE_SEED), &fleet, fleet_key, ISSUED_MS.into()).unwrap());
    // The serial is an INTEGER: zero, a top bit that needs a leading zero octet, and the widest value.
    for serial in [0, 0x80, u64::MAX] {
        pin(&format!("node/serial-{serial}"), node_cert_under(&node_id(), &public(NODE_SEED), &fleet, fleet_key, serial.into()).unwrap());
    }
    pin("node/renewed", node_cert_under(&node_id(), &public(NODE_SEED), &fleet, fleet_key, super::IssuedAt { first: ISSUED_MS, now: ISSUED_MS + 1 }).unwrap());
    pin("node/not-after-2030", super::with_not_after_for_test(1_893_456_000_000, || {
        node_cert_under(&node_id(), &public(NODE_SEED), &fleet, fleet_key, ISSUED_MS.into()).unwrap()
    }));
    pin("client", client_cert_under("fleet", "forecaster", &public(CLIENT_SEED), &fleet, fleet_key, ISSUED_MS.into()).unwrap());
    for grade in ConsentGrade::ALL {
        pin(&format!("consent/{}", grade.as_str()), consent_cert_under("fleet", "forecaster", &point(), grade, &fleet, fleet_key, ISSUED_MS.into()).unwrap());
    }
    crate::ed25519_golden_tests::check_against_fixture(CERTS, &[""], &got);
}

fn fresh_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("myc-cert-golden-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// A node started over a fixture CA's directory: this build reads the CA's files and issues the node's certificate.
fn node_over_fixture_ca(dir: &Path, ca_name: &str, id: &NodeId) -> NodeTls {
    let (_, cert, key, ..) = CAS.into_iter().find(|c| c.0 == ca_name).unwrap();
    std::fs::write(dir.join("ca-cert.pem"), cert).unwrap();
    std::fs::write(dir.join("ca-key.pem"), key).unwrap();
    let cfg = TlsConfig { auto_cert_dir: dir.to_path_buf(), ..TlsConfig::default() };
    super::load_or_generate(&cfg, id, Arc::new(RemovedSet::default()), Default::default()).unwrap()
}

/// **The pinned certificates are accepted by the chain check a certificate record is judged with**
/// (`verify_member_cert`) at a node of their CA and at no other's, each reading as the principal it was issued for; and
/// none of 2.46's is accepted at either.
#[test]
fn the_pinned_certificates_are_accepted_under_their_own_ca_and_2x_ones_under_none() {
    let old: serde_json::Value = serde_json::from_str(OLD_CERTS).unwrap();
    for (name, ..) in CAS {
        let dir = fresh_dir(&format!("chain-{name}"));
        let node = node_over_fixture_ca(&dir, name, &NodeId::new("127.0.0.1", 9001).unwrap());
        assert_eq!(node.fleet().to_string(), FLEET);
        assert!(node.verify_member_cert(&node.node_cert_der()), "{name}: this build's own certificate");
        for (under, ..) in CAS {
            assert_eq!(node.verify_member_cert(&pinned(&format!("node/ipv4/under-{under}"))), under == name, "under {under}, at a node of {name}");
        }
        for leaf in ["client", "consent/tty"] {
            assert_eq!(node.verify_member_cert(&pinned(leaf)), name == "fleet", "{leaf}, at a node of {name}");
        }
        for (leaf, der) in old.as_object().unwrap() {
            assert!(!node.verify_member_cert(&unhex(der.as_str().unwrap())), "2.x {leaf}, at a node of {name}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
    let node = super::cert_identity(&pinned("node/ipv4/under-fleet")).expect("reads as a node's");
    assert_eq!((node.key, node.issued_ms), (public(NODE_SEED), Some(ISSUED_MS)));
    let client = super::client_identity(&pinned("client")).expect("reads as a client's");
    assert_eq!((client.principal().as_str(), client.key), ("token:fleet/forecaster", public(CLIENT_SEED)));
    for grade in ConsentGrade::ALL {
        let id = super::consent_identity(&pinned(&format!("consent/{}", grade.as_str()))).expect("reads as a consent key's");
        assert_eq!((id.principal().as_str(), id.point, id.grade), ("consent:fleet/forecaster", point(), grade));
    }
}

/// **No CA made before 3.0, or by another tool, carries the marker.**
#[test]
fn a_2x_ca_has_no_fleet_profile() {
    for (name, pem) in OLD_CAS {
        assert_eq!(super::fleet_profile(&der(pem)), Err(FleetProfileError::Absent), "{name}");
    }
}

/// How a certificate is edited: its DER, and the CA that made it to sign it again with (or not).
fn edited(cert: &[u8], from: &[u8], to: &[u8], resign: Option<&SigningKey>) -> Vec<u8> {
    let at = cert.windows(from.len()).position(|w| w == from).expect("the bytes to edit are there");
    assert_eq!(from.len(), to.len());
    let mut out = cert.to_vec();
    out[at..at + to.len()].copy_from_slice(to);
    if let Some(key) = resign {
        // Certificate ::= SEQUENCE { tbs, algorithm, BIT STRING }: the last 64 bytes are the signature over tbs, whose
        // header is 4 bytes in and says its length.
        let tbs = 4..4 + 4 + u16::from_be_bytes([out[6], out[7]]) as usize;
        let n = out.len();
        let sig = super::sign_bytes(key, &out[tbs]);
        out[n - 64..].copy_from_slice(&sig);
    }
    out
}

/// **Forged and mixed markers.** Each is a well-formed certificate with one thing wrong, most of them signed again by the
/// CA's own key — what somebody holding a CA key could write. A marker of one CA in another's certificate, a fleet id
/// that is not the hash of the keys, one that is on a successor, an edited certificate, and a marker twice, of another
/// version, or longer than it should be. None is read as a fleet's.
#[test]
fn a_forged_or_mixed_marker_is_refused_by_name() {
    use FleetProfileError as E;
    let (fleet, key) = ca("fleet");
    let (successor, successor_key) = ca("successor");
    let (sk, sk2) = (key.pair.ed25519(), successor_key.pair.ed25519());
    let id = unhex(FLEET);
    let ml = |k: &CaKey| k.pair.secret().public().as_bytes()[32..].to_vec();
    let own = *super::first_fleet_id(successor_key.pair.secret().public()).unwrap().as_bytes();
    let read = |der: &[u8]| super::fleet_profile(der).map(|_| ());

    assert_eq!(read(&edited(&fleet, &id, &id, Some(sk))), Ok(()), "plant: signed again unchanged");
    assert_eq!(read(&edited(&fleet, &id, &own, Some(sk))), Err(E::NotItsFleet), "another fleet's id on a first CA");
    assert_eq!(read(&edited(&fleet, &ml(&key), &ml(&successor_key), Some(sk))), Err(E::NotItsFleet), "another CA's ML-DSA key");
    assert_eq!(read(&edited(&successor, &id, &own, Some(sk2))), Err(E::SuccessorWithItsOwnFleet));
    assert_eq!(read(&edited(&successor, &id, &[9; 32], None)), Err(E::NotSelfSigned), "a successor moved to another fleet without its key");
    assert_eq!(read(&edited(&successor, &ml(&successor_key), &ml(&key), None)), Err(E::NotSelfSigned));
    assert_eq!(read(&edited(&successor, &id, &[0; 32], Some(sk2))), Err(E::Malformed), "no fleet at all");
    assert_eq!(read(&edited(&fleet, &[0x02, 1, 3, 0x04, 32], &[0x02, 1, 4, 0x04, 32], Some(sk))), Err(E::Version(4)));

    // Shapes the issuing code never writes.
    let public = key.pair.secret().public();
    let marker = super::fleet_profile_extension_der(&super::first_fleet_id(public).unwrap(), public).unwrap();
    let with = |is_ca: bool, values: &[Vec<u8>]| {
        let mut p = rcgen::CertificateParams::new(vec![]).unwrap();
        if is_ca {
            p.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
        }
        p.custom_extensions = values.iter().map(|v| rcgen::CustomExtension::from_oid_content(super::FLEET_PROFILE_OID, v.clone())).collect();
        p.self_signed(&key.issuer).unwrap().der().to_vec()
    };
    assert_eq!(read(&with(true, std::slice::from_ref(&marker))), Ok(()), "plant: the marker by hand, as a holder of the keys may write it");
    assert_eq!(read(&with(true, &[marker.clone(), marker.clone()])), Err(E::Malformed), "twice");
    assert_eq!(read(&with(true, &[[&marker[..], &[0]].concat()])), Err(E::Malformed), "a byte after it");
    assert_eq!(read(&with(true, &[marker[..marker.len() - 1].to_vec()])), Err(E::Malformed), "cut short");
    assert_eq!(read(&with(true, &[vec![]])), Err(E::Malformed), "empty");
    assert_eq!(read(&with(false, std::slice::from_ref(&marker))), Err(E::NotACa));
    assert_eq!(read(b"not a certificate"), Err(E::Generation(super::CaGenerationError::Malformed)));
}

/// **Two fleets' nodes refuse each other at the handshake, whichever dials, and the refusal names both fleets.** Seen
/// failing first: two development nodes' CAs shared one name, and the refusal said only that a signature was bad.
#[test]
fn nodes_of_two_fleets_refuse_each_other_by_name() {
    let (a_dir, b_dir) = (fresh_dir("fleet-a"), fresh_dir("fleet-b"));
    let start = |dir: &Path, port| {
        let cfg = TlsConfig { auto_cert_dir: dir.to_path_buf(), ..TlsConfig::default() };
        super::load_or_generate(&cfg, &NodeId::new("127.0.0.1", port).unwrap(), Arc::new(RemovedSet::default()), Default::default()).unwrap()
    };
    let (a, b, a2) = (start(&a_dir, 9001), start(&b_dir, 9002), start(&a_dir, 9003));
    assert!(super::handshake_in_memory(a.client_config(), a2.server_config()).is_ok(), "plant: one fleet's nodes connect");
    let short = |t: &NodeTls| t.fleet().to_string()[..16].to_string();
    for (dialler, listener) in [(&a, &b), (&b, &a)] {
        let said = super::handshake_in_memory(dialler.client_config(), listener.server_config()).expect_err("ADMITTED: another fleet's node").to_string();
        assert!(said.contains("other_fleet") && said.contains(&short(&a)) && said.contains(&short(&b)), "{said}");
    }
    for dir in [a_dir, b_dir] {
        let _ = std::fs::remove_dir_all(dir);
    }
}

/// **A node presenting the pinned certificate and one presenting a certificate issued now connect, each way**, under one
/// CA. And **the gateway serves the node's certificate**: a client that trusts the fleet CA
/// alone connects to it by the address in the certificate.
#[test]
fn a_node_with_the_pinned_certificate_and_one_issued_now_connect_each_way() {
    let dir = fresh_dir("handshake");
    let new = node_over_fixture_ca(&dir, "fleet", &NodeId::new("127.0.0.1", 9001).unwrap());
    let (fleet, _) = ca("fleet");
    let root = CertificateDer::from(fleet);
    let old_der = pinned("node/ipv4/under-fleet");
    let (server, client, gateway_key, _, _) = build_rustls_configs(
        CertificateDer::from(old_der.clone()), &SigningKey::from_bytes(&NODE_SEED), std::slice::from_ref(&root),
        Arc::new(RemovedSet::default()), Default::default(),
    ).unwrap();
    let old_dials = super::handshake_in_memory(Arc::new(client), new.server_config());
    let new_dials = super::handshake_in_memory(new.client_config(), Arc::new(server));

    let mut roots = rustls::RootCertStore::empty();
    roots.add(root).unwrap();
    let http = rustls::ClientConfig::builder_with_provider(super::crypto_provider()).with_safe_default_protocol_versions().unwrap()
        .with_root_certificates(roots).with_no_client_auth();
    let https = super::handshake_in_memory(Arc::new(http), new.gateway_server_config());
    let _ = std::fs::remove_dir_all(&dir);
    assert!(old_dials.is_ok(), "the pinned certificate dials this build's: {old_dials:?}");
    assert!(new_dials.is_ok(), "this build's dials the pinned one: {new_dials:?}");
    assert!(https.is_ok(), "an HTTPS client of the gateway: {https:?}");
    assert_eq!(gateway_key.cert.iter().map(|c| c.as_ref()).collect::<Vec<_>>(), [old_der.as_slice()], "the gateway's chain is the node's certificate alone");
}
