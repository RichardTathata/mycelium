//! The **decision trace** core — `docs/plans/guarantees-and-rule-catalogue.md`, increment I4 (G7, G8).
//!
//! A [`DecisionRecord`] says what one evaluation of a catalogued rule ([`crate::rule`]) decided, from
//! values the code **already produced**: the rule and its revision, the build and configuration the node
//! ran under, the node and its incarnation, a local sequence number, the target, the trigger and the
//! record it followed from *when known*, the inputs it read (bounded, with age and provenance), how
//! confident its view was, the outcome and its typed reason, a reference to the effect, and what this
//! record could not say. A [`DecisionSink`] keeps a bounded number of them without ever blocking the
//! decision that produced one.
//!
//! # The trace changes no decision (G7)
//!
//! This module is a leaf: it reads no clock, draws no random number, touches no network, advances no
//! HLC and makes no authority decision. A record's `at_ms` is the time the decision point already held
//! (the HLC or decision clock it used); the sink assigns only its own sequence number from a local
//! counter. The sink's one lock is its own, taken with `try_lock` — a contended sink **drops** the
//! record and counts the drop rather than waiting, so a decision point never serialises under it, and a
//! decision point must hold **no subsystem lock** while it records (the record is built from values
//! copied out of the decision, after the lock is released). The sink is bounded by count **and** by
//! bytes; at either bound the newest record is dropped and counted, never the oldest evicted, so a trace
//! is a prefix of what happened plus the number of records it did not keep.
//!
//! # Coverage is stated, never implied (G8)
//!
//! A rule is instrumented, catalogue-only or unsupported (`rule::TracePolicy`); a sink that was never
//! attached is not an empty trace. A replay bundle carries the trace as [`DECISION_ATTACHMENT`]; a
//! bundle without it means *trace unavailable*, never *no decisions*. The [`SinkStats`] travel with the
//! records so a reader knows how many were dropped and how many inputs were cut.
//!
//! # Off by default
//!
//! Nothing here runs unless a decision point is handed an `Arc<DecisionSink>`; the pilot (I5) is the
//! first to take one. Bytes are an **estimate** — the retained text plus a fixed overhead per record and
//! per input ([`RECORD_OVERHEAD_BYTES`], [`INPUT_OVERHEAD_BYTES`]) — so the bound is on what the sink
//! holds, not on the size of a serialised export, which adds its own framing.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock, TryLockError, Weak};

use tokio::sync::mpsc::{Receiver, Sender};

use serde::Serialize;

pub use crate::rule::OutcomeKind;

/// The file name a replay bundle gives the decision trace (one JSON record per line). Absent from a
/// bundle ⇒ *trace unavailable*, never *no decisions* (G8).
pub const DECISION_ATTACHMENT: &str = "decisions.jsonl";

/// The schema id of a serialised record; a change to the record's shape is a new one.
pub const RECORD_SCHEMA: &str = "mycelium.decision/1";

/// Fixed per-record cost in the byte estimate, beside the text it carries.
pub const RECORD_OVERHEAD_BYTES: usize = 96;
/// Fixed per-input cost in the byte estimate.
pub const INPUT_OVERHEAD_BYTES: usize = 32;

/// How long one record stands for the decisions like it ([`DecisionSink::record_repeating`]).
pub const REPEAT_WINDOW_NS: u64 = 60_000_000_000;
/// How soon a kind of repeating decision is tried again when the sink could not keep its record.
const REPEAT_RETRY_NS: u64 = 1_000_000_000;
/// How many kinds of repeating decision a sink tells apart at once.
pub const REPEAT_KEYS: usize = 64;
/// How much of a stranger's text a repeating record keeps of its target, and of what it is about.
pub const REPEAT_TEXT_BYTES: usize = 64;

/// `text`, cut at a character to at most [`REPEAT_TEXT_BYTES`].
pub(crate) fn cut(text: &str) -> &str {
    let mut end = text.len().min(REPEAT_TEXT_BYTES);
    while !text.is_char_boundary(end) { end -= 1; }
    &text[..end]
}

/// What makes one repeating decision like another. The texts are cut before they are compared, so two that differ only
/// past the cut count as one.
#[derive(Clone, Copy, Debug)]
pub struct RepeatKey<'a> {
    pub rule: &'static str,
    pub reason: &'static str,
    pub target: &'a str,
    /// What else tells them apart: a signal's scope.
    pub about: &'a str,
}

/// How many decisions of one kind followed its last record without one of their own ([`DecisionSink::repeats`]).
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Repeats {
    /// The `seq` of the record that stands for them; `None` where the sink had no room for one.
    pub seq: Option<u64>,
    pub rule: &'static str,
    pub reason: &'static str,
    pub target: String,
    pub about: String,
    pub followed: u64,
}

/// One kind of repeating decision (lock-order row 104).
struct RepeatKind {
    rule: &'static str,
    reason: &'static str,
    target: String,
    about: String,
    count: Arc<RepeatCount>,
}

/// Shared with the one who makes the kind's record, who ends it without taking the lock again.
struct RepeatCount {
    /// The record's `seq`, 0 while there is none.
    seq: AtomicU64,
    followed: AtomicU64,
    until_ns: AtomicU64,
}

impl RepeatKind {
    fn is_like(&self, key: &RepeatKey<'_>) -> bool {
        self.rule == key.rule && self.reason == key.reason && self.target == key.target && self.about == key.about
    }
}

/// How confident the view a decision read was — stated by the decision point from what it already
/// knew (a governor's `ViewConfidence`, a gossiped read's staleness), never computed here.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ViewStatus {
    /// The decision point judged its view fresh enough to act on.
    Confident,
    /// The view was older than the decision point's own bound.
    Stale,
    /// The view was known to be missing peers or entries.
    Partial,
    /// The decision point does not assess its view.
    Unknown,
}

/// Where an input's value came from, as the decision point knows it.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Provenance {
    /// This node's own state, read atomically.
    Local,
    /// A gossiped value: another node wrote it, anti-entropy carried it, it may be stale.
    Gossiped,
    /// Configuration, read at start.
    Configured,
    /// A value a caller supplied with the trigger (a request body, a frame).
    Supplied,
    /// Sampled from the host (a resource probe) at the decision.
    Sampled,
}

/// One input a decision read, as the decision point already had it. `value` is a bounded rendering,
/// cut at [`SinkConfig::max_input_bytes`] and flagged when it was.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct InputSnapshot {
    /// The source named in the rule's descriptor (`Input::source`), so a reader can join them.
    pub source: String,
    /// A rendering of what was read — a key, a count, a hash, a short literal; never a payload.
    pub value: String,
    /// How old the value was at the decision, if the decision point knows (from the HLC it already read).
    pub age_ms: Option<u64>,
    pub provenance: Provenance,
    /// `true` when `value` was cut to the sink's bound.
    pub truncated: bool,
}

impl InputSnapshot {
    pub fn new(source: impl Into<String>, value: impl Into<String>, provenance: Provenance) -> Self {
        InputSnapshot { source: source.into(), value: value.into(), age_ms: None, provenance, truncated: false }
    }
    pub fn aged(mut self, age_ms: u64) -> Self { self.age_ms = Some(age_ms); self }
}

/// What a record could not say. A reader treats every `true` as *unknown*, never as *none*.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Completeness {
    /// At least one input's value was cut to the bound.
    pub inputs_truncated: bool,
    /// Inputs the decision point chose not to render (`inputs_dropped` of them), for size.
    pub inputs_dropped: u32,
    /// The decision followed from a record this node did not keep or could not identify.
    pub parent_unknown: bool,
    /// The decision's effect could not be referenced (it had not happened yet, or has no id).
    pub effect_unreferenced: bool,
}

/// The profile the node ran under when it decided (G12): both the name and the revision, so a reader
/// knows which guarantee set was required of the node that decided.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ProfileStamp {
    pub name: String,
    pub revision: u32,
}

/// One evaluation of a catalogued rule, as it already happened.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct DecisionRecord {
    pub schema: &'static str,
    /// The rule's stable id and semantic revision (`rule::RuleDescriptor::{id, revision}`).
    pub rule: String,
    pub rule_revision: u32,
    /// A digest or version of the build that decided (the caller's `CARGO_PKG_VERSION`, a git commit).
    pub build: String,
    /// The configuration digest the startup report was computed over (G13), when the node has one.
    pub config_digest: Option<String>,
    pub profile: Option<ProfileStamp>,
    /// The deciding node, as it names itself.
    pub node: String,
    /// The node's incarnation: a start counter or a start time the node already holds.
    pub incarnation: u64,
    /// Assigned by the sink: strictly increasing per sink, gaps where records were dropped.
    pub seq: u64,
    /// The time the decision point already held when it decided (its HLC or decision clock, ms).
    pub at_ms: Option<u64>,
    /// What the decision was about: a capability, a key, a peer, a request id.
    pub target: Option<String>,
    /// What caused the evaluation — the descriptor's `trigger`, instantiated (a round number, a frame kind).
    pub trigger: String,
    /// The `seq` of the record this one followed from, when the decision point knows it.
    pub parent_seq: Option<u64>,
    /// The id that groups the records of one run, carried from the envelope that started the work and minted by no
    /// record (adopter-surface X4). One key segment. Absent on a decision no run started.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub correlation: Option<String>,
    /// The content hash (lowercase hex SHA-256) of the record this decision depends on, across nodes and files —
    /// the hash an evidence record's `journal_sha256` cites, or the hash of a trace line. `parent_seq` is the chain
    /// within one sink; this is the chain across the fleet. Absent on a root.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
    pub inputs: Vec<InputSnapshot>,
    pub view: ViewStatus,
    pub outcome: OutcomeKind,
    /// One of the descriptor's typed reason codes for `outcome` — never free text.
    pub reason: String,
    /// A reference to what the decision caused: a key written, an install token, a frame id.
    pub effect: Option<String>,
    pub completeness: Completeness,
}

