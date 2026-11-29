//! HTTP gateway endpoints (feature `gateway`) — `/gateway/reason/*`.
//!
//! Registered onto the Mycelium embedded gateway via
//! [`GossipAgent::with_http_routes`](mycelium::GossipAgent::with_http_routes) (routers
//! merge; every merged `/gateway/…` path sits behind the gateway auth boundary — bearer,
//! then scope — since 2026-09-04; before that the claim was made but the layer was not
//! applied to merged routers). This is the boundary the Python LangGraph checkpointer
//! speaks: blob PUT/GET carry **raw bytes** (checkpoint payloads — no base64 inflation),
//! the trace endpoint returns JSON events + narrative.
//!
//! ## The OpenAI-compatible façade — `/gateway/reason/v1/*`
//!
//! `POST /gateway/reason/v1/chat/completions` and `GET /gateway/reason/v1/models` speak
//! the OpenAI chat wire shape, so **any OpenAI-compatible client becomes a mesh client by
//! changing its base URL** to `http://node:port/gateway/reason/v1` (and, when the gateway
//! is token-protected, using the gateway bearer as its API key). The `model` field is the
//! `llm/{model}` capability; the call is routed exactly as `/gateway/reason/route` routes
//! it — same [`InferenceRouter`], same reservations, same failover. This is the drop-in
//! adoption path NVIDIA's PAIR proxy demonstrates for one machine's engines, applied to a
//! fleet: nothing central answers, the node you point at routes.
//!
//! Mapping, stated honestly (the served side is a *prompt skill*, not a raw chat model):
//! the last `user` message is the skill's `input`; `system` messages are joined into
//! context `system`; earlier non-system turns are rendered `role: content` per line into
//! context `history` — a template that wants them says `{{system}}` / `{{history}}`,
//! the default `{{input}}` template ignores them. `max_tokens` / `temperature` are
//! template-bound on the serving node and the request's values are not applied.
//! `stream: true` is honoured as a one-chunk SSE stream (the mesh RPC is not streamed),
//! so streaming clients work unchanged. `usage.total_tokens` is what the backend
//! reported; the prompt/completion split is **not known and not reported** — the
//! `prompt_tokens` / `completion_tokens` keys are omitted rather than filled with a false
//! `0` (0.6.2; a client that summed the split got `0 ≠ total` before), and
//! `mycelium.usage.split_known: false` says so explicitly. An optional top-level `run_id`
//! records the route to that run's trace, as on `/route`.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use axum::extract::{DefaultBodyLimit, Path, State};
use axum::{Extension, Json};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, put};
use serde::Deserialize;
use serde_json::json;

use mycelium::{CapFilter, GossipAgent, ResolvedPrincipal};

use crate::classify::{DATA_CLASS_HEADER, DataClassPolicy};
use crate::blob::{BlobId, BlobMiss, FsBlobStore, MAX_BLOB_BYTES, MeshBlobStore};
use crate::route::{InferenceRouter, ModelQuery, RouteError, Routed, RouterConfig};
use crate::trace::{TraceRecorder, narrate, replay, validate_run_id};

/// Shared route state: the agent (trace replay), the local-first/mesh-fallback store, and
/// **one** router — shared so its in-flight reservations span every concurrent gateway
/// request (a router per request would see an empty reservation map every time).
#[derive(Clone)]
struct ReasonState {
    agent: Arc<GossipAgent>,
    blobs: MeshBlobStore,
    router: Arc<InferenceRouter>,
}

/// An axum `Router` with the reason gateway endpoints, ready for
/// `GossipAgent::with_http_routes`. Mesh blob fetches (a GET whose id is not local)
/// use a 10 s per-provider timeout; routing uses [`RouterConfig::default`] — see
/// [`reason_router_with`] to tune it.
pub fn reason_router(agent: Arc<GossipAgent>, store: Arc<FsBlobStore>) -> axum::Router {
    reason_router_with(agent, store, RouterConfig::default())
}

/// [`reason_router`] with an explicit routing policy for `/route` and the `/v1` façade.
pub fn reason_router_with(
    agent: Arc<GossipAgent>,
    store: Arc<FsBlobStore>,
    router_cfg: RouterConfig,
) -> axum::Router {
    let router = InferenceRouter::new(Arc::clone(&agent), router_cfg);
    routes(agent, store, router)
}

