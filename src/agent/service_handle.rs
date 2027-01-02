//! Service operations — [`ServiceHandle`].
//!
//! Consolidates point-to-point communication primitives:
//! RPC, bulk transfer, scatter-gather, reliable delivery,
//! persistent mailboxes, and consistent-hash sharding.
//!
//! Obtain a handle via [`GossipAgent::service`](crate::GossipAgent::service).

use crate::capability::CapFilter;
use crate::node_id::NodeId;
use crate::signal::SignalScope;
use bytes::Bytes;
use std::{sync::Arc, time::Duration};
use tokio::task::JoinSet;

use super::TaskCtx;
use super::bulk::{BulkError, bulk_call_ctx};
#[cfg(feature = "gateway")]
use super::bulk::{BulkServeHandle, bulk_serve_rx, bulk_serve_task};
use super::capability_ops::resolve_filter_against_kv;
use super::helpers::emit_signal_async;
use super::mailbox::{deliver_event_ctx, open_mailbox_ctx, MailboxHandle, MeshEvent};
use super::rpc::{rpc_call_ctx, rpc_respond_ctx, RpcError, RpcRequest, RpcRequestRx};
use super::scatter::{ScatterError, ScatterResult};
use super::sharding::{shard_owner, ShardError};
use tokio::sync::mpsc;

/// Domain handle for service / communication operations. Obtained via
/// [`GossipAgent::service()`](crate::GossipAgent::service).
///
/// Covers point-to-point RPC, bulk payload transfer, scatter-gather fan-out,
/// reliable delivery, persistent mailboxes, and consistent-hash sharding.
///
/// The handle is `Clone + Send + Sync` and can be stored, moved across tasks,
/// or captured in closures.
#[derive(Clone)]
pub struct ServiceHandle {
    pub(crate) ctx: Arc<TaskCtx>,
}

impl ServiceHandle {
    // ── RPC ──────────────────────────────────────────────────────────────────

    /// Sends a request to `target` and awaits a single reply.
    ///
    /// Prepends a random 8-byte correlation nonce to `payload`. The responder
    /// calls [`rpc_respond`](Self::rpc_respond) with the original request, which echoes the
    /// nonce back, and the nonce is used to route the reply to this caller.
    ///
    /// Returns `Ok(Bytes)` with the reply payload (nonce stripped), or
    /// `Err(RpcError::Timeout)` if no reply arrives within `timeout`.
    pub async fn rpc_call(
        &self,
        target:  NodeId,
        kind:    impl Into<Arc<str>>,
        payload: impl Into<Bytes>,
        timeout: Duration,
    ) -> Result<Bytes, RpcError> {
        rpc_call_ctx(&self.ctx, target, kind.into(), payload.into(), timeout).await
    }

    /// [`rpc_call`](Self::rpc_call), sent again while `target` answers that it is full and did not run it ([`RpcError::Busy`]): after 100 ms, then after
    /// twice as long each time, to a second at most, until `timeout` is over. Nothing runs twice by it.
    ///
    /// It ends as `Busy` if the target was full every time and the time does not allow another wait: **not run**. It ends as `Timeout`, unknown, only if the
    /// last copy sent was not answered in the time that was left.
    pub async fn rpc_call_when_free(
        &self,
        target:  NodeId,
        kind:    impl Into<Arc<str>>,
        payload: impl Into<Bytes>,
        timeout: Duration,
    ) -> Result<Bytes, RpcError> {
        let (kind, payload) = (kind.into(), payload.into());
        let begun = mycelium_core::sim_seam::mono_now_ns();
        let left = || timeout.saturating_sub(mycelium_core::sim_seam::mono_since(begun));
        let mut pause = 100;
        loop {
            let answer = rpc_call_ctx(&self.ctx, target.clone(), Arc::clone(&kind), payload.clone(), left()).await;
            if answer != Err(RpcError::Busy) || left() <= Duration::from_millis(pause) { return answer; }
            mycelium_core::sim_seam::sleep_ms("rpc/when-free", pause).await;
            pause = (pause * 2).min(1_000);
        }
    }

