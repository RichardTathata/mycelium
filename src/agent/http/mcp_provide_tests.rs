//! #974: an SDK application provides an MCP tool through the gateway — `POST /gateway/mcp/provide` registers the tool on
//! this node for as long as the stream is open, and hands it each call this node's own `/mcp` admitted;
//! `POST /gateway/mcp/provide/respond` answers one. One test per promise of the issue's "Done when" list, and one per
//! finding of its review (callable only through its own node's gateway, takeover, caps, `413`, the answer window, a
//! superseded stream, shutdown).

//!
//! The tests that need `tls` (the preflight, provider enforcement, two nodes) or scoped tokens (several principals, the
//! scope) run under `compliance`; the rest also run in a build without it (`--no-default-features --features gateway`),
//! where the caller context is unsigned.

#[cfg(feature = "compliance")]
use crate::agent::call_mint_tests::{node, Opts};
#[cfg(feature = "compliance")]
use crate::{ReferenceEvaluator, Rule};
use crate::{GossipAgent, GossipConfig, NodeId};
use serde_json::{json, Value};
use std::sync::Arc;
use std::time::Duration;

fn alloc_port() -> u16 { crate::test_util::alloc_port() }

async fn until(cond: impl Fn() -> bool, within: Duration) -> bool {
    let deadline = std::time::Instant::now() + within;
    while std::time::Instant::now() < deadline {
        if cond() {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    cond()
}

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

async fn provide_raw(base: &str, token: Option<&str>, body: Value) -> reqwest::Response {
    let mut rb = reqwest::Client::new().post(format!("{base}/gateway/mcp/provide")).json(&body);
    if let Some(t) = token {
        rb = rb.bearer_auth(t);
    }
    rb.send().await.unwrap()
}

/// The provide request for `name`, with `extra`'s fields.
fn request(name: &str, extra: Value) -> Value {
    let mut body = json!({"name": name});
    for (k, v) in extra.as_object().cloned().unwrap_or_default() {
        body[k] = v;
    }
    body
}

/// Open a provide stream and read its `provided` event.
async fn provide(base: &str, token: Option<&str>, name: &str, extra: Value) -> Provided {
    let resp = provide_raw(base, token, request(name, extra)).await;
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

#[cfg(feature = "compliance")]
fn token(t: &str, scopes: &[&str]) -> crate::GatewayToken {
    crate::GatewayToken { token: t.into(), scopes: scopes.iter().map(|s| s.to_string()).collect() }
}

/// **Listed and called through `/mcp`.** A stream provides `lookup` with its schema and description: `tools/list`
/// lists it with both, and a client's `tools/call` reaches the stream as a `call` event — a 128-bit call id, the
/// caller's principal, the arguments — whose answer, posted to `provide/respond`, is the client's result.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_provided_tool_is_listed_and_called_through_mcp() {
    let (agent, base) = gateway(vec![]).await;
    let schema = json!({"type": "object", "properties": {"q": {"type": "string"}}});
    let mut s = provide(&base, None, "lookup", json!({"schema": schema, "description": "Look a thing up"})).await;

    let list = mcp(&base, None, json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"})).await;
    let entry = listed(&list, "lookup").unwrap_or_else(|| panic!("listed: {list}"));
    assert_eq!(entry["description"], "Look a thing up", "{entry}");
    assert_eq!(entry["inputSchema"]["properties"]["q"]["type"], "string", "{entry}");
    assert!(entry["inputSchema"].get(crate::agent::mcp::GATEWAY_HOSTED).is_none(), "the marker is the record's, not the schema's: {entry}");
    let record = mycelium_core::ops::kv_get(&agent.task_ctx, &format!("tools/lookup/{}", agent.node_id())).unwrap();
    assert!(crate::agent::mcp::is_gateway_hosted(&record), "the record is marked gateway-hosted");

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
    let mut s = provide(&base, None, "brief", json!({})).await;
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
    let again = provide(&base, None, "brief", json!({})).await;
    drop(again);
    agent.shutdown().await;
}

/// **A name already held on this node is refused `409 tool_name_held`** (decision 2). Otherwise the newest
/// registration would serve the name (ER10) and a second registrant would take the first provider's calls. Held by an
/// in-process tool, or by another stream: both refused, and the holder still serves the name.
#[cfg(feature = "compliance")] // scoped tokens need `compliance`
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_name_held_on_this_node_is_refused_409() {
    let (agent, base) = gateway(vec![]).await;
    let _native = agent.mcp().register_mcp_tool("native", json!({"type": "object"}), |_| async { Ok(json!("native")) });
    let r = provide_raw(&base, None, request("native", json!({}))).await;
    assert_eq!(r.status(), 409, "held by an in-process tool");
    let v: Value = r.json().await.unwrap();
    assert_eq!(v["error"], "tool_name_held", "{v}");
    let answer = mcp(&base, None, call_body("native", json!({}))).await;
    assert_eq!(answer["result"]["content"][0]["text"], r#""native""#, "the holder still serves: {answer}");

    let (agent2, base2) = gateway(vec![token("prov-1", &["mcp:provide"]), token("prov-2", &["mcp:provide"]), token("caller", &["mcp:invoke"])]).await;
    let mut first = provide(&base2, Some("prov-1"), "streamed", json!({})).await;
    let r = provide_raw(&base2, Some("prov-2"), request("streamed", json!({}))).await;
    assert_eq!(r.status(), 409, "held by another principal's stream");
    let v: Value = r.json().await.unwrap();
    assert_eq!(v["error"], "tool_name_held", "{v}");
    let call = tokio::spawn({
        let base = base2.clone();
        async move { mcp(&base, Some("caller"), call_body("streamed", json!({}))).await }
    });
    let ev = first.expect("call", 5_000).await;
    let (status, _) = respond(&base2, Some("prov-1"), json!({"call_id": ev["call_id"], "result": "first"})).await;
    assert_eq!(status, 200);
    assert_eq!(call.await.unwrap()["result"]["content"][0]["text"], r#""first""#, "the first stream still serves");
    agent.shutdown().await;
    agent2.shutdown().await;
}

/// **Another principal cannot answer.** Two principals hold `mcp:provide`; a call handed to the first's stream is
/// refused to the second (`403 not_your_stream`) and stays waiting; the first answers it, and a second answer finds it
/// gone (`404 unknown_call`). A call id nobody was handed is `404` too.
#[cfg(feature = "compliance")] // scoped tokens need `compliance`
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn another_principal_cannot_answer_a_call() {
    let (agent, base) = gateway(vec![
        token("prov-1", &["mcp:provide"]),
        token("prov-2", &["mcp:provide"]),
        token("caller", &["mcp:invoke"]),
    ]).await;
    let mut s = provide(&base, Some("prov-1"), "ledger", json!({})).await;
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
#[cfg(feature = "compliance")]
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
    let mut forbidden = provide(&base, None, "forbidden", json!({})).await;
    let mut allowed = provide(&base, None, "allowed", json!({})).await;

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
#[cfg(feature = "compliance")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn provider_enforcement_refuses_before_the_stream_and_a_lapse_sends_cancel() {
    let n = Arc::new(node(Opts { mint: true, ..Opts::default() }).await);
    let base = format!("http://127.0.0.1:{}", n.http_port);

    let mut undeclared = provide(&base, Some("prov-secret"), "undeclared", json!({})).await;
    let v = n.client_call("undeclared").await;
    assert_eq!(v["error"]["code"], -32031, "{v}");
    assert_eq!(v["error"]["data"]["detail"], "door_cannot_stop", "{v}");
    assert!(undeclared.next(500).await.is_none(), "the refused call never reached the stream");

    let mut declared = provide(&base, Some("prov-secret"), "declared", json!({"stops_on_cancel": true})).await;
    let before = n.ctx().call_issuer.issued_terms();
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
    // The declared call's term: `issued_terms` is in no particular order and still holds the refused call's (#974's
    // second review, I2 — `.pop()` revoked the wrong term in half the runs).
    let term = n.ctx().call_issuer.issued_terms().into_iter().find(|t| !before.contains(t)).expect("the declared call's term was minted");
    assert_eq!(crate::agent::call_issuer::revoke_call(n.ctx(), &term).await, Ok(true));
    let reply = tokio::time::timeout(Duration::from_secs(10), answered).await.expect("answered").unwrap();
    assert!(reply.to_string().contains("cancelled"), "{reply}");
    let cancel = declared.expect("cancel", 5_000).await;
    assert_eq!(cancel["call_id"], ev["call_id"], "{cancel}");
    // A cancel is not called a lapse (#974's review): the node cannot tell the caller's cancel from a revocation here.
    assert_eq!(cancel["reason"], "cancelled", "{cancel}");
    let (status, v) = respond(&base, Some("prov-secret"), json!({"call_id": ev["call_id"], "result": "late"})).await;
    assert_eq!((status, v["error"].as_str()), (404, Some("unknown_call")), "{v}");
    n.a.shutdown().await;
    let _ = std::fs::remove_dir_all(&n.dir);
}

/// **The two closures stay closed** (`deprecations.md` §19 and §52): a raw write under `tools/` is refused to a
/// `kv:write` token, and `rpc/serve/mcp.invoke` to a `mesh:serve` token — and an `mcp:provide` token gets neither.
#[cfg(feature = "compliance")] // scoped tokens need `compliance`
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
#[cfg(feature = "compliance")] // scopes are enforced only with `compliance`
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn mcp_provide_is_its_own_scope() {
    use axum::http::Method;
    assert_eq!(super::authz::required_scope(&Method::POST, "/gateway/mcp/provide"), "mcp:provide");
    assert_eq!(super::authz::required_scope(&Method::POST, "/gateway/mcp/provide/respond"), "mcp:provide");
    let (agent, base) = gateway(vec![token("srv", &["mesh:serve"]), token("inv", &["mcp:invoke"]), token("prov", &["mcp:provide"])]).await;
    for t in ["srv", "inv"] {
        let r = provide_raw(&base, Some(t), request("scoped", json!({}))).await;
        assert_eq!(r.status(), 403, "{t} cannot provide");
        let v: Value = r.json().await.unwrap();
        assert_eq!(v["required_scope"], "mcp:provide", "{v}");
        let (status, v) = respond(&base, Some(t), json!({"call_id": format!("{:032x}", 1u128), "result": 1})).await;
        assert_eq!((status, v["required_scope"].as_str()), (403, Some("mcp:provide")), "{t} cannot answer: {v}");
    }
    let s = provide(&base, Some("prov"), "scoped", json!({})).await;
    drop(s);
    agent.shutdown().await;
}

/// **A request the node would not register is refused by name, and nothing is registered**: a name outside MCP's
/// tool-name alphabet (`[A-Za-z0-9_.-]`, 1–128), a schema that is not a JSON object, a description beside the schema
/// that differs from the schema's own, a body that is not the request (an unknown field, no name), and — `413`,
/// reachable now the schema is in the body (#974's review) — a body over the request bound.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_invalid_request_is_refused() {
    let (agent, base) = gateway(vec![]).await;
    let long = "x".repeat(129);
    for name in ["bad name", "a:b", "a/b", long.as_str(), ""] {
        let r = provide_raw(&base, None, request(name, json!({}))).await;
        assert_eq!(r.status(), 400, "{name}");
        let v: Value = r.json().await.unwrap();
        assert_eq!(v["error"], "invalid_tool_name", "{name}: {v}");
    }
    for schema in [json!([1]), json!("not an object")] {
        let r = provide_raw(&base, None, request("fine", json!({"schema": schema}))).await;
        assert_eq!(r.status(), 400, "{schema}");
        let v: Value = r.json().await.unwrap();
        assert_eq!(v["error"], "invalid_schema", "{schema}: {v}");
    }
    let r = provide_raw(&base, None, request("fine", json!({"schema": {"description": "mine"}, "description": "theirs"}))).await;
    assert_eq!(r.status(), 400);
    let v: Value = r.json().await.unwrap();
    assert_eq!(v["error"], "description_conflict", "{v}");
    for body in [json!({"name": "fine", "sceham": {}}), json!({"schema": {}})] {
        let r = provide_raw(&base, None, body.clone()).await;
        assert_eq!(r.status(), 400, "{body}");
        let v: Value = r.json().await.unwrap();
        assert_eq!(v["error"], "invalid_request", "{body}: {v}");
    }
    let big = json!({"type": "object", "description": "x".repeat(super::mcp_provide::MAX_PROVIDE_REQUEST_BYTES)});
    let r = provide_raw(&base, None, request("fine", json!({"schema": big}))).await;
    assert_eq!(r.status(), 413);
    let v: Value = r.json().await.unwrap();
    assert_eq!(v["error"], "request_too_large", "{v}");
    assert!(crate::store::scan_kv_prefix(&agent.task_ctx.kv_state, "tools/").is_empty(), "nothing registered");
    agent.shutdown().await;
}

/// **A stream-provided tool is callable only through its own node's gateway** (#974's review, finding 1). `g` provides
/// `lookup` through a stream; `p` does not. At `p`'s gateway: `tools/list` does not list `lookup`; `tools/call lookup`
/// is answered `tool not found` (the record passed over, not dispatched to `g` and refused there); and `g`'s stream is
/// handed nothing. (A name `p` provides is refused to `g`'s stream: `a_stream_never_takes_a_name_another_node_provides`.) A member's
/// direct `mcp.invoke` of `lookup` from `p` to `g` is refused by `g` (`gateway_hosted_tool`), its stream handed nothing.
/// Through `g`'s own gateway the tool is called as before.
#[cfg(feature = "compliance")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_stream_provided_tool_is_callable_only_through_its_own_nodes_gateway() {
    // Plain rules: no call needs a `call:` mandate.
    let (g, p, cert_dir) = crate::agent::call_mint_tests::pair(Opts { mint: true, plain: true, ..Opts::default() }).await;
    let g = Arc::new(g);
    let (g_base, p_base) = (format!("http://127.0.0.1:{}", g.http_port), format!("http://127.0.0.1:{}", p.http_port));
    let mut lookup = provide(&g_base, Some("prov-secret"), "lookup", json!({"stops_on_cancel": true})).await;
    let key = format!("tools/lookup/{}", g.a.node_id());
    assert!(until(|| p.kv(&key).is_some(), Duration::from_secs(20)).await, "p holds g's record of lookup");
    assert!(until(|| crate::agent::gateway_caller::gateway_sends_to(p.ctx(), g.a.node_id()), Duration::from_secs(20)).await, "p may send to g");

    let list = mcp(&p_base, Some("alice-secret"), json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"})).await;
    assert!(listed(&list, "lookup").is_none(), "p's gateway does not list g's stream-provided tool: {list}");
    assert!(listed(&list, "quick").is_some(), "p's own quick is listed: {list}");

    let v = p.client_call("lookup").await;
    assert_eq!(v["error"]["code"], -32601, "{v}");
    assert!(v["error"]["data"]["reason"].is_null(), "passed over at p, not dispatched to g and refused there: {v}");
    assert!(lookup.next(500).await.is_none(), "g's stream was handed nothing");


    // `p` acting for itself, and `p`'s gateway for its client — what a node that predates the marker sends.
    for principal in [p.gateway(), "token:gw/alice".to_string()] {
        let payload = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": "lookup", "arguments": {}}});
        let (framed, _) = crate::agent::gateway_caller::frame_minting(
            p.ctx(), g.a.node_id(), &principal, &["mcp:invoke".to_string()], "mcp.invoke",
            bytes::Bytes::from(payload.to_string()), None, None, None, None, p.now(),
        );
        let v = p.send(g.a.node_id(), framed.expect("fits")).await;
        assert_eq!(v["error"]["data"]["reason"], crate::agent::mcp::GATEWAY_HOSTED_REFUSED, "g refuses {principal}'s direct mcp.invoke: {v}");
        assert!(lookup.next(500).await.is_none(), "the refused call never reached the stream");
    }

    // Through g's own gateway, as before.
    let answered = tokio::spawn({
        let g = Arc::clone(&g);
        async move { g.client_call("lookup").await }
    });
    let ev = lookup.expect("call", 10_000).await;
    let (status, _) = respond(&g_base, Some("prov-secret"), json!({"call_id": ev["call_id"], "result": "found"})).await;
    assert_eq!(status, 200);
    let v = answered.await.unwrap();
    assert_eq!(v["result"]["content"][0]["text"], r#""found""#, "{v}");
    drop(lookup);
    g.a.shutdown().await;
    p.a.shutdown().await;
    let _ = std::fs::remove_dir_all(&cert_dir);
}

/// **The principal holding a name takes it over with a new stream; another principal is still refused** (#974's
/// review, finding 2: a reconnect after a dropped or half-open connection was answered `409` by the node's own stale
/// registration). The old stream is told `withdrawn` (`taken_over`) and ends; the call it held is answered an error,
/// and a late answer to it is `404`. The new stream serves the name, whose record stayed; when it ends, the record goes.
#[cfg(feature = "compliance")] // scoped tokens need `compliance`
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_same_principal_takes_its_name_over_and_another_principal_is_refused() {
    let (agent, base) = gateway(vec![
        token("prov-1", &["mcp:provide"]),
        token("prov-2", &["mcp:provide"]),
        token("caller", &["mcp:invoke"]),
    ]).await;
    let key = format!("tools/ledger/{}", agent.node_id());
    let mut old = provide(&base, Some("prov-1"), "ledger", json!({})).await;
    let held_call = tokio::spawn({
        let base = base.clone();
        async move { mcp(&base, Some("caller"), call_body("ledger", json!({"n": 1}))).await }
    });
    let held = old.expect("call", 5_000).await;

    let r = provide_raw(&base, Some("prov-2"), request("ledger", json!({}))).await;
    assert_eq!(r.status(), 409, "another principal");
    let v: Value = r.json().await.unwrap();
    assert_eq!(v["error"], "tool_name_held", "{v}");

    let mut new = provide(&base, Some("prov-1"), "ledger", json!({})).await;
    let w = old.expect("withdrawn", 5_000).await;
    assert_eq!(w["reason"], "taken_over", "{w}");
    assert!(old.next(2_000).await.is_none(), "the old stream ended");
    let answer = tokio::time::timeout(Duration::from_secs(10), held_call).await.expect("answered at once").unwrap();
    assert!(answer["error"]["message"].as_str().is_some_and(|m| m.contains("stream")), "{answer}");
    let (status, v) = respond(&base, Some("prov-1"), json!({"call_id": held["call_id"], "result": "late"})).await;
    assert_eq!((status, v["error"].as_str()), (404, Some("unknown_call")), "{v}");

    assert!(mycelium_core::ops::kv_get(&agent.task_ctx, &key).is_some(), "the record stayed: the old stream's end wrote nothing over the new one's");
    let call = tokio::spawn({
        let base = base.clone();
        async move { mcp(&base, Some("caller"), call_body("ledger", json!({"n": 2}))).await }
    });
    let ev = new.expect("call", 5_000).await;
    let (status, _) = respond(&base, Some("prov-1"), json!({"call_id": ev["call_id"], "result": "new"})).await;
    assert_eq!(status, 200);
    assert_eq!(call.await.unwrap()["result"]["content"][0]["text"], r#""new""#);
    drop(new);
    assert!(until(|| mycelium_core::ops::kv_get(&agent.task_ctx, &key).is_none(), Duration::from_secs(10)).await, "withdrawn with the new stream");
    agent.shutdown().await;
}

/// **Provide streams are capped per principal and per node** (#974's review, finding 3): one principal opens
/// `MAX_PROVIDED_PER_PRINCIPAL`, and its next is refused `429 too_many_provided_tools` while another principal still
/// opens one; at the node's cap (lowered for the test) every principal is refused; closing a stream frees its place.
#[cfg(feature = "compliance")] // scoped tokens need `compliance`
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn provide_streams_are_capped_per_principal_and_per_node() {
    use super::mcp_provide::{MAX_PROVIDED_PER_PRINCIPAL, TEST_MAX_PROVIDED_PER_NODE};
    let (agent, base) = gateway(vec![token("p1", &["mcp:provide"]), token("p2", &["mcp:provide"])]).await;
    let mut open = Vec::new();
    for i in 0..MAX_PROVIDED_PER_PRINCIPAL {
        open.push(provide(&base, Some("p1"), &format!("t{i}"), json!({})).await);
    }
    let r = provide_raw(&base, Some("p1"), request("one-more", json!({}))).await;
    assert_eq!(r.status(), 429, "the principal's cap");
    let v: Value = r.json().await.unwrap();
    assert_eq!(v["error"], "too_many_provided_tools", "{v}");
    let other = provide(&base, Some("p2"), "theirs", json!({})).await;

    TEST_MAX_PROVIDED_PER_NODE.pin().insert(agent.node_id().to_string(), MAX_PROVIDED_PER_PRINCIPAL + 1);
    let r = provide_raw(&base, Some("p2"), request("theirs-2", json!({}))).await;
    assert_eq!(r.status(), 429, "the node's cap");
    let v: Value = r.json().await.unwrap();
    assert_eq!(v["error"], "too_many_provided_tools", "{v}");

    drop(other);
    let key = format!("tools/theirs/{}", agent.node_id());
    assert!(until(|| mycelium_core::ops::kv_get(&agent.task_ctx, &key).is_none(), Duration::from_secs(10)).await, "closed");
    let again = provide(&base, Some("p2"), "theirs-2", json!({})).await;
    TEST_MAX_PROVIDED_PER_NODE.pin().remove(&agent.node_id().to_string());
    drop((open, again));
    agent.shutdown().await;
}

/// **An unanswered call ends before `/mcp`'s own wait** (#974's review): the node stops waiting for the stream at five
/// sixths of `/mcp`'s timeout, so the caller is answered the stream's error — not `/mcp`'s bare timeout — and the
/// stream is sent `cancel` (`timed_out`); a late answer is `404`.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_unanswered_call_times_out_before_mcps_own_wait() {
    let (agent, base) = gateway(vec![]).await;
    let me = agent.node_id().to_string();
    super::TEST_DISPATCH_TIMEOUT_MS.pin().insert(me.clone(), 1_800);
    let mut s = provide(&base, None, "sleepy", json!({})).await;
    let call = tokio::spawn({
        let base = base.clone();
        async move { mcp(&base, None, call_body("sleepy", json!({}))).await }
    });
    let ev = s.expect("call", 5_000).await;
    let cancel = s.expect("cancel", 5_000).await;
    assert_eq!((cancel["call_id"].clone(), cancel["reason"].as_str()), (ev["call_id"].clone(), Some("timed_out")), "{cancel}");
    let answer = call.await.unwrap();
    assert!(answer["error"]["message"].as_str().is_some_and(|m| m.contains("did not answer within")), "the stream's error, not /mcp's timeout: {answer}");
    let (status, v) = respond(&base, None, json!({"call_id": ev["call_id"], "result": "late"})).await;
    assert_eq!((status, v["error"].as_str()), (404, Some("unknown_call")), "{v}");
    super::TEST_DISPATCH_TIMEOUT_MS.pin().remove(&me);
    agent.shutdown().await;
}

/// **A stream whose registration no longer serves the name is told and ended** (#974's review): a later unconditional
/// registration of the name on the node (a Rust tool here; `connect_mcp_server` alike) serves it under ER10, so the
/// stream would wait for calls that never come. It is sent `withdrawn` (`superseded`) and ends; the Rust tool serves.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_superseded_stream_is_told_and_ended() {
    let (agent, base) = gateway(vec![]).await;
    let mut s = provide(&base, None, "shadowed", json!({})).await;
    let _native = agent.mcp().register_mcp_tool("shadowed", json!({"type": "object"}), |_| async { Ok(json!("native")) });
    let w = s.expect("withdrawn", 5_000).await;
    assert_eq!(w["reason"], "superseded", "{w}");
    assert!(s.next(2_000).await.is_none(), "the stream ended");
    let answer = mcp(&base, None, call_body("shadowed", json!({}))).await;
    assert_eq!(answer["result"]["content"][0]["text"], r#""native""#, "{answer}");
    agent.shutdown().await;
}

/// **A call the stream has not answered does not hold the node's shutdown** (#974's review): the handler stops waiting
/// when the node shuts down, so its tool loop ends at once rather than at the shutdown's 5 s bound.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_unanswered_call_does_not_hold_shutdown() {
    let (agent, base) = gateway(vec![]).await;
    let mut s = provide(&base, None, "stuck", json!({})).await;
    let _call = tokio::spawn({
        let base = base.clone();
        async move {
            let _ = reqwest::Client::new().post(format!("{base}/mcp")).json(&call_body("stuck", json!({}))).send().await;
        }
    });
    let _ = s.expect("call", 5_000).await;
    // The handler queues its `cancel` 500 ms after the shutdown: the stream must drain, not end at once (#974's fourth
    // review, finding 3 — without the hook the order was a race the old code could win).
    super::mcp_provide::TEST_SHUTDOWN_CANCEL_DELAY_MS.pin().insert(agent.node_id().to_string(), 500);
    let began = std::time::Instant::now();
    agent.shutdown().await;
    super::mcp_provide::TEST_SHUTDOWN_CANCEL_DELAY_MS.pin().remove(&agent.node_id().to_string());
    assert!(began.elapsed() < Duration::from_secs(4), "shutdown took {:?}", began.elapsed());
    // The stream's last word says why it ended (#974's second review, M4), after the held call's `cancel`.
    let mut seen = Vec::new();
    while let Some((event, data)) = s.next(2_000).await {
        seen.push((event, data["reason"].clone()));
    }
    // The held call's `cancel` is drained before the last word (#974's third review, minor 3).
    let seen: Vec<(&str, Option<&str>)> = seen.iter().map(|(e, r)| (e.as_str(), r.as_str())).collect();
    assert_eq!(seen, vec![("cancel", Some("shutting_down")), ("withdrawn", Some("shutting_down"))]);
}

/// **A stream never takes a name another node provides** (#974's second review, I1). Of two nodes, the stream is on the
/// one whose id sorts first — where key order would choose it. (a) A name another node's Rust tool provides is refused
/// `409 tool_name_held` at open. (b) A stream opened before another node's Rust tool of the name was registered serves
/// it no longer once that record arrives: its own node's `tools/call` goes to the Rust tool and `tools/list` lists the
/// Rust tool's schema; the stream is handed nothing.
#[cfg(feature = "compliance")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_stream_never_takes_a_name_another_node_provides() {
    let (g, p, cert_dir) = crate::agent::call_mint_tests::pair(Opts { mint: true, plain: true, ..Opts::default() }).await;
    let (first, second) = if g.a.node_id().to_string() < p.a.node_id().to_string() { (&g, &p) } else { (&p, &g) };
    let base = format!("http://127.0.0.1:{}", first.http_port);
    assert!(until(|| crate::agent::gateway_caller::gateway_sends_to(first.ctx(), second.a.node_id()), Duration::from_secs(20)).await);

    // (a) `p` provides `quick` (the fixture's Rust tool): a stream of it is refused, on either node but `p`.
    let g_base = format!("http://127.0.0.1:{}", g.http_port);
    super::mcp_provide::TEST_MAX_OPENS.pin().insert(g.a.node_id().to_string(), 1);
    let r = provide_raw(&g_base, Some("prov-secret"), request("quick", json!({}))).await;
    assert_eq!(r.status(), 409, "a name another node provides");
    let v: Value = r.json().await.unwrap();
    assert_eq!(v["error"], "tool_name_held", "{v}");
    // Counted against the rate limit, as any refusal that does not pass with time (#974's seventh review).
    let r = provide_raw(&g_base, Some("prov-secret"), request("quick", json!({}))).await;
    assert_eq!(r.status(), 429, "the refusal was counted");
    super::mcp_provide::TEST_MAX_OPENS.pin().remove(&g.a.node_id().to_string());

    // (b) The stream first; then the other node's Rust tool, as if its record had been late.
    let mut s = provide(&base, Some("prov-secret"), "late", json!({})).await;
    // After the stream's first check has looked and found no other provider: only a change of `late`'s records makes it
    // look again (#974's sixth review, minor 3).
    tokio::time::sleep(Duration::from_millis(1_500)).await;
    let _rust = second.a.mcp().register_mcp_tool("late", json!({"type": "object", "description": "the Rust tool"}), |_| async { Ok(json!("rust")) });
    let key = format!("tools/late/{}", second.a.node_id());
    assert!(until(|| first.kv(&key).is_some(), Duration::from_secs(20)).await, "the Rust tool's record reached the stream's node");
    let list = mcp(&base, Some("alice-secret"), json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"})).await;
    let entry = listed(&list, "late").unwrap_or_else(|| panic!("listed: {list}"));
    assert_eq!(entry["description"], "the Rust tool", "listed as the Rust tool: {entry}");
    let v = tokio::time::timeout(Duration::from_secs(10), first.client_call("late")).await.expect("answered");
    assert_eq!(v["result"]["content"][0]["text"], r#""rust""#, "the Rust tool served it: {v}");
    // Handed nothing, and told why it is no longer needed (#974's third review, minor 2).
    let w = s.expect("withdrawn", 5_000).await;
    assert_eq!(w["reason"], "provided_elsewhere", "{w}");
    drop(s);
    g.a.shutdown().await;
    p.a.shutdown().await;
    let _ = std::fs::remove_dir_all(&cert_dir);
}

/// **Too many opens are refused `429 provide_rate_limited`** at the route (#974's third review, I-A; the counting is
/// `opens_are_rate_limited_per_principal`): the window's limit (lowered for the test) reached, a further open of any
/// name is refused.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn too_many_opens_are_refused_429_at_the_route() {
    let (agent, base) = gateway(vec![]).await;
    super::mcp_provide::TEST_MAX_OPENS.pin().insert(agent.node_id().to_string(), 2);
    let a = provide(&base, None, "r1", json!({})).await;
    let b = provide(&base, None, "r2", json!({})).await;
    let r = provide_raw(&base, None, request("r3", json!({}))).await;
    assert_eq!(r.status(), 429);
    let v: Value = r.json().await.unwrap();
    assert_eq!(v["error"], "provide_rate_limited", "{v}");
    super::mcp_provide::TEST_MAX_OPENS.pin().remove(&agent.node_id().to_string());
    drop((a, b));
    agent.shutdown().await;
}

/// **A body the client stops sending is `400 request_unreadable`, not `413`** (#974's second review, M7): the
/// request announces more bytes than it sends, then closes its side.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_body_cut_short_is_unreadable_not_too_large() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let (agent, base) = gateway(vec![]).await;
    let addr = base.trim_start_matches("http://").to_string();
    let mut sock = tokio::net::TcpStream::connect(&addr).await.unwrap();
    sock.write_all(b"POST /gateway/mcp/provide HTTP/1.1\r\nHost: x\r\nContent-Type: application/json\r\nContent-Length: 100\r\n\r\n{\"name\":").await.unwrap();
    sock.shutdown().await.unwrap();
    let mut answer = String::new();
    let _ = tokio::time::timeout(Duration::from_secs(10), sock.read_to_string(&mut answer)).await;
    assert!(answer.starts_with("HTTP/1.1 400") && answer.contains("request_unreadable"), "{answer}");
    agent.shutdown().await;
}

/// Frame a `tools/call` of `tool` from this node's gateway to itself as `/mcp` frames it, its caller context issued
/// at `issued_at_ms` (HLC); framing it records its local dispatch.
#[cfg(feature = "compliance")]
fn frame_to_self(agent: &GossipAgent, tool: &str, issued_at_ms: u64) -> bytes::Bytes {
    let payload = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": tool, "arguments": {}}});
    let (framed, _) = crate::agent::gateway_caller::frame_minting(
        &agent.task_ctx, agent.node_id(), crate::PRINCIPAL_ANONYMOUS, &["mcp:invoke".to_string()], "mcp.invoke",
        bytes::Bytes::from(payload.to_string()), None, None, None, None, issued_at_ms,
    );
    framed.expect("fits")
}

/// Deliver `framed` to this node as its gateway's dispatch would.
#[cfg(feature = "compliance")]
async fn deliver(agent: &GossipAgent, framed: bytes::Bytes) -> Value {
    let reply = crate::agent::rpc::rpc_call_framed(&agent.task_ctx, agent.node_id().clone(), Arc::from("mcp.invoke"), framed, Duration::from_secs(10))
        .await.expect("a reply");
    serde_json::from_slice(&reply).unwrap()
}

/// **A call whose dispatch began longer ago than the answer window is refused, never handed to the stream** (#974's
/// fourth review, findings 1 and 2; fifth review, M5/M6). The dispatch is recorded as begun 7.5 s ago with a 6 s wait (a
/// 5 s window) — the dispatcher's own wait, not `/mcp`'s 30 s. It is answered at once that no time was left.
#[cfg(feature = "compliance")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_call_dispatched_longer_ago_than_the_window_is_refused() {
    let (agent, base) = gateway(vec![]).await;
    let mut s = provide(&base, None, "stale", json!({})).await;
    let framed = frame_to_self(&agent, "stale", agent.task_ctx.hlc.decision_now_ms());
    let began = mycelium_core::sim_seam::mono_instant().checked_sub(Duration::from_millis(7_500)).expect("the clock runs");
    crate::agent::gateway_caller::test_record_self_dispatch(&agent.task_ctx, &framed, began, Duration::from_secs(6));
    let v = deliver(&agent, framed).await;
    assert!(v["error"]["message"].as_str().is_some_and(|m| m.contains("no time was left")), "{v}");
    assert!(s.next(500).await.is_none(), "never handed to the stream");
    agent.shutdown().await;
}

/// **The node's clock moving does not change the window** (#974's fourth review, finding 1): a call whose caller
/// context reads 100 s old on the HLC — as after a peer's clock moved this node's forward — but whose dispatch began
/// just now is handed to the stream: the window runs on the monotonic clock from the dispatch, not on the HLC.
#[cfg(feature = "compliance")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_hlc_jump_does_not_change_the_window() {
    let (agent, base) = gateway(vec![]).await;
    let mut s = provide(&base, None, "jumped", json!({})).await;
    let framed = frame_to_self(&agent, "jumped", agent.task_ctx.hlc.decision_now_ms() - 100_000);
    crate::agent::gateway_caller::test_record_self_dispatch(&agent.task_ctx, &framed, mycelium_core::sim_seam::mono_instant(), Duration::from_secs(6));
    let agent2 = Arc::clone(&agent);
    let call = tokio::spawn(async move { deliver(&agent2, framed).await });
    let ev = s.expect("call", 5_000).await;
    let (status, _) = respond(&base, None, json!({"call_id": ev["call_id"], "result": "served"})).await;
    assert_eq!(status, 200);
    let v = call.await.unwrap();
    assert_eq!(v["result"]["content"][0]["text"], r#""served""#, "{v}");
    agent.shutdown().await;
}

/// **A call whose dispatcher has stopped waiting is dropped unanswered** (#974's fifth review, I1; seventh review, 4):
/// no dispatch is recorded for it — its dispatcher returned (timed out, or its client went) — so nobody would read an
/// answer; it never reaches the stream, and no reply is sent. The record-everything design fell back to the call's HLC
/// issue time and handed it out.
#[cfg(feature = "compliance")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_call_whose_dispatcher_returned_is_dropped() {
    let (agent, base) = gateway(vec![]).await;
    let mut s = provide(&base, None, "orphan", json!({})).await;
    let framed = frame_to_self(&agent, "orphan", agent.task_ctx.hlc.decision_now_ms());
    let reply = crate::agent::rpc::rpc_call_framed(&agent.task_ctx, agent.node_id().clone(), Arc::from("mcp.invoke"), framed, Duration::from_secs(2)).await;
    assert!(reply.is_err(), "no reply: {reply:?}");
    assert!(s.next(500).await.is_none(), "never handed to the stream");
    agent.shutdown().await;
}

/// **The dispatch record lives exactly as long as its dispatcher waits** (#974's fifth review, I1; sixth to eighth
/// reviews): after calls of a Rust tool through `/mcp` the node holds no record; while a gateway-hosted call is in flight
/// it holds one, **claimed** (so a second delivery finds it taken); once the call completes, none. Recording every
/// self-addressed frame left one per call for good.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_dispatch_record_lives_only_while_its_dispatcher_waits() {
    let (agent, base) = gateway(vec![]).await;
    let _native = agent.mcp().register_mcp_tool("native", json!({"type": "object"}), |_| async { Ok(json!("native")) });
    let records = || agent.task_ctx.self_dispatches.pin().len();
    for _ in 0..5 {
        let v = mcp(&base, None, call_body("native", json!({}))).await;
        assert!(v["error"].is_null(), "{v}");
    }
    assert_eq!(records(), 0, "none left by the Rust tool's calls");
    let mut s = provide(&base, None, "hosted", json!({})).await;
    let call = tokio::spawn({
        let base = base.clone();
        async move { mcp(&base, None, call_body("hosted", json!({}))).await }
    });
    let ev = s.expect("call", 5_000).await;
    let claimed: Vec<bool> = agent.task_ctx.self_dispatches.pin().iter().map(|(_, &(_, _, _, taken))| taken.is_some()).collect();
    assert_eq!(claimed, vec![true], "one record while the call is in flight, claimed by the tool loop");
    let (status, _) = respond(&base, None, json!({"call_id": ev["call_id"], "result": "done"})).await;
    assert_eq!(status, 200);
    assert!(call.await.unwrap()["error"].is_null());
    assert!(until(|| records() == 0, Duration::from_secs(5)).await, "none once it completed");
    agent.shutdown().await;
}

