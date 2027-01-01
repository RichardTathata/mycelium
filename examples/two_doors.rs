//! One kitchen, two doors, one rule.
//!
//! The Community Kitchen takes orders for meals. Its own agents call the tool `kitchen.order` over MCP. Agents of other
//! organisations call the skill `kitchen/order` over A2A, where no token is asked for. The rule is the same at both doors:
//! dana may order up to forty portions, and nobody else may order.
//!
//! Page: docs/examples/two-doors.md
//!
//! Run:  cargo run --example two_doors --features tls,a2a,compliance

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use mycelium::{
    ActionEnvelope, ActionEvaluator, ActionMapping, Capability, Decision, GatewayNamedToken, GossipAgent, GossipConfig, NodeId,
    TlsConfig,
};
use serde_json::{json, Value};

#[path = "../tests/support/ports.rs"]
mod ports;

const REVISION: &str = "orders-1";
const DANA: &str = "token:kitchen/dana";

// ANCHOR: rule
/// Who may order, and how much. It is asked before an order is passed on, whichever door the order came to.
struct Orders;

impl ActionEvaluator for Orders {
    /// The arguments this rule reads. It is shown these, and a digest of them all.
    fn security_relevant_arguments(&self) -> Vec<String> {
        vec!["portions".into(), "text".into()]
    }

    fn mapping(&self, operation: &str, resource: &str) -> ActionMapping {
        let what = resource.split('@').next().unwrap_or("");
        match (operation, what) {
            ("tools/call", "tool:kitchen.order") | ("skill.invoke", "skill:kitchen/order") => ActionMapping::mapped("orders", REVISION),
            _ => ActionMapping::unmapped("orders", REVISION),
        }
    }

    fn evaluate(&self, call: &ActionEnvelope) -> Decision {
        let arg = |name: &str| call.selected_arguments.get(name);
        // Over MCP the order is {"portions": 30}, over A2A the text "30 portions".
        let in_words = || arg("text")?.as_str()?.split_whitespace().next()?.parse().ok();
        let portions: Option<u64> = arg("portions").and_then(Value::as_u64).or_else(in_words);
        let who = call.actor.to_string();
        match portions {
            _ if who != DANA => Decision::deny(format!("{who} may not order"), REVISION),
            Some(n) if n <= 40 => Decision::permit(format!("{n} portions, forty at most"), REVISION),
            Some(n) => Decision::deny(format!("{n} portions are more than forty"), REVISION),
            None => Decision::indeterminate("the order does not say how many portions", REVISION),
        }
    }
}
// ANCHOR_END: rule

/// What a door answers when the rule says no, and when it cannot say.
const DENIED: i64 = -32030;
const NOT_DECIDED: i64 = -32031;

/// What a door answered, in one line.
fn said(answer: &Value) -> String {
    match answer.get("error") {
        Some(e) => format!("refused: {}", e["message"].as_str().unwrap_or("")),
        None => "ordered".into(),
    }
}

