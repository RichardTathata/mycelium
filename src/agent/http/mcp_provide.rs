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
//! other node's gateway. **And a stream takes only a name no other node provides** (#974's second review, I1): one
//! another node provides unmarked is refused `409 tool_name_held` at open, and `tool_provider` and `tools/list` prefer
//! an unmarked provider whose record arrives later over this node's own stream.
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
//! `superseded`): it no longer serves the name. A closed stream's slot is kept [`CLOSED_KEEP_MS`], so the same
//! principal's reconnect displaces a registration not yet withdrawn; while the same principal's own open is still being
//! made a second is `409 tool_name_settling` (retry). A stream whose client stops reading is ended (`overflowed`); one
//! the node's shutdown ends drains a held call's `cancel` first, then says so (`shutting_down`); and one whose name
//! another node now provides is ended (`provided_elsewhere`), as `tool_provider` would hand it nothing.
//!
//! **Not closed: the connection of a stream ended while its client is not reading** (#974's third review, minor 5). Its
//! registration is withdrawn at once, so it captures nothing; but the body is only polled when the socket takes
//! writes, so the TCP connection stays until the kernel gives up on it or the client reads again (and then reads
//! `withdrawn` and the end). Closing it from here would need the connection, which axum's body does not hold.
//!
//! At most [`MAX_PROVIDED_PER_PRINCIPAL`] streams per principal and [`MAX_PROVIDED_PER_NODE`] per node are open
//! (`429 too_many_provided_tools`), at most [`MAX_OPENS_PER_WINDOW`] opens per principal a minute (`429
//! provide_rate_limited`), and the request is at most [`MAX_PROVIDE_REQUEST_BYTES`] (`413 request_too_large`): each
//! stream's record, and each close's tombstone, is gossiped to every node and written to the WAL.
//!
//! # What reaches the stream
//!
//! A call reaches the stream only through this node's gateway: `/mcp`, which runs its checks first — the `mcp:invoke`
//! scope in a `compliance` build whose gateway authenticates (no scope at all without `compliance`), the client's signature when the client signed (`tls` builds), the evaluator's
//! preflight and grants (`tool:{name}@{node}`, `tls` builds with an evaluator attached) — or an embedder's route using
//! `rpc_call_as`, which runs its own. Then this node, as provider, verifies the caller context (signed only when the
//! node has a TLS identity) and runs provider enforcement (`Door::McpTool`, declared able to stop only with
//! `stops_on_cancel`; `tls` builds with enforcement on). The stream
//! is sent a `call` event — `{call_id, tool, principal, carried_mandate, arguments}`, the call id 128 random bits (from
//! the operating system in a `tls` build, from the sim seam's generator otherwise) — and, if the node stops waiting for
//! it (cancelled, no answer within [`answer_window_ms`], the node shutting down), a `cancel` event naming it.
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

/// The most provide streams one principal opens on a node in [`OPEN_WINDOW_MS`] (#974's second review, M5): each open
/// writes a `tools/` record and each close a tombstone, gossiped to every node and kept in each WAL, so open/close churn
/// is bounded as the open streams are (`429 provide_rate_limited`).
pub(super) const MAX_OPENS_PER_WINDOW: u32 = 60;

/// The window [`MAX_OPENS_PER_WINDOW`] counts in: a minute.
const OPEN_WINDOW_MS: u64 = 60_000;

/// How long a closed stream's slot is kept, so the same principal's reconnect takes over a registration the node has
/// not yet withdrawn rather than being refused by it (#974's second review, M2).
const CLOSED_KEEP_MS: u64 = 30_000;

/// The largest provide request, in bytes: the name, the schema, the description. A tool's input schema is small; the
/// record it becomes is gossiped to every node and kept in each node's WAL.
pub(super) const MAX_PROVIDE_REQUEST_BYTES: usize = 64 * 1024;

/// The most events a stream holds that its client has not read (#974's second review, M7). The tool loop hands one call
/// at a time, so a client that reads holds at most a call and its cancel; past this the client is not reading, and the
/// node ends the stream (`withdrawn`, `overflowed`) and withdraws the tool.
const EVENT_BUFFER: usize = 32;

/// The `withdrawn` reason of a stream its client stopped reading.
const OVERFLOWED: &str = "overflowed";

/// How long a stream at shutdown waits for its tool loop to let the event channel go before its last word.
const SHUTDOWN_DRAIN_MS: u64 = 2_000;

/// How often an open stream checks that its registration still serves the name.
const HOLDS_CHECK_MS: u64 = 1_000;

/// How long a timed-out call waits for an answer the answer route has already taken from it and is delivering.
const ANSWER_IN_FLIGHT_MS: u64 = 1_000;

/// The answer a call is given when its stream ended before answering it.
const STREAM_ENDED: &str = "the stream providing this tool ended before it answered the call";

/// **How long the node waits for a stream's answer**, in ms, before it stops waiting and tells the stream (`cancel`,
/// reason `timed_out`): five sixths of the dispatcher's own wait (`wait_ms`; 25 s of `/mcp`'s 30 s, or of an embedder
/// route's own timeout), less `elapsed_ms` since the dispatch began — so the provider's own checks and the calls served
/// before it count against it (#974's second review, M6). The caller is then answered the stream's own error, and the
/// stream told, before its dispatcher gives up; `0` when that is spent, and the call is refused rather than handed to a
/// stream nobody waits for.
pub(super) fn answer_window_ms(wait_ms: u64, elapsed_ms: u64) -> u64 {
    (wait_ms * 5 / 6).saturating_sub(elapsed_ms)
}

/// **The answer window for `call`**, from the dispatch this node's gateway is waiting on for it — taken by the tool loop
/// (`McpCall::dispatch`), which drops a call with none unanswered (#974's seventh review) — on the node's **monotonic**
/// clock: the gateway and the handler are one node, so never the HLC, which a peer's clock can move (#974's fourth
/// review).
fn answer_window_for(call: &crate::McpCall) -> u64 {
    let Some((_, start, wait, _)) = call.dispatch else { return 0 };
    let elapsed = mycelium_core::sim_seam::mono_span(&start, &mycelium_core::sim_seam::mono_instant());
    answer_window_ms(wait.as_millis() as u64, elapsed.as_millis() as u64)
}

/// Test hooks: [`MAX_PROVIDED_PER_NODE`] and [`MAX_OPENS_PER_WINDOW`] in place, per node.
#[cfg(test)]
pub(super) static TEST_MAX_PROVIDED_PER_NODE: std::sync::LazyLock<papaya::HashMap<String, usize>> =
    std::sync::LazyLock::new(papaya::HashMap::new);
#[cfg(test)]
pub(super) static TEST_KEEP_CLOSED_HANDLES: std::sync::LazyLock<papaya::HashMap<String, Option<crate::agent::mcp::McpToolHandle>>> =
    std::sync::LazyLock::new(papaya::HashMap::new);
#[cfg(test)]
pub(super) static TEST_SHUTDOWN_CANCEL_DELAY_MS: std::sync::LazyLock<papaya::HashMap<String, u64>> =
    std::sync::LazyLock::new(papaya::HashMap::new);
