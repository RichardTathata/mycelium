//! **The split-decision detector** (#1133 step 1): a node that holds two live decided values for one
//! `consensus/life/` slot counts it, raises a tripwire and keeps both records with how each arrived. Detection,
//! never prevention: nothing here refuses, tombstones, rewrites or reorders anything; Layer I is untouched (the
//! inbound door is the core's existing observer seam, whose prefixes the agent names).
//!
//! **Where it looks.** A decision record enters a node's store through six doors, and every reader takes only the
//! top record (`consensus_life::read_slot`), so the check sits at the doors, not in a reader:
//! - E1, this node's own commit (`ConsensusEngine::commit_decision`) — [`Door::Proposed`];
//! - E2, a verified COMMIT the learner writes (the `CommitTerm` arm of the listener) — [`Door::Committed`], which keeps
//!   the COMMIT's signed bytes;
//! - E3–E5, a signed gossip frame, an anti-entropy entry and an unsigned `Data` frame, through the
//!   `InboundObserver` ([`on_inbound`](SplitDetector::on_inbound)) — [`Door::SignedCopy`], [`Door::AntiEntropy`],
//!   [`Door::Unsigned`];
//! - E6, a local write or a WAL replay, which no door sees: the record collector judges each slot it collects
//!   **before** it tombstones the lower records ([`judge_slot`](SplitDetector::judge_slot)) — best effort, since a
//!   peer's collector can tombstone the lower record here first.
//!
//! **What it finds** (the pure predicate is `consensus_life::split_against`):
//! - [`SplitKind::AboveLive`]: a record of another value above a lower one that no release marker ends and that was
//!   **live** when the higher one first arrived here — permanent, or a lease whose expiry is beyond this node's arrival
//!   time plus `max_clock_drift_ms`. **Pending** for a grace (the anti-entropy resync window plus the drift bound,
//!   never less than one collector interval) so a release marker still in flight resolves it; confirmed only if it is
//!   still unresolved after it.
//! - [`SplitKind::SameBallot`]: one ballot key, two decisions — the store's record differs from the first copy this node
//!   held of that key, or from a COMMIT or this node's own commit at that ballot.
//! - [`SplitKind::AgainstOwnAcceptance`]: a record at a ballot this node's acceptor accepted another envelope at.
//! - [`SplitKind::OutsideSafetyProfile`]: either of the last two on a slot this node does not know to be an electorate's.
//!   Outside an electorate the quorum is a majority of whatever roster the proposer saw, ballots are `max + 1` counters,
//!   and two halves of a partition (or two views of a changing roster) can each decide at one ballot with no member
//!   lying. Confirmed at once, and never read as a lie.
//! - [`SplitKind::SameValueOtherIdentity`]: the same value above a live lower record under another proposer or lineage —
//!   not a split, counted on its own (`consensus_same_value_other_identity`, never on the split counter or metric):
//!   harmless for exclusivity, but the lower holder's release cannot end it. Pending like `AboveLive`.
//!
//! **Undeterminable, not silent and never confirmed** ([`EvidenceState::Undeterminable`], counted once per row on
//! `consensus_split_undeterminable`): a lower **lease** whose expiry lies within the drift bound of the higher record's
//! arrival here (`t − d ≤ expiry ≤ t + d`: it may have lapsed on the writer's clock, so an honest handoff and a plant
//! look alike — with the default 300 s bound this is every plant over a leadership lease or a short lock, and every
//! honest failover after a holder died without releasing); a lower lease whose expiry plus the drift bound passed with
//! no marker seen (its marker may have been collected before it got here); a lower record at a ballot this node's own
//! collector already collected for the slot (a replay); and an acceptance known only by a digest that matches neither
//! form of the record. A lease lapsed by more than the bound at arrival (`t − d > expiry`) is no split at all.
//!
//! **Honest operation never confirms it**: a renewal and an adoption (#1116) keep the identity; a re-carry or a legacy
//! wrap keeps the value; a release resolves through its marker; an honest successor decides only once its own clock is
//! past the lower lease, so on this node's clock (at most `d` behind) the lease is never live. Known two-value states
//! that are bugs trip where this node holds both records (two merged defaults, a 2.32.0 member, CR30's carry gap with
//! the switch off). A carry conflict whose other value was only *accepted* in the predecessor, never recorded (the
//! forced drop racing a retirement), leaves no second record, and only `commit_conflicts` counts it.
//!
//! **What the evidence names, and what it does not.** A record's arrival names the door, never its author: a learner
//! re-gossips the committer's record under its own signature, so a [`Door::SignedCopy`] names the first node seen to
//! hold or copy it. Only a [`CommitProof`] names an author, and it proves that its signer committed `(slot, ballot,
//! envelope)` once — not a lie, and it can be replayed. An anti-entropy entry names no writer at all, and the door is
//! inferred (`nonce == 0` and the sender this node's own hash), so an unsigned `Data` frame shaped that way reads as
//! anti-entropy. Step 2 (attribution) must not attribute from a copier.
//!
//! **State and bounds.** All `papaya`, no lock (no lock-order row); every insert is a `compute` with a pure closure,
//! and every counter moves on the compute's own `Inserted`/`Updated` outcome. Keys are 16-byte digests, and a slot whose
//! name is over [`MAX_SLOT_BYTES`] is not judged (counted), so no bound depends on key length:
//! - evidence: at most [`MAX_EVIDENCE`] rows of about 10 KiB (three slot names, two value-stripped envelopes, at most
//!   [`MAX_COMMIT_BYTES`] of COMMIT); a settled row — resolved, undeterminable or confirmed (its count stands) — is
//!   pruned once its lower record is gone and a grace has passed (a same-ballot row, whose key still holds the record,
//!   stays until the bound);
//! - first arrivals: at most [`MAX_ARRIVALS`] of about 128 B, each pruned once it is older than the grace plus the drift
//!   bound — so same-key overwrite detection (risk R3) and the arrival time `t` cover that window after a record's first
//!   arrival, and an arrival not kept because the map is full is counted;
//! - lease markers seen: at most [`MAX_MARKERS`] of about 96 B, pruned once no pending row can need them;
//! - the last signed COMMIT per slot: at most [`MAX_COMMITS`] of about 8 KiB, pruned past the grace plus drift and, when
//!   full, the oldest evicted (counted apart);
//! - collected watermarks (the highest ballot this node's collector tombstoned per slot): at most [`MAX_COLLECTED`] of
//!   about 64 B, never aged.
//!
//! Worst case about 4096 × 10 KiB + 1024 × 8 KiB + 65 536 × (128 + 96 + 64) B ≈ 66 MiB. Past a bound the detection is
//! incomplete and `consensus_split_evidence_dropped` counts it, by bound. The inline cost per arriving copy is an O(1) check of
//! the slot's key count and, for a slot of at most [`MAX_INLINE_SLOT_KEYS`] keys, its scope scan, then decoding and
//! judging at most [`MAX_SCAN_RECORDS`] records. For a larger slot only that scan is left to the collector's pass; the
//! arrival, the overwrite check and the acceptance check stay inline (round 1 of #1138: scanning on every copy made a
//! 3000-record slot take about 28 s to cross one connection, against 1.7 s without the detector). In memory only: a restart re-detects through the collector while both records survive.

