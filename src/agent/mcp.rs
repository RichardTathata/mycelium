//! MCP (Model Context Protocol) bridge — Layer 4 server + client roles.
//!
//! **Server role** (`register_mcp_tool`): tools are registered under
//! `tools/{name}/{node_id}` in the KV store. The HTTP `/mcp` endpoint
//! (Phase 2, `http/mcp_bridge.rs`) scans this prefix for `tools/list` and routes
//! `tools/call` invocations to the provider via `rpc_call`.
//!
//! **Client role** (`connect_mcp_server`): bridges an external MCP server's
//! tools into the Mycelium mesh. Discovered tools are written to KV under the
//! same `tools/` namespace and calls are proxied outbound to the remote server.

use crate::signal::Signal;
use super::rpc::{RpcRequest, rpc_respond_ctx};
use super::gateway_caller::{self, RequestPrincipal};
use bytes::Bytes;
use serde_json::json;
use std::sync::Arc;
use tokio::sync::{mpsc, oneshot, watch};
use tracing::warn;

use super::TaskCtx;

/// Handle returned by [`McpHandle::register_mcp_tool`](crate::McpHandle::register_mcp_tool).
///
/// Dropping this handle withdraws this registration of the tool's KV entry
/// (`tools/{name}/{node_id}`) and stops the handler task. Of two registrations of one name on this node, the
/// newest's schema is the one the key carries and its handler the one that serves; dropping it writes the older
/// one's schema back, dropping the older writes nothing, and the last tombstones the key (ER10). While the handle is live the tool is discoverable
/// via `scan_prefix("tools/")` and callable through the signal mesh or the
/// HTTP `/mcp` endpoint.
#[must_use = "dropping McpToolHandle immediately retracts the tool"]
pub struct McpToolHandle {
    pub(super) _cancel: oneshot::Sender<()>,
}

/// Error type for MCP operations.
#[non_exhaustive]
#[derive(Debug)]
pub enum McpError {
    /// Underlying RPC call timed out.
    Rpc(super::rpc::RpcError),
    /// JSON serialisation or deserialisation failed.
    SerdeJson(String),
    /// No provider found for the requested tool name.
    ToolNotFound(String),
    /// Tool handler returned an error.
    ToolError(String),
    /// Network or HTTP transport error.
    Transport(String),
}

impl std::fmt::Display for McpError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            McpError::Rpc(e)             => write!(f, "rpc error: {e}"),
            McpError::SerdeJson(s)       => write!(f, "json error: {s}"),
            McpError::ToolNotFound(name) => write!(f, "tool not found: {name}"),
            McpError::ToolError(msg)     => write!(f, "tool error: {msg}"),
            McpError::Transport(msg)     => write!(f, "transport error: {msg}"),
        }
    }
}

impl std::error::Error for McpError {}

impl From<super::rpc::RpcError> for McpError {
    fn from(e: super::rpc::RpcError) -> Self {
        McpError::Rpc(e)
    }
}

/// **The marker of a tool an SDK application provides through a gateway stream** (#974's review, finding 1): a
/// top-level key of the `tools/{name}/{node}` value, `true` on a record `POST /gateway/mcp/provide` wrote. Such a tool
/// is callable **only through its own node's gateway**: every other node's `/mcp` (`tools/list`, `tools/call`) and
/// grant door pass a marked record of another node over, and the providing node refuses a call that did not come in
/// through its own gateway ([`GATEWAY_HOSTED_REFUSED`]). Without it, a stream on a node whose id sorted first took
/// every gateway's calls of the name. An `x-` key: the value is the tool's JSON Schema, which keeps unknown keywords,
/// so a reader that predates the marker parses the record as before; `/mcp`'s `tools/list` strips it.
#[cfg(feature = "gateway")]
pub(crate) const GATEWAY_HOSTED: &str = "x-mycelium-gateway-hosted";

/// The `data.reason` a providing node answers a call of a gateway-hosted tool that did not come in through its own
/// gateway (JSON-RPC -32601): a member's direct `mcp.invoke`, or another gateway's dispatch.
pub(crate) const GATEWAY_HOSTED_REFUSED: &str = "gateway_hosted_tool";

/// Whether a `tools/` record's value marks a gateway-hosted tool ([`GATEWAY_HOSTED`]). A value that is not a JSON
/// object, or has no marker, is an ordinary tool.
#[cfg(feature = "gateway")]
pub(crate) fn is_gateway_hosted(value: &[u8]) -> bool {
    serde_json::from_slice::<serde_json::Value>(value)
        .is_ok_and(|v| v.get(GATEWAY_HOSTED).and_then(serde_json::Value::as_bool) == Some(true))
}

/// Whether a gateway-hosted tool may be served this call: only a gateway client's call that **this node's own gateway**
/// dispatched (`via` is the frame's sender, signature-verified under `tls`). A member acting for itself — this node's
/// own code included — and another node's gateway are refused.
fn admitted_as_gateway_hosted(ctx: &TaskCtx, principal: &RequestPrincipal) -> bool {
    matches!(principal, RequestPrincipal::Client(c) if c.via == ctx.node_id)
}

/// The refusal of a call of a gateway-hosted tool that did not come in through this node's gateway.
fn refuse_gateway_hosted(ctx: &Arc<TaskCtx>, tool_name: &str, req: &RpcRequest, rpc_req: &serde_json::Value) {
    warn!(tool = %tool_name, sender = %req.sender(), "mcp.invoke: refused: a gateway-hosted tool is served only through this node's own gateway");
    let response = json!({
        "jsonrpc": "2.0",
        "id": rpc_req["id"],
        "error": {
            "code": -32601,
            "message": format!("tool not found: `{tool_name}` is provided through its node's own gateway only, and this call did not come in through it ({GATEWAY_HOSTED_REFUSED})"),
            "data": {"reason": GATEWAY_HOSTED_REFUSED},
        },
    });
    rpc_respond_ctx(ctx, req, Bytes::from(response.to_string().into_bytes()));
}


/// What a tool handler is told about the call it is serving: who it is authorised **as**, and the
/// mandate the request **carried** (not verified — the provider's enforcement point verified it
/// before the handler ran, when enforcement is on; a destination verifies it for itself again).
/// A gateway client's call carries the mandate on its caller context; a member's own mandated
/// direct call carries it on its self envelope, and this is the only place it reaches a handler.
#[non_exhaustive]
#[derive(Clone, Debug)]
pub struct McpCall {
    pub principal: RequestPrincipal,
    pub carried_mandate: Option<serde_json::Value>,
    /// A gateway-hosted tool's call (#974): the dispatch this node's gateway is waiting on for it — its envelope id,
    /// when it began on the node's monotonic clock, how long the dispatcher waits, and its guard's token — claimed by
    /// the tool loop.
    #[cfg_attr(not(feature = "gateway"), allow(dead_code))] // only a gateway-hosted tool's loop and handler read it
    pub(crate) dispatch: Option<(u64, std::time::Instant, std::time::Duration, u64)>,
}

impl McpCall {
    /// The principal as a mandate names it: a gateway client's principal, or `node:{id}` for a
    /// member acting for itself — the holder string a member's own grant carries.
    pub fn principal_string(&self) -> String {
        match &self.principal {
            RequestPrincipal::Node(n) => gateway_caller::node_principal(n),
            RequestPrincipal::Client(c) => c.principal.clone(),
        }
    }
}

/// What a registrant runs once its tool's registration has been withdrawn (security review SR10's review, L2): the
/// wasm host forgets the registration's id then.
pub(crate) type OnWithdrawn = Box<dyn FnOnce() + Send + 'static>;

/// Runs its hook when dropped — after the tool loop's `HeldKey` has withdrawn, however the loop ends.
struct WithdrawnHook(Option<OnWithdrawn>);

impl Drop for WithdrawnHook {
    fn drop(&mut self) {
        if let Some(hook) = self.0.take() {
            hook();
        }
    }
}

/// A deferred provider check's caller, as the tool loop answers it (post-360 row K2): the request, its JSON-RPC body,
/// and the call it is.
#[cfg(all(feature = "gateway", feature = "tls"))]
type McpCarry = (RpcRequest, serde_json::Value, McpCall);

