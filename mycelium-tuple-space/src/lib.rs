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
//! let mut cfg = TupleConfig::default();
//! cfg.namespace = Arc::from("pipeline");
//! cfg.role = TupleRole::Primary;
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
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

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
    /// Serve the store immediately.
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

/// A tuple space's settings: its namespace, this node's role in it, and its bounds.
///
/// `#[non_exhaustive]` since 3.0.0, so a setting added later breaks no caller: outside this crate, start from
/// `TupleConfig::default()` and assign what differs (`docs/guide/deprecations.md` §266).
#[derive(Debug, Clone)]
#[non_exhaustive]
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
    is_primary: AtomicBool,
    is_secondary: AtomicBool,
    /// [`rivals`](Self::rivals), as the primary's watch last saw them.
    rivals_now: AtomicU64,
    rivals_detected: AtomicU64,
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
    /// Mirror bookkeeping: item id → stage for dedupe and ack routing, plus a bounded memory of the
    /// ids this mirror saw acked, so a re-drain never re-applies one (#597 re-review).
    mirror_stages: parking_lot::Mutex<MirrorIndex>,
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
            is_primary: AtomicBool::new(false),
            is_secondary: AtomicBool::new(false),
            rivals_now: AtomicU64::new(0),
            rivals_detected: AtomicU64::new(0),
            primary_reg: parking_lot::Mutex::new(None),
            role_reg: parking_lot::Mutex::new(None),
            replay_cursor: parking_lot::Mutex::new((0, 0)),
            last_heartbeat_sender: parking_lot::Mutex::new(None),
            mirror_stages: parking_lot::Mutex::new(MirrorIndex::default()),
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
        ts.clear_rival_counters(); // an earlier life's: this one has seen none
        ts.register_door_kinds();
        Ok(ts)
    }

    /// Take this node's published counters of other primaries off the overview.
    fn clear_rival_counters(&self) {
        self.rivals_now.store(0, Ordering::Relaxed);
        for counter in ["now", "detected"] {
            let _ = self.agent.kv().delete(format!("sys/tuple/{}/{}/rivals/{counter}", self.agent.node_id(), self.cfg.namespace));
        }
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

    /// A mirrored record's WAL append was refused: forget it was seen, so a re-delivery applies it,
    /// and ask the backfill to drain the primary again.
    fn note_mirror_gap(&self, id: u64, e: &TupleError) {
        tracing::error!(id, error = %e, "tuple-space: mirror record refused; it is re-fetched once the WAL is repaired");
        self.mirror_stages.lock().forget(id);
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

    /// Other primaries of this namespace that this node, a primary, resolves: how many now, and how often it began to
    /// (issue #1176). Two primaries do not become one by themselves.
    pub fn rivals(&self) -> mycelium::election::RivalStats {
        mycelium::election::RivalStats {
            rivals: self.rivals_now.load(Ordering::Relaxed),
            detected: self.rivals_detected.load(Ordering::Relaxed),
        }
    }

    /// A primary goes on looking for another of its namespace, and says so (issue #1176). It changes nothing: neither
    /// gives way, so an operator has to act.
    async fn watch_rivals(self: Arc<Self>) {
        let mut watch = mycelium::election::RivalWatch::default();
        // How often each other primary's advertisement was written since it was first resolved.
        let mut writes: Vec<(NodeId, tokio::sync::watch::Receiver<u64>)> = Vec::new();
        let mut tick = tokio::time::interval(self.cfg.cap_refresh);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tick.tick().await;
            let mut others = self.resolve_role("primary");
            others.retain(|n| n != self.agent.node_id());
            writes.retain(|(n, _)| others.contains(n));
            for n in &others {
                if !writes.iter().any(|(w, _)| w == n) {
                    let ad = format!("cap/{n}/tuple/{}.primary", self.cfg.namespace);
                    writes.push((n.clone(), self.agent.kv().subscribe_prefix(ad)));
                }
            }
            let new = watch.look(writes.iter().map(|(n, w)| (n.clone(), *w.borrow())).collect());
            let seen = watch.stats();
            self.rivals_now.store(seen.rivals, Ordering::Relaxed);
            self.rivals_detected.store(seen.detected, Ordering::Relaxed);
            if !new.is_empty() {
                let new: Vec<String> = new.iter().map(NodeId::to_string).collect();
                others.push(self.agent.node_id().clone());
                let keep = mycelium::election::first_by_text(others).map(|n| n.to_string());
                tracing::error!(
                    ns = %self.cfg.namespace,
                    this = %self.agent.node_id(),
                    others = ?new,
                    keep,
                    "tuple-space: another primary serves this namespace, each with work the other does not hold, and they do \
                     not become one. Keep the node named here, and move the work of the other to it before you restart \
                     that one: docs/operations/companions.md, 'Two primaries of one namespace'"
                );
            }
        }
    }

    /// This space's namespace.
    pub fn namespace(&self) -> &Arc<str> {
        &self.cfg.namespace
    }

    pub(crate) fn agent(&self) -> &Arc<GossipAgent> {
        &self.agent
    }

    fn store_expect(&self) -> Arc<TupleStore> {
        self.store().expect("serving role requires a store")
    }

    // ── Role assumption ──────────────────────────────────────────────────────

    /// Registers handlers, advertises `tuple`/`{ns}.primary`, and spawns the
    /// re-queue, checkpoint, and replication-heartbeat tasks.
    fn become_primary(self: &Arc<Self>) {
        let store = self.store_expect();
        // A mirror, or a space reopened from a log another node may hold a copy of, goes on from a fence it can share.
        if (self.is_secondary() || store.reopened())
            && let Err(e) = store.leave_the_old_primarys_ids()
        {
            tracing::error!(ns = %self.cfg.namespace, error = %e, "tuple-space: the new primary's id fence was set but not logged");
        }
        let ns = &self.cfg.namespace;
        let mut tasks = rpc::spawn_primary_handlers(self);

        let reg = self.agent.capabilities().advertise_capability(
            Capability::new("tuple", format!("{ns}.primary")),
            self.cfg.cap_refresh,
        );
        *self.primary_reg.lock() = Some(reg);
        *self.role_reg.lock() = None; // retract candidate/secondary ad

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

        tasks.push(tokio::spawn(Arc::clone(self).watch_rivals()));

        self.tasks.lock().extend(tasks);
        self.is_secondary.store(false, Ordering::Release);
        self.is_primary.store(true, Ordering::Release);
        tracing::info!(ns = %self.cfg.namespace, "tuple-space: serving as primary");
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
                let role: &str = if me.is_primary() { "primary" } else { "secondary" };
                let kv = me.agent.kv();
                let _ = kv.set(format!("{base}/role"), Bytes::from(role.to_string()));
                let _ = kv.set(
                    format!("{base}/wal_bytes"),
                    Bytes::from(store.wal_bytes().to_string()),
                );
                // Once there was something to say: a namespace that never had a second primary writes neither.
                let seen = me.rivals();
                if seen.detected > 0 {
                    let _ = kv.set(format!("{base}/rivals/now"), Bytes::from(seen.rivals.to_string()));
                    let _ = kv.set(format!("{base}/rivals/detected"), Bytes::from(seen.detected.to_string()));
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
        let ns = &self.cfg.namespace;
        let mut tasks = rpc::spawn_mirror_handlers(self);

        let reg = self.agent.capabilities().advertise_capability(
            Capability::new("tuple", format!("{ns}.secondary")),
            self.cfg.cap_refresh,
        );
        *self.role_reg.lock() = Some(reg);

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
                    let p = &sig.payload;
                    if p.len() >= 16 {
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
                let me_id = me.agent.node_id().clone();
                let mut tick = tokio::time::interval(interval);
                tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
                loop {
                    tick.tick().await;
                    if me.is_primary() {
                        return; // promoted while waiting — the replay path owns catch-up now
                    }
                    let Some(primary) =
                        me.resolve_role("primary").into_iter().find(|p| *p != me_id)
                    else {
                        continue;
                    };
                    if me.drive_wal_replay(primary, 0, 0).await {
                        tracing::info!(
                            ns = %me.cfg.namespace,
                            "tuple-space: join-time wal backfill drained"
                        );
                        // Drained once. Stay, to drain again whenever a mirrored record was refused
                        // (`mirror_gap`), so it is re-delivered after the WAL repairs.
                        loop {
                            tick.tick().await;
                            if me.is_primary() {
                                return;
                            }
                            if me.should_redrain() {
                                break;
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
                    if !me.resolve_role("primary").is_empty() {
                        seen_primary = true;
                        continue;
                    }
                    if seen_primary {
                        // Was there, now gone — confirm one interval later.
                        tokio::time::sleep(interval).await;
                        if !me.resolve_role("primary").is_empty() {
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
                    me.become_primary();
                    return;
                }
            }));
        }

        if let Some(t) = self.spawn_metrics_writer() {
            tasks.push(t);
        }

        self.tasks.lock().extend(tasks);
        self.is_secondary.store(true, Ordering::Release);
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

    /// `TupleRole::Auto`: advertise as candidate, let candidates settle,
    /// then self-assign. The plan's bare resolve-then-promote races when two
    /// candidates start together; the ring's negotiated election rule breaks the tie
    /// deterministically — still no coordinator, every node reaches the same
    /// conclusion from its own view of the ring.
    async fn run_election(self: Arc<Self>) {
        let ns = &self.cfg.namespace;
        // Which election rules this build can compute, so the ring negotiates rather than
        // flag-days (`mycelium::election`).
        let (attr, value) = mycelium::election::rule_attribute();
        let own = Capability::new("tuple", format!("{ns}.candidate")).with(attr, value);
        let reg = self.agent.capabilities().advertise_capability(own.clone(), self.cfg.cap_refresh);
        *self.role_reg.lock() = Some(reg);

        let mut look = mycelium::election::FirstLook::default();
        // Any other node's advertisement written from here on: one this node's own log restored was written before, and a
        // connection of its own says nothing about whether anybody sends to it.
        let mine = format!("cap/{}/", self.agent.node_id());
        let heard = self.agent.kv().subscribe_prefix_with_predicate("cap/", move |key| !key.starts_with(&mine));
        let begun = tokio::time::Instant::now();

        loop {
            tokio::time::sleep(self.cfg.cap_refresh).await;
            if !self.resolve_role("primary").is_empty() {
                match self.init_store() {
                    Ok(()) => self.become_secondary(),
                    Err(e) => self.withdraw_after_store_refusal(&e),
                }
                return;
            }
            let mut candidates = self.resolve_role_pairs("candidate");
            // This node is one whether or not its own advertisement resolves here: it does not while the hybrid clock,
            // drawn on by a peer's, runs further ahead of the wall clock than an advertisement may be.
            if !candidates.iter().any(|(n, _)| n == self.agent.node_id()) {
                candidates.push((self.agent.node_id().clone(), own.clone()));
            }
            let ids = candidates.iter().map(|(n, _)| n.clone()).collect();
            let settle = mycelium::election::settle(&self.agent, self.cfg.cap_refresh);
            // A node given no peers has nobody to hear, until a peer finds it.
            let alone = self.agent.config().bootstrap_peers.is_empty() && self.agent.peers().is_empty();
            if !look.ready(begun.elapsed(), settle, alone || *heard.borrow() > 0, ids) {
                continue;
            }
            // The ring's own name is what makes rendezvous spread: two rings must order the same
            // candidates differently, or every ring lands on one node (P10 — a coordinator nobody
            // declared).
            let ring = format!("tuple/{ns}.primary");
            // Another candidate that wins is waited for: it claims the role, or its advertisement lapses.
            if mycelium::election::elect(&ring, &candidates) == Some(self.agent.node_id()) {
                match self.init_store() {
                    Ok(()) => self.become_primary(),
                    Err(e) => self.withdraw_after_store_refusal(&e),
                }
                return;
            }
        }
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
        if self.drive_wal_replay(target, epoch, offset).await {
            tracing::info!("tuple-space: wal replay drained before promotion");
        } else {
            tracing::warn!(
                "tuple-space: old primary unreachable during replay; promoting with mirrored state"
            );
        }
    }

    /// Drive the paginated `wal_replay` RPC against `target`, applying records into the
    /// mirror (idempotent — the id→stage map dedupes overlap with live `replicate` RPCs
    /// and epoch restarts). Shared by the promotion replay and the join-time backfill.
    /// Returns `true` when the target's WAL reported drained, `false` on unreachable /
    /// undecodable / loop-exhausted (callers decide the log severity).
    async fn drive_wal_replay(
        self: &Arc<Self>,
        target: NodeId,
        mut epoch: u64,
        mut offset: u64,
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
                continue;
            }
            self.apply_records(&store::decode_records(&chunk.raw));
            offset = chunk.next_offset;
            if chunk.done {
                return true;
            }
        }
        false
    }

    /// Mirror application of replicated/replayed records. Identical for the
    /// live path and the promotion replay; the id → stage map dedupes.
    pub(crate) fn apply_records(&self, records: &[Record]) {
        let Some(store) = self.store() else { return };
        for rec in records {
            // Every id a record names fences this store (ER6-T): a compacted primary's log can name
            // its highest id only in an `Ack`, a state chunk only in its closing `Take`. A `Put`'s id
            // (and a `Complete`'s new one) is fenced, and logged, by `put_with_id` itself.
            let named = match rec {
                Record::Take { id, .. } | Record::Ack { id } => Some(*id),
                Record::Complete { old_id, .. } => Some(*old_id),
                Record::Put { .. } => None,
            };
            if let Some(named) = named
                // Saturating: an id at `u64::MAX` reaches `fence_past` past the limit, which refuses it (ER3-F1).
                && let Err(e) = store.fence_past(named.saturating_add(1))
            {
                tracing::error!(id = named, error = %e, "tuple-space: the mirror's id fence was set but not logged");
            }
            match rec {
                Record::Put { id, stage, payload, key } => {
                    // Refused (and counted) before it is admitted, so the mirror index holds no id the store refused.
                    if !store.admits_id(*id) {
                        continue;
                    }
                    let fresh = self.mirror_stages.lock().admit(*id, stage);
                    if fresh && let Err(e) = store.put_with_id(stage, *id, payload.clone(), key.clone())
                    {
                        self.note_mirror_gap(*id, &e);
                    }
                }
                Record::Ack { id } => {
                    let stage = self.mirror_stages.lock().ack(*id);
                    if let Some(stage) = stage {
                        store.remove_queued(&stage, *id);
                    }
                }
                Record::Complete { old_id, new_id, stage, payload, key } => {
                    let old_stage = self.mirror_stages.lock().ack(*old_id);
                    if let Some(old_stage) = old_stage {
                        store.remove_queued(&old_stage, *old_id);
                    }
                    if !store.admits_id(*new_id) {
                        continue;
                    }
                    let fresh = self.mirror_stages.lock().admit(*new_id, stage);
                    if fresh
                        && let Err(e) = store.put_with_id(stage, *new_id, payload.clone(), key.clone())
                    {
                        self.note_mirror_gap(*new_id, &e);
                    }
                }
                // A mirror keeps taken items queued: on promotion they are
                // simply still available — the at-least-once contract.
                Record::Take { .. } => {}
            }
        }
    }

    // ── Serving paths (primary) — shared by RPC handlers and local calls ────

    pub(crate) fn serve_put(&self, stage: &str, payload: Bytes) -> Result<u64, TupleError> {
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

    pub(crate) async fn serve_take(
        &self,
        stage: &str,
        timeout: Duration,
        worker: &NodeId,
    ) -> Result<(u64, Bytes), TupleError> {
        let store = self.store_expect();
        let (id, payload) = store.take(stage, timeout).await?;
        self.write_inflight_key(id, stage, worker);
        Ok((id, payload))
    }

    pub(crate) fn serve_complete(
        &self,
        id: u64,
        next_stage: &str,
        payload: Bytes,
    ) -> Result<u64, TupleError> {
        let store = self.store_expect();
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

    pub(crate) fn serve_ack(&self, id: u64) -> Result<(), TupleError> {
        let store = self.store_expect();
        store.ack(id)?;
        self.clear_inflight_key(id);
        self.replicate(Record::Ack { id });
        Ok(())
    }

    // ── M13 / WS-G keyed serve paths ─────────────────────────────────────────
    // The key is carried on the WAL record AND on replication (G1b) so a keyed in-flight item
    // re-queues under its key across a primary crash / promotion.
    pub(crate) fn serve_put_keyed(&self, stage: &str, key: Arc<str>, payload: Bytes) -> Result<u64, TupleError> {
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
    ) -> Result<(u64, Bytes), TupleError> {
        let store = self.store_expect();
        let (id, payload) = store.take_by_key(stage, key, timeout).await?;
        self.write_inflight_key(id, stage, worker);
        Ok((id, payload))
    }

    pub(crate) fn serve_complete_keyed(
        &self,
        id: u64,
        next_stage: &str,
        key: Arc<str>,
        payload: Bytes,
    ) -> Result<u64, TupleError> {
        let store = self.store_expect();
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
        let body = rpc::enc_record(&rec);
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

    /// Resolve the current primary from the capability ring.
    fn resolve_primary(&self) -> Result<NodeId, TupleError> {
        // With more than one primary every caller picks the same, so callers agree; nothing makes the primaries one
        // (`watch_rivals` reports them).
        let primary = mycelium::election::first_by_text(self.resolve_role("primary")).ok_or(TupleError::NoProvider)?;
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
        if self.is_primary.load(Ordering::Acquire) {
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
    /// retries with exponential backoff until its deadline.
    pub async fn put(&self, stage: &str, payload: Bytes) -> Result<u64, TupleError> {
        match self.cfg.backpressure_mode {
            BackpressureMode::Raise => self.put_once(stage, &payload).await,
            BackpressureMode::Block(limit) => {
                let deadline = tokio::time::Instant::now() + limit;
                let mut backoff = Duration::from_millis(100);
                loop {
                    match self.put_once(stage, &payload).await {
                        Err(TupleError::Backpressure { .. } | TupleError::NoProvider)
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
            return self.serve_take(stage, timeout, &me).await;
        }
        let primary = self.resolve_primary_blocking().await?;
        let resp = self
            .agent
            .service()
            .rpc_call(
                primary,
                rpc::rpc_kind(&self.cfg.namespace, "take"),
                rpc::enc_take_req(stage, timeout),
                // The handler parks up to `timeout`; pad the RPC deadline so
                // the park, not the transport, decides.
                timeout + Duration::from_secs(5),
            )
            .await
            .map_err(rpc_err)?;
        rpc::dec_take_resp(&resp)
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
        if self.serving_locally().is_some() {
            return self.serve_complete(id, next_stage, payload);
        }
        let primary = self.resolve_primary_blocking().await?;
        let resp = self
            .agent
            .service()
            .rpc_call(
                primary,
                rpc::rpc_kind(&self.cfg.namespace, "complete"),
                rpc::enc_complete_req(id, next_stage, &payload),
                Duration::from_secs(10),
            )
            .await
            .map_err(rpc_err)?;
        rpc::dec_id_resp(&resp)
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
            return self.serve_take_by_key(stage, key, timeout, &me).await;
        }
        let primary = self.resolve_primary_blocking().await?;
        let resp = self
            .agent
            .service()
            .rpc_call(
                primary,
                rpc::rpc_kind(&self.cfg.namespace, "take_by_key"),
                rpc::enc_take_by_key_req(stage, key, timeout),
                timeout + Duration::from_secs(5),
            )
            .await
            .map_err(rpc_err)?;
        rpc::dec_take_resp(&resp)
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
        if self.serving_locally().is_some() {
            return self.serve_complete_keyed(id, next_stage, Arc::from(key), payload);
        }
        let primary = self.resolve_primary_blocking().await?;
        let resp = self
            .agent
            .service()
            .rpc_call(
                primary,
                rpc::rpc_kind(&self.cfg.namespace, "complete_keyed"),
                rpc::enc_complete_keyed_req(id, next_stage, key, &payload),
                Duration::from_secs(10),
            )
            .await
            .map_err(rpc_err)?;
        rpc::dec_id_resp(&resp)
    }

    /// Terminal ack: last stage of a pipeline or explicit abandonment.
    pub async fn ack(&self, id: u64) -> Result<(), TupleError> {
        if self.serving_locally().is_some() {
            return self.serve_ack(id);
        }
        let primary = self.resolve_primary_blocking().await?;
        let resp = self
            .agent
            .service()
            .rpc_call(
                primary,
                rpc::rpc_kind(&self.cfg.namespace, "ack"),
                rpc::enc_ack_req(id),
                Duration::from_secs(10),
            )
            .await
            .map_err(rpc_err)?;
        rpc::dec_unit_resp(&resp)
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
        self.is_primary.load(Ordering::Acquire)
    }

    /// True when this node is mirroring the primary.
    pub fn is_secondary(&self) -> bool {
        self.is_secondary.load(Ordering::Acquire)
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
        self.clear_rival_counters();
        if let Some(store) = self.store() {
            let _ = tokio::task::spawn_blocking(move || store.checkpoint_if_due(true)).await;
        }
    }
}

/// How many acked ids a mirror remembers (oldest forgotten first). A re-drain re-delivers a `Put` only
/// while the primary's log still holds it, and the primary compacts once acked records outnumber
/// live ones, so the window this must cover is bounded by the primary's log, not by history.
const MIRROR_ACKED_MEMORY: usize = 100_000;

/// The mirror's id bookkeeping, under the one `mirror_stages` lock.
#[derive(Default)]
struct MirrorIndex {
    /// Live mirrored items: id → stage.
    live: HashMap<u64, Arc<str>>,
    /// Ids this mirror saw acked (bounded by `MIRROR_ACKED_MEMORY`), in arrival order.
    acked: std::collections::HashSet<u64>,
    acked_order: std::collections::VecDeque<u64>,
}

impl MirrorIndex {
    /// Whether a `Put` for `id` should be applied: not already live, and never seen acked — a
    /// re-drain re-delivering an acked item's `Put` must not resurrect it.
    fn admit(&mut self, id: u64, stage: &Arc<str>) -> bool {
        if self.acked.contains(&id) || self.live.contains_key(&id) {
            return false;
        }
        self.live.insert(id, Arc::clone(stage));
        true
    }

    /// Record `id` as acked; returns its stage if it was live here.
    fn ack(&mut self, id: u64) -> Option<Arc<str>> {
        if self.acked.insert(id) {
            self.acked_order.push_back(id);
            if self.acked_order.len() > MIRROR_ACKED_MEMORY
                && let Some(oldest) = self.acked_order.pop_front()
            {
                self.acked.remove(&oldest);
            }
        }
        self.live.remove(&id)
    }

    /// A `Put` the mirror could not apply: forget it was seen, so a re-delivery applies it.
    fn forget(&mut self, id: u64) {
        self.live.remove(&id);
    }
}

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
mod two_primaries_tests;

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

    /// Issue #1176: a mirror promotes while its primary lives (it only cannot see it), and both are put to. Before, both
    /// went on from the one fence and gave the same id to different items.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_promoted_mirror_does_not_issue_its_living_primarys_ids() {
        let a = agent().await;
        let port = mycelium::test_util::alloc_port();
        let mut cfg = GossipConfig::default();
        cfg.bind_port = port;
        cfg.bootstrap_peers = vec![a.node_id().clone()];
        let b = Arc::new(GossipAgent::new(NodeId::new("127.0.0.1", port).unwrap(), cfg));
        b.start().await.unwrap();
        let mut pcfg = mirror_cfg("living", false, temp_wal("unused-living-p"));
        pcfg.role = TupleRole::Primary;
        let primary = TupleSpace::new(a, pcfg).await.unwrap();
        let mirror = TupleSpace::new(b, mirror_cfg("living", false, temp_wal("unused-living-m"))).await.unwrap();
        let (old, new) = (primary.store().unwrap(), mirror.store().unwrap());
        // A primary whose clock is ahead of the mirror's, so that the clock alone does not part them; the mirrored item
        // brings the mirror's fence level with it.
        old.fence_past(store::fresh_id_base() + (1 << 22)).unwrap();
        primary.put("s", Bytes::from("x")).await.unwrap();
        let wait = async |what: &str, cond: &dyn Fn() -> bool| {
            for _ in 0..300 {
                if cond() {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            panic!("{what}: not within 15 s");
        };
        wait("the item is mirrored", &|| new.depth(Some("s")).first().is_some_and(|d| d.depth == 1)).await;
        primary.primary_reg.lock().take(); // alive and serving, but out of the mirror's sight
        wait("the mirror promotes", &|| mirror.is_primary()).await;
        assert!(primary.is_primary());
        let put = |s: &TupleStore| (0..50).map(|_| s.put("s", Bytes::new()).unwrap()).collect::<Vec<u64>>();
        let (from_old, from_new) = (put(&old), put(&new));
        assert!(from_old.iter().all(|id| !from_new.contains(id)), "both issued from {} and {}", from_old[0], from_new[0]);
        assert!(from_new[0] >= from_old[0] + (1 << 20), "and there is room for more: {} and {}", from_old[0], from_new[0]);
        mirror.shutdown().await;
        primary.shutdown().await;
    }
}
