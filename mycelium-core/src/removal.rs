//! **Removed members** (Boundary H closure plan C5, [`docs/design/member-removal.md`]).
//!
//! The operator's statement that an identity is no longer one of us, applied. The root crate
//! verifies an operator-signed removal and records it here; this crate's transport consults it on
//! the per-message path and at the TLS handshake:
//!
//! - a ping, a signal or a gossip update **originated** by a removed node is dropped;
//! - a peer presenting a removed identity key is refused at the handshake, so it cannot rejoin by
//!   reconnecting.
//!
//! Monotonic: there is no un-removal. A removed identity is readmitted only as a **new** identity.
//! Lock-free (`papaya`), because the per-message path reads it.
//!
//! [`docs/design/member-removal.md`]: ../../../docs/design/member-removal.md

use crate::node_id::NodeId;

/// The set of removed members, by node id, by `id_hash` (what a gossip update names as its
/// origin), and by identity key (what a TLS certificate and a signature carry).
#[derive(Default)]
pub struct RemovedSet {
    nodes: papaya::HashSet<NodeId>,
    hashes: papaya::HashSet<u64>,
    keys: papaya::HashSet<[u8; 32]>,
    /// Bumped (`Release`) after every [`Self::remove`] has inserted its entries, so a reader that loads it (`Acquire`)
    /// and finds it moved sees them. What a live mesh session compares to decide whether to re-judge its peer's key
    /// (`connection.rs`, `handle_connection`; C5's follow-up to #936). Lock-free: no lock-order row.
    generation: std::sync::atomic::AtomicU64,
}

impl std::fmt::Debug for RemovedSet {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RemovedSet").field("nodes", &self.nodes.len()).field("keys", &self.keys.len()).finish()
    }
}

impl RemovedSet {
    /// Record `node` as removed, with every identity `key` it is known to hold. Idempotent.
    pub fn remove(&self, node: &NodeId, keys: impl IntoIterator<Item = [u8; 32]>) {
        self.nodes.pin().insert(node.clone());
        self.hashes.pin().insert(node.id_hash());
        let k = self.keys.pin();
        for key in keys {
            k.insert(key);
        }
        self.generation.fetch_add(1, std::sync::atomic::Ordering::Release);
    }

    /// How many removals this set has taken ([`Self::remove`] calls, idempotent ones included): a value that moves
    /// whenever the set may have grown. Loaded `Acquire`, so the entries of every removal it counts are visible.
    pub fn generation(&self) -> u64 {
        self.generation.load(std::sync::atomic::Ordering::Acquire)
    }

    /// Has `node` been removed?
    pub fn is_node_removed(&self, node: &NodeId) -> bool {
        !self.nodes.is_empty() && self.nodes.pin().contains(node)
    }

    /// Has the node with this `id_hash` been removed? (Gossip updates carry only the hash.)
    pub fn is_hash_removed(&self, id_hash: u64) -> bool {
        !self.hashes.is_empty() && self.hashes.pin().contains(&id_hash)
    }

    /// Is `key` a removed member's identity key?
    pub fn is_key_removed(&self, key: &[u8; 32]) -> bool {
        !self.keys.is_empty() && self.keys.pin().contains(key)
    }

    /// Every removed identity key.
    pub fn keys(&self) -> Vec<[u8; 32]> {
        self.keys.pin().iter().copied().collect()
    }

    /// Every removed node.
    pub fn nodes(&self) -> Vec<NodeId> {
        self.nodes.pin().iter().cloned().collect()
    }

    /// Has anyone been removed? (A fast path: the common case is an empty set.)
    pub fn is_empty(&self) -> bool {
        self.nodes.is_empty()
    }
}

