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
//! ## The board on a fleet
//!
//! One node serves a board, others mirror it, each with a log of its own if you want one. When the one that serves dies or stops a mirror serves;
//! two that serve become one. That is [`mycelium::item_ledger`]'s; here are the facts, the claims by predicate, and the HTTP routes.

#![deny(unsafe_code)]

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use bytes::Bytes;
use mycelium::GossipAgent;
use mycelium::item_ledger::caller::{At, Caller, GaveUp};
use mycelium::item_ledger::driver::{DriverConfig, StartError, StoreDriver};
use mycelium::item_ledger::role::{Doors, Part, Stand};
use mycelium::item_ledger::{LARGEST_BODY, LogConfig, Store};

pub use mycelium::item_ledger::role::Status;
pub use mycelium::item_ledger::{IdParseError, ItemId};

mod facts;
#[cfg(feature = "gateway")]
mod http;
mod rpc;

use facts::{Content, Facts};

pub(crate) type Miss = mycelium::item_ledger::caller::Miss<BlackboardError>;

/// A typed fact on the board: an attribute map (the matchable surface) plus an opaque payload.
/// Facts are non-destructively *read* by many and destructively *claimed* by at most one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fact {
    /// Its name for life, 32 hexadecimal digits as text. Everybody who reads the fact knows it, so it acks nothing: a [`ClaimId`] does.
    pub id: ItemId,
    /// The matchable surface — string attributes a [`Predicate`] tests (the content-plane analogue
    /// of a capability's attributes). Routing is encoded here, never in the payload.
    pub attributes: BTreeMap<String, String>,
    /// Opaque payload (the substrate never matches on it).
    pub payload: bytes::Bytes,
}

/// What a claimer shows to ack or release: the fact, and the number of the claim at the node that gave it. As text `{fact}.{number}`, in JSON a string.
///
/// It tells a claimer, a late one too, from one who only read the fact. It is no secret and no proof of identity: who may claim and ack at
/// all is the scope `board:write`'s to say.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ClaimId {
    pub fact: ItemId,
    pub(crate) number: u64,
}

impl std::fmt::Display for ClaimId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}.{}", self.fact, self.number)
    }
}

impl std::str::FromStr for ClaimId {
    type Err = IdParseError;

    fn from_str(s: &str) -> Result<ClaimId, IdParseError> {
        let (fact, digits) = s.split_once('.').ok_or(IdParseError)?;
        let number: u64 = digits.parse().map_err(|_| IdParseError)?;
        // one way to write each
        if number == 0 || digits != number.to_string() { Err(IdParseError) } else { Ok(ClaimId { fact: fact.parse()?, number }) }
    }
}

/// A fact that was claimed, and what shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Claimed {
    /// For [`Blackboard::ack`] and [`Blackboard::release`].
    pub claim: ClaimId,
    pub fact: Fact,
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
    /// The fact is acked already, here or by another that claimed it, or the primary does not know it. For a release: that claim is
    /// over.
    NotFound,
    /// No node serves this board, or none that this node sees, and none did while the call waited. Nothing was done.
    NoProvider,
    /// A `post` refused at admission: the claimable pool stood at the configured
    /// `high_watermark` (item 4 PR 5). Counted in `BoardStats::rejected`; a visible outcome.
    Backpressure { available: u64, high_watermark: u64 },
    /// Transport error talking to the board primary. Whether it was done is not known.
    Rpc(String),
    /// The primary restarted while the call was under way: **unknown**, its last process may have carried it out
    /// ([`RpcError::CalleeRestarted`](mycelium::RpcError::CalleeRestarted)). `504 callee_restarted` over HTTP.
    CalleeRestarted,
    /// The primary is full and did not run the call: it may be sent again. `503 busy` over HTTP.
    Busy,
    /// WAL I/O error (persistent boards).
    Io(std::io::Error),
    /// Refused at the claim door (adopter-surface Y11): an exposure rule selected the claim, and the action evaluator
    /// or the exposure gate refused it. Nothing was claimed. Only [`claim_in`](Blackboard::claim_in) returns it.
    Refused(mycelium::door::DoorRefusal),
    /// The store was not started: its log was refused, or this node has a store of the board already.
    Start(StartError),
    /// The fact does not fit a message, so no mirror could have it. Nothing was posted. `size` is the whole fact as it is sent,
    /// attributes included.
    FactTooLarge { size: usize, limit: usize },
    /// What a `read` from another node found does not fit one message. Narrow the predicate, or read at the node that serves.
    AnswerTooLarge { limit: usize },
    /// An attribute's name or value, or their number, past the 16-bit field it is written behind (#1180), in a fact or in a
    /// predicate. Refused at every door, mirror or not.
    AttributesTooLong { what: &'static str, size: usize, limit: usize },
}

