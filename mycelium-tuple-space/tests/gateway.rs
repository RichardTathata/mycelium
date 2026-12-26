//! Phase 4: the HTTP gateway round-trips the full item lifecycle and the
//! /gateway/tuple/overview aggregation reflects the metrics keys. Mirrors what the Python
//! and TypeScript SDKs do over the wire.

#![cfg(feature = "gateway")]

use mycelium::{GossipAgent, GossipConfig, NodeId};
use mycelium_tuple_space::{TupleConfig, TupleRole, TupleSpace};
use std::sync::Arc;
use std::time::Duration;

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn gateway_roundtrip_and_api_tuple() {
    let (base, http_port) = (mycelium::test_util::alloc_port(), mycelium::test_util::alloc_port());

    let mut cfg = GossipConfig::default();
    cfg.bind_port = base;
    cfg.http_port = Some(http_port);
    cfg.health_check_max_jitter_ms = 50;
    let agent = Arc::new(GossipAgent::new(
        NodeId::new("127.0.0.1", base).expect("node id"),
        cfg,
    ));

    // Routes must be registered before agent.start(): construct the tuple
    // space first (it does not require a started agent), then start.
    let ts = TupleSpace::new(
        Arc::clone(&agent),
        {
            let mut tuples = TupleConfig::default();
            tuples.namespace = Arc::from("gw");
            tuples.role = TupleRole::Primary;
            tuples.cap_refresh = Duration::from_millis(200);
            tuples
        },
    )
    .await
    .expect("tuple space");
    agent.with_http_routes(Arc::clone(&ts).http_router());
    agent.start().await.expect("agent start");

    let url = format!("http://127.0.0.1:{http_port}");
    let http = reqwest::Client::new();

    // Wait for the gateway to listen.
    for _ in 0..100 {
        if http.get(format!("{url}/health")).send().await.is_ok() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    // put → returns id.
    let resp: serde_json::Value = http
        .post(format!("{url}/gateway/tuple/put"))
        .json(&serde_json::json!({
            "ns": "gw",
            "stage": "stage-a",
            "payload_b64": base64_encode(b"gateway payload"),
        }))
        .send()
        .await
        .expect("put request")
        .json()
        .await
        .expect("put json");
    let id = resp["id"].as_u64().expect("id");

    // take → same id, payload round-trips through base64.
    let resp: serde_json::Value = http
        .post(format!("{url}/gateway/tuple/take"))
        .json(&serde_json::json!({ "ns": "gw", "stage": "stage-a", "timeout_secs": 5 }))
        .send()
        .await
        .expect("take request")
        .json()
        .await
        .expect("take json");
    assert_eq!(resp["id"].as_u64(), Some(id));
    assert_eq!(
        resp["payload_b64"].as_str(),
        Some(base64_encode(b"gateway payload").as_str())
    );

    // complete → advances atomically.
    let resp: serde_json::Value = http
        .post(format!("{url}/gateway/tuple/complete"))
        .json(&serde_json::json!({
            "ns": "gw",
            "id": id,
            "next_stage": "stage-b",
            "next_payload_b64": base64_encode(b"advanced"),
        }))
        .send()
        .await
        .expect("complete request")
        .json()
        .await
        .expect("complete json");
    let next_id = resp["next_id"].as_u64().expect("next_id");
    assert_ne!(next_id, id);

    // depth shows stage-b holding one item.
    let resp: serde_json::Value = http
        .get(format!("{url}/gateway/tuple/depth?ns=gw&stage=stage-b"))
        .send()
        .await
        .expect("depth request")
        .json()
        .await
        .expect("depth json");
    assert_eq!(resp["stages"][0]["depth"].as_u64(), Some(1));

    // drain + terminal ack via gateway.
    let resp: serde_json::Value = http
        .post(format!("{url}/gateway/tuple/take"))
        .json(&serde_json::json!({ "ns": "gw", "stage": "stage-b", "timeout_secs": 5 }))
        .send()
        .await
        .expect("take b")
        .json()
        .await
        .expect("take b json");
    assert_eq!(resp["id"].as_u64(), Some(next_id));
    let resp = http
        .post(format!("{url}/gateway/tuple/ack"))
        .json(&serde_json::json!({ "ns": "gw", "id": next_id }))
        .send()
        .await
        .expect("ack request");
    assert!(resp.status().is_success());

    // double ack → 404.
    let resp = http
        .post(format!("{url}/gateway/tuple/ack"))
        .json(&serde_json::json!({ "ns": "gw", "id": next_id }))
        .send()
        .await
        .expect("double ack request");
    assert_eq!(resp.status().as_u16(), 404);

    // wrong namespace → 400.
    let resp = http
        .post(format!("{url}/gateway/tuple/ack"))
        .json(&serde_json::json!({ "ns": "other", "id": 1 }))
        .send()
        .await
        .expect("wrong ns request");
    assert_eq!(resp.status().as_u16(), 400);

    // /gateway/tuple/overview aggregates the metrics keys (give the writer one cadence), a second primary's counters
    // (issue #1176) among them.
    let rivals = format!("sys/tuple/{}/gw/rivals/now", agent.node_id());
    let _ = agent.kv().set(rivals, bytes::Bytes::from_static(b"1"));
    let mut nodes_seen = 0;
    for _ in 0..50 {
        let resp: serde_json::Value = http
            .get(format!("{url}/gateway/tuple/overview"))
            .send()
            .await
            .expect("api tuple")
            .json()
            .await
            .expect("api tuple json");
        let nodes = resp["nodes"].as_array().cloned().unwrap_or_default();
        nodes_seen = nodes.len();
        if nodes_seen == 1
            && nodes[0]["role"] == "primary"
            && nodes[0]["stages"].as_array().is_some_and(|s| s.len() == 2)
        {
            assert_eq!(nodes[0]["rivals"], serde_json::json!({ "now": 1 }));
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(nodes_seen, 1, "/gateway/tuple/overview never aggregated the metrics keys");

    ts.shutdown().await;
    agent.shutdown().await;
}

/// **`GET /api/tuple` was served outside `/gateway/` and therefore without a bearer.** The gateway's
/// auth boundary is a path prefix (`/gateway/*`, `/a2a`, `/federation/*`, `/mcp`, `/signals/*`,
/// `/consensus/*`), so a companion route mounted anywhere else answers with no credential — and the
/// cluster-wide tuple overview (every node's role, WAL bytes, per-stage depth, pressure) did. It is now
/// `GET /gateway/tuple/overview` behind `tuple:read`; the old path answers 404 (the router no longer
/// mounts it — nothing to redirect an unauthenticated client to). Seen failing first: the new path
/// answered 404 and the old one 200 with the overview.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_overview_sits_behind_the_gateway_bearer() {
    let (base, http_port) = (mycelium::test_util::alloc_port(), mycelium::test_util::alloc_port());
    let mut cfg = GossipConfig::default();
    cfg.bind_port = base;
    cfg.http_port = Some(http_port);
    cfg.gateway_auth_token = Some("secret".into());
    cfg.health_check_max_jitter_ms = 50;
    let agent = Arc::new(GossipAgent::new(NodeId::new("127.0.0.1", base).expect("node id"), cfg));
    let ts = TupleSpace::new(
        Arc::clone(&agent),
        { let mut tuples = TupleConfig::default(); tuples.namespace = Arc::from("gw2"); tuples.role = TupleRole::Primary; tuples },
    )
    .await
    .expect("tuple space");
    agent.with_http_routes(Arc::clone(&ts).http_router());
    agent.start().await.expect("agent start");
    let url = format!("http://127.0.0.1:{http_port}");
    let http = reqwest::Client::new();
    for _ in 0..100 {
        if http.get(format!("{url}/health")).send().await.is_ok() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    let r = http.get(format!("{url}/api/tuple")).send().await.expect("old path");
    assert_eq!(r.status().as_u16(), 404, "the old public path is gone");
    let r = http.get(format!("{url}/gateway/tuple/overview")).send().await.expect("no bearer");
    assert_eq!(r.status().as_u16(), 401, "the overview demands the bearer");
    let r = http.get(format!("{url}/gateway/tuple/overview")).bearer_auth("secret").send().await.expect("bearer");
    assert_eq!(r.status().as_u16(), 200, "the bearer reads the overview");
    let v: serde_json::Value = r.json().await.expect("overview json");
    assert!(v.get("nodes").is_some(), "the overview shape is unchanged: {v}");

    ts.shutdown().await;
    agent.shutdown().await;
}

fn base64_encode(data: &[u8]) -> String {
    use base64::Engine as _;
    base64::engine::general_purpose::STANDARD.encode(data)
}