/// [`reason_router_with`] whose two routing doors **classify** each request by `classes`
/// (post-360 row R): the caller's principal floor, a declared [`DATA_CLASS_HEADER`] that may raise
/// it, or the policy's default for an unclassified request. The class travels to the gateway's
/// preflight beside each candidate's declared locality, so an attached evaluator can say where each
/// class may go — and the router dispatches to the first candidate it permits.
pub fn reason_router_classified(
    agent: Arc<GossipAgent>,
    store: Arc<FsBlobStore>,
    router_cfg: RouterConfig,
    classes: DataClassPolicy,
) -> axum::Router {
    let router = InferenceRouter::new(Arc::clone(&agent), router_cfg).with_data_classes(classes);
    routes(agent, store, router)
}

fn routes(agent: Arc<GossipAgent>, store: Arc<FsBlobStore>, router: InferenceRouter) -> axum::Router {
    let state = ReasonState {
        blobs: MeshBlobStore::new(Arc::clone(&agent), store, Duration::from_secs(10)),
        router: Arc::new(router),
        agent,
    };
    axum::Router::new()
        .route(
            "/gateway/reason/blob",
            // Axum's default body cap (2 MiB) is under the blob ceiling; lift it to the
            // ceiling + 1 KiB slack so *our* 413 fires with the JSON error body.
            put(gw_blob_put).layer(DefaultBodyLimit::max(MAX_BLOB_BYTES + 1024)),
        )
        .route("/gateway/reason/blob/{id}", get(gw_blob_get))
        .route("/gateway/reason/trace/{run_id}", get(gw_trace_get))
        .route("/gateway/reason/route", post(gw_route))
        .route("/gateway/reason/v1/chat/completions", post(gw_openai_chat))
        .route("/gateway/reason/v1/models", get(gw_openai_models))
        .with_state(state)
}

/// Body of `POST /gateway/reason/route`. Gateway v1 is intentionally
/// constraint-free — `ModelQuery::constraints` (typed metadata filtering over the
/// `llm-meta/{model}` ad) is a Rust-API-only feature; the JSON boundary carries just
/// model + input + context.
#[derive(Deserialize)]
struct RouteBody {
    model: String,
    input: String,
    #[serde(default)]
    context: HashMap<String, String>,
    /// When set, the route decision + each `llm_call` attempt are recorded to the run's
    /// trace (log stream `reason/{run_id}/{node}`), fetchable via `GET
    /// /gateway/reason/trace/{run_id}` — so a Python driver can produce a replayable,
    /// causal trace of routed inference (rung 5). Omitted → no trace (back-compat).
    #[serde(default)]
    run_id: Option<String>,
}

/// The class a request declared in [`DATA_CLASS_HEADER`], or the header's own problem (row R).
fn declared_class(headers: &HeaderMap) -> Result<Option<&str>, String> {
    // Given twice, it names two classes; which one a proxy or this door reads first is not the client's
    // statement of one class (the round-1 review's finding 4: the first was taken).
    if headers.get_all(DATA_CLASS_HEADER).iter().count() > 1 {
        return Err(format!("{DATA_CLASS_HEADER} was given more than once; declare one class"));
    }
    match headers.get(DATA_CLASS_HEADER) {
        None => Ok(None),
        Some(v) => v
            .to_str()
            .map(|s| Some(s.trim()))
            .map_err(|_| format!("{DATA_CLASS_HEADER} is not a visible ASCII string")),
    }
}

/// The refused-before destinations of a routed call, as the façade reports them.
fn refused_json(routed: &Routed) -> serde_json::Value {
    routed
        .refused
        .iter()
        .map(|(n, reason)| json!({ "provider": n.to_string(), "reason": reason }))
        .collect()
}

fn error_json(status: StatusCode, error: &str) -> Response {
    (status, Json(json!({ "error": error }))).into_response()
}

/// The two routed doors, as they are named in every evidence record they produce.
const ENFORCEMENT_POINT_ROUTE: &str = "gateway:reason/route";
const ENFORCEMENT_POINT_CHAT: &str = "gateway:reason/v1/chat/completions";

