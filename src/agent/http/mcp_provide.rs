//! **An SDK application provides an MCP tool through the gateway** (#974): `POST /gateway/mcp/provide` and
//! `POST /gateway/mcp/provide/respond`, scope `mcp:provide`.
//!
//! Since 2.27.0 a gateway client cannot write `tools/{name}/{node}` (`deprecations.md` §19), and since 2.36.0 it
//! cannot serve `mcp.invoke` (§52): either let one client forge another's registration or answer its calls first.
//! This is the replacement, shaped as `mycelium-wasm-host` serves a hosted component as a tool: **the node registers
//! and serves the tool itself** — through [`McpHandle`](crate::McpHandle)'s in-process registration — and hands each
//! call it has admitted to the one stream that provides it.
//!
//! # Callable only through this node's gateway
//!
//! The record the stream registers carries [`GATEWAY_HOSTED`](crate::agent::mcp::GATEWAY_HOSTED) (#974's review,
//! finding 1). Every other node's `/mcp` and grant door pass it over, so a stream never takes another node's calls of
//! the name; and this node's tool loop refuses any call its own gateway did not dispatch (`gateway_hosted_tool`) — a
//! member's direct `mcp.invoke`, or a node that predates the marker. The cost: the tool is not reachable from any
//! other node's gateway.
//!
//! # What the stream owns
//!
//! Opening the stream registers `tools/{name}/{this node}` — **only if no registration of the name is live on this
//! node** (`409 tool_name_held` otherwise, the founder's decision 2 of 2026-12-12: under the newest-registration-serves
//! rule, ER10, a second registrant would take the first one's calls). **The principal that holds the name may take
//! it over** with a new stream (#974's review, finding 2 — a reconnect after a dropped or half-open connection): the
//! new registration serves at once, and the old stream is sent `withdrawn` (`taken_over`) and closed. The stream's
//! body owns the registration's handle: when the client goes, the handle drops, the tool loop ends and withdraws the
//! registration, and a call the stream was handed and had not answered is answered a JSON-RPC error at once. A newer
//! registration of the name on this node (a Rust tool's, `connect_mcp_server`'s) ends the stream too (`withdrawn`,
//! `superseded`): it no longer serves the name.
//!
//! At most [`MAX_PROVIDED_PER_PRINCIPAL`] streams per principal and [`MAX_PROVIDED_PER_NODE`] per node are open
//! (`429 too_many_provided_tools`), and the request is at most [`MAX_PROVIDE_REQUEST_BYTES`] (`413
//! request_too_large`): each stream's record is gossiped to every node and written to the WAL.
//!
//! # What reaches the stream
//!
//! A call reaches the stream only through this node's `/mcp`, which runs its checks first: the `mcp:invoke` scope, the
//! client's signature (`tls` builds), the evaluator's preflight and grants (`tool:{name}@{node}`, `tls` builds with an
//! evaluator attached). Then this node, as provider, verifies the caller context and runs provider enforcement
//! (`Door::McpTool`, declared able to stop only with `stops_on_cancel`; `tls` builds with enforcement on). The stream
//! is sent a `call` event — `{call_id, tool, principal, carried_mandate, arguments}`, the call id 128 random bits (from
//! the operating system in a `tls` build, from the sim seam's generator otherwise) — and, if the node stops waiting for
//! it (cancelled, no answer within [`answer_window`], the node shutting down), a `cancel` event naming it.
//!
//! # Who may answer
//!
//! `provide/respond` takes an answer only for a call handed to a stream **the same principal opened** (`403
//! not_your_stream` otherwise, as `served_call`'s `NotYourStream`), once: a call answered, cancelled or ended is `404
//! unknown_call`. `200` means the caller is given this answer. Calls are handed one at a time per tool: the tool loop
//! runs its handler for one call before it takes the next, as for an in-process tool.

use super::*;

/// The calls handed out on every open provide stream and not yet answered, by call id. Each entry is removed by the
/// answer that takes it, or when its call ends unanswered (cancelled, timed out, its stream gone). Lock-free (papaya):
/// no lock-order row; each entry is removed only by its own call or its one answer.
pub(super) type ProvidedCalls = papaya::HashMap<u128, ProvidedCall>;

/// An answer on its way to a call's handler, and the handler's word that it took it: the answer route reports `200`
/// only once the handler has taken the answer to return, so an answer that arrives as the call ends is `404`, never a
/// `200` the caller does not see (#974's review, a minor finding).
type Answer = (Result<serde_json::Value, String>, tokio::sync::oneshot::Sender<()>);

