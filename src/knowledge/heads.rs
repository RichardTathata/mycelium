//! **Signed heads, verified ancestry, durable checkpoints** (Boundary H item K2) —
//! [`docs/design/knowledge-validity.md`](../../../docs/design/knowledge-validity.md) §3.
//!
//! # The gap this closes
//!
//! A stream head (`knowledge/head/{issuer}/{stream}`) was an unsigned pointer with a `seq`, and
//! [`KnowledgeStore::advance_head`](super::store::KnowledgeStore::advance_head) accepted any higher
//! `seq`. That catches a replayed *older* head. It does not catch a **higher** head from a
//! different history: a reader holding head 10 could be handed head 12 from a branch that diverged
//! at 9, and "higher sequence" would have been taken as "newer". Nor was a head authenticated at
//! all.
//!
//! # What a reader now does with an offered head
//!
//! 1. **Authenticate it** through issuer binding's two admissible paths
//!    ([`SignedHead::authenticity`]). A head that fails reads as absent. A head signed under a revoked key is
//!    refused: a head is a *present-tense* claim, and a revoked key has no present standing. So is one under a key the member has
//!    replaced; below a head under the present key, which fixes it by digest, either still links.
//! 2. **Compare it with the checkpoint** — the latest head this reader has verified *by ancestry* for
//!    the stream:
//!    - lower `seq` → [`HeadVerdict::StaleHead`];
//!    - same `seq`, same head → [`HeadVerdict::AlreadyHeld`]; different head → a **fork**;
//!    - higher `seq` → advance **only** through an unbroken chain of signed heads, linked by
//!      [`Head::prev`], back to the checkpoint.
//! 3. **Report what the chain shows:** a verified extension advances; missing links are
//!    [`HeadVerdict::ContinuityUnavailable`] and the checkpoint stays; a chain that diverges before
//!    the checkpoint is [`HeadVerdict::ForkedStream`], and both heads are retained and reported.
//!
//! # Durable, or it protects nothing across a restart
//!
//! A reader that forgot its checkpoints on restart would accept a rolled-back head as the first it
//! had ever seen. So [`HeadCheckpoints`] **loads** its state from a [`CheckpointStore`] when opened —
//! and refuses to open if that state is unreadable, rather than starting empty — and **persists**
//! every advance *before* reporting it. A persist failure is [`HeadVerdict::CheckpointNotPersisted`]
//! and the checkpoint does not move.
//!
//! This module defines the contract. [`MemoryCheckpointStore`] is **not durable** and exists for
//! tests. The durable reader is [`super::durable::DurableHeadCheckpoints`] (Boundary H item K3a):
//! every advance is fsynced to the node-local journal before it is reported, and the journal is
//! replayed when the reader reopens.
//!
//! # Trust on first use, stated
//!
//! The first head a reader sees for a stream has nothing to be checked against, so it becomes the
//! checkpoint once authenticated. Continuity is guaranteed **from the first checkpoint on**, never
//! before it.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};

use mycelium_core::sig;

use super::issuer::{
    key_is_ended, Authenticity, Issued, MemberKeySource, SignIssuedError, TrustedExternalIssuers, UnverifiableReason,
};
use super::store::Head;
use super::IssuerId;

/// A head together with its issuer's signature over [`Head::canonical_bytes`]: for the member's fleet, or, by an outside issuer,
/// for none.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SignedHead {
    /// The head.
    pub head: Head,
    /// Its issuer's signature. One base64 string in JSON.
    pub signature: sig::Signature,
}

impl SignedHead {
    /// `head`, signed with `key` as its issuer's: for `fleet` if the issuer is a member, for no fleet otherwise. A node signs
    /// its own with `GossipAgent::sign_knowledge_head`; this is for an outside issuer, which passes `None`.
    pub fn sign(head: Head, key: &sig::SecretKey, fleet: Option<sig::FleetId>) -> Result<Self, SignIssuedError> {
        let signature = Issued::Head.sign(&head.issuer, &head.canonical_bytes(), key, fleet)?;
        Ok(Self { head, signature })
    }

    /// Whether, and under which key, its issuer signed it, for a reader of `fleet` (`GossipAgent::fleet_id`).
    pub fn authenticity(&self, fleet: Option<sig::FleetId>, members: &impl MemberKeySource, external: &TrustedExternalIssuers) -> Authenticity {
        Issued::Head.verify(&self.head.issuer, &self.head.canonical_bytes(), &self.signature, fleet, members, external)
    }
}

/// What a reader holds for one stream: the latest head verified by ancestry.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Checkpoint {
    /// Its sequence number.
    pub seq: u64,
    /// Its [`Head::digest`].
    pub digest: [u8; 32],
    /// The key that signed it, as the reader last saw it signed. If the issuer calls that key stolen, the checkpoint may be the thief's.
    pub key: [u8; 32],
}

/// A checkpoint that gave way to a head under its issuer's present key, because the key that signed it was called stolen.
///
/// **It is kept for good, since the issuer can do this to its own stream**: call its key stolen and offer a new first head. What this reader
/// held before is then the only sign that there was a longer history.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Replaced {
    /// What the reader held, and the key that had signed it.
    pub checkpoint: Checkpoint,
    /// When it gave way, on the reader's clock.
    pub at_ms: u64,
}

/// What a reader holds of one stream.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Held {
    pub(crate) checkpoint: Checkpoint,
    /// In order.
    pub(crate) replaced: Vec<Replaced>,
}

