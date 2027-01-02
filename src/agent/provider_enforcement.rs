//! **Authority where the work happens** (Boundary H closure plan C3).
//!
//! # The gap this closes
//!
//! A provider checked **who** was calling and then ran the call. Whether the caller **may** was
//! decided only at the gateway, in `ae_preflight`, so any path that reached a provider without
//! passing through a gateway skipped the decision: a member calling `rpc_call` directly, or a door
//! nobody had found yet. Revoking an agent's mandate stopped it at the gateway and nowhere else.
//!
//! # What this does
//!
//! With [`GossipAgent::with_provider_enforcement`](crate::GossipAgent::with_provider_enforcement)
//! on, every **protected** RPC this node receives runs the gateway's own preflight, as the
//! enforcement point [`ENFORCEMENT_POINT_PROVIDER`], before any handler sees it. The node's action
//! evaluator decides; a presented mandate is verified by the node's own `ExecutionAuthority`, never
//! taken from a gateway (Boundary H's adversary is a colluding population of members, and a
//! gateway is a member); the decision goes to the node's evidence journal.
//!
//! # Deriving what the call is
//!
//! The preflight needs the operation, the resource and the arguments, derived as the gateway
//! derives them, so the policy and the possession proof mean the same thing at both doors:
//!
//! | Kind | Operation | Resource | Arguments |
//! |---|---|---|---|
//! | `mcp.invoke` | `tools/call` | `tool:{name}@{self}`, from the payload | the call's `arguments` |
//! | `skill.invoke` | `skill.invoke` | the envelope's claim, confirmed as `skill:{ns}/{name}@{self}` for a capability this node advertises | `{"text": payload}` |
//! | `llm.invoke` | `llm.invoke` | `prompt:{ns}/{name}@{self}`, from the payload's `prompt` | `{"input": …, "context": …}`, from the payload |
//! | `cap.invoke/tool/{name}` | `tools/call` | `tool:{name}@{self}`, from the kind | the payload as JSON; `{"payload_b64": …}` if it is not JSON |
//! | `cap.invoke/{ns}/{name}`, any other namespace | `cap.invoke` | `cap:{ns}/{name}@{self}`, from the kind | the same |
//! | any other protected kind | the kind | the envelope's claim, confirmed as `…@{self}` | `{"payload_b64": base64(payload)}` |
//!
//! A claim that names another node, or a skill this node does not serve, is refused: a mandate for
//! one resource does not admit a call routed to another. For `mcp.invoke` and `llm.invoke` the payload names what
//! runs, so the resource is read from it and the envelope's claim is not consulted: a call is decided on the tool or
//! the prompt skill it would run, whatever it claims, and a member's own call — which carries no claim — is decided
//! like any other. The `llm.invoke` row is what `/gateway/llm/call`, `/gateway/llm/stream` and `mycelium-reason`'s
//! router decide on at their own doors.
//!
//! **A hosted capability's kind** (`cap.invoke/{ns}/{name}`, the wasm host's serve kind) is protected work here
//! since 2026-11-14 ([`protected_here`]), and the **kind** names what runs, so the claim is not consulted for it
//! either. A `tool/{name}` component is also the MCP tool `{name}` (the host's bridge), so it is decided as that
//! tool — the operation, the resource and the arguments the MCP tool loop decides — and one rule, and one mandate's
//! arguments digest, cover both doors. Any other namespace is decided under the one operation `cap.invoke`. A
//! payload that is not JSON is carried as `{"payload_b64": …}`.
//!
//! **Decided is handed.** The MCP tool loop hands its handler the value this module decided on
//! (`mcp::decided_arguments`: the call's `arguments`, `{}` when it has none). The direct door's receiver is handed
//! the payload's **bytes**, and the decision is on their parse, so a JSON payload that repeats an object key is
//! refused `malformed_call` ([`repeats_a_key`]) rather than decided on the last value and read by a guest as the
//! first. What an arguments digest still does not tell apart there: a JSON payload of exactly the shape
//! `{"payload_b64": …}` and the bytes it encodes; and, by design, JSON texts RFC 8785 writes alike (`1`, `1.0`,
//! `1e0`; two key orders; two decimals that round to one double, `0.1` and `0.1000000000000000055`). The payload
//! carries no causal fields ([`causal_meta`]): such a call is read as a root.
//!
//! **The bridge's own call is not a second door.** The host's MCP tool handler, which runs only after the MCP tool
//! loop has decided the call as its client, hands the admitted arguments to the component's serve loop over a
//! channel inside the process (`mycelium-wasm-host`'s `serve_loop`). It makes no RPC to this node, so nothing here
//! exempts "a call from this node": a frame that names this node as its sender is a member's frame, decided as
//! `node:{self}` (a signal's `sender` is not authenticated by the connection it arrives on).
//!
//! # The doors that call it, and the two that do not
//!
//! The node serves protected work through five receivers, and each calls [`check`]: `rpc_rx` (`rpc.rs`), the MCP
//! tool loop and the bridged MCP loop (`mcp.rs`), the SDK serve stream (`http/mesh.rs`), and the built-in
//! `llm.invoke` provider (`llm.rs` — until #781's review found it, F1, it verified the caller and ran). Each names
//! itself ([`Door`]); a call under a **cancellable** rule is refused (`door_cannot_stop`) at a door that cannot stop
//! it once it runs — the bridged MCP loop, the SDK serve stream to a subscriber that has not declared `stops_on_cancel`,
//! a tool registered with `register_mcp_tool_unstoppable` (the wasm host's bridge), and a hosted capability's kind
//! through `rpc_rx` (the maintainer's decision of 2026-11-15). At the bridged loop and the SDK stream the node makes
//! its **own** stop of a call admitted under any rule (I4's PR 3b, the maintainer's decision (C) of 2026-11-16): it
//! stops waiting, answers `cancelled`, tells the other agent and discards its late reply ([`Admission::stop_asked`];
//! `mcp::forward_bridged`, `http::served_call`) — and records the stop confirmed only on a declared SDK subscriber's
//! own confirmation.
//!
//! **That is not every receiver** (#785's review; each a *not built* row on `docs/operations/what-is-proven.md`):
//!
//! 1. `bulk_serve` runs its handler with no caller context and never calls this, whatever the ticket's inner kind —
//!    a hosted capability's included, where an application serves one over bulk (the wasm host does not);
//! 2. an application's raw receiver (`mesh().signal_rx` + `RpcRequest::from`) has no public way to call it.
//!
//! The third the review found — a hosted capability's kind reaching `rpc_rx`, where this function returned at once
//! because the kind was not protected — is closed (2026-11-14): see the derivation above.
//!
//! # Cohort budgets (closure plan C4)
//!
//! With [`GossipAgent::with_cohort_budget`](crate::GossipAgent::with_cohort_budget), a protected call
//! the node admits also takes a place in H6's [`CohortBudget`](crate::knowledge::cohort_budget::CohortBudget)
//! for every cohort its **verified** principal belongs to, in this node's own
//! [`CohortView`](crate::knowledge::cohort::CohortView). The place is held by the [`Admission`] for as
//! long as the call is in flight: across the handler in the MCP loops, for the request's lifetime
//! through `rpc_rx`, and until `/gateway/rpc/respond` for the SDK serve stream. A full pool refuses
//! the call `AtCapacity` (JSON-RPC `-32004`, as the federation edge does), and nothing runs.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, RwLock};

use base64::Engine as _;
use serde_json::{json, Value};

use super::gateway_caller::{self, ResolvedPrincipal};
use super::rpc::RpcRequest;
use super::TaskCtx;
use crate::knowledge::cohort::{CohortOffer, CohortView, SignedCohortDeclaration};
use crate::knowledge::cohort_budget::{CohortBudget, CohortSlot};
use crate::knowledge::issuer::{MemberKeySource, SharedExternalIssuers};
#[cfg(test)]
use crate::knowledge::issuer::TrustedExternalIssuers;
use crate::knowledge::IssuerId;

/// What an admitted protected call holds while it is in flight: its cohort-budget places, if a
/// budget is attached. Dropping it releases them.
#[derive(Default)]
pub(crate) struct Admission {
    _slot: Option<CohortSlot>,
    /// Closure plan C10: the running work, when the call acts under an established mandate. The
    /// authority's sweep cancels it when the mandate lapses; dropping it ends the work.
    work: Option<super::gateway_authority::WorkGuard>,
    /// Identity-and-lifecycle I4 (N4): the same call's second registration, under its gateway's `call:` mandate —
    /// what a cancel stops. A call under a client's grant and a `call:` mandate holds both; when the handler's
    /// future drops, both drop, and only a cancelled one writes a stop record.
    call_work: Option<super::gateway_authority::WorkGuard>,
    /// The receiver this call was handed to declared that it stops on a lapse — an `rpc_rx` receiver
    /// (`RpcRequestRx::stops_when_authority_lapses`) or an SDK subscriber on `rpc/serve` (`stops_on_cancel`): its
    /// answers are assessed ([`assess_answer`], [`answered_late`]).
    pub(crate) promised_stop: bool,
}

impl Admission {
    /// When the authority first asked this call's work to stop, under either registration — `None` while it has
    /// not (`WorkGuard::stop_requested_ms`).
    pub(crate) fn stop_requested_ms(&self) -> Option<u64> {
        [&self.work, &self.call_work].into_iter().flatten().filter_map(|g| g.stop_requested_ms()).min()
    }

    /// Does this admission hold anything a later answer must release — a cohort place or a running-work registration?
    pub(crate) fn holds_anything(&self) -> bool {
        self._slot.is_some() || self.work.is_some() || self.call_work.is_some()
    }

    /// **Take this call's cohort place out of the admission** (the maintainer's decision of 2026-11-17, M4): a call
    /// holds one place however many serve streams it reaches, so the place is kept with the call
    /// (`http::served_call`), not with each stream's admission.
    pub(crate) fn take_place(&mut self) -> Option<CohortSlot> {
        self._slot.take()
    }

