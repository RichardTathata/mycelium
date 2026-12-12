//! #974: an SDK application provides an MCP tool through the gateway — `GET /gateway/mcp/provide/{name}` registers the
//! tool on this node for as long as the stream is open, and hands it each call the node has admitted;
//! `POST /gateway/mcp/provide/respond` answers one. One test per promise of the issue's "Done when" list.

use crate::agent::call_mint_tests::{node, until, Opts};
use crate::{GossipAgent, GossipConfig, NodeId, ReferenceEvaluator, Rule};
use serde_json::{json, Value};
use std::sync::Arc;
use std::time::Duration;

fn alloc_port() -> u16 { crate::test_util::alloc_port() }

/// An open provide stream, read event by event.
struct Provided {
    resp: reqwest::Response,
    buf: String,
}

impl Provided {
    /// The next event `(name, data)`, or `None` when the stream ends or `ms` passes.
    async fn next(&mut self, ms: u64) -> Option<(String, Value)> {
        let deadline = tokio::time::Instant::now() + Duration::from_millis(ms);
        loop {
            if let Some(end) = self.buf.find("\n\n") {
                let frame: String = self.buf.drain(..end + 2).collect();
                let (mut event, mut data) = (String::new(), String::new());
                for line in frame.lines() {
                    if let Some(v) = line.strip_prefix("event:") { event = v.trim().to_string(); }
                    if let Some(v) = line.strip_prefix("data:") { data.push_str(v.trim()); }
                }
                if data.is_empty() { continue; } // a keep-alive comment
                return Some((event, serde_json::from_str(&data).unwrap()));
            }
            let chunk = tokio::time::timeout_at(deadline, self.resp.chunk()).await.ok()?.ok()??;
            self.buf.push_str(&String::from_utf8_lossy(&chunk));
        }
    }

    /// The next event named `name`; any other event first is a failure, so a test sees what it did not expect.
    async fn expect(&mut self, name: &str, ms: u64) -> Value {
        let (event, data) = self.next(ms).await.unwrap_or_else(|| panic!("no `{name}` event within {ms} ms"));
        assert_eq!(event, name, "{data}");
        data
    }
}

async fn provide_raw(base: &str, token: Option<&str>, name: &str, query: &[(&str, &str)]) -> reqwest::Response {
    let mut rb = reqwest::Client::new().get(format!("{base}/gateway/mcp/provide/{name}")).query(query);
    if let Some(t) = token {
        rb = rb.bearer_auth(t);
    }
    rb.send().await.unwrap()
}

/// Open a provide stream and read its `provided` event.
async fn provide(base: &str, token: Option<&str>, name: &str, query: &[(&str, &str)]) -> Provided {
    let resp = provide_raw(base, token, name, query).await;
    let status = resp.status();
    if status != 200 {
        panic!("the provide stream did not open: {status} {}", resp.text().await.unwrap_or_default());
    }
    let mut s = Provided { resp, buf: String::new() };
    let data = s.expect("provided", 5_000).await;
    assert_eq!(data["tool"], name, "{data}");
    s
}

async fn respond(base: &str, token: Option<&str>, body: Value) -> (u16, Value) {
    let mut rb = reqwest::Client::new().post(format!("{base}/gateway/mcp/provide/respond")).json(&body);
    if let Some(t) = token {
        rb = rb.bearer_auth(t);
    }
    let r = rb.send().await.unwrap();
    let status = r.status().as_u16();
    (status, r.json().await.unwrap_or(Value::Null))
}

async fn mcp(base: &str, token: Option<&str>, body: Value) -> Value {
    let mut rb = reqwest::Client::new().post(format!("{base}/mcp")).json(&body);
    if let Some(t) = token {
        rb = rb.bearer_auth(t);
    }
    let r = rb.send().await.unwrap();
    assert_eq!(r.status(), 200, "answered as JSON-RPC");
    r.json().await.unwrap()
}

fn call_body(tool: &str, args: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": 7, "method": "tools/call", "params": {"name": tool, "arguments": args}})
}

fn listed(list: &Value, tool: &str) -> Option<Value> {
    list["result"]["tools"].as_array()?.iter().find(|t| t["name"] == tool).cloned()
}

