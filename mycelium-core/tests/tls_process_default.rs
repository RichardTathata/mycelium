//! **An embedder's process-default provider does not lower the node's key exchange** (post-quantum
//! plan PQ1). An embedder installs a classical-only rustls provider as the process default *before*
//! the node builds its TLS configs; the mesh and the gateway still negotiate `X25519MLKEM768`, and the
//! embedder's default is left as it installed it.
//!
//! Its own test binary, so this process's default is the one the test installs and no other test's.
//! Seen failing first: before PQ1 the configs were built on the process default, and the mesh read
//! `X25519` here.
#![cfg(feature = "tls")]

use std::sync::Arc;

use mycelium_core::config::TlsConfig;
use mycelium_core::removal::RemovedSet;
use mycelium_core::NodeId;
use rustls::crypto::{aws_lc_rs, CryptoProvider};
use rustls::pki_types::{CertificateDer, ServerName};
use rustls::{ClientConfig, NamedGroup, RootCertStore, ServerConfig};

fn handshake(client: Arc<ClientConfig>, server: Arc<ServerConfig>) -> Result<(Option<NamedGroup>, Option<NamedGroup>), String> {
    let name = ServerName::try_from("127.0.0.1").unwrap().to_owned();
    let mut c = rustls::ClientConnection::new(client, name).unwrap();
    let mut s = rustls::ServerConnection::new(server).unwrap();
    for _ in 0..16 {
        let mut buf = Vec::new();
        while c.wants_write() { c.write_tls(&mut buf).unwrap(); }
        if !buf.is_empty() {
            s.read_tls(&mut buf.as_slice()).unwrap();
            s.process_new_packets().map_err(|e| format!("server refused: {e}"))?;
        }
        let mut buf = Vec::new();
        while s.wants_write() { s.write_tls(&mut buf).unwrap(); }
        if !buf.is_empty() {
            c.read_tls(&mut buf.as_slice()).unwrap();
            c.process_new_packets().map_err(|e| format!("client refused: {e}"))?;
        }
        if !c.is_handshaking() && !s.is_handshaking() {
            return Ok((c.negotiated_key_exchange_group().map(|g| g.name()), s.negotiated_key_exchange_group().map(|g| g.name())));
        }
    }
    Err("the handshake did not finish".into())
}

#[test]
fn an_embedders_classical_process_default_does_not_lower_the_nodes_key_exchange() {
    let classical = CryptoProvider { kx_groups: vec![aws_lc_rs::kx_group::X25519], ..aws_lc_rs::default_provider() };
    classical.install_default().expect("this test binary installs the process default first");

    let dir = std::env::temp_dir().join(format!("myc-pq1-default-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mut cfg = TlsConfig::default();
    cfg.auto_cert_dir = dir.clone();
    let node = |port| {
        let id = NodeId::new("127.0.0.1", port).unwrap();
        mycelium_core::tls::load_or_generate(&cfg, &id, Arc::new(RemovedSet::default()), Default::default()).unwrap()
    };
    // Ports are names only: nothing binds them (in-memory handshakes), and `alloc_port` is not in this crate.
    let (b, c) = (node(9731), node(9732));

    let mesh = handshake(c.client_config(), b.server_config());
    // The embedder's own client, built on its process default: the gateway accepts it, on X25519.
    let mut roots = RootCertStore::empty();
    for der in b.roots_der() {
        roots.add(CertificateDer::from(der)).unwrap();
    }
    let embedder_client = Arc::new(ClientConfig::builder().with_root_certificates(roots.clone()).with_no_client_auth());
    let embedder_at_gateway = handshake(embedder_client, b.gateway_server_config());
    let hybrid_client = Arc::new(
        ClientConfig::builder_with_provider(mycelium_core::tls::crypto_provider())
            .with_safe_default_protocol_versions().unwrap()
            .with_root_certificates(roots).with_no_client_auth(),
    );
    let gateway = handshake(hybrid_client, b.gateway_server_config());
    let _ = std::fs::remove_dir_all(&dir);

    let hybrid = Ok((Some(NamedGroup::X25519MLKEM768), Some(NamedGroup::X25519MLKEM768)));
    assert_eq!(mesh, hybrid, "the mesh negotiates the hybrid group under a classical process default");
    assert_eq!(gateway, hybrid, "so does the gateway, with a client that offers it");
    assert_eq!(embedder_at_gateway, Ok((Some(NamedGroup::X25519), Some(NamedGroup::X25519))),
        "the embedder's classical client still connects to the gateway");
    assert!(!mycelium_core::tls::install_process_default(), "the install helper reports the embedder's default kept");
    let default: Vec<NamedGroup> = CryptoProvider::get_default().unwrap().kx_groups.iter().map(|g| g.name()).collect();
    assert_eq!(default, [NamedGroup::X25519], "the node left the embedder's process default as it was");
}
