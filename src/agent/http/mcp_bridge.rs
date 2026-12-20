//! `POST /mcp` — the JSON-RPC 2.0 MCP bridge.

use super::*;

/// JSON-RPC 2.0 handler for the MCP protocol (`POST /mcp`).
///
/// Dispatches on `method`:
/// - `initialize`   — returns server capabilities.
/// - `tools/list`   — scans `tools/` prefix and returns registered tools.
/// - `tools/call`   — locates a provider and proxies the call via `rpc_call_ctx`.
/// - `notifications/cancelled` — identity-and-lifecycle I4, PR 3: the caller's own `tools/call` of that
///   `requestId` (and `Mcp-Session-Id`, if it sent one) is cancelled — its `call:` term revoked and recorded, then
///   forwarded to the provider. A notification is answered `202 Accepted` with no body, whatever it finds.
pub(super) async fn mcp_handler(
    State(ctx): State<Arc<HttpCtx>>,
    caller: Option<Extension<ResolvedPrincipal>>,
    headers: axum::http::HeaderMap,
    body: axum::body::Bytes,
) -> impl IntoResponse {
    let caller = caller.map(|Extension(c)| c);
    // X4: a causal field carried as a header is never read — counted, and the record's field stays empty.
    note_misplaced_causal_headers(&ctx.agent_ctx, &headers, "mcp");
    let req: serde_json::Value = match serde_json::from_slice(&body) {
        Ok(v)  => v,
        Err(_) => {
            return Json(json!({
                "jsonrpc": "2.0", "id": null,
                "error": {"code": -32700, "message": "parse error"},
            })).into_response();
        }
    };

    let id     = req.get("id").cloned().unwrap_or(serde_json::Value::Null);
    let method = req["method"].as_str().unwrap_or("");

    match method {
        "initialize" => Json(json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": {
                "protocolVersion": "2024-11-05",
                "capabilities": {"tools": {}},
                "serverInfo": {
                    "name": "mycelium",
                    "version": env!("CARGO_PKG_VERSION"),
                },
            },
        })).into_response(),

        "tools/list" => {
            let mut tool_map: std::collections::HashMap<String, serde_json::Value>
                = Default::default();
            let records = crate::store::scan_kv_prefix(&ctx.agent_ctx.kv_state, "tools/");
            // #974's second review, I1: a name some node provides unmarked is listed with that provider's schema, never
            // this node's own stream's — as `tools/call` sends it there.
            let provided_unmarked: std::collections::HashSet<&str> = records.iter()
                .filter(|(_, bytes)| !crate::agent::mcp::is_gateway_hosted(bytes))
                .filter_map(|(key, _)| key.strip_prefix("tools/")?.split_once('/').map(|(name, _)| name))
                .collect();
            for (key, bytes) in &records {
                let rest = key.strip_prefix("tools/").unwrap_or_default();
                let Some((name, node_id)) = rest.split_once('/') else { continue };
                if tool_map.contains_key(name) { continue; }
                // #802: listed as `tools/call` resolves it — only a provider this gateway may send to offers the tool,
                // so a client that lists a tool can call it.
                let Ok(node) = node_id.parse::<crate::node_id::NodeId>() else { continue };
                if !gateway_caller::gateway_sends_to(&ctx.agent_ctx, &node) {
                    continue;
                }
                // #974's review, finding 1: a tool provided through another node's gateway stream is that gateway's
                // alone — listed, as called, only there.
                if crate::agent::mcp::is_gateway_hosted(bytes)
                    && (node != ctx.agent_ctx.node_id || provided_unmarked.contains(name))
                {
                    continue;
                }
                let mut schema: serde_json::Value =
                    serde_json::from_slice(bytes).unwrap_or(json!({}));
                // The marker is the record's, not the tool's input schema.
                if let Some(obj) = schema.as_object_mut() {
                    obj.remove(crate::agent::mcp::GATEWAY_HOSTED);
                }
                tool_map.insert(name.to_string(), schema);
            }
            let tools: Vec<serde_json::Value> = tool_map.into_iter().map(|(name, schema)| {
                let description = schema.get("description")
                    .and_then(|v| v.as_str())
                    .map(|s| s.to_string());
                // ER23 (R22): a WASM host before ER23 wrote a `{description, inputSchema}` envelope here, not the
                // schema; listed whole, the arguments sat one level too deep. `inputSchema` is no JSON Schema keyword,
                // so an object holding it as an object is that envelope: list what it wraps.
                let schema = match schema.get("inputSchema") {
                    Some(inner @ serde_json::Value::Object(_)) => inner.clone(),
                    _ => schema,
                };
                let mut entry = json!({"name": name, "inputSchema": schema});
                if let Some(desc) = description {
                    entry["description"] = json!(desc);
                }
                entry
            }).collect();
            Json(json!({
                "jsonrpc": "2.0",
                "id": id,
                "result": {"tools": tools},
            })).into_response()
        }

        "notifications/cancelled" => {
            #[cfg(all(feature = "gateway", feature = "tls"))]
            if let Some(principal) = caller.as_ref().map(|c| c.principal().to_string())
                && let Some(request_id) = req["params"].get("requestId")
            {
                let key = (principal, mcp_session(&headers), request_id.to_string());
                // §9 O17: `202` names only "accepted", so it is answered at once; the revocation's durable write runs
                // on a task of its own, never dropped, and a refusal is logged there.
                match crate::agent::call_cancel::cancel_mcp_call(&ctx.agent_ctx, &key) {
                    Ok(Some(done)) => tracing::debug!(?done, "mcp notifications/cancelled: the call is cancelled"),
                    Ok(None) => tracing::debug!("mcp notifications/cancelled: no call of this caller's with that id is in flight"),
                    Err(e) => warn!("mcp notifications/cancelled: the cancel was not recorded: {e}"),
                }
            }
            axum::http::StatusCode::ACCEPTED.into_response()
        }

        "tools/call" => {
            let name = req["params"]["name"].as_str().unwrap_or("").to_string();
            let arguments = req["params"]["arguments"].clone();

            if name.is_empty() {
                return Json(json!({
                    "jsonrpc": "2.0", "id": id,
                    "error": {"code": -32602, "message": "invalid params: missing tool name"},
                })).into_response();
            }

            // #802: a provider whose caller-context marker this gateway does not yet hold is not yet one it sends to.
            let chosen = tool_provider(&ctx.agent_ctx, &name, gateway_caller::PassedOverDoor::ToolsCall);
            let Some(provider_node_id) = chosen.node.clone() else {
                let mut error = json!({"code": -32601, "message": format!("tool not found: {name}")});
                // #802's review, M2: additive — the advertisement is held, its provider's promise not yet.
                if let Some(data) = chosen.not_promised_data() {
                    error["data"] = data;
                }
                return Json(json!({ "jsonrpc": "2.0", "id": id, "error": error })).into_response();
            };

            // Where a call's time went, kept for the one answer that cannot say why: a dispatch timeout (it named
            // the #642 door-test flake's cause — a reply lost to registration after the emit, `rpc::PendingReply`).
            let started = mycelium_core::sim_seam::mono_instant();
            let mut tool_req = json!({
                "jsonrpc": "2.0",
                "id": req["id"],
                "method": "tools/call",
                "params": {"name": name, "arguments": arguments},
            });
            // X4: the two causal fields travel to the provider inside the application payload — the part the caller
            // envelope's signature digests — and nothing else of `_meta` does (the mandate rides in the envelope, C2).
            // A malformed field is refused by the preflight below before this payload is sent. The `parent` the
            // provider receives is **this gateway's decision record** (its content hash, below), never the caller's:
            // the provider's work depends on this decision, and this decision's record carries the caller's parent.
            let caller_causal = match crate::agent::causal::causal_fields(&req["params"]) {
                Ok(c) => c,
                // Refused here in every build (the preflight, where compiled in, would refuse the same way): never
                // corrected, never dropped (#672's review, finding 8).
                Err(e) => {
                    return Json(json!({
                        "jsonrpc": "2.0", "id": id,
                        "error": {"code": -32602, "message": format!("request malformed: {e}"), "data": {"reason": "request_malformed"}},
                    })).into_response();
                }
            };

            // Identity-and-lifecycle I1: the client's own signature, read here and carried to the provider, which checks
            // it; a signed call needs this gateway's issuer set; an unsigned one from a certificate holder is refused (§9 O3).
            let client_signed = match crate::agent::client_sig::at_door(
                &ctx.agent_ctx, caller.as_ref().map(|c| c.principal()), &req["params"], "tools/call",
            ) {
                crate::agent::client_sig::AtDoor::Proceed(signed) => signed,
                crate::agent::client_sig::AtDoor::Refuse { reason, message } => {
                    return Json(json!({
                        "jsonrpc": "2.0", "id": id,
                        "error": {"code": -32602, "message": message, "data": {"reason": reason}},
                    })).into_response();
                }
            };
            // The signature checked here too, before the preflight claims a grant's use: a call refused for its
            // signature must not spend the grant it presents (#744's review). `cn` stays the provider's.
            #[cfg(feature = "tls")]
            if let Some(signed) = &client_signed
                && let Err(r) = crate::agent::client_sig::check_at_door(
                    &ctx.agent_ctx, caller.as_ref().map(|c| c.principal()),
                    crate::agent::client_sig::door_binding_mcp(&name, &arguments), signed,
                )
            {
                return Json(json!({
                    "jsonrpc": "2.0", "id": id,
                    "error": {"code": -32602, "message": format!("the client's signature on this call was refused: {}", r.code()), "data": {"reason": r.code()}},
                })).into_response();
            }

            // I4, PR 3: a call this gateway mints a `call:` mandate for can be cancelled by its caller's
            // `notifications/cancelled` — registered before the preflight, so a cancel during it is caught, and removed
            // when the dispatch ends (or this request is dropped). Unregistered (counted) at a full table or a key in
            // flight: that call runs, and stops only at its window.
            #[cfg(all(feature = "gateway", feature = "tls"))]
            let cancel_handle = caller.as_ref().filter(|_| crate::agent::call_issuer::mints_for(&ctx.agent_ctx, crate::signal::signal_kind::MCP_INVOKE)).and_then(|c| {
                crate::agent::call_cancel::register_mcp_call(&ctx.agent_ctx, (c.principal().to_string(), mcp_session(&headers), id.to_string()))
            });

            // AE slice: the evaluator preflight, between the auth layer and the dispatch. Inert
            // unless an evaluator is attached (`with_action_evaluator`); with one, a call whose
            // authority the policy does not establish never reaches the provider *through this
            // gateway*. A route-level preflight, not enforcement at the effect
            // (`docs/design/action-envelope-ae0.md` §7).
            #[cfg(all(feature = "gateway", feature = "tls"))]
            let preflight = ae_preflight(
                &ctx.agent_ctx,
                caller.as_ref(),
                "tools/call",
                &format!("tool:{name}@{provider_node_id}"),
                &arguments,
                &req["params"],
                ENFORCEMENT_POINT_MCP,
            )
            .await;
            #[cfg(all(feature = "gateway", feature = "tls"))]
            if let Preflight::Refuse(refusal) = &preflight {
                return Json(json!({
                    "jsonrpc": "2.0", "id": id,
                    "error": {"code": refusal.json_rpc_code(), "message": refusal.to_string(),
                              "data": refusal.error_data()},
                })).into_response();
            }
            // X4: what travels — the caller's correlation, and as parent this decision's hash where the journal
            // established one (an inert gateway, or a lenient one that lost the record, forwards the caller's parent).
            {
                #[cfg_attr(not(all(feature = "gateway", feature = "tls")), allow(unused_mut))]
                let mut forwarded = caller_causal.clone();
                #[cfg(all(feature = "gateway", feature = "tls"))]
                if let Preflight::Proceed { journal_sha256: Some(h), .. } = &preflight {
                    forwarded.parent = Some(h.clone());
                }
                if let Some(meta) = forwarded.meta() {
                    tool_req["params"]["_meta"] = serde_json::Value::Object(meta);
                }
            }

            // Item 7: the call carries the auth layer's caller context (never anything the
            // client put in `params`), or is refused — it is never dispatched as the node.
            // Closure plan C2/C3: the presented mandate, and the resource it is presented for, travel
            // to the provider, which verifies them itself.
            let decided = mycelium_core::sim_seam::mono_instant();
            let resource_claim = format!("tool:{name}@{provider_node_id}");
            let dispatch = gateway_caller::gateway_rpc_call_with_mandate(
                &ctx.agent_ctx,
                caller.as_ref(),
                provider_node_id.clone(),
                std::sync::Arc::from(crate::signal::signal_kind::MCP_INVOKE),
                Bytes::from(tool_req.to_string().into_bytes()),
                mcp_dispatch_timeout(&ctx.agent_ctx.node_id),
                gateway_caller::presented_mandate(&req["params"]),
                Some(&resource_claim),
                client_signed.as_ref(),
            );
            #[cfg(all(feature = "gateway", feature = "tls"))]
            let dispatched = match &cancel_handle {
                Some(h) => crate::agent::call_cancel::CALL_SINK.scope(h.sink(), dispatch).await,
                None => dispatch.await,
            };
            #[cfg(not(all(feature = "gateway", feature = "tls")))]
            let dispatched = dispatch.await;

            // What this gateway actually observed. A timeout is **unknown**, never a negative: the
            // call may well have run (item 1's rule, and the hot invariant). A dispatch the gateway
            // itself refused before sending is the one case where nothing ran and it can say so.
            // A provider that refused before anything ran (its fold of client certificates behind this gateway's, a
            // signature it judged stale) did not spend the grant this door claimed: the use is given back.
            #[cfg(all(feature = "gateway", feature = "tls"))]
            if let Some(reason) = release_grant_claim_after(&ctx.agent_ctx, &preflight, &dispatched).await {
                tracing::debug!(tool = %name, reason, "the provider refused before running: the grant's use at this door is released");
            }
            #[cfg(all(feature = "gateway", feature = "tls"))]
            {
                use super::action_evaluator::Execution;
                let mut observed = observed_execution(&dispatched);
                // A reply that arrived is a completed RPC; whether the tool inside it succeeded is
                // a separate question the consumer reads as `effect: failed`.
                if observed == Execution::Completed
                    && dispatched.as_ref().is_ok_and(|b| reply_reports_failure(b))
                {
                    observed = Execution::Failed;
                }
                ae_record_execution(&ctx.agent_ctx, &preflight, observed).await;
            }

            match dispatched {
                Ok(reply_bytes) => {
                    let resp: serde_json::Value = serde_json::from_slice(&reply_bytes)
                        .unwrap_or_else(|_| json!({
                            "jsonrpc": "2.0", "id": id,
                            "error": {"code": -32603, "message": "tool returned invalid JSON"},
                        }));
                    Json(resp).into_response()
                }
                Err(GatewayDispatchError::Rpc(super::rpc::RpcError::Timeout)) => {
                    let now = mycelium_core::sim_seam::mono_instant();
                    let preflight_ms = mycelium_core::sim_seam::mono_span(&started, &decided).as_millis() as u64;
                    let dispatch_ms = mycelium_core::sim_seam::mono_span(&decided, &now).as_millis() as u64;
                    let to_self = provider_node_id == ctx.agent_ctx.node_id;
                    let peers = ctx.agent_ctx.peers.pin().len();
                    let dropped = ctx.agent_ctx.kv_state.dropped_frames.load(std::sync::atomic::Ordering::Relaxed);
                    // Operator diagnostics only: the provider, the mesh's shape and the timings are not the
                    // caller's to see (#642's review round 5, finding 2).
                    warn!(tool = %name, provider = %provider_node_id, preflight_ms, dispatch_ms, to_self, peers, dropped,
                          "mcp tools/call: the dispatch timed out");
                    #[cfg(test)]
                    TEST_LAST_TIMEOUT.pin().insert(
                        ctx.agent_ctx.node_id.to_string(),
                        format!("provider={provider_node_id} to_self={to_self} preflight_ms={preflight_ms} \
                                 dispatch_ms={dispatch_ms} peers={peers} dropped_frames={dropped}"),
                    );
                    Json(json!({
                        "jsonrpc": "2.0", "id": id,
                        "error": {"code": -32000, "message": "tool invocation timed out"},
                    })).into_response()
                }
                Err(e) => Json(json!({
                    "jsonrpc": "2.0", "id": id,
                    "error": {"code": e.json_rpc_code(), "message": e.to_string(),
                              "data": {"reason": e.reason()}},
                })).into_response(),
            }
        }

        _ => Json(json!({
            "jsonrpc": "2.0", "id": id,
            "error": {"code": -32601, "message": format!("method not found: {method}")},
        })).into_response(),
    }
}

