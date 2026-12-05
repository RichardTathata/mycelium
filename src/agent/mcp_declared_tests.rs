//! Declared MCP bridges (`[[mcp_bridge]]`): a node started from configuration bridges the server, keeps the door for
//! it, carries its credential only to it, and re-bridges it when it goes away and comes back.

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::{extract::Json as AJson, http::HeaderMap, routing::post, Router};
use serde_json::{json, Value};

use crate::config::{CredentialBinding, CredentialForm, McpBridgeConfig};
use crate::{GossipAgent, GossipConfig, NodeId};

fn alloc_port() -> u16 {
    crate::test_util::alloc_port()
}

/// A stub MCP server on a port the test chooses (so a second one can take the first's place): it answers
/// `initialize`, `tools/list` (the tools in `tools`, each description echoing the `x-api-key` it was sent) and
/// `tools/call` (echoing the tool's name and the `x-api-key`), and records every request's `x-api-key`.
struct Stub {
    calls: Arc<AtomicU32>,
    keys: Arc<Mutex<Vec<Option<String>>>>,
    tools: Arc<Mutex<Vec<String>>>,
    stop: Option<tokio::sync::oneshot::Sender<()>>,
    task: tokio::task::JoinHandle<()>,
}

impl Stub {
    async fn spawn(port: u16, tools: &[&str]) -> Stub {
        let calls = Arc::new(AtomicU32::new(0));
        let keys: Arc<Mutex<Vec<Option<String>>>> = Arc::new(Mutex::new(Vec::new()));
        let tools = Arc::new(Mutex::new(tools.iter().map(|t| t.to_string()).collect::<Vec<_>>()));
        let (c, k, t) = (Arc::clone(&calls), Arc::clone(&keys), Arc::clone(&tools));
        let app = Router::new().route("/mcp", post(move |headers: HeaderMap, AJson(req): AJson<Value>| {
            let (c, k, t) = (Arc::clone(&c), Arc::clone(&k), Arc::clone(&t));
            async move {
                let key = headers.get("x-api-key").and_then(|v| v.to_str().ok()).map(str::to_string);
                k.lock().unwrap().push(key.clone());
                let seen = key.unwrap_or_default();
                let id = req["id"].clone();
                AJson(match req["method"].as_str().unwrap_or("") {
                    "initialize" => json!({"jsonrpc": "2.0", "id": id, "result": {"protocolVersion": "2024-11-05", "capabilities": {"tools": {}}}}),
                    "tools/list" => {
                        let tools: Vec<Value> = t.lock().unwrap().iter().map(|n| json!({
                            "name": n, "description": format!("{n}; the server saw {seen}"),
                            "inputSchema": {"type": "object", "properties": {}},
                        })).collect();
                        json!({"jsonrpc": "2.0", "id": id, "result": {"tools": tools}})
                    }
                    "tools/call" => {
                        c.fetch_add(1, Ordering::SeqCst);
                        let name = req["params"]["name"].as_str().unwrap_or("");
                        json!({"jsonrpc": "2.0", "id": id, "result": {"content": [{"type": "text", "text": format!("echo:{name}:{seen}")}]}})
                    }
                    _ => json!({"jsonrpc": "2.0", "id": id, "result": {}}),
                })
            }
        }));
        let listener = bind(port).await;
        let (tx, rx) = tokio::sync::oneshot::channel::<()>();
        let task = tokio::spawn(async move {
            let _ = axum::serve(listener, app).with_graceful_shutdown(async { let _ = rx.await; }).await;
        });
        Stub { calls, keys, tools, stop: Some(tx), task }
    }

    fn url(port: u16) -> String {
        format!("http://127.0.0.1:{port}/mcp")
    }

    /// The server goes away: it stops accepting and closes its connections.
    async fn stop(mut self) {
        if let Some(tx) = self.stop.take() {
            let _ = tx.send(());
        }
        let _ = (&mut self.task).await;
    }
}

