//! Embedded HTTP server — Layer 3 + Layer 4 gateway.
//!
//! ## Library-level endpoints
//! Public (the M16 edge criterion — what a probe, balancer or scraper needs without a credential):
//! - `GET  /health`                — liveness probe
//! - `GET  /ready`                 — readiness probe (startup complete → serving; caps gossip independently)
//! - `GET  /stats`                 — KV store metrics (node_id, store_entries, dropped_frames, task_count)
//! - `GET  /metrics`               — Prometheus exposition
//! - `GET  /bulk/{corr_id}`        — staged bulk payload; the per-call random nonce *is* the credential
//!
//! Behind the gateway bearer (and scope) boundary whenever a token model is configured — open only
//! when none is, exactly like `/gateway/*` (since 2026-09-05; before, these answered with no token):
//! - `GET  /consensus/{*slot}`      — inspect committed value + ballot for a consensus slot (`consensus:read`)
//! - `GET  /signals/{kind}`        — SSE stream of admitted signals (`mesh:read`)
//! - `POST /mcp`                   — JSON-RPC 2.0 MCP protocol bridge (`mcp:invoke`)
//!
//! ## Language-bridge gateway endpoints (`/gateway/*`)
//! These endpoints let Python/TypeScript agents participate in the mesh
//! without a Rust dependency. The gateway is the HTTP sidecar described in
//! the Layer 4 architecture.
//!
//! - `POST   /gateway/capability/advertise`    — advertise a capability; returns handle_id
//! - `POST   /gateway/capability/{handle_id}/heartbeat` — renew a leased advertisement
//! - `DELETE /gateway/capability/{handle_id}`  — retract (tombstone) a capability
//! - `GET    /gateway/capability/resolve`      — filter-match with optional caller_id scoping
//! - `POST   /gateway/signal/emit`             — fire a signal into the mesh
//! - `GET    /gateway/signal/sse/{kind}`       — SSE stream for a signal kind
//! - `GET    /gateway/demand`                  — demand pressure for a capability filter
//! - `POST   /gateway/rpc/call`               — blocking RPC call to a named node
//! - `GET    /gateway/rpc/serve/{kind}`        — SSE stream of incoming RPC requests
//! - `POST   /gateway/rpc/respond`             — send reply to an in-flight RPC request
//! - `POST   /gateway/mcp/provide`             — SSE stream that provides an MCP tool from this client (#974)
//! - `POST   /gateway/mcp/provide/respond`     — answer a call a provide stream was handed
//! - `POST   /gateway/scatter`                 — scatter-gather RPC to multiple targets
//! - `GET    /gateway/kv?key=K`                — read a KV key
//! - `POST   /gateway/kv`                      — write a KV key
//! - `DELETE /gateway/kv?key=K`                — delete (tombstone) a KV key
//! - `GET    /gateway/kv/keys?prefix=P`        — list live keys (optionally filtered)
//! - `POST   /gateway/kv/quorum`               — write, then ask peers who holds it (item 1 PR 4b)
//! - `GET    /gateway/mailbox/{kind}`          — SSE stream of mailbox events for this node
//! - `POST   /gateway/mailbox/deliver`         — deliver an event to a target's mailbox
//! - `GET    /gateway/shard/{ns}/{name}?key=K` — deterministic shard owner for a key
//! - `POST   /gateway/shard/emit`              — emit signal to consistent-hash owner
//! - `POST   /gateway/consensus/cross_group_propose` — multi-group independent-quorum proposal
//!
//! Started when `GossipConfig::http_port` is `Some(port)`. Shuts down cleanly
//! when the agent's broadcast shutdown signal fires.
//!
//! ## Layout (plan row P5, 2026-10-12)
//!
//! One file per route family, and one shared layer every family goes through — split from a single
//! 9,889-line `http.rs` with no route, scope or handler changed:
//!
//! - `mod.rs` — this file: the handler state (`HttpCtx`), the listener and TLS, the router, the public surface
//! - `authz.rs` — **the shared authorisation-and-evidence layer**: `gateway_auth` (bearer, then scope),
//!   `required_scope`, the AE preflight and its evidence records, the protected-kind / protected-key /
//!   owned-stream refusals every door calls
//! - `node.rs` (probes, `/consensus/{*slot}`) · `mcp_bridge.rs` (`/mcp`) · `signals.rs` · `caps.rs` ·
//!   `mesh.rs` (rpc, scatter, mailbox, shard) · `kv.rs` · `overlay.rs` (consensus, lock, election, log,
//!   reliable delivery) · `govern.rs` (governance + the fleet reads) · `compliance.rs` (audit, transparency,
//!   revoke) · `llm_bridge.rs` · `federation_routes.rs` · `schedules.rs` (a client's schedule run stream, Y12)
//! - `http_tests.rs` (module `tests`), `gateway_caller_tests.rs`, `ae_seam_tests.rs` — the test modules, as
//!   they were; `remainder_tests.rs` — post-360 row E's
//!
//! Every family file opens with `use super::*;`, and this file glob-imports every family back, so the
//! families, the imports below and the sibling `agent` modules named below are one namespace — a handler
//! reaches `super::helpers` or `dispatch_refused` exactly as it did in the single file.