    /// [`rpc_call`](Self::rpc_call), **acting under a mandate** (Boundary H closure plan C2).
    ///
    /// For a member that calls a provider directly, not through a gateway. The request carries a
    /// self envelope (`principal = node:{self}`) with `mandate`, the JSON of a presented mandate
    /// (`{"grant": …, "possession": …}`: the grant naming this node as holder, and the possession
    /// proof signed with this node's identity key over the call's operation, resource and arguments
    /// digest). A provider that checks mandates (C3) verifies it for itself.
    ///
    /// `resource` names what the call acts on, as the possession proof names it, with the
    /// provider after `@` (e.g. `skill:depot/dispatch@10.0.0.2:7000`). A provider checking mandates
    /// (closure plan C3) derives the resource from the payload where it can (an MCP tool call names
    /// its tool) and otherwise uses this, after confirming it names itself.
    ///
    /// Always framed, whether or not this node runs a gateway: a mandate needs an envelope to travel
    /// in. `Err(RpcError::ContextTooLarge)` if it would not fit; nothing is sent.
    pub async fn rpc_call_with_mandate(
        &self,
        target:   NodeId,
        kind:     impl Into<Arc<str>>,
        payload:  impl Into<Bytes>,
        mandate:  &serde_json::Value,
        resource: &str,
        timeout:  Duration,
    ) -> Result<Bytes, RpcError> {
        use super::gateway_caller::{frame_with_context_and_mandate, node_principal};
        let kind = kind.into();
        let begun = mycelium_core::sim_seam::mono_instant();
        let _ = super::rpc::name_for(&self.ctx, &target, timeout).await;
        let timeout = timeout.saturating_sub(mycelium_core::sim_seam::mono_instant().saturating_duration_since(begun));
        let framed = frame_with_context_and_mandate(
            &self.ctx,
            &target,
            &kind,
            &node_principal(&self.ctx.node_id),
            &[],
            payload.into(),
            Some(mandate),
            Some(resource),
        )
        .ok_or(RpcError::ContextTooLarge)?;
        super::gateway_caller::call_until_known(&self.ctx, target, kind, framed, timeout, || false).await
    }

    /// [`rpc_call`](Self::rpc_call) **on a gateway client's behalf** — the one dispatch every
    /// gateway door uses, for a route a companion mounts with `with_http_routes`.
    ///
    /// `caller` is what the auth layer resolved for the HTTP request (axum's
    /// `Extension<ResolvedPrincipal>`). The call carries the
    /// client's signed caller context, so the provider's `request_principal` is
    /// `Client(<the bearer's principal>)` — never this node; with no context to carry it is refused
    /// (`GatewayDispatchError::MissingContext`) rather than dispatched as the node. A protected kind through this path still
    /// needs [`GossipAgent::gateway_preflight`](crate::GossipAgent::gateway_preflight) first, as
    /// `/mcp` and `/a2a` run it.
    #[cfg(feature = "gateway")]
    pub async fn rpc_call_as(
        &self,
        caller:  Option<&super::gateway_caller::ResolvedPrincipal>,
        target:  NodeId,
        kind:    impl Into<Arc<str>>,
        payload: impl Into<Bytes>,
        timeout: Duration,
    ) -> Result<Bytes, super::gateway_caller::GatewayDispatchError> {
        super::gateway_caller::gateway_rpc_call(&self.ctx, caller, target, kind.into(), payload.into(), timeout).await
    }

    /// Sends a reply to an incoming RPC request.
    ///
    /// Echoes the correlation nonce from `request` back to the caller and emits
    /// `"rpc.result"` as `SignalScope::Individual(request.sender())`.
    ///
    /// A `skill.invoke`, `mcp.invoke` or `llm.invoke` whose authority has lapsed is answered `cancelled` in place of `result`
    /// ([`RpcRequest::authority_lapsed`]).
    pub fn rpc_respond(&self, request: &RpcRequest, result: impl Into<Bytes>) {
        let result = result.into();
        #[cfg(all(feature = "gateway", feature = "tls"))]
        let result = match super::provider_enforcement::answer_or_cancelled(request, result) {
            Ok(result) => result,
            Err(refusal) => return super::rpc::rpc_refuse_ctx(&self.ctx, request, refusal),
        };
        rpc_respond_ctx(&self.ctx, request, result);
    }

