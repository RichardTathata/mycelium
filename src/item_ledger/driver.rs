//! A store on a live node: [`Machine`] with a network, a clock, a log and callers.
//!
//! **One task owns the machine.** Everything that happens comes to it one at a time: a look at the advertisements, a message,
//! an answer, a write that is done, something that a caller changed. It does what the machine says, in that order, and only
//! then takes the next. Callers do not go through it: they use the [`Store`], whose lock holds the ledger, the leases and the
//! doors together, so that a door is shut for all callers at one moment.
//!
//! # What it promises
//!
//! - The machine is told of a change after the store holds it, never before.
//! - The end of this task, however it comes, shuts the doors: a store that nobody drives does not serve.
//! - A write that was under way when the doors shut is reported when it is done, whatever the role is by then.
//! - [`StoreDriver::stop`] shuts the doors, waits for the writes under way, sends the mirrors what they do not have yet, all of
//!   that for [`STOP_MS`] at most, and withdraws the advertisement. The companion is told of the shut doors first, so that no caller waits at a
//!   store that stops; and the node goes on answering for `STILL_MS`, since callers that have not heard of it yet still ask here.
//!
//! # What it does not
//!
//! - That what a caller was told is accepted is on a disk, here or at a mirror. The log is synced about every second.
//! - **That one process runs under a node id.** A second driver of a name is refused on one node. Two processes under one id are two
//!   lives of one node for everybody else, and do not see each other: without logs both serve, and
//!   nothing comes to rest. With a log in one folder the second does not open.

use super::role::advert;
use super::role::{Advert, Claim, Doors, Effect, Input, LAPSE_LOOKS, Machine, Part, Reply, RoleConfig, Sight, Status, Warning, choose};
use super::store::{Stepped, now_ms};
use super::{Conflict, ItemId, Limits, LogConfig, LogError, Opening, Store, Stored, Ticket, wire};
use crate::agent::capability_ops::{entries_of, has_policy, who_may_provide};
use crate::agent::rpc::RpcRequest;
use crate::capability::{CapEntry, Capability, capability_name_problem};
use crate::framing::MAX_FRAME_BYTES;
use crate::{GossipAgent, NodeId, election, sim_seam};
use mycelium_core::kv_persist::HeldKey;
use parking_lot::Mutex;
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;
use tokio::sync::{Notify, mpsc, oneshot, watch};
use tokio::task::JoinHandle;

/// So many of the messages that wait are read before a look that may open the store: a flood of them does not put it off.
const MOST_WAITING: usize = 64;
/// How long a store that stops goes on sending what its mirrors lack.
pub const STOP_MS: u64 = 2_000;
/// How long a store that has stopped still tells its callers to ask another: what was on its way when the advertisement was withdrawn.
const STILL_MS: u64 = 250;
/// After another node is heard, its other entries get this long to arrive before the view is read.
const HEARD_MS: u64 = 100;
/// A node that starts asks its peers for their state again after this long.
const ASK_AGAIN_MS: u64 = 500;
/// See [`DriverConfig::look`].
pub const DEFAULT_LOOK: Duration = Duration::from_secs(3);
/// A store that stops looks this often at how far it is.
const STEP_MS: u64 = 50;
/// Between two rounds of the log's upkeep.
const UPKEEP_MS: u64 = 1_000;
/// A message with its envelope has to fit a frame.
const LARGEST_MESSAGE: usize = MAX_FRAME_BYTES - 32 * 1024;

/// The first hearing is over in two seconds, and a node that starts would first ask for the others' state up to five seconds later.
/// So the driver asks, and again if nobody was heard.
async fn ask_who_is_there(agent: Arc<GossipAgent>, mut shutdown: watch::Receiver<bool>, heard: watch::Receiver<u64>, store: String) {
    let stream = format!("item-store/{store}/ask");
    if !node_runs(&agent, &mut shutdown, &stream).await {
        return;
    }
    for _ in 0..3 {
        agent.ask_bootstrap_for_state();
        tokio::select! { biased;
            _ = is_set(&mut shutdown) => return,
            _ = sim_seam::sleep_ms(&stream, ASK_AGAIN_MS) => {}
        }
        if *heard.borrow() > 0 {
            return;
        }
    }
}

/// The node that serves the store `name` of `namespace`, as far as this node sees: for a caller that holds no store of it. By
/// advertisements that are fresh by the clocks of both, as every capability is resolved, and of nodes that the policy admits.
pub fn who_serves(agent: &GossipAgent, namespace: &str, name: &str) -> Option<NodeId> {
    let fresh = |node: &NodeId, cap: &Capability| agent.capabilities().resolve(&crate::CapFilter::new(namespace, &*cap.name)).iter().any(|(n, _)| n == node);
    which_serves(agent, namespace, name, |node, _, cap, _| fresh(node, cap))
}

