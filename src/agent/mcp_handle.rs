//! MCP (Model Context Protocol) bridge — [`McpHandle`].
//!
//! Obtain a handle via [`GossipAgent::mcp()`](crate::GossipAgent::mcp).

use std::sync::Arc;
use bytes::Bytes;
use tokio::sync::oneshot;

use super::TaskCtx;
use super::mcp::{McpToolHandle, run_mcp_tool_task};
#[cfg(feature = "gateway")]
use {
    serde_json::json,
    super::mcp::{BridgeFailure, BridgeTransport, Bridged, McpError, McpClientHandle, MAX_BRIDGED_TOOLS, MAX_BRIDGED_TOOL_NAME, run_mcp_client_task},
};
use crate::signal::signal_kind;

/// Why [`McpHandle::register_mcp_tool_unstoppable_vacant`] registered nothing (security review SR10).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum McpToolRefused {
    /// Another registration of the name — not one of the caller's own — is live on this node, and keeps it.
    Held,
    /// The write was refused: the schema too large for a gossip frame, the store at its cap, or the node shutting down.
    NotWritten,
}

impl std::fmt::Display for McpToolRefused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Held => "the MCP tool name is held on this node by another registration",
            Self::NotWritten => "the MCP tool registration was not written (too large, the store full, or shutting down)",
        })
    }
}

impl std::error::Error for McpToolRefused {}

/// Why [`McpHandle::register_gateway_hosted`] registered nothing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Unregistered {
    /// Another registration of the name is live on this node: the one holding it (the newest).
    Held(u64),
    /// The write was refused: the schema too large for a gossip frame, the store at its cap, or the node shutting down.
    NotWritten,
}

/// Domain handle for MCP (Model Context Protocol) tool registration and client bridging.
/// Obtained via [`GossipAgent::mcp()`](crate::GossipAgent::mcp).
///
/// Covers server-role tool registration (`register_mcp_tool`) and client-role
/// bridging of external MCP servers into the Mycelium mesh (`connect_mcp_server`).
///
/// The handle is `Clone + Send + Sync` and can be stored, moved across tasks,
/// or captured in closures.
#[derive(Clone)]
pub struct McpHandle {
    pub(crate) ctx: Arc<TaskCtx>,
}

impl McpHandle {
    /// Registers an MCP tool on this node and returns a lifetime handle.
    ///
    /// Writes `schema` under `tools/{name}/{node_id}` in the KV store so any
    /// node in the cluster can discover the tool via `scan_prefix("tools/")`.
    /// Subscribes to incoming `"mcp.invoke"` signals and routes calls whose
    /// `params.name` matches `name` to `handler`.
    ///
    /// Drop the returned [`McpToolHandle`] to tombstone the KV entry and stop
    /// the handler task.
    ///
    /// # Arguments
    ///
    /// * `name`    — tool name, unique per node for clean call demux.
    /// * `schema`  — MCP `inputSchema` JSON Schema object.
    /// * `handler` — async fn `(serde_json::Value) -> Result<serde_json::Value, String>`.
    ///
    /// # Example
    ///
    /// ```no_run
    /// # use mycelium::{GossipAgent, GossipConfig, NodeId};
    /// # let agent = GossipAgent::new(NodeId::new("127.0.0.1", 7000).unwrap(), GossipConfig::default());
    /// let _handle = agent.mcp().register_mcp_tool(
    ///     "add",
    ///     serde_json::json!({
    ///         "type": "object",
    ///         "properties": {
    ///             "a": {"type": "number"},
    ///             "b": {"type": "number"},
    ///         },
    ///         "required": ["a", "b"],
    ///     }),
    ///     |args| async move {
    ///         let sum = args["a"].as_f64().unwrap_or(0.0)
    ///                 + args["b"].as_f64().unwrap_or(0.0);
    ///         Ok(serde_json::json!(sum))
    ///     },
    /// );
    /// ```
    pub fn register_mcp_tool<F, Fut>(
        &self,
        name:    impl Into<Arc<str>>,
        schema:  serde_json::Value,
        handler: F,
    ) -> McpToolHandle
    where
        F: Fn(serde_json::Value) -> Fut + Send + Sync + 'static,
        Fut: std::future::Future<Output = Result<serde_json::Value, String>> + Send + 'static,
    {
        self.register_mcp_tool_with_principal(name, schema, move |_who, args| handler(args))
    }