/// A fork: two authenticated, incompatible heads for one stream. Both are kept; neither wins.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ForkRecord {
    /// Whose stream.
    pub issuer: IssuerId,
    /// Which stream.
    pub stream: String,
    /// What the reader held.
    pub held: Checkpoint,
    /// The incompatible head it was offered.
    pub offered: SignedHead,
    /// The checkpoint it forked from has since given way after a theft ([`HeadCheckpoints::replaced`]). The thief may have made the fork, or the
    /// issuer.
    pub before_theft: bool,
}

/// What a reader concluded about an offered head.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HeadVerdict {
    /// Verified by ancestry and persisted. `from` is `None` for a stream's first head (trust on first
    /// use).
    Advanced {
        /// The previous checkpoint's `seq`, if any.
        from: Option<u64>,
        /// The new checkpoint's `seq`.
        to: u64,
    },
    /// The same head the reader already holds.
    AlreadyHeld,
    /// The checkpoint was signed with a key the issuer has since called stolen, so it may be the thief's, and this head, under the
    /// issuer's present key, did not extend it. **It took the checkpoint's place**, whatever the two numbers: a thief that moved
    /// the stream on would otherwise block it here for good. Counted ([`HeadCheckpoints::replaced_after_theft`]).
    ReplacedAfterTheft {
        /// What the reader held.
        held: u64,
        /// What it holds now.
        now: u64,
    },
    /// Lower than the checkpoint: a replay, ignored.
    StaleHead {
        /// What the reader holds.
        held: u64,
        /// What was offered.
        offered: u64,
    },
    /// Higher than the checkpoint, but the chain back to it could not be obtained. The checkpoint
    /// stays. Insufficient evidence — not acceptance, and not a fork.
    ContinuityUnavailable {
        /// What the reader holds.
        held: u64,
        /// What was offered.
        offered: u64,
    },
    /// Authenticated, and incompatible with the checkpoint: a different head at the same `seq`, or a
    /// chain that diverges before reaching it. Both are retained ([`HeadCheckpoints::forks`]).
    ForkedStream {
        /// What the reader holds.
        held: u64,
        /// What was offered.
        offered: u64,
    },
    /// The head does not point at a record of its own issuer.
    MismatchedRecord,
    /// No admissible path authenticates the head. It reads as absent.
    Unverifiable(UnverifiableReason),
    /// Authentic, but signed under a key its issuer has revoked. A head is a present-tense claim.
    SignedUnderRevokedKey,
    /// Signed under a key its issuer has replaced, so whoever kept a copy of it could have. A head says how the stream stands now: the
    /// issuer signs it again under its present key.
    SignedUnderRetiredKey,
    /// The advance was verified but could not be persisted, so it was **not** taken.
    CheckpointNotPersisted(String),
}

/// Where a reader's checkpoints live between restarts.
///
/// [`load`](Self::load) returns what was last persisted, or `None` for a reader that has never
/// persisted anything. An **error** means "state exists and cannot be read" — which
/// [`HeadCheckpoints::open`] treats as fatal rather than as empty.
pub trait CheckpointStore: Send + Sync {
    /// The last persisted state, if any.
    fn load(&self) -> Result<Option<Vec<u8>>, String>;
    /// Persist `state`, replacing what was there. Must not return `Ok` until the state would
    /// survive a restart of this store's backing medium.
    fn persist(&self, state: &[u8]) -> Result<(), String>;
}

/// An in-memory [`CheckpointStore`]. **Not durable**: it survives only as long as the value does.
/// For tests, and for simulating a restart by opening a second [`HeadCheckpoints`] over a clone.
///
/// One lock (lock-order table row 41): a leaf, held only for a synchronous copy.
#[derive(Clone, Debug, Default)]
pub struct MemoryCheckpointStore {
    inner: Arc<Mutex<MemoryState>>,
}

#[derive(Debug, Default)]
struct MemoryState {
    bytes: Option<Vec<u8>>,
    fail_persist: bool,
}

impl MemoryCheckpointStore {
    /// An empty store.
    pub fn new() -> Self {
        Self::default()
    }

    /// Make every later `persist` fail — to test that an unpersisted advance is not taken.
    pub fn fail_persists(&self, fail: bool) {
        self.inner.lock().expect("lock").fail_persist = fail;
    }

    /// Replace the stored bytes — to test that unreadable state is refused.
    pub fn overwrite(&self, bytes: Vec<u8>) {
        self.inner.lock().expect("lock").bytes = Some(bytes);
    }
}

impl CheckpointStore for MemoryCheckpointStore {
    fn load(&self) -> Result<Option<Vec<u8>>, String> {
        Ok(self.inner.lock().map_err(|e| e.to_string())?.bytes.clone())
    }

    fn persist(&self, state: &[u8]) -> Result<(), String> {
        let mut inner = self.inner.lock().map_err(|e| e.to_string())?;
        if inner.fail_persist {
            return Err("persist refused (test)".to_string());
        }
        inner.bytes = Some(state.to_vec());
        Ok(())
    }
}

/// The persisted form: versioned, one entry per stream.
#[derive(Serialize, Deserialize)]
struct PersistedState {
    version: u32,
    streams: Vec<(IssuerId, String, Held)>,
}

/// Version 1 is 2.x's, which does not say what key signed a checkpoint.
const STATE_VERSION: u32 = 2;

/// Why [`HeadCheckpoints::open`] refused to start.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OpenError {
    /// The store could not be read.
    Load(String),
    /// State exists but is not a readable checkpoint set. Starting empty instead would silently
    /// reset rollback protection, so the reader does not start.
    Unreadable(String),
}