/// A call handed to a stream: the principal that opened the stream, and where its answer goes.
pub(super) struct ProvidedCall {
    principal: Arc<str>,
    answer: tokio::sync::mpsc::Sender<Answer>,
}

/// The most provide streams one principal holds open on a node (#974's review, finding 3).
pub(super) const MAX_PROVIDED_PER_PRINCIPAL: usize = 16;

/// The most provide streams open on a node, of every principal — a declared bridge's own bound
/// ([`MAX_BRIDGED_TOOLS`](crate::agent::mcp::MAX_BRIDGED_TOOLS)), as a separate budget.
pub(super) const MAX_PROVIDED_PER_NODE: usize = crate::agent::mcp::MAX_BRIDGED_TOOLS;

/// The largest provide request, in bytes: the name, the schema, the description. A tool's input schema is small; the
/// record it becomes is gossiped to every node and kept in each node's WAL.
pub(super) const MAX_PROVIDE_REQUEST_BYTES: usize = 64 * 1024;

/// How often an open stream checks that its registration still serves the name.
const HOLDS_CHECK_MS: u64 = 1_000;

/// How long a timed-out call waits for an answer the answer route has already taken from it and is delivering.
const ANSWER_IN_FLIGHT_MS: u64 = 1_000;

/// The answer a call is given when its stream ended before answering it.
const STREAM_ENDED: &str = "the stream providing this tool ended before it answered the call";

/// **How long the node waits for a stream's answer** before it stops waiting and tells the stream (`cancel`, reason
/// `timed_out`): five sixths of this node's `/mcp` wait (25 s of 30 s). Shorter, so the caller is answered the stream's
/// own error, and the stream told, before `/mcp` gives up (#974's review); a provided tool's calls come through this
/// node's `/mcp` only. The tool loop serves one call at a time, so an answer that never comes holds the tool no longer
/// than this.
pub(super) fn answer_window(node: &crate::node_id::NodeId) -> u64 {
    super::mcp_bridge::mcp_dispatch_timeout(node).as_millis() as u64 * 5 / 6
}

/// Test hook: [`MAX_PROVIDED_PER_NODE`] in place, per node.
#[cfg(test)]
pub(super) static TEST_MAX_PROVIDED_PER_NODE: std::sync::LazyLock<papaya::HashMap<String, usize>> =
    std::sync::LazyLock::new(papaya::HashMap::new);

fn max_provided_per_node(_node: &crate::node_id::NodeId) -> usize {
    #[cfg(test)]
    if let Some(n) = TEST_MAX_PROVIDED_PER_NODE.pin().get(&_node.to_string()).copied() {
        return n;
    }
    MAX_PROVIDED_PER_NODE
}

/// **The open provide streams on this node, by tool name** — who holds each name, so the same principal can take its
/// own name over and the caps can be counted. Lock-order row 87: a leaf, held for one lookup and at most one insert or
/// removal, or one count over at most [`MAX_PROVIDED_PER_NODE`] entries; never across an `await`, and no other lock is
/// taken under it — the registration (row 83) is made after it is released.
#[derive(Default)]
pub(super) struct ProvideStreams {
    held: std::sync::Mutex<std::collections::HashMap<Arc<str>, Slot>>,
    next: std::sync::atomic::AtomicU64,
}

/// One name's stream: which stream (`seq`), its principal, its registration (0 while it is being made) and the word
/// that closes it when the same principal takes the name over.
struct Slot {
    seq: u64,
    principal: Arc<str>,
    registration: u64,
    close: Option<tokio::sync::oneshot::Sender<()>>,
}