    /// Has the authority already asked this call's work to stop, under either registration?
    pub(crate) fn is_lapsed(&self) -> bool {
        [&self.work, &self.call_work].into_iter().flatten().any(|g| g.is_cancelled())
    }

    /// **Resolves when the authority asks this call's work to stop**, as [`lapsed`](Self::lapsed) does, but records
    /// no acknowledgement: for the node's own stop at a door where another agent does the work (identity-and-lifecycle
    /// I4, PR 3b — the bridged MCP loop, the SDK serve stream). The node stops waiting; that is not the work's
    /// acknowledgement. Never resolves for a call registered under neither.
    pub(crate) async fn stop_asked(&self) {
        match (&self.work, &self.call_work) {
            (Some(a), Some(b)) => tokio::select! { _ = a.stop_asked() => {}, _ = b.stop_asked() => {} },
            (Some(g), None) | (None, Some(g)) => g.stop_asked().await,
            (None, None) => std::future::pending().await,
        }
    }

    /// **Release this admission as a stop the node saw complete** (#806's review, L7): the call was never handed to the
    /// agent that would have done it — cancelled while it waited in the SDK stream's queue — so the end is the node's
    /// own, confirmed, whether or not that agent declared it stops.
    pub(crate) fn release_confirmed_by_node(self) {
        let Admission { _slot, work, call_work, .. } = self;
        drop(work.map(super::gateway_authority::WorkGuard::confirmed_by_node));
        drop(call_work.map(super::gateway_authority::WorkGuard::confirmed_by_node));
        drop(_slot);
    }

    /// **Release this admission as a stop the node cannot confirm** (identity-and-lifecycle I4, PR 3b): whatever its
    /// door promised, the registration's end is recorded with no confirmation — the agent doing the work did not say
    /// it stopped. A guard that was never cancelled writes no stop record either way.
    pub(crate) fn release_unconfirmed(self) {
        let Admission { _slot, work, call_work, .. } = self;
        drop(work.map(super::gateway_authority::WorkGuard::unconfirmed));
        drop(call_work.map(super::gateway_authority::WorkGuard::unconfirmed));
        drop(_slot);
    }

    /// **Resolves when the authority cancels this call's work** — under either registration: the caller's mandate
    /// lapsed, or the call was cancelled (its `call:` term revoked). Never resolves for a call registered under
    /// neither. Awaiting it records that the work acknowledged the cancellation.
    pub(crate) async fn lapsed(&self) {
        match (&self.work, &self.call_work) {
            (Some(a), Some(b)) => tokio::select! { _ = a.cancelled() => {}, _ = b.cancelled() => {} },
            (Some(g), None) | (None, Some(g)) => g.cancelled().await,
            (None, None) => std::future::pending().await,
        }
    }
}

/// **Run a handler under its admission** (closure plan C10): if the call acts under a mandate and
/// the authority cancels it while it runs, the handler's future is dropped (a confirmed stop) and
/// the call answers that its authority lapsed.
pub(crate) async fn run<F>(admission: &Admission, handler: F) -> Result<Value, String>
where
    F: std::future::Future<Output = Result<Value, String>>,
{
    tokio::select! {
        result = handler => result,
        _ = admission.lapsed() => Err("cancelled: the call's authority lapsed while it ran".to_string()),
    }
}

/// Longest an SDK-served call may hold its places without a reply: the gateway's own RPC ceiling. Past it the node
/// releases what the call holds (`http::served_call`), as a stop it cannot confirm if the call was cancelled.
pub(crate) const PARKED_TTL_MS: u64 = 300_000;

/// H6's cohort budget at this provider (closure plan C4), attached with `with_cohort_budget`.
pub(crate) struct ProviderBudget {
    budget: Arc<CohortBudget>,
    /// Lock-order row 45: read to place a caller (µs), written to offer a declaration. The budget's
    /// own `in_flight` lock (row 42) is taken **under** a read of this one, never the reverse.
    view: RwLock<CohortView>,
    /// Shared (identity-and-lifecycle I1). Not fed client keys: a cohort's authorities are the operator's.
    external: SharedExternalIssuers,
    refusals: AtomicU64,
}

impl ProviderBudget {
    pub(crate) fn new(budget: Arc<CohortBudget>, view: CohortView, external: impl Into<SharedExternalIssuers>) -> Self {
        Self {
            budget,
            view: RwLock::new(view),
            external: external.into(),
            refusals: AtomicU64::new(0),
        }
    }

    /// Offer a signed cohort declaration to this provider's view.
    pub(crate) fn offer(&self, signed: &SignedCohortDeclaration, fleet: Option<mycelium_core::sig::FleetId>, members: &impl MemberKeySource) -> CohortOffer {
        // A snapshot before the view's lock: the shared set's lock is never held with another (lock-order row 77).
        let external = self.external.read().clone();
        self.view.write().unwrap_or_else(|e| e.into_inner()).offer(signed, fleet, members, &external)
    }

    /// Calls refused for want of room since the budget was attached.
    pub(crate) fn refusals(&self) -> u64 {
        self.refusals.load(Ordering::Relaxed)
    }

    fn admit(&self, principal: &str, now_ms: u64) -> Result<CohortSlot, ProviderRefusal> {
        // A principal that is not a valid issuer id can belong to no declared cohort: it shares the
        // undeclared pool, like any unplaced caller.
        let issuer = IssuerId::new(principal).unwrap_or_else(|| IssuerId::new("undeclared:invalid-principal").expect("valid"));
        let view = self.view.read().unwrap_or_else(|e| e.into_inner());
        self.budget.admit(&issuer, &view, now_ms).map_err(|refusal| {
            self.refusals.fetch_add(1, Ordering::Relaxed);
            #[cfg(feature = "metrics")]
            metrics::counter!("mycelium_provider_cohort_refusals_total").increment(1);
            ProviderRefusal {
                reason: "at_capacity".into(),
                message: format!("{refusal}"),
                code: -32004,
                data: json!({ "reason": "at_capacity", "detail": refusal.to_string() }),
            }
        })
    }
}

/// The refusal of a call the SDK serve stream would have to watch while the gateway already watches as many as it
/// keeps (`http::served_call`, identity-and-lifecycle I4, PR 3b): answered before streaming, so no call is streamed
/// that its cancel could not reach.
pub(crate) fn served_calls_full() -> ProviderRefusal {
    ProviderRefusal {
        reason: "at_capacity".into(),
        message: "at capacity: this gateway holds as many streamed calls as it keeps; nothing was streamed (served_calls_full)".into(),
        code: -32004,
        data: json!({ "reason": "at_capacity", "detail": "served_calls_full" }),
    }
}

/// The enforcement point a provider's decisions are recorded under.
pub(crate) const ENFORCEMENT_POINT_PROVIDER: &str = "provider";

/// Why a provider refused a protected call. Every field is safe to return to the caller.
#[derive(Clone, Debug)]
pub(crate) struct ProviderRefusal {
    /// A stable machine-readable reason.
    pub(crate) reason: String,
    /// A human-readable sentence.
    pub(crate) message: String,
    /// The JSON-RPC error code, for MCP replies.
    pub(crate) code: i32,
    /// The structured error data (the preflight's, when it decided).
    pub(crate) data: Value,
}

impl ProviderRefusal {
    fn local(reason: &str, message: String) -> Self {
        Self { reason: reason.to_string(), message, code: -32010, data: json!({ "reason": reason }) }
    }

    /// The reply body for a plain RPC receiver: `{"error", "reason", "data"}`.
    pub(crate) fn rpc_body(&self) -> Vec<u8> {
        json!({ "error": self.message, "reason": self.reason, "data": self.data }).to_string().into_bytes()
    }

    /// The reply body for an MCP tool call: a JSON-RPC error.
    pub(crate) fn jsonrpc_body(&self, id: &Value) -> Vec<u8> {
        json!({ "jsonrpc": "2.0", "id": id,
                "error": { "code": self.code, "message": self.message, "data": self.data } })
            .to_string()
            .into_bytes()
    }
}

/// A provider check still deciding: a seat claim in a fleet-consensus counter (post-360 row K2), which may wait on a
/// consensus round.
pub(crate) type WaitingCheck =
    std::pin::Pin<Box<dyn std::future::Future<Output = Result<Admission, ProviderRefusal>> + Send + 'static>>;

/// What [`check`] came to: decided now, or a check that must still settle a seat claim.
pub(crate) enum Checked {
    /// Decided.
    Done(Result<Admission, ProviderRefusal>),
    /// The policy permitted the call on a fleet-consensus counter, and its seat is still to be claimed: settle it
    /// beside the serve loop ([`DeferredChecks`]), so one claim does not stall the requests behind it.
    Waiting(WaitingCheck),
}

