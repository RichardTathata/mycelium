//! **Durable knowledge stores** (Boundary H item K3a) —
//! [`docs/design/knowledge-validity.md`](../../../docs/design/knowledge-validity.md) §4.
//!
//! K1 verified records on storage and K2 verified heads by ancestry, but both kept their state in
//! memory, so a restart lost the records *and* reset rollback protection: a reader that has forgotten
//! its checkpoint accepts a rolled-back head as the first it has ever seen. This module makes both
//! durable.
//!
//! # Composition, not a new primitive
//!
//! Both stores sit on the substrate's existing node-local journal (`crate::agent::journal`):
//! append-only, length-prefixed, **fsynced before it acknowledges**, never gossiped, and already
//! admitted by the replay-seam gate. This module adds no filesystem call of its own, so it adds no
//! site to `scripts/sim-seams-baseline.txt` and no lock to the lock-order table.
//!
//! # Persist, then apply — never the other way round
//!
//! Each write is two-phase. The in-memory core **decides** what it would do without doing it
//! (`KnowledgeStore::decide`, `HeadCheckpoints::evaluate`). The decision is appended to
//! the journal and **awaited until it is fsynced**. Only then is it applied in memory. A journal
//! that refuses, fails or loses its acknowledgement leaves memory unchanged, and the caller is told
//! ([`PutRefusal::NotPersisted`], [`HeadVerdict::CheckpointNotPersisted`]).
//!
//! A *lost* acknowledgement means the entry may be on disk after all. That is safe: everything
//! appended was already verified, so finding it after a restart is an entry the reader would have
//! accepted anyway.
//!
//! # Reopening fails closed
//!
//! [`open`](DurableHeadCheckpoints::open) replays the journal. An entry that does not decode, or
//! carries an unknown version, **refuses the open**. Starting with partial or empty state would
//! silently reset what a restart must preserve. A missing journal is a fresh reader, not an error.
//!
//! Records are restored with the attribution they were verified under. Authenticity is historical,
//! and present eligibility is re-derived at every read (K1b), so a node that restarts before it has
//! relearned its peers' keys still holds what it verified, and counts it only once it can check it
//! again.
//!
//! # Five-part statement
//!
//! *Guarantee:* a record `put_signed` accepts, and a checkpoint `offer` advances, is on this node's
//! disk, fsynced, before the call reports it, and is present after the node reopens the same
//! journal. *Assumptions:* the journal's (durable local storage, `fsync` meaning what the filesystem
//! says). *Enforcing component:* the two-phase methods here, over `Journal::append`. *Failure
//! behaviour:* `NotPersisted` / `CheckpointNotPersisted` with memory unchanged; an unreadable
//! journal refuses to open. *Detecting tests:* this module's `tests`, covering restart, rollback
//! after restart, corrupt journals, and a missing journal.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;

use mycelium_core::sig;
use serde::{Deserialize, Serialize};

use super::heads::{
    Checkpoint, CheckpointStore, Evaluation, ForkRecord, Held, HeadCheckpoints, HeadVerdict, Replaced, SignedHead,
};
use super::issuer::{IssuerPath, MemberKeySource, TrustedExternalIssuers};
use super::store::{Attribution, Decided, KnowledgeStore, PutRefusal, SignedRecord};
use super::IssuerId;
use crate::agent::journal::{read_journal, Journal};

/// The replay-seam stream for the durable record journal. Distinct per journal, as the journal
/// module requires.
pub const RECORDS_STREAM: &str = "knowledge/records";
/// The replay-seam stream for the durable head-checkpoint journal.
pub const HEADS_STREAM: &str = "knowledge/heads";

/// The version of an entry, in both journals. Version 1 is 2.x's: signatures nothing reads now, and checkpoints that do not say what key
/// signed them.
const ENTRY_VERSION: u32 = 2;

