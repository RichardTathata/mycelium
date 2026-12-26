//! # mycelium-blackboard — shared working memory on Mycelium's public API
//!
//! Blackboard-style **opportunistic multi-agent reasoning over typed facts**, rebuilt on Mycelium
//! the same way [`mycelium-tuple-space`](https://docs.rs/mycelium-tuple-space) rebuilt work
//! distribution. The design rationale + worked example (a community microgrid) live in
//! `docs/plans/mycelium-blackboard.md`; the phased build plan in
//! `docs/plans/v2-wsg-g3-blackboard.md`.
//!
//! ## The reading / consuming split (Linda's `rd` vs `in`)
//!
//! A blackboard surfaces one clean distinction:
//!
//! - **Reading facts is unconditional and concurrent** (`rd`). Many agents observe the same fact —
//!   a forecaster and a pricing agent both react to a surplus-energy fact. Mycelium's substrate
//!   already does this perfectly via gossiped KV + boundary predicates; nothing new is needed.
//! - **Consuming facts is competitive and exactly-once** (`in`). Acting on a *finite* fact (the
//!   surplus exists once) means two agents whose triggers both match must **race for an atomic
//!   claim** — exactly one consumes it, the loser's claim returns empty, and a winner that drops
//!   mid-work has the claim re-queued.
//!
//! This crate adds the **one** missing primitive: **competitive destructive claim-by-predicate**.
//! Everything else (fact propagation, trigger predicates, evaporation) is the substrate's `rd`.
//!
//! ## Why not the tuple space
//!
//! The tuple space routes by *position* (named FIFO lanes, topology known per stage). The blackboard
//! routes by *content*: a consumer's criterion is a **predicate over fact attributes**, and the
//! topology is *emergent per item* — a surplus fact routes through entirely different agents than a
//! deficit fact. A lane per (fact-type × interest) explodes against each agent's private, changing
//! declarations. The predicate language is the **capability attribute-filter grammar** (equality +
//! presence), *not* unification — already implemented, already understood, and enough for trigger
//! conditions.
//!
//! ## Status (WS-G / G3)
//!
//! - **[`BoardStore`]** — the pure claim-by-predicate core (`post` / `read` / `claim` / `ack` /
//!   `release`), single-owner and exactly-once, testable without a cluster, with WAL durability.
//! - **[`Blackboard`]** — the agent-backed board: posting/reading/claiming over a coordinator-free
//!   primary discovered on the capability ring, with emergent secondary failover (`Post`/`Ack`
//!   replication + snapshot sync + promotion-on-evaporation).
//!
//! Remaining phases add the HTTP gateway + SDKs and the worked example.

#![deny(unsafe_code)]

use std::collections::{BTreeMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

use bytes::Bytes;
use mycelium::election::{self, Standing};
use mycelium::ring_handover::{
    self, ClaimBook, ClaimedAt, Gate, HandOver, Kinds, Offer, Origin, Phase, Reach, RivalCounters, RivalStats, Round, RoundError,
    Term, Verdict,
};
use mycelium::{CapFilter, Capability, CapabilityReg, GossipAgent, NodeId};

#[cfg(feature = "gateway")]
mod http;
mod rpc;
mod store;
mod wal;
pub use store::{BoardDepth, BoardStats, BoardStore};

/// A typed fact on the board: an attribute map (the matchable surface) plus an opaque payload.
/// Facts are non-destructively *read* by many and destructively *claimed* by at most one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fact {
    /// Board-assigned id; also the claim handle once the fact is claimed.
    pub id: u64,
    /// The matchable surface — string attributes a [`Predicate`] tests (the content-plane analogue
    /// of a capability's attributes). Routing is encoded here, never in the payload.
    pub attributes: BTreeMap<String, String>,
    /// Opaque payload (the substrate never matches on it).
    pub payload: bytes::Bytes,
}

/// One attribute constraint in a [`Predicate`]. Deliberately the capability attribute-filter
/// grammar — equality + presence — **not** unification/structural matching (scope creep until
/// demonstrated; see the crate docs' non-goals).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AttrMatch {
    /// The attribute must be present and equal to this value.
    Equals(String),
    /// The attribute must be present (any value).
    Present,
}

/// A conjunctive predicate over fact attributes: **all** constraints must hold for a fact to match.
/// An empty predicate matches every fact.
///
/// **Constraints on one key are conjunctive too** (engineering review ER29, R11-02): `eq(k, v)` and `present(k)` keep
/// the equality, in either order (presence is implied by it); two different equalities on one key match nothing. Before,
/// the later call replaced the earlier. A key holds its constraints normalised — at most one `Present`, and only when it
/// has no equality; equalities once each — so two predicates that say the same thing compare equal.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Predicate {
    attrs: BTreeMap<String, Vec<AttrMatch>>,
}

impl Predicate {
    /// A predicate matching every fact. Add constraints with [`eq`](Self::eq) / [`present`](Self::present).
    pub fn new() -> Self {
        Self { attrs: BTreeMap::new() }
    }

    /// Require attribute `key` to equal `value` — in addition to whatever `key` already requires.
    pub fn eq(self, key: impl Into<String>, value: impl Into<String>) -> Self {
        self.with(key.into(), AttrMatch::Equals(value.into()))
    }

    /// Require attribute `key` to be present (any value) — implied by an equality on it, so it adds nothing there.
    pub fn present(self, key: impl Into<String>) -> Self {
        self.with(key.into(), AttrMatch::Present)
    }

    /// Add one constraint on `key`, normalised (see the type's doc).
    fn with(mut self, key: String, m: AttrMatch) -> Self {
        let held = self.attrs.entry(key).or_default();
        match m {
            AttrMatch::Present => {
                if held.is_empty() {
                    held.push(AttrMatch::Present);
                }
            }
            AttrMatch::Equals(v) => {
                held.retain(|h| *h != AttrMatch::Present);
                if !held.iter().any(|h| *h == AttrMatch::Equals(v.clone())) {
                    held.push(AttrMatch::Equals(v));
                    // Sorted, so two predicates that say the same thing compare equal whatever the order of the calls.
                    // Wire-neutral: the encoder sends a key's constraints in this order and the decoder rebuilds them
                    // through this builder.
                    held.sort_by(|a, b| match (a, b) {
                        (AttrMatch::Equals(x), AttrMatch::Equals(y)) => x.cmp(y),
                        _ => std::cmp::Ordering::Equal,
                    });
                }
            }
        }
        self
    }

    /// Every `(key, constraint)` pair, in key order — what the wire carries.
    pub(crate) fn constraints(&self) -> impl Iterator<Item = (&str, &AttrMatch)> {
        self.attrs.iter().flat_map(|(k, ms)| ms.iter().map(move |m| (k.as_str(), m)))
    }

    /// True iff every constraint holds against `attributes`.
    pub fn matches(&self, attributes: &BTreeMap<String, String>) -> bool {
        self.constraints().all(|(k, m)| match m {
            AttrMatch::Present => attributes.contains_key(k),
            AttrMatch::Equals(v) => attributes.get(k).is_some_and(|got| got == v),
        })
    }

    /// Number of constraints (0 = match-all), after normalisation: `eq("k", "v").present("k")` is one.
    pub fn len(&self) -> usize {
        self.constraints().count()
    }

    /// Whether this is the match-all predicate.
    pub fn is_empty(&self) -> bool {
        self.attrs.is_empty()
    }
}

/// Errors from the board API.
#[derive(Debug)]
#[non_exhaustive]
pub enum BlackboardError {
    /// Unknown claim id — already acked, already released, re-queued by the in-flight deadline, or
    /// never claimed.
    NotFound,
    /// No node currently serves this board (later phases — role resolution).
    NoProvider,
    /// A `post` refused at admission: the claimable pool stood at the configured
    /// `high_watermark` (item 4 PR 5). Counted in `BoardStats::rejected`; a visible outcome.
    Backpressure { available: u64, high_watermark: u64 },
    /// Transport error talking to the board primary (later phases).
    Rpc(String),
    /// WAL I/O error (persistent boards).
    Io(std::io::Error),
    /// Refused at the claim door (adopter-surface Y11): an exposure rule selected the claim, and the action evaluator
    /// or the exposure gate refused it. Nothing was claimed. Only [`claim_in`](Blackboard::claim_in) returns it.
    Refused(mycelium::door::DoorRefusal),
    /// This board has no next id below 2^53 (ER3-F1): it posts nothing new rather than an id a mirror would refuse, or
    /// wrap its counter. Reached only through a fact, a fence or a WAL naming an id at the edge.
    IdSpaceExhausted,
    /// The node asked is not this board's primary, or is giving the role up to another (issue #1176). Nothing was
    /// posted, claimed or acked: ask again — the ring names the primary within a few `cap_refresh`.
    NotServing,
}

impl std::fmt::Display for BlackboardError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            BlackboardError::NotFound => write!(f, "unknown claim id"),
            BlackboardError::NoProvider => write!(f, "no blackboard primary resolvable"),
            BlackboardError::Backpressure { available, high_watermark } => write!(
                f,
                "post refused at admission: {available} facts available, high watermark {high_watermark}"
            ),
            BlackboardError::Rpc(s) => write!(f, "rpc error: {s}"),
            BlackboardError::Io(e) => write!(f, "wal io error: {e}"),
            BlackboardError::Refused(r) => r.fmt(f),
            BlackboardError::IdSpaceExhausted => write!(f, "id space exhausted: no next id below 2^53"),
            BlackboardError::NotServing => write!(f, "the node asked is not this board's primary now; nothing was done, retry"),
        }
    }
}

/// The resource a claim door names: `bb:{ns}` (a predicate names no single resource).
pub(crate) fn claim_resource(ns: &str) -> String {
    format!("bb:{ns}")
}

/// What a claim did, for the door's record: a fact, nothing, or unknown (a transport error — the primary may have
/// handed one out).
pub(crate) fn claim_outcome(claimed: &Result<Option<Fact>, BlackboardError>) -> mycelium::door::DoorOutcome {
    use mycelium::door::DoorOutcome;
    match claimed {
        Ok(Some(_)) => DoorOutcome::Completed,
        Err(BlackboardError::Rpc(_)) => DoorOutcome::Unknown,
        _ => DoorOutcome::Nothing,
    }
}

impl std::error::Error for BlackboardError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            BlackboardError::Io(e) => Some(e),
            _ => None,
        }
    }
}

impl From<std::io::Error> for BlackboardError {
    fn from(e: std::io::Error) -> Self {
        BlackboardError::Io(e)
    }
}

// ═══════════════════════════════════════════════════════════════════════════════
// Agent-backed board (WS-G / G3 · Phase 3) — emergent roles + failover.
//
// Mirrors the mycelium-tuple-space role pattern: the primary is discovered by capability
// advertisement (`blackboard/{ns}.primary`); a secondary mirrors via Post/Ack replication + an
// initial snapshot and promotes when the primary's capability evaporates (the ring IS the failure
// detector); `Auto` self-elects under the ring's negotiated election rule. No coordinator assigns roles.
// ═══════════════════════════════════════════════════════════════════════════════

/// Role this node plays for a board namespace.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BoardRole {
    /// Advertise as candidate, settle, then become primary (the ring's negotiated election rule —
    /// `mycelium::election`) or secondary.
    Auto,
    /// Serve the board immediately, and never give way: an `Auto` or promoted primary of the same namespace hands over
    /// to this one, and two configured `Primary` boards both go on serving, counted and logged ([`Blackboard::rivals`]).
    Primary,
    /// Mirror the primary and promote when its advertisement evaporates.
    Secondary,
    /// Pure poster/claimer; never serves.
    Client,
}

/// Board configuration.
#[derive(Debug, Clone)]
pub struct BoardConfig {
    /// Namespace, e.g. `"microgrid"`. Must not contain `/`. Advertised as capability
    /// `blackboard`/`{ns}.primary`; RPC kinds are `blackboard.{ns}.claim` etc.
    pub namespace: Arc<str>,
    pub role: BoardRole,
    /// WAL-backed (`true`) or transient (`false`).
    pub persist: bool,
    /// Ignored when `persist` is `false`.
    pub wal_path: PathBuf,
    /// Appends between `fdatasync` calls.
    pub checkpoint_every: u64,
    /// In-flight claim deadline: a claim not acked within this window re-queues the fact
    /// (at-least-once — the "claimer dropped mid-work" path).
    pub claim_timeout_secs: u64,
    /// Capability advertisement refresh. Readers evaporate ads at 3×, so promotion latency after a
    /// primary crash is ≈3× this value.
    pub cap_refresh: Duration,
    /// Admission bound on the claimable pool (item 4 PR 5): a `post` that would take `available`
    /// to or past this is refused with [`BlackboardError::Backpressure`] and counted in
    /// [`BoardStats::rejected`]. `None` = unbounded, the behaviour before v2.8.0. Applies at
    /// admission only — replication and WAL replay never refuse. A self-imposed bound (Tier B),
    /// not a hard one: a burst can briefly overshoot between the check and the insert.
    pub high_watermark: Option<u64>,
}

impl Default for BoardConfig {
    fn default() -> Self {
        Self {
            namespace: Arc::from("board"),
            role: BoardRole::Auto,
            persist: false,
            wal_path: PathBuf::from("board.wal"),
            checkpoint_every: 500,
            claim_timeout_secs: 300,
            cap_refresh: Duration::from_secs(10),
            high_watermark: None,
        }
    }
}

