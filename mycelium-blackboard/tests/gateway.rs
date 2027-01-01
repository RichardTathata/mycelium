//! WS-G / G3 · Phase 4 (Gate G-G3.4): the post → read → claim → ack lifecycle, and the competitive
//! claim race, driven across the HTTP gateway — the path the Python/TS SDKs use over the wire.

#![cfg(feature = "gateway")]

use mycelium::{GossipAgent, GossipConfig, NodeId};
use mycelium_blackboard::{Blackboard, BoardConfig, BoardRole};
use std::sync::Arc;
use std::time::Duration;

fn b64(data: &[u8]) -> String {
    use base64::Engine as _;
    base64::engine::general_purpose::STANDARD.encode(data)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn gateway_claim_lifecycle_and_race() {
    // Bind-verified, process-unique loopback ports (retires the free_port TOCTOU flake class).
    let base = mycelium::test_util::alloc_port();
    let http_port = mycelium::test_util::alloc_port();

    let mut cfg = GossipConfig::default();
    cfg.bind_port = base;
    cfg.http_port = Some(http_port);
    cfg.health_check_max_jitter_ms = 50;
    let agent = Arc::new(GossipAgent::new(NodeId::new("127.0.0.1", base).unwrap(), cfg));

    let bb = Blackboard::new(
        Arc::clone(&agent),
        {
            let mut board = BoardConfig::default();
            board.namespace = Arc::from("gw");
            board.role = BoardRole::Primary;
            board.cap_refresh = Duration::from_millis(200);
            board
        },
    )
    .await
    .unwrap();
    agent.with_http_routes(Arc::clone(&bb).http_router());
    agent.start().await.unwrap();

    let url = format!("http://127.0.0.1:{http_port}");
    let http = reqwest::Client::new();
    for _ in 0..100 {
        if http.get(format!("{url}/health")).send().await.is_ok() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    // post → id.
    let resp: serde_json::Value = http
        .post(format!("{url}/gateway/bb/post"))
        .json(&serde_json::json!({ "ns": "gw", "attributes": { "kind": "surplus", "feeder": "4" }, "payload_b64": b64(b"3.2 kWh") }))
        .send().await.unwrap().json().await.unwrap();
    let id = resp["id"].as_str().expect("the id is a string").to_string();

    // read → the fact is visible (non-destructive).
    let resp: serde_json::Value = http
        .post(format!("{url}/gateway/bb/read"))
        .json(&serde_json::json!({ "ns": "gw", "eq": { "kind": "surplus" } }))
        .send().await.unwrap().json().await.unwrap();
    assert_eq!(resp["facts"].as_array().map(|a| a.len()), Some(1));

    // claim → wins; second claim → empty (the competitive race).
    let c1: serde_json::Value = http
        .post(format!("{url}/gateway/bb/claim"))
        .json(&serde_json::json!({ "ns": "gw", "eq": { "kind": "surplus" } }))
        .send().await.unwrap().json().await.unwrap();
    assert_eq!(c1["claimed"], serde_json::json!(true));
    assert_eq!(c1["fact"]["id"], id.as_str());
    assert_eq!(c1["fact"]["payload_b64"].as_str(), Some(b64(b"3.2 kWh").as_str()));

    let c2: serde_json::Value = http
        .post(format!("{url}/gateway/bb/claim"))
        .json(&serde_json::json!({ "ns": "gw", "eq": { "kind": "surplus" } }))
        .send().await.unwrap().json().await.unwrap();
    assert_eq!(c2["claimed"], serde_json::json!(false), "the second claimer gets nothing");

    // depth → 1 in-flight.
    let d: serde_json::Value = http.get(format!("{url}/gateway/bb/depth?ns=gw")).send().await.unwrap().json().await.unwrap();
    assert_eq!(d["inflight"].as_u64(), Some(1));

    // ack → terminal; claim now empty.
    let a = http.post(format!("{url}/gateway/bb/ack")).json(&serde_json::json!({ "ns": "gw", "id": c1["claim"] })).send().await.unwrap();
    assert!(a.status().is_success());
    let c3: serde_json::Value = http
        .post(format!("{url}/gateway/bb/claim"))
        .json(&serde_json::json!({ "ns": "gw", "eq": { "kind": "surplus" } }))
        .send().await.unwrap().json().await.unwrap();
    assert_eq!(c3["claimed"], serde_json::json!(false), "an acked fact does not re-serve");

    // double ack → 404.
    let dup = http.post(format!("{url}/gateway/bb/ack")).json(&serde_json::json!({ "ns": "gw", "id": c1["claim"] })).send().await.unwrap();
    assert_eq!(dup.status().as_u16(), 404);

    // wrong namespace → 400.
    let bad = http.post(format!("{url}/gateway/bb/ack")).json(&serde_json::json!({ "ns": "other", "id": 1 })).send().await.unwrap();
    assert_eq!(bad.status().as_u16(), 400);

    bb.shutdown().await;
    agent.shutdown().await;
}

/// A gateway node that is only a client of the board, with no primary anywhere: its URL and an HTTP client.
async fn client_gateway(ns: &str) -> (Arc<GossipAgent>, String, reqwest::Client) {
    let (port, http_port) = (mycelium::test_util::alloc_port(), mycelium::test_util::alloc_port());
    let mut g = GossipConfig::default();
    g.bind_port = port;
    g.http_port = Some(http_port);
    let agent = Arc::new(GossipAgent::new(NodeId::new("127.0.0.1", port).unwrap(), g));
    let mut c = BoardConfig::default();
    c.namespace = Arc::from(ns);
    c.role = BoardRole::Client;
    c.cap_refresh = Duration::from_millis(200);
    let companion = Blackboard::new(Arc::clone(&agent), c).await.unwrap();
    agent.with_http_routes(companion.http_router());
    agent.start().await.unwrap();
    let (url, http) = (format!("http://127.0.0.1:{http_port}"), reqwest::Client::new());
    for _ in 0..100 {
        if http.get(format!("{url}/health")).send().await.is_ok() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    (agent, url, http)
}

async fn answer(r: reqwest::RequestBuilder) -> (u16, serde_json::Value) {
    let r = r.send().await.unwrap();
    let status = r.status().as_u16();
    let text = r.text().await.unwrap();
    (status, serde_json::from_str(&text).unwrap_or(serde_json::Value::String(text)))
}

/// A post takes a payload as large as a frame carries, and refuses a larger one itself, naming the limit: the web
/// server's own 2 MB bound used to answer first, with neither.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_fact_is_refused_at_the_frames_limit_and_not_before() {
    let (agent, url, http) = client_gateway("limit").await;
    let post = |attributes: serde_json::Value, payload: usize| {
        let body = serde_json::json!({ "attributes": attributes, "payload_b64": b64(&vec![0; payload]) });
        answer(http.post(format!("{url}/gateway/bb/post")).json(&body))
    };
    let kind = || serde_json::json!({ "kind": "surplus" });
    let (status, told) = post(kind(), mycelium::MAX_FRAME_BYTES).await;
    let error = told["error"].as_str().unwrap_or_default();
    assert_eq!(status, 413, "{told}");
    let limit: usize = error.rsplit(' ').next().unwrap().parse().expect("the error ends with the limit");
    assert!(limit > 10_000_000 && limit < mycelium::MAX_FRAME_BYTES, "{error}");
    let size: usize = error.split(' ').find_map(|w| w.parse().ok()).expect("the error gives the size");
    // The largest passes the size checks, and only then is there no primary to take it.
    let (status, told) = post(kind(), limit - (size - mycelium::MAX_FRAME_BYTES)).await;
    assert_eq!(status, 503, "{told}");
    let (status, told) = post(serde_json::json!({ "kind": "n".repeat(65_536) }), 0).await;
    assert_eq!(status, 400, "{told}");
    agent.shutdown().await;
}

/// A client of Mycelium 2.x sends a number. It is told what to send, and not that the fact is unknown; and so is one that
/// sends the id of a fact it has only read.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_fact_id_of_another_form_is_refused_by_name() {
    let (agent, url, http) = client_gateway("forms").await;
    let long = format!("{:033x}", 1);
    let of_the_fact = format!("{:032x}", 1); // what every reader knows
    for id in [serde_json::json!(17), serde_json::json!("17"), serde_json::json!(long), serde_json::json!(of_the_fact), serde_json::json!(null)] {
        for route in ["ack", "release"] {
            let (status, told) = answer(http.post(format!("{url}/gateway/bb/{route}")).json(&serde_json::json!({ "id": id }))).await;
            let error = told["error"].as_str().unwrap_or_default();
            assert_eq!(status, 400, "{route} {id}: {told}");
            assert!(error.contains("{32 hexadecimal digits}.{number}"), "{told}");
            assert_eq!(error.contains("2.x"), id.is_number(), "{told}");
        }
    }
    agent.shutdown().await;
}
