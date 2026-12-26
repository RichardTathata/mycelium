//! # mycelium-tuple-space
//!
//! Linda-style tuple space built entirely from Mycelium's **public** API: a
//! single-copy, WAL-backed pipeline buffer with blocking `take`, atomic
//! pipeline advance (`complete`), and emergent primary/secondary failover.
//!
//! ## Why pull, not push
//!
//! Push-based work distribution must *predict* which worker is ready from
//! state that is stale by at least one propagation delay — and prediction
//! error grows with population churn. A tuple space inverts this: workers
//! `take()` only when they are actually ready, so readiness is
//! self-announcing and the staleness question dissolves. The space removes
//! the central *decision-maker*; it is still a rendezvous point for the data
//! path, which is why it has its own failover story (capability-TTL election,
//! WAL replay — no coordinator for the election either).
//!
//! ## Stage lanes, not associative matching
//!
//! "Linda-style" refers to what is kept — generative decoupling (producers and
//! workers never know each other) and blocking pull — **not** to Linda's
//! retrieval model. Classic Linda matches typed tuples against templates
//! (`in(("stage-b", ?id, ?data))`) over one flat bag. This space deliberately
//! replaces associative matching with **named per-stage FIFO lanes**:
//!
//! - Payloads are opaque bytes — never inspected, matched, or templated.
//! - An item's pipeline position is *which lane it sits in*, not anything in
//!   its contents. [`TupleSpace::complete`] is an atomic lane-to-lane move.
//! - A worker's only "filter" is choosing which lane to `take()` from next.
//!
//! The trade: claims are O(1) FIFO pops instead of template scans; a blocking
//! `take` parks one waiter on one lane (no template re-evaluation on every
//! write); per-lane depth/waiters/inflight counters come for free and double
//! as the backpressure + fluid-worker pressure signal; and the WAL records a
//! stage transition as one indivisible `Complete` entry. What is given up is
//! content-addressable retrieval ("any tuple where priority=high") — recover
//! that idiomatically by encoding the dimension in the lane name
//! (`stage-b.high`, `stage-b.tenant-42`) and letting workers choose lanes.
//!
//! ## Pattern placement
//!
//! | Pattern | KV ring role | Payload routing |
//! |---|---|---|
//! | Pure KV / AFN | IS the buffer | Gossip to every node — O(N) per item |
//! | **TupleSpace** | Metadata + lifecycle only | RPC point-to-point — O(1) |
//!
//! ## Roles
//!
//! | Role | Behaviour |
//! |---|---|
//! | [`TupleRole::Primary`] | Serves the store immediately |
//! | [`TupleRole::Secondary`] | Mirrors the primary; promotes when its capability evaporates |
//! | [`TupleRole::Auto`] | Advertises as candidate, observes the ring, self-assigns primary or secondary — no coordinator |
//! | [`TupleRole::Client`] | Pure producer/worker; never serves |
//!
//! ## Quick start
//!
//! ```rust,no_run
//! use mycelium::{GossipAgent, GossipConfig, NodeId};
//! use mycelium_tuple_space::{TupleSpace, TupleConfig, TupleRole};
//! use bytes::Bytes;
//! use std::{sync::Arc, time::Duration};
//!
//! # async fn example() -> Result<(), Box<dyn std::error::Error>> {
//! let agent = Arc::new(GossipAgent::new(
//!     NodeId::new("127.0.0.1", 7100)?, GossipConfig::default()));
//! agent.start().await?;
//!
//! let cfg = TupleConfig {
//!     namespace: Arc::from("pipeline"),
//!     role: TupleRole::Primary,
//!     ..Default::default()
//! };
//! let ts = TupleSpace::new(Arc::clone(&agent), cfg).await?;
//!
//! // Producer
//! let id = ts.put("stage-a", Bytes::from_static(b"work")).await?;
//!
//! // Worker: park until work arrives, then advance atomically.
//! let (id, payload) = ts.take("stage-a", Duration::from_secs(30)).await?;
//! let next_id = ts.complete(id, "stage-b", payload).await?;
//! # Ok(()) }
//! ```

#![deny(unsafe_code)]
#![warn(clippy::clone_on_ref_ptr)]

mod rpc;
mod store;

#[cfg(feature = "gateway")]
mod http;

use bytes::Bytes;
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

use mycelium::election::{self, Standing};
use mycelium::ring_handover::{
    self, ClaimBook, ClaimedAt, Gate, HandOver, Kinds, Offer, Origin, Phase, Reach, RivalCounters, RivalStats, Round, RoundError,
    Term, Verdict,
};
use mycelium::{
    CapFilter, Capability, CapabilityReg, GossipAgent, NodeId, RpcError, SignalScope,
};

use store::{Record, TupleStore};

// ─── Config ──────────────────────────────────────────────────────────────────

/// Role this node plays for the tuple space namespace.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TupleRole {
    /// Observe the capability ring and self-assign: advertise as candidate,
    /// settle, then become primary if none exists (the ring's negotiated election rule wins
    /// the tie) or secondary otherwise. No coordinator assigns the role.
    Auto,
    /// Serve the store immediately, and never give way: an `Auto` or promoted primary of the same namespace hands over
    /// to this one, and two configured `Primary` spaces both go on serving, counted and logged ([`TupleSpace::rivals`]).
    Primary,
    /// Mirror the primary and promote when its advertisement evaporates.
    Secondary,
    /// Pure producer/worker; never serves the store.
    Client,
}

/// Producer-side behaviour when the primary is saturated.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BackpressureMode {
    /// `put()` returns [`TupleError::Backpressure`] immediately.
    Raise,
    /// `put()` retries with exponential backoff up to the given deadline,
    /// then surfaces the backpressure error.
    Block(Duration),
}

#[derive(Debug, Clone)]
pub struct TupleConfig {
    /// Namespace, e.g. `"pipeline"`. Must not contain `/` (it becomes a
    /// capability name segment). Advertised as capability `tuple` /
    /// `{ns}.primary`; RPC kinds are `tuple.{ns}.put` etc.
    pub namespace: Arc<str>,
    pub role: TupleRole,
    /// WAL-backed (`true`) or transient (`false`).
    pub persist: bool,
    /// Ignored when `persist` is `false`.
    pub wal_path: PathBuf,
    /// Appends between `fdatasync` calls.
    pub checkpoint_every: u64,
    /// In-flight deadline: items taken but not acked within this window are
    /// re-queued (at-least-once delivery).
    pub worker_timeout_secs: u64,
    /// Stage depth at which `put` starts returning backpressure.
    pub high_watermark: u32,
    /// Items larger than this are not live-replicated to the secondary —
    /// the WAL replay at promotion is their only recovery path.
    pub mirror_payload_limit: usize,
    /// Cadence of the primary's replication-lag heartbeat Signal.
    pub heartbeat_interval: Duration,
    /// Max entries per `wal_replay` response.
    pub replay_chunk_size: usize,
    /// Max bytes per `wal_replay` response. The chunk is bounded by
    /// whichever of the two limits is hit first.
    pub replay_chunk_bytes: usize,
    pub backpressure_mode: BackpressureMode,
    /// Capability advertisement refresh. Readers evaporate entries at 3×
    /// this, so promotion latency after a primary crash is ≈3× this value.
    /// The default (10 s) suits LLM-timescale pipelines; tests shrink it.
    pub cap_refresh: Duration,
}

impl Default for TupleConfig {
    fn default() -> Self {
        Self {
            namespace: Arc::from("pipeline"),
            role: TupleRole::Auto,
            persist: false,
            wal_path: PathBuf::from("tuple.wal"),
            checkpoint_every: 500,
            worker_timeout_secs: 300,
            high_watermark: 500,
            mirror_payload_limit: 1024 * 1024,
            heartbeat_interval: Duration::from_secs(5),
            replay_chunk_size: 200,
            replay_chunk_bytes: 32 * 1024 * 1024,
            backpressure_mode: BackpressureMode::Raise,
            cap_refresh: Duration::from_secs(10),
        }
    }
}

// ─── Errors ──────────────────────────────────────────────────────────────────

#[derive(Debug)]
#[non_exhaustive]
pub enum TupleError {
    /// No node currently advertises `tuple/{ns}/primary` — either none was
    /// started, the primary's advertisement TTL lapsed, or it is opaque
    /// under backpressure.
    NoProvider,
    /// Primary is saturated; back off and retry.
    Backpressure { retry_after_ms: u64 },
    Timeout,
    /// Unknown item id (already acked, expired back to the queue, or never
    /// existed).
    NotFound,
    Io(std::io::Error),
    Rpc(String),
    /// Refused at the take door (adopter-surface Y11): an exposure rule selected the take, and the action evaluator or
    /// the exposure gate refused it. Nothing was taken. Only [`take_in`](TupleSpace::take_in) and
    /// [`take_by_key_in`](TupleSpace::take_by_key_in) return it.
    Refused(mycelium::door::DoorRefusal),
    /// This store has no next id below 2^53 (ER3-F1): it issues nothing new rather than an id a mirror would refuse,
    /// or wrap its counter. Reached only through a record or a WAL naming an id at the edge.
    IdSpaceExhausted,
    /// The node asked is not this space's primary, or is giving the role up to another (issue #1176) — a parked take is
    /// woken with this. Nothing was put, taken or completed: ask again — the ring names the primary within a few
    /// `cap_refresh`.
    NotServing,
}

/// What a take did, for the door's record: an item, nothing (it timed out), or unknown (a transport error — the
/// primary may have handed one out).
pub(crate) fn take_outcome<T>(taken: &Result<T, TupleError>) -> mycelium::door::DoorOutcome {
    use mycelium::door::DoorOutcome;
    match taken {
        Ok(_) => DoorOutcome::Completed,
        Err(TupleError::Rpc(_)) => DoorOutcome::Unknown,
        Err(_) => DoorOutcome::Nothing,
    }
}

impl std::fmt::Display for TupleError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            TupleError::NoProvider => write!(f, "no tuple-space primary resolvable"),
            TupleError::Backpressure { retry_after_ms } => {
                write!(f, "primary saturated; retry after {retry_after_ms} ms")
            }
            TupleError::Timeout => write!(f, "timed out"),
            TupleError::NotFound => write!(f, "unknown item id"),
            TupleError::Io(e) => write!(f, "wal io error: {e}"),
            TupleError::Rpc(s) => write!(f, "rpc error: {s}"),
            TupleError::Refused(r) => r.fmt(f),
            TupleError::IdSpaceExhausted => write!(f, "id space exhausted: no next id below 2^53"),
            TupleError::NotServing => write!(f, "the node asked is not this space's primary now; nothing was done, retry"),
        }
    }
}

impl std::error::Error for TupleError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            TupleError::Io(e) => Some(e),
            _ => None,
        }
    }
}

impl From<std::io::Error> for TupleError {
    fn from(e: std::io::Error) -> Self {
        TupleError::Io(e)
    }
}

/// Depth snapshot for one stage.
#[derive(Debug, Clone)]
pub struct TupleDepth {
    pub stage: Arc<str>,
    /// Items queued (not yet taken).
    pub depth: u32,
    /// Workers parked on `take` or `take_by_key` (may transiently include
    /// timed-out or dropped `take`s not yet reaped by a dispatch; a
    /// `take_by_key` leaves the count however it ends).
    pub waiters: u32,
    /// Items taken but not yet acked.
    pub inflight: u32,
}

/// Admission at one stage, **read at the primary** (item 4 PR 5, `docs/design/adaptive-stability.md`
/// §1's service objective: *rejected work reported beside completions, because a rejection is a
/// visible outcome, not a silence*). `rejected` counts `put`s refused at the watermark — the
/// self-imposed bound the primary enforces at the point where work is admitted (Tier B). Cumulative.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StageAdmission {
    pub stage: Arc<str>,
    /// `put`s accepted (queued or handed straight to a parked worker).
    pub admitted: u64,
    /// `put`s refused because the stage stood at `high_watermark`.
    pub rejected: u64,
    /// Items handed to a worker by `take`.
    pub taken: u64,
    /// The bound in force.
    pub high_watermark: u32,
}

// ─── TupleSpace ──────────────────────────────────────────────────────────────

