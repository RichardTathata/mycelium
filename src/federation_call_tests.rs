//! A federated call over two real gateways: its slot, and what the partner's answer says about whether the call ran.

use crate::agent::evidence_journal::{read_evidence_journal, EvidenceJournal, EvidenceProfile};
use crate::federation::client::{ClientError, FederationClient, GatewayEndpoint};
use crate::federation::edge::FederationEdge;
use crate::federation::gateway::Repeatability;
use crate::federation::{call::CallPolicy, DomainId, DomainPolicy, PartnerTrust, TrustBundle};
use crate::test_util::alloc_port;
use crate::{AeEvidence, Execution, GossipAgent, GossipConfig, NodeId, RecordKind, ReferenceEvaluator, Rule};
use ed25519_dalek::SigningKey;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

fn domain(name: &str) -> DomainId { DomainId::new(name).unwrap() }

fn key(seed: u8) -> SigningKey { SigningKey::from_bytes(&[seed; 32]) }

/// The partner's side of the edge: `alpha.example`, which grants `export` to `beta.example`.
pub(crate) fn edge(export: &str) -> Arc<FederationEdge> {
    Arc::new(FederationEdge::new(
        domain("alpha.example"),
        key(8),
        [export],
        DomainPolicy { domain: domain("alpha.example"), revision: 1, grants: vec![(domain("beta.example"), export.into())] },
        TrustBundle::trusting([(domain("beta.example"), key(7).verifying_key().to_bytes())]),
        CallPolicy::default(),
    ))
}