use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::Arc;

use bytes::Bytes;

use super::TaskCtx;
use crate::consensus_life::{self as life, Envelope, LifeKey, Liveness, PairVerdict};
use crate::node_id::NodeId;

/// Bound on evidence rows.
pub(crate) const MAX_EVIDENCE: usize = 4096;
/// Bound on remembered first arrivals (one digest per record key).
pub(crate) const MAX_ARRIVALS: usize = 65_536;
/// Bound on remembered lease markers.
pub(crate) const MAX_MARKERS: usize = 65_536;
/// Bound on the slots whose last signed COMMIT is held.
pub(crate) const MAX_COMMITS: usize = 1024;
/// Bound on the slots whose collected watermark is held.
pub(crate) const MAX_COLLECTED: usize = 65_536;
/// The largest signed COMMIT kept; a larger one is kept as its signer alone.
pub(crate) const MAX_COMMIT_BYTES: usize = 8 * 1024;
/// The records of one slot decoded and judged against an arrival: the highest this many (review risk R6).
pub(crate) const MAX_SCAN_RECORDS: usize = 64;
/// The longest slot name judged; a longer one is counted and left alone, so every bound is in bytes.
pub(crate) const MAX_SLOT_BYTES: usize = 256;
/// The most keys a slot may hold for its other records to be scanned on an inline door (the connection reader, the
/// listener, the proposer). Over it, only that scan is left to the collector's pass, once per tick, counted
/// ([`Bound::Deferred`]); the arrival, the same-key overwrite check and the acceptance check still run inline. Honest
/// slots do get there: a lock cycled about once a second holds a lease marker per release until each is collected (its
/// expiry plus the drift bound), so it can hold more than this many. That is fine: the pair it would judge is still
/// judged, by the collector, which visits such a slot because it always has lower records to collect.
pub(crate) const MAX_INLINE_SLOT_KEYS: usize = 256;

/// What a split is (see the module doc).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum SplitKind {
    AboveLive = 0,
    SameBallot = 1,
    AgainstOwnAcceptance = 2,
    OutsideSafetyProfile = 3,
    SameValueOtherIdentity = 4,
}

impl SplitKind {
    /// The kinds counted on `consensus_split_decisions`, in their `/stats` order.
    #[cfg_attr(not(any(feature = "gateway", feature = "metrics")), allow(dead_code))] // read by `/stats` and the gauges
    pub(crate) const SPLITS: [SplitKind; 4] =
        [SplitKind::AboveLive, SplitKind::SameBallot, SplitKind::AgainstOwnAcceptance, SplitKind::OutsideSafetyProfile];

    /// The name on `/stats` (`consensus_split_decisions_by_kind`) and the gauge's `kind` label.
    pub(crate) fn name(self) -> &'static str {
        match self {
            SplitKind::AboveLive => "above_live",
            SplitKind::SameBallot => "same_ballot",
            SplitKind::AgainstOwnAcceptance => "against_own_acceptance",
            SplitKind::OutsideSafetyProfile => "outside_safety_profile",
            SplitKind::SameValueOtherIdentity => "same_value_other_identity",
        }
    }

    fn is_split(self) -> bool { self != SplitKind::SameValueOtherIdentity }

    /// Whether a release marker can still make the pair honest — the kinds that wait out the grace.
    fn waits_for_marker(self) -> bool { matches!(self, SplitKind::AboveLive | SplitKind::SameValueOtherIdentity) }

    /// What the evidence says about the cause — never who lied.
    fn cause(self) -> &'static str {
        match self {
            SplitKind::AboveLive => "two live decisions: a forged or replayed record, a bug (two merged defaults, a 2.32.0 \
                member, a carry gap), a partition outside the safety profile, or this node's clock lagging past \
                max_clock_drift_ms; not attributed",
            SplitKind::SameBallot => "one ballot of an electorate slot, two decisions: a bug or a lie; not attributed",
            SplitKind::AgainstOwnAcceptance => "a record at a ballot this acceptor accepted another envelope at, on an \
                electorate slot: a bug or a lie; not attributed",
            SplitKind::OutsideSafetyProfile => "one ballot, two decisions, on a slot this node does not know to be an \
                electorate's: a partition or a membership-view split can do this with no member lying; not attributable",
            SplitKind::SameValueOtherIdentity => "the same value under another proposer or lineage above a live record: \
                not a split of the value; the lower holder's release cannot end it",
        }
    }
}

/// How a record reached this node — the door, never the author (see the module doc).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Door {
    /// This node committed it (E1).
    Proposed,
    /// A COMMIT this node's listener verified and wrote (E2). `signer` is the verified signer under `[tls]`, `None`
    /// without it (the claimed sender is then all there is). The signed bytes are in the evidence's [`CommitProof`].
    Committed { signer: Option<NodeId>, claimed_sender: u64 },
    /// A signed gossip frame (E3): `copier` signed **this copy** — the first node seen to hold or copy the record, not
    /// its author (every learner re-gossips the committer's record under its own key).
    SignedCopy { copier: u64 },
    /// An anti-entropy entry (E4): no writer. Inferred from `nonce == 0` and the sender this node's own hash.
    AntiEntropy,
    /// An unsigned `Data` frame (E5, a node without `[tls]`): the sender it claims.
    Unsigned { claimed_sender: u64 },
    /// Held with no arrival seen: a local write or a WAL replay (E6), or an arrival not (or no longer) remembered.
    Restored,
}

/// This node's first sight of a record key.
#[derive(Clone, Debug)]
pub(crate) struct Arrival {
    /// The first copy's [`decision_digest`](Envelope::decision_digest).
    pub(crate) digest:     [u8; 32],
    /// This node's wall clock when it first held it.
    pub(crate) at_wall_ms: u64,
    pub(crate) door:       Door,
}

/// A verified COMMIT, kept verbatim. **What it proves:** that its signer committed `(slot, ballot, envelope)` once —
/// not that it lied (a genuine COMMIT can be replayed). Transferable only when `verified`.
#[derive(Clone, Debug)]
#[cfg_attr(not(test), allow(dead_code))] // read by the tests; the evidence route is #1133's PR 3
pub(crate) struct CommitProof {
    pub(crate) ballot:     u64,
    pub(crate) signer:     Option<NodeId>,
    /// The signal's payload as received (a `SignedConsensusMsg` under `[tls]`); `None` past [`MAX_COMMIT_BYTES`].
    pub(crate) signed:     Option<Bytes>,
    pub(crate) verified:   bool,
    /// When this node received it (what the map ages and evicts by).
    pub(crate) at_wall_ms: u64,
}

/// The quorum a slot's decisions were reached under, as far as this node can tell.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum QuorumBasis {
    /// An electorate's slot: its genesis, retirement, carry or drop slot, or one this node's acceptor tagged with an
    /// electorate group when a claim passed its gate. The safety profile; steps 2 and 3 may act only on these.
    Electorate,
    /// Anything else: an automatic majority of the roster the proposer saw, or a `quorum_size` this node cannot see.
    NotElectorate,
}