/// `PUT /gateway/reason/blob` — raw body in, `{"id":"<hex>"}` out. 413 `too_large` over the per-blob
/// ceiling; **507 `quota_exceeded`** when the store's total bound would be passed
/// (`FsBlobStore::open_with_quota`; a blob already held costs nothing and still answers 200).
async fn gw_blob_put(State(s): State<ReasonState>, body: bytes::Bytes) -> Response {
    if body.len() > MAX_BLOB_BYTES {
        return error_json(StatusCode::PAYLOAD_TOO_LARGE, "too_large");
    }
    match s.blobs.put(&body) {
        Ok(id) => Json(json!({ "id": id.to_hex() })).into_response(),
        Err(e) if e.kind() == std::io::ErrorKind::QuotaExceeded => {
            (StatusCode::INSUFFICIENT_STORAGE, Json(json!({ "error": "quota_exceeded", "detail": e.to_string() }))).into_response()
        }
        Err(e) => {
            tracing::warn!(error = %e, "gateway blob put failed");
            error_json(StatusCode::INTERNAL_SERVER_ERROR, "store_error")
        }
    }
}

/// `GET /gateway/reason/blob/{id}` — local-then-mesh; body = verified blob bytes.
async fn gw_blob_get(State(s): State<ReasonState>, Path(id): Path<String>) -> Response {
    let Some(id) = BlobId::from_hex(&id) else {
        return error_json(StatusCode::BAD_REQUEST, "bad_id");
    };
    // Each reason has its own status (S5), so a client can tell "not here yet" (404), "a holder is
    // unreachable" (503) and "every holder served bytes that fail the content address" (502) apart.
    match s.blobs.fetch(&id).await {
        Ok(bytes) => (
            StatusCode::OK,
            [(header::CONTENT_TYPE, "application/octet-stream")],
            bytes,
        )
            .into_response(),
        Err(miss @ BlobMiss::NotFound) => error_json(StatusCode::NOT_FOUND, miss.as_str()),
        Err(miss @ BlobMiss::Corrupt) => error_json(StatusCode::BAD_GATEWAY, miss.as_str()),
        Err(miss @ BlobMiss::Refused) => error_json(StatusCode::FORBIDDEN, miss.as_str()),
        Err(miss) => error_json(StatusCode::SERVICE_UNAVAILABLE, miss.as_str()),
    }
}

/// `GET /gateway/reason/trace/{run_id}` — the replayed run + its narrative, from this
/// node's KV view (gossip-replicated: any node can serve any run's trace).
async fn gw_trace_get(State(s): State<ReasonState>, Path(run_id): Path<String>) -> Response {
    // One bounded segment, or 400 by name — an id with `/` read another run's prefix (row H).
    if let Err(e) = validate_run_id(&run_id) {
        return (StatusCode::BAD_REQUEST, Json(json!({ "error": "bad_run_id", "detail": e.to_string() }))).into_response();
    }
    let events = replay(&s.agent, &run_id);
    let narrative = narrate(&events);
    let events_json: Vec<_> = events
        .iter()
        .map(|e| json!({ "hlc": e.hlc, "node": e.node, "kind": e.kind, "detail": e.detail }))
        .collect();
    Json(json!({ "run_id": run_id, "events": events_json, "narrative": narrative })).into_response()
}

