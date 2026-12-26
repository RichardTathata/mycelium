//! LLM backend abstraction and skill registry for the `llm` feature.

use std::{collections::HashMap, sync::Arc};
use bytes::Bytes;
use serde::{Deserialize, Serialize};
use tracing::warn;

use crate::signal::signal_kind;
use super::TaskCtx;
use super::rpc::rpc_respond_ctx;
use super::prompt::{PromptTemplate, render_template};

// ── Result type ──────────────────────────────────────────────────────────────

/// Returned by `LlmBackend::complete` and `LlmBackend::stream`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LlmResult {
    pub output:      String,
    /// Which model actually responded — populated by the backend.
    pub model_used:  String,
    pub tokens_used: u32,
}

// ── Error type ───────────────────────────────────────────────────────────────

#[derive(Debug, thiserror::Error)]
pub enum LlmError {
    #[error("HTTP error: {0}")]
    Http(String),
    #[error("API error: {0}")]
    Api(String),
    #[error("parse error: {0}")]
    Parse(String),
}

// ── Backend trait ─────────────────────────────────────────────────────────────

#[async_trait::async_trait]
pub trait LlmBackend: Send + Sync {
    async fn complete(
        &self,
        system:      &str,
        user:        &str,
        max_tokens:  u32,
        temperature: f32,
    ) -> Result<LlmResult, LlmError>;

    /// Optional streaming. Default: call `complete`, send as single chunk.
    async fn stream(
        &self,
        system:      &str,
        user:        &str,
        max_tokens:  u32,
        temperature: f32,
        tx:          tokio::sync::mpsc::Sender<String>,
    ) -> Result<LlmResult, LlmError> {
        let r = self.complete(system, user, max_tokens, temperature).await?;
        let _ = tx.send(r.output.clone()).await;
        Ok(r)
    }

    /// The outbound endpoint URL this backend reaches, if any — used by the WS3
    /// egress gate before dispatch. `None` (the default) means no outbound reach
    /// (e.g. an in-process / echo backend) and is never egress-gated.
    fn endpoint(&self) -> Option<&str> {
        None
    }
}

// ── Built-in backends ─────────────────────────────────────────────────────────

/// OpenAI-compatible REST API backend (Claude API, OpenAI, Mistral, Ollama).
/// Model is baked in at construction — not read from `PromptTemplate`.
///
/// `#[non_exhaustive]` since 3.0.0, so a field added later breaks no caller: outside this crate, start from
/// `OpenAiBackend::new(base_url, api_key, model)` and assign what differs (`docs/guide/deprecations.md` §266).
#[non_exhaustive]
pub struct OpenAiBackend {
    pub base_url: String,
    pub api_key:  String,
    pub model:    String,
    pub client:   reqwest::Client,
    /// The egress gate's credential bindings (post-360 plan row L). When set and `api_key` is a
    /// placeholder ([`credential_placeholder`](crate::config::credential_placeholder)), the request is
    /// sent through the gate, which attaches the binding's value only at the host it names; the
    /// backend never holds the secret. `None` = `api_key` is sent as written.
    pub credentials: Option<std::sync::Arc<crate::agent::egress_credentials::EgressCredentials>>,
}

impl std::fmt::Debug for OpenAiBackend {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let key = if crate::config::credential_placeholders_in(&self.api_key).is_empty() { "<redacted>" } else { self.api_key.as_str() };
        f.debug_struct("OpenAiBackend")
            .field("base_url", &self.base_url)
            .field("api_key", &key)
            .field("model", &self.model)
            .field("credentials", &self.credentials.is_some())
            .finish_non_exhaustive()
    }
}

impl OpenAiBackend {
    /// `model` at `base_url`, sending `api_key` as written, following no redirect. See
    /// [`with_egress`](Self::with_egress) and [`with_credentials`](Self::with_credentials).
    pub fn new(base_url: impl Into<String>, api_key: impl Into<String>, model: impl Into<String>) -> Self {
        Self {
            base_url: base_url.into(),
            api_key:  api_key.into(),
            model:    model.into(),
            // No policy known here, so no redirect is followed (realignment repairs R3): the call's
            // gate checks `base_url`, and a 307 would re-send the prompt wherever it pointed.
            // `with_egress` re-checks each hop against the node's policy instead.
            client:   crate::agent::egress_client::build_or_none(crate::agent::egress_client::without_redirects()),
            credentials: None,
        }
    }