/// How a pending row ended without confirming or turning undeterminable.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Resolution {
    /// A release marker for the lower record's identity arrived.
    Marker,
    /// The lower **lease**'s marker key arrived as a tombstone: a lease marker existed and was collected. Never for a
    /// permanent record, whose marker is never collected — any member can tombstone a key that never held a marker.
    MarkerCollected,
}

/// Why a row could not be judged (see the module doc).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Undeterminable {
    /// The lower lease's expiry was within the drift bound of the higher record's arrival here.
    LapseWindow,
    /// The lower lease's expiry plus the drift bound passed with no marker seen.
    MarkerCollectable,
    /// The lower record's ballot is at or below one this node's own collector tombstoned for the slot: a replay.
    Resurrected,
    /// This acceptor's acceptance at the ballot is known only by a digest that matches neither form of the record.
    AcceptanceDigest,
}

/// A row's state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum EvidenceState {
    Pending,
    /// Counted. `resolved_late` is set if the lower record's marker arrives afterwards (a partition longer than the
    /// grace, review risk R1): the count stands, the evidence says so.
    Confirmed { resolved_late: Option<Resolution> },
    Resolved { how: Resolution, at_wall_ms: u64 },
    /// Counted on `consensus_split_undeterminable`, once.
    Undeterminable { why: Undeterminable, at_wall_ms: u64 },
}

/// One split, as this node holds it: both records (value stripped), their ballots and arrivals.
#[derive(Clone, Debug)]
#[cfg_attr(not(test), allow(dead_code))] // read by the tests; the evidence route is #1133's PR 3
pub(crate) struct SplitEvidence {
    pub(crate) slot:         Arc<str>,
    pub(crate) kind:         SplitKind,
    pub(crate) lo_ballot:    u64,
    pub(crate) hi_ballot:    u64,
    /// The lower record — or, for a same-ballot split, the first copy or this acceptor's acceptance. `None` when only
    /// its digest is known (a same-key overwrite seen through the arrival map, or an acceptance known only by digest).
    pub(crate) lo:           Option<Envelope>,
    pub(crate) lo_digest:    [u8; 32],
    pub(crate) hi:           Envelope,
    pub(crate) lo_arrival:   Option<Arrival>,
    pub(crate) hi_arrival:   Option<Arrival>,
    /// The last verified COMMIT this node held for the slot, when its ballot is one of the two.
    pub(crate) commit:       Option<CommitProof>,
    pub(crate) basis:        QuorumBasis,
    /// The lower lease's expiry was within the drift bound of the higher record's arrival: the row can resolve on a
    /// marker or turn undeterminable, never confirm.
    pub(crate) lapse_window: bool,
    pub(crate) detected_wall_ms: u64,
    pub(crate) detected_at:  std::time::Instant,
    /// When a pending row confirms (or, in the lapse window, turns undeterminable) if nothing resolves it.
    pub(crate) confirm_after_wall_ms: u64,
    /// This node's `max_clock_drift_ms`, and its `kv_future_stamps` at detection: the clock assumption a lease verdict
    /// rests on, and a sign that it may be broken.
    pub(crate) drift_ms:     u64,
    pub(crate) future_stamps: u64,
    pub(crate) state:        EvidenceState,
    pub(crate) cause:        &'static str,
}

/// A lease marker seen (or its tombstone).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct MarkerSeen {
    identity:  Option<[u8; 32]>,
    expiry:    Option<u64>,
    collected: bool,
    seen_at:   u64,
}

/// Which bound left detection incomplete — `/stats` `consensus_split_evidence_dropped_by_bound`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Bound {
    /// An evidence row not kept: [`MAX_EVIDENCE`].
    Evidence = 0,
    /// A first arrival not kept ([`MAX_ARRIVALS`]): that record's same-key overwrite goes unseen and a later pair takes
    /// its arrival time as "now".
    Arrivals = 1,
    /// A lease marker not remembered: [`MAX_MARKERS`].
    Markers = 2,
    /// A collected watermark not kept ([`MAX_COLLECTED`]): a replay on that slot is not told from a first arrival.
    Collected = 3,
    /// A slot's records past [`MAX_SCAN_RECORDS`] not judged.
    Scan = 4,
    /// A slot whose name is over [`MAX_SLOT_BYTES`] not judged.
    SlotName = 5,
    /// A record of a slot over [`MAX_INLINE_SLOT_KEYS`] not judged where it arrived: left to the collector's pass.
    Deferred = 6,
}

impl Bound {
    /// Every bound, in its `/stats` order.
    #[cfg_attr(not(feature = "gateway"), allow(dead_code))] // read by the gateway's `/stats`
    pub(crate) const ALL: [Bound; 7] =
        [Bound::Evidence, Bound::Arrivals, Bound::Markers, Bound::Collected, Bound::Scan, Bound::SlotName, Bound::Deferred];
    /// Its name on `/stats`.
    #[cfg_attr(not(feature = "gateway"), allow(dead_code))] // read by the gateway's `/stats`
    pub(crate) fn name(self) -> &'static str {
        match self {
            Bound::Evidence => "evidence", Bound::Arrivals => "arrivals", Bound::Markers => "markers",
            Bound::Collected => "collected", Bound::Scan => "scan", Bound::SlotName => "slot_name",
            Bound::Deferred => "deferred",
        }
    }
}

type EvidenceKey = (Arc<str>, u64, u64, u8);
pub(super) type Digest16 = [u8; 16];

pub(super) fn digest16(s: &str) -> Digest16 {
    use sha2::{Digest, Sha256};
    let full: [u8; 32] = Sha256::digest(s.as_bytes()).into();
    let mut out = [0u8; 16];
    out.copy_from_slice(&full[..16]);
    out
}

/// The bounds, as numbers a test can lower (the defaults are the constants above).
struct Caps {
    evidence: AtomicUsize,
    arrivals: AtomicUsize,
    markers:  AtomicUsize,
    commits:  AtomicUsize,
    collected: AtomicUsize,
}

impl Default for Caps {
    fn default() -> Self {
        Caps {
            evidence: AtomicUsize::new(MAX_EVIDENCE), arrivals: AtomicUsize::new(MAX_ARRIVALS),
            markers: AtomicUsize::new(MAX_MARKERS), commits: AtomicUsize::new(MAX_COMMITS),
            collected: AtomicUsize::new(MAX_COLLECTED),
        }
    }
}

/// The detector's state, on `TaskCtx::split_decisions`.
#[derive(Default)]
pub(crate) struct SplitDetector {
    evidence:       papaya::HashMap<EvidenceKey, SplitEvidence>,
    arrivals:       papaya::HashMap<Digest16, Arrival>,
    markers:        papaya::HashMap<Digest16, MarkerSeen>,
    commits:        papaya::HashMap<Digest16, CommitProof>,
    /// Per slot, the highest record ballot this node's own collector tombstoned. Only this node's own collections count:
    /// a peer's tombstone could otherwise raise it and hide a later split.
    collected:      papaya::HashMap<Digest16, u64>,
    confirmed:      [AtomicU64; 4],
    same_value:     AtomicU64,
    undeterminable: AtomicU64,
    dropped:        [AtomicU64; 7],
    commits_evicted: AtomicU64,
    caps:           Caps,
    /// How many times the gauges were published (tests).
    #[cfg(test)]
    published:      AtomicU64,
}

