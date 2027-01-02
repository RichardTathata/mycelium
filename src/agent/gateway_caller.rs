//! Gateway caller identity inside a domain — v3 contracts axis **item 7**
//! (`docs/plans/v3-contracts-axis.md` §6.4, decision D27).
//!
//! **The gap.** Every gateway-originated dispatch — `POST /mcp` `tools/call`, `POST /a2a`,
//! `/gateway/rpc/call`, `/gateway/scatter`, `/gateway/overlay/emit_reliable`, `/gateway/llm/*` —
//! ran under the **node's** identity: the RPC frame's `sender` was the gateway node, so a
//! provider's `authorized_callers` saw the node and never the HTTP client. A confused deputy,
//! not specific to MCP (the 2026-09-05 `/mcp` fix put the route behind auth; it did not tell the
//! provider who called).
//!
//! **The contract.** On every gateway dispatch the auth layer constructs a [`GatewayCaller`] —
//! three things a provider can verify:
//! 1. the **originating principal** (the resolved bearer / scoped-token / OIDC principal — never
//!    a client-supplied string; `anonymous` on an open gateway);
//! 2. the **gateway acting on its behalf** (this node, `via`, bound in and checked against the
//!    frame's `sender`);
//! 3. the **authority granted for this request** (the scopes the credential holds, intersected
//!    with what the route needs — never more than the credential holds).
//!
//! The context is **constructed only by the auth layer** (`#[non_exhaustive]`, `pub(crate)`
//! builders) and **signed by the node as one statement**: under the `tls` identity the envelope
//! carries one signature of the gateway's identity key, `call/envelope` in the signing envelope
//! (`mycelium_core::sig`), so it is good in this fleet only. It covers
//! `principal ‖ via ‖ scopes ‖ issued_at ‖ sha256(payload) ‖ id ‖ target ‖ kind ‖ resource ‖ sha256(mandates, client signature and exchanged token)` ([`envelope_payload`]): the
//! **id** is the gateway's HLC at framing, the target the one node it is addressed to, and an envelope
//! without either does not parse. A provider admits each `(gateway, issue time, id)` once, at the place it
//! receives the request ([`verify_received`]: `rpc_rx`, the MCP tool loop and bridge, the SDK serve stream,
//! `llm.invoke`, the explain responder), and drops a replay — repeated, or made for another node — without
//! answering. A struct with a principal name and a digest supplied by anyone else is not evidence — the
//! provider verifies the signature under the keys it trusts for `via` (its CA-certified keys, minus
//! revocations) and rejects an unknown signer, an unsigned envelope on an authenticated mesh, a `via` that
//! is not the frame's sender, or an envelope issued outside the freshness window
//! ([`CALLER_CONTEXT_MAX_AGE_MS`] plus the drift bound behind, the drift bound ahead — post-360 row E).
//! **Any rejection denies; nothing ever falls back to the node.**
//!
//! **Where it rides.** Inside the RPC payload, after the 8-byte nonce, so no frame
//! has a field for it: `[0x00 'G' 'W' 'C' 0x01] ‖ u16be len ‖ envelope JSON ‖ application payload`.
//! [`RpcRequest::payload`](super::rpc::RpcRequest::payload) strips it, so every existing
//! provider loop on a node running this code sees exactly the application bytes; the context is
//! read through [`GossipAgent::gateway_caller`] / [`GossipAgent::request_principal`], and
//! **verified at the receive boundary** by `ServiceHandle::rpc_rx`, which answers a refusal itself
//! and never yields a request whose context failed (so every companion loop is covered).
//!
//! **A gateway node's own RPCs carry a self envelope.** A node that runs a gateway
//! publishes marker [`MARKER_PROMISES_ENVELOPES`] and wraps its own `rpc_call`s in a signed
//! `node:{self}` envelope ([`frame_self`]); providers map it back to [`RequestPrincipal::Node`]. That
//! is what makes RPC-shaped bytes sent through a *raw* emission route (`/gateway/signal/emit`)
//! distinguishable from the node's action: they arrive bare from a node that promised an envelope
//! — [`CallerError::Missing`]. Principals are qualified by their issuing authority
//! ([`legacy_token_principal`], [`named_token_principal`], [`positional_token_principal`],
//! [`oidc_principal`]) so two gateways never mint one identity by accident.
//!
//! **The older-provider case.** A node that does not strip the envelope would hand the framed
//! bytes to its handler as if they were the application payload. Every node that enforces the
//! context writes `sys/caller-context/{self} = b"1"` at start; a gateway
//! dispatches to a provider **only** when that marker is present and answers an explicit error
//! otherwise (`GatewayDispatchError::ProviderWithoutContext`). No setting turns this off: a client's call is never
//! dispatched as the node.
//!
//! **Promise strength** (guardrails tier vocabulary). Under `tls`: *HardPrevention* at the
//! provider — a forged or missing attestation is refused where the work happens. Without a `tls`
//! identity the mesh's own sender identity is unauthenticated, so the context is exactly as
//! strong as the frame's `sender`: carried, honoured by `authorized_callers`, but
//! *SelfImposedPrevention* — the envelope says [`CallerAttestation::UnauthenticatedMesh`].
//!
//! **Five-part statement.** *Guarantee:* a provider on a `tls` mesh authorises a gateway-
//! originated call as the resolved client principal, never as the gateway node. *Assumptions:*
//! the gateway node's identity key is the one peers know for it (identity-auth), and the auth
//! layer is the only constructor. *Enforcing component:* [`verify`] on the provider's receive
//! path, reached through `request_principal` / `request_authorized`. *Failure behaviour:* deny
//! with a [`CallerError`]; the gateway refuses a provider without the marker. *Detecting
//! test:* `gateway_caller_tests` in `src/agent/http/gateway_caller_tests.rs` — the four negative cases and the
//! `authorized_callers` gate.

use crate::node_id::NodeId;
use bytes::{BufMut, Bytes, BytesMut};
use serde::{Deserialize, Serialize};
#[cfg(any(feature = "gateway", feature = "compliance", test))]
use std::sync::Arc;
#[cfg(feature = "gateway")]
use std::sync::atomic::{AtomicU64, Ordering};
#[cfg(any(feature = "gateway", test))]
use std::time::Duration;

use super::rpc::RpcError;
use super::rpc::RpcRequest;
use super::TaskCtx;
#[cfg(feature = "tls")]
use mycelium_core::sig;

/// Envelope version carried in the frame magic.
pub const CALLER_CONTEXT_VERSION: u8 = 1;
/// The principal an open gateway (no token model configured, or `/a2a` without a bearer)
/// resolves to. Listing it in `authorized_callers` admits unauthenticated gateway clients — of
/// **every** gateway; anonymity carries no issuer.
pub const PRINCIPAL_ANONYMOUS: &str = "anonymous";

/// `sys/caller-context/{node}` value: this node strips and **verifies** the envelope on its RPC
/// receive path.
pub const MARKER_VERIFIES: &[u8] = b"1";
/// `sys/caller-context/{node}` value: as [`MARKER_VERIFIES`], **and** every RPC this node originates
/// carries an envelope — a client's, or its own signed *self* envelope. A bare RPC-shaped frame from
/// such a node is therefore never the node's own action (review finding 1: a raw `/gateway/signal/emit`
/// of nonce-prefixed bytes used to reach a provider as the gateway node). Written by nodes that run a
/// gateway.
pub const MARKER_PROMISES_ENVELOPES: &[u8] = b"2";

/// Frame magic after the RPC nonce: a leading NUL (no JSON or text payload starts with one),
/// then `GWC`; the fifth byte is the version.
const FRAME_MAGIC_PREFIX: [u8; 4] = [0x00, b'G', b'W', b'C'];
const FRAME_MAGIC: [u8; 5] = [0x00, b'G', b'W', b'C', CALLER_CONTEXT_VERSION];

/// The principal of a bearer that matched the legacy `gateway_auth_token`, qualified by the
/// gateway's identity issuer: `token:{issuer}/legacy`.
pub fn legacy_token_principal(issuer: &str) -> String { format!("token:{issuer}/legacy") }
/// The principal of the `i`-th `gateway_scoped_tokens` entry: `token:{issuer}/#{i}` — positional,
/// so reordering the list moves the identity; prefer named tokens.
pub fn positional_token_principal(issuer: &str, index: usize) -> String { format!("token:{issuer}/#{index}") }
/// The principal of a `gateway_named_tokens` entry: `token:{issuer}/{name}`.
pub fn named_token_principal(issuer: &str, name: &str) -> String { format!("token:{issuer}/{name}") }
/// The node a token principal is of: `token:{node}/…` where the issuer is a node's id, as it is by default. `None` for any other
/// principal, and for an issuer that is a name (`gateway_identity_issuer`), which says nothing of the node it comes from.
fn token_issuer_node(principal: &str) -> Option<NodeId> {
    principal.strip_prefix("token:")?.split('/').next()?.parse().ok()
}

/// The name of [`CallerError::TokenOfAnotherGateway`].
pub(crate) const TOKEN_OF_ANOTHER_GATEWAY: &str = "token_of_another_gateway";

/// The name of [`CallerError::NotANamedGateway`].
pub(crate) const NOT_A_NAMED_GATEWAY: &str = "not_a_named_gateway";

/// Does `principal` name a node other than `via`, which sent it? A node speaks for itself alone, and no gateway for another node: refused
/// at every provider, with a list of gateways or without.
fn of_another_node(via: &NodeId, principal: &str) -> bool {
    principal.starts_with("node:") && principal != node_principal(via)
}

/// Does an envelope of `via` that names a client need `via` to be a named gateway, and is it none? This node speaks for its own
/// clients. Asked of an envelope whose signature holds: without [tls] no sender is known.
fn from_no_named_gateway(ctx: &TaskCtx, via: &NodeId, principal: &str) -> bool {
    via != &ctx.node_id && !principal.starts_with("node:") && !ctx.config.gateways.as_ref().is_some_and(|named| named.contains(via))
}

/// A name that a member wrote, for an answer or a log line: no control character, no line break, and no more of it than a reader needs.
fn shown(principal: &str) -> String {
    let mut out: String = principal.chars().take(128).flat_map(char::escape_debug).collect();
    if principal.chars().nth(128).is_some() {
        out.push('…');
    }
    out
}

/// Is such an envelope refused here, or taken and counted? Refused where the gateways are given, and where this node decides by the
/// caller's name.
fn unnamed_gateways_refused(ctx: &TaskCtx) -> bool {
    #[cfg(all(feature = "gateway", feature = "tls"))]
    if ctx.provider_enforcement.load(std::sync::atomic::Ordering::Acquire) {
        return true;
    }
    ctx.config.gateways.is_some()
}

/// May `node` say that `principal` asked for something? The rule of a call, for a record that `node` signed.
#[cfg(all(feature = "gateway", feature = "tls"))]
pub(crate) fn may_speak_for(ctx: &TaskCtx, node: &NodeId, principal: &str) -> bool {
    !of_another_node(node, principal)
        && token_issuer_node(principal).is_none_or(|of| of == *node)
        && !(unnamed_gateways_refused(ctx) && from_no_named_gateway(ctx, node, principal))
}

/// What a node says at its start, and `mycelium doctor` before it, that is given no gateways: whose word it takes for a client's name.
pub(crate) fn no_gateways_named(ctx: &TaskCtx) -> Option<String> {
    (ctx.config.gateways.is_none() && ctx.config.tls.is_some()).then(|| {
        let then = if unnamed_gateways_refused(ctx) {
            "provider enforcement is on and `gateways` is not set: this node refuses each call that another node sends for a client (not_a_named_gateway)"
        } else {
            "`gateways` is not set: this node takes a client's name from any member"
        };
        format!("{then}. Write the ids of the fleet's gateways into `gateways`, or `gateways = []` if no other node speaks for a client here")
    })
}

/// What became of a call that named a client its sender does not speak for.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Unvouched {
    /// The sender is no named gateway, or named another node: refused.
    Refused,
    /// The sender is no named gateway, and this node takes the call.
    Taken,
    /// The token is another gateway's: refused.
    OtherToken,
}

/// Calls that named a client their sender does not speak for, by the sender: `GET /stats` `calls_from_unnamed_gateways` and
/// `calls_with_another_gateways_token`.
#[derive(Default)]
pub(crate) struct UnnamedGateways {
    /// By sender, one count for each [`Unvouched`]. Past [`Self::MOST`] of them a new one is
    /// counted in `others`.
    by_node: papaya::HashMap<NodeId, [std::sync::atomic::AtomicU64; 3]>,
    others: [std::sync::atomic::AtomicU64; 3],
}

impl UnnamedGateways {
    const MOST: usize = 256;

    fn note(&self, via: &NodeId, principal: &str, what: Unvouched) {
        use std::sync::atomic::Ordering::Relaxed;
        let which = what as usize;
        #[cfg(feature = "metrics")]
        metrics::counter!("mycelium_calls_from_unnamed_gateways_total", "outcome" => match what {
            Unvouched::Refused => "refused",
            Unvouched::Taken => "taken",
            Unvouched::OtherToken => "token_of_another_gateway",
        }).increment(1);
        let by_node = self.by_node.pin();
        let before = if by_node.contains_key(via) || by_node.len() < Self::MOST {
            by_node.get_or_insert_with(via.clone(), Default::default)[which].fetch_add(1, Relaxed)
        } else {
            self.others[which].fetch_add(1, Relaxed)
        };
        // A refusal is logged by the loop that answers it; a call that was taken says so once for each node.
        if before == 0 && what == Unvouched::Taken {
            tracing::warn!(%via, principal = shown(principal), "took a call for a client from a node that is not named as a gateway: set `gateways` to refuse the others");
        }
    }

    #[cfg(any(feature = "gateway", test))]
    fn counts(&self, which: usize) -> std::collections::BTreeMap<String, u64> {
        use std::sync::atomic::Ordering::Relaxed;
        let others = self.others[which].load(Relaxed);
        let by_node = self.by_node.pin();
        let mut of: std::collections::BTreeMap<String, u64> =
            by_node.iter().map(|(node, n)| (node.to_string(), n[which].load(Relaxed))).filter(|(_, n)| *n > 0).collect();
        if others > 0 {
            of.insert("others".into(), others);
        }
        of
    }

    #[cfg(any(feature = "gateway", test))]
    pub(crate) fn to_json(&self) -> serde_json::Value {
        let side = |which: usize| self.counts(which);
        serde_json::json!({ "refused": side(Unvouched::Refused as usize), "taken": side(Unvouched::Taken as usize) })
    }

    /// The refusals of a token another gateway checked, by sender.
    #[cfg(any(feature = "gateway", test))]
    pub(crate) fn other_tokens(&self) -> serde_json::Value {
        serde_json::json!(self.counts(Unvouched::OtherToken as usize))
    }
}

/// The calls this node refused for who calls, by [`CallerError::code`]: `GET /stats` `calls_refused_by_caller`. Each name is one of this
/// program's own, never a text from the frame, so a member adds none. A loop of an application's own is counted where it calls
/// `receive_gateway_caller`, and not for what it reads of the request later.
#[derive(Default)]
pub(crate) struct CallerRefusals(papaya::HashMap<&'static str, std::sync::atomic::AtomicU64>);

impl CallerRefusals {
    pub(crate) fn note(&self, refused: &CallerError) {
        self.0.pin().get_or_insert_with(refused.code(), Default::default).fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        #[cfg(feature = "metrics")]
        metrics::counter!("mycelium_provider_caller_refusals_total", "reason" => refused.code()).increment(1);
    }

    #[cfg(any(feature = "gateway", test))]
    pub(crate) fn to_json(&self) -> serde_json::Value {
        self.0.pin().iter().map(|(why, n)| ((*why).to_string(), n.load(std::sync::atomic::Ordering::Relaxed).into())).collect::<serde_json::Map<_, _>>().into()
    }
}

/// What a gateway says at its start, and `mycelium doctor` before it, whose `gateway_identity_issuer` is another node's id: each provider
/// refuses what it sends for a token.
#[cfg(feature = "gateway")]
pub(crate) fn issuer_of_another_node(config: &crate::config::GossipConfig, node: &NodeId) -> Option<String> {
    config.http_port?;
    let issuer = config.gateway_identity_issuer.as_deref()?;
    let of: NodeId = issuer.parse().ok()?;
    (of != *node).then(|| format!(
        "gateway_identity_issuer = \"{issuer}\" is another node's id, and this node is {node}: a provider refuses what this gateway sends for a \
         token ({TOKEN_OF_ANOTHER_GATEWAY}), since only {issuer} vouches for its own. Give it a name that is no node's address, the same one on \
         each gateway that shares its tokens, or leave it out"
    ))
}

/// The principal of a `gateway_consent_principals` entry (identity-and-lifecycle I7): `consent:{issuer}/{name}` — the
/// principal a consent certificate `mycelium-consent://{issuer}/{name}` names. It decides grants and presents no bearer.
#[cfg(all(feature = "gateway", feature = "tls"))]
pub fn consent_principal(issuer: &str, name: &str) -> String { format!("consent:{issuer}/{name}") }
/// The principal of a validated OIDC bearer: `oidc:{idp issuer}/{subject}` — two IdPs' subjects
/// never collide.
pub fn oidc_principal(issuer: &str, subject: &str) -> String { format!("oidc:{issuer}/{subject}") }
/// The principal a node's **own** RPC carries in its self envelope: `node:{node id}`. A provider
/// maps it back to [`RequestPrincipal::Node`].
pub fn node_principal(node: &NodeId) -> String { format!("node:{node}") }

/// A federated caller (item 2 PR 8): the partner domain is the issuer, the principal is the one
/// the partner's credential named. `federation:beta.example/svc/billing` — never the gateway that
/// carried it, which is item 7's fix one boundary further out.
pub fn federation_principal(origin_domain: &str, principal: &str) -> String {
    format!("federation:{origin_domain}/{principal}")
}
/// What a provider established from an envelope's exchanged token (identity-and-lifecycle I5): the id its receive
/// boundary admits once, and until when.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ExchangedToken {
    /// The token's issuer.
    pub(crate) iss: String,
    /// Its id.
    pub(crate) jti: String,
    /// Its expiry, in ms since the epoch.
    pub(crate) exp_ms: u64,
}
/// The most envelope ids a provider keeps per gateway inside the freshness window. Past it the
/// oldest is evicted and becomes the window's floor: an envelope at or below the floor is refused
/// (it might be a replay of one forgotten), so the bound fails closed. Ids are kept for the
/// freshness window — 300 s plus `max_clock_drift_ms`, 600 s at the default drift bound — so the floor
/// engages past about 109 calls a second, sustained, from one gateway to one provider.
///
/// Under `[tls]` a node that is no gateway has such a window too ([`OwnCall`]). One window holds a sender's calls of **every kind**, and a call enters it when its receiver
/// reads it: one that waits for a slow receiver while its sender makes this many others is refused, unanswered.
pub(crate) const REPLAY_WINDOW_PER_GATEWAY: usize = 65_536;
/// Upper bound on an envelope: a principal, a node id, a few scopes.
pub(crate) const MAX_ENVELOPE_BYTES: usize = 8 * 1024;
/// As much more where the caller's certificate record is in it ([`Envelope::nr`]), for the record alone: a call under a mandate has to have room for it too.
pub(crate) const RECORD_ROOM: usize = 16 * 1024;
/// How the record stands in an envelope.
const RECORD_FIELD: &[u8] = b"\"nr\":\"";

/// Whether an envelope is within its bound: [`MAX_ENVELOPE_BYTES`] without the record it may carry, and that within [`RECORD_ROOM`].
fn within_bounds(envelope: &[u8]) -> bool {
    envelope.len() <= MAX_ENVELOPE_BYTES || {
        let record = envelope.windows(RECORD_FIELD.len()).position(|w| w == RECORD_FIELD).map_or(0, |at| {
            let text = &envelope[at + RECORD_FIELD.len()..];
            text.iter().position(|b| *b == b'"').map_or(0, |end| end + RECORD_FIELD.len() + 2)
        });
        record <= RECORD_ROOM && envelope.len() - record <= MAX_ENVELOPE_BYTES
    }
}
/// How old a caller envelope may be when a provider verifies it, before the clock-drift allowance:
/// 300 s, the longest any gateway door waits for an answer (`SERVED_RPC_TTL_MS`), so an envelope
/// older than this is answering no *gateway* caller that still waits (post-360 hardening row E). An
/// in-process caller (`rpc_call`, `rpc_call_with_mandate`) names its own timeout, and the check runs
/// when the provider reads the request from `rpc_rx`: behind a backlog longer than this, such a request
/// is refused `stale` though its caller still waits. [`verify`] refuses one issued more than this
/// **plus** the node's `max_clock_drift_ms` ago, or more than `max_clock_drift_ms` ahead of its own
/// clock ([`CallerError::Stale`]); with `max_clock_drift_ms = 0` (no drift bound) the age bound is this
/// alone, and an envelope may be at most this far ahead.
pub const CALLER_CONTEXT_MAX_AGE_MS: u64 = 300_000;

/// Is a client signature's issue time inside the caller envelope's window at `now_ms` — no older than
/// [`CALLER_CONTEXT_MAX_AGE_MS`] plus the drift bound, no further ahead than the drift bound (the age bound when there is
/// none)? The provider's rule, read by the gateway's door as well (identity-and-lifecycle I1, #745's review) so a client
/// with a skewed clock is refused before a grant it presents is spent.
#[cfg(feature = "tls")]
pub(crate) fn client_issue_time_fresh(ctx: &TaskCtx, issued_at_ms: u64, now: impl Into<crate::mandate::Moment>) -> bool {
    let now = now.into();
    let (behind, ahead) = client_issue_time_window(ctx);
    now.ended_ms.saturating_sub(issued_at_ms) <= behind && issued_at_ms.saturating_sub(now.wall_ms) <= ahead
}

/// The window [`client_issue_time_fresh`] admits an issue time in, as `(behind, ahead)` of this node's clock:
/// [`CALLER_CONTEXT_MAX_AGE_MS`] plus the drift bound behind, the drift bound ahead (the age bound when there is none).
/// The spent-decision memory keeps an answer, and fences a start, by the same two numbers (identity-and-lifecycle
/// I7-S, PR 2).
#[cfg(feature = "tls")]
pub(crate) fn client_issue_time_window(ctx: &TaskCtx) -> (u64, u64) {
    let drift = ctx.config.max_clock_drift_ms;
    (CALLER_CONTEXT_MAX_AGE_MS.saturating_add(drift), if drift == 0 { CALLER_CONTEXT_MAX_AGE_MS } else { drift })
}

// ── Public types ─────────────────────────────────────────────────────────────

/// Who a gateway request came from, as the provider sees it after verification.
///
/// Constructed only by the gateway's auth layer and read through
/// [`GossipAgent::gateway_caller`](crate::GossipAgent::gateway_caller) /
/// [`GossipAgent::request_principal`](crate::GossipAgent::request_principal).
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GatewayCaller {
    /// The originating principal — for example `oidc:{issuer}/{subject}` ([`oidc_principal`]), a token's
    /// `token:{issuer}/{name}`, `token:{issuer}/#{index}` (a `gateway_scoped_tokens` entry by position) or
    /// `token:{issuer}/legacy` ([`named_token_principal`], [`positional_token_principal`],
    /// [`legacy_token_principal`]), or [`PRINCIPAL_ANONYMOUS`]. Never the credential itself.
    pub principal: String,
    /// The gateway node acting on the principal's behalf — equal to the RPC frame's
    /// signature-verified sender (checked).
    pub via: NodeId,
    /// The authority granted for this request: the credential's scopes intersected with what
    /// the route required. Empty on a route that requires no scope (`/a2a`).
    pub scopes: Vec<String>,
    /// Gateway HLC physical time (ms) when the context was issued.
    pub issued_at_ms: u64,
    /// How the context was attested.
    pub attestation: CallerAttestation,
    /// A `correlation` or `parent` sat in the envelope beside `m` — outside every signature, never read
    /// (adopter-surface X4). Set by [`verify`] after the signature held, counted once per request by the receive
    /// boundary ([`verify_received`]) or by the provider check when it is the first to verify.
    pub(crate) misplaced_causal: bool,
    /// The mandate the caller presented (`params._meta.mandate` at the gateway, or a member's own
    /// grant on a direct call), **carried, not verified** (closure plan C2). The gateway's signature
    /// covers its digest, so a relay can neither take it out nor put one in; whether it is good is not the gateway's word: the grant is signed by its establishing authority and the
    /// possession proof by the holder over this call's operation, resource and arguments. A provider
    /// verifies it for itself (C3); it never takes a gateway's word that a mandate was established.
    pub mandate: Option<serde_json::Value>,
    /// The resource the caller says this call acts on (closure plan C3), e.g.
    /// `skill:depot/dispatch@{provider}`: what the gateway resolved, or what a member names with
    /// [`rpc_call_with_mandate`](crate::ServiceHandle::rpc_call_with_mandate). A **claim** of the
    /// gateway or member that framed the call, under its signature: a provider checking mandates uses it only where the payload cannot name the resource itself,
    /// and only after confirming it names this node and something this node serves.
    pub resource: Option<String>,
    /// The envelope's id, unique per gateway (its HLC at issue), signed with the rest under a `tls`
    /// identity.
    pub envelope_id: u64,
    /// The client's own signature on this call (`cs`/`cn`, identity-and-lifecycle I1, D1′), verified: by the
    /// principal's **current** client key, over the operation, resource and arguments this provider acts on, fresh,
    /// and not seen before. `None` when the call carried none.
    pub client_signed: Option<Box<super::client_sig::ClientSigned>>,
    /// The OIDC user's exchanged token, verified (identity-and-lifecycle I5): its id, admitted once at the receive
    /// boundary. `None` when the envelope carries none, or this node does not verify them.
    pub(crate) exchanged: Option<Box<ExchangedToken>>,
    /// The gateway's `call:` mandate for this call (the envelope's `cm`, identity-and-lifecycle I4), **carried, not
    /// verified**: a cancellation handle, not authority (D-1). A provider that enforces assesses it once, when it
    /// registers the call's work, against the gateway that sent the envelope ([`via`](Self::via)) and this
    /// envelope's id. `None` when the envelope carries none. Boxed to keep [`RequestPrincipal`]'s variants close in size.
    pub call_mandate: Option<Box<serde_json::Value>>,
}

/// How a [`GatewayCaller`] was attested.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CallerAttestation {
    /// Ed25519 signature by the gateway node's identity key, verified by this provider against
    /// the keys it knows for `via`. *HardPrevention* strength.
    Signed {
        /// The verifying key that signed.
        signer: [u8; 32],
    },
    /// This node runs without a `tls` identity, so it holds no key to verify against and the
    /// frame's `sender` is itself unauthenticated. The context is as trustworthy as that sender:
    /// carried and honoured, *SelfImposedPrevention* strength.
    UnauthenticatedMesh,
}

