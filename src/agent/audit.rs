//! WS2 — durable, tamper-evident audit trail.
//!
//! Each node maintains its **own** hash-chained stream of audit records under
//! `sys/audit/{node}/{seq:016x}`. A single global chain would need a sequencer —
//! a coordinator — which the substrate's first principle forbids, so the chain is
//! **per-node**: every record hash-links to its predecessor in the same node's
//! stream, and the cluster-wide trail is the union of independently verifiable
//! streams. A record is signed by the writing node's identity key and names the one
//! before it by hash, so an edited, removed or reordered record shows. **When** a record
//! was signed its signature does not say: whether it counts, once its key has ended, is
//! [`audit_history`](super::audit_history)'s to judge.
//!
//! **Detection, not prevention** (house style): the trail records and proves; it
//! never blocks a write. The records live in plain KV — a tamperer can edit the
//! bytes, but [`verify_chain`] then fails, which is the whole point.
//!
//! **Forward-compat (M16 / NANDA):** [`AuditRecord::content_hash`] is the stable,
//! citable per-record identifier the self-attestation consumer references. It is
//! named for what it is (a content hash), never after any AgentFacts field.
//!
//! Gated behind the `compliance` feature (implies `tls`).

use super::audit_history::Signers;
use crate::node_id::NodeId;
use bytes::Bytes;
use mycelium_core::sig::{self, FleetId, PublicKey, SecretKey, SignError, Signature};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

/// KV prefix for the cluster-wide audit trail. One sub-stream per node.
pub const AUDIT_PREFIX: &str = "sys/audit/";


/// KV key for a single record: `sys/audit/{node}/{seq:016x}`. Zero-padded hex
/// seq gives lexicographic = chronological order within a node's stream.
pub fn audit_key(node: &NodeId, seq: u64) -> String {
    format!("{AUDIT_PREFIX}{node}/{seq:016x}")
}

/// Prefix scan key for one node's full stream: `sys/audit/{node}/`.
pub fn audit_stream_prefix(node: &NodeId) -> String {
    format!("{AUDIT_PREFIX}{node}/")
}

/// In-memory head of this node's audit chain. Held behind a `Mutex` so record
/// sealing is serialised and the per-node chain stays strictly linear (each
/// record's `prev_hash` is the previous record's content hash). Lock #8 in the
/// CLAUDE.md lock-order table — a leaf lock, released before any KV write so no
/// two table locks are ever held together.
#[derive(Debug)]
pub(crate) struct AuditChainState {
    /// Sequence number to assign to the next record (genesis = 0).
    pub(crate) next_seq: u64,
    /// Content hash of the most recently sealed record (zero before genesis).
    pub(crate) last_hash: [u8; 32],
    /// The persisted records that did not verify at start, `(lowest seq, highest seq)` — kept
    /// untouched, never sealed over, and reported (post-360 plan row Q: the guarantee report's
    /// `audit_unverified`).
    pub(crate) unverified: Option<(u64, u64)>,
    /// How many persisted records did not verify at start (`GET /stats` `audit_unverified_records`).
    pub(crate) unverified_count: u64,
    /// Keys under this node's stream that are not `{seq:016x}` or whose record names another seq or
    /// node: never read into the stream, counted (`GET /stats` `audit_malformed_keys`).
    pub(crate) malformed: u64,
    /// The unverified records as sorted, disjoint, inclusive seq runs — so a run a seal later steps
    /// over is not counted twice.
    pub(crate) unverified_runs: Vec<(u64, u64)>,
    /// How many slots of this node's stream were skipped because they are **held** — by a value that is not a record
    /// of this node at that seq (a planted value, bytes that do not decode, a record naming another seq or node) or by
    /// a tombstone (#995; `GET /stats` `audit_held_slots`). This node may have signed and offered a record at such a
    /// slot before (a seal `Superseded` there is still mirrored), so it never seals there.
    pub(crate) held_count: u64,
    /// The held slots as sorted, disjoint, inclusive seq runs, reported beside `unverified_runs`.
    pub(crate) held_runs: Vec<(u64, u64)>,
    /// How many times skipped slots were counted without being kept as runs: one for each run left out of a full list
    /// ([`MAX_KEPT_RUNS`]), and one for each look-ahead that went past [`MAX_SCAN_RUNS`] runs. The counts stay exact, but
    /// a later step over slots that were not kept may count them again. An interleaved plant is what fills the lists
    /// (#1073's review, finding 6; `GET /stats` `audit_skipped_runs_overflow`).
    pub(crate) runs_overflow: u64,
    /// What waits for this node's log to come from its peers ([`audit_start`](super::audit_start)); `None` when nothing has to.
    pub(crate) waiting: Option<Vec<super::audit_start::Event>>,
    /// This node began its log without having found an earlier one: with nowhere to look, or after the whole wait. Records of its own that it did not seal
    /// since are then its earlier ones, come late, and no thief's.
    pub(crate) began_without_log: bool,
    /// How many records that waited are in no log: refused past the bound, or there at a stop. `GET /stats` `audit_waiting_dropped`.
    pub(crate) waiting_dropped: u64,
    /// The highest seq this node's head journal holds (`[persistence]` with a sink): read at recovery, raised by the
    /// drain after each append. No slot at or below it is free to seal. That is the whole rule: a slot below it may
    /// have been skipped and never signed (held, or passed over by a seal), so an empty one is not proof of a record —
    /// it is only crossable by a link in the node's own stream, as a record the store may have lost (#1073's review
    /// round 2, N1).
    pub(crate) journaled_high: Option<u64>,
    /// Records of this node's stream linked across a gap (`AuditSegments::linked_across_gap`), as last computed — at
    /// start, and whenever the node reads its own stream segment by segment (`audit_verify`, `audit_segments`,
    /// `audit_prune_to_checkpoint`, `GET /gateway/audit`); not at each seal, which would cost the stream. `GET /stats`
    /// `audit_linked_across_gap`.
    pub(crate) linked_across_gap: u64,
    /// The head journal can take no more appends: its writer is poisoned by a failed append or is gone
    /// ([`HeadJournalError::Poisoned`] or [`HeadJournalError::Closed`]), so nothing is mirrored until the drain has started it
    /// anew and it has acknowledged an append, which clears this. A full queue or a lost acknowledgement does not set it
    /// (#1088): that record is not offered and is counted, and mirroring continues. `GET /stats` `audit_head_journal_failed`.
    pub(crate) head_journal_failed: bool,
    /// Records in a row the head journal did not acknowledge for a transient reason ([`HeadJournalError::Transient`]),
    /// since its last acknowledgement; back to 0 on the next `Ok` (#1088), or when the writer is found poisoned or gone
    /// (`head_journal_failed` supersedes it).
    /// `GET /stats` `audit_head_journal_unacknowledged_streak`.
    pub(crate) head_journal_unacked_streak: u64,
    /// The streak reached [`HEAD_JOURNAL_STALLED_AFTER`]: the journal's disk may be hung — every append times out and
    /// then the queue fills, so each error alone reads transient — and nothing is mirrored while it lasts. Said once
    /// at `error` per stall; cleared by the next acknowledged append, or superseded by `head_journal_failed` when the
    /// writer refuses (a refusal is an answer: the disk is not hung). `GET /stats` `audit_head_journal_stalled`.
    pub(crate) head_journal_stalled: bool,
}

/// Records in a row the head journal may leave unacknowledged before it is reported stalled (#1088).
pub(crate) const HEAD_JOURNAL_STALLED_AFTER: u64 = 3;

/// How many runs each of `unverified_runs` and `held_runs` keeps. Past it a new, unmergeable run is counted but not
/// kept, so the lists — and the merge done under the audit lock — stay bounded whatever the interleaving.
const MAX_KEPT_RUNS: usize = 1024;

/// How many occupied runs one look-ahead records; the slots past it are counted by kind, not recorded.
const MAX_SCAN_RUNS: usize = 256;

/// Merge `lo..=hi` into sorted, disjoint, inclusive `runs`; returns how many of its seqs were not already in them,
/// and whether the run was left out because the list is full. Cost: a binary search plus the runs it merges.
fn merge_run(runs: &mut Vec<(u64, u64)>, lo: u64, hi: u64) -> (u64, bool) {
    let i = runs.partition_point(|&(_, h)| h.saturating_add(1) < lo);
    if runs.len() >= MAX_KEPT_RUNS && runs.get(i).is_none_or(|&(a, _)| a > hi.saturating_add(1)) {
        return (hi - lo + 1, true);
    }
    let (mut new_lo, mut new_hi) = (lo, hi);
    let mut already = 0u64;
    let mut j = i;
    while j < runs.len() && runs[j].0 <= hi.saturating_add(1) {
        let (a, b) = runs[j];
        let (ol, oh) = (a.max(lo), b.min(hi));
        if ol <= oh { already += oh - ol + 1; }
        new_lo = new_lo.min(a);
        new_hi = new_hi.max(b);
        j += 1;
    }
    runs.splice(i..j, [(new_lo, new_hi)]);
    ((hi - lo + 1).saturating_sub(already), false)
}

impl AuditChainState {
    pub(crate) fn new() -> Self {
        Self {
            next_seq: 0, last_hash: [0u8; 32], unverified: None, unverified_count: 0, malformed: 0,
            unverified_runs: Vec::new(), held_count: 0, held_runs: Vec::new(), runs_overflow: 0, journaled_high: None,
            waiting: None, began_without_log: false, waiting_dropped: 0,
            linked_across_gap: 0, head_journal_failed: false,
            head_journal_unacked_streak: 0, head_journal_stalled: false,
        }
    }

    /// Record the unverified seqs `lo..=hi`: merged into the runs, the count raised by what was not
    /// already counted, the range widened.
    pub(crate) fn add_unverified(&mut self, lo: u64, hi: u64) {
        let (added, left_out) = merge_run(&mut self.unverified_runs, lo, hi);
        self.unverified_count = self.unverified_count.saturating_add(added);
        self.runs_overflow += u64::from(left_out);
        let first = self.unverified_runs.first().map(|r| r.0).unwrap_or(lo);
        let last = self.unverified_runs.last().map(|r| r.1).unwrap_or(hi);
        self.unverified = Some((first, last));
    }

    /// Record the held slots `lo..=hi` (#995): merged into the runs, the count raised by what was not already counted.
    pub(crate) fn add_held(&mut self, lo: u64, hi: u64) {
        let (added, left_out) = merge_run(&mut self.held_runs, lo, hi);
        self.held_count = self.held_count.saturating_add(added);
        self.runs_overflow += u64::from(left_out);
    }

    /// Report the occupied slots a seal stepped over, each by what occupies it. At most [`MAX_SCAN_RUNS`] merges.
    fn add_occupied(&mut self, occ: &Occupied) {
        for &(lo, hi, slot) in &occ.runs {
            match slot {
                Slot::Record => self.add_unverified(lo, hi),
                Slot::Held => self.add_held(lo, hi),
                Slot::Free => {}
            }
        }
        if occ.extra_records + occ.extra_held > 0 {
            self.unverified_count = self.unverified_count.saturating_add(occ.extra_records);
            self.held_count = self.held_count.saturating_add(occ.extra_held);
            self.runs_overflow += 1;
        }
    }
}

/// The kind of event recorded.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum AuditAction {
    /// A write to a resource (KV set, capability advertise…).
    Write,
    /// A read of a resource — the read-side principal-binding facet.
    Read,
    /// A capability / skill invocation.
    Invoke,
    /// An administrative action (role grant, config change…).
    Admin,
}

/// How the event resolved.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum AuditOutcome {
    Success,
    /// Authorization denied (e.g. failed `caller_authorized` / gateway scope).
    Denied,
    Error,
}

/// One event in a node's hash-chained audit stream.
///
/// `prev_hash` is the SHA-256 [`content_hash`](Self::content_hash) of the
/// predecessor record in the same stream (all-zero for the genesis record). The
/// signature and the content-hash both cover the *entire* record including
/// `prev_hash`, so a record is bound to its position in the chain.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuditRecord {
    /// The recording node — owner of this stream/chain.
    pub node_id: NodeId,
    /// Per-node monotonic sequence; the genesis record is `0`.
    pub seq: u64,
    /// HLC timestamp at seal time (packed `u64`).
    pub hlc: u64,
    /// The principal that caused the event: a verified NodeId string under the
    /// `tls` identity, or another caller identity. Bound into the signature.
    pub principal: String,
    pub action: AuditAction,
    /// The resource acted upon — a KV key, `ns/name` capability, endpoint, etc.
    pub target: String,
    pub outcome: AuditOutcome,
    /// Optional free-form detail (small JSON or text).
    pub detail: Option<String>,
    /// SHA-256 content hash of the predecessor in this stream; all-zero at genesis.
    pub prev_hash: [u8; 32],
}

impl AuditRecord {
    /// Canonical bytes the content-hash and signature both cover — the whole
    /// record, so the hash binds every field including `prev_hash` (the chain
    /// link) and `seq` (the position).
    fn canonical(&self) -> Vec<u8> {
        mycelium_core::serde_fixint::to_vec(self).unwrap_or_default()
    }

    /// Stable SHA-256 content hash of this record — the citable per-record
    /// identifier (M16 self-attestation references it). Deterministic for a given
    /// logical record; changes if any field is edited.
    pub fn content_hash(&self) -> [u8; 32] {
        let mut h = Sha256::new();
        h.update(self.canonical());
        h.finalize().into()
    }
}

