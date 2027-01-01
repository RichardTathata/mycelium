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

mod queues;
mod rpc;

#[cfg(feature = "gateway")]
mod http;

use bytes::Bytes;
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::time::Instant;

use mycelium::item_ledger::LogConfig;
use mycelium::item_ledger::driver::{DriverConfig, StartError, StoreDriver, who_serves};
use mycelium::item_ledger::role::{Doors, Part, Stand};
use mycelium::{GossipAgent, NodeId, RpcError};

pub use mycelium::item_ledger::role::Status;
pub use mycelium::item_ledger::{IdParseError, ItemRef};

use queues::{Handed, Item, Queues};

// ─── Config ──────────────────────────────────────────────────────────────────

/// Role this node plays for the tuple space namespace.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TupleRole {
    /// Look who is there, then serve if nobody does, else mirror. No coordinator assigns the role.
    Auto,
    /// Serve, and come before an `Auto` node that would. It waits for the mirrors in sight before it opens, and **mirrors
    /// another that serves already**, whose items it would not have ([`Status::configured_as_mirror`]).
    Primary,
    /// Mirror, and take over when the primary is gone.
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
    /// capability name segment). Each node that holds a store of it advertises `tuple` /
    /// `{ns}.{life}.store`; RPC kinds are `tuple.{ns}.put` etc.
    pub namespace: Arc<str>,
    pub role: TupleRole,
    /// WAL-backed (`true`) or transient (`false`).
    pub persist: bool,
    /// The log's own folder. Made if it is missing, and closed with all that is in it to other users. **A file there is refused:**
    /// it is a 2.x log, which this version does not read. Ignored when `persist` is `false`.
    pub wal_path: PathBuf,
    /// Changes after which the log is synced at once. It is also synced about every second.
    pub checkpoint_every: u64,
    /// In-flight deadline: items taken but not acked within this window are
    /// re-queued (at-least-once delivery).
    pub worker_timeout_secs: u64,
    /// Stage depth at which `put` starts returning backpressure.
    pub high_watermark: u32,
    pub backpressure_mode: BackpressureMode,
    /// How often a store looks at the others' advertisements and writes its own. After a primary died, its mirror serves about five of
    /// these later: 13 s at the default of 3 s, up to some 20 s on a busy machine. Every node of the fleet hears of every store this
    /// often, so a fleet with hundreds of stores takes a longer one.
    pub cap_refresh: Duration,
    /// Serve at once though the store is empty: for a new namespace. Without it an empty primary that was given peers first looks for
    /// one that holds something. On a node that lost its log it would hide what its mirror has.
    pub start_empty: bool,
    /// The name of a damaged log file, as the log and [`Status::incomplete`] name it: serve without what was lost with it, where no
    /// whole store is left to fill from.
    pub accept_incomplete: Option<String>,
    /// For a test: the times that are not counted in looks are this many times shorter.
    #[doc(hidden)]
    pub hurry: u64,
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
            backpressure_mode: BackpressureMode::Raise,
            cap_refresh: mycelium::item_ledger::driver::DEFAULT_LOOK,
            start_empty: false,
            accept_incomplete: None,
            hurry: 1,
        }
    }
}

// ─── Errors ──────────────────────────────────────────────────────────────────