    /// Refuses an incoming RPC request, which has not run: its caller has [`RpcError::Refused`] with `reason`, a stable name of yours, and `message`, a
    /// sentence; a client of a gateway has a `403`. What [`rpc_respond`](Self::rpc_respond) sends is the call's result, also where it tells of an error.
    ///
    /// Three reasons are the node's own, and not for you: `unknown_signer` and `sender_not_shown`, at which the caller's node sends the call again, and
    /// `cancelled`, which says that the call may have run.
    pub fn rpc_refuse(&self, request: &RpcRequest, reason: &str, message: &str) {
        super::rpc::rpc_refuse_ctx(&self.ctx, request, super::rpc::Refusal::new(reason, message).body());
    }

    /// Returns a typed receiver for incoming RPC requests of `kind`.
    ///
    /// **An `mcp.invoke` server answers with its own bytes only.** A gateway gives a grant's use back when the provider
    /// node refuses before running — JSON-RPC `-32022`, its message beginning `caller context refused` — so a server
    /// that forwards another party's reply in that shape (a tool's, a bridged server's) reopens that give-back: the
    /// effect could run under the grant twice. Rewrite such a reply into a tool error first, as the node's own bridge
    /// does (identity-and-lifecycle I1).
    pub fn rpc_rx(&self, kind: impl Into<Arc<str>>) -> RpcRequestRx {
        RpcRequestRx {
            rx: self.ctx.signal_handlers.register(kind.into()),
            ctx: Arc::clone(&self.ctx),
            #[cfg(all(feature = "gateway", feature = "tls"))]
            pending: super::provider_enforcement::DeferredChecks::new(&self.ctx),
            #[cfg(all(feature = "gateway", feature = "tls"))]
            closed: false,
            stops_on_lapse: false,
            #[cfg(all(feature = "gateway", feature = "tls"))]
            repeats: None,
        }
    }

    // ── Bulk ─────────────────────────────────────────────────────────────────

    /// Sends a large payload to `target` via HTTP staging rather than the signal mesh.
    ///
    /// Stages the payload locally and sends a lightweight ticket over the mesh;
    /// the target fetches the actual bytes directly from this node's HTTP server (over `https` when
    /// this node's gateway serves TLS, verified by this node's IP address).
    ///
    /// # Errors
    ///
    /// - [`BulkError::NoHttpPort`] — this node serves no `/bulk/{id}`.
    /// - [`BulkError::PayloadTooLarge`] — over this node's `max_bulk_payload_bytes`; nothing sent.
    /// - [`BulkError::Refused`] — the target refused the call for who made it. Where it only did not hold this node's key yet, the call has been sent again
    ///   for some seconds before.
    /// - [`BulkError::Timeout`] — no `bulk.result` before `timeout`. **It can be permanent:** a
    ///   responder that refuses the fetch (a payload over *its* cap, this node's certificate not
    ///   verifying there, no roots for an `https` ticket, a responder too old for one) sends nothing
    ///   back, so a retry is not always right; the responder logs and counts the reason
    ///   (`SystemStats::bulk_fetches_refused`). That refusal is not reported back.
    pub async fn bulk_call(
        &self,
        target:  NodeId,
        kind:    impl Into<Arc<str>>,
        payload: impl Into<Bytes>,
        timeout: Duration,
    ) -> Result<Bytes, BulkError> {
        bulk_call_ctx(&self.ctx, target, kind.into(), payload.into(), timeout).await
    }

    /// Reads a staged bulk payload by nonce without removing it.
    ///
    /// Used by application HTTP handlers to serve `GET /bulk/{nonce}` requests.
    pub fn bulk_staging_get(&self, nonce: u64) -> Option<Bytes> {
        self.ctx.bulk_transport.get(nonce)
    }