/// Mirror sync-loop ticks (each `cap_refresh`) between digest probes (ER6 PR B).
const DIGEST_PROBE_TICKS: u32 = 3;

/// Consecutive mismatched probes that start a full sync (review I3), whatever the primary's write
/// rate: a lost `Post` or `Ack` is repaired within this many probes — 4 × 3 × `cap_refresh`, two
/// minutes at the default 10 s, plus up to one probe interval before the first mismatch is seen.
/// A sync that repairs nothing (replication was only in flight) doubles the threshold, up to
/// `DIGEST_MISMATCHES_MAX`; a sync that repairs something resets it (review round 2).
const DIGEST_MISMATCHES_TO_SYNC: u32 = 4;

/// The backed-off threshold's ceiling: 32 × 3 × `cap_refresh`, 16 minutes at the default — the
/// worst-case repair time while it holds, and the interval between needless full syncs on a board
/// whose replication is always in flight at probe time.
const DIGEST_MISMATCHES_MAX: u32 = 32;

/// After a primary answers a probe with a full snapshot (older than PR B), probe once in this many
/// (review N1) — each such answer is the whole board.
const LEGACY_PROBE_BACKOFF: u32 = 10;

/// Ticks (each `cap_refresh`) before a hand-over that was given up is tried again; doubled each time, to the maximum.
const RETRY_TICKS: u32 = 10;
const RETRY_TICKS_MAX: u32 = 160;
/// Failed rounds in a row after which a board stops waiting for a winner that is advertised and does not answer.
const GIVE_UP_ROUNDS: u32 = 10;
/// Rounds one attempt to join a primary may take before it starts again on the next tick.
const JOIN_ROUNDS: u32 = 100;

/// What one digest probe found (ER6 PR B).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Probe {
    /// The mirror's vouched facts (with its refused-but-live ids) match the primary's live set.
    Match,
    /// They differ; the primary's next id at this probe (0 without a trailer).
    Mismatch { next_id: u64 },
    /// The primary is older than PR B: its answer was a full snapshot, applied.
    Legacy,
    /// No answer, or no store.
    Unknown,
}

/// An agent-backed board: posting/reading/claiming over a coordinator-free primary discovered on the
/// capability ring, with emergent secondary failover. Construct after `agent.start()`.
pub struct Blackboard {
    agent: Arc<GossipAgent>,
    cfg: BoardConfig,
    store: parking_lot::Mutex<Option<Arc<BoardStore>>>,
    /// This node's role, and the operations now running under it.
    gate: Gate,
    /// Counts role changes: a background task of an earlier role sees it moved, and ends.
    role_gen: AtomicU64,
    /// The RPC handlers are started once each and answer by the role of the moment.
    primary_handlers: AtomicBool,
    mirror_handlers: AtomicBool,
    /// The primary this mirror follows: the one it synced from, and the only one whose records it applies.
    following: parking_lot::Mutex<Option<NodeId>>,
    /// The primary followed sent a record under a term this mirror does not know: join it again.
    rejoin: AtomicBool,
    /// Where each claim made through this handle was granted.
    claims: parking_lot::Mutex<ClaimBook>,
    rivals: RivalCounters,
    primary_reg: parking_lot::Mutex<Option<CapabilityReg>>,
    role_reg: parking_lot::Mutex<Option<CapabilityReg>>,
    /// The primary this mirror last heard from (a replicate, a snapshot), for the promotion-time sync
    /// when a refused fact is pending.
    last_primary: parking_lot::Mutex<Option<NodeId>>,
    /// Set by `shutdown` before it drains the tasks, so an `init_store` racing it aborts the
    /// maintenance task it starts instead of leaving it to hold the store (and the WAL's lock).
    shutting_down: AtomicBool,
    /// Set when a mirrored fact could not be applied (its WAL append was refused): the mirror re-syncs
    /// from the primary, so the fact is re-delivered once the WAL is repaired.
    mirror_gap: AtomicBool,
    /// Mirrored facts a primary's snapshot named acked and this mirror then discarded (ER6).
    mirror_retired: AtomicU64,
    /// Ids the primary's last full snapshot carried live that this mirror refused, remembering
    /// them acked (review I1: an ack lost before an old primary died). Folded into the mirror's
    /// digest, so a refusal no sync can cure does not start a sync every few probes.
    refused_live: parking_lot::Mutex<HashSet<u64>>,
    /// Live facts this mirror holds that the primary's last full snapshot neither carried nor named
    /// acked (ER6, D6c): kept, counted, and left out of the digest. Replaced at each full sync.
    unvouched: parking_lot::Mutex<HashSet<u64>>,
    /// Full syncs a digest mismatch started (ER6 PR B).
    digest_resyncs: AtomicU64,
    /// Test seam: hold each replicated record this long before sending it — replication always in
    /// flight at probe time, with nothing lost.
    #[cfg(test)]
    replicate_delay_ms: AtomicU64,
    /// Test seam: this primary does not look for rivals — the partition is still there.
    #[cfg(test)]
    blind: AtomicBool,
    tasks: parking_lot::Mutex<Vec<tokio::task::JoinHandle<()>>>,
}

impl Blackboard {
    /// Construct the board and start whatever machinery the configured role needs.
    pub async fn new(agent: Arc<GossipAgent>, cfg: BoardConfig) -> Result<Arc<Self>, BlackboardError> {
        let bb = Arc::new(Self {
            agent,
            cfg,
            store: parking_lot::Mutex::new(None),
            gate: Gate::default(),
            role_gen: AtomicU64::new(0),
            primary_handlers: AtomicBool::new(false),
            mirror_handlers: AtomicBool::new(false),
            following: parking_lot::Mutex::new(None),
            rejoin: AtomicBool::new(false),
            claims: parking_lot::Mutex::new(ClaimBook::default()),
            rivals: RivalCounters::default(),
            primary_reg: parking_lot::Mutex::new(None),
            role_reg: parking_lot::Mutex::new(None),
            last_primary: parking_lot::Mutex::new(None),
            shutting_down: AtomicBool::new(false),
            mirror_gap: AtomicBool::new(false),
            mirror_retired: AtomicU64::new(0),
            refused_live: parking_lot::Mutex::new(HashSet::new()),
            unvouched: parking_lot::Mutex::new(HashSet::new()),
            digest_resyncs: AtomicU64::new(0),
            #[cfg(test)]
            replicate_delay_ms: AtomicU64::new(0),
            #[cfg(test)]
            blind: AtomicBool::new(false),
            tasks: parking_lot::Mutex::new(Vec::new()),
        });
        match bb.cfg.role {
            BoardRole::Primary => {
                bb.init_store()?;
                bb.become_primary();
            }
            BoardRole::Secondary => {
                bb.init_store()?;
                bb.become_secondary();
            }
            BoardRole::Auto => {
                let me = Arc::clone(&bb);
                let h = tokio::spawn(async move { me.run_election().await });
                bb.tasks.lock().push(h);
            }
            BoardRole::Client => {}
        }
        // Adopter-surface Y11 (#708's review, finding 1): a raw gateway call of `blackboard.{ns}.claim` — `rpc/call`,
        // `scatter`, `overlay/emit_reliable` — runs the claim door's decision on `bb:{ns}`, as the claim door does —
        // at a gateway node that hosts this board; a gateway without it passes the call undecided.
        let resource = claim_resource(&bb.cfg.namespace);
        bb.agent.register_door_kind(rpc::rpc_kind(&bb.cfg.namespace, "claim"), mycelium::door::OP_BB_CLAIM, Arc::new(move |_: &[u8]| resource.clone()));
        Ok(bb)
    }

    fn init_store(&self) -> Result<(), BlackboardError> {
        let created = {
            let mut g = self.store.lock();
            if g.is_some() {
                return Ok(());
            }
            let store = Arc::new(
                if self.cfg.persist {
                    BoardStore::persistent(&self.cfg.wal_path, self.cfg.checkpoint_every)?
                } else {
                    BoardStore::transient()
                }
                .with_high_watermark(self.cfg.high_watermark),
            );
            store.log_first_term()?;
            *g = Some(Arc::clone(&store));
            store
        };
        // WAL maintenance runs wherever a WAL does — a mirror's too (#597 review, finding 1): the
        // compaction that repairs a writer poisoned by a failed append, and the periodic sync. It ran
        // on the primary only, so a secondary's poisoned WAL refused every later mirrored fact.
        if self.cfg.persist {
            let h = tokio::spawn(async move {
                let mut tick = tokio::time::interval(Duration::from_secs(1));
                tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
                loop {
                    tick.tick().await;
                    let s = Arc::clone(&created);
                    let _ = tokio::task::spawn_blocking(move || s.maintenance_tick()).await;
                }
            });
            let mut tasks = self.tasks.lock();
            if self.shutting_down.load(Ordering::SeqCst) {
                h.abort(); // `shutdown` already drained the tasks; nothing else would stop this one
            } else {
                tasks.push(h);
            }
        }
        Ok(())
    }

    pub(crate) fn store(&self) -> Option<Arc<BoardStore>> {
        self.store.lock().clone()
    }
    pub(crate) fn cfg(&self) -> &BoardConfig {
        &self.cfg
    }
    pub(crate) fn agent(&self) -> &Arc<GossipAgent> {
        &self.agent
    }
    pub(crate) fn gate(&self) -> &Gate {
        &self.gate
    }

    /// What this node saw and did about a second primary of its namespace (issue #1176).
    pub fn rivals(&self) -> RivalStats {
        self.rivals.read()
    }
    /// This board's namespace.
    pub fn namespace(&self) -> &Arc<str> {
        &self.cfg.namespace
    }
    fn store_expect(&self) -> Arc<BoardStore> {
        self.store().expect("serving role requires a store")
    }
    /// Mirrored facts this node discarded because a primary's snapshot named them acked (ER6):
    /// facts completed while this mirror was away, or whose replicated `Ack` was lost.
    pub fn mirror_retired(&self) -> u64 {
        self.mirror_retired.load(Ordering::Relaxed)
    }

    /// Live facts this mirror holds that the primary's last full snapshot could not vouch for
    /// (ER6, D6c) — neither carried nor named acked: kept, not served as the primary's, counted.
    pub fn mirror_unvouched(&self) -> u64 {
        self.unvouched.lock().len() as u64
    }

    /// Full re-syncs this mirror ran because its digest differed from the primary's (ER6 PR B): a
    /// replicated `Post` or `Ack` that was lost.
    pub fn mirror_digest_resyncs(&self) -> u64 {
        self.digest_resyncs.load(Ordering::Relaxed)
    }

    /// A replicated `Ack` for `id`: the primary no longer holds it live (review I1).
    pub(crate) fn forget_refused_live(&self, id: u64) {
        self.refused_live.lock().remove(&id);
    }

    /// Replicated facts this node's store refused because their id is one it remembers acked
    /// (ER6) — a stale re-delivery, or another primary reusing an id. Counted, never re-synced.
    pub fn mirror_refused_acked(&self) -> u64 {
        self.store().map_or(0, |s| s.refused_acked())
    }

    /// Records this node's store refused because the id they name has no next id below 2^53 (ER3-F1): applied, it
    /// would have left the id counter at the edge of `u64` and the next post would have wrapped it to 0. Counted,
    /// logged, never re-synced.
    pub fn mirror_refused_ids(&self) -> u64 {
        self.store().map_or(0, |s| s.refused_ids())
    }

    /// Whether the mirror should re-sync from the primary now.
    /// Not while this mirror's WAL refuses appends: every fact would be refused again and the
    /// primary's whole board re-fetched per tick (#597 re-review, finding 2). The gap waits.
    fn should_resync(&self) -> bool {
        if self.store().is_some_and(|s| s.wal_refusing()) {
            return false;
        }
        self.mirror_gap.swap(false, Ordering::AcqRel)
    }

    /// The node a promotion should sync from first: the primary this mirror last heard from, when a
    /// refused fact is pending — it may still answer (a graceful step-down, a blip), and otherwise
    /// the refused fact is lost with it (#597 re-review, finding 3).
    fn promotion_sync_target(&self) -> Option<NodeId> {
        if !self.mirror_gap.load(Ordering::Acquire) {
            return None;
        }
        self.last_primary.lock().clone()
    }

    /// Remember the primary this mirror last heard from.
    pub(crate) fn note_primary_seen(&self, node: &NodeId) {
        *self.last_primary.lock() = Some(node.clone());
    }

    /// A mirrored fact's WAL append was refused (it was not applied, so a re-delivery applies it):
    /// ask the mirror to re-sync from the primary.
    pub(crate) fn note_mirror_gap(&self, id: u64, e: &BlackboardError) {
        tracing::error!(id, error = %e, "blackboard: mirror fact refused; it is re-fetched once the WAL is repaired");
        self.mirror_gap.store(true, Ordering::Release);
    }

