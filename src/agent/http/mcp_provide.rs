//! **An SDK application provides an MCP tool through the gateway** (#974): `GET /gateway/mcp/provide/{name}` and
//! `POST /gateway/mcp/provide/respond`, scope `mcp:provide`.
//!
//! Since 2.27.0 a gateway client cannot write `tools/{name}/{node}` (`deprecations.md` §19), and since 2.36.0 it
//! cannot serve `mcp.invoke` (§52): either let one client forge another's registration or answer its calls first.
//! This is the replacement, shaped as `mycelium-wasm-host` serves a hosted component as a tool: **the node registers
//! and serves the tool itself** — through [`McpHandle`](crate::McpHandle)'s in-process registration, so every check a
//! Rust tool's call passes is passed here too — and hands each call it has admitted to the one stream that provides it.
//!
//! # What the stream owns
//!
//! Opening the stream registers `tools/{name}/{this node}` — **only if no registration of the name is live on this
//! node** (`409 tool_name_held` otherwise, the founder's decision 2 of 2026-12-12: under the newest-registration-serves
//! rule, ER10, a second registrant would take the first one's calls). The stream's body owns the registration's
//! handle, as `schedules/run` owns its loop's: when the client goes, the handle drops, the tool loop ends and withdraws
//! the registration, and a call the stream was handed and had not answered is answered a JSON-RPC error at once.
//!
//! # What reaches the stream
//!
//! A call reaches the stream only once every check has run: at the gateway, `/mcp`'s scope, the client's signature,
//! the evaluator's preflight and grants (`tool:{name}@{node}`); at this node as provider, the caller context's
//! verification and provider enforcement (`Door::McpTool`, declared able to stop only with `stops_on_cancel`). The
//! stream is then sent a `call` event — `{call_id, tool, principal, carried_mandate, arguments}`, the call id 128
//! random bits — and, if the node stops waiting for it (its authority lapsed, or no answer within
//! [`ANSWER_WITHIN_MS`]), a `cancel` event naming it.
//!
//! # Who may answer
//!
//! `provide/respond` takes an answer only for a call handed to a stream **the same principal opened** (`403
//! not_your_stream` otherwise, as `served_call`'s `NotYourStream`), once: a call answered, cancelled or ended is `404
//! unknown_call`. Calls are handed one at a time per tool: the tool loop runs its handler for one call before it takes
//! the next, as for an in-process tool.
//!
//! **A `GET` that changes state**, as `rpc/serve/{kind}` and `schedules/run` are: on an open gateway (loopback only,
//! unless `gateway_allow_unauthenticated`) any local process can open one.

use super::*;

/// The calls handed out on every open provide stream and not yet answered, by call id. Each entry is removed by the
/// answer that takes it, or when its call ends unanswered (cancelled, timed out, its stream gone). Lock-free (papaya):
/// no lock-order row; each entry is removed only by its own call or its one answer.
pub(super) type ProvidedCalls = papaya::HashMap<u128, ProvidedCall>;

/// A call handed to a stream: the principal that opened the stream, and where its answer goes.
pub(super) struct ProvidedCall {
    principal: Arc<str>,
    answer: tokio::sync::mpsc::Sender<Result<serde_json::Value, String>>,
}

/// How long the node waits for a stream's answer before it stops waiting and tells the stream (`cancel`, reason
/// `timed_out`): thirty seconds, `/mcp`'s own wait and the wasm host's bridge's. The tool loop serves one call at a
/// time, so an answer that never comes holds the tool no longer than this.
pub(super) const ANSWER_WITHIN_MS: u64 = 30_000;

/// The answer a call is given when its stream ended before answering it.
const STREAM_ENDED: &str = "the stream providing this tool ended before it answered the call";

/// The path segment of the answer route: a tool of this name could not be provided (its `GET` is this route's).
const RESERVED_NAME: &str = "respond";

#[derive(Deserialize)]
pub(super) struct ProvideQuery {
    /// The tool's `inputSchema`, as JSON text: an object. Absent: `{"type": "object"}`.
    schema: Option<String>,
    /// The tool's description, listed by `tools/list`.
    description: Option<String>,
    /// The stream stops a call's work on its `cancel` event: served a call under a cancellable rule (I4).
    #[serde(default)]
    stops_on_cancel: bool,
}