fn rpc_err(e: mycelium::RpcError) -> BlackboardError {
    match e {
        mycelium::RpcError::CalleeRestarted => BlackboardError::CalleeRestarted,
        mycelium::RpcError::Busy => BlackboardError::Busy,
        other => BlackboardError::Rpc(other.to_string()),
    }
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
            BlackboardError::Busy => write!(f, "the primary is full and did not run the call; it may be sent again"),
            BlackboardError::CalleeRestarted => write!(f, "the primary restarted; its last process may have carried the call out"),
            BlackboardError::Io(e) => write!(f, "wal io error: {e}"),
            BlackboardError::Refused(r) => r.fmt(f),
            BlackboardError::Start(e) => e.fmt(f),
            BlackboardError::AnswerTooLarge { limit } => write!(f, "the facts that match do not fit one answer of {limit} bytes: narrow the predicate"),
            BlackboardError::FactTooLarge { size, limit } => {
                write!(f, "a fact of {size} bytes, attributes included, does not fit a message; the limit is {limit}")
            }
            BlackboardError::AttributesTooLong { what, size, limit } => write!(f, "{what}: {size}; the limit is {limit}"),
        }
    }
}

/// The resource a claim door names: `bb:{ns}` (a predicate names no single resource).
pub(crate) fn claim_resource(ns: &str) -> String {
    format!("bb:{ns}")
}

/// What a claim did, for the door's record: a fact, nothing, or unknown (a transport error — the primary may have
/// handed one out).
pub(crate) fn claim_outcome(claimed: &Result<Option<Claimed>, BlackboardError>) -> mycelium::door::DoorOutcome {
    use mycelium::door::DoorOutcome;
    match claimed {
        Ok(Some(_)) => DoorOutcome::Completed,
        Err(BlackboardError::Rpc(_) | BlackboardError::CalleeRestarted) => DoorOutcome::Unknown,
        _ => DoorOutcome::Nothing,
    }
}

impl std::error::Error for BlackboardError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            BlackboardError::Io(e) => Some(e),
            BlackboardError::Start(e) => Some(e),
            _ => None,
        }
    }
}

impl From<std::io::Error> for BlackboardError {
    fn from(e: std::io::Error) -> Self {
        BlackboardError::Io(e)
    }
}

/// Role this node plays for a board namespace.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BoardRole {
    /// Look who is there, then serve if nobody does, else mirror. No coordinator assigns the role.
    Auto,
    /// Serve, and come before an `Auto` node that would. It waits for the mirrors in sight before it opens, and **mirrors another that
    /// serves already** ([`Status::configured_as_mirror`]).
    Primary,
    /// Mirror, and take over when the primary is gone.
    Secondary,
    /// Pure poster/claimer; never serves.
    Client,
}

