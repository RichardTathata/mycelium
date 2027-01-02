//! Artifact runtimes — the kind-dispatch axis of install (`docs/design/artifact-library.md` §4).
//!
//! "Install" is not one operation. A WASM component is pulled → verified → **instantiated**
//! (`WasmHost`) and served over RPC; a model blob is pulled → verified → **placed** for a
//! node-local runtime to consume, its capability probe-gated on that runtime answering. The
//! [`ArtifactRuntime`] trait owns the *how* per [`ArtifactKind`]; the `Provisioner` owns the
//! *when* (the demand/presence/shed convergence loops, which are kind-agnostic) and dispatches
//! through its runtime registry. A node registers runtimes only for the kinds it can host —
//! **eligibility is node-local truth** (no GPU → no model runtime → this node never self-elects
//! for model artifacts; some other node does).

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use mycelium::GossipAgent;

use crate::artifact::{ArtifactId, ArtifactKind, ArtifactSource};
use mycelium::sig::KeyId;

use crate::catalog::InstallableEntry;
use crate::host::{HostState, Instance, WasmHost, WasmHostError};

/// D19 — who pays for fuel. An entry's publisher is its verified `signer` (inside the signature,
/// and checked against the provisioner's trusted keys before install): a signer listed here is
/// the operator and its entries run under `operator_budget` (`None` = unbounded); every other
/// signer is an agent principal and its entries run under `agent_budget`. The classification rests
/// on provenance, so it is meaningful only where provenance is required — the stem refuses an
/// operator list without a trusted list, by name.
///
/// `#[non_exhaustive]` since 3.0.0, so a setting added later breaks no caller: outside this crate, start from
/// `FuelPolicy::default()` and assign what differs (`docs/guide/deprecations.md` §266).
#[derive(Clone, Debug, Default)]
#[non_exhaustive]
pub struct FuelPolicy {
    pub operator_publishers: Vec<KeyId>,
    pub agent_budget:        Option<u64>,
    pub operator_budget:     Option<u64>,
}

impl FuelPolicy {
    /// The budget an entry signed by `signer` runs under ([`InstallableEntry::signer_id`]; `None`: unsigned).
    pub fn budget_for(&self, signer: Option<&KeyId>) -> Option<u64> {
        if signer.is_some_and(|k| self.operator_publishers.contains(k)) {
            self.operator_budget
        } else {
            self.agent_budget
        }
    }
}

/// How one invocation of a hosted component ended — the runtime's execution record, kept on the
/// node so an operator can see *fuel exhausted* by name rather than infer it from a reply.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum InvocationOutcome {
    Completed,
    /// The component returned its own error string.
    ComponentError(String),
    /// The host trapped or failed at the ABI (not fuel).
    HostError(String),
    /// Stopped at its fuel budget (D19).
    FuelExhausted { budget: u64 },
    /// Interrupted at its wall-clock deadline (row D: `WasmHost::with_call_deadline`,
    /// `[hosts].call_deadline_ms`).
    DeadlineExceeded { deadline_ms: u64 },
}

/// One entry of the runtime's invocation log: which artifact, serving which capability, published
/// by whom, ended how.
#[derive(Clone, Debug)]
pub struct InvocationRecord {
    pub artifact: ArtifactId,
    pub provides: String,
    /// The publisher's key id; `None` for an unsigned entry.
    pub signer:   Option<KeyId>,
    pub outcome:  InvocationOutcome,
}

/// The newest [`INVOCATION_LOG_CAP`] records, oldest dropped first. Wiki lock-order table row 50:
/// a leaf, one lock per function, never across `await`.
pub type InvocationLog = Arc<Mutex<VecDeque<InvocationRecord>>>;

/// How many invocation records the runtime keeps.
pub const INVOCATION_LOG_CAP: usize = 1024;

fn record_invocation(log: &InvocationLog, rec: InvocationRecord) {
    let mut g = log.lock().unwrap_or_else(|e| e.into_inner());
    if g.len() >= INVOCATION_LOG_CAP {
        g.pop_front();
    }
    g.push_back(rec);
}

/// The RPC `kind` an inbound caller uses to invoke the hosted capability `ns/name`. A caller
/// resolves the capability to a provider node, then `rpc_call(provider, cap_invoke_kind(ns, name),
/// payload, timeout)`; the hosting runtime's serve loop routes it to the component's `handle`
/// export.
pub fn cap_invoke_kind(namespace: &str, name: &str) -> String {
    format!("cap.invoke/{namespace}/{name}")
}

/// Install-progress callback: `(bytes_fetched, bytes_total)`. `bytes_total = 0` means unknown.
/// For large blob pulls this drives the *real* loading-tier advertisement (the percent the
/// `llm_agent` example used to simulate); small WASM installs report a single completion tick.
pub type ProgressFn = Arc<dyn Fn(u64, u64) + Send + Sync>;

/// What a runtime needs from the node to bring an artifact live.
///
/// `#[non_exhaustive]` since 3.0.0, so a field added later breaks no caller: outside this crate, start from
/// `RuntimeCtx::new(agent, install_token)` and assign what differs (`docs/guide/deprecations.md` §266).
#[derive(Clone)]
#[non_exhaustive]
pub struct RuntimeCtx {
    pub agent: Arc<GossipAgent>,
    /// The decision trace this install records into, when the provisioner has one (plan I5/I6):
    /// the install's token names every record the install, its activation and its probe produce,
    /// so `mycelium explain` reads them as one chain.
    pub trace: Option<Arc<TraceCtx>>,
    /// The provisioner's install token for this install (`HostedState::Installing { token }`).
    pub install_token: u64,
    /// D20: this install is the **shadow lane** — a proposed entry a listed reviewer has not yet
    /// accepted, served under `{name}.shadow` for comparison only. A shadow takes no demand, so a
    /// runtime must not register it anywhere demand arrives (an MCP tool, a served skill); it is
    /// resolvable by its shadow name and nothing else. Nor may it touch the incumbent's state (SR6): a
    /// runtime that gives an install state confines a shadow's to `{ns}.shadow`
    /// ([`shadow_namespace`](crate::shadow_namespace)), as the WASM runtime does.
    pub shadow: bool,
}

impl RuntimeCtx {
    /// The context of a **real** install under `install_token`, recording into no trace. Assign
    /// [`shadow`](Self::shadow) for a shadow one.
    pub fn new(agent: Arc<GossipAgent>, install_token: u64) -> Self {
        Self { agent, trace: None, install_token, shadow: false }
    }
}

/// The decision trace's sink and the stamps every record carries, taken once from the startup
/// report when the trace is attached (`Provisioner::with_decision_trace`). Shared by the
/// provisioner's round, the install task and the activation hook.
pub struct TraceCtx {
    pub sink:          Arc<mycelium::decision::DecisionSink>,
    pub node:          String,
    pub build:         String,
    pub config_digest: String,
    pub profile:       Option<(String, u32)>,
}

impl TraceCtx {
    /// One record, from values the caller already has. `trigger` names the round or the install
    /// token; a dropped record is the sink's counter to report, never the caller's problem. The
    /// record carries `rule`'s revision as [`rules::RULES`](crate::rules::RULES) states it, so the
    /// trace, a bundle's `coverage.json` and the exported span agree; a rule the table does not name
    /// is recorded at revision 0, which no descriptor uses.
    #[allow(clippy::too_many_arguments)]
    pub fn record(&self, rule: &str, trigger: String, outcome: mycelium::decision::OutcomeKind, reason: &str, target: String,
                  inputs: Vec<mycelium::decision::InputSnapshot>, effect: Option<String>) {
        use mycelium::decision::{DecisionRecord, ViewStatus};
        let revision = crate::rules::RULES.iter().find(|d| d.id == rule).map_or(0, |d| d.revision);
        debug_assert!(revision != 0, "{rule} is recorded by the wasm host but is not in rules::RULES");
        let mut r = DecisionRecord::new(rule, revision, trigger, outcome, reason)
            .node(self.node.as_str(), 0)
            .build(self.build.as_str())
            .config_digest(self.config_digest.as_str())
            .target(target)
            .no_parent()
            .view(ViewStatus::Unknown);
        if let Some((name, revision)) = &self.profile {
            r = r.profile(name.as_str(), *revision);
        }
        for i in inputs {
            r = r.input(i);
        }
        r = match effect {
            Some(e) => r.effect(e),
            None => r.no_effect(),
        };
        let _ = self.sink.record(r);
    }
}

/// What an entry activation is handed beside the entry and its placed path: the install's token
/// and the trace, so `[[activation]]` and its probe can record what they decided under the same
/// token as the install (plan I5's open link, closed 2026-10-03).
pub struct ActivationCtx {
    pub install_token: u64,
    pub trace:         Option<Arc<TraceCtx>>,
}

/// Why an install failed — **typed by stage** so callers can match on cause (retry a
/// [`Fetch`](Self::Fetch), refuse a [`Verify`](Self::Verify), alert on
/// [`Resources`](Self::Resources)) instead of parsing strings. The provisioner logs it, drops
/// the reservation, and lets a later round retry (restart ≡ provisioning).
#[derive(Debug)]
pub enum InstallError {
    /// No holder produced the bytes (source miss, ranged read failed, remote unreachable).
    /// Transient by nature — the canonical retry case.
    Fetch(String),
    /// Bytes failed the content address — an untrusted holder lied or corrupted. Retrying a
    /// *different* holder may succeed; the same bytes never will.
    Verify(String),
    /// Local filesystem placement failed (temp write, rename, placement dir).
    Place(String),
    /// The runtime's activation hook refused — e.g. a prerequisite artifact not yet placed
    /// (retried by design), or the node-local runtime rejected the artifact.
    Activation(String),
    /// The declared resource requirements provably cannot fit on this node (fail-fast check).
    Resources(String),
    /// Engine/task-level failure (wasmtime instantiate, a panicked pull task).
    Host(String),
}

impl std::fmt::Display for InstallError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let (stage, msg) = match self {
            Self::Fetch(m) => ("fetch", m),
            Self::Verify(m) => ("verify", m),
            Self::Place(m) => ("place", m),
            Self::Activation(m) => ("activation", m),
            Self::Resources(m) => ("resources", m),
            Self::Host(m) => ("host", m),
        };
        write!(f, "install failed ({stage}): {msg}")
    }
}

impl std::error::Error for InstallError {}

impl InstallError {
    /// Stable stage label (metrics/log dimension).
    pub fn stage(&self) -> &'static str {
        match self {
            Self::Fetch(_) => "fetch",
            Self::Verify(_) => "verify",
            Self::Place(_) => "place",
            Self::Activation(_) => "activation",
            Self::Resources(_) => "resources",
            Self::Host(_) => "host",
        }
    }
}

impl From<WasmHostError> for InstallError {
    fn from(e: WasmHostError) -> Self {
        match e {
            WasmHostError::Fetch(m) => Self::Fetch(m),
            WasmHostError::Verify(m) => Self::Verify(m),
            other => Self::Host(other.to_string()),
        }
    }
}

/// A live installation — the node-level lifecycle handle a runtime returns from
/// [`ArtifactRuntime::install`].
pub trait Installed: Send {
    /// Is the capability actually servable right now? For a WASM component: the serve task
    /// lives. For a placed model: the local runtime answers (the probe-gating hook). The
    /// provisioner consults this every `provision_round` and **withdraws** a failing install
    /// (the same round reinstalls if demand/supervision still wants it — restart ≡
    /// provisioning). Called under the provisioner's hosted lock: keep it **cheap and
    /// non-blocking** (a file-exists check, a cached health bit — never a network call;
    /// push slow health checks into a background task that flips a flag this reads).
    fn probe(&self) -> bool;

    /// Cooperative teardown — a withdraw, a shed, a probe failure: stop serving and clean up, placed
    /// bytes included.
    fn uninstall(self: Box<Self>);

    /// Stop serving and **keep** placed state — what a provisioner's shutdown or drop does (ER5), so the
    /// next start on this node reuses a placed blob rather than pulling it again. The default drops the
    /// install.
    ///
    /// **A dropped `Installed` must stop serving**: the provisioner relies on it (this default, and any
    /// path where an install is dropped rather than torn down). The crate's WASM install does so by
    /// construction — its serve loop ends when the install's retire channel closes — and a call it is
    /// running is still answered.
    fn retire(self: Box<Self>) {}

    /// **Start serving** (ER5-F1): called once, by the provisioner's completion hold, only when the reservation this
    /// install was made for is still its own and the provisioner open — so an install that finishes after a withdraw,
    /// a supersession or a shutdown is never activated and never serves, not even for a moment. Called under the
    /// provisioner's lock (lock-order row 21): register and spawn, never block or await. The default does nothing,
    /// for an install that serves through what [`install`](ArtifactRuntime::install) already did (a placed blob is
    /// served by its advertisement, which the same hold makes).
    fn activate(&mut self) {}
}

/// How one [`ArtifactKind`] is installed and torn down on this node.
#[async_trait::async_trait]
pub trait ArtifactRuntime: Send + Sync {
    /// The artifact kind this runtime installs.
    fn kind(&self) -> ArtifactKind;

    /// Where installs of this kind land on disk, if anywhere — the path the provisioner's
    /// resource-eligibility check measures free disk at (`docs/design/artifact-library.md`
    /// §4.4). `None` (the default) means installs are not disk-resident (a WASM component
    /// lives in memory) and only the memory requirement is checked.
    fn resource_root(&self) -> Option<&std::path::Path> {
        None
    }

    /// SR3: the most memory one install of this kind may run with, in bytes, if this runtime caps it — the
    /// provisioner refuses at election an entry whose signed `mem_bytes` is above it (`memory_cap`). `None` (the
    /// default): the kind's memory is not set by the runtime (a blob, a model), and `mem_bytes` is only a headroom
    /// request.
    fn memory_cap(&self) -> Option<u64> {
        None
    }