/// **A refused open allocates nothing, and stays counted** (#974's sixth review, 1): opens of a name a Rust tool holds
/// are refused `409 tool_name_held` without registering an `mcp.invoke` receiver — the kind's receiver count is
/// unchanged after twenty — and they count against the rate limit (lowered for the test), so the loop is throttled.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn refused_opens_allocate_nothing_and_are_throttled() {
    let (agent, base) = gateway(vec![]).await;
    let _native = agent.mcp().register_mcp_tool("taken", json!({"type": "object"}), |_| async { Ok(json!("native")) });
    let receivers = || agent.task_ctx.signal_handlers.handler_count("mcp.invoke");
    let before = receivers();
    for _ in 0..20 {
        let r = provide_raw(&base, None, request("taken", json!({}))).await;
        assert_eq!(r.status(), 409);
    }
    assert_eq!(receivers(), before, "no receiver registered for a refused open");
    super::mcp_provide::TEST_MAX_OPENS.pin().insert(agent.node_id().to_string(), 2);
    let r = provide_raw(&base, None, request("taken", json!({}))).await;
    assert_eq!(r.status(), 429, "the held refusals were counted");
    let v: Value = r.json().await.unwrap();
    assert_eq!(v["error"], "provide_rate_limited", "{v}");
    super::mcp_provide::TEST_MAX_OPENS.pin().remove(&agent.node_id().to_string());
    agent.shutdown().await;
}