/// `POST /gateway/reason/route` — load-aware, failover-capable inference routing over
/// `llm/{model}` providers (wedge ①), the mesh-native counterpart to the single-shot
/// `/gateway/llm/call`. The [`InferenceRouter`] call side is core-only, so this route
/// compiles under `gateway` alone (no `llm`): a gateway node can route inference to
/// models served elsewhere without serving any itself.
///
/// Success → `200 {"output","model_used","tokens_used","provider":"<node>","attempt"}`.
/// No live provider → `404 {"error":"no_provider"}`; every candidate failed →
/// `502 {"error":"exhausted","detail":"<per-node failures>"}`.
/// `POST /gateway/reason/route`. The call is routed **for the HTTP client**: the principal the
/// gateway's auth layer resolved travels into the dispatch (`InferenceRouter::call_as`), so the
/// provider sees the client as the caller — not this node — and the gateway's action preflight
/// runs; a refusal is `403 {"error": "policy", …}` with the same `data` `/mcp` sends.
async fn gw_route(
    State(s): State<ReasonState>,
    caller: Option<Extension<ResolvedPrincipal>>,
    headers: HeaderMap,
    Json(body): Json<RouteBody>,
) -> Response {
    let caller = caller.map(|Extension(c)| c);
    let declared = match declared_class(&headers) {
        Ok(d) => d,
        Err(e) => return (StatusCode::BAD_REQUEST, Json(json!({ "error": "unclassifiable", "detail": e }))).into_response(),
    };
    let query = ModelQuery::new(body.model);
    // Record a trace only when the caller supplied a run_id (rung 5); otherwise the
    // route is untraced, exactly as before. The id is one bounded segment, or 400 by name before
    // anything is routed (row H).
    let recorder = match body.run_id.map(|id| TraceRecorder::new(Arc::clone(&s.agent), id)).transpose() {
        Ok(recorder) => recorder,
        Err(e) => {
            return (StatusCode::BAD_REQUEST, Json(json!({ "error": "bad_run_id", "detail": e.to_string() }))).into_response();
        }
    };
    match s
        .router
        .call_as_classified(caller.as_ref(), ENFORCEMENT_POINT_ROUTE, &query, &body.input, &body.context, declared, recorder.as_ref())
        .await
    {
        Ok(routed) => {
            let mut out = json!({
                "output": routed.output,
                "model_used": routed.model_used,
                "tokens_used": routed.tokens_used,
                "provider": routed.provider.to_string(),
                "attempt": routed.attempt,
            });
            // Row R: present only when the route classified or passed a destination over.
            if let Some(c) = &routed.data_class {
                out["data_class"] = json!(c);
            }
            if !routed.refused.is_empty() {
                out["refused"] = refused_json(&routed);
            }
            Json(out).into_response()
        }
        Err(RouteError::NoProvider) => error_json(StatusCode::NOT_FOUND, "no_provider"),
        Err(RouteError::Unclassifiable(why)) => {
            (StatusCode::BAD_REQUEST, Json(json!({ "error": "unclassifiable", "detail": why }))).into_response()
        }
        Err(RouteError::Refused { code, reason, message, data }) => (
            StatusCode::FORBIDDEN,
            Json(json!({ "error": "policy", "reason": reason, "code": code, "detail": message, "data": data })),
        )
            .into_response(),
        Err(e @ RouteError::Exhausted(_)) => {
            (StatusCode::BAD_GATEWAY, Json(json!({ "error": exhausted_code(&e), "detail": e.to_string() })))
                .into_response()
        }
        // I4: a stop after admission is not a refusal of authority — 409, as the gateway's own LLM doors answer it.
        Err(e @ RouteError::Cancelled { .. }) => {
            (StatusCode::CONFLICT, Json(json!({ "error": "cancelled", "detail": e.to_string() }))).into_response()
        }
    }
}

/// The code an exhausted route answers with (ER24): `no_output` when every attempt's provider answered without an
/// output — the reply the gateway's LLM doors answer `no_output` — `exhausted` otherwise.
fn exhausted_code(e: &RouteError) -> &'static str {
    match e {
        RouteError::Exhausted(fails) if !fails.is_empty() && fails.iter().all(|(_, why)| why.starts_with(crate::route::NO_OUTPUT)) => {
            crate::route::NO_OUTPUT
        }
        _ => "exhausted",
    }
}

// ── The OpenAI-compatible façade ──────────────────────────────────────────────

/// One message of an OpenAI chat request. `content` is a string or the parts array
/// (`[{"type":"text","text":…}, …]`); only text parts are read.
#[derive(Deserialize)]
struct ChatMessage {
    role: String,
    #[serde(default)]
    content: serde_json::Value,
}

