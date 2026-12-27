//! A federated call over two real gateways.

use crate::federation::client::{ClientError, FederationClient, GatewayEndpoint};
use crate::federation::edge::FederationEdge;
use crate::federation::gateway::Repeatability;
use crate::federation::{call::CallPolicy, DomainId, DomainPolicy, PartnerTrust, TrustBundle};
use crate::test_util::alloc_port;
use crate::{GossipAgent, GossipConfig, NodeId};
use ed25519_dalek::SigningKey;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

fn domain(name: &str) -> DomainId { DomainId::new(name).unwrap() }

fn key(seed: u8) -> SigningKey { SigningKey::from_bytes(&[seed; 32]) }

/// The partner's gateway, with a provider for `demo/work` that does what the call's text says.
async fn partner(http_port: u16, reached: Arc<AtomicUsize>) -> (Arc<GossipAgent>, crate::capability::CapabilityReg) {
    let edge = Arc::new(FederationEdge::new(
        domain("alpha.example"),
        key(8),
        ["demo/work"],
        DomainPolicy { domain: domain("alpha.example"), revision: 1, grants: vec![(domain("beta.example"), "demo/work".into())] },
        TrustBundle::trusting([(domain("beta.example"), key(7).verifying_key().to_bytes())]),
        CallPolicy::default(),
    ));
    let mut cfg = GossipConfig::default();
    cfg.bind_port = alloc_port();
    cfg.http_port = Some(http_port);
    let id = NodeId::new("127.0.0.1", cfg.bind_port).unwrap();
    let agent = Arc::new(GossipAgent::new(id, cfg).with_a2a().with_federation_edge(edge));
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
fn caller(gateways: &[(&str, u16)]) -> FederationClient {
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
        assert!(matches!(&r, Err(ClientError::Egress { .. })), "{r:?}");
    }
}