    /// The store refused to open (a corrupt WAL, a second owner, an unreadable file): say why — the
    /// error names the file and, for corruption, the byte — and withdraw the candidacy, so the ring
    /// does not keep electing a node that cannot serve (#597 review, finding 2).
    fn withdraw_after_store_refusal(&self, e: &BlackboardError) {
        tracing::error!(
            ns = %self.cfg.namespace,
            wal = %self.cfg.wal_path.display(),
            error = %e,
            "blackboard: the store refused to open; withdrawing the candidacy and staying client"
        );
        *self.role_reg.lock() = None;
    }

    // ── Role assumption ──────────────────────────────────────────────────────

    /// Serve: from a mirror, a new term first, so nothing issued here can be mistaken for the old primary's.
    /// `false`, and nothing changed, when the mirror is at that moment being emptied into another primary's.
    fn become_primary(self: &Arc<Self>) -> bool {
        if !self.gate.shift(Phase::Mirroring, Phase::Changing) && !self.gate.shift(Phase::Idle, Phase::Changing) {
            return false;
        }
        let store = self.store_expect();
        if let Err(e) = store.begin_term() {
            tracing::error!(ns = %self.cfg.namespace, error = %e, "blackboard: the new primary's term is not in its log");
        }
        *self.following.lock() = None;
        let role = self.role_gen.fetch_add(1, Ordering::SeqCst) + 1;
        let mut tasks = Vec::new();
        if !self.primary_handlers.swap(true, Ordering::SeqCst) {
            tasks = rpc::spawn_primary_handlers(self);
        }
        self.gate.set(Phase::Serving);
        self.advertise_primary();

        // Re-queue scan: claims not acked within the deadline return to claimable (at-least-once).
        {
            let me = Arc::clone(self);
            let timeout = Duration::from_secs(self.cfg.claim_timeout_secs);
            tasks.push(tokio::spawn(async move {
                let mut tick = tokio::time::interval(Duration::from_secs(30));
                tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
                loop {
                    tick.tick().await;
                    if me.role_gen.load(Ordering::SeqCst) != role {
                        return;
                    }
                    for id in store.requeue_expired(timeout) {
                        tracing::warn!(id, "blackboard: re-queued expired in-flight claim");
                    }
                }
            }));
        }
        let me = Arc::clone(self);
        tasks.push(tokio::spawn(async move { me.watch_rivals(role).await }));

        self.keep(tasks);
        tracing::info!(ns = %self.cfg.namespace, "blackboard: serving as primary");
        true
    }

    fn advertise_primary(&self) {
        let cap = election::holder_attributes(self.pinned())
            .into_iter()
            .fold(Capability::new("blackboard", format!("{}.primary", self.cfg.namespace)), |c, (k, v)| c.with(k, v));
        let reg = self.agent.capabilities().advertise_capability(cap, self.cfg.cap_refresh);
        *self.primary_reg.lock() = Some(reg);
        *self.role_reg.lock() = None; // retract the candidate, secondary or draining ad
    }

    fn advertise_role(&self, role: &str) {
        let cap = Capability::new("blackboard", format!("{}.{role}", self.cfg.namespace));
        let reg = self.agent.capabilities().advertise_capability(cap, self.cfg.cap_refresh);
        *self.role_reg.lock() = Some(reg);
    }

    /// An operator configured this node as the primary.
    fn pinned(&self) -> bool {
        self.cfg.role == BoardRole::Primary
    }

    /// Hold a role's tasks for `shutdown`, letting go of the ones that ended.
    fn keep(&self, new: Vec<tokio::task::JoinHandle<()>>) {
        let mut tasks = self.tasks.lock();
        if self.shutting_down.load(Ordering::SeqCst) {
            new.iter().for_each(|t| t.abort());
            return;
        }
        tasks.retain(|t| !t.is_finished());
        tasks.extend(new);
    }

    // ── A second primary (issue #1176) ───────────────────────────────────────

    /// A primary goes on looking for another of its namespace. Seen on two ticks in a row, the ring's own rule says
    /// which stands ([`election::standing`]); the other gives way. A hand-over that had to be given up is not tried
    /// again for a while, longer each time, so a link that comes and goes does not make the role do the same.
    async fn watch_rivals(self: Arc<Self>, role: u64) {
        let mut tick = tokio::time::interval(self.cfg.cap_refresh);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let mut last: Option<NodeId> = None;
        let mut seeing = false;
        let (mut wait, mut backoff) = (0u32, RETRY_TICKS);
        loop {
            tick.tick().await;
            if self.role_gen.load(Ordering::SeqCst) != role {
                return;
            }
            #[cfg(test)]
            if self.blind.load(Ordering::SeqCst) {
                continue;
            }
            wait = wait.saturating_sub(1);
            let holders = self.resolve_role_pairs("primary");
            let me = self.agent.node_id();
            self.rivals.rivals.store(holders.iter().filter(|(n, _)| n != me).count() as u64, Ordering::Relaxed);
            let standing = election::standing(&self.ring(), me, self.pinned(), &holders);
            if standing != Standing::Alone && !seeing {
                self.rivals.detected.fetch_add(1, Ordering::Relaxed);
                if standing == Standing::Contested {
                    self.rivals.pinned_conflicts.fetch_add(1, Ordering::Relaxed);
                }
                let others: Vec<String> = holders.iter().filter(|(n, _)| n != me).map(|(n, _)| n.to_string()).collect();
                tracing::warn!(ns = %self.cfg.namespace, ?others, ?standing, "blackboard: another primary of this namespace");
            }
            seeing = standing != Standing::Alone;
            let Standing::Yields(to) = standing else {
                last = None;
                continue;
            };
            if last.as_ref() != Some(&to) {
                last = Some(to);
                continue;
            }
            if wait == 0 {
                if self.give_way(to).await {
                    return;
                }
                last = None;
                wait = backoff;
                backoff = (backoff * 2).min(RETRY_TICKS_MAX);
            }
        }
    }

    /// Hand over to `to` and become its mirror. Nothing changes until `to` has answered as the primary. From then this
    /// board takes nothing new: it finishes the claims it handed out, sends the rest, and is a mirror once the winner
    /// has confirmed every fact. If the winner goes and no other primary is left, it serves again with all it had.
    async fn give_way(self: &Arc<Self>, to: NodeId) -> bool {
        if self.store_expect().holds_unsendable() {
            tracing::error!(ns = %self.cfg.namespace, %to,
                "blackboard: another primary stands, but a fact here is too large to send to it; still serving, so nothing is lost");
            return false;
        }
        if ring_handover::hello(&self.agent, &self.exchange(), &to).await.is_err() || !self.gate.shift(Phase::Serving, Phase::Draining) {
            return false;
        }
        self.gate.quiesce().await;
        tracing::warn!(ns = %self.cfg.namespace, %to, "blackboard: giving way to another primary; handing over");
        self.advertise_role("draining");
        *self.primary_reg.lock() = None;
        let store = self.store_expect();
        let lease = Duration::from_secs(self.cfg.claim_timeout_secs);
        let pause = self.cfg.cap_refresh.min(Duration::from_secs(1));
        let mut to = Some(to);
        let mut told = HashSet::new();
        let (mut alone, mut failed) = (0u32, 0u32);
        loop {
            store.requeue_expired(lease);
            let next = match election::standing(&self.ring(), self.agent.node_id(), false, &self.resolve_role_pairs("primary")) {
                Standing::Yields(w) => Some(w),
                _ => None,
            };
            if next != to {
                told.clear(); // what one winner was told another was not
            }
            to = next;
            let Some(winner) = &to else {
                alone += 1;
                if alone >= 2 {
                    break;
                }
                tokio::time::sleep(self.cfg.cap_refresh).await;
                continue;
            };
            alone = 0;
            match self.exchange_round(winner, &mut told, Reach::All).await {
                Ok(round) => {
                    failed = 0;
                    if round.done && self.empty_into(winner, round, &told, Phase::Draining).await {
                        self.rivals.stepped_down.fetch_add(1, Ordering::Relaxed);
                        self.become_secondary();
                        return true;
                    }
                }
                Err(e) => {
                    failed += 1;
                    tracing::warn!(ns = %self.cfg.namespace, to = %winner, ?e, failed, "blackboard: a hand-over round failed");
                    if failed >= GIVE_UP_ROUNDS {
                        break;
                    }
                }
            }
            tokio::time::sleep(pause).await;
        }
        if self.gate.shift(Phase::Draining, Phase::Serving) {
            self.rivals.abandoned.fetch_add(1, Ordering::Relaxed);
            tracing::warn!(ns = %self.cfg.namespace, "blackboard: the hand-over was given up; serving again");
            self.advertise_primary();
        }
        false
    }

    /// One round with `to`, its results applied here.
    async fn exchange_round(self: &Arc<Self>, to: &NodeId, told: &mut HashSet<u64>, reach: Reach) -> Result<Round, RoundError> {
        let store = self.store_expect();
        let round = ring_handover::round(&self.agent, &self.exchange(), to, &*store, told, reach).await?;
        self.rivals.handed_over.fetch_add(round.sent as u64, Ordering::Relaxed);
        for id in &round.completed {
            if let Err(e) = store.discard(*id) {
                tracing::error!(id, error = %e, "blackboard: a fact another primary completed: its ack is not logged");
            }
            told.insert(*id);
            // This board's own mirrors, while it still has any: a mirror joining a primary speaks for nobody.
            if self.gate.phase() == Phase::Draining {
                self.replicate(rpc::enc_replicate_ack(*id));
            }
        }
        Ok(round)
    }

    /// After a round that left nothing behind: replace this store by a mirror of `to`'s. Checked again with every
    /// operation stopped, since a claim can end between the round and here. The snapshot is fetched first, so there is
    /// no moment at which this node has let go of the facts and the winner's death would lose them here.
    async fn empty_into(self: &Arc<Self>, to: &NodeId, round: Round, told: &HashSet<u64>, from: Phase) -> bool {
        let snapshot = self.fetch_snapshot(to.clone()).await;
        // A board larger than a frame has no snapshot to give; a winner that is gone has none either, and must be told apart.
        if snapshot.is_none() && ring_handover::hello(&self.agent, &self.exchange(), to).await.is_err() {
            return false;
        }
        if !self.gate.shift(from, Phase::Changing) {
            return false;
        }
        self.gate.quiesce().await;
        let store = self.store_expect();
        let all_there = store.held().iter().all(|(id, movable)| *movable && round.settled.contains(id))
            && store.completed().iter().all(|id| told.contains(id));
        let emptied = all_there
            && store
                .restart_as_mirror(round.terms)
                .inspect_err(|e| tracing::error!(error = %e, "blackboard: the store could not be emptied; still handing over"))
                .is_ok();
        if emptied {
            self.refused_live.lock().clear();
            self.unvouched.lock().clear();
            if let Some(resp) = snapshot {
                self.apply_snapshot(&resp);
            }
        }
        self.gate.set(from);
        emptied
    }

    /// Join `to` as its mirror. A store with no past, or one whose history the primary shares, keeps what it has and
    /// sends only facts the primary certainly never held. Any other — a former primary's, back from its log, or a
    /// mirror whose primary died giving way — hands over everything first: its numbers do not mean there what they
    /// mean here.
    async fn join(self: &Arc<Self>, to: &NodeId) -> bool {
        let store = self.store_expect();
        let Ok(terms) = ring_handover::hello(&self.agent, &self.exchange(), to).await else { return false };
        let shared = store.blank() || store.within(&terms);
        let mut told = HashSet::new();
        for _ in 0..JOIN_ROUNDS {
            if self.gate.phase() != Phase::Mirroring {
                return false;
            }
            if shared && store.blank() {
                break;
            }
            let reach = if shared { Reach::Join } else { Reach::All };
            let Ok(round) = self.exchange_round(to, &mut told, reach).await else { return false };
            if !round.done {
                continue;
            }
            if shared {
                break;
            }
            return self.empty_into(to, round, &told, Phase::Mirroring).await;
        }
        shared && store.follow_terms(terms).is_ok()
    }

