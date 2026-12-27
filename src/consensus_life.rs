//! **One record per decision** — the lifecycle of a lock, a lease and a leadership (row A of the
//! post-360 plan; design record `docs/design/lock-lifecycle.md`).
//!
//! A decision used to live in three keys merged by last-writer-wins on HLC — `committed`, `lease`
//! and `decided` — which travel independently, so a node could hold any combination of their versions
//! and every rule reading *the pair* (value, window) had a combination it read wrong (three review
//! rounds on PR #600). Here the decision and its lifecycle are one immutable **envelope**:
//!
//! - it is the value Paxos decides, so every acceptance, promise report and adoption carries the
//!   window, the lineage, the original proposer and the fencing token with it;
//! - it is written under `consensus/life/{escaped slot}/{ballot:016x}` — one key per decided ballot,
//!   the same bytes from every writer, so last-writer-wins never orders two decisions; a reader takes
//!   the **highest ballot** it holds;
//! - a release is a separate marker key, `…/end/{lineage}-{proposer}`, which no record write can
//!   remove.
//!
//! Layer I learns no Layer III law: these are ordinary keys, merged by last-writer-wins as every key is,
//! and no write is conditioned on them. What Layer I does know is a **read index**: the agent registers
//! `consensus/life/` as a scoped prefix (`KvState::with_scoped_prefixes`) so the store files each slot's
//! keys under one scope — a generic mechanism; core names no prefix itself.

use crate::node_id::NodeId;
use crate::store::KvState;
use bytes::Bytes;

/// The namespace of decision records, release markers and content-addressed values.
pub(crate) const LIFE_PREFIX: &str = "consensus/life/";

/// The largest value a decision record carries inline; above it the record carries the digest and the
/// value lives under `v/{digest}`, content-addressed (design §2.5).
pub(crate) const LIFE_VALUE_CAP: usize = 4096;

/// A `KvState` with this namespace's per-slot index registered — what the agent builds; for tests that
/// build a store by hand.
#[cfg(test)]
pub(crate) fn test_kv(max: usize) -> std::sync::Arc<KvState> {
    KvState::with_scoped_prefixes(max, &[LIFE_PREFIX])
}

/// Envelope magic: `L1`.
const MAGIC: [u8; 2] = [0x4C, 0x31];
/// The slot's **sentinel** (`…/s`): written, with the same bytes, by every writer of a decision record
/// for the slot and never collected, so a slot that has ever had a record is never read the legacy
/// way, even after its lower records are tombstoned and swept (design §2.3, §8).
pub(crate) const SENTINEL: [u8; 2] = [0x4C, 0x53];

/// How long a decision holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) enum Term {
    /// No window; only a release ends it.
    Permanent,
    /// Ends when the reader's **wall clock** passes `expires_at_ms` — fixed by the original proposer's
    /// wall clock at the first proposal (design §2.3, review finding 4: HLC drift can only lengthen a
    /// lease, never end it early).
    Lease { ms: u64, expires_at_ms: u64 },
}

/// The decision envelope — what Paxos decides (design §2.1).
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct Envelope {
    /// The slot it decides — inside the digest, so an envelope cannot be replayed into another slot.
    pub(crate) slot:         String,
    pub(crate) term:         Term,
    /// The first ballot of the lineage: the proposal's own first ballot, or the lineage it renews.
    pub(crate) lineage:      u64,
    /// The original proposer.
    pub(crate) proposer:     NodeId,
    /// The fencing token, fixed at the first proposal.
    pub(crate) token:        u64,
    /// SHA-256 of the value.
    pub(crate) value_digest: [u8; 32],
    /// The value — `None` only in a stored record whose value is content-addressed (`v/{digest}`).
    pub(crate) value:        Option<Bytes>,
}

impl Envelope {
    /// A fresh envelope for `value`.
    pub(crate) fn new(slot: &str, value: Bytes, term: Term, lineage: u64, proposer: NodeId, token: u64) -> Self {
        Self {
            slot: slot.to_string(), term, lineage, proposer, token,
            value_digest: crate::consensus::value_digest(&value), value: Some(value),
        }
    }

    /// Wrap a **legacy** acceptance (a raw value accepted from a proposer older than row A) in an
    /// envelope with the adopter's term — the one place an adoption cannot keep the original holder's
    /// window, because the legacy acceptance never carried one (design §4, §7).
    pub(crate) fn wrap_legacy(slot: &str, value: Bytes, term: Term, adopter: NodeId, token: u64, lineage: u64) -> Self {
        Self::new(slot, value, term, lineage, adopter, token)
    }