/// X4: a `correlation` or `parent` carried as a header (`x-mycelium-correlation`, `x-mycelium-parent`) is outside the
/// signed payload and is never read; it is counted against the door so the misplacement is visible.
pub(crate) fn note_misplaced_causal_headers(ctx: &crate::agent::TaskCtx, headers: &axum::http::HeaderMap, door: &'static str) {
    if crate::agent::causal::MISPLACED_HEADERS.iter().any(|h| headers.contains_key(*h)) {
        ctx.note_misplaced_causal(door);
    }
}

/// The MCP session a request names (`Mcp-Session-Id`), or empty: the `/mcp` door keeps no session of its own, so a
/// cancel's key is the caller, this header and the request id (the build's default, Q4).
#[cfg(all(feature = "gateway", feature = "tls"))]
fn mcp_session(headers: &axum::http::HeaderMap) -> String {
    headers.get("mcp-session-id").and_then(|v| v.to_str().ok()).unwrap_or_default().to_string()
}

/// How long `/mcp` waits for a tool's answer: 30 s, or a test's override for this gateway node.
pub(crate) fn mcp_dispatch_timeout(_node: &crate::node_id::NodeId) -> Duration {
    #[cfg(test)]
    if let Some(ms) = TEST_DISPATCH_TIMEOUT_MS.pin().get(&_node.to_string()).copied() {
        return Duration::from_millis(ms);
    }
    Duration::from_secs(30)
}

