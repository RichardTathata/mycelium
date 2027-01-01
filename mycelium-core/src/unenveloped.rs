//! **Three signatures of this library that do not belong in the signing envelope** ([`crate::sig`]): a KV write's in gossip and a node's identity
//! proof, whose forms are 2.x's, and the DPoP proof an outside identity provider reads (RFC 9449). Everything else that is signed
//! is signed there, an application's own data with `GossipAgent::sign_app`. Two are still to move there, and sign raw bytes where they are
//! made: a member's role claim (`SignedRoleClaim` in `mycelium`) and a CA's commitment to its successor ([`CaCommitment`](crate::tls::CaCommitment)).
//!
//! Each function here makes or checks one kind of record, from its typed fields, and lays out the signed message itself, its tag first. None
//! takes a message. They are public, and hidden from the documentation, because `mycelium` and this crate are two crates; they are
//! not for an application.

use crate::framing::{canonical_sign_bytes, kv_signing_message, GossipUpdate};
use crate::tls::{sign_bytes, verify_bytes};
use ed25519_dalek::SigningKey;

/// A KV write's signature, as [`SignedData`](crate::framing::WireMessage::SignedData) carries it.
pub type KvSignature = ([u8; 32], [u8; 32]);

/// Sign `update` for gossip with `key`.
#[doc(hidden)]
pub fn sign_kv_update(key: &SigningKey, update: &GossipUpdate) -> KvSignature {
    let sig = sign_bytes(key, &kv_signing_message(&canonical_sign_bytes(update)));
    let (mut lo, mut hi) = ([0; 32], [0; 32]);
    lo.copy_from_slice(&sig[..32]);
    hi.copy_from_slice(&sig[32..]);
    (lo, hi)
}

/// What a signature of a KV write is checked against, laid out once for all the keys that are tried.
pub(crate) struct SignedKvUpdate {
    message: Vec<u8>,
    signature: [u8; 64],
}

impl SignedKvUpdate {
    pub(crate) fn of(update: &GossipUpdate, (lo, hi): &KvSignature) -> Self {
        let mut signature = [0; 64];
        signature[..32].copy_from_slice(lo);
        signature[32..].copy_from_slice(hi);
        Self { message: kv_signing_message(&canonical_sign_bytes(update)), signature }
    }

    /// Did `key` sign it?
    pub(crate) fn is_by(&self, key: &[u8; 32]) -> bool {
        verify_bytes(key, &self.message, &self.signature)
    }
}

/// How an identity proof's message begins.
const IDENTITY_PROOF_DOMAIN: &[u8] = b"mycelium.identity/proof/1";

/// The message of an identity proof: the tag, the length of `history` as a little-endian `u32`, and `history`, a node's 32-byte keys one after another.
fn identity_proof_message(history: &[u8]) -> Vec<u8> {
    let mut out = IDENTITY_PROOF_DOMAIN.to_vec();
    out.extend_from_slice(&(history.len() as u32).to_le_bytes());
    out.extend_from_slice(history);
    out
}

/// Prove with `key` that the keys in `history` are its node's.
#[doc(hidden)]
pub fn sign_identity_history(key: &SigningKey, history: &[[u8; 32]]) -> [u8; 64] {
    sign_bytes(key, &identity_proof_message(history.as_flattened()))
}

/// Did `signer` prove `history`, the keys as a record holds them? `false` where it is not whole keys.
#[doc(hidden)]
pub fn identity_history_is_by(signer: &[u8; 32], history: &[u8], signature: &[u8]) -> bool {
    history.len().is_multiple_of(32) && verify_bytes(signer, &identity_proof_message(history), signature)
}