    pub(crate) fn encode(&self) -> Bytes {
        let mut v = MAGIC.to_vec();
        v.extend_from_slice(&mycelium_core::serde_fixint::to_vec(self).unwrap_or_default());
        Bytes::from(v)
    }

    /// `None` for anything that is not a well-formed envelope, or whose inline value does not match its
    /// digest.
    pub(crate) fn decode(bytes: &[u8]) -> Option<Self> {
        if bytes.len() < 2 || bytes[..2] != MAGIC { return None; }
        let env: Envelope = mycelium_core::serde_fixint::from_slice(&bytes[2..]).ok()?;
        if let Some(v) = &env.value
            && crate::consensus::value_digest(v) != env.value_digest {
                return None;
            }
        Some(env)
    }

    /// The form stored under the record key: the value moved out when it is over the cap.
    pub(crate) fn stored(&self) -> (Bytes, Option<Bytes>) {
        match &self.value {
            Some(v) if v.len() > LIFE_VALUE_CAP => {
                let mut stripped = self.clone();
                stripped.value = None;
                (stripped.encode(), Some(v.clone()))
            }
            _ => (self.encode(), None),
        }
    }

    /// The identity a release marker names: the value, the original proposer and the lineage. An
    /// adoption and a renewal keep all three, so a release ends both (design §4, §5).
    pub(crate) fn identity(&self) -> [u8; 32] {
        use sha2::{Digest, Sha256};
        let mut h = Sha256::new();
        h.update(b"mycelium.consensus/life-identity/1");
        h.update(self.slot.as_bytes());
        h.update([0u8]);
        h.update(self.value_digest);
        h.update(self.proposer.to_string().as_bytes());
        h.update([0u8]);
        h.update(self.lineage.to_le_bytes());
        h.finalize().into()
    }

    /// Whether `other` is this very decision: the same proposal of the same value. An adoption keeps the envelope whole,
    /// so it is; a renewal has a token and a window of its own, so it is not (its [`identity`](Self::identity) is the
    /// same). The value is compared by digest, since a stored record may hold it apart.
    pub(crate) fn is_the_same_decision(&self, other: &Self) -> bool {
        self.slot == other.slot && self.term == other.term && self.lineage == other.lineage
            && self.proposer == other.proposer && self.token == other.token && self.value_digest == other.value_digest
    }

    /// The fencing token's wall-clock expiry, if leased.
    pub(crate) fn expires_at_ms(&self) -> Option<u64> {
        match self.term { Term::Lease { expires_at_ms, .. } => Some(expires_at_ms), Term::Permanent => None }
    }

    /// Whether `other` is the same decision: every field but the `value` bytes, which a stored record moves out when
    /// they are over the cap ([`stored`](Self::stored)) — so a record and its inline copy are one decision (#1133).
    pub(crate) fn same_decision(&self, other: &Envelope) -> bool {
        self.slot == other.slot && self.term == other.term && self.lineage == other.lineage
            && self.proposer == other.proposer && self.token == other.token && self.value_digest == other.value_digest
    }

    /// SHA-256 of the envelope encoded **without** its value: one digest for a record whether its value is inline or
    /// content-addressed — what the split detector remembers of a record's first copy (#1133).
    pub(crate) fn decision_digest(&self) -> [u8; 32] {
        let stripped = Envelope { value: None, ..self.clone() };
        crate::consensus::value_digest(&stripped.encode())
    }

    /// This envelope with its value moved out — the form evidence keeps, so a kept record costs its fields, not its value.
    pub(crate) fn without_value(&self) -> Envelope {
        Envelope { value: None, ..self.clone() }
    }
}

/// What [`split_against`] finds between two decision records of one slot (#1133, step 1: detection only).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PairVerdict {
    /// One ballot, two decisions: the records differ in some field other than the value's bytes.
    SameBallot,
    /// A record of another value above a lower one that is still live by this node's own arrival-time rule and that
    /// no release marker ends.
    AboveLive,
    /// The same value under another identity (proposer or lineage) above a lower record that is still live: not a
    /// split of the value, but the lower holder's release cannot end the higher record.
    SameValueOtherIdentity,
}

/// Whether a lower record was live when the higher one arrived, by the three-way rule [`split_against`] applies.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Liveness {
    /// Permanent, or a lease whose expiry is past the arrival time plus the drift bound: it may confirm.
    Live,
    /// A lease whose expiry lies within the drift bound of the arrival time (`t − d ≤ expiry ≤ t + d`): it may have
    /// lapsed on the writer's clock, so an honest handoff and a plant look alike — undeterminable, never confirmed.
    Window,
}