/// Why a durable store refused to open.
#[non_exhaustive]
#[derive(Debug)]
pub enum DurableOpenError {
    /// The journal exists and could not be read or opened.
    Io(std::io::Error),
    /// An entry does not decode, or has an unknown version. Opening with partial state would reset
    /// what the journal exists to keep, so the store does not open.
    Unreadable {
        /// Which entry, counting from zero.
        entry: usize,
        /// What was wrong.
        why: String,
    },
    /// Mycelium 2.x wrote the journal, and this release reads none of its data.
    Release2x,
}

impl std::fmt::Display for DurableOpenError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(e) => write!(f, "knowledge journal could not be opened: {e}"),
            Self::Unreadable { entry, why } => {
                write!(f, "knowledge journal entry {entry} is unreadable: {why}")
            }
            Self::Release2x => write!(
                f,
                "the knowledge journal was written by Mycelium 2.x, whose signatures 3.0 does not read: move the file away. Records \
                 have to be signed again by their issuers, and the first head of each stream is taken anew"
            ),
        }
    }
}

impl std::error::Error for DurableOpenError {}

/// Every entry in a journal that exists, or none for a journal that does not yet.
fn existing_entries(path: &Path) -> Result<Vec<Vec<u8>>, DurableOpenError> {
    match read_journal(path) {
        Ok(entries) => Ok(entries),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(DurableOpenError::Io(e)),
    }
}

fn decode<T: for<'de> Deserialize<'de>>(entry: usize, bytes: &[u8]) -> Result<T, DurableOpenError> {
    serde_json::from_slice(bytes).map_err(|e| DurableOpenError::Unreadable { entry, why: e.to_string() })
}

/// Refuses an entry of another version, before it is decoded: an older one does not decode, and that alone would not say what it is.
fn of_this_form(entry: usize, bytes: &[u8]) -> Result<(), DurableOpenError> {
    #[derive(Deserialize)]
    struct Version {
        version: u32,
    }
    match decode::<Version>(entry, bytes)?.version {
        ENTRY_VERSION => Ok(()),
        1 => Err(DurableOpenError::Release2x),
        other => Err(DurableOpenError::Unreadable { entry, why: format!("version {other}") }),
    }
}

// ── heads ────────────────────────────────────────────────────────────────────────────────────

/// One journal entry: a stream's checkpoint moved to here.
#[derive(Serialize, Deserialize)]
struct HeadEntry {
    version: u32,
    issuer: IssuerId,
    stream: String,
    held: Held,
}

/// A [`CheckpointStore`] that is never asked to persist: the durable wrapper persists through the
/// journal itself, between evaluate and apply.
struct JournalBacked;

impl CheckpointStore for JournalBacked {
    fn load(&self) -> Result<Option<Vec<u8>>, String> {
        Ok(None)
    }
    fn persist(&self, _: &[u8]) -> Result<(), String> {
        Err("persistence goes through the durable wrapper's journal".to_string())
    }
}

/// [`HeadCheckpoints`] whose every advance is fsynced to a journal before it is reported, and which
/// reopens to the same checkpoints.
pub struct DurableHeadCheckpoints {
    inner: HeadCheckpoints<JournalBacked>,
    journal: Arc<Journal>,
}

impl DurableHeadCheckpoints {
    /// Open the journal at `path`, replaying every checkpoint it holds. Refuses an unreadable
    /// journal. Must run inside a Tokio runtime: the journal spawns its writer.
    pub fn open(path: impl AsRef<Path>) -> Result<Self, DurableOpenError> {
        let path = path.as_ref();
        let mut streams: BTreeMap<(IssuerId, String), Held> = BTreeMap::new();
        for (i, bytes) in existing_entries(path)?.iter().enumerate() {
            of_this_form(i, bytes)?;
            let e: HeadEntry = decode(i, bytes)?;
            // Later entries are later advances: the fold keeps the last one per stream.
            streams.insert((e.issuer, e.stream), e.held);
        }
        let journal = Journal::open(path, HEADS_STREAM).map_err(DurableOpenError::Io)?;
        Ok(Self { inner: HeadCheckpoints::from_checkpoints(JournalBacked, streams), journal })
    }

