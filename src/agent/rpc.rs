//! Formalised point-to-point RPC primitive built on top of the signal mesh.
//!
//! `rpc_call` / `rpc_respond` codify the `signal_once + nonce` pattern that was
//! previously implicit in `INVOKE` / `INVOKE_RESULT` usage. Callers and responders
//! work with typed `Bytes` — the 8-byte correlation nonce is prepended by
//! `rpc_call` and echoed back by `rpc_respond` without either side managing it
//! directly.
//!
//! All replies flow through the single `RPC_RESULT` signal kind; the nonce
//! distinguishes concurrent in-flight calls.

use crate::node_id::NodeId;
use crate::signal::{Signal, signal_kind};
use bytes::{BufMut, Bytes, BytesMut};
use std::{sync::{atomic::{AtomicU64, Ordering}, Arc}, time::Duration};
use tokio::sync::mpsc;

use super::TaskCtx;

// ── RpcRequest newtype ────────────────────────────────────────────────────────

/// A received RPC request signal with the 8-byte correlation nonce hidden.
///
/// Obtained from [`ServiceHandle::rpc_rx`](crate::ServiceHandle::rpc_rx) or by wrapping a [`Signal`] with
/// `RpcRequest::from`. The nonce is used internally by [`ServiceHandle::rpc_respond`](crate::ServiceHandle::rpc_respond);
/// callers work only with `payload()` and `sender()`.
#[derive(Clone, Debug)]
pub struct RpcRequest(
    pub(crate) Signal,
    // Held for its `Drop`, never read; only set when the provider check is built in.
    #[allow(dead_code)] pub(crate) Held,
);

/// Something an admitted request keeps alive until the last copy of it is dropped: closure plan
/// C4's cohort-budget slot, so a call counts as in flight for exactly as long as its serve loop
/// holds it. Opaque to applications.
#[derive(Clone, Default)]
pub(crate) struct Held(
    #[allow(dead_code)] Option<Arc<dyn std::any::Any + Send + Sync>>,
    /// §9 O14: the lead's hold on the exact-repeat entry of a frame its receiver verified; the first reply to the
    /// request is recorded there, a repeat of the frame is answered with it, and the last copy dropped unanswered
    /// abandons it.
    #[cfg(all(feature = "gateway", feature = "tls"))]
    Option<Arc<super::exact_repeats::Lead>>,
);

/// Closure plan C10: cooperative cancellation for work served through `rpc_rx`.
#[cfg(all(feature = "gateway", feature = "tls"))]
impl RpcRequest {
    /// §9 O14: the lead's hold on its exact-repeat entry, if its receiver prepared one.
    pub(crate) fn repeat_lead(&self) -> Option<&Arc<super::exact_repeats::Lead>> {
        self.1.1.as_ref()
    }

    /// The admission this request holds, if the provider check admitted it.
    pub(crate) fn admission(&self) -> Option<&super::provider_enforcement::Admission> {
        self.1.0.as_ref().and_then(|a| a.downcast_ref::<super::provider_enforcement::Admission>())
    }

    /// **Resolves when the authority this request runs under lapses** (Boundary H closure plan C10):
    /// its mandate expired, was revoked, went stale or was superseded, as the node's authority sweep
    /// found. Never resolves for a request that acts under no established mandate, or on a node
    /// without provider enforcement. A serve loop that does long work should race it:
    ///
    /// ```ignore
    /// tokio::select! {
    ///     out = do_the_work(&req) => agent.service().rpc_respond(&req, out),
    ///     _ = req.authority_lapsed() => agent.service().rpc_respond(&req, b"stopped: authority lapsed".to_vec()),
    /// }
    /// ```
    ///
    /// Awaiting it records that the work **acknowledged** the cancellation; dropping the request
    /// records the stop as **confirmed**.
    ///
    /// Answer all the same: the requester waits for a reply. For `skill.invoke`, `mcp.invoke` and `llm.invoke` the node sends
    /// the refusal `cancelled` in place of whatever is answered after the lapse, a finished result included, so that no caller
    /// takes the text above for the work's output. For another kind the reply goes out as it is: say in its own form that the work was stopped.
    pub async fn authority_lapsed(&self) {
        // Either registration (identity-and-lifecycle I4, N4): the caller's mandate, or the gateway's `call:` mandate
        // — a cancel of the call.
        match self.1.0.as_ref().and_then(|a| a.downcast_ref::<super::provider_enforcement::Admission>()) {
            Some(admission) => admission.lapsed().await,
            None => std::future::pending().await,
        }
    }
}

impl std::fmt::Debug for Held {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(if self.0.is_some() { "Held(slot)" } else { "Held(none)" })
    }
}

impl RpcRequest {
    /// Application payload with the 8-byte nonce prefix stripped — and, when a gateway
    /// dispatched this call for a client, the caller-context envelope stripped too (item 7:
    /// the crate-private `agent::gateway_caller`). A provider loop always sees exactly the
    /// application bytes; the context is read via
    /// [`GossipAgent::request_principal`](crate::GossipAgent::request_principal).
    pub fn payload(&self) -> Bytes {
        match self.frame() {
            super::gateway_caller::Frame::Unframed(app) => app,
            super::gateway_caller::Frame::Framed { app, .. } | super::gateway_caller::Frame::Own { app, .. } => app,
            // A recognised but malformed frame has no defined application payload: never hand a
            // handler the raw bytes as if they were one (review finding 4). Verification refuses
            // the request before any handler behind `rpc_rx` sees it.
            super::gateway_caller::Frame::Malformed(_) => Bytes::new(),
        }
    }
    /// The classified frame after the nonce (crate-private: verification reads it through
    /// [`gateway_caller::verify`](super::gateway_caller::verify)).
    pub(crate) fn frame(&self) -> super::gateway_caller::Frame {
        let after_nonce = self.0.payload.slice(8.min(self.0.payload.len())..);
        super::gateway_caller::split_frame(&after_nonce)
    }
    /// `true` when a caller-context frame rides on this request (well-formed or not — use
    /// [`GossipAgent::gateway_caller`](crate::GossipAgent::gateway_caller) to verify it).
    pub fn has_caller_context(&self) -> bool {
        match self.frame() {
            super::gateway_caller::Frame::Unframed(_) | super::gateway_caller::Frame::Own { .. } => false,
            super::gateway_caller::Frame::Framed { .. } | super::gateway_caller::Frame::Malformed(_) => true,
        }
    }
    /// NodeId of the node that sent the request.
    pub fn sender(&self)  -> &NodeId { &self.0.sender }
    /// Signal kind (e.g. `"mcp.invoke"`).
    pub fn kind(&self)    -> &Arc<str> { &self.0.kind }
    /// RPC correlation nonce (the 8 bytes prepended by `rpc_call`). Useful as
    /// a per-invocation trace correlator in audit records.
    pub fn nonce(&self) -> u64 {
        let b: [u8; 8] = self.0.payload.slice(..8).as_ref().try_into()
            .unwrap_or([0u8; 8]);
        u64::from_le_bytes(b)
    }
}

impl From<Signal> for RpcRequest {
    fn from(s: Signal) -> Self { RpcRequest(s, Held::default()) }
}

