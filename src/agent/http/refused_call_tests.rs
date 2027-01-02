//! A refusal by the provider's node is an error at every door that hands on a provider's reply, and what an application answers is its result,
//! whatever it looks like.

use crate::capability::Capability;
use crate::{GossipAgent, GossipConfig, NodeId, RpcError};
use bytes::Bytes;
use serde_json::{json, Value};
use std::{sync::Arc, time::Duration};

/// Exactly what a node's refusal holds.
const LOOKS_LIKE_ONE: &str = r#"{"error":"the forecast service is down","reason":"not_a_named_gateway","data":{"reason":"not_a_named_gateway"}}"#;

/// The provider answers by what it is asked: `refuse` and `cancelled` as a node refuses, `result` with the same words as a result.
async fn fleet_of_one() -> (Arc<GossipAgent>, String) {
    let (port, http) = (crate::test_util::alloc_port(), crate::test_util::alloc_port());
    let mut cfg = GossipConfig::default();
    cfg.bind_port = port;
    cfg.http_port = Some(http);
    let agent = Arc::new(GossipAgent::new(NodeId::new("127.0.0.1", port).unwrap(), cfg).with_a2a());
    agent.start().await.unwrap();
    for kind in ["door.probe", "skill.invoke", "mcp.invoke", "llm.invoke"] {
        let (a, mut rx) = (Arc::clone(&agent), agent.service().rpc_rx(kind));
        tokio::spawn(async move {
            while let Some(req) = rx.recv().await {
                match &req.payload()[..] {
                    b"result" => a.service().rpc_respond(&req, LOOKS_LIKE_ONE),
                    b"cancelled" => crate::agent::rpc::rpc_refuse_ctx(&a.task_ctx, &req, super::served_call::cancelled_body("test")),
                    _ => crate::agent::rpc::rpc_refuse_ctx(&a.task_ctx, &req, LOOKS_LIKE_ONE),
                }
            }
        });
    }
    (agent, format!("http://127.0.0.1:{http}"))
}

