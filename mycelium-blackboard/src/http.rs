//! HTTP gateway endpoints (WS-G / G3 · Phase 4) — `/gateway/bb/*`.
//!
//! Registered onto the Mycelium embedded gateway via
//! [`GossipAgent::with_http_routes`](mycelium::GossipAgent::with_http_routes). Base64/JSON is the
//! edge boundary; the intra-cluster RPC path stays compact binary. Mirrors what the Python/TS SDKs
//! send over the wire.

use std::collections::BTreeMap;
use std::sync::Arc;

use axum::{Extension, Json};
use axum::extract::{DefaultBodyLimit, Query, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use base64::Engine as _;
use bytes::Bytes;
use serde::Deserialize;
use serde_json::json;

use crate::{Blackboard, BlackboardError, ClaimId, Fact, Predicate};
use mycelium::ResolvedPrincipal;

const B64: base64::engine::GeneralPurpose = base64::engine::general_purpose::STANDARD;

/// The body bound of the route that carries a payload: a frame's worth in base64, and room for the rest of the JSON. The web
/// server's own default, 2 MB, answered before the board could name its limit.
const MAX_PAYLOAD_BODY: usize = mycelium::MAX_FRAME_BYTES / 3 * 4 + 1024 * 1024;

impl Blackboard {
    /// An axum `Router` with the board gateway endpoints, ready for `GossipAgent::with_http_routes`.
    pub fn http_router(self: Arc<Self>) -> axum::Router {
        axum::Router::new()
            .route("/gateway/bb/post", post(gw_post).layer(DefaultBodyLimit::max(MAX_PAYLOAD_BODY)))
            .route("/gateway/bb/read", post(gw_read))
            .route("/gateway/bb/claim", post(gw_claim))
            .route("/gateway/bb/ack", post(gw_ack))
            .route("/gateway/bb/release", post(gw_release))
            .route("/gateway/bb/depth", get(gw_depth))
            .with_state(self)
    }
}

fn err_response(e: &BlackboardError) -> Response {
    let (status, mut headers) = match e {
        BlackboardError::NoProvider | BlackboardError::Busy => {
            let mut h = HeaderMap::new();
            h.insert("Retry-After", HeaderValue::from_static("1"));
            (StatusCode::SERVICE_UNAVAILABLE, h)
        }
        BlackboardError::NotFound => (StatusCode::NOT_FOUND, HeaderMap::new()),
        BlackboardError::AttributesTooLong { .. } => (StatusCode::BAD_REQUEST, HeaderMap::new()),
        BlackboardError::FactTooLarge { .. } | BlackboardError::AnswerTooLarge { .. } => (StatusCode::PAYLOAD_TOO_LARGE, HeaderMap::new()),
        BlackboardError::CalleeRestarted => (StatusCode::GATEWAY_TIMEOUT, HeaderMap::new()),
        _ => (StatusCode::BAD_GATEWAY, HeaderMap::new()),
    };
    headers.insert("Content-Type", HeaderValue::from_static("application/json"));
    // Named as every door names it, so that a client tells it from a refusal.
    let error = match e { BlackboardError::CalleeRestarted => "callee_restarted".to_string(), BlackboardError::Busy => "busy".to_string(), e => e.to_string() };
    (status, headers, json!({ "error": error }).to_string()).into_response()
}

#[cfg(test)]
#[test]
fn a_restarted_primary_is_answered_as_unknown() {
    assert_eq!(err_response(&BlackboardError::CalleeRestarted).status(), StatusCode::GATEWAY_TIMEOUT);
    assert_eq!(err_response(&BlackboardError::Rpc("x".into())).status(), StatusCode::BAD_GATEWAY);
}

fn bad_request(msg: &str) -> Response {
    (StatusCode::BAD_REQUEST, Json(json!({ "error": msg }))).into_response()
}

/// What a claimer shows, as a body carries it. A number is what a 2.x client sends, or one that still has a 2.x id: it is told so, and not that
/// the fact is unknown.
fn claim_id(id: &serde_json::Value) -> Result<ClaimId, String> {
    const FORM: &str = "ack and release take the `claim` that claim gave, `{32 hexadecimal digits}.{number}`, and not the id of the fact";
    let text = match id {
        serde_json::Value::String(text) => text,
        serde_json::Value::Number(_) => return Err(format!("{FORM}. A number is an id of Mycelium 2.x, which 3.0 does not know: update the client")),
        _ => return Err(FORM.into()),
    };
    text.parse().map_err(|_| FORM.into())
}

fn ns_mismatch(bb: &Blackboard, ns: &Option<String>) -> bool {
    ns.as_ref().is_some_and(|n| n.as_str() != bb.namespace().as_ref())
}

fn fact_json(f: &Fact) -> serde_json::Value {
    json!({ "id": f.id.to_string(), "attributes": f.attributes, "payload_b64": B64.encode(&f.payload) })
}

/// Build a [`Predicate`] from the JSON `eq` map + `present` list.
fn build_predicate(eq: &BTreeMap<String, String>, present: &[String]) -> Predicate {
    let mut p = Predicate::new();
    for (k, v) in eq {
        p = p.eq(k.clone(), v.clone());
    }
    for k in present {
        p = p.present(k.clone());
    }
    p
}

#[derive(Deserialize)]
struct PostBody {
    ns: Option<String>,
    #[serde(default)]
    attributes: BTreeMap<String, String>,
    payload_b64: String,
}

async fn gw_post(State(bb): State<Arc<Blackboard>>, Json(b): Json<PostBody>) -> Response {
    if ns_mismatch(&bb, &b.ns) {
        return bad_request("unknown namespace");
    }
    let Ok(payload) = B64.decode(&b.payload_b64) else {
        return bad_request("payload_b64 is not valid base64");
    };
    match bb.post(b.attributes, Bytes::from(payload)).await {
        Ok(id) => Json(json!({ "id": id.to_string() })).into_response(),
        Err(e) => err_response(&e),
    }
}

#[derive(Deserialize)]
struct PredicateBody {
    ns: Option<String>,
    #[serde(default)]
    eq: BTreeMap<String, String>,
    #[serde(default)]
    present: Vec<String>,
    /// Adopter-surface Y11: the causal fields, read only by the claim door, and only when an exposure rule selects
    /// `bb.claim`.
    #[serde(default, rename = "_meta")]
    meta: Option<serde_json::Value>,
}

async fn gw_read(State(bb): State<Arc<Blackboard>>, Json(b): Json<PredicateBody>) -> Response {
    if ns_mismatch(&bb, &b.ns) {
        return bad_request("unknown namespace");
    }
    let pred = build_predicate(&b.eq, &b.present);
    match bb.read(&pred).await {
        Ok(facts) => {
            let facts: Vec<_> = facts.iter().map(fact_json).collect();
            Json(json!({ "facts": facts })).into_response()
        }
        Err(e) => err_response(&e),
    }
}

async fn gw_claim(
    State(bb): State<Arc<Blackboard>>,
    caller: Option<Extension<ResolvedPrincipal>>,
    Json(b): Json<PredicateBody>,
) -> Response {
    if ns_mismatch(&bb, &b.ns) {
        return bad_request("unknown namespace");
    }
    // Adopter-surface Y11: decided, the caller the actor and the body's `_meta` its causal fields, when an exposure
    // rule selects `bb.claim` on this board; untouched otherwise.
    let caller = caller.map(|Extension(c)| c);
    let params = match &b.meta {
        Some(m) => json!({ "_meta": m }),
        None => json!({}),
    };
    let door = bb
        .agent()
        .exposure_door(caller.as_ref(), mycelium::door::OP_BB_CLAIM, &crate::claim_resource(bb.namespace()), &params, "bb/claim")
        .await;
    let pass = match door {
        Ok(p) => p,
        Err(r) => {
            let status = if r.is_malformed() { StatusCode::BAD_REQUEST } else { StatusCode::FORBIDDEN };
            return (status, Json(json!({ "error": r.message, "reason": r.reason }))).into_response();
        }
    };
    let pred = build_predicate(&b.eq, &b.present);
    let claimed = bb.claim(&pred).await;
    pass.finish(crate::claim_outcome(&claimed)).await;
    match claimed {
        Ok(Some(c)) => Json(json!({ "claimed": true, "claim": c.claim.to_string(), "fact": fact_json(&c.fact) })).into_response(),
        Ok(None) => Json(json!({ "claimed": false })).into_response(),
        Err(e) => err_response(&e),
    }
}

#[derive(Deserialize)]
struct IdBody {
    ns: Option<String>,
    /// The `claim` that a claim gave. Read by [`claim_id`].
    id: serde_json::Value,
}

async fn gw_ack(State(bb): State<Arc<Blackboard>>, Json(b): Json<IdBody>) -> Response {
    if ns_mismatch(&bb, &b.ns) {
        return bad_request("unknown namespace");
    }
    let claim = match claim_id(&b.id) {
        Ok(claim) => claim,
        Err(form) => return bad_request(&form),
    };
    match bb.ack(claim).await {
        Ok(()) => Json(json!({ "ok": true })).into_response(),
        Err(e) => err_response(&e),
    }
}

async fn gw_release(State(bb): State<Arc<Blackboard>>, Json(b): Json<IdBody>) -> Response {
    if ns_mismatch(&bb, &b.ns) {
        return bad_request("unknown namespace");
    }
    let claim = match claim_id(&b.id) {
        Ok(claim) => claim,
        Err(form) => return bad_request(&form),
    };
    match bb.release(claim).await {
        Ok(()) => Json(json!({ "ok": true })).into_response(),
        Err(e) => err_response(&e),
    }
}

#[derive(Deserialize)]
struct DepthQuery {
    ns: Option<String>,
}

async fn gw_depth(State(bb): State<Arc<Blackboard>>, Query(q): Query<DepthQuery>) -> Response {
    if ns_mismatch(&bb, &q.ns) {
        return bad_request("unknown namespace");
    }
    match bb.depth().await {
        Ok(d) => Json(json!({ "available": d.available, "inflight": d.inflight })).into_response(),
        Err(e) => err_response(&e),
    }
}