/// A signal receiver that yields [`RpcRequest`] values.
///
/// Returned by [`ServiceHandle::rpc_rx`](crate::ServiceHandle::rpc_rx). Wraps `mpsc::Receiver<Signal>` and **verifies the
/// caller context at the receive boundary** (item 7, review finding 3): a request whose context
/// is forged, unsigned on an authenticated mesh, malformed, mis-attributed, or missing from a
/// node that promises one is answered with an error reply and never yielded — so every serve
/// loop, in this crate or a companion, gets the refusal without calling anything. Authorising
/// the *verified* principal against an allowlist stays the loop's job
/// (`request_authorized`).
pub struct RpcRequestRx {
    pub(crate) rx:  mpsc::Receiver<Signal>,
    pub(crate) ctx: Arc<TaskCtx>,
    /// Provider checks still settling a seat claim (post-360 row K2): run beside the receive loop, so one claim never
    /// stalls the requests behind it (#642's review, findings 1 and N2), and bounded — full, the loop stops draining
    /// the channel, so its bound pushes back on senders. Such a request is yielded when its claim completes; every
    /// other request is checked inline, in arrival order.
    #[cfg(all(feature = "gateway", feature = "tls"))]
    pub(crate) pending: super::provider_enforcement::DeferredChecks<RpcRequest>,
    /// The channel has closed: yield what is still settling, then end (N5 — never spin on the closed channel).
    #[cfg(all(feature = "gateway", feature = "tls"))]
    pub(crate) closed: bool,
    /// This receiver has declared that it stops when a call's authority lapses
    /// ([`stops_when_authority_lapses`](Self::stops_when_authority_lapses)).
    #[cfg_attr(not(all(feature = "gateway", feature = "tls")), allow(dead_code))]
    pub(crate) stops_on_lapse: bool,
    /// §9 O14: the frames this receiver verified, whose exact repeats it answers from its own answer before its
    /// receive boundary ([`answers_exact_repeats`](Self::answers_exact_repeats)). `None`: every request takes the full
    /// path, as before.
    #[cfg(all(feature = "gateway", feature = "tls"))]
    pub(crate) repeats: Option<Arc<super::exact_repeats::ExactRepeats>>,
}

impl RpcRequestRx {
    /// **Declare that this receiver stops a call when the call's authority lapses** (identity-and-lifecycle I4; the
    /// maintainer's decision of 2026-11-15): its serve loop races [`RpcRequest::authority_lapsed`] and ends the work
    /// when it resolves — the caller's mandate lapsed, or the gateway cancelled the call. The receiver makes this
    /// promise about its own behaviour; the node makes only its own: at an enforcing provider it serves a call under a
    /// **cancellable** rule to a receiver that has declared, and refuses one to a receiver that has not (JSON-RPC
    /// -32031, `data.detail` `door_cannot_stop`, `data.door` `rpc_rx`), since a cancel there could not be claimed to
    /// stop anything. Under any other rule nothing changes.
    ///
    /// The node does not check the promise; it assesses it: a reply this receiver sends more than
    /// [`LAPSE_ANSWER_GRACE_MS`](crate::LAPSE_ANSWER_GRACE_MS) after the call's authority lapsed is counted (`GET /stats`
    /// `rpc_rx_answered_after_lapse`, by kind), and nothing is refused because of it.
    pub fn stops_when_authority_lapses(mut self) -> Self {
        self.stops_on_lapse = true;
        self
    }

    /// **§9 O14: answer an exact repeat of a frame this receiver verified from the answer already given to it**, before
    /// the receive boundary — no verify, no replay window, nothing yielded ([`exact_repeats`](super::exact_repeats)).
    /// Every reply to a remembered request, by any path, is recorded as that frame's answer. Enabled by the cancel
    /// kind's receiver only (`call_cancel::serve`).
    #[cfg(all(feature = "gateway", feature = "tls"))]
    pub(crate) fn answers_exact_repeats(mut self, repeats: Arc<super::exact_repeats::ExactRepeats>) -> Self {
        self.repeats = Some(repeats);
        self
    }

    /// Receives the next **verified** RPC request. Returns `None` when the agent shuts down.
    ///
    /// The shutdown arm is what makes that true (row B, post-360 hardening): this receiver's sender
    /// lives in the node's handler table, which the receiver's own `Arc<TaskCtx>` keeps alive, so the
    /// channel alone never closes — a serve loop over it, detached at start by every node
    /// (`replica_sync::serve`), held the whole context after `shutdown()`.
    pub async fn recv(&mut self) -> Option<RpcRequest> {
        let mut shutdown = self.ctx.shutdown_tx.subscribe();
        loop {
            #[cfg(all(feature = "gateway", feature = "tls"))]
            let next = {
                if self.closed && self.pending.is_empty() {
                    return None;
                }
                let full = self.pending.is_full();
                let open = !self.closed;
                tokio::select! { biased;
                    _ = shutdown.wait_for(|v| *v) => {
                        self.answer_withdrawn();
                        return None;
                    }
                    Some((req, checked)) = self.pending.next(), if !self.pending.is_empty() => {
                        if let Some(req) = self.admit_checked(req, checked) {
                            return Some(req);
                        }
                        continue;
                    }
                    s = self.rx.recv(), if open && !full => match s {
                        Some(s) => s,
                        None => {
                            self.closed = true;
                            continue;
                        }
                    },
                }
            };
            #[cfg(not(all(feature = "gateway", feature = "tls")))]
            let next = tokio::select! { biased;
                _ = shutdown.wait_for(|v| *v) => return None,
                s = self.rx.recv() => s?,
            };
            #[cfg_attr(not(all(feature = "gateway", feature = "tls")), allow(unused_mut))]
            let mut req = RpcRequest::from(next);
            #[cfg(all(feature = "gateway", feature = "tls"))]
            if let Some(repeats) = &self.repeats {
                match repeats.take_repeat(&self.ctx, &req) {
                    super::exact_repeats::Repeat::Miss => {}
                    super::exact_repeats::Repeat::Handled => continue,
                    // An abandoned lead's repeat: those bytes verified already, and the replay window would drop them. It
                    // takes the lead's path from here: the provider's check, and the admission it holds (#869's round 2).
                    super::exact_repeats::Repeat::Promoted(lead) => {
                        req.1.1 = Some(lead);
                        match self.enforce(req).await {
                            Some(req) => return Some(req),
                            None => continue,
                        }
                    }
                }
            }
            match super::gateway_caller::verify_received(&self.ctx, &req) {
                #[cfg_attr(not(all(feature = "gateway", feature = "tls")), allow(unused_variables))]
                Ok(verified) => {
                    #[cfg(all(feature = "gateway", feature = "tls"))]
                    if let (Some(repeats), Some(caller)) = (&self.repeats, &verified) {
                        req.1.1 = repeats.prepare(&self.ctx, &req, caller);
                    }
                    // Closure plan C3: protected work is decided at this boundary, so every serve
                    // loop built on `rpc_rx`, in this crate or a companion, gets it without calling
                    // anything. Inert unless provider enforcement is on.
                    #[cfg(all(feature = "gateway", feature = "tls"))]
                    match self.enforce(req).await {
                        Some(req) => return Some(req),
                        None => continue,
                    }
                    #[cfg(not(all(feature = "gateway", feature = "tls")))]
                    return Some(req);
                }
                // Post-360 row E: a replay is dropped unanswered — a refusal under the original's
                // correlation nonce could reach the gateway before the real answer.
                Err(e) if e.unanswered() => {
                    tracing::warn!(kind = %req.kind(), sender = %req.sender(), "rpc_rx: dropped unanswered: {e}");
                }
                Err(e) => {
                    tracing::warn!(kind = %req.kind(), sender = %req.sender(),
                        "rpc_rx: caller context refused, answering with an error: {e}");
                    rpc_refuse_ctx(&self.ctx, &req, caller_refusal_body(&e));
                }
            }
        }
    }