/// Of those that say they serve, and that `counts` picks by node, key and stamp, the one to ask.
pub(super) fn which_serves(agent: &GossipAgent, namespace: &str, name: &str, mut counts: impl FnMut(&NodeId, &Arc<str>, &Capability, u64) -> bool) -> Option<NodeId> {
    let serving: Vec<(NodeId, Claim)> = entries_of(&agent.task_ctx.kv_state, namespace, |n| advert::is_of(name, n))
        .into_iter()
        .filter_map(|(node, key, cap, stamp)| cap.filter(|c| advert::serves(c) && counts(&node, &key, c, stamp)).map(|c| (node, c)))
        .filter_map(|(node, cap)| Claim::from_capability(name, &cap).map(|c| (node, c)))
        .collect();
    let serving = who_may_provide(&agent.task_ctx, namespace, &policy_name(name), true, serving, |s| &s.0);
    choose(&ring_of(namespace, name), serving.iter().map(|(n, c)| (n, c))).cloned()
}

/// The name whose policy (`mycelium authority capability-policy`) says who may serve: `{name}.store`. What a store advertises has its life in the name.
fn policy_name(name: &str) -> String {
    format!("{name}{}", advert::SUFFIX)
}

/// Whether the policy of `{namespace}/{name}.store` admits this node. If not, no other node asks or follows its store.
pub fn may_serve(agent: &GossipAgent, namespace: &str, name: &str) -> bool {
    !who_may_provide(&agent.task_ctx, namespace, &policy_name(name), false, vec![agent.node_id()], |n| n).is_empty()
}

/// Of the keys `own` with their stamps, those that nobody has written for longer than `after_ms`. `seen` keeps since when each stands as it is.
fn over(seen: &mut HashMap<Arc<str>, (u64, u64)>, own: Vec<(&Arc<str>, u64)>, now: u64, after_ms: u64) -> Vec<(Arc<str>, u64)> {
    seen.retain(|key, _| own.iter().any(|o| o.0 == key));
    let mut out = Vec::new();
    for (key, stamp) in own {
        let (was, since) = *seen.entry(Arc::clone(key)).or_insert((stamp, now));
        if was != stamp {
            seen.insert(Arc::clone(key), (stamp, now));
        } else if now - since > after_ms {
            out.push((Arc::clone(key), stamp));
        }
    }
    out
}

/// What the stores of one name are ranked by, where nothing else tells them apart.
fn ring_of(namespace: &str, name: &str) -> String {
    format!("{namespace}/{name}.primary")
}

/// A store may be made before its node is started, as one whose routes the gateway is to serve has to be. Until then it has no identity,
/// no peers and nobody to ask, and a store that looked would find itself alone. `false` if the node is shut down instead.
async fn node_runs(agent: &GossipAgent, shutdown: &mut watch::Receiver<bool>, stream: &str) -> bool {
    while !runs(agent) {
        tokio::select! { biased;
            _ = is_set(shutdown) => return false,
            _ = sim_seam::sleep_ms(stream, STEP_MS) => {}
        }
    }
    true
}

/// Started, and with the identity that it is configured to have: without it a link to a peer would be made in the clear.
fn runs(agent: &GossipAgent) -> bool {
    let ctx = &agent.task_ctx;
    #[cfg(feature = "tls")]
    if agent.config.tls.is_some() && ctx.tls.get().is_none() {
        return false;
    }
    ctx.started.load(Ordering::Acquire) && ctx.soft_state_advertised.load(Ordering::Acquire)
}

/// What the companion does with its store's role. **Each is called on the driver's task:** keep them short, and do not wait.
pub trait Companion<B>: Send + Sync + 'static {
    /// The doors have opened or shut. Open: queue [`Store::waiting`], every item that nobody has, in place of what is queued.
    /// Shut: wake the callers that wait, and tell them where to go if that is known.
    fn doors(&self, store: &Store<B>, doors: &Doors);

    /// Changes came from another store: `tickets` are live here now, `ended` were and are done. If the doors are open, queue the
    /// first, and count the second no longer.
    fn arrived(&self, store: &Store<B>, tickets: Vec<Ticket>, ended: Vec<ItemId>);

    /// Of two contents of one item one was dropped here: a result that a caller was told is accepted is lost.
    fn conflicts(&self, _conflicts: Vec<Conflict>) {}

    /// For the companion's own counters: the driver has logged it.
    fn warned(&self, _warning: &Warning) {}
}

#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct DriverConfig {
    /// The companion's capability namespace, e.g. `tuple`.
    pub namespace: String,
    /// The store's name in it, e.g. `orders`: it advertises `tuple/orders.{life}.store`.
    pub name: String,
    pub part: Part,
    /// Between two looks, and the refresh of the advertisement: this store's own, apart from the node's health tick. After a node
    /// died its mirror serves about five of them later. Each node of the fleet is told of each store this often: about 1.4 KB/s for each
    /// store at 3 s, so a fleet with hundreds of stores takes a longer look.
    pub look: Duration,
    /// See [`RoleConfig::hurry`]: 1, but in a test.
    pub hurry: u64,
    /// Without it the store lives as long as the process.
    pub log: Option<LogConfig>,
    /// Serve at once though the store is empty: a new namespace.
    pub start_empty: bool,
    /// See [`RoleConfig::accept_incomplete`].
    pub accept_incomplete: Option<String>,
    pub limits: Limits,
}

