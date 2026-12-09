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

use rustls::crypto::{CryptoProvider, KeyProvider, SupportedKxGroup, WebPkiSupportedAlgorithms};
use rustls::pki_types::PrivateKeyDer;
use rustls::sign::SigningKey;
use rustls::{NamedGroup, SignatureScheme};
use webpki::aws_lc_rs as algs;

/// The hybrid group a node offers first: X25519 combined with ML-KEM-768.
pub const HYBRID_KEY_EXCHANGE: NamedGroup = NamedGroup::X25519MLKEM768;

/// The provider every Mycelium TLS configuration is built with: rustls's aws-lc-rs provider, with
/// [`HYBRID_KEY_EXCHANGE`] moved to the front of its key-exchange groups. Built once per process.
///
/// **Its signature algorithms are `ring`'s former set, not aws-lc-rs's** ([`CLASSICAL_SIGNATURE_ALGORITHMS`]): PQ1
/// changes key exchange only. aws-lc-rs's own list adds ML-DSA-44/65/87, ECDSA P-521 and the P-256/P-384-with-SHA-512
/// variants; widening what a node verifies is PQ3's decision, taken deliberately, not a side effect of a provider swap.
pub fn crypto_provider() -> Arc<CryptoProvider> {
    static PROVIDER: OnceLock<Arc<CryptoProvider>> = OnceLock::new();
    Arc::clone(PROVIDER.get_or_init(|| {
        let mut provider = rustls::crypto::aws_lc_rs::default_provider();
        prefer_hybrid(&mut provider.kx_groups);
        provider.signature_verification_algorithms = CLASSICAL_SIGNATURE_ALGORITHMS;
        provider.key_provider = &CLASSICAL_KEYS;
        Arc::new(provider)
    }))
}

/// The signing keys a Mycelium config loads: the keys `ring` loaded before PQ1, refused at load otherwise.
///
/// aws-lc-rs's loader (`any_supported_type`) also takes ECDSA P-521 and ML-DSA keys, and RSA keys up to 8192 bits
/// where `ring` stopped at 4096. Taken whole, an operator's gateway would start on such a key and fail at handshake
/// time instead of at configuration (#940's review, round 2). Every load path goes through the provider's
/// `key_provider` — the gateway's PEM pair, the node-certificate signer, `with_single_cert`, `with_client_auth_cert` —
/// so this one check covers them.
#[derive(Debug)]
struct ClassicalKeys;

static CLASSICAL_KEYS: ClassicalKeys = ClassicalKeys;

impl KeyProvider for ClassicalKeys {
    fn load_private_key(&self, der: PrivateKeyDer<'static>) -> Result<Arc<dyn SigningKey>, rustls::Error> {
        let rsa_as_ring = rsa_loads_on_ring(&der);
        let key = aws_lc_rs_keys().load_private_key(der)?;
        let schemes = CLASSICAL_SIGNATURE_ALGORITHMS.supported_schemes();
        if key.choose_scheme(&schemes).is_none() {
            return Err(rustls::Error::General(format!(
                "a {:?} signing key cannot sign with any scheme Mycelium accepts before post-quantum plan PQ3 \
                 (ECDSA P-256 or P-384, Ed25519, RSA 2048-4096 bits)",
                key.algorithm(),
            )));
        }
        if key.algorithm() == rustls::SignatureAlgorithm::RSA && !rsa_as_ring {
            return Err(rustls::Error::General(
                "an RSA signing key outside 2048-4096 bits: Mycelium loads the RSA keys it loaded before PQ1".into(),
            ));
        }
        Ok(key)
    }

    fn fips(&self) -> bool {
        aws_lc_rs_keys().fips()
    }
}

fn aws_lc_rs_keys() -> &'static dyn KeyProvider {
    rustls::crypto::aws_lc_rs::default_provider().key_provider
}

/// Whether `ring` would load `der` as an RSA signing key (2048 to 4096 bits) — the bound before PQ1.
fn rsa_loads_on_ring(der: &PrivateKeyDer<'_>) -> bool {
    match der {
        PrivateKeyDer::Pkcs8(k) => ring::signature::RsaKeyPair::from_pkcs8(k.secret_pkcs8_der()).is_ok(),
        PrivateKeyDer::Pkcs1(k) => ring::signature::RsaKeyPair::from_der(k.secret_pkcs1_der()).is_ok(),
        _ => false,
    }
}

