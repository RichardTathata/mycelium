//! **A token's principal counts only from the gateway that checked the token**: at a provider that decides by names, at a loop of
//! one's own, and what a gateway is told whose `gateway_identity_issuer` is another node's id.

use super::action_evaluator::{ReferenceEvaluator, Rule};
use super::gateway_caller::{self, CallerError, TOKEN_OF_ANOTHER_GATEWAY};
use super::rpc::Said;
use super::GossipAgent;
use crate::config::{GossipConfig, TlsConfig};
use crate::node_id::NodeId;
use crate::signal::signal_kind::MCP_INVOKE;
use crate::test_util::alloc_port;
use bytes::Bytes;
use serde_json::{json, Value};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

pub(super) const MINE: &str = "depot.read";

/// A gateway, another member, and a provider that lets the gateway's token `ops` use the tool `greet` and nobody else anything.
pub(super) struct Fleet {
    pub(super) gateway:  Arc<GossipAgent>,
    pub(super) member:   Arc<GossipAgent>,
    pub(super) provider: Arc<GossipAgent>,
    pub(super) ran:      Arc<AtomicUsize>,
    dir:      std::path::PathBuf,
}

impl Fleet {
    async fn up(tag: &str) -> Self {
        // Both named as gateways, so that what is refused here is refused for the token alone.
        Self::up_with(tag, true, |ids| Some(ids[..2].to_vec())).await
    }