    /// [`register_mcp_tool`](Self::register_mcp_tool), with the handler also told **who is
    /// calling** (v3 item 7): the gateway client behind a verified
    /// [`GatewayCaller`](crate::GatewayCaller) context (`RequestPrincipal::Client`) or, for a
    /// direct in-mesh `rpc_call`, the sending node (`RequestPrincipal::Node`). A context that
    /// fails verification never reaches the handler — the task answers a JSON-RPC error
    /// (`-32022`) instead. Use this to enforce an allowlist inside a tool, or to attribute its
    /// effects to the client rather than to the gateway node.
    pub fn register_mcp_tool_with_principal<F, Fut>(
        &self,
        name:    impl Into<Arc<str>>,
        schema:  serde_json::Value,
        handler: F,
    ) -> McpToolHandle
    where
        F: Fn(crate::RequestPrincipal, serde_json::Value) -> Fut + Send + Sync + 'static,
        Fut: std::future::Future<Output = Result<serde_json::Value, String>> + Send + 'static,
    {
        self.register_mcp_tool_with_call(name, schema, move |call, args| handler(call.principal, args))
    }

    /// Like [`register_mcp_tool_with_principal`](Self::register_mcp_tool_with_principal), with
    /// the whole [`McpCall`](crate::McpCall): the principal **and the mandate the request carried**,
    /// so a tool that commits at a destination can compose its effect
    /// (`mycelium_effects::Composition::from_call`) on the gateway path and on a member's own
    /// mandated direct call alike. The mandate is carried, not verified here — enforcement
    /// verified it before the handler ran when it is on, and a destination verifies it for itself.
    pub fn register_mcp_tool_with_call<F, Fut>(
        &self,
        name:    impl Into<Arc<str>>,
        schema:  serde_json::Value,
        handler: F,
    ) -> McpToolHandle
    where
        F: Fn(crate::McpCall, serde_json::Value) -> Fut + Send + Sync + 'static,
        Fut: std::future::Future<Output = Result<serde_json::Value, String>> + Send + 'static,
    {
        self.register_tool(name, schema, handler, true)
    }

    /// [`register_mcp_tool`](Self::register_mcp_tool), for a handler that **hands its work to something it cannot
    /// stop** — a hosted component's guest call, which is never interrupted once begun, or a task the handler spawns
    /// for itself. Dropping such a handler's future (what this node does when a call's authority lapses or the call
    /// is cancelled) stops nothing, so at an enforcing provider a call **under a cancellable rule is refused**
    /// (JSON-RPC -32031, `data.detail` `door_cannot_stop`) rather than admitted where a cancel would claim to stop
    /// it (identity-and-lifecycle I4; the maintainer's decision of 2026-11-15). Under any other rule the tool is
    /// served exactly as `register_mcp_tool` serves it.
    pub fn register_mcp_tool_unstoppable<F, Fut>(
        &self,
        name:    impl Into<Arc<str>>,
        schema:  serde_json::Value,
        handler: F,
    ) -> McpToolHandle
    where
        F: Fn(serde_json::Value) -> Fut + Send + Sync + 'static,
        Fut: std::future::Future<Output = Result<serde_json::Value, String>> + Send + 'static,
    {
        self.register_tool(name, schema, move |_call, args| handler(args), false)
    }