/// One node's key standing, as this node has judged it (post-360 plan row Q,
/// `docs/design/revocation-authority.md`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NodeStanding {
    /// `Some` once the node has an in-window certificate record naming it (it is **anchored**): its
    /// trusted keys are then exactly these, and no key without standing verifies as it — not a bare
    /// or first-sighted identity key, not a legacy handshake anchor. `None` for a node without one
    /// (a legacy node): its keys are judged as before row Q, from `peer_keys`.
    pub anchored: Option<std::collections::HashSet<[u8; 32]>>,
    /// The keys the node has ended, retired or stolen, by a revocation this node counted, and from when. Kept for good
    /// (across a restart, through the journal under `[persistence]`), even once the key leaves
    /// [`anchored`](Self::anchored) (the newest-16 cap, a saturated node).
    pub ended: std::collections::HashMap<[u8; 32], KeyEnd>,
}

/// The longest reason a revocation may give, bytes.
pub const MAX_REVOCATION_REASON: usize = 256;

/// Why a key was ended. Both kinds end it at once for live use: a write, a vote, a call or a handshake under it is refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, serde::Serialize, serde::Deserialize)]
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

/// How a node ended one of its keys: the **earliest** cut-off its counted revocations name, whatever order they came in. Cut-offs are
/// HLC stamps. A node keeps the revocations of a limited number of signers for each key, so after the CA ended one of those signers
/// this can be later than the earliest that still stands: `docs/design/revocation-authority.md` §2.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KeyEnd {
    /// The last stamp the key may have signed, over revocations of either kind.
    pub cut_off: u64,
    /// The same over revocations that call the key stolen. `None` for a key that was only retired: what it signed up to
    /// the cut-off is its node's own.
    pub stolen: Option<u64>,
}

impl KeyEnd {
    /// A key its node replaced.
    pub fn retired(cut_off: u64) -> Self {
        Self { cut_off, stolen: None }
    }

    /// A key a thief may have used from `since` on.
    pub fn stolen(since: u64) -> Self {
        Self { cut_off: since, stolen: Some(since) }
    }

    /// Both: the earlier cut-off of each, so the order does not matter.
    pub fn and(self, other: Self) -> Self {
        Self { cut_off: self.cut_off.min(other.cut_off), stolen: [self.stolen, other.stolen].into_iter().flatten().min() }
    }
}

/// Every node's [`NodeStanding`], read by every verifier of a node's key through
/// [`crate::CoreCtx::trusted_keys`] / [`crate::CoreCtx::retain_trusted`]. Written only by the root
/// crate's fold (`src/agent/revocation.rs`), which replaces a node's standing as a whole. Lock-free,
/// because the per-message path reads it.
#[derive(Default)]
pub struct KeyStanding {
    by_node: papaya::HashMap<NodeId, std::sync::Arc<NodeStanding>>,
    /// **No legacy class** (identity-and-lifecycle I2, R1; 3.0): set when every root this node trusts is a 3.0 CA, so on
    /// every node that has started with `[tls]` — computed by `NodeTls` whenever the root set is built, at start and at
    /// each change of roots, never from `succession/`. While it is set, a node with no standing, or with
    /// `anchored: None`, has no trusted key ([`Self::is_distrusted`] is true for every key of it). Stored `Release`,
    /// loaded `Acquire`. Lock-free: no lock-order row.
    legacy_closed: std::sync::atomic::AtomicBool,
    /// The roots generation the last **complete** fold judged under, plus one (`0`: none yet) — so a reader can tell a
    /// standing judged under the current roots from one the fold has not yet re-judged (#805's review F10).
    judged_under_plus1: std::sync::atomic::AtomicU64,
    /// Nodes whose certificate record a connection is applying and judging now, by id hash ([`Self::judging`]).
    #[cfg(feature = "tls")]
    judging: papaya::HashMap<u64, u32>,
    /// Certificate records judged with their key still not trusted — dated ahead of this node's clock, past a cap — by
    /// digest, and the roots generation they were judged under ([`Self::judge_again`]).
    #[cfg(feature = "tls")]
    judged: papaya::HashMap<[u8; 32], u64>,
    /// Certificate records whose certificate and endorsement a connection has checked, by digest: the roots generation, and
    /// for how long its dates let that stand ([`Self::is_proven`]).
    #[cfg(feature = "tls")]
    proven: papaya::HashMap<[u8; 32], (u64, crate::tls::CertSpan)>,
    /// Mesh TLS handshakes refused by the fleet's own certificate checks, one counter per
    /// [`HandshakeRefusal`](crate::bounds::HandshakeRefusal) — closure plan C5's follow-up to #936. Held here because
    /// both certificate verifiers already hold this node's `KeyStanding` (and the agent's is `CoreCtx::key_standing`), so
    /// no verifier is given a new handle. **Detection, not prevention**: the refusal is unchanged. Handshakes, not
    /// peers: a removed member that keeps redialling counts once a dial. Both sides: a peer dialling in and a peer this
    /// node (or its bulk fetch) dials. `GET /stats` `mesh_handshakes_refused` (+ `_by_reason`).
    handshake_refusals: [std::sync::atomic::AtomicU64; 8],
    /// When a peer's ended certificate was last named in the log, on the monotonic clock, ns; 0 for never.
    #[cfg(feature = "tls")]
    ended_named_at: std::sync::atomic::AtomicU64,
}

