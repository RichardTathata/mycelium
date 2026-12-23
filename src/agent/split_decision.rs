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
//!   still live, by this node's own arrival-time rule, when the higher one first arrived here. **Pending** for a grace
//!   (the anti-entropy resync window plus the drift bound, never less than one collector interval) so a release marker
//!   still in flight resolves it; confirmed only if it is still unresolved after it.
//! - [`SplitKind::SameBallot`]: one ballot key, two decisions — the store's record differs from the first copy this node
//!   held of that key, or from a COMMIT or this node's own commit at that ballot.
//! - [`SplitKind::AgainstOwnAcceptance`]: a record at a ballot this node's acceptor accepted another envelope at.
//! - [`SplitKind::OutsideSafetyProfile`]: either of the last two on a slot this node does not know to be an electorate's.
//!   Outside an electorate the quorum is a majority of whatever roster the proposer saw, ballots are `max + 1` counters,
//!   and two halves of a partition (or two views of a changing roster) can each decide at one ballot with no member
//!   lying. Confirmed at once, and never read as a lie.
//! - [`SplitKind::SameValueOtherIdentity`]: the same value above a live lower record under another proposer or lineage —
//!   counted on its own (`consensus_split_same_value_other_identity`), not as a split: harmless for exclusivity, but the
//!   lower holder's release cannot end it. Pending like `AboveLive`.
//!
//! **Honest operation never trips it**: a renewal and an adoption (#1116) keep the identity; a re-carry or a legacy wrap
//! keeps the value; a release resolves through its marker; a lease that lapsed is lapsed by the arrival-time drift
//! argument. A lease whose expiry plus the drift bound has passed with no marker seen is **undeterminable**, not
//! confirmed — its marker may have been collected before it reached this node — and is counted
//! (`consensus_split_undeterminable`). Known two-value states that are bugs (a carry conflict, CR30's carry gap with
//! the switch off, a forced drop racing a retirement, two merged defaults) do trip, and should.
//!
//! **What the evidence names, and what it does not.** A record's arrival names the door, never its author: a learner
//! re-gossips the committer's record under its own signature, so a [`Door::SignedCopy`] names the first node seen to
//! hold or copy it. Only a [`CommitProof`] names an author, and it proves that its signer committed `(slot, ballot,
//! envelope)` once — not a lie, and it can be replayed. An anti-entropy entry names no writer at all, and the door is
//! inferred (`nonce == 0` and the sender this node's own hash), so an unsigned `Data` frame shaped that way reads as
//! anti-entropy. Step 2 (attribution) must not attribute from a copier.
//!
//! **State and bounds.** All `papaya`, no lock (no lock-order row); every insert is a `compute` with a pure closure,
//! and every counter moves on the compute's own `Inserted`/`Updated` outcome. Evidence: at most [`MAX_EVIDENCE`] rows,
//! each two value-stripped envelopes and at most [`MAX_COMMIT_BYTES`] of signed COMMIT; resolved rows are pruned one
//! grace after they resolve. Arrivals: at most [`MAX_ARRIVALS`] first-copy digests (no bytes), pruned as the record is
//! tombstoned. Lease markers seen: at most [`MAX_MARKERS`], pruned once no pending row can need them. Signed COMMITs: the
//! last per slot, at most [`MAX_COMMITS`]. Worst case about 4096 × 9 KiB + 1024 × 8 KiB + 2 × 65 536 × 150 B ≈ 64 MiB;
//! past a bound the detection is incomplete and `consensus_split_evidence_dropped` counts it. In memory only: a restart
//! re-detects through the collector while both records survive.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use bytes::Bytes;

use super::TaskCtx;
use crate::consensus_life::{self as life, Envelope, LifeKey, PairVerdict};
use crate::node_id::NodeId;

