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
use rustls::{ClientConfig, RootCertStore, ServerConfig};

fn fresh_dir(tag: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("myc-pq1-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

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
    let pem = crate::tls::gateway_server_config_from_pem(&op.cert.pem(), &op.key_pair.serialize_pem()).unwrap();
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