/// A started node with a gateway; `tokens` are its scoped tokens (none: an open gateway, every caller `anonymous`).
async fn gateway(tokens: Vec<crate::GatewayToken>) -> (Arc<GossipAgent>, String) {
    let gossip_port = alloc_port();
    let http_port = alloc_port();
    let mut cfg = GossipConfig::default();
    cfg.bind_port = gossip_port;
    cfg.http_port = Some(http_port);
    cfg.http_addr = "127.0.0.1".to_string();
    cfg.gateway_scoped_tokens = tokens;
    let agent = Arc::new(GossipAgent::new(NodeId::new("127.0.0.1", gossip_port).unwrap(), cfg));
    agent.start().await.unwrap();
    let base = format!("http://127.0.0.1:{http_port}");
    assert!(until(|| std::net::TcpStream::connect(("127.0.0.1", http_port)).is_ok(), Duration::from_secs(20)).await, "listening");
    (agent, base)
}

fn token(t: &str, scopes: &[&str]) -> crate::GatewayToken {
    crate::GatewayToken { token: t.into(), scopes: scopes.iter().map(|s| s.to_string()).collect() }
}

/// **Listed and called through `/mcp`.** A stream provides `lookup` with its schema and description: `tools/list`
/// lists it with both, and a client's `tools/call` reaches the stream as a `call` event — a 128-bit call id, the
/// caller's principal, the arguments — whose answer, posted to `provide/respond`, is the client's result.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_provided_tool_is_listed_and_called_through_mcp() {
    let (agent, base) = gateway(vec![]).await;
    let schema = r#"{"type":"object","properties":{"q":{"type":"string"}}}"#;
    let mut s = provide(&base, None, "lookup", &[("schema", schema), ("description", "Look a thing up")]).await;

    let list = mcp(&base, None, json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"})).await;
    let entry = listed(&list, "lookup").unwrap_or_else(|| panic!("listed: {list}"));
    assert_eq!(entry["description"], "Look a thing up", "{entry}");
    assert_eq!(entry["inputSchema"]["properties"]["q"]["type"], "string", "{entry}");

    let call = tokio::spawn({
        let base = base.clone();
        async move { mcp(&base, None, call_body("lookup", json!({"q": "moss"}))).await }
    });
    let ev = s.expect("call", 5_000).await;
    let call_id = ev["call_id"].as_str().expect("a call id").to_string();
    assert_eq!(call_id.len(), 32, "128 bits, 32 hex digits: {ev}");
    assert!(u128::from_str_radix(&call_id, 16).is_ok(), "{ev}");
    assert_eq!(ev["tool"], "lookup");
    assert_eq!(ev["principal"], crate::PRINCIPAL_ANONYMOUS);
    assert_eq!(ev["arguments"], json!({"q": "moss"}));
    assert!(ev.get("carried_mandate").is_some(), "the field is present (null without one): {ev}");

    let (status, v) = respond(&base, None, json!({"call_id": call_id, "result": {"found": true}})).await;
    assert_eq!((status, v["ok"].as_bool()), (200, Some(true)), "{v}");
    let answer = call.await.unwrap();
    assert!(answer["error"].is_null(), "{answer}");
    assert_eq!(answer["result"]["content"][0]["text"], r#"{"found":true}"#, "{answer}");

    // An error answer is the client's JSON-RPC error.
    let call = tokio::spawn({
        let base = base.clone();
        async move { mcp(&base, None, call_body("lookup", json!({"q": "none"}))).await }
    });
    let ev = s.expect("call", 5_000).await;
    let (status, _) = respond(&base, None, json!({"call_id": ev["call_id"], "error": "nothing found"})).await;
    assert_eq!(status, 200);
    let answer = call.await.unwrap();
    assert_eq!(answer["error"]["message"], "nothing found", "{answer}");
    agent.shutdown().await;
}

/// **Withdrawn when the stream ends, and a call it was handed is answered.** The stream holds a call when it closes:
/// the client is answered a JSON-RPC error at once, not left to its 30 s timeout; `tools/{name}/{node}` is withdrawn, so
/// the tool is no longer listed; and the name is free again for a new stream.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_tool_is_withdrawn_when_its_stream_ends_and_a_pending_call_is_answered() {
    let (agent, base) = gateway(vec![]).await;
    let mut s = provide(&base, None, "brief", &[]).await;
    let key = format!("tools/brief/{}", agent.node_id());
    assert!(mycelium_core::ops::kv_get(&agent.task_ctx, &key).is_some(), "registered");

    let call = tokio::spawn({
        let base = base.clone();
        async move { mcp(&base, None, call_body("brief", json!({}))).await }
    });
    let _ = s.expect("call", 5_000).await;
    let asked = std::time::Instant::now();
    drop(s);
    let answer = tokio::time::timeout(Duration::from_secs(10), call).await.expect("answered, not left to time out").unwrap();
    assert!(asked.elapsed() < Duration::from_secs(10));
    assert!(answer["error"]["message"].as_str().is_some_and(|m| m.contains("stream")), "{answer}");

    assert!(until(|| mycelium_core::ops::kv_get(&agent.task_ctx, &key).is_none(), Duration::from_secs(10)).await, "withdrawn");
    let list = mcp(&base, None, json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"})).await;
    assert!(listed(&list, "brief").is_none(), "no longer listed: {list}");
    // The name is free again.
    let again = provide(&base, None, "brief", &[]).await;
    drop(again);
    agent.shutdown().await;
}

/// **A name already held on this node is refused `409 tool_name_held`** (decision 2). Otherwise the newest
/// registration would serve the name (ER10) and a second registrant would take the first provider's calls. Held by an
/// in-process tool, or by another stream: both refused, and the holder still serves the name.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_name_held_on_this_node_is_refused_409() {
    let (agent, base) = gateway(vec![]).await;
    let _native = agent.mcp().register_mcp_tool("native", json!({"type": "object"}), |_| async { Ok(json!("native")) });
    let r = provide_raw(&base, None, "native", &[]).await;
    assert_eq!(r.status(), 409, "held by an in-process tool");
    let v: Value = r.json().await.unwrap();
    assert_eq!(v["error"], "tool_name_held", "{v}");
    let answer = mcp(&base, None, call_body("native", json!({}))).await;
    assert_eq!(answer["result"]["content"][0]["text"], r#""native""#, "the holder still serves: {answer}");

    let mut first = provide(&base, None, "streamed", &[]).await;
    let r = provide_raw(&base, None, "streamed", &[]).await;
    assert_eq!(r.status(), 409, "held by another stream");
    let v: Value = r.json().await.unwrap();
    assert_eq!(v["error"], "tool_name_held", "{v}");
    let call = tokio::spawn({
        let base = base.clone();
        async move { mcp(&base, None, call_body("streamed", json!({}))).await }
    });
    let ev = first.expect("call", 5_000).await;
    let (status, _) = respond(&base, None, json!({"call_id": ev["call_id"], "result": "first"})).await;
    assert_eq!(status, 200);
    assert_eq!(call.await.unwrap()["result"]["content"][0]["text"], r#""first""#, "the first stream still serves");
    agent.shutdown().await;
}

/// **Another principal cannot answer.** Two principals hold `mcp:provide`; a call handed to the first's stream is
/// refused to the second (`403 not_your_stream`) and stays waiting; the first answers it, and a second answer finds it
/// gone (`404 unknown_call`). A call id nobody was handed is `404` too.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn another_principal_cannot_answer_a_call() {
    let (agent, base) = gateway(vec![
        token("prov-1", &["mcp:provide"]),
        token("prov-2", &["mcp:provide"]),
        token("caller", &["mcp:invoke"]),
    ]).await;
    let mut s = provide(&base, Some("prov-1"), "ledger", &[]).await;
    let call = tokio::spawn({
        let base = base.clone();
        async move { mcp(&base, Some("caller"), call_body("ledger", json!({"n": 1}))).await }
    });
    let ev = s.expect("call", 5_000).await;
    assert!(ev["principal"].as_str().is_some_and(|p| p.starts_with("token:")), "the caller's principal: {ev}");

    let (status, v) = respond(&base, Some("prov-2"), json!({"call_id": ev["call_id"], "result": "forged"})).await;
    assert_eq!((status, v["error"].as_str()), (403, Some("not_your_stream")), "{v}");
    assert!(!call.is_finished(), "the call is still waiting for its provider");

    let (status, _) = respond(&base, Some("prov-1"), json!({"call_id": ev["call_id"], "result": "real"})).await;
    assert_eq!(status, 200);
    assert_eq!(call.await.unwrap()["result"]["content"][0]["text"], r#""real""#);
    let (status, v) = respond(&base, Some("prov-1"), json!({"call_id": ev["call_id"], "result": "again"})).await;
    assert_eq!((status, v["error"].as_str()), (404, Some("unknown_call")), "{v}");
    let (status, v) = respond(&base, Some("prov-1"), json!({"call_id": format!("{:032x}", 7u128), "result": 1})).await;
    assert_eq!((status, v["error"].as_str()), (404, Some("unknown_call")), "{v}");
    let (status, _) = respond(&base, Some("prov-1"), json!({"call_id": "zz", "result": 1})).await;
    assert_eq!(status, 400, "a call id that is not 32 hex digits");
    drop(s);
    agent.shutdown().await;
}

/// **A call the evaluator preflight refuses never reaches the stream.** An evaluator allows `tool:allowed@{node}` and
/// prohibits `tool:forbidden@{node}`: the forbidden call is answered the decision (-32030) and its stream is sent
/// nothing; the allowed one reaches its stream.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_call_the_preflight_refuses_never_reaches_the_stream() {
    let gossip_port = alloc_port();
    let http_port = alloc_port();
    let cert_dir = std::env::temp_dir().join(format!("mcp-provide-{http_port}"));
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
        ReferenceEvaluator::new("rev-provide")
            .with_catalogue("cat-provide", "1")
            .map_action("tools/call", format!("tool:allowed@{me}"))
            .map_action("tools/call", format!("tool:forbidden@{me}"))
            .allow(Rule::new(crate::PRINCIPAL_ANONYMOUS, "tools/call", format!("tool:allowed@{me}")))
            .prohibit(Rule::new("*", "tools/call", format!("tool:forbidden@{me}"))),
    ));
    agent.start().await.unwrap();
    assert!(until(|| std::net::TcpStream::connect(("127.0.0.1", http_port)).is_ok(), Duration::from_secs(20)).await);
    let base = format!("http://127.0.0.1:{http_port}");
    let mut forbidden = provide(&base, None, "forbidden", &[]).await;
    let mut allowed = provide(&base, None, "allowed", &[]).await;

    let answer = mcp(&base, None, call_body("forbidden", json!({}))).await;
    assert_eq!(answer["error"]["code"], -32030, "{answer}");
    assert_eq!(answer["error"]["data"]["reason"], "action_denied", "{answer}");
    assert!(forbidden.next(500).await.is_none(), "the refused call never reached the stream");

    let call = tokio::spawn({
        let base = base.clone();
        async move { mcp(&base, None, call_body("allowed", json!({}))).await }
    });
    let ev = allowed.expect("call", 5_000).await;
    let (status, _) = respond(&base, None, json!({"call_id": ev["call_id"], "result": "ok"})).await;
    assert_eq!(status, 200);
    assert!(call.await.unwrap()["error"].is_null());
    agent.shutdown().await;
    let _ = std::fs::remove_dir_all(&cert_dir);
}