/// Bound on evidence rows.
pub(crate) const MAX_EVIDENCE: usize = 4096;
/// Bound on remembered first arrivals (one digest per record key).
pub(crate) const MAX_ARRIVALS: usize = 65_536;
/// Bound on remembered lease markers.
pub(crate) const MAX_MARKERS: usize = 65_536;
/// Bound on the slots whose last signed COMMIT is held.
pub(crate) const MAX_COMMITS: usize = 1024;
/// The largest signed COMMIT kept; a larger one is kept as its signer alone.
pub(crate) const MAX_COMMIT_BYTES: usize = 8 * 1024;
/// The records of one slot judged against an arrival: the highest this many (review risk R6).
pub(crate) const MAX_SCAN_RECORDS: usize = 64;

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
    #[cfg_attr(not(feature = "gateway"), allow(dead_code))] // read by the gateway's `/stats`
    pub(crate) const SPLITS: [SplitKind; 4] =
        [SplitKind::AboveLive, SplitKind::SameBallot, SplitKind::AgainstOwnAcceptance, SplitKind::OutsideSafetyProfile];

    /// The name on `/stats` (`consensus_split_decisions_by_kind`) and the metric's `kind` label.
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
            SplitKind::AboveLive => "two live decisions: a forged or replayed record, a bug (a carry conflict, a forced \
                drop racing a retirement, two merged defaults), a partition outside the safety profile, or this node's \
                clock lagging past max_clock_drift_ms; not attributed",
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
    /// Held with no arrival seen: a local write or a WAL replay (E6), or an arrival past the bound.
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
    pub(crate) ballot:   u64,
    pub(crate) signer:   Option<NodeId>,
    /// The signal's payload as received (a `SignedConsensusMsg` under `[tls]`); `None` past [`MAX_COMMIT_BYTES`].
    pub(crate) signed:   Option<Bytes>,
    pub(crate) verified: bool,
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

/// How a pending row ended without confirming.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Resolution {
    /// A release marker for the lower record's identity arrived.
    Marker,
    /// The lower record's marker key arrived as a tombstone: a marker existed and was collected.
    MarkerCollected,
    /// The lower lease's expiry plus the drift bound passed with no marker seen: its marker may have been collected
    /// before it reached here, so absence is no evidence — undeterminable, counted.
    MarkerCollectable,
}

/// A row's state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum EvidenceState {
    Pending,
    /// Counted. `resolved_late` is set if the lower record's marker arrives afterwards (a partition longer than the
    /// grace, review risk R1): the count stands, the evidence says so.
    Confirmed { resolved_late: Option<Resolution> },
    Resolved { how: Resolution, at_wall_ms: u64 },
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
    pub(crate) detected_wall_ms: u64,
    pub(crate) detected_at:  std::time::Instant,
    /// When a pending row confirms if nothing resolves it.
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

type EvidenceKey = (Arc<str>, u64, u64, u8);

/// The detector's state, on `TaskCtx::split_decisions`.
#[derive(Default)]
pub(crate) struct SplitDetector {
    evidence:       papaya::HashMap<EvidenceKey, SplitEvidence>,
    arrivals:       papaya::HashMap<Arc<str>, Arrival>,
    markers:        papaya::HashMap<Arc<str>, MarkerSeen>,
    commits:        papaya::HashMap<Arc<str>, CommitProof>,
    confirmed:      [AtomicU64; 4],
    same_value:     AtomicU64,
    undeterminable: AtomicU64,
    dropped:        AtomicU64,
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

impl SplitDetector {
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
                    // A collected record (N7): nothing to judge; its first arrival is forgotten.
                    if matches!(held, Some(None)) { self.arrivals.pin().remove(update.key.as_ref()); }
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

    /// The last verified COMMIT for `slot` (E2), kept so a split detected at its ballot carries it.
    pub(crate) fn note_commit(&self, slot: &str, proof: CommitProof) {
        let map = self.commits.pin();
        if map.len() >= MAX_COMMITS && map.get(slot).is_none() {
            self.dropped.fetch_add(1, Ordering::Relaxed);
            return;
        }
        map.insert(Arc::from(slot), proof);
    }

