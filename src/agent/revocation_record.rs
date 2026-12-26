//! **The record that ends one of a node's keys**: [`SignedRevocation`], at
//! `sys/revocation/{node}/{revoked key}/{revoking key}/{kind}`.
//!
//! It says which key, of which [kind](RevocationKind), from which stamp on (the cut-off), and is signed by the node's newer key
//! **pair**, through the envelope (`identity/revocation`). It carries the certificate records of both keys, so it is judged from
//! its own contents: who certified each key, for whom, and which was certified first. One without the revoked key's
//! certificate cannot be written down: rank could not be shown.
//!
//! Who may revoke whom, and what a reader does with a record that counts, is [`revocation`](super::revocation)'s.

use crate::node_id::NodeId;
use mycelium_core::sig::{self, FleetId, SecretKey, Signature};
use mycelium_core::tls::{node_record::MAX_NODE_RECORD, node_uri, sha256, NodeRecord};
use serde::{Deserialize, Serialize};

/// The longest reason a revocation may give, bytes.
pub const MAX_REVOCATION_REASON: usize = 256;

/// The longest encoded record: two certificate records, a pair's signature, and the rest.
pub(crate) const MAX_REVOCATION: usize = 2 * MAX_NODE_RECORD + 4_096;

/// Why a node ended a key. Both kinds end it at once for live use: a write, a vote, a call or a handshake under it is refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum RevocationKind {
    /// The node replaced it, and writes this by itself. What the key signed up to the cut-off stays the node's own.
    Retired,
    /// Somebody else may have used it since the cut-off. Only a person says so.
    Stolen,
}

impl RevocationKind {
    /// Its name in a path, a route's answer and the command line.
    pub fn as_str(self) -> &'static str {
        match self {
            RevocationKind::Retired => "retired",
            RevocationKind::Stolen => "stolen",
        }
    }
}

/// What the newer key signs.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Revocation {
    /// The node whose key ends.
    pub node_id: NodeId,
    /// When this was written, an HLC stamp.
    pub stamp: u64,
    /// The key that ends: its Ed25519 half.
    pub revoked_key: [u8; 32],
    pub kind: RevocationKind,
    /// The last stamp the key may have signed. Never after `stamp`.
    pub cut_off: u64,
    pub reason: Option<String>,
    /// SHA-256 of the certificate record of the key that signs this.
    pub revoker_certificate: [u8; 32],
    /// SHA-256 of the certificate record of the key that ends.
    pub revoked_certificate: [u8; 32],
}

/// A [`Revocation`], both certificate records, and the signature.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SignedRevocation {
    pub revocation: Revocation,
    /// The certificate record ([`NodeRecord`]) of the key that signs.
    pub revoker_record: Vec<u8>,
    /// The certificate record of the key that ends.
    pub revoked_record: Vec<u8>,
    /// `sig::Signature`, by the revoker's pair.
    pub signature: Vec<u8>,
}

/// Why bytes are not a revocation this node reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RevocationRefused {
    TooLong,
    Malformed,
    /// One of its two certificate records is missing, is not the one the signed part names, or is not that node's and key's.
    Certificates,
    /// The key that signs is the key that ends.
    Itself,
    /// Its cut-off is after its own stamp.
    CutOff,
}

impl RevocationRefused {
    pub fn code(self) -> &'static str {
        match self {
            RevocationRefused::TooLong => "too_long",
            RevocationRefused::Malformed => "malformed",
            RevocationRefused::Certificates => "certificates",
            RevocationRefused::Itself => "revokes_itself",
            RevocationRefused::CutOff => "cut_off_after_stamp",
        }
    }
}

/// What the owner says, before it is signed.
pub(crate) struct Ending<'a> {
    pub node: &'a NodeId,
    pub kind: RevocationKind,
    pub cut_off: u64,
    pub stamp: u64,
    pub reason: Option<String>,
    pub revoker_record: Vec<u8>,
    pub revoked_record: Vec<u8>,
}