/// The grace a pending row waits: the anti-entropy resync window (`health_check_interval_secs ×
/// peer_eviction_intervals`) plus `max_clock_drift_ms`, never less than one collector interval.
pub(crate) fn grace_ms(config: &crate::GossipConfig) -> u64 {
    config.health_check_interval_secs.saturating_mul(config.peer_eviction_intervals).saturating_mul(1000)
        .saturating_add(config.max_clock_drift_ms)
        .max(crate::consensus::ACCEPTOR_COLLECT_INTERVAL_MS)
}

/// The slot's [`QuorumBasis`].
fn basis(ctx: &TaskCtx, slot: &str) -> QuorumBasis {
    use crate::agent::electorate::{parse_carried_slot, parse_drop_slot, parse_genesis_slot, parse_retire_slot};
    let electorate_slot = parse_genesis_slot(slot).is_some() || parse_retire_slot(slot).is_some()
        || parse_carried_slot(slot).is_some() || parse_drop_slot(slot).is_some();
    if electorate_slot || ctx.consensus_accepted.pin().get(slot).is_some_and(|s| !s.groups.is_empty()) {
        QuorumBasis::Electorate
    } else {
        QuorumBasis::NotElectorate
    }
}

/// Whether this node's acceptance `accepted` at a record's own ballot is another envelope than the record's:
/// `Some(true)` another, `Some(false)` the same, `None` undeterminable — a legacy value or a digest that matches
/// neither form of the record (a restarted acceptor's digest of the same identity encoded differently reads so).
fn acceptance_differs(ctx: &TaskCtx, slot: &str, accepted: &crate::consensus::Accepted, record: &Envelope) -> Option<bool> {
    use crate::consensus::{value_digest, Accepted};
    match accepted {
        Accepted::Envelope(bytes) => Envelope::decode(bytes).map(|a| !a.same_decision(record)),
        Accepted::Full(raw) => (value_digest(raw) == record.value_digest).then_some(false),
        Accepted::DigestOnly(d) => {
            let value = record.value.clone().or_else(|| life::held_value(&ctx.kv_state, slot, &record.value_digest));
            let inline = Envelope { value, ..record.clone() };
            (*d == record.value_digest || *d == value_digest(&inline.encode())).then_some(false)
        }
    }
}

/// The lower side of a raised row.
struct Lo<'a> {
    ballot:  u64,
    env:     Option<&'a Envelope>,
    digest:  [u8; 32],
    arrival: Option<Arrival>,
}

/// The higher side of a raised row.
struct Hi<'a> {
    ballot:  u64,
    env:     &'a Envelope,
    arrival: Option<Arrival>,
}

/// What a raised row starts as.
#[derive(Clone, Copy)]
enum Start {
    /// The kind's own rule: pending if it waits for a marker, confirmed if not.
    Judged,
    /// Pending, and never confirmed: the lower lease's expiry was within the drift bound of the arrival.
    Window,
    /// Undeterminable at once.
    Undeterminable(Undeterminable),
}

impl SplitDetector {
    fn drop_at(&self, bound: Bound) { self.dropped[bound as usize].fetch_add(1, Ordering::Relaxed); }

    fn slot_ok(&self, slot: &str) -> bool {
        if slot.len() > MAX_SLOT_BYTES { self.drop_at(Bound::SlotName); return false; }
        true
    }

    // ── Doors ────────────────────────────────────────────────────────────────────────────────────

    /// The inbound door (E3–E5), called by the `InboundObserver` for every update under `consensus/life/`, after the
    /// apply. Judges **what the store now holds**: an update LWW refused (a stale copy losing to a held tombstone, an
    /// older copy losing to a newer one) is nothing.
    pub(crate) fn on_inbound(&self, ctx: &TaskCtx, update: &crate::framing::GossipUpdate) {
        let Some(parsed) = life::parse_life_key(&update.key) else { return };
        let held = ctx.kv_state.store.pin().get(update.key.as_ref()).map(|e| e.data.clone());
        match parsed {
            LifeKey::Record { slot, ballot } => {
                if update.is_tombstone {
                    // A collected record (N7): nothing to judge; its first arrival is forgotten. A peer's tombstone does
                    // not raise this node's collected watermark (it could hide a later split).
                    if matches!(held, Some(None)) { self.arrivals.pin().remove(&digest16(&update.key)); }
                    return;
                }
                if held.flatten().as_ref() != Some(&update.value) { return; }
                let wall = mycelium_core::sim_seam::wall_now_ms();
                self.note_record(ctx, &slot, ballot, inbound_door(ctx, update), wall);
            }
            LifeKey::Marker { .. } => {
                let wall = mycelium_core::sim_seam::wall_now_ms();
                if update.is_tombstone {
                    if matches!(held, Some(None)) { self.note_marker(&update.key, None, None, true, wall); }
                } else if held.flatten().as_ref() == Some(&update.value)
                    && let Some((id, Some(exp))) = life::decode_marker(&update.value) {
                        // Lease markers only: a permanent marker is never collected, so the store keeps it.
                        self.note_marker(&update.key, Some(id), Some(exp), false, wall);
                    }
            }
            LifeKey::Other => {}
        }
    }

    /// A release marker this node wrote (W3): remembered like one that arrived, so a pending row resolves even after
    /// the marker is collected.
    pub(crate) fn note_local_marker(&self, key: &str, env: &Envelope) {
        if let Some(exp) = env.expires_at_ms() {
            self.note_marker(key, Some(env.identity()), Some(exp), false, mycelium_core::sim_seam::wall_now_ms());
        }
    }

    /// The last verified COMMIT for `slot` (E2), kept so a split detected at its ballot carries it. When the map is
    /// full the oldest entry is evicted (counted on `commits_evicted`), so a busy honest fleet never stops keeping them.
    pub(crate) fn note_commit(&self, slot: &str, ballot: u64, signer: Option<NodeId>, signed: Option<Bytes>, verified: bool, wall: u64) {
        if !self.slot_ok(slot) { return; }
        let key = digest16(slot);
        let map = self.commits.pin();
        if map.get(&key).is_none() && map.len() >= self.caps.commits.load(Ordering::Relaxed)
            && let Some((oldest, at)) = map.iter().map(|(k, c)| (*k, c.at_wall_ms)).min_by_key(|(_, at)| *at) {
                let evicted = matches!(
                    map.compute(oldest, |e| match e {
                        Some((_, c)) if c.at_wall_ms == at => papaya::Operation::Remove,
                        _ => papaya::Operation::<CommitProof, ()>::Abort(()),
                    }),
                    papaya::Compute::Removed(..),
                );
                if evicted { self.commits_evicted.fetch_add(1, Ordering::Relaxed); }
            }
        map.insert(key, CommitProof { ballot, signer, signed, verified, at_wall_ms: wall });
    }