    /// Before this node writes `incoming` at `ballot` (E1, E2): a record already held at that key that is another
    /// decision is a same-ballot split — both envelopes known.
    pub(crate) fn before_write(&self, ctx: &TaskCtx, slot: &str, ballot: u64, incoming: &Envelope, door: Door, wall: u64) {
        let Some(prior) = life::held_record(&ctx.kv_state, slot, ballot) else { return };
        if prior.same_decision(incoming) { return; }
        let key = life::record_key(slot, ballot);
        let lo_arrival = self.arrivals.pin().get(key.as_str()).cloned();
        let hi_arrival = Arrival { digest: incoming.decision_digest(), at_wall_ms: wall, door };
        self.raise(ctx, slot, SplitKind::SameBallot, (ballot, Some(&prior), prior.decision_digest(), lo_arrival),
            (ballot, incoming, Some(hi_arrival)), wall);
    }

    /// A record now held at `slot`/`ballot` (every door): its first arrival is remembered, and it is judged against
    /// the slot's other records and this node's own acceptance.
    pub(crate) fn note_record(&self, ctx: &TaskCtx, slot: &str, ballot: u64, door: Door, wall: u64) {
        let Some(env) = life::held_record(&ctx.kv_state, slot, ballot) else { return };
        let key: Arc<str> = Arc::from(life::record_key(slot, ballot).as_str());
        let (first, inserted) = self.arrive(&key, &env, door, wall);
        // A same-key overwrite: the store's record is not the first copy this node held of that key (risk R3).
        if !inserted && first.as_ref().is_some_and(|a| a.digest != env.decision_digest()) {
            let lo_digest = first.as_ref().map(|a| a.digest).unwrap_or_default();
            self.raise(ctx, slot, SplitKind::SameBallot, (ballot, None, lo_digest, first.clone()), (ballot, &env, None), wall);
        }
        self.judge(ctx, slot, ballot, &env, first, wall);
    }

    /// The collector's pass over one slot (E6), before it tombstones anything: the top against every lower record —
    /// the one look restored state and local writes get. Best effort: a peer's collector can tombstone the lower record
    /// here before this node's collector reaches the slot.
    pub(crate) fn judge_slot(&self, ctx: &TaskCtx, slot: &str, wall: u64) {
        let scan = life::slot_records(&ctx.kv_state, slot, MAX_SCAN_RECORDS);
        let Some((top, env)) = scan.records.first().cloned() else { return };
        let key: Arc<str> = Arc::from(life::record_key(slot, top).as_str());
        let (first, _) = self.arrive(&key, &env, Door::Restored, wall);
        self.judge_with(ctx, slot, top, &env, first, &scan, wall);
    }

    /// The collector tombstoned `key`: its first arrival is forgotten.
    pub(crate) fn forget_record(&self, key: &str) {
        if matches!(life::parse_life_key(key), Some(LifeKey::Record { .. })) {
            self.arrivals.pin().remove(key);
        }
    }

    // ── Judgement ───────────────────────────────────────────────────────────────────────────────

    fn judge(&self, ctx: &TaskCtx, slot: &str, ballot: u64, env: &Envelope, arrival: Option<Arrival>, wall: u64) {
        let scan = life::slot_records(&ctx.kv_state, slot, MAX_SCAN_RECORDS);
        self.judge_with(ctx, slot, ballot, env, arrival, &scan, wall);
    }