/// **A call provider enforcement refuses never reaches the stream, and a declared stream is told when a call's
/// authority lapses.** Under a cancellable rule at an enforcing provider, a stream that did not declare
/// `stops_on_cancel` is not handed the call (refused `door_cannot_stop`, as a tool that cannot stop is). A declaring
/// stream is handed it; the gateway's cancel lapses its authority: the client is answered `cancelled`, the stream gets a
/// `cancel` event naming the call, and a later answer finds the call gone.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn provider_enforcement_refuses_before_the_stream_and_a_lapse_sends_cancel() {
    let n = Arc::new(node(Opts { mint: true, ..Opts::default() }).await);
    let base = format!("http://127.0.0.1:{}", n.http_port);

    let mut undeclared = provide(&base, Some("prov-secret"), "undeclared", &[]).await;
    let v = n.client_call("undeclared").await;
    assert_eq!(v["error"]["code"], -32031, "{v}");
    assert_eq!(v["error"]["data"]["detail"], "door_cannot_stop", "{v}");
    assert!(undeclared.next(500).await.is_none(), "the refused call never reached the stream");

    let mut declared = provide(&base, Some("prov-secret"), "declared", &[("stops_on_cancel", "true")]).await;
    let answered = tokio::spawn({
        let n = Arc::clone(&n);
        async move { n.client_call("declared").await }
    });
    let ev = declared.expect("call", 10_000).await;
    // What an in-process tool's `McpCall` carries: the mandate the client presented (none here), not the gateway's
    // minted `call:` mandate, which the provider verified before handing the call out.
    assert!(ev["carried_mandate"].is_null(), "{ev}");
    assert_eq!(ev["principal"], "token:gw/alice", "the caller's principal: {ev}");
    n.running(1).await;
    let term = n.ctx().call_issuer.issued_terms().pop().expect("minted");
    assert_eq!(crate::agent::call_issuer::revoke_call(n.ctx(), &term).await, Ok(true));
    let reply = tokio::time::timeout(Duration::from_secs(10), answered).await.expect("answered").unwrap();
    assert!(reply.to_string().contains("cancelled"), "{reply}");
    let cancel = declared.expect("cancel", 5_000).await;
    assert_eq!(cancel["call_id"], ev["call_id"], "{cancel}");
    let (status, v) = respond(&base, Some("prov-secret"), json!({"call_id": ev["call_id"], "result": "late"})).await;
    assert_eq!((status, v["error"].as_str()), (404, Some("unknown_call")), "{v}");
    n.a.shutdown().await;
    let _ = std::fs::remove_dir_all(&n.dir);
}

