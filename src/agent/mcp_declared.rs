//! **Declared MCP bridges** (`[[mcp_bridge]]`, [`McpBridgeConfig`](crate::config::McpBridgeConfig)): the configuration
//! form of [`connect_mcp_server`](super::mcp_handle::McpHandle::connect_mcp_server), kept by the node for its life.
//!
//! **Who promises what.** The node keeps the door, exactly as for a server bridged in code — the same bridge task
//! (`mcp::run_mcp_client_task`) serves the tools: the gateway's auth, `mcp:invoke` scope and action preflight, the
//! caller-context check at the receive boundary, provider enforcement where it is on, and the node's own stop
//! (`door_cannot_stop` under a cancellable rule, `cancelled` with `data.door` `bridged_mcp` when authority lapses).
//! The node writes `tools/{name}/{node}` from what the server lists; the server only answers HTTP requests the node
//! sends it, so nothing about the bridge lets it write `tools/` or receive `mcp.invoke` itself. The node promises only
//! its own behaviour about the server: it claims the server's tools while the server answers, withdraws them when it
//! does not, and claims them again when it does.
//!
//! **The supervisor** (one task per entry, [`run`]): connect (`initialize`, `tools/list`, register, serve); while
//! connected, ask the server for its tools every `probe_interval_secs` — a failed answer withdraws the bridged tools
//! (the handle is dropped) and re-bridges with backoff, [`BACKOFF_FIRST_MS`] doubling to [`BACKOFF_MAX_MS`]; a list
//! that differs from the one bridged re-bridges at once (the new registration before the old is dropped, so a name
//! both carry is never withdrawn — ER10). A failed connect waits the same backoff. Every wait goes through the timer
//! seam (`sim_seam::sleep_ms`); shutdown ends the task and the bridge task withdraws the tools.
//!
//! **The credential.** `credential` names an `[[egress_credentials]]` binding; every request the bridge sends — the
//! handshake, the list, each probe, each forward, each cancel notice — carries the binding's placeholder and is sent
//! through the egress gate, which attaches the value on a request the binding authorises and refuses it anywhere
//! else ([`BridgeTransport`](super::mcp::BridgeTransport)). What the server answers is masked of the value before the
//! node reads it, so an echo reaches neither a gossiped `tools/` value nor a caller.
//!
//! **What this is not.** A restart of the server between two probes that leaves its tool list unchanged is not seen
//! (the bridge is stateless HTTP and needs nothing re-established; an MCP session id is not kept, as
//! `connect_mcp_server` keeps none). One failed probe withdraws the tools: a server that answers intermittently is
//! withdrawn and re-bridged as often, each re-bridge a fresh write of its `tools/` keys. Read once, at `start()`: a
//! changed section takes a restart.

use std::sync::atomic::{AtomicU64, AtomicU8, Ordering};
use std::sync::Arc;
use std::time::Duration;

use serde_json::{json, Value};

use super::mcp::{await_shutdown, BridgeTransport, McpError};
use super::mcp_handle::McpHandle;
use super::TaskCtx;
use crate::config::McpBridgeConfig;

/// The first wait after a failed connect or a lost server, in ms; each further failure doubles it.
pub(crate) const BACKOFF_FIRST_MS: u64 = 1_000;
/// The longest wait between two connect attempts, in ms.
pub(crate) const BACKOFF_MAX_MS: u64 = 60_000;
/// The longest a handshake or a probe waits for the server, in seconds (shorter when the probe interval is).
const REQUEST_TIMEOUT_MAX_SECS: u64 = 10;

const CONNECTING: u8 = 0;
const UP: u8 = 1;
const DOWN: u8 = 2;
const REFUSED: u8 = 3;

/// Why the last connect or probe failed — a class, never the error's text.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
enum Failure {
    None = 0,
    /// No answer: refused, reset, timed out, or an HTTP error.
    Unreachable = 1,
    /// An answer that is not JSON.
    NotJson = 2,
    /// A JSON answer with no `result.tools` array.
    NoToolList = 3,
    /// The egress allow-list refused the URL or a redirect hop.
    EgressDenied = 4,
    /// The egress gate refused to attach the credential (the binding does not authorise the URL or a hop).
    CredentialRefused = 5,
}

impl Failure {
    fn name(code: u8) -> Option<&'static str> {
        match code {
            1 => Some("unreachable"),
            2 => Some("not_json"),
            3 => Some("no_tool_list"),
            4 => Some("egress_denied"),
            5 => Some("credential_refused"),
            _ => None,
        }
    }

    fn of(e: &McpError) -> Failure {
        match e {
            McpError::Transport(m) if m.starts_with("egress denied") || m.starts_with("egress: ") => Failure::EgressDenied,
            McpError::Transport(m) if m.starts_with("egress credential") => Failure::CredentialRefused,
            McpError::SerdeJson(_) => Failure::NotJson,
            _ => Failure::Unreachable,
        }
    }
}

/// One declared bridge's state, read by `/stats` (`mcp_bridges`). Counters and a class — never a credential, a
/// request or an error's text.
pub(crate) struct BridgeStatus {
    /// The entry's URL without its query or fragment.
    url: String,
    state: AtomicU8,
    tools: AtomicU64,
    connect_attempts: AtomicU64,
    connects: AtomicU64,
    downs: AtomicU64,
    rebridges: AtomicU64,
    last_failure: AtomicU8,
}

