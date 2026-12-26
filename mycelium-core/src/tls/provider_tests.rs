//! PQ1's handshakes, driven in memory: the mesh and the gateway negotiate `X25519MLKEM768`, and a
//! classical-only peer (a node from before PQ1, built on `ring`) still connects on X25519.
//!
//! Seen failing first: on the configs before PQ1 (the process-default provider, which this crate
//! installed as `ring`), every hybrid assertion here read `X25519`.

use super::*;
use crate::config::TlsConfig;
use crate::node_id::NodeId;
use crate::removal::RemovedSet;
use crate::tls::NodeTls;
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use rustls::{ClientConfig, RootCertStore, ServerConfig, SignatureScheme};

fn fresh_dir(tag: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("myc-pq1-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// A node's TLS identity. The port is a **name only** — nothing binds it (an in-memory handshake), so it needs no
/// `alloc_port`, which lives in `mycelium`'s `test_util`, not this crate (as the other `tls.rs` suites do).
fn node(dir: &std::path::Path, port: u16) -> (NodeTls, NodeId) {
    let mut cfg = TlsConfig::default();
    cfg.auto_cert_dir = dir.to_path_buf();
    let id = NodeId::new("127.0.0.1", port).unwrap();
    (crate::tls::load_or_generate(&cfg, &id, Arc::new(RemovedSet::default()), Default::default()).unwrap(), id)
}

fn handshake(client: Arc<ClientConfig>, server: Arc<ServerConfig>) -> Result<Negotiated, String> {
    handshake_in_memory(client, server)
}

const HYBRID: Negotiated = (Some(NamedGroup::X25519MLKEM768), Some(NamedGroup::X25519MLKEM768));
const CLASSICAL: Negotiated = (Some(NamedGroup::X25519), Some(NamedGroup::X25519));

fn roots_of(node: &NodeTls) -> RootCertStore {
    let mut roots = RootCertStore::empty();
    for der in node.roots_der() {
        roots.add(CertificateDer::from(der)).unwrap();
    }
    roots
}

/// A node's own certificate and key, read back from the files `load_or_generate` wrote — to build a
/// pre-PQ1 node's configs around the same identity.
fn identity_of(dir: &std::path::Path, id: &NodeId, node: &NodeTls) -> (CertificateDer<'static>, PrivateKeyDer<'static>) {
    use ed25519_dalek::pkcs8::EncodePrivateKey;
    let raw: [u8; 32] = std::fs::read(dir.join(format!("{}.key", id.as_str().replace([':', '.'], "_")))).unwrap().try_into().unwrap();
    let pkcs8 = ed25519_dalek::SigningKey::from_bytes(&raw).to_pkcs8_der().unwrap();
    (CertificateDer::from(node.node_cert_der()), PrivateKeyDer::Pkcs8(pkcs8.as_bytes().to_vec().into()))
}

fn ring() -> Arc<CryptoProvider> {
    Arc::new(rustls::crypto::ring::default_provider())
}

/// A pre-PQ1 node's dialling config: `ring`'s provider (no hybrid group), the fleet's server check.
fn classical_mesh_client(dir: &std::path::Path, id: &NodeId, node: &NodeTls) -> Arc<ClientConfig> {
    let (cert, key) = identity_of(dir, id, node);
    Arc::new(
        ClientConfig::builder_with_provider(ring()).with_safe_default_protocol_versions().unwrap()
            .dangerous().with_custom_certificate_verifier(node.fleet_server_verifier())
            .with_client_auth_cert(vec![cert], key).unwrap(),
    )
}

/// A pre-PQ1 node's accepting config: `ring`'s provider, the fleet CA's client check.
fn classical_mesh_server(dir: &std::path::Path, id: &NodeId, node: &NodeTls) -> Arc<ServerConfig> {
    let (cert, key) = identity_of(dir, id, node);
    let verifier = rustls::server::WebPkiClientVerifier::builder_with_provider(Arc::new(roots_of(node)), ring()).build().unwrap();
    Arc::new(
        ServerConfig::builder_with_provider(ring()).with_safe_default_protocol_versions().unwrap()
            .with_client_cert_verifier(verifier).with_single_cert(vec![cert], key).unwrap(),
    )
}

/// An HTTP client of the gateway trusting `roots`, on `provider`.
fn http_client(provider: Arc<CryptoProvider>, roots: RootCertStore) -> Arc<ClientConfig> {
    Arc::new(
        ClientConfig::builder_with_provider(provider).with_safe_default_protocol_versions().unwrap()
            .with_root_certificates(roots).with_no_client_auth(),
    )
}

#[test]
fn the_provider_offers_the_hybrid_group_first_and_keeps_the_classical_ones() {
    let groups: Vec<NamedGroup> = crypto_provider().kx_groups.iter().map(|g| g.name()).collect();
    assert_eq!(groups.first(), Some(&NamedGroup::X25519MLKEM768), "the hybrid group is offered first: {groups:?}");
    assert!(groups.contains(&NamedGroup::X25519), "X25519 stays, for a classical-only peer: {groups:?}");
    assert!(Arc::ptr_eq(&crypto_provider(), &crypto_provider()), "one provider per process");
}

/// **The mesh negotiates `X25519MLKEM768`, both ways** — the dialling node's client config against
/// the accepting node's server config, and the reverse.
#[test]
fn the_mesh_negotiates_the_hybrid_group_both_ways() {
    let dir = fresh_dir("mesh");
    let (b, _) = node(&dir, 9701);
    let (c, _) = node(&dir, 9702);
    let c_to_b = handshake(c.client_config(), b.server_config());
    let b_to_c = handshake(b.client_config(), c.server_config());
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(c_to_b, Ok(HYBRID), "C dials B");
    assert_eq!(b_to_c, Ok(HYBRID), "B dials C");
    assert!(is_hybrid(Some(crate::tls::crypto_provider().kx_groups[0])));
}

/// **The gateway negotiates `X25519MLKEM768` on both certificate paths** — the node's own certificate
/// (one live config resolving the current key) and an operator's PEM pair — with a client that offers it.
#[test]
fn the_gateway_negotiates_the_hybrid_group_on_both_certificate_paths() {
    let dir = fresh_dir("gateway");
    let (b, _) = node(&dir, 9711);
    let node_path = handshake(http_client(crypto_provider(), roots_of(&b)), b.gateway_server_config());

    let op = rcgen::generate_simple_self_signed(vec!["127.0.0.1".to_string()]).unwrap();
    let mut op_roots = RootCertStore::empty();
    op_roots.add(op.cert.der().clone()).unwrap();
    let pem = crate::tls::gateway_server_config_from_pem(&op.cert.pem(), &op.signing_key.serialize_pem()).unwrap();
    let operator_path = handshake(http_client(crypto_provider(), op_roots), Arc::new(pem));
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(node_path, Ok(HYBRID), "the node-certificate gateway");
    assert_eq!(operator_path, Ok(HYBRID), "the operator-certificate gateway");
}

/// **A classical-only peer still connects, on X25519** — a pre-PQ1 node (`ring`, which has no hybrid
/// group) dialling a PQ1 node and accepting from one, and a classical HTTP client at the gateway. The
/// wire is unchanged; only the group differs.
#[test]
fn a_classical_only_peer_still_connects_on_x25519() {
    let dir = fresh_dir("classical");
    let (b, _) = node(&dir, 9721);
    let (old, old_id) = node(&dir, 9722);
    let old_to_b = handshake(classical_mesh_client(&dir, &old_id, &old), b.server_config());
    let b_to_old = handshake(b.client_config(), classical_mesh_server(&dir, &old_id, &old));
    let http = handshake(http_client(ring(), roots_of(&b)), b.gateway_server_config());
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(old_to_b, Ok(CLASSICAL), "a pre-PQ1 node dials a PQ1 node");
    assert_eq!(b_to_old, Ok(CLASSICAL), "a PQ1 node dials a pre-PQ1 node");
    assert_eq!(http, Ok(CLASSICAL), "a classical HTTP client at the gateway");
}

/// A P-521 CA and a leaf it signed with ECDSA-SHA512, for IP 127.0.0.1 (generated once with OpenSSL; test-only key).
const P521_CA: &str = include_str!("../../tests/fixtures/p521/ca.pem");
const P521_LEAF: &str = include_str!("../../tests/fixtures/p521/leaf.pem");
const P521_LEAF_KEY: &str = include_str!("../../tests/fixtures/p521/leaf.key");

fn p521_roots() -> Arc<RootCertStore> {
    use rustls::pki_types::pem::PemObject;
    let mut roots = RootCertStore::empty();
    roots.add(CertificateDer::from_pem_slice(P521_CA.as_bytes()).unwrap()).unwrap();
    Arc::new(roots)
}

fn p521_leaf() -> (CertificateDer<'static>, PrivateKeyDer<'static>) {
    use rustls::pki_types::pem::PemObject;
    (CertificateDer::from_pem_slice(P521_LEAF.as_bytes()).unwrap(), PrivateKeyDer::from_pem_slice(P521_LEAF_KEY.as_bytes()).unwrap())
}

/// An algorithm's (public key, signature) ids, concatenated.
type AlgId = Vec<u8>;

/// The algorithm ids of a verification set, and its TLS schemes with theirs, in order.
fn algorithm_ids(set: &rustls::crypto::WebPkiSupportedAlgorithms) -> (Vec<AlgId>, Vec<(SignatureScheme, Vec<AlgId>)>) {
    let id = |a: &&dyn rustls::pki_types::SignatureVerificationAlgorithm| {
        [a.public_key_alg_id().as_ref(), a.signature_alg_id().as_ref()].concat()
    };
    (
        set.all.iter().map(id).collect(),
        set.mapping.iter().map(|(scheme, algs)| (*scheme, algs.iter().map(id).collect())).collect(),
    )
}

/// **PQ1 changes key exchange only: every verifier accepts exactly `ring`'s former signature algorithms** — not
/// aws-lc-rs's, which add ML-DSA-44/65/87, ECDSA P-521 and P-256/P-384 with SHA-512 (#940's review, round 1). Seen
/// failing first at 576b7930, where the provider carried aws-lc-rs's list.
#[test]
fn every_verifier_accepts_exactly_rings_former_signature_algorithms() {
    let ours = algorithm_ids(&crypto_provider().signature_verification_algorithms);
    let ring_before = algorithm_ids(&ring().signature_verification_algorithms);
    assert_eq!(ours, ring_before, "the verification set is ring's, entry for entry");
    let schemes: Vec<SignatureScheme> = crypto_provider().signature_verification_algorithms.supported_schemes();
    for widened in [SignatureScheme::ML_DSA_44, SignatureScheme::ML_DSA_65, SignatureScheme::ML_DSA_87, SignatureScheme::ECDSA_NISTP521_SHA512] {
        assert!(!schemes.contains(&widened), "{widened:?} is not accepted before PQ3");
    }
}

/// **A P-521 chain signed with ECDSA-SHA512 is refused, as it was on `ring`** — by a server-certificate check and a
/// client-certificate check built as the mesh, gateway clients and bulk fetch build theirs, and in a handshake either
/// way against a peer on stock aws-lc-rs that would sign with it. Seen failing first at 576b7930: both checks accepted
/// the chain and both handshakes completed.
#[test]
fn a_p521_chain_is_refused_as_it_was_on_ring() {
    use rustls::client::danger::ServerCertVerifier;
    use rustls::CertificateError as C;
    let (leaf, key) = p521_leaf();
    let name = rustls::pki_types::ServerName::try_from("127.0.0.1").unwrap();
    let now = rustls::pki_types::UnixTime::now();
    let unsupported = |r: &Result<(), rustls::Error>| matches!(r, Err(rustls::Error::InvalidCertificate(
        C::UnsupportedSignatureAlgorithmContext { .. } | C::UnsupportedSignatureAlgorithmForPublicKeyContext { .. })));
    let stock = || Arc::new(rustls::crypto::aws_lc_rs::default_provider());

    let server_check = rustls::client::WebPkiServerVerifier::builder_with_provider(p521_roots(), crypto_provider()).build().unwrap();
    let server_verdict = server_check.verify_server_cert(&leaf, &[], &name, &[], now).map(|_| ());
    let client_check = rustls::server::WebPkiClientVerifier::builder_with_provider(p521_roots(), crypto_provider()).build().unwrap();
    let client_verdict = client_check.verify_client_cert(&leaf, &[], now).map(|_| ());

    // A server on stock aws-lc-rs presenting the P-521 certificate, dialled by a client trusting its CA.
    let p521_server = Arc::new(
        ServerConfig::builder_with_provider(stock()).with_safe_default_protocol_versions().unwrap()
            .with_no_client_auth().with_single_cert(vec![leaf.clone()], key.clone_key()).unwrap(),
    );
    let dial = handshake(http_client(crypto_provider(), (*p521_roots()).clone()), p521_server);

    // A mesh-style accept that trusts the P-521 CA for client certificates, and a stock client presenting the leaf.
    let dir = fresh_dir("p521");
    let (b, b_id) = node(&dir, 9741);
    let (b_cert, b_key) = identity_of(&dir, &b_id, &b);
    let _ = std::fs::remove_dir_all(&dir);
    let accept = Arc::new(
        ServerConfig::builder_with_provider(crypto_provider()).with_safe_default_protocol_versions().unwrap()
            .with_client_cert_verifier(client_check).with_single_cert(vec![b_cert], b_key).unwrap(),
    );
    let presenting = Arc::new(
        ClientConfig::builder_with_provider(stock()).with_safe_default_protocol_versions().unwrap()
            .dangerous().with_custom_certificate_verifier(b.fleet_server_verifier())
            .with_client_auth_cert(vec![leaf], key).unwrap(),
    );
    let accepted = handshake(presenting, accept);

    assert!(unsupported(&server_verdict), "a server-certificate check refuses the P-521 chain as unsupported: {server_verdict:?}");
    assert!(unsupported(&client_verdict), "a client-certificate check refuses it as unsupported: {client_verdict:?}");
    assert!(dial.as_ref().is_err_and(|e| e.contains("incompatible") || e.contains("UnsupportedSignatureAlgorithm")),
        "a client refuses a P-521 server: {dial:?}");
    assert!(accepted.as_ref().is_err_and(|e| e.starts_with("server refused")),
        "an accepting node refuses a P-521 client certificate: {accepted:?}");
}

const ML_DSA_65_KEY: &str = include_str!("../../tests/fixtures/keys/ml-dsa-65.key");
const RSA_2048_KEY: &str = include_str!("../../tests/fixtures/keys/rsa-2048.key");
const RSA_6144_KEY: &str = include_str!("../../tests/fixtures/keys/rsa-6144.key");

fn pem_key(pem: &str) -> PrivateKeyDer<'static> {
    use rustls::pki_types::pem::PemObject;
    PrivateKeyDer::from_pem_slice(pem.as_bytes()).unwrap()
}

fn load(key: PrivateKeyDer<'static>) -> Result<(), String> {
    crypto_provider().key_provider.load_private_key(key).map(|_| ()).map_err(|e| e.to_string())
}

/// **A signing key `ring` did not load is refused at load** — ECDSA P-521, ML-DSA-65 and RSA-6144 (aws-lc-rs loads
/// all three; `ring` stopped at RSA 4096 and had neither of the others) — and the gateway's PEM path refuses it at
/// configuration, not at the first handshake (#940's review, round 2). The ML-DSA and RSA keys are OpenSSL-generated
/// fixtures. Seen failing first at 9124d0c7: all three loaded, and the gateway built its config on the P-521 key.
#[test]
fn a_signing_key_ring_did_not_load_is_refused_at_load() {
    let p521 = load(p521_leaf().1);
    let ml_dsa = load(pem_key(ML_DSA_65_KEY));
    let rsa_6144 = load(pem_key(RSA_6144_KEY));
    let gateway = crate::tls::gateway_server_config_from_pem(P521_LEAF, P521_LEAF_KEY).map(|_| ()).map_err(|e| e.to_string());
    // Each would load on stock aws-lc-rs: the refusal is ours, not a parse failure.
    let stock = rustls::crypto::aws_lc_rs::default_provider().key_provider;
    for (what, der) in [("P-521", p521_leaf().1), ("ML-DSA-65", pem_key(ML_DSA_65_KEY)), ("RSA-6144", pem_key(RSA_6144_KEY))] {
        assert!(stock.load_private_key(der).is_ok(), "precondition: stock aws-lc-rs loads the {what} key");
    }
    assert!(p521.as_ref().is_err_and(|e| e.contains("ECDSA") && e.contains("before post-quantum plan PQ3")), "P-521: {p521:?}");
    assert!(ml_dsa.as_ref().is_err_and(|e| e.contains("before post-quantum plan PQ3")), "ML-DSA-65: {ml_dsa:?}");
    assert!(rsa_6144.as_ref().is_err_and(|e| e.contains("outside 2048-4096 bits")), "RSA-6144: {rsa_6144:?}");
    assert!(gateway.as_ref().is_err_and(|e| e.contains("before post-quantum plan PQ3")), "the gateway's PEM path: {gateway:?}");
}

/// **The keys `ring` loaded still load**: Ed25519 (a node's identity key), ECDSA P-256 and RSA-2048.
#[test]
fn the_signing_keys_ring_loaded_still_load() {
    let dir = fresh_dir("keys");
    let (b, b_id) = node(&dir, 9751);
    let (_, ed25519) = identity_of(&dir, &b_id, &b);
    let _ = std::fs::remove_dir_all(&dir);
    let p256 = rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).unwrap();
    assert_eq!(load(ed25519), Ok(()), "Ed25519");
    assert_eq!(load(PrivateKeyDer::Pkcs8(p256.serialize_der().into())), Ok(()), "P-256");
    assert_eq!(load(pem_key(RSA_2048_KEY)), Ok(()), "RSA-2048");
}