    /// [`register_mcp_tool_unstoppable`](Self::register_mcp_tool_unstoppable), **only into a vacant name**: registered
    /// only if no registration of the name other than one of `own` is live on this node — checked and registered under
    /// one hold of the registrations' lock ([`HeldKey::register_written_vacant`]), as a gateway-hosted tool and a
    /// declared `[[mcp_bridge]]` register (security review SR10). What the wasm host's catalogue bridge registers an
    /// installed `tool/{name}` with: a name the node already serves — the operator's declared bridge, the
    /// application's native tool — stays theirs.
    ///
    /// `own` lists the caller's own earlier registrations of the name (their ids), which do not count as holding it: a
    /// reinstall of the same tool registers while its predecessor, dropped, is still withdrawing. On return the ids in
    /// `own` that are no longer live have been removed and, when this registered, its id has been pushed — so the
    /// caller keeps one list per name and it never grows past the registrations still live. `on_withdrawn` runs once
    /// this registration has been withdrawn (its handle dropped, or the node shut down), and not at all when nothing was
    /// registered; the wasm host forgets the id then.
    ///
    /// **The registration is yielding** ([`Vacancy::Yielding`]): the operator's declared `[[mcp_bridge]]` treats it as
    /// vacant and registers over it, whichever came first — the operator's declaration outranks a catalogue install —
    /// and the newest registration (the bridge's) then serves the name. This one stands by and, withdrawn, writes nothing
    /// over the bridge's. A native or gateway-hosted registration does not displace it.
    ///
    /// `Err(`[`McpToolRefused::Held`]`)` when another registration holds the name; `Err(`[`McpToolRefused::NotWritten`]`)`
    /// when nothing was registered (the schema too large for a gossip frame, the store at its cap, or the node shutting
    /// down). Nothing is left registered either way, so nothing is withdrawn.
    ///
    /// [`HeldKey::register_written_vacant`]: mycelium_core::kv_persist::HeldKey::register_written_vacant
    /// [`Vacancy::Yielding`]: mycelium_core::kv_persist::Vacancy::Yielding
    pub fn register_mcp_tool_unstoppable_vacant<F, Fut>(
        &self,
        name:    impl Into<Arc<str>>,
        schema:  serde_json::Value,
        handler: F,
        own:     &mut Vec<u64>,
        on_withdrawn: impl FnOnce() + Send + 'static,
    ) -> Result<McpToolHandle, McpToolRefused>
    where
        F: Fn(serde_json::Value) -> Fut + Send + Sync + 'static,
        Fut: std::future::Future<Output = Result<serde_json::Value, String>> + Send + 'static,
    {
        let name: Arc<str> = name.into();
        let kv_key = format!("tools/{}/{}", name, self.ctx.node_id);
        own.retain(|id| self.ctx.core.soft_state_holders.is_live(&kv_key, *id));
        let vacancy = Some((own.as_slice(), mycelium_core::kv_persist::Vacancy::Yielding));
        match self.register_tool_as(name, schema, move |_call, args| handler(args), false, vacancy, false, Some(Box::new(on_withdrawn))) {
            Ok((handle, id)) => {
                own.push(id);
                Ok(handle)
            }
            Err(Unregistered::Held(_)) => Err(McpToolRefused::Held),
            Err(Unregistered::NotWritten) => Err(McpToolRefused::NotWritten),
        }
    }

    fn register_tool<F, Fut>(
        &self,
        name:    impl Into<Arc<str>>,
        schema:  serde_json::Value,
        handler: F,
        stops:   bool,
    ) -> McpToolHandle
    where
        F: Fn(crate::McpCall, serde_json::Value) -> Fut + Send + Sync + 'static,
        Fut: std::future::Future<Output = Result<serde_json::Value, String>> + Send + 'static,
    {
        // An unconditional registration is never refused (only a vacant one is): the inert handle is never returned.
        self.register_tool_as(name, schema, handler, stops, None, false, None)
            .map(|(handle, _)| handle)
            .unwrap_or_else(|_| McpToolHandle { _cancel: oneshot::channel().0 })
    }