#[derive(Debug)]
#[non_exhaustive]
pub enum TupleError {
    /// No node serves the namespace, or none that this node sees, and none did while the call waited. Nothing was done.
    NoProvider,
    /// Primary is saturated; back off and retry.
    Backpressure { retry_after_ms: u64 },
    Timeout,
    /// The item is not at that hop: it was completed or acked, here or by another worker that had it, or the primary does not
    /// know it.
    NotFound,
    Io(std::io::Error),
    Rpc(String),
    /// The primary restarted while the call was under way: **unknown**, its last process may have carried it out
    /// ([`RpcError::CalleeRestarted`]). `504 callee_restarted` over HTTP.
    CalleeRestarted,
    /// Refused at the take door (adopter-surface Y11): an exposure rule selected the take, and the action evaluator or
    /// the exposure gate refused it. Nothing was taken. Only [`take_in`](TupleSpace::take_in) and
    /// [`take_by_key_in`](TupleSpace::take_by_key_in) return it.
    Refused(mycelium::door::DoorRefusal),
    /// The store was not started: its log was refused, or this node has a store of the namespace already.
    Start(StartError),
    /// The payload does not fit a message, so no mirror could have it. Nothing was put, and a `complete` left the taken item as
    /// it was. `limit` is the largest payload this stage (and key) takes.
    ItemTooLarge { size: usize, limit: usize },
    /// A stage or key longer than its 16-bit length field holds.
    NameTooLong { what: &'static str, size: usize, limit: usize },
}

/// What a take did, for the door's record: an item, nothing (it timed out), or unknown (a transport error — the
/// primary may have handed one out).
pub(crate) fn take_outcome<T>(taken: &Result<T, TupleError>) -> mycelium::door::DoorOutcome {
    use mycelium::door::DoorOutcome;
    match taken {
        Ok(_) => DoorOutcome::Completed,
        Err(TupleError::Rpc(_) | TupleError::CalleeRestarted) => DoorOutcome::Unknown,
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
            TupleError::CalleeRestarted => write!(f, "the primary restarted; its last process may have carried the call out"),
            TupleError::Refused(r) => r.fmt(f),
            TupleError::Start(e) => e.fmt(f),
            TupleError::ItemTooLarge { size, limit } => {
                write!(f, "payload of {size} bytes does not fit a message; the limit here is {limit}")
            }
            TupleError::NameTooLong { what, size, limit } => write!(f, "{what} of {size} bytes; the limit is {limit}"),
        }
    }
}

impl std::error::Error for TupleError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            TupleError::Io(e) => Some(e),
            TupleError::Start(e) => Some(e),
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

/// Why a request was not answered at the node it went to.
pub(crate) enum Miss {
    /// This node does not serve, and perhaps knows who does.
    Moved(Option<NodeId>),
    /// Another change of the item is being written, and may be refused yet.
    Busy,
    Error(TupleError),
}

impl From<TupleError> for Miss {
    fn from(e: TupleError) -> Miss {
        Miss::Error(e)
    }
}

/// Where a request goes.
enum Server {
    Here(Arc<Local>),
    There(NodeId),
}

/// This node's store.
pub(crate) struct Local {
    driver: StoreDriver<Item>,
    pub(crate) queues: Arc<Queues>,
}

impl Local {
    fn doors(&self) -> Doors {
        self.driver.doors().borrow().clone()
    }

    pub(crate) fn store(&self) -> &Arc<mycelium::item_ledger::Store<Item>> {
        self.driver.store()
    }
}

/// The search for a node that serves. While none does, or the one that did has given the role away, it looks again until `until`:
/// nothing was done there, so asking again is safe. An answer that did not come is not asked for again.
///
/// **So a node that has not answered yet, or that did not the last time, is first asked something that changes nothing.** One that died
/// is still advertised for a while, and one that has just begun to serve may have no way back to this node: a take whose
/// answer is lost keeps its item until the lease ends.
struct Search {
    until: Instant,
    backoff: Duration,
    /// The last node asked named this one.
    told: Option<NodeId>,
    follows: bool,
}

impl Search {
    fn new(until: Instant) -> Search {
        Search { until, backoff: Duration::from_millis(20), told: None, follows: false }
    }

    async fn next(&mut self, ts: &TupleSpace) -> Option<Server> {
        self.follows = self.told.is_some();
        let node = self.told.take().or_else(|| ts.server())?;
        if node == *ts.agent.node_id() {
            return ts.local().map(Server::Here);
        }
        // a direct route: without it a request to a node that is no active peer is relayed through the fleet
        ts.agent.connect_peer(node.clone());
        if ts.reached.lock().as_ref() != Some(&node) {
            ts.call(node.clone(), "reach", Bytes::new(), REACH).await.ok()?;
        }
        Some(Server::There(node))
    }

    /// Go on, or not.
    async fn missed(&mut self, ts: &TupleSpace, miss: Miss) -> Result<(), TupleError> {
        let over = match miss {
            Miss::Error(e) => return Err(e),
            Miss::Moved(Some(node)) if !self.follows => {
                self.told = Some(node);
                return Ok(());
            }
            Miss::Moved(_) => TupleError::NoProvider,
            Miss::Busy => TupleError::Timeout,
        };
        if Instant::now() + self.backoff >= self.until || ts.closed.load(Ordering::Acquire) {
            return Err(over);
        }
        tokio::time::sleep(self.backoff).await;
        self.backoff = (self.backoff * 2).min(Duration::from_millis(500));
        Ok(())
    }
}