/// Why a caller context was refused. **Every variant denies** — a provider never falls back to
/// treating the call as the gateway node's own action.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CallerError {
    /// The envelope did not parse: bad JSON, no id or target, another version, a signature that is none.
    Malformed(String),
    /// The envelope names a gateway that is not the frame's sender.
    ViaMismatch {
        /// The `via` the envelope claims.
        claimed: String,
        /// The signature-verified sender of the frame.
        sender: NodeId,
    },
    /// The envelope names a token of one node (`token:{node}/…`) and comes from another. Only the node that checked a token
    /// vouches for it, so this is a member that names somebody else's client, or a gateway whose `gateway_identity_issuer` is
    /// another node's id.
    TokenOfAnotherGateway {
        /// The node whose token the envelope names.
        issuer: NodeId,
        /// The signature-verified sender of the frame.
        sender: NodeId,
    },
    /// The envelope names a client, and the node it comes from is none of the gateways this node is given
    /// ([`GossipConfig::gateways`](crate::GossipConfig::gateways)).
    NotANamedGateway {
        /// The signature-verified sender of the frame.
        sender: NodeId,
        /// Whom the envelope names.
        principal: String,
    },
    /// This node has a `tls` identity (the mesh is authenticated) and the envelope is unsigned.
    Unsigned,
    /// The signer is not a key this node trusts for `via` (never learned, or revoked).
    UnknownSigner,
    /// The request says it is its sender's own act, is not signed, and did not come on a connection whose certificate names that node with a key this
    /// node trusts now. The caller sends it again, signed.
    NotShown,
    /// The signature does not verify over this request in this fleet: a field or the payload was changed, or it was
    /// made in another fleet or by another key.
    BadSignature,
    /// No envelope, from a sender whose `sys/caller-context` marker promises one on every RPC it
    /// originates (a gateway node): a raw emission shaped like an RPC, never the
    /// node's own action.
    Missing,
    /// The sending node has been removed from the mesh by an operator (closure plan C5).
    Removed,
    /// The envelope's issue time is outside the window this node accepts: older than
    /// `CALLER_CONTEXT_MAX_AGE_MS` (300 s) plus the drift bound, or further ahead than the drift bound
    /// (post-360 hardening row E). Under `tls` the time is inside the signature, so a captured
    /// envelope cannot be re-dated; without it the time is carried, as the rest of the envelope is.
    Stale {
        /// The envelope's `issued_at_ms`.
        issued_at_ms: u64,
        /// This node's decision clock when it verified (`Hlc::decision_now_ms`).
        now_ms: u64,
    },
    /// This envelope — its gateway, issue time and id — was already received inside the freshness
    /// window, or falls at or below the window's floor after an eviction (post-360 row E). A replay:
    /// the receive boundary drops it **without answering**, because a refusal sent back under the
    /// original's correlation nonce could reach the gateway before the real answer.
    Replayed {
        /// The envelope's `issued_at_ms`.
        issued_at_ms: u64,
        /// The envelope's id.
        id: u64,
    },
    /// The envelope was signed for another node: a capture replayed at a provider it was not made for.
    /// Dropped without an answer, as a replay.
    Misaddressed {
        /// The node the envelope was signed for.
        to: String,
    },
    /// The call came by a relay, and the process its envelope names is not the one its frame names: this one. Dropped without an answer:
    /// the process it was signed for may have run it.
    OtherProcess,
    /// The client's own signature (`cs`/`cn`, identity-and-lifecycle I1) was refused: malformed, not bound to a call
    /// this provider can read, not verifying over this call, or by a key that is not the principal's current one.
    /// The code names which.
    ClientSignature(&'static str),
    /// The client's `cn` was already received inside the freshness window, or sits at or below its instance's floor,
    /// or the key has too many instances in flight. A replay: dropped without an answer.
    ClientReplayed,
    /// The OIDC user's exchanged token (`ot`, identity-and-lifecycle I5) was refused, or an `oidc:` principal's action
    /// carried none at a provider that verifies them. The code names which (`ot_*`, or `not_in_build` where the build
    /// lacks `compliance`).
    ExchangedToken(&'static str),
}

impl CallerError {
    /// A stable machine-readable name, carried in `rpc_rx`'s refusal reply so a requester can act on it: the signer
    /// not yet known and the marker not yet seen pass as gossip converges; the rest hold until something changes.
    pub fn code(&self) -> &'static str {
        match self {
            CallerError::Malformed(_) => "malformed",
            CallerError::ViaMismatch { .. } => "via_mismatch",
            CallerError::TokenOfAnotherGateway { .. } => TOKEN_OF_ANOTHER_GATEWAY,
            CallerError::NotANamedGateway { .. } => NOT_A_NAMED_GATEWAY,
            CallerError::Unsigned => "unsigned",
            CallerError::UnknownSigner => "unknown_signer",
            CallerError::NotShown => "sender_not_shown",
            CallerError::BadSignature => "bad_signature",
            CallerError::Missing => "missing",
            CallerError::Removed => "removed",
            CallerError::Stale { .. } => "stale",
            CallerError::Replayed { .. } => "replayed",
            CallerError::Misaddressed { .. } => "misaddressed",
            CallerError::OtherProcess => "other_process",
            CallerError::ClientSignature(code) => code,
            CallerError::ClientReplayed => "client_replayed",
            CallerError::ExchangedToken(code) => code,
        }
    }

    /// Whether a receive boundary must drop the request **without answering** (post-360 row E): a
    /// replay in any of its shapes. A refusal sent back under a captured request's correlation nonce
    /// could reach its gateway before the real answer.
    pub fn unanswered(&self) -> bool {
        matches!(self, CallerError::Replayed { .. } | CallerError::Misaddressed { .. } | CallerError::OtherProcess | CallerError::ClientReplayed)
    }
}

impl std::fmt::Display for CallerError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CallerError::Removed => write!(f, "the sending node has been removed from the mesh"),
            CallerError::Stale { issued_at_ms, now_ms } => write!(
                f,
                "caller context issued at {issued_at_ms} ms is outside the accepted window at {now_ms} ms (at most \
                 {CALLER_CONTEXT_MAX_AGE_MS} ms old plus the clock-drift bound, never beyond that bound ahead; \
                 with a drift bound of 0, at most that age either way). Are the clocks of both nodes in step?"
            ),
            CallerError::Replayed { issued_at_ms, id } => write!(
                f,
                "caller context {id} issued at {issued_at_ms} ms was already received (a replay inside the freshness window)"
            ),
            CallerError::OtherProcess => write!(f, "caller context is for another process of this node"),
            CallerError::Misaddressed { to } => write!(f, "caller context is addressed to {to}, not this node (a replay)"),
            CallerError::Malformed(why) => write!(f, "caller context malformed: {why}"),
            CallerError::ViaMismatch { claimed, sender } => {
                write!(f, "caller context names gateway {claimed} but the frame came from {sender}")
            }
            CallerError::TokenOfAnotherGateway { issuer, sender } => write!(
                f,
                "caller context names a token of {issuer}, and {sender} sent it: only the gateway that checked a token vouches for it. \
                 If {sender} is a gateway of yours, its `gateway_identity_issuer` is another node's id: give it a name that is no node's \
                 address, the same one on each gateway that shares its tokens"
            ),
            CallerError::NotANamedGateway { sender, principal } if principal.starts_with("node:") => {
                write!(f, "caller context names {}, and {sender} sent it: a node speaks for itself alone", shown(principal))
            }
            CallerError::NotANamedGateway { sender, principal } => write!(
                f,
                "caller context names {}, and {sender}, which sent it, is not named as a gateway here. If it is one of yours, add \
                 \"{sender}\" to `gateways` in this node's configuration",
                shown(principal)
            ),
            CallerError::Unsigned => f.write_str("caller context is unsigned on an authenticated mesh"),
            CallerError::UnknownSigner => f.write_str("caller context signer is not a trusted key for the gateway"),
            CallerError::NotShown => f.write_str("the request is not signed, and did not come on a connection its sender made with a key this node trusts"),
            CallerError::BadSignature => f.write_str("caller context signature does not verify"),
            CallerError::Missing => f.write_str(
                "the request says nothing of whose act it is: a call is made with `rpc_call`, which says it; bytes sent as a signal are not a call",
            ),
            CallerError::ClientSignature(code) => write!(f, "the client's signature on this call was refused: {code}"),
            CallerError::ClientReplayed => f.write_str("the client's signature was already received (a replay of cn)"),
            CallerError::ExchangedToken("not_in_build") => {
                f.write_str("the call carries an exchanged OIDC token, and this node is built without `compliance`, which verifies it: not_in_build")
            }
            CallerError::ExchangedToken(code) => write!(f, "the OIDC user's exchanged token was refused: {code}"),
        }
    }
}

impl std::error::Error for CallerError {}

/// The principal an RPC request should be authorised **as**.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RequestPrincipal {
    /// No gateway context: the sending node acts for itself (a direct `rpc_call` from Rust).
    Node(NodeId),
    /// A gateway dispatched the call for a client; authorise the client, not the gateway.
    Client(GatewayCaller),
}

impl RequestPrincipal {
    /// The string an allowlist entry or an audit record names: the node id, or the client
    /// principal.
    pub fn name(&self) -> String {
        match self {
            RequestPrincipal::Node(n) => n.to_string(),
            RequestPrincipal::Client(c) => c.principal.clone(),
        }
    }

}

// ── Auth layer → dispatch ────────────────────────────────────────────────────

/// What the gateway auth layer resolved for one HTTP request: the principal and the authority
/// granted for the request. **Constructed only by the auth middleware in `http/authz.rs`** — the fields
/// are crate-private, so a companion can read it (axum's `Extension<ResolvedPrincipal>` on a route
/// merged with `with_http_routes`) and hand it on (`ServiceHandle::rpc_call_as`,
/// `GossipAgent::gateway_preflight`), never make one up.
#[cfg(any(feature = "gateway", test))]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResolvedPrincipal {
    pub(crate) principal: String,
    pub(crate) scopes: Vec<String>,
    /// Identity-and-lifecycle I5: an `oidc:` principal's own bearer, kept only so this gateway can exchange it at the
    /// IdP for a token the provider verifies (`ot`). Never forwarded, never printed; `None` for every other principal.
    pub(crate) subject_token: Option<SubjectToken>,
}

/// An OIDC user's own bearer (identity-and-lifecycle I5): what the gateway exchanges, and nothing else reads. Its
/// `Debug` prints no token.
#[cfg(any(feature = "gateway", test))]
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct SubjectToken(pub(crate) Arc<str>);

#[cfg(any(feature = "gateway", test))]
impl std::fmt::Debug for SubjectToken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SubjectToken(..)")
    }
}

#[cfg(any(feature = "gateway", test))]
impl ResolvedPrincipal {
    /// The issuer-qualified principal (`token:{issuer}/{name}`, `oidc:{issuer}/{subject}`, …), or
    /// [`PRINCIPAL_ANONYMOUS`].
    pub fn principal(&self) -> &str {
        &self.principal
    }
    /// The scopes granted for this request: the credential's, intersected with what the route
    /// required.
    pub fn scopes(&self) -> &[String] {
        &self.scopes
    }
}

#[cfg(any(feature = "gateway", test))]
impl ResolvedPrincipal {
    pub(crate) fn anonymous(scopes: Vec<String>) -> Self {
        Self { principal: PRINCIPAL_ANONYMOUS.to_string(), scopes, subject_token: None }
    }

    /// This node as the actor of a door its own code opens (adopter-surface Y11's Rust verbs): `node:{id}`, no scopes.
    #[cfg(all(feature = "gateway", feature = "tls"))]
    pub(crate) fn node(node: &NodeId) -> Self {
        Self { principal: node_principal(node), scopes: Vec::new(), subject_token: None }
    }
}

/// The authority a request is granted: what the credential holds, intersected with what the
/// route needs. `"*"` in `held` grants exactly the required scope (never `"*"` itself);
/// an empty `required` (a route with no scope) grants nothing.
#[cfg(any(feature = "gateway", test))]
pub(crate) fn granted_scopes(held: &[String], required: Option<&str>) -> Vec<String> {
    match required {
        Some(r) if held.iter().any(|s| s == "*" || s == r) => vec![r.to_string()],
        _ => Vec::new(),
    }
}

/// KV key of a node's caller-context marker.
pub(crate) fn marker_key(node: &NodeId) -> String {
    format!("{}{}", crate::signal::kv_ns::CALLER_CONTEXT, node)
}

/// Does `node` enforce the caller context — i.e. did it publish its marker? This node always
/// does (it is running this code).
#[cfg(any(feature = "gateway", test))]
pub(crate) fn provider_enforces_context(ctx: &TaskCtx, node: &NodeId) -> bool {
    if *node == ctx.node_id {
        return true;
    }
    mycelium_core::ops::kv_get(ctx, &marker_key(node)).is_some()
}

/// **May this gateway send a client's call to `node` now?** (#802.) The provider promises what it enforces by
/// publishing its `sys/caller-context/{node}` marker; the gateway sends only to a provider whose promise it holds. The
/// marker and the provider's `tools/` or `cap/` entry are separate keys, and gossip does not deliver separate keys in
/// the order they were written, so a gateway can hold a provider's advertisement before its marker: that provider is
/// not yet one it can send to. **Every door that chooses a provider asks this** and passes over a provider it answers
/// `false` for — `/mcp` `tools/call` and the grant door that names its provider, `/a2a` (send and stream), the LLM doors,
/// and the reason router's `call_as` (through [`GossipAgent::gateway_sends_to`](crate::GossipAgent::gateway_sends_to))
/// — so a client whose only provider is unseen is answered the door's own "no provider" (with `data.reason`
/// `provider_not_promised` where the answer has a data field), never -32021. Whether a client retries it is the
/// client's: neither SDK retries it today. The dispatch itself
/// ([`gateway_rpc_call_with_mandate`]) still refuses -32021 for a target it does not hold the marker of — a target the
/// client named (`/gateway/rpc/call`, `/gateway/scatter`, `/gateway/overlay/emit_reliable`,
/// `ServiceHandle::rpc_call_as`), or one whose marker was withdrawn between the choice and the send.
#[cfg(any(feature = "gateway", test))]
pub(crate) fn gateway_sends_to(ctx: &TaskCtx, node: &NodeId) -> bool {
    provider_enforces_context(ctx, node)
}

/// `data.reason` of a choosing door's "no provider" answer when it passed over at least one provider whose
/// caller-context marker it does not hold (#802): the advertisement is held, the promise not yet — a transient case a
/// client can tell apart from a tool or skill nobody advertises.
#[cfg(feature = "gateway")]
pub(crate) const PROVIDER_NOT_PROMISED: &str = "provider_not_promised";

/// What a choosing door found: the first provider it may send to, and how many it passed over before it (#802).
#[cfg(feature = "gateway")]
pub(crate) struct Chosen {
    pub(crate) node: Option<NodeId>,
    pub(crate) passed_over: usize,
}

#[cfg(feature = "gateway")]
impl Chosen {
    /// The additive `data` of a "no provider" answer: `{reason: provider_not_promised, passed_over}` when a provider
    /// was passed over, `None` when nothing is advertised at all (the answer then unchanged).
    pub(crate) fn not_promised_data(&self) -> Option<serde_json::Value> {
        (self.node.is_none() && self.passed_over > 0)
            .then(|| serde_json::json!({ "reason": PROVIDER_NOT_PROMISED, "passed_over": self.passed_over }))
    }
}

/// **The first of `candidates` this gateway may send to** ([`gateway_sends_to`]), counting at `door` each one passed
/// over before it ([`PassedOver`], on `/stats` as `providers_passed_over_unpromised`).
#[cfg(feature = "gateway")]
pub(crate) fn first_sendable(ctx: &TaskCtx, door: PassedOverDoor, candidates: impl IntoIterator<Item = NodeId>) -> Chosen {
    let mut passed_over = 0usize;
    let node = candidates.into_iter().find(|n| {
        let ok = gateway_sends_to(ctx, n);
        if !ok {
            passed_over += 1;
        }
        ok
    });
    if passed_over > 0 {
        ctx.passed_over.note(door, passed_over as u64);
    }
    Chosen { node, passed_over }
}

/// The doors that choose a provider for a client's call (#802), each counted apart.
#[cfg(feature = "gateway")]
#[derive(Clone, Copy, Debug)]
pub(crate) enum PassedOverDoor {
    /// `/mcp` `tools/call`.
    ToolsCall,
    /// `POST /gateway/grants/request`, which names the provider `/mcp` will choose.
    GrantRequest,
    /// `/a2a` send and stream.
    SkillInvoke,
    /// `/gateway/llm/call` and `/gateway/llm/stream`.
    LlmInvoke,
    /// A companion's door, through `GossipAgent::gateway_note_passed_over` (the reason router's client routes).
    Companion,
}

#[cfg(feature = "gateway")]
impl PassedOverDoor {
    pub(crate) fn label(self) -> &'static str {
        match self {
            PassedOverDoor::ToolsCall => "tools/call",
            PassedOverDoor::GrantRequest => "grants/request",
            PassedOverDoor::SkillInvoke => "skill.invoke",
            PassedOverDoor::LlmInvoke => "llm.invoke",
            PassedOverDoor::Companion => "companion",
        }
    }
}

/// **Providers a choosing door passed over because this gateway does not hold their caller-context marker**, by door
/// (#802's review, M1): a marker still in flight, a provider from before the marker, or a marker a member tombstoned —
/// the case that is otherwise silent, since the provider then answers nothing and is listed nowhere. In memory; on
/// `/stats` as `providers_passed_over_unpromised`, and `mycelium_gateway_providers_passed_over_total{door}`.
#[cfg(feature = "gateway")]
#[derive(Default)]
pub(crate) struct PassedOver {
    pub(crate) tools_call: AtomicU64,
    pub(crate) grant_request: AtomicU64,
    pub(crate) skill_invoke: AtomicU64,
    pub(crate) llm_invoke: AtomicU64,
    pub(crate) companion: AtomicU64,
}

#[cfg(feature = "gateway")]
impl PassedOver {
    pub(crate) fn note(&self, door: PassedOverDoor, n: u64) {
        let slot = match door {
            PassedOverDoor::ToolsCall => &self.tools_call,
            PassedOverDoor::GrantRequest => &self.grant_request,
            PassedOverDoor::SkillInvoke => &self.skill_invoke,
            PassedOverDoor::LlmInvoke => &self.llm_invoke,
            PassedOverDoor::Companion => &self.companion,
        };
        slot.fetch_add(n, Ordering::Relaxed);
        #[cfg(feature = "metrics")]
        metrics::counter!("mycelium_gateway_providers_passed_over_total", "door" => door.label()).increment(n);
        tracing::debug!(door = door.label(), n, "passed over providers whose caller-context marker this gateway does not hold");
    }

    /// The `/stats` body: one count per door.
    pub(crate) fn to_json(&self) -> serde_json::Value {
        let mut m = serde_json::Map::new();
        for (door, a) in [
            (PassedOverDoor::ToolsCall, &self.tools_call),
            (PassedOverDoor::GrantRequest, &self.grant_request),
            (PassedOverDoor::SkillInvoke, &self.skill_invoke),
            (PassedOverDoor::LlmInvoke, &self.llm_invoke),
            (PassedOverDoor::Companion, &self.companion),
        ] {
            m.insert(door.label().into(), serde_json::json!(a.load(Ordering::Relaxed)));
        }
        serde_json::Value::Object(m)
    }
}

/// How often a node re-asserts its own `sys/caller-context/{self}` marker (#802's review, M1): a member's tombstone of
/// it — which now hides the node from every choosing door — is written over within one period.
pub(crate) const CALLER_CONTEXT_MARKER_REFRESH_MS: u64 = 60_000;

/// Test hook: a shorter re-assertion period for one node, keyed by its id, read once when its ticker starts.
#[cfg(test)]
pub(crate) static TEST_MARKER_REFRESH_MS: std::sync::LazyLock<papaya::HashMap<String, u64>> =
    std::sync::LazyLock::new(papaya::HashMap::new);

/// The re-assertion period for this node.
pub(crate) fn marker_refresh_ms(_ctx: &TaskCtx) -> u64 {
    #[cfg(test)]
    if let Some(ms) = TEST_MARKER_REFRESH_MS.pin().get(&_ctx.node_id.to_string()) {
        return *ms;
    }
    CALLER_CONTEXT_MARKER_REFRESH_MS
}

/// Test hook (#802): a provider whose marker one gateway reads as withdrawn **at the send only**, after the door chose
/// it — the one way a choosing door can still meet -32021. Keyed `"{gateway} {provider}"`.
#[cfg(test)]
pub(crate) static TEST_WITHDRAWN_AT_SEND: std::sync::LazyLock<papaya::HashSet<String>> =
    std::sync::LazyLock::new(papaya::HashSet::new);

#[cfg(any(feature = "gateway", test))]
fn withdrawn_at_send(_ctx: &TaskCtx, _target: &NodeId) -> bool {
    #[cfg(test)]
    {
        TEST_WITHDRAWN_AT_SEND.pin().contains(&format!("{} {}", _ctx.node_id, _target))
    }
    #[cfg(not(test))]
    {
        false
    }
}

/// Is this node one whose every originated RPC carries an envelope — a gateway?
/// Decides the marker value it publishes and whether `rpc_call` wraps a self envelope.
pub(crate) fn promises_envelopes(config: &crate::config::GossipConfig) -> bool {
    config.http_port.is_some()
}

/// The `sys/caller-context/{self}` value this node publishes.
pub(crate) fn marker_value(config: &crate::config::GossipConfig) -> &'static [u8] {
    if promises_envelopes(config) { MARKER_PROMISES_ENVELOPES } else { MARKER_VERIFIES }
}

/// **Publish this node's caller-context marker now, if its store does not already hold this node's value** — called
/// before every advertisement of work a gateway can dispatch here (a tool's `tools/{name}/{node}` entry, a
/// capability's `cap/{node}/…`), so a provider never advertises work before it has said it enforces the caller
/// context (#794's review, K2; the Eve fleet job on #796). Before this the marker came only from the lazy task in
/// `start()`, after a peer connected, while a tool entry was written at once: a gateway could see the tool first and
/// refuse the call -32021 `provider_without_caller_context`. Writing the marker here adds no hazard the advertisement
/// itself does not already carry: both are the same kind of gossip write at the same moment.
pub(crate) fn publish_caller_context_marker(ctx: &TaskCtx) {
    let key = marker_key(&ctx.node_id);
    let value = marker_value(&ctx.config);
    if mycelium_core::ops::kv_get(ctx, &key).as_deref() == Some(value) {
        return;
    }
    let _ = super::helpers::kv_set(ctx, std::sync::Arc::from(key.as_str()), Bytes::from_static(value));
}

/// Write this process's name as `sys/process/{node}` (`mycelium_core::process`): with the first peer, and again whenever the record says
/// another name, as that of the node's last process does.
pub(crate) fn publish_process_name(ctx: &TaskCtx) {
    let key = format!("{}{}", crate::signal::kv_ns::PROCESS, ctx.node_id);
    let value = mycelium_core::ops::process_record(ctx);
    if mycelium_core::ops::kv_get(ctx, &key).as_ref() != Some(&value) {
        let _ = super::helpers::kv_set(ctx, std::sync::Arc::from(key.as_str()), value);
    }
}

/// Did `sender` promise an envelope on every RPC it originates (its marker is
/// [`MARKER_PROMISES_ENVELOPES`])? For self, the local config answers.
fn sender_promises_envelopes(ctx: &TaskCtx, sender: &NodeId) -> bool {
    if *sender == ctx.node_id {
        return promises_envelopes(&ctx.config);
    }
    mycelium_core::ops::kv_get(ctx, &marker_key(sender))
        .is_some_and(|v| v.as_ref() == MARKER_PROMISES_ENVELOPES)
}

/// Why a gateway dispatch was refused before (or while) reaching the provider.
#[cfg(any(feature = "gateway", test))]
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GatewayDispatchError {
    /// The provider replied nothing in time.
    Rpc(RpcError),
    /// No caller context reached the dispatch site — a handler outside the
    /// auth layer tried to dispatch. Refused rather than run as the node.
    MissingContext,
    /// This gateway holds no `sys/caller-context/{node}` marker for the target: it has not seen
    /// the target promise to enforce the caller context — not yet (the marker is still in flight), or never (a
    /// provider from before the marker, or a marker tombstoned). Refused; the message names the provider. A door that
    /// chooses its provider passes such a provider over instead (#802,
    /// [`GossipAgent::gateway_sends_to`](crate::GossipAgent::gateway_sends_to)), so this is answered for a target the
    /// client named, or one whose marker was withdrawn between the choice and the send. No marker value says "does not
    /// enforce": every value a node publishes (`MARKER_VERIFIES`, `"1"`, and `MARKER_PROMISES_ENVELOPES`, `"2"`)
    /// promises enforcement.
    ProviderWithoutContext(NodeId),
    /// The resolved principal or scopes do not fit the envelope bound a receiver accepts
    /// (`MAX_ENVELOPE_BYTES`); refused before dispatch rather than truncated (review finding 4).
    ContextTooLarge,
    /// Identity-and-lifecycle I5: an OIDC user's action needs an exchanged token, and the exchange at the IdP failed —
    /// `oidc_exchange_unreachable`, `oidc_exchange_refused`, `oidc_exchange_malformed`, or the user's own token or this
    /// node's identity missing. Refused before dispatch; nothing ran.
    Exchange(&'static str),
    /// Identity-and-lifecycle I4: the call's `call:` mandate was minted, and its first checkpoint or its window record
    /// is not on disk (`call_mandate_not_durable`). A call the gateway could not cancel after a restart is not sent;
    /// nothing ran.
    CallNotDurable,
    /// Identity-and-lifecycle I4, PR 3: the door that dispatched the call cancelled it before it was sent
    /// (`cancelled_before_sent`) — its term is revoked on disk, and nothing was sent or ran. Or before it was sent again: the
    /// provider had refused every copy, not knowing this gateway's key (#753), and nothing ran.
    CancelledBeforeSent,
    /// Engineering review ER43's review, M3: the call's `call:` mandate was minted and this node's store refused a
    /// record of it at its live-entry cap (`store_full`) — nothing written, appended or gossiped, nothing sent; nothing
    /// ran. The node's state, not the disk's: make room, or call through another gateway.
    StoreFull,
    /// #864: the request was never handed on — this gateway's writer to the provider stayed full (its own traffic, a
    /// flood of its own gossip) until the dispatch's timeout (`not_sent`). Nothing left this node, so nothing ran; a
    /// minted call's term is revoked on disk. Unlike [`Rpc`](Self::Rpc)`(Timeout)`, a negative: the fact is this
    /// gateway's own (`docs/design/gateway-own-flood.md`).
    NotSent,
    /// **The provider is full and did not run the call** ([`RpcError::Busy`]): a negative, the provider's word, signed under `[tls]`. A minted call's term
    /// is revoked, so that no copy still under way runs either.
    Busy,
    /// **The provider's node refused the call**, and says why ([`RpcError::Refused`]): nothing ran, unless it was stopped while it ran.
    Refused(Box<super::rpc::Refusal>),
}

#[cfg(any(feature = "gateway", test))]
impl GatewayDispatchError {
    /// **Did this gateway refuse before it sent anything?** `true` for every refusal the gateway makes before the
    /// request is handed on — a failed exchange, an envelope too large, a provider without the caller context, no
    /// context, a minted term not durable, a full store, a cancel before the send, `not_sent` — so nothing ran at the
    /// provider and a grant's use a door claimed is given back (`release_grant_claim_after`, deprecations §181).
    /// `true` for `Busy` too: the request was sent, and the provider says that it did not run it.
    /// `false` for `Rpc`: the request was handed on, and a timeout may have run. And for `Refused`: the request was sent, and the word that nothing ran is
    /// not signed. Exhaustive on purpose: a new variant
    /// must say which it is.
    #[cfg(feature = "gateway")]
    pub(crate) fn refused_before_sending(&self) -> bool {
        match self {
            GatewayDispatchError::Rpc(_) | GatewayDispatchError::Refused(_) => false,
            GatewayDispatchError::Exchange(_)
            | GatewayDispatchError::CallNotDurable
            | GatewayDispatchError::StoreFull
            | GatewayDispatchError::CancelledBeforeSent
            | GatewayDispatchError::NotSent
            | GatewayDispatchError::Busy
            | GatewayDispatchError::ContextTooLarge
            | GatewayDispatchError::ProviderWithoutContext(_)
            | GatewayDispatchError::MissingContext => true,
        }
    }

    /// JSON-RPC error code for the MCP / A2A surfaces.
    pub fn json_rpc_code(&self) -> i32 {
        match self {
            GatewayDispatchError::Rpc(_) => -32000,
            GatewayDispatchError::Refused(_) => -32003,
            GatewayDispatchError::MissingContext => -32020,
            GatewayDispatchError::ProviderWithoutContext(_) => -32021,
            GatewayDispatchError::ContextTooLarge => -32023,
            GatewayDispatchError::Exchange(_) => -32024,
            GatewayDispatchError::CallNotDurable => -32025,
            GatewayDispatchError::CancelledBeforeSent => -32026,
            GatewayDispatchError::StoreFull => -32027,
            GatewayDispatchError::NotSent => -32028,
            GatewayDispatchError::Busy => -32029,
        }
    }

    /// Short machine-readable reason for JSON bodies and metrics.
    pub fn reason(&self) -> &'static str {
        match self {
            GatewayDispatchError::Rpc(RpcError::CalleeRestarted) => "callee_restarted",
            GatewayDispatchError::Rpc(_) => "timeout",
            GatewayDispatchError::MissingContext => "caller_context_missing",
            GatewayDispatchError::ProviderWithoutContext(_) => "provider_without_caller_context",
            GatewayDispatchError::ContextTooLarge => "caller_context_too_large",
            GatewayDispatchError::Exchange(reason) => reason,
            GatewayDispatchError::CallNotDurable => "call_mandate_not_durable",
            GatewayDispatchError::CancelledBeforeSent => "cancelled_before_sent",
            GatewayDispatchError::StoreFull => "store_full",
            GatewayDispatchError::NotSent => "not_sent",
            GatewayDispatchError::Busy => "busy",
            GatewayDispatchError::Refused(_) => "refused_by_provider",
        }
    }
}