/// What [`ProvideStreams::reserve`] decided.
enum Reserved {
    /// The name is this stream's to register; `taken_over` is the slot of the same principal's stream it replaces.
    Yes { seq: u64, taken_over: Option<Slot> },
    /// Another principal's stream holds the name, or one is still being opened.
    Held,
    /// A cap: `(which, limit)`.
    Full(&'static str, usize),
}

impl ProvideStreams {
    fn lock(&self) -> std::sync::MutexGuard<'_, std::collections::HashMap<Arc<str>, Slot>> {
        self.held.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn reserve(&self, name: &Arc<str>, principal: &Arc<str>, node_cap: usize) -> Reserved {
        let seq = self.next.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
        let pending = Slot { seq, principal: Arc::clone(principal), registration: 0, close: None };
        let mut held = self.lock();
        if let Some(slot) = held.get(name) {
            // Only an established stream of the same principal is taken over: one still being opened is held.
            if slot.principal != *principal || slot.registration == 0 {
                return Reserved::Held;
            }
            let taken_over = held.insert(Arc::clone(name), pending);
            return Reserved::Yes { seq, taken_over };
        }
        if held.len() >= node_cap {
            return Reserved::Full("node", node_cap);
        }
        if held.values().filter(|s| s.principal == *principal).count() >= MAX_PROVIDED_PER_PRINCIPAL {
            return Reserved::Full("principal", MAX_PROVIDED_PER_PRINCIPAL);
        }
        held.insert(Arc::clone(name), pending);
        Reserved::Yes { seq, taken_over: None }
    }

    /// The registration was made: record it, and the word that closes this stream.
    fn established(&self, name: &str, seq: u64, registration: u64, close: tokio::sync::oneshot::Sender<()>) {
        if let Some(slot) = self.lock().get_mut(name).filter(|s| s.seq == seq) {
            slot.registration = registration;
            slot.close = Some(close);
        }
    }

    /// The registration was not made: give the name back — to the stream it would have taken over, if any.
    fn release(&self, name: &Arc<str>, seq: u64, taken_over: Option<Slot>) {
        let mut held = self.lock();
        if held.get(name).is_some_and(|s| s.seq == seq) {
            match taken_over {
                Some(old) => { held.insert(Arc::clone(name), old); }
                None => { held.remove(name); }
            }
        }
    }
}

/// Gives a stream's name back when its stream ends — unless another stream of the same principal took it over.
struct SlotGuard {
    streams: Arc<ProvideStreams>,
    name: Arc<str>,
    seq: u64,
}

impl Drop for SlotGuard {
    fn drop(&mut self) {
        let removed = {
            let mut held = self.streams.lock();
            if held.get(&self.name).is_some_and(|s| s.seq == self.seq) { held.remove(&self.name) } else { None }
        };
        drop(removed); // Its `close` sender is dropped outside the lock.
    }
}

/// The provide request's body.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ProvideRequest {
    /// The tool's name.
    name: String,
    /// The tool's `inputSchema`: a JSON object. Absent: `{"type": "object"}`.
    #[serde(default)]
    schema: Option<serde_json::Value>,
    /// The tool's description, listed by `tools/list`.
    #[serde(default)]
    description: Option<String>,
    /// The stream stops a call's work on its `cancel` event: served a call under a cancellable rule (I4).
    #[serde(default)]
    stops_on_cancel: bool,
}

/// Why a tool name is refused, or `None`: MCP's tool-name alphabet (`A–Z a–z 0–9 _ - .`), 1 to
/// [`MAX_BRIDGED_TOOL_NAME`](crate::agent::mcp::MAX_BRIDGED_TOOL_NAME) bytes. Narrower than a KV key: a name is a path
/// segment of `tools/{name}/{node}`, and `/` would move it.
fn name_problem(name: &str) -> Option<String> {
    let max = crate::agent::mcp::MAX_BRIDGED_TOOL_NAME;
    if name.is_empty() || name.len() > max {
        return Some(format!("a tool name is 1 to {max} bytes; this one is {}", name.len()));
    }
    if !name.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.')) {
        return Some("a tool name uses only A-Z, a-z, 0-9, '_', '-' and '.'".into());
    }
    None
}

/// The schema the node registers: the client's (an object), its description — given once, in the schema or beside it,
/// never two that differ — and the gateway-hosted marker. `Err` is the refusal's `(error, detail)`, a `400`.
fn registered_schema(schema: Option<serde_json::Value>, description: Option<String>) -> Result<serde_json::Value, (&'static str, &'static str)> {
    let mut schema = match schema {
        None => json!({"type": "object"}),
        Some(v @ serde_json::Value::Object(_)) => v,
        Some(_) => return Err(("invalid_schema", "the schema is a JSON object (an MCP inputSchema)")),
    };
    let obj = schema.as_object_mut().expect("an object");
    if let Some(description) = description {
        // Where `tools/list` reads a tool's description, as a bridged tool's and a hosted component's are written.
        match obj.get("description") {
            Some(serde_json::Value::String(d)) if *d == description => {}
            Some(_) => return Err(("description_conflict",
                "the schema has a `description` of its own that differs from the one given beside it; give one")),
            None => { obj.insert("description".into(), json!(description)); }
        }
    }
    obj.insert(crate::agent::mcp::GATEWAY_HOSTED.into(), json!(true));
    Ok(schema)
}

