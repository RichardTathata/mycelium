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
use crate::knowledge::heads::SignedHead;
use crate::knowledge::store::Head;
use crate::knowledge::{IssuerId, KnowledgeRecord};
use crate::node_id::NodeId;
use mycelium_core::sig;

impl GossipAgent {
    /// This node's current view of every member's identity keys, for
    /// [`crate::knowledge::issuer::verify_issuer`].
    ///
    /// A **snapshot**: the keys a judged certificate record names (current and historical, so a signature made before a
    /// routine rotation still verifies) and, separately, the subset this node has seen **validly revoked**, and the subset the node
    /// replaced, each with the time of it. So too the keys whose certificate has ended, with its end: a member that left, or never renewed, still
    /// said what it said before. They come from the certificate records this node has, each judged as of its own issue.
    /// Revoked keys are kept in `retained` on purpose — a record signed under one is still
    /// attributable as history, and verification reports it as `Revoked` rather than failing it.
    ///
    /// **Take one for a whole batch of records, not one for each**: every call reads every certificate record the node holds, about 11 ms with 1,000
    /// members and 56 ms where 1,000 more have an ended certificate (one core of a laptop, 2027-01-01).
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

    /// Sign `head` with this node's identity key — **only if the stream is this node's**, and `head` continues the one it signed last there:
    /// later, with that one's digest as its `prev`. The same head again is signed again.
    ///
    /// The node holds the newest head of each of its streams, on its disk where it has `[persistence]`, before it answers. So it never makes a
    /// fork of its own, and [`own_knowledge_heads`](Self::own_knowledge_heads) can give them under a new key.
    pub async fn sign_knowledge_head(&self, head: Head) -> Result<SignedHead, SignAsMemberError> {
        let signature = self.sign_issued(Issued::Head, &head.issuer, &head.canonical_bytes())?;
        if head.record.issuer != head.issuer {
            return Err(SignAsMemberError::MismatchedRecord);
        }
        self.own_heads.take(self.own_heads_path(), &head).await?;
        Ok(SignedHead { head, signature })
    }

    /// The newest head of each of this node's streams, **signed under its present key**: what to send again after
    /// [`rotate_identity`](Self::rotate_identity), and after a start, which can take a new key too. Readers refuse a head under the
    /// replaced key until then; the records under it stand. The older heads need no new signature: the newest one names them by digest.
    ///
    /// They are what this node held, never what lies in the shared store, where whoever kept its old key could have put one. Without
    /// `[persistence]` a restarted node holds none, and the application signs its newest heads anew.
    pub async fn own_knowledge_heads(&self) -> Result<Vec<SignedHead>, SignAsMemberError> {
        let held = self.own_heads.all(self.own_heads_path()).await?;
        held.into_iter()
            .map(|head| Ok(SignedHead { signature: self.sign_issued(Issued::Head, &head.issuer, &head.canonical_bytes())?, head }))
            .collect()
    }

    fn own_heads_path(&self) -> Option<std::path::PathBuf> {
        self.config.persistence.as_ref().map(|p| super::own_heads::path(&p.base_path, &self.node_id))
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
/// verifies one, so a routine rotation takes none of them back; `retired` says until when, which the knowledge layer holds a record's
/// date against. One it called stolen does not.
pub(crate) fn member_keys_of(ctx: &super::TaskCtx) -> HashMap<NodeId, MemberKeys> {
    keys_of(ctx, true)
}

/// The same for what takes effect **now** — a mandate, a grant, a possession proof, a revocation checkpoint — where a retired
/// key is refused as a stolen one is: whoever kept a copy of it could sign one.
#[cfg(feature = "gateway")]
pub(crate) fn live_member_keys_of(ctx: &super::TaskCtx) -> HashMap<NodeId, MemberKeys> {
    keys_of(ctx, false)
}

/// The keys whose certificate has ended, by member, with the end.
fn ended_certificates(ctx: &super::TaskCtx) -> HashMap<NodeId, HashMap<[u8; 32], u64>> {
    let (rows, now) = (super::revocation::AllRows::of(ctx), mycelium_core::sim_seam::wall_now_ms());
    let ended = |node: &NodeId| {
        let certificates = rows.certificates_of(ctx, node);
        // Who has no ended certificate has no such key, and judging the others is most of the work.
        if !certificates.iter().any(|c| mycelium_core::tls::record_ends_ms(c).is_some_and(|ends| ends <= now)) {
            return HashMap::new();
        }
        let signers = super::audit_history::signers_by(ctx, node, &certificates);
        signers.ends().filter(|(_, ends_ms)| *ends_ms <= now).collect::<HashMap<_, _>>()
    };
    rows.nodes().map(|node| (node.clone(), ended(node))).filter(|(_, keys)| !keys.is_empty()).collect()
}

/// `past`: also the keys a member replaced, and those whose certificate has ended, for a reader that holds a record's date against the end.
fn keys_of(ctx: &super::TaskCtx, past: bool) -> HashMap<NodeId, MemberKeys> {
    let ended_of = if past { ended_certificates(ctx) } else { HashMap::new() };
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
    for (node, keys) in &ended_of {
        let entry = out.entry(node.clone()).or_default();
        for k in keys.keys() {
            if !entry.retained.contains(k) {
                entry.retained.push(*k);
            }
        }
    }
    // Post-360 plan row Q: a key is revoked — ended, or called stolen — *for the node that revoked it* (and a removed member's
    // keys for everyone) — the same answer every other verifier of a node's key reads.
    for (node, entry) in out.iter_mut() {
        // A removed member has no key that counts, whichever of them the removal named or this node knew when it took the removal up.
        let removed = ctx.removed.is_node_removed(node);
        let certificate_ended = |k: &[u8; 32]| ended_of.get(node).and_then(|keys| keys.get(k)).copied();
        let mut trusted = entry.retained.clone();
        trusted.retain(|k| !removed && {
            let mut one = vec![*k];
            ctx.retain_trusted(node, &mut one);
            !one.is_empty() || (past && ctx.is_key_retired(node, k)) || (certificate_ended(k).is_some() && !ctx.is_key_revoked(node, k))
        });
        if node == &ctx.node_id && let Some(t) = ctx.tls.get() {
            let cur = t.verifying_key_bytes();
            if !trusted.contains(&cur) { trusted.push(cur); }
        }
        // A key neither trusted nor revoked is one whose certificate record this node has not judged: it says nothing yet
        // about who signed, so it is not offered, and a record under it reads as unknown rather than as revoked.
        entry.retained.retain(|k| trusted.contains(k) || removed || ctx.is_key_revoked(node, k));
        entry.revoked = entry.retained.iter().filter(|k| !trusted.contains(*k)).copied().collect();
        if past {
            let replaced = |k: &[u8; 32]| ctx.is_key_retired(node, k).then(|| ctx.key_standing.end_of(node, k)).flatten();
            let until = |k: &[u8; 32]| replaced(k).map(|end| mycelium_core::hlc::physical_ms(end.cut_off)).into_iter().chain(certificate_ended(k)).min();
            entry.retired = entry.retained.iter().filter(|k| !entry.revoked.contains(*k)).filter_map(|k| Some((*k, until(k)?))).collect();
        }
    }
    out
}