impl std::fmt::Display for OpenError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Load(e) => write!(f, "checkpoint store could not be read: {e}"),
            Self::Unreadable(e) => write!(f, "persisted checkpoints are unreadable: {e}"),
        }
    }
}

impl std::error::Error for OpenError {}

/// A reader's per-stream checkpoints, verified by ancestry and persisted before they move.
pub struct HeadCheckpoints<S: CheckpointStore> {
    store: S,
    streams: BTreeMap<(IssuerId, String), Held>,
    forks: Vec<ForkRecord>,
    replaced: u64,
}

impl<S: CheckpointStore> HeadCheckpoints<S> {
    /// Open over `store`, loading whatever it last persisted. Refuses unreadable state.
    pub fn open(store: S) -> Result<Self, OpenError> {
        let streams = match store.load().map_err(OpenError::Load)? {
            None => BTreeMap::new(),
            Some(bytes) => {
                // The version first: an older state does not decode, and that alone would not say what it is.
                #[derive(Deserialize)]
                struct Version {
                    version: u32,
                }
                let unreadable = |e: serde_json::Error| OpenError::Unreadable(e.to_string());
                if serde_json::from_slice::<Version>(&bytes).map_err(unreadable)?.version == 1 {
                    return Err(OpenError::Unreadable("Mycelium 2.x wrote it, and 3.0 reads none of its data: open an empty store".into()));
                }
                let state: PersistedState = serde_json::from_slice(&bytes).map_err(unreadable)?;
                if state.version != STATE_VERSION {
                    return Err(OpenError::Unreadable(format!("it is of version {}, and this release reads {STATE_VERSION}", state.version)));
                }
                state.streams.into_iter().map(|(i, s, held)| ((i, s), held)).collect()
            }
        };
        Ok(Self { store, streams, forks: Vec::new(), replaced: 0 })
    }

    /// The checkpoint held for `(issuer, stream)`.
    pub fn checkpoint(&self, issuer: &IssuerId, stream: &str) -> Option<Checkpoint> {
        self.streams.get(&(issuer.clone(), stream.to_string())).map(|held| held.checkpoint)
    }

    /// The checkpoints this reader held for `(issuer, stream)` that gave way after a theft, in order. Kept over a restart. Empty for a stream
    /// whose history this reader has followed without a break since it first saw it.
    pub fn replaced(&self, issuer: &IssuerId, stream: &str) -> &[Replaced] {
        self.streams.get(&(issuer.clone(), stream.to_string())).map_or(&[], |held| held.replaced.as_slice())
    }

    /// How many checkpoints gave way to a head under their issuer's present key, because the key that signed them was called stolen, since
    /// this reader was opened.
    pub fn replaced_after_theft(&self) -> u64 {
        self.replaced
    }

    /// Every fork this reader has seen since it was opened. Never resolved here. One from a checkpoint that has given way after a theft says so
    /// ([`ForkRecord::before_theft`]).
    pub fn forks(&self) -> &[ForkRecord] {
        &self.forks
    }

    /// **Offer a head**, with whatever intermediate heads the presenter or the reader's own fetch
    /// supplied. The intermediates are only a pool to build the chain from: each one used is
    /// authenticated in turn, and any that do not fit are ignored.
    ///
    /// An advance is persisted through this reader's [`CheckpointStore`] before it is reported.
    pub fn offer(
        &mut self,
        offered: &SignedHead,
        intermediates: &[SignedHead],
        fleet: Option<sig::FleetId>,
        members: &impl MemberKeySource,
        external: &TrustedExternalIssuers,
    ) -> HeadVerdict {
        match self.evaluate(offered, intermediates, fleet, members, external) {
            Evaluation::Final(verdict) => verdict,
            Evaluation::Fork(fork, verdict) => {
                self.forks.push(*fork);
                verdict
            }
            Evaluation::Advance(pending) => {
                let bytes = match self.state_with(&pending) {
                    Ok(b) => b,
                    Err(e) => return HeadVerdict::CheckpointNotPersisted(e),
                };
                // Persist first: an advance that would not survive a restart is not taken.
                if let Err(e) = self.store.persist(&bytes) {
                    return HeadVerdict::CheckpointNotPersisted(e);
                }
                self.apply(pending)
            }
        }
    }

    /// **Decide what an offer would do, without doing it** — the first half of a two-phase offer,
    /// for a durable wrapper that must persist before it applies (Boundary H item K3a).
    pub(crate) fn evaluate(
        &self,
        offered: &SignedHead,
        intermediates: &[SignedHead],
        fleet: Option<sig::FleetId>,
        members: &impl MemberKeySource,
        external: &TrustedExternalIssuers,
    ) -> Evaluation {
        let head = &offered.head;
        if head.record.issuer != head.issuer {
            return Evaluation::Final(HeadVerdict::MismatchedRecord);
        }
        let signer = match authenticate(offered, false, fleet, members, external) {
            Ok(signer) => signer,
            Err(refusal) => return Evaluation::Final(refusal),
        };

        let key = (head.issuer.clone(), head.stream.clone());
        let next = Checkpoint { seq: head.seq, digest: head.digest(), key: signer };
        let Some(Held { checkpoint: held, replaced }) = self.streams.get(&key) else {
            // Trust on first use: nothing to check continuity against.
            let next = Held { checkpoint: next, replaced: Vec::new() };
            return Evaluation::Advance(PendingAdvance { key, verdict: HeadVerdict::Advanced { from: None, to: head.seq }, next });
        };
        let mut replaced = replaced.clone();
        let verdict = match self.against(*held, offered, intermediates, next, fleet, members, external) {
            Against::Advance(verdict) => verdict,
            Against::Final(_) | Against::Fork if key_is_ended(&head.issuer, &held.key, members, external) => {
                replaced.push(Replaced { checkpoint: *held, at_ms: mycelium_core::sim_seam::wall_now_ms() });
                HeadVerdict::ReplacedAfterTheft { held: held.seq, now: head.seq }
            }
            Against::Final(verdict) => return Evaluation::Final(verdict),
            Against::Fork => return fork(key, *held, offered.clone()),
        };
        Evaluation::Advance(PendingAdvance { key, verdict, next: Held { checkpoint: next, replaced } })
    }