/// **May this node run `req` now?** An empty admission for anything that is not protected work, or
/// when neither provider enforcement nor a cohort budget is on. Call it after the caller context has
/// been verified and before any handler sees the request, and keep the [`Admission`] until the call
/// is done.
///
/// It decides **from the envelope the preflight itself builds** — the verified caller's scopes, the derived
/// arguments, the presented mandate — whether it must wait on a seat claim (post-360 row K2; #642's review, N1): if
/// it must, the decision is made, the history gate released, and the claim and everything after it returned as a
/// [`Checked::Waiting`] for the serve loop to settle beside itself ([`DeferredChecks`]); otherwise the whole check
/// runs here. Nothing is decided twice and no second envelope is built. Every serve loop on this node — `rpc_rx`,
/// the MCP tool loop, the bridged MCP loop and the `rpc/serve` stream — settles a `Waiting` check that way; the
/// built-in `llm.invoke` provider runs each call on a task of its own and awaits it there.
/// `already_verified`: the receive boundary ran `gateway_caller::verify_received` on this request first, so its
/// counting is done; `false` where this check is the request's first verification (the native MCP loop).
pub(crate) async fn check(ctx: &Arc<TaskCtx>, req: &RpcRequest, already_verified: bool, door: Door) -> Checked {
    let enforcing = ctx.provider_enforcement.load(Ordering::Acquire);
    let budget = ctx.cohort_budget.get();
    if !enforcing && budget.is_none() {
        return Checked::Done(Ok(Admission::default()));
    }
    let kind: &str = req.kind();
    if !protected_here(&ctx.config, kind) {
        return Checked::Done(Ok(Admission::default()));
    }
    if enforcing && ctx.action_evaluator.get().is_none() {
        // Fail closed: enforcement was asked for and nothing can decide.
        return Checked::Done(Err(ProviderRefusal::local(
            "no_evaluator",
            "provider enforcement is on and no action evaluator is attached; protected work is refused".into(),
        )));
    }

    let caller = match gateway_caller::verify(ctx, req) {
        Ok(c) => c,
        Err(e) => {
            ctx.caller_refusals.note(&e); // it passed the receive boundary, and no longer holds
            return Checked::Done(Err(ProviderRefusal::local("caller_context_refused", format!("caller context refused: {e}"))))
        }
    };
    if !already_verified && caller.as_ref().is_some_and(|c| c.misplaced_causal) {
        ctx.note_misplaced_causal("caller_envelope");
    }
    // Identity-and-lifecycle I4: the envelope's second slot, with what binds it — the gateway that sent the envelope
    // (`via`, checked equal to the frame's verified sender, in its node's canonical spelling) and the envelope's id.
    // An unframed call has no envelope and so carries none.
    let slot2 = caller.as_ref().map(|c| CallSlot {
        presented: c.call_mandate.as_deref().cloned(),
        gateway: gateway_caller::node_principal(&c.via),
        envelope_id: c.envelope_id,
        signed: matches!(c.attestation, gateway_caller::CallerAttestation::Signed { .. }),
    });
    let (principal, scopes, mandate, claim) = match caller {
        Some(c) => (c.principal, c.scopes, c.mandate, c.resource),
        None => (gateway_caller::node_principal(req.sender()), Vec::new(), None, None),
    };
    if !enforcing {
        return Checked::Done(admit_after(ctx, &principal, None).await);
    }
    let me = ctx.node_id.to_string();
    let payload = req.payload();
    let (operation, resource, arguments) = match derive(ctx, kind, &payload, claim.as_deref(), &me) {
        Ok(d) => d,
        Err(refusal) => return Checked::Done(Err(refusal)),
    };
    let resolved = ResolvedPrincipal { principal: principal.clone(), scopes, subject_token: None };
    // The preflight's `_meta`: the mandate from the envelope (C2), and — X4 — the causal fields from the application
    // payload where its kind carries them (`causal_meta`). The exposure policy (Y5) decides on these.
    let mut meta = causal_meta(kind, &payload);
    if let Some(m) = &mandate {
        meta.insert("mandate".into(), m.clone());
    }
    let params = if meta.is_empty() { Value::Null } else { json!({ "_meta": meta }) };
    let decided =
        super::http::ae_decide(ctx, Some(&resolved), &operation, &resource, &arguments, &params, ENFORCEMENT_POINT_PROVIDER, None).await;
    let call = AdmittedCall { principal, mandate, operation, resource, arguments, established_at_preflight: false, permit: None, slot2, cancellable: false, unstoppable_at: door.cannot_stop(kind) };
    match decided {
        super::http::Decided::Done(p) => Checked::Done(after_preflight(ctx, call, p).await),
        super::http::Decided::Settle(settling) if settling.will_claim() => {
            let ctx = Arc::clone(ctx);
            Checked::Waiting(Box::pin(async move { after_preflight(&ctx, call, settling.finish().await).await }))
        }
        super::http::Decided::Settle(settling) => Checked::Done(after_preflight(ctx, call, settling.finish().await).await),
    }
}

/// The preflight has decided: a refusal is the provider's; a permit goes on to [`admit_after`], carrying whether it was
/// decided on an established mandate and the permit itself (its record is the one an execution record cites).
async fn after_preflight(ctx: &Arc<TaskCtx>, mut call: AdmittedCall, p: super::http::Preflight) -> Result<Admission, ProviderRefusal> {
    call.established_at_preflight = refusal_of(&p)?;
    call.cancellable = matches!(&p, super::http::Preflight::Proceed { cancellable: true, .. });
    call.permit = Some(p);
    #[cfg(test)]
    test_hooks::before_admit_after(ctx).await;
    admit_after(ctx, &call.principal, Some(&call)).await
}

/// Test hook: hold a call between its preflight and [`admit_after`], so a test can land a revocation in the window.
#[cfg(test)]
pub(crate) mod test_hooks {
    use std::sync::Arc;

    /// `(reached, resume)`: `reached` is notified when a call arrives at the window, which then waits for `resume`.
    pub(crate) type Pause = (Arc<tokio::sync::Notify>, Arc<tokio::sync::Notify>);

    /// Per node, one call.
    pub(crate) static PAUSE: std::sync::LazyLock<papaya::HashMap<String, Pause>> =
        std::sync::LazyLock::new(papaya::HashMap::new);

    pub(super) async fn before_admit_after(ctx: &super::TaskCtx) {
        let taken = PAUSE.pin().remove(&ctx.node_id.to_string()).cloned();
        if let Some((reached, resume)) = taken {
            reached.notify_one();
            resume.notified().await;
        }
    }
}

/// What an enforced call was decided on, for what follows the decision.
struct AdmittedCall {
    principal: String,
    mandate: Option<Value>,
    operation: String,
    resource: String,
    arguments: Value,
    /// The preflight's permit was decided on this call's mandate found **established** (`Preflight::Proceed`'s
    /// `mandate_established`), so a re-assessment that no longer finds it established refuses the call.
    established_at_preflight: bool,
    /// The preflight's permit, once decided: what an execution record for this call is derived from.
    permit: Option<super::http::Preflight>,
    /// The envelope's second mandate slot (identity-and-lifecycle I4). `None`: the call came in no envelope.
    slot2: Option<CallSlot>,
    /// The permit was decided by a cancellable rule (`Preflight::Proceed`'s `cancellable`, D-2): without an
    /// established `call:` mandate the call is refused.
    cancellable: bool,
    /// The door serving the call cannot stop it once it runs ([`Door::cannot_stop`]): under a cancellable rule the
    /// call is refused (`door_cannot_stop`), so a cancel never claims to stop work it cannot.
    unstoppable_at: Option<&'static str>,
}

/// **Which serve loop is asking** (identity-and-lifecycle I4; the maintainer's decision of 2026-11-15). A
/// cancellable rule's call may run only where a cancel can stop it, and three doors cannot stop a call once it
/// runs, until I4's PR 3 builds their stop: they refuse a call under a cancellable rule by name
/// (`door_cannot_stop`), before anything is forwarded or streamed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Door {
    /// An `rpc_rx` receiver: the admission rides the request, and a loop that races `authority_lapsed()` stops a
    /// cancelled call. Whether it races is the application's; the one receiver this crate knows never stops a begun
    /// call is a hosted capability's (`cap.invoke/…`, the wasm host's serve loop, which never interrupts a guest).
    RpcRx {
        /// The receiver declared that it stops (`RpcRequestRx::stops_when_authority_lapses`).
        stops: bool,
    },
    /// The native MCP tool loop, which drops the handler's future when the call's authority lapses. `stops: false` for
    /// a tool whose handler hands its work to something it cannot stop
    /// ([`register_mcp_tool_unstoppable`](crate::McpHandle::register_mcp_tool_unstoppable): the wasm host's bridge).
    McpTool { stops: bool },
    /// The bridged MCP loop: the call is forwarded to an external MCP server, and nothing races the forward.
    BridgedMcp,
    /// The SDK serve stream (`rpc/serve`): the call is streamed to an SDK agent. `stops: true` when the subscriber
    /// declared that it stops on a `cancel` event (`stops_on_cancel`) — its own promise, as `rpc_rx`'s declaration
    /// is the receiver's (identity-and-lifecycle I4, PR 3b; the maintainer's decision (C) of 2026-11-16).
    SdkServe { stops: bool },
    /// The built-in `llm.invoke` provider, which races the backend call against the admission's lapse.
    #[cfg_attr(not(feature = "llm"), allow(dead_code))]
    LlmInvoke,
}

impl Door {
    /// `Some(name)`: this door cannot stop a running `kind` call — the stable name its refusal carries in `data.door`.
    pub(crate) fn cannot_stop(self, kind: &str) -> Option<&'static str> {
        match self {
            Door::BridgedMcp => Some("bridged_mcp"),
            Door::SdkServe { stops: false } => Some("sdk_serve"),
            Door::McpTool { stops: false } => Some("unstoppable_mcp_tool"),
            // A receiver's own promise decides, and only the receiver can make it: the wasm host's serve loop makes
            // none (a begun guest call is never interrupted), so a hosted capability's kind keeps its own name.
            Door::RpcRx { stops: false } if kind.starts_with(super::HOSTED_CAPABILITY_KIND_PREFIX) => Some("hosted_capability"),
            Door::RpcRx { stops: false } => Some("rpc_rx"),
            Door::RpcRx { stops: true } | Door::McpTool { stops: true } | Door::SdkServe { stops: true } | Door::LlmInvoke => None,
        }
    }
}

/// What an envelope carried in its second mandate slot, and what it is bound to.
struct CallSlot {
    /// `cm`, as carried: a `PresentedCallMandate` as JSON, if the gateway minted one.
    presented: Option<Value>,
    /// The gateway that sent the envelope, `node:{via}`.
    gateway: String,
    /// The envelope's id, which the mandate's term must name (`c{n}`).
    envelope_id: u64,
    /// The envelope was signed by its gateway's node key and verified here: its id is authenticated.
    signed: bool,
}

