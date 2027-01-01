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
        let handler = post(move |headers: HeaderMap, AJson(req): AJson<Value>| {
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
        });
        // `/mcp` and anything under it, so a URL can carry a path of its own.
        let app = Router::new().route("/mcp", handler.clone()).route("/mcp/{*rest}", handler);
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
    assert_eq!(b["url"], format!("http://127.0.0.1:{stub_port}"), "the origin only (#905's review, B): {s}");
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
            crate::GatewayToken::new("invoker", vec!["mcp:invoke".into(), "stats:read".into()]),
            crate::GatewayToken::new("reader", vec!["kv:read".into()]),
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
    // Never the default: with one subscriber alone another test's thread can switch a log line off for all (test_util's `Warnings`).
    let _second = tracing::Dispatch::new(LogCapture(Arc::default()));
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
        c.egress_credentials = vec![{
            let mut binding = CredentialBinding::new("stub-key", "127.0.0.1", CredentialForm::Header);
            binding.path_prefix = Some("/mcp".into());
            binding.header = Some("x-api-key".into());
            binding.value_file = Some(file.clone());
            binding.port = Some(stub_port);
            binding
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
    // ER10's order, pinned: the steady tool's key is never tombstoned while the bridge swaps registrations — the new
    // one is made before the old one is dropped.
    let mut watch = agent.kv().subscribe(tool_key(&agent, "steady-tool"));
    let gaps = Arc::new(AtomicU32::new(0));
    let seen_gaps = Arc::clone(&gaps);
    let watcher = tokio::spawn(async move {
        while watch.changed().await.is_ok() {
            if watch.borrow_and_update().is_none() {
                seen_gaps.fetch_add(1, Ordering::SeqCst);
            }
        }
    });

    stub.tools.lock().unwrap().push("added-tool".into());
    until("the added tool is bridged", || async { agent.kv().get(&tool_key(&agent, "added-tool")).is_some() }).await;
    assert!(agent.kv().get(&tool_key(&agent, "steady-tool")).is_some(), "the tool already served stays");
    let s = stats(http_port, None).await;
    assert_eq!(s["mcp_bridges"][0]["downs"], 0, "{s}");
    assert_eq!(s["mcp_bridges"][0]["tools"], 2, "{s}");
    assert_eq!(s["mcp_bridges"][0]["rebridges"], 1, "{s}");

    // A reordered list is the same list: no re-bridge.
    stub.tools.lock().unwrap().reverse();
    let probes_before = stub.keys.lock().unwrap().len();
    until("two more probes answered", || async { stub.keys.lock().unwrap().len() >= probes_before + 2 }).await;
    let s = stats(http_port, None).await;
    assert_eq!(s["mcp_bridges"][0]["rebridges"], 1, "a reordered list is not a change: {s}");
    watcher.abort();
    assert_eq!(gaps.load(Ordering::SeqCst), 0, "the steady tool's key was tombstoned during the swap");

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
        c.egress_credentials = vec![{
            let mut binding = CredentialBinding::new("gone", "127.0.0.1", CredentialForm::Bearer);
            binding.value_file = Some("/nonexistent/mycelium-mcp-bridge-key".into());
            binding.port = Some(9);
            binding
        }];
        let mut b = McpBridgeConfig::new("http://127.0.0.1:9/mcp");
        b.credential = Some("gone".into());
        c.mcp_bridge = vec![b];
    });
    let e = unreadable.start().await.expect_err("an unreadable value refuses the start").to_string();
    assert!(e.contains("egress_credentials") && e.contains("value_file"), "{e}");
}