/// The partner's gateway, with a provider for `demo/work` that does what the call's text says.
async fn partner(http_port: u16, reached: Arc<AtomicUsize>) -> (Arc<GossipAgent>, crate::capability::CapabilityReg) {
    let mut cfg = GossipConfig::default();
    cfg.bind_port = alloc_port();
    cfg.http_port = Some(http_port);
    let id = NodeId::new("127.0.0.1", cfg.bind_port).unwrap();
    let agent = Arc::new(GossipAgent::new(id, cfg).with_a2a().with_federation_edge(edge("demo/work")));
    agent.start().await.unwrap();
    let mut rx = agent.service().rpc_rx("skill.invoke");
    let serving = Arc::clone(&agent);
    tokio::spawn(async move {
        while let Some(req) = rx.recv().await {
            reached.fetch_add(1, Ordering::SeqCst);
            let refusal = |reason: &str| serde_json::json!({ "error": reason, "reason": reason, "data": { "reason": reason } }).to_string();
            let reply = match &req.payload()[..] {
                b"never answer" => continue,
                b"stop it" => refusal("cancelled"),
                b"refuse" => refusal("not_admitted"),
                _ => "done".to_string(),
            };
            serving.service().rpc_respond(&req, reply.into_bytes());
        }
    });
    let ad = agent.capabilities().advertise_capability(crate::Capability::new("demo", "work"), Duration::from_secs(30));
    let ad_key = format!("cap/{}/demo/work", agent.node_id());
    for _ in 0..500 {
        if agent.kv().get(&ad_key).is_some() { break; }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    (agent, ad)
}

/// The caller's client, over the gateways named, with one slot at each.
pub(crate) fn caller(gateways: &[(&str, u16)]) -> FederationClient {
    let endpoints = gateways.iter().map(|(id, port)| GatewayEndpoint { id: (*id).into(), base_url: format!("http://127.0.0.1:{port}") }).collect();
    let trust = PartnerTrust::new(domain("alpha.example"), key(8).verifying_key().to_bytes());
    FederationClient::new(domain("beta.example"), "svc/billing", key(7), trust, endpoints, 1, Duration::from_secs(30)).unwrap()
}

/// **A call gives its slot back however it ends**: refused by the egress policy, or left by a caller that stopped waiting.
#[tokio::test]
async fn a_call_gives_its_slot_back_however_it_ends() {
    let port = alloc_port();
    let (alpha, _ad) = partner(port, Arc::default()).await;
    let client = Arc::new(caller(&[("gw", port)]));
    client.connect().await.unwrap();
    let left = tokio::time::timeout(Duration::from_millis(300), client.call("demo/work", "never answer", Repeatability::AtMostOnce)).await;
    let after = client.call("demo/work", "work", Repeatability::AtMostOnce).await;
    let mut cfg = GossipConfig::default();
    cfg.bind_port = alloc_port();
    cfg.egress.allow_hosts = vec!["partner.example".into()];
    let _policy = GossipAgent::new(NodeId::new("127.0.0.1", cfg.bind_port).unwrap(), cfg).with_federation_clients([Arc::clone(&client)]);
    let mut refused = Vec::new();
    for _ in 0..2 {
        refused.push(client.call("demo/work", "work", Repeatability::Repeatable).await);
    }
    alpha.shutdown().await;
    assert!(left.is_err(), "the caller stopped waiting: {left:?}");
    assert_eq!(after.as_deref(), Ok("done"), "the call after it finds a slot");
    for r in refused {
        assert!(matches!(&r, Err(ClientError::Egress { attempted_via, .. }) if attempted_via == &["gw"]), "{r:?}");
    }
}

/// **Two real gateways: what the partner does not know reaches the caller as unknown**, in the answer and in the evidence.
/// The partner's provider does not answer in time, or stops a call that was already running; a refusal is still one.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_partners_unknown_outcome_arrives_as_unknown() {
    let (partner_http, http) = (alloc_port(), alloc_port());
    let reached = Arc::new(AtomicUsize::new(0));
    let (alpha, _ad) = partner(partner_http, Arc::clone(&reached)).await;
    crate::agent::a2a::TEST_SEND_TIMEOUT_MS.pin().insert(alpha.node_id().to_string(), 400);

    let client = Arc::new(caller(&[("gw", partner_http)]));
    client.connect().await.expect("the catalogue");
    let dir = std::env::temp_dir().join(format!("federation-unknown-{http}"));
    let _ = std::fs::remove_dir_all(&dir);
    let mut cfg = GossipConfig::default();
    cfg.bind_port = alloc_port();
    cfg.http_port = Some(http);
    cfg.tls = Some({
        let mut tls = crate::TlsConfig::default();
        tls.auto_cert_dir = dir.join("certs");
        tls
    });
    let id = NodeId::new("127.0.0.1", cfg.bind_port).unwrap();
    let beta = GossipAgent::new(id, cfg).with_federation_clients([client]);
    let journal = dir.join("evidence.log");
    beta.with_evidence_journal(EvidenceJournal::open(&journal, EvidenceProfile::Strict).unwrap());
    let resource = "export:demo/work@alpha.example";
    beta.with_action_evaluator(Arc::new(
        ReferenceEvaluator::new("rev-1").with_catalogue("cat", "1").map_action("federation.call", resource)
            .allow(Rule::new("*", "federation.call", resource)),
    ));
    beta.start().await.unwrap();

    let mut answered = Vec::new();
    for text in ["work", "never answer", "stop it", "refuse"] {
        let r = reqwest::Client::new()
            .post(format!("http://127.0.0.1:{http}/gateway/federation/call"))
            .timeout(Duration::from_secs(20))
            .json(&serde_json::json!({ "domain": "alpha.example", "export": "demo/work", "text": text }))
            .send().await.unwrap();
        let body: serde_json::Value = r.json().await.unwrap();
        answered.push((text, body["delivery"].as_str().unwrap_or("?").to_string(), body));
    }
    let recorded: Vec<Execution> = read_evidence_journal(&journal).unwrap().iter()
        .map(|b| serde_json::from_slice::<AeEvidence>(b).unwrap())
        .filter(|e| e.kind == RecordKind::Execution).map(|e| e.execution).collect();
    beta.shutdown().await;
    alpha.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);

    assert_eq!(reached.load(Ordering::SeqCst), 4, "every call reached the partner's provider: {answered:?}");
    let got: Vec<(&str, &str, Execution)> = answered.iter().zip(&recorded).map(|((t, d, _), e)| (*t, d.as_str(), *e)).collect();
    assert_eq!(got, [
        ("work", "completed", Execution::Completed),
        ("never answer", "unknown", Execution::Unknown),
        ("stop it", "unknown", Execution::Unknown),
        ("refuse", "refused", Execution::Failed),
    ], "{answered:#?}");
}