#[allow(clippy::too_many_arguments)] // the loop's channels, its tool, its handler, and whether that handler can stop
pub(super) async fn run_mcp_tool_task<F, Fut>(
    ctx:             Arc<TaskCtx>,
    mut cancel_rx:   oneshot::Receiver<()>,
    mut shutdown_rx: watch::Receiver<bool>,
    held:            mycelium_core::kv_persist::HeldKey,
    tool_name:       Arc<str>,
    mut rx:          mpsc::Receiver<Signal>,
    handler:         F,
    #[cfg_attr(not(all(feature = "gateway", feature = "tls")), allow(unused_variables))] stops: bool,
    gateway_hosted:  bool,
    on_withdrawn:    Option<OnWithdrawn>,
)
where
    F: Fn(McpCall, serde_json::Value) -> Fut + Send + Sync + 'static,
    Fut: std::future::Future<Output = Result<serde_json::Value, String>> + Send + 'static,
{
    // Locals drop in reverse order: `held` (rebound after it) withdraws before the hook runs, also when this task is
    // dropped unfinished (SR10's review, L2).
    let _on_withdrawn = WithdrawnHook(on_withdrawn);
    let held = held;
    // Provider checks settling a seat claim run beside this loop, bounded, so one claim never stalls the calls behind
    // it (#642's review, findings 1 and N2); handlers still run one at a time, here, and every other check is inline.
    #[cfg(all(feature = "gateway", feature = "tls"))]
    let mut pending: super::provider_enforcement::DeferredChecks<McpCarry> =
        super::provider_enforcement::DeferredChecks::new(&ctx);
    loop {
        #[cfg(all(feature = "gateway", feature = "tls"))]
        let req = {
            let full = pending.is_full();
            tokio::select! { biased;
                _ = &mut cancel_rx => break,
                _ = await_shutdown(&mut shutdown_rx) => break,
                Some(((req, rpc_req, call), checked)) = pending.next(), if !pending.is_empty() => {
                    match checked {
                        Ok(admission) => serve_mcp_call(&ctx, &req, &rpc_req, call, admission, &handler).await,
                        Err(refusal) => refuse_mcp_call(&ctx, &tool_name, &req, &rpc_req, &refusal),
                    }
                    continue;
                }
                result = rx.recv(), if !full => match result {
                    Some(req) => req,
                    None => break,
                },
            }
        };
        #[cfg(not(all(feature = "gateway", feature = "tls")))]
        let req = tokio::select! { biased;
            _ = &mut cancel_rx => break,
            _ = await_shutdown(&mut shutdown_rx) => break,
            result = rx.recv() => match result {
                Some(req) => req,
                None => break,
            },
        };

        let req = RpcRequest::from(req);
        let rpc_req: serde_json::Value = match serde_json::from_slice(&req.payload()) {
            Ok(v)  => v,
            Err(e) => {
                warn!(tool = %tool_name, err = %e, "mcp.invoke: malformed JSON-RPC — skipping");
                continue;
            }
        };

        let req_name = rpc_req["params"]["name"].as_str().unwrap_or("");
        // Only the newest registration of the name on this node serves it (ER10): two loops on `mcp.invoke` that
        // both answered gave the caller whichever reply came first, from a tool the key no longer advertised.
        if req_name != tool_name.as_ref() || !held.holds() {
            continue;
        }

        // Item 7: who is calling — the gateway client behind a verified context, or the sending
        // node itself. A context that fails verification is refused with an error reply; the
        // handler never runs as if the node had called.
        let (principal, carried_mandate) = match gateway_caller::received_principal_and_mandate(&ctx, &req) {
            Ok(p) => p,
            // Post-360 row E: a replay is dropped unanswered (see `rpc_rx`).
            Err(e) if e.unanswered() => {
                warn!(tool = %tool_name, sender = %req.sender(), "mcp.invoke: dropped unanswered: {e}");
                continue;
            }
            Err(e) => {
                warn!(tool = %tool_name, sender = %req.sender(), "mcp.invoke: caller context refused: {e}");
                let response = json!({
                    "jsonrpc": "2.0",
                    "id": rpc_req["id"],
                    // The reason travels too (#745's review): a client tells `client_key_unknown` (retry) from
                    // `client_key_superseded` (final), and the gateway gives back a grant's use refused before running.
                    "error": {"code": -32022, "message": format!("caller context refused: {e}"), "data": {"reason": e.code()}},
                });
                rpc_respond_ctx(&ctx, &req, Bytes::from(response.to_string().into_bytes()));
                continue;
            }
        };
        // #974's review, finding 1: a gateway-hosted tool is served only through this node's own gateway — refused
        // here too, not only passed over by other gateways, since a node that predates the marker does not pass it over
        // and a member's direct `mcp.invoke` passes no gateway at all.
        if gateway_hosted && !admitted_as_gateway_hosted(&ctx, &principal) {
            refuse_gateway_hosted(&ctx, &tool_name, &req, &rpc_req);
            continue;
        }
        // #974's fifth to seventh reviews: the dispatch this node's gateway is waiting on for a gateway-hosted call,
        // taken here, so a second delivery of the envelope finds none. With none, nobody waits for an answer — a
        // duplicate, or a call whose dispatcher gave up — and the call is **dropped unanswered**, as a replay is: an
        // error reply could reach the caller before the real answer.
        // Claimed, not removed (#974's eighth review): the dispatcher's guard still removes it if the dispatcher gives up
        // while the provider's checks run, and `serve_mcp_call` drops the call then.
        #[cfg(feature = "gateway")]
        let envelope_id = match &principal {
            RequestPrincipal::Client(c) => Some(c.envelope_id),
            RequestPrincipal::Node(_) => None,
        };
        #[cfg(feature = "gateway")]
        let dispatch = match envelope_id.filter(|_| gateway_hosted) {
            None => None,
            Some(id) => match super::gateway_caller::claim_self_dispatch(&ctx, id, held.registration_id()) {
                super::gateway_caller::Claim::Claimed(start, wait, token) => Some((id, start, wait, token)),
                // Another loop's call (a takeover's other registration): not a drop (#974's ninth review).
                super::gateway_caller::Claim::ByOther => {
                    tracing::debug!(tool = %tool_name, envelope_id = id, "mcp.invoke: claimed by another registration's loop");
                    continue;
                }
                super::gateway_caller::Claim::Again => {
                    drop_unwaited(&ctx, &tool_name, &req, Some(id), "a second delivery of a call already handed out");
                    continue;
                }
                super::gateway_caller::Claim::Absent => None,
            },
        };
        #[cfg(not(feature = "gateway"))]
        let (envelope_id, dispatch) = (None::<u64>, None);
        if gateway_hosted && dispatch.is_none() {
            drop_unwaited(&ctx, &tool_name, &req, envelope_id, "its gateway stopped waiting, or never dispatched it");
            continue;
        }
        // Test hook: hold the loop after the claim, as a slow provider check does.
        #[cfg(all(test, feature = "gateway"))]
        {
            let hold = TEST_HOLD_AFTER_CLAIM_MS.pin().get(&ctx.node_id.to_string()).copied();
            if let Some(ms) = hold.filter(|_| gateway_hosted) {
                tokio::time::sleep(std::time::Duration::from_millis(ms)).await;
            }
        }
        // C10: under a mandate, the handler is cancelled if the mandate lapses while it runs.
        let call = McpCall { principal, carried_mandate, dispatch };

        // Closure plan C3: authority is decided here too, not only at a gateway, before the handler
        // sees the call. Inert unless provider enforcement is on.
        // C4: the admission (a cohort-budget slot, if a budget is attached) is held across the
        // handler, so the call counts as in flight until it returns.
        #[cfg(all(feature = "gateway", feature = "tls"))]
        match super::provider_enforcement::check(&ctx, &req, false, super::provider_enforcement::Door::McpTool { stops }).await {
            super::provider_enforcement::Checked::Done(Ok(admission)) => {
                serve_mcp_call(&ctx, &req, &rpc_req, call, admission, &handler).await
            }
            super::provider_enforcement::Checked::Done(Err(refusal)) => refuse_mcp_call(&ctx, &tool_name, &req, &rpc_req, &refusal),
            super::provider_enforcement::Checked::Waiting(waiting) => pending.spawn(waiting, (req, rpc_req, call)),
        }
        #[cfg(not(all(feature = "gateway", feature = "tls")))]
        serve_mcp_call(&ctx, &req, &rpc_req, call, &handler).await;
    }

    // Calls still settling a claim when the loop ends are answered, never left to time out (#642's review, N5).
    #[cfg(all(feature = "gateway", feature = "tls"))]
    for (req, rpc_req, _) in pending.abandon() {
        refuse_mcp_call(&ctx, &tool_name, &req, &rpc_req, &super::provider_enforcement::withdrawn());
    }

    // Withdraw this registration whether we exited via cancel or shutdown (ER10): nothing while a newer registration
    // of the name holds the key, the older one's schema when this one held it, a tombstone when it was the last —
    // signed before its apply, as `kv_persist`'s is (#611).
    held.withdraw().await;
}

/// Test hook: how long a gateway-hosted tool's loop holds after claiming a call, per node — a slow provider check.
#[cfg(all(test, feature = "gateway"))]
pub(crate) static TEST_HOLD_AFTER_CLAIM_MS: std::sync::LazyLock<papaya::HashMap<String, u64>> =
    std::sync::LazyLock::new(papaya::HashMap::new);

/// **Drop a gateway-hosted call nobody waits for, unanswered** (#974's seventh and eighth reviews): a second delivery
/// of its envelope, or one whose dispatcher gave up. An error reply could reach the caller ahead of the real answer, so
/// none is sent, as for a replay. Logged with the envelope id and the sender, and counted (`GET /stats`
/// `gateway_hosted_calls_dropped`).
#[cfg_attr(not(feature = "gateway"), allow(unused_variables))] // the counter is the gateway's
fn drop_unwaited(ctx: &TaskCtx, tool_name: &str, req: &RpcRequest, envelope_id: Option<u64>, why: &str) {
    warn!(tool = %tool_name, sender = %req.sender(), envelope_id = ?envelope_id,
          "mcp.invoke: dropped unanswered: no dispatcher waits for this call ({why})");
    #[cfg(feature = "gateway")]
    ctx.gateway_hosted_dropped.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
}

/// Answer a call the provider check refused.
#[cfg(all(feature = "gateway", feature = "tls"))]
fn refuse_mcp_call(
    ctx: &Arc<TaskCtx>,
    tool_name: &str,
    req: &RpcRequest,
    rpc_req: &serde_json::Value,
    refusal: &super::provider_enforcement::ProviderRefusal,
) {
    warn!(tool = %tool_name, sender = %req.sender(), reason = %refusal.reason,
          "mcp.invoke: refused by provider enforcement");
    rpc_respond_ctx(ctx, req, Bytes::from(refusal.jsonrpc_body(&rpc_req["id"])));
}

/// **The arguments a tool call is decided on, and so the ones its handler is handed**: the call's `arguments`, or
/// `{}` when it carries none — what `provider_enforcement::derive` reads for `mcp.invoke`. Until #788's review (F3)
/// a handler was handed `null` for a call with no `arguments` while the provider decided on `{}`: the value a rule
/// and a mandate's digest were checked against was not the value the tool acted on. The gateway's `/mcp` door sends
/// an explicit `"arguments": null` for a client's call with none, which is decided and handed as `null`.
pub(crate) fn decided_arguments(rpc_req: &serde_json::Value) -> serde_json::Value {
    rpc_req["params"].get("arguments").cloned().unwrap_or_else(|| json!({}))
}