    /// Enter to apply what `from` sent: only while this node mirrors, and follows it. An answer that comes back after the
    /// mirror promoted, or was emptied into another primary's, is of another history and must not land in this one.
    pub(crate) fn enter_to_apply(&self, from: &NodeId) -> Option<ring_handover::Pass<'_>> {
        let pass = self.gate.enter_to_mirror()?;
        (self.following.lock().as_ref() == Some(from)).then_some(pass)
    }

    /// Whether this mirror knows the `term` its primary sends under; if not, it joins the primary again.
    pub(crate) fn knows_term(&self, term: u64) -> bool {
        let known = self.store().is_some_and(|s| s.terms().iter().any(|t| t.token == term));
        if !known {
            self.rejoin.store(true, Ordering::Release);
        }
        known
    }

    pub(crate) fn serve_offer(self: &Arc<Self>, offer: &Offer) -> Result<(Vec<Term>, Vec<Verdict>), BlackboardError> {
        let _pass = self.gate.enter().ok_or(BlackboardError::NotServing)?;
        let (terms, verdicts, completed) = self.store_expect().answer(offer)?;
        for id in completed {
            self.replicate(rpc::enc_replicate_ack(id));
        }
        Ok((terms, verdicts))
    }

    /// Take in facts another primary handed over, each under the id this one gave it; answered once they are in the log
    /// and the log is synced, because the sender lets go of them on that answer.
    pub(crate) fn serve_adopt(self: &Arc<Self>, facts: Vec<(Origin, Fact)>) -> Result<usize, BlackboardError> {
        let _pass = self.gate.enter().ok_or(BlackboardError::NotServing)?;
        let store = self.store_expect();
        let mut n = 0;
        for (at, f) in facts {
            if !store.knows(at) {
                continue; // asked for by another primary, under a term this one never had
            }
            n += 1;
            if store.apply_with_id(at.id, f.attributes.clone(), f.payload.clone())? == store::PostOutcome::Applied {
                self.rivals.taken_over.fetch_add(1, Ordering::Relaxed);
                self.replicate(rpc::enc_replicate_post(&f));
            }
        }
        store.sync()?;
        Ok(n)
    }

    fn exchange(&self) -> Kinds {
        Kinds { offer: rpc::rpc_kind(&self.cfg.namespace, "offer"), adopt: rpc::rpc_kind(&self.cfg.namespace, "adopt") }
    }

    /// The ring's own name, which is what makes rendezvous spread: two rings must order the same candidates
    /// differently, or every ring lands on one node (P10 — a coordinator nobody declared).
    fn ring(&self) -> String {
        let ns = &self.cfg.namespace;
        format!("blackboard/{ns}.primary")
    }

    fn become_secondary(self: &Arc<Self>) {
        let role = self.role_gen.fetch_add(1, Ordering::SeqCst) + 1;
        *self.following.lock() = None;
        self.rejoin.store(false, Ordering::Release);
        self.rivals.rivals.store(0, Ordering::Relaxed);
        let mut tasks = Vec::new();
        if !self.mirror_handlers.swap(true, Ordering::SeqCst) {
            tasks = rpc::spawn_mirror_handlers(self);
        }
        self.gate.set(Phase::Mirroring);
        self.advertise_role("secondary");

        // Initial sync: pull the primary's current live facts so the mirror is COMPLETE before this
        // secondary could ever be promoted. Live Post/Ack replication only ships facts posted *while
        // this secondary is present*, so a single-shot sync that hit a transient-unresolvable primary
        // (fresh ring / just-elected primary) left a PARTIAL mirror — and a later failover silently
        // lost the pre-join backlog while the operator believed redundancy was restored. Retry each
        // interval until it drains once, or until this node promotes. Ported from the tuple-space
        // join-time backfill after audit 2026-07-15 pass 3 found the blackboard lacked the retry.
        {
            let me = Arc::clone(self);
            let interval = self.cfg.cap_refresh;
            tasks.push(tokio::spawn(async move {
                let mut tick = tokio::time::interval(interval);
                tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
                loop {
                    tick.tick().await;
                    if me.role_gen.load(Ordering::SeqCst) != role {
                        return; // promoted while waiting — it now owns the full board
                    }
                    // The primary this mirror follows, or the one the ring prefers, joined first (issue #1176).
                    let followed = me.following.lock().clone();
                    let primary = match followed {
                        Some(f) => f,
                        None => {
                            let Ok(p) = me.resolve_primary() else { continue };
                            if !me.join(&p).await {
                                continue;
                            }
                            *me.following.lock() = Some(p.clone());
                            p
                        }
                    };
                    if me.sync_from(primary.clone()).await {
                        tracing::info!(ns = %me.cfg.namespace, "blackboard: initial mirror sync drained");
                        // Drained once. Stay, to re-sync whenever a mirrored fact was refused
                        // (`mirror_gap`), so it is re-delivered after the WAL repairs — and, every
                        // `DIGEST_PROBE_TICKS`, to compare digests with the primary (ER6 PR B):
                        // `threshold` consecutive mismatches start a full sync, which repairs a lost
                        // `Post` or `Ack`. Replication in flight at probe time also mismatches, and
                        // no sync cures that: a sync that retired nothing and refetched nothing the
                        // primary issued before the streak began doubles `threshold`, up to
                        // `DIGEST_MISMATCHES_MAX`; one that repaired something resets it. Against a
                        // primary older than PR B, whose answer is a full snapshot, the probe backs
                        // off to one in `LEGACY_PROBE_BACKOFF`.
                        let mut ticks: u32 = 0;
                        let mut mismatches: u32 = 0;
                        let mut threshold = DIGEST_MISMATCHES_TO_SYNC;
                        let mut floor: Option<u64> = None;
                        let mut skip: u32 = 0;
                        loop {
                            tick.tick().await;
                            if me.role_gen.load(Ordering::SeqCst) != role {
                                return;
                            }
                            if me.rejoin.swap(false, Ordering::AcqRel) {
                                *me.following.lock() = None;
                            }
                            if me.following.lock().as_ref() != Some(&primary) || me.should_resync() {
                                break;
                            }
                            ticks = ticks.wrapping_add(1);
                            if !ticks.is_multiple_of(DIGEST_PROBE_TICKS) {
                                continue;
                            }
                            if skip > 0 {
                                skip -= 1;
                                continue;
                            }
                            match me.probe_primary(&primary).await {
                                Probe::Mismatch { next_id } => {
                                    mismatches += 1;
                                    // The primary's next id when the streak began: a fact below it
                                    // that a sync brings had time to arrive by replication.
                                    let streak_floor = *floor.get_or_insert(next_id);
                                    if mismatches >= threshold {
                                        me.digest_resyncs.fetch_add(1, Ordering::Relaxed);
                                        tracing::warn!(ns = %me.cfg.namespace, mismatches,
                                            "blackboard: the mirror's digest differs from the primary's — re-syncing");
                                        mismatches = 0;
                                        floor = None;
                                        match me.digest_resync(&primary, streak_floor).await {
                                            Some(0) => {
                                                threshold = (threshold * 2).min(DIGEST_MISMATCHES_MAX);
                                                tracing::info!(ns = %me.cfg.namespace, threshold,
                                                    "blackboard: the re-sync repaired nothing (replication in flight); backing the probe off");
                                            }
                                            Some(_) => threshold = DIGEST_MISMATCHES_TO_SYNC,
                                            None => {}
                                        }
                                    }
                                }
                                Probe::Match => {
                                    mismatches = 0;
                                    floor = None;
                                }
                                Probe::Legacy => {
                                    mismatches = 0;
                                    floor = None;
                                    skip = LEGACY_PROBE_BACKOFF - 1;
                                }
                                Probe::Unknown => {}
                            }
                        }
                    }
                    // Unreachable / partial: retry next tick.
                }
            }));
        }

        // Promotion watch: the capability ring IS the failure detector.
        //
        // "Evaporated" means *was there, then gone*. An empty resolve of `.primary` before this watch
        // has ever SEEN the primary's advertisement is startup propagation lag, not failure — on a
        // CPU-starved host the first sighting can take many intervals, and promoting on lag creates a
        // split-brain primary that never demotes (the tuple-space #150/S13 failure). Audit 2026-07-15
        // pass 3 found the blackboard promoted after just two empty resolves with neither a
        // seen-primary gate nor an orphan grace — porting the tuple-space guard. Before first sight
        // the watch promotes only after a much longer orphan grace: the primary may genuinely be dead
        // while this secondary (re)starts, so availability still needs a bounded path; propagation lag
        // does not survive 10 intervals.
        {
            let me = Arc::clone(self);
            let interval = self.cfg.cap_refresh;
            tasks.push(tokio::spawn(async move {
                let mut tick = tokio::time::interval(interval);
                tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
                let mut seen_primary = false;
                let mut unseen_ticks: u32 = 0;
                const ORPHAN_GRACE_TICKS: u32 = 10;
                loop {
                    tick.tick().await;
                    if me.role_gen.load(Ordering::SeqCst) != role {
                        return;
                    }
                    if me.primary_in_sight() {
                        seen_primary = true;
                        continue;
                    }
                    if seen_primary {
                        // Was there, now gone — confirm one interval later (split-brain guard).
                        tokio::time::sleep(interval).await;
                        if me.primary_in_sight() {
                            continue;
                        }
                        // The one followed is gone and another serves: join that one, do not add a third.
                        if !me.resolve_role("primary").is_empty() {
                            *me.following.lock() = None;
                            continue;
                        }
                        tracing::warn!(ns = %me.cfg.namespace, "blackboard: primary evaporated — promoting");
                    } else {
                        // Never seen: propagation lag until the orphan grace expires.
                        unseen_ticks += 1;
                        if unseen_ticks < ORPHAN_GRACE_TICKS {
                            continue;
                        }
                        tracing::warn!(ns = %me.cfg.namespace, ticks = ORPHAN_GRACE_TICKS,
                            "blackboard: no primary ever seen within the orphan grace — promoting");
                    }
                    if let Some(old) = me.promotion_sync_target() {
                        if me.sync_from(old).await {
                            me.mirror_gap.store(false, Ordering::Release);
                            tracing::info!(ns = %me.cfg.namespace, "blackboard: re-synced a pending gap before promoting");
                        } else {
                            tracing::error!(ns = %me.cfg.namespace,
                                "blackboard: promoting with a mirror gap the old primary could not fill — facts refused by this mirror's WAL may be missing");
                        }
                    }
                    if me.become_primary() {
                        return;
                    }
                }
            }));
        }

        self.keep(tasks);
        tracing::info!(ns = %self.cfg.namespace, "blackboard: mirroring as secondary");
    }

    /// Whether the primary this mirror depends on is still there: the one it follows, serving or giving way — or, before
    /// it follows one, any.
    fn primary_in_sight(&self) -> bool {
        let followed = self.following.lock().clone();
        let there = |role: &str| {
            let nodes = self.resolve_role(role);
            followed.as_ref().map_or(!nodes.is_empty(), |f| nodes.contains(f))
        };
        there("primary") || there("draining")
    }

    async fn run_election(self: Arc<Self>) {
        let ns = &self.cfg.namespace;
        // The candidate ad carries which election rules this build can compute, so the ring
        // negotiates rather than flag-days (`mycelium::election`). On the *candidate*, not the
        // primary: the negotiation is over who might win, not over who did.
        let (attr, value) = election::rule_attribute();
        let reg = self.agent.capabilities().advertise_capability(
            Capability::new("blackboard", format!("{ns}.candidate")).with(attr, value),
            self.cfg.cap_refresh,
        );
        *self.role_reg.lock() = Some(reg);

        // A node elects itself only on a view that held still for the last interval of the settle, and — when it was
        // given peers to find — not before it has heard from another node, for a bounded time (issue #1176): a node
        // restarted under its old address sends at once and is sent nothing until its peers' reconnect backoff ends. A
        // node with no bootstrap peers waits no longer than the settle.
        let settle = (self.cfg.cap_refresh * 2).max(Duration::from_secs(2));
        tokio::time::sleep(settle - self.cfg.cap_refresh).await;
        let mut view = self.candidates();
        let config = self.agent.config();
        let grace = Duration::from_secs(if config.bootstrap_peers.is_empty() { 0 } else { config.reconnect_backoff_secs * 2 });
        let deaf_until = tokio::time::Instant::now() + self.cfg.cap_refresh + grace;
        loop {
            tokio::time::sleep(self.cfg.cap_refresh).await;
            if !self.resolve_role("primary").is_empty() {
                match self.init_store() {
                    Ok(()) => self.become_secondary(),
                    Err(e) => self.withdraw_after_store_refusal(&e),
                }
                return;
            }
            let before = std::mem::replace(&mut view, self.candidates());
            if !self.heard_another() && tokio::time::Instant::now() < deaf_until {
                continue;
            }
            // A board giving way will be somebody's mirror, or serve again; either way the ring has its primary.
            if before != view || !self.resolve_role("draining").is_empty() {
                continue;
            }
            let candidates = self.resolve_role_pairs("candidate");
            if election::elect(&self.ring(), &candidates) == Some(self.agent.node_id()) {
                match self.init_store() {
                    Ok(()) => {
                        self.become_primary();
                    }
                    Err(e) => self.withdraw_after_store_refusal(&e),
                }
                return;
            }
        }
    }

    /// Whether any other node's advertisement, of any capability, has reached this one.
    fn heard_another(&self) -> bool {
        let own = format!("cap/{}/", self.agent.node_id());
        self.agent.kv().scan_prefix("cap/").iter().any(|(key, _)| !key.starts_with(&own))
    }

    /// Every candidate now resolved, in one order.
    fn candidates(&self) -> Vec<String> {
        let mut v: Vec<String> = self.resolve_role("candidate").iter().map(NodeId::to_string).collect();
        v.sort();
        v
    }

    /// One snapshot RPC to `primary`, applied into the mirror. `true` iff a full snapshot was fetched and applied — the
    /// caller retries until this drains once, so a primary that does not answer cannot leave a partial mirror (audit
    /// 2026-07-15 pass 3).
    async fn sync_from(self: &Arc<Self>, primary: NodeId) -> bool {
        let Some(resp) = self.fetch_snapshot(primary.clone()).await else { return false };
        let Some(_pass) = self.enter_to_apply(&primary) else { return false };
        self.apply_snapshot(&resp)
    }

    /// A full snapshot from `primary`, or `None` if it did not answer.
    async fn fetch_snapshot(self: &Arc<Self>, primary: NodeId) -> Option<Bytes> {
        self.note_primary_seen(&primary);
        let kind = rpc::rpc_kind(&self.cfg.namespace, "snapshot");
        let resp = self.agent.service().rpc_call(primary, kind, Bytes::new(), Duration::from_secs(10)).await.ok()?;
        (resp.first() == Some(&rpc::ST_OK)).then_some(resp)
    }

    /// The full sync a digest mismatch starts (review round 2): how many facts it repaired —
    /// retired, or refetched with an id below `floor` (issued before the mismatch streak began, so
    /// not merely in flight) — or `None` if no sync was applied.
    async fn digest_resync(self: &Arc<Self>, primary: &NodeId, floor: u64) -> Option<u64> {
        let resp = self.fetch_snapshot(primary.clone()).await?;
        let _pass = self.enter_to_apply(primary)?;
        self.apply_snapshot_counted(&resp, floor)
    }

    /// One digest probe (ER6 PR B): ask the primary for its digest only, refresh the id fence from
    /// its next id, and compare its live set with this mirror's vouched facts. A primary older than
    /// PR B answers a full snapshot, which is applied as a sync.
    async fn probe_primary(self: &Arc<Self>, primary: &NodeId) -> Probe {
        let kind = rpc::rpc_kind(&self.cfg.namespace, "snapshot");
        let Ok(resp) = self
            .agent
            .service()
            .rpc_call(primary.clone(), kind, Bytes::from_static(&[rpc::SNAP_REQ_DIGEST]), Duration::from_secs(10))
            .await
        else {
            return Probe::Unknown;
        };
        let Ok(decoded) = rpc::dec_snapshot_resp(&resp) else { return Probe::Unknown };
        let Some(_pass) = self.enter_to_apply(primary) else { return Probe::Unknown };
        let Some(digest) = decoded.digest else {
            self.apply_snapshot(&resp);
            return Probe::Legacy;
        };
        self.compare_digest(decoded.trailer.map(|t| t.next_id), digest)
    }

    /// Fence past the primary's next id, then compare its digest with this mirror's over vouched
    /// facts. The unvouched set is cloned and released before the store's lock (row 29 then row 27,
    /// never nested).
    pub(crate) fn compare_digest(&self, next_id: Option<u64>, digest: rpc::SnapshotDigest) -> Probe {
        let Some(store) = self.store() else { return Probe::Unknown };
        if let Some(n) = next_id
            && let Err(e) = store.fence_past(n)
        {
            tracing::error!(next_id = n, error = %e, "blackboard: the mirror's id fence was set but not logged");
        }
        let unvouched = self.unvouched.lock().clone();
        let refused = self.refused_live.lock().clone();
        let (mut count, mut mix) = store.live_digest(&unvouched);
        // Held live on the primary, refused here as acked (review I1): counted as the primary's,
        // since no sync will bring them.
        for id in refused {
            count += 1;
            mix ^= store::digest_mix(id);
        }
        if (count, mix) == (digest.count, digest.mix) { Probe::Match } else { Probe::Mismatch { next_id: next_id.unwrap_or(0) } }
    }

    /// Apply a primary's snapshot response into this mirror (ER6, D6a). **Positive evidence, never
    /// absence:** a fact the snapshot lacks is kept unless the primary names its id acked — a mirror
    /// that holds a fact the primary never did (a promoted mirror's, an unvouched one) keeps it. In
    /// order: each id the trailer names acked is discarded (and remembered, so the facts below cannot
    /// bring it back); the facts are added; the id fence moves past the primary's next id. A snapshot
    /// with no trailer (a primary older than ER6) only adds, as before. `true` iff it applied.
    pub(crate) fn apply_snapshot(&self, resp: &Bytes) -> bool {
        self.apply_snapshot_counted(resp, 0).is_some()
    }

    /// [`apply_snapshot`](Self::apply_snapshot), returning how many facts it repaired: retired,
    /// or applied with an id below `floor`. `None` if nothing was applied.
    fn apply_snapshot_counted(&self, resp: &Bytes, floor: u64) -> Option<u64> {
        let (Ok(rpc::DecodedSnapshot { facts, trailer, .. }), Some(store)) = (rpc::dec_snapshot_resp(resp), self.store()) else {
            return None;
        };
        let mut repaired = 0u64;
        let carried: HashSet<u64> = facts.iter().map(|f| f.id).collect();
        if let Some(t) = &trailer {
            let mut retired = 0u64;
            for id in t.acked_ids() {
                match store.discard(id) {
                    Ok(true) => retired += 1,
                    Ok(false) => {}
                    // The fact stays live in the log (at-least-once); the memory holds the id, so
                    // it is not served again before a restart.
                    Err(e) => tracing::error!(id, error = %e, "blackboard: a retired mirror fact's ack not logged"),
                }
            }
            repaired += retired;
            if retired > 0 {
                self.mirror_retired.fetch_add(retired, Ordering::Relaxed);
                tracing::info!(ns = %self.cfg.namespace, retired, "blackboard: retired mirrored facts the primary reports acked");
            }
        }
        let mut refused = HashSet::new();
        for f in facts {
            let id = f.id;
            match store.apply_with_id(id, f.attributes, f.payload) {
                Ok(store::PostOutcome::Refused) => {
                    refused.insert(id); // counted by the store
                }
                Ok(store::PostOutcome::Applied) if id < floor => repaired += 1,
                Ok(_) => {}
                Err(e) => self.note_mirror_gap(id, &e),
            }
        }
        *self.refused_live.lock() = refused;
        if let Some(t) = &trailer {
            if let Err(e) = store.fence_past(t.next_id) {
                tracing::error!(next_id = t.next_id, error = %e, "blackboard: the mirror's id fence was set but not logged");
            }
            // What this mirror holds that the primary neither carried nor named acked (D6c): kept and
            // counted, and left out of the digest. Only an ER6 primary's snapshot is complete enough
            // to say so; facts replicated after it was read are vouched by their own `Post`.
            let unvouched: HashSet<u64> = store.live_ids().into_iter().filter(|id| !carried.contains(id) && *id < t.next_id).collect();
            if !unvouched.is_empty() {
                tracing::warn!(ns = %self.cfg.namespace, unvouched = unvouched.len(),
                    "blackboard: the mirror holds facts the primary cannot vouch for; kept (at-least-once)");
            }
            *self.unvouched.lock() = unvouched;
        }
        Some(repaired) // a full snapshot (possibly empty) was applied — the mirror is now complete
    }

    // ── Serving paths (primary) ──────────────────────────────────────────────

    pub(crate) fn serve_post(self: &Arc<Self>, attrs: BTreeMap<String, String>, payload: Bytes) -> Result<u64, BlackboardError> {
        let _pass = self.gate.enter().ok_or(BlackboardError::NotServing)?;
        let store = self.store_expect();
        let id = store.post(attrs.clone(), payload.clone())?;
        self.replicate(rpc::enc_replicate_post(&Fact { id, attributes: attrs, payload }));
        Ok(id)
    }
    pub(crate) fn serve_read(&self, pred: &Predicate) -> Result<Vec<Fact>, BlackboardError> {
        let _pass = self.gate.enter().ok_or(BlackboardError::NotServing)?;
        Ok(self.store_expect().read(pred))
    }
    /// The claimed fact, and the term its id is of.
    pub(crate) fn serve_claim(&self, pred: &Predicate) -> Result<Option<(Fact, u64)>, BlackboardError> {
        let _pass = self.gate.enter().ok_or(BlackboardError::NotServing)?;
        let store = self.store_expect();
        Ok(store.claim(pred)?.map(|f| {
            let term = store.name(f.id).native.term;
            (f, term)
        }))
    }
    pub(crate) fn serve_ack(self: &Arc<Self>, id: u64, term: u64) -> Result<(), BlackboardError> {
        let _pass = self.gate.enter_to_finish().ok_or(BlackboardError::NotServing)?;
        self.store_of_claim(id, term)?.ack(id)?;
        self.replicate(rpc::enc_replicate_ack(id));
        Ok(())
    }
    pub(crate) fn serve_release(&self, id: u64, term: u64) -> Result<(), BlackboardError> {
        let _pass = self.gate.enter_to_finish().ok_or(BlackboardError::NotServing)?;
        self.store_of_claim(id, term)?.release(id)
    }
    /// The store, if the claim `(id, term)` can be one it granted: another board's number names nothing here.
    fn store_of_claim(&self, id: u64, term: u64) -> Result<Arc<BoardStore>, BlackboardError> {
        let store = self.store_expect();
        if term != 0 && !store.knows(Origin { term, id }) {
            return Err(BlackboardError::NotFound);
        }
        Ok(store)
    }

    /// Fire-and-forget replication of a `Post`/`Ack` record to every live secondary.
    fn replicate(self: &Arc<Self>, body: Bytes) {
        let secondaries = self.resolve_role("secondary");
        if secondaries.is_empty() {
            return;
        }
        let body = rpc::enc_replicate(self.store_expect().term(), &body);
        let kind = rpc::rpc_kind(&self.cfg.namespace, "replicate");
        let agent = Arc::clone(&self.agent);
        #[cfg(test)]
        let delay = self.replicate_delay_ms.load(Ordering::Relaxed);
        tokio::spawn(async move {
            #[cfg(test)]
            if delay > 0 {
                tokio::time::sleep(Duration::from_millis(delay)).await;
            }
            for node in secondaries {
                for _ in 0..2 {
                    if agent
                        .service()
                        .rpc_call(node.clone(), Arc::clone(&kind), body.clone(), Duration::from_secs(5))
                        .await
                        .is_ok()
                    {
                        break;
                    }
                }
            }
        });
    }

    // ── Resolution ───────────────────────────────────────────────────────────

    fn resolve_role(&self, role: &str) -> Vec<NodeId> {
        self.resolve_role_pairs(role).into_iter().map(|(n, _)| n).collect()
    }
    /// The same resolve, keeping each candidate's `Capability` — the election needs the advertised
    /// rule attribute, which `resolve_role` throws away.
    fn resolve_role_pairs(&self, role: &str) -> Vec<(NodeId, Capability)> {
        let filter = CapFilter::new("blackboard", format!("{}.{role}", self.cfg.namespace));
        self.agent.capabilities().resolve(&filter)
    }
    /// The primary to ask: with more than one resolved, the one the ring's rule lets stand, so callers gather there
    /// while the others give way. Never this node unless it serves: its own advertisement can outlive its role.
    fn resolve_primary(&self) -> Result<NodeId, BlackboardError> {
        let mut holders = self.resolve_role_pairs("primary");
        if !self.serving_locally() {
            holders.retain(|(n, _)| n != self.agent.node_id());
        }
        election::preferred(&self.ring(), &holders).cloned().ok_or(BlackboardError::NoProvider)
    }
    fn serving_locally(&self) -> bool {
        self.gate.phase() == Phase::Serving
    }

    /// `true` if this node is currently serving as the namespace **primary**.
    pub fn is_primary(&self) -> bool {
        self.serving_locally()
    }

    /// `true` if this node is currently mirroring as a **secondary**.
    pub fn is_secondary(&self) -> bool {
        self.gate.phase() == Phase::Mirroring
    }

    /// `true` while this node, a primary until now, is handing its facts to another primary of the namespace: it takes
    /// no post and no claim, and still answers the acks and releases of the claims it granted.
    pub fn is_handing_over(&self) -> bool {
        self.gate.phase() == Phase::Draining
    }

    // ── Public API ───────────────────────────────────────────────────────────

    /// Post a fact (Linda `out`) — non-destructive; readable and claimable cluster-wide. Returns its id.
    pub async fn post(self: &Arc<Self>, attributes: BTreeMap<String, String>, payload: Bytes) -> Result<u64, BlackboardError> {
        if self.serving_locally() {
            return self.serve_post(attributes, payload);
        }
        let primary = self.resolve_primary()?;
        let resp = self
            .agent
            .service()
            .rpc_call(primary, rpc::rpc_kind(&self.cfg.namespace, "post"), rpc::enc_post_req(&attributes, &payload), Duration::from_secs(10))
            .await
            .map_err(|e| BlackboardError::Rpc(e.to_string()))?;
        rpc::dec_id_resp(&resp)
    }

    /// Non-destructive read (Linda `rd`): all facts matching `predicate`.
    pub async fn read(self: &Arc<Self>, predicate: &Predicate) -> Result<Vec<Fact>, BlackboardError> {
        if self.serving_locally() {
            return self.serve_read(predicate);
        }
        let primary = self.resolve_primary()?;
        let resp = self
            .agent
            .service()
            .rpc_call(primary, rpc::rpc_kind(&self.cfg.namespace, "read"), rpc::enc_predicate_req(predicate), Duration::from_secs(10))
            .await
            .map_err(|e| BlackboardError::Rpc(e.to_string()))?;
        rpc::dec_facts_resp(&resp)
    }

    /// Competitive destructive claim (Linda `in`): claim one fact matching `predicate`, or `None`.
    pub async fn claim(self: &Arc<Self>, predicate: &Predicate) -> Result<Option<Fact>, BlackboardError> {
        if self.serving_locally() {
            return Ok(self.serve_claim(predicate)?.map(|(f, term)| {
                self.claims.lock().record(f.id, self.agent.node_id(), term);
                f
            }));
        }
        let primary = self.resolve_primary()?;
        let resp = self
            .agent
            .service()
            .rpc_call(primary.clone(), rpc::rpc_kind(&self.cfg.namespace, "claim"), rpc::enc_predicate_req(predicate), Duration::from_secs(10))
            .await
            .map_err(|e| BlackboardError::Rpc(e.to_string()))?;
        Ok(rpc::dec_claim_resp(&resp)?.map(|(f, term)| {
            self.claims.lock().record(f.id, &primary, term);
            f
        }))
    }

    /// [`claim`](Self::claim) through the claim door (adopter-surface Y11): decided under `bb.claim` on `bb:{ns}`, this
    /// node the actor, when an exposure rule selects it — `causal` on the door's own decision record, and nowhere
    /// further. Untouched otherwise. A refusal is [`BlackboardError::Refused`], and nothing was claimed.
    pub async fn claim_in(
        self: &Arc<Self>,
        predicate: &Predicate,
        causal: &mycelium::causal::CausalFields,
    ) -> Result<Option<Fact>, BlackboardError> {
        let pass = self
            .agent
            .exposure_door_as_node(mycelium::door::OP_BB_CLAIM, &claim_resource(&self.cfg.namespace), causal, "bb/claim")
            .await
            .map_err(BlackboardError::Refused)?;
        let claimed = self.claim(predicate).await;
        pass.finish(claim_outcome(&claimed)).await;
        claimed
    }

    /// Terminal ack: the claimed fact was consumed. It goes to the board that granted the claim, which honours it while
    /// it is giving way to another primary too.
    pub async fn ack(self: &Arc<Self>, id: u64) -> Result<(), BlackboardError> {
        self.end_claim("ack", id).await
    }

    /// Release: abandon a claim — the fact returns to claimable.
    pub async fn release(self: &Arc<Self>, id: u64) -> Result<(), BlackboardError> {
        self.end_claim("release", id).await
    }

    async fn end_claim(self: &Arc<Self>, op: &str, id: u64) -> Result<(), BlackboardError> {
        let claimed = self.claims.lock().of(id);
        let ended = match claimed {
            // Two boards granted this handle one number: neither claim can be told from the other, so neither ends
            // here and both facts are re-queued at their deadline.
            ClaimedAt::Ambiguous => Err(BlackboardError::NotFound),
            ClaimedAt::Node(node, term) => {
                let there = node == *self.agent.node_id() && self.gate.phase() != Phase::Mirroring
                    || self.resolve_role("primary").contains(&node)
                    || self.resolve_role("draining").contains(&node);
                let node = if there { node } else { self.resolve_primary()? };
                self.end_claim_at(node, op, id, term).await
            }
            // Claimed through another handle: the primary's, or one still held by a board giving way.
            ClaimedAt::Unknown => {
                let mut ended = match self.resolve_primary() {
                    Ok(p) => self.end_claim_at(p, op, id, 0).await,
                    Err(e) => Err(e),
                };
                if matches!(ended, Err(BlackboardError::NotFound | BlackboardError::NoProvider)) {
                    for node in self.resolve_role("draining") {
                        if self.end_claim_at(node, op, id, 0).await.is_ok() {
                            ended = Ok(());
                            break;
                        }
                    }
                }
                ended
            }
        };
        if matches!(ended, Ok(()) | Err(BlackboardError::NotFound)) {
            self.claims.lock().finished(id);
        }
        ended
    }

    async fn end_claim_at(self: &Arc<Self>, node: NodeId, op: &str, id: u64, term: u64) -> Result<(), BlackboardError> {
        if node == *self.agent.node_id() {
            return if op == "ack" { self.serve_ack(id, term) } else { self.serve_release(id, term) };
        }
        let resp = self
            .agent
            .service()
            .rpc_call(node, rpc::rpc_kind(&self.cfg.namespace, op), rpc::enc_claimed_req(id, term), Duration::from_secs(10))
            .await
            .map_err(|e| BlackboardError::Rpc(e.to_string()))?;
        rpc::dec_unit_resp(&resp)
    }

    /// Live depth of the board (claimable + in-flight).
    pub async fn depth(self: &Arc<Self>) -> Result<BoardDepth, BlackboardError> {
        if self.serving_locally() {
            return Ok(self.store_expect().depth());
        }
        let primary = self.resolve_primary()?;
        let resp = self
            .agent
            .service()
            .rpc_call(primary, rpc::rpc_kind(&self.cfg.namespace, "depth"), Bytes::new(), Duration::from_secs(10))
            .await
            .map_err(|e| BlackboardError::Rpc(e.to_string()))?;
        rpc::dec_depth_resp(&resp)
    }

    /// Abort background tasks and retract advertisements.
    pub async fn shutdown(&self) {
        self.shutting_down.store(true, Ordering::SeqCst);
        for h in self.tasks.lock().drain(..) {
            h.abort();
        }
        *self.primary_reg.lock() = None;
        *self.role_reg.lock() = None;
        self.gate.set(Phase::Idle);
    }
}