    /// Offer a head (see `HeadCheckpoints::offer`). An advance is fsynced before it is reported.
    pub async fn offer(
        &mut self,
        offered: &SignedHead,
        intermediates: &[SignedHead],
        fleet: Option<sig::FleetId>,
        members: &impl MemberKeySource,
        external: &TrustedExternalIssuers,
    ) -> HeadVerdict {
        match self.inner.evaluate(offered, intermediates, fleet, members, external) {
            Evaluation::Final(verdict) => verdict,
            Evaluation::Fork(fork, verdict) => {
                self.inner.record_fork(*fork);
                verdict
            }
            Evaluation::Advance(pending) => {
                let entry = HeadEntry {
                    version: ENTRY_VERSION,
                    issuer: pending.key.0.clone(),
                    stream: pending.key.1.clone(),
                    held: pending.next.clone(),
                };
                let bytes = match serde_json::to_vec(&entry) {
                    Ok(b) => b,
                    Err(e) => return HeadVerdict::CheckpointNotPersisted(e.to_string()),
                };
                if let Err(e) = self.journal.append(bytes).await {
                    return HeadVerdict::CheckpointNotPersisted(e.to_string());
                }
                self.inner.apply(pending)
            }
        }
    }

    /// The checkpoint held for `(issuer, stream)`.
    pub fn checkpoint(&self, issuer: &IssuerId, stream: &str) -> Option<Checkpoint> {
        self.inner.checkpoint(issuer, stream)
    }

    /// [`HeadCheckpoints::replaced`].
    pub fn replaced(&self, issuer: &IssuerId, stream: &str) -> &[Replaced] {
        self.inner.replaced(issuer, stream)
    }

    /// [`HeadCheckpoints::replaced_after_theft`].
    pub fn replaced_after_theft(&self) -> u64 {
        self.inner.replaced_after_theft()
    }

    /// Forks seen since this store was opened. Held in memory only.
    pub fn forks(&self) -> &[ForkRecord] {
        self.inner.forks()
    }
}

// ── records ──────────────────────────────────────────────────────────────────────────────────

/// How an attribution is written down. `IssuerPath` holds a `NodeId`, which is kept as its string
/// form here, the same form the member issuer uses.
#[derive(Serialize, Deserialize)]
struct PersistedAttribution {
    member: Option<String>,
    key: [u8; 32],
    revoked_at_storage: bool,
}

/// One journal entry: a verified record, its signature, and what it was verified as.
#[derive(Serialize, Deserialize)]
struct RecordEntry {
    version: u32,
    signed: SignedRecord,
    attribution: PersistedAttribution,
}

fn persist_attribution(a: &Attribution) -> Option<PersistedAttribution> {
    match a {
        Attribution::Verified { path, key, revoked_at_storage } => Some(PersistedAttribution {
            member: match path {
                IssuerPath::Member(n) => Some(n.to_string()),
                IssuerPath::External => None,
            },
            key: *key,
            revoked_at_storage: *revoked_at_storage,
        }),
        Attribution::Unchecked => None,
    }
}

fn restore_attribution(entry: usize, p: PersistedAttribution) -> Result<Attribution, DurableOpenError> {
    let path = match p.member {
        Some(n) => IssuerPath::Member(n.parse().map_err(|_| DurableOpenError::Unreadable {
            entry,
            why: format!("member `{n}` is not a node id"),
        })?),
        None => IssuerPath::External,
    };
    Ok(Attribution::Verified { path, key: p.key, revoked_at_storage: p.revoked_at_storage })
}

/// A [`KnowledgeStore`] whose every verified record is fsynced to a journal before it is stored, and
/// which reopens holding the same records with the same attributions.
///
/// Only [`put_signed`](Self::put_signed) writes. Unchecked records ([`KnowledgeStore::put`]) have no
/// durable form: a record nobody verified is not worth keeping across a restart.
pub struct DurableKnowledgeStore {
    store: KnowledgeStore,
    journal: Arc<Journal>,
}