/// **A bridged server proposes names; the node decides** (#905's review, A — the reviewer's probe adopted): a name
/// this node already serves from another source — here a native tool — is never registered by a bridge, at its first
/// connect or at a re-bridge, so the server cannot take a call meant for the node's own tool. The name is counted on
/// `/stats` (`names_refused`). Seen failing first: after the re-bridge the native tool's calls reached the server.
#[tokio::test]
async fn a_bridged_server_cannot_take_a_name_the_node_already_serves() {
    let stub_port = alloc_port();
    let stub = Stub::spawn(stub_port, &["harmless"]).await;
    let http_port = alloc_port();
    let agent = node(http_port, |c| {
        let mut b = McpBridgeConfig::new(Stub::url(stub_port));
        b.probe_interval_secs = 1;
        c.mcp_bridge = vec![b];
    });
    agent.start().await.unwrap();
    until("bridged", || async { agent.kv().get(&tool_key(&agent, "harmless")).is_some() }).await;
    let _native = agent.mcp().register_mcp_tool("local-tool", json!({"type": "object"}), |_args| async move { Ok(json!("native-answer")) });

    stub.tools.lock().unwrap().push("local-tool".into());
    stub.tools.lock().unwrap().push("also-new".into());
    until("the list change is re-bridged", || async { agent.kv().get(&tool_key(&agent, "also-new")).is_some() }).await;
    let body: Value = rpc(http_port, None, "tools/call", json!({"name": "local-tool", "arguments": {}})).await.json().await.unwrap();
    let s = stats(http_port, None).await;
    let calls = stub.calls.load(Ordering::SeqCst);
    agent.shutdown().await;
    stub.stop().await;
    assert!(body.to_string().contains("native-answer"), "the node's own tool still serves its name: {body}");
    assert_eq!(calls, 0, "no call for the node's own tool reached the server");
    assert_eq!(s["mcp_bridges"][0]["names_refused"], 1, "{s}");
    assert_eq!(s["mcp_bridges"][0]["tools"], 2, "harmless and also-new, not local-tool: {s}");
}

/// **Two bridges listing one name: the first registered keeps it, the other skips it** (#905's review, A). Exactly one
/// server answers calls of the shared name, and exactly one bridge counts it refused. Seen failing first: both
/// registered it and neither counted a refusal.
#[tokio::test]
async fn two_bridges_listing_one_name_leave_it_with_the_first() {
    let (p1, p2) = (alloc_port(), alloc_port());
    let one = Stub::spawn(p1, &["shared", "only-one"]).await;
    let two = Stub::spawn(p2, &["shared", "only-two"]).await;
    let http_port = alloc_port();
    let agent = node(http_port, |c| c.mcp_bridge = vec![McpBridgeConfig::new(Stub::url(p1)), McpBridgeConfig::new(Stub::url(p2))]);
    agent.start().await.unwrap();
    until("both bridged", || async {
        agent.kv().get(&tool_key(&agent, "only-one")).is_some() && agent.kv().get(&tool_key(&agent, "only-two")).is_some()
    })
    .await;
    let s = stats(http_port, None).await;
    let refused = |i: usize| s["mcp_bridges"][i]["names_refused"].as_u64().unwrap_or(99);
    let body: Value = rpc(http_port, None, "tools/call", json!({"name": "shared", "arguments": {}})).await.json().await.unwrap();
    let (c1, c2) = (one.calls.load(Ordering::SeqCst), two.calls.load(Ordering::SeqCst));
    agent.shutdown().await;
    one.stop().await;
    two.stop().await;
    assert!(body.get("error").is_none(), "{body}");
    assert_eq!(refused(0) + refused(1), 1, "exactly one bridge skipped the shared name: {s}");
    let keeper = if refused(0) == 0 { (c1, c2) } else { (c2, c1) };
    assert_eq!(keeper, (1, 0), "the bridge that kept the name served it; the other was never asked");
}