impl DecisionRecord {
    /// A record with every field a decision point must supply; the rest default to *unknown* and
    /// are set by the builder methods. `seq` is assigned when the sink keeps it.
    pub fn new(rule: &str, rule_revision: u32, trigger: impl Into<String>, outcome: OutcomeKind, reason: &str) -> Self {
        DecisionRecord {
            schema: RECORD_SCHEMA,
            rule: rule.into(),
            rule_revision,
            build: String::new(),
            config_digest: None,
            profile: None,
            node: String::new(),
            incarnation: 0,
            seq: 0,
            at_ms: None,
            target: None,
            trigger: trigger.into(),
            parent_seq: None,
            correlation: None,
            parent: None,
            inputs: Vec::new(),
            view: ViewStatus::Unknown,
            outcome,
            reason: reason.into(),
            effect: None,
            completeness: Completeness { parent_unknown: true, effect_unreferenced: true, ..Default::default() },
        }
    }

    pub fn node(mut self, node: impl Into<String>, incarnation: u64) -> Self { self.node = node.into(); self.incarnation = incarnation; self }
    pub fn build(mut self, build: impl Into<String>) -> Self { self.build = build.into(); self }
    pub fn config_digest(mut self, digest: impl Into<String>) -> Self { self.config_digest = Some(digest.into()); self }
    pub fn profile(mut self, name: impl Into<String>, revision: u32) -> Self { self.profile = Some(ProfileStamp { name: name.into(), revision }); self }
    /// The time the decision point already held — never read here.
    pub fn at(mut self, at_ms: u64) -> Self { self.at_ms = Some(at_ms); self }
    pub fn target(mut self, target: impl Into<String>) -> Self { self.target = Some(target.into()); self }
    pub fn parent(mut self, seq: u64) -> Self { self.parent_seq = Some(seq); self.completeness.parent_unknown = false; self }
    /// The run this decision belongs to (X4): the `correlation` the work's envelope carried, never one minted here.
    pub fn correlation(mut self, id: impl Into<String>) -> Self { self.correlation = Some(id.into()); self }
    /// The record this decision depends on, by content hash (X4) — across sinks and nodes, unlike `parent_seq`.
    pub fn parent_hash(mut self, hex: impl Into<String>) -> Self { self.parent = Some(hex.into()); self }
    /// A decision with no parent by nature (a tick, a first trigger) — distinct from one not kept.
    pub fn no_parent(mut self) -> Self { self.completeness.parent_unknown = false; self }
    pub fn input(mut self, input: InputSnapshot) -> Self { self.inputs.push(input); self }
    pub fn inputs_dropped(mut self, n: u32) -> Self { self.completeness.inputs_dropped = n; self }
    pub fn view(mut self, view: ViewStatus) -> Self { self.view = view; self }
    pub fn effect(mut self, effect: impl Into<String>) -> Self { self.effect = Some(effect.into()); self.completeness.effect_unreferenced = false; self }
    /// A decision with no effect by nature (a refusal, no action) — distinct from one unreferenced.
    pub fn no_effect(mut self) -> Self { self.completeness.effect_unreferenced = false; self }

    /// This record as one JSON line (no newline) — the form a sink writes and a reader hashes (X4).
    pub fn to_string_line(&self) -> String {
        serde_json::to_string(self).unwrap_or_default()
    }

    /// The sink's byte estimate for this record: its text plus the fixed overheads.
    pub fn approx_bytes(&self) -> usize {
        RECORD_OVERHEAD_BYTES
            + self.rule.len() + self.build.len() + self.node.len() + self.trigger.len() + self.reason.len()
            + self.config_digest.as_ref().map_or(0, String::len)
            + self.profile.as_ref().map_or(0, |p| p.name.len())
            + self.target.as_ref().map_or(0, String::len)
            + self.effect.as_ref().map_or(0, String::len)
            + self.correlation.as_ref().map_or(0, String::len)
            + self.parent.as_ref().map_or(0, String::len)
            + self.inputs.iter().map(|i| INPUT_OVERHEAD_BYTES + i.source.len() + i.value.len()).sum::<usize>()
    }
}

/// The sink's bounds. Defaults: 4096 records, 1 MiB, 256 bytes per input value.
///
/// `#[non_exhaustive]` since 3.0.0, so a setting added later breaks no caller: outside this crate, start from
/// `SinkConfig::default()` and assign what differs (`docs/guide/deprecations.md` §266).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct SinkConfig {
    pub max_records: usize,
    pub max_bytes: usize,
    pub max_input_bytes: usize,
}

impl Default for SinkConfig {
    fn default() -> Self { SinkConfig { max_records: 4096, max_bytes: 1 << 20, max_input_bytes: 256 } }
}

/// Why the sink did not keep a record. Every variant is counted in [`SinkStats`].
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dropped {
    /// The record count bound was reached.
    Full,
    /// The byte bound would be exceeded.
    Bytes,
    /// Another holder had the sink's lock; the record was not waited for.
    Contended,
    /// One record larger than the whole byte bound.
    Oversized,
    /// It is like one already kept, which counts it.
    Repeated,
    /// A repeating decision of a new kind, and the sink holds as many of those as it may.
    NoRoomToRepeat,
}

/// The sink's counters — they travel with an export so a reader knows what the trace is missing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct SinkStats {
    pub recorded: u64,
    pub dropped_full: u64,
    pub dropped_bytes: u64,
    pub dropped_contended: u64,
    pub dropped_oversized: u64,
    /// Repeating decisions counted with one like them ([`DecisionSink::repeats`]). Neither these nor the next two are in
    /// [`DecisionSink::dropped`]: whoever can cause them would else decide how much the trace seems to lack.
    pub repeated: u64,
    /// Repeating decisions of a kind there was no room to tell apart.
    pub repeat_no_room: u64,
    /// Repeating decisions that were not counted with their kind, since another thread was counting.
    pub repeat_contended: u64,
    /// Input values cut to the bound, across all kept records.
    pub inputs_truncated: u64,
    /// Records currently held.
    pub held: usize,
    pub held_bytes: usize,
}

struct Ring {
    records: VecDeque<DecisionRecord>,
    bytes: usize,
}

/// A bounded, nonblocking store of decision records (lock-order row 53). One per node, or one per
/// recording; shared as `Arc<DecisionSink>` with every decision point that is instrumented.
pub struct DecisionSink {
    cfg: SinkConfig,
    ring: Mutex<Ring>,
    /// The kinds of repeating decision told apart now, at most [`REPEAT_KEYS`]; they outlive a `drain`. A lock of its own
    /// (lock-order row 104): the ring's is taken only where a record is due, or others could make [`record`](Self::record)
    /// lose decisions by repeating theirs.
    repeats: Mutex<Vec<RepeatKind>>,
    /// How many of the ring's records are of repeating decisions, and of those being made.
    repeating_held: AtomicU64,
    seq: AtomicU64,
    recorded: AtomicU64,
    dropped_full: AtomicU64,
    dropped_bytes: AtomicU64,
    dropped_contended: AtomicU64,
    dropped_oversized: AtomicU64,
    repeated: AtomicU64,
    repeat_no_room: AtomicU64,
    repeat_contended: AtomicU64,
    inputs_truncated: AtomicU64,
    /// A copy of every record kept, for one reader per [`TapSlot`] that must never take the ring's lock
    /// (adopter-surface Y4: the span collector's channel, and the gateway's by-hash record index's [`TapRing`]).
    /// Lock-order row 72: read by `record` with `try_read` **before** the ring's lock and released before it, written
    /// only by [`tap`](Self::tap) and [`tap_ring`](Self::tap_ring); never taken under the ring's lock. The collector's
    /// send is a plain `try_send`, not a seam choice: whether a reader kept up changes no decision (the ring keeps the
    /// record either way), so a recording made with a reader replays identically without one
    /// (`scripts/sim-seams-baseline.txt`).
    tap: RwLock<Taps>,
    tap_dropped: [AtomicU64; TAP_SLOTS],
}

#[derive(Clone, Default)]
struct Taps {
    collector: Option<Sender<DecisionRecord>>,
    index: Option<Weak<TapRing>>,
}

/// A bounded ring a sink pushes a copy of each kept record into, **dropping the oldest** past its bounds — for a reader
/// that wants the newest records whenever it looks, not the first ones since it last looked (the gateway's by-hash
/// index, #692's confirmation round). Bounded by count **and** by the records' byte estimate
/// ([`DecisionRecord::approx_bytes`]). Its one lock (lock-order row 74) is taken by `record` with `try_lock` only,
/// after the ring's lock is released — a contended push drops the newest copy and counts it, never waits — and by the
/// reader only to swap the held copies out ([`take`](Self::take)), O(1).
pub struct TapRing {
    max_records: usize,
    max_bytes: usize,
    inner: Mutex<Ring>,
    evicted: AtomicU64,
}

impl TapRing {
    fn push(&self, rec: DecisionRecord) -> bool {
        let Ok(mut r) = self.inner.try_lock() else { return false };
        r.bytes += rec.approx_bytes();
        r.records.push_back(rec);
        while r.records.len() > self.max_records || (r.bytes > self.max_bytes && r.records.len() > 1) {
            let Some(old) = r.records.pop_front() else { break };
            r.bytes = r.bytes.saturating_sub(old.approx_bytes());
            self.evicted.fetch_add(1, Ordering::Relaxed);
        }
        true
    }

    /// Every copy held, oldest first, leaving the ring empty.
    pub fn take(&self) -> Vec<DecisionRecord> {
        let mut r = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        r.bytes = 0;
        std::mem::take(&mut r.records).into()
    }

    /// Copies let go, oldest first, to keep within the bounds.
    pub fn evicted(&self) -> u64 {
        self.evicted.load(Ordering::Relaxed)
    }
}

/// How many taps a sink has: one per [`TapSlot`].
const TAP_SLOTS: usize = 2;

/// Which reader a tap is for — each slot has one live reader at most, and its own drop count.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TapSlot {
    /// The span collector's (`mycelium::span_export::SpanCollector`); [`DecisionSink::tap`] takes it.
    Collector,
    /// The gateway's by-hash record index (`GET /gateway/records/decision/{sha256}`); [`DecisionSink::tap_ring`]
    /// takes it.
    RecordIndex,
}