/// Companion handle to an `Arc<GossipAgent>`. Producer and worker API for one
/// tuple space namespace; on a serving node it also owns the store, RPC
/// handlers, and background tasks.
pub struct TupleSpace {
    agent: Arc<GossipAgent>,
    cfg: TupleConfig,
    /// Created when this node assumes a serving role (primary or mirror).
    store: parking_lot::Mutex<Option<Arc<TupleStore>>>,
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
    /// Test seam: this primary does not look for rivals — the partition is still there.
    #[cfg(test)]
    blind: AtomicBool,
    /// Holding a registration keeps the capability advertised; dropping it
    /// tombstones the ad.
    primary_reg: parking_lot::Mutex<Option<CapabilityReg>>,
    /// Candidate / secondary advertisement.
    role_reg: parking_lot::Mutex<Option<CapabilityReg>>,
    /// `(epoch, wal_head)` last heard from the primary's heartbeat — where
    /// promotion replay starts.
    replay_cursor: parking_lot::Mutex<(u64, u64)>,
    /// Node that sent the last heartbeat — the replay target at promotion
    /// (the capability ad is gone by then, so the ring can't name it).
    last_heartbeat_sender: parking_lot::Mutex<Option<NodeId>>,
    /// Set when a mirrored record could not be applied (its WAL append was refused): the backfill
    /// drains the primary again, so the record is re-delivered once the WAL is repaired.
    mirror_gap: AtomicBool,
    /// Set by `shutdown` before it takes the tasks, so an `init_store` racing it aborts the
    /// maintenance task it starts instead of leaving it to hold the store (and the WAL's lock).
    shutting_down: AtomicBool,
    /// Guards against a second metrics writer after a role transition.
    metrics_running: AtomicBool,
    tasks: parking_lot::Mutex<Vec<tokio::task::JoinHandle<()>>>,
}

impl TupleSpace {
    /// Constructs the tuple space and starts whatever background machinery
    /// the configured role needs. Call after `agent.start()`.
    pub async fn new(
        agent: Arc<GossipAgent>,
        cfg: TupleConfig,
    ) -> Result<Arc<Self>, TupleError> {
        let ts = Arc::new(Self {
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
            #[cfg(test)]
            blind: AtomicBool::new(false),
            primary_reg: parking_lot::Mutex::new(None),
            role_reg: parking_lot::Mutex::new(None),
            replay_cursor: parking_lot::Mutex::new((0, 0)),
            last_heartbeat_sender: parking_lot::Mutex::new(None),
            shutting_down: AtomicBool::new(false),
            mirror_gap: AtomicBool::new(false),
            metrics_running: AtomicBool::new(false),
            tasks: parking_lot::Mutex::new(Vec::new()),
        });
        match ts.cfg.role {
            TupleRole::Primary => {
                ts.init_store()?;
                ts.become_primary();
            }
            TupleRole::Secondary => {
                ts.init_store()?;
                ts.become_secondary();
            }
            TupleRole::Auto => {
                let me = Arc::clone(&ts);
                let h = tokio::spawn(async move { me.run_election().await });
                ts.tasks.lock().push(h);
            }
            TupleRole::Client => {}
        }
        ts.register_door_kinds();
        Ok(ts)
    }

    /// The take door's kinds (adopter-surface Y11, #708's review, finding 1): a raw gateway call of `tuple.{ns}.take` or
    /// `tuple.{ns}.take_by_key` — `rpc/call`, `scatter`, `overlay/emit_reliable` — runs the take door's decision on
    /// `tuple:{ns}/{stage}`, selected or untouched exactly as the door is — at a gateway node that hosts this space; a
    /// gateway without it passes the call undecided. A payload that names no stage is decided on `tuple:{ns}/` (a rule
    /// on `*` selects it; one on a stage does not).
    fn register_door_kinds(&self) {
        for (op, door) in [("take", mycelium::door::OP_TUPLE_TAKE), ("take_by_key", mycelium::door::OP_TUPLE_TAKE_BY_KEY)] {
            let ns = Arc::clone(&self.cfg.namespace);
            let resource_of: mycelium::door::DoorKindResource = Arc::new(move |payload: &[u8]| {
                let stage = rpc::stage_of(payload).unwrap_or_else(|| Arc::from(""));
                mycelium::door::space_resource("tuple", &ns, &stage)
            });
            self.agent.register_door_kind(rpc::rpc_kind(&self.cfg.namespace, op), door, resource_of);
        }
    }

    fn init_store(&self) -> Result<(), TupleError> {
        let created = {
            let mut g = self.store.lock();
            if g.is_some() {
                return Ok(());
            }
            let store = Arc::new(if self.cfg.persist {
                TupleStore::persistent(
                    &self.cfg.wal_path,
                    self.cfg.checkpoint_every,
                    self.cfg.high_watermark,
                )?
            } else {
                TupleStore::transient(self.cfg.high_watermark)
            });
            store.log_first_term()?;
            *g = Some(Arc::clone(&store));
            store
        };
        // WAL maintenance runs wherever a WAL does — a mirror's too (#597 review, finding 1): the
        // compaction that repairs a writer poisoned by a failed append, and the periodic sync. It
        // ran on the primary only, so a secondary's poisoned WAL refused every later mirrored record.
        if self.cfg.persist {
            let h = spawn_wal_maintenance(created);
            let mut tasks = self.tasks.lock();
            if self.shutting_down.load(Ordering::SeqCst) {
                h.abort(); // `shutdown` already took the tasks; nothing else would stop this one
            } else {
                tasks.push(h);
            }
        }
        Ok(())
    }

    /// Whether the backfill should drain the primary again now.
    /// Not while this mirror's WAL refuses appends: every record would be refused again, the whole
    /// log re-fetched per tick (#597 re-review, finding 2). The gap waits for the repair.
    fn should_redrain(&self) -> bool {
        if self.store().is_some_and(|s| s.wal_refusing()) {
            return false;
        }
        self.mirror_gap.swap(false, Ordering::AcqRel)
    }

    /// Where the promotion replay starts in the old primary's log: the last heartbeat's cursor —
    /// or the start, when a refused record is pending, since the cursor (the old primary's head)
    /// cannot cover a record refused before it (#597 re-review, finding 3).
    fn promotion_replay_cursor(&self) -> (u64, u64) {
        if self.mirror_gap.swap(false, Ordering::AcqRel) {
            return (0, 0);
        }
        *self.replay_cursor.lock()
    }

    /// A mirrored record's WAL append was refused (it was not applied, so a re-delivery applies it): ask
    /// the backfill to drain the primary again.
    fn note_mirror_gap(&self, id: u64, e: &TupleError) {
        tracing::error!(id, error = %e, "tuple-space: mirror record refused; it is re-fetched once the WAL is repaired");
        self.mirror_gap.store(true, Ordering::Release);
    }

    pub(crate) fn store(&self) -> Option<Arc<TupleStore>> {
        self.store.lock().clone()
    }

    pub(crate) fn cfg(&self) -> &TupleConfig {
        &self.cfg
    }

    /// Records this node's store refused because the id they name has no next id below 2^53 (ER3-F1): applied, it
    /// would have left the id counter at the edge of `u64` and the next put would have wrapped it to 0. Counted,
    /// logged, never re-fetched.
    pub fn mirror_refused_ids(&self) -> u64 {
        self.store().map_or(0, |s| s.refused_ids())
    }

    /// This space's namespace.
    pub fn namespace(&self) -> &Arc<str> {
        &self.cfg.namespace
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

    fn store_expect(&self) -> Arc<TupleStore> {
        self.store().expect("serving role requires a store")
    }

    // ── Role assumption ──────────────────────────────────────────────────────

    /// Registers handlers, advertises `tuple`/`{ns}.primary`, and spawns the
    /// re-queue, checkpoint, and replication-heartbeat tasks. From a mirror, a new
    /// term first, so nothing issued here can be mistaken for the old primary's.
    /// `false`, and nothing changed, when the mirror is at that moment being
    /// emptied into another primary's.
    fn become_primary(self: &Arc<Self>) -> bool {
        if !self.gate.shift(Phase::Mirroring, Phase::Changing) && !self.gate.shift(Phase::Idle, Phase::Changing) {
            return false;
        }
        let store = self.store_expect();
        if let Err(e) = store.begin_term() {
            tracing::error!(ns = %self.cfg.namespace, error = %e, "tuple-space: the new primary's term is not in its log");
        }
        store.open_takes();
        *self.following.lock() = None;
        let role = self.role_gen.fetch_add(1, Ordering::SeqCst) + 1;
        let mut tasks = Vec::new();
        if !self.primary_handlers.swap(true, Ordering::SeqCst) {
            tasks = rpc::spawn_primary_handlers(self);
        }
        self.gate.set(Phase::Serving);
        self.advertise_primary();

        // Re-queue scan: items taken but not acked within worker_timeout are
        // returned to their stage (at-least-once delivery). Also evaporates
        // their advisory inflight keys.
        {
            let me = Arc::clone(self);
            let store2 = Arc::clone(&store);
            let timeout = Duration::from_secs(self.cfg.worker_timeout_secs);
            tasks.push(tokio::spawn(async move {
                let mut tick = tokio::time::interval(Duration::from_secs(30));
                tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
                loop {
                    tick.tick().await;
                    if me.role_gen.load(Ordering::SeqCst) != role {
                        return;
                    }
                    for id in store2.requeue_expired(timeout) {
                        me.clear_inflight_key(id);
                        tracing::warn!(id, "tuple-space: re-queued expired in-flight item");
                    }
                    me.sweep_stale_inflight_keys(timeout);
                }
            }));
        }

        // Replication-lag heartbeat: Signal each secondary the current WAL
        // position. Its sole purpose is delivering `(epoch, wal_head)` —
        // failure detection is the capability TTL, not this signal.
        {
            let me = Arc::clone(self);
            let store2 = Arc::clone(&store);
            let interval = self.cfg.heartbeat_interval;
            tasks.push(tokio::spawn(async move {
                let mut tick = tokio::time::interval(interval);
                tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
                let kind = rpc::rpc_kind(&me.cfg.namespace, "heartbeat");
                loop {
                    tick.tick().await;
                    if me.role_gen.load(Ordering::SeqCst) != role {
                        return;
                    }
                    let (epoch, head) = store2.wal_position();
                    let mut payload = Vec::with_capacity(16);
                    payload.extend_from_slice(&epoch.to_le_bytes());
                    payload.extend_from_slice(&head.to_le_bytes());
                    for node in me.resolve_role("secondary") {
                        // Pin a direct route to each secondary: the primary sends it Individual-
                        // scoped traffic both ways — this heartbeat AND every RPC *reply* (take/
                        // put/complete responses). Without the pin those degrade to flood-relay and
                        // the secondary's client RPC round-trip times out (#150). Symmetric with the
                        // secondary pinning the primary in `resolve_primary`.
                        me.agent.connect_peer(node.clone());
                        let _ = me.agent.mesh().emit(
                            Arc::clone(&kind),
                            SignalScope::Individual(node),
                            Bytes::copy_from_slice(&payload),
                        );
                    }
                }
            }));
        }

        if let Some(t) = self.spawn_metrics_writer() {
            tasks.push(t);
        }

        let me = Arc::clone(self);
        tasks.push(tokio::spawn(async move { me.watch_rivals(role).await }));

        self.keep(tasks);
        tracing::info!(ns = %self.cfg.namespace, "tuple-space: serving as primary");
        true
    }

    fn advertise_primary(&self) {
        let cap = election::holder_attributes(self.pinned())
            .into_iter()
            .fold(Capability::new("tuple", format!("{}.primary", self.cfg.namespace)), |c, (k, v)| c.with(k, v));
        let reg = self.agent.capabilities().advertise_capability(cap, self.cfg.cap_refresh);
        *self.primary_reg.lock() = Some(reg);
        *self.role_reg.lock() = None; // retract the candidate, secondary or draining ad
    }

    fn advertise_role(&self, role: &str) {
        let cap = Capability::new("tuple", format!("{}.{role}", self.cfg.namespace));
        let reg = self.agent.capabilities().advertise_capability(cap, self.cfg.cap_refresh);
        *self.role_reg.lock() = Some(reg);
    }

    /// An operator configured this node as the primary.
    fn pinned(&self) -> bool {
        self.cfg.role == TupleRole::Primary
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
                tracing::warn!(ns = %self.cfg.namespace, ?others, ?standing, "tuple-space: another primary of this namespace");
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
    /// space takes nothing new: parked takes are woken, the items workers hold are finished here, the rest is sent, and
    /// it is a mirror once the winner has confirmed every item. If the winner goes and no other primary is left, it serves again with all it had.
    async fn give_way(self: &Arc<Self>, to: NodeId) -> bool {
        if self.store_expect().holds_unsendable() {
            tracing::error!(ns = %self.cfg.namespace, %to,
                "tuple-space: another primary stands, but an item here is too large to send to it; still serving, so nothing is lost");
            return false;
        }
        if ring_handover::hello(&self.agent, &self.exchange(), &to).await.is_err() || !self.gate.shift(Phase::Serving, Phase::Draining) {
            return false;
        }
        self.gate.quiesce().await;
        self.store_expect().close();
        tracing::warn!(ns = %self.cfg.namespace, %to, "tuple-space: giving way to another primary; handing over");
        self.advertise_role("draining");
        *self.primary_reg.lock() = None;
        let store = self.store_expect();
        let lease = Duration::from_secs(self.cfg.worker_timeout_secs);
        let pause = self.cfg.cap_refresh.min(Duration::from_secs(1));
        let mut to = Some(to);
        let mut told = HashSet::new();
        let (mut alone, mut failed) = (0u32, 0u32);
        loop {
            for id in store.requeue_expired(lease) {
                self.clear_inflight_key(id);
            }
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
                    tracing::warn!(ns = %self.cfg.namespace, to = %winner, ?e, failed, "tuple-space: a hand-over round failed");
                    if failed >= GIVE_UP_ROUNDS {
                        break;
                    }
                }
            }
            tokio::time::sleep(pause).await;
        }
        if self.gate.shift(Phase::Draining, Phase::Serving) {
            self.rivals.abandoned.fetch_add(1, Ordering::Relaxed);
            tracing::warn!(ns = %self.cfg.namespace, "tuple-space: the hand-over was given up; serving again");
            store.open_takes();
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
            store.discard(*id);
            told.insert(*id);
            // This space's own mirrors, while it still has any: a mirror joining a primary speaks for nobody.
            if self.gate.phase() == Phase::Draining {
                self.clear_inflight_key(*id);
                self.replicate(Record::Ack { id: *id });
            }
        }
        Ok(round)
    }