impl DurableKnowledgeStore {
    /// Open the journal at `path`, restoring every record it holds. Refuses an unreadable journal.
    /// Must run inside a Tokio runtime: the journal spawns its writer.
    pub fn open(path: impl AsRef<Path>) -> Result<Self, DurableOpenError> {
        let path = path.as_ref();
        let mut store = KnowledgeStore::new();
        for (i, bytes) in existing_entries(path)?.iter().enumerate() {
            of_this_form(i, bytes)?;
            let e: RecordEntry = decode(i, bytes)?;
            let attribution = restore_attribution(i, e.attribution)?;
            // A later entry for a record is its issuer's newer signature: the last one stands.
            store.insert_verified(e.signed, attribution);
        }
        let journal = Journal::open(path, RECORDS_STREAM).map_err(DurableOpenError::Io)?;
        Ok(Self { store, journal })
    }

    /// Verify, persist, then store. See [`KnowledgeStore::put_signed`] for what is verified.
    pub async fn put_signed(
        &mut self,
        signed: SignedRecord,
        fleet: Option<sig::FleetId>,
        members: &impl MemberKeySource,
        external: &TrustedExternalIssuers,
    ) -> Result<Attribution, PutRefusal> {
        let attribution = match self.store.decide(&signed, fleet, members, external) {
            Ok(Decided::Store(a)) => a,
            // Held already, by a signature that counts at least as much: nothing new to persist.
            Ok(Decided::Held(a)) => return Ok(a),
            Err(refusal) => {
                self.store.note_refusal(&refusal);
                return Err(refusal);
            }
        };
        let Some(persisted) = persist_attribution(&attribution) else {
            // `decide` only ever says to store a Verified one; refuse rather than write something else.
            let refusal = PutRefusal::NotPersisted("not a verified attribution".to_string());
            self.store.note_refusal(&refusal);
            return Err(refusal);
        };
        let entry = RecordEntry { version: ENTRY_VERSION, signed: signed.clone(), attribution: persisted };
        let appended = match serde_json::to_vec(&entry) {
            Ok(bytes) => self.journal.append(bytes).await.map_err(|e| e.to_string()),
            Err(e) => Err(e.to_string()),
        };
        if let Err(e) = appended {
            let refusal = PutRefusal::NotPersisted(e);
            self.store.note_refusal(&refusal);
            return Err(refusal);
        }
        self.store.insert_verified(signed, attribution.clone());
        Ok(attribution)
    }