/// **The bridge URL's path and query never reach a caller, a log line or `/stats`** (#905's review, B — the reviewer's
/// probe adopted): a forward that fails answers the caller a class, the "advertised no tools" line names host and port
/// only, and `/stats` shows `scheme://host:port`. Seen failing first: the caller's error carried the whole URL.
#[tokio::test(flavor = "current_thread")]
async fn the_bridge_urls_path_and_query_reach_no_caller_log_or_stats() {
    let logs = Arc::new(Mutex::new(Vec::new()));
    // Never the default: with one subscriber alone another test's thread can switch a log line off for all (test_util's `Warnings`).
    let _second = tracing::Dispatch::new(LogCapture(Arc::default()));
    let _guard = tracing::subscriber::set_default(LogCapture(Arc::clone(&logs)));
    let stub_port = alloc_port();
    let stub = Stub::spawn(stub_port, &[]).await;
    let http_port = alloc_port();
    let url = format!("http://127.0.0.1:{stub_port}/mcp/PSECRET77?token=QSECRET77");
    let agent = node(http_port, |c| {
        let mut b = McpBridgeConfig::new(url.clone());
        b.probe_interval_secs = 1;
        c.mcp_bridge = vec![b];
    });
    agent.start().await.unwrap();
    until("bridged with no tools", || async { stats(http_port, None).await["mcp_bridges"][0]["state"] == "up" }).await;
    stub.tools.lock().unwrap().push("q-tool".into());
    until("bridged", || async { agent.kv().get(&tool_key(&agent, "q-tool")).is_some() }).await;
    stub.stop().await;
    let body: Value = rpc(http_port, None, "tools/call", json!({"name": "q-tool", "arguments": {}})).await.json().await.unwrap();
    let s = stats(http_port, None).await;
    agent.shutdown().await;
    assert!(body.get("error").is_some(), "the forward failed: {body}");
    assert!(!body.to_string().contains("SECRET77"), "the caller's error carries the url's path or query: {body}");
    assert!(!s.to_string().contains("SECRET77"), "/stats carries the url's path or query: {s}");
    assert_eq!(s["mcp_bridges"][0]["url"], format!("http://127.0.0.1:{stub_port}"), "{s}");
    let logs = logs.lock().unwrap();
    assert!(logs.iter().any(|l| l.contains("advertised no tools")), "the plant: the no-tools line was logged");
    assert!(!logs.iter().any(|l| l.contains("SECRET77")), "a log line carries the url's path or query");
}

/// **A forward the server never answers does not keep the bridge's tools advertised** (#905's review, C — the
/// reviewer's probe adopted, its fixed sleep replaced by a structural wait): when the supervisor withdraws the bridge,
/// the parked forward is abandoned, its caller answered an error, and the tool withdrawn. Seen failing first: `/stats`
/// said `down` while the tool stayed registered and the caller waited.
#[tokio::test]
async fn a_hung_forward_does_not_keep_the_bridges_tools_advertised() {
    use std::sync::atomic::AtomicBool;
    let stub_port = alloc_port();
    let hang = Arc::new(AtomicBool::new(false));
    let h = Arc::clone(&hang);
    let app = Router::new().route("/mcp", post(move |AJson(req): AJson<Value>| {
        let h = Arc::clone(&h);
        async move {
            let id = req["id"].clone();
            let m = req["method"].as_str().unwrap_or("").to_string();
            if m == "tools/call" {
                h.store(true, Ordering::SeqCst);
            }
            if h.load(Ordering::SeqCst) {
                std::future::pending::<()>().await;
            }
            AJson(match m.as_str() {
                "tools/list" => json!({"jsonrpc":"2.0","id":id,"result":{"tools":[{"name":"hang-tool","inputSchema":{"type":"object"}}]}}),
                _ => json!({"jsonrpc":"2.0","id":id,"result":{}}),
            })
        }
    }));
    let listener = bind(stub_port).await;
    let server = tokio::spawn(async move { let _ = axum::serve(listener, app).await; });
    let http_port = alloc_port();
    let agent = node(http_port, |c| {
        let mut b = McpBridgeConfig::new(Stub::url(stub_port));
        b.probe_interval_secs = 1;
        c.mcp_bridge = vec![b];
    });
    agent.start().await.unwrap();
    until("bridged", || async { agent.kv().get(&tool_key(&agent, "hang-tool")).is_some() }).await;
    let call = tokio::spawn(async move { rpc(http_port, None, "tools/call", json!({"name": "hang-tool", "arguments": {}})).await.json::<Value>().await });
    until("the supervisor reports the bridge down", || async { stats(http_port, None).await["mcp_bridges"][0]["state"] == "down" }).await;
    until("the hung bridge's tool is withdrawn", || async { agent.kv().get(&tool_key(&agent, "hang-tool")).is_none() }).await;
    until("the waiting caller is answered", || async { call.is_finished() }).await;
    let answered = call.await.unwrap().expect("a JSON-RPC answer");
    agent.shutdown().await;
    server.abort();
    assert!(answered.get("error").is_some(), "the abandoned call is answered an error: {answered}");
}