/// A preflight's refusal as the provider's; on admission, whether the permit was decided on an established mandate.
fn refusal_of(p: &super::http::Preflight) -> Result<bool, ProviderRefusal> {
    match p {
        super::http::Preflight::Refuse(refusal) => Err(ProviderRefusal {
            reason: refusal.reason().to_string(),
            message: refusal.to_string(),
            code: refusal.json_rpc_code(),
            data: refusal.error_data(),
        }),
        super::http::Preflight::Proceed { mandate_established, .. } => Ok(*mandate_established),
        // `Inert` cannot happen here (an evaluator is attached).
        super::http::Preflight::Inert => Ok(false),
    }
}

/// After the policy admitted the call (or with enforcement off): the running-work registration and the cohort slot.
async fn admit_after(ctx: &Arc<TaskCtx>, principal: &str, call: Option<&AdmittedCall>) -> Result<Admission, ProviderRefusal> {
    let mut work = None;
    // C10: work acting under an **established** mandate is registered as running, so the
    // authority's sweep can stop it if the mandate lapses while it runs. Asking the authority
    // again duplicates one assessment the preflight made; the evidence record does not carry
    // the binding, and registering work under a mandate that is not established would cancel
    // work the policy admitted without one.
    //
    // But a permit decided **on** an established mandate (`established_at_preflight`) is not one the policy
    // admitted without it: if the mandate is no longer established here — a revocation that landed between the
    // preflight and this re-assessment — the call is refused, not run unregistered where no sweep could stop it.
    let mut revoked = false;
    let mut lapsed: Option<String> = call.filter(|c| c.established_at_preflight).map(|_| "the mandate could not be re-assessed".to_string());
    if let Some(call) = call
        && let (Some(m), Some(authority)) = (&call.mandate, ctx.execution_authority.get())
        && let Ok(presented) = serde_json::from_value::<super::gateway_authority::PresentedMandate>(m.clone())
    {
        let now = ctx.hlc.moment();
        super::gateway_authority::feed_grant_checkpoint(ctx, authority, &presented.grant.mandate, now);
        // From the arguments, as the preflight assessed them: the RFC 8785 digest only since identity-and-lifecycle §9 O5.
        let assessed = authority.assess_arguments(principal, &call.operation, &call.resource, &call.arguments, Some(&presented), now, super::fleet_of(ctx), &super::gateway_member_keys(ctx));
        let state = super::gateway_authority::unless_barred(ctx, &presented.grant.mandate, assessed).binding.map(|b| b.state);
        revoked = matches!(state, Some(super::action_evaluator::MandateState::Refused(crate::mandate::MandateRefusal::Revoked { .. })));
        if let Some(why) = lapsed.as_mut() {
            *why = match &state {
                Some(super::action_evaluator::MandateState::Established) => String::new(),
                Some(super::action_evaluator::MandateState::Refused(r)) => format!("refused: {r}"),
                Some(super::action_evaluator::MandateState::Unknown(w)) => format!("not established: {w}"),
                None => "no longer found".to_string(),
            };
        }
        if state == Some(super::action_evaluator::MandateState::Established) {
            let g = &presented.grant.mandate;
            let clock_ctx = Arc::clone(ctx);
            let guard = authority.begin(
                crate::mandate::authority::AuthorizedWork::new(
                    super::gateway_authority::mandate_operation(&call.operation, &call.resource),
                    Some(g.clone()),
                    g.valid_until_ms,
                ),
                Arc::new(move || clock_ctx.hlc.decision_now_ms()),
            );
            work = Some(if call.unstoppable_at.is_some() { guard.unconfirmed() } else { guard });
        }
    }
    // A revoked mandate refuses the call by itself, also where the preflight could not tell that it was and the rule asked for none. (There is no
    // shadow rung here that would have to go on.)
    if let Some(why) = lapsed.filter(|w| !w.is_empty()).or_else(|| revoked.then(|| "its term is revoked".to_string())) {
        #[cfg(feature = "metrics")]
        metrics::counter!("mycelium_provider_mandate_lapsed_total").increment(1);
        // The permit's record says `Attempted`; this one, citing the same attempt, says nothing ran.
        if let Some(permit) = call.and_then(|c| c.permit.as_ref()) {
            super::http::ae_record_execution(ctx, permit, super::action_evaluator::Execution::None).await;
        }
        // A revocation is answered as the preflight answers it, `action_denied` with `mandate_revoked`, so a client reads the same
        // revocation the same way whichever side of the preflight it landed on. What lapsed for want of a fresh word, or is no longer
        // established for any other reason, is *authority not established*, with `mandate_lapsed_before_run`.
        let (says, reason, code, detail) = if revoked {
            ("action denied: the call's mandate is revoked", "action_denied", -32030, super::action_evaluator::MANDATE_REVOKED)
        } else {
            ("authority not established: the call's mandate was established at the provider's preflight and is no longer", "authority_not_established", -32031, "mandate_lapsed_before_run")
        };
        return Err(ProviderRefusal {
            reason: reason.into(),
            message: format!("{says} ({why}); nothing ran ({detail})"),
            code,
            data: json!({ "reason": reason, "detail": detail, "found": why }),
        });
    }

    // Identity-and-lifecycle I4, the maintainer's decision of 2026-11-15: a cancellable rule's call is refused at a
    // door that cannot stop it once it runs — before the second slot is assessed, so nothing is registered — rather
    // than admitted where a cancel would claim to stop work it cannot.
    if let Some(call) = call
        && call.cancellable
        && let Some(door) = call.unstoppable_at
    {
        #[cfg(feature = "metrics")]
        metrics::counter!("mycelium_provider_door_cannot_stop_total", "door" => door).increment(1);
        if let Some(permit) = call.permit.as_ref() {
            super::http::ae_record_execution(ctx, permit, super::action_evaluator::Execution::None).await;
            super::http::release_unspent_grant_claim(ctx, permit).await;
        }
        let found = match door {
            "bridged_mcp" => "the call would be forwarded to an external MCP server, and nothing here stops a forwarded call",
            "sdk_serve" => "the call would be streamed to an SDK subscriber that has not declared it stops on a cancel event (stops_on_cancel)",
            "hosted_capability" | "unstoppable_mcp_tool" => "the call would run in a hosted component, and a begun guest call is never interrupted",
            "rpc_rx" => "the receiver of this kind has not declared that it stops when a call's authority lapses (stops_when_authority_lapses)",
            _ => "this door cannot stop a running call",
        };
        return Err(ProviderRefusal {
            reason: "authority_not_established".into(),
            message: format!("authority not established: the rule that permits this call is cancellable, and this door cannot stop a running call ({found}); nothing ran (door_cannot_stop)"),
            code: -32031,
            data: json!({ "reason": "authority_not_established", "detail": "door_cannot_stop", "door": door, "found": found }),
        });
    }

    // Identity-and-lifecycle I4 (D-3): the call's `call:` mandate is assessed **here, once**, immediately before its
    // work is registered — there is no earlier assessment for it to disagree with. Established: the work is
    // registered a second time, under the `call:` mandate, so a cancel stops it. Revoked: the gateway cancelled the
    // call before it began, and it is refused whatever the rule; so it is where its revocation may be hidden (`Barred`). Anything else: under a cancellable rule (D-2) the
    // call is refused, so stripping or spoiling the slot cannot make it run uncancellable; under any other rule it
    // runs unregistered, as it did before I4.
    let mut call_work = None;
    if let Some(call) = call {
        match assess_call_slot(ctx, call) {
            // A stop at a door that cannot stop is the door's release, not a confirmed stop (#794's review).
            Ok(guard) => call_work = Some(if call.unstoppable_at.is_some() { guard.unconfirmed() } else { guard }),
            Err((cause, found)) if matches!(cause, CallCause::Revoked | CallCause::Barred) || call.cancellable => {
                #[cfg(feature = "metrics")]
                metrics::counter!("mycelium_provider_call_mandate_refusals_total", "cause" => cause.label()).increment(1);
                if let Some(permit) = call.permit.as_ref() {
                    // The permit's record says `Attempted`; this one, citing the same attempt, says nothing ran.
                    super::http::ae_record_execution(ctx, permit, super::action_evaluator::Execution::None).await;
                    // And a grant the permit claimed is given back (#781's review, F4): the claim guards work that
                    // may have run, and this provider knows none did. Without it a relay that strips `cm` would turn
                    // an approved grant into a spent one.
                    super::http::release_unspent_grant_claim(ctx, permit).await;
                }
                let message = if cause == CallCause::Revoked {
                    format!("authority not established: the call was cancelled before it ran ({found}); nothing ran (call_mandate_not_established)")
                } else if cause == CallCause::Barred {
                    format!("authority not established: the call may have been cancelled before it ran ({found}); nothing ran (call_mandate_not_established)")
                } else {
                    format!("authority not established: the rule that permits this call is cancellable, and the call's call: mandate is not established at this provider ({found}); nothing ran (call_mandate_not_established)")
                };
                return Err(ProviderRefusal {
                    reason: "authority_not_established".into(),
                    message,
                    code: -32031,
                    // One detail, with the cause as a stable name beside the sentence (the maintainer, 2026-11-13).
                    data: json!({ "reason": "authority_not_established", "detail": "call_mandate_not_established", "cause": cause.label(), "found": found }),
                });
            }
            Err(_) => {}
        }
    }

    // C4: a place in every cohort the verified principal belongs to, or a refusal. Taken only after
    // the policy admitted the call, so a refused call never holds budget.
    let slot = match ctx.cohort_budget.get() {
        Some(b) => match b.admit(principal, ctx.hlc.moment().wall_ms) {
            Ok(slot) => Some(slot),
            Err(refusal) => {
                // After a permit, the permit's record says `Attempted`; this one says nothing ran.
                if let Some(permit) = call.and_then(|c| c.permit.as_ref()) {
                    super::http::ae_record_execution(ctx, permit, super::action_evaluator::Execution::None).await;
                }
                return Err(refusal);
            }
        },
        None => None,
    };
    Ok(Admission { _slot: slot, work, call_work, promised_stop: false })
}