/// **Settling and held, through the route** (#974's sixth review, 2): another principal's closed stream whose
/// registration is still live (kept by a test hook, as while it is withdrawn) refuses `409 tool_name_settling`; once a
/// Rust tool registered since holds the name, the refusal is `409 tool_name_held`.
#[cfg(feature = "compliance")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_closed_streams_live_registration_is_settling_and_a_rust_tool_is_held() {
    use super::mcp_provide::TEST_KEEP_CLOSED_HANDLES;
    let (agent, base) = gateway(vec![token("p1", &["mcp:provide"]), token("p2", &["mcp:provide"])]).await;
    TEST_KEEP_CLOSED_HANDLES.pin().insert("kept".to_string(), None);
    let s = provide(&base, Some("p1"), "kept", json!({})).await;
    drop(s);
    assert!(until(|| TEST_KEEP_CLOSED_HANDLES.pin().get("kept").is_some_and(Option::is_some), Duration::from_secs(10)).await,
        "the stream closed, its handle kept");
    let r = provide_raw(&base, Some("p2"), request("kept", json!({}))).await;
    assert_eq!(r.status(), 409);
    let v: Value = r.json().await.unwrap();
    assert_eq!(v["error"], "tool_name_settling", "the closed stream's registration holds the name: {v}");
    let _rust = agent.mcp().register_mcp_tool("kept", json!({"type": "object"}), |_| async { Ok(json!("rust")) });
    let r = provide_raw(&base, Some("p2"), request("kept", json!({}))).await;
    assert_eq!(r.status(), 409);
    let v: Value = r.json().await.unwrap();
    assert_eq!(v["error"], "tool_name_held", "a Rust tool registered since holds it: {v}");
    TEST_KEEP_CLOSED_HANDLES.pin().remove("kept");
    agent.shutdown().await;
}