fn refused(status: StatusCode, error: &str, detail: impl Into<String>) -> axum::response::Response {
    (status, Json(json!({"ok": false, "error": error, "reason": error, "detail": detail.into()}))).into_response()
}

/// Removes a call's entry when its handler ends, by any path; and, unless the call ended with an answer or with its
/// stream, tells the stream the node stopped waiting for it — the handler was dropped (the call cancelled by its caller,
/// or its authority lapsed or was revoked: `provider_enforcement::run` does not say which), the answer timed out, or
/// the node is shutting down.
struct ClearCall {
    calls: Arc<ProvidedCalls>,
    id: u128,
    /// Where the `cancel` event goes, and its reason; taken when no event is owed.
    cancel: Option<(tokio::sync::mpsc::UnboundedSender<Event>, &'static str)>,
}

impl Drop for ClearCall {
    fn drop(&mut self) {
        self.calls.pin().remove(&self.id);
        if let Some((tx, reason)) = self.cancel.take() {
            let message = match reason {
                "timed_out" => "no answer came in time: the node stopped waiting for this call and discards a later answer",
                "shutting_down" => "the node is shutting down: it stopped waiting for this call and discards a later answer",
                _ => "the call was cancelled — by its caller, or its authority lapsed or was revoked: the node stopped \
                      waiting for it and discards a later answer",
            };
            let event = Event::default().event("cancel").data(json!({
                "call_id": super::mesh::stream_name(self.id),
                "reason": reason,
                "message": message,
            }).to_string());
            // The stream may have gone already: then nobody is owed the event.
            let _ = tx.send(event);
        }
    }
}

/// `POST /gateway/mcp/provide` — provide an MCP tool from this stream (#974). Body: `{"name", "schema"?,
/// "description"?, "stops_on_cancel"?}`; answered with a server-sent event stream.
///
/// Events: `provided` once (`{"tool", "node"}`), then a `call` per call this node admitted
/// (`{"call_id", "tool", "principal", "carried_mandate", "arguments"}`), a `cancel` (`{"call_id", "reason",
/// "message"}`) for one the node stopped waiting for, and `withdrawn` (`{"tool", "reason"}`, `taken_over` or
/// `superseded`) as the stream's last word when it no longer serves the name. Answer each call with
/// `POST /gateway/mcp/provide/respond`.
///
/// Refused: a body over [`MAX_PROVIDE_REQUEST_BYTES`] (413 `request_too_large`); a malformed body (400
/// `invalid_request`); a name outside MCP's alphabet (400 `invalid_tool_name`); a schema that is not a JSON object (400
/// `invalid_schema`); a description beside the schema that differs from the schema's own (400 `description_conflict`);
/// a name another principal's stream, a Rust tool or a bridge holds on this node (409 `tool_name_held`); a cap reached
/// (429 `too_many_provided_tools`); a registration the node did not make — its store full, or shutting down (503
/// `not_registered`). Scope `mcp:provide`.
pub(super) async fn gw_mcp_provide(
    State(ctx): State<Arc<HttpCtx>>,
    caller: Option<Extension<ResolvedPrincipal>>,
    body: axum::body::Body,
) -> axum::response::Response {
    let Ok(bytes) = axum::body::to_bytes(body, MAX_PROVIDE_REQUEST_BYTES).await else {
        return refused(StatusCode::PAYLOAD_TOO_LARGE, "request_too_large", format!(
            "a provide request is at most {MAX_PROVIDE_REQUEST_BYTES} bytes: its record is gossiped to every node",
        ));
    };
    let req: ProvideRequest = match serde_json::from_slice(&bytes) {
        Ok(r) => r,
        Err(e) => return refused(StatusCode::BAD_REQUEST, "invalid_request", format!(
            "the body is {{\"name\", \"schema\"?, \"description\"?, \"stops_on_cancel\"?}}: {e}",
        )),
    };
    if let Some(why) = name_problem(&req.name) {
        return refused(StatusCode::BAD_REQUEST, "invalid_tool_name", why);
    }
    let schema = match registered_schema(req.schema, req.description) {
        Ok(s) => s,
        Err((error, detail)) => return refused(StatusCode::BAD_REQUEST, error, detail),
    };
    let principal: Arc<str> = Arc::from(
        caller.map(|Extension(c)| c.principal).unwrap_or_else(|| gateway_caller::PRINCIPAL_ANONYMOUS.to_string()).as_str(),
    );
    let name: Arc<str> = Arc::from(req.name.as_str());
    let node = ctx.agent_ctx.node_id.clone();

    let (seq, taken_over) = match ctx.provide_streams.reserve(&name, &principal, max_provided_per_node(&node)) {
        Reserved::Yes { seq, taken_over } => (seq, taken_over),
        Reserved::Held => return held_refusal(&name),
        Reserved::Full(which, limit) => return refused(StatusCode::TOO_MANY_REQUESTS, "too_many_provided_tools", format!(
            "this {which} has {limit} provide streams open, its most; close one first",
        )),
    };

    // One channel for calls and cancels, so a call's `cancel` never overtakes its `call`. Unbounded, and bounded in
    // practice: the tool loop hands the stream one call at a time, so it holds at most that call and its cancel.
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel::<Event>();
    let handler = call_handler(&ctx, &principal, &name, tx.clone());
    let mcp = crate::McpHandle { ctx: Arc::clone(&ctx.agent_ctx) };
    let own: Vec<u64> = taken_over.iter().map(|s| s.registration).collect();
    let (handle, registration) = match mcp.register_gateway_hosted(Arc::clone(&name), schema, handler, req.stops_on_cancel, &own) {
        Ok(h) => h,
        Err(why) => {
            ctx.provide_streams.release(&name, seq, taken_over);
            return match why {
                crate::agent::mcp_handle::Unregistered::Held => held_refusal(&name),
                crate::agent::mcp_handle::Unregistered::NotWritten => refused(StatusCode::SERVICE_UNAVAILABLE, "not_registered",
                    "the node did not register the tool: its store is at its cap, or it is shutting down"),
            };
        }
    };
    drop(tx);
    let (close_tx, close_rx) = tokio::sync::oneshot::channel();
    ctx.provide_streams.established(&name, seq, registration, close_tx);
    // The same principal's earlier stream: the new registration serves the name now; the old stream is told and closed,
    // and a call it held is answered an error as its stream ends.
    if let Some(close) = taken_over.and_then(|mut s| s.close.take()) {
        let _ = close.send(());
    }

    let provided = Event::default().event("provided").data(json!({"tool": name.as_ref(), "node": node.to_string()}).to_string());
    let live = Live {
        rx,
        close: close_rx,
        _handle: handle,
        _slot: SlotGuard { streams: Arc::clone(&ctx.provide_streams), name: Arc::clone(&name), seq },
        core: Arc::clone(&ctx.agent_ctx.core),
        key: Arc::from(format!("tools/{name}/{node}").as_str()),
        registration,
        name,
        ended: false,
    };
    // The stream owns the registration: dropping it — the client went away — drops the handle, which ends the tool
    // loop and withdraws `tools/{name}/{node}`; a call handed out sees `tx.closed()` and is answered an error.
    let first = futures_util::stream::once(async move { Ok::<_, Infallible>(provided) });
    let events = futures_util::stream::unfold(live, |mut live| async move {
        let event = live.next().await?;
        Some((Ok::<_, Infallible>(event), live))
    });
    Sse::new(futures_util::StreamExt::chain(first, events)).keep_alive(KeepAlive::default()).into_response()
}

fn held_refusal(name: &str) -> axum::response::Response {
    refused(StatusCode::CONFLICT, "tool_name_held", format!(
        "`{name}` is already registered on this node by another principal's stream, a Rust tool or a bridge; the \
         newest registration would serve it, so a second is refused",
    ))
}

/// What an open stream holds: its events, the word that closes it (a takeover), its registration and the name's slot.
struct Live {
    rx: tokio::sync::mpsc::UnboundedReceiver<Event>,
    close: tokio::sync::oneshot::Receiver<()>,
    _handle: crate::agent::mcp::McpToolHandle,
    _slot: SlotGuard,
    core: Arc<mycelium_core::context::CoreCtx>,
    key: Arc<str>,
    registration: u64,
    name: Arc<str>,
    ended: bool,
}

impl Live {
    /// The stream's next event, or `None` to end it.
    async fn next(&mut self) -> Option<Event> {
        if self.ended {
            return None;
        }
        loop {
            tokio::select! { biased;
                _ = &mut self.close => return Some(self.withdrawn("taken_over",
                    "a new stream of the same principal took this tool over")),
                event = self.rx.recv() => return event,
                _ = mycelium_core::sim_seam::sleep_ms("mcp-provide/holds", HOLDS_CHECK_MS) => {
                    if !self.core.soft_state_holders.holds(&self.key, self.registration) {
                        return Some(self.withdrawn("superseded",
                            "a newer registration of this name on the node serves it now"));
                    }
                }
            }
        }
    }