/// Why a call's `call:` mandate is not established — the stable, machine-readable `data.cause` of a
/// `call_mandate_not_established` refusal, and the label of `mycelium_provider_call_mandate_refusals_total`. A caller
/// (and the cancel receipt) reads this, never the sentence in `data.found`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CallCause {
    /// The term is revoked: the gateway cancelled the call before it ran. Final. Refused under any rule.
    Revoked,
    /// The call came in no caller envelope, which is what carries a `call:` mandate.
    NoEnvelope,
    /// The envelope carries no `cm`: a gateway that does not mint, or a slot stripped on the way.
    NoCallMandate,
    /// The envelope is not signed by its gateway, so its id — what binds `cm` to it — is not authenticated.
    UnsignedEnvelope,
    /// This provider has no execution authority to assess one.
    NoAuthority,
    /// `cm` is not a `PresentedCallMandate`.
    Malformed,
    /// The term is not this envelope's: the mandate was minted for another call.
    OtherEnvelope,
    /// Something other than the gateway's revocation stands at the call's revocation key (#1225): it hides a cancel, or a member ended the
    /// call. Either way the call does not run, whatever the rule.
    Barred,
    /// The mandate verified and is refused for another reason than revocation (its window, its operation).
    Refused,
    /// The mandate did not verify here (its issuer, its key, its checkpoint), or this node holds as many windows
    /// as it keeps.
    NotVerified,
}

impl CallCause {
    /// Every cause, for the test that pins the set (`the_causes_of_a_call_mandate_refusal_are_a_closed_list`, whose
    /// own exhaustive `match` stops compiling when a variant is added and not listed).
    #[cfg(all(test, feature = "compliance"))]
    pub(crate) const ALL: [Self; 10] = [
        Self::Revoked,
        Self::Barred,
        Self::NoEnvelope,
        Self::NoCallMandate,
        Self::UnsignedEnvelope,
        Self::NoAuthority,
        Self::Malformed,
        Self::OtherEnvelope,
        Self::Refused,
        Self::NotVerified,
    ];

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Revoked => "revoked",
            Self::Barred => "barred",
            Self::NoEnvelope => "no_envelope",
            Self::NoCallMandate => "no_call_mandate",
            Self::UnsignedEnvelope => "unsigned_envelope",
            Self::NoAuthority => "no_authority",
            Self::Malformed => "malformed",
            Self::OtherEnvelope => "other_envelope",
            Self::Refused => "refused",
            Self::NotVerified => "not_verified",
        }
    }
}

/// **Assess a call's second mandate slot and register its work** (identity-and-lifecycle I4). `Ok(guard)`: the
/// `call:` mandate is established and the work registered under it, until the mandate's own window. `Err`: why not
/// ([`CallCause`]) and what was found, in words.
///
/// **The term must be `c{n}` of the envelope that carried it** (Q9, answered in this PR). `cm`'s possession
/// proof binds the operation, the resource and the arguments — not the call. So another of the same gateway's `call:`
/// mandates, minted for an identical call, would verify here: the work would be registered under the other call's term
/// and the gateway's cancel of this one would miss it. The envelope's signature covers a digest of the `cm` it was framed
/// with, so a relay cannot put another in; requiring the term to name the envelope's id, inside the same signature, holds
/// the gateway to it — **which is why the envelope must be signed** (#781's review,
/// F7): on a node with no TLS identity the id is carried, not authenticated, and a relay could set it to fit.
fn assess_call_slot(ctx: &Arc<TaskCtx>, call: &AdmittedCall) -> Result<super::gateway_authority::WorkGuard, (CallCause, String)> {
    use super::action_evaluator::MandateState;
    let not = |cause: CallCause, why: &str| Err((cause, why.to_string()));
    let Some(slot) = &call.slot2 else { return not(CallCause::NoEnvelope, "the call came in no caller envelope, which is what carries a call: mandate") };
    let Some(cm) = &slot.presented else { return not(CallCause::NoCallMandate, "the envelope carries no call: mandate") };
    if !slot.signed {
        return not(CallCause::UnsignedEnvelope, "the envelope is not signed by its gateway, so nothing binds a call: mandate to it");
    }
    let Some(authority) = ctx.execution_authority.get() else { return not(CallCause::NoAuthority, "this provider has no execution authority to assess a call: mandate") };
    let Ok(presented) = serde_json::from_value::<super::gateway_authority::PresentedCallMandate>(cm.clone()) else {
        return not(CallCause::Malformed, "the envelope's call: mandate does not parse");
    };
    let m = &presented.grant.mandate;
    let n = slot.envelope_id;
    if m.term.as_str() != format!("c{n}") {
        return Err((CallCause::OtherEnvelope, format!("the call: mandate's term {} is not this envelope's (c{n}): it was minted for another call", m.term.as_str())));
    }
    let now = ctx.hlc.moment();
    let assessed = authority.assess_call(&slot.gateway, &call.operation, &call.resource, &call.arguments, &presented, now, super::fleet_of(ctx), &super::gateway_member_keys(ctx), |key| {
        super::grant_revocations::entry(ctx, key).map(|(_, value)| value)
    });
    match assessed.binding.map(|b| b.state) {
        Some(MandateState::Established) => {
            let clock_ctx = Arc::clone(ctx);
            // `AuthorizedWork::new` clamps the registration to the mandate's own window.
            Ok(authority.begin(
                crate::mandate::authority::AuthorizedWork::new(
                    super::gateway_authority::mandate_operation(&call.operation, &call.resource),
                    Some(m.clone()),
                    m.valid_until_ms,
                ),
                Arc::new(move || clock_ctx.hlc.decision_now_ms()),
            ))
        }
        // A call's own mandate is the gateway's handle on the call, not an authority its client presented: revoked, it means that the
        // call was cancelled, so it stays a cause of `call_mandate_not_established` and is no `action_denied`.
        Some(MandateState::Refused(crate::mandate::MandateRefusal::Revoked { term })) => Err((CallCause::Revoked, format!("term {term} is revoked"))),
        Some(MandateState::Refused(r)) => Err((CallCause::Refused, format!("refused: {r}"))),
        Some(MandateState::Unknown(why)) if why == super::gateway_authority::CALL_BARRED => Err((CallCause::Barred, why)),
        Some(MandateState::Unknown(why)) => Err((CallCause::NotVerified, why)),
        None => not(CallCause::NotVerified, "the call: mandate was not assessed"),
    }
}

/// How long after a call's authority lapsed a receiver that declared it stops may still answer before the answer is
/// counted (identity-and-lifecycle I4): 1 s, measured from the sweep's request to stop — the moment
/// `authority_lapsed()` resolves for a receiver racing it — to the reply. A receiver that stops answers within its
/// own scheduling delay; the second is room for a loaded host, not a bound proved.
pub const LAPSE_ANSWER_GRACE_MS: u64 = 1_000;

/// **Assess a declared receiver's answer** (identity-and-lifecycle I4): if the call was handed to an `rpc_rx`
/// receiver that declared it stops on a lapse, and its authority lapsed more than [`LAPSE_ANSWER_GRACE_MS`] before
/// this answer, count it under the call's kind. What this measures: an answer sent late after the stop was asked.
/// What it does not prove: that the work went on (a receiver may stop its work and answer late), nor anything about
/// a receiver that never answers — stopped or still working; and a reply racing the cancel inside the grace is not
/// a broken promise and is not counted. Nothing is refused because of it.
pub(crate) fn assess_answer(ctx: &TaskCtx, request: &RpcRequest) {
    let Some(admission) = request.admission() else { return };
    if !answered_late(ctx, admission.promised_stop, admission.stop_requested_ms()) {
        return;
    }
    let kind = request.kind().to_string();
    #[cfg(feature = "metrics")]
    metrics::counter!("mycelium_rpc_rx_answered_after_lapse_total", "kind" => kind.clone()).increment(1);
    ctx.rpc_rx_late_answers.pin().update_or_insert(kind, |n| n + 1, 1);
}

/// **What the requester is answered once the authority has asked the call's work to stop**: the refusal `cancelled`, in place
/// of the receiver's own reply. A skill's reply is raw output, and the text it stops with (`stopped: authority lapsed`) reads
/// as the result of a call that completed.
///
/// So work that ended just after the lapse is answered `cancelled` too: nobody can tell the two apart here, and `cancelled`
/// says that the work may have been done. A lapse the authority has not yet noticed (its sweep) changes nothing. Only the
/// kinds whose readers know the refusal are answered so ([`cancelled_answer`]); any other keeps its own reply. `Err`: a refusal, to be sent as one.
pub(crate) fn answer_or_cancelled(request: &RpcRequest, reply: bytes::Bytes) -> Result<bytes::Bytes, bytes::Bytes> {
    if !request.admission().is_some_and(Admission::is_lapsed) {
        return Ok(reply);
    }
    match cancelled_answer(request.kind(), &request.payload()) {
        // The node's refusal, sent as one; the other two kinds' readers know it by a form of their own.
        Some(refusal) if &**request.kind() == "skill.invoke" => Err(refusal),
        answer => Ok(answer.unwrap_or(reply)),
    }
}

/// The refusal `cancelled` in the form the readers of `kind` take: `skill.invoke`, `mcp.invoke` (under the request's own id)
/// and `llm.invoke`. `None` for a kind whose replies have a form of their own: a hosted capability's, a registered door
/// kind's, an application's.
fn cancelled_answer(kind: &str, payload: &[u8]) -> Option<bytes::Bytes> {
    use crate::signal::signal_kind::{LLM_INVOKE, MCP_INVOKE};
    let refusal = ProviderRefusal {
        reason: "cancelled".into(),
        message: "cancelled: the call's authority lapsed while it ran; some or all of its work may have been done".into(),
        code: -32603,
        data: json!({ "reason": "cancelled" }),
    };
    Some(match kind {
        "skill.invoke" => refusal.rpc_body().into(),
        MCP_INVOKE => refusal.jsonrpc_body(&serde_json::from_slice::<Value>(payload).unwrap_or_default()["id"]).into(),
        LLM_INVOKE => json!({ "error": refusal.reason, "detail": refusal.message, "code": refusal.code, "data": refusal.data }).to_string().into(),
        _ => return None,
    })
}