    /// Send through the egress gate's credential bindings (post-360 plan row L): build the backend
    /// with a placeholder for `api_key` — `credential_placeholder("openai")` — and the gate attaches
    /// the binding's value, at its host only. The gate follows redirects under its own (the node's)
    /// egress policy. What `[[serve]]`'s `credential` does.
    ///
    /// **Which policy applies** (row L's review, finding 10): a request carrying a placeholder is sent
    /// by the gate, on the gate's client, under the egress policy the gate was built with — the node's,
    /// as `start()` read it. This backend's own [`with_egress`](Self::with_egress) client is not used on
    /// that path; it still sends a request with a literal key. Give both the node's policy (as
    /// `[[serve]]` does) and they are one policy.
    pub fn with_credentials(mut self, gate: std::sync::Arc<crate::agent::egress_credentials::EgressCredentials>) -> Self {
        self.credentials = Some(gate);
        self
    }

    /// Follow redirects, re-checking every hop against `egress` (realignment repairs R3). What a
    /// node registering a backend should call with its own policy.
    pub fn with_egress(mut self, egress: impl Into<crate::config::EgressPolicy>) -> Self {
        let egress = egress.into();
        self.client = crate::agent::egress_client::build_or_none(crate::agent::egress_client::with_policy(&egress));
        self
    }
}

#[async_trait::async_trait]
impl LlmBackend for OpenAiBackend {
    fn endpoint(&self) -> Option<&str> {
        Some(&self.base_url)
    }

    async fn complete(
        &self,
        system:      &str,
        user:        &str,
        max_tokens:  u32,
        temperature: f32,
    ) -> Result<LlmResult, LlmError> {
        let body = serde_json::json!({
            "model": self.model,
            "max_tokens": max_tokens,
            "temperature": temperature,
            "messages": [
                {"role": "system",  "content": system},
                {"role": "user",    "content": user},
            ]
        });
        let request = self.client
            .post(format!("{}/chat/completions", self.base_url.trim_end_matches('/')))
            .bearer_auth(&self.api_key)
            .json(&body);
        let names_binding = !crate::config::credential_placeholders_in(&self.api_key).is_empty();
        let resp = match (&self.credentials, names_binding) {
            (Some(gate), true) => {
                let request = request.build().map_err(|e| LlmError::Http(e.to_string()))?;
                gate.send(request).await.map_err(|e| LlmError::Http(e.to_string()))?
            }
            // A placeholder with no gate would send the binding's name as the bearer: refused, so a
            // missing attachment is a named error rather than an endpoint's 401.
            (None, true) => {
                return Err(LlmError::Http(
                    "api_key is a credential placeholder but no egress gate is attached (OpenAiBackend::with_credentials)".into(),
                ))
            }
            (_, false) => request.send().await.map_err(|e| LlmError::Http(e.to_string()))?,
        };

        if !resp.status().is_success() {
            let status = resp.status();
            let text = resp.text().await.unwrap_or_default();
            return Err(LlmError::Api(format!("{status}: {text}")));
        }

        let json: serde_json::Value = resp.json().await
            .map_err(|e| LlmError::Parse(e.to_string()))?;

        // ER24 (R20, D7): the bridge reports only what the provider gave. No choice, or a first choice whose
        // `content` is absent or null (a refusal reads this way), is an error — as `skillrunner`'s `NoChoices` and
        // `NoContent` —
        // never an empty answer. The provider's own empty string is its answer. Relaying a refusal as such is
        // D7's second PR.
        let Some(choice) = json["choices"].as_array().and_then(|c| c.first()) else {
            return Err(LlmError::Api("no choices in LLM response".into()));
        };
        let Some(output) = choice["message"]["content"].as_str().map(str::to_owned) else {
            let finish = choice["finish_reason"].as_str().unwrap_or("none");
            return Err(LlmError::Api(format!("the LLM response's first choice has no content (finish_reason: {finish})")));
        };
        let tokens_used = json["usage"]["total_tokens"]
            .as_u64()
            .unwrap_or(0) as u32;
        let model_used = json["model"]
            .as_str()
            .unwrap_or(&self.model)
            .to_owned();

        Ok(LlmResult { output, model_used, tokens_used })
    }
}