impl DriverConfig {
    pub fn new(namespace: impl Into<String>, name: impl Into<String>, part: Part) -> DriverConfig {
        DriverConfig {
            namespace: namespace.into(),
            name: name.into(),
            part,
            look: DEFAULT_LOOK,
            hurry: 1,
            log: None,
            start_empty: false,
            accept_incomplete: None,
            limits: Limits::default(),
        }
    }
}

/// Why a store was not started.
#[derive(Debug)]
#[non_exhaustive]
pub enum StartError {
    /// The namespace and name cannot be advertised.
    Name(&'static str),
    Log(LogError),
    /// The task that read the log did not end.
    Failed,
    /// The node was shut down meanwhile.
    Stopped,
    /// This node drives the store of that name already.
    Runs(String),
}

impl std::fmt::Display for StartError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            StartError::Name(why) => write!(f, "the store's name cannot be used: {why}"),
            StartError::Log(e) => e.fmt(f),
            StartError::Failed => f.write_str("reading the log failed"),
            StartError::Runs(name) => write!(f, "this node drives a store of the name {name} already; a store has one driver on a node"),
            StartError::Stopped => f.write_str("the node was shut down while the log was read"),
        }
    }
}

impl std::error::Error for StartError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        if let StartError::Log(e) = self { Some(e) } else { None }
    }
}

enum Event<B> {
    Reply { call: u64, reply: Option<Box<Reply<B>>> },
    Status(oneshot::Sender<Status>),
    #[cfg(test)]
    Deaf,
    #[cfg(test)]
    Hold(oneshot::Receiver<()>),
}

/// A running store. Dropping it stops the store without waiting for its mirrors: prefer [`stop`](Self::stop).
pub struct StoreDriver<B> {
    store: Arc<Store<B>>,
    opening: Opening,
    doors: watch::Receiver<Doors>,
    events: mpsc::UnboundedSender<Event<B>>,
    stop: watch::Sender<bool>,
    tasks: Mutex<Vec<JoinHandle<()>>>,
}

impl<B> Drop for StoreDriver<B> {
    fn drop(&mut self) {
        for task in self.tasks.get_mut() {
            task.abort(); // the task's own drop shuts the doors and withdraws the advertisement
        }
    }
}