#[tokio::main]
async fn main() {
    let (gossip, http) = (ports::alloc_port(), ports::alloc_port());
    let certs = std::env::temp_dir().join(format!("two-doors-{gossip}"));

    // ANCHOR: doors
    let mut config = GossipConfig::default();
    config.bind_port = gossip;
    config.http_port = Some(http);
    config.gateway_identity_issuer = Some("kitchen".into());
    config.gateway_named_tokens = ["dana", "eli"]
        .map(|name| GatewayNamedToken::new(name, format!("{name}-token"), vec!["mcp:invoke".to_string()]))
        .into();
    let mut tls = TlsConfig::default();
    tls.auto_cert_dir = certs.clone();
    config.tls = Some(tls);
    let kitchen = Arc::new(GossipAgent::new(NodeId::new("127.0.0.1", gossip).unwrap(), config).with_a2a());
    kitchen.with_action_evaluator(Arc::new(Orders));
    kitchen.start().await.expect("the kitchen opens");
    // ANCHOR_END: doors

    // ANCHOR: serve
    let cooked = Arc::new(AtomicU64::new(0));
    // The tool, for the kitchen's own agents.
    let pots = Arc::clone(&cooked);
    let _tool = kitchen.mcp().register_mcp_tool(
        "kitchen.order",
        json!({"type": "object", "properties": {"portions": {"type": "integer"}}}),
        move |_order| {
            pots.fetch_add(1, Ordering::SeqCst);
            async move { Ok(json!({"ordered": true})) }
        },
    );
    // The skill, for the agents of others. The cook is told who asked, not only which gateway passed it on.
    let _skill = kitchen.capabilities().advertise_capability(Capability::new("kitchen", "order"), Duration::from_secs(60));
    let mut orders = kitchen.service().rpc_rx("skill.invoke");
    let (cook, pots) = (Arc::clone(&kitchen), Arc::clone(&cooked));
    tokio::spawn(async move {
        while let Some(order) = orders.recv().await {
            let caller = cook.gateway_caller(&order).ok().flatten().map_or("nobody known".into(), |c| c.principal);
            pots.fetch_add(1, Ordering::SeqCst);
            cook.service().rpc_respond(&order, format!("ordered for {caller}").into_bytes());
        }
    });
    // ANCHOR_END: serve

    let base = format!("http://127.0.0.1:{http}");
    let client = reqwest::Client::new();
    // ANCHOR: call
    let over_mcp = |args: Value| json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": "kitchen.order", "arguments": args}});
    // Over A2A an order is a task with an id. A task belongs to whoever sent it first, so each order has an id of its own.
    let over_a2a = |task: &str, text: &str| json!({"jsonrpc": "2.0", "id": 1, "method": "tasks/send", "params": {
        "id": task, "skillId": "kitchen/order", "message": {"role": "user", "parts": [{"type": "text", "text": text}]}}});
    let post = |path: &str, token: Option<&str>, body: Value| {
        let call = client.post(format!("{base}{path}")).json(&body);
        let call = match token {
            Some(name) => call.bearer_auth(format!("{name}-token")),
            None => call,
        };
        async move { call.send().await.expect("the kitchen answers") }
    };
    // ANCHOR_END: call

    // A provider is called only when its promise to check the caller has arrived, a moment after its offer. So both doors
    // are open once a small order of dana's has passed through each.
    for (path, order) in [("/mcp", over_mcp(json!({"portions": 1}))), ("/a2a", over_a2a("first", "1 portion"))] {
        let mut open = false;
        for _ in 0..100 {
            let up = client.get(format!("{base}/health")).send().await.is_ok();
            if up && post(path, Some("dana"), order.clone()).await.json::<Value>().await.is_ok_and(|a| a.get("error").is_none()) {
                open = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        assert!(open, "{path} takes dana's order within ten seconds");
    }
    let before = cooked.load(Ordering::SeqCst);

    // ── the door for the kitchen's own agents ───────────────────────────────
    let no_token = post("/mcp", None, over_mcp(json!({"portions": 30}))).await;
    assert_eq!(no_token.status(), 401);
    println!("MCP  nobody {{\"portions\":30}} -> HTTP 401, before the rule is asked");
    for (who, order, want) in [
        ("dana", json!({"portions": 30}), None),
        ("dana", json!({"portions": 300}), Some(DENIED)),
        ("dana", json!({"for": "the harvest supper"}), Some(NOT_DECIDED)),
        ("eli", json!({"portions": 30}), Some(DENIED)),
    ] {
        let answer: Value = post("/mcp", Some(who), over_mcp(order.clone())).await.json().await.unwrap();
        assert_eq!(answer["error"]["code"].as_i64(), want, "{answer}");
        println!("MCP  {who} {order} -> {}", said(&answer));
    }

    // ── the door for everybody ──────────────────────────────────────────────
    for (task, who, order, want) in [
        ("second", None, "30 portions", Some(DENIED)),
        ("third", Some("dana"), "300 portions", Some(DENIED)),
        ("fourth", Some("dana"), "30 portions", None),
    ] {
        let answer: Value = post("/a2a", who, over_a2a(task, order)).await.json().await.unwrap();
        assert_eq!(answer["error"]["code"].as_i64(), want, "{answer}");
        if want.is_none() {
            assert!(answer.to_string().contains(&format!("ordered for {DANA}")), "the cook was told who asked: {answer}");
        }
        println!("A2A  {} \"{order}\" -> {}", who.unwrap_or("nobody"), said(&answer));
    }

    // ── what reached the pots ───────────────────────────────────────────────
    assert_eq!(cooked.load(Ordering::SeqCst) - before, 2, "only what was permitted was cooked");
    println!("cooked: 2 of the 8 orders, one from each door, and the cook was told that {DANA} asked");

    kitchen.shutdown().await;
    let _ = std::fs::remove_dir_all(&certs);
    println!("\ntwo_doors: PASS");
}