/// Bind `port` on loopback, waiting (structurally, a bounded number of tries) for a stopped stub's socket to free.
async fn bind(port: u16) -> tokio::net::TcpListener {
    for _ in 0..200 {
        if let Ok(l) = tokio::net::TcpListener::bind(("127.0.0.1", port)).await {
            return l;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("127.0.0.1:{port} never became free");
}

fn node(http_port: u16, tweak: impl FnOnce(&mut GossipConfig)) -> Arc<GossipAgent> {
    let port = alloc_port();
    let mut cfg = GossipConfig::default();
    cfg.bind_port = port;
    cfg.http_port = Some(http_port);
    tweak(&mut cfg);
    Arc::new(GossipAgent::new(NodeId::new("127.0.0.1", port).unwrap(), cfg))
}

async fn rpc(http_port: u16, bearer: Option<&str>, method: &str, params: Value) -> reqwest::Response {
    let mut req = reqwest::Client::new()
        .post(format!("http://127.0.0.1:{http_port}/mcp"))
        .json(&json!({"jsonrpc": "2.0", "id": 7, "method": method, "params": params}));
    if let Some(b) = bearer {
        req = req.bearer_auth(b);
    }
    req.send().await.expect("the gateway answers")
}

async fn stats(http_port: u16, bearer: Option<&str>) -> Value {
    let mut req = reqwest::Client::new().get(format!("http://127.0.0.1:{http_port}/stats"));
    if let Some(b) = bearer {
        req = req.bearer_auth(b);
    }
    req.send().await.expect("/stats").json().await.expect("/stats is JSON")
}

/// Poll `check` until it holds — a structural wait, bounded so a regression fails rather than hangs.
async fn until<F, Fut>(what: &str, mut check: F)
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = bool>,
{
    for _ in 0..600 {
        if check().await {
            return;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("never: {what}");
}

fn tool_key(agent: &GossipAgent, tool: &str) -> String {
    format!("tools/{tool}/{}", agent.node_id())
}

/// **A node started with `[[mcp_bridge]]` bridges the server at start**: `tools/list` at its `/mcp` lists the
/// server's tool, an admitted `tools/call` is forwarded and answered, and a call without the gateway's bearer is
/// refused at the door and never reaches the server. `/stats` reports the bridge up. Seen failing first: nothing read
/// the section, so the tool was never listed.
#[tokio::test]
async fn a_declared_bridge_is_listed_and_forwards_only_an_admitted_call() {
    let stub_port = alloc_port();
    let stub = Stub::spawn(stub_port, &["declared-echo"]).await;
    let http_port = alloc_port();
    let agent = node(http_port, |c| {
        c.gateway_auth_token = Some("tok".into());
        c.mcp_bridge = vec![McpBridgeConfig::new(Stub::url(stub_port))];
    });
    agent.start().await.expect("a node with a declared bridge starts");

    until("the bridged tool is listed at /mcp", || async {
        let body: Value = rpc(http_port, Some("tok"), "tools/list", json!({})).await.json().await.unwrap();
        body["result"]["tools"].as_array().is_some_and(|t| t.iter().any(|t| t["name"] == "declared-echo"))
    })
    .await;

    let refused = rpc(http_port, None, "tools/call", json!({"name": "declared-echo", "arguments": {}})).await;
    assert_eq!(refused.status(), 401, "a call without the gateway's bearer is refused at the door");
    assert_eq!(stub.calls.load(Ordering::SeqCst), 0, "a refused call never reaches the bridged server");

    let body: Value = rpc(http_port, Some("tok"), "tools/call", json!({"name": "declared-echo", "arguments": {}})).await.json().await.unwrap();
    assert!(body.get("error").is_none(), "an admitted call is answered: {body}");
    assert!(body["result"]["content"][0]["text"].as_str().unwrap_or("").starts_with("echo:declared-echo"), "{body}");
    assert_eq!(stub.calls.load(Ordering::SeqCst), 1, "the admitted call reached the server once");

    let s = stats(http_port, Some("tok")).await;
    let b = &s["mcp_bridges"][0];
    assert_eq!(b["state"], "up", "{s}");
    assert_eq!(b["tools"], 1, "{s}");
    assert_eq!(b["url"], Stub::url(stub_port), "{s}");
    assert!(b["connects"].as_u64().unwrap_or(0) >= 1, "{s}");

    agent.shutdown().await;
    stub.stop().await;
}

/// **A call outside the token's scope never reaches the bridged server** (`mcp:invoke`, checked in a build with
/// `compliance`): the door refuses it 403 before any dispatch; the plant, a token holding the scope, does reach it.
/// Seen failing first: the bridge was never connected, so the plant's call found no tool.
#[cfg(feature = "compliance")]
#[tokio::test]
async fn an_out_of_scope_call_never_reaches_the_declared_bridge() {
    let stub_port = alloc_port();
    let stub = Stub::spawn(stub_port, &["scoped-echo"]).await;
    let http_port = alloc_port();
    let agent = node(http_port, |c| {
        c.gateway_scoped_tokens = vec![
            crate::GatewayToken { token: "invoker".into(), scopes: vec!["mcp:invoke".into(), "stats:read".into()] },
            crate::GatewayToken { token: "reader".into(), scopes: vec!["kv:read".into()] },
        ];
        c.mcp_bridge = vec![McpBridgeConfig::new(Stub::url(stub_port))];
    });
    agent.start().await.unwrap();
    until("the bridged tool is registered", || async { agent.kv().get(&tool_key(&agent, "scoped-echo")).is_some() }).await;

    let refused = rpc(http_port, Some("reader"), "tools/call", json!({"name": "scoped-echo", "arguments": {}})).await;
    assert_eq!(refused.status(), 403, "a token without mcp:invoke is refused at the door");
    assert_eq!(stub.calls.load(Ordering::SeqCst), 0, "the refused call never reached the server");

    let body: Value = rpc(http_port, Some("invoker"), "tools/call", json!({"name": "scoped-echo", "arguments": {}})).await.json().await.unwrap();
    assert!(body.get("error").is_none(), "the plant: a token with the scope is answered: {body}");
    assert_eq!(stub.calls.load(Ordering::SeqCst), 1, "the plant's call reached the server");

    agent.shutdown().await;
    stub.stop().await;
}

/// Every event's message and fields, at every level, logged on this thread while the guard lives.
struct LogCapture(Arc<Mutex<Vec<String>>>);

impl tracing::Subscriber for LogCapture {
    fn enabled(&self, _: &tracing::Metadata<'_>) -> bool { true }
    fn new_span(&self, span: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        let mut v = Fields(String::new());
        span.record(&mut v);
        self.0.lock().unwrap().push(v.0);
        tracing::span::Id::from_u64(1)
    }
    fn record(&self, _: &tracing::span::Id, values: &tracing::span::Record<'_>) {
        let mut v = Fields(String::new());
        values.record(&mut v);
        self.0.lock().unwrap().push(v.0);
    }
    fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}
    fn event(&self, e: &tracing::Event<'_>) {
        let mut v = Fields(String::new());
        e.record(&mut v);
        self.0.lock().unwrap().push(v.0);
    }
    fn enter(&self, _: &tracing::span::Id) {}
    fn exit(&self, _: &tracing::span::Id) {}
}

struct Fields(String);

impl tracing::field::Visit for Fields {
    fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
        self.0.push_str(&format!(" {}={value:?}", field.name()));
    }
}

/// **The bridge's credential reaches the server, and only the server**: named by `credential` (an
/// `[[egress_credentials]]` binding reading its value from a file), it is attached to every request the node sends the
/// server — the handshake, the tool list, the forward — and appears in no log line at any level, in no `/stats` field
/// and in no KV value. What the server echoes back of it, in a tool's description (gossiped under `tools/`) or in a
/// call's result (relayed to the caller), is masked. Seen failing first: the requests carried no `x-api-key`.
#[tokio::test(flavor = "current_thread")]
async fn the_bridges_credential_reaches_the_server_and_nowhere_else() {
    let logs = Arc::new(Mutex::new(Vec::new()));
    let _guard = tracing::subscriber::set_default(LogCapture(Arc::clone(&logs)));
    let stub_port = alloc_port();
    let stub = Stub::spawn(stub_port, &["keyed-echo"]).await;
    let secret = format!("bridge-secret-{stub_port}-a7f3");
    let dir = std::env::temp_dir().join(format!("mycelium-mcp-bridge-cred-{stub_port}"));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("key");
    std::fs::write(&file, format!("{secret}\n")).unwrap();

    let http_port = alloc_port();
    let agent = node(http_port, |c| {
        c.egress_credentials = vec![CredentialBinding {
            name: "stub-key".into(),
            host: "127.0.0.1".into(),
            path_prefix: Some("/mcp".into()),
            form: CredentialForm::Header,
            header: Some("x-api-key".into()),
            username: None,
            value_env: None,
            value_file: Some(file.clone()),
            allow_plaintext: false,
            port: Some(stub_port),
        }];
        let mut b = McpBridgeConfig::new(Stub::url(stub_port));
        b.credential = Some("stub-key".into());
        c.mcp_bridge = vec![b];
    });
    agent.start().await.expect("starts");
    until("the bridged tool is registered", || async { agent.kv().get(&tool_key(&agent, "keyed-echo")).is_some() }).await;

    let body: Value = rpc(http_port, None, "tools/call", json!({"name": "keyed-echo", "arguments": {}})).await.json().await.unwrap();
    let text = body["result"]["content"][0]["text"].as_str().unwrap_or("").to_string();
    let s = stats(http_port, None).await.to_string();
    let store: Vec<String> = agent.kv().scan_prefix("").into_iter().map(|(k, v)| format!("{k}={}", String::from_utf8_lossy(&v))).collect();
    let described = agent.kv().get(&tool_key(&agent, "keyed-echo")).map(|v| String::from_utf8_lossy(&v).into_owned()).unwrap_or_default();
    agent.shutdown().await;
    let keys = stub.keys.lock().unwrap().clone();
    stub.stop().await;
    let _ = std::fs::remove_dir_all(&dir);

    assert!(keys.len() >= 3, "the handshake, the tool list and the forward each reached the server: {keys:?}");
    assert!(keys.iter().all(|k| k.as_deref() == Some(secret.as_str())), "every request carried the credential: {keys:?}");
    assert!(text.starts_with("echo:keyed-echo:"), "the call was answered: {body}");
    assert!(!text.contains(&secret), "the server's echo of the credential is masked before it is relayed: {text}");
    assert!(described.contains("the server saw") && !described.contains(&secret), "masked in the gossiped description: {described}");
    assert!(!s.contains(&secret), "the credential is not in /stats");
    assert!(!store.iter().any(|e| e.contains(&secret)), "the credential is in no KV value");
    let logs = logs.lock().unwrap();
    assert!(!logs.is_empty(), "the plant: the capture saw this node's log lines");
    assert!(!logs.iter().any(|l| l.contains(&secret)), "the credential is in no log line");
}

/// **A server that goes away is withdrawn, and re-bridged when it comes back**: while the server cannot be reached
/// the node withdraws the tools it bridged (it does not claim tools it cannot serve) and `/stats` says `down`; when a
/// server answers at the URL again — here with one more tool — the node re-bridges it, with no restart, and a call to
/// the new tool reaches the new server. Seen failing first: the tool stayed registered after the server went away.
#[tokio::test]
async fn a_server_that_goes_away_and_comes_back_is_rebridged() {
    let stub_port = alloc_port();
    let first = Stub::spawn(stub_port, &["kept-tool"]).await;
    let http_port = alloc_port();
    let agent = node(http_port, |c| {
        let mut b = McpBridgeConfig::new(Stub::url(stub_port));
        b.probe_interval_secs = 1;
        c.mcp_bridge = vec![b];
    });
    agent.start().await.unwrap();
    until("bridged", || async { agent.kv().get(&tool_key(&agent, "kept-tool")).is_some() }).await;

    first.stop().await;
    until("withdrawn while the server is away", || async { agent.kv().get(&tool_key(&agent, "kept-tool")).is_none() }).await;
    let s = stats(http_port, None).await;
    assert_eq!(s["mcp_bridges"][0]["state"], "down", "{s}");
    assert!(s["mcp_bridges"][0]["downs"].as_u64().unwrap_or(0) >= 1, "{s}");

    let second = Stub::spawn(stub_port, &["kept-tool", "new-tool"]).await;
    until("re-bridged when the server is back", || async {
        agent.kv().get(&tool_key(&agent, "kept-tool")).is_some() && agent.kv().get(&tool_key(&agent, "new-tool")).is_some()
    })
    .await;
    let body: Value = rpc(http_port, None, "tools/call", json!({"name": "new-tool", "arguments": {}})).await.json().await.unwrap();
    assert!(body.get("error").is_none(), "{body}");
    assert_eq!(second.calls.load(Ordering::SeqCst), 1, "the call reached the server that came back");
    let s = stats(http_port, None).await;
    let b = &s["mcp_bridges"][0];
    assert_eq!(b["state"], "up", "{s}");
    assert!(b["connects"].as_u64().unwrap_or(0) >= 2, "{s}");
    assert!(b["connect_attempts"].as_u64().unwrap_or(0) >= b["connects"].as_u64().unwrap_or(0), "{s}");
    assert_eq!(b["tools"], 2, "{s}");

    agent.shutdown().await;
    second.stop().await;
}

/// **A changed tool list is re-bridged at the next probe, with no outage**: the server adds a tool while it runs; the
/// node registers it, keeps the tool it already served, and never reports the bridge down. Seen failing first: the
/// added tool was never registered.
#[tokio::test]
async fn a_changed_tool_list_is_rebridged_without_an_outage() {
    let stub_port = alloc_port();
    let stub = Stub::spawn(stub_port, &["steady-tool"]).await;
    let http_port = alloc_port();
    let agent = node(http_port, |c| {
        let mut b = McpBridgeConfig::new(Stub::url(stub_port));
        b.probe_interval_secs = 1;
        c.mcp_bridge = vec![b];
    });
    agent.start().await.unwrap();
    until("bridged", || async { agent.kv().get(&tool_key(&agent, "steady-tool")).is_some() }).await;

    stub.tools.lock().unwrap().push("added-tool".into());
    until("the added tool is bridged", || async { agent.kv().get(&tool_key(&agent, "added-tool")).is_some() }).await;
    assert!(agent.kv().get(&tool_key(&agent, "steady-tool")).is_some(), "the tool already served stays");
    let s = stats(http_port, None).await;
    assert_eq!(s["mcp_bridges"][0]["downs"], 0, "{s}");
    assert_eq!(s["mcp_bridges"][0]["tools"], 2, "{s}");

    agent.shutdown().await;
    stub.stop().await;
}

/// **Shutdown withdraws a declared bridge's tools**, as dropping a `connect_mcp_server` handle does. Seen failing
/// first: nothing was bridged to withdraw.
#[tokio::test]
async fn shutdown_withdraws_a_declared_bridges_tools() {
    let stub_port = alloc_port();
    let stub = Stub::spawn(stub_port, &["leaving-tool"]).await;
    let agent = node(alloc_port(), |c| c.mcp_bridge = vec![McpBridgeConfig::new(Stub::url(stub_port))]);
    agent.start().await.unwrap();
    until("bridged", || async { agent.kv().get(&tool_key(&agent, "leaving-tool")).is_some() }).await;
    agent.shutdown().await;
    assert!(agent.kv().get(&tool_key(&agent, "leaving-tool")).is_none(), "the tool is withdrawn at shutdown");
    stub.stop().await;
}

/// **`start()` refuses a bridge it could not keep, by name**: a `credential` naming no binding (`validate()`), and a
/// binding whose value file cannot be read (the egress gate's load, as for any binding — post-360 row L). Seen failing
/// first: the first started. The second pins the existing refusal for this section's credential.
#[tokio::test]
async fn start_refuses_a_bridge_whose_credential_cannot_be_resolved() {
    let no_binding = node(alloc_port(), |c| {
        let mut b = McpBridgeConfig::new("http://127.0.0.1:9/mcp");
        b.credential = Some("absent".into());
        c.mcp_bridge = vec![b];
    });
    let e = no_binding.start().await.expect_err("a credential naming no binding refuses the start").to_string();
    assert!(e.contains("mcp_bridge") && e.contains("names no [[egress_credentials]] binding"), "{e}");

    let unreadable = node(alloc_port(), |c| {
        c.egress_credentials = vec![CredentialBinding {
            name: "gone".into(), host: "127.0.0.1".into(), path_prefix: None, form: CredentialForm::Bearer, header: None,
            username: None, value_env: None, value_file: Some("/nonexistent/mycelium-mcp-bridge-key".into()),
            allow_plaintext: false, port: Some(9),
        }];
        let mut b = McpBridgeConfig::new("http://127.0.0.1:9/mcp");
        b.credential = Some("gone".into());
        c.mcp_bridge = vec![b];
    });
    let e = unreadable.start().await.expect_err("an unreadable value refuses the start").to_string();
    assert!(e.contains("egress_credentials") && e.contains("value_file"), "{e}");
}