/// Board configuration.
///
/// `#[non_exhaustive]` since 3.0.0, so a setting added later breaks no caller: outside this crate, start from
/// `BoardConfig::default()` and assign what differs (`docs/guide/deprecations.md` §266).
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct BoardConfig {
    /// Namespace, e.g. `"microgrid"`. Must not contain `/`. Each node that holds a store of it advertises `blackboard` /
    /// `{ns}.{life}.store`; RPC kinds are `blackboard.{ns}.claim` etc.
    pub namespace: Arc<str>,
    pub role: BoardRole,
    /// With a log (`true`) or transient (`false`).
    pub persist: bool,
    /// The log's own folder. Made if it is missing, and closed with all that is in it to other users. **A file there is refused:** it is a 2.x
    /// log, which this version does not read. Ignored when `persist` is `false`.
    pub wal_path: PathBuf,
    /// Changes after which the log is synced at once. It is also synced about every second.
    pub checkpoint_every: u64,
    /// In-flight claim deadline: a claim not acked within this window re-queues the fact
    /// (at-least-once — the "claimer dropped mid-work" path).
    pub claim_timeout_secs: u64,
    /// How often a store looks at the others' advertisements and writes its own. After a primary died, its mirror serves about five of
    /// these later: 13 s at the default of 3 s, up to some 20 s on a busy machine. Every node of the fleet hears of every store this
    /// often, so a fleet with hundreds of stores takes a longer one.
    pub cap_refresh: Duration,
    /// Admission bound on the claimable pool (item 4 PR 5): a `post` that would take `available`
    /// to or past this is refused with [`BlackboardError::Backpressure`] and counted in
    /// [`BoardStats::rejected`]. `None` = unbounded. Applies at
    /// admission only — what comes from another store or from the log is never refused. A self-imposed bound (Tier B),
    /// not a hard one: a burst can briefly overshoot between the check and the insert.
    pub high_watermark: Option<u64>,
    /// Serve at once though the store is empty: for a new board. Without it an empty primary that was given peers first looks for
    /// one that holds something. On a node that lost its log it would hide what its mirror has.
    pub start_empty: bool,
    /// The name of a damaged log file, as the log and [`Status::incomplete`] name it: serve without what was lost with it, where no
    /// whole store is left to fill from.
    pub accept_incomplete: Option<String>,
    /// For a test: the times that are not counted in looks are this many times shorter.
    #[doc(hidden)]
    pub hurry: u64,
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
            cap_refresh: mycelium::item_ledger::driver::DEFAULT_LOOK,
            high_watermark: None,
            start_empty: false,
            accept_incomplete: None,
            hurry: 1,
        }
    }
}

/// Live depth snapshot for one board.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BoardDepth {
    /// Facts currently claimable.
    pub available: u64,
    /// Facts currently claimed and awaiting a terminal ack.
    pub inflight: u64,
}

/// Cumulative counters for one board at this node, since it started.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BoardStats {
    pub posted: u64,
    pub claimed: u64,
    pub acked: u64,
    pub released: u64,
    pub requeued: u64,
    /// `post`s refused at admission because the pool stood at the high watermark (item 4 PR 5;
    /// v2.8.0). Reported beside the others: a rejection is a visible outcome, not a silence.
    pub rejected: u64,
}

/// How often claims that nobody acked in time are counted and logged.
const LAPSE_TICK: Duration = Duration::from_millis(500);

/// A call waits this many looks for a primary: longer than a mirror takes to replace one that died.
const WAIT_LOOKS: u32 = 10;

const CALL: Duration = Duration::from_secs(10);

/// This node's store.
pub(crate) struct Local {
    driver: StoreDriver<Content>,
    pub(crate) facts: Arc<Facts>,
}

impl Local {
    fn doors(&self) -> Doors {
        self.driver.doors().borrow().clone()
    }

    pub(crate) fn store(&self) -> &Arc<Store<Content>> {
        self.driver.store()
    }

    /// For what changes nothing, which the store does not refuse by itself.
    pub(crate) fn open(&self) -> Result<&Store<Content>, Miss> {
        match self.doors() {
            Doors::Open => Ok(self.store()),
            Doors::Shut { ask_instead, .. } => Err(Miss::Moved(ask_instead)),
        }
    }
}