/// Test double — returns `"echo: {input}"` synchronously.
pub struct EchoBackend;

#[async_trait::async_trait]
impl LlmBackend for EchoBackend {
    async fn complete(
        &self,
        _system:     &str,
        user:        &str,
        _max_tokens: u32,
        _temperature: f32,
    ) -> Result<LlmResult, LlmError> {
        Ok(LlmResult {
            output:      format!("echo: {}", user),
            model_used:  "echo".into(),
            tokens_used: 0,
        })
    }
}

// ── Registry ──────────────────────────────────────────────────────────────────

/// Per-node registry mapping `"{ns}/{name}"` to an LLM backend.
/// `PromptTemplate` is NOT stored here — it is read fresh from KV on every invocation.
pub type LlmSkillRegistry = Arc<papaya::HashMap<String, Arc<dyn LlmBackend>>>;

// ── RPC payload types ─────────────────────────────────────────────────────────

#[derive(Debug, Deserialize)]
pub(crate) struct LlmInvokeRequest {
    pub prompt:  String,   // "{ns}/{name}"
    pub input:   String,
    pub context: HashMap<String, String>,
}

#[derive(Debug, Serialize)]
pub(crate) struct LlmInvokeResponse {
    pub output:      String,
    pub model_used:  String,
    pub tokens_used: u32,
}

#[derive(Debug, Serialize)]
pub(crate) struct LlmInvokeError {
    pub error:  String,
    pub detail: String,
}

/// What the door answers when the provider check refuses the call, or stops it: the door's own `{error, detail}`
/// with the check's structured `data` beside them. `error` is the stable reason every other door names
/// (`no_evaluator`, `action_denied`, `authority_not_established`, `at_capacity`, …), `detail` the sentence, `code`
/// the JSON-RPC code the MCP doors answer the same refusal with, and `data` what they carry (`data.reason`, and for
/// a `call:` mandate `data.detail = "call_mandate_not_established"` with its `data.cause`). A caller tells a refusal
/// from a backend failure by `data.reason` being there.
#[cfg(all(feature = "gateway", feature = "tls"))]
#[derive(Debug, Serialize)]
pub(crate) struct LlmInvokeRefusal<'a> {
    pub error:  &'a str,
    pub detail: &'a str,
    pub code:   i32,
    pub data:   &'a serde_json::Value,
}

/// Answer `req` with the provider check's refusal, in this door's shape.
#[cfg(all(feature = "gateway", feature = "tls"))]
fn refuse_llm_invoke(ctx: &Arc<TaskCtx>, req: &super::rpc::RpcRequest, refusal: &super::provider_enforcement::ProviderRefusal) {
    tracing::warn!(sender = %req.sender(), reason = %refusal.reason, "llm.invoke: refused by provider enforcement");
    let body = serde_json::to_vec(&LlmInvokeRefusal {
        error: &refusal.reason, detail: &refusal.message, code: refusal.code, data: &refusal.data,
    }).unwrap_or_default();
    rpc_respond_ctx(ctx, req, Bytes::from(body));
}

// ── Shared dispatch loop ──────────────────────────────────────────────────────

/// Spawns the single `llm.invoke` dispatch loop for this node.
/// Each invocation is handled in its own `tokio::spawn` so slow LLM calls
/// do not block the loop from receiving the next request.
pub(super) fn spawn_llm_dispatch_loop(
    ctx:      &Arc<TaskCtx>,
    registry: LlmSkillRegistry,
) {
    let ctx_clone = Arc::clone(ctx);
    let shutdown  = ctx.shutdown_tx.subscribe();
    let registry  = Arc::clone(&registry);
    // Registered here, not in the task: the skill is advertised before the task first runs, and an
    // `llm.invoke` delivered before a receiver exists is dropped (the `bulk_serve` window, CI run 42371240189).
    let rx = ctx.signal_handlers.register_with_capacity(Arc::from(signal_kind::LLM_INVOKE), 64);

    ctx.spawn_task(run_llm_dispatch(ctx_clone, registry, rx, shutdown));
}

