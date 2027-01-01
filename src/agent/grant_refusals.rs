//! **A refusal of a grant request, signed by the node that answered it** (#1222): `grant/{holder}/{request}/refused`. Any member can write
//! there, so every reader goes by the signature ([`at`]): what does not verify is no refusal, and is counted. A copy under another
//! request's key does not verify, since the signature names the request.
//!
//! What it does not do: say who may refuse. Any member can sign one in its own name, as it can sign a grant. An agent goes by the
//! nodes it takes grants from ([`for_the_agent`]). And a member can remove a refusal: the node that answered remembers it
//! ([`stands`]), and to the other nodes the request is open again until it expires.

use super::{gateway_caller, TaskCtx};
use mycelium_core::sig;
use serde::{Deserialize, Serialize};
use std::sync::atomic::Ordering;

/// The value of `…/refused`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Refusal {
    /// `{holder}/{request}`, as the record's key names them.
    pub(crate) grant: String,
    /// The node that answered, whose key signs.
    pub(crate) node: String,
    /// The principal that refused, as that node says.
    pub(crate) issuer: String,
    pub(crate) reason: String,
    pub(crate) at_ms: u64,
    /// The node's signature over [`Refusal::payload`], as `grant/refusal` in its fleet.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) sig: Option<String>,
}

impl Refusal {
    /// What the signature covers: the grant, the node, the issuer and the reason, each a little-endian `u32` length and its bytes; then
    /// `at_ms`, little-endian.
    fn payload(&self) -> Vec<u8> {
        let mut out = Vec::new();
        for field in [&self.grant, &self.node, &self.issuer, &self.reason] {
            gateway_caller::put_field(&mut out, field.as_bytes());
        }
        out.extend_from_slice(&self.at_ms.to_le_bytes());
        out
    }

    /// This node's refusal of the request at `base` (`grant/{holder}/{request}`); `None` without an identity.
    pub(crate) fn signed(ctx: &TaskCtx, base: &str, issuer: &str, reason: String, at_ms: u64) -> Option<Self> {
        let grant = base.strip_prefix("grant/")?.to_string();
        let mut r = Self { grant, node: ctx.node_id.to_string(), issuer: issuer.to_string(), reason, at_ms, sig: None };
        r.sig = Some(gateway_caller::sign_as(ctx, &sig::domain::GRANT_REFUSAL, &r.payload())?);
        Some(r)
    }

    /// The refusal in `bytes` that names the request at `base`, and the node it says signed it.
    fn naming(base: &str, bytes: &[u8]) -> Option<(Self, crate::node_id::NodeId, String)> {
        let r: Self = serde_json::from_slice(bytes).ok()?;
        let node = r.node.parse().ok().filter(|_| base.strip_prefix("grant/") == Some(r.grant.as_str()))?;
        let sig = r.sig.clone()?;
        Some((r, node, sig))
    }
}

/// **The refusal of the request at `base`, as the node it names signed it for that request**, under a key of that node's that counts today;
/// anything else there is absent, and counted (`/stats` `grant_refusals_unverified`, in reads).
pub(crate) fn at(ctx: &TaskCtx, base: &str) -> Option<Refusal> {
    let bytes = mycelium_core::ops::kv_get(ctx, &format!("{base}/refused"))?;
    let read = Refusal::naming(base, &bytes).filter(|(r, node, sig)| {
        verified_once(ctx, &ctx.grant_refusal_verdicts, &sig::domain::GRANT_REFUSAL, (base, &bytes), node, || Some(r.payload()), sig)
    });
    if read.is_none() {
        ctx.grant_refusals_unverified.fetch_add(1, Ordering::Relaxed);
    }
    read.map(|(r, ..)| r)
}

/// How many verdicts are remembered; past that the memory starts over.
const VERDICTS_AT_MOST: usize = 16_384;