/// Run the handler for an admitted call and answer it.
async fn serve_mcp_call<F, Fut>(
    ctx: &Arc<TaskCtx>,
    req: &RpcRequest,
    rpc_req: &serde_json::Value,
    call: McpCall,
    #[cfg(all(feature = "gateway", feature = "tls"))] admission: super::provider_enforcement::Admission,
    handler: &F,
)
where
    F: Fn(McpCall, serde_json::Value) -> Fut + Send + Sync + 'static,
    Fut: std::future::Future<Output = Result<serde_json::Value, String>> + Send + 'static,
{
    // A gateway-hosted call whose dispatcher gave up while the provider's checks ran: nobody waits for it (#974's
    // eighth review).
    #[cfg(feature = "gateway")]
    if let Some((id, _, _, token)) = call.dispatch
        && !super::gateway_caller::self_dispatch_waiting(ctx, id, token)
    {
        let tool = rpc_req["params"]["name"].as_str().unwrap_or("");
        drop_unwaited(ctx, tool, req, Some(id), "its gateway stopped waiting during the provider's checks");
        return;
    }
    let args = decided_arguments(rpc_req);
    #[cfg(all(feature = "gateway", feature = "tls"))]
    let result = super::provider_enforcement::run(&admission, handler(call, args)).await;
    #[cfg(not(all(feature = "gateway", feature = "tls")))]
    let result = handler(call, args).await;

    let response = match result {
        Ok(val) => json!({
            "jsonrpc": "2.0",
            "id": rpc_req["id"],
            "result": {"content": [{"type": "text", "text": val.to_string()}]},
        }),
        // Stopped while it ran: named, as the bridged loop names it, so that the caller's gateway does not record a failure.
        #[cfg(all(feature = "gateway", feature = "tls"))]
        Err(msg) if admission.is_lapsed() => json!({
            "jsonrpc": "2.0",
            "id": rpc_req["id"],
            "error": {"code": -32603, "message": msg, "data": {"reason": "cancelled"}},
        }),
        Err(msg) => json!({
            "jsonrpc": "2.0",
            "id": rpc_req["id"],
            "error": {"code": -32603, "message": msg},
        }),
    };
    rpc_respond_ctx(ctx, req, Bytes::from(response.to_string().into_bytes()));
}

/// Answer a bridged call the provider check refused.
#[cfg(all(feature = "gateway", feature = "tls"))]
fn refuse_bridged(
    ctx: &Arc<TaskCtx>,
    req: &RpcRequest,
    rpc_req: &serde_json::Value,
    refusal: &super::provider_enforcement::ProviderRefusal,
) {
    warn!(tool = rpc_req["params"]["name"].as_str().unwrap_or(""), sender = %req.sender(), reason = %refusal.reason,
          "mcp.invoke (bridged): refused by provider enforcement");
    rpc_respond_ctx(ctx, req, Bytes::from(refusal.jsonrpc_body(&rpc_req["id"])));
}

/// How a bridge reaches its server: the node's egress-policed client (the allow-list on the URL and every redirect
/// hop), or — when the bridge names a credential binding (`[[mcp_bridge]]`'s `credential`) — the egress gate, which
/// attaches the binding's value in place of its placeholder on a request the binding authorises, refuses it anywhere
/// else, and checks the allow-list on every hop itself. Every request a bridge sends goes through here: the handshake,
/// the tool list, each forward, each cancel notice.
#[cfg(feature = "gateway")]
#[derive(Clone)]
pub(crate) struct BridgeTransport {
    client: reqwest::Client,
    gated: Option<(Arc<super::egress_credentials::EgressCredentials>, Arc<str>)>,
}

#[cfg(feature = "gateway")]
impl BridgeTransport {
    /// No credential: the client, built under the node's egress policy.
    pub(crate) fn plain(client: reqwest::Client) -> Self {
        Self { client, gated: None }
    }

    /// The binding `binding`'s value attached by `gate` on every request.
    pub(crate) fn gated(client: reqwest::Client, gate: Arc<super::egress_credentials::EgressCredentials>, binding: &str) -> Self {
        Self { client, gated: Some((gate, Arc::from(binding))) }
    }

    /// POST `body` to `url`. A failure is a class ([`BridgeFailure`]) — never the URL, whose path and query may carry
    /// a secret, and never a credential's value.
    pub(crate) async fn post(&self, url: &str, body: &serde_json::Value, timeout: Option<std::time::Duration>) -> Result<reqwest::Response, BridgeFailure> {
        use super::egress_credentials::CredentialError;
        let mut rb = self.client.post(url).json(body);
        if let Some(t) = timeout {
            rb = rb.timeout(t);
        }
        // A redirect the client's egress policy refused is the policy's refusal, not an unreachable server (#905's
        // re-review, 3a).
        let of = |e: &reqwest::Error| {
            if e.is_redirect() {
                BridgeFailure::EgressDenied
            } else if e.is_timeout() {
                BridgeFailure::TimedOut
            } else {
                BridgeFailure::Unreachable
            }
        };
        let Some((gate, binding)) = &self.gated else {
            return rb.send().await.map_err(|e| of(&e));
        };
        let req = rb
            .header(reqwest::header::AUTHORIZATION, format!("Bearer {}", crate::config::credential_placeholder(binding)))
            .build()
            .map_err(|_| BridgeFailure::Unreachable)?;
        gate.send(req).await.map_err(|e| match e {
            CredentialError::EgressDenied { .. } | CredentialError::Redirect(_) => BridgeFailure::EgressDenied,
            CredentialError::Http(e) => of(&e),
            _ => BridgeFailure::CredentialRefused,
        })
    }

    /// The answer's JSON, read **bounded** (at most one gossip frame, `MAX_FRAME_BYTES`: an answer larger than that
    /// could not be relayed anyway), then — with a credential — **masked after parsing**: every decoded string and key
    /// in which the value occurs ([`Redactor::mask_json`](super::egress_credentials::Redactor::mask_json); #905's
    /// re-review, E), so whatever escape form the server wrote it in, it reaches neither a `tools/` value (gossiped)
    /// nor a caller. No byte-level pass is kept: nothing unparsed leaves here — an answer that does not parse is the
    /// class `not_json`, and its bytes are dropped. A value the server encoded otherwise (base64, percent-encoding) is
    /// not masked.
    pub(crate) async fn json(&self, resp: reqwest::Response) -> Result<serde_json::Value, BridgeFailure> {
        let bytes = super::egress_client::read_bounded(resp, mycelium_core::framing::MAX_FRAME_BYTES)
            .await
            .ok_or(BridgeFailure::Unreadable)?;
        let mut v: serde_json::Value = serde_json::from_slice(&bytes).map_err(|_| BridgeFailure::NotJson)?;
        if let Some((gate, binding)) = &self.gated {
            gate.redactor(&[binding.to_string()]).mask_json(&mut v);
        }
        Ok(v)
    }
}

/// Why a bridge's request to its server failed — **a class, never the URL** (#905's review, B: a URL's path and query
/// may carry a secret) **and never a credential**. What a caller of a failed forward is told, what a declared bridge's
/// `/stats` says, and what `connect_mcp_server`'s error names.
#[cfg(feature = "gateway")]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum BridgeFailure {
    /// No answer: refused, reset, or an HTTP error.
    Unreachable,
    /// No answer within the request's bound.
    TimedOut,
    /// An answer larger than a gossip frame, or one whose transfer failed.
    Unreadable,
    /// An answer that is not JSON.
    NotJson,
    /// A JSON answer with no `result.tools` array (a tool list only).
    NoToolList,
    /// The egress allow-list refused the URL or a redirect hop.
    EgressDenied,
    /// The egress gate refused to attach the credential (the binding does not authorise the URL or a hop).
    CredentialRefused,
}

#[cfg(feature = "gateway")]
impl BridgeFailure {
    /// The class's name (`/stats`, a caller's `data.reason`).
    pub(crate) fn class(self) -> &'static str {
        match self {
            Self::Unreachable => "unreachable",
            Self::TimedOut => "timed_out",
            Self::Unreadable => "unreadable",
            Self::NotJson => "not_json",
            Self::NoToolList => "no_tool_list",
            Self::EgressDenied => "egress_denied",
            Self::CredentialRefused => "credential_refused",
        }
    }

    /// The error `connect_mcp_server` returns for it, naming the server by `origin` (`scheme://host:port`) only.
    pub(crate) fn to_mcp_error(self, origin: &str) -> McpError {
        match self {
            Self::EgressDenied => McpError::Transport(format!("egress denied by policy: {origin}")),
            Self::NotJson | Self::NoToolList => McpError::SerdeJson(format!("the MCP server at {origin} answered {}", self.class())),
            _ => McpError::Transport(format!("the MCP server at {origin}: {}", self.class())),
        }
    }
}

/// `scheme://host[:port]` of a bridge's URL — all of it that a log line, an error or `/stats` names (#905's review, B).
#[cfg(feature = "gateway")]
pub(crate) fn url_origin(url: &str) -> String {
    url::Url::parse(url).map(|u| u.origin().ascii_serialization()).unwrap_or_default()
}

/// Ask the server for its tools: `Ok(Some(tools))`, `Ok(None)` for a JSON answer with no `result.tools` array, `Err`
/// when there is no JSON answer.
#[cfg(feature = "gateway")]
pub(crate) async fn list_tools(
    transport: &BridgeTransport,
    url: &str,
    timeout: Option<std::time::Duration>,
) -> Result<Option<Vec<serde_json::Value>>, BridgeFailure> {
    let list_req = json!({"jsonrpc":"2.0","id":1,"method":"tools/list","params":{}});
    let resp = transport.post(url, &list_req, timeout).await?;
    let list_resp = transport.json(resp).await?;
    Ok(list_resp["result"]["tools"].as_array().cloned())
}

/// A bridge just connected ([`McpHandle::connect_bridged`](super::mcp_handle::McpHandle)): its handle, the tool list
/// the server gave (`None` when its answer carried no tool array), the names this bridge registered with each
/// registration's id, and the names it refused (a declared bridge only — #905's review, A and 4).
#[cfg(feature = "gateway")]
pub(crate) struct Bridged {
    pub(crate) handle: McpClientHandle,
    pub(crate) tools: Option<Vec<serde_json::Value>>,
    pub(crate) registered: Vec<(Arc<str>, u64)>,
    pub(crate) refused: Vec<String>,
    /// Names registered over an installed catalogue tool's (yielding) registration (SR10's review, M2).
    pub(crate) displaced: Vec<String>,
}