impl BridgeStatus {
    fn new(url: &str) -> Self {
        let url = match url::Url::parse(url) {
            Ok(mut u) => {
                u.set_query(None);
                u.set_fragment(None);
                u.to_string()
            }
            Err(_) => String::new(),
        };
        Self {
            url,
            state: AtomicU8::new(CONNECTING),
            tools: AtomicU64::new(0),
            connect_attempts: AtomicU64::new(0),
            connects: AtomicU64::new(0),
            downs: AtomicU64::new(0),
            rebridges: AtomicU64::new(0),
            last_failure: AtomicU8::new(Failure::None as u8),
        }
    }

    /// What `/stats` shows for this bridge.
    pub(crate) fn to_json(&self) -> Value {
        let n = |v: &AtomicU64| v.load(Ordering::Relaxed);
        json!({
            "url": self.url,
            "state": match self.state.load(Ordering::Relaxed) { UP => "up", DOWN => "down", REFUSED => "refused", _ => "connecting" },
            "tools": n(&self.tools),
            "connect_attempts": n(&self.connect_attempts),
            "connects": n(&self.connects),
            "downs": n(&self.downs),
            "rebridges": n(&self.rebridges),
            "last_failure": Failure::name(self.last_failure.load(Ordering::Relaxed)),
        })
    }

    fn up(&self, index: usize, tools: usize) {
        self.tools.store(tools as u64, Ordering::Relaxed);
        self.connects.fetch_add(1, Ordering::Relaxed);
        self.state.store(UP, Ordering::Relaxed);
        gauge(index, 1.0);
    }

    fn failed(&self, index: usize, why: Failure) {
        self.tools.store(0, Ordering::Relaxed);
        self.last_failure.store(why as u8, Ordering::Relaxed);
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

/// One declared bridge, for the node's life (the module doc says what it does and does not do).
async fn run(ctx: Arc<TaskCtx>, index: usize, decl: McpBridgeConfig, status: Arc<BridgeStatus>, transport: BridgeTransport) {
    let mut shutdown = ctx.shutdown_tx.subscribe();
    let mcp = McpHandle { ctx: Arc::clone(&ctx) };
    let host = url::Url::parse(&decl.url).ok().and_then(|u| u.host_str().map(str::to_string)).unwrap_or_default();
    let probe_ms = decl.probe_interval_secs.saturating_mul(1_000);
    let timeout = Duration::from_secs(decl.probe_interval_secs.min(REQUEST_TIMEOUT_MAX_SECS));
    let mut backoff = BACKOFF_FIRST_MS;
    loop {
        status.connect_attempts.fetch_add(1, Ordering::Relaxed);
        let connected = tokio::select! { biased;
            _ = await_shutdown(&mut shutdown) => return,
            c = mcp.connect_bridged(decl.url.clone(), transport.clone(), Some(timeout)) => c,
        };
        let why = match connected {
            Ok(b) => match b.tools {
                Some(tools) => {
                    count_attempt(index, "connected");
                    status.up(index, tools.len());
                    tracing::info!(bridge = index, %host, tools = tools.len(), "declared MCP bridge: bridged");
                    backoff = BACKOFF_FIRST_MS;
                    match keep(&mcp, &decl, &status, &transport, &mut shutdown, b.handle, tools, probe_ms, timeout).await {
                        Some(why) => why,
                        None => return,
                    }
                }
                None => Failure::NoToolList,
            },
            Err(e) => Failure::of(&e),
        };
        count_attempt(index, "failed");
        let was_up = status.state.load(Ordering::Relaxed) == UP;
        status.failed(index, why);
        if was_up || status.connect_attempts.load(Ordering::Relaxed) == 1 {
            tracing::warn!(bridge = index, %host, failure = ?why, retry_ms = backoff, "declared MCP bridge: server not bridged; retrying with backoff");
        } else {
            tracing::debug!(bridge = index, %host, failure = ?why, retry_ms = backoff, "declared MCP bridge: retry failed");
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
#[allow(clippy::too_many_arguments)]
async fn keep(
    mcp: &McpHandle,
    decl: &McpBridgeConfig,
    status: &BridgeStatus,
    transport: &BridgeTransport,
    shutdown: &mut tokio::sync::watch::Receiver<bool>,
    mut handle: super::mcp::McpClientHandle,
    mut tools: Vec<Value>,
    probe_ms: u64,
    timeout: Duration,
) -> Option<Failure> {
    loop {
        tokio::select! { biased;
            _ = await_shutdown(shutdown) => return None,
            _ = mycelium_core::sim_seam::sleep_ms("mcp_bridge/probe", probe_ms) => {}
        }
        let listed = tokio::select! { biased;
            _ = await_shutdown(shutdown) => return None,
            l = super::mcp::list_tools(transport, &decl.url, Some(timeout)) => l,
        };
        match listed {
            Ok(Some(now)) if now == tools => {}
            Ok(Some(_)) => {
                // A changed list: bridge it anew, and only then drop the old registration (ER10 — a name both carry
                // keeps its key; a name only the old one carried is withdrawn).
                let fresh = tokio::select! { biased;
                    _ = await_shutdown(shutdown) => return None,
                    c = mcp.connect_bridged(decl.url.clone(), transport.clone(), Some(timeout)) => c,
                };
                match fresh {
                    Ok(b) => match b.tools {
                        Some(now) => {
                            drop(std::mem::replace(&mut handle, b.handle));
                            status.tools.store(now.len() as u64, Ordering::Relaxed);
                            status.rebridges.fetch_add(1, Ordering::Relaxed);
                            tools = now;
                        }
                        None => return Some(Failure::NoToolList),
                    },
                    Err(e) => return Some(Failure::of(&e)),
                }
            }
            Ok(None) => return Some(Failure::NoToolList),
            Err(e) => return Some(Failure::of(&e)),
        }
    }
}

#[cfg(test)]
#[path = "mcp_declared_tests.rs"]
mod tests;
