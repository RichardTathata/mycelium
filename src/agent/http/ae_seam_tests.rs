use crate::{GossipAgent, GossipConfig, NodeId, ReferenceEvaluator, Rule};
use std::sync::{atomic::{AtomicUsize, Ordering}, Arc};
use std::time::Duration;

fn alloc_port() -> u16 { crate::test_util::alloc_port() }

async fn tools_call(http_port: u16, name: &str, args: serde_json::Value) -> serde_json::Value {
    let resp = reqwest::Client::new()
        .post(format!("http://127.0.0.1:{http_port}/mcp"))
        .json(&serde_json::json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call",
                                  "params": {"name": name, "arguments": args}}))
        .send().await.expect("tools/call");
    assert_eq!(resp.status(), 200, "answered as JSON-RPC");
    resp.json().await.unwrap()
}

/// **The other door describes a refusal the same way — over the wire, not in the type.**
///
/// The `/mcp` refusal body has been asserted at this surface since AE-T. `/a2a` never was, and
/// that is exactly where the two drifted: MCP sent `data.reason` and `data.policy_revision`,
/// A2A sent a number and a sentence. A unit test on `PreflightRefusal::error_data` pins what
/// the *type* produces; only this pins what a **client actually receives**, which is where the
/// gap was.
///
/// `/a2a` is the door a foreign agent and a partner domain come through, so it is the one that
/// mattered most and was checked least.
///
/// Gated on `a2a` as well as the module's own features: `with_a2a` only exists when the
/// route does, and a test that cannot mount the door cannot check what comes through it.
#[cfg(feature = "a2a")]
#[tokio::test]
async fn the_a2a_door_sends_the_same_refusal_body_as_mcp() {
    use crate::capability::Capability;

    let gossip_port = alloc_port();
    let http_port = alloc_port();
    let cert_dir = std::env::temp_dir().join(format!("ae-a2a-surface-{http_port}"));
    let _ = std::fs::remove_dir_all(&cert_dir);
    let mut cfg = GossipConfig::default();
    cfg.bind_port = gossip_port;
    cfg.http_port = Some(http_port);
    cfg.tls = Some({
        let mut tls = crate::TlsConfig::default();
        tls.auto_cert_dir = cert_dir.clone();
        tls
    });
    // `/a2a` is mounted by `with_a2a`; without it the route 404s and the preflight this test
    // is about never runs.
    let agent = Arc::new(
        GossipAgent::new(NodeId::new("127.0.0.1", gossip_port).unwrap(), cfg).with_a2a(),
    );
    let me = agent.node_id().clone();

    agent.with_action_evaluator(Arc::new(
        ReferenceEvaluator::new("rev-a2a-surface")
            .with_catalogue("cat-test", "1")
            .map_action("skill.invoke", format!("skill:depot/dispatch@{me}"))
            .prohibit(Rule::new("*", "skill.invoke", format!("skill:depot/dispatch@{me}"))),
    ));
    agent.start().await.unwrap();

    // The skill must resolve: `/a2a` looks the provider up before the preflight runs, so an
    // unadvertised skill is refused as "not found" and never reaches the evaluator at all.
    let _reg = agent
        .capabilities()
        .advertise_capability(Capability::new("depot", "dispatch"), Duration::from_secs(30));
    crate::agent::capability_ops::until_advertised(&agent.task_ctx, "depot", "dispatch").await;

    let resp = reqwest::Client::new()
        .post(format!("http://127.0.0.1:{http_port}/a2a"))
        .json(&serde_json::json!({
            "jsonrpc": "2.0", "id": 1, "method": "tasks/send",
            "params": {
                "id": "task-1",
                "skillId": "depot/dispatch",
                "message": {"role": "user", "parts": [{"type": "text", "text": "dispatch"}]},
            },
        }))
        .send()
        .await
        .expect("tasks/send");
    assert_eq!(resp.status(), 200, "answered as JSON-RPC");
    let body: serde_json::Value = resp.json().await.unwrap();

    assert_eq!(body["error"]["code"], -32030, "an explicit prohibition denies: {body}");
    assert_eq!(
        body["error"]["data"]["reason"], "action_denied",
        "machine-readable, not prose — the field A2A was missing: {body}",
    );
    assert_eq!(
        body["error"]["data"]["policy_revision"], "rev-a2a-surface",
        "which artifact decided — how a caller tells a stale policy from a denial: {body}",
    );
    assert!(body["error"]["data"]["checked"].is_array(), "{body}");

    agent.shutdown().await;
    let _ = std::fs::remove_dir_all(&cert_dir);
}

/// **A terminal task state is the last thing a subscriber hears.**
///
/// `tasks/sendSubscribe` spawns a detached task that sleeps 100 ms and then emits `working`,
/// to show progress while an RPC runs. It was spawned *before* the outcome was known and
/// nothing cancelled it, so an outcome reached inside 100 ms was overtaken by its own progress
/// report: an AE refusal resolves in about a millisecond, and the stream read
/// `submitted → failed → working`.
///
/// That is not cosmetic. A client tracking task state sees a task recover from failing, and a
/// terminal state it can act on is the whole reason the streaming edge emits one — the same
/// argument that put the refusal on this path at all rather than dropping the subscription.
/// The success path had it too (`completed → working` for any dispatch under 100 ms), so it
/// predates the AE seam and is not about refusals.
///
/// Asserted on the **order of states as received**, not on their presence: `working` before a
/// terminal state is correct and expected on a slow skill, and a test that merely forbade the
/// event would forbid the feature.
///
/// Found by `examples/a2a_skill_authority`'s first CI run (2026-09-25), which is what that
/// example exists for.
#[cfg(feature = "a2a")]
#[tokio::test]
async fn no_event_follows_a_terminal_task_state_on_the_stream() {
    use crate::capability::Capability;

    let gossip_port = alloc_port();
    let http_port = alloc_port();
    let cert_dir = std::env::temp_dir().join(format!("a2a-terminal-{http_port}"));
    let _ = std::fs::remove_dir_all(&cert_dir);
    let mut cfg = GossipConfig::default();
    cfg.bind_port = gossip_port;
    cfg.http_port = Some(http_port);
    cfg.tls = Some({
        let mut tls = crate::TlsConfig::default();
        tls.auto_cert_dir = cert_dir.clone();
        tls
    });
    let agent = Arc::new(
        GossipAgent::new(NodeId::new("127.0.0.1", gossip_port).unwrap(), cfg).with_a2a(),
    );
    let me = agent.node_id().clone();

    agent.with_action_evaluator(Arc::new(
        ReferenceEvaluator::new("rev-a2a-terminal")
            .with_catalogue("cat-test", "1")
            .map_action("skill.invoke", format!("skill:depot/dispatch@{me}"))
            .prohibit(Rule::new("*", "skill.invoke", format!("skill:depot/dispatch@{me}"))),
    ));
    agent.start().await.unwrap();

    // The skill must resolve, or the stream takes the `skill not found` path — which returns
    // *before* the progress task is spawned and so could never have shown this.
    let _reg = agent
        .capabilities()
        .advertise_capability(Capability::new("depot", "dispatch"), Duration::from_secs(30));
    crate::agent::capability_ops::until_advertised(&agent.task_ctx, "depot", "dispatch").await;

    let resp = reqwest::Client::new()
        .post(format!("http://127.0.0.1:{http_port}/a2a"))
        .json(&serde_json::json!({
            "jsonrpc": "2.0", "id": 1, "method": "tasks/sendSubscribe",
            "params": {
                "id": "task-terminal",
                "skillId": "depot/dispatch",
                "message": {"role": "user", "parts": [{"type": "text", "text": "dispatch"}]},
            },
        }))
        .send()
        .await
        .expect("sendSubscribe");

    // The stream must END once the outcome is known; a hang here is its own failure, and the
    // bound is generous enough that it can only mean the sender was never dropped.
    let body = tokio::time::timeout(Duration::from_secs(10), resp.text())
        .await
        .expect("the stream must end after a terminal state")
        .expect("stream body");

    let states: Vec<String> = body
        .lines()
        .filter_map(|l| l.strip_prefix("data:"))
        .filter_map(|d| serde_json::from_str::<serde_json::Value>(d.trim()).ok())
        .filter_map(|v| v["status"]["state"].as_str().map(str::to_owned))
        .collect();

    assert!(
        states.contains(&"failed".to_string()),
        "a prohibited skill must fail the streamed task: {states:?}\n{body}",
    );
    let terminal = |s: &str| matches!(s, "failed" | "completed" | "canceled");
    let first_terminal = states
        .iter()
        .position(|s| terminal(s))
        .expect("a terminal state");
    assert_eq!(
        first_terminal,
        states.len() - 1,
        "a terminal state must be the LAST state a subscriber receives, and {:?} follows it: \
         a client tracking this task sees it recover from failing.\n{states:?}",
        &states[first_terminal + 1..],
    );

    agent.shutdown().await;
    let _ = std::fs::remove_dir_all(&cert_dir);
}

