//! The component host: the wasmtime [`Engine`] plus [`HostState`] — the per-component context
//! that the WIT imports map onto.
//!
//! [`HostState`]'s scoped operations (`kv_get`/`kv_set`/`kv_delete`/`emit`) are the
//! enforcement-bearing host surface. They are defined and tested here against a **live node**
//! first; the `bindgen!`-generated `Host` trait impls (the canonical-ABI wiring) delegate
//! straight to them, so the host→substrate mapping is proven before the wasm plumbing lands.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use mycelium::{KvHandle, MeshHandle, NodeId, SignalScope};
use wasmtime::component::{Component, HasSelf, Linker};
use wasmtime::{Config, Engine, Store};
#[cfg(test)]
use wasmtime::StoreLimitsBuilder;
use wasmtime_wasi::{ResourceTable, WasiCtx, WasiCtxBuilder, WasiCtxView, WasiView};

use mycelium::CapFilter;

use crate::artifact::{verify_artifact, ArtifactId, ArtifactSource};
use crate::catalog::InstallableCatalog;
use crate::confine::{confine_key, confine_kind, ConfinementError};

/// Generated host/guest bindings for [`wit/host.wit`]. Wrapped in a private module so the
/// generated `mycelium::host::*` paths don't collide with the `mycelium` *crate* dependency.
mod bindings {
    wasmtime::component::bindgen!({
        world: "capability-component",
        path: "wit/host.wit",
    });
}

// The component's request/response records (the capability export's ABI types).
pub use bindings::exports::mycelium::host::capability::{Request, Response};

// ── WIT import impls: the canonical-ABI host functions delegate to HostState's tested,
//    enforcement-bearing scoped operations. Confinement failures fail *closed* (deny + warn);
//    the WIT signatures carry no error channel, so an escaping guest is silently refused. ──

impl bindings::mycelium::host::kv::Host for HostState {
    fn get(&mut self, key: String) -> Option<Vec<u8>> {
        match self.kv_get(&key) {
            Ok(v) => v,
            Err(e) => {
                tracing::warn!(component = %self.namespace, %key, %e, "denied component kv.get");
                None
            }
        }
    }
    fn set(&mut self, key: String, value: Vec<u8>) {
        if let Err(e) = self.kv_set(&key, value) {
            tracing::warn!(component = %self.namespace, %key, %e, "denied component kv.set");
        }
    }
    fn delete(&mut self, key: String) {
        if let Err(e) = self.kv_delete(&key) {
            tracing::warn!(component = %self.namespace, %key, %e, "denied component kv.delete");
        }
    }
}

impl bindings::mycelium::host::mesh::Host for HostState {
    fn emit(&mut self, kind: String, payload: Vec<u8>) {
        // The WIT signature carries no error channel (changing it would re-cut every committed
        // fixture component), so a refused emit is dropped, logged and counted — never sent.
        if let Err(e) = HostState::emit(self, &kind, payload) {
            let reason = match e {
                ConfinementError::ProtectedKind => "protected_kind",
                ConfinementError::ForeignKind => "foreign_kind",
                _ => "malformed",
            };
            metrics::counter!("mycelium_wasm_host_emits_refused_total", "reason" => reason).increment(1);
            tracing::warn!(component = %self.namespace, %kind, %e, "denied component mesh.emit");
        }
    }
}

impl bindings::mycelium::host::log::Host for HostState {
    fn info(&mut self, message: String) {
        tracing::info!(component = %self.namespace, "{message}");
    }
    fn warn(&mut self, message: String) {
        tracing::warn!(component = %self.namespace, "{message}");
    }
}

// Gives the WASI host implementation access to this component's restricted WASI context.
impl WasiView for HostState {
    fn ctx(&mut self) -> WasiCtxView<'_> {
        WasiCtxView { ctx: &mut self.wasi, table: &mut self.table }
    }
}

/// The most linear memory one component instance may hold by default: 256 MiB. Generous for a
/// capability component (the fixtures run in well under 2 MiB) and a bound rather than none — a
/// guest that grows without one takes the node's memory with it. Per instance:
/// [`HostState::with_memory_limit`].
pub const DEFAULT_MEMORY_LIMIT_BYTES: usize = 256 * 1024 * 1024;

/// The most table elements one component instance may hold by default, across all its tables: 1 000 000 (about
/// 8 MiB at a pointer each). Real components hold a few thousand (function tables for indirect calls). Before this
/// bound `table.grow` had none but the call deadline, and start-up runs with unlimited fuel
/// (`deprecations.md` §200).
pub const DEFAULT_TABLE_ELEMENTS_LIMIT: usize = 1_000_000;

/// Whether the engine compiles the threads proposal: never (`deprecations.md` §200). One constant for the engine's
/// configuration and for the policy the host reports (SR3, `WasmHost::host_policy`).
pub(crate) const ENGINE_THREADS: bool = false;

/// What a guest is granted beyond its host functions — the WASI context `HostState::new` builds
/// (`WasiCtxBuilder::new().build()`): no preopened directory, environment, arguments or network; the clocks and the
/// secure random source. Stated here for the policy the host reports (SR3) and pinned against the context itself by
/// `tests/ambient.rs` (SR3's B2).
pub const WASI_GRANTS: mycelium::WasiGrants = mycelium::WasiGrants::CLOCKS_AND_RANDOMNESS;

/// The store's resource limiter: the instance's **total** linear memory across all its memories, and its total table
/// elements across all its tables (`deprecations.md` §200). wasmtime's `StoreLimits` bounds each memory and each table
/// on its own, so a component with several memories (multi-memory, or several core instances each with its own) could
/// hold the cap once per memory. Each allowed growth is added to a running total, and a growth that would take the
/// total past the cap is answered no (the guest sees `-1`; an initial allocation refuses instantiation). A growth past
/// the memory's or table's own declared maximum is answered no before it is counted. A growth allowed here that then
/// fails is not given back, so the count can only over-state what the instance holds. One instance per store, so the
/// totals are the instance's. Shared memories are not reported to a limiter; the engine refuses them
/// (`cfg.wasm_threads(false)`).
pub(crate) struct InstanceLimits {
    memory_cap:   usize,
    memory_held:  usize,
    table_cap:    usize,
    table_held:   usize,
}

impl InstanceLimits {
    pub(crate) fn new(memory_bytes: usize, table_elements: usize) -> Self {
        Self { memory_cap: memory_bytes, memory_held: 0, table_cap: table_elements, table_held: 0 }
    }

    fn admit(held: &mut usize, cap: usize, current: usize, desired: usize, maximum: Option<usize>) -> bool {
        if maximum.is_some_and(|max| desired > max) {
            return false;
        }
        match held.checked_add(desired.saturating_sub(current)) {
            Some(total) if total <= cap => {
                *held = total;
                true
            }
            _ => false,
        }
    }
}

impl wasmtime::ResourceLimiter for InstanceLimits {
    fn memory_growing(&mut self, current: usize, desired: usize, maximum: Option<usize>) -> wasmtime::Result<bool> {
        Ok(Self::admit(&mut self.memory_held, self.memory_cap, current, desired, maximum))
    }

    fn table_growing(&mut self, current: usize, desired: usize, maximum: Option<usize>) -> wasmtime::Result<bool> {
        Ok(Self::admit(&mut self.table_held, self.table_cap, current, desired, maximum))
    }
}

/// The longest one guest call may run by default, in wall-clock time: 5 s. Fuel bounds a call in
/// *instructions* and only where an engine is metered; this bounds every call in *time*, metered or
/// not and whoever signed the entry, so a guest that loops gives its thread back. Epoch checks run
/// in guest code only (loop headers, function entries): a host import that blocks is not
/// interrupted until it returns to the guest. Generous for a capability handler (the fixtures answer in microseconds) and
/// below the MCP bridge's 30 s call timeout, so the caller hears *deadline exceeded* rather than a
/// timeout. Per host: [`WasmHost::with_call_deadline`]; a stem reads `[hosts].call_deadline_ms`.
pub const DEFAULT_CALL_DEADLINE: Duration = Duration::from_secs(5);

/// How often the epoch ticker advances the engine's epoch. A deadline of `d` is
/// `ceil(d / EPOCH_TICK) + 1` ticks, so a call is stopped between `d` and `d + EPOCH_TICK` after
/// it starts (plus however long the guest takes to reach its next loop header or call).
pub const EPOCH_TICK: Duration = Duration::from_millis(10);

/// The epoch delta that stands for *no deadline*: far enough ahead that a 10 ms ticker never
/// reaches it, and small enough that `current + delta` cannot overflow in wasmtime.
const NO_DEADLINE_TICKS: u64 = u64::MAX / 2;