    /// The offered head, authentic and under a key that counts now, against the checkpoint held.
    #[allow(clippy::too_many_arguments)] // `evaluate`'s own, and what it found
    fn against(
        &self,
        held: Checkpoint,
        offered: &SignedHead,
        intermediates: &[SignedHead],
        next: Checkpoint,
        fleet: Option<sig::FleetId>,
        members: &impl MemberKeySource,
        external: &TrustedExternalIssuers,
    ) -> Against {
        let (head, offered_digest) = (&offered.head, next.digest);

        if head.seq < held.seq {
            return Against::Final(HeadVerdict::StaleHead { held: held.seq, offered: head.seq });
        }
        if head.seq == held.seq {
            if offered_digest == held.digest {
                // Signed again: the checkpoint rests on the key it has now, so a theft of the earlier one no longer touches it.
                return if next.key == held.key { Against::Final(HeadVerdict::AlreadyHeld) } else { Against::Advance(HeadVerdict::AlreadyHeld) };
            }
            return Against::Fork;
        }

        // Higher: walk back through `prev` until the checkpoint is met, a divergence is proven, or a
        // link is missing.
        let unavailable = Against::Final(HeadVerdict::ContinuityUnavailable { held: held.seq, offered: head.seq });
        let mut current = head.clone();
        loop {
            match current.prev {
                Some(prev) if prev == held.digest => {
                    return Against::Advance(HeadVerdict::Advanced { from: Some(held.seq), to: head.seq });
                }
                // A genesis head above the checkpoint: this history never passes through it.
                None => return Against::Fork,
                Some(prev) => {
                    let parent = intermediates.iter().find(|c| {
                        c.head.issuer == head.issuer
                            && c.head.stream == head.stream
                            && c.head.digest() == prev
                            && authenticate(c, true, fleet, members, external).is_ok()
                    });
                    let Some(parent) = parent else { return unavailable };
                    if parent.head.seq >= current.seq {
                        // Not a descending chain: it proves nothing about continuity.
                        return unavailable;
                    }
                    if parent.head.seq <= held.seq {
                        // The chain reached the checkpoint's height without meeting it: it diverged.
                        return Against::Fork;
                    }
                    current = parent.head.clone();
                }
            }
        }
    }

    /// The second half: take an advance that has been persisted. Nothing checks again here — the
    /// caller evaluated it and persisted it, in that order.
    pub(crate) fn apply(&mut self, pending: PendingAdvance) -> HeadVerdict {
        if let HeadVerdict::ReplacedAfterTheft { held, now } = pending.verdict
            && let Some(gone) = pending.next.replaced.last()
        {
            self.replaced += 1;
            tracing::warn!(
                issuer = %pending.key.0, stream = %pending.key.1, held, now,
                "a stream's checkpoint was signed with a key since called stolen, and gave way to a head under the issuer's present key"
            );
            for f in self.forks.iter_mut().filter(|f| (&f.issuer, &f.stream, &f.held.key) == (&pending.key.0, &pending.key.1, &gone.checkpoint.key)) {
                f.before_theft = true;
            }
        }
        self.streams.insert(pending.key, pending.next);
        pending.verdict
    }

    /// Record a fork found by [`evaluate`](Self::evaluate).
    pub(crate) fn record_fork(&mut self, fork: ForkRecord) {
        self.forks.push(fork);
    }

    /// Build a reader from checkpoints a durable wrapper has already loaded.
    pub(crate) fn from_checkpoints(
        store: S,
        streams: BTreeMap<(IssuerId, String), Held>,
    ) -> Self {
        Self { store, streams, forks: Vec::new(), replaced: 0 }
    }

    /// The whole state with `pending` applied, serialised for a [`CheckpointStore`].
    fn state_with(&self, pending: &PendingAdvance) -> Result<Vec<u8>, String> {
        let mut proposed = self.streams.clone();
        proposed.insert(pending.key.clone(), pending.next.clone());
        let state = PersistedState {
            version: STATE_VERSION,
            streams: proposed.into_iter().map(|((i, s), held)| (i, s, held)).collect(),
        };
        serde_json::to_vec(&state).map_err(|e| e.to_string())
    }
}

/// What an offer would do, decided but not yet done.
pub(crate) enum Evaluation {
    /// Nothing changes.
    Final(HeadVerdict),
    /// A fork to record, and the verdict to report.
    Fork(Box<ForkRecord>, HeadVerdict),
    /// An advance to persist and then apply.
    Advance(PendingAdvance),
}

/// A verified advance, not yet taken.
pub(crate) struct PendingAdvance {
    pub(crate) key: (IssuerId, String),
    pub(crate) next: Held,
    /// What is reported once it is taken.
    pub(crate) verdict: HeadVerdict,
}