    /// SR3 (#1047's review, M3): whether this runtime meters an entry of this kind, and the fuel budget an entry signed
    /// by `signer` would run under — `Some(None)` metered-capable but unbounded for that signer, `None` (the default)
    /// for a kind that runs no guest code under fuel (a blob). The provisioner refuses an entry when the attached host
    /// policy names a budget for its publisher and this says there is none.
    fn fuel_budget_for(&self, _signer: Option<&KeyId>) -> Option<Option<u64>> {
        None
    }

    /// Pull (from `source`), verify, and bring the artifact live. May be long-running (a
    /// multi-GB blob) — the provisioner runs it as a background task against an `Installing`
    /// reservation, never blocking the provision tick. The returned install must have a live inbound
    /// path (serve handler, probing runtime) once [`Installed::activate`] returns: the provisioner
    /// activates and then advertises the declared-provide in one hold, and a resolvable capability
    /// must always have a receiver behind it. Nothing the install returns may serve before
    /// `activate` (ER5-F1) — a direct caller of `install` calls it to start serving.
    async fn install(
        &self,
        entry: InstallableEntry,
        source: Arc<dyn ArtifactSource + Send + Sync>,
        ctx: RuntimeCtx,
        progress: ProgressFn,
    ) -> Result<Box<dyn Installed>, InstallError>;
}

/// Serve loop for one hosted WASM capability: owns the component [`Instance`] (wasmtime stores
/// are single-threaded, so one task per instance serialises calls) and answers each inbound RPC
/// by invoking the component's `handle` export and replying with its output.
/// What the serve loop needs to replace a trapped instance: a trap poisons a component instance
/// (wasmtime refuses to re-enter it), so a call stopped at its budget would otherwise leave a
/// dead install behind an advertised capability. The loop instantiates afresh from the install's
/// **compiled** component — never recompiling the bytes (row D: a payload that makes a guest trap
/// would otherwise buy a full Cranelift compile per request); the guest's in-memory state is lost
/// with the instance (its KV subtree is not — that lives in the node's store), and the record
/// names the stop.
struct Reinstantiate {
    host:      Arc<WasmHost>,
    component: wasmtime::component::Component,
    budget:    Option<u64>,
    /// SR3: the install's memory limit, so a replacement instance runs under the limit the first one did.
    memory_limit: usize,
}

/// The context an installed component's instance runs in — the first one and every replacement alike (SR3: one
/// constructor, so a replaced instance cannot run under a different memory limit).
///
/// `ns` is the namespace the install's state is confined to — [`state_namespace`], which is the entry's own for a live
/// install and `{ns}.shadow` for the shadow lane (SR6). It is the one field the KV imports (`get`, `set`, `delete`, through
/// `confine_key`) and `mesh.emit` (through `confine_kind`) read.
fn install_state(agent: &GossipAgent, ns: &Arc<str>, memory_limit: usize) -> HostState {
    HostState::new(agent.node_id().clone(), ns.clone(), agent.kv(), agent.mesh())
        .with_protected_kinds(agent.config().protected_rpc_kinds.iter().cloned())
        .with_memory_limit(memory_limit)
}

/// SR6: the namespace an install's KV subtree and signal family are confined to. A live install keeps its entry's
/// namespace; a shadow-lane install (`ctx.shadow`, D20) keeps `{ns}.shadow` ([`crate::provisioner::shadow_namespace`]),
/// so an unaccepted proposal neither reads nor writes the accepted incumbent's `comp/{node}/{ns}/…` and emits only under
/// `comp/{ns}.shadow/…`. Its advertised name and call kind are unchanged (`ns/{name}.shadow`).
fn state_namespace(namespace: &Arc<str>, shadow: bool) -> Arc<str> {
    if shadow {
        Arc::from(crate::provisioner::shadow_namespace(namespace))
    } else {
        Arc::clone(namespace)
    }
}

/// What one serve loop knows about the install it serves: the record's identity and the means to
/// replace a trapped instance.
struct Served {
    log:      InvocationLog,
    artifact: ArtifactId,
    provides: String,
    signer:   Option<KeyId>,
    /// The namespace its state is confined to ([`state_namespace`]), for a replacement instance.
    ns:       Arc<str>,
    again:    Reinstantiate,
    /// Set when the install goes — `uninstall`, `retire` or a drop (review finding 2; ER5): a call in
    /// flight then keeps running on its blocking thread, and must not replace its instance afterwards —
    /// no fresh store, no start-up code, for an install that is gone.
    gone:     Arc<std::sync::atomic::AtomicBool>,
}

impl Served {
    fn record(&self, outcome: InvocationOutcome) -> InvocationRecord {
        InvocationRecord { artifact: self.artifact, provides: self.provides.clone(), signer: self.signer, outcome }
    }

    fn fresh(&self, agent: &GossipAgent) -> Result<Instance, WasmHostError> {
        let state = install_state(agent, &self.ns, self.again.memory_limit);
        self.again.host.instantiate_compiled(&self.again.component, state, self.again.budget)
    }

    /// One call, on a blocking thread (see [`serve_loop`]): invoke, and when the call trapped,
    /// replace the poisoned instance. `None` for the instance ⇒ it could not be replaced and the
    /// serve task stops (the provisioner's probe withdraws and reinstalls).
    fn call(&self, agent: &GossipAgent, mut instance: Instance, payload: Vec<u8>) -> (Option<Instance>, Vec<u8>, InvocationOutcome) {
        self.again.host.note_serve_call_begun();
        let (result, outcome): (Vec<u8>, InvocationOutcome) = match instance.invoke("invoke", payload) {
            Ok(Ok(out)) => (out, InvocationOutcome::Completed),
            Ok(Err(e)) => (format!("component-error: {e}").into_bytes(), InvocationOutcome::ComponentError(e)),
            Err(e @ WasmHostError::FuelExhausted { budget }) => {
                (format!("host-error: {e}").into_bytes(), InvocationOutcome::FuelExhausted { budget })
            }
            Err(e @ WasmHostError::DeadlineExceeded { deadline_ms }) => {
                (format!("host-error: {e}").into_bytes(), InvocationOutcome::DeadlineExceeded { deadline_ms })
            }
            Err(e) => (format!("host-error: {e}").into_bytes(), InvocationOutcome::HostError(e.to_string())),
        };
        if matches!(outcome, InvocationOutcome::Completed | InvocationOutcome::ComponentError(_)) {
            return (Some(instance), result, outcome);
        }
        // The trapped instance cannot be entered again: replace it, or stop serving so the
        // provisioner's probe withdraws and reinstalls (restart ≡ provisioning).
        drop(instance);
        if self.gone.load(std::sync::atomic::Ordering::Acquire) {
            tracing::debug!(artifact = %self.artifact, provides = %self.provides, "trapped instance not replaced: the install is gone");
            return (None, result, outcome);
        }
        match self.fresh(agent) {
            Ok(fresh) => {
                tracing::info!(artifact = %self.artifact, provides = %self.provides, "trapped instance replaced with a fresh one");
                (Some(fresh), result, outcome)
            }
            Err(e) => {
                tracing::error!(artifact = %self.artifact, provides = %self.provides, error = %e,
                    "could not replace the trapped instance — the serve task stops; the probe will withdraw the install");
                (None, result, outcome)
            }
        }
    }
}

/// The `outcome` label of `mycelium_artifact_invocations_total` for one invocation.
fn outcome_label(outcome: &InvocationOutcome) -> &'static str {
    match outcome {
        InvocationOutcome::Completed => "completed",
        InvocationOutcome::ComponentError(_) => "component_error",
        InvocationOutcome::HostError(_) => "host_error",
        InvocationOutcome::FuelExhausted { .. } => "fuel_exhausted",
        InvocationOutcome::DeadlineExceeded { .. } => "deadline_exceeded",
    }
}

/// One call the MCP bridge hands its own install's serve loop **in process**: the arguments the MCP tool loop
/// admitted, and where the component's answer goes. See [`serve_loop`].
#[cfg(feature = "gateway")]
struct BridgedCall {
    payload: Vec<u8>,
    /// The component's answer: `Ok` its output when the call completed, `Err` the error text otherwise. Classed by
    /// the call's outcome, never by the bytes (ER23, R12-04): a completed output may begin with any text.
    reply:   tokio::sync::oneshot::Sender<Result<Vec<u8>, Vec<u8>>>,
}

/// The value a bridged tool registers under `tools/{name}/{node}` (ER23, R22): **the JSON Schema of its arguments**
/// itself, as `src/lib.rs`'s namespace table and `register_mcp_tool` say, with the tool's description as the
/// schema's own top-level `description` — where the gateway's `tools/list` reads it. Until ER23 this was a
/// `{description, inputSchema}` envelope, which the gateway then wrapped again, so a client saw the arguments one
/// level too deep. Flat here, so a gateway of any version lists it right. A component that describes no schema
/// gets `{"type": "object"}`; one whose `inputSchema` is not an object keeps the generic schema.
#[cfg(feature = "gateway")]
fn tool_schema(described: Option<&serde_json::Value>, generic: String) -> serde_json::Value {
    let mut schema = match described.map(|d| &d["inputSchema"]) {
        Some(s @ serde_json::Value::Object(_)) => s.clone(),
        _ => serde_json::json!({"type": "object"}),
    };
    // The component schema's own top-level `description` is kept; the tool's fills it only when absent (ER23, review
    // round 1) — a schema's words about its arguments are the component's to state.
    if schema.get("description").and_then(|d| d.as_str()).is_none() {
        let description = described.and_then(|d| d.get("description")).and_then(|s| s.as_str()).map(str::to_string).unwrap_or(generic);
        schema["description"] = serde_json::Value::String(description);
    }
    schema
}

/// A bridged call's answer as the MCP tool's result (ER23, R12-04): classed by the call's outcome, never by its
/// first bytes — a completed output is the tool's result whatever text it begins with. JSON when it parses, the
/// text otherwise.
#[cfg(feature = "gateway")]
fn bridged_result(out: Result<Vec<u8>, Vec<u8>>) -> Result<serde_json::Value, String> {
    match out {
        Ok(out) => Ok(serde_json::from_slice::<serde_json::Value>(&out)
            .unwrap_or_else(|_| serde_json::Value::String(String::from_utf8_lossy(&out).into_owned()))),
        Err(e) => Err(String::from_utf8_lossy(&e).into_owned()),
    }
}

/// The receiving end of an install's bridge, when the install is bridged as an MCP tool.
#[cfg(feature = "gateway")]
type Bridged = Option<tokio::sync::mpsc::Receiver<BridgedCall>>;
#[cfg(not(feature = "gateway"))]
type Bridged = ();

/// How many bridged calls may wait for the serve loop. The MCP tool loop runs one handler at a time, so one call
/// is in flight per tool; the rest is slack.
#[cfg(feature = "gateway")]
const BRIDGE_QUEUE: usize = 8;

/// How long the bridge waits for its component's answer.
#[cfg(feature = "gateway")]
const BRIDGE_TIMEOUT_MS: u64 = 30_000;

/// Test hook: a bridge timeout in place of [`BRIDGE_TIMEOUT_MS`] for the tool of one name.
#[cfg(all(test, feature = "gateway"))]
pub(crate) static TEST_BRIDGE_TIMEOUTS: Mutex<Vec<(String, u64)>> = Mutex::new(Vec::new());

#[cfg(feature = "gateway")]
fn bridge_timeout_ms(#[allow(unused_variables)] tool: &str) -> u64 {
    #[cfg(test)]
    if let Some((_, ms)) = TEST_BRIDGE_TIMEOUTS.lock().unwrap_or_else(|e| e.into_inner()).iter().find(|(t, _)| t == tool) {
        return *ms;
    }
    BRIDGE_TIMEOUT_MS
}

/// Who asked for a call, and so where its answer goes.
enum Asked {
    /// A request off the mesh, through `rpc_rx` — verified and, at an enforcing provider, decided there. Held until
    /// it is answered: its admission (a cohort place, registered work) lasts as long.
    Mesh(Box<mycelium::RpcRequest>),
    /// The MCP bridge, in process.
    #[cfg(feature = "gateway")]
    Bridge(tokio::sync::oneshot::Sender<Result<Vec<u8>, Vec<u8>>>),
}

impl Asked {
    /// `completed`: the guest call returned its output. The mesh's answer is the bytes alone, its `component-error:`
    /// and `host-error:` prefixes the `cap.invoke` wire convention; the bridge is told which it is.
    fn answer(self, agent: &GossipAgent, result: Vec<u8>, #[allow(unused_variables)] completed: bool) {
        match self {
            Asked::Mesh(req) => agent.service().rpc_respond(&req, result),
            // The tool's handler was dropped (its call cancelled, or timed out): nobody is waiting.
            #[cfg(feature = "gateway")]
            Asked::Bridge(reply) => {
                let _ = reply.send(if completed { Ok(result) } else { Err(result) });
            }
        }
    }
}

/// The next bridged call. Never resolves for an install with no bridge, or once the bridge's tool is gone.
#[cfg(feature = "gateway")]
async fn next_bridged(bridged: &mut Bridged) -> BridgedCall {
    if let Some(rx) = bridged.as_mut() {
        if let Some(call) = rx.recv().await {
            return call;
        }
        *bridged = None;
    }
    std::future::pending().await
}