impl ChatMessage {
    fn text(&self) -> String {
        match &self.content {
            serde_json::Value::String(s) => s.clone(),
            serde_json::Value::Array(parts) => parts
                .iter()
                .filter(|p| p.get("type").and_then(|t| t.as_str()) == Some("text"))
                .filter_map(|p| p.get("text").and_then(|t| t.as_str()))
                .collect::<Vec<_>>()
                .join(""),
            _ => String::new(),
        }
    }
}

/// `POST /gateway/reason/v1/chat/completions` body — the OpenAI chat shape. Unknown
/// fields (`temperature`, `max_tokens`, `tools`, …) are accepted and ignored: the served
/// prompt skill binds them (module doc).
#[derive(Deserialize)]
struct ChatRequest {
    model: String,
    messages: Vec<ChatMessage>,
    #[serde(default)]
    stream: bool,
    /// Mycelium extension: record the route to this run's trace.
    #[serde(default)]
    run_id: Option<String>,
}

/// OpenAI's error envelope: `{"error":{"message","type","code","param"}}`.
fn openai_error(status: StatusCode, message: String, kind: &str, code: &str, param: Option<&str>) -> Response {
    (
        status,
        Json(json!({ "error": { "message": message, "type": kind, "code": code, "param": param } })),
    )
        .into_response()
}

static COMPLETION_SEQ: AtomicU64 = AtomicU64::new(0);

fn completion_id() -> String {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
    format!("chatcmpl-{now:x}{:04x}", COMPLETION_SEQ.fetch_add(1, Ordering::Relaxed) & 0xffff)
}

fn unix_now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// Split OpenAI messages into the prompt skill's `(input, context)`: last `user` message
/// → `input`; `system` messages → context `system`; earlier non-system turns → context
/// `history` (`role: content` lines). `None` when there is no user message to route.
fn messages_to_skill_call(messages: &[ChatMessage]) -> Option<(String, HashMap<String, String>)> {
    let last_user = messages.iter().rposition(|m| m.role == "user")?;
    let input = messages[last_user].text();
    let system = messages
        .iter()
        .filter(|m| m.role == "system")
        .map(ChatMessage::text)
        .collect::<Vec<_>>()
        .join("\n");
    let history = messages[..last_user]
        .iter()
        .filter(|m| m.role != "system")
        .map(|m| format!("{}: {}", m.role, m.text()))
        .collect::<Vec<_>>()
        .join("\n");
    let mut context = HashMap::new();
    context.insert("system".to_owned(), system);
    context.insert("history".to_owned(), history);
    Some((input, context))
}

fn chat_completion_json(id: &str, created: u64, routed: &Routed) -> serde_json::Value {
    json!({
        "id": id,
        "object": "chat.completion",
        "created": created,
        "model": routed.model_used,
        "choices": [{
            "index": 0,
            "message": { "role": "assistant", "content": routed.output },
            "finish_reason": "stop",
        }],
        "usage": usage_json(routed),
        "mycelium": mycelium_ext(routed),
    })
}

/// The `usage` block, stated honestly: the backend reports one total; the prompt/completion
/// split is unknown, so those keys are **absent** (an absent field is "unknown"; a `0` is a
/// false claim). The extension block beside it carries `usage.split_known: false`.
fn usage_json(routed: &Routed) -> serde_json::Value {
    json!({ "total_tokens": routed.tokens_used })
}

/// The `mycelium` extension block: which provider answered, on which attempt, and what
/// the usage figures do and do not claim.
fn mycelium_ext(routed: &Routed) -> serde_json::Value {
    let mut ext = json!({
        "provider": routed.provider.to_string(),
        "attempt": routed.attempt,
        "usage": { "split_known": false },
    });
    // Row R: present only when the route classified or passed a destination over.
    if let Some(c) = &routed.data_class {
        ext["data_class"] = json!(c);
    }
    if !routed.refused.is_empty() {
        ext["refused"] = refused_json(routed);
    }
    ext
}

