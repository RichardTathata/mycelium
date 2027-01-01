//! **A key the fleet's CA ends**: [`SignedCaRevocation`], at `sys/ca-revocation/{node}/{key}/{digest}`.
//!
//! A node ends its own earlier keys (`sys/revocation/`), and there the key certified later has the say. That does not help
//! when the thief holds the later key, or the current one. The CA certified both and outranks both: what it signs here counts
//! whatever the dates of any certificate, and no certificate goes with it, since the CA's key is the one a reader already
//! trusts.
//!
//! It is made where the CA's key is, by `mycelium tls revoke`, and any member can carry it into the fleet. It goes on the
//! CA's [issue list](super::issue_list), so neither this CA nor its successor certifies the key again.

use super::key_file;
use crate::node_id::NodeId;
use crate::removal::{KeyEnd, RevocationKind, MAX_REVOCATION_REASON};
use crate::sig::{self, domain::CA_KEY_REVOCATION, FleetId, PublicKey, SecretKey, Signature};
use serde::{Deserialize, Serialize};

/// Where these records are kept in the shared store.
pub const CA_REVOCATION_PREFIX: &str = "sys/ca-revocation/";
/// The PEM label of a record in a file.
pub const CA_REVOCATION_LABEL: &str = "MYCELIUM KEY REVOCATION";
/// The longest encoded record. A longer value is refused unread.
pub const MAX_RECORD: usize = 8_192;

/// What the CA signs.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CaRevocation {
    /// The node whose key ends.
    pub node_id: NodeId,
    /// The key that ends: its Ed25519 half.
    pub revoked_key: [u8; 32],
    pub kind: RevocationKind,
    /// The last stamp the key may have signed. Never after `stamp`.
    pub cut_off: u64,
    /// When this was made, an HLC stamp from the CA host's clock.
    pub stamp: u64,
    pub reason: Option<String>,
}

/// A [`CaRevocation`] and the signature of the CA's key pair.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SignedCaRevocation {
    pub revocation: CaRevocation,
    pub signature: Vec<u8>,
}

impl SignedCaRevocation {
    pub(super) fn sign(ca: &SecretKey, fleet: FleetId, revocation: CaRevocation) -> Result<Self, String> {
        let signature = sig::sign(&CA_KEY_REVOCATION, fleet, ca, &payload(&revocation)).map_err(|e| e.to_string())?.to_bytes();
        let signed = Self { revocation, signature };
        Self::decode(&signed.encode())
    }

    /// The bytes stored.
    pub fn encode(&self) -> Vec<u8> {
        crate::serde_fixint::to_vec(self).unwrap_or_default()
    }

    /// Read a record. Says nothing yet about who signed it.
    pub fn decode(bytes: &[u8]) -> Result<Self, String> {
        if bytes.len() > MAX_RECORD {
            return Err("it is longer than any revocation".into());
        }
        let signed: Self = crate::serde_fixint::from_slice(bytes).map_err(|_| "it is not a revocation by a CA")?;
        let r = &signed.revocation;
        if signed.encode() != bytes || r.reason.as_ref().is_some_and(|why| why.len() > MAX_REVOCATION_REASON) {
            return Err("it is not a revocation by a CA".into());
        }
        if r.cut_off > r.stamp {
            return Err("its cut-off is after it was made".into());
        }
        Ok(signed)
    }

    /// Whether one of `cas`, a fleet CA's key pair, signed this in `fleet`.
    pub fn verify(&self, fleet: FleetId, cas: &[PublicKey]) -> bool {
        Signature::from_bytes(&self.signature).is_ok_and(|s| sig::verify(&CA_KEY_REVOCATION, fleet, cas, &payload(&self.revocation), &s).is_ok())
    }

    /// Where it is stored. The digest of the record is part of it, so nobody can put another genuine one in its place, and one
    /// with an earlier cut-off stands beside it.
    pub fn path(&self) -> String {
        let hex = |b: &[u8]| b.iter().map(|b| format!("{b:02x}")).collect::<String>();
        let r = &self.revocation;
        format!("{CA_REVOCATION_PREFIX}{}/{}/{}", r.node_id, hex(&r.revoked_key), hex(&super::sha256(&self.encode())))
    }

    /// What it says of the key.
    pub fn end(&self) -> KeyEnd {
        match self.revocation.kind {
            RevocationKind::Retired => KeyEnd::retired(self.revocation.cut_off),
            RevocationKind::Stolen => KeyEnd::stolen(self.revocation.cut_off),
        }
    }

    /// The file `mycelium tls revoke` writes.
    pub fn to_pem(&self) -> String {
        let mut out = zeroize::Zeroizing::new(String::new());
        key_file::push_block(&mut out, CA_REVOCATION_LABEL, &self.encode());
        out.to_string()
    }

    /// The one record such a file holds.
    pub fn from_pem(text: &str) -> Result<Self, String> {
        let blocks = key_file::blocks(text).map_err(|e| e.to_string())?;
        match blocks.as_slice() {
            [(label, body)] if *label == CA_REVOCATION_LABEL => Self::decode(body),
            _ => Err(format!("it does not hold one `{CA_REVOCATION_LABEL}` block and nothing else")),
        }
    }
}

fn payload(r: &CaRevocation) -> Vec<u8> {
    crate::serde_fixint::to_vec(r).unwrap_or_default()
}