impl TapSlot {
    fn index(self) -> usize {
        match self {
            TapSlot::Collector => 0,
            TapSlot::RecordIndex => 1,
        }
    }
}

/// The most copies a tap can hold waiting — [`DecisionSink::tap`] clamps its capacity to `1..=MAX_TAP_CAPACITY`.
pub const MAX_TAP_CAPACITY: usize = 1 << 16;

/// Every record a sink has dropped, by reason — read from its counters alone, never under the ring's lock.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct DropCounts {
    pub full: u64,
    pub bytes: u64,
    pub contended: u64,
    pub oversized: u64,
}

impl DropCounts {
    /// What was dropped after `earlier`.
    pub fn since(&self, earlier: &DropCounts) -> DropCounts {
        DropCounts {
            full: self.full.saturating_sub(earlier.full),
            bytes: self.bytes.saturating_sub(earlier.bytes),
            contended: self.contended.saturating_sub(earlier.contended),
            oversized: self.oversized.saturating_sub(earlier.oversized),
        }
    }
    pub fn total(&self) -> u64 {
        self.full + self.bytes + self.contended + self.oversized
    }
}

/// [`DecisionSink::tap`] is held by a reader that is still there.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AlreadyTapped;

impl std::fmt::Display for AlreadyTapped {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("the decision sink is already tapped by a live reader")
    }
}

impl std::error::Error for AlreadyTapped {}

impl std::fmt::Debug for DecisionSink {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DecisionSink").field("cfg", &self.cfg).field("stats", &self.stats()).finish()
    }
}

impl Default for DecisionSink {
    fn default() -> Self { Self::new(SinkConfig::default()) }
}

impl DecisionSink {
    pub fn new(cfg: SinkConfig) -> Self {
        DecisionSink {
            cfg,
            ring: Mutex::new(Ring { records: VecDeque::new(), bytes: 0 }),
            repeats: Mutex::new(Vec::new()),
            repeating_held: AtomicU64::new(0),
            seq: AtomicU64::new(0),
            recorded: AtomicU64::new(0),
            dropped_full: AtomicU64::new(0),
            dropped_bytes: AtomicU64::new(0),
            dropped_contended: AtomicU64::new(0),
            dropped_oversized: AtomicU64::new(0),
            repeated: AtomicU64::new(0),
            repeat_no_room: AtomicU64::new(0),
            repeat_contended: AtomicU64::new(0),
            inputs_truncated: AtomicU64::new(0),
            tap: RwLock::new(Taps::default()),
            tap_dropped: [AtomicU64::new(0), AtomicU64::new(0)],
        }
    }

    pub fn config(&self) -> SinkConfig { self.cfg }

    /// Keep a record, or say why not — without waiting. Input values are cut to the bound here, so a
    /// decision point hands over what it has and the sink keeps it affordable. Returns the sequence
    /// number the record was kept under, which a later record may cite as its parent.
    pub fn record(&self, rec: DecisionRecord) -> Result<u64, Dropped> {
        self.keep(rec).inspect_err(|why| {
            let counter = match why {
                Dropped::Full => &self.dropped_full,
                Dropped::Bytes => &self.dropped_bytes,
                Dropped::Oversized => &self.dropped_oversized,
                _ => &self.dropped_contended,
            };
            counter.fetch_add(1, Ordering::Relaxed);
        })
    }