/// Run one call on the install's instance and answer it. `false`: the serve task stops (the instance is gone and
/// could not be replaced, or its thread failed).
async fn serve_one(agent: &Arc<GossipAgent>, served: &Arc<Served>, slot: &mut Option<Instance>, payload: Vec<u8>, asked: Asked) -> bool {
    let Some(instance) = slot.take() else { return false };
    let (a, s) = (Arc::clone(agent), Arc::clone(served));
    let (next, result, outcome) = match tokio::task::spawn_blocking(move || s.call(&a, instance, payload)).await {
        Ok(done) => done,
        Err(e) => {
            // A panic inside the host (not a guest trap, which is an `Err`): the instance went
            // with it, so stop serving and let the probe withdraw the install. A cancellation
            // is the runtime shutting down (review finding 7) — not a failure.
            if e.is_cancelled() {
                tracing::debug!(artifact = %served.artifact, provides = %served.provides,
                    "the guest call was cancelled (runtime shutdown) — the serve task stops");
            } else {
                tracing::error!(artifact = %served.artifact, provides = %served.provides, error = %e,
                    "the guest call's thread failed — the serve task stops; the probe will withdraw the install");
            }
            let outcome = InvocationOutcome::HostError(format!("guest call thread: {e}"));
            asked.answer(agent, format!("host-error: guest call thread: {e}").into_bytes(), false);
            record_invocation(&served.log, served.record(outcome));
            return false;
        }
    };
    metrics::counter!("mycelium_artifact_invocations_total", "outcome" => outcome_label(&outcome)).increment(1);
    match &outcome {
        InvocationOutcome::FuelExhausted { budget } => {
            tracing::warn!(artifact = %served.artifact, provides = %served.provides, budget, "hosted component stopped at its fuel budget");
        }
        InvocationOutcome::DeadlineExceeded { deadline_ms } => {
            tracing::warn!(artifact = %served.artifact, provides = %served.provides, deadline_ms, "hosted component stopped at its call deadline");
        }
        _ => {}
    }
    let completed = matches!(outcome, InvocationOutcome::Completed);
    record_invocation(&served.log, served.record(outcome));
    asked.answer(agent, result, completed);
    *slot = next;
    slot.is_some()
}

/// Row D: guest code runs **off the runtime's worker threads** — each call (and the replacement of
/// a trapped instance, which runs the guest's start-up code) goes to `spawn_blocking`, the instance
/// moving there and back. One call at a time per install, as before (a store is single-threaded);
/// the serve task itself only awaits. A call is bounded by the host's deadline, so a blocking
/// thread is held for at most that long.
///
/// **It stops by `retire`, never by an abort** (ER5): before each request the loop checks the install's retire
/// channel, `biased` ahead of the receiver, and returns once it resolves — the install's sender sent or dropped, by
/// `uninstall`, `retire` or a plain drop. A call already running is awaited inside [`serve_one`], so it finishes and
/// is answered. Returning drops the receiver, so the kind has no receiver here any more, and what was still queued is
/// answered three ways (D5c):
/// - a request still awaiting a deferred provider check (`gateway` with `tls`) is refused
///   `authority_not_established` by the receiver's drop (`Drop for RpcRequestRx`);
/// - a bridged MCP tool call gets an immediate error, *the component is no longer served* (its reply channel closes);
/// - a mesh request already in the receiver's channel, or held by the `recv` the retire arm drops, is not answered:
///   its caller times out — `DeliveryUnknown`, never a negative.
///
/// **Two ways in, and only one of them is a door.** A request off the mesh arrives through `rpc_rx`, which verifies
/// its caller and — at an enforcing provider — decides it (`cap.invoke/…` is protected work there, 2026-11-14)
/// before this loop sees it. A `tool/{name}` install is also the MCP tool `{name}`: that call is decided by the MCP
/// tool loop, as the client that made it, and its handler hands the admitted arguments to this loop over a channel
/// **this process alone holds** (`bridged`). Until 2026-11-14 the handler made an RPC to this node instead, which
/// a provider that decides this family would have decided a second time, as the node. The channel is not a
/// request and carries no sender: nothing that arrives on the mesh — a frame naming this node as its sender
/// included — can reach it, so there is no "from this node" exemption for a member to forge.
async fn serve_loop(
    agent: Arc<GossipAgent>,
    instance: Instance,
    mut rx: mycelium::RpcRequestRx,
    served: Served,
    #[allow(unused_mut, unused_variables)] mut bridged: Bridged,
    mut retired: tokio::sync::oneshot::Receiver<()>,
) {
    let served = Arc::new(served);
    let mut slot = Some(instance);
    #[cfg(not(feature = "gateway"))]
    loop {
        // The retire channel first: a `recv` dropped here loses nothing the loop would still have served.
        let req = tokio::select! {
            biased;
            _ = &mut retired => return,
            req = rx.recv() => req,
        };
        let Some(req) = req else { return };
        let payload = req.payload().to_vec();
        if !serve_one(&agent, &served, &mut slot, payload, Asked::Mesh(Box::new(req))).await {
            return;
        }
    }
    #[cfg(feature = "gateway")]
    loop {
        // `recv` is not cancel-safe — it may hold a request whose provider check is still running — so one call of
        // it is kept across the bridged calls that arrive meanwhile, and replaced only once it has yielded. Only the
        // retire arm drops it unfinished, and then the loop ends (that request goes unanswered with the queue).
        let recv = rx.recv();
        tokio::pin!(recv);
        loop {
            let (payload, asked) = tokio::select! {
                biased;
                _ = &mut retired => return,
                req = &mut recv => match req {
                    Some(req) => (req.payload().to_vec(), Asked::Mesh(Box::new(req))),
                    None => return,
                },
                call = next_bridged(&mut bridged) => {
                    // Nobody waits for it any more: the tool's handler gave up, or was dropped when its call's
                    // authority lapsed or the call was cancelled — and the MCP loop has released that call's
                    // admission. A call that has not begun does not begin (#788's review, F1).
                    if call.reply.is_closed() {
                        continue;
                    }
                    (call.payload, Asked::Bridge(call.reply))
                }
            };
            let from_mesh = matches!(asked, Asked::Mesh(_));
            if !serve_one(&agent, &served, &mut slot, payload, asked).await {
                return;
            }
            if from_mesh {
                break;
            }
        }
    }
}

/// The [`ArtifactKind::WasmComponent`] runtime — the original install path (pull + verify +
/// instantiate + serve), relocated behind the trait unchanged. `WasmHost` is the engine *inside*
/// this runtime, not the definition of install.
pub struct WasmComponentRuntime {
    host:   Arc<WasmHost>,
    /// D19: who runs metered. `None` = every entry gets the host's own default budget, as before.
    policy: Option<FuelPolicy>,
    log:    InvocationLog,
    /// SR10: the catalogue's own live MCP registrations, per tool name (gateway builds).
    #[cfg(feature = "gateway")]
    bridged: BridgedTools,
}

/// **The catalogue's own MCP registrations, per tool name** (security review SR10): the registration ids a `tool/{name}`
/// install's bridge took, kept so that a later install of the same tool — a reinstall after a failed probe, an upgrade
/// — does not count its predecessor, still withdrawing, as holding the name. **"Own" is by name, per provisioner**: any
/// catalogue line providing `tool/x` counts as the same tool, as ER4 runs one build per name. Shared by a provisioner's
/// successive WASM runtimes ([`WasmComponentRuntime::with_bridged_tools`]). An id is forgotten once its registration
/// has been withdrawn, and a name's entry with its last id (SR10's review, L2), so the record holds only live
/// registrations. Lock-order row 89: a leaf.
#[cfg(feature = "gateway")]
pub(crate) type BridgedTools = Arc<BridgedToolsRecord>;

/// [`BridgedTools`]' record.
#[cfg(feature = "gateway")]
#[derive(Default)]
pub(crate) struct BridgedToolsRecord {
    ids: Mutex<std::collections::HashMap<Arc<str>, Vec<u64>>>,
    /// Woken each time an id is forgotten: tests await a withdrawal on it rather than a window.
    #[cfg(test)]
    forgotten: tokio::sync::Notify,
}

#[cfg(feature = "gateway")]
impl BridgedToolsRecord {
    fn lock(&self) -> std::sync::MutexGuard<'_, std::collections::HashMap<Arc<str>, Vec<u64>>> {
        self.ids.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// How many names have ids recorded.
    #[cfg(test)]
    pub(crate) fn names(&self) -> usize {
        self.lock().len()
    }

    /// The ids recorded for `name` (a snapshot).
    #[cfg(test)]
    pub(crate) fn ids(&self, name: &str) -> Vec<u64> {
        self.lock().get(name).cloned().unwrap_or_default()
    }
}

impl WasmComponentRuntime {
    pub fn new(host: Arc<WasmHost>) -> Self {
        Self {
            host,
            policy: None,
            log: Arc::new(Mutex::new(VecDeque::new())),
            #[cfg(feature = "gateway")]
            bridged: BridgedTools::default(),
        }
    }

    /// Share the catalogue's record of its own MCP registrations (SR10) with the runtime this one replaces, so a
    /// reinstall after a fuel-policy change still recognises its predecessor's registration as its own.
    #[cfg(feature = "gateway")]
    pub(crate) fn with_bridged_tools(mut self, bridged: BridgedTools) -> Self {
        self.bridged = bridged;
        self
    }

    /// Attach the fuel policy (D19). A budget in it needs a metered host
    /// ([`WasmHost::metered`] / [`WasmHost::with_fuel_per_call`]); an install on an unmetered host
    /// under a budget fails by name rather than running unbounded.
    pub fn with_fuel_policy(mut self, policy: FuelPolicy) -> Self {
        self.policy = Some(policy);
        self
    }

    /// Share this runtime's invocation log (so a provisioner can hand it out).
    pub fn with_invocation_log(mut self, log: InvocationLog) -> Self {
        self.log = log;
        self
    }

    /// The runtime's invocation log, newest last.
    pub fn invocations(&self) -> Vec<InvocationRecord> {
        self.log.lock().unwrap_or_else(|e| e.into_inner()).iter().cloned().collect()
    }
}

#[async_trait::async_trait]
impl ArtifactRuntime for WasmComponentRuntime {
    fn kind(&self) -> ArtifactKind {
        ArtifactKind::WasmComponent
    }

    fn memory_cap(&self) -> Option<u64> {
        Some(self.host.memory_cap())
    }

    fn fuel_budget_for(&self, signer: Option<&KeyId>) -> Option<Option<u64>> {
        // The budget `install` gives the entry, computed the same way.
        Some(match &self.policy {
            Some(p) => p.budget_for(signer),
            None => self.host.fuel_per_call(),
        })
    }

    async fn install(
        &self,
        entry: InstallableEntry,
        source: Arc<dyn ArtifactSource + Send + Sync>,
        ctx: RuntimeCtx,
        progress: ProgressFn,
    ) -> Result<Box<dyn Installed>, InstallError> {
        Ok(Box::new(self.install_component(entry, source, ctx, progress).await?))
    }
}

impl WasmComponentRuntime {
    /// [`ArtifactRuntime::install`]'s body, returning the concrete install (so a test can reach what it serves with).
    async fn install_component(
        &self,
        entry: InstallableEntry,
        source: Arc<dyn ArtifactSource + Send + Sync>,
        ctx: RuntimeCtx,
        progress: ProgressFn,
    ) -> Result<WasmInstalled, InstallError> {
        // SR3: the entry's signed `mem_bytes` is a request honoured only downward; `0` (undeclared) gets the
        // operator's cap. An entry above the cap never gets here — the provisioner refuses it at election.
        let memory_limit = self.host.instance_memory_limit(entry.requires.mem_bytes);
        // SR6: decided once, for the first instance and for every replacement (`Served.ns`), so a shadow that traps
        // is replaced in its own namespace too.
        let state_ns = state_namespace(&entry.provides.namespace, ctx.shadow);
        let make_state = {
            let (agent, ns) = (Arc::clone(&ctx.agent), Arc::clone(&state_ns));
            move || install_state(&agent, &ns, memory_limit)
        };
        // Components are small (well under the mesh frame cap): pull + verify + instantiate in
        // one step. Chunked/ranged pulls with incremental progress are the blob runtime's job.
        // The compiled component is kept so a trapped instance can be replaced without recompiling
        // (see `Reinstantiate`). ER25 (R12-06): the source's read is synchronous (a file, a cache, a
        // blocking HTTP fetch) and the hash is a pass over every byte, so both run on the blocking
        // pool, never on a runtime worker.
        let artifact = entry.artifact;
        let bytes = tokio::task::spawn_blocking(move || {
            let bytes = source
                .fetch(&artifact)
                .ok_or_else(|| WasmHostError::Fetch(format!("no source holds artifact {artifact}")))?;
            crate::artifact::verify_artifact(&bytes, &artifact).map_err(|e| WasmHostError::Verify(e.to_string()))?;
            Ok::<_, WasmHostError>(bytes)
        })
        .await
        .map_err(|e| InstallError::Host(format!("read thread: {e}")))??;
        // ER36 (R12-08): the completion tick reports the bytes verified, not the catalogue's `size_bytes`, which may state
        // none (0). A signed line that states a size is held to it.
        let fetched = bytes.len() as u64;
        entry.size_agrees(fetched).map_err(InstallError::Verify)?;
        let budget = match &self.policy {
            Some(p) => p.budget_for(entry.signer_id().as_ref()),
            None => self.host.fuel_per_call(),
        };
        // Zero-gaps Z4 (D4): a `tool/*` component may describe itself — kind `describe` answering
        // `{"description", "inputSchema"}` — and then the MCP tool carries the component's own schema
        // rather than the bridge's generic one. A component that does not answer (an error, or no
        // `inputSchema`) keeps the generic schema; the manifest line and its signature are untouched.
        // A shadow (D20) is never bridged: the MCP tool is where a `tool/*` component's demand
        // arrives, and the shadow lane takes none until a listed reviewer accepts the entry.
        #[cfg(feature = "gateway")]
        let bridge_tool = entry.provides.namespace.as_ref() == "tool" && !ctx.shadow;
        #[cfg(not(feature = "gateway"))]
        let bridge_tool = false;

        // Row D: compile, instantiate (the guest's start-up code) and the `describe` call all run off
        // the runtime's workers. The compiled component is kept for replacing a trapped instance.
        let host = Arc::clone(&self.host);
        let (component, instance, describe_out) = tokio::task::spawn_blocking(move || {
            let component = host.compile(&bytes)?;
            let mut instance = host.instantiate_compiled(&component, make_state(), budget)?;
            let describe_out = if bridge_tool {
                match instance.invoke("describe", b"{}".to_vec()) {
                    Ok(Ok(out)) => Some(out),
                    // A trapped `describe` poisons the instance; serve from a fresh one.
                    Ok(Err(_)) => None,
                    Err(_) => {
                        instance = host.instantiate_compiled(&component, make_state(), budget)?;
                        None
                    }
                }
            } else {
                None
            };
            Ok::<_, WasmHostError>((component, instance, describe_out))
        })
        .await
        .map_err(|e| InstallError::Host(format!("install thread: {e}")))??;
        progress(fetched, fetched);
        #[cfg(not(feature = "gateway"))]
        let _ = describe_out;
        #[cfg(feature = "gateway")]
        let described: Option<serde_json::Value> = describe_out
            .and_then(|out| serde_json::from_slice::<serde_json::Value>(&out).ok())
            .filter(|v| v.get("inputSchema").is_some());

        // ER5-F1: the receiver, the serve loop and the MCP tool are made in `activate`, which the provisioner calls
        // only once the reservation is confirmed, just before it advertises — so a resolvable `cap/` entry still
        // always has a live receiver behind it, and a stale install never has one.
        let invoke_kind = cap_invoke_kind(&entry.provides.namespace, &entry.provides.name);
        let provides = format!("{}/{}", entry.provides.namespace, entry.provides.name);
        let gone = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let served = Served {
            log: Arc::clone(&self.log),
            artifact: entry.artifact,
            provides,
            signer: entry.signer_id(),
            ns: state_ns,
            again: Reinstantiate { host: Arc::clone(&self.host), component, budget, memory_limit },
            gone: Arc::clone(&gone),
        };
        #[cfg(feature = "gateway")]
        let tool = if bridge_tool {
            let generic = format!("{} — an installed WASM component, bridged over mcp.invoke", entry.provides.name);
            let schema = tool_schema(described.as_ref(), generic);
            Some((entry.provides.name.clone(), schema))
        } else {
            None
        };
        Ok(WasmInstalled {
            pending: Some(PendingServe {
                agent: Arc::clone(&ctx.agent),
                invoke_kind,
                instance,
                served,
                #[cfg(feature = "gateway")]
                tool,
                #[cfg(feature = "gateway")]
                bridged: Arc::clone(&self.bridged),
                #[cfg(feature = "gateway")]
                trace: ctx.trace.clone().map(|t| (t, ctx.install_token)),
            }),
            serve: None,
            _retire: None,
            gone,
            #[cfg(feature = "gateway")]
            _mcp_tool: None,
        })
    }
}