/// The most tools one declared bridge registers; the rest of a longer list are refused and counted (#905's review, 4).
#[cfg(feature = "gateway")]
pub(crate) const MAX_BRIDGED_TOOLS: usize = 256;
/// The longest tool name, in bytes, a declared bridge registers.
#[cfg(feature = "gateway")]
pub(crate) const MAX_BRIDGED_TOOL_NAME: usize = 128;

/// How long a bridge waits on a forwarded call (#905's review, C): the `/mcp` door's own dispatch timeout, 30 s — a
/// caller through the gateway waits no longer, so a forward still unanswered then has no one to answer. The forward is
/// then abandoned and the caller, if still waiting, told `timed_out` (-32000: the outcome at the server is unknown).
#[cfg(feature = "gateway")]
pub(crate) const BRIDGED_FORWARD_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);

/// How long the node waits on the bridged server to take its `notifications/cancelled` (identity-and-lifecycle I4, PR
/// 3b). It is sent on a task of its own, so the loop never waits on it; nothing is read from the answer.
#[cfg(feature = "gateway")]
const BRIDGED_CANCEL_NOTIFY_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);

/// The next id this bridge forwards a call under (#806's review, M1): the bridge's own, never the requester's. Two
/// requesters numbering from `1` would otherwise share an id at the server — and once the node stops waiting for a
/// cancelled call the server can hold both — so a `notifications/cancelled` naming the requester's id could cancel
/// the other requester's work. The reply is mapped back to the requester's id.
///
/// `bridge` ([`bridge_token`]) makes the id this bridge task's alone: two nodes bridging one server, or a bridge
/// restarted while the server still runs a forward it abandoned, would otherwise both count from 1 (#806's confirm
/// round, C2).
#[cfg(feature = "gateway")]
pub(crate) fn mint_forward_id(bridge: &str, forwards: &mut u64) -> serde_json::Value {
    *forwards += 1;
    json!(format!("mycelium-bridge-{bridge}-{forwards}"))
}

/// What names one bridge task in the ids it forwards under: its node and a random token drawn (through the sim seam)
/// when the task starts.
#[cfg(feature = "gateway")]
pub(crate) fn bridge_token(node: &str, token: u64) -> String {
    format!("{node}-{token:016x}")
}

/// Forward an admitted bridged call to the external MCP server and answer with its reply — **or, if `stop` resolves
/// first, the node's own stop** (identity-and-lifecycle I4, PR 3b; the maintainer's decision (C) of 2026-11-16). `stop`
/// resolves when the call's authority lapses (the caller's mandate, or the gateway cancelled the call). The node then
/// promises only its own behaviour: it stops waiting for the forward (the request's future is dropped, so a late reply
/// is never read, never answered), answers the requester `cancelled` (`data.reason` `cancelled`, `data.door`
/// `bridged_mcp`), and sends the server `notifications/cancelled` for the id it forwarded under (its own, [`mint_forward_id`]). It promises nothing about the
/// work in the server, which made no promise through the node: the call's registration is unconfirmed, so a cancel's
/// receipt says `Unbounded`. A call under a cancellable rule never gets here (`door_cannot_stop`, `bridged_mcp`).
#[cfg(feature = "gateway")]
#[allow(clippy::too_many_arguments)]
async fn forward_bridged(
    ctx: &Arc<TaskCtx>,
    transport: &BridgeTransport,
    server_url: &str,
    req: &RpcRequest,
    rpc_req: &serde_json::Value,
    forward_id: serde_json::Value,
    stop: impl std::future::Future<Output = ()>,
    withdrawn: impl std::future::Future<Output = ()>,
) -> bool {
    let call_req = json!({
        "jsonrpc": "2.0",
        "id": forward_id.clone(),
        "method": "tools/call",
        "params": {"name": rpc_req["params"]["name"], "arguments": decided_arguments(rpc_req)},
    });
    // A failure is answered as its class, never with the URL (#905's review, B). Bounded by the `/mcp` door's own
    // dispatch timeout (#905's review, C).
    let failed = |code: i64, f: BridgeFailure| json!({"jsonrpc": "2.0", "id": rpc_req["id"], "error": {
        "code": code,
        "message": format!("the bridged server's answer was not had: {}", f.class()),
        "data": {"reason": f.class(), "door": "bridged_mcp"},
    }});
    let forward = async {
        match transport.post(server_url, &call_req, Some(BRIDGED_FORWARD_TIMEOUT)).await {
            Ok(resp) => match transport.json(resp).await {
                Ok(v) => v,
                Err(f) => failed(-32603, f),
            },
            Err(f) => failed(-32000, f),
        }
    };
    let response: serde_json::Value = tokio::select! { biased;
        response = forward => response,
        // The bridge withdrawn (its handle dropped: the server stopped answering the supervisor) or the node shutting
        // down while the forward is parked (#905's review, C): the node stops waiting, answers the caller, and the loop
        // ends so the tools are withdrawn. The call was sent, so its outcome at the server is unknown (-32000).
        _ = withdrawn => {
            let answer = json!({"jsonrpc": "2.0", "id": rpc_req["id"], "error": {
                "code": -32000,
                "message": "the bridge to this tool's server was withdrawn while the call ran; this node stopped waiting, and the call's outcome at the server is unknown",
                "data": {"reason": "bridge_withdrawn", "door": "bridged_mcp"},
            }});
            rpc_respond_ctx(ctx, req, Bytes::from(answer.to_string().into_bytes()));
            return true;
        }
        _ = stop => {
            let answer = json!({"jsonrpc": "2.0", "id": rpc_req["id"], "error": {
                "code": -32603,
                "message": "cancelled: the call's authority lapsed while it ran; this node stopped waiting for the bridged server and discards its reply",
                "data": {"reason": "cancelled", "door": "bridged_mcp"},
            }});
            rpc_respond_ctx(ctx, req, Bytes::from(answer.to_string().into_bytes()));
            #[cfg(feature = "tls")]
            super::provider_enforcement::count_door_stop(ctx, "bridged_mcp");
            // The id this node forwarded under — its own, so the notice names only the call it stopped waiting for.
            let notice = json!({"jsonrpc": "2.0", "method": "notifications/cancelled", "params": {
                "requestId": forward_id,
                "reason": "the call's authority lapsed",
            }});
            let (transport, url) = (transport.clone(), server_url.to_string());
            ctx.spawn_task(async move {
                let _ = transport.post(&url, &notice, Some(BRIDGED_CANCEL_NOTIFY_TIMEOUT)).await;
            });
            return false;
        }
    };
    // The server answered under the bridge's id: the requester is answered under its own.
    let mut response = as_tool_answer(response, &rpc_req["id"]);
    if let Some(o) = response.as_object_mut() {
        o.insert("id".into(), rpc_req["id"].clone());
    }
    rpc_respond_ctx(ctx, req, Bytes::from(response.to_string().into_bytes()));
    false
}

/// What the bridge task's loop does next. One value on the loop's stack per message, consumed at once — boxing the
/// large variant would allocate per call for nothing.
#[cfg(feature = "gateway")]
#[allow(clippy::large_enum_variant)]
enum Next {
    Stop,
    Received(Signal),
    #[cfg(feature = "tls")]
    Checked(RpcRequest, serde_json::Value, Result<super::provider_enforcement::Admission, super::provider_enforcement::ProviderRefusal>),
}

/// When a forward in flight is **abandoned** (#905's re-review, D, the maintainer's decision): the bridge withdrawn —
/// its handle dropped, which a declared bridge does on a failed probe — or the node shutting down, or the bridge
/// retired by a re-bridge whose list no longer carries the forward's `tool`. A retirement that keeps the tool sets
/// `retiring` and lets the forward finish (only shutdown then abandons it); the loop ends after it.
#[cfg(feature = "gateway")]
async fn bridge_ends(
    cancel_rx: &mut oneshot::Receiver<Ending>,
    shutdown_rx: &mut watch::Receiver<bool>,
    tool: &str,
    retiring: &mut bool,
) {
    if !*retiring {
        tokio::select! {
            r = &mut *cancel_rx => match r {
                Ok(Ending::Retire { kept }) if kept.iter().any(|k| k.as_ref() == tool) => *retiring = true,
                _ => return,
            },
            _ = await_shutdown(shutdown_rx) => return,
        }
    }
    await_shutdown(shutdown_rx).await
}

/// **Only the node authors a refusal** (#745's confirm round): a bridged server's reply is its own bytes, so one shaped
/// like the node's caller-context refusal — `-32022`, or an `error` string beginning `caller context refused` — or
/// like the provider's `call_mandate_not_established` (I4; no gateway honours it yet, and none may until every
/// bridging provider rewrites it — #781's confirm round, N1) is
/// rewritten into an ordinary tool error (`-32000`, the server's text kept in the message, no `data`). Otherwise a tool
/// that ran its effect and answered `-32022`/`stale` would have the gateway give its grant back, and the effect run
/// twice.
#[cfg(feature = "gateway")]
pub(crate) fn as_tool_answer(response: serde_json::Value, id: &serde_json::Value) -> serde_json::Value {
    let node_shaped = response["error"]["code"] == -32022
        || response["error"].as_str().is_some_and(|e| e.starts_with("caller context refused"))
        // The provider's own refusal before any handler (identity-and-lifecycle I4): kept the node's alone to author.
        || response["error"]["data"]["detail"] == "call_mandate_not_established";
    if !node_shaped {
        return response;
    }
    let said = response["error"]["message"].as_str().or(response["error"].as_str()).unwrap_or("").to_string();
    json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32000, "message": format!("the bridged server answered an error: {said}")}})
}

pub(super) async fn await_shutdown(rx: &mut watch::Receiver<bool>) {
    while !*rx.borrow() {
        if rx.changed().await.is_err() {
            return;
        }
    }
}