    fn withdrawn(&mut self, reason: &str, message: &str) -> Event {
        self.ended = true;
        Event::default().event("withdrawn").data(json!({"tool": self.name.as_ref(), "reason": reason, "message": message}).to_string())
    }
}

/// The handler the node registers for a provided tool: it hands each call to the stream (`tx`) and waits for its
/// answer, its stream's end, [`answer_window`] or the node's shutdown.
fn call_handler(
    ctx: &Arc<HttpCtx>,
    principal: &Arc<str>,
    tool: &Arc<str>,
    tx: tokio::sync::mpsc::UnboundedSender<Event>,
) -> impl Fn(crate::McpCall, serde_json::Value) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<serde_json::Value, String>> + Send>>
       + Send + Sync + 'static {
    let calls = Arc::clone(&ctx.provided_calls);
    let agent = Arc::clone(&ctx.agent_ctx);
    let (principal, tool) = (Arc::clone(principal), Arc::clone(tool));
    move |call: crate::McpCall, arguments: serde_json::Value| {
        let (tx, calls, principal, tool, agent) =
            (tx.clone(), Arc::clone(&calls), Arc::clone(&principal), Arc::clone(&tool), Arc::clone(&agent));
        Box::pin(async move {
            let mut shutdown = agent.shutdown_tx.subscribe();
            // Unguessable, as a serve stream's id is: with the principal binding, only the stream handed the call can
            // answer it, even under one shared bearer.
            let Some(id) = super::mesh::random_id("mcp-provide/call-id") else {
                return Err("the node could not draw this call's id from the operating system's random source".to_string());
            };
            let (answer, mut answered) = tokio::sync::mpsc::channel::<Answer>(1);
            calls.pin().insert(id, ProvidedCall { principal, answer });
            let mut clear = ClearCall { calls: Arc::clone(&calls), id, cancel: Some((tx.clone(), "cancelled")) };
            let event = Event::default().event("call").data(json!({
                "call_id":         super::mesh::stream_name(id),
                "tool":            tool.as_ref(),
                "principal":       call.principal_string(),
                "carried_mandate": call.carried_mandate,
                "arguments":       arguments,
            }).to_string());
            if tx.send(event).is_err() {
                clear.cancel = None;
                return Err(STREAM_ENDED.to_string());
            }
            let take = |a: Option<Answer>| match a {
                // Taken in the same poll that returns it: the answer route's `200` and the caller's answer agree.
                Some((result, taken)) => {
                    let _ = taken.send(());
                    result
                }
                None => Err(STREAM_ENDED.to_string()),
            };
            let window = answer_window(&agent.node_id);
            tokio::select! { biased;
                a = answered.recv() => {
                    clear.cancel = None;
                    take(a)
                }
                _ = tx.closed() => {
                    clear.cancel = None;
                    Err(STREAM_ENDED.to_string())
                }
                _ = crate::agent::mcp::await_shutdown(&mut shutdown) => {
                    clear.cancel = Some((tx, "shutting_down"));
                    Err("the node is shutting down: it stopped waiting for the stream providing this tool".to_string())
                }
                _ = mycelium_core::sim_seam::sleep_ms("mcp-provide/answer", window) => {
                    // The answer route claims a call by removing its entry: if it got there first, its answer is on its way.
                    if calls.pin().remove(&id).is_none() {
                        let in_flight = tokio::select! {
                            a = answered.recv() => a,
                            _ = mycelium_core::sim_seam::sleep_ms("mcp-provide/answer-in-flight", ANSWER_IN_FLIGHT_MS) => None,
                        };
                        if let Some(a) = in_flight {
                            clear.cancel = None;
                            return take(Some(a));
                        }
                    }
                    clear.cancel = Some((tx, "timed_out"));
                    Err(format!("the stream providing this tool did not answer within {} ms", window))
                }
            }
        })
    }
}