/// Do `$op` at the node that serves, `$at`. (A macro: a closure that is async and borrows is not known to be `Send`.)
macro_rules! ask {
    ($ts:expr, $until:expr, |$at:ident| $op:expr) => {{
        let mut search = Search::new($until);
        loop {
            let done: Result<_, Miss> = match search.next($ts).await {
                Some($at) => async { $op }.await,
                None => Err(Miss::Moved(None)),
            };
            match done {
                Ok(done) => break Ok(done),
                Err(miss) => {
                    if let Err(e) = search.missed($ts, miss).await {
                        break Err(e);
                    }
                }
            }
        }
    }};
}

/// A node that is asked whether it can be reached has this long.
const REACH: Duration = Duration::from_secs(2);

/// How often what was taken and not finished in time is queued again.
const LAPSE_TICK: Duration = Duration::from_millis(500);

/// A put, a complete or an ack waits this many looks for a primary: longer than a mirror takes to replace one that died.
const WAIT_LOOKS: u32 = 10;

/// Companion handle to an `Arc<GossipAgent>`. Producer and worker API for one
/// tuple space namespace; on a node with a store it also owns that, the RPC
/// handlers, and background tasks.
pub struct TupleSpace {
    agent: Arc<GossipAgent>,
    cfg: TupleConfig,
    /// `None` on a client, and once the space was shut down.
    local: parking_lot::RwLock<Option<Arc<Local>>>,
    /// Changes since the log was last synced for [`TupleConfig::checkpoint_every`].
    unsynced: AtomicU64,
    closed: AtomicBool,
    /// The node on another address that answered last. A request to any other begins with a question that may be lost ([`Search`]).
    reached: parking_lot::Mutex<Option<NodeId>>,
    tasks: parking_lot::Mutex<Vec<tokio::task::JoinHandle<()>>>,
}

impl TupleSpace {
    /// Constructs the tuple space and, but for a client, opens its store: the log is read before this returns. Who serves is
    /// decided after, and calls wait for it. Call after `agent.start()`.
    pub async fn new(
        agent: Arc<GossipAgent>,
        cfg: TupleConfig,
    ) -> Result<Arc<Self>, TupleError> {
        let part = match cfg.role {
            TupleRole::Auto => Some(Part::Auto),
            TupleRole::Primary => Some(Part::Primary),
            TupleRole::Secondary => Some(Part::Mirror),
            TupleRole::Client => None,
        };
        let local = match part {
            Some(part) => Some(Arc::new(Self::open(&agent, &cfg, part).await?)),
            None => None,
        };
        let ts = Arc::new(Self {
            agent,
            cfg,
            local: parking_lot::RwLock::new(local.clone()),
            unsynced: AtomicU64::new(0),
            closed: AtomicBool::new(false),
            reached: parking_lot::Mutex::new(None),
            tasks: parking_lot::Mutex::new(Vec::new()),
        });
        let mut tasks = vec![tokio::spawn(tell(Arc::downgrade(&ts)))];
        if let Some(local) = local {
            tasks.extend(rpc::spawn_handlers(&ts));
            tasks.push(tokio::spawn(lapses(Arc::downgrade(&ts), local)));
        }
        *ts.tasks.lock() = tasks;
        ts.register_door_kinds();
        Ok(ts)
    }