    /// [`record`](Self::record), for a decision that others can cause as often as they like: **one record for each
    /// `key` in [`REPEAT_WINDOW_NS`]**, and a count of those that followed it ([`repeats`](Self::repeats)). `build` runs
    /// only where a record is made; the first of a new window says how many the last one stood for.
    ///
    /// Nobody can fill the trace with them, or keep other decisions out of it. At most [`REPEAT_KEYS`] kinds are told apart
    /// at once, and at most a sixteenth of `max_records` are held until the next [`drain`](Self::drain); after that a known
    /// kind is still counted, and a new one only in `repeat_no_room`. The ring's lock is taken only where a record is due.
    /// One that the ring could not keep is counted with its kind, and tried again a second later.
    /// `now_ns` is the caller's monotonic clock: this module reads none.
    pub fn record_repeating(&self, key: RepeatKey<'_>, now_ns: u64, build: impl FnOnce() -> DecisionRecord) -> Result<u64, Dropped> {
        let (count, before) = self.repeat_due(RepeatKey { target: cut(key.target), about: cut(key.about), ..key }, now_ns)?;
        let mut rec = build();
        if before > 0 {
            rec = rec.input(InputSnapshot::new("decisions like this one that the last record stood for", before.to_string(), Provenance::Local));
        }
        match self.keep(rec) {
            Ok(seq) => {
                count.seq.store(seq, Ordering::Relaxed);
                Ok(seq)
            }
            Err(why) => {
                count.followed.fetch_add(before + 1, Ordering::Relaxed);
                count.until_ns.store(now_ns.saturating_add(REPEAT_RETRY_NS), Ordering::Relaxed);
                self.repeated.fetch_add(1, Ordering::Relaxed);
                // A drain in between has set it to 0 already.
                let _ = self.repeating_held.fetch_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_sub(1));
                Err(why)
            }
        }
    }

    /// The count of the key's kind, and what its last record stood for, if a record is due; the window is the caller's from
    /// then on. Else the decision is counted here.
    fn repeat_due(&self, key: RepeatKey<'_>, now_ns: u64) -> Result<(Arc<RepeatCount>, u64), Dropped> {
        let Ok(mut kinds) = self.repeats.try_lock() else {
            self.repeat_contended.fetch_add(1, Ordering::Relaxed);
            return Err(Dropped::Contended);
        };
        let may_keep = self.repeating_held.load(Ordering::Relaxed) < (self.cfg.max_records as u64 / 16).max(1);
        let ended = |k: &RepeatKind| now_ns >= k.count.until_ns.load(Ordering::Relaxed);
        let window_end = now_ns.saturating_add(REPEAT_WINDOW_NS);
        if let Some(k) = kinds.iter().find(|k| k.is_like(&key)) {
            if !may_keep || !ended(k) {
                k.count.followed.fetch_add(1, Ordering::Relaxed);
                self.repeated.fetch_add(1, Ordering::Relaxed);
                return Err(Dropped::Repeated);
            }
            self.repeating_held.fetch_add(1, Ordering::Relaxed);
            k.count.until_ns.store(window_end, Ordering::Relaxed);
            return Ok((Arc::clone(&k.count), k.count.followed.swap(0, Ordering::Relaxed)));
        }
        // A new kind takes a free place, or that of one whose window has ended: its count stays in `repeated` alone.
        let over = kinds.iter().position(ended);
        if !may_keep || (kinds.len() >= REPEAT_KEYS && over.is_none()) {
            self.repeat_no_room.fetch_add(1, Ordering::Relaxed);
            return Err(Dropped::NoRoomToRepeat);
        }
        if kinds.len() >= REPEAT_KEYS && let Some(i) = over {
            kinds.swap_remove(i);
        }
        self.repeating_held.fetch_add(1, Ordering::Relaxed);
        let count = Arc::new(RepeatCount { seq: AtomicU64::new(0), followed: AtomicU64::new(0), until_ns: AtomicU64::new(window_end) });
        kinds.push(RepeatKind {
            rule: key.rule, reason: key.reason, target: key.target.to_string(), about: key.about.to_string(), count: Arc::clone(&count),
        });
        Ok((count, 0))
    }

    /// The kinds of repeating decision that have been counted since their last record.
    pub fn repeats(&self) -> Vec<Repeats> {
        let kinds = self.repeats.lock().unwrap_or_else(|p| p.into_inner());
        kinds.iter().map(|k| Repeats {
            seq: Some(k.count.seq.load(Ordering::Relaxed)).filter(|seq| *seq > 0),
            rule: k.rule, reason: k.reason, target: k.target.clone(), about: k.about.clone(),
            followed: k.count.followed.load(Ordering::Relaxed),
        }).filter(|r| r.followed > 0).collect()
    }

    /// Keeps the record, or says why not; the caller counts that.
    fn keep(&self, mut rec: DecisionRecord) -> Result<u64, Dropped> {
        let mut cut = 0u64;
        for i in &mut rec.inputs {
            if i.value.len() > self.cfg.max_input_bytes {
                let mut end = self.cfg.max_input_bytes;
                while !i.value.is_char_boundary(end) { end -= 1; }
                i.value.truncate(end);
                i.truncated = true;
                cut += 1;
            }
        }
        if cut > 0 { rec.completeness.inputs_truncated = true; }
        let size = rec.approx_bytes();
        // The tap is read, and its copy made, before the ring's lock, so a tapped sink holds its lock no longer than an
        // untapped one; a tap whose reader has gone costs no copy. A tap being installed (`try_read` would block) skips
        // the copy, counted below once the record is kept, so a skipped copy is never silent. A poisoned lock is
        // recovered, as `tap()` recovers it: the slot holds a sender, which a panic cannot leave half-written.
        let live = |t: &Taps| {
            (t.collector.as_ref().filter(|tx| !tx.is_closed()).cloned(), t.index.as_ref().and_then(Weak::upgrade))
        };
        let ((collector, index), tap_busy) = match self.tap.try_read() {
            Ok(t) => (live(&t), false),
            Err(TryLockError::Poisoned(p)) => (live(&p.into_inner()), false),
            Err(TryLockError::WouldBlock) => ((None, None), true),
        };
        let mut copies = [collector.as_ref().map(|_| rec.clone()), index.as_ref().map(|_| rec.clone())];
        if size > self.cfg.max_bytes {
            return Err(Dropped::Oversized);
        }
        let Ok(mut ring) = self.ring.try_lock() else {
            return Err(Dropped::Contended);
        };
        if ring.records.len() >= self.cfg.max_records {
            return Err(Dropped::Full);
        }
        if ring.bytes + size > self.cfg.max_bytes {
            return Err(Dropped::Bytes);
        }
        let seq = self.seq.fetch_add(1, Ordering::Relaxed) + 1;
        rec.seq = seq;
        ring.bytes += size;
        ring.records.push_back(rec);
        drop(ring);
        self.recorded.fetch_add(1, Ordering::Relaxed);
        self.inputs_truncated.fetch_add(cut, Ordering::Relaxed);
        // A tap being installed hid every slot: the copy is counted as dropped at each, since which were live is unknown.
        if tap_busy {
            for d in &self.tap_dropped {
                d.fetch_add(1, Ordering::Relaxed);
            }
        }
        if let (Some(tap), Some(mut c)) = (collector, copies[0].take()) {
            c.seq = seq;
            // Not `sim_seam::chan_try_send`: this verdict changes no decision, and recording it would make a replay
            // depend on whether a reader ran (baseline entry, with the reason).
            if tap.try_send(c).is_err() {
                self.tap_dropped[0].fetch_add(1, Ordering::Relaxed);
            }
        }
        if let (Some(ring), Some(mut c)) = (index, copies[1].take()) {
            c.seq = seq;
            if !ring.push(c) {
                self.tap_dropped[1].fetch_add(1, Ordering::Relaxed);
            }
        }
        Ok(seq)
    }

    /// Take every held record, oldest first, leaving the sink empty; the counters are kept so an
    /// export can say what the trace is missing. This one waits for the lock — an exporter is not a
    /// decision point.
    pub fn drain(&self) -> Vec<DecisionRecord> {
        let mut ring = self.ring.lock().unwrap_or_else(|p| p.into_inner());
        ring.bytes = 0;
        self.repeating_held.store(0, Ordering::Relaxed);
        ring.records.drain(..).collect()
    }

    /// A copy of every held record, oldest first.
    pub fn snapshot(&self) -> Vec<DecisionRecord> {
        let ring = self.ring.lock().unwrap_or_else(|p| p.into_inner());
        ring.records.iter().cloned().collect()
    }

    /// A copy of every record this sink keeps from now on, for **one** reader that must never take the ring's lock — a
    /// reader that did (`snapshot`, `drain`) would make a concurrent decision point drop its record `Contended`. At
    /// most `capacity` copies wait (clamped to `1..=`[`MAX_TAP_CAPACITY`]); past that a copy is dropped and counted
    /// ([`tap_dropped`](Self::tap_dropped)), and the ring keeps the record regardless. Records kept before the tap was
    /// taken are not sent. Refused while another reader holds a live tap; once that reader's receiver is dropped the
    /// tap can be taken again. Not a decision point: it may wait for the tap's own lock, never for the ring's.
    pub fn tap(&self, capacity: usize) -> Result<Receiver<DecisionRecord>, AlreadyTapped> {
        let live = |t: &Taps| t.collector.as_ref().is_some_and(|tx| !tx.is_closed());
        // A refusal is decided under the read lock and never takes the write lock, so a reader retrying against a live
        // tap cannot make `record` skip copies; the write lock is taken only to install, and liveness is checked again.
        if live(&self.tap.read().unwrap_or_else(|p| p.into_inner())) {
            return Err(AlreadyTapped);
        }
        let mut taps = self.tap.write().unwrap_or_else(|p| p.into_inner());
        if live(&taps) {
            return Err(AlreadyTapped);
        }
        let (tx, rx) = tokio::sync::mpsc::channel(capacity.clamp(1, MAX_TAP_CAPACITY));
        taps.collector = Some(tx);
        Ok(rx)
    }

    /// The [`TapSlot::RecordIndex`] tap: a [`TapRing`] holding the newest `max_records` copies (and at most `max_bytes`
    /// of them by estimate, never fewer than one), the oldest let go — beside the collector's tap, which it never
    /// displaces. Records kept before it was taken are not pushed. Refused while another reader holds the ring; the slot
    /// is freed when every `Arc` of it is dropped. Not a decision point: it may wait for the tap's own lock, never the
    /// ring's.
    pub fn tap_ring(&self, max_records: usize, max_bytes: usize) -> Result<Arc<TapRing>, AlreadyTapped> {
        let live = |t: &Taps| t.index.as_ref().is_some_and(|w| w.strong_count() > 0);
        if live(&self.tap.read().unwrap_or_else(|p| p.into_inner())) {
            return Err(AlreadyTapped);
        }
        let mut taps = self.tap.write().unwrap_or_else(|p| p.into_inner());
        if live(&taps) {
            return Err(AlreadyTapped);
        }
        let ring = Arc::new(TapRing {
            max_records: max_records.clamp(1, MAX_TAP_CAPACITY),
            max_bytes: max_bytes.max(1),
            inner: Mutex::new(Ring { records: VecDeque::new(), bytes: 0 }),
            evicted: AtomicU64::new(0),
        });
        taps.index = Some(Arc::downgrade(&ring));
        Ok(ring)
    }

    /// Copies the collector's tap dropped because its reader had not kept up.
    pub fn tap_dropped(&self) -> u64 {
        self.tap_dropped_for(TapSlot::Collector)
    }

    /// Copies the tap for `slot` dropped: the collector's because its reader had not kept up, the record index's because
    /// its ring's lock was held as the copy arrived; either because a tap was being installed. A [`TapRing`]'s oldest
    /// copies let go to keep its bounds are its own [`evicted`](TapRing::evicted).
    pub fn tap_dropped_for(&self, slot: TapSlot) -> u64 {
        self.tap_dropped[slot.index()].load(Ordering::Relaxed)
    }

    /// The `seq` of the newest record kept so far (0 before the first): every kept record has one `seq` in `1..=` this,
    /// so a reader that tapped the sink when this was *n* never saw the first *n* — read from a counter, no lock.
    pub fn last_seq(&self) -> u64 {
        self.seq.load(Ordering::Relaxed)
    }

    /// Every record dropped so far, by reason, from the counters alone (no lock).
    pub fn drop_counts(&self) -> DropCounts {
        DropCounts {
            full: self.dropped_full.load(Ordering::Relaxed),
            bytes: self.dropped_bytes.load(Ordering::Relaxed),
            contended: self.dropped_contended.load(Ordering::Relaxed),
            oversized: self.dropped_oversized.load(Ordering::Relaxed),
        }
    }

    pub fn stats(&self) -> SinkStats {
        let (held, held_bytes) = match self.ring.try_lock() {
            Ok(r) => (r.records.len(), r.bytes),
            Err(_) => (0, 0),
        };
        SinkStats {
            recorded: self.recorded.load(Ordering::Relaxed),
            dropped_full: self.dropped_full.load(Ordering::Relaxed),
            dropped_bytes: self.dropped_bytes.load(Ordering::Relaxed),
            dropped_contended: self.dropped_contended.load(Ordering::Relaxed),
            dropped_oversized: self.dropped_oversized.load(Ordering::Relaxed),
            repeated: self.repeated.load(Ordering::Relaxed),
            repeat_no_room: self.repeat_no_room.load(Ordering::Relaxed),
            repeat_contended: self.repeat_contended.load(Ordering::Relaxed),
            inputs_truncated: self.inputs_truncated.load(Ordering::Relaxed),
            held,
            held_bytes,
        }
    }

    /// The counters as a JSON object, to write beside an export, with [`repeats`](Self::repeats) where there are any.
    pub fn stats_json(&self) -> String {
        #[derive(Serialize)]
        struct WithRepeats {
            #[serde(flatten)]
            stats: SinkStats,
            #[serde(skip_serializing_if = "Vec::is_empty")]
            repeats: Vec<Repeats>,
        }
        serde_json::to_string_pretty(&WithRepeats { stats: self.stats(), repeats: self.repeats() }).unwrap_or_else(|_| "{}".into())
    }

    /// Every record dropped, whatever the reason; repeating decisions are counted on their own ([`SinkStats::repeated`]).
    pub fn dropped(&self) -> u64 {
        let s = self.stats();
        s.dropped_full + s.dropped_bytes + s.dropped_contended + s.dropped_oversized
    }

    /// The held records as one JSON record per line, the shape [`DECISION_ATTACHMENT`] carries; the
    /// sink is left as it was. The stats are not in the lines — an exporter writes them beside.
    pub fn to_jsonl(&self) -> String {
        let mut out = String::new();
        for r in self.snapshot() {
            if let Ok(line) = serde_json::to_string(&r) {
                out.push_str(&line);
                out.push('\n');
            }
        }
        out
    }
}

/// The canonical decision tuple (plan I6): what a replay must reproduce — the rule and revision, the
/// trigger, the target, the outcome and its reason. Not the sequence number, the stamps or the inputs'
/// rendering, which may legitimately differ between a recording and its replay.
pub fn canonical(r: &DecisionRecord) -> String {
    format!("{}@{} | {} | {} | {:?} | {}", r.rule, r.rule_revision, r.trigger, r.target.as_deref().unwrap_or("-"), r.outcome, r.reason)
}

/// Can a replay be expected to reproduce this decision? Only when every input it read is one the
/// seams cover (local state, configuration, a supplied value). A gossiped or sampled input arrives
/// from outside the recording's seams, so a difference there is **unattributable** — the trace cannot
/// say whether the decision or its world changed.
///
/// A record whose decision point dropped inputs (`completeness.inputs_dropped > 0`) cannot show that every input it
/// read was seam-covered, so it is not attributable either; when the inputs it does show are, it is
/// [`indeterminate`] rather than unattributable (ER32, R22 omitted provenance: it was called attributable on the inputs
/// still present).
pub fn attributable(r: &DecisionRecord) -> bool {
    shown_inputs_seam_covered(r) && r.completeness.inputs_dropped == 0
}

/// Every input the record shows is one the seams cover.
fn shown_inputs_seam_covered(r: &DecisionRecord) -> bool {
    r.inputs.iter().all(|i| !matches!(i.provenance, Provenance::Gossiped | Provenance::Sampled))
}

/// A record the reader cannot classify: every input it shows is seam-covered, and some it read were dropped, so it
/// cannot say whether one of them was gossiped or sampled (ER32). A divergence on it is neither the decision's nor
/// the world's, as far as the trace can tell.
pub fn indeterminate(r: &DecisionRecord) -> bool {
    shown_inputs_seam_covered(r) && r.completeness.inputs_dropped > 0
}

