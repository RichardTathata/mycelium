//! **Certificate golden vectors**: the exact DER of every certificate shape this crate issues, over fixed keys, serials
//! and times, in `tests/fixtures/certs/`. The fixtures were written by rcgen 0.13.2 and are read unchanged by later
//! versions: every certificate below is signed with Ed25519 (RFC 8032 §5.1.6) or RSA PKCS#1 v1.5, both deterministic, so an upgrade of
//! the issuing library that moves one byte fails here, by name.
//!
//! - `node-own/`, `fleet/`, `successor/`: three CA directories as the issuing code wrote them — a node's own CA
//!   (`load_or_create_ca`: rcgen's default subject), a fleet CA (`tls ca`) and its successor at generation 1
//!   (`caGeneration`). **Test keys**: published here, so never a trust anchor for anything.
//! - `operator-rsa/`: an operator's own CA, made with openssl: an RSA-2048 key and a subject that is not ASCII. We issue
//!   under it and never make one. An ECDSA CA's signatures are random, so none is pinned.
//! - `certs.json`: the certificates issued under `fleet/` (a few under the other two), name → DER in hex.
//!
//! The gateway's HTTPS certificate is no shape of its own: with `gateway_tls` and no operator PEM it is the node's
//! certificate, asserted below; an operator's PEM pair is read, never issued.
//!
//! The second half reads the fixtures as **an earlier version's certificates**: accepted by this build's chain check,
//! handshake and readers, beside certificates this build issues under the same CA.

use super::imp::{build_rustls_configs, client_cert_under, consent_cert_under, node_cert_under, self_signed_ca};
use super::{ConsentGrade, NodeTls};
use crate::config::TlsConfig;
use crate::node_id::NodeId;
use crate::removal::RemovedSet;
use ed25519_dalek::SigningKey;
use rcgen::KeyPair;
use rustls::pki_types::{pem::PemObject, CertificateDer};
use std::path::{Path, PathBuf};
use std::sync::Arc;