/// **The split predicate** (#1133 step 1), pure: whether two records of one slot, `lo` at or below `hi`, are two live
/// decisions. `lo_released` is whether this node holds (or has seen) a release marker for `lo`'s identity;
/// `t_hi_wall_ms` is this node's wall clock at the **first arrival** of `hi` here (its own observation, which a writer
/// cannot move — never a stamp the record carries); `drift_ms` is `max_clock_drift_ms`.
///
/// - Equal ballots: [`SameBallot`](PairVerdict::SameBallot) unless they are [the same decision](Envelope::same_decision).
/// - A renewal or an adoption keeps the identity, so nothing; a released `lo` is nothing.
/// - A lease `lo`, with `t = t_hi` and `d = drift`, by **three cases**:
///   - **live** only when `t + d < expiry`;
///   - **lapsed** only when `t − d > expiry`: nothing;
///   - otherwise the **window**: [`Liveness::Window`], reported and never confirmed.
///
///   The safety argument: an honest successor decides only after its own clock passes the expiry, it reaches this
///   node after it decides, and this node's clock is at most `d` behind it, so `t ≥ expiry − d`, which is never
///   *live*. A plant over a lease is *live* only when the lease had more than `d` left at the plant's arrival.
/// - Otherwise the value digests decide: different, [`AboveLive`](PairVerdict::AboveLive); equal,
///   [`SameValueOtherIdentity`](PairVerdict::SameValueOtherIdentity) — and the same value in the window is nothing (a
///   leader re-elected right after its own lease lapsed).
///
/// The argument holds only while `max_clock_drift_ms` bounds every pair of clocks; nothing enforces it, so a node whose
/// clock lags by more can count an honest lease handoff as live (an expected trip, named in the evidence).
pub(crate) fn split_against(
    lo: (u64, &Envelope), hi: (u64, &Envelope), lo_released: bool, t_hi_wall_ms: u64, drift_ms: u64,
) -> Option<(PairVerdict, Liveness)> {
    let ((b_lo, e_lo), (b_hi, e_hi)) = (lo, hi);
    if b_lo == b_hi {
        return (!e_lo.same_decision(e_hi)).then_some((PairVerdict::SameBallot, Liveness::Live));
    }
    if b_lo > b_hi || e_lo.identity() == e_hi.identity() || lo_released {
        return None;
    }
    let liveness = match e_lo.expires_at_ms() {
        None => Liveness::Live,
        Some(exp) if t_hi_wall_ms.saturating_add(drift_ms) < exp => Liveness::Live,
        Some(exp) if t_hi_wall_ms.saturating_sub(drift_ms) > exp => return None,
        Some(_) => Liveness::Window,
    };
    if e_lo.value_digest == e_hi.value_digest {
        return (liveness == Liveness::Live).then_some((PairVerdict::SameValueOtherIdentity, Liveness::Live));
    }
    Some((PairVerdict::AboveLive, liveness))
}

/// What a `consensus/life/` key names, for the split detector's inbound door.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum LifeKey {
    /// A decision record: `{slot}/{ballot:016x}`.
    Record { slot: String, ballot: u64 },
    /// A release marker: `{slot}/end/…`.
    Marker { slot: String },
    /// The sentinel, a content-addressed value, or anything else under the prefix: no decision.
    Other,
}

/// Parses a key under [`LIFE_PREFIX`]; `None` for a key outside it or whose slot does not unescape.
pub(crate) fn parse_life_key(key: &str) -> Option<LifeKey> {
    let rest = key.strip_prefix(LIFE_PREFIX)?;
    let (esc, rem) = rest.split_once('/')?;
    let slot = unescape_slot(esc)?;
    if let Some(ballot) = parse_hex_u64(rem) {
        return Some(LifeKey::Record { slot, ballot });
    }
    if rem.starts_with("end/") {
        return Some(LifeKey::Marker { slot });
    }
    Some(LifeKey::Other)
}

/// A slot's decision records and the identities its release markers end, for the split detector: the
/// `cap` **highest** records (`(ballot, envelope)`, value as stored), and how many below them were left out.
pub(crate) struct SlotRecords {
    pub(crate) records:    Vec<(u64, Envelope)>,
    pub(crate) marker_ids: Vec<[u8; 32]>,
    pub(crate) truncated:  usize,
}

