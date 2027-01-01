//! HTTP gateway endpoints (`gateway` feature): the five tuple operations
//! under `/gateway/tuple/*` plus the cluster-wide `/gateway/tuple/overview`
//! monitoring aggregation (`tuple:read`; it was `/api/tuple`, outside the
//! gateway's auth boundary and therefore public, until 2.32.0 — the old path
//! answers 404). Register with the agent's embedded gateway:
//!
//! ```rust,ignore
//! let ts = TupleSpace::new(Arc::clone(&agent), cfg).await?;
//! agent.with_http_routes(ts.clone().http_router());
//! agent.start().await?; // routes must be registered before start
//! ```
//!
//! Base64 appears only here — the internal RPC path stays binary.

use axum::{Extension, Json};
use axum::extract::{DefaultBodyLimit, Query, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as B64;
use bytes::Bytes;
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use crate::{ItemRef, TupleError, TupleSpace};
use mycelium::ResolvedPrincipal;

/// The body bound of the routes that carry a payload: a frame's worth in base64, and room for the rest of the JSON. The
/// web server's own default, 2 MB, answered before the space could name its limit.
const MAX_PAYLOAD_BODY: usize = mycelium::MAX_FRAME_BYTES / 3 * 4 + 1024 * 1024;

impl TupleSpace {
    /// Returns an axum `Router` with the tuple gateway endpoints, ready for
    /// [`GossipAgent::with_http_routes`](mycelium::GossipAgent::with_http_routes).
    pub fn http_router(self: Arc<Self>) -> axum::Router {
        axum::Router::new()
            .route("/gateway/tuple/put", post(gw_put).layer(DefaultBodyLimit::max(MAX_PAYLOAD_BODY)))
            .route("/gateway/tuple/take", post(gw_take))
            .route("/gateway/tuple/take_by_key", post(gw_take_by_key))
            .route("/gateway/tuple/complete", post(gw_complete).layer(DefaultBodyLimit::max(MAX_PAYLOAD_BODY)))
            .route("/gateway/tuple/ack", post(gw_ack))
            .route("/gateway/tuple/depth", get(gw_depth))
            // Under `/gateway/` so the library's bearer-then-scope boundary covers it (`tuple:read`);
            // mounted at `/api/tuple` it answered without a credential.
            .route("/gateway/tuple/overview", get(gw_overview))
            .with_state(self)
    }
}

fn err_response(e: &TupleError) -> Response {
    let (status, mut headers) = match e {
        TupleError::Backpressure { .. } | TupleError::NoProvider => {
            let mut h = HeaderMap::new();
            h.insert("Retry-After", HeaderValue::from_static("1"));
            (StatusCode::SERVICE_UNAVAILABLE, h)
        }
        TupleError::Timeout => (StatusCode::REQUEST_TIMEOUT, HeaderMap::new()),
        TupleError::NotFound => (StatusCode::NOT_FOUND, HeaderMap::new()),
        TupleError::NameTooLong { .. } => (StatusCode::BAD_REQUEST, HeaderMap::new()),
        TupleError::ItemTooLarge { .. } => (StatusCode::PAYLOAD_TOO_LARGE, HeaderMap::new()),
        TupleError::CalleeRestarted => (StatusCode::GATEWAY_TIMEOUT, HeaderMap::new()),
        _ => (StatusCode::BAD_GATEWAY, HeaderMap::new()),
    };
    headers.insert("Content-Type", HeaderValue::from_static("application/json"));
    // Named as every door names it, so that a client tells it from a refusal.
    let error = match e { TupleError::CalleeRestarted => "callee_restarted".to_string(), e => e.to_string() };
    (status, headers, json!({ "error": error }).to_string()).into_response()
}

#[cfg(test)]
#[test]
fn a_restarted_primary_is_answered_as_unknown() {
    assert_eq!(err_response(&TupleError::CalleeRestarted).status(), StatusCode::GATEWAY_TIMEOUT);
    assert_eq!(err_response(&TupleError::Rpc("x".into())).status(), StatusCode::BAD_GATEWAY);
}

fn bad_request(msg: &str) -> Response {
    (StatusCode::BAD_REQUEST, Json(json!({ "error": msg }))).into_response()
}

/// An item's id as a body carries it. A number is what a 2.x client sends, or one that still has a 2.x id: it is told so, and not that the item is
/// unknown.
fn item_ref(id: &Value) -> Result<ItemRef, String> {
    const FORM: &str = "the id of an item is the string that put and take give, `{32 hexadecimal digits}.{hop}`";
    let text = match id {
        Value::String(text) => text,
        Value::Number(_) => return Err(format!("{FORM}. A number is an id of Mycelium 2.x, which 3.0 does not know: update the client")),
        _ => return Err(FORM.into()),
    };
    text.parse().map_err(|_| FORM.into())
}

/// `ns` is optional in every body; when present it must match this space.
fn ns_mismatch(ts: &TupleSpace, ns: &Option<String>) -> bool {
    ns.as_ref().is_some_and(|n| n.as_str() != ts.namespace().as_ref())
}

#[derive(Deserialize)]
struct PutBody {
    ns: Option<String>,
    stage: String,
    payload_b64: String,
    /// M13 (WS-G): when present, the item is put under this correlation key and is claimable only by
    /// a matching `take_by_key`. Omit for an ordinary FIFO put.
    #[serde(default)]
    key: Option<String>,
}

async fn gw_put(State(ts): State<Arc<TupleSpace>>, Json(b): Json<PutBody>) -> Response {
    if ns_mismatch(&ts, &b.ns) {
        return bad_request("unknown namespace");
    }
    let Ok(payload) = B64.decode(&b.payload_b64) else {
        return bad_request("payload_b64 is not valid base64");
    };
    let result = match &b.key {
        Some(key) => ts.put_keyed(&b.stage, key, Bytes::from(payload)).await,
        None => ts.put(&b.stage, Bytes::from(payload)).await,
    };
    match result {
        Ok(id) => Json(json!({ "id": id.to_string() })).into_response(),
        Err(e) => err_response(&e),
    }
}

#[derive(Deserialize)]
struct TakeByKeyBody {
    ns: Option<String>,
    stage: String,
    key: String,
    #[serde(default = "default_take_timeout")]
    timeout_secs: u64,
    /// Adopter-surface Y11: the causal fields, read only when an exposure rule selects `tuple.take_by_key`.
    #[serde(default, rename = "_meta")]
    meta: Option<Value>,
}

/// The take door (adopter-surface Y11): decided, the caller the actor and the body's `_meta` its causal fields, when
/// an exposure rule selects `operation` on this stage; untouched otherwise.
async fn take_door(
    ts: &TupleSpace,
    caller: Option<&ResolvedPrincipal>,
    operation: &str,
    stage: &str,
    meta: &Option<Value>,
    door: &str,
) -> Result<mycelium::door::DoorPass, Response> {
    let params = match meta {
        Some(m) => json!({ "_meta": m }),
        None => json!({}),
    };
    let resource = mycelium::door::space_resource("tuple", ts.namespace(), stage);
    ts.agent().exposure_door(caller, operation, &resource, &params, door).await.map_err(|r| door_refused(&r))
}

/// A door's refusal: 400 for a malformed `_meta`, 403 otherwise, `{"error", "reason"}` — nothing was taken.
fn door_refused(r: &mycelium::door::DoorRefusal) -> Response {
    let status = if r.is_malformed() { StatusCode::BAD_REQUEST } else { StatusCode::FORBIDDEN };
    (status, Json(json!({ "error": r.message, "reason": r.reason }))).into_response()
}

async fn gw_take_by_key(
    State(ts): State<Arc<TupleSpace>>,
    caller: Option<Extension<ResolvedPrincipal>>,
    Json(b): Json<TakeByKeyBody>,
) -> Response {
    if ns_mismatch(&ts, &b.ns) {
        return bad_request("unknown namespace");
    }
    let caller = caller.map(|Extension(c)| c);
    let pass = match take_door(&ts, caller.as_ref(), mycelium::door::OP_TUPLE_TAKE_BY_KEY, &b.stage, &b.meta, "tuple/take_by_key").await {
        Ok(p) => p,
        Err(refused) => return refused,
    };
    let taken = ts.take_by_key(&b.stage, &b.key, Duration::from_secs(b.timeout_secs)).await;
    pass.finish(crate::take_outcome(&taken)).await;
    match taken {
        Ok((id, payload)) => Json(json!({
            "id": id.to_string(),
            "stage": b.stage,
            "key": b.key,
            "payload_b64": B64.encode(&payload),
        }))
        .into_response(),
        Err(e) => err_response(&e),
    }
}

#[derive(Deserialize)]
struct TakeBody {
    ns: Option<String>,
    stage: String,
    #[serde(default = "default_take_timeout")]
    timeout_secs: u64,
    /// Adopter-surface Y11: the causal fields, read only when an exposure rule selects `tuple.take`.
    #[serde(default, rename = "_meta")]
    meta: Option<Value>,
}

fn default_take_timeout() -> u64 {
    30
}

async fn gw_take(
    State(ts): State<Arc<TupleSpace>>,
    caller: Option<Extension<ResolvedPrincipal>>,
    Json(b): Json<TakeBody>,
) -> Response {
    if ns_mismatch(&ts, &b.ns) {
        return bad_request("unknown namespace");
    }
    let caller = caller.map(|Extension(c)| c);
    let pass = match take_door(&ts, caller.as_ref(), mycelium::door::OP_TUPLE_TAKE, &b.stage, &b.meta, "tuple/take").await {
        Ok(p) => p,
        Err(refused) => return refused,
    };
    let taken = ts.take(&b.stage, Duration::from_secs(b.timeout_secs)).await;
    pass.finish(crate::take_outcome(&taken)).await;
    match taken {
        Ok((id, payload)) => Json(json!({
            "id": id.to_string(),
            "stage": b.stage,
            "payload_b64": B64.encode(&payload),
        }))
        .into_response(),
        Err(e) => err_response(&e),
    }
}

#[derive(Deserialize)]
struct CompleteBody {
    ns: Option<String>,
    /// As `put` and `take` gave it. Read by [`item_ref`].
    id: Value,
    next_stage: String,
    next_payload_b64: String,
}

async fn gw_complete(
    State(ts): State<Arc<TupleSpace>>,
    Json(b): Json<CompleteBody>,
) -> Response {
    if ns_mismatch(&ts, &b.ns) {
        return bad_request("unknown namespace");
    }
    let id = match item_ref(&b.id) {
        Ok(id) => id,
        Err(form) => return bad_request(&form),
    };
    let Ok(payload) = B64.decode(&b.next_payload_b64) else {
        return bad_request("next_payload_b64 is not valid base64");
    };
    match ts.complete(id, &b.next_stage, Bytes::from(payload)).await {
        Ok(next_id) => Json(json!({ "next_id": next_id.to_string() })).into_response(),
        Err(e) => err_response(&e),
    }
}

#[derive(Deserialize)]
struct AckBody {
    ns: Option<String>,
    /// As `put` and `take` gave it. Read by [`item_ref`].
    id: Value,
}

async fn gw_ack(State(ts): State<Arc<TupleSpace>>, Json(b): Json<AckBody>) -> Response {
    if ns_mismatch(&ts, &b.ns) {
        return bad_request("unknown namespace");
    }
    let id = match item_ref(&b.id) {
        Ok(id) => id,
        Err(form) => return bad_request(&form),
    };
    match ts.ack(id).await {
        Ok(()) => Json(json!({ "ok": true })).into_response(),
        Err(e) => err_response(&e),
    }
}

#[derive(Deserialize)]
struct DepthQuery {
    ns: Option<String>,
    stage: Option<String>,
}

async fn gw_depth(
    State(ts): State<Arc<TupleSpace>>,
    Query(q): Query<DepthQuery>,
) -> Response {
    if ns_mismatch(&ts, &q.ns) {
        return bad_request("unknown namespace");
    }
    match ts.depth(q.stage.as_deref()).await {
        Ok(depths) => {
            let stages: Vec<Value> = depths
                .iter()
                .map(|d| {
                    json!({
                        "stage": d.stage.as_ref(),
                        "depth": d.depth,
                        "waiters": d.waiters,
                        "inflight": d.inflight,
                    })
                })
                .collect();
            Json(json!({ "stages": stages })).into_response()
        }
        Err(e) => err_response(&e),
    }
}

/// `GET /gateway/tuple/overview` — aggregates every `sys/tuple/{node}/{ns}/…` key in the local
/// gossip view into one cluster-wide monitoring document (all namespaces, all nodes).
async fn gw_overview(State(ts): State<Arc<TupleSpace>>) -> Response {
    // node → ns → (role, wal_bytes, stage → metric → value, pressure set)
    type StageMap = BTreeMap<String, BTreeMap<String, Value>>;
    #[derive(Default)]
    struct NodeNs {
        role: Option<String>,
        wal_bytes: Option<u64>,
        stages: StageMap,
        pressure: Vec<String>,
        rivals: BTreeMap<String, u64>,
        /// What else the node says of its store.
        store: BTreeMap<String, Value>,
    }
    let mut acc: BTreeMap<(String, String), NodeNs> = BTreeMap::new();

    for (key, value) in ts.agent().kv().scan_prefix("sys/tuple/") {
        let rest = &key["sys/tuple/".len()..];
        let mut parts = rest.splitn(3, '/');
        let (Some(node), Some(ns), Some(tail)) =
            (parts.next(), parts.next(), parts.next())
        else {
            continue;
        };
        let entry = acc.entry((node.to_string(), ns.to_string())).or_default();
        let text = String::from_utf8_lossy(&value).to_string();
        if tail == "role" {
            entry.role = Some(text);
        } else if tail == "wal_bytes" {
            entry.wal_bytes = text.parse().ok();
        } else if let Some(f) = tail.strip_prefix("rivals/") {
            entry.rivals.extend(text.parse().ok().map(|v| (f.to_string(), v)));
        } else if matches!(tail, "stand" | "held" | "waiting_for" | "lost_at" | "results_dropped" | "needs" | "may_not_serve" | "clock_ahead") {
            entry.store.insert(tail.to_string(), text.parse::<u64>().map_or(Value::String(text), Value::from));
        } else if let Some(p) = tail.strip_prefix("pressure/") {
            entry.pressure.push(p.to_string());
        } else if let Some(rest) = tail.strip_prefix("stage/")
            && let Some((stage, metric)) = rest.rsplit_once('/')
        {
            let v = text.parse::<u64>().map_or(Value::String(text), Value::from);
            entry
                .stages
                .entry(stage.to_string())
                .or_default()
                .insert(metric.to_string(), v);
        }
    }

    let nodes: Vec<Value> = acc
        .into_iter()
        .map(|((node, ns), e)| {
            let stages: Vec<Value> = e
                .stages
                .into_iter()
                .map(|(stage, metrics)| {
                    let mut obj = serde_json::Map::new();
                    obj.insert("stage".into(), Value::from(stage));
                    obj.extend(metrics);
                    Value::Object(obj)
                })
                .collect();
            json!({
                "node_id": node,
                "ns": ns,
                "role": e.role,
                "wal_bytes": e.wal_bytes,
                "stages": stages,
                "pressure": e.pressure,
                "rivals": e.rivals,
                "store": e.store,
            })
        })
        .collect();
    Json(json!({ "nodes": nodes })).into_response()
}