    /// **The provider's check of a request past its receive boundary** (closure plan C3): admitted and yielded, holding
    /// its admission; refused and answered (`None`); or settling beside the loop (`None`, yielded later). A verified
    /// request and a promoted exact repeat (§9 O14) both take it.
    #[cfg(all(feature = "gateway", feature = "tls"))]
    async fn enforce(&mut self, req: RpcRequest) -> Option<RpcRequest> {
        #[cfg(test)]
        enforce_hooks::note(&self.ctx.node_id);
        match super::provider_enforcement::check(&self.ctx, &req, true, super::provider_enforcement::Door::RpcRx { stops: self.stops_on_lapse }).await {
            super::provider_enforcement::Checked::Done(checked) => self.admit_checked(req, checked),
            super::provider_enforcement::Checked::Waiting(waiting) => {
                self.pending.spawn(waiting, req);
                None
            }
        }
    }

    /// A checked request: admitted, holding its admission for its lifetime (C4: the call counts as in flight
    /// until the serve loop drops it), or refused with an answer.
    #[cfg(all(feature = "gateway", feature = "tls"))]
    fn admit_checked(
        &self,
        mut req: RpcRequest,
        checked: Result<super::provider_enforcement::Admission, super::provider_enforcement::ProviderRefusal>,
    ) -> Option<RpcRequest> {
        match checked {
            Ok(mut admission) => {
                admission.promised_stop = self.stops_on_lapse;
                req.1.0 = Some(Arc::new(admission));
                Some(req)
            }
            Err(refusal) => {
                tracing::warn!(kind = %req.kind(), sender = %req.sender(), reason = %refusal.reason,
                    "rpc_rx: refused by provider enforcement");
                rpc_refuse_ctx(&self.ctx, &req, refusal.rpc_body());
                None
            }
        }
    }
}

/// A receiver dropped with checks still settling answers each of their callers, never leaving one to time out
/// (#642's review, N5).
#[cfg(all(feature = "gateway", feature = "tls"))]
impl Drop for RpcRequestRx {
    fn drop(&mut self) {
        self.answer_withdrawn();
    }
}

#[cfg(all(feature = "gateway", feature = "tls"))]
impl RpcRequestRx {
    /// Stop every check still settling and answer its caller (#642's review, N5 and round 3 finding 4).
    fn answer_withdrawn(&mut self) {
        for req in self.pending.abandon() {
            let refusal = super::provider_enforcement::withdrawn();
            rpc_refuse_ctx(&self.ctx, &req, refusal.rpc_body());
        }
    }
}

/// Error returned by [`ServiceHandle::rpc_call`](crate::ServiceHandle::rpc_call).
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RpcError {
    /// No reply arrived before the timeout elapsed. The request was handed on — to the target's writer or to a
    /// gossip shard — so it may have reached the target and run: **unknown**, never a negative.
    Timeout,
    /// The caller envelope, with the mandate it carries, would exceed the size a provider accepts;
    /// nothing was sent ([`ServiceHandle::rpc_call_with_mandate`](super::service_handle::ServiceHandle::rpc_call_with_mandate)).
    ContextTooLarge,
    /// **Nothing was sent** (#864): no queue toward the target took the request before the timeout — this node's
    /// writer to the target stayed full (its own outbound traffic, a flood of its own gossip) — so the target cannot
    /// have received it, and nothing ran there. Answered at the timeout, as [`Timeout`](Self::Timeout) would be;
    /// unlike it, a negative, because the fact is this node's own.
    NotSent,
    /// **The target restarted while the call was under way**, and its new process did not run it
    /// (`mycelium_core::process`). The one the call was for may have run it before it ended: **unknown**, as
    /// [`Timeout`](Self::Timeout), never a negative; only known sooner. The library does not send the call again by itself.
    CalleeRestarted,
    /// **The target is full and did not run the call** (`mycelium_core::busy`): every queue of its receivers for the kind was. A negative, and it comes at
    /// once: the call may be sent again, after a pause, and runs once. Under `[tls]` the target has signed it. The library does not send the call again by itself.
    Busy,
    /// **The target's node refused the call**, for who calls or for what the caller may do, and says why: nothing ran. But where the reason is
    /// `cancelled` the call's authority ended while it ran, and some or all of its work may have been done ([`Refusal::may_have_run`]).
    /// An application's own error is its reply, `Ok`, whatever it looks like.
    Refused(Box<Refusal>),
}

/// What a node said when it refused a call ([`RpcError::Refused`]), or an application with [`ServiceHandle::rpc_refuse`](crate::ServiceHandle::rpc_refuse).
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refusal {
    /// A stable name, `not_a_named_gateway` or `action_denied` for instance.
    pub reason: String,
    /// A sentence for a person.
    pub message: String,
    /// What else the refusal carries; `null` for none.
    pub data: serde_json::Value,
}

impl Refusal {
    pub(crate) fn new(reason: impl Into<String>, message: impl Into<String>) -> Self {
        Self { reason: reason.into(), message: message.into(), data: serde_json::Value::Null }
    }

    /// The call was stopped while it ran: a refusal of any other kind means that nothing ran.
    pub fn may_have_run(&self) -> bool { self.reason == "cancelled" }

    fn read(body: &[u8]) -> Self {
        let mut v: serde_json::Value = serde_json::from_slice(body).unwrap_or_default();
        let text = |v: &serde_json::Value| v.as_str().map(str::to_string);
        Self {
            reason: text(&v["reason"]).unwrap_or_else(|| "refused".into()),
            message: text(&v["error"]).unwrap_or_else(|| "the node refused the call and gave no reason that can be read".into()),
            data: v.get_mut("data").map(serde_json::Value::take).unwrap_or_default(),
        }
    }

    /// What the doors that answer a structured `data` give: the refusal's own, with its `reason`.
    #[cfg(feature = "gateway")]
    pub(crate) fn data_with_reason(&self) -> serde_json::Value {
        let mut data = if self.data.is_object() { self.data.clone() } else { serde_json::json!({}) };
        data["reason"] = self.reason.clone().into();
        data
    }

    /// As it is sent.
    pub(crate) fn body(&self) -> Vec<u8> {
        let mut v = serde_json::json!({ "error": self.message, "reason": self.reason });
        if !self.data.is_null() { v["data"] = self.data.clone(); }
        v.to_string().into_bytes()
    }
}

/// **This node's own RPC requests, by how each left** (#864, `docs/design/gateway-own-flood.md`): `GET /stats`
/// `rpc_requests`. In memory. Relaxed: counters, read whole by no decision.
#[derive(Debug, Default)]
pub(crate) struct RequestSends {
    /// Handed to the target's own data writer queue.
    pub(crate) direct:                AtomicU64,
    /// …of which waited for room first (the queue was full).
    pub(crate) room_waits:            AtomicU64,
    /// Given to a gossip shard: no live, connected writer to the target (relays, or a first contact).
    pub(crate) via_shard:             AtomicU64,
    /// …of which a writer existed without a connected socket (in its backoff, or connecting): Q4's rule.
    pub(crate) via_shard_unconnected: AtomicU64,
    /// Not handed to any queue within the call's timeout: answered `RpcError::NotSent`.
    pub(crate) not_sent:              AtomicU64,
}

impl RequestSends {
    fn note(&self, sent: mycelium_core::ops::RequestSend) {
        use mycelium_core::ops::RequestSend;
        let bump = |c: &AtomicU64| { c.fetch_add(1, Ordering::Relaxed); };
        match sent {
            RequestSend::Local => {}
            RequestSend::Handed { waited } => {
                bump(&self.direct);
                if waited { bump(&self.room_waits); }
            }
            RequestSend::ViaShard { unconnected } => {
                bump(&self.via_shard);
                if unconnected { bump(&self.via_shard_unconnected); }
            }
            RequestSend::NotSent => bump(&self.not_sent),
        }
    }