/// **The two closures stay closed** (`deprecations.md` §19 and §52): a raw write under `tools/` is refused to a
/// `kv:write` token, and `rpc/serve/mcp.invoke` to a `mesh:serve` token — and an `mcp:provide` token gets neither.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn raw_tools_writes_and_serving_mcp_invoke_are_still_refused() {
    let (agent, base) = gateway(vec![
        token("kvw", &["kv:write"]),
        token("srv", &["mesh:serve"]),
        token("prov", &["mcp:provide", "kv:write", "mesh:serve"]),
    ]).await;
    let key = format!("tools/forged/{}", agent.node_id());
    for t in ["kvw", "prov"] {
        let r = reqwest::Client::new().post(format!("{base}/gateway/kv")).bearer_auth(t)
            .json(&json!({"key": key, "value": "{}"})).send().await.unwrap();
        assert_eq!(r.status(), 403, "a raw tools/ write is refused to {t}");
        let r = reqwest::Client::new().get(format!("{base}/gateway/rpc/serve/mcp.invoke")).bearer_auth(t).send().await.unwrap();
        assert_eq!(r.status(), 403, "rpc/serve/mcp.invoke is refused to {t}");
    }
    let r = reqwest::Client::new().get(format!("{base}/gateway/rpc/serve/mcp.invoke")).bearer_auth("srv").send().await.unwrap();
    assert_eq!(r.status(), 403);
    assert!(mycelium_core::ops::kv_get(&agent.task_ctx, &key).is_none(), "nothing written");
    agent.shutdown().await;
}