    /// After a round that left nothing behind: replace this store by a mirror of `to`'s. Checked again with every
    /// operation stopped, since a take can end between the round and here. The winner's items are fetched first, so there is
    /// no moment at which this node has let go of the items and the winner's death would lose them here.
    async fn empty_into(self: &Arc<Self>, to: &NodeId, round: Round, told: &HashSet<u64>, from: Phase) -> bool {
        let mut records = Vec::new();
        if !self.drive_wal_replay(to.clone(), 0, 0, |chunk| match chunk {
            Some(chunk) => records.extend(chunk),
            None => records.clear(),
        }).await
        {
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
                .inspect_err(|e| tracing::error!(error = %e, "tuple-space: the store could not be emptied; still handing over"))
                .is_ok();
        if emptied {
            self.apply_records(&records);
        }
        self.gate.set(from);
        emptied
    }

    /// Join `to` as its mirror. A store with no past, or one whose history the primary shares, keeps what it has and
    /// sends only items the primary certainly never held. Any other — a former primary's, back from its log, or a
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

    pub(crate) fn serve_offer(self: &Arc<Self>, offer: &Offer) -> Result<(Vec<Term>, Vec<Verdict>), TupleError> {
        let _pass = self.gate.enter().ok_or(TupleError::NotServing)?;
        let (terms, verdicts, completed) = self.store_expect().answer(offer)?;
        for id in completed {
            self.clear_inflight_key(id);
            self.replicate(Record::Ack { id });
        }
        Ok((terms, verdicts))
    }

    /// Take in items another primary handed over, each under the id this one gave it; answered once they are in the log
    /// and the log is synced, because the sender lets go of them on that answer.
    pub(crate) fn serve_adopt(&self, items: Vec<(u64, Record)>) -> Result<usize, TupleError> {
        let _pass = self.gate.enter().ok_or(TupleError::NotServing)?;
        let store = self.store_expect();
        let mut n = 0;
        for (term, rec) in items {
            let Record::Put { id, stage, payload, key } = rec else { continue };
            if !store.knows(Origin { term, id }) {
                continue; // asked for by another primary, under a term this one never had
            }
            n += 1;
            if store.put_with_id(&stage, id, payload.clone(), key.clone())? {
                self.rivals.taken_over.fetch_add(1, Ordering::Relaxed);
                self.replicate(Record::Put { id, stage, payload, key });
            }
        }
        store.checkpoint_if_due(true)?;
        Ok(n)
    }

    fn exchange(&self) -> Kinds {
        Kinds { offer: rpc::rpc_kind(&self.cfg.namespace, "offer"), adopt: rpc::rpc_kind(&self.cfg.namespace, "adopt") }
    }

    /// The ring's own name, which is what makes rendezvous spread: two rings must order the same candidates
    /// differently, or every ring lands on one node (P10 — a coordinator nobody declared).
    fn ring(&self) -> String {
        let ns = &self.cfg.namespace;
        format!("tuple/{ns}.primary")
    }

    /// Periodic monitoring writer: per-stage counters under
    /// `sys/tuple/{node}/{ns}/…` plus the backpressure pheromone.
    ///
    /// Two plan deviations, both deliberate:
    /// - Keys carry the namespace segment so two tuple spaces on one node
    ///   cannot collide.
    /// - The pressure signal is a `sys/tuple/...` key with an embedded
    ///   timestamp (read-side freshness, like every soft-state key here)
    ///   rather than a `sys/load/` entry: the load-state value encoding is
    ///   internal to the substrate, and evaporating the primary capability
    ///   under load would false-trigger the secondary's failure detector.
    fn spawn_metrics_writer(self: &Arc<Self>) -> Option<tokio::task::JoinHandle<()>> {
        // One writer per node regardless of how many role transitions happen
        // (a promoted secondary reuses the writer it already has).
        if self.metrics_running.swap(true, Ordering::AcqRel) {
            return None;
        }
        let me = Arc::clone(self);
        // Cadence: cap_refresh, capped at the plan's 10 s. Reusing the
        // advertisement interval keeps test configs single-knob.
        let interval = me.cfg.cap_refresh.min(Duration::from_secs(10));
        Some(tokio::spawn(async move {
            let mut tick = tokio::time::interval(interval);
            tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            let node = me.agent.node_id().to_string();
            let ns = Arc::clone(&me.cfg.namespace);
            let base = format!("sys/tuple/{node}/{ns}");
            let hw = me.cfg.high_watermark;
            let low = (hw as f64 * 0.7) as u32;
            loop {
                tick.tick().await;
                let Some(store) = me.store() else { continue };
                // Role is read each tick: a promoted secondary's writer
                // starts reporting (and pressure-marking) as primary.
                let role: &str = match me.gate.phase() {
                    Phase::Serving => "primary",
                    Phase::Draining => "draining",
                    _ => "secondary",
                };
                let kv = me.agent.kv();
                let _ = kv.set(format!("{base}/role"), Bytes::from(role.to_string()));
                let _ = kv.set(
                    format!("{base}/wal_bytes"),
                    Bytes::from(store.wal_bytes().to_string()),
                );
                // Only once there was something to say: a namespace that never had a second primary writes none.
                let seen = me.rivals();
                if seen != RivalStats::default() {
                    for (field, v) in [
                        ("rivals", seen.rivals),
                        ("detected", seen.detected),
                        ("pinned_conflicts", seen.pinned_conflicts),
                        ("stepped_down", seen.stepped_down),
                        ("abandoned", seen.abandoned),
                        ("handed_over", seen.handed_over),
                        ("taken_over", seen.taken_over),
                    ] {
                        let _ = kv.set(format!("{base}/rivals/{field}"), Bytes::from(v.to_string()));
                    }
                }
                for m in store.metrics_snapshot() {
                    let sb = format!("{base}/stage/{}", m.stage);
                    let _ = kv.set(format!("{sb}/depth"), Bytes::from(m.depth.to_string()));
                    let _ = kv.set(format!("{sb}/waiters"), Bytes::from(m.waiters.to_string()));
                    let _ = kv.set(format!("{sb}/inflight"), Bytes::from(m.inflight.to_string()));
                    let _ = kv.set(format!("{sb}/put_total"), Bytes::from(m.put_total.to_string()));
                    let _ = kv.set(format!("{sb}/take_total"), Bytes::from(m.take_total.to_string()));
                    let _ = kv.set(format!("{sb}/hot_total"), Bytes::from(m.hot_total.to_string()));
                    let _ = kv.set(format!("{sb}/rejected_total"), Bytes::from(m.rejected_total.to_string()));
                    let _ = kv.set(
                        format!("{sb}/queue_p99_us"),
                        Bytes::from(m.queue_p99_us.to_string()),
                    );
                    // Backpressure pheromone with 0.7 hysteresis: written at
                    // the watermark, cleared below 70% of it, untouched in
                    // between to prevent oscillation. Primary-only.
                    if me.is_primary() {
                        let pkey = format!("{base}/pressure/{}", m.stage);
                        if m.depth >= hw {
                            let v = format!(
                                "{{\"depth\":{},\"written_at_ms\":{}}}",
                                m.depth,
                                store::now_ms()
                            );
                            let _ = kv.set(pkey, Bytes::from(v));
                        } else if m.depth < low {
                            let _ = kv.delete(pkey);
                        }
                    }
                }
            }
        }))
    }

    /// True when `node`'s pressure pheromone for `stage` is set and fresh
    /// (within 3× the metrics cadence — the standard evaporation window).
    fn pressure_fresh(&self, node: &NodeId, stage: &str) -> bool {
        let key = format!(
            "sys/tuple/{node}/{}/pressure/{stage}",
            self.cfg.namespace
        );
        let Some(value) = self.agent.kv().get(&key) else { return false };
        let written = std::str::from_utf8(&value)
            .ok()
            .and_then(|s| s.rsplit_once("\"written_at_ms\":"))
            .and_then(|(_, t)| t.trim_end_matches('}').parse::<u64>().ok());
        let window = self.cfg.cap_refresh.min(Duration::from_secs(10)) * 3;
        written.is_some_and(|w| {
            store::now_ms().saturating_sub(w) <= window.as_millis() as u64
        })
    }

    /// Advertises `{ns}.secondary`, mirrors replicated items, tracks the
    /// primary's WAL position, and promotes when the primary's capability
    /// evaporates.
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

        // Heartbeat receiver: record the primary's (epoch, wal_head) so
        // promotion knows where replay starts.
        {
            let me = Arc::clone(self);
            let mut rx = self
                .agent
                .mesh()
                .signal_rx(rpc::rpc_kind(&self.cfg.namespace, "heartbeat"));
            tasks.push(tokio::spawn(async move {
                while let Some(sig) = rx.recv().await {
                    if me.role_gen.load(Ordering::SeqCst) != role {
                        return;
                    }
                    let p = &sig.payload;
                    // The followed primary's only: another's position is in another log (issue #1176).
                    if p.len() >= 16 && me.following.lock().as_ref() == Some(&sig.sender) {
                        let epoch = u64::from_le_bytes(p[..8].try_into().unwrap());
                        let head = u64::from_le_bytes(p[8..16].try_into().unwrap());
                        *me.replay_cursor.lock() = (epoch, head);
                        *me.last_heartbeat_sender.lock() = Some(sig.sender.clone());
                    }
                }
            }));
        }

        // Join-time WAL backfill: live replication only ships records put while this
        // secondary is present, so a late joiner otherwise holds a *partial* mirror and a
        // subsequent failover silently loses the pre-join backlog — the operator believes
        // redundancy is restored when it never was (found by
        // tests/failover.rs::succession_chain_late_secondary_joins_promoted_primary). Drive
        // the same paginated wal_replay the promotion path uses, against the live primary,
        // starting blind at (0,0): the first response corrects the epoch, and apply_records
        // dedupes overlap with concurrent live replicate RPCs. Retries each interval until
        // drained once; exits if this node promotes meanwhile.
        {
            let me = Arc::clone(self);
            let interval = self.cfg.cap_refresh;
            tasks.push(tokio::spawn(async move {
                let mut tick = tokio::time::interval(interval);
                tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
                loop {
                    tick.tick().await;
                    if me.role_gen.load(Ordering::SeqCst) != role {
                        return; // promoted while waiting — the replay path owns catch-up now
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
                            // What was heard from an earlier primary is a position in another log.
                            *me.replay_cursor.lock() = (0, 0);
                            *me.last_heartbeat_sender.lock() = None;
                            *me.following.lock() = Some(p.clone());
                            p
                        }
                    };
                    let drained = me
                        .drive_wal_replay(primary.clone(), 0, 0, |chunk| {
                            if let (Some(records), Some(_pass)) = (chunk, me.enter_to_apply(&primary)) {
                                me.apply_records(&records);
                            }
                        })
                        .await;
                    if drained {
                        tracing::info!(
                            ns = %me.cfg.namespace,
                            "tuple-space: join-time wal backfill drained"
                        );
                        // Drained once. Stay, to drain again whenever a mirrored record was refused
                        // (`mirror_gap`), so it is re-delivered after the WAL repairs. An item acked before the
                        // primary knew to replicate here, and compacted away since, is in no log: ask after what this
                        // mirror holds, twice, once replication is under way.
                        let mut ticks = 0u32;
                        loop {
                            tick.tick().await;
                            if me.role_gen.load(Ordering::SeqCst) != role {
                                return;
                            }
                            if me.rejoin.swap(false, Ordering::AcqRel) {
                                *me.following.lock() = None;
                            }
                            if me.following.lock().as_ref() != Some(&primary) || me.should_redrain() {
                                break;
                            }
                            ticks = ticks.saturating_add(1);
                            if VERIFY_TICKS.contains(&ticks) {
                                let _ = me.exchange_round(&primary, &mut HashSet::new(), Reach::Join).await;
                            }
                        }
                    }
                    // Unreachable / partial / a gap to refill: retry next tick.
                }
            }));
        }