    /// Before this node writes `incoming` at `ballot` (E1, E2): a record already held at that key that is another
    /// decision is a same-ballot split — both envelopes known.
    pub(crate) fn before_write(&self, ctx: &TaskCtx, slot: &str, ballot: u64, incoming: &Envelope, door: Door, wall: u64) {
        if !self.slot_ok(slot) { return; }
        let Some(prior) = life::held_record(&ctx.kv_state, slot, ballot) else { return };
        if prior.same_decision(incoming) { return; }
        let key = life::record_key(slot, ballot);
        let lo_arrival = self.arrivals.pin().get(&digest16(&key)).cloned();
        let hi_arrival = Arrival { digest: incoming.decision_digest(), at_wall_ms: wall, door };
        self.raise(ctx, slot, SplitKind::SameBallot, Start::Judged,
            Lo { ballot, env: Some(&prior), digest: prior.decision_digest(), arrival: lo_arrival },
            Hi { ballot, env: incoming, arrival: Some(hi_arrival) }, wall);
    }

    /// A record now held at `slot`/`ballot` (every door): its first arrival is remembered, and it is judged against
    /// the slot's other records and this node's own acceptance.
    pub(crate) fn note_record(&self, ctx: &TaskCtx, slot: &str, ballot: u64, door: Door, wall: u64) {
        if !self.slot_ok(slot) { return; }
        let Some(env) = life::held_record(&ctx.kv_state, slot, ballot) else { return };
        let key = life::record_key(slot, ballot);
        let (first, inserted) = self.arrive(&key, &env, door, wall);
        // A same-key overwrite: the store's record is not the first copy this node held of that key (risk R3).
        if !inserted && first.as_ref().is_some_and(|a| a.digest != env.decision_digest()) {
            let lo_digest = first.as_ref().map(|a| a.digest).unwrap_or_default();
            self.raise(ctx, slot, SplitKind::SameBallot, Start::Judged,
                Lo { ballot, env: None, digest: lo_digest, arrival: first.clone() }, Hi { ballot, env: &env, arrival: None }, wall);
        }
        // Against this node's own acceptance at the record's ballot (E7): O(1), always inline.
        self.judge_own_acceptance(ctx, slot, ballot, &env, first.clone(), wall);
        // Every caller is inline on a task that must not stall (a connection reader, the listener, the proposer). The
        // arrival, the overwrite check and the acceptance check above are O(1) and always run here; only the scan of the
        // slot's other records is left to the collector's pass, counted, for a slot over the key bound — a slot a member
        // grew, or an honest hot lock whose lease markers await collection (about one per release).
        if life::slot_key_count(&ctx.kv_state, slot) > MAX_INLINE_SLOT_KEYS {
            self.drop_at(Bound::Deferred);
            return;
        }
        let scan = life::slot_records(&ctx.kv_state, slot, MAX_SCAN_RECORDS);
        self.judge_with(ctx, slot, ballot, &env, first, &scan, wall);
    }

    /// The collector's pass over one slot (E6), before it tombstones anything: the top against every lower record —
    /// the one look restored state and local writes get. Best effort: a peer's collector can tombstone the lower record
    /// here before this node's collector reaches the slot.
    pub(crate) fn judge_slot(&self, ctx: &TaskCtx, slot: &str, wall: u64) {
        if !self.slot_ok(slot) { return; }
        let scan = life::slot_records(&ctx.kv_state, slot, MAX_SCAN_RECORDS);
        let Some((top, env)) = scan.records.first().cloned() else { return };
        let (first, _) = self.arrive(&life::record_key(slot, top), &env, Door::Restored, wall);
        self.judge_with(ctx, slot, top, &env, first, &scan, wall);
    }

    /// This node's collector tombstoned `key`: its first arrival is forgotten, and a record's ballot raises the slot's
    /// collected watermark, so a later replay of it is told from a first arrival.
    pub(crate) fn forget_record(&self, key: &str) {
        let Some(LifeKey::Record { slot, ballot }) = life::parse_life_key(key) else { return };
        self.arrivals.pin().remove(&digest16(key));
        if slot.len() > MAX_SLOT_BYTES { return; }
        let map = self.collected.pin();
        let sk = digest16(&slot);
        if map.get(&sk).is_none() && map.len() >= self.caps.collected.load(Ordering::Relaxed) {
            self.drop_at(Bound::Collected);
            return;
        }
        map.compute(sk, |e| match e {
            Some((_, b)) if *b >= ballot => papaya::Operation::Abort(()),
            _ => papaya::Operation::<u64, ()>::Insert(ballot),
        });
    }

    // ── Judgement ───────────────────────────────────────────────────────────────────────────────

    #[allow(clippy::too_many_arguments)]
    fn judge_with(
        &self, ctx: &TaskCtx, slot: &str, ballot: u64, env: &Envelope, arrival: Option<Arrival>,
        scan: &life::SlotRecords, wall: u64,
    ) {
        if scan.truncated > 0 { self.drop_at(Bound::Scan); }
        let drift = ctx.config.max_clock_drift_ms;
        let watermark = self.collected.pin().get(&digest16(slot)).copied();
        for (b, other) in &scan.records {
            if *b == ballot { continue; }
            let (other_arrival, _) = self.arrive(&life::record_key(slot, *b), other, Door::Restored, wall);
            let (lo, hi, lo_arr, hi_arr) = if *b < ballot {
                ((*b, other), (ballot, env), other_arrival, arrival.clone())
            } else {
                ((ballot, env), (*b, other), arrival.clone(), other_arrival)
            };
            let t_hi = hi_arr.as_ref().map_or(wall, |a| a.at_wall_ms);
            let released = self.released(slot, lo.1, &scan.marker_ids).is_some();
            let Some((verdict, liveness)) = life::split_against(lo, hi, released, t_hi, drift) else { continue };
            let kind = match verdict {
                PairVerdict::AboveLive => SplitKind::AboveLive,
                PairVerdict::SameValueOtherIdentity => SplitKind::SameValueOtherIdentity,
                PairVerdict::SameBallot => SplitKind::SameBallot,
            };
            // The same value under another identity is not a split: only a live pair of it is worth a row.
            if kind == SplitKind::SameValueOtherIdentity
                && (watermark.is_some_and(|w| lo.0 <= w) || lo.1.expires_at_ms().is_some_and(|exp| wall > exp.saturating_add(drift))) {
                continue;
            }
            let start = if watermark.is_some_and(|w| lo.0 <= w) {
                // A lower record at a ballot this node's own collector already tombstoned for the slot: a replay.
                Start::Undeterminable(Undeterminable::Resurrected)
            } else if lo.1.expires_at_ms().is_some_and(|exp| wall > exp.saturating_add(drift)) {
                // Past its expiry plus the bound already: its marker may have been collected before it got here.
                Start::Undeterminable(Undeterminable::MarkerCollectable)
            } else if liveness == Liveness::Window {
                Start::Window
            } else {
                Start::Judged
            };
            self.raise(ctx, slot, kind, start,
                Lo { ballot: lo.0, env: Some(lo.1), digest: lo.1.decision_digest(), arrival: lo_arr },
                Hi { ballot: hi.0, env: hi.1, arrival: hi_arr }, wall);
        }
        self.judge_own_acceptance(ctx, slot, ballot, env, arrival, wall);
    }