#[tokio::test]
async fn a_refusal_is_an_error_at_every_door_and_a_result_is_none() {
    use base64::Engine as _;
    let b64 = |s: &str| base64::engine::general_purpose::STANDARD.encode(s);
    let (agent, base) = fleet_of_one().await;
    let _held = agent.capabilities().advertise_capability(Capability::new("demo", "probe"), Duration::from_secs(30));
    crate::agent::capability_ops::until_advertised(&agent.task_ctx, "demo", "probe").await;
    let (http, me) = (reqwest::Client::new(), agent.node_id().to_string());
    let post = |path: &str, body: Value| {
        let sent = http.post(format!("{base}{path}")).json(&body).send();
        async move {
            let r = sent.await.unwrap();
            (r.status().as_u16(), r.json::<Value>().await.unwrap())
        }
    };
    let call = |ask: &str| post("/gateway/rpc/call", json!({ "target": me, "method": "door.probe", "payload_b64": b64(ask), "timeout_secs": 5 }));
    let scatter = |ask: &str| post("/gateway/scatter", json!({ "targets": [me], "method": "door.probe", "payload_b64": b64(ask), "min_ok": 1, "timeout_secs": 5 }));
    let reliable = |ask: &str| post("/gateway/overlay/emit_reliable", json!({ "target": me, "kind": "door.probe", "payload_b64": b64(ask), "timeout_secs": 5 }));
    let skill = |ask: &str| post("/a2a", json!({ "jsonrpc": "2.0", "id": 1, "method": "tasks/send",
        "params": { "id": format!("t-{ask}"), "skillId": "demo/probe", "message": { "role": "user", "parts": [{ "type": "text", "text": ask }] } } }));
    let direct = |ask: &'static str| { let a = Arc::clone(&agent); async move { a.service().rpc_call(a.node_id().clone(), "door.probe", Bytes::from_static(ask.as_bytes()), Duration::from_secs(5)).await } };

    let mut wrong = Vec::new();
    let mut check = |what: &str, right: bool, got: String| if !right { wrong.push(format!("{what}: {got}")) };

    // Refused.
    let (status, v) = call("refuse").await;
    check("rpc/call", status == 403 && v["ok"] == false && v["error"] == "refused_by_provider" && v["reason"] == "not_a_named_gateway"
        && v["detail"] == "the forecast service is down" && v["data"]["reason"] == "not_a_named_gateway", format!("{status} {v}"));
    let (status, v) = scatter("refuse").await;
    check("scatter", status == 504 && v["ok"] == false && v["replies"] == json!([]) && v["refused"][0]["reason"] == "not_a_named_gateway", format!("{status} {v}"));
    let (status, v) = reliable("refuse").await;
    check("emit_reliable", status == 403 && v["reason"] == "not_a_named_gateway" && v.get("ack").is_none(), format!("{status} {v}"));
    let (_, v) = skill("refuse").await;
    check("a2a", v["error"]["code"] == -32003 && v["error"]["data"]["reason"] == "not_a_named_gateway", v.to_string());
    let got = direct("refuse").await;
    check("a member's own call", matches!(&got, Err(RpcError::Refused(r)) if r.reason == "not_a_named_gateway" && !r.may_have_run()), format!("{got:?}"));

    let _ = agent.kv().set(format!("tools/probe/{me}"), b"{}".to_vec());
    let (_, v) = post("/mcp", json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": { "name": "probe", "arguments": {} } })).await;
    check("mcp", v["id"] == 1 && v["error"]["code"] == -32003 && v["error"]["data"]["reason"] == "not_a_named_gateway", v.to_string());
    #[cfg(feature = "llm")]
    {
        let prompt = json!({ "ns": "demo", "name": "probe", "input": "x" });
        let (status, v) = post("/gateway/llm/call", prompt.clone()).await;
        check("llm/call", status == 403 && v["error"] == "refused_by_provider" && v["reason"] == "not_a_named_gateway", format!("{status} {v}"));
        let text = http.post(format!("{base}/gateway/llm/stream")).json(&prompt).send().await.unwrap().text().await.unwrap();
        let v: Value = text.lines().find_map(|l| l.strip_prefix("data:")).and_then(|d| serde_json::from_str(d.trim()).ok()).unwrap_or_default();
        check("llm/stream", v["type"] == "error" && v["error"] == "refused_by_provider" && v["reason"] == "not_a_named_gateway", text);
    }

    // Stopped while it ran: no refusal that says that nothing ran.
    let (status, v) = call("cancelled").await;
    check("rpc/call, stopped", status == 409 && v["reason"] == "cancelled", format!("{status} {v}"));
    let got = direct("cancelled").await;
    check("a member's own call, stopped", matches!(&got, Err(RpcError::Refused(r)) if r.may_have_run()), format!("{got:?}"));

    // The same words as an application's result.
    let same = |v: &Value| *v == json!(b64(LOOKS_LIKE_ONE));
    let (status, v) = call("result").await;
    check("rpc/call, a result", status == 200 && v["ok"] == true && same(&v["result_b64"]), format!("{status} {v}"));
    let (status, v) = scatter("result").await;
    check("scatter, a result", status == 200 && same(&v["replies"][0]["result_b64"]), format!("{status} {v}"));
    let (status, v) = reliable("result").await;
    check("emit_reliable, a result", status == 200 && v["ack"] == "acknowledged", format!("{status} {v}"));
    let (_, v) = skill("result").await;
    check("a2a, a result", v["result"]["status"]["state"] == "completed" && v["result"]["artifacts"][0]["parts"][0]["text"] == LOOKS_LIKE_ONE, v.to_string());
    let got = direct("result").await;
    check("a member's own call, a result", matches!(&got, Ok(b) if b == LOOKS_LIKE_ONE), format!("{got:?}"));

    agent.shutdown().await;
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// An application refuses with a name of its own.
#[tokio::test]
async fn an_application_can_refuse_a_call() {
    let (agent, _) = fleet_of_one().await;
    let (a, mut rx) = (Arc::clone(&agent), agent.service().rpc_rx("app.kind"));
    tokio::spawn(async move { while let Some(req) = rx.recv().await { a.service().rpc_refuse(&req, "closed_on_sunday", "come back tomorrow"); } });
    let got = agent.service().rpc_call(agent.node_id().clone(), "app.kind", Bytes::from_static(b"x"), Duration::from_secs(5)).await;
    agent.shutdown().await;
    let Err(RpcError::Refused(r)) = got else { panic!("{got:?}") };
    assert_eq!((r.reason.as_str(), r.message.as_str(), r.data), ("closed_on_sunday", "come back tomorrow", Value::Null));
}

/// **A bulk call whose result has a refusal's words runs once, and its caller has the result**: it is the application's, in whatever form.
#[tokio::test]
async fn a_bulk_result_with_the_words_of_a_refusal_is_a_result() {
    use crate::CallerError::UnknownSigner;
    let (agent, _) = fleet_of_one().await;
    let forms = [
        json!({ "jsonrpc": "2.0", "id": 7, "error": { "code": -32022, "message": format!("caller context refused: {UnknownSigner}"), "data": { "reason": UnknownSigner.code() } } }),
        json!({ "error": "caller_context_refused", "detail": UnknownSigner.to_string() }),
    ];
    let (ran, r) = { let ran = Arc::new(std::sync::atomic::AtomicUsize::new(0)); (Arc::clone(&ran), ran) };
    let _serving = agent.service().bulk_serve("t.echo", move |_, p| { r.fetch_add(1, std::sync::atomic::Ordering::SeqCst); async move { p } });
    let mut got = Vec::new();
    for form in &forms {
        got.push(agent.service().bulk_call(agent.node_id().clone(), "t.echo", Bytes::from(form.to_string()), Duration::from_secs(8)).await.map(|b| serde_json::from_slice::<Value>(&b).unwrap()));
    }
    agent.shutdown().await;
    assert_eq!((got, ran.load(std::sync::atomic::Ordering::SeqCst)), (forms.map(Ok).to_vec(), 2), "TWICE, or LOST");
}

/// **Without `[tls]` a refused bulk call is not sent again**: no provider keeps its id there, and any member can make the refusal up.
#[tokio::test]
async fn a_refused_bulk_call_is_not_sent_again_without_tls() {
    let (agent, _) = fleet_of_one().await;
    let mut tickets = agent.mesh().signal_rx(crate::signal::signal_kind::INVOKE_BULK);
    let (a, came) = (Arc::clone(&agent), Arc::new(std::sync::atomic::AtomicUsize::new(0)));
    let n = Arc::clone(&came);
    tokio::spawn(async move {
        while let Some(ticket) = tickets.recv().await {
            n.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            crate::agent::rpc::rpc_refuse_ctx(&a.task_ctx, &ticket.into(), crate::agent::rpc::caller_refusal_body(&crate::CallerError::UnknownSigner));
        }
    });
    let got = agent.service().bulk_call(agent.node_id().clone(), "t.echo", Bytes::from_static(b"x"), Duration::from_secs(8)).await;
    agent.shutdown().await;
    assert!(matches!(&got, Err(crate::BulkError::Refused(r)) if r.reason == "unknown_signer"), "{got:?}");
    assert_eq!(came.load(std::sync::atomic::Ordering::SeqCst), 1, "TWICE: the ticket was sent again");
}