/// An [`AuditRecord`] and its writer's signature, `audit/record` of the writer's fleet
/// ([signatures](../../docs/reference/signatures.md)). This is the value stored at `sys/audit/{node}/{seq}`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SignedAuditRecord {
    pub record: AuditRecord,
    /// The carried signature.
    pub sig: Vec<u8>,
}

impl SignedAuditRecord {
    /// Seal `record` with a node's identity key, in `fleet`.
    pub fn sign(record: AuditRecord, fleet: FleetId, signing_key: &ed25519_dalek::SigningKey) -> Result<Self, SignError> {
        let sig = sig::sign(&sig::domain::AUDIT_RECORD, fleet, &SecretKey::ed25519(signing_key), &record.canonical())?.to_bytes();
        Ok(Self { record, sig })
    }

    /// Which of `keys` signed it in `fleet`: the Ed25519 key. **It says whose key signed, not when**: whoever holds a key can write any
    /// date. Whether the record counts is [`GossipAgent::audit_history`](super::GossipAgent::audit_history)'s to say.
    pub fn signer(&self, fleet: FleetId, keys: &[PublicKey]) -> Option<[u8; 32]> {
        let signature = Signature::from_bytes(&self.sig).ok()?;
        let key = sig::verify(&sig::domain::AUDIT_RECORD, fleet, keys, &self.record.canonical(), &signature).ok()?;
        key.as_bytes().try_into().ok()
    }

    /// Whether one of `signers` signed it.
    pub fn verify(&self, signers: &AuditSigners) -> bool {
        self.signer(signers.fleet, &signers.keys).is_some()
    }

    pub fn encode(&self) -> Bytes {
        Bytes::from(mycelium_core::serde_fixint::to_vec(self).unwrap_or_default())
    }

    pub fn decode(bytes: &[u8]) -> Option<Self> {
        mycelium_core::serde_fixint::from_slice(bytes).ok()
    }
}

/// **The keys a stream's records may be signed with, and the fleet**: what checks an exported stream.
#[derive(Clone, Debug)]
pub struct AuditSigners {
    fleet: FleetId,
    /// Ed25519.
    keys: Vec<PublicKey>,
}

impl AuditSigners {
    /// These Ed25519 keys, which the caller trusts to be the node's.
    pub fn new(fleet: FleetId, keys: impl IntoIterator<Item = PublicKey>) -> Self {
        Self { fleet, keys: keys.into_iter().collect() }
    }

    /// The keys of `node` that `certificates` show: its certificate records, as [`AuditSink::certificate`] was given them, under the CA
    /// certificates (DER) the caller trusts. Each is judged as of its own issue. One that is another node's, or that none of the CAs
    /// made, is refused by its place.
    pub fn from_certificates(node: &NodeId, ca_certs: &[Vec<u8>], certificates: &[Vec<u8>]) -> Result<Self, String> {
        let check = mycelium_core::tls::RecordCheck::new(ca_certs)?;
        let uri = mycelium_core::tls::node_uri(node);
        let keys = certificates.iter().enumerate().map(|(i, bytes)| {
            let r = mycelium_core::tls::node_record::NodeRecord::parse(bytes).map_err(|e| format!("certificate {i}: {e}"))?;
            if !r.identity.node_uris.contains(&uri) {
                return Err(format!("certificate {i} is not of {node}"));
            }
            check.as_issued(&r).map_err(|e| format!("certificate {i}: {e}"))?;
            PublicKey::from_bytes(sig::Suite::Ed25519, &r.identity.key).map_err(|e| format!("certificate {i}: {e}"))
        });
        Ok(Self { fleet: check.fleet(), keys: keys.collect::<Result<_, _>>()? })
    }
}

/// Why a chain failed to verify. Each variant names the offending `seq` so an
/// inspector can point at the exact record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AuditVerifyError {
    /// A record's signature did not verify against the stream owner's key —
    /// the record was edited or signed by the wrong key.
    BadSignature { seq: u64 },
    /// A record's `prev_hash` did not equal its predecessor's content hash —
    /// a record was edited, removed, or reordered.
    BrokenLink { seq: u64 },
    /// The stream's sequence numbers are not contiguous — a record is missing
    /// or the order is wrong.
    SequenceGap { expected: u64, found: u64 },
    /// A record claims a different owner than the stream it appears in.
    WrongOwner { seq: u64 },
    /// No key of the stream's owner is known to this node, so the signatures cannot be checked.
    UnknownSigner,
    /// A key of the owner signed the record, and nothing shows that it did so while the key was good.
    Unattested { seq: u64, why: super::audit_history::AuditDoubt },
    /// Two branches of the stream both have support from here on.
    Conflict { seq: u64 },
}

/// Verify a contiguous slice of one node's stream.
///
/// Checks, for each record in order: it is owned by `owner`, its `seq` is
/// contiguous from `expected_first_seq`, its `prev_hash` matches the running
/// chain hash (starting from `expected_first_prev`), and its signature verifies
/// against one of `signers`. To verify a whole stream from genesis pass
/// `(expected_first_seq = 0, expected_first_prev = [0; 32])` — or use
/// [`verify_stream_from_genesis`]; to verify a mid-stream range pass the known
/// boundary `(seq, prev_hash)` of the first returned record.
///
/// **Since post-360 plan row Q a node's seqs may jump**: a seal skips a slot a record it could not
/// verify occupies (kept, never sealed over), and the chain links across the skip by hash. This
/// verifier requires `seq = previous + 1` and reports such a jump as `SequenceGap`; verify an export
/// with [`verify_linked`], which follows the hash links and reports each record.
pub fn verify_chain(
    records: &[SignedAuditRecord],
    owner: &NodeId,
    signers: &AuditSigners,
    expected_first_seq: u64,
    expected_first_prev: [u8; 32],
) -> Result<(), AuditVerifyError> {
    verify_chain_keys(records, owner, signers, expected_first_seq, expected_first_prev)
}

/// [`verify_chain`] for a caller that has the keys of a stream that spans a rotation: a record passes if any of them signed it.
/// **It checks signatures and links, not standing**: a stolen key's records pass as an honest one's do.
///
/// **Since post-360 plan row Q a node's seqs may jump**: a seal skips a slot a record it could not
/// verify occupies (kept, never sealed over), and the chain links across the skip by hash. This
/// verifier requires `seq = previous + 1` and reports such a jump as `SequenceGap`; verify an export
/// with [`verify_linked`], which follows the hash links and reports each record.
pub fn verify_chain_keys(
    records: &[SignedAuditRecord],
    owner: &NodeId,
    signers: &AuditSigners,
    expected_first_seq: u64,
    expected_first_prev: [u8; 32],
) -> Result<(), AuditVerifyError> {
    let mut prev = expected_first_prev;
    for (i, sr) in records.iter().enumerate() {
        follows(sr, owner, expected_first_seq + i as u64, prev, || sr.verify(signers))?;
        prev = sr.record.content_hash();
    }
    Ok(())
}

/// Whether `sr` is `owner`'s record at `seq`, linked to `prev` and signed.
fn follows(sr: &SignedAuditRecord, owner: &NodeId, seq: u64, prev: [u8; 32], signed: impl FnOnce() -> bool) -> Result<(), AuditVerifyError> {
    let r = &sr.record;
    if &r.node_id != owner {
        return Err(AuditVerifyError::WrongOwner { seq: r.seq });
    }
    if r.seq != seq {
        return Err(AuditVerifyError::SequenceGap { expected: seq, found: r.seq });
    }
    if r.prev_hash != prev {
        return Err(AuditVerifyError::BrokenLink { seq: r.seq });
    }
    if signed() { Ok(()) } else { Err(AuditVerifyError::BadSignature { seq: r.seq }) }
}

/// Verify a full stream starting at the genesis record (seq 0, zero prev_hash).
///
/// **Since post-360 plan row Q a node's seqs may jump**: a seal skips a slot a record it could not
/// verify occupies (kept, never sealed over), and the chain links across the skip by hash. This
/// verifier requires `seq = previous + 1` and reports such a jump as `SequenceGap`; verify an export
/// with [`verify_linked`], which follows the hash links and reports each record.
pub fn verify_stream_from_genesis(
    records: &[SignedAuditRecord],
    owner: &NodeId,
    signers: &AuditSigners,
) -> Result<(), AuditVerifyError> {
    verify_chain(records, owner, signers, 0, [0u8; 32])
}

// ── TaskCtx-level read/verify (shared by GossipAgent methods and the /audit
//    gateway handler, which only holds an Arc<TaskCtx>) ──────────────────────

use super::TaskCtx;

/// An external destination for sealed audit records — a SIEM / WORM archive (SOC 2 WS-C).
///
/// Provide one via [`GossipAgent::with_audit_sink`](super::GossipAgent::with_audit_sink); every
/// record sealed by the crate-private `seal_and_write` is then streamed to it on a dedicated background drain task,
/// **off the write path**. The in-cluster hash-chain remains the **authoritative** trail — the sink
/// is a mirror for long-term / tamper-evident retention outside the cluster. `export` runs on the
/// drain task: keep it non-blocking (buffer internally, or do your own `spawn_blocking`). If the
/// bounded drain channel is full the record is dropped with a `warn!`, counted (`audit_sink_unmirrored`) and can
/// be re-exported from the chain (the chain never drops it). An `export` that panics ends the drain, and a drain
/// aborted by `shutdown_with_timeout` stops mid-queue: the copies still queued then are lost **uncounted**.
pub trait AuditSink: Send + Sync + 'static {
    /// The certificate record of each key this node signs with, before the first record under it, on the drain task. **Keep it with the
    /// records:** it is what shows whose key signed them ([`AuditSigners::from_certificates`]), and once the fleet is gone nothing else
    /// does.
    fn certificate(&self, node: &NodeId, record: &[u8]) {
        let _ = (node, record);
    }

    /// Called once per sealed record, in seal order, on the drain task.
    fn export(&self, record: &SignedAuditRecord);
}

/// How many times a seal looks for a free slot outside the audit lock before it finds one under it.
const MAX_SEAL_ATTEMPTS: u32 = 8;

/// What a slot of this node's own stream holds, as a seal or a recovery decides whether it may take it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Slot {
    /// Nothing is at the key — the only slot a seal takes.
    Free,
    /// A record of this node at that seq (the rule `read_stream_checked` reads a stream by). Past the verified head it
    /// is one that does not verify: kept, reported unverified, never sealed over (post-360 plan row Q).
    Record,
    /// Anything else (#995): a value that is not a record of this node at that seq — planted, undecodable, or naming
    /// another seq or node — or a tombstone. **Held, never sealed at:** this node may have signed and offered a record
    /// at that seq before (a seal `Superseded` by a planted value is still mirrored to the sink; a member can delete a
    /// record it sealed), and its promise to a sink consumer is one record per seq.
    Held,
}

/// What `seq`'s slot in `node`'s stream holds, in this node's store (see [`Slot`]).
fn slot(ctx: &TaskCtx, node: &NodeId, seq: u64) -> Slot {
    let key = audit_key(node, seq);
    let guard = ctx.kv_state.store.pin();
    match guard.get(key.as_str()) {
        None => Slot::Free,
        Some(entry) => slot_of(entry.data.as_deref(), node, seq),
    }
}

/// What a slot holding `data` (`None`: a tombstone) is, at `seq` of `node`'s stream.
fn slot_of(data: Option<&[u8]>, node: &NodeId, seq: u64) -> Slot {
    match data.and_then(SignedAuditRecord::decode) {
        Some(sr) if sr.record.seq == seq && &sr.record.node_id == node => Slot::Record,
        _ => Slot::Held,
    }
}

/// The sequence is exhausted: a record would wrap onto genesis.
fn exhausted(ctx: &TaskCtx) -> crate::error::GossipError {
    tracing::error!(node = %ctx.node_id, "audit: the sequence is exhausted; refusing to seal (a record would wrap onto genesis)");
    crate::error::GossipError::InvalidField { field: "audit", reason: "the audit sequence is exhausted".into() }
}

/// The occupied slots a look-ahead stepped over: the first [`MAX_SCAN_RUNS`] runs, `(lo, hi, what occupies them)`,
/// inclusive and in order, and past them only a count by kind — so the merge under the audit lock is bounded however
/// the occupants interleave.
#[derive(Debug, Default)]
struct Occupied {
    runs: Vec<(u64, u64, Slot)>,
    extra_records: u64,
    extra_held: u64,
}

/// The first free slot at or after `from`, slot by slot (one O(1) lookup per occupied slot), with the occupied slots
/// stepped over, each by what occupies it. `None` when the sequence runs out first.
fn first_free(ctx: &TaskCtx, from: u64) -> Option<(u64, Occupied)> {
    let mut occ = Occupied::default();
    let mut seq = from;
    loop {
        let s = slot(ctx, &ctx.node_id, seq);
        if s == Slot::Free {
            return Some((seq, occ));
        }
        let full = occ.runs.len() >= MAX_SCAN_RUNS;
        match occ.runs.last_mut() {
            Some((_, hi, kind)) if *kind == s && hi.checked_add(1) == Some(seq) => *hi = seq,
            _ if !full => occ.runs.push((seq, seq, s)),
            _ if s == Slot::Record => occ.extra_records += 1,
            _ => occ.extra_held += 1,
        }
        seq = seq.checked_add(1)?;
    }
}