    #[allow(clippy::too_many_arguments)]
    fn judge_with(
        &self, ctx: &TaskCtx, slot: &str, ballot: u64, env: &Envelope, arrival: Option<Arrival>,
        scan: &life::SlotRecords, wall: u64,
    ) {
        if scan.truncated > 0 { self.dropped.fetch_add(1, Ordering::Relaxed); }
        let drift = ctx.config.max_clock_drift_ms;
        for (b, other) in &scan.records {
            if *b == ballot { continue; }
            let other_key: Arc<str> = Arc::from(life::record_key(slot, *b).as_str());
            let (other_arrival, _) = self.arrive(&other_key, other, Door::Restored, wall);
            let (lo, hi, lo_arr, hi_arr) = if *b < ballot {
                ((*b, other), (ballot, env), other_arrival, arrival.clone())
            } else {
                ((ballot, env), (*b, other), arrival.clone(), other_arrival)
            };
            let t_hi = hi_arr.as_ref().map_or(wall, |a| a.at_wall_ms);
            let released = self.released(slot, lo.1, &scan.marker_ids).is_some();
            let kind = match life::split_against(lo, hi, released, t_hi, drift) {
                Some(PairVerdict::AboveLive) => SplitKind::AboveLive,
                Some(PairVerdict::SameValueOtherIdentity) => SplitKind::SameValueOtherIdentity,
                Some(PairVerdict::SameBallot) => SplitKind::SameBallot,
                None => continue,
            };
            // A lease whose expiry plus the drift bound is already past, with no marker: its marker may have been
            // collected before it reached here (a resurrected or late record) — undeterminable, never confirmed.
            if lo.1.expires_at_ms().is_some_and(|exp| wall > exp.saturating_add(drift)) {
                self.undeterminable.fetch_add(1, Ordering::Relaxed);
                continue;
            }
            self.raise(ctx, slot, kind, (lo.0, Some(lo.1), lo.1.decision_digest(), lo_arr), (hi.0, hi.1, hi_arr), wall);
        }
        // Against this node's own acceptance at the record's ballot (E7).
        let own = ctx.consensus_accepted.pin().get(slot).and_then(|s| s.accepted.clone());
        if let Some((b, accepted)) = own && b == ballot {
            match acceptance_differs(ctx, slot, &accepted, env) {
                Some(false) => {}
                None => { self.undeterminable.fetch_add(1, Ordering::Relaxed); }
                Some(true) => {
                    let lo = match &accepted { crate::consensus::Accepted::Envelope(e) => Envelope::decode(e), _ => None };
                    let lo_digest = lo.as_ref().map(Envelope::decision_digest).unwrap_or_else(|| accepted.digest());
                    self.raise(ctx, slot, SplitKind::AgainstOwnAcceptance, (ballot, lo.as_ref(), lo_digest, None),
                        (ballot, env, arrival), wall);
                }
            }
        }
    }

    /// Whether a release marker ends `lo`: held in the store for its identity, remembered by identity, or its key seen
    /// tombstoned (collected).
    fn released(&self, slot: &str, lo: &Envelope, held_ids: &[[u8; 32]]) -> Option<Resolution> {
        let id = lo.identity();
        if held_ids.contains(&id) { return Some(Resolution::Marker); }
        let key = life::marker_key(slot, lo.lineage, &lo.proposer);
        match self.markers.pin().get(key.as_str()) {
            Some(m) if m.identity == Some(id) => Some(Resolution::Marker),
            Some(m) if m.collected => Some(Resolution::MarkerCollected),
            _ => None,
        }
    }