    /// The `GET /stats` object.
    #[cfg(any(feature = "gateway", test))]
    pub(crate) fn to_json(&self) -> serde_json::Value {
        let n = |c: &AtomicU64| c.load(Ordering::Relaxed);
        serde_json::json!({
            "direct": n(&self.direct),
            "room_waits": n(&self.room_waits),
            "via_shard": n(&self.via_shard),
            "via_shard_unconnected": n(&self.via_shard_unconnected),
            "not_sent": n(&self.not_sent),
        })
    }
}

/// A call's claim on its reply: registered in `ctx.rpc_pending` **before** the request is emitted, and removed when
/// dropped — on a reply, a timeout, or the caller's future being cancelled.
///
/// The reply interceptor claims a `rpc.result` / `bulk.result` on its correlation nonce (first 8 bytes of the
/// payload, LE) **and** its sender being `target`; a reply from any other node leaves the registration in place
/// (counted in `SystemStats::rpc_reply_sender_mismatches`). A reply that finds no registration is not stored for a
/// registration made later: it falls through to the local fan-out (`deliver_locally`, so any `signal_handlers`
/// subscriber to the result kind still sees it), and a caller that registers afterwards never receives it.
///
/// Registering first is the point. Until the #642 door-test flake was traced, the caller emitted and then
/// registered, on the reasoning that registration happens before the caller's first yield. That holds on one
/// thread only: a provider on **this** node receives the request synchronously inside `emit_signal`, and on a
/// multi-threaded runtime its serve task runs on another worker at once, so it could answer before the caller
/// registered — the reply was not claimed and the caller waited out its whole timeout although the handler ran.
///
/// The guard owns its entry and only its entry. Registration draws a nonce no live call holds (re-drawing on a
/// collision rather than overwriting another call's entry), and the entry carries a process-unique registration id
/// that `Drop` compares before removing — so a guard whose entry the interceptor already claimed cannot remove a
/// later call that drew the same nonce.
pub(crate) struct PendingReply<'a> {
    ctx:          &'a TaskCtx,
    nonce:        u64,
    registration: u64,
    target:       NodeId,
    rx:           Option<tokio::sync::oneshot::Receiver<Signal>>,
}

/// Registration ids for [`PendingReply`]: unique per process, never reused.
static REGISTRATIONS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

impl<'a> PendingReply<'a> {
    /// Register for the reply to a call to `target`, with a nonce from `draw` that no live call holds. Put
    /// [`nonce`](Self::nonce) in the request and emit it after this.
    pub(crate) fn register(ctx: &'a TaskCtx, target: &NodeId, draw: impl FnMut() -> u64) -> Self {
        let (tx, rx) = tokio::sync::oneshot::channel();
        let (nonce, registration) = enter_pending(ctx, target, super::ReplyTo::Once(tx), draw);
        Self { ctx, nonce, registration, target: target.clone(), rx: Some(rx) }
    }

    /// The correlation nonce this call's request carries.
    pub(crate) fn nonce(&self) -> u64 { self.nonce }

    /// Await the reply until `deadline`: its payload with the 8-byte nonce prefix stripped, or why there is none.
    pub(crate) async fn wait(mut self, deadline: tokio::time::Instant) -> Result<Bytes, RpcError> {
        let Some(rx) = self.rx.take() else { return Err(RpcError::Timeout) };
        match tokio::time::timeout_at(deadline, rx).await {
            Ok(Ok(sig)) if sig.sender == self.target => answered(&sig),
            _ => Err(RpcError::Timeout),
        }
    }
}

impl Drop for PendingReply<'_> {
    fn drop(&mut self) {
        leave_pending(self.ctx, self.nonce, self.registration);
    }
}

/// What came back under a call's nonce: its reply, the word of the target's new process that it did not run it, or the target's that it is full.
fn answered(sig: &Signal) -> Result<Bytes, RpcError> {
    if &*sig.kind == mycelium_core::process::PROCESS_IS { return Err(RpcError::CalleeRestarted); }
    if &*sig.kind == mycelium_core::busy::CALL_BUSY { return Err(RpcError::Busy); }
    if &*sig.kind == signal_kind::CALL_REFUSED { return Err(RpcError::Refused(Box::new(Refusal::read(&sig.payload[8..])))); }
    Ok(sig.payload.slice(8..))
}

/// A correlation nonce: never 0, and one that no callee can work out from those it was given: whoever holds it can answer the call.
pub(crate) fn draw_nonce() -> u64 {
    mycelium_core::sim_seam::rng_u64_from("call-nonce", 1)
}

/// Register `to` for the replies of `target` under a nonce from `draw` that no live call holds: the nonce, and the id
/// that lets its owner alone remove it.
fn enter_pending(ctx: &TaskCtx, target: &NodeId, to: super::ReplyTo, mut draw: impl FnMut() -> u64) -> (u64, u64) {
    let registration = REGISTRATIONS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let mut pending = ctx.rpc_pending.lock().unwrap_or_else(|e| e.into_inner());
    let nonce = loop {
        let nonce = draw();
        if !pending.contains_key(&nonce) {
            break nonce;
        }
    };
    pending.insert(nonce, (target.clone(), to, registration, mycelium_core::sim_seam::mono_now_ns(), 0));
    (nonce, registration)
}

/// The call registered under `nonce` is about to be sent to `target` under `name`: its entry keeps the process it is for, whose word alone is believed that it
/// did not run it.
pub(crate) fn goes_to(ctx: &TaskCtx, target: &NodeId, nonce: u64, name: mycelium_core::framing::CallName) {
    use mycelium_core::framing::CallName;
    let process = match name {
        CallName::Process(p) | CallName::Again(p) => p,
        _ if *target == ctx.node_id => ctx.names.mine(),
        _ => mycelium_core::ops::known_process(ctx, target).unwrap_or_else(|| {
            // Not this call's any more, but the next one's.
            mycelium_core::ops::seek_process(ctx, target);
            0
        }),
    };
    if let Some(entry) = ctx.rpc_pending.lock().unwrap_or_else(|e| e.into_inner()).get_mut(&nonce) { entry.4 = process; }
}

fn leave_pending(ctx: &TaskCtx, nonce: u64, registration: u64) {
    let mut pending = ctx.rpc_pending.lock().unwrap_or_else(|e| e.into_inner());
    if pending.get(&nonce).is_some_and(|(_, _, held, ..)| *held == registration) {
        pending.remove(&nonce);
    }
}

/// **The replies to every copy of one call that is sent more than once** (`gateway_caller::call_until_known`). Each copy
/// has a nonce of its own, registered before it is sent, and stays registered until this is dropped: a second reply to a
/// copy is handed on too.
pub(crate) struct Replies<'a> {
    ctx:    &'a TaskCtx,
    target: NodeId,
    tx:     mpsc::Sender<Signal>,
    rx:     mpsc::Receiver<Signal>,
    /// Each copy's nonce and registration, in the order they were sent.
    copies: Vec<(u64, u64)>,
}

/// How many replies wait for the caller to read them. It reads at once, and there are a handful of copies.
const REPLIES_WAITING: usize = 64;

impl<'a> Replies<'a> {
    pub(crate) fn new(ctx: &'a TaskCtx, target: &NodeId) -> Self {
        let (tx, rx) = mpsc::channel(REPLIES_WAITING);
        Self { ctx, target: target.clone(), tx, rx, copies: Vec::new() }
    }

    /// Register one more copy: the nonce its request carries.
    pub(crate) fn register(&mut self) -> u64 {
        let copy = enter_pending(self.ctx, &self.target, super::ReplyTo::Every(self.tx.clone()), draw_nonce);
        self.copies.push(copy);
        copy.0
    }