#[cfg(test)]
mod wal_role_tests {
    use super::*;
    use crate::store::BoardStore;
    use mycelium::GossipConfig;

    async fn agent() -> Arc<GossipAgent> {
        let port = mycelium::test_util::alloc_port();
        let mut cfg = GossipConfig::default();
        cfg.bind_port = port;
        let agent = Arc::new(GossipAgent::new(NodeId::new("127.0.0.1", port).unwrap(), cfg));
        agent.start().await.unwrap();
        agent
    }

    fn temp_wal(name: &str) -> PathBuf {
        let p = std::env::temp_dir().join(format!("mbb-role-{}-{name}.log", std::process::id()));
        let _ = std::fs::remove_file(&p);
        p
    }

    fn fact(id: u64) -> Fact {
        Fact {
            id,
            attributes: BTreeMap::from([("kind".to_string(), "surplus".to_string())]),
            payload: Bytes::from(vec![id as u8; 64]),
        }
    }

    /// #597 review, finding 1 (a regression the PR introduced): a secondary's WAL poisoned by one
    /// failed append was never repaired — only the primary ran compaction — and the replicate handler
    /// had already marked each refused id mirrored, so no re-delivery applied it: failover lost every
    /// fact after the error. The mirror must repair, and a re-delivery must land, in memory and in the
    /// log.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_poisoned_mirror_repairs_and_keeps_every_later_record() {
        let path = temp_wal("poisoned-mirror");
        let bb = Blackboard::new(
            agent().await,
            BoardConfig {
                namespace: Arc::from("poisoned-mirror"),
                role: BoardRole::Secondary,
                persist: true,
                wal_path: path.clone(),
                cap_refresh: Duration::from_millis(300),
                ..Default::default()
            },
        )
        .await
        .unwrap();
        let store = bb.store().unwrap();
        store.inject_append_fault();
        for id in 0..4 {
            bb.apply_replicated(&rpc::enc_replicate_post(&fact(id)));
        }
        for _ in 0..50 {
            if !store.wal_poisoned() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        // The re-delivery (a re-sent replicate, or the re-sync a gap triggers).
        for id in 0..4 {
            bb.apply_replicated(&rpc::enc_replicate_post(&fact(id)));
        }
        let mut ids: Vec<u64> = store.read(&Predicate::new()).iter().map(|f| f.id).collect();
        ids.sort_unstable();
        assert_eq!(ids, vec![0, 1, 2, 3], "every fact is in the mirror");
        bb.shutdown().await;
        drop(store);
        drop(bb);
        let _ = std::fs::remove_file(&path);
    }