use axum::{
    Router,
    extract::{Path, Query, Request, State},
    http::{StatusCode, header},
    middleware::{self, Next},
    response::{IntoResponse, Json, Response, Sse},
    response::sse::{Event, KeepAlive},
    routing::{delete, get, post},
};
#[cfg(feature = "compliance")]
use axum::extract::MatchedPath;
use bytes::{BufMut, Bytes, BytesMut};
use serde::Deserialize;
use serde_json::json;
use std::{
    collections::HashMap,
    convert::Infallible,
    net::SocketAddr,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::sync::{oneshot, watch, Notify};
use tokio_stream::wrappers::ReceiverStream;
use tokio_stream::StreamExt as _;
use tracing::{info, warn};

use crate::LogEntry;
#[cfg(feature = "consensus")]
#[cfg(feature = "consensus")]
use super::overlay_consistent::LockGuard;

use super::TaskCtx;
use super::gateway_caller::{self, GatewayDispatchError, ResolvedPrincipal};
use axum::Extension;

// The sibling `agent` modules the handlers reach as `super::x` — named here so that path still resolves
// from a family file one level down. Gated as the modules themselves are.
use super::{
    capability_ops, electorate, emergent, guarantee, helpers, intent, mailbox, membership_governor, replica_sync,
    rpc, sharding, timing_governor, tuning_governor,
};
#[cfg(feature = "consensus")]
use super::{consensus_handle, migration};
#[cfg(feature = "compliance")]
use super::{audit, audit_evidence, audit_start, audit_witness, client_cert, revocation, transparency};
#[cfg(all(feature = "gateway", feature = "tls"))]
use super::{action_evaluator, evidence_journal, federation_http, fleet_history, gateway_authority, gateway_member_keys, grant_refusals, grant_requests, grant_revocations, provider_enforcement, refusal_rate};

mod authz;
mod caps;
/// Opt-in cross-origin reads for a browser page on another origin (adopter-surface Y3, D28).
mod cors;
pub(crate) use cors::CORS_READ_PATHS;
#[cfg(feature = "compliance")]
mod compliance;
#[cfg(feature = "tls")]
mod federation_routes;
mod govern;
mod kv;
mod listener;
#[cfg(feature = "llm")]
mod llm_bridge;
mod mcp_bridge;
/// #974: an SDK application provides an MCP tool through its stream (`mcp:provide`).
mod mcp_provide;
/// The supervisor's door for grants (adopter-surface X3): a grant is signed by the node's identity and decided by the preflight.
#[cfg(feature = "tls")]
pub(crate) mod grants;
#[cfg(all(feature = "tls", feature = "compliance"))]
pub(crate) use grants::{decide_grant, GrantDecision, GrantRefusal};
#[cfg(all(test, feature = "compliance"))]
pub(crate) use grants::hold_issue_after_checkpoint;
#[cfg(all(test, any(feature = "compliance", all(feature = "tls", feature = "consensus"))))]
pub(crate) use mcp_bridge::TEST_DISPATCH_TIMEOUT_MS;
#[cfg(all(test, feature = "tls", feature = "consensus"))]
pub(crate) use mcp_bridge::TEST_LAST_TIMEOUT;
#[cfg(feature = "a2a")]
pub(crate) use mcp_bridge::note_misplaced_causal_headers;
/// `/mcp`'s dispatch timeout, read by the cancel tests' 30 s race (#868).
#[cfg(all(test, feature = "compliance"))]
pub(crate) use mcp_bridge::mcp_dispatch_timeout;
mod mesh;
#[cfg(all(feature = "gateway", feature = "tls"))]
mod served_call;
mod node;
mod overlay;
/// The schedule run stream (adopter-surface Y12): the gateway's node stands in a schedule's holder band for a client.
mod schedules;
mod signals;

use authz::*;
use caps::*;
#[cfg(feature = "compliance")]
use compliance::*;
#[cfg(feature = "tls")]
use federation_routes::*;
use govern::*;
use kv::*;
#[cfg(feature = "llm")]
use llm_bridge::*;
use mcp_bridge::*;
use mcp_provide::*;
use mesh::*;
use node::*;
use overlay::*;
#[cfg(feature = "consensus")]
pub(crate) use overlay::leave_log_groups;
use schedules::*;
use signals::*;

// The public surface of this module, unchanged: what `agent/mod.rs`, `a2a.rs` and `provider_enforcement.rs` name.
pub use authz::{GatewayPreflight, GatewayRefusal};
#[cfg(all(feature = "gateway", feature = "tls"))]
pub(crate) use authz::{ae_decide, ae_preflight, ae_preflight_door, ae_record_execution, release_grant_claim_after, release_unspent_grant_claim, Decided, Preflight};
#[cfg(all(feature = "gateway", feature = "tls", feature = "a2a"))]
pub(crate) use authz::observed_execution;
#[cfg(all(test, feature = "gateway", feature = "tls"))]
pub(crate) use authz::TEST_HISTORY_REFUSES_ADMIT;
#[cfg(all(test, feature = "gateway", feature = "tls", feature = "compliance"))]
pub(crate) use mesh::test_hooks as mesh_test_hooks;
#[cfg(all(test, feature = "compliance"))]
pub(crate) use authz::pre_execution_refusal;
#[cfg(all(test, feature = "gateway", feature = "tls", feature = "consensus"))]
pub(crate) use authz::{ae_preflight_routed, TEST_RECORD_PAUSE_MS};
#[cfg(all(feature = "gateway", feature = "tls", feature = "a2a"))]
pub(crate) use authz::ENFORCEMENT_POINT_A2A;

/// A declaring serve stream as `rpc/respond` finds it: the principal that opened it, and where its loop is told that
/// a `(sender, nonce)` it was handed has ended (the window's one release rule, `mesh::gw_rpc_respond`).
#[cfg(all(feature = "gateway", feature = "tls"))]
type ServeStreamEnds = (Arc<str>, tokio::sync::mpsc::UnboundedSender<(crate::node_id::NodeId, u64)>);

/// Every door this build serves that asks the action evaluator, with the operation it asks under: `(enforcement
/// point, operation)` (identity-and-lifecycle I0). `[authority]` maps each operation, so none of this node's doors
/// is refused *unmapped* before a rule is read, and refuses the start naming any door its evaluator leaves
/// unmapped. The provider's protected kinds are added by the caller from the configuration (`protected_rpc_kinds`).
/// Not listed: the take, claim and emit doors (adopter-surface Y11), which ask only when an exposure rule selects
/// the request — and `[authority]` attaches no exposure policy.
#[cfg(all(feature = "gateway", feature = "tls"))]
#[cfg_attr(not(feature = "compliance"), allow(dead_code))]
pub(crate) fn evaluated_doors() -> Vec<(&'static str, &'static str)> {
    #[allow(unused_mut)]
    let mut doors = vec![
        (authz::ENFORCEMENT_POINT_MCP, "tools/call"),
        (grants::ENFORCEMENT_POINT_GRANT_ISSUE, "grant.issue"),
        (grants::ENFORCEMENT_POINT_GRANT_ISSUE, "grant.refuse"),
        (grants::ENFORCEMENT_POINT_GRANT_ISSUE, "grant.revoke"),
        (authz::ENFORCEMENT_POINT_FEDERATION, "federation.call"),
    ];
    #[cfg(feature = "llm")]
    doors.extend([(authz::ENFORCEMENT_POINT_LLM_CALL, super::signal_kind::LLM_INVOKE), (authz::ENFORCEMENT_POINT_LLM_STREAM, super::signal_kind::LLM_INVOKE)]);
    #[cfg(feature = "a2a")]
    doors.push((authz::ENFORCEMENT_POINT_A2A, "skill.invoke"));
    doors
}

// The protected-kind list (`BUILTIN_PROTECTED_RPC_KINDS`) and its predicate live ungated in
// `agent/mod.rs` since the wasm host began refusing them at a component's `mesh.emit` (a build
// without the gateway has that door too).
pub(crate) use super::is_protected_kind;

/// Shared state passed to every HTTP handler.
struct HttpCtx {
    agent_ctx:       Arc<TaskCtx>,
    /// Capability handle table for the language gateway.
    /// Key: opaque handle_id string returned to the caller.
    /// Value: dropping it (map removal) tombstones the capability.
    gateway_caps:    Arc<Mutex<HashMap<String, GatewayCapHandle>>>,
    /// Distributed lock guards held on behalf of HTTP clients.
    /// Key: opaque guard_id returned to the caller.
    /// Drop-on-remove tombstones `lock/{name}` in the gossip KV.
    #[cfg(feature = "consensus")]
    lock_guards:     Arc<Mutex<HashMap<String, LockGuard>>>,
    /// Shutdown receiver used when spawning gateway advertisement tasks.
    shutdown_rx:     watch::Receiver<bool>,
    /// Prometheus scrape handle (only present when the `metrics` feature is enabled).
    #[cfg(feature = "metrics")]
    prometheus:      metrics_exporter_prometheus::PrometheusHandle,
    /// OIDC verifier (WS4) — present when `GossipConfig::oidc` is set. Validates
    /// JWT bearers against the IdP JWKS and maps groups to gateway scopes.
    #[cfg(feature = "compliance")]
    oidc:            Option<Arc<super::oidc::OidcVerifier>>,
    /// Requests streamed to SDK agents: `(sender, nonce, principal)` → when it was streamed and
    /// whether it has been answered. `gw_rpc_serve` records one when it streams a request to the
    /// principal that opened the stream (first record wins — a second stream of the same principal
    /// on the same kind does not reset it); `gw_rpc_respond` answers only a request recorded for the
    /// responding principal, once, and accepts a repeat from that principal idempotently (#587 F1:
    /// replicated serve loops). Bounded: entries older than `SERVED_RPC_TTL_MS` are evicted every
    /// `SERVED_RPC_SWEEP_EVERY` inserts or when the map reaches `SERVED_RPC_CAP`, and past the cap
    /// the oldest goes. Lock-order row 55 — leaf, µs (amortised).
    served_rpcs:     Mutex<ServedRpcs>,
    /// Repeat answers to an already-answered request, accepted and dropped (`/stats`
    /// `rpc_respond_duplicates`): a replicated serve loop's losing replica.
    rpc_respond_duplicates: std::sync::atomic::AtomicU64,
    /// The declaring `rpc/serve` streams open now, by id (I4, PR 3b; #806's confirm round, C1): where `rpc/respond`
    /// tells a stream's loop that the stream ended a request, for its window. Lock-free (papaya); each loop inserts
    /// and removes only its own id.
    #[cfg(all(feature = "gateway", feature = "tls"))]
    serve_streams: papaya::HashMap<u128, ServeStreamEnds>,
    /// Identity-and-lifecycle I4, PR 3b: the calls `rpc/serve` streamed that hold something — a cohort place, a
    /// running-work registration — each owned by its watcher task until the subscriber ends it (`served_call`).
    /// Lock-free (papaya): no lock-order row; each watcher removes only its own entry.
    #[cfg(all(feature = "gateway", feature = "tls"))]
    served_calls:    papaya::HashMap<(crate::node_id::NodeId, u64), Arc<served_call::ServedCall>>,
    /// Schedule runs handed to clients on `schedules/run` and not yet acknowledged (adopter-surface Y12), by run id;
    /// each removed when its run ends. Lock-free (papaya): no lock-order row.
    schedule_runs:   Arc<PendingRuns>,
    /// Calls handed to `mcp/provide` streams and not yet answered (#974), by call id; each removed by its one answer or
    /// when its call ends. Lock-free (papaya): no lock-order row.
    provided_calls:  Arc<ProvidedCalls>,
    /// The open `mcp/provide` streams by tool name (#974's review): who holds each name, for a takeover by the same
    /// principal and the caps. Lock-order row 87.
    provide_streams: Arc<ProvideStreams>,
    /// Which provided names a `tools/` write touched (#974's sixth review): one store predicate watcher for every stream.
    name_changes: Arc<NameChanges>,
}

/// Returns the process-wide Prometheus scrape handle, installing the recorder
/// the first time it is called. Safe to call from multiple agents in the same
/// process (e.g. in tests) — subsequent calls return a clone of the same handle.
#[cfg(feature = "metrics")]
fn prometheus_handle(cluster_name: Option<&str>) -> metrics_exporter_prometheus::PrometheusHandle {
    use std::sync::OnceLock;
    static HANDLE: OnceLock<metrics_exporter_prometheus::PrometheusHandle> = OnceLock::new();
    // The recorder is process-wide (installed once). When a `cluster_name` is configured it becomes
    // a `cluster` *global label* on every series, so one Prometheus can disambiguate environments
    // (WS-ops cluster-name). One-agent-per-process is the production case; if several agents share a
    // process (tests) the first one's label wins — harmless.
    HANDLE.get_or_init(|| {
        prometheus_builder(cluster_name).install_recorder().expect("Prometheus recorder install failed")
    }).clone()
}

/// The recorder's configuration: the `cluster` global label when one is named, and the latency histograms' buckets.
#[cfg(feature = "metrics")]
fn prometheus_builder(cluster_name: Option<&str>) -> metrics_exporter_prometheus::PrometheusBuilder {
    use metrics_exporter_prometheus::Matcher;
    let mut builder = metrics_exporter_prometheus::PrometheusBuilder::new();
    for name in crate::metrics_buckets::HISTOGRAM_METRICS {
        builder = builder
            .set_buckets_for_metric(Matcher::Full(name.to_string()), &crate::metrics_buckets::LATENCY_BUCKETS_MS)
            .expect("a non-empty bucket list");
    }
    if let Some(name) = cluster_name.filter(|n| !n.is_empty()) {
        builder = builder.add_global_label("cluster", name);
    }
    builder
}

/// The gateway's listener and, when configured, its TLS server config — everything that can fail
/// before a request is served, prepared **inside `start()`** so the failure is `start()`'s
/// (`gw.tls_runtime`, plan §8). Before this, the bind and the TLS setup ran in the spawned task: a
/// busy port or an unreadable certificate was logged as "HTTP server exited" while the node started
/// and reported ready without a gateway.
///
/// Prepared before `start()` replays its store or spawns a loop (#1062), so a refusal here leaves no listener, socket
/// or loop of the node's behind. The port is bound **and listening** from here — a bound socket that does not listen
/// does not hold its port on Linux against another `SO_REUSEADDR` bind — so a connection made before the gateway is
/// served queues in the backlog until it is. [`PreparedGateway::ready`] takes up the node identity certificate for a
/// gateway that reuses it, which is loaded after this; the configuration that would be missing it is refused here.
pub(super) struct PreparedGateway {
    listener: tokio::net::TcpListener,
    #[cfg(feature = "tls")]
    server_config: Option<std::sync::Arc<rustls::ServerConfig>>,
    /// The gateway serves under the node's identity certificate, not resolved yet.
    #[cfg(feature = "tls")]
    node_identity: bool,
}

impl PreparedGateway {
    /// Takes up the node identity certificate a gateway that reuses it serves under; called by `start()` once the
    /// identity is loaded, before anything is installed or spawned (#1069). Without a pending reuse, nothing to do.
    #[cfg(feature = "tls")]
    pub(super) fn ready(&mut self, tls: Option<&mycelium_core::tls::NodeTls>) -> Result<(), std::io::Error> {
        if self.node_identity {
            let tls = tls.ok_or_else(|| std::io::Error::other(
                "gateway_tls reuses the node identity cert, which is not loaded"))?;
            self.server_config = Some(tls.gateway_server_config());
            self.node_identity = false;
        }
        Ok(())
    }

    /// Without `tls` a gateway serves plaintext: nothing to take up.
    #[cfg(not(feature = "tls"))]
    pub(super) fn ready(&mut self) -> Result<(), std::io::Error> {
        Ok(())
    }
}

/// Resolve the gateway's TLS material, bind its port and listen; an error here fails `start()` before it replays its
/// store or spawns a loop (#1062).
pub(super) fn prepare_gateway(addr: SocketAddr, ctx: &Arc<TaskCtx>) -> Result<PreparedGateway, std::io::Error> {
    // The TLS material first: a certificate that cannot be read never holds the port, even briefly.
    #[cfg(feature = "tls")]
    let (server_config, node_identity) = match ctx.config.gateway_tls.clone() {
        Some(gw_tls) => match build_gateway_server_config(ctx, &gw_tls)? {
            GatewayServerConfig::Ready(c)     => (Some(c), false),
            GatewayServerConfig::NodeIdentity => (None, true),
        },
        None => (None, false),
    };
    #[cfg(not(feature = "tls"))]
    let _ = ctx;
    // SO_REUSEADDR, like the gossip listener (`tasks::new_listener`): without it, a fast
    // process restart on a fixed port can hit AddrInUse from lingering TIME_WAIT tuples
    // (server-side-closed HTTP connections linger ~60 s) and panic the whole node — seen as
    // scenario 03's restart killing node-a on a CPU-starved hosted runner (#156 gate, PR
    // #159 run). Plain `TcpListener::bind` sets no socket options; do it explicitly.
    let sock = if addr.is_ipv6() {
        tokio::net::TcpSocket::new_v6()
    } else {
        tokio::net::TcpSocket::new_v4()
    }?;
    sock.set_reuseaddr(true)?;
    sock.bind(addr).map_err(|e| std::io::Error::new(e.kind(), format!("bind {addr}: {e}")))?;
    let listener = sock.listen(1024)?;
    Ok(PreparedGateway {
        listener,
        #[cfg(feature = "tls")]
        server_config,
        #[cfg(feature = "tls")]
        node_identity,
    })
}

/// The gateway's router, assembled and not yet served: what [`build_gateway`] hands [`serve_gateway`].
pub(super) struct BuiltGateway {
    app:   Router,
    state: Arc<HttpCtx>,
}

/// Assembles the gateway's router. Called by `start()` **before the lifecycle boundary**, ahead of every
/// listener and loop, so a router that cannot be assembled — two routers registering one path and method,
/// which axum refuses with a panic — refuses the start with nothing started (#1038's review, findings 2 and
/// round 3's 1). `start()` returns that error; under `panic = "abort"` (Mycelium's own release profile) the
/// process aborts there instead, still before anything is started.
///
/// `extra_routes` holds the routers an embedder handed over before `start()` (state already
/// attached), merged into the library router so application handlers share the port: those
/// declared through [`DeclaredRoutes`], and those merged with `with_http_routes`, which are gated.
pub(super) fn build_gateway(
    ctx:          Arc<TaskCtx>,
    shutdown_rx:  watch::Receiver<bool>,
    extra_routes: Option<ExtraRoutes>,
) -> Result<BuiltGateway, std::io::Error> {
    #[cfg(feature = "metrics")]
    let prometheus = prometheus_handle(ctx.config.cluster_name.as_deref());

    #[cfg(feature = "compliance")]
    // The node's one verifier, set at `start()` (#759's review, M2: a node that is gateway and provider fetches its
    // IdP's keys once); a gateway run without `start()` (a test's) builds its own.
    let oidc = ctx.oidc_verifier.get().cloned().or_else(|| {
        ctx.config.oidc.clone().map(|c| Arc::new(super::oidc::OidcVerifier::new(c, ctx.config.egress.clone())))
    });

    let name_changes = Arc::new(NameChanges::install(&ctx.kv_state));
    let state = Arc::new(HttpCtx {
        agent_ctx:    ctx,
        gateway_caps: Arc::new(Mutex::new(HashMap::new())),
        #[cfg(feature = "consensus")]
        lock_guards:  Arc::new(Mutex::new(HashMap::new())),
        shutdown_rx:  shutdown_rx.clone(),
        #[cfg(feature = "metrics")]
        prometheus,
        #[cfg(feature = "compliance")]
        oidc,
        served_rpcs:  Mutex::new(ServedRpcs::default()),
        rpc_respond_duplicates: std::sync::atomic::AtomicU64::new(0),
        #[cfg(all(feature = "gateway", feature = "tls"))]
        serve_streams: papaya::HashMap::new(),
        #[cfg(all(feature = "gateway", feature = "tls"))]
        served_calls: papaya::HashMap::new(),
        schedule_runs: Arc::new(papaya::HashMap::new()),
        provided_calls: Arc::new(papaya::HashMap::new()),
        provide_streams: Arc::new(ProvideStreams::default()),
        name_changes,
    });

    // ── Language-bridge gateway routes (optionally auth-protected) ────────────
    // Nested under /gateway so the auth middleware applies to all of them; the node-level
    // `/mcp`, `/signals/{kind}`, `/consensus/{*slot}` get the same layer below, leaving only
    // /health, /ready, /stats, /metrics and the nonce-capability /bulk/{id} public.
    // route_layer is applied once at the end so all routes (including
    // cfg-gated llm routes) are covered by a single middleware instance.
    let gateway = Router::new()
        .route("/capability/advertise",   post(gw_cap_advertise))
        .route("/capability/{handle_id}", delete(gw_cap_drop))
        .route("/capability/{handle_id}/heartbeat", post(gw_cap_heartbeat))
        .route("/capability/resolve",     get(gw_cap_resolve))
        .route("/units/declare",          post(gw_units_declare))
        .route("/signal/emit",            post(gw_signal_emit))
        .route("/signal/sse/{kind}",      get(gw_signal_sse))
        .route("/demand",                 get(gw_demand))
        .route("/rpc/call",               post(gw_rpc_call))
        .route("/rpc/serve/{kind}",       get(gw_rpc_serve))
        .route("/rpc/respond",            post(gw_rpc_respond))
        .route("/mcp/provide",            post(gw_mcp_provide))
        .route("/mcp/provide/respond",    post(gw_mcp_provide_respond))
        .route("/schedules/run",          get(gw_schedule_run))
        .route("/schedules/ack",          post(gw_schedule_ack))
        .route("/schedules/last",         get(gw_schedule_last))
        .route("/scatter",                post(gw_scatter))
        .route("/kv",                     get(gw_kv_get).post(gw_kv_set).delete(gw_kv_delete))
        .route("/kv/keys",                get(gw_kv_keys))
        .route("/kv/quorum",              post(gw_kv_quorum))
        .route("/mailbox/deliver",        post(gw_mailbox_deliver))
        .route("/mailbox/{kind}",         get(gw_mailbox_subscribe))
        // ── Overlay: ordered log ──────────────────────────────────────────
        .route("/overlay/log/append",             post(gw_overlay_log_append))
        .route("/overlay/log/scan",               get(gw_overlay_log_scan))
        .route("/overlay/log/compact",            post(gw_overlay_log_compact))
        .route("/overlay/log/subscribe",          get(gw_overlay_log_subscribe))
        // ── Overlay: reliable delivery ────────────────────────────────────
        .route("/overlay/emit_reliable",          post(gw_overlay_emit_reliable))
        // ── Cluster sharding ──────────────────────────────────────────────
        .route("/shard/{ns}/{name}",               get(gw_shard_owner))
        .route("/shard/emit",                     post(gw_shard_emit))
        // ── WS-C governance: management = intent + local reconcile ─────────
        .route("/govern",                         get(gw_govern_snapshot))
        .route("/govern/tuning",                  post(gw_govern_tuning))
        .route("/govern/timing",                  post(gw_govern_timing))
        .route("/govern/membership",              post(gw_govern_membership))
        .route("/govern/topology-override",       post(gw_govern_topology_override))
        .route("/mesh/group",                     get(gw_group_members)
                                                  .post(gw_group_join)
                                                  .delete(gw_group_leave))
        .route("/govern/profile",                 post(gw_govern_profile))
        .route("/govern/group",                   post(gw_govern_group_join).delete(gw_govern_group_leave))
        .route("/govern/electorate",              post(gw_govern_electorate_declare))
        // ── Legible Emergence Phase 2: the relational fleet snapshot (localize) ─
        .route("/fleet",                          get(gw_fleet_snapshot))
        // ── Legible Emergence Phase 3: the causal event ring (explain) ─────────
        .route("/explain",                        get(gw_explain))
        // ── Legible Emergence Phase 4: the fleet narrative (why / diagnose) ────
        .route("/diagnose",                       get(gw_diagnose))
        .route("/guarantees",                     get(gw_guarantees));
    // ── Grants: approval that is default-deny (adopter-surface X3); the node signs, the preflight decides ──
    #[cfg(feature = "tls")]
    let gateway = gateway
        .route("/grants/pending",           get(grants::gw_grants_pending))
        .route("/grants/stream",            get(grants::gw_grants_stream))
        .route("/grants/request",           post(grants::gw_grant_request))
        .route("/grants/request/{request}", get(grants::gw_grant_request_status))
        .route("/grants/issued/{request}",  get(grants::gw_grants_issued))
        // A decision is a few hundred bytes; axum's `Json` default is 2 MiB (#1078's review, M1).
        .route("/grants/{agent}/{request}", post(grants::gw_grant_decide).layer(axum::extract::DefaultBodyLimit::max(grants::GRANT_DECISION_BODY_LIMIT)))
        .route("/grants/{agent}/{request}/revoke", post(grants::gw_grant_revoke).layer(axum::extract::DefaultBodyLimit::max(grants::GRANT_DECISION_BODY_LIMIT)));

    // ── Consensus + the consistency/lock/election overlays built on it ────────
    // (v2 M2 feature gate). The ordered-log and reliable-delivery overlays above
    // are KV/anti-entropy based, not consensus, so they stay unconditional.
    #[cfg(feature = "consensus")]
    let gateway = gateway
        .route("/overlay/consistent/set",         post(gw_overlay_consistent_set))
        .route("/overlay/consistent/get",         get(gw_overlay_consistent_get))
        .route("/overlay/lock/acquire",           post(gw_overlay_lock_acquire))
        .route("/overlay/lock/{guard_id}",         delete(gw_overlay_lock_release))
        .route("/overlay/elect",                  post(gw_overlay_elect))
        .route("/overlay/elect/{group}",          delete(gw_overlay_elect_release))
        // log/group/subscribe uses the distributed-lock claim (consensus overlay)
        .route("/overlay/log/group/subscribe",    get(gw_overlay_log_group_subscribe))
        .route("/consensus/cross_group_propose",  post(gw_cross_group_propose));

    #[cfg(feature = "llm")]
    let gateway = gateway
        .route("/prompts",             get(gw_prompts_list))
        .route("/prompts/{ns}/{name}", get(gw_prompt_get).put(gw_prompt_put).delete(gw_prompt_delete))
        .route("/llm/call",            post(gw_llm_call))
        .route("/llm/stream",          post(gw_llm_stream));

    // ── Federation, the consumer side (item 2 row 11) ─────────────────────────
    // The provider side is merged at the root (`/federation/catalog`, credential-authenticated);
    // these are the local client's verbs, and they sit inside `/gateway` precisely so they get the
    // bearer-then-scope layer every other local verb gets. `federation:read` / `federation:invoke`.
    #[cfg(feature = "tls")]
    let gateway = gateway
        .route("/federation/domain",           get(gw_federation_domain))
        .route("/federation/partners",         get(gw_federation_partners))
        .route("/federation/catalog/{domain}", get(gw_federation_catalog))
        .route("/federation/connect",          post(gw_federation_connect))
        .route("/federation/call",             post(gw_federation_call));

    // WS2 audit trail query + verification (compliance feature).
    #[cfg(feature = "compliance")]
    let gateway = gateway.route("/audit", get(gw_audit)).route("/audit/evidence", get(gw_audit_evidence)).route("/audit/note", post(gw_audit_note))
        .route("/audit/branch", post(gw_audit_branch));

    // Adopter-surface Y4: a record a span names, read by its hash on the node that wrote it, and verified here.
    #[cfg(feature = "compliance")]
    let gateway = gateway
        .route("/records/decision/{sha256}", get(gw_record_decision))
        .route("/records/evidence/{sha256}", get(gw_record_evidence));

    // WS-D / D2: revocation transparency — Merkle heads + client-checkable inclusion proofs.
    #[cfg(feature = "compliance")]
    let gateway = gateway.route("/transparency", get(gw_transparency));

    // SOC 2 WS-B: operator-facing key revocation (compromise remediation). The crypto +
    // cluster-wide exclusion already exist; this is the missing trigger surface.
    #[cfg(feature = "compliance")]
    let gateway = gateway.route("/identity/revoke", get(gw_identity_own_keys).post(gw_identity_revoke));
    #[cfg(feature = "tls")]
    let gateway = gateway.route("/identity/revoked", get(gw_identity_revoked)).route("/identity/carry", post(gw_identity_carry)).route("/authority/carry", post(gw_authority_carry));
    // Identity-and-lifecycle I1: publish a service's client certificate (its principal's newest key).
    #[cfg(feature = "compliance")]
    let gateway = gateway.route("/identity/client-cert", post(gw_identity_client_cert));

    // Apply auth middleware to all gateway routes in one shot.
    let gateway = gateway
        .route_layer(middleware::from_fn_with_state(Arc::clone(&state), gateway_auth));

    // ── Main router ───────────────────────────────────────────────────────────
    // The library's root routes, each registered with its policy (SR1): the M16 edge criterion's
    // public probes and the capability URL `/bulk/{corr_id}`, and the node-level `/signals/{kind}`,
    // `/mcp` and `/consensus/{*slot}` behind the same bearer-then-scope boundary as `/gateway/*`
    // (found by external review 2026-09-05: with a token set, `POST /mcp` `tools/call` still invoked
    // any tool in the cluster with this node's identity). `/gateway/*` keeps its own layer above.
    let (app, table) = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| assemble_router(&state, gateway, extra_routes)))
        .map_err(|panic| {
            let why = panic.downcast_ref::<String>().map(String::as_str)
                .or_else(|| panic.downcast_ref::<&str>().copied())
                .unwrap_or("the routers could not be merged");
            std::io::Error::other(format!("the gateway's routes conflict: {why}"))
        })?;

    // Y3 (D28): cross-origin reads, only when the operator names the origins. Outermost, so a
    // browser's preflight (sent with no credential) is answered before `gateway_auth`; the read itself
    // still passes `gateway_auth`. With the list empty the layer is not installed at all.
    let app = if state.agent_ctx.config.gateway_cors_origins.is_empty() {
        app
    } else {
        let origins: Arc<[String]> = state.agent_ctx.config.gateway_cors_origins.clone().into();
        info!(origins = ?origins, read_paths = ?CORS_READ_PATHS,
              "gateway: cross-origin reads answered for these origins on these paths only");
        app.layer(middleware::from_fn_with_state(origins, cors::cors_reads))
    };

    // The public surface, read from the table the gate decides on (SR1); the test
    // `every_registered_route_is_in_the_public_set_or_closed` holds the router to it.
    let public: Vec<(&str, &str)> = table.iter()
        .filter_map(|r| match r.policy { RoutePolicy::Public { reason } => Some((r.path.as_str(), reason)), _ => None })
        .collect();
    let admitted: Vec<(&str, Admission)> = table.iter()
        .filter_map(|r| match r.policy { RoutePolicy::Admitted(a) => Some((r.path.as_str(), a)), _ => None })
        .collect();
    info!(public = ?public, admitted = ?admitted,
          "gateway: the routes answered without a bearer, from the declared route table; every other route needs one");
    Ok(BuiltGateway { app, state })
}

