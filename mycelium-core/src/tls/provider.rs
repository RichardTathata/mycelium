//! The rustls crypto provider every TLS configuration Mycelium builds is built with (post-quantum plan
//! PQ1, `docs/plans/post-quantum.md`).
//!
//! **What a node promises its peers.** Every TLS session it opens or accepts — the mesh (both sides),
//! the gateway (node-certificate and operator-certificate paths), the bulk fetch client and the
//! federation edge's pinned client — offers the hybrid key exchange `X25519MLKEM768` (X25519 combined
//! with ML-KEM-768, FIPS 203) first, and negotiates it with any peer that offers it too. X25519, P-256
//! and P-384 follow, so a peer that offers only a classical group (a node from before PQ1, an ordinary
//! HTTP client) still connects; nothing on the wire changes.
//!
//! **Why an explicit provider, not the process default.** Before PQ1 the mesh and gateway configs used
//! the process-default provider, which whichever code in the process installed it first decided. A key
//! exchange floor a node promises its peers should not move because an embedder (or a dependency)
//! installed a provider for its own clients; so the configs here are built with
//! `builder_with_provider(crypto_provider())` and never read the process default. Mycelium still installs
//! this provider as the process default *if none is installed* (`ensure_crypto_provider` in `tls.rs`),
//! as it installed `ring` before, so an embedder's `ClientConfig::builder()` keeps working.
//!
//! **FIPS.** In a build where some crate enables rustls's `fips` feature, rustls filters the aws-lc-rs
//! provider's groups to the approved ones; `X25519MLKEM768` is approved there (its ML-KEM share comes
//! first, SP 800-56C), so it stays offered first. An embedder-supplied provider (an HSM-backed one, say)
//! is **not built**: there is no configuration field for it yet.
//!
//! **What it does not change.** Key exchange only: what a recorded session's traffic needs to be
//! decrypted later. The handshake's certificates and signatures, the node identity, the fleet CA and
//! every signed record stay classical (Ed25519; P-256 for consent keys) until PQ3. This is confidentiality
//! in transit for sessions that negotiate the hybrid group, not a post-quantum system.

use std::sync::{Arc, OnceLock};

use rustls::crypto::{CryptoProvider, SupportedKxGroup};
use rustls::NamedGroup;

/// The hybrid group a node offers first: X25519 combined with ML-KEM-768.
pub const HYBRID_KEY_EXCHANGE: NamedGroup = NamedGroup::X25519MLKEM768;

/// The provider every Mycelium TLS configuration is built with: rustls's aws-lc-rs provider, with
/// [`HYBRID_KEY_EXCHANGE`] moved to the front of its key-exchange groups. Built once per process.
pub fn crypto_provider() -> Arc<CryptoProvider> {
    static PROVIDER: OnceLock<Arc<CryptoProvider>> = OnceLock::new();
    Arc::clone(PROVIDER.get_or_init(|| {
        let mut provider = rustls::crypto::aws_lc_rs::default_provider();
        prefer_hybrid(&mut provider.kx_groups);
        Arc::new(provider)
    }))
}

/// Whether a session's negotiated group (`CommonState::negotiated_key_exchange_group`) is the hybrid one.
pub fn is_hybrid(group: Option<&'static dyn SupportedKxGroup>) -> bool {
    group.is_some_and(|g| g.name() == HYBRID_KEY_EXCHANGE)
}

/// Move the hybrid group to the front, whatever order the provider's features left it in. Absent (a
/// provider build that filtered it out), the list is left as it is: adding it would override that filter.
fn prefer_hybrid(groups: &mut Vec<&'static dyn SupportedKxGroup>) {
    if let Some(i) = groups.iter().position(|g| g.name() == HYBRID_KEY_EXCHANGE) {
        let hybrid = groups.remove(i);
        groups.insert(0, hybrid);
    }
}

/// The groups each side of a handshake negotiated, `(client, server)`.
#[cfg(any(test, feature = "test-support"))]
pub type Negotiated = (Option<NamedGroup>, Option<NamedGroup>);

/// Drive one handshake between `client` and `server` in memory and report the group each side
/// negotiated; `Err` names the side that refused. Test support, for PQ1's handshake tests here and in
/// the crates that build TLS configs on [`crypto_provider`] (the bulk fetch, the federation edge).
#[cfg(any(test, feature = "test-support"))]
pub fn handshake_in_memory(client: Arc<rustls::ClientConfig>, server: Arc<rustls::ServerConfig>) -> Result<Negotiated, String> {
    let name = rustls::pki_types::ServerName::try_from("127.0.0.1").map_err(|e| e.to_string())?.to_owned();
    let mut c = rustls::ClientConnection::new(client, name).map_err(|e| format!("client: {e}"))?;
    let mut s = rustls::ServerConnection::new(server).map_err(|e| format!("server: {e}"))?;
    for _ in 0..16 {
        let mut buf = Vec::new();
        while c.wants_write() {
            c.write_tls(&mut buf).map_err(|e| e.to_string())?;
        }
        if !buf.is_empty() {
            s.read_tls(&mut buf.as_slice()).map_err(|e| e.to_string())?;
            s.process_new_packets().map_err(|e| format!("server refused: {e}"))?;
        }
        let mut buf = Vec::new();
        while s.wants_write() {
            s.write_tls(&mut buf).map_err(|e| e.to_string())?;
        }
        if !buf.is_empty() {
            c.read_tls(&mut buf.as_slice()).map_err(|e| e.to_string())?;
            c.process_new_packets().map_err(|e| format!("client refused: {e}"))?;
        }
        if !c.is_handshaking() && !s.is_handshaking() {
            return Ok((
                c.negotiated_key_exchange_group().map(|g| g.name()),
                s.negotiated_key_exchange_group().map(|g| g.name()),
            ));
        }
    }
    Err("the handshake did not finish".into())
}

// `*_tests.rs`, so the sim-seam gate reads it as test code (`scripts/check-sim-seams.sh`).
#[cfg(test)]
#[path = "provider_tests.rs"]
mod tests;