/// One scan of `slot` (the scope scan `read_slot` already pays), keeping the `cap` highest records. Ballots are parsed
/// from the keys first and only the `cap` highest are decoded (an inline value is hashed on decode), so a slot a
/// member has grown costs its key scan and no more than `cap` decodes (review risk R6).
pub(crate) fn slot_records(kv: &KvState, slot: &str, cap: usize) -> SlotRecords {
    let mut keyed: Vec<(u64, Bytes)> = Vec::new();
    let mut marker_ids = Vec::new();
    for (rem, bytes) in scan(kv, slot) {
        if let Some(ballot) = parse_hex_u64(&rem) {
            keyed.push((ballot, bytes));
        } else if rem.starts_with("end/")
            && let Some((id, _)) = decode_marker(&bytes) {
                marker_ids.push(id);
            }
    }
    let truncated = keyed.len().saturating_sub(cap);
    if truncated > 0 {
        keyed.select_nth_unstable_by_key(cap, |r| std::cmp::Reverse(r.0));
        keyed.truncate(cap);
    }
    #[cfg(test)]
    SLOT_RECORD_DECODES.with(|c| c.set(c.get() + keyed.len()));
    let mut records: Vec<(u64, Envelope)> = keyed.into_iter()
        .filter_map(|(ballot, bytes)| Envelope::decode(&bytes).filter(|e| e.slot == slot).map(|e| (ballot, e)))
        .collect();
    records.sort_by_key(|r| std::cmp::Reverse(r.0));
    SlotRecords { records, marker_ids, truncated }
}

#[cfg(test)]
thread_local! {
    /// Envelopes [`slot_records`] decoded on this thread (tests: the decode bound).
    pub(crate) static SLOT_RECORD_DECODES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// How many live keys the store files under `slot`'s scope — O(1), from the scope index (which holds live keys only: a
/// tombstoned key leaves its bucket). What the split detector checks before it scans a slot on an inline door.
pub(crate) fn slot_key_count(kv: &KvState, slot: &str) -> usize {
    kv.scope_index.pin().get(scope_of(slot).as_str()).map_or(0, |b| b.pin().len())
}

/// The record held under `slot`'s key for `ballot`, decoded — `None` for a tombstone, a missing key or bytes that are not
/// an envelope of this slot.
pub(crate) fn held_record(kv: &KvState, slot: &str, ballot: u64) -> Option<Envelope> {
    let bytes = kv.store.pin().get(record_key(slot, ballot).as_str()).and_then(|e| e.data.clone())?;
    Envelope::decode(&bytes).filter(|e| e.slot == slot)
}

/// The value of `slot` content-addressed under `digest`, when held and matching.
pub(crate) fn held_value(kv: &KvState, slot: &str, digest: &[u8; 32]) -> Option<Bytes> {
    kv.store.pin().get(value_key(slot, digest).as_str()).and_then(|e| e.data.clone())
        .filter(|v| crate::consensus::value_digest(v) == *digest)
}

/// `slot` with `%` and `/` percent-encoded, so the escaped form contains no `/` and the record prefix
/// identifies exactly one slot (review finding 8: `lock/a/<16hex>` could otherwise inject a top record
/// into `lock/a`). Injective.
pub(crate) fn escape_slot(slot: &str) -> String {
    let mut out = String::with_capacity(slot.len());
    for c in slot.chars() {
        match c {
            '%' => out.push_str("%25"),
            '/' => out.push_str("%2F"),
            c => out.push(c),
        }
    }
    out
}

pub(crate) fn slot_prefix(slot: &str) -> String {
    format!("{LIFE_PREFIX}{}/", escape_slot(slot))
}

/// The scope-index outer key of `slot`'s records (`slot_prefix` without its trailing `/`).
fn scope_of(slot: &str) -> String {
    format!("{LIFE_PREFIX}{}", escape_slot(slot))
}

pub(crate) fn sentinel_key(slot: &str) -> String {
    format!("{}s", slot_prefix(slot))
}

pub(crate) fn record_key(slot: &str, ballot: u64) -> String {
    format!("{}{ballot:016x}", slot_prefix(slot))
}

pub(crate) fn marker_key(slot: &str, lineage: u64, proposer: &NodeId) -> String {
    format!("{}end/{lineage:016x}-{:016x}", slot_prefix(slot), proposer.id_hash())
}

pub(crate) fn value_key(slot: &str, digest: &[u8; 32]) -> String {
    let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
    format!("{}v/{hex}", slot_prefix(slot))
}

/// A release marker's value: the identity it ends, and the term the collector needs — `0` permanent,
/// `1` lease, then the lease's expiry.
pub(crate) fn encode_marker(env: &Envelope) -> Bytes {
    let mut v = env.identity().to_vec();
    match env.term {
        Term::Permanent => { v.push(0); v.extend_from_slice(&0u64.to_le_bytes()); }
        Term::Lease { expires_at_ms, .. } => { v.push(1); v.extend_from_slice(&expires_at_ms.to_le_bytes()); }
    }
    Bytes::from(v)
}

/// `(identity, Some(expiry) for a lease / None for permanent)`.
pub(crate) fn decode_marker(bytes: &[u8]) -> Option<([u8; 32], Option<u64>)> {
    if bytes.len() != 41 { return None; }
    let mut id = [0u8; 32];
    id.copy_from_slice(&bytes[..32]);
    let exp = u64::from_le_bytes(bytes[33..41].try_into().ok()?);
    match bytes[32] { 0 => Some((id, None)), 1 => Some((id, Some(exp))), _ => None }
}

/// The latest decision this node holds for a slot.
#[derive(Clone, Debug)]
pub(crate) struct Top {
    pub(crate) ballot: u64,
    pub(crate) env:    Envelope,
    /// The value, resolved from the record or its content-addressed key; `None` until it arrives.
    pub(crate) value:  Option<Bytes>,
    /// Released (a marker for its identity) or its lease is past on the reader's wall clock.
    pub(crate) ended:  bool,
}

/// What this node knows of a slot.
#[derive(Clone, Debug)]
pub(crate) enum SlotView {
    /// No record key at all: a slot never decided under row A — the legacy reading applies (design §2.3).
    NoRecord,
    /// The slot has had records (its sentinel is here) but no record is held: the latest decision has
    /// not arrived here. Reads as not live; never falls back to the legacy reading.
    Unknown,
    /// The highest-ballot decision record held.
    Top(Box<Top>),
}

/// Every valid key under the slot's prefix that holds data: `(remainder, bytes)`. Remainders that are
/// not exactly a record, a marker or a value are ignored (finding 8).
fn scan(kv: &KvState, slot: &str) -> Vec<(String, Bytes)> {
    let prefix = slot_prefix(slot);
    // O(keys of this slot): the store files `consensus/life/{esc}/…` under one scope (review D3).
    mycelium_core::store::scan_scope(kv, &scope_of(slot))
        .into_iter()
        .filter_map(|(k, v)| k.strip_prefix(prefix.as_str()).map(|r| (r.to_string(), v)))
        .collect()
}

/// Exactly 16 **lowercase** hex digits — the one spelling `record_key` writes (review D7).
fn parse_hex_u64(s: &str) -> Option<u64> {
    (s.len() == 16 && s.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)))
        .then(|| u64::from_str_radix(s, 16).ok()).flatten()
}