/// **A refusal says nothing about the gateway before it.** A repeatable call that failed over from a silent gateway is unknown,
/// whatever the second one answers; a first gateway's refusal is one.
#[tokio::test]
async fn a_refusal_after_a_silent_gateway_is_unknown() {
    let port = alloc_port();
    let (alpha, _ad) = partner(port, Arc::default()).await;
    let one = caller(&[("gw", port)]);
    let two = caller(&[("silent", alloc_port()), ("gw", port)]);
    one.connect().await.unwrap();
    two.connect().await.unwrap();
    let first = one.call("demo/work", "refuse", Repeatability::Repeatable).await;
    let second = two.call("demo/work", "refuse", Repeatability::Repeatable).await;
    let answered = two.call("demo/work", "work", Repeatability::Repeatable).await;
    alpha.shutdown().await;
    assert!(matches!(&first, Err(ClientError::Refused { code: Some(-32003), .. })), "{first:?}");
    assert!(matches!(&second, Err(ClientError::OutcomeUnknown { code: Some(-32003), attempted_via, .. }) if attempted_via == &["silent", "gw"]), "{second:?}");
    assert_eq!(answered.as_deref(), Ok("done"));
}

/// **A status is a refusal only where the edge says so itself.** A proxy before the partner's gateway passes the call on, and
/// answers a status of its own: the call ran. The edge's own refusal, of a caller it does not trust, is one.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_proxys_status_is_no_refusal() {
    use axum::{body::Bytes, extract::Request, response::IntoResponse};
    let port = alloc_port();
    let reached = Arc::new(AtomicUsize::new(0));
    let (alpha, _ad) = partner(port, Arc::clone(&reached)).await;
    let mut got = Vec::new();
    for (status, body) in [(403u16, "blocked"), (413, ""), (429, r#"{"error":"slow down","reason":"rate_limited"}"#), (502, ""), (504, "")] {
        let app = axum::Router::new().fallback(move |request: Request| async move {
            let (parts, incoming) = request.into_parts();
            let incoming: Bytes = axum::body::to_bytes(incoming, usize::MAX).await.unwrap();
            let up = reqwest::Client::new().request(parts.method, format!("http://127.0.0.1:{port}{}", parts.uri)).headers(parts.headers).body(incoming);
            let answer = up.send().await.unwrap().bytes().await.unwrap();
            if parts.uri.path() == "/a2a" {
                return (axum::http::StatusCode::from_u16(status).unwrap(), body).into_response();
            }
            answer.into_response()
        });
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let client = caller(&[("proxy", listener.local_addr().unwrap().port())]);
        let serving = tokio::spawn(async move { axum::serve(listener, app).await });
        client.connect().await.unwrap();
        got.push((status, client.call("demo/work", "work", Repeatability::AtMostOnce).await));
        serving.abort();
    }
    // A caller whose key the partner does not trust.
    let trust = PartnerTrust::new(domain("alpha.example"), key(8).verifying_key().to_bytes());
    let endpoint = GatewayEndpoint { id: "gw".into(), base_url: format!("http://127.0.0.1:{port}") };
    let stranger = FederationClient::new(domain("beta.example"), "svc", key(9), trust, vec![endpoint], 1, Duration::from_secs(30)).unwrap();
    let refused = stranger.connect().await;
    alpha.shutdown().await;
    assert_eq!(reached.load(Ordering::SeqCst), got.len(), "every call ran");
    for (status, answer) in got {
        assert!(matches!(&answer, Err(ClientError::OutcomeUnknown { status: s, .. }) if *s == status), "{status}: {answer:?}");
    }
    assert!(matches!(&refused, Err(ClientError::Refused { status: 401, .. })), "{refused:?}");
}