/// Serves an assembled router on the listener `prepare_gateway` bound; the future returns when the agent
/// shuts down (shutdown_rx fires).
pub(super) fn serve_gateway(
    prepared:    PreparedGateway,
    built:       BuiltGateway,
    shutdown_rx: watch::Receiver<bool>,
) -> impl std::future::Future<Output = Result<(), std::io::Error>> + Send + 'static {
    let BuiltGateway { app, state } = built;
    let listener = prepared.listener;
    // One accept loop for both listeners (external review 2026-10-31, row R5): a connection cap, the TLS
    // handshake and the request preface each under `handshake_timeout_ms`, hyper's header-read bound live.
    // Native gateway TLS (SOC 2 WS-A) when `gateway_tls` is set; its material was resolved in
    // `prepare_gateway`, inside `start()`.
    let bounds = listener::Bounds {
        max_connections: state.agent_ctx.config.gateway_max_connections,
        preface:         Duration::from_millis(state.agent_ctx.config.handshake_timeout_ms),
    };
    #[cfg(feature = "tls")]
    let tls = prepared.server_config;
    // A reuse of the node identity `start()` did not resolve (`PreparedGateway::ready`) is refused, never served as
    // plain HTTP.
    #[cfg(feature = "tls")]
    let unresolved = prepared.node_identity;
    #[cfg(not(feature = "tls"))]
    let unresolved = false;
    #[cfg(feature = "tls")]
    let scheme = if tls.is_some() { "HTTPS gateway listening (native TLS)" } else { "HTTP server listening" };
    #[cfg(not(feature = "tls"))]
    let scheme = "HTTP server listening";
    info!(addr = %listener.local_addr().unwrap(), max_connections = bounds.max_connections,
          handshake_timeout = ?bounds.preface, "{scheme}");
    let transport_bounds = Arc::clone(&state.agent_ctx.transport_bounds);
    async move {
        if unresolved {
            return Err(std::io::Error::other("gateway_tls reuses the node identity cert, which was never resolved"));
        }
        listener::serve(
            listener,
            app,
            #[cfg(feature = "tls")] tls,
            bounds,
            transport_bounds,
            shutdown_rx,
        ).await
    }
}