/// The epoch delta for `deadline`. A zero deadline is already reached (`0`: the first epoch check
/// stops the guest). A deadline too large to count in ticks saturates to [`NO_DEADLINE_TICKS`] —
/// never truncated, because wasmtime adds the delta to the current epoch unchecked (review
/// finding 1: `Duration::MAX` truncated to one tick).
fn deadline_ticks(deadline: Option<Duration>) -> u64 {
    match deadline {
        Some(d) if d.is_zero() => 0,
        Some(d) => u64::try_from(d.as_nanos().div_ceil(EPOCH_TICK.as_nanos()))
            .unwrap_or(NO_DEADLINE_TICKS)
            .saturating_add(1)
            .min(NO_DEADLINE_TICKS),
        None => NO_DEADLINE_TICKS,
    }
}

/// A deadline in whole milliseconds for the error that names it, saturating.
fn deadline_ms(d: Duration) -> u64 {
    u64::try_from(d.as_millis()).unwrap_or(u64::MAX)
}

/// Start the thread that advances `engine`'s epoch every [`EPOCH_TICK`]. It holds only a weak
/// reference, so it ends by itself once the last owner of the engine (the host, a compiled
/// component, a store) is gone. A dedicated thread rather than a tokio task because a host is built
/// outside any runtime as often as inside one; it reads no clock and decides nothing — it is the
/// wall-clock half of the deadline, recorded in `docs/design/replay-nondeterminism-inventory.md`
/// (a call's *deadline exceeded* depends on wall time, unlike *fuel exhausted*).
fn spawn_epoch_ticker(engine: &Engine) -> Result<(), WasmHostError> {
    let weak = engine.weak();
    std::thread::Builder::new()
        .name("mycelium-wasm-epoch".into())
        .spawn(move || loop {
            std::thread::sleep(EPOCH_TICK);
            match weak.upgrade() {
                Some(engine) => engine.increment_epoch(),
                None => return,
            }
        })
        .map(|_| ())
        .map_err(|e| WasmHostError::Engine(format!("epoch ticker: {e}")))
}

/// Per-component host context carried in the wasmtime `Store`. Holds the component's identity
/// (node + capability namespace) and the **scoped** Mycelium handles its imports map onto.
pub struct HostState {
    node_id:   NodeId,
    namespace: Arc<str>,
    kv:        KvHandle,
    mesh:      MeshHandle,
    /// Signal kinds this component may emit beside its own `comp/{namespace}/…` family
    /// (host-granted; a protected kind in here is still refused).
    emit_kinds: Vec<String>,
    /// The node's `GossipConfig::protected_rpc_kinds`, refused at `emit` beside the built-ins.
    protected:  Vec<String>,
    /// The store's resource limiter: the most linear memory this instance may hold, in total across its memories
    /// ([`DEFAULT_MEMORY_LIMIT_BYTES`] unless [`with_memory_limit`](Self::with_memory_limit)), and the most table
    /// elements across its tables ([`DEFAULT_TABLE_ELEMENTS_LIMIT`]). A `memory.grow` or `table.grow` past either is
    /// answered no (the guest sees `-1`, or traps on its own allocator's failure); an initial allocation past it
    /// refuses instantiation.
    limits:     InstanceLimits,
    // A *restricted, deny-by-default* WASI context: std-based guests import wasi:* from libc
    // init, so the host must provide it — but with no filesystem, network, env, or inherited
    // stdio. The guest's only real doors remain our scoped kv/mesh/log imports.
    wasi:      WasiCtx,
    table:     ResourceTable,
}

impl HostState {
    /// Build the context for a component instance providing capability `namespace` on `node_id`.
    pub fn new(node_id: NodeId, namespace: impl Into<Arc<str>>, kv: KvHandle, mesh: MeshHandle) -> Self {
        Self {
            node_id,
            namespace: namespace.into(),
            kv,
            mesh,
            emit_kinds: Vec::new(),
            protected: Vec::new(),
            limits: InstanceLimits::new(DEFAULT_MEMORY_LIMIT_BYTES, DEFAULT_TABLE_ELEMENTS_LIMIT),
            wasi: WasiCtxBuilder::new().build(), // deny-by-default: no fs/net/env/stdio
            table: ResourceTable::new(),
        }
    }

    /// Let this component emit `kinds` beside its own `comp/{namespace}/…` family. A protected
    /// kind listed here is still refused at [`emit`](Self::emit) — a grant cannot open that door.
    pub fn with_emit_kinds(mut self, kinds: impl IntoIterator<Item = impl Into<String>>) -> Self {
        self.emit_kinds.extend(kinds.into_iter().map(Into::into));
        self
    }

    /// The node's `GossipConfig::protected_rpc_kinds`, refused at [`emit`](Self::emit) beside
    /// [`mycelium::BUILTIN_PROTECTED_RPC_KINDS`] (which are refused whether or not this is called).
    pub fn with_protected_kinds(mut self, kinds: impl IntoIterator<Item = impl Into<String>>) -> Self {
        self.protected.extend(kinds.into_iter().map(Into::into));
        self
    }

    /// The most linear memory this component may hold, in bytes, in total across all its memories (default
    /// [`DEFAULT_MEMORY_LIMIT_BYTES`]). Enforced by the store's limiter at every `memory.grow` and at instantiation.
    pub fn with_memory_limit(mut self, bytes: usize) -> Self {
        self.limits = InstanceLimits::new(bytes, DEFAULT_TABLE_ELEMENTS_LIMIT);
        self
    }

    /// The capability namespace this component provides (its confinement scope).
    pub fn namespace(&self) -> &str {
        &self.namespace
    }

    // ── Scoped host operations (what the WIT imports map onto) ────────────────

    /// `kv.get` — read a component-relative key from the component's confined subtree.
    pub fn kv_get(&mut self, key: &str) -> Result<Option<Vec<u8>>, ConfinementError> {
        let abs = confine_key(&self.node_id, &self.namespace, key)?;
        Ok(self.kv.get(&abs).map(|b| b.to_vec()))
    }

    /// `kv.set` — write a component-relative key. Out-of-subtree keys are refused.
    pub fn kv_set(&mut self, key: &str, value: Vec<u8>) -> Result<(), ConfinementError> {
        let abs = confine_key(&self.node_id, &self.namespace, key)?;
        let _ = self.kv.set(abs, Bytes::from(value));
        Ok(())
    }

    /// `kv.delete` — tombstone a component-relative key.
    pub fn kv_delete(&mut self, key: &str) -> Result<(), ConfinementError> {
        let abs = confine_key(&self.node_id, &self.namespace, key)?;
        let _ = self.kv.delete(abs);
        Ok(())
    }

    /// `mesh.emit` — broadcast a signal into the mesh (`Cluster` scope for v0), **confined**: only a
    /// kind under `comp/{namespace}/…` or one the host listed ([`with_emit_kinds`](Self::with_emit_kinds)),
    /// and never a protected RPC kind ([`confine_kind`]). A refused kind is never sent — an emit
    /// from inside the node's process would reach `rpc_rx(kind)` on this node unframed, as a plain
    /// member call with no mandate and no evaluator.
    pub fn emit(&mut self, kind: &str, payload: Vec<u8>) -> Result<(), ConfinementError> {
        confine_kind(&self.namespace, kind, &self.emit_kinds, &self.protected)?;
        let _ = self.mesh.emit(kind.to_string(), SignalScope::Cluster, Bytes::from(payload));
        Ok(())
    }
}

/// The component host: a shared wasmtime [`Engine`] configured for the Component Model. Cheap
/// to clone-share across instantiations; one per node is plenty.
pub struct WasmHost {
    engine:        Engine,
    /// Whether the engine counts fuel at all. Decided once, at engine build: an unmetered engine
    /// cannot bound any instance (zero overhead); a metered one can give each instance its own
    /// budget, or none (`u64::MAX`, so the operator's own entries pay the count but never trap).
    metered:       bool,
    /// The budget an instance gets when [`instantiate`](Self::instantiate) is not told one.
    /// `Some(n)` ⇒ a component that runs past `n` wasm instructions **traps** instead of hanging
    /// the serve task (deterministic). `None` ⇒ unbounded.
    fuel_per_call: Option<u64>,
    /// The wall-clock bound on each call (and each instantiation) — [`DEFAULT_CALL_DEADLINE`]
    /// unless [`with_call_deadline`](Self::with_call_deadline). Enforced by epoch interruption,
    /// which every engine this host builds has on.
    call_deadline: Option<Duration>,
    /// How many times this host has compiled component bytes (`Component::new`) successfully. A diagnostic, and
    /// row D's gate: a trapped instance is replaced from the install's compiled component, so a
    /// trapping guest costs one compile, not one per call.
    compiles:      AtomicU64,
    /// How many instances this host has made (a store plus the guest's start-up code, run to completion) — a
    /// refused instantiation is not one. A diagnostic: the review's gate that an uninstalled install never makes another.
    instantiations: AtomicU64,
    /// How many guest calls a serve loop has begun on this host (counted as each enters its blocking
    /// thread, before the guest runs). Lets a test wait for a call to be in flight rather than sleep.
    serve_calls_begun: AtomicU64,
    /// SR3: the operator's cap on one installed instance's memory, in bytes (`[hosts].memory_limit_bytes`;
    /// [`DEFAULT_MEMORY_LIMIT_BYTES`] unless [`with_memory_cap`](Self::with_memory_cap)). The WASM runtime gives an
    /// install [`instance_memory_limit`](Self::instance_memory_limit) of its entry's signed `mem_bytes`, and the
    /// provisioner refuses at election an entry that asks for more than this.
    memory_cap:    u64,
}