/// An attached evaluator refuses at the gateway: the provider's tool never runs, the client
/// gets the decision, and a permitted call on the same node still works.
#[tokio::test]
async fn the_gateway_preflight_refuses_before_the_tool_runs() {
    let gossip_port = alloc_port();
    let http_port   = alloc_port();
    let cert_dir = std::env::temp_dir().join(format!("ae-seam-{http_port}"));
    let _ = std::fs::remove_dir_all(&cert_dir);
    let mut cfg = GossipConfig::default();
    cfg.bind_port = gossip_port;
    cfg.http_port = Some(http_port);
    cfg.tls = Some({
        let mut tls = crate::TlsConfig::default();
        tls.auto_cert_dir = cert_dir.clone();
        tls
    });
    let agent = Arc::new(GossipAgent::new(NodeId::new("127.0.0.1", gossip_port).unwrap(), cfg));

    // `anonymous` may call `allowed`; `forbidden` is prohibited outright; `uncovered` is in
    // the catalogue but named by no allowance.
    let me = agent.node_id().clone();
    agent.with_action_evaluator(Arc::new(
        ReferenceEvaluator::new("rev-1")
            .with_catalogue("cat-test", "1")
            .map_action("tools/call", format!("tool:allowed@{me}"))
            .map_action("tools/call", format!("tool:forbidden@{me}"))
            .map_action("tools/call", format!("tool:uncovered@{me}"))
            .allow(Rule::new(crate::PRINCIPAL_ANONYMOUS, "tools/call", format!("tool:allowed@{me}")))
            .prohibit(Rule::new("*", "tools/call", format!("tool:forbidden@{me}"))),
    ));
    agent.start().await.unwrap();
    tokio::time::sleep(Duration::from_millis(50)).await;

    let ran = Arc::new(AtomicUsize::new(0));
    let mut handles = Vec::new();
    for tool in ["allowed", "forbidden", "uncovered"] {
        let ran = Arc::clone(&ran);
        handles.push(agent.mcp().register_mcp_tool(
            tool,
            serde_json::json!({"type": "object", "properties": {}}),
            move |_args| {
                let ran = Arc::clone(&ran);
                async move { ran.fetch_add(1, Ordering::SeqCst); Ok(serde_json::json!("ran")) }
            },
        ));
    }
    tokio::time::sleep(Duration::from_millis(50)).await;

    // Permitted: dispatched, the tool runs.
    let body = tools_call(http_port, "allowed", serde_json::json!({})).await;
    assert!(body.get("error").is_none(), "permitted call: {body}");
    assert_eq!(ran.load(Ordering::SeqCst), 1);

    // Prohibited: refused at the gateway with the decision; the tool does not run.
    let body = tools_call(http_port, "forbidden", serde_json::json!({})).await;
    assert_eq!(body["error"]["code"], -32030, "explicit prohibition denies: {body}");
    assert_eq!(body["error"]["data"]["reason"], "action_denied");
    assert_eq!(body["error"]["data"]["policy_revision"], "rev-1");
    assert_eq!(ran.load(Ordering::SeqCst), 1, "the prohibited tool must not run");

    // Uncovered by any allowance: *authority not established*, never reported as a denial.
    let body = tools_call(http_port, "uncovered", serde_json::json!({})).await;
    assert_eq!(body["error"]["code"], -32031, "incomplete allow-list: {body}");
    assert_eq!(body["error"]["data"]["reason"], "authority_not_established");
    assert_eq!(ran.load(Ordering::SeqCst), 1, "the uncovered tool must not run");

    drop(handles);
    agent.shutdown().await;
    let _ = std::fs::remove_dir_all(&cert_dir);
}