const CERTS: &str = include_str!("../../tests/fixtures/certs/certs.json");
/// `(directory, ca-cert.pem, ca-key.pem, the fleet id and generation its subject names, or none)`.
type CaFixture = (&'static str, &'static str, &'static str, Option<(u64, u64)>);
const FLEET: u64 = 0x0123_4567_89ab_cdef;
const CAS: [CaFixture; 3] = [
    ("node-own", include_str!("../../tests/fixtures/certs/node-own/ca-cert.pem"), include_str!("../../tests/fixtures/certs/node-own/ca-key.pem"), None),
    ("fleet", include_str!("../../tests/fixtures/certs/fleet/ca-cert.pem"), include_str!("../../tests/fixtures/certs/fleet/ca-key.pem"), Some((FLEET, 0))),
    ("successor", include_str!("../../tests/fixtures/certs/successor/ca-cert.pem"), include_str!("../../tests/fixtures/certs/successor/ca-key.pem"), Some((FLEET, 1))),
];
/// An operator's own CA (certificate, key), as openssl wrote it.
const OPERATOR: (&str, &str) =
    (include_str!("../../tests/fixtures/certs/operator-rsa/ca-cert.pem"), include_str!("../../tests/fixtures/certs/operator-rsa/ca-key.pem"));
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

/// A fixture CA: its certificate's DER and its key.
fn ca(name: &str) -> (Vec<u8>, KeyPair) {
    let (_, cert, key, _) = CAS.into_iter().find(|c| c.0 == name).unwrap();
    (CertificateDer::from_pem_slice(cert.as_bytes()).unwrap().as_ref().to_vec(), KeyPair::from_pem(key).unwrap())
}

/// The pinned certificate `name`, as rcgen 0.13.2 issued it.
fn pinned(name: &str) -> Vec<u8> {
    let all: serde_json::Value = serde_json::from_str(CERTS).unwrap();
    unhex(all[name].as_str().unwrap_or_else(|| panic!("certs.json pins {name}")))
}

fn node_id() -> NodeId {
    NodeId::new("127.0.0.1", 9000).unwrap()
}

/// **The three CA shapes are the bytes on disk**: rebuilt over each fixture's own key, the certificate is the file's DER,
/// and the key serialises back to the file's PEM (what `ca-key.pem` is written with).
#[test]
fn each_ca_certificate_and_key_file_is_byte_for_byte_the_fixture() {
    for (name, _, key_pem, named) in CAS {
        let (der, key) = ca(name);
        let subject = named.map(|(fleet, generation)| super::fleet_ca_subject(fleet, generation));
        let generation = named.map_or(0, |(_, generation)| generation);
        let made = self_signed_ca(subject, generation, &key).unwrap();
        assert_eq!(hex(made.as_ref()), hex(&der), "{name}: the CA certificate's DER");
        assert_eq!(key.serialize_pem(), key_pem, "{name}: the CA key's PEM");
        assert_eq!(super::ca_generation(&der), Ok(generation), "{name}: its generation reads back");
    }
}

/// **Every issued shape is byte for byte the fixture**: node (IPv4, IPv6, under each CA), client, and consent at each
/// grade, the serial's edge values, and a `notAfter` before 2050 (`UTCTime`, where 2099 is `GeneralizedTime`).
#[test]
fn every_issued_certificate_is_byte_for_byte_the_fixture() {
    let (fleet, fleet_key) = ca("fleet");
    let mut got: Vec<(String, String)> = Vec::new();
    let mut pin = |name: &str, der: CertificateDer<'static>| got.push((name.to_string(), hex(der.as_ref())));

    for (under, _, _, _) in CAS {
        let (der, key) = ca(under);
        pin(&format!("node/ipv4/under-{under}"), node_cert_under(&node_id(), &public(NODE_SEED), &der, &key, ISSUED_MS).unwrap());
    }
    let (operator, operator_key) = (CertificateDer::from_pem_slice(OPERATOR.0.as_bytes()).unwrap(), KeyPair::from_pem(OPERATOR.1).unwrap());
    pin("node/ipv4/under-operator-rsa", node_cert_under(&node_id(), &public(NODE_SEED), operator.as_ref(), &operator_key, ISSUED_MS).unwrap());
    pin("node/ipv6", node_cert_under(&NodeId::new("::1", 9000).unwrap(), &public(NODE_SEED), &fleet, &fleet_key, ISSUED_MS).unwrap());
    // The serial is an INTEGER: zero, a top bit that needs a leading zero octet, and the widest value.
    for serial in [0, 0x80, u64::MAX] {
        pin(&format!("node/serial-{serial}"), node_cert_under(&node_id(), &public(NODE_SEED), &fleet, &fleet_key, serial).unwrap());
    }
    pin("node/not-after-2030", super::with_not_after_for_test(1_893_456_000_000, || {
        node_cert_under(&node_id(), &public(NODE_SEED), &fleet, &fleet_key, ISSUED_MS).unwrap()
    }));
    pin("client", client_cert_under("fleet", "forecaster", &public(CLIENT_SEED), &fleet, &fleet_key, ISSUED_MS).unwrap());
    for grade in ConsentGrade::ALL {
        pin(&format!("consent/{}", grade.as_str()), consent_cert_under("fleet", "forecaster", &point(), grade, &fleet, &fleet_key, ISSUED_MS).unwrap());
    }
    crate::ed25519_golden_tests::check_against_fixture(CERTS, &[""], &got);
}

fn fresh_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("myc-cert-golden-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// A node started over the fixture CA's directory as an earlier version left it: this build reads the CA's files and
/// issues the node's certificate under them.
fn node_over_fixture_ca(dir: &Path, ca_name: &str, id: &NodeId) -> NodeTls {
    let (_, cert, key, _) = CAS.into_iter().find(|c| c.0 == ca_name).unwrap();
    std::fs::write(dir.join("ca-cert.pem"), cert).unwrap();
    std::fs::write(dir.join("ca-key.pem"), key).unwrap();
    let cfg = TlsConfig { auto_cert_dir: dir.to_path_buf(), ..TlsConfig::default() };
    super::load_or_generate(&cfg, id, Arc::new(RemovedSet::default()), Default::default()).unwrap()
}

/// **An earlier version's certificates stay accepted, and this build's verify beside them.** A node on this build, over
/// each CA directory an earlier version wrote, accepts by the chain check a certificate record is judged with
/// (`verify_member_cert`) the node certificate pinned under that CA and the one it issued itself; under `fleet/`, the
/// pinned client and consent certificates too, each reading as the principal it was issued for. Under another CA each is
/// refused.
#[test]
fn an_earlier_versions_certificates_are_accepted_by_the_chain_check_and_the_readers() {
    for (name, _, _, _) in CAS {
        let dir = fresh_dir(&format!("chain-{name}"));
        let node = node_over_fixture_ca(&dir, name, &NodeId::new("127.0.0.1", 9001).unwrap());
        assert!(node.verify_member_cert(&node.node_cert_der()), "{name}: this build's certificate under the earlier CA");
        for under in CAS.map(|c| c.0) {
            let der = pinned(&format!("node/ipv4/under-{under}"));
            assert_eq!(node.verify_member_cert(&der), under == name, "the certificate under {under}, at a node of {name}");
        }
        for leaf in ["client", "consent/tty"] {
            assert_eq!(node.verify_member_cert(&pinned(leaf)), name == "fleet", "{leaf}, at a node of {name}");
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

/// **A mesh of both versions connects, each way**: a node presenting the pinned certificate and a node presenting one
/// this build issued, under one CA. And **the gateway serves the node's certificate**: a client that trusts the fleet CA
/// alone connects to it by the address in the certificate.
#[test]
fn a_node_with_an_earlier_versions_certificate_and_one_with_this_builds_connect_each_way() {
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