#[cfg(test)]
pub(super) static TEST_MAX_OPENS: std::sync::LazyLock<papaya::HashMap<String, u32>> =
    std::sync::LazyLock::new(papaya::HashMap::new);

fn limits(_node: &crate::node_id::NodeId) -> Limits {
    #[allow(unused_mut)]
    let mut l = Limits { node: MAX_PROVIDED_PER_NODE, principal: MAX_PROVIDED_PER_PRINCIPAL, opens: MAX_OPENS_PER_WINDOW };
    #[cfg(test)]
    {
        if let Some(n) = TEST_MAX_PROVIDED_PER_NODE.pin().get(&_node.to_string()).copied() {
            l.node = n;
        }
        if let Some(n) = TEST_MAX_OPENS.pin().get(&_node.to_string()).copied() {
            l.opens = n;
        }
    }
    l
}

/// The caps [`ProvideStreams::reserve`] applies.
#[derive(Clone, Copy)]
struct Limits {
    node: usize,
    principal: usize,
    opens: u32,
}

/// **The provide streams on this node, by tool name** — who holds each name and the registration's handle, so the same
/// principal can take its own name over, the caps can be counted and a stream its client stopped reading can be ended;
/// and each principal's opens in the current window. Lock-order row 87: a leaf, held for one lookup and at most one
/// insert or removal, or one pass over at most a few hundred entries; never across an `await`, and no other lock is
/// taken under it — the registration (row 83) is made after it is released, and a removed slot (its handle, whose drop
/// ends the tool loop) is dropped after it is released.
#[derive(Default)]
pub(super) struct ProvideStreams {
    inner: std::sync::Mutex<StreamsInner>,
    next: std::sync::atomic::AtomicU64,
}

#[derive(Default)]
struct StreamsInner {
    slots: std::collections::HashMap<Arc<str>, Slot>,
    /// Per principal: when its window began, and how many opens it has counted.
    opens: std::collections::HashMap<Arc<str>, (std::time::Instant, u32)>,
}

/// One name's stream: which stream (`seq`), its principal, its registration (0 while it is being made), the tool's
/// handle (dropping it ends the tool loop and withdraws the registration), the word that closes the stream, and when
/// the stream ended (`None` while it is open).
struct Slot {
    seq: u64,
    principal: Arc<str>,
    registration: u64,
    handle: Option<crate::agent::mcp::McpToolHandle>,
    close: Option<tokio::sync::oneshot::Sender<&'static str>>,
    closed_at: Option<std::time::Instant>,
}

impl Slot {
    /// Its stream has ended: marked so, or its stream's body is gone (the close word's receiver dropped) though the
    /// slot was being taken over when it went (#974's second review, M1).
    fn ended(&self) -> bool {
        self.closed_at.is_some() || self.close.as_ref().is_some_and(|c| c.is_closed())
    }
}

/// What [`ProvideStreams::reserve`] decided.
enum Reserved {
    /// The name is this stream's to register; `taken_over` is the slot of the same principal's stream — open, or
    /// closed and perhaps not yet withdrawn — it replaces, whose registration the new one may displace.
    Yes { seq: u64, taken_over: Option<Slot> },
    /// Another principal's open stream holds the name.
    Held,
    /// The same principal's own open of the name is still being made: retry (`409 tool_name_settling`, which also
    /// answers an open refused by a closed stream's registration still being withdrawn).
    Settling,
    /// A cap: `(which, limit)`.
    Full(&'static str, usize),
    /// The principal opened [`MAX_OPENS_PER_WINDOW`] streams in the window.
    RateLimited(u32),
}

impl ProvideStreams {
    fn lock(&self) -> std::sync::MutexGuard<'_, StreamsInner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn reserve(&self, name: &Arc<str>, principal: &Arc<str>, limits: Limits) -> Reserved {
        let seq = self.next.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
        let now = mycelium_core::sim_seam::mono_instant();
        let elapsed_ms = |at: &std::time::Instant| mycelium_core::sim_seam::mono_span(at, &now).as_millis() as u64;
        let pending = Slot { seq, principal: Arc::clone(principal), registration: 0, handle: None, close: None, closed_at: None };
        let mut inner = self.lock();
        // Forget what has aged out: closed slots past their keep, and finished windows.
        inner.slots.retain(|_, s| s.closed_at.is_none_or(|at| elapsed_ms(&at) < CLOSED_KEEP_MS));
        inner.opens.retain(|_, (start, _)| elapsed_ms(start) < OPEN_WINDOW_MS);
        let opened = inner.opens.get(principal).map_or(0, |(_, n)| *n);
        if opened >= limits.opens {
            return Reserved::RateLimited(limits.opens);
        }
        let taken_over = match inner.slots.get(name) {
            Some(slot) if !slot.ended() && slot.principal != *principal => return Reserved::Held,
            Some(slot) if !slot.ended() && slot.registration == 0 => return Reserved::Settling,
            // The same principal's stream, open or closed: taken over, its registration displaced.
            Some(slot) if slot.principal == *principal => inner.slots.remove(name),
            // Another principal's closed stream: its registration may still be live, and then the registration refuses
            // (`own_registrations` names only the same principal's).
            Some(_) => inner.slots.remove(name),
            None => None,
        };
        let open = |s: &&Slot| !s.ended();
        if taken_over.is_none() || taken_over.as_ref().is_some_and(Slot::ended) {
            if inner.slots.values().filter(open).count() >= limits.node {
                restore(&mut inner, name, taken_over);
                return Reserved::Full("node", limits.node);
            }
            if inner.slots.values().filter(open).filter(|s| s.principal == *principal).count() >= limits.principal {
                restore(&mut inner, name, taken_over);
                return Reserved::Full("principal", limits.principal);
            }
        }
        inner.opens.entry(Arc::clone(principal)).or_insert((now, 0)).1 += 1;
        inner.slots.insert(Arc::clone(name), pending);
        Reserved::Yes { seq, taken_over }
    }

    /// The registration was made: record it, its handle, and the word that closes this stream.
    fn established(&self, name: &str, seq: u64, registration: u64, handle: crate::agent::mcp::McpToolHandle, close: tokio::sync::oneshot::Sender<&'static str>) {
        let unclaimed = {
            let mut inner = self.lock();
            match inner.slots.get_mut(name).filter(|s| s.seq == seq) {
                Some(slot) => {
                    slot.registration = registration;
                    slot.handle = Some(handle);
                    slot.close = Some(close);
                    None
                }
                None => Some(handle),
            }
        };
        drop(unclaimed); // Outside the lock: its drop ends a tool loop.
    }