/// The canonical tuple's fields, compared as fields — [`canonical`] is the display, and joining the fields into one
/// string let `("x | y", "z")` equal `("x", "y | z")` (ER32, R22 field equality).
fn canonical_fields(r: &DecisionRecord) -> (&str, u32, &str, Option<&str>, OutcomeKind, &str) {
    (r.rule.as_str(), r.rule_revision, r.trigger.as_str(), r.target.as_deref(), r.outcome, r.reason.as_str())
}

/// One position where two traces differ.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Divergence {
    /// Index into both traces (the first trace's record is `left`, the second's `right`; `None` where
    /// one trace has ended).
    pub index: usize,
    pub left: Option<String>,
    pub right: Option<String>,
    /// `true` when both records read only seam-covered inputs, so the difference is the decision's.
    pub attributable: bool,
    /// `true` when neither record read a gossiped or sampled input it shows, and one of them dropped inputs, so the
    /// reader cannot say whose difference it is ([`indeterminate`]; ER32). `attributable` is `false` for it.
    pub indeterminate: bool,
}

/// The result of comparing two traces position by position on their canonical tuples.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Comparison {
    pub compared: usize,
    pub divergences: Vec<Divergence>,
    /// Divergences whose records read inputs outside the seams — reported, never counted as a
    /// reproduction failure.
    pub unattributable: usize,
    /// Divergences that are [`indeterminate`] — reported, and **counted** as a reproduction failure: a divergence the
    /// reader cannot classify is not passed as reproduced (ER32).
    pub indeterminate: usize,
}

impl Comparison {
    /// The traces agree on every attributable decision (an unattributable divergence is stated, not
    /// counted; an indeterminate one is counted — it fails closed).
    pub fn reproduces(&self) -> bool {
        self.divergences.iter().all(|d| !d.attributable && !d.indeterminate)
    }
}

/// Compare two traces deterministically: position by position on [`canonical`] tuples, each divergence
/// marked attributable or not by [`attributable`].
pub fn compare(left: &[DecisionRecord], right: &[DecisionRecord]) -> Comparison {
    let n = left.len().max(right.len());
    let mut c = Comparison { compared: n, ..Default::default() };
    for i in 0..n {
        let (l, r) = (left.get(i), right.get(i));
        if l.map(canonical_fields) != r.map(canonical_fields) {
            let covered = |x: Option<&DecisionRecord>| x.is_none_or(shown_inputs_seam_covered);
            let dropped = |x: Option<&DecisionRecord>| x.is_some_and(|x| x.completeness.inputs_dropped > 0);
            let (attributable, indeterminate) = match (covered(l) && covered(r), dropped(l) || dropped(r)) {
                (true, false) => (true, false),
                (true, true) => (false, true),
                (false, _) => (false, false),
            };
            if indeterminate { c.indeterminate += 1 } else if !attributable { c.unattributable += 1 }
            c.divergences.push(Divergence { index: i, left: l.map(canonical), right: r.map(canonical), attributable, indeterminate });
        }
    }
    c
}

/// The coverage manifest (plan I6, G8): which rules a trace could have recorded, by trace policy, so a
/// reader of a bundle knows that an absent rule is *not recorded here*, never *did not decide*.
pub fn coverage_manifest(rules: &[&crate::rule::RuleDescriptor]) -> String {
    #[derive(Serialize)]
    struct Row<'a> { id: &'a str, revision: u32, trace: crate::rule::TracePolicy }
    #[derive(Serialize)]
    struct Manifest<'a> { schema: &'static str, record_schema: &'static str, rules: Vec<Row<'a>> }
    let rows = rules.iter().map(|r| Row { id: r.id, revision: r.revision, trace: r.trace }).collect();
    serde_json::to_string_pretty(&Manifest { schema: "mycelium.coverage/1", record_schema: RECORD_SCHEMA, rules: rows }).unwrap_or_else(|_| "{}".into())
}

/// The schema id of [`explain_json`]'s document (identity-and-lifecycle N3).
pub const EXPLAIN_SCHEMA: &str = "mycelium.explain/1";

/// One step of an explanation: a parsed trace record, read the way [`explain`] reads it.
struct Step<'a> {
    record: &'a serde_json::Value,
    /// Read gossiped or sampled inputs: unattributable under replay.
    unattributable: bool,
    /// Shows only seam-covered inputs and dropped some: the reader cannot classify it (ER32).
    indeterminate: bool,
    /// The record says its inputs were truncated.
    truncated: bool,
}

/// A trace read once, for both renderings: the targets in first-seen order with their steps, the rules used, and what
/// could not be read. [`explain`] and [`explain_json`] differ only in how they print this.
struct Explained<'a> {
    order: Vec<String>,
    by_target: std::collections::BTreeMap<String, Vec<Step<'a>>>,
    rules_used: std::collections::BTreeSet<String>,
    summaries: std::collections::BTreeMap<String, String>,
    unparsed: usize,
}

fn explain_str(v: &serde_json::Value, k: &str) -> String {
    v.get(k).and_then(|x| x.as_str()).unwrap_or("-").to_string()
}

fn parse_trace(jsonl: &str) -> (Vec<serde_json::Value>, usize) {
    let mut records: Vec<serde_json::Value> = Vec::new();
    let mut unparsed = 0usize;
    for line in jsonl.lines().filter(|l| !l.trim().is_empty()) {
        match serde_json::from_str::<serde_json::Value>(line) {
            Ok(v) => records.push(v),
            Err(_) => unparsed += 1,
        }
    }
    (records, unparsed)
}

fn explained<'a>(records: &'a [serde_json::Value], unparsed: usize, catalogue_json: Option<&str>, target: Option<&str>) -> Explained<'a> {
    use std::collections::BTreeMap;
    let summaries: BTreeMap<String, String> = catalogue_json
        .and_then(|c| serde_json::from_str::<serde_json::Value>(c).ok())
        .and_then(|c| c.get("rules").and_then(|r| r.as_array()).cloned())
        .map(|rules| rules.iter().filter_map(|r| Some((r.get("id")?.as_str()?.to_string(), r.get("summary")?.as_str()?.to_string()))).collect())
        .unwrap_or_default();
    let mut e = Explained { order: Vec::new(), by_target: BTreeMap::new(), rules_used: Default::default(), summaries, unparsed };
    for r in records {
        let t = explain_str(r, "target");
        if let Some(want) = target && t != want { continue; }
        if !e.by_target.contains_key(&t) { e.order.push(t.clone()); }
        e.rules_used.insert(explain_str(r, "rule"));
        let unattributable = r.get("inputs").and_then(|i| i.as_array()).is_some_and(|inputs| {
            inputs.iter().any(|i| matches!(i.get("provenance").and_then(|p| p.as_str()), Some("gossiped" | "sampled")))
        });
        let truncated = r.pointer("/completeness/inputs_truncated").and_then(|x| x.as_bool()).unwrap_or(false);
        let indeterminate = !unattributable && inputs_dropped(r) > 0;
        e.by_target.entry(t).or_default().push(Step { record: r, unattributable, indeterminate, truncated });
    }
    e
}

impl Explained<'_> {
    fn shown(&self) -> usize {
        self.by_target.values().map(Vec::len).sum()
    }
    fn unattributable(&self) -> usize {
        self.by_target.values().flatten().filter(|s| s.unattributable).count()
    }
    fn truncated(&self) -> usize {
        self.by_target.values().flatten().filter(|s| s.truncated).count()
    }
    fn indeterminate(&self) -> usize {
        self.by_target.values().flatten().filter(|s| s.indeterminate).count()
    }
}

/// Render a decision trace (one JSON record per line, as [`DecisionSink::to_jsonl`] writes it) as what
/// each target went through, in order: the round, the rule, how it ended and why, what it read and
/// what it caused. With a catalogue document (`docs/reference/rule-catalogue.json`), each rule used is
/// summarised once at the end. The footer says what the trace cannot: a dropped record is the sink's
/// counter, not a line here; a decision that read gossiped or sampled inputs is unattributable under
/// replay. Lines that do not parse are counted, never silently skipped. `target` narrows the output.
pub fn explain(jsonl: &str, catalogue_json: Option<&str>, target: Option<&str>) -> String {
    let (records, unparsed) = parse_trace(jsonl);
    let e = explained(&records, unparsed, catalogue_json, target);
    let mut out = String::new();
    for t in &e.order {
        out.push_str(&format!("{t}\n"));
        for step in &e.by_target[t] {
            let r = step.record;
            let (rule, outcome, reason, trigger) = (explain_str(r, "rule"), explain_str(r, "outcome"), explain_str(r, "reason"), explain_str(r, "trigger"));
            let mut line = format!("  {trigger} · {rule} → {outcome} {reason}");
            if let Some(effect) = r.get("effect").and_then(|e| e.as_str()) {
                line.push_str(&format!(" ⇒ {effect}"));
            }
            if let Some(inputs) = r.get("inputs").and_then(|i| i.as_array()) && !inputs.is_empty() {
                let reads: Vec<String> = inputs.iter().map(|i| {
                    let v = i.get("value").and_then(|x| x.as_str()).unwrap_or("-");
                    let cut = if i.get("truncated").and_then(|x| x.as_bool()).unwrap_or(false) { "…" } else { "" };
                    format!("{v}{cut}")
                }).collect();
                line.push_str(&format!(" (reads: {})", reads.join("; ")));
            }
            out.push_str(&line);
            out.push('\n');
        }
    }
    if !e.summaries.is_empty() && !e.rules_used.is_empty() {
        out.push_str("\nRules:\n");
        for rule in &e.rules_used {
            if let Some(sum) = e.summaries.get(rule) {
                out.push_str(&format!("  {rule} — {sum}\n"));
            }
        }
    }
    out.push_str(&format!(
        "\n{} record(s) over {} target(s); {} read gossiped or sampled inputs (unattributable under replay); {} with truncated inputs; {} line(s) did not parse. \
Records the sink dropped are in its counters (decisions.stats.json), not here.\n",
        e.shown(),
        e.order.len(),
        e.unattributable(),
        e.truncated(),
        e.unparsed
    ));
    out
}