/// `POST /gateway/mcp/provide/respond` — answer a call your own provide stream was handed.
///
/// Body: `{"call_id": "…", "result": <any JSON>}` or `{"call_id": "…", "error": "…"}`. The result is the client's
/// `tools/call` result (as an in-process tool's value is: one text content item, the value's JSON); the error its
/// JSON-RPC error (-32603). `200`: the caller is given this answer. A call handed to another principal's stream is `403
/// not_your_stream`; one answered, cancelled, ended or never handed out — or one that ended as this answer arrived — is
/// `404 unknown_call`; a malformed body `400`. Scope `mcp:provide`.
pub(super) async fn gw_mcp_provide_respond(
    State(ctx): State<Arc<HttpCtx>>,
    caller: Option<Extension<ResolvedPrincipal>>,
    Json(body): Json<serde_json::Value>,
) -> axum::response::Response {
    let Some(id) = body["call_id"].as_str().and_then(super::mesh::stream_from_name) else {
        return refused(StatusCode::BAD_REQUEST, "invalid_call_id", "call_id is the 32 hex digits the call event carried");
    };
    let result = match (body.get("result"), body.get("error")) {
        (_, Some(e)) => Err(e.as_str().map(str::to_string).unwrap_or_else(|| e.to_string())),
        (Some(r), None) => Ok(r.clone()),
        (None, None) => return refused(StatusCode::BAD_REQUEST, "missing_result", "an answer carries `result` or `error`"),
    };
    let principal = caller.map(|Extension(c)| c.principal).unwrap_or_else(|| gateway_caller::PRINCIPAL_ANONYMOUS.to_string());
    let unknown = || refused(StatusCode::NOT_FOUND, "unknown_call",
        "no call with this id is waiting for an answer: it was answered, cancelled, its stream ended, or it was never handed out");
    let answer = {
        let calls = ctx.provided_calls.pin();
        match calls.get(&id) {
            None => return unknown(),
            Some(p) if p.principal.as_ref() != principal => {
                return refused(StatusCode::FORBIDDEN, "not_your_stream",
                    "this call was handed to a stream another principal opened; only that principal answers it");
            }
            Some(p) => {
                let answer = p.answer.clone();
                // One answer per call: the first to take the entry answers; a second, or the call's own timeout, finds
                // it gone.
                if calls.remove(&id).is_none() {
                    return unknown();
                }
                answer
            }
        }
    };
    // The handler's word that it took the answer to return: a call that ended as the answer arrived drops it unread.
    let (taken, was_taken) = tokio::sync::oneshot::channel();
    if answer.send((result, taken)).await.is_err() || was_taken.await.is_err() {
        return unknown();
    }
    Json(json!({"ok": true})).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// MCP's tool-name alphabet and its length bound.
    #[test]
    fn a_tool_name_is_mcps_alphabet() {
        for ok in ["lookup", "a.b-c_d", "X9", "respond", &"x".repeat(128)] {
            assert_eq!(name_problem(ok), None, "{ok}");
        }
        for bad in ["", "a/b", "a b", "a:b", "é", &"x".repeat(129)] {
            assert!(name_problem(bad).is_some(), "{bad:?}");
        }
    }

    /// The registered schema: the default, the description added, an agreeing one accepted, a differing one refused,
    /// a non-object refused, and the marker set over anything the client wrote there.
    #[test]
    fn the_registered_schema_carries_one_description_and_the_marker() {
        let marker = crate::agent::mcp::GATEWAY_HOSTED;
        let s = registered_schema(None, None).ok().unwrap();
        assert_eq!(s, json!({"type": "object", marker: true}));
        let s = registered_schema(Some(json!({"type": "object", marker: false})), Some("d".into())).ok().unwrap();
        assert_eq!((s["description"].as_str(), s[marker].as_bool()), (Some("d"), Some(true)));
        assert!(registered_schema(Some(json!({"description": "d"})), Some("d".into())).is_ok(), "the same description twice");
        let conflict = registered_schema(Some(json!({"description": "mine"})), Some("theirs".into())).err().unwrap();
        assert_eq!(conflict.0, "description_conflict");
        assert_eq!(registered_schema(Some(json!([1])), None).err().unwrap().0, "invalid_schema");
    }
}