    /// Overrides the HTTP port used when advertising staged bulk payloads.
    pub fn set_bulk_serving_port(&self, port: u16) {
        self.ctx.bulk_transport.set_http_port(port);
    }

    /// Whether the server behind [`set_bulk_serving_port`](Self::set_bulk_serving_port) serves
    /// `https` (external review R7). The default follows `GossipConfig::gateway_tls`; an application
    /// serving `/bulk/{id}` from its own TLS server sets it, and its tickets then tell the responder to
    /// fetch over TLS, verifying the server's certificate by this node's IP address.
    pub fn set_bulk_serving_https(&self, https: bool) {
        self.ctx.bulk_transport.set_https(https);
    }

    /// Registers a handler for incoming bulk calls of a given `kind`.
    ///
    /// Spawns a background task. The handler's receiver is registered before this returns, so a
    /// ticket that arrives as soon as it has returned is served. The returned [`BulkServeHandle`]
    /// cancels the task when dropped.
    #[cfg(feature = "gateway")]
    pub fn bulk_serve<F, Fut>(
        &self,
        kind:    impl Into<Arc<str>>,
        handler: F,
    ) -> BulkServeHandle
    where
        F: Fn(NodeId, Bytes) -> Fut + Send + Sync + 'static,
        Fut: std::future::Future<Output = Bytes> + Send + 'static,
    {
        let (cancel_tx, cancel_rx) = tokio::sync::oneshot::channel();
        let ctx         = Arc::clone(&self.ctx);
        let shutdown_rx = self.ctx.shutdown_tx.subscribe();
        let kind: Arc<str> = kind.into();
        let handler = Arc::new(handler);
        let rx = bulk_serve_rx(&self.ctx, &kind);
        tokio::spawn(bulk_serve_task(ctx, kind, handler, rx, cancel_rx, shutdown_rx));
        BulkServeHandle { _cancel: cancel_tx }
    }

    // ── Scatter-gather ───────────────────────────────────────────────────────

    /// Fans out `payload` to every node in `targets` concurrently and collects replies.
    ///
    /// Returns as soon as `min_ok` successful replies arrive; remaining in-flight
    /// calls are cancelled. Returns `Err(ScatterError::InsufficientReplies)` when
    /// fewer than `min_ok` replies arrive before `timeout`.
    pub async fn scatter_gather(
        &self,
        targets:  Vec<NodeId>,
        kind:     impl Into<Arc<str>>,
        payload:  impl Into<Bytes>,
        timeout:  Duration,
        min_ok:   usize,
    ) -> Result<Vec<ScatterResult>, ScatterError> {
        let kind:    Arc<str> = kind.into();
        let payload: Bytes    = payload.into();
        let ctx = Arc::clone(&self.ctx);

        let mut js: JoinSet<(NodeId, Result<Bytes, RpcError>)> = JoinSet::new();
        for target in targets {
            let c = Arc::clone(&ctx);
            let k = Arc::clone(&kind);
            let p = payload.clone();
            let t = target.clone();
            js.spawn(async move {
                let res = rpc_call_ctx(&c, t.clone(), k, p, timeout).await;
                (t, res)
            });
        }

        let mut results = Vec::new();
        while let Some(join_res) = js.join_next().await {
            if let Ok((node_id, Ok(reply))) = join_res {
                results.push(ScatterResult { node_id, payload: reply });
                if results.len() >= min_ok {
                    js.abort_all();
                    break;
                }
            }
        }

        if results.len() >= min_ok {
            Ok(results)
        } else {
            Err(ScatterError::InsufficientReplies { got: results.len(), needed: min_ok })
        }
    }

    // ── Reliable delivery ────────────────────────────────────────────────────