/// Seal one event into `ctx`'s tamper-evident audit chain and write it to
/// `sys/audit/{self}/{seq}`. Returns the record's content hash.
///
/// This is the `TaskCtx`-level primitive behind [`GossipAgent::audit`](super::GossipAgent::audit):
/// it is callable from anywhere holding an `Arc<TaskCtx>` (e.g. the `/gateway/govern`
/// HTTP handlers, which never hold a `GossipAgent`). The chain head (lock #8) is
/// advanced under a short lock released **before** signing and the KV write, so no
/// two lock-order-table locks are ever held together.
///
/// Requires the `tls` identity; returns [`GossipError::InvalidField`] otherwise — and also when the store did
/// not keep the sealed record (the live-entry cap `max_store_entries`, an oversized record, or a newer value at its
/// key; #989): then nothing is in the chain at that slot.
pub(crate) fn seal_and_write(
    ctx: &TaskCtx,
    action: AuditAction,
    principal: impl Into<String>,
    target: impl Into<String>,
    outcome: AuditOutcome,
    detail: Option<String>,
) -> Result<super::audit_start::AuditSealed, crate::error::GossipError> {
    if ctx.tls.get().is_none() {
        return Err(no_identity());
    }
    let event = super::audit_start::Event { hlc: ctx.hlc.tick(), principal: principal.into(), action, target: target.into(), outcome, detail };
    {
        let mut chain = ctx.audit_chain.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(waiting) = &mut chain.waiting {
            if waiting.len() < super::audit_start::MAX_WAITING {
                waiting.push(event);
                return Ok(super::audit_start::AuditSealed::Waiting);
            }
            chain.waiting_dropped += 1;
            return Err(crate::error::GossipError::InvalidField { field: "audit", reason: "this node has just started, its log has not come from its peers yet, and as many records as may wait are waiting".into() });
        }
    }
    seal_now(ctx, event).map(super::audit_start::AuditSealed::Sealed)
}

fn no_identity() -> crate::error::GossipError {
    crate::error::GossipError::InvalidField { field: "tls", reason: "audit records require the tls identity (set GossipConfig::tls)".into() }
}

/// [`seal_and_write`] for a record whose turn it is.
pub(crate) fn seal_now(ctx: &TaskCtx, event: super::audit_start::Event) -> Result<[u8; 32], crate::error::GossipError> {
    let super::audit_start::Event { hlc, principal, action, target, outcome, detail } = event;
    let tls = ctx.tls.get().ok_or_else(no_identity)?;

    // Build the record and advance the chain head under the lock — the only part
    // that must be serialised (each record's prev_hash is the prior record's
    // content hash). Signing and the KV write happen *outside* the lock.
    // Post-360 plan row Q: never seal over an existing record, and never refuse because of planted
    // ones. The lock is held only for an O(1) check of the head's slot. If it is occupied — by a record
    // of this node (one recovery could not verify — kept, reported) or held by anything else (#995: a
    // value that is not a record of this node, or a tombstone; see `Slot::Held`) — the first free slot
    // after it is found **outside the lock**, slot by slot from the head (one O(1) lookup per occupied
    // slot — O(run), not O(stream)); the head moves there, the skipped run is reported (records with
    // the unverified ones, held slots beside them), and the chain links across it by hash. Only a
    // slot with nothing at its key is taken. The sequence never wraps. Scan-then-recheck is retried at
    // most `MAX_SEAL_ATTEMPTS` times; past that (seals racing to move the head), the race is reported
    // and the free slot is found under the lock — never a refusal, never an unbounded loop.
    let mut fields = Some((principal, target, detail));
    let mut attempts = 0u32;
    // The key is read where the seq is taken, under the lock: so no record under an older key stands above one under a newer.
    let (record, key, content, signing) = loop {
        let start = {
            let mut guard = ctx.audit_chain.lock().unwrap_or_else(|e| e.into_inner());
            let mut seq = guard.next_seq;
            if attempts >= MAX_SEAL_ATTEMPTS && slot(ctx, &ctx.node_id, seq) != Slot::Free {
                let from = seq;
                let (free, occ) = first_free(ctx, from).ok_or_else(|| exhausted(ctx))?;
                seq = free;
                guard.next_seq = seq;
                guard.add_occupied(&occ);
                tracing::warn!(node = %ctx.node_id, attempts, from, to = seq - 1,
                    "audit: the head kept moving while this seal looked for a free slot; found it under the lock, past {} occupied slots", seq - from);
            }
            if slot(ctx, &ctx.node_id, seq) == Slot::Free {
                let Some(after) = seq.checked_add(1) else { return Err(exhausted(ctx)) };
                let (principal, target, detail) = fields.take().expect("taken once, on the iteration that breaks");
                let record = AuditRecord {
                    node_id:   ctx.node_id.clone(),
                    seq,
                    hlc,
                    principal,
                    action,
                    target,
                    outcome,
                    detail,
                    prev_hash: guard.last_hash,
                };
                let content = record.content_hash();
                guard.next_seq  = after;
                guard.last_hash = content;
                break (record, audit_key(&ctx.node_id, seq), content, tls.signing_key());
            }
            seq
        };
        attempts += 1;
        // Outside the lock: the first free slot at or after `start`, slot by slot.
        let (free, occ) = first_free(ctx, start).ok_or_else(|| exhausted(ctx))?;
        let mut guard = ctx.audit_chain.lock().unwrap_or_else(|e| e.into_inner());
        if guard.next_seq == start && free > start {
            guard.next_seq = free;
            let run = free - start;
            guard.add_occupied(&occ);
            tracing::error!(node = %ctx.node_id, skipped = run, from = start, to = free - 1, runs = occ.runs.len(),
                "audit: sealing past {run} slots (seqs {start}..={}) occupied by records of this node that do not verify or held by \
                 values that are not its records (or tombstones); they are kept and reported, never sealed over", free - 1);
        }
        // Loop: the head's slot is checked again under the lock (another seal may have moved it).
    };

    let (seq, prev_hash) = (record.seq, record.prev_hash);
    let signed = match SignedAuditRecord::sign(record, tls.fleet(), &signing) {
        Ok(s) => s,
        Err(e) => {
            put_back(ctx, seq, content, prev_hash);
            return Err(not_signed(e));
        }
    };
    // Local + WAL write. A dropped gossip dispatch still anti-entropy-syncs, so a queue-full `false` is not an
    // error; a record the store did not keep is (#989), and the caller hears `Err`, so a governance change is counted
    // unaudited rather than reported sealed.
    // - Under the live-entry cap (`max_store_entries`), or oversized, nothing was applied. The head is put back when
    //   it is still this record's, so the slot is reused and no gap is left — **unless another seal moved the head in
    //   between** (two refused at once: the first cannot put it back): then the slot stays empty and verification
    //   reports the gap. Nothing is mirrored: the slot may be reused by another record.
    // - A newer value already at the key (`Superseded`, e.g. one a member planted with a future stamp) keeps the head
    //   where it is: the slot is not this node's to take again, and it is held (#995). The signed record is still
    //   offered to the sink, the only place it can then exist; the next record links to it by hash.
    // A record offered to the sink is first written to the node-local head journal by the drain (`HeadJournal`), so a
    // restart never signs another record at its seq, whatever the store kept (#1073's review, findings 1–3).
    #[cfg(test)]
    test_hooks::plant_before_write(ctx, &key);
    let (_, applied) = mycelium_core::ops::kv_set_reporting(&ctx.core, key.into(), signed.encode());
    let kept = applied.is_some_and(|a| a.is_current());
    let superseded = applied == Some(mycelium_core::receipt::LocalApplication::Superseded);
    if !kept && !superseded {
        put_back(ctx, seq, content, prev_hash);
    }
    if kept || superseded {
        mirror(ctx, signed);
    }
    if !kept {
        tracing::warn!(node = %ctx.node_id, seq, ?applied, "audit: the store did not keep a sealed record; it is not in the chain");
        return Err(crate::error::GossipError::InvalidField {
            field: "audit",
            reason: format!("the store did not keep the sealed record ({applied:?}: the live-entry cap `max_store_entries`, an oversized record, or a newer value at its key)"),
        });
    }
    Ok(content)
}

/// Put the head back to before the record at `seq`, unless another seal has moved it since.
fn put_back(ctx: &TaskCtx, seq: u64, content: [u8; 32], prev_hash: [u8; 32]) {
    let mut guard = ctx.audit_chain.lock().unwrap_or_else(|e| e.into_inner());
    if guard.next_seq == seq + 1 && guard.last_hash == content {
        guard.next_seq = seq;
        guard.last_hash = prev_hash;
    }
}

/// The target of the record a node seals first under a new key.
pub const KEY_LINK_TARGET: &str = "audit/key";

/// **Seal a record under this node's current key on top of a chain another key ended**: what lets the older history count once the
/// older key has ended. At start and after a rotation; nothing when the newest record is the current key's, or there is none.
pub(crate) fn link_under_current_key(ctx: &TaskCtx) {
    if ctx.audit_chain.lock().unwrap_or_else(|e| e.into_inner()).waiting.is_none() {
        link_first(ctx);
    }
}

/// [`link_under_current_key`], ahead of what waits.
pub(crate) fn link_first(ctx: &TaskCtx) {
    let Some(tls) = ctx.tls.get() else { return };
    let head = {
        let guard = ctx.audit_chain.lock().unwrap_or_else(|e| e.into_inner());
        guard.next_seq.checked_sub(1).map(|seq| (seq, guard.last_hash))
    };
    let Some((seq, hash)) = head else { return };
    let signers = super::audit_history::signers(ctx, &ctx.node_id);
    // A head whose record is not here (pruned to it, or lost) leaves nothing to vouch for: the next record links to it all the same.
    let Some(newest) = read_stream(ctx, &ctx.node_id).into_iter().rev().find(|r| r.record.content_hash() == hash) else { return };
    if signers.of_record(&newest).is_some_and(|s| s.key == tls.verifying_key_bytes()) {
        return;
    }
    let hex = |b: &[u8]| b.iter().map(|x| format!("{x:02x}")).collect::<String>();
    let detail = serde_json::json!({ "links": { "seq": seq, "content_hash": hex(&hash) }, "key": hex(&tls.verifying_key_bytes()) });
    let event = super::audit_start::Event {
        hlc: ctx.hlc.tick(), principal: "mycelium".into(), action: AuditAction::Admin, target: KEY_LINK_TARGET.into(), outcome: AuditOutcome::Success, detail: Some(detail.to_string()),
    };
    if let Err(e) = seal_now(ctx, event) {
        tracing::error!(node = %ctx.node_id, error = %e, "audit: the record that links this node's history under its new key was not sealed; the next record it seals does the same");
    }
}

/// Test hooks.
#[cfg(test)]
pub(crate) mod test_hooks {
    /// Per node (#995): a value stamped an hour ahead of the clock is planted at the sealed record's key after the seal
    /// chose its slot and before it writes — the race in which a seal is still `Superseded`, now that a seal never
    /// chooses a held slot. Taken once.
    pub(crate) static PLANT_BEFORE_WRITE: std::sync::LazyLock<papaya::HashMap<String, ()>> = std::sync::LazyLock::new(papaya::HashMap::new);

    /// Per head-journal path (#1073's review round 2, N2): the journal is opened with this fault, so the next append
    /// fails when the test sets it (`Journal::open_with_hooks`).
    pub(crate) static HEAD_JOURNAL_FAULT: std::sync::LazyLock<papaya::HashMap<String, std::sync::Arc<std::sync::atomic::AtomicBool>>> =
        std::sync::LazyLock::new(papaya::HashMap::new);

    /// Per head-journal path (#1088): the journal is opened with this stall, so while the test holds it above 0 each
    /// append is dropped unanswered (`DeliveryUnknown`) and the writer stays healthy (`Journal::open_with_hooks`). With
    /// a fault set for the same path too, the stall is checked first: a stalled append leaves the fault set.
    pub(crate) static HEAD_JOURNAL_STALL: std::sync::LazyLock<papaya::HashMap<String, std::sync::Arc<std::sync::atomic::AtomicU32>>> =
        std::sync::LazyLock::new(papaya::HashMap::new);

    /// Per head-journal path (#1088): a new start waits here first, before it has the journal's lock, for as long as the test
    /// holds it.
    pub(crate) static HEAD_JOURNAL_HOLD: std::sync::LazyLock<papaya::HashMap<String, std::sync::Arc<super::super::journal::HeldSync>>> =
        std::sync::LazyLock::new(papaya::HashMap::new);

    pub(super) fn wait_where_held(path: &std::path::Path) {
        let hold = HEAD_JOURNAL_HOLD.pin().get(&path.display().to_string()).cloned();
        if let Some(hold) = hold {
            super::super::journal::wait_at(&hold);
        }
    }

    pub(super) fn fault(path: &std::path::Path) -> Option<std::sync::Arc<std::sync::atomic::AtomicBool>> {
        HEAD_JOURNAL_FAULT.pin().get(&path.display().to_string()).cloned()
    }

    pub(super) fn stall(path: &std::path::Path) -> Option<std::sync::Arc<std::sync::atomic::AtomicU32>> {
        HEAD_JOURNAL_STALL.pin().get(&path.display().to_string()).cloned()
    }

    pub(super) fn plant_before_write(ctx: &super::TaskCtx, key: &str) {
        if PLANT_BEFORE_WRITE.pin().remove(&ctx.node_id.to_string()).is_none() {
            return;
        }
        let ahead = mycelium_core::hlc::pack(mycelium_core::sim_seam::wall_now_ms() + 3_600_000, 0);
        let planted = mycelium_core::framing::make_gossip_update_stamped(
            &ctx.node_id, 3, std::sync::Arc::from(key), bytes::Bytes::from_static(b"planted"), false, ahead);
        crate::store::apply_and_notify(&ctx.kv_state, &planted);
    }
}

