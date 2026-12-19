//! **Declared MCP bridges** (`[[mcp_bridge]]`, [`McpBridgeConfig`](crate::config::McpBridgeConfig)): the configuration
//! form of [`connect_mcp_server`](super::mcp_handle::McpHandle::connect_mcp_server), kept by the node for its life.
//!
//! **Who promises what.** The node keeps the door, exactly as for a server bridged in code — the same bridge task
//! (`mcp::run_mcp_client_task`) serves the tools: the gateway's auth, `mcp:invoke` scope and action preflight, the
//! caller-context check at the receive boundary, provider enforcement where it is on, and the node's own stop
//! (`door_cannot_stop` under a cancellable rule, `cancelled` with `data.door` `bridged_mcp` when authority lapses).
//! **The server proposes names; the node decides** (#905's review, A): a name the server lists is registered only if
//! no other source on this node holds it — a native tool, another bridge — so a bridge never displaces another
//! source, the first registered keeps a name, and a name it skips is counted (`names_refused`) and logged once. At most
//! `MAX_BRIDGED_TOOLS` names of at most `MAX_BRIDGED_TOOL_NAME` bytes are registered. The node writes
//! `tools/{name}/{node}` itself; the server only answers HTTP requests the node sends it, so nothing about the bridge
//! lets it write `tools/` or receive `mcp.invoke` itself. The node promises only
//! its own behaviour about the server: it claims the server's tools while the server answers, withdraws them when it
//! does not, and claims them again when it does.
//!
//! **The supervisor** (one task per entry, [`run`]): connect (`initialize`, `tools/list`, register, serve); while
//! connected, ask the server for its tools every `probe_interval_secs` — a failed answer withdraws the bridged tools
//! (the handle is dropped; a forward parked at the server is abandoned and its caller answered, #905's review, C) and
//! re-bridges with backoff, [`BACKOFF_FIRST_MS`] doubling to [`BACKOFF_MAX_MS`]; a list that differs from the one
//! bridged — compared as a set keyed by name, so a reordered list is the same list — re-bridges at once: the new
//! registration before the old is retired, so a name both carry is never withdrawn (ER10), and the old task finishes
//! the forward in flight unless its tool left the list (#905's re-review, D). Every probe also **reconciles**: the names
//! the bridge serves against the names the list calls for (less what another source holds); any difference
//! re-bridges, so the bridge converges whatever sequence diverged it (#905's final check, F). A failed connect waits the same backoff. Every wait goes through the timer
//! seam (`sim_seam::sleep_ms`); shutdown ends the task and the bridge task withdraws the tools.
//!
//! **The credential.** `credential` names an `[[egress_credentials]]` binding; every request the bridge sends — the
//! handshake, the list, each probe, each forward, each cancel notice — carries the binding's placeholder and is sent
//! through the egress gate, which attaches the value on a request the binding authorises and refuses it anywhere
//! else ([`BridgeTransport`](super::mcp::BridgeTransport)). What the server answers is masked of the value before the
//! node uses it, so an echo reaches neither a gossiped `tools/` value nor a caller. The answer is masked after it is parsed, on its decoded strings and keys, so every JSON escape form
//! is covered (#905's re-review, E). A credential under eight bytes is refused at start: masking it would rewrite
//! ordinary text. A value the server encoded otherwise (base64, percent-encoding) is not masked.
//!
//! **The URL's path and query are treated as secret-bearing**: a log line, a caller's error and `/stats` name the
//! server by `scheme://host:port` only, and a failure by its class.
//!
//! **What this is not.** A restart of the server between two probes that leaves its tool list unchanged is not seen
//! (the bridge is stateless HTTP and needs nothing re-established; an MCP session id is not kept, as
//! `connect_mcp_server` keeps none). One failed probe withdraws the tools: a server that answers intermittently is
//! withdrawn and re-bridged as often, each re-bridge a fresh write of its `tools/` keys. Read once, at `start()`: a
//! changed section takes a restart.

use std::collections::HashSet;
use std::sync::atomic::{AtomicU64, AtomicU8, Ordering};
use std::sync::Arc;
use std::time::Duration;

use serde_json::{json, Value};

use super::mcp::{await_shutdown, url_origin, BridgeFailure, BridgeTransport, McpClientHandle, MAX_BRIDGED_TOOLS, MAX_BRIDGED_TOOL_NAME};
use super::mcp_handle::McpHandle;
use super::TaskCtx;
use crate::config::McpBridgeConfig;