/// What a WASM install starts serving with when it is activated (ER5-F1): built by `install`, consumed by
/// [`Installed::activate`]. Dropped unactivated — a stale install — it serves nothing.
struct PendingServe {
    agent:       Arc<GossipAgent>,
    invoke_kind: String,
    instance:    Instance,
    served:      Served,
    /// A `tool/{name}` install's MCP tool name and schema (gateway builds).
    #[cfg(feature = "gateway")]
    tool:        Option<(Arc<str>, serde_json::Value)>,
    /// The runtime's record of the catalogue's own MCP registrations (SR10).
    #[cfg(feature = "gateway")]
    bridged:     BridgedTools,
    /// The decision trace and the install token, for a refused bridge's `prov.activation` record (SR10's review, M1).
    #[cfg(feature = "gateway")]
    trace:       Option<(Arc<TraceCtx>, u64)>,
}

impl WasmInstalled {
    /// Register the receiver, spawn the serve loop, and — for a `tool/{name}` component — register its MCP tool, in that
    /// order (what `install` did before ER5-F1). Synchronous: called under the provisioner's lock.
    fn start_serving(&mut self, pending: PendingServe) {
        let PendingServe { agent, invoke_kind, instance, served, .. } = pending;
        #[cfg(feature = "gateway")]
        let (tool, catalogue_ids, trace) = (pending.tool, pending.bridged, pending.trace);
        let rx = agent.service().rpc_rx(invoke_kind);
        #[cfg(feature = "gateway")]
        let (bridge_tx, bridged) = if tool.is_some() {
            let (tx, rx) = tokio::sync::mpsc::channel::<BridgedCall>(BRIDGE_QUEUE);
            (Some(tx), Some(rx))
        } else {
            (None, None)
        };
        #[cfg(not(feature = "gateway"))]
        let bridged = ();
        let (retire, retired) = tokio::sync::oneshot::channel::<()>();
        self.serve = Some(tokio::spawn(serve_loop(Arc::clone(&agent), instance, rx, served, bridged, retired)));
        self._retire = Some(retire);
        #[cfg(feature = "gateway")]
        if let (Some((name, schema)), Some(bridge_tx)) = (tool, bridge_tx) {
            // The tool's handler runs only after the MCP tool loop has verified the caller and — at an enforcing
            // provider — decided the call as that caller (`run_mcp_tool_task`). It hands the admitted arguments to
            // this install's serve loop in process (see `serve_loop`): the call is decided once, as the client.
            let tool: Arc<str> = Arc::clone(&name);
            // A begun guest call is never interrupted (#788), so dropping this handler stops nothing: registered as a tool
            // that cannot stop, so a cancellable rule refuses a call to it rather than claim a stop (I4, 2026-11-15).
            //
            // SR10: only into a vacant name. A name the node already serves — the operator's declared bridge, the
            // application's native tool, a gateway-hosted tool — keeps its holder: the bridge is refused, counted and
            // logged, and the install still serves `cap.invoke/tool/{name}` (its own kind, decided at the provider
            // door). The catalogue's own earlier registrations of the name (a predecessor still withdrawing) do not
            // hold it. The ids are copied out, so the record's lock is never held while the registration takes the
            // registrations' lock; the new id is added under the record's lock, and forgotten under it once withdrawn —
            // `mine` (0 until recorded, `u64::MAX` once withdrawn) orders the two, so a registration withdrawn before it
            // was recorded is never recorded.
            //
            // The registration is yielding: the operator's declared `[[mcp_bridge]]` registers over it and serves the
            // name (SR10's review, M2); this one then stands by.
            let mut own = catalogue_ids.lock().get(&name).cloned().unwrap_or_default();
            let mine = Arc::new(std::sync::atomic::AtomicU64::new(0));
            let forget = {
                let (record, name, mine) = (Arc::clone(&catalogue_ids), Arc::clone(&name), Arc::clone(&mine));
                move || {
                    let mut ids = record.lock();
                    let id = mine.swap(u64::MAX, std::sync::atomic::Ordering::AcqRel);
                    if let Some(list) = ids.get_mut(&name) {
                        list.retain(|i| *i != id);
                        if list.is_empty() {
                            ids.remove(&name);
                        }
                    }
                    drop(ids);
                    #[cfg(test)]
                    record.forgotten.notify_waiters();
                }
            };
            let registered = agent.mcp().register_mcp_tool_unstoppable_vacant(Arc::clone(&name), schema, move |args: serde_json::Value| {
                let bridge_tx = bridge_tx.clone();
                let tool = Arc::clone(&tool);
                async move {
                    let (reply, answered) = tokio::sync::oneshot::channel();
                    let call = BridgedCall { payload: args.to_string().into_bytes(), reply };
                    // Thirty seconds, as the RPC this replaced waited; through the timer seam, so a recorded run replays.
                    let handed = async move {
                        bridge_tx.send(call).await.ok()?;
                        answered.await.ok()
                    };
                    let out = tokio::select! {
                        out = handed => out.ok_or_else(|| "bridge: the component is no longer served".to_string())?,
                        _ = mycelium::sim_seam::sleep_ms("wasm_host.bridge", bridge_timeout_ms(&tool)) => {
                            return Err(format!("bridge: {}", mycelium::RpcError::Timeout));
                        }
                    };
                    bridged_result(out)
                }
            }, &mut own, forget);
            match registered {
                Ok(handle) => {
                    // `own`'s last id is this registration's (pushed on success).
                    let id = own.last().copied().unwrap_or(0);
                    let mut ids = catalogue_ids.lock();
                    if mine.compare_exchange(0, id, std::sync::atomic::Ordering::AcqRel, std::sync::atomic::Ordering::Acquire).is_ok() {
                        ids.entry(Arc::clone(&name)).or_default().push(id);
                    }
                    drop(ids);
                    self._mcp_tool = Some(handle);
                }
                Err(mycelium::McpToolRefused::Held) => {
                    metrics::counter!("mycelium_artifact_tool_name_held_total").increment(1);
                    tracing::warn!(tool = %name,
                        "installed tool not bridged: the MCP name is held by a registration that is not the catalogue's — \
                         it keeps the name; the install serves cap.invoke/tool/{name} only (SR10)");
                    if let Some((t, token)) = &trace {
                        t.record("prov.activation", format!("install token {token}"), mycelium::decision::OutcomeKind::Refusal,
                            "tool_name_held", ["tool", name.as_ref()].join("/"), Vec::new(), None); // the capability, as activation targets name it
                    }
                }
                // Nothing written (the schema too large, the store full, the node shutting down): the store logged why.
                Err(_) => tracing::warn!(tool = %name, "installed tool not bridged: its MCP registration was not written"),
            }
        }
    }
}

/// A live, serving WASM component installation. **Dropping it stops it** (ER5): the retire sender
/// goes with it, and the serve loop returns before its next request — however the install leaves
/// (`uninstall`, `retire`, or a plain drop), and never by an abort, so a call it is running is answered.
struct WasmInstalled {
    /// What [`activate`](Installed::activate) starts serving with; `None` once activated (ER5-F1).
    pending: Option<PendingServe>,
    /// Read by the probe only: the serve task ends by itself once `_retire` is dropped. `None` until activated.
    serve: Option<tokio::task::JoinHandle<()>>,
    /// The serve loop's retire channel; never sent on — dropping it is the signal.
    _retire: Option<tokio::sync::oneshot::Sender<()>>,
    /// Shared with the serve loop's `Served::gone`: set as the install goes, so a call still running
    /// on its blocking thread does not replace its instance.
    gone:  Arc<std::sync::atomic::AtomicBool>,
    /// X2: a `tool/{name}` component is also an MCP tool `{name}` (`tools/{name}/{node}` in KV,
    /// `tools/call` over `mcp.invoke`), handed to the component's serve loop in process. Dropped with the
    /// install, so the tool disappears with the capability. Needs the node's gateway feature.
    #[cfg(feature = "gateway")]
    _mcp_tool: Option<mycelium::McpToolHandle>,
}

impl Installed for WasmInstalled {
    /// Serving: activated, and the serve loop still runs.
    fn probe(&self) -> bool {
        self.serve.as_ref().is_some_and(|s| !s.is_finished())
    }

    fn activate(&mut self) {
        if let Some(pending) = self.pending.take() {
            self.start_serving(pending);
        }
    }

    /// Nothing is placed, so this is the drop; `retire` (the default) is the same.
    fn uninstall(self: Box<Self>) {}
}

impl Drop for WasmInstalled {
    fn drop(&mut self) {
        // Before `_retire` drops (fields drop after this body): a trapped call still on its thread
        // finds the install gone and makes no fresh instance.
        self.gone.store(true, std::sync::atomic::Ordering::Release);
    }
}

/// The [`ArtifactKind::Blob`] runtime — **place-and-probe** install for artifacts a node-local
/// runtime consumes from disk (LLM/ONNX weights, data packs; design §4.2, §5).
///
/// Install = pull → verify → **place** at `{place_dir}/{artifact-hex}`, complete-or-absent
/// (temp write + rename, hash checked before the rename — a crash mid-pull leaves no partial
/// placed file). When the source supports ranged reads ([`RangedArtifactSource`](crate::RangedArtifactSource)) the pull
/// **streams chunk-by-chunk with real progress** — a multi-GB blob never materialises in
/// memory; otherwise it falls back to whole-bytes `fetch`. After placement an optional
/// **activation** hook hands the file to the local runtime (an Ollama load, an onnxruntime
/// session); the capability's health is the **probe** (default: the placed file exists —
/// override with e.g. "does the local runtime answer").
pub struct BlobRuntime {
    place_dir:   std::path::PathBuf,
    chunk_bytes: u64,
    probe:       Arc<ProbeFn>,
    activate:    Option<Arc<ActivateFn>>,
    entry_activate: Option<Arc<EntryActivateFn>>,
    /// Which install owns each placed path (ER5-F2): the newest install token that started for it or placed it.
    /// `uninstall` removes the file only for its owner, so a withdrawn install that finishes late never deletes the
    /// file a newer reservation of the same artifact placed or reuses. Lock-order row (`BlobRuntime::placements`): a
    /// leaf, taken alone.
    placements:  Placements,
}

/// Per placed path, the install token that owns it ([`BlobRuntime`]'s `placements`).
type Placements = Arc<Mutex<std::collections::HashMap<std::path::PathBuf, u64>>>;

/// Record `token` as `path`'s owner unless a newer install already is: install tokens rise, so the newest
/// reservation wins whichever order its task and an older one's reach this.
fn claim_placement(placements: &Placements, path: &std::path::Path, token: u64) {
    let mut owners = placements.lock().unwrap_or_else(|e| e.into_inner());
    let owner = owners.entry(path.to_path_buf()).or_insert(token);
    *owner = (*owner).max(token);
}

/// Post-placement activation that sees the whole entry (X2) — see
/// [`BlobRuntime::with_entry_activation`]. It may return a health flag: the install's probe then
/// also requires the flag, and whoever holds the other end (a stem's re-probe task) keeps it
/// current. The probe only *reads* the flag, so nothing slow runs under the provisioner's lock.
pub type EntryActivateFn = dyn Fn(&InstallableEntry, &std::path::Path, &ActivationCtx) -> Result<Option<Arc<std::sync::atomic::AtomicBool>>, String>
    + Send
    + Sync;

/// Health probe over the placed blob's path — see [`BlobRuntime::with_probe`].
pub type ProbeFn = dyn Fn(&std::path::Path) -> bool + Send + Sync;
/// Post-placement activation hook — see [`BlobRuntime::with_activation`].
pub type ActivateFn = dyn Fn(&std::path::Path) -> Result<(), String> + Send + Sync;