/// SOC 2 WS-C: offer a sealed record to the external sink (SIEM/WORM), off the write path via a bounded drain
/// channel. The KV chain stays authoritative: a full or closed channel drops the mirror copy (re-exportable from the
/// chain), never the chain record, and counts it (`audit_sink_unmirrored`, #989) — as it counts a record sealed while
/// a sink is attached but its drain is not running (attached after `start()`, or sealed before the drain is wired).
fn mirror(ctx: &TaskCtx, signed: SignedAuditRecord) {
    let sent = match ctx.audit_sink_tx.get() {
        Some(tx) => mycelium_core::sim_seam::chan_try_send("audit/export", tx, signed) == mycelium_core::sim_seam::ChanVerdict::Sent,
        None => ctx.audit_sink.get().is_none(),
    };
    if !sent {
        ctx.audit_sink_unmirrored.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        tracing::warn!(
            "audit export: a record was not mirrored — the sink's channel full or closed, or no drain running \
             (counted in audit_sink_unmirrored; the hash-chain remains authoritative — re-export from KV)"
        );
    }
}

// ── The node-local head journal (#995; #1073's review, findings 1–4) ─────────
//
// The node promises a sink consumer one record per seq. That promise is about the node's own signing, so it rests on
// the node alone: not on the gossip store, which any member can write and tombstone and whose WAL append for a seal is
// not waited for. Before the drain offers a record to the sink it appends `(seq, content hash)` to a journal under
// `[persistence]`, fsynced (`Journal::append`, the precedent of `authz.durable_epochs`); recovery resumes past the
// highest seq it holds and links to its hash. Without `[persistence]` there is no journal, and the promise says
// nothing about a restart.

const HEAD_STREAM: &str = "audit/head";
const HEAD_ENTRY_VERSION: u8 = 1;
/// Appends between compactions: the journal is folded to its highest entry, so it stays small.
const HEAD_COMPACT_EVERY: u64 = 4096;

#[derive(Clone, Copy, Serialize, Deserialize)]
struct HeadEntry {
    v: u8,
    seq: u64,
    hash: [u8; 32],
}

/// Where `node`'s head journal lives under `[persistence]`.
pub(crate) fn head_journal_path(p: &crate::config::PersistenceConfig, node: &NodeId) -> std::path::PathBuf {
    p.base_path.join(node.to_string()).join("audit").join("head.journal")
}

/// The highest `(seq, content hash)` the head journal at `path` holds: `Ok(None)` when it is absent or empty, `Err`
/// naming the entry when one does not read — the caller refuses to start rather than guess its head.
pub(crate) fn read_head_journal(path: &std::path::Path) -> Result<Option<(u64, [u8; 32])>, String> {
    let entries = match super::journal::read_journal(path) {
        Ok(e) => e,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("{}: {e}", path.display())),
    };
    let mut best: Option<(u64, [u8; 32])> = None;
    for (i, bytes) in entries.iter().enumerate() {
        let e: HeadEntry = serde_json::from_slice(bytes).map_err(|err| format!("{}: entry {i}: {err}", path.display()))?;
        if e.v != HEAD_ENTRY_VERSION {
            return Err(format!("{}: entry {i}: version {}", path.display(), e.v));
        }
        if best.is_none_or(|(s, _)| e.seq >= s) {
            best = Some((e.seq, e.hash));
        }
    }
    Ok(best)
}

/// This node's head, as `ctx`'s `[persistence]` journal holds it (`Ok(None)` without `[persistence]`).
pub(crate) fn journaled_head(ctx: &TaskCtx) -> Result<Option<(u64, [u8; 32])>, String> {
    match &ctx.config.persistence {
        Some(p) => read_head_journal(&head_journal_path(p, &ctx.node_id)),
        None => Ok(None),
    }
}

/// What an `Err` from [`HeadJournal::record`] says about the journal (#1088). The record is not offered whichever it
/// is; what differs is whether the next append can succeed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum HeadJournalError {
    /// The writer refused: a failed append (or a compaction failing after its rename) poisoned it, and it refuses every
    /// later append until the journal is started anew ([`HeadJournal::start_anew`]). `Failed` also carries two
    /// refusals that poison nothing — an entry that does not serialize, an entry over `u32::MAX` bytes — neither
    /// reachable for a fixed-size [`HeadEntry`].
    Poisoned,
    /// The writer task is gone. As [`Poisoned`](Self::Poisoned): nothing more is taken until the journal is started anew.
    Closed,
    /// The queue was full, or the acknowledgement did not arrive (the record may be on disk). The writer is as it was,
    /// so the next append can succeed. A lost acknowledgement can hide a poisoning on the same append (the write failed
    /// and its answer came too late); the next record's append is then refused as `Poisoned`, which corrects it. A
    /// hung disk answers nothing at all, so every record reads `Transient`: the run of them is what reports it
    /// ([`AuditChainState::head_journal_stalled`]).
    Transient,
}

impl HeadJournalError {
    /// Classify `e`. Exhaustive, with no catch-all: a new `JournalError` variant has to be placed here.
    pub(crate) fn of(e: &super::journal::JournalError) -> Self {
        use super::journal::JournalError;
        match e {
            JournalError::Failed(_) => Self::Poisoned,
            JournalError::Closed => Self::Closed,
            JournalError::Saturated | JournalError::DeliveryUnknown => Self::Transient,
        }
    }

    /// Whether mirroring stops until the journal is started anew: it can take no more appends.
    pub(crate) fn stops_mirroring(self) -> bool {
        match self {
            Self::Poisoned | Self::Closed => true,
            Self::Transient => false,
        }
    }
}

/// The refusal an unreadable head journal gives (#1074), in one place: `preflight()` raises it — so `mycelium doctor`
/// names it as `start()` would — and `start()`'s prepare, which reads the journal again for its value, maps a read
/// that fails there with the same words.
#[cfg(feature = "compliance")]
pub(crate) fn head_journal_unreadable(e: String) -> crate::GossipError {
    crate::GossipError::InvalidField { field: "persistence", reason: format!("the audit head journal cannot be read: {e}") }
}

/// The head journal the sink drain writes, one entry per record before it is offered.
pub(crate) struct HeadJournal {
    path: std::path::PathBuf,
    /// Which file it is, also while there is no handle: only that one is replaced by a new start.
    which: std::sync::Arc<super::journal::Which>,
    /// The file was there when this was opened, and held no entry: what was sealed before was never acknowledged.
    pub(crate) found_empty: bool,
    /// `None` between letting go of a poisoned journal and starting it anew.
    pub(crate) journal: Option<std::sync::Arc<super::journal::Journal>>,
    /// The entry with the highest seq the journal has acknowledged: what a journal started anew begins with.
    last: Option<HeadEntry>,
    since_compact: u64,
    /// The writer has refused an append, or is gone: nothing more is taken until the journal is started anew.
    refused: bool,
    /// The one new start that has not ended. The disk may hold it, before it has the journal's lock or after.
    starting: Option<Starting>,
    /// Whether anybody still waits for it: cleared when this goes.
    wanted: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

type Starting = tokio::task::JoinHandle<std::io::Result<std::sync::Arc<super::journal::Journal>>>;

impl Drop for HeadJournal {
    fn drop(&mut self) {
        self.wanted.store(false, std::sync::atomic::Ordering::SeqCst);
    }
}

/// How long after its journal failed the drain first starts it anew; each try that does not end in an acknowledged append
/// doubles the wait, up to [`HEAD_REOPEN_AT_MOST_MS`].
const HEAD_REOPEN_FIRST_MS: u64 = 1_000;
const HEAD_REOPEN_AT_MOST_MS: u64 = 60_000;

/// The head journal is down: when to start it anew.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct HeadDown {
    wait_ms: u64,
    since_ns: u64,
}

impl HeadDown {
    /// It failed now, `before` being how it stood: `None` where it had taken an append since the last failure.
    pub(crate) fn again(before: Option<Self>, now_ns: u64) -> Self {
        let wait_ms = before.map_or(HEAD_REOPEN_FIRST_MS, |d| (d.wait_ms * 2).min(HEAD_REOPEN_AT_MOST_MS));
        Self { wait_ms, since_ns: now_ns }
    }

    /// [`again`](Self::again), from now on: on the journal's clock, which no recording holds.
    pub(crate) fn again_now(before: Option<Self>) -> Self {
        Self::again(before, super::journal::clock_ns())
    }

    pub(crate) fn due(&self, now_ns: u64) -> bool {
        now_ns.saturating_sub(self.since_ns) >= self.wait_ms * 1_000_000
    }
}

impl HeadJournal {
    /// Open (or create) the journal at `path`; the caller has already read it (`read_head_journal`), and `head` is what it said.
    pub(crate) fn open(path: &std::path::Path, head: Option<(u64, [u8; 32])>) -> std::io::Result<Self> {
        let found_empty = head.is_none() && path.is_file();
        #[cfg(test)]
        let journal = super::journal::Journal::open_with_hooks(path, HEAD_STREAM, test_hooks::fault(path), test_hooks::stall(path))?;
        #[cfg(not(test))]
        let journal = super::journal::Journal::open(path, HEAD_STREAM)?;
        let last = head.map(|(seq, hash)| HeadEntry { v: HEAD_ENTRY_VERSION, seq, hash });
        Ok(Self { path: path.to_path_buf(), which: std::sync::Arc::clone(journal.which()), found_empty, journal: Some(journal), last, since_compact: 0, refused: false, starting: None, wanted: std::sync::Arc::new(true.into()) })
    }

    /// **Start the journal anew** after its writer was poisoned or lost (#1088): a fresh file that begins with the last entry
    /// acknowledged. The old file is not read ([`Journal::open_anew`](super::journal::Journal::open_anew) says why).
    ///
    /// The caller is the writer's only sender, and the writer answers in order: the refusal that led here was its last word on
    /// everything sent before, so nothing is left for it to write. An entry whose acknowledgement was lost is not carried over:
    /// its record was not offered.
    ///
    /// On the blocking pool, and waited for no longer than an append. **One at a time:** while a start hangs at the disk no other
    /// begins, and what it opens in the end is taken by the next call, since nothing was acknowledged in between.
    pub(crate) async fn start_anew(&mut self) -> Result<(), String> {
        self.journal = None; // and with it the lock on the file
        let bound = super::journal::ACK_TIMEOUT;
        let held = match self.starting.take() {
            Some(held) if !held.is_finished() => {
                self.starting = Some(held);
                return Err("the try before this one has not ended: the disk does not answer".into());
            }
            Some(ended) => ended,
            None => self.begin()?,
        };
        // Kept here while it is waited for, so that a caller that stops waiting leaves it to the next.
        let ended = super::journal::Journal::within(bound, self.starting.insert(held)).await;
        let ended = ended.ok_or_else(|| format!("the disk did not answer in {} ms", bound.as_millis()))?;
        self.starting = None;
        self.journal = Some(ended.map_err(|e| e.to_string())?.map_err(|e| e.to_string())?);
        (self.since_compact, self.refused) = (0, false);
        Ok(())
    }

    fn begin(&self) -> Result<Starting, String> {
        let (path, record) = (self.path.clone(), self.last.map(|e| serde_json::to_vec(&e)).transpose().map_err(|e| e.to_string())?);
        let (wanted, which) = (std::sync::Arc::clone(&self.wanted), std::sync::Arc::clone(&self.which));
        Ok(tokio::task::spawn_blocking(move || {
            #[cfg(test)]
            test_hooks::wait_where_held(&path);
            #[cfg(test)]
            let hooks = super::journal::Hooks::on_append(test_hooks::fault(&path), test_hooks::stall(&path));
            #[cfg(not(test))]
            let hooks = Default::default();
            super::journal::Journal::open_anew(&path, HEAD_STREAM, record.as_slice(), hooks, &wanted, &which)
        }))
    }

    /// Whether the journal has to be [started anew](Self::start_anew) to take another entry. An append it did not answer in time
    /// is no reason: that writer may still be writing.
    pub(crate) fn is_down(&self) -> bool {
        self.refused
    }

    /// Record `signed`'s seq and hash, fsynced, and raise `ctx`'s journaled high-water. `Err`: the record must not be
    /// offered. [`HeadJournalError::of`] says whether the journal can go on: a failed append poisons it, so every later
    /// record is refused too until it is [started anew](Self::start_anew); a full queue or a lost acknowledgement leaves it
    /// running.
    pub(crate) async fn record(&mut self, ctx: &TaskCtx, signed: &SignedAuditRecord) -> Result<(), super::journal::JournalError> {
        let entry = HeadEntry { v: HEAD_ENTRY_VERSION, seq: signed.record.seq, hash: signed.record.content_hash() };
        let bytes = serde_json::to_vec(&entry).map_err(|e| super::journal::JournalError::Failed(e.to_string()))?;
        let journal = self.journal.as_ref().ok_or(super::journal::JournalError::Closed)?;
        if let Err(e) = journal.append(bytes).await {
            self.refused |= HeadJournalError::of(&e).stops_mirroring();
            return Err(e);
        }
        {
            let mut guard = ctx.audit_chain.lock().unwrap_or_else(|e| e.into_inner());
            guard.journaled_high = Some(guard.journaled_high.map_or(entry.seq, |h| h.max(entry.seq)));
        }
        if self.last.is_none_or(|l| l.seq <= entry.seq) {
            self.last = Some(entry);
        }
        self.since_compact += 1;
        if self.since_compact >= HEAD_COMPACT_EVERY {
            self.since_compact = 0;
            let keep_from = self.last.map_or(0, |l| l.seq);
            let keep: super::journal::KeepRecord = Box::new(move |b: &[u8]| {
                serde_json::from_slice::<HeadEntry>(b).map_or(true, |e| e.seq >= keep_from)
            });
            if let Err(e) = journal.rewrite(keep).await {
                tracing::warn!(error = %e, "audit: the head journal was not compacted; it keeps growing until the next try");
            }
        }
        Ok(())
    }
}