/// The first wait after a failed connect or a lost server, in ms; each further failure doubles it.
pub(crate) const BACKOFF_FIRST_MS: u64 = 1_000;
/// The longest wait between two connect attempts, in ms.
pub(crate) const BACKOFF_MAX_MS: u64 = 60_000;
/// The longest a handshake or a probe waits for the server, in seconds (shorter when the probe interval is).
const REQUEST_TIMEOUT_MAX_SECS: u64 = 10;
/// The most distinct refused names a bridge remembers so as to log each once; past it, refusals are counted, not logged.
const REFUSED_LOGGED_MAX: usize = 1_024;
/// The shortest credential value a declared bridge accepts: masking a shorter one in the server's answers would
/// rewrite ordinary text (#905's review, 5).
pub(crate) const MIN_BRIDGE_CREDENTIAL_BYTES: usize = 8;

const CONNECTING: u8 = 0;
const UP: u8 = 1;
const DOWN: u8 = 2;
const REFUSED: u8 = 3;

const FAILURES: [BridgeFailure; 7] = [
    BridgeFailure::Unreachable,
    BridgeFailure::TimedOut,
    BridgeFailure::Unreadable,
    BridgeFailure::NotJson,
    BridgeFailure::NoToolList,
    BridgeFailure::EgressDenied,
    BridgeFailure::CredentialRefused,
];

fn failure_code(f: BridgeFailure) -> u8 {
    FAILURES.iter().position(|x| *x == f).map_or(0, |i| i as u8 + 1)
}

/// One declared bridge's state, read by `/stats` (`mcp_bridges`). Counters and a class — never a credential, a
/// request, the URL's path or query, or an error's text.
pub(crate) struct BridgeStatus {
    /// `scheme://host:port` of the entry's URL.
    url: String,
    state: AtomicU8,
    tools: AtomicU64,
    connect_attempts: AtomicU64,
    connects: AtomicU64,
    downs: AtomicU64,
    rebridges: AtomicU64,
    /// Names the server listed that the latest connect did not register (another source holds them, or past the caps).
    names_refused: AtomicU64,
    /// Names its connects registered over an installed catalogue tool (SR10's review, M2), cumulative: the operator's
    /// declaration outranks a catalogue install.
    names_displaced: AtomicU64,
    last_failure: AtomicU8,
}

impl BridgeStatus {
    fn new(url: &str) -> Self {
        Self {
            url: url_origin(url),
            state: AtomicU8::new(CONNECTING),
            tools: AtomicU64::new(0),
            connect_attempts: AtomicU64::new(0),
            connects: AtomicU64::new(0),
            downs: AtomicU64::new(0),
            rebridges: AtomicU64::new(0),
            names_refused: AtomicU64::new(0),
            names_displaced: AtomicU64::new(0),
            last_failure: AtomicU8::new(0),
        }
    }

    /// What `/stats` shows for this bridge.
    pub(crate) fn to_json(&self) -> Value {
        let n = |v: &AtomicU64| v.load(Ordering::Relaxed);
        let last = self.last_failure.load(Ordering::Relaxed);
        json!({
            "url": self.url,
            "state": match self.state.load(Ordering::Relaxed) { UP => "up", DOWN => "down", REFUSED => "refused", _ => "connecting" },
            "tools": n(&self.tools),
            "connect_attempts": n(&self.connect_attempts),
            "connects": n(&self.connects),
            "downs": n(&self.downs),
            "rebridges": n(&self.rebridges),
            "names_refused": n(&self.names_refused),
            "names_displaced": n(&self.names_displaced),
            "last_failure": (last > 0).then(|| FAILURES.get(usize::from(last) - 1).map(|f| f.class())).flatten(),
        })
    }

    fn up(&self, index: usize, tools: usize) {
        self.tools.store(tools as u64, Ordering::Relaxed);
        self.connects.fetch_add(1, Ordering::Relaxed);
        self.state.store(UP, Ordering::Relaxed);
        gauge(index, 1.0);
    }

    fn failed(&self, index: usize, why: BridgeFailure) {
        self.tools.store(0, Ordering::Relaxed);
        self.last_failure.store(failure_code(why), Ordering::Relaxed);
        if self.state.swap(DOWN, Ordering::Relaxed) == UP {
            self.downs.fetch_add(1, Ordering::Relaxed);
        }
        gauge(index, 0.0);
    }
}