    /// Sends `payload` to `target` and waits for an explicit ACK.
    ///
    /// The receiver calls `rpc_respond(&req, b"")` to acknowledge.
    /// Returns [`AckResult::Timeout`](crate::AckResult::Timeout) if no ACK arrives within `timeout`, and at once where the target refuses the call:
    /// [`rpc_call`](Self::rpc_call) tells the two apart, and the gateway's door answers a refusal with its reason.
    pub async fn emit_reliable(
        &self,
        target:  NodeId,
        kind:    impl Into<Arc<str>>,
        payload: impl Into<Bytes>,
        timeout: Duration,
    ) -> super::overlay_reliable::AckResult {
        use super::overlay_reliable::AckResult;
        match rpc_call_ctx(&self.ctx, target, kind.into(), payload.into(), timeout).await {
            Ok(_)                  => AckResult::Acknowledged,
            // `rpc_call_ctx` never returns `ContextTooLarge` (only `rpc_call_with_mandate` can); an
            // unsent call is unacknowledged either way.
            Err(RpcError::Timeout | RpcError::ContextTooLarge | RpcError::NotSent | RpcError::CalleeRestarted | RpcError::Busy | RpcError::Refused(_)) => AckResult::Timeout,
        }
    }

    // ── Mailbox ──────────────────────────────────────────────────────────────

    /// Delivers an event to `target`'s mailbox.
    ///
    /// Writes to the gossip KV store at `mailbox/{target}/{kind}/{hlc:016x}/{sender}` — the sender segment keeps
    /// two nodes' events at one HLC stamp apart (ER1). A target before this release reads such an event with
    /// `hlc_ts == 0`: upgrade receivers before or with senders.
    /// Returns `true` if the write was queued for gossip propagation.
    pub fn deliver_event(
        &self,
        target:  &NodeId,
        kind:    impl Into<Arc<str>>,
        payload: impl Into<Bytes>,
    ) -> bool {
        deliver_event_ctx(
            &self.ctx,
            &self.ctx.node_id,
            target,
            kind.into(),
            payload.into(),
        )
    }

    /// Opens a mailbox for events of `kind` addressed to this node.
    ///
    /// Spawns a background watcher task that drains events in HLC order into
    /// the returned `Receiver<MeshEvent>`. The [`MailboxHandle`] cancels the
    /// watcher on drop.
    pub fn open_mailbox(
        &self,
        kind:     impl Into<Arc<str>>,
        capacity: usize,
    ) -> (MailboxHandle, mpsc::Receiver<MeshEvent>) {
        let shutdown_rx = self.ctx.shutdown_tx.subscribe();
        open_mailbox_ctx(
            Arc::clone(&self.ctx),
            &self.ctx.node_id,
            kind.into(),
            capacity,
            shutdown_rx,
        )
    }

    // ── Sharding ─────────────────────────────────────────────────────────────

    /// Returns the deterministic shard owner for `shard_key` among providers
    /// matching `filter` in the local capability view.
    ///
    /// Uses a consistent-hash ring over `NodeId::id_hash()`.
    /// Returns `None` when no providers match the filter.
    pub fn shard_for(&self, shard_key: &str, filter: &CapFilter) -> Option<NodeId> {
        let providers = resolve_filter_against_kv(&self.ctx, filter, super::capability_ops::Door::Caller);
        shard_owner(shard_key, &providers)
    }

    /// Routes `payload` to the consistent-hash owner for `shard_key`.
    ///
    /// Resolves the shard owner then emits with `SignalScope::Individual(owner)`.
    /// Returns `Ok(owner_node_id)` on success, `Err(ShardError::NoProviders)` when
    /// the filter matches nothing.
    pub async fn emit_sharded(
        &self,
        kind:      impl Into<Arc<str>>,
        shard_key: &str,
        filter:    &CapFilter,
        payload:   impl Into<Bytes>,
    ) -> Result<NodeId, ShardError> {
        let owner = self.shard_for(shard_key, filter)
            .ok_or(ShardError::NoProviders)?;
        let _ = emit_signal_async(
            &self.ctx,
            kind.into(),
            SignalScope::Individual(owner.clone()),
            payload.into(),
        ).await;
        Ok(owner)
    }
}