// ── Checkpointing & retention (SOC 2 WS-D) ──────────────────────────────────
//
// Verification runs from genesis, so old records can't just be deleted (the head then
// reads `SequenceGap`/`BrokenLink`). A **signed checkpoint** attests a trusted mid-chain
// boundary — "records [0..N) verified; the running hash after record N-1 is P" — so records
// [0..N) can be exported (WS-C) and pruned, and verification resumes from the checkpoint.

/// KV prefix for signed audit checkpoints — a **separate** namespace from `sys/audit/` so
/// pruning the trail never touches checkpoints. One sub-stream per node.
pub const AUDIT_CHECKPOINT_PREFIX: &str = "sys/audit-checkpoint/";

/// KV key for a checkpoint at boundary `seq`: `sys/audit-checkpoint/{node}/{seq:016x}`.
pub fn checkpoint_key(node: &NodeId, seq: u64) -> String {
    format!("{AUDIT_CHECKPOINT_PREFIX}{node}/{seq:016x}")
}

/// A node's statement of where its chain stood: `prev_hash` is the content hash of record `checkpoint_seq - 1`, and through the links
/// that covers every record before it. Signed by the node's key pair, `audit/checkpoint` of its fleet.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuditCheckpoint {
    pub node_id: NodeId,
    pub checkpoint_seq: u64,
    pub prev_hash: [u8; 32],
    pub hlc: u64,
    /// The root of the node's revocation log as the node sees it ([`revocation_head`](super::GossipAgent::revocation_head)), and how
    /// many revocations are under it: what the proofs of `GET /gateway/transparency` lead to, in a statement somebody signed.
    pub revocation_root: [u8; 32],
    pub revocations: u64,
}

impl AuditCheckpoint {
    fn canonical(&self) -> Vec<u8> {
        mycelium_core::serde_fixint::to_vec(self).unwrap_or_default()
    }
}

/// An [`AuditCheckpoint`] and its writer's signature.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SignedAuditCheckpoint {
    pub checkpoint: AuditCheckpoint,
    pub sig: Vec<u8>,
}

impl SignedAuditCheckpoint {
    /// Sign as a node does, with its key pair.
    pub fn sign(checkpoint: AuditCheckpoint, fleet: FleetId, pair: &SecretKey) -> Result<Self, SignError> {
        let sig = sig::sign(&sig::domain::AUDIT_CHECKPOINT, fleet, pair, &checkpoint.canonical())?.to_bytes();
        Ok(Self { checkpoint, sig })
    }

    /// Which of `pairs` signed it in `fleet`. As for a record, it does not say when.
    pub fn signer<'k>(&self, fleet: FleetId, pairs: &'k [PublicKey]) -> Option<&'k PublicKey> {
        let signature = Signature::from_bytes(&self.sig).ok()?;
        sig::verify(&sig::domain::AUDIT_CHECKPOINT, fleet, pairs, &self.checkpoint.canonical(), &signature).ok()
    }
    pub fn encode(&self) -> Bytes {
        Bytes::from(mycelium_core::serde_fixint::to_vec(self).unwrap_or_default())
    }
    pub fn decode(bytes: &[u8]) -> Option<Self> {
        mycelium_core::serde_fixint::from_slice(bytes).ok()
    }
}

/// Seal a checkpoint at the current chain boundary (records sealed so far) and write it to
/// `sys/audit-checkpoint/{self}/{seq}`. Returns `(checkpoint_seq, prev_hash)`. Requires `tls`.
pub(crate) fn create_checkpoint(ctx: &TaskCtx) -> Result<(u64, [u8; 32]), crate::error::GossipError> {
    let tls = ctx.tls.get().ok_or(crate::error::GossipError::InvalidField {
        field:  "tls",
        reason: "audit checkpoint requires the tls identity (set GossipConfig::tls)".into(),
    })?;
    let hlc = ctx.hlc.tick();
    let (seq, prev) = {
        let guard = ctx.audit_chain.lock().unwrap_or_else(|e| e.into_inner());
        (guard.next_seq, guard.last_hash)
    };
    let (revocation_root, revocations) = super::transparency::revocation_head(ctx, &ctx.node_id);
    let cp = AuditCheckpoint { node_id: ctx.node_id.clone(), checkpoint_seq: seq, prev_hash: prev, hlc, revocation_root, revocations: revocations as u64 };
    let pair = tls.identity_pair();
    let signed = SignedAuditCheckpoint::sign(cp, tls.fleet(), &pair).map_err(not_signed)?;
    let key = pair.public().as_bytes()[..32].try_into().expect("a pair begins with its Ed25519 half");
    let _ = mycelium_core::kv_handle::KvHandle::from_core(std::sync::Arc::clone(&ctx.core))
        .set(checkpoint_key(&ctx.node_id, seq), signed.encode());
    ctx.audit_history.made_checkpoint(super::audit_history::OwnCheckpoint { seq, prev_hash: prev, key });
    Ok((seq, prev))
}

/// Offer `r` to the sink, and before it the certificate of the key it is under when that is not the last one given.
pub(crate) fn export(ctx: &TaskCtx, sink: &dyn AuditSink, given: &mut Option<PublicKey>, r: &SignedAuditRecord) {
    if let Some(tls) = ctx.tls.get()
        && !given.as_ref().is_some_and(|k| r.signer(tls.fleet(), std::slice::from_ref(k)).is_some())
        && let Some(s) = super::audit_history::signers(ctx, &ctx.node_id).of_record(r)
    {
        sink.certificate(&ctx.node_id, s.certificate());
        *given = Some(s.ed25519().clone());
    }
    sink.export(r);
}

fn not_signed(e: SignError) -> crate::error::GossipError {
    crate::error::GossipError::InvalidField { field: "audit", reason: format!("nothing was signed: {e}") }
}

/// What the store holds of one stream, in key order, and the certificates to judge it by. **A read for one node walks everything under `sys/`**, so whoever
/// reads many takes them [all at once](Self::of_all).
pub(crate) struct StreamRows {
    pub(crate) records: Vec<(std::sync::Arc<str>, bytes::Bytes)>,
    pub(crate) checkpoints: Vec<(std::sync::Arc<str>, bytes::Bytes)>,
    pub(crate) certificates: Vec<std::sync::Arc<[u8]>>,
}

impl StreamRows {
    pub(crate) fn of(ctx: &TaskCtx, node: &NodeId) -> Self {
        let read = |prefix: String| crate::store::scan_kv_prefix(&ctx.kv_state, &prefix);
        Self {
            records: read(audit_stream_prefix(node)),
            checkpoints: read(format!("{AUDIT_CHECKPOINT_PREFIX}{node}/")),
            certificates: super::revocation::certificates_of(ctx, node),
        }
    }

    /// Of every node with a stream here, in five walks however many there are. By name.
    pub(crate) fn of_all(ctx: &TaskCtx) -> BTreeMap<String, (NodeId, Self)> {
        let identities = super::revocation::AllRows::of(ctx);
        let mut all: BTreeMap<String, (NodeId, Self)> = BTreeMap::new();
        for (key, value) in crate::store::scan_kv_prefix(&ctx.kv_state, AUDIT_PREFIX) {
            let Some((name, _)) = key[AUDIT_PREFIX.len()..].split_once('/') else { continue };
            if let Some((_, rows)) = all.get_mut(name) {
                rows.records.push((key, value));
            } else if let Some(node) = name.parse::<NodeId>().ok().filter(|n| n.to_string() == name) {
                let certificates = identities.certificates_of(ctx, &node);
                all.insert(name.to_string(), (node, Self { records: vec![(std::sync::Arc::clone(&key), value)], checkpoints: Vec::new(), certificates }));
            }
        }
        for (key, value) in crate::store::scan_kv_prefix(&ctx.kv_state, AUDIT_CHECKPOINT_PREFIX) {
            if let Some((name, _)) = key[AUDIT_CHECKPOINT_PREFIX.len()..].split_once('/')
                && let Some((_, rows)) = all.get_mut(name)
            {
                rows.checkpoints.push((key, value));
            }
        }
        all
    }

    /// The records of `node` among them, and how many keys are none ([`read_stream_checked`]).
    pub(crate) fn read(&self, node: &NodeId) -> (Vec<SignedAuditRecord>, u64) {
        records_in(&self.records, node)
    }

    pub(crate) fn read_checkpoints(&self, node: &NodeId) -> Vec<SignedAuditCheckpoint> {
        checkpoints_in(&self.checkpoints, node)
    }
}

/// The checkpoints of `node` in the store, as they are.
pub(crate) fn stored_checkpoints(ctx: &TaskCtx, node: &NodeId) -> Vec<SignedAuditCheckpoint> {
    checkpoints_in(&crate::store::scan_kv_prefix(&ctx.kv_state, &format!("{AUDIT_CHECKPOINT_PREFIX}{node}/")), node)
}

fn checkpoints_in(rows: &[(std::sync::Arc<str>, bytes::Bytes)], node: &NodeId) -> Vec<SignedAuditCheckpoint> {
    rows.iter()
        .filter_map(|(_, v)| SignedAuditCheckpoint::decode(v))
        .filter(|c| &c.checkpoint.node_id == node)
        .collect()
}

/// The checkpoints of `node` that a key of it signed, by `checkpoint_seq`. Where the stream begins is read from them, not what
/// counts.
fn signed_checkpoints(stored: &[SignedAuditCheckpoint], keys: &Signers) -> Vec<AuditCheckpoint> {
    let mut cps: Vec<AuditCheckpoint> = stored.iter().filter(|c| keys.of_checkpoint(c).is_some()).map(|c| c.checkpoint.clone()).collect();
    cps.sort_by_key(|c| c.checkpoint_seq);
    cps
}

/// The highest seq held here of `node`'s stream at which there is a record a key of it signed. What any member can plant above is passed over, up to
/// [`MAX_PLANTED`] of it.
pub(crate) fn highest_signed(ctx: &TaskCtx, node: &NodeId) -> Option<u64> {
    const MAX_PLANTED: usize = 256;
    let rows = crate::store::scan_kv_prefix(&ctx.kv_state, &audit_stream_prefix(node));
    if rows.is_empty() {
        return None;
    }
    let keys = super::audit_history::signers(ctx, node);
    rows.iter().rev().take(MAX_PLANTED).find_map(|row| records_in(std::slice::from_ref(row), node).0.pop().filter(|r| keys.of_record(r).is_some())).map(|r| r.record.seq)
}

/// Parse the `seq` out of an audit record key `sys/audit/{node}/{seq:016x}`.
fn parse_audit_seq(key: &str, node: &NodeId) -> Option<u64> {
    let stream = audit_stream_prefix(node);
    let hex = key.strip_prefix(&stream)?;
    if hex.len() != 16 || !hex.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)) {
        return None;
    }
    u64::from_str_radix(hex, 16).ok()
}

/// Remove this node's records below the newest checkpoint **it made itself** under its current key, as its own memory says
/// ([`AuditHistory`](super::audit_history::AuditHistory)), whose hash is the one its own chain has there. A checkpoint in the store
/// is not enough: whoever had this key could have written it. A node that has lost its journal prunes nothing until it makes a
/// checkpoint again. Export first. Returns how many records were removed.
pub(crate) fn prune_to_checkpoint(ctx: &TaskCtx, node: &NodeId) -> usize {
    let Some(tls) = ctx.tls.get().filter(|_| node == &ctx.node_id) else { return 0 };
    let chain: BTreeMap<u64, [u8; 32]> = read_stream(ctx, node).iter().map(|r| (r.record.seq, r.record.content_hash())).collect();
    let head = {
        let guard = ctx.audit_chain.lock().unwrap_or_else(|e| e.into_inner());
        (guard.next_seq, guard.last_hash)
    };
    // The record below the boundary, or the head when the boundary is the head's. Slots a seal passed over lie between.
    let ours = |c: &super::audit_history::OwnCheckpoint| {
        head == (c.seq, c.prev_hash) || chain.range(..c.seq).next_back().is_some_and(|(_, h)| *h == c.prev_hash)
    };
    let Some(boundary) = ctx.audit_history.own_checkpoints(&tls.verifying_key_bytes()).iter().filter(|c| ours(c)).map(|c| c.seq).max() else {
        tracing::info!(%node, "audit: nothing pruned: this node remembers no checkpoint of its own under its current key that its chain agrees with");
        return 0;
    };
    // Post-360 plan row Q: prune only records that verify in the chain; a record recovery could not
    // verify is kept (and stays reported) — retention never discards what the safety net kept.
    let linked: std::collections::HashSet<u64> = segments(ctx, node).linked.into_iter().collect();
    let kv = mycelium_core::kv_handle::KvHandle::from_core(std::sync::Arc::clone(&ctx.core));
    let mut pruned = 0;
    for (key, _) in crate::store::scan_kv_prefix(&ctx.kv_state, &audit_stream_prefix(node)) {
        if let Some(seq) = parse_audit_seq(&key, node)
            && seq < boundary
            && linked.contains(&seq)
            && kv.delete(key)
        {
            pruned += 1;
        }
    }
    pruned
}