/// **An egress refusal after a failover names the gateway that went silent.**
#[tokio::test]
async fn an_egress_refusal_after_a_failover_names_the_gateway_before_it() {
    let port = alloc_port();
    let (alpha, _ad) = partner(port, Arc::default()).await;
    let trust = PartnerTrust::new(domain("alpha.example"), key(8).verifying_key().to_bytes());
    let endpoints = vec![
        GatewayEndpoint { id: "silent".into(), base_url: format!("http://127.0.0.1:{}", alloc_port()) },
        GatewayEndpoint { id: "gw".into(), base_url: format!("http://localhost:{port}") },
    ];
    let client = Arc::new(FederationClient::new(domain("beta.example"), "svc", key(7), trust, endpoints, 1, Duration::from_secs(30)).unwrap());
    client.connect().await.unwrap();
    let mut cfg = GossipConfig::default();
    cfg.bind_port = alloc_port();
    cfg.egress.allow_hosts = vec!["127.0.0.1".into()];
    let _policy = GossipAgent::new(NodeId::new("127.0.0.1", cfg.bind_port).unwrap(), cfg).with_federation_clients([Arc::clone(&client)]);
    let refused = client.call("demo/work", "work", Repeatability::Repeatable).await;
    alpha.shutdown().await;
    assert!(matches!(&refused, Err(ClientError::Egress { gateway, attempted_via, .. }) if gateway == "gw" && attempted_via == &["silent", "gw"]), "{refused:?}");
}