/// The one-chunk SSE rendering of the same completion: a content delta, a stop chunk
/// carrying `usage`, then `[DONE]` — the sequence streaming clients expect.
fn chat_completion_sse(id: &str, created: u64, routed: &Routed) -> String {
    let head = json!({
        "id": id, "object": "chat.completion.chunk", "created": created, "model": routed.model_used,
        "choices": [{ "index": 0, "delta": { "role": "assistant", "content": routed.output }, "finish_reason": null }],
    });
    let tail = json!({
        "id": id, "object": "chat.completion.chunk", "created": created, "model": routed.model_used,
        "choices": [{ "index": 0, "delta": {}, "finish_reason": "stop" }],
        "usage": usage_json(routed),
        "mycelium": mycelium_ext(routed),
    });
    format!("data: {head}\n\ndata: {tail}\n\ndata: [DONE]\n\n")
}

/// `POST /gateway/reason/v1/chat/completions` — the OpenAI chat shape over the
/// [`InferenceRouter`] (module doc for the mapping). Errors use OpenAI's envelope with the
/// statuses its clients map: `400 invalid_request_error` (no user message), `404
/// model_not_found` (no live provider), `502 server_error/exhausted` (every candidate
/// failed).
///
/// Routed **for the HTTP client** like `/route` (the resolved principal travels into the dispatch
/// and the action preflight runs); a refusal is `403 permission_error/policy`, with the gateway's
/// `data` object beside the OpenAI envelope under `mycelium`.
async fn gw_openai_chat(
    State(s): State<ReasonState>,
    caller: Option<Extension<ResolvedPrincipal>>,
    headers: HeaderMap,
    Json(body): Json<ChatRequest>,
) -> Response {
    let caller = caller.map(|Extension(c)| c);
    let declared = match declared_class(&headers) {
        Ok(d) => d,
        Err(e) => return openai_error(StatusCode::BAD_REQUEST, e, "invalid_request_error", "data_class", None),
    };
    let Some((input, context)) = messages_to_skill_call(&body.messages) else {
        return openai_error(
            StatusCode::BAD_REQUEST,
            "messages must contain at least one user message".into(),
            "invalid_request_error",
            "missing_user_message",
            Some("messages"),
        );
    };
    let query = ModelQuery::new(body.model.clone());
    let recorder = match body.run_id.map(|id| TraceRecorder::new(Arc::clone(&s.agent), id)).transpose() {
        Ok(recorder) => recorder,
        Err(e) => {
            return openai_error(
                StatusCode::BAD_REQUEST,
                format!("run_id: {e}"),
                "invalid_request_error",
                "bad_run_id",
                Some("run_id"),
            );
        }
    };
    match s
        .router
        .call_as_classified(caller.as_ref(), ENFORCEMENT_POINT_CHAT, &query, &input, &context, declared, recorder.as_ref())
        .await
    {
        Ok(routed) => {
            let id = completion_id();
            let created = unix_now();
            if body.stream {
                (
                    StatusCode::OK,
                    [(header::CONTENT_TYPE, "text/event-stream"), (header::CACHE_CONTROL, "no-cache")],
                    chat_completion_sse(&id, created, &routed),
                )
                    .into_response()
            } else {
                Json(chat_completion_json(&id, created, &routed)).into_response()
            }
        }
        Err(RouteError::NoProvider) => openai_error(
            StatusCode::NOT_FOUND,
            format!("no live provider serves model '{}'", body.model),
            "invalid_request_error",
            "model_not_found",
            Some("model"),
        ),
        Err(RouteError::Refused { code, reason, message, data }) => (
            StatusCode::FORBIDDEN,
            Json(json!({
                "error": { "message": message, "type": "permission_error", "code": "policy", "param": null },
                "mycelium": { "reason": reason, "code": code, "data": data },
            })),
        )
            .into_response(),
        Err(RouteError::Unclassifiable(why)) => {
            openai_error(StatusCode::BAD_REQUEST, why, "invalid_request_error", "data_class", None)
        }
        Err(e @ RouteError::Exhausted(_)) => {
            let code = exhausted_code(&e);
            openai_error(StatusCode::BAD_GATEWAY, e.to_string(), "server_error", code, None)
        }
        Err(e @ RouteError::Cancelled { .. }) => {
            openai_error(StatusCode::CONFLICT, e.to_string(), "server_error", "cancelled", None)
        }
    }
}