/// Errors from host setup / instantiation / invocation.
#[derive(Debug)]
pub enum WasmHostError {
    /// The wasmtime engine could not be created with the requested config.
    Engine(String),
    /// The artifact bytes are not a valid component, or linking/instantiation failed.
    Instantiate(String),
    /// Calling the component's `handle` export trapped or failed at the ABI.
    Invoke(String),
    /// The call ran past its fuel budget and was stopped (D19: an agent-published entry that
    /// loops is stopped at the budget, and the record says so by name).
    FuelExhausted { budget: u64 },
    /// The call ran past its wall-clock deadline and was interrupted (row D: epoch interruption —
    /// metered or not, whoever signed the entry).
    DeadlineExceeded { deadline_ms: u64 },
    /// No source held the requested artifact.
    Fetch(String),
    /// Fetched bytes did not match the requested content address.
    Verify(String),
}

impl std::fmt::Display for WasmHostError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Engine(e) => write!(f, "wasm engine init failed: {e}"),
            Self::Instantiate(e) => write!(f, "component instantiation failed: {e}"),
            Self::Invoke(e) => write!(f, "component invocation failed: {e}"),
            Self::FuelExhausted { budget } => {
                write!(f, "fuel exhausted: the call ran past its budget of {budget} instructions")
            }
            Self::DeadlineExceeded { deadline_ms } => write!(f, "deadline exceeded: the call ran past its deadline of {deadline_ms} ms"),
            Self::Fetch(e) => write!(f, "artifact fetch failed: {e}"),
            Self::Verify(e) => write!(f, "artifact verification failed: {e}"),
        }
    }
}

impl std::error::Error for WasmHostError {}

impl WasmHost {
    /// Create a host with a Component-Model-enabled engine (no fuel metering — zero overhead).
    pub fn new() -> Result<Self, WasmHostError> {
        Self::build(false, None)
    }

    /// Create a host that grants each `invoke` a fuel budget of `fuel_per_call` wasm instructions.
    /// A component exceeding it is stopped (`WasmHostError::FuelExhausted`) rather than hanging the serve task —
    /// the safety bound recommended for serving untrusted components.
    pub fn with_fuel_per_call(fuel_per_call: u64) -> Result<Self, WasmHostError> {
        Self::build(true, Some(fuel_per_call))
    }

    /// Create a host whose engine counts fuel but grants no budget by default: each
    /// [`instantiate_with_fuel`](Self::instantiate_with_fuel) decides per instance, so one node can
    /// run an agent-published entry metered and the operator's own unbounded (D19). An instance
    /// given no budget runs unbounded on this host, paying only the count.
    pub fn metered() -> Result<Self, WasmHostError> {
        Self::build(true, None)
    }

    /// Does this host's engine count fuel? An unmetered host refuses a budget by name.
    pub fn is_metered(&self) -> bool {
        self.metered
    }

    /// The budget an instance gets when not told one (`None` = unbounded).
    pub fn fuel_per_call(&self) -> Option<u64> {
        self.fuel_per_call
    }

    fn build(metered: bool, fuel_per_call: Option<u64>) -> Result<Self, WasmHostError> {
        let mut cfg = Config::new();
        cfg.wasm_component_model(true);
        if metered {
            cfg.consume_fuel(true);
        }
        // `deprecations.md` §200: the threads proposal (shared memories, atomics) is Tier 2 on wasmtime 51, outside its
        // security policy, so by §187's rule the host does not compile it. Wide arithmetic stays on: Tier 1 on x86_64.
        cfg.wasm_threads(ENGINE_THREADS);
        // Row D: every engine can interrupt a guest at a wall-clock deadline. A host with no
        // deadline still compiles the checks in (a few instructions per loop header) and sets a
        // deadline nothing reaches; the price of keeping the bound one builder call away.
        cfg.epoch_interruption(true);
        let engine = Engine::new(&cfg).map_err(|e| WasmHostError::Engine(e.to_string()))?;
        spawn_epoch_ticker(&engine)?;
        Ok(Self { engine, metered, fuel_per_call, call_deadline: Some(DEFAULT_CALL_DEADLINE), compiles: AtomicU64::new(0), instantiations: AtomicU64::new(0), serve_calls_begun: AtomicU64::new(0), memory_cap: DEFAULT_MEMORY_LIMIT_BYTES as u64 })
    }

    /// SR3: cap the memory of every instance an install on this host makes — in total across its memories, in bytes
    /// (default [`DEFAULT_MEMORY_LIMIT_BYTES`]; a stem reads `[hosts].memory_limit_bytes`, which `validate()` holds
    /// above 0 and at most 4 GiB). An entry's signed `mem_bytes` only lowers it ([`instance_memory_limit`](Self::instance_memory_limit)),
    /// and the provisioner refuses an entry asking for more. A [`HostState`] built directly keeps its own limit.
    ///
    /// **Not validated here**: `0` makes every install fail at instantiation, and a value above the wasm32 range is
    /// accepted. The unit-file path is guarded by `[hosts]` validation (above 0, at most 4 GiB); a caller in code
    /// passes a value it has checked.
    pub fn with_memory_cap(mut self, bytes: u64) -> Self {
        self.memory_cap = bytes;
        self
    }

    /// The operator's cap on one installed instance's memory, in bytes.
    pub fn memory_cap(&self) -> u64 {
        self.memory_cap
    }

    /// The memory limit an install whose entry signed `requested` bytes (`mem_bytes`) runs under: the lesser of the
    /// request and [`memory_cap`](Self::memory_cap) — a request is honoured only downward — and the cap when the entry
    /// declared none (`0`).
    pub fn instance_memory_limit(&self, requested: u64) -> usize {
        let limit = if requested == 0 { self.memory_cap } else { requested.min(self.memory_cap) };
        usize::try_from(limit).unwrap_or(usize::MAX)
    }

    /// Bound each call into an instance this host makes — and each instantiation, which runs the
    /// guest's start-up code — by `deadline` of wall-clock time (`None` = unbounded). A call past
    /// it is interrupted and returns [`WasmHostError::DeadlineExceeded`]; the instance is then
    /// poisoned, as after any trap — start-up past it as [`WasmHostError::DeadlineExceeded`] too.
    /// `Some(Duration::ZERO)` stops the guest at its first epoch check; a deadline too large to
    /// count in epoch ticks (`EPOCH_TICK`, 10 ms) is no deadline. Applies to instances made after the call.
    pub fn with_call_deadline(mut self, deadline: Option<Duration>) -> Self {
        self.call_deadline = deadline;
        self
    }

    /// The wall-clock bound on each call (`None` = unbounded).
    pub fn call_deadline(&self) -> Option<Duration> {
        self.call_deadline
    }

    /// **The policy this host enforces, as the node reports it** (SR3): `[hosts]`' kinds, fuel rule and provenance
    /// policy ([`mycelium::HostPolicy::from_hosts`]), and this host's own facts — its call deadline, the per-instance
    /// memory and table limits, the threads setting and the WASI grants — read from the host, not restated by the
    /// caller, so the report and the behaviour read one source. A deadline too large to count in epoch ticks is no
    /// deadline here, and is reported as none.
    ///
    /// The deadline is reported **rounded up** to the millisecond (#1047's review, L5), so a deadline a fraction past
    /// 60 s is not read as within the cap. An unmetered host reports **no fuel**, whatever `[hosts]` says (M2): it meters
    /// nothing.
    pub fn host_policy(&self, hosts: &mycelium::HostsDecl) -> mycelium::HostPolicy {
        let deadline_ms = self
            .call_deadline
            .filter(|d| deadline_ticks(Some(*d)) < NO_DEADLINE_TICKS)
            .map(|d| u64::try_from(d.as_nanos().div_ceil(1_000_000)).unwrap_or(u64::MAX));
        let mut policy = mycelium::HostPolicy::from_hosts(hosts)
            .with_call_deadline_ms(deadline_ms)
            // SR3's B1: the per-instance memory limit is the operator's cap (`[hosts].memory_limit_bytes`); an entry's signed
            // `mem_bytes` only lowers it, so the cap is the bound every instance runs under.
            .with_memory_limit_bytes(Some(self.memory_cap()))
            .with_table_elements_limit(Some(DEFAULT_TABLE_ELEMENTS_LIMIT as u64))
            .with_threads(ENGINE_THREADS)
            .with_wasi(WASI_GRANTS);
        if !self.metered {
            policy.fuel_per_call = None;
            policy.operator_fuel_per_call = None;
        }
        policy
    }