/// Why a tool name is refused, or `None`: MCP's tool-name alphabet (`A–Z a–z 0–9 _ - .`), 1 to
/// [`MAX_BRIDGED_TOOL_NAME`](crate::agent::mcp::MAX_BRIDGED_TOOL_NAME) bytes, and not [`RESERVED_NAME`]. Narrower than a
/// KV key: a name is a path segment of `tools/{name}/{node}`, and `/` would move it.
fn name_problem(name: &str) -> Option<String> {
    let max = crate::agent::mcp::MAX_BRIDGED_TOOL_NAME;
    if name.is_empty() || name.len() > max {
        return Some(format!("a tool name is 1 to {max} bytes; this one is {}", name.len()));
    }
    if !name.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.')) {
        return Some("a tool name uses only A-Z, a-z, 0-9, '_', '-' and '.'".into());
    }
    if name == RESERVED_NAME {
        return Some(format!("`{RESERVED_NAME}` is the answer route's path and cannot name a provided tool"));
    }
    None
}

fn refused(status: StatusCode, error: &str, detail: impl Into<String>) -> axum::response::Response {
    (status, Json(json!({"ok": false, "error": error, "reason": error, "detail": detail.into()}))).into_response()
}

/// Removes a call's entry when its handler ends, by any path; and, unless the call ended with an answer or with its
/// stream, tells the stream the node stopped waiting for it — the handler dropped because the call's authority lapsed
/// (`provider_enforcement::run`), or the answer timed out.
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
                _ => "the call's authority lapsed: the node stopped waiting for it and discards a later answer",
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

/// `GET /gateway/mcp/provide/{name}?schema=…&description=…&stops_on_cancel=…` — provide the MCP tool `name` from this
/// stream (#974).
///
/// Events: `provided` once (`{"tool", "node"}`), then a `call` per call this node admitted
/// (`{"call_id", "tool", "principal", "carried_mandate", "arguments"}`) and a `cancel` (`{"call_id", "reason",
/// "message"}`) for one the node stopped waiting for. Answer each call with `POST /gateway/mcp/provide/respond`.
/// Refused: a name outside MCP's alphabet or `respond` (400 `invalid_tool_name`); a schema that is not a JSON object
/// (400 `invalid_schema`); one too large for a gossip frame (413 `schema_too_large`); a name already registered on this
/// node (409 `tool_name_held`); a registration the node did not make — its store full, or shutting down (503
/// `not_registered`). Scope `mcp:provide`.
pub(super) async fn gw_mcp_provide(
    Path(name): Path<String>,
    Query(q): Query<ProvideQuery>,
    State(ctx): State<Arc<HttpCtx>>,
    caller: Option<Extension<ResolvedPrincipal>>,
) -> axum::response::Response {
    if let Some(why) = name_problem(&name) {
        return refused(StatusCode::BAD_REQUEST, "invalid_tool_name", why);
    }
    let mut schema: serde_json::Value = match q.schema.as_deref().map(serde_json::from_str::<serde_json::Value>) {
        None => json!({"type": "object"}),
        Some(Ok(v @ serde_json::Value::Object(_))) => v,
        Some(Ok(_)) => return refused(StatusCode::BAD_REQUEST, "invalid_schema", "the schema is a JSON object (an MCP inputSchema)"),
        Some(Err(e)) => return refused(StatusCode::BAD_REQUEST, "invalid_schema", format!("the schema is not JSON: {e}")),
    };
    // Where `tools/list` reads a tool's description, as a bridged tool's and a hosted component's are written.
    if let (Some(description), Some(obj)) = (q.description, schema.as_object_mut()) {
        obj.insert("description".into(), json!(description));
    }
    let key_len = "tools//".len() + name.len() + ctx.agent_ctx.node_id.to_string().len();
    if key_len + schema.to_string().len() > mycelium_core::framing::MAX_KV_WRITE_BYTES {
        return refused(StatusCode::PAYLOAD_TOO_LARGE, "schema_too_large", format!(
            "the tool's key and schema cannot fit one gossip frame ({} bytes)", mycelium_core::framing::MAX_KV_WRITE_BYTES,
        ));
    }
    let principal: Arc<str> = Arc::from(
        caller.map(|Extension(c)| c.principal).unwrap_or_else(|| gateway_caller::PRINCIPAL_ANONYMOUS.to_string()).as_str(),
    );

    // One channel for calls and cancels, so a call's `cancel` never overtakes its `call`. Unbounded, and bounded in
    // practice: the tool loop hands the stream one call at a time, so it holds at most that call and its cancel.
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel::<Event>();
    let calls = Arc::clone(&ctx.provided_calls);
    let tool: Arc<str> = Arc::from(name.as_str());
    let handler_tx = tx.clone();
    let handler = move |call: crate::McpCall, arguments: serde_json::Value| {
        let (tx, calls, principal, tool) = (handler_tx.clone(), Arc::clone(&calls), Arc::clone(&principal), Arc::clone(&tool));
        async move {
            // Unguessable, as a serve stream's id is: with the principal binding, only the stream handed the call can
            // answer it, even under one shared bearer.
            let Some(id) = super::mesh::random_id("mcp-provide/call-id") else {
                return Err("the node could not draw this call's id from the operating system's random source".to_string());
            };
            let (answer, mut answered) = tokio::sync::mpsc::channel(1);
            calls.pin().insert(id, ProvidedCall { principal, answer });
            let mut clear = ClearCall { calls, id, cancel: Some((tx.clone(), "authority_lapsed")) };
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
            tokio::select! {
                a = answered.recv() => {
                    clear.cancel = None;
                    a.unwrap_or_else(|| Err(STREAM_ENDED.to_string()))
                }
                _ = tx.closed() => {
                    clear.cancel = None;
                    Err(STREAM_ENDED.to_string())
                }
                _ = mycelium_core::sim_seam::sleep_ms("mcp-provide/answer", ANSWER_WITHIN_MS) => {
                    if let Some((_, reason)) = clear.cancel.as_mut() {
                        *reason = "timed_out";
                    }
                    Err(format!("the stream providing this tool did not answer within {} s", ANSWER_WITHIN_MS / 1_000))
                }
            }
        }
    };
    let mcp = crate::McpHandle { ctx: Arc::clone(&ctx.agent_ctx) };
    let handle = match mcp.register_tool_vacant(name.as_str(), schema, handler, q.stops_on_cancel) {
        Ok(h) => h,
        Err(crate::agent::mcp_handle::Unregistered::Held) => {
            return refused(StatusCode::CONFLICT, "tool_name_held", format!(
                "`{name}` is already registered on this node; the newest registration would serve it, so a second is refused",
            ));
        }
        Err(crate::agent::mcp_handle::Unregistered::NotWritten) => {
            return refused(StatusCode::SERVICE_UNAVAILABLE, "not_registered",
                "the node did not register the tool: its store is at its cap, or it is shutting down");
        }
    };
    drop(tx);
    let provided = Event::default().event("provided").data(json!({
        "tool": name,
        "node": ctx.agent_ctx.node_id.to_string(),
    }).to_string());
    // The stream owns the registration: dropping it — the client went away — drops the handle, which ends the tool
    // loop and withdraws `tools/{name}/{node}`; a call handed out sees `tx.closed()` and is answered an error.
    let first = futures_util::stream::once(async move { Ok::<_, Infallible>(provided) });
    let events = futures_util::stream::unfold((rx, handle), |(mut rx, handle)| async move {
        let event = rx.recv().await?;
        Some((Ok::<_, Infallible>(event), (rx, handle)))
    });
    Sse::new(futures_util::StreamExt::chain(first, events)).keep_alive(KeepAlive::default()).into_response()
}