/// What a verdict was given on, and the verdict: the SHA-256 of the record, whose size a member chooses, and the keys of the node it names.
pub(crate) type Verdict = ([u8; 32], Vec<sig::PublicKey>, bool);
/// The verdicts on one kind of record, by its request's key.
pub(crate) type Verdicts = papaya::HashMap<String, Verdict>;

/// Whether `node` signed `payload` in `domain`, as the record `bytes` at `base` says, **verified once** for as long as the record and the node's keys stay as they
/// are: the lists are read at every write under `grant/`, and any member can write such records in numbers.
pub(crate) fn verified_once(
    ctx: &TaskCtx, verdicts: &Verdicts, domain: &sig::Domain<sig::Fleet>, (base, bytes): (&str, &[u8]), node: &crate::node_id::NodeId,
    payload: impl FnOnce() -> Option<Vec<u8>>, carried: &str,
) -> bool {
    use sha2::Digest as _;
    let record: [u8; 32] = sha2::Sha256::digest(bytes).into();
    let keys = gateway_caller::verifying_public_keys_for(ctx, node);
    let verdicts = verdicts.pin();
    if let Some((on, under, verdict)) = verdicts.get(base)
        && *on == record
        && *under == keys
    {
        return *verdict;
    }
    let verdict = payload().is_some_and(|p| gateway_caller::signed_under(ctx, domain, &keys, &p, carried));
    if verdicts.len() >= VERDICTS_AT_MOST {
        verdicts.clear();
    }
    verdicts.insert(base.to_string(), (record, keys, verdict));
    verdict
}

/// **Was the request at `base` refused**, by a signed refusal or by this node's own memory of its answer, which no member can remove?
pub(crate) fn stands(ctx: &TaskCtx, base: &str, now_ms: u64) -> bool {
    remembered(ctx, base, now_ms) || at(ctx, base).is_some()
}

/// Whether this node refused the request at `base` itself, and remembers it.
pub(crate) fn remembered(ctx: &TaskCtx, base: &str, now_ms: u64) -> bool {
    ctx.grant_decisions_spent.held(base, now_ms) == Some(super::grant_spent::Answer::Refused)
}

/// [`at`], for the agent that waits at this node: only of a node it takes grants from. Another member refuses in its own name what it could
/// not grant.
pub(crate) fn for_the_agent(ctx: &TaskCtx, base: &str) -> Option<Refusal> {
    let request = base.rsplit('/').next()?;
    let entitled = |r: &Refusal| {
        let by = r.node.parse().ok().and_then(|n| crate::mandate::PrincipalId::new(gateway_caller::node_principal(&n)));
        by.is_some_and(|by| ctx.execution_authority.get().is_some_and(|a| a.takes_grants_from(request, &by)))
    };
    at(ctx, base).filter(entitled)
}

/// When this node signed the refusal in `bytes` at `base`, under today's key or one it has replaced since; `None` for one that is not its
/// own. For the collector.
pub(crate) fn own_at(ctx: &TaskCtx, base: &str, bytes: &[u8]) -> Option<u64> {
    let (r, node, sig) = Refusal::naming(base, bytes)?;
    (node == ctx.node_id && gateway_caller::signed_by_node_once(ctx, &sig::domain::GRANT_REFUSAL, &node, &r.payload(), &sig, r.at_ms)).then_some(r.at_ms)
}

#[cfg(test)]
mod tests {
    use super::Refusal;

    /// **What a refusal signs is what the vectors state**, made without this code; the states are the record's own JSON without its
    /// signature.
    #[test]
    fn a_refusals_payload_is_the_vectors() {
        let file: serde_json::Value = serde_json::from_str(include_str!("../../tests/fixtures/sig-v3/grant__refusal.json")).unwrap();
        for vector in file["vectors"].as_array().unwrap() {
            let record: Refusal = serde_json::from_value(vector["states"].clone()).unwrap();
            assert_eq!(serde_json::to_value(&record).unwrap(), vector["states"]);
            let ours: String = record.payload().iter().map(|b| format!("{b:02x}")).collect();
            assert_eq!(ours, vector["payload_hex"].as_str().unwrap());
        }
    }
}