    /// `gateways`: what the provider is given, from the ids of the gateway, the member and the provider. `enforce`: provider enforcement.
    pub(super) async fn up_with(tag: &str, enforce: bool, gateways: impl Fn(&[NodeId]) -> Option<Vec<NodeId>>) -> Self {
        let dir = std::env::temp_dir().join(format!("myc-token-gateway-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let ids: Vec<NodeId> = (0..3).map(|_| NodeId::new("127.0.0.1", alloc_port()).unwrap()).collect();
        let ran = Arc::new(AtomicUsize::new(0));
        let mut up = Vec::new();
        for (i, id) in ids.iter().enumerate() {
            let mut cfg = GossipConfig::default();
            cfg.bind_port = id.to_socket_addr().port();
            cfg.bootstrap_peers = ids[..i].to_vec();
            cfg.tls = Some({
                let mut tls = TlsConfig::default();
                tls.auto_cert_dir = dir.clone();
                tls
            });
            if i == 2 { cfg.gateways = gateways(&ids); }
            let a = Arc::new(GossipAgent::new(id.clone(), cfg));
            if i == 2 {
                let (ops, tool) = (gateway_caller::named_token_principal(ids[0].as_str(), "ops"), format!("tool:greet@{id}"));
                a.with_action_evaluator(Arc::new(
                    ReferenceEvaluator::new("rev-1").with_catalogue("cat-1", "1").map_action("tools/call", "*")
                        .allow(Rule::new(ops, "tools/call", tool.clone()))
                        .allow(Rule::new("token:fleet/ops", "tools/call", tool)),
                ));
                if enforce { a.with_provider_enforcement(); }
            }
            a.start().await.unwrap();
            up.push(a);
        }
        let (provider, member, gateway) = (up.pop().expect("three"), up.pop().expect("three"), up.pop().expect("three"));
        let count = Arc::clone(&ran);
        std::mem::forget(provider.mcp().register_mcp_tool("greet", json!({"type": "object"}), move |_| {
            let count = Arc::clone(&count);
            async move {
                count.fetch_add(1, Ordering::SeqCst);
                Ok(json!("hello"))
            }
        }));
        // A loop of the application's own, which answers with whom the library says it has.
        let (p, mut rx) = (Arc::clone(&provider), provider.service().rpc_rx(MINE));
        tokio::spawn(async move {
            while let Some(req) = rx.recv().await {
                let who = p.request_principal(&req).map(|who| who.name()).unwrap_or_else(|e| e.to_string());
                p.service().rpc_respond(&req, who.into_bytes());
            }
        });
        for _ in 0..600 {
            if ids[..2].iter().all(|n| !provider.task_ctx.trusted_keys(n).is_empty()) && [&gateway, &member].iter().all(|a| a.peers().contains(&ids[2])) { break; }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert!(ids[..2].iter().all(|n| !provider.task_ctx.trusted_keys(n).is_empty()), "the provider knows both keys");
        Self { gateway, member, provider, ran, dir }
    }

    /// `from` frames a call as `principal`'s, as a gateway does, and sends it to the provider.
    pub(super) async fn call(&self, from: &GossipAgent, principal: &str, kind: &str) -> String {
        let payload = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": "greet", "arguments": {}}}).to_string();
        let framed = gateway_caller::frame_with_context(&from.task_ctx, self.provider.node_id(), kind, principal, &["mcp:invoke".into()], Bytes::from(payload)).unwrap();
        let answer = super::rpc::rpc_call_framed(&from.task_ctx, self.provider.node_id().clone(), Arc::from(kind), framed, Duration::from_secs(10)).await.said();
        String::from_utf8(answer.expect("an answer").to_vec()).unwrap()
    }

    pub(super) async fn down(self) {
        for a in [&self.gateway, &self.member, &self.provider] { a.shutdown().await; }
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// **A member cannot use another gateway's token by naming it.** The provider lets the gateway's token `ops` use a tool. A call the gateway
/// sends for it runs; the same call from another member, signed with that member's own good key, is refused by name and nothing runs; and the
/// application's own loop never sees it. An issuer that is a name, and an OIDC user, come from any member, as before: the ledger says so.
/// Seen failing first: the member's call ran, and the loop was told that the gateway's token had called.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_token_of_one_gateway_counts_from_no_other_node() {
    let f = Fleet::up("member").await;
    let ops = gateway_caller::named_token_principal(f.gateway.node_id().as_str(), "ops");
    let honest = f.call(&f.gateway, &ops, MCP_INVOKE).await;
    let ran_honest = f.ran.load(Ordering::SeqCst);
    let forged = f.call(&f.member, &ops, MCP_INVOKE).await;
    let ran_forged = f.ran.load(Ordering::SeqCst) - ran_honest;
    let mine = (f.call(&f.gateway, &ops, MINE).await, f.call(&f.member, &ops, MINE).await);
    let of_its_own = f.call(&f.member, &gateway_caller::named_token_principal(f.member.node_id().as_str(), "ops"), MINE).await;
    let mut others = Vec::new();
    for who in ["token:fleet/ops", "oidc:https://idp.example/alice"] { others.push(f.call(&f.member, who, MINE).await); }
    let member = f.member.node_id().to_string();
    let counted = (f.provider.task_ctx.unnamed_gateways.other_tokens(), f.provider.task_ctx.unnamed_gateways.to_json());
    f.down().await;
    assert!(honest.contains("hello") && ran_honest == 1, "plant: {honest}");
    assert_eq!(ran_forged, 0, "RAN: for a member that named the gateway's token: {forged}");
    let v: Value = serde_json::from_str(&forged).unwrap();
    assert_eq!((v["error"]["code"].as_i64(), v["error"]["data"]["reason"].as_str()), (Some(-32022), Some(TOKEN_OF_ANOTHER_GATEWAY)), "{forged}");
    #[cfg(feature = "compliance")]
    assert_eq!(super::http::pre_execution_refusal(forged.as_bytes()).as_deref(), Some(TOKEN_OF_ANOTHER_GATEWAY), "a grant shown with it is given back");
    assert_eq!(mine.0, ops, "plant");
    assert!(mine.1.contains(TOKEN_OF_ANOTHER_GATEWAY) && mine.1.contains(&member), "TAKEN by the application's loop: {}", mine.1);
    assert_eq!(of_its_own, format!("token:{member}/ops"), "a member may check tokens of its own");
    assert_eq!(counted, (json!({&member: 2}), json!({"refused": {}, "taken": {}})), "counted by its sender");
    assert_eq!(others, ["token:fleet/ops", "oidc:https://idp.example/alice"]);
}

/// **Which part of a principal names the node, and that the refusal comes before the envelope counts as used.** The first part up to a
/// slash decides, whatever the token's own name holds; in plaintext too.
#[tokio::test]
async fn the_node_is_read_from_the_principals_first_part() {
    let port = alloc_port();
    let mut cfg = GossipConfig::default();
    cfg.bind_port = port;
    let me = NodeId::new("127.0.0.1", port).unwrap();
    let a = GossipAgent::new(me.clone(), cfg);
    let read = |principal: &str| {
        let framed = gateway_caller::frame_with_context(&a.task_ctx, &me, "k", principal, &[], Bytes::new()).unwrap();
        let mut buf = bytes::BytesMut::new();
        bytes::BufMut::put_u64_le(&mut buf, 42);
        bytes::BufMut::put(&mut buf, framed);
        let req = crate::RpcRequest::from(crate::signal::Signal {
            kind: Arc::from("k"), scope: crate::signal::SignalScope::Individual(me.clone()), payload: buf.freeze(), sender: me.clone(), nonce: 7, process: 0, named: 0, straight: true,
        });
        // Twice: refused both times for the same reason, and never as a repeat.
        [0, 1].map(|_| gateway_caller::verify_received(&a.task_ctx, &req).map(|_| ()).map_err(|e| (e.code(), e.unanswered())))
    };
    let other = "10.0.0.9:8080";
    for taken in [format!("token:{me}/ops"), format!("token:{me}/legacy"), format!("token:{me}/a/{other}"), "token:fleet/ops".into(), format!("token:fleet/{other}/x"),
                  "anonymous".into(), format!("node:{me}"), format!("federation:bank.example/{other}")] {
        assert_eq!(read(&taken), [Ok(()), Ok(())], "{taken}");
    }
    for refused in [format!("token:{other}/ops"), format!("token:{other}/#0"), format!("token:{other}/{me}/ops"), format!("token:{other}"), "token:[2001:db8::1]:8080/ops".into()] {
        assert_eq!(read(&refused), [Err((TOKEN_OF_ANOTHER_GATEWAY, false)); 2], "TAKEN: {refused}");
    }
}

/// **A gateway whose `gateway_identity_issuer` is another node's id hears of it before its first call**: at its start and from `mycelium
/// doctor`. A name, its own id, and a node without a gateway are no mistake.
#[test]
fn a_gateway_with_another_nodes_id_as_its_issuer_is_told() {
    let me = NodeId::new("10.0.0.1", 7946).unwrap();
    let said = |http: Option<u16>, issuer: Option<&str>| {
        let mut cfg = GossipConfig::default();
        cfg.http_port = http;
        cfg.gateway_identity_issuer = issuer.map(str::to_string);
        gateway_caller::issuer_of_another_node(&cfg, &me)
    };
    let why = said(Some(8300), Some("10.0.0.2:7946")).expect("SILENT");
    assert!(why.contains("10.0.0.2:7946") && why.contains(TOKEN_OF_ANOTHER_GATEWAY) && why.contains("gateway_identity_issuer"), "{why}");
    for fine in [said(Some(8300), None), said(Some(8300), Some("riverside")), said(Some(8300), Some("10.0.0.1:7946")), said(None, Some("10.0.0.2:7946"))] {
        assert_eq!(fine, None);
    }
    let file = std::env::temp_dir().join(format!("myc-issuer-{}.toml", std::process::id()));
    std::fs::write(&file, "bind_address = \"127.0.0.1\"\nbind_port = 7946\nhttp_port = 8300\ngateway_identity_issuer = \"127.0.0.1:7947\"\n").unwrap();
    let doctor = crate::doctor::run(Some(&file));
    let _ = std::fs::remove_file(&file);
    assert!(doctor.warnings.iter().any(|w| w.contains(TOKEN_OF_ANOTHER_GATEWAY)), "{:?}", doctor.warnings);
    let says = CallerError::TokenOfAnotherGateway { issuer: "10.0.0.2:7946".parse().unwrap(), sender: me }.to_string();
    assert!(says.contains("10.0.0.2:7946") && says.contains("gateway_identity_issuer"), "{says}");
}