    /// #597 review, finding 2: in Auto mode an elected node whose WAL refuses to open logged nothing
    /// and kept advertising its candidacy, so the ring elected it again and never got a primary.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn an_auto_node_whose_wal_refuses_withdraws_its_candidacy() {
        let path = temp_wal("auto-refused");
        let mut bytes = b"MBBWAL".to_vec();
        bytes.extend_from_slice(&1u16.to_le_bytes());
        bytes.push(99);
        bytes.extend_from_slice(&4u32.to_le_bytes());
        bytes.extend_from_slice(&[1, 2, 3, 4, 5, 6]);
        std::fs::write(&path, &bytes).unwrap();
        let bb = Blackboard::new(
            agent().await,
            BoardConfig {
                namespace: Arc::from("auto-refused"),
                role: BoardRole::Auto,
                persist: true,
                wal_path: path.clone(),
                cap_refresh: Duration::from_millis(300),
                ..Default::default()
            },
        )
        .await
        .unwrap();
        for _ in 0..50 {
            if bb.role_reg.lock().is_some() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(bb.role_reg.lock().is_some(), "the node advertises its candidacy first");
        let mut withdrawn = false;
        for _ in 0..60 {
            if bb.role_reg.lock().is_none() {
                withdrawn = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        assert!(withdrawn, "the candidacy is withdrawn when the store refuses");
        assert!(!bb.is_primary() && !bb.is_secondary());
        bb.shutdown().await;
        let _ = std::fs::remove_file(&path);
    }

    fn mirror_cfg(ns: &str, persist: bool, path: PathBuf) -> BoardConfig {
        BoardConfig {
            namespace: Arc::from(ns),
            role: BoardRole::Secondary,
            persist,
            wal_path: path,
            cap_refresh: Duration::from_millis(300),
            ..Default::default()
        }
    }

    /// #597 re-review, finding 1 (the board's form): an `Ack` that arrives before the snapshot carrying
    /// its fact (a re-sync racing live replication) found nothing to discard, and the snapshot's `Post`
    /// then resurrected the acked fact in the mirror.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn an_ack_before_its_post_does_not_resurrect_the_fact() {
        let bb = Blackboard::new(agent().await, mirror_cfg("ack-first", false, temp_wal("unused"))).await.unwrap();
        bb.apply_replicated(&rpc::enc_replicate_post(&fact(1)));
        bb.apply_replicated(&rpc::enc_replicate_ack(0));
        bb.apply_replicated(&rpc::enc_replicate_post(&fact(0)));
        let ids: Vec<u64> = bb.store().unwrap().read(&Predicate::new()).iter().map(|f| f.id).collect();
        assert_eq!(ids, vec![1], "the acked fact stays acked in the mirror");
        bb.shutdown().await;
    }

    /// #597 re-review, finding 2: no re-sync while the mirror's WAL refuses appends.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn no_resync_while_the_mirror_wal_refuses() {
        let path = temp_wal("no-resync-poisoned");
        let bb = Blackboard::new(agent().await, mirror_cfg("no-resync", true, path.clone())).await.unwrap();
        let store = bb.store().unwrap();
        store.set_compact_fault(true);
        store.inject_append_fault();
        assert!(store.post_with_id(0, BTreeMap::new(), Bytes::from("x")).is_err());
        bb.mirror_gap.store(true, Ordering::Release);
        assert!(!bb.should_resync(), "no re-sync while the WAL refuses appends");
        assert!(bb.mirror_gap.load(Ordering::Acquire), "the gap waits for the repair");
        store.set_compact_fault(false);
        bb.shutdown().await;
        drop(store);
        let _ = std::fs::remove_file(&path);
    }

    /// #597 re-review, finding 3 (the board's form): a promotion with a gap pending first syncs from the
    /// primary this mirror last heard from, which may still answer (a graceful step-down, a blip).
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_promotion_with_a_pending_gap_syncs_from_the_last_primary() {
        let bb = Blackboard::new(agent().await, mirror_cfg("gap-promotion", false, temp_wal("unused2"))).await.unwrap();
        let old = NodeId::new("127.0.0.1", 1).unwrap();
        bb.note_primary_seen(&old);
        assert_eq!(bb.promotion_sync_target(), None, "no gap, no extra sync");
        bb.mirror_gap.store(true, Ordering::Release);
        assert_eq!(bb.promotion_sync_target(), Some(old), "a gap syncs from the last primary first");
        bb.shutdown().await;
    }