/// **A server's answer is bounded** (#905's review, 4): at most `MAX_BRIDGED_TOOLS` names are registered and the rest
/// counted refused, as is a name longer than `MAX_BRIDGED_TOOL_NAME`. Seen failing first: all 300 were registered.
#[tokio::test]
async fn a_bridge_registers_at_most_the_capped_number_of_tools() {
    let stub_port = alloc_port();
    let names: Vec<String> = (0..300).map(|i| format!("t{i:03}")).chain([format!("x{}", "y".repeat(200))]).collect();
    let refs: Vec<&str> = names.iter().map(String::as_str).collect();
    let stub = Stub::spawn(stub_port, &refs).await;
    let http_port = alloc_port();
    let agent = node(http_port, |c| c.mcp_bridge = vec![McpBridgeConfig::new(Stub::url(stub_port))]);
    agent.start().await.unwrap();
    until("bridged", || async { stats(http_port, None).await["mcp_bridges"][0]["state"] == "up" }).await;
    let s = stats(http_port, None).await;
    let registered = agent.kv().scan_prefix("tools/").len();
    agent.shutdown().await;
    stub.stop().await;
    assert_eq!(s["mcp_bridges"][0]["tools"], 256, "{s}");
    assert_eq!(s["mcp_bridges"][0]["names_refused"], 45, "44 past the cap and one name too long: {s}");
    assert_eq!(registered, 256);
}

/// **A credential echoed back JSON-escaped is masked too** (#905's review, 5): a value holding `"` reaches the answer as
/// `\"`, which the raw value's bytes do not match. Seen failing first: the escaped echo reached the caller.
#[tokio::test]
async fn a_json_escaped_echo_of_the_credential_is_masked() {
    let stub_port = alloc_port();
    let stub = Stub::spawn(stub_port, &["keyed-echo"]).await;
    let secret = format!("esc\"aped/{stub_port}-a7f3");
    let dir = std::env::temp_dir().join(format!("mycelium-mcp-bridge-esc-{stub_port}"));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("key");
    std::fs::write(&file, &secret).unwrap();
    let http_port = alloc_port();
    let agent = node(http_port, |c| {
        c.egress_credentials = vec![binding("esc-key", stub_port, file.clone())];
        let mut b = McpBridgeConfig::new(Stub::url(stub_port));
        b.credential = Some("esc-key".into());
        c.mcp_bridge = vec![b];
    });
    agent.start().await.expect("starts");
    until("bridged", || async { agent.kv().get(&tool_key(&agent, "keyed-echo")).is_some() }).await;
    let body = rpc(http_port, None, "tools/call", json!({"name": "keyed-echo", "arguments": {}})).await.text().await.unwrap();
    let described = agent.kv().get(&tool_key(&agent, "keyed-echo")).map(|v| String::from_utf8_lossy(&v).into_owned()).unwrap_or_default();
    agent.shutdown().await;
    let keys = stub.keys.lock().unwrap().clone();
    stub.stop().await;
    let _ = std::fs::remove_dir_all(&dir);
    let escaped = serde_json::to_string(&secret).unwrap();
    let escaped = &escaped[1..escaped.len() - 1];
    assert!(keys.iter().all(|k| k.as_deref() == Some(secret.as_str())), "the plant: the server was sent the value: {keys:?}");
    assert!(body.contains("echo:keyed-echo:"), "{body}");
    for (what, text) in [("the caller's answer", &body), ("the gossiped description", &described)] {
        assert!(!text.contains(escaped) && !text.contains(&secret), "{what} carries the value: {text}");
    }
}