#[cfg(any(feature = "gateway", test))]
impl std::fmt::Display for GatewayDispatchError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            GatewayDispatchError::Rpc(e) => write!(f, "{e}"),
            GatewayDispatchError::MissingContext => f.write_str(
                "gateway caller context missing: a gateway does not dispatch a client's call as the node",
            ),
            GatewayDispatchError::ProviderWithoutContext(n) => write!(
                f,
                "provider {n} is not known to enforce the gateway caller context (this gateway holds no \
                 sys/caller-context marker for it): retry once its marker arrives, or upgrade it if it predates the marker"
            ),
            GatewayDispatchError::ContextTooLarge => f.write_str(
                "gateway caller context exceeds the envelope bound (principal or scopes too long)",
            ),
            GatewayDispatchError::Exchange(reason) => {
                write!(f, "the OIDC user's token could not be exchanged at the IdP for one the provider verifies: {reason}")
            }
            GatewayDispatchError::CallNotDurable => f.write_str(
                "the call's call: mandate could not be recorded durably at this gateway, so the call is not sent: it could not be cancelled after a restart",
            ),
            GatewayDispatchError::CancelledBeforeSent => f.write_str("the call was cancelled before it was sent; nothing ran"),
            GatewayDispatchError::StoreFull => f.write_str(
                "store_full: this gateway's store is at its live-entry cap and refused the call's call: mandate records, so the call is not sent; nothing ran",
            ),
            GatewayDispatchError::Refused(r) => {
                let did = if r.may_have_run() { "withdrew the call while it ran" } else { "refused the call" };
                write!(f, "the provider {did}: {}", r.message)
            }
            GatewayDispatchError::Busy => f.write_str("the provider is full and did not run the call; it may be sent again"),
            GatewayDispatchError::NotSent => f.write_str(
                "the call was not sent: this gateway's queue to the provider stayed full until the call's timeout; nothing ran",
            ),
        }
    }
}

#[cfg(any(feature = "gateway", test))]
impl std::error::Error for GatewayDispatchError {}

/// The one dispatch path for every gateway-originated RPC.
///
/// Requires a resolved principal, refuses a provider without the marker, frames and attests the context, then calls.
#[cfg(any(feature = "gateway", test))]
pub(crate) async fn gateway_rpc_call(
    ctx: &TaskCtx,
    caller: Option<&ResolvedPrincipal>,
    target: NodeId,
    kind: Arc<str>,
    payload: Bytes,
    timeout: Duration,
) -> Result<Bytes, GatewayDispatchError> {
    gateway_rpc_call_with_mandate(ctx, caller, target, kind, payload, timeout, None, None, None).await
}

/// [`gateway_rpc_call`], carrying the mandate the caller presented to the provider (closure plan C2).
#[cfg(any(feature = "gateway", test))]
#[allow(clippy::too_many_arguments)] // one call's facts: who, where, what, and under which mandate
pub(crate) async fn gateway_rpc_call_with_mandate(
    ctx: &TaskCtx,
    caller: Option<&ResolvedPrincipal>,
    target: NodeId,
    kind: Arc<str>,
    payload: Bytes,
    timeout: Duration,
    mandate: Option<&serde_json::Value>,
    resource: Option<&str>,
    client: Option<&(super::client_sig::ClientSignature, super::client_sig::ClientNonce)>,
) -> Result<Bytes, GatewayDispatchError> {
    let Some(caller) = caller else {
        refused("caller_context_missing");
        return Err(GatewayDispatchError::MissingContext);
    };
    // A door that chose `target` asked `gateway_sends_to` first (#802); this is the named target's check.
    if !provider_enforces_context(ctx, &target) || withdrawn_at_send(ctx, &target) {
        refused("provider_without_caller_context");
        return Err(GatewayDispatchError::ProviderWithoutContext(target));
    }
    // The name of the provider's process, asked for before the envelope that carries it is signed.
    let begun = mycelium_core::sim_seam::mono_instant();
    let _ = super::rpc::name_for(ctx, &target, timeout).await;
    let timeout = timeout.saturating_sub(mycelium_core::sim_seam::mono_instant().saturating_duration_since(begun));
    // I5: an OIDC user's action carries a token exchanged for it, once per call; any other call is unchanged.
    let ot = match exchanged_token_for(ctx, caller, &kind).await {
        Ok(ot) => ot,
        Err(reason) => {
            refused(reason);
            return Err(GatewayDispatchError::Exchange(reason));
        }
    };
    let now = ctx.hlc.moment().wall_ms;
    // I4, PR 2: under `gateway_mint_call_mandates`, a protected call carries the gateway's `call:` mandate for
    // it, minted once the envelope's id is drawn (the term is `c{n}`); its two records are on disk before the
    // envelope is sent, or nothing is sent.
    #[cfg(all(feature = "gateway", feature = "tls"))]
    let (framed, minted) =
        frame_minting_with_id(ctx, &target, &caller.principal, &caller.scopes, &kind, payload, mandate, resource, client, ot.as_deref(), now);
    #[cfg(not(all(feature = "gateway", feature = "tls")))]
    let framed = frame_envelope_at_with_id(ctx, &target, &kind, &caller.principal, &caller.scopes, payload, mandate, resource, client, ot.as_deref(), now);
    // Past the cap, nothing is written: the records are written only for an envelope that will be sent.
    let Some((framed, envelope_id)) = framed else {
        refused("caller_context_too_large");
        return Err(GatewayDispatchError::ContextTooLarge);
    };
    #[cfg(all(feature = "gateway", feature = "tls"))]
    let minted_term = minted.as_ref().map(|m| m.term.clone());
    #[cfg(all(feature = "gateway", feature = "tls"))]
    if let Some(minted) = minted {
        let term = minted.term.clone();
        if let Err(e) = super::call_issuer::record(ctx, minted).await {
            if matches!(e, mycelium_core::receipt::ReceiptError::StoreFull { .. }) {
                tracing::warn!(target = %target, "the call's call: mandate records were refused by the store, so the call is not sent: {e}");
                refused("store_full");
                return Err(GatewayDispatchError::StoreFull);
            }
            tracing::warn!(target = %target, "the call's call: mandate is not on disk, so the call is not sent: {e}");
            refused("call_mandate_not_durable");
            return Err(GatewayDispatchError::CallNotDurable);
        }
        // I4, PR 3: the door that dispatches this call learns its term here; one that cancelled it already has
        // it revoked now, and the call is not sent.
        if super::call_cancel::cancelled_before_sent(ctx, &term).await {
            refused("cancelled_before_sent");
            return Err(GatewayDispatchError::CancelledBeforeSent);
        }
        // #952: the control lane its cancel would ride opens with the call, so a cancel does not wait for the
        // lane's connect — on a runtime saturated by the gateway's own work, seconds inside bound 1. Only beside
        // a connected data writer to `target`, so it never races the call's own connection; it queues nothing.
        let _ = ctx.control_lane.warm(ctx, &target);
    }
    // #974's fifth review: an `mcp.invoke` to this node is recorded while this dispatch waits, and no longer.
    #[cfg(feature = "gateway")]
    let _waiting = SelfDispatch::record(ctx, &target, &kind, envelope_id, timeout);
    #[cfg(all(feature = "gateway", feature = "tls"))]
    let stop = || super::call_cancel::not_to_be_sent(ctx, minted_term.as_deref());
    #[cfg(not(all(feature = "gateway", feature = "tls")))]
    let stop = || false;
    let sent = call_until_known(ctx, target, std::sync::Arc::clone(&kind), framed, timeout, &stop).await.map_err(dispatch_error);
    // #864: a call that never left this node will not run; its term is revoked on disk, as one cancelled before
    // it was sent is, so the window it opened does not admit it later. Nothing to forward: nothing was sent.
    // §9 O17: `not_sent` is true whether or not the revocation is on disk yet, so the answer waits for it no
    // longer than the cancel bound; the write runs on.
    #[cfg(all(feature = "gateway", feature = "tls"))]
    if let (Err(e @ (GatewayDispatchError::NotSent | GatewayDispatchError::Busy)), Some(term)) = (&sent, &minted_term) {
        super::call_cancel::revoke_within_bound(ctx, term, e.reason()).await;
    }
    if let Err(e @ (GatewayDispatchError::NotSent | GatewayDispatchError::Busy)) = &sent {
        refused(e.reason());
    }
    // #753: every copy was refused for want of this node's key, and the call was cancelled before another: its caller is told
    // that, not the refusal it could do nothing about.
    if unknown_signer_refused(&kind, &sent) && stop() {
        refused("cancelled_before_sent");
        return Err(GatewayDispatchError::CancelledBeforeSent);
    }
    sent
}

/// How long to wait before each further send of what a provider refused `unknown_signer`: 3.1 s in all, as far as the call's
/// own timeout allows. A provider that has just joined holds the gateway's certificate record once a state pull is answered.
pub(crate) const UNKNOWN_SIGNER_RESEND_MS: [u64; 5] = [100, 200, 400, 800, 1_600];

/// **Send an envelope, and again for a moment while the provider answers that it does not know this node's key** (#753).
/// The call to a provider that has just joined can overtake this node's certificate record: it crosses a third node, and
/// the record comes with the provider's state pull. The provider refuses such a call before anything runs.
///
/// **It never runs twice.** What is sent again is the same signed envelope, and a provider admits an envelope once
/// ([`verify_received`]): a copy of a call that ran is dropped as a replay, and answered by nobody. A provider that restarts between two
/// copies forgets that. So each copy after the first names the process it was signed for, by the straight road too, and the next process refuses it; a call for which no name
/// was found goes once. An answer
/// is not signed, and a relay that carried the first copy can make up the refusal that draws the second.
///
/// **The first answer that is not this refusal is the call's**, to whichever copy it comes: the replies to every copy
/// sent are heard until the call ends. So a refusal that was false costs the caller nothing. A copy that is never
/// answered leaves the call *unknown* ([`RpcError::Timeout`](super::rpc::RpcError::Timeout)). When every copy was
/// refused the last refusal is the answer, and it is believed, as one refusal is of a call sent once.
///
/// It is bounded, by [`UNKNOWN_SIGNER_RESEND_MS`] and by the call's own `timeout`, because a provider answers the same for a
/// key this node has revoked. `stop` is asked before each further copy: a call that has been cancelled is not sent again.
pub(crate) async fn call_until_known(
    ctx: &TaskCtx,
    target: NodeId,
    kind: std::sync::Arc<str>,
    framed: Bytes,
    timeout: std::time::Duration,
    stop: impl Fn() -> bool,
) -> Result<Bytes, super::rpc::RpcError> {
    let begun = mycelium_core::sim_seam::mono_instant();
    let answer = send_until_known(ctx, target, kind, framed, Way::Request, None, timeout, stop, begun).await;
    note_answered(&answer, begun);
    answer
}

/// An [`OwnCall`], sent unsigned **once**, and as a rule answered: this waits for that one answer and no more. Where the provider does not see whose call it is (this node's key
/// changed and the connection is of the old one, or the provider does not hold the new key yet), it goes on as [`call_until_known`] does, signed.
///
/// Nobody listens to the first copy between its refusal and `hear_again`. An answer in that moment is lost, and the call ends with the refusal although it ran: it takes
/// a refusal that a relay made up. Nothing runs twice: the signed copy has the id of the first, and a provider that ran that one drops it.
pub(crate) async fn call_as_itself(ctx: &TaskCtx, target: NodeId, kind: std::sync::Arc<str>, own: OwnCall, timeout: std::time::Duration) -> Result<Bytes, super::rpc::RpcError> {
    let (begun, deadline) = (mycelium_core::sim_seam::mono_instant(), super::rpc::ends_in(timeout));
    let first = super::rpc::PendingReply::register(ctx, &target, super::rpc::draw_nonce);
    let nonce = first.nonce();
    let as_it_is = Some((own.name, own.sealed.clone()));
    if !super::rpc::send_request(ctx, &target, std::sync::Arc::clone(&kind), nonce, own.bare, timeout, false, as_it_is).await {
        return Err(super::rpc::RpcError::NotSent);
    }
    let mut answer = first.wait(deadline).await;
    let not_shown = refused_as(&kind, &answer, &CallerError::NotShown);
    if not_shown || refused_as(&kind, &answer, &CallerError::UnknownSigner) {
        let refused = Refused { nonce, refusal: answer, at_once: not_shown };
        answer = send_until_known(ctx, target, kind, own.sealed.bytes(), Way::Request, Some(refused), timeout, || false, begun).await;
    }
    note_answered(&answer, begun);
    answer
}

/// The first copy of a call, refused: its number, the answer, and whether the next goes at once, since only the signature was missing.
struct Refused {
    nonce: u64,
    refusal: Result<Bytes, RpcError>,
    at_once: bool,
}

/// How long the call took, whatever number of copies it took. One that never left has no time.
fn note_answered(answer: &Result<Bytes, super::rpc::RpcError>, begun: std::time::Instant) {
    #[cfg(feature = "metrics")]
    if !matches!(answer, Err(super::rpc::RpcError::NotSent)) {
        let took = mycelium_core::sim_seam::mono_instant().saturating_duration_since(begun);
        metrics::histogram!("gossip_rpc_latency_ms").record(took.as_secs_f64() * 1000.0);
    }
    #[cfg(not(feature = "metrics"))]
    let _ = (answer, begun);
}

/// `framed` with this node's certificate record in its envelope ([`Envelope::nr`]); as it was where the record is not at hand, or has no room, in the envelope
/// ([`RECORD_ROOM`]) or in a frame that a large payload fills; the log says so. Then the call goes as it went before, until the provider has the record by another way.
#[cfg(feature = "tls")]
pub(crate) fn with_own_record(ctx: &TaskCtx, framed: &Bytes) -> Bytes {
    use base64::Engine as _;
    let with = || {
        let Frame::Framed { envelope, app } = split_frame(framed) else { return None };
        let mut env: Envelope = serde_json::from_slice(&envelope).ok()?;
        env.nr = Some(base64::engine::general_purpose::STANDARD.encode(ctx.tls.get()?.node_record()));
        let envelope = serde_json::to_vec(&env).ok()?;
        // As much room as a write leaves for what stands around it in the frame.
        if !within_bounds(&envelope) || envelope.len() + app.len() > mycelium_core::framing::MAX_KV_WRITE_BYTES { return None; }
        put_frame(&envelope, app)
    };
    with().unwrap_or_else(|| {
        tracing::warn!(bytes = framed.len(), "the provider does not know this node's key, and the call has no room for its certificate record: it is refused until the provider has the record by gossip");
        framed.clone()
    })
}

/// **Test-only:** `framed` signed anew with `key` and bringing `record`, as one who has both would send it.
#[cfg(all(test, feature = "tls", feature = "test-frame-filter"))]
pub(crate) fn signed_anew(framed: &Bytes, fleet: sig::FleetId, kind: &str, key: &sig::SecretKey, record: &[u8]) -> Bytes {
    use base64::Engine as _;
    let Frame::Framed { envelope, app } = split_frame(framed) else { panic!("a signed call") };
    let mut env: Envelope = serde_json::from_slice(&envelope).expect("an envelope");
    env.sig = Some(sig::sign(&sig::domain::CALL_ENVELOPE, fleet, key, &envelope_payload(&env, kind, &app)).expect("a signature").to_base64());
    env.nr = Some(base64::engine::general_purpose::STANDARD.encode(record));
    put_frame(&serde_json::to_vec(&env).expect("JSON"), app).expect("it fits")
}

/// The record that a call with this `payload` brings, and whether the call is signed with a key ([`mycelium_core::tls::CallReader`]). Every call addressed to this node
/// comes by here, so what has none is told by a look at the envelope's bytes.
#[cfg(feature = "tls")]
pub(crate) fn brings_a_record(fleet: sig::FleetId, kind: &str, payload: &Bytes) -> Option<mycelium_core::tls::Brought> {
    use base64::Engine as _;
    if payload.len() < 8 { return None; }
    let Frame::Framed { envelope, app } = split_frame(&payload.slice(8..)) else { return None };
    if !envelope.windows(RECORD_FIELD.len()).any(|w| w == RECORD_FIELD) { return None; }
    let env: Envelope = serde_json::from_slice(&envelope).ok()?;
    let record = base64::engine::general_purpose::STANDARD.decode(env.nr.as_deref()?).ok()?;
    let carried = sig::Signature::from_base64(env.sig.as_deref()?).ok()?;
    let kind = kind.to_owned();
    // What is signed covers the whole payload: made only when a check has been granted.
    let signed_by = move |key: &[u8; 32]| sig::PublicKey::from_bytes(sig::Suite::Ed25519, key)
        .is_ok_and(|key| sig::verify(&sig::domain::CALL_ENVELOPE, fleet, &[key], &envelope_payload(&env, &kind, &app), &carried).is_ok());
    Some(mycelium_core::tls::Brought { record: record.into(), signed_by: Box::new(signed_by) })
}

/// How the copies of a call go.
enum Way<'a> {
    /// As a request.
    Request,
    /// As a bulk call's tickets.
    Tickets(super::bulk::Tickets<'a>),
}

/// [`call_until_known`] for a bulk call, whose ticket is the request. Sent again only under `[tls]`, where the provider keeps the call's id: without, no honest one
/// refuses a ticket, and a refusal that somebody made up would run the call twice.
pub(crate) async fn bulk_until_known(ctx: &TaskCtx, target: NodeId, framed: Bytes, tickets: super::bulk::Tickets<'_>, timeout: std::time::Duration, begun: std::time::Instant) -> Result<Bytes, RpcError> {
    send_until_known(ctx, target, std::sync::Arc::from(crate::signal::signal_kind::INVOKE_BULK), framed, Way::Tickets(tickets), None, timeout, || !shows_who_calls(ctx), begun).await
}

/// `refused`: the copy before these, if there was one.
#[allow(clippy::too_many_arguments)] // one call's
async fn send_until_known<'a>(
    ctx: &'a TaskCtx,
    target: NodeId,
    kind: std::sync::Arc<str>,
    framed: Bytes,
    mut way: Way<'a>,
    refused: Option<Refused>,
    timeout: std::time::Duration,
    stop: impl Fn() -> bool,
    begun: std::time::Instant,
) -> Result<Bytes, super::rpc::RpcError> {
    use std::time::Duration;
    let left = || timeout.saturating_sub(mycelium_core::sim_seam::mono_instant().saturating_duration_since(begun));
    let sleep = |d: Duration| mycelium_core::sim_seam::sleep_ms("caller-context/unknown-signer", d.as_millis() as u64 + 1);
    // One for the call, and looked at first: a flood of refusals neither moves it nor hides it.
    let deadline = sleep(left());
    tokio::pin!(deadline);
    let mut copies = Copies { kind: std::sync::Arc::clone(&kind), replies: super::rpc::Replies::new(ctx, &target), newest: 0, newest_refused: false, refusal: None };
    // Once the provider has said that it does not know this node's key.
    #[cfg(feature = "tls")]
    let (mut framed, mut brings_record) = (framed, false);
    let mut waits = UNKNOWN_SIGNER_RESEND_MS.into_iter().map(Duration::from_millis);
    let mut at_once = true;
    if let Some(r) = refused {
        // A late answer to it is the call's as well.
        copies.replies.hear_again(r.nonce);
        (copies.refusal, at_once) = (Some(r.refusal), r.at_once);
    }
    // Signed for no process, since its target told none in time: the next process would take a second copy for a first, so there is none.
    let goes_once = target != ctx.node_id && shows_who_calls(ctx) && matches!(named_in(&framed), Some(mycelium_core::framing::CallName::StraightOnly));
    loop {
        if goes_once && let Some(refusal) = &copies.refusal {
            return refusal.clone();
        }
        if !std::mem::take(&mut at_once) {
            let Some(wait) = waits.next().filter(|wait| *wait < left()) else {
                return copies.refusal.unwrap_or(Err(super::rpc::RpcError::Timeout));
            };
            tracing::debug!(%target, %kind, ?wait, "the provider does not know this node's key yet: sending the call again");
            tokio::select! { biased;
                _ = sleep(wait) => {}
                answer = copies.first_answer() => return answer,
            }
        }
        // Here every copy sent so far has been refused, or none was sent.
        if let Some(refusal) = &copies.refusal
            && stop()
        {
            return refusal.clone();
        }
        #[cfg(feature = "tls")]
        if !brings_record && copies.refusal.as_ref().is_some_and(|r| refused_as(&kind, r, &CallerError::UnknownSigner)) {
            (framed, brings_record) = (with_own_record(ctx, &framed), true);
        }
        let nonce = copies.register();
        let again = copies.refusal.is_some();
        let sent = match &mut way {
            Way::Request => tokio::select! { biased;
                sent = super::rpc::send_request(ctx, &target, std::sync::Arc::clone(&kind), nonce, framed.clone(), left(), again, None) => sent,
                answer = copies.first_answer() => return answer,
            },
            Way::Tickets(tickets) => {
                tickets.send(ctx, &target, nonce, &framed, left(), again);
                true
            }
        };
        if !sent {
            // This copy never left, and those before it were refused: nothing ran.
            return copies.refusal.unwrap_or(Err(super::rpc::RpcError::NotSent));
        }
        while !copies.newest_refused {
            tokio::select! { biased;
                _ = &mut deadline => return Err(super::rpc::RpcError::Timeout),
                answer = copies.answer() => if let Some(answer) = answer { return answer },
            }
        }
    }
}

/// The copies [`call_until_known`] has sent, and what came back.
struct Copies<'a> {
    kind: std::sync::Arc<str>,
    replies: super::rpc::Replies<'a>,
    /// The copy sent last, and whether it was refused. Each one before it was, or it would not have been sent.
    newest: usize,
    newest_refused: bool,
    /// The last refusal.
    refusal: Option<Result<Bytes, RpcError>>,
}

impl Copies<'_> {
    /// One more copy: the nonce it is sent under.
    fn register(&mut self) -> u64 {
        if self.refusal.is_some() {
            self.newest += 1;
        }
        self.newest_refused = false;
        self.replies.register()
    }

    /// The next reply: `Some`, an answer that is not the refusal, to any copy; `None`, a refusal, noted.
    async fn answer(&mut self) -> Option<Result<Bytes, RpcError>> {
        let (copy, answer) = self.replies.next().await;
        // A copy that is not the first: that it was not run says nothing of those before, whose refusal stands.
        if answer == Err(RpcError::Busy) && let Some(refusal) = &self.refusal {
            return Some(refusal.clone());
        }
        if !refused_as(&self.kind, &answer, &CallerError::UnknownSigner) && !refused_as(&self.kind, &answer, &CallerError::NotShown) {
            return Some(answer);
        }
        self.newest_refused |= copy == self.newest;
        self.refusal = Some(answer);
        None
    }

    /// The first answer that is not the refusal.
    async fn first_answer(&mut self) -> Result<Bytes, RpcError> {
        loop {
            if let Some(answer) = self.answer().await {
                return answer;
            }
        }
    }
}

/// [`refused_as`] for [`CallerError::UnknownSigner`], as a gateway has the answer.
#[cfg(any(feature = "gateway", test))]
fn unknown_signer_refused(kind: &str, sent: &Result<Bytes, GatewayDispatchError>) -> bool {
    match sent {
        Ok(reply) => reply_refuses_as(kind, reply, &CallerError::UnknownSigner),
        Err(GatewayDispatchError::Refused(r)) => r.reason == CallerError::UnknownSigner.code(),
        Err(_) => false,
    }
}

/// Is `answer` a receive boundary's refusal for `why`: the node's own, by its kind, or one in a form of its own ([`reply_refuses_as`])?
fn refused_as(kind: &str, answer: &Result<Bytes, RpcError>, why: &CallerError) -> bool {
    match answer {
        Err(RpcError::Refused(r)) => r.reason == why.code(),
        Ok(reply) => reply_refuses_as(kind, reply, why),
        Err(_) => false,
    }
}

/// Is `answer` a receive boundary's refusal for `why` (one with nothing of the call's in its text) in a form of its own? The MCP tool loop and `llm.invoke`
/// have one. **Under any other kind it is an application's answer, whatever its words**: taken for a refusal it would have the call sent again.
fn reply_refuses_as(kind: &str, answer: &[u8], why: &CallerError) -> bool {
    use crate::signal::signal_kind::{LLM_INVOKE, MCP_INVOKE};
    // Every one of them is short; a large answer is not parsed.
    if ![MCP_INVOKE, LLM_INVOKE].contains(&kind) || answer.len() > 4_096 {
        return false;
    }
    let Ok(v) = serde_json::from_slice::<serde_json::Value>(answer) else { return false };
    if kind == LLM_INVOKE {
        return v["error"] == "caller_context_refused" && v["detail"] == why.to_string();
    }
    v["error"]["code"] == -32022
        && v["error"]["message"].as_str().is_some_and(|t| t.starts_with("caller context refused"))
        && v["error"]["data"]["reason"] == why.code()
}

/// The dispatch's error for an RPC error: `NotSent` is the gateway's own fact (#864); every other is the provider's
/// silence or a size refusal, carried as [`GatewayDispatchError::Rpc`].
#[cfg(any(feature = "gateway", test))]
fn dispatch_error(e: RpcError) -> GatewayDispatchError {
    match e {
        RpcError::NotSent => GatewayDispatchError::NotSent,
        RpcError::Busy => GatewayDispatchError::Busy,
        RpcError::Refused(r) => GatewayDispatchError::Refused(r),
        other => GatewayDispatchError::Rpc(other),
    }
}