    /// Hear a further reply to a copy sent before under `nonce`, whose first reply has been read. Nothing, where another call has drawn the number since.
    pub(crate) fn hear_again(&mut self, nonce: u64) {
        let registration = REGISTRATIONS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let mut pending = self.ctx.rpc_pending.lock().unwrap_or_else(|e| e.into_inner());
        pending.entry(nonce).or_insert_with(|| (self.target.clone(), super::ReplyTo::Every(self.tx.clone()), registration, mycelium_core::sim_seam::mono_now_ns(), 0));
        drop(pending);
        // Another's entry has another registration, and is left alone when this is dropped.
        self.copies.push((nonce, registration));
    }

    /// The next reply, and which copy it answers. Waits for ever where none comes. Cancel-safe.
    pub(crate) async fn next(&mut self) -> (usize, Result<Bytes, RpcError>) {
        loop {
            // Never closed: this holds a sender.
            let Some(sig) = self.rx.recv().await else { return std::future::pending().await };
            let nonce = sig.payload.get(..8).and_then(|b| b.try_into().ok()).map(u64::from_le_bytes);
            if let Some(copy) = self.copies.iter().position(|(n, _)| Some(*n) == nonce) {
                return (copy, answered(&sig));
            }
        }
    }
}

impl Drop for Replies<'_> {
    fn drop(&mut self) {
        for (nonce, registration) in &self.copies {
            leave_pending(self.ctx, *nonce, *registration);
        }
    }
}

/// Test hook (§9 O14, #869's round 2): how many requests each node's `rpc_rx` receivers have put through the provider's
/// check.
#[cfg(all(test, feature = "gateway", feature = "tls"))]
pub(crate) mod enforce_hooks {
    static CHECKED: std::sync::LazyLock<papaya::HashMap<String, std::sync::Arc<std::sync::atomic::AtomicU64>>> =
        std::sync::LazyLock::new(papaya::HashMap::new);

    pub(super) fn note(node: &crate::node_id::NodeId) {
        let c = std::sync::Arc::clone(CHECKED.pin().get_or_insert_with(node.to_string(), Default::default));
        c.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    }

    /// How many requests `node`'s receivers have checked.
    #[cfg_attr(not(feature = "compliance"), allow(dead_code))] // read by `call_cancel_tests`
    pub(crate) fn checked(node: &crate::node_id::NodeId) -> u64 {
        CHECKED.pin().get(&node.to_string()).map_or(0, |c| c.load(std::sync::atomic::Ordering::SeqCst))
    }
}

/// Test hook: run between a call's emission and its wait for the reply, per calling node — in `rpc_call_framed` and
/// `bulk_call_ctx` both, so each path's register-before-emit order has a deterministic regression.
#[cfg(test)]
pub(crate) mod after_emit {
    use crate::node_id::NodeId;
    use std::sync::Arc;

    pub(crate) type Hook = Arc<dyn Fn() + Send + Sync>;
    static HOOKS: std::sync::LazyLock<papaya::HashMap<String, Hook>> = std::sync::LazyLock::new(papaya::HashMap::new);

    pub(crate) fn run(node: &NodeId) {
        let hook = HOOKS.pin().get(&node.to_string()).cloned();
        if let Some(hook) = hook {
            hook();
        }
    }

    pub(crate) fn set(node: &NodeId, hook: Hook) { HOOKS.pin().insert(node.to_string(), hook); }

    pub(crate) fn clear(node: &NodeId) { HOOKS.pin().remove(&node.to_string()); }
}

impl std::fmt::Display for RpcError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            RpcError::Timeout => f.write_str("rpc call timed out — no reply from target"),
            RpcError::ContextTooLarge => f.write_str("rpc call not sent — the caller envelope with its mandate is over the size limit"),
            RpcError::Refused(r) => write!(f, "the target refused the call ({}): {}", r.reason, r.message),
            RpcError::Busy => f.write_str("the target is full and did not run the call; it may be sent again"),
            RpcError::CalleeRestarted => f.write_str("rpc call unanswered — the target restarted; its last process may have run the call, its new one did not"),
            RpcError::NotSent => f.write_str("rpc call not sent — no queue toward the target took the request before the timeout (this node's writer to it stayed full); nothing ran there"),
        }
    }
}

impl std::error::Error for RpcError {}

/// `rpc_respond` logic operating on [`TaskCtx`] directly.
///
/// Used by callers that hold an `Arc<TaskCtx>` rather than a full `GossipAgent`
/// (e.g. MCP task functions). [`ServiceHandle::rpc_respond`](crate::ServiceHandle::rpc_respond) delegates here.
pub(crate) fn rpc_respond_ctx(ctx: &TaskCtx, request: &RpcRequest, result: impl Into<Bytes>) {
    respond(ctx, request, result.into(), Answer::Result);
}

/// **The node refuses `request`**: `body` ([`caller_refusal_body`], `ProviderRefusal::rpc_body`) goes under a kind of its own, and the caller has
/// [`RpcError::Refused`]. By the shared path alone: the sender of a request refused at its receive boundary is not proven.
pub(crate) fn rpc_refuse_ctx(ctx: &TaskCtx, request: &RpcRequest, body: impl Into<Bytes>) {
    respond(ctx, request, body.into(), Answer::Refusal);
}

/// How an answer goes.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Answer {
    Result,
    Refusal,
    /// A result, with a copy on the control lane.
    #[cfg(all(feature = "gateway", feature = "tls"))]
    OnTheLane,
}

/// [`rpc_respond_ctx`] for the reply to a request of a **control kind** (B1): the reply goes by the shared path as
/// always, and a copy rides the control lane back to the request's sender
/// ([`emit_signal_control`](mycelium_core::ops::emit_signal_control) with `ReplyTo`). **Call it only for a request
/// that passed its receive boundary** — its envelope verified and its `via` its sender (#832's round-3 review): the
/// request's `sender` is not authenticated by the signal layer, and a reply to a forged one must not make this node
/// dial an address of the forger's choosing. A receive-boundary refusal is answered with [`rpc_respond_ctx`], by the
/// shared path only.
#[cfg(all(feature = "gateway", feature = "tls"))] // its one caller, `call_cancel`, is
pub(crate) fn rpc_respond_control(ctx: &TaskCtx, request: &RpcRequest, result: impl Into<Bytes>) {
    respond(ctx, request, result.into(), Answer::OnTheLane);
}

fn respond(ctx: &TaskCtx, request: &RpcRequest, result_bytes: Bytes, how: Answer) {
    // `Bytes::slice` **asserts** `end <= len`, so an under-length payload panicked here — and the
    // panic was remotely reachable through item 7's own refusal path: a 0–7 byte signal on a kind a
    // provider serves fails `verify` with `Missing`, and the refusal branch in `RpcRequestRx::recv`
    // answers by calling this, killing the provider's serve task for good. A correlation nonce we
    // never received cannot be echoed, so there is nothing to answer to: drop it rather than die.
    // Found by the Phase-C adversarial audit (items 1+2+7).
    if request.0.payload.len() < 8 {
        tracing::warn!(
            kind = %request.kind(), sender = %request.sender(), len = request.0.payload.len(),
            "rpc_respond: payload is shorter than the 8-byte correlation nonce; dropping the reply"
        );
        return;
    }
    // I4: a receiver that declared it stops on a lapse, answering well after its call's authority lapsed, is counted.
    #[cfg(all(feature = "gateway", feature = "tls"))]
    super::provider_enforcement::assess_answer(ctx, request);
    // §9 O14: the first reply to a remembered frame is what its exact repeats are answered. A refusal is not kept: the entry is given up with the
    // request, and a repeat is checked, and refused, anew.
    #[cfg(all(feature = "gateway", feature = "tls"))]
    if how != Answer::Refusal && let Some(lead) = &request.1.1 {
        lead.answered(&result_bytes);
    }
    let nonce_bytes = request.0.payload.slice(..8);
    let mut buf = BytesMut::with_capacity(8 + result_bytes.len());
    buf.put_slice(&nonce_bytes);
    buf.put(result_bytes);
    #[cfg(all(feature = "gateway", feature = "tls"))]
    if how == Answer::OnTheLane {
        let _ = mycelium_core::ops::emit_signal_control(
            ctx,
            Arc::from(signal_kind::RPC_RESULT),
            request.0.sender.clone(),
            buf.freeze(),
            mycelium_core::control_lane::ControlFrame::ReplyTo(&request.0),
        );
        return;
    }
    let kind = if how == Answer::Refusal { signal_kind::CALL_REFUSED } else { signal_kind::RPC_RESULT };
    mycelium_core::ops::emit_reply(ctx, Arc::from(kind), request.0.sender.clone(), request.0.process, buf.freeze());
}