impl<B: Stored + Send + Sync + 'static> StoreDriver<B> {
    /// Open the store and begin to look for its role. While a log is read the node advertises that it is
    /// [`Opening`](super::role::Stand::Opening), so that nobody takes it for a node without a history.
    pub async fn start(agent: Arc<GossipAgent>, config: DriverConfig, companion: Arc<dyn Companion<B>>) -> Result<StoreDriver<B>, StartError> {
        let (node, log) = (agent.node_id().to_string(), config.log.clone());
        Self::start_with(agent, config, companion, move || Store::open(&node, log.as_ref())).await
    }

    /// `open` runs off the runtime.
    pub(super) async fn start_with(
        agent: Arc<GossipAgent>,
        config: DriverConfig,
        companion: Arc<dyn Companion<B>>,
        open: impl FnOnce() -> Result<(Store<B>, Opening), LogError> + Send + 'static,
    ) -> Result<StoreDriver<B>, StartError> {
        if let Some(why) = capability_name_problem(&config.namespace, &config.name) {
            return Err(StartError::Name(why));
        }
        let only = OnlyOne::of(&agent, format!("{}/{}", config.namespace, config.name))?;
        let ctx = Arc::clone(&agent.task_ctx);
        let node = agent.node_id().clone();
        let mine = format!("cap/{node}/");
        // from here on: what this node's own log restored was written before
        let heard = agent.kv().subscribe_prefix_with_predicate("cap/", move |key| !key.starts_with(&mine));
        tokio::spawn(ask_who_is_there(Arc::clone(&agent), ctx.shutdown_tx.subscribe(), heard.clone(), format!("{}/{}", config.namespace, config.name)));
        let message: Arc<str> = format!("{}.{}{}", config.namespace, config.name, advert::SUFFIX).into();
        let requests = agent.service().rpc_rx(Arc::clone(&message));
        // What this node's earlier lives said, read back from its own log or from a peer. By the stamp that it has, whatever
        // clock that was of.
        for (of, key, _, stamp) in entries_of(&ctx.kv_state, &config.namespace, |n| advert::is_of(&config.name, n)) {
            if of == node {
                mycelium_core::ops::kv_delete_held(&ctx.core, key, stamp);
            }
        }
        let mut says = Says { core: Arc::clone(&ctx.core), key: None, namespace: config.namespace.clone(), name: config.name.clone(), look: config.look };

        let (store, opening) = opened(open, &config, &mut says, ctx.shutdown_tx.subscribe()).await?;
        let store = Arc::new(store);
        let wake = Arc::new(Notify::new());
        let look_ms = config.look.as_millis() as u64;
        store.begin_to_drive(Arc::clone(&wake), look_ms);

        let mut role = RoleConfig::new(node.clone(), ring_of(&config.namespace, &config.name), config.part, config.look);
        role.hurry = config.hurry.max(1);
        role.logged = store.log().is_some();
        role.start_empty = config.start_empty;
        role.accept_incomplete = config.accept_incomplete.clone();
        role.limits = config.limits;
        let machine = Machine::new(role.clone(), opening.lost_with.clone(), now_ms());

        let (events, incoming) = mpsc::unbounded_channel();
        let (doors_are, doors) = watch::channel(machine.doors());
        let (stop, stopping) = watch::channel(false);
        let task = Task {
            claim: Claim::opening(false),
            sight: Sight::new(node, look_ms).drift(agent.task_ctx.config.max_clock_drift_ms),
            unread: HashSet::new(),
            policies: Vec::new(),
            old: HashMap::new(),
            _only: only,
            linked: HashSet::new(),
            look_now: false,
            requests: HashMap::new(),
            next_token: 0,
            events: events.clone(),
            doors: doors_are,
            leaves: false,
            #[cfg(test)]
            deaf: false,
            store: Shutting(Arc::clone(&store)),
            agent,
            machine,
            companion,
            says,
            message,
            name: config.name.clone(),
            namespace: config.namespace.clone(),
            look: config.look,
        };
        let upkeep = tokio::spawn(upkeep(Arc::clone(&store), format!("{}/{}", config.namespace, config.name), stopping.clone(), ctx.shutdown_tx.subscribe()));
        let main = tokio::spawn(task.run(incoming, requests, heard, wake, stopping, (role, opening.lost_with.clone())));
        Ok(StoreDriver { store, opening, doors, events, stop, tasks: Mutex::new(vec![main, upkeep]) })
    }

    /// For callers. Each change is refused with [`StoreError::Shut`](super::StoreError::Shut) while this node does not serve.
    pub fn store(&self) -> &Arc<Store<B>> {
        &self.store
    }

    /// What the store was opened with.
    pub fn opening(&self) -> &Opening {
        &self.opening
    }

    /// Whether callers are served here, and where to go if not.
    pub fn doors(&self) -> watch::Receiver<Doors> {
        self.doors.clone()
    }

    /// `None` once the store has stopped.
    pub async fn status(&self) -> Option<Status> {
        let (tell, told) = oneshot::channel();
        self.events.send(Event::Status(tell)).ok()?;
        told.await.ok()
    }

    /// From here on no message is answered, and the node is seen as before.
    #[cfg(test)]
    pub(super) fn deafen(&self) {
        let _ = self.events.send(Event::Deaf);
    }

    /// The task does nothing until what this returns is dropped: what comes meanwhile waits.
    #[cfg(test)]
    pub(super) fn hold(&self) -> oneshot::Sender<()> {
        let (go_on, held) = oneshot::channel();
        let _ = self.events.send(Event::Hold(held));
        go_on
    }

    /// Shut the doors, send the mirrors what they lack, withdraw the advertisement and sync the log. A second call does nothing.
    pub async fn stop(&self) {
        self.store.stop();
        let _ = self.stop.send(true);
        let tasks = std::mem::take(&mut *self.tasks.lock());
        let first = !tasks.is_empty();
        for task in tasks {
            let _ = task.await;
        }
        let store = Arc::clone(&self.store);
        let _ = tokio::task::spawn_blocking(move || {
            if let Err(e) = store.maintain() {
                tracing::error!(error = %e, "item store: the log could not be synced as the store stopped");
            }
        })
        .await;
        if first {
            sim_seam::sleep_ms("item-store/stopped", STILL_MS).await;
        }
    }
}

/// Open the store off the runtime, and say so at each refresh.
async fn opened<B: Stored + Send + 'static>(
    open: impl FnOnce() -> Result<(Store<B>, Opening), LogError> + Send + 'static,
    config: &DriverConfig,
    says: &mut Says,
    mut shutdown: watch::Receiver<bool>,
) -> Result<(Store<B>, Opening), StartError> {
    let mut opened = tokio::task::spawn_blocking(open);
    let mut refresh = sim_seam::interval_ms(format!("item-store/{}/{}/opening", config.namespace, config.name), config.look.as_millis() as u64, tokio::time::MissedTickBehavior::Skip);
    loop {
        tokio::select! { biased;
            _ = is_set(&mut shutdown) => return Err(StartError::Stopped),
            done = &mut opened => return done.map_err(|_| StartError::Failed)?.map_err(StartError::Log),
            _ = refresh.tick() => says.claim(&Claim::opening(config.part == Part::Primary)),
        }
    }
}