/// Read the slot (design §2.3). `wall_now_ms` is this node's wall clock.
pub(crate) fn read_slot(kv: &KvState, slot: &str, wall_now_ms: u64) -> SlotView {
    let entries = scan(kv, slot);
    let mut any_record = false;
    let mut best: Option<(u64, Envelope)> = None;
    for (rem, bytes) in &entries {
        if rem == "s" && bytes.as_ref() == SENTINEL { any_record = true; continue; }
        let Some(ballot) = parse_hex_u64(rem) else { continue };
        any_record = true;
        let Some(env) = Envelope::decode(bytes) else { continue };
        if env.slot != slot { continue; }
        if best.as_ref().is_none_or(|(b, _)| ballot > *b) {
            best = Some((ballot, env));
        }
    }
    let Some((ballot, env)) = best else {
        return if any_record { SlotView::Unknown } else { SlotView::NoRecord };
    };
    let value = env.value.clone().or_else(|| {
        let key = value_key(slot, &env.value_digest);
        let rem = key.strip_prefix(slot_prefix(slot).as_str())?.to_string();
        entries.iter().find(|(r, _)| *r == rem)
            .map(|(_, v)| v.clone())
            .filter(|v| crate::consensus::value_digest(v) == env.value_digest)
    });
    let marker_rem = marker_key(slot, env.lineage, &env.proposer);
    let marker_rem = marker_rem.strip_prefix(slot_prefix(slot).as_str()).unwrap_or_default().to_string();
    let released = entries.iter()
        .find(|(r, _)| *r == marker_rem)
        .and_then(|(_, v)| decode_marker(v))
        .is_some_and(|(id, _)| id == env.identity());
    let lapsed = env.expires_at_ms().is_some_and(|exp| wall_now_ms > exp);
    SlotView::Top(Box::new(Top { ballot, ended: released || lapsed, env, value }))
}