impl SignedRevocation {
    /// Sign `e` with the pair `key`. `None` when the pieces make no record a reader would take.
    pub(crate) fn sign(fleet: FleetId, key: &SecretKey, e: Ending<'_>) -> Option<Self> {
        let revocation = Revocation {
            node_id: e.node.clone(),
            stamp: e.stamp,
            revoked_key: NodeRecord::parse(&e.revoked_record).ok()?.identity.key,
            kind: e.kind,
            cut_off: e.cut_off,
            reason: e.reason,
            revoker_certificate: sha256(&e.revoker_record),
            revoked_certificate: sha256(&e.revoked_record),
        };
        let signature = sig::sign(&sig::domain::IDENTITY_REVOCATION, fleet, key, &payload(&revocation)?).ok()?.to_bytes();
        let signed = Self { revocation, revoker_record: e.revoker_record, revoked_record: e.revoked_record, signature };
        signed.check().ok()?;
        Some(signed)
    }

    /// The bytes stored, and the ones a transparency leaf commits to (`leaf_hash`).
    pub fn encode(&self) -> bytes::Bytes {
        bytes::Bytes::from(mycelium_core::serde_fixint::to_vec(self).unwrap_or_default())
    }

    /// Read a record, and hold its parts against each other. Says nothing yet about who signed it, or whether the CA made
    /// either certificate.
    pub fn decode(bytes: &[u8]) -> Result<Self, RevocationRefused> {
        if bytes.len() > MAX_REVOCATION {
            return Err(RevocationRefused::TooLong);
        }
        let signed: Self = mycelium_core::serde_fixint::from_slice(bytes).map_err(|_| RevocationRefused::Malformed)?;
        if signed.encode() != bytes {
            return Err(RevocationRefused::Malformed);
        }
        signed.check()?;
        Ok(signed)
    }

    fn check(&self) -> Result<(), RevocationRefused> {
        use RevocationRefused as R;
        let r = &self.revocation;
        if r.reason.as_ref().is_some_and(|why| why.len() > MAX_REVOCATION_REASON) {
            return Err(R::Malformed);
        }
        let uri = node_uri(&r.node_id);
        let of_node = |record: &[u8], digest: &[u8; 32]| -> Option<[u8; 32]> {
            let read = NodeRecord::parse(record).ok()?;
            (sha256(record) == *digest && read.identity.node_uris.contains(&uri)).then_some(read.identity.key)
        };
        let revoker = of_node(&self.revoker_record, &r.revoker_certificate).ok_or(R::Certificates)?;
        if of_node(&self.revoked_record, &r.revoked_certificate) != Some(r.revoked_key) {
            return Err(R::Certificates);
        }
        if revoker == r.revoked_key {
            return Err(R::Itself);
        }
        if r.cut_off > r.stamp { Err(R::CutOff) } else { Ok(()) }
    }

    /// The Ed25519 half of the key that signs.
    pub fn revoker(&self) -> [u8; 32] {
        NodeRecord::parse(&self.revoker_record).map(|r| r.identity.key).unwrap_or_default()
    }

    /// Whether the pair in the revoker's certificate record signed this, in this fleet. Whether that certificate, and the
    /// other, are the fleet CA's is a check of its own.
    pub fn verify_signature(&self, fleet: FleetId) -> bool {
        let Some(pair) = NodeRecord::parse(&self.revoker_record).ok().and_then(|r| r.pair()) else { return false };
        let (Some(payload), Ok(signature)) = (payload(&self.revocation), Signature::from_bytes(&self.signature)) else { return false };
        sig::verify(&sig::domain::IDENTITY_REVOCATION, fleet, &[pair], &payload, &signature).is_ok()
    }

    /// Where it is stored.
    pub fn path(&self) -> String {
        revocation_path(&self.revocation.node_id, &self.revocation.revoked_key, &self.revoker(), self.revocation.kind)
    }
}

fn payload(r: &Revocation) -> Option<Vec<u8>> {
    mycelium_core::serde_fixint::to_vec(r).ok()
}

/// The path of a revocation of `revoked` by `revoker`. The revoking key is part of it, so a thief's later write never replaces
/// the owner's; the kind is too, so calling a retired key stolen leaves both records standing, whichever arrives first.
pub(crate) fn revocation_path(node: &NodeId, revoked: &[u8; 32], revoker: &[u8; 32], kind: RevocationKind) -> String {
    format!("{}{node}/{}/{}/{}", super::revocation::REVOCATION_PREFIX, super::revocation::hex32(revoked), super::revocation::hex32(revoker), kind.as_str())
}