    /// **A gateway-hosted tool's registration** (#974): [`register_tool`](Self::register_tool), **only if no
    /// registration of the name other than `own` is live on this node** — checked and registered under one hold of the
    /// registrations' lock ([`HeldKey::register_written_vacant`]), so two registrants racing for a vacant name cannot
    /// both take it. Without it the newest registration would serve the name (ER10), so a second registrant took the
    /// first one's calls (decision 2). `own` names the registration a stream of the same principal takes over (#974's
    /// review, finding 2): the new one becomes the newest and serves the name, and the old one, withdrawn when its
    /// stream ends, writes nothing over it.
    ///
    /// `schema` carries the [`GATEWAY_HOSTED`](super::mcp::GATEWAY_HOSTED) marker, and the tool's loop serves only a
    /// call this node's own gateway dispatched (#974's review, finding 1). Returns the handle and the registration's
    /// id. `Err` when the name is held, or when nothing was registered (the schema too large for a gossip frame, the
    /// store at its cap, or the node shutting down); nothing is left registered either way.
    ///
    /// [`HeldKey::register_written_vacant`]: mycelium_core::kv_persist::HeldKey::register_written_vacant
    #[cfg(feature = "gateway")]
    pub(crate) fn register_gateway_hosted<F, Fut>(
        &self,
        name:    impl Into<Arc<str>>,
        schema:  serde_json::Value,
        handler: F,
        stops:   bool,
        own:     &[u64],
    ) -> Result<(McpToolHandle, u64), Unregistered>
    where
        F: Fn(crate::McpCall, serde_json::Value) -> Fut + Send + Sync + 'static,
        Fut: std::future::Future<Output = Result<serde_json::Value, String>> + Send + 'static,
    {
        self.register_tool_as(name, schema, handler, stops, Some((own, mycelium_core::kv_persist::Vacancy::Plain)), true, None)
    }

    #[allow(clippy::too_many_arguments)] // the tool, its handler, and the three ways a door registers it (vacancy, hosting, its withdrawal hook)
    fn register_tool_as<F, Fut>(
        &self,
        name:    impl Into<Arc<str>>,
        schema:  serde_json::Value,
        handler: F,
        stops:   bool,
        vacant:  Option<(&[u64], mycelium_core::kv_persist::Vacancy)>,
        gateway_hosted: bool,
        on_withdrawn: Option<super::mcp::OnWithdrawn>,
    ) -> Result<(McpToolHandle, u64), Unregistered>
    where
        F: Fn(crate::McpCall, serde_json::Value) -> Fut + Send + Sync + 'static,
        Fut: std::future::Future<Output = Result<serde_json::Value, String>> + Send + 'static,
    {
        let name: Arc<str>   = name.into();
        let kv_key: Arc<str> = Arc::from(
            format!("tools/{}/{}", name, self.ctx.node_id).as_str(),
        );
        let value = Bytes::from(schema.to_string().into_bytes());
        // #974's sixth review: a vacant-only registration that will be refused allocates nothing — no `mcp.invoke`
        // receiver (whose registration clones the kind's sender list and evicts its client serve streams) — so a
        // client looping refused opens costs a lookup each. The registration below decides again, under its lock.
        if let Some((own, _)) = vacant {
            if let Some(holder) = self.ctx.core.soft_state_holders.holder_other_than(&kv_key, own) {
                return Err(Unregistered::Held(holder));
            }
            if kv_key.len() + value.len() > mycelium_core::framing::MAX_KV_WRITE_BYTES {
                return Err(Unregistered::NotWritten);
            }
        }
        let (cancel_tx, cancel_rx) = oneshot::channel::<()>();
        let shutdown_rx = self.ctx.shutdown_tx.subscribe();
        let ctx         = Arc::clone(&self.ctx);
        let rx          = self.ctx.signal_handlers.register(Arc::from(signal_kind::MCP_INVOKE));

        // The marker first: a gateway must never see this tool before it can see that this node enforces the caller
        // context (#794's review, K2).
        super::gateway_caller::publish_caller_context_marker(&self.ctx);
        // One registration of the name on this node (ER10): the key carries the newest registration's schema, only
        // the newest one's loop serves the name, and dropping this handle withdraws only what this one promised.
        let held = if let Some((own, vacancy)) = vacant {
            // The receiver registered above goes with `rx` when this returns (a registration that raced in after the
            // check): dropped, it is pruned like any closed one.
            let held = match mycelium_core::kv_persist::HeldKey::register_written_vacant_as(&self.ctx.core, kv_key, value, own, vacancy) {
                Ok((held, _)) => held,
                Err(holder) => return Err(Unregistered::Held(holder)),
            };
            // Id 0: refused at the write (too large, the store full, the gate closed) — it holds nothing.
            if held.registration_id() == 0 {
                return Err(Unregistered::NotWritten);
            }
            held
        } else {
            mycelium_core::kv_persist::HeldKey::register_written(&self.ctx.core, kv_key, value)
        };

        let id = held.registration_id();
        self.ctx.spawn_task(run_mcp_tool_task(
            ctx, cancel_rx, shutdown_rx, held, name, rx, handler, stops, gateway_hosted, on_withdrawn,
        ));
        Ok((McpToolHandle { _cancel: cancel_tx }, id))
    }