/// Every decision record this node holds for `slot` — `(ballot, envelope)`, the envelope's value resolved from
/// the content-addressed key when the record stripped it (and left out when the value has not arrived). What a
/// migration resolves a digest-only acceptance from (`ConsensusEngine::resolve_envelope_by_digest`).
pub(crate) fn records_with_values(kv: &KvState, slot: &str) -> Vec<(u64, Envelope)> {
    let entries = scan(kv, slot);
    let prefix = slot_prefix(slot);
    let mut out = Vec::new();
    for (rem, bytes) in &entries {
        let Some(ballot) = parse_hex_u64(rem) else { continue };
        let Some(mut env) = Envelope::decode(bytes) else { continue };
        if env.slot != slot { continue; }
        if env.value.is_none() {
            let key = value_key(slot, &env.value_digest);
            let Some(vrem) = key.strip_prefix(prefix.as_str()) else { continue };
            match entries.iter().find(|(r, _)| r == vrem).map(|(_, v)| v.clone())
                .filter(|v| crate::consensus::value_digest(v) == env.value_digest) {
                Some(v) => env.value = Some(v),
                None => continue,
            }
        }
        out.push((ballot, env));
    }
    out
}

/// Every slot that has decision-record keys on this node, with the remainders under it — for the
/// record collector. Sorted by slot (review round 3, finding 6: replay must select the same slots).
pub(crate) fn slots_with_records(kv: &KvState) -> Vec<String> {
    let mut slots: Vec<String> = mycelium_core::store::scopes_under(kv, LIFE_PREFIX)
        .into_iter()
        .filter_map(|outer| unescape_slot(outer.strip_prefix(LIFE_PREFIX)?))
        .collect();
    slots.sort();
    slots.dedup();
    slots
}

fn unescape_slot(esc: &str) -> Option<String> {
    let mut out = String::with_capacity(esc.len());
    let mut chars = esc.chars();
    while let Some(c) = chars.next() {
        if c == '%' {
            let code: String = chars.by_ref().take(2).collect();
            match code.as_str() { "25" => out.push('%'), "2F" => out.push('/'), _ => return None }
        } else {
            out.push(c);
        }
    }
    Some(out)
}

/// What the record collector may do with one slot (design §8): tombstone the decision records below
/// the top (the sweep then removes them), their content-addressed values unless the top shares one, and
/// **lease** markers whose expiry plus the drift bound has passed and whose lineage is not the top's.
/// Never the top record, the sentinel, a permanent marker or a marker of the top's lineage. Keys come
/// back **sorted**, so the writes are replay-deterministic (review D7).
pub(crate) struct Collectable {
    pub(crate) dead_keys: Vec<String>,
}