/// **Evidence is recorded, and it does not gossip.** The first version of this sealed the whole
/// decision document into the tamper-evident chain — which is an ordinary signed KV entry, so
/// every node received the exact resource a call targeted, the policy's reason and the
/// constraints it checked. AE0 §5 corrected against that shape after reviewing its own first
/// draft; this test is the pin that keeps the correction.
///
/// The evidence lives in the node-local journal. The chain carries a reference and a hash.
#[cfg(feature = "compliance")]
#[tokio::test]
async fn evidence_goes_to_the_journal_and_only_a_reference_gossips() {
    use crate::{AeEvidence, AeReference, DecisionKind, EvidenceState, Execution, RecordKind};
    use super::super::evidence_journal::{EvidenceJournal, EvidenceProfile};

    let gossip_port = alloc_port();
    let http_port   = alloc_port();
    let cert_dir = std::env::temp_dir().join(format!("ae-evidence-{http_port}"));
    let journal_path = std::env::temp_dir()
        .join(format!("ae-journal-{http_port}"))
        .join("evidence.log");
    let _ = std::fs::remove_dir_all(&cert_dir);
    let _ = std::fs::remove_dir_all(journal_path.parent().unwrap());
    let mut cfg = GossipConfig::default();
    cfg.bind_port = gossip_port;
    cfg.http_port = Some(http_port);
    cfg.tls = Some({
        let mut tls = crate::TlsConfig::default();
        tls.auto_cert_dir = cert_dir.clone();
        tls
    });
    let agent = Arc::new(GossipAgent::new(NodeId::new("127.0.0.1", gossip_port).unwrap(), cfg));

    let me = agent.node_id().clone();
    agent.with_evidence_journal(
        EvidenceJournal::open(&journal_path, EvidenceProfile::Strict).unwrap(),
    );
    agent.with_action_evaluator(Arc::new(
        ReferenceEvaluator::new("rev-7")
            .with_catalogue("cat-test", "2")
            .map_action("tools/call", format!("tool:allowed@{me}"))
            .map_action("tools/call", format!("tool:forbidden@{me}"))
            .allow(Rule::new(crate::PRINCIPAL_ANONYMOUS, "tools/call", format!("tool:allowed@{me}")))
            .prohibit(Rule::new("*", "tools/call", format!("tool:forbidden@{me}"))),
    ));
    agent.start().await.unwrap();
    tokio::time::sleep(Duration::from_millis(50)).await;

    let mut handles = Vec::new();
    for tool in ["allowed", "forbidden"] {
        handles.push(agent.mcp().register_mcp_tool(
            tool,
            serde_json::json!({"type": "object", "properties": {}}),
            move |_args| async move { Ok(serde_json::json!("ran")) },
        ));
    }
    tokio::time::sleep(Duration::from_millis(50)).await;

    let permitted = tools_call(http_port, "allowed", serde_json::json!({})).await;
    assert!(permitted.get("error").is_none(), "permitted call: {permitted}");
    let refused = tools_call(http_port, "forbidden", serde_json::json!({})).await;
    assert_eq!(refused["error"]["code"], -32030);

    // ── The journal holds the evidence, in full ──────────────────────────────────────────
    agent.task_ctx.evidence_journal.get().unwrap().refusals_recorded().await;
    let journalled: Vec<AeEvidence> = super::super::evidence_journal::read_evidence_journal(&journal_path)
        .unwrap()
        .iter()
        .map(|b| serde_json::from_slice(b).expect("an AE evidence record"))
        .collect();
    // Two decisions, and one execution record for the call that was actually dispatched.
    let decided: Vec<&AeEvidence> =
        journalled.iter().filter(|e| e.kind == RecordKind::Decided).collect();
    let executed: Vec<&AeEvidence> =
        journalled.iter().filter(|e| e.kind == RecordKind::Execution).collect();
    assert_eq!(decided.len(), 2, "both decisions are journalled");
    assert_eq!(executed.len(), 1, "only the permitted call was dispatched");

    let deny = decided.iter().find(|e| e.decision == DecisionKind::Deny).expect("the denial");
    assert!(deny.resource.starts_with("tool:forbidden@"), "the journal keeps the detail");
    assert_eq!(deny.execution, Execution::None);
    let permit =
        decided.iter().find(|e| e.decision == DecisionKind::Permit).expect("the permit");
    // Event time is the decision's own, carried from the envelope — an exporter needs it stable,
    // so it may not be invented downstream.
    assert!(permit.at_ms > 0, "the decision carries its own event time");
    // The *decision* still says only what was decided: it establishes nothing about execution.
    assert_eq!(permit.execution, Execution::Attempted);

    // The execution record is what turns `effect: unknown` into something a page can use. It is
    // appended beside the decision, carrying the same identities, never over it.
    let ran = executed[0];
    assert_eq!(ran.execution, Execution::Completed);
    assert_eq!(ran.operation_id, permit.operation_id);
    assert_eq!(ran.attempt_id, permit.attempt_id);
    assert_eq!(ran.decision, DecisionKind::Permit, "the decision is carried, not re-decided");
    assert_eq!(ran.at_ms, permit.at_ms, "one attempt, one event time");

    // ── The chain holds a reference, and nothing that identifies the action ──────────────
    let chain = agent.audit_stream(agent.node_id());
    let refs: Vec<AeReference> = chain
        .iter()
        .filter_map(|r| AeReference::from_detail(r.record.detail.as_deref()))
        .collect();
    assert_eq!(refs.len(), 3, "each journal record leaves one reference in the chain");
    assert_eq!(refs.iter().filter(|r| r.kind == "execution").count(), 1);
    for r in &refs {
        assert_eq!(r.evidence, EvidenceState::OnDisk);
        assert!(r.journal_sha256.is_some(), "a reference must cite the record it refers to");
        assert_eq!(r.catalogue, "cat-test");
    }

    // The pin. Everything that gossips, as raw text — the record's own `target` included.
    let gossiped: String = chain
        .iter()
        .map(|r| format!("{}|{}", r.record.target, r.record.detail.clone().unwrap_or_default()))
        .collect::<Vec<_>>()
        .join("\n");
    for forbidden in [
        "tool:forbidden",          // the exact resource — "resource details beyond the catalogue id"
        "tool:allowed",
        "prohibits this action",   // the policy's reason
        "allows this action",
    ] {
        assert!(
            !gossiped.contains(forbidden),
            "{forbidden:?} reached the gossiped audit chain; §5 forbids it.\n{gossiped}"
        );
    }
    // And the journal's hash is what ties the two together, so tampering stays detectable.
    let cited = refs[0].journal_sha256.clone().unwrap();
    let on_disk = super::super::evidence_journal::read_evidence_journal(&journal_path).unwrap();
    let hashes: Vec<String> = on_disk
        .iter()
        .map(|b| {
            use sha2::{Digest, Sha256};
            super::super::action_evaluator::hex32(&<[u8; 32]>::from(Sha256::digest(b)))
        })
        .collect();
    assert!(hashes.contains(&cited), "the reference cites a record that is actually on disk");

    agent.audit_verify(agent.node_id()).expect("the chain verifies");

    drop(handles);
    agent.shutdown().await;
    let _ = std::fs::remove_dir_all(&cert_dir);
    let _ = std::fs::remove_dir_all(journal_path.parent().unwrap());
}

/// **The profile decides what a failed journal means.** Strict gates the effect on durable
/// evidence; lenient proceeds, and the chain record says the evidence was never established —
/// so the weaker profile is legible as weaker rather than looking identical to the other kind.
#[cfg(feature = "compliance")]
#[tokio::test]
async fn a_failing_journal_refuses_under_strict_and_is_declared_under_lenient() {
    use crate::{AeReference, EvidenceState};
    use super::super::evidence_journal::{EvidenceJournal, EvidenceProfile};

    for (profile, expect_refusal) in
        [(EvidenceProfile::Strict, true), (EvidenceProfile::Lenient, false)]
    {
        let gossip_port = alloc_port();
        let http_port   = alloc_port();
        let cert_dir = std::env::temp_dir().join(format!("ae-profile-{http_port}"));
        let _ = std::fs::remove_dir_all(&cert_dir);
        let mut cfg = GossipConfig::default();
        cfg.bind_port = gossip_port;
        cfg.http_port = Some(http_port);
        cfg.tls = Some({
            let mut tls = crate::TlsConfig::default();
            tls.auto_cert_dir = cert_dir.clone();
            tls
        });
        let agent =
            Arc::new(GossipAgent::new(NodeId::new("127.0.0.1", gossip_port).unwrap(), cfg));

        let me = agent.node_id().clone();
        agent.with_evidence_journal(EvidenceJournal::stalled(profile));
        agent.with_action_evaluator(Arc::new(
            ReferenceEvaluator::new("rev-p")
                .with_catalogue("cat-test", "1")
                .map_action("tools/call", format!("tool:allowed@{me}"))
                .allow(Rule::new(
                    crate::PRINCIPAL_ANONYMOUS,
                    "tools/call",
                    format!("tool:allowed@{me}"),
                )),
        ));
        agent.start().await.unwrap();
        tokio::time::sleep(Duration::from_millis(50)).await;
        let _h = agent.mcp().register_mcp_tool(
            "allowed",
            serde_json::json!({"type": "object", "properties": {}}),
            |_args| async move { Ok(serde_json::json!("ran")) },
        );
        tokio::time::sleep(Duration::from_millis(50)).await;

        let body = tools_call(http_port, "allowed", serde_json::json!({})).await;
        if expect_refusal {
            assert_eq!(
                body["error"]["code"], -32032,
                "strict must not dispatch what it cannot evidence: {body}"
            );
            assert_eq!(body["error"]["data"]["reason"], "evidence_not_recorded");
        } else {
            assert!(body.get("error").is_none(), "lenient proceeds: {body}");
        }

        // Either way the chain says the evidence was not established — a lost acknowledgement
        // is *unknown*, never "failed", because the record may well be on disk.
        let refs: Vec<AeReference> = agent
            .audit_stream(agent.node_id())
            .iter()
            .filter_map(|r| AeReference::from_detail(r.record.detail.as_deref()))
            .collect();
        // Strict refused before dispatch, so there is only the decision. Lenient dispatched,
        // so there is a decision and an execution record — both undurable, and both saying so.
        assert_eq!(refs.len(), if expect_refusal { 1 } else { 2 });
        for r in &refs {
            assert_eq!(r.evidence, EvidenceState::Unknown);
            assert!(r.journal_sha256.is_none(), "nothing to cite, so nothing is cited");
        }

        agent.shutdown().await;
        let _ = std::fs::remove_dir_all(&cert_dir);
    }
}