/// `GET /gateway/reason/v1/models` — every model with at least one *fresh* `llm/{model}`
/// ad in this node's KV view, in OpenAI's list shape, with the live provider count as a
/// Mycelium extension. This node's view: eventually consistent by construction.
async fn gw_openai_models(State(s): State<ReasonState>) -> Response {
    let caps = s.agent.capabilities();
    // Cap keys are `cap/{node}/{ns}/{name}`; neither segment holds a `/` (`capability_name_problem`).
    let mut names: Vec<String> = s
        .agent
        .kv()
        .scan_prefix("cap/")
        .into_iter()
        .filter_map(|(key, _)| {
            let rest = key.strip_prefix("cap/")?;
            let (_node, rest) = rest.split_once('/')?;
            let (ns, name) = rest.split_once('/')?;
            (ns == "llm").then(|| name.to_owned())
        })
        .collect();
    names.sort();
    names.dedup();
    let data: Vec<serde_json::Value> = names
        .into_iter()
        .filter_map(|name| {
            let providers = caps.resolve(&CapFilter::new("llm", name.as_str())).len();
            (providers > 0).then(|| {
                json!({
                    "id": name,
                    "object": "model",
                    "created": 0,
                    "owned_by": "mycelium",
                    "mycelium": { "providers": providers },
                })
            })
        })
        .collect();
    Json(json!({ "object": "list", "data": data })).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn msg(role: &str, content: serde_json::Value) -> ChatMessage {
        ChatMessage { role: role.into(), content }
    }

    #[test]
    fn messages_map_to_input_system_and_history() {
        let msgs = vec![
            msg("system", json!("be brief")),
            msg("user", json!("first")),
            msg("assistant", json!("ok")),
            msg("user", json!([{ "type": "text", "text": "sec" }, { "type": "text", "text": "ond" }])),
        ];
        let (input, ctx) = messages_to_skill_call(&msgs).unwrap();
        assert_eq!(input, "second");
        assert_eq!(ctx["system"], "be brief");
        assert_eq!(ctx["history"], "user: first\nassistant: ok");
        assert!(messages_to_skill_call(&[msg("system", json!("only"))]).is_none());
    }

    #[test]
    fn sse_rendering_ends_with_done() {
        let routed = Routed {
            output: "hi".into(),
            model_used: "echo".into(),
            tokens_used: 3,
            provider: mycelium::NodeId::new("127.0.0.1", 1).unwrap(),
            attempt: 1,
            data_class: None,
            refused: Vec::new(),
        };
        let sse = chat_completion_sse("chatcmpl-x", 1, &routed);
        assert!(sse.starts_with("data: {"));
        assert!(sse.contains("\"content\":\"hi\""));
        assert!(sse.contains("\"finish_reason\":\"stop\""));
        assert!(sse.ends_with("data: [DONE]\n\n"));
    }

    /// 0.6.2: an unknown prompt/completion split is *absent*, never a false `0` — in the
    /// JSON body and in the SSE stop chunk alike — and the extension block says so.
    #[test]
    fn regression_unknown_usage_split_is_omitted_not_zero() {
        let routed = Routed {
            output: "hi".into(),
            model_used: "echo".into(),
            tokens_used: 3,
            provider: mycelium::NodeId::new("127.0.0.1", 1).unwrap(),
            attempt: 2,
            data_class: None,
            refused: Vec::new(),
        };
        let body = chat_completion_json("chatcmpl-x", 1, &routed);
        assert_eq!(body["usage"]["total_tokens"], 3);
        assert!(body["usage"].get("prompt_tokens").is_none(), "no fabricated prompt split");
        assert!(body["usage"].get("completion_tokens").is_none(), "no fabricated completion split");
        assert_eq!(body["mycelium"]["usage"]["split_known"], false);
        assert_eq!(body["mycelium"]["attempt"], 2);

        let sse = chat_completion_sse("chatcmpl-x", 1, &routed);
        let tail = sse.split("data: ").nth(2).unwrap().trim();
        let tail: serde_json::Value = serde_json::from_str(tail).unwrap();
        assert_eq!(tail["usage"]["total_tokens"], 3);
        assert!(tail["usage"].get("prompt_tokens").is_none());
        assert_eq!(tail["mycelium"]["usage"]["split_known"], false);
    }
}