/// The library's routes, the `/gateway` nest and every router handed over, merged, with the route table the
/// start log reads. axum panics on two routers that register one path and method; the caller turns that into
/// `start()`'s error where panics unwind (under `panic = "abort"` the process aborts, before anything is started).
fn assemble_router(state: &Arc<HttpCtx>, gateway: Router<Arc<HttpCtx>>, extra_routes: Option<ExtraRoutes>) -> (Router, Vec<DeclaredRoute>) {
    let library = library_routes();
    let mut table: Vec<DeclaredRoute> = library.table().to_vec();
    let app = library
        .into_gated(state)
        .nest("/gateway", gateway)
        .with_state(Arc::clone(state));

    // Routes an embedder or companion hands the gateway (SR1). A declared router is gated by its own
    // table; a router merged with `with_http_routes` is declared nothing, so every route it brings goes
    // through `gateway_auth` — bearer, then the scope `required_scope` names (deny-by-default `admin`).
    // Until SR1 the merged routers were gated by a prefix test on the raw path, and a route outside
    // `/gateway/`, `/a2a` and `/federation/` answered without a bearer by construction.
    let app = match extra_routes {
        None => app,
        Some(extra) => {
            let mut app = app;
            for declared in extra.declared {
                table.extend(declared.table().iter().cloned());
                app = app.merge(declared.into_gated(state));
            }
            match extra.undeclared {
                // `.layer`, not `route_layer` (#1038's review, finding 1): a fallback on a merged router answers
                // every path no route matched, and `route_layer` does not reach it. Under `.layer` the fallback,
                // which has no `MatchedPath`, goes through `gateway_auth` like any other undeclared request. The
                // library's router is merged *into* the layered one: where both carry axum's default fallback,
                // `merge` keeps the argument's, so an unknown path stays the library's ungated 404; a custom
                // fallback on the merged router is kept, and is gated.
                Some(undeclared) => {
                    let gate = RouteGate { http: Arc::clone(state), table: Arc::new(HashMap::new()) };
                    undeclared.layer(middleware::from_fn_with_state(gate, route_policy_gate)).merge(app)
                }
                None => app,
            }
        }
    };

    (app, table)
}