/// **Frame a gateway's envelope, minting its `call:` mandate** where this gateway mints for `kind`
/// (identity-and-lifecycle I4, PR 2; `call_issuer::mints_for`): the mint is drawn once the envelope's id is known, its
/// term `c{n}`. Returns the framed payload (`None` past [`MAX_ENVELOPE_BYTES`]) and what was minted, whose records the
/// caller writes ([`call_issuer::record`](super::call_issuer::record)) before it sends — and only if the frame fits.
#[cfg(all(feature = "gateway", feature = "tls", feature = "compliance", test))]
#[allow(clippy::too_many_arguments)] // the envelope's fields, each one
pub(crate) fn frame_minting(
    ctx: &TaskCtx,
    target: &NodeId,
    principal: &str,
    scopes: &[String],
    kind: &str,
    payload: Bytes,
    mandate: Option<&serde_json::Value>,
    resource: Option<&str>,
    client: Option<&(super::client_sig::ClientSignature, super::client_sig::ClientNonce)>,
    ot: Option<&str>,
    now: u64,
) -> (Option<Bytes>, Option<super::call_issuer::Minted>) {
    let (framed, minted) = frame_minting_with_id(ctx, target, principal, scopes, kind, payload, mandate, resource, client, ot, now);
    (framed.map(|(f, _)| f), minted)
}

/// `frame_minting`, with the envelope's id (#974's sixth review: the dispatch record takes it from the framing, not
/// from a re-parse of the frame).
#[cfg(all(feature = "gateway", feature = "tls"))]
#[allow(clippy::too_many_arguments)] // the envelope's fields, each one
pub(crate) fn frame_minting_with_id(
    ctx: &TaskCtx,
    target: &NodeId,
    principal: &str,
    scopes: &[String],
    kind: &str,
    payload: Bytes,
    mandate: Option<&serde_json::Value>,
    resource: Option<&str>,
    client: Option<&(super::client_sig::ClientSignature, super::client_sig::ClientNonce)>,
    ot: Option<&str>,
    now: u64,
) -> (Option<(Bytes, u64)>, Option<super::call_issuer::Minted>) {
    let minted = std::sync::Mutex::new(None);
    let app = payload.clone();
    let mint = |n: u64| {
        let m = super::call_issuer::mint(ctx, kind, &app, resource, target, n, now)?;
        let cm = m.cm.clone();
        *minted.lock().unwrap_or_else(|e| e.into_inner()) = Some(m);
        Some(cm)
    };
    let minting = super::call_issuer::mints_for(ctx, kind);
    let framed = frame_envelope_with_id(ctx, target, kind, principal, scopes, payload, mandate, resource, client, ot, now, if minting { Some(&mint) } else { None });
    (framed, minted.into_inner().unwrap_or_else(|e| e.into_inner()))
}

/// Identity-and-lifecycle I5: the exchanged token an OIDC user's call carries — `Some` only on a gateway that
/// exchanges, for an `oidc:` principal, on a kind [`needs_exchanged_token`](super::exchanged_token::needs_exchanged_token)
/// names (the maintainer's decision, 2026-11-11). The user's own bearer is what is exchanged, never what is sent.
#[cfg(any(feature = "gateway", test))]
#[allow(unused_variables)]
async fn exchanged_token_for(ctx: &TaskCtx, caller: &ResolvedPrincipal, kind: &str) -> Result<Option<String>, &'static str> {
    #[cfg(feature = "compliance")]
    {
        let Some(exchanger) = ctx.oidc_exchanger.get() else { return Ok(None) };
        if !caller.principal.starts_with("oidc:") || !super::exchanged_token::needs_exchanged_token(&ctx.config, kind) {
            return Ok(None);
        }
        let Some(subject) = caller.subject_token.as_ref() else { return Err("oidc_exchange_no_subject_token") };
        let Some(tls) = ctx.tls.get() else { return Err("oidc_exchange_no_identity") };
        exchanger.exchange(&subject.0, &tls.signing_key()).await.map(Some)
    }
    #[cfg(not(feature = "compliance"))]
    Ok(None)
}

/// The mandate a caller presented in `params._meta.mandate`, if any, to carry to the provider
/// (closure plan C2). Carried as sent; the provider verifies it.
#[cfg(feature = "gateway")]
pub(crate) fn presented_mandate(params: &serde_json::Value) -> Option<&serde_json::Value> {
    params.get("_meta").and_then(|m| m.get("mandate")).filter(|v| !v.is_null())
}

#[cfg(any(feature = "gateway", test))]
#[allow(unused_variables)]
fn refused(reason: &'static str) {
    #[cfg(feature = "metrics")]
    metrics::counter!("mycelium_gateway_caller_refusals_total", "reason" => reason).increment(1);
}

// ── Wire envelope ────────────────────────────────────────────────────────────

#[derive(Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "fuzz-internals", derive(Debug, PartialEq))]
struct Envelope {
    v: u8,
    /// principal
    p: String,
    /// gateway node id
    via: String,
    /// granted scopes
    s: Vec<String>,
    /// issued_at_ms
    t: u64,
    /// The envelope's id: the issuing gateway's HLC at framing, so unique per gateway.
    n: u64,
    /// The node the envelope is addressed to.
    o: String,
    /// The process of it the call names if it goes by relays (`mycelium_core::process`), inside `sig`; 0 for none.
    #[serde(default)]
    op: u64,
    /// The gateway's signature, `call/envelope` over [`envelope_payload`], in the form a record carries it
    /// (`sig::Signature`). Absent on a mesh without identities.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    sig: Option<String>,
    /// The presented mandate, as JSON (closure plan C2). Absent on the wire when there is none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    m: Option<serde_json::Value>,
    /// The resource the call claims to act on (closure plan C3), inside `sig`, as its absence is. Absent when not named.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    r: Option<String>,
    /// The client's own signature (identity-and-lifecycle I1, D1′), carried as the client sent it. It authenticates
    /// itself, and `sig` covers its digest.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    cs: Option<super::client_sig::ClientSignature>,
    /// The client's `(issued_at, instance, counter)`, beside `cs`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    cn: Option<super::client_sig::ClientNonce>,
    /// The OIDC user's **exchanged token** (identity-and-lifecycle I5): an RFC 8693 assertion for `oidc.exchange_audience`,
    /// DPoP-bound to the gateway's node key.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    ot: Option<String>,
    /// The gateway's **`call:` mandate** for this call (identity-and-lifecycle I4): the envelope's second mandate
    /// slot, a `PresentedCallMandate` as JSON. `sig` covers its digest, as `m`'s. The mandate, its possession
    /// proof and its checkpoint are signed by the gateway's node key, and its term must be `c{n}` of this envelope
    /// (the id inside the signature), so one lifted from another envelope does not fit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    cm: Option<serde_json::Value>,
    /// The **certificate record** of the node that signed this (`via`), in base64, on a copy sent after the provider said that it does not know the key. It proves itself, so
    /// `sig` does not cover it, and the copy is the same call as the first.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    nr: Option<String>,
    /// Fields this version does not define, kept so a verifier can see them: a `correlation` or `parent` placed here
    /// (adopter-surface X4) sits outside every signature and is never read — counted, and the record's field stays
    /// empty. Never produced by this crate; absent on the wire when empty, so the envelope's bytes are unchanged.
    #[serde(default, flatten, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    x: std::collections::BTreeMap<String, serde_json::Value>,
}

/// Build the framed payload: magic ‖ len ‖ envelope ‖ application payload. Signs under a `tls`
/// identity; otherwise the envelope is unsigned (see [`CallerAttestation::UnauthenticatedMesh`]).
/// `None` when the envelope would exceed the bound a receiver accepts (`MAX_ENVELOPE_BYTES`) —
/// the producer never truncates (review finding 4).
pub(crate) fn frame_with_context(ctx: &TaskCtx, target: &NodeId, kind: &str, principal: &str, scopes: &[String], app: Bytes) -> Option<Bytes> {
    frame_with_context_and_mandate(ctx, target, kind, principal, scopes, app, None, None)
}

/// [`frame_with_context`], carrying a presented mandate for the provider to verify (closure plan C2).
/// `None` when the envelope, mandate included, would exceed `MAX_ENVELOPE_BYTES`.
#[allow(clippy::too_many_arguments)] // the envelope's fields, each one
pub(crate) fn frame_with_context_and_mandate(
    ctx: &TaskCtx,
    target: &NodeId,
    kind: &str,
    principal: &str,
    scopes: &[String],
    app: Bytes,
    mandate: Option<&serde_json::Value>,
    resource: Option<&str>,
) -> Option<Bytes> {
    // Dated by the wall clock: whoever receives it checks that against a lifetime, by a clock of its own.
    frame_with_context_at(ctx, target, kind, principal, scopes, app, mandate, resource, ctx.hlc.moment().wall_ms)
}

/// [`frame_with_context_and_mandate`] at a given issue time — the one place an envelope is built.
#[allow(clippy::too_many_arguments)] // the envelope's fields, each one
pub(crate) fn frame_with_context_at(
    ctx: &TaskCtx,
    target: &NodeId,
    kind: &str,
    principal: &str,
    scopes: &[String],
    app: Bytes,
    mandate: Option<&serde_json::Value>,
    resource: Option<&str>,
    issued_at_ms: u64,
) -> Option<Bytes> {
    frame_with_client_signature_at(ctx, target, kind, principal, scopes, app, mandate, resource, None, issued_at_ms)
}

/// [`frame_with_context_at`], carrying the client's own signature (`cs`/`cn`, identity-and-lifecycle I1) as the
/// client sent it — the one place an envelope is built.
#[allow(clippy::too_many_arguments)] // the envelope's fields, each one
pub(crate) fn frame_with_client_signature_at(
    ctx: &TaskCtx,
    target: &NodeId,
    kind: &str,
    principal: &str,
    scopes: &[String],
    app: Bytes,
    mandate: Option<&serde_json::Value>,
    resource: Option<&str>,
    client: Option<&(super::client_sig::ClientSignature, super::client_sig::ClientNonce)>,
    issued_at_ms: u64,
) -> Option<Bytes> {
    frame_envelope_at(ctx, target, kind, principal, scopes, app, mandate, resource, client, None, issued_at_ms)
}

/// [`frame_with_client_signature_at`], carrying an OIDC user's exchanged token (`ot`, identity-and-lifecycle I5) — the one place an envelope is built. `None` when the envelope would exceed
/// [`MAX_ENVELOPE_BYTES`]: the producer refuses (`caller_context_too_large`), never truncates.
#[allow(clippy::too_many_arguments)] // the envelope's fields, each one
pub(crate) fn frame_envelope_at(
    ctx: &TaskCtx,
    target: &NodeId,
    kind: &str,
    principal: &str,
    scopes: &[String],
    app: Bytes,
    mandate: Option<&serde_json::Value>,
    resource: Option<&str>,
    client: Option<&(super::client_sig::ClientSignature, super::client_sig::ClientNonce)>,
    ot: Option<&str>,
    issued_at_ms: u64,
) -> Option<Bytes> {
    frame_envelope_minting_at(ctx, target, kind, principal, scopes, app, mandate, resource, client, ot, issued_at_ms, None)
}

/// [`frame_envelope_at`], with the envelope's id.
#[allow(clippy::too_many_arguments)] // the envelope's fields, each one
#[cfg(all(feature = "gateway", not(feature = "tls")))]
pub(crate) fn frame_envelope_at_with_id(
    ctx: &TaskCtx,
    target: &NodeId,
    kind: &str,
    principal: &str,
    scopes: &[String],
    app: Bytes,
    mandate: Option<&serde_json::Value>,
    resource: Option<&str>,
    client: Option<&(super::client_sig::ClientSignature, super::client_sig::ClientNonce)>,
    ot: Option<&str>,
    issued_at_ms: u64,
) -> Option<(Bytes, u64)> {
    frame_envelope_with_id(ctx, target, kind, principal, scopes, app, mandate, resource, client, ot, issued_at_ms, None)
}

/// **A self-addressed `mcp.invoke` this node's gateway is waiting on** (#974's fourth to eighth reviews): recorded in
/// [`TaskCtx::self_dispatches`] under the envelope's id — when the dispatch began, on the node's monotonic clock, how
/// long the dispatcher waits, this guard's token, and whether a delivery of it has been claimed — for **exactly** as
/// long as the dispatcher waits. The guard removes it when `rpc_call_framed` returns, only if it is still this
/// guard's. A gateway-hosted tool's loop **claims** it (marks it taken, [`claim_self_dispatch`]) when a delivery
/// arrives, so a second delivery finds it taken and is dropped unanswered; and checks it is still there just before
/// the handler runs ([`self_dispatch_waiting`]), so a dispatcher that gave up during the provider's checks has its call
/// dropped too. The map holds only calls in flight. An envelope id that collides at the HLC's ceiling re-records under
/// another token: the earlier dispatch's call is then claimed against the later one's record, or — since the loop
/// carries the token it claimed and checks it before the handler — dropped; never answered twice.
#[cfg(feature = "gateway")]
struct SelfDispatch<'a> {
    ctx: &'a TaskCtx,
    id: u64,
    token: u64,
}

/// The token of the next [`SelfDispatch`].
#[cfg(feature = "gateway")]
static SELF_DISPATCH_TOKENS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

#[cfg(feature = "gateway")]
impl<'a> SelfDispatch<'a> {
    /// Record envelope `id` if it is an `mcp.invoke` this node sends itself; `None` for anything else.
    fn record(ctx: &'a TaskCtx, target: &NodeId, kind: &str, id: u64, wait: Duration) -> Option<Self> {
        if *target != ctx.node_id || kind != crate::signal::signal_kind::MCP_INVOKE {
            return None;
        }
        let token = SELF_DISPATCH_TOKENS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        ctx.self_dispatches.pin().insert(id, (mycelium_core::sim_seam::mono_instant(), wait, token, None));
        Some(Self { ctx, id, token })
    }
}

#[cfg(feature = "gateway")]
impl Drop for SelfDispatch<'_> {
    fn drop(&mut self) {
        let token = self.token;
        // Retry-safe: the closure reads only the entry it is handed.
        self.ctx.self_dispatches.pin().compute(self.id, |existing| match existing {
            Some((_, (_, _, t, _))) if *t == token => papaya::Operation::Remove,
            _ => papaya::Operation::Abort(()),
        });
    }
}

/// What [`claim_self_dispatch`] found.
#[cfg(feature = "gateway")]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Claim {
    /// Claimed for this loop: when the dispatch began, how long its dispatcher waits, and its guard's token.
    Claimed(std::time::Instant, Duration, u64),
    /// Already claimed **by this loop**: a second delivery of the envelope.
    Again,
    /// Already claimed by **another** loop (another registration of the name, as in a takeover): not this loop's call.
    ByOther,
    /// No record: the dispatcher stopped waiting, or never was.
    Absent,
}

/// **Claim** the dispatch this node's gateway is waiting on for envelope `id`, for the tool loop of registration
/// `claimer` — mark it taken, leaving it for the dispatcher's guard to remove (#974's eighth and ninth reviews).
#[cfg(feature = "gateway")]
pub(crate) fn claim_self_dispatch(ctx: &TaskCtx, id: u64, claimer: u64) -> Claim {
    // Retry-safe: the closure reads only the entry it is handed.
    match ctx.self_dispatches.pin().compute(id, |existing| match existing {
        Some((_, &(start, wait, token, None))) => papaya::Operation::Insert((start, wait, token, Some(claimer))),
        Some((_, &(_, _, _, Some(by)))) => papaya::Operation::Abort(by == claimer),
        None => papaya::Operation::Abort(false),
    }) {
        papaya::Compute::Updated { old: (_, &(start, wait, token, _)), .. } => Claim::Claimed(start, wait, token),
        papaya::Compute::Aborted(true) => Claim::Again,
        papaya::Compute::Aborted(false) if ctx.self_dispatches.pin().contains_key(&id) => Claim::ByOther,
        _ => Claim::Absent,
    }
}

/// Whether the dispatcher of envelope `id` whose guard holds `token` is still waiting — its record not yet removed,
/// and still its own (#974's ninth review: an id colliding at the HLC's ceiling re-records under another token).
#[cfg(feature = "gateway")]
pub(crate) fn self_dispatch_waiting(ctx: &TaskCtx, id: u64, token: u64) -> bool {
    ctx.self_dispatches.pin().get(&id).is_some_and(|&(_, _, t, _)| t == token)
}

/// Test hook: record envelope `id` as a self-dispatch begun at `start`, waiting `wait`.
#[cfg(all(test, feature = "compliance"))]
pub(crate) fn test_record_self_dispatch(ctx: &TaskCtx, framed: &Bytes, start: std::time::Instant, wait: Duration) -> u64 {
    let Frame::Framed { envelope, .. } = split_frame(framed) else { panic!("framed") };
    let id = serde_json::from_slice::<Envelope>(&envelope).expect("an envelope").n;
    ctx.self_dispatches.pin().insert(id, (start, wait, 0, None));
    id
}