/// **What this domain's own gateway refuses before it sends says so at every door**: no bearer, a wrong one, a body it cannot read, a field
/// that is missing, a partner it has no client for, one it has not met. Nothing reaches the partner. Once a request may have gone out, no
/// answer says it. Seen failing first: `sent` was missing, and an SDK read each as *the call may have run*.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_refusal_before_anything_is_sent_says_so() {
    let (partner_http, http) = (alloc_port(), alloc_port());
    let reached = Arc::new(AtomicUsize::new(0));
    let (alpha, _ad) = partner(partner_http, Arc::clone(&reached)).await;
    let mut cfg = GossipConfig::default();
    cfg.bind_port = alloc_port();
    cfg.http_port = Some(http);
    #[cfg(feature = "compliance")]
    {
        cfg.gateway_named_tokens = vec![crate::config::GatewayNamedToken::new("reader", "reads", vec!["federation:read".into()])];
    }
    cfg.gateway_auth_token = Some("s3cret".into());
    let id = NodeId::new("127.0.0.1", cfg.bind_port).unwrap();
    let client = Arc::new(caller(&[("gw", partner_http)]));
    let beta = GossipAgent::new(id, cfg).with_federation_clients([client]);
    beta.start().await.unwrap();
    let http_client = reqwest::Client::new();
    let post = |route: &str, bearer: Option<&'static str>, body: &'static str| {
        let mut r = http_client.post(format!("http://127.0.0.1:{http}/gateway/federation/{route}")).header("content-type", "application/json").body(body);
        if let Some(b) = bearer { r = r.bearer_auth(b); }
        async move {
            let r = r.send().await.unwrap();
            (r.status().as_u16(), r.json::<serde_json::Value>().await.unwrap())
        }
    };
    let good = r#"{"domain":"alpha.example","export":"demo/work","text":"work"}"#;
    let mut refused = Vec::new();
    for (what, route, bearer, body, status) in [
        ("no bearer", "call", None, good, 401),
        ("a wrong bearer", "call", Some("no"), good, 401),
        #[cfg(feature = "compliance")]
        ("no scope", "call", Some("reads"), good, 403),
        ("no JSON", "call", Some("s3cret"), "{", 400),
        ("no export", "call", Some("s3cret"), r#"{"domain":"alpha.example"}"#, 400),
        ("no domain id", "call", Some("s3cret"), r#"{"domain":"a b","export":"x"}"#, 400),
        ("no such partner", "call", Some("s3cret"), r#"{"domain":"other.example","export":"x"}"#, 404),
        ("not connected", "call", Some("s3cret"), good, 409),
        ("connect: no bearer", "connect", None, good, 401),
        ("connect: no JSON", "connect", Some("s3cret"), "{", 400),
        ("connect: no domain", "connect", Some("s3cret"), "{}", 400),
        ("connect: no such partner", "connect", Some("s3cret"), r#"{"domain":"other.example"}"#, 404),
    ] {
        refused.push((what, status, post(route, bearer, body).await));
    }
    let before = reached.load(Ordering::SeqCst);
    let connected = post("connect", Some("s3cret"), good).await;
    let ran = post("call", Some("s3cret"), good).await;
    let elsewhere = http_client.get(format!("http://127.0.0.1:{http}/gateway/kv/keys")).send().await.unwrap().json::<serde_json::Value>().await.unwrap();
    beta.shutdown().await;
    alpha.shutdown().await;
    for (what, status, (got, body)) in &refused {
        assert_eq!((got, &body["sent"], &body["delivery"]), (status, &serde_json::json!(false), &serde_json::json!("none")), "{what}: {body}");
        assert!(body["error"].is_string(), "{what}: {body}");
    }
    assert_eq!(before, 0, "nothing reached the partner");
    assert_eq!((connected.0, ran.0, &ran.1["sent"]), (200, 200, &serde_json::json!(true)), "{connected:?} {ran:?}");
    assert!(elsewhere.get("sent").is_none(), "only a federated call's refusal speaks of sending: {elsewhere}");
}

/// **A catalogue request that went out is never answered as one that did not.** The first gateway is silent or not permitted, and the next
/// one is refused here. Seen failing first: an endpoint the policy does not permit hid a silent one, and the answer said that nothing was sent.
#[tokio::test]
async fn a_connect_that_asked_a_silent_gateway_does_not_say_nothing_was_sent() {
    async fn said(e: &ClientError) -> serde_json::Value {
        let body = crate::agent::call_refusal(e).into_body();
        serde_json::from_slice(&axum::body::to_bytes(body, usize::MAX).await.unwrap()).unwrap()
    }
    let port = alloc_port();
    let endpoints = |ids: &[&str]| ids.iter().map(|id| GatewayEndpoint {
        id: (*id).into(),
        base_url: format!("http://{}:{port}", if *id == "barred" { "localhost" } else { "127.0.0.1" }),
    }).collect::<Vec<_>>();
    let trust = || PartnerTrust::new(domain("alpha.example"), key(8).verifying_key().to_bytes());
    let mut answers = Vec::new();
    for ids in [&["barred"][..], &["barred", "silent"], &["silent", "barred"]] {
        let client = Arc::new(FederationClient::new(domain("beta.example"), "svc/billing", key(7), trust(), endpoints(ids), 1, Duration::from_secs(5)).unwrap());
        let mut cfg = GossipConfig::default();
        cfg.bind_port = alloc_port();
        cfg.egress.allow_hosts = vec!["127.0.0.1".into()];
        let _policy = GossipAgent::new(NodeId::new("127.0.0.1", cfg.bind_port).unwrap(), cfg).with_federation_clients([Arc::clone(&client)]);
        let body = said(&client.connect().await.unwrap_err()).await;
        answers.push((ids.join(","), body["sent"].clone(), body["attempted_via"].clone()));
    }
    let want = |ids: &str, sent: bool, tried: &str| (ids.to_string(), serde_json::json!(sent), serde_json::json!([tried]));
    assert_eq!(answers, [want("barred", false, "barred"), want("barred,silent", true, "silent"), want("silent,barred", true, "silent")]);
}
