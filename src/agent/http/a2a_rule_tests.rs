//! What a rule does at `/a2a`, in a build without `compliance` too: no token is asked for there, so in such a build the
//! evaluator is the whole of the check. (The stream's refusal is in `ae_seam_tests.rs`, which needs `compliance`.)

use crate::capability::Capability;
use crate::{ActionEnvelope, ActionEvaluator, ActionMapping, Decision, GossipAgent, GossipConfig, NodeId, ReferenceEvaluator, Rule};
use std::sync::{atomic::{AtomicUsize, Ordering}, Arc};
use std::time::Duration;

/// The reference evaluator, and how often a door turned to it.
struct Asked(ReferenceEvaluator, AtomicUsize);

impl ActionEvaluator for Asked {
    fn security_relevant_arguments(&self) -> Vec<String> {
        self.0.security_relevant_arguments()
    }
    fn mapping(&self, operation: &str, resource: &str) -> ActionMapping {
        self.1.fetch_add(1, Ordering::SeqCst);
        self.0.mapping(operation, resource)
    }
    fn evaluate(&self, envelope: &ActionEnvelope) -> Decision {
        self.1.fetch_add(1, Ordering::SeqCst);
        self.0.evaluate(envelope)
    }
}

struct Door {
    agent: Arc<GossipAgent>,
    http_port: u16,
    asked: Arc<Asked>,
    /// Calls that reached the provider.
    ran: Arc<AtomicUsize>,
    cert_dir: std::path::PathBuf,
}

impl Door {
    /// A node that serves `depot/dispatch`, which its rule prohibits, and `weather/lookup`, which no rule names.
    async fn open() -> Self {
        let (port, http_port) = (crate::test_util::alloc_port(), crate::test_util::alloc_port());
        let cert_dir = std::env::temp_dir().join(format!("a2a-rule-{http_port}"));
        let _ = std::fs::remove_dir_all(&cert_dir);
        let mut cfg = GossipConfig::default();
        cfg.bind_port = port;
        cfg.http_port = Some(http_port);
        cfg.tls = Some({
            let mut tls = crate::TlsConfig::default();
            tls.auto_cert_dir = cert_dir.clone();
            tls
        });
        // `/a2a` is mounted by `with_a2a`; without it the route 404s and no rule is asked.
        let agent = Arc::new(GossipAgent::new(NodeId::new("127.0.0.1", port).unwrap(), cfg).with_a2a());
        let dispatch = format!("skill:depot/dispatch@{}", agent.node_id());
        let asked = Arc::new(Asked(
            ReferenceEvaluator::new("rev-a2a-surface")
                .with_catalogue("cat-test", "1")
                .map_action("skill.invoke", dispatch.clone())
                .prohibit(Rule::new("*", "skill.invoke", dispatch)),
            AtomicUsize::new(0),
        ));
        agent.with_action_evaluator(Arc::clone(&asked) as Arc<dyn ActionEvaluator>);
        agent.start().await.unwrap();
        let ran = Arc::new(AtomicUsize::new(0));
        let (provider, count) = (Arc::clone(&agent), Arc::clone(&ran));
        let mut calls = agent.service().rpc_rx("skill.invoke");
        tokio::spawn(async move {
            while let Some(call) = calls.recv().await {
                count.fetch_add(1, Ordering::SeqCst);
                provider.service().rpc_respond(&call, b"done".to_vec());
            }
        });
        // `/a2a` looks the provider up before it asks the rule: a skill nobody offers never gets that far.
        for (ns, name) in [("depot", "dispatch"), ("weather", "lookup")] {
            std::mem::forget(agent.capabilities().advertise_capability(Capability::new(ns, name), Duration::from_secs(30)));
            crate::agent::capability_ops::until_advertised(&agent.task_ctx, ns, name).await;
        }
        Door { agent, http_port, asked, ran, cert_dir }
    }

    /// `tasks/send` for `skill`, with no token.
    async fn send(&self, skill: &str) -> serde_json::Value {
        let resp = reqwest::Client::new()
            .post(format!("http://127.0.0.1:{}/a2a", self.http_port))
            .json(&serde_json::json!({
                "jsonrpc": "2.0", "id": 1, "method": "tasks/send",
                "params": {"id": "task-1", "skillId": skill, "message": {"role": "user", "parts": [{"type": "text", "text": "dispatch"}]}},
            }))
            .send()
            .await
            .expect("tasks/send");
        assert_eq!(resp.status(), 200, "answered as JSON-RPC");
        resp.json().await.unwrap()
    }

    async fn close(self) {
        self.agent.shutdown().await;
        let _ = std::fs::remove_dir_all(&self.cert_dir);
    }
}

/// **The other door describes a refusal the same way — over the wire, not in the type.** `/mcp` sends `data.reason` and
/// `data.policy_revision`, and `/a2a` once sent a number and a sentence. A unit test on `PreflightRefusal::error_data` pins
/// what the type produces; this pins what a client receives.
#[tokio::test]
async fn the_a2a_door_sends_the_same_refusal_body_as_mcp() {
    let door = Door::open().await;
    let body = door.send("depot/dispatch").await;
    assert_eq!(body["error"]["code"], -32030, "an explicit prohibition denies: {body}");
    assert_eq!(body["error"]["data"]["reason"], "action_denied", "machine-readable, not prose: {body}");
    assert_eq!(body["error"]["data"]["policy_revision"], "rev-a2a-surface", "which artifact decided: {body}");
    assert!(body["error"]["data"]["checked"].is_array(), "{body}");
    assert_eq!(door.ran.load(Ordering::SeqCst), 0, "it reached no provider");
    door.close().await;
}

/// **A skill that no rule names is refused as undecided, and does not run.** It is offered, so it is found; authority for it
/// was never established.
#[tokio::test]
async fn a_skill_that_no_rule_names_is_refused_at_the_a2a_door() {
    let door = Door::open().await;
    let body = door.send("weather/lookup").await;
    assert_eq!(body["error"]["code"], -32031, "not established, which is no denial: {body}");
    assert_eq!(door.ran.load(Ordering::SeqCst), 0, "it reached no provider");
    door.close().await;
}

/// **A skill that nobody offers is answered before the rule is asked**, so no record can say that a policy decided it.
#[tokio::test]
async fn an_unknown_skill_is_answered_before_the_rule_is_asked() {
    let door = Door::open().await;
    let body = door.send("depot/teleport").await;
    assert_eq!(body["error"]["code"], -32001, "skill not found: {body}");
    assert_eq!(door.asked.1.load(Ordering::SeqCst), 0, "the evaluator was not asked");
    door.send("depot/dispatch").await;
    assert_ne!(door.asked.1.load(Ordering::SeqCst), 0, "and it is asked for a skill that is offered");
    door.close().await;
}