/// Core `rpc_call` logic operating on [`TaskCtx`] directly — **the node's own action**.
///
/// On a node that promises envelopes (a gateway,
/// [`gateway_caller::promises_envelopes`](super::gateway_caller::promises_envelopes)) the payload
/// is wrapped in the node's signed *self* envelope first, so a provider can tell this call from a
/// raw gateway emission shaped like one (review finding 1). On another node with `[tls]` the call says that it is the node's own act, and the connection
/// shows whose it is; it is signed only where it turns to the relays ([`OwnCall`](super::gateway_caller::OwnCall)). [`ServiceHandle::rpc_call`](crate::ServiceHandle::rpc_call) delegates
/// here; gateway dispatch on a client's behalf uses [`rpc_call_framed`] with the client's envelope.
pub(crate) async fn rpc_call_ctx(
    ctx:     &TaskCtx,
    target:  NodeId,
    kind:    Arc<str>,
    payload: Bytes,
    timeout: Duration,
) -> Result<Bytes, RpcError> {
    let begun = mycelium_core::sim_seam::mono_instant();
    let left = || timeout.saturating_sub(mycelium_core::sim_seam::mono_instant().saturating_duration_since(begun));
    if super::gateway_caller::promises_envelopes(&ctx.config) {
        let _ = name_for(ctx, &target, timeout).await;
        let framed = super::gateway_caller::frame_self(ctx, &target, &kind, payload);
        return super::gateway_caller::call_until_known(ctx, target, kind, framed, left(), || false).await;
    }
    if super::gateway_caller::shows_who_calls(ctx) {
        let name = if target == ctx.node_id { mycelium_core::framing::CallName::StraightOnly } else { name_for(ctx, &target, timeout).await };
        let own = super::gateway_caller::OwnCall::new(ctx, &target, &kind, payload, name);
        return super::gateway_caller::call_as_itself(ctx, target, kind, own, left()).await;
    }
    rpc_call_framed(ctx, target, kind, payload, timeout).await
}

/// The node's own envelope around `payload` for `target`, as [`rpc_call_ctx`] wraps it: signed once here, so a caller
/// that re-sends the result sends **the same signed bytes** (§9 O14). The bare payload only on a mesh without
/// `[tls]`, where the node promises no envelopes.
#[cfg(all(feature = "gateway", feature = "tls"))] // its one caller, `call_cancel`, is
pub(crate) fn frame_own(ctx: &TaskCtx, target: &NodeId, kind: &str, payload: Bytes) -> Bytes {
    if super::gateway_caller::promises_envelopes(&ctx.config) || super::gateway_caller::shows_who_calls(ctx) {
        super::gateway_caller::frame_self(ctx, target, kind, payload)
    } else {
        payload
    }
}

/// [`rpc_call_framed`] for a request of a **control kind** (B1, `mycelium_core::control_lane::CONTROL_KINDS`): the
/// request goes by the shared path as always, and the same encoded frame rides the control lane to `target`, so it
/// waits behind no gossip in this node's writer or the target's reader. `framed` is [`frame_own`]'s: a re-send passes
/// the same bytes, and only the correlation nonce differs (§9 O14).
#[cfg(all(feature = "gateway", feature = "tls"))] // its one caller, `call_cancel`, is
pub(crate) async fn rpc_call_framed_control(
    ctx:     &TaskCtx,
    target:  NodeId,
    kind:    Arc<str>,
    framed:  Bytes,
    timeout: Duration,
) -> Result<Bytes, RpcError> {
    call_framed(ctx, target, kind, framed, timeout, true).await
}

/// `rpc_call` over an already-framed payload (a client envelope from the gateway, or a self
/// envelope from [`rpc_call_ctx`]); prepends only the correlation nonce.
pub(crate) async fn rpc_call_framed(
    ctx:     &TaskCtx,
    target:  NodeId,
    kind:    Arc<str>,
    payload: Bytes,
    timeout: Duration,
) -> Result<Bytes, RpcError> {
    call_framed(ctx, target, kind, payload, timeout, false).await
}

/// Most a call waits for the name of its target's process, where no link to it stands or, under `[tls]`, at all; and no more than half the call's own time.
const ASK_MS: u64 = 1_000;

/// **The process of `target` a call names** ([`name_for_call`](mycelium_core::ops::name_for_call)). A caller that signs asks before it signs: the
/// envelope then says what the node knows.
pub(crate) async fn name_for(ctx: &TaskCtx, target: &NodeId, timeout: Duration) -> mycelium_core::framing::CallName {
    let half = u64::try_from(timeout.as_millis() / 2).unwrap_or(u64::MAX);
    mycelium_core::ops::name_for_call(ctx, target, half.min(ASK_MS)).await
}

/// Hand the request of `nonce` on toward `target`; `again`: the same payload has been sent before, under another nonce. `false`: no queue took it within `wait`, and nothing left this node.
///
/// #864: the request is this node's own, so it waits for room toward the target — up to the call's own timeout — instead
/// of being dropped on a full writer queue behind this node's own gossip.
///
/// `own`: for a call that is not signed, its name and what relays are given.
#[allow(clippy::too_many_arguments)] // one call's
pub(crate) async fn send_request(ctx: &TaskCtx, target: &NodeId, kind: Arc<str>, nonce: u64, payload: Bytes, wait: Duration, again: bool, own: Option<(mycelium_core::framing::CallName, mycelium_core::framing::Sealed)>) -> bool {
    // The name it was signed for, or, with no envelope, one chosen now: once for the call either way, since a copy sent again is the same bytes.
    let begun = mycelium_core::sim_seam::mono_instant();
    let (name, sealed) = match (own, super::gateway_caller::named_in(&payload)) {
        (Some((name, sealed)), _) => (name, Some(sealed)),
        (None, Some(name)) => (name, None),
        (None, None) => (name_for(ctx, target, wait).await, None),
    };
    // A copy of what was sent before is not the only one of its call. One that names nobody has gone straight only, and does so again.
    let name = match name {
        mycelium_core::framing::CallName::Process(process) if again => mycelium_core::framing::CallName::Again(process),
        name => name,
    };
    goes_to(ctx, target, nonce, name);
    // The caller's time runs on: the frame is held no longer than it waits.
    let wait = wait.saturating_sub(mycelium_core::sim_seam::mono_instant().saturating_duration_since(begun));
    let under_nonce = move |payload: Bytes| {
        let mut buf = BytesMut::with_capacity(8 + payload.len());
        buf.put_u64_le(nonce);
        buf.put(payload);
        buf.freeze()
    };
    let wait_ms = u64::try_from(wait.as_millis()).unwrap_or(u64::MAX);
    let sealed = sealed.map(|s| mycelium_core::framing::Sealed::new(move || under_nonce(s.bytes())));
    let sent = mycelium_core::ops::emit_request(ctx, kind, target.clone(), under_nonce(payload), wait_ms, name, sealed).await;
    ctx.request_sends.note(sent);
    let handed_on = sent != mycelium_core::ops::RequestSend::NotSent;
    #[cfg(test)]
    if handed_on {
        after_emit::run(&ctx.node_id);
    }
    handed_on
}