/// Default pull chunk: 4 MiB.
const DEFAULT_BLOB_CHUNK_BYTES: u64 = 4 * 1024 * 1024;

impl BlobRuntime {
    /// A blob runtime placing artifacts under `place_dir` (created on first install). Default
    /// probe: the placed file exists.
    pub fn new(place_dir: impl Into<std::path::PathBuf>) -> Self {
        Self {
            place_dir:   place_dir.into(),
            chunk_bytes: DEFAULT_BLOB_CHUNK_BYTES,
            probe:       Arc::new(|path| path.exists()),
            activate:    None,
            entry_activate: None,
            placements:  Arc::new(Mutex::new(std::collections::HashMap::new())),
        }
    }

    /// Activation keyed on the entry (its capability, its content address), run on the blocking
    /// pool after placement, before the capability goes live. An `Err` fails the install (the
    /// placed file stays; the next round retries). An `Ok(Some(flag))` gates the probe on the flag.
    pub fn with_entry_activation(
        mut self,
        activate: impl Fn(&InstallableEntry, &std::path::Path, &ActivationCtx) -> Result<Option<Arc<std::sync::atomic::AtomicBool>>, String>
            + Send
            + Sync
            + 'static,
    ) -> Self {
        self.entry_activate = Some(Arc::new(activate));
        self
    }

    /// Override the ranged-pull chunk size (min 1; tests use tiny chunks to exercise streaming).
    pub fn with_chunk_bytes(mut self, chunk_bytes: u64) -> Self {
        self.chunk_bytes = chunk_bytes.max(1);
        self
    }

    /// Hook run after place + verify, before the capability goes live — hand the file to the
    /// node-local runtime (trigger a model load, open a session). An `Err` fails the install
    /// (the placed file stays for the retry — the pull is already verified).
    pub fn with_activation(
        mut self,
        activate: impl Fn(&std::path::Path) -> Result<(), String> + Send + Sync + 'static,
    ) -> Self {
        self.activate = Some(Arc::new(activate));
        self
    }

    /// Override the health probe (default: placed file exists). This is what gates the
    /// capability: "the local runtime actually answers", not "bytes are on disk".
    pub fn with_probe(
        mut self,
        probe: impl Fn(&std::path::Path) -> bool + Send + Sync + 'static,
    ) -> Self {
        self.probe = Arc::new(probe);
        self
    }
}

/// Pull `id` from `source` into `tmp`, hashing as it goes: streamed in `chunk_bytes` ranges
/// when the source supports it (progress per chunk), whole-bytes otherwise (one progress
/// tick). The hash must equal the content address or the temp file is removed and the pull
/// fails — the source is untrusted either way. Once `abandoned` is set — the install's future was dropped, at its
/// deadline (ER4-F1) — the pull stops at its next piece and removes the temp file, rather than finishing one nobody
/// will place.
fn pull_to_temp(
    source: &(dyn ArtifactSource + Send + Sync),
    entry: &InstallableEntry,
    chunk_bytes: u64,
    tmp: &std::path::Path,
    progress: &ProgressFn,
    abandoned: &std::sync::atomic::AtomicBool,
) -> Result<(), InstallError> {
    let id = &entry.artifact;
    let gone = || abandoned.load(std::sync::atomic::Ordering::Acquire);
    let abandon = || InstallError::Fetch("the install was abandoned (its deadline passed): the pull stops here".into());
    use sha2::{Digest, Sha256};
    use std::io::Write;

    let result = (|| -> Result<(), InstallError> {
        if let Some(ranged) = source.as_ranged()
            && let Some(total) = ranged.size(id)
        {
            // Before a byte is pulled: a source that has some other size has some other artifact.
            entry.size_agrees(total).map_err(InstallError::Verify)?;
            let mut file = std::fs::File::create(tmp)
                .map_err(|e| InstallError::Place(format!("create temp: {e}")))?;
            let mut hasher = Sha256::new();
            let mut fetched = 0u64;
            while fetched < total {
                let want = chunk_bytes.min(total - fetched);
                let chunk = ranged
                    .fetch_range(id, fetched, want)
                    .ok_or_else(|| InstallError::Fetch(format!("ranged read failed at {fetched}")))?;
                if chunk.is_empty() {
                    return Err(InstallError::Fetch(format!(
                        "source returned an empty range at {fetched}/{total}"
                    )));
                }
                if gone() {
                    return Err(abandon());
                }
                hasher.update(&chunk);
                file.write_all(&chunk).map_err(|e| InstallError::Place(format!("write temp: {e}")))?;
                fetched += chunk.len() as u64;
                progress(fetched, total);
            }
            let digest: [u8; 32] = hasher.finalize().into();
            if crate::artifact::ArtifactId::from_bytes(digest) != *id {
                return Err(InstallError::Verify("streamed bytes do not hash to the content address".into()));
            }
        } else {
            let bytes = source
                .fetch(id)
                .ok_or_else(|| InstallError::Fetch(format!("no source holds artifact {id}")))?;
            if gone() {
                return Err(abandon());
            }
            crate::artifact::verify_artifact(&bytes, id)
                .map_err(|e| InstallError::Verify(e.to_string()))?;
            entry.size_agrees(bytes.len() as u64).map_err(InstallError::Verify)?;
            std::fs::write(tmp, &bytes).map_err(|e| InstallError::Place(format!("write temp: {e}")))?;
            let len = bytes.len() as u64;
            progress(len, len);
        }
        Ok(())
    })();

    if result.is_err() {
        std::fs::remove_file(tmp).ok();
    }
    result
}

#[async_trait::async_trait]
impl ArtifactRuntime for BlobRuntime {
    fn kind(&self) -> ArtifactKind {
        ArtifactKind::Blob
    }

    fn resource_root(&self) -> Option<&std::path::Path> {
        Some(&self.place_dir)
    }

    async fn install(
        &self,
        entry: InstallableEntry,
        source: Arc<dyn ArtifactSource + Send + Sync>,
        ctx: RuntimeCtx,
        progress: ProgressFn,
    ) -> Result<Box<dyn Installed>, InstallError> {
        std::fs::create_dir_all(&self.place_dir)
            .map_err(|e| InstallError::Place(format!("create place dir: {e}")))?;
        let dest = self.place_dir.join(entry.artifact.to_hex());
        // ER5-F2: this install owns the path from its start, so an older install of the same artifact — withdrawn
        // while it pulled, finishing late — leaves the file this one places, or reuses, where it is.
        claim_placement(&self.placements, &dest, ctx.install_token);
        let token = ctx.install_token;

        // Fail fast before a multi-GB pull if the declared footprint provably can't land.
        // Advisory only (time-of-check): the eligibility gate applies headroom *policy*; this
        // is the absolute impossibility check, and a mid-pull ENOSPC still fails cleanly
        // (temp-write + rename ⇒ complete-or-absent, the reservation drops, a later round
        // retries — possibly on a node that fits).
        if entry.requires.disk_bytes > 0 && !dest.exists() {
            use crate::resources::ResourceProbe;
            if let Some(avail) =
                crate::resources::SystemResourceProbe::new().available_disk_bytes(&self.place_dir)
                && entry.requires.disk_bytes > avail
            {
                return Err(InstallError::Resources(format!(
                    "insufficient disk at {}: artifact requires {} bytes, {} available",
                    self.place_dir.display(),
                    entry.requires.disk_bytes,
                    avail
                )));
            }
        }

        // Set when this future is dropped — the provisioner's install deadline (ER4-F1): work this install handed to a
        // blocking thread (the pull, the entry activation) sees it and undoes or refuses what it would leave behind.
        struct Abandon(Arc<std::sync::atomic::AtomicBool>);
        impl Drop for Abandon {
            fn drop(&mut self) {
                self.0.store(true, std::sync::atomic::Ordering::Release);
            }
        }
        let abandoned = Abandon(Arc::new(std::sync::atomic::AtomicBool::new(false)));

        if dest.exists() {
            // Content-addressed name ⇒ already placed and verified; reactivate only. ER36 (R21, R12-08's second
            // site): the completion tick reports the placed file's length, not the catalogue's `size_bytes`;
            // a length that cannot be read is reported unknown (`0`), as `ProgressFn` defines it.
            let placed = dest.metadata().map(|m| m.len()).unwrap_or(0);
            if placed != 0 {
                entry.size_agrees(placed).map_err(InstallError::Verify)?;
            }
            progress(placed, placed);
        } else {
            static TMP_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
            let tmp = self.place_dir.join(format!(
                ".tmp-{}-{}-{}",
                entry.artifact.to_hex(),
                std::process::id(),
                TMP_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
            ));
            // The pull is synchronous I/O (ranged reads + file writes + hashing) — run it on
            // the blocking pool so a multi-GB stream never stalls the async workers. The rename is on that
            // thread too, after the pull (ER4-F1): if this future is dropped — the provisioner's install deadline —
            // the thread runs on, sees `abandoned` at its next piece and removes its temp file, and a pull that had
            // already finished still places its verified file (content-addressed: the next install reuses it).
            // Before, the rename followed the await here, so a dropped future left the finished temp file behind.
            let pull = {
                let source = Arc::clone(&source);
                let line = entry.clone();
                let chunk = self.chunk_bytes;
                let (tmp, dest) = (tmp.clone(), dest.clone());
                let progress = Arc::clone(&progress);
                let abandoned = Arc::clone(&abandoned.0);
                let placements = Arc::clone(&self.placements);
                tokio::task::spawn_blocking(move || {
                    pull_to_temp(&*source, &line, chunk, &tmp, &progress, &abandoned)?;
                    std::fs::rename(&tmp, &dest).map_err(|e| InstallError::Place(format!("place blob: {e}")))?;
                    // A stale install that places after a newer one's claim stays a non-owner; one that places after
                    // the owner's uninstall owns what it placed, so its own uninstall removes it.
                    claim_placement(&placements, &dest, token);
                    Ok::<(), InstallError>(())
                })
            };
            pull.await.map_err(|e| InstallError::Host(format!("pull task: {e}")))??;
        }

        // ER25 (R21): the path-only hook runs on the blocking pool, as the entry hook below does — it
        // hands a file to a local runtime (a model load), which may take as long as it takes.
        if let Some(activate) = &self.activate {
            let (activate, dest) = (Arc::clone(activate), dest.clone());
            tokio::task::spawn_blocking(move || activate(&dest))
                .await
                .map_err(|e| InstallError::Host(format!("activation task: {e}")))?
                .map_err(InstallError::Activation)?;
        }
        let health = match &self.entry_activate {
            Some(activate) => {
                let (activate, entry, dest) = (Arc::clone(activate), entry.clone(), dest.clone());
                let actx = ActivationCtx { install_token: ctx.install_token, trace: ctx.trace.clone() };
                let abandoned = Arc::clone(&abandoned.0);
                // A hook still running when the install is abandoned (its deadline) runs to its end — a command
                // cannot be taken back — but what it hands back is refused: its health flag is cleared, so nothing
                // re-probes it as live (a stem's watch list drops an entry whose flag nobody else holds), and no
                // `Installed` holds it. The local runtime keeps what the command loaded (no unload is declared).
                tokio::task::spawn_blocking(move || {
                    let health = activate(&entry, &dest, &actx)?;
                    if abandoned.load(std::sync::atomic::Ordering::Acquire) {
                        if let Some(h) = &health {
                            h.store(false, std::sync::atomic::Ordering::Release);
                        }
                        return Err("the install was abandoned (its deadline passed) while its activation ran: refused".to_string());
                    }
                    Ok(health)
                })
                    .await
                    .map_err(|e| InstallError::Host(format!("activation task: {e}")))?
                    .map_err(InstallError::Activation)?
            }
            None => None,
        };

        Ok(Box::new(BlobInstalled { path: dest, probe: Arc::clone(&self.probe), health, token, placements: Arc::clone(&self.placements) }))
    }
}

/// A placed (and activated) blob installation.
struct BlobInstalled {
    path:   std::path::PathBuf,
    probe:  Arc<ProbeFn>,
    health: Option<Arc<std::sync::atomic::AtomicBool>>,
    /// This install's token and the runtime's owners: `uninstall` removes the file only while this install owns it.
    token:      u64,
    placements: Placements,
}

impl Installed for BlobInstalled {
    fn probe(&self) -> bool {
        (self.probe)(&self.path) && self.health.as_ref().is_none_or(|h| h.load(std::sync::atomic::Ordering::Relaxed))
    }

    /// Removes the placed file only while this install owns it (ER5-F2): a withdrawn install that finished after a
    /// newer reservation of the same artifact started leaves the newer one's file. The check and the removal sit in
    /// one hold of the owners' lock, so a newer install's claim lands either before (the file stays) or after (it
    /// finds no file and pulls).
    fn uninstall(self: Box<Self>) {
        let mut owners = self.placements.lock().unwrap_or_else(|e| e.into_inner());
        if owners.get(&self.path) == Some(&self.token) {
            owners.remove(&self.path);
            // The activation's rendered copy goes with the placed file (R14-06): it is derived from this path, so it
            // has the same owner, and nothing else removes it.
            for placed in [self.path.clone(), crate::activation::rendered_path(&self.path)] {
                std::fs::remove_file(placed).ok();
            }
        }
    }

    /// A stop keeps the placed file: the next install of this artifact reuses it (`dest.exists()` in
    /// [`BlobRuntime::install`]) rather than pulling it again.
    fn retire(self: Box<Self>) {}
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::artifact::{ArtifactId, FsLibrarySource, RangedArtifactSource};
    use crate::catalog::InstallableEntry;
    use bytes::Bytes;
    use mycelium::Capability;
    use std::sync::Mutex;

    /// The invoke kind is the `cap.invoke/` family that a verifying provider requires an OIDC user's exchanged token for
    /// (identity-and-lifecycle I5; the maintainer's decision of 2026-11-11 on #759's Q1). `mycelium`'s
    /// `exchanged_token::CAP_INVOKE_PREFIX` matches this prefix; a change to the kind's shape changes both.
    #[test]
    fn the_invoke_kind_is_the_family_an_oidc_user_needs_an_exchanged_token_for() {
        assert_eq!(cap_invoke_kind("text", "echo"), "cap.invoke/text/echo");
        assert!(cap_invoke_kind("ns", "n").starts_with("cap.invoke/"));
    }