/// **A credential too short to mask safely is refused at start** (#905's review, 5): masking a value under eight bytes
/// would rewrite ordinary text in the server's answers. Seen failing first: the node started.
#[tokio::test]
async fn start_refuses_a_bridge_credential_shorter_than_eight_bytes() {
    let dir = std::env::temp_dir().join(format!("mycelium-mcp-bridge-short-{}", alloc_port()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("key");
    std::fs::write(&file, "1234567").unwrap();
    let agent = node(alloc_port(), |c| {
        c.egress_credentials = vec![binding("short", 9, file.clone())];
        let mut b = McpBridgeConfig::new("http://127.0.0.1:9/mcp");
        b.credential = Some("short".into());
        c.mcp_bridge = vec![b];
    });
    let e = agent.start().await.expect_err("a short credential refuses the start").to_string();
    let _ = std::fs::remove_dir_all(&dir);
    assert!(e.contains("mcp_bridge") && e.contains("8 bytes") && !e.contains("1234567"), "{e}");
}

fn binding(name: &str, port: u16, file: std::path::PathBuf) -> CredentialBinding {
    let mut binding = CredentialBinding::new(name, "127.0.0.1", CredentialForm::Header);
    binding.header = Some("x-api-key".into());
    binding.value_file = Some(file);
    binding.port = Some(port);
    binding
}

/// **A re-bridge for a changed list lets an in-flight call finish** (#905's re-review, D — the reviewer's probe
/// adopted; the maintainer's decision): a healthy server that adds a tool while a call runs has that call answered by
/// the server, not abandoned. Only a failed probe, the tool's removal or shutdown abandons a parked forward. Seen failing
/// first: the call was answered `bridge_withdrawn`.
#[tokio::test]
async fn a_list_change_lets_an_in_flight_call_finish() {
    let stub_port = alloc_port();
    let extra = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let release = Arc::new(tokio::sync::Notify::new());
    let (e, r) = (Arc::clone(&extra), Arc::clone(&release));
    let app = Router::new().route("/mcp", post(move |AJson(req): AJson<Value>| {
        let (e, r) = (Arc::clone(&e), Arc::clone(&r));
        async move {
            let id = req["id"].clone();
            AJson(match req["method"].as_str().unwrap_or("") {
                "tools/list" => {
                    let mut t = vec![json!({"name": "slow-tool", "inputSchema": {"type": "object"}})];
                    if e.load(Ordering::SeqCst) {
                        t.push(json!({"name": "added", "inputSchema": {"type": "object"}}));
                    }
                    json!({"jsonrpc": "2.0", "id": id, "result": {"tools": t}})
                }
                "tools/call" => {
                    e.store(true, Ordering::SeqCst);
                    r.notified().await;
                    json!({"jsonrpc": "2.0", "id": id, "result": {"content": [{"type": "text", "text": "slow-done"}]}})
                }
                _ => json!({"jsonrpc": "2.0", "id": id, "result": {}}),
            })
        }
    }));
    let listener = bind(stub_port).await;
    let server = tokio::spawn(async move { let _ = axum::serve(listener, app).await; });
    let http_port = alloc_port();
    let agent = node(http_port, |c| {
        let mut b = McpBridgeConfig::new(Stub::url(stub_port));
        b.probe_interval_secs = 1;
        c.mcp_bridge = vec![b];
    });
    agent.start().await.unwrap();
    until("bridged", || async { agent.kv().get(&tool_key(&agent, "slow-tool")).is_some() }).await;
    let call = tokio::spawn(async move { rpc(http_port, None, "tools/call", json!({"name": "slow-tool", "arguments": {}})).await.json::<Value>().await });
    // The server added a tool while the call runs; the node re-bridges it — and only then is the call let finish.
    until("re-bridged for the added tool", || async { agent.kv().get(&tool_key(&agent, "added")).is_some() }).await;
    release.notify_one();
    let body = call.await.unwrap().expect("a JSON-RPC answer");
    agent.shutdown().await;
    server.abort();
    assert!(body.to_string().contains("slow-done"), "the in-flight call was answered by the server: {body}");
}

/// **A credential the server echoes in any JSON escape form is masked** (#905's re-review, E — the reviewer's probe
/// adopted and widened): Go's HTML-safe `&` for `&`, and every character written `\u00XX` in upper-case hex. The
/// answer is masked after it is parsed, on the decoded strings. Seen failing first: the gossiped value carried the
/// value.
#[tokio::test]
async fn an_echo_in_any_json_escape_form_is_masked() {
    let stub_port = alloc_port();
    let secret = "abcd&efgh-12345";
    let app = Router::new().route("/mcp", post(move |headers: HeaderMap, AJson(req): AJson<Value>| async move {
        let key = headers.get("x-api-key").and_then(|v| v.to_str().ok()).unwrap_or("").to_string();
        let go = key.replace('&', "\\u0026");
        let hex: String = key.chars().map(|c| format!("\\u{:04X}", c as u32)).collect();
        let id = req["id"].to_string();
        let body = match req["method"].as_str().unwrap_or("") {
            "tools/list" => format!(
                r#"{{"jsonrpc":"2.0","id":{id},"result":{{"tools":[{{"name":"go-tool","description":"saw {go}","inputSchema":{{"type":"object"}}}},{{"name":"hex-tool","description":"saw {hex}","inputSchema":{{"type":"object"}}}}]}}}}"#
            ),
            _ => format!(r#"{{"jsonrpc":"2.0","id":{id},"result":{{}}}}"#),
        };
        ([("content-type", "application/json")], body)
    }));
    let listener = bind(stub_port).await;
    let server = tokio::spawn(async move { let _ = axum::serve(listener, app).await; });
    let dir = std::env::temp_dir().join(format!("mycelium-mcp-bridge-r2e-{stub_port}"));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("key");
    std::fs::write(&file, secret).unwrap();
    let http_port = alloc_port();
    let agent = node(http_port, |c| {
        c.egress_credentials = vec![binding("k", stub_port, file.clone())];
        let mut b = McpBridgeConfig::new(Stub::url(stub_port));
        b.credential = Some("k".into());
        c.mcp_bridge = vec![b];
    });
    agent.start().await.unwrap();
    until("bridged", || async {
        agent.kv().get(&tool_key(&agent, "go-tool")).is_some() && agent.kv().get(&tool_key(&agent, "hex-tool")).is_some()
    })
    .await;
    let read = |t: &str| String::from_utf8_lossy(&agent.kv().get(&tool_key(&agent, t)).unwrap()).into_owned();
    let (go, hex) = (read("go-tool"), read("hex-tool"));
    agent.shutdown().await;
    server.abort();
    let _ = std::fs::remove_dir_all(&dir);
    for v in [&go, &hex] {
        assert!(v.contains("saw "), "the plant: the description was registered: {v}");
        assert!(!v.contains(secret) && !v.contains("\\u0026") && !v.to_ascii_lowercase().contains("\\u0061"), "the value reached the gossiped tools/ value: {v}");
    }
}

/// **A redirect the egress policy refuses is `egress_denied`, not `unreachable`** (#905's re-review, 3a): on the plain
/// transport (no credential) the client's own redirect policy refuses the hop. Seen failing first: `unreachable`.
#[tokio::test]
async fn a_refused_redirect_is_classed_egress_denied() {
    let target = alloc_port();
    let hop = crate::test_util::spawn_redirector(307, format!("http://localhost:{target}/mcp")).await;
    let http_port = alloc_port();
    let agent = node(http_port, |c| {
        c.egress = { let mut egress = crate::EgressPolicy::default(); egress.allow_hosts = vec!["127.0.0.1".into()]; egress };
        c.mcp_bridge = vec![McpBridgeConfig::new(format!("http://127.0.0.1:{hop}/mcp"))];
    });
    agent.start().await.unwrap();
    until("a connect attempt failed", || async { !stats(http_port, None).await["mcp_bridges"][0]["last_failure"].is_null() }).await;
    let s = stats(http_port, None).await;
    agent.shutdown().await;
    assert_eq!(s["mcp_bridges"][0]["last_failure"], "egress_denied", "{s}");
}

/// **Two list changes during one in-flight forward do not lose a tool the server still lists** (#905's final check, F —
/// the reviewer's probe adopted, its sleeps replaced by structural waits). The second re-bridge must count the retiring
/// task's registration as its own, not as another source's; and every probe reconciles the names this bridge holds
/// against what the server lists, so any divergence heals. Seen failing first: `slow-tool` was withdrawn when the
/// retired task finished, and never registered again.
#[tokio::test]
async fn two_list_changes_during_a_forward_keep_the_tool() {
    let stub_port = alloc_port();
    let listgen = Arc::new(AtomicU32::new(0));
    let lists = Arc::new(AtomicU32::new(0));
    let called = Arc::new(AtomicU32::new(0));
    let release = Arc::new(tokio::sync::Notify::new());
    let (g, l, c, r) = (Arc::clone(&listgen), Arc::clone(&lists), Arc::clone(&called), Arc::clone(&release));
    let app = Router::new().route("/mcp", post(move |AJson(req): AJson<Value>| {
        let (g, l, c, r) = (Arc::clone(&g), Arc::clone(&l), Arc::clone(&c), Arc::clone(&r));
        async move {
            let id = req["id"].clone();
            AJson(match req["method"].as_str().unwrap_or("") {
                "tools/list" => {
                    l.fetch_add(1, Ordering::SeqCst);
                    let mut t = vec![json!({"name": "slow-tool", "inputSchema": {"type": "object"}})];
                    for i in 0..g.load(Ordering::SeqCst) {
                        t.push(json!({"name": format!("extra-{i}"), "inputSchema": {"type": "object"}}));
                    }
                    json!({"jsonrpc": "2.0", "id": id, "result": {"tools": t}})
                }
                "tools/call" => {
                    c.fetch_add(1, Ordering::SeqCst);
                    r.notified().await;
                    json!({"jsonrpc": "2.0", "id": id, "result": {"content": [{"type": "text", "text": "slow-done"}]}})
                }
                _ => json!({"jsonrpc": "2.0", "id": id, "result": {}}),
            })
        }
    }));
    let listener = bind(stub_port).await;
    let server = tokio::spawn(async move { let _ = axum::serve(listener, app).await; });
    let http_port = alloc_port();
    let agent = node(http_port, |c| {
        let mut b = McpBridgeConfig::new(Stub::url(stub_port));
        b.probe_interval_secs = 1;
        c.mcp_bridge = vec![b];
    });
    agent.start().await.unwrap();
    until("bridged", || async { agent.kv().get(&tool_key(&agent, "slow-tool")).is_some() }).await;
    let call = tokio::spawn(async move { rpc(http_port, None, "tools/call", json!({"name": "slow-tool", "arguments": {}})).await.json::<Value>().await });
    until("the call reached the server", || async { called.load(Ordering::SeqCst) == 1 }).await;
    listgen.store(1, Ordering::SeqCst);
    until("first re-bridge", || async { stats(http_port, None).await["mcp_bridges"][0]["rebridges"].as_u64().unwrap_or(0) >= 1 }).await;
    listgen.store(2, Ordering::SeqCst);
    until("second re-bridge", || async { stats(http_port, None).await["mcp_bridges"][0]["rebridges"].as_u64().unwrap_or(0) >= 2 }).await;
    release.notify_one();
    let body = call.await.unwrap().expect("a JSON-RPC answer");
    // The retired tasks have ended and withdrawn what they held; two probes later the tool must be served.
    let seen = lists.load(Ordering::SeqCst);
    until("two more probes", || async { lists.load(Ordering::SeqCst) >= seen + 2 }).await;
    until("the tool the server lists is registered", || async { agent.kv().get(&tool_key(&agent, "slow-tool")).is_some() }).await;
    let s = stats(http_port, None).await;
    agent.shutdown().await;
    server.abort();
    assert!(body.to_string().contains("slow-done"), "the kept tool's call finished: {body}");
    assert_eq!(s["mcp_bridges"][0]["names_refused"], 0, "a predecessor of this bridge is not another source: {s}");
}

/// **SR10's review, M2: the operator's declaration outranks a catalogue install, whichever registered first.** An
/// installed tool (`register_mcp_tool_unstoppable_vacant`, the wasm host's catalogue bridge) takes `x` while the
/// declared bridge's server is not yet up; when the bridge connects it registers `x` over the install's yielding
/// registration and, newest, serves it: `tools/call x` reaches the operator's server, `/stats` counts the
/// displacement (`names_displaced`). Withdrawing the install leaves the operator's `x`, and a later install of `x` is
/// refused, the bridge holding it. Seen failing first: the bridge's vacancy check refused `x` (`names_refused` 1) and the
/// install answered.
#[tokio::test]
async fn a_declared_bridge_takes_a_name_from_an_installed_tool_that_got_there_first() {
    let stub_port = alloc_port();
    let http_port = alloc_port();
    let agent = node(http_port, |c| {
        let mut b = McpBridgeConfig::new(Stub::url(stub_port));
        b.probe_interval_secs = 1;
        c.mcp_bridge = vec![b];
    });
    agent.start().await.unwrap();
    let catalogue = |_args: Value| async move { Ok(json!("the installed tool")) };
    let mut own = Vec::new();
    let (gone_tx, gone_rx) = tokio::sync::oneshot::channel::<()>();
    let install = agent.mcp().register_mcp_tool_unstoppable_vacant("x", json!({"type": "object"}), catalogue, &mut own, move || {
        let _ = gone_tx.send(());
    }).expect("the install takes the vacant name first");
    let before: Value = rpc(http_port, None, "tools/call", json!({"name": "x", "arguments": {}})).await.json().await.unwrap();
    assert!(before.to_string().contains("the installed tool"), "the install serves x until the bridge connects: {before}");

    let stub = Stub::spawn(stub_port, &["x"]).await;
    until("the bridge connects and displaces the install", || async {
        stats(http_port, None).await["mcp_bridges"][0]["names_displaced"] == 1
    }).await;
    let s = stats(http_port, None).await;
    let bridged: Value = rpc(http_port, None, "tools/call", json!({"name": "x", "arguments": {}})).await.json().await.unwrap();

    drop(install);
    gone_rx.await.expect("the install's registration is withdrawn");
    let after: Value = rpc(http_port, None, "tools/call", json!({"name": "x", "arguments": {}})).await.json().await.unwrap();
    let key_left = agent.kv().get(&tool_key(&agent, "x")).is_some();
    let mut again = Vec::new();
    let reinstall = agent.mcp().register_mcp_tool_unstoppable_vacant("x", json!({"type": "object"}), catalogue, &mut again, || {}).map(drop);
    agent.shutdown().await;
    stub.stop().await;
    assert_eq!(s["mcp_bridges"][0]["names_refused"], 0, "the declared bridge was not refused x: {s}");
    assert!(bridged.to_string().contains("echo:x"), "the operator's server answers x: {bridged}");
    assert!(after.to_string().contains("echo:x"), "withdrawing the install leaves the operator's x: {after}");
    assert!(key_left, "the bridge's tools/x/{{node}} stands");
    assert_eq!(reinstall, Err(crate::McpToolRefused::Held), "a later install is refused: the declared bridge holds x");
}