    /// E7: this node's own acceptance at the record's ballot against the record — a lookup, no scan. Each row is raised
    /// once (the evidence key), so running it from several doors counts nothing twice.
    fn judge_own_acceptance(&self, ctx: &TaskCtx, slot: &str, ballot: u64, env: &Envelope, arrival: Option<Arrival>, wall: u64) {
        let own = ctx.consensus_accepted.pin().get(slot).and_then(|s| s.accepted.clone());
        if let Some((b, accepted)) = own && b == ballot {
            let start = match acceptance_differs(ctx, slot, &accepted, env) {
                Some(false) => return,
                None => Start::Undeterminable(Undeterminable::AcceptanceDigest),
                Some(true) => Start::Judged,
            };
            let lo = match &accepted { crate::consensus::Accepted::Envelope(e) => Envelope::decode(e), _ => None };
            let lo_digest = lo.as_ref().map(Envelope::decision_digest).unwrap_or_else(|| accepted.digest());
            self.raise(ctx, slot, SplitKind::AgainstOwnAcceptance, start,
                Lo { ballot, env: lo.as_ref(), digest: lo_digest, arrival: None }, Hi { ballot, env, arrival }, wall);
        }
    }

    /// Whether a release marker ends `lo`: held in the store for its identity, remembered by identity, or — for a lease
    /// only — its key seen tombstoned (collected).
    fn released(&self, slot: &str, lo: &Envelope, held_ids: &[[u8; 32]]) -> Option<Resolution> {
        let id = lo.identity();
        if held_ids.contains(&id) { return Some(Resolution::Marker); }
        let key = life::marker_key(slot, lo.lineage, &lo.proposer);
        match self.markers.pin().get(&digest16(&key)) {
            Some(m) if m.identity == Some(id) => Some(Resolution::Marker),
            Some(m) if m.collected && lo.expires_at_ms().is_some() => Some(Resolution::MarkerCollected),
            _ => None,
        }
    }

    /// Records a new row. Same-ballot and own-acceptance splits outside an electorate become
    /// [`SplitKind::OutsideSafetyProfile`]; those two and that one confirm at once (no marker makes them honest), the
    /// others wait out the grace. Counted only on the compute's own `Inserted` outcome, so a pair is counted once
    /// however many copies of its records arrive.
    #[allow(clippy::too_many_arguments)]
    fn raise(&self, ctx: &TaskCtx, slot: &str, kind: SplitKind, start: Start, lo: Lo<'_>, hi: Hi<'_>, wall: u64) {
        let basis = basis(ctx, slot);
        let kind = match kind {
            SplitKind::SameBallot | SplitKind::AgainstOwnAcceptance if basis != QuorumBasis::Electorate =>
                SplitKind::OutsideSafetyProfile,
            k => k,
        };
        let slot: Arc<str> = Arc::from(slot);
        let key: EvidenceKey = (Arc::clone(&slot), lo.ballot, hi.ballot, kind as u8);
        let map = self.evidence.pin();
        if map.get(&key).is_some() { return; }
        if map.len() >= self.caps.evidence.load(Ordering::Relaxed) {
            self.drop_at(Bound::Evidence);
            return;
        }
        let commit = self.commits.pin().get(&digest16(&slot)).filter(|c| c.ballot == lo.ballot || c.ballot == hi.ballot).cloned();
        let state = match start {
            Start::Undeterminable(why) => EvidenceState::Undeterminable { why, at_wall_ms: wall },
            Start::Window => EvidenceState::Pending,
            Start::Judged if kind.waits_for_marker() => EvidenceState::Pending,
            Start::Judged => EvidenceState::Confirmed { resolved_late: None },
        };
        let row = SplitEvidence {
            slot: Arc::clone(&slot), kind, lo_ballot: lo.ballot, hi_ballot: hi.ballot,
            lo: lo.env.map(Envelope::without_value), lo_digest: lo.digest, hi: hi.env.without_value(),
            lo_arrival: lo.arrival, hi_arrival: hi.arrival, commit, basis,
            lapse_window: matches!(start, Start::Window),
            detected_wall_ms: wall, detected_at: mycelium_core::sim_seam::mono_instant(),
            confirm_after_wall_ms: wall.saturating_add(grace_ms(&ctx.config)),
            drift_ms: ctx.config.max_clock_drift_ms, future_stamps: ctx.transport_bounds.kv_future_stamps(),
            state, cause: kind.cause(),
        };
        let inserted = matches!(
            map.compute(key, |existing| match existing {
                None => papaya::Operation::Insert(row.clone()),
                Some(_) => papaya::Operation::<SplitEvidence, ()>::Abort(()),
            }),
            papaya::Compute::Inserted(..),
        );
        if !inserted { return; }
        match row.state {
            EvidenceState::Confirmed { .. } => self.on_confirm(ctx, &row),
            EvidenceState::Undeterminable { .. } => self.on_undeterminable(&row),
            _ => {}
        }
    }

    fn on_confirm(&self, ctx: &TaskCtx, row: &SplitEvidence) {
        if row.kind.is_split() {
            self.confirmed[row.kind as usize].fetch_add(1, Ordering::Relaxed);
        } else {
            self.same_value.fetch_add(1, Ordering::Relaxed);
        }
        self.publish_metrics();
        // Once per row, and rows are bounded: the warning is rate-limited by construction.
        tracing::warn!(
            slot = %row.slot, kind = row.kind.name(), lo_ballot = row.lo_ballot, hi_ballot = row.hi_ballot,
            lo_door = ?row.lo_arrival.as_ref().map(|a| &a.door), hi_door = ?row.hi_arrival.as_ref().map(|a| &a.door),
            basis = ?row.basis, cause = row.cause,
            "consensus: this node holds two live decisions for one slot — counted, nothing refused \
             (see SystemStats::consensus_split_decisions)",
        );
        if ctx.config.emergent_detectors_enabled {
            crate::agent::emergent::record_event(ctx, "split_decision", format!(
                "{} split on slot {} at ballots {} and {}", row.kind.name(), row.slot, row.lo_ballot, row.hi_ballot));
        }
    }

    fn on_undeterminable(&self, row: &SplitEvidence) {
        self.undeterminable.fetch_add(1, Ordering::Relaxed);
        self.publish_metrics();
        tracing::debug!(slot = %row.slot, kind = row.kind.name(), lo_ballot = row.lo_ballot, hi_ballot = row.hi_ballot,
            state = ?row.state, "consensus: two decisions for one slot this node cannot judge — counted, not confirmed");
    }