// ── MCP client role ───────────────────────────────────────────────────────────

/// Handle returned by [`McpHandle::connect_mcp_server`](crate::McpHandle::connect_mcp_server).
///
/// Dropping this handle tombstones all KV entries registered on behalf of the
/// remote server and stops the proxy task. While live, the remote server's
/// tools are visible in `scan_prefix("tools/")` and callable from anywhere in
/// the Mycelium cluster.
#[cfg(feature = "gateway")]
#[must_use = "dropping McpClientHandle immediately retracts all bridged tools"]
pub struct McpClientHandle {
    pub(super) ending: oneshot::Sender<Ending>,
}

/// How a bridge's task is told to end other than by its handle's drop (#905's re-review, D).
#[cfg(feature = "gateway")]
pub(crate) enum Ending {
    /// Superseded by a re-bridge of the same server (its list changed): serve no new call, but let the forward in
    /// flight finish — within `BRIDGED_FORWARD_TIMEOUT` — unless its tool is not among `kept`, the names the new
    /// registration carries (a removed tool's call is abandoned).
    Retire { kept: Vec<Arc<str>> },
}

#[cfg(feature = "gateway")]
impl McpClientHandle {
    /// End the bridge as superseded ([`Ending::Retire`]), not withdrawn: dropping the handle abandons a forward in
    /// flight; this lets it finish when its tool is in `kept`.
    pub(crate) fn retire(self, kept: Vec<Arc<str>>) {
        let _ = self.ending.send(Ending::Retire { kept });
    }
}