/// **The scope `mcp:provide` is required** (decision 1), on both routes: `mesh:serve` (serving raw kinds) and
/// `mcp:invoke` (calling tools) are other powers and are refused naming it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn mcp_provide_is_its_own_scope() {
    use axum::http::Method;
    assert_eq!(super::authz::required_scope(&Method::GET, "/gateway/mcp/provide/{name}"), "mcp:provide");
    assert_eq!(super::authz::required_scope(&Method::POST, "/gateway/mcp/provide/respond"), "mcp:provide");
    let (agent, base) = gateway(vec![token("srv", &["mesh:serve"]), token("inv", &["mcp:invoke"]), token("prov", &["mcp:provide"])]).await;
    for t in ["srv", "inv"] {
        let r = provide_raw(&base, Some(t), "scoped", &[]).await;
        assert_eq!(r.status(), 403, "{t} cannot provide");
        let v: Value = r.json().await.unwrap();
        assert_eq!(v["required_scope"], "mcp:provide", "{v}");
        let (status, v) = respond(&base, Some(t), json!({"call_id": format!("{:032x}", 1u128), "result": 1})).await;
        assert_eq!((status, v["required_scope"].as_str()), (403, Some("mcp:provide")), "{t} cannot answer: {v}");
    }
    let s = provide(&base, Some("prov"), "scoped", &[]).await;
    drop(s);
    agent.shutdown().await;
}

/// **A name or schema the node would not register is refused by name, and nothing is registered**: a name outside
/// MCP's tool-name alphabet (`[A-Za-z0-9_.-]`, 1–128), the reserved `respond` (the answer route's path), and a schema
/// that is not a JSON object.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_invalid_name_or_schema_is_refused() {
    let (agent, base) = gateway(vec![]).await;
    let long = "x".repeat(129);
    for name in ["bad%20name", "a:b", long.as_str()] {
        let r = provide_raw(&base, None, name, &[]).await;
        assert_eq!(r.status(), 400, "{name}");
        let v: Value = r.json().await.unwrap();
        assert_eq!(v["error"], "invalid_tool_name", "{name}: {v}");
    }
    let r = provide_raw(&base, None, "respond", &[]).await;
    assert_eq!(r.status(), 400);
    let v: Value = r.json().await.unwrap();
    assert_eq!(v["error"], "invalid_tool_name", "{v}");
    for schema in ["[1]", "not json"] {
        let r = provide_raw(&base, None, "fine", &[("schema", schema)]).await;
        assert_eq!(r.status(), 400, "{schema}");
        let v: Value = r.json().await.unwrap();
        assert_eq!(v["error"], "invalid_schema", "{schema}: {v}");
    }
    assert!(crate::store::scan_kv_prefix(&agent.task_ctx.kv_state, "tools/").is_empty(), "nothing registered");
    agent.shutdown().await;
}