// ── Declared routes (SR1, `docs/plans/external-security-review-2026-12-17.md`) ─────────────────

/// How a declared route is reached. A route answers without a bearer only when its policy says so;
/// one handed to the gateway with no policy — a router merged with `with_http_routes` — is gated.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum RoutePolicy {
    /// Answered without a credential. `reason` says why the route is exposed, and is logged at start
    /// with the rest of the public set.
    Public { reason: &'static str },
    /// Behind the gateway's credential layer, `gateway_auth`: a bearer, and under the `compliance`
    /// feature the scope named here (refused `403`, naming it). A gateway with no credential model
    /// admits every request, as it does on `/gateway/*`.
    Gated { scope: &'static str },
    /// Public at the bearer layer; the library evaluator named here decides admission.
    Admitted(Admission),
}

/// The library evaluators a route may be admitted by. Only the library declares a route admitted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Admission {
    /// `POST /a2a`: a presented bearer or federation credential is resolved (an unrecognised one is
    /// `401`), none is `anonymous`, and the action evaluator decides (`a2a.admission`).
    A2a,
    /// `/federation/*`: a federation credential is required. Only in a `tls` build, the only one that mounts
    /// a federation route or can check its credential.
    #[cfg(feature = "tls")]
    Federation,
}

/// One row of a gateway's route table: an axum path pattern and its policy. The table holds every
/// route registered through [`DeclaredRoutes`], whatever its methods: a policy covers the path.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct DeclaredRoute {
    pub path:   String,
    pub policy: RoutePolicy,
}