/// A shared board on an `Arc<GossipAgent>`: posting, reading and claiming for one namespace; on a node with a store it also owns that and the
/// RPC handlers.
pub struct Blackboard {
    agent: Arc<GossipAgent>,
    cfg: BoardConfig,
    caller: Caller,
    /// `None` on a client, and once the board was shut down.
    local: parking_lot::RwLock<Option<Arc<Local>>>,
    /// Changes since the log was last synced for [`BoardConfig::checkpoint_every`].
    unsynced: AtomicU64,
    tasks: parking_lot::Mutex<Vec<tokio::task::JoinHandle<()>>>,
}

fn gave_up(why: GaveUp) -> BlackboardError {
    match why {
        GaveUp::NoneServes => BlackboardError::NoProvider,
        GaveUp::Busy => BlackboardError::Rpc("another change of the fact was being written all the time; nothing was done".into()),
    }
}

/// Do `$op` at the node that serves, `$at`: `Some` with this node's store, or `None` and the node's id.
macro_rules! ask {
    ($bb:expr, $wait:expr, |$local:ident| $here:expr, $op:literal, $request:expr, $read:expr) => {
        mycelium::ask_who_serves!($bb.caller.search($bb.local().map(|l| l.driver.doors()), $wait), gave_up, |at| match at {
            At::Here => match $bb.local() {
                Some($local) => $here,
                None => Err(Miss::Moved(None)),
            },
            At::There(node) => $read(&$bb.caller.call(&node, $op, $request, CALL).await.map_err(rpc_err)?),
        })
    };
}

impl Blackboard {
    /// Construct the board and, but for a client, open its store: the log is read before this returns. Who serves is decided after, and calls
    /// wait for it. May be called before `agent.start()`, as a board whose routes the gateway serves has to be.
    pub async fn new(agent: Arc<GossipAgent>, cfg: BoardConfig) -> Result<Arc<Self>, BlackboardError> {
        let part = match cfg.role {
            BoardRole::Auto => Some(Part::Auto),
            BoardRole::Primary => Some(Part::Primary),
            BoardRole::Secondary => Some(Part::Mirror),
            BoardRole::Client => None,
        };
        let local = match part {
            Some(part) => Some(Arc::new(Self::open(&agent, &cfg, part).await?)),
            None => None,
        };
        let bb = Arc::new(Self {
            caller: Caller::new(Arc::clone(&agent), "blackboard", &*cfg.namespace),
            agent,
            cfg,
            local: parking_lot::RwLock::new(local.clone()),
            unsynced: AtomicU64::new(0),
            tasks: parking_lot::Mutex::new(Vec::new()),
        });
        if let Some(local) = local {
            let mut tasks = rpc::spawn_handlers(&bb);
            tasks.push(tokio::spawn(lapses(Arc::clone(&bb.cfg.namespace), local)));
            *bb.tasks.lock() = tasks;
        }
        // Adopter-surface Y11 (#708's review, finding 1): a raw gateway call of `blackboard.{ns}.claim` — `rpc/call`,
        // `scatter`, `overlay/emit_reliable` — runs the claim door's decision on `bb:{ns}`, as the claim door does —
        // at a gateway node that hosts this board; a gateway without it passes the call undecided.
        let resource = claim_resource(&bb.cfg.namespace);
        bb.agent.register_door_kind(rpc::rpc_kind(&bb.cfg.namespace, "claim"), mycelium::door::OP_BB_CLAIM, Arc::new(move |_: &[u8]| resource.clone()));
        Ok(bb)
    }