/// **A call whose dispatcher stopped waiting never reaches the stream, though time is left on its window** (#974's
/// sixth review, minor 9; seventh review, 2): call A (through `/mcp`) is handed out and held 3 s; call B, through
/// `rpc_call_as` with a 30 s wait, queues behind it, and its dispatching task is aborted after 0.5 s — as a client that
/// went away. When A is answered, B's window (25 s) still has time on it, but its dispatcher's record went with the
/// dispatch: B is dropped unanswered, never handed to the stream. (The sixth review's version gave B a 1 s wait, whose
/// window was already spent, so it passed whether or not the record was removed.)
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_queued_call_whose_dispatcher_gave_up_never_reaches_the_stream() {
    let (agent, base) = gateway(vec![]).await;
    let mut s = provide(&base, None, "queued", json!({})).await;
    let a = tokio::spawn({
        let base = base.clone();
        async move { mcp(&base, None, call_body("queued", json!({"n": "a"}))).await }
    });
    let ev = s.expect("call", 5_000).await;
    assert_eq!(ev["arguments"]["n"], "a");
    let b = tokio::spawn({
        let agent = Arc::clone(&agent);
        async move {
            let caller = crate::agent::gateway_caller::ResolvedPrincipal {
                principal: crate::PRINCIPAL_ANONYMOUS.to_string(), scopes: vec!["mcp:invoke".to_string()], subject_token: None,
            };
            let _ = agent.service().rpc_call_as(
                Some(&caller), agent.node_id().clone(), "mcp.invoke",
                call_body("queued", json!({"n": "b"})).to_string().into_bytes(), Duration::from_secs(30),
            ).await;
        }
    });
    tokio::time::sleep(Duration::from_millis(500)).await;
    // Not vacuous (#974's eighth review, M2): B's dispatch is recorded and waiting, beside A's claimed one.
    assert_eq!(agent.task_ctx.self_dispatches.pin().len(), 2, "A's record and B's");
    b.abort();
    let _ = b.await;
    tokio::time::sleep(Duration::from_millis(2_500)).await;
    let (status, _) = respond(&base, None, json!({"call_id": ev["call_id"], "result": "a"})).await;
    assert_eq!(status, 200);
    assert!(a.await.unwrap()["error"].is_null());
    assert!(s.next(1_500).await.is_none(), "B never reached the stream");
    agent.shutdown().await;
}