/// What mints an envelope's `call:` mandate (`cm`, identity-and-lifecycle I4): given the envelope's id `n`, the
/// `PresentedCallMandate` for term `c{n}` as JSON, or `None` for no mandate.
pub(crate) type CallMint<'a> = &'a (dyn Fn(u64) -> Option<serde_json::Value> + 'a);

/// [`frame_envelope_at`], with the envelope's second mandate slot. The mint is called once the envelope's id is
/// drawn, because the mandate's term is that id: the gateway's own (`call_issuer::mint`, under
/// `gateway_mint_call_mandates`) from `gateway_rpc_call_with_mandate`, and the tests' `call_mint`.
#[allow(clippy::too_many_arguments)] // the envelope's fields, each one
pub(crate) fn frame_envelope_minting_at(
    ctx: &TaskCtx,
    target: &NodeId,
    kind: &str,
    principal: &str,
    scopes: &[String],
    app: Bytes,
    mandate: Option<&serde_json::Value>,
    resource: Option<&str>,
    client: Option<&(super::client_sig::ClientSignature, super::client_sig::ClientNonce)>,
    ot: Option<&str>,
    issued_at_ms: u64,
    mint: Option<CallMint<'_>>,
) -> Option<Bytes> {
    frame_envelope_with_id(ctx, target, kind, principal, scopes, app, mandate, resource, client, ot, issued_at_ms, mint).map(|(f, _)| f)
}

/// [`frame_envelope_minting_at`], with the envelope's id `n`.
#[allow(clippy::too_many_arguments)] // the envelope's fields, each one
fn frame_envelope_with_id(
    ctx: &TaskCtx,
    target: &NodeId,
    kind: &str,
    principal: &str,
    scopes: &[String],
    app: Bytes,
    mandate: Option<&serde_json::Value>,
    resource: Option<&str>,
    client: Option<&(super::client_sig::ClientSignature, super::client_sig::ClientNonce)>,
    ot: Option<&str>,
    issued_at_ms: u64,
    mint: Option<CallMint<'_>>,
) -> Option<(Bytes, u64)> {
    let via = ctx.node_id.to_string();
    let id = ctx.hlc.tick();
    let to = target.to_string();
    let mut env = Envelope {
        v: CALLER_CONTEXT_VERSION,
        p: principal.to_string(),
        via,
        s: scopes.to_vec(),
        t: issued_at_ms,
        n: id,
        o: to,
        op: match *target == ctx.node_id {
            true => 0,
            false => mycelium_core::ops::known_process(ctx, target).unwrap_or(0),
        },
        sig: None,
        m: mandate.cloned(),
        r: resource.map(str::to_string),
        cs: client.map(|c| c.0.clone()),
        cn: client.map(|c| c.1.clone()),
        ot: ot.map(str::to_string),
        cm: mint.and_then(|mint| mint(id)),
        nr: None, x: Default::default(),
    };
    env.sig = attest(ctx, &env, kind, &app);
    let env_bytes = serde_json::to_vec(&env).ok()?;
    if env_bytes.len() > MAX_ENVELOPE_BYTES {
        return None;
    }
    Some((put_frame(&env_bytes, app)?, id))
}

/// The process a framed call names, as its envelope says it; `None` for a payload with no envelope. The road reads the name here, so that the call
/// cannot leave under another than the one signed.
pub(crate) fn named_in(framed: &Bytes) -> Option<mycelium_core::framing::CallName> {
    use mycelium_core::framing::CallName;
    let Frame::Framed { envelope, .. } = split_frame(framed) else { return None };
    #[derive(Deserialize)]
    struct Named { #[serde(default)] op: u64 }
    let Named { op } = serde_json::from_slice(&envelope).ok()?;
    Some(if op == 0 { CallName::StraightOnly } else { CallName::Process(op) })
}

/// Magic ‖ u16 length, big-endian ‖ envelope ‖ application payload: what follows an RPC's nonce, and what [`split_frame`] reads.
fn put_frame(envelope: &[u8], app: Bytes) -> Option<Bytes> {
    let len = u16::try_from(envelope.len()).ok()?;
    let mut buf = BytesMut::with_capacity(FRAME_MAGIC.len() + 2 + envelope.len() + app.len());
    buf.put_slice(&FRAME_MAGIC);
    buf.put_u16(len);
    buf.put_slice(envelope);
    buf.put(app);
    Some(buf.freeze())
}

/// Whether the mesh shows who calls: a node with `[tls]` says with each call of its own whose act it is, and takes none that does not show it.
pub(crate) fn shows_who_calls(ctx: &TaskCtx) -> bool {
    #[cfg(feature = "tls")]
    {
        ctx.tls.get().is_some()
    }
    #[cfg(not(feature = "tls"))]
    {
        let _ = ctx;
        false
    }
}

/// **This node's own call, under `[tls]`, at a node that is no gateway.** It goes unsigned, with the time and the id of its envelope alone ("the act of the node that sends this"), which the
/// connection proves: its certificate names the caller, and the provider takes it on no other. A client of a gateway cannot send one ([`carries_caller_frame`]).
/// Where the call turns to the relays, or was not believed, it is the signed self envelope of [`frame_self`]: one for the call, signed when first needed.
/// **Both have one time and one id**, and a provider admits those once ([`ReplayWindows::once`]): an answer is not signed, so a relay that carries it can put a refusal in its
/// place, and the signed form that this draws must not run what the unsigned one ran.
pub(crate) struct OwnCall {
    bare: Bytes,
    name: mycelium_core::framing::CallName,
    sealed: mycelium_core::framing::Sealed,
}

impl OwnCall {
    /// `name`: the process it is for, chosen before, and the one it is signed for.
    pub(crate) fn new(ctx: &TaskCtx, target: &NodeId, kind: &std::sync::Arc<str>, app: Bytes, name: mycelium_core::framing::CallName) -> Self {
        use mycelium_core::framing::CallName;
        let op = match name { CallName::Process(p) | CallName::Again(p) => p, CallName::StraightOnly | CallName::AsKnown => 0 };
        let env = Envelope {
            v: CALLER_CONTEXT_VERSION, p: node_principal(&ctx.node_id), via: ctx.node_id.to_string(), s: Vec::new(), t: ctx.hlc.moment().wall_ms, n: ctx.hlc.tick(),
            o: target.to_string(), op, sig: None, m: None, r: None, cs: None, cn: None, ot: None, cm: None, nr: None, x: Default::default(),
        };
        let bare = put_frame(&[env.t.to_le_bytes(), env.n.to_le_bytes()].concat(), app.clone()).unwrap_or_default();
        let kind = std::sync::Arc::clone(kind);
        #[cfg(feature = "tls")]
        let tls = ctx.tls.get().cloned();
        let sealed = mycelium_core::framing::Sealed::new(move || {
            let mut env = env.clone();
            #[cfg(feature = "tls")]
            if let Some(tls) = &tls {
                env.sig = sign_with(tls, &sig::domain::CALL_ENVELOPE, &envelope_payload(&env, &kind, &app));
            }
            #[cfg(not(feature = "tls"))]
            let _ = (&kind, &mut env);
            // A node's id is short: it fits.
            serde_json::to_vec(&env).ok().and_then(|bytes| put_frame(&bytes, app.clone())).unwrap_or_default()
        });
        Self { bare, name, sealed }
    }
}

/// The **self envelope** a gateway node wraps around its own RPCs
/// (`principal = node:{self}`, no scopes): what makes a bare RPC-shaped frame from that node
/// distinguishable from its own action. Falls back to the bare payload only if the envelope
/// cannot be built (it cannot exceed the bound: a node id is short).
pub(crate) fn frame_self(ctx: &TaskCtx, target: &NodeId, kind: &str, app: Bytes) -> Bytes {
    frame_with_context(ctx, target, kind, &node_principal(&ctx.node_id), &[], app.clone()).unwrap_or(app)
}

/// `sig`: this node's one signature over `env`, the `kind` of call it goes under and the payload it frames. `None` without a `tls` identity: an
/// unauthenticated mesh has nothing to sign with.
#[cfg(feature = "tls")]
fn attest(ctx: &TaskCtx, env: &Envelope, kind: &str, app: &[u8]) -> Option<String> {
    sign_as(ctx, &sig::domain::CALL_ENVELOPE, &envelope_payload(env, kind, app))
}

/// This node's signature over `payload` as a record of `domain`, in its fleet, as a record carries it. `None` without a
/// `tls` identity.
#[cfg(feature = "tls")]
pub(crate) fn sign_as(ctx: &TaskCtx, domain: &sig::Domain<sig::Fleet>, payload: &[u8]) -> Option<String> {
    sign_with(ctx.tls.get()?, domain, payload)
}

#[cfg(feature = "tls")]
fn sign_with(tls: &crate::tls::NodeTls, domain: &sig::Domain<sig::Fleet>, payload: &[u8]) -> Option<String> {
    let key = sig::SecretKey::ed25519(&tls.signing_key());
    // Fails only for a key of another suite, or a backend that Ed25519 does not use.
    Some(sig::sign(domain, tls.fleet(), &key, payload).ok()?.to_base64())
}

#[cfg(not(feature = "tls"))]
fn attest(_ctx: &TaskCtx, _env: &Envelope, _kind: &str, _app: &[u8]) -> Option<String> {
    None
}

/// A nonce-stripped RPC payload, classified. Four outcomes (review finding 4): a
/// recognised frame that is malformed is **not** an unframed payload.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Frame {
    /// No frame magic: the whole payload is the application payload.
    Unframed(Bytes),
    /// A well-formed frame: the envelope bytes and the application payload after it.
    Framed { envelope: Bytes, app: Bytes },
    /// The sender's own act, unsigned ([`OwnCall`]): when it was made, its id, and the application payload after them.
    Own { issued_at_ms: u64, id: u64, app: Bytes },
    /// The frame magic prefix is present but the frame cannot be used: an unsupported version, a
    /// truncated header, a declared length beyond the bound or beyond the payload. The
    /// application payload is undefined; the request must be refused.
    Malformed(&'static str),
}

/// Does a **client-supplied** payload carry a caller-context frame where one would be read?
///
/// An RPC payload is `[8-byte nonce][frame][application bytes]`, so a client that controls every
/// byte of a raw emission can prepend its own envelope. The gateway emits those bytes verbatim with
/// itself as the sender, so `via` matches by construction and the envelope verifies as this node's.
/// The pre-existing `CallerError::Missing` guard only catches *bare* bytes; a client that supplies a
/// frame walked straight past it.
///
/// Raw-emission routes call this and refuse. A legitimate caller context is constructed by the auth
/// layer and never by a request body.
/// Found by the Phase-C adversarial audit (items 1+2+7).
///
/// Gated: the raw-emission routes it guards exist only with the gateway. (A minimal build has no
/// route through which a client could supply bytes at all.)
#[cfg(any(feature = "gateway", test))]
pub(crate) fn carries_caller_frame(payload: &[u8]) -> bool {
    let start = 8; // past the RPC nonce
    payload.len() >= start + FRAME_MAGIC_PREFIX.len()
        && payload[start..start + FRAME_MAGIC_PREFIX.len()] == FRAME_MAGIC_PREFIX
}

/// Classify a nonce-stripped RPC payload (see [`Frame`]).
pub(crate) fn split_frame(after_nonce: &Bytes) -> Frame {
    let prefix = FRAME_MAGIC_PREFIX.len();
    if after_nonce.len() < prefix || after_nonce[..prefix] != FRAME_MAGIC_PREFIX {
        return Frame::Unframed(after_nonce.clone());
    }
    let hdr = FRAME_MAGIC.len() + 2;
    if after_nonce.len() < hdr {
        return Frame::Malformed("truncated frame header");
    }
    if after_nonce[prefix] != CALLER_CONTEXT_VERSION {
        return Frame::Malformed("unsupported caller-context frame version");
    }
    let len = u16::from_be_bytes([after_nonce[hdr - 2], after_nonce[hdr - 1]]) as usize;
    if len > MAX_ENVELOPE_BYTES + RECORD_ROOM || after_nonce.get(hdr..hdr + len).is_some_and(|envelope| !within_bounds(envelope)) {
        return Frame::Malformed("envelope length exceeds the bound");
    }
    if after_nonce.len() < hdr + len {
        return Frame::Malformed("envelope truncated");
    }
    let (envelope, app) = (after_nonce.slice(hdr..hdr + len), after_nonce.slice(hdr + len..));
    // No JSON envelope is as short as the two numbers of an own act.
    match envelope.as_chunks::<8>() {
        ([at, id], []) => Frame::Own { issued_at_ms: u64::from_le_bytes(*at), id: u64::from_le_bytes(*id), app },
        _ => Frame::Framed { envelope, app },
    }
}

/// Fuzz hook (§12.6): drive the caller-context **envelope** decode exactly as [`verify`] does, up
/// to but not including the signature check.
///
/// [`split_frame`] only classifies; everything that actually reads the client's envelope happens
/// after it and **before** the signature is verified — the JSON decode, the `via` node id, and the carried
/// signature. Fuzzing the classification alone stops one layer short of the bytes an attacker shapes.
///
/// The invariant asserted is **signing-field stability**: the verifier rebuilds the signed message
/// from these parsed fields, so an envelope that parses one way and re-renders another would have
/// one credential verified and a different one acted on.
#[cfg(feature = "fuzz-internals")]
pub(crate) fn fuzz_envelope_decode(after_nonce: &Bytes) -> bool {
    let Frame::Framed { envelope, .. } = split_frame(after_nonce) else { return false };
    let Ok(env) = serde_json::from_slice::<Envelope>(&envelope) else { return false };

    let rendered = serde_json::to_vec(&env).expect("a parsed envelope must re-render");
    let again: Envelope =
        serde_json::from_slice(&rendered).expect("a rendered envelope must re-parse");
    assert_eq!(env, again, "an envelope did not survive its own round trip");

    // A `via` that is not a node id is a refusal, never a panic.
    let _ = env.via.parse::<NodeId>();

    // Read the carried signature exactly as `verify` does: the reader runs on attacker-shaped input under the
    // fuzzer's instrumentation, and what it reads renders back as it was.
    #[cfg(feature = "tls")]
    if let Some(carried) = &env.sig
        && let Ok(read) = sig::Signature::from_base64(carried)
    {
        assert_eq!(&read.to_base64(), carried, "a carried signature has two spellings");
    }
    true
}

#[cfg(feature = "tls")]
fn digest(app: &[u8]) -> [u8; 32] {
    use sha2::Digest as _;
    sha2::Sha256::digest(app).into()
}

/// **What the gateway signs**, as `call/envelope`: the principal, the gateway (`via`), the scopes (their count, then
/// each), the issue time, the payload's SHA-256, the id, the target, its process, the kind of call and the claimed resource (a byte, 1
/// where one is named, then the string, empty where none is), and the SHA-256 of [`beside`]. Integers are little-endian, `u64` but for the count; a string
/// is its `u32` length and its bytes.
///
/// The envelope does not carry the kind: a provider puts in the one the call came under ([`RpcRequest::kind`]), so a call
/// moved to another kind does not verify.
#[cfg(feature = "tls")]
fn envelope_payload(env: &Envelope, kind: &str, app: &[u8]) -> Vec<u8> {
    let mut buf = Vec::with_capacity(160 + env.p.len() + env.via.len() + env.o.len());
    put_field(&mut buf, env.p.as_bytes());
    put_field(&mut buf, env.via.as_bytes());
    buf.extend_from_slice(&(env.s.len() as u32).to_le_bytes());
    for s in &env.s {
        put_field(&mut buf, s.as_bytes());
    }
    buf.extend_from_slice(&env.t.to_le_bytes());
    buf.extend_from_slice(&digest(app));
    buf.extend_from_slice(&env.n.to_le_bytes());
    put_field(&mut buf, env.o.as_bytes());
    buf.extend_from_slice(&env.op.to_le_bytes());
    put_field(&mut buf, kind.as_bytes());
    buf.push(u8::from(env.r.is_some()));
    put_field(&mut buf, env.r.as_deref().unwrap_or_default().as_bytes());
    buf.extend_from_slice(&digest(&beside(env)));
    buf
}

/// **What travels beside the statement**, whose digest ends [`envelope_payload`]: the mandate (`m`), the gateway's `call:`
/// mandate (`cm`), the client's signature (`cs`), its nonce (`cn`) and the user's exchanged token (`ot`), in that order. Each
/// is a byte, 1 where it is there, and a string, empty where it is not: the token as it is, the others in canonical JSON
/// (RFC 8785). Each proves itself, but none proves that it was
/// there: signed here, one that a relay takes out or puts in is refused.
#[cfg(feature = "tls")]
fn beside(env: &Envelope) -> Vec<u8> {
    let (cs, cn) = (env.cs.as_ref().map(|v| serde_json::json!(v)), env.cn.as_ref().map(|v| serde_json::json!(v)));
    let mut buf = Vec::new();
    for value in [&env.m, &env.cm, &cs, &cn] {
        // `null` is read back as absent.
        let value = value.as_ref().filter(|v| !v.is_null());
        buf.push(u8::from(value.is_some()));
        put_field(&mut buf, value.map(super::client_sig::canonical_json).unwrap_or_default().as_bytes());
    }
    buf.push(u8::from(env.ot.is_some()));
    put_field(&mut buf, env.ot.as_deref().unwrap_or_default().as_bytes());
    buf
}

/// A string of a signed payload: a little-endian `u32` length, then its bytes.
#[cfg(feature = "tls")]
pub(crate) fn put_field(buf: &mut Vec<u8>, field: &[u8]) {
    buf.extend_from_slice(&(field.len() as u32).to_le_bytes());
    buf.extend_from_slice(field);
}

/// Test hook: a verifier that has not learned a gateway's key yet, for as long as the entry is here, whatever a fold of the
/// certificate records finds meanwhile. Keyed `"{verifier} {gateway}"`.
#[cfg(all(test, feature = "tls"))]
pub(crate) static TEST_KEYS_NOT_LEARNED: std::sync::LazyLock<papaya::HashSet<String>> = std::sync::LazyLock::new(papaya::HashSet::new);

/// Keys this node trusts to have signed for `node`: the retained identity set (`sys/identity`
/// and CA anchors) plus this node's own current key when `node` is self, minus the keys `node` has
/// revoked (in every `tls` build since post-360 plan row Q).
#[cfg(feature = "tls")]
pub(crate) fn verifying_keys_for(ctx: &TaskCtx, node: &NodeId) -> Vec<[u8; 32]> {
    #[cfg(feature = "compliance")]
    {
        super::helpers::known_verifying_keys(ctx, node)
    }
    #[cfg(not(feature = "compliance"))]
    {
        let mut keys: Vec<[u8; 32]> = ctx.trusted_keys(node);
        if node == &ctx.node_id
            && let Some(t) = ctx.tls.get()
        {
            let cur = t.verifying_key_bytes();
            if !keys.contains(&cur) {
                keys.push(cur);
            }
        }
        // Post-360 plan row Q: revocations reach this build too.
        ctx.retain_trusted(node, &mut keys);
        keys
    }
}

/// [`verifying_keys_for`] as the signing envelope's verifier takes them, each read once and kept (`sig::KeyCache`). Which
/// keys count is asked at every call. Not `CoreCtx::trusted_public_keys`: that one leaves out this node's own key when it
/// is newer than its certificate record, and a gateway calls tools on its own node.
#[cfg(feature = "tls")]
pub(crate) fn verifying_public_keys_for(ctx: &TaskCtx, node: &NodeId) -> Vec<sig::PublicKey> {
    verifying_keys_for(ctx, node).iter().filter_map(|raw| ctx.sig_keys.ed25519(raw)).collect()
}

/// The keys this node itself has retired, each with the last moment (ms) it signed for this node. A key it called stolen is not
/// among them.
#[cfg(all(feature = "gateway", feature = "tls"))]
pub(crate) fn own_retired_keys(ctx: &TaskCtx) -> Vec<([u8; 32], u64)> {
    let Some(standing) = ctx.key_standing.get(&ctx.node_id) else { return Vec::new() };
    let own = standing.ended.iter().filter(|(key, _)| ctx.is_key_retired(&ctx.node_id, key));
    own.map(|(key, end)| (*key, mycelium_core::hlc::physical_ms(end.cut_off))).collect()
}

/// Is `carried` a signature of `node`'s over `payload` as a record of `domain`, in this node's fleet, under a key that counts
/// for `node` now ([`verifying_public_keys_for`])?
#[cfg(all(feature = "gateway", feature = "tls"))]
pub(crate) fn signed_by_node(ctx: &TaskCtx, domain: &sig::Domain<sig::Fleet>, node: &NodeId, payload: &[u8], carried: &str) -> bool {
    signed_under(ctx, domain, &verifying_public_keys_for(ctx, node), payload, carried)
}

/// [`signed_by_node`], and for a record **this** node made at `made_ms`, also under a key it has retired since.
///
/// **For what a door wrote of a grant's use, for the grant an issuer is asked to revoke, and for an issuer's own records of a grant
/// that are to be collected.** `made_ms` is the record's
/// own word, so whoever kept a copy of a retired key can date a record back and have it taken here. For these that wins nothing: a
/// use read so is still a use, a release the door's memory does not hold reads as a replayed one, a grant is read here only to
/// be ended, and what is collected is past the age at which any grant has ended, by the checkpoint's own time and this node's memory. (A gateway also takes the
/// records of a call **its memory says is over** for its own so, to delete them.) A call's window or checkpoint read so hid its cancel, and a grant's checkpoint blocked its issue: those count under
/// today's keys alone.
#[cfg(all(feature = "gateway", feature = "tls"))]
pub(crate) fn signed_by_node_once(ctx: &TaskCtx, domain: &sig::Domain<sig::Fleet>, node: &NodeId, payload: &[u8], carried: &str, made_ms: u64) -> bool {
    let mut keys = verifying_public_keys_for(ctx, node);
    if node == &ctx.node_id {
        keys.extend(own_retired_keys(ctx).iter().filter(|(_, until)| made_ms <= *until).filter_map(|(raw, _)| ctx.sig_keys.ed25519(raw)));
    }
    signed_under(ctx, domain, &keys, payload, carried)
}

#[cfg(all(feature = "gateway", feature = "tls"))]
pub(crate) fn signed_under(ctx: &TaskCtx, domain: &sig::Domain<sig::Fleet>, keys: &[sig::PublicKey], payload: &[u8], carried: &str) -> bool {
    let (Some(tls), Ok(carried)) = (ctx.tls.get(), sig::Signature::from_base64(carried)) else { return false };
    sig::verify(domain, tls.fleet(), keys, payload, &carried).is_ok()
}

/// Verify the caller context carried by `req`, if any.
///
/// `Ok(None)`: no context — the sender acts for itself. `Ok(Some(_))`: a verified context.
/// `Err(_)`: a context was present and must be **refused**; never treat the call as the node's.
pub(crate) fn verify(ctx: &TaskCtx, req: &RpcRequest) -> Result<Option<GatewayCaller>, CallerError> {
    verify_at(ctx, req, ctx.hlc.moment())
}

/// [`verify`] at `now`: every clock comparison it makes — the envelope's freshness, an exchanged token's `iat`,
/// `nbf` and `exp` — reads this one instant, which [`verify_received`] then admits at (#759's review, M1).
fn verify_at(ctx: &TaskCtx, req: &RpcRequest, now: crate::mandate::Moment) -> Result<Option<GatewayCaller>, CallerError> {
    // Closure plan C5: a removed member is refused before any serve path, whatever it frames.
    if ctx.removed.is_node_removed(req.sender()) {
        return Err(CallerError::Removed);
    }
    let env_bytes = match req.frame() {
        // **Under `[tls]` bytes with no envelope are refused, also on their sender's own connection.** A client can have its gateway send them as a signal
        // (`signal/emit`, `shard/emit`), and they leave on the gateway's connection: taken for a call, they would be the gateway's act. A node says with each call
        // of its own that it is one ([`OwnCall`]), and those routes take no payload that says so ([`carries_caller_frame`]).
        Frame::Unframed(_) => {
            if shows_who_calls(ctx) || sender_promises_envelopes(ctx, req.sender()) {
                return Err(CallerError::Missing);
            }
            return Ok(None);
        }
        Frame::Malformed(why) => return Err(CallerError::Malformed(why.to_string())),
        // The node's own act, unsigned: the way it came shows whose, or nothing does.
        Frame::Own { issued_at_ms, .. } => {
            // As an envelope dated so: kept until its time came, such calls would fill the window and put its floor ahead of every later one's. Asked first: a node with
            // such a clock may be unknown here for that very reason, its records being dated so too, and is told what is wrong.
            if shows_who_calls(ctx) && too_far_ahead(ctx, issued_at_ms, now) {
                return Err(CallerError::Stale { issued_at_ms, now_ms: now.wall_ms });
            }
            return if req.0.straight { Ok(None) } else { Err(CallerError::NotShown) };
        }
        Frame::Framed { envelope, .. } => envelope,
    };
    let env: Envelope =
        serde_json::from_slice(&env_bytes).map_err(|e| CallerError::Malformed(e.to_string()))?;
    if env.v != CALLER_CONTEXT_VERSION {
        return Err(CallerError::Malformed(format!("unsupported envelope version {}", env.v)));
    }
    let via: NodeId = env
        .via
        .parse()
        .map_err(|_| CallerError::Malformed(format!("bad via node id '{}'", env.via)))?;
    if via != *req.sender() {
        return Err(CallerError::ViaMismatch { claimed: env.via, sender: req.sender().clone() });
    }
    // It names this process in its frame and another inside its signature: a relay changed the frame. Before the signature is read, for a process
    // that does not know the key yet would answer `unknown_signer`, and the caller would send the envelope again.
    if req.0.named != 0 && env.op != req.0.named {
        return Err(CallerError::OtherProcess);
    }

    #[cfg(feature = "tls")]
    let attestation = if let Some(tls) = ctx.tls.get() {
        let Some(carried) = env.sig.as_deref() else { return Err(CallerError::Unsigned) };
        let carried = sig::Signature::from_base64(carried).map_err(|r| CallerError::Malformed(r.to_string()))?;
        let keys = verifying_public_keys_for(ctx, &via);
        #[cfg(test)]
        let keys = if TEST_KEYS_NOT_LEARNED.pin().contains(&format!("{} {via}", ctx.node_id)) { vec![] } else { keys };
        let signer = sig::verify(&sig::domain::CALL_ENVELOPE, tls.fleet(), &keys, &envelope_payload(&env, req.kind(), &req.payload()), &carried)
            .map_err(|r| match r {
                // Refused either way, and sent again in vain: its key may be missing because its clock is ahead.
                sig::Refusal::NoKey | sig::Refusal::KeyKind | sig::Refusal::KeyHint if too_far_ahead(ctx, env.t, now) => CallerError::Stale { issued_at_ms: env.t, now_ms: now.wall_ms },
                sig::Refusal::NoKey | sig::Refusal::KeyKind | sig::Refusal::KeyHint => CallerError::UnknownSigner,
                sig::Refusal::Signature | sig::Refusal::TooManyKeys => CallerError::BadSignature,
                other => CallerError::Malformed(other.to_string()),
            })?;
        let signer: [u8; 32] = signer.as_bytes().try_into().expect("an Ed25519 key is 32 bytes");
        // Checked after the signature, so a forgery answers as one.
        if env.o != ctx.node_id.to_string() {
            return Err(CallerError::Misaddressed { to: env.o });
        }
        CallerAttestation::Signed { signer }
    } else {
        CallerAttestation::UnauthenticatedMesh
    };
    #[cfg(not(feature = "tls"))]
    let attestation = {
        let _ = ctx;
        CallerAttestation::UnauthenticatedMesh
    };

    // Post-360 row E: the envelope binds freshness. Its issue time is inside the signature (under
    // `tls`), and it is read here — before, it was signed and never checked, so a captured envelope and
    // payload verified for ever. Checked after the signature, so a forgery still answers as one.
    // `max_clock_drift_ms = 0` means *no drift bound* (`hlc.rs`, `configuration.md`): then there is no
    // future bound, and the age bound is `CALLER_CONTEXT_MAX_AGE_MS` alone (#613's review, finding 1 —
    // an RPC frame does not make this node observe the sender's clock, so a zero tolerance refused
    // every envelope from a gateway a few ms ahead).
    let drift = ctx.config.max_clock_drift_ms;
    if now.ended_ms.saturating_sub(env.t) > CALLER_CONTEXT_MAX_AGE_MS.saturating_add(drift) || too_far_ahead(ctx, env.t, now) {
        return Err(CallerError::Stale { issued_at_ms: env.t, now_ms: now.ended_ms });
    }

    // Identity-and-lifecycle I1 (D1′): the client's own signature, checked before any cache — the binding, the
    // signature, the key's standing, then its issue time on the envelope's window. Both or neither.
    let client_signed = match (&env.cs, &env.cn) {
        (None, None) => None,
        #[cfg(not(feature = "tls"))]
        (Some(_), Some(_)) => return Err(CallerError::ClientSignature("client_signature_unverifiable")),
        #[cfg(feature = "tls")]
        (Some(cs), Some(cn)) => {
            let signed = super::client_sig::check(ctx, &env.p, req.kind(), &req.payload(), env.r.as_deref(), cs, cn)
                .map_err(|r| CallerError::ClientSignature(r.code()))?;
            if !client_issue_time_fresh(ctx, signed.issued_at_ms, now) {
                return Err(CallerError::Stale { issued_at_ms: signed.issued_at_ms, now_ms: now.ended_ms });
            }
            Some(Box::new(signed))
        }
        _ => return Err(CallerError::ClientSignature("client_signature_malformed")),
    };

    // A token is checked by one gateway, and that one vouches for it: any member can sign an envelope that names it. A client's own
    // signature changes nothing here: no certificate names a node's id as the issuer (`tls::valid_client_segment`).
    if let Some(issuer) = token_issuer_node(&env.p)
        && issuer != via
    {
        return Err(CallerError::TokenOfAnotherGateway { issuer, sender: via });
    }
    if of_another_node(&via, &env.p) {
        return Err(CallerError::NotANamedGateway { sender: via, principal: env.p });
    }
    // Before the envelope's id is kept, so that one refused here uses nothing up.
    if matches!(attestation, CallerAttestation::Signed { .. }) && unnamed_gateways_refused(ctx) && from_no_named_gateway(ctx, &via, &env.p) {
        return Err(CallerError::NotANamedGateway { sender: via, principal: env.p });
    }

    // Identity-and-lifecycle I5: the OIDC user's exchanged token, or its absence on an action.
    let exchanged = exchanged_token_at(ctx, req, &env, &attestation, now)?;

    Ok(Some(GatewayCaller {
        exchanged,
        client_signed,
        misplaced_causal: env.x.contains_key("correlation") || env.x.contains_key("parent"),
        principal: env.p,
        via,
        scopes: env.s,
        issued_at_ms: env.t,
        attestation,
        mandate: env.m,
        resource: env.r,
        envelope_id: env.n,
        call_mandate: env.cm.map(Box::new),
    }))
}

/// Is a call dated further ahead of this node's clock than it may be? With no drift bound the future is still bounded — by the age bound, so a far-future
/// envelope (a re-dated replay on an unsigned mesh) is refused (#613's final review).
fn too_far_ahead(ctx: &TaskCtx, issued_at_ms: u64, now: crate::mandate::Moment) -> bool {
    let drift = ctx.config.max_clock_drift_ms;
    issued_at_ms.saturating_sub(now.wall_ms) > if drift == 0 { CALLER_CONTEXT_MAX_AGE_MS } else { drift }
}

/// Identity-and-lifecycle I5: the envelope's exchanged token at this provider. A provider that verifies them — its
/// `[oidc]` table sets `exchange_audience` — checks the token ([`super::exchanged_token::check`]), which is bound to the
/// key that signed the envelope, and refuses an `oidc:` principal's action
/// without one (`ot_required`). A provider that does not verify behaves as before I5. A build without `compliance`
/// refuses any `ot` (`not_in_build`) rather than running the call unverified.
#[allow(unused_variables)]
fn exchanged_token_at(
    ctx: &TaskCtx,
    req: &RpcRequest,
    env: &Envelope,
    attestation: &CallerAttestation,
    now: crate::mandate::Moment,
) -> Result<Option<Box<ExchangedToken>>, CallerError> {
    #[cfg(not(feature = "compliance"))]
    {
        if env.ot.is_some() {
            return Err(CallerError::ExchangedToken("not_in_build"));
        }
        Ok(None)
    }
    #[cfg(feature = "compliance")]
    {
        let Some(verifier) = ctx.oidc_verifier.get().filter(|v| v.config().exchange_audience.is_some()) else { return Ok(None) };
        let Some(ot) = env.ot.as_deref() else {
            if env.p.starts_with("oidc:") && super::exchanged_token::needs_exchanged_token(&ctx.config, req.kind()) {
                return Err(CallerError::ExchangedToken("ot_required"));
            }
            return Ok(None);
        };
        // The token is bound to the key that signed this envelope; on an unauthenticated mesh there is none.
        let CallerAttestation::Signed { signer } = attestation else {
            return Err(CallerError::ExchangedToken("ot_unverifiable"));
        };
        super::exchanged_token::check(verifier, ot, &env.p, signer, now, ctx.config.max_clock_drift_ms)
            .map(|t| Some(Box::new(t)))
            .map_err(CallerError::ExchangedToken)
    }
}

/// [`verify`] at a **receive boundary** — the one place a received request is checked against the
/// replay window (post-360 row E). Call it exactly once per received frame (`rpc_rx`, the SDK serve
/// stream, `llm.invoke`, the explain responder); everything that re-reads the request later calls
/// [`verify`], which keeps no state. [`CallerError::Replayed`] must be dropped without an answer.
///
/// Every refusal is counted here by its name ([`CallerRefusals`]), but for the late second copy of a control request, which is none.
pub(crate) fn verify_received(ctx: &TaskCtx, req: &RpcRequest) -> Result<Option<GatewayCaller>, CallerError> {
    received(ctx, req).inspect_err(|e| if !late_twin(req, e) { ctx.caller_refusals.note(e) })
}

/// Is this the slow copy of a control request, which is sent twice?
fn late_twin(req: &RpcRequest, e: &CallerError) -> bool {
    matches!(e, CallerError::Replayed { .. }) && mycelium_core::control_lane::is_control_kind(req.kind())
}

fn received(ctx: &TaskCtx, req: &RpcRequest) -> Result<Option<GatewayCaller>, CallerError> {
    // One instant for the whole boundary: what verified a token unexpired is what the windows prune at (#759's review,
    // M1 — the exchanged token's `exp` was read against the system clock and its window pruned against the HLC, which a
    // peer can push ahead of it, so a token in its last moments was forgotten as it was admitted).
    let now = ctx.hlc.moment();
    // B1, M2: a control kind's request is sent twice (the control lane and the shared path, one encoded
    // frame), and the shared twin can arrive after the seen-set trimmed its nonce. Its `Replayed` is
    // counted as a late duplicate, so `caller_envelopes_replayed` stays a replay signal.
    let count = |e: &CallerError| {
        if late_twin(req, e) {
            ctx.control_lane.stats.late_duplicates.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            #[cfg(feature = "metrics")]
            metrics::counter!("gossip_control_late_duplicates_total").increment(1);
        } else if e.unanswered() {
            ctx.caller_replay.count_replay();
        } else if let CallerError::NotANamedGateway { sender, principal } = e {
            ctx.unnamed_gateways.note(sender, principal, Unvouched::Refused);
        } else if let CallerError::TokenOfAnotherGateway { sender, .. } = e {
            ctx.unnamed_gateways.note(sender, "", Unvouched::OtherToken);
        }
    };
    let verified = verify_at(ctx, req, now).inspect_err(count)?;
    if let Frame::Own { issued_at_ms, id, .. } = req.frame()
        && shows_who_calls(ctx)
    {
        ctx.caller_replay.once(req.sender(), issued_at_ms, id, req.0.nonce, now.forget_ms, ctx.config.max_clock_drift_ms).inspect_err(count)?;
    }
    if let Some(c) = &verified {
        ctx.caller_replay.admit_uncounted(c, now.forget_ms, ctx.config.max_clock_drift_ms).inspect_err(count)?;
        // Identity-and-lifecycle I1: the client's `cn`, once per (principal, key, instance).
        #[cfg(feature = "tls")]
        if let Some(signed) = &c.client_signed {
            let horizon = now.back(CALLER_CONTEXT_MAX_AGE_MS.saturating_add(ctx.config.max_clock_drift_ms));
            let current = super::client_cert::current_mark(ctx, &c.principal).map(|m| m.key);
            match ctx.client_replay.admit(&c.principal, signed, current, horizon) {
                Ok(()) => {}
                Err(super::client_sig::ClientReplay::Replayed) => return Err(CallerError::ClientReplayed),
                Err(super::client_sig::ClientReplay::TooManyInstances) => {
                    return Err(CallerError::ClientSignature("client_instances_exhausted"));
                }
            }
        } else if (req.kind().as_ref() == crate::signal::signal_kind::MCP_INVOKE || req.kind().as_ref() == "skill.invoke")
            && ctx.client_certs.mark(&c.principal).is_some()
        {
            // Identity-and-lifecycle §9 O3: an unsigned call for a certificate holder is refused where it would run
            // too (counted here since #742's review, item 4), so a gateway that strips `cs`, or one that predates the
            // door's refusal, cannot get it run. Answered: it is not a replay.
            ctx.unsigned_actions.note_at_provider(req.kind());
            return Err(CallerError::ClientSignature(super::client_sig::CLIENT_SIGNATURE_REQUIRED));
        }
        // Identity-and-lifecycle I5: an exchanged token's id, once at this provider while unexpired.
        #[cfg(feature = "compliance")]
        if let Some(t) = &c.exchanged {
            ctx.exchanged_token_replay
                .admit(&c.via, &c.principal, t, now, ctx.config.max_clock_drift_ms)
                .map_err(|r| CallerError::ExchangedToken(r.code()))?;
        }
        if matches!(c.attestation, CallerAttestation::Signed { .. }) && from_no_named_gateway(ctx, &c.via, &c.principal) {
            ctx.unnamed_gateways.note(&c.via, &c.principal, Unvouched::Taken);
        }
        // X4: counted here, once per request, after the envelope verified — a forged one moves nothing.
        if c.misplaced_causal {
            ctx.note_misplaced_causal("caller_envelope");
        }
    }
    Ok(verified)
}

/// Every gateway's recent envelope ids, as one provider has received them (post-360 row E). Kept only
/// for **signed** envelopes, and under `[tls]` for a node's own act on its own connection: without a `tls` identity an envelope can be forged outright, and a window
/// keyed on forgeable gateways would be memory anyone could fill. Each window holds at most
/// [`REPLAY_WINDOW_PER_GATEWAY`] ids, and a window left empty past the freshness bound — a gateway that
/// went quiet, left or was removed — is dropped by a sweep every [`REPLAY_SWEEP_EVERY`] admissions.
#[derive(Default)]
pub(crate) struct ReplayWindows {
    by_gateway: papaya::HashMap<NodeId, std::sync::Arc<parking_lot::Mutex<ReplayWindow>>>,
    /// Envelopes dropped as replays — repeated, or made for another node.
    /// `GET /stats` `caller_envelopes_replayed`.
    pub(crate) replayed: std::sync::atomic::AtomicU64,
    /// Admissions since the last sweep.
    since_sweep: std::sync::atomic::AtomicU64,
}

/// How many admissions pass between sweeps of empty windows.
pub(crate) const REPLAY_SWEEP_EVERY: u64 = 4_096;

/// One gateway's envelopes inside the freshness window, ordered by `(issued_at_ms, id)`, and the
/// floor below which an envelope is refused because an eviction forgot what was there.
#[derive(Default)]
struct ReplayWindow {
    /// With the frame that brought it, for a sender's unsigned own act; 0 for an envelope.
    seen: std::collections::BTreeMap<(u64, u64), u64>,
    floor: Option<(u64, u64)>,
}

impl ReplayWindow {
    /// Forget what `verify` would refuse as stale anyway; a floor below the horizon refuses nothing
    /// `verify` would not, so it goes too.
    fn prune(&mut self, horizon: u64) {
        while self.seen.first_key_value().is_some_and(|(&(t, _), _)| t < horizon) {
            self.seen.pop_first();
        }
        if self.floor.is_some_and(|(t, _)| t < horizon) {
            self.floor = None;
        }
    }
}

impl ReplayWindows {
    /// Admit `caller`'s envelope once. Unsigned envelopes pass untouched (see the type's doc).
    #[cfg(test)]
    pub(crate) fn admit(&self, caller: &GatewayCaller, now_ms: u64, drift_ms: u64) -> Result<(), CallerError> {
        self.admit_uncounted(caller, now_ms, drift_ms).inspect_err(|_| self.count_replay())
    }

    /// Admit `caller`'s envelope once, as `admit` does (test builds), without counting a refused replay
    /// in `replayed`: the receive boundary
    /// counts it itself, in `replayed` or — for a control kind's late twin (B1, M2) — in
    /// `control_late_duplicates`.
    pub(crate) fn admit_uncounted(&self, caller: &GatewayCaller, now_ms: u64, drift_ms: u64) -> Result<(), CallerError> {
        if !matches!(caller.attestation, CallerAttestation::Signed { .. }) {
            return Ok(());
        }
        self.once(&caller.via, caller.issued_at_ms, caller.envelope_id, 0, now_ms, drift_ms)
    }

    /// Admit the call that `via` made at `issued_at_ms` under `id`, once, whether it comes signed or as an [`OwnCall`] on `via`'s own connection. `via` is proven before.
    /// `frame`: for an own act the nonce of the frame it came in, which is not 0. **Each receiver of the kind reads that one frame**, and all have the call, as two serving
    /// streams do; what is refused is another copy.
    fn once(&self, via: &NodeId, issued_at_ms: u64, id: u64, frame: u64, now_ms: u64, drift_ms: u64) -> Result<(), CallerError> {
        use std::sync::atomic::Ordering;
        let key = (issued_at_ms, id);
        let horizon = now_ms.saturating_sub(CALLER_CONTEXT_MAX_AGE_MS.saturating_add(drift_ms));
        let outcome = loop {
            let window = std::sync::Arc::clone(self.by_gateway.pin().get_or_insert_with(via.clone(), Default::default));
            let mut w = window.lock();
            // A sweep may have removed this window between the lookup and the lock; an entry added to
            // a removed window would be forgotten, so look again.
            if !self.by_gateway.pin().get(via).is_some_and(|cur| std::sync::Arc::ptr_eq(cur, &window)) {
                continue;
            }
            w.prune(horizon);
            if w.floor.is_some_and(|f| key <= f) {
                break Err(CallerError::Replayed { issued_at_ms, id });
            }
            if let Some(&by) = w.seen.get(&key) {
                break if by != 0 && by == frame { Ok(()) } else { Err(CallerError::Replayed { issued_at_ms, id }) };
            }
            w.seen.insert(key, frame);
            if w.seen.len() > REPLAY_WINDOW_PER_GATEWAY
                && let Some((oldest, _)) = w.seen.pop_first()
            {
                w.floor = Some(w.floor.map_or(oldest, |f| f.max(oldest)));
            }
            break Ok(());
        };
        if self.since_sweep.fetch_add(1, Ordering::Relaxed) + 1 >= REPLAY_SWEEP_EVERY {
            self.since_sweep.store(0, Ordering::Relaxed);
            self.sweep(horizon);
        }
        outcome
    }

    /// Count a replay refused before the window (made for another node).
    pub(crate) fn count_replay(&self) {
        self.replayed.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }

    /// Drop every window left empty at `horizon`, one window lock at a time.
    fn sweep(&self, horizon: u64) {
        let windows: Vec<(NodeId, std::sync::Arc<parking_lot::Mutex<ReplayWindow>>)> =
            self.by_gateway.pin().iter().map(|(k, v)| (k.clone(), std::sync::Arc::clone(v))).collect();
        for (via, window) in windows {
            let mut w = window.lock();
            w.prune(horizon);
            if w.seen.is_empty() && w.floor.is_none() {
                // Under the window's lock, and only if the map still holds this window: an admission
                // that fetched it waits on the lock and then finds it gone, and looks again.
                self.by_gateway.pin().remove_if(&via, |_, cur| std::sync::Arc::ptr_eq(cur, &window)).ok();
            }
        }
    }

    /// How many gateways have a window (tests).
    #[cfg(test)]
    pub(crate) fn gateways(&self) -> usize {
        self.by_gateway.len()
    }
}

/// Resolve the principal `req` should be authorised as. `Err` means refuse.
pub(crate) fn request_principal(ctx: &TaskCtx, req: &RpcRequest) -> Result<RequestPrincipal, CallerError> {
    request_principal_and_mandate(ctx, req).map(|(p, _)| p)
}

/// [`request_principal`] plus the mandate the request **carried** (not verified), whichever
/// principal it resolves to. A member's own mandated direct call (`rpc_call_with_mandate`) frames a
/// self envelope with the mandate; mapping that to [`RequestPrincipal::Node`] is right for
/// authorisation but used to drop the mandate on the floor, so a tool that commits at a
/// destination could not compose its effect on that path (`composed-effect.md` §9).
pub(crate) fn request_principal_and_mandate(
    ctx: &TaskCtx,
    req: &RpcRequest,
) -> Result<(RequestPrincipal, Option<serde_json::Value>), CallerError> {
    let verified = verify(ctx, req)?;
    let carried = verified.as_ref().and_then(|c| c.mandate.clone());
    Ok((principal_of(req, verified), carried))
}

/// [`request_principal_and_mandate`] at a **receive boundary**: through [`verify_received`], so the
/// replay window sees the request once. For a loop that reads raw signals itself (the MCP tool loop).
pub(crate) fn received_principal_and_mandate(
    ctx: &TaskCtx,
    req: &RpcRequest,
) -> Result<(RequestPrincipal, Option<serde_json::Value>), CallerError> {
    let verified = verify_received(ctx, req)?;
    let carried = verified.as_ref().and_then(|c| c.mandate.clone());
    Ok((principal_of(req, verified), carried))
}

fn principal_of(req: &RpcRequest, verified: Option<GatewayCaller>) -> RequestPrincipal {
    match verified {
        // A verified self envelope (`node:{via}`, via == sender) is the sending node's own action.
        //
        // NOTE (Phase-C audit): requiring `CallerAttestation::Signed` here was tried and reverted —
        // on a mesh with no `tls` identity a node's own self envelope is legitimately unsigned, and
        // refusing it broke `a_promising_node_is_never_the_bare_sender`. The impersonation route the
        // audit found is closed where it actually opens: a client can no longer *supply* a frame,
        // because the raw-emission routes refuse a payload carrying one
        // (`carries_caller_frame`). This mapping is only reachable from a peer node's own frame.
        Some(c) if c.principal == node_principal(&c.via) => RequestPrincipal::Node(c.via),
        Some(c) => RequestPrincipal::Client(c),
        None => RequestPrincipal::Node(req.sender().clone()),
    }
}

/// The provider-side allowlist decision for a gateway client: an empty allowlist admits
/// everyone; otherwise the client's **principal** must be listed. Listing the gateway *node*
/// does not admit its clients — that is the confused deputy this module closes.
#[cfg(any(feature = "compliance", test))]
pub(crate) fn client_admitted(allow: &[Arc<str>], caller: &GatewayCaller) -> bool {
    allow.is_empty() || allow.iter().any(|entry| entry.as_ref() == caller.principal)
}

// ── GossipAgent surface ──────────────────────────────────────────────────────

impl crate::GossipAgent {
    /// The verified gateway caller context behind `req`, if a gateway dispatched it.
    ///
    /// `Ok(None)` — no context: the sender node acts for itself. `Err` — a context was present
    /// and failed verification: **refuse the call**; never run it as the node.
    ///
    /// Stateless: it can be called any number of times on a request, and it does **not** check the
    /// replay window. A request from [`rpc_rx`](crate::ServiceHandle::rpc_rx) has already been
    /// through the window; a loop that builds requests from raw signals itself
    /// (`mesh().signal_rx(kind)` + [`RpcRequest::from`]) calls [`receive_gateway_caller`](Self::receive_gateway_caller) instead.
    pub fn gateway_caller(&self, req: &RpcRequest) -> Result<Option<GatewayCaller>, CallerError> {
        verify(&self.task_ctx, req)
    }

    /// [`gateway_caller`](Self::gateway_caller) **at a receive boundary** (post-360 row E): verifies
    /// `req` and admits its envelope against this node's replay window, so a captured envelope is
    /// served once. Call it **exactly once per received signal** — a second call on the same request
    /// is refused as a replay — and drop the request without answering when the error
    /// [`unanswered`](CallerError::unanswered) says so. [`rpc_rx`](crate::ServiceHandle::rpc_rx) does
    /// this for you.
    pub fn receive_gateway_caller(&self, req: &RpcRequest) -> Result<Option<GatewayCaller>, CallerError> {
        verify_received(&self.task_ctx, req)
    }

    /// The principal `req` should be authorised as — the gateway client when a verified
    /// context is present, otherwise the sending node. `Err` means refuse.
    pub fn request_principal(&self, req: &RpcRequest) -> Result<RequestPrincipal, CallerError> {
        request_principal(&self.task_ctx, req)
    }

    /// The mandate presented with `req`, **as carried and not yet verified** (Boundary H closure
    /// plan C2): from a gateway client's `params._meta.mandate`, or from a member's
    /// [`rpc_call_with_mandate`](crate::ServiceHandle::rpc_call_with_mandate). `Ok(None)`: none was
    /// presented. `Err`: the caller context itself failed verification, so refuse.
    ///
    /// Verify it before relying on it: the grant's holder must be the request's principal, and the
    /// grant and its possession proof must verify (P2), and the appointment must be current (A1).
    pub fn presented_mandate(&self, req: &RpcRequest) -> Result<Option<serde_json::Value>, CallerError> {
        Ok(verify(&self.task_ctx, req)?.and_then(|c| c.mandate))
    }
}

#[cfg(feature = "compliance")]
impl crate::GossipAgent {
    /// Provider-side authorization for a request, **caller-context aware** — the replacement
    /// for [`caller_authorized`](Self::caller_authorized) in any serve loop the gateway can
    /// reach. Empty `allow` admits everyone. A direct node call is admitted if the node is
    /// listed or holds a listed role; a gateway client is admitted only if its *principal* is
    /// listed (the gateway node being listed does not admit its clients). `Err` — the context
    /// failed verification — must be treated as a denial.
    pub fn request_authorized(&self, req: &RpcRequest, allow: &[Arc<str>]) -> Result<bool, CallerError> {
        Ok(match self.request_principal(req)? {
            RequestPrincipal::Node(n) => self.caller_authorized(&n, allow),
            RequestPrincipal::Client(c) => client_admitted(allow, &c),
        })
    }
}

/// `framed` with `fields` removed from its envelope (tests).
#[cfg(test)]
pub(crate) fn without_envelope_fields(framed: &Bytes, fields: &[&str]) -> Bytes {
    edit_envelope(framed, |v| {
        for f in fields {
            v.as_object_mut().expect("an object").remove(*f);
        }
    })
}

/// `framed` with its envelope signed anew by `tls`'s key, in `fleet` (tests).
#[cfg(all(test, feature = "tls"))]
pub(crate) fn resigned_in(framed: &Bytes, kind: &str, tls: &crate::tls::NodeTls, fleet: sig::FleetId) -> Bytes {
    let Frame::Framed { app, .. } = split_frame(framed) else { panic!("framed") };
    edit_envelope(framed, |v| {
        let env: Envelope = serde_json::from_value(v.clone()).expect("an envelope");
        let key = sig::SecretKey::ed25519(&tls.signing_key());
        v["sig"] = sig::sign(&sig::domain::CALL_ENVELOPE, fleet, &key, &envelope_payload(&env, kind, &app)).expect("signs").to_base64().into();
    })
}

/// `framed` with its envelope's JSON edited, its application bytes kept (tests).
#[cfg(test)]
pub(crate) fn edit_envelope(framed: &Bytes, edit: impl FnOnce(&mut serde_json::Value)) -> Bytes {
    let Frame::Framed { envelope, app } = split_frame(framed) else { panic!("framed") };
    let mut v: serde_json::Value = serde_json::from_slice(&envelope).expect("an envelope");
    edit(&mut v);
    let env = serde_json::to_vec(&v).expect("serialises");
    put_frame(&env, app).expect("fits")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{GossipAgent, GossipConfig, NodeId};
    use bytes::Bytes;

    /// **A client-supplied caller-context frame is detected where one would be read.**
    ///
    /// A raw emission carries the client's bytes verbatim with the gateway as sender, so a frame the
    /// client prepended verifies as the gateway's own envelope. The pre-existing guard only caught
    /// *bare* bytes. Phase-C audit finding.
    /// **A build without `compliance` refuses an exchanged token** (identity-and-lifecycle I5): it cannot verify one, so
    /// a call carrying `ot` is refused `not_in_build` at call time, naming `compliance`, rather than run unverified.
    /// Seen failing first with the refusal removed (the call admitted).
    #[cfg(not(feature = "compliance"))]
    #[tokio::test]
    async fn a_build_without_compliance_refuses_an_exchanged_token() {
        let a = agent(false);
        a.start().await.unwrap();
        let framed = frame_envelope_at(&a.task_ctx, a.node_id(), "k", "oidc:idp/alice", &[], Bytes::from_static(b"{}"), None, None, None, Some("eyJ.a.b"), a.task_ctx.hlc.decision_now_ms()).unwrap();
        let got = verify(&a.task_ctx, &request_from(a.node_id(), "mcp.invoke", framed));
        let plain = frame_envelope_at(&a.task_ctx, a.node_id(), "k", "oidc:idp/alice", &[], Bytes::from_static(b"{}"), None, None, None, None, a.task_ctx.hlc.decision_now_ms()).unwrap();
        let without = verify(&a.task_ctx, &request_from(a.node_id(), "mcp.invoke", plain));
        a.shutdown().await;
        let err = got.expect_err("refused");
        assert_eq!(err.code(), "not_in_build");
        assert!(err.to_string().contains("compliance"), "{err}");
        assert!(without.is_ok(), "a call without an ot is unchanged");
    }

    #[test]
    fn a_client_supplied_caller_frame_is_detected() {
        // 8-byte nonce, then the frame magic — exactly where `split_frame` looks.
        let mut forged = vec![0u8; 8];
        forged.extend_from_slice(&FRAME_MAGIC_PREFIX);
        forged.extend_from_slice(b"{\"v\":1}");
        assert!(carries_caller_frame(&forged), "a prepended envelope must be refused, not emitted");

        // Ordinary payloads are untouched: bare bytes, and bytes that merely contain the magic
        // somewhere that is not the frame position.
        assert!(!carries_caller_frame(&[0u8; 8]));
        assert!(!carries_caller_frame(b"a short body"));
        let mut elsewhere = vec![0u8; 20];
        elsewhere.extend_from_slice(&FRAME_MAGIC_PREFIX);
        assert!(!carries_caller_frame(&elsewhere), "the magic only counts at the frame position");
    }

    fn agent(tls: bool) -> Arc<GossipAgent> {
        let port = crate::test_util::alloc_port();
        let mut cfg = GossipConfig::default();
        cfg.bind_port = port;
        #[cfg(feature = "tls")]
        if tls {
            let dir = std::env::temp_dir().join(format!("gwcaller-{port}"));
            let _ = std::fs::remove_dir_all(&dir);
            cfg.tls = Some({
                let mut tls = crate::TlsConfig::default();
                tls.auto_cert_dir = dir;
                tls
            });
        }
        #[cfg(not(feature = "tls"))]
        let _ = tls;
        Arc::new(GossipAgent::new(NodeId::new("127.0.0.1", port).unwrap(), cfg))
    }

    fn request_from(sender: &NodeId, kind: &str, framed: Bytes) -> RpcRequest {
        let mut buf = BytesMut::with_capacity(8 + framed.len());
        buf.put_u64_le(42);
        buf.put(framed);
        RpcRequest::from(crate::signal::Signal {
            kind: Arc::from(kind),
            scope: crate::signal::SignalScope::Individual(sender.clone()),
            payload: buf.freeze(),
            sender: sender.clone(),
            nonce: 7, process: 0, named: 0, straight: true
        })
    }

    fn raw_frame(env: &[u8], app: &[u8]) -> Bytes {
        let mut f = FRAME_MAGIC.to_vec();
        f.extend_from_slice(&(env.len() as u16).to_be_bytes());
        f.extend_from_slice(env);
        f.extend_from_slice(app);
        Bytes::from(f)
    }

    #[test]
    fn granted_scopes_never_exceed_the_credential() {
        assert_eq!(granted_scopes(&["*".into()], Some("mcp:invoke")), vec!["mcp:invoke".to_string()]);
        assert_eq!(
            granted_scopes(&["kv:read".into(), "mcp:invoke".into()], Some("mcp:invoke")),
            vec!["mcp:invoke".to_string()]
        );
        assert!(granted_scopes(&["kv:read".into()], Some("mcp:invoke")).is_empty());
        assert!(granted_scopes(&["*".into()], None).is_empty());
    }

    /// Review finding 4: three outcomes, never two. A recognised frame that is malformed is
    /// `Malformed`, not "unframed and therefore the node".
    #[test]
    fn split_frame_distinguishes_unframed_framed_and_malformed() {
        let plain = Bytes::from_static(b"{\"jsonrpc\":\"2.0\"}");
        assert_eq!(split_frame(&plain), Frame::Unframed(plain.clone()));
        assert_eq!(split_frame(&Bytes::new()), Frame::Unframed(Bytes::new()));
        // A well-formed frame.
        let good = raw_frame(b"{}", b"app");
        assert!(matches!(split_frame(&good), Frame::Framed { app, .. } if app == Bytes::from_static(b"app")));
        // Truncated header: magic present, no length.
        let mut t = FRAME_MAGIC.to_vec(); t.push(0x00);
        assert!(matches!(split_frame(&Bytes::from(t)), Frame::Malformed(_)));
        // Declared length beyond the bound.
        let mut big = FRAME_MAGIC.to_vec(); big.extend_from_slice(&[0xff, 0xff]); big.extend_from_slice(b"x");
        assert!(matches!(split_frame(&Bytes::from(big)), Frame::Malformed(_)));
        // Declared length beyond the payload (envelope truncated).
        let mut short = FRAME_MAGIC.to_vec(); short.extend_from_slice(&50u16.to_be_bytes()); short.extend_from_slice(b"{}");
        assert!(matches!(split_frame(&Bytes::from(short)), Frame::Malformed(_)));
        // Unsupported version.
        let mut v2 = FRAME_MAGIC_PREFIX.to_vec(); v2.push(2); v2.extend_from_slice(&2u16.to_be_bytes()); v2.extend_from_slice(b"{}x");
        assert!(matches!(split_frame(&Bytes::from(v2)), Frame::Malformed(_)));
    }

    /// **Closure plan C2.** A presented mandate travels in the envelope and comes out of `verify`
    /// exactly as sent; an envelope without one carries no `m` key at all, so it is byte-for-byte
    /// what it was before C2 and an older provider sees nothing new.
    #[tokio::test]
    async fn a_mandate_travels_in_the_envelope_and_one_without_is_unchanged() {
        let a = agent(false);
        let mandate = serde_json::json!({"grant": {"mandate": {"holder": "token:gw/a"}, "signature": [1, 2, 3]},
                                         "possession": "cHJvb2Y="});
        let framed = frame_with_context_and_mandate(&a.task_ctx, a.node_id(), "skill.invoke", "token:gw/a", &[], Bytes::from_static(b"app"), Some(&mandate), Some("skill:depot/dispatch@x")).unwrap();
        let req = request_from(a.node_id(), "skill.invoke", framed);
        let c = verify(&a.task_ctx, &req).unwrap().unwrap();
        assert_eq!(c.mandate, Some(mandate), "carried exactly as presented");
        assert_eq!(c.resource.as_deref(), Some("skill:depot/dispatch@x"), "the named resource travels too (C3)");
        assert_eq!(req.payload(), Bytes::from_static(b"app"), "the application payload is untouched");

        let plain = frame_with_context(&a.task_ctx, a.node_id(), "skill.invoke", "token:gw/a", &[], Bytes::from_static(b"app")).unwrap();
        let Frame::Framed { envelope, .. } = split_frame(&plain) else { panic!("framed") };
        let env: serde_json::Value = serde_json::from_slice(&envelope).unwrap();
        assert!(env.get("m").is_none(), "no mandate, no key: the pre-C2 envelope, unchanged");
        let req = request_from(a.node_id(), "skill.invoke", plain);
        assert_eq!(verify(&a.task_ctx, &req).unwrap().unwrap().mandate, None);
    }

    /// A mandate that would push the envelope over `MAX_ENVELOPE_BYTES` is refused at the producer,
    /// never truncated (the same rule as an oversized principal).
    #[tokio::test]
    async fn an_oversized_mandate_is_refused_not_truncated() {
        let a = agent(false);
        let huge = serde_json::json!({"grant": "x".repeat(MAX_ENVELOPE_BYTES), "possession": ""});
        assert!(frame_with_context_and_mandate(&a.task_ctx, a.node_id(), "k", "token:gw/a", &[], Bytes::new(), Some(&huge), None).is_none());
    }

    /// **A member acting under its own mandate** calls a provider directly: the provider sees the
    /// member itself as the principal (`RequestPrincipal::Node`) and the mandate it presented.
    #[tokio::test]
    async fn a_member_call_carries_its_mandate_as_the_node() {
        let (pa, pb) = (crate::test_util::alloc_port(), crate::test_util::alloc_port());
        let (ida, idb) = (NodeId::new("127.0.0.1", pa).unwrap(), NodeId::new("127.0.0.1", pb).unwrap());
        let mut ca = GossipConfig::default();
        ca.bind_port = pa;
        ca.bootstrap_peers = vec![idb.clone()];
        let mut cb = GossipConfig::default();
        cb.bind_port = pb;
        cb.bootstrap_peers = vec![ida.clone()];
        let (a, b) = (Arc::new(GossipAgent::new(ida, ca)), Arc::new(GossipAgent::new(idb, cb)));
        a.start().await.unwrap();
        b.start().await.unwrap();
        let mandate = serde_json::json!({"grant": {"mandate": {"holder": format!("node:{}", a.node_id())}}, "possession": "cA=="});
        type Seen = Option<(RequestPrincipal, Option<serde_json::Value>)>;
        let seen: Arc<std::sync::Mutex<Seen>> = Arc::default();
        {
            let (b2, seen) = (Arc::clone(&b), Arc::clone(&seen));
            let mut rx = b.service().rpc_rx("depot.dispatch");
            tokio::spawn(async move {
                while let Some(req) = rx.recv().await {
                    *seen.lock().unwrap() = Some((b2.request_principal(&req).unwrap(), b2.presented_mandate(&req).unwrap()));
                    b2.service().rpc_respond(&req, b"ok".to_vec());
                }
            });
        }
        let mut reply = None;
        for _ in 0..50 {
            if let Ok(r) = a.service().rpc_call_with_mandate(b.node_id().clone(), "depot.dispatch", b"go".to_vec(), &mandate, &format!("depot:dispatch@{}", b.node_id()), std::time::Duration::from_millis(500)).await {
                reply = Some(r);
                break;
            }
        }
        assert_eq!(reply.as_deref(), Some(&b"ok"[..]), "the call completes");
        let (principal, carried) = seen.lock().unwrap().clone().expect("the provider was reached");
        assert!(matches!(principal, RequestPrincipal::Node(ref n) if n == a.node_id()), "the member is the principal: {principal:?}");
        assert_eq!(carried, Some(mandate));
        a.shutdown().await;
        b.shutdown().await;
    }

    /// Review finding 4 (the parser downgrade): every malformed shape is refused by `verify`
    /// and yields an **empty** application payload — never admitted as the node's own call.
    #[tokio::test]
    async fn malformed_frames_are_refused_never_treated_as_the_node() {
        let a = agent(false);
        let node_allow: Vec<Arc<str>> = vec![Arc::from(a.node_id().to_string().as_str())];
        let cases: Vec<(&str, Bytes)> = vec![
            ("truncated header", { let mut t = FRAME_MAGIC.to_vec(); t.push(0); Bytes::from(t) }),
            ("oversized length", { let mut b = FRAME_MAGIC.to_vec(); b.extend_from_slice(&[0xff, 0xff]); b.extend_from_slice(b"x"); Bytes::from(b) }),
            ("truncated envelope", { let mut b = FRAME_MAGIC.to_vec(); b.extend_from_slice(&50u16.to_be_bytes()); b.extend_from_slice(b"{}"); Bytes::from(b) }),
            ("unsupported version", { let mut b = FRAME_MAGIC_PREFIX.to_vec(); b.push(9); b.extend_from_slice(&2u16.to_be_bytes()); b.extend_from_slice(b"{}"); Bytes::from(b) }),
            ("malformed json", raw_frame(b"not json", b"payload")),
        ];
        for (name, framed) in cases {
            let req = request_from(a.node_id(), "k", framed);
            assert!(matches!(verify(&a.task_ctx, &req), Err(CallerError::Malformed(_))), "{name}: must be Malformed");
            if name != "malformed json" {
                // A frame that fails structurally has no defined application payload; a
                // well-formed frame whose envelope is bad JSON does (and is still refused).
                assert!(req.payload().is_empty(), "{name}: no application payload is defined");
            }
            assert!(request_principal(&a.task_ctx, &req).is_err(), "{name}: never a principal");
            #[cfg(feature = "compliance")]
            assert!(a.request_authorized(&req, &node_allow).is_err(), "{name}: never admitted as the node");
            #[cfg(not(feature = "compliance"))]
            let _ = &node_allow;
        }
    }

    /// Review finding 4 (the producer side): an envelope over the bound is refused before
    /// dispatch, never truncated into something a receiver would misread.
    #[tokio::test]
    async fn producer_refuses_an_oversized_envelope() {
        let a = agent(false);
        let long = format!("oidc:{}", "a".repeat(9_000));
        assert!(frame_with_context(&a.task_ctx, a.node_id(), "k", &long, &[], Bytes::from_static(b"x")).is_none(),
            "a 9 KB principal does not fit the 8 KiB envelope bound");
        assert!(frame_with_context(&a.task_ctx, a.node_id(), "k", "oidc:idp/alice", &["mesh:write".into()], Bytes::from_static(b"x")).is_some());
    }

    #[tokio::test]
    async fn context_round_trips_and_payload_is_stripped() {
        let a = agent(false);
        let app = Bytes::from_static(b"hello");
        let framed = frame_with_context(&a.task_ctx, a.node_id(), "k", "token:gw/#0", &["mcp:invoke".into()], app.clone()).unwrap();
        let req = request_from(a.node_id(), "k", framed);
        assert_eq!(req.payload(), app, "the provider sees exactly the application bytes");
        assert!(req.has_caller_context());
        let c = verify(&a.task_ctx, &req).unwrap().expect("a context");
        assert_eq!(c.principal, "token:gw/#0");
        assert_eq!(c.scopes, vec!["mcp:invoke".to_string()]);
        assert_eq!(&c.via, a.node_id());
        assert_eq!(c.attestation, CallerAttestation::UnauthenticatedMesh, "no tls identity ⇒ unsigned");
        match request_principal(&a.task_ctx, &req).unwrap() {
            RequestPrincipal::Client(c2) => assert_eq!(c2, c),
            other => panic!("expected a client principal, got {other:?}"),
        }
        // No envelope from a node that promises none ⇒ the node itself.
        let bare = request_from(a.node_id(), "k", app.clone());
        assert!(!bare.has_caller_context());
        assert_eq!(request_principal(&a.task_ctx, &bare).unwrap(), RequestPrincipal::Node(a.node_id().clone()));
    }

    /// Review finding 1: a node that promises envelopes (a gateway) is judged
    /// only by them — its own RPCs carry a self envelope that maps back to `Node`; a bare
    /// RPC-shaped frame from it (what a raw `/gateway/signal/emit` produces) is `Missing`, never
    /// the node's own action.
    #[tokio::test]
    async fn a_promising_node_is_never_the_bare_sender() {
        let port = crate::test_util::alloc_port();
        let mut cfg = GossipConfig::default();
        cfg.bind_port = port;
        cfg.http_port = Some(crate::test_util::alloc_port()); // a gateway node
        let g = Arc::new(GossipAgent::new(NodeId::new("127.0.0.1", port).unwrap(), cfg));
        assert!(promises_envelopes(&g.task_ctx.config));
        assert_eq!(marker_value(&g.task_ctx.config), MARKER_PROMISES_ENVELOPES);

        // Its own action: the self envelope ⇒ Node.
        let own = frame_self(&g.task_ctx, g.node_id(), "k", Bytes::from_static(b"payload"));
        let req = request_from(g.node_id(), "k", own);
        assert_eq!(req.payload(), Bytes::from_static(b"payload"));
        assert_eq!(request_principal(&g.task_ctx, &req).unwrap(), RequestPrincipal::Node(g.node_id().clone()));

        // A bare frame from it (a raw emission): refused as Missing.
        let mut raw = Vec::new(); raw.extend_from_slice(b"x");
        let req = request_from(g.node_id(), "k", Bytes::from(raw));
        assert_eq!(verify(&g.task_ctx, &req), Err(CallerError::Missing));
        assert!(request_principal(&g.task_ctx, &req).is_err());

        // A non-gateway node promises nothing: bare is its own action.
        let n = agent(false);
        assert!(!promises_envelopes(&n.task_ctx.config));
        assert_eq!(marker_value(&n.task_ctx.config), MARKER_VERIFIES);
    }

    #[tokio::test]
    async fn via_must_be_the_frame_sender() {
        let a = agent(false);
        let framed = frame_with_context(&a.task_ctx, a.node_id(), "k", PRINCIPAL_ANONYMOUS, &[], Bytes::from_static(b"x")).unwrap();
        let other = NodeId::new("127.0.0.1", 1).unwrap();
        let req = request_from(&other, "k", framed);
        assert!(matches!(verify(&a.task_ctx, &req), Err(CallerError::ViaMismatch { .. })));
    }

    /// Review finding 2: gateway-local names are qualified by the issuing gateway, so two
    /// gateways' first tokens are distinct identities, and only an explicit shared issuer makes
    /// them one. OIDC subjects are qualified by the IdP issuer.
    #[test]
    fn principals_are_qualified_by_their_issuer() {
        let g1 = NodeId::new("127.0.0.1", 9001).unwrap();
        let g2 = NodeId::new("127.0.0.1", 9002).unwrap();
        let mk = |via: &NodeId, p: String| GatewayCaller { call_mandate: None,
            client_signed: None,
            exchanged: None,
            misplaced_causal: false,
            principal: p, via: via.clone(), scopes: vec![], issued_at_ms: 0,
            attestation: CallerAttestation::UnauthenticatedMesh, mandate: None, resource: None, envelope_id: 1,
        };
        let a = mk(&g1, positional_token_principal(&g1.to_string(), 0));
        let b = mk(&g2, positional_token_principal(&g2.to_string(), 0));
        assert_ne!(a.principal, b.principal, "the same list position on two gateways is two identities");
        let allow_a: Vec<Arc<str>> = vec![Arc::from(a.principal.as_str())];
        assert!(client_admitted(&allow_a, &a));
        assert!(!client_admitted(&allow_a, &b), "gateway 2's first token is not gateway 1's");
        // A deliberately shared issuer is one namespace — explicit configuration, not inference.
        let s1 = mk(&g1, named_token_principal("fleet-gw", "ci-bot"));
        let s2 = mk(&g2, named_token_principal("fleet-gw", "ci-bot"));
        assert_eq!(s1.principal, s2.principal);
        // Named tokens survive reordering; positional ones do not — by construction of the name.
        assert_eq!(named_token_principal("gw", "ci-bot"), "token:gw/ci-bot");
        assert_eq!(legacy_token_principal("gw"), "token:gw/legacy");
        assert_ne!(oidc_principal("https://idp-a", "alice"), oidc_principal("https://idp-b", "alice"));
        // Listing the gateway node admits nothing (unchanged).
        assert!(!client_admitted(&[Arc::from(g1.to_string().as_str())], &a));
        assert!(client_admitted(&[], &a), "empty allowlist is open");
    }

    #[cfg(feature = "tls")]
    #[tokio::test]
    async fn tls_signed_context_verifies_and_forgeries_fail() {
        let a = agent(true);
        a.start().await.unwrap();
        let app = Bytes::from_static(b"payload");
        let framed = frame_with_context(&a.task_ctx, a.node_id(), "k", "oidc:idp/alice", &["mesh:write".into()], app.clone()).unwrap();
        let req = request_from(a.node_id(), "k", framed.clone());
        let c = verify(&a.task_ctx, &req).unwrap().expect("context");
        let own = a.task_ctx.tls.get().unwrap().verifying_key_bytes();
        assert_eq!(c.attestation, CallerAttestation::Signed { signer: own });

        // Tampered payload: the digest no longer matches.
        let Frame::Framed { envelope, .. } = split_frame(&framed) else { panic!() };
        let req = request_from(a.node_id(), "k", raw_frame(&envelope, b"PAYLOAD"));
        assert_eq!(verify(&a.task_ctx, &req), Err(CallerError::BadSignature));

        // Unsigned envelope on an authenticated node: refused.
        let unsigned = serde_json::to_vec(&Envelope { cm: None, op: 0,
            v: 1, p: "oidc:idp/mallory".into(), via: a.node_id().to_string(), s: vec![], t: 0, sig: None,
            m: None,
            r: None, n: 1, o: a.node_id().to_string(), cs: None, cn: None, ot: None, nr: None, x: Default::default(),
        }).unwrap();
        let req = request_from(a.node_id(), "k", raw_frame(&unsigned, b""));
        assert_eq!(verify(&a.task_ctx, &req), Err(CallerError::Unsigned));

        // Signed by a key nobody trusts for `via`: refused.
        {
            let rogue = sig::SecretKey::ed25519(&ed25519_dalek::SigningKey::from_bytes(&[5u8; 32]));
            let mut forged = Envelope { cm: None, op: 0,
                v: 1, p: "oidc:idp/mallory".into(), via: a.node_id().to_string(), s: vec![], t: 0, sig: None,
                m: None,
                r: None, n: 1, o: a.node_id().to_string(), cs: None, cn: None, ot: None, nr: None, x: Default::default(),
            };
            let fleet = a.task_ctx.tls.get().unwrap().fleet();
            forged.sig = Some(sig::sign(&sig::domain::CALL_ENVELOPE, fleet, &rogue, &envelope_payload(&forged, "k", b"payload")).unwrap().to_base64());
            let forged = serde_json::to_vec(&forged).unwrap();
            let req = request_from(a.node_id(), "k", raw_frame(&forged, b"payload"));
            assert_eq!(verify(&a.task_ctx, &req), Err(CallerError::UnknownSigner));
        }
        a.shutdown().await;
    }

    /// Each refusal for who calls is counted once by its own name, a forged statement among them, and a call that is taken counts nothing.
    #[cfg(feature = "tls")]
    #[tokio::test]
    async fn every_refusal_for_who_calls_is_counted_by_its_name() {
        let a = agent(true);
        a.start().await.unwrap();
        let (me, other, now) = (a.node_id().clone(), NodeId::new("127.0.0.1", 1).unwrap(), a.task_ctx.hlc.decision_now_ms());
        let app = Bytes::from_static(b"payload");
        let made = |to: &NodeId, who: &str, at: u64| frame_with_context_at(&a.task_ctx, to, "k", who, &[], app.clone(), None, None, at).unwrap();
        let rogue = |env: &mut serde_json::Value| {
            let key = sig::SecretKey::ed25519(&ed25519_dalek::SigningKey::from_bytes(&[5u8; 32]));
            let fleet = a.task_ctx.tls.get().unwrap().fleet();
            env["sig"] = sig::sign(&sig::domain::CALL_ENVELOPE, fleet, &key, b"anything").unwrap().to_base64().into();
        };
        let good = made(&me, "oidc:idp/alice", now);
        mycelium_core::ops::kv_set(&a.task_ctx, Arc::from(marker_key(&other).as_str()), Bytes::from_static(MARKER_PROMISES_ENVELOPES));
        let cases = [
            ("malformed", &me, raw_frame(b"not json", &app)),
            ("via_mismatch", &other, good.clone()),
            ("unsigned", &me, without_envelope_fields(&good, &["sig"])),
            ("unknown_signer", &me, edit_envelope(&good, rogue)),
            ("bad_signature", &me, edit_envelope(&good, |e| e["p"] = "oidc:idp/mallory".into())),
            ("missing", &other, app.clone()),
            ("stale", &me, made(&me, "oidc:idp/alice", now - 2 * 3_600_000 - a.task_ctx.config.max_clock_drift_ms)),
            ("misaddressed", &me, made(&other, "oidc:idp/alice", now)),
            (TOKEN_OF_ANOTHER_GATEWAY, &me, made(&me, "token:127.0.0.1:1/ops", now)),
            (NOT_A_NAMED_GATEWAY, &me, made(&me, "node:127.0.0.1:1", now)),
        ];
        assert!(verify_received(&a.task_ctx, &request_from(&me, "k", good.clone())).is_ok());
        assert_eq!(a.task_ctx.caller_refusals.to_json(), serde_json::json!({}), "a call that is taken");
        let mut want = serde_json::Map::new();
        for (why, sender, framed) in cases.into_iter().chain([("replayed", &me, good)]) {
            let refused = verify_received(&a.task_ctx, &request_from(sender, "k", framed)).expect_err(why);
            assert_eq!(refused.code(), why);
            want.insert(why.into(), 1.into());
            assert_eq!(a.task_ctx.caller_refusals.to_json(), serde_json::Value::from(want.clone()), "after {why}");
        }
        a.shutdown().await;
    }

    /// Post-360 row E: the envelope binds freshness. Its issue time was signed but never read, so a
    /// captured envelope and payload verified for ever. Now `verify` refuses one issued further back
    /// than [`CALLER_CONTEXT_MAX_AGE_MS`] plus the node's drift bound, or further ahead than the drift
    /// bound — signed (the time is the gateway's) and unsigned (the time is carried) alike.
    #[tokio::test]
    async fn a_stale_or_future_envelope_is_refused() {
        for tls in [false, true] {
            #[cfg(not(feature = "tls"))]
            if tls { continue; }
            let a = agent(tls);
            a.start().await.unwrap();
            let now = a.task_ctx.hlc.decision_now_ms();
            let drift = a.task_ctx.config.max_clock_drift_ms;
            let app = Bytes::from_static(b"payload");
            let at = |t: u64| {
                let framed = frame_with_context_at(&a.task_ctx, a.node_id(), "k", "oidc:idp/alice", &["mesh:write".into()], app.clone(), None, None, t).unwrap();
                verify(&a.task_ctx, &request_from(a.node_id(), "k", framed)).map(|c| c.map(|c| c.issued_at_ms)).map_err(|e| e.code())
            };
            assert_eq!(at(now), Ok(Some(now)), "tls={tls}: a fresh envelope verifies");
            assert_eq!(at(now - 60_000), Ok(Some(now - 60_000)), "tls={tls}: a minute in flight is fine");
            assert_eq!(at(now - 2 * 3_600_000 - drift), Err("stale"), "tls={tls}: two hours old");
            assert_eq!(at(now + drift + 60_000), Err("stale"), "tls={tls}: from beyond the drift bound");
            assert_eq!(at(0), Err("stale"), "tls={tls}: issued at the epoch");
            a.shutdown().await;
        }
    }

    /// #613's review, finding 1: `max_clock_drift_ms = 0` means *no drift bound* (`hlc.rs`,
    /// `configuration.md`), and RPC frames do not make the provider observe the sender's clock — so a
    /// provider a few ms behind the gateway refused nearly every envelope as `stale`. With 0 there is no
    /// future bound, and the age bound is `CALLER_CONTEXT_MAX_AGE_MS` alone.
    #[tokio::test]
    async fn a_zero_drift_bound_bounds_only_the_age() {
        let port = crate::test_util::alloc_port();
        let mut cfg = GossipConfig::default();
        cfg.bind_port = port;
        cfg.max_clock_drift_ms = 0;
        let a = Arc::new(GossipAgent::new(NodeId::new("127.0.0.1", port).unwrap(), cfg));
        a.start().await.unwrap();
        let now = a.task_ctx.hlc.decision_now_ms();
        let app = Bytes::from_static(b"payload");
        let at = |t: u64| {
            let framed = frame_with_context_at(&a.task_ctx, a.node_id(), "k", "oidc:idp/alice", &[], app.clone(), None, None, t).unwrap();
            verify(&a.task_ctx, &request_from(a.node_id(), "k", framed)).map(|c| c.is_some()).map_err(|e| e.code())
        };
        assert_eq!(at(now + 50), Ok(true), "a gateway 50 ms ahead of this provider");
        assert_eq!(at(now + CALLER_CONTEXT_MAX_AGE_MS - 1_000), Ok(true), "ahead, inside the age bound");
        assert_eq!(at(now + 3_600_000), Err("stale"), "far ahead: with no drift bound the future is bounded by the age bound");
        assert_eq!(at(now - CALLER_CONTEXT_MAX_AGE_MS + 1_000), Ok(true), "inside the age bound");
        assert_eq!(at(now - CALLER_CONTEXT_MAX_AGE_MS - 1_000), Err("stale"), "the age bound alone");
        a.shutdown().await;
    }

    /// Review finding 3: the built-in LLM provider refuses an unsigned context on a `tls` node
    /// instead of stripping it and executing.
    #[cfg(all(feature = "tls", feature = "llm"))]
    #[tokio::test]
    async fn llm_provider_refuses_an_unverified_context() {
        let a = agent(true);
        a.start().await.unwrap();
        let handle = a.llm().register_prompt_skill("review", "echo", crate::PromptTemplate {
            system: "".into(), user_template: "{{input}}".into(), max_tokens: 32, temperature: 0.0, metadata: Default::default(),
        }, Arc::new(crate::EchoBackend)).await.unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        let env = serde_json::to_vec(&Envelope { cm: None, op: 0,
            v: 1, p: "oidc:idp/admin".into(), via: a.node_id().to_string(), s: vec![], t: 0, sig: None,
            m: None,
            r: None, n: 1, o: a.node_id().to_string(), cs: None, cn: None, ot: None, nr: None, x: Default::default(),
        }).unwrap();
        let bytes = raw_frame(&env, br#"{"prompt":"review/echo","input":"unverified call","context":{}}"#);
        let req = request_from(a.node_id(), "llm.invoke", bytes.clone());
        assert_eq!(verify(&a.task_ctx, &req), Err(CallerError::Unsigned));
        // The real dispatch: `rpc_call_framed` sends the forged bytes as-is (the node's own
        // `rpc_call` would wrap a self envelope around them, which is the point).
        let reply = super::super::rpc::rpc_call_framed(&a.task_ctx, a.node_id().clone(), Arc::from("llm.invoke"), bytes, std::time::Duration::from_secs(3)).await.unwrap();
        let v: serde_json::Value = serde_json::from_slice(&reply).unwrap();
        assert_eq!(v["error"], "caller_context_refused", "{v}");
        assert!(v.get("output").is_none(), "the backend must not run");
        drop(handle);
        a.shutdown().await;
    }

    /// **A caller envelope is served once** (post-360 row E: the nonce cache). The freshness bound
    /// alone let a captured envelope and its payload be served again for five minutes — re-emitted under
    /// a fresh RPC nonce by anyone who saw it. Each envelope now carries an id, signed with the rest,
    /// and a provider's receive boundary admits each `(gateway, issue time, id)` once. The plant: two
    /// calls identical in principal, scopes, payload **and issue time** are both admitted — they differ
    /// in id — so the window keys on the envelope, not on its contents. Seen failing first: the replay
    /// was admitted.
    #[cfg(feature = "tls")]
    #[tokio::test]
    async fn a_replayed_envelope_is_refused_at_the_receive_boundary() {
        let a = agent(true);
        a.start().await.unwrap();
        let app = Bytes::from_static(b"payload");
        let t = a.task_ctx.hlc.decision_now_ms();
        let first = frame_with_context_at(&a.task_ctx, a.node_id(), "k", "oidc:idp/alice", &["mesh:write".into()], app.clone(), None, None, t).unwrap();
        let twin = frame_with_context_at(&a.task_ctx, a.node_id(), "k", "oidc:idp/alice", &["mesh:write".into()], app.clone(), None, None, t).unwrap();
        let receive = |f: &Bytes| verify_received(&a.task_ctx, &request_from(a.node_id(), "k", f.clone())).map(|_| ()).map_err(|e| e.code());
        assert_eq!(receive(&first), Ok(()), "the first receipt is served");
        assert_eq!(receive(&twin), Ok(()), "plant: an identical call at the same instant is another envelope");
        assert_eq!(receive(&first), Err("replayed"), "REPLAY: the same envelope was served twice");
        // `verify` keeps no state: a handler re-reading the request it was handed is not a replay.
        assert!(verify(&a.task_ctx, &request_from(a.node_id(), "k", first.clone())).is_ok());
        assert_eq!(a.task_ctx.caller_replay.replayed.load(std::sync::atomic::Ordering::Relaxed), 1);
        a.shutdown().await;
    }

    /// **Every field of the statement is signed.** Each one changed, and the payload changed, is `bad_signature`; the
    /// id, the target or the signature taken out is no statement at all; one signed under this node's key for another
    /// kind of record, or in another fleet, is `bad_signature`; one for another node is `misaddressed`, the one refusal
    /// here that is not answered. The plant: the statement as framed is served.
    #[cfg(feature = "tls")]
    #[tokio::test]
    async fn every_field_of_the_statement_is_signed_for_one_provider_in_one_fleet() {
        let a = agent(true);
        a.start().await.unwrap();
        let app = Bytes::from_static(b"payload");
        let scopes = ["mesh:write".to_string(), "kv:read".to_string()];
        let framed = frame_with_context(&a.task_ctx, a.node_id(), "k", "oidc:idp/alice", &scopes, app.clone()).unwrap();
        let receive = |f: Bytes| verify_received(&a.task_ctx, &request_from(a.node_id(), "k", f)).map(|_| ()).map_err(|e| e.code());
        let tls = a.task_ctx.tls.get().unwrap();
        let resigned = |domain: &sig::Domain<sig::Fleet>, fleet: sig::FleetId| edit_envelope(&framed, |v| {
            let env: Envelope = serde_json::from_value(v.clone()).unwrap();
            let key = sig::SecretKey::ed25519(&tls.signing_key());
            v["sig"] = sig::sign(domain, fleet, &key, &envelope_payload(&env, "k", &app)).unwrap().to_base64().into();
        });
        let changed = |field: &'static str, to: serde_json::Value| edit_envelope(&framed, |v| v[field] = to);
        let id = |v: &Bytes| { let mut n = 0; edit_envelope(v, |v| n = v["n"].as_u64().unwrap()); n };
        let Frame::Framed { envelope, .. } = split_frame(&framed) else { panic!("framed") };
        let mut wrong = Vec::new();
        for (what, f, says) in [
            ("principal", changed("p", "oidc:idp/mallory".into()), "bad_signature"),
            ("scopes", changed("s", serde_json::json!(["*"])), "bad_signature"),
            ("scopes joined", changed("s", serde_json::json!(["mesh:writekv:read"])), "bad_signature"),
            ("issue time", changed("t", serde_json::json!(a.task_ctx.hlc.decision_now_ms() + 1)), "bad_signature"),
            ("id", changed("n", serde_json::json!(id(&framed) + 1)), "bad_signature"),
            ("target", changed("o", "127.0.0.1:1".into()), "bad_signature"),
            ("payload", raw_frame(&envelope, b"PAYLOAD"), "bad_signature"),
            ("no id", without_envelope_fields(&framed, &["n"]), "malformed"),
            ("no target", without_envelope_fields(&framed, &["o"]), "malformed"),
            ("no signature", without_envelope_fields(&framed, &["sig"]), "unsigned"),
            ("no base64", changed("sig", "not a signature".into()), "malformed"),
            ("another kind of record", resigned(&sig::domain::CALL_CLIENT, tls.fleet()), "bad_signature"),
            ("another fleet", resigned(&sig::domain::CALL_ENVELOPE, sig::FleetId::from_bytes([7; 32]).unwrap()), "bad_signature"),
            ("another node", frame_with_context(&a.task_ctx, &NodeId::new("127.0.0.1", 1).unwrap(), "k", "oidc:idp/alice", &scopes, app.clone()).unwrap(), "misaddressed"),
        ] {
            let got = receive(f);
            if got != Err(says) {
                wrong.push(format!("{what}: {got:?}, not {says}"));
            }
        }
        let replays = a.task_ctx.caller_replay.replayed.load(std::sync::atomic::Ordering::Relaxed);
        let plant = receive(resigned(&sig::domain::CALL_ENVELOPE, tls.fleet()));
        a.shutdown().await;
        assert_eq!(wrong, Vec::<String>::new());
        assert_eq!(plant, Ok(()), "plant: signed anew as it was, it is served");
        assert_eq!(replays, 1, "the one made for another node is counted as a replay");
        assert!(CallerError::Misaddressed { to: String::new() }.unanswered());
    }

    /// **A call is served under the kind and the resource its gateway named, and under no other.** A member that relays the
    /// call can change the frame around the signature: here it puts a call to read under the kind that erases, and
    /// changes, adds and takes out the resource the envelope claims. Each is refused, and the loop that erases never runs.
    /// The plants: as it was sent, the call is served under its own kind, with a resource and without.
    ///
    /// Seen failing first: the call to read was served as one to erase, and every change of the resource verified.
    #[cfg(feature = "tls")]
    #[tokio::test]
    async fn a_call_relayed_under_another_kind_or_resource_is_refused() {
        let a = agent(true);
        a.start().await.unwrap();
        let mut rx = a.service().rpc_rx("depot.erase");
        let erased = Arc::new(std::sync::atomic::AtomicU32::new(0));
        let (ctx, n) = (Arc::clone(&a.task_ctx), Arc::clone(&erased));
        tokio::spawn(async move {
            while let Some(req) = rx.recv().await {
                n.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                super::super::rpc::rpc_respond_ctx(&ctx, &req, Bytes::from_static(b"erased"));
            }
        });
        let named = format!("skill:depot/shelf-1@{}", a.node_id());
        let read = |resource: Option<&str>| frame_with_context_and_mandate(&a.task_ctx, a.node_id(), "depot.read", "oidc:idp/alice", &[], Bytes::from_static(b"shelf 1"), None, resource).unwrap();
        let relayed = super::super::rpc::rpc_call_framed(&a.task_ctx, a.node_id().clone(), Arc::from("depot.erase"), read(None), std::time::Duration::from_secs(5)).await;
        let relayed = super::super::rpc::Said::said(relayed);
        let erased = erased.load(std::sync::atomic::Ordering::SeqCst);
        let receive = |f: Bytes| verify_received(&a.task_ctx, &request_from(a.node_id(), "depot.read", f)).map(|c| c.unwrap().resource).map_err(|e| e.code());
        let other = format!("skill:depot/shelf-2@{}", a.node_id());
        let changed = receive(edit_envelope(&read(Some(&named)), |v| v["r"] = other.clone().into()));
        let taken_out = receive(without_envelope_fields(&read(Some(&named)), &["r"]));
        let added = receive(edit_envelope(&read(None), |v| v["r"] = other.clone().into()));
        let plants = (receive(read(Some(&named))), receive(read(None)));
        a.shutdown().await;
        let relayed: serde_json::Value = relayed.map(|b| serde_json::from_slice(&b).unwrap_or_else(|_| String::from_utf8_lossy(&b).into())).unwrap_or_default();
        assert_eq!((relayed["reason"].as_str(), erased), (Some("bad_signature"), 0), "RELAYED under another kind: {relayed}");
        let refused = Err("bad_signature");
        assert_eq!((changed, taken_out, added), (refused.clone(), refused.clone(), refused), "RELAYED for another resource");
        assert_eq!(plants, (Ok(Some(named)), Ok(None)));
    }

    /// **The refusals a call is sent again for are recognised at every door that gives them, and nothing else is.**
    #[test]
    fn a_refusal_that_has_a_call_sent_again_is_recognised_at_each_door() {
        for (e, other) in [(CallerError::UnknownSigner, CallerError::BadSignature), (CallerError::NotShown, CallerError::UnknownSigner)] {
            let is = |kind: &str, answer: Result<Bytes, RpcError>| refused_as(kind, &answer, &e);
            let says = |kind: &str, v: serde_json::Value| is(kind, Ok(Bytes::from(v.to_string())));
            let node = |e: &CallerError| Err(RpcError::Refused(Box::new(super::super::rpc::Refusal::new(e.code(), e.to_string()))));
            let mcp = |e: &CallerError| serde_json::json!({"jsonrpc": "2.0", "id": 7,
                "error": {"code": -32022, "message": format!("caller context refused: {e}"), "data": {"reason": e.code()}}});
            let llm = |e: &CallerError| serde_json::json!({"error": "caller_context_refused", "detail": e.to_string()});
            let (tool, prompt, bulk) = (crate::signal::signal_kind::MCP_INVOKE, crate::signal::signal_kind::LLM_INVOKE, crate::signal::signal_kind::INVOKE_BULK);
            for kind in ["depot.count", tool, prompt, bulk] {
                assert!(is(kind, node(&e)) && !is(kind, node(&other)), "the node's own, {kind}");
                assert!(!is(kind, Ok(super::super::rpc::caller_refusal_body(&e).into())), "the same words as a result, {kind}");
                assert_eq!((says(kind, mcp(&e)), says(kind, llm(&e))), (kind == tool, kind == prompt), "each form under its own kind alone, {kind}");
                assert!(!says(kind, mcp(&other)) && !says(kind, llm(&other)));
                assert!(!says(kind, serde_json::json!({"result": mcp(&e)})) && !says(kind, serde_json::json!({"reason": e.code()})), "a tool's own answer, {kind}");
                assert!(!is(kind, Ok(Bytes::from_static(e.code().as_bytes()))) && !is(kind, Ok(Bytes::new())) && !is(kind, Err(RpcError::Timeout)));
            }
        }
    }

    /// **What travels beside the statement can be neither taken out, put in nor changed.** The mandate, the gateway's `call:`
    /// mandate, the client's signature, its nonce and the user's exchanged token each prove themselves, and that does not show that one was there.
    /// Each case is a call that a relay changed; the plants are the calls as they were sent.
    ///
    /// Seen failing first: each one verified but the changes to the client's signature.
    #[cfg(feature = "tls")]
    #[tokio::test]
    async fn what_travels_beside_the_statement_cannot_be_taken_out_or_put_in() {
        let a = agent(true);
        a.start().await.unwrap();
        let receive = |f: Bytes| verify(&a.task_ctx, &request_from(a.node_id(), "k", f)).map(|c| c.is_some()).map_err(|e| e.code());
        let (m, cm) = (serde_json::json!({"grant": {"b": 1.5, "a": "é"}}), serde_json::json!({"grant": {"term": "c1"}, "seq": 1}));
        let client = (super::super::client_sig::ClientSignature { f: "f".into(), k: "a2V5".into(), sig: "c2ln".into() },
            super::super::client_sig::ClientNonce { t: 1, i: "00000000000000ff".into(), c: 1 });
        let now = a.task_ctx.hlc.decision_now_ms();
        let mint = |_: u64| Some(cm.clone());
        let framed = |m: Option<&serde_json::Value>, minted: bool, client| frame_envelope_minting_at(&a.task_ctx, a.node_id(), "k", "oidc:idp/alice", &[],
            Bytes::from_static(b"go"), m, None, client, None, now, minted.then_some(&mint as CallMint<'_>)).unwrap();
        let (bare, full) = (framed(None, false, None), framed(Some(&m), true, None));
        let signed = framed(Some(&m), true, Some(&client));
        let with_token = frame_envelope_at(&a.task_ctx, a.node_id(), "k", "oidc:idp/alice", &[], Bytes::from_static(b"go"), None, None, None, Some("eyJ.a.b"), now).unwrap();
        let put = |f: &Bytes, k: &'static str, v: serde_json::Value| receive(edit_envelope(f, |e| e[k] = v));
        let cs = serde_json::json!({"f": "f", "k": "a2V5", "sig": "c2ln"});
        let cn = serde_json::json!({"t": 1, "i": "00000000000000ff", "c": 1});
        let got = [
            ("m out", receive(without_envelope_fields(&full, &["m"]))),
            ("m null", put(&full, "m", serde_json::Value::Null)),
            ("m in", put(&bare, "m", m.clone())),
            ("m changed", put(&full, "m", serde_json::json!({"grant": {"b": 1.5, "a": "e"}}))),
            ("cm out", receive(without_envelope_fields(&full, &["cm"]))),
            ("cm in", put(&bare, "cm", cm.clone())),
            ("cm in m's place", receive(edit_envelope(&full, |e| { let m = e["m"].take(); e["m"] = e["cm"].take(); e["cm"] = m; }))),
            ("cs and cn out", receive(without_envelope_fields(&signed, &["cs", "cn"]))),
            ("cs and cn in", receive(edit_envelope(&bare, |e| { e["cs"] = cs.clone(); e["cn"] = cn.clone(); }))),
            ("ot out", receive(without_envelope_fields(&with_token, &["ot"]))),
            ("ot in", put(&bare, "ot", "eyJ.a.b".into())),
            ("ot changed", put(&with_token, "ot", "eyJ.a.c".into())),
            ("cn changed", put(&signed, "cn", serde_json::json!({"t": 1, "i": "00000000000000ff", "c": 2}))),
        ];
        // The same members in another order are the same mandate.
        let reordered = receive(edit_envelope(&full, |e| e["m"] = serde_json::from_str(r#"{"grant": {"a": "\u00e9", "b": 1.50}}"#).unwrap()));
        let plants = (receive(bare), receive(full), receive(signed));
        a.shutdown().await;
        let wrong: Vec<_> = got.iter().filter(|(_, r)| *r != Err("bad_signature")).collect();
        assert!(wrong.is_empty(), "{wrong:?}");
        assert_eq!((plants.0, plants.1, reordered), (Ok(true), Ok(true), Ok(true)));
        assert_eq!(plants.2, Err("client_signature_unbound"), "past the gateway's signature, and refused as itself");
    }

    /// **The signed payload is the one the reference lays out.** The vector's payloads are laid out from
    /// `docs/reference/signatures.md` by a script that uses no Mycelium code; the second names no scope and no resource.
    #[cfg(feature = "tls")]
    #[test]
    fn the_envelopes_payload_is_the_vectors() {
        let file: serde_json::Value = serde_json::from_str(include_str!("../../tests/fixtures/sig-v3/call__envelope.json")).unwrap();
        let vectors = file["vectors"].as_array().unwrap();
        assert_eq!(vectors.len(), 2);
        for vector in vectors {
            let says = |k: &str| vector["states"][k].as_str().unwrap();
            let env = Envelope { cm: Some(vector["states"]["cm"].clone()), v: 1, p: says("principal").into(), via: says("gateway").into(),
                s: serde_json::from_value(vector["states"]["scopes"].clone()).unwrap(), t: vector["states"]["issued_at_ms"].as_u64().unwrap(),
                n: vector["states"]["id"].as_u64().unwrap(), o: says("target").into(), op: vector["states"]["target_process"].as_u64().unwrap(), sig: None, m: Some(vector["states"]["m"].clone()),
                r: vector["states"]["resource"].as_str().map(str::to_string), cs: serde_json::from_value(vector["states"]["cs"].clone()).unwrap(), cn: serde_json::from_value(vector["states"]["cn"].clone()).unwrap(),
                ot: vector["states"]["ot"].as_str().map(str::to_string), nr: None, x: Default::default() };
            let ours: String = envelope_payload(&env, says("kind"), says("application_payload").as_bytes()).iter().map(|b| format!("{b:02x}")).collect();
            assert_eq!(ours, vector["payload_hex"].as_str().unwrap());
        }
    }

    /// **A key is read once, and never trusted for having been read.** One envelope, signed once, is judged as the keys of the
    /// gateway it names change: refused before its key is trusted, taken after, refused once another key replaces it, taken
    /// when it is back, refused for good once revoked. An envelope of the second key is judged beside it. Neither the gateway's key
    /// nor this node's own is taken in an envelope that names the other. And a gateway that
    /// calls itself is taken under the key it holds now, also while its certificate record still names the one before.
    #[cfg(feature = "tls")]
    #[tokio::test]
    async fn a_gateways_kept_key_follows_what_is_trusted_now() {
        let a = agent(true);
        a.start().await.unwrap();
        let ctx = &a.task_ctx;
        let gateway = NodeId::new("127.0.0.1", 1).unwrap();
        let key = |seed: u8| ed25519_dalek::SigningKey::from_bytes(&[seed; 32]);
        let own = frame_with_context(ctx, a.node_id(), "k", "oidc:idp/alice", &[], Bytes::from_static(b"go")).unwrap();
        let named = |via: &NodeId, key: &ed25519_dalek::SigningKey| edit_envelope(&own, |v| {
            v["via"] = via.to_string().into();
            let env: Envelope = serde_json::from_value(v.clone()).unwrap();
            let payload = envelope_payload(&env, "k", b"go");
            v["sig"] = sig::sign(&sig::domain::CALL_ENVELOPE, ctx.tls.get().unwrap().fleet(), &sig::SecretKey::ed25519(key), &payload).unwrap().to_base64().into();
        });
        let sent = [(1, named(&gateway, &key(1))), (2, named(&gateway, &key(2)))];
        let stand = |node: &NodeId, anchored: &[u8], revoked: &[u8]| {
            let raw = |seeds: &[u8]| seeds.iter().map(|s| key(*s).verifying_key().to_bytes()).collect::<std::collections::HashSet<_>>();
            let ended = raw(revoked).into_iter().map(|k| (k, mycelium_core::removal::KeyEnd { cut_off: 1, stolen: None })).collect();
            ctx.key_standing.set(node, mycelium_core::removal::NodeStanding { anchored: Some(raw(anchored)), ended });
        };
        /// What changed, the keys with a certificate, the revoked ones, and those whose envelope is taken.
        type Step = (&'static str, &'static [u8], &'static [u8], &'static [u8]);
        let steps: [Step; 7] = [
            ("before trust", &[], &[], &[]),
            ("after trust", &[1], &[], &[1]),
            ("a second key beside it", &[1, 2], &[], &[1, 2]),
            ("replaced", &[2], &[], &[2]),
            ("back", &[1, 2], &[], &[1, 2]),
            ("revoked", &[1, 2], &[1], &[2]),
            ("the last one revoked", &[1, 2], &[1, 2], &[]),
        ];
        // No await from here: a fold of the certificate records would judge this gateway, which has none.
        for (step, anchored, revoked, counts) in steps {
            stand(&gateway, anchored, revoked);
            for again in 0..2 {
                let answers = sent.iter().map(|(seed, f)| (*seed, verify(ctx, &request_from(&gateway, "k", f.clone())).map(|c| c.is_some())));
                let want: Vec<_> = [1u8, 2].map(|s| (s, if counts.contains(&s) { Ok(true) } else { Err(CallerError::UnknownSigner) })).into();
                assert_eq!(answers.collect::<Vec<_>>(), want, "{step}, read {again}");
            }
        }
        // Each key counts for its own node only: both are trusted here, and each envelope names the other's node.
        stand(&gateway, &[1], &[]);
        let own_key = ctx.tls.get().unwrap().signing_key();
        let swapped = [(a.node_id(), named(a.node_id(), &key(1))), (&gateway, named(&gateway, &own_key))]
            .map(|(via, f)| verify(ctx, &request_from(via, "k", f)).map(|c| c.is_some()));
        stand(a.node_id(), &[3], &[]);
        let own_answer = verify(ctx, &request_from(a.node_id(), "k", own.clone())).map(|c| c.is_some());
        a.shutdown().await;
        assert_eq!(swapped, [Err(CallerError::UnknownSigner), Err(CallerError::UnknownSigner)], "this node named under the gateway's key; the gateway under this node's");
        assert_eq!(own_answer, Ok(true), "its own envelope, before the record of its new key is judged");
    }

    /// **The process a call names is inside its signature** (`mycelium_core::process`): one that came by a relay for this process, as its frame says, under
    /// an envelope signed for another, or for none, is dropped without an answer; the straight road names nobody, and is not compared. The road reads
    /// the name in the envelope, so the frame leaves under no other.
    #[cfg(feature = "tls")]
    #[tokio::test]
    async fn a_relayed_call_is_run_by_the_process_its_envelope_names() {
        use mycelium_core::framing::CallName;
        let (a, elsewhere) = (agent(true), NodeId::new("127.0.0.1", 1).unwrap());
        a.start().await.unwrap();
        a.task_ctx.names.answered(&elsewhere, 77, 1);
        let to = |node: &NodeId| frame_with_context(&a.task_ctx, node, "k", "oidc:idp/alice", &[], Bytes::from_static(b"x")).unwrap();
        assert_eq!((named_in(&to(&elsewhere)), named_in(&to(a.node_id())), named_in(&Bytes::from_static(b"bare"))),
            (Some(CallName::Process(77)), Some(CallName::StraightOnly), None));
        let mine = a.task_ctx.names.mine();
        let came = |op: u64, named: u64| {
            let Frame::Framed { envelope, app } = split_frame(&to(a.node_id())) else { panic!("framed") };
            let mut env: Envelope = serde_json::from_slice(&envelope).unwrap();
            env.op = op;
            env.sig = attest(&a.task_ctx, &env, "k", &app);
            let mut req = request_from(a.node_id(), "k", put_frame(&serde_json::to_vec(&env).unwrap(), app).unwrap());
            req.0.named = named;
            verify_received(&a.task_ctx, &req).map(|_| ())
        };
        assert_eq!(came(mine, mine), Ok(()), "by a relay, for this process");
        assert_eq!(came(mine ^ 1, 0), Ok(()), "straight, under an old name: the peer has restarted, and nothing else runs it");
        for op in [mine ^ 1, 0] {
            let refused = came(op, mine).unwrap_err();
            assert_eq!(refused, CallerError::OtherProcess, "TWICE: a relay changed the name");
            assert!(refused.unanswered());
        }
        // Changed in the envelope, it breaks the signature.
        let edited = edit_envelope(&to(a.node_id()), |v| v["op"] = serde_json::json!(mine));
        let mut req = request_from(a.node_id(), "k", edited);
        req.0.named = mine;
        assert_eq!(verify_received(&a.task_ctx, &req).map(|_| ()), Err(CallerError::BadSignature));
        a.shutdown().await;
    }

    /// **What an RPC's caller envelope puts on the wire is the bytes pinned** in `tests/fixtures/wire/13.txt`, written without
    /// this code; and what is read from them is written again as it was. Every field is in one of the three, so one that is
    /// added, renamed or moved shows here (the literal below names them all).
    #[test]
    fn every_caller_envelope_is_the_pinned_bytes() {
        let signature = mycelium_core::sig::forge::carry(mycelium_core::sig::Suite::Ed25519, [0xaa; 8], &[0xbb; 64]).to_base64();
        let bare = || Envelope {
            v: CALLER_CONTEXT_VERSION, p: "node:127.0.0.1:7000".into(), via: "127.0.0.1:7000".into(), s: vec![], t: 1_800_000_000_000,
            n: 117_964_800_000_000_001, o: "127.0.0.1:7001".into(), op: 0, sig: None, m: None, r: None, cs: None, cn: None, ot: None, cm: None,
            nr: None, x: Default::default(),
        };
        let full = Envelope {
            p: "oidc:https://idp.example/ålice".into(), s: vec!["mesh:write".into(), "tool:*".into()], sig: Some(signature.clone()),
            m: Some(serde_json::json!({"grant": {"action": "tool:pay"}})), r: Some("account/7".into()),
            cs: Some(super::super::client_sig::ClientSignature { f: "f".into(), k: "a2V5".into(), sig: "c2ln".into() }),
            cn: Some(super::super::client_sig::ClientNonce { t: 1_799_999_999_999, i: "00000000000000ff".into(), c: 3 }),
            ot: Some("eyJ.a.b".into()), cm: Some(serde_json::json!({"seq": 1})), op: 0x99AABBCCDDEEFF01, ..bare()
        };
        let sent = [("unsigned", bare()), ("signed", Envelope { sig: Some(signature), ..bare() }), ("every-field", full)];
        let pinned = mycelium_core::wire_fixture::read(mycelium_core::wire_fixture::THIS_RELEASE, "caller-envelope/");
        assert_eq!(pinned.iter().map(|(name, _)| name.as_str()).collect::<Vec<_>>(), sent.each_ref().map(|(name, _)| *name));
        for ((name, env), (_, bytes)) in sent.iter().zip(&pinned) {
            let written = put_frame(&serde_json::to_vec(env).unwrap(), Bytes::from_static(b"go")).unwrap();
            assert_eq!(String::from_utf8_lossy(&written), String::from_utf8_lossy(bytes), "{name}");
            assert_eq!(&written[..], &bytes[..], "{name}");
            let Frame::Framed { envelope, app } = split_frame(&Bytes::from(bytes.clone())) else { panic!("{name}: not a frame") };
            let read: Envelope = serde_json::from_slice(&envelope).unwrap();
            assert!(read.x.is_empty(), "{name}: a field this node does not know");
            assert_eq!((serde_json::to_vec(&read).unwrap(), &app[..]), (envelope.to_vec(), &b"go"[..]), "{name}");
        }
    }

    /// **A causal field in the envelope is never read; one in the payload is under the signature** (adopter-surface
    /// X4). A `parent` added to the envelope beside `m` verifies — the field is unknown to the envelope and sits
    /// outside every signature — and is counted at the door, so the record built from this call carries no parent
    /// from it. A `parent` inside the application payload is covered by the digest the signature binds, so altering
    /// it after signing is refused as any altered byte is. Seen failing first: the counter did not exist.
    #[cfg(feature = "tls")]
    #[tokio::test]
    async fn a_parent_in_the_envelope_is_counted_not_read_and_one_in_the_payload_is_signed() {
        let a = agent(true);
        a.start().await.unwrap();
        let hash = crate::causal::content_hash(b"a decision");
        let app = Bytes::from(serde_json::json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call",
            "params": {"name": "greet", "arguments": {}, "_meta": {"parent": hash}}}).to_string());
        let framed = frame_with_context(&a.task_ctx, a.node_id(), "k", "oidc:idp/alice", &[], app.clone()).unwrap();
        let receive = |f: Bytes| verify_received(&a.task_ctx, &request_from(a.node_id(), "k", f)).map(|_| ()).map_err(|e| e.code());
        // In the envelope, beside `m`: verifies, counted, never read (the envelope's own fields are unchanged).
        let in_envelope = edit_envelope(&framed, |v| { v["parent"] = serde_json::json!(hash); v["correlation"] = serde_json::json!("run-1"); });
        assert_eq!(receive(in_envelope.clone()), Ok(()), "an unknown envelope field is not a refusal");
        assert_eq!(a.task_ctx.misplaced_causal_counts().get("caller_envelope").copied(), Some(1), "counted against the envelope door, by name");
        // A second verification of the same request (the provider check after the receive boundary) counts nothing more.
        assert!(verify(&a.task_ctx, &request_from(a.node_id(), "k", in_envelope)).is_ok());
        assert_eq!(a.task_ctx.misplaced_causal_counts().get("caller_envelope").copied(), Some(1), "once per request, not per verification");
        // In the payload, altered after signing: refused by the digest the signature covers.
        let Frame::Framed { envelope, .. } = split_frame(&framed) else { panic!("framed") };
        let altered_app = Bytes::from(app.iter().map(|&b| if b == b'a' { b'b' } else { b }).collect::<Vec<u8>>());
        assert_ne!(altered_app, app);
        let altered = raw_frame(&envelope, &altered_app);
        assert_eq!(receive(altered), Err("bad_signature"), "a parent altered after signing verified");
        // A forged envelope moves nothing: the count follows a signature that held.
        let forged = edit_envelope(&framed, |v| { v["parent"] = serde_json::json!(hash); v["n"] = serde_json::json!(1); });
        assert!(receive(forged).is_err(), "a forged envelope is refused");
        assert_eq!(a.task_ctx.misplaced_causal_counts().get("caller_envelope").copied(), Some(1), "an altered payload or a forgery is not a misplacement");
        a.shutdown().await;
    }

    /// **A window left empty is swept** (post-360 row E's review, finding 4): a gateway that sent a
    /// burst and left kept its window at every provider for good. Every [`REPLAY_SWEEP_EVERY`]
    /// admissions the windows empty at the freshness bound are dropped; a live gateway's is kept.
    #[test]
    fn an_empty_replay_window_is_swept() {
        let w = ReplayWindows::default();
        let (gone, live) = (NodeId::new("127.0.0.1", 9611).unwrap(), NodeId::new("127.0.0.1", 9612).unwrap());
        let caller = |via: &NodeId, t: u64, id: u64| GatewayCaller { call_mandate: None,
            client_signed: None,
            exchanged: None,
            misplaced_causal: false,
            principal: "p".into(), via: via.clone(), scopes: vec![], issued_at_ms: t,
            attestation: CallerAttestation::Signed { signer: [1u8; 32] }, mandate: None, resource: None, envelope_id: id,
        };
        let t0 = 10_000_000;
        assert!(w.admit(&caller(&gone, t0, 1), t0, 0).is_ok());
        let later = t0 + CALLER_CONTEXT_MAX_AGE_MS + 1;
        for id in 0..REPLAY_SWEEP_EVERY {
            assert!(w.admit(&caller(&live, later, id), later, 0).is_ok());
        }
        assert_eq!(w.gateways(), 1, "the departed gateway's window was swept; the live one kept");
        assert!(matches!(w.admit(&caller(&live, later, 7), later, 0), Err(CallerError::Replayed { .. })), "and still remembers");
    }

    /// **The window is bounded per gateway and fails closed** (post-360 row E). Past
    /// [`REPLAY_WINDOW_PER_GATEWAY`] ids the oldest is evicted and becomes the floor: a replay of it, or
    /// anything older, is refused rather than forgotten; a newer envelope is still served. And ids older
    /// than the freshness bound are pruned, since `verify` refuses those as stale anyway.
    #[test]
    fn the_replay_window_is_bounded_and_fails_closed() {
        let w = ReplayWindows::default();
        let via = NodeId::new("127.0.0.1", 9601).unwrap();
        let caller = |t: u64, id: u64| GatewayCaller { call_mandate: None,
            client_signed: None,
            exchanged: None,
            misplaced_causal: false,
            principal: "oidc:idp/alice".into(), via: via.clone(), scopes: vec![], issued_at_ms: t,
            attestation: CallerAttestation::Signed { signer: [1u8; 32] }, mandate: None, resource: None, envelope_id: id,
        };
        let now = 10_000_000;
        let t = now - 1_000;
        for id in 0..=REPLAY_WINDOW_PER_GATEWAY as u64 {
            assert!(w.admit(&caller(t, id), now, 0).is_ok());
        }
        assert!(matches!(w.admit(&caller(t, 0), now, 0), Err(CallerError::Replayed { .. })), "the evicted oldest is the floor");
        assert!(matches!(w.admit(&caller(t - 1, 99_999_999), now, 0), Err(CallerError::Replayed { .. })), "anything below the floor");
        assert!(w.admit(&caller(t + 1, 0), now, 0).is_ok(), "a newer envelope is served");
        assert!(matches!(w.admit(&caller(t, 5), now, 0), Err(CallerError::Replayed { .. })), "a kept id is a replay");

        // Pruning: past the freshness bound the window empties, and an unsigned envelope is never kept.
        let later = t + CALLER_CONTEXT_MAX_AGE_MS + 10;
        assert!(w.admit(&caller(later, 1), later + 1, 0).is_ok());
        let kept = w.by_gateway.pin().get(&via).unwrap().lock().seen.len();
        assert_eq!(kept, 1, "everything older than the freshness bound was pruned");
        let mut unsigned = caller(later, 1);
        unsigned.attestation = CallerAttestation::UnauthenticatedMesh;
        assert!(w.admit(&unsigned, later + 1, 0).is_ok(), "an unsigned envelope has no window to fill");
    }

    /// **A replay is dropped unanswered at `rpc_rx`** (post-360 row E). The same signed envelope sent
    /// twice — as an attacker re-emits a captured frame — reaches the serving loop once; the second
    /// gets no reply (an answer under the original's correlation nonce could reach the gateway first),
    /// and is counted. Seen failing first: the serving loop ran twice.
    #[cfg(feature = "tls")]
    #[tokio::test]
    async fn rpc_rx_drops_a_replay_unanswered() {
        let a = agent(true);
        a.start().await.unwrap();
        let mut rx = a.service().rpc_rx("echo.replay");
        let served = Arc::new(std::sync::atomic::AtomicU32::new(0));
        let (ctx, n) = (Arc::clone(&a.task_ctx), Arc::clone(&served));
        tokio::spawn(async move {
            while let Some(req) = rx.recv().await {
                n.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                super::super::rpc::rpc_respond_ctx(&ctx, &req, Bytes::from_static(b"ok"));
            }
        });
        let framed = frame_with_context(&a.task_ctx, a.node_id(), "echo.replay", "oidc:idp/alice", &[], Bytes::from_static(b"go")).unwrap();
        let call = || super::super::rpc::rpc_call_framed(&a.task_ctx, a.node_id().clone(), Arc::from("echo.replay"), framed.clone(), std::time::Duration::from_millis(800));
        assert_eq!(call().await.as_deref(), Ok(&b"ok"[..]), "the first is served");
        let replay = call().await;
        let replayed = a.task_ctx.caller_replay.replayed.load(std::sync::atomic::Ordering::Relaxed);
        let count = served.load(std::sync::atomic::Ordering::SeqCst);
        a.shutdown().await;
        assert_eq!(count, 1, "REPLAY: the serving loop ran the same envelope twice");
        assert_eq!(replay, Err(super::super::rpc::RpcError::Timeout), "the replay is not answered");
        assert_eq!(replayed, 1, "and is counted");
    }

    /// **The MCP tool loop is a receive boundary too** (post-360 row E): it reads raw `mcp.invoke`
    /// signals itself, not through `rpc_rx`, so it admits the envelope against the replay window on its
    /// own. The same signed `tools/call` sent twice runs the tool once and leaves the second unanswered.
    /// Seen failing first: the tool ran twice.
    #[cfg(feature = "tls")]
    #[tokio::test]
    async fn the_mcp_tool_loop_drops_a_replay_unanswered() {
        let a = agent(true);
        a.start().await.unwrap();
        let ran = Arc::new(std::sync::atomic::AtomicU32::new(0));
        let n = Arc::clone(&ran);
        let _tool = a.mcp().register_mcp_tool("count", serde_json::json!({"type": "object"}), move |_args| {
            let n = Arc::clone(&n);
            async move { n.fetch_add(1, std::sync::atomic::Ordering::SeqCst); Ok(serde_json::json!("ok")) }
        });
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        let body = serde_json::json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": "count", "arguments": {}}});
        let framed = frame_with_context(&a.task_ctx, a.node_id(), crate::signal::signal_kind::MCP_INVOKE, "oidc:idp/alice", &["mcp:invoke".into()], Bytes::from(body.to_string())).unwrap();
        let call = || super::super::rpc::rpc_call_framed(&a.task_ctx, a.node_id().clone(),
            Arc::from(crate::signal::signal_kind::MCP_INVOKE), framed.clone(), std::time::Duration::from_millis(800));
        let first = call().await;
        let replay = call().await;
        let count = ran.load(std::sync::atomic::Ordering::SeqCst);
        a.shutdown().await;
        assert!(first.is_ok(), "the first call is answered: {first:?}");
        assert_eq!(count, 1, "REPLAY: the MCP tool ran the same envelope twice");
        assert_eq!(replay, Err(super::super::rpc::RpcError::Timeout), "the replay is not answered");
    }
}