    /// The registration was not made: give the name back — to the stream it would have taken over, **if that stream
    /// is still open** (#974's second review, M1: a stream that ended meanwhile is not resurrected; its handle is
    /// dropped, so its registration is withdrawn).
    /// With `refund`, the open counts against no rate limit — only a refusal that passes with time
    /// (`tool_name_settling`, #974's fifth review, M1); a held or unwritten name stays counted (sixth review).
    fn release(&self, name: &Arc<str>, principal: &Arc<str>, seq: u64, taken_over: Option<Slot>, refund: bool) {
        let dropped = {
            let mut inner = self.lock();
            if refund && let Some((_, n)) = inner.opens.get_mut(principal) {
                *n = n.saturating_sub(1);
            }
            if inner.slots.get(name).is_some_and(|s| s.seq == seq) {
                inner.slots.remove(name);
                match taken_over {
                    // An open stream, or a closed one's record (its registration may still be withdrawing): put back.
                    // A stream whose body went while it was being taken over is not (M1).
                    Some(old) if !old.ended() || old.closed_at.is_some() => {
                        inner.slots.insert(Arc::clone(name), old);
                        None
                    }
                    other => other,
                }
            } else {
                taken_over
            }
        };
        drop(dropped);
    }

    /// Stream `seq` of `name` has ended (its body dropped) or must end (its client stopped reading): mark its slot
    /// closed, keeping its registration id for the same principal's reconnect, and drop its handle — which ends the
    /// tool loop and withdraws the registration — and its close word (sent first with `tell`'s reason).
    fn end(&self, name: &str, seq: u64, tell: Option<&'static str>) {
        let (handle, close) = {
            let mut inner = self.lock();
            match inner.slots.get_mut(name).filter(|s| s.seq == seq && s.closed_at.is_none()) {
                Some(slot) => {
                    slot.closed_at = Some(mycelium_core::sim_seam::mono_instant());
                    (slot.handle.take(), slot.close.take())
                }
                None => (None, None),
            }
        };
        if let (Some(close), Some(why)) = (close, tell) {
            let _ = close.send(why);
        }
        // Test hook: keep the handle, so the closed stream's registration stays live while a test opens against it.
        #[cfg(test)]
        let handle = match handle {
            Some(h) if TEST_KEEP_CLOSED_HANDLES.pin().contains_key(name) => {
                TEST_KEEP_CLOSED_HANDLES.pin().insert(name.to_string(), Some(h));
                None
            }
            other => other,
        };
        drop(handle);
    }
}

/// Put back a slot [`ProvideStreams::reserve`] took out before it refused.
fn restore(inner: &mut StreamsInner, name: &Arc<str>, slot: Option<Slot>) {
    if let Some(slot) = slot {
        inner.slots.insert(Arc::clone(name), slot);
    }
}

/// Ends a stream's slot when its stream's body is dropped — unless another stream of the same principal took it over.
struct SlotGuard {
    streams: Arc<ProvideStreams>,
    name: Arc<str>,
    seq: u64,
}

impl Drop for SlotGuard {
    fn drop(&mut self) {
        self.streams.end(&self.name, self.seq, None);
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
    cancel: Option<(tokio::sync::mpsc::Sender<Event>, &'static str)>,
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
            let _ = mycelium_core::sim_seam::chan_try_send("mcp-provide/events", &tx, event);
        }
    }
}