/// The certificate and handshake signature algorithms every Mycelium verifier accepts: exactly the set rustls
/// 0.23.46's `ring` provider accepted before PQ1 (ECDSA P-256 and P-384 with SHA-256 and SHA-384, Ed25519, RSA PSS and
/// PKCS#1 at 2048–8192 bits — `ring` verified RSA signatures up to 8192 bits but loaded signing keys only up to 4096,
/// which is why the key loader's bound is the narrower one), computed by aws-lc-rs. No ML-DSA, no P-521, no ECDSA
/// with SHA-512 (post-quantum plan PQ1; PQ3 widens it). A test holds it equal to `ring`'s list, entry for entry.
pub static CLASSICAL_SIGNATURE_ALGORITHMS: WebPkiSupportedAlgorithms = WebPkiSupportedAlgorithms {
    all: &[
        algs::ECDSA_P256_SHA256,
        algs::ECDSA_P256_SHA384,
        algs::ECDSA_P384_SHA256,
        algs::ECDSA_P384_SHA384,
        algs::ED25519,
        algs::RSA_PSS_2048_8192_SHA256_LEGACY_KEY,
        algs::RSA_PSS_2048_8192_SHA384_LEGACY_KEY,
        algs::RSA_PSS_2048_8192_SHA512_LEGACY_KEY,
        algs::RSA_PKCS1_2048_8192_SHA256,
        algs::RSA_PKCS1_2048_8192_SHA384,
        algs::RSA_PKCS1_2048_8192_SHA512,
        algs::RSA_PKCS1_2048_8192_SHA256_ABSENT_PARAMS,
        algs::RSA_PKCS1_2048_8192_SHA384_ABSENT_PARAMS,
        algs::RSA_PKCS1_2048_8192_SHA512_ABSENT_PARAMS,
    ],
    mapping: &[
        (SignatureScheme::ECDSA_NISTP384_SHA384, &[algs::ECDSA_P384_SHA384, algs::ECDSA_P256_SHA384]),
        (SignatureScheme::ECDSA_NISTP256_SHA256, &[algs::ECDSA_P256_SHA256, algs::ECDSA_P384_SHA256]),
        (SignatureScheme::ED25519, &[algs::ED25519]),
        (SignatureScheme::RSA_PSS_SHA512, &[algs::RSA_PSS_2048_8192_SHA512_LEGACY_KEY]),
        (SignatureScheme::RSA_PSS_SHA384, &[algs::RSA_PSS_2048_8192_SHA384_LEGACY_KEY]),
        (SignatureScheme::RSA_PSS_SHA256, &[algs::RSA_PSS_2048_8192_SHA256_LEGACY_KEY]),
        (SignatureScheme::RSA_PKCS1_SHA512, &[algs::RSA_PKCS1_2048_8192_SHA512]),
        (SignatureScheme::RSA_PKCS1_SHA384, &[algs::RSA_PKCS1_2048_8192_SHA384]),
        (SignatureScheme::RSA_PKCS1_SHA256, &[algs::RSA_PKCS1_2048_8192_SHA256]),
    ],
};

/// Install [`crypto_provider`] as the rustls process default **if none is installed**; never overwrite one. Returns
/// whether the process default now offers the hybrid group first (`false`: another provider was installed first, and
/// is kept).
///
/// Mycelium's own configs never read the process default; a rustls client other code builds does — a
/// `ClientConfig::builder()`, or a reqwest client on its rustls backend, which falls back to `ring` (classical) when
/// none is installed. An embedder calls this first in its `main` to have those offer the hybrid group whatever runs
/// first; otherwise they get it only once a Mycelium TLS config is built (`ensure_crypto_provider`). The `mycelium`
/// binary calls it too, where it is harmless; **it does not reach the binary's reqwest clients** (the CLI's calls to its
/// gateway, the node's LLM, A2A, MCP, egress and OIDC clients), which run on reqwest's default backend, the platform TLS
/// library (native-tls), whose key exchange is that library's — post-quantum plan row PQ1b.
pub fn install_process_default() -> bool {
    let _ = CryptoProvider::clone(&crypto_provider()).install_default();
    CryptoProvider::get_default()
        .and_then(|p| p.kx_groups.first())
        .is_some_and(|g| g.name() == HYBRID_KEY_EXCHANGE)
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