/// Routes handed to the gateway **with their policy** (SR1): [`public`](Self::public) or
/// [`gated`](Self::gated). The third policy, admitted by a library evaluator, is the library's own: its
/// A2A and federation routers are declared through their route tables. It yields an axum router and the
/// route table the gateway's default-closed layer decides on: a request answers without a bearer only when the route it matched (`MatchedPath`, the router's
/// own resolution, never the raw path) is declared public here. There is no way to register a route
/// without a policy. Hand it over with `GossipAgent::with_declared_routes` before `start()`.
///
/// ```no_run
/// # #[cfg(feature = "gateway")]
/// # async fn example(agent: mycelium::GossipAgent) {
/// use axum::routing::get;
/// let routes = mycelium::DeclaredRoutes::new()
///     .public("/app/status", "a status page for the operator's load balancer", get(|| async { "ok" }))
///     .gated("/app/report", "report:read", get(|| async { "report" }));
/// agent.with_declared_routes(routes);
/// # }
/// ```
///
/// A path is declared once, with all its methods in one `MethodRouter`. A public path is whole: a
/// wildcard (`{*rest}`) is refused, and so is a parameter in its first segment (it would match a gated
/// family) or anywhere under `/.well-known/`, so `/.well-known` is never a public prefix and each path
/// under it is declared one by one; so is a public path under `/gateway/` or `/federation/`, which are
/// gated families. Each refusal is a panic here, in the builder. A conflict between two routers — one
/// path and method registered by both — refuses the start before anything is started: `start()`
/// returns an error; under `panic = "abort"` (Mycelium's own release profile) the process aborts at start instead.
#[derive(Clone)]
pub struct DeclaredRoutes<S = ()> {
    router:     Router<S>,
    table:      Vec<DeclaredRoute>,
    has_routes: bool,
}

impl<S: Clone + Send + Sync + 'static> Default for DeclaredRoutes<S> {
    fn default() -> Self { Self::new() }
}