    /// Whether `attached` — the policy a node reports — describes **this** host's own facts (#1047's review, M2): its
    /// deadline, memory and table limits, threads and WASI grants, and metering wherever the policy names a fuel
    /// budget. `Err` names the first fact that differs. A provisioner checks the host it is given against the node's
    /// attached policy with it.
    pub fn check_policy(&self, attached: &mycelium::HostPolicy) -> Result<(), &'static str> {
        let mine = self.host_policy(&mycelium::HostsDecl::default());
        if attached.call_deadline_ms != mine.call_deadline_ms {
            Err("the call deadline")
        } else if attached.memory_limit_bytes != mine.memory_limit_bytes {
            Err("the memory limit")
        } else if attached.table_elements_limit != mine.table_elements_limit {
            Err("the table-element limit")
        } else if attached.threads != mine.threads {
            Err("the threads setting")
        } else if attached.wasi != mine.wasi {
            Err("the WASI grants")
        } else if (attached.fuel_per_call.is_some() || attached.operator_fuel_per_call.is_some()) && !self.metered {
            Err("metering: the policy names a fuel budget and this host is unmetered")
        } else {
            Ok(())
        }
    }

    /// How many times this host has compiled component bytes (a failed compile is not counted).
    pub fn compiles(&self) -> u64 {
        self.compiles.load(Ordering::Relaxed)
    }

    /// How many instances this host has made (each runs the guest's start-up code); a refused instantiation
    /// made none and is not counted (ER36, R20).
    pub fn instantiations(&self) -> u64 {
        self.instantiations.load(Ordering::Relaxed)
    }

    /// A serve loop begins a guest call on this host.
    pub(crate) fn note_serve_call_begun(&self) {
        self.serve_calls_begun.fetch_add(1, Ordering::Relaxed);
    }

    /// How many guest calls serve loops have begun on this host.
    #[cfg(test)]
    pub(crate) fn serve_calls_begun(&self) -> u64 {
        self.serve_calls_begun.load(Ordering::Relaxed)
    }

    /// Compile `component_bytes` for this host's engine — the expensive half of instantiation (a
    /// full Cranelift compile). The result is cheap to clone and instantiates any number of times
    /// ([`instantiate_compiled`](Self::instantiate_compiled)).
    pub(crate) fn compile(&self, component_bytes: &[u8]) -> Result<Component, WasmHostError> {
        let component = Component::new(&self.engine, component_bytes).map_err(|e| WasmHostError::Instantiate(e.to_string()))?;
        // ER36 (R20's sibling): a compile that failed made nothing, and is not counted.
        self.compiles.fetch_add(1, Ordering::Relaxed);
        Ok(component)
    }

    /// The shared engine (components are instantiated against it).
    pub fn engine(&self) -> &Engine {
        &self.engine
    }

    /// Compile `component_bytes` and instantiate it against `state` (the component's scoped host
    /// context). The returned [`Instance`] is ready to [`invoke`](Instance::invoke). The host's
    /// scoped imports (kv/mesh/log) are wired into the linker here; the guest can reach the node
    /// *only* through them.
    pub fn instantiate(&self, component_bytes: &[u8], state: HostState) -> Result<Instance, WasmHostError> {
        self.instantiate_with_fuel(component_bytes, state, self.fuel_per_call)
    }

    /// [`instantiate`](Self::instantiate) with this instance's own per-call budget: `Some(n)`
    /// bounds every `invoke` at `n` instructions, `None` leaves it unbounded. A budget on an
    /// unmetered host is refused rather than silently ignored — a bound that is not enforced is
    /// worse than none.
    pub fn instantiate_with_fuel(
        &self,
        component_bytes: &[u8],
        state: HostState,
        fuel_per_call: Option<u64>,
    ) -> Result<Instance, WasmHostError> {
        Self::refuse_unmetered_budget(self.metered, fuel_per_call)?;
        let component = self.compile(component_bytes)?;
        self.instantiate_compiled(&component, state, fuel_per_call)
    }

    fn refuse_unmetered_budget(metered: bool, fuel_per_call: Option<u64>) -> Result<(), WasmHostError> {
        if fuel_per_call.is_some() && !metered {
            return Err(WasmHostError::Instantiate(
                "a fuel budget needs a metered host (WasmHost::metered / with_fuel_per_call)".into(),
            ));
        }
        Ok(())
    }

    /// Instantiate an already-compiled component (see [`compile`](Self::compile)) — what replaces a
    /// trapped instance without recompiling.
    pub(crate) fn instantiate_compiled(
        &self,
        component: &Component,
        state: HostState,
        fuel_per_call: Option<u64>,
    ) -> Result<Instance, WasmHostError> {
        Self::refuse_unmetered_budget(self.metered, fuel_per_call)?;
        let mut linker: Linker<HostState> = Linker::new(&self.engine);
        // Restricted WASI (std-based guests link wasi:* at init) + our scoped host imports.
        wasmtime_wasi::p2::add_to_linker_sync(&mut linker)
            .map_err(|e| WasmHostError::Instantiate(e.to_string()))?;
        bindings::CapabilityComponent::add_to_linker::<_, HasSelf<HostState>>(&mut linker, |s| s)
            .map_err(|e| WasmHostError::Instantiate(e.to_string()))?;
        let mut store = Store::new(&self.engine, state);
        // The memory cap: every `memory.grow` (and the initial allocation) is asked of the limiter.
        store.limiter(|s| &mut s.limits);
        // Component instantiation (libc/WASI init) runs guest code; give it unlimited fuel so the
        // per-call budget bounds only `invoke`, not start-up. (No-op when fuel is disabled.)
        if self.metered {
            store.set_fuel(u64::MAX).map_err(|e| WasmHostError::Instantiate(e.to_string()))?;
        }
        // Start-up runs guest code too, so it gets the same wall-clock bound as a call (fuel does
        // not bound it; the deadline does). The default epoch deadline is *now*, which would stop
        // the first instruction — it must be set before any guest code runs.
        let deadline_ticks = deadline_ticks(self.call_deadline);
        store.epoch_deadline_trap();
        store.set_epoch_deadline(deadline_ticks);
        // Review finding 6: start-up stopped at the deadline is named as a call's stop is.
        let call_deadline = self.call_deadline;
        let world = bindings::CapabilityComponent::instantiate(&mut store, component, &linker).map_err(|e| {
            match (e.downcast_ref::<wasmtime::Trap>(), call_deadline) {
                (Some(wasmtime::Trap::Interrupt), Some(d)) => WasmHostError::DeadlineExceeded { deadline_ms: deadline_ms(d) },
                _ => WasmHostError::Instantiate(e.to_string()),
            }
        })?;
        // ER36 (R20): counted once the instance exists — a refused instantiation (the linker, the memory cap, a
        // start-up that trapped or ran out its deadline) made no instance, and is not counted.
        self.instantiations.fetch_add(1, Ordering::Relaxed);
        Ok(Instance { store, world, metered: self.metered, fuel_per_call, call_deadline: self.call_deadline, deadline_ticks })
    }

    /// **Pull + verify + instantiate** — the M12 mechanism end to end. Fetch the artifact for
    /// `id` from `source`, **verify** the bytes against the content address *before* handing them
    /// to the engine (the source is untrusted), then instantiate against `state`. A node trusts
    /// the catalog that gave it `id`, not the bytes' origin.
    pub fn provision(
        &self,
        source: &(impl ArtifactSource + ?Sized),
        id: &ArtifactId,
        state: HostState,
    ) -> Result<Instance, WasmHostError> {
        self.provision_with_fuel(source, id, state, self.fuel_per_call)
    }

    /// [`provision`](Self::provision) with the instance's own per-call budget (see
    /// [`instantiate_with_fuel`](Self::instantiate_with_fuel)).
    pub fn provision_with_fuel(
        &self,
        source: &(impl ArtifactSource + ?Sized),
        id: &ArtifactId,
        state: HostState,
        fuel_per_call: Option<u64>,
    ) -> Result<Instance, WasmHostError> {
        let bytes = source
            .fetch(id)
            .ok_or_else(|| WasmHostError::Fetch(format!("no source holds artifact {id}")))?;
        verify_artifact(&bytes, id).map_err(|e| WasmHostError::Verify(e.to_string()))?;
        self.instantiate_with_fuel(&bytes, state, fuel_per_call)
    }

    /// Resolve `filter` against `catalog` with [`InstallableCatalog::resolve_best`], then pull + verify + instantiate
    /// the line it picks from `source`. `Ok(None)` means no catalogue line matches.
    ///
    /// **Deprecated (SR8, `docs/guide/deprecations.md` §239; removed at 3.0.0): it checks nothing.** `resolve_best`
    /// picks the cheapest line by its unsigned hints, so the instance is whatever any member gossiped with the smallest
    /// `size_bytes` — unsigned, an untrusted signer's, or a proposal no reviewer accepted, which a `Provisioner` loads
    /// only into its shadow lane. Run a [`Provisioner`](crate::Provisioner) (`require_provenance`,
    /// `require_reviewers`, `bind_publishers`), or choose with [`InstallableCatalog::resolve_bound`] and call
    /// [`provision`](Self::provision) on the line it returns.
    ///
    /// The deprecation is a compiler warning, so under `#![deny(deprecated)]` a call does not build:
    ///
    /// ```compile_fail
    /// #![deny(deprecated)]
    /// use mycelium_wasm_host::{HostState, InMemorySource, InstallableCatalog, WasmHost};
    /// fn install(host: &WasmHost, cat: &InstallableCatalog, src: &InMemorySource, state: HostState) {
    ///     let _ = host.provision_for(cat, &mycelium::CapFilter::new("text", "echo"), src, state);
    /// }
    /// ```
    ///
    /// The twin with the warning allowed builds, so the error above is the deprecation:
    ///
    /// ```
    /// #![deny(deprecated)]
    /// use mycelium_wasm_host::{HostState, InMemorySource, InstallableCatalog, WasmHost};
    /// #[allow(deprecated)] // the twin of the block above
    /// fn install(host: &WasmHost, cat: &InstallableCatalog, src: &InMemorySource, state: HostState) {
    ///     let _ = host.provision_for(cat, &mycelium::CapFilter::new("text", "echo"), src, state);
    /// }
    /// ```
    #[deprecated(since = "2.44.0", note = "checks nothing: it instantiates the cheapest line, signed or not, accepted or not (SR8). \
        Run a `Provisioner`, or choose with `InstallableCatalog::resolve_bound` (with the operator's publisher bindings) and call `WasmHost::provision` \
        (docs/guide/deprecations.md §239); removed at 3.0.0")]
    pub fn provision_for(
        &self,
        catalog: &InstallableCatalog,
        filter: &CapFilter,
        source: &(impl ArtifactSource + ?Sized),
        state: HostState,
    ) -> Result<Option<Instance>, WasmHostError> {
        match catalog.resolve_best(filter) {
            Some(entry) => self.provision(source, &entry.artifact, state).map(Some),
            None => Ok(None),
        }
    }
}