/// `GET /gateway/mcp/provide/respond` — the answer route's path, which no provided tool may take.
pub(super) async fn gw_mcp_provide_reserved() -> axum::response::Response {
    refused(StatusCode::BAD_REQUEST, "invalid_tool_name", format!(
        "`{RESERVED_NAME}` is the answer route's path and cannot name a provided tool",
    ))
}

/// `POST /gateway/mcp/provide/respond` — answer a call your own provide stream was handed.
///
/// Body: `{"call_id": "…", "result": <any JSON>}` or `{"call_id": "…", "error": "…"}`. The result is the client's
/// `tools/call` result (as an in-process tool's value is: one text content item, the value's JSON); the error its
/// JSON-RPC error (-32603). A call handed to another principal's stream is `403 not_your_stream`; one answered,
/// cancelled, ended or never handed out is `404 unknown_call`; a malformed body `400`. Scope `mcp:provide`.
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
                // One answer per call: the first to take the entry answers; a second finds it gone.
                if calls.remove(&id).is_none() {
                    return unknown();
                }
                answer
            }
        }
    };
    // The call's handler was waiting (its entry was there) and its channel is empty: this send does not wait. A call
    // that ended between the two is answered as one that ended before.
    if answer.send(result).await.is_err() {
        return unknown();
    }
    Json(json!({"ok": true})).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// MCP's tool-name alphabet, its length bound, and the reserved path segment.
    #[test]
    fn a_tool_name_is_mcps_alphabet_and_not_the_answer_routes_path() {
        for ok in ["lookup", "a.b-c_d", "X9", &"x".repeat(128)] {
            assert_eq!(name_problem(ok), None, "{ok}");
        }
        for bad in ["", "a/b", "a b", "a:b", "é", &"x".repeat(129), "respond"] {
            assert!(name_problem(bad).is_some(), "{bad:?}");
        }
    }
}