    async fn open(agent: &Arc<GossipAgent>, cfg: &TupleConfig, part: Part) -> Result<Local, TupleError> {
        let queues = Arc::new(Queues::new(Arc::clone(&cfg.namespace), cfg.high_watermark, Duration::from_secs(cfg.worker_timeout_secs)));
        let mut driver = DriverConfig::new("tuple", &*cfg.namespace, part);
        driver.look = cfg.cap_refresh;
        driver.hurry = cfg.hurry;
        driver.start_empty = cfg.start_empty;
        driver.accept_incomplete = cfg.accept_incomplete.clone();
        driver.log = cfg.persist.then(|| LogConfig::new(&cfg.wal_path, format!("tuple/{}", cfg.namespace)));
        let companion: Arc<Queues> = Arc::clone(&queues);
        let driver = StoreDriver::start(Arc::clone(agent), driver, companion).await.map_err(TupleError::Start)?;
        queues.start(driver.store());
        Ok(Local { driver, queues })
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

    /// This space's namespace.
    pub fn namespace(&self) -> &Arc<str> {
        &self.cfg.namespace
    }

    pub(crate) fn agent(&self) -> &Arc<GossipAgent> {
        &self.agent
    }

    /// This node's store, if it has one.
    pub(crate) fn local(&self) -> Option<Arc<Local>> {
        self.local.read().clone()
    }

    /// How this node's store stands: its role, whom it waits for or follows, and what it may have lost. `None` without a store.
    pub async fn status(&self) -> Option<Status> {
        self.local()?.driver.status().await
    }

    /// Results that were dropped at this node since it started, because another result stood at the same item and hop: after a
    /// partition, or a primary that stalled, two workers may each have been told that their `complete` is accepted. Each is
    /// logged as a `Conflict` with the item.
    pub fn results_dropped(&self) -> u64 {
        self.local().map_or(0, |l| l.queues.results_dropped())
    }

    /// Refuse what the log or the wire cannot carry, before it goes anywhere.
    fn check_size(stage: &str, key: Option<&str>, payload: &Bytes) -> Result<(), TupleError> {
        check_names(stage, key)?;
        let limit = queues::max_payload(stage, key);
        if payload.len() > limit {
            return Err(TupleError::ItemTooLarge { size: payload.len(), limit });
        }
        Ok(())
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
        let window = self.cadence() * 3;
        written.is_some_and(|w| {
            now_ms().saturating_sub(w) <= window.as_millis() as u64
        })
    }

    // ── Inflight visibility keys (advisory, cluster-wide) ───────────────────

    fn inflight_key(&self, id: ItemRef) -> String {
        format!("tuple/inflight/{}/{id}", self.cfg.namespace)
    }

    fn write_inflight_key(&self, id: ItemRef, stage: &str, worker: &NodeId) {
        let value = format!(
            "{{\"stage\":\"{stage}\",\"worker\":\"{worker}\",\"taken_at_ms\":{}}}",
            now_ms()
        );
        let _ = self.agent.kv().set(self.inflight_key(id), Bytes::from(value));
    }

    fn clear_inflight_key(&self, id: ItemRef) {
        let _ = self.agent.kv().delete(self.inflight_key(id));
    }

    /// Deletes advisory inflight keys whose deadline passed — covers keys
    /// orphaned by a primary that died between re-queue and delete.
    fn sweep_stale_inflight_keys(&self, timeout: Duration) {
        let prefix = format!("tuple/inflight/{}/", self.cfg.namespace);
        let cutoff = now_ms().saturating_sub(timeout.as_millis() as u64);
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

    // ── The primary's side, for its own callers and for those of other nodes ──

    pub(crate) fn serve_put(&self, at: &Local, item: Item) -> Result<ItemRef, Miss> {
        let done = at.queues.put(at.store(), item)?;
        self.count_change(at);
        Ok(done)
    }

    pub(crate) async fn serve_take(&self, at: &Local, stage: &str, key: Option<&str>, timeout: Duration, worker: &NodeId) -> Result<Handed, Miss> {
        let taken = at.queues.take(at.store(), stage, key, timeout).await?;
        self.write_inflight_key(taken.0, stage, worker);
        Ok(taken)
    }

    pub(crate) fn serve_complete(&self, at: &Local, id: ItemRef, next: Item) -> Result<ItemRef, Miss> {
        let done = at.queues.complete(at.store(), id, next)?;
        self.clear_inflight_key(id);
        self.count_change(at);
        Ok(done)
    }

    pub(crate) fn serve_ack(&self, at: &Local, id: ItemRef) -> Result<(), Miss> {
        at.queues.ack(at.store(), id)?;
        self.clear_inflight_key(id);
        self.count_change(at);
        Ok(())
    }

    /// Sync the log, off the runtime, after [`TupleConfig::checkpoint_every`] changes.
    fn count_change(&self, at: &Local) {
        if at.store().log().is_none() || self.unsynced.fetch_add(1, Ordering::Relaxed) + 1 < self.cfg.checkpoint_every {
            return;
        }
        self.unsynced.store(0, Ordering::Relaxed);
        let store = Arc::clone(at.store());
        tokio::task::spawn_blocking(move || {
            // one that fails stops the log, which the store's upkeep reports and repairs
            let _ = store.log().map(|log| log.sync());
        });
    }

    /// How often the counters are published.
    fn cadence(&self) -> Duration {
        self.cfg.cap_refresh.min(Duration::from_secs(10))
    }

    // ── Whom to ask ──────────────────────────────────────────────────────────

    /// The node that serves, as far as this one knows.
    fn server(&self) -> Option<NodeId> {
        if let Some(local) = self.local() {
            match local.doors() {
                Doors::Open => return Some(self.agent.node_id().clone()),
                Doors::Shut { ask_instead: Some(node), .. } => return Some(node),
                _ => {}
            }
        }
        who_serves(&self.agent, "tuple", &self.cfg.namespace).filter(|n| n != self.agent.node_id())
    }

    /// How long a change waits for a primary.
    fn patience(&self) -> Instant {
        Instant::now() + self.cfg.cap_refresh * WAIT_LOOKS
    }

    async fn call(&self, to: NodeId, op: &str, request: Bytes, within: Duration) -> Result<Bytes, Miss> {
        let answer = self.agent.service().rpc_call(to.clone(), rpc::rpc_kind(&self.cfg.namespace, op), request, within).await;
        *self.reached.lock() = answer.is_ok().then_some(to);
        Ok(answer.map_err(rpc_err)?)
    }

    // ── Producer API ─────────────────────────────────────────────────────────

    /// Write an item to `stage`. Returns the item's id, at hop 0.
    ///
    /// Waits for a primary while there is none. With [`BackpressureMode::Raise`] a saturated primary surfaces
    /// [`TupleError::Backpressure`] immediately; with `Block` the call
    /// retries with exponential backoff until its deadline.
    pub async fn put(&self, stage: &str, payload: Bytes) -> Result<ItemRef, TupleError> {
        match self.cfg.backpressure_mode {
            BackpressureMode::Raise => self.put_once(stage, None, &payload).await,
            BackpressureMode::Block(limit) => {
                let deadline = Instant::now() + limit;
                let mut backoff = Duration::from_millis(100);
                loop {
                    match self.put_once(stage, None, &payload).await {
                        Err(TupleError::Backpressure { .. } | TupleError::NoProvider)
                            if Instant::now() + backoff < deadline =>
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

    async fn put_once(&self, stage: &str, key: Option<&str>, payload: &Bytes) -> Result<ItemRef, TupleError> {
        Self::check_size(stage, key, payload)?;
        ask!(self, self.patience(), |at| match at {
            Server::Here(local) => self.serve_put(&local, Item::new(stage, key, payload.clone())),
            Server::There(node) => {
                // The pressure pheromone lets producers back off without spending an RPC on a saturated primary; its own check of
                // the watermark decides.
                if self.pressure_fresh(&node, stage) {
                    return Err(TupleError::Backpressure { retry_after_ms: 500 }.into());
                }
                let op = if key.is_some() { "put_keyed" } else { "put" };
                let answer = self.call(node, op, rpc::enc_put_req(stage, key, payload), Duration::from_secs(10)).await?;
                rpc::dec_id_resp(&answer)
            }
        })
    }

    // ── Worker API ───────────────────────────────────────────────────────────

    /// Blocking claim: parks until an item is available on `stage` or
    /// `timeout` elapses. Parks again at the next primary when the role moves.
    pub async fn take(
        &self,
        stage: &str,
        timeout: Duration,
    ) -> Result<(ItemRef, Bytes), TupleError> {
        self.take_from(stage, None, timeout).await
    }

    async fn take_from(&self, stage: &str, key: Option<&str>, timeout: Duration) -> Result<(ItemRef, Bytes), TupleError> {
        check_names(stage, key)?;
        let end = Instant::now() + timeout;
        // A short take still waits for the first word of a primary, as every other call does.
        let until = end.max(Instant::now() + self.cfg.cap_refresh * 3);
        ask!(self, until, |at| {
            let left = end.saturating_duration_since(Instant::now());
            match at {
                Server::Here(local) => self.serve_take(&local, stage, key, left, self.agent.node_id()).await,
                Server::There(node) => {
                    let op = if key.is_some() { "take_by_key" } else { "take" };
                    // the primary parks up to `left`; some more, so that it decides and not the transport
                    let answer = self.call(node, op, rpc::enc_take_req(stage, key, left), left + Duration::from_secs(5)).await?;
                    rpc::dec_take_resp(&answer)
                }
            }
        })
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
    ) -> Result<(ItemRef, Bytes), TupleError> {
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

    /// Atomic pipeline advance: the item goes on to `next_stage` with `payload`, in one record of the log: no crash can leave
    /// it in both stages or in neither. It keeps its id, one hop up; that is returned. Preferred over
    /// separate `put` + `ack` for every mid-pipeline transition.
    ///
    /// Also taken from a worker whose time was up, as long as nobody else has finished the item. If another holds it at that moment both did
    /// the work: the first finish counts, and the second gets [`NotFound`](TupleError::NotFound).
    pub async fn complete(
        &self,
        id: ItemRef,
        next_stage: &str,
        payload: Bytes,
    ) -> Result<ItemRef, TupleError> {
        self.complete_to(id, next_stage, None, payload).await
    }

    async fn complete_to(&self, id: ItemRef, next_stage: &str, key: Option<&str>, payload: Bytes) -> Result<ItemRef, TupleError> {
        Self::check_size(next_stage, key, &payload)?;
        ask!(self, self.patience(), |at| match at {
            Server::Here(local) => self.serve_complete(&local, id, Item::new(next_stage, key, payload.clone())),
            Server::There(node) => {
                let op = if key.is_some() { "complete_keyed" } else { "complete" };
                let answer = self.call(node, op, rpc::enc_complete_req(id, next_stage, key, &payload), Duration::from_secs(10)).await?;
                rpc::dec_id_resp(&answer)
            }
        })
    }

    // ── M13 / WS-G: keyed-exact-match rendezvous (fan-in joins) ──────────────

    /// Put `payload` on `stage` under correlation `key` (WS-G / M13). Claimed only by a
    /// [`take_by_key`](Self::take_by_key) with the same key — the two-stream rendezvous ("an invoice
    /// AND its matching purchase order") that exact lane names can't express without one lane per key.
    /// Exact-match only (O(1) hash), never template matching. A key need not be unique: items put under
    /// one key queue in arrival order and are claimed oldest first (an expired item re-queued under its
    /// key goes to the back), and workers parked on one key are served in arrival order. After a restart or a failover a
    /// key's items are in the order of their first put.
    pub async fn put_keyed(&self, stage: &str, key: &str, payload: Bytes) -> Result<ItemRef, TupleError> {
        self.put_once(stage, Some(key), &payload).await
    }

    /// Blocking keyed claim (WS-G / M13): claims the oldest item on `stage` whose correlation key is
    /// `key`, or parks — behind any worker already parked on `key` — until one arrives or `timeout`
    /// elapses.
    pub async fn take_by_key(
        &self,
        stage: &str,
        key: &str,
        timeout: Duration,
    ) -> Result<(ItemRef, Bytes), TupleError> {
        self.take_from(stage, Some(key), timeout).await
    }

    /// [`take_by_key`](Self::take_by_key) through the keyed take door (Y11): decided under `tuple.take_by_key` on
    /// `tuple:{ns}/{stage}` when an exposure rule selects it, as [`take_in`](Self::take_in).
    pub async fn take_by_key_in(
        &self,
        stage: &str,
        key: &str,
        timeout: Duration,
        causal: &mycelium::causal::CausalFields,
    ) -> Result<(ItemRef, Bytes), TupleError> {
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

    /// Atomic keyed pipeline advance (WS-G / M13): [`complete`](Self::complete) to `next_stage` under
    /// correlation `key`.
    pub async fn complete_keyed(
        &self,
        id: ItemRef,
        next_stage: &str,
        key: &str,
        payload: Bytes,
    ) -> Result<ItemRef, TupleError> {
        self.complete_to(id, next_stage, Some(key), payload).await
    }

    /// Terminal ack: last stage of a pipeline or explicit abandonment.
    pub async fn ack(&self, id: ItemRef) -> Result<(), TupleError> {
        ask!(self, self.patience(), |at| match at {
            Server::Here(local) => self.serve_ack(&local, id),
            Server::There(node) => rpc::dec_unit_resp(&self.call(node, "ack", rpc::enc_ack_req(id), Duration::from_secs(10)).await?),
        })
    }

    // ── Inspection ───────────────────────────────────────────────────────────

    /// Admission counters for one stage or all — **`Some` only at the primary**, which owns the
    /// queue and its deficit (§3 of the adaptive-stability record); a secondary answers `None`,
    /// which means *ask the primary*, not *nothing was refused*. Counted since this node started. Not carried over the
    /// depth RPC; the metrics writer publishes `rejected_total` per stage beside the others.
    pub fn admission(&self, stage: Option<&str>) -> Option<Vec<StageAdmission>> {
        let local = self.local().filter(|l| l.doors() == Doors::Open)?;
        let view = local.queues.view(stage).into_iter();
        Some(view.map(|s| StageAdmission { stage: s.stage, admitted: s.put_total, rejected: s.rejected_total, taken: s.take_total, high_watermark: self.cfg.high_watermark }).collect())
    }

    /// Depth snapshot for one stage (`Some`) or all stages (`None`), served
    /// by the current primary. **Does not wait for one**: this is what monitors poll, and a
    /// [`NoProvider`](TupleError::NoProvider) at once is the signal.
    pub async fn depth(
        &self,
        stage: Option<&str>,
    ) -> Result<Vec<TupleDepth>, TupleError> {
        check_names(stage.unwrap_or_default(), None)?;
        ask!(self, Instant::now(), |at| match at {
            Server::Here(local) => self.open_depth(&local, stage),
            Server::There(node) => rpc::dec_depth_resp(&self.call(node, "depth", rpc::enc_depth_req(stage), Duration::from_secs(10)).await?),
        })
    }

    /// What the lanes hold, if this node serves.
    pub(crate) fn open_depth(&self, at: &Local, stage: Option<&str>) -> Result<Vec<TupleDepth>, Miss> {
        match at.doors() {
            Doors::Open => Ok(depth_of(at, stage)),
            Doors::Shut { ask_instead, .. } => Err(Miss::Moved(ask_instead)),
        }
    }

    /// Depth of THIS node's local store (mirror or primary), bypassing RPC.
    /// `None` when this node holds no store. Intended for monitoring and
    /// tests; application code should use [`depth`](Self::depth).
    pub fn local_depth(&self, stage: Option<&str>) -> Option<Vec<TupleDepth>> {
        Some(depth_of(&*self.local()?, stage))
    }

    /// True when this node is currently serving the store.
    pub fn is_primary(&self) -> bool {
        self.local().is_some_and(|l| l.doors() == Doors::Open)
    }

    /// True when this node is mirroring the primary.
    pub fn is_secondary(&self) -> bool {
        self.local().is_some_and(|l| matches!(l.doors(), Doors::Shut { why: Stand::Mirror, .. }))
    }

    /// Stops this node's store: no more calls are served, its mirrors are sent what they lack, one of them is asked to serve, and
    /// the log is synced. Parked takes of this node go on at the next primary, if there is one.
    pub async fn shutdown(&self) {
        let local = self.local();
        if let Some(local) = &local {
            local.driver.stop().await; // meanwhile callers are told whom to ask instead
        }
        self.closed.store(true, Ordering::Release);
        let tasks = std::mem::take(&mut *self.tasks.lock());
        for task in tasks {
            task.abort();
            let _ = task.await; // it writes nothing more
        }
        drop(self.local.write().take());
        self.withdraw_published(&HashSet::new());
    }

    /// What this node has published and does not say any more: also an earlier life's, which may have served where this one is a client, and
    /// which the peers give back for as long as they have it.
    fn withdraw_published(&self, said: &HashSet<String>) {
        for (key, _) in self.agent.kv().scan_prefix(&self.published("")) {
            if !said.contains(&*key) {
                let _ = self.agent.kv().delete(key);
            }
        }
    }

    fn published(&self, what: &str) -> String {
        format!("sys/tuple/{}/{}/{what}", self.agent.node_id(), self.cfg.namespace)
    }

    /// Publish this node's view under `sys/tuple/{node}/{ns}/…`, and the pressure pheromone of a primary. The keys that stand.
    async fn publish(&self, local: &Local, pressed: &mut HashSet<Arc<str>>) -> HashSet<String> {
        let kv = self.agent.kv();
        let mut said = HashSet::new();
        let mut put = |what: &str, value: String| {
            let _ = kv.set(self.published(what), Bytes::from(value));
            said.insert(self.published(what));
        };
        let serves = local.doors() == Doors::Open;
        put("role", if serves { "primary" } else { "secondary" }.into());
        put("wal_bytes", local.store().log().map_or(0, |l| l.bytes().0).to_string());
        if let Some(status) = local.driver.status().await {
            put("stand", format!("{:?}", status.stand).to_lowercase());
            put("held", status.held.to_string());
            put("waiting_for", status.waiting_for.len().to_string());
            put("lost_at", status.lost_at.len().to_string());
            if status.needs_a_whole_store {
                put("needs", format!("a whole store to fill from, or accept_incomplete = {}", status.incomplete.as_deref().unwrap_or_default()));
            }
            // once there was something to say
            if status.rivals.detected > 0 {
                put("rivals/now", status.rivals.rivals.to_string());
                put("rivals/detected", status.rivals.detected.to_string());
            }
        }
        if !mycelium::item_ledger::driver::may_serve(&self.agent, "tuple", &self.cfg.namespace) {
            put("may_not_serve", "policy".into());
        }
        put("results_dropped", local.queues.results_dropped().to_string());
        let high = self.cfg.high_watermark;
        for s in local.queues.view(None) {
            let counts = [("depth", u64::from(s.depth)), ("waiters", u64::from(s.waiters)), ("inflight", u64::from(s.inflight)), ("put_total", s.put_total), ("take_total", s.take_total), ("hot_total", s.hot_total), ("rejected_total", s.rejected_total), ("queue_p99_us", u64::from(s.queue_p99_us))];
            for (name, value) in counts {
                put(&format!("stage/{}/{name}", s.stage), value.to_string());
            }
            // Set at the watermark and cleared below 70% of it, so that it does not flap. A primary's alone: one that gave the
            // role away takes its own back.
            let key = format!("pressure/{}", s.stage);
            if serves && s.depth >= high {
                put(&key, format!("{{\"depth\":{},\"written_at_ms\":{}}}", s.depth, now_ms()));
                pressed.insert(s.stage);
            } else if !serves || f64::from(s.depth) < f64::from(high) * 0.7 {
                pressed.remove(&s.stage);
            }
        }
        said.extend(pressed.iter().map(|stage| self.published(&format!("pressure/{stage}"))));
        said
    }
}

fn depth_of(local: &Local, stage: Option<&str>) -> Vec<TupleDepth> {
    local.queues.view(stage).into_iter().map(|s| TupleDepth { stage: s.stage, depth: s.depth, waiters: s.waiters, inflight: s.inflight }).collect()
}

/// Queue again what was taken and not finished in time.
async fn lapses(space: std::sync::Weak<TupleSpace>, local: Arc<Local>) {
    let mut tick = tokio::time::interval(LAPSE_TICK);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut swept = Instant::now();
    loop {
        tick.tick().await;
        let Some(ts) = space.upgrade() else { return };
        for id in local.queues.lapse(local.store()) {
            ts.clear_inflight_key(id);
            tracing::warn!(%id, "tuple-space: an item was not finished in time, and is queued again");
        }
        if swept.elapsed() >= Duration::from_secs(30) && local.doors() == Doors::Open {
            swept = Instant::now();
            ts.sweep_stale_inflight_keys(Duration::from_secs(ts.cfg.worker_timeout_secs));
        }
    }
}

async fn tell(space: std::sync::Weak<TupleSpace>) {
    let Some(every) = space.upgrade().map(|ts| ts.cadence()) else { return };
    let mut tick = tokio::time::interval(every);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut pressed = HashSet::new();
    loop {
        tick.tick().await;
        let Some(ts) = space.upgrade() else { return };
        let said = match ts.local() {
            Some(local) => ts.publish(&local, &mut pressed).await,
            None => HashSet::new(),
        };
        ts.withdraw_published(&said);
    }
}

fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

/// A stage and a key are each written behind a 16-bit length on the wire: a longer one would be cut to
/// another name and leave bytes no reader can place (#1180).
fn check_names(stage: &str, key: Option<&str>) -> Result<(), TupleError> {
    let limit = usize::from(u16::MAX);
    for (what, name) in [("stage name", stage), ("key", key.unwrap_or_default())] {
        if name.len() > limit {
            return Err(TupleError::NameTooLong { what, size: name.len(), limit });
        }
    }
    Ok(())
}

fn rpc_err(e: RpcError) -> TupleError {
    match e {
        RpcError::Timeout => TupleError::Timeout,
        RpcError::CalleeRestarted => TupleError::CalleeRestarted,
        other => TupleError::Rpc(other.to_string()),
    }
}

#[cfg(test)]
mod queue_tests;