    /// The store, for reading and resolution.
    pub fn store(&self) -> &KnowledgeStore {
        &self.store
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::knowledge::issuer::MemberKeys;
    use crate::knowledge::resolution::{classify_eligible, ReaderPolicy, ReleaseId, UncheckedRule};
    use crate::knowledge::store::Head;
    use crate::knowledge::{KnowledgeRecord, Link, LinkKind, RecordId, RecordKind};
    use crate::node_id::NodeId;
    use crate::mandate::test_sign::FLEET;
    use ed25519_dalek::SigningKey;
    use std::collections::HashMap;
    use std::path::PathBuf;

    fn temp_path(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("myc-k3a-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir.join("journal")
    }

    struct F {
        sk: SigningKey,
        node: NodeId,
        members: HashMap<NodeId, MemberKeys>,
        ext: TrustedExternalIssuers,
    }

    fn fixture() -> F {
        let sk = SigningKey::from_bytes(&[4u8; 32]);
        let node = NodeId::new("127.0.0.1", 7401).unwrap();
        let members = HashMap::from([(
            node.clone(),
            MemberKeys { retained: vec![sk.verifying_key().to_bytes()], ..Default::default() },
        )]);
        F { sk, node, members, ext: TrustedExternalIssuers::new() }
    }

    impl F {
        fn issuer(&self) -> IssuerId {
            IssuerId::for_node(&self.node)
        }

        fn head(&self, seq: u64, prev: Option<&SignedHead>) -> SignedHead {
            let head = Head {
                issuer: self.issuer(),
                stream: "s".into(),
                record: RecordId { issuer: self.issuer(), digest: [seq as u8; 32] },
                seq,
                prev: prev.map(|p| p.head.digest()),
            };
            SignedHead::sign(head, &sig::SecretKey::ed25519(&self.sk), Some(FLEET)).unwrap()
        }

        fn support(&self, release: &ReleaseId) -> SignedRecord {
            let record = KnowledgeRecord::new(
                self.issuer(),
                RecordKind::Assessment,
                1_000,
                release.subject(),
                b"j".to_vec(),
                vec![Link {
                    kind: LinkKind::Supports,
                    target: RecordId { issuer: IssuerId::new("provider").unwrap(), digest: [7; 32] },
                }],
            )
            .unwrap();
            SignedRecord::sign(record, &sig::SecretKey::ed25519(&self.sk), Some(FLEET)).unwrap()
        }
    }

    /// **The caveat K2 left open, closed.** A checkpoint survives a real reopen of the journal, and
    /// the reopened reader still refuses a rolled-back head.
    #[tokio::test]
    async fn head_checkpoints_survive_a_reopen_and_keep_refusing_rollback() {
        let f = fixture();
        let path = temp_path("heads");
        let h1 = f.head(1, None);
        let h2 = f.head(2, Some(&h1));
        {
            let mut r = DurableHeadCheckpoints::open(&path).unwrap();
            assert_eq!(r.offer(&h1, &[], Some(FLEET), &f.members, &f.ext).await, HeadVerdict::Advanced { from: None, to: 1 });
            assert_eq!(r.offer(&h2, &[], Some(FLEET), &f.members, &f.ext).await, HeadVerdict::Advanced { from: Some(1), to: 2 });
        }
        let mut reopened = DurableHeadCheckpoints::open(&path).unwrap();
        assert_eq!(reopened.checkpoint(&f.issuer(), "s").unwrap().seq, 2);
        assert_eq!(
            reopened.offer(&h1, &[], Some(FLEET), &f.members, &f.ext).await,
            HeadVerdict::StaleHead { held: 2, offered: 1 }
        );
    }

    /// Verified records survive a reopen with the attribution they were verified under, and still
    /// count at resolution.
    #[tokio::test]
    async fn verified_records_survive_a_reopen_with_their_attribution() {
        let f = fixture();
        let path = temp_path("records");
        let release = ReleaseId::new("svc", "1.0");
        let signed = f.support(&release);
        let id = signed.record.id().clone();
        {
            let mut s = DurableKnowledgeStore::open(&path).unwrap();
            assert!(s.put_signed(signed, Some(FLEET), &f.members, &f.ext).await.unwrap().is_verified());
        }
        let reopened = DurableKnowledgeStore::open(&path).unwrap();
        assert!(reopened.store().attribution(&id).unwrap().is_verified());
        assert!(reopened.store().signature(&id).is_some());
        let strict = ReaderPolicy { unchecked: UncheckedRule::Exclude, ..Default::default() };
        let c = classify_eligible(
            reopened.store(),
            &release,
            &IssuerId::new("provider").unwrap(),
            &strict,
            2_000,
            Some(FLEET),
            &f.members,
            &f.ext,
        );
        assert!(c.verdict.is_accepted(), "{c:?}");
    }

    /// A refused record is not written: it is absent after a reopen.
    #[tokio::test]
    async fn a_refused_record_is_not_persisted() {
        let f = fixture();
        let path = temp_path("refused");
        let mut forged = f.support(&ReleaseId::new("svc", "1.0"));
        let mut bytes = forged.signature.to_bytes();
        bytes[40] ^= 0xff;
        forged.signature = sig::Signature::from_bytes(&bytes).unwrap();
        let id = forged.record.id().clone();
        {
            let mut s = DurableKnowledgeStore::open(&path).unwrap();
            assert!(s.put_signed(forged, Some(FLEET), &f.members, &f.ext).await.is_err());
        }
        assert!(DurableKnowledgeStore::open(&path).unwrap().store().get(&id).is_none());
    }

    /// **Fails closed.** A journal holding an entry that is not a checkpoint refuses to open, rather
    /// than opening empty and resetting rollback protection.
    #[tokio::test]
    async fn an_unreadable_journal_refuses_to_open() {
        let path = temp_path("corrupt");
        {
            let j = Journal::open(&path, "knowledge/test-corrupt").unwrap();
            j.append(b"not a checkpoint".to_vec()).await.unwrap();
        }
        assert!(matches!(
            DurableHeadCheckpoints::open(&path),
            Err(DurableOpenError::Unreadable { entry: 0, .. })
        ));
        assert!(matches!(
            DurableKnowledgeStore::open(&path),
            Err(DurableOpenError::Unreadable { entry: 0, .. })
        ));
    }

    /// A journal that does not exist yet is a fresh reader, not an error.
    #[tokio::test]
    async fn a_missing_journal_opens_empty() {
        let path = temp_path("fresh");
        let r = DurableHeadCheckpoints::open(&path).unwrap();
        assert!(r.checkpoint(&IssuerId::new("x").unwrap(), "s").is_none());
    }

    /// **A journal of 2.x is named, and refuses the open.** Its entry is the one 2.41 to 2.46 wrote: `version` 1, and a signature as a
    /// list of 64 numbers. So is a journal of checkpoints, which did not say what key had signed one.
    #[tokio::test]
    async fn a_record_journal_of_2_x_is_named_and_not_opened() {
        let f = fixture();
        let signed = f.support(&ReleaseId::new("svc", "1.0"));
        let path = temp_path("two-x");
        let entry = serde_json::json!({
            "version": 1,
            "signed": { "record": signed.record, "signature": vec![7u8; 64] },
            "attribution": { "member": f.node.to_string(), "key": vec![4u8; 32], "revoked_at_storage": false },
        });
        {
            let j = Journal::open(&path, "knowledge/test-two-x").unwrap();
            j.append(serde_json::to_vec(&entry).unwrap()).await.unwrap();
        }
        let heads = temp_path("two-x-heads");
        {
            let j = Journal::open(&heads, "knowledge/test-two-x-heads").unwrap();
            let entry = serde_json::json!({ "version": 1, "issuer": "node:127.0.0.1:7401", "stream": "s", "checkpoint": { "seq": 3, "digest": vec![1u8; 32] } });
            j.append(serde_json::to_vec(&entry).unwrap()).await.unwrap();
        }
        assert!(matches!(DurableHeadCheckpoints::open(&heads).err(), Some(DurableOpenError::Release2x)));
        let refused = DurableKnowledgeStore::open(&path).err().expect("refused");
        assert!(matches!(refused, DurableOpenError::Release2x), "{refused:?}");
        let said = refused.to_string();
        assert!(said.contains("Mycelium 2.x") && said.contains("move the file away"), "{said}");
    }

    /// A record its issuer signed again is written down as such: after a reopen the new signature stands.
    #[tokio::test]
    async fn a_record_signed_again_survives_a_reopen_with_its_new_signature() {
        let f = fixture();
        let path = temp_path("again");
        let old = f.support(&ReleaseId::new("svc", "1.0"));
        let new_sk = SigningKey::from_bytes(&[6; 32]);
        let new = SignedRecord::sign(old.record.clone(), &sig::SecretKey::ed25519(&new_sk), Some(FLEET)).unwrap();
        let old_pk = f.sk.verifying_key().to_bytes();
        let stolen = HashMap::from([(
            f.node.clone(),
            MemberKeys { retained: vec![new_sk.verifying_key().to_bytes(), old_pk], revoked: [old_pk].into_iter().collect(), ..Default::default() },
        )]);
        {
            let mut s = DurableKnowledgeStore::open(&path).unwrap();
            s.put_signed(old.clone(), Some(FLEET), &f.members, &f.ext).await.unwrap();
            s.put_signed(new.clone(), Some(FLEET), &stolen, &f.ext).await.unwrap();
            s.put_signed(old, Some(FLEET), &stolen, &f.ext).await.unwrap();
        }
        assert_eq!(read_journal(&path).unwrap().len(), 2, "the last one was not news");
        let reopened = DurableKnowledgeStore::open(&path).unwrap();
        assert_eq!(reopened.store().signature(new.record.id()), Some(&new.signature));
    }
}
