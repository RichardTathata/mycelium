//! **Only a named gateway speaks for a client** (`GossipConfig::gateways`): with the list, without it where provider enforcement is on, and
//! without either.

use super::gateway_caller::{self, NOT_A_NAMED_GATEWAY};
use super::token_gateway_tests::{Fleet, MINE};
use super::rpc::Said;
use super::GossipAgent;
use crate::config::{GossipConfig, TlsConfig};
use crate::error::GossipError;
use crate::node_id::NodeId;
use crate::signal::signal_kind::MCP_INVOKE;
use crate::test_util::alloc_port;
use bytes::Bytes;
use serde_json::{json, Value};
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;

/// Principals with no key of their own, as a gateway names them.
const CLIENTS: [&str; 5] = ["token:fleet/ops", "oidc:https://idp.example/alice", "federation:bank.example/teller", "anonymous", "consent:fleet/dana"];

/// **A provider takes a client's name from the gateways it is given and from no other member.** The gateway's call runs the tool; the same
/// call from another member, signed with its own good key, is refused by name, whichever kind of client it names, and nothing runs. What a
/// node asks for itself is served from either, and no node, the gateway included, speaks for another node. The refusal names the node and
/// the setting; `/stats` counts it by node. Seen failing first: with the check off, the member's call ran the tool.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn only_a_named_gateway_speaks_for_a_client() {
    let f = Fleet::up_with("named", true, |ids| Some(vec![ids[0].clone()])).await;
    let (gateway, member) = (f.gateway.node_id().to_string(), f.member.node_id().to_string());
    let honest = f.call(&f.gateway, CLIENTS[0], MCP_INVOKE).await;
    let ran_honest = f.ran.load(Ordering::SeqCst);
    let forged = f.call(&f.member, CLIENTS[0], MCP_INVOKE).await;
    let ran_forged = f.ran.load(Ordering::SeqCst) - ran_honest;
    let (mut from_gateway, mut from_member) = (Vec::new(), Vec::new());
    for who in CLIENTS {
        from_gateway.push(f.call(&f.gateway, who, MINE).await);
        from_member.push(f.call(&f.member, who, MINE).await);
    }
    let mut itself = Vec::new();
    for a in [&f.gateway, &f.member] {
        let answer = a.service().rpc_call(f.provider.node_id().clone(), MINE, Bytes::new(), Duration::from_secs(10)).await.said();
        itself.push(String::from_utf8(answer.expect("an answer").to_vec()).unwrap());
    }
    let long = format!("token:fleet/{}", "x".repeat(4_096));
    let written = [f.call(&f.member, "token:fleet/a\n2027-01-01 WARN forged line", MINE).await, f.call(&f.member, &long, MINE).await];
    let another_node = [f.call(&f.member, &format!("node:{gateway}"), MINE).await, f.call(&f.gateway, &format!("node:{member}"), MINE).await];
    let counted = f.provider.task_ctx.unnamed_gateways.to_json();
    f.down().await;
    assert!(honest.contains("hello") && ran_honest == 1, "plant: {honest}");
    assert_eq!(ran_forged, 0, "RAN: for a member that is no gateway: {forged}");
    let v: Value = serde_json::from_str(&forged).unwrap();
    assert_eq!((v["error"]["code"].as_i64(), v["error"]["data"]["reason"].as_str()), (Some(-32022), Some(NOT_A_NAMED_GATEWAY)), "{forged}");
    assert!(forged.contains(&member) && forged.contains("`gateways`"), "it names the node and the setting: {forged}");
    #[cfg(feature = "compliance")]
    assert_eq!(super::http::pre_execution_refusal(forged.as_bytes()).as_deref(), Some(NOT_A_NAMED_GATEWAY), "a grant shown with it is given back");
    assert_eq!(from_gateway, CLIENTS);
    for (who, answer) in CLIENTS.iter().zip(&from_member) {
        assert!(answer.contains(NOT_A_NAMED_GATEWAY) && answer.contains(&member), "TAKEN from a member: {who}: {answer}");
    }
    assert_eq!(itself, [gateway.clone(), member.clone()], "a node asks for itself");
    for answer in &another_node {
        assert!(answer.contains(NOT_A_NAMED_GATEWAY) && answer.contains("speaks for itself alone"), "TAKEN: a node for another node: {answer}");
    }
    let said = |answer: &str| serde_json::from_str::<Value>(answer).map_or_else(|_| answer.to_string(), |v| v["error"].as_str().unwrap_or(answer).to_string());
    assert!(said(&written[0]).contains(r"a\n2027") && !said(&written[0]).contains('\n'), "a name makes no line of its own: {}", written[0]);
    assert!(written[1].contains('…') && written[1].len() < 1_024, "{}", written[1].len());
    assert_eq!(counted, json!({"refused": {&member: 9, &gateway: 1}, "taken": {}}));
}