    fn scratch_dir(tag: &str) -> std::path::PathBuf {
        static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!(
            "mycelium-blob-runtime-{tag}-{}-{}",
            std::process::id(),
            SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// #738's review, finding 8: every record `TraceCtx` made carried `rule_revision` 1, whatever the
    /// rule's descriptor said, so a replay comparison could not see a rule change, a bundle's
    /// `coverage.json` (which reads the descriptors) disagreed with its own records, and the exported
    /// spans named the wrong revision. A record now carries its rule's revision from `rules::RULES`.
    /// Seen failing first: the first rule above revision 1 in the table, `prov.promotion` (2), recorded 1.
    #[test]
    fn a_trace_record_carries_its_rules_revision() {
        let sink = Arc::new(mycelium::decision::DecisionSink::default());
        let ctx = TraceCtx { sink: Arc::clone(&sink), node: "n".into(), build: "b".into(), config_digest: "d".into(), profile: None };
        // The test bites only while some rule is above revision 1 (today `prov.activation` and
        // `prov.probe` and `prov.eligible` are at 3, `prov.presence_floor` at 4, others at 2).
        assert!(crate::rules::RULES.iter().any(|r| r.revision > 1), "no rule above revision 1: this test checks nothing");
        for r in crate::rules::RULES {
            ctx.record(r.id, "t".into(), mycelium::decision::OutcomeKind::Action, "x", "target".into(), Vec::new(), None);
        }
        let records = sink.snapshot();
        assert_eq!(records.len(), crate::rules::RULES.len());
        for (record, descriptor) in records.iter().zip(crate::rules::RULES) {
            assert_eq!(record.rule_revision, descriptor.revision, "{} records the revision its descriptor states", descriptor.id);
        }
    }

    /// Unstarted agent — the blob runtime never touches the mesh; `RuntimeCtx` just needs one.
    fn idle_ctx() -> RuntimeCtx {
        let port = mycelium::test_util::alloc_port();
        let id = mycelium::NodeId::new("127.0.0.1", port).unwrap();
        let agent = Arc::new(GossipAgent::new(
            id,
            {
                let mut cfg = mycelium::GossipConfig::default();
                cfg.bind_port = port;
                cfg
            },
        ));
        RuntimeCtx { agent, trace: None, install_token: 0, shadow: false }
    }

    /// SR6: **a shadow emits only in its own family**, `comp/{ns}.shadow/…`, and keeps its KV in `comp/{node}/{ns}.shadow/…`.
    /// Pinned at the constructor every WASM install's instance is built with — the first and every replacement
    /// (`install_state` over `state_namespace`, as `WasmComponentRuntime::install` and `Served::fresh` call them) — not
    /// through a guest: no committed fixture component emits. A live install of `text` emits `comp/text/…` and not the
    /// shadow's family; a shadow of `text` emits `comp/text.shadow/…` and not the incumbent's. Seen failing first with
    /// `state_namespace` returning the entry's namespace for a shadow (before SR6): the shadow's emit in
    /// `comp/text/…` was allowed.
    #[tokio::test]
    async fn a_shadow_emits_only_in_its_own_family() {
        let mut agent = None;
        for _ in 0..16 {
            let port = mycelium::test_util::alloc_port();
            let id = mycelium::NodeId::new("127.0.0.1", port).unwrap();
            let a = Arc::new(GossipAgent::new(id, {
                let mut cfg = mycelium::GossipConfig::default();
                cfg.bind_port = port;
                cfg
            }));
            if a.start().await.is_ok() {
                agent = Some(a);
                break;
            }
        }
        let agent = agent.expect("a gossip port");
        let text: Arc<str> = Arc::from("text");
        let mut shadow_rx = agent.mesh().signal_rx("comp/text.shadow/seen");
        let mut shadow = install_state(&agent, &state_namespace(&text, true), 1 << 20);
        let mut live = install_state(&agent, &state_namespace(&text, false), 1 << 20);
        assert_eq!(shadow.emit("comp/text/seen", b"x".to_vec()), Err(crate::confine::ConfinementError::ForeignKind),
            "a shadow emitted in the incumbent's family");
        assert_eq!(shadow.emit("comp/text.shadow/seen", b"shadow".to_vec()), Ok(()));
        assert_eq!(live.emit("comp/text/seen", b"x".to_vec()), Ok(()));
        assert_eq!(live.emit("comp/text.shadow/seen", b"x".to_vec()), Err(crate::confine::ConfinementError::ForeignKind),
            "the incumbent emitted in the shadow's family");
        let got = tokio::time::timeout(std::time::Duration::from_secs(5), shadow_rx.recv())
            .await
            .expect("the shadow's emit in its own family arrives")
            .expect("channel open");
        assert_eq!(got.payload.as_ref(), b"shadow");

        shadow.kv_set("k", b"shadow".to_vec()).expect("a relative key");
        assert_eq!(agent.kv().get(&format!("comp/{}/text.shadow/k", agent.node_id())).as_deref(), Some(&b"shadow"[..]));
        assert_eq!(agent.kv().get(&format!("comp/{}/text/k", agent.node_id())), None, "a shadow wrote the incumbent's subtree");
        assert_eq!(live.kv_get("k").expect("a relative key"), None, "the incumbent read the shadow's write");
        agent.shutdown().await;
    }

    /// SR6 review, F1: **a shadow's replacement instance keeps the shadow's namespace.** A trapped instance (fuel,
    /// deadline) is replaced by `Served::fresh`, which builds its state from `Served.ns`, not from the first instance's.
    /// A shadow install of the echo component is made; its first instance and the replacement `fresh()` builds are each
    /// called, and each writes `last-input` under `comp/{node}/text.shadow/`, never `comp/{node}/text/`. Seen failing
    /// first with `Served.ns` planted to the entry's namespace: the replacement wrote the incumbent's subtree.
    #[tokio::test]
    async fn a_shadows_replacement_instance_keeps_the_shadows_namespace() {
        const ECHO_COMPONENT: &[u8] = include_bytes!("../tests/fixtures/echo_component.wasm");
        let mut agent = None;
        for _ in 0..16 {
            let port = mycelium::test_util::alloc_port();
            let id = mycelium::NodeId::new("127.0.0.1", port).unwrap();
            let a = Arc::new(GossipAgent::new(id, {
                let mut cfg = mycelium::GossipConfig::default();
                cfg.bind_port = port;
                cfg
            }));
            if a.start().await.is_ok() {
                agent = Some(a);
                break;
            }
        }
        let agent = agent.expect("a gossip port");
        let runtime = WasmComponentRuntime::new(Arc::new(WasmHost::new().expect("engine")));
        let mut source = crate::InMemorySource::new();
        let id = source.insert(ECHO_COMPONENT.to_vec());
        // As the provisioner's shadow lane hands it over: the shadow name, and `shadow` set.
        let entry = InstallableEntry::new(Capability::new("text", "echo.shadow"), id);
        let ctx = RuntimeCtx { agent: Arc::clone(&agent), trace: None, install_token: 0, shadow: true };
        let mut installed = runtime.install_component(entry, Arc::new(source), ctx, Arc::new(|_, _| {})).await.expect("install");
        let pending = installed.pending.as_mut().expect("not yet activated");
        let key = |ns: &str| format!("comp/{}/{ns}/last-input", agent.node_id());

        // The first instance, the one `install` made.
        drop(pending.instance.invoke("invoke", b"first".to_vec()).expect("no trap"));
        assert_eq!(agent.kv().get(&key("text.shadow")).as_deref(), Some(&b"first"[..]));

        let mut replacement = pending.served.fresh(&agent).expect("a replacement instance");
        drop(replacement.invoke("invoke", b"replacement".to_vec()).expect("no trap"));
        assert_eq!(agent.kv().get(&key("text")), None, "the shadow's replacement instance wrote the incumbent's subtree");
        assert_eq!(agent.kv().get(&key("text.shadow")).as_deref(), Some(&b"replacement"[..]),
            "the replacement writes in the shadow's own subtree");
        agent.shutdown().await;
    }

    type ProgressLog = Arc<Mutex<Vec<(u64, u64)>>>;

    fn recording_progress() -> (ProgressFn, ProgressLog) {
        let log: ProgressLog = Arc::new(Mutex::new(Vec::new()));
        let l = Arc::clone(&log);
        (Arc::new(move |f, t| l.lock().unwrap().push((f, t))), log)
    }

    /// Review finding 3: the invocation counter names a deadline stop by its own label. Planted:
    /// with the arm mapped to `host_error` this fails.
    #[test]
    fn a_deadline_stop_has_its_own_metric_label() {
        assert_eq!(outcome_label(&InvocationOutcome::DeadlineExceeded { deadline_ms: 5 }), "deadline_exceeded");
        assert_eq!(outcome_label(&InvocationOutcome::FuelExhausted { budget: 5 }), "fuel_exhausted");
    }

    /// Review finding 2: an install that is gone never makes another instance. A call in flight
    /// when the install is uninstalled runs on its blocking thread until it returns or reaches its
    /// deadline; when it trapped, the serve loop used to replace the instance anyway — a fresh
    /// store, the guest's start-up code, a KV-capable host state — for nothing. Seen failing
    /// first: see the commit.
    #[tokio::test]
    async fn an_uninstalled_install_does_not_reinstantiate_after_its_in_flight_call_traps() {
        const SPIN_COMPONENT: &[u8] = include_bytes!("../tests/fixtures/spin_component.wasm");
        let mut agent = None;
        for _ in 0..16 {
            let port = mycelium::test_util::alloc_port();
            let id = mycelium::NodeId::new("127.0.0.1", port).unwrap();
            let a = Arc::new(GossipAgent::new(id, {
                let mut cfg = mycelium::GossipConfig::default();
                cfg.bind_port = port;
                cfg
            }));
            if a.start().await.is_ok() {
                agent = Some(a);
                break;
            }
        }
        let agent = agent.expect("a gossip port");
        let host = Arc::new(WasmHost::new().expect("engine").with_call_deadline(Some(std::time::Duration::from_millis(300))));
        let runtime = WasmComponentRuntime::new(Arc::clone(&host));
        let mut source = crate::InMemorySource::new();
        let id = source.insert(SPIN_COMPONENT.to_vec());
        let entry = InstallableEntry::new(Capability::new("text", "spin"), id);
        let ctx = RuntimeCtx { agent: Arc::clone(&agent), trace: None, install_token: 0, shadow: false };
        let mut installed = runtime.install(entry, Arc::new(source), ctx, Arc::new(|_, _| {})).await.expect("install");
        installed.activate();
        assert_eq!(host.instantiations(), 1);

        let caller = Arc::clone(&agent);
        let call = tokio::spawn(async move {
            let _ = caller
                .service()
                .rpc_call(caller.node_id().clone(), cap_invoke_kind("text", "spin"), b"x".to_vec(), std::time::Duration::from_secs(2))
                .await;
        });
        tokio::time::sleep(std::time::Duration::from_millis(100)).await; // the call is in flight
        installed.uninstall();
        // Past the call's deadline, and past the time a replacement would take.
        tokio::time::sleep(std::time::Duration::from_millis(1200)).await;
        assert_eq!(host.instantiations(), 1, "an uninstalled install made a fresh instance after its call trapped");
        let _ = call.await;
        agent.shutdown().await;
    }

    /// **ER5-F1's mechanism, at the runtime (ER10):** two installs of one `tool/{name}` on one node — a new stem's
    /// build and a stopped stem's install that finished late — each register `tools/{name}/{node}`. Retiring the
    /// first must leave the other's tool discoverable and callable; until ER10 its `McpToolHandle` drop tombstoned
    /// the key for both, and `tools/` is written once, so the live tool stayed undiscoverable. The last retirement
    /// removes it. Seen failing first: "the first install's retirement withdrew the live install's tool".
    ///
    /// SR10: the second install bridges only into a vacant name, and the first install's live registration is the
    /// catalogue's own (`BridgedTools`), so it does not hold the name against the second — the overlap a reinstall, a
    /// promotion or an upgrade passes through. Seen failing first with the record not consulted (an empty `own`): the
    /// second bridge was refused, and the first's retirement left no tool.
    #[cfg(feature = "gateway")]
    #[tokio::test]
    async fn a_second_install_of_a_tool_survives_the_first_ones_retirement() {
        const ECHO_COMPONENT: &[u8] = include_bytes!("../tests/fixtures/echo_component.wasm");
        let mut agent = None;
        for _ in 0..16 {
            let port = mycelium::test_util::alloc_port();
            let id = mycelium::NodeId::new("127.0.0.1", port).unwrap();
            let a = Arc::new(GossipAgent::new(id, {
                let mut cfg = mycelium::GossipConfig::default();
                cfg.bind_port = port;
                cfg
            }));
            if a.start().await.is_ok() {
                agent = Some(a);
                break;
            }
        }
        let agent = agent.expect("a gossip port");
        let host = Arc::new(WasmHost::new().expect("engine"));
        let runtime = WasmComponentRuntime::new(Arc::clone(&host));
        let mut source = crate::InMemorySource::new();
        let id = source.insert(ECHO_COMPONENT.to_vec());
        let source: Arc<dyn ArtifactSource + Send + Sync> = Arc::new(source);
        let entry = InstallableEntry::new(Capability::new("tool", "echo"), id);
        let ctx = |token| RuntimeCtx { agent: Arc::clone(&agent), trace: None, install_token: token, shadow: false };
        let mut first = runtime.install(entry.clone(), Arc::clone(&source), ctx(1), Arc::new(|_, _| {})).await.expect("first install");
        first.activate();
        let mut second = runtime.install(entry, Arc::clone(&source), ctx(2), Arc::new(|_, _| {})).await.expect("second install");
        second.activate();
        assert_eq!(runtime.bridged.ids("echo").len(), 2, "the second install bridged beside the first (SR10: its own)");
        let key = format!("tools/echo/{}", agent.node_id());
        assert!(agent.kv().get(&key).is_some(), "the tool is registered");
        first.retire();
        settled_to(&runtime.bridged, "echo", 1).await; // the first's registration withdrawn
        assert!(agent.kv().get(&key).is_some(), "the first install's retirement withdrew the live install's tool");
        let call = serde_json::json!({
            "jsonrpc": "2.0", "id": 1, "method": "tools/call",
            "params": {"name": "echo", "arguments": {"kg": 5000.0}},
        });
        let reply = agent.service()
            .rpc_call(agent.node_id().clone(), mycelium::signal_kind::MCP_INVOKE, call.to_string().into_bytes(), std::time::Duration::from_secs(10))
            .await.expect("the live install answers");
        assert!(String::from_utf8_lossy(&reply).contains("5000"), "the live install served the call");
        second.retire();
        settled_to(&runtime.bridged, "echo", 0).await; // the last registration withdrawn
        assert!(agent.kv().get(&key).is_none(), "the last retirement removes the tool");
        assert_eq!(runtime.bridged.names(), 0, "and the record forgets the name (SR10's review, L2)");
        agent.shutdown().await;
    }

    /// SR10: **a reinstall of the catalogue's own tool still bridges, while its predecessor is still withdrawing.** The
    /// first install of `tool/echo` is live and bridged; it is retired and, before its tool loop has run its withdrawal
    /// (no `await` between them, on this test's one thread), its replacement is activated — as a reinstall after a failed
    /// probe or an upgrade activates. The predecessor's registration is the catalogue's own, so it does not hold the name:
    /// the replacement bridges and answers `tools/call echo`. "Own" is by name, per provisioner. Seen failing first with
    /// the catalogue's ids planted out (`own.clear()` in `start_serving`): the replacement was refused.
    #[cfg(feature = "gateway")]
    #[tokio::test]
    async fn a_reinstalled_tool_still_bridges_its_name() {
        const ECHO_COMPONENT: &[u8] = include_bytes!("../tests/fixtures/echo_component.wasm");
        let agent = started_agent().await;
        let runtime = WasmComponentRuntime::new(Arc::new(WasmHost::new().expect("engine")));
        let mut source = crate::InMemorySource::new();
        let id = source.insert(ECHO_COMPONENT.to_vec());
        let source: Arc<dyn ArtifactSource + Send + Sync> = Arc::new(source);
        let entry = InstallableEntry::new(Capability::new("tool", "echo"), id);
        let ctx = |token| RuntimeCtx { agent: Arc::clone(&agent), trace: None, install_token: token, shadow: false };
        let mut first = runtime.install(entry.clone(), Arc::clone(&source), ctx(1), Arc::new(|_, _| {})).await.expect("first install");
        first.activate();
        let mut replacement = runtime.install(entry, Arc::clone(&source), ctx(2), Arc::new(|_, _| {})).await.expect("reinstall");
        first.retire();
        replacement.activate();
        assert_eq!(runtime.bridged.ids("echo").len(), 2, "the replacement bridged while its predecessor withdraws");
        settled_to(&runtime.bridged, "echo", 1).await;
        let call = serde_json::json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call",
            "params": {"name": "echo", "arguments": {"kg": 5000.0}}});
        let reply = agent.service()
            .rpc_call(agent.node_id().clone(), mycelium::signal_kind::MCP_INVOKE, call.to_string().into_bytes(), std::time::Duration::from_secs(10))
            .await.expect("the reinstall answers");
        assert!(String::from_utf8_lossy(&reply).contains("5000"), "the reinstall serves echo");
        agent.shutdown().await;
    }