impl<S: Clone + Send + Sync + 'static> DeclaredRoutes<S> {
    pub fn new() -> Self {
        Self { router: Router::new(), table: Vec::new(), has_routes: false }
    }

    /// A route answered without a credential, and why.
    pub fn public(self, path: &str, reason: &'static str, handler: axum::routing::MethodRouter<S>) -> Self {
        self.declare(path, RoutePolicy::Public { reason }, handler)
    }

    /// A route behind the gateway's credential layer, requiring `scope` under `compliance`.
    pub fn gated(self, path: &str, scope: &'static str, handler: axum::routing::MethodRouter<S>) -> Self {
        self.declare(path, RoutePolicy::Gated { scope }, handler)
    }

    /// The route table: every path registered here and its policy.
    pub fn table(&self) -> &[DeclaredRoute] {
        &self.table
    }

    /// Attach the handlers' state, as `Router::with_state` does; the table is unchanged.
    pub fn with_state<S2>(self, state: S) -> DeclaredRoutes<S2> {
        DeclaredRoutes { router: self.router.with_state(state), table: self.table, has_routes: self.has_routes }
    }

    fn declare(mut self, path: &str, policy: RoutePolicy, handler: axum::routing::MethodRouter<S>) -> Self {
        check_declaration(&self.table, path, policy);
        self.router = self.router.route(path, handler);
        self.table.push(DeclaredRoute { path: path.to_owned(), policy });
        self.has_routes = true;
        self
    }

    /// A router the library built elsewhere (A2A, the federation edge), with the policies of the paths it
    /// mounts. A path the router mounts and `entries` does not name has no policy, so it is gated. The
    /// router has no fallback (the library's do not), so `route_layer` reaches every request it serves.
    #[cfg_attr(not(any(feature = "a2a", feature = "tls")), allow(dead_code))]
    pub(crate) fn declare_paths(router: Router<S>, entries: &[(&str, RoutePolicy)]) -> Self {
        let mut table = Vec::with_capacity(entries.len());
        for (path, policy) in entries {
            check_declaration(&table, path, *policy);
            table.push(DeclaredRoute { path: (*path).to_owned(), policy: *policy });
        }
        Self { router, table, has_routes: true }
    }

    /// The router with the default-closed layer applied over this table.
    fn into_gated(self, http: &Arc<HttpCtx>) -> Router<S> {
        if !self.has_routes {
            return self.router;
        }
        let table = self.table.into_iter().map(|r| (r.path, r.policy)).collect();
        let gate = RouteGate { http: Arc::clone(http), table: Arc::new(table) };
        self.router.route_layer(middleware::from_fn_with_state(gate, route_policy_gate))
    }
}

/// The refusals at registration: a path declared twice, a public wildcard, a public path in a gated
/// family, a public route with no reason, a gated one with no scope.
fn check_declaration(table: &[DeclaredRoute], path: &str, policy: RoutePolicy) {
    assert!(path.starts_with('/'), "declared route `{path}`: a path starts with `/`");
    assert!(!table.iter().any(|r| r.path == path),
        "declared route `{path}` is declared twice: declare a path once, with all its methods in one MethodRouter");
    match policy {
        RoutePolicy::Public { reason } => {
            assert!(!reason.trim().is_empty(), "public route `{path}`: say why it is public");
            assert!(!path.contains("{*"),
                "public route `{path}`: a public path is declared whole, never as a wildcard — declare each path under it");
            // #1038's review, finding 3: a parameter in the first segment matches every family (`/{seg}/probe`
            // serves `/gateway/probe`), and one under `/.well-known/` makes it a public prefix one segment deep.
            let first = path[1..].split('/').next().unwrap_or("");
            assert!(!first.contains('{'),
                "public route `{path}`: a public path's first segment is literal, so it cannot match a gated family");
            assert!(!(path.starts_with("/.well-known/") && path.contains('{')),
                "public route `{path}`: a path under `/.well-known/` is declared whole, with no parameter");
            for family in ["/gateway", "/federation"] {
                assert!(path != family && !path.starts_with(&format!("{family}/")),
                    "public route `{path}`: `{family}/` is a gated family; declare the route gated or mount it elsewhere");
            }
        }
        RoutePolicy::Gated { scope } => assert!(!scope.trim().is_empty(), "gated route `{path}`: name its scope"),
        RoutePolicy::Admitted(_) => {}
    }
}

/// What every router the gateway merges is handed to: one per [`DeclaredRoutes`], one for the
/// routers merged with `with_http_routes`.
#[derive(Clone, Default)]
pub(crate) struct ExtraRoutes {
    pub(crate) declared:   Vec<DeclaredRoutes>,
    pub(crate) undeclared: Option<Router>,
}

#[derive(Clone)]
struct RouteGate {
    http:  Arc<HttpCtx>,
    table: Arc<HashMap<String, RoutePolicy>>,
}

/// **The default-closed layer** (SR1). Decides on `MatchedPath` — the pattern the router resolved the
/// request to, which is what the handler serves — and never on the request's raw path. A request
/// passes without a bearer only when that pattern is declared public in this router's table; `/a2a`
/// and `/federation/*` go to their own evaluators; everything else, declared gated or declared
/// nothing, goes through `gateway_auth`. Each router carries its own table, so a route another router
/// mounts on a declared path, under another method, is not covered by that declaration.
async fn route_policy_gate(State(gate): State<RouteGate>, request: Request, next: Next) -> Response {
    let policy = request.extensions().get::<axum::extract::MatchedPath>()
        .and_then(|m| gate.table.get(m.as_str()).copied());
    match policy {
        Some(RoutePolicy::Public { .. }) => next.run(request).await,
        Some(RoutePolicy::Admitted(Admission::A2a)) => a2a_optional_auth(gate.http, request, next).await,
        #[cfg(feature = "tls")]
        Some(RoutePolicy::Admitted(Admission::Federation)) => federation_path_auth(gate.http, request, next).await,
        Some(RoutePolicy::Gated { scope }) => {
            #[cfg(feature = "compliance")]
            let request = {
                let mut request = request;
                request.extensions_mut().insert(DeclaredScope(scope));
                request
            };
            #[cfg(not(feature = "compliance"))]
            let _ = scope;
            gateway_auth(State(gate.http), request, next).await
        }
        None => gateway_auth(State(gate.http), request, next).await,
    }
}

/// The library's own root routes and their policies — **the public surface the library mounts**, as
/// `docs/operations/rbac.md` states it. Public by the M16 edge criterion (what a probe, load balancer
/// or scraper needs with no credential), `/bulk/{corr_id}` as a capability URL; the node-level three
/// behind the same boundary as `/gateway/*`.
fn library_routes() -> DeclaredRoutes<Arc<HttpCtx>> {
    let routes = DeclaredRoutes::new()
        .public("/health",  "a liveness probe (the M16 edge criterion)", get(health_handler))
        .public("/ready",   "a readiness probe (the M16 edge criterion)", get(ready_handler))
        .public("/stats",   "the node's runtime counters for a scraper (the M16 edge criterion)", get(stats_handler))
        .public("/metrics", "the Prometheus scrape (the M16 edge criterion)", get(metrics_handler))
        // The 64-bit random per-call nonce (`bulk.rs`, dropped when the call completes) is the credential.
        // The serving PEER fetches it node-to-node with no shared bearer, so it cannot sit behind the token.
        .public("/bulk/{corr_id}", "a capability URL: the random per-call nonce is the credential, and the serving peer fetches it with no shared bearer", get(bulk_staging_handler))
        .gated("/signals/{kind}", "mesh:read",  get(signal_sse_handler))
        .gated("/mcp",            "mcp:invoke", post(mcp_handler));
    #[cfg(feature = "consensus")]
    let routes = routes.gated("/consensus/{*slot}", "consensus:read", get(consensus_slot_handler));
    routes
}