/// A live, instantiated capability component plus its per-instance store. The capability is
/// invoked by calling its `handle` export ([`invoke`](Self::invoke)).
pub struct Instance {
    store:         Store<HostState>,
    world:         bindings::CapabilityComponent,
    metered:       bool,
    fuel_per_call: Option<u64>,
    call_deadline: Option<Duration>,
    deadline_ticks: u64,
}

impl Instance {
    /// Invoke the component's capability `handle(kind, payload)` export. The outer `Result` is a
    /// host/ABI failure (trap — incl. fuel exhaustion and the deadline); the inner `Result` is the
    /// component's own success payload or its returned error string.
    ///
    /// **Synchronous**: the guest runs on the calling thread until it returns, traps or reaches its
    /// deadline. From async code call it off the runtime's workers (`tokio::task::spawn_blocking`,
    /// as the runtime's serve loop does). On a worker a guest that computes stalls every task scheduled there, and a
    /// WASI call that reaches wasmtime-wasi's blocking bridge (a filesystem or socket operation the context grants)
    /// **panics** — it starts a runtime inside a runtime.
    pub fn invoke(&mut self, kind: &str, payload: Vec<u8>) -> Result<Result<Vec<u8>, String>, WasmHostError> {
        // Refuel per call so each invocation gets the full budget (and a runaway component traps
        // instead of hanging the serve task).
        if self.metered {
            // An unbounded instance on a metered engine is refuelled to the maximum: it pays the
            // count and never traps.
            let budget = self.fuel_per_call.unwrap_or(u64::MAX);
            self.store.set_fuel(budget).map_err(|e| WasmHostError::Invoke(e.to_string()))?;
        }
        // Row D: the deadline is re-armed per call, counted from now.
        self.store.set_epoch_deadline(self.deadline_ticks);
        let req = Request { kind: kind.to_string(), payload };
        let resp = self
            .world
            .mycelium_host_capability()
            .call_handle(&mut self.store, &req)
            .map_err(|e| match (e.downcast_ref::<wasmtime::Trap>(), self.fuel_per_call, self.call_deadline) {
                (Some(wasmtime::Trap::OutOfFuel), Some(budget), _) => WasmHostError::FuelExhausted { budget },
                (Some(wasmtime::Trap::Interrupt), _, Some(d)) => {
                    WasmHostError::DeadlineExceeded { deadline_ms: deadline_ms(d) }
                }
                _ => WasmHostError::Invoke(e.to_string()),
            })?;
        Ok(match resp.error {
            Some(e) => Err(e),
            None => Ok(resp.payload),
        })
    }

    /// The wall-clock bound each call into this instance runs under (`None` = unbounded).
    pub fn call_deadline(&self) -> Option<Duration> {
        self.call_deadline
    }

    /// The per-call budget this instance runs under (`None` = unbounded).
    pub fn fuel_per_call(&self) -> Option<u64> {
        self.fuel_per_call
    }