    /// #597 re-review, finding 6: `init_store` racing `shutdown` started a maintenance task nothing
    /// aborted, which held the store and so the WAL's ownership lock.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_store_opened_after_shutdown_does_not_pin_the_wal() {
        let path = temp_wal("init-after-shutdown");
        let mut cfg = mirror_cfg("late-init", true, path.clone());
        cfg.role = BoardRole::Client;
        let bb = Blackboard::new(agent().await, cfg).await.unwrap();
        bb.shutdown().await;
        bb.init_store().unwrap();
        drop(bb);
        let mut reopened = false;
        for _ in 0..30 {
            if BoardStore::persistent(&path, 1).is_ok() {
                reopened = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert!(reopened, "the WAL's lock is released once the board is gone");
        let _ = std::fs::remove_file(&path);
    }

    /// #597 re-review, finding 7: the mirror's sync loop re-syncs on `mirror_gap` — a primary and a
    /// mirror, one injected append failure on the mirror, the refused fact arriving by the re-sync.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn the_mirror_resyncs_a_refused_fact() {
        let a = agent().await;
        let port = mycelium::test_util::alloc_port();
        let mut cfg = GossipConfig::default();
        cfg.bind_port = port;
        cfg.bootstrap_peers = vec![a.node_id().clone()];
        let b = Arc::new(GossipAgent::new(NodeId::new("127.0.0.1", port).unwrap(), cfg));
        b.start().await.unwrap();
        let path = temp_wal("resync-loop");
        let mut pcfg = mirror_cfg("resync-loop", false, temp_wal("unused3"));
        pcfg.role = BoardRole::Primary;
        let primary = Blackboard::new(a, pcfg).await.unwrap();
        let mirror = Blackboard::new(b, mirror_cfg("resync-loop", true, path.clone())).await.unwrap();
        let mstore = mirror.store().unwrap();
        tokio::time::sleep(Duration::from_secs(3)).await;
        mstore.inject_append_fault();
        let id = primary.post(fact(7).attributes, Bytes::from("refused-then-resynced")).await.unwrap();
        let mut arrived = false;
        for _ in 0..100 {
            if mstore.read(&Predicate::new()).iter().any(|f| f.id == id) {
                arrived = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        assert!(arrived, "fact {id} reached the mirror by the re-sync");
        mirror.shutdown().await;
        primary.shutdown().await;
        drop(mstore);
        let _ = std::fs::remove_file(&path);
    }

    /// ER3 (R4-01), the board's mirror: the mirror refuses an id it saw acked (the index's `admit`
    /// before ER6, the store's acked-id memory since). A transient primary restarted in the same namespace reissued ids from 0, so the mirror
    /// silently refused its new facts. With a fresh id base they land.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_restarted_transient_primary_is_not_refused_by_a_mirror_that_saw_its_old_ids_acked() {
        let bb = Blackboard::new(agent().await, mirror_cfg("restarted-primary", false, temp_wal("unused-restart")))
            .await
            .unwrap();
        let with_id = |id: u64| Fact { id, ..fact(0) };
        // The primary's first life: one fact acked, one still live when it stops.
        let old = BoardStore::transient();
        let acked = old.post(fact(0).attributes, Bytes::from("old acked")).unwrap();
        let live = old.post(fact(0).attributes, Bytes::from("old live")).unwrap();
        bb.apply_replicated(&rpc::enc_replicate_post(&with_id(acked)));
        bb.apply_replicated(&rpc::enc_replicate_post(&with_id(live)));
        bb.apply_replicated(&rpc::enc_replicate_ack(acked));
        drop(old);
        // Its second life, from a fresh transient store.
        let new = BoardStore::transient();
        let a = new.post(fact(0).attributes, Bytes::from("new a")).unwrap();
        let b = new.post(fact(0).attributes, Bytes::from("new b")).unwrap();
        bb.apply_replicated(&rpc::enc_replicate_post(&with_id(a)));
        bb.apply_replicated(&rpc::enc_replicate_post(&with_id(b)));
        let mut ids: Vec<u64> = bb.store().unwrap().read(&Predicate::new()).iter().map(|f| f.id).collect();
        ids.sort_unstable();
        assert_eq!(ids, vec![live, a, b], "the old live fact and both new facts are mirrored");
        bb.shutdown().await;
    }


    fn snapshot_of(store: &BoardStore) -> Bytes {
        Bytes::from(rpc::snapshot_to_bytes(&store.mirror_snapshot()))
    }

    /// ER6 (D6a): a fact the primary names acked is retired from the mirror, counted, and the id
    /// fence moves past the primary's next id.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_snapshot_retires_what_the_primary_names_acked() {
        let bb = Blackboard::new(agent().await, mirror_cfg("retire", false, temp_wal("unused-retire"))).await.unwrap();
        let primary = BoardStore::transient();
        let done = primary.post(fact(0).attributes, Bytes::from("done")).unwrap();
        bb.apply_replicated(&rpc::enc_replicate_post(&Fact { id: done, ..fact(0) }));
        primary.claim(&Predicate::new()).unwrap();
        primary.ack(done).unwrap(); // the replicated Ack is lost
        let later = primary.post(fact(0).attributes, Bytes::from("later")).unwrap();
        primary.claim(&Predicate::new()).unwrap();
        primary.ack(later).unwrap(); // acked before the mirror ever heard of it
        assert!(bb.apply_snapshot(&snapshot_of(&primary)));
        let store = bb.store().unwrap();
        assert!(store.read(&Predicate::new()).is_empty(), "the acked fact is retired");
        assert_eq!(bb.mirror_retired(), 1);
        let next = store.post(fact(0).attributes, Bytes::new()).unwrap();
        assert!(next > later, "the mirror issued {next}, at or below {later}");
        bb.shutdown().await;
    }

    /// ER6, the control for the rule: a snapshot taken before a post, applied after the post was
    /// replicated, lacks the fact — and does not discard it (absence is not an ack).
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_snapshot_racing_a_post_never_discards_it() {
        let bb = Blackboard::new(agent().await, mirror_cfg("race", false, temp_wal("unused-race"))).await.unwrap();
        let primary = BoardStore::transient();
        primary.post(fact(0).attributes, Bytes::from("a")).unwrap();
        let stale = snapshot_of(&primary);
        let b = primary.post(fact(0).attributes, Bytes::from("b")).unwrap();
        bb.apply_replicated(&rpc::enc_replicate_post(&Fact { id: b, ..fact(0) }));
        assert!(bb.apply_snapshot(&stale));
        let ids: Vec<u64> = bb.store().unwrap().read(&Predicate::new()).iter().map(|f| f.id).collect();
        assert!(ids.contains(&b), "the post the snapshot did not see survives: {ids:?}");
        assert_eq!(ids.len(), 2);
        bb.shutdown().await;
    }