pub(crate) fn collectable(kv: &KvState, slot: &str, wall_now_ms: u64, drift_ms: u64) -> Option<Collectable> {
    let SlotView::Top(top) = read_slot(kv, slot, wall_now_ms) else { return None };
    let prefix = slot_prefix(slot);
    let top_marker = marker_key(slot, top.env.lineage, &top.env.proposer);
    let mut dead_keys = Vec::new();
    for (rem, bytes) in scan(kv, slot) {
        if let Some(b) = parse_hex_u64(&rem) {
            if b < top.ballot {
                if let Some(env) = Envelope::decode(&bytes)
                    && env.value.is_none() && env.value_digest != top.env.value_digest {
                        dead_keys.push(value_key(slot, &env.value_digest));
                    }
                dead_keys.push(format!("{prefix}{rem}"));
            }
        } else if rem.starts_with("end/")
            && let Some((_, Some(exp))) = decode_marker(&bytes)
            && wall_now_ms > exp.saturating_add(drift_ms)
            && format!("{prefix}{rem}") != top_marker {
                dead_keys.push(format!("{prefix}{rem}"));
            }
    }
    dead_keys.sort();
    dead_keys.dedup();
    Some(Collectable { dead_keys })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn nid(p: u16) -> NodeId { NodeId::new("127.0.0.1", p).unwrap() }

    #[test]
    fn an_envelope_round_trips_and_binds_its_value() {
        let e = Envelope::new("lock/x", Bytes::from_static(b"v"), Term::Lease { ms: 5, expires_at_ms: 9 }, 3, nid(1), 7);
        assert_eq!(Envelope::decode(&e.encode()), Some(e.clone()));
        let mut bad = e.clone();
        bad.value = Some(Bytes::from_static(b"w"));
        assert_eq!(Envelope::decode(&bad.encode()), None, "a value that does not match its digest");
        assert_eq!(Envelope::decode(b"v"), None);
    }

    /// Review finding 8: an escaped slot contains no `/`, so `lock/a/<16hex>` is a different prefix
    /// from `lock/a`'s, and the escaping is injective.
    #[test]
    fn slot_escaping_separates_nested_slot_names() {
        assert_eq!(escape_slot("lock/a"), "lock%2Fa");
        assert!(!slot_prefix("lock/a/0000000000000009").starts_with(&slot_prefix("lock/a")));
        assert_ne!(escape_slot("a%2Fb"), escape_slot("a/b"));
        assert_eq!(unescape_slot(&escape_slot("x/%y")).as_deref(), Some("x/%y"));
    }

    #[test]
    fn a_marker_round_trips() {
        let e = Envelope::new("s", Bytes::from_static(b"v"), Term::Permanent, 1, nid(1), 1);
        assert_eq!(decode_marker(&encode_marker(&e)), Some((e.identity(), None)));
        let l = Envelope::new("s", Bytes::from_static(b"v"), Term::Lease { ms: 1, expires_at_ms: 77 }, 1, nid(1), 1);
        assert_eq!(decode_marker(&encode_marker(&l)), Some((l.identity(), Some(77))));
    }

    fn lease(exp: u64) -> Term { Term::Lease { ms: 1_000, expires_at_ms: exp } }

    /// #1133: the split predicate. Seen failing first against a stub returning `None` (every `Some` assertion).
    #[test]
    fn split_against_finds_a_live_record_of_another_value_below_and_nothing_honest() {
        use Liveness::Live;
        let x = Envelope::new("s", Bytes::from_static(b"x"), Term::Permanent, 1, nid(1), 1);
        let y = Envelope::new("s", Bytes::from_static(b"y"), Term::Permanent, 2, nid(2), 2);
        assert_eq!(split_against((1, &x), (2, &y), false, 0, 0), Some((PairVerdict::AboveLive, Live)));
        assert_eq!(split_against((1, &x), (2, &y), true, 0, 0), None, "a released lower record");
        assert_eq!(split_against((2, &y), (1, &x), false, 0, 0), None, "the pair is ordered by the caller");
        // A renewal (same identity, new token and window) and an adoption (the same envelope) are one decision.
        let renewal = Envelope { token: 9, term: lease(50), ..x.clone() };
        assert_eq!(split_against((1, &x), (2, &renewal), false, 0, 0), None);
        assert_eq!(split_against((1, &x), (5, &x), false, 0, 0), None);
        // The same value under another proposer and lineage (a legacy wrap by another carrier) is not a split.
        let wrapped = Envelope::wrap_legacy("s", Bytes::from_static(b"x"), Term::Permanent, nid(3), 4, 3);
        assert_eq!(split_against((1, &x), (3, &wrapped), false, 0, 0), Some((PairVerdict::SameValueOtherIdentity, Live)));
        // Equal ballots: another envelope is a split; the same decision is not.
        assert_eq!(split_against((4, &x), (4, &y), false, 0, 0), Some((PairVerdict::SameBallot, Live)));
        assert_eq!(split_against((4, &x), (4, &x.without_value()), false, 0, 0), None);
    }

    /// N5, the three-way lease rule (the plan lead's decision in round 1 of #1138), with `t` this node's arrival time of
    /// the higher record and `d` the drift bound:
    /// - **live** only when `t + d < expiry` — the first live point is `expiry = t + d + 1`;
    /// - **lapsed** only when `t − d > expiry` — the first lapsed point is `expiry = t − d − 1`;
    /// - the **window** between, both ends included (`t − d` and `t + d`): reported, never confirmed.
    ///
    /// An honest handoff is never live (the successor's arrival is at most `d` behind the expiry); a plant over a lease
    /// with less than `d` left is in the window, not silent. Seen failing first against round 0's two-way rule (`t + d
    /// < expiry` or nothing): the window's points read `None`, and `t − d − 1 … t + d` were not told apart.
    #[test]
    fn the_lease_rule_is_live_lapsed_or_undeterminable_by_this_nodes_arrival_time_and_the_drift_bound() {
        let (t, d) = (10_000u64, 500u64);
        let y = Envelope::new("s", Bytes::from_static(b"y"), Term::Permanent, 2, nid(2), 2);
        let at = |exp| Envelope::new("s", Bytes::from_static(b"x"), lease(exp), 1, nid(1), 1);
        let v = |exp| split_against((1, &at(exp)), (2, &y), false, t, d);
        assert_eq!(v(t + d + 1), Some((PairVerdict::AboveLive, Liveness::Live)), "live: more than d left at arrival");
        assert_eq!(v(t + d), Some((PairVerdict::AboveLive, Liveness::Window)), "the window's upper end");
        assert_eq!(v(t), Some((PairVerdict::AboveLive, Liveness::Window)));
        assert_eq!(v(t - d), Some((PairVerdict::AboveLive, Liveness::Window)), "the window's lower end");
        assert_eq!(v(t - d - 1), None, "lapsed by more than d at arrival: an honest handoff");
        // A clock lagging past the bound can still make an honest handoff read live — the clock assumption broken, not a
        // lie (the expected trip each row's drift and future-stamp fields name).
        // A leader re-elected right after its own lease lapsed: the same value, a fresh lineage — nothing, even in the window.
        let reelected = Envelope::new("s", Bytes::from_static(b"x"), lease(t + 60_000), 2, nid(1), 2);
        assert_eq!(split_against((1, &at(t)), (2, &reelected), false, t, d), None);
        assert_eq!(split_against((1, &at(t + d + 1)), (2, &reelected), false, t, d),
            Some((PairVerdict::SameValueOtherIdentity, Liveness::Live)), "a live lower record of the same value under another identity");
    }

    /// N8: a content-addressed record and its inline copy are one envelope — one decision digest, the same decision.
    #[test]
    fn a_content_addressed_record_and_its_inline_copy_are_one_envelope() {
        let big = Envelope::new("s", Bytes::from(vec![3u8; LIFE_VALUE_CAP + 1]), Term::Permanent, 1, nid(1), 1);
        let (stored, _) = big.stored();
        let stripped = Envelope::decode(&stored).expect("the stored form decodes");
        assert!(stripped.value.is_none());
        assert!(stripped.same_decision(&big));
        assert_eq!(stripped.decision_digest(), big.decision_digest());
        assert_eq!(split_against((1, &stripped), (1, &big), false, 0, 0), None);
    }

    /// L4 (#1138 round 1): a slot a member has grown to many records costs its key scan and at most `cap` decodes —
    /// the highest `cap` ballots, still returned highest first. Seen failing first against round 0's scan, which decoded
    /// every record (200) before truncating.
    #[test]
    fn a_slot_scan_decodes_only_the_highest_records() {
        let kv = test_kv(0);
        for b in 1..=200u64 {
            let e = Envelope::new("grown", Bytes::from(b.to_le_bytes().to_vec()), Term::Permanent, b, nid(1), b);
            crate::store::apply_and_notify(&kv, &crate::framing::GossipUpdate {
                nonce: b, sender: 1, ttl: 1, is_tombstone: false, timestamp: b, key: std::sync::Arc::from(record_key("grown", b).as_str()), value: e.encode(),
            });
        }
        SLOT_RECORD_DECODES.with(|c| c.set(0));
        let scan = slot_records(&kv, "grown", 64);
        assert_eq!(SLOT_RECORD_DECODES.with(|c| c.get()), 64, "decoded past the cap");
        assert_eq!(scan.truncated, 136);
        let ballots: Vec<u64> = scan.records.iter().map(|r| r.0).collect();
        assert_eq!(ballots, (137..=200).rev().collect::<Vec<u64>>(), "the 64 highest, highest first");
    }

    #[test]
    fn a_life_key_parses_to_its_slot_and_kind() {
        assert_eq!(parse_life_key(&record_key("lock/a", 7)), Some(LifeKey::Record { slot: "lock/a".into(), ballot: 7 }));
        assert_eq!(parse_life_key(&marker_key("lock/a", 7, &nid(1))), Some(LifeKey::Marker { slot: "lock/a".into() }));
        assert_eq!(parse_life_key(&sentinel_key("lock/a")), Some(LifeKey::Other));
        assert_eq!(parse_life_key("consensus/other"), None);
    }

    #[test]
    fn a_large_value_is_stored_content_addressed() {
        let big = Bytes::from(vec![7u8; LIFE_VALUE_CAP + 1]);
        let e = Envelope::new("s", big.clone(), Term::Permanent, 1, nid(1), 1);
        let (rec, external) = e.stored();
        assert_eq!(external, Some(big));
        assert_eq!(Envelope::decode(&rec).and_then(|r| r.value), None);
    }
}