    /// Records a new row. Same-ballot and own-acceptance splits outside an electorate become
    /// [`SplitKind::OutsideSafetyProfile`]; those two and that one confirm at once (no marker makes them honest), the
    /// others wait out the grace.
    #[allow(clippy::too_many_arguments)]
    fn raise(
        &self, ctx: &TaskCtx, slot: &str, kind: SplitKind,
        lo: (u64, Option<&Envelope>, [u8; 32], Option<Arrival>), hi: (u64, &Envelope, Option<Arrival>), wall: u64,
    ) {
        let basis = basis(ctx, slot);
        let kind = match kind {
            SplitKind::SameBallot | SplitKind::AgainstOwnAcceptance if basis != QuorumBasis::Electorate =>
                SplitKind::OutsideSafetyProfile,
            k => k,
        };
        let key: EvidenceKey = (Arc::from(slot), lo.0, hi.0, kind as u8);
        let map = self.evidence.pin();
        if map.len() >= MAX_EVIDENCE && map.get(&key).is_none() {
            self.dropped.fetch_add(1, Ordering::Relaxed);
            return;
        }
        let commit = self.commits.pin().get(slot).filter(|c| c.ballot == lo.0 || c.ballot == hi.0).cloned();
        let row = SplitEvidence {
            slot: Arc::from(slot), kind, lo_ballot: lo.0, hi_ballot: hi.0,
            lo: lo.1.map(Envelope::without_value), lo_digest: lo.2, hi: hi.1.without_value(),
            lo_arrival: lo.3, hi_arrival: hi.2, commit, basis,
            detected_wall_ms: wall, detected_at: mycelium_core::sim_seam::mono_instant(),
            confirm_after_wall_ms: wall.saturating_add(grace_ms(&ctx.config)),
            drift_ms: ctx.config.max_clock_drift_ms, future_stamps: ctx.transport_bounds.kv_future_stamps(),
            state: if kind.waits_for_marker() { EvidenceState::Pending } else { EvidenceState::Confirmed { resolved_late: None } },
            cause: kind.cause(),
        };
        let inserted = matches!(
            map.compute(key.clone(), |existing| match existing {
                None => papaya::Operation::Insert(row.clone()),
                Some(_) => papaya::Operation::<SplitEvidence, ()>::Abort(()),
            }),
            papaya::Compute::Inserted(..),
        );
        if inserted && matches!(row.state, EvidenceState::Confirmed { .. }) {
            self.on_confirm(ctx, &row);
        }
    }