/// Read `node`'s audit stream from the local KV view, decoded and ordered by seq. Only keys that are
/// `{seq:016x}` and whose record names that seq and `node` are read (post-360 plan row Q): anything
/// else under the prefix is not part of the stream — see [`read_stream_checked`].
pub(crate) fn read_stream(ctx: &TaskCtx, node: &NodeId) -> Vec<SignedAuditRecord> {
    read_stream_checked(ctx, node).0
}

/// [`read_stream`], with the number of keys under the stream's prefix that were not read: not
/// `{seq:016x}`, not a record, or a record naming another seq or node.
pub(crate) fn read_stream_checked(ctx: &TaskCtx, node: &NodeId) -> (Vec<SignedAuditRecord>, u64) {
    records_in(&crate::store::scan_kv_prefix(&ctx.kv_state, &audit_stream_prefix(node)), node)
}

fn records_in(rows: &[(std::sync::Arc<str>, bytes::Bytes)], node: &NodeId) -> (Vec<SignedAuditRecord>, u64) {
    let mut malformed = 0u64;
    let mut out: Vec<SignedAuditRecord> = Vec::new();
    for (key, value) in rows {
        match (parse_audit_seq(key, node), SignedAuditRecord::decode(value)) {
            (Some(seq), Some(sr)) if sr.record.seq == seq && &sr.record.node_id == node => out.push(sr),
            _ => malformed += 1,
        }
    }
    out.sort_by_key(|sr| sr.record.seq);
    (out, malformed)
}

/// How a node's stream reads, segment by segment (post-360 plan row Q): the records that verify as
/// one hash-linked chain from its anchor (genesis, or the checkpoint at its first record) — a
/// verified prefix and, after records that do not verify, the tail sealed after recovery, which
/// links to the prefix by hash — and the records that do not.
#[non_exhaustive]
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AuditSegments {
    /// Seqs of the records that verify, in order.
    pub linked: Vec<u64>,
    /// Seqs of the records that do not verify — kept, never sealed over.
    pub unverified: Vec<u64>,
    /// Keys under the stream that are not records of it (see `read_stream_checked`).
    pub malformed: u64,
    /// The first reason a record did not verify.
    pub first_error: Option<AuditVerifyError>,
    /// The last verified record, `(seq, content hash)` — where the chain's head is.
    pub head: Option<(u64, [u8; 32])>,
    /// Seqs of the records, among `linked`, that link **across a gap** (#995; #1073's review): every slot between the
    /// previous verified record and this one is held — a value that is not the node's record, or a tombstone — or, in
    /// the node's own stream, empty at or below the highest seq its head journal holds (a record the store lost at a
    /// crash). This record, signed by the node, links to a record the store does not hold (one a planted value
    /// superseded, which only the sink has, one a member deleted, or one lost). Only the node can sign it, so it is
    /// linked, and it is reported apart from `unverified`: a genuine record whose predecessor was lost or overwritten.
    /// Always empty from [`verify_linked`], which sees no store.
    pub linked_across_gap: Vec<u64>,
    /// The gap the first such link crosses, as [`verify_stream`] reports it.
    pub(crate) first_gap_crossed: Option<AuditVerifyError>,
}

/// **Verify a stream by its hash links** (post-360 plan row Q) — the rule a node itself verifies its
/// stream by, public so an [`AuditSink`] consumer verifies an export the same way. Walk `records`
/// (ordered by seq) from the anchor `(anchor_seq, anchor_prev)` — `(0, [0; 32])` for genesis, or a
/// checkpoint's `(checkpoint_seq, prev_hash)`: a record verifies when it is `owner`'s, signed under one
/// of `keys`, at a seq past the head and linked to it by hash. Seqs may jump (a seal skips a slot
/// occupied by a record that did not verify); hashes may not. Returns which records verify — the
/// prefix and the tail linked to it — and which do not; every record verified ⇔ `unverified` empty.
///
/// **The anchor is the caller's to trust:** take `(anchor_seq, anchor_prev)` from a checkpoint whose
/// signature you verified ([`SignedAuditCheckpoint::signer`] under the node's key pairs), or `(0, [0; 32])`
/// for a stream from genesis. A record is judged against it, not the anchor against anything.
pub fn verify_linked(records: &[SignedAuditRecord], owner: &NodeId, keys: &AuditSigners, anchor_seq: u64, anchor_prev: [u8; 32]) -> AuditSegments {
    walk(records.iter(), owner, &|i| records[i].verify(keys), anchor_seq, anchor_prev, &|_| false)
}

/// [`verify_linked`]'s implementation, shared with the node's own recovery and verification. `crossable` says whether
/// a slot of the stream is a gap a link may cross (see [`AuditSegments::linked_across_gap`] and [`crossable`]).
///
/// `signed` says whether a key of the owner signed the record at a place.
fn walk<'a>(records: impl Iterator<Item = &'a SignedAuditRecord>, node: &NodeId, signed: &dyn Fn(usize) -> bool, anchor_seq: u64, anchor_prev: [u8; 32], crossable: &dyn Fn(u64) -> bool) -> AuditSegments {
    let mut seg = AuditSegments::default();
    let mut head_hash = anchor_prev;
    let mut min_seq = anchor_seq;
    for (i, sr) in records.enumerate() {
        let seq = sr.record.seq;
        let res = if seq < min_seq {
            Err(AuditVerifyError::SequenceGap { expected: min_seq, found: seq })
        } else {
            follows(sr, node, seq, head_hash, || signed(i))
        };
        match res {
            Ok(()) => {
                head_hash = sr.record.content_hash();
                seg.head = Some((seq, head_hash));
                seg.linked.push(seq);
                min_seq = seq.saturating_add(1);
            }
            // Across a gap only: every slot since the head is crossable, and the record is the owner's, signed under
            // its keys. Every other link check stays strict.
            Err(_) if seq > min_seq && &sr.record.node_id == node && signed(i) && (min_seq..seq).all(crossable) => {
                if seg.first_gap_crossed.is_none() {
                    seg.first_gap_crossed = Some(AuditVerifyError::SequenceGap { expected: min_seq, found: seq });
                }
                head_hash = sr.record.content_hash();
                seg.head = Some((seq, head_hash));
                seg.linked.push(seq);
                seg.linked_across_gap.push(seq);
                min_seq = seq.saturating_add(1);
            }
            Err(e) => {
                if seg.first_error.is_none() {
                    seg.first_error = Some(if seq != min_seq && seg.unverified.is_empty() {
                        AuditVerifyError::SequenceGap { expected: min_seq, found: seq }
                    } else {
                        e
                    });
                }
                seg.unverified.push(seq);
            }
        }
    }
    seg
}

/// Whether slot `q` of `node`'s stream is a gap a link may cross: held, or — in this node's own stream — empty at or
/// below `journaled`, the highest seq its head journal holds (this node signed every seq up to it).
fn crossable(ctx: &TaskCtx, node: &NodeId, journaled: Option<u64>, q: u64) -> bool {
    match slot(ctx, node, q) {
        Slot::Held => true,
        Slot::Free => node == &ctx.node_id && journaled.is_some_and(|j| q <= j),
        Slot::Record => false,
    }
}

/// This node's checkpoints in the store that nobody but it can have made: under its current key, or as it remembers making them. A key it replaced
/// can sign one with any hash in it.
fn own_checkpoints_in_store(ctx: &TaskCtx, node: &NodeId, keys: &Signers) -> Vec<AuditCheckpoint> {
    let mut cps: Vec<AuditCheckpoint> = stored_checkpoints(ctx, node)
        .into_iter()
        .filter(|c| keys.of_checkpoint(c).is_some_and(|s| {
            s.state == super::audit_history::AuditKeyState::Current || ctx.audit_history.own_checkpoints(&s.key).iter().any(|o| (o.seq, o.prev_hash) == (c.checkpoint.checkpoint_seq, c.checkpoint.prev_hash))
        }))
        .map(|c| c.checkpoint)
        .collect();
    cps.sort_by_key(|c| c.checkpoint_seq);
    cps
}

/// Where this node's own stream goes on from at a start: [`anchor`], by its own checkpoints alone.
fn own_anchor(ctx: &TaskCtx, node: &NodeId, keys: &Signers, records: &[SignedAuditRecord]) -> Option<(u64, [u8; 32])> {
    anchor_at(own_checkpoints_in_store(ctx, node, keys), records)
}

/// The anchor a node's stream verifies from: genesis, or the checkpoint at its first record.
fn anchor(stored: &[SignedAuditCheckpoint], keys: &Signers, records: &[SignedAuditRecord]) -> Option<(u64, [u8; 32])> {
    anchor_at(signed_checkpoints(stored, keys), records)
}

fn anchor_at(cps: Vec<AuditCheckpoint>, records: &[SignedAuditRecord]) -> Option<(u64, [u8; 32])> {
    match records.first() {
        None => cps.last().map(|cp| (cp.checkpoint_seq, cp.prev_hash)),
        Some(first) if first.record.seq == 0 => Some((0, [0u8; 32])),
        // The checkpoint at the first record; else the newest checkpoint below it (the boundary record
        // was removed after pruning — numbering resumes at the boundary, not at genesis among exported,
        // pruned slots); else genesis.
        Some(first) => {
            let at = cps.iter().find(|c| c.checkpoint_seq == first.record.seq)
                .or_else(|| cps.iter().filter(|c| c.checkpoint_seq <= first.record.seq).max_by_key(|c| c.checkpoint_seq));
            Some(at.map_or((0, [0u8; 32]), |cp| (cp.checkpoint_seq, cp.prev_hash)))
        }
    }
}

/// A stream read once: what each record rests on, and how they link.
pub(crate) struct StreamRead {
    pub(crate) judged: super::audit_history::Judged,
    pub(crate) seg: AuditSegments,
    /// Whether this node knows any key of the stream's owner.
    signers: bool,
}

/// Read `node`'s stream and judge it, each signature checked once, or not at all where the last look has. **It costs the stream**: from a handler, off the
/// runtime.
pub(crate) fn read_judged(ctx: &TaskCtx, node: &NodeId) -> StreamRead {
    judge_rows(ctx, node, &StreamRows::of(ctx, node))
}

/// [`read_judged`] of what was read from the store already.
pub(crate) fn judge_rows(ctx: &TaskCtx, node: &NodeId, rows: &StreamRows) -> StreamRead {
    let keys = super::audit_history::signers_by(ctx, node, &rows.certificates);
    let ((records, malformed), checkpoints) = (rows.read(node), rows.read_checkpoints(node));
    let from = anchor(&checkpoints, &keys, &records);
    let mut judged = super::audit_history::judge(ctx, node, records, &checkpoints, &keys);
    ctx.audit_history.keep_checked(node, &keys, &mut judged);
    let mut seg = AuditSegments::default();
    if let Some((seq, prev)) = from.filter(|_| !keys.is_empty() || !judged.records.is_empty()) {
        let journaled = if node == &ctx.node_id { ctx.audit_chain.lock().unwrap_or_else(|e| e.into_inner()).journaled_high } else { None };
        seg = walk(judged.records.iter().map(|j| &j.signed), node, &|i| judged.signed[i], seq, prev, &|q| crossable(ctx, node, journaled, q));
        if node == &ctx.node_id {
            ctx.audit_chain.lock().unwrap_or_else(|e| e.into_inner()).linked_across_gap = seg.linked_across_gap.len() as u64;
        }
    }
    seg.malformed = malformed;
    StreamRead { judged, seg, signers: !keys.is_empty() }
}

/// `node`'s stream, segment by segment: what verifies, what does not (see [`AuditSegments`]).
pub(crate) fn segments(ctx: &TaskCtx, node: &NodeId) -> AuditSegments {
    read_judged(ctx, node).seg
}

/// `node`'s stream with the standing of each record.
pub(crate) fn judged_stream(ctx: &TaskCtx, node: &NodeId) -> super::audit_history::Judged {
    read_judged(ctx, node).judged
}

/// How many records of a stream stand, by basis ([`GossipAgent::audit_verify`](super::GossipAgent::audit_verify)).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct AuditTally {
    pub current_key: u64,
    pub linked_by_current_key: u64,
    pub seen_here: u64,
    /// On the word of other nodes.
    pub witnessed: u64,
    /// The node's own word, after its key was stolen.
    pub own_word: u64,
    /// **The lowest seq from which the node has explained a second history** ([`GossipAgent::explain_audit_branch`](super::GossipAgent::explain_audit_branch)):
    /// the stream is not one plain history from there, though it verifies.
    pub explained_branch: Option<u64>,
    /// **This node saw the log go on to this seq, or a checkpoint of its owner says so, and that record is not here**: a member deleted the newest ones, or they have not come yet. What is here verifies
    /// all the same.
    pub seen_beyond: Option<u64>,
}

/// Verify `node`'s full stream: every record signed by a key of the node, linked to the one before it from genesis or a checkpoint
/// with no gap, and standing. `Ok` says on what basis how many stand; `Err` is the first reason they do not all.
pub(crate) fn verify_stream(ctx: &TaskCtx, node: &NodeId) -> Result<AuditTally, AuditVerifyError> {
    read_judged(ctx, node).verify()
}