    /// Sets the gauges from the counters: `mycelium_consensus_split_decisions{kind}` for the four split kinds, and,
    /// apart, `mycelium_consensus_same_value_other_identity`, `mycelium_consensus_split_undeterminable` and
    /// `mycelium_consensus_split_decisions_pending`. Called when the collector starts (so every series exists at 0
    /// before the first split, and an alert on its `delta` sees the first one), on every sweep and at every count.
    pub(crate) fn publish_metrics(&self) {
        #[cfg(test)]
        self.published.fetch_add(1, Ordering::Relaxed);
        #[cfg(feature = "metrics")]
        {
            for k in SplitKind::SPLITS {
                metrics::gauge!("mycelium_consensus_split_decisions", "kind" => k.name()).set(self.confirmed_of(k) as f64);
            }
            metrics::gauge!("mycelium_consensus_same_value_other_identity").set(self.same_value_other_identity() as f64);
            metrics::gauge!("mycelium_consensus_split_undeterminable").set(self.undeterminable() as f64);
            metrics::gauge!("mycelium_consensus_split_decisions_pending").set(self.pending() as f64);
        }
    }

    /// Remembers the first copy of `key` this node held; returns it, and whether this call inserted it. A full map is
    /// counted ([`Bound::Arrivals`]): the record's arrival time then reads as "now" and its overwrite goes unseen.
    fn arrive(&self, key: &str, env: &Envelope, door: Door, wall: u64) -> (Option<Arrival>, bool) {
        let k = digest16(key);
        let map = self.arrivals.pin();
        if let Some(a) = map.get(&k) { return (Some(a.clone()), false); }
        if map.len() >= self.caps.arrivals.load(Ordering::Relaxed) {
            self.drop_at(Bound::Arrivals);
            return (None, false);
        }
        let fresh = Arrival { digest: env.decision_digest(), at_wall_ms: wall, door };
        match map.compute(k, |existing| match existing {
            None => papaya::Operation::Insert(fresh.clone()),
            Some((_, a)) => papaya::Operation::<Arrival, Arrival>::Abort(a.clone()),
        }) {
            papaya::Compute::Inserted(_, a) => (Some(a.clone()), true),
            papaya::Compute::Aborted(a) => (Some(a), false),
            _ => (None, false),
        }
    }

    fn note_marker(&self, key: &str, identity: Option<[u8; 32]>, expiry: Option<u64>, collected: bool, wall: u64) {
        let k = digest16(key);
        let map = self.markers.pin();
        if map.get(&k).is_none() && map.len() >= self.caps.markers.load(Ordering::Relaxed) {
            self.drop_at(Bound::Markers);
            return;
        }
        map.compute(k, |existing| {
            let prior = existing.map(|(_, m)| *m);
            papaya::Operation::<MarkerSeen, ()>::Insert(MarkerSeen {
                identity:  identity.or(prior.and_then(|m| m.identity)),
                expiry:    expiry.or(prior.and_then(|m| m.expiry)),
                collected: collected || prior.is_some_and(|m| m.collected),
                seen_at:   prior.map_or(wall, |m| m.seen_at),
            })
        });
    }

    // ── The sweep ───────────────────────────────────────────────────────────────────────────────

    /// On the collector's tick, before `collect_records`: every pending row resolves (a marker seen), turns
    /// undeterminable (a lease past its expiry plus the drift bound with no marker, or a lapse-window row at the end of
    /// its grace) or confirms (the grace is over); a confirmed row notes a marker that arrives late. Then the pruning:
    /// resolved and undeterminable rows whose lower record is gone, a grace after they settled; arrivals and COMMITs
    /// older than the grace plus the drift bound; markers no pending row can need.
    pub(crate) fn sweep(&self, ctx: &TaskCtx, wall: u64) {
        let drift = ctx.config.max_clock_drift_ms;
        let grace = grace_ms(&ctx.config);
        let rows: Vec<(EvidenceKey, SplitEvidence)> =
            self.evidence.pin().iter().map(|(k, v)| (k.clone(), v.clone())).collect();
        for (key, row) in rows {
            // A confirmed row whose lower record is gone, a grace after it could have confirmed, is pruned like the other
            // settled rows (F5): the count stands, and the bound is kept for new evidence.
            let lower_gone = || life::held_record(&ctx.kv_state, &row.slot, row.lo_ballot).is_none();
            if matches!(row.state, EvidenceState::Confirmed { .. })
                && wall > row.confirm_after_wall_ms.saturating_add(grace) && row.lo_ballot < row.hi_ballot && lower_gone() {
                self.evidence.pin().compute(key, |e| match e {
                    Some((_, r)) if matches!(r.state, EvidenceState::Confirmed { .. }) => papaya::Operation::Remove,
                    _ => papaya::Operation::<SplitEvidence, ()>::Abort(()),
                });
                continue;
            }
            let next = match row.state {
                EvidenceState::Pending => {
                    let lo_marker = row.lo.as_ref().and_then(|lo| {
                        let held = life::slot_records(&ctx.kv_state, &row.slot, 0).marker_ids;
                        self.released(&row.slot, lo, &held)
                    });
                    let lapsed = row.lo.as_ref().and_then(Envelope::expires_at_ms)
                        .is_some_and(|exp| wall > exp.saturating_add(drift));
                    if let Some(how) = lo_marker {
                        EvidenceState::Resolved { how, at_wall_ms: wall }
                    } else if lapsed {
                        EvidenceState::Undeterminable {
                            why: if row.lapse_window { Undeterminable::LapseWindow } else { Undeterminable::MarkerCollectable },
                            at_wall_ms: wall,
                        }
                    } else if wall >= row.confirm_after_wall_ms {
                        if row.lapse_window {
                            EvidenceState::Undeterminable { why: Undeterminable::LapseWindow, at_wall_ms: wall }
                        } else {
                            EvidenceState::Confirmed { resolved_late: None }
                        }
                    } else {
                        continue;
                    }
                }
                EvidenceState::Confirmed { resolved_late: None } if row.kind.waits_for_marker() => {
                    let held = life::slot_records(&ctx.kv_state, &row.slot, 0).marker_ids;
                    match row.lo.as_ref().and_then(|lo| self.released(&row.slot, lo, &held)) {
                        Some(how) => EvidenceState::Confirmed { resolved_late: Some(how) },
                        None => continue,
                    }
                }
                EvidenceState::Resolved { at_wall_ms, .. } | EvidenceState::Undeterminable { at_wall_ms, .. }
                    if wall > at_wall_ms.saturating_add(grace)
                        && life::held_record(&ctx.kv_state, &row.slot, row.lo_ballot).is_none() =>
                {
                    // Pruned once its lower record is gone (so no copy can raise the pair again) and a grace has
                    // passed: honest marker lag and honest failovers must not fill the bound.
                    self.evidence.pin().compute(key, |e| match e {
                        Some((_, r)) if matches!(r.state, EvidenceState::Resolved { .. } | EvidenceState::Undeterminable { .. }) =>
                            papaya::Operation::Remove,
                        _ => papaya::Operation::<SplitEvidence, ()>::Abort(()),
                    });
                    continue;
                }
                _ => continue,
            };
            let from = row.state;
            let updated = matches!(
                self.evidence.pin().compute(key, |e| match e {
                    Some((_, r)) if r.state == from => papaya::Operation::Insert(SplitEvidence { state: next, ..r.clone() }),
                    _ => papaya::Operation::<SplitEvidence, ()>::Abort(()),
                }),
                papaya::Compute::Updated { .. },
            );
            if !updated { continue; }
            match next {
                EvidenceState::Confirmed { resolved_late: None } => self.on_confirm(ctx, &SplitEvidence { state: next, ..row }),
                EvidenceState::Undeterminable { .. } => self.on_undeterminable(&SplitEvidence { state: next, ..row }),
                _ => {}
            }
        }
        let horizon = grace.saturating_add(drift);
        let stale_arrivals: Vec<Digest16> = self.arrivals.pin().iter()
            .filter(|(_, a)| wall > a.at_wall_ms.saturating_add(horizon)).map(|(k, _)| *k).collect();
        for k in stale_arrivals {
            self.arrivals.pin().compute(k, |e| match e {
                Some((_, a)) if wall > a.at_wall_ms.saturating_add(horizon) => papaya::Operation::Remove,
                _ => papaya::Operation::<Arrival, ()>::Abort(()),
            });
        }
        let stale_commits: Vec<Digest16> = self.commits.pin().iter()
            .filter(|(_, c)| wall > c.at_wall_ms.saturating_add(horizon)).map(|(k, _)| *k).collect();
        for k in stale_commits {
            self.commits.pin().compute(k, |e| match e {
                Some((_, c)) if wall > c.at_wall_ms.saturating_add(horizon) => papaya::Operation::Remove,
                _ => papaya::Operation::<CommitProof, ()>::Abort(()),
            });
        }
        let stale_markers: Vec<Digest16> = self.markers.pin().iter()
            .filter(|(_, m)| marker_prunable(m, wall, drift, grace)).map(|(k, _)| *k).collect();
        for k in stale_markers {
            self.markers.pin().compute(k, |e| match e {
                Some((_, m)) if marker_prunable(m, wall, drift, grace) => papaya::Operation::Remove,
                _ => papaya::Operation::<MarkerSeen, ()>::Abort(()),
            });
        }
        self.publish_metrics();
    }