/// The offered head against the checkpoint alone.
enum Against {
    Final(HeadVerdict),
    Fork,
    Advance(HeadVerdict),
}

fn fork(key: (IssuerId, String), held: Checkpoint, offered: SignedHead) -> Evaluation {
    let verdict = HeadVerdict::ForkedStream { held: held.seq, offered: offered.head.seq };
    Evaluation::Fork(Box::new(ForkRecord { issuer: key.0, stream: key.1, held, offered, before_theft: false }), verdict)
}

/// The key that signed the head, if it is authentic and currently authorised; otherwise the refusal. `linked`: a head under the issuer's present key names its
/// digest, directly or through others. So it is the issuer's own word whatever became of the key that signed it.
fn authenticate(
    signed: &SignedHead,
    linked: bool,
    fleet: Option<sig::FleetId>,
    members: &impl MemberKeySource,
    external: &TrustedExternalIssuers,
) -> Result<[u8; 32], HeadVerdict> {
    match signed.authenticity(fleet, members, external) {
        Authenticity::Current { key, .. } => Ok(key),
        Authenticity::Retired { key, .. } | Authenticity::Revoked { key, .. } if linked => Ok(key),
        Authenticity::Retired { .. } => Err(HeadVerdict::SignedUnderRetiredKey),
        Authenticity::Revoked { .. } => Err(HeadVerdict::SignedUnderRevokedKey),
        Authenticity::Unverifiable(reason) => Err(HeadVerdict::Unverifiable(reason)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::knowledge::issuer::MemberKeys;
    use crate::knowledge::RecordId;
    use crate::node_id::NodeId;
    use crate::mandate::test_sign::FLEET;
    use ed25519_dalek::SigningKey;
    use std::collections::HashMap;

    struct Fixture {
        sk: SigningKey,
        issuer: IssuerId,
        members: HashMap<NodeId, MemberKeys>,
        ext: TrustedExternalIssuers,
    }

    fn fixture() -> Fixture {
        let sk = SigningKey::from_bytes(&[3u8; 32]);
        let pk = sk.verifying_key().to_bytes();
        let n = NodeId::new("127.0.0.1", 7301).unwrap();
        let members = HashMap::from([(n.clone(), MemberKeys { retained: vec![pk], ..Default::default() })]);
        Fixture { sk, issuer: IssuerId::for_node(&n), members, ext: TrustedExternalIssuers::new() }
    }

    impl Fixture {
        /// A signed head at `seq` on branch `branch`, chained to `prev`.
        fn head(&self, seq: u64, branch: u8, prev: Option<&SignedHead>) -> SignedHead {
            let head = Head {
                issuer: self.issuer.clone(),
                stream: "s".to_string(),
                record: RecordId { issuer: self.issuer.clone(), digest: [branch.wrapping_add(seq as u8); 32] },
                seq,
                prev: prev.map(|p| p.head.digest()),
            };
            SignedHead::sign(head, &sig::SecretKey::ed25519(&self.sk), Some(FLEET)).unwrap()
        }

        /// Heads 1..=n on one branch, chained.
        fn chain(&self, n: u64, branch: u8) -> Vec<SignedHead> {
            let mut out: Vec<SignedHead> = Vec::new();
            for seq in 1..=n {
                let prev = out.last().cloned();
                out.push(self.head(seq, branch, prev.as_ref()));
            }
            out
        }

        fn reader(&self) -> HeadCheckpoints<MemoryCheckpointStore> {
            HeadCheckpoints::open(MemoryCheckpointStore::new()).unwrap()
        }
    }

    /// Hold head 10 of branch A, then return the reader.
    fn holding_ten(f: &Fixture, store: MemoryCheckpointStore) -> (HeadCheckpoints<MemoryCheckpointStore>, Vec<SignedHead>) {
        let a = f.chain(12, 0);
        let mut r = HeadCheckpoints::open(store).unwrap();
        assert_eq!(r.offer(&a[9], &[], Some(FLEET), &f.members, &f.ext), HeadVerdict::Advanced { from: None, to: 10 });
        (r, a)
    }

    /// A verified extension advances: 10 → 12 with 11 supplied.
    #[test]
    fn a_verified_extension_advances() {
        let f = fixture();
        let (mut r, a) = holding_ten(&f, MemoryCheckpointStore::new());
        assert_eq!(
            r.offer(&a[11], &[a[10].clone()], Some(FLEET), &f.members, &f.ext),
            HeadVerdict::Advanced { from: Some(10), to: 12 }
        );
        assert_eq!(r.checkpoint(&f.issuer, "s").unwrap().seq, 12);
    }

    /// **A higher `seq` alone proves nothing.** 12 without 11: continuity unavailable, and the
    /// checkpoint stays at 10.
    #[test]
    fn a_higher_head_without_its_ancestry_does_not_replace_the_checkpoint() {
        let f = fixture();
        let (mut r, a) = holding_ten(&f, MemoryCheckpointStore::new());
        assert_eq!(
            r.offer(&a[11], &[], Some(FLEET), &f.members, &f.ext),
            HeadVerdict::ContinuityUnavailable { held: 10, offered: 12 }
        );
        assert_eq!(r.checkpoint(&f.issuer, "s").unwrap().seq, 10);
    }

    /// **The reviewer's case.** The reader holds 10 on branch A; it is offered 12 from branch B, which
    /// shares heads 1–9 and diverges at 10. A fork, both retained, checkpoint unchanged.
    #[test]
    fn a_higher_head_from_a_branch_that_diverged_below_the_checkpoint_is_a_fork() {
        let f = fixture();
        let (mut r, a) = holding_ten(&f, MemoryCheckpointStore::new());
        let b10 = f.head(10, 7, Some(&a[8]));
        let b11 = f.head(11, 7, Some(&b10));
        let b12 = f.head(12, 7, Some(&b11));
        assert_eq!(
            r.offer(&b12, &[b11, b10], Some(FLEET), &f.members, &f.ext),
            HeadVerdict::ForkedStream { held: 10, offered: 12 }
        );
        assert_eq!(r.checkpoint(&f.issuer, "s").unwrap().seq, 10);
        assert_eq!(r.forks().len(), 1);
        assert_eq!(r.forks()[0].offered.head.seq, 12);
    }

    /// Same `seq`, different head: a fork. Same head: already held. Lower: stale.
    #[test]
    fn same_seq_forks_duplicates_and_stale_heads() {
        let f = fixture();
        let (mut r, a) = holding_ten(&f, MemoryCheckpointStore::new());
        assert_eq!(r.offer(&a[9], &[], Some(FLEET), &f.members, &f.ext), HeadVerdict::AlreadyHeld);
        let other_ten = f.head(10, 5, Some(&a[8]));
        assert_eq!(r.offer(&other_ten, &[], Some(FLEET), &f.members, &f.ext), HeadVerdict::ForkedStream { held: 10, offered: 10 });
        assert_eq!(r.offer(&a[4], &[], Some(FLEET), &f.members, &f.ext), HeadVerdict::StaleHead { held: 10, offered: 5 });
    }

    /// **Durable across restart.** A second reader opened over the same store holds 10, and still
    /// refuses a rolled-back head.
    #[test]
    fn checkpoints_survive_a_restart_and_keep_refusing_rollback() {
        let f = fixture();
        let store = MemoryCheckpointStore::new();
        let (r, a) = holding_ten(&f, store.clone());
        drop(r);
        let mut restarted = HeadCheckpoints::open(store).unwrap();
        assert_eq!(restarted.checkpoint(&f.issuer, "s").unwrap().seq, 10);
        assert_eq!(restarted.offer(&a[6], &[], Some(FLEET), &f.members, &f.ext), HeadVerdict::StaleHead { held: 10, offered: 7 });
    }

    /// Unreadable persisted state is refused, never treated as empty.
    #[test]
    fn unreadable_persisted_state_refuses_to_open() {
        let store = MemoryCheckpointStore::new();
        store.overwrite(b"not a checkpoint set".to_vec());
        assert!(matches!(HeadCheckpoints::open(store), Err(OpenError::Unreadable(_))));
    }

    /// An advance that cannot be persisted is not taken.
    #[test]
    fn an_advance_that_cannot_be_persisted_is_not_taken() {
        let f = fixture();
        let store = MemoryCheckpointStore::new();
        let (mut r, a) = holding_ten(&f, store.clone());
        store.fail_persists(true);
        assert!(matches!(r.offer(&a[10], &[], Some(FLEET), &f.members, &f.ext), HeadVerdict::CheckpointNotPersisted(_)));
        assert_eq!(r.checkpoint(&f.issuer, "s").unwrap().seq, 10);
    }

    /// A forged head reads as absent; a forged link breaks the chain rather than extending it.
    #[test]
    fn forged_heads_and_forged_links_do_not_count() {
        let f = fixture();
        let (mut r, a) = holding_ten(&f, MemoryCheckpointStore::new());
        let mut forged = a[10].clone();
        let mut bytes = forged.signature.to_bytes();
        bytes[40] ^= 1;
        forged.signature = sig::Signature::from_bytes(&bytes).unwrap();
        assert_eq!(
            r.offer(&forged, &[], Some(FLEET), &f.members, &f.ext),
            HeadVerdict::Unverifiable(UnverifiableReason::BadSignature)
        );
        assert_eq!(
            r.offer(&a[11], &[forged], Some(FLEET), &f.members, &f.ext),
            HeadVerdict::ContinuityUnavailable { held: 10, offered: 12 }
        );
    }

    /// A head from a key the issuer has revoked is refused: a head is a present-tense claim.
    #[test]
    fn a_head_signed_under_a_revoked_key_is_refused() {
        let mut f = fixture();
        let pk = f.sk.verifying_key().to_bytes();
        for keys in f.members.values_mut() {
            keys.revoked.insert(pk);
        }
        let a = f.chain(1, 0);
        assert_eq!(f.reader().offer(&a[0], &[], Some(FLEET), &f.members, &f.ext), HeadVerdict::SignedUnderRevokedKey);
    }

    /// A head pointing at another issuer's record is refused before anything else.
    #[test]
    fn a_head_must_point_at_its_own_issuers_record() {
        let f = fixture();
        let mut h = f.head(1, 0, None);
        h.head.record.issuer = IssuerId::new("someone-else").unwrap();
        assert_eq!(f.reader().offer(&h, &[], Some(FLEET), &f.members, &f.ext), HeadVerdict::MismatchedRecord);
    }

    /// A genesis head above the checkpoint is a different history, not a newer one.
    #[test]
    fn a_new_genesis_above_the_checkpoint_is_a_fork() {
        let f = fixture();
        let (mut r, _a) = holding_ten(&f, MemoryCheckpointStore::new());
        let restarted_stream = f.head(20, 9, None);
        assert_eq!(
            r.offer(&restarted_stream, &[], Some(FLEET), &f.members, &f.ext),
            HeadVerdict::ForkedStream { held: 10, offered: 20 }
        );
    }

    /// A head counts in its own fleet only, and a reader of no fleet says so.
    #[test]
    fn a_members_head_does_not_count_in_another_fleet() {
        let f = fixture();
        let h = f.head(1, 0, None);
        let elsewhere = sig::FleetId::from_bytes([2; 32]);
        let mut r = f.reader();
        assert_eq!(r.offer(&h, &[], elsewhere, &f.members, &f.ext), HeadVerdict::Unverifiable(UnverifiableReason::BadSignature));
        assert_eq!(r.offer(&h, &[], None, &f.members, &f.ext), HeadVerdict::Unverifiable(UnverifiableReason::NoFleet));
        assert!(r.checkpoint(&f.issuer, "s").is_none());
        assert_eq!(r.offer(&h, &[], Some(FLEET), &f.members, &f.ext), HeadVerdict::Advanced { from: None, to: 1 });
    }

    /// **After a stolen key, the heads signed again carry a reader on.** A head's digest does not cover its signature, so a head
    /// signed under the new key is the same head: the chain, and what a reader holds, stand.
    #[test]
    fn heads_signed_again_under_the_new_key_continue_the_stream() {
        let f = fixture();
        let old = f.chain(4, 0);
        let (mut r, new_sk) = (f.reader(), SigningKey::from_bytes(&[5; 32]));
        assert_eq!(r.offer(&old[1], &[], Some(FLEET), &f.members, &f.ext), HeadVerdict::Advanced { from: None, to: 2 });

        let (node, old_pk) = (f.issuer.member_node().unwrap(), f.sk.verifying_key().to_bytes());
        let stolen = HashMap::from([(
            node,
            MemberKeys { retained: vec![new_sk.verifying_key().to_bytes(), old_pk], revoked: [old_pk].into_iter().collect(), ..Default::default() },
        )]);
        assert_eq!(r.offer(&old[3], &old, Some(FLEET), &stolen, &f.ext), HeadVerdict::SignedUnderRevokedKey);

        // The newest one alone: it names those before it by digest. A head the thief made is none of them, whatever it claims.
        let again = |h: &SignedHead| SignedHead::sign(h.head.clone(), &sig::SecretKey::ed25519(&new_sk), Some(FLEET)).unwrap();
        let thiefs = f.head(4, 7, Some(&old[2]));
        let pool: Vec<SignedHead> = std::iter::once(thiefs).chain(old.iter().cloned()).collect();
        assert_eq!(r.offer(&again(&old[3]), &pool, Some(FLEET), &stolen, &f.ext), HeadVerdict::Advanced { from: Some(2), to: 4 });
        assert_eq!(r.offer(&again(&old[1]), &pool, Some(FLEET), &stolen, &f.ext), HeadVerdict::StaleHead { held: 4, offered: 2 });
    }

    /// **A head under a key its issuer replaced is refused, and one signed again carries the stream on**: the newest alone, since it names
    /// the older ones by digest.
    #[test]
    fn a_head_needs_the_present_key_and_links_those_before_it() {
        let f = fixture();
        let old = f.chain(4, 0);
        let (mut r, new_sk) = (f.reader(), SigningKey::from_bytes(&[5; 32]));
        assert_eq!(r.offer(&old[0], &[], Some(FLEET), &f.members, &f.ext), HeadVerdict::Advanced { from: None, to: 1 });
        let (node, old_pk) = (f.issuer.member_node().unwrap(), f.sk.verifying_key().to_bytes());
        let replaced = HashMap::from([(
            node,
            MemberKeys {
                retained: vec![new_sk.verifying_key().to_bytes(), old_pk],
                retired: [(old_pk, u64::MAX)].into_iter().collect(),
                ..Default::default()
            },
        )]);
        assert_eq!(r.offer(&old[3], &old, Some(FLEET), &replaced, &f.ext), HeadVerdict::SignedUnderRetiredKey);
        assert_eq!(r.checkpoint(&f.issuer, "s").unwrap().seq, 1);
        let again = SignedHead::sign(old[3].head.clone(), &sig::SecretKey::ed25519(&new_sk), Some(FLEET)).unwrap();
        assert_eq!(r.offer(&again, &old, Some(FLEET), &replaced, &f.ext), HeadVerdict::Advanced { from: Some(1), to: 4 });
    }

    /// **A stream a thief moved goes on under the present key.** Before the theft was known a reader took the thief's head: the same number as
    /// the node's own, one far ahead, one the node's chain does not reach. Once the key is called stolen, the node's head takes its
    /// place, whatever the numbers, by name and counted; what it replaced, and a fork noted there, are kept. A key merely replaced gives no such right.
    #[test]
    fn a_checkpoint_a_thief_moved_gives_way_to_the_present_key() {
        let f = fixture();
        let (new_sk, old_pk) = (SigningKey::from_bytes(&[5; 32]), f.sk.verifying_key().to_bytes());
        let node = f.issuer.member_node().unwrap();
        let view = |stolen: bool| {
            let mut keys = MemberKeys { retained: vec![new_sk.verifying_key().to_bytes(), old_pk], ..Default::default() };
            if stolen { keys.revoked.insert(old_pk); } else { keys.retired.insert(old_pk, u64::MAX); }
            HashMap::from([(node.clone(), keys)])
        };
        let own = f.chain(4, 0);
        let again = |h: &SignedHead| SignedHead::sign(h.head.clone(), &sig::SecretKey::ed25519(&new_sk), Some(FLEET)).unwrap();
        let far = f.head(u64::MAX, 7, Some(&own[0]));
        for (what, thiefs, given, without) in [
            ("the same number", f.head(2, 7, Some(&own[0])), again(&own[1]), HeadVerdict::ForkedStream { held: 2, offered: 2 }),
            ("far ahead", far.clone(), again(&own[1]), HeadVerdict::StaleHead { held: u64::MAX, offered: 2 }),
            ("no way back to it", f.head(2, 7, Some(&own[0])), again(&own[3]), HeadVerdict::ContinuityUnavailable { held: 2, offered: 4 }),
        ] {
            let mut r = f.reader();
            r.offer(&own[0], &[], Some(FLEET), &f.members, &f.ext);
            assert!(matches!(r.offer(&thiefs, &[], Some(FLEET), &f.members, &f.ext), HeadVerdict::Advanced { .. }), "{what}: the premise");
            assert_eq!(r.offer(&given, &[], Some(FLEET), &view(false), &f.ext), without, "{what}, replaced only");
            let (held, now) = (thiefs.head.seq, given.head.seq);
            assert_eq!(r.offer(&given, &[], Some(FLEET), &view(true), &f.ext), HeadVerdict::ReplacedAfterTheft { held, now }, "{what}");
            assert_eq!((r.checkpoint(&f.issuer, "s").unwrap().seq, r.replaced_after_theft()), (now, 1), "{what}");
            assert_eq!(r.replaced(&f.issuer, "s").iter().map(|x| (x.checkpoint.seq, x.checkpoint.key)).collect::<Vec<_>>(), [(held, old_pk)], "{what}");
            assert!(r.forks().iter().all(|f| f.before_theft), "{what}: a fork noted there is kept, and says that it is from before");
            // From here the checkpoint rests on the present key, and the rules are the ordinary ones again.
            assert_eq!(r.offer(&again(&own[0]), &[], Some(FLEET), &view(true), &f.ext), HeadVerdict::StaleHead { held: now, offered: 1 }, "{what}");
            assert_eq!(r.offer(&far, &[], Some(FLEET), &view(true), &f.ext), HeadVerdict::SignedUnderRevokedKey, "{what}");
        }
    }

    /// The same head signed again moves the checkpoint to the key it has now, so that calling the earlier key stolen later opens nothing.
    #[test]
    fn a_checkpoint_rests_on_the_key_its_head_was_last_signed_with() {
        let f = fixture();
        let own = f.chain(3, 0);
        let (new_sk, old_pk, node) = (SigningKey::from_bytes(&[5; 32]), f.sk.verifying_key().to_bytes(), f.issuer.member_node().unwrap());
        let again = |h: &SignedHead| SignedHead::sign(h.head.clone(), &sig::SecretKey::ed25519(&new_sk), Some(FLEET)).unwrap();
        let mut keys = MemberKeys { retained: vec![new_sk.verifying_key().to_bytes(), old_pk], ..Default::default() };
        let store = MemoryCheckpointStore::new();
        let mut r = HeadCheckpoints::open(store.clone()).unwrap();
        r.offer(&own[2], &own, Some(FLEET), &f.members, &f.ext);
        keys.retired.insert(old_pk, u64::MAX);
        let view = HashMap::from([(node.clone(), keys.clone())]);
        assert_eq!(r.offer(&again(&own[2]), &[], Some(FLEET), &view, &f.ext), HeadVerdict::AlreadyHeld);
        // Over a restart too.
        let mut r = HeadCheckpoints::open(store).unwrap();
        assert_eq!(r.checkpoint(&f.issuer, "s").unwrap().key, new_sk.verifying_key().to_bytes());
        keys.retired.clear();
        keys.revoked.insert(old_pk);
        let view = HashMap::from([(node, keys)]);
        assert_eq!(r.offer(&again(&own[0]), &[], Some(FLEET), &view, &f.ext), HeadVerdict::StaleHead { held: 3, offered: 1 });
    }

    /// An outside issuer's key ends when its reader takes it out of the configuration.
    #[test]
    fn an_outside_issuers_checkpoint_gives_way_when_its_key_is_taken_out() {
        let (old, new) = (SigningKey::from_bytes(&[7; 32]), SigningKey::from_bytes(&[8; 32]));
        let issuer = IssuerId::new("auditor:acme").unwrap();
        let head = |sk: &SigningKey, seq| {
            let head = Head { issuer: issuer.clone(), stream: "s".into(), record: RecordId { issuer: issuer.clone(), digest: [seq as u8; 32] }, seq, prev: None };
            SignedHead::sign(head, &sig::SecretKey::ed25519(sk), None).unwrap()
        };
        let mut ext = TrustedExternalIssuers::new();
        ext.trust(issuer.clone(), old.verifying_key().to_bytes()).unwrap();
        ext.trust(issuer.clone(), new.verifying_key().to_bytes()).unwrap();
        let (none, mut r) = (HashMap::<NodeId, MemberKeys>::new(), HeadCheckpoints::open(MemoryCheckpointStore::new()).unwrap());
        r.offer(&head(&old, 9), &[], None, &none, &ext);
        assert_eq!(r.offer(&head(&new, 2), &[], None, &none, &ext), HeadVerdict::StaleHead { held: 9, offered: 2 }, "both keys configured");
        ext.untrust(&issuer);
        ext.trust(issuer.clone(), new.verifying_key().to_bytes()).unwrap();
        assert_eq!(r.offer(&head(&new, 2), &[], None, &none, &ext), HeadVerdict::ReplacedAfterTheft { held: 9, now: 2 });
    }
}
