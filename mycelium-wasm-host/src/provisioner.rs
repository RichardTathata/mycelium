//! The **provisioner** — the app-layer loop that *closes* the autonomic loop (M15 item 4):
//! watch demand → resolve unmet requirements against the installable catalog → dispatch to the
//! matching [`ArtifactRuntime`] (pull + verify + install) → advertise, so demand is relieved.
//!
//! **Core Principle 1 (no coordinator).** This is a regular agent built on Mycelium's public API,
//! **not** a substrate mechanism. The library never auto-provisions; the agency to pull-and-run is
//! the node's own local choice. No coordinator assigns provisioning duty — every node runs its own
//! provisioner, each independently observes demand and **self-elects** (probabilistically, to damp
//! the thundering herd; any over-provisioning self-corrects when a future governor sheds providers
//! over `max`). This generalises `demand.rs`'s "the library never auto-advertises" stance.
//!
//! **Kind dispatch (`docs/design/artifact-library.md` §4).** The convergence loops here are
//! kind-agnostic — they reason about capabilities, demand, and provider counts. *How* an artifact
//! becomes live is the registered [`ArtifactRuntime`]'s business: `WasmComponent` instantiates in
//! the sandboxed host, `Blob` places bytes for a node-local runtime. A node without a runtime for
//! an entry's kind (or whose install budget the entry exceeds) silently never self-elects for it —
//! **eligibility is node-local truth** — and a tripwire counter records the skip (detection, not
//! prevention). Installs run as **background tasks against an `Installing` reservation**, so a
//! multi-GB pull never blocks the provision tick and a round never double-starts an artifact.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use mycelium::control::ledger::RightsLedger;
use mycelium::mandate::PrincipalId;
use mycelium::decision::{DecisionSink, InputSnapshot, OutcomeKind, Provenance};
use mycelium::sig::KeyId;
use mycelium::{CapFilter, CapValue, Capability, CapabilityReg, GossipAgent};

use crate::artifact::{ArtifactId, ArtifactKind, ArtifactSource};
use crate::catalog::{
    key_name, AcceptanceStanding, InstallableCatalog, InstallableEntry, PublisherBindings, PublisherStanding, ResourceRequirements,
};
use crate::host::WasmHost;
use crate::resources::{ResourceProbe, SystemResourceProbe};
use crate::runtime::{
    ArtifactRuntime, FuelPolicy, Installed, InvocationLog, InvocationRecord, ProgressFn, RuntimeCtx,
    WasmComponentRuntime,
};

/// How often a provisioned capability re-asserts its `cap/` advertisement.
const ADVERTISE_INTERVAL: Duration = Duration::from_secs(5);

/// The longest one install may run before it fails and frees its name (ER4-F1): an hour, by default. Long enough
/// for a multi-gigabyte pull on a slow link; short enough that a pull which never resolves — a source that accepted
/// the connection and stopped — does not hold `{ns}/{name}` on this node until it restarts. Set it with
/// [`Provisioner::set_install_deadline`], or a stem's `[hosts].install_deadline_secs`.
pub const DEFAULT_INSTALL_DEADLINE: Duration = Duration::from_secs(3_600);

/// The timer stream the install deadline sleeps on (`mycelium_core::sim_seam`), so a recorded run replays.
const INSTALL_DEADLINE_STREAM: &str = "wasm_host.install_deadline";

/// One hosted artifact's node-level lifecycle state.
enum HostedState {
    /// A background install task is in flight — the reservation that prevents a later round
    /// double-starting the same artifact. The token identifies *which* task, so a
    /// withdraw-then-reinstall never lets a stale task's completion clobber the newer install.
    /// `reserved` carries the entry's declared requirements so concurrent eligibility checks
    /// see resources already spoken for (two 3 GB models must not both pass a 5 GB-free check).
    /// `loading` is the install's `{ns}/loading` tier, held here so a shutdown or a withdraw can end it while
    /// the pull runs (ER5 review, finding 1). `serves` is the capability the install will advertise —
    /// `(namespace, name)`, `{name}.shadow` in the shadow lane — held from the reservation on, so one name has one
    /// build per provisioner (ER4, R12-01; [`name_holder`]).
    Installing { token: u64, reserved: ResourceRequirements, loading: Loading, serves: (Arc<str>, Arc<str>) },
    /// Installed, advertised, serving. (Its real consumption — placed bytes on disk, activated
    /// memory — is visible to the probe directly, so no virtual accounting is kept.)
    Live(LiveHosted),
}

impl HostedState {
    /// The capability this entry serves, `(namespace, name)` as advertised (a shadow's is `{name}.shadow`): the
    /// reservation's `serves`, or what the live install advertises.
    fn serves(&self) -> (&str, &str) {
        match self {
            HostedState::Installing { serves, .. } => (serves.0.as_ref(), serves.1.as_ref()),
            HostedState::Live(live) => (live.provides.namespace.as_ref(), live.provides.name.as_ref()),
        }
    }
}

/// Which artifact holds the capability name `(ns, name)` on this provisioner — reserved or live — if any (ER4,
/// R12-01). Called with row 21 held: a scan of the map inside the caller's one acquisition, so a check and the
/// insert after it are atomic. The name frees wherever the entry leaves the map — a withdraw, a shed, a probe
/// failure, a failed install, a shutdown — with no release code of its own.
fn name_holder(map: &HashMap<ArtifactId, HostedState>, ns: &str, name: &str) -> Option<ArtifactId> {
    map.iter().find_map(|(artifact, state)| (state.serves() == (ns, name)).then_some(*artifact))
}

/// The failed-install removal (lock-order row 21): drop `artifact`'s reservation if it is still this install's —
/// `Installing` under `token` — which frees the name it held. A withdrawn or superseded reservation, or one already
/// live, is left alone. One hold; the removed entry is dropped after it.
fn release_reservation(hosted: &Mutex<Hosted>, artifact: &ArtifactId, token: u64) -> bool {
    let removed = {
        let mut hosted = hosted.lock().unwrap_or_else(|e| e.into_inner());
        let ours = matches!(hosted.map.get(artifact), Some(HostedState::Installing { token: t, .. }) if *t == token);
        if ours { hosted.map.remove(artifact) } else { None }
    };
    removed.is_some()
}

/// Releases an install's reservation however its task ends (ER4-F2). On every ordinary path the task has already
/// made the entry `Live`, handed it back, or released it, and this finds nothing of its own; on a panic outside
/// `spawn_blocking` (where tokio catches it and drops the task's future) the entry would otherwise stay `Installing`
/// and hold its name until restart. Dropping it stops the loading tier and releases the reservation (token-ours
/// only). It records nothing: a dropped future is also what a runtime shutdown leaves, so the cause is read where it
/// is observed — the task's `JoinHandle` ([`watch_install_task`]; E1 review, ADV-1).
struct InstallTaskGuard {
    hosted:   Arc<Mutex<Hosted>>,
    artifact: ArtifactId,
    token:    u64,
    loading:  Loading,
}

impl Drop for InstallTaskGuard {
    fn drop(&mut self) {
        stop_loading(&self.loading); // row 22 alone, before row 21
        release_reservation(&self.hosted, &self.artifact, self.token);
    }
}

/// Await an install task and record a panic only when tokio reports one (`JoinError::is_panic`): `prov.install`
/// `panicked`, `mycelium_artifact_installs_failed_total{stage="panicked"}`. The node records only a cause it observed:
/// at a runtime shutdown this watcher is dropped with the task, and nothing is written (E1 review, ADV-1).
///
/// Every resolution — success, failure, deadline, panic — then wakes `Provisioner::installs_resolved`'s waiters (a test seam), so a
/// caller waits on the install's own resolution, not on a count of rounds.
fn watch_install_task(
    task: tokio::task::JoinHandle<()>,
    trace: Option<Arc<Trace>>,
    trigger: String,
    target: String,
    resolved: Arc<tokio::sync::Notify>,
) {
    tokio::spawn(async move {
        if let Err(e) = task.await
            && e.is_panic()
        {
            metrics::counter!("mycelium_artifact_installs_failed_total", "stage" => "panicked").increment(1);
            tracing::warn!(target = %target, "provisioning failed: the install task panicked — its reservation and name are released");
            if let Some(t) = &trace {
                t.record("prov.install", trigger, OutcomeKind::Refusal, "panicked", target, Vec::new(), None);
            }
        }
        resolved.notify_waiters();
    });
}

/// An in-flight install's `{ns}/loading` tier (lock-order row 22): the last step advertised, its registration,
/// and whether the tier has been stopped. Once stopped — by a shutdown or a withdraw of the install, or by its
/// resolving — nothing is advertised again, so a pull that runs on after a stop says nothing.
struct LoadingTier {
    step:    u64,
    reg:     Option<CapabilityReg>,
    stopped: bool,
}

type Loading = Arc<Mutex<LoadingTier>>;

fn new_loading() -> Loading {
    Arc::new(Mutex::new(LoadingTier { step: u64::MAX, reg: None, stopped: false }))
}

/// End a loading tier: withdraw its advertisement and advertise no further step. Takes row 22 alone — a caller
/// holding row 21 releases it first.
fn stop_loading(loading: &Loading) {
    let mut tier = loading.lock().unwrap_or_else(|e| e.into_inner());
    tier.stopped = true;
    tier.reg.take(); // signals the advertisement's task to tombstone it
}

/// What the provisioner's one lock holds (lock-order row 21): every hosted artifact's state, and whether
/// the provisioner has shut down. `closed` sits under the same lock as the map so an install's completion
/// decides *advertise and go live* or *retire* in the hold where a shutdown would take the map (ER5).
#[derive(Default)]
struct Hosted {
    /// Set once, by [`Provisioner::shutdown`] or the drop: nothing is reserved or made live after it.
    closed: bool,
    map:    HashMap<ArtifactId, HostedState>,
}

/// The provisioner's **install rights** (item 4 PR 4c, `docs/design/adaptive-stability.md` §4, §9):
/// a hard bound on how many artifacts this node may have reserved-or-live at once, backed by the
/// rights ledger rather than by a self-imposed budget. Each install consumes one unit of `resource`
/// while it is `Installing` or `Live` — a unit in flight is as consumed as one serving — and an
/// install is refused, and the refusal **recorded**, when the node holds too few. The ledger is the
/// allocator's record; the provisioner never allocates to itself.
///
/// The head (`rights/head/{holder}`) is republished after every ledger event the provisioner
/// causes, signed with `signing_key` for the node's fleet when one was given — without a key, or on a node with no `[tls]`,
/// which is in no fleet, the head goes out unsigned, and a reader must treat it as a claim without proof.
pub struct InstallRights {
    /// Shared with the tasks that record refusals and publish the head. Lock-order table row 37:
    /// `try_lock` on the admission path (never blocking `provision_round`), `lock().await` in
    /// spawned tasks; never held while `hosted` (row 21) is.
    pub(crate) ledger: Arc<tokio::sync::Mutex<RightsLedger>>,
    pub(crate) holder: PrincipalId,
    pub(crate) resource: String,
    signing_key: Option<mycelium::sig::SecretKey>,
    /// Whether it was said that a head goes out unsigned although a key was given.
    said_unsigned: AtomicBool,
    /// Tripwire: installs refused because the node held too few units (or the ledger was busy) —
    /// under `EnforceAllocated`, the only profile that enforces a rights-backed bound (ADR §7).
    refusals: AtomicU64,
    /// Tripwire: installs that **would** have been refused under `EnforceAllocated` and were admitted
    /// because the node's profile does not enforce Tier C — the number to watch before opting in.
    would_refuse: AtomicU64,
}

impl InstallRights {
    /// Publish the holder's current head into `rights/head/{holder}`, signed when a key is held.
    fn publish_head(&self, agent: &GossipAgent, ledger: &RightsLedger) {
        let head = ledger.head(&self.holder);
        let signed = match (&self.signing_key, agent.fleet_id()) {
            (Some(key), Some(fleet)) => head.clone().sign(key, fleet).ok(),
            (Some(_), None) => {
                if !self.said_unsigned.swap(true, Ordering::Relaxed) {
                    tracing::warn!(
                        holder = %self.holder,
                        "the rights head goes out unsigned: this node has no [tls] identity, so it is in no fleet to sign for"
                    );
                }
                None
            }
            (None, _) => None,
        };
        let key = format!("{}{}", mycelium::signal::kv_ns::RIGHTS_HEAD, self.holder);
        let _ = agent.kv().set(key.as_str(), signed.unwrap_or_else(|| head.unsigned()).encode());
    }
}

/// A capability this node has provisioned and is now hosting: the advertisement registration
/// (dropping it tombstones the `cap/` entry) plus the runtime's lifecycle handle.
struct LiveHosted {
    _cap:      CapabilityReg,
    installed: Box<dyn Installed>,
    /// What this install advertises — read by the shed to find what it can withdraw for a band, from
    /// the install itself rather than a catalogue that may have moved on.
    provides:  Capability,
    /// D20: loaded into the shadow lane — advertised as `{ns}/{name}.shadow`, so no filter for
    /// `{ns}/{name}` ever resolves it and no call for the incumbent ever reaches it.
    shadow:    bool,
}

/// SR7: why [`Provisioner::require_provenance`] or [`Provisioner::require_reviewers`] refused a call. A node's trust list
/// is a promise fixed for the life of its process, as a stem's already is: once the provisioner has run its first
/// [`provision_round`](Provisioner::provision_round), a call is refused by name and the list it holds is unchanged. A
/// change of list is a new `Provisioner` — in process, with an availability gap while it re-installs, or on restart —
/// which re-decides what is hosted against the new list
/// (`deprecations.md` §238).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum TrustListError {
    /// The provisioner has run a round: its list — `setter` names which — is fixed.
    #[non_exhaustive]
    FixedAfterFirstRound {
        /// The setter refused: `"require_provenance"`, `"require_reviewers"` or `"bind_publishers"` (SR5).
        setter: &'static str,
    },
}

/// SR5's counts ([`Provisioner::binding_counts`]): events, once per line per round.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct BindingCounts {
    /// Lines refused `namespace_not_bound` because their trusted signer is bound nowhere (#1060, §243) — a subset of
    /// [`namespace_not_bound`](Self::namespace_not_bound), which counts every such refusal.
    pub unbound_refused: u64,
    /// Lines not installed because a bound key earlier in the trusted list holds their name.
    pub contested: u64,
    /// Lines refused `namespace_not_bound`: their signer is bound, but not to their namespace or name, or (from 2.45.0)
    /// bound nowhere.
    pub namespace_not_bound: u64,
}

impl TrustListError {
    /// The stable reason, for a log line, a metric label or a test: `fixed_after_first_round`.
    pub fn reason(&self) -> &'static str {
        match self {
            TrustListError::FixedAfterFirstRound { .. } => "fixed_after_first_round",
        }
    }
}

impl std::fmt::Display for TrustListError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            TrustListError::FixedAfterFirstRound { setter } => write!(
                f,
                "Provisioner::{setter} refused ({}): the trust list is fixed after the provisioner's first round; a \
                 change of list is a new Provisioner (in process, or on restart), which re-decides what is hosted",
                self.reason()
            ),
        }
    }
}

impl std::error::Error for TrustListError {}

/// The name a proposed entry is advertised under while it is in the shadow lane (D20): beside the
/// incumbent, resolvable on purpose for comparison, never by the incumbent's filter.
pub fn shadow_name(name: &str) -> String {
    format!("{name}.shadow")
}

/// The namespace a shadow-lane install keeps its state in (SR6): `{ns}.shadow`. A proposal of `ns/x` is advertised and
/// called as `ns/{x}.shadow`, but its KV subtree is `comp/{node}/{ns}.shadow/…` and its signal family
/// `comp/{ns}.shadow/…` — never the accepted incumbent's `comp/{node}/{ns}/…` and `comp/{ns}/…`. No catalogue line can
/// provide a capability in such a namespace (`catalog::in_a_shadow_namespace`, refused at `from_kv` and by
/// `provision_round`), so the shadow's state is its own.
pub fn shadow_namespace(namespace: &str) -> String {
    format!("{namespace}{}", crate::catalog::SHADOW_SUFFIX)
}

/// A **capability-presence invariant** (M14 supervision): keep at least `min_providers` live
/// providers of `filter` across the fleet. A standing desired-state, independent of organic demand
/// — it is what makes provisioning *self-healing*: a provider that dies has its `cap/` entry
/// evaporate, the live count drops below `min_providers`, and a supervising node re-provisions.
/// **Restart ≡ first-time provisioning** — the same resolve-and-pull path serves both.
///
/// `#[non_exhaustive]` since 3.0.0, so a setting added later breaks no caller: outside this crate, start from
/// `SupervisionPolicy::new(filter, min_providers)` and assign what differs (`docs/guide/deprecations.md` §266).
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct SupervisionPolicy {
    pub filter:        CapFilter,
    pub min_providers: usize,
    /// Upper bound (Track 2b elastic sizing). `Some(max)` ⇒ when the live provider count exceeds
    /// `max`, the hosts ranked beyond `max` by the band's rendezvous order **withdraw** (cooperative
    /// self-removal — tombstone its `cap/` + stop serving), the symmetric shed path to bring-up.
    /// `None` ⇒ unbounded.
    pub max_providers: Option<usize>,
}

impl SupervisionPolicy {
    /// Keep at least `min_providers` live providers of `filter`, with no upper bound.
    pub fn new(filter: CapFilter, min_providers: usize) -> Self {
        Self { filter, min_providers, max_providers: None }
    }
}

/// An app-layer provisioner / supervisor. Construct it with the node, a [`WasmHost`], an
/// [`InstallableCatalog`], and an [`ArtifactSource`]; call [`provision_round`](Self::provision_round)
/// on a tick to keep the node provisioning what (a) unmet **demand** and (b) **presence
/// invariants** ([`supervise`](Self::supervise)) call for — both are just "desired state" the node
/// reconciles locally, the same resolve-and-pull path. The
/// [`WasmComponent`](ArtifactKind::WasmComponent) runtime is registered automatically; add more
/// kinds via [`register_runtime`](Self::register_runtime), and declare exactly which kinds may run
/// with [`restrict_kinds`](Self::restrict_kinds) (a stem passes its `[hosts].kinds`).
pub struct Provisioner {
    agent:        Arc<GossipAgent>,
    catalog:      InstallableCatalog,
    source:       Arc<dyn ArtifactSource + Send + Sync>,
    /// Install dispatch: one runtime per [`ArtifactKind`] this node can host.
    runtimes:     HashMap<ArtifactKind, Arc<dyn ArtifactRuntime>>,
    /// The kinds this node declared it may run ([`restrict_kinds`](Self::restrict_kinds) — a stem's
    /// `[hosts].kinds`). `Some` ⇒ the registered runtimes are a subset of these, kept so by every
    /// registration, and an entry of any other kind is refused by name (`kind_not_declared`).
    /// `None` ⇒ undeclared: whatever runtimes are registered, as before.
    declared_kinds: Option<Vec<ArtifactKind>>,
    /// Probability of self-electing to satisfy an unmet requirement on a given round (herd
    /// damping). `1.0` = always (fine for a single provisioner); lower it when many nodes run one.
    self_elect_p: f64,
    /// The decision trace (plan I5): off unless attached. Every record is built from values the
    /// round already produced — nothing is re-evaluated — and recorded with no lock held.
    trace:        Option<Arc<Trace>>,
    /// Rounds run here; the trigger every record of a round names.
    rounds:       u64,
    /// One `prov-shed/{band}` advertisement per band this node supervises with a ceiling, reconciled every
    /// round. Present from the first round, so a new install is never unmarked; retracted only while this node
    /// provides the band without holding an install it could withdraw (code, a group projection) — see
    /// [`marks_band`] (#547's reviews).
    shed_regs:    HashMap<String, CapabilityReg>,
    /// Per band, since when (monotonic ns, through the replay seam) each peer has been seen providing it
    /// **without** a `prov-shed` mark. A peer is counted fixed only after [`FIXED_AFTER`] of that — a mark
    /// and a `cap/` entry are separate keys and can arrive apart (a partition healing), and until then the
    /// safe reading is that it sheds (#547's fifth review).
    unmarked_since: HashMap<String, HashMap<mycelium::NodeId, u64>>,
    /// What each band's unmarked providers were when it was last above its ceiling, so a later round that finds it
    /// **below** can name the ones whose leaving overshot it — a stem older than 2.26.0 withdrawing by its own draw,
    /// or a crash ([`DepartureWatch`]).
    departures: DepartureWatch,
    /// Capability-presence invariants this node supervises (M14).
    policies:     Vec<SupervisionPolicy>,
    /// If non-empty, only catalog entries with valid provenance from one of these publisher keys
    /// are installed ([`InstallableEntry::verify_provenance`]). Empty =
    /// accept any (integrity-only).
    trusted_publishers: Vec<KeyId>,
    /// D20: the reviewer keys whose acceptance promotes a proposed entry from the shadow lane to
    /// a real load. Empty = no proposal is ever loadable here (it can still shadow).
    trusted_reviewers: Vec<KeyId>,
    /// What the last round found of each trusted line that an operator should know, by catalogue key and sequence, so each is
    /// said once ([`note_lines`](Self::note_lines)).
    noted_lines: HashMap<(String, u64), LineNote>,
    /// Which signatures of the catalogue's lines hold, refused ones too, so each line is checked once while it stands
    /// ([`judge_lines`](Self::judge_lines)).
    judged: Judged,
    /// Whether an artifact's bytes are here to install, for a node that fetches them beside its rounds. `None`: the source is asked
    /// at the install.
    at_hand: Option<AtHand>,
    /// SR5: the namespaces (or `ns/name`s) each trusted key may provide here ([`bind_publishers`](Self::bind_publishers)).
    /// Empty = every trusted key is unbound: each provides nothing, its lines refused `namespace_not_bound` (#1060,
    /// `deprecations.md` §243).
    publisher_bindings: PublisherBindings,
    /// SR5's counts ([`binding_counts`](Self::binding_counts)); their metrics are counted beside them.
    unbound_refused: AtomicU64,
    contested:        AtomicU64,
    not_bound:        AtomicU64,
    /// Skip entries whose `size_bytes` exceeds this (node-local install budget). `None` =
    /// unbounded.
    install_budget_bytes: Option<u64>,
    /// Resource-aware eligibility (§4.4): a probe of this node's free memory/disk plus a
    /// headroom fraction (< 1.0) — an entry's declared requirements must fit within
    /// `headroom × available − reserved-by-in-flight-installs`. Default: the system probe at
    /// 0.8. `None` = disabled. Unmeasurable resources are permissive (detection, not
    /// prevention).
    resource_policy: Option<(Arc<dyn ResourceProbe>, f64)>,
    /// Artifacts this node has reserved (install in flight) or brought live — a round never
    /// double-starts — and, with them, whether this provisioner has shut down ([`Hosted`]). Lock
    /// discipline: acquired once per function, flat, never across `await` (wiki lock-order table row 21).
    hosted:       Arc<Mutex<Hosted>>,
    /// Tripwire (detection, not prevention): resolvable entries skipped because no runtime is
    /// registered for their kind or they exceed the install budget. Counts skip *events* (one
    /// per entry per round), not distinct entries.
    ineligible:   Arc<AtomicU64>,
    /// The hard bound on concurrent installs, when an operator attached one (item 4 PR 4c).
    /// `None` = the self-imposed budgets above are the only bounds, as before.
    install_rights: Option<Arc<InstallRights>>,
    /// The component host, kept so [`set_fuel_policy`](Self::set_fuel_policy) can re-register the
    /// WASM runtime over it.
    wasm_host:    Arc<WasmHost>,
    /// The WASM runtime's invocation log, shared with it (D19's execution record).
    invocations:  InvocationLog,
    /// SR10: the catalogue's own MCP registrations, shared by every WASM runtime this provisioner makes, so one that
    /// replaces another (`set_fuel_policy`) still knows a predecessor's registration as the catalogue's.
    #[cfg(feature = "gateway")]
    bridged_tools: crate::runtime::BridgedTools,
    /// How long one install may run before it fails and its reservation — the name with it — is released (ER4-F1).
    install_deadline: Duration,
    /// Woken each time an install task resolves (`watch_install_task`), for `installs_resolved` (a test seam).
    install_resolved: Arc<tokio::sync::Notify>,
}

use crate::runtime::TraceCtx as Trace;

/// One round's recorder: every decision point in `provision_round` hands it the values it already
/// produced. G7: no clock (the record's `at_ms` is absent; the round's one reading decides what has expired, and is not recorded), no draw of its own,
/// never under `hosted` (row 21), and the sink never waits (row 53).
struct RoundTrace<'a> {
    trace: &'a Trace,
    round: u64,
}

impl RoundTrace<'_> {
    fn record(&self, rule: &str, outcome: OutcomeKind, reason: &str, target: String, inputs: Vec<InputSnapshot>, effect: Option<String>) {
        self.trace.record(rule, format!("round {}", self.round), outcome, reason, target, inputs, effect);
    }
}

/// Why an install did or did not start — the value `prov.demand_response`, `prov.presence_floor` and
/// `prov.rights_admission` record; `start_install` keeps its `bool` for callers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum StartOutcome {
    Started,
    AlreadyHosted,
    NoRuntime,
    RightsRefused,
    /// Another build — this artifact — holds the capability name (ER4): one name, one build.
    NameHeld(ArtifactId),
    /// The provisioner has shut down (ER5): nothing is reserved after it.
    Closed,
}

/// Whether an artifact's bytes are here.
type AtHand = Arc<dyn Fn(&ArtifactId) -> bool + Send + Sync>;

/// Which signatures of a line hold: its publisher's, where that key is trusted, and its reviewer's, where that one is listed.
#[derive(Clone, Copy, Debug, Default)]
struct Verdict {
    provenance: bool,
    acceptance: bool,
}

/// A verdict beside each line of the catalogue, by its place there; `None` where the line is not checked yet, or never is.
#[derive(Default)]
struct Judged {
    places: HashMap<LineName, Vec<usize>>,
    verdicts: Vec<Option<Verdict>>,
}

/// What a line is found by: its namespace, its name and its artifact, which together are its key in the store.
type LineName = (Arc<str>, Arc<str>, ArtifactId);

fn line_name(e: &InstallableEntry) -> LineName {
    (Arc::clone(&e.provides.namespace), Arc::clone(&e.provides.name), e.artifact)
}

/// What [`Provisioner::note_lines`] says of a line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LineNote {
    Expired,
    Expiring,
    OtherFleets,
}

fn holder_input(holder: &ArtifactId) -> InputSnapshot {
    InputSnapshot::new("Provisioner::hosted (lock-order row 21) — the build holding the name", format!("held by {holder}"), Provenance::Local)
}

fn cap_target(entry: &InstallableEntry) -> String {
    format!("{}/{}", entry.provides.namespace, entry.provides.name)
}

fn demand_inputs(demand: &mycelium::DemandStatus, hosted: usize) -> Vec<InputSnapshot> {
    vec![
        InputSnapshot::new("capabilities().demand(filter) — `demand/` and `cap/` as gossiped",
            format!("providers={} demanding={}", demand.providers.len(), demand.demanding_nodes.len()), Provenance::Gossiped),
        InputSnapshot::new("Provisioner::hosted (lock-order row 21)", format!("hosted={hosted}"), Provenance::Local),
    ]
}

/// The artifact kinds a host policy names (an unknown name, which `[hosts]` validation refuses, names none).
fn policy_kinds_of(policy: &mycelium::HostPolicy) -> Vec<ArtifactKind> {
    policy.kinds.iter().filter_map(|k| crate::tools::kind_from_name(k)).collect()
}

impl Provisioner {
    /// Build a provisioner that self-elects with probability `self_elect_p` (use `1.0` for a
    /// single provisioner; lower for a fleet of them). Registers the WASM-component runtime over
    /// `host`; add other kinds via [`register_runtime`](Self::register_runtime).
    ///
    /// **SR3: fallible** (`deprecations.md` §234). The node reports its capability host from the policy attached before
    /// `start()` (`GossipAgent::attach_host_policy`; a stem's is attached by `crate::attach_before_start`). With one
    /// attached, the provisioner runs only the kinds it names. With none: **refused, by name,** when the node's profile
    /// requires a `host.*` guarantee — it would host while its report read *not_applicable* — and otherwise warned
    /// and, on a started node, counted in `late_attachments` (`GossipAgent::require_host_policy`).
    pub fn new(
        agent: Arc<GossipAgent>,
        host: Arc<WasmHost>,
        catalog: InstallableCatalog,
        source: Arc<dyn ArtifactSource + Send + Sync>,
        self_elect_p: f64,
    ) -> Result<Self, mycelium::GossipError> {
        agent.require_host_policy("Provisioner::new")?;
        // #1047's review, M2: the attached policy must describe the host this provisioner runs on — its deadline,
        // limits, threads, WASI grants, and metering wherever the policy names fuel — or the report reads one host while
        // another runs.
        if let Some(policy) = agent.host_policy()
            && let Err(differs) = host.check_policy(policy)
        {
            return Err(mycelium::GossipError::InvalidField {
                field: "host_policy",
                reason: format!(
                    "Provisioner::new: the node's attached host policy does not describe the host it was given ({differs} \
                     differs) — build the host from the same `[hosts]` the policy was read from (`WasmHost::host_policy`)"
                ),
            });
        }
        let policy_kinds: Option<Vec<ArtifactKind>> = agent.host_policy().map(policy_kinds_of);
        let invocations: InvocationLog = Arc::new(Mutex::new(std::collections::VecDeque::new()));
        #[cfg(feature = "gateway")]
        let bridged_tools = crate::runtime::BridgedTools::default();
        let wasm = WasmComponentRuntime::new(Arc::clone(&host)).with_invocation_log(Arc::clone(&invocations));
        #[cfg(feature = "gateway")]
        let wasm = wasm.with_bridged_tools(Arc::clone(&bridged_tools));
        let mut runtimes: HashMap<ArtifactKind, Arc<dyn ArtifactRuntime>> = HashMap::new();
        runtimes.insert(ArtifactKind::WasmComponent, Arc::new(wasm));
        let mut prov = Self {
            agent,
            catalog: InstallableCatalog::new(),
            source,
            runtimes,
            declared_kinds: None,
            self_elect_p,
            trace: None,
            rounds: 0,
            shed_regs: HashMap::new(),
            unmarked_since: HashMap::new(),
            departures: DepartureWatch::default(),
            policies: Vec::new(),
            trusted_publishers: Vec::new(),
            trusted_reviewers: Vec::new(),
            noted_lines: HashMap::new(),
            judged: Judged::default(),
            at_hand: None,
            publisher_bindings: PublisherBindings::default(),
            unbound_refused: AtomicU64::new(0),
            contested: AtomicU64::new(0),
            not_bound: AtomicU64::new(0),
            install_budget_bytes: None,
            resource_policy: Some((Arc::new(SystemResourceProbe::new()), 0.8)),
            hosted: Arc::new(Mutex::new(Hosted::default())),
            ineligible: Arc::new(AtomicU64::new(0)),
            install_rights: None,
            wasm_host: host,
            invocations,
            #[cfg(feature = "gateway")]
            bridged_tools,
            install_deadline: DEFAULT_INSTALL_DEADLINE,
            install_resolved: Arc::new(tokio::sync::Notify::new()),
        };
        prov.set_catalog(catalog);
        if let Some(kinds) = policy_kinds {
            prov.restrict_kinds(kinds);
        }
        Ok(prov)
    }

    /// Bound every install this provisioner starts from now on (default [`DEFAULT_INSTALL_DEADLINE`], an hour; floored
    /// at 1 ms). An install still running at its deadline **fails** — `prov.install` records `deadline`,
    /// `mycelium_artifact_installs_failed_total{stage="deadline"}` ticks — and its reservation leaves the map, which
    /// frees the capability name, so a later round retries it or a sibling line. The deadline runs on the replay
    /// seam's timer (ER4-F1).
    ///
    /// The runtime's future is dropped at the deadline; work it handed to a blocking thread runs on until that
    /// thread returns, and its result is discarded. The blob runtime's pull stops at its next chunk and leaves no
    /// temporary file; a pull blocked inside one read of its source ends when that read does (an HTTP source's read
    /// is bounded by [`DEFAULT_HTTP_READ_TIMEOUT`](crate::DEFAULT_HTTP_READ_TIMEOUT)).
    pub fn set_install_deadline(&mut self, deadline: Duration) {
        self.install_deadline = deadline.max(Duration::from_millis(1));
    }

    /// D19 — fuel by publisher: an entry signed by a key in `policy.operator_publishers` runs under
    /// `operator_budget` (`None` = unbounded), every other entry under `agent_budget`. The
    /// classification is the entry's verified `signer`, so pair this with
    /// [`require_provenance`](Self::require_provenance): without it a signer is a claim. Replaces
    /// the WASM runtime; installs already live keep the budget they were given.
    ///
    /// Under [`restrict_kinds`](Self::restrict_kinds) without `wasm-component`, there is no WASM
    /// runtime to replace and none is registered.
    pub fn set_fuel_policy(&mut self, policy: FuelPolicy) {
        if !self.kind_declared(ArtifactKind::WasmComponent) {
            return;
        }
        let wasm = WasmComponentRuntime::new(Arc::clone(&self.wasm_host))
            .with_fuel_policy(policy)
            .with_invocation_log(Arc::clone(&self.invocations));
        #[cfg(feature = "gateway")]
        let wasm = wasm.with_bridged_tools(Arc::clone(&self.bridged_tools));
        self.runtimes.insert(ArtifactKind::WasmComponent, Arc::new(wasm));
    }

    /// The WASM runtime's invocation records, newest last: how each hosted call ended, with a
    /// fuel-exhausted stop named as such.
    pub fn invocations(&self) -> Vec<InvocationRecord> {
        self.invocations.lock().unwrap_or_else(|e| e.into_inner()).iter().cloned().collect()
    }

    /// Bound concurrent installs by the rights this node **holds** in `ledger` for `resource`
    /// (item 4 PR 4c): a round starts an install only while `reserved + live + 1 ≤ held units`,
    /// and refuses — recording `admission.rejected` in the ledger — otherwise. The head is
    /// published into `rights/head/{holder}` now and after every refusal, signed for the node's fleet when
    /// `signing_key` is given and the node has a `[tls]` identity. The ledger is the allocator's record: allocate the node's rights
    /// there before attaching it, or every install is refused (a refused install is not a
    /// silent skip — see [`rights_refusals`](Self::rights_refusals)).
    pub fn with_install_rights(
        &mut self,
        ledger: RightsLedger,
        holder: PrincipalId,
        resource: impl Into<String>,
        signing_key: Option<ed25519_dalek::SigningKey>,
    ) {
        let rights = Arc::new(InstallRights {
            ledger: Arc::new(tokio::sync::Mutex::new(ledger)),
            holder,
            resource: resource.into(),
            signing_key: signing_key.as_ref().map(mycelium::sig::SecretKey::ed25519),
            said_unsigned: AtomicBool::new(false),
            refusals: AtomicU64::new(0),
            would_refuse: AtomicU64::new(0),
        });
        let agent = Arc::clone(&self.agent);
        let publish = Arc::clone(&rights);
        tokio::spawn(async move {
            let ledger = publish.ledger.lock().await;
            publish.publish_head(&agent, &ledger);
        });
        self.install_rights = Some(rights);
    }

    /// Installs refused under the attached rights (too few units held, or the ledger busy at the
    /// moment of admission). Never reset; an operator compares two readings.
    pub fn rights_refusals(&self) -> u64 {
        self.install_rights.as_ref().map_or(0, |r| r.refusals.load(Ordering::Relaxed))
    }

    /// Installs that would have been refused under `EnforceAllocated` and were admitted because the
    /// node's profile does not enforce a rights-backed bound (ADR §7: shadow before enforcement).
    /// The rejection is still recorded in the ledger. Never reset.
    pub fn rights_would_refuse(&self) -> u64 {
        self.install_rights.as_ref().map_or(0, |r| r.would_refuse.load(Ordering::Relaxed))
    }

    /// The **admission** step before an `Installing` reservation (item 4 PR 4c): does the node
    /// hold enough units for one more concurrent install? Reads the ledger's view under `try_lock`
    /// — the admission path is `provision_round`, which is synchronous and must not block on a
    /// journal write; a busy ledger is a refusal, not a wait. A refusal is counted here and
    /// recorded in the ledger off-path (`admit` appends `admission.rejected`, then the head is
    /// republished). No rights attached = admitted, as before.
    fn admit_install(&self) -> bool {
        let Some(rights) = self.install_rights.as_ref() else { return true };
        let consumed = self.hosted().map.len() as u64;
        let requested = consumed.saturating_add(1);
        let admitted = match rights.ledger.try_lock() {
            Ok(ledger) => ledger.may_admit(&rights.holder, &rights.resource, requested).is_ok(),
            Err(_) => false,
        };
        if admitted {
            return true;
        }
        // The ledger says no. Whether that refuses the install is the node's profile (ADR §7): a
        // rights-backed bound is Tier C, enforced only under `EnforceAllocated`; every other profile
        // admits, counts what would have been refused, and still records the rejection.
        let enforce = self.agent.control_profile() == mycelium::control::Profile::EnforceAllocated;
        if enforce {
            rights.refusals.fetch_add(1, Ordering::Relaxed);
            metrics::counter!("mycelium_artifact_installs_refused_by_rights_total").increment(1);
        } else {
            rights.would_refuse.fetch_add(1, Ordering::Relaxed);
        }
        let rights = Arc::clone(rights);
        let agent = Arc::clone(&self.agent);
        tokio::spawn(async move {
            let mut ledger = rights.ledger.lock().await;
            // `admit` records the rejection (and only a rejection); a refusal because the ledger
            // was busy is re-judged here against the live view.
            let _ = ledger.admit(&rights.holder, &rights.resource, requested).await;
            rights.publish_head(&agent, &ledger);
        });
        !enforce
    }

    /// Register a runtime for an additional [`ArtifactKind`] (e.g. a blob/model runtime). A node
    /// only ever self-elects for kinds it has a runtime for — eligibility is node-local truth.
    ///
    /// Under [`restrict_kinds`](Self::restrict_kinds), a runtime for a kind not declared is not
    /// registered (and a warning names it): the declaration is what this node may run.
    pub fn register_runtime(&mut self, runtime: Arc<dyn ArtifactRuntime>) {
        let kind = runtime.kind();
        if !self.kind_declared(kind) {
            tracing::warn!(?kind, "a runtime for a kind this node did not declare is not registered");
            return;
        }
        self.runtimes.insert(kind, runtime);
    }

    /// Declare the artifact kinds this node may run — a stem's `[hosts].kinds` (#736's review, defect
    /// A). Every registered runtime of another kind is dropped (the WASM-component runtime
    /// [`new`](Self::new) registers included), later registrations of another kind are refused, and an
    /// entry of another kind is refused at eligibility with reason `kind_not_declared`. An empty list
    /// runs nothing. Not called ⇒ every registered runtime runs, as before.
    ///
    /// Call it once, before the first [`provision_round`](Self::provision_round) and before
    /// registering runtimes:
    /// - **A later, wider call does not bring a runtime back.** It replaces the declared set, but a
    ///   runtime this call dropped — the WASM runtime [`new`](Self::new) registers, say — stays
    ///   dropped until it is registered again ([`register_runtime`](Self::register_runtime), or
    ///   [`set_fuel_policy`](Self::set_fuel_policy) for the WASM one).
    /// - **A call after installs does not withdraw them.** An install already live of a kind now
    ///   undeclared keeps serving until it is withdrawn; only new installs are refused.
    pub fn restrict_kinds(&mut self, kinds: impl IntoIterator<Item = ArtifactKind>) {
        let (kinds, outside): (Vec<ArtifactKind>, Vec<ArtifactKind>) =
            kinds.into_iter().partition(|k| self.policy_allows(*k));
        if !outside.is_empty() {
            // SR3: the attached host policy is what the report says this host runs; a kind outside it is not run.
            tracing::warn!(?outside, "restrict_kinds: kinds outside the attached host policy's [hosts].kinds are not run");
        }
        self.runtimes.retain(|k, _| kinds.contains(k));
        self.declared_kinds = Some(kinds);
    }

    /// Is `kind` one this node may run (always, when no kinds were declared)? The stem stages over the
    /// mesh only the kinds this answers yes for.
    pub(crate) fn kind_declared(&self, kind: ArtifactKind) -> bool {
        self.declared_kinds.as_ref().is_none_or(|d| d.contains(&kind)) && self.policy_allows(kind)
    }

    /// SR3: whether the node's attached host policy — read **live**, so a policy attached after this provisioner was
    /// built still binds it (#1047's review, L1) — names `kind`. With none attached, every kind.
    fn policy_allows(&self, kind: ArtifactKind) -> bool {
        self.agent.host_policy().is_none_or(|p| policy_kinds_of(p).contains(&kind))
    }

    /// Replace the catalogue this provisioner resolves against — the gossiped catalogue is a
    /// **snapshot** at construction (`InstallableCatalog::from_kv`), so a node that starts before
    /// the librarian's entries arrive must refresh it (a stem node does, every tick).
    pub fn refresh_catalog(&mut self, catalog: InstallableCatalog) {
        self.set_catalog(catalog);
    }

    /// The entries currently resolved against.
    pub fn catalog(&self) -> &InstallableCatalog {
        &self.catalog
    }

    /// Cap the artifacts this node will elect to install by the size their lines state.
    pub fn set_install_budget(&mut self, max_bytes: u64) {
        self.install_budget_bytes = Some(max_bytes);
    }

    /// Override the resource-eligibility policy (§4.4): an entry's declared requirements must
    /// fit within `headroom × available − reserved`, where `available` comes from `probe`
    /// (memory globally; disk at the kind's runtime `resource_root`). `headroom` is clamped to
    /// `(0, 1]` — a node never commits 100 %+ of what it has free. The default is the system
    /// probe at `0.8`.
    pub fn set_resource_policy(&mut self, probe: Arc<dyn ResourceProbe>, headroom: f64) {
        self.resource_policy = Some((probe, headroom.clamp(f64::MIN_POSITIVE, 1.0)));
    }

    /// Requirements reserved by in-flight installs (the `Installing` states).
    fn reserved_requirements(&self) -> ResourceRequirements {
        let map = &self.hosted().map;
        let mut sum = ResourceRequirements::default();
        for state in map.values() {
            if let HostedState::Installing { reserved, .. } = state {
                sum.disk_bytes = sum.disk_bytes.saturating_add(reserved.disk_bytes);
                sum.mem_bytes = sum.mem_bytes.saturating_add(reserved.mem_bytes);
            }
        }
        sum
    }

    /// D20: the reviewers whose acceptance makes a proposed entry loadable for real. A proposal
    /// without a listed reviewer's acceptance loads only into the shadow lane
    /// ([`shadow_name`]), which takes no demand.
    ///
    /// **SR7: call it before the first [`provision_round`](Self::provision_round).** After it, the call is refused
    /// ([`TrustListError::FixedAfterFirstRound`]) and the list is unchanged: a promoted proposal is never re-decided
    /// in process, so a change of reviewers is a new provisioner, or a restart (`deprecations.md` §238). Before it, a
    /// later call replaces the list. A refusal is warned and counted (`mycelium_artifact_trust_list_refused_total`).
    #[must_use = "a call after the provisioner's first round is refused and leaves the reviewer list unchanged"]
    pub fn require_reviewers(&mut self, reviewers: Vec<KeyId>) -> Result<(), TrustListError> {
        self.trust_list_open("require_reviewers")?;
        self.trusted_reviewers = reviewers;
        Ok(())
    }

    /// SR7: the trust lists are open until the first round has run (`rounds` counts rounds that ran past the shutdown
    /// check; a round and a setter both take `&mut self`, so they cannot interleave). A refusal is warned and counted,
    /// `mycelium_artifact_trust_list_refused_total{setter}` (review round 1, F5): a caller that discards the `Result` of
    /// a *first* `require_provenance` keeps the empty list, which accepts any signer, so the refusal must not be silent.
    fn trust_list_open(&self, setter: &'static str) -> Result<(), TrustListError> {
        if self.rounds > 0 {
            metrics::counter!("mycelium_artifact_trust_list_refused_total", "setter" => setter).increment(1);
            tracing::warn!(setter, "Provisioner::{setter} after the first round: refused, the list is unchanged — a change \
                of list is a new Provisioner (deprecations.md §238)");
            return Err(TrustListError::FixedAfterFirstRound { setter });
        }
        Ok(())
    }

    /// D20: is `entry` loadable for real here (not a proposal, or accepted by a listed reviewer for this node's fleet)?
    fn loadable(&self, entry: &InstallableEntry) -> bool {
        matches!(self.acceptance_of(entry), AcceptanceStanding::NotAProposal | AcceptanceStanding::Accepted)
    }

    fn acceptance_of(&self, entry: &InstallableEntry) -> AcceptanceStanding {
        let verifies = || match self.verdict_of(entry) {
            Some(v) => v.acceptance,
            None => self.provenance_ok(entry) && entry.verify_acceptance(&self.trusted_reviewers),
        };
        entry.standing_if(verifies, self.agent.fleet_id().as_ref())
    }

    /// The verdict on `entry`, if it is a line of the catalogue, to the byte, and was checked.
    fn verdict_of(&self, entry: &InstallableEntry) -> Option<Verdict> {
        let lines = self.catalog.entries();
        let at = self.judged.places.get(&line_name(entry))?.iter().copied().find(|&i| std::ptr::eq(&lines[i], entry) || lines[i].is_same(entry))?;
        self.judged.verdicts[at]
    }

    /// Check the signatures of the lines that have no verdict: those that came, or changed, since the last time. Only a line under a trusted
    /// key is checked at all, and a refused one keeps its verdict as a good one does, so what a member gossips costs a check once.
    pub(crate) fn judge_lines(&mut self) {
        let any = self.trusted_publishers.is_empty();
        for (e, verdict) in self.catalog.entries().iter().zip(&mut self.judged.verdicts) {
            if verdict.is_some() || (!any && !e.signer_id().is_some_and(|k| self.trusted_publishers.contains(&k))) {
                continue;
            }
            let provenance = any || e.verify_provenance(&self.trusted_publishers);
            *verdict = Some(Verdict { provenance, acceptance: provenance && e.verify_acceptance(&self.trusted_reviewers) });
        }
    }

    /// Take `catalog` up; a line that was in the last one keeps its verdict.
    fn set_catalog(&mut self, catalog: InstallableCatalog) {
        let mut judged = Judged { places: HashMap::with_capacity(catalog.entries().len()), verdicts: Vec::with_capacity(catalog.entries().len()) };
        for (i, e) in catalog.entries().iter().enumerate() {
            judged.verdicts.push(self.verdict_of(e));
            judged.places.entry(line_name(e)).or_default().push(i);
        }
        self.catalog = catalog;
        self.judged = judged;
    }

    /// Install only what `at_hand` says is here.
    pub(crate) fn install_only(&mut self, at_hand: AtHand) {
        self.at_hand = Some(at_hand);
    }

    /// D20: whether a listed reviewer accepted `entry` for other fleets and not for this node's.
    fn accepted_for_other_fleets(&self, entry: &InstallableEntry) -> bool {
        self.acceptance_of(entry) == AcceptanceStanding::NotForThisFleet
    }

    /// Say, once a line, what an operator should know of the trusted publishers' lines: one that has expired (nothing installs
    /// from it here, while what it installed stays), one that expires within
    /// [`RENEWAL_WINDOW_MS`](crate::catalog::RENEWAL_WINDOW_MS), and a proposal a reviewer accepted for other fleets. The three gauges are the counts of now.
    fn note_lines(&mut self, now_ms: u64) {
        let mut now: HashMap<(String, u64), LineNote> = HashMap::new();
        for e in self.catalog.entries().iter().filter(|e| e.expires_at_ms != 0 && self.provenance_ok(e)) {
            let note = if e.is_expired(now_ms) {
                LineNote::Expired
            } else if e.is_due_for_renewal(now_ms) {
                LineNote::Expiring
            } else if self.accepted_for_other_fleets(e) {
                LineNote::OtherFleets
            } else {
                continue;
            };
            let key = (e.kv_key(), e.sequence);
            if self.noted_lines.get(&key) != Some(&note) {
                let (publisher, days) = (e.signer_id().map(|k| key_name(&k)).unwrap_or_default(), e.expires_at_ms.abs_diff(now_ms) / 86_400_000);
                match note {
                    LineNote::Expired => tracing::warn!(line = %key.0, %publisher, days_ago = days,
                        "a catalogue line has expired by this node's clock: nothing installs from it here (line_expired), and what it \
                         installed stays until it stops. The publisher publishes it again with `mycelium-artifact publish`"),
                    LineNote::Expiring => tracing::warn!(line = %key.0, %publisher, days_left = days,
                        "a catalogue line expires soon: the publisher publishes it again with `mycelium-artifact publish`, and a reviewer \
                         accepts it again if it is a proposal"),
                    LineNote::OtherFleets => tracing::warn!(line = %key.0, audience = %e.acceptance.as_ref().map(|a| a.audience.to_string()).unwrap_or_default(),
                        "a proposal was accepted for other fleets, not for this node's: it stays in the shadow lane here \
                         (acceptance_not_for_this_fleet). The reviewer accepts it with `--for <this fleet's ca-cert.pem>`"),
                }
            }
            now.insert(key, note);
        }
        let count = |n: LineNote| now.values().filter(|x| **x == n).count() as f64;
        metrics::gauge!("mycelium_artifact_lines_expired").set(count(LineNote::Expired));
        metrics::gauge!("mycelium_artifact_lines_expiring").set(count(LineNote::Expiring));
        metrics::gauge!("mycelium_artifact_acceptances_for_other_fleets").set(count(LineNote::OtherFleets));
        self.noted_lines = now;
    }

    /// Whether a stem's staging leaves `entry`'s bytes where they are because the line has expired.
    pub(crate) fn refused_by_expiry(&self, entry: &InstallableEntry) -> bool {
        entry.is_expired(mycelium::sim_seam::wall_now_ms())
    }

    /// Number of capabilities live in the shadow lane (D20).
    pub fn shadow_count(&self) -> usize {
        self.hosted()
            .map
            .values()
            .filter(|s| matches!(s, HostedState::Live(LiveHosted { shadow: true, .. })))
            .count()
    }

    /// The artifacts live in the shadow lane (D20).
    fn shadow_artifacts(&self) -> Vec<ArtifactId> {
        self.hosted()
            .map
            .iter()
            .filter(|(_, s)| matches!(s, HostedState::Live(LiveHosted { shadow: true, .. })))
            .map(|(a, _)| *a)
            .collect()
    }

    /// Require **signed provenance**: only install catalog entries carrying a valid
    /// signature over the entry ([`InstallableEntry::verify_provenance`]) by one of `trusted`, the ids of the
    /// publishers' keys. Without this, the provisioner trusts the catalog for integrity (hash match)
    /// but not origin; with it, an unsigned or untrusted-signer artifact is refused even if its
    /// bytes hash correctly.
    ///
    /// **A trusted key installs nothing until [`bind_publishers`](Self::bind_publishers) binds it** (#1060,
    /// `deprecations.md` §243): a line is installed only inside its signer's binding, so a provisioner that calls this
    /// and not `bind_publishers` installs no signed line at all.
    ///
    /// **SR7: call it before the first [`provision_round`](Self::provision_round).** After it, the call is refused
    /// ([`TrustListError::FixedAfterFirstRound`]) and the list is unchanged: a round reads provenance only for a new
    /// install, so a narrowed list in process would leave what the old list admitted serving. A change of list —
    /// a publisher's key rotation included — is a new provisioner (dropping this one withdraws what it hosts), or a
    /// restart, which re-decides (`deprecations.md` §238). Before it, a later call replaces the list. A refusal is
    /// warned and counted (`mycelium_artifact_trust_list_refused_total`), and leaves the provisioner as it was: a refused
    /// *first* call leaves the list empty, which accepts any signer — so handle the `Result`.
    #[must_use = "a call after the provisioner's first round is refused and leaves the trust list unchanged"]
    pub fn require_provenance(&mut self, trusted: Vec<KeyId>) -> Result<(), TrustListError> {
        self.trust_list_open("require_provenance")?;
        self.trusted_publishers = trusted;
        Ok(())
    }

    /// True if `entry` may be installed under the current provenance policy.
    pub(crate) fn provenance_ok(&self, entry: &InstallableEntry) -> bool {
        if self.trusted_publishers.is_empty() {
            return true;
        }
        if !entry.signer_id().is_some_and(|k| self.trusted_publishers.contains(&k)) {
            return false;
        }
        self.verdict_of(entry).map_or_else(|| entry.verify_provenance(&self.trusted_publishers), |v| v.provenance)
    }

    /// **Bind publishers to the namespaces they may provide** (SR5, `docs/plans/external-security-review-2026-12-17.md`):
    /// the operator's promise about its own node, read here, never a field of the signed line. Read for a line whose
    /// provenance verified under [`require_provenance`](Self::require_provenance)'s keys:
    ///
    /// - a line whose signer is **bound, but not to its namespace or name**, or **bound nowhere** (a trusted key no
    ///   binding names: it has promised no namespace here — from 2.45.0, #1060, `deprecations.md` §243), is refused at
    ///   both passes, `namespace_not_bound` — traced (`prov.demand_response`, `prov.presence_floor`) and counted
    ///   (`mycelium_artifact_namespace_not_bound_total{pass}`; an unbound key's also
    ///   `mycelium_artifact_publisher_unbound_total{at=pass}`);
    /// - where **two bound keys** hold lines for one name, the line of the key that comes first in the trusted list is
    ///   the one installed, and the other key's is refused `contested`
    ///   (`mycelium_artifact_publisher_contested_total{pass}`) — decided per name, on the lines, so every node with
    ///   the same lists picks the same key's line for a new install, even one that cannot host that key's line itself. A
    ///   trusted key with no binding provides nothing, so it holds no name.
    ///
    /// So a provisioner that calls [`require_provenance`](Self::require_provenance) and not this installs no signed
    /// line: every trusted key is unbound. The first round warns once for each unbound trusted key.
    ///
    /// Like the trust lists (SR7), set it before the first [`provision_round`](Self::provision_round): after it the call
    /// is refused and the bindings are unchanged. A bound key that is not in the trusted list binds nothing; the first
    /// round warns once for each such key (it is not refused).
    ///
    /// **The contest decides which key's line a node installs, not what it keeps** (review round 1, M1): a node that
    /// already holds a name — installed from a later key's line before the first key's line arrived — keeps that install
    /// until a probe failure, a withdrawal or a restart; the first key's line waits behind the held name, as any sibling
    /// does (ER4). Converging an already-held name to the first key is not built: a catalogue change does not stop a
    /// running install (D9), and a member that tombstones and restores a line must not be able to force reinstalls.
    #[must_use = "a call after the provisioner's first round is refused and leaves the bindings unchanged"]
    pub fn bind_publishers(&mut self, bindings: PublisherBindings) -> Result<(), TrustListError> {
        self.trust_list_open("bind_publishers")?;
        self.publisher_bindings = bindings;
        Ok(())
    }

    /// SR5 (review round 1, L2): once, at the first round, a warning for each bound key that is not in the trusted list —
    /// it binds nothing (a binding is read only for a line whose provenance verified under that list). Not refused: an
    /// embedder may bind before it settles its list, and the binding of an untrusted key can widen nothing. And (#1060)
    /// one for each trusted key no binding names, whose every line is refused.
    fn warn_bindings_outside_the_trust_list(&self) {
        // #1060: and for each trusted key no binding names — every line it signs is refused here.
        for key in self.publisher_bindings.unbound(&self.trusted_publishers) {
            tracing::warn!(key = %key_name(key),
                "a trusted publisher key no binding names (Provisioner::bind_publishers, [hosts].publisher_namespaces) \
                 provides nothing here: every line it signs is refused namespace_not_bound (deprecations.md §243) — bind \
                 it to the namespaces it may provide");
        }
        for (key, patterns) in self.publisher_bindings.bound() {
            if !self.trusted_publishers.contains(key) {
                let patterns: Vec<String> = patterns.iter().map(ToString::to_string).collect();
                tracing::warn!(key = %key_name(key), patterns = %patterns.join(", "),
                    "Provisioner::bind_publishers bound a key that is not in the trusted list (require_provenance): the binding \
                     is never read — add the key to the trusted list, or drop the binding");
            }
        }
    }

    /// SR5: how many lines lost their name to a bound key that comes first (`contested`), how many were refused
    /// `namespace_not_bound`, and of those how many because their key is bound nowhere (`unbound_refused`) — events,
    /// once per line per round.
    pub fn binding_counts(&self) -> BindingCounts {
        BindingCounts {
            unbound_refused: self.unbound_refused.load(Ordering::Relaxed),
            contested: self.contested.load(Ordering::Relaxed),
            namespace_not_bound: self.not_bound.load(Ordering::Relaxed),
        }
    }

    /// Where `entry`'s signer stands under this provisioner's bindings — on a line [`provenance_ok`](Self::provenance_ok)
    /// passed.
    fn standing(&self, entry: &InstallableEntry) -> PublisherStanding {
        self.publisher_bindings.standing(&self.trusted_publishers, entry)
    }

    /// SR5: the stem's staging pulls no bytes of a line every round here refuses `namespace_not_bound` — one whose
    /// provenance verifies (so the signer is the key, not a claim) and whose key is bound elsewhere or (#1060) bound
    /// nowhere.
    pub(crate) fn refused_by_binding(&self, entry: &InstallableEntry) -> bool {
        !self.trusted_publishers.is_empty()
            && self.provenance_ok(entry)
            && self.standing(entry).refuses()
    }

    /// SR5: whether this provisioner's bindings are the attached policy's — the receiving operator's standing promise,
    /// which the embedder's provisioner may not widen. Two directions:
    /// - every key the policy binds is bound here, to the same patterns (as sets);
    /// - **every trusted key bound here is bound by the policy** (#1060 review round 1, M1). Since #1060 an unbound key
    ///   provides nothing, so binding a key the policy leaves unbound *widens* what installs, while
    ///   `host.install_namespaced` reads the policy. (Before #1060 such a key could provide any name, so binding it was
    ///   stricter; this comment said so.) A key bound here that this provisioner does not trust binds nothing and is
    ///   not read.
    fn binds_as(&self, policy: &mycelium::HostPolicy) -> bool {
        let policy_keys: Vec<KeyId> =
            policy.publisher_namespaces.keys().filter_map(|k| crate::tools::publisher_from_str(k).ok()).collect();
        let same = policy.publisher_namespaces.iter().all(|(k, patterns)| {
            let Ok(key) = crate::tools::publisher_from_str(k) else { return false };
            let want: HashSet<mycelium::capability::NamespacePattern> =
                patterns.iter().filter_map(|p| mycelium::capability::NamespacePattern::parse(p).ok()).collect();
            self.publisher_bindings.patterns(&key).is_some_and(|have| have.iter().cloned().collect::<HashSet<_>>() == want)
        });
        let no_wider = self
            .publisher_bindings
            .bound()
            .filter(|(k, _)| self.trusted_publishers.contains(k))
            .all(|(k, _)| policy_keys.contains(k));
        same && no_wider
    }

    /// SR5: per capability name, the trusted-list rank of the first bound key holding a loadable line for it this round,
    /// one that has not expired. A name with none is absent: no bound key holds it (an unbound key's line is refused before it
    /// could compete).
    fn name_holders(&self, entries: &[InstallableEntry], now_ms: u64) -> HashMap<(Arc<str>, Arc<str>), usize> {
        if self.publisher_bindings.is_empty() {
            return HashMap::new();
        }
        let mut by_name: HashMap<(Arc<str>, Arc<str>), Vec<&InstallableEntry>> = HashMap::new();
        for e in entries.iter().filter(|e| !e.is_expired(now_ms) && self.loadable(e) && self.provenance_ok(e)) {
            by_name.entry((Arc::clone(&e.provides.namespace), Arc::clone(&e.provides.name))).or_default().push(e);
        }
        // The one rule `InstallableCatalog::resolve_bound` reads too.
        by_name
            .into_iter()
            .filter_map(|(name, lines)| self.publisher_bindings.first_bound(&self.trusted_publishers, lines).map(|rank| (name, rank)))
            .collect()
    }

    /// SR5: whether `entry` loses its name to a bound key that comes first (`holders` from [`name_holders`](Self::name_holders)).
    fn is_contested(&self, holders: &HashMap<(Arc<str>, Arc<str>), usize>, entry: &InstallableEntry) -> bool {
        holders
            .get(&(Arc::clone(&entry.provides.namespace), Arc::clone(&entry.provides.name)))
            .is_some_and(|&rank| self.standing(entry) != PublisherStanding::Bound { rank })
    }

    /// #1060: whether a line of this standing is refused `namespace_not_bound` here — its signer bound elsewhere or
    /// nowhere — **unless the line is in a substrate namespace or names a plumbing mark**, which eligibility refuses
    /// `reserved_namespace` for every publisher (SR9): the refusal no binding could lift is the one named. (Before
    /// #1060 an unbound key's such line reached eligibility and was named so; this keeps that name now that the key is
    /// refused too, and gives a key bound elsewhere the same one.) The rule is
    /// [`PublisherStanding::refuses_install`], which `mycelium-artifact verify --unit` reads too (#1081).
    fn refused_by_standing(&self, standing: PublisherStanding, entry: &InstallableEntry) -> bool {
        standing.refuses_install(entry)
    }

    /// SR5 at the demand pass, for a line this node would otherwise act on: `namespace_not_bound` when its signer is
    /// bound elsewhere or (#1060) bound nowhere; `contested` when it is loadable and a bound key earlier in the trusted list holds its name (a
    /// proposal holds no name and is never contested). Counted; the caller traces the reason.
    fn binding_refusal(
        &self,
        standing: PublisherStanding,
        loadable: bool,
        holders: &HashMap<(Arc<str>, Arc<str>), usize>,
        entry: &InstallableEntry,
        pass: &'static str,
    ) -> Option<&'static str> {
        if self.refused_by_standing(standing, entry) {
            self.count_not_bound(pass, standing, entry);
            Some("namespace_not_bound")
        } else if loadable && self.is_contested(holders, entry) {
            self.count_contested(pass, entry);
            Some("contested")
        } else {
            None
        }
    }

    /// A `namespace_not_bound` refusal: every one counted under `namespace_not_bound`; one whose key is bound nowhere
    /// also under `unbound_refused` and `mycelium_artifact_publisher_unbound_total{at=pass}` (#1060, §243).
    fn count_not_bound(&self, pass: &'static str, standing: PublisherStanding, entry: &InstallableEntry) {
        self.not_bound.fetch_add(1, Ordering::Relaxed);
        metrics::counter!("mycelium_artifact_namespace_not_bound_total", "pass" => pass).increment(1);
        if standing == PublisherStanding::Unbound {
            self.unbound_refused.fetch_add(1, Ordering::Relaxed);
            metrics::counter!("mycelium_artifact_publisher_unbound_total", "at" => pass).increment(1);
            tracing::debug!(pass, ns = %entry.provides.namespace, name = %entry.provides.name,
                "a line signed by a trusted publisher no binding names is not installed (namespace_not_bound): bind the key in [hosts].publisher_namespaces");
        } else {
            tracing::debug!(pass, ns = %entry.provides.namespace, name = %entry.provides.name,
                "a line signed by a publisher bound to other namespaces is not installed (namespace_not_bound)");
        }
    }

    fn count_contested(&self, pass: &'static str, entry: &InstallableEntry) {
        self.contested.fetch_add(1, Ordering::Relaxed);
        metrics::counter!("mycelium_artifact_publisher_contested_total", "pass" => pass).increment(1);
        tracing::debug!(pass, ns = %entry.provides.namespace, name = %entry.provides.name,
            "a bound publisher earlier in the trusted list holds this name: this line is not installed (contested)");
    }


    /// Attach the decision trace (plan I5). Every decision `provision_round` makes is then recorded
    /// from the values it already produced — nothing is re-evaluated, no decision changes — and never
    /// under `hosted`; the sink never blocks. The stamps (node, build, configuration digest, profile)
    /// are taken once, here, from the startup report. Off unless called.
    pub fn with_decision_trace(&mut self, sink: Arc<DecisionSink>) -> &mut Self {
        let report = self.agent.guarantee_report();
        self.trace = Some(Arc::new(Trace {
            sink,
            node: report.node_id.clone(),
            build: report.version.to_string(),
            config_digest: report.config_digest.clone(),
            profile: report.profile.as_ref().map(|p| (p.name.to_string(), p.revision)),
        }));
        self
    }

    fn round_trace(&self) -> Option<RoundTrace<'_>> {
        self.trace.as_deref().map(|trace| RoundTrace { trace, round: self.rounds })
    }

    /// True if this node *can* host `entry`: a runtime is registered for its kind, it fits the
    /// install budget, and its declared requirements fit this node's **resource headroom**
    /// (§4.4: `headroom × available − reserved-by-in-flight`; memory globally, disk at the
    /// runtime's `resource_root`; undeclared requirements and unmeasurable resources are
    /// permissive). A miss is silent non-participation — some node that fits elects; this is
    /// the fleet's placement algorithm, with no scheduler and no resource gossip — plus a
    /// tripwire tick, see [`ineligible_skips`](Self::ineligible_skips).
    pub(crate) fn eligibility(&self, entry: &InstallableEntry) -> Result<(), &'static str> {
        // SR9 (after post-360 row R's `llm-meta`): a namespace the substrate gives a meaning — a model's metadata ad,
        // a schedule's candidacy, a stem's shed marks, the librarian's ad, a node's locality — carries the substrate's
        // own promise to every member; a plumbing mark (a role the fleet elects, `{x}.primary` and its kin, a
        // provisioning tier, the reason blob cache — review round 1, M1) is a node's promise about its own role,
        // written by its own loop. A line's `provides` there would let a publisher say it for whichever node installs
        // the line; refused for every publisher, signed or not. One predicate (`is_reserved_for_the_substrate`), read
        // here on the demand pass, the shadow lane and the presence pass alike, and by a stem's staging. The advertise
        // doors keep their own, narrower check: the substrate advertises these itself.
        if mycelium::capability::is_reserved_for_the_substrate(&entry.provides.namespace, &entry.provides.name) {
            self.ineligible.fetch_add(1, Ordering::Relaxed);
            metrics::counter!("mycelium_artifact_ineligible_skips_total", "reason" => "reserved_namespace")
                .increment(1);
            tracing::warn!(ns = %entry.provides.namespace, name = %entry.provides.name,
                "an entry providing a substrate namespace or a plumbing mark is not installed: the substrate speaks there for itself");
            return Err("reserved_namespace");
        }
        if !self.kind_declared(entry.kind) {
            self.ineligible.fetch_add(1, Ordering::Relaxed);
            metrics::counter!("mycelium_artifact_ineligible_skips_total", "reason" => "kind_not_declared")
                .increment(1);
            tracing::debug!(ns = %entry.provides.namespace, name = %entry.provides.name,
                kind = ?entry.kind, "kind not declared in [hosts].kinds — not electing");
            return Err("kind_not_declared");
        }
        let Some(runtime) = self.runtimes.get(&entry.kind) else {
            self.ineligible.fetch_add(1, Ordering::Relaxed);
            metrics::counter!("mycelium_artifact_ineligible_skips_total", "reason" => "no_runtime")
                .increment(1);
            tracing::debug!(ns = %entry.provides.namespace, name = %entry.provides.name,
                kind = ?entry.kind, "no runtime registered for kind — not electing");
            return Err("no_runtime");
        };
        if let Some(max) = self.install_budget_bytes
            && entry.size_bytes > max
        {
            self.ineligible.fetch_add(1, Ordering::Relaxed);
            metrics::counter!("mycelium_artifact_ineligible_skips_total", "reason" => "budget")
                .increment(1);
            tracing::debug!(ns = %entry.provides.namespace, name = %entry.provides.name,
                size = entry.size_bytes, budget = max, "entry exceeds install budget — not electing");
            return Err("budget");
        }
        // SR3: an entry whose signed `mem_bytes` is above the runtime's memory cap (`[hosts].memory_limit_bytes` for a
        // wasm component) is refused here — never installed to run with less memory than it signed for. A runtime
        // with no cap (blob) leaves `mem_bytes` to the headroom check below.
        if let Some(cap) = runtime.memory_cap()
            && entry.requires.mem_bytes > cap
        {
            self.ineligible.fetch_add(1, Ordering::Relaxed);
            metrics::counter!("mycelium_artifact_ineligible_skips_total", "reason" => "memory_cap")
                .increment(1);
            tracing::debug!(ns = %entry.provides.namespace, name = %entry.provides.name,
                require = entry.requires.mem_bytes, cap, "memory requirement exceeds the host's memory cap — not electing");
            return Err("memory_cap");
        }
        // SR3 (#1047's review, M3): with a host policy attached, the provisioner installs nothing **looser** than the
        // policy the node reports — read live, as `policy_allows` reads it. (a) The policy states `host.install_signed`'s
        // conditions and this provisioner requires no provenance (`require_provenance` not called: every entry passes);
        // (b) the policy names a fuel budget for the entry's publisher class and this runtime would run it unmetered.
        if let Some(policy) = self.agent.host_policy() {
            let policy_keys: Vec<KeyId> =
                policy.trusted_publishers.iter().filter_map(|k| crate::tools::publisher_from_str(k).ok()).collect();
            let signed = !policy.accept_unsigned && !policy.trusted_publishers.is_empty();
            let reason = if signed && self.trusted_publishers.is_empty() {
                Some(("policy_provenance", "the attached host policy requires signed entries and this provisioner requires no provenance (require_provenance)"))
            } else if signed && self.trusted_publishers.iter().any(|k| !policy_keys.contains(k)) {
                Some(("policy_provenance", "this provisioner trusts a publisher key the attached host policy does not list"))
            } else if signed && !self.binds_as(policy) {
                // SR5: the policy binds a key to namespaces and this provisioner does not bind it to the same ones
                // (`bind_publishers` not called, or called with other bindings) — `host.install_namespaced` would read
                // a binding this provisioner does not enforce.
                Some(("policy_binding", "the attached host policy binds a publisher key to namespaces and this provisioner does not bind it to the same ones (bind_publishers)"))
            } else if let Some(budget) = runtime.fuel_budget_for(entry.signer_id().as_ref()) {
                let operator = policy
                    .operator_publishers
                    .iter()
                    .filter_map(|k| crate::tools::publisher_from_str(k).ok())
                    .any(|k| Some(k) == entry.signer_id());
                let named = if operator { policy.operator_fuel_per_call } else { policy.fuel_per_call };
                named
                    .is_some_and(|n| budget.is_none_or(|b| b > n))
                    .then_some(("policy_fuel", "the attached host policy names a fuel budget for this entry's publisher and this runtime would run it unmetered, or under a larger one (set_fuel_policy)"))
            } else {
                None
            };
            if let Some((reason, why)) = reason {
                self.ineligible.fetch_add(1, Ordering::Relaxed);
                metrics::counter!("mycelium_artifact_ineligible_skips_total", "reason" => reason).increment(1);
                tracing::warn!(ns = %entry.provides.namespace, name = %entry.provides.name, "{why} — not electing");
                return Err(reason);
            }
        }
        if let Some((probe, headroom)) = &self.resource_policy
            && (entry.requires.mem_bytes > 0 || entry.requires.disk_bytes > 0)
        {
            let reserved = self.reserved_requirements();
            let usable = |avail: u64| (avail as f64 * headroom) as u64;
            if entry.requires.mem_bytes > 0
                && let Some(avail) = probe.available_memory_bytes()
                && entry.requires.mem_bytes.saturating_add(reserved.mem_bytes) > usable(avail)
            {
                self.ineligible.fetch_add(1, Ordering::Relaxed);
                metrics::counter!("mycelium_artifact_ineligible_skips_total", "reason" => "memory")
                    .increment(1);
                tracing::debug!(ns = %entry.provides.namespace, name = %entry.provides.name,
                    require = entry.requires.mem_bytes, reserved = reserved.mem_bytes,
                    available = avail, headroom, "memory requirement exceeds headroom — not electing");
                return Err("memory");
            }
            if entry.requires.disk_bytes > 0
                && let Some(root) = runtime.resource_root()
                && let Some(avail) = probe.available_disk_bytes(root)
                && entry.requires.disk_bytes.saturating_add(reserved.disk_bytes) > usable(avail)
            {
                self.ineligible.fetch_add(1, Ordering::Relaxed);
                metrics::counter!("mycelium_artifact_ineligible_skips_total", "reason" => "disk")
                    .increment(1);
                tracing::debug!(ns = %entry.provides.namespace, name = %entry.provides.name,
                    require = entry.requires.disk_bytes, reserved = reserved.disk_bytes,
                    available = avail, headroom, "disk requirement exceeds headroom — not electing");
                return Err("disk");
            }
        }
        // Its bytes are being fetched beside the rounds, or their holder does not answer: another line may do meanwhile.
        if self.at_hand.as_ref().is_some_and(|here| !here(&entry.artifact)) {
            tracing::debug!(ns = %entry.provides.namespace, name = %entry.provides.name, artifact = %entry.artifact, "the artifact is not staged yet — not electing");
            return Err("not_staged");
        }
        Ok(())
    }

    /// Tripwire counter: skip events for resolvable-but-ineligible entries (no runtime for the
    /// kind, or over the install budget). One tick per skipped entry per round.
    pub fn ineligible_skips(&self) -> u64 {
        self.ineligible.load(Ordering::Relaxed)
    }

    /// Add a capability-presence invariant (M14 supervision): keep ≥ `min_providers` live providers
    /// of `filter` alive, re-provisioning from the catalog when the count drops (a dead provider's
    /// `cap/` evaporates → count falls → re-satisfied). Drives bring-up *without* organic demand.
    pub fn supervise(&mut self, filter: CapFilter, min_providers: usize) {
        self.policies.push(SupervisionPolicy { filter, min_providers, max_providers: None });
    }

    /// Like [`supervise`](Self::supervise) but with an upper bound (Track 2b elastic sizing): keep
    /// the live provider count within `[min, max]`. Below `min` → bring up (soft self-election); above
    /// `max` → the hosts ranked beyond `max` **withdraw** (cooperative self-removal; ranked, so hosts with
    /// the same view agree on which). Bounds are convergence targets, not guarantees, consistent with
    /// the membership governor.
    pub fn supervise_band(&mut self, filter: CapFilter, min_providers: usize, max_providers: usize) {
        self.policies.push(SupervisionPolicy {
            filter,
            min_providers,
            max_providers: Some(max_providers),
        });
    }

    /// **Stop what this provisioner started** (ER5): withdraw every advertisement it made and retire every
    /// install ([`Installed::retire`] — it stops serving and keeps placed bytes, so a later start on this node
    /// reuses them). An install still in flight is not waited for: when it finishes it finds the provisioner
    /// closed, is neither advertised nor served, and is retired. A round after this starts nothing. Dropping
    /// the provisioner does the same; calling this twice is harmless.
    ///
    /// Synchronous — a lock, a channel drop per install, and a signal to each advertisement's task to
    /// tombstone it (that task writes the tombstone, shortly after) — so it is safe in the drop of an aborted
    /// task. The teardown runs after the lock is released.
    pub fn shutdown(&mut self) {
        let taken = {
            let mut hosted = self.hosted.lock().unwrap_or_else(|e| e.into_inner());
            hosted.closed = true;
            std::mem::take(&mut hosted.map)
        };
        for state in taken.into_values() {
            match state {
                HostedState::Live(LiveHosted { _cap: cap, installed, .. }) => {
                    drop(cap); // signals the advertisement's task to tombstone the cap/ entry
                    installed.retire();
                }
                // The pull runs on (install tasks are not aborted); its loading tier ends now.
                HostedState::Installing { loading, .. } => stop_loading(&loading),
            }
        }
        self.shed_regs.clear();
    }

    /// Row 21, taken once (ER4-F2): a panic in an install task's hold must not wedge every later round, so a
    /// poisoned lock is read through — each hold leaves the map consistent before anything in it can panic.
    fn hosted(&self) -> std::sync::MutexGuard<'_, Hosted> {
        self.hosted.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Has [`shutdown`](Self::shutdown) run?
    fn is_closed(&self) -> bool {
        self.hosted().closed
    }

    /// Stop hosting `artifact`: tombstone its `cap/` advertisement and let the runtime tear down
    /// ([`Installed::uninstall`] — stop serving, a call in flight answered; delete placed bytes). An **in-flight**
    /// install is cancelled by removing its reservation; the install task's token check tears the
    /// finished result down on completion. Cooperative self-removal — the symmetric counterpart
    /// to [`try_start_install_as`](Self::try_start_install_as).
    pub(crate) fn withdraw(&mut self, artifact: &ArtifactId) -> bool {
        let removed = self.hosted().map.remove(artifact);
        match removed {
            Some(HostedState::Live(live)) => {
                live.installed.uninstall(); // dropping live._cap tombstones the cap/ entry
                true
            }
            Some(HostedState::Installing { loading, .. }) => {
                stop_loading(&loading); // the pull runs on until it resolves; it advertises nothing more
                true
            }
            None => false,
        }
    }

    /// Number of capabilities this node is hosting **live** via provisioning. In-flight installs
    /// are not counted — see [`installing_count`](Self::installing_count).
    pub fn hosted_count(&self) -> usize {
        self.hosted()
            .map
            .values()
            .filter(|s| matches!(s, HostedState::Live(_)))
            .count()
    }

    /// Resolves once no install is in flight — each install has succeeded, failed, passed its deadline
    /// ([`set_install_deadline`](Self::set_install_deadline)) or panicked — waking on each install's resolution rather
    /// than polling. Returns at once when none is in flight.
    #[cfg(test)]
    pub(crate) async fn installs_resolved(&self) {
        loop {
            let notified = self.install_resolved.notified();
            tokio::pin!(notified);
            notified.as_mut().enable(); // registered before the check, so a resolution between the two is not lost
            if self.installing_count() == 0 {
                return;
            }
            notified.await;
        }
    }

    /// Number of installs currently in flight (reserved, background task running).
    pub fn installing_count(&self) -> usize {
        self.hosted()
            .map
            .values()
            .filter(|s| matches!(s, HostedState::Installing { .. }))
            .count()
    }

    /// True if `artifact` is reserved or live on this node.
    fn is_hosted(&self, artifact: &ArtifactId) -> bool {
        self.hosted().map.contains_key(artifact)
    }

    /// The artifact holding the capability name `(ns, name)` here, reserved or live (ER4, [`name_holder`]).
    fn name_held(&self, ns: &str, name: &str) -> Option<ArtifactId> {
        name_holder(&self.hosted().map, ns, name)
    }

    /// What `artifact` is hosted as here — `{ns}/{name}` — if it is reserved or live (D4b, R17-01).
    fn hosted_as(&self, artifact: &ArtifactId) -> Option<String> {
        let hosted = self.hosted();
        hosted.map.get(artifact).map(|state| {
            let (ns, name) = state.serves();
            format!("{ns}/{name}")
        })
    }

    /// The live install this node can withdraw for `filter`, if any — read from what each install
    /// advertises, so an entry since removed from the catalogue, or a different entry for the same band,
    /// still counts; a shadow never matches (its name is the shadow name), and an `Installing` reservation
    /// is not a provider yet.
    fn hosted_artifact_for(&self, filter: &CapFilter) -> Option<ArtifactId> {
        let hosted = self.hosted();
        hosted.map.iter().find_map(|(artifact, state)| match state {
            HostedState::Live(live) if filter.matches(&live.provides) => Some(*artifact),
            _ => None,
        })
    }

    /// Start bringing one capability live on this node: **reserve** the artifact, then run the
    /// kind's runtime install as a background task (pull + verify + install), advertising the
    /// declared-provide and flipping the reservation to `Live` on success (on failure the
    /// reservation is dropped, so a later round retries — restart ≡ provisioning). Returns why it
    /// did or did not start (`StartOutcome`) — the value the trace records. Shared by the demand and
    /// presence paths — the one resolve-and-pull path the architecture promises. Into the shadow lane
    /// when `shadow` (D20): the entry is installed and served under [`shadow_name`], so it is
    /// resolvable for comparison and never for the incumbent's demand.
    fn try_start_install_as(&self, mut entry: InstallableEntry, shadow: bool) -> StartOutcome {
        if shadow {
            entry.provides.name = Arc::from(shadow_name(&entry.provides.name));
        }
        let Some(runtime) = self.runtimes.get(&entry.kind).filter(|_| self.kind_declared(entry.kind)).map(Arc::clone) else {
            return StartOutcome::NoRuntime; // eligible() screens this; belt-and-braces for direct callers
        };

        static INSTALL_SEQ: AtomicU64 = AtomicU64::new(0);
        let token = INSTALL_SEQ.fetch_add(1, Ordering::Relaxed);
        // The contract's reserve step comes before the reservation it protects (persist-then-act
        // in the ledger's terms): a node that holds too few install rights does not enter
        // `Installing`. Reads and releases the ledger before `hosted` is taken (row 37 → row 21,
        // never nested).
        if self.is_hosted(&entry.artifact) {
            return StartOutcome::AlreadyHosted;
        }
        // Before admission too: `admit_install` only checks `map.len()` against the ledger, but a refusal there ticks
        // the refusal counter and journals a rejection — a start the name refuses should cause neither. The hold below
        // decides.
        if let Some(holder) = self.name_held(&entry.provides.namespace, &entry.provides.name) {
            return StartOutcome::NameHeld(holder);
        }
        if !self.admit_install() {
            tracing::info!(ns = %entry.provides.namespace, name = %entry.provides.name,
                "install refused: the node holds too few install rights");
            return StartOutcome::RightsRefused;
        }
        let loading = new_loading();
        {
            // One hold (row 21): `closed`, the artifact, the name, then the insert — the lasting guard for every
            // caller (ER4: one capability name, one build; ER5: nothing reserved after a shutdown). No await here.
            let mut hosted = self.hosted();
            if hosted.closed {
                return StartOutcome::Closed;
            }
            let map = &mut hosted.map;
            if map.contains_key(&entry.artifact) {
                return StartOutcome::AlreadyHosted;
            }
            // The authority by construction: check and insert under one acquisition. While rounds take `&mut self`
            // the pre-check above always answers first, so no test reaches this arm; it is what keeps the guard true
            // for any caller that does not run the pre-check (ER20's chooser, a future concurrent caller).
            if let Some(holder) = name_holder(map, &entry.provides.namespace, &entry.provides.name) {
                return StartOutcome::NameHeld(holder);
            }
            let serves = (entry.provides.namespace.clone(), entry.provides.name.clone());
            map.insert(
                entry.artifact,
                HostedState::Installing { token, reserved: entry.requires, loading: Arc::clone(&loading), serves },
            );
        }
        metrics::counter!("mycelium_artifact_installs_started_total").increment(1);

        let agent = Arc::clone(&self.agent);
        let source = Arc::clone(&self.source);
        let hosted = Arc::clone(&self.hosted);
        let trace = self.trace.clone();
        let round = self.rounds;
        let deadline_ms = u64::try_from(self.install_deadline.as_millis()).unwrap_or(u64::MAX);
        let (watch_trace, watch_trigger, watch_target) =
            (trace.clone(), format!("round {round} · install token {token}"), cap_target(&entry));
        let task = tokio::spawn(async move {
            let artifact = entry.artifact;
            let provides = entry.provides.clone();
            let target = format!("{}/{}", provides.namespace, provides.name);
            let _guard = InstallTaskGuard { hosted: Arc::clone(&hosted), artifact, token, loading: Arc::clone(&loading) };
            // `prov.install`'s record, after `hosted` is released (G7), from the outcome the task has.
            let record = |outcome: OutcomeKind, reason: &str, effect: Option<String>| {
                if let Some(t) = &trace {
                    t.record("prov.install", format!("round {round} · install token {token}"), outcome, reason, target.clone(), Vec::new(), effect);
                }
            };

            // Loading tier: while the install runs, `{ns}/loading` is advertised with a `pct`
            // attribute stepped in tens — the capability-tier convention the llm_agent example
            // established, here driven by real bytes from the runtime's pull. Each step
            // tombstones-then-re-advertises (that order makes the advertise the LWW winner);
            // the whole tier drops when the install resolves, or earlier when a shutdown or a withdraw
            // stops it (the reservation holds the same tier). Lock-order table row 22.
            let progress: ProgressFn = {
                let loading = Arc::clone(&loading);
                let agent = Arc::clone(&agent);
                let ns = provides.namespace.clone();
                Arc::new(move |fetched, total| {
                    if total == 0 {
                        return;
                    }
                    let step = (fetched.saturating_mul(100) / total).min(100) / 10 * 10;
                    let mut tier = loading.lock().unwrap_or_else(|e| e.into_inner());
                    if tier.stopped || tier.step == step {
                        return;
                    }
                    tier.step = step;
                    let mut cap = Capability::new(ns.clone(), "loading");
                    cap.attributes.insert("pct".into(), CapValue::Integer(step as i64));
                    // The new step registers first, then the previous step's registration goes: a registration's
                    // withdrawal writes nothing over a newer one of the key (ER10, lock-order row 83), so the
                    // replaced step tombstones nothing — and neither does a stopped sibling tier's, which advertises
                    // the same `cap/{node}/{ns}/loading` (ER5-F3).
                    let previous = tier.reg.replace(agent.capabilities().advertise_capability(cap, ADVERTISE_INTERVAL));
                    drop(previous);
                })
            };
            let ctx = RuntimeCtx { agent: Arc::clone(&agent), trace: trace.clone(), install_token: token, shadow };

            // ER4-F1: bounded. `biased` so an install that resolves as the deadline fires is taken as resolved. The
            // deadline's sleep goes through the replay seam; a sleep cancelled because the install resolved first
            // records nothing.
            let result = tokio::select! {
                biased;
                result = runtime.install(entry, source, ctx, progress) => Some(result),
                () = mycelium::sim_seam::sleep_ms(INSTALL_DEADLINE_STREAM, deadline_ms) => None,
            };
            stop_loading(&loading); // install resolved, or its deadline passed — the loading tier ends
            let Some(result) = result else {
                metrics::counter!("mycelium_artifact_installs_failed_total", "stage" => "deadline").increment(1);
                tracing::warn!(ns = %provides.namespace, name = %provides.name, deadline_ms,
                    "provisioning failed: the install did not resolve by its deadline — the name is released and a later round retries");
                release_reservation(&hosted, &artifact, token);
                record(OutcomeKind::Refusal, "deadline", None);
                return;
            };

            match result {
                Ok(installed) => {
                    /// What a finished install is, once the lock has decided it.
                    enum Landed {
                        Live,
                        /// Withdrawn, or superseded by a later token: torn down, placed bytes removed.
                        Withdrawn(Box<dyn Installed>),
                        /// The provisioner shut down (ER5): retired, placed bytes kept.
                        Closed(Box<dyn Installed>),
                    }
                    // One hold decides it (ER5, lock-order row 21): when the reservation is still ours and
                    // the provisioner open, activate, advertise and go live here — advertising only after a successful
                    // install, so a resolvable `cap/` entry always has a live receiver behind it (activation registers
                    // the serve path first; ER5-F1). A shutdown takes the map under
                    // this same lock, so it either retires this install `Live` or this sees `closed` and
                    // never advertises. Otherwise ownership comes back out, and the teardown runs below,
                    // *outside* the lock.
                    let landed = {
                        let mut hosted = hosted.lock().unwrap_or_else(|e| e.into_inner());
                        let ours = matches!(hosted.map.get(&artifact),
                            Some(HostedState::Installing { token: t, .. }) if *t == token);
                        if hosted.closed {
                            Landed::Closed(installed)
                        } else if ours {
                            // ER5-F1: start serving only now, the reservation confirmed — a stale install (closed, or
                            // another token's) is never activated, so it never serves. Then advertise, in this hold.
                            let mut installed = installed;
                            installed.activate();
                            let cap = agent.capabilities().advertise_capability(provides.clone(), ADVERTISE_INTERVAL);
                            hosted.map.insert(
                                artifact,
                                HostedState::Live(LiveHosted { _cap: cap, installed, provides: provides.clone(), shadow }),
                            );
                            Landed::Live
                        } else {
                            Landed::Withdrawn(installed)
                        }
                    };
                    match landed {
                        Landed::Live => {
                            metrics::counter!("mycelium_artifact_installs_completed_total")
                                .increment(1);
                            tracing::info!(ns = %provides.namespace, name = %provides.name,
                                "provisioned + serving capability");
                            record(OutcomeKind::Action, "completed", Some(format!("install token {token}: live, advertised")));
                        }
                        Landed::Withdrawn(installed) => {
                            // Withdrawn (or superseded) while installing: nothing references this
                            // install — tear it down; it was never advertised.
                            installed.uninstall();
                            tracing::info!(ns = %provides.namespace, name = %provides.name,
                                "install finished after withdraw — torn down");
                            record(OutcomeKind::NoAction, "superseded", None);
                        }
                        Landed::Closed(installed) => {
                            // The provisioner shut down while this installed: stop it, keep what it
                            // placed (a stop does not delete a blob it has just pulled).
                            installed.retire();
                            tracing::info!(ns = %provides.namespace, name = %provides.name,
                                "install finished after the provisioner shut down — retired, not advertised");
                            record(OutcomeKind::NoAction, "superseded", None);
                        }
                    }
                }
                Err(e) => {
                    metrics::counter!("mycelium_artifact_installs_failed_total",
                        "stage" => e.stage()).increment(1);
                    tracing::warn!(ns = %provides.namespace, name = %provides.name, %e,
                        "provisioning failed");
                    release_reservation(&hosted, &artifact, token);
                    record(OutcomeKind::Refusal, e.stage(), None);
                }
            }
        });
        watch_install_task(task, watch_trace, watch_trigger, watch_target, Arc::clone(&self.install_resolved));
        StartOutcome::Started
    }

    /// `eligible()`, with its `prov.eligible` record: the reason the live evaluation produced, never a
    /// second evaluation (the check has side effects — counters — and is evaluated exactly once).
    fn eligible_traced(&self, entry: &InstallableEntry, target: &str) -> bool {
        let verdict = self.eligibility(entry);
        if let Some(t) = self.round_trace() {
            match verdict {
                Ok(()) => t.record("prov.eligible", OutcomeKind::Action, "eligible", target.to_string(), Vec::new(), None),
                Err(reason) => t.record("prov.eligible", OutcomeKind::Refusal, reason, target.to_string(), Vec::new(), None),
            }
        }
        verdict.is_ok()
    }

    /// `self_elects()`, with its `prov.self_election` record — one draw, recorded after it was made.
    fn self_elects_traced(&self, target: &str) -> bool {
        let elected = self.self_elects();
        if let Some(t) = self.round_trace() {
            let (outcome, reason) = if elected { (OutcomeKind::Action, "elected") } else { (OutcomeKind::Deferral, "declined") };
            t.record("prov.self_election", outcome, reason, target.to_string(),
                vec![InputSnapshot::new("StemOptions::self_elect_p", format!("p={}", self.self_elect_p), Provenance::Configured)], None);
        }
        elected
    }

    /// The record for an install the demand or presence pass tried to start, from the outcome the
    /// start produced; a rights refusal also records `prov.rights_admission`.
    fn record_start(&self, target: &str, rule: &str, acted: &str, outcome: StartOutcome, inputs: Vec<InputSnapshot>) {
        let Some(t) = self.round_trace() else { return };
        match outcome {
            StartOutcome::Started => t.record(rule, OutcomeKind::Action, acted, target.to_string(), inputs, Some("start_install".into())),
            StartOutcome::AlreadyHosted => t.record(rule, OutcomeKind::Refusal, "already_hosted", target.to_string(), inputs, None),
            StartOutcome::NoRuntime => t.record(rule, OutcomeKind::Refusal, "ineligible", target.to_string(), inputs, None),
            StartOutcome::NameHeld(holder) => {
                let mut inputs = inputs;
                inputs.push(holder_input(&holder));
                t.record(rule, OutcomeKind::Deferral, "capability_already_held", target.to_string(), inputs, None)
            }
            // A round after a shutdown returns before it records anything; so does a start that finds it closed.
            StartOutcome::Closed => {}
            StartOutcome::RightsRefused => {
                t.record("prov.rights_admission", OutcomeKind::Refusal, "allocation_exhausted", target.to_string(),
                    vec![InputSnapshot::new("InstallRights::ledger (lock-order row 37)", "allocation exhausted", Provenance::Local)], None);
                t.record(rule, OutcomeKind::Refusal, "rights_refused", target.to_string(), inputs, None);
            }
        }
    }

    /// True if this node should self-elect to act this round (herd damping).
    fn self_elects(&self) -> bool {
        // Through the seam: under `sim` the draw is a recorded kernel choice, so a replay reproduces
        // who installed (the `select` stream, as the capability resolver's tie-break). Raw `fastrand`
        // here was invisible to a recording (2026-10-03).
        f64::from(mycelium::sim_seam::rng_f32("select")) < self.self_elect_p
    }

    /// One convergence pass over **both** desired-state sources, returning how many installs were
    /// newly **started** (installs run as background tasks — poll
    /// [`hosted_count`](Self::hosted_count) / the capability ring for completion). Idempotent —
    /// already-reserved/hosted/satisfied entries are skipped.
    ///
    /// 1. **Demand-driven** (M15): a catalog entry whose declared-provide has demand but no live
    ///    provider → bring it live (relieves demand).
    /// 2. **Presence-driven** (M14 supervision): a policy whose live provider count is below
    ///    `min_providers` → resolve the catalog and bring a provider live. Self-healing falls out:
    ///    a dead provider's `cap/` evaporates, the count drops, this fires again — restart and
    ///    first-time provisioning are the same path.
    ///
    /// After [`shutdown`](Self::shutdown) a round does nothing and returns 0.
    pub fn provision_round(&mut self) -> usize {
        if self.is_closed() {
            return 0;
        }
        let mut started = 0;
        if self.rounds == 0 {
            self.warn_bindings_outside_the_trust_list();
        }
        self.rounds += 1;
        let hosted_now = self.hosted_count();
        // One reading of the clock for the whole round, so both passes and the contest agree on what has expired.
        let now_ms = mycelium::sim_seam::wall_now_ms();
        self.judge_lines();
        self.note_lines(now_ms);

        // ── Probe-gated health (§4.2) ────────────────────────────────────────
        // A Live install whose probe fails is withdrawn — advertisement retracted, runtime
        // torn down — and the demand/presence passes reinstall it as soon as the retracted
        // ad clears the local capability view (typically the next round; the tombstone write
        // is not synchronous with this pass): restart ≡ provisioning. Health is the hosting
        // node's own observation; there is no fleet health protocol. Probes run under the
        // hosted lock — they must be cheap and non-blocking (see `Installed::probe`).
        let unhealthy: Vec<ArtifactId> = {
            let map = &self.hosted().map;
            map.iter()
                .filter_map(|(artifact, state)| match state {
                    HostedState::Live(live) if !live.installed.probe() => Some(*artifact),
                    _ => None,
                })
                .collect()
        };
        let any_unhealthy = !unhealthy.is_empty();
        for artifact in unhealthy {
            metrics::counter!("mycelium_artifact_probe_withdrawals_total").increment(1);
            tracing::warn!(artifact = %artifact,
                "hosted install failed its probe — withdrawing (this round reinstalls if still wanted)");
            self.withdraw(&artifact);
            if let Some(t) = self.round_trace() {
                t.record("prov.health_pass", OutcomeKind::Action, "probe_failed", artifact.to_string(), Vec::new(), Some(format!("withdraw {artifact}")));
            }
        }
        if !any_unhealthy
            && hosted_now > 0
            && let Some(t) = self.round_trace()
        {
            t.record("prov.health_pass", OutcomeKind::NoAction, "all_healthy", format!("{hosted_now} live"), Vec::new(), None);
        }

        // ── Promotion (D20) ──────────────────────────────────────────────────
        // A shadow whose entry has since been accepted (or has left the catalogue) is withdrawn,
        // so the demand pass below can bring the accepted entry live under its own name once
        // demand is unmet. Acceptance travels as the same catalogue line, rewritten.
        for artifact in self.shadow_artifacts() {
            let proposal = self.catalog.entries().iter().find(|e| e.artifact == artifact && e.proposed && self.provenance_ok(e) && !self.loadable(e));
            let still_a_proposal = proposal.is_some();
            let for_other_fleets = proposal.is_some_and(|e| self.accepted_for_other_fleets(e));
            if !still_a_proposal {
                tracing::info!(artifact = %artifact, "shadow withdrawn: its entry was accepted or retired");
                self.withdraw(&artifact);
            }
            if let Some(t) = self.round_trace() {
                if for_other_fleets {
                    t.record("prov.promotion", OutcomeKind::Refusal, "acceptance_not_for_this_fleet", artifact.to_string(), Vec::new(), None);
                } else if still_a_proposal {
                    t.record("prov.promotion", OutcomeKind::NoAction, "still_proposed", artifact.to_string(), Vec::new(), None);
                } else {
                    t.record("prov.promotion", OutcomeKind::Action, "accepted_withdraw_shadow", artifact.to_string(), Vec::new(), Some(format!("withdraw {artifact}")));
                }
            }
        }

        // ── Demand-driven (M15) ──────────────────────────────────────────────
        let entries: Vec<InstallableEntry> = self.catalog.entries().to_vec();
        // SR5: which bound key holds each name this round, read by both passes, so they agree.
        let holders = self.name_holders(&entries, now_ms);
        // One build per CAPABILITY NAME, not per artifact: two catalogue lines providing one `(ns,name)` via
        // different artifacts would both read demand as unmet (an install advertises only once it resolves)
        // and both start → two runtimes `rpc_rx` the same `cap.invoke/{ns}/{name}` kind, and
        // `deliver_to_handlers` fans out to both, so every invocation executes twice (audit 2026-07-15 pass 5).
        // The name is held in `hosted` for as long as its entry is reserved or live (ER4, R12-01; corrected
        // 2026-11-28 — the per-round set the audit added held for one round only, so the next round started the
        // sibling). The check here only says why and spends no draw; the reservation's hold is the guard.
        for entry in entries {
            let target = cap_target(&entry);
            // ER4-F2: a name ending `.shadow` is the shadow lane's — a line providing `x.shadow` would hold the name a
            // proposal of `x` is served under. `InstallableCatalog::from_kv` refuses it at load; a catalogue built in
            // code is refused here, by name, before anything else is read.
            // SR6: so is a namespace ending `.shadow` — the shadow lane keeps a proposal of `ns/x`'s state there
            // (`shadow_namespace`), and a line providing `ns.shadow/y` would share it.
            if crate::catalog::names_the_shadow_lane(&entry.provides.name) || crate::catalog::in_a_shadow_namespace(&entry.provides.namespace) {
                if let Some(t) = self.round_trace() {
                    t.record("prov.demand_response", OutcomeKind::Refusal, "reserved_name", target, Vec::new(), None);
                }
                continue;
            }
            if let Some(hosted_as) = self.hosted_as(&entry.artifact) {
                // D4b (R17-01): an artifact hosted as *another* capability is named, not reported `already_hosted`.
                let own = [target.clone(), format!("{}/{}", entry.provides.namespace, shadow_name(&entry.provides.name))];
                if let Some(t) = self.round_trace() {
                    if own.contains(&hosted_as) {
                        t.record("prov.demand_response", OutcomeKind::Refusal, "already_hosted", target, Vec::new(), None);
                    } else {
                        t.record("prov.demand_response", OutcomeKind::Refusal, "artifact_hosted_as", target,
                            vec![InputSnapshot::new("Provisioner::hosted (lock-order row 21) — what the artifact is hosted as",
                                format!("hosted as {hosted_as}"), Provenance::Local)], None);
                    }
                }
                continue;
            }
            if !self.provenance_ok(&entry) {
                if let Some(t) = self.round_trace() {
                    t.record("prov.demand_response", OutcomeKind::Refusal, "provenance_rejected", target, Vec::new(), None);
                }
                continue;
            }
            // Read after provenance, so it is the publisher's word. What an expired line installed before stays (D9, above).
            if entry.is_expired(now_ms) {
                if let Some(t) = self.round_trace() {
                    t.record("prov.demand_response", OutcomeKind::Refusal, "line_expired", target, Vec::new(), None);
                }
                continue;
            }
            // SR5: the signer is the key now (provenance verified). Where it stands is read here and acted on just before
            // eligibility (`binding_refusal`), so an idle catalogue line counts nothing.
            let standing = self.standing(&entry);
            // D20: a proposal without acceptance would be served as `{name}.shadow` — that is the name it holds.
            let loadable = self.loadable(&entry);
            let served = if loadable { entry.provides.name.to_string() } else { shadow_name(&entry.provides.name) };
            if let Some(holder) = self.name_held(&entry.provides.namespace, &served) {
                if let Some(t) = self.round_trace() {
                    t.record("prov.demand_response", OutcomeKind::Deferral, "capability_already_held", target, vec![holder_input(&holder)], None);
                }
                continue; // another build holds this name, reserved or live: it waits until that one goes
            }
            let filter =
                CapFilter::new(entry.provides.namespace.clone(), entry.provides.name.clone());
            let demand = self.agent.capabilities().demand(&filter);
            let inputs = || demand_inputs(&demand, hosted_now);
            // ER20 (R12-02): the requirements this line satisfies, attributes included — the presence path's
            // reading (`policy.filter.matches`). Until ER20 a name-only filter stood in for every requirement of
            // the name, so the first line of the name was installed whatever edition was asked for, and then
            // counted as the provider that kept the matching line out.
            let asked: Vec<CapFilter> = self
                .agent
                .capabilities()
                .requirement_filters(&entry.provides.namespace, &entry.provides.name)
                .into_iter()
                .filter(|f| f.matches(&entry.provides))
                .collect();
            if asked.is_empty() && !demand.demanding_nodes.is_empty() {
                if let Some(t) = self.round_trace() {
                    t.record("prov.demand_response", OutcomeKind::NoAction, "no_matching_demand", target, inputs(), None);
                }
                continue;
            }
            if !loadable {
                // D20: a proposal without acceptance loads only into the shadow lane, and only
                // where the capability is wanted at all — beside the incumbent, taking none of
                // its demand. One shadow per name (`name_held` on `{name}.shadow`, above).
                if demand.demanding_nodes.is_empty() {
                    if let Some(t) = self.round_trace() {
                        t.record("prov.demand_response", OutcomeKind::NoAction, "no_demand", target, inputs(), None);
                    }
                    continue;
                }
                if let Some(reason) = self.binding_refusal(standing, false, &holders, &entry, "demand") {
                    if let Some(t) = self.round_trace() {
                        t.record("prov.demand_response", OutcomeKind::Refusal, reason, target, inputs(), None);
                    }
                    continue;
                }
                if !self.eligible_traced(&entry, &target) {
                    if let Some(t) = self.round_trace() {
                        t.record("prov.demand_response", OutcomeKind::Refusal, "ineligible", target, inputs(), None);
                    }
                    continue;
                }
                if !self.self_elects_traced(&target) {
                    if let Some(t) = self.round_trace() {
                        t.record("prov.demand_response", OutcomeKind::Deferral, "self_election_declined", target, inputs(), None);
                    }
                    continue;
                }
                let outcome = self.try_start_install_as(entry, true);
                if outcome == StartOutcome::Started {
                    metrics::counter!("mycelium_artifact_shadow_installs_total").increment(1);
                    started += 1;
                }
                self.record_start(&target, "prov.demand_response", "unmet_demand_shadow", outcome, inputs());
                continue;
            }
            // Unmet when some requirement this line satisfies has no provider that satisfies it.
            let unmet = asked.iter().any(|f| self.agent.capabilities().demand(f).providers.is_empty());
            if !unmet {
                if let Some(t) = self.round_trace() {
                    let reason = if demand.demanding_nodes.is_empty() { "no_demand" } else { "provider_present" };
                    t.record("prov.demand_response", OutcomeKind::NoAction, reason, target, inputs(), None);
                }
                continue;
            }
            // Eligibility is checked only for entries this node would otherwise act on — an
            // idle catalog must not tick the tripwire every round. SR5's binding likewise.
            if let Some(reason) = self.binding_refusal(standing, true, &holders, &entry, "demand") {
                if let Some(t) = self.round_trace() {
                    t.record("prov.demand_response", OutcomeKind::Refusal, reason, target, inputs(), None);
                }
                continue;
            }
            if !self.eligible_traced(&entry, &target) {
                if let Some(t) = self.round_trace() {
                    t.record("prov.demand_response", OutcomeKind::Refusal, "ineligible", target, inputs(), None);
                }
                continue;
            }
            if !self.self_elects_traced(&target) {
                if let Some(t) = self.round_trace() {
                    t.record("prov.demand_response", OutcomeKind::Deferral, "self_election_declined", target, inputs(), None);
                }
                continue;
            }
            let outcome = self.try_start_install_as(entry, false);
            if outcome == StartOutcome::Started {
                started += 1;
            }
            self.record_start(&target, "prov.demand_response", "unmet_demand_live", outcome, inputs());
        }

        // ── Presence-driven (M14 supervision) ────────────────────────────────
        let policies = self.policies.clone();
        for policy in &policies {
            // Live provider count is freshness-aware: a crashed provider's cap/ entry ages out,
            // so `providers` reflects only currently-live providers (this is the self-heal trigger).
            let target = format!("{}/{}", policy.filter.namespace, policy.filter.name);
            // ER4-F2: a floor on a `.shadow` name could only be met by a line the catalogue refuses (a filter matches
            // the name exactly), so it is refused by name and installs nothing. SR6: likewise a floor in a namespace
            // ending `.shadow`, which would otherwise install a line the demand pass refuses.
            if crate::catalog::names_the_shadow_lane(&policy.filter.name) || crate::catalog::in_a_shadow_namespace(&policy.filter.namespace) {
                if let Some(t) = self.round_trace() {
                    t.record("prov.presence_floor", OutcomeKind::Refusal, "reserved_name", target, Vec::new(), None);
                }
                continue;
            }
            let live = self.agent.capabilities().demand(&policy.filter).providers.len();
            let inputs = || vec![
                InputSnapshot::new("capabilities().demand(filter).providers — `cap/` as gossiped",
                    format!("live={live} min={}", policy.min_providers), Provenance::Gossiped),
                InputSnapshot::new("Provisioner::hosted (lock-order row 21)", format!("hosted={hosted_now}"), Provenance::Local),
            ];
            if live >= policy.min_providers {
                if let Some(t) = self.round_trace() {
                    t.record("prov.presence_floor", OutcomeKind::NoAction, "floor_met", target, inputs(), None);
                }
                continue; // invariant already satisfied across the fleet
            }
            // Resolve the catalog for an artifact that would satisfy the invariant: a loadable one (D20: a
            // proposal keeps no floor) that passes provenance and eligibility, the cheapest of those. The
            // checks come before the choice, as on the demand path — a cheaper line that fails them (unsigned,
            // an untrusted signer, a kind with no runtime here), gossiped by any member, would otherwise win
            // every round and be refused every round, and the valid entry would never be reached (#736's review).
            let mut candidates: Vec<InstallableEntry> = self
                .catalog
                .entries()
                .iter()
                .filter(|e| policy.filter.matches(&e.provides) && self.loadable(e))
                .cloned()
                .collect();
            if candidates.is_empty() {
                if let Some(t) = self.round_trace() {
                    t.record("prov.presence_floor", OutcomeKind::Refusal, "no_loadable_candidate", target, inputs(), None);
                }
                continue; // nothing loadable in the catalog provides it
            }
            candidates.retain(|e| self.provenance_ok(e));
            if candidates.is_empty() {
                if let Some(t) = self.round_trace() {
                    t.record("prov.presence_floor", OutcomeKind::Refusal, "provenance_rejected", target, inputs(), None);
                }
                continue; // nothing a trusted publisher signed provides it
            }
            // One build per name (ER4): a name this node holds, reserved or live — started by this floor, by
            // demand, or a line since replaced in the catalogue — answers the floor here. `already_hosted` when the
            // holder is a trusted candidate, as before; `capability_already_held` when it is another build.
            if let Some(holder) = self.name_held(&policy.filter.namespace, &policy.filter.name) {
                if let Some(t) = self.round_trace() {
                    if candidates.iter().any(|e| e.artifact == holder) {
                        t.record("prov.presence_floor", OutcomeKind::Refusal, "already_hosted", target, inputs(), None);
                    } else {
                        let mut inputs = inputs();
                        inputs.push(holder_input(&holder));
                        t.record("prov.presence_floor", OutcomeKind::Deferral, "capability_already_held", target, inputs, None);
                    }
                }
                continue;
            }
            candidates.retain(|e| !e.is_expired(now_ms));
            if candidates.is_empty() {
                if let Some(t) = self.round_trace() {
                    t.record("prov.presence_floor", OutcomeKind::Refusal, "line_expired", target, inputs(), None);
                }
                continue; // every line a trusted publisher signed for it has expired
            }
            // SR5: a line whose signer is bound elsewhere, or (#1060) bound nowhere, is refused by name; of the rest, only the lines of the bound
            // key that holds the name (first in the trusted list) are candidates — the demand pass's reading. Read
            // after the name-held check, so a node that already holds the name counts nothing (review round 1, M2): as
            // on the demand pass, counted only where the floor would otherwise act.
            candidates.retain(|e| {
                let refused = self.refused_by_standing(self.standing(e), e);
                if refused {
                    self.count_not_bound("presence", self.standing(e), e);
                }
                !refused
            });
            if candidates.is_empty() {
                if let Some(t) = self.round_trace() {
                    t.record("prov.presence_floor", OutcomeKind::Refusal, "namespace_not_bound", target, inputs(), None);
                }
                continue; // every trusted line is signed by a key bound to other namespaces, or bound nowhere
            }
            candidates.retain(|e| {
                let contested = self.is_contested(&holders, e);
                if contested {
                    self.count_contested("presence", e);
                }
                !contested
            });
            if candidates.is_empty() {
                if let Some(t) = self.round_trace() {
                    t.record("prov.presence_floor", OutcomeKind::Refusal, "contested", target, inputs(), None);
                }
                continue; // the bound key that holds the name has no candidate this floor can take
            }
            // D4b (R17-01): the name is free, so a candidate whose artifact is hosted here is hosted as another
            // capability. One placed file is not served under two names (aliasing is a later decision): drop it
            // and try another digest for the name. Read after provenance, so an untrusted line naming a hosted
            // artifact never decides anything. A candidate hosted as its own shadow (a proposal line and a loadable
            // line for one artifact) is this floor's own artifact: `already_hosted`, as the demand pass reads it.
            let own_shadow = format!("{}/{}", policy.filter.namespace, shadow_name(&policy.filter.name));
            if candidates.iter().any(|e| self.hosted_as(&e.artifact).as_deref() == Some(own_shadow.as_str())) {
                if let Some(t) = self.round_trace() {
                    t.record("prov.presence_floor", OutcomeKind::Refusal, "already_hosted", target, inputs(), None);
                }
                continue;
            }
            let mut hosted_as = None;
            candidates.retain(|e| match self.hosted_as(&e.artifact) {
                Some(other) => {
                    tracing::info!(artifact = %e.artifact, floor = %target, hosted_as = %other,
                        "a presence candidate's artifact is hosted here as another capability — trying another line");
                    hosted_as.get_or_insert(other);
                    false
                }
                None => true,
            });
            if candidates.is_empty() {
                if let Some(t) = self.round_trace() {
                    let mut inputs = inputs();
                    inputs.push(InputSnapshot::new("Provisioner::hosted (lock-order row 21) — what the artifact is hosted as",
                        format!("hosted as {}", hosted_as.unwrap_or_default()), Provenance::Local));
                    t.record("prov.presence_floor", OutcomeKind::Refusal, "artifact_hosted_as", target, inputs, None);
                }
                continue;
            }
            candidates.sort_by_key(|e| (e.size_bytes, e.est_install_secs));
            // Eligibility has side effects (counters, a `prov.eligible` record) and is evaluated once per
            // candidate tried, cheapest first, stopping at the first that passes.
            let mut chosen = None;
            for e in candidates {
                if self.eligible_traced(&e, &target) {
                    chosen = Some(e);
                    break;
                }
            }
            let Some(entry) = chosen else {
                if let Some(t) = self.round_trace() {
                    t.record("prov.presence_floor", OutcomeKind::Refusal, "ineligible", target, inputs(), None);
                }
                continue; // nothing trusted provides it in a form this node can host
            };
            if !self.self_elects_traced(&target) {
                if let Some(t) = self.round_trace() {
                    t.record("prov.presence_floor", OutcomeKind::Deferral, "self_election_declined", target, inputs(), None);
                }
                continue;
            }
            let outcome = self.try_start_install_as(entry, false);
            if outcome == StartOutcome::Started {
                started += 1;
            }
            self.record_start(&target, "prov.presence_floor", "below_floor", outcome, inputs());
        }

        // ── Shed-driven (Track 2b elastic sizing) ────────────────────────────
        // Symmetric to bring-up: when a band's live provider count exceeds `max`, the hosts ranked
        // beyond `max` withdraw. Over-provisioning (e.g. a transient duplicate after a herd of
        // self-elections) self-corrects here, in one round.
        // `prov-shed/{band}` for every band this node supervises with a ceiling, except while it provides the
        // band without an install it could withdraw — the one case where being ranked would stall the band.
        let me = self.agent.node_id().clone();
        let mut marked: std::collections::HashSet<String> = std::collections::HashSet::new();
        let mut can_shed: std::collections::HashSet<String> = std::collections::HashSet::new();
        for p in &policies {
            let Some(max) = p.max_providers else { continue };
            let band = shed_band(&p.filter, max);
            let holds = self.hosted_artifact_for(&p.filter).is_some();
            let provides = self.agent.capabilities().demand(&p.filter).providers.contains(&me);
            if holds {
                can_shed.insert(band.clone());
            }
            if marks_band(provides, holds) {
                marked.insert(band);
            }
        }
        self.shed_regs.retain(|band, _| marked.contains(band));
        for band in &marked {
            if !self.shed_regs.contains_key(band) {
                let reg = self.agent.capabilities().advertise_capability(Capability::new(SHED_NS, band.clone()), ADVERTISE_INTERVAL);
                self.shed_regs.insert(band.clone(), reg);
            }
        }
        for policy in &policies {
            let Some(max) = policy.max_providers else { continue };
            let providers = self.agent.capabilities().demand(&policy.filter).providers;
            let live = providers.len();
            let target = format!("{}/{}", policy.filter.namespace, policy.filter.name);
            if live <= max {
                let band = shed_band(&policy.filter, max);
                self.unmarked_since.remove(&band);
                {
                    let gone = self.departures.observe(&band, &providers, max, mycelium::sim_seam::mono_now_ns());
                    if !gone.is_empty() {
                        metrics::counter!("mycelium_artifact_presence_unranked_departures_total").increment(gone.len() as u64);
                        tracing::warn!(band = %target, live, max, ?gone, "{UNRANKED_DEPARTURE_WARNING}");
                    }
                }
                if let Some(t) = self.round_trace() {
                    t.record("prov.shed", OutcomeKind::NoAction, "within_ceiling", target,
                        vec![InputSnapshot::new("capabilities().demand(filter).providers — `cap/` as gossiped",
                            format!("live={live} max={max}"), Provenance::Gossiped)], None);
                }
                continue; // within the band
            }
            // Which hosts above the ceiling withdraw is ranked, not drawn: every host with the same view
            // agrees that exactly the surplus goes. A per-host draw at `self_elect_p` let every one
            // withdraw at once — max+1 → 0 → back, round after round (#545). Only providers that will act
            // on the ceiling are ranked — they advertise `prov-shed/{band}`; one that does not
            // (registered in code, a stem without this band) keeps its place, and the rest rank against
            // what is left — once seen unmarked for FIXED_AFTER; until then it is presumed to shed (a `cap/`
            // entry and its mark can arrive apart). Which providers shed is read from their marks, present
            // from a band's first round, so a new install is never unmarked. A view with k wrong entries can
            // leave the band at max − k for a round (the floor refills only below min); it never cascades.
            let band = shed_band(&policy.filter, max);
            let shedders: Vec<mycelium::NodeId> =
                self.agent.capabilities().demand(&CapFilter::new(SHED_NS, band.clone())).providers;
            // This node by what it holds now — whether or not its advertisement has been written yet.
            let i_can_shed = can_shed.contains(&band);
            let now = mycelium::sim_seam::mono_now_ns();
            let seen = self.unmarked_since.entry(band.clone()).or_default();
            let (entries, presumed) = rank_entries(&providers, &shedders, &me, i_can_shed, seen, now);
            // Who could overshoot the ceiling by leaving outside the rank: providers without a mark, seen unmarked for
            // FIXED_AFTER (a younger one is a new stem whose mark is still in flight), not this node.
            let unranked: HashSet<mycelium::NodeId> = entries.iter().filter(|(n, sheds)| !sheds && *n != me).map(|(n, _)| n.clone()).collect();
            self.departures.above(&band, unranked, now);
            let view = shed_view(&entries, max, &target);
            let position = view.ranked.iter().position(|n| *n == me);
            let inputs = || vec![
                InputSnapshot::new("capabilities().demand(filter).providers — `cap/` as gossiped",
                    format!("live={live} max={max}"), Provenance::Gossiped),
                InputSnapshot::new("the providers that shed (marked), ranked by the band's rendezvous order",
                    format!("position={position:?} keep={} fixed={}", view.keep, live - view.ranked.len()), Provenance::Gossiped),
                InputSnapshot::new("unmarked peers presumed to shed — seen unmarked for less than FIXED_AFTER (this node's monotonic observation)",
                    format!("presumed={presumed}"), Provenance::Local),
            ];
            let Some(artifact) = self.hosted_artifact_for(&policy.filter) else {
                if let Some(t) = self.round_trace() {
                    t.record("prov.shed", OutcomeKind::NoAction, "not_hosting", target, inputs(), None);
                }
                continue;
            };
            if view.sheds(&me) {
                if self.withdraw(&artifact) { // cooperative self-removal
                    metrics::counter!("mycelium_artifact_presence_sheds_total").increment(1);
                }
                if let Some(t) = self.round_trace() {
                    t.record("prov.shed", OutcomeKind::Action, "above_ceiling", target, inputs(), Some(format!("withdraw {artifact}")));
                }
            } else if let Some(t) = self.round_trace() {
                t.record("prov.shed", OutcomeKind::NoAction, "ranked_within_ceiling", target, inputs(), None);
            }
        }
        self.departures.retain(&policies.iter().filter_map(|p| p.max_providers.map(|m| shed_band(&p.filter, m))).collect());

        started
    }
}

/// The capability namespace a provisioner advertises to say it will act on a band's shed: once per band it
/// supervises with a ceiling **and** holds a live install it can withdraw for. A band ranks only providers
/// that advertise it (#547).
pub const SHED_NS: &str = "prov-shed";

/// The `prov-shed` name for a band: `{ns}:{name}:{hash}`, the hash over the filter's gossip encoding (the
/// one `req/` carries: attributes and schema; ranking reset, `max_age` is never encoded) and the ceiling —
/// two bands on one capability that differ in any of them are different bands, and every node, of any
/// build that speaks this wire, computes the same name.
pub fn shed_band(filter: &CapFilter, max: usize) -> String {
    let mut identity = CapFilter { ranking: None, ..filter.clone() };
    identity.max_age = None;
    let mut bytes = identity.encode().to_vec();
    bytes.extend_from_slice(&(max as u64).to_le_bytes());
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in &bytes {
        h ^= *b as u64;
        h = h.wrapping_mul(0x1000_0000_01b3);
    }
    format!("{}:{}:{h:016x}", filter.namespace, filter.name)
}

/// One round's shedding view of a band whose live providers exceed its ceiling.
struct ShedView {
    /// The providers that shed, best first, by [`mycelium::election::rank`] on the band's name.
    ranked: Vec<mycelium::NodeId>,
    /// How many of `ranked` stay: the ceiling, less the providers that do not shed (they stay regardless).
    keep: usize,
}

/// Whether a node advertises `prov-shed` for a band it supervises with a ceiling: always, except while it
/// **provides** the band without holding an install it could withdraw — then ranking it would stall the band
/// above its ceiling, since it cannot leave. A node that does not provide the band is never read (only
/// providers are ranked), so marking it from the start costs nothing and means a new install is marked the
/// moment it goes live — a herd of new installs ranks exactly (#547's fourth review).
fn marks_band(provides: bool, holds_withdrawable: bool) -> bool {
    !provides || holds_withdrawable
}

/// How long a peer must be seen providing a band without a `prov-shed` mark before it is counted as one
/// that will not shed: two advertise intervals, more than the gap between a `cap/` entry and a mark
/// arriving apart.
const FIXED_AFTER: Duration = Duration::from_secs(2 * ADVERTISE_INTERVAL.as_secs());

/// Whether a peer providing the band is ranked as one that sheds: marked, or unmarked for less than
/// [`FIXED_AFTER`]. In doubt it sheds — the error is a band above its ceiling for a few seconds, never
/// below it; counting a provider fixed too early is what over-sheds (#547's fifth review).
fn presumed_sheds(marked: bool, unmarked_for: Option<Duration>) -> bool {
    marked || unmarked_for.is_none_or(|d| d < FIXED_AFTER)
}

/// Each provider of a band and whether it is ranked as one that sheds, updating `seen` (when each unmarked
/// peer was first seen unmarked, monotonic ns) — and how many unmarked peers are presumed to shed. This node
/// counts itself by `i_can_shed`; a peer by its mark, or, unmarked, by [`presumed_sheds`]. `seen` keeps only
/// current, unmarked providers, so a peer that is marked and later unmarked starts again.
fn rank_entries(
    providers: &[mycelium::NodeId],
    shedders: &[mycelium::NodeId],
    me: &mycelium::NodeId,
    i_can_shed: bool,
    seen: &mut HashMap<mycelium::NodeId, u64>,
    now_ns: u64,
) -> (Vec<(mycelium::NodeId, bool)>, usize) {
    seen.retain(|n, _| providers.contains(n) && !shedders.contains(n));
    let mut presumed = 0;
    let entries = providers.iter().map(|n| {
        if n == me {
            return (n.clone(), i_can_shed);
        }
        if shedders.contains(n) {
            return (n.clone(), true);
        }
        let since = *seen.entry(n.clone()).or_insert(now_ns);
        let sheds = presumed_sheds(false, Some(Duration::from_nanos(now_ns.saturating_sub(since))));
        presumed += usize::from(sheds);
        (n.clone(), sheds)
    }).collect();
    (entries, presumed)
}

/// How long a band's unmarked providers, seen above its ceiling, can still be named for leaving it below: a dip often
/// reaches an observer over more than one round (a ranked withdrawal first, an old stem's draw after), and a departure
/// long after the band was above its ceiling is not that dip's.
const DEPARTURE_WINDOW: Duration = Duration::from_secs(4 * ADVERTISE_INTERVAL.as_secs());

/// Per band: the unmarked providers last seen while it was above its ceiling, and when (#560's review: kept across a
/// round **at** the ceiling, each departure named once, forgotten after [`DEPARTURE_WINDOW`] or when the band is no
/// longer supervised).
#[derive(Default)]
struct DepartureWatch {
    bands: HashMap<String, (HashSet<mycelium::NodeId>, u64)>,
}

impl DepartureWatch {
    /// The band is above its ceiling now; these are its providers that could leave outside the rank.
    fn above(&mut self, band: &str, unranked: HashSet<mycelium::NodeId>, now_ns: u64) {
        self.bands.insert(band.to_string(), (unranked, now_ns));
    }

    /// The band is at or below its ceiling: the remembered providers that have left, if it is now below — each once.
    fn observe(&mut self, band: &str, providers: &[mycelium::NodeId], max: usize, now_ns: u64) -> Vec<mycelium::NodeId> {
        let Some((set, at)) = self.bands.get_mut(band) else { return Vec::new() };
        if now_ns.saturating_sub(*at) > DEPARTURE_WINDOW.as_nanos() as u64 {
            self.bands.remove(band);
            return Vec::new();
        }
        let gone = unranked_departures(set, providers, max);
        for n in &gone {
            set.remove(n);
        }
        gone
    }

    /// Forget bands no longer supervised (a policy removed, or its ceiling changed — a new band).
    fn retain(&mut self, supervised: &HashSet<String>) {
        self.bands.retain(|b, _| supervised.contains(b));
    }
}

/// What a stem logs when a band fell below its ceiling as providers it saw without a [`SHED_NS`] mark left. ER36 (R19
/// delayed markers): three causes look alike from here — a stem older than 2.26.0 withdrawing by its own draw, a crash,
/// and a current stem that did advertise its mark, ranked and withdrew, whose mark had not reached this node (within
/// the documented bound: a view with *k* wrong entries can leave the band at `max − k` for a round). The warning named
/// only the first two, so a late mark read as a crash.
const UNRANKED_DEPARTURE_WARNING: &str = "a presence band fell below its ceiling: providers this node saw without a \
    prov-shed mark left — a stem older than 2.26.0 withdraws by its own draw (upgrade a band's stems together, or raise \
    the ceiling for the roll); a provider crashed; or a current stem's mark had not reached this node when it withdrew \
    in rank (a late view, within the documented bound — the floor refills the band)";

/// Which of a band's providers that did **not** advertise [`SHED_NS`] while it was above its ceiling have left,
/// now that it is **below** the ceiling. A stem older than 2.26.0 advertises no mark and withdraws by its own
/// draw, so while old and new stems share a band it can overshoot the ceiling downward; this names the providers
/// whose leaving did it (or that crashed, or whose mark this node had not yet seen — the three look alike from here;
/// [`UNRANKED_DEPARTURE_WARNING`]). Empty unless the band dipped.
fn unranked_departures(unmarked_above: &HashSet<mycelium::NodeId>, providers: &[mycelium::NodeId],
                       max: usize) -> Vec<mycelium::NodeId> {
    if providers.len() >= max {
        return Vec::new();
    }
    let mut gone: Vec<mycelium::NodeId> = unmarked_above.iter().filter(|n| !providers.contains(n)).cloned().collect();
    gone.sort_by_key(|n| n.to_string());
    gone
}

/// `entries` is each live provider and whether it sheds (it advertises [`SHED_NS`] for the band).
fn shed_view(entries: &[(mycelium::NodeId, bool)], max: usize, band: &str) -> ShedView {
    let shedders: Vec<mycelium::NodeId> = entries.iter().filter(|(_, s)| *s).map(|(n, _)| n.clone()).collect();
    let fixed = entries.len() - shedders.len();
    let ranked = mycelium::election::rank(band, &shedders, mycelium::election::Rule::Rendezvous)
        .into_iter().cloned().collect();
    ShedView { ranked, keep: max.saturating_sub(fixed) }
}

impl ShedView {
    /// Whether `me` withdraws: ranked beyond the ones that stay. A host absent from its own view stays —
    /// its advertisement has not reached itself, so it cannot know its rank.
    fn sheds(&self, me: &mycelium::NodeId) -> bool {
        self.ranked.iter().position(|n| n == me).is_some_and(|i| i >= self.keep)
    }
}

/// A dropped provisioner stops what it started, as [`Provisioner::shutdown`] does (ER5): its installs stop
/// serving and keep their placed bytes, and an install still in flight is neither advertised nor served.
impl Drop for Provisioner {
    fn drop(&mut self) {
        self.shutdown();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::Audience;
    use mycelium::PairKey;
    use crate::catalog::InstallableEntry;
    use crate::InMemorySource;
    use mycelium::Capability;

    const ECHO_COMPONENT: &[u8] = include_bytes!("../tests/fixtures/echo_component.wasm");

    fn nodes(base: u16, n: u16) -> Vec<mycelium::NodeId> {
        (0..n).map(|i| mycelium::NodeId::new("127.0.0.1", base + i).unwrap()).collect()
    }

    fn all_shed(ns: &[mycelium::NodeId]) -> Vec<(mycelium::NodeId, bool)> {
        ns.iter().map(|n| (n.clone(), true)).collect()
    }

    /// Issue #545: over one view of a band's providers, exactly the surplus withdraws — never all of them,
    /// never none — whatever the band or the size. The draw this replaced let every host withdraw at once.
    #[test]
    fn exactly_the_surplus_above_a_ceiling_withdraws() {
        for n in 1..=7u16 {
            let providers = nodes(7000, n);
            for max in 0..n as usize {
                for band in ["demo/echo", "route/optimize"] {
                    let view = shed_view(&all_shed(&providers), max, band);
                    let leaving = providers.iter().filter(|p| view.sheds(p)).count();
                    assert_eq!(leaving, providers.len() - max, "n={n} max={max} band={band}");
                }
            }
        }
        // A host that cannot see itself among the providers does not withdraw.
        let view = shed_view(&all_shed(&nodes(7100, 3)), 1, "demo/echo");
        assert!(!view.sheds(&mycelium::NodeId::new("127.0.0.1", 7199).unwrap()));
    }

    /// The first review of #547: a provider that does not shed — registered in code, or a stem without
    /// this band — must not hold a band above its ceiling. It does not advertise `prov-shed`, keeps its place,
    /// and the providers that do shed rank against what is left, in one round.
    #[test]
    fn a_provider_that_does_not_shed_does_not_hold_the_band_above_its_ceiling() {
        let all = nodes(7200, 4);
        for fixed_at in 0..all.len() {
            for (max, band) in [(2usize, "demo/echo"), (1, "route/optimize"), (3, "route/optimize")] {
                let entries: Vec<(mycelium::NodeId, bool)> =
                    all.iter().enumerate().map(|(i, n)| (n.clone(), i != fixed_at)).collect();
                let view = shed_view(&entries, max, band);
                let remaining: Vec<_> = all.iter().enumerate().filter(|(i, n)| *i == fixed_at || !view.sheds(n)).collect();
                assert_eq!(remaining.len(), max.max(1), "fixed at {fixed_at}, max {max}, band {band}");
                assert!(remaining.iter().any(|(i, _)| *i == fixed_at));
            }
        }
    }

    /// The reviews of #547: views differ — a crashed shedder still advertised, a peer's mark not yet
    /// arrived. The bound: the count stays at or above `max − (entries the view gets wrong)`, and it does
    /// not cascade — nothing accumulates across rounds, and a surviving host's rank only improves as others
    /// leave. Here two stale shedders ranked above everyone, and one missing mark, at a ceiling of 4 — so
    /// the bound is 1. (With as many wrong entries as the ceiling, the bound is 0: the band can empty for a
    /// round, and the floor refills it.)
    #[test]
    fn a_wrong_view_costs_at_most_its_wrong_entries_and_never_cascades() {
        let real = nodes(7300, 5);
        let max = 4;
        // Two crashed providers still advertised everywhere, ranked above every real one: search band names
        // until two of a pool rank first, so the worst placement is constructed rather than hoped for.
        let pool = nodes(7400, 40);
        let all: Vec<mycelium::NodeId> = real.iter().chain(pool.iter()).cloned().collect();
        let (band, ghosts) = (0..1000).find_map(|k| {
            let band = format!("demo/echo-{k}");
            let order = mycelium::election::rank(&band, &all, mycelium::election::Rule::Rendezvous);
            let top: Vec<mycelium::NodeId> = order.iter().take(2).map(|n| (*n).clone()).collect();
            top.iter().all(|n| pool.contains(n)).then_some((band, top))
        }).expect("some band ranks two pool nodes first");
        let band = band.as_str();
        assert_eq!(ghosts.len(), 2, "two ghosts rank above every real provider");
        let missing_mark = real[0].clone(); // every other node counts it as one that does not shed
        let wrong = ghosts.len() + 1;
        let mut live = real.clone();
        let mut history = Vec::new();
        for _round in 0..10 {
            let mut leaving = Vec::new();
            for host in &live {
                let entries: Vec<(mycelium::NodeId, bool)> = live.iter().chain(ghosts.iter())
                    .map(|n| (n.clone(), n == host || *n != missing_mark))
                    .collect();
                if entries.len() > max && shed_view(&entries, max, band).sheds(host) {
                    leaving.push(host.clone());
                }
            }
            live.retain(|n| !leaving.contains(n));
            history.push(live.len());
        }
        assert!(live.len() + wrong >= max, "never below max − wrong entries: {history:?}");
        assert!(history.iter().all(|c| *c == history[0]), "nothing changes after the first round: {history:?}");
    }

    /// The fourth review of #547: a herd — every stem installs at once (self_elect_p = 1.0, the band below
    /// its floor) — must land on the ceiling, not empty. The marks are present before the installs go live,
    /// so every host sees every other new provider as one that sheds, and ranks exactly. Had a new install
    /// been unmarked until its next round, each host would count the others fixed and every one withdraw.
    #[test]
    fn a_herd_of_new_installs_lands_on_the_ceiling() {
        for n in 2..=7u16 {
            let herd = nodes(7500, n);
            for max in 1..n as usize {
                // Marks exist from the band's first round: every provider is marked in every view.
                let marked: Vec<(mycelium::NodeId, bool)> = herd.iter().map(|h| (h.clone(), marks_band(false, false))).collect();
                let view = shed_view(&marked, max, "demo/echo");
                let left = herd.iter().filter(|h| !view.sheds(h)).count();
                assert_eq!(left, max, "n={n} max={max}");
            }
        }
        // The rule: marked unless providing without anything withdrawable.
        assert!(marks_band(false, false) && marks_band(true, true) && marks_band(false, true));
        assert!(!marks_band(true, false));
    }

    /// The fifth review of #547: a partition heals and the other side's `cap/` entries arrive before their
    /// marks. Counted fixed at once, they would push keep to 0 and empty this side; presumed to shed until
    /// unmarked for FIXED_AFTER, they rank with everyone and the band lands on its ceiling.
    #[test]
    fn a_partition_heals_without_emptying_the_band() {
        let a = nodes(7600, 2);
        let b = nodes(7610, 2);
        let all: Vec<mycelium::NodeId> = a.iter().chain(b.iter()).cloned().collect();
        let max = 2;
        // Side A's view just after the heal: its own providers marked, B's caps arrived, B's marks not yet.
        let entries = |unmarked_for: Duration| -> Vec<(mycelium::NodeId, bool)> {
            all.iter().map(|n| (n.clone(), presumed_sheds(a.contains(n), (!a.contains(n)).then_some(unmarked_for)))).collect()
        };
        let just_healed = shed_view(&entries(Duration::from_millis(400)), max, "demo/echo");
        let kept = all.iter().filter(|h| !just_healed.sheds(h)).count();
        assert_eq!(kept, max, "every provider ranks with every other: exactly the ceiling stays");
        // The same view, read as a truly fixed pair of peers long after: A then yields to them.
        let settled = shed_view(&entries(FIXED_AFTER), max, "demo/echo");
        assert!(a.iter().all(|h| settled.sheds(h)), "providers unmarked for FIXED_AFTER are fixed");
        assert!(presumed_sheds(true, None) && presumed_sheds(false, None) && presumed_sheds(false, Some(Duration::ZERO)));
        assert!(!presumed_sheds(false, Some(FIXED_AFTER)));
    }

    /// ER36 (R19 delayed markers): **the departure warning names a late mark as a cause, not only an old stem or a
    /// crash.** A current stem that ranked and withdrew, seen by this node before its `prov-shed` mark arrived, is
    /// counted the same way. Seen failing first, with the warning's text from before: it named only an old stem's
    /// draw and a crash.
    #[test]
    fn the_unranked_departure_warning_names_a_late_mark() {
        let w = UNRANKED_DEPARTURE_WARNING;
        assert!(w.contains("older than 2.26.0"), "an old stem's draw: {w}");
        assert!(w.contains("crashed"), "a crash: {w}");
        assert!(w.contains("mark had not reached this node"), "a current stem whose mark arrived late: {w}");
    }

    /// A rolling upgrade: an old stem sheds by its own draw and the band falls below its ceiling. The providers
    /// that left without ever marking are named — not those that marked, and nothing while the band stays at or
    /// above its ceiling.
    #[test]
    fn an_unmarked_provider_leaving_a_band_below_its_ceiling_is_named() {
        let n = nodes(7600, 5);
        let unmarked: HashSet<_> = [n[3].clone(), n[4].clone()].into();
        // max 3: two old stems withdrew and so did one marked host — the band holds 2, below its ceiling.
        assert_eq!(unranked_departures(&unmarked, &n[..2], 3), vec![n[3].clone(), n[4].clone()]);
        // One old stem left, the band landed on its ceiling: no dip, nothing to name.
        assert!(unranked_departures(&unmarked, &[n[0].clone(), n[1].clone(), n[3].clone()], 3).is_empty());
        // Below the ceiling, but every unmarked provider is still there: the marked ones did it, by rank.
        assert!(unranked_departures(&unmarked, &[n[3].clone(), n[4].clone()], 3).is_empty());
    }

    /// #560's review: a rolling-upgrade dip often reaches an observer in two steps — a new stem's ranked withdrawal
    /// first (to the ceiling), an old stem's draw a round later (below it). The watch keeps what it saw above the
    /// ceiling across a round at the ceiling, names each departure once, and forgets after its window.
    #[test]
    fn the_departure_watch_sees_a_dip_that_arrives_in_two_steps() {
        let n = nodes(7700, 4);
        let mut w = DepartureWatch::default();
        let t0 = 1_000;
        w.above("band", [n[3].clone()].into(), t0);
        assert!(w.observe("band", &n[..3], 3, t0 + 1).is_empty(), "at the ceiling: nothing yet");
        assert_eq!(w.observe("band", &n[..2], 3, t0 + 2), vec![n[3].clone()], "below it, a round later: named");
        assert!(w.observe("band", &n[..1], 3, t0 + 3).is_empty(), "named once");
        w.above("band", [n[2].clone()].into(), t0);
        let late = t0 + DEPARTURE_WINDOW.as_nanos() as u64 + 1;
        assert!(w.observe("band", &n[..1], 3, late).is_empty(), "past the window, nothing is attributed");
        w.above("gone", [n[1].clone()].into(), t0);
        w.retain(&["band".to_string()].into());
        assert!(w.observe("gone", &[], 3, t0 + 1).is_empty(), "a band no longer supervised is dropped");
    }

    /// The bookkeeping behind FIXED_AFTER: an unmarked peer is timed from first sight, presumed to shed until
    /// FIXED_AFTER has passed, then fixed; a peer that gains its mark is dropped from the map, and one that
    /// loses it again starts over; a peer that stops providing is forgotten.
    #[test]
    fn an_unmarked_peer_is_timed_from_first_sight_and_reset_by_its_mark() {
        let me = mycelium::NodeId::new("127.0.0.1", 7700).unwrap();
        let peer = mycelium::NodeId::new("127.0.0.1", 7701).unwrap();
        let providers = vec![me.clone(), peer.clone()];
        let mut seen = HashMap::new();
        let t0 = 1_000_000_000u64;
        let fixed = FIXED_AFTER.as_nanos() as u64;
        let sheds = |seen: &mut HashMap<_, _>, shedders: &[mycelium::NodeId], now: u64| {
            rank_entries(&providers, shedders, &me, true, seen, now).0.into_iter().find(|(n, _)| *n == peer).unwrap().1
        };
        assert!(sheds(&mut seen, &[], t0), "first sight: presumed to shed");
        assert_eq!(seen.get(&peer), Some(&t0));
        assert!(sheds(&mut seen, &[], t0 + fixed - 1), "still within FIXED_AFTER");
        assert!(!sheds(&mut seen, &[], t0 + fixed), "unmarked for FIXED_AFTER: fixed");
        assert!(sheds(&mut seen, std::slice::from_ref(&peer), t0 + fixed + 1), "marked: sheds");
        assert!(!seen.contains_key(&peer), "a marked peer is dropped from the map");
        assert!(sheds(&mut seen, &[], t0 + 2 * fixed), "unmarked again: timed from the start");
        assert_eq!(seen.get(&peer), Some(&(t0 + 2 * fixed)));
        let (_, presumed) = rank_entries(&providers, &[], &me, true, &mut seen, t0 + 2 * fixed + 1);
        assert_eq!(presumed, 1);
        rank_entries(std::slice::from_ref(&me), &[], &me, true, &mut seen, t0 + 3 * fixed);
        assert!(seen.is_empty(), "a peer that stops providing is forgotten");
    }

    /// The third review of #547: two bands on one capability that differ in an attribute, a schema or the
    /// ceiling are different bands — so a node acting on one is never ranked as acting on the other.
    #[test]
    fn bands_that_differ_only_in_attributes_or_ceiling_have_different_shed_names() {
        let mut eu = CapFilter::new("route", "optimize");
        eu.attributes.insert("region".into(), mycelium::CapConstraint::Eq(CapValue::Text("eu".into())));
        let mut us = CapFilter::new("route", "optimize");
        us.attributes.insert("region".into(), mycelium::CapConstraint::Eq(CapValue::Text("us".into())));
        assert_ne!(shed_band(&eu, 2), shed_band(&us, 2));
        assert_ne!(shed_band(&eu, 2), shed_band(&eu, 3));
        assert_eq!(shed_band(&eu, 2), shed_band(&eu.clone(), 2));
        assert!(!shed_band(&CapFilter::new("tuple", "orders.primary"), 1).ends_with(".primary"),
            "never mistaken for a single-writer role by P10");
    }

    fn alloc_port() -> u16 {
        mycelium::test_util::alloc_port()
    }

    async fn live_agent() -> Arc<GossipAgent> {
        live_agent_with(|_| {}).await
    }

    /// The same, with a `[tls]` identity, so in a fleet; its certificates' directory, for the test to remove.
    async fn live_agent_in_a_fleet() -> (Arc<GossipAgent>, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!("prov-fleet-{}-{}", std::process::id(), alloc_port()));
        let _ = std::fs::remove_dir_all(&dir);
        let agent = live_agent_with(|cfg| {
            let mut tls = mycelium::TlsConfig::default();
            tls.auto_cert_dir = dir.clone();
            cfg.tls = Some(tls);
        })
        .await;
        (agent, dir)
    }

    async fn live_agent_with(tune: impl Fn(&mut mycelium::GossipConfig)) -> Arc<GossipAgent> {
        for _ in 0..16 {
            let port = alloc_port();
            let id = mycelium::NodeId::new("127.0.0.1", port).unwrap();
            let mut cfg = mycelium::GossipConfig::default();
            cfg.bind_port = port;
            tune(&mut cfg);
            let agent = Arc::new(GossipAgent::new(id, cfg));
            if agent.start().await.is_ok() {
                return agent;
            }
        }
        panic!("could not bind a gossip port after 16 attempts");
    }

    /// SR3, planned test: **a provisioner built on a started node with no host policy attached, under a profile that
    /// does not require the `host.*` ids, is warned and counted** — `Provisioner::new` returns `Ok`, and the node's
    /// `late_attachments` rises by one (its report reads the `host.*` ids `not_applicable` while it hosts: SR3's stated
    /// limit). With a policy attached before start, nothing is counted. Seen failing first with
    /// `require_host_policy` not called from `new`: the count stayed 0.
    #[tokio::test]
    async fn a_late_provisioner_without_a_requiring_profile_is_warned_and_counted() {
        let agent = live_agent().await;
        assert_eq!(agent.late_attachments(), 0);
        let host = Arc::new(WasmHost::new().expect("engine"));
        let _prov = Provisioner::new(Arc::clone(&agent), host, InstallableCatalog::new(), Arc::new(InMemorySource::new()), 1.0)
            .expect("dev requires no host id: warned, not refused");
        assert_eq!(agent.late_attachments(), 1, "counted");
        assert_eq!(agent.guarantee_report().entry("host.component_bounded").unwrap().resolution.state(), "not_applicable");
        agent.shutdown().await;
    }

    fn unstarted_agent() -> Arc<GossipAgent> {
        let port = alloc_port();
        let mut cfg = mycelium::GossipConfig::default();
        cfg.bind_port = port;
        Arc::new(GossipAgent::new(mycelium::NodeId::new("127.0.0.1", port).unwrap(), cfg))
    }

    fn blob_only() -> mycelium::HostsDecl {
        let mut hosts = mycelium::HostsDecl::default();
        hosts.kinds = vec!["blob".into()];
        hosts.accept_unsigned = true;
        hosts
    }

    /// #1047's review, M2: **a provisioner given another host than the attached policy describes is refused**, naming
    /// what differs — the deadline, or metering where the policy names fuel — and the host the policy was read from is
    /// admitted. Seen failing first with the check removed from `new`: both other hosts were admitted.
    #[tokio::test]
    async fn a_provisioner_given_another_host_than_the_policy_describes_is_refused() {
        let mut h = mycelium::HostsDecl::default();
        h.kinds = vec!["wasm-component".into()];
        h.fuel_per_call = Some(1_000);
        h.accept_unsigned = true;
        let described = WasmHost::metered().unwrap().with_call_deadline(Some(Duration::from_secs(7)));
        let agent = unstarted_agent();
        agent.attach_host_policy(described.host_policy(&h)).unwrap();
        let build = |host: WasmHost| Provisioner::new(Arc::clone(&agent), Arc::new(host), InstallableCatalog::new(), Arc::new(InMemorySource::new()), 1.0);
        let err = build(WasmHost::metered().unwrap()).err().expect("another deadline").to_string();
        assert!(err.contains("call deadline"), "{err}");
        let err = build(WasmHost::new().unwrap().with_call_deadline(Some(Duration::from_secs(7)))).err().expect("unmetered").to_string();
        assert!(err.contains("metering"), "{err}");
        build(described).expect("the host the policy describes");
    }

    /// #1047's review, L1: **a policy attached after the provisioner was built still bounds its kinds** — read live, not
    /// snapshotted at `new`. Seen failing first with the kinds read once in `new`: the wasm entry stayed eligible.
    #[tokio::test]
    async fn a_policy_attached_after_the_provisioner_still_bounds_its_kinds() {
        let agent = unstarted_agent();
        let host = Arc::new(WasmHost::new().unwrap());
        let prov = Provisioner::new(Arc::clone(&agent), Arc::clone(&host), InstallableCatalog::new(), Arc::new(InMemorySource::new()), 1.0)
            .expect("no policy, dev: warned");
        let wasm = InstallableEntry::new(Capability::new("text", "echo"), ArtifactId::of(ECHO_COMPONENT));
        assert_eq!(prov.eligibility(&wasm), Ok(()), "before the policy: any kind");
        agent.attach_host_policy(host.host_policy(&blob_only())).unwrap();
        assert_eq!(prov.eligibility(&wasm), Err("kind_not_declared"), "the later policy binds it");
    }

    /// #1047's review, L2: **`restrict_kinds` cannot widen past the attached policy** — a blob-only policy, then
    /// `restrict_kinds([WasmComponent, Blob])` and a WASM runtime registered again: it is not registered, and a wasm
    /// entry is `kind_not_declared`. Two guards hold it, each alone enough: the partition in `restrict_kinds` keeps a
    /// kind outside the policy out of the declared list, and `kind_declared` reads the policy live (L1), which
    /// `register_runtime` and `eligibility` both ask. Planting either alone leaves this green; seen failing with both
    /// planted (the partition admitting every kind and the policy dropped from `kind_declared`): the runtime registered.
    #[tokio::test]
    async fn restrict_kinds_cannot_widen_past_the_policy() {
        let agent = unstarted_agent();
        let host = Arc::new(WasmHost::new().unwrap());
        agent.attach_host_policy(host.host_policy(&blob_only())).unwrap();
        let mut prov = Provisioner::new(Arc::clone(&agent), host, InstallableCatalog::new(), Arc::new(InMemorySource::new()), 1.0).unwrap();
        prov.restrict_kinds([ArtifactKind::WasmComponent, ArtifactKind::Blob]);
        prov.register_runtime(Arc::new(WasmComponentRuntime::new(Arc::new(WasmHost::new().unwrap()))));
        assert!(!prov.runtimes.contains_key(&ArtifactKind::WasmComponent), "the WASM runtime is not registered");
        assert!(!prov.declared_kinds.as_ref().is_some_and(|d| d.contains(&ArtifactKind::WasmComponent)), "nor declared");
        let wasm = InstallableEntry::new(Capability::new("text", "echo"), ArtifactId::of(ECHO_COMPONENT));
        assert_eq!(prov.eligibility(&wasm), Err("kind_not_declared"));
    }

    /// #1047's review, M3: **with a host policy attached, a provisioner looser than the policy installs nothing.** The
    /// policy trusts one publisher and names `fuel_per_call`; a provisioner built on a matching metered host but not
    /// configured to match refuses the entry `policy_provenance` (no `require_provenance`), then `policy_fuel` (no fuel
    /// policy: the metered host's default budget is none), each counted; a budget larger than the policy's, and a
    /// trusted key the policy does not list, are looser and refused too; configured to match (or tighter), the entry is
    /// eligible. Seen failing first with each check planted out: the entry was eligible while the report read the policy.
    #[tokio::test]
    async fn a_provisioner_looser_than_the_attached_policy_installs_nothing() {
        let key = PairKey::for_demo(0xab).id();
        let mut h = mycelium::HostsDecl::default();
        h.kinds = vec!["wasm-component".into()];
        h.trusted_publishers = vec![key_name(&key)];
        h.fuel_per_call = Some(1_000);
        let host = Arc::new(WasmHost::metered().unwrap());
        let agent = unstarted_agent();
        agent.attach_host_policy(host.host_policy(&h)).unwrap();
        let mut prov = Provisioner::new(Arc::clone(&agent), host, InstallableCatalog::new(), Arc::new(InMemorySource::new()), 1.0).unwrap();
        let mut entry = InstallableEntry::new(Capability::new("text", "echo"), ArtifactId::of(ECHO_COMPONENT));
        entry.signer = PairKey::for_demo(0xab).secret().public().as_bytes().to_vec();
        let before = prov.ineligible_skips();
        assert_eq!(prov.eligibility(&entry), Err("policy_provenance"), "no provenance required");
        prov.require_provenance(vec![key]).expect("before the first round");
        assert_eq!(prov.eligibility(&entry), Err("policy_fuel"), "unmetered for an agent publisher");
        assert_eq!(prov.ineligible_skips(), before + 2, "each refusal counted");
        prov.set_fuel_policy(FuelPolicy { operator_publishers: Vec::new(), agent_budget: Some(u64::MAX), operator_budget: None });
        assert_eq!(prov.eligibility(&entry), Err("policy_fuel"), "a larger budget than the policy's is looser");
        prov.set_fuel_policy(FuelPolicy { operator_publishers: Vec::new(), agent_budget: Some(1_000), operator_budget: None });
        assert_eq!(prov.eligibility(&entry), Ok(()), "configured to match the policy");
        prov.set_fuel_policy(FuelPolicy { operator_publishers: Vec::new(), agent_budget: Some(500), operator_budget: None });
        assert_eq!(prov.eligibility(&entry), Ok(()), "a tighter budget is admitted");
        prov.require_provenance(vec![key, KeyId::from_bytes([0xcd; 32])]).expect("before the first round");
        assert_eq!(prov.eligibility(&entry), Err("policy_provenance"), "a trusted key the policy does not list is looser");
        prov.require_provenance(vec![key]).expect("before the first round");
        assert_eq!(prov.eligibility(&entry), Ok(()), "the policy's own keys");
        // #1060 review round 1, M1: the policy binds nothing, so its trusted key provides nothing. A provisioner that
        // binds the key widens what installs beyond the report: `policy_binding`. Seen failing first with `binds_as`
        // checking only the policy's keys, as it did (`Ok(())`).
        let mut wider = PublisherBindings::new();
        wider.bind(key, vec![mycelium::capability::NamespacePattern::parse("text").unwrap()]).unwrap();
        prov.bind_publishers(wider).expect("before the first round");
        assert_eq!(prov.eligibility(&entry), Err("policy_binding"), "a binding the policy does not make is looser");
        prov.bind_publishers(PublisherBindings::new()).expect("before the first round");
        assert_eq!(prov.eligibility(&entry), Ok(()), "unbound, as the policy is");

        // SR5: a policy that binds the key to namespaces, and a provisioner that does not bind it to the same ones, is
        // looser than the report (`host.install_namespaced` would read a binding nothing enforces): `policy_binding`.
        // Seen failing first with the `binds_as` arm planted out (the entry was eligible).
        let mut bound = h.clone();
        bound.publisher_namespaces = [(key_name(&key), vec!["text".into(), "tool/echo".into()])].into();
        let host = Arc::new(WasmHost::metered().unwrap());
        let agent = unstarted_agent();
        agent.attach_host_policy(host.host_policy(&bound)).unwrap();
        let mut prov = Provisioner::new(Arc::clone(&agent), host, InstallableCatalog::new(), Arc::new(InMemorySource::new()), 1.0).unwrap();
        prov.require_provenance(vec![key]).expect("before the first round");
        prov.set_fuel_policy(FuelPolicy { operator_publishers: Vec::new(), agent_budget: Some(1_000), operator_budget: None });
        assert_eq!(prov.eligibility(&entry), Err("policy_binding"), "the policy binds the key and the provisioner does not");
        let pattern = |p: &str| mycelium::capability::NamespacePattern::parse(p).unwrap();
        let mut narrower = PublisherBindings::new();
        narrower.bind(key, vec![pattern("text")]).unwrap();
        prov.bind_publishers(narrower).expect("before the first round");
        assert_eq!(prov.eligibility(&entry), Err("policy_binding"), "other patterns than the policy's");
        let mut same = PublisherBindings::new();
        same.bind(key, vec![pattern("tool/echo"), pattern("text")]).unwrap();
        prov.bind_publishers(same).expect("before the first round");
        assert_eq!(prov.eligibility(&entry), Ok(()), "the policy's own binding, in any order");
    }

    /// Structural poll: installs run as background tasks, so completion is awaited, not assumed.
    async fn wait_live(prov: &Provisioner, n: usize) {
        for _ in 0..200 {
            if prov.hosted_count() == n && prov.installing_count() == 0 {
                return;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        panic!(
            "hosted_count did not settle at {n} (live={}, installing={})",
            prov.hosted_count(),
            prov.installing_count()
        );
    }

    /// #736's review, defect A, at the runtime map: once kinds are declared, neither a fuel policy nor
    /// a direct registration puts back a runtime for a kind outside them (the eligibility refusal is
    /// `a_blob_only_stem_never_installs_a_wasm_component`, in `stem.rs`). Seen failing first with the
    /// guard in `set_fuel_policy` removed: the WASM runtime was back.
    #[tokio::test]
    async fn declared_kinds_hold_against_a_fuel_policy_and_a_registration() {
        let agent = live_agent().await;
        let host = Arc::new(WasmHost::new().expect("engine"));
        let mut prov = Provisioner::new(Arc::clone(&agent), Arc::clone(&host), InstallableCatalog::new(), Arc::new(InMemorySource::new()), 1.0).expect("provisioner");
        assert!(prov.runtimes.contains_key(&ArtifactKind::WasmComponent), "registered by new()");
        prov.restrict_kinds([ArtifactKind::Blob]);
        assert!(prov.runtimes.is_empty(), "the undeclared WASM runtime is dropped");
        prov.set_fuel_policy(FuelPolicy { operator_publishers: Vec::new(), agent_budget: Some(1_000_000), operator_budget: None });
        assert!(!prov.runtimes.contains_key(&ArtifactKind::WasmComponent), "a fuel policy does not re-register it");
        prov.register_runtime(Arc::new(WasmComponentRuntime::new(host)));
        assert!(!prov.runtimes.contains_key(&ArtifactKind::WasmComponent), "nor does a registration");
        prov.register_runtime(Arc::new(crate::runtime::BlobRuntime::new(std::env::temp_dir())));
        assert!(prov.runtimes.contains_key(&ArtifactKind::Blob), "a declared kind registers");
        let entry = InstallableEntry::new(Capability::new("text", "echo"), ArtifactId::of(ECHO_COMPONENT));
        assert_eq!(prov.eligibility(&entry), Err("kind_not_declared"));
        agent.shutdown().await;
    }

    /// SR3 (`docs/plans/external-security-review-2026-12-17.md`, decided 2026-12-18): **the operator's memory cap bounds
    /// an instance, and an entry's signed `mem_bytes` only lowers it.** The echo component's start-up needs more than
    /// 64 KiB (`a_component_cannot_grow_its_memory_past_the_cap`) and runs in 16 MiB. Under a 64 KiB cap an undeclared
    /// entry (`mem_bytes = 0`) gets the cap and cannot start; under the 256 MiB default a 64 KiB request is its limit
    /// and cannot start, while a 16 MiB request and an undeclared entry run. An entry asking for more than the cap is
    /// refused at election (`memory_cap`) — never installed with less than it signed for — while a blob entry asking
    /// as much is not (its memory is not the cap's), and an entry at the cap is eligible. (`[hosts]`' refusal of a cap
    /// of `0` or above 4 GiB is `hosts_refuses_an_unknown_key`, in `mycelium`; the stem's wiring is
    /// `hosts_memory_limit_bytes_reaches_the_stems_wasm_host`.) Seen failing first: the instance limit was fixed at
    /// 256 MiB, so the 64 KiB cap and the 64 KiB request both started, and nothing refused the entry above the cap.
    #[tokio::test]
    async fn the_operator_memory_cap_bounds_an_instance_and_a_signed_request_only_lowers_it() {
        use crate::runtime::{ArtifactRuntime, RuntimeCtx};
        let agent = live_agent().await;
        let mut source = InMemorySource::new();
        let id = source.insert(ECHO_COMPONENT.to_vec());
        let source: Arc<dyn ArtifactSource + Send + Sync> = Arc::new(source);
        let installs = |cap: Option<u64>, mem_bytes: u64, name: &'static str| {
            let (agent, source) = (Arc::clone(&agent), Arc::clone(&source));
            async move {
                let host = WasmHost::new().expect("engine");
                let host = Arc::new(match cap { Some(c) => host.with_memory_cap(c), None => host });
                let entry = InstallableEntry::new(Capability::new("text", name), id).with_requirements(0, mem_bytes);
                let ctx = RuntimeCtx { agent, trace: None, install_token: 0, shadow: false };
                WasmComponentRuntime::new(host).install(entry, source, ctx, Arc::new(|_, _| {})).await.map(drop).is_ok()
            }
        };
        assert!(!installs(Some(64 * 1024), 0, "capped").await, "an undeclared entry runs under the operator's cap, not the default");
        assert!(!installs(None, 64 * 1024, "asks_little").await, "a signed request below the cap is the instance's limit");
        assert!(installs(None, 16 << 20, "asks_enough").await, "a request below the cap that the component fits in runs");
        assert!(installs(None, 0, "undeclared").await, "an undeclared entry under the default cap runs");
        assert!(installs(Some(32 << 20), 0, "capped_enough").await, "a cap the component fits in runs it");
        // A request above the cap does not raise it: the runtime runs the install under the cap (the provisioner refuses
        // such an entry at election first, below; a direct caller of `install` gets the cap).
        assert!(!installs(Some(64 * 1024), 256 << 20, "asks_more").await, "a request above the cap is held to the cap");
        assert!(installs(Some(32 << 20), u64::MAX, "asks_everything").await, "held to a cap it fits in, it runs");

        // Election: above the cap refused by name; at the cap eligible; a blob's memory is not the cap's.
        let cap = 32 << 20;
        let host = Arc::new(WasmHost::new().expect("engine").with_memory_cap(cap));
        let mut prov = Provisioner::new(Arc::clone(&agent), host, InstallableCatalog::new(), Arc::clone(&source), 1.0).expect("provisioner");
        prov.set_resource_policy(Arc::new(FixedProbe { mem: u64::MAX / 2, disk: u64::MAX / 2 }), 1.0);
        prov.register_runtime(Arc::new(crate::runtime::BlobRuntime::new(std::env::temp_dir())));
        let wasm = |mem: u64| InstallableEntry::new(Capability::new("text", "echo"), id).with_requirements(0, mem);
        let before = prov.ineligible_skips();
        assert_eq!(prov.eligibility(&wasm(cap + 1)), Err("memory_cap"));
        assert_eq!(prov.ineligible_skips(), before + 1, "the refusal is counted");
        assert_eq!(prov.eligibility(&wasm(cap)), Ok(()));
        assert_eq!(prov.eligibility(&wasm(0)), Ok(()));
        assert_eq!(prov.eligibility(&wasm(cap + 1).with_kind(ArtifactKind::Blob)), Ok(()), "a blob's memory is not the cap's");
        // A fuel policy rebuilds the WASM runtime over the same host, and the cap holds.
        prov.set_fuel_policy(FuelPolicy::default());
        assert_eq!(prov.eligibility(&wasm(cap + 1)), Err("memory_cap"), "the cap survives a fuel policy");
        agent.shutdown().await;
    }

    /// #736's review, defect B: the presence floor chose the cheapest loadable entry **before** checking
    /// provenance and eligibility, so a smaller line for the same capability — unsigned, signed by a key
    /// this node does not trust, or of a kind it has no runtime for, gossiped under `installable/` by any
    /// member — won every round, was refused every round, and the valid entry was never reached. The
    /// floor now picks the cheapest entry that passes both, as the demand path does. A line of the same
    /// size (a tie) is the same case, and so is an untrusted line naming an artifact this node already
    /// hosts for something else, which held the floor at `already_hosted`. Seen failing first: the
    /// unsigned case started nothing and recorded `provenance_rejected`; the hosted-artifact case failed
    /// again (`already_hosted`) against a first fix that read the hosted check before provenance.
    #[tokio::test]
    async fn a_cheaper_bad_entry_does_not_stall_the_presence_floor() {
        let trusted = PairKey::for_demo(42);
        let stranger = PairKey::for_demo(43);
        for case in ["unsigned", "unsigned, same size", "untrusted signer", "kind with no runtime", "untrusted, naming a hosted artifact"] {
            // A node per case: a withdrawn install's tombstone need not have cleared the next case's view.
            let agent = live_agent().await;
            let host = Arc::new(WasmHost::new().expect("engine"));
            let mut source = InMemorySource::new();
            let good = source.insert(ECHO_COMPONENT.to_vec());
            let bad = source.insert(b"a cheaper line".to_vec());
            let cheap = InstallableEntry::new(Capability::new("text", "echo"), bad).with_cost(1, 1);
            let cheap = match case {
                "unsigned" => cheap,
                "unsigned, same size" => cheap.with_cost(ECHO_COMPONENT.len() as u64, 1),
                "untrusted, naming a hosted artifact" => cheap.signed_for_test(&stranger),
                "untrusted signer" => cheap.signed_for_test(&stranger),
                _ => cheap.with_kind(ArtifactKind::Blob).signed_for_test(&trusted),
            };
            let mut catalog = InstallableCatalog::new();
            catalog.add(cheap);
            catalog.add(
                InstallableEntry::new(Capability::new("text", "echo"), good)
                    .with_cost(ECHO_COMPONENT.len() as u64, 1)
                    .signed_for_test(&trusted),
            );
            let mut prov = Provisioner::new(Arc::clone(&agent), host, catalog, Arc::new(source), 1.0).expect("provisioner");
            trust_bound(&mut prov, vec![trusted.id()]);
            prov.supervise(CapFilter::new("text", "echo"), 1);
            if case == "untrusted, naming a hosted artifact" {
                // This node already holds `bad`, as something else (a reservation stands in for it).
                prov.hosted().map.insert(bad, HostedState::Installing { token: 0, reserved: Default::default(), loading: new_loading(), serves: (Arc::from("text"), Arc::from("other")) });
            }
            let sink = Arc::new(mycelium::decision::DecisionSink::default());
            prov.with_decision_trace(Arc::clone(&sink));
            assert_eq!(prov.provision_round(), 1, "{case}: the floor reaches the valid entry: {:?}",
                sink.snapshot().iter().map(|r| (r.rule.clone(), r.reason.clone())).collect::<Vec<_>>());
            let held = usize::from(case == "untrusted, naming a hosted artifact");
            for _ in 0..200 {
                if prov.hosted_count() == 1 && prov.installing_count() == held {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
            assert_eq!((prov.hosted_count(), prov.installing_count()), (1, held), "{case}: the valid entry went live");
            assert!(prov.hosted_artifact_for(&CapFilter::new("text", "echo")) == Some(good), "{case}: the valid entry is the one installed");
            assert!(sink.snapshot().iter().any(|r| r.rule == "prov.presence_floor" && r.reason == "below_floor"), "{case}");
            agent.shutdown().await;
        }
        // Only bad entries: the floor refuses by the reason the best of them failed on.
        let agent = live_agent().await;
        let host = Arc::new(WasmHost::new().expect("engine"));
        let mut source = InMemorySource::new();
        let bad = source.insert(ECHO_COMPONENT.to_vec());
        let mut catalog = InstallableCatalog::new();
        catalog.add(InstallableEntry::new(Capability::new("text", "echo"), bad).signed_for_test(&stranger));
        let mut prov = Provisioner::new(Arc::clone(&agent), host, catalog, Arc::new(source), 1.0).expect("provisioner");
        trust_bound(&mut prov, vec![trusted.id()]);
        prov.supervise(CapFilter::new("text", "echo"), 1);
        let sink = Arc::new(mycelium::decision::DecisionSink::default());
        prov.with_decision_trace(Arc::clone(&sink));
        assert_eq!(prov.provision_round(), 0);
        assert!(sink.snapshot().iter().any(|r| r.rule == "prov.presence_floor" && r.reason == "provenance_rejected"));
        agent.shutdown().await;
    }

    // ── Item 4 PR 4c: the provisioner against the rights ledger ──────────────────────────────

    fn rights_ledger(tag: &str) -> RightsLedger {
        let dir = std::env::temp_dir().join(format!("myc-rights-{tag}-{}", alloc_port()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        RightsLedger::open(dir.join("rights.journal")).expect("ledger opens")
    }

    fn principal(s: &str) -> PrincipalId {
        PrincipalId::new(s).unwrap()
    }

    async fn declare_and_await_demand(agent: &GossipAgent, ns: &str, name: &str) -> mycelium::RequirementHandle {
        let req = agent
            .capabilities()
            .declare_requirement(CapFilter::new(ns, name), Duration::from_secs(30));
        for _ in 0..40 {
            if !agent.capabilities().demand(&CapFilter::new(ns, name)).demanding_nodes.is_empty() {
                return req;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        panic!("requirement {ns}/{name} did not register as demand");
    }

    /// Structural poll: the rejection is recorded off the admission path, so it is awaited.
    async fn wait_rejections(rights: &InstallRights, n: u64) {
        for _ in 0..200 {
            if rights.ledger.lock().await.view().rejections() == n {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("the ledger never recorded {n} rejection(s)");
    }

    /// No right allocated → the install is refused before any `Installing` reservation, the
    /// refusal is counted on the provisioner and **recorded** in the ledger, and the published
    /// head says the holder holds nothing.
    #[tokio::test]
    async fn an_install_is_refused_and_recorded_when_the_node_holds_no_rights() {
        use mycelium::control::ledger::PublishedRightsHead;
        let agent = live_agent().await;
        let host = Arc::new(WasmHost::new().expect("engine"));
        let mut source = InMemorySource::new();
        let id = source.insert(ECHO_COMPONENT.to_vec());
        let mut catalog = InstallableCatalog::new();
        catalog.add(InstallableEntry::new(Capability::new("text", "echo"), id));
        let mut prov = Provisioner::new(Arc::clone(&agent), host, catalog, Arc::new(source), 1.0).expect("provisioner");
        // A key, on a node of no fleet: there is nothing to sign for.
        let key = ed25519_dalek::SigningKey::from_bytes(&[7u8; 32]);
        prov.with_install_rights(rights_ledger("none"), principal("node-a"), "installs", Some(key));
        agent.set_control_profile(mycelium::control::Profile::EnforceAllocated);

        let _req = declare_and_await_demand(&agent, "text", "echo").await;
        assert_eq!(prov.provision_round(), 0, "no rights, no install");
        assert_eq!(prov.installing_count(), 0, "refused before the reservation, not after");
        assert_eq!(prov.rights_refusals(), 1);

        let rights = Arc::clone(prov.install_rights.as_ref().unwrap());
        wait_rejections(&rights, 1).await;

        let key = format!("{}node-a", mycelium::signal::kv_ns::RIGHTS_HEAD);
        let published = PublishedRightsHead::decode(&agent.kv().get(&key).expect("head published"))
            .expect("head decodes");
        assert_eq!(published.head.holder, principal("node-a"));
        assert!(published.head.totals.is_empty(), "nothing held: {:?}", published.head.totals);
        assert!(!published.is_signed(), "the node is in no fleet, so the head is a claim without proof");
    }

    /// ADR §7, shadow before enforcement: with no rights allocated and the node's profile left at
    /// its default (`Legacy`), the install is **admitted**, the would-refuse tripwire counts it, and
    /// the ledger still records the rejection — the number an operator watches before opting into
    /// `EnforceAllocated`. `Observe` and `EnforceLocal` behave the same for a Tier C bound.
    #[tokio::test]
    async fn without_enforce_allocated_a_rights_shortfall_is_counted_and_recorded_but_admitted() {
        let agent = live_agent().await;
        let host = Arc::new(WasmHost::new().expect("engine"));
        let mut source = InMemorySource::new();
        let id = source.insert(ECHO_COMPONENT.to_vec());
        let mut catalog = InstallableCatalog::new();
        catalog.add(InstallableEntry::new(Capability::new("text", "echo"), id));
        let mut prov = Provisioner::new(Arc::clone(&agent), host, catalog, Arc::new(source), 1.0).expect("provisioner");
        prov.with_install_rights(rights_ledger("shadow"), principal("node-s"), "installs", None);
        assert_eq!(agent.control_profile(), mycelium::control::Profile::Legacy, "the default");

        let _req = declare_and_await_demand(&agent, "text", "echo").await;
        assert_eq!(prov.provision_round(), 1, "admitted under a non-enforcing profile");
        assert_eq!((prov.rights_refusals(), prov.rights_would_refuse()), (0, 1));
        let rights = Arc::clone(prov.install_rights.as_ref().unwrap());
        wait_rejections(&rights, 1).await; // recorded all the same
        wait_live(&prov, 1).await;
    }

    /// One unit allocated → one install proceeds, the second is refused; the head carries the
    /// allocation and verifies under the holder's key. Rights bound *concurrency*, and a live
    /// install is as consumed as one in flight.
    #[tokio::test]
    async fn installs_are_bounded_by_the_allocated_units_and_the_head_is_signed() {
        use ed25519_dalek::SigningKey;
        use mycelium::control::ledger::{PublishedRightsHead, Right, RightState};
        use mycelium::mandate::TermId;

        let (agent, dir) = live_agent_in_a_fleet().await;
        let host = Arc::new(WasmHost::new().expect("engine"));
        let mut source = InMemorySource::new();
        let id_a = source.insert(ECHO_COMPONENT.to_vec());
        // A second, different, valid component — whichever the round picks first installs, the
        // other is refused; the test does not depend on the catalog's order.
        let id_b = source.insert(include_bytes!("../tests/fixtures/unit_convert_component.wasm").to_vec());
        let mut catalog = InstallableCatalog::new();
        catalog.add(InstallableEntry::new(Capability::new("text", "echo"), id_a));
        catalog.add(InstallableEntry::new(Capability::new("text", "echo2"), id_b));

        let mut ledger = rights_ledger("one");
        ledger
            .allocate(Right {
                holder: principal("node-b"),
                resource: "installs".into(),
                units: 1,
                allocated_by: principal("operator"),
                term: TermId::new("t1").unwrap(),
                state: RightState::Serving,
                valid_until_ms: u64::MAX,
            })
            .await
            .expect("allocated");
        let signing = SigningKey::from_bytes(&[7u8; 32]);
        let public = |sk: &SigningKey| mycelium::sig::SecretKey::ed25519(sk).public().clone();
        let (holders, anothers) = (public(&signing), public(&SigningKey::from_bytes(&[9u8; 32])));

        let mut prov = Provisioner::new(Arc::clone(&agent), host, catalog, Arc::new(source), 1.0).expect("provisioner");
        prov.with_install_rights(ledger, principal("node-b"), "installs", Some(signing));
        agent.set_control_profile(mycelium::control::Profile::EnforceAllocated);

        let _r1 = declare_and_await_demand(&agent, "text", "echo").await;
        let _r2 = declare_and_await_demand(&agent, "text", "echo2").await;
        assert_eq!(prov.provision_round(), 1, "one unit held: exactly one install starts");
        assert_eq!(prov.rights_refusals(), 1, "the second was refused");
        let rights = Arc::clone(prov.install_rights.as_ref().unwrap());
        wait_rejections(&rights, 1).await;

        let key = format!("{}node-b", mycelium::signal::kv_ns::RIGHTS_HEAD);
        let published = PublishedRightsHead::decode(&agent.kv().get(&key).expect("head published"))
            .expect("head decodes");
        assert_eq!(published.head.totals, vec![("installs".to_string(), 1)]);
        assert!(published.is_signed());
        let fleet = agent.fleet_id().expect("the node's fleet");
        assert_eq!(published.verify(&principal("node-b"), fleet, &[holders]), Ok(()), "signed by the holder's key, for its fleet");
        assert!(published.verify(&principal("node-b"), fleet, &[anothers]).is_err(), "and by no other");

        // A live install still consumes the unit: a later round refuses again rather than
        // starting the second artifact once the first is serving.
        wait_live(&prov, 1).await;
        assert_eq!(prov.provision_round(), 0, "the one unit is consumed by the live install");
        assert_eq!(prov.rights_refusals(), 2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn provisions_an_unmet_requirement_then_stops_once_satisfied() {
        let agent = live_agent().await;
        let host = Arc::new(WasmHost::new().expect("engine"));

        // Catalog: installing this artifact would provide text/echo.
        let mut source = InMemorySource::new();
        let id = source.insert(ECHO_COMPONENT.to_vec());
        let mut catalog = InstallableCatalog::new();
        catalog.add(InstallableEntry::new(Capability::new("text", "echo"), id));

        let mut prov = Provisioner::new(
            Arc::clone(&agent),
            host,
            catalog,
            Arc::new(source),
            1.0, // single provisioner: always self-elect
        ).expect("provisioner");

        // No requirement yet → nothing to provision.
        assert_eq!(prov.provision_round(), 0, "no demand, no provisioning");

        // Declare a requirement for text/echo → demand with no provider.
        let _req = agent
            .capabilities()
            .declare_requirement(CapFilter::new("text", "echo"), Duration::from_secs(30));
        // Let the req/ write land.
        let mut saw_demand = false;
        for _ in 0..40 {
            let d = agent.capabilities().demand(&CapFilter::new("text", "echo"));
            if !d.demanding_nodes.is_empty() {
                saw_demand = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert!(saw_demand, "requirement should register as demand");

        // The provisioner satisfies it: starts the install (a background task), which pulls +
        // instantiates + advertises on completion.
        assert_eq!(prov.provision_round(), 1, "unmet requirement should start an install");
        wait_live(&prov, 1).await;

        // The advertisement relieves demand — a provider now exists.
        let mut saw_provider = false;
        for _ in 0..40 {
            let d = agent.capabilities().demand(&CapFilter::new("text", "echo"));
            if !d.providers.is_empty() {
                saw_provider = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert!(saw_provider, "provisioned capability should advertise itself");

        // Idempotent: a second round provisions nothing (already hosted + now has a provider).
        assert_eq!(prov.provision_round(), 0, "satisfied requirement is not re-provisioned");
        assert_eq!(prov.hosted_count(), 1);

        // The provisioned capability is callable: an inbound RPC reaches the component's `handle`.
        let reply = agent
            .service()
            .rpc_call(
                agent.node_id().clone(),
                crate::runtime::cap_invoke_kind("text", "echo"),
                b"call me".to_vec(),
                Duration::from_secs(5),
            )
            .await
            .expect("served capability replies");
        assert_eq!(reply.as_ref(), b"call me", "the hosted component echoed the invocation");

        agent.shutdown().await;
    }

    /// ER20 (R12-02): **the demand pass installs the line that satisfies what was asked for.** Two editions of
    /// `text/echo` in the catalogue, the first `edition = 1`; the requirement asks for `edition = 2`. Seen failing
    /// first: the round installed edition 1 — the first line of the name — which satisfies nobody, and then held the
    /// name. The edition-1 line is now answered `no_matching_demand` and edition 2 goes live.
    #[tokio::test]
    async fn the_demand_pass_installs_the_edition_that_was_asked_for() {
        use mycelium::{CapConstraint, CapValue};
        let agent = live_agent().await;
        let host = Arc::new(WasmHost::new().expect("engine"));
        let mut source = InMemorySource::new();
        let v1 = source.insert(ECHO_COMPONENT.to_vec());
        let v2 = source.insert(include_bytes!("../tests/fixtures/unit_convert_component.wasm").to_vec());
        let mut catalog = InstallableCatalog::new();
        catalog.add(InstallableEntry::new(Capability::new("text", "echo").with("edition", CapValue::Integer(1)), v1));
        catalog.add(InstallableEntry::new(Capability::new("text", "echo").with("edition", CapValue::Integer(2)), v2));
        let mut prov = Provisioner::new(Arc::clone(&agent), host, catalog, Arc::new(source), 1.0).expect("provisioner");
        let wanted = CapFilter::new("text", "echo").with("edition", CapConstraint::Eq(CapValue::Integer(2)));
        let _req = agent.capabilities().declare_requirement(wanted.clone(), Duration::from_secs(30));
        for _ in 0..40 {
            if !agent.capabilities().demand(&wanted).demanding_nodes.is_empty() { break; }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert_eq!(prov.provision_round(), 1, "one install starts");
        wait_live(&prov, 1).await;
        assert_eq!(prov.hosted_artifact_for(&wanted), Some(v2), "the edition asked for is the one installed");
        assert_eq!(prov.hosted_count(), 1, "and nothing else");
        assert_eq!(prov.provision_round(), 0, "satisfied: nothing more starts");
        agent.shutdown().await;
    }

    #[tokio::test]
    async fn supervision_brings_a_capability_live_with_no_demander() {
        // M14: a presence invariant ("keep >=1 provider of text/echo alive") provisions the
        // capability with NO organic demand — and because a restart re-runs this same path when a
        // dead provider's cap/ evaporates, restart and first-time provisioning are identical.
        let agent = live_agent().await;
        let host = Arc::new(WasmHost::new().expect("engine"));

        let mut source = InMemorySource::new();
        let id = source.insert(ECHO_COMPONENT.to_vec());
        let mut catalog = InstallableCatalog::new();
        catalog.add(InstallableEntry::new(Capability::new("text", "echo"), id));

        let mut prov =
            Provisioner::new(Arc::clone(&agent), host, catalog, Arc::new(source), 1.0).expect("provisioner");

        // No demand and no policy yet → nothing happens.
        assert_eq!(prov.provision_round(), 0, "no demand, no policy");

        // Supervise: keep >=1 provider of text/echo alive.
        prov.supervise(CapFilter::new("text", "echo"), 1);

        // The presence invariant alone (no demander) brings the capability live.
        assert_eq!(prov.provision_round(), 1, "presence invariant provisions with no demander");
        wait_live(&prov, 1).await;

        // It actually serves invocations.
        let reply = agent
            .service()
            .rpc_call(
                agent.node_id().clone(),
                crate::runtime::cap_invoke_kind("text", "echo"),
                b"supervised".to_vec(),
                Duration::from_secs(5),
            )
            .await
            .expect("served");
        assert_eq!(reply.as_ref(), b"supervised");

        // Invariant satisfied (a live provider exists) → subsequent rounds are no-ops.
        let mut saw_provider = false;
        for _ in 0..40 {
            if !agent.capabilities().demand(&CapFilter::new("text", "echo")).providers.is_empty() {
                saw_provider = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert!(saw_provider, "supervised capability advertises a provider");
        assert_eq!(prov.provision_round(), 0, "invariant satisfied → no re-provisioning");

        agent.shutdown().await;
    }

    #[tokio::test]
    async fn track2b_sheds_a_provider_when_over_max() {
        // Track 2b: the symmetric shed path. Bring a capability live, then a band whose `max` is
        // below the live count makes the hosting node ranked beyond it withdraw (tombstone + stop
        // serving). (Single-node: max=0 forces shed of the one local provider — the cross-node
        // case is the identical code path against real provider counts.)
        let agent = live_agent().await;
        let host = Arc::new(WasmHost::new().expect("engine"));

        let mut source = InMemorySource::new();
        let id = source.insert(ECHO_COMPONENT.to_vec());
        let mut catalog = InstallableCatalog::new();
        catalog.add(InstallableEntry::new(Capability::new("text", "echo"), id));

        let mut prov =
            Provisioner::new(Arc::clone(&agent), host, catalog, Arc::new(source), 1.0).expect("provisioner");

        // Bring it live via a min>=1 invariant.
        prov.supervise(CapFilter::new("text", "echo"), 1);
        assert_eq!(prov.provision_round(), 1);
        wait_live(&prov, 1).await;

        // Wait until the provider is observable (the shed decision is based on the live count).
        let mut saw_provider = false;
        for _ in 0..40 {
            if !agent.capabilities().demand(&CapFilter::new("text", "echo")).providers.is_empty() {
                saw_provider = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert!(saw_provider, "provider must be observable before it can be shed");

        // Replace the policy with a band that wants *fewer* than are live (max=0) → shed.
        prov.policies.clear();
        prov.supervise_band(CapFilter::new("text", "echo"), 0, 0);
        prov.provision_round(); // shed pass withdraws the local provider
        assert_eq!(prov.hosted_count(), 0, "over-max provider is withdrawn");

        agent.shutdown().await;
    }

    #[tokio::test]
    async fn require_provenance_refuses_unsigned_but_installs_trusted_signed() {
        use crate::catalog::InstallableEntry;

        let agent = live_agent().await;
        let host = Arc::new(WasmHost::new().expect("engine"));
        let sk = PairKey::for_demo(42);
        let trusted = sk.id();

        let mut source = InMemorySource::new();
        let id = source.insert(ECHO_COMPONENT.to_vec());
        let source: Arc<dyn crate::ArtifactSource + Send + Sync> = Arc::new(source);

        // Unsigned catalog entry + provenance required → refused.
        let mut unsigned_cat = InstallableCatalog::new();
        unsigned_cat.add(InstallableEntry::new(Capability::new("text", "echo"), id));
        let mut p1 = Provisioner::new(
            Arc::clone(&agent), Arc::clone(&host), unsigned_cat, Arc::clone(&source), 1.0).expect("provisioner");
        trust_bound(&mut p1, vec![trusted]);
        p1.supervise(CapFilter::new("text", "echo"), 1);
        assert_eq!(p1.provision_round(), 0, "unsigned artifact refused under provenance policy");
        assert_eq!(p1.hosted_count(), 0);

        // Signed by the trusted publisher → installed.
        let mut signed_cat = InstallableCatalog::new();
        signed_cat.add(InstallableEntry::new(Capability::new("text", "echo"), id).signed_for_test(&sk));
        let mut p2 = Provisioner::new(Arc::clone(&agent), host, signed_cat, source, 1.0).expect("provisioner");
        trust_bound(&mut p2, vec![trusted]);
        p2.supervise(CapFilter::new("text", "echo"), 1);
        assert_eq!(p2.provision_round(), 1, "trusted-signed artifact starts installing");
        wait_live(&p2, 1).await;

        agent.shutdown().await;
    }

    /// D19's gate (plan F1): an entry signed by an agent principal that loops is stopped at the
    /// budget and the record says so by name; the operator's entry runs unbounded to completion
    /// under the same policy. (That the *budget*, not the component, decides is the host-level
    /// test `a_metered_host_gives_each_instance_its_own_budget` — one node hosts one content
    /// address once, so the same bytes cannot be catalogued twice here.) Seen failing first with
    /// the budget applied uniformly: the operator's echo stopped too.
    #[tokio::test]
    async fn an_agent_published_entry_that_loops_is_stopped_at_its_budget_and_the_operators_is_not() {
        use crate::catalog::InstallableEntry;
        use crate::runtime::{FuelPolicy, InvocationOutcome};
        const SPIN_COMPONENT: &[u8] = include_bytes!("../tests/fixtures/spin_component.wasm");
        const AGENT_BUDGET: u64 = 1_000;

        let agent = live_agent().await;
        let host = Arc::new(WasmHost::metered().expect("engine"));
        let operator = PairKey::for_demo(11);
        let author = PairKey::for_demo(12);
        let operator_key = operator.id();
        let author_key = author.id();

        let mut source = InMemorySource::new();
        let spin = source.insert(SPIN_COMPONENT.to_vec());
        let echo = source.insert(ECHO_COMPONENT.to_vec());
        let mut catalog = InstallableCatalog::new();
        // The agent's loop and the operator's echo.
        catalog.add(InstallableEntry::new(Capability::new("text", "spin"), spin).signed_for_test(&author));
        catalog.add(InstallableEntry::new(Capability::new("text", "echo"), echo).signed_for_test(&operator));

        let mut prov = Provisioner::new(Arc::clone(&agent), host, catalog, Arc::new(source), 1.0).expect("provisioner");
        trust_bound(&mut prov, vec![operator_key, author_key]);
        prov.set_fuel_policy(FuelPolicy {
            operator_publishers: vec![operator_key],
            agent_budget: Some(AGENT_BUDGET),
            operator_budget: None,
        });
        for name in ["spin", "echo"] {
            prov.supervise(CapFilter::new("text", name), 1);
        }
        for _ in 0..40 {
            prov.provision_round();
            if prov.hosted_count() == 2 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        wait_live(&prov, 2).await;

        let call = |name: &'static str| {
            let agent = Arc::clone(&agent);
            async move {
                agent
                    .service()
                    .rpc_call(agent.node_id().clone(), crate::runtime::cap_invoke_kind("text", name),
                        b"payload".to_vec(), Duration::from_secs(10))
                    .await
                    .expect("the serve loop answers")
            }
        };
        let spun = String::from_utf8_lossy(&call("spin").await).into_owned();
        assert!(spun.contains("fuel exhausted") && spun.contains(&AGENT_BUDGET.to_string()),
            "the agent's loop is stopped at its budget and the reply names it: {spun}");
        assert_eq!(call("echo").await.as_ref(), b"payload", "the operator's echo runs unbounded to completion");

        let outcomes: Vec<(String, InvocationOutcome)> =
            prov.invocations().into_iter().map(|r| (r.provides, r.outcome)).collect();
        assert_eq!(outcomes, vec![
            ("text/spin".to_string(), InvocationOutcome::FuelExhausted { budget: AGENT_BUDGET }),
            ("text/echo".to_string(), InvocationOutcome::Completed),
        ], "the execution record names the stop and the budget");
        let signers: Vec<Option<KeyId>> = prov.invocations().into_iter().map(|r| r.signer).collect();
        assert_eq!(signers, vec![Some(author_key), Some(operator_key)]);

        // Still live: a stopped call is a stopped call, not a dead install — the trapped instance
        // is replaced (wasmtime refuses to re-enter one), and the next call gets a fresh budget.
        // Found by this gate: before the replacement, the second call answered *cannot enter
        // component instance*, a dead install behind a live advertisement.
        assert_eq!(prov.hosted_count(), 2);
        let again = String::from_utf8_lossy(&call("spin").await).into_owned();
        assert!(again.contains("fuel exhausted"), "{again}");
        agent.shutdown().await;
    }

    /// Row D's harness: a node hosting only the `spin` fixture (a guest that never returns),
    /// signed by an agent principal, under `budget` instructions per call on a metered host.
    async fn hosting_spin(host: WasmHost, budget: Option<u64>) -> (Arc<GossipAgent>, Arc<WasmHost>, Provisioner) {
        use crate::catalog::InstallableEntry;
        use crate::runtime::FuelPolicy;
        const SPIN_COMPONENT: &[u8] = include_bytes!("../tests/fixtures/spin_component.wasm");
        let agent = live_agent().await;
        let host = Arc::new(host);
        let author = PairKey::for_demo(12);
        let mut source = InMemorySource::new();
        let spin = source.insert(SPIN_COMPONENT.to_vec());
        let mut catalog = InstallableCatalog::new();
        catalog.add(InstallableEntry::new(Capability::new("text", "spin"), spin).signed_for_test(&author));
        let mut prov = Provisioner::new(Arc::clone(&agent), Arc::clone(&host), catalog, Arc::new(source), 1.0).expect("provisioner");
        trust_bound(&mut prov, vec![author.id()]);
        if budget.is_some() {
            prov.set_fuel_policy(FuelPolicy { operator_publishers: vec![], agent_budget: budget, operator_budget: None });
        }
        prov.supervise(CapFilter::new("text", "spin"), 1);
        for _ in 0..40 {
            prov.provision_round();
            if prov.hosted_count() == 1 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        wait_live(&prov, 1).await;
        (agent, host, prov)
    }

    async fn call_spin(agent: &Arc<GossipAgent>) -> String {
        let out = agent
            .service()
            .rpc_call(agent.node_id().clone(), crate::runtime::cap_invoke_kind("text", "spin"), b"payload".to_vec(),
                Duration::from_secs(30))
            .await
            .expect("the serve loop answers");
        String::from_utf8_lossy(&out).into_owned()
    }

    /// Row D: guest code runs **off the runtime's worker threads**. On a current-thread runtime
    /// (this test's), a long guest call that ran on the serve task would stall every other task for
    /// its whole duration; a heartbeat task sleeping 10 ms at a time must keep beating while the
    /// call runs. Seen failing first: the heartbeat's longest gap equalled the call
    /// (`the heartbeat stalled for …` with the gap ≈ the call's duration).
    ///
    /// **The call is long by construction.** The guest spins until the host's wall-clock deadline
    /// stops it, and a deadline of `d` is never reached before `d` has passed (`EPOCH_TICK`: the
    /// ticker sleeps at least a tick between epochs, and the deadline is `ceil(d / tick) + 1` of
    /// them), so the call lasts at least `LONG` on any machine. It used to end when a fuel budget
    /// ran out, which is a count of instructions, not a time: a fast runner burned 3 000 000 000
    /// units in 298.7 ms and the minimum-length assertion below failed (CI run 44085801848). Seen
    /// failing first with a budget of 1 000 000: `the call was too short to show anything: 2.28 ms`.
    #[tokio::test]
    async fn a_long_guest_call_does_not_block_another_task_on_a_current_thread_runtime() {
        // How long the guest runs: the deadline, twice the minimum asserted below.
        const LONG: Duration = Duration::from_millis(600);
        // Unmetered, so nothing but the deadline ends the call.
        let (agent, _host, _prov) = hosting_spin(WasmHost::new().expect("engine").with_call_deadline(Some(LONG)), None).await;

        let beating = Arc::new(std::sync::atomic::AtomicBool::new(true));
        let longest_gap = Arc::new(std::sync::Mutex::new(Duration::ZERO));
        let heartbeat = {
            let (beating, longest_gap) = (Arc::clone(&beating), Arc::clone(&longest_gap));
            tokio::spawn(async move {
                let mut last = std::time::Instant::now();
                while beating.load(std::sync::atomic::Ordering::Relaxed) {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                    let gap = last.elapsed();
                    last = std::time::Instant::now();
                    let mut g = longest_gap.lock().unwrap();
                    *g = (*g).max(gap);
                }
            })
        };
        let started = std::time::Instant::now();
        let reply = call_spin(&agent).await;
        let call = started.elapsed();
        beating.store(false, std::sync::atomic::Ordering::Relaxed);
        heartbeat.await.unwrap();
        assert!(reply.contains("deadline exceeded"), "the deadline, and nothing else, ended the call: {reply}");
        assert!(call >= Duration::from_millis(300), "the call was too short to show anything: {call:?}");
        let gap = *longest_gap.lock().unwrap();
        assert!(gap < Duration::from_millis(200), "the heartbeat stalled for {gap:?} during a {call:?} guest call");
        agent.shutdown().await;
    }

    /// Row D: a trap does not recompile. A trapped instance is replaced from the install's
    /// compiled component, so N stopped calls cost one compile (the install's), not N + 1 — a
    /// payload that makes a component trap would otherwise force a full Cranelift compile per
    /// request. Seen failing first: `compiles` was 4 after three stopped calls.
    #[tokio::test]
    async fn a_trapping_guest_called_repeatedly_compiles_once() {
        let (agent, host, prov) = hosting_spin(WasmHost::metered().expect("engine"), Some(1_000)).await;
        assert_eq!(host.compiles(), 1, "the install compiles once");
        for _ in 0..3 {
            let reply = call_spin(&agent).await;
            assert!(reply.contains("fuel exhausted"), "{reply}");
        }
        assert_eq!(prov.hosted_count(), 1, "still live after three stopped calls");
        assert_eq!(host.compiles(), 1, "a trapped instance was replaced by recompiling the component");
        agent.shutdown().await;
    }

    /// Review finding 3: the serve loop's deadline path end to end — an unmetered host's call into
    /// a guest that never returns is stopped at the deadline, the reply and the execution record
    /// name it, and the install stays live on a fresh instance (the second call is entered and
    /// stopped the same way, not refused as a poisoned instance). Planted: with the serve loop's
    /// `DeadlineExceeded` arm removed (falling to `HostError`) this fails.
    #[tokio::test]
    async fn the_serve_loop_names_a_deadline_stop_and_serves_on_from_a_fresh_instance() {
        use crate::runtime::InvocationOutcome;
        let host = WasmHost::new().expect("engine").with_call_deadline(Some(Duration::from_millis(200)));
        let (agent, _host, prov) = hosting_spin(host, None).await;
        for _ in 0..2 {
            let reply = call_spin(&agent).await;
            assert!(reply.contains("deadline exceeded") && reply.contains("200 ms"), "{reply}");
        }
        let outcomes: Vec<InvocationOutcome> = prov.invocations().into_iter().map(|r| r.outcome).collect();
        assert_eq!(outcomes, vec![InvocationOutcome::DeadlineExceeded { deadline_ms: 200 }; 2]);
        assert_eq!(prov.hosted_count(), 1, "still live after two stopped calls");
        agent.shutdown().await;
    }

    /// Zero-gaps Z4 (D4): a `tool/{name}` component that answers `describe` publishes **its own**
    /// input schema and description as the MCP tool, not the bridge's generic `{"type":"object"}` —
    /// so an agent reading `tools/{name}/{node}` learns the arguments. Seen failing first: the bridge
    /// published the generic schema whatever the component said.
    #[cfg(feature = "gateway")]
    #[tokio::test]
    async fn a_tool_component_publishes_its_own_schema() {
        use crate::catalog::InstallableEntry;

        let agent = live_agent().await;
        let host = Arc::new(WasmHost::new().expect("engine"));
        let key = PairKey::for_demo(41);
        let mut source = InMemorySource::new();
        let id = source.insert(include_bytes!("../tests/fixtures/calculate_tool_component.wasm").to_vec());
        let mut catalog = InstallableCatalog::new();
        catalog.add(InstallableEntry::new(Capability::new("tool", "calculate"), id).signed_for_test(&key));
        let mut prov = Provisioner::new(Arc::clone(&agent), host, catalog, Arc::new(source), 1.0).expect("provisioner");
        let _req = agent.capabilities().declare_requirement(CapFilter::new("tool", "calculate"), Duration::from_secs(30));
        for _ in 0..40 {
            if !agent.capabilities().demand(&CapFilter::new("tool", "calculate")).demanding_nodes.is_empty() { break; }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert_eq!(prov.provision_round(), 1);
        wait_live(&prov, 1).await;

        let key = format!("tools/calculate/{}", agent.node_id());
        let mut schema = None;
        for _ in 0..80 {
            if let Some(v) = agent.kv().get(&key) { schema = serde_json::from_slice::<serde_json::Value>(&v).ok(); break; }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        let schema = schema.expect("the bridged tool is in KV");
        // ER23 (R22): the value is the arguments' JSON Schema itself, the description at its top level — the pin
        // changed in the open: it read `schema["inputSchema"]["properties"]` of the envelope the gateway wrapped again.
        assert_eq!(schema["properties"]["expression"]["type"], "string", "the component's own schema: {schema}");
        assert!(schema.get("inputSchema").is_none(), "no envelope: {schema}");
        assert!(schema["description"].as_str().unwrap_or("").contains("arithmetic"), "the component's own description: {schema}");

        // And the bridge still answers a call with the component's arithmetic.
        let call = serde_json::json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": "calculate", "arguments": {"expression": "330 * 1024"}}});
        let reply = agent.service().rpc_call(agent.node_id().clone(), "mcp.invoke", call.to_string().into_bytes(), Duration::from_secs(10)).await.expect("the tool answers over mcp.invoke");
        let resp: serde_json::Value = serde_json::from_slice(&reply).unwrap();
        let text = resp["result"]["content"][0]["text"].as_str().unwrap_or("").to_string();
        assert!(text.contains("337920"), "330 × 1024 from inside the component: {resp}");
        agent.shutdown().await;
    }

    /// **A bridged call nobody waits for is not begun** (#788's review, F1). The bridge's tool handler gives up — its
    /// wait elapsed, or it was dropped when its call's authority lapsed or the call was cancelled — and the MCP loop
    /// then releases that call's admission. A call still queued behind a running guest call at that moment used to
    /// be taken off the bridge's channel afterwards and run anyway. `tool/spin` never returns and is stopped at a
    /// 1.5 s deadline: a member's direct call occupies the guest; a tool call through the MCP door queues behind it
    /// and its handler gives up after 300 ms (the 30 s wait, shortened for this tool); once the direct call has been
    /// stopped the abandoned call is skipped — the runtime's log holds the direct call's one invocation and no
    /// second. A tool call made after that is still served. Seen failing first: with the `is_closed` check out of
    /// the serve loop, the log held two invocations.
    #[cfg(feature = "gateway")]
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_bridged_call_nobody_waits_for_is_not_begun() {
        use crate::catalog::InstallableEntry;
        const SPIN_COMPONENT: &[u8] = include_bytes!("../tests/fixtures/spin_component.wasm");
        crate::runtime::TEST_BRIDGE_TIMEOUTS.lock().unwrap().push(("spin".into(), 300));
        let agent = live_agent().await;
        let host = Arc::new(WasmHost::new().expect("engine").with_call_deadline(Some(Duration::from_millis(1500))));
        let mut source = InMemorySource::new();
        let id = source.insert(SPIN_COMPONENT.to_vec());
        let mut catalog = InstallableCatalog::new();
        catalog.add(InstallableEntry::new(Capability::new("tool", "spin"), id));
        let mut prov = Provisioner::new(Arc::clone(&agent), host, catalog, Arc::new(source), 1.0).expect("provisioner");
        prov.supervise(CapFilter::new("tool", "spin"), 1);
        let key = format!("tools/spin/{}", agent.node_id());
        for _ in 0..200 {
            prov.provision_round();
            if prov.hosted_count() == 1 && prov.installing_count() == 0 && agent.kv().get(&key).is_some() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert!(agent.kv().get(&key).is_some(), "tool/spin is hosted and bridged");

        let tool_call = || {
            let agent = Arc::clone(&agent);
            async move {
                let call = serde_json::json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": "spin", "arguments": {}}});
                let reply = agent.service().rpc_call(agent.node_id().clone(), mycelium::signal_kind::MCP_INVOKE, call.to_string().into_bytes(), Duration::from_secs(20)).await.expect("mcp.invoke answers");
                String::from_utf8_lossy(&reply).into_owned()
            }
        };
        // The direct call: it occupies the guest until the deadline stops it.
        let direct = {
            let agent = Arc::clone(&agent);
            tokio::spawn(async move {
                agent.service().rpc_call(agent.node_id().clone(), crate::runtime::cap_invoke_kind("tool", "spin"), b"{}".to_vec(), Duration::from_secs(20)).await
            })
        };
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert_eq!(prov.invocations().len(), 0, "the direct call is still running");
        // The tool call queues behind it, and its handler gives up.
        let abandoned = tool_call().await;
        assert!(abandoned.contains("bridge: rpc call timed out"), "the handler gave up while its call was queued: {abandoned}");
        let stopped = direct.await.unwrap().expect("the direct call is answered");
        assert!(String::from_utf8_lossy(&stopped).contains("deadline exceeded"), "{}", String::from_utf8_lossy(&stopped));
        // Long enough for the abandoned call to have been run to its own deadline, had it begun.
        tokio::time::sleep(Duration::from_millis(2500)).await;
        assert_eq!(prov.invocations().len(), 1, "RAN ABANDONED: the guest ran a bridged call nobody was waiting for");

        // The bridge still serves: a new tool call is begun (and, the guest never returning, given up on).
        let again = tool_call().await;
        assert!(again.contains("bridge: rpc call timed out"), "{again}");
        for _ in 0..200 {
            if prov.invocations().len() == 2 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert_eq!(prov.invocations().len(), 2, "a call somebody waited for when it was taken is begun");
        agent.shutdown().await;
    }

    /// D20's gate (plan F2): a proposed entry loads only into the shadow lane — resolvable as
    /// `{name}.shadow` for comparison, never by the incumbent's filter — a stranger's acceptance
    /// changes nothing, and a listed reviewer's acceptance promotes it. Seen failing first: with
    /// no D20 the proposal installed for real on the first round.
    #[tokio::test]
    async fn a_proposed_entry_loads_only_into_the_shadow_lane_until_a_listed_reviewer_accepts_it() {
        use crate::catalog::InstallableEntry;

        let agent = live_agent().await;
        let host = Arc::new(WasmHost::new().expect("engine"));
        let author = PairKey::for_demo(31);
        let reviewer = PairKey::for_demo(32);
        let stranger = PairKey::for_demo(33);

        let mut source = InMemorySource::new();
        let id = source.insert(ECHO_COMPONENT.to_vec());
        let proposed = InstallableEntry::new(Capability::new("text", "echo"), id).as_proposed().signed_for_test(&author);
        let mut catalog = InstallableCatalog::new();
        catalog.add(proposed.clone());

        let mut prov = Provisioner::new(Arc::clone(&agent), host, catalog, Arc::new(source), 1.0).expect("provisioner");
        trust_bound(&mut prov, vec![author.id()]);
        prov.require_reviewers(vec![reviewer.id()]).expect("before the first round");

        let _req = agent.capabilities().declare_requirement(CapFilter::new("text", "echo"), Duration::from_secs(30));
        for _ in 0..40 {
            if !agent.capabilities().demand(&CapFilter::new("text", "echo")).demanding_nodes.is_empty() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }

        // Round 1: the proposal shadows — live, but not as text/echo.
        assert_eq!(prov.provision_round(), 1, "the proposal loads into the shadow lane");
        wait_live(&prov, 1).await;
        assert_eq!(prov.shadow_count(), 1);
        let mut shadow_seen = false;
        for _ in 0..40 {
            if !agent.capabilities().resolve(&CapFilter::new("text", "echo.shadow")).is_empty() {
                shadow_seen = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert!(shadow_seen, "the shadow is resolvable by its own name, for comparison");
        assert!(agent.capabilities().resolve(&CapFilter::new("text", "echo")).is_empty(),
            "the incumbent's filter never resolves a shadow");
        let reply = agent.service()
            .rpc_call(agent.node_id().clone(), crate::runtime::cap_invoke_kind("text", "echo.shadow"),
                b"compare me".to_vec(), Duration::from_secs(5))
            .await.expect("the shadow answers a call made to it by name");
        assert_eq!(reply.as_ref(), b"compare me");
        assert_eq!(prov.provision_round(), 0, "a shadow is not re-installed and takes no demand");

        // A stranger's acceptance changes nothing.
        let mut cat = InstallableCatalog::new();
        cat.add(proposed.clone().accepted_by(&stranger, Audience::any_fleet()).unwrap());
        prov.refresh_catalog(cat);
        assert_eq!(prov.provision_round(), 0);
        assert_eq!(prov.shadow_count(), 1, "still a shadow under a forged acceptance");
        assert!(agent.capabilities().resolve(&CapFilter::new("text", "echo")).is_empty());

        // The listed reviewer's acceptance promotes it: the shadow is withdrawn, then the entry
        // loads for real under its own name and takes the demand.
        //
        // #1047's CI: this waited a fixed 40 rounds × 50 ms for the real install to go live, so an install slower than
        // that window (a loaded runner compiling the component) failed the test while the provisioner was right. One
        // round withdraws the shadow and starts the install — both synchronous, asserted at once — and the test then
        // waits on the install's own resolution (`installs_resolved`), bounded by the install deadline, not a count.
        let mut cat = InstallableCatalog::new();
        cat.add(proposed.clone().accepted_by(&reviewer, Audience::any_fleet()).unwrap());
        prov.refresh_catalog(cat);
        prov.set_install_deadline(Duration::from_secs(60));
        assert_eq!(prov.provision_round(), 1, "the accepted entry's install starts in the round that withdraws its shadow");
        assert_eq!(prov.shadow_count(), 0, "accepted: withdrawn from the shadow lane");
        prov.installs_resolved().await;
        assert_eq!(prov.hosted_count(), 1, "accepted: loaded for real once its install resolved");
        let mut real_seen = false;
        for _ in 0..40 {
            if !agent.capabilities().resolve(&CapFilter::new("text", "echo")).is_empty() {
                real_seen = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert!(real_seen, "after acceptance the entry takes demand under its own name");
        let reply = agent.service()
            .rpc_call(agent.node_id().clone(), crate::runtime::cap_invoke_kind("text", "echo"),
                b"for real".to_vec(), Duration::from_secs(5))
            .await.expect("serves");
        assert_eq!(reply.as_ref(), b"for real");

        agent.shutdown().await;
    }

    /// D20 says the shadow lane takes no demand; an MCP tool is demand. A `tool/*` proposal in the
    /// shadow lane must not register as an MCP tool (`tools/{name}.shadow/{node}` in KV, hence
    /// `tools/list`) until a listed reviewer accepts it. Seen failing first: the shadow registered
    /// `tools/echo.shadow/{node}` on its first round.
    #[cfg(feature = "gateway")]
    #[tokio::test]
    async fn a_shadow_lane_tool_proposal_is_not_registered_as_an_mcp_tool_until_accepted() {
        use crate::catalog::InstallableEntry;

        let agent = live_agent().await;
        let host = Arc::new(WasmHost::new().expect("engine"));
        let author = PairKey::for_demo(41);
        let reviewer = PairKey::for_demo(42);

        let mut source = InMemorySource::new();
        let id = source.insert(ECHO_COMPONENT.to_vec());
        let proposed = InstallableEntry::new(Capability::new("tool", "echo"), id).as_proposed().signed_for_test(&author);
        let mut catalog = InstallableCatalog::new();
        catalog.add(proposed.clone());

        let mut prov = Provisioner::new(Arc::clone(&agent), host, catalog, Arc::new(source), 1.0).expect("provisioner");
        trust_bound(&mut prov, vec![author.id()]);
        prov.require_reviewers(vec![reviewer.id()]).expect("before the first round");

        let _req = agent.capabilities().declare_requirement(CapFilter::new("tool", "echo"), Duration::from_secs(30));
        for _ in 0..40 {
            if !agent.capabilities().demand(&CapFilter::new("tool", "echo")).demanding_nodes.is_empty() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }

        assert_eq!(prov.provision_round(), 1, "the proposal loads into the shadow lane");
        wait_live(&prov, 1).await;
        assert_eq!(prov.shadow_count(), 1);
        // The shadow is resolvable by name (for comparison)...
        let mut shadow_seen = false;
        for _ in 0..40 {
            if !agent.capabilities().resolve(&CapFilter::new("tool", "echo.shadow")).is_empty() {
                shadow_seen = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert!(shadow_seen);
        // ...but it is no MCP tool: neither its shadow name nor the real one is in `tools/`.
        let shadow_key = format!("tools/echo.shadow/{}", agent.node_id());
        let real_key = format!("tools/echo/{}", agent.node_id());
        assert!(agent.kv().get(&shadow_key).is_none(), "a shadow registered itself as MCP tool {shadow_key}");
        assert!(agent.kv().get(&real_key).is_none(), "a shadow registered itself as MCP tool {real_key}");

        // The listed reviewer's acceptance promotes it, and only then is it an MCP tool.
        let mut cat = InstallableCatalog::new();
        cat.add(proposed.clone().accepted_by(&reviewer, Audience::any_fleet()).unwrap());
        prov.refresh_catalog(cat);
        let mut registered = false;
        for _ in 0..80 {
            prov.provision_round();
            if prov.shadow_count() == 0 && prov.hosted_count() == 1 && agent.kv().get(&real_key).is_some() {
                registered = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert!(registered, "accepted: loaded for real and registered as MCP tool {real_key}");
        assert!(agent.kv().get(&shadow_key).is_none(), "the shadow name never becomes a tool");

        agent.shutdown().await;
    }

    /// X2 (the tool-growth demo's tool-host, as a stem): an installed `tool/{name}` component is
    /// bridged as MCP tool `{name}` — `tools/{name}/{node}` appears in KV and a `tools/call` over
    /// `mcp.invoke` reaches the component. Seen failing first: with no bridge the KV key never
    /// appeared.
    #[cfg(feature = "gateway")]
    #[tokio::test]
    async fn an_installed_tool_component_is_bridged_as_an_mcp_tool() {
        use crate::catalog::InstallableEntry;
        let agent = live_agent().await;
        let host = Arc::new(WasmHost::new().expect("engine"));
        let mut source = InMemorySource::new();
        let id = source.insert(ECHO_COMPONENT.to_vec());
        let mut catalog = InstallableCatalog::new();
        catalog.add(InstallableEntry::new(Capability::new("tool", "echo"), id));
        let mut prov = Provisioner::new(Arc::clone(&agent), host, catalog, Arc::new(source), 1.0).expect("provisioner");
        prov.supervise(CapFilter::new("tool", "echo"), 1);
        assert_eq!(prov.provision_round(), 1);
        wait_live(&prov, 1).await;

        let key = format!("tools/echo/{}", agent.node_id());
        let mut registered = false;
        for _ in 0..40 {
            if agent.kv().get(&key).is_some() {
                registered = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert!(registered, "the bridge registered {key}");

        let call = serde_json::json!({
            "jsonrpc": "2.0", "id": 1, "method": "tools/call",
            "params": {"name": "echo", "arguments": {"kg": 5000.0}},
        });
        let reply = agent.service()
            .rpc_call(agent.node_id().clone(), mycelium::signal_kind::MCP_INVOKE, call.to_string().into_bytes(), Duration::from_secs(10))
            .await.expect("mcp.invoke answers");
        let resp: serde_json::Value = serde_json::from_slice(&reply).expect("a JSON-RPC reply");
        let text = resp["result"]["content"][0]["text"].as_str().unwrap_or("");
        assert!(text.contains("5000"), "the echo component's output came back through the MCP door: {resp}");

        // Shed it (after the advertisement is observable, as the lifecycle test does) and the
        // tool goes with the install.
        let mut observable = false;
        for _ in 0..40 {
            if !agent.capabilities().demand(&CapFilter::new("tool", "echo")).providers.is_empty() {
                observable = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert!(observable);
        prov.policies.clear();
        prov.supervise_band(CapFilter::new("tool", "echo"), 0, 0);
        prov.provision_round();
        assert_eq!(prov.hosted_count(), 0);
        agent.shutdown().await;
    }

    /// A probe reporting fixed numbers — resource-eligibility tests must not depend on the
    /// machine they run on.
    struct FixedProbe {
        mem:  u64,
        disk: u64,
    }
    impl ResourceProbe for FixedProbe {
        fn available_memory_bytes(&self) -> Option<u64> {
            Some(self.mem)
        }
        fn available_disk_bytes(&self, _at: &std::path::Path) -> Option<u64> {
            Some(self.disk)
        }
    }

    /// A Blob runtime whose installs block on a semaphore — lets a test hold an install
    /// in-flight while asserting what a concurrent eligibility check sees.
    struct GatedRuntime {
        gate: Arc<tokio::sync::Semaphore>,
    }
    struct NoopInstalled;
    impl Installed for NoopInstalled {
        fn probe(&self) -> bool {
            true
        }
        fn uninstall(self: Box<Self>) {}
    }
    #[async_trait::async_trait]
    impl ArtifactRuntime for GatedRuntime {
        fn kind(&self) -> ArtifactKind {
            ArtifactKind::Blob
        }
        async fn install(
            &self,
            _entry: InstallableEntry,
            _source: Arc<dyn ArtifactSource + Send + Sync>,
            _ctx: RuntimeCtx,
            _progress: ProgressFn,
        ) -> Result<Box<dyn Installed>, crate::runtime::InstallError> {
            let permit = self
                .gate
                .acquire()
                .await
                .map_err(|e| crate::runtime::InstallError::Host(e.to_string()))?;
            permit.forget();
            Ok(Box::new(NoopInstalled))
        }
    }

    #[tokio::test]
    async fn resource_requirements_gate_election_and_count_inflight_reservations() {
        // §4.4: a node must not elect for an artifact it cannot fit — and "fit" must account
        // for installs already in flight (two 6 GB models must not both pass a 10 GB check).
        let agent = live_agent().await;
        let host = Arc::new(WasmHost::new().expect("engine"));

        let mut source = InMemorySource::new();
        let a = source.insert(b"model-a".to_vec());
        let b = source.insert(b"model-b".to_vec());
        let c = source.insert(b"model-c".to_vec());

        let mut catalog = InstallableCatalog::new();
        catalog.add(InstallableEntry::new(Capability::new("llm", "model-a"), a)
            .with_kind(ArtifactKind::Blob).with_requirements(0, 6_000));
        catalog.add(InstallableEntry::new(Capability::new("llm", "model-b"), b)
            .with_kind(ArtifactKind::Blob).with_requirements(0, 6_000));
        catalog.add(InstallableEntry::new(Capability::new("llm", "model-c"), c)
            .with_kind(ArtifactKind::Blob).with_requirements(0, 12_000)); // never fits alone

        let mut prov =
            Provisioner::new(Arc::clone(&agent), host, catalog, Arc::new(source), 1.0).expect("provisioner");
        let gate = Arc::new(tokio::sync::Semaphore::new(0));
        prov.register_runtime(Arc::new(GatedRuntime { gate: Arc::clone(&gate) }));
        prov.set_resource_policy(Arc::new(FixedProbe { mem: 10_000, disk: 10_000 }), 1.0);
        prov.supervise(CapFilter::new("llm", "model-a"), 1);
        prov.supervise(CapFilter::new("llm", "model-b"), 1);
        prov.supervise(CapFilter::new("llm", "model-c"), 1);

        // Round 1: model-a starts (reserves 6_000); model-b would joint-exceed (6k + 6k > 10k)
        // and is skipped; model-c exceeds alone (12k > 10k) and is skipped.
        assert_eq!(prov.provision_round(), 1, "only the first model fits");
        assert_eq!(prov.installing_count(), 1);
        assert_eq!(prov.ineligible_skips(), 2, "joint-exceed + exceeds-alone each ticked");

        // While model-a is still installing, nothing changes on a re-round.
        assert_eq!(prov.provision_round(), 0, "reservation still holds the headroom");
        assert!(prov.ineligible_skips() >= 3, "model-b (and c) keep ticking while blocked");

        // Let model-a finish: its reservation clears (real consumption is the probe's business,
        // and this probe is fixed) → model-b now fits; model-c still never does.
        gate.add_permits(1);
        wait_live(&prov, 1).await;
        assert_eq!(prov.provision_round(), 1, "freed headroom admits the second model");
        gate.add_permits(1);
        wait_live(&prov, 2).await;
        assert_eq!(prov.provision_round(), 0, "model-c can never fit on this node");

        agent.shutdown().await;
    }

    #[tokio::test]
    async fn blob_kind_installs_via_a_registered_runtime() {
        // The kind-dispatch acceptance path: a Blob entry, a registered BlobRuntime, and the
        // same demand/presence machinery — the artifact ends up *placed* (not instantiated)
        // and its capability advertised.
        use crate::artifact::FsLibrarySource;
        use crate::runtime::BlobRuntime;

        let agent = live_agent().await;
        let host = Arc::new(WasmHost::new().expect("engine"));

        static SEQ: AtomicU64 = AtomicU64::new(0);
        let base = std::env::temp_dir().join(format!(
            "mycelium-prov-blob-{}-{}",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed),
        ));
        let lib_dir = base.join("library");
        let place_dir = base.join("models");

        let lib = Arc::new(FsLibrarySource::open(&lib_dir).unwrap());
        let payload: Vec<u8> = (0..100u8).collect();
        let id = lib.store(&payload).unwrap();

        let mut catalog = InstallableCatalog::new();
        catalog.add(
            InstallableEntry::new(Capability::new("llm", "weights"), id)
                .with_kind(ArtifactKind::Blob)
                .with_cost(payload.len() as u64, 1),
        );

        let mut prov =
            Provisioner::new(Arc::clone(&agent), host, catalog, lib as Arc<_>, 1.0).expect("provisioner");
        prov.register_runtime(Arc::new(BlobRuntime::new(&place_dir).with_chunk_bytes(16)));
        prov.supervise(CapFilter::new("llm", "weights"), 1);

        assert_eq!(prov.provision_round(), 1, "blob install starts");
        wait_live(&prov, 1).await;

        // Placed (streamed from the ranged library source), content-correct.
        assert_eq!(std::fs::read(place_dir.join(id.to_hex())).unwrap(), payload);

        // And advertised like any provisioned capability.
        let mut saw_provider = false;
        for _ in 0..40 {
            if !agent.capabilities().demand(&CapFilter::new("llm", "weights")).providers.is_empty() {
                saw_provider = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert!(saw_provider, "placed blob's capability is advertised");

        agent.shutdown().await;
        std::fs::remove_dir_all(&base).ok();
    }

    /// An `Installed` that records its own teardown.
    struct TrackingInstalled {
        uninstalled: Arc<std::sync::atomic::AtomicBool>,
    }
    impl Installed for TrackingInstalled {
        fn probe(&self) -> bool {
            true
        }
        fn uninstall(self: Box<Self>) {
            self.uninstalled.store(true, Ordering::SeqCst);
        }
    }

    /// A Blob-kind runtime for exercising the provisioner's concurrency paths: optionally
    /// blocks on a semaphore mid-install, optionally fails the first N installs, and returns
    /// a teardown-tracking handle.
    struct TrackingRuntime {
        gate:           Option<Arc<tokio::sync::Semaphore>>,
        fail_remaining: Arc<AtomicU64>,
        uninstalled:    Arc<std::sync::atomic::AtomicBool>,
    }
    #[async_trait::async_trait]
    impl ArtifactRuntime for TrackingRuntime {
        fn kind(&self) -> ArtifactKind {
            ArtifactKind::Blob
        }
        async fn install(
            &self,
            _entry: InstallableEntry,
            _source: Arc<dyn ArtifactSource + Send + Sync>,
            _ctx: RuntimeCtx,
            _progress: ProgressFn,
        ) -> Result<Box<dyn Installed>, crate::runtime::InstallError> {
            if let Some(gate) = &self.gate {
                let permit = gate
                    .acquire()
                    .await
                    .map_err(|e| crate::runtime::InstallError::Host(e.to_string()))?;
                permit.forget();
            }
            if self
                .fail_remaining
                .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |n| n.checked_sub(1))
                .is_ok()
            {
                return Err(crate::runtime::InstallError::Fetch("transient install failure".into()));
            }
            Ok(Box::new(TrackingInstalled { uninstalled: Arc::clone(&self.uninstalled) }))
        }
    }

    #[tokio::test]
    async fn wasm_component_full_lifecycle_install_invoke_shed_reinstall() {
        // The WasmComponent kind through its whole life via the provisioner: supervision
        // installs → the capability serves real invocations → the shed band withdraws it →
        // re-supervising reinstalls the SAME artifact and it serves again (restart ≡
        // provisioning as a test, not just a demo).
        let agent = live_agent().await;
        let host = Arc::new(WasmHost::new().expect("engine"));

        let mut source = InMemorySource::new();
        let id = source.insert(ECHO_COMPONENT.to_vec());
        let mut catalog = InstallableCatalog::new();
        catalog.add(InstallableEntry::new(Capability::new("text", "echo"), id));

        let mut prov =
            Provisioner::new(Arc::clone(&agent), host, catalog, Arc::new(source), 1.0).expect("provisioner");

        // Act 1 — install + serve.
        prov.supervise(CapFilter::new("text", "echo"), 1);
        assert_eq!(prov.provision_round(), 1);
        wait_live(&prov, 1).await;
        let reply = agent.service()
            .rpc_call(agent.node_id().clone(), crate::runtime::cap_invoke_kind("text", "echo"),
                b"first life".to_vec(), Duration::from_secs(5))
            .await.expect("serves");
        assert_eq!(reply.as_ref(), b"first life");

        // Act 2 — shed (cooperative self-removal).
        let mut observable = false;
        for _ in 0..40 {
            if !agent.capabilities().demand(&CapFilter::new("text", "echo")).providers.is_empty() {
                observable = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert!(observable);
        prov.policies.clear();
        prov.supervise_band(CapFilter::new("text", "echo"), 0, 0);
        prov.provision_round();
        assert_eq!(prov.hosted_count(), 0, "shed withdrew the component");

        // Act 3 — reinstall: the same demand machinery brings the same artifact back.
        prov.policies.clear();
        prov.supervise(CapFilter::new("text", "echo"), 1);
        let mut restarted = 0;
        for _ in 0..40 {
            restarted += prov.provision_round();
            if prov.hosted_count() == 1 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert!(restarted >= 1, "re-supervision reinstalls");
        wait_live(&prov, 1).await;
        let reply = agent.service()
            .rpc_call(agent.node_id().clone(), crate::runtime::cap_invoke_kind("text", "echo"),
                b"second life".to_vec(), Duration::from_secs(5))
            .await.expect("serves after reinstall");
        assert_eq!(reply.as_ref(), b"second life");

        agent.shutdown().await;
    }

    #[tokio::test]
    async fn blob_full_lifecycle_install_probe_selfheal_and_shed() {
        // The Blob kind through its whole life: supervision installs (streamed from the
        // library, placed on disk, advertised) → the placed file is destroyed out-of-band →
        // the probe pass catches it and the SAME round reinstalls (probe-gated self-heal) →
        // the shed band withdraws it and the placed file is actually deleted.
        use crate::artifact::FsLibrarySource;
        use crate::runtime::BlobRuntime;

        let agent = live_agent().await;
        let host = Arc::new(WasmHost::new().expect("engine"));

        static SEQ: AtomicU64 = AtomicU64::new(0);
        let base = std::env::temp_dir().join(format!(
            "mycelium-blob-lifecycle-{}-{}",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed),
        ));
        let (lib_dir, place_dir) = (base.join("library"), base.join("models"));

        let lib = Arc::new(FsLibrarySource::open(&lib_dir).unwrap());
        let payload: Vec<u8> = (0..200u8).cycle().take(500).collect();
        let id = lib.store(&payload).unwrap();
        let placed = place_dir.join(id.to_hex());

        let mut catalog = InstallableCatalog::new();
        catalog.add(
            InstallableEntry::new(Capability::new("llm", "weights"), id)
                .with_kind(ArtifactKind::Blob)
                .with_cost(payload.len() as u64, 1),
        );

        let mut prov =
            Provisioner::new(Arc::clone(&agent), host, catalog, lib as Arc<_>, 1.0).expect("provisioner");
        prov.register_runtime(Arc::new(BlobRuntime::new(&place_dir).with_chunk_bytes(64)));

        // Act 1 — install: streamed, placed, advertised.
        prov.supervise(CapFilter::new("llm", "weights"), 1);
        assert_eq!(prov.provision_round(), 1);
        wait_live(&prov, 1).await;
        assert_eq!(std::fs::read(&placed).unwrap(), payload);
        let mut observable = false;
        for _ in 0..40 {
            if !agent.capabilities().demand(&CapFilter::new("llm", "weights")).providers.is_empty() {
                observable = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert!(observable, "placed blob advertises");

        // Act 2 — sabotage: the placed file vanishes. The default probe (file exists) fails,
        // the probe pass withdraws, and supervision reinstalls from the library once the
        // retracted ad clears the local view (content-addressed placement makes the re-pull
        // honest: dest is gone). Structural poll over rounds — the tombstone lands async.
        std::fs::remove_file(&placed).unwrap();
        let mut restarted = 0;
        for _ in 0..80 {
            restarted += prov.provision_round();
            if restarted >= 1 && prov.hosted_count() == 1 && prov.installing_count() == 0
                && placed.exists()
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert!(restarted >= 1, "probe failure leads to a reinstall");
        wait_live(&prov, 1).await;
        assert_eq!(std::fs::read(&placed).unwrap(), payload, "self-healed: file re-placed");

        // Act 3 — shed: cooperative self-removal deletes the placed bytes. A band counts the providers this node sees, so the
        // reinstall's advertisement is waited for, as in act 1.
        let mut observable = false;
        for _ in 0..400 {
            observable = !agent.capabilities().demand(&CapFilter::new("llm", "weights")).providers.is_empty();
            if observable {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert!(observable, "the reinstalled blob advertises");
        prov.policies.clear();
        prov.supervise_band(CapFilter::new("llm", "weights"), 0, 0);
        prov.provision_round();
        assert_eq!(prov.hosted_count(), 0, "over-max blob is withdrawn");
        assert!(!placed.exists(), "uninstall deleted the placed blob");

        agent.shutdown().await;
        std::fs::remove_dir_all(&base).ok();
    }

    #[tokio::test]
    async fn failed_install_drops_the_reservation_and_a_later_round_retries() {
        // The Err path of start_install: a transient install failure must remove the
        // Installing reservation (not leave a zombie that blocks forever), and the next
        // round retries the same artifact to success — restart ≡ provisioning.
        let agent = live_agent().await;
        let host = Arc::new(WasmHost::new().expect("engine"));

        let mut source = InMemorySource::new();
        let id = source.insert(b"flaky model".to_vec());
        let mut catalog = InstallableCatalog::new();
        catalog.add(InstallableEntry::new(Capability::new("llm", "flaky"), id)
            .with_kind(ArtifactKind::Blob));

        let mut prov =
            Provisioner::new(Arc::clone(&agent), host, catalog, Arc::new(source), 1.0).expect("provisioner");
        let uninstalled = Arc::new(std::sync::atomic::AtomicBool::new(false));
        prov.register_runtime(Arc::new(TrackingRuntime {
            gate:           None,
            fail_remaining: Arc::new(AtomicU64::new(1)), // first install fails
            uninstalled:    Arc::clone(&uninstalled),
        }));
        prov.supervise(CapFilter::new("llm", "flaky"), 1);

        assert_eq!(prov.provision_round(), 1, "first attempt starts");
        // The failure clears the reservation…
        let mut cleared = false;
        for _ in 0..200 {
            if prov.installing_count() == 0 && prov.hosted_count() == 0 {
                cleared = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert!(cleared, "failed install drops the Installing reservation");

        // …so the next round retries, and this one sticks.
        assert_eq!(prov.provision_round(), 1, "retry starts");
        wait_live(&prov, 1).await;

        agent.shutdown().await;
    }

    #[tokio::test]
    async fn withdraw_during_install_tears_down_the_stale_result() {
        // The token-check path: an install withdrawn while in flight must, on completion,
        // find its reservation gone and tear its fresh result down (advertisement dropped,
        // Installed::uninstall called) — never resurrect itself into the map.
        let agent = live_agent().await;
        let host = Arc::new(WasmHost::new().expect("engine"));

        let mut source = InMemorySource::new();
        let id = source.insert(b"withdrawn mid-flight".to_vec());
        let artifact = id;
        let mut catalog = InstallableCatalog::new();
        catalog.add(InstallableEntry::new(Capability::new("llm", "midflight"), id)
            .with_kind(ArtifactKind::Blob));

        let mut prov =
            Provisioner::new(Arc::clone(&agent), host, catalog, Arc::new(source), 1.0).expect("provisioner");
        let gate = Arc::new(tokio::sync::Semaphore::new(0));
        let uninstalled = Arc::new(std::sync::atomic::AtomicBool::new(false));
        prov.register_runtime(Arc::new(TrackingRuntime {
            gate:           Some(Arc::clone(&gate)),
            fail_remaining: Arc::new(AtomicU64::new(0)),
            uninstalled:    Arc::clone(&uninstalled),
        }));
        prov.supervise(CapFilter::new("llm", "midflight"), 1);

        assert_eq!(prov.provision_round(), 1);
        assert_eq!(prov.installing_count(), 1, "install is in flight, blocked on the gate");

        // Withdraw while installing (in the fleet this happens when another provider makes
        // the band's live count exceed max while ours is still pulling).
        assert!(prov.withdraw(&artifact), "reservation withdrawn mid-install");
        assert_eq!(prov.installing_count(), 0);

        // Let the install finish: the completion's token check must tear it down.
        gate.add_permits(1);
        let mut torn_down = false;
        for _ in 0..200 {
            if uninstalled.load(std::sync::atomic::Ordering::SeqCst) {
                torn_down = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert!(torn_down, "the stale install was explicitly uninstalled");
        assert_eq!(prov.hosted_count(), 0, "it never resurrected into the hosted map");
        assert_eq!(prov.installing_count(), 0);

        agent.shutdown().await;
    }

    /// One call of `text/echo` on this node, bounded by `timeout`.
    async fn call_echo(agent: &GossipAgent, payload: &[u8], timeout: Duration) -> Result<bytes::Bytes, mycelium::RpcError> {
        agent
            .service()
            .rpc_call(agent.node_id().clone(), crate::runtime::cap_invoke_kind("text", "echo"), payload.to_vec(), timeout)
            .await
    }

    /// A provisioner hosting the echo component as `text/echo`, live.
    async fn hosting_echo(agent: &Arc<GossipAgent>) -> Provisioner {
        let host = Arc::new(WasmHost::new().expect("engine"));
        let mut source = InMemorySource::new();
        let id = source.insert(ECHO_COMPONENT.to_vec());
        let mut catalog = InstallableCatalog::new();
        catalog.add(InstallableEntry::new(Capability::new("text", "echo"), id));
        let mut prov = Provisioner::new(Arc::clone(agent), host, catalog, Arc::new(source), 1.0).expect("provisioner");
        prov.supervise(CapFilter::new("text", "echo"), 1);
        assert_eq!(prov.provision_round(), 1);
        wait_live(&prov, 1).await;
        assert_eq!(call_echo(agent, b"before", Duration::from_secs(5)).await.expect("serves").as_ref(), b"before");
        prov
    }

    /// ER5 (R14-01): a provisioner dropped — not shut down, nothing awaited — stops the serve loops of
    /// what it installed; after it, no receiver answers the capability's kind. A [`shutdown`](Provisioner::shutdown)
    /// does the same, and a round after it starts nothing. Seen failing first (the drop case): the dropped
    /// install's serve loop detached and still answered `after`.
    #[tokio::test]
    async fn a_dropped_provisioner_stops_its_serve_loops() {
        let agent = live_agent().await;
        let prov = hosting_echo(&agent).await;
        drop(prov);
        let after = call_echo(&agent, b"after", Duration::from_secs(2)).await;
        assert!(after.is_err(), "a dropped provisioner's install still serves: {after:?}");

        let mut prov = hosting_echo(&agent).await;
        prov.shutdown();
        let after = call_echo(&agent, b"after shutdown", Duration::from_secs(2)).await;
        assert!(after.is_err(), "a shut-down provisioner's install still serves: {after:?}");
        assert_eq!((prov.hosted_count(), prov.provision_round(), prov.installing_count()), (0, 0, 0),
            "a round after the shutdown starts nothing");
        agent.shutdown().await;
    }

    /// The WASM runtime behind a gate: an install waits for a permit, then runs as usual.
    struct GatedWasm {
        inner: crate::runtime::WasmComponentRuntime,
        gate:  Arc<tokio::sync::Semaphore>,
    }
    #[async_trait::async_trait]
    impl ArtifactRuntime for GatedWasm {
        fn kind(&self) -> ArtifactKind {
            ArtifactKind::WasmComponent
        }
        async fn install(
            &self,
            entry: InstallableEntry,
            source: Arc<dyn ArtifactSource + Send + Sync>,
            ctx: RuntimeCtx,
            progress: ProgressFn,
        ) -> Result<Box<dyn Installed>, crate::runtime::InstallError> {
            self.gate.acquire().await.map_err(|e| crate::runtime::InstallError::Host(e.to_string()))?.forget();
            self.inner.install(entry, source, ctx, progress).await
        }
    }

    /// ER5 (R14-01, item 4): an install still in flight when its provisioner goes away finishes against a
    /// closed map — it is not advertised, it is not served, and its record says it was superseded. Seen
    /// failing first: the late install recorded `completed`, advertised, and its detached serve loop answered.
    #[tokio::test(flavor = "multi_thread", worker_threads = 3)]
    async fn an_install_that_finishes_after_shutdown_is_not_advertised_or_served() {
        use mycelium::decision::DecisionSink;
        let agent = live_agent().await;
        let host = Arc::new(WasmHost::new().expect("engine"));
        let mut source = InMemorySource::new();
        let id = source.insert(ECHO_COMPONENT.to_vec());
        let mut catalog = InstallableCatalog::new();
        catalog.add(InstallableEntry::new(Capability::new("text", "echo"), id));
        let mut prov = Provisioner::new(Arc::clone(&agent), Arc::clone(&host), catalog, Arc::new(source), 1.0).expect("provisioner");
        let gate = Arc::new(tokio::sync::Semaphore::new(0));
        prov.register_runtime(Arc::new(GatedWasm { inner: crate::runtime::WasmComponentRuntime::new(host), gate: Arc::clone(&gate) }));
        let sink = Arc::new(DecisionSink::default());
        prov.with_decision_trace(Arc::clone(&sink));
        prov.supervise(CapFilter::new("text", "echo"), 1);
        assert_eq!(prov.provision_round(), 1);
        assert_eq!(prov.installing_count(), 1, "the install waits at the gate");

        drop(prov);
        gate.add_permits(1);
        let install = || sink.snapshot().into_iter().find(|r| r.rule == "prov.install").map(|r| r.reason);
        for _ in 0..200 {
            if install().is_some() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert_eq!(install().as_deref(), Some("superseded"), "the late install is not made live");
        let served = call_echo(&agent, b"late", Duration::from_secs(2)).await;
        assert!(served.is_err(), "the late install serves: {served:?}");
        assert!(agent.kv().get(&format!("cap/{}/text/echo", agent.node_id())).is_none(), "the late install is advertised");
        agent.shutdown().await;
    }

    // ── ER4 (R12-01): one capability, one running build ──────────────────────────────────────

    /// The echo component as a different build: the same code with a trailing custom section, so its content
    /// address differs and it serves `text/echo` as the original does.
    fn echo_build(tag: u8) -> Vec<u8> {
        let mut bytes = ECHO_COMPONENT.to_vec();
        // Custom section (id 0): size 5 = name length (1) + "er4" (3) + the tag (1).
        bytes.extend_from_slice(&[0x00, 5, 3, b'e', b'r', b'4', tag]);
        bytes
    }

    /// A provisioner over `catalog` whose Blob installs wait on `gate` — an install stays in flight until a
    /// permit is added.
    fn gated_blob_prov(agent: &Arc<GossipAgent>, catalog: InstallableCatalog, source: InMemorySource, gate: &Arc<tokio::sync::Semaphore>) -> Provisioner {
        let host = Arc::new(WasmHost::new().expect("engine"));
        let mut prov = Provisioner::new(Arc::clone(agent), host, catalog, Arc::new(source), 1.0).expect("provisioner");
        prov.register_runtime(Arc::new(GatedRuntime { gate: Arc::clone(gate) }));
        prov
    }

    fn blob_line(ns: &str, name: &str, artifact: ArtifactId) -> InstallableEntry {
        InstallableEntry::new(Capability::new(ns, name), artifact).with_kind(ArtifactKind::Blob)
    }

    /// Reserved or live, whichever.
    fn builds(prov: &Provisioner) -> usize {
        prov.hosted_count() + prov.installing_count()
    }

    /// R12-01: two catalogue lines for one name (two builds), demand unmet while the first installs, two rounds
    /// back to back — the reviewer's sequence. The second round starts nothing, one build goes live, and one call
    /// runs on one build. Seen failing first on `e3b984bf`: `(1, 2, 2)` — the second round started the sibling
    /// (`started_caps` lasted one round), both went live, and one call executed on both.
    #[tokio::test(flavor = "multi_thread", worker_threads = 3)]
    async fn a_sibling_build_does_not_start_on_the_next_round_while_the_first_installs() {
        let agent = live_agent().await;
        let host = Arc::new(WasmHost::new().expect("engine"));
        let mut source = InMemorySource::new();
        let a = source.insert(echo_build(1));
        let b = source.insert(echo_build(2));
        assert_ne!(a, b);
        let mut catalog = InstallableCatalog::new();
        catalog.add(InstallableEntry::new(Capability::new("text", "echo"), a));
        catalog.add(InstallableEntry::new(Capability::new("text", "echo"), b));
        let mut prov = Provisioner::new(Arc::clone(&agent), Arc::clone(&host), catalog, Arc::new(source), 1.0).expect("provisioner");
        let gate = Arc::new(tokio::sync::Semaphore::new(0));
        let inner = crate::runtime::WasmComponentRuntime::new(host).with_invocation_log(Arc::clone(&prov.invocations));
        prov.register_runtime(Arc::new(GatedWasm { inner, gate: Arc::clone(&gate) }));
        let _req = declare_and_await_demand(&agent, "text", "echo").await;

        assert_eq!(prov.provision_round(), 1, "round 1 starts the first build");
        let second = prov.provision_round();
        gate.add_permits(2);
        for _ in 0..200 {
            if prov.installing_count() == 0 && prov.hosted_count() > 0 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert_eq!(call_echo(&agent, b"once", Duration::from_secs(5)).await.expect("served").as_ref(), b"once");
        // A second build answers the same call a moment later; give it the chance to.
        for _ in 0..40 {
            if prov.invocations().len() > 1 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert_eq!((second, prov.hosted_count(), prov.invocations().len()), (0, 1, 1),
            "(started by round 2, builds live, executions of one call)");
        agent.shutdown().await;
    }

    /// ER4: an install the presence pass started holds its name against the demand pass next round. Seen failing
    /// first on `e3b984bf`: round 2's demand pass started the sibling — two builds.
    #[tokio::test]
    async fn a_presence_started_install_blocks_a_demand_sibling_next_round() {
        let agent = live_agent().await;
        let mut source = InMemorySource::new();
        let a = source.insert(b"weights, build a".to_vec());
        let b = source.insert(b"weights, build b".to_vec());
        let mut catalog = InstallableCatalog::new();
        catalog.add(blob_line("llm", "weights", a).with_cost(100, 1));
        catalog.add(blob_line("llm", "weights", b).with_cost(1, 1)); // the floor's cheapest
        let gate = Arc::new(tokio::sync::Semaphore::new(0));
        let mut prov = gated_blob_prov(&agent, catalog, source, &gate);
        prov.supervise(CapFilter::new("llm", "weights"), 1);

        assert_eq!(prov.provision_round(), 1, "no demand yet: the floor starts the cheapest build");
        let _req = declare_and_await_demand(&agent, "llm", "weights").await;
        let second = prov.provision_round();
        assert_eq!((second, builds(&prov)), (0, 1), "the demand pass started a sibling build");
        agent.shutdown().await;
    }

    /// ER4, the reverse: an install the demand pass started holds its name against the presence pass — here the
    /// floor's only candidate is a line the catalogue now has in place of the first (an upgrade's two lines).
    /// Seen failing first on `e3b984bf`: the floor started the sibling — two builds.
    #[tokio::test]
    async fn a_demand_started_install_blocks_a_presence_sibling() {
        let agent = live_agent().await;
        let mut source = InMemorySource::new();
        let a = source.insert(b"weights, build a".to_vec());
        let b = source.insert(b"weights, build b".to_vec());
        let mut catalog = InstallableCatalog::new();
        catalog.add(blob_line("llm", "weights", a));
        let gate = Arc::new(tokio::sync::Semaphore::new(0));
        let mut prov = gated_blob_prov(&agent, catalog, source, &gate);

        let req = declare_and_await_demand(&agent, "llm", "weights").await;
        assert_eq!(prov.provision_round(), 1, "demand starts the first build");
        drop(req);
        for _ in 0..200 {
            if agent.capabilities().demand(&CapFilter::new("llm", "weights")).demanding_nodes.is_empty() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        let mut next = InstallableCatalog::new();
        next.add(blob_line("llm", "weights", b));
        prov.refresh_catalog(next);
        prov.supervise(CapFilter::new("llm", "weights"), 1);
        let second = prov.provision_round();
        assert_eq!((second, builds(&prov)), (0, 1), "the floor started a sibling build");
        agent.shutdown().await;
    }

    /// ER4, the shadow lane: two proposals for one name load one `{name}.shadow`. Seen failing first on
    /// `e3b984bf`: one round loaded both (the shadow lane deduplicated by artifact only).
    #[tokio::test]
    async fn two_proposals_for_one_name_load_one_shadow() {
        let agent = live_agent().await;
        let mut source = InMemorySource::new();
        let a = source.insert(b"proposal a".to_vec());
        let b = source.insert(b"proposal b".to_vec());
        let mut catalog = InstallableCatalog::new();
        catalog.add(blob_line("llm", "weights", a).as_proposed());
        catalog.add(blob_line("llm", "weights", b).as_proposed());
        let gate = Arc::new(tokio::sync::Semaphore::new(0));
        let mut prov = gated_blob_prov(&agent, catalog, source, &gate);
        let _req = declare_and_await_demand(&agent, "llm", "weights").await;
        let first = prov.provision_round();
        let second = prov.provision_round();
        gate.add_permits(2);
        wait_live(&prov, 1).await;
        assert_eq!((first, second, prov.shadow_count()), (1, 0, 1), "(started by round 1, by round 2, shadows live)");
        agent.shutdown().await;
    }

    /// ER4: a failed install takes its name with it, so a sibling line is tried. Seen failing first on
    /// `e3b984bf` at round 2 — the sibling started while the first was still in flight (there was no guard to
    /// release).
    #[tokio::test]
    async fn a_failed_install_releases_the_name_and_the_sibling_then_starts() {
        let agent = live_agent().await;
        let host = Arc::new(WasmHost::new().expect("engine"));
        let mut source = InMemorySource::new();
        let a = source.insert(b"weights, build a".to_vec());
        let b = source.insert(b"weights, build b".to_vec());
        let mut catalog = InstallableCatalog::new();
        catalog.add(blob_line("llm", "weights", a));
        catalog.add(blob_line("llm", "weights", b));
        let mut prov = Provisioner::new(Arc::clone(&agent), host, catalog, Arc::new(source), 1.0).expect("provisioner");
        let gate = Arc::new(tokio::sync::Semaphore::new(0));
        prov.register_runtime(Arc::new(TrackingRuntime {
            gate:           Some(Arc::clone(&gate)),
            fail_remaining: Arc::new(AtomicU64::new(1)), // the first install fails
            uninstalled:    Arc::new(std::sync::atomic::AtomicBool::new(false)),
        }));
        let _req = declare_and_await_demand(&agent, "llm", "weights").await;
        assert_eq!(prov.provision_round(), 1);
        assert_eq!((prov.provision_round(), builds(&prov)), (0, 1), "the sibling waits while the first installs");
        // The first fails; its reservation leaves the map, and the name with it.
        let mut next = InstallableCatalog::new();
        next.add(blob_line("llm", "weights", b));
        prov.refresh_catalog(next); // only the sibling is left to try
        gate.add_permits(1);
        for _ in 0..200 {
            if builds(&prov) == 0 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert_eq!(builds(&prov), 0, "the failed install dropped its reservation");
        assert_eq!(prov.provision_round(), 1, "the sibling starts once the name is free");
        gate.add_permits(1);
        wait_live(&prov, 1).await;
        assert!(prov.is_hosted(&b), "the sibling is the build live");
        agent.shutdown().await;
    }

    /// ER4: a withdrawn build — a shed or a failed probe; both go through `withdraw` — frees its name, and the
    /// sibling installs. Seen failing first on `e3b984bf` at the second round: the sibling started beside the
    /// first.
    #[tokio::test]
    async fn a_withdrawn_build_releases_the_name() {
        let agent = live_agent().await;
        let mut source = InMemorySource::new();
        let a = source.insert(b"weights, build a".to_vec());
        let b = source.insert(b"weights, build b".to_vec());
        let mut catalog = InstallableCatalog::new();
        catalog.add(blob_line("llm", "weights", a));
        catalog.add(blob_line("llm", "weights", b));
        let gate = Arc::new(tokio::sync::Semaphore::new(1));
        let mut prov = gated_blob_prov(&agent, catalog, source, &gate);
        let _req = declare_and_await_demand(&agent, "llm", "weights").await;
        assert_eq!(prov.provision_round(), 1);
        assert_eq!(prov.provision_round(), 0, "the sibling waits while the first installs");
        wait_live(&prov, 1).await;
        assert!(prov.withdraw(&a), "the live build is withdrawn");
        let mut next = InstallableCatalog::new();
        next.add(blob_line("llm", "weights", b));
        prov.refresh_catalog(next);
        let mut started = 0;
        for _ in 0..80 {
            // The withdrawn build's tombstone clears the local view shortly after; until then demand reads as met.
            started += prov.provision_round();
            if started > 0 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert_eq!((started, builds(&prov)), (1, 1), "the sibling installs through the freed name");
        agent.shutdown().await;
    }

    /// ER4: the round's record says which build holds the name. Seen failing first on `e3b984bf`: no
    /// `capability_already_held` record (the sibling started).
    #[tokio::test]
    async fn the_trace_names_the_holder_when_a_name_is_held() {
        let agent = live_agent().await;
        let mut source = InMemorySource::new();
        let a = source.insert(b"weights, build a".to_vec());
        let b = source.insert(b"weights, build b".to_vec());
        let mut catalog = InstallableCatalog::new();
        catalog.add(blob_line("llm", "weights", a));
        catalog.add(blob_line("llm", "weights", b));
        let gate = Arc::new(tokio::sync::Semaphore::new(0));
        let mut prov = gated_blob_prov(&agent, catalog, source, &gate);
        let sink = Arc::new(mycelium::decision::DecisionSink::default());
        prov.with_decision_trace(Arc::clone(&sink));
        let _req = declare_and_await_demand(&agent, "llm", "weights").await;
        prov.provision_round();
        prov.provision_round();
        let held: Vec<_> = sink.snapshot().into_iter()
            .filter(|r| r.rule == "prov.demand_response" && r.reason == "capability_already_held")
            .collect();
        assert!(!held.is_empty(), "no capability_already_held record: {:?}",
            sink.snapshot().iter().map(|r| (r.rule.clone(), r.reason.clone())).collect::<Vec<_>>());
        assert!(held.iter().all(|r| r.outcome == OutcomeKind::Deferral && r.inputs.iter().any(|i| i.value.contains(&a.to_hex()))),
            "the record names the holder {a}: {held:?}");
        agent.shutdown().await;
    }

    /// ER4's control: two names from two artifacts both install in one round.
    #[tokio::test]
    async fn two_names_from_two_artifacts_both_install() {
        let agent = live_agent().await;
        let mut source = InMemorySource::new();
        let a = source.insert(b"weights a".to_vec());
        let b = source.insert(b"weights b".to_vec());
        let mut catalog = InstallableCatalog::new();
        catalog.add(blob_line("llm", "weights-a", a));
        catalog.add(blob_line("llm", "weights-b", b));
        let gate = Arc::new(tokio::sync::Semaphore::new(2));
        let mut prov = gated_blob_prov(&agent, catalog, source, &gate);
        let _ra = declare_and_await_demand(&agent, "llm", "weights-a").await;
        let _rb = declare_and_await_demand(&agent, "llm", "weights-b").await;
        assert_eq!(prov.provision_round(), 2);
        wait_live(&prov, 2).await;
        agent.shutdown().await;
    }

    /// ER4, with ER5: the reservation's own hold refuses a start once the provisioner is closed — not only
    /// `provision_round`'s early return. Seen failing first on `e3b984bf`: the start after the shutdown
    /// returned `Started` and reserved into the closed map.
    #[tokio::test]
    async fn a_start_after_shutdown_reserves_nothing() {
        let agent = live_agent().await;
        let mut source = InMemorySource::new();
        let a = source.insert(b"weights".to_vec());
        let gate = Arc::new(tokio::sync::Semaphore::new(0));
        let mut prov = gated_blob_prov(&agent, InstallableCatalog::new(), source, &gate);
        prov.shutdown();
        let outcome = prov.try_start_install_as(blob_line("llm", "weights", a), false);
        assert!(outcome != StartOutcome::Started && prov.installing_count() == 0,
            "a start after the shutdown: {outcome:?}, installing {}", prov.installing_count());
        agent.shutdown().await;
    }

    /// D4b (R17-01, named now): the floor's cheapest line names an artifact this node already hosts as another
    /// capability. It cannot be served under this name too (aliasing is later), so the floor tries another
    /// digest for the name. Seen failing first on `e3b984bf`: the floor stopped at `already_hosted` and started
    /// nothing.
    #[tokio::test]
    async fn a_floor_tries_another_digest_when_its_cheapest_is_hosted_as_another_capability() {
        let agent = live_agent().await;
        let mut source = InMemorySource::new();
        let x = source.insert(b"shared bytes".to_vec());
        let y = source.insert(b"weights b".to_vec());
        let mut catalog = InstallableCatalog::new();
        catalog.add(blob_line("llm", "weights-a", x));
        catalog.add(blob_line("llm", "weights-b", x).with_cost(1, 1));
        catalog.add(blob_line("llm", "weights-b", y).with_cost(100, 1));
        let gate = Arc::new(tokio::sync::Semaphore::new(0));
        let mut prov = gated_blob_prov(&agent, catalog, source, &gate);
        prov.supervise(CapFilter::new("llm", "weights-a"), 1);
        assert_eq!(prov.provision_round(), 1, "x installs as weights-a");
        prov.supervise(CapFilter::new("llm", "weights-b"), 1);
        let sink = Arc::new(mycelium::decision::DecisionSink::default());
        prov.with_decision_trace(Arc::clone(&sink));
        assert_eq!(prov.provision_round(), 1, "the floor for weights-b tries y: {:?}",
            sink.snapshot().iter().map(|r| (r.rule.clone(), r.reason.clone())).collect::<Vec<_>>());
        assert!(prov.is_hosted(&y));
        agent.shutdown().await;
    }

    /// ER4 review N1: a floor whose candidate's artifact is hosted here as that candidate's own shadow (a proposal line
    /// and a loadable line for one artifact) is answered `already_hosted`, as the demand pass reads it — not
    /// `artifact_hosted_as`, which is for another capability. Seen failing first on `fbab51d4`: the floor recorded
    /// `artifact_hosted_as`.
    #[tokio::test]
    async fn a_floor_reads_its_candidates_own_shadow_as_already_hosted() {
        let agent = live_agent().await;
        let mut source = InMemorySource::new();
        let x = source.insert(b"one artifact, two lines".to_vec());
        let mut catalog = InstallableCatalog::new();
        catalog.add(blob_line("llm", "weights", x).as_proposed()); // shadows: no reviewers are listed
        catalog.add(blob_line("llm", "weights", x)); // the same artifact, loadable
        let gate = Arc::new(tokio::sync::Semaphore::new(0));
        let mut prov = gated_blob_prov(&agent, catalog, source, &gate);
        prov.supervise(CapFilter::new("llm", "weights"), 1);
        let _req = declare_and_await_demand(&agent, "llm", "weights").await;
        let sink = Arc::new(mycelium::decision::DecisionSink::default());
        prov.with_decision_trace(Arc::clone(&sink));
        assert_eq!(prov.provision_round(), 1, "the proposal shadows x");
        let floor: Vec<String> = sink.snapshot().into_iter().filter(|r| r.rule == "prov.presence_floor").map(|r| r.reason).collect();
        assert_eq!(floor, vec!["already_hosted".to_string()], "the floor reads x, hosted as its own shadow");
        agent.shutdown().await;
    }

    /// D4b: the demand pass names the conflict — an artifact hosted as another capability — in place of a wrong
    /// `already_hosted`, and records the capability it is hosted as. Seen failing first on `e3b984bf`: the
    /// record said `already_hosted`.
    #[tokio::test]
    async fn the_demand_pass_names_an_artifact_hosted_as_another_capability() {
        let agent = live_agent().await;
        let mut source = InMemorySource::new();
        let x = source.insert(b"shared bytes".to_vec());
        let mut catalog = InstallableCatalog::new();
        catalog.add(blob_line("llm", "weights-a", x));
        let gate = Arc::new(tokio::sync::Semaphore::new(0));
        let mut prov = gated_blob_prov(&agent, catalog, source, &gate);
        prov.supervise(CapFilter::new("llm", "weights-a"), 1);
        assert_eq!(prov.provision_round(), 1, "x installs as weights-a");
        let mut next = InstallableCatalog::new();
        next.add(blob_line("llm", "weights-b", x));
        prov.refresh_catalog(next);
        prov.policies.clear();
        let _req = declare_and_await_demand(&agent, "llm", "weights-b").await;
        let sink = Arc::new(mycelium::decision::DecisionSink::default());
        prov.with_decision_trace(Arc::clone(&sink));
        assert_eq!(prov.provision_round(), 0);
        let rec = sink.snapshot().into_iter().find(|r| r.rule == "prov.demand_response").expect("a demand record");
        assert_eq!(rec.reason, "artifact_hosted_as");
        assert!(rec.inputs.iter().any(|i| i.value.contains("llm/weights-a")), "names what it is hosted as: {:?}", rec.inputs);
        agent.shutdown().await;
    }

    /// A ranged source holding one blob whose pull stops at its second range until `open` is set — the
    /// first range has been read (and its progress reported) by then.
    struct GatedRanged {
        id:      ArtifactId,
        bytes:   bytes::Bytes,
        reached: Arc<std::sync::atomic::AtomicBool>,
        open:    Arc<std::sync::atomic::AtomicBool>,
    }
    impl ArtifactSource for GatedRanged {
        fn fetch(&self, id: &ArtifactId) -> Option<bytes::Bytes> {
            (*id == self.id).then(|| self.bytes.clone())
        }
        fn as_ranged(&self) -> Option<&dyn crate::artifact::RangedArtifactSource> {
            Some(self)
        }
    }
    impl crate::artifact::RangedArtifactSource for GatedRanged {
        fn size(&self, id: &ArtifactId) -> Option<u64> {
            (*id == self.id).then_some(self.bytes.len() as u64)
        }
        fn fetch_range(&self, id: &ArtifactId, offset: u64, len: u64) -> Option<bytes::Bytes> {
            if *id != self.id {
                return None;
            }
            if offset > 0 {
                self.reached.store(true, Ordering::SeqCst);
                while !self.open.load(Ordering::SeqCst) {
                    std::thread::sleep(Duration::from_millis(5));
                }
            }
            let end = (offset + len).min(self.bytes.len() as u64);
            Some(self.bytes.slice(offset as usize..end as usize))
        }
    }

    /// ER5 review, finding 1 (and finding 5): a blob still being pulled when its provisioner shuts down stops
    /// advertising `{ns}/loading` at the shutdown, and the rest of the pull — every later 10 % step — advertises
    /// nothing; when the pull finishes the install is retired, not advertised, and keeps the file it placed. Seen
    /// failing first: the loading tier stayed advertised after `shutdown` (the tier was the install task's alone).
    #[tokio::test(flavor = "multi_thread", worker_threads = 3)]
    async fn a_blob_pulling_at_shutdown_stops_its_loading_tier_and_keeps_its_file() {
        use mycelium::decision::DecisionSink;
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let place = std::env::temp_dir().join(format!(
            "mycelium-er5-loading-{}-{}", std::process::id(), SEQ.fetch_add(1, Ordering::Relaxed)));
        let agent = live_agent().await;
        let host = Arc::new(WasmHost::new().expect("engine"));
        let payload: Vec<u8> = (0..160u8).collect();
        let id = ArtifactId::of(&payload);
        let (reached, open) = (Arc::new(std::sync::atomic::AtomicBool::new(false)), Arc::new(std::sync::atomic::AtomicBool::new(false)));
        let source = GatedRanged { id, bytes: payload.clone().into(), reached: Arc::clone(&reached), open: Arc::clone(&open) };
        // Opens the gate however the test ends: a panic before the explicit open below would otherwise leave the
        // pull spinning on its blocking thread, and dropping the runtime would wait for it forever.
        struct OpenOnDrop(Arc<std::sync::atomic::AtomicBool>);
        impl Drop for OpenOnDrop {
            fn drop(&mut self) {
                self.0.store(true, Ordering::SeqCst);
            }
        }
        let _open_on_drop = OpenOnDrop(Arc::clone(&open));
        let mut catalog = InstallableCatalog::new();
        catalog.add(InstallableEntry::new(Capability::new("llm", "weights"), id).with_kind(ArtifactKind::Blob).with_cost(160, 1));
        let mut prov = Provisioner::new(Arc::clone(&agent), host, catalog, Arc::new(source), 1.0).expect("provisioner");
        prov.register_runtime(Arc::new(crate::runtime::BlobRuntime::new(&place).with_chunk_bytes(16)));
        let sink = Arc::new(DecisionSink::default());
        prov.with_decision_trace(Arc::clone(&sink));
        prov.supervise(CapFilter::new("llm", "weights"), 1);
        assert_eq!(prov.provision_round(), 1);

        let loading_key = format!("cap/{}/llm/loading", agent.node_id());
        let loading = || agent.kv().get(&loading_key).is_some();
        let mut pulling = false;
        for _ in 0..200 {
            if reached.load(Ordering::SeqCst) && loading() {
                pulling = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert!(pulling, "the pull is under way and advertises its loading tier");

        prov.shutdown();
        let mut withdrawn = false;
        for _ in 0..120 {
            if !loading() {
                withdrawn = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        // The rest of the pull runs either way (install tasks are not aborted), so open it before asserting.
        open.store(true, Ordering::SeqCst);
        let install = || sink.snapshot().into_iter().find(|r| r.rule == "prov.install").map(|r| r.reason);
        for _ in 0..200 {
            if install().is_some() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        tokio::time::sleep(Duration::from_millis(300)).await; // a re-advertised step, if any, has landed
        let loading_after = loading();
        let advertised = agent.kv().get(&format!("cap/{}/llm/weights", agent.node_id())).is_some();
        let placed = std::fs::read(place.join(id.to_hex())).ok();
        agent.shutdown().await;
        std::fs::remove_dir_all(&place).ok();
        assert!(withdrawn, "the loading tier outlived the shutdown");
        assert!(!loading_after, "the rest of the pull re-advertised the loading tier");
        assert_eq!(install().as_deref(), Some("superseded"), "the late blob install is not made live");
        assert!(!advertised, "the late blob install is advertised");
        assert_eq!(placed.as_deref(), Some(&payload[..]), "the late blob install kept its placed file");
    }

    /// ER4-F2: **a catalogue line named `x.shadow` is refused by name**, and never holds the name a proposal of `x` is
    /// shadowed under. Seen failing first: the `x.shadow` line installed (round 1 started it), and the proposal of `x`
    /// then deferred `capability_already_held` behind it.
    #[tokio::test]
    async fn a_catalogue_line_named_for_the_shadow_lane_is_refused_by_name() {
        let agent = live_agent().await;
        let mut source = InMemorySource::new();
        let squatter = source.insert(b"a line named for the shadow lane".to_vec());
        let proposal = source.insert(b"a proposal of weights".to_vec());
        let mut catalog = InstallableCatalog::new();
        catalog.add(blob_line("llm", "weights.shadow", squatter));
        catalog.add(blob_line("llm", "weights", proposal).as_proposed());
        let gate = Arc::new(tokio::sync::Semaphore::new(0));
        let mut prov = gated_blob_prov(&agent, catalog, source, &gate);
        prov.supervise(CapFilter::new("llm", "weights.shadow"), 1);
        let sink = Arc::new(mycelium::decision::DecisionSink::default());
        prov.with_decision_trace(Arc::clone(&sink));
        let _shadowed = declare_and_await_demand(&agent, "llm", "weights.shadow").await;
        let _wanted = declare_and_await_demand(&agent, "llm", "weights").await;
        assert_eq!(prov.provision_round(), 1, "only the proposal starts");
        assert!(prov.is_hosted(&proposal) && !prov.is_hosted(&squatter), "the line named for the shadow lane installed");
        let refused: Vec<(String, String)> = sink.snapshot().into_iter()
            .filter(|r| r.reason == "reserved_name").map(|r| (r.rule, r.target.unwrap_or_default())).collect();
        assert_eq!(refused, vec![("prov.demand_response".to_string(), "llm/weights.shadow".to_string()),
            ("prov.presence_floor".to_string(), "llm/weights.shadow".to_string())], "refused by name, on both passes");

        // And at load: a gossiped line named for the shadow lane does not enter the catalogue.
        assert!(crate::catalog::publish_installable(&agent.kv(), &blob_line("llm", "weights.shadow", squatter)));
        assert!(crate::catalog::publish_installable(&agent.kv(), &blob_line("llm", "weights", proposal)));
        let loaded = InstallableCatalog::from_kv(&agent.kv());
        let names: Vec<String> = loaded.entries().iter().map(|e| e.provides.name.to_string()).collect();
        assert_eq!(names, vec!["weights".to_string()], "the load kept a line named for the shadow lane");
        agent.shutdown().await;
    }

    /// An install whose runtime panics in its async body — outside any `spawn_blocking`, where a panic is caught and
    /// answered as `InstallError::Host`.
    struct PanickingRuntime;
    #[async_trait::async_trait]
    impl ArtifactRuntime for PanickingRuntime {
        fn kind(&self) -> ArtifactKind {
            ArtifactKind::Blob
        }
        async fn install(
            &self,
            _entry: InstallableEntry,
            _source: Arc<dyn ArtifactSource + Send + Sync>,
            _ctx: RuntimeCtx,
            _progress: ProgressFn,
        ) -> Result<Box<dyn Installed>, crate::runtime::InstallError> {
            tokio::task::yield_now().await;
            panic!("a runtime bug in the install's async body");
        }
    }

    /// ER4-F2: **an install task that panics releases its reservation and its name**, and says so. Seen failing first:
    /// the entry stayed `Installing` (`builds == 1` after 5 s), so the name was held until restart and no round could
    /// start a build of it.
    #[tokio::test]
    async fn an_install_task_that_panics_releases_its_reservation_and_name() {
        let agent = live_agent().await;
        let host = Arc::new(WasmHost::new().expect("engine"));
        let mut source = InMemorySource::new();
        let a = source.insert(b"weights, build a".to_vec());
        let mut catalog = InstallableCatalog::new();
        catalog.add(blob_line("llm", "weights", a));
        let mut prov = Provisioner::new(Arc::clone(&agent), host, catalog, Arc::new(source), 1.0).expect("provisioner");
        prov.register_runtime(Arc::new(PanickingRuntime));
        let sink = Arc::new(mycelium::decision::DecisionSink::default());
        prov.with_decision_trace(Arc::clone(&sink));
        prov.supervise(CapFilter::new("llm", "weights"), 1);
        assert_eq!(prov.provision_round(), 1);
        for _ in 0..200 {
            if builds(&prov) == 0 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert_eq!(builds(&prov), 0, "the panicked install still holds its reservation");
        let reasons: Vec<String> = sink.snapshot().into_iter().filter(|r| r.rule == "prov.install").map(|r| r.reason).collect();
        assert_eq!(reasons, vec!["panicked".to_string()], "its record names the panic");
        assert_eq!(prov.provision_round(), 1, "the name is free: a round starts it again");
        agent.shutdown().await;
    }

    /// A ranged source holding one blob whose **first** pull to reach its second range waits there until `open` is set;
    /// every later pull runs straight through.
    struct FirstPullHeld {
        id:      ArtifactId,
        bytes:   bytes::Bytes,
        arrived: Arc<AtomicU64>,
        open:    Arc<std::sync::atomic::AtomicBool>,
    }
    impl ArtifactSource for FirstPullHeld {
        fn fetch(&self, id: &ArtifactId) -> Option<bytes::Bytes> {
            (*id == self.id).then(|| self.bytes.clone())
        }
        fn as_ranged(&self) -> Option<&dyn crate::artifact::RangedArtifactSource> {
            Some(self)
        }
    }
    impl crate::artifact::RangedArtifactSource for FirstPullHeld {
        fn size(&self, id: &ArtifactId) -> Option<u64> {
            (*id == self.id).then_some(self.bytes.len() as u64)
        }
        fn fetch_range(&self, id: &ArtifactId, offset: u64, len: u64) -> Option<bytes::Bytes> {
            if *id != self.id {
                return None;
            }
            if offset == 16 && self.arrived.fetch_add(1, Ordering::SeqCst) == 0 {
                while !self.open.load(Ordering::SeqCst) {
                    std::thread::sleep(Duration::from_millis(5));
                }
            }
            let end = (offset + len).min(self.bytes.len() as u64);
            Some(self.bytes.slice(offset as usize..end as usize))
        }
    }

    /// ER5-F2: **a withdrawn blob install that finishes late leaves the file a newer reservation of the same artifact
    /// placed.** The first pull is withdrawn while it is held; the floor reserves the artifact again, and the second
    /// pull places the file and goes live; then the first is let go, finishes, finds itself superseded and is
    /// uninstalled. Seen failing first: that `uninstall` removed `{place}/{hex}`, the live install's file.
    #[tokio::test(flavor = "multi_thread", worker_threads = 3)]
    async fn a_stale_blob_install_does_not_remove_the_file_a_newer_reservation_placed() {
        use mycelium::decision::DecisionSink;
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let place = std::env::temp_dir().join(format!(
            "mycelium-er5f2-placed-{}-{}", std::process::id(), SEQ.fetch_add(1, Ordering::Relaxed)));
        let agent = live_agent().await;
        let host = Arc::new(WasmHost::new().expect("engine"));
        let payload: Vec<u8> = (0..160u8).collect();
        let id = ArtifactId::of(&payload);
        let (arrived, open) = (Arc::new(AtomicU64::new(0)), Arc::new(std::sync::atomic::AtomicBool::new(false)));
        struct OpenOnDrop(Arc<std::sync::atomic::AtomicBool>);
        impl Drop for OpenOnDrop {
            fn drop(&mut self) {
                self.0.store(true, Ordering::SeqCst);
            }
        }
        let _open_on_drop = OpenOnDrop(Arc::clone(&open));
        let source = FirstPullHeld { id, bytes: payload.clone().into(), arrived: Arc::clone(&arrived), open: Arc::clone(&open) };
        let mut catalog = InstallableCatalog::new();
        catalog.add(InstallableEntry::new(Capability::new("llm", "weights"), id).with_kind(ArtifactKind::Blob).with_cost(160, 1));
        let mut prov = Provisioner::new(Arc::clone(&agent), host, catalog, Arc::new(source), 1.0).expect("provisioner");
        prov.register_runtime(Arc::new(crate::runtime::BlobRuntime::new(&place).with_chunk_bytes(16)));
        let sink = Arc::new(DecisionSink::default());
        prov.with_decision_trace(Arc::clone(&sink));
        prov.supervise(CapFilter::new("llm", "weights"), 1);
        assert_eq!(prov.provision_round(), 1, "the first reservation starts");
        for _ in 0..200 {
            if arrived.load(Ordering::SeqCst) >= 1 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert!(prov.withdraw(&id), "the first reservation is withdrawn while it pulls");
        assert_eq!(prov.provision_round(), 1, "the floor reserves the artifact again");
        wait_live(&prov, 1).await;
        let placed = place.join(id.to_hex());
        assert!(placed.exists(), "the second reservation placed its file");

        open.store(true, Ordering::SeqCst); // the first pull finishes now, superseded
        let superseded = || sink.snapshot().into_iter().any(|r| r.rule == "prov.install" && r.reason == "superseded");
        for _ in 0..200 {
            if superseded() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        let (was_superseded, still_placed) = (superseded(), placed.exists());
        prov.shutdown();
        agent.shutdown().await;
        std::fs::remove_dir_all(&place).ok();
        assert!(was_superseded, "the first install never finished");
        assert!(still_placed, "the stale install's uninstall removed the live install's file");
    }

    /// The WASM runtime behind a gate, which also asks — once the inner install has returned, before the provisioner's
    /// completion hold has seen it — whether `text/echo` is answered on this node.
    struct AskingWasm {
        inner:    crate::runtime::WasmComponentRuntime,
        gate:     Arc<tokio::sync::Semaphore>,
        answered: Arc<Mutex<Option<bool>>>,
    }
    #[async_trait::async_trait]
    impl ArtifactRuntime for AskingWasm {
        fn kind(&self) -> ArtifactKind {
            ArtifactKind::WasmComponent
        }
        async fn install(
            &self,
            entry: InstallableEntry,
            source: Arc<dyn ArtifactSource + Send + Sync>,
            ctx: RuntimeCtx,
            progress: ProgressFn,
        ) -> Result<Box<dyn Installed>, crate::runtime::InstallError> {
            self.gate.acquire().await.map_err(|e| crate::runtime::InstallError::Host(e.to_string()))?.forget();
            let agent = Arc::clone(&ctx.agent);
            let installed = self.inner.install(entry, source, ctx, progress).await?;
            let answered = call_echo(&agent, b"before the hold", Duration::from_millis(500)).await.is_ok();
            *self.answered.lock().unwrap() = Some(answered);
            Ok(installed)
        }
    }

    /// ER5-F1: **an install serves only once its completion hold has confirmed its reservation**, so one that finishes
    /// after its provisioner closed is never served, not even for a moment. The install finishes after the shutdown;
    /// between its runtime's return and the hold, a call of the capability is made. Seen failing first: it was
    /// answered — the runtime had registered the receiver and spawned the serve loop before returning.
    #[tokio::test(flavor = "multi_thread", worker_threads = 3)]
    async fn a_stale_install_never_serves_before_its_hold_retires_it() {
        let agent = live_agent().await;
        let host = Arc::new(WasmHost::new().expect("engine"));
        let mut source = InMemorySource::new();
        let id = source.insert(ECHO_COMPONENT.to_vec());
        let mut catalog = InstallableCatalog::new();
        catalog.add(InstallableEntry::new(Capability::new("text", "echo"), id));
        let mut prov = Provisioner::new(Arc::clone(&agent), Arc::clone(&host), catalog, Arc::new(source), 1.0).expect("provisioner");
        let gate = Arc::new(tokio::sync::Semaphore::new(0));
        let answered = Arc::new(Mutex::new(None));
        prov.register_runtime(Arc::new(AskingWasm {
            inner: crate::runtime::WasmComponentRuntime::new(host), gate: Arc::clone(&gate), answered: Arc::clone(&answered),
        }));
        prov.supervise(CapFilter::new("text", "echo"), 1);
        assert_eq!(prov.provision_round(), 1);
        prov.shutdown(); // the install is in flight: when it finishes it finds the provisioner closed
        gate.add_permits(1);
        for _ in 0..200 {
            if answered.lock().unwrap().is_some() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        let before_hold = *answered.lock().unwrap();
        let after = call_echo(&agent, b"after", Duration::from_secs(1)).await;
        agent.shutdown().await;
        assert_eq!(before_hold, Some(false), "the stale install served before its hold retired it");
        assert!(after.is_err(), "the stale install serves after its hold: {after:?}");
    }

    /// A ranged source of several blobs, each pull held at its second range until `open` is set.
    struct HeldRanged {
        blobs:   HashMap<ArtifactId, bytes::Bytes>,
        reached: Arc<AtomicU64>,
        open:    Arc<std::sync::atomic::AtomicBool>,
    }
    impl ArtifactSource for HeldRanged {
        fn fetch(&self, id: &ArtifactId) -> Option<bytes::Bytes> {
            self.blobs.get(id).cloned()
        }
        fn as_ranged(&self) -> Option<&dyn crate::artifact::RangedArtifactSource> {
            Some(self)
        }
    }
    impl crate::artifact::RangedArtifactSource for HeldRanged {
        fn size(&self, id: &ArtifactId) -> Option<u64> {
            self.blobs.get(id).map(|b| b.len() as u64)
        }
        fn fetch_range(&self, id: &ArtifactId, offset: u64, len: u64) -> Option<bytes::Bytes> {
            let bytes = self.blobs.get(id)?;
            if offset == 16 {
                self.reached.fetch_add(1, Ordering::SeqCst);
                while !self.open.load(Ordering::SeqCst) {
                    std::thread::sleep(Duration::from_millis(5));
                }
            }
            let end = (offset + len).min(bytes.len() as u64);
            Some(bytes.slice(offset as usize..end as usize))
        }
    }

    /// ER5-F3: **a stopped loading tier does not mask a live sibling's `cap/{node}/{ns}/loading`.** Every install in a
    /// namespace advertises that one key. Two pulls in `llm` (two names) both advertise it; one is withdrawn, which
    /// stops its tier; the other's step stays advertised. Then the withdrawn artifact is reserved again (a floor), and
    /// its first tier's stop does not mask the new one's either. A pin of ER10 (a registration's withdrawal writes
    /// nothing over a newer one): passes on this branch's base — not reproduced here, read from the plan's ER5-F3 entry.
    #[tokio::test(flavor = "multi_thread", worker_threads = 3)]
    async fn a_stopped_loading_tier_does_not_mask_a_live_siblings() {
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let place = std::env::temp_dir().join(format!(
            "mycelium-er5f3-loading-{}-{}", std::process::id(), SEQ.fetch_add(1, Ordering::Relaxed)));
        let agent = live_agent().await;
        let host = Arc::new(WasmHost::new().expect("engine"));
        let (a_bytes, b_bytes): (Vec<u8>, Vec<u8>) = ((0..160u8).collect(), (0..160u8).rev().collect());
        let (a, b) = (ArtifactId::of(&a_bytes), ArtifactId::of(&b_bytes));
        let (reached, open) = (Arc::new(AtomicU64::new(0)), Arc::new(std::sync::atomic::AtomicBool::new(false)));
        struct OpenOnDrop(Arc<std::sync::atomic::AtomicBool>);
        impl Drop for OpenOnDrop {
            fn drop(&mut self) {
                self.0.store(true, Ordering::SeqCst);
            }
        }
        let _open_on_drop = OpenOnDrop(Arc::clone(&open));
        let source = HeldRanged {
            blobs: HashMap::from([(a, a_bytes.into()), (b, b_bytes.into())]), reached: Arc::clone(&reached), open: Arc::clone(&open),
        };
        let mut catalog = InstallableCatalog::new();
        catalog.add(InstallableEntry::new(Capability::new("llm", "weights-a"), a).with_kind(ArtifactKind::Blob).with_cost(160, 1));
        catalog.add(InstallableEntry::new(Capability::new("llm", "weights-b"), b).with_kind(ArtifactKind::Blob).with_cost(160, 1));
        let mut prov = Provisioner::new(Arc::clone(&agent), host, catalog, Arc::new(source), 1.0).expect("provisioner");
        prov.register_runtime(Arc::new(crate::runtime::BlobRuntime::new(&place).with_chunk_bytes(16)));
        prov.supervise(CapFilter::new("llm", "weights-a"), 1);
        prov.supervise(CapFilter::new("llm", "weights-b"), 1);
        let loading_key = format!("cap/{}/llm/loading", agent.node_id());
        let loading = || agent.kv().get(&loading_key).is_some();
        // Stays advertised for a second (a stopped tier's tombstone is written by its task, shortly after the stop).
        let stays = || async {
            for _ in 0..40 {
                if !loading() {
                    return false;
                }
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
            true
        };

        assert_eq!(prov.provision_round(), 2, "both pulls start");
        for _ in 0..200 {
            if reached.load(Ordering::SeqCst) >= 2 && loading() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert!(reached.load(Ordering::SeqCst) >= 2 && loading(), "both pulls are under way and advertise their tier");
        assert!(prov.withdraw(&a), "weights-a is withdrawn while it pulls: its tier stops");
        let sibling_kept = stays().await;

        // Withdraw-then-re-reserve of one artifact: the floor reserves weights-a again, and its new pull advertises.
        assert_eq!(prov.provision_round(), 1, "the floor reserves weights-a again");
        for _ in 0..200 {
            if reached.load(Ordering::SeqCst) >= 3 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert!(prov.withdraw(&b), "weights-b is withdrawn: its tier stops");
        let rereserved_kept = stays().await;
        open.store(true, Ordering::SeqCst);
        prov.shutdown();
        agent.shutdown().await;
        std::fs::remove_dir_all(&place).ok();
        assert!(sibling_kept, "a stopped tier masked its live sibling's loading advertisement");
        assert!(rereserved_kept, "a stopped tier masked the re-reserved install's loading advertisement");
    }

    /// ER4-F1: **an install that does not resolve by its deadline fails and frees its name.** The install waits on a
    /// gate that never opens — a pull from a source that accepted the connection and stopped. Seen failing first: with
    /// no deadline the reservation was still held after 5 s, so the name stayed held and no round could start a
    /// build of it (`builds == 1`, no `deadline` record).
    #[tokio::test]
    async fn an_install_past_its_deadline_fails_and_frees_its_name() {
        let agent = live_agent().await;
        let mut source = InMemorySource::new();
        let a = source.insert(b"weights, build a".to_vec());
        let b = source.insert(b"weights, build b".to_vec());
        let mut catalog = InstallableCatalog::new();
        catalog.add(blob_line("llm", "weights", a));
        catalog.add(blob_line("llm", "weights", b));
        let gate = Arc::new(tokio::sync::Semaphore::new(0)); // never opened: the install never resolves
        let mut prov = gated_blob_prov(&agent, catalog, source, &gate);
        prov.set_install_deadline(Duration::from_millis(200));
        let sink = Arc::new(mycelium::decision::DecisionSink::default());
        prov.with_decision_trace(Arc::clone(&sink));
        let _req = declare_and_await_demand(&agent, "llm", "weights").await;
        assert_eq!(prov.provision_round(), 1, "the first build starts");
        assert_eq!(prov.provision_round(), 0, "the sibling waits while the first installs");
        for _ in 0..200 {
            if builds(&prov) == 0 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        let reasons: Vec<String> = sink.snapshot().into_iter().filter(|r| r.rule == "prov.install").map(|r| r.reason).collect();
        assert_eq!(builds(&prov), 0, "the install past its deadline still holds its reservation: {reasons:?}");
        assert_eq!(reasons, vec!["deadline".to_string()], "its record names the deadline");
        assert_eq!(prov.provision_round(), 1, "the name is free: a round starts a build of it again");
        agent.shutdown().await;
    }

    /// ER4-F1, the blob runtime: **a pull whose install passed its deadline stops and leaves no temporary file.** The
    /// runtime's future is dropped at the deadline; its pull runs on a blocking thread, held here at its second range,
    /// then let go. Seen failing first: the pull finished on its thread after the deadline and its `.tmp-*` file stayed
    /// in the placement directory (the rename followed the await the dropped future never reached).
    #[tokio::test(flavor = "multi_thread", worker_threads = 3)]
    async fn a_blob_pull_past_its_deadline_leaves_no_temporary_file() {
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let place = std::env::temp_dir().join(format!(
            "mycelium-er4f1-deadline-{}-{}", std::process::id(), SEQ.fetch_add(1, Ordering::Relaxed)));
        let agent = live_agent().await;
        let host = Arc::new(WasmHost::new().expect("engine"));
        let payload: Vec<u8> = (0..160u8).collect();
        let id = ArtifactId::of(&payload);
        let (reached, open) = (Arc::new(std::sync::atomic::AtomicBool::new(false)), Arc::new(std::sync::atomic::AtomicBool::new(false)));
        let source = GatedRanged { id, bytes: payload.clone().into(), reached: Arc::clone(&reached), open: Arc::clone(&open) };
        struct OpenOnDrop(Arc<std::sync::atomic::AtomicBool>);
        impl Drop for OpenOnDrop {
            fn drop(&mut self) {
                self.0.store(true, Ordering::SeqCst);
            }
        }
        let _open_on_drop = OpenOnDrop(Arc::clone(&open));
        let mut catalog = InstallableCatalog::new();
        catalog.add(InstallableEntry::new(Capability::new("llm", "weights"), id).with_kind(ArtifactKind::Blob).with_cost(160, 1));
        let mut prov = Provisioner::new(Arc::clone(&agent), host, catalog, Arc::new(source), 1.0).expect("provisioner");
        prov.register_runtime(Arc::new(crate::runtime::BlobRuntime::new(&place).with_chunk_bytes(16)));
        prov.set_install_deadline(Duration::from_millis(300));
        prov.supervise(CapFilter::new("llm", "weights"), 1);
        assert_eq!(prov.provision_round(), 1);
        for _ in 0..200 {
            if reached.load(Ordering::SeqCst) && builds(&prov) == 0 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert_eq!(builds(&prov), 0, "the install past its deadline still holds its reservation");
        open.store(true, Ordering::SeqCst); // the held read returns; the thread runs on
        let leftovers = || -> Vec<String> {
            std::fs::read_dir(&place).map(|d| d.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect()).unwrap_or_default()
        };
        for _ in 0..80 {
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        let left = leftovers();
        prov.shutdown();
        agent.shutdown().await;
        std::fs::remove_dir_all(&place).ok();
        assert!(left.iter().all(|f| !f.starts_with(".tmp-")), "a temporary file outlived the abandoned pull: {left:?}");
        assert!(!left.contains(&id.to_hex()), "the abandoned pull placed its file: {left:?}");
    }

    /// ER4-F1, the activation hook (bucket C's review): **an entry activation still running at its install's deadline
    /// runs to its end, and what it hands back is refused** — its health flag is cleared, so nothing re-probes it as
    /// live, and no install holds it. The hook holds until the deadline has passed. Seen failing first: the flag the
    /// hook returned stayed set after its abandoned install had gone — a live health bit with no install behind it.
    #[tokio::test(flavor = "multi_thread", worker_threads = 3)]
    async fn an_activation_that_finishes_past_its_deadline_is_refused() {
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let place = std::env::temp_dir().join(format!(
            "mycelium-er4f1-activation-{}-{}", std::process::id(), SEQ.fetch_add(1, Ordering::Relaxed)));
        let agent = live_agent().await;
        let host = Arc::new(WasmHost::new().expect("engine"));
        let mut source = InMemorySource::new();
        let id = source.insert(b"weights a model load takes long to activate".to_vec());
        let (open, done) = (Arc::new(std::sync::atomic::AtomicBool::new(false)), Arc::new(std::sync::atomic::AtomicBool::new(false)));
        struct OpenOnDrop(Arc<std::sync::atomic::AtomicBool>);
        impl Drop for OpenOnDrop {
            fn drop(&mut self) {
                self.0.store(true, Ordering::SeqCst);
            }
        }
        let _open_on_drop = OpenOnDrop(Arc::clone(&open));
        let handed_back: Arc<Mutex<Option<Arc<std::sync::atomic::AtomicBool>>>> = Arc::new(Mutex::new(None));
        let runtime = {
            let (open, done, handed_back) = (Arc::clone(&open), Arc::clone(&done), Arc::clone(&handed_back));
            crate::runtime::BlobRuntime::new(&place).with_entry_activation(move |_, _, _| {
                while !open.load(Ordering::SeqCst) {
                    std::thread::sleep(Duration::from_millis(5));
                }
                let health = Arc::new(std::sync::atomic::AtomicBool::new(true));
                *handed_back.lock().unwrap() = Some(Arc::clone(&health));
                done.store(true, Ordering::SeqCst);
                Ok(Some(health))
            })
        };
        let mut catalog = InstallableCatalog::new();
        catalog.add(InstallableEntry::new(Capability::new("llm", "weights"), id).with_kind(ArtifactKind::Blob));
        let mut prov = Provisioner::new(Arc::clone(&agent), host, catalog, Arc::new(source), 1.0).expect("provisioner");
        prov.register_runtime(Arc::new(runtime));
        prov.set_install_deadline(Duration::from_millis(300));
        prov.supervise(CapFilter::new("llm", "weights"), 1);
        assert_eq!(prov.provision_round(), 1);
        for _ in 0..200 {
            if builds(&prov) == 0 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert_eq!(builds(&prov), 0, "the install past its deadline still holds its reservation");
        open.store(true, Ordering::SeqCst); // the activation finishes now, after its install was abandoned
        for _ in 0..200 {
            if done.load(Ordering::SeqCst) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        tokio::time::sleep(Duration::from_millis(100)).await; // the hook's thread has returned to the runtime
        let flag = handed_back.lock().unwrap().clone().expect("the activation ran");
        let advertised = agent.kv().get(&format!("cap/{}/llm/weights", agent.node_id())).is_some();
        let live = prov.hosted_count();
        prov.shutdown();
        agent.shutdown().await;
        std::fs::remove_dir_all(&place).ok();
        assert!(!flag.load(Ordering::SeqCst), "an abandoned install's activation left its health flag set");
        assert_eq!((advertised, live), (false, 0), "an abandoned install's activation is served");
    }

    /// ER5 (R14-01, item 1): a call already running when its install is withdrawn finishes and is answered —
    /// the serve loop stops by its retire channel, after the call, not by an abort in the middle of it. The
    /// guest spins until the host's call deadline (600 ms), and the withdraw waits for the serve loop to begin the
    /// call, so it lands while the call runs. Seen failing
    /// first: `uninstall` aborted the serve task mid-call and the caller timed out (`Err(Timeout)`).
    #[tokio::test(flavor = "multi_thread", worker_threads = 3)]
    async fn a_call_in_flight_when_its_install_retires_is_answered() {
        let (agent, host, mut prov) =
            hosting_spin(WasmHost::new().expect("engine").with_call_deadline(Some(Duration::from_millis(600))), None).await;
        let artifact = prov.hosted_artifact_for(&CapFilter::new("text", "spin")).expect("hosted");
        let caller = Arc::clone(&agent);
        let call = tokio::spawn(async move {
            caller
                .service()
                .rpc_call(caller.node_id().clone(), crate::runtime::cap_invoke_kind("text", "spin"), b"payload".to_vec(),
                    Duration::from_secs(5))
                .await
        });
        // Withdraw only once the serve loop has begun the call (a structural wait, not a sleep: a withdraw before
        // the request is dequeued would rightly drop it unanswered).
        let mut begun = false;
        for _ in 0..400 {
            if host.serve_calls_begun() >= 1 {
                begun = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        assert!(begun, "the call never reached the guest");
        assert!(prov.withdraw(&artifact), "withdrawn while its call runs");
        let reply = call.await.unwrap();
        let reply = reply.map(|b| String::from_utf8_lossy(&b).into_owned());
        assert!(matches!(&reply, Ok(r) if r.contains("deadline exceeded")), "the call in flight is answered: {reply:?}");
        let after = call_text(&agent, "spin").await;
        assert!(after.is_err(), "the withdrawn install serves the next call: {after:?}");
        agent.shutdown().await;
    }

    async fn call_text(agent: &GossipAgent, name: &str) -> Result<bytes::Bytes, mycelium::RpcError> {
        agent
            .service()
            .rpc_call(agent.node_id().clone(), crate::runtime::cap_invoke_kind("text", name), b"{}".to_vec(), Duration::from_secs(2))
            .await
    }

    /// M2 Run-38 falsification probe (Resource Management), kept: an agent shut down while an
    /// install is still in flight must stay harmless — the detached install task completes
    /// against the dead agent, its advertisement is a no-op write, nothing panics, and the
    /// provisioner's state stays coherent (the install may land Live in the map — the map is
    /// node-local bookkeeping; the node itself is gone).
    #[tokio::test]
    async fn agent_shutdown_mid_install_is_harmless() {
        let agent = live_agent().await;
        let host = Arc::new(WasmHost::new().expect("engine"));

        let mut source = InMemorySource::new();
        let id = source.insert(b"shutdown mid-flight".to_vec());
        let mut catalog = InstallableCatalog::new();
        catalog.add(InstallableEntry::new(Capability::new("llm", "shutdown"), id)
            .with_kind(ArtifactKind::Blob));

        let mut prov =
            Provisioner::new(Arc::clone(&agent), host, catalog, Arc::new(source), 1.0).expect("provisioner");
        let gate = Arc::new(tokio::sync::Semaphore::new(0));
        let uninstalled = Arc::new(std::sync::atomic::AtomicBool::new(false));
        prov.register_runtime(Arc::new(TrackingRuntime {
            gate:           Some(Arc::clone(&gate)),
            fail_remaining: Arc::new(AtomicU64::new(0)),
            uninstalled:    Arc::clone(&uninstalled),
        }));
        prov.supervise(CapFilter::new("llm", "shutdown"), 1);
        assert_eq!(prov.provision_round(), 1);
        assert_eq!(prov.installing_count(), 1);

        // Shut the node down under the in-flight install, then let the install finish.
        agent.shutdown().await;
        gate.add_permits(1);

        // The task completes without panicking the runtime; the reservation resolves.
        let mut settled = false;
        for _ in 0..200 {
            if prov.installing_count() == 0 {
                settled = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert!(settled, "the in-flight install resolves after shutdown (no zombie reservation)");
        // And the provisioner is still coherent to use (no poisoned lock, no panic).
        assert_eq!(prov.provision_round(), 0, "rounds on a shut agent are safe no-ops");
    }

    /// M2 Run-38 falsification probe (Philosophy / no-coordinator), kept: resource-aware
    /// self-election must leave NO fleet-visible scheduler state. After a full install cycle,
    /// the only KV the provisioner produced is the capability advertisement family for what it
    /// hosts (`cap/...`) — no assignment keys, no resource gossip, no queue: eligibility was
    /// decided and forgotten locally.
    #[tokio::test]
    async fn self_election_writes_no_scheduler_state_to_the_fleet() {
        let agent = live_agent().await;
        let host = Arc::new(WasmHost::new().expect("engine"));

        let mut source = InMemorySource::new();
        let id = source.insert(ECHO_COMPONENT.to_vec());
        let mut catalog = InstallableCatalog::new();
        catalog.add(InstallableEntry::new(Capability::new("text", "echo"), id)
            // Resource-checked election (real probe, default policy). Since SR3 the signed `mem_bytes` is also the
            // instance's limit, so it is what echo needs (it was 1 000 bytes, a headroom hint below one page).
            .with_requirements(0, 16 << 20));

        // Snapshot every key before the provisioner exists.
        let before: std::collections::HashSet<String> =
            agent.kv().keys().into_iter().map(|k| k.to_string()).collect();

        let mut prov =
            Provisioner::new(Arc::clone(&agent), host, catalog, Arc::new(source), 1.0).expect("provisioner");
        prov.supervise(CapFilter::new("text", "echo"), 1);
        assert_eq!(prov.provision_round(), 1);
        wait_live(&prov, 1).await;
        for _ in 0..3 {
            prov.provision_round(); // extra rounds: probe pass + idempotence also write nothing
        }

        // The ad's KV write lands asynchronously — poll structurally for it before diffing.
        let mut after: Vec<String> = Vec::new();
        for _ in 0..80 {
            after = agent.kv().keys().into_iter()
                .map(|k| k.to_string())
                .filter(|k| !before.contains(k))
                .collect();
            if !after.is_empty() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert!(!after.is_empty(), "the capability advertisement itself must appear");
        // This node's own caller-context marker is not scheduler state: it is the provider's promise about itself,
        // published before any advertisement since #794 (so a gateway never sees work here before it can see that
        // this node enforces the caller context). Exactly this node's key is allowed, nothing else under `sys/`.
        let own_marker = format!("sys/caller-context/{}", agent.node_id());
        for key in after.iter().filter(|k| **k != own_marker) {
            assert!(
                key.starts_with("cap/"),
                "self-election left non-advertisement fleet state: {key} — that would be a \
                 scheduler wearing a costume (design §4.4)"
            );
        }

        agent.shutdown().await;
    }

    /// Run-38 floor fix (Observability): the tripwires are no longer programmatic-only — they
    /// reach the `metrics` facade, so any embedder with a recorder (the node's `/metrics`
    /// exporter) sees resource-skip storms without extra plumbing.
    #[test]
    fn tripwire_counters_reach_the_metrics_facade() {
        use metrics_util::debugging::{DebugValue, DebuggingRecorder};

        let recorder = DebuggingRecorder::new();
        let snapshotter = recorder.snapshotter();
        metrics::with_local_recorder(&recorder, || {
            // An unstarted agent suffices: the presence pass reads only local (empty) state,
            // resolves the catalog, and skips on "no runtime for kind" — the tripwire path.
            let port =
                mycelium::test_util::alloc_port();
            let id = mycelium::NodeId::new("127.0.0.1", port).unwrap();
            let agent = Arc::new(GossipAgent::new(
                id,
                {
                    let mut cfg = mycelium::GossipConfig::default();
                    cfg.bind_port = port;
                    cfg
                },
            ));
            let host = Arc::new(WasmHost::new().expect("engine"));
            let mut source = InMemorySource::new();
            let blob = source.insert(b"unhostable model".to_vec());
            let mut catalog = InstallableCatalog::new();
            catalog.add(InstallableEntry::new(Capability::new("llm", "unhostable"), blob)
                .with_kind(ArtifactKind::Blob));
            let mut prov = Provisioner::new(agent, host, catalog, Arc::new(source), 1.0).expect("provisioner");
            prov.supervise(CapFilter::new("llm", "unhostable"), 1);
            assert_eq!(prov.provision_round(), 0);
            assert!(prov.ineligible_skips() >= 1);
        });

        let snapshot = snapshotter.snapshot().into_vec();
        let skip = snapshot.iter().find(|(key, _, _, _)| {
            key.key().name() == "mycelium_artifact_ineligible_skips_total"
                && key.key().labels().any(|l| l.key() == "reason" && l.value() == "no_runtime")
        });
        match skip {
            Some((_, _, _, DebugValue::Counter(n))) => {
                assert!(*n >= 1, "skip counter incremented through the facade")
            }
            other => panic!("expected the no_runtime skip counter in the snapshot, got {other:?}"),
        }
    }

    /// Post-360 row R's review, finding 5: a manifest whose `provides` is an `llm-meta/…` ad would write a model's
    /// `locality` for whichever node installs it; it is ineligible by name. Seen failing first: the round elected
    /// and installed it.
    #[tokio::test]
    async fn an_entry_providing_a_model_metadata_ad_is_never_installed() {
        let port = mycelium::test_util::alloc_port();
        let id = mycelium::NodeId::new("127.0.0.1", port).unwrap();
        let agent = Arc::new(GossipAgent::new(id, {
            let mut cfg = mycelium::GossipConfig::default();
            cfg.bind_port = port;
            cfg
        }));
        let host = Arc::new(WasmHost::new().expect("engine"));
        let mut source = InMemorySource::new();
        let blob = source.insert(b"not a model".to_vec());
        let mut catalog = InstallableCatalog::new();
        let provides = Capability::new("llm-meta", "m").with("locality", mycelium::CapValue::Text("in_domain".into()));
        let entry = InstallableEntry::new(provides, blob).with_kind(ArtifactKind::Blob);
        catalog.add(entry.clone());
        let mut prov = Provisioner::new(agent, host, catalog, Arc::new(source), 1.0).expect("provisioner");
        prov.register_runtime(Arc::new(crate::runtime::BlobRuntime::new(std::env::temp_dir())));
        assert_eq!(prov.eligibility(&entry), Err("reserved_namespace"));
        prov.supervise(CapFilter::new("llm-meta", "m"), 1);
        assert_eq!(prov.provision_round(), 0, "never elected");
        assert!(prov.ineligible_skips() >= 1);
    }

    #[tokio::test]
    async fn unregistered_kind_and_over_budget_entries_are_skipped_and_counted() {
        // Eligibility is node-local truth: no runtime for a kind → never self-elect for it; over
        // the install budget → same. Both are silent non-participation plus a tripwire tick
        // (detection, not prevention) — never an error.
        let agent = live_agent().await;
        let host = Arc::new(WasmHost::new().expect("engine"));

        let mut source = InMemorySource::new();
        let blob_id = source.insert(b"model weights stand-in".to_vec());
        let wasm_id = source.insert(ECHO_COMPONENT.to_vec());

        // A blob-kind entry (no blob runtime registered here) + an over-budget wasm entry.
        let mut catalog = InstallableCatalog::new();
        catalog.add(
            InstallableEntry::new(Capability::new("llm", "weights"), blob_id)
                .with_kind(ArtifactKind::Blob),
        );
        catalog.add(
            InstallableEntry::new(Capability::new("text", "echo"), wasm_id).with_cost(10_000, 1),
        );

        let mut prov =
            Provisioner::new(Arc::clone(&agent), host, catalog, Arc::new(source), 1.0).expect("provisioner");
        prov.set_install_budget(1_000); // below the wasm entry's 10_000 hint
        prov.supervise(CapFilter::new("llm", "weights"), 1);
        prov.supervise(CapFilter::new("text", "echo"), 1);

        assert_eq!(prov.provision_round(), 0, "neither entry is eligible on this node");
        assert_eq!(prov.hosted_count(), 0);
        assert_eq!(prov.installing_count(), 0);
        assert_eq!(prov.ineligible_skips(), 2, "one tripwire tick per skipped entry");

        // Raising the budget makes the wasm entry eligible; the blob kind stays unhostable.
        prov.set_install_budget(1_000_000);
        assert_eq!(prov.provision_round(), 1, "wasm entry becomes eligible");
        wait_live(&prov, 1).await;
        assert_eq!(prov.ineligible_skips(), 3, "blob entry ticked again this round");

        agent.shutdown().await;
    }

    /// I5's gate, half one — **the trace changes no decision**: the same scenario, one provisioner
    /// with a sink and one without, decides and hosts identically; and the traced one says what it
    /// decided, in order, with typed reasons: eligible → elected → `unmet_demand_live` → `completed`,
    /// then next round `all_healthy` and `already_hosted`. (Draw-count equivalence under `sim` is
    /// `the_trace_makes_no_extra_draw_under_the_replay_seams` below, feature `sim`.)
    #[tokio::test]
    async fn the_trace_changes_no_decision_and_says_what_the_round_decided() {
        use mycelium::decision::{DecisionSink, OutcomeKind};
        async fn scenario(sink: Option<Arc<DecisionSink>>) -> (usize, usize, Vec<(String, String, String)>) {
            let agent = live_agent().await;
            let host = Arc::new(WasmHost::new().expect("engine"));
            let mut source = InMemorySource::new();
            let id = source.insert(ECHO_COMPONENT.to_vec());
            let mut catalog = InstallableCatalog::new();
            catalog.add(InstallableEntry::new(Capability::new("text", "echo"), id));
            let mut prov = Provisioner::new(Arc::clone(&agent), host, catalog, Arc::new(source), 1.0).expect("provisioner");
            if let Some(s) = &sink {
                prov.with_decision_trace(Arc::clone(s));
            }
            let _req = declare_and_await_demand(&agent, "text", "echo").await;
            let started = prov.provision_round();
            wait_live(&prov, 1).await;
            let second = prov.provision_round();
            assert_eq!(second, 0);
            let records = match &sink {
                Some(s) => {
                    for _ in 0..100 {
                        if s.snapshot().iter().any(|r| r.rule == "prov.install") { break }
                        tokio::time::sleep(Duration::from_millis(20)).await;
                    }
                    s.snapshot().into_iter().map(|r| (r.rule, format!("{:?}", r.outcome), r.reason)).collect()
                }
                None => Vec::new(),
            };
            let hosted = prov.hosted_count();
            agent.shutdown().await;
            (started, hosted, records)
        }
        let (off_started, off_hosted, off_records) = scenario(None).await;
        let sink = Arc::new(DecisionSink::default());
        let (on_started, on_hosted, on_records) = scenario(Some(Arc::clone(&sink))).await;
        assert_eq!((off_started, off_hosted), (1, 1));
        assert_eq!((on_started, on_hosted), (off_started, off_hosted), "trace on decides as trace off");
        assert!(off_records.is_empty(), "no sink, no records");

        let names: Vec<&str> = on_records.iter().map(|(r, _, _)| r.as_str()).collect();
        let reasons: Vec<&str> = on_records.iter().map(|(_, _, s)| s.as_str()).collect();
        // Round 1: eligible, elected, started; the install task's completion; round 2: healthy, hosted.
        assert_eq!(&names[..3], ["prov.eligible", "prov.self_election", "prov.demand_response"], "{on_records:?}");
        assert_eq!(&reasons[..3], ["eligible", "elected", "unmet_demand_live"], "{on_records:?}");
        assert!(on_records.iter().any(|(r, o, s)| r == "prov.install" && o == "Action" && s == "completed"), "{on_records:?}");
        let round2: Vec<&str> = on_records.iter().rev().take(2).map(|(_, _, s)| s.as_str()).collect();
        assert_eq!(round2, ["already_hosted", "all_healthy"], "{on_records:?}");
        assert_eq!(sink.dropped(), 0);
        let one = sink.snapshot().remove(0);
        // The record names its rule's revision as the catalogue states it (#738's review, finding 8).
        let catalogued = crate::rules::RULES.iter().find(|d| d.id == one.rule).map(|d| d.revision);
        assert_eq!(Some(one.rule_revision), catalogued, "{}", one.rule);
        assert!(one.trigger.starts_with("round 1") && !one.build.is_empty() && one.at_ms.is_none());
        assert!(one.config_digest.as_deref().is_some_and(|d| !d.is_empty()), "stamped with the configuration digest");
        assert_eq!(one.outcome, OutcomeKind::Action);
        let _ = OutcomeKind::Refusal;
    }

    /// I5's gate, half two — **saturation**: a sink of one record keeps one, drops the rest and counts
    /// them, and the round still installs.
    #[tokio::test]
    async fn a_saturated_sink_drops_and_counts_and_the_round_still_installs() {
        use mycelium::decision::{DecisionSink, SinkConfig};
        let agent = live_agent().await;
        let host = Arc::new(WasmHost::new().expect("engine"));
        let mut source = InMemorySource::new();
        let id = source.insert(ECHO_COMPONENT.to_vec());
        let mut catalog = InstallableCatalog::new();
        catalog.add(InstallableEntry::new(Capability::new("text", "echo"), id));
        let mut prov = Provisioner::new(Arc::clone(&agent), host, catalog, Arc::new(source), 1.0).expect("provisioner");
        let sink = Arc::new(DecisionSink::new({ let mut bounds = SinkConfig::default(); bounds.max_records = 1; bounds }));
        prov.with_decision_trace(Arc::clone(&sink));
        let _req = declare_and_await_demand(&agent, "text", "echo").await;
        assert_eq!(prov.provision_round(), 1, "the round installs whatever the sink keeps");
        wait_live(&prov, 1).await;
        let st = sink.stats();
        assert_eq!((st.recorded, st.held), (1, 1));
        assert!(st.dropped_full >= 2, "{st:?}");
        assert_eq!(sink.snapshot()[0].rule, "prov.eligible", "the prefix, not the tail");
        agent.shutdown().await;
    }

    /// I5's last gate, under the replay seams: the self-election draw is the round's one draw, and
    /// with a sink it is made exactly as often as without — the kernel's choice trace holds the same
    /// `select` draws. The provisioner is built on an unstarted agent (the draw touches no mesh), on
    /// tokio's current-thread runtime so every seam read is this thread's.
    #[cfg(feature = "sim")]
    #[tokio::test]
    async fn the_trace_makes_no_extra_draw_under_the_replay_seams() {
        use mycelium::decision::DecisionSink;
        use mycelium::sim_seam::{install, take, SimContext};
        use mycelium_sim::{ChoiceKind, Kernel, Sources};
        fn draws(sink: Option<Arc<DecisionSink>>) -> (Vec<bool>, Vec<String>) {
            install(SimContext { kernel: Kernel::recording(), sources: Sources::seeded(7, 1_700_000_000_000), node: "pilot".into(), offsets: Default::default() });
            let port = alloc_port();
            let agent = Arc::new(GossipAgent::new(mycelium::NodeId::new("127.0.0.1", port).unwrap(), {
                let mut cfg = mycelium::GossipConfig::default();
                cfg.bind_port = port;
                cfg
            }));
            let host = Arc::new(WasmHost::new().expect("engine"));
            let mut prov = Provisioner::new(agent, host, InstallableCatalog::new(), Arc::new(InMemorySource::new()), 0.5).expect("provisioner");
            if let Some(s) = &sink { prov.with_decision_trace(Arc::clone(s)); }
            let outcomes: Vec<bool> = (0..16).map(|_| prov.self_elects_traced("text/echo")).collect();
            let ctx = take().expect("this thread's kernel");
            let streams = ctx.kernel.trace().entries().iter().filter(|c| c.kind == ChoiceKind::Rng).map(|c| c.stream.clone()).collect();
            (outcomes, streams)
        }
        let (off, off_streams) = draws(None);
        let sink = Arc::new(DecisionSink::default());
        let (on, on_streams) = draws(Some(Arc::clone(&sink)));
        assert_eq!(off, on, "the same seed draws the same elections with a sink as without");
        assert_eq!(off_streams, on_streams, "and the kernel saw the same draws: {off_streams:?} vs {on_streams:?}");
        assert_eq!(off_streams.iter().filter(|s| s.as_str() == "select").count(), 16);
        assert_eq!(sink.stats().recorded, 16, "every draw recorded, none drawn by the record");
    }
    // ── Adversarial review (E1) ───────────────────────────────────────────────────────────────────────────────

    /// ADV-1: a runtime shutdown with an install in flight drops the task's future; the guard then
    /// names it `panicked` though nothing panicked.
    #[test]
    fn adv_runtime_shutdown_with_an_install_in_flight_is_not_a_panic() {
        let sink = Arc::new(mycelium::decision::DecisionSink::default());
        let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
        let kept = rt.block_on(async {
            let agent = live_agent().await;
            let mut source = InMemorySource::new();
            let a = source.insert(b"weights, held".to_vec());
            let mut catalog = InstallableCatalog::new();
            catalog.add(blob_line("llm", "weights", a));
            let gate = Arc::new(tokio::sync::Semaphore::new(0));
            let mut prov = gated_blob_prov(&agent, catalog, source, &gate);
            prov.with_decision_trace(Arc::clone(&sink));
            prov.supervise(CapFilter::new("llm", "weights"), 1);
            assert_eq!(prov.provision_round(), 1);
            tokio::time::sleep(Duration::from_millis(100)).await;
            (prov, agent, gate)
        });
        drop(rt);
        let reasons: Vec<String> = sink.snapshot().into_iter().filter(|r| r.rule == "prov.install").map(|r| r.reason).collect();
        drop(kept);
        assert!(!reasons.contains(&"panicked".to_string()), "a runtime shutdown was recorded as a panic: {reasons:?}");
    }

    /// An install whose `activate` panics — inside the completion hold, row 21 held.
    struct PanicOnActivate;
    impl Installed for PanicOnActivate {
        fn probe(&self) -> bool { true }
        fn activate(&mut self) { panic!("activate panics under row 21"); }
        fn uninstall(self: Box<Self>) {}
    }
    struct PanicOnActivateRuntime { activations: Arc<AtomicU64> }
    #[async_trait::async_trait]
    impl ArtifactRuntime for PanicOnActivateRuntime {
        fn kind(&self) -> ArtifactKind { ArtifactKind::Blob }
        async fn install(&self, _e: InstallableEntry, _s: Arc<dyn ArtifactSource + Send + Sync>, _c: RuntimeCtx, _p: ProgressFn)
            -> Result<Box<dyn Installed>, crate::runtime::InstallError> {
            if self.activations.fetch_add(1, Ordering::SeqCst) == 0 {
                Ok(Box::new(PanicOnActivate))
            } else {
                Ok(Box::new(NoopInstalled))
            }
        }
    }

    /// ADV-2: a panic in `activate`, under row 21, poisons the lock; the guard releases the reservation,
    /// later rounds read through the poison, and the next install goes live.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn adv_a_panic_in_activate_under_the_hold_releases_and_later_rounds_run() {
        let agent = live_agent().await;
        let host = Arc::new(WasmHost::new().expect("engine"));
        let mut source = InMemorySource::new();
        let a = source.insert(b"weights a".to_vec());
        let mut catalog = InstallableCatalog::new();
        catalog.add(blob_line("llm", "weights", a));
        let mut prov = Provisioner::new(Arc::clone(&agent), host, catalog, Arc::new(source), 1.0).expect("provisioner");
        prov.register_runtime(Arc::new(PanicOnActivateRuntime { activations: Arc::new(AtomicU64::new(0)) }));
        let sink = Arc::new(mycelium::decision::DecisionSink::default());
        prov.with_decision_trace(Arc::clone(&sink));
        prov.supervise(CapFilter::new("llm", "weights"), 1);
        assert_eq!(prov.provision_round(), 1);
        for _ in 0..200 {
            if builds(&prov) == 0 && sink.snapshot().iter().any(|r| r.reason == "panicked") { break; }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert_eq!(builds(&prov), 0, "the reservation was not released after activate panicked");
        assert!(prov.hosted.is_poisoned(), "row 21 is poisoned by the panic (a precondition of this test)");
        let advertised = agent.kv().get(&format!("cap/{}/llm/weights", agent.node_id())).is_some();
        assert!(!advertised, "the panicked install was advertised");
        assert_eq!(prov.provision_round(), 1, "a later round starts through the poison");
        wait_live(&prov, 1).await;
        prov.shutdown();
        agent.shutdown().await;
    }

    /// A runtime that resolves after `delay` of tokio time (racing the deadline's own timer).
    struct DelayedRuntime { delay_us: Arc<AtomicU64> }
    #[async_trait::async_trait]
    impl ArtifactRuntime for DelayedRuntime {
        fn kind(&self) -> ArtifactKind { ArtifactKind::Blob }
        async fn install(&self, _e: InstallableEntry, _s: Arc<dyn ArtifactSource + Send + Sync>, _c: RuntimeCtx, _p: ProgressFn)
            -> Result<Box<dyn Installed>, crate::runtime::InstallError> {
            tokio::time::sleep(Duration::from_micros(self.delay_us.load(Ordering::SeqCst))).await;
            Ok(Box::new(NoopInstalled))
        }
    }

    /// ADV-3: the deadline firing as the install resolves — every token ends exactly once, a `deadline`
    /// never leaves a live entry, a `completed` always does.
    #[tokio::test(flavor = "multi_thread", worker_threads = 3)]
    async fn adv_deadline_racing_completion_ends_each_install_once() {
        let agent = live_agent().await;
        let host = Arc::new(WasmHost::new().expect("engine"));
        let mut source = InMemorySource::new();
        let a = source.insert(b"weights race".to_vec());
        let mut catalog = InstallableCatalog::new();
        catalog.add(blob_line("llm", "weights", a));
        let delay = Arc::new(AtomicU64::new(0));
        let mut prov = Provisioner::new(Arc::clone(&agent), host, catalog, Arc::new(source), 1.0).expect("provisioner");
        prov.register_runtime(Arc::new(DelayedRuntime { delay_us: Arc::clone(&delay) }));
        prov.set_install_deadline(Duration::from_millis(2));
        let sink = Arc::new(mycelium::decision::DecisionSink::default());
        prov.with_decision_trace(Arc::clone(&sink));
        prov.supervise(CapFilter::new("llm", "weights"), 1);
        let (mut completed, mut deadline) = (0, 0);
        for i in 0..60u64 {
            delay.store(1_000 + (i % 7) * 300, Ordering::SeqCst);
            for _ in 0..400 {
                if agent.capabilities().demand(&CapFilter::new("llm", "weights")).providers.is_empty() { break; }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            assert_eq!(prov.provision_round(), 1, "iteration {i}: the round starts an install");
            for _ in 0..2500 {
                if prov.installing_count() == 0 { break; }
                tokio::time::sleep(Duration::from_millis(2)).await;
            }
            assert_eq!(prov.installing_count(), 0, "iteration {i}: the install never ended");
            tokio::time::sleep(Duration::from_millis(20)).await; // well past the deadline
            match prov.hosted_count() {
                1 => { completed += 1; assert!(prov.withdraw(&a), "iteration {i}"); }
                0 => { deadline += 1; }
                n => panic!("iteration {i}: {n} live"),
            }
        }
        eprintln!("ADV-3: completed={completed} deadline={deadline}");
        prov.shutdown();
        agent.shutdown().await;
    }

    /// ADV-4 (ER5-F2, the other order): the stale install places its file **before** the newer one starts —
    /// it is held in its entry activation — so the newer install reuses the file; the stale one then lands
    /// superseded and its uninstall must leave the file.
    #[tokio::test(flavor = "multi_thread", worker_threads = 3)]
    async fn adv_a_stale_install_that_placed_first_leaves_the_file_a_newer_install_reused() {
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let place = std::env::temp_dir().join(format!("mycelium-adv-er5f2-{}-{}", std::process::id(), SEQ.fetch_add(1, Ordering::Relaxed)));
        let agent = live_agent().await;
        let host = Arc::new(WasmHost::new().expect("engine"));
        let mut source = InMemorySource::new();
        let id = source.insert(b"weights placed first by a stale install".to_vec());
        let (calls, open) = (Arc::new(AtomicU64::new(0)), Arc::new(std::sync::atomic::AtomicBool::new(false)));
        let runtime = {
            let (calls, open) = (Arc::clone(&calls), Arc::clone(&open));
            crate::runtime::BlobRuntime::new(&place).with_entry_activation(move |_, _, _| {
                if calls.fetch_add(1, Ordering::SeqCst) == 0 {
                    while !open.load(Ordering::SeqCst) { std::thread::sleep(Duration::from_millis(5)); }
                }
                Ok(None)
            })
        };
        let mut catalog = InstallableCatalog::new();
        catalog.add(InstallableEntry::new(Capability::new("llm", "weights"), id).with_kind(ArtifactKind::Blob));
        let mut prov = Provisioner::new(Arc::clone(&agent), host, catalog, Arc::new(source), 1.0).expect("provisioner");
        prov.register_runtime(Arc::new(runtime));
        let sink = Arc::new(mycelium::decision::DecisionSink::default());
        prov.with_decision_trace(Arc::clone(&sink));
        prov.supervise(CapFilter::new("llm", "weights"), 1);
        assert_eq!(prov.provision_round(), 1);
        for _ in 0..200 { if calls.load(Ordering::SeqCst) >= 1 { break; } tokio::time::sleep(Duration::from_millis(25)).await; }
        let placed = place.join(id.to_hex());
        assert!(placed.exists(), "the first install placed its file before its activation");
        assert!(prov.withdraw(&id), "withdrawn while its activation is held");
        assert_eq!(prov.provision_round(), 1, "reserved again");
        wait_live(&prov, 1).await;
        open.store(true, Ordering::SeqCst);
        for _ in 0..200 {
            if sink.snapshot().iter().any(|r| r.rule == "prov.install" && r.reason == "superseded") { break; }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        let still = placed.exists();
        prov.shutdown();
        agent.shutdown().await;
        std::fs::remove_dir_all(&place).ok();
        assert!(still, "the stale install removed the file the live install reused");
    }

    // ── SR4: characterisation tests of capability installation ───────────────────────────────────────────────────
    // `docs/plans/external-security-review-2026-12-17.md` §SR4, the audit of installation against five decisions. Each
    // test pins what today's code does, so a later row that changes it changes a pinned test in the open. Where a test
    // pins a gap the audit recorded, its doc names the row that holds the gap; none asserts a behaviour the code lacks.

    /// SR4 review, M3: wait on the installs' own resolution (`installs_resolved`, woken by each install task, bounded by
    /// the install deadline), then assert the settled state — no fixed window a slow compile can outlast.
    async fn sr4_settled(prov: &Provisioner, live: usize) {
        prov.installs_resolved().await;
        assert_eq!((prov.hosted_count(), prov.installing_count()), (live, 0), "every install resolved, {live} live");
    }

    async fn sr4_call(agent: &GossipAgent, ns: &str, name: &str, payload: &[u8]) -> bytes::Bytes {
        agent
            .service()
            .rpc_call(agent.node_id().clone(), crate::runtime::cap_invoke_kind(ns, name), payload.to_vec(), Duration::from_secs(10))
            .await
            .expect("the serve loop answers")
    }

    /// SR4, invariant 1: **unmet demand confers no installation authority.** A requirement is declared (demand is unsigned
    /// `req/`, which any member can write) and the catalogue holds only lines any member could gossip — one unsigned, one
    /// signed by a key this node does not trust: the demand pass installs nothing, round after round. The same demand
    /// installs at once when a trusted publisher's line for the same bytes arrives. Characterises the order in the demand
    /// pass: `provenance_ok` is read before the demand is (`provision_round`'s demand-driven loop).
    #[tokio::test]
    async fn demand_confers_no_installation_authority_only_a_trusted_signature_does() {
        let agent = live_agent().await;
        let host = Arc::new(WasmHost::new().expect("engine"));
        let trusted = PairKey::for_demo(71);
        let stranger = PairKey::for_demo(72);
        let mut source = InMemorySource::new();
        let id = source.insert(ECHO_COMPONENT.to_vec());
        let mut catalog = InstallableCatalog::new();
        catalog.add(InstallableEntry::new(Capability::new("text", "echo"), id));
        catalog.add(InstallableEntry::new(Capability::new("text", "echo"), id).signed_for_test(&stranger));
        let mut prov = Provisioner::new(Arc::clone(&agent), host, catalog.clone(), Arc::new(source), 1.0).expect("provisioner");
        trust_bound(&mut prov, vec![trusted.id()]);
        let _req = declare_and_await_demand(&agent, "text", "echo").await;
        for round in 0..3 {
            assert_eq!(prov.provision_round(), 0, "round {round}: demand alone started an install");
        }
        assert_eq!((prov.hosted_count(), prov.installing_count()), (0, 0), "nothing reserved or live");

        // Control: the trusted publisher's line for the same bytes, under the same demand, installs.
        catalog.add(InstallableEntry::new(Capability::new("text", "echo"), id).signed_for_test(&trusted));
        prov.refresh_catalog(catalog);
        assert_eq!(prov.provision_round(), 1, "the trusted line installs on the same demand");
        sr4_settled(&prov, 1).await;
        agent.shutdown().await;
    }

    /// SR4, authenticity: **a library `Provisioner` that never called `require_provenance` installs an unsigned line any
    /// member gossiped, on demand alone** — with no host policy attached and no profile requiring one (SR3 refuses the
    /// constructor under a profile that requires the `host.*` ids; a stem refuses an empty `trusted_publishers` unless
    /// `accept_unsigned`). The line is written to `installable/` as any member could and read back by
    /// `InstallableCatalog::from_kv`. Pins the library default that critique plan CR7 item 4 changes (§5 D13, decided:
    /// refuse unsigned lines by default) — that PR changes this pin in the open.
    #[tokio::test]
    async fn without_require_provenance_demand_installs_an_unsigned_gossiped_line() {
        let agent = live_agent().await;
        let host = Arc::new(WasmHost::new().expect("engine"));
        let mut source = InMemorySource::new();
        let id = source.insert(ECHO_COMPONENT.to_vec());
        let line = InstallableEntry::new(Capability::new("text", "echo"), id);
        let _ = crate::catalog::publish_installable(&agent.kv(), &line);
        assert!(agent.kv().get(&line.kv_key()).is_some(), "the unsigned line is in the store");
        let catalog = InstallableCatalog::from_kv(&agent.kv());
        assert_eq!(catalog.entries().len(), 1);
        let mut prov = Provisioner::new(Arc::clone(&agent), host, catalog, Arc::new(source), 1.0).expect("no profile: warned");
        let _req = declare_and_await_demand(&agent, "text", "echo").await;
        assert_eq!(prov.provision_round(), 1, "an unsigned line installs on demand when no provenance is required");
        sr4_settled(&prov, 1).await;
        agent.shutdown().await;
    }

    /// SR4, authorisation by namespace — **reworked by SR5, then flipped by #1060, in the open.** SR4 pinned that any
    /// trusted publisher may provide any `(ns, name)`. SR5 (2.44.0) bound a publisher to the namespaces it may provide
    /// and let a key with **no** binding keep the old reading, counted (§240); this release refuses it (§243): an
    /// unbound key has promised no namespace here, so the node accepts its lines nowhere. Two trusted keys, neither
    /// bound, each sign a line providing `text/echo` — **refused `namespace_not_bound` at every door**: the presence pass
    /// and the demand pass install nothing and trace the reason, a stem's staging pulls neither line's bytes, the
    /// gateway's publish route answers 403 by the same name and writes nothing, and the hand-wired chooser
    /// (`resolve_bound`) chooses nothing. Counted as `namespace_not_bound` and, as
    /// an unbound key's, `unbound_refused` (`mycelium_artifact_publisher_unbound_total{at}`). The control: the same
    /// catalogue with the first key bound to `text` installs its line. (Was
    /// `an_unbound_trusted_publisher_still_installs_this_release_and_is_counted`.) Seen failing first per door with
    /// `PublisherStanding::refuses` planted to read only `NotBound` (each door then admitted the unbound key's line).
    #[tokio::test]
    async fn an_unbound_trusted_publisher_is_refused_at_every_door() {
        let (catalog, source, trusted, first_bytes, second_bytes, _) = sr5_two_publishers_of_one_name();
        let source = Arc::new(source);
        let filter = CapFilter::new("text", "echo");
        let refused = |sink: &mycelium::decision::DecisionSink, rule: &str| {
            sink.snapshot().iter().any(|r| r.rule == rule && r.reason == "namespace_not_bound" && r.target.as_deref() == Some("text/echo"))
        };

        // The presence pass: a floor on text/echo, no key bound.
        let agent = live_agent().await;
        let mut prov = Provisioner::new(Arc::clone(&agent), Arc::new(WasmHost::new().expect("engine")), catalog.clone(), source.clone(), 1.0).expect("provisioner");
        let sink = Arc::new(mycelium::decision::DecisionSink::default());
        prov.with_decision_trace(Arc::clone(&sink));
        prov.require_provenance(trusted.clone()).expect("before the first round");
        prov.supervise(filter.clone(), 1);
        assert_eq!(prov.provision_round(), 0, "the presence pass installed an unbound key's line");
        assert!(refused(&sink, "prov.presence_floor"), "traced namespace_not_bound at the presence pass");
        assert_eq!(prov.binding_counts(), counts(2, 0, 2),
            "both lines refused, each counted as an unbound key's");
        // The stem's staging reads the same refusal: neither line's bytes are pulled.
        for line in catalog.entries() {
            assert!(prov.refused_by_binding(line), "staging would pull an unbound key's line");
        }
        sr4_settled(&prov, 0).await;
        agent.shutdown().await;

        // The demand pass: text/echo asked for, no key bound.
        let agent = live_agent().await;
        let mut prov = Provisioner::new(Arc::clone(&agent), Arc::new(WasmHost::new().expect("engine")), catalog.clone(), source.clone(), 1.0).expect("provisioner");
        let sink = Arc::new(mycelium::decision::DecisionSink::default());
        prov.with_decision_trace(Arc::clone(&sink));
        prov.require_provenance(trusted.clone()).expect("before the first round");
        let _req = declare_and_await_demand(&agent, "text", "echo").await;
        assert_eq!(prov.provision_round(), 0, "the demand pass installed an unbound key's line");
        assert!(refused(&sink, "prov.demand_response"), "traced namespace_not_bound at the demand pass");
        assert!(prov.binding_counts().unbound_refused >= 1, "counted: {:?}", prov.binding_counts());
        sr4_settled(&prov, 0).await;
        agent.shutdown().await;

        // The control: the first key bound to `text` — its line installs on the same catalogue.
        let agent = live_agent().await;
        let mut prov = Provisioner::new(Arc::clone(&agent), Arc::new(WasmHost::new().expect("engine")), catalog.clone(), source.clone(), 1.0).expect("provisioner");
        prov.require_provenance(trusted.clone()).expect("before the first round");
        prov.bind_publishers(sr5_bind(&[(trusted[0], &["text"])])).expect("before the first round");
        prov.supervise(filter.clone(), 1);
        assert_eq!(prov.provision_round(), 1, "a bound key's line installs");
        sr4_settled(&prov, 1).await;
        assert!(prov.is_hosted(&first_bytes) && !prov.is_hosted(&second_bytes), "the bound key's line, not the unbound one's");
        agent.shutdown().await;

        // The hand-wired chooser: no binding chooses nothing.
        assert_eq!(catalog.resolve_bound(&filter, &trusted, &PublisherBindings::new(), &[], None), None, "resolve_bound chose an unbound key's line");

        // The gateway's publish route: 403 namespace_not_bound, nothing written.
        #[cfg(feature = "gateway")]
        {
            let agent = live_agent().await;
            for line in catalog.entries() {
                let (status, body) = crate::gateway::publish_for_test(&agent, trusted.clone(), PublisherBindings::new(), line).await;
                assert_eq!(status.as_u16(), 403, "the route admitted an unbound key's line: {body}");
                assert_eq!(body["error"], "namespace_not_bound", "{body}");
                assert!(body["detail"].as_str().is_some_and(|d| d.contains("no binding")), "says the key is bound nowhere: {body}");
                assert!(agent.kv().get(&line.kv_key()).is_none(), "nothing written");
            }
            agent.shutdown().await;
        }
    }

    /// Two trusted keys, each signing a line for `text/echo` with different bytes; the
    /// second's states no size, so by the ranking it is the cheaper. Returns the catalogue, its source, the
    /// trusted list `[first, second]`, the two artifact ids and the two keys.
    fn sr5_two_publishers_of_one_name()
        -> (InstallableCatalog, InMemorySource, Vec<KeyId>, ArtifactId, ArtifactId, [PairKey; 2]) {
        const SPIN_COMPONENT: &[u8] = include_bytes!("../tests/fixtures/spin_component.wasm");
        let first = PairKey::for_demo(73);
        let second = PairKey::for_demo(74);
        let mut source = InMemorySource::new();
        let first_bytes = source.insert(ECHO_COMPONENT.to_vec());
        let second_bytes = source.insert(SPIN_COMPONENT.to_vec());
        let firsts = InstallableEntry::new(Capability::new("text", "echo"), first_bytes).with_cost(ECHO_COMPONENT.len() as u64, 0).signed_for_test(&first);
        let seconds = InstallableEntry::new(Capability::new("text", "echo"), second_bytes).signed_for_test(&second);
        let trusted = vec![first.id(), second.id()];
        // The second's line first in the catalogue, so the demand pass (which takes lines in catalogue order) reaches it
        // first: the order of the catalogue decides nothing either.
        let mut catalog = InstallableCatalog::new();
        catalog.add(seconds);
        catalog.add(firsts);
        (catalog, source, trusted, first_bytes, second_bytes, [first, second])
    }

    /// `require_provenance(keys)` and (#1060) each key bound to `text` and `tool`, the namespaces these tests' lines
    /// provide: a trusted key no binding names provides nothing (`deprecations.md` §243).
    fn trust_bound(prov: &mut Provisioner, keys: Vec<KeyId>) {
        let bindings = sr5_bind(&keys.iter().map(|k| (*k, &["text", "tool"][..])).collect::<Vec<_>>());
        prov.require_provenance(keys).expect("before the first round");
        prov.bind_publishers(bindings).expect("before the first round");
    }

    /// SR5's counts as `binding_counts` reads them.
    fn counts(unbound_refused: u64, contested: u64, namespace_not_bound: u64) -> BindingCounts {
        BindingCounts { unbound_refused, contested, namespace_not_bound }
    }

    fn sr5_bind(pairs: &[(KeyId, &[&str])]) -> PublisherBindings {
        let mut b = PublisherBindings::new();
        for (key, patterns) in pairs {
            let parsed = patterns.iter().map(|p| mycelium::capability::NamespacePattern::parse(p).expect("a pattern")).collect();
            b.bind(*key, parsed).expect("bound once");
        }
        b
    }

    /// SR5 (decision 4): **where two bound keys hold lines for one name, the node installs the line of the key that
    /// comes first in the trusted list and counts the other as `contested`** — whatever sizes the lines state. Both keys bound to `text`; the second's line is the
    /// cheaper. Trusted
    /// `[first, second]`: the first's bytes install, at the presence pass and the demand pass alike (two nodes), and the
    /// second's line is counted contested and traced. The order is the decider: trusted `[second, first]` installs the
    /// second's. An unbound key earlier in the list takes nothing from a bound one: its line is refused (#1060). And the hand-wired
    /// chooser agrees (`InstallableCatalog::resolve_bound`). Seen failing first with `PublisherBindings::first_bound`
    /// planted to `None` (no key holds a name): the second publisher's bytes installed on the hint.
    #[tokio::test]
    async fn two_bound_publishers_for_one_name_install_the_first_in_trusted_order_and_count_the_other() {
        let (catalog, source, trusted, first_bytes, second_bytes, [first, second]) = sr5_two_publishers_of_one_name();
        let both = sr5_bind(&[(trusted[0], &["text"]), (trusted[1], &["text"])]);
        let source = Arc::new(source);
        let filter = CapFilter::new("text", "echo");

        // The presence pass, trusted [first, second]: the first's bytes, the second's line contested.
        let agent = live_agent().await;
        let mut prov = Provisioner::new(Arc::clone(&agent), Arc::new(WasmHost::new().expect("engine")), catalog.clone(), source.clone(), 1.0).expect("provisioner");
        let sink = Arc::new(mycelium::decision::DecisionSink::default());
        prov.with_decision_trace(Arc::clone(&sink));
        prov.require_provenance(trusted.clone()).expect("before the first round");
        prov.bind_publishers(both.clone()).expect("before the first round");
        prov.supervise(filter.clone(), 1);
        assert_eq!(prov.provision_round(), 1);
        sr4_settled(&prov, 1).await;
        assert!(prov.is_hosted(&first_bytes), "the first key in the trusted list holds text/echo");
        assert!(!prov.is_hosted(&second_bytes), "the second's cheaper hint chooses nothing");
        assert_eq!(prov.binding_counts(), counts(0, 1, 0));
        agent.shutdown().await;

        // The demand pass, the same lists: the same answer.
        let agent = live_agent().await;
        let mut prov = Provisioner::new(Arc::clone(&agent), Arc::new(WasmHost::new().expect("engine")), catalog.clone(), source.clone(), 1.0).expect("provisioner");
        let sink = Arc::new(mycelium::decision::DecisionSink::default());
        prov.with_decision_trace(Arc::clone(&sink));
        prov.require_provenance(trusted.clone()).expect("before the first round");
        prov.bind_publishers(both.clone()).expect("before the first round");
        let _req = declare_and_await_demand(&agent, "text", "echo").await;
        assert_eq!(prov.provision_round(), 1);
        sr4_settled(&prov, 1).await;
        assert!(prov.is_hosted(&first_bytes) && !prov.is_hosted(&second_bytes), "the demand pass reads the same holder");
        assert!(sink.snapshot().iter().any(|r| r.rule == "prov.demand_response" && r.reason == "contested"), "the other line is traced contested");
        assert_eq!(prov.binding_counts().contested, 1);
        agent.shutdown().await;

        // The order decides: trusted [second, first] installs the second's.
        let reversed = vec![trusted[1], trusted[0]];
        let agent = live_agent().await;
        let mut prov = Provisioner::new(Arc::clone(&agent), Arc::new(WasmHost::new().expect("engine")), catalog.clone(), source.clone(), 1.0).expect("provisioner");
        prov.require_provenance(reversed.clone()).expect("before the first round");
        prov.bind_publishers(both.clone()).expect("before the first round");
        prov.supervise(filter.clone(), 1);
        assert_eq!(prov.provision_round(), 1);
        sr4_settled(&prov, 1).await;
        assert!(prov.is_hosted(&second_bytes) && !prov.is_hosted(&first_bytes), "the trusted list's order, not the hint, decides");
        agent.shutdown().await;

        // Only the second key bound: the first, earlier in the list but unbound, is refused `namespace_not_bound`
        // (#1060, §243; in 2.44.0 its line was contested) and the bound key's line installs.
        let second_only = sr5_bind(&[(trusted[1], &["text"])]);
        let agent = live_agent().await;
        let mut prov = Provisioner::new(Arc::clone(&agent), Arc::new(WasmHost::new().expect("engine")), catalog.clone(), source.clone(), 1.0).expect("provisioner");
        prov.require_provenance(trusted.clone()).expect("before the first round");
        prov.bind_publishers(second_only.clone()).expect("before the first round");
        prov.supervise(filter.clone(), 1);
        assert_eq!(prov.provision_round(), 1);
        sr4_settled(&prov, 1).await;
        assert!(prov.is_hosted(&second_bytes), "the bound key holds the name");
        assert_eq!(prov.binding_counts(), counts(1, 0, 1), "the unbound key's line is refused");
        agent.shutdown().await;

        // The hand-wired chooser reads the same rule.
        assert_eq!(catalog.resolve_bound(&filter, &trusted, &both, &[], None).map(|e| e.artifact), Some(first_bytes));
        assert_eq!(catalog.resolve_bound(&filter, &reversed, &both, &[], None).map(|e| e.artifact), Some(second_bytes));
        assert_eq!(catalog.resolve_bound(&filter, &trusted, &second_only, &[], None).map(|e| e.artifact), Some(second_bytes));
        let _ = (first, second);
    }

    /// SR5 review round 1: one node holding `text/echo` from the **second** bound key (the first key's line had not
    /// arrived), then the first key's line arriving, under an unmet floor of two (so the presence pass acts each round).
    /// Returns the provisioner after three rounds with both lines, and the two artifact ids.
    async fn sr5_held_by_the_second_key(agent: &Arc<GossipAgent>) -> (Provisioner, ArtifactId, ArtifactId) {
        let (catalog, source, trusted, first_bytes, second_bytes, _) = sr5_two_publishers_of_one_name();
        let both = sr5_bind(&[(trusted[0], &["text"]), (trusted[1], &["text"])]);
        let mut only_second = InstallableCatalog::new();
        for e in catalog.entries().iter().filter(|e| e.artifact == second_bytes) {
            only_second.add(e.clone());
        }
        let mut prov = Provisioner::new(Arc::clone(agent), Arc::new(WasmHost::new().expect("engine")), only_second, Arc::new(source), 1.0)
            .expect("provisioner");
        prov.require_provenance(trusted).expect("before the first round");
        prov.bind_publishers(both).expect("before the first round");
        prov.supervise(CapFilter::new("text", "echo"), 2);
        assert_eq!(prov.provision_round(), 1, "the only line, the second key's, installs");
        sr4_settled(&prov, 1).await;
        prov.refresh_catalog(catalog);
        for round in 0..3 {
            assert_eq!(prov.provision_round(), 0, "round {round}: nothing more starts while the name is held");
        }
        sr4_settled(&prov, 1).await;
        (prov, first_bytes, second_bytes)
    }

    /// SR5 review round 1, M1 — **the contest decides which key's line a node installs; a held install stays.** A node
    /// that installed the second bound key's line before the first key's line arrived keeps it: the name is held
    /// (`name_held`), so neither pass starts the first key's line, and nothing withdraws the second's. Converging an
    /// already-held name to the first key is *not built* (a catalogue change does not stop a running install, D9; a
    /// member that tombstones and restores the first key's line must not be able to force reinstalls). Seen failing
    /// first with `name_holder` planted to report no holder (round 0 started the first key's line beside it).
    #[tokio::test]
    async fn a_name_held_from_a_later_bound_key_is_kept_when_the_first_keys_line_arrives() {
        let agent = live_agent().await;
        let (prov, first_bytes, second_bytes) = sr5_held_by_the_second_key(&agent).await;
        assert!(prov.is_hosted(&second_bytes), "the held install stays");
        assert!(!prov.is_hosted(&first_bytes), "the first key's line is not installed beside it or in its place");
        agent.shutdown().await;
    }

    /// SR5 review round 1, M2: **a node that already holds the name counts no contest**, though its floor is unmet and
    /// the presence pass reads the name every round — `contested` and `namespace_not_bound` are counted only where the
    /// floor would otherwise start an install, as on the demand pass. Seen failing first with the binding filter read
    /// before the name-held check, as it was (`contested` counted 3, once a round).
    #[tokio::test]
    async fn a_node_holding_a_name_counts_no_contest_while_its_floor_is_unmet() {
        let agent = live_agent().await;
        let (prov, _, _) = sr5_held_by_the_second_key(&agent).await;
        assert_eq!(prov.binding_counts(), counts(0, 0, 0),
            "nothing counted on a node that would not act");
        agent.shutdown().await;
    }

    /// SR5: **a line whose signer is bound, but not to the line's namespace or name, is refused by name
    /// (`namespace_not_bound`), counted and traced, at the demand pass, the presence pass and the gateway's publish
    /// route** — and the stem's staging does not pull it. One trusted key, bound to `text/echo` only (the `ns/name`
    /// grain). It signs three lines: `text/echo` (bound: installs, the control), `text/upper` (same namespace, another
    /// name) and `route/plan` (another namespace). Demand for `text/upper` installs nothing; a floor on `route/plan`
    /// installs nothing; the route answers 403 for both and 200 for `text/echo`. Seen failing first with
    /// `PublisherBindings::standing` planted to read a bound key as unbound: `text/upper` installed on demand.
    #[tokio::test]
    async fn a_publisher_not_bound_to_a_namespace_is_refused_at_both_passes_and_the_route() {
        let key = PairKey::for_demo(75);
        let trusted = vec![key.id()];
        let bindings = sr5_bind(&[(trusted[0], &["text/echo"])]);
        let mut source = InMemorySource::new();
        let id = source.insert(ECHO_COMPONENT.to_vec());
        let line = |ns: &str, name: &str| InstallableEntry::new(Capability::new(ns, name), id).signed_for_test(&key);
        let (echo, upper, plan) = (line("text", "echo"), line("text", "upper"), line("route", "plan"));
        let mut catalog = InstallableCatalog::new();
        for l in [&upper, &plan, &echo] {
            catalog.add(l.clone());
        }
        let source = Arc::new(source);

        // The demand pass: text/upper is asked for and refused; text/echo is asked for and installs.
        let agent = live_agent().await;
        let mut prov = Provisioner::new(Arc::clone(&agent), Arc::new(WasmHost::new().expect("engine")), catalog.clone(), source.clone(), 1.0).expect("provisioner");
        let sink = Arc::new(mycelium::decision::DecisionSink::default());
        prov.with_decision_trace(Arc::clone(&sink));
        prov.require_provenance(trusted.clone()).expect("before the first round");
        prov.bind_publishers(bindings.clone()).expect("before the first round");
        let _upper = declare_and_await_demand(&agent, "text", "upper").await;
        for round in 0..2 {
            assert_eq!(prov.provision_round(), 0, "round {round}: a line outside its signer's binding started an install");
        }
        let refused = |rule: &str, target: &str| sink.snapshot().iter().any(|r| r.rule == rule && r.reason == "namespace_not_bound" && r.target.as_deref() == Some(target));
        assert!(refused("prov.demand_response", "text/upper"), "traced by name at the demand pass");
        assert!(prov.binding_counts().namespace_not_bound >= 2, "counted: {:?}", prov.binding_counts());
        let _echo = declare_and_await_demand(&agent, "text", "echo").await;
        assert_eq!(prov.provision_round(), 1, "the bound name installs on the same node (the control)");
        sr4_settled(&prov, 1).await;
        agent.shutdown().await;

        // The presence pass: a floor on route/plan, a namespace the key is not bound to.
        let agent = live_agent().await;
        let mut prov = Provisioner::new(Arc::clone(&agent), Arc::new(WasmHost::new().expect("engine")), catalog.clone(), source.clone(), 1.0).expect("provisioner");
        let sink = Arc::new(mycelium::decision::DecisionSink::default());
        prov.with_decision_trace(Arc::clone(&sink));
        prov.require_provenance(trusted.clone()).expect("before the first round");
        prov.bind_publishers(bindings.clone()).expect("before the first round");
        prov.supervise(CapFilter::new("route", "plan"), 1);
        for round in 0..2 {
            assert_eq!(prov.provision_round(), 0, "round {round}: the floor installed a line outside its signer's binding");
        }
        let refused = |rule: &str, target: &str| sink.snapshot().iter().any(|r| r.rule == rule && r.reason == "namespace_not_bound" && r.target.as_deref() == Some(target));
        assert!(refused("prov.presence_floor", "route/plan"), "traced by name at the presence pass");
        assert_eq!(prov.binding_counts().namespace_not_bound, 2, "counted once a round");
        assert!(prov.refused_by_binding(&plan) && prov.refused_by_binding(&upper) && !prov.refused_by_binding(&echo),
            "the stem's staging reads the same refusal");
        sr4_settled(&prov, 0).await;
        agent.shutdown().await;

        // The gateway's publish route: 403 by name for both, 200 for the bound name.
        #[cfg(feature = "gateway")]
        {
            let agent = live_agent().await;
            for (l, want) in [(&upper, 403), (&plan, 403), (&echo, 200)] {
                let (status, body) = crate::gateway::publish_for_test(&agent, trusted.clone(), bindings.clone(), l).await;
                assert_eq!(status.as_u16(), want, "{}/{}: {body}", l.provides.namespace, l.provides.name);
                if want == 403 {
                    assert_eq!(body["error"], "namespace_not_bound", "{body}");
                    assert!(body["detail"].as_str().is_some_and(|d| d.contains("text/echo")), "names the binding: {body}");
                    assert!(agent.kv().get(&l.kv_key()).is_none(), "nothing written");
                }
            }
            agent.shutdown().await;
        }
    }

    /// SR4, authorisation by namespace — **flipped by SR9, in the open.** SR4 pinned that a line in the `schedule`
    /// namespace, closed to every publisher only where it is advertised, passed eligibility, installed and answered a
    /// direct call on `cap.invoke/schedule/…` while no `cap/` entry resolved. SR9 closes the namespace at eligibility:
    /// the line is refused `reserved_namespace`, nothing is reserved or live, and `cap.invoke/schedule/nightly` has no
    /// serve loop here. (Was `a_line_in_a_namespace_closed_only_at_advertise_installs_and_serves_unadvertised`.)
    #[tokio::test]
    async fn a_line_in_a_namespace_closed_at_advertise_is_refused_at_eligibility_and_never_served() {
        let agent = live_agent().await;
        let host = Arc::new(WasmHost::new().expect("engine"));
        let mut source = InMemorySource::new();
        let id = source.insert(ECHO_COMPONENT.to_vec());
        let mut catalog = InstallableCatalog::new();
        let line = InstallableEntry::new(Capability::new("schedule", "nightly"), id);
        catalog.add(line.clone());
        let mut prov = Provisioner::new(Arc::clone(&agent), host, catalog, Arc::new(source), 1.0).expect("provisioner");
        assert_eq!(prov.eligibility(&line), Err("reserved_namespace"), "the closed namespace is read at eligibility");
        prov.supervise(CapFilter::new("schedule", "nightly"), 1);
        for round in 0..3 {
            assert_eq!(prov.provision_round(), 0, "round {round}: a line in `schedule` started an install");
        }
        sr4_settled(&prov, 0).await;
        assert!(!prov.is_hosted(&id), "nothing is hosted for schedule/nightly");
        let call = agent.service().rpc_call(agent.node_id().clone(), crate::runtime::cap_invoke_kind("schedule", "nightly"),
            b"served".to_vec(), Duration::from_millis(500)).await;
        assert!(call.is_err(), "no serve loop answers cap.invoke/schedule/nightly: {call:?}");
        assert!(agent.capabilities().resolve(&CapFilter::new("schedule", "nightly")).is_empty(), "and nothing is advertised");
        agent.shutdown().await;
    }

    /// SR9: **no catalogue line speaks in a namespace the substrate reads as its own** — `llm-meta`, `schedule`,
    /// `prov-shed`, `artifact`, `locality` (`mycelium::capability::SUBSTRATE_NAMESPACES`) — whoever signed it. Each line
    /// here is signed by a publisher this node trusts and is both demanded and under a presence floor; each is refused at
    /// eligibility as `reserved_namespace` on both passes, counted (`ineligible_skips`) and traced (`prov.eligible`), and
    /// nothing installs. Control: the same publisher's line for the same bytes in `text` installs. Seen failing first:
    /// before SR9 the `schedule`, `prov-shed`, `artifact` and `locality` lines were eligible and installed.
    #[tokio::test]
    async fn a_substrate_namespace_is_refused_at_eligibility() {
        const NAMESPACES: [&str; 5] = ["llm-meta", "schedule", "prov-shed", "artifact", "locality"];
        assert_eq!(mycelium::capability::SUBSTRATE_NAMESPACES, NAMESPACES, "the one list is the one this test covers");
        assert!(mycelium::capability::is_substrate_namespace(SHED_NS), "the shed marks' namespace is in the list");
        assert!(mycelium::capability::is_substrate_namespace(crate::librarian::LIBRARIAN_NS), "the librarian's is in the list");
        let agent = live_agent().await;
        let host = Arc::new(WasmHost::new().expect("engine"));
        let publisher = PairKey::for_demo(77);
        let mut source = InMemorySource::new();
        let id = source.insert(ECHO_COMPONENT.to_vec());
        let mut catalog = InstallableCatalog::new();
        let mut demands = Vec::new();
        for ns in NAMESPACES {
            catalog.add(InstallableEntry::new(Capability::new(ns, "x"), id).signed_for_test(&publisher));
            demands.push(declare_and_await_demand(&agent, ns, "x").await);
        }
        let mut prov = Provisioner::new(Arc::clone(&agent), host, catalog.clone(), Arc::new(source), 1.0).expect("provisioner");
        trust_bound(&mut prov, vec![publisher.id()]);
        let sink = Arc::new(DecisionSink::default());
        prov.with_decision_trace(Arc::clone(&sink));
        for ns in NAMESPACES {
            prov.supervise(CapFilter::new(ns, "x"), 1);
        }
        for entry in catalog.entries() {
            assert_eq!(prov.eligibility(entry), Err("reserved_namespace"), "{}", entry.provides.namespace);
        }
        let before = prov.ineligible_skips();
        assert_eq!(prov.provision_round(), 0, "a line in a substrate namespace started an install");
        assert_eq!(prov.ineligible_skips() - before, 2 * NAMESPACES.len() as u64, "counted on the demand and the presence pass");
        sr4_settled(&prov, 0).await;
        let records = sink.snapshot();
        for ns in NAMESPACES {
            let target = format!("{ns}/x");
            let refused = records.iter()
                .filter(|r| r.rule == "prov.eligible" && r.reason == "reserved_namespace" && r.target.as_deref() == Some(target.as_str()))
                .count();
            assert_eq!(refused, 2, "{target}: traced on both passes, {records:?}");
        }

        // Control: the same publisher, the same bytes, a namespace the substrate does not read — installs.
        catalog.add(InstallableEntry::new(Capability::new("text", "echo"), id).signed_for_test(&publisher));
        prov.refresh_catalog(catalog);
        prov.supervise(CapFilter::new("text", "echo"), 1);
        assert_eq!(prov.provision_round(), 1, "the control line installs");
        sr4_settled(&prov, 1).await;
        drop(demands);

        // Eligibility only: the substrate's own advertisements in these namespaces still go out through the public
        // door they use — the librarian's `artifact/librarian` (`spawn_librarian`), a stem's `prov-shed` mark (the
        // presence pass) and a served model's `llm-meta` ad (`mycelium_reason::serve_model`).
        let ads = [
            Capability::new(crate::librarian::LIBRARIAN_NS, crate::librarian::LIBRARIAN_NAME),
            Capability::new(SHED_NS, "text:echo:0"),
            Capability::new("llm-meta", "m"),
        ];
        let _regs: Vec<_> = ads.iter()
            .map(|c| agent.capabilities().advertise_capability(c.clone(), ADVERTISE_INTERVAL))
            .collect();
        for c in &ads {
            let filter = CapFilter::new(c.namespace.clone(), c.name.clone());
            let mut resolved = false;
            for _ in 0..200 {
                if !agent.capabilities().resolve(&filter).is_empty() {
                    resolved = true;
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            assert!(resolved, "{filter} is still advertised: SR9 closes eligibility, not the advertise door");
        }
        agent.shutdown().await;
    }

    /// SR9 review round 1, M1: **a catalogue line claiming a plumbing mark is refused at eligibility** — a role the fleet
    /// elects (`tuple/orders.primary`, `blackboard/x.curator`), a provisioning tier (`text/loading`), the reason blob
    /// cache — `mycelium::capability::is_plumbing_capability`, the list the A2A card reads. Each is a node's promise about
    /// its own role, written by its own loop; a trusted publisher's line must not make it for the installing node.
    /// Refused `reserved_namespace` on both passes, counted and traced; nothing installs. Seen failing first: before M1
    /// the first four lines were eligible.
    #[tokio::test]
    async fn a_line_claiming_a_plumbing_mark_is_refused_at_eligibility() {
        const MARKS: [(&str, &str); 5] = [("tuple", "orders.primary"), ("tuple", "orders.store"), ("blackboard", "x.curator"), ("text", "loading"), ("reason", "blob-cache")];
        let agent = live_agent().await;
        let host = Arc::new(WasmHost::new().expect("engine"));
        let publisher = PairKey::for_demo(78);
        let mut source = InMemorySource::new();
        let id = source.insert(ECHO_COMPONENT.to_vec());
        let mut catalog = InstallableCatalog::new();
        let mut demands = Vec::new();
        for (ns, name) in MARKS {
            catalog.add(InstallableEntry::new(Capability::new(ns, name), id).signed_for_test(&publisher));
            demands.push(declare_and_await_demand(&agent, ns, name).await);
        }
        let mut prov = Provisioner::new(Arc::clone(&agent), host, catalog.clone(), Arc::new(source), 1.0).expect("provisioner");
        trust_bound(&mut prov, vec![publisher.id()]);
        let sink = Arc::new(DecisionSink::default());
        prov.with_decision_trace(Arc::clone(&sink));
        for (ns, name) in MARKS {
            prov.supervise(CapFilter::new(ns, name), 1);
        }
        for entry in catalog.entries() {
            assert_eq!(prov.eligibility(entry), Err("reserved_namespace"), "{}/{}", entry.provides.namespace, entry.provides.name);
        }
        let before = prov.ineligible_skips();
        assert_eq!(prov.provision_round(), 0, "a line claiming a plumbing mark started an install");
        assert_eq!(prov.ineligible_skips() - before, 2 * MARKS.len() as u64, "counted on the demand and the presence pass");
        sr4_settled(&prov, 0).await;
        let records = sink.snapshot();
        for (ns, name) in MARKS {
            let target = format!("{ns}/{name}");
            let refused = records.iter()
                .filter(|r| r.rule == "prov.eligible" && r.reason == "reserved_namespace" && r.target.as_deref() == Some(target.as_str()))
                .count();
            assert_eq!(refused, 2, "{target}: traced on both passes, {records:?}");
        }
        drop(demands);
        agent.shutdown().await;
    }

    /// SR4's lifecycle pin, reworked by SR7: **a trust list cannot be narrowed under a live install.** SR4 pinned the gap
    /// — `require_provenance` called again with the publisher removed took effect, and the install it no longer admitted
    /// stayed live and serving, since a round reads provenance for new installs only. Under SR7 that second call is
    /// refused by name after the first round and the list is unchanged, so what is hosted and what the list admits agree;
    /// a change of list is a restart, which re-decides (`a_provisioner_started_again_re_decides_against_its_own_trust_list`).
    /// The install still stands and serves: SR7 adds no withdrawal (option (a), not chosen).
    #[tokio::test]
    async fn a_trust_list_cannot_be_narrowed_under_a_live_install() {
        let agent = live_agent().await;
        let host = Arc::new(WasmHost::new().expect("engine"));
        let publisher = PairKey::for_demo(75);
        let other = PairKey::for_demo(76);
        let mut source = InMemorySource::new();
        let id = source.insert(ECHO_COMPONENT.to_vec());
        let mut catalog = InstallableCatalog::new();
        catalog.add(InstallableEntry::new(Capability::new("text", "echo"), id).signed_for_test(&publisher));
        let mut prov = Provisioner::new(Arc::clone(&agent), host, catalog, Arc::new(source), 1.0).expect("provisioner");
        trust_bound(&mut prov, vec![publisher.id()]);
        prov.supervise(CapFilter::new("text", "echo"), 1);
        assert_eq!(prov.provision_round(), 1);
        sr4_settled(&prov, 1).await;

        let refused = prov.require_provenance(vec![other.id()]);
        assert_eq!(refused, Err(TrustListError::FixedAfterFirstRound { setter: "require_provenance" }), "the narrowing is refused");
        assert_eq!(prov.trusted_publishers, vec![publisher.id()], "the list is the one the round ran under");
        for _ in 0..3 {
            prov.provision_round();
        }
        assert_eq!(prov.hosted_count(), 1, "the install its unchanged list admits is still hosted");
        assert_eq!(sr4_call(&agent, "text", "echo", b"still").await.as_ref(), b"still", "and still serves");
        agent.shutdown().await;
    }

    /// SR7: **`require_provenance` after the provisioner's first round is refused by name** — `fixed_after_first_round`,
    /// the setter named in the message — and the list it holds is unchanged; a second call is refused the same way.
    /// Seen failing first: with the check planted out the call was accepted and replaced the list.
    #[tokio::test]
    async fn require_provenance_after_the_first_round_is_refused_by_name() {
        let agent = live_agent().await;
        let host = Arc::new(WasmHost::new().expect("engine"));
        let mut prov = Provisioner::new(Arc::clone(&agent), host, InstallableCatalog::new(), Arc::new(InMemorySource::new()), 1.0)
            .expect("provisioner");
        prov.require_provenance(vec![KeyId::from_bytes([1; 32])]).expect("before the first round");
        assert_eq!(prov.provision_round(), 0);
        for attempt in 0..2 {
            let err = prov.require_provenance(vec![KeyId::from_bytes([2; 32])]).expect_err("a call after the first round");
            assert_eq!(err, TrustListError::FixedAfterFirstRound { setter: "require_provenance" }, "attempt {attempt}");
            assert_eq!(err.reason(), "fixed_after_first_round");
            let said = err.to_string();
            assert!(said.contains("require_provenance") && said.contains("fixed_after_first_round") && said.contains("restart"), "{said}");
            assert_eq!(prov.trusted_publishers, vec![KeyId::from_bytes([1; 32])], "attempt {attempt}: the list is unchanged");
        }
        agent.shutdown().await;
    }

    /// SR7: **`require_reviewers` after the provisioner's first round is refused by name**, as `require_provenance` is,
    /// and the reviewer list is unchanged — a promoted proposal is not re-decided in process either. Seen failing first:
    /// with the check planted out the call was accepted and replaced the list.
    #[tokio::test]
    async fn require_reviewers_after_the_first_round_is_refused_by_name() {
        let agent = live_agent().await;
        let host = Arc::new(WasmHost::new().expect("engine"));
        let mut prov = Provisioner::new(Arc::clone(&agent), host, InstallableCatalog::new(), Arc::new(InMemorySource::new()), 1.0)
            .expect("provisioner");
        prov.require_reviewers(vec![KeyId::from_bytes([3; 32])]).expect("before the first round");
        assert_eq!(prov.provision_round(), 0);
        let err = prov.require_reviewers(Vec::new()).expect_err("a call after the first round");
        assert_eq!(err, TrustListError::FixedAfterFirstRound { setter: "require_reviewers" });
        assert_eq!(err.reason(), "fixed_after_first_round");
        assert!(err.to_string().contains("require_reviewers"), "{err}");
        assert_eq!(prov.trusted_reviewers, vec![KeyId::from_bytes([3; 32])], "the list is unchanged");
        // The two lists are fixed together: the first round closes both, whichever was set.
        assert_eq!(
            prov.require_provenance(vec![KeyId::from_bytes([4; 32])]),
            Err(TrustListError::FixedAfterFirstRound { setter: "require_provenance" })
        );
        // SR5 (review round 1, L1): and the publisher bindings with them.
        assert_eq!(
            prov.bind_publishers(PublisherBindings::new()),
            Err(TrustListError::FixedAfterFirstRound { setter: "bind_publishers" })
        );
        agent.shutdown().await;
    }

    /// SR7: **before the first round both setters are accepted, and a later call replaces the list** — the window the
    /// stem and every embedder configure in.
    #[tokio::test]
    async fn trust_lists_set_before_the_first_round_are_accepted_and_replaced() {
        let agent = live_agent().await;
        let host = Arc::new(WasmHost::new().expect("engine"));
        let mut prov = Provisioner::new(Arc::clone(&agent), host, InstallableCatalog::new(), Arc::new(InMemorySource::new()), 1.0)
            .expect("provisioner");
        assert_eq!(prov.require_provenance(vec![KeyId::from_bytes([5; 32])]), Ok(()));
        assert_eq!(prov.require_provenance(vec![KeyId::from_bytes([6; 32]), KeyId::from_bytes([7; 32])]), Ok(()));
        assert_eq!(prov.require_reviewers(vec![KeyId::from_bytes([8; 32])]), Ok(()));
        assert_eq!(prov.require_reviewers(Vec::new()), Ok(()));
        assert_eq!(prov.trusted_publishers, vec![KeyId::from_bytes([6; 32]), KeyId::from_bytes([7; 32])], "the later call replaced the list");
        assert!(prov.trusted_reviewers.is_empty());
        agent.shutdown().await;
    }

    /// SR7 review round 1, F5: **a refused setter is counted and warned, by setter.** A caller that discards the
    /// `Result` (`let _ =`) of a *first* `require_provenance` made after a round keeps an empty list, which accepts any
    /// signer — the refusal stays a refusal (option (b)); what this pins is that it is not silent:
    /// `mycelium_artifact_trust_list_refused_total{setter}` ticks once per refused call. Seen failing first: before the
    /// counter, the snapshot held no such series.
    #[test]
    fn a_refused_trust_list_call_is_counted_by_setter() {
        use metrics_util::debugging::{DebugValue, DebuggingRecorder};
        let recorder = DebuggingRecorder::new();
        let snapshotter = recorder.snapshotter();
        metrics::with_local_recorder(&recorder, || {
            let host = Arc::new(WasmHost::new().expect("engine"));
            let mut prov = Provisioner::new(unstarted_agent(), host, InstallableCatalog::new(), Arc::new(InMemorySource::new()), 1.0)
                .expect("provisioner");
            // An accepted call, before the first round, never counts (review round 2's nit).
            prov.require_reviewers(Vec::new()).expect("before the first round");
            assert_eq!(prov.provision_round(), 0);
            let _ = prov.require_provenance(vec![KeyId::from_bytes([9; 32])]);
            let _ = prov.require_provenance(vec![KeyId::from_bytes([9; 32])]);
            let _ = prov.require_reviewers(vec![KeyId::from_bytes([9; 32])]);
            assert!(prov.trusted_publishers.is_empty(), "refused: the empty list stands (it accepts any signer, as before)");
        });
        let snapshot = snapshotter.snapshot().into_vec();
        let count = |setter: &str| {
            snapshot.iter().find_map(|(key, _, _, value)| {
                (key.key().name() == "mycelium_artifact_trust_list_refused_total"
                    && key.key().labels().any(|l| l.key() == "setter" && l.value() == setter))
                .then(|| match value { DebugValue::Counter(n) => *n, other => panic!("{other:?}") })
            })
        };
        assert_eq!(count("require_provenance"), Some(2), "{snapshot:?}");
        assert_eq!(count("require_reviewers"), Some(1), "{snapshot:?}");
    }

    /// SR4, lifecycle: **a provisioner started again re-decides against its own trust list.** What a provisioner hosts is
    /// held in memory only (`Hosted`), so a restart — a new process: a new node and a new provisioner, the same catalogue
    /// and the same compiled host — starts from the catalogue and reads provenance afresh. The first, trusting the
    /// publisher, installs; restarted trusting another key it installs nothing for the same floor; restarted trusting the
    /// publisher again, it installs. (Each start is its own node, so no earlier advertisement is waited out.)
    #[tokio::test]
    async fn a_provisioner_started_again_re_decides_against_its_own_trust_list() {
        let host = Arc::new(WasmHost::new().expect("engine"));
        let signer = PairKey::for_demo(77);
        let publisher = signer.id();
        let other = PairKey::for_demo(78).id();
        let mut source = InMemorySource::new();
        let id = source.insert(ECHO_COMPONENT.to_vec());
        let source: Arc<dyn crate::ArtifactSource + Send + Sync> = Arc::new(source);
        let mut catalog = InstallableCatalog::new();
        catalog.add(InstallableEntry::new(Capability::new("text", "echo"), id).signed_for_test(&signer));
        let start = |agent: &Arc<GossipAgent>, trusted: KeyId| {
            let mut p = Provisioner::new(Arc::clone(agent), Arc::clone(&host), catalog.clone(), Arc::clone(&source), 1.0)
                .expect("provisioner");
            trust_bound(&mut p, vec![trusted]);
            p.supervise(CapFilter::new("text", "echo"), 1);
            p
        };

        let agent = live_agent().await;
        let mut first = start(&agent, publisher);
        assert_eq!(first.provision_round(), 1);
        sr4_settled(&first, 1).await;
        first.shutdown();
        drop(first);
        agent.shutdown().await;

        let agent = live_agent().await;
        let mut narrowed = start(&agent, other);
        for round in 0..3 {
            assert_eq!(narrowed.provision_round(), 0, "round {round}: a restart under a narrowed list installs nothing");
        }
        assert_eq!((narrowed.hosted_count(), narrowed.installing_count()), (0, 0));
        drop(narrowed);
        agent.shutdown().await;

        let agent = live_agent().await;
        let mut again = start(&agent, publisher);
        assert_eq!(again.provision_round(), 1, "control: the publisher trusted again, the same floor installs");
        sr4_settled(&again, 1).await;
        agent.shutdown().await;
    }

    /// SR4, reviewer acceptance (D20) and confinement: **a shadow-lane install runs under the live lane's fuel, and in its
    /// own KV subtree.** Two proposals, one by an agent publisher and one by an operator publisher, no reviewer
    /// listed, under demand: both load into the shadow lane. Called by its shadow name, the agent's looping one is stopped
    /// at the agent budget — fuel by signer, as in the live lane — and the record names `text/spin.shadow`; the operator's
    /// echo, unmetered as configured, writes `last-input` at `comp/{node}/text.shadow/` — the shadow lane's own subtree
    /// (SR6, `state_namespace`), not `comp/{node}/text/`, which the accepted incumbent reads and writes. The fuel, deadline
    /// and memory limit are the live lane's because the shadow goes through the same runtime and `install_state`
    /// (`try_start_install_as`, `WasmComponentRuntime::install`); its kind `cap.invoke/{ns}/{name}.shadow` is decided at an
    /// enforcing provider as its own resource (`a_hosted_capability_is_derived_from_its_kind`). SR4 pinned the shared
    /// subtree (`…_in_its_namespaces_kv_subtree`); SR6 flipped the pin
    /// (`a_shadow_cannot_read_or_write_the_incumbents_subtree`).
    #[tokio::test]
    async fn a_shadow_lane_install_runs_under_the_live_lanes_fuel_and_in_its_own_kv_subtree() {
        use crate::runtime::InvocationOutcome;
        const SPIN_COMPONENT: &[u8] = include_bytes!("../tests/fixtures/spin_component.wasm");
        const AGENT_BUDGET: u64 = 1_000;
        let agent = live_agent().await;
        let host = Arc::new(WasmHost::metered().expect("engine"));
        let author = PairKey::for_demo(79);
        let operator = PairKey::for_demo(80);
        let mut source = InMemorySource::new();
        let spin = source.insert(SPIN_COMPONENT.to_vec());
        let echo = source.insert(ECHO_COMPONENT.to_vec());
        let mut catalog = InstallableCatalog::new();
        catalog.add(InstallableEntry::new(Capability::new("text", "spin"), spin).as_proposed().signed_for_test(&author));
        catalog.add(InstallableEntry::new(Capability::new("text", "echo"), echo).as_proposed().signed_for_test(&operator));
        let mut prov = Provisioner::new(Arc::clone(&agent), host, catalog, Arc::new(source), 1.0).expect("provisioner");
        trust_bound(&mut prov, vec![author.id(), operator.id()]);
        prov.set_fuel_policy(FuelPolicy {
            operator_publishers: vec![operator.id()],
            agent_budget: Some(AGENT_BUDGET),
            operator_budget: None,
        });
        let _spin_req = declare_and_await_demand(&agent, "text", "spin").await;
        let _echo_req = declare_and_await_demand(&agent, "text", "echo").await;
        assert_eq!(prov.provision_round(), 2, "both proposals load into the shadow lane");
        sr4_settled(&prov, 2).await;
        assert_eq!(prov.shadow_count(), 2);

        let spun = String::from_utf8_lossy(&sr4_call(&agent, "text", "spin.shadow", b"payload").await).into_owned();
        assert!(spun.contains("fuel exhausted") && spun.contains(&AGENT_BUDGET.to_string()), "stopped at the agent budget: {spun}");
        let outcomes: Vec<(String, InvocationOutcome)> = prov.invocations().into_iter().map(|r| (r.provides, r.outcome)).collect();
        assert_eq!(outcomes, vec![("text/spin.shadow".to_string(), InvocationOutcome::FuelExhausted { budget: AGENT_BUDGET })]);

        assert_eq!(sr4_call(&agent, "text", "echo.shadow", b"shadow wrote").await.as_ref(), b"shadow wrote");
        let subtree = |ns: &str| format!("{}{}/{ns}/last-input", crate::confine::COMPONENT_KV_PREFIX, agent.node_id());
        assert_eq!(agent.kv().get(&subtree("text.shadow")).as_deref(), Some(&b"shadow wrote"[..]),
            "the shadow wrote in its own subtree");
        assert_eq!(agent.kv().get(&subtree("text")), None, "the shadow wrote in the incumbent's subtree");
        agent.shutdown().await;
    }

    /// SR6: **a shadow cannot read or write the incumbent's subtree.** An accepted incumbent `text/echo` (an operator's
    /// line, live) and an unaccepted proposal of the same name (in the shadow lane, as `text/echo.shadow`) both run the
    /// echo component, which writes `last-input` and reads it back. The incumbent writes; the shadow writes the same
    /// relative key: the incumbent's value at `comp/{node}/text/last-input` is unchanged, the shadow's lands at
    /// `comp/{node}/text.shadow/last-input`, and the shadow reads back its own. Seen failing first: before SR6 the shadow
    /// kept the entry's namespace, and its write replaced the incumbent's value.
    #[tokio::test]
    async fn a_shadow_cannot_read_or_write_the_incumbents_subtree() {
        let agent = live_agent().await;
        let host = Arc::new(WasmHost::new().expect("engine"));
        let operator = PairKey::for_demo(91);
        let author = PairKey::for_demo(92);
        let mut source = InMemorySource::new();
        let incumbent = source.insert(echo_build(61));
        let proposal = source.insert(echo_build(62));
        let mut catalog = InstallableCatalog::new();
        catalog.add(InstallableEntry::new(Capability::new("text", "echo"), incumbent).signed_for_test(&operator));
        catalog.add(InstallableEntry::new(Capability::new("text", "echo"), proposal).as_proposed().signed_for_test(&author));
        let mut prov = Provisioner::new(Arc::clone(&agent), host, catalog, Arc::new(source), 1.0).expect("provisioner");
        trust_bound(&mut prov, vec![operator.id(), author.id()]);
        let _req = declare_and_await_demand(&agent, "text", "echo").await;
        assert_eq!(prov.provision_round(), 2, "the incumbent installs live and the proposal into the shadow lane");
        sr4_settled(&prov, 2).await;
        assert_eq!(prov.shadow_count(), 1);

        let subtree = |ns: &str| format!("{}{}/{ns}/last-input", crate::confine::COMPONENT_KV_PREFIX, agent.node_id());
        assert_eq!(sr4_call(&agent, "text", "echo", b"incumbent wrote").await.as_ref(), b"incumbent wrote");
        assert_eq!(agent.kv().get(&subtree("text")).as_deref(), Some(&b"incumbent wrote"[..]));
        assert_eq!(sr4_call(&agent, "text", "echo.shadow", b"shadow wrote").await.as_ref(), b"shadow wrote",
            "the shadow reads back its own write");
        assert_eq!(agent.kv().get(&subtree("text")).as_deref(), Some(&b"incumbent wrote"[..]),
            "the shadow's write reached the incumbent's subtree");
        assert_eq!(agent.kv().get(&subtree("text.shadow")).as_deref(), Some(&b"shadow wrote"[..]),
            "the shadow writes in its own subtree, `text.shadow`");
        agent.shutdown().await;
    }

    /// SR6: **a catalogue line in a shadow namespace is refused**, at both doors, as a line named for the shadow lane is
    /// (`a_catalogue_line_named_for_the_shadow_lane_is_refused_by_name`): the shadow lane keeps a proposal of `llm/x`'s
    /// state in `llm.shadow`, so a line providing `llm.shadow/x` would share it. `provision_round` refuses it
    /// `reserved_name` on the demand pass and a floor on it on the presence pass; `from_kv` keeps it out of the
    /// catalogue. Seen failing first: the `llm.shadow/weights` line installed (round 1 started it) and the load kept it.
    #[tokio::test]
    async fn a_catalogue_line_in_a_shadow_namespace_is_refused() {
        let agent = live_agent().await;
        let mut source = InMemorySource::new();
        let squatter = source.insert(b"a line in the shadow lane's namespace".to_vec());
        let mut catalog = InstallableCatalog::new();
        catalog.add(blob_line("llm.shadow", "weights", squatter));
        let gate = Arc::new(tokio::sync::Semaphore::new(0));
        let mut prov = gated_blob_prov(&agent, catalog, source, &gate);
        prov.supervise(CapFilter::new("llm.shadow", "weights"), 1);
        let sink = Arc::new(mycelium::decision::DecisionSink::default());
        prov.with_decision_trace(Arc::clone(&sink));
        let _wanted = declare_and_await_demand(&agent, "llm.shadow", "weights").await;
        assert_eq!(prov.provision_round(), 0, "nothing starts");
        assert!(!prov.is_hosted(&squatter), "the line in a shadow namespace installed");
        let refused: Vec<(String, String)> = sink.snapshot().into_iter()
            .filter(|r| r.reason == "reserved_name").map(|r| (r.rule, r.target.unwrap_or_default())).collect();
        assert_eq!(refused, vec![("prov.demand_response".to_string(), "llm.shadow/weights".to_string()),
            ("prov.presence_floor".to_string(), "llm.shadow/weights".to_string())], "refused by namespace, on both passes");

        // And at load: a gossiped line in a shadow namespace does not enter the catalogue.
        assert!(crate::catalog::publish_installable(&agent.kv(), &blob_line("llm.shadow", "weights", squatter)));
        assert!(crate::catalog::publish_installable(&agent.kv(), &blob_line("llm", "weights", squatter)));
        let loaded = InstallableCatalog::from_kv(&agent.kv());
        let lines: Vec<String> = loaded.entries().iter().map(|e| format!("{}/{}", e.provides.namespace, e.provides.name)).collect();
        assert_eq!(lines, vec!["llm/weights".to_string()], "the load kept a line in a shadow namespace");
        agent.shutdown().await;
    }

    /// SR10 (SR4's pin `an_installed_tool_takes_over_a_name_the_node_already_serves`, flipped): **an installed
    /// `tool/{name}` does not take a name the node already serves.** A tool `calculate` registered natively on the node
    /// answers first; a trusted publisher's `tool/calculate`, installed on demand, goes live — and the native tool still
    /// answers `tools/call calculate`, since the bridge registers only into a vacant name (`runtime.rs`,
    /// `start_serving`; `register_mcp_tool_unstoppable_vacant`), as a gateway-hosted tool and a declared
    /// `[[mcp_bridge]]` do. The install still serves its own kind, `cap.invoke/tool/calculate`. The refusal's counter is
    /// checked at the runtime (`an_installed_tools_refused_bridge_is_counted`), where the activation runs on the test's
    /// thread. Seen failing first: with the bridge registered unconditionally (as SR4 pinned it), the installed
    /// component answered `calculate` ("337920").
    ///
    /// The one window kept (`for … sleep`): the native tool's registration reaching the KV, which is not an install's
    /// resolution and has no notifier; the install itself is awaited on `installs_resolved`, and the bridge registers
    /// inside the activation that resolution follows.
    #[cfg(feature = "gateway")]
    #[tokio::test]
    async fn an_installed_tool_does_not_take_a_name_the_node_already_serves() {
        let agent = live_agent().await;
        let _native = agent.mcp().register_mcp_tool("calculate", serde_json::json!({"type": "object"}), |_args| async move {
            Ok(serde_json::json!("the operator's own calculate"))
        });
        let tool_key = format!("tools/calculate/{}", agent.node_id());
        let mut registered = false;
        for _ in 0..200 {
            if agent.kv().get(&tool_key).is_some() {
                registered = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert!(registered, "the native tool is registered");
        let call = || {
            let agent = Arc::clone(&agent);
            async move {
                let call = serde_json::json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call",
                    "params": {"name": "calculate", "arguments": {"expression": "330 * 1024"}}});
                let reply = agent.service().rpc_call(agent.node_id().clone(), mycelium::signal_kind::MCP_INVOKE,
                    call.to_string().into_bytes(), Duration::from_secs(10)).await.expect("mcp.invoke answers");
                String::from_utf8_lossy(&reply).into_owned()
            }
        };
        let before = call().await;
        assert!(before.contains("the operator's own calculate"), "the native tool serves first: {before}");

        let key = PairKey::for_demo(81);
        let mut source = InMemorySource::new();
        let id = source.insert(include_bytes!("../tests/fixtures/calculate_tool_component.wasm").to_vec());
        let mut catalog = InstallableCatalog::new();
        catalog.add(InstallableEntry::new(Capability::new("tool", "calculate"), id).signed_for_test(&key));
        let mut prov = Provisioner::new(Arc::clone(&agent), Arc::new(WasmHost::new().expect("engine")), catalog, Arc::new(source), 1.0)
            .expect("provisioner");
        trust_bound(&mut prov, vec![key.id()]);
        let _req = declare_and_await_demand(&agent, "tool", "calculate").await;
        assert_eq!(prov.provision_round(), 1, "the install starts on demand, with the name held by the native tool");
        sr4_settled(&prov, 1).await;
        let after = call().await;
        assert!(after.contains("the operator's own calculate"), "the native tool still answers calculate: {after}");
        assert!(!after.contains("337920"), "and the installed component does not: {after}");
        let served = sr4_call(&agent, "tool", "calculate", br#"{"expression": "330 * 1024"}"#).await;
        assert!(String::from_utf8_lossy(&served).contains("337920"), "the install serves cap.invoke/tool/calculate");
        agent.shutdown().await;
    }
}

/// What a line signed by a key pair changes for a round (`deprecations.md` §282): it expires, and an acceptance names its
/// fleets.
#[cfg(test)]
mod signed_line_round_tests {
    use super::*;
    use crate::catalog::{Audience, RENEWAL_WINDOW_MS};
    use crate::InMemorySource;
    use metrics_util::debugging::{DebugValue, DebuggingRecorder};
    use mycelium::sig::FleetId;
    use mycelium::test_util::alloc_port;
    use mycelium::PairKey;

    const DAY_MS: u64 = 86_400_000;

    /// A started node of a fleet of its own, whose CA is under a scratch directory; `tls` false: a node with no fleet.
    async fn node(tls: bool) -> Arc<GossipAgent> {
        let port = alloc_port();
        let mut cfg = mycelium::GossipConfig::default();
        cfg.bind_port = port;
        if tls {
            let dir = std::env::temp_dir().join(format!("mycelium-line-round-{port}"));
            let _ = std::fs::remove_dir_all(&dir);
            let mut t = mycelium::TlsConfig::default();
            t.auto_cert_dir = dir;
            cfg.tls = Some(t);
        }
        let agent = Arc::new(GossipAgent::new(mycelium::NodeId::new("127.0.0.1", port).unwrap(), cfg));
        agent.start().await.expect("the node starts");
        agent
    }

    /// A blob host's provisioner over `lines`, trusting key 7 for `data` and reviewer 8, with demand or a floor on
    /// `data/pack`.
    fn provisioner(agent: &Arc<GossipAgent>, lines: Vec<InstallableEntry>, source: InMemorySource) -> Provisioner {
        provisioner_at(agent, lines, source, std::env::temp_dir().join(format!("mycelium-line-place-{}", alloc_port())))
    }

    /// [`provisioner`], placing its blobs in `place`.
    fn provisioner_at(agent: &Arc<GossipAgent>, lines: Vec<InstallableEntry>, source: impl ArtifactSource + Send + Sync + 'static, place: std::path::PathBuf) -> Provisioner {
        let mut catalog = InstallableCatalog::new();
        lines.into_iter().for_each(|l| catalog.add(l));
        let host = Arc::new(WasmHost::new().expect("engine"));
        let mut prov = Provisioner::new(Arc::clone(agent), host, catalog, Arc::new(source), 1.0).expect("provisioner");
        prov.register_runtime(Arc::new(crate::BlobRuntime::new(place)));
        let publisher = PairKey::for_demo(7).id();
        let mut bindings = PublisherBindings::new();
        bindings.bind(publisher, vec![mycelium::capability::NamespacePattern::parse("data").unwrap()]).unwrap();
        prov.require_provenance(vec![publisher]).unwrap();
        prov.bind_publishers(bindings).unwrap();
        prov.require_reviewers(vec![PairKey::for_demo(8).id()]).unwrap();
        prov
    }

    fn line(bytes: &[u8], source: &mut InMemorySource, sequence: u64, expires_at_ms: u64, proposed: bool) -> InstallableEntry {
        let e = InstallableEntry::new(Capability::new("data", "pack"), source.insert(bytes.to_vec()))
            .with_kind(ArtifactKind::Blob)
            .with_cost(bytes.len() as u64, 0)
            .with_validity(sequence, 1, expires_at_ms);
        (if proposed { e.as_proposed() } else { e }).signed_by(&PairKey::for_demo(7)).unwrap()
    }

    async fn demand(agent: &GossipAgent) -> mycelium::RequirementHandle {
        let filter = CapFilter::new("data", "pack");
        let req = agent.capabilities().declare_requirement(filter.clone(), Duration::from_secs(30));
        for _ in 0..400 {
            if !agent.capabilities().demand(&filter).demanding_nodes.is_empty() {
                return req;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        panic!("the requirement did not register as demand");
    }

    fn reasons(sink: &DecisionSink, rule: &str) -> Vec<String> {
        sink.snapshot().iter().filter(|r| r.rule == rule).map(|r| r.reason.to_string()).collect()
    }

    fn gauge(recorder: &DebuggingRecorder, name: &str) -> f64 {
        let found = recorder.snapshotter().snapshot().into_vec().into_iter().find(|(k, ..)| k.key().name() == name);
        match found.unwrap_or_else(|| panic!("no {name}")).3 {
            DebugValue::Gauge(v) => v.into_inner(),
            other => panic!("{other:?}"),
        }
    }

    /// Seen failing first with the two expiry checks planted out: both passes installed the line. A trusted line whose expiry
    /// has passed installs at neither pass, by name; the good line beside it installs, though the expired one is smaller and
    /// would win; and what an expired line installed earlier stays.
    #[tokio::test]
    async fn an_expired_line_installs_at_neither_pass_and_what_it_installed_stays() {
        let now = mycelium::sim_seam::wall_now_ms();
        let agent = node(false).await;
        for floor in [false, true] {
            let mut source = InMemorySource::new();
            let expired = line(b"old", &mut source, 1, now - 1, false);
            let good = line(b"the newer one", &mut source, 2, now + 90 * DAY_MS, false);
            let mut prov = provisioner(&agent, vec![expired.clone()], source);
            let sink = Arc::new(DecisionSink::default());
            prov.with_decision_trace(Arc::clone(&sink));
            let req = if floor {
                prov.supervise(CapFilter::new("data", "pack"), 1);
                None
            } else {
                Some(demand(&agent).await)
            };
            let recorder = DebuggingRecorder::new();
            assert_eq!(metrics::with_local_recorder(&recorder, || prov.provision_round()), 0, "floor {floor}");
            assert_eq!(gauge(&recorder, "mycelium_artifact_lines_expired"), 1.0);
            let rule = if floor { "prov.presence_floor" } else { "prov.demand_response" };
            assert!(reasons(&sink, rule).contains(&"line_expired".to_string()), "{:?}", reasons(&sink, rule));

            let mut catalog = InstallableCatalog::new();
            catalog.add(expired);
            catalog.add(good.clone());
            prov.refresh_catalog(catalog);
            assert_eq!(prov.provision_round(), 1, "the good line beside it installs");
            prov.installs_resolved().await;
            assert!(prov.is_hosted(&good.artifact));

            // The line it was installed from expires: the install stays.
            let mut catalog = InstallableCatalog::new();
            catalog.add(good.clone().with_validity(2, 1, now - 1).signed_by(&PairKey::for_demo(7)).unwrap());
            prov.refresh_catalog(catalog);
            prov.provision_round();
            assert!(prov.is_hosted(&good.artifact), "an expiry stops nothing that runs");
            drop(req);
            prov.shutdown();
        }
        agent.shutdown().await;
    }

    /// An expired line of the publisher first in the trusted list does not hold the name against the second's good one.
    #[tokio::test]
    async fn an_expired_line_does_not_contest_a_name() {
        let now = mycelium::sim_seam::wall_now_ms();
        let agent = node(false).await;
        let mut source = InMemorySource::new();
        let expired = line(b"first publisher", &mut source, 1, now - 1, false);
        let second = PairKey::for_demo(9);
        let good = InstallableEntry { ..line(b"second publisher", &mut source, 1, now + DAY_MS, false) }.signed_by(&second).unwrap();
        let mut prov = provisioner(&agent, vec![expired, good.clone()], source);
        let pattern = || vec![mycelium::capability::NamespacePattern::parse("data").unwrap()];
        let mut bindings = PublisherBindings::new();
        bindings.bind(PairKey::for_demo(7).id(), pattern()).unwrap();
        bindings.bind(second.id(), pattern()).unwrap();
        prov.require_provenance(vec![PairKey::for_demo(7).id(), second.id()]).unwrap();
        prov.bind_publishers(bindings).unwrap();
        prov.supervise(CapFilter::new("data", "pack"), 1);
        assert_eq!(prov.provision_round(), 1);
        prov.installs_resolved().await;
        assert!(prov.is_hosted(&good.artifact));
        prov.shutdown();
        agent.shutdown().await;
    }

    /// A line that will expire is counted from thirty days before, while it still installs; an untrusted line is not counted.
    #[test]
    fn a_line_is_counted_as_expiring_before_it_expires() {
        let now = mycelium::sim_seam::wall_now_ms();
        let id = mycelium::NodeId::new("127.0.0.1", alloc_port()).unwrap();
        let agent = Arc::new(GossipAgent::new(id, mycelium::GossipConfig::default()));
        let mut source = InMemorySource::new();
        let soon = line(b"a", &mut source, 1, now + RENEWAL_WINDOW_MS - DAY_MS, false);
        let later = line(b"b", &mut source, 1, now + RENEWAL_WINDOW_MS + DAY_MS, false);
        let stranger = line(b"c", &mut source, 1, now - 1, false).signed_by(&PairKey::for_demo(99)).unwrap();
        let mut prov = provisioner(&agent, vec![soon.clone(), later, stranger], source);
        let recorder = DebuggingRecorder::new();
        metrics::with_local_recorder(&recorder, || prov.provision_round());
        assert_eq!(gauge(&recorder, "mycelium_artifact_lines_expiring"), 1.0);
        assert_eq!(gauge(&recorder, "mycelium_artifact_lines_expired"), 0.0);
        assert_eq!(prov.noted_lines.keys().collect::<Vec<_>>(), [&(soon.kv_key(), 1)]);
        // Published again, it is no longer said.
        prov.refresh_catalog(InstallableCatalog::new());
        metrics::with_local_recorder(&recorder, || prov.provision_round());
        assert_eq!(gauge(&recorder, "mycelium_artifact_lines_expiring"), 0.0);
        assert!(prov.noted_lines.is_empty());
    }

    /// Seen failing first on 2.x's form, whose acceptance named no fleet. A listed reviewer's acceptance for another fleet
    /// leaves the proposal in the shadow lane, by name; one for this node's fleet promotes it. A node with no fleet is
    /// promoted to by an acceptance for any fleet and by no other.
    #[tokio::test]
    async fn an_acceptance_for_another_fleet_does_not_promote() {
        let now = mycelium::sim_seam::wall_now_ms();
        let reviewer = PairKey::for_demo(8);
        let elsewhere = FleetId::from_bytes([0x99; 32]).unwrap();
        for tls in [true, false] {
            let agent = node(tls).await;
            assert_eq!(agent.fleet_id().is_some(), tls);
            let mut source = InMemorySource::new();
            let proposal = line(b"pack", &mut source, 1, now + 90 * DAY_MS, true);
            let accept = |a: Audience| proposal.clone().accepted_by(&reviewer, a).unwrap();
            let mut prov = provisioner(&agent, vec![accept(Audience::fleets([elsewhere]).unwrap())], source);
            let sink = Arc::new(DecisionSink::default());
            prov.with_decision_trace(Arc::clone(&sink));
            let _req = demand(&agent).await;
            assert_eq!(prov.provision_round(), 1, "into the shadow lane");
            prov.installs_resolved().await;
            assert_eq!((prov.shadow_count(), prov.hosted_count()), (1, 1), "tls {tls}");
            let recorder = DebuggingRecorder::new();
            assert_eq!(metrics::with_local_recorder(&recorder, || prov.provision_round()), 0);
            assert_eq!(prov.shadow_count(), 1, "still a shadow");
            assert_eq!(gauge(&recorder, "mycelium_artifact_acceptances_for_other_fleets"), 1.0);
            assert_eq!(reasons(&sink, "prov.promotion"), ["acceptance_not_for_this_fleet"]);

            let here = match agent.fleet_id() {
                Some(f) => Audience::fleets([elsewhere, f]).unwrap(),
                None => Audience::any_fleet(),
            };
            let mut catalog = InstallableCatalog::new();
            catalog.add(accept(here));
            prov.refresh_catalog(catalog);
            assert_eq!(prov.provision_round(), 1, "accepted for this fleet: the shadow goes and the entry installs");
            prov.installs_resolved().await;
            assert_eq!((prov.shadow_count(), prov.hosted_count()), (0, 1));
            prov.shutdown();
            agent.shutdown().await;
        }
    }

    /// The publisher's word on the size is held to: a line that says another size does not install.
    #[tokio::test]
    async fn a_line_that_states_another_size_does_not_install() {
        let now = mycelium::sim_seam::wall_now_ms();
        let agent = node(false).await;
        let mut source = InMemorySource::new();
        let wrong = line(b"pack", &mut source, 1, now + DAY_MS, false).with_cost(3, 0).signed_by(&PairKey::for_demo(7)).unwrap();
        let mut prov = provisioner(&agent, vec![wrong], source);
        prov.supervise(CapFilter::new("data", "pack"), 1);
        assert_eq!(prov.provision_round(), 1);
        prov.installs_resolved().await;
        assert_eq!(prov.hosted_count(), 0, "4 bytes, not 3");
        prov.shutdown();
        agent.shutdown().await;
    }

    /// The same on the other three ways to an install: a component, a source read in ranges, and a file already in its place.
    #[tokio::test]
    async fn another_size_is_refused_on_every_way_to_an_install() {
        let now = mycelium::sim_seam::wall_now_ms();
        let agent = node(false).await;
        let echo: &[u8] = include_bytes!("../tests/fixtures/echo_component.wasm");
        for way in ["component", "ranged", "placed"] {
            for wrong in [0u64, 1] {
                let dir = std::env::temp_dir().join(format!("mycelium-line-size-{}", alloc_port()));
                let library = crate::FsLibrarySource::open(dir.join("library")).unwrap();
                let place = dir.join("placed");
                std::fs::create_dir_all(&place).unwrap();
                let bytes = if way == "component" { echo } else { b"pack" };
                let artifact = if way == "placed" { ArtifactId::of(bytes) } else { library.store(bytes).unwrap() };
                if way == "placed" {
                    std::fs::write(place.join(artifact.to_hex()), bytes).unwrap();
                }
                let e = InstallableEntry::new(Capability::new("data", "pack"), artifact)
                    .with_kind(if way == "component" { ArtifactKind::WasmComponent } else { ArtifactKind::Blob })
                    .with_cost(bytes.len() as u64 - wrong, 0)
                    .with_validity(1, now, now + DAY_MS)
                    .signed_by(&PairKey::for_demo(7))
                    .unwrap();
                let mut prov = provisioner_at(&agent, vec![e], library, place);
                prov.supervise(CapFilter::new("data", "pack"), 1);
                assert_eq!(prov.provision_round(), 1);
                prov.installs_resolved().await;
                assert_eq!(prov.hosted_count(), usize::from(wrong == 0), "{way}, {wrong} byte too few");
                prov.shutdown();
                let _ = std::fs::remove_dir_all(&dir);
                // The next one's floor counts live providers, this one's too until it is gone.
                for _ in 0..400 {
                    if agent.capabilities().resolve(&CapFilter::new("data", "pack")).is_empty() { break; }
                    tokio::time::sleep(Duration::from_millis(25)).await;
                }
            }
        }
        agent.shutdown().await;
    }

    /// A member's proposal of the same bytes, unsigned or under another name, does not keep an accepted proposal in the shadow lane.
    #[tokio::test]
    async fn a_members_proposal_of_the_same_bytes_holds_up_no_promotion() {
        let now = mycelium::sim_seam::wall_now_ms();
        let agent = node(false).await;
        let mut source = InMemorySource::new();
        let proposal = line(b"pack", &mut source, 1, now + 90 * DAY_MS, true);
        let mut prov = provisioner(&agent, vec![proposal.clone()], source);
        let _req = demand(&agent).await;
        assert_eq!(prov.provision_round(), 1);
        prov.installs_resolved().await;
        assert_eq!(prov.shadow_count(), 1);
        let mut catalog = InstallableCatalog::new();
        catalog.add(InstallableEntry::new(Capability::new("aa", "junk"), proposal.artifact).with_kind(ArtifactKind::Blob).as_proposed());
        catalog.add(proposal.accepted_by(&PairKey::for_demo(8), Audience::any_fleet()).unwrap());
        prov.refresh_catalog(catalog);
        assert_eq!(prov.provision_round(), 1, "the shadow goes, and the accepted line installs");
        prov.installs_resolved().await;
        assert_eq!((prov.shadow_count(), prov.hosted_count()), (0, 1));
        prov.shutdown();
        agent.shutdown().await;
    }

    /// A line's signatures are checked once while it stands, a spoilt one's too, and one under a key this host does not trust never;
    /// what is remembered goes when the line does.
    #[test]
    fn each_line_is_checked_once_and_a_spoilt_one_is_remembered_as_refused() {
        let now = mycelium::sim_seam::wall_now_ms();
        let id = mycelium::NodeId::new("127.0.0.1", alloc_port()).unwrap();
        let agent = Arc::new(GossipAgent::new(id, mycelium::GossipConfig::default()));
        let mut source = InMemorySource::new();
        let good = line(b"pack", &mut source, 1, now + 90 * DAY_MS, true).accepted_by(&PairKey::for_demo(8), Audience::any_fleet()).unwrap();
        let spoilt = |at: usize| { let mut e = good.clone(); e.signature[at] ^= 1; e };
        // An acceptance, genuine or spoilt, does not make a stranger's line worth a check.
        let stranger = line(b"pack", &mut source, 1, now + 90 * DAY_MS, true).signed_by(&PairKey::for_demo(99)).unwrap()
            .accepted_by(&PairKey::for_demo(8), Audience::any_fleet()).unwrap();
        let lines = vec![good.clone(), spoilt(20), spoilt(200), stranger];
        let mut prov = provisioner(&agent, lines.clone(), source);
        let checks = || crate::catalog::CHECKED.replace(0);
        checks();
        prov.provision_round();
        assert_eq!(checks(), 4, "the good line's two, and one for each spoilt line");
        let mut again = InstallableCatalog::new();
        lines.iter().for_each(|l| again.add(l.clone()));
        prov.refresh_catalog(again);
        for _ in 0..3 {
            prov.provision_round();
        }
        assert_eq!(checks(), 0);
        assert_eq!(lines.iter().map(|l| prov.provenance_ok(l)).collect::<Vec<_>>(), [true, false, false, false]);
        prov.refresh_catalog(InstallableCatalog::new());
        prov.provision_round();
        assert!(prov.judged.verdicts.is_empty() && prov.judged.places.is_empty());

        // A host that takes any publisher's line checks its acceptance, once too.
        prov.trusted_publishers.clear();
        let mut again = InstallableCatalog::new();
        lines.iter().for_each(|l| again.add(l.clone()));
        prov.refresh_catalog(again);
        prov.provision_round();
        assert_eq!(checks(), 4, "one acceptance each");
        prov.provision_round();
        assert_eq!(checks(), 0);
    }

    /// A verdict is of the bytes: `0.0` equals `-0.0` and is not what was signed, so a copy altered to it does not have the line's verdict.
    #[test]
    fn a_line_that_is_equal_and_not_the_same_has_no_verdict() {
        let now = mycelium::sim_seam::wall_now_ms();
        let id = mycelium::NodeId::new("127.0.0.1", alloc_port()).unwrap();
        let agent = Arc::new(GossipAgent::new(id, mycelium::GossipConfig::default()));
        let with = |e: &InstallableEntry, score: f64| InstallableEntry { provides: Capability::new("data", "pack").with("score", mycelium::CapValue::Float(score)), ..e.clone() };
        let mut source = InMemorySource::new();
        let good = with(&line(b"pack", &mut source, 1, now + DAY_MS, false), 0.0).signed_by(&PairKey::for_demo(7)).unwrap();
        let mut prov = provisioner(&agent, vec![good.clone()], source);
        prov.provision_round();
        assert!(prov.provenance_ok(&good));
        let altered = with(&good, -0.0);
        assert_eq!(altered, good, "equal, as numbers are");
        let mut catalog = InstallableCatalog::new();
        catalog.add(altered.clone());
        prov.refresh_catalog(catalog);
        prov.provision_round();
        assert!(!prov.provenance_ok(&altered), "FORGED: an altered line took the genuine one's verdict");
    }

    /// Where artifacts are fetched beside the rounds, a line waits for its bytes, by name, and a smaller one that waits does not keep
    /// the floor from a line that is here.
    #[tokio::test]
    async fn a_line_whose_bytes_are_not_here_waits_and_another_may_answer() {
        let now = mycelium::sim_seam::wall_now_ms();
        let agent = node(false).await;
        let mut source = InMemorySource::new();
        let (small, here) = (line(b"a", &mut source, 1, now + 90 * DAY_MS, false), line(b"larger", &mut source, 1, now + 90 * DAY_MS, false));
        let mut prov = provisioner(&agent, vec![small.clone()], source);
        let sink = Arc::new(DecisionSink::default());
        prov.with_decision_trace(Arc::clone(&sink));
        let staged = here.artifact;
        prov.install_only(Arc::new(move |id: &ArtifactId| *id == staged));
        prov.supervise(CapFilter::new("data", "pack"), 1);
        assert_eq!(prov.provision_round(), 0);
        assert!(reasons(&sink, "prov.eligible").contains(&"not_staged".to_string()), "{:?}", reasons(&sink, "prov.eligible"));
        let mut both = InstallableCatalog::new();
        both.add(small);
        both.add(here.clone());
        prov.refresh_catalog(both);
        assert_eq!(prov.provision_round(), 1);
        prov.installs_resolved().await;
        assert!(prov.is_hosted(&here.artifact));
        prov.shutdown();
        agent.shutdown().await;
    }
}