    async fn open(agent: &Arc<GossipAgent>, cfg: &BoardConfig, part: Part) -> Result<Local, BlackboardError> {
        let facts = Arc::new(Facts::new(Arc::clone(&cfg.namespace), cfg.high_watermark, Duration::from_secs(cfg.claim_timeout_secs)));
        let mut driver = DriverConfig::new("blackboard", &*cfg.namespace, part);
        driver.look = cfg.cap_refresh;
        driver.hurry = cfg.hurry;
        driver.start_empty = cfg.start_empty;
        driver.accept_incomplete = cfg.accept_incomplete.clone();
        driver.log = cfg.persist.then(|| LogConfig::new(&cfg.wal_path, format!("blackboard/{}", cfg.namespace)));
        let companion: Arc<Facts> = Arc::clone(&facts);
        let driver = StoreDriver::start(Arc::clone(agent), driver, companion).await.map_err(BlackboardError::Start)?;
        Ok(Local { driver, facts })
    }

    /// This board's namespace.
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

    /// This node's counters. `None` without a store; on a mirror they stand still.
    pub fn stats(&self) -> Option<BoardStats> {
        Some(self.local()?.facts.stats())
    }

    /// Facts that were dropped at this node because another stood under the same id. A board gives no id twice, so this is above 0 only
    /// where a machine was copied while it ran.
    pub fn facts_dropped(&self) -> u64 {
        self.local().map_or(0, |l| l.facts.dropped())
    }

    /// `true` if this node is currently serving as the namespace **primary**.
    pub fn is_primary(&self) -> bool {
        self.local().is_some_and(|l| l.doors() == Doors::Open)
    }

    /// `true` if this node is currently mirroring as a **secondary**.
    pub fn is_secondary(&self) -> bool {
        self.local().is_some_and(|l| matches!(l.doors(), Doors::Shut { why: Stand::Mirror, .. }))
    }

    /// Depth of this node's own store, mirror or primary, without asking anybody. `None` without a store.
    pub fn local_depth(&self) -> Option<BoardDepth> {
        Some(Facts::depth(self.local()?.store()))
    }