impl StreamRead {
    /// [`verify_stream`] of what was read.
    pub(crate) fn verify(&self) -> Result<AuditTally, AuditVerifyError> {
        use super::audit_history::{AuditBasis, AuditDoubt, AuditStanding};
        if !self.signers {
            return Err(AuditVerifyError::UnknownSigner);
        }
        let Self { seg, judged, .. } = self;
        if let Some(e) = seg.first_error.clone().or(seg.first_gap_crossed.clone()) {
            // A record this node cannot check is not a bad signature.
            let unknown = AuditStanding::Unattested(AuditDoubt::SignerUnknown);
            return Err(match judged.records.iter().find(|r| r.standing == unknown) {
                Some(r) if matches!(e, AuditVerifyError::BadSignature { seq } if seq == r.signed.record.seq) => {
                    AuditVerifyError::Unattested { seq: r.signed.record.seq, why: AuditDoubt::SignerUnknown }
                }
                _ => e,
            });
        }
        let mut tally = AuditTally { explained_branch: judged.explained.iter().map(|b| b.seq).min(), seen_beyond: judged.seen_beyond, ..Default::default() };
        for r in &judged.records {
            let seq = r.signed.record.seq;
            match r.standing {
                AuditStanding::Attested { basis, .. } => match basis {
                    AuditBasis::CurrentKey => tally.current_key += 1,
                    AuditBasis::LinkedByCurrentKey => tally.linked_by_current_key += 1,
                    AuditBasis::SeenHere { .. } => tally.seen_here += 1,
                    AuditBasis::Witnessed { .. } => tally.witnessed += 1,
                    AuditBasis::OwnWord => tally.own_word += 1,
                },
                AuditStanding::Unattested(why) => return Err(AuditVerifyError::Unattested { seq, why }),
                AuditStanding::Conflict => return Err(AuditVerifyError::Conflict { seq }),
            }
        }
        Ok(tally)
    }
}

/// What a restart recovered of this node's own chain head (see [`restore_chain_head`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RecoveredHead {
    /// The sequence number the next seal takes.
    pub(crate) next_seq: u64,
    /// The content hash the next seal links to.
    pub(crate) last_hash: [u8; 32],
    /// Records verified from the anchor, in order.
    pub(crate) verified: usize,
    /// Why the fold stopped before the end of the persisted stream, if it did: the first record
    /// that did not verify.
    pub(crate) unverified: Option<AuditVerifyError>,
    /// The lowest and highest seqs of the records that did not verify. None is sealed over: a seal
    /// skips any slot one occupies.
    pub(crate) unverified_range: Option<(u64, u64)>,
    /// How many records did not verify.
    pub(crate) unverified_count: u64,
    /// Keys under the stream that are not records of it.
    pub(crate) malformed: u64,
    /// The unverified seqs as sorted, disjoint, inclusive runs.
    pub(crate) unverified_runs: Vec<(u64, u64)>,
    /// The held slots anywhere in the stream (#995; see `Slot::Held`) — below the head too, tombstones included, but
    /// not the node's own pruned slots below its anchor — as sorted, disjoint, inclusive runs (at most
    /// [`MAX_KEPT_RUNS`]).
    pub(crate) held_runs: Vec<(u64, u64)>,
    /// How many held slots there are (exact, whatever `held_runs` kept).
    pub(crate) held_count: u64,
    /// Runs left out of the two lists because a list was full.
    pub(crate) runs_overflow: u64,
    /// Records linked across a gap (see [`AuditSegments::linked_across_gap`]).
    pub(crate) linked_across_gap: usize,
    /// The head journal's highest seq, when it was ahead of the store's verified head (#1073's review, findings 1–3).
    pub(crate) journal_ahead: Option<u64>,
    /// The head journal's highest seq, if it holds one.
    pub(crate) journaled_high: Option<u64>,
    /// The highest seq the head journal alone holds: what the sink was offered. What the node wrote down that it sealed says nothing of that.
    pub(crate) offered_high: Option<u64>,
}

/// Sorted seqs as inclusive runs, merged into `runs` (bounded by [`MAX_KEPT_RUNS`]); returns how many were left out.
fn runs_from_sorted(seqs: &[u64], runs: &mut Vec<(u64, u64)>) -> u64 {
    let mut left_out = 0u64;
    let mut i = 0;
    while i < seqs.len() {
        let lo = seqs[i];
        let mut hi = lo;
        while i + 1 < seqs.len() && seqs[i + 1] == hi.saturating_add(1) {
            i += 1;
            hi = seqs[i];
        }
        left_out += u64::from(merge_run(runs, lo, hi).1);
        i += 1;
    }
    left_out
}

/// The held slots of `node`'s stream in this node's store, tombstones included (a full pass over the store, once at
/// start): every held slot at or after `tomb_floor`, and a live held value below it. A tombstone below `tomb_floor` —
/// the anchor or the newest checkpoint's boundary, whichever is higher — is the node's own pruning
/// (`prune_to_checkpoint` removes records below the newest boundary), not held (#1073's review round 2, N6).
fn held_slots(ctx: &TaskCtx, node: &NodeId, tomb_floor: u64) -> Vec<u64> {
    let prefix = audit_stream_prefix(node);
    let guard = ctx.kv_state.store.pin();
    let mut out: Vec<u64> = guard
        .iter()
        .filter_map(|(k, e)| {
            let hex = k.strip_prefix(prefix.as_str())?;
            if hex.len() != 16 || !hex.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)) {
                return None;
            }
            let seq = u64::from_str_radix(hex, 16).ok()?;
            let held = slot_of(e.data.as_deref(), node, seq) == Slot::Held;
            (held && (e.data.is_some() || seq >= tomb_floor)).then_some(seq)
        })
        .collect();
    out.sort_unstable();
    out
}

/// Fold this node's **own** persisted stream to the chain head a restart must resume from.
///
/// `AuditChainState::new()` is genesis, and until this existed nothing read the stream back at
/// `start()`: a restarted node with `[persistence]` sealed seq 0 again with a zero `prev_hash`,
/// and LWW overwrote the original genesis record — the tamper-evident chain erased its own history
/// at every restart (found 2026-10-09).
///
/// **Verified, not trusted.** The records are in plain KV, so whoever can write the files can plant
/// one. The fold anchors at genesis — or, for a stream pruned below a signed checkpoint
/// (`prune_to_checkpoint`), at the checkpoint whose boundary is the first present record; with no
/// record at all, at the newest checkpoint — and walks forward through [`verify_chain_keys`] one
/// record at a time under the retained key set. The head is the end of the **longest verified
/// prefix**; the first record that does not verify is returned in `unverified`, so a forged record
/// seeds nothing. **Then the head moves past every occupied slot directly after it** — a record of
/// this node that does not verify (kept, reported unverified; post-360 plan row Q) or a slot held by
/// anything else, a value that is not a record of this node or a tombstone (#995, `Slot::Held`:
/// this node may have signed and offered a record there before the restart, and it promises a sink
/// consumer one record per seq) — so the next seal never takes a slot something occupies. Only the
/// contiguous run after the head is passed, never a far-away value. `None` when there is nothing to
/// recover: no key to verify under (no `tls` — nothing could have been sealed), or no record, no
/// checkpoint and nothing at genesis's slot.
pub(crate) fn recover_chain_head(ctx: &TaskCtx) -> Option<RecoveredHead> {
    let node = &ctx.node_id;
    let keys = super::audit_history::signers(ctx, node);
    if keys.is_empty() {
        return None;
    }
    let (records, malformed) = read_stream_checked(ctx, node);
    // **Nothing is taken on for where it stands.** Whoever has a key this node replaced can sign records on top of its log, or in the slots of its
    // newest ones, with any date, and any member can write them; the next record would vouch for them. A record under a key that is not the current
    // one is this node's if something under the current key links down to it, or if it is at or below what the node wrote down that it sealed last. The
    // others stay in the store and are counted.
    let sealed = ctx.audit_history.sealed_last();
    let mut doubtful = Vec::new();
    let mut own: std::collections::HashSet<[u8; 32]> = own_checkpoints_in_store(ctx, node, &keys).into_iter().map(|c| c.prev_hash).chain(sealed.map(|(_, hash)| hash)).collect();
    let mut newest_own = None;
    let mut kept: Vec<SignedAuditRecord> = Vec::with_capacity(records.len());
    for r in records.into_iter().rev() {
        let hash = r.record.content_hash();
        match keys.of_record(&r) {
            Some(s) if s.state == super::audit_history::AuditKeyState::Current || own.contains(&hash) => {
                own.insert(r.record.prev_hash);
                newest_own = newest_own.or(Some((r.record.seq, hash)));
                kept.push(r);
            }
            Some(s) => doubtful.push((r.record.seq, if s.state == super::audit_history::AuditKeyState::Stolen { super::audit_history::AuditDoubt::KeyStolen } else { super::audit_history::AuditDoubt::NotLinked })),
            // No key of the node signed it: the walk below says so.
            None => kept.push(r),
        }
    }
    kept.reverse();
    let records = kept;
    // The head journal (`[persistence]` only): what this node offered to the sink, whatever the store kept. `start()`
    // refuses an unreadable journal before this runs, so an error here is read as no journal.
    // What it wrote down of its log at the last look is known in the same way.
    let offered = journaled_head(ctx).ok().flatten();
    let journaled = offered.into_iter().chain(sealed).max_by_key(|(seq, _)| *seq);
    let (anchor_seq, anchor_prev) = match own_anchor(ctx, node, &keys, &records) {
        Some(a) => a,
        // No record and no checkpoint — but the journal holds a head, or genesis's slot is held (#995: a seal
        // superseded at seq 0 was still offered to the sink), so there is a head to move past.
        None if journaled.is_some() || slot(ctx, node, 0) != Slot::Free => (0, [0u8; 32]),
        None => return None,
    };
    let journaled_seq = journaled.map(|(j, _)| j);
    let signers = keys.ed25519();
    let seg = walk(records.iter(), node, &|i| records[i].verify(&signers), anchor_seq, anchor_prev, &|q| crossable(ctx, node, journaled_seq, q));
    // The head is the last verified record (or the anchor) — or the journal's, when it is at or past it: a record the
    // node offered to the sink is never signed again at its seq, and the next links to it by hash.
    let (mut head_next, mut last_hash) = match seg.head {
        Some((seq, hash)) => (seq.saturating_add(1), hash),
        None => (anchor_seq, anchor_prev),
    };
    // Not below its newest record under the current key, though the records between are gone.
    if let Some((after, hash)) = newest_own.and_then(|(seq, hash)| Some((seq.checked_add(1)?, hash))).filter(|(after, _)| *after > head_next) {
        (head_next, last_hash) = (after, hash);
    }
    let mut journal_ahead = None;
    if let Some((j, hash)) = journaled
        && let Some(after) = j.checked_add(1)
        && after >= head_next
    {
        if after > head_next {
            journal_ahead = Some(j);
        }
        (head_next, last_hash) = (after, hash);
    }
    // The next seal takes the first free slot after the head. Only the contiguous run directly after it is passed,
    // never a far-away value. At the end of the sequence there is no free slot: the head stays, and the first seal
    // refuses (exhausted).
    let next_seq = first_free(ctx, head_next).map_or(head_next, |(free, _)| free);
    let newest_boundary = signed_checkpoints(&stored_checkpoints(ctx, node), &keys).last().map_or(0, |cp| cp.checkpoint_seq);
    let held = held_slots(ctx, node, anchor_seq.max(newest_boundary));
    let mut held_runs = Vec::new();
    let mut runs_overflow = runs_from_sorted(&held, &mut held_runs);
    let mut unverified: Vec<u64> = seg.unverified.iter().copied().chain(doubtful.iter().map(|(seq, _)| *seq)).collect();
    unverified.sort_unstable();
    let first_error = seg.first_error.or_else(|| doubtful.last().map(|&(seq, why)| AuditVerifyError::Unattested { seq, why }));
    let unverified_range = unverified.first().zip(unverified.last()).map(|(a, b)| (*a, *b));
    let mut unverified_runs: Vec<(u64, u64)> = Vec::new();
    runs_overflow += runs_from_sorted(&unverified, &mut unverified_runs);
    Some(RecoveredHead {
        next_seq,
        last_hash,
        verified: seg.linked.len(),
        unverified: first_error,
        unverified_range,
        unverified_count: unverified.len() as u64,
        malformed,
        unverified_runs,
        held_runs,
        held_count: held.len() as u64,
        runs_overflow,
        linked_across_gap: seg.linked_across_gap.len(),
        journal_ahead,
        journaled_high: journaled_seq,
        offered_high: offered.map(|(seq, _)| seq),
    })
}