/// The log's upkeep: beside the machine, since a rewrite may take long. [`StoreDriver::stop`] syncs by itself; where only the node
/// is shut down, this does it for the last time.
async fn upkeep<B: Stored + Send + Sync + 'static>(store: Arc<Store<B>>, name: String, mut stopping: watch::Receiver<bool>, mut shutdown: watch::Receiver<bool>) {
    if store.log().is_none() {
        return;
    }
    let mut every = sim_seam::interval_ms(format!("item-store/{name}/upkeep"), UPKEEP_MS, tokio::time::MissedTickBehavior::Skip);
    let mut last = false;
    while !last {
        tokio::select! { biased;
            _ = is_set(&mut shutdown) => last = true,
            _ = is_set(&mut stopping) => return,
            _ = every.tick() => {}
        }
        let store = Arc::clone(&store);
        match tokio::task::spawn_blocking(move || store.maintain()).await {
            Ok(Ok(did)) => {
                if let Some(error) = did.sync_failed {
                    tracing::error!(store = %name, %error, "item store: a sync failed, and a rewrite made up for it; look at the disk");
                }
            }
            Ok(Err(error)) => tracing::error!(store = %name, %error, "item store: the log takes no changes until it can be rewritten"),
            Err(_) => return,
        }
    }
}

/// Ends when `flag` is set, or can no longer be.
async fn is_set(flag: &mut watch::Receiver<bool>) {
    let _ = flag.wait_for(|set| *set).await;
}

/// This node's advertisement. Withdrawn when it is dropped.
struct Says {
    core: Arc<mycelium_core::CoreCtx>,
    /// The key of the present life, and that life.
    key: Option<(Option<super::Term>, HeldKey)>,
    namespace: String,
    name: String,
    look: Duration,
}

impl Says {
    /// A new life begins with a key of its own, and the one before is withdrawn after that: this node is never out of sight.
    fn claim(&mut self, claim: &Claim) {
        let entry = CapEntry { capability: claim.to_capability(&self.namespace, &self.name), refresh_interval_ms: self.look.as_millis() as u64 };
        if let Some((_, key)) = self.key.as_ref().filter(|(term, _)| *term == claim.term) {
            key.reassert(entry.encode());
            return;
        }
        let key = format!("cap/{}/{}/{}", self.core.node_id, self.namespace, advert::name_of(&self.name, claim.term));
        let key = HeldKey::register(&self.core, key.into());
        key.reassert(entry.encode());
        self.key = Some((claim.term, key)); // the one before is withdrawn as it is dropped
    }
}

/// A store that nobody drives does not serve: also when the task that drives it panics.
struct Shutting<B: Stored>(Arc<Store<B>>);

impl<B: Stored> Drop for Shutting<B> {
    fn drop(&mut self) {
        self.0.stop();
    }
}

/// The mark that this node drives a store, for as long as the driver's task is there.
struct OnlyOne(Arc<papaya::HashMap<String, ()>>, String);

impl OnlyOne {
    fn of(agent: &GossipAgent, name: String) -> Result<OnlyOne, StartError> {
        match agent.driven_stores.pin().try_insert(name.clone(), ()) {
            Ok(_) => Ok(OnlyOne(Arc::clone(&agent.driven_stores), name)),
            Err(_) => Err(StartError::Runs(name)),
        }
    }
}

impl Drop for OnlyOne {
    fn drop(&mut self) {
        self.0.pin().remove(&self.1);
    }
}

struct Task<B: Stored> {
    _only: OnlyOne,
    /// What this node has said under other names than the present one: the stamp, and when it was first seen so.
    old: HashMap<Arc<str>, (u64, u64)>,
    agent: Arc<GossipAgent>,
    store: Shutting<B>,
    machine: Machine<B>,
    /// What the machine said of itself after the last step.
    claim: Claim,
    sight: Sight,
    /// Nodes whose advertisement could not be read: each logged once.
    unread: HashSet<NodeId>,
    /// What was said of the policies: each once, until it is so no longer.
    policies: Vec<Warning>,
    companion: Arc<dyn Companion<B>>,
    says: Says,
    message: Arc<str>,
    namespace: String,
    name: String,
    look: Duration,
    /// Nodes to which this task keeps a direct link: a message that is relayed may come too late for its answer.
    linked: HashSet<NodeId>,
    /// The machine asked for a look.
    look_now: bool,
    /// Requests that have no answer yet.
    requests: HashMap<u64, RpcRequest>,
    next_token: u64,
    events: mpsc::UnboundedSender<Event<B>>,
    doors: watch::Sender<Doors>,
    /// The store stops: to its callers the doors are shut, whatever the role says.
    leaves: bool,
    #[cfg(test)]
    deaf: bool,
}