    // ── Readers ─────────────────────────────────────────────────────────────────────────────────

    /// Confirmed splits, every kind.
    pub(crate) fn confirmed_total(&self) -> u64 {
        self.confirmed.iter().map(|c| c.load(Ordering::Relaxed)).sum()
    }
    /// Confirmed splits of `kind`.
    #[cfg_attr(not(any(feature = "gateway", feature = "metrics")), allow(dead_code))] // read by `/stats` and the gauges
    pub(crate) fn confirmed_of(&self, kind: SplitKind) -> u64 {
        if kind.is_split() { self.confirmed[kind as usize].load(Ordering::Relaxed) } else { self.same_value_other_identity() }
    }
    /// Rows pending now that can still confirm (splits, outside the lapse window), a gauge.
    pub(crate) fn pending(&self) -> u64 {
        self.evidence.pin().iter()
            .filter(|(_, r)| r.state == EvidenceState::Pending && r.kind.is_split() && !r.lapse_window).count() as u64
    }
    /// Confirmed same-value, other-identity rows.
    pub(crate) fn same_value_other_identity(&self) -> u64 { self.same_value.load(Ordering::Relaxed) }
    /// Rows this node could not judge, each counted once ([`Undeterminable`]).
    #[cfg_attr(not(any(feature = "gateway", feature = "metrics")), allow(dead_code))] // read by `/stats` and the gauges
    pub(crate) fn undeterminable(&self) -> u64 { self.undeterminable.load(Ordering::Relaxed) }
    /// Detection left incomplete by a bound, every bound.
    #[cfg_attr(not(feature = "gateway"), allow(dead_code))] // read by the gateway's `/stats`
    pub(crate) fn dropped(&self) -> u64 { self.dropped.iter().map(|c| c.load(Ordering::Relaxed)).sum() }
    /// Detection left incomplete by `bound`.
    #[cfg_attr(not(feature = "gateway"), allow(dead_code))] // read by the gateway's `/stats`
    pub(crate) fn dropped_at(&self, bound: Bound) -> u64 { self.dropped[bound as usize].load(Ordering::Relaxed) }
    /// COMMITs evicted (the oldest) to make room in a full map — not a loss of detection, counted apart.
    #[cfg_attr(not(feature = "gateway"), allow(dead_code))] // read by the gateway's `/stats`
    pub(crate) fn commits_evicted(&self) -> u64 { self.commits_evicted.load(Ordering::Relaxed) }
    /// Every evidence row, sorted by slot and ballots.
    #[cfg_attr(not(test), allow(dead_code))] // the evidence route is #1133's PR 3
    pub(crate) fn evidence(&self) -> Vec<SplitEvidence> {
        let mut rows: Vec<SplitEvidence> = self.evidence.pin().iter().map(|(_, v)| v.clone()).collect();
        rows.sort_by(|a, b| (&a.slot, a.lo_ballot, a.hi_ballot, a.kind as u8).cmp(&(&b.slot, b.lo_ballot, b.hi_ballot, b.kind as u8)));
        rows
    }
    /// The remembered first arrival of a record key (tests).
    #[cfg(test)]
    pub(crate) fn arrival(&self, key: &str) -> Option<Arrival> { self.arrivals.pin().get(&digest16(key)).cloned() }
    /// The last COMMIT held for `slot` (tests).
    #[cfg(test)]
    pub(crate) fn commit_for(&self, slot: &str) -> Option<CommitProof> { self.commits.pin().get(&digest16(slot)).cloned() }
    /// How many times the gauges were published (tests).
    #[cfg(test)]
    pub(crate) fn published(&self) -> u64 { self.published.load(Ordering::Relaxed) }
    /// How many first arrivals are remembered (tests).
    #[cfg(test)]
    pub(crate) fn arrivals_len(&self) -> usize { self.arrivals.pin().len() }
    /// Lowers the bounds (tests): `(evidence, arrivals, markers, commits, collected)`.
    #[cfg(test)]
    pub(crate) fn set_caps_for_test(&self, caps: (usize, usize, usize, usize, usize)) {
        self.caps.evidence.store(caps.0, Ordering::Relaxed);
        self.caps.arrivals.store(caps.1, Ordering::Relaxed);
        self.caps.markers.store(caps.2, Ordering::Relaxed);
        self.caps.commits.store(caps.3, Ordering::Relaxed);
        self.caps.collected.store(caps.4, Ordering::Relaxed);
    }
}

fn marker_prunable(m: &MarkerSeen, wall: u64, drift: u64, grace: u64) -> bool {
    wall > m.seen_at.saturating_add(grace.saturating_mul(4))
        && m.expiry.is_none_or(|e| wall > e.saturating_add(drift).saturating_add(grace))
}

/// The door an inbound update came through (module doc: the anti-entropy door is inferred).
fn inbound_door(ctx: &TaskCtx, update: &crate::framing::GossipUpdate) -> Door {
    if update.nonce == crate::framing::ANTI_ENTROPY_NONCE && update.sender == ctx.node_id.id_hash() {
        Door::AntiEntropy
    } else if ctx.tls.get().is_some() {
        Door::SignedCopy { copier: update.sender }
    } else {
        Door::Unsigned { claimed_sender: update.sender }
    }
}