/// **The stale-policy check could never fire.** `expected_policy_revision` was hardcoded `None`,
/// so the seam had no second opinion and a gateway running a superseded policy was undetectable —
/// the exact condition the check exists for. An operator now reports the deployed revision, and
/// a decision from any other one is *authority not established*, never a permit.
#[tokio::test]
async fn a_reported_deployment_makes_a_stale_policy_detectable() {
    let gossip_port = alloc_port();
    let http_port   = alloc_port();
    let cert_dir = std::env::temp_dir().join(format!("ae-stale-{http_port}"));
    let _ = std::fs::remove_dir_all(&cert_dir);
    let mut cfg = GossipConfig::default();
    cfg.bind_port = gossip_port;
    cfg.http_port = Some(http_port);
    cfg.tls = Some({
        let mut tls = crate::TlsConfig::default();
        tls.auto_cert_dir = cert_dir.clone();
        tls
    });
    let agent = Arc::new(GossipAgent::new(NodeId::new("127.0.0.1", gossip_port).unwrap(), cfg));

    let me = agent.node_id().clone();
    agent.with_action_evaluator(Arc::new(
        ReferenceEvaluator::new("rev-1")
            .with_catalogue("cat-test", "1")
            .map_action("tools/call", format!("tool:allowed@{me}"))
            .allow(Rule::new(crate::PRINCIPAL_ANONYMOUS, "tools/call", format!("tool:allowed@{me}"))),
    ));
    agent.start().await.unwrap();
    tokio::time::sleep(Duration::from_millis(50)).await;
    let _h = agent.mcp().register_mcp_tool(
        "allowed",
        serde_json::json!({"type": "object", "properties": {}}),
        |_args| async move { Ok(serde_json::json!("ran")) },
    );
    tokio::time::sleep(Duration::from_millis(50)).await;

    // Control: with nothing reported there is nothing to compare against, and the call goes.
    assert!(agent.deployed_policy_revision().is_none());
    let body = tools_call(http_port, "allowed", serde_json::json!({})).await;
    assert!(body.get("error").is_none(), "no reported deployment, so no staleness: {body}");

    // The operator reports a *different* revision as deployed. The evaluator is now provably
    // not the policy anyone signed off, and the same call stops.
    agent.set_deployed_policy_revision("rev-2");
    assert_eq!(agent.deployed_policy_revision().as_deref(), Some("rev-2"));
    let body = tools_call(http_port, "allowed", serde_json::json!({})).await;
    assert_eq!(body["error"]["code"], -32031, "a stale policy establishes nothing: {body}");
    assert_eq!(body["error"]["data"]["reason"], "authority_not_established");

    // Reporting the revision actually loaded lets it through again — the check is about
    // agreement, not about being switched on.
    agent.set_deployed_policy_revision("rev-1");
    let body = tools_call(http_port, "allowed", serde_json::json!({})).await;
    assert!(body.get("error").is_none(), "agreeing revisions permit: {body}");

    agent.shutdown().await;
    let _ = std::fs::remove_dir_all(&cert_dir);
}

/// **A timeout is never a negative.** The call may have run; the provider may simply not have
/// answered. `Failed` would be a claim about the world, and a consumer would act on it.
#[test]
fn a_timeout_or_transport_error_is_unknown_never_failed() {
    use super::super::action_evaluator::Execution;
    use super::super::gateway_caller::GatewayDispatchError;
    use super::super::rpc::RpcError;
    use super::observed_execution;
    use bytes::Bytes;

    assert_eq!(
        observed_execution(&Err(GatewayDispatchError::Rpc(RpcError::Timeout))),
        Execution::Unknown
    );
    // Refused before it left this node: nothing ran, and that *can* be stated.
    assert_eq!(
        observed_execution(&Err(GatewayDispatchError::ContextTooLarge)),
        Execution::None
    );
    assert_eq!(
        observed_execution(&Err(GatewayDispatchError::ProviderWithoutContext(
            NodeId::new("127.0.0.1", 1).unwrap(),
        ))),
        Execution::None
    );
    assert_eq!(observed_execution(&Err(GatewayDispatchError::Busy)), Execution::None, "the provider did not run it");
    assert_eq!(observed_execution(&Ok(Bytes::from_static(b"{}"))), Execution::Completed);
}

/// **A call its provider stopped while it ran is unknown, never a failure**, in each form a provider says it.
#[test]
fn a_stopped_call_is_unknown_never_failed() {
    use super::super::action_evaluator::Execution;
    let of = |reply: serde_json::Value| super::observed_of_reply(&Ok(reply.to_string().into()));
    assert_eq!(of(serde_json::json!({"id": 1, "error": {"code": -32603, "message": "m", "data": {"reason": "cancelled"}}})), Execution::Unknown);
    assert_eq!(of(serde_json::json!({"error": "cancelled", "detail": "d", "code": -32603, "data": {"reason": "cancelled"}})), Execution::Unknown);
    assert_eq!(of(serde_json::json!({"id": 1, "error": {"code": -32603, "message": "the tool failed"}})), Execution::Failed);
    assert_eq!(of(serde_json::json!({"error": "llm_error", "detail": "cancelled"})), Execution::Failed);
    assert_eq!(of(serde_json::json!({"id": 1, "result": {"data": {"reason": "cancelled"}}})), Execution::Completed);
    assert_eq!(super::observed_of_reply(&Err(super::super::gateway_caller::GatewayDispatchError::NotSent)), Execution::None);
}