/// How many inputs the sink dropped from a record past its input bound (`completeness.inputs_dropped`; 0 where the
/// record does not say) — in the JSON form only: a step that read more than it shows says so (#767's review).
fn inputs_dropped(r: &serde_json::Value) -> u64 {
    r.pointer("/completeness/inputs_dropped").and_then(|x| x.as_u64()).unwrap_or(0)
}

/// [`explain`] as one JSON document (`mycelium explain --format json`, identity-and-lifecycle N3), schema
/// [`EXPLAIN_SCHEMA`]: the same targets in the same order, each step's fields as the record carries them (`null` where
/// it carries none, where the text prints `-`), the rules used with their catalogue summaries, and the same counts. A
/// step is the record's own fields, not the record: a reader that wants the record reads the trace.
pub fn explain_json(jsonl: &str, catalogue_json: Option<&str>, target: Option<&str>) -> serde_json::Value {
    use serde_json::{json, Value};
    let (records, unparsed) = parse_trace(jsonl);
    let e = explained(&records, unparsed, catalogue_json, target);
    let field = |r: &Value, k: &str| r.get(k).filter(|v| !v.is_null()).cloned().unwrap_or(Value::Null);
    let targets: Vec<Value> = e
        .order
        .iter()
        .map(|t| {
            let steps: Vec<Value> = e.by_target[t]
                .iter()
                .map(|s| {
                    let r = s.record;
                    let reads: Vec<Value> = r.get("inputs").and_then(|i| i.as_array()).into_iter().flatten().map(|i| json!({
                        "source": field(i, "source"),
                        "value": field(i, "value"),
                        "provenance": field(i, "provenance"),
                        "truncated": i.get("truncated").and_then(|x| x.as_bool()).unwrap_or(false),
                    })).collect();
                    json!({
                        "seq": field(r, "seq"),
                        "node": field(r, "node"),
                        "rule": field(r, "rule"),
                        "rule_revision": field(r, "rule_revision"),
                        "trigger": field(r, "trigger"),
                        "outcome": field(r, "outcome"),
                        "reason": field(r, "reason"),
                        "effect": field(r, "effect"),
                        "reads": reads,
                        "unattributable": s.unattributable,
                        // ER32: additive — dropped inputs, the rest seam-covered: neither attributable nor not.
                        "indeterminate": s.indeterminate,
                        "inputs_truncated": s.truncated,
                        "inputs_dropped": inputs_dropped(r),
                    })
                })
                .collect();
            json!({ "target": t, "steps": steps })
        })
        .collect();
    let rules: Vec<Value> = e.rules_used.iter().map(|id| json!({ "id": id, "summary": e.summaries.get(id) })).collect();
    json!({
        "schema": EXPLAIN_SCHEMA,
        "targets": targets,
        "rules": rules,
        "counts": {
            "records": e.shown(),
            "targets": e.order.len(),
            "unattributable": e.unattributable(),
            "indeterminate": e.indeterminate(),
            "inputs_truncated": e.truncated(),
            "inputs_dropped": e.by_target.values().flatten().map(|s| inputs_dropped(s.record)).sum::<u64>(),
            "unparsed": e.unparsed,
        },
        "dropped": "records the sink dropped are in its counters (decisions.stats.json), not here",
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    fn rec(reason: &str) -> DecisionRecord {
        DecisionRecord::new("prov.self_election", 1, "round 7", OutcomeKind::Deferral, reason)
            .node("n1", 3).build("2.19.0").at(1_700_000_000_000).target("data/pack").no_parent().no_effect()
    }

    fn like<'a>(target: &'a str, about: &'a str) -> RepeatKey<'a> {
        RepeatKey { rule: "signal.admission", reason: "scope_not_admitted", target, about }
    }

    /// One record for a window, whatever follows it, and the next window's first says how many there were. The count outlives
    /// a drain, and a reader that holds the record is never handed a changed one.
    #[test]
    fn a_repeating_decision_leaves_one_record_and_a_count() {
        let s = DecisionSink::default();
        s.record(rec("older")).unwrap();
        let first = s.record_repeating(like("task", "Group(x)"), 5, || rec("first")).unwrap();
        for now in 0..9_999u64 {
            assert_eq!(s.record_repeating(like("task", "Group(x)"), 5 + now, || unreachable!("no record is built")), Err(Dropped::Repeated));
        }
        let held = s.snapshot();
        assert_eq!(held.iter().map(|r| r.reason.as_str()).collect::<Vec<_>>(), ["older", "first"]);
        let repeats = s.repeats();
        assert_eq!((repeats.len(), repeats[0].seq, repeats[0].followed), (1, Some(first), 9_999));
        assert_eq!((s.stats().repeated, s.dropped()), (9_999, 0), "counted, and nothing is missing");
        assert!(s.stats_json().contains("\"followed\": 9999"), "{}", s.stats_json());

        assert_eq!(s.drain().len(), 2);
        assert_eq!(s.repeats()[0].followed, 9_999, "a drain takes the records, not the count");
        s.record_repeating(like("task", "Group(x)"), 5 + REPEAT_WINDOW_NS, || rec("next window")).unwrap();
        let next = &s.snapshot()[0];
        assert!(next.inputs.iter().any(|i| i.value == "9999"), "{next:?}");
        assert!(s.repeats().is_empty(), "and the count starts again");
        // Another reason, target or subject is another decision.
        s.record_repeating(like("task", "Group(y)"), 5 + REPEAT_WINDOW_NS, || rec("another group")).unwrap();
        s.record_repeating(like("work", "Group(x)"), 5 + REPEAT_WINDOW_NS, || rec("another kind")).unwrap();
    }

    /// Repeating decisions must not make the sink lose others: counting one takes no lock that `record` needs, and `record` none
    /// that counting does.
    #[test]
    fn counting_a_repeating_decision_and_keeping_another_share_no_lock() {
        let s = DecisionSink::default();
        s.record_repeating(like("task", "Group(x)"), 0, || rec("first")).unwrap();
        {
            let _ring = s.ring.lock().unwrap();
            assert_eq!(s.record_repeating(like("task", "Group(x)"), 1, || unreachable!()), Err(Dropped::Repeated), "counted beside a busy ring");
            // One that is due and finds the ring busy is counted with its kind, and waits a second.
            assert_eq!(s.record_repeating(like("work", "Group(x)"), 1, || rec("due")), Err(Dropped::Contended));
            assert_eq!(s.record_repeating(like("work", "Group(x)"), 2, || unreachable!()), Err(Dropped::Repeated));
        }
        {
            let _repeats = s.repeats.lock().unwrap();
            s.record(rec("a governor's decision")).expect("kept beside a busy count");
            assert_eq!(s.record_repeating(like("task", "Group(x)"), 2, || unreachable!()), Err(Dropped::Contended));
        }
        assert_eq!((s.stats().repeat_contended, s.dropped()), (1, 0), "no decision is missing");
        s.record_repeating(like("work", "Group(x)"), 1 + REPEAT_RETRY_NS, || rec("due")).expect("tried again");
        assert!(s.snapshot().last().unwrap().inputs.iter().any(|i| i.value == "2"), "and it says what it stands for");
    }

    /// Neither bound ends in silence: a kind that goes on for hours in a trace nobody drains is still counted, and a full trace
    /// builds no record for each.
    #[test]
    fn a_repeating_decision_is_counted_where_no_record_finds_room() {
        let s = DecisionSink::default();
        for n in 0..4_000u64 {
            let _ = s.record_repeating(like("task", "Group(x)"), n * REPEAT_WINDOW_NS / 10, || rec("steady"));
        }
        let (stats, repeats) = (s.stats(), s.repeats());
        assert_eq!((stats.recorded, stats.repeated, stats.repeat_no_room), (256, 4_000 - 256, 0));
        assert_eq!((repeats[0].seq, repeats[0].followed), (Some(256), 4_000 - 256 * 10 + 9), "on its last record");

        let s = DecisionSink::new(SinkConfig { max_records: 32, ..SinkConfig::default() });
        while s.record(rec("other")).is_ok() {}
        let (before, mut built) = (s.dropped(), 0);
        for n in 0..10_000u64 {
            let _ = s.record_repeating(like("task", "Group(x)"), n, || { built += 1; rec("x") });
        }
        assert_eq!((built, s.dropped()), (1, before), "one try, and the trace does not seem to lack more");
        assert_eq!((s.repeats()[0].seq, s.repeats()[0].followed), (None, 10_000));
        s.drain();
        s.record_repeating(like("task", "Group(x)"), 2 * REPEAT_RETRY_NS, || rec("x")).expect("there is room again");
        assert!(s.snapshot()[0].inputs.iter().any(|i| i.value == "10000"));
    }

    /// Whoever invents a new kind each time gets a bounded number of records, in one window and over many, and the decisions
    /// that matter still find room.
    #[test]
    fn repeating_decisions_cannot_fill_the_trace() {
        let s = DecisionSink::default();
        let long = "k".repeat(10_000);
        let mut kept = 0;
        for n in 0..10_000u64 {
            kept += u64::from(s.record_repeating(like(&format!("{n}-{long}"), "Group(x)"), n, || rec("new kind")).is_ok());
        }
        assert_eq!((kept, s.stats().repeat_no_room), (REPEAT_KEYS as u64, 10_000 - REPEAT_KEYS as u64));
        for window in 1..200u64 {
            for n in 0..REPEAT_KEYS {
                let _ = s.record_repeating(like(&format!("{window}-{n}"), "Group(x)"), window * (REPEAT_WINDOW_NS + 10_000), || rec("new kind"));
            }
        }
        assert_eq!(s.stats().held, s.config().max_records / 16, "a sixteenth of the trace, however long it goes on");
        s.record(rec("a governor's decision")).unwrap();
        assert!(s.repeats().iter().all(|r| r.target.len() <= REPEAT_TEXT_BYTES));
        // Two texts that differ past the cut are one key, and the cut falls on a character.
        let t = DecisionSink::default();
        let umlauts = "ü".repeat(REPEAT_TEXT_BYTES);
        t.record_repeating(like(&umlauts, "Group(x)"), 0, || rec("first")).unwrap();
        assert_eq!(t.record_repeating(like(&format!("{umlauts}!"), "Group(x)"), 0, || rec("second")), Err(Dropped::Repeated));
    }

    /// Two readers, one per slot (adopter-surface Y4): the record index's ring and a collector each get every record
    /// kept after they tapped, neither displaces the other, each slot refuses a second live reader, and the ring keeps
    /// the **newest** copies — the oldest let go past its count or byte bound, counted (#692's confirmation round, A, B).
    #[test]
    fn each_tap_slot_has_its_own_reader_and_the_ring_keeps_the_newest() {
        let s = DecisionSink::default();
        s.record(rec("before")).unwrap();
        let ring = s.tap_ring(3, usize::MAX).unwrap();
        let mut collector = s.tap(1).unwrap();
        assert_eq!(s.tap_ring(3, usize::MAX).err(), Some(AlreadyTapped));
        assert_eq!(s.tap(8).unwrap_err(), AlreadyTapped);
        for r in ["a", "b", "c", "d", "e"] {
            s.record(rec(r)).unwrap();
        }
        let seqs = |v: Vec<DecisionRecord>| v.into_iter().map(|r| r.seq).collect::<Vec<_>>();
        assert_eq!(seqs(ring.take()), vec![4, 5, 6], "the newest three, not the first three");
        assert_eq!(ring.evicted(), 2);
        let first = collector.try_recv().unwrap().seq;
        assert_eq!(first, 2, "the collector's channel keeps what it could hold");
        assert_eq!((s.tap_dropped_for(TapSlot::RecordIndex), s.tap_dropped()), (0, 4));
        assert_eq!(s.last_seq(), 6);
        drop(ring);
        // By bytes: a ring that holds one record's estimate keeps the newest one.
        let small = s.tap_ring(100, rec("x").approx_bytes()).unwrap();
        for r in ["f", "g"] {
            s.record(rec(r)).unwrap();
        }
        assert_eq!(seqs(small.take()), vec![8], "a dropped ring frees its slot; the byte bound keeps the newest");
    }

    /// Records are kept in order with strictly increasing sequence numbers; a drained sink is empty and
    /// its counters survive the drain.
    #[test]
    fn records_are_sequenced_and_drained_in_order() {
        let s = DecisionSink::default();
        assert_eq!(s.record(rec("declined")), Ok(1));
        assert_eq!(s.record(rec("declined").parent(1)), Ok(2));
        let got = s.drain();
        assert_eq!(got.iter().map(|r| r.seq).collect::<Vec<_>>(), [1, 2]);
        assert_eq!(got[1].parent_seq, Some(1));
        assert!(!got[1].completeness.parent_unknown && !got[0].completeness.parent_unknown);
        assert!(s.drain().is_empty());
        assert_eq!(s.stats().recorded, 2);
        assert_eq!(s.record(rec("declined")), Ok(3), "the sequence continues across a drain");
    }

    /// At the count bound the newest record is dropped and counted; the kept ones are a prefix.
    #[test]
    fn the_count_bound_drops_the_newest_and_counts_it() {
        let s = DecisionSink::new(SinkConfig { max_records: 2, ..Default::default() });
        assert!(s.record(rec("a")).is_ok() && s.record(rec("b")).is_ok());
        assert_eq!(s.record(rec("c")), Err(Dropped::Full));
        let st = s.stats();
        assert_eq!((st.recorded, st.dropped_full, st.held), (2, 1, 2));
        assert_eq!(s.snapshot().iter().map(|r| r.reason.as_str()).collect::<Vec<_>>(), ["a", "b"]);
        assert_eq!(s.dropped(), 1);
    }

    /// The byte bound holds on the sink's own estimate; an oversized single record is refused by name.
    #[test]
    fn the_byte_bound_holds_and_an_oversized_record_is_named() {
        let one = rec("x").approx_bytes();
        let s = DecisionSink::new(SinkConfig { max_bytes: one * 2 + 1, max_records: 100, ..Default::default() });
        assert!(s.record(rec("x")).is_ok() && s.record(rec("x")).is_ok());
        assert_eq!(s.record(rec("x")), Err(Dropped::Bytes));
        assert!(s.stats().held_bytes <= one * 2 + 1);
        let big = DecisionSink::new(SinkConfig { max_bytes: 8, ..Default::default() });
        assert_eq!(big.record(rec("x")), Err(Dropped::Oversized));
        assert_eq!(big.stats().dropped_oversized, 1);
    }

    /// An input value is cut at a character boundary, flagged on the input and the record, and counted.
    #[test]
    fn an_input_is_cut_at_a_char_boundary_and_flagged() {
        let s = DecisionSink::new(SinkConfig { max_input_bytes: 5, ..Default::default() });
        let r = rec("x").input(InputSnapshot::new("demand/", "ab€cd€", Provenance::Gossiped).aged(40));
        s.record(r).unwrap();
        let got = s.drain().remove(0);
        assert_eq!(got.inputs[0].value, "ab€", "5 bytes would split the second € (bytes 5..8)");
        assert!(got.inputs[0].truncated && got.completeness.inputs_truncated);
        assert_eq!(got.inputs[0].age_ms, Some(40));
        assert_eq!(s.stats().inputs_truncated, 1);
    }

    /// A contended sink drops rather than waits: with the lock held elsewhere, `record` returns at once.
    #[test]
    fn a_contended_sink_drops_instead_of_blocking() {
        let s = Arc::new(DecisionSink::default());
        let guard = s.ring.lock().unwrap();
        let s2 = Arc::clone(&s);
        let t = std::thread::spawn(move || s2.record(rec("x")));
        let r = t.join().unwrap();
        drop(guard);
        assert_eq!(r, Err(Dropped::Contended));
        assert_eq!(s.stats().dropped_contended, 1);
        assert!(s.record(rec("x")).is_ok(), "and the next one is kept");
    }

    /// The export is one JSON object per line carrying the schema, and a new record states what it does
    /// not know rather than implying none.
    #[test]
    fn the_export_is_jsonl_and_unknowns_are_stated() {
        let s = DecisionSink::default();
        s.record(DecisionRecord::new("prov.install", 1, "admitted", OutcomeKind::Action, "completed")).unwrap();
        let line = s.to_jsonl();
        assert_eq!(line.lines().count(), 1);
        let v: serde_json::Value = serde_json::from_str(line.trim()).unwrap();
        assert_eq!(v["schema"], RECORD_SCHEMA);
        assert_eq!(v["completeness"]["parent_unknown"], true);
        assert_eq!(v["completeness"]["effect_unreferenced"], true);
        assert_eq!(v["view"], "unknown");
        assert_eq!(v["outcome"], "action");
    }

    /// Two traces that decided the same compare equal whatever their sequence numbers and stamps; a
    /// different reason is an attributable divergence when the inputs were seam-covered, and
    /// unattributable when one was gossiped — stated, and not counted against reproduction.
    #[test]
    fn comparison_is_on_the_canonical_tuple_and_names_what_it_cannot_attribute() {
        let a = rec("declined");
        let mut b = rec("declined");
        b.seq = 99; b.node = "other".into();
        assert_eq!(canonical(&a), canonical(&b));
        assert!(compare(std::slice::from_ref(&a), std::slice::from_ref(&b)).reproduces());

        let c = rec("elected");
        let cmp = compare(std::slice::from_ref(&a), std::slice::from_ref(&c));
        assert_eq!(cmp.divergences.len(), 1);
        assert!(cmp.divergences[0].attributable && !cmp.reproduces());

        let g = rec("elected").input(InputSnapshot::new("demand/", "providers=0", Provenance::Gossiped));
        let cmp = compare(&[a], &[g]);
        assert_eq!((cmp.unattributable, cmp.divergences[0].attributable), (1, false));
        assert!(cmp.reproduces(), "an unattributable divergence is reported, not counted");
        let cmp = compare(&[c], &[]);
        assert_eq!(cmp.divergences[0].right, None);
    }

    /// ER32 (R22 field equality): the comparison is on the tuple's fields, not on a joined string — a trigger that
    /// contains the separator must not let `("x | y", "z")` equal `("x", "y | z")`. Before the fix both rendered
    /// `… | x | y | z | …` and compared equal.
    #[test]
    fn the_comparison_keeps_the_tuples_field_boundaries() {
        let left = DecisionRecord::new("r", 1, "x | y", OutcomeKind::Refusal, "because").target("z");
        let right = DecisionRecord::new("r", 1, "x", OutcomeKind::Refusal, "because").target("y | z");
        let cmp = compare(&[left], &[right]);
        assert_eq!(cmp.divergences.len(), 1, "distinct trigger and target fields must not compare equal: {cmp:?}");
        assert!(!cmp.reproduces());
    }

    /// ER32 (R22 omitted provenance): a record whose decision point dropped inputs (`inputs_dropped`) cannot say
    /// what the dropped ones were, so a divergence on it is **indeterminate** — neither attributable (the inputs
    /// shown are all seam-covered) nor unattributable. Before the fix it was called attributable on the inputs still
    /// present. It is a field beside `attributable`, which stays `false` for it, and `reproduces` fails closed on
    /// it: a divergence the reader cannot classify is not passed as reproduced. `explain --format json` says it per
    /// step and in its counts, additively.
    #[test]
    fn a_divergence_on_a_record_with_dropped_inputs_is_indeterminate() {
        let a = rec("declined");
        let seen = InputSnapshot::new("load/", "fill=0.2", Provenance::Local);
        let d = rec("elected").input(seen.clone()).inputs_dropped(2);
        assert!(!attributable(&d), "with inputs dropped the record cannot show it read only seam-covered inputs");
        let cmp = compare(std::slice::from_ref(&a), std::slice::from_ref(&d));
        let j = serde_json::to_value(&cmp).unwrap();
        assert_eq!((&j["divergences"][0]["attributable"], &j["divergences"][0]["indeterminate"]), (&serde_json::json!(false), &serde_json::json!(true)), "{j}");
        assert_eq!((&j["unattributable"], &j["indeterminate"]), (&serde_json::json!(0), &serde_json::json!(1)), "{j}");
        assert!(!cmp.reproduces(), "an indeterminate divergence fails closed");
        // Control: the same divergence with nothing dropped is attributable.
        let j = serde_json::to_value(compare(&[a], &[rec("elected").input(seen)])).unwrap();
        assert_eq!((&j["divergences"][0]["attributable"], &j["divergences"][0]["indeterminate"]), (&serde_json::json!(true), &serde_json::json!(false)), "{j}");
        // explain's JSON: an additive per-step field and count; `unattributable` keeps its meaning.
        let line = rec("elected").inputs_dropped(1).to_string_line();
        let v = explain_json(&format!("{line}\n"), None, None);
        let step = &v["targets"][0]["steps"][0];
        assert_eq!((&step["unattributable"], &step["indeterminate"]), (&serde_json::json!(false), &serde_json::json!(true)), "{v}");
        assert_eq!(v["counts"]["indeterminate"], 1, "{v}");
    }

    /// X4: the causal fields ride in the record's line when set and are absent otherwise, and the comparison
    /// ignores them — two recordings of one run must not diverge on an id alone.
    #[test]
    fn the_causal_fields_are_in_the_line_and_outside_the_canonical_tuple() {
        let bare = rec("under_fill");
        assert!(!bare.to_string_line().contains("correlation"), "absent when unset");
        let tagged = rec("under_fill").correlation("run-1").parent_hash("ab".repeat(32));
        let line = tagged.to_string_line();
        assert!(line.contains("\"correlation\":\"run-1\"") && line.contains(&format!("\"parent\":\"{}\"", "ab".repeat(32))), "{line}");
        assert_eq!(canonical(&bare), canonical(&tagged));
        assert!(compare(&[bare], &[tagged]).reproduces(), "an id alone is not a divergence");
    }

    /// The coverage manifest lists every rule with its trace policy.
    #[test]
    fn the_coverage_manifest_names_each_rule_and_its_policy() {
        use crate::rule::{Outcome, OutcomeKind, Responsibility, RuleDescriptor, TracePolicy};
        static R: RuleDescriptor = RuleDescriptor {
            id: "t.one", revision: 2, subsystem: "t", responsibilities: &[Responsibility::Response], trigger: "t", inputs: &[],
            outcomes: &[Outcome { kind: OutcomeKind::Action, reasons: &["done"] }], effects: &[], guards: &[], may_trigger: &[],
            may_inhibit: &[], depends_on: &[], symbol: "t::t", docs: "d", tests: &["t"], trace: TracePolicy::Instrumented, summary: "s",
        };
        let m: serde_json::Value = serde_json::from_str(&coverage_manifest(&[&R])).unwrap();
        assert_eq!(m["schema"], "mycelium.coverage/1");
        assert_eq!(m["rules"][0]["id"], "t.one");
        assert_eq!(m["rules"][0]["revision"], 2);
        assert_eq!(m["rules"][0]["trace"], "instrumented");
    }

    /// The explanation groups by target in first-seen order, says each step's rule, outcome, reason,
    /// reads and effect, summarises the rules used from a catalogue, and counts what it cannot say.
    #[test]
    fn the_explanation_reads_as_what_each_target_went_through() {
        let s = DecisionSink::default();
        s.record(DecisionRecord::new("prov.eligible", 1, "round 1", OutcomeKind::Action, "eligible").target("text/echo").no_parent().no_effect()).unwrap();
        s.record(DecisionRecord::new("prov.demand_response", 1, "round 1", OutcomeKind::Action, "unmet_demand_live").target("text/echo")
            .input(InputSnapshot::new("demand/", "providers=0 demanding=1", Provenance::Gossiped)).effect("start_install")).unwrap();
        s.record(DecisionRecord::new("prov.presence_floor", 1, "round 1", OutcomeKind::NoAction, "floor_met").target("route/optimize").no_parent().no_effect()).unwrap();
        let jsonl = s.to_jsonl() + "not json\n";
        let catalogue = r#"{"schema":"mycelium.rules/1","rules":[{"id":"prov.eligible","summary":"Can host it."}]}"#;
        let text = explain(&jsonl, Some(catalogue), None);
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines[0], "text/echo");
        assert_eq!(lines[1], "  round 1 · prov.eligible → action eligible");
        assert_eq!(lines[2], "  round 1 · prov.demand_response → action unmet_demand_live ⇒ start_install (reads: providers=0 demanding=1)");
        assert_eq!(lines[3], "route/optimize");
        assert!(text.contains("  prov.eligible — Can host it."), "{text}");
        assert!(text.contains("3 record(s) over 2 target(s); 1 read gossiped or sampled inputs") && text.contains("1 line(s) did not parse"), "{text}");
        let only = explain(&jsonl, None, Some("route/optimize"));
        assert!(only.starts_with("route/optimize\n") && !only.contains("text/echo"));
    }

    /// The JSON form (identity-and-lifecycle N3) is the text's explanation, field for field: the same targets in the
    /// same order, each step's rule, outcome, reason, effect and reads, the rules used with their summaries, and the
    /// same counts — a record that carries no effect is `null`, not the text's `-`.
    #[test]
    fn the_json_explanation_says_what_the_text_says() {
        let s = DecisionSink::default();
        s.record(DecisionRecord::new("prov.eligible", 1, "round 1", OutcomeKind::Action, "eligible").target("text/echo").no_parent().no_effect()).unwrap();
        s.record(DecisionRecord::new("prov.demand_response", 1, "round 1", OutcomeKind::Action, "unmet_demand_live").target("text/echo")
            .input(InputSnapshot::new("demand/", "providers=0 demanding=1", Provenance::Gossiped)).effect("start_install")).unwrap();
        s.record(DecisionRecord::new("prov.presence_floor", 1, "round 1", OutcomeKind::NoAction, "floor_met").target("route/optimize").no_parent().no_effect()).unwrap();
        let jsonl = s.to_jsonl() + "not json\n";
        let catalogue = r#"{"schema":"mycelium.rules/1","rules":[{"id":"prov.eligible","summary":"Can host it."}]}"#;
        let doc = explain_json(&jsonl, Some(catalogue), None);
        assert_eq!(doc["schema"], EXPLAIN_SCHEMA);
        let targets = doc["targets"].as_array().unwrap();
        assert_eq!(targets.iter().map(|t| t["target"].as_str().unwrap()).collect::<Vec<_>>(), ["text/echo", "route/optimize"]);
        let first = &targets[0]["steps"][0];
        assert_eq!((first["rule"].as_str(), first["outcome"].as_str(), first["reason"].as_str()), (Some("prov.eligible"), Some("action"), Some("eligible")));
        assert!(first["effect"].is_null() && first["reads"].as_array().unwrap().is_empty() && first["unattributable"] == false);
        let second = &targets[0]["steps"][1];
        assert_eq!(second["effect"], "start_install");
        assert_eq!(second["reads"][0]["value"], "providers=0 demanding=1");
        assert_eq!(second["reads"][0]["provenance"], "gossiped");
        assert_eq!(second["unattributable"], true);
        assert_eq!(doc["rules"].as_array().unwrap().len(), 3);
        assert_eq!(doc["rules"][0], serde_json::json!({ "id": "prov.demand_response", "summary": null }));
        assert_eq!(doc["rules"][1], serde_json::json!({ "id": "prov.eligible", "summary": "Can host it." }));
        // `indeterminate` is ER32's additive count; the other keys are as they were.
        assert_eq!(doc["counts"], serde_json::json!({ "records": 3, "targets": 2, "unattributable": 1, "indeterminate": 0, "inputs_truncated": 0, "inputs_dropped": 0, "unparsed": 1 }));
        assert_eq!(first["inputs_dropped"], 0);
        let dropped = r#"{"rule":"r","target":"t","completeness":{"inputs_dropped":4}}"#;
        let d = explain_json(dropped, None, None);
        assert_eq!((d["targets"][0]["steps"][0]["inputs_dropped"].as_u64(), d["counts"]["inputs_dropped"].as_u64()), (Some(4), Some(4)));
        let only = explain_json(&jsonl, None, Some("route/optimize"));
        assert_eq!(only["targets"].as_array().unwrap().len(), 1);
        assert_eq!(only["counts"]["records"], 1);
    }
}

/// The tap (adopter-surface Y4) changes no decision and must not change a recording: #684's confirmation round found
/// it routed through the channel-readiness seam, so a recording made with a collector replayed differently without
/// one, and a replay with a collector attached panicked inside `record`. A plain send records nothing.
#[cfg(all(test, feature = "sim"))]
mod tap_replay_tests {
    use super::*;
    use crate::sim_seam::{install, take, SimContext};
    use mycelium_sim::{Kernel, Sources};

    fn ctx(kernel: Kernel) -> SimContext {
        SimContext { kernel, sources: Sources::seeded(9, 1_789_000_000_000), node: "n1".into(), offsets: Default::default() }
    }

    /// Ten decisions into a sink, with a tap that is never read (capacity 1: one sent, nine dropped) or without one.
    fn run(tapped: bool) -> (Vec<String>, Option<Receiver<DecisionRecord>>) {
        let sink = DecisionSink::default();
        let rx = tapped.then(|| sink.tap(1).unwrap());
        for i in 0..10 {
            sink.record(DecisionRecord::new("r", 1, format!("t{i}"), OutcomeKind::Action, "x")).unwrap();
        }
        (sink.snapshot().iter().map(canonical).collect(), rx)
    }

    #[test]
    fn a_tap_records_nothing_so_a_recording_replays_with_or_without_one() {
        install(ctx(Kernel::recording()));
        let (with_tap, _rx) = run(true);
        let tapped = take().expect("installed").kernel.trace().to_text();
        install(ctx(Kernel::recording()));
        let (without, _) = run(false);
        let plain = take().expect("installed").kernel.trace().to_text();
        assert_eq!(tapped, plain, "a collector being there changed the recording");
        assert_eq!(with_tap, without, "the same decisions");

        // A recording made without a collector, replayed with a stalled one attached: completes, the same decisions.
        install(ctx(Kernel::replaying(mycelium_sim::Trace::parse(&plain).unwrap())));
        let replayed = std::panic::catch_unwind(|| run(true).0);
        take();
        assert_eq!(replayed.expect("a replay with a collector attached panicked in `record`"), without);
    }
}