/// When a wait for a reply that begins now is over.
pub(crate) fn ends_in(timeout: Duration) -> tokio::time::Instant { tokio::time::Instant::now() + timeout }

async fn call_framed(
    ctx:     &TaskCtx,
    target:  NodeId,
    kind:    Arc<str>,
    payload: Bytes,
    timeout: Duration,
    lane:    bool,
) -> Result<Bytes, RpcError> {
    // Registered before the request leaves: a provider on this node can answer before `emit_signal` returns.
    let reply = PendingReply::register(ctx, &target, draw_nonce);

    let deadline = ends_in(timeout);
    if lane {
        let frame = match super::gateway_caller::named_in(&payload) {
            Some(mycelium_core::framing::CallName::Process(name)) => mycelium_core::control_lane::ControlFrame::RequestFor(name),
            Some(_) => mycelium_core::control_lane::ControlFrame::RequestFor(0),
            None => mycelium_core::control_lane::ControlFrame::Request,
        };
        let mut buf = BytesMut::with_capacity(8 + payload.len());
        buf.put_u64_le(reply.nonce());
        buf.put(payload);
        goes_to(ctx, &target, reply.nonce(), match frame {
            mycelium_core::control_lane::ControlFrame::RequestFor(name) if name != 0 => mycelium_core::framing::CallName::Process(name),
            _ => mycelium_core::framing::CallName::AsKnown,
        });
        let _ = mycelium_core::ops::emit_signal_control(ctx, kind, target.clone(), buf.freeze(), frame);
        #[cfg(test)]
        after_emit::run(&ctx.node_id);
    } else if !send_request(ctx, &target, kind, reply.nonce(), payload, timeout, false, None).await {
        return Err(RpcError::NotSent);
    }

    #[cfg(feature = "metrics")]
    let rpc_start = std::time::Instant::now();
    let result = reply.wait(deadline).await;
    #[cfg(feature = "metrics")]
    metrics::histogram!("gossip_rpc_latency_ms").record(rpc_start.elapsed().as_secs_f64() * 1000.0);
    result
}

/// The reply `rpc_rx` sends for a caller-context refusal: JSON with the message and a machine-readable `reason`
/// ([`CallerError::code`]), so a requester can tell a transient refusal from a permanent one (#564). Built with
/// `json!` — the error text can carry quotes (a serde message, a caller's `via`), and an unescaped body was not JSON.
pub(crate) fn caller_refusal_body(e: &super::gateway_caller::CallerError) -> Vec<u8> {
    serde_json::json!({ "error": format!("caller context refused: {e}"), "reason": e.code() })
        .to_string()
        .into_bytes()
}

/// For a test that asks what the node said, and not how it came: a refusal as the body it was sent with.
#[cfg(test)]
#[allow(dead_code)] // by the features of the build
pub(crate) trait Said {
    fn said(self) -> Self;
}

#[cfg(test)]
impl Said for Result<Bytes, RpcError> {
    fn said(self) -> Self {
        match self {
            Err(RpcError::Refused(r)) => Ok(r.body().into()),
            answer => answer,
        }
    }
}