    /// Sync the log, off the runtime, after [`BoardConfig::checkpoint_every`] changes.
    pub(crate) fn count_change(&self, at: &Local) {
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

    /// Refuse what the log or the wire cannot carry, before it goes anywhere.
    fn check_size(attributes: &BTreeMap<String, String>, payload: &Bytes) -> Result<(), BlackboardError> {
        rpc::check_attributes(attributes)?;
        let size = Content::size_of(attributes, payload.len());
        if size > LARGEST_BODY { Err(BlackboardError::FactTooLarge { size, limit: LARGEST_BODY }) } else { Ok(()) }
    }

    fn patience(&self) -> Duration {
        self.cfg.cap_refresh * WAIT_LOOKS
    }

    // ── Public API ───────────────────────────────────────────────────────────

    /// Post a fact (Linda `out`) — non-destructive; readable and claimable cluster-wide. Returns its id. Like every call here but
    /// [`depth`](Self::depth) it waits for a primary while there is none.
    pub async fn post(&self, attributes: BTreeMap<String, String>, payload: Bytes) -> Result<ItemId, BlackboardError> {
        Self::check_size(&attributes, &payload)?;
        ask!(self, self.patience(), |local| self.serve_post(&local, Content::new(attributes.clone(), payload.clone())), "post", rpc::enc_post_req(&attributes, &payload), rpc::dec_id_resp)
    }

    pub(crate) fn serve_post(&self, at: &Local, content: Content) -> Result<ItemId, Miss> {
        let id = at.facts.post(at.store(), content)?;
        self.count_change(at);
        Ok(id)
    }

    /// Non-destructive read (Linda `rd`): all facts matching `predicate`.
    pub async fn read(&self, predicate: &Predicate) -> Result<Vec<Fact>, BlackboardError> {
        rpc::check_predicate(predicate)?;
        ask!(self, self.patience(), |local| Ok(local.facts.read(local.open()?, predicate)), "read", rpc::enc_predicate_req(predicate), rpc::dec_facts_resp)
    }

    /// Competitive destructive claim (Linda `in`): claim one fact matching `predicate`, or `None`. The first posted of those that nobody has.
    pub async fn claim(&self, predicate: &Predicate) -> Result<Option<Claimed>, BlackboardError> {
        rpc::check_predicate(predicate)?;
        ask!(self, self.patience(), |local| local.facts.claim(local.store(), predicate), "claim", rpc::enc_predicate_req(predicate), rpc::dec_claim_resp)
    }

    /// [`claim`](Self::claim) through the claim door (adopter-surface Y11): decided under `bb.claim` on `bb:{ns}`, this
    /// node the actor, when an exposure rule selects it — `causal` on the door's own decision record, and nowhere
    /// further. Untouched otherwise. A refusal is [`BlackboardError::Refused`], and nothing was claimed.
    pub async fn claim_in(
        &self,
        predicate: &Predicate,
        causal: &mycelium::causal::CausalFields,
    ) -> Result<Option<Claimed>, BlackboardError> {
        let pass = self
            .agent
            .exposure_door_as_node(mycelium::door::OP_BB_CLAIM, &claim_resource(&self.cfg.namespace), causal, "bb/claim")
            .await
            .map_err(BlackboardError::Refused)?;
        let claimed = self.claim(predicate).await;
        pass.finish(claim_outcome(&claimed)).await;
        claimed
    }

    /// Terminal ack: the claimed fact was consumed. Also taken after the claim's time was up, as long as nobody else has acked the fact. If
    /// another holds it at that moment both did the work: the first ack counts, and the second gets [`NotFound`](BlackboardError::NotFound).
    pub async fn ack(&self, claim: ClaimId) -> Result<(), BlackboardError> {
        ask!(self, self.patience(), |local| self.serve_ack(&local, claim), "ack", rpc::enc_claim_req(claim), rpc::dec_unit_resp)
    }

    pub(crate) fn serve_ack(&self, at: &Local, claim: ClaimId) -> Result<(), Miss> {
        at.facts.ack(at.store(), claim)?;
        self.count_change(at);
        Ok(())
    }

    /// Release: abandon a claim — the fact returns to claimable. [`NotFound`](BlackboardError::NotFound) if the claim is over, also where another has
    /// claimed the fact since.
    pub async fn release(&self, claim: ClaimId) -> Result<(), BlackboardError> {
        ask!(self, self.patience(), |local| local.open().and_then(|store| local.facts.release(store, claim)), "release", rpc::enc_claim_req(claim), rpc::dec_unit_resp)
    }

    /// Live depth of the board (claimable + in-flight). **Does not wait for a primary**: this is what monitors poll, and
    /// [`NoProvider`](BlackboardError::NoProvider) at once is the signal.
    pub async fn depth(&self) -> Result<BoardDepth, BlackboardError> {
        ask!(self, Duration::ZERO, |local| Ok(Facts::depth(local.open()?)), "depth", Bytes::new(), rpc::dec_depth_resp)
    }

    /// Stop this node's store: no more calls are served, its mirrors are sent what they lack, one of them is asked to serve, and
    /// the log is synced.
    pub async fn shutdown(&self) {
        if let Some(local) = self.local() {
            local.driver.stop().await; // meanwhile callers are told whom to ask instead
        }
        self.caller.close();
        let tasks = std::mem::take(&mut *self.tasks.lock());
        for task in tasks {
            task.abort();
            let _ = task.await;
        }
        drop(self.local.write().take());
    }
}

/// Count and log the claims that nobody acked in time.
async fn lapses(ns: Arc<str>, local: Arc<Local>) {
    let mut tick = tokio::time::interval(LAPSE_TICK);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        tick.tick().await;
        for id in local.facts.lapse(local.store()) {
            tracing::warn!(%ns, %id, "blackboard: a claim was not acked in time, and the fact can be claimed again");
        }
    }
}

#[cfg(test)]
mod fact_tests;