/// **Was this answer late for a receiver that promised to stop?** `promised`: the receiver declared it stops on a
/// lapse; `asked`: when the authority asked the call's work to stop. Late is more than [`LAPSE_ANSWER_GRACE_MS`]
/// after that request — the one measure both doors that assess a declared receiver use (`rpc_rx` here, the SDK serve
/// stream in `http::served_call`).
pub(crate) fn answered_late(ctx: &TaskCtx, promised: bool, asked: Option<u64>) -> bool {
    promised && asked.is_some_and(|asked| ctx.hlc.decision_now_ms().saturating_sub(asked) > LAPSE_ANSWER_GRACE_MS)
}

/// **Count one of the node's own stops at `door`** (identity-and-lifecycle I4, PR 3b; `GET /stats` `door_stops`): at a
/// door where another agent does the work — the bridged MCP loop, the SDK serve stream — the node stopped waiting,
/// answered the requester `cancelled` and told the other agent. What that agent then did is not counted here.
pub(crate) fn count_door_stop(ctx: &TaskCtx, door: &'static str) {
    #[cfg(feature = "metrics")]
    metrics::counter!("mycelium_provider_door_stops_total", "door" => door).increment(1);
    ctx.door_stops.pin().update_or_insert(door, |n| n + 1, 1);
}

/// Test hook: the places held in the undeclared pool now.
#[cfg(all(test, feature = "compliance"))]
pub(crate) fn test_undeclared_in_flight(ctx: &TaskCtx) -> Option<usize> {
    Some(ctx.cohort_budget.get()?.budget.in_flight(&crate::knowledge::cohort_budget::BudgetPool::Undeclared))
}

/// Test hook: take one place in the cohort budget for `principal`, as an in-flight call would (`grant_tests`).
#[cfg(all(test, feature = "compliance"))]
pub(crate) fn test_hold_place(ctx: &TaskCtx, principal: &str) -> Option<CohortSlot> {
    ctx.cohort_budget.get()?.admit(principal, ctx.hlc.moment().wall_ms).ok()
}

/// How many deferred checks a serve loop holds at once (#642's review, N2). Full, it stops draining its channel, so
/// the channel's own bound pushes back on senders again.
pub(crate) const MAX_DEFERRED_CHECKS: usize = 64;

/// Test hook: a per-node bound in place of [`MAX_DEFERRED_CHECKS`].
#[cfg(test)]
pub(crate) static TEST_DEFERRED_BOUND: std::sync::LazyLock<papaya::HashMap<String, usize>> =
    std::sync::LazyLock::new(papaya::HashMap::new);

/// Test hook: how many checks each node's serve loops have deferred, ever — what a test polls for "the loop has taken
/// this call and its claim is settling beside it", in place of a sleep that guessed how long that took (#962, the flake
/// this replaced, `a_full_set_of_deferred_checks_stops_draining_the_channel`).
#[cfg(test)]
static TEST_DEFERRED_SPAWNED: std::sync::LazyLock<papaya::HashMap<String, usize>> =
    std::sync::LazyLock::new(papaya::HashMap::new);

/// Forget `node`'s count: a test's node may sit on a port an earlier test's node used.
#[cfg(all(test, feature = "consensus"))]
pub(crate) fn test_deferred_reset(node: &crate::NodeId) {
    TEST_DEFERRED_SPAWNED.pin().remove(&node.to_string());
}

/// Checks `node`'s serve loops have deferred so far ([`TEST_DEFERRED_SPAWNED`]); read by `fleet_history`'s live tests,
/// which need `consensus`.
#[cfg(all(test, feature = "consensus"))]
pub(crate) fn test_deferred_spawned(node: &crate::NodeId) -> usize {
    TEST_DEFERRED_SPAWNED.pin().get(&node.to_string()).copied().unwrap_or(0)
}

/// The deferred checks a serve loop has in flight, each with what it needs to answer its caller (`C`): bounded, and
/// never losing an answer — a check whose task panics answers `authority_not_established`, and one still in flight
/// when the loop ends is handed back to be answered ([`abandon`](Self::abandon)).
pub(crate) struct DeferredChecks<C> {
    set: tokio::task::JoinSet<(u64, Result<Admission, ProviderRefusal>)>,
    carried: HashMap<u64, C>,
    /// Each check's own task, so abandoning the set — or dropping it — stops the check too (#642's review, round 3,
    /// finding 4): a caller answered `withdrawn` has no claim still running behind its answer.
    checks: HashMap<u64, tokio::task::AbortHandle>,
    next_id: u64,
    bound: usize,
    /// The serve loop's node, for [`TEST_DEFERRED_SPAWNED`].
    #[cfg(test)]
    node: String,
}

impl<C> DeferredChecks<C> {
    /// An empty set for `ctx`'s serve loop.
    pub(crate) fn new(ctx: &TaskCtx) -> Self {
        let _ = ctx;
        #[cfg(test)]
        let bound = TEST_DEFERRED_BOUND.pin().get(&ctx.node_id.to_string()).copied().unwrap_or(MAX_DEFERRED_CHECKS);
        #[cfg(not(test))]
        let bound = MAX_DEFERRED_CHECKS;
        Self {
            set: tokio::task::JoinSet::new(),
            carried: HashMap::new(),
            checks: HashMap::new(),
            next_id: 0,
            bound,
            #[cfg(test)]
            node: ctx.node_id.to_string(),
        }
    }

    /// No check in flight.
    pub(crate) fn is_empty(&self) -> bool {
        self.carried.is_empty()
    }

    /// At the bound: the loop stops taking requests until one completes.
    pub(crate) fn is_full(&self) -> bool {
        self.carried.len() >= self.bound
    }

    /// Settle `waiting` beside the loop, answering with `carry` when it completes. The check runs on its own task,
    /// awaited by one that cannot panic, so a panic in the check comes back as a refusal rather than a lost answer.
    pub(crate) fn spawn(&mut self, waiting: WaitingCheck, carry: C) {
        let id = self.next_id;
        self.next_id += 1;
        self.carried.insert(id, carry);
        let check = tokio::spawn(waiting);
        self.checks.insert(id, check.abort_handle());
        // Counted once the check is in the set, so a test that reads it sees the set full when it is.
        #[cfg(test)]
        TEST_DEFERRED_SPAWNED.pin().update_or_insert(self.node.clone(), |n| n + 1, 1);
        self.set.spawn(async move {
            let result = match check.await {
                Ok(r) => r,
                Err(_) => Err(ProviderRefusal::local(
                    "authority_not_established",
                    "the provider check failed while it was being decided".into(),
                )),
            };
            (id, result)
        });
    }

    /// The next check to complete, with its carry. `None` only when none is in flight.
    pub(crate) async fn next(&mut self) -> Option<(C, Result<Admission, ProviderRefusal>)> {
        loop {
            match self.set.join_next().await? {
                Ok((id, result)) => {
                    self.checks.remove(&id);
                    if let Some(carry) = self.carried.remove(&id) {
                        return Some((carry, result));
                    }
                }
                // Only an abort ends the awaiting task without a result; `abandon` answers those.
                Err(_) => continue,
            }
        }
    }

    /// The loop is ending: stop every check — its claim and its record go no further — and hand back each one still
    /// in flight so its caller is answered. A seat whose proposal had already left may still be decided, holding a
    /// seat no call used; the permit counted provisionally at this point is taken back.
    pub(crate) fn abandon(&mut self) -> Vec<C> {
        for (_, check) in self.checks.drain() {
            check.abort();
        }
        self.set.abort_all();
        self.carried.drain().map(|(_, c)| c).collect()
    }
}

impl<C> Drop for DeferredChecks<C> {
    fn drop(&mut self) {
        for (_, check) in self.checks.drain() {
            check.abort();
        }
    }
}

/// The refusal a deferred check still in flight is answered with when its serve loop ends.
pub(crate) fn withdrawn() -> ProviderRefusal {
    ProviderRefusal::local(
        "authority_not_established",
        "the serve loop ended while this call's authority was being decided".into(),
    )
}

/// The causal fields (X4) a protected call's payload carries to the provider, by kind. `mcp.invoke` is a JSON-RPC
/// `tools/call` and carries them under `params._meta`; a `skill.invoke` payload is the skill's text and an operator's
/// protected kind's is opaque, so **neither carries any** — the provider reads such a call as a root, and the exposure
/// policy never holds it here; the door that dispatched it decided on the request's own `_meta` (`/a2a` for a skill).
/// The caller envelope carries no causal fields by design (X4).
pub(crate) fn causal_meta(kind: &str, payload: &[u8]) -> serde_json::Map<String, Value> {
    let mut meta = serde_json::Map::new();
    if kind == crate::signal::signal_kind::MCP_INVOKE && let Ok(call) = serde_json::from_slice::<Value>(payload) {
        for key in ["correlation", "parent"] {
            if let Some(v) = call["params"]["_meta"].get(key) {
                meta.insert(key.into(), v.clone());
            }
        }
    }
    meta
}