/// **A second delivery of one envelope is never handed out or answered; the caller gets the real answer** (#974's
/// seventh review, 3a and 4; eighth review). The first delivery is handed to the stream, and the tool loop **claimed** its
/// dispatch record, so a delivery of the same envelope finds it taken and is dropped unanswered. The second delivery is
/// handed nothing and answered nothing; the first's caller receives the stream's real answer. The test's node has no TLS
/// identity (`gateway()` sets no `[tls]`), so its envelopes are unsigned and the replay window — which skips unsigned
/// envelopes — does not stop the duplicate: the claim does. On a node with a TLS identity the replay window drops it
/// first (`the_mcp_tool_loop_drops_a_replay_unanswered`).
#[cfg(feature = "compliance")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_second_delivery_is_dropped_unanswered_and_the_caller_gets_the_real_answer() {
    let (agent, base) = gateway(vec![]).await;
    let mut s = provide(&base, None, "twice", json!({})).await;
    let framed = frame_to_self(&agent, "twice", agent.task_ctx.hlc.decision_now_ms());
    let id = crate::agent::gateway_caller::test_record_self_dispatch(
        &agent.task_ctx, &framed, mycelium_core::sim_seam::mono_instant(), Duration::from_secs(30),
    );
    let send = |wait| {
        let (ctx, me, framed) = (Arc::clone(&agent.task_ctx), agent.node_id().clone(), framed.clone());
        tokio::spawn(async move { crate::agent::rpc::rpc_call_framed(&ctx, me, Arc::from("mcp.invoke"), framed, Duration::from_secs(wait)).await })
    };
    let first = send(10);
    let ev = s.expect("call", 5_000).await;
    assert!(agent.task_ctx.self_dispatches.pin().get(&id).is_some_and(|&(_, _, _, taken)| taken.is_some()),
        "the tool loop claimed the record: a second delivery finds it taken");
    let second = send(3);
    let (status, _) = respond(&base, None, json!({"call_id": ev["call_id"], "result": "real"})).await;
    assert_eq!(status, 200);
    let v: Value = serde_json::from_slice(&first.await.unwrap().expect("a reply")).unwrap();
    assert_eq!(v["result"]["content"][0]["text"], r#""real""#, "the caller got the real answer: {v}");
    assert!(s.next(1_000).await.is_none(), "the second delivery was never handed out");
    let dropped = second.await.unwrap();
    assert!(dropped.is_err(), "the second delivery was answered nothing: {dropped:?}");
    assert_eq!(agent.task_ctx.gateway_hosted_dropped.load(std::sync::atomic::Ordering::Relaxed), 1, "the second delivery is counted once");
    agent.shutdown().await;
}