    fn on_confirm(&self, ctx: &TaskCtx, row: &SplitEvidence) {
        if row.kind.is_split() {
            self.confirmed[row.kind as usize].fetch_add(1, Ordering::Relaxed);
        } else {
            self.same_value.fetch_add(1, Ordering::Relaxed);
        }
        #[cfg(feature = "metrics")]
        metrics::counter!("mycelium_consensus_split_decisions_total", "kind" => row.kind.name()).increment(1);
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

    /// Remembers the first copy of `key` this node held; returns it, and whether this call inserted it.
    fn arrive(&self, key: &Arc<str>, env: &Envelope, door: Door, wall: u64) -> (Option<Arrival>, bool) {
        let map = self.arrivals.pin();
        if let Some(a) = map.get(key) { return (Some(a.clone()), false); }
        if map.len() >= MAX_ARRIVALS {
            self.dropped.fetch_add(1, Ordering::Relaxed);
            return (None, false);
        }
        let fresh = Arrival { digest: env.decision_digest(), at_wall_ms: wall, door };
        match map.compute(Arc::clone(key), |existing| match existing {
            None => papaya::Operation::Insert(fresh.clone()),
            Some((_, a)) => papaya::Operation::<Arrival, Arrival>::Abort(a.clone()),
        }) {
            papaya::Compute::Inserted(_, a) => (Some(a.clone()), true),
            papaya::Compute::Aborted(a) => (Some(a), false),
            _ => (None, false),
        }
    }

    fn note_marker(&self, key: &str, identity: Option<[u8; 32]>, expiry: Option<u64>, collected: bool, wall: u64) {
        let map = self.markers.pin();
        if map.len() >= MAX_MARKERS && map.get(key).is_none() {
            self.dropped.fetch_add(1, Ordering::Relaxed);
            return;
        }
        map.compute(Arc::from(key), |existing| {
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
    /// undeterminable (a lease past its expiry plus the drift bound with no marker) or confirms (the grace is over);
    /// a confirmed row notes a marker that arrives late; resolved rows and markers no row can need are pruned.
    pub(crate) fn sweep(&self, ctx: &TaskCtx, wall: u64) {
        let drift = ctx.config.max_clock_drift_ms;
        let grace = grace_ms(&ctx.config);
        let rows: Vec<(EvidenceKey, SplitEvidence)> =
            self.evidence.pin().iter().map(|(k, v)| (k.clone(), v.clone())).collect();
        for (key, row) in rows {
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
                        EvidenceState::Resolved { how: Resolution::MarkerCollectable, at_wall_ms: wall }
                    } else if wall >= row.confirm_after_wall_ms {
                        EvidenceState::Confirmed { resolved_late: None }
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
                EvidenceState::Resolved { at_wall_ms, .. } if wall > at_wall_ms.saturating_add(grace) => {
                    // Pruned one grace after it resolved: honest marker lag must not fill the bound.
                    self.evidence.pin().compute(key, |e| match e {
                        Some((_, r)) if matches!(r.state, EvidenceState::Resolved { .. }) => papaya::Operation::Remove,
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
                EvidenceState::Resolved { how: Resolution::MarkerCollectable, .. } => {
                    self.undeterminable.fetch_add(1, Ordering::Relaxed);
                }
                _ => {}
            }
        }
        // Markers no pending row can need: seen four graces ago and past their expiry plus drift plus a grace.
        let stale: Vec<Arc<str>> = self.markers.pin().iter()
            .filter(|(_, m)| marker_prunable(m, wall, drift, grace))
            .map(|(k, _)| Arc::clone(k)).collect();
        for k in stale {
            self.markers.pin().compute(k, |e| match e {
                Some((_, m)) if marker_prunable(m, wall, drift, grace) => papaya::Operation::Remove,
                _ => papaya::Operation::<MarkerSeen, ()>::Abort(()),
            });
        }
    }

    // ── Readers ─────────────────────────────────────────────────────────────────────────────────

    /// Confirmed splits, every kind.
    pub(crate) fn confirmed_total(&self) -> u64 {
        self.confirmed.iter().map(|c| c.load(Ordering::Relaxed)).sum()
    }
    /// Confirmed splits of `kind`.
    #[cfg_attr(not(feature = "gateway"), allow(dead_code))] // read by the gateway's `/stats`
    pub(crate) fn confirmed_of(&self, kind: SplitKind) -> u64 {
        if kind.is_split() { self.confirmed[kind as usize].load(Ordering::Relaxed) } else { self.same_value_other_identity() }
    }
    /// Rows pending now (splits only), a gauge.
    pub(crate) fn pending(&self) -> u64 {
        self.evidence.pin().iter()
            .filter(|(_, r)| r.state == EvidenceState::Pending && r.kind.is_split()).count() as u64
    }
    /// Confirmed same-value, other-identity rows.
    pub(crate) fn same_value_other_identity(&self) -> u64 { self.same_value.load(Ordering::Relaxed) }
    /// Pairs and acceptances this node could not judge (see [`Resolution::MarkerCollectable`] and
    /// [`acceptance_differs`]).
    #[cfg_attr(not(feature = "gateway"), allow(dead_code))] // read by the gateway's `/stats`
    pub(crate) fn undeterminable(&self) -> u64 { self.undeterminable.load(Ordering::Relaxed) }
    /// Detection left incomplete by a bound: a row, an arrival, a marker or a COMMIT not kept, or a slot scan truncated.
    #[cfg_attr(not(feature = "gateway"), allow(dead_code))] // read by the gateway's `/stats`
    pub(crate) fn dropped(&self) -> u64 { self.dropped.load(Ordering::Relaxed) }
    /// Every evidence row, sorted by slot and ballots.
    #[cfg_attr(not(test), allow(dead_code))] // the evidence route is #1133's PR 3
    pub(crate) fn evidence(&self) -> Vec<SplitEvidence> {
        let mut rows: Vec<SplitEvidence> = self.evidence.pin().iter().map(|(_, v)| v.clone()).collect();
        rows.sort_by(|a, b| (&a.slot, a.lo_ballot, a.hi_ballot, a.kind as u8).cmp(&(&b.slot, b.lo_ballot, b.hi_ballot, b.kind as u8)));
        rows
    }
    /// The remembered first arrival of a record key (tests).
    #[cfg(test)]
    pub(crate) fn arrival(&self, key: &str) -> Option<Arrival> { self.arrivals.pin().get(key).cloned() }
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