/// **Is `kind` protected work at this provider?** A protected kind ([`is_protected_kind`](super::is_protected_kind):
/// the three built in and the operator's `protected_rpc_kinds`), or any kind in the hosted-capability family
/// (`cap.invoke/…`, [`HOSTED_CAPABILITY_KIND_PREFIX`](super::HOSTED_CAPABILITY_KIND_PREFIX)) — the whole prefix, so a
/// kind under it that names no capability is refused (`malformed_call`) rather than run undecided.
///
/// The provider's own predicate, not a wider `is_protected_kind`: the gateway's routes, the `ot` requirement and a
/// component's `mesh.emit` each ask that one and each already treats the family in its own way (the routes refuse
/// it with its own message, `ot` counts it an action, `mesh.emit` admits one the host listed).
pub(crate) fn protected_here(cfg: &crate::config::GossipConfig, kind: &str) -> bool {
    super::is_protected_kind(cfg, kind) || kind.starts_with(super::HOSTED_CAPABILITY_KIND_PREFIX)
}

/// Does some object in `payload`, at any depth, carry a key twice? Builds nothing but each object's key set. Asked by
/// `derive` only of a payload that parsed as a `Value` (#788's confirm round, N3), so a text that is not JSON as a
/// whole — a repeat followed by `1e400` or a lone surrogate, which this walk would reach first — is carried as
/// `{"payload_b64"}` like any other bytes.
pub(crate) fn repeats_a_key(payload: &[u8]) -> bool {
    use serde::de::{DeserializeSeed, Error as _, MapAccess, SeqAccess, Visitor};
    const REPEATED: &str = "mycelium: repeated object key";
    struct Walk;
    impl<'de> DeserializeSeed<'de> for Walk {
        type Value = ();
        fn deserialize<D: serde::Deserializer<'de>>(self, d: D) -> Result<(), D::Error> {
            d.deserialize_any(Walk)
        }
    }
    impl<'de> Visitor<'de> for Walk {
        type Value = ();
        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("any JSON value")
        }
        fn visit_bool<E>(self, _: bool) -> Result<(), E> { Ok(()) }
        fn visit_i64<E>(self, _: i64) -> Result<(), E> { Ok(()) }
        fn visit_u64<E>(self, _: u64) -> Result<(), E> { Ok(()) }
        fn visit_f64<E>(self, _: f64) -> Result<(), E> { Ok(()) }
        fn visit_str<E>(self, _: &str) -> Result<(), E> { Ok(()) }
        fn visit_unit<E>(self) -> Result<(), E> { Ok(()) }
        fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<(), A::Error> {
            while seq.next_element_seed(Walk)?.is_some() {}
            Ok(())
        }
        fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<(), A::Error> {
            let mut seen = std::collections::HashSet::new();
            while let Some(key) = map.next_key::<String>()? {
                if !seen.insert(key) {
                    return Err(A::Error::custom(REPEATED));
                }
                map.next_value_seed(Walk)?;
            }
            Ok(())
        }
    }
    let mut de = serde_json::Deserializer::from_slice(payload);
    match Walk.deserialize(&mut de).and_then(|()| de.end()) {
        Ok(()) => false,
        Err(e) => e.to_string().contains(REPEATED),
    }
}

/// The operation, resource and arguments of a protected call, derived as the gateway derives them.
pub(crate) fn derive(
    ctx: &TaskCtx,
    kind: &str,
    payload: &[u8],
    claim: Option<&str>,
    me: &str,
) -> Result<(String, String, Value), ProviderRefusal> {
    let derived = derive_call(kind, payload, claim, me)?;
    if kind == "skill.invoke" {
        let served = derived
            .1
            .strip_suffix(&format!("@{me}"))
            .and_then(|key| key.strip_prefix("skill:"))
            .and_then(|id| id.split_once('/'))
            .is_some_and(|(ns, name)| advertises(ctx, ns, name));
        if !served {
            let key = derived.1.strip_suffix(&format!("@{me}")).unwrap_or(&derived.1);
            return Err(ProviderRefusal::local("resource_not_served", format!("this node does not serve {key}")));
        }
    }
    Ok(derived)
}

/// [`derive`] without what only the provider can know (whether it advertises a skill): the operation, resource and
/// arguments of a protected `kind` call to `me` — what the gateway's mint binds a `call:` mandate to
/// (identity-and-lifecycle I4, PR 2), so the mandate the gateway signs is the one the provider's `derive` checks.
pub(crate) fn derive_call(kind: &str, payload: &[u8], claim: Option<&str>, me: &str) -> Result<(String, String, Value), ProviderRefusal> {
    if kind == crate::signal::signal_kind::MCP_INVOKE {
        let call: Value = serde_json::from_slice(payload)
            .map_err(|_| ProviderRefusal::local("malformed_call", "the tool call is not JSON".into()))?;
        let name = call["params"]["name"]
            .as_str()
            .ok_or_else(|| ProviderRefusal::local("malformed_call", "the tool call names no tool".into()))?;
        let arguments = super::mcp::decided_arguments(&call);
        return Ok(("tools/call".into(), format!("tool:{name}@{me}"), arguments));
    }

    if kind == crate::signal::signal_kind::LLM_INVOKE {
        // The payload names the prompt skill that would run (`{"prompt": "{ns}/{name}", "input", "context"}`), so the
        // resource is read from it, as a tool's is — never from the claim, which a caller could point at a prompt it
        // is permitted while the payload names another. Operation, resource and arguments are the ones the gateway's
        // LLM doors and `mycelium-reason`'s router decide on, so a mandate's possession proof means the same here.
        let call: Value = serde_json::from_slice(payload)
            .map_err(|_| ProviderRefusal::local("malformed_call", "the llm.invoke call is not JSON".into()))?;
        let named = call["prompt"]
            .as_str()
            .and_then(|p| p.split_once('/'))
            .filter(|(ns, name)| super::helpers::prompt_kv_key(ns, name).is_some());
        let Some((ns, name)) = named else {
            return Err(ProviderRefusal::local("malformed_call", "the llm.invoke call names no prompt skill".into()));
        };
        let arguments = json!({ "input": call["input"], "context": call["context"] });
        return Ok((kind.to_string(), format!("prompt:{ns}/{name}@{me}"), arguments));
    }

    if kind.starts_with(super::HOSTED_CAPABILITY_KIND_PREFIX) {
        // The kind names what runs — `cap.invoke/{ns}/{name}` is the component's own serve kind — so the resource is
        // read from it and the envelope's claim is not consulted, as for a tool and a prompt skill: a claim that
        // names a capability the caller is permitted cannot admit a call to another.
        let Some((ns, name)) = super::hosted_capability_of(kind) else {
            return Err(ProviderRefusal::local("malformed_call", format!("`{kind}` names no hosted capability")));
        };
        // The arguments are the payload as JSON where it is JSON: a `tool/{name}` component is also the MCP tool
        // `{name}` (the wasm host's bridge), whose door decides on the call's `arguments` and hands the component
        // exactly those as its payload — so a rule's value conditions and a mandate's arguments digest (RFC 8785)
        // mean the same for a direct call as for the tool call. A payload that is not JSON is carried as the
        // generic arm carries it.
        let parsed = serde_json::from_slice::<Value>(payload).ok();
        let is_json = parsed.is_some();
        let arguments =
            parsed.unwrap_or_else(|| json!({ "payload_b64": base64::engine::general_purpose::STANDARD.encode(payload) }));
        // The component is handed the payload's **bytes**, and the decision is made on their parse — which keeps the
        // last of a repeated object key. A guest whose parser keeps the first would act on a value no rule and no
        // digest saw (#788's review, F2), so a payload that is JSON and repeats a key in any object is refused. The
        // MCP door has no such gap: its handler is handed the parsed value it was decided on.
        if is_json && repeats_a_key(payload) {
            return Err(ProviderRefusal::local(
                "malformed_call",
                format!("the `{kind}` payload repeats an object key: the provider would decide on one value and the component could read another"),
            ));
        }
        // The `tool` namespace is decided as the tool it is — the operation and the resource the MCP tool loop
        // decides — so one rule covers both doors; any other namespace under the family's own operation.
        // (`hosted_capability_call`: the one derivation, which `wire-check` reads an edge on too.)
        let (operation, key) = super::hosted_capability_call(ns, name);
        return Ok((operation.into(), format!("{key}@{me}"), arguments));
    }

    let Some(resource) = claim else {
        return Err(ProviderRefusal::local(
            "resource_unnamed",
            format!("a protected `{kind}` call must name the resource it acts on"),
        ));
    };
    if resource.strip_suffix(&format!("@{me}")).is_none() {
        return Err(ProviderRefusal::local(
            "resource_not_here",
            format!("the call names {resource}, which is not this node's"),
        ));
    }

    if kind == "skill.invoke" {
        return Ok(("skill.invoke".into(), resource.to_string(), json!({ "text": String::from_utf8_lossy(payload) })));
    }

    let b64 = base64::engine::general_purpose::STANDARD.encode(payload);
    Ok((kind.to_string(), resource.to_string(), json!({ "payload_b64": b64 })))
}