/// **A dispatcher that gives up while the provider's checks run never has its call handed out** (#974's eighth review,
/// I1). The tool loop claims B's record, then holds 2 s (a test hook, as a slow provider check or a deferred seat claim
/// does); B's dispatcher (30 s wait) is aborted 0.5 s in, its guard removing the record. When the check ends, B's window
/// still has ~22 s, but nobody waits: the call is dropped unanswered and counted, never handed to the stream. Taking
/// the record at the claim, with no check before the handler, handed B out.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_dispatcher_that_gives_up_during_the_providers_checks_never_reaches_the_stream() {
    let (agent, base) = gateway(vec![]).await;
    let mut s = provide(&base, None, "checked", json!({})).await;
    crate::agent::mcp::TEST_HOLD_AFTER_CLAIM_MS.pin().insert(agent.node_id().to_string(), 2_000);
    let b = tokio::spawn({
        let agent = Arc::clone(&agent);
        async move {
            let caller = crate::agent::gateway_caller::ResolvedPrincipal {
                principal: crate::PRINCIPAL_ANONYMOUS.to_string(), scopes: vec!["mcp:invoke".to_string()], subject_token: None,
            };
            let _ = agent.service().rpc_call_as(
                Some(&caller), agent.node_id().clone(), "mcp.invoke",
                call_body("checked", json!({})).to_string().into_bytes(), Duration::from_secs(30),
            ).await;
        }
    });
    tokio::time::sleep(Duration::from_millis(500)).await;
    let claimed: Vec<bool> = agent.task_ctx.self_dispatches.pin().iter().map(|(_, &(_, _, _, taken))| taken.is_some()).collect();
    assert_eq!(claimed, vec![true], "the loop claimed B's record and is in its check");
    b.abort();
    let _ = b.await;
    assert!(s.next(3_500).await.is_none(), "B never reached the stream");
    assert_eq!(agent.task_ctx.gateway_hosted_dropped.load(std::sync::atomic::Ordering::Relaxed), 1, "dropped and counted");
    crate::agent::mcp::TEST_HOLD_AFTER_CLAIM_MS.pin().remove(&agent.node_id().to_string());
    agent.shutdown().await;
}