/// Install the recovered head as the chain's in-memory state (lock #8, a leaf, held alone) and say
/// what was recovered. Called once by `start()`, after the identity is loaded and persisted state
/// replayed, before anything can seal.
pub(crate) fn restore_chain_head(ctx: &TaskCtx) {
    let Some(head) = recover_chain_head(ctx) else { return };
    {
        let mut guard = ctx.audit_chain.lock().unwrap_or_else(|e| e.into_inner());
        guard.next_seq = head.next_seq;
        guard.last_hash = head.last_hash;
        guard.unverified = head.unverified_range;
        guard.unverified_count = head.unverified_count;
        guard.malformed = head.malformed;
        guard.unverified_runs = head.unverified_runs.clone();
        guard.held_runs = head.held_runs.clone();
        guard.held_count = head.held_count;
        guard.runs_overflow = head.runs_overflow;
        guard.journaled_high = head.journaled_high;
        guard.linked_across_gap = head.linked_across_gap as u64;
    }
    // Sealed while the journal was down, or still queued when the node stopped: the chain has them, and no sink was offered them.
    if let Some(from) = head.offered_high.map(|j| j.saturating_add(1)).filter(|from| *from < head.next_seq && ctx.audit_sink.get().is_some()) {
        tracing::warn!(node = %ctx.node_id, from, to = head.next_seq - 1,
            "audit export: this node's chain goes past its head journal, so the records from `from` to `to` were not offered to the sink: \
             re-export them from sys/audit/");
    }
    if let Some(j) = head.journal_ahead {
        tracing::warn!(node = %ctx.node_id, journaled = j, next_seq = head.next_seq,
            "audit: this node's journals are ahead of its stream — it sealed records that the store does not \
             hold (a write lost at a crash, or records deleted or never applied); sealing resumes past the last it wrote down and \
             links to that, so no seq is signed again");
    }
    if head.held_count > 0 {
        tracing::error!(node = %ctx.node_id, slots = head.held_count, runs = head.held_runs.len(), first = ?head.held_runs.first(),
            next_seq = head.next_seq, linked_across_gap = head.linked_across_gap,
            "audit: slots of this node's stream are held by values that are not its records, or by tombstones; it may have \
             signed and offered a record at each (a seal superseded by a planted value is still mirrored), so no seal takes \
             one and sealing resumes past those after the head (counted in audit_held_slots; docs/operations/audit.md §6)");
    }
    if head.malformed > 0 {
        tracing::error!(node = %ctx.node_id, keys = head.malformed,
            "audit: keys under this node's audit stream are not records of it (not `{{seq:016x}}`, or naming another seq or node); ignored, never read into the chain");
    }
    match (&head.unverified, head.unverified_range) {
        (Some(e), Some((first, last))) => tracing::error!(
            node = %ctx.node_id, next_seq = head.next_seq, verified = head.verified, unverified = head.unverified_count, error = ?e,
            "audit: {} of this node's persisted records (seqs {first}..={last}) do not verify under its keys ({e:?}); they are kept \
             untouched and reported unverified, and sealing resumes at seq {}, skipping any slot they occupy — nothing is \
             sealed over. A node upgraded after a rotation on a version before row Q reads its pre-upgrade records this way \
             until its history is re-anchored; otherwise treat as an incident (docs/operations/audit.md §6)", head.unverified_count, head.next_seq
        ),
        _ => tracing::info!(
            next_seq = head.next_seq, verified = head.verified,
            "audit: chain head recovered from the persisted stream; sealing resumes at seq {}", head.next_seq
        ),
    }
}

/// The target of the record by which a node says at its start what it cut off the end of one of its journals: followed by the journal's name.
pub const JOURNAL_CUT_TARGET: &str = "journal/cut/";

/// The target of the record by which a node says that it set the KV's files aside at its start (`persistence.on_unreadable = "quarantine"`), and went on with what it
/// could read and what its peers have.
pub const KV_SET_ASIDE_TARGET: &str = "kv/set-aside";

/// **Say in the audit what this start cut off the end of the node's journals**: a write that a crash left unfinished. None of it was acknowledged,
/// unless the disk has since lost acknowledged records at the very end of a file, which looks the same; so it is told, one
/// [`Admin`](AuditAction::Admin) record for each journal, and not only logged. `others`: the journals of the audit itself. `kv`: what was done to the KV's files, as a target and its
/// detail.
pub(crate) fn tell_what_was_cut(ctx: &TaskCtx, others: Vec<std::sync::Arc<super::journal::Journal>>, kv: Option<(String, serde_json::Value)>) {
    let mut journals = others;
    journals.extend([ctx.identity_ledger.journal(), ctx.client_certs.journal()].into_iter().flatten());
    #[cfg(all(feature = "gateway", feature = "tls"))]
    journals.extend([ctx.grant_uses.journal(), ctx.grant_decisions_spent.journal(), ctx.call_issuer.journal.journal()].into_iter().flatten());
    let evidence = ctx.evidence_journal.get().and_then(|j| j.untold_cut());
    if let Some((target, detail)) = kv
        && let Err(e) = seal_and_write(ctx, AuditAction::Admin, "mycelium", target.clone(), AuditOutcome::Error, Some(detail.to_string()))
    {
        tracing::warn!(target, %detail, error = %e, "what this start did to the KV's files is not in the audit log");
    }
    for (journal, cut) in journals.iter().filter_map(|j| j.untold_cut()).chain(evidence) {
        let detail = serde_json::json!({ "records_kept": cut.records, "at_byte": cut.at, "bytes_cut": cut.bytes }).to_string();
        if let Err(e) = seal_and_write(ctx, AuditAction::Admin, "mycelium", format!("{JOURNAL_CUT_TARGET}{journal}"), AuditOutcome::Error, Some(detail)) {
            tracing::warn!(journal, at = cut.at, bytes = cut.bytes, error = %e, "what this start cut off a journal is not in the audit log");
        }
    }
}

/// The head journal was there at this start and held no entry (#1088): its first append failed, or nothing was sealed while a sink
/// was attached. Name what the chain holds: no sink is known to have been offered any of it.
pub(crate) fn name_the_never_journaled(ctx: &TaskCtx) {
    let next_seq = ctx.audit_chain.lock().unwrap_or_else(|e| e.into_inner()).next_seq;
    if let Some(from) = read_stream(ctx, &ctx.node_id).first().map(|r| r.record.seq).filter(|from| *from < next_seq) {
        tracing::warn!(node = %ctx.node_id, from, to = next_seq - 1,
            "audit export: this node's head journal holds no record, so none of the records from `from` to `to` is known to have been \
             offered to the sink: re-export them from sys/audit/");
    }
}

/// Distinct node ids with an audit stream in the local KV view, sorted by their
/// string form for deterministic output.
pub(crate) fn stream_nodes(ctx: &TaskCtx) -> Vec<NodeId> {
    let mut seen = std::collections::HashSet::new();
    for (key, _) in crate::store::scan_kv_prefix(&ctx.kv_state, AUDIT_PREFIX) {
        if let Some(rest) = key.strip_prefix(AUDIT_PREFIX)
            && let Some(node_seg) = rest.split('/').next()
            && let Ok(node) = node_seg.parse::<NodeId>()
        {
            seen.insert(node);
        }
    }
    let mut out: Vec<NodeId> = seen.into_iter().collect();
    out.sort_by_key(|n| n.to_string());
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_dalek::SigningKey;

    fn key(seed: u8) -> SigningKey { SigningKey::from_bytes(&[seed; 32]) }
    fn fleet() -> FleetId { FleetId::from_bytes([3; 32]).unwrap() }
    fn signers(keys: &[&SigningKey]) -> AuditSigners {
        AuditSigners::new(fleet(), keys.iter().map(|k| PublicKey::from_bytes(sig::Suite::Ed25519, &k.verifying_key().to_bytes()).unwrap()))
    }
    fn node() -> NodeId { NodeId::new("127.0.0.1", 7100).unwrap() }

    /// Build a signed chain of `n` records for `owner`, sealed with `sk`.
    fn build_chain(owner: &NodeId, sk: &SigningKey, n: u64) -> Vec<SignedAuditRecord> {
        let mut out = Vec::new();
        let mut prev = [0u8; 32];
        for seq in 0..n {
            let rec = AuditRecord {
                node_id: owner.clone(),
                seq,
                hlc: seq + 1,
                principal: format!("10.0.0.{seq}:9000"),
                action: AuditAction::Invoke,
                target: format!("skill/job-{seq}"),
                outcome: AuditOutcome::Success,
                detail: None,
                prev_hash: prev,
            };
            prev = rec.content_hash();
            out.push(SignedAuditRecord::sign(rec, fleet(), sk).unwrap());
        }
        out
    }

    #[test]
    fn chain_spanning_a_key_rotation_verifies_against_the_key_set() {
        // WS5 option B: records 0..2 signed by key A, records 2..4 by key B
        // (a mid-stream identity rotation), same node_id. The chain links are
        // continuous regardless of signing key.
        let (sk_a, sk_b) = (key(20), key(21));
        let (vk_a, both, turned) = (signers(&[&sk_a]), signers(&[&sk_a, &sk_b]), signers(&[&sk_b, &sk_a]));
        let owner = node();
        let mut out = Vec::new();
        let mut prev = [0u8; 32];
        for seq in 0..4u64 {
            let rec = AuditRecord {
                node_id: owner.clone(), seq, hlc: seq + 1,
                principal: "p".into(), action: AuditAction::Invoke,
                target: format!("job-{seq}"), outcome: AuditOutcome::Success,
                detail: None, prev_hash: prev,
            };
            prev = rec.content_hash();
            let sk = if seq < 2 { &sk_a } else { &sk_b };
            out.push(SignedAuditRecord::sign(rec, fleet(), sk).unwrap());
        }
        // Both keys in the set → whole chain verifies across the rotation.
        assert_eq!(verify_chain_keys(&out, &owner, &both, 0, [0u8; 32]), Ok(()));
        // Order of keys in the set doesn't matter.
        assert_eq!(verify_chain_keys(&out, &owner, &turned, 0, [0u8; 32]), Ok(()));
        // Only the old key → fails at the first record signed by the new key.
        assert_eq!(
            verify_chain_keys(&out, &owner, &vk_a, 0, [0u8; 32]),
            Err(AuditVerifyError::BadSignature { seq: 2 })
        );
        // A forged key not in the set is rejected at genesis.
        let forged = signers(&[&key(99)]);
        assert_eq!(
            verify_chain_keys(&out, &owner, &forged, 0, [0u8; 32]),
            Err(AuditVerifyError::BadSignature { seq: 0 })
        );
    }

    #[test]
    fn genesis_chain_verifies() {
        let sk = key(11);
        let vk = signers(&[&sk]);
        let chain = build_chain(&node(), &sk, 4);
        assert_eq!(verify_stream_from_genesis(&chain, &node(), &vk), Ok(()));
    }

    #[test]
    fn empty_chain_verifies() {
        let sk = key(11);
        let vk = signers(&[&sk]);
        assert_eq!(verify_stream_from_genesis(&[], &node(), &vk), Ok(()));
    }

    #[test]
    fn editing_a_field_breaks_the_signature() {
        let sk = key(12);
        let vk = signers(&[&sk]);
        let mut chain = build_chain(&node(), &sk, 3);
        // Tamper with record 1's target without re-signing.
        chain[1].record.target = "skill/EVIL".into();
        assert_eq!(
            verify_stream_from_genesis(&chain, &node(), &vk),
            Err(AuditVerifyError::BadSignature { seq: 1 })
        );
    }

    #[test]
    fn removing_a_record_breaks_the_chain() {
        let sk = key(13);
        let vk = signers(&[&sk]);
        let mut chain = build_chain(&node(), &sk, 4);
        // Drop the middle record (seq 2). Remaining records are individually
        // valid, but seq 3's prev_hash no longer matches seq 1's content hash,
        // and the sequence is no longer contiguous.
        chain.remove(2);
        assert_eq!(
            verify_stream_from_genesis(&chain, &node(), &vk),
            Err(AuditVerifyError::SequenceGap { expected: 2, found: 3 })
        );
    }

    #[test]
    fn reordering_records_is_detected() {
        let sk = key(14);
        let vk = signers(&[&sk]);
        let mut chain = build_chain(&node(), &sk, 3);
        chain.swap(0, 1);
        // First record now has seq 1, but genesis verification expects seq 0.
        assert_eq!(
            verify_stream_from_genesis(&chain, &node(), &vk),
            Err(AuditVerifyError::SequenceGap { expected: 0, found: 1 })
        );
    }

    #[test]
    fn wrong_key_fails_verification() {
        let sk = key(15);
        let other = signers(&[&key(99)]);
        let chain = build_chain(&node(), &sk, 2);
        assert_eq!(
            verify_stream_from_genesis(&chain, &node(), &other),
            Err(AuditVerifyError::BadSignature { seq: 0 })
        );
    }

    #[test]
    fn mid_stream_range_verifies_with_known_boundary() {
        let sk = key(16);
        let vk = signers(&[&sk]);
        let chain = build_chain(&node(), &sk, 5);
        // Verify the tail [2..] given the known boundary of record 2.
        let boundary_seq = chain[2].record.seq;
        let boundary_prev = chain[2].record.prev_hash;
        assert_eq!(
            verify_chain(&chain[2..], &node(), &vk, boundary_seq, boundary_prev),
            Ok(())
        );
        // A wrong boundary prev is caught.
        assert_eq!(
            verify_chain(&chain[2..], &node(), &vk, boundary_seq, [7u8; 32]),
            Err(AuditVerifyError::BrokenLink { seq: 2 })
        );
    }

    #[test]
    fn content_hash_is_stable_and_sensitive() {
        let rec = AuditRecord {
            node_id: node(), seq: 0, hlc: 1, principal: "p".into(),
            action: AuditAction::Read, target: "kv/secret".into(),
            outcome: AuditOutcome::Success, detail: None, prev_hash: [0u8; 32],
        };
        let h1 = rec.content_hash();
        assert_eq!(h1, rec.content_hash(), "stable across calls");
        let mut edited = rec.clone();
        edited.target = "kv/other".into();
        assert_ne!(h1, edited.content_hash(), "sensitive to field edits");
    }

    #[test]
    fn encode_decode_roundtrip() {
        let sk = key(17);
        let chain = build_chain(&node(), &sk, 1);
        let bytes = chain[0].encode();
        let back = SignedAuditRecord::decode(&bytes).expect("decode");
        assert_eq!(back, chain[0]);
    }

    #[test]
    fn audit_key_is_lexicographically_ordered() {
        let n = node();
        assert!(audit_key(&n, 1) < audit_key(&n, 2));
        assert!(audit_key(&n, 9) < audit_key(&n, 10), "zero-padded hex sorts numerically");
        assert!(audit_key(&n, 1).starts_with(&audit_stream_prefix(&n)));
    }
}
