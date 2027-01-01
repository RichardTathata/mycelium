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
    let id = resp["id"].as_str().expect("the id is a string").to_string();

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
    assert_eq!(resp["id"], id.as_str());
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
    let next_id = resp["next_id"].as_str().expect("next_id").to_string();
    assert_eq!(next_id, id.replace(".0", ".1"), "the same item, a hop further");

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
    assert_eq!(resp["id"], next_id.as_str());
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
    // (issue #1176) among them: another node's, since this one withdraws what it does not say.
    let _ = agent.kv().set("sys/tuple/elsewhere:1/gw/rivals/now", bytes::Bytes::from_static(b"1"));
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
        let of = |elsewhere: bool| nodes.iter().find(|n| (n["node_id"] == "elsewhere:1") == elsewhere).cloned().unwrap_or_default();
        if nodes_seen == 2
            && of(false)["role"] == "primary"
            && of(false)["stages"].as_array().is_some_and(|s| s.len() == 2)
        {
            assert_eq!(of(true)["rivals"], serde_json::json!({ "now": 1 }));
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(nodes_seen, 2, "/gateway/tuple/overview never aggregated the metrics keys");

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

/// A gateway node that is only a client of the space, with no primary anywhere: its URL and an HTTP client.
async fn client_gateway(ns: &str) -> (Arc<GossipAgent>, String, reqwest::Client) {
    let (port, http_port) = (mycelium::test_util::alloc_port(), mycelium::test_util::alloc_port());
    gateway(ns, port, http_port, TupleRole::Client).await
}

async fn gateway(ns: &str, port: u16, http_port: u16, role: TupleRole) -> (Arc<GossipAgent>, String, reqwest::Client) {
    let mut g = GossipConfig::default();
    g.bind_port = port;
    g.http_port = Some(http_port);
    let agent = Arc::new(GossipAgent::new(NodeId::new("127.0.0.1", port).unwrap(), g));
    let mut c = TupleConfig::default();
    c.namespace = Arc::from(ns);
    c.role = role;
    c.cap_refresh = Duration::from_millis(200);
    let companion = TupleSpace::new(Arc::clone(&agent), c).await.unwrap();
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

/// Every route that takes a payload takes one as large as a frame carries, and refuses a larger one itself, naming the
/// limit: the web server's own 2 MB bound used to answer first, with neither.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_payload_is_refused_at_the_frames_limit_and_not_before() {
    let (agent, url, http) = client_gateway("limit").await;
    type Body = fn(String) -> serde_json::Value;
    let routes: [(&str, Body); 3] = [
        ("put", |p| serde_json::json!({ "stage": "s", "payload_b64": p })),
        ("put", |p| serde_json::json!({ "stage": "s", "key": "k", "payload_b64": p })),
        ("complete", |p| serde_json::json!({ "id": format!("{:032x}.0", 1), "next_stage": "s", "next_payload_b64": p })),
    ];
    for (route, body) in routes {
        let post = |b: serde_json::Value| answer(http.post(format!("{url}/gateway/tuple/{route}")).json(&b));
        let (status, told) = post(body(base64_encode(&vec![0; mycelium::MAX_FRAME_BYTES]))).await;
        let error = told["error"].as_str().unwrap_or_default();
        assert_eq!(status, 413, "{route}: {told}");
        let limit: usize = error.rsplit(' ').next().unwrap().parse().expect("the error ends with the limit");
        assert!(limit > 10_000_000 && limit < mycelium::MAX_FRAME_BYTES, "{error}");
        // The largest passes the size checks, and only then is there no primary to take it.
        let (status, told) = post(body(base64_encode(&vec![0; limit]))).await;
        assert_eq!(status, 503, "{route}: {told}");
        let mut long = body(String::new());
        *long.get_mut(if route == "put" { "stage" } else { "next_stage" }).unwrap() = "n".repeat(65_536).into();
        let (status, told) = post(long).await;
        assert_eq!(status, 400, "{route}: {told}");
    }
    agent.shutdown().await;
}

/// What the node says of its store: an operator sees from here whether one is missing or whether something may be lost.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_overview_shows_how_the_store_stands() {
    let (port, http_port) = (mycelium::test_util::alloc_port(), mycelium::test_util::alloc_port());
    let (agent, url, http) = gateway("counters", port, http_port, TupleRole::Primary).await;
    let mut node = serde_json::Value::Null;
    for _ in 0..200 {
        let (_, overview) = answer(http.get(format!("{url}/gateway/tuple/overview"))).await;
        node = overview["nodes"][0].clone();
        if node["store"]["stand"] == "serving" {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(node["store"], serde_json::json!({ "stand": "serving", "held": 0, "waiting_for": 0, "lost_at": 0, "results_dropped": 0 }), "{node}");
    agent.shutdown().await;
}

/// A client of Mycelium 2.x sends a number. It is told what an id is now, and not that the item is unknown.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_id_of_another_form_is_refused_by_name() {
    let (port, http_port) = (mycelium::test_util::alloc_port(), mycelium::test_util::alloc_port());
    let (agent, url, http) = gateway("forms", port, http_port, TupleRole::Primary).await;
    let long = format!("{:033x}.0", 1);
    for id in [serde_json::json!(1_734_000_000_000_123_u64), serde_json::json!("17"), serde_json::json!(long), serde_json::json!(null)] {
        for (route, body) in [("ack", serde_json::json!({ "id": id })), ("complete", serde_json::json!({ "id": id, "next_stage": "t", "next_payload_b64": "" }))] {
            let (status, told) = answer(http.post(format!("{url}/gateway/tuple/{route}")).json(&body)).await;
            let error = told["error"].as_str().unwrap_or_default();
            assert_eq!(status, 400, "{route} {id}: {told}");
            assert!(error.contains("{32 hexadecimal digits}.{hop}"), "{told}");
            assert_eq!(error.contains("2.x"), id.is_number(), "{told}");
        }
    }
    let unknown = serde_json::json!({ "id": format!("{:032x}.0", 1) });
    assert_eq!(answer(http.post(format!("{url}/gateway/tuple/ack")).json(&unknown)).await.0, 404, "an id, and of no item");
    agent.shutdown().await;
}