impl<B: Stored + Send + Sync + 'static> Task<B> {
    async fn run(
        mut self,
        mut events: mpsc::UnboundedReceiver<Event<B>>,
        mut requests: crate::agent::rpc::RpcRequestRx,
        mut heard: watch::Receiver<u64>,
        wake: Arc<Notify>,
        mut stopping: watch::Receiver<bool>,
        (role, lost_with): (RoleConfig, Option<String>),
    ) {
        let mut node_stops = self.agent.task_ctx.shutdown_tx.subscribe();
        let stream = format!("item-store/{}/{}", self.namespace, self.name);
        let once = format!("{stream}/once");
        if !runs(&self.agent) {
            let runs = tokio::select! { biased;
                _ = is_set(&mut stopping) => false,
                runs = node_runs(&self.agent, &mut node_stops, &once) => runs,
            };
            if !runs {
                return self.store.0.stop();
            }
            self.machine = Machine::new(role, lost_with, now_ms()); // its times count from here
        }
        #[cfg(feature = "tls")]
        if let Some(fleet) = self.agent.fleet_id() {
            tracing::info!(store = %self.message, %fleet, "item store: it runs in this fleet; its log names one only if it was opened with one");
        }
        let mut looks = sim_seam::interval_ms(stream, self.look.as_millis() as u64, tokio::time::MissedTickBehavior::Skip);
        let first = self.store.0.step(&mut self.machine, None);
        self.claim = first.claim;
        self.says.claim(&self.claim); // the first look has to find it
        // one more look than is due: a while after somebody is heard, or when the first hearing ends
        let mut extra = self.machine.look_at_ms();
        let mut hearing = extra.is_some();
        let mut leave_by = None;
        let mut said = false;
        loop {
            if let Some(by) = leave_by {
                // callers are shut out, and what they were still writing is in: from then on nothing changes here
                let begins = !said && self.store.0.under_way() == 0;
                said |= begins;
                let step = self.store.0.step(&mut self.machine, begins.then_some(Input::Stop));
                self.perform(step).await;
                if (said && self.machine.has_left()) || now_ms() >= by {
                    if self.machine.unsent() > 0 {
                        tracing::warn!(store = %self.message, unsent = self.machine.unsent(), "item store: it stops, and a mirror lacks changes that callers were told are accepted; they are in this node's log, if it keeps one");
                    }
                    break;
                }
            }
            if std::mem::take(&mut self.look_now) && leave_by.is_none() {
                // what has come and was not read yet: one of them may say that it serves
                for _ in 0..MOST_WAITING {
                    let waits = tokio::select! { biased; request = requests.recv() => request, _ = std::future::ready(()) => None };
                    let Some(request) = waits else { break };
                    self.request(request).await;
                }
                self.look(&heard).await;
                continue;
            }
            hearing = hearing && self.machine.look_at_ms().is_some();
            let due = leave_by.map(|by| by.min(now_ms() + STEP_MS)).or(extra.filter(|_| hearing));
            let wait = due.map_or(u64::MAX, |at| at.saturating_sub(now_ms()));
            tokio::select! { biased;
                _ = is_set(&mut node_stops) => break,
                _ = is_set(&mut stopping), if leave_by.is_none() => {
                    leave_by = Some(now_ms() + STOP_MS);
                    self.shut();
                }
                _ = looks.tick() => self.look(&heard).await,
                _ = sim_seam::sleep_ms(&once, wait), if due.is_some() => {
                    if leave_by.is_none() {
                        // the end of the hearing is looked at once: from then on the ordinary looks go on
                        let end = self.machine.look_at_ms();
                        extra = end.filter(|end| *end > now_ms());
                        self.look(&heard).await;
                    }
                }
                changed = heard.changed(), if hearing => match changed {
                    Ok(()) => extra = Some(extra.unwrap_or(u64::MAX).min(now_ms() + HEARD_MS)),
                    Err(_) => hearing = false,
                },
                Some(event) = events.recv() => self.event(event).await,
                _ = wake.notified() => {
                    let step = self.store.0.step(&mut self.machine, None);
                    self.perform(step).await;
                }
                Some(request) = requests.recv() => self.request(request).await,
            }
        }
        self.unlink(&[]);
        self.store.0.stop();
        self.shut();
        let Task { says, .. } = self;
        if let Some((_, key)) = says.key {
            key.withdraw().await;
        }
    }

    /// Nobody waits at a store that stops. The machine does not say so: its role goes on until the mirrors have what they need.
    fn shut(&mut self) {
        if !std::mem::replace(&mut self.leaves, true) {
            self.tell(Doors::Shut { why: self.claim.stand, ask_instead: None });
        }
    }

    fn tell(&self, doors: Doors) {
        self.companion.doors(&self.store.0, &doors);
        self.doors.send_replace(doors);
    }

    async fn give(&mut self, input: Input<B>) {
        let step = self.store.0.step(&mut self.machine, Some(input));
        self.perform(step).await;
    }

    /// What an earlier life of this node said stays at its peers, and comes back from there: as the store starts nobody has been heard
    /// yet. **Only what nobody writes any more is removed**, by this node's own clock and for as long as an advertisement counts. An
    /// earlier life is not told by its term: that one is higher if the clock was set back.
    fn remove_what_is_over(&mut self, entries: &[(NodeId, Arc<str>, Option<Capability>, u64)]) {
        let present = format!("/{}", advert::name_of(&self.name, self.claim.term));
        let own = entries.iter().filter(|e| e.0 == *self.agent.node_id() && !e.1.ends_with(&present)).map(|e| (&e.1, e.3)).collect();
        for (key, stamp) in over(&mut self.old, own, now_ms(), LAPSE_LOOKS * self.look.as_millis() as u64) {
            mycelium_core::ops::kv_delete_held(&self.agent.task_ctx.core, key, stamp);
        }
    }

    /// The advertisements of nodes that may serve this store, and this node's own in any case.
    fn admitted(&mut self, adverts: Vec<Advert>) -> Vec<Advert> {
        let (ctx, me, name) = (&self.agent.task_ctx, self.agent.node_id(), policy_name(&self.name));
        let (own, others): (Vec<Advert>, Vec<Advert>) = adverts.into_iter().partition(|a| a.node == *me);
        let mut admitted = who_may_provide(ctx, &self.namespace, &name, false, others, |a| &a.node);
        admitted.extend(own);
        let mut so = Vec::new();
        if has_policy(ctx, &self.namespace, &name) {
            so.extend((!may_serve(&self.agent, &self.namespace, &self.name)).then_some(Warning::MayNotServe));
        } else {
            let old = ["primary", "secondary", "candidate"].map(|role| format!("{}.{role}", self.name));
            so.extend(old.into_iter().filter(|n| has_policy(ctx, &self.namespace, n)).map(|on| Warning::OldPolicy { on }));
        }
        for warning in so.iter().filter(|w| !self.policies.contains(w)) {
            tracing::warn!(store = %self.message, policy = %format!("{}/{name}", self.namespace), ?warning, "item store: a policy on who may serve");
            self.companion.warned(warning);
        }
        self.policies = so;
        admitted
    }

    async fn look(&mut self, heard: &watch::Receiver<u64>) {
        let mut adverts = Vec::new();
        let entries = entries_of(&self.agent.task_ctx.kv_state, &self.namespace, |n| advert::is_of(&self.name, n));
        self.remove_what_is_over(&entries);
        for (node, _, cap, stamp) in entries {
            match cap.as_ref().and_then(|cap| Claim::from_capability(&self.name, cap)) {
                Some(claim) => adverts.push(Advert { node, stamp, claim }),
                None => {
                    if self.unread.insert(node.clone()) {
                        tracing::warn!(store = %self.message, %node, "item store: the advertisement of a node cannot be read, and that node is not seen; is it another version?");
                    }
                }
            }
        }
        let adverts = self.admitted(adverts);
        // A mirror and its primary, both ways: an answer goes over a link of its own.
        let me = self.agent.node_id();
        let near = |a: &Advert| a.node != *me && (a.claim.follows.as_ref() == Some(me) || self.claim.follows.as_ref() == Some(&a.node));
        let near: Vec<NodeId> = adverts.iter().filter(|a| near(a)).map(|a| a.node.clone()).collect();
        self.unlink(&near);
        near.iter().for_each(|node| self.link(node));
        let alone = !election::has_peers(&self.agent);
        let settle_ms = election::settle(&self.agent, self.look).as_millis() as u64;
        let mut look = self.sight.look(adverts, self.claim.term, alone, settle_ms, now_ms());
        look.heard |= *heard.borrow() > 0;
        self.give(Input::Look(look)).await;
        self.says.claim(&self.claim);
    }

    async fn event(&mut self, event: Event<B>) {
        match event {
            Event::Reply { call, reply } => self.give(Input::Reply { call, reply: reply.map(|r| *r) }).await,
            Event::Status(tell) => {
                let _ = tell.send(self.store.0.status(&self.machine));
            }
            #[cfg(test)]
            Event::Deaf => self.deaf = true,
            #[cfg(test)]
            Event::Hold(held) => {
                let _ = held.await;
            }
        }
    }

    async fn request(&mut self, request: RpcRequest) {
        #[cfg(test)]
        if self.deaf {
            return;
        }
        // one that cannot be read gets no answer: its sender asks again for less, and is told so by its own log
        let Some(read) = wire::read_request(&request.payload()) else {
            tracing::warn!(store = %self.message, from = %request.sender(), "item store: a message could not be read");
            return;
        };
        self.next_token += 1;
        let (token, from) = (self.next_token, request.sender().clone());
        self.requests.insert(token, request);
        self.give(Input::Request { token, from, request: read }).await;
    }

    /// Do what the machine said, in its order; and what it says to the writes among that.
    async fn perform(&mut self, step: Stepped<B>) {
        self.claim = step.claim;
        let mut todo = VecDeque::from(step.effects);
        while let Some(effect) = todo.pop_front() {
            match effect {
                Effect::Send { call, to, request, wait_ms } => {
                    if !self.linked.contains(&to) {
                        self.link(&to);
                    }
                    self.send(call, to, wire::request(&request), wait_ms);
                }
                Effect::Answer { token, reply } => {
                    let Some(request) = self.requests.remove(&token) else { continue };
                    match wire::reply(&reply) {
                        Ok(bytes) if bytes.len() <= LARGEST_MESSAGE => self.agent.service().rpc_respond(&request, bytes),
                        _ => tracing::error!(store = %self.message, to = %request.sender(), "item store: an answer does not fit a message"),
                    }
                }
                Effect::Write { write, changes } => {
                    let ok = self.write(changes).await;
                    let step = self.store.0.step(&mut self.machine, Some(Input::Written { write, ok }));
                    self.claim = step.claim;
                    todo.extend(step.effects);
                }
                Effect::MadeWhole => {
                    let store = Arc::clone(&self.store.0);
                    let done = tokio::task::spawn_blocking(move || store.log().map_or(Ok(()), |log| log.made_whole())).await;
                    if let Ok(Err(error)) = done {
                        tracing::warn!(store = %self.message, %error, "item store: the log could not be told that its history is whole again");
                    }
                }
                Effect::Advertise => self.says.claim(&self.claim),
                Effect::Look => self.look_now = true,
                Effect::Doors(Doors::Open) if self.leaves => {}
                Effect::Doors(doors) => self.tell(doors),
                Effect::Warn(warning) => {
                    tracing::warn!(store = %self.message, ?warning, "item store");
                    self.companion.warned(&warning);
                }
                // the store does these itself, in the step
                Effect::NewTerm | Effect::Lease(_) => {}
            }
        }
    }

    /// Keep a direct link to `to`, and keep it warm: a writer that is idle closes, and the next message would pay for the
    /// connection out of its own time.
    fn link(&mut self, to: &NodeId) {
        if !self.agent.pinned_peers.pin().contains_key(to) {
            self.linked.insert(to.clone());
        }
        self.agent.connect_peer(to.clone());
    }

    /// Give up the links that this task made and does not need. One that somebody else asked for was never ours.
    fn unlink(&mut self, needed: &[NodeId]) {
        let agent = &self.agent;
        self.linked.retain(|node| {
            let keep = needed.contains(node);
            if !keep {
                agent.disconnect_peer(node);
            }
            keep
        });
    }

    /// A node that may not serve this store is not asked either: a mirror would stay with such a primary for as long as that one answers.
    fn send(&self, call: u64, to: NodeId, request: Result<Vec<u8>, super::TooLong>, wait_ms: u64) {
        if who_may_provide(&self.agent.task_ctx, &self.namespace, &policy_name(&self.name), false, vec![&to], |n| n).is_empty() {
            let _ = self.events.send(Event::Reply { call, reply: None });
            return;
        }
        let (events, service, message) = (self.events.clone(), self.agent.service(), Arc::clone(&self.message));
        let bytes = match request {
            Ok(bytes) if bytes.len() <= LARGEST_MESSAGE => bytes,
            _ => {
                tracing::error!(store = %message, %to, "item store: a request does not fit a message");
                let _ = events.send(Event::Reply { call, reply: None });
                return;
            }
        };
        self.agent.task_ctx.spawn_task(async move {
            let answer = service.rpc_call_when_free(to, message, bytes, Duration::from_millis(wait_ms)).await;
            let reply = answer.ok().and_then(|bytes| wire::read_reply(&bytes)).map(Box::new);
            let _ = events.send(Event::Reply { call, reply });
        });
    }

    /// Log and apply, all or none.
    async fn write(&self, changes: Vec<super::Change<B>>) -> bool {
        let store = Arc::clone(&self.store.0);
        let taken = if store.log().is_some() { tokio::task::spawn_blocking(move || store.carry(changes)).await.ok() } else { Some(store.carry(changes)) };
        match taken {
            Some(Ok(taken)) => {
                if !taken.conflicts.is_empty() {
                    tracing::error!(store = %self.message, conflicts = ?taken.conflicts, "item store: two contents of an item met, and one was dropped");
                    self.companion.conflicts(taken.conflicts);
                }
                if !taken.tickets.is_empty() || !taken.ended.is_empty() {
                    self.companion.arrived(&self.store.0, taken.tickets, taken.ended);
                }
                true
            }
            Some(Err(error)) => {
                tracing::warn!(store = %self.message, %error, "item store: changes from another node were not taken");
                false
            }
            None => false,
        }
    }
}

#[cfg(test)]
mod old_keys {
    use super::*;

    #[test]
    fn a_key_goes_when_nobody_has_written_it_for_long_enough() {
        let (mut seen, a, b): (_, Arc<str>, Arc<str>) = (HashMap::new(), "a".into(), "b".into());
        assert!(over(&mut seen, vec![(&a, 1), (&b, 1)], 100, 10).is_empty(), "seen for the first time");
        assert!(over(&mut seen, vec![(&a, 1), (&b, 2)], 110, 10).is_empty(), "not long enough, and the other was written");
        assert_eq!(over(&mut seen, vec![(&a, 1), (&b, 2)], 111, 10), [(Arc::clone(&a), 1)]);
        assert!(over(&mut seen, vec![(&a, 3)], 112, 10).is_empty(), "written again after all");
        assert_eq!(over(&mut seen, vec![(&a, 3), (&b, 2)], 130, 10), [(a, 3)], "one that was gone counts anew");
    }
}