/// A DPoP proof (RFC 9449) for a `POST` to `htu`, signed with `key` (EdDSA), issued at `iat` (seconds) under the id
/// `jti`, carrying the server's `nonce` when it asked for one: `{"typ":"dpop+jwt","alg":"EdDSA","jwk":{"kty":"OKP",
/// "crv":"Ed25519","x":…}}` over `{"jti":…,"htm":"POST","htu":…,"iat":…[,"nonce":…]}`. The identity provider binds the token it
/// issues to the JWK's RFC 7638 thumbprint. Its form is the RFC's, so it cannot be in the envelope.
#[doc(hidden)]
pub fn sign_dpop_proof(key: &SigningKey, htu: &str, iat: u64, jti: u64, nonce: Option<&str>) -> String {
    use base64::Engine as _;
    let b64u = base64::engine::general_purpose::URL_SAFE_NO_PAD;
    let x = b64u.encode(key.verifying_key().to_bytes());
    let header = serde_json::json!({ "typ": "dpop+jwt", "alg": "EdDSA", "jwk": { "kty": "OKP", "crv": "Ed25519", "x": x } });
    let mut payload = serde_json::json!({ "jti": format!("{jti:016x}"), "htm": "POST", "htu": htu, "iat": iat });
    if let Some(n) = nonce {
        payload["nonce"] = n.into();
    }
    let signing_input = format!("{}.{}", b64u.encode(header.to_string()), b64u.encode(payload.to_string()));
    let sig = sign_bytes(key, signing_input.as_bytes());
    format!("{signing_input}.{}", b64u.encode(sig))
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::Engine as _;

    fn key() -> SigningKey {
        SigningKey::from_bytes(&[7; 32])
    }

    fn update(key: &str, value: &[u8]) -> GossipUpdate {
        GossipUpdate { nonce: 1, sender: 2, ttl: 3, is_tombstone: false, timestamp: 4, key: key.into(), value: bytes::Bytes::copy_from_slice(value) }
    }

    fn joined((lo, hi): KvSignature) -> [u8; 64] {
        let mut sig = [0; 64];
        sig[..32].copy_from_slice(&lo);
        sig[32..].copy_from_slice(&hi);
        sig
    }

    /// A KV write's signature is for that write, whatever its remaining hops; not an identity proof's, a DPoP proof's or another write's, even
    /// where a caller chooses the bytes of the write to be those of the other record.
    #[test]
    fn a_kv_signature_is_of_that_write_and_of_nothing_else() {
        let (key, public) = (key(), key().verifying_key().to_bytes());
        let u = update("k", b"v");
        let by = |u: &GossipUpdate, sig: &KvSignature| SignedKvUpdate::of(u, sig).is_by(&public);
        let sig = sign_kv_update(&key, &u);
        assert!(by(&u, &sig) && by(&GossipUpdate { ttl: 1, ..u.clone() }, &sig));
        assert!(!by(&update("k", b"w"), &sig) && !by(&update("l", b"v"), &sig));
        let split = |s: [u8; 64]| (s[..32].try_into().unwrap(), s[32..].try_into().unwrap());
        assert!(!by(&u, &split(sign_identity_history(&key, &[public]))));
        // A write whose value is an identity proof's whole message.
        let message = identity_proof_message(&public);
        assert!(!identity_history_is_by(&public, &public, &joined(sign_kv_update(&key, &update("", &message)))));
    }

    /// An identity proof is for that history of whole keys, and a KV write's signature is none.
    #[test]
    fn an_identity_proof_is_of_that_history_and_of_nothing_else() {
        let (key, public) = (key(), key().verifying_key().to_bytes());
        let sig = sign_identity_history(&key, &[public, [9; 32]]);
        let history = [public, [9; 32]].concat();
        assert!(identity_history_is_by(&public, &history, &sig));
        assert!(!identity_history_is_by(&public, &history[..32], &sig) && !identity_history_is_by(&[9; 32], &history, &sig));
        assert!(!identity_history_is_by(&public, &history, &joined(sign_kv_update(&key, &update("k", &history)))));
        let odd = crate::tls::sign_bytes(&key, &identity_proof_message(&history[..33]));
        assert!(!identity_history_is_by(&public, &history[..33], &odd), "not whole keys, though the signature is good");
    }

    /// A DPoP proof is a JWT of that type whatever the strings in it, and its signature is none of the other two's.
    #[test]
    fn a_dpop_proof_is_a_jwt_of_its_type_and_nothing_else() {
        let (key, public) = (key(), key().verifying_key().to_bytes());
        for htu in ["https://idp.example/token", "mycelium/sig/v3\0", "x.y"] {
            let proof = sign_dpop_proof(&key, htu, 5, 6, Some("n\"once"));
            let parts: Vec<&str> = proof.split('.').collect();
            let read = |p: &str| base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(p).unwrap();
            let json = |p: &str| serde_json::from_slice::<serde_json::Value>(&read(p)).unwrap();
            assert_eq!((parts.len(), json(parts[0])["typ"].as_str(), json(parts[1])["htu"].as_str()), (3, Some("dpop+jwt"), Some(htu)));
            let (sig, signed) = (read(parts[2]), format!("{}.{}", parts[0], parts[1]));
            assert!(verify_bytes(&public, signed.as_bytes(), &sig));
            assert!(!crate::sig::is_enveloped(signed.as_bytes()) && !identity_history_is_by(&public, &public, &sig));
        }
    }
}