        // Warm-keeper: keep the secondary→primary *direct* link established ahead of client ops.
        // Writers connect lazily on first frame, so an un-warmed link makes the first
        // take/put/complete pay TCP(+TLS) setup on its own deadline — the S13 cold-start miss
        // (#150). `connect_peer` both pins the direct route and sends a warmup Ping; ticking below
        // the writer idle-timeout keeps the link hot, and starting now means it is up before the
        // first client op after readiness. Skips self (a primary co-resolving its own role).
        {
            let me = Arc::clone(self);
            // A short cadence gives fast startup convergence and stays well under the 30 s writer
            // idle-timeout; `cap_refresh` is the floor for unusually slow rings.
            let interval = self.cfg.cap_refresh.min(Duration::from_secs(2));
            tasks.push(tokio::spawn(async move {
                let mut tick = tokio::time::interval(interval);
                tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
                let me_id = me.agent.node_id().clone();
                loop {
                    tick.tick().await;
                    if me.role_gen.load(Ordering::SeqCst) != role {
                        return;
                    }
                    for primary in me.resolve_role("primary") {
                        if primary != me_id {
                            me.agent.connect_peer(primary);
                        }
                    }
                }
            }));
        }

        // Promotion watch: the capability ring IS the failure detector. Two
        // consecutive empty resolves (one advertisement interval apart, per
        // the plan's split-brain guard) → catch up from the old primary's
        // WAL if reachable, fence next_id, and take over.
        //
        // "Evaporated" means *was there, then gone*. An empty resolve before this
        // watch has ever SEEN the primary's advertisement is startup propagation
        // lag, not failure — on a CPU-starved host the first sighting can take many
        // intervals, and promoting on lag creates a split-brain primary that never
        // demotes (the hosted-CI S13 failure, #150: node-b promoted 2 s after
        // startup while node-a was serving the whole time). Before first sight the
        // watch only promotes after a much longer orphan grace — the primary may
        // genuinely be dead while this secondary (re)starts, so availability still
        // needs a bounded path; propagation lag does not survive 10 intervals.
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
                        // Was there, now gone — confirm one interval later.
                        tokio::time::sleep(interval).await;
                        if me.primary_in_sight() {
                            continue;
                        }
                        // The one followed is gone and another serves: join that one, do not add a third.
                        if !me.resolve_role("primary").is_empty() {
                            *me.following.lock() = None;
                            continue;
                        }
                        tracing::warn!(
                            ns = %me.cfg.namespace,
                            "tuple-space: primary evaporated — promoting"
                        );
                    } else {
                        // Never seen: propagation lag until the orphan grace expires.
                        unseen_ticks += 1;
                        if unseen_ticks < ORPHAN_GRACE_TICKS {
                            continue;
                        }
                        tracing::warn!(
                            ns = %me.cfg.namespace,
                            ticks = ORPHAN_GRACE_TICKS,
                            "tuple-space: no primary ever seen within the orphan grace — promoting"
                        );
                    }
                    me.replay_from_old_primary().await;
                    if me.become_primary() {
                        return;
                    }
                }
            }));
        }

        if let Some(t) = self.spawn_metrics_writer() {
            tasks.push(t);
        }

        self.keep(tasks);
        tracing::info!(ns = %self.cfg.namespace, "tuple-space: mirroring as secondary");
    }

    /// The store refused to open (a corrupt WAL, a second owner, an unreadable file): say why — the
    /// error names the file and, for corruption, the byte — and withdraw the candidacy, so the ring
    /// does not keep electing a node that cannot serve (#597 review, finding 2).
    fn withdraw_after_store_refusal(&self, e: &TupleError) {
        tracing::error!(
            ns = %self.cfg.namespace,
            wal = %self.cfg.wal_path.display(),
            error = %e,
            "tuple-space: the store refused to open; withdrawing the candidacy and staying client"
        );
        *self.role_reg.lock() = None;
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

    /// `TupleRole::Auto`: advertise as candidate, let candidates settle,
    /// then self-assign. The plan's bare resolve-then-promote races when two
    /// candidates start together; the ring's negotiated election rule breaks the tie
    /// deterministically — still no coordinator, every node reaches the same
    /// conclusion from its own view of the ring.
    async fn run_election(self: Arc<Self>) {
        let ns = &self.cfg.namespace;
        // The candidate ad carries which election rules this build can compute, so the ring
        // negotiates rather than flag-days (`mycelium::election`). On the *candidate*, not the
        // primary: the negotiation is over who might win, not over who did.
        let (attr, value) = election::rule_attribute();
        let reg = self.agent.capabilities().advertise_capability(
            Capability::new("tuple", format!("{ns}.candidate")).with(attr, value),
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
            // A space giving way will be somebody's mirror, or serve again; either way the ring has its primary.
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

    /// Best-effort catch-up from the (possibly dead) old primary's WAL,
    /// starting at the last heartbeat cursor. Unreachable primary → promote
    /// with what live replication already delivered (at-least-once boundary).
    async fn replay_from_old_primary(self: &Arc<Self>) {
        let old_primary = {
            // The ad evaporated, so resolve won't return it — but the replay
            // RPC may still connect if the process is alive (graceful
            // step-down, network blip). Last known provider is gone from the
            // ring; nothing to ask. Try any node still advertising candidate
            // state? No: the WAL lives on the old primary only. Use the last
            // heartbeat sender if we ever heard one.
            self.last_heartbeat_sender.lock().clone()
        };
        let Some(target) = old_primary else { return };
        let (epoch, offset) = self.promotion_replay_cursor();
        let from = target.clone();
        let apply = |chunk: Option<Vec<Record>>| {
            if let (Some(records), Some(_pass)) = (chunk, self.enter_to_apply(&from)) {
                self.apply_records(&records);
            }
        };
        if self.drive_wal_replay(target, epoch, offset, apply).await {
            tracing::info!("tuple-space: wal replay drained before promotion");
        } else {
            tracing::warn!(
                "tuple-space: old primary unreachable during replay; promoting with mirrored state"
            );
        }
    }

    /// Drive the paginated `wal_replay` RPC against `target`, giving each chunk's records to `take` — `None` when the
    /// target's log was compacted meanwhile and its records start again. Applying them is idempotent: the store's index
    /// dedupes overlap with live `replicate` RPCs and epoch restarts. Shared by the promotion replay, the join-time
    /// backfill and the end of a hand-over.
    /// Returns `true` when the target's WAL reported drained, `false` on unreachable /
    /// undecodable / loop-exhausted (callers decide the log severity).
    async fn drive_wal_replay(
        self: &Arc<Self>,
        target: NodeId,
        mut epoch: u64,
        mut offset: u64,
        mut take: impl FnMut(Option<Vec<Record>>),
    ) -> bool {
        let kind = rpc::rpc_kind(&self.cfg.namespace, "wal_replay");
        for _ in 0..10_000 {
            let req = rpc::enc_wal_replay_req(
                epoch,
                offset,
                self.cfg.replay_chunk_size,
                self.cfg.replay_chunk_bytes,
            );
            let resp = self
                .agent
                .service()
                .rpc_call(target.clone(), Arc::clone(&kind), req, Duration::from_secs(10))
                .await;
            let Ok(resp) = resp else { return false };
            let Ok(chunk) = rpc::dec_wal_replay_resp(&resp) else { return false };
            if chunk.epoch != epoch {
                // Compaction reset the offsets — restart from 0; the mirror
                // map dedupes re-applied puts.
                epoch = chunk.epoch;
                offset = 0;
                take(None);
                continue;
            }
            take(Some(store::decode_records(&chunk.raw)));
            offset = chunk.next_offset;
            if chunk.done {
                return true;
            }
        }
        false
    }

    /// Mirror application of replicated/replayed records. Identical for the
    /// live path and the promotion replay; the store's index dedupes.
    pub(crate) fn apply_records(&self, records: &[Record]) {
        let Some(store) = self.store() else { return };
        for rec in records {
            // Every id a record names fences this store (ER6-T): a compacted primary's log can name
            // its highest id only in an `Ack`, a state chunk only in its closing `Take`. A `Put`'s id
            // (and a `Complete`'s new one) is fenced, and logged, by `put_with_id` itself.
            let named = match rec {
                Record::Take { id, .. } | Record::Ack { id } => Some(*id),
                Record::Complete { old_id, .. } => Some(*old_id),
                Record::Put { .. } | Record::Terms(_) => None,
            };
            if let Some(named) = named
                // Saturating: an id at `u64::MAX` reaches `fence_past` past the limit, which refuses it (ER3-F1).
                && let Err(e) = store.fence_past(named.saturating_add(1))
            {
                tracing::error!(id = named, error = %e, "tuple-space: the mirror's id fence was set but not logged");
            }
            match rec {
                // An id past the limit is refused, and counted, by the store.
                Record::Put { id, stage, payload, key } => {
                    if let Err(e) = store.put_with_id(stage, *id, payload.clone(), key.clone()) {
                        self.note_mirror_gap(*id, &e);
                    }
                }
                Record::Ack { id } => {
                    store.discard(*id);
                }
                Record::Complete { old_id, new_id, stage, payload, key } => {
                    store.discard(*old_id);
                    if let Err(e) = store.put_with_id(stage, *new_id, payload.clone(), key.clone()) {
                        self.note_mirror_gap(*new_id, &e);
                    }
                }
                // The primary's terms are taken when this mirror joins it, not from its log (issue #1176).
                Record::Terms(_) => {}
                // A mirror keeps taken items queued: on promotion they are
                // simply still available — the at-least-once contract.
                Record::Take { .. } => {}
            }
        }
    }

    // ── Serving paths (primary) — shared by RPC handlers and local calls ────

    pub(crate) fn serve_put(&self, stage: &str, payload: Bytes) -> Result<u64, TupleError> {
        let _pass = self.gate.enter().ok_or(TupleError::NotServing)?;
        let store = self.store_expect();
        let id = store.put(stage, payload.clone())?;
        self.replicate(Record::Put {
            id,
            stage: Arc::from(stage),
            payload,
            key: None,
        });
        Ok(id)
    }

    /// The item taken, its id and the term that id is of. A take can park, so it does not enter the gate: the store itself
    /// refuses and wakes takes once it is closed.
    pub(crate) async fn serve_take(
        &self,
        stage: &str,
        timeout: Duration,
        worker: &NodeId,
    ) -> Result<(u64, u64, Bytes), TupleError> {
        if self.gate.phase() != Phase::Serving {
            return Err(TupleError::NotServing);
        }
        let store = self.store_expect();
        let (id, payload) = store.take(stage, timeout).await?;
        self.write_inflight_key(id, stage, worker);
        Ok((id, store.name(id).native.term, payload))
    }

    pub(crate) fn serve_complete(
        &self,
        id: u64,
        term: u64,
        next_stage: &str,
        payload: Bytes,
    ) -> Result<u64, TupleError> {
        let _pass = self.gate.enter_to_finish().ok_or(TupleError::NotServing)?;
        let store = self.store_of_take(id, term)?;
        let new_id = store.complete(id, next_stage, payload.clone())?;
        self.clear_inflight_key(id);
        self.replicate(Record::Complete {
            old_id: id,
            new_id,
            stage: Arc::from(next_stage),
            payload,
            key: None,
        });
        Ok(new_id)
    }

    /// The store, if the take `(id, term)` can be one it granted: another store's number names nothing here.
    fn store_of_take(&self, id: u64, term: u64) -> Result<Arc<TupleStore>, TupleError> {
        let store = self.store_expect();
        if term != 0 && !store.knows(Origin { term, id }) {
            return Err(TupleError::NotFound);
        }
        Ok(store)
    }

    pub(crate) fn serve_ack(&self, id: u64, term: u64) -> Result<(), TupleError> {
        let _pass = self.gate.enter_to_finish().ok_or(TupleError::NotServing)?;
        let store = self.store_of_take(id, term)?;
        store.ack(id)?;
        self.clear_inflight_key(id);
        self.replicate(Record::Ack { id });
        Ok(())
    }

    // ── M13 / WS-G keyed serve paths ─────────────────────────────────────────
    // The key is carried on the WAL record AND on replication (G1b) so a keyed in-flight item
    // re-queues under its key across a primary crash / promotion.
    pub(crate) fn serve_put_keyed(&self, stage: &str, key: Arc<str>, payload: Bytes) -> Result<u64, TupleError> {
        let _pass = self.gate.enter().ok_or(TupleError::NotServing)?;
        let store = self.store_expect();
        let id = store.put_keyed(stage, Arc::clone(&key), payload.clone())?;
        self.replicate(Record::Put { id, stage: Arc::from(stage), payload, key: Some(key) });
        Ok(id)
    }

    pub(crate) async fn serve_take_by_key(
        &self,
        stage: &str,
        key: &str,
        timeout: Duration,
        worker: &NodeId,
    ) -> Result<(u64, u64, Bytes), TupleError> {
        if self.gate.phase() != Phase::Serving {
            return Err(TupleError::NotServing);
        }
        let store = self.store_expect();
        let (id, payload) = store.take_by_key(stage, key, timeout).await?;
        self.write_inflight_key(id, stage, worker);
        Ok((id, store.name(id).native.term, payload))
    }

    pub(crate) fn serve_complete_keyed(
        &self,
        id: u64,
        term: u64,
        next_stage: &str,
        key: Arc<str>,
        payload: Bytes,
    ) -> Result<u64, TupleError> {
        let _pass = self.gate.enter_to_finish().ok_or(TupleError::NotServing)?;
        let store = self.store_of_take(id, term)?;
        let new_id = store.complete_keyed(id, next_stage, Arc::clone(&key), payload.clone())?;
        self.clear_inflight_key(id);
        self.replicate(Record::Complete { old_id: id, new_id, stage: Arc::from(next_stage), payload, key: Some(key) });
        Ok(new_id)
    }

    /// Fire-and-forget replication to every live secondary. Not on the
    /// producer's critical path. Items above `mirror_payload_limit` are
    /// skipped — the WAL replay at promotion is their recovery path.
    fn replicate(&self, rec: Record) {
        if let Record::Put { payload, .. } | Record::Complete { payload, .. } = &rec
            && payload.len() > self.cfg.mirror_payload_limit
        {
            return;
        }
        let secondaries = self.resolve_role("secondary");
        if secondaries.is_empty() {
            return;
        }
        let body = rpc::enc_replicate(self.store_expect().term(), &rec);
        let kind = rpc::rpc_kind(&self.cfg.namespace, "replicate");
        let agent = Arc::clone(&self.agent);
        tokio::spawn(async move {
            for node in secondaries {
                let mut ok = false;
                for _ in 0..2 {
                    match agent
                        .service()
                        .rpc_call(
                            node.clone(),
                            Arc::clone(&kind),
                            body.clone(),
                            Duration::from_secs(5),
                        )
                        .await
                    {
                        Ok(_) => {
                            ok = true;
                            break;
                        }
                        Err(_) => continue,
                    }
                }
                if !ok {
                    tracing::warn!(%node, "tuple-space: replication unconfirmed");
                }
            }
        });
    }

    // ── Inflight visibility keys (advisory, cluster-wide) ───────────────────

    fn inflight_key(&self, id: u64) -> String {
        format!("tuple/inflight/{}/{id}", self.cfg.namespace)
    }

    fn write_inflight_key(&self, id: u64, stage: &str, worker: &NodeId) {
        let value = format!(
            "{{\"stage\":\"{stage}\",\"worker\":\"{worker}\",\"taken_at_ms\":{}}}",
            store::now_ms()
        );
        let _ = self.agent.kv().set(self.inflight_key(id), Bytes::from(value));
    }

    fn clear_inflight_key(&self, id: u64) {
        let _ = self.agent.kv().delete(self.inflight_key(id));
    }

    /// Deletes advisory inflight keys whose deadline passed — covers keys
    /// orphaned by a primary that died between re-queue and delete.
    fn sweep_stale_inflight_keys(&self, timeout: Duration) {
        let prefix = format!("tuple/inflight/{}/", self.cfg.namespace);
        let cutoff = store::now_ms().saturating_sub(timeout.as_millis() as u64);
        for (key, value) in self.agent.kv().scan_prefix(&prefix) {
            let taken = std::str::from_utf8(&value)
                .ok()
                .and_then(|s| s.rsplit_once("\"taken_at_ms\":"))
                .and_then(|(_, t)| t.trim_end_matches('}').parse::<u64>().ok());
            if taken.is_some_and(|t| t <= cutoff) {
                let _ = self.agent.kv().delete(key);
            }
        }
    }

    // ── Resolution ───────────────────────────────────────────────────────────

    fn resolve_role(&self, role: &str) -> Vec<NodeId> {
        self.resolve_role_pairs(role).into_iter().map(|(node, _)| node).collect()
    }

    /// The same resolve, keeping each candidate's `Capability` — the election reads the advertised
    /// rule attribute, which `resolve_role` throws away.
    fn resolve_role_pairs(&self, role: &str) -> Vec<(NodeId, Capability)> {
        let filter = CapFilter::new("tuple", format!("{}.{role}", self.cfg.namespace));
        self.agent.capabilities().resolve(&filter)
    }

    /// Resolve the current primary from the capability ring. With more than one resolved, the one the ring's rule lets
    /// stand, so callers gather there while the others give way (issue #1176). Never this node unless it serves: its own
    /// advertisement can outlive its role.
    fn resolve_primary(&self) -> Result<NodeId, TupleError> {
        let mut holders = self.resolve_role_pairs("primary");
        if !self.is_primary() {
            holders.retain(|(n, _)| n != self.agent.node_id());
        }
        let primary = election::preferred(&self.ring(), &holders).cloned().ok_or(TupleError::NoProvider)?;
        // Pin a direct forwarding route to the primary: client ops (put/take/complete) are
        // Individual-scoped RPCs, and an unpinned non-active peer would degrade them to
        // flood-relay latency → request-response timeouts (#150). Idempotent + cheap.
        self.agent.connect_peer(primary.clone());
        Ok(primary)
    }

    /// Resolve the primary, **waiting** (bounded) for its capability to appear.
    ///
    /// The `tuple/{ns}/primary` advertisement gossips at the `cap_refresh` cadence, so a client op
    /// issued before it has propagated to this node would otherwise fail immediately with
    /// `NoProvider` — a race the secondary loses right after startup/failover. **Every pipeline op
    /// resolves through this** (`put`/`put_keyed`/`take`/`take_by_key`/`complete`/`complete_keyed`/
    /// `ack`) so discovery-wait is symmetric across the API — `BackpressureMode::Raise` means
    /// "don't block on a *saturated* primary", not "race capability gossip" (the put-vs-take
    /// asymmetry was analysis Run 41's API finding; take/complete alone got this in #154, found via
    /// scenario S13/#150). Only [`depth`](Self::depth) stays fail-fast: it *is* the discovery probe
    /// monitors poll, so blocking it would hide the very state it reports. Bounded at the
    /// capability evaporation window (3× refresh): beyond that a genuinely absent primary should
    /// surface `NoProvider`, not block forever.
    async fn resolve_primary_blocking(&self) -> Result<NodeId, TupleError> {
        let deadline = tokio::time::Instant::now() + self.cfg.cap_refresh * 3;
        let mut backoff = Duration::from_millis(100);
        loop {
            match self.resolve_primary() {
                Ok(p) => return Ok(p),
                Err(TupleError::NoProvider)
                    if tokio::time::Instant::now() + backoff < deadline =>
                {
                    tokio::time::sleep(backoff).await;
                    backoff = (backoff * 2).min(Duration::from_secs(1));
                }
                other => return other,
            }
        }
    }

    fn serving_locally(&self) -> Option<Arc<TupleStore>> {
        if self.is_primary() {
            self.store()
        } else {
            None
        }
    }

    // ── Producer API ─────────────────────────────────────────────────────────

    /// Write an item to `stage`. Returns the item id.
    ///
    /// With [`BackpressureMode::Raise`] a saturated primary surfaces
    /// [`TupleError::Backpressure`] immediately; with `Block` the call
    /// retries — that, and [`TupleError::NotServing`] — with exponential
    /// backoff until its deadline.
    pub async fn put(&self, stage: &str, payload: Bytes) -> Result<u64, TupleError> {
        match self.cfg.backpressure_mode {
            BackpressureMode::Raise => self.put_once(stage, &payload).await,
            BackpressureMode::Block(limit) => {
                let deadline = tokio::time::Instant::now() + limit;
                let mut backoff = Duration::from_millis(100);
                loop {
                    match self.put_once(stage, &payload).await {
                        Err(TupleError::Backpressure { .. } | TupleError::NoProvider | TupleError::NotServing)
                            if tokio::time::Instant::now() + backoff < deadline =>
                        {
                            tokio::time::sleep(backoff).await;
                            backoff = (backoff * 2).min(Duration::from_secs(5));
                        }
                        other => return other,
                    }
                }
            }
        }
    }

    async fn put_once(&self, stage: &str, payload: &Bytes) -> Result<u64, TupleError> {
        if self.serving_locally().is_some() {
            return self.serve_put(stage, payload.clone());
        }
        let primary = self.resolve_primary_blocking().await?;
        // The pressure pheromone lets producers back off without spending an
        // RPC on a saturated primary; the store's watermark check remains
        // the authoritative gate behind it.
        if self.pressure_fresh(&primary, stage) {
            return Err(TupleError::Backpressure { retry_after_ms: 500 });
        }
        let resp = self
            .agent
            .service()
            .rpc_call(
                primary,
                rpc::rpc_kind(&self.cfg.namespace, "put"),
                rpc::enc_put_req(stage, payload),
                Duration::from_secs(10),
            )
            .await
            .map_err(rpc_err)?;
        rpc::dec_id_resp(&resp)
    }

    // ── Worker API ───────────────────────────────────────────────────────────

    /// Blocking claim: parks until an item is available on `stage` or
    /// `timeout` elapses.
    pub async fn take(
        &self,
        stage: &str,
        timeout: Duration,
    ) -> Result<(u64, Bytes), TupleError> {
        if self.serving_locally().is_some() {
            let me = self.agent.node_id().clone();
            let (id, term, payload) = self.serve_take(stage, timeout, &me).await?;
            self.claims.lock().record(id, &me, term);
            return Ok((id, payload));
        }
        let primary = self.resolve_primary_blocking().await?;
        let resp = self
            .agent
            .service()
            .rpc_call(
                primary.clone(),
                rpc::rpc_kind(&self.cfg.namespace, "take"),
                rpc::enc_take_req(stage, timeout),
                // The handler parks up to `timeout`; pad the RPC deadline so
                // the park, not the transport, decides.
                timeout + Duration::from_secs(5),
            )
            .await
            .map_err(rpc_err)?;
        let (id, term, payload) = rpc::dec_take_resp(&resp)?;
        self.claims.lock().record(id, &primary, term);
        Ok((id, payload))
    }

    /// [`take`](Self::take) through the take door (adopter-surface Y11): decided under `tuple.take` on
    /// `tuple:{ns}/{stage}`, this node the actor, when an exposure rule selects it — `causal` on the door's own decision
    /// record, and nowhere further (the tuple's WAL record carries no field for it). Untouched otherwise. A refusal is
    /// [`TupleError::Refused`], and nothing was taken.
    pub async fn take_in(
        &self,
        stage: &str,
        timeout: Duration,
        causal: &mycelium::causal::CausalFields,
    ) -> Result<(u64, Bytes), TupleError> {
        let resource = mycelium::door::space_resource("tuple", &self.cfg.namespace, stage);
        let pass = self
            .agent
            .exposure_door_as_node(mycelium::door::OP_TUPLE_TAKE, &resource, causal, "tuple/take")
            .await
            .map_err(TupleError::Refused)?;
        let taken = self.take(stage, timeout).await;
        pass.finish(take_outcome(&taken)).await;
        taken
    }

    /// Atomic pipeline advance: acks `id` AND puts `payload` on `next_stage`
    /// in one WAL record — no crash window between stages. Preferred over
    /// separate `put` + `ack` for every mid-pipeline transition.
    pub async fn complete(
        &self,
        id: u64,
        next_stage: &str,
        payload: Bytes,
    ) -> Result<u64, TupleError> {
        let done = Finish::Complete { stage: next_stage, key: None, payload };
        self.finish(id, done).await?.ok_or_else(|| TupleError::Rpc("a complete was answered without its new id".into()))
    }

    // ── M13 / WS-G: keyed-exact-match rendezvous (fan-in joins) ──────────────

    /// Put `payload` on `stage` under correlation `key` (WS-G / M13). Claimed only by a
    /// [`take_by_key`](Self::take_by_key) with the same key — the two-stream rendezvous ("an invoice
    /// AND its matching purchase order") that exact lane names can't express without one lane per key.
    /// Exact-match only (O(1) hash), never template matching. A key need not be unique: items put under
    /// one key queue in arrival order and are claimed oldest first (an expired item re-queued under its
    /// key goes to the back), and workers parked on one key are served in arrival order. That order is
    /// the serving primary's: a requeue is not logged, so after a restart or a failover a key's items
    /// are in id order.
    pub async fn put_keyed(&self, stage: &str, key: &str, payload: Bytes) -> Result<u64, TupleError> {
        if self.serving_locally().is_some() {
            return self.serve_put_keyed(stage, Arc::from(key), payload);
        }
        let primary = self.resolve_primary_blocking().await?;
        if self.pressure_fresh(&primary, stage) {
            return Err(TupleError::Backpressure { retry_after_ms: 500 });
        }
        let resp = self
            .agent
            .service()
            .rpc_call(
                primary,
                rpc::rpc_kind(&self.cfg.namespace, "put_keyed"),
                rpc::enc_put_keyed_req(stage, key, &payload),
                Duration::from_secs(10),
            )
            .await
            .map_err(rpc_err)?;
        rpc::dec_id_resp(&resp)
    }

    /// Blocking keyed claim (WS-G / M13): claims the oldest item on `stage` whose correlation key is
    /// `key`, or parks — behind any worker already parked on `key` — until one arrives or `timeout`
    /// elapses.
    pub async fn take_by_key(
        &self,
        stage: &str,
        key: &str,
        timeout: Duration,
    ) -> Result<(u64, Bytes), TupleError> {
        if self.serving_locally().is_some() {
            let me = self.agent.node_id().clone();
            let (id, term, payload) = self.serve_take_by_key(stage, key, timeout, &me).await?;
            self.claims.lock().record(id, &me, term);
            return Ok((id, payload));
        }
        let primary = self.resolve_primary_blocking().await?;
        let resp = self
            .agent
            .service()
            .rpc_call(
                primary.clone(),
                rpc::rpc_kind(&self.cfg.namespace, "take_by_key"),
                rpc::enc_take_by_key_req(stage, key, timeout),
                timeout + Duration::from_secs(5),
            )
            .await
            .map_err(rpc_err)?;
        let (id, term, payload) = rpc::dec_take_resp(&resp)?;
        self.claims.lock().record(id, &primary, term);
        Ok((id, payload))
    }

    /// [`take_by_key`](Self::take_by_key) through the keyed take door (Y11): decided under `tuple.take_by_key` on
    /// `tuple:{ns}/{stage}` when an exposure rule selects it, as [`take_in`](Self::take_in).
    pub async fn take_by_key_in(
        &self,
        stage: &str,
        key: &str,
        timeout: Duration,
        causal: &mycelium::causal::CausalFields,
    ) -> Result<(u64, Bytes), TupleError> {
        let resource = mycelium::door::space_resource("tuple", &self.cfg.namespace, stage);
        let pass = self
            .agent
            .exposure_door_as_node(mycelium::door::OP_TUPLE_TAKE_BY_KEY, &resource, causal, "tuple/take_by_key")
            .await
            .map_err(TupleError::Refused)?;
        let taken = self.take_by_key(stage, key, timeout).await;
        pass.finish(take_outcome(&taken)).await;
        taken
    }

    /// Atomic keyed pipeline advance (WS-G / M13): acks `id` AND puts `payload` on `next_stage` under
    /// correlation `key` in one record — the keyed analogue of [`complete`](Self::complete).
    pub async fn complete_keyed(
        &self,
        id: u64,
        next_stage: &str,
        key: &str,
        payload: Bytes,
    ) -> Result<u64, TupleError> {
        let done = Finish::Complete { stage: next_stage, key: Some(key), payload };
        self.finish(id, done).await?.ok_or_else(|| TupleError::Rpc("a complete was answered without its new id".into()))
    }

    /// Terminal ack: last stage of a pipeline or explicit abandonment.
    pub async fn ack(&self, id: u64) -> Result<(), TupleError> {
        self.finish(id, Finish::Ack).await.map(|_| ())
    }

    /// End a take: at the store that granted it, which honours it while it is giving way to another primary too.
    async fn finish(&self, id: u64, op: Finish<'_>) -> Result<Option<u64>, TupleError> {
        let taken = self.claims.lock().of(id);
        let ended = match taken {
            // Two stores granted this handle one number: neither take can be told from the other, so neither ends here
            // and both items are re-queued at their deadline.
            ClaimedAt::Ambiguous => Err(TupleError::NotFound),
            ClaimedAt::Node(node, term) => {
                let there = node == *self.agent.node_id() && !self.is_secondary()
                    || self.resolve_role("primary").contains(&node)
                    || self.resolve_role("draining").contains(&node);
                let node = if there { node } else { self.resolve_primary_blocking().await? };
                self.finish_at(node, id, term, &op).await
            }
            // Taken through another handle: the primary's, or one still held by a space giving way.
            ClaimedAt::Unknown => {
                let mut ended = match self.resolve_primary_blocking().await {
                    Ok(p) => self.finish_at(p, id, 0, &op).await,
                    Err(e) => Err(e),
                };
                if matches!(ended, Err(TupleError::NotFound | TupleError::NoProvider)) {
                    for node in self.resolve_role("draining") {
                        let there = self.finish_at(node, id, 0, &op).await;
                        if there.is_ok() {
                            ended = there;
                            break;
                        }
                    }
                }
                ended
            }
        };
        if matches!(ended, Ok(_) | Err(TupleError::NotFound)) {
            self.claims.lock().finished(id);
        }
        ended
    }

    async fn finish_at(&self, node: NodeId, id: u64, term: u64, op: &Finish<'_>) -> Result<Option<u64>, TupleError> {
        if node == *self.agent.node_id() {
            return match op {
                Finish::Ack => self.serve_ack(id, term).map(|()| None),
                Finish::Complete { stage, key: None, payload } => self.serve_complete(id, term, stage, payload.clone()).map(Some),
                Finish::Complete { stage, key: Some(k), payload } => {
                    self.serve_complete_keyed(id, term, stage, Arc::from(*k), payload.clone()).map(Some)
                }
            };
        }
        self.agent.connect_peer(node.clone());
        let ns = &self.cfg.namespace;
        let (kind, body) = match op {
            Finish::Ack => (rpc::rpc_kind(ns, "ack"), rpc::enc_ack_req(id, term)),
            Finish::Complete { stage, key: None, payload } => {
                (rpc::rpc_kind(ns, "complete"), rpc::enc_complete_req(id, term, stage, payload))
            }
            Finish::Complete { stage, key: Some(k), payload } => {
                (rpc::rpc_kind(ns, "complete_keyed"), rpc::enc_complete_keyed_req(id, term, stage, k, payload))
            }
        };
        let resp = self.agent.service().rpc_call(node, kind, body, Duration::from_secs(10)).await.map_err(rpc_err)?;
        match op {
            Finish::Ack => rpc::dec_unit_resp(&resp).map(|()| None),
            Finish::Complete { .. } => rpc::dec_id_resp(&resp).map(Some),
        }
    }

    // ── Inspection ───────────────────────────────────────────────────────────

    /// Depth snapshot for one stage (`Some`) or all stages (`None`), served
    /// by the current primary.
    /// Admission counters for one stage or all — **`Some` only at the primary**, which owns the
    /// queue and its deficit (§3 of the adaptive-stability record); a secondary answers `None`,
    /// which means *ask the primary*, not *nothing was refused*. Not carried over the depth RPC,
    /// whose encoding is fixed; the metrics writer publishes `rejected_total` per stage beside
    /// the other counters.
    pub fn admission(&self, stage: Option<&str>) -> Option<Vec<StageAdmission>> {
        self.serving_locally().map(|store| store.admission(stage))
    }

    pub async fn depth(
        &self,
        stage: Option<&str>,
    ) -> Result<Vec<TupleDepth>, TupleError> {
        if let Some(store) = self.serving_locally() {
            let resp = Bytes::from(rpc::enc_depth_resp_from_store(&store, stage));
            return rpc::dec_depth_resp(&resp);
        }
        // Deliberately NON-blocking resolve (unlike every pipeline op): `depth` is the
        // discovery probe monitors poll — an instant `NoProvider` here *is* the signal.
        let primary = self.resolve_primary()?;
        let resp = self
            .agent
            .service()
            .rpc_call(
                primary,
                rpc::rpc_kind(&self.cfg.namespace, "depth"),
                rpc::enc_depth_req(stage),
                Duration::from_secs(10),
            )
            .await
            .map_err(rpc_err)?;
        rpc::dec_depth_resp(&resp)
    }

    /// Depth of THIS node's local store (mirror or primary), bypassing RPC.
    /// `None` when this node holds no store. Intended for monitoring and
    /// tests; application code should use [`depth`](Self::depth).
    pub fn local_depth(&self, stage: Option<&str>) -> Option<Vec<TupleDepth>> {
        let store = self.store()?;
        let resp = Bytes::from(rpc::enc_depth_resp_from_store(&store, stage));
        rpc::dec_depth_resp(&resp).ok()
    }

    /// True when this node is currently serving the store.
    pub fn is_primary(&self) -> bool {
        self.gate.phase() == Phase::Serving
    }

    /// True when this node is mirroring the primary.
    pub fn is_secondary(&self) -> bool {
        self.gate.phase() == Phase::Mirroring
    }

    /// True while this node, a primary until now, is handing its items to
    /// another primary of the namespace: it takes no put and no take, and still
    /// answers for the items workers took from it.
    pub fn is_handing_over(&self) -> bool {
        self.gate.phase() == Phase::Draining
    }

    /// Stops background tasks and retracts every advertisement. The WAL is
    /// fsynced before tasks stop.
    pub async fn shutdown(&self) {
        self.shutting_down.store(true, Ordering::SeqCst);
        *self.primary_reg.lock() = None; // tombstone the capability ads
        *self.role_reg.lock() = None;
        let tasks: Vec<_> = std::mem::take(&mut *self.tasks.lock());
        for t in &tasks {
            t.abort();
        }
        self.gate.set(Phase::Idle);
        if let Some(store) = self.store() {
            let _ = tokio::task::spawn_blocking(move || store.checkpoint_if_due(true)).await;
        }
    }
}

/// How a take ends.
enum Finish<'a> {
    Ack,
    Complete { stage: &'a str, key: Option<&'a str>, payload: Bytes },
}

/// Ticks (each `cap_refresh`) before a hand-over that was given up is tried again; doubled each time, to the maximum.
const RETRY_TICKS: u32 = 10;
const RETRY_TICKS_MAX: u32 = 160;
/// Failed rounds in a row after which a space stops waiting for a winner that is advertised and does not answer.
const GIVE_UP_ROUNDS: u32 = 10;
/// Rounds one attempt to join a primary may take before it starts again on the next tick.
const JOIN_ROUNDS: u32 = 100;
/// Ticks after its first drain at which a mirror asks the primary after every item it holds.
const VERIFY_TICKS: [u32; 2] = [3, 10];

/// The WAL's periodic sync and its compaction, off the hot path, on every node that holds a WAL. A
/// failing repair backs off inside the WAL; a failing sync does not skip the repair.
fn spawn_wal_maintenance(store: Arc<TupleStore>) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(Duration::from_millis(200));
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let mut n: u32 = 0;
        loop {
            tick.tick().await;
            n = n.wrapping_add(1);
            // Force a sync every ~1 s even below the ops threshold.
            let force = n.is_multiple_of(5);
            let s = Arc::clone(&store);
            let r = tokio::task::spawn_blocking(move || s.maintenance_tick(force)).await;
            if let Ok(Err(e)) = r {
                tracing::error!(error = %e, "tuple-space: wal maintenance failed");
            }
        }
    })
}