#[cfg(feature = "metrics")]
fn gauge(index: usize, v: f64) {
    metrics::gauge!("mycelium_mcp_bridge_up", "bridge" => index.to_string()).set(v);
}

#[cfg(not(feature = "metrics"))]
fn gauge(_index: usize, _v: f64) {}

#[cfg(feature = "metrics")]
fn count_attempt(index: usize, outcome: &'static str) {
    metrics::counter!("mycelium_mcp_bridge_connect_attempts_total", "bridge" => index.to_string(), "outcome" => outcome).increment(1);
}

#[cfg(not(feature = "metrics"))]
fn count_attempt(_index: usize, _outcome: &'static str) {}

#[cfg(feature = "metrics")]
fn count_refused(index: usize, n: usize) {
    metrics::counter!("mycelium_mcp_bridge_names_refused_total", "bridge" => index.to_string()).increment(n as u64);
}

#[cfg(not(feature = "metrics"))]
fn count_refused(_index: usize, _n: usize) {}

#[cfg(feature = "metrics")]
fn count_displaced(index: usize, n: usize) {
    metrics::counter!("mycelium_mcp_bridge_names_displaced_total", "bridge" => index.to_string()).increment(n as u64);
}

#[cfg(not(feature = "metrics"))]
fn count_displaced(_index: usize, _n: usize) {}

/// Start one supervisor per `[[mcp_bridge]]` — once per node: a second call finds the statuses set and starts nothing.
pub(crate) fn start(ctx: &Arc<TaskCtx>) {
    let decls = &ctx.config.mcp_bridge;
    if decls.is_empty() {
        return;
    }
    let statuses: Vec<Arc<BridgeStatus>> = decls.iter().map(|d| Arc::new(BridgeStatus::new(&d.url))).collect();
    if ctx.mcp_bridges.set(statuses.clone()).is_err() {
        return;
    }
    for (index, (decl, status)) in decls.iter().zip(statuses).enumerate() {
        let client = super::egress_client::build_or_none(super::egress_client::with_policy(&ctx.config.egress));
        let transport = match (&decl.credential, ctx.egress_credentials.get()) {
            (None, _) => BridgeTransport::plain(client),
            (Some(binding), Some(gate)) => BridgeTransport::gated(client, Arc::clone(gate), binding),
            // `validate()` and the gate's load refuse this before `start()` gets here; should it ever not, the bridge
            // is not run without the credential it names.
            (Some(_), None) => {
                status.state.store(REFUSED, Ordering::Relaxed);
                tracing::error!(bridge = index, "declared MCP bridge: its credential binding is not loaded; not bridged");
                continue;
            }
        };
        ctx.spawn_task(run(Arc::clone(ctx), index, decl.clone(), status, transport));
    }
}

/// The statuses `/stats` reports, in configuration order (empty when none is declared).
pub(crate) fn statuses(ctx: &TaskCtx) -> Vec<Value> {
    ctx.mcp_bridges.get().map(|s| s.iter().map(|b| b.to_json()).collect()).unwrap_or_default()
}

/// A tool list as a set keyed by name: sorted `(name, the entry)` pairs, so a reordered list compares equal.
fn canonical(tools: &[Value]) -> Vec<(String, String)> {
    let mut v: Vec<(String, String)> =
        tools.iter().map(|t| (t["name"].as_str().unwrap_or_default().to_string(), t.to_string())).collect();
    v.sort();
    v
}

/// One bridge's supervisor state, kept across its connects.
struct Supervisor {
    ctx: Arc<TaskCtx>,
    index: usize,
    decl: McpBridgeConfig,
    status: Arc<BridgeStatus>,
    transport: BridgeTransport,
    origin: String,
    timeout: Duration,
    /// The names the current connect registered, with their registration ids — what a re-bridge may keep.
    own: Vec<(Arc<str>, u64)>,
    /// Earlier connects' registrations that may still be live — a retired task finishing a forward (#905's final
    /// check, F). This bridge's own, so never "another source"; pruned once withdrawn.
    retiring: Vec<(Arc<str>, u64)>,
    /// Refused names already logged (bounded).
    logged: HashSet<String>,
}

/// A connect that registered a tool list: its handle and the list, as a set keyed by name.
struct Live {
    /// Dropping it withdraws the bridge's tools and abandons a forward in flight; a re-bridge retires it instead.
    handle: McpClientHandle,
    tools: Vec<(String, String)>,
}

impl Supervisor {
    /// Connect (or re-bridge, keeping the names `own` holds); `Ok` with the handle when the server gave a tool list.
    async fn connect(&mut self) -> Result<Live, BridgeFailure> {
        let mcp = McpHandle { ctx: Arc::clone(&self.ctx) };
        self.prune();
        let ours: Vec<(Arc<str>, u64)> = self.own.iter().chain(&self.retiring).cloned().collect();
        let b = mcp.connect_bridged(self.decl.url.clone(), self.transport.clone(), Some(self.timeout), Some(&ours)).await?;
        self.status.names_refused.store(b.refused.len() as u64, Ordering::Relaxed);
        count_refused(self.index, b.refused.len());
        for name in &b.refused {
            if self.logged.len() < REFUSED_LOGGED_MAX && self.logged.insert(name.clone()) {
                tracing::warn!(bridge = self.index, server = %self.origin, tool = ?name,
                    "declared MCP bridge: the server lists a name this node does not register for it (another source \
                     serves it here, or past the bridge's caps)");
            }
        }
        // SR10's review, M2: a name an installed catalogue tool held is the operator's — registered over it, counted
        // and logged; the install keeps serving its `cap.invoke` kind.
        self.status.names_displaced.fetch_add(b.displaced.len() as u64, Ordering::Relaxed);
        count_displaced(self.index, b.displaced.len());
        for name in &b.displaced {
            tracing::warn!(bridge = self.index, server = %self.origin, tool = ?name,
                "declared MCP bridge: registered over an installed catalogue tool of the same name — the operator's \
                 declaration serves it; the install keeps its cap.invoke kind (SR10)");
        }
        let Some(tools) = b.tools else { return Err(BridgeFailure::NoToolList) };
        let previous = std::mem::replace(&mut self.own, b.registered);
        self.retiring.extend(previous);
        Ok(Live { handle: b.handle, tools: canonical(&tools) })
    }

    fn key(&self, name: &str) -> String {
        format!("tools/{name}/{}", self.ctx.node_id)
    }

    /// Forget earlier registrations that are no longer live (their task has ended and withdrawn them).
    fn prune(&mut self) {
        let holders = &self.ctx.core.soft_state_holders;
        let node = self.ctx.node_id.to_string();
        self.retiring.retain(|(n, id)| holders.is_live(&format!("tools/{n}/{node}"), *id));
    }

    /// **Reconcile** (#905's final check, F — the maintainer's decision: converge, don't special-case): do the names this
    /// bridge serves now differ from the names it should serve — what the server lists, within the caps, less what
    /// another source on this node holds? Then it re-bridges, whatever sequence produced the difference. A name whose
    /// registration this node refused outright (too large for a frame, the store full) counts as served, so it does not
    /// re-bridge on every probe.
    fn diverged(&self, listed: &[Value]) -> bool {
        let holders = &self.ctx.core.soft_state_holders;
        let ours: Vec<u64> = self.own.iter().chain(&self.retiring).map(|(_, id)| *id).collect();
        let mut should: Vec<&str> = Vec::new();
        for t in listed {
            let Some(name) = t["name"].as_str() else { continue };
            if name.len() > MAX_BRIDGED_TOOL_NAME || should.len() >= MAX_BRIDGED_TOOLS || should.contains(&name) {
                continue;
            }
            // An installed catalogue tool's registration does not hold a name against the declaration (SR10's review, M2).
            if !holders.held_by_other_than_yielding(&self.key(name), &ours) {
                should.push(name);
            }
        }
        let mut serving: Vec<&str> = self
            .own
            .iter()
            .filter(|(n, id)| *id == 0 || holders.holds(&self.key(n), *id))
            .map(|(n, _)| n.as_ref())
            .collect();
        should.sort_unstable();
        serving.sort_unstable();
        should != serving
    }
}

/// One declared bridge, for the node's life (the module doc says what it does and does not do).
async fn run(ctx: Arc<TaskCtx>, index: usize, decl: McpBridgeConfig, status: Arc<BridgeStatus>, transport: BridgeTransport) {
    let mut shutdown = ctx.shutdown_tx.subscribe();
    let probe_ms = decl.probe_interval_secs.saturating_mul(1_000);
    let timeout = Duration::from_secs(decl.probe_interval_secs.min(REQUEST_TIMEOUT_MAX_SECS));
    let origin = url_origin(&decl.url);
    let mut sup = Supervisor {
        ctx, index, decl, status, transport, origin, timeout, own: Vec::new(), retiring: Vec::new(), logged: HashSet::new(),
    };
    let mut backoff = BACKOFF_FIRST_MS;
    loop {
        sup.status.connect_attempts.fetch_add(1, Ordering::Relaxed);
        let connected = tokio::select! { biased;
            _ = await_shutdown(&mut shutdown) => return,
            c = sup.connect() => c,
        };
        let why = match connected {
            Ok(live) => {
                count_attempt(index, "connected");
                sup.status.up(index, sup.own.len());
                tracing::info!(bridge = index, server = %sup.origin, tools = sup.own.len(), "declared MCP bridge: bridged");
                backoff = BACKOFF_FIRST_MS;
                match keep(&mut sup, &mut shutdown, live, probe_ms).await {
                    Some(why) => why,
                    None => return,
                }
            }
            Err(why) => why,
        };
        // The dropped bridge's registrations are withdrawn as its task ends; until then they are still this bridge's.
        let dropped = std::mem::take(&mut sup.own);
        sup.retiring.extend(dropped);
        count_attempt(index, "failed");
        let was_up = sup.status.state.load(Ordering::Relaxed) == UP;
        sup.status.failed(index, why);
        if was_up || sup.status.connect_attempts.load(Ordering::Relaxed) == 1 {
            tracing::warn!(bridge = index, server = %sup.origin, failure = why.class(), retry_ms = backoff,
                "declared MCP bridge: server not bridged; retrying with backoff");
        } else {
            tracing::debug!(bridge = index, server = %sup.origin, failure = why.class(), retry_ms = backoff,
                "declared MCP bridge: retry failed");
        }
        tokio::select! { biased;
            _ = await_shutdown(&mut shutdown) => return,
            _ = mycelium_core::sim_seam::sleep_ms("mcp_bridge/backoff", backoff) => {}
        }
        backoff = backoff.saturating_mul(2).min(BACKOFF_MAX_MS);
    }
}

/// Keep a connected bridge until its server fails a probe (`Some(why)`; the tools are withdrawn when the handle drops
/// on return) or the node shuts down (`None`).
async fn keep(sup: &mut Supervisor, shutdown: &mut tokio::sync::watch::Receiver<bool>, mut live: Live, probe_ms: u64) -> Option<BridgeFailure> {
    loop {
        tokio::select! { biased;
            _ = await_shutdown(shutdown) => return None,
            _ = mycelium_core::sim_seam::sleep_ms("mcp_bridge/probe", probe_ms) => {}
        }
        let listed = tokio::select! { biased;
            _ = await_shutdown(shutdown) => return None,
            l = super::mcp::list_tools(&sup.transport, &sup.decl.url, Some(sup.timeout)) => l,
        };
        sup.prune();
        match listed {
            Ok(Some(now)) if canonical(&now) == live.tools && !sup.diverged(&now) => {}
            Ok(Some(_)) => {
                // A changed list, or names served that differ from those the list calls for (reconcile, F): bridge it
                // anew, and only then retire the old registration (ER10 — a name both carry keeps its key; a name only
                // the old one carried is withdrawn).
                let fresh = tokio::select! { biased;
                    _ = await_shutdown(shutdown) => return None,
                    c = sup.connect() => c,
                };
                match fresh {
                    Ok(next) => {
                        // Retired, not dropped (#905's re-review, D): a forward in flight finishes unless its tool
                        // left the list; only a failed probe, a removal or shutdown abandons one.
                        let kept: Vec<Arc<str>> = sup.own.iter().map(|(n, _)| Arc::clone(n)).collect();
                        std::mem::replace(&mut live, next).handle.retire(kept);
                        sup.status.tools.store(sup.own.len() as u64, Ordering::Relaxed);
                        sup.status.rebridges.fetch_add(1, Ordering::Relaxed);
                    }
                    Err(why) => return Some(why),
                }
            }
            Ok(None) => return Some(BridgeFailure::NoToolList),
            Err(why) => return Some(why),
        }
    }
}

#[cfg(test)]
#[path = "mcp_declared_tests.rs"]
mod tests;