#[cfg(test)]
mod tests {
    /// #564's review: the refusal body is JSON whatever the error text holds, and names its reason.
    #[test]
    fn a_caller_refusal_body_is_json_with_a_reason() {
        use super::super::gateway_caller::CallerError;
        let body = caller_refusal_body(&CallerError::Malformed(r#"invalid type: string "x", expected u8"#.into()));
        let v: serde_json::Value = serde_json::from_slice(&body).expect("valid JSON");
        assert_eq!(v["reason"], "malformed");
        assert!(v["error"].as_str().unwrap().contains(r#""x""#));
        let v: serde_json::Value = serde_json::from_slice(&caller_refusal_body(&CallerError::UnknownSigner)).unwrap();
        assert_eq!(v["reason"], "unknown_signer");
    }

    use super::*;
    use crate::signal::SignalScope;
    use crate::{GossipAgent, GossipConfig, NodeId};
    use bytes::Bytes;
    use std::{sync::Arc, time::Duration};

    /// **A reply to a call on this node arrives, whenever the provider answers** (the #642 door-test flake).
    /// `rpc_call_framed` emitted the request and only then registered for its reply. A provider on this node
    /// receives the request synchronously inside `emit_signal`, and on a multi-threaded runtime its serve task
    /// runs on another worker at once — so it could answer before the caller had registered, the reply
    /// interceptor found no pending call and the reply was lost; the caller waited out its whole timeout
    /// although the handler ran. The hook holds the caller after its emission until the provider has answered,
    /// which is that interleaving made certain.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_reply_sent_before_the_caller_waits_still_reaches_it() {
        let port = alloc_port();
        let id = NodeId::new("127.0.0.1", port).unwrap();
        let mut cfg = GossipConfig::default();
        cfg.bind_port = port;
        let agent = Arc::new(GossipAgent::new(id.clone(), cfg));
        agent.start().await.unwrap();

        let (answered_tx, answered_rx) = std::sync::mpsc::channel::<()>();
        let answered_rx = std::sync::Mutex::new(answered_rx);
        after_emit::set(&id, Arc::new(move || {
            let _ = answered_rx.lock().unwrap().recv_timeout(Duration::from_secs(5));
        }));
        let responder = Arc::clone(&agent);
        let mut rx = responder.service().rpc_rx("self.echo");
        tokio::spawn(async move {
            while let Some(req) = rx.recv().await {
                responder.service().rpc_respond(&req, req.payload());
                let _ = answered_tx.send(());
            }
        });

        let result = agent.service().rpc_call(id.clone(), "self.echo", Bytes::from_static(b"here"), Duration::from_secs(2)).await;
        after_emit::clear(&id);
        assert_eq!(result, Ok(Bytes::from_static(b"here")), "the provider answered before the caller waited");
        assert!(agent.task_ctx.rpc_pending.lock().unwrap().is_empty(), "nothing is left registered");
        agent.shutdown().await;
    }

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
    async fn test_rpc_round_trip() {
        let (agent_a, agent_b) = agent_pair();
        agent_a.start().await.unwrap();
        agent_b.start().await.unwrap();
        tokio::time::sleep(Duration::from_millis(50)).await;

        let node_b = agent_b.node_id().clone();

        let responder = Arc::clone(&agent_b);
        let mut rx = responder.service().rpc_rx("echo"); // registered before the spawn: the call below cannot outrun it
        tokio::spawn(async move {
            if let Some(req) = rx.recv().await {
                responder.service().rpc_respond(&req, req.payload());
            }
        });

        let result = agent_a.service().rpc_call(
            node_b,
            "echo",
            Bytes::from_static(b"hello"),
            Duration::from_secs(2),
        ).await;

        assert!(result.is_ok(), "expected Ok, got {result:?}");
        assert_eq!(result.unwrap(), Bytes::from_static(b"hello"));

        agent_a.shutdown().await;
        agent_b.shutdown().await;
    }

    /// **A registration owns its entry and only its entry.** Two calls whose draws collide get distinct nonces — the
    /// second re-draws rather than overwriting the first's entry, which would have stranded the first caller — and a
    /// guard whose entry the reply interceptor has already claimed does not remove a later call that drew the same
    /// nonce: `Drop` removed by nonce alone, so the later call's entry went with it and its reply was not claimed.
    #[test]
    fn a_registration_removes_only_its_own_entry() {
        let port = alloc_port();
        let mut cfg = GossipConfig::default();
        cfg.bind_port = port;
        let agent = GossipAgent::new(NodeId::new("127.0.0.1", port).unwrap(), cfg);
        let ctx = &agent.task_ctx;
        let target = NodeId::new("127.0.0.1", crate::test_util::refusing_port()).unwrap();

        // A forced collision at registration: the second draw repeats the first nonce.
        let mut draws = [7u64, 7, 8].into_iter();
        let mut draw = move || draws.next().expect("no more than three draws");
        let first = PendingReply::register(ctx, &target, &mut draw);
        let second = PendingReply::register(ctx, &target, &mut draw);
        assert_eq!((first.nonce(), second.nonce()), (7, 8), "the colliding draw was re-drawn");
        assert_eq!(ctx.rpc_pending.lock().unwrap().len(), 2, "neither entry was overwritten");
        drop(second);

        // The interceptor claims the first call's entry (a reply arrived); a later call draws the freed nonce.
        assert!(ctx.rpc_pending.lock().unwrap().remove(&7).is_some());
        let later = PendingReply::register(ctx, &target, || 7);
        drop(first);
        assert!(ctx.rpc_pending.lock().unwrap().contains_key(&7), "the claimed guard left the later call's entry");
        drop(later);
        assert!(ctx.rpc_pending.lock().unwrap().is_empty(), "each guard removed its own entry");
    }

    /// A caller whose future is dropped before its reply — a `select!` that took another branch, an outer timeout —
    /// leaves nothing registered. Until registration became a guard the entry was removed only after the wait
    /// returned, so a cancelled call left its nonce in `rpc_pending` for the life of the node.
    #[tokio::test]
    async fn a_cancelled_call_leaves_nothing_registered() {
        let port = alloc_port();
        let mut cfg = GossipConfig::default();
        cfg.bind_port = port;
        let agent = GossipAgent::new(NodeId::new("127.0.0.1", port).unwrap(), cfg);
        agent.start().await.unwrap();
        let ghost = NodeId::new("127.0.0.1", crate::test_util::refusing_port()).unwrap();
        let service = agent.service();
        let call = service.rpc_call(ghost, "noop", Bytes::from_static(b"ping"), Duration::from_secs(30));
        assert!(tokio::time::timeout(Duration::from_millis(100), call).await.is_err(), "the caller gave up first");
        assert!(agent.task_ctx.rpc_pending.lock().unwrap().is_empty(), "the cancelled call is no longer registered");
        agent.shutdown().await;
    }

    #[tokio::test]
    async fn test_rpc_timeout() {
        let port = alloc_port();
        let id = NodeId::new("127.0.0.1", port).unwrap();
        let mut cfg = GossipConfig::default();
        cfg.bind_port = port;
        let agent = Arc::new(GossipAgent::new(id, cfg));
        agent.start().await.unwrap();

        let ghost = NodeId::new("127.0.0.1", crate::test_util::refusing_port()).unwrap();
        let result = agent.service().rpc_call(
            ghost,
            "noop",
            Bytes::from_static(b"ping"),
            Duration::from_millis(150),
        ).await;

        assert_eq!(result, Err(RpcError::Timeout));
        assert!(agent.task_ctx.rpc_pending.lock().unwrap().is_empty(), "a timed-out call is no longer registered");
        agent.shutdown().await;
    }

    /// **A reply emitted with `emit_signal_async` reaches the caller on this node.** The reply interceptor ran in
    /// `emit_signal` and `emit_signal_ordered` but not in `emit_signal_async` — the fast path was added to the first
    /// two (fecd36e1) and the third was never given it — so a co-located provider answering through the awaiting
    /// emitter (`MeshHandle::emit_async`) delivered its `rpc.result` to the fan-out, where no caller listens, and
    /// the caller waited out its timeout.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_reply_emitted_by_the_awaiting_emitter_reaches_a_caller_on_this_node() {
        let port = alloc_port();
        let id = NodeId::new("127.0.0.1", port).unwrap();
        let mut cfg = GossipConfig::default();
        cfg.bind_port = port;
        let agent = Arc::new(GossipAgent::new(id.clone(), cfg));
        agent.start().await.unwrap();

        let mut rx = agent.task_ctx.signal_handlers.register(Arc::from("self.async.echo"));
        let responder = Arc::clone(&agent);
        tokio::spawn(async move {
            while let Some(req) = rx.recv().await {
                // The request's payload is `nonce || body`; echoed whole, it is a well-formed `rpc.result`.
                let _ = mycelium_core::ops::emit_signal_async(
                    &responder.task_ctx, Arc::from(signal_kind::RPC_RESULT),
                    SignalScope::Individual(req.sender.clone()), req.payload.clone(),
                ).await;
            }
        });

        let result = agent.service().rpc_call(id, "self.async.echo", Bytes::from_static(b"async"), Duration::from_secs(2)).await;
        assert_eq!(result, Ok(Bytes::from_static(b"async")), "the awaiting emitter's reply was claimed");
        agent.shutdown().await;
    }

    #[tokio::test]
    async fn test_rpc_nonce_isolation() {
        let (agent_a, agent_b) = agent_pair();
        agent_a.start().await.unwrap();
        agent_b.start().await.unwrap();
        tokio::time::sleep(Duration::from_millis(50)).await;

        let node_b = agent_b.node_id().clone();

        let responder = Arc::clone(&agent_b);
        let mut rx = responder.service().rpc_rx("tagged"); // registered before the spawn: the call below cannot outrun it
        tokio::spawn(async move {
            while let Some(req) = rx.recv().await {
                responder.service().rpc_respond(&req, req.payload());
            }
        });

        let b1 = node_b.clone();
        let b2 = node_b.clone();
        let a1 = Arc::clone(&agent_a);
        let a2 = Arc::clone(&agent_a);
        let (r1, r2) = tokio::join!(
            async move { a1.service().rpc_call(b1, "tagged", Bytes::from_static(b"call-one"), Duration::from_secs(2)).await },
            async move { a2.service().rpc_call(b2, "tagged", Bytes::from_static(b"call-two"), Duration::from_secs(2)).await },
        );

        assert_eq!(r1.unwrap(), Bytes::from_static(b"call-one"));
        assert_eq!(r2.unwrap(), Bytes::from_static(b"call-two"));

        agent_a.shutdown().await;
        agent_b.shutdown().await;
    }

    /// Finding (26): `RpcRequestRx::recv` said it returns `None` at shutdown and did not — its
    /// sender lives in the handler table, which the receiver's own `Arc<TaskCtx>` keeps alive, so
    /// the channel never closed. `replica_sync::serve`, spawned by every node at start and detached,
    /// therefore held the whole context after `shutdown()` and after the agent was dropped.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_stopped_agent_frees_its_task_context() {
        let port = alloc_port();
        let mut cfg = GossipConfig::default();
        cfg.bind_port = port;
        let agent = GossipAgent::new(NodeId::new("127.0.0.1", port).unwrap(), cfg);
        agent.start().await.unwrap();
        // A serve loop of the caller's own, the shape every companion uses.
        let mut rx = agent.service().rpc_rx("leak.probe");
        let serve = tokio::spawn(async move { while rx.recv().await.is_some() {} });
        let weak = Arc::downgrade(&agent.task_ctx);
        agent.shutdown().await;
        drop(agent);
        tokio::time::timeout(Duration::from_secs(5), serve).await
            .expect("rpc_rx must return None once the agent has shut down").unwrap();
        let mut freed = false;
        for _ in 0..100 {
            if weak.upgrade().is_none() { freed = true; break; }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(freed, "after shutdown() and drop the TaskCtx must be freed; {} strong refs remain",
                weak.strong_count());
    }
}