/// Does this node advertise capability `ns/name`, not aged out? An own entry it stopped refreshing — read back
/// from persisted state after a restart, say — has (rule `kv.expiry`; the review of #730); a stamp its clock reads
/// as ahead has not (#734's review). One key read (`capability_ops::own_cap_live`).
fn advertises(ctx: &TaskCtx, ns: &str, name: &str) -> bool {
    super::capability_ops::own_cap_live(&ctx.kv_state, &ctx.node_id, ns, name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::TlsConfig;
    use crate::node_id::NodeId;
    use std::sync::Mutex;
    use crate::knowledge::cohort::CohortDeclaration;
    use crate::{GossipAgent, GossipConfig};
    use bytes::Bytes;
    use ed25519_dalek::SigningKey;
    use std::time::Duration;

    /// **This node's own advertisement, gone stale, is not served.** A node restarted over persisted
    /// `cap/` entries it no longer refreshes reads its old skill back; the advertisement has evaporated
    /// (`CapEntry::is_fresh`, rule `kv.expiry`), so the skill is `resource_not_served` — the same answer
    /// every other reader of `cap/` gives (the review of #730). Seen failing first: `advertises` checked
    /// only that the key existed.
    #[test]
    fn a_stale_own_advertisement_is_not_served() {
        use crate::capability::{CapEntry, Capability};
        use crate::framing::make_gossip_update_stamped;
        use crate::store::apply_and_notify;
        let agent = GossipAgent::new(NodeId::new("127.0.0.1", 9001).unwrap(), GossipConfig::default());
        let ctx = &agent.task_ctx;
        let now = mycelium_core::sim_seam::wall_now_ms();
        for (name, written_ms) in [("live", now), ("gone", now - 60_000)] {
            let entry = CapEntry { capability: Capability::new("demo", name), refresh_interval_ms: 1_000 };
            let key = format!("cap/{}/demo/{name}", ctx.node_id);
            apply_and_notify(&ctx.kv_state, &make_gossip_update_stamped(&ctx.node_id, 5, Arc::from(key.as_str()),
                entry.encode(), false, crate::hlc::pack(written_ms, 0)));
        }
        assert!(advertises(ctx, "demo", "live"));
        assert!(!advertises(ctx, "demo", "gone"), "a stale own advertisement read as served");
    }

    /// **A node whose HLC runs ahead still serves its own skill** (#734's review, finding 5). Its own stamp can
    /// sit more than three refresh intervals ahead of its wall clock — a peer ahead within the drift bound, or
    /// the wall clock stepped back — and the symmetric `is_fresh` would read its own advertisement as
    /// quarantined and refuse the skill `resource_not_served`. The own-key check judges staleness only.
    #[test]
    fn an_own_advertisement_stamped_ahead_is_still_served() {
        use crate::capability::{CapEntry, Capability};
        use crate::framing::make_gossip_update_stamped;
        use crate::store::apply_and_notify;
        let agent = GossipAgent::new(NodeId::new("127.0.0.1", 9002).unwrap(), GossipConfig::default());
        let ctx = &agent.task_ctx;
        let ahead = mycelium_core::sim_seam::wall_now_ms() + 60_000;
        let entry = CapEntry { capability: Capability::new("demo", "ahead"), refresh_interval_ms: 1_000 };
        let key = format!("cap/{}/demo/ahead", ctx.node_id);
        apply_and_notify(&ctx.kv_state, &make_gossip_update_stamped(&ctx.node_id, 5, Arc::from(key.as_str()),
            entry.encode(), false, crate::hlc::pack(ahead, 0)));
        assert!(advertises(ctx, "demo", "ahead"), "an own advertisement stamped ahead was refused");
    }

    /// **Closure plan C4: a declared cohort is capped together, through a real serve loop.**
    ///
    /// Five members of cohort `fleet`, a cap of three, and a serve loop that holds every request it
    /// receives (so each admitted call stays in flight):
    /// - exactly three are held, and two are refused `at_capacity` without reaching the loop;
    /// - an undeclared caller is unaffected by the full cohort, and shares the undeclared pool;
    /// - a principal *named* like the cohort gets nothing from it: membership comes only from the view;
    /// - dropping held requests releases their places, and a member is admitted again.
    /// Y7 review finding 7: a cohort budget attached after `start()` is counted as late (G13), under
    /// its own name, like every other attachment. Seen failing first: `with_cohort_budget` noted nothing.
    #[tokio::test]
    async fn a_cohort_budget_attached_after_start_is_counted_as_late() {
        let port = crate::test_util::alloc_port();
        let mut cfg = GossipConfig::default();
        cfg.bind_port = port;
        let agent = GossipAgent::new(NodeId::new("127.0.0.1", port).unwrap(), cfg);
        agent.with_cohort_budget(CohortBudget::new(3, 1), CohortView::trusting([]), TrustedExternalIssuers::new());
        assert_eq!(agent.late_attachments(), 0, "before the boundary nothing is late");
        agent.start().await.unwrap();
        agent.with_cohort_budget(CohortBudget::new(3, 1), CohortView::trusting([]), TrustedExternalIssuers::new());
        assert_eq!(agent.late_attachments(), 1, "after it, counted — even though the second is ignored as a duplicate");
        agent.shutdown().await;
    }

    #[tokio::test]
    async fn a_declared_cohort_is_capped_together_and_nothing_else_is_affected() {
        let operator = SigningKey::from_bytes(&[61u8; 32]);
        let port = crate::test_util::alloc_port();
        let dir = std::env::temp_dir().join(format!("c4-budget-{port}"));
        let _ = std::fs::remove_dir_all(&dir);
        let mut cfg = GossipConfig::default();
        cfg.bind_port = port;
        cfg.tls = Some({
            let mut tls = TlsConfig::default();
            tls.auto_cert_dir = dir.clone();
            tls
        });
        cfg.protected_rpc_kinds = vec!["depot.custom".into()];
        let agent = Arc::new(GossipAgent::new(NodeId::new("127.0.0.1", port).unwrap(), cfg));
        agent.start().await.unwrap();

        let acme = IssuerId::new("operator:acme").unwrap();
        let mut external = TrustedExternalIssuers::new();
        external.trust(acme.clone(), operator.verifying_key().to_bytes()).unwrap();
        agent.with_cohort_budget(CohortBudget::new(3, 1), CohortView::trusting([acme.clone()]), external);
        let wall = agent.task_ctx.hlc.decision_now_ms();
        let declaration = CohortDeclaration {
            operator: acme,
            cohort: "fleet".into(),
            seq: 1,
            members: (1..=5).map(|i| IssuerId::new(format!("token:gw/m{i}")).unwrap()).collect(),
            valid_from_ms: 0,
            valid_until_ms: wall + 3_600_000,
        };
        let key = mycelium_core::sig::SecretKey::ed25519(&operator);
        let elsewhere = SignedCohortDeclaration::sign(declaration.clone(), &key, mycelium_core::sig::FleetId::from_bytes([1; 32]).unwrap()).unwrap();
        assert_eq!(
            agent.offer_cohort_declaration(&elsewhere),
            Some(CohortOffer::Unverifiable(crate::knowledge::issuer::UnverifiableReason::BadSignature)),
            "signed for another fleet"
        );
        let signed = SignedCohortDeclaration::sign(declaration, &key, agent.fleet_id().expect("the node's fleet")).unwrap();
        assert_eq!(agent.offer_cohort_declaration(&signed), Some(CohortOffer::Accepted));

        let held: Arc<Mutex<Vec<RpcRequest>>> = Arc::default();
        {
            let (agent, held) = (Arc::clone(&agent), Arc::clone(&held));
            let mut rx = agent.service().rpc_rx("depot.custom");
            tokio::spawn(async move {
                while let Some(req) = rx.recv().await {
                    held.lock().unwrap().push(req); // never answered: the call stays in flight
                }
            });
        }
        tokio::time::sleep(Duration::from_millis(200)).await;

        let ctx = Arc::clone(&agent.task_ctx);
        let me = agent.node_id().clone();
        let call = |principal: String| {
            let (ctx, me) = (Arc::clone(&ctx), me.clone());
            async move {
                let framed = gateway_caller::frame_with_context(&ctx, &me, "depot.custom", &principal, &[], Bytes::from_static(b"go")).unwrap();
                use super::super::rpc::Said;
                match super::super::rpc::rpc_call_framed(&ctx, me, Arc::from("depot.custom"), framed, Duration::from_millis(800)).await.said() {
                    Ok(b) => serde_json::from_slice::<Value>(&b).map(|v| v["reason"].as_str().unwrap_or("").to_string()).unwrap_or_default(),
                    Err(_) => "held".to_string(), // admitted, and never answered
                }
            }
        };

        let outcomes = futures_util::future::join_all((1..=5).map(|i| call(format!("token:gw/m{i}")))).await;
        assert_eq!(outcomes.iter().filter(|o| *o == "held").count(), 3, "{outcomes:?}");
        assert_eq!(outcomes.iter().filter(|o| *o == "at_capacity").count(), 2, "{outcomes:?}");
        assert_eq!(held.lock().unwrap().len(), 3, "refused calls never reached the serve loop");
        assert_eq!(agent.cohort_budget_refusals(), 2);

        // The full cohort does not touch the undeclared pool (cap 1): one stranger is admitted, the
        // next is refused by *its* pool, and one named like the cohort is only a stranger.
        assert_eq!(call("token:gw/stranger".into()).await, "held");
        assert_eq!(call("fleet".into()).await, "at_capacity", "a name is not membership");
        assert_eq!(held.lock().unwrap().len(), 4);

        // Dropping held requests releases their places.
        held.lock().unwrap().clear();
        assert_eq!(call("token:gw/m1".into()).await, "held", "a released place admits a member again");

        agent.shutdown().await;
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod cancelled_answer_tests {
    use super::*;

    /// **The refusal `cancelled` is read as one by each kind's own reader**, under the request's id where it has one; a kind whose
    /// replies are its own is left alone.
    #[test]
    fn each_protected_kind_is_cancelled_in_the_form_its_reader_takes() {
        let answer = |kind: &str, payload: &[u8]| cancelled_answer(kind, payload).map(|b| serde_json::from_slice::<Value>(&b).unwrap());
        let skill = answer("skill.invoke", b"go").unwrap();
        assert_eq!((skill.as_object().unwrap().len(), &skill["reason"]), (3, &json!("cancelled")), "{skill}");
        let tool = answer("mcp.invoke", br#"{"jsonrpc":"2.0","id":7,"method":"tools/call"}"#).unwrap();
        assert_eq!((&tool["id"], &tool["error"]["data"]["reason"]), (&json!(7), &json!("cancelled")), "{tool}");
        let prompt = answer("llm.invoke", b"{}").unwrap();
        assert_eq!((&prompt["error"], &prompt["data"]["reason"]), (&json!("cancelled"), &json!("cancelled")), "{prompt}");
        for kind in ["cap.invoke/units/convert", "tuple.demo.take", "an.application"] {
            assert_eq!(answer(kind, b"{}"), None, "{kind}");
        }
    }
}