// One counter per reason: a reason added to `HandshakeRefusal::ALL` without one fails the build here.
const _: () = assert!(crate::bounds::HandshakeRefusal::ALL.len() == 8);

/// The most records [`KeyStanding::judge_again`] and [`KeyStanding::proven`] each remember.
#[cfg(feature = "tls")]
const MAX_JUDGED_RECORDS: usize = 4_096;

/// A node whose certificate record is being applied and judged ([`KeyStanding::judging`]).
#[cfg(feature = "tls")]
pub(crate) struct Judging<'a> {
    standing: &'a KeyStanding,
    node: u64,
}

#[cfg(feature = "tls")]
impl Drop for Judging<'_> {
    fn drop(&mut self) {
        self.standing.judging.pin().compute(self.node, |held| match held {
            Some((_, n)) if *n > 1 => papaya::Operation::Insert(n - 1),
            Some(_) => papaya::Operation::Remove,
            None => papaya::Operation::Abort(()),
        });
    }
}

impl std::fmt::Debug for KeyStanding {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("KeyStanding").field("nodes", &self.by_node.len()).finish()
    }
}

impl KeyStanding {
    /// Counts one mesh TLS handshake refused for `reason` (C5's follow-up to #936). A relaxed increment, on the
    /// refusal path only.
    pub fn count_handshake_refusal(&self, reason: crate::bounds::HandshakeRefusal) {
        self.handshake_refusals[reason as usize].fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        #[cfg(feature = "metrics")]
        metrics::counter!("gossip_mesh_handshakes_refused_total", "reason" => reason.name()).increment(1);
    }

    /// Count a handshake refused because the peer's certificate has ended, and say whose and since when, once a minute at the most.
    /// **The name is the certificate's word**: this is before the peer has shown that it holds the key, so whoever kept a copy of a
    /// certificate that was since renewed can cause it.
    #[cfg(feature = "tls")]
    pub(crate) fn name_ended(&self, names: &[String], ended_ms: u64) {
        use std::sync::atomic::Ordering::Relaxed;
        self.count_handshake_refusal(crate::bounds::HandshakeRefusal::Ended);
        let (now, last) = (crate::sim_seam::mono_now_ns().max(1), self.ended_named_at.load(Relaxed));
        if (last == 0 || now.saturating_sub(last) >= 60_000_000_000) && self.ended_named_at.compare_exchange(last, now, Relaxed, Relaxed).is_ok() {
            tracing::warn!(
                certificate_names = names.join(", "),
                "refused a connection under a certificate that ended {}. If that node's own certificate has ended, renew it (`mycelium tls renew` on the CA's host) and put the file in its place there; if not, somebody uses an old copy: the names are the certificate's, and prove nothing about who called",
                crate::tls::utc(ended_ms)
            );
        }
    }

    /// Handshakes refused for `reason` ([`Self::count_handshake_refusal`]).
    pub fn handshakes_refused_at(&self, reason: crate::bounds::HandshakeRefusal) -> u64 {
        self.handshake_refusals[reason as usize].load(std::sync::atomic::Ordering::Relaxed)
    }