/// `POST /gateway/mcp/provide` — provide an MCP tool from this stream (#974). Body: `{"name", "schema"?,
/// "description"?, "stops_on_cancel"?}`; answered with a server-sent event stream.
///
/// Events: `provided` once (`{"tool", "node"}`), then a `call` per call this node admitted
/// (`{"call_id", "tool", "principal", "carried_mandate", "arguments"}`), a `cancel` (`{"call_id", "reason",
/// "message"}`) for one the node stopped waiting for, and `withdrawn` (`{"tool", "reason", "message"}`: `taken_over`,
/// `superseded`, `provided_elsewhere`, `overflowed` or `shutting_down`) as the stream's last word when it no longer serves the name. Answer
/// each call with `POST /gateway/mcp/provide/respond`.
///
/// Refused: a body over [`MAX_PROVIDE_REQUEST_BYTES`] (413 `request_too_large`); a body that could not be read (400
/// `request_unreadable`); a malformed body (400 `invalid_request`); a name outside MCP's alphabet (400
/// `invalid_tool_name`); a schema that is not a JSON object (400 `invalid_schema`); a description beside the schema that
/// differs from the schema's own (400 `description_conflict`); a name another node provides, or another principal's
/// stream, a Rust tool or a bridge holds on this node (409 `tool_name_held`); a name between streams — the same
/// principal's own open still being made, or a closed stream's registration still being withdrawn (409
/// `tool_name_settling`: retry); a cap reached (429 `too_many_provided_tools`) or too many opens
/// (429 `provide_rate_limited`); a registration the node did not make — its store full, or shutting down (503
/// `not_registered`). Scope `mcp:provide`.
pub(super) async fn gw_mcp_provide(
    State(ctx): State<Arc<HttpCtx>>,
    caller: Option<Extension<ResolvedPrincipal>>,
    body: axum::body::Body,
) -> axum::response::Response {
    let bytes = match read_bounded(body, MAX_PROVIDE_REQUEST_BYTES).await {
        Ok(b) => b,
        Err(None) => return refused(StatusCode::PAYLOAD_TOO_LARGE, "request_too_large", format!(
            "a provide request is at most {MAX_PROVIDE_REQUEST_BYTES} bytes: its record is gossiped to every node",
        )),
        Err(Some(e)) => return refused(StatusCode::BAD_REQUEST, "request_unreadable", format!("the body could not be read: {e}")),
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
    let (seq, taken_over) = match ctx.provide_streams.reserve(&name, &principal, limits(&node)) {
        Reserved::Yes { seq, taken_over } => (seq, taken_over),
        Reserved::Held => return held_refusal(&name),
        Reserved::Settling => return settling_refusal(&name),
        Reserved::Full(which, limit) => return refused(StatusCode::TOO_MANY_REQUESTS, "too_many_provided_tools", format!(
            "this {which} has {limit} provide streams open, its most; close one first",
        )),
        Reserved::RateLimited(limit) => return refused(StatusCode::TOO_MANY_REQUESTS, "provide_rate_limited", format!(
            "this principal opened {limit} provide streams in the last minute, its most; wait",
        )),
    };

    // #974's second review, I1: a stream never takes a name another node provides. A snapshot: a provider whose record
    // arrives later is preferred over this stream by `tool_provider` and `tools/list`. After the reservation, so the
    // refusal — and its scan of the `tools/` bucket — counts against the rate limit (#974's seventh review).
    if let Some(other) = super::mcp_bridge::other_provider(&ctx.agent_ctx, &name) {
        ctx.provide_streams.release(&name, &principal, seq, taken_over, false);
        return refused(StatusCode::CONFLICT, "tool_name_held", format!(
            "`{name}` is provided by node {other}; a stream provides only a name no other node provides",
        ));
    }

    // One channel for calls and cancels, so a call's `cancel` never overtakes its `call`; bounded, and a stream whose
    // client stops reading is ended when it fills (#974's second review, M7).
    let (tx, rx) = tokio::sync::mpsc::channel::<Event>(EVENT_BUFFER);
    let handler = call_handler(&ctx.provided_calls, &ctx.provide_streams, &ctx.agent_ctx, &principal, &name, seq, tx.clone());
    let mcp = crate::McpHandle { ctx: Arc::clone(&ctx.agent_ctx) };
    let own = own_registrations(taken_over.as_ref(), &principal);
    let (handle, registration) = match mcp.register_gateway_hosted(Arc::clone(&name), schema, handler, req.stops_on_cancel, &own) {
        Ok(h) => h,
        Err(why) => {
            // The registry names the registration that refused, under the lock that refused (#974's sixth review): a
            // closed stream's still being withdrawn passes with time; anything else holds the name.
            let settling = matches!(why, crate::agent::mcp_handle::Unregistered::Held(holder)
                if closed_registration_withdrawing(taken_over.as_ref(), holder));
            // Only a refusal that passes with time is refunded to the rate limit (#974's sixth review, 1): a held or
            // unwritten name stays counted, so a client looping refused opens is throttled.
            ctx.provide_streams.release(&name, &principal, seq, taken_over, settling);
            return match why {
                crate::agent::mcp_handle::Unregistered::Held(_) if settling => settling_refusal(&name),
                crate::agent::mcp_handle::Unregistered::Held(_) => held_refusal(&name),
                crate::agent::mcp_handle::Unregistered::NotWritten => refused(StatusCode::SERVICE_UNAVAILABLE, "not_registered",
                    "the node did not register the tool: its store is at its cap, or it is shutting down"),
            };
        }
    };
    drop(tx);
    let (close_tx, close_rx) = tokio::sync::oneshot::channel();
    ctx.provide_streams.established(&name, seq, registration, handle, close_tx);
    // The same principal's earlier stream: the new registration serves the name now; the old stream is told and closed,
    // its handle dropped (its withdrawal writes nothing over the new registration), and a call it held is answered an
    // error as its stream ends.
    if let Some(mut old) = taken_over {
        if let Some(close) = old.close.take() {
            let _ = close.send("taken_over");
        }
        drop(old);
    }

    let provided = Event::default().event("provided").data(json!({"tool": name.as_ref(), "node": node.to_string()}).to_string());
    let live = Live {
        rx,
        close: close_rx,
        shutdown: ctx.agent_ctx.shutdown_tx.subscribe(),
        _slot: SlotGuard { streams: Arc::clone(&ctx.provide_streams), name: Arc::clone(&name), seq },
        agent: Arc::clone(&ctx.agent_ctx),
        check: next_check(),
        name_records: NameWatch::new(&ctx.name_changes, &name),
        seen: None,
        key: Arc::from(format!("tools/{name}/{node}").as_str()),
        registration,
        name,
        ended: false,
        shutting: false,
    };
    // The stream owns the registration: dropping it — the client went away — ends its slot, whose handle's drop ends the
    // tool loop and withdraws `tools/{name}/{node}`; a call handed out sees `tx.closed()` and is answered an error.
    let first = futures_util::stream::once(async move { Ok::<_, Infallible>(provided) });
    let events = futures_util::stream::unfold(live, |mut live| async move {
        let event = live.next().await?;
        Some((Ok::<_, Infallible>(event), live))
    });
    Sse::new(futures_util::StreamExt::chain(first, events)).keep_alive(KeepAlive::default()).into_response()
}

/// The body, at most `limit` bytes: `Err(None)` when it is longer, `Err(Some(why))` when it could not be read — the
/// client went away mid-body (#974's second review, M7: not reported as too large).
async fn read_bounded(body: axum::body::Body, limit: usize) -> Result<Vec<u8>, Option<String>> {
    let mut stream = body.into_data_stream();
    let mut out = Vec::new();
    while let Some(chunk) = futures_util::StreamExt::next(&mut stream).await {
        let chunk = chunk.map_err(|e| Some(e.to_string()))?;
        if out.len() + chunk.len() > limit {
            return Err(None);
        }
        out.extend_from_slice(&chunk);
    }
    Ok(out)
}

/// The registration a new stream may displace: the replaced slot's, **only when it is the same principal's** (#974's
/// third review, minor 1). Another principal's closed stream's registration, while still live, refuses the open (409).
fn own_registrations(taken_over: Option<&Slot>, principal: &Arc<str>) -> Vec<u64> {
    taken_over.filter(|s| s.principal == *principal && s.registration != 0).map(|s| s.registration).into_iter().collect()
}

/// Whether the registration that refused this open (`holder`, as the registry reported it) is a closed stream's still
/// being withdrawn (#974's fourth review, finding 4): the replaced slot is a closed stream's, and `holder` is its
/// registration — not a Rust tool or bridge that registered since (fifth review, M1; sixth review: the registry's own
/// answer, not a second read). Then the refusal passes with time (`tool_name_settling`).
fn closed_registration_withdrawing(taken_over: Option<&Slot>, holder: u64) -> bool {
    taken_over.is_some_and(|s| s.closed_at.is_some() && s.registration != 0 && s.registration == holder)
}

fn settling_refusal(name: &str) -> axum::response::Response {
    refused(StatusCode::CONFLICT, "tool_name_settling", format!(
        "`{name}` is between streams on this node — an open of it is still being made, or a closed stream's registration \
         is still being withdrawn; retry",
    ))
}

fn held_refusal(name: &str) -> axum::response::Response {
    refused(StatusCode::CONFLICT, "tool_name_held", format!(
        "`{name}` is already registered on this node by another principal's stream, a Rust tool or a bridge; the \
         newest registration would serve it, so a second is refused",
    ))
}

/// What an open stream holds: its events, the word that closes it (a takeover, or a full channel), the node's shutdown,
/// its registration and the name's slot (which holds the registration's handle).
struct Live {
    rx: tokio::sync::mpsc::Receiver<Event>,
    close: tokio::sync::oneshot::Receiver<&'static str>,
    shutdown: tokio::sync::watch::Receiver<bool>,
    _slot: SlotGuard,
    agent: Arc<crate::agent::TaskCtx>,
    key: Arc<str>,
    registration: u64,
    name: Arc<str>,
    ended: bool,
    /// The node is shutting down: the stream drains what is queued (a held call's `cancel`) before its last word.
    shutting: bool,
    /// The next once-a-second check, kept across events (#974's fourth review, finding 5: recreated on every event, it
    /// never fired on a stream whose events came less than a second apart).
    check: std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>>,
    /// This stream's name in [`NameChanges`], and the generation it last looked at: it looks for another node's
    /// provider of its name only when a record **of its name** changed (#974's sixth review, minor 3), at most once a
    /// second.
    name_records: NameWatch,
    seen: Option<u64>,
}

/// A stream's next once-a-second check.
fn next_check() -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>> {
    Box::pin(mycelium_core::sim_seam::sleep_ms("mcp-provide/holds", HOLDS_CHECK_MS))
}

/// **The names with an open stream, and a generation per name bumped on every write under `tools/{name}/`** (#974's
/// sixth review, minor 3): fed by **one** predicate watcher on the store's `tools/` writes, which reads the written key's
/// name and bumps only that name's generation, so a write wakes only the streams of its name, and a stream scans for
/// another provider only when its own name changed. Lock-free (papaya): no lock-order row; each entry is changed only
/// by retry-safe `compute`s.
#[derive(Default)]
pub(super) struct NameChanges {
    /// Per name: how many streams watch it, and its generation.
    names: Arc<papaya::HashMap<Arc<str>, (usize, u64)>>,
    /// Keeps the store's predicate watcher registered (a watcher whose receivers are gone is evicted).
    _registered: Option<tokio::sync::watch::Receiver<u64>>,
}

impl NameChanges {
    /// One predicate watcher on `tools/` in `kv`, feeding the generations.
    pub(super) fn install(kv: &mycelium_core::store::KvState) -> Self {
        let names: Arc<papaya::HashMap<Arc<str>, (usize, u64)>> = Arc::new(papaya::HashMap::new());
        let (tx, rx) = tokio::sync::watch::channel(0u64);
        let fed = Arc::clone(&names);
        let predicate = move |key: &str| {
            let Some(name) = key.strip_prefix("tools/").and_then(|rest| rest.split('/').next()) else { return false };
            let guard = fed.pin();
            if let Some((k, _)) = guard.get_key_value(name) {
                // Retry-safe: the closure reads only the entry it is handed.
                guard.compute(Arc::clone(k), |existing| match existing {
                    Some((_, &(holders, generation))) => papaya::Operation::Insert((holders, generation.wrapping_add(1))),
                    None => papaya::Operation::Abort(()),
                });
            }
            false // nothing waits on the watcher's own counter
        };
        let id = kv.next_pred_watcher_id.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        kv.prefix_predicate_watchers.pin().insert(id, mycelium_core::store::PrefixPredicateWatcher {
            prefix: Arc::from("tools/"),
            predicate: Arc::new(predicate),
            tx: Arc::new(tx),
        });
        Self { names, _registered: Some(rx) }
    }

    /// `name`'s generation now, or `None` when no stream watches it.
    fn generation(&self, name: &str) -> Option<u64> {
        self.names.pin().get(name).map(|&(_, g)| g)
    }
}

/// One stream's watch on its name in [`NameChanges`]; dropping it lets the name go when no stream watches it.
pub(super) struct NameWatch {
    changes: Arc<NameChanges>,
    name: Arc<str>,
}

impl NameWatch {
    pub(super) fn new(changes: &Arc<NameChanges>, name: &Arc<str>) -> Self {
        changes.names.pin().compute(Arc::clone(name), |existing| match existing {
            Some((_, &(holders, generation))) => papaya::Operation::Insert::<_, ()>((holders + 1, generation)),
            None => papaya::Operation::Insert((1, 0)),
        });
        Self { changes: Arc::clone(changes), name: Arc::clone(name) }
    }
}

impl Drop for NameWatch {
    fn drop(&mut self) {
        self.changes.names.pin().compute(Arc::clone(&self.name), |existing| match existing {
            Some((_, &(holders, _))) if holders <= 1 => papaya::Operation::Remove,
            Some((_, &(holders, generation))) => papaya::Operation::Insert((holders - 1, generation)),
            None => papaya::Operation::Abort(()),
        });
    }
}

impl Live {
    /// The stream's next event, or `None` to end it.
    async fn next(&mut self) -> Option<Event> {
        if self.ended {
            return None;
        }
        if self.shutting {
            return Some(self.drain_then_shutting_down().await);
        }
        loop {
            tokio::select! { biased;
                why = &mut self.close => {
                    // Closed by a takeover, or ended because its client stopped reading.
                    return Some(match why {
                        Ok(OVERFLOWED) => self.withdrawn(OVERFLOWED, "the client did not read this stream's events: the node withdrew the tool"),
                        _ => self.withdrawn("taken_over", "a new stream of the same principal took this tool over"),
                    });
                }
                event = self.rx.recv() => {
                    // The tool loop ends with the node: say so, as the stream's last word.
                    if event.is_none() && *self.shutdown.borrow() {
                        return Some(self.withdrawn("shutting_down", "the node is shutting down: it withdrew the tool"));
                    }
                    return event;
                }
                _ = crate::agent::mcp::await_shutdown(&mut self.shutdown) => {
                    // #974's third review, minor 3: the handler's `cancel` may not be queued yet — drain until the tool
                    // loop lets the channel go, then say why the stream ends.
                    self.shutting = true;
                    return Some(self.drain_then_shutting_down().await);
                }
                _ = &mut self.check => {
                    self.check = next_check();
                    if !self.agent.core.soft_state_holders.holds(&self.key, self.registration) {
                        return Some(self.withdrawn("superseded",
                            "a newer registration of this name on the node serves it now"));
                    }
                    // #974's third review, minor 2: another node provides the name now — `tool_provider` prefers it, so
                    // this stream would be handed nothing. Its record may be one this gateway cannot send to yet; the
                    // stream ends all the same, and the name's calls wait for that provider's marker.
                    let generation = self.name_records.changes.generation(&self.name);
                    let changed = generation != self.seen;
                    self.seen = generation;
                    if let Some(other) = changed.then(|| super::mcp_bridge::other_provider(&self.agent, &self.name)).flatten() {
                        return Some(self.withdrawn("provided_elsewhere",
                            &format!("node {other} provides this name now; a stream provides only a name no other node does")));
                    }
                }
            }
        }
    }

    /// At shutdown: the next queued event, until the tool loop drops the channel (or [`SHUTDOWN_DRAIN_MS`] passes),
    /// then the stream's last word.
    async fn drain_then_shutting_down(&mut self) -> Event {
        let next = tokio::select! {
            event = self.rx.recv() => event,
            _ = mycelium_core::sim_seam::sleep_ms("mcp-provide/shutdown-drain", SHUTDOWN_DRAIN_MS) => None,
        };
        match next {
            Some(event) => event,
            None => self.withdrawn("shutting_down", "the node is shutting down: it withdrew the tool"),
        }
    }

    fn withdrawn(&mut self, reason: &str, message: &str) -> Event {
        self.ended = true;
        Event::default().event("withdrawn").data(json!({"tool": self.name.as_ref(), "reason": reason, "message": message}).to_string())
    }
}

/// Hand an event to the stream: `false` when the stream is gone, or full — then its client is not reading, and the
/// stream is ended and the tool withdrawn.
fn hand(tx: &tokio::sync::mpsc::Sender<Event>, event: Event, streams: &ProvideStreams, name: &str, seq: u64) -> bool {
    // Through the channel-readiness seam: whether the queue was full is a scheduling outcome a replay must repeat.
    match mycelium_core::sim_seam::chan_try_send("mcp-provide/events", tx, event) {
        mycelium_core::sim_seam::ChanVerdict::Sent => true,
        mycelium_core::sim_seam::ChanVerdict::Closed => false,
        mycelium_core::sim_seam::ChanVerdict::Full => {
            warn!(tool = %name, "mcp/provide: the stream's client is not reading its events; the stream is ended and the tool withdrawn");
            streams.end(name, seq, Some(OVERFLOWED));
            false
        }
    }
}

/// The handler the node registers for a provided tool: it hands each call to the stream (`tx`) and waits for its
/// answer, its stream's end, [`answer_window_ms`] or the node's shutdown.
fn call_handler(
    calls: &Arc<ProvidedCalls>,
    streams: &Arc<ProvideStreams>,
    agent: &Arc<crate::agent::TaskCtx>,
    principal: &Arc<str>,
    tool: &Arc<str>,
    seq: u64,
    tx: tokio::sync::mpsc::Sender<Event>,
) -> impl Fn(crate::McpCall, serde_json::Value) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<serde_json::Value, String>> + Send>>
       + Send + Sync + 'static {
    let calls = Arc::clone(calls);
    let streams = Arc::clone(streams);
    let agent = Arc::clone(agent);
    let (principal, tool) = (Arc::clone(principal), Arc::clone(tool));
    move |call: crate::McpCall, arguments: serde_json::Value| {
        let (tx, calls, streams, principal, tool, agent) =
            (tx.clone(), Arc::clone(&calls), Arc::clone(&streams), Arc::clone(&principal), Arc::clone(&tool), Arc::clone(&agent));
        Box::pin(async move {
            let mut shutdown = agent.shutdown_tx.subscribe();
            // The tool loop serves a gateway-hosted tool only a call this node's gateway dispatched and is still waiting
            // on: it claimed the dispatch's record (`McpCall::dispatch`) and checked it is still there just before this.
            let window = answer_window_for(&call);
            if window == 0 {
                return Err("no time was left on the gateway's wait to hand this call to the stream providing the tool".to_string());
            }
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
            if !hand(&tx, event, &streams, &tool, seq) {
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
                    // Test hook: queue the `cancel` late, after the stream has seen the shutdown.
                    #[cfg(test)]
                    {
                        let delay = TEST_SHUTDOWN_CANCEL_DELAY_MS.pin().get(&agent.node_id.to_string()).copied();
                        if let Some(ms) = delay {
                            tokio::time::sleep(Duration::from_millis(ms)).await;
                        }
                    }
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

    fn handle() -> crate::agent::mcp::McpToolHandle {
        crate::agent::mcp::McpToolHandle { _cancel: tokio::sync::oneshot::channel().0 }
    }

    const ROOMY: Limits = Limits { node: 256, principal: 16, opens: 1_000 };

    /// Open `name` for `principal` and establish it with registration `id`; returns the seq and the close receiver.
    fn open(streams: &ProvideStreams, name: &Arc<str>, principal: &Arc<str>, id: u64) -> (u64, tokio::sync::oneshot::Receiver<&'static str>) {
        let Reserved::Yes { seq, .. } = streams.reserve(name, principal, ROOMY) else { panic!("reserved") };
        let (tx, rx) = tokio::sync::oneshot::channel();
        streams.established(name, seq, id, handle(), tx);
        (seq, rx)
    }

    /// **A failed takeover does not resurrect a stream that ended meanwhile** (#974's second review, M1): the slot it
    /// would have taken over is dropped, not restored, so the name is neither held against others nor counted.
    #[test]
    fn a_failed_takeover_does_not_resurrect_an_ended_stream() {
        let streams = ProvideStreams::default();
        let (name, p1): (Arc<str>, Arc<str>) = (Arc::from("t"), Arc::from("p1"));
        let (_, old_body) = open(&streams, &name, &p1, 7);
        let Reserved::Yes { seq, taken_over } = streams.reserve(&name, &p1, ROOMY) else { panic!("a takeover") };
        assert_eq!(taken_over.as_ref().map(|s| s.registration), Some(7));
        drop(old_body); // the old stream's body goes while the takeover is in flight
        streams.release(&name, &p1, seq, taken_over, false);
        assert!(!streams.lock().slots.contains_key(&name), "not restored");
        assert!(matches!(streams.reserve(&name, &Arc::from("p2"), ROOMY), Reserved::Yes { .. }), "free to another principal");
        // An open one is restored.
        let streams = ProvideStreams::default();
        let (_, _body) = open(&streams, &name, &p1, 7);
        let Reserved::Yes { seq, taken_over } = streams.reserve(&name, &p1, ROOMY) else { panic!("a takeover") };
        streams.release(&name, &p1, seq, taken_over, false);
        assert_eq!(streams.lock().slots.get(&name).map(|s| s.registration), Some(7), "restored");
    }

    /// **The same principal's reconnect** (#974's second review, M2): after its stream closed, it takes over the
    /// registration the node may not yet have withdrawn (`own` names it); while its own open is still being made it is
    /// told to retry (`Settling`), never `Held`; another principal's open stream is `Held`.
    #[test]
    fn the_same_principals_reconnect_takes_over_or_is_told_to_retry() {
        let streams = ProvideStreams::default();
        let (name, p1, p2): (Arc<str>, Arc<str>, Arc<str>) = (Arc::from("t"), Arc::from("p1"), Arc::from("p2"));
        let (seq, _body) = open(&streams, &name, &p1, 9);
        streams.end(&name, seq, None); // closed cleanly; its registration may still be live
        let Reserved::Yes { taken_over, .. } = streams.reserve(&name, &p1, ROOMY) else { panic!("a reconnect") };
        assert_eq!(taken_over.map(|s| s.registration), Some(9), "the closed stream's registration is taken over");
        // Its own open still being made (the slot just reserved is pending).
        assert!(matches!(streams.reserve(&name, &p1, ROOMY), Reserved::Settling));
        let other: Arc<str> = Arc::from("u");
        let (_, _open_body) = open(&streams, &other, &p1, 3);
        assert!(matches!(streams.reserve(&other, &p2, ROOMY), Reserved::Held));
    }

    /// **Opens are rate-limited per principal** (#974's second review, M5): past the window's limit an open is refused,
    /// whatever its name; another principal is not.
    #[test]
    fn opens_are_rate_limited_per_principal() {
        let streams = ProvideStreams::default();
        let (p1, p2): (Arc<str>, Arc<str>) = (Arc::from("p1"), Arc::from("p2"));
        let limits = Limits { opens: 2, ..ROOMY };
        for n in ["a", "b"] {
            assert!(matches!(streams.reserve(&Arc::from(n), &p1, limits), Reserved::Yes { .. }));
        }
        assert!(matches!(streams.reserve(&Arc::from("c"), &p1, limits), Reserved::RateLimited(2)));
        assert!(matches!(streams.reserve(&Arc::from("c"), &p2, limits), Reserved::Yes { .. }));
    }

    /// **The answer window runs from the gateway's issue of the call** (#974's second review, M6): time the provider's
    /// own checks took comes off it; never more than five sixths of `/mcp`'s wait; nothing when none is left.
    #[test]
    fn the_answer_window_runs_from_the_calls_issue() {
        assert_eq!(answer_window_ms(30_000, 0), 25_000);
        assert_eq!(answer_window_ms(30_000, 10_000), 15_000, "10 s spent before the stream was handed it");
        assert_eq!(answer_window_ms(30_000, 26_000), 0, "spent");
        assert_eq!(answer_window_ms(30_000, 44_000), 0, "a call older than /mcp's whole wait is spent, not renewed");
    }

    /// **Only the same principal's registration is displaced** (#974's third review, minor 1): another principal's
    /// closed stream's registration is not named, so while it is live the new open is refused.
    #[test]
    fn only_the_same_principals_registration_is_displaced() {
        let slot = |p: &str, id| Slot { seq: 1, principal: Arc::from(p), registration: id, handle: None, close: None, closed_at: None };
        let p1: Arc<str> = Arc::from("p1");
        assert_eq!(own_registrations(Some(&slot("p1", 7)), &p1), vec![7]);
        assert!(own_registrations(Some(&slot("p2", 7)), &p1).is_empty(), "another principal's");
        assert!(own_registrations(Some(&slot("p1", 0)), &p1).is_empty(), "never registered");
        assert!(own_registrations(None, &p1).is_empty());
    }

    /// A call this node's gateway dispatched to itself, envelope `id`, its dispatch waiting 30 s (as the tool loop hands
    /// it over).
    fn gateway_call(_ctx: &crate::agent::TaskCtx, node: &crate::NodeId, id: u64) -> crate::McpCall {
        let caller = crate::agent::gateway_caller::GatewayCaller {
            call_mandate: None, client_signed: None, exchanged: None, misplaced_causal: false,
            principal: crate::PRINCIPAL_ANONYMOUS.to_string(), via: node.clone(), scopes: vec![], issued_at_ms: 0,
            attestation: crate::agent::gateway_caller::CallerAttestation::UnauthenticatedMesh,
            mandate: None, resource: None, envelope_id: Some(id),
        };
        crate::McpCall {
            principal: crate::RequestPrincipal::Client(caller), carried_mandate: None,
            dispatch: Some((id, mycelium_core::sim_seam::mono_instant(), Duration::from_secs(30), 0)),
        }
    }

    /// **A stream whose client stops reading is ended, its tool withdrawn and its name freed** (#974's third review,
    /// I-A), without a socket: the handler is called directly until the stream's channel is full. The stream's next
    /// and last event is `withdrawn` (`overflowed`); the registration's record goes; the slot is closed, so a reconnect
    /// is reserved and counts against no cap.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_stream_whose_client_stops_reading_is_ended_and_its_name_freed() {
        let port = crate::test_util::alloc_port();
        let mut cfg = crate::GossipConfig::default();
        cfg.bind_port = port;
        let node = crate::NodeId::new("127.0.0.1", port).unwrap();
        let agent = Arc::new(crate::GossipAgent::new(node.clone(), cfg));
        agent.start().await.unwrap();
        let ctx = Arc::clone(&agent.task_ctx);
        let streams = Arc::new(ProvideStreams::default());
        let calls: Arc<ProvidedCalls> = Arc::new(papaya::HashMap::new());
        let (name, p): (Arc<str>, Arc<str>) = (Arc::from("full"), Arc::from("p"));
        let Reserved::Yes { seq, .. } = streams.reserve(&name, &p, ROOMY) else { panic!("reserved") };
        let (tx, rx) = tokio::sync::mpsc::channel(EVENT_BUFFER);
        let handler = Arc::new(call_handler(&calls, &streams, &ctx, &p, &name, seq, tx));
        let (handle, registration) = crate::McpHandle { ctx: Arc::clone(&ctx) }
            .register_gateway_hosted(Arc::clone(&name), registered_schema(None, None).ok().unwrap(), |_, _| async { Ok(json!(null)) }, false, &[])
            .ok().unwrap();
        let (close_tx, close_rx) = tokio::sync::oneshot::channel();
        streams.established(&name, seq, registration, handle, close_tx);
        let key = format!("tools/full/{node}");
        assert!(mycelium_core::ops::kv_get(&ctx, &key).is_some(), "registered");

        // One call more than the channel holds; nobody reads.
        let pending: Vec<_> = (0..=EVENT_BUFFER as u64).map(|i| {
            let h = Arc::clone(&handler);
            let call = gateway_call(&ctx, &node, 1_000 + i);
            tokio::spawn(async move { h(call, json!({})).await })
        }).collect();
        let mut live = Live {
            rx,
            close: close_rx,
            shutdown: ctx.shutdown_tx.subscribe(),
            _slot: SlotGuard { streams: Arc::clone(&streams), name: Arc::clone(&name), seq },
            agent: Arc::clone(&ctx),
            check: next_check(),
            name_records: NameWatch::new(&Arc::new(NameChanges::default()), &name),
            seen: None,
            key: Arc::from(key.as_str()),
            registration,
            name: Arc::clone(&name),
            ended: false,
            shutting: false,
        };
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        while streams.lock().slots.get(&name).is_some_and(|s| s.closed_at.is_none()) {
            assert!(tokio::time::Instant::now() < deadline, "the full channel ended the stream");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let last = format!("{:?}", tokio::time::timeout(Duration::from_secs(5), live.next()).await.expect("an event").expect("one"));
        assert!(last.contains("withdrawn") && last.contains("overflowed"), "{last}");
        assert!(live.next().await.is_none(), "and nothing after it");
        drop(live);
        for p in pending {
            let answered = tokio::time::timeout(Duration::from_secs(5), p).await.expect("each call answered").unwrap();
            assert!(answered.is_err(), "answered an error: the stream ended");
        }
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        while mycelium_core::ops::kv_get(&ctx, &key).is_some() {
            assert!(tokio::time::Instant::now() < deadline, "the registration is withdrawn");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(matches!(streams.reserve(&name, &p, Limits { principal: 1, node: 1, ..ROOMY }), Reserved::Yes { .. }),
            "a reconnect is reserved: the ended stream counts against no cap");
        agent.shutdown().await;
    }

    /// **A refusal by a closed stream's registration still being withdrawn passes with time** (#974's fourth review,
    /// finding 4): `tool_name_settling`, not `tool_name_held`; and the closed slot is kept, so the retry sees it.
    #[test]
    fn a_closed_streams_withdrawing_registration_is_settling_not_held() {
        let slot = |closed: bool, id| Slot {
            seq: 1, principal: Arc::from("p1"), registration: id, handle: None, close: None,
            closed_at: closed.then(mycelium_core::sim_seam::mono_instant),
        };
        assert!(closed_registration_withdrawing(Some(&slot(true, 7)), 7));
        assert!(!closed_registration_withdrawing(Some(&slot(true, 7)), 8),
            "another registration holds the name (a Rust tool registered since): held, not settling (fifth review, M1)");
        assert!(!closed_registration_withdrawing(Some(&slot(false, 7)), 7), "an open stream's: held");
        assert!(!closed_registration_withdrawing(Some(&slot(true, 0)), 0));
        assert!(!closed_registration_withdrawing(None, 7));
        let streams = ProvideStreams::default();
        let name: Arc<str> = Arc::from("t");
        let (seq, _body) = open(&streams, &name, &Arc::from("p1"), 7);
        streams.end(&name, seq, None);
        let p2: Arc<str> = Arc::from("p2");
        let Reserved::Yes { seq, taken_over } = streams.reserve(&name, &p2, ROOMY) else { panic!("reserved") };
        streams.release(&name, &p2, seq, taken_over, true);
        assert!(streams.lock().slots.get(&name).is_some_and(|s| s.closed_at.is_some()), "the closed record is kept");
    }

    /// **The once-a-second check runs however busy the stream is** (#974's fourth review, finding 5): events every
    /// 200 ms, and a newer registration of the name; the stream still ends `superseded`.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_check_runs_on_a_busy_stream() {
        let port = crate::test_util::alloc_port();
        let mut cfg = crate::GossipConfig::default();
        cfg.bind_port = port;
        let node = crate::NodeId::new("127.0.0.1", port).unwrap();
        let agent = Arc::new(crate::GossipAgent::new(node.clone(), cfg));
        agent.start().await.unwrap();
        let ctx = Arc::clone(&agent.task_ctx);
        let streams = Arc::new(ProvideStreams::default());
        let (name, p): (Arc<str>, Arc<str>) = (Arc::from("busy"), Arc::from("p"));
        let Reserved::Yes { seq, .. } = streams.reserve(&name, &p, ROOMY) else { panic!("reserved") };
        let (handle, registration) = crate::McpHandle { ctx: Arc::clone(&ctx) }
            .register_gateway_hosted(Arc::clone(&name), registered_schema(None, None).ok().unwrap(), |_, _| async { Ok(json!(null)) }, false, &[])
            .ok().unwrap();
        let (close_tx, close_rx) = tokio::sync::oneshot::channel();
        streams.established(&name, seq, registration, handle, close_tx);
        let (tx, rx) = tokio::sync::mpsc::channel(EVENT_BUFFER);
        let feeder = tokio::spawn(async move {
            loop {
                if tx.send(Event::default().event("tick").data("{}")).await.is_err() {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(200)).await;
            }
        });
        let mut live = Live {
            rx,
            close: close_rx,
            shutdown: ctx.shutdown_tx.subscribe(),
            _slot: SlotGuard { streams: Arc::clone(&streams), name: Arc::clone(&name), seq },
            agent: Arc::clone(&ctx),
            check: next_check(),
            name_records: NameWatch::new(&Arc::new(NameChanges::default()), &name),
            seen: None,
            key: Arc::from(format!("tools/busy/{node}").as_str()),
            registration,
            name: Arc::clone(&name),
            ended: false,
            shutting: false,
        };
        let _newer = agent.mcp().register_mcp_tool("busy", json!({"type": "object"}), |_| async { Ok(json!("native")) });
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        let mut last = String::new();
        while tokio::time::Instant::now() < deadline {
            match tokio::time::timeout_at(deadline, live.next()).await {
                Ok(Some(event)) => {
                    last = format!("{event:?}");
                    if last.contains("withdrawn") {
                        break;
                    }
                }
                _ => break,
            }
        }
        assert!(last.contains("withdrawn") && last.contains("superseded"), "the check ran: {last}");
        drop(live);
        feeder.abort();
        agent.shutdown().await;
    }

    /// **Only a settling refusal is refunded to the rate limit** (#974's fifth review, M1; sixth review, 1): the
    /// retry of a `tool_name_settling` open is not rate-limited; a held refusal stays counted.
    #[test]
    fn only_a_settling_refusal_is_refunded() {
        let (name, p): (Arc<str>, Arc<str>) = (Arc::from("t"), Arc::from("p"));
        let limits = Limits { opens: 1, ..ROOMY };
        let streams = ProvideStreams::default();
        let Reserved::Yes { seq, taken_over } = streams.reserve(&name, &p, limits) else { panic!("reserved") };
        streams.release(&name, &p, seq, taken_over, true); // settling
        assert!(matches!(streams.reserve(&name, &p, limits), Reserved::Yes { .. }), "the retry is not rate-limited");
        let streams = ProvideStreams::default();
        let Reserved::Yes { seq, taken_over } = streams.reserve(&name, &p, limits) else { panic!("reserved") };
        streams.release(&name, &p, seq, taken_over, false); // held
        assert!(matches!(streams.reserve(&name, &p, limits), Reserved::RateLimited(1)), "a held refusal stays counted");
    }

    /// **A write under another name leaves a stream's generation unchanged** (#974's seventh review, 3b): only a write
    /// under `tools/{its name}/` wakes it.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_write_under_another_name_does_not_wake_a_stream() {
        let port = crate::test_util::alloc_port();
        let mut cfg = crate::GossipConfig::default();
        cfg.bind_port = port;
        let agent = crate::GossipAgent::new(crate::NodeId::new("127.0.0.1", port).unwrap(), cfg);
        agent.start().await.unwrap();
        let changes = Arc::new(NameChanges::install(&agent.task_ctx.kv_state));
        let mine: Arc<str> = Arc::from("mine");
        let _watch = NameWatch::new(&changes, &mine);
        let before = changes.generation("mine");
        assert!(agent.kv().set("tools/other/n1", b"{}".to_vec()));
        assert_eq!(changes.generation("mine"), before, "another name's write does not wake it");
        assert!(agent.kv().set("tools/mine/n1", b"{}".to_vec()));
        assert_ne!(changes.generation("mine"), before, "its own name's write does");
        agent.shutdown().await;
    }

    /// **A claim tells a second delivery from another loop's call** (#974's ninth review, 1): the claimer's own second
    /// claim is `Again` (a dropped duplicate, counted by the loop); another registration's loop gets `ByOther` (not this
    /// loop's call, not counted); with no record, `Absent`.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_claim_tells_a_second_delivery_from_another_loops_call() {
        use crate::agent::gateway_caller::{claim_self_dispatch, Claim};
        let port = crate::test_util::alloc_port();
        let mut cfg = crate::GossipConfig::default();
        cfg.bind_port = port;
        let agent = crate::GossipAgent::new(crate::NodeId::new("127.0.0.1", port).unwrap(), cfg);
        let ctx = &agent.task_ctx;
        let start = mycelium_core::sim_seam::mono_instant();
        ctx.self_dispatches.pin().insert(7, (start, Duration::from_secs(30), 3, None));
        assert_eq!(claim_self_dispatch(ctx, 7, 100), Claim::Claimed(start, Duration::from_secs(30), 3));
        assert_eq!(claim_self_dispatch(ctx, 7, 100), Claim::Again, "the same loop again: a second delivery");
        assert_eq!(claim_self_dispatch(ctx, 7, 200), Claim::ByOther, "another registration's loop");
        assert_eq!(claim_self_dispatch(ctx, 8, 100), Claim::Absent);
        assert!(crate::agent::gateway_caller::self_dispatch_waiting(ctx, 7, 3));
        assert!(!crate::agent::gateway_caller::self_dispatch_waiting(ctx, 7, 4), "another dispatch's token: not this one's");
    }
}