/// Test hook: `/mcp`'s dispatch timeout in milliseconds, per gateway node.
#[cfg(test)]
pub(crate) static TEST_DISPATCH_TIMEOUT_MS: std::sync::LazyLock<papaya::HashMap<String, u64>> =
    std::sync::LazyLock::new(papaya::HashMap::new);

/// **The node `/mcp` sends a call of `tool` to:** the first `tools/{tool}/{node}` record whose provider this gateway
/// may send to ([`gateway_caller::first_sendable`], #802) — a provider whose caller-context marker has not reached this
/// gateway is passed over and counted at `door`, and with none left the call is answered `tool not found`, as for a
/// tool not yet advertised (with `data.reason` `provider_not_promised` when one was passed over). The grant door names
/// the same provider (`grants.rs`), so a grant is asked for where the call will go.
///
/// **A tool another node provides through its gateway stream is never chosen** (#974's review, finding 1): its record
/// carries [`GATEWAY_HOSTED`](crate::agent::mcp::GATEWAY_HOSTED), and it is callable only through that node's own
/// gateway. Choosing it by key order let a stream on a node whose id sorted first take every gateway's calls of the
/// name; it is passed over, so the call goes to another provider of the name, or is answered `tool not found`.
///
/// **And this node's own stream serves only a name no one else provides** (#974's second review, I1): while any
/// unmarked record of the name is held — a Rust tool, a bridge, a hosted component, on any node — only those are
/// candidates, so a stream opened before another node's record arrived never captures that provider's calls.
pub(crate) fn tool_provider(
    ctx: &crate::agent::TaskCtx,
    tool: &str,
    door: gateway_caller::PassedOverDoor,
) -> gateway_caller::Chosen {
    let prefix = format!("tools/{tool}/");
    let mut unmarked = Vec::new();
    let mut own_stream = Vec::new();
    for (key, value) in crate::store::scan_kv_prefix(&ctx.kv_state, &prefix) {
        let Some(node) = key.strip_prefix(&prefix).and_then(|n| n.parse::<crate::node_id::NodeId>().ok()) else { continue };
        if !crate::agent::mcp::is_gateway_hosted(&value) {
            unmarked.push(node);
        } else if node == ctx.node_id {
            own_stream.push(node);
        }
    }
    let candidates = if unmarked.is_empty() { own_stream } else { unmarked };
    gateway_caller::first_sendable(ctx, door, candidates)
}

/// **Another node that provides `tool` unmarked** — not through a gateway stream — if one's record is held: a stream
/// is refused such a name (#974's second review, I1). A snapshot.
pub(crate) fn other_provider(ctx: &crate::agent::TaskCtx, tool: &str) -> Option<crate::node_id::NodeId> {
    let prefix = format!("tools/{tool}/");
    crate::store::scan_kv_prefix(&ctx.kv_state, &prefix).into_iter().find_map(|(key, value)| {
        let node = key.strip_prefix(&prefix)?.parse::<crate::node_id::NodeId>().ok()?;
        (node != ctx.node_id && !crate::agent::mcp::is_gateway_hosted(&value)).then_some(node)
    })
}

/// Test hook: the last dispatch timeout's diagnostics, per gateway node — what the `warn!` logs.
#[cfg(test)]
pub(crate) static TEST_LAST_TIMEOUT: std::sync::LazyLock<papaya::HashMap<String, String>> =
    std::sync::LazyLock::new(papaya::HashMap::new);