    /// Handshakes refused for every reason: `GET /stats` `mesh_handshakes_refused`.
    pub fn handshakes_refused(&self) -> u64 {
        crate::bounds::HandshakeRefusal::ALL.iter().map(|r| self.handshakes_refused_at(*r)).sum()
    }

    /// Say that a connection is applying a certificate record of the node with this id hash, until the guard is dropped: a
    /// frame that node signed, read from another connection meanwhile, waits for the outcome.
    #[cfg(feature = "tls")]
    pub(crate) fn judging(&self, node: u64) -> Judging<'_> {
        self.judging.pin().update_or_insert(node, |n| n + 1, 1);
        Judging { standing: self, node }
    }

    #[cfg(feature = "tls")]
    pub(crate) fn is_judging(&self, node: u64) -> bool {
        !self.judging.is_empty() && self.judging.pin().contains_key(&node)
    }

    /// Whether the record with this digest was found to be the CA's under roots generation `generation`, and is valid now.
    #[cfg(feature = "tls")]
    pub(crate) fn is_proven(&self, digest: &[u8; 32], generation: u64, now_ms: u64) -> bool {
        self.proven.pin().get(digest).is_some_and(|(g, span)| *g == generation && span.holds(now_ms))
    }

    /// Remember that it was. Only the CA's own records get here, so nobody else can fill this; it is emptied when full.
    #[cfg(feature = "tls")]
    pub(crate) fn proven(&self, digest: [u8; 32], generation: u64, span: crate::tls::CertSpan) {
        let proven = self.proven.pin();
        if proven.len() >= MAX_JUDGED_RECORDS {
            proven.clear();
        }
        proven.insert(digest, (generation, span));
    }

    /// Whether the record with this digest is to be judged under roots generation `generation`: `false` once it has been,
    /// so one sent over and over is judged once. Only records the fleet's CA issued are remembered, so nobody else can fill
    /// this; it is emptied when full.
    #[cfg(feature = "tls")]
    pub(crate) fn judge_again(&self, digest: [u8; 32], generation: u64) -> bool {
        let judged = self.judged.pin();
        if judged.get(&digest) == Some(&generation) {
            return false;
        }
        if judged.len() >= MAX_JUDGED_RECORDS {
            judged.clear();
        }
        judged.insert(digest, generation);
        true
    }

    /// Replace `node`'s standing.
    pub fn set(&self, node: &NodeId, standing: NodeStanding) {
        self.by_node.pin().insert(node.clone(), std::sync::Arc::new(standing));
    }

    /// `node`'s standing, if this node has judged one.
    pub fn get(&self, node: &NodeId) -> Option<std::sync::Arc<NodeStanding>> {
        if self.by_node.is_empty() {
            return None;
        }
        self.by_node.pin().get(node).cloned()
    }

    /// The node with this `id_hash` among those judged (a `SignedData` frame names its signer by hash).
    pub fn node_by_hash(&self, id_hash: u64) -> Option<NodeId> {
        if self.by_node.is_empty() {
            return None;
        }
        self.by_node.pin().iter().find(|(n, _)| n.id_hash() == id_hash).map(|(n, _)| n.clone())
    }

    /// How `node` ended `key`, if it has.
    pub fn end_of(&self, node: &NodeId, key: &[u8; 32]) -> Option<KeyEnd> {
        self.get(node)?.ended.get(key).copied()
    }

    /// Has `node` revoked `key`, as retired or as stolen? Either way it is no key for live use: not for a write, a vote, a
    /// call or a handshake.
    pub fn is_revoked(&self, node: &NodeId, key: &[u8; 32]) -> bool {
        self.end_of(node, key).is_some()
    }

    /// A node that has revoked `key`, if any. A revocation counts only with a certificate the CA made for the revoked key
    /// and that node, so this finds the key's owner and no other node's revocation.
    pub fn revoker_of(&self, key: &[u8; 32]) -> Option<NodeId> {
        if self.by_node.is_empty() {
            return None;
        }
        self.by_node.pin().iter().find(|(_, s)| s.ended.contains_key(key)).map(|(n, _)| n.clone())
    }

    /// Is `key` **not** a key this node trusts for `node`, whatever else holds it — revoked, or, for an
    /// anchored node, not one of its anchored keys? With [legacy closed](Self::legacy_closed) (I2, R1), also every key
    /// of a node with no standing or with `anchored: None`: such a node has no trusted key, so this fails closed where
    /// it was permissive (#796's review, must-address 7).
    pub fn is_distrusted(&self, node: &NodeId, key: &[u8; 32]) -> bool {
        match self.get(node) {
            Some(s) => {
                s.ended.contains_key(key)
                    || match s.anchored.as_ref() {
                        Some(a) => !a.contains(key),
                        None => self.legacy_closed(),
                    }
            }
            None => self.legacy_closed(),
        }
    }

    /// Whether any node's judged standing anchors `key` (#805's review F10: a session closed at a change of roots whose
    /// peer key already has standing under the new roots predates the change, rather than coming from an old-root peer).
    pub fn anchors_key(&self, key: &[u8; 32]) -> bool {
        !self.by_node.is_empty() && self.by_node.pin().iter().any(|(_, s)| s.anchored.as_ref().is_some_and(|a| a.contains(key)))
    }

    /// Record that a complete fold judged every standing under roots generation `generation` (the revocation fold).
    pub fn set_judged_under(&self, generation: u64) {
        self.judged_under_plus1.store(generation.saturating_add(1), std::sync::atomic::Ordering::Release);
    }

    /// The roots generation the last complete fold judged under, if any.
    pub fn judged_under(&self) -> Option<u64> {
        self.judged_under_plus1.load(std::sync::atomic::Ordering::Acquire).checked_sub(1)
    }

    /// Whether this node has no legacy class (I2, R1; 3.0): every root it trusts is a 3.0 CA.
    pub fn legacy_closed(&self) -> bool {
        self.legacy_closed.load(std::sync::atomic::Ordering::Acquire)
    }

    /// Set [`Self::legacy_closed`] — by `NodeTls`, whenever it builds the root set.
    pub fn set_legacy_closed(&self, closed: bool) {
        self.legacy_closed.store(closed, std::sync::atomic::Ordering::Release);
    }

    /// Every node with a judged standing.
    pub fn nodes(&self) -> Vec<NodeId> {
        self.by_node.pin().iter().map(|(n, _)| n.clone()).collect()
    }

    /// Has anything been judged? (A fast path: the common case before row Q's records exist.)
    pub fn is_empty(&self) -> bool {
        self.by_node.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_removal_is_seen_by_node_hash_and_key_and_nothing_else() {
        let r = RemovedSet::default();
        let gone = NodeId::new("127.0.0.1", 7001).unwrap();
        let stays = NodeId::new("127.0.0.1", 7002).unwrap();
        assert!(r.is_empty() && !r.is_node_removed(&gone));
        r.remove(&gone, [[1u8; 32], [2u8; 32]]);
        assert!(r.is_node_removed(&gone) && r.is_hash_removed(gone.id_hash()));
        assert!(r.is_key_removed(&[1u8; 32]) && r.is_key_removed(&[2u8; 32]));
        assert!(!r.is_node_removed(&stays) && !r.is_hash_removed(stays.id_hash()) && !r.is_key_removed(&[3u8; 32]));
    }

    #[test]
    fn a_standing_is_per_node_and_an_anchored_node_trusts_only_its_anchors() {
        let k = KeyStanding::default();
        let owner = NodeId::new("127.0.0.1", 7011).unwrap();
        let other = NodeId::new("127.0.0.1", 7012).unwrap();
        assert!(k.is_empty() && !k.is_distrusted(&owner, &[1u8; 32]));
        k.set(&owner, NodeStanding {
            anchored: Some([[2u8; 32], [3u8; 32]].into_iter().collect()),
            ended: [([3u8; 32], KeyEnd::retired(9))].into_iter().collect(),
        });
        assert!(k.is_distrusted(&owner, &[1u8; 32]), "not anchored");
        assert!(!k.is_distrusted(&owner, &[2u8; 32]));
        assert!(k.is_distrusted(&owner, &[3u8; 32]) && k.is_revoked(&owner, &[3u8; 32]), "anchored, revoked");
        assert!(!k.is_distrusted(&other, &[3u8; 32]), "the owner's standing says nothing about another node");
        assert_eq!(k.node_by_hash(owner.id_hash()), Some(owner.clone()));
    }

    /// The earliest cut-off holds, in either order, and one that calls the key stolen is not hidden by an earlier retirement.
    #[test]
    fn the_earliest_cut_off_holds_whatever_the_order() {
        let ends = [KeyEnd::retired(50), KeyEnd::stolen(70), KeyEnd::stolen(60), KeyEnd::retired(55)];
        for start in 0..ends.len() {
            let all = (0..ends.len()).map(|i| ends[(start + i) % ends.len()]).reduce(KeyEnd::and).unwrap();
            assert_eq!(all, KeyEnd { cut_off: 50, stolen: Some(60) });
        }
    }

    /// **R1 (identity-and-lifecycle I2), the standing half of exit 15.** With legacy closed, a node with no standing and
    /// a node with `anchored: None` have no trusted key — `is_distrusted` fails closed where it was permissive (#796's
    /// review, must-address 7) — and an anchored node is judged exactly as before. Seen failing first with the flag
    /// ignored in `is_distrusted`: the legacy node's key was not distrusted.
    #[test]
    fn with_legacy_closed_a_node_without_standing_has_no_trusted_key() {
        let k = KeyStanding::default();
        let anchored = NodeId::new("127.0.0.1", 7021).unwrap();
        let legacy = NodeId::new("127.0.0.1", 7022).unwrap();
        let unjudged = NodeId::new("127.0.0.1", 7023).unwrap();
        k.set(&anchored, NodeStanding { anchored: Some([[2u8; 32]].into_iter().collect()), ended: Default::default() });
        k.set(&legacy, NodeStanding { anchored: None, ended: Default::default() });
        assert!(!k.legacy_closed());
        assert!(!k.is_distrusted(&legacy, &[5u8; 32]) && !k.is_distrusted(&unjudged, &[5u8; 32]), "open: legacy judged as before");
        k.set_legacy_closed(true);
        assert!(k.is_distrusted(&legacy, &[5u8; 32]), "closed: anchored None trusts nothing");
        assert!(k.is_distrusted(&unjudged, &[5u8; 32]), "closed: no standing trusts nothing");
        assert!(!k.is_distrusted(&anchored, &[2u8; 32]) && k.is_distrusted(&anchored, &[3u8; 32]), "an anchored node as before");
        let empty = KeyStanding::default();
        empty.set_legacy_closed(true);
        assert!(empty.is_distrusted(&unjudged, &[5u8; 32]), "closed with nothing judged at all");
    }

    /// A record found to be the CA's is not looked at again **under the same roots, while its certificate is valid**: after a change
    /// of roots, past its end, or with a clock before its beginning, it is.
    #[cfg(feature = "tls")]
    #[test]
    fn a_proven_record_is_proven_for_its_roots_and_while_it_is_valid() {
        let k = KeyStanding::default();
        k.proven([1; 32], 4, crate::tls::CertSpan::between(10_000, 20_000, 15_000));
        assert!(k.is_proven(&[1; 32], 4, 10_000) && k.is_proven(&[1; 32], 4, 20_999));
        assert!(!k.is_proven(&[1; 32], 5, 15_000), "under other roots");
        assert!(!k.is_proven(&[1; 32], 4, 21_000), "once its certificate has ended");
        assert!(!k.is_proven(&[1; 32], 4, 9_999), "before it begins");
        assert!(!k.is_proven(&[2; 32], 4, 15_000), "another record");
    }
}