fn rpc_err(e: RpcError) -> TupleError {
    match e {
        RpcError::Timeout => TupleError::Timeout,
        other => TupleError::Rpc(other.to_string()),
    }
}

#[cfg(test)]
mod wal_role_tests {
    use super::*;
    use mycelium::{GossipConfig, NodeId};
    use std::sync::atomic::Ordering;

    async fn agent() -> Arc<GossipAgent> {
        let port = mycelium::test_util::alloc_port();
        let mut cfg = GossipConfig::default();
        cfg.bind_port = port;
        let agent = Arc::new(GossipAgent::new(NodeId::new("127.0.0.1", port).unwrap(), cfg));
        agent.start().await.unwrap();
        agent
    }

    fn temp_wal(name: &str) -> PathBuf {
        let p = std::env::temp_dir().join(format!("mts-role-{}-{name}.log", std::process::id()));
        let _ = std::fs::remove_file(&p);
        p
    }

    /// #597 review, finding 1 (a regression the PR introduced): a secondary's WAL poisoned by one
    /// failed append was never repaired — only the primary ran compaction — and `apply_records` had
    /// already marked each refused id seen, so neither live replication nor backfill re-applied it:
    /// failover lost every item after the error. The mirror must repair, and a re-delivery of the
    /// refused records must land, in memory and in the log.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_poisoned_mirror_repairs_and_keeps_every_later_record() {
        let path = temp_wal("poisoned-mirror");
        let ts = TupleSpace::new(
            agent().await,
            TupleConfig {
                namespace: Arc::from("poisoned-mirror"),
                role: TupleRole::Secondary,
                persist: true,
                wal_path: path.clone(),
                cap_refresh: Duration::from_millis(300),
                ..Default::default()
            },
        )
        .await
        .unwrap();
        let store = ts.store().unwrap();
        let recs: Vec<Record> = (0..4u64)
            .map(|id| Record::Put { id, stage: Arc::from("s"), payload: Bytes::from(vec![id as u8; 64]), key: None })
            .collect();
        store.inject_append_fault();
        ts.apply_records(&recs);
        for _ in 0..50 {
            if !store.wal_poisoned() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        // The backfill's re-delivery: the same records, as `wal_replay` or a re-sent replicate would.
        ts.apply_records(&recs);
        assert_eq!(store.depth(Some("s")).first().map_or(0, |d| d.depth), 4, "every record is in the mirror");
        let mut logged: Vec<u64> = store::read_wal(&path)
            .into_iter()
            .filter_map(|r| match r { Record::Put { id, .. } => Some(id), _ => None })
            .collect();
        logged.sort_unstable();
        logged.dedup();
        assert_eq!(logged, vec![0, 1, 2, 3], "and in its log, for the failover after a crash");
        ts.shutdown().await;
        let _ = std::fs::remove_file(&path);
    }

