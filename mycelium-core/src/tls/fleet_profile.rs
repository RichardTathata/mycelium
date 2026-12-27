//! **The 3.0 marker on a CA certificate, and the fleet id it carries** (`docs/reference/oid-arcs.md`, arc 67762.2.2).
//!
//! ```text
//! SEQUENCE { version INTEGER (3), fleetId OCTET STRING (32), mlDsa65Key OCTET STRING (1952) }
//! ```
//!
//! A fleet's id is the hash of its **first** CA's two public keys ([`first_fleet_id`]), so nobody can make a first CA
//! under another fleet's id. A successor (generation 1 or later) has other keys and carries the id it was given; that it
//! may is the old CA's signed commitment to say ([`super::CaCommitment`]).
//!
//! [`fleet_profile`] is the one reader. Every CA certificate this crate trusts or issues under passes through it.

use super::{ca_generation, der_tlv, ed25519_key_from_cert_der, tbs_extension_values, CaGenerationError};
use crate::sig::{FleetId, PublicKey, Suite};

/// The marker's OID, **1.3.6.1.4.1.67762.2.2**: a non-critical extension on a CA certificate. Permanent.
pub const FLEET_PROFILE_OID: &[u64] = &[1, 3, 6, 1, 4, 1, 67762, 2, 2];
/// The one version of the marker this build reads and writes.
pub const FLEET_PROFILE_VERSION: u8 = 3;

const ML_DSA_65_KEY: usize = 1952;
const ED25519_KEY: usize = 32;
/// `basicConstraints` (2.5.29.19), content octets.
const BASIC_CONSTRAINTS: &[u8] = &[0x55, 0x1D, 0x13];

/// What a 3.0 CA certificate says of its fleet.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct FleetProfile {
    /// The fleet's id.
    pub fleet: FleetId,
    /// 0 for the CA that founded the fleet; one more for each successor.
    pub generation: u64,
    /// The CA's public key: Ed25519 and ML-DSA-65.
    pub key: PublicKey,
}

/// Why a certificate is not a CA this build trusts or issues under.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum FleetProfileError {
    /// Its `caGeneration` cannot be read.
    Generation(CaGenerationError),
    /// It carries no marker: every CA a 2.x release made, and every CA made by another tool.
    Absent,
    /// The marker is there twice, or its value is not exactly the encoding above.
    Malformed,
    /// The marker is of another version.
    Version(u8),
    /// The certificate is not one for an Ed25519 key, or one of the two keys cannot be used.
    Key,
    /// The certificate does not say it is a CA's.
    NotACa,
    /// The certificate is not signed by its own key: something in it was changed, or another CA issued it.
    NotSelfSigned,
    /// A first CA (generation 0) whose fleet id is not the hash of its own keys.
    NotItsFleet,
    /// A successor whose fleet id is the hash of its own keys: a successor keeps the id its fleet was founded with.
    SuccessorWithItsOwnFleet,
}

impl std::fmt::Display for FleetProfileError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Generation(e) => e.fmt(f),
            Self::Absent => f.write_str("this CA was not made for Mycelium 3.0 (it carries no fleet marker, OID 1.3.6.1.4.1.67762.2.2)"),
            Self::Malformed => f.write_str("its fleet marker (OID 1.3.6.1.4.1.67762.2.2) is malformed, so it is not a CA made for Mycelium 3.0"),
            Self::Version(v) => write!(f, "its fleet marker is version {v}, and this build of Mycelium 3.0 reads version {FLEET_PROFILE_VERSION}"),
            Self::Key => f.write_str("a CA made for Mycelium 3.0 has an Ed25519 key and an ML-DSA-65 key, and this one's cannot be used"),
            Self::NotACa => f.write_str("it is not a CA's certificate, so not a CA made for Mycelium 3.0"),
            Self::NotSelfSigned => f.write_str("it is not signed by its own key, as a CA made for Mycelium 3.0 is: it was changed, or another CA issued it"),
            Self::NotItsFleet => f.write_str("its fleet id is not the hash of its own keys, as a first CA's is in Mycelium 3.0: the marker belongs to another CA"),
            Self::SuccessorWithItsOwnFleet => f.write_str("it is a successor, and its fleet id is its own keys' and not the id its fleet was founded with, as Mycelium 3.0 requires"),
        }
    }
}
impl std::error::Error for FleetProfileError {}

/// The id of the fleet a first CA founds: `SHA-256("mycelium/fleet/v3" 0x00 ‖ Ed25519 key ‖ ML-DSA-65 key)`. `None` when
/// `key` is not a pair.
pub fn first_fleet_id(key: &PublicKey) -> Option<FleetId> {
    if key.suite() != Suite::Pair {
        return None;
    }
    let mut bytes = b"mycelium/fleet/v3\0".to_vec();
    bytes.extend_from_slice(key.as_bytes());
    FleetId::from_bytes(super::sha256(&bytes))
}

/// The marker's DER content octets of the OID. Pinned in a golden.
pub fn fleet_profile_oid_der() -> Vec<u8> {
    super::oid_der(FLEET_PROFILE_OID)
}

/// The marker's value for `fleet` and the ML-DSA-65 half of `key`. `None` when `key` is not a pair.
pub fn fleet_profile_extension_der(fleet: &FleetId, key: &PublicKey) -> Option<Vec<u8>> {
    if key.suite() != Suite::Pair {
        return None;
    }
    Some(encode(fleet.as_bytes(), &key.as_bytes()[ED25519_KEY..]))
}

