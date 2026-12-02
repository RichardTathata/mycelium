//! Prompt templates and the two LLM doors (`/gateway/llm/call`, `/gateway/llm/stream`).

use super::*;

// ── LLM / Prompt Skills gateway handlers ─────────────────────────────────────

#[cfg(feature = "llm")]
pub(super) fn llm_get_prompt_from_kv(
    kv_state: &crate::store::KvState,
    ns: &str,
    name: &str,
) -> Option<crate::agent::prompt::PromptTemplate> {
    let key = crate::agent::prompt::prompt_key(ns, name).ok()?;
    let bytes = kv_state.store.pin().get(key.as_str())
        .and_then(|e| e.data.clone())?;
    serde_json::from_slice(&bytes).ok()
}

#[cfg(feature = "llm")]
pub(super) async fn gw_prompts_list(
    State(ctx): State<Arc<HttpCtx>>,
) -> impl IntoResponse {
    use crate::signal::kv_ns;
    let entries: Vec<serde_json::Value> = crate::store::scan_kv_prefix(
        &ctx.agent_ctx.kv_state, kv_ns::PROMPTS,
    )
    .into_iter()
    .filter_map(|(k, _v)| {
        let rest = k.strip_prefix(kv_ns::PROMPTS)?;
        let mut parts = rest.splitn(2, '/');
        let ns   = parts.next()?.to_owned();
        let name = parts.next()?.to_owned();
        llm_get_prompt_from_kv(&ctx.agent_ctx.kv_state, &ns, &name).map(|t| {
            serde_json::json!({
                "ns":          ns,
                "name":        name,
                "max_tokens":  t.max_tokens,
                "temperature": t.temperature,
                "metadata":    t.metadata,
            })
        })
    })
    .collect();
    axum::Json(entries)
}

/// The 400 every prompt door answers for a `ns`/`name` pair that is not a prompt skill's: an empty
/// part, or a `/` in either (post-360 hardening row E — `prompts/{ns}/{name}` would be another pair's
/// key; a `%2F` in a path segment arrives here decoded).
#[cfg(feature = "llm")]
pub(super) fn refuse_prompt_name(ns: &str, name: &str) -> Option<axum::response::Response> {
    crate::agent::prompt::prompt_key(ns, name).err().map(|e| (StatusCode::BAD_REQUEST, Json(json!({
        "ok": false, "error": "invalid_prompt_name", "message": e.to_string(),
    }))).into_response())
}

#[cfg(feature = "llm")]
pub(super) async fn gw_prompt_get(
    State(ctx): State<Arc<HttpCtx>>,
    axum::extract::Path((ns, name)): axum::extract::Path<(String, String)>,
) -> impl IntoResponse {
    if let Some(refused) = refuse_prompt_name(&ns, &name) { return refused; }
    match llm_get_prompt_from_kv(&ctx.agent_ctx.kv_state, &ns, &name) {
        Some(t) => axum::Json(serde_json::to_value(t).unwrap_or_default())
                       .into_response(),
        None    => (StatusCode::NOT_FOUND, "not found").into_response(),
    }
}