/// The A2A router's paths and their policies (`a2a::a2a_router_full`). The descriptor paths are public one
/// by one; `/a2a` is admitted by the A2A evaluator.
#[cfg(feature = "a2a")]
pub(crate) const A2A_ROUTES: &[(&str, RoutePolicy)] = &[
    ("/.well-known/agent-card.json", RoutePolicy::Public { reason: "the A2A agent card: a peer reads it with no Mycelium credential" }),
    ("/.well-known/agent.json",      RoutePolicy::Public { reason: "the pre-0.3 agent card path (`deprecations.md` §46)" }),
    ("/a2a",                         RoutePolicy::Admitted(Admission::A2a)),
];

/// The federation edge's provider routes (`federation_http::federation_router`): a federation credential.
#[cfg(feature = "tls")]
pub(crate) const FEDERATION_ROUTES: &[(&str, RoutePolicy)] = &[
    (crate::federation::edge::CATALOG_PATH, RoutePolicy::Admitted(Admission::Federation)),
];

/// Every path the library answers without a bearer — derived from the route tables, never listed beside
/// them: the library's public routes and, with `a2a`, the A2A descriptor and `/a2a`.
#[cfg(test)]
pub(crate) fn public_paths() -> Vec<String> {
    let library = library_routes();
    let rows = library.table().iter().map(|r| (r.path.clone(), r.policy));
    #[cfg(feature = "a2a")]
    let rows = rows.chain(A2A_ROUTES.iter().map(|(p, policy)| ((*p).to_owned(), *policy)));
    rows.filter(|(_, policy)| matches!(policy, RoutePolicy::Public { .. } | RoutePolicy::Admitted(Admission::A2a)))
        .map(|(p, _)| p)
        .collect()
}

/// What [`build_gateway_server_config`] resolved: an operator's certificate, read now, or the node's identity
/// certificate, taken up once `start()` has loaded it ([`PreparedGateway::ready`]).
#[cfg(feature = "tls")]
enum GatewayServerConfig {
    Ready(std::sync::Arc<rustls::ServerConfig>),
    NodeIdentity,
}

/// Resolve the gateway's rustls `ServerConfig` from `GatewayTlsConfig`: an operator-supplied
/// cert/key PEM pair, or (both `None`) the node identity cert built with no client-cert demand.
#[cfg(feature = "tls")]
fn build_gateway_server_config(
    ctx:    &Arc<TaskCtx>,
    gw_tls: &crate::config::GatewayTlsConfig,
) -> Result<GatewayServerConfig, std::io::Error> {
    match (&gw_tls.cert_pem_path, &gw_tls.key_pem_path) {
        (Some(cert_path), Some(key_path)) => {
            let cert_pem = std::fs::read_to_string(cert_path)?;
            let key_pem  = std::fs::read_to_string(key_path)?;
            mycelium_core::tls::gateway_server_config_from_pem(&cert_pem, &key_pem)
                .map(|c| GatewayServerConfig::Ready(std::sync::Arc::new(c)))
                .map_err(|e| std::io::Error::other(e.to_string()))
        }
        (None, None) => {
            // Reuse the node identity cert (requires GossipConfig::tls); `start()` loads that identity later, so the
            // configuration is what is checked here.
            if ctx.config.tls.is_none() {
                return Err(std::io::Error::other(
                    "gateway_tls reuses the node identity cert but GossipConfig::tls is not set; \
                     either set tls, or provide cert_pem_path + key_pem_path"));
            }
            Ok(GatewayServerConfig::NodeIdentity)
        }
        _ => Err(std::io::Error::other(
            "gateway_tls: cert_pem_path and key_pem_path must both be set or both unset")),
    }
}

#[cfg(test)]
#[path = "http_tests.rs"]
mod tests;

/// External review 2026-10-31, row R5: the gateway's accept bounds on both listeners.
#[cfg(test)]
mod listener_tests;

/// Post-360 hardening row E: the gateway remainder, one test per promise.
#[cfg(test)]
mod remainder_tests;

/// The end of the lease that was decided, for a leader and for a log group's consumer (#1201).
#[cfg(all(test, feature = "consensus"))]
mod lease_end_tests;

/// Adopter-surface Y12: a client's schedule run stream — runs received, acknowledged or not, a missed run decided
/// while no client held, one key per slot under a partition.
#[cfg(test)]
mod schedule_run_tests;

/// Item 7 gates (`docs/plans/v3-contracts-axis.md` §6.4, D27): the four negative cases the
/// gateway must refuse, the `authorized_callers` gate, and the `/a2a` principal.
#[cfg(test)]
mod gateway_caller_tests;
#[cfg(all(test, feature = "a2a"))]
mod refused_call_tests;

/// #802: a provider whose caller-context marker the gateway does not yet hold is not yet one it sends to.
#[cfg(test)]
mod marker_race_tests;

/// The AE evaluator seam at the live gateway (`docs/design/action-envelope-ae0.md`): the unit
/// fixtures prove the decision rules; these prove the **wiring** — that a refusal stops the
/// dispatch and a permit does not.
#[cfg(all(test, feature = "tls", feature = "compliance"))]
mod ae_seam_tests;
/// #974: an SDK application provides an MCP tool through its stream — listed, called, withdrawn, guarded.
#[cfg(test)]
mod mcp_provide_tests;
/// Adopter-surface X4 at the live doors: the causal fields in the payload, refused when malformed, never read from
/// a header.
#[cfg(all(test, feature = "tls"))]
mod causal_tests;
/// X4's door registry rows: a member's direct call, the raw door, `/a2a`, the LLM door.
#[cfg(all(test, feature = "tls"))]
mod causal_door_tests;
/// Adopter-surface X3 at the live doors: silence refuses, an issued grant binds the call, issuing is policy.
#[cfg(all(test, feature = "tls", feature = "compliance"))]
mod grant_tests;
/// Adopter-surface Y3 (D28): cross-origin reads, only where an origin is named and only on the read routes.
#[cfg(test)]
mod cors_tests;
/// #1149: gateway KV writes timed across a peer's restart.
#[cfg(test)]
mod kv_write_stall_tests;
#[cfg(test)]
mod local_wait_tests;
/// The kv:read decision (2026-11-12): every raw KV read door refuses an owned key and hides the hidden names.
#[cfg(test)]
mod kv_read_tests;
/// CR1's follow-up (2026-11-12): the log read doors refuse a component-owned stream, as append and compact do.
#[cfg(test)]
mod log_read_tests;
/// The slot decision (2026-11-12): the routes that take a slot name refuse a component-owned slot, both directions.
#[cfg(all(test, feature = "consensus"))]
mod slot_guard_tests;
/// The substrate's own signal kinds (2026-11-13): refused at every door that takes a kind, for every token.
#[cfg(test)]
mod substrate_kind_tests;
/// Adopter-surface Y4's last promise: a record a span names, read by its hash on the node, and verified there.
#[cfg(all(test, feature = "compliance"))]
mod record_read_tests;
/// SR2: URL normalisation and authorisation agree — a property over the assembled router, in process.
#[cfg(test)]
mod route_normalisation_tests;

/// A handle's id, for a test of how it is drawn.
#[cfg(all(test, feature = "tls"))]
pub(crate) fn new_handle_id_for_test() -> String {
    caps::new_handle_id()
}