fn encode(fleet: &[u8], ml_dsa: &[u8]) -> Vec<u8> {
    let mut body = vec![0x02, 1, FLEET_PROFILE_VERSION, 0x04, fleet.len() as u8];
    body.extend_from_slice(fleet);
    body.extend_from_slice(&[0x04, 0x82]);
    body.extend_from_slice(&(ml_dsa.len() as u16).to_be_bytes());
    body.extend_from_slice(ml_dsa);
    let mut out = vec![0x30, 0x82];
    out.extend_from_slice(&(body.len() as u16).to_be_bytes());
    out.extend_from_slice(&body);
    out
}

/// Read a CA certificate: its fleet, its generation and its keys, each checked against the others. Never panics.
///
/// `caGeneration` is read first, so a CA under the retired arc keeps the name of that refusal.
pub fn fleet_profile(ca_cert_der: &[u8]) -> Result<FleetProfile, FleetProfileError> {
    read_profile(ca_cert_der)
}

/// The fleet whose CA certificate `pem` is: a `ca-cert.pem`, as an operator hands it over. Refused: no certificate or more
/// than one, any other block (a private key does not belong in it), and a certificate that is no 3.0 fleet CA's.
pub fn fleet_of_ca_pem(pem: &str) -> Result<FleetId, String> {
    let blocks = super::key_file::blocks(pem).map_err(|e| e.to_string())?;
    match blocks.as_slice() {
        [("CERTIFICATE", der)] => read_profile(der).map(|p| p.fleet).map_err(|e| e.to_string()),
        _ => Err("it must hold one CERTIFICATE block and no other".into()),
    }
}

fn read_profile(ca_cert_der: &[u8]) -> Result<FleetProfile, FleetProfileError> {
    use FleetProfileError as E;
    let generation = ca_generation(ca_cert_der).map_err(E::Generation)?;
    let values = tbs_extension_values(ca_cert_der, &fleet_profile_oid_der()).ok_or(E::Malformed)?;
    let value = match values.as_slice() {
        [] => return Err(E::Absent),
        [one] => *one,
        _ => return Err(E::Malformed),
    };
    let (fleet, ml_dsa) = decode(value)?;
    if !is_ca_certificate(ca_cert_der).ok_or(E::Malformed)? {
        return Err(E::NotACa);
    }
    let ed25519 = ed25519_key_from_cert_der(ca_cert_der).ok_or(E::Key)?;
    let key = PublicKey::from_bytes(Suite::Pair, &[&ed25519[..], ml_dsa].concat()).map_err(|_| E::Key)?;
    let own = first_fleet_id(&key).ok_or(E::Key)?;
    match (generation, own == fleet) {
        (0, false) => return Err(E::NotItsFleet),
        (1.., true) => return Err(E::SuccessorWithItsOwnFleet),
        _ => {}
    }
    if !self_signed(ca_cert_der, &ed25519) {
        return Err(E::NotSelfSigned);
    }
    Ok(FleetProfile { fleet, generation, key })
}

fn decode(value: &[u8]) -> Result<(FleetId, &[u8]), FleetProfileError> {
    use FleetProfileError as E;
    let next = |bytes, tag| der_tlv(bytes).filter(|(t, _, _)| *t == tag).map(|(_, body, rest)| (body, rest)).ok_or(E::Malformed);
    let (body, _) = next(value, 0x30)?;
    let (version, rest) = next(body, 0x02)?;
    match version {
        [FLEET_PROFILE_VERSION] => {}
        [v] => return Err(E::Version(*v)),
        _ => return Err(E::Malformed),
    }
    let (fleet, rest) = next(rest, 0x04)?;
    let (ml_dsa, _) = next(rest, 0x04)?;
    let id = <[u8; 32]>::try_from(fleet).ok().and_then(FleetId::from_bytes).ok_or(E::Malformed)?;
    // One encoding of one value: nothing after it, nothing inside it, no longer form of a length.
    if ml_dsa.len() != ML_DSA_65_KEY || encode(fleet, ml_dsa) != value {
        return Err(E::Malformed);
    }
    Ok((id, ml_dsa))
}

/// Whether a certificate says `basicConstraints cA = TRUE`. `None` when it cannot be walked.
pub fn is_ca_certificate(der: &[u8]) -> Option<bool> {
    let values = tbs_extension_values(der, BASIC_CONSTRAINTS)?;
    let value = match values.as_slice() {
        [] => return Some(false),
        [one] => *one,
        _ => return None,
    };
    let (tag, body, _) = der_tlv(value)?;
    if tag != 0x30 {
        return None;
    }
    Some(matches!(der_tlv(body), Some((0x01, [v], _)) if *v != 0))
}

/// Whether `der`'s signature is `key`'s, over the certificate's own bytes. X.509's form, not the signing envelope's: a CA
/// certificate is placed by hand and is trusted for that, and this finds one that was edited since it was made.
fn self_signed(der: &[u8], key: &[u8; 32]) -> bool {
    let read = || {
        let (_, cert, _) = der_tlv(der)?;
        let (_, _, after) = der_tlv(cert)?;
        let tbs = &cert[..cert.len() - after.len()];
        let (_, _, after) = der_tlv(after)?;
        let (tag, bits, _) = der_tlv(after)?;
        let signature = bits.strip_prefix(&[0])?;
        (tag == 0x03).then(|| super::verify_bytes(key, tbs, signature))
    };
    read().unwrap_or(false)
}
