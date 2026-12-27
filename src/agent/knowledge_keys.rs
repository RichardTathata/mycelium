//! The node side of **issuer binding** (Boundary H plan item P1).
//!
//! [`crate::knowledge::issuer`] is pure: it verifies a record against a reader's view of member keys
//! and configured external issuers. This supplies that view from a live node, and lets a node sign a
//! knowledge record **only as itself**.
//!
//! Gated on `compliance` because the member path's two inputs live there: the retained identity-key
//! set (`peer_keys`, learned from `sys/identity/`) and the validated revocations (`sys/revocation/`).
//! A key counts as a member's only once a certificate record this node has judged names it: one that came in an
//! identity record alone, or whose certificate is not judged yet, is not offered, and a record signed under it reads as
//! unknown.

use std::collections::HashMap;

use super::GossipAgent;
use crate::knowledge::issuer::{Issued, MemberKeys, SignAsMemberError};
use crate::knowledge::store::Head;
use crate::knowledge::{IssuerId, KnowledgeRecord};
use crate::node_id::NodeId;
use mycelium_core::sig;

impl GossipAgent {
    /// This node's current view of every member's identity keys, for
    /// [`crate::knowledge::issuer::verify_issuer`].
    ///
    /// A **snapshot**: the keys a judged certificate record names (current and historical, so a signature made before a
    /// routine rotation still verifies) and, separately, the subset this node has seen **validly revoked**.
    /// Revoked keys are kept in `retained` on purpose — a record signed under one is still
    /// attributable as history, and verification reports it as `Revoked` rather than failing it.
    ///
    /// Includes this node itself, with its current key, even before its own `sys/identity` write has
    /// cycled back through the watcher.
    pub fn knowledge_member_keys(&self) -> HashMap<NodeId, MemberKeys> {
        member_keys_of(&self.task_ctx)
    }
    /// Sign `record` with this node's identity key — **only if the record is issued by this node**
    /// ([`IssuerId::for_node`] of this node's id).
    ///
    /// The refusal is the point: this API never produces a signature a reader would check against
    /// another member's keys. The signature is for this node's fleet ([`fleet_id`](Self::fleet_id)) and counts in no other.
    pub fn sign_knowledge_record(
        &self,
        record: &KnowledgeRecord,
    ) -> Result<sig::Signature, SignAsMemberError> {
        self.sign_issued(Issued::Record, record.issuer(), &record.canonical_bytes())
    }

    /// Sign `head` with this node's identity key — **only if the stream is this node's**, as
    /// [`sign_knowledge_record`](Self::sign_knowledge_record).
    pub fn sign_knowledge_head(&self, head: &Head) -> Result<sig::Signature, SignAsMemberError> {
        self.sign_issued(Issued::Head, &head.issuer, &head.canonical_bytes())
    }

    fn sign_issued(&self, what: Issued, issuer: &IssuerId, payload: &[u8]) -> Result<sig::Signature, SignAsMemberError> {
        if issuer != &IssuerId::for_node(&self.node_id) {
            return Err(SignAsMemberError::NotThisMember { issuer: issuer.clone() });
        }
        let tls = self.task_ctx.tls.get().ok_or(SignAsMemberError::NoIdentity)?;
        let key = sig::SecretKey::ed25519(&tls.signing_key());
        // It fails without a fleet, which is given, or for a key of another suite, which this is not.
        what.sign(issuer, payload, &key, Some(tls.fleet())).map_err(|_| SignAsMemberError::NoIdentity)
    }
}

/// The member-key snapshot behind [`GossipAgent::knowledge_member_keys`], from a task context: for records that **stand** and
/// say when they were made (a knowledge record, a member's removal, a capability policy). A key its node retired still
/// verifies one, so a routine rotation takes none of them back. One it called stolen does not.
pub(crate) fn member_keys_of(ctx: &super::TaskCtx) -> HashMap<NodeId, MemberKeys> {
    keys_of(ctx, true)
}

/// The same for what takes effect **now** — a mandate, a grant, a possession proof, a revocation checkpoint — where a retired
/// key is refused as a stolen one is: whoever kept a copy of it could sign one.
#[cfg(feature = "gateway")]
pub(crate) fn live_member_keys_of(ctx: &super::TaskCtx) -> HashMap<NodeId, MemberKeys> {
    keys_of(ctx, false)
}

fn keys_of(ctx: &super::TaskCtx, past: bool) -> HashMap<NodeId, MemberKeys> {
    let mut out: HashMap<NodeId, MemberKeys> = HashMap::new();
    for (node, keys) in ctx.peer_keys.pin().iter() {
        let entry = out.entry(node.clone()).or_default();
        for k in keys {
            if !entry.retained.contains(k) {
                entry.retained.push(*k);
            }
        }
    }
    // Row Q: an anchored node's certified keys are retained (attributable) too, even when no identity
    // record put them in `peer_keys`.
    for node in ctx.key_standing.nodes() {
        if let Some(s) = ctx.key_standing.get(&node) {
            let entry = out.entry(node.clone()).or_default();
            for k in s.anchored.iter().flatten() {
                if !entry.retained.contains(k) {
                    entry.retained.push(*k);
                }
            }
        }
    }
    if let Some(t) = ctx.tls.get() {
        let entry = out.entry(ctx.node_id.clone()).or_default();
        let cur = t.verifying_key_bytes();
        if !entry.retained.contains(&cur) {
            entry.retained.insert(0, cur);
        }
    }
    // Post-360 plan row Q: a key is revoked — ended, or called stolen — *for the node that revoked it* (and a removed member's
    // keys for everyone) — the same answer every other verifier of a node's key reads.
    for (node, entry) in out.iter_mut() {
        let mut trusted = entry.retained.clone();
        trusted.retain(|k| {
            let mut one = vec![*k];
            ctx.retain_trusted(node, &mut one);
            !one.is_empty() || (past && ctx.is_key_retired(node, k))
        });
        if node == &ctx.node_id && let Some(t) = ctx.tls.get() {
            let cur = t.verifying_key_bytes();
            if !trusted.contains(&cur) { trusted.push(cur); }
        }
        // A key neither trusted nor revoked is one whose certificate record this node has not judged: it says nothing yet
        // about who signed, so it is not offered, and a record under it reads as unknown rather than as revoked.
        entry.retained.retain(|k| trusted.contains(k) || ctx.is_key_revoked(node, k));
        entry.revoked = entry.retained.iter().filter(|k| !trusted.contains(*k)).copied().collect();
    }
    out
}