    /// Access the underlying host state (e.g. for diagnostics).
    pub fn state(&self) -> &HostState {
        self.store.data()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn alloc_port() -> u16 {
        mycelium::test_util::alloc_port()
    }

    async fn live_agent() -> std::sync::Arc<mycelium::GossipAgent> {
        // Retry on bind failure: alloc_port() has a TOCTOU window, so under parallel tests two
        // agents can race for the same freed port (AddrInUse). A fresh port per attempt removes
        // the flake deterministically.
        for _ in 0..16 {
            let port = alloc_port();
            let id = NodeId::new("127.0.0.1", port).unwrap();
            let mut cfg = mycelium::GossipConfig::default();
            cfg.bind_port = port;
            let agent = std::sync::Arc::new(mycelium::GossipAgent::new(id, cfg));
            if agent.start().await.is_ok() {
                return agent;
            }
        }
        panic!("could not bind a gossip port after 16 attempts");
    }

    #[test]
    fn wasm_host_engine_builds() {
        let host = WasmHost::new().expect("engine");
        // The engine is component-model-capable; a no-op smoke that the dep + config are sane.
        let _ = host.engine();
    }

    #[tokio::test]
    async fn provision_fetches_and_verifies_before_instantiating() {
        use crate::artifact::{ArtifactId, ArtifactSource, InMemorySource};
        use bytes::Bytes;

        let agent = live_agent().await;
        let host = WasmHost::new().expect("engine");
        let st = |a: &mycelium::GossipAgent| HostState::new(a.node_id().clone(), "nlp", a.kv(), a.mesh());

        // Unknown id → Fetch error (never reaches verify/instantiate).
        let empty = InMemorySource::new();
        let missing = ArtifactId::of(b"never stored");
        assert!(matches!(host.provision(&empty, &missing, st(&agent)), Err(WasmHostError::Fetch(_))));

        // Stored, content-addressed bytes pass verify, then fail instantiate (not a real
        // component) — proving fetch+verify ran and instantiate was reached.
        let mut src = InMemorySource::new();
        let id = src.insert(Bytes::from_static(b"\0asm-but-not-a-component"));
        assert!(matches!(host.provision(&src, &id, st(&agent)), Err(WasmHostError::Instantiate(_))));

        // A source that returns bytes not matching the id → Verify error (bytes never instantiated).
        struct LyingSource;
        impl ArtifactSource for LyingSource {
            fn fetch(&self, _id: &ArtifactId) -> Option<Bytes> {
                Some(Bytes::from_static(b"substituted bytes"))
            }
        }
        let claimed = ArtifactId::of(b"what the catalog promised");
        assert!(matches!(host.provision(&LyingSource, &claimed, st(&agent)), Err(WasmHostError::Verify(_))));

        agent.shutdown().await;
    }

    /// SR4, authenticity and reviewer acceptance at a sibling door: **`WasmHost::provision_for` instantiates the line
    /// `resolve_best` picks with no provenance and no acceptance check.** The line is unsigned and a proposal no reviewer
    /// accepted — which a `Provisioner` would load only into the shadow lane, and only with provenance passing — and it is
    /// pulled, verified (integrity holds) and instantiated, and it runs. The provisioner's checks live in
    /// `Provisioner::provision_round`, not in the host, and no code in the repository calls this method outside
    /// `tests/e2e.rs`. Pins the gap row SR8 answered by deprecating the method (§239): it still checks nothing, which
    /// is why it is deprecated; `InstallableCatalog::resolve_bound` is the chooser that checks.
    #[tokio::test]
    #[allow(deprecated)] // SR8: the pin of what the deprecated method does
    async fn provision_for_instantiates_an_unsigned_unaccepted_proposal_with_no_check() {
        use crate::artifact::InMemorySource;
        use crate::catalog::{InstallableCatalog, InstallableEntry};
        const ECHO_COMPONENT: &[u8] = include_bytes!("../tests/fixtures/echo_component.wasm");
        let agent = live_agent().await;
        let host = WasmHost::new().expect("engine");
        let mut src = InMemorySource::new();
        let id = src.insert(ECHO_COMPONENT.to_vec());
        let line = InstallableEntry::new(mycelium::Capability::new("text", "echo"), id).as_proposed();
        assert!(!line.verify_provenance(&[]) && !line.is_loadable(&[]), "unsigned, and a proposal nobody accepted");
        let mut catalog = InstallableCatalog::new();
        catalog.add(line);
        let state = HostState::new(agent.node_id().clone(), "text", agent.kv(), agent.mesh());
        let mut instance = host
            .provision_for(&catalog, &mycelium::CapFilter::new("text", "echo"), &src, state)
            .expect("pulled, verified and instantiated")
            .expect("the line matched");
        assert_eq!(instance.invoke("greet", b"ran".to_vec()).unwrap().unwrap(), b"ran", "and it runs");
        agent.shutdown().await;
    }

    #[tokio::test]
    async fn instantiate_rejects_non_component_bytes() {
        // The instantiate path is wired (linker + bindgen + Store); feeding it garbage proves it
        // reaches Component::new and fails cleanly rather than mis-linking. A positive end-to-end
        // with a real guest component is the M12 follow-up (needs the wasm guest toolchain).
        let agent = live_agent().await;
        let host = WasmHost::new().expect("engine");
        let state = HostState::new(agent.node_id().clone(), "nlp", agent.kv(), agent.mesh());
        let err = host.instantiate(b"not a wasm component", state);
        assert!(matches!(err, Err(WasmHostError::Instantiate(_))));
        agent.shutdown().await;
    }

    #[tokio::test]
    async fn scoped_kv_round_trips_into_the_component_subtree_on_a_live_node() {
        let agent = live_agent().await;
        let mut state = HostState::new(agent.node_id().clone(), "nlp", agent.kv(), agent.mesh());

        // A component-relative write/read round-trips...
        state.kv_set("state/cursor", b"42".to_vec()).unwrap();
        assert_eq!(state.kv_get("state/cursor").unwrap(), Some(b"42".to_vec()));

        // ...and it actually landed under the confined comp/ subtree (not cap/).
        let abs = format!("comp/{}/nlp/state/cursor", agent.node_id());
        assert_eq!(agent.kv().get(&abs).map(|b| b.to_vec()), Some(b"42".to_vec()));

        // delete tombstones it.
        state.kv_delete("state/cursor").unwrap();
        assert_eq!(state.kv_get("state/cursor").unwrap(), None);

        agent.shutdown().await;
    }

    /// A hosted component's `mesh.emit` is a door: an unscoped emit of `mcp.invoke` at cluster
    /// scope reaches every `rpc_rx("mcp.invoke")` on the hosting node unframed — a plain member
    /// call with no mandate and no evaluator. Seen failing first: the protected kind arrived at
    /// the handler.
    #[tokio::test]
    async fn a_component_cannot_emit_a_protected_kind_but_can_emit_in_its_own_namespace() {
        let agent = live_agent().await;
        let mut protected_rx = agent.service().rpc_rx(mycelium::signal_kind::MCP_INVOKE);
        let mut own_rx = agent.mesh().signal_rx("comp/nlp/tick");
        let mut foreign_rx = agent.mesh().signal_rx("comp/other/tick");
        let mut state = HostState::new(agent.node_id().clone(), "nlp", agent.kv(), agent.mesh());

        // Eight-byte nonce prefix so the RPC receiver treats it as a well-formed request.
        let payload = b"\0\0\0\0\0\0\0\x01{\"name\":\"anything\"}".to_vec();
        assert_eq!(state.emit(mycelium::signal_kind::MCP_INVOKE, payload.clone()), Err(ConfinementError::ProtectedKind));
        assert_eq!(state.emit("skill.invoke", payload.clone()), Err(ConfinementError::ProtectedKind));
        assert_eq!(state.emit("comp/other/tick", payload.clone()), Err(ConfinementError::ForeignKind));
        assert_eq!(state.emit("comp/nlp/tick", payload.clone()), Ok(()));

        // The in-namespace emit arrives...
        let own = tokio::time::timeout(std::time::Duration::from_secs(5), own_rx.recv())
            .await
            .expect("the component's own-namespace emit arrives")
            .expect("channel open");
        assert_eq!(own.payload.as_ref(), payload.as_slice());
        // ...and nothing else does: the protected kind never reaches the handler, nor does another
        // component's namespace.
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(500), protected_rx.recv()).await.is_err(),
            "a component's emit of a protected kind reached rpc_rx(mcp.invoke)"
        );
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(200), foreign_rx.recv()).await.is_err(),
            "a component's emit reached another component's namespace"
        );
        agent.shutdown().await;
    }

    /// A component's linear memory is bounded by the store's limiter: the echo component's libc
    /// init needs more than 64 KiB, so under that cap its instantiation is refused (the limiter
    /// answers `memory.grow` — and the initial allocation — with no), and under the default cap it
    /// runs. Seen failing first: with no limiter the 64 KiB cap instantiated and ran anyway.
    #[tokio::test]
    async fn a_component_cannot_grow_its_memory_past_the_cap() {
        const ECHO_COMPONENT: &[u8] = include_bytes!("../tests/fixtures/echo_component.wasm");
        let agent = live_agent().await;
        let host = WasmHost::new().expect("engine");

        let capped = HostState::new(agent.node_id().clone(), "nlp", agent.kv(), agent.mesh()).with_memory_limit(64 * 1024);
        let refused = match host.instantiate(ECHO_COMPONENT, capped) {
            Err(WasmHostError::Instantiate(_)) => true,
            Ok(mut inst) => inst.invoke("greet", b"x".to_vec()).is_err(),
            Err(_) => false,
        };
        assert!(refused, "a component under a 64 KiB memory cap instantiated and ran");

        let default = HostState::new(agent.node_id().clone(), "nlp", agent.kv(), agent.mesh());
        let mut inst = host.instantiate(ECHO_COMPONENT, default).expect("the default cap runs the component");
        assert_eq!(inst.invoke("greet", b"hello".to_vec()).unwrap().unwrap(), b"hello");
        agent.shutdown().await;
    }

    /// ER36 (R20, and its sibling `compiles`): **a refused instantiation or a failed compile is not counted.** The
    /// echo component under a 64 KiB memory cap is refused at start-up, and bytes that are not a component do not
    /// compile; neither counter moves, and a successful instantiation moves each by one. Seen failing first: both
    /// counters were incremented before the work they count, so the refusal read as an instance made.
    #[tokio::test]
    async fn a_refused_instantiation_and_a_failed_compile_are_not_counted() {
        const ECHO_COMPONENT: &[u8] = include_bytes!("../tests/fixtures/echo_component.wasm");
        let agent = live_agent().await;
        let host = WasmHost::new().expect("engine");
        assert!(host.compile(b"not a component").is_err(), "garbage does not compile");
        assert_eq!(host.compiles(), 0, "a failed compile is counted");

        let capped = HostState::new(agent.node_id().clone(), "nlp", agent.kv(), agent.mesh()).with_memory_limit(64 * 1024);
        assert!(matches!(host.instantiate(ECHO_COMPONENT, capped), Err(WasmHostError::Instantiate(_))),
            "precondition: under a 64 KiB cap the echo component's start-up is refused");
        assert_eq!(host.instantiations(), 0, "a refused instantiation is counted as an instance made");
        assert_eq!(host.compiles(), 1, "the compile before it succeeded");

        let default = HostState::new(agent.node_id().clone(), "nlp", agent.kv(), agent.mesh());
        host.instantiate(ECHO_COMPONENT, default).expect("the default cap instantiates");
        assert_eq!((host.compiles(), host.instantiations()), (2, 1), "a successful compile and instance each count once");
        agent.shutdown().await;
    }

    /// Review finding 1: a deadline too large to count in epoch ticks means *no deadline*. The
    /// tick count was truncated with `as u64` and wasmtime adds it to the current epoch unchecked:
    /// `Duration::MAX` truncated to **one tick** (a 10–20 ms deadline), and a duration whose count
    /// truncates to just under `u64::MAX` overflowed (a debug panic) or wrapped into the past
    /// (every call stopped at once). A spin call that burns ~50 ms of fuel must end at its fuel
    /// budget under either. Seen failing first: see the commit.
    #[tokio::test]
    async fn a_deadline_too_large_to_count_in_ticks_means_no_deadline() {
        const SPIN_COMPONENT: &[u8] = include_bytes!("../tests/fixtures/spin_component.wasm");
        const BUDGET: u64 = 300_000_000;
        let agent = live_agent().await;
        // `3_504_881_374_004_814_807` s is 100 × that many ticks, ≡ 2^64 − 4 (mod 2^64).
        for deadline in [Duration::MAX, Duration::from_secs(3_504_881_374_004_814_807)] {
            let host = WasmHost::metered().expect("engine").with_call_deadline(Some(deadline));
            // Let the ticker advance the epoch, so `current + delta` is not `0 + delta`.
            std::thread::sleep(EPOCH_TICK * 5);
            let state = HostState::new(agent.node_id().clone(), "nlp", agent.kv(), agent.mesh());
            let mut inst = host.instantiate_with_fuel(SPIN_COMPONENT, state, Some(BUDGET)).expect("instantiate");
            let out = inst.invoke("spin", b"x".to_vec());
            assert!(
                matches!(out, Err(WasmHostError::FuelExhausted { budget: BUDGET })),
                "under a {deadline:?} deadline the call ended {out:?}, not at its fuel budget"
            );
        }
        agent.shutdown().await;
    }

    /// Review finding 6: start-up code past its deadline is stopped **by name**, as a call is —
    /// not as an `Instantiate("…interrupt…")` string. A zero deadline is already reached when the
    /// guest's start-up code runs. Seen failing first: see the commit.
    #[tokio::test]
    async fn a_start_up_past_its_deadline_is_stopped_by_name() {
        const ECHO_COMPONENT: &[u8] = include_bytes!("../tests/fixtures/echo_component.wasm");
        let agent = live_agent().await;
        let host = WasmHost::new().expect("engine").with_call_deadline(Some(Duration::ZERO));
        let state = HostState::new(agent.node_id().clone(), "nlp", agent.kv(), agent.mesh());
        let res = host.instantiate(ECHO_COMPONENT, state).map(|_| ());
        assert!(
            matches!(res, Err(WasmHostError::DeadlineExceeded { deadline_ms: 0 })),
            "start-up past a zero deadline: {res:?}"
        );
        agent.shutdown().await;
    }

    #[tokio::test]
    async fn a_component_cannot_escape_its_subtree() {
        let agent = live_agent().await;
        let mut state = HostState::new(agent.node_id().clone(), "nlp", agent.kv(), agent.mesh());

        // Traversal / absolute escapes are refused at the host boundary (prevention, not detection).
        assert!(state.kv_set("../evil", b"x".to_vec()).is_err());
        assert!(state.kv_get("/etc/secret").is_err());
        assert!(state.kv_set("a/../../cap/poison", b"x".to_vec()).is_err());

        // None of the refused writes reached the store.
        assert!(agent.kv().get(&format!("cap/{}/poison", agent.node_id())).is_none());

        agent.shutdown().await;
    }

    /// `deprecations.md` §187, §200: the host's engine accepts the wide-arithmetic proposal again. On wasmtime 48, the
    /// LTS line v2.41.x runs, it was off and at wasmtime's Tier 2, outside its security policy, so the host left it off
    /// (§187). On 51 it is on by default and Tier 1 on x86_64 (the aarch64 targets are Tier 2 for every proposal;
    /// `docs/stability-tiers.md` at v51.0.1), which §187 named as the condition for its return. This pins the default: a bump that turns it off again, or a `Config` line that does,
    /// is seen. On 48.0.11 its opposite held: v2.41.0's `the_engine_refuses_wide_arithmetic` passed there.
    #[test]
    fn the_engine_accepts_wide_arithmetic() {
        let host = WasmHost::new().expect("engine");
        let plain = r#"(module (func (export "f") (param i64 i64) (result i64) local.get 0 local.get 1 i64.add))"#;
        wasmtime::Module::new(host.engine(), plain).expect("the control: a module without the proposal compiles");
        let wide = r#"(module (func (export "f") (param i64 i64 i64 i64) (result i64 i64)
            local.get 0 local.get 1 local.get 2 local.get 3 i64.add128))"#;
        wasmtime::Module::new(host.engine(), wide).expect("a wide-arithmetic module is refused");
    }

    /// `deprecations.md` §200: on a metered host, `memory.grow` costs one unit of fuel per page grown. wasmtime 49
    /// introduced the charge, 48 (v2.41.x) had none, and 51 keeps 49's. For a page count computed at run time the charge
    /// comes after the grow, so a grow the memory cap refuses is not charged its page count: it answers -1 and the call
    /// carries on (`a_refused_grow_answers_minus_one_within_its_fuel`). A constant count of 128 or fewer is charged
    /// before the grow (`a_constant_grow_is_charged_before_the_cap_refuses_it`). This pins the charge, so a bump that
    /// changes it is seen. On 48.0.11 both grows cost the same: v2.41.0's `memory_grow_costs_no_fuel_per_page` passed
    /// there.
    #[test]
    fn memory_grow_costs_fuel_per_page() {
        let host = WasmHost::metered().expect("engine");
        let wat = r#"(module (memory 1) (func (export "grow") (param i32) (result i32) local.get 0 memory.grow))"#;
        let module = wasmtime::Module::new(host.engine(), wat).expect("compile");
        let spent = |pages: i32| {
            let mut store = Store::new(host.engine(), ());
            store.set_fuel(1_000_000).expect("metered");
            store.set_epoch_deadline(u64::MAX / 2);
            let instance = wasmtime::Instance::new(&mut store, &module, &[]).expect("instantiate");
            let grow = instance.get_typed_func::<i32, i32>(&mut store, "grow").expect("export");
            assert_eq!(grow.call(&mut store, pages).expect("call"), 1, "the grow from one page succeeded");
            1_000_000 - store.get_fuel().expect("metered")
        };
        assert_eq!(spent(64) - spent(1), 63, "memory.grow is not charged one unit per page grown");
    }

    /// `deprecations.md` §200: a grow whose page count is computed at run time and which the memory cap refuses answers
    /// -1 on a metered host, within a budget far smaller than its page count, rather than ending the call out of fuel. The reason v2.41.0 kept 48's no-charge default was a
    /// charge taken *before* the grow; 51 charges after a grow that succeeds. Seen failing with the limiter removed: the
    /// 10 000-page grow then succeeds and its charge exhausts the 1 000-unit budget, so the call traps out of fuel.
    #[test]
    fn a_refused_grow_answers_minus_one_within_its_fuel() {
        let host = WasmHost::metered().expect("engine");
        let wat = r#"(module (memory 1) (func (export "grow") (param i32) (result i32) local.get 0 memory.grow))"#;
        let module = wasmtime::Module::new(host.engine(), wat).expect("compile");
        let mut store = Store::new(host.engine(), StoreLimitsBuilder::new().memory_size(2 * 65_536).build());
        store.limiter(|l| l);
        store.set_fuel(1_000).expect("metered");
        store.set_epoch_deadline(u64::MAX / 2);
        let instance = wasmtime::Instance::new(&mut store, &module, &[]).expect("instantiate");
        let grow = instance.get_typed_func::<i32, i32>(&mut store, "grow").expect("export");
        let answer = grow.call(&mut store, 10_000).expect("the refused grow trapped");
        assert_eq!(answer, -1, "the cap did not refuse the grow");
        assert!(store.get_fuel().expect("metered") > 0, "the refused grow spent the whole budget");
    }

    /// `deprecations.md` §200: a constant page count of 128 or fewer is charged *before* the grow (Cranelift 0.138's
    /// `pre_translate_bulk_op`, the small-bulk-op path), so a refused `i32.const 100 memory.grow` still costs its page
    /// count. This pins the exception to the after-the-grow charge; a bump that moves it is seen. It passed when written:
    /// it pins upstream behaviour, it does not test a change of ours.
    #[test]
    fn a_constant_grow_is_charged_before_the_cap_refuses_it() {
        let host = WasmHost::metered().expect("engine");
        let wat = r#"(module (memory 1) (func (export "grow") (result i32) i32.const 100 memory.grow))"#;
        let module = wasmtime::Module::new(host.engine(), wat).expect("compile");
        let mut store = Store::new(host.engine(), StoreLimitsBuilder::new().memory_size(2 * 65_536).build());
        store.limiter(|l| l);
        store.set_fuel(1_000).expect("metered");
        store.set_epoch_deadline(u64::MAX / 2);
        let instance = wasmtime::Instance::new(&mut store, &module, &[]).expect("instantiate");
        let grow = instance.get_typed_func::<(), i32>(&mut store, "grow").expect("export");
        assert_eq!(grow.call(&mut store, ()).expect("call"), -1, "the cap did not refuse the grow");
        let spent = 1_000 - store.get_fuel().expect("metered");
        assert!(spent >= 100, "a refused constant grow of 100 pages cost {spent}, not its page count");
    }

    /// `deprecations.md` §200: the engine refuses the threads proposal (a shared memory, an atomic instruction) at
    /// compile. It is Tier 2 on wasmtime 51, outside wasmtime's security policy. Seen failing first without
    /// `cfg.wasm_threads(false)`: the shared memory compiled.
    #[test]
    fn the_engine_refuses_the_threads_proposal() {
        let host = WasmHost::new().expect("engine");
        let shared = r#"(module (memory 1 1 shared))"#;
        let err = wasmtime::Module::new(host.engine(), shared).expect_err("a shared memory compiled");
        assert!(format!("{err:?}").contains("threads"), "refused for another reason: {err:?}");
        let atomic = r#"(module (memory 1) (func (export "f") (result i32) i32.const 0 i32.atomic.load))"#;
        let err = wasmtime::Module::new(host.engine(), atomic).expect_err("an atomic load compiled");
        assert!(format!("{err:?}").contains("threads"), "refused for another reason: {err:?}");
    }

    /// SR3: a signed `mem_bytes` is honoured only downward — above the cap (up to `u64::MAX`) the instance gets the cap,
    /// at the cap the cap, below it the request, and `0` (undeclared) the cap. Seen failing first with the `min`
    /// removed (`requested` returned as is).
    #[test]
    fn a_signed_request_only_lowers_the_instance_memory_limit() {
        let cap = 32u64 << 20;
        let host = WasmHost::new().expect("engine").with_memory_cap(cap);
        assert_eq!(host.instance_memory_limit(u64::MAX), cap as usize);
        assert_eq!(host.instance_memory_limit(cap + 1), cap as usize);
        assert_eq!(host.instance_memory_limit(cap), cap as usize);
        assert_eq!(host.instance_memory_limit(cap - 1), (cap - 1) as usize);
        assert_eq!(host.instance_memory_limit(0), cap as usize, "undeclared gets the cap");
        assert_eq!(WasmHost::new().unwrap().instance_memory_limit(0), DEFAULT_MEMORY_LIMIT_BYTES, "the default cap");
    }

    /// #1047's review: an unmetered host reports **no fuel** whatever `[hosts]` names (M2), and a deadline is reported
    /// **rounded up** to the millisecond, so 60 000.9 ms reads 60 001 — past the cap (L5). Seen failing first: the
    /// unmetered host reported `[hosts]`' fuel, and the deadline truncated to 60 000.
    #[test]
    fn an_unmetered_host_reports_no_fuel_and_its_deadline_rounded_up() {
        let h = mycelium::HostsDecl { fuel_per_call: Some(1_000), operator_fuel_per_call: Some(2_000), ..Default::default() };
        let unmetered = WasmHost::new().unwrap().host_policy(&h);
        assert_eq!((unmetered.fuel_per_call, unmetered.operator_fuel_per_call), (None, None), "it meters nothing");
        let metered = WasmHost::metered().unwrap().host_policy(&h);
        assert_eq!((metered.fuel_per_call, metered.operator_fuel_per_call), (Some(1_000), Some(2_000)));
        let host = WasmHost::new().unwrap().with_call_deadline(Some(Duration::from_micros(60_000_900)));
        assert_eq!(host.host_policy(&h).call_deadline_ms, Some(60_001));
        assert!(host.host_policy(&h).call_deadline_ms.unwrap() > mycelium::HOST_CALL_DEADLINE_CAP_MS, "past the cap");
    }

    /// SR3: the memory limit a host reports is **its** cap (`[hosts].memory_limit_bytes`, `with_memory_cap`), the bound
    /// every instance it makes runs under — not the default. Seen failing first with the default reported: a 32 MiB host
    /// read 256 MiB.
    #[test]
    fn a_host_reports_its_own_memory_cap() {
        let h = mycelium::HostsDecl::default();
        let capped = WasmHost::new().unwrap().with_memory_cap(32 << 20);
        assert_eq!(capped.host_policy(&h).memory_limit_bytes, Some(32 << 20));
        assert_eq!(WasmHost::new().unwrap().host_policy(&h).memory_limit_bytes, Some(DEFAULT_MEMORY_LIMIT_BYTES as u64));
        // A provisioner given a host with another cap than the attached policy's is refused (`check_policy`).
        assert_eq!(WasmHost::new().unwrap().check_policy(&capped.host_policy(&h)), Err("the memory limit"));
    }

    /// `deprecations.md` §200: the memory cap is the instance's total across its memories. Three memories, each grown by
    /// 2 MiB under a 4 MiB cap: the first grow fits, the second and third would take the total past it. Seen failing
    /// first with the limiter bounding each memory on its own (`StoreLimits::memory_size`, as before): the second grew.
    #[test]
    fn the_memory_cap_is_the_instances_total_across_memories() {
        let host = WasmHost::new().expect("engine");
        let wat = r#"(module (memory $a 1) (memory $b 1) (memory $c 1)
            (func (export "grow") (param i32) (result i32)
                (if (result i32) (i32.eq (local.get 0) (i32.const 0))
                    (then (memory.grow $a (i32.const 32)))
                    (else (if (result i32) (i32.eq (local.get 0) (i32.const 1))
                        (then (memory.grow $b (i32.const 32)))
                        (else (memory.grow $c (i32.const 32))))))))"#;
        let module = wasmtime::Module::new(host.engine(), wat).expect("compile");
        let mut store = Store::new(host.engine(), InstanceLimits::new(4 * 1024 * 1024, DEFAULT_TABLE_ELEMENTS_LIMIT));
        store.limiter(|l| l);
        store.set_epoch_deadline(u64::MAX / 2);
        let instance = wasmtime::Instance::new(&mut store, &module, &[]).expect("instantiate");
        let grow = instance.get_typed_func::<i32, i32>(&mut store, "grow").expect("export");
        assert_eq!(grow.call(&mut store, 0).expect("call"), 1, "the first memory's grow was refused");
        assert_eq!(grow.call(&mut store, 1).expect("call"), -1, "two memories held past the 4 MiB total");
        assert_eq!(grow.call(&mut store, 2).expect("call"), -1, "three memories held past the 4 MiB total");
    }

    /// `deprecations.md` §200: table elements are bounded across the instance. Seen failing first with no table bound
    /// (`StoreLimits` without `table_elements`, as before): the 2 000 000-element grow succeeded.
    #[test]
    fn table_growth_is_bounded() {
        let host = WasmHost::new().expect("engine");
        let wat = r#"(module (table 1 funcref)
            (func (export "grow") (param i32) (result i32) (table.grow (ref.null func) (local.get 0))))"#;
        let module = wasmtime::Module::new(host.engine(), wat).expect("compile");
        let mut store = Store::new(host.engine(), InstanceLimits::new(DEFAULT_MEMORY_LIMIT_BYTES, DEFAULT_TABLE_ELEMENTS_LIMIT));
        store.limiter(|l| l);
        store.set_epoch_deadline(u64::MAX / 2);
        let instance = wasmtime::Instance::new(&mut store, &module, &[]).expect("instantiate");
        let grow = instance.get_typed_func::<i32, i32>(&mut store, "grow").expect("export");
        assert_eq!(grow.call(&mut store, 1_000).expect("call"), 1, "a small table grow was refused");
        assert_eq!(grow.call(&mut store, 2_000_000).expect("call"), -1, "a table grew past the element bound");
    }
}