    /// The sample component the release publishes answers as the first example asks it: an MCP `tools/call` with a seed's
    /// name. Its answer's text is what `templates/seed-library/ask.sh` prints, and it describes its own arguments.
    #[cfg(feature = "gateway")]
    #[tokio::test]
    async fn the_sample_component_answers_as_a_tool() {
        let agent = started_agent().await;
        let runtime = WasmComponentRuntime::new(Arc::new(WasmHost::new().expect("engine")));
        let mut source = crate::InMemorySource::new();
        let id = source.insert(include_bytes!("../tests/fixtures/seeds_lookup_component.wasm").to_vec());
        let source: Arc<dyn ArtifactSource + Send + Sync> = Arc::new(source);
        let ctx = RuntimeCtx { agent: Arc::clone(&agent), trace: None, install_token: 1, shadow: false };
        let mut installed = runtime.install(InstallableEntry::new(Capability::new("tool", "seeds-lookup"), id), source, ctx, Arc::new(|_, _| {}))
            .await.expect("the sample installs");
        installed.activate();
        let schema = agent.kv().get(&format!("tools/seeds-lookup/{}", agent.node_id())).expect("the tool is registered");
        let schema: serde_json::Value = serde_json::from_slice(&schema).expect("a JSON schema");
        assert_eq!(schema["required"], serde_json::json!(["seed"]), "the component describes its arguments: {schema}");
        let ask = async |arguments: serde_json::Value| {
            let call = serde_json::json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call",
                "params": {"name": "seeds-lookup", "arguments": arguments}});
            let reply = agent.service()
                .rpc_call(agent.node_id().clone(), mycelium::signal_kind::MCP_INVOKE, call.to_string().into_bytes(), std::time::Duration::from_secs(10))
                .await.expect("the sample answers");
            serde_json::from_slice::<serde_json::Value>(&reply).expect("a JSON-RPC answer")
        };
        let found = ask(serde_json::json!({"seed": "Tomato"})).await;
        assert_eq!(found["result"]["content"][0]["text"], "\"tomato: shelf 3, sow indoors from March\"", "{found}");
        let unnamed = ask(serde_json::json!({})).await;
        assert!(unnamed["error"]["message"].as_str().is_some_and(|m| m.contains("name a seed")), "{unnamed}");
        agent.shutdown().await;
    }

    /// Resolves once `name` has exactly `n` ids recorded in `record` — awaited on its forgetting's notification, never a
    /// window; bounded, so a withdrawal that never comes fails the test rather than hanging it.
    #[cfg(feature = "gateway")]
    async fn settled_to(record: &BridgedToolsRecord, name: &str, n: usize) {
        let settled = async {
            loop {
                let notified = record.forgotten.notified();
                tokio::pin!(notified);
                notified.as_mut().enable();
                if record.ids(name).len() == n {
                    return;
                }
                notified.await;
            }
        };
        let bounded = tokio::time::timeout(std::time::Duration::from_secs(10), settled).await;
        assert!(bounded.is_ok(), "{name} never settled to {n} recorded ids: {:?}", record.ids(name));
    }

    /// A started agent on a free port.
    #[cfg(feature = "gateway")]
    async fn started_agent() -> Arc<GossipAgent> {
        for _ in 0..16 {
            let port = mycelium::test_util::alloc_port();
            let id = mycelium::NodeId::new("127.0.0.1", port).unwrap();
            let a = Arc::new(GossipAgent::new(id, {
                let mut cfg = mycelium::GossipConfig::default();
                cfg.bind_port = port;
                cfg
            }));
            if a.start().await.is_ok() {
                return a;
            }
        }
        panic!("no gossip port");
    }

    /// SR10: **an installed tool's bridge refused for a held name is counted and traced, and its withdrawal takes
    /// nothing.** The application registers `echo` natively; an install of `tool/echo` is activated — on this thread, so
    /// the counter reaches the local recorder — and its bridge is refused: `mycelium_artifact_tool_name_held_total` ticks
    /// once, a `prov.activation` record with reason `tool_name_held` is written under the install's token (SR10's review,
    /// M1), the install's own kind `cap.invoke/tool/echo` answers, and `tools/call echo` is still the native tool's.
    /// Retiring the install withdraws nothing (it took no name), so the native tool's `tools/echo/{node}` stays and still
    /// answers. Seen failing first with the bridge registered unconditionally: no count, and the install answered `echo`;
    /// and, with the record's call planted out, no `tool_name_held` record.
    #[cfg(feature = "gateway")]
    #[tokio::test]
    async fn an_installed_tools_refused_bridge_is_counted() {
        use metrics_util::debugging::{DebugValue, DebuggingRecorder};
        const ECHO_COMPONENT: &[u8] = include_bytes!("../tests/fixtures/echo_component.wasm");
        let mut agent = None;
        for _ in 0..16 {
            let port = mycelium::test_util::alloc_port();
            let id = mycelium::NodeId::new("127.0.0.1", port).unwrap();
            let a = Arc::new(GossipAgent::new(id, {
                let mut cfg = mycelium::GossipConfig::default();
                cfg.bind_port = port;
                cfg
            }));
            if a.start().await.is_ok() {
                agent = Some(a);
                break;
            }
        }
        let agent = agent.expect("a gossip port");
        let _native = agent.mcp().register_mcp_tool("echo", serde_json::json!({"type": "object"}), |_args| async move {
            Ok(serde_json::json!("the application's own echo"))
        });
        let runtime = WasmComponentRuntime::new(Arc::new(WasmHost::new().expect("engine")));
        let mut source = crate::InMemorySource::new();
        let id = source.insert(ECHO_COMPONENT.to_vec());
        let entry = InstallableEntry::new(Capability::new("tool", "echo"), id);
        let sink = Arc::new(mycelium::decision::DecisionSink::default());
        let trace = Arc::new(TraceCtx { sink: Arc::clone(&sink), node: "n".into(), build: "b".into(), config_digest: "d".into(), profile: None });
        let ctx = RuntimeCtx { agent: Arc::clone(&agent), trace: Some(trace), install_token: 7, shadow: false };
        let mut installed = runtime.install(entry, Arc::new(source), ctx, Arc::new(|_, _| {})).await.expect("install");

        let recorder = DebuggingRecorder::new();
        let snapshotter = recorder.snapshotter();
        metrics::with_local_recorder(&recorder, || installed.activate());
        let held: u64 = snapshotter.snapshot().into_vec().into_iter()
            .filter(|(k, ..)| k.key().name() == "mycelium_artifact_tool_name_held_total")
            .map(|(.., v)| match v { DebugValue::Counter(n) => n, _ => 0 })
            .sum();
        assert_eq!(held, 1, "the refused bridge is counted once");
        let records = sink.snapshot();
        let traced: Vec<_> = records.iter().filter(|r| r.rule == "prov.activation" && r.reason == "tool_name_held").collect();
        assert_eq!(traced.len(), 1, "the refused bridge is traced once: {records:?}");
        assert_eq!(traced[0].trigger, "install token 7");

        let tools_call = || {
            let agent = Arc::clone(&agent);
            async move {
                let call = serde_json::json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call",
                    "params": {"name": "echo", "arguments": {"kg": 5000.0}}});
                let reply = agent.service().rpc_call(agent.node_id().clone(), mycelium::signal_kind::MCP_INVOKE,
                    call.to_string().into_bytes(), std::time::Duration::from_secs(10)).await.expect("mcp.invoke answers");
                String::from_utf8_lossy(&reply).into_owned()
            }
        };
        let answered = tools_call().await;
        assert!(answered.contains("the application's own echo"), "the native tool keeps echo: {answered}");
        let served = agent.service()
            .rpc_call(agent.node_id().clone(), cap_invoke_kind("tool", "echo"), br#"{"kg": 5000.0}"#.to_vec(), std::time::Duration::from_secs(10))
            .await.expect("the install's own kind answers");
        assert!(String::from_utf8_lossy(&served).contains("5000"), "the install serves cap.invoke/tool/echo");

        installed.retire();
        let key = format!("tools/echo/{}", agent.node_id());
        assert!(agent.kv().get(&key).is_some(), "the native tool's registration stands after the install retires");
        let after = tools_call().await;
        assert!(after.contains("the application's own echo"), "and still answers: {after}");
        agent.shutdown().await;
    }

    /// A blocking call that needs the executor to make progress: it spawns a task on `handle` and waits
    /// (up to five seconds) for that task to signal it. On a current-thread runtime the task can run only
    /// if the call is **off** the executor; inline, the executor is blocked under it and the wait times out.
    fn needs_the_executor(handle: &tokio::runtime::Handle) -> bool {
        let (tx, rx) = std::sync::mpsc::channel::<()>();
        handle.spawn(async move {
            tx.send(()).ok();
        });
        rx.recv_timeout(std::time::Duration::from_secs(5)).is_ok()
    }

    /// ER25 (R21): **the path-only activation hook runs off the executor**, as the entry hook does.
    /// Seen failing first: inline, the hook blocked the only worker for its five seconds and the
    /// install failed with "the executor was blocked under the hook".
    #[tokio::test(flavor = "current_thread")]
    async fn the_path_only_activation_hook_runs_off_the_executor() {
        let lib_dir = scratch_dir("lib-hook");
        let place_dir = scratch_dir("place-hook");
        let lib = Arc::new(FsLibrarySource::open(&lib_dir).unwrap());
        let id = lib.store(b"weights the hook loads").unwrap();
        let entry = InstallableEntry::new(Capability::new("llm", "weights"), id).with_kind(ArtifactKind::Blob);
        let handle = tokio::runtime::Handle::current();
        let runtime = BlobRuntime::new(&place_dir).with_activation(move |_| {
            if needs_the_executor(&handle) { Ok(()) } else { Err("the executor was blocked under the hook".into()) }
        });
        let installed = runtime.install(entry, lib as Arc<_>, idle_ctx(), Arc::new(|_, _| {})).await;
        assert!(installed.is_ok(), "{:?}", installed.err().map(|e| e.to_string()));
        std::fs::remove_dir_all(&lib_dir).ok();
        std::fs::remove_dir_all(&place_dir).ok();
    }

    /// ER23 (R22): a described tool registers its arguments' JSON Schema itself, the description at its top level —
    /// not the `{description, inputSchema}` envelope the gateway then wrapped again. A pin over the value; the end to
    /// end check is `provisioner::tests` (the bridged `calculate` tool's `tools/` value), changed in the open.
    #[cfg(feature = "gateway")]
    #[test]
    fn a_tools_registration_is_its_arguments_schema() {
        let d = serde_json::json!({"description": "Add", "inputSchema": {"type": "object", "properties": {"a": {"type": "number"}}}});
        let s = tool_schema(Some(&d), "generic".into());
        assert_eq!((s["type"].as_str(), s["properties"]["a"]["type"].as_str(), s["description"].as_str()), (Some("object"), Some("number"), Some("Add")), "{s}");
        assert!(s.get("inputSchema").is_none(), "{s}");
        let g = tool_schema(None, "generic".into());
        assert_eq!(g, serde_json::json!({"type": "object", "description": "generic"}));
        // ER23, review round 1: a component schema's own top-level `description` is kept; the tool's fills it only
        // when absent. Seen failing first: the schema's own description was overwritten with the tool's.
        let own = serde_json::json!({"description": "Add", "inputSchema": {"type": "object", "description": "Two addends"}});
        assert_eq!(tool_schema(Some(&own), "generic".into())["description"], "Two addends");
        let bad = tool_schema(Some(&serde_json::json!({"inputSchema": "not an object"})), "generic".into());
        assert_eq!(bad, g, "a schema that is not an object keeps the generic one");
    }

    /// ER23 (R12-04): a bridged call's answer is classed by how the call ended, never by its first bytes. A pin over
    /// the classifier: no fixture component returns non-JSON text, and JSON cannot begin with a prefix, so the old
    /// inline check could not be driven to fail through a shipped fixture.
    #[cfg(feature = "gateway")]
    #[test]
    fn a_completed_output_is_a_result_whatever_it_begins_with() {
        assert_eq!(bridged_result(Ok(b"component-error: none found".to_vec())), Ok(serde_json::json!("component-error: none found")));
        assert_eq!(bridged_result(Ok(b"{\"x\":1}".to_vec())), Ok(serde_json::json!({"x": 1})));
        assert_eq!(bridged_result(Err(b"component-error: bad json".to_vec())), Err("component-error: bad json".to_string()));
    }

    /// A component source whose read needs the executor (`needs_the_executor`) — a source that blocks.
    struct BlockingSource {
        inner:  crate::InMemorySource,
        handle: tokio::runtime::Handle,
    }

    impl ArtifactSource for BlockingSource {
        fn fetch(&self, id: &crate::artifact::ArtifactId) -> Option<Bytes> {
            needs_the_executor(&self.handle).then(|| self.inner.fetch(id)).flatten()
        }
    }

    /// ER25 (R12-06): **a component source's read and verify run off the executor.** Seen failing first:
    /// inline, the read blocked the only worker, timed out and the install failed `no source holds artifact`.
    #[tokio::test(flavor = "current_thread")]
    async fn a_component_sources_read_runs_off_the_executor() {
        const ECHO_COMPONENT: &[u8] = include_bytes!("../tests/fixtures/echo_component.wasm");
        let host = Arc::new(WasmHost::new().expect("engine"));
        let runtime = WasmComponentRuntime::new(Arc::clone(&host));
        let mut inner = crate::InMemorySource::new();
        let id = inner.insert(ECHO_COMPONENT.to_vec());
        let source = Arc::new(BlockingSource { inner, handle: tokio::runtime::Handle::current() });
        let entry = InstallableEntry::new(Capability::new("text", "echo"), id);
        let installed = runtime.install(entry, source as Arc<_>, idle_ctx(), Arc::new(|_, _| {})).await;
        assert!(installed.is_ok(), "{:?}", installed.err().map(|e| e.to_string()));
    }

    #[tokio::test]
    async fn blob_install_streams_places_activates_probes_and_uninstalls() {
        let lib_dir = scratch_dir("lib");
        let place_dir = scratch_dir("place");
        let lib = Arc::new(FsLibrarySource::open(&lib_dir).unwrap());
        let payload: Vec<u8> = (0..100u8).collect();
        let id = lib.store(&payload).unwrap();
        let entry = InstallableEntry::new(Capability::new("llm", "weights"), id)
            .with_kind(ArtifactKind::Blob)
            .with_cost(payload.len() as u64, 1);

        let activated = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let act = Arc::clone(&activated);
        let runtime = BlobRuntime::new(&place_dir).with_chunk_bytes(16).with_activation(move |path| {
            act.store(path.exists(), std::sync::atomic::Ordering::SeqCst);
            Ok(())
        });

        let (progress, log) = recording_progress();
        let installed = runtime
            .install(entry, Arc::clone(&lib) as Arc<_>, idle_ctx(), progress)
            .await
            .expect("blob installs");

        // Placed, content-correct, complete-or-absent (no temp residue).
        let dest = place_dir.join(id.to_hex());
        assert_eq!(std::fs::read(&dest).unwrap(), payload);
        assert!(activated.load(std::sync::atomic::Ordering::SeqCst), "activation saw the placed file");

        // Streamed: 100 bytes at 16-byte chunks = 7 monotonic progress ticks ending complete.
        let ticks = log.lock().unwrap().clone();
        assert_eq!(ticks.len(), 7, "ranged pull reports per-chunk progress");
        assert!(ticks.windows(2).all(|w| w[0].0 < w[1].0), "progress is monotonic");
        assert_eq!(*ticks.last().unwrap(), (100, 100));

        assert!(installed.probe(), "default probe: placed file exists");
        installed.uninstall();
        assert!(!dest.exists(), "uninstall removes the placed blob");

        std::fs::remove_dir_all(&lib_dir).ok();
        std::fs::remove_dir_all(&place_dir).ok();
    }

    /// R14-06 (engineering review): an activation with `resolve_artifact_refs` writes `{path}.rendered`, and uninstall
    /// removed only the placed file, so one rendered copy per profile revision stayed behind. Seen failing first.
    #[tokio::test]
    async fn uninstall_removes_the_rendered_copy_with_the_placed_file() {
        let lib_dir = scratch_dir("lib-rendered");
        let place_dir = scratch_dir("place-rendered");
        let lib = Arc::new(FsLibrarySource::open(&lib_dir).unwrap());
        let profile = b"weights at none yet".to_vec();
        let id = lib.store(&profile).unwrap();
        let entry = InstallableEntry::new(Capability::new("data", "profile"), id)
            .with_kind(ArtifactKind::Blob)
            .with_cost(profile.len() as u64, 1);
        let runtime = BlobRuntime::new(&place_dir).with_activation(|path| crate::activation::render(path).map(|_| ()));
        let installed = runtime
            .install(entry, Arc::clone(&lib) as Arc<_>, idle_ctx(), Arc::new(|_, _| {}))
            .await
            .expect("blob installs");
        let dest = place_dir.join(id.to_hex());
        let rendered = crate::activation::rendered_path(&dest);
        assert!(rendered.exists(), "the activation rendered its copy");
        installed.uninstall();
        assert!(!dest.exists(), "uninstall removes the placed blob");
        assert!(!rendered.exists(), "and its rendered copy");
        std::fs::remove_dir_all(&lib_dir).ok();
        std::fs::remove_dir_all(&place_dir).ok();
    }

    /// A source that serves bytes which do not hash to the requested id — the untrusted-source
    /// case, in both whole-bytes and ranged flavours.
    struct LyingSource {
        ranged: bool,
    }

    impl ArtifactSource for LyingSource {
        fn fetch(&self, _id: &ArtifactId) -> Option<Bytes> {
            Some(Bytes::from_static(b"not the bytes you asked for"))
        }
        fn as_ranged(&self) -> Option<&dyn RangedArtifactSource> {
            if self.ranged { Some(self) } else { None }
        }
    }

    impl RangedArtifactSource for LyingSource {
        fn size(&self, _id: &ArtifactId) -> Option<u64> {
            Some(27)
        }
        fn fetch_range(&self, _id: &ArtifactId, offset: u64, len: u64) -> Option<Bytes> {
            let fake = b"not the bytes you asked for";
            let start = offset as usize;
            let end = (offset + len).min(27) as usize;
            Some(Bytes::copy_from_slice(&fake[start..end]))
        }
    }

    #[tokio::test]
    async fn blob_install_rejects_lying_sources_and_leaves_no_partial_file() {
        for ranged in [false, true] {
            let place_dir = scratch_dir(if ranged { "lie-ranged" } else { "lie-whole" });
            let id = ArtifactId::of(b"the artifact the catalogue promised");
            let entry = InstallableEntry::new(Capability::new("llm", "weights"), id)
                .with_kind(ArtifactKind::Blob);
            let runtime = BlobRuntime::new(&place_dir).with_chunk_bytes(8);

            let (progress, _log) = recording_progress();
            let err = match runtime
                .install(entry, Arc::new(LyingSource { ranged }), idle_ctx(), progress)
                .await
            {
                Err(e) => e,
                Ok(_) => panic!("hash mismatch must fail the install (ranged={ranged})"),
            };
            assert!(err.to_string().contains("hash") || err.to_string().contains("content address"),
                "verify failure surfaces: {err}");

            // Complete-or-absent: nothing placed, no temp residue.
            let residue: Vec<_> = std::fs::read_dir(&place_dir).unwrap().collect();
            assert!(residue.is_empty(), "ranged={ranged}: place dir must be empty, got {residue:?}");

            std::fs::remove_dir_all(&place_dir).ok();
        }
    }

    #[tokio::test]
    async fn blob_install_fails_fast_on_an_impossible_disk_requirement() {
        let place_dir = scratch_dir("nospace");
        let id = ArtifactId::of(b"colossal model");
        let entry = InstallableEntry::new(Capability::new("llm", "weights"), id)
            .with_kind(ArtifactKind::Blob)
            .with_requirements(u64::MAX / 2, 0);

        let (progress, log) = recording_progress();
        let result = BlobRuntime::new(&place_dir)
            .install(entry, Arc::new(crate::InMemorySource::new()), idle_ctx(), progress)
            .await;
        match result {
            // Measurable platform: the declared footprint provably can't land → fail fast,
            // before any pull. Unmeasurable platform (permissive contract): the empty source
            // fails the pull instead — either way it's an Err and nothing was placed.
            Err(e) => assert!(
                e.to_string().contains("insufficient disk") || e.to_string().contains("no source"),
                "got: {e}"
            ),
            Ok(_) => panic!("an impossible disk requirement must not install"),
        }
        let residue: Vec<_> = std::fs::read_dir(&place_dir).unwrap().collect();
        assert!(residue.is_empty(), "nothing placed, no temp residue");
        drop(log);

        std::fs::remove_dir_all(&place_dir).ok();
    }

    #[tokio::test]
    async fn blob_install_reuses_an_already_placed_artifact_without_a_source() {
        // Content-addressed placement means a re-install (restart ≡ provisioning) needs no
        // pull at all: the placed file short-circuits, activation still runs.
        let place_dir = scratch_dir("reuse");
        let payload = b"already on this node".to_vec();
        let id = ArtifactId::of(&payload);
        std::fs::write(place_dir.join(id.to_hex()), &payload).unwrap();

        let entry = InstallableEntry::new(Capability::new("llm", "weights"), id)
            .with_kind(ArtifactKind::Blob)
            .with_cost(payload.len() as u64, 1);
        // An empty source: any pull attempt would fail — reuse must not pull.
        let empty = Arc::new(crate::InMemorySource::new());

        let (progress, log) = recording_progress();
        let installed = BlobRuntime::new(&place_dir)
            .install(entry, empty, idle_ctx(), progress)
            .await
            .expect("already-placed blob reinstalls without a source");
        assert!(installed.probe());
        assert_eq!(*log.lock().unwrap().last().unwrap(), (20, 20), "reuse reports completion");

        std::fs::remove_dir_all(&place_dir).ok();
    }

    /// ER36 (R12-08 and its R21 second site): **an install's completion tick reports the bytes it has, not the
    /// catalogue's `size_bytes` hint** (a ranking hint: 0 = unknown, or simply wrong). A component install and a
    /// placed blob's reuse each report the real length under a hint of 0 and under a wrong one. Seen failing first:
    /// both reported the hint — `(0, 0)` and `(999, 999)`.
    #[tokio::test]
    async fn an_installs_completion_reports_the_bytes_it_has_not_the_catalogue_hint() {
        const ECHO_COMPONENT: &[u8] = include_bytes!("../tests/fixtures/echo_component.wasm");
        let real = ECHO_COMPONENT.len() as u64;
        for hint in [0u64, 999] {
            let host = Arc::new(WasmHost::new().expect("engine"));
            let runtime = WasmComponentRuntime::new(Arc::clone(&host));
            let mut source = crate::InMemorySource::new();
            let id = source.insert(ECHO_COMPONENT.to_vec());
            let entry = InstallableEntry::new(Capability::new("text", "echo"), id).with_cost(hint, 1);
            let (progress, log) = recording_progress();
            let installed = runtime.install(entry, Arc::new(source), idle_ctx(), progress).await;
            assert!(installed.is_ok(), "{:?}", installed.err().map(|e| e.to_string()));
            assert_eq!(*log.lock().unwrap().last().unwrap(), (real, real), "component install, catalogue hint {hint}");

            let place_dir = scratch_dir(&format!("reuse-hint-{hint}"));
            let payload = b"already on this node".to_vec();
            let id = ArtifactId::of(&payload);
            std::fs::write(place_dir.join(id.to_hex()), &payload).unwrap();
            let entry = InstallableEntry::new(Capability::new("llm", "weights"), id)
                .with_kind(ArtifactKind::Blob)
                .with_cost(hint, 1);
            let (progress, log) = recording_progress();
            BlobRuntime::new(&place_dir)
                .install(entry, Arc::new(crate::InMemorySource::new()), idle_ctx(), progress)
                .await
                .expect("an already-placed blob reinstalls without a source");
            let len = payload.len() as u64;
            assert_eq!(*log.lock().unwrap().last().unwrap(), (len, len), "blob reuse, catalogue hint {hint}");
            std::fs::remove_dir_all(&place_dir).ok();
        }
    }
}