async fn run_llm_dispatch(
    ctx:      Arc<TaskCtx>,
    registry: LlmSkillRegistry,
    mut rx:   tokio::sync::mpsc::Receiver<crate::signal::Signal>,
    mut shutdown: tokio::sync::watch::Receiver<bool>,
) {
    loop {
        tokio::select! {
            biased;
            _ = async { while !*shutdown.borrow() { if shutdown.changed().await.is_err() { return } } } => break,
            sig = rx.recv() => {
                let Some(sig) = sig else { break };
                let ctx      = Arc::clone(&ctx);
                let registry = Arc::clone(&registry);
                tokio::spawn(handle_llm_invoke(ctx, registry, sig));
            }
        }
    }
}

async fn handle_llm_invoke(
    ctx:      Arc<TaskCtx>,
    registry: LlmSkillRegistry,
    signal:   crate::signal::Signal,
) {
    use super::rpc::RpcRequest;
    let req = RpcRequest::from(signal);

    // Item 7 (review finding 3): the built-in provider verifies the caller context before it
    // touches a backend; a forged / unsigned / malformed / missing context is refused, never
    // stripped and executed.
    if let Err(e) = super::gateway_caller::verify_received(&ctx, &req) {
        // Post-360 row E: a replay is dropped unanswered (see `rpc_rx`).
        if e.unanswered() {
            tracing::warn!(sender = %req.sender(), "llm.invoke: dropped unanswered: {e}");
            return;
        }
        tracing::warn!(sender = %req.sender(), "llm.invoke: caller context refused: {e}");
        let err = serde_json::to_vec(&LlmInvokeError {
            error: "caller_context_refused".into(), detail: e.to_string(),
        }).unwrap_or_default();
        rpc_respond_ctx(&ctx, &req, Bytes::from(err));
        return;
    }

    // Closure plan C3, at this door (#781's review, F1): authority is decided here, as at every other door that
    // serves a protected kind, before the request is parsed, a backend looked up or a template read. Inert unless
    // provider enforcement or a cohort budget is on. The admission is held until this function returns, so the call
    // counts as in flight (C4) and its work stays registered (C10, I4) for as long as the backend runs.
    #[cfg(all(feature = "gateway", feature = "tls"))]
    let admission = {
        use super::provider_enforcement::{check, withdrawn, Checked};
        let checked = match check(&ctx, &req, true, super::provider_enforcement::Door::LlmInvoke).await {
            Checked::Done(checked) => checked,
            // A seat claim still settling (K2): this call has a task of its own, so it waits here and stalls no
            // other; a node shutting down answers it rather than leaving it to time out.
            Checked::Waiting(waiting) => {
                let mut shutdown = ctx.shutdown_tx.subscribe();
                tokio::select! { biased;
                    _ = shutdown.wait_for(|v| *v) => Err(withdrawn()),
                    checked = waiting => checked,
                }
            }
        };
        match checked {
            Ok(admission) => admission,
            Err(refusal) => {
                refuse_llm_invoke(&ctx, &req, &refusal);
                return;
            }
        }
    };

    // Parse request
    let invoke_req: LlmInvokeRequest = match serde_json::from_slice(&req.payload()) {
        Ok(r)  => r,
        Err(e) => {
            let err = serde_json::to_vec(&LlmInvokeError {
                error: "parse_error".into(), detail: e.to_string(),
            }).unwrap_or_default();
            rpc_respond_ctx(&ctx, &req, Bytes::from(err));
            return;
        }
    };

    let skill_id = &invoke_req.prompt;

    // Look up backend
    let backend = match registry.pin().get(skill_id.as_str()) {
        Some(b) => Arc::clone(b),
        None => {
            let err = serde_json::to_vec(&LlmInvokeError {
                error: "skill_not_found".into(),
                detail: format!("no backend registered for {}", skill_id),
            }).unwrap_or_default();
            rpc_respond_ctx(&ctx, &req, Bytes::from(err));
            return;
        }
    };

    // WS3 egress gate: an LLM-backend call is an outbound reach the node chooses.
    if let Some(url) = backend.endpoint()
        && !ctx.config.egress.permits_url(url)
    {
        tracing::warn!(url = %url, skill = %skill_id, "llm backend call blocked by egress policy");
        let err = serde_json::to_vec(&LlmInvokeError {
            error: "egress_denied".into(),
            detail: format!("egress policy denies the LLM endpoint for skill {skill_id}"),
        }).unwrap_or_default();
        rpc_respond_ctx(&ctx, &req, Bytes::from(err));
        return;
    }

    // Read template fresh from KV. `skill_id` is the registry's "ns/name" (registration refuses any other
    // shape); built through the one key builder all the same.
    let Some(kv_key) = skill_id.split_once('/').and_then(|(ns, name)| super::helpers::prompt_kv_key(ns, name)) else {
        let err = serde_json::to_vec(&LlmInvokeError {
            error: "invalid_prompt_name".into(),
            detail: format!("{skill_id} is not a prompt skill name"),
        }).unwrap_or_default();
        rpc_respond_ctx(&ctx, &req, Bytes::from(err));
        return;
    };
    let template_bytes = ctx.kv_state.store.pin().get(kv_key.as_str())
        .and_then(|e| e.data.clone());
    let template_bytes = match template_bytes {
        Some(b) => b,
        None => {
            let err = serde_json::to_vec(&LlmInvokeError {
                error: "template_not_found".into(),
                detail: format!("no KV entry at prompts/{}", skill_id),
            }).unwrap_or_default();
            rpc_respond_ctx(&ctx, &req, Bytes::from(err));
            return;
        }
    };
    let template: PromptTemplate = match serde_json::from_slice(&template_bytes) {
        Ok(t)  => t,
        Err(e) => {
            let err = serde_json::to_vec(&LlmInvokeError {
                error: "template_decode_error".into(), detail: e.to_string(),
            }).unwrap_or_default();
            rpc_respond_ctx(&ctx, &req, Bytes::from(err));
            return;
        }
    };

    // Render
    let node_id_str = ctx.node_id.to_string();
    let rendered_system = match render_template(
        &template.system, skill_id, &node_id_str, &invoke_req.input, &invoke_req.context,
    ) {
        Ok(s)  => s,
        Err(e) => {
            let err = serde_json::to_vec(&LlmInvokeError {
                error: "render_error".into(), detail: e.to_string(),
            }).unwrap_or_default();
            rpc_respond_ctx(&ctx, &req, Bytes::from(err));
            return;
        }
    };
    let rendered_user = match render_template(
        &template.user_template, skill_id, &node_id_str, &invoke_req.input, &invoke_req.context,
    ) {
        Ok(s)  => s,
        Err(e) => {
            let err = serde_json::to_vec(&LlmInvokeError {
                error: "render_error".into(), detail: e.to_string(),
            }).unwrap_or_default();
            rpc_respond_ctx(&ctx, &req, Bytes::from(err));
            return;
        }
    };

    // Call backend — raced against the call's authority (C10, I4): if the caller's mandate lapses or the call is
    // cancelled (its `call:` term revoked) while the backend runs, the backend's future is dropped and the call
    // answers that it was stopped. Dropping the future ends this node's part: `OpenAiBackend`'s request is abandoned
    // and its connection closed, and no output reaches the caller. What it cannot do is stop work the endpoint has
    // already begun (a model may finish generating, and bill for it), or a task a custom backend spawned for itself.
    #[cfg(all(feature = "gateway", feature = "tls"))]
    let completed = tokio::select! {
        result = backend.complete(&rendered_system, &rendered_user, template.max_tokens, template.temperature) => result,
        _ = admission.lapsed() => {
            warn!("llm.invoke for {}: stopped, the call's authority lapsed while the backend ran", skill_id);
            let err = serde_json::to_vec(&LlmInvokeRefusal {
                error: "cancelled",
                detail: "cancelled: the call's authority lapsed while it ran",
                code: -32603,
                data: &serde_json::json!({ "reason": "cancelled" }),
            }).unwrap_or_default();
            rpc_respond_ctx(&ctx, &req, Bytes::from(err));
            return;
        }
    };
    #[cfg(not(all(feature = "gateway", feature = "tls")))]
    let completed = backend.complete(&rendered_system, &rendered_user, template.max_tokens, template.temperature).await;
    match completed {
        Ok(result) => {
            let resp = serde_json::to_vec(&LlmInvokeResponse {
                output:      result.output,
                model_used:  result.model_used,
                tokens_used: result.tokens_used,
            }).unwrap_or_default();
            rpc_respond_ctx(&ctx, &req, Bytes::from(resp));
        }
        Err(e) => {
            warn!("llm.invoke backend error for {}: {}", skill_id, e);
            let err = serde_json::to_vec(&LlmInvokeError {
                error: "llm_error".into(), detail: e.to_string(),
            }).unwrap_or_default();
            rpc_respond_ctx(&ctx, &req, Bytes::from(err));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn echo_backend_complete() {
        let b = EchoBackend;
        let r = b.complete("sys", "hello world", 100, 0.0).await.unwrap();
        assert_eq!(r.output, "echo: hello world");
        assert_eq!(r.model_used, "echo");
        assert_eq!(r.tokens_used, 0);
    }

    /// **The dispatch loop's `llm.invoke` receiver exists when `register_prompt_skill` returns.** It
    /// was registered inside the task the call spawned, after the skill's advertisement was under way,
    /// so an `llm.invoke` delivered before that task first ran found no receiver and was dropped — the
    /// caller's only answer its timeout. The `bulk_serve` window (CI run 42371240189) at another door. A current-thread
    /// runtime makes it certain: nothing spawned runs before this test's next await. The probe is
    /// `register_client`, which a node refuses (`None`) exactly when an in-process receiver serves the kind.
    #[tokio::test(flavor = "current_thread")]
    async fn the_llm_invoke_receiver_exists_when_a_prompt_skill_is_registered() {
        let port = crate::test_util::alloc_port();
        let mut cfg = crate::GossipConfig::default();
        cfg.bind_port = port;
        let agent = Arc::new(crate::GossipAgent::new(crate::NodeId::new("127.0.0.1", port).unwrap(), cfg));
        agent.start().await.unwrap();
        let _skill = agent.llm().register_prompt_skill("ns", "echo", PromptTemplate {
            system: "".into(), user_template: "{{input}}".into(), max_tokens: 32, temperature: 0.0, metadata: Default::default(),
        }, Arc::new(EchoBackend)).await.unwrap();
        let probe = agent.task_ctx.signal_handlers.register_client(Arc::from(signal_kind::LLM_INVOKE), 1);
        assert!(probe.is_none(), "an in-process llm.invoke receiver is registered when registration returns");
        agent.shutdown().await;
    }

    /// **The `llm.invoke` receiver exists before the skill is advertised.** The advertisement is
    /// handed to a task that may run on another worker at once, and a peer that resolves it can call
    /// before `register_prompt_skill` returns. Registration advertised first and registered the
    /// receiver after, so such a call found none and was dropped. The hook runs at the moment the
    /// ad is handed off and probes with `register_client` (refused exactly when an in-process
    /// receiver serves the kind).
    #[tokio::test(flavor = "current_thread")]
    async fn the_llm_invoke_receiver_exists_before_the_skill_is_advertised() {
        let port = crate::test_util::alloc_port();
        let id = crate::NodeId::new("127.0.0.1", port).unwrap();
        let mut cfg = crate::GossipConfig::default();
        cfg.bind_port = port;
        let agent = Arc::new(crate::GossipAgent::new(id.clone(), cfg));
        agent.start().await.unwrap();
        let seen = Arc::new(std::sync::Mutex::new(Vec::<bool>::new()));
        let record = Arc::clone(&seen);
        crate::agent::capability_handle::on_advertise::set(&id, Arc::new(move |ctx| {
            let served = ctx.signal_handlers.register_client(Arc::from(signal_kind::LLM_INVOKE), 1).is_none();
            record.lock().unwrap().push(served);
        }));
        let _skill = agent.llm().register_prompt_skill("ns", "first", PromptTemplate {
            system: "".into(), user_template: "{{input}}".into(), max_tokens: 32, temperature: 0.0, metadata: Default::default(),
        }, Arc::new(EchoBackend)).await.unwrap();
        crate::agent::capability_handle::on_advertise::clear(&id);
        assert_eq!(*seen.lock().unwrap(), vec![true], "the skill is advertised once, with its receiver already registered");
        agent.shutdown().await;
    }

    #[test]
    fn echo_backend_no_model_param() {
        // Compile-time: LlmBackend::complete takes no `model` argument.
        // The signature below must compile without a model parameter.
        fn assert_sig<B: LlmBackend>(_b: B) {}
        assert_sig(EchoBackend);
    }

    #[test]
    fn backend_endpoint_drives_the_egress_gate() {
        // OpenAiBackend exposes its outbound URL (egress-gated); EchoBackend has
        // no outbound reach (never gated). The gate itself is EgressPolicy.
        let oa = OpenAiBackend::new("https://api.blocked.example/v1", "k", "m");
        assert_eq!(oa.endpoint(), Some("https://api.blocked.example/v1"));
        assert_eq!(EchoBackend.endpoint(), None);

        let mut policy = crate::config::EgressPolicy::default();
        policy.allow_hosts = vec!["api.allowed.example".into()];
        // The dispatch gate denies a backend whose endpoint host isn't allowed…
        assert!(!policy.permits_url(oa.endpoint().unwrap()));
        // …and an endpoint-less backend is never gated (None → skip the check).
        assert!(EchoBackend.endpoint().is_none());
        // An allowed endpoint passes.
        let ok = OpenAiBackend::new("https://api.allowed.example/v1", "k", "m");
        assert!(policy.permits_url(ok.endpoint().unwrap()));
    }
    /// **Realignment repairs R3 (F03's LLM row).** A backend built without the node's egress
    /// policy follows **no** redirects: the call's gate checks `base_url`, and a 307 would re-send
    /// the prompt to wherever the endpoint pointed. Before R3 the default client followed ten.
    #[tokio::test]
    async fn an_llm_backend_without_a_policy_follows_no_redirect() {
        use crate::test_util::{spawn_counting_listener, spawn_redirector};
        use std::sync::atomic::Ordering;
        const CHAT_OK: &str = r#"{"choices":[{"message":{"content":"x"}}],"usage":{"total_tokens":1},"model":"m"}"#;
        let (denied, hits) = spawn_counting_listener(CHAT_OK).await;
        let hop = spawn_redirector(307, format!("http://127.0.0.1:{denied}/chat/completions")).await;
        let b = OpenAiBackend::new(format!("http://localhost:{hop}"), "k", "m");
        let r = b.complete("sys", "the prompt", 8, 0.0).await;
        assert!(r.is_err(), "a redirect is not followed: {r:?}");
        assert_eq!(hits.load(Ordering::SeqCst), 0, "the prompt never reaches the redirect target");
    }

    /// ER24 (R20, decision D7's first PR): **a completion with no content is an error, not `Ok("")`**, as
    /// `skillrunner`'s `NoChoices` and `NoContent` are. No choice at all, and a first choice whose `content` is null (a
    /// provider's refusal reads this way: `refusal` beside a null `content`) are both `Err`; the provider's own
    /// empty string is its answer and stays `Ok`. Seen failing first: both answered `Ok("")`.
    #[tokio::test]
    async fn a_completion_with_no_content_is_an_error_not_an_empty_answer() {
        use crate::test_util::spawn_counting_listener;
        for (case, body) in [
            ("no choice", r#"{"choices":[],"usage":{"total_tokens":1},"model":"m"}"#),
            ("no choices field", r#"{"usage":{"total_tokens":1},"model":"m"}"#),
            ("null content (a refusal)", r#"{"choices":[{"message":{"content":null,"refusal":"I can't help with that"},"finish_reason":"stop"}],"model":"m"}"#),
        ] {
            let (port, _hits) = spawn_counting_listener(body).await;
            let b = OpenAiBackend::new(format!("http://127.0.0.1:{port}"), "k", "m");
            let r = b.complete("sys", "p", 8, 0.0).await;
            assert!(r.is_err(), "{case}: an answer the provider did not give: {:?}", r.map(|r| r.output));
        }
        let (port, _hits) = spawn_counting_listener(r#"{"choices":[{"message":{"content":""}}],"model":"m"}"#).await;
        let b = OpenAiBackend::new(format!("http://127.0.0.1:{port}"), "k", "m");
        assert_eq!(b.complete("sys", "p", 8, 0.0).await.expect("the provider's own empty answer").output, "");
    }

    /// ER24 (R20): **neither LLM door reports an output the provider did not give.** A provider that answers
    /// `llm.invoke` with no `output` (an older or a foreign one) is an upstream failure at both doors:
    /// `/gateway/llm/call` answers `502 no_output`, `/gateway/llm/stream` its error event. Seen failing first:
    /// the stream sent `done` with an empty output, and the call `200` with `output: null`.
    #[cfg(feature = "gateway")]
    #[tokio::test]
    async fn neither_llm_door_invents_an_output_the_provider_did_not_give() {
        let (port, http_port) = (crate::test_util::alloc_port(), crate::test_util::alloc_port());
        let mut cfg = crate::GossipConfig::default();
        cfg.bind_port = port;
        cfg.http_port = Some(http_port);
        let a = Arc::new(crate::GossipAgent::new(crate::NodeId::new("127.0.0.1", port).unwrap(), cfg));
        a.start().await.unwrap();
        // A provider of `demo/raw` that answers without an output.
        let mut rx = a.service().rpc_rx(signal_kind::LLM_INVOKE);
        let responder = Arc::clone(&a);
        tokio::spawn(async move {
            while let Some(req) = rx.recv().await {
                responder.service().rpc_respond(&req, Bytes::from_static(br#"{"model_used":"m","tokens_used":0}"#));
            }
        });
        let _cap = a.capabilities().advertise_capability(crate::Capability::new("demo", "raw"), std::time::Duration::from_secs(30));
        crate::agent::capability_ops::until_advertised(&a.task_ctx, "demo", "raw").await;
        let client = reqwest::Client::new();
        let body = serde_json::json!({"ns": "demo", "name": "raw", "input": "hi"});
        let call = client.post(format!("http://127.0.0.1:{http_port}/gateway/llm/call")).json(&body).send().await.unwrap();
        let status = call.status().as_u16();
        let call_body: serde_json::Value = call.json().await.unwrap_or_default();
        let stream = client.post(format!("http://127.0.0.1:{http_port}/gateway/llm/stream")).json(&body).send().await.unwrap().text().await.unwrap();
        a.shutdown().await;
        assert_eq!((status, call_body["error"].as_str()), (502, Some("no_output")), "/gateway/llm/call: {call_body}");
        assert!(stream.contains("no_output") && !stream.contains("\"done\""), "/gateway/llm/stream: {stream}");
    }

    /// With the node's policy (`with_egress`) an allowed redirect is followed — the plant — and a
    /// denied one reaches its target zero times.
    #[tokio::test]
    async fn an_llm_backend_with_a_policy_rechecks_every_redirect_hop() {
        use crate::test_util::{spawn_counting_listener, spawn_redirector};
        use std::sync::atomic::Ordering;
        const CHAT_OK: &str = r#"{"choices":[{"message":{"content":"x"}}],"usage":{"total_tokens":1},"model":"m"}"#;
        let (target, reached) = spawn_counting_listener(CHAT_OK).await;
        let hop = spawn_redirector(307, format!("http://127.0.0.1:{target}/chat/completions")).await;
        let mut both = crate::config::EgressPolicy::default();
        both.allow_hosts = vec!["localhost".into(), "127.0.0.1".into()];
        let b = OpenAiBackend::new(format!("http://localhost:{hop}"), "k", "m").with_egress(&both);
        assert!(b.complete("sys", "p", 8, 0.0).await.is_ok(), "an allowed redirect is followed");
        assert!(reached.load(Ordering::SeqCst) > 0);

        let (denied, hits) = spawn_counting_listener(CHAT_OK).await;
        let hop = spawn_redirector(307, format!("http://127.0.0.1:{denied}/chat/completions")).await;
        let mut one = crate::config::EgressPolicy::default();
        one.allow_hosts = vec!["localhost".into()];
        let b = OpenAiBackend::new(format!("http://localhost:{hop}"), "k", "m").with_egress(&one);
        assert!(b.complete("sys", "p", 8, 0.0).await.is_err());
        assert_eq!(hits.load(Ordering::SeqCst), 0, "a denied hop is refused before it connects");
    }
}