    /// #597 review, finding 2: in Auto mode an elected node whose WAL refuses to open logged nothing
    /// useful and kept advertising its candidacy, so the ring elected it again and never got a primary.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn an_auto_node_whose_wal_refuses_withdraws_its_candidacy() {
        let path = temp_wal("auto-refused");
        let mut bytes = b"MTSWAL".to_vec();
        bytes.extend_from_slice(&2u16.to_le_bytes());
        bytes.push(99);
        bytes.extend_from_slice(&4u32.to_le_bytes());
        bytes.extend_from_slice(&[1, 2, 3, 4, 5, 6]);
        std::fs::write(&path, &bytes).unwrap();
        let ts = TupleSpace::new(
            agent().await,
            TupleConfig {
                namespace: Arc::from("auto-refused"),
                role: TupleRole::Auto,
                persist: true,
                wal_path: path.clone(),
                cap_refresh: Duration::from_millis(300),
                ..Default::default()
            },
        )
        .await
        .unwrap();
        for _ in 0..50 {
            if ts.role_reg.lock().is_some() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(ts.role_reg.lock().is_some(), "the node advertises its candidacy first");
        let mut withdrawn = false;
        for _ in 0..60 {
            if ts.role_reg.lock().is_none() {
                withdrawn = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        assert!(withdrawn, "the candidacy is withdrawn when the store refuses");
        assert!(!ts.is_primary() && !ts.is_secondary());
        ts.shutdown().await;
        let _ = std::fs::remove_file(&path);
    }

    fn mirror_cfg(ns: &str, persist: bool, path: PathBuf) -> TupleConfig {
        TupleConfig {
            namespace: Arc::from(ns),
            role: TupleRole::Secondary,
            persist,
            wal_path: path,
            cap_refresh: Duration::from_millis(300),
            ..Default::default()
        }
    }

    /// #597 re-review, finding 1: a re-drain restarts from offset 0, and an applied `Ack` forgot its
    /// id — so when the primary compacted between drain chunks (the item's `Ack` compacted away, its
    /// `Put` already re-delivered from the old log), the item came back live in the mirror and was
    /// served again after promotion.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_redrain_never_resurrects_an_acked_item() {
        let ppath = temp_wal("redrain-primary");
        let primary = store::TupleStore::persistent(&ppath, 1, 500).unwrap();
        let ts = TupleSpace::new(agent().await, mirror_cfg("redrain", false, temp_wal("unused"))).await.unwrap();
        let x = primary.put("s", Bytes::from("x")).unwrap();
        let y = primary.put("s", Bytes::from("y")).unwrap();
        let chunk = |epoch, from, n| primary.wal_read_chunk(epoch, from, n, 1 << 20).unwrap().unwrap();
        // Live replication: both puts, then X taken and acked on the primary.
        ts.apply_records(&store::decode_records(&chunk(0, 0, 2).raw));
        let (taken, _) = primary.take("s", Duration::from_millis(50)).await.unwrap();
        assert_eq!(taken, x);
        primary.ack(x).unwrap();
        ts.apply_records(&[Record::Ack { id: x }]);
        // A re-drain from 0: the first chunk re-delivers X's Put ...
        let first = chunk(0, 0, 1);
        ts.apply_records(&store::decode_records(&first.raw));
        // ... then the primary compacts, so the drain restarts on a log with neither X's Put nor Ack.
        primary.compact_now().unwrap();
        let stale = chunk(0, first.next_offset, 10);
        assert_ne!(stale.epoch, 0, "the drain sees the new epoch and restarts");
        ts.apply_records(&store::decode_records(&chunk(stale.epoch, 0, 10).raw));
        let mirror = ts.store().unwrap();
        let mut held = Vec::new();
        while let Ok((id, _)) = mirror.take("s", Duration::from_millis(20)).await {
            held.push(id);
        }
        assert_eq!(held, vec![y], "the acked item stays acked in the mirror");
        ts.shutdown().await;
        let _ = std::fs::remove_file(&ppath);
    }

    /// #597 re-review, finding 2: while the mirror's WAL refused appends, every tick re-drained the
    /// primary's whole log, every put failed, and the gap was set again. No drain while it refuses.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn no_redrain_while_the_mirror_wal_refuses() {
        let path = temp_wal("no-drain-poisoned");
        let ts = TupleSpace::new(agent().await, mirror_cfg("no-drain", true, path.clone())).await.unwrap();
        let store = ts.store().unwrap();
        store.set_compact_fault(true);
        store.inject_append_fault();
        assert!(store.put_with_id("s", 0, Bytes::from("x"), None).is_err());
        ts.mirror_gap.store(true, Ordering::Release);
        assert!(!ts.should_redrain(), "no drain while the WAL refuses appends");
        assert!(ts.mirror_gap.load(Ordering::Acquire), "the gap waits for the repair");
        store.set_compact_fault(false);
        ts.shutdown().await;
        let _ = std::fs::remove_file(&path);
    }