/// A reply that arrived is a completed RPC. Whether the tool inside it succeeded is the separate
/// question the consumer reads as `effect: failed` — and bytes that parse as nothing count as a
/// failure, because something answered and it was not an answer.
#[test]
fn a_reply_carrying_an_error_is_a_failed_execution() {
    use super::reply_reports_failure;
    assert!(reply_reports_failure(br#"{"jsonrpc":"2.0","error":{"code":-32000}}"#));
    assert!(reply_reports_failure(b"not json at all"));
    assert!(!reply_reports_failure(br#"{"jsonrpc":"2.0","result":{"ok":true}}"#));
}

/// With no evaluator attached the gateway behaves exactly as before — the seam is additive.
#[tokio::test]
async fn without_an_evaluator_the_gateway_is_unchanged() {
    let gossip_port = alloc_port();
    let http_port   = alloc_port();
    let mut cfg = GossipConfig::default();
    cfg.bind_port = gossip_port;
    cfg.http_port = Some(http_port);
    let agent = Arc::new(GossipAgent::new(NodeId::new("127.0.0.1", gossip_port).unwrap(), cfg));
    agent.start().await.unwrap();
    tokio::time::sleep(Duration::from_millis(50)).await;
    let _h = agent.mcp().register_mcp_tool(
        "square",
        serde_json::json!({"type": "object", "properties": {"n": {"type": "number"}}}),
        |args| async move { Ok(serde_json::json!(args["n"].as_f64().unwrap_or(0.0) * 2.0)) },
    );
    tokio::time::sleep(Duration::from_millis(50)).await;
    let body = tools_call(http_port, "square", serde_json::json!({"n": 21.0})).await;
    assert!(body.get("error").is_none(), "inert seam must not refuse: {body}");
    assert!(body["result"]["content"][0]["text"].as_str().unwrap().contains("42"));
    agent.shutdown().await;
}

/// **Policy over history, end to end** (post-360 row K): *at most three posts in ten minutes*, counted in the
/// actor's history at this enforcement point.
///
/// The fourth post is refused, and its evidence record carries the history it was decided on — the three
/// attempts, the scope, the window. Ten concurrent calls under the same limit admit exactly three: the check and
/// the count are one step, so concurrent calls cannot all slip under it. And the history is the journal's, so a
/// restarted node still refuses.
#[tokio::test]
async fn at_most_three_posts_in_ten_minutes_counted_at_this_gateway() {
    use super::super::evidence_journal::{EvidenceJournal, EvidenceProfile};
    use crate::{AeEvidence, DecisionKind, HistoryScope, RecordKind};

    let gossip_port = alloc_port();
    let http_port = alloc_port();
    let cert_dir = std::env::temp_dir().join(format!("ae-history-{http_port}"));
    let journal_path = std::env::temp_dir().join(format!("ae-history-journal-{http_port}")).join("evidence.log");
    let _ = std::fs::remove_dir_all(&cert_dir);
    let _ = std::fs::remove_dir_all(journal_path.parent().unwrap());

    let start = || async {
        let mut cfg = GossipConfig::default();
        cfg.bind_port = gossip_port;
        cfg.http_port = Some(http_port);
        cfg.tls = Some({
            let mut tls = crate::TlsConfig::default();
            tls.auto_cert_dir = cert_dir.clone();
            tls
        });
        let agent = Arc::new(GossipAgent::new(NodeId::new("127.0.0.1", gossip_port).unwrap(), cfg));
        let me = agent.node_id().clone();
        agent.with_evidence_journal(EvidenceJournal::open(&journal_path, EvidenceProfile::Strict).unwrap());
        let mut policy = ReferenceEvaluator::new("rev-k").with_catalogue("cat-k", "1");
        for tool in ["post", "burst"] {
            policy = policy
                .map_action("tools/call", format!("tool:{tool}@{me}"))
                .allow(Rule::new(crate::PRINCIPAL_ANONYMOUS, "tools/call", format!("tool:{tool}@{me}")).at_most(3, 600_000));
        }
        agent.with_action_evaluator(Arc::new(policy));
        agent.start().await.unwrap();
        // The history is read from the journal on a thread of its own, started when the evaluator was attached;
        // until it has been, a rule with a limit is *not established* (-32031), which is not what this test is
        // about. Seen failing first with the read slowed by 3 s: "post 0 is within the limit: … history not
        // established: the history is still being read from the evidence journal".
        let ctx = Arc::clone(&agent.task_ctx);
        let deadline = std::time::Instant::now() + Duration::from_secs(20);
        while !ctx.history_index.get().is_some_and(|i| {
            matches!(i.view("gateway", "probe", crate::HistoryRequest { window_ms: 1, max_entries: 1 }, 1).0, crate::History::View(_))
        }) {
            assert!(std::time::Instant::now() < deadline, "the history index was never read");
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        let runs = Arc::new(AtomicUsize::new(0));
        let mut handles = Vec::new();
        for tool in ["post", "burst"] {
            let runs = Arc::clone(&runs);
            handles.push(agent.mcp().register_mcp_tool(tool, serde_json::json!({"type": "object", "properties": {}}), move |_args| {
                let runs = Arc::clone(&runs);
                async move {
                    runs.fetch_add(1, Ordering::SeqCst);
                    Ok(serde_json::json!("ran"))
                }
            }));
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
        (agent, runs, handles)
    };

    let (agent, runs, handles) = start().await;
    let stats: serde_json::Value =
        reqwest::Client::new().get(format!("http://127.0.0.1:{http_port}/stats")).send().await.unwrap().json().await.unwrap();
    assert_eq!(stats["evidence_history_unreadable"], 0, "a journal that was read is not counted unreadable");
    for i in 0..3 {
        let r = tools_call(http_port, "post", serde_json::json!({})).await;
        assert!(r.get("error").is_none(), "post {i} is within the limit: {r}");
    }
    let fourth = tools_call(http_port, "post", serde_json::json!({})).await;
    assert_eq!(fourth["error"]["code"], -32030, "the fourth post in ten minutes is denied: {fourth}");
    assert_eq!(runs.load(Ordering::SeqCst), 3, "the denied post never ran");
    // A refusal is answered before its record is written.
    agent.task_ctx.evidence_journal.get().unwrap().refusals_recorded().await;

    let journalled: Vec<AeEvidence> = super::super::evidence_journal::read_evidence_journal(&journal_path)
        .unwrap()
        .iter()
        .map(|b| serde_json::from_slice(b).unwrap())
        .collect();
    let decided: Vec<&AeEvidence> = journalled.iter().filter(|e| e.kind == RecordKind::Decided).collect();
    assert_eq!(decided.len(), 4);
    let refused = decided[3];
    assert_eq!(refused.decision, DecisionKind::Deny);
    let read = refused.history.as_ref().expect("the refusal carries the history it was decided on");
    assert_eq!(read.scope, Some(HistoryScope::EnforcementPoint));
    assert_eq!(read.window_ms, 600_000);
    assert_eq!(read.attempts, decided[..3].iter().map(|e| e.attempt_id.clone()).collect::<Vec<_>>(),
               "the three earlier attempts, by the ids a replay finds them under");
    assert!(read.complete);
    assert!(refused.checked.iter().any(|c| c.contains("history scope=enforcement_point") && c.contains("counted=3")));
    assert!(journalled.iter().filter(|e| e.kind == RecordKind::Execution).all(|e| e.history.is_none()));

    // Concurrent: ten calls under a limit of three admit three.
    let before = runs.load(Ordering::SeqCst);
    let burst: Vec<_> = (0..10).map(|_| tokio::spawn(tools_call(http_port, "burst", serde_json::json!({})))).collect();
    let mut admitted = 0;
    for call in burst {
        let r = call.await.unwrap();
        if r.get("error").is_none() {
            admitted += 1;
        }
    }
    assert_eq!(admitted, 3, "the check and the count are one step");
    assert_eq!(runs.load(Ordering::SeqCst) - before, 3);

    drop(handles);
    agent.shutdown().await;
    drop(agent);

    // Restarted on the same journal: the history is still there.
    tokio::time::sleep(Duration::from_millis(200)).await;
    let (agent, runs, handles) = start().await;
    let after_restart = tools_call(http_port, "post", serde_json::json!({})).await;
    assert_eq!(after_restart["error"]["code"], -32030, "the journal's history survives a restart: {after_restart}");
    assert_eq!(runs.load(Ordering::SeqCst), 0);

    drop(handles);
    agent.shutdown().await;
    let _ = std::fs::remove_dir_all(&cert_dir);
    let _ = std::fs::remove_dir_all(journal_path.parent().unwrap());
}

/// **With no history to decide on, a rule that needs none still decides — every time** (post-360 row K). The
/// journal here cannot be read, so the actor's history is unavailable for as long as the node runs: the limited
/// tool is not established (fail closed, unchanged), and the unlimited one is permitted on each call.
///
/// Seen failing first: the unlimited tool's first call here was refused as *the actor's history kept changing while
/// this decision was made on it*. Nothing was changing — the view of an unavailable history carried version 0
/// whatever the actor's was, so once anything was recorded for the actor (here the limited call's refusal) no
/// permit could be admitted. The same happened between a node's start and the end of its journal's read, which
/// is how it reached CI as a flake.
#[tokio::test]
async fn a_rule_that_needs_no_history_permits_each_call_when_none_can_be_read() {
    use super::super::action_evaluator::PreflightRefusal;
    use super::super::evidence_journal::{EvidenceJournal, EvidenceProfile};
    use super::{ae_preflight, Preflight};

    let port = alloc_port();
    let journal_path = std::env::temp_dir().join(format!("ae-unread-history-{port}")).join("evidence.log");
    let _ = std::fs::remove_dir_all(journal_path.parent().unwrap());
    let journal = EvidenceJournal::open(&journal_path, EvidenceProfile::Strict).unwrap();
    journal.append(b"not an evidence record".to_vec()).await.unwrap();

    let mut cfg = GossipConfig::default();
    cfg.bind_port = port;
    let agent = Arc::new(GossipAgent::new(NodeId::new("127.0.0.1", port).unwrap(), cfg));
    agent.with_evidence_journal(journal);
    agent.with_action_evaluator(Arc::new(
        ReferenceEvaluator::new("rev-k")
            .with_catalogue("cat-k", "1")
            .map_action("tools/call", "tool:plain")
            .map_action("tools/call", "tool:limited")
            .allow(Rule::new(crate::PRINCIPAL_ANONYMOUS, "tools/call", "tool:plain"))
            .allow(Rule::new(crate::PRINCIPAL_ANONYMOUS, "tools/call", "tool:limited").at_most(3, 600_000)),
    ));
    agent.start().await.unwrap();
    let call = |resource: &'static str| {
        let ctx = Arc::clone(&agent.task_ctx);
        async move { ae_preflight(&ctx, None, "tools/call", resource, &serde_json::json!({}), &serde_json::json!({}), "gateway:mcp/tools/call").await }
    };
    let said = |p: &Preflight| match p {
        Preflight::Inert => "inert".to_string(),
        Preflight::Proceed { evidence, .. } => format!("proceed ({})", evidence.reason),
        Preflight::Refuse(r) => format!("refused: {r}"),
    };

    // The read ends unreadable; until it has, the history is unavailable as well, so no wait is needed for that.
    let limited = call("tool:limited").await;
    assert!(
        matches!(&limited, Preflight::Refuse(PreflightRefusal::NotEstablished(d)) if d.errors.iter().any(|e| e.contains("history not established"))),
        "a limit with no history to count in is not established: {}",
        said(&limited)
    );
    for i in 1..=4 {
        let p = call("tool:plain").await;
        assert!(matches!(p, Preflight::Proceed { .. }), "call {i} under a rule that asks for no history: {}", said(&p));
    }
    let limited = call("tool:limited").await;
    assert!(matches!(&limited, Preflight::Refuse(PreflightRefusal::NotEstablished(_))), "still not established: {}", said(&limited));

    agent.shutdown().await;
    let _ = std::fs::remove_dir_all(journal_path.parent().unwrap());
}

/// **An unreadable journal is said on `/stats`** (#811's review, finding 3). A node whose journal cannot be read
/// into the actor histories keeps serving: rules with no limit decide, rules with a limit are not established. The
/// gauge `evidence_history_unreadable` is what tells an operator, beside the one warning in the log; it is 0 on a
/// node whose journal was read (`at_most_three_posts_in_ten_minutes_counted_at_this_gateway` asserts that).
/// Seen failing first with the gauge reading a constant 0: "the gauge never read 1".
#[tokio::test]
async fn an_unreadable_journal_is_counted_on_stats() {
    use super::super::evidence_journal::{EvidenceJournal, EvidenceProfile};

    let gossip_port = alloc_port();
    let http_port = alloc_port();
    let cert_dir = std::env::temp_dir().join(format!("ae-unread-stats-{http_port}"));
    let journal_path = std::env::temp_dir().join(format!("ae-unread-stats-journal-{http_port}")).join("evidence.log");
    let _ = std::fs::remove_dir_all(&cert_dir);
    let _ = std::fs::remove_dir_all(journal_path.parent().unwrap());
    let journal = EvidenceJournal::open(&journal_path, EvidenceProfile::Strict).unwrap();
    journal.append(b"not an evidence record".to_vec()).await.unwrap();

    let mut cfg = GossipConfig::default();
    cfg.bind_port = gossip_port;
    cfg.http_port = Some(http_port);
    cfg.tls = Some({
        let mut tls = crate::TlsConfig::default();
        tls.auto_cert_dir = cert_dir.clone();
        tls
    });
    let agent = Arc::new(GossipAgent::new(NodeId::new("127.0.0.1", gossip_port).unwrap(), cfg));
    agent.with_evidence_journal(journal);
    agent.with_action_evaluator(Arc::new(
        ReferenceEvaluator::new("rev-k")
            .with_catalogue("cat-k", "1")
            .map_action("tools/call", "tool:limited")
            .allow(Rule::new(crate::PRINCIPAL_ANONYMOUS, "tools/call", "tool:limited").at_most(3, 600_000)),
    ));
    agent.start().await.unwrap();

    // The read ends unreadable and stays so: a state that does not revert, so a poll cannot miss it.
    let deadline = std::time::Instant::now() + Duration::from_secs(20);
    let mut last = serde_json::Value::Null;
    loop {
        if let Ok(resp) = reqwest::Client::new().get(format!("http://127.0.0.1:{http_port}/stats")).send().await {
            let stats: serde_json::Value = resp.json().await.unwrap();
            last = stats["evidence_history_unreadable"].clone();
            if last == 1 {
                break;
            }
        }
        assert!(std::time::Instant::now() < deadline, "the gauge never read 1 over an unreadable journal: {last}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    agent.shutdown().await;
    let _ = std::fs::remove_dir_all(&cert_dir);
    let _ = std::fs::remove_dir_all(journal_path.parent().unwrap());
}

/// A node whose evidence journal's disk answers only when the test lets it, with a tool everyone may call and one nobody may.
struct SlowDisk {
    agent: Arc<GossipAgent>,
    hold: Arc<super::super::journal::HeldSync>,
    dir: std::path::PathBuf,
}

impl SlowDisk {
    async fn up(profile: super::super::evidence_journal::EvidenceProfile, ack_ms: u64) -> Self {
        let hold = Arc::new(super::super::journal::HeldSync::new(super::super::journal::HELD));
        Self::over(ack_ms, Arc::clone(&hold), |path| super::super::evidence_journal::EvidenceJournal::held_for_test(path, profile, hold)).await
    }
    async fn over(
        ack_ms: u64, hold: Arc<super::super::journal::HeldSync>,
        journal: impl FnOnce(&std::path::Path) -> Arc<super::super::evidence_journal::EvidenceJournal>,
    ) -> Self {
        let port = alloc_port();
        let dir = std::env::temp_dir().join(format!("ae-slow-{port}"));
        let _ = std::fs::remove_dir_all(&dir);
        let mut cfg = GossipConfig::default();
        cfg.bind_port = port;
        cfg.evidence_ack_timeout_ms = ack_ms;
        cfg.tls = Some({
            let mut tls = crate::TlsConfig::default();
            tls.auto_cert_dir = dir.join("certs");
            tls
        });
        let agent = Arc::new(GossipAgent::new(NodeId::new("127.0.0.1", port).unwrap(), cfg));
        agent.with_evidence_journal(journal(&dir.join("evidence.log")));
        agent.with_action_evaluator(Arc::new(
            ReferenceEvaluator::new("rev-slow")
                .with_catalogue("cat-test", "1")
                .map_action("tools/call", "tool:allowed")
                .map_action("tools/call", "tool:denied")
                .allow(Rule::new(crate::PRINCIPAL_ANONYMOUS, "tools/call", "tool:allowed"))
                .prohibit(Rule::new("*", "tools/call", "tool:denied")),
        ));
        agent.start().await.unwrap();
        Self { agent, hold, dir }
    }
    /// `proceeds`, `denied`, or what else became of a call.
    fn call(&self, resource: &'static str, point: &'static str) -> impl std::future::Future<Output = String> + Send + 'static {
        use super::super::action_evaluator::PreflightRefusal;
        use super::authz::{ae_preflight, Preflight};
        let ctx = Arc::clone(&self.agent.task_ctx);
        async move {
            match ae_preflight(&ctx, None, "tools/call", resource, &serde_json::json!({}), &serde_json::Value::Null, point).await {
                Preflight::Proceed { .. } => "proceeds".into(),
                Preflight::Refuse(PreflightRefusal::Denied(_)) => "denied".into(),
                Preflight::Refuse(r) => format!("{r:?}"),
                Preflight::Inert => "nothing decided".into(),
            }
        }
    }
    fn left_out(&self) -> u64 {
        self.agent.task_ctx.evidence_journal.get().unwrap().refusals_without_room()
    }
    /// Let the disk answer, and stop the node: `(refusals, permits)` recorded, and references chained.
    async fn down(self) -> ((usize, usize), usize) {
        self.hold.store(0, Ordering::SeqCst);
        self.agent.task_ctx.evidence_journal.get().unwrap().refusals_recorded().await;
        let chained = || self.agent.audit_stream(self.agent.node_id()).iter().filter(|r| crate::AeReference::from_detail(r.record.detail.as_deref()).is_some()).count();
        let records = || super::super::evidence_journal::read_evidence_journal(&self.dir.join("evidence.log")).unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while chained() < records().len() {
            assert!(std::time::Instant::now() < deadline, "{} chained of {}", chained(), records().len());
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        self.agent.shutdown().await;
        let (chained, records) = (chained(), records());
        let _ = std::fs::remove_dir_all(&self.dir);
        let refusals = records.iter().filter(|b| String::from_utf8_lossy(b).contains("tool:denied") || String::from_utf8_lossy(b).contains("grant/")).count();
        ((refusals, records.len() - refusals), chained)
    }
}

/// **A flood of refusals takes no permit's place in the evidence journal** (#1079), at any door that records: 1,100 of them come at once
/// through a gateway door, through the provider's, and as grant decisions refused before the evaluator, while the disk does not
/// answer. Each is answered at once with its own refusal. 32 wait for the disk, to be recorded and chained; the others are counted, and
/// neither. A permit finds room behind them, waits for the disk, and proceeds. Seen failing first, before there was a limit: the refusals filled the queue, and
/// the permit was refused as `evidence_not_recorded`.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_flood_of_refusals_leaves_room_for_a_permit() {
    use super::super::action_evaluator::Verdict;
    use super::super::evidence_journal::EvidenceProfile;
    use super::super::provider_enforcement::ENFORCEMENT_POINT_PROVIDER;
    use super::authz::ENFORCEMENT_POINT_MCP;
    use super::grants::{record_refusal, GrantRefusal};
    const FLOOD: usize = 1_100;
    const WAITING: usize = 32;
    let node = SlowDisk::up(EvidenceProfile::Strict, 5_000).await;
    let mut flood = tokio::task::JoinSet::new();
    for i in 0..FLOOD {
        match i % 3 {
            0 => flood.spawn(node.call("tool:denied", ENFORCEMENT_POINT_MCP)),
            1 => flood.spawn(node.call("tool:denied", ENFORCEMENT_POINT_PROVIDER)),
            _ => {
                let ctx = Arc::clone(&node.agent.task_ctx);
                flood.spawn(async move {
                    let refusal = GrantRefusal::authority(axum::http::StatusCode::FORBIDDEN, "not_a_decider", "a test's", Verdict::Deny);
                    record_refusal(&ctx, "relay", "issue", "127.0.0.1:1", "r1", &refusal, None).await;
                    "denied".to_string()
                })
            }
        };
    }
    let mut denied = 0;
    while let Ok(Some(done)) = tokio::time::timeout(Duration::from_secs(1), flood.join_next()).await {
        denied += usize::from(done.unwrap() == "denied");
    }
    let permit = tokio::spawn(node.call("tool:allowed", ENFORCEMENT_POINT_MCP));
    tokio::time::sleep(Duration::from_millis(100)).await;
    let answered_before_the_disk = permit.is_finished();
    node.hold.store(0, Ordering::SeqCst);
    let permit = permit.await.unwrap();
    while flood.join_next().await.is_some() {}
    let left_out = node.left_out();
    let by_presenter: u64 = node.agent.evidence_refusals_not_recorded().iter().map(|p| p.queue_room).sum();
    assert_eq!(by_presenter, left_out, "each is counted for whoever sent it");
    let recorded = node.down().await;
    assert!(!answered_before_the_disk, "the permit found no room and was answered at once: {permit}");
    assert_eq!(permit, "proceeds", "it is written in time, behind the refusals that wait");
    assert_eq!(denied, FLOOD, "every refusal is answered as itself, and before the disk is");
    assert_eq!((left_out, recorded), ((FLOOD - WAITING) as u64, ((WAITING, 1), WAITING + 1)));
}

/// **A refusal keeps its place until the writer is done with its record**, not until the wait for it is over (#1213's second review). The
/// disk stands still for six waits of 200 ms while refusals keep coming: 32 are in the queue at the end of it, and a permit goes
/// ahead once the disk is back. Seen failing first: each wait that ran out let 32 more in.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_disk_that_stands_still_holds_no_more_refusals_than_may_wait() {
    use super::super::evidence_journal::EvidenceProfile;
    use super::authz::ENFORCEMENT_POINT_MCP;
    let node = SlowDisk::up(EvidenceProfile::Strict, 200).await;
    let began = std::time::Instant::now();
    let mut asked = 0;
    while began.elapsed() < Duration::from_millis(1_300) {
        assert_eq!(node.call("tool:denied", ENFORCEMENT_POINT_MCP).await, "denied");
        asked += 1;
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
    let left_out = node.left_out();
    node.agent.task_ctx.evidence_journal.get().unwrap().set_ack_timeout_ms(10_000);
    let permit = tokio::spawn(node.call("tool:allowed", ENFORCEMENT_POINT_MCP));
    tokio::time::sleep(Duration::from_millis(50)).await;
    node.hold.store(0, Ordering::SeqCst);
    let permit = permit.await.unwrap();
    let (recorded, _) = node.down().await;
    assert_eq!((permit.as_str(), recorded, left_out), ("proceeds", (32, 1), asked - 32));
}

/// **A permit waits for two syncs, however many refusals wait ahead of it**: a disk that takes 100 ms a sync, a journal that waits 500 ms
/// for it, and a hundred refusals at once. The permit behind them is on disk in time. Seen failing with a sync for each
/// record: the thirty-two ahead of it took three seconds, and it was refused as `evidence_not_recorded`.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_permit_behind_waiting_refusals_waits_for_two_syncs() {
    use super::super::evidence_journal::{EvidenceJournal, EvidenceProfile};
    use super::authz::ENFORCEMENT_POINT_MCP;
    let takes = Duration::from_millis(100);
    let node = SlowDisk::over(500, Default::default(), |path| EvidenceJournal::slow_for_test(path, EvidenceProfile::Strict, takes)).await;
    let mut refusals = tokio::task::JoinSet::new();
    (0..100).for_each(|_| drop(refusals.spawn(node.call("tool:denied", ENFORCEMENT_POINT_MCP))));
    while refusals.join_next().await.is_some() {}
    let began = std::time::Instant::now();
    let permit = node.call("tool:allowed", ENFORCEMENT_POINT_MCP).await;
    let waited = began.elapsed();
    let left_out = node.left_out();
    eprintln!("a permit behind {} refusals waited {waited:?} on a disk of {takes:?} a sync", 100 - left_out);
    node.down().await;
    assert_eq!(permit, "proceeds", "after {waited:?}");
    assert!(left_out > 0, "as many refusals waited as may");
}

/// **Permits that wait do not push out a refusal** (#1213's review): the limit is on the refusals that wait. Two hundred permits wait for
/// a disk that does not answer, and ten refusals beside them are recorded. Seen failing with the limit on everything that
/// waits: none was, so callers of a permitted tool could hide them.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn permits_that_wait_push_out_no_refusal() {
    use super::super::evidence_journal::EvidenceProfile;
    use super::authz::ENFORCEMENT_POINT_MCP;
    let node = SlowDisk::up(EvidenceProfile::Strict, 60_000).await;
    let mut permits = tokio::task::JoinSet::new();
    (0..200).for_each(|_| drop(permits.spawn(node.call("tool:allowed", ENFORCEMENT_POINT_MCP))));
    tokio::time::sleep(Duration::from_millis(300)).await;
    let mut refusals = tokio::task::JoinSet::new();
    (0..10).for_each(|_| drop(refusals.spawn(node.call("tool:denied", ENFORCEMENT_POINT_MCP))));
    tokio::time::sleep(Duration::from_millis(300)).await;
    node.hold.store(0, Ordering::SeqCst);
    while permits.join_next().await.is_some() {}
    while refusals.join_next().await.is_some() {}
    let left_out = node.left_out();
    assert_eq!((left_out, node.down().await), (0, ((10, 200), 210)));
}

/// **A refusal is answered as itself whatever becomes of its record** (#1213's review): under the strict profile, with a disk that does
/// not answer within the journal's bound, and with a journal that refuses every append. A permit is refused as `evidence_not_recorded`
/// in both, as before. Seen failing where a refusal waits for its record: so was the refusal, after the whole wait.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_refusal_is_answered_as_itself_whatever_becomes_of_its_record() {
    use super::super::evidence_journal::{EvidenceJournal, EvidenceProfile};
    use super::authz::ENFORCEMENT_POINT_MCP;
    let node = SlowDisk::up(EvidenceProfile::Strict, 300).await;
    let began = std::time::Instant::now();
    let refused = node.call("tool:denied", ENFORCEMENT_POINT_MCP).await;
    let waited = began.elapsed();
    let permit = node.call("tool:allowed", ENFORCEMENT_POINT_MCP).await;
    let left_out = node.left_out();
    node.hold.store(0, Ordering::SeqCst);
    node.agent.shutdown().await;
    let _ = std::fs::remove_dir_all(&node.dir);
    assert_eq!((refused.as_str(), left_out), ("denied", 0), "it had a place");
    assert!(waited < Duration::from_millis(250), "and does not wait for the disk: {waited:?}");
    assert!(permit.starts_with("NotRecorded"), "{permit}");

    let fault = Arc::new(std::sync::atomic::AtomicBool::new(true));
    let node = SlowDisk::over(5_000, Arc::default(), |path| EvidenceJournal::failing_for_test(path, EvidenceProfile::Strict, fault)).await;
    let mut answers = Vec::new();
    for resource in ["tool:denied", "tool:denied", "tool:allowed", "tool:denied"] {
        answers.push(node.call(resource, ENFORCEMENT_POINT_MCP).await.chars().take(11).collect::<String>());
    }
    node.agent.shutdown().await;
    let _ = std::fs::remove_dir_all(&node.dir);
    assert_eq!(answers, ["denied", "denied", "NotRecorded", "denied"]);
}

/// **A presenter's flood is recorded up to its budget, and the count says whose it was** (#1079). At a gateway a minute's budget is
/// six here: of forty refusals of one caller seven are recorded, the last with a line that says so, and the rest are counted by
/// presenter. Another caller has its own budget, all doors of the gateway share one, and permits and a provider's refusals are not
/// under it. The first refusal of the next minute says how many were left out. A signed decision's refusals are its relay's, never
/// the decider's. Seen failing without the budget: all forty were recorded.
#[tokio::test]
async fn a_presenters_flood_is_recorded_up_to_its_budget() {
    use super::super::evidence_journal::{EvidenceJournal, EvidenceProfile};
    use super::super::provider_enforcement::ENFORCEMENT_POINT_PROVIDER;
    use super::authz::{ae_preflight, ae_preflight_grant_decision, Preflight, ENFORCEMENT_POINT_FEDERATION, ENFORCEMENT_POINT_MCP};
    use super::grants::{record_refusal, GrantRefusal, VerifiedDecision};
    let port = alloc_port();
    let mut cfg = GossipConfig::default();
    cfg.bind_port = port;
    cfg.evidence_refusals_per_minute = 6;
    let agent = GossipAgent::new(NodeId::new("127.0.0.1", port).unwrap(), cfg);
    agent.with_evidence_journal(EvidenceJournal::in_memory_for_test(EvidenceProfile::Strict));
    agent.with_action_evaluator(Arc::new(
        ReferenceEvaluator::new("rev-rate")
            .with_catalogue("cat-test", "1")
            .map_action("tools/call", "tool:allowed")
            .map_action("tools/call", "tool:denied")
            .map_action("grant.issue", "tool:denied")
            .allow(Rule::new("*", "tools/call", "tool:allowed"))
            .prohibit(Rule::new("*", "*", "tool:denied")),
    ));
    let ctx = &agent.task_ctx;
    let who = |name: &str| super::ResolvedPrincipal { principal: name.into(), scopes: vec![], subject_token: None };
    let journal = || async {
        let journal = ctx.evidence_journal.get().unwrap();
        journal.refusals_recorded().await;
        journal.records_for_test().iter().map(|b| serde_json::from_slice::<crate::AeEvidence>(b).unwrap()).collect::<Vec<_>>()
    };
    let calls = |name: &'static str, resource: &'static str, point: &'static str, n: usize| async move {
        for _ in 0..n {
            let refused = matches!(ae_preflight(ctx, Some(&who(name)), "tools/call", resource, &serde_json::json!({}), &serde_json::Value::Null, point).await, Preflight::Refuse(_));
            assert_eq!(refused, resource == "tool:denied", "the answer is the same, recorded or not");
        }
    };
    calls("loud", "tool:denied", ENFORCEMENT_POINT_MCP, 20).await;
    calls("loud", "tool:denied", ENFORCEMENT_POINT_FEDERATION, 20).await;
    let first = journal().await;
    assert_eq!(first.len(), 7, "one budget for all the doors, and the refusal past it");
    assert!(first[6].checked.iter().any(|l| l.contains("loud was refused more than 6 times in a minute at gateway")), "{:?}", first[6].checked);
    calls("loud", "tool:allowed", ENFORCEMENT_POINT_MCP, 10).await;
    calls("quiet", "tool:denied", ENFORCEMENT_POINT_MCP, 6).await;
    calls("loud", "tool:denied", ENFORCEMENT_POINT_PROVIDER, 10).await;
    assert_eq!(journal().await.len(), 7 + 10 + 6 + 10, "permits, another caller, a provider's door");
    for _ in 0..10 {
        let verified = VerifiedDecision::for_test("relay");
        let p = ae_preflight_grant_decision(ctx, Some(&who("decider")), "grant.issue", "tool:denied", &serde_json::json!({}), Some(verified)).await;
        assert!(matches!(p, Preflight::Refuse(_)));
        let refusal = GrantRefusal::authority(axum::http::StatusCode::FORBIDDEN, "not_a_decider", "a test's", super::super::action_evaluator::Verdict::Deny);
        record_refusal(ctx, "relay", "issue", "127.0.0.1:1", "r1", &refusal, None).await;
    }
    assert_eq!(journal().await.len(), 33 + 7, "the decider's refusals and the relay's own are the relay's");
    let left_out: Vec<_> = agent.evidence_refusals_not_recorded().into_iter().map(|p| (p.point, p.presenter, p.rate, p.queue_room)).collect();
    assert_eq!(left_out, [("gateway".to_string(), Some("loud".to_string()), 33, 0), ("gateway".to_string(), Some("relay".to_string()), 13, 0)]);
    mycelium_core::sim_seam::step_wall_clock_for_test(3_600_000);
    calls("loud", "tool:denied", ENFORCEMENT_POINT_MCP, 1).await;
    mycelium_core::sim_seam::step_wall_clock_for_test(0);
    assert_eq!(journal().await.len(), 33 + 7, "a wall clock that moved is no minute gone");
    ctx.refusal_rate.a_minute_later_for_test();
    calls("loud", "tool:denied", ENFORCEMENT_POINT_MCP, 1).await;
    let last = journal().await.pop().unwrap();
    assert!(last.checked.iter().any(|l| l.contains("refusals of loud at gateway answered and not recorded since its last record: 34 past its budget")), "{:?}", last.checked);
}

/// **The counts reach who has to see them** (#1079): `GET /stats` has the totals and no name, `GET /gateway/audit` names the
/// presenters.
#[tokio::test]
async fn the_refusals_left_out_are_on_stats_and_the_audit_route() {
    use super::super::evidence_journal::{EvidenceJournal, EvidenceProfile};
    let (port, http) = (alloc_port(), alloc_port());
    let mut cfg = GossipConfig::default();
    (cfg.bind_port, cfg.http_port, cfg.evidence_refusals_per_minute) = (port, Some(http), 1);
    let agent = GossipAgent::new(NodeId::new("127.0.0.1", port).unwrap(), cfg);
    agent.with_evidence_journal(EvidenceJournal::in_memory_for_test(EvidenceProfile::Strict));
    let tool = format!("tool:forbidden@{}", agent.node_id());
    agent.with_action_evaluator(Arc::new(
        ReferenceEvaluator::new("rev-shown").with_catalogue("cat-test", "1").map_action("tools/call", tool.clone()).prohibit(Rule::new("*", "tools/call", tool)),
    ));
    agent.start().await.unwrap();
    let _tool = agent.mcp().register_mcp_tool("forbidden", serde_json::json!({"type": "object"}), |_| async { Ok(serde_json::json!("ran")) });
    tokio::time::sleep(Duration::from_millis(50)).await;
    for _ in 0..5 {
        assert_eq!(tools_call(http, "forbidden", serde_json::json!({})).await["error"]["code"], -32030);
    }
    let get = |path: &'static str| async move { reqwest::get(format!("http://127.0.0.1:{http}{path}")).await.unwrap().json::<serde_json::Value>().await.unwrap() };
    let (stats, audit) = (get("/stats").await, get("/gateway/audit").await);
    agent.shutdown().await;
    assert_eq!(stats["evidence_refusals_not_recorded"], serde_json::json!({"queue_room": 0, "rate": 3}));
    let shown = &audit["refusals_not_recorded"];
    assert_eq!((&shown["presenters"], &shown["most"][0]["presenter"], &shown["most"][0]["rate"]), (&1.into(), &crate::PRINCIPAL_ANONYMOUS.into(), &3.into()), "{shown}");
}