#[cfg(feature = "gateway")]
#[allow(clippy::too_many_arguments)]
pub(super) async fn run_mcp_client_task(
    ctx:             Arc<TaskCtx>,
    mut cancel_rx:   oneshot::Receiver<Ending>,
    mut shutdown_rx: watch::Receiver<bool>,
    held:            Vec<mycelium_core::kv_persist::HeldKey>,
    tool_names:      Vec<Arc<str>>,
    mut rx:          mpsc::Receiver<Signal>,
    server_url:      String,
    transport:       BridgeTransport,
) {
    // As at the native tool loop: a provider check settling a seat claim runs beside this loop, bounded, and is
    // answered when the loop ends (#642's review, round 3, finding 1); forwarding stays one call at a time.
    #[cfg(all(feature = "gateway", feature = "tls"))]
    let mut pending: super::provider_enforcement::DeferredChecks<(RpcRequest, serde_json::Value)> =
        super::provider_enforcement::DeferredChecks::new(&ctx);
    // The ids this bridge forwards under (#806's review, M1): its own, one per forward — and its own across nodes and
    // restarts too (the confirm round, C2): this node's id and a token drawn once for this bridge task.
    let bridge = bridge_token(&ctx.node_id.to_string(), mycelium_core::sim_seam::rng_u64_from("nonce", 0));
    let mut forwards: u64 = 0;
    // Set when a re-bridge retires this task during a forward whose tool it keeps: the forward finishes, then the loop ends.
    let mut retiring = false;
    let tool_of = |rpc_req: &serde_json::Value| rpc_req["params"]["name"].as_str().unwrap_or_default().to_string();
    loop {
        // What arrives decides; it is handled after the select, so the receivers are free to lend to a forward that
        // must stop when the bridge is withdrawn (#905's review, C).
        #[cfg(all(feature = "gateway", feature = "tls"))]
        let next = {
            let full = pending.is_full();
            tokio::select! { biased;
                _ = &mut cancel_rx => Next::Stop,
                _ = await_shutdown(&mut shutdown_rx) => Next::Stop,
                Some(((req, rpc_req), checked)) = pending.next(), if !pending.is_empty() => Next::Checked(req, rpc_req, checked),
                result = rx.recv(), if !full => result.map_or(Next::Stop, Next::Received),
            }
        };
        #[cfg(not(all(feature = "gateway", feature = "tls")))]
        let next = tokio::select! { biased;
            _ = &mut cancel_rx => Next::Stop,
            _ = await_shutdown(&mut shutdown_rx) => Next::Stop,
            result = rx.recv() => result.map_or(Next::Stop, Next::Received),
        };
        let req = match next {
            Next::Stop => break,
            Next::Received(req) => req,
            #[cfg(feature = "tls")]
            Next::Checked(req, rpc_req, checked) => {
                match checked {
                    Ok(admission) => {
                        if forward_bridged(&ctx, &transport, &server_url, &req, &rpc_req, mint_forward_id(&bridge, &mut forwards),
                            admission.stop_asked(), bridge_ends(&mut cancel_rx, &mut shutdown_rx, &tool_of(&rpc_req), &mut retiring)).await || retiring {
                            break;
                        }
                    }
                    Err(refusal) => refuse_bridged(&ctx, &req, &rpc_req, &refusal),
                }
                continue;
            }
        };

        let req = RpcRequest::from(req);
        let rpc_req: serde_json::Value = match serde_json::from_slice(&req.payload()) {
            Ok(v)  => v,
            Err(_) => continue,
        };

        let req_name = rpc_req["params"]["name"].as_str().unwrap_or("");
        // A bridged name is served here only while this bridge's registration of it is the newest (ER10).
        if !tool_names.iter().zip(&held).any(|(n, h)| n.as_ref() == req_name && h.holds()) {
            continue;
        }

        // Post-360 row E: the caller context is checked here as at the native tool loop — once, at
        // this receive boundary, against the replay window. Before, a bridged call verified it only
        // inside provider enforcement (off by default), so a forged or replayed context was forwarded.
        match gateway_caller::verify_received(&ctx, &req) {
            Ok(_) => {}
            Err(e) if e.unanswered() => {
                warn!(tool = req_name, sender = %req.sender(), "mcp.invoke (bridged): dropped unanswered: {e}");
                continue;
            }
            Err(e) => {
                warn!(tool = req_name, sender = %req.sender(), "mcp.invoke (bridged): caller context refused: {e}");
                let response = json!({
                    "jsonrpc": "2.0",
                    "id": rpc_req["id"],
                    // The reason travels too (#745's review): a client tells `client_key_unknown` (retry) from
                    // `client_key_superseded` (final), and the gateway gives back a grant's use refused before running.
                    "error": {"code": -32022, "message": format!("caller context refused: {e}"), "data": {"reason": e.code()}},
                });
                rpc_respond_ctx(&ctx, &req, Bytes::from(response.to_string().into_bytes()));
                continue;
            }
        }

        // Closure plan C3: the bridged external server is protected at this node's boundary.
        #[cfg(all(feature = "gateway", feature = "tls"))]
        match super::provider_enforcement::check(&ctx, &req, true, super::provider_enforcement::Door::BridgedMcp).await {
            super::provider_enforcement::Checked::Done(Ok(admission)) => {
                if forward_bridged(&ctx, &transport, &server_url, &req, &rpc_req, mint_forward_id(&bridge, &mut forwards),
                    admission.stop_asked(), bridge_ends(&mut cancel_rx, &mut shutdown_rx, &tool_of(&rpc_req), &mut retiring)).await || retiring {
                    break;
                }
            }
            super::provider_enforcement::Checked::Done(Err(refusal)) => refuse_bridged(&ctx, &req, &rpc_req, &refusal),
            super::provider_enforcement::Checked::Waiting(waiting) => pending.spawn(waiting, (req, rpc_req)),
        }
        #[cfg(not(all(feature = "gateway", feature = "tls")))]
        if forward_bridged(&ctx, &transport, &server_url, &req, &rpc_req, mint_forward_id(&bridge, &mut forwards),
            std::future::pending::<()>(), bridge_ends(&mut cancel_rx, &mut shutdown_rx, &tool_of(&rpc_req), &mut retiring)).await || retiring {
            break;
        }
    }

    // Calls still settling a claim when the loop ends are answered, never left to time out.
    #[cfg(all(feature = "gateway", feature = "tls"))]
    for (req, rpc_req) in pending.abandon() {
        refuse_bridged(&ctx, &req, &rpc_req, &super::provider_enforcement::withdrawn());
    }

    // Withdraw every bridged tool's registration (ER10): each writes only what it leaves.
    for h in held {
        h.withdraw().await;
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::{GossipAgent, GossipConfig, NodeId};
    use crate::signal::signal_kind;
    use std::{sync::Arc, time::Duration};

    fn alloc_port() -> u16 { crate::test_util::alloc_port() }

    fn agent_pair() -> (Arc<GossipAgent>, Arc<GossipAgent>) {
        let port_a = alloc_port();
        let port_b = alloc_port();
        let id_a = NodeId::new("127.0.0.1", port_a).unwrap();
        let id_b = NodeId::new("127.0.0.1", port_b).unwrap();
        let mut cfg_a = GossipConfig::default();
        cfg_a.bind_port = port_a;
        cfg_a.bootstrap_peers = vec![NodeId::new("127.0.0.1", port_b).unwrap()];
        let mut cfg_b = GossipConfig::default();
        cfg_b.bind_port = port_b;
        cfg_b.bootstrap_peers = vec![NodeId::new("127.0.0.1", port_a).unwrap()];
        (
            Arc::new(GossipAgent::new(id_a, cfg_a)),
            Arc::new(GossipAgent::new(id_b, cfg_b)),
        )
    }

    #[tokio::test]
    async fn test_register_and_call_tool_via_signal() {
        let (agent_a, agent_b) = agent_pair();
        agent_a.start().await.unwrap();
        agent_b.start().await.unwrap();
        tokio::time::sleep(Duration::from_millis(50)).await;

        let _handle = agent_b.mcp().register_mcp_tool(
            "add",
            serde_json::json!({
                "type": "object",
                "properties": {
                    "a": {"type": "number"},
                    "b": {"type": "number"},
                },
                "required": ["a", "b"],
            }),
            |args| async move {
                let a = args["a"].as_f64().unwrap_or(0.0);
                let b = args["b"].as_f64().unwrap_or(0.0);
                Ok(serde_json::json!(a + b))
            },
        );

        let node_b = agent_b.node_id().clone();
        let rpc_req = serde_json::json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": {"name": "add", "arguments": {"a": 3.0, "b": 4.0}},
        });

        let reply = agent_a
            .service().rpc_call(
                node_b,
                signal_kind::MCP_INVOKE,
                Bytes::from(rpc_req.to_string().into_bytes()),
                Duration::from_secs(2),
            )
            .await
            .expect("rpc_call failed");

        let resp: serde_json::Value = serde_json::from_slice(&reply).expect("invalid JSON reply");
        assert_eq!(resp["result"]["content"][0]["type"], "text");
        let text = resp["result"]["content"][0]["text"].as_str().unwrap();
        // json!(3.0 + 4.0) = json!(7.0) → "7.0"
        assert!(text.contains('7'), "expected sum '7' in text '{text}'");

        agent_a.shutdown().await;
        agent_b.shutdown().await;
    }

    #[tokio::test]
    async fn test_tool_handle_drop_tombstones_kv() {
        let port = alloc_port();
        let id   = NodeId::new("127.0.0.1", port).unwrap();
        let mut cfg = GossipConfig::default();
        cfg.bind_port = port;
        let agent = Arc::new(GossipAgent::new(id.clone(), cfg));
        agent.start().await.unwrap();

        let kv_key = format!("tools/ping/{id}");
        let handle = agent.mcp().register_mcp_tool(
            "ping",
            serde_json::json!({"type": "object", "properties": {}}),
            |_| async move { Ok(serde_json::json!("pong")) },
        );

        assert!(
            agent.kv().get(&kv_key).is_some(),
            "tools/ping KV entry not found after registration"
        );

        drop(handle);
        // Allow the handler task to run and tombstone the entry.
        tokio::time::sleep(Duration::from_millis(50)).await;

        assert!(
            agent.kv().get(&kv_key).is_none(),
            "tools/ping KV entry not tombstoned after handle drop"
        );

        agent.shutdown().await;
    }

    #[tokio::test]
    async fn test_multiple_tools_same_node_demux() {
        let (agent_a, agent_b) = agent_pair();
        agent_a.start().await.unwrap();
        agent_b.start().await.unwrap();
        tokio::time::sleep(Duration::from_millis(50)).await;

        let schema = serde_json::json!({
            "type": "object",
            "properties": {"n": {"type": "number"}},
            "required": ["n"],
        });

        let _handle_double = agent_b.mcp().register_mcp_tool(
            "double",
            schema.clone(),
            |args| async move {
                let n = args["n"].as_f64().unwrap_or(0.0);
                Ok(serde_json::json!(n * 2.0))
            },
        );
        let _handle_negate = agent_b.mcp().register_mcp_tool(
            "negate",
            schema,
            |args| async move {
                let n = args["n"].as_f64().unwrap_or(0.0);
                Ok(serde_json::json!(-n))
            },
        );

        let node_b = agent_b.node_id().clone();

        // Call "double" with n=5 → expect 10.
        let req_double = serde_json::json!({
            "jsonrpc": "2.0", "id": 1, "method": "tools/call",
            "params": {"name": "double", "arguments": {"n": 5.0}},
        });
        let reply_double = agent_a
            .service().rpc_call(node_b.clone(), signal_kind::MCP_INVOKE,
                      Bytes::from(req_double.to_string().into_bytes()), Duration::from_secs(2))
            .await
            .expect("double call failed");
        let resp_double: serde_json::Value = serde_json::from_slice(&reply_double).unwrap();
        let text_double = resp_double["result"]["content"][0]["text"].as_str().unwrap();
        assert!(text_double.contains("10"), "expected 10, got '{text_double}'");

        // Call "negate" with n=3 → expect -3.
        let req_negate = serde_json::json!({
            "jsonrpc": "2.0", "id": 2, "method": "tools/call",
            "params": {"name": "negate", "arguments": {"n": 3.0}},
        });
        let reply_negate = agent_a
            .service().rpc_call(node_b, signal_kind::MCP_INVOKE,
                      Bytes::from(req_negate.to_string().into_bytes()), Duration::from_secs(2))
            .await
            .expect("negate call failed");
        let resp_negate: serde_json::Value = serde_json::from_slice(&reply_negate).unwrap();
        let text_negate = resp_negate["result"]["content"][0]["text"].as_str().unwrap();
        assert!(text_negate.contains("-3"), "expected -3, got '{text_negate}'");

        agent_a.shutdown().await;
        agent_b.shutdown().await;
    }

    // ── MCP client tests (Phase 3 — gateway feature required) ────────────────

    #[cfg(feature = "gateway")]
    /// Minimal in-process mock MCP server using axum.
    pub(crate) async fn spawn_mock_mcp_server(tools: Vec<serde_json::Value>) -> (u16, tokio::task::JoinHandle<()>) {
        use axum::{Router, extract::Json as AJson, routing::post};
        let tools = std::sync::Arc::new(tools);
        let app = Router::new().route("/", post({
            let tools = Arc::clone(&tools);
            move |AJson(req): AJson<serde_json::Value>| {
                let tools = Arc::clone(&tools);
                async move {
                    let method = req["method"].as_str().unwrap_or("");
                    let id     = req["id"].clone();
                    let resp = match method {
                        "initialize" => serde_json::json!({
                            "jsonrpc": "2.0", "id": id,
                            "result": {
                                "protocolVersion": "2024-11-05",
                                "capabilities": {"tools": {}},
                                "serverInfo": {"name": "mock", "version": "0"},
                            },
                        }),
                        "tools/list" => serde_json::json!({
                            "jsonrpc": "2.0", "id": id,
                            "result": {"tools": *tools},
                        }),
                        "tools/call" => {
                            let name = req["params"]["name"].as_str().unwrap_or("unknown");
                            serde_json::json!({
                                "jsonrpc": "2.0", "id": id,
                                "result": {"content": [{"type": "text",
                                           "text": format!("echo:{name}")}]},
                            })
                        }
                        _ => serde_json::json!({
                            "jsonrpc": "2.0", "id": id,
                            "error": {"code": -32601, "message": "method not found"},
                        }),
                    };
                    AJson(resp)
                }
            }
        }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let handle = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        (port, handle)
    }

    #[cfg(feature = "gateway")]
    #[tokio::test]
    async fn test_mcp_client_discovers_tools() {
        let mock_tools = vec![
            serde_json::json!({
                "name": "remote-echo",
                "inputSchema": {"type": "object", "properties": {"msg": {"type": "string"}}},
            }),
        ];
        let (mock_port, _mock_server) = spawn_mock_mcp_server(mock_tools).await;

        let port = alloc_port();
        let id   = NodeId::new("127.0.0.1", port).unwrap();
        let mut cfg = GossipConfig::default();
        cfg.bind_port = port;
        let agent = Arc::new(GossipAgent::new(id.clone(), cfg));
        agent.start().await.unwrap();

        let server_url = format!("http://127.0.0.1:{mock_port}/");
        let _handle = agent
            .mcp().connect_mcp_server(server_url)
            .await
            .expect("connect_mcp_server failed");

        // The bridged tool should now appear in scan_prefix("tools/").
        let keys = agent.kv().scan_prefix("tools/");
        let found = keys.iter().any(|(k, _)| k.contains("remote-echo"));
        assert!(found, "remote-echo not in tools/ after connect: {:?}", keys);

        agent.shutdown().await;
    }

    /// **A bridged server's tool keeps the description the server gave it** (ER23 follow-up): `connect_mcp_server`
    /// registered the tool's `inputSchema` alone, so `tools/list` showed no description for it. The description is now
    /// the schema's top-level `description`, where the gateway reads it (the shape ER23 gave hosted tools). Seen failing
    /// first: the `tools/` value carried no `description`.
    #[cfg(feature = "gateway")]
    #[tokio::test]
    async fn a_bridged_servers_tool_keeps_its_description() {
        let mock_tools = vec![serde_json::json!({
            "name": "remote-search",
            "description": "Search the operator's documents",
            "inputSchema": {"type": "object", "properties": {"q": {"type": "string"}}},
        })];
        let (mock_port, _mock_server) = spawn_mock_mcp_server(mock_tools).await;
        let port = alloc_port();
        let id = NodeId::new("127.0.0.1", port).unwrap();
        let mut cfg = GossipConfig::default();
        cfg.bind_port = port;
        let agent = Arc::new(GossipAgent::new(id.clone(), cfg));
        agent.start().await.unwrap();
        let _handle = agent.mcp().connect_mcp_server(format!("http://127.0.0.1:{mock_port}/")).await.expect("connect");
        let value = agent.kv().get(&format!("tools/remote-search/{id}")).expect("the bridged tool is registered");
        let schema: serde_json::Value = serde_json::from_slice(&value).unwrap();
        agent.shutdown().await;
        assert_eq!(schema["description"], "Search the operator's documents", "{schema}");
        assert_eq!(schema["properties"]["q"]["type"], "string", "the arguments' schema, flat: {schema}");
    }

    /// WS3 egress gate: a non-empty `allow_hosts` that does not list the target
    /// host denies `connect_mcp_server` *before* any outbound request.
    #[cfg(feature = "gateway")]
    #[tokio::test]
    async fn test_mcp_egress_policy_denies_disallowed_host() {
        let port = alloc_port();
        let id   = NodeId::new("127.0.0.1", port).unwrap();
        let mut cfg = GossipConfig::default();
        cfg.bind_port = port;
        cfg.egress = { let mut egress = crate::EgressPolicy::default(); egress.allow_hosts = vec!["allowed.example".into()]; egress };
        let agent = Arc::new(GossipAgent::new(id, cfg));
        agent.start().await.unwrap();

        // 127.0.0.1 is not on the allowlist → denied (no server need exist).
        // `.err()` avoids requiring Debug on the Ok type (McpClientHandle).
        let err = agent
            .mcp().connect_mcp_server("http://127.0.0.1:9/")
            .await
            .err()
            .expect("egress policy must deny a disallowed host");
        match err {
            super::McpError::Transport(msg) => assert!(
                msg.contains("egress denied"),
                "expected egress-denied transport error, got: {msg}"
            ),
            _ => panic!("expected Transport(egress denied)"),
        }

        // A listed host passes the gate (the connect then fails on transport,
        // proving the gate did not block it — a different error).
        let err2 = agent
            .mcp().connect_mcp_server("http://allowed.example:9/")
            .await
            .err()
            .expect("unreachable host should fail at transport, not the gate");
        if let super::McpError::Transport(msg) = err2 {
            assert!(!msg.contains("egress denied"), "allowed host must pass the gate");
        }

        agent.shutdown().await;
    }

    /// **Realignment repairs R3 (the review's F03).** The egress gate checked the first URL only,
    /// and the client followed reqwest's default ten redirects, so an allowed MCP endpoint could
    /// send the node's `initialize` and `tools/list` to a denied host. Now every hop is re-checked.
    ///
    /// The plant first: with both hosts allowed, the redirect is followed and the destination's own
    /// accept counter moves, so the refusal below is the gate and not an unreachable listener. Then
    /// with only `localhost` allowed, each redirect status and a two-hop chain must reach the denied
    /// listener **zero** times, and the connect must fail.
    #[cfg(feature = "gateway")]
    #[tokio::test]
    async fn an_mcp_redirect_to_a_denied_host_reaches_no_connection() {
        use crate::test_util::{spawn_counting_listener, spawn_redirector};
        use std::sync::atomic::Ordering;
        const MCP_OK: &str = r#"{"jsonrpc":"2.0","id":0,"result":{"tools":[]}}"#;

        async fn agent_allowing(hosts: &[&str]) -> Arc<GossipAgent> {
            let port = alloc_port();
            let mut cfg = GossipConfig::default();
            cfg.bind_port = port;
            cfg.egress = { let mut egress = crate::EgressPolicy::default(); egress.allow_hosts = hosts.iter().map(|h| h.to_string()).collect(); egress };
            let a = Arc::new(GossipAgent::new(NodeId::new("127.0.0.1", port).unwrap(), cfg));
            a.start().await.unwrap();
            a
        }

        // The plant: both hosts allowed, the redirect is followed and reaches the listener.
        let (target, reached) = spawn_counting_listener(MCP_OK).await;
        let hop = spawn_redirector(307, format!("http://127.0.0.1:{target}/")).await;
        let open = agent_allowing(&["localhost", "127.0.0.1"]).await;
        let ok = open.mcp().connect_mcp_server(format!("http://localhost:{hop}/")).await;
        assert!(ok.is_ok(), "an allowed redirect is still followed");
        assert!(reached.load(Ordering::SeqCst) > 0, "the plant reached the destination");
        open.shutdown().await;

        let closed = agent_allowing(&["localhost"]).await;
        for status in [301u16, 302, 303, 307, 308] {
            let (denied, hits) = spawn_counting_listener(MCP_OK).await;
            let hop = spawn_redirector(status, format!("http://127.0.0.1:{denied}/")).await;
            let r = closed.mcp().connect_mcp_server(format!("http://localhost:{hop}/")).await;
            assert!(r.is_err(), "a {status} to a denied host must fail the connect");
            assert_eq!(hits.load(Ordering::SeqCst), 0, "a {status} must reach the denied host zero times");
        }
        // Two hops: allowed → allowed → denied.
        let (denied, hits) = spawn_counting_listener(MCP_OK).await;
        let second = spawn_redirector(302, format!("http://127.0.0.1:{denied}/")).await;
        let first = spawn_redirector(307, format!("http://localhost:{second}/")).await;
        let r = closed.mcp().connect_mcp_server(format!("http://localhost:{first}/")).await;
        assert!(r.is_err(), "a chain ending at a denied host must fail");
        assert_eq!(hits.load(Ordering::SeqCst), 0, "the chain's last hop is refused before it connects");
        closed.shutdown().await;
    }

    /// **Realignment repairs R4, end to end.** The gate parsed `http://127.0.0.1:{port}\@localhost/`
    /// as host `localhost` (it took what follows the last `@`), while reqwest — which treats a backslash
    /// as `/` — dialled `127.0.0.1`. With only `localhost` allowed, the denied listener must see zero
    /// connections. The plant: the same listener reached by an allowed name does count.
    #[cfg(feature = "gateway")]
    #[tokio::test]
    async fn a_backslash_in_the_authority_does_not_smuggle_a_denied_host_past_the_gate() {
        use crate::test_util::spawn_counting_listener;
        use std::sync::atomic::Ordering;
        const MCP_OK: &str = r#"{"jsonrpc":"2.0","id":0,"result":{"tools":[]}}"#;
        let (denied, hits) = spawn_counting_listener(MCP_OK).await;

        let port = alloc_port();
        let mut cfg = GossipConfig::default();
        cfg.bind_port = port;
        cfg.egress = { let mut egress = crate::EgressPolicy::default(); egress.allow_hosts = vec!["localhost".into()]; egress };
        let a = Arc::new(GossipAgent::new(NodeId::new("127.0.0.1", port).unwrap(), cfg));
        a.start().await.unwrap();

        assert!(a.mcp().connect_mcp_server(format!("http://localhost:{denied}/")).await.is_ok(), "the plant: an allowed name reaches the listener");
        let planted = hits.load(Ordering::SeqCst);
        assert!(planted > 0);

        let smuggled = format!("http://127.0.0.1:{denied}\\@localhost/");
        let r = a.mcp().connect_mcp_server(smuggled.clone()).await;
        assert!(r.is_err(), "{smuggled} is gated as the host it dials");
        assert_eq!(hits.load(Ordering::SeqCst), planted, "the denied host saw no new connection");
        a.shutdown().await;
    }

    #[cfg(feature = "gateway")]
    #[tokio::test]
    async fn test_mcp_client_proxies_call() {
        let mock_tools = vec![
            serde_json::json!({
                "name": "proxy-target",
                "inputSchema": {"type": "object", "properties": {}},
            }),
        ];
        let (mock_port, _mock_server) = spawn_mock_mcp_server(mock_tools).await;

        // Agent with HTTP enabled so we can drive the call via POST /mcp.
        let gossip_port = alloc_port();
        let http_port   = alloc_port();
        let id = NodeId::new("127.0.0.1", gossip_port).unwrap();
        let mut cfg = GossipConfig::default();
        cfg.bind_port = gossip_port;
        cfg.http_port = Some(http_port);
        let agent = Arc::new(GossipAgent::new(id, cfg));
        agent.start().await.unwrap();
        tokio::time::sleep(Duration::from_millis(50)).await;

        let server_url = format!("http://127.0.0.1:{mock_port}/");
        let _handle = agent
            .mcp().connect_mcp_server(&server_url)
            .await
            .expect("connect_mcp_server failed");

        // Call the bridged tool via the HTTP /mcp endpoint.
        let resp = reqwest::Client::new()
            .post(format!("http://127.0.0.1:{http_port}/mcp"))
            .json(&serde_json::json!({
                "jsonrpc": "2.0", "id": 99, "method": "tools/call",
                "params": {"name": "proxy-target", "arguments": {}},
            }))
            .send()
            .await
            .expect("tools/call to proxied tool failed");

        assert_eq!(resp.status(), 200);
        let body: serde_json::Value = resp.json().await.unwrap();
        assert!(body.get("error").is_none(), "unexpected error: {body}");
        let text = body["result"]["content"][0]["text"].as_str().unwrap();
        assert!(text.contains("proxy-target"), "expected echo, got '{text}'");

        agent.shutdown().await;
    }

    /// **The MCP bridge checks the caller context at its receive boundary** (post-360 row E). A bridged
    /// call verified it only inside provider enforcement (off by default), so a context that failed
    /// verification was forwarded to the external server, and a replay of a good one was forwarded
    /// again. Now a replay is dropped unanswered and a failed context refused `-32022`; the external
    /// server sees one call. Seen failing first: the replay was forwarded and answered.
    #[cfg(all(feature = "gateway", feature = "tls"))]
    #[tokio::test]
    async fn the_mcp_bridge_refuses_a_replayed_or_failed_context() {
        use axum::{Router, extract::Json as AJson, routing::post};
        let calls = Arc::new(std::sync::atomic::AtomicU32::new(0));
        let seen = Arc::clone(&calls);
        let app = Router::new().route("/", post(move |AJson(req): AJson<serde_json::Value>| {
            let seen = Arc::clone(&seen);
            async move {
                let id = req["id"].clone();
                AJson(match req["method"].as_str().unwrap_or("") {
                    "tools/list" => serde_json::json!({"jsonrpc": "2.0", "id": id,
                        "result": {"tools": [{"name": "remote", "inputSchema": {"type": "object"}}]}}),
                    "tools/call" => {
                        seen.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                        serde_json::json!({"jsonrpc": "2.0", "id": id, "result": {"content": []}})
                    }
                    _ => serde_json::json!({"jsonrpc": "2.0", "id": id, "result": {}}),
                })
            }
        }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mock_port = listener.local_addr().unwrap().port();
        let _server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap(); });

        let port = alloc_port();
        let mut cfg = GossipConfig::default();
        cfg.bind_port = port;
        let dir = std::env::temp_dir().join(format!("mcp-bridge-replay-{port}"));
        let _ = std::fs::remove_dir_all(&dir);
        cfg.tls = Some({
            let mut tls = crate::TlsConfig::default();
            tls.auto_cert_dir = dir.clone();
            tls
        });
        let agent = Arc::new(GossipAgent::new(NodeId::new("127.0.0.1", port).unwrap(), cfg));
        agent.start().await.unwrap();
        let _bridge = agent.mcp().connect_mcp_server(format!("http://127.0.0.1:{mock_port}/")).await.unwrap();

        let body = serde_json::json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": "remote", "arguments": {}}});
        let framed = super::gateway_caller::frame_with_context(&agent.task_ctx, agent.node_id(), crate::signal::signal_kind::MCP_INVOKE, "oidc:idp/alice", &["mcp:invoke".into()],
            Bytes::from(body.to_string())).unwrap();
        let call = |payload: Bytes| super::super::rpc::rpc_call_framed(&agent.task_ctx, agent.node_id().clone(),
            Arc::from(signal_kind::MCP_INVOKE), payload, Duration::from_millis(800));
        let first = call(framed.clone()).await;
        let replay = call(framed.clone()).await;
        // The same envelope over different bytes: its digest no longer matches (a failed context).
        let mut tampered = framed.to_vec();
        tampered.push(b' ');
        let failed = call(Bytes::from(tampered)).await;
        let count = calls.load(std::sync::atomic::Ordering::SeqCst);
        agent.shutdown().await;
        let _ = std::fs::remove_dir_all(&dir);
        assert!(first.is_ok(), "the first bridged call is answered: {first:?}");
        assert_eq!(replay, Err(super::super::rpc::RpcError::Timeout), "the replay is not answered");
        let failed: serde_json::Value = serde_json::from_slice(&failed.expect("a failed context is answered")).unwrap();
        assert_eq!(failed["error"]["code"], -32022, "{failed}");
        assert_eq!(count, 1, "FORWARDED: the external server saw a replayed or unverified call");
    }

    /// ER11 with ER10-F1: what a tool's registrations leave at `tools/{name}/{node}` — the successor's schema when
    /// the newest registration drops, the tombstone when the last does — reaches the WAL, as the first write always
    /// did. Before the fix only `register_written` was appended, so a node that exited without `shutdown()` replayed
    /// the newest schema of a registration already dropped, and a tool dropped altogether came back live.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_tools_withdrawals_reach_the_wal() {
        use crate::config::{PersistenceConfig, SyncMode};
        let port = alloc_port();
        let id = NodeId::new("127.0.0.1", port).unwrap();
        let base = std::env::temp_dir().join(format!("mycelium-er11-tools-wal-{port}"));
        let _ = std::fs::remove_dir_all(&base);
        let dir = base.join(id.to_string()).join("kv");
        let mut cfg = GossipConfig::default();
        cfg.bind_port = port;
        cfg.persistence = Some({
            let mut persistence = PersistenceConfig::new(base.clone());
            persistence.sync_mode = SyncMode::Flush;
            persistence.snapshot_wal_threshold = 1_000;
            persistence.snapshot_interval_secs = 3_600;
            persistence
        });
        let key = format!("tools/er11/{id}");
        let a = Arc::new(GossipAgent::new(id.clone(), cfg.clone()));
        a.start().await.unwrap();
        let first = a.mcp().register_mcp_tool("er11", serde_json::json!({"v": 1}), |_| async { Ok(serde_json::json!(null)) });
        let second = a.mcp().register_mcp_tool("er11", serde_json::json!({"v": 2}), |_| async { Ok(serde_json::json!(null)) });
        let wait_for = |want: Option<&'static str>| {
            let a = Arc::clone(&a);
            let key = key.clone();
            async move {
                for _ in 0..300 {
                    if a.kv().get(&key).map(|v| String::from_utf8_lossy(&v).into_owned()).as_deref() == want { return; }
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
                panic!("{key} never became {want:?}");
            }
        };
        let crash_copy = |name: &str| {
            let crash = base.join(name);
            std::fs::create_dir_all(&crash).unwrap();
            for f in ["snapshot.bin", "wal.bin"] {
                if dir.join(f).exists() { std::fs::copy(dir.join(f), crash.join(f)).unwrap(); }
            }
            crash
        };
        let fence = |n: &'static str| {
            let a = Arc::clone(&a);
            async move {
                let r = a.kv().set_with_receipt(&crate::OperationId::new(n), n, "on-disk").await.unwrap();
                assert_eq!(r.local_durability, crate::LocalDurability::OnDisk);
            }
        };
        wait_for(Some(r#"{"v":2}"#)).await;
        drop(second);
        wait_for(Some(r#"{"v":1}"#)).await;
        fence("er11/fence-1").await;
        let after_successor = crash_copy("crash-1");
        drop(first);
        wait_for(None).await;
        fence("er11/fence-2").await;
        let after_last = crash_copy("crash-2");
        a.shutdown().await;

        for (crash, fence_key, want) in [(after_successor, "er11/fence-1", Some(r#"{"v":1}"#)), (after_last, "er11/fence-2", None)] {
            for f in ["snapshot.bin", "wal.bin"] {
                let _ = std::fs::remove_file(dir.join(f));
                if crash.join(f).exists() { std::fs::copy(crash.join(f), dir.join(f)).unwrap(); }
            }
            let b = Arc::new(GossipAgent::new(id.clone(), cfg.clone()));
            b.start().await.unwrap();
            assert!(b.kv().get(fence_key).is_some(), "the barrier replayed");
            let got = b.kv().get(&key).map(|v| String::from_utf8_lossy(&v).into_owned());
            assert_eq!(got.as_deref(), want, "after an abrupt exit, {key} replays as the last withdrawal left it");
            b.shutdown().await;
        }
        let _ = std::fs::remove_dir_all(&base);
    }

    /// A started single node, for the SR10 registration tests.
    async fn one_node() -> Arc<GossipAgent> {
        let port = alloc_port();
        let mut cfg = GossipConfig::default();
        cfg.bind_port = port;
        let a = Arc::new(GossipAgent::new(NodeId::new("127.0.0.1", port).unwrap(), cfg));
        a.start().await.unwrap();
        a
    }

    fn noop_tool(_: serde_json::Value) -> std::future::Ready<Result<serde_json::Value, String>> {
        std::future::ready(Ok(serde_json::json!("catalogue")))
    }

    /// SR10's review, L4: **`register_mcp_tool_unstoppable_vacant` registers a vacant name and refuses a held one.** On a
    /// vacant name it registers, writes `tools/{name}/{node}` and pushes its id onto `own`; on a name a native tool holds
    /// it is refused `Held` (displayed and usable as an `Error`), registers nothing and leaves `own` as it was.
    #[tokio::test]
    async fn a_vacant_registration_takes_a_vacant_name_and_is_refused_a_held_one() {
        let a = one_node().await;
        let mut own = Vec::new();
        let _taken = a.mcp().register_mcp_tool_unstoppable_vacant("vacant", serde_json::json!({}), noop_tool, &mut own, || {})
            .expect("a vacant name is registered");
        assert_eq!(own.len(), 1, "its id is pushed");
        assert!(a.task_ctx.core.soft_state_holders.is_live(&format!("tools/vacant/{}", a.node_id()), own[0]));
        assert!(a.kv().get(&format!("tools/vacant/{}", a.node_id())).is_some(), "the schema is written");

        let _native = a.mcp().register_mcp_tool("held", serde_json::json!({}), |_| async { Ok(serde_json::json!("native")) });
        let mut none = Vec::new();
        let refused = a.mcp().register_mcp_tool_unstoppable_vacant("held", serde_json::json!({}), noop_tool, &mut none, || {})
            .map(drop).expect_err("a held name is refused");
        assert_eq!(refused, crate::McpToolRefused::Held);
        assert!(none.is_empty(), "nothing registered, nothing pushed");
        let as_error: &dyn std::error::Error = &refused;
        assert!(as_error.to_string().contains("held"), "{as_error}");
        assert_eq!(a.task_ctx.core.soft_state_holders.count(&format!("tools/held/{}", a.node_id())), 1, "only the native one");
        a.shutdown().await;
    }

    /// SR10's review, L4: **the caller's own ids are excepted, then pruned to the live ones.** A second registration naming
    /// the first in `own` registers while the first is live; once the first is withdrawn (its hook has run), the next
    /// registration prunes its id from `own` and pushes its own.
    #[tokio::test]
    async fn a_vacant_registrations_own_ids_are_excepted_then_pruned_and_pushed() {
        let a = one_node().await;
        let mut own = Vec::new();
        let (gone_tx, gone_rx) = tokio::sync::oneshot::channel::<()>();
        let first = a.mcp().register_mcp_tool_unstoppable_vacant("mine", serde_json::json!({}), noop_tool, &mut own, move || {
            let _ = gone_tx.send(());
        }).expect("first");
        let first_id = own[0];
        let _second = a.mcp().register_mcp_tool_unstoppable_vacant("mine", serde_json::json!({}), noop_tool, &mut own, || {})
            .expect("the caller's own live registration does not hold the name");
        assert_eq!(own.len(), 2, "both live, both kept");
        drop(first);
        gone_rx.await.expect("the first registration's hook runs once it is withdrawn");
        let _third = a.mcp().register_mcp_tool_unstoppable_vacant("mine", serde_json::json!({}), noop_tool, &mut own, || {})
            .expect("third");
        assert!(!own.contains(&first_id), "the withdrawn id is pruned: {own:?}");
        assert_eq!(own.len(), 2, "the second's id and the third's: {own:?}");
        a.shutdown().await;
    }

    /// SR10's review, L4: **a registration the store does not write is `NotWritten`**, holds nothing, pushes nothing and
    /// never runs its hook.
    #[tokio::test]
    async fn a_vacant_registration_too_large_to_write_is_not_written() {
        let a = one_node().await;
        let mut own = Vec::new();
        let ran = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let r = Arc::clone(&ran);
        let big = serde_json::json!({"description": "x".repeat(mycelium_core::framing::MAX_KV_WRITE_BYTES)});
        let refused = a.mcp().register_mcp_tool_unstoppable_vacant("big", big, noop_tool, &mut own, move || {
            r.store(true, std::sync::atomic::Ordering::SeqCst);
        }).map(drop).expect_err("too large to write");
        assert_eq!(refused, crate::McpToolRefused::NotWritten);
        assert!(own.is_empty());
        assert_eq!(a.task_ctx.core.soft_state_holders.count(&format!("tools/big/{}", a.node_id())), 0);
        a.shutdown().await;
        assert!(!ran.load(std::sync::atomic::Ordering::SeqCst), "a registration never made is never withdrawn");
    }
}