    /// #597 re-review, finding 3: a promotion while a gap is pending replayed from the heartbeat
    /// cursor — the old primary's head — which cannot cover the refused records before it.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_promotion_with_a_pending_gap_replays_from_the_start() {
        let ts = TupleSpace::new(agent().await, mirror_cfg("gap-promotion", false, temp_wal("unused2"))).await.unwrap();
        *ts.replay_cursor.lock() = (3, 999);
        assert_eq!(ts.promotion_replay_cursor(), (3, 999));
        ts.mirror_gap.store(true, Ordering::Release);
        assert_eq!(ts.promotion_replay_cursor(), (0, 0), "a gap replays the old primary's whole log");
        ts.shutdown().await;
    }

    /// #597 re-review, finding 6: `init_store` racing `shutdown` started a maintenance task after the
    /// tasks were taken, which nothing aborted — it held the store, and so the WAL's ownership lock.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_store_opened_after_shutdown_does_not_pin_the_wal() {
        let path = temp_wal("init-after-shutdown");
        let mut cfg = mirror_cfg("late-init", true, path.clone());
        cfg.role = TupleRole::Client;
        let ts = TupleSpace::new(agent().await, cfg).await.unwrap();
        ts.shutdown().await;
        ts.init_store().unwrap();
        drop(ts);
        let mut reopened = false;
        for _ in 0..30 {
            if store::TupleStore::persistent(&path, 1, 500).is_ok() {
                reopened = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert!(reopened, "the WAL's lock is released once the space is gone");
        let _ = std::fs::remove_file(&path);
    }

    /// #597 re-review, finding 7: the backfill loop re-drains on `mirror_gap` — a primary and a mirror,
    /// one injected append failure on the mirror, and the refused record arriving by the re-drain.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn the_backfill_redrains_a_refused_record() {
        let a = agent().await;
        let port = mycelium::test_util::alloc_port();
        let mut cfg = GossipConfig::default();
        cfg.bind_port = port;
        cfg.bootstrap_peers = vec![a.node_id().clone()];
        let b = Arc::new(GossipAgent::new(NodeId::new("127.0.0.1", port).unwrap(), cfg));
        b.start().await.unwrap();
        let path = temp_wal("redrain-loop");
        let mut pcfg = mirror_cfg("redrain-loop", false, temp_wal("unused3"));
        pcfg.role = TupleRole::Primary;
        let primary = TupleSpace::new(a, pcfg).await.unwrap();
        let mirror = TupleSpace::new(b, mirror_cfg("redrain-loop", true, path.clone())).await.unwrap();
        let mstore = mirror.store().unwrap();
        // The initial backfill drains (an empty log) before the failure is injected.
        tokio::time::sleep(Duration::from_secs(3)).await;
        mstore.inject_append_fault();
        let id = primary.put("s", Bytes::from("refused-then-redrained")).await.unwrap();
        let mut arrived = false;
        for _ in 0..100 {
            if mstore.depth(Some("s")).first().is_some_and(|d| d.depth == 1) {
                arrived = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        assert!(arrived, "item {id} reached the mirror by the re-drain");
        mirror.shutdown().await;
        primary.shutdown().await;
        let _ = std::fs::remove_file(&path);
    }

    /// ER3 (R4-01), the mirror's form: a surviving mirror remembers ids as acked or live, and
    /// `MirrorIndex::admit` refuses both. A transient primary restarted in the same namespace
    /// reissued ids from 0, so the mirror silently refused its new items — and kept the old payload
    /// under a reused live id, to serve after a promotion. With a fresh id base the new items land.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_restarted_transient_primary_is_not_refused_by_a_mirror_that_saw_its_old_ids_acked() {
        let mirror = TupleSpace::new(
            agent().await,
            TupleConfig {
                namespace: Arc::from("restarted-primary"),
                role: TupleRole::Secondary,
                persist: false,
                cap_refresh: Duration::from_millis(300),
                ..Default::default()
            },
        )
        .await
        .unwrap();
        let put = |id: u64, payload: &'static str| Record::Put { id, stage: Arc::from("s"), payload: Bytes::from(payload), key: None };
        // The primary's first life: one item acked, one still in flight when it stops.
        let old = TupleStore::transient(500);
        let acked = old.put("s", Bytes::from("old acked")).unwrap();
        let live = old.put("s", Bytes::from("old live")).unwrap();
        mirror.apply_records(&[put(acked, "old acked"), put(live, "old live"), Record::Ack { id: acked }]);
        drop(old);
        // Its second life, from a fresh transient store: two new items.
        let new = TupleStore::transient(500);
        let a = new.put("s", Bytes::from("new a")).unwrap();
        let b = new.put("s", Bytes::from("new b")).unwrap();
        mirror.apply_records(&[put(a, "new a"), put(b, "new b")]);
        let store = mirror.store().unwrap();
        assert_eq!(
            store.depth(Some("s")).first().map_or(0, |d| d.depth),
            3,
            "the old live item and both new items are mirrored (ids {acked}, {live} then {a}, {b})"
        );
        mirror.shutdown().await;
    }

    /// ER3 (R4-01), the in-flight key's form: `tuple/inflight/{ns}/{id}` is keyed on the id, so a
    /// restarted transient primary that reissued an id cleared its previous life's key on the new
    /// item's ack. The stale key must stay, for the sweep to judge by its own deadline.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_stale_inflight_key_of_a_previous_life_is_not_cleared_by_a_new_items_ack() {
        let agent = agent().await;
        let cfg = || TupleConfig {
            namespace: Arc::from("inflight-life"),
            role: TupleRole::Primary,
            persist: false,
            cap_refresh: Duration::from_millis(300),
            ..Default::default()
        };
        let first = TupleSpace::new(Arc::clone(&agent), cfg()).await.unwrap();
        first.put("s", Bytes::from("old")).await.unwrap();
        let (old_id, _) = first.take("s", Duration::from_secs(2)).await.unwrap();
        first.shutdown().await;
        let stale = format!("tuple/inflight/inflight-life/{old_id}");
        assert!(agent.kv().get(&stale).is_some(), "the previous life left its in-flight key");
        let second = TupleSpace::new(Arc::clone(&agent), cfg()).await.unwrap();
        second.put("s", Bytes::from("new")).await.unwrap();
        let (new_id, _) = second.take("s", Duration::from_secs(2)).await.unwrap();
        second.ack(new_id).await.unwrap();
        assert!(agent.kv().get(&stale).is_some(), "the new item ({new_id}) cleared the old one's key ({old_id})");
        second.shutdown().await;
    }


    /// ER6-T, the fence half: a mirror's id fence followed only `Put`s. A primary that issued X, Y, Z,
    /// acked Y and Z and compacted serves `[Put X, Ack Z]`; a mirror whose store is older than the
    /// primary's (ER3 masks this only when the mirror's is the younger) fenced at X + 1 and, promoted,
    /// reissued Y. Every record id fences now.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_mirror_fences_past_every_id_a_compacted_primary_names() {
        // The mirror first: its fresh base is below the primary's.
        let ts = TupleSpace::new(agent().await, mirror_cfg("fence-wal", false, temp_wal("unused-fence"))).await.unwrap();
        let ppath = temp_wal("fence-wal-primary");
        let primary = store::TupleStore::persistent(&ppath, 1, 500).unwrap();
        let x = primary.put("s", Bytes::from("x")).unwrap();
        let y = primary.put("s", Bytes::from("y")).unwrap();
        let z = primary.put("s", Bytes::from("z")).unwrap();
        for want in [x, y, z] {
            let (got, _) = primary.take("s", Duration::from_millis(50)).await.unwrap();
            assert_eq!(got, want);
        }
        primary.ack(y).unwrap();
        primary.ack(z).unwrap();
        primary.compact_now().unwrap();
        let chunk = primary.wal_read_chunk(primary.wal_position().0, 0, 100, 1 << 20).unwrap().unwrap();
        ts.apply_records(&store::decode_records(&chunk.raw));
        let next = ts.store().unwrap().put("s", Bytes::from("new")).unwrap();
        assert!(next > z, "the mirror issued {next}, at or below {z}, an id the primary acked (x = {x}, y = {y})");
        ts.shutdown().await;
        drop(primary);
        let _ = std::fs::remove_file(&ppath);
    }

    /// ER6-T, the fence half, a transient primary: its state chunk is live `Put`s only, so a mirror
    /// fenced past the highest *live* id. The chunk now ends with a lone `Take` naming the primary's
    /// last issued id — a record every mirror decodes, and one that changes no liveness in `apply_records`.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_mirror_fences_past_a_transient_primarys_last_issued_id() {
        let ts = TupleSpace::new(agent().await, mirror_cfg("fence-state", false, temp_wal("unused-fence2"))).await.unwrap();
        let primary = store::TupleStore::transient(500);
        let x = primary.put("s", Bytes::from("x")).unwrap();
        let y = primary.put("s", Bytes::from("y")).unwrap();
        let z = primary.put("s", Bytes::from("z")).unwrap();
        for want in [x, y, z] {
            let (got, _) = primary.take("s", Duration::from_millis(50)).await.unwrap();
            assert_eq!(got, want);
        }
        primary.ack(y).unwrap();
        primary.ack(z).unwrap();
        let (raw, _, done) = primary.state_chunk(0, usize::MAX, usize::MAX);
        assert!(done);
        ts.apply_records(&store::decode_records(&raw));
        let mirror = ts.store().unwrap();
        let next = mirror.put("s", Bytes::from("new")).unwrap();
        assert!(next > z, "the mirror issued {next}, at or below {z}, an id the primary acked");
        // The fence record changes no liveness: the in-flight X is still mirrored, once.
        let mut held = Vec::new();
        while let Ok((id, _)) = mirror.take("s", Duration::from_millis(20)).await {
            held.push(id);
        }
        assert_eq!(held, vec![x, next]);
        ts.shutdown().await;
    }

    // ── Issue #1176: two primaries with one history ──────────────────────────

    fn queue_of(ts: &TupleSpace, stage: &str) -> u32 {
        ts.local_depth(Some(stage)).unwrap_or_default().iter().map(|d| d.depth).sum()
    }

    fn dump(ts: &TupleSpace) -> String {
        format!("{} {:?} following {:?} holds {:?} {:?}", ts.agent.node_id(), ts.gate.phase(), ts.following.lock(), ts.local_depth(None), ts.rivals())
    }

    async fn settled(a: &Arc<TupleSpace>, b: &Arc<TupleSpace>, what: &str, cond: impl Fn() -> bool) {
        for _ in 0..300 {
            if cond() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("{what}: not within 15 s\n{}\n{}", dump(a), dump(b));
    }

    /// A partition, again and again: the mirror promotes while its primary lives, both advance and finish items they
    /// share, both take new ones, then they meet. What either finished stays finished — the winner compacts its log in
    /// between, so only its memory can say so — what neither did is there once, and only what the winner lacks is sent.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_partition_that_heals_again_and_again_loses_and_revives_nothing() {
        let a = agent().await;
        let port = mycelium::test_util::alloc_port();
        let mut cfg = GossipConfig::default();
        cfg.bind_port = port;
        cfg.bootstrap_peers = vec![a.node_id().clone()];
        let b = Arc::new(GossipAgent::new(NodeId::new("127.0.0.1", port).unwrap(), cfg));
        b.start().await.unwrap();
        let path = temp_wal("heals");
        let mut pcfg = mirror_cfg("heals", true, path.clone());
        pcfg.role = TupleRole::Primary; // configured: it stands every time, whoever the rule names
        let a = TupleSpace::new(a, pcfg).await.unwrap();
        let b = TupleSpace::new(b, mirror_cfg("heals", false, temp_wal("unused-heals"))).await.unwrap();
        for round in 0..3u32 {
            for lane in ["by-a", "by-b", "kept"] {
                a.serve_put(lane, Bytes::from(format!("{lane}{round}"))).unwrap();
            }
            settled(&a, &b, "the mirror holds what the primary holds", || {
                b.following.lock().is_some() && ["by-a", "by-b", "kept", "next", "new"].iter().all(|l| queue_of(&a, l) == queue_of(&b, l))
            })
            .await;
            a.blind.store(true, Ordering::SeqCst);
            b.blind.store(true, Ordering::SeqCst);
            assert!(b.become_primary(), "{}", dump(&b));
            for (ts, lane) in [(&a, "by-a"), (&b, "by-b")] {
                let me = ts.agent.node_id().clone();
                let (id, term, p) = ts.serve_take(lane, Duration::from_secs(1), &me).await.unwrap();
                ts.serve_complete(id, term, "next", p).unwrap();
                ts.serve_put("new", Bytes::from("new")).unwrap();
            }
            a.store().unwrap().compact_now().unwrap();
            let taken = a.rivals().taken_over;
            a.blind.store(false, Ordering::SeqCst);
            b.blind.store(false, Ordering::SeqCst);
            let n = round + 1;
            settled(&a, &b, "one primary, every item in one stage", || {
                a.is_primary() && b.is_secondary()
                    && [&a, &b].iter().all(|ts| {
                        [("by-a", 0), ("by-b", 0), ("kept", n), ("next", 2 * n), ("new", 2 * n)].iter().all(|(l, want)| queue_of(ts, l) == *want)
                    })
            })
            .await;
            assert_eq!(a.rivals().taken_over - taken, 2, "the item B advanced and the one put to it: {}", dump(&a));
        }
        a.shutdown().await;
        b.shutdown().await;
        let _ = std::fs::remove_file(&path);
    }

    /// A mirror restarted from its log is replicated its primary's log from the start: each item is there once. Before,
    /// every one that the mirror's own log had restored was queued a second time.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_restarted_mirror_does_not_queue_its_items_twice() {
        let path = temp_wal("restarted-mirror");
        let records = [("a", 5u64), ("b", 6)].map(|(p, id)| Record::Put { id, stage: Arc::from("s"), payload: Bytes::from(p), key: None });
        for life in ["first", "second"] {
            let ts = TupleSpace::new(agent().await, mirror_cfg("restarted-mirror", true, path.clone())).await.unwrap();
            ts.apply_records(&records);
            assert_eq!(queue_of(&ts, "s"), 2, "the {life} life");
            assert!(ts.enter_to_apply(ts.agent.node_id()).is_none(), "it follows nobody yet");
            ts.shutdown().await;
            ts.agent.shutdown().await;
        }
        let _ = std::fs::remove_file(&path);
    }

    /// A take's end names the term it was granted under, so another store's number finishes nothing here; and a space
    /// giving way refuses by name while it still answers for what workers hold.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_space_giving_way_refuses_by_name_and_finishes_its_own() {
        let mut cfg = mirror_cfg("refuses", false, temp_wal("unused-refuses"));
        cfg.role = TupleRole::Primary;
        let ts = TupleSpace::new(agent().await, cfg).await.unwrap();
        let me = ts.agent.node_id().clone();
        ts.serve_put("s", Bytes::from("x")).unwrap();
        let (id, term, _) = ts.serve_take("s", Duration::from_secs(1), &me).await.unwrap();
        assert!(matches!(ts.serve_ack(id, term ^ 1), Err(TupleError::NotFound)));
        ts.blind.store(true, Ordering::SeqCst);
        assert!(ts.gate.shift(Phase::Serving, Phase::Draining));
        assert!(matches!(ts.serve_put("s", Bytes::new()), Err(TupleError::NotServing)));
        assert!(matches!(ts.serve_take("s", Duration::from_secs(1), &me).await, Err(TupleError::NotServing)));
        ts.serve_complete(id, term, "t", Bytes::from("x")).unwrap();
        assert_eq!(queue_of(&ts, "t"), 1);
        ts.shutdown().await;
    }
}