/// **Without the list, a provider that decides by names refuses, and any other takes the call and counts it.** An empty list refuses too.
/// Seen failing first: the provider with enforcement on ran the tool for a member.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn without_the_list_a_provider_with_enforcement_refuses_and_another_counts() {
    let mut said = Vec::new();
    for (tag, enforce, empty) in [("enforcing", true, false), ("plain", false, false), ("empty", false, true)] {
        let f = Fleet::up_with(tag, enforce, |_| empty.then(Vec::new)).await;
        let mut answers = Vec::new();
        for _ in 0..2 { answers.push(f.call(&f.gateway, CLIENTS[0], MINE).await); }
        // Its own gateway's clients need no entry.
        let own = {
            let framed = gateway_caller::frame_with_context(&f.provider.task_ctx, f.provider.node_id(), MINE, CLIENTS[0], &[], Bytes::new()).unwrap();
            let id = f.provider.node_id().clone();
            let answer = super::rpc::rpc_call_framed(&f.provider.task_ctx, id, Arc::from(MINE), framed, Duration::from_secs(10)).await.said();
            String::from_utf8(answer.expect("an answer").to_vec()).unwrap()
        };
        let gateway = f.gateway.node_id().to_string();
        // No node speaks for another, whatever this one is given: not for a third, and not for this one.
        for of in [f.member.node_id(), f.provider.node_id()] {
            let forged = f.call(&f.gateway, &format!("node:{of}"), MINE).await;
            assert!(forged.contains(NOT_A_NAMED_GATEWAY) && forged.contains("speaks for itself alone"), "{tag}: TAKEN as node:{of}: {forged}");
        }
        let counted = f.provider.task_ctx.unnamed_gateways.to_json();
        let warned = gateway_caller::no_gateways_named(&f.provider.task_ctx).map(|why| why.contains("from any member"));
        f.down().await;
        assert_eq!(own, CLIENTS[0], "{tag}: this node's own client");
        let refused = answers.iter().filter(|a| a.contains(NOT_A_NAMED_GATEWAY)).count();
        assert!(refused == 2 || answers == [CLIENTS[0], CLIENTS[0]], "{tag}: {answers:?}");
        let want = if refused == 2 { json!({"refused": {&gateway: 4}, "taken": {}}) } else { json!({"refused": {&gateway: 2}, "taken": {&gateway: 2}}) };
        assert_eq!(counted, want, "{tag}");
        said.push((tag, refused, warned));
    }
    assert_eq!(said, [("enforcing", 2, Some(false)), ("plain", 0, Some(true)), ("empty", 2, None)], "(refused, and told at its start: that it takes any member's word)");
}

/// **A list nothing can hold to is refused at load**: without `[tls]` any sender can write any node's id. An entry that is no node's id fails
/// the parse, and the report says who named the gateways.
#[test]
fn a_list_of_gateways_needs_tls_and_node_ids() {
    let config = |gateways: Option<Vec<NodeId>>, tls: bool| {
        let mut cfg = GossipConfig::default();
        cfg.bind_port = alloc_port();
        cfg.gateways = gateways;
        cfg.tls = tls.then(TlsConfig::default);
        cfg
    };
    let one = || vec![NodeId::new("10.0.0.10", 8080).unwrap()];
    for list in [one(), vec![]] {
        let refused = config(Some(list.clone()), false).validate();
        assert!(matches!(&refused, Err(GossipError::InvalidField { field: "gateways", reason }) if reason.contains("[tls]")), "{refused:?}");
        config(Some(list), true).validate().expect("with [tls]");
    }
    let parsed: GossipConfig = toml::from_str("gateways = [\"10.0.0.10:8080\"]\n").unwrap();
    assert_eq!(parsed.gateways, Some(one()));
    assert!(toml::from_str::<GossipConfig>("gateways = [\"10.0.0.10\"]\n").is_err(), "no port");
    let state = |cfg: GossipConfig| {
        let a = GossipAgent::new(NodeId::new("127.0.0.1", cfg.bind_port).unwrap(), cfg);
        a.guarantee_report().entry("prov.gateways_named").unwrap().resolution.state()
    };
    let states = [state(config(Some(one()), true)), state(config(Some(vec![]), true)), state(config(None, true)), state(config(None, false))];
    assert_eq!(states, ["enforced", "enforced", "not_configured", "not_configured"]);
}