    /// Connects to an external MCP server at `server_url`, discovers its tools,
    /// and bridges them into the Mycelium mesh.
    ///
    /// 1. Sends `initialize` to handshake with the server.
    /// 2. Sends `tools/list` to enumerate available tools.
    /// 3. Writes each tool's schema under `tools/{name}/{node_id}` in the KV store.
    /// 4. Subscribes to `"mcp.invoke"` and proxies matching calls to the server
    ///    via HTTP `tools/call`.
    ///
    /// Drop the returned [`McpClientHandle`] to tombstone all KV entries and
    /// stop the proxy task.
    ///
    /// # Errors
    ///
    /// Returns `Err(McpError::Transport(...))` if the HTTP handshake or tool
    /// discovery fails.
    #[cfg(feature = "gateway")]
    pub async fn connect_mcp_server(
        &self,
        server_url: impl Into<String>,
    ) -> Result<McpClientHandle, McpError> {
        // Every redirect re-checked against the same policy (realignment repairs R3): the gate in `connect_bridged`
        // covers the first URL, and a redirect is a destination too.
        let transport = BridgeTransport::plain(crate::agent::egress_client::build_or_none(
            crate::agent::egress_client::with_policy(&self.ctx.config.egress),
        ));
        let server_url = server_url.into();
        self.connect_bridged(server_url.clone(), transport, None, None)
            .await
            .map(|b| b.handle)
            .map_err(|f| f.to_mcp_error(&super::mcp::url_origin(&server_url)))
    }