    /// ER6 (D6c), the guard against the absence rule: a mirror holds a fact this primary never held
    /// (a fact from an earlier primary that this one, restarted empty, never saw acked). The snapshot
    /// lacks it and names it nowhere: it is kept.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn an_unacked_fact_the_primary_never_held_is_not_discarded() {
        let bb = Blackboard::new(agent().await, mirror_cfg("never-held", false, temp_wal("unused-never"))).await.unwrap();
        let earlier = BoardStore::transient();
        let only_copy = earlier.post(fact(0).attributes, Bytes::from("only copy")).unwrap();
        bb.apply_replicated(&rpc::enc_replicate_post(&Fact { id: only_copy, ..fact(0) }));
        drop(earlier);
        let restarted = BoardStore::transient();
        let x = restarted.post(fact(0).attributes, Bytes::from("x")).unwrap();
        restarted.claim(&Predicate::new()).unwrap();
        restarted.ack(x).unwrap();
        assert!(bb.apply_snapshot(&snapshot_of(&restarted)));
        let ids: Vec<u64> = bb.store().unwrap().read(&Predicate::new()).iter().map(|f| f.id).collect();
        assert_eq!(ids, vec![only_copy], "the mirror's only copy is kept");
        assert_eq!(bb.mirror_retired(), 0);
        bb.shutdown().await;
    }

    /// A primary on one agent and a persistent-or-not mirror on a second, peered; the mirror's
    /// initial sync drained.
    async fn primary_and_mirror(ns: &str) -> (Arc<Blackboard>, Arc<Blackboard>) {
        let a = agent().await;
        let port = mycelium::test_util::alloc_port();
        let mut cfg = GossipConfig::default();
        cfg.bind_port = port;
        cfg.bootstrap_peers = vec![a.node_id().clone()];
        let b = Arc::new(GossipAgent::new(NodeId::new("127.0.0.1", port).unwrap(), cfg));
        b.start().await.unwrap();
        let mut pcfg = mirror_cfg(ns, false, temp_wal("unused-pb"));
        pcfg.role = BoardRole::Primary;
        let primary = Blackboard::new(a, pcfg).await.unwrap();
        let mirror = Blackboard::new(b, mirror_cfg(ns, false, temp_wal("unused-mb"))).await.unwrap();
        let id = primary.post(fact(0).attributes, Bytes::from("handshake")).await.unwrap();
        let mstore = mirror.store().unwrap();
        for _ in 0..200 {
            if mstore.read(&Predicate::new()).iter().any(|f| f.id == id) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert!(mstore.read(&Predicate::new()).iter().any(|f| f.id == id), "the mirror is replicating");
        (primary, mirror)
    }

    async fn eventually(what: &str, cond: impl Fn() -> bool) {
        for _ in 0..300 {
            if cond() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("{what}: not within 15 s");
    }

    /// ER6 PR B: a replicated `Ack` that never arrives (here: the primary acks in its store, bypassing
    /// replication) left the fact live on the mirror until a restart. The digest probe finds the
    /// difference and a full sync retires it, with the mirror still running.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_lost_replicated_ack_is_reconciled_without_a_restart() {
        let (primary, mirror) = primary_and_mirror("lost-ack").await;
        let id = primary.post(fact(0).attributes, Bytes::from("x")).await.unwrap();
        let mstore = mirror.store().unwrap();
        eventually("the post replicates", || mstore.read(&Predicate::new()).iter().any(|f| f.id == id)).await;
        let pstore = primary.store().unwrap();
        let claimed = pstore.claim(&Predicate::new()).unwrap().unwrap();
        pstore.ack(claimed.id).unwrap();
        eventually("the mirror retires the fact the primary acked", || {
            !mstore.read(&Predicate::new()).iter().any(|f| f.id == claimed.id)
        })
        .await;
        assert!(mirror.mirror_digest_resyncs() >= 1);
        mirror.shutdown().await;
        primary.shutdown().await;
    }

    /// ER6 PR B: a replicated `Post` that never arrives is refetched by the probe's full sync.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_lost_replicated_post_is_refetched() {
        let (primary, mirror) = primary_and_mirror("lost-post").await;
        let id = primary.store().unwrap().post(fact(0).attributes, Bytes::from("unreplicated")).unwrap();
        let mstore = mirror.store().unwrap();
        eventually("the mirror refetches the post", || mstore.read(&Predicate::new()).iter().any(|f| f.id == id)).await;
        mirror.shutdown().await;
        primary.shutdown().await;
    }

    /// ER6 (the third node): a mirror that saw an id acked refuses a later replicated `Post` under
    /// that id — before ER6 silently (the index's `admit`); now counted. With the fence a promoted
    /// mirror does not reissue the id, so the count stays 0 in a healthy fleet.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_third_node_does_not_silently_refuse_a_new_fact() {
        let bb = Blackboard::new(agent().await, mirror_cfg("third-node", false, temp_wal("unused-third"))).await.unwrap();
        let first = BoardStore::transient();
        let x = first.post(fact(0).attributes, Bytes::from("x")).unwrap();
        bb.apply_replicated(&rpc::enc_replicate_post(&Fact { id: x, ..fact(0) }));
        bb.apply_replicated(&rpc::enc_replicate_ack(x));
        // A promoted mirror that fenced from a snapshot does not reissue x ...
        let promoted = BoardStore::transient();
        let snap = first.mirror_snapshot();
        let resp = Bytes::from(rpc::snapshot_to_bytes(&snap));
        let rpc::DecodedSnapshot { trailer, .. } = rpc::dec_snapshot_resp(&resp).unwrap();
        promoted.fence_past(trailer.unwrap().next_id).unwrap();
        let fresh = promoted.post(fact(0).attributes, Bytes::from("new")).unwrap();
        assert!(fresh > x);
        bb.apply_replicated(&rpc::enc_replicate_post(&Fact { id: fresh, ..fact(0) }));
        assert_eq!(bb.mirror_refused_acked(), 0);
        // ... and if one is forced, it is counted, not dropped in silence.
        bb.apply_replicated(&rpc::enc_replicate_post(&Fact { id: x, ..fact(0) }));
        assert_eq!(bb.mirror_refused_acked(), 1);
        let ids: Vec<u64> = bb.store().unwrap().read(&Predicate::new()).iter().map(|f| f.id).collect();
        assert_eq!(ids, vec![fresh]);
        bb.shutdown().await;
    }

    /// ER6 PR B (D6c, correction 5): a fact the primary cannot vouch for is kept, counted, and left
    /// out of the digest — so it does not make every probe a mismatch.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn an_unvouched_fact_is_kept_counted_and_out_of_the_digest() {
        let bb = Blackboard::new(agent().await, mirror_cfg("unvouched", false, temp_wal("unused-unv"))).await.unwrap();
        let earlier = BoardStore::transient();
        let orphan = earlier.post(fact(0).attributes, Bytes::from("orphan")).unwrap();
        bb.apply_replicated(&rpc::enc_replicate_post(&Fact { id: orphan, ..fact(0) }));
        let primary = BoardStore::transient();
        let live = primary.post(fact(0).attributes, Bytes::from("live")).unwrap();
        assert!(bb.apply_snapshot(&snapshot_of(&primary)));
        assert_eq!(bb.mirror_unvouched(), 1);
        let ids: Vec<u64> = bb.store().unwrap().read(&Predicate::new()).iter().map(|f| f.id).collect();
        assert_eq!(ids, vec![orphan, live]);
        let (count, mix) = primary.live_digest(&HashSet::new());
        let digest = rpc::SnapshotDigest { count, mix };
        assert_eq!(bb.compare_digest(None, digest), Probe::Match, "the unvouched fact is not in the digest");
        bb.shutdown().await;
    }

    /// Review I1: a node restarted with a tombstone for X becomes the secondary of a primary where
    /// X is live (X's replicated `Ack` was lost before the old primary died). The mirror refuses X
    /// at every sync, so its digest lacked X for ever and an idle board re-synced every two
    /// probes, the refusal count climbing. The refused-but-live ids are folded into the digest.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_refused_live_id_does_not_resync_for_ever() {
        let a = agent().await;
        let port = mycelium::test_util::alloc_port();
        let mut cfg = GossipConfig::default();
        cfg.bind_port = port;
        cfg.bootstrap_peers = vec![a.node_id().clone()];
        let b = Arc::new(GossipAgent::new(NodeId::new("127.0.0.1", port).unwrap(), cfg));
        b.start().await.unwrap();
        let mut pcfg = mirror_cfg("refused-live", false, temp_wal("unused-rl"));
        pcfg.role = BoardRole::Primary;
        let primary = Blackboard::new(a, pcfg).await.unwrap();
        let x = primary.store().unwrap().post(fact(0).attributes, Bytes::from("x")).unwrap();
        let mwal = temp_wal("refused-live-mirror");
        {
            // A mirror of this board's history: its log carries the primary's terms (issue #1176).
            let restarted = BoardStore::persistent(&mwal, 1).unwrap();
            restarted.follow_terms(primary.store().unwrap().terms()).unwrap();
            restarted.discard(x).unwrap();
        }
        let mirror = Blackboard::new(b, mirror_cfg("refused-live", true, mwal.clone())).await.unwrap();
        eventually("the initial sync refuses x", || mirror.mirror_refused_acked() >= 1).await;
        // Well past the probe count that starts a sync (each probe is 3 × 300 ms).
        tokio::time::sleep(Duration::from_secs(8)).await;
        assert_eq!(mirror.mirror_digest_resyncs(), 0, "a refusal no sync can cure started syncs");
        assert_eq!(mirror.mirror_refused_acked(), 1, "and the refusals climbed");
        mirror.shutdown().await;
        primary.shutdown().await;
        drop(mirror);
        let _ = std::fs::remove_file(&mwal);
    }

    /// Review I3: the streak was reset whenever the replication sequence moved, so a board with a
    /// write between every two probes never repaired a lost `Ack`. Now K consecutive mismatches
    /// start a sync, whatever the sequence.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_lost_ack_under_steady_writes_is_repaired_within_the_bound() {
        let (primary, mirror) = primary_and_mirror("steady-writes").await;
        let mstore = mirror.store().unwrap();
        let pstore = primary.store().unwrap();
        let claimed = pstore.claim(&Predicate::new()).unwrap().unwrap();
        pstore.ack(claimed.id).unwrap(); // its replicated Ack is lost
        let stop = Arc::new(AtomicBool::new(false));
        let writer = {
            let (primary, stop) = (Arc::clone(&primary), Arc::clone(&stop));
            tokio::spawn(async move {
                while !stop.load(Ordering::Relaxed) {
                    let _ = primary.post(BTreeMap::from([("kind".to_string(), "steady".to_string())]), Bytes::new()).await;
                    tokio::time::sleep(Duration::from_millis(150)).await;
                }
            })
        };
        eventually("the lost ack is repaired under steady writes", || {
            !mstore.read(&Predicate::new()).iter().any(|f| f.id == claimed.id)
        })
        .await;
        stop.store(true, Ordering::Relaxed);
        let _ = writer.await;
        mirror.shutdown().await;
        primary.shutdown().await;
    }

    /// Review round 2: replication always in flight at probe time (here: held 2 s), nothing lost.
    /// Every probe mismatches and no sync can cure it; with a fixed threshold that was a full
    /// snapshot every four probes for as long as the load lasted. A sync that repairs nothing
    /// doubles the threshold.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn steady_writes_with_no_loss_back_the_probe_off() {
        let (primary, mirror) = primary_and_mirror("probe-backoff").await;
        primary.replicate_delay_ms.store(2_000, Ordering::Relaxed);
        let stop = Arc::new(AtomicBool::new(false));
        let writer = {
            let (primary, stop) = (Arc::clone(&primary), Arc::clone(&stop));
            tokio::spawn(async move {
                while !stop.load(Ordering::Relaxed) {
                    let _ = primary.post(BTreeMap::from([("kind".to_string(), "steady".to_string())]), Bytes::new()).await;
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
            })
        };
        // Probes every 900 ms: a fixed threshold of 4 syncs about every 3.6 s (five in 20 s); the
        // backed-off one at 3.6 s, then 7.2 s later, then 14.4 s after that.
        tokio::time::sleep(Duration::from_secs(20)).await;
        stop.store(true, Ordering::Relaxed);
        let _ = writer.await;
        let syncs = mirror.mirror_digest_resyncs();
        assert!(syncs >= 1, "replication in flight made the probes mismatch");
        assert!(syncs <= 3, "{syncs} full syncs in 20 s that repaired nothing: the probe did not back off");
        mirror.shutdown().await;
        primary.shutdown().await;
    }

    // ── Issue #1176: two primaries with one history ──────────────────────────

    /// What is claimable on the primary, by payload, repeats included.
    fn payloads(bb: &Blackboard) -> Vec<String> {
        let mut v: Vec<String> = bb.store().unwrap().read(&Predicate::new()).iter().map(|f| String::from_utf8_lossy(&f.payload).into_owned()).collect();
        v.sort();
        v
    }

    fn dump(bb: &Blackboard) -> String {
        format!("{} {:?} following {:?} holds {:?} {:?}", bb.agent.node_id(), bb.gate.phase(), bb.following.lock(), payloads(bb), bb.rivals())
    }

    async fn settled(a: &Arc<Blackboard>, b: &Arc<Blackboard>, what: &str, cond: impl Fn() -> bool) {
        for _ in 0..300 {
            if cond() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("{what}: not within 15 s\n{}\n{}", dump(a), dump(b));
    }

    /// A partition: the mirror cannot see its primary and promotes, holding every fact the primary holds under the same
    /// ids. Both complete some, both take new ones; then they meet. A fact completed on either side stays completed, a
    /// shared one is there once, a new one is kept — and so on every later partition, with nothing copied that both have.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_partition_that_heals_again_and_again_loses_and_revives_nothing() {
        let (a, b) = primary_and_mirror("heals").await;
        // The unpinned board gives way whoever the rule names, so `a`, configured primary, stands every time.
        let mut want = vec!["handshake".to_string()];
        for round in 0..4 {
            for (label, by) in [("both", 2), ("done-a", 0), ("done-b", 1)] {
                a.post(BTreeMap::from([("n".to_string(), format!("{label}{round}"))]), Bytes::from(format!("{label}{round}"))).await.unwrap();
                if by == 2 {
                    want.push(format!("{label}{round}"));
                }
            }
            want.sort();
            settled(&a, &b, "the mirror holds what the primary holds", || payloads(&a) == payloads(&b)).await;

            a.blind.store(true, Ordering::SeqCst);
            b.blind.store(true, Ordering::SeqCst);
            assert!(b.become_primary(), "{}", dump(&b));
            for (bb, side) in [(&a, "a"), (&b, "b")] {
                let f = bb.serve_claim(&Predicate::new().eq("n", format!("done-{side}{round}"))).unwrap().unwrap();
                bb.serve_ack(f.0.id, f.1).unwrap();
                bb.serve_post(BTreeMap::new(), Bytes::from(format!("new-{side}{round}"))).unwrap();
                want.push(format!("new-{side}{round}"));
            }
            want.sort();
            let taken = a.rivals().taken_over;
            a.blind.store(false, Ordering::SeqCst);
            b.blind.store(false, Ordering::SeqCst);
            settled(&a, &b, "one primary with the union", || a.is_primary() && b.is_secondary() && payloads(&a) == want && payloads(&b) == want).await;
            assert_eq!(a.rivals().taken_over - taken, 1, "only the fact the winner lacked was sent: {}", dump(&a));
        }
        assert_eq!(b.rivals().stepped_down, 4);
        a.shutdown().await;
        b.shutdown().await;
    }

    /// With two primaries in the ring each replicates to every secondary. A mirror applies only what the one it follows
    /// sends, and only under a term it knows: a new one makes it join again. An answer from before is refused too.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_mirror_applies_only_the_primary_it_follows() {
        let (a, b) = primary_and_mirror("one-source").await;
        let held = payloads(&b);
        let stranger = {
            let port = mycelium::test_util::alloc_port();
            let mut cfg = GossipConfig::default();
            cfg.bind_port = port;
            cfg.bootstrap_peers = vec![b.agent.node_id().clone()];
            let g = Arc::new(GossipAgent::new(NodeId::new("127.0.0.1", port).unwrap(), cfg));
            g.start().await.unwrap();
            g
        };
        let term = a.store().unwrap().term();
        let post = rpc::enc_replicate_post(&fact(1 << 50));
        let kind = rpc::rpc_kind("one-source", "replicate");
        for _ in 0..100 {
            if stranger.connected_peers().contains(b.agent.node_id()) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        let refused = Bytes::from(vec![ring_handover::ST_NOT_SERVING]);
        let answer = stranger.service().rpc_call(b.agent.node_id().clone(), Arc::clone(&kind), rpc::enc_replicate(term, &post), Duration::from_secs(10)).await;
        assert_eq!(answer, Ok(refused.clone()), "another primary's record, under the right term");
        let answer = a.agent.service().rpc_call(b.agent.node_id().clone(), kind, rpc::enc_replicate(term ^ 1, &post), Duration::from_secs(10)).await;
        assert_eq!(answer, Ok(refused), "the followed primary's, under a term this mirror does not know");
        assert_eq!(payloads(&b), held);
        settled(&a, &b, "it joins again, and follows", || !b.rejoin.load(Ordering::SeqCst) && b.following.lock().as_ref() == Some(a.agent.node_id())).await;
        assert!(b.enter_to_apply(stranger.node_id()).is_none() && b.enter_to_apply(a.agent.node_id()).is_some());
        a.blind.store(true, Ordering::SeqCst);
        assert!(b.become_primary());
        assert!(b.enter_to_apply(a.agent.node_id()).is_none(), "a late answer from the primary it used to follow");
        a.shutdown().await;
        b.shutdown().await;
        stranger.shutdown().await;
    }

    /// A fact that cannot be sent to the winner keeps the loser serving: stepping down would lose it, and starting to
    /// would leave the facts already sent on two primaries.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_fact_too_large_to_send_keeps_its_board_serving() {
        let (a, b) = primary_and_mirror("too-large").await;
        a.blind.store(true, Ordering::SeqCst);
        assert!(b.become_primary());
        b.serve_post(BTreeMap::new(), Bytes::from(vec![0u8; (9 << 20) + 1])).unwrap();
        tokio::time::sleep(Duration::from_secs(3)).await;
        assert!(b.is_primary(), "{}", dump(&b));
        assert_eq!((b.rivals().detected, b.rivals().rivals, b.rivals().handed_over), (1, 1, 0), "seen and counted: {}", dump(&b));
        a.shutdown().await;
        b.shutdown().await;
    }

    /// Two boards that begin a term from one fence issue different ids, though each goes on from the same last one.
    #[test]
    fn a_new_term_does_not_continue_the_old_ones_numbers() {
        let a = BoardStore::transient();
        let last = a.post(BTreeMap::new(), Bytes::new()).unwrap();
        let b = BoardStore::transient();
        b.follow_terms(a.terms()).unwrap();
        b.fence_past(last + 1).unwrap();
        b.begin_term().unwrap();
        let from_a = a.post(BTreeMap::new(), Bytes::new()).unwrap();
        let from_b = b.post(BTreeMap::new(), Bytes::new()).unwrap();
        assert!(from_b > from_a + (1 << 19), "{from_a} and {from_b}");
        assert!(!a.knows(b.name(from_b).native) && b.knows(a.name(last).native));
    }

    /// An ack names the term its claim was granted under, so another board's number completes nothing here.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn an_ack_for_another_boards_claim_completes_nothing() {
        let mut cfg = mirror_cfg("terms", false, temp_wal("unused-terms"));
        cfg.role = BoardRole::Primary;
        let bb = Blackboard::new(agent().await, cfg).await.unwrap();
        bb.serve_post(BTreeMap::new(), Bytes::from("x")).unwrap();
        let (f, term) = bb.serve_claim(&Predicate::new()).unwrap().unwrap();
        assert!(matches!(bb.serve_ack(f.id, term ^ 1), Err(BlackboardError::NotFound)));
        assert_eq!(bb.store().unwrap().depth().inflight, 1, "the claim stands");
        bb.serve_ack(f.id, term).unwrap();
        bb.shutdown().await;
    }

    /// A board that gives way takes nothing new, says so with a typed error a caller retries, and still ends its claims.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_board_giving_way_refuses_by_name() {
        let (a, b) = primary_and_mirror("refuses").await;
        let (f, term) = a.serve_claim(&Predicate::new()).unwrap().unwrap();
        a.blind.store(true, Ordering::SeqCst);
        assert!(a.gate.shift(Phase::Serving, Phase::Draining));
        // Over the wire, from a caller whose view is stale.
        assert!(matches!(b.post(BTreeMap::new(), Bytes::new()).await, Err(BlackboardError::NotServing)));
        assert!(matches!(b.claim(&Predicate::new()).await, Err(BlackboardError::NotServing)));
        assert!(matches!(b.read(&Predicate::new()).await, Err(BlackboardError::NotServing)));
        assert!(a.is_handing_over());
        a.serve_ack(f.id, term).unwrap();
        a.shutdown().await;
        b.shutdown().await;
    }
}