#[cfg(feature = "llm")]
pub(super) async fn gw_prompt_put(
    State(ctx): State<Arc<HttpCtx>>,
    axum::extract::Path((ns, name)): axum::extract::Path<(String, String)>,
    axum::Json(body): axum::Json<crate::agent::prompt::PromptTemplate>,
) -> impl IntoResponse {
    let kv_key = match crate::agent::prompt::prompt_key(&ns, &name) {
        Ok(k) => k,
        Err(_) => return refuse_prompt_name(&ns, &name).unwrap_or_else(|| StatusCode::BAD_REQUEST.into_response()),
    };
    match serde_json::to_vec(&body) {
        Ok(bytes) => {
            // ER43: a full store's refusal is answered by name, not `ok`.
            let application = kv_write(&ctx.agent_ctx, Arc::from(kv_key.as_str()), Bytes::from(bytes), false).1;
            if application == Some(mycelium_core::receipt::LocalApplication::Refused) {
                let e = mycelium_core::receipt::ReceiptError::StoreFull { key: Arc::from(kv_key.as_str()), cap: ctx.agent_ctx.kv_state.max_store_entries };
                return super::kv::store_full(None, &e);
            }
            // ER43's review, M4: rung 1 named on the 200.
            let mut answer = serde_json::json!({"ok": true});
            if let Some(a) = application {
                answer["application"] = serde_json::json!(a.tag());
            }
            axum::Json(answer).into_response()
        }
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

#[cfg(feature = "llm")]
pub(super) async fn gw_prompt_delete(
    State(ctx): State<Arc<HttpCtx>>,
    axum::extract::Path((ns, name)): axum::extract::Path<(String, String)>,
) -> impl IntoResponse {
    let key = match crate::agent::prompt::prompt_key(&ns, &name) {
        Ok(k) => k,
        Err(_) => return refuse_prompt_name(&ns, &name).unwrap_or_else(|| StatusCode::BAD_REQUEST.into_response()),
    };
    kv_write(&ctx.agent_ctx, Arc::from(key.as_str()), Bytes::new(), true);
    axum::Json(serde_json::json!({"ok": true})).into_response()
}

#[cfg(feature = "llm")]
#[derive(serde::Deserialize)]
pub(super) struct LlmCallBody {
    ns:         String,
    name:       String,
    input:      String,
    #[serde(default)]
    context:    std::collections::HashMap<String, String>,
    #[serde(default = "default_timeout_ms")]
    timeout_ms: u64,
    /// `_meta.mandate` / `_meta.operation_id`, as on `/mcp`: a presented mandate is assessed by the
    /// preflight and carried to the provider.
    #[serde(default, rename = "_meta")]
    meta: serde_json::Value,
}

#[cfg(feature = "llm")]
pub(super) fn default_timeout_ms() -> u64 { 30_000 }

/// The provider an LLM door sends to: the first whose caller-context marker this gateway holds (#802,
/// [`gateway_caller::first_sendable`]), each passed over counted under `llm.invoke`. With none left the door answers
/// `no_provider`, as for a prompt skill nobody advertises, with `data.reason` `provider_not_promised` when one was
/// passed over.
#[cfg(feature = "llm")]
fn sendable_provider(
    ctx: &crate::agent::TaskCtx,
    providers: Vec<(crate::node_id::NodeId, crate::capability::Capability)>,
) -> gateway_caller::Chosen {
    gateway_caller::first_sendable(ctx, gateway_caller::PassedOverDoor::LlmInvoke, providers.into_iter().map(|(n, _)| n))
}

#[cfg(feature = "llm")]
pub(super) async fn gw_llm_call(
    State(ctx): State<Arc<HttpCtx>>,
    caller: Option<Extension<ResolvedPrincipal>>,
    headers: axum::http::HeaderMap,
    axum::Json(body): axum::Json<LlmCallBody>,
) -> impl IntoResponse {
    use crate::capability::CapFilter;
    let caller = caller.map(|Extension(c)| c);
    super::mcp_bridge::note_misplaced_causal_headers(&ctx.agent_ctx, &headers, "llm");
    use crate::signal::signal_kind;

    if let Some(refused) = refuse_prompt_name(&body.ns, &body.name) { return refused; }
    // Identity-and-lifecycle I1: this door binds no client signature; one sent here is refused, never dropped.
    if crate::agent::client_sig::carries_client_signature(&serde_json::json!({ "_meta": body.meta })) {
        return (StatusCode::BAD_REQUEST, axum::Json(serde_json::json!({
            "error": "client_signature_unbound", "reason": "client_signature_unbound",
            "detail": "the LLM doors bind no client signature (cs/cn): send the call unsigned",
        }))).into_response();
    }
    let timeout = gateway_rpc_timeout_ms(body.timeout_ms);
    let filter  = CapFilter::new(body.ns.as_str(), body.name.as_str());
    let chosen = sendable_provider(&ctx.agent_ctx, resolve_cap_providers(&ctx.agent_ctx.kv_state, &filter));

    let provider_str = chosen.node.as_ref().map(|id| id.to_string()).unwrap_or_default();

    let target = match chosen.node.clone() {
        Some(p) => p,
        None => {
            let mut body = serde_json::json!({"error":"no_provider","detail":""});
            // #802's review, M2: additive — a provider is advertised, its caller-context marker not yet held here.
            if let Some(data) = chosen.not_promised_data() {
                body["data"] = data;
            }
            return (StatusCode::NOT_FOUND, axum::Json(body)).into_response();
        }
    };

    let req = serde_json::json!({
        "prompt":  format!("{}/{}", body.ns, body.name),
        "input":   body.input,
        "context": body.context,
    });
    let payload = Bytes::from(req.to_string().into_bytes());
    let params = serde_json::json!({ "_meta": body.meta });
    let resource = format!("prompt:{}/{}@{target}", body.ns, body.name);

    // AE slice: the same evaluator preflight `/mcp` and `/a2a` run. This is the door the raw routes
    // send `llm.invoke` to, so a policy denying it was walked around by choosing this door.
    #[cfg(feature = "tls")]
    let preflight = ae_preflight(
        &ctx.agent_ctx,
        caller.as_ref(),
        signal_kind::LLM_INVOKE,
        &resource,
        &serde_json::json!({ "input": body.input, "context": body.context }),
        &params,
        ENFORCEMENT_POINT_LLM_CALL,
    )
    .await;
    #[cfg(feature = "tls")]
    if let Preflight::Refuse(refusal) = &preflight {
        return (
            StatusCode::FORBIDDEN,
            axum::Json(serde_json::json!({
                "error": "policy", "detail": refusal.to_string(), "data": refusal.error_data(),
            })),
        )
            .into_response();
    }

    let dispatched = gateway_caller::gateway_rpc_call_with_mandate(
        &ctx.agent_ctx,
        caller.as_ref(),
        target,
        Arc::from(signal_kind::LLM_INVOKE),
        payload,
        timeout,
        gateway_caller::presented_mandate(&params),
        Some(&resource),
        // The LLM doors bind no client signature (identity-and-lifecycle I1 binds `tools/call` and `skill.invoke`).
        None,
    ).await;
    // The gateway's own refusal before it sent anything (a provider without the caller context, `not_sent`, a failed
    // exchange, …) ran nothing: a grant's use claimed above is given back (deprecations §179). A reply is the provider's,
    // which this door does not read as a refusal, so only an `Err` releases — as at `/a2a`. A timeout leaves it spent.
    #[cfg(feature = "tls")]
    if dispatched.is_err()
        && let Some(reason) = release_grant_claim_after(&ctx.agent_ctx, &preflight, &dispatched).await
    {
        tracing::debug!(prompt = %format!("{}/{}", body.ns, body.name), reason, "refused before sending: the grant's use at this door is released");
    }
    #[cfg(feature = "tls")]
    {
        use super::action_evaluator::Execution;
        let mut observed = observed_execution(&dispatched);
        if observed == Execution::Completed && dispatched.as_ref().is_ok_and(|b| reply_reports_failure(b)) {
            observed = Execution::Failed;
        }
        ae_record_execution(&ctx.agent_ctx, &preflight, observed).await;
    }
    match dispatched {
        Ok(reply) => {
            let v: serde_json::Value = serde_json::from_slice(&reply)
                .unwrap_or_else(|_| serde_json::json!({"error":"parse_error","detail":""}));
            if v.get("error").is_some() {
                // The provider's own check refused the call, or stopped it (`data.reason`): a refusal, answered as
                // one and forwarded whole. Nothing is given back on it — this door releases a grant claim only on the
                // gateway's own refusal before sending, never on a provider-authored answer.
                if let Some(status) = provider_refusal_status(&v) {
                    return (status, axum::Json(v)).into_response();
                }
                // Provider-side failure forwarded to the caller: upstream error.
                return (StatusCode::BAD_GATEWAY, axum::Json(v)).into_response();
            }
            // ER24 (R20): an answer with no output is an upstream failure, never `output: null` at `200` — the
            // bridge reports only what the provider gave (`call_prompt_skill` already refuses it so).
            let Some(output) = v["output"].as_str() else {
                return (StatusCode::BAD_GATEWAY, axum::Json(serde_json::json!({
                    "error": "no_output", "detail": "the provider's reply carries no output",
                }))).into_response();
            };
            axum::Json(serde_json::json!({
                "output":   output,
                "provider": provider_str,
            })).into_response()
        }
        Err(GatewayDispatchError::Rpc(super::rpc::RpcError::Timeout)) =>
            (StatusCode::GATEWAY_TIMEOUT,
                axum::Json(serde_json::json!({"error":"timeout","detail":""})))
                .into_response(),
        Err(e) => dispatch_refused(e),
    }
}

/// **Is this `llm.invoke` reply a provider's refusal, and what does the door answer it with?** A provider that checks
/// authority for itself (`with_provider_enforcement`, or a cohort budget) answers a call it refuses, or stops, with
/// the check's structured `data` — `data.reason` — beside its `error`; a backend or template failure carries none.
/// `429` for a full cohort (`at_capacity`); `409` for a call the provider admitted and then **stopped** (`cancelled`:
/// its authority lapsed, or its gateway cancelled it, while the backend ran — not a refusal of authority, and
/// something may have run); `403` for every other reason. Without this a refusal read as an upstream failure
/// (`502`). **The exception:** the provider's caller-context refusal at this door (`caller_context_refused`) is made
/// before the check and carries no `data`, so it is still answered `502`.
#[cfg(feature = "llm")]
pub(super) fn provider_refusal_status(reply: &serde_json::Value) -> Option<StatusCode> {
    let reason = reply.get("data")?.get("reason")?.as_str()?;
    Some(match reason {
        "at_capacity" => StatusCode::TOO_MANY_REQUESTS,
        "cancelled" => StatusCode::CONFLICT,
        _ => StatusCode::FORBIDDEN,
    })
}

#[cfg(feature = "llm")]
#[derive(serde::Deserialize)]
pub(super) struct LlmStreamBody {
    ns:      String,
    name:    String,
    input:   String,
    #[serde(default)]
    context: std::collections::HashMap<String, String>,
    /// As on `/gateway/llm/call`.
    #[serde(default, rename = "_meta")]
    meta: serde_json::Value,
}

#[cfg(feature = "llm")]
pub(super) async fn gw_llm_stream(
    State(ctx): State<Arc<HttpCtx>>,
    caller: Option<Extension<ResolvedPrincipal>>,
    headers: axum::http::HeaderMap,
    axum::Json(body): axum::Json<LlmStreamBody>,
) -> impl IntoResponse {
    use axum::response::sse::Event;
    let caller = caller.map(|Extension(c)| c);
    super::mcp_bridge::note_misplaced_causal_headers(&ctx.agent_ctx, &headers, "llm");
    use crate::capability::CapFilter;
    use futures_util::stream;

    // v1: buffer full response via RPC, emit as single "done" event.
    // Errors are reported as in-stream `{"type":"error",...}` events, not HTTP
    // status codes: SSE commits the status line before the body, so this is
    // the only legible channel once streaming starts (deliberate asymmetry
    // with gw_llm_call, which uses 404/502/504).
    let timeout = std::time::Duration::from_secs(30);
    let filter  = CapFilter::new(body.ns.as_str(), body.name.as_str());
    let chosen = sendable_provider(&ctx.agent_ctx, resolve_cap_providers(&ctx.agent_ctx.kv_state, &filter));

    let event = match chosen.node.clone() {
        // Identity-and-lifecycle I1: this door binds no client signature; one sent here is refused, never dropped.
        _ if crate::agent::client_sig::carries_client_signature(&serde_json::json!({ "_meta": body.meta })) => {
            let data = serde_json::json!({"type":"error","error":"client_signature_unbound"}).to_string();
            Event::default().data(data)
        }
        // Post-360 row E: the stream's own error channel, as for every other refusal here.
        _ if crate::agent::prompt::prompt_key(&body.ns, &body.name).is_err() => {
            let data = serde_json::json!({"type":"error","error":"invalid_prompt_name"}).to_string();
            Event::default().data(data)
        }
        None => {
            let mut data = serde_json::json!({"type":"error","error":"no_provider"});
            if let Some(d) = chosen.not_promised_data() {
                data["data"] = d;
            }
            Event::default().data(data.to_string())
        }
        Some(target) => llm_stream_event(&ctx, caller.as_ref(), body, target, timeout).await,
    };

    Sse::new(stream::once(async move { Ok::<_, std::convert::Infallible>(event) }))
}

/// `/gateway/llm/stream`'s one event for a resolved provider: the preflight, the dispatch, the record.
/// A refusal or failure is an in-stream `{"type":"error",…}` event (the status line is already sent).
#[cfg(feature = "llm")]
pub(super) async fn llm_stream_event(
    ctx: &Arc<HttpCtx>,
    caller: Option<&ResolvedPrincipal>,
    body: LlmStreamBody,
    target: crate::node_id::NodeId,
    timeout: std::time::Duration,
) -> axum::response::sse::Event {
    use axum::response::sse::Event;
    use crate::signal::signal_kind;
    let req = serde_json::json!({
        "prompt":  format!("{}/{}", body.ns, body.name),
        "input":   body.input,
        "context": body.context,
    });
    let payload = Bytes::from(req.to_string().into_bytes());
    let params = serde_json::json!({ "_meta": body.meta });
    let resource = format!("prompt:{}/{}@{target}", body.ns, body.name);
    // The same preflight as `/gateway/llm/call`; a refusal is the stream's one event.
    #[cfg(feature = "tls")]
    let preflight = ae_preflight(
        &ctx.agent_ctx,
        caller,
        signal_kind::LLM_INVOKE,
        &resource,
        &serde_json::json!({ "input": body.input, "context": body.context }),
        &params,
        ENFORCEMENT_POINT_LLM_STREAM,
    )
    .await;
    #[cfg(feature = "tls")]
    if let Preflight::Refuse(refusal) = &preflight {
        let data = serde_json::json!({
            "type": "error", "error": "policy", "detail": refusal.to_string(), "data": refusal.error_data(),
        }).to_string();
        return Event::default().data(data);
    }
    let dispatched = gateway_caller::gateway_rpc_call_with_mandate(
        &ctx.agent_ctx,
        caller,
        target,
        Arc::from(signal_kind::LLM_INVOKE),
        payload,
        timeout,
        gateway_caller::presented_mandate(&params),
        Some(&resource),
        // The LLM doors bind no client signature (identity-and-lifecycle I1 binds `tools/call` and `skill.invoke`).
        None,
    ).await;
    // As at `/gateway/llm/call`: the gateway's own refusal before sending gives a claimed grant use back.
    #[cfg(feature = "tls")]
    if dispatched.is_err()
        && let Some(reason) = release_grant_claim_after(&ctx.agent_ctx, &preflight, &dispatched).await
    {
        tracing::debug!(prompt = %format!("{}/{}", body.ns, body.name), reason, "refused before sending: the grant's use at this door is released");
    }
    #[cfg(feature = "tls")]
    {
        use super::action_evaluator::Execution;
        let mut observed = observed_execution(&dispatched);
        if observed == Execution::Completed && dispatched.as_ref().is_ok_and(|b| reply_reports_failure(b)) {
            observed = Execution::Failed;
        }
        ae_record_execution(&ctx.agent_ctx, &preflight, observed).await;
    }
    match dispatched {
        Ok(reply) => {
            let v: serde_json::Value = serde_json::from_slice(&reply)
                .unwrap_or_else(|_| serde_json::json!({"error":"parse_error"}));
            // A reply that reports an error is the stream's error event, never a `done` with an empty output: a
            // provider's refusal (`data.reason`, forwarded) and a backend failure alike.
            if let Some(error) = v.get("error") {
                let mut event = serde_json::json!({"type": "error", "error": error});
                for key in ["detail", "reason", "code", "data"] {
                    if let Some(field) = v.get(key) {
                        event[key] = field.clone();
                    }
                }
                return Event::default().data(event.to_string());
            }
            // ER24 (R20): no output is the stream's error event, as at `/gateway/llm/call` — never `done` with "".
            let Some(output) = v["output"].as_str() else {
                let data = serde_json::json!({"type":"error","error":"no_output","detail":"the provider's reply carries no output"}).to_string();
                return Event::default().data(data);
            };
            let data = serde_json::json!({"type":"done","output":output}).to_string();
            Event::default().data(data)
        }
        Err(GatewayDispatchError::Rpc(_)) => {
            let data = serde_json::json!({"type":"error","error":"timeout"}).to_string();
            Event::default().data(data)
        }
        Err(e) => {
            let data = serde_json::json!({"type":"error","error":e.reason(),"detail":e.to_string()}).to_string();
            Event::default().data(data)
        }
    }
}