    /// What `connect_mcp_server` does, over `transport`, with each handshake and list request bounded by `timeout`
    /// (none: unbounded, as `connect_mcp_server` has always been) — shared with a declared bridge (`[[mcp_bridge]]`,
    /// `mcp_declared`), which adds its credential through the transport. One bridging path, not two.
    ///
    /// `declared` (a declared bridge's, #905's review, A and 4): **the server proposes names, the node decides.** With
    /// it, a name is registered only if no registration other than this bridge's own earlier ones (`declared` lists
    /// those, with their ids — the current one and any retiring predecessor still live) is live on this node — a native tool's, another bridge's — so a bridge never displaces
    /// another source of a name, and the first registered keeps it — **except an installed catalogue tool's** (yielding,
    /// security review SR10's review, M2): the operator's declaration outranks it and registers over it, whichever came
    /// first, and each such name is returned in `Bridged::displaced`; at most [`MAX_BRIDGED_TOOLS`] names, each at most
    /// [`MAX_BRIDGED_TOOL_NAME`] bytes. Every name skipped is returned in `Bridged::refused`. Without it
    /// (`connect_mcp_server`), a name is registered as before: the newest registration serves it (ER10, §137).
    #[cfg(feature = "gateway")]
    pub(crate) async fn connect_bridged(
        &self,
        server_url: String,
        transport: BridgeTransport,
        timeout: Option<std::time::Duration>,
        declared: Option<&[(Arc<str>, u64)]>,
    ) -> Result<Bridged, BridgeFailure> {
        let origin = super::mcp::url_origin(&server_url);
        // WS3 egress gate: a node-local allowlist may constrain outbound reach.
        // Enforced here at the canonical "twin reaches an external tool server"
        // boundary. Empty allowlist (default) permits all.
        if !self.ctx.config.egress.permits_url(&server_url) {
            return Err(BridgeFailure::EgressDenied);
        }

        // ── Handshake ─────────────────────────────────────────────────────────
        let init_req = json!({
            "jsonrpc": "2.0", "id": 0, "method": "initialize",
            "params": {
                "protocolVersion": "2024-11-05",
                "capabilities": {},
                "clientInfo": {"name": "mycelium", "version": env!("CARGO_PKG_VERSION")},
            },
        });
        transport.post(&server_url, &init_req, timeout).await?;

        // ── Tool discovery ────────────────────────────────────────────────────
        let listed = super::mcp::list_tools(&transport, &server_url, timeout).await?;
        let tools = listed.clone().unwrap_or_default();

        // ── Register tool KV entries ──────────────────────────────────────────
        let node_id = self.ctx.node_id.clone();
        // The marker before any bridged tool's entry (#794's review, K2).
        super::gateway_caller::publish_caller_context_marker(&self.ctx);
        let mut held: Vec<mycelium_core::kv_persist::HeldKey> = Vec::with_capacity(tools.len());
        let mut tool_names: Vec<Arc<str>> = Vec::with_capacity(tools.len());
        let mut registered: Vec<(Arc<str>, u64)> = Vec::with_capacity(tools.len());
        let mut refused: Vec<String> = Vec::new();
        let mut displaced: Vec<String> = Vec::new();

        for tool in &tools {
            let name = match tool["name"].as_str() {
                Some(n) => n,
                None    => continue,
            };
            if declared.is_some() && (name.len() > MAX_BRIDGED_TOOL_NAME || held.len() >= MAX_BRIDGED_TOOLS) {
                refused.push(name.chars().take(MAX_BRIDGED_TOOL_NAME).collect());
                continue;
            }
            let mut schema = tool.get("inputSchema").cloned().unwrap_or(json!({}));
            // The server's own description of the tool, as the schema's top-level `description` — where `tools/list`
            // reads a tool's description, and the shape a hosted WASM tool registers (ER23). Without it a bridged
            // tool was listed with none.
            if let (Some(description), Some(obj)) = (tool.get("description").and_then(|d| d.as_str()), schema.as_object_mut()) {
                obj.insert("description".into(), json!(description));
            }
            let kv_key: Arc<str> = Arc::from(format!("tools/{name}/{node_id}").as_str());
            let value = Bytes::from(schema.to_string().into_bytes());
            let h = match declared {
                // A registration of the name, as a native tool's is (ER10).
                None => mycelium_core::kv_persist::HeldKey::register_written(&self.ctx.core, kv_key, value),
                // Only where no other source holds it (#905's review, A).
                Some(own) => {
                    let own_ids: Vec<u64> = own.iter().filter(|(n, _)| n.as_ref() == name).map(|(_, id)| *id).collect();
                    // SR10's review, M2: an installed catalogue tool's (yielding) registration does not hold the name
                    // against the operator's declaration, which registers over it and, newest, serves the name.
                    match mycelium_core::kv_persist::HeldKey::register_written_vacant_as(
                        &self.ctx.core, kv_key, value, &own_ids, mycelium_core::kv_persist::Vacancy::OverYielding,
                    ) {
                        Ok((h, over)) => {
                            if over {
                                displaced.push(name.to_string());
                            }
                            h
                        }
                        Err(_) => {
                            refused.push(name.to_string());
                            continue;
                        }
                    }
                }
            };
            registered.push((Arc::from(name), h.registration_id()));
            held.push(h);
            tool_names.push(Arc::from(name));
        }

        if held.is_empty() {
            // The origin only: a URL's path and query may carry a secret (#905's review, B).
            tracing::warn!(server = %origin, "MCP server advertised no tools");
        }

        // ── Spawn proxy task ──────────────────────────────────────────────────
        let (cancel_tx, cancel_rx) = oneshot::channel::<super::mcp::Ending>();
        let shutdown_rx = self.ctx.shutdown_tx.subscribe();
        let ctx         = Arc::clone(&self.ctx);
        let rx          = self.ctx.signal_handlers.register(Arc::from(signal_kind::MCP_INVOKE));

        self.ctx.spawn_task(run_mcp_client_task(
            ctx,
            cancel_rx,
            shutdown_rx,
            held,
            tool_names,
            rx,
            server_url,
            transport,
        ));

        Ok(Bridged { handle: McpClientHandle { ending: cancel_tx }, tools: listed, registered, refused, displaced })
    }
}

