//! The shared authorisation-and-evidence layer every route family goes through (plan row P5): the
//! bearer-then-scope middleware and the route → scope table (`required_scope`), the action-evaluator
//! preflight and its evidence records (`ae_preflight` / `ae_record`), and the per-door refusals every
//! family calls before it dispatches — a protected RPC kind, an owned KV key, an owned log stream.

use super::*;

/// Axum middleware applied to every `/gateway/**` route.
///
/// Two layers, the second feature-gated:
///
/// 1. **Authentication** (always): when `gateway_auth_token` is set, or
///    (compliance) any `gateway_scoped_tokens` are configured, every gateway
///    request must carry a valid `Authorization: Bearer <token>`. With neither
///    set the gateway is open — which `start()` permits only on a loopback
///    `http_addr` or under `gateway_allow_unauthenticated`
///    (`guarantee::gateway_exposure`, plan P1). `/health`, `/ready`,
///    `/stats`, `/metrics`, `/bulk/{id}` and the descriptor path stay public
///    regardless; the node-level `/mcp`, `/signals/{kind}` and `/consensus/{*slot}`
///    carry this same layer (2026-09-05).
///
/// 2. **OAuth2 scope authorization** (`compliance` feature): the presented
///    token resolves to a scope grant — `gateway_auth_token` ⇒ the `"*"`
///    wildcard (full access, unchanged behaviour), or a `gateway_scoped_tokens`
///    entry ⇒ its scopes. The matched route requires a `resource:verb` scope
///    ([`required_scope`]); the request is admitted only if the grant holds it
///    or `"*"`. Deny-by-default: an unmapped gateway route requires `admin`.
pub(super) async fn gateway_auth(
    State(ctx): State<Arc<HttpCtx>>,
    request: Request,
    next: Next,
) -> Response {
    // A federated call refused here never left this domain, and says so.
    #[cfg(feature = "tls")]
    let federated = request.extensions().get::<axum::extract::MatchedPath>().is_some_and(|m| m.as_str().starts_with("/gateway/federation/"));
    #[cfg(feature = "tls")]
    let said = |body: serde_json::Value| if federated { super::federation_http::nothing_sent(body) } else { body };
    #[cfg(not(feature = "tls"))]
    let said = |body: serde_json::Value| body;
    let cfg = &ctx.agent_ctx.config;
    let legacy = cfg.gateway_auth_token.as_deref();

    // **Every** token table counts, not only the positional one. `gateway_named_tokens` was added
    // in 2.10.0 and `resolve_token` has honoured it since, but this predicate did not — so a
    // deployment whose *only* credential model was named tokens (the model the config docs tell an
    // operator to prefer) fell into the open-gateway branch below: no bearer required, and
    // `open_gateway_scopes` granting each route exactly the scope it asks for. The tokens worked,
    // which is what hid it: presenting one was admitted, and so was presenting nothing.
    #[cfg(feature = "compliance")]
    let have_scoped = !cfg.gateway_scoped_tokens.is_empty() || !cfg.gateway_named_tokens.is_empty();
    #[cfg(not(feature = "compliance"))]
    let have_scoped = false;

    #[cfg(feature = "compliance")]
    let have_oidc = ctx.oidc.is_some();
    #[cfg(not(feature = "compliance"))]
    let have_oidc = false;

    // The scope this route requires (compliance) — also the authority a caller context is
    // granted for the request (item 7: never more than the credential holds, never more than
    // the route needs).
    #[cfg(feature = "compliance")]
    let matched_path: Option<String> = request.extensions().get::<MatchedPath>().map(|m| m.as_str().to_owned());
    // A route declared gated names its own scope (SR1); any other route takes `required_scope`'s.
    #[cfg(feature = "compliance")]
    let required_scope_for_route: &'static str = match request.extensions().get::<DeclaredScope>() {
        Some(declared) => declared.0,
        None => matched_path
            .as_deref()
            .map(|m| required_scope(request.method(), m))
            .unwrap_or("admin"),
    };
    #[cfg(feature = "compliance")]
    let required: Option<&'static str> = Some(required_scope_for_route);
    #[cfg(not(feature = "compliance"))]
    let required: Option<&'static str> = None;

    // Open gateway: no token model and no OIDC configured. The caller context still exists —
    // principal `anonymous`, granted what the route needs (compliance) or everything (no scope
    // model exists to intersect with) — so a provider can tell a gateway client from the node.
    if legacy.is_none() && !have_scoped && !have_oidc {
        let mut request = request;
        request.extensions_mut().insert(ResolvedPrincipal::anonymous(open_gateway_scopes(required)));
        return next.run(request).await;
    }

    let presented = request.headers()
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "));

    let Some(presented) = presented else {
        return (
            StatusCode::UNAUTHORIZED,
            Json(said(json!({"error": "authentication required"}))),
        ).into_response();
    };

    let Some((principal, scopes)) = resolve_bearer(&ctx, presented).await else {
        return (
            StatusCode::UNAUTHORIZED,
            Json(said(json!({"error": "authentication required"}))),
        ).into_response();
    };
    // I5: an OIDC user's own bearer rides with the principal, for this gateway to exchange — never forwarded.
    let subject_token = principal.starts_with("oidc:").then(|| gateway_caller::SubjectToken(std::sync::Arc::from(presented)));

    // Identity-and-lifecycle I3 (D3): a route may admit a second scope — the decision routes take `grant:issue` on the
    // bearer **or** `grant:relay`, under which the handler requires a decision a decider signed. The scope granted is
    // the one that admitted the request, so the handler can tell which.
    #[cfg(feature = "compliance")]
    let route_scope: &'static str = if scope_admits(&scopes, required_scope_for_route) {
        required_scope_for_route
    } else if let Some(alt) = matched_path.as_deref().and_then(alternative_scope).filter(|alt| scope_admits(&scopes, alt)) {
        alt
    } else {
        let mut body = json!({"error": "insufficient scope", "required_scope": required_scope_for_route});
        if let Some(alt) = matched_path.as_deref().and_then(alternative_scope) {
            body["or_scope"] = json!(alt);
        }
        return (StatusCode::FORBIDDEN, Json(said(body))).into_response();
    };

    // External review 2026-10-31 F1 (plan R1, D1): a raw route carrying a companion's kind is a second door to that
    // companion's operation, and it needs the scope the companion's own door needs. Decided here, with the
    // credential's whole scope set in hand, and nowhere else — a handler sees only the scopes the route granted.
    #[cfg(feature = "compliance")]
    let request = match companion_kind_gate(matched_path.as_deref(), request, &scopes).await {
        Ok(request) => request,
        Err(refused) => return refused,
    };

    // Item 7: the resolved principal and the authority granted for this request travel to the
    // dispatch site as a request extension. Constructed here and nowhere else.
    #[cfg(feature = "compliance")]
    let required: Option<&'static str> = required.map(|_| route_scope);
    let granted = match required {
        Some(_) => gateway_caller::granted_scopes(&scopes, required),
        // Without compliance the token is authenticated but not scope-gated: what it holds.
        None => scopes,
    };
    let mut request = request;
    request.extensions_mut().insert(ResolvedPrincipal { principal, scopes: granted, subject_token });

    next.run(request).await
}

/// The authority an open gateway grants a request: the route's scope under `compliance`
/// (there is a scope model, and this is what the request needed); everything otherwise (no
/// scope model exists — the deployment has decided everyone on the port is trusted).
pub(super) fn open_gateway_scopes(required: Option<&'static str>) -> Vec<String> {
    match required {
        Some(r) => vec![r.to_string()],
        None => vec!["*".to_string()],
    }
}

/// Resolve a presented bearer to `(principal, scopes)`: OIDC first (a JWT from the IdP →
/// `oidc:{subject}` + groups→scopes), then the static token table. A JWT that fails OIDC
/// validation won't match a static token either, so it correctly ends in `None` (→ 401).
pub(super) async fn resolve_bearer(ctx: &HttpCtx, presented: &str) -> Option<(String, Vec<String>)> {
    #[cfg(feature = "compliance")]
    if let Some(verifier) = &ctx.oidc
        && let Some(principal) = verifier.verify(presented).await
    {
        return Some((gateway_caller::oidc_principal(verifier.issuer(), &principal.subject), principal.scopes));
    }
    resolve_token(&ctx.agent_ctx.config, &gateway_identity_issuer(&ctx.agent_ctx), presented)
}

/// The issuer that qualifies this gateway's local principals: `gateway_identity_issuer`, or this
/// node's id (item 7, review finding 2 — a token's list position is a gateway-local name, never a
/// domain-wide identity).
pub(super) fn gateway_identity_issuer(ctx: &TaskCtx) -> String {
    ctx.config.gateway_identity_issuer.clone().unwrap_or_else(|| ctx.node_id.to_string())
}

/// Optional authentication for `POST /a2a` (item 7). The route is public by design (an A2A
/// peer needs no Mycelium credential), but the caller context must still be *constructed by
/// this layer*: a valid bearer resolves to its principal; no bearer is `anonymous`; a presented
/// but unrecognised bearer is refused (never silently downgraded to anonymous). No scope is
/// required, so none is granted.
pub(super) async fn a2a_optional_auth(ctx: Arc<HttpCtx>, mut request: Request, next: Next) -> Response {
    // Item 2 PR 8: a federation credential, if presented, is the caller's identity — authenticated
    // here, authorised for its export in the handler. Present-and-refused is a refusal, never
    // anonymous (see `federation_http`).
    #[cfg(feature = "tls")]
    match super::federation_http::authenticate_presented(&ctx.agent_ctx, request.headers()) {
        Ok(None) => {}
        Ok(Some(identity)) => {
            super::federation_http::insert_identity(&mut request, identity);
            return next.run(request).await;
        }
        Err(response) => return *response,
    }
    let presented = request.headers()
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .map(str::to_owned);
    let resolved = match presented {
        None => ResolvedPrincipal::anonymous(Vec::new()),
        Some(token) => match resolve_bearer(&ctx, &token).await {
            Some((principal, _held)) => {
                // I5 (#760's review, H1): an OIDC user's own bearer rides with the principal here too, so `/a2a`'s
                // `skill.invoke` is exchanged as `/mcp`'s `mcp.invoke` is.
                let subject_token = principal.starts_with("oidc:").then(|| gateway_caller::SubjectToken(std::sync::Arc::from(token.as_str())));
                ResolvedPrincipal { principal, scopes: Vec::new(), subject_token }
            }
            None => {
                return (
                    StatusCode::UNAUTHORIZED,
                    Json(json!({"error": "authentication required"})),
                ).into_response();
            }
        },
    };
    request.extensions_mut().insert(resolved);
    next.run(request).await
}

/// The scope a route declared gated names (SR1), handed to [`gateway_auth`] by the default-closed
/// layer (`route_policy_gate`) and read there in place of [`required_scope`]'s. A request extension, so
/// only the server sets it.
#[cfg(feature = "compliance")]
#[derive(Clone, Copy, Debug)]
pub(super) struct DeclaredScope(pub(super) &'static str);

/// A route the library declared admitted by the federation evaluator (item 2 PR 8): a credential is
/// required. `tls` only, like `Admission::Federation`: no other build mounts a federation route.
#[cfg(feature = "tls")]
pub(super) async fn federation_path_auth(ctx: Arc<HttpCtx>, request: Request, next: Next) -> Response {
    super::federation_http::federation_auth(Arc::clone(&ctx.agent_ctx), request, next).await
}

/// Map a presented bearer token to `(principal, scopes)`, or `None` if unrecognised.
///
/// Every gateway-local principal is qualified by `issuer` (this gateway's identity issuer): the
/// legacy `gateway_auth_token` is `token:{issuer}/legacy` with scopes `["*"]` (deployments that
/// only set it behave exactly as before); a named token (`gateway_named_tokens`, `compliance`) is
/// `token:{issuer}/{name}`; a positional token (`gateway_scoped_tokens`) is `token:{issuer}/#{i}` —
/// the list position, which reordering moves, so prefer named tokens. Never the secret.
///
/// Comparison is constant-time in the secret's bytes (`subtle::ConstantTimeEq`): `==` returns at
/// the first differing byte, which leaks the length of the matching prefix to a timing observer.
/// Lengths still differ in time, as in every constant-time string compare.
pub(super) fn resolve_token(cfg: &crate::config::GossipConfig, issuer: &str, presented: &str) -> Option<(String, Vec<String>)> {
    use subtle::ConstantTimeEq as _;
    // A blank bearer never authenticates, whatever the table holds (#598's review): `validate()`
    // refuses a blank secret, and this holds for a config that never passed through it. HTTP/1 trims
    // `Bearer `; HTTP/2 delivers the empty string.
    if presented.trim().is_empty() {
        return None;
    }
    let same = |secret: &str| bool::from(secret.as_bytes().ct_eq(presented.as_bytes()));
    if let Some(legacy) = cfg.gateway_auth_token.as_deref()
        && same(legacy)
    {
        return Some((gateway_caller::legacy_token_principal(issuer), vec!["*".to_string()]));
    }
    #[cfg(feature = "compliance")]
    {
        for t in &cfg.gateway_named_tokens {
            if same(&t.token) {
                return Some((gateway_caller::named_token_principal(issuer, &t.name), t.scopes.clone()));
            }
        }
        for (i, t) in cfg.gateway_scoped_tokens.iter().enumerate() {
            if same(&t.token) {
                return Some((gateway_caller::positional_token_principal(issuer, i), t.scopes.clone()));
            }
        }
    }
    #[cfg(not(feature = "compliance"))]
    let _ = issuer;
    None
}

/// True if `scopes` grants `required` (exact match or the `"*"` wildcard).
#[cfg(feature = "compliance")]
pub(super) fn scope_admits(scopes: &[String], required: &str) -> bool {
    scopes.iter().any(|s| s == "*" || s == required)
}

/// The raw routes that take an RPC kind from the request body, and the body field that names it. The kind is read
/// from the field the handler reads — `method` on the two call routes, `kind` on the four emit routes — never
/// from whichever the body happens to carry, so a body naming both cannot show the gate one kind and the
/// handler another.
#[cfg(feature = "compliance")]
pub(super) const RAW_KIND_ROUTES: &[(&str, &str)] = &[
    ("/gateway/rpc/call",              "method"),
    ("/gateway/scatter",               "method"),
    ("/gateway/signal/emit",           "kind"),
    ("/gateway/mailbox/deliver",       "kind"),
    ("/gateway/shard/emit",            "kind"),
    ("/gateway/overlay/emit_reliable", "kind"),
];

/// As much of a raw route's body as the gate reads to find its kind: axum's default body limit, which the handler's
/// `Json` extractor holds the body to as well, so a body this gate cannot read is one the handler would refuse.
#[cfg(feature = "compliance")]
const RAW_BODY_PEEK_LIMIT: usize = 2 * 1024 * 1024;

/// The doors that take an RPC kind from the **path**, and the verb a companion's kind needs there whatever the kind's
/// own verb (#714's review, findings 1 and 2): the two signal streams register a tap on the handler table an
/// `rpc_rx` registers on and receive every frame of the kind, payload included — observing a board's `post` frames
/// is reading the board, so `:read`; the mailbox stream hands on what `mailbox/deliver` put under the kind, and a
/// delivery of a board kind is gated `board:write` there, so subscribing to it is the family's `:read` (#714's
/// review, round 2); the serve stream answers the kind's requests in the provider's place — serving a board's kind
/// is writing the board, so `:write`, and a declared skill naming a companion kind reaches this same door and is
/// gated the same.
#[cfg(feature = "compliance")]
pub(super) const PATH_KIND_ROUTES: &[(&str, bool)] = &[
    ("/gateway/signal/sse/{kind}", true),
    ("/signals/{kind}",            true),
    ("/gateway/mailbox/{kind}",    true),
    ("/gateway/rpc/serve/{kind}",  false),
];

/// **External review 2026-10-31, F1 (plan row R1, decision D1).** A companion serves its operations as RPC kinds —
/// `blackboard.{ns}.post`, `tuple.{ns}.put`, `wiki.{group}.ingest` — and its own gateway routes gate each behind a
/// family scope (`board:write`, `tuple:write`, `wiki:write`; the read verbs behind `:read`). The raw routes carried
/// the same kinds to the same handlers under `mesh:write` alone, so a `mesh:write` holder with no `board:write`
/// posted to a board (seen: `bb/post` 403, `rpc/call blackboard.board.post` 200 and the fact on the board). On a
/// raw route in [`RAW_KIND_ROUTES`], the kind the handler would read is mapped by [`companion_kind_scope`] and the
/// request is refused `403 insufficient scope` naming that scope when the credential lacks it — the route's own
/// scope having already been checked, so `mesh:write` (or `consensus:write` on the overlay route) is still
/// required too. Open gateways never reach here (no scope model exists; the companion's own routes are open too),
/// and a build without `compliance` gates no scope anywhere.
///
/// The body is read here and handed back to the handler unchanged; an unreadable or non-JSON body passes through
/// for the handler to refuse as it always did.
#[cfg(feature = "compliance")]
async fn companion_kind_gate(matched: Option<&str>, request: Request, scopes: &[String]) -> Result<Request, Response> {
    let refuse = |kind: &str, scope: &'static str, what: &str| -> Response {
        warn!(kind, required_scope = scope, "gateway: a companion's kind refused without its family scope");
        (
            StatusCode::FORBIDDEN,
            Json(json!({
                "ok": false,
                "error": "insufficient scope",
                "required_scope": scope,
                "kind": kind,
                "message": format!("`{kind}` is a companion's operation; {what} needs `{scope}`, as the companion's own route requires"),
            })),
        ).into_response()
    };
    // A kind in the path: the two signal streams and the serve stream. Read as the handler's `Path` extractor reads
    // it — percent-decoded — so `blackboard%2Eboard%2Epost` is the same kind here as there.
    if let Some((_, read)) = matched.and_then(|p| PATH_KIND_ROUTES.iter().find(|(route, _)| *route == p)) {
        use axum::extract::FromRequestParts as _;
        let (mut parts, body) = request.into_parts();
        let kind = axum::extract::RawPathParams::from_request_parts(&mut parts, &()).await.ok()
            .and_then(|params| params.iter().find(|(name, _)| *name == "kind").map(|(_, v)| v.to_owned()));
        if let Some(kind) = kind
            && let Some(family) = crate::agent::companion_kind_family(&kind)
        {
            let scope = crate::agent::companion_family_scope(family, *read);
            if !scope_admits(scopes, scope) {
                let what = if *read { "observing its frames" } else { "serving it" };
                return Err(refuse(&kind, scope, what));
            }
        }
        return Ok(Request::from_parts(parts, body));
    }
    let Some(field) = matched.and_then(|p| RAW_KIND_ROUTES.iter().find(|(route, _)| *route == p)).map(|(_, f)| *f) else {
        return Ok(request);
    };
    let (parts, body) = request.into_parts();
    let bytes = match axum::body::to_bytes(body, RAW_BODY_PEEK_LIMIT).await {
        Ok(bytes) => bytes,
        Err(_) => return Err((StatusCode::PAYLOAD_TOO_LARGE, Json(json!({"error": "payload too large"}))).into_response()),
    };
    let kind = serde_json::from_slice::<serde_json::Value>(&bytes)
        .ok()
        .and_then(|v| v.get(field).and_then(|k| k.as_str()).map(str::to_owned));
    if let Some(kind) = kind
        && let Some(scope) = crate::agent::companion_kind_scope(&kind)
        && !scope_admits(scopes, scope)
    {
        return Err(refuse(&kind, scope, "sending it on a raw route"));
    }
    Ok(Request::from_parts(parts, axum::body::Body::from(bytes)))
}

/// The second scope a route admits besides [`required_scope`]'s, if any (identity-and-lifecycle I3, D3): the decision
/// routes take `grant:issue` on the bearer or `grant:relay` — a relay, which must carry a decision a decider signed.
#[cfg(feature = "compliance")]
pub(super) fn alternative_scope(matched_path: &str) -> Option<&'static str> {
    match matched_path {
        "/gateway/grants/{agent}/{request}" | "/gateway/grants/{agent}/{request}/revoke" => Some("grant:relay"),
        _ => None,
    }
}

/// The OAuth2 scope a gateway route requires, keyed on its matched-path pattern
/// and method. This is the gateway ACL policy table; deny-by-default — any route
/// not listed requires `admin`. Scopes are coarse `resource:verb` families so the
/// vocabulary stays small (`kv`, `cap`, `mesh`, `consensus`, `llm` × `read`/`write`,
/// plus `llm:invoke`).
#[cfg(feature = "compliance")]
pub(super) fn required_scope(method: &axum::http::Method, matched_path: &str) -> &'static str {
    use axum::http::Method;
    let read = method == Method::GET;
    match matched_path {
        // KV
        "/gateway/kv"          => if read { "kv:read" } else { "kv:write" },
        "/gateway/kv/keys"     => "kv:read",
        "/gateway/kv/quorum"   => "kv:write",
        // Capabilities
        "/gateway/capability/advertise"   => "cap:write",
        "/gateway/capability/{handle_id}" => "cap:write",
        "/gateway/capability/{handle_id}/heartbeat" => "cap:write",
        "/gateway/capability/resolve"     => "cap:read",
        // Q2: an SDK agent's unit file — capabilities, requirements, groups — under one handle.
        "/gateway/units/declare"          => "cap:write",
        // Adopter-surface X3: the supervisor's door.
        "/gateway/grants/pending"         => "grant:read",
        "/gateway/grants/stream"          => "grant:read",
        "/gateway/grants/issued/{request}" => "grant:read",
        "/gateway/grants/{agent}/{request}" => "grant:issue",
        // Identity-and-lifecycle I1: a client principal asks for a grant, and reads its answer, as a caller of tools.
        "/gateway/grants/request"         => "mcp:invoke",
        "/gateway/grants/request/{request}" => "mcp:invoke",
        "/gateway/grants/{agent}/{request}/revoke" => "grant:issue",
        "/gateway/shard/{ns}/{name}"      => "cap:read",
        // Layer II mesh messaging
        "/gateway/signal/emit"     => "mesh:write",
        "/gateway/signal/sse/{kind}" => "mesh:read",
        "/gateway/demand"          => "mesh:read",
        "/gateway/rpc/call"        => "mesh:write",
        // Closure plan C1: serving is its own scope, so an agent that serves skills needs no power
        // to *call* (`mesh:write` also opens `rpc/call`). The 2.15.0 window that admitted `mesh:read`/
        // `mesh:write` here is closed (2.18.2).
        "/gateway/rpc/serve/{kind}" => "mesh:serve",
        "/gateway/rpc/respond"     => "mesh:serve",
        // #974 (decision 1): offering an MCP tool from a client's stream — the node registers and serves it, and hands
        // the stream only the calls it admitted. Not `mesh:serve`: providing a tool is a different power from serving
        // raw kinds, and `mcp.invoke` is not servable on `rpc/serve` (§52).
        "/gateway/mcp/provide"         => "mcp:provide",
        "/gateway/mcp/provide/respond" => "mcp:provide",
        // Adopter-surface Y12: a client's schedule run stream makes this node a candidate in the schedule's holder
        // band and hands it the runs — its own scope, not `mesh:serve`, which serves calls and holds nothing.
        "/gateway/schedules/run"   => "schedule:run",
        "/gateway/schedules/ack"   => "schedule:run",
        // The caller's own schedule's last run, by the id it declared (the raw KV routes refuse `sched/`).
        "/gateway/schedules/last"  => "schedule:run",
        "/gateway/scatter"         => "mesh:write",
        "/gateway/mailbox/deliver" => "mesh:write",
        "/gateway/mailbox/{kind}"  => "mesh:read",
        "/gateway/shard/emit"      => "mesh:write",
        // The node-level `/mcp`, `/signals/{kind}` and `/consensus/{*slot}` declare their scopes where they
        // are registered (`library_routes`, SR1), not here.
        // Layer III consensus / consistency overlay
        "/gateway/overlay/consistent/set"      => "consensus:write",
        "/gateway/overlay/consistent/get"      => "consensus:read",
        "/gateway/overlay/lock/acquire"        => "consensus:write",
        "/gateway/overlay/lock/{guard_id}"     => "consensus:write",
        "/gateway/overlay/elect"               => "consensus:write",
        "/gateway/overlay/elect/{group}"       => "consensus:write",
        "/gateway/overlay/log/append"          => "consensus:write",
        "/gateway/overlay/log/scan"            => "consensus:read",
        "/gateway/overlay/log/compact"         => "consensus:write",
        "/gateway/overlay/log/subscribe"       => "consensus:read",
        "/gateway/overlay/log/group/subscribe" => "consensus:read",
        "/gateway/overlay/emit_reliable"       => "consensus:write",
        "/gateway/consensus/cross_group_propose" => "consensus:write",
        // LLM / prompt skills
        "/gateway/prompts"             => "llm:read",
        "/gateway/prompts/{ns}/{name}" => if read { "llm:read" } else { "llm:write" },
        "/gateway/llm/call"            => "llm:invoke",
        "/gateway/llm/stream"          => "llm:invoke",
        // Audit trail (WS2)
        "/gateway/audit"               => "audit:read",
        "/gateway/audit/evidence"      => "audit:read",
        "/gateway/audit/note"          => "audit:write",
        "/gateway/audit/branch"        => "identity:write",
        "/gateway/records/decision/{sha256}" => "audit:read",
        "/gateway/records/evidence/{sha256}" => "audit:read",
        "/gateway/transparency"        => "transparency:read",
        "/gateway/identity/revoke"     => "identity:write",
        "/gateway/identity/revoked"    => "transparency:read",
        "/gateway/identity/carry"      => "identity:write",
        "/gateway/authority/carry"     => "identity:write",
        "/gateway/identity/client-cert" => "identity:write",
        // WS-C governance (intent publish + effective-state snapshot)
        "/gateway/govern"              => "govern:read",
        "/gateway/govern/tuning"       => "govern:write",
        "/gateway/govern/timing"       => "govern:write",
        "/gateway/govern/membership"   => "govern:write",
        "/gateway/govern/topology-override" => "govern:write",
        // Membership is a node speaking for itself: read the roster with `mesh:read`, join or
        // leave **this** node with `mesh:write`. There is deliberately no verb for enrolling
        // another node — see `gw_group_join`.
        "/gateway/mesh/group"          => if read { "mesh:read" } else { "mesh:write" },
        "/gateway/govern/group"        => "govern:write",
        "/gateway/govern/electorate"   => "govern:write",
        "/gateway/govern/profile"      => "govern:write",
        // Legible Emergence Phase 2/3: the relational fleet snapshot + causal explain.
        "/gateway/fleet"               => "fleet:read",
        "/gateway/explain"             => "fleet:read",
        "/gateway/diagnose"            => "fleet:read",
        "/gateway/guarantees"          => "fleet:read",
        // Companion-crate gateway surfaces (merged via `with_http_routes`; behind this
        // layer since 2026-09-04). Exact paths only — a companion route not listed here
        // stays deny-by-default `admin`, like any other unmapped route.
        //   mycelium-reason → the `llm` family (routed inference is an LLM call).
        "/gateway/reason/route"               => "llm:invoke",
        "/gateway/reason/v1/chat/completions" => "llm:invoke",
        "/gateway/reason/v1/models"           => "llm:read",
        "/gateway/reason/trace/{run_id}"      => "llm:read",
        "/gateway/reason/blob/{id}"           => "llm:read",
        "/gateway/reason/blob"                => "llm:write",
        //   mycelium-wiki → `wiki:*`.
        "/gateway/wiki/read"    => "wiki:read",
        "/gateway/wiki/query"   => "wiki:read",
        "/gateway/wiki/propose" => "wiki:write",
        "/gateway/wiki/ingest"  => "wiki:write",
        //   mycelium-blackboard → `board:*`.
        "/gateway/bb/read"    => "board:read",
        "/gateway/bb/depth"   => "board:read",
        "/gateway/bb/post"    => "board:write",
        "/gateway/bb/claim"   => "board:write",
        "/gateway/bb/ack"     => "board:write",
        "/gateway/bb/release" => "board:write",
        //   mycelium-wasm-host → `artifact:*` (A3): a signed catalogue line into `installable/`.
        //   Its own family, not `kv:write`, because it is a narrower power with a check the raw
        //   KV route does not make (provenance against the node's trusted publishers).
        "/gateway/artifacts/publish" => "artifact:publish",
        //   mycelium-tuple-space → `tuple:*`.
        "/gateway/tuple/depth"       => "tuple:read",
        "/gateway/tuple/overview"    => "tuple:read",
        "/gateway/tuple/put"         => "tuple:write",
        "/gateway/tuple/take"        => "tuple:write",
        "/gateway/tuple/take_by_key" => "tuple:write",
        "/gateway/tuple/complete"    => "tuple:write",
        "/gateway/tuple/ack"         => "tuple:write",
        // Federation's consumer side (item 2 row 11). `federation:invoke` is separate from
        // `federation:read` because the two are different powers: reading which partners exist and
        // what they last exported is operator information, while `connect` and `call` spend this
        // domain's credentials on a partner's gateway under the caller's own name.
        "/gateway/federation/domain"           => "federation:read",
        "/gateway/federation/partners"         => "federation:read",
        "/gateway/federation/catalog/{domain}" => "federation:read",
        "/gateway/federation/connect"          => "federation:invoke",
        "/gateway/federation/call"             => "federation:invoke",
        // Deny-by-default.
        _ => "admin",
    }
}

/// The signal SSE doors' refusal: a protected kind (as on the raw routes), or an RPC reply kind
/// (`rpc.result`, `bulk.result`). A reply the interceptor did not claim — late, or from a node the
/// call was not sent to — falls through to the handler table, so streaming the reply kinds handed
/// tool and LLM output to any `mesh:read` holder (#587 F7). Same body as the raw routes' refusal.
///
/// Everything a stream may not observe is what a raw route may not send (2026-11-13): the substrate's own kinds,
/// the reply kinds and a hosted capability's `cap.invoke/…` are refused by [`refuse_protected_kind`], below.
pub(super) fn refuse_unobservable_kind(cfg: &crate::config::GossipConfig, kind: &str) -> Option<axum::response::Response> {
    refuse_protected_kind(cfg, kind)
}

/// The one body every kind refusal answers: `403 {"ok": false, "error": "protected_kind", "kind", "message"}`.
/// The SDKs raise `ProtectedKindError` on `error`.
fn protected_kind_refusal(kind: &str, message: String) -> axum::response::Response {
    (
        StatusCode::FORBIDDEN,
        Json(json!({ "ok": false, "error": "protected_kind", "kind": kind, "message": message })),
    ).into_response()
}

/// The refusal of a kind **no client sends, serves or observes**, on every door that takes a kind (2026-11-13):
///
/// - one of the substrate's own ([`is_substrate_kind`](crate::agent::is_substrate_kind): the four consensus kinds,
///   `sys.explain`, `sys.replica-sync.v1`, `invoke.bulk`, and any kind under `consensus.` or `sys.`). A tap on `consensus.propose`
///   or `consensus.commit` carried every proposed and committed value in scope with its slot's name — a
///   commitment's award, an electorate's record, a lock's holder — to a `mesh:read` holder; a client stream on
///   `rpc/serve` received the same where no listener was registered; and `signal/emit` carried a `mesh:write`
///   holder's bytes to the acceptor and the learner as this node's own, which a mesh without `[tls]` acts on
///   unsigned (a `CommitTerm` was written as the slot's decision on every node) and a mesh with it accepts as a
///   replay of a frame a tap had handed out. `sys.explain` through `rpc/call` read a peer's event ring under
///   `mesh:write`, where `GET /gateway/explain` asks `fleet:read`. A tap on `invoke.bulk` showed a bulk call's
///   ticket, whose nonce fetches the caller's staged payload from the public `GET /bulk/{nonce}`.
/// - an RPC **reply** kind (`rpc.result`, `bulk.result`): a reply is claimed on its correlation nonce and its
///   sender (`rpc.rs`, `sig.sender == target`), an emit's sender is this node, and a tap on an observable RPC kind
///   shows the nonce — so a client of the provider's own gateway answered a call in the provider's place.
///
/// For every token, the one that holds `*` included, and in every build.
fn refuse_internal_kind(kind: &str) -> Option<axum::response::Response> {
    use crate::signal::signal_kind::{BULK_RESULT, RPC_RESULT};
    if kind == RPC_RESULT || kind == BULK_RESULT {
        warn!(kind, "gateway: an RPC reply kind refused");
        return Some(protected_kind_refusal(kind, format!(
            "`{kind}` carries RPC replies: it is not observed, served or sent through the gateway; \
             a reply reaches only its caller, and a served request is answered through /gateway/rpc/respond"
        )));
    }
    if crate::agent::is_substrate_kind(kind) {
        warn!(kind, "gateway: one of the substrate's own signal kinds refused");
        return Some(protected_kind_refusal(kind, format!(
            "`{kind}` is the substrate's own signal kind (the consensus protocol's, a node-to-node `sys.` call, or \
             the bulk transport's ticket): it is not observed, served or sent through the gateway"
        )));
    }
    None
}

/// The serve stream's refusal (post-360 row R's review, finding 1): `GET /gateway/rpc/serve/{kind}` registers a
/// receiver on the same handler table, and `mcp.invoke`, `skill.invoke` and `llm.invoke` fan out to every receiver
/// — so a `mesh:serve` client serving one of them received every request of that kind this node was sent, a
/// confidential prompt routed in-domain included, and could answer first in the provider's place. Those three are
/// served by this node's own registrations (MCP tools, skills, prompt skills), never over a client stream. An
/// **operator-listed** protected kind (`protected_rpc_kinds`) stays servable: an SDK agent is its provider, checked
/// by provider enforcement before each request is streamed (closure plan C3). The RPC reply kinds are refused as on
/// the signal streams.
///
/// **The substrate's own kinds** are refused as well (2026-11-13), whether or not a receiver is registered for
/// them: `consensus.propose` and `consensus.commit` were held in process only on a node that had started its
/// consensus listener, and `consensus.vote` and `consensus.nack` only while a proposal ran, so a client stream was
/// admitted in between and received the frames.
pub(super) fn refuse_unservable_kind(kind: &str) -> Option<axum::response::Response> {
    if let Some(refused) = refuse_internal_kind(kind) {
        return Some(refused);
    }
    if !crate::agent::BUILTIN_PROTECTED_RPC_KINDS.contains(&kind) {
        return None;
    }
    warn!(kind, "gateway: a kind this node serves itself refused on rpc/serve");
    Some(protected_kind_refusal(kind, format!(
        "`{kind}` is served by this node's own registrations and is not served over rpc/serve: \
         a stream for it would receive every such request this node is sent"
    )))
}

/// **Closure plan C1.** The gateway's raw routes (`rpc/call`, `scatter`, `signal/emit`,
/// `mailbox/deliver`, `shard/emit`, `overlay/emit_reliable`) take the RPC kind from the request
/// body. Before this, a client with `mesh:write` could send `mcp.invoke` or `skill.invoke` straight
/// to a provider through them, framed with its own principal, and the AE preflight that `/mcp` and
/// `/a2a` run, mandates included, never ran. `llm.invoke` the same, around `llm:invoke`.
///
/// A protected kind is refused `403` with the door to use instead. It is refused whatever the
/// token's scopes (the legacy token holds `*`), and whether or not `compliance` is built in.
///
/// The two signal SSE doors (`/signals/{kind}`, `/gateway/signal/sse/{kind}`) refuse it too: they
/// register on the same handler table the serve routes and the native MCP tools use, and a signal
/// fans to every receiver, so observing a protected kind is reading every protected request's frame.
///
/// **The substrate's own kinds and the RPC reply kinds are refused here as well** (2026-11-13,
/// [`refuse_internal_kind`]) — so on all six raw routes, on both signal streams, and on the mailbox stream, which
/// refuses what `mailbox/deliver` refuses.
///
/// **A hosted capability's kind** (`cap.invoke/{namespace}/{name}`,
/// [`HOSTED_CAPABILITY_KIND_PREFIX`](crate::agent::HOSTED_CAPABILITY_KIND_PREFIX)) is protected work whose door is
/// `/mcp`, where a bridged component is a tool (2026-11-13). `rpc/call` reached the component's serve loop under
/// `mesh:write` — no `mcp:invoke`, no preflight, no mandate — exactly as `mcp.invoke` did before C1; and a tap on
/// it read every invocation's arguments and caller envelope. The serve stream is not changed: it refuses a kind a
/// component serves on this node as `served_in_process`.
pub(super) fn refuse_protected_kind(cfg: &crate::config::GossipConfig, kind: &str) -> Option<axum::response::Response> {
    if let Some(refused) = refuse_internal_kind(kind) {
        return Some(refused);
    }
    if kind.starts_with(crate::agent::HOSTED_CAPABILITY_KIND_PREFIX) {
        warn!(kind, "gateway: a hosted capability's kind refused on a raw route or a stream");
        return Some(protected_kind_refusal(kind, format!(
            "`{kind}` invokes a hosted capability: it is not sent on raw mesh routes nor observed on a stream. \
             A capability in the `tool` namespace is called as a tool through /mcp (tools/call); one in another \
             namespace has no gateway route and is called by a member"
        )));
    }
    if !is_protected_kind(cfg, kind) {
        return None;
    }
    let door = match kind {
        k if k == crate::signal::signal_kind::MCP_INVOKE => "/mcp (tools/call)",
        "skill.invoke" => "/a2a",
        k if k == crate::signal::signal_kind::LLM_INVOKE => "/gateway/llm/call",
        _ => "the route your operator publishes for it",
    };
    warn!(kind, "gateway: protected RPC kind refused on a raw route");
    Some(protected_kind_refusal(kind, format!("`{kind}` is protected work and is not accepted on raw mesh routes; use {door}")))
}

/// What the preflight decided, and what the caller owes afterwards.
///
/// Three-valued rather than `Option<Refusal>` because a permitted dispatch leaves an obligation: the
/// decision said what was *allowed*, and only the caller can say what then *happened*. Carrying the
/// decided record out is what lets the execution record reuse its identities instead of re-deriving
/// them — a second derivation is a second chance to disagree.
#[cfg(all(feature = "gateway", feature = "tls"))]
pub(crate) enum Preflight {
    /// No evaluator is attached. The seam is inert and the gateway behaves as it always did.
    Inert,
    /// Permitted. The caller dispatches, then reports the outcome with
    /// [`ae_record_execution`]. `journal_sha256` is the decision record's content hash when the journal
    /// established it — what a door forwards as the `parent` of the work it starts (adopter-surface X4), so
    /// the provider's record cites this decision and a closure can be computed across the two journals.
    ///
    /// `mandate_established`: the envelope this permit was decided on carried a mandate binding the enforcement point
    /// found **established** (and the door enforces rather than observes). A door that registers the work afterwards
    /// re-assesses the mandate, and when this is `true` a re-assessment that is no longer established refuses the
    /// call (the provider's `mandate_lapsed_before_run`): the revocation is known before the handler runs.
    ///
    /// `cancellable`: the permit was decided by a **cancellable** rule (`Decision::cancellable`, identity-and-lifecycle
    /// I4, D-2). The provider's registration reads it: without an established `call:` mandate the call is refused.
    /// A gateway door carries it and does not act on it — the `call:` mandate is assessed once, at the provider (D-3).
    ///
    /// `grant_claim`: the grant use this permit claimed at this door, when it presented one — released by
    /// [`release_grant_claim_after`] if the provider then refuses the call before anything runs.
    Proceed { evidence: Box<super::action_evaluator::AeEvidence>, journal_sha256: Option<String>, mandate_established: bool, grant_claim: Option<GrantClaim>, cancellable: bool },
    /// Refused. Nothing is dispatched.
    Refuse(super::action_evaluator::PreflightRefusal),
}

#[cfg(all(feature = "gateway", feature = "tls"))]
impl Preflight {
    /// The grant use this permit claimed, if any — what a second decision of the same call reuses
    /// ([`Settling::reuse_claim`]).
    pub(crate) fn grant_claim(&self) -> Option<&GrantClaim> {
        match self {
            Preflight::Proceed { grant_claim, .. } => grant_claim.as_ref(),
            _ => None,
        }
    }
}

/// A grant use a door claimed (adopter-surface X3): the authority's in-memory claim and the durable marker.
#[cfg(all(feature = "gateway", feature = "tls"))]
#[derive(Clone, Debug)]
pub(crate) struct GrantClaim {
    holder: String,
    scope: String,
    term: String,
    point: String,
    marker: String,
    /// The use this door recorded in its journal and signed into the marker (critique plan row CR2).
    use_id: String,
}

/// The provider's refusals that are answered **before anything runs**: the receive boundary's check of the caller
/// context refused the call, so no handler, no provider preflight and no effect ran (identity-and-lifecycle I1, #745's
/// review). The reply is a tool serve loop's caller-context refusal: JSON-RPC `-32022`, its message beginning `caller
/// context refused`, the reason in `data.reason`. **Only the node authors it**: a tool's own answer is wrapped in
/// `result` or answered `-32603`, and a bridged server's reply in this shape is rewritten into a tool error
/// (`mcp::as_tool_answer`), so no tool-authored bytes reach here as one (#745's confirm round). `unknown_signer`
/// (#752's review): the provider does not yet trust a key for this gateway — its handshake to it or the gateway's
/// certificate record has not arrived — and `gateway_caller::verify` refuses before any dispatch, so a retry under
/// the same grant is safe once it has.
#[cfg(all(feature = "gateway", feature = "tls"))]
pub(crate) fn pre_execution_refusal(bytes: &[u8]) -> Option<String> {
    let v: serde_json::Value = serde_json::from_slice(bytes).ok()?;
    // **Not** the provider's `call_mandate_not_established` (-32031; identity-and-lifecycle I4, #781's confirm round,
    // N1), though it too is made before any handler: a provider at 2.40 or before that bridges an MCP server forwards
    // the server's reply in that shape unrewritten, so honouring it here would let a server that ran its effect have
    // the grant run again. The provider gives its own claim back; this gateway's stays spent.
    if v["error"]["code"] != -32022 || !v["error"]["message"].as_str().is_some_and(|m| m.starts_with("caller context refused")) {
        return None;
    }
    let reason = v["error"]["data"]["reason"].as_str()?;
    (reason.starts_with("client_signature_") || reason.starts_with("client_key_") || reason == "stale" || reason == "unknown_signer")
        .then(|| reason.to_string())
}

/// **Give back a grant's use the provider never spent** (identity-and-lifecycle I1, #745's review). The gateway claims
/// a grant's use before it dispatches — the marker on disk before the work can run (R2) — and a provider whose fold of
/// client certificates lags the gateway's answers `client_key_unknown`; a retry was then refused `GrantUsed` although
/// nothing ran. When the reply is one of [`pre_execution_refusal`]'s, the use is released — in this node's journal and
/// by a signed release over the marker (critique plan row CR2) — and then the in-memory claim, so the grant admits
/// the retry once **at this gateway node**; another gateway reads the release as used. The gateway's own refusals before dispatch — a failed exchange,
/// an envelope too large, a provider without the caller context — release it too, and need no trust in a provider.
/// **At `/mcp` only**: the A2A doors' skills and an embedder's
/// kinds answer with raw bytes the node did not author, so a refusal there spends the grant. Sound against R2: the marker guards *work that may have run*,
/// and none did; a crash before the release is durable leaves the grant spent — the safe side. **Trusts the
/// provider's answer**: a provider that ran the call and answered a refusal could have it run twice, which a provider
/// able to run calls at will could do anyway. A timeout, a tool error or any other reply leaves the grant spent.
#[cfg(all(feature = "gateway", feature = "tls"))]
pub(crate) async fn release_grant_claim_after(ctx: &Arc<TaskCtx>, preflight: &Preflight, dispatched: &Result<Bytes, GatewayDispatchError>) -> Option<String> {
    let Preflight::Proceed { grant_claim: Some(_), .. } = preflight else { return None };
    let reason = match dispatched {
        Ok(reply) => pre_execution_refusal(reply)?,
        // The gateway's own refusals before it sent anything (#760's review, M2): an exchange at the IdP that yielded no
        // token, an envelope too large, a provider without the caller context, no context at all, a request never handed on (#864: `not_sent`). This gateway knows
        // nothing ran, so the use is given back without trusting any provider.
        // With no `[tls]` any member can make up a provider's word that it was full, so there it gives nothing back.
        Err(GatewayDispatchError::Busy) if ctx.tls.get().is_none() => return None,
        Err(e) if e.refused_before_sending() => e.reason().to_string(),
        Err(_) => return None,
    };
    release_unspent_grant_claim(ctx, preflight).await.then_some(reason)
}

/// Give back the grant use `preflight` claimed, for a call this node knows did not run: **the signed release over this door's own
/// marker** (critique plan row CR2 — a tombstone before it, which now reads used), then the release in this node's
/// journal, then the in-memory claim. `false` when the permit claimed none, or when the release did not take — the
/// key no longer held this door's marker, the release lost to a newer value, or the journal refused it — and the
/// grant stays spent, the journal still showing the use (`grant_use::release_use`), the in-memory claim left as it is:
/// it may be a later presentation's. **Once per permit**, for its one dispatch. The caller
/// decides that nothing ran: [`release_grant_claim_after`] from the provider's answer or its own refusal to dispatch,
/// the provider's registration from its own refusal before any handler (`call_mandate_not_established`), which
/// trusts no reply. **Honoured at this node's door only**: every other door of the class reads the release as used
/// (`grant_use`), so the retry must come back here.
#[cfg(all(feature = "gateway", feature = "tls"))]
pub(crate) async fn release_unspent_grant_claim(ctx: &Arc<TaskCtx>, preflight: &Preflight) -> bool {
    let Preflight::Proceed { grant_claim: Some(c), .. } = preflight else { return false };
    let Some(authority) = ctx.execution_authority.get() else { return false };
    let released = super::super::grant_use::release_use(ctx, &c.marker, &c.use_id).await;
    // The in-memory claim goes only with this permit's own use (deprecations §181): when the release did not take — the
    // marker is no longer this use's, a newer presentation having claimed after an earlier release, or the write or
    // journal refused — the claim may be another presentation's now, and the grant stays spent at this door.
    if released {
        authority.release_grant_use(&c.holder, &c.scope, &c.term, &c.point);
    }
    released
}

/// The MCP tool-call route, as it is named in every piece of evidence it produces.
#[cfg(all(feature = "gateway", feature = "tls"))]
pub(crate) const ENFORCEMENT_POINT_MCP: &str = "gateway:mcp/tools/call";

/// What the gateway's action preflight decided for a route a **companion** mounts
/// (`with_http_routes`) — [`GossipAgent::gateway_preflight`](crate::GossipAgent::gateway_preflight)'s answer, carried
/// back to [`GossipAgent::gateway_record_execution`](crate::GossipAgent::gateway_record_execution) once the dispatch
/// has happened.
///
/// Opaque on purpose: it exists so a companion's door runs the same preflight `/mcp`, `/a2a` and
/// `/gateway/llm/call` run — evaluator, mandate assessment, evidence record — without the
/// evaluator types, which are only built with `tls`. Without `tls` every preflight is inert.
pub struct GatewayPreflight {
    #[cfg(feature = "tls")]
    inner: Preflight,
}

/// A preflight refusal in the shape every gateway door answers with: the JSON-RPC code, the
/// machine-readable reason, the sentence, and the `data` object (`reason`, `policy_revision`,
/// `checked`, …).
#[derive(Clone, Debug)]
pub struct GatewayRefusal {
    /// The JSON-RPC error code (`-32030` for a denial, …), as `/mcp` sends it.
    pub code: i32,
    /// `action_denied`, `not_established`, `evidence_not_recorded`, … — never prose.
    pub reason: String,
    /// The refusal as a sentence.
    pub message: String,
    /// The `error.data` object `/mcp` and `/a2a` send.
    pub data: serde_json::Value,
}

impl GatewayPreflight {
    /// `Some` when the dispatch must not happen. `None`: proceed (permitted, or no evaluator is
    /// attached), then report the outcome with
    /// [`GossipAgent::gateway_record_execution`](crate::GossipAgent::gateway_record_execution).
    pub fn refusal(&self) -> Option<GatewayRefusal> {
        #[cfg(feature = "tls")]
        if let Preflight::Refuse(r) = &self.inner {
            return Some(GatewayRefusal {
                code: r.json_rpc_code(),
                reason: r.reason().to_string(),
                message: r.to_string(),
                data: r.error_data(),
            });
        }
        None
    }

    /// `true` when no evaluator is attached (or none can be in this build): nothing was decided
    /// and nothing will be recorded. A door whose guarantee needs a decision — `mycelium-reason`'s
    /// classifying router (post-360 row R, round-2 review A) — refuses on it rather than dispatch.
    /// Deprecated in 2.33.0 as unreferenced, with the promise to undeprecate it once used; used now.
    pub fn is_inert(&self) -> bool {
        #[cfg(feature = "tls")]
        return matches!(self.inner, Preflight::Inert);
        #[cfg(not(feature = "tls"))]
        true
    }
}

impl crate::GossipAgent {
    /// **May this gateway send a client's call to `node` now?** (#802.) A provider promises that it enforces the
    /// gateway caller context by publishing its `sys/caller-context/{node}` marker; a gateway sends only to a provider
    /// whose promise it holds. Gossip can deliver a provider's advertisement before its marker, so a companion door that
    /// chooses among providers for [`ServiceHandle::rpc_call_as`](crate::ServiceHandle::rpc_call_as) passes over one
    /// this answers `false` for, as the node's own doors do, and answers its own "no provider" when none is left —
    /// rather than send and be refused `provider_without_caller_context` (-32021). `true` for this node.
    pub fn gateway_sends_to(&self, node: &crate::NodeId) -> bool {
        crate::agent::gateway_caller::gateway_sends_to(&self.task_ctx, node)
    }

    /// Count one provider a companion door passed over because [`gateway_sends_to`](Self::gateway_sends_to) answered
    /// `false` (#802's review, M1): on `/stats` under `providers_passed_over_unpromised.companion`, beside the node's
    /// own doors, so a provider hidden by a missing or tombstoned marker is visible to an operator.
    pub fn gateway_note_passed_over(&self) {
        self.task_ctx.passed_over.note(crate::agent::gateway_caller::PassedOverDoor::Companion, 1);
    }

    /// The action preflight a gateway door runs **between the auth layer and the dispatch**, for a
    /// route a companion mounts. The same function `/mcp`, `/a2a` and `/gateway/llm/call` call:
    /// inert unless an evaluator is attached (`with_action_evaluator`); with one, the envelope is
    /// built from `caller` (the auth layer's principal and granted scopes, never the request body),
    /// `operation` (`llm.invoke`, …), `resource` (`prompt:llm/{model}@{provider}`, …) and the
    /// `arguments` the policy declared, a presented mandate (`params._meta.mandate`) is assessed,
    /// and the decision is recorded under `enforcement_point` (name your route:
    /// `gateway:reason/route`). A refusal is answered to the client and nothing is dispatched; a
    /// permit is followed by the dispatch (`ServiceHandle::rpc_call_as`) and then
    /// [`gateway_record_execution`](Self::gateway_record_execution).
    ///
    /// A companion door that dispatches a protected kind without this walks around the evaluator
    /// — the enforcement point that can be bypassed by choosing a different door is not one.
    #[allow(clippy::too_many_arguments)]
    pub async fn gateway_preflight(
        &self,
        caller: Option<&ResolvedPrincipal>,
        operation: &str,
        resource: &str,
        arguments: &serde_json::Value,
        params: &serde_json::Value,
        enforcement_point: &str,
    ) -> GatewayPreflight {
        #[cfg(feature = "tls")]
        {
            GatewayPreflight {
                inner: ae_preflight(&self.task_ctx, caller, operation, resource, arguments, params, enforcement_point).await,
            }
        }
        #[cfg(not(feature = "tls"))]
        {
            let _ = (caller, operation, resource, arguments, params, enforcement_point);
            GatewayPreflight {}
        }
    }

    /// [`gateway_preflight`](Self::gateway_preflight) for a door that **routes** (post-360 row R):
    /// `route` names the destination this decision is about — its name and [`Locality`](crate::Locality)
    /// — the request's [`DataClass`](crate::DataClass) when the door classifies, and the destinations
    /// already refused for this call. The evaluator sees the destination and the class in the
    /// envelope; the evidence record carries all of it. A router calls this once per candidate, in its
    /// own order, and dispatches to the first the policy permits — so a classified request reaches a
    /// permitted model when one exists and is refused, naming why, when none does.
    ///
    /// What the door puts here is what it **established**, never what the request body says: the
    /// locality from the provider's own declaration, the class from the door's classification (a
    /// client may raise a class its credential carries, never lower it). Inert, like
    /// `gateway_preflight`, unless an evaluator is attached.
    #[allow(clippy::too_many_arguments)]
    pub async fn gateway_preflight_routed(
        &self,
        caller: Option<&ResolvedPrincipal>,
        operation: &str,
        resource: &str,
        arguments: &serde_json::Value,
        params: &serde_json::Value,
        enforcement_point: &str,
        route: &crate::agent::route_facts::RouteFacts,
    ) -> GatewayPreflight {
        #[cfg(feature = "tls")]
        {
            GatewayPreflight {
                inner: ae_preflight_routed(
                    &self.task_ctx,
                    caller,
                    operation,
                    resource,
                    arguments,
                    params,
                    enforcement_point,
                    Some(route),
                )
                .await,
            }
        }
        #[cfg(not(feature = "tls"))]
        {
            let _ = (caller, operation, resource, arguments, params, enforcement_point, route);
            GatewayPreflight {}
        }
    }

    /// Record what became of a dispatch [`gateway_preflight`](Self::gateway_preflight) permitted:
    /// a reply is `completed` (or `failed`, when it is a JSON object with an `error`), a refusal
    /// before sending is `none`, a timeout or transport error is `unknown` — never a negative.
    /// Nothing is recorded for an inert or refused preflight. A grant's use the preflight claimed is
    /// given back when the dispatch is the gateway's own refusal before sending (an exchange that yielded
    /// no token, a provider without the caller context, `not_sent`, …), as at `/mcp` and `/a2a`; a reply,
    /// a timeout or any other error leaves it spent.
    ///
    /// **Call it once per preflight, for that preflight's single dispatch.** A router that tries several
    /// providers runs a preflight per attempt and records each against its own. A second record of one
    /// preflight writes a second execution record; its give-back finds the use no longer this preflight's
    /// once another presentation has claimed it, and leaves that claim alone.
    pub async fn gateway_record_execution(
        &self,
        preflight: &GatewayPreflight,
        dispatched: &Result<Bytes, GatewayDispatchError>,
    ) {
        #[cfg(feature = "tls")]
        {
            // The gateway's own refusal before it sent anything gives back a grant's use the preflight claimed, as at
            // `/a2a` (deprecations §181): a reply is the companion's provider's bytes, which the node did not author,
            // so only an `Err` releases.
            if dispatched.is_err()
                && let Some(reason) = release_grant_claim_after(&self.task_ctx, &preflight.inner, dispatched).await
            {
                tracing::debug!(reason, "refused before sending: the grant's use at this companion door is released");
            }
            ae_record_execution(&self.task_ctx, &preflight.inner, observed_of_reply(dispatched)).await;
        }
        #[cfg(not(feature = "tls"))]
        {
            let _ = (preflight, dispatched);
        }
    }
}

/// The two LLM doors — the ones `refuse_protected_kind` sends `llm.invoke` to.
#[cfg(all(feature = "gateway", feature = "tls", feature = "llm"))]
pub(crate) const ENFORCEMENT_POINT_LLM_CALL: &str = "gateway:llm/call";
#[cfg(all(feature = "gateway", feature = "tls", feature = "llm"))]
pub(crate) const ENFORCEMENT_POINT_LLM_STREAM: &str = "gateway:llm/stream";

/// The A2A route. Gated on `a2a` as well: it is referenced only from that module, and an item
/// alive in a build that never uses it is the feature-gated dead-code trap CI checks for.
#[cfg(all(feature = "gateway", feature = "tls", feature = "a2a"))]
pub(crate) const ENFORCEMENT_POINT_A2A: &str = "gateway:a2a";

/// The outbound federated-call route (item 2 row 11). Named separately from `gateway:a2a` because
/// it *is* a different point: `/a2a` is where a partner's call arrives, this is where ours leaves.
/// An operator reading evidence has to be able to tell the two directions apart.
#[cfg(all(feature = "gateway", feature = "tls"))]
pub(crate) const ENFORCEMENT_POINT_FEDERATION: &str = "gateway:federation/call";

/// Assemble an [`ActionEnvelope`](super::action_evaluator::ActionEnvelope) from facts this
/// gateway verified and run the evaluator over it. `Some(refusal)` means do not dispatch.
///
/// Identity note: `operation_id` is a **correlation** identity, not authority, so a client may
/// supply it (`params._meta.operation_id`) to make its own retries idempotent downstream — item 1's
/// rule. Everything that *is* authority — the actor, the granted scopes — comes from the auth layer
/// and never from the request body (item 7). The `attempt_id` is minted per dispatch here.
#[cfg(all(feature = "gateway", feature = "tls"))]
pub(crate) async fn ae_preflight(
    ctx: &Arc<TaskCtx>,
    caller: Option<&ResolvedPrincipal>,
    operation: &str,
    resource: &str,
    arguments: &serde_json::Value,
    params: &serde_json::Value,
    enforcement_point: &str,
) -> Preflight {
    ae_preflight_routed(ctx, caller, operation, resource, arguments, params, enforcement_point, None).await
}

/// [`ae_preflight`] for a **routing** door (post-360 row R): `route` is what the door established
/// about the destination it is deciding on and the request's data class. Both enter the envelope, so
/// the evaluator decides on them; all of it, the destinations already refused for this call
/// included, enters the evidence record. `None` is [`ae_preflight`] exactly. A routed call takes part in
/// fleet counting (row K2) as any other: it is decided by [`ae_decide`] and settled by [`Settling::finish`].
#[cfg(all(feature = "gateway", feature = "tls"))]
#[allow(clippy::too_many_arguments)]
pub(crate) async fn ae_preflight_routed(
    ctx: &Arc<TaskCtx>,
    caller: Option<&ResolvedPrincipal>,
    operation: &str,
    resource: &str,
    arguments: &serde_json::Value,
    params: &serde_json::Value,
    enforcement_point: &str,
    route: Option<&crate::agent::route_facts::RouteFacts>,
) -> Preflight {
    match ae_decide(ctx, caller, operation, resource, arguments, params, enforcement_point, route).await {
        Decided::Done(p) => p,
        Decided::Settle(s) => s.finish().await,
    }
}

/// What [`ae_decide`] came to: a preflight already complete, or a decision still to be **settled** — its seat claims
/// and its record (post-360 row K2). [`Settling::will_claim`] says whether settling may wait on a consensus round,
/// so an enforcement point that must not stall — a provider's serve loop — can settle it beside its loop instead.
#[cfg(all(feature = "gateway", feature = "tls"))]
pub(crate) enum Decided {
    /// Complete: nothing is left to settle.
    Done(Preflight),
    /// Decided, the per-actor gate released; the claims and the record are still to come.
    Settle(Box<Settling>),
}

/// A decision whose seat claims and record are still to come (see [`Decided`]). Owns everything it needs, so it can
/// be settled on another task.
#[cfg(all(feature = "gateway", feature = "tls"))]
pub(crate) struct Settling {
    ctx: Arc<TaskCtx>,
    envelope: super::action_evaluator::ActionEnvelope,
    counters: Vec<super::action_evaluator::FleetCounter>,
    outcome: Result<Option<super::action_evaluator::Decision>, super::action_evaluator::PreflightRefusal>,
    history: Option<super::action_evaluator::History>,
    admitted: bool,
    point: String,
    enforcement_point: String,
    /// Row R: what a routing door established about the destination, for the evidence record.
    route: Option<crate::agent::route_facts::RouteFacts>,
    /// Adopter-surface Y11: what the exposure gate would have done on the shadow rung, kept for a refusal a door admits.
    exposure_shadow: Option<String>,
    /// Adopter-surface Y11: a take, claim or emit door on the shadow rung admits what the evaluator refused, recording
    /// the refusal and that it was admitted ([`Settling::admit_in_shadow`]).
    shadow_admit: bool,
    /// Identity-and-lifecycle I3 (#754's review, finding 4): a signed grant decision as presented, for the record's
    /// `signed_decision`. Handed over by the grant decision routes in a typed argument, never read from `params`.
    signed_decision: Option<serde_json::Value>,
    /// The bearer that presented a signed decision, whose refusals these are; `None` where the actor sent the request itself.
    relay: Option<String>,
    /// The presented mandate's own window end, when one was assessed: a grant's use is kept at this door at least
    /// that long (identity-and-lifecycle I4's collector; #794's round-2 review, C2).
    mandate_until_ms: Option<u64>,
    /// A grant's use **this same call** already claimed at an earlier decision of the same door class (the overlay's
    /// reliable emit decides its own door and then the kind's door, deprecations §181): a grant this decision would
    /// claim under the same holder, scope, term and point is not claimed again — one marker, one release, owned by the
    /// earlier decision ([`Settling::reuse_claim`]). It fires only when both decisions establish the grant, so decide the
    /// same operation and resource (possession binds both); the overlay's two do not.
    held_claim: Option<GrantClaim>,
}

/// Test hook: the per-actor history admission refused at these nodes, as if the history changed on every try — the
/// retry-exhausted path a decision can end in after the exposure gate was applied (Y5, #701's confirmation round).
#[cfg(all(test, feature = "gateway", feature = "tls"))]
pub(crate) static TEST_HISTORY_REFUSES_ADMIT: std::sync::LazyLock<papaya::HashSet<String>> = std::sync::LazyLock::new(papaya::HashSet::new);

/// Apply the exposure gate (adopter-surface Y5) to the evaluator's outcome. Only a permit is touched (and the caller counts
/// the gate only when the evaluator permitted, once, so a call the policy refused is never one exposure held): a hold denies it naming the threshold, unknown
/// coverage on an enforcing rung makes it not established, and in shadow the permit stands with what an enforcing rung
/// would have done added to what it checked — for the evidence record.
#[cfg(all(feature = "gateway", feature = "tls"))]
fn apply_exposure(
    outcome: Result<Option<super::action_evaluator::Decision>, super::action_evaluator::PreflightRefusal>,
    gate: &crate::agent::exposure::Gate,
) -> Result<Option<super::action_evaluator::Decision>, super::action_evaluator::PreflightRefusal> {
    use crate::agent::exposure::Gate;
    use super::action_evaluator as ae;
    let Ok(Some(d)) = outcome else { return outcome };
    match gate {
        Gate::Untouched | Gate::Exempt(_) | Gate::Independent | Gate::Clear => Ok(Some(d)),
        Gate::ShadowWouldHold(note) | Gate::ShadowWouldNotEstablish(note) => Ok(Some(d.checking([format!("exposure: {note}")]))),
        Gate::Hold(why) => Err(ae::PreflightRefusal::Denied(
            ae::Decision { verdict: ae::Verdict::Deny, reason: why.clone(), ..d }.checking(["exposure"]),
        )),
        Gate::NotEstablished(why) => Err(ae::PreflightRefusal::NotEstablished(
            ae::Decision { verdict: ae::Verdict::Indeterminate, reason: format!("exposure: {why}"), ..d }.checking(["exposure"]),
        )),
    }
}

/// [`ae_preflight`] for a take, claim or emit door (adopter-surface Y11): `shadow` — the profile does not enforce —
/// admits what the evaluator refuses, recorded ([`Settling::admit_in_shadow`]). A refusal decided before settling (a
/// malformed `_meta`, a panicking evaluator) is still a refusal: the request was not one the door could act on.
#[cfg(all(feature = "gateway", feature = "tls"))]
#[allow(clippy::too_many_arguments)]
pub(crate) async fn ae_preflight_door(
    ctx: &Arc<TaskCtx>,
    caller: Option<&ResolvedPrincipal>,
    operation: &str,
    resource: &str,
    params: &serde_json::Value,
    enforcement_point: &str,
    shadow: bool,
    held: Option<&GrantClaim>,
) -> Preflight {
    match ae_decide(ctx, caller, operation, resource, &serde_json::json!({}), params, enforcement_point, None).await {
        Decided::Done(p) => p,
        Decided::Settle(mut s) => {
            if shadow {
                s.admit_in_shadow();
            }
            s.reuse_claim(held);
            s.finish().await
        }
    }
}

/// [`ae_preflight`] for **the grant decision routes** (`gateway:grants/issue`), and for nothing else: `verified` is
/// the signed decision those routes verified — its evidence, and which key signed with what grade (identity-and-
/// lifecycle I7). It is a typed argument only `http/grants.rs` can build
/// ([`VerifiedDecision`](super::grants::VerifiedDecision)), so the envelope's `signed_with` and the evidence record's
/// `signed_decision` never come from a request's `params`: a companion door that names its own enforcement point
/// `gateway:grants/issue` and passes a client's `_meta.signed_decision` gets neither (#810's review, finding 5).
#[cfg(all(feature = "gateway", feature = "tls"))]
pub(crate) async fn ae_preflight_grant_decision(
    ctx: &Arc<TaskCtx>,
    caller: Option<&ResolvedPrincipal>,
    operation: &str,
    resource: &str,
    arguments: &serde_json::Value,
    verified: Option<super::grants::VerifiedDecision>,
) -> Preflight {
    match ae_decide_verified(ctx, caller, operation, resource, arguments, &serde_json::json!({}), super::grants::ENFORCEMENT_POINT_GRANT_ISSUE, None, verified).await {
        Decided::Done(p) => p,
        Decided::Settle(s) => s.finish().await,
    }
}

/// The decision half of [`ae_preflight`], from the real envelope: everything up to and including the release of the
/// per-actor history gate. What is left — seat claims and the record — is a [`Settling`].
#[cfg(all(feature = "gateway", feature = "tls"))]
#[allow(clippy::too_many_arguments)]
pub(crate) async fn ae_decide(
    ctx: &Arc<TaskCtx>,
    caller: Option<&ResolvedPrincipal>,
    operation: &str,
    resource: &str,
    arguments: &serde_json::Value,
    params: &serde_json::Value,
    enforcement_point: &str,
    route: Option<&crate::agent::route_facts::RouteFacts>,
) -> Decided {
    ae_decide_verified(ctx, caller, operation, resource, arguments, params, enforcement_point, route, None).await
}

/// [`ae_decide`], with the signed grant decision the grant routes verified (`None` from every other door).
#[cfg(all(feature = "gateway", feature = "tls"))]
#[allow(clippy::too_many_arguments)]
async fn ae_decide_verified(
    ctx: &Arc<TaskCtx>,
    caller: Option<&ResolvedPrincipal>,
    operation: &str,
    resource: &str,
    arguments: &serde_json::Value,
    params: &serde_json::Value,
    enforcement_point: &str,
    route: Option<&crate::agent::route_facts::RouteFacts>,
    verified: Option<super::grants::VerifiedDecision>,
) -> Decided {
    let (verified_evidence, verified_signed_with, relay) = match verified.map(super::grants::VerifiedDecision::into_parts) {
        Some((evidence, signed_with, relay)) => (Some(evidence), Some(signed_with), Some(relay)),
        None => (None, None, None),
    };
    use super::action_evaluator as ae;
    // Adopter-surface X4: the request's causal fields, read from its own payload (`params._meta`, beside
    // `operation_id` and `mandate`) and nowhere else. Checked before the evaluator question so a malformed field is
    // refused at every door, an inert gateway's included — never corrected, never dropped.
    let causal = match crate::agent::causal::causal_fields(params) {
        Ok(c) => c,
        Err(e) => {
            #[cfg(feature = "metrics")]
            metrics::counter!("mycelium_ae_preflight_refusals_total", "reason" => "request_malformed").increment(1);
            return Decided::Done(Preflight::Refuse(ae::PreflightRefusal::Malformed(ae::Decision::indeterminate(e.to_string(), ""))));
        }
    };
    let Some(evaluator) = ctx.action_evaluator.get() else { return Decided::Done(Preflight::Inert) };

    // Both evaluator questions asked behind the unwind boundary (AE0 §3): a panicking adapter
    // cannot be used to build the envelope either.
    let Some((wanted, mapping, history_request)) = ae::evaluator_facts(evaluator, operation, resource) else {
        warn!(%operation, %resource, "AE preflight: evaluator panicked while reporting its facts");
        return Decided::Done(Preflight::Refuse(ae::PreflightRefusal::NotEstablished(
            ae::Decision::indeterminate("evaluator panicked while reporting its facts", ""),
        )));
    };

    // Only the argument names the policy declared cross into the envelope — and thence into the
    // evidence record. Everything else stays in the request (AE0 §5).
    let mut selected = serde_json::Map::new();
    if let Some(obj) = arguments.as_object() {
        for name in &wanted {
            if let Some(v) = obj.get(name) {
                selected.insert(name.clone(), v.clone());
            }
        }
    }

    let operation_id = params["_meta"]["operation_id"]
        .as_str()
        .map(str::to_owned)
        .unwrap_or_else(|| format!("gw:{}/{:016x}", ctx.node_id, fastrand::u64(..)));
    let attempt_id = format!("{operation_id}/{:08x}", fastrand::u32(..));
    let (actor, scopes) = match caller {
        Some(c) => (c.principal.clone(), c.scopes.clone()),
        None => (gateway_caller::PRINCIPAL_ANONYMOUS.to_string(), Vec::new()),
    };
    // Canonical arguments: RFC 8785 (JCS) since identity-and-lifecycle I3 (§9 O1), the form Rust, Python and
    // TypeScript reproduce byte for byte. A presented mandate was also tried against the pre-I3 form for I3's window;
    // since §9 O5 it is not (`deprecations.md` §241).
    // `decision_now_ms`, not `current()`: this value decides whether a mandate has expired and
    // whether a checkpoint is stale. `current()` never reads the wall clock, so on a node whose
    // gossip has gone quiet — the partition case — it freezes and both checks fail OPEN.
    let now_ms = ctx.hlc.decision_now_ms();
    let arguments_digest = super::gateway_authority::arguments_digest(arguments);

    // Boundary H A1: with an execution authority attached, a presented grant
    // (`params._meta.mandate`) becomes a real mandate finding for this call — checked against the
    // **authenticated** caller, P2's grant checks and A1's execution gate — instead of `None`.
    let assessment = match ctx.execution_authority.get() {
        Some(authority) => {
            let assess = |presented: Option<&super::gateway_authority::PresentedMandate>| {
                let fleet = super::super::fleet_of(ctx);
                authority.assess_arguments(&actor, operation, resource, arguments, presented, now_ms, fleet, &super::gateway_member_keys(ctx))
            };
            match super::gateway_authority::Presented::read(params, &actor) {
                super::gateway_authority::Presented::None => assess(None),
                super::gateway_authority::Presented::Unread(finding) => finding,
                super::gateway_authority::Presented::Mandate(p) => {
                    // A presented grant's checkpoint, from the KV, before it is assessed (adopter-surface X3, second PR).
                    super::gateway_authority::feed_grant_checkpoint(ctx, authority, &p.grant.mandate, now_ms);
                    super::gateway_authority::unless_barred(ctx, &p.grant.mandate, assess(Some(&p)))
                }
            }
        }
        None => super::gateway_authority::Assessment { binding: None, valid_until_ms: None },
    };
    // The mandate's own window: a door keeps its use of a grant at least this long (#794's round-2 review, C2).
    let mandate_until_ms = assessment.valid_until_ms;
    // A1 rule 3: the envelope can never outlive the mandate it acts under.
    let not_after_ms = match assessment.valid_until_ms {
        Some(until) => now_ms.saturating_add(60_000).min(until),
        None => now_ms.saturating_add(60_000),
    };

    let envelope = ae::ActionEnvelope {
        operation_id,
        attempt_id,
        actor,
        via: ctx.node_id.clone(),
        scopes,
        operation: operation.to_string(),
        resource: resource.to_string(),
        arguments_digest,
        selected_arguments: selected,
        mapping,
        // The expected policy revision comes from the deployment report an operator filed, via
        // `GossipAgent::set_deployed_policy_revision` (AE0 §6). Unset, the seam has no second
        // opinion and the stale-policy check does not fire — which is why leaving it unset means a
        // gateway running a superseded policy cannot be detected.
        expected_policy_revision: ctx.deployed_policy_revision.load_full().map(|r| (*r).clone()),
        issued_at_ms: now_ms,
        not_after_ms,
        // AE1 + Boundary H A1: `None` when no execution authority is attached or no grant was
        // presented — *claims none*, which a rule requiring a mandate reads as **authority not
        // established** (`Indeterminate`), never a denial. With an authority, the finding above.
        mandate: assessment.binding,
        // Row R: established by the routing door, never read from the request body.
        destination: route.map(|r| r.destination.clone()),
        data_class: route.and_then(|r| r.data_class.clone()),
        // X4: from the request's own payload, above.
        correlation: causal.correlation,
        parent: causal.parent,
        // I7: which key signed the decision and its grade, as the grant decision routes established them
        // (`grant_decision::verify`) and handed over in a typed argument only they can build — never read from
        // `params`, which a door passes through from its client. An unsigned decision carries none.
        signed_with: verified_signed_with,
    };

    // Decide, then record, *then* dispatch. Both outcomes are sealed: a permit with no record of
    // why is precisely the gap this slice exists to close, so recording only refusals would leave
    // the interesting half invisible — and an evidence stream that omits its permits cannot support
    // any statement about what an agent was allowed to do.
    // Post-360 row K: an evaluator that asks for the actor's history gets this point's — or is told none could
    // be established. A permit decided on a view is counted into the history only if the history is still the
    // one it was decided on, so concurrent calls by one actor cannot both slip under a limit; otherwise decide
    // again on a fresh view (twice), then refuse as not established.
    //
    // Row K2: the fleet counters the evaluator names for this envelope are read into the view beside it, and a
    // permit claims a seat in each consensus counter before it is admitted.
    let counters = match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| evaluator.fleet_counters(&envelope))) {
        Ok(c) => c,
        Err(_) => {
            warn!(%operation, %resource, "AE preflight: evaluator panicked while naming its fleet counters");
            return Decided::Done(Preflight::Refuse(ae::PreflightRefusal::NotEstablished(ae::Decision::indeterminate(
                "evaluator panicked while naming its fleet counters",
                envelope.expected_policy_revision.clone().unwrap_or_default(),
            ))));
        }
    };
    // Adopter-surface Y5: the causal exposure policy, read here — before the per-actor history gate, so the source's
    // records are read under no other lock — and applied to the evaluator's permit below, before it is admitted into
    // the history or claims a seat. This is the gateway's decision, not the shared seam: a compensation the reconciler
    // asks `preflight` for never reaches it.
    let exposure = crate::agent::exposure::exposure_gate(
        ctx, &envelope.actor, operation, resource, envelope.parent.as_deref(), envelope.correlation.as_deref(), now_ms,
    );
    // A fleet counter is history too: an evaluator naming one gets a view even if it asked for no window of its own.
    let history_request = history_request.or_else(|| {
        counters.iter().map(|c| c.window_ms).max().map(|window_ms| ae::HistoryRequest { window_ms, max_entries: 0 })
    });
    let history_index = ctx.history_index.get();
    let point = super::evidence_journal::point_of(enforcement_point);
    if let (Some(_), Some(index)) = (history_request, history_index) {
        index.start_loading(now_ms); // a no-op once started; normally started when the evaluator was attached
    }
    // One actor's decisions on its history, one after another: the view, the evaluator and the count are one step.
    let _gate = match (history_request, history_index) {
        (Some(_), Some(index)) => Some(index.gate(&envelope.actor).lock().await),
        _ => None,
    };
    // The clock the history is read at is read *under* the gate: a call that read its clock before another
    // decided would otherwise count from an earlier instant than the permits admitted meanwhile.
    let history_now = ctx.hlc.decision_now_ms().max(now_ms);
    let mut tries = 0;
    // Y5: whether the final decision is the evaluator's permit with the exposure gate applied — the gate is counted
    // once, for it; a decision that ends refused for another reason after the history retries counts nothing.
    let mut evaluator_permitted;
    let (outcome, history, admitted) = loop {
        let (history, version) = match (history_request, history_index) {
            (None, _) => (None, None),
            (Some(request), Some(index)) => {
                let (mut h, v) = index.view(&point, &envelope.actor, request, history_now);
                if let ae::History::View(view) = &mut h {
                    view.fleet = super::fleet_history::establish(ctx, &counters, &point, &envelope.actor, history_now);
                }
                (Some(h), Some(v))
            }
            (Some(_), None) => (
                Some(ae::History::Unavailable(
                    "no evidence journal is attached, so this enforcement point keeps no history".into(),
                )),
                None,
            ),
        };
        let outcome = ae::preflight_with_history(Some(evaluator), &envelope, history.as_ref(), history_now);
        // Adopter-surface X3: a grant binds the policy revision it was approved under; a permit decided under another
        // is refused **here, before it is admitted into the history or claims a seat** (#673's review, finding 2).
        let outcome = match outcome {
            Ok(Some(d)) => match envelope.mandate.as_ref().and_then(|b| b.bound_policy_revision.as_deref()) {
                Some(bound) if bound != d.policy_revision => Err(ae::PreflightRefusal::NotEstablished(
                    ae::Decision::indeterminate(
                        crate::mandate::MandateRefusal::BoundToOtherPolicy { bound: bound.to_string(), decided: d.policy_revision.clone() }.to_string(),
                        d.policy_revision.clone(),
                    )
                    .checking(["grant bound to its policy revision"]),
                )),
                _ => Ok(Some(d)),
            },
            other => other,
        };
        evaluator_permitted = matches!(outcome, Ok(Some(_)));
        let outcome = apply_exposure(outcome, &exposure);
        let (Ok(Some(_)), Some(index), Some(version)) = (&outcome, history_index, version) else {
            break (outcome, history, false);
        };
        let entry = ae::HistoryEntry {
            at_ms: history_now,
            attempt_id: envelope.attempt_id.clone(),
            operation: envelope.operation.clone(),
            resource: envelope.resource.clone(),
            decision: ae::DecisionKind::Permit,
            execution: ae::Execution::Attempted,
        };
        #[cfg(test)]
        let refuse_admit = TEST_HISTORY_REFUSES_ADMIT.pin().contains(&ctx.node_id.to_string());
        #[cfg(not(test))]
        let refuse_admit = false;
        if !refuse_admit && index.admit(&point, &envelope.actor, version, entry) {
            break (outcome, history, true);
        }
        tries += 1;
        if tries >= 3 {
            let refused = ae::Decision::indeterminate(
                "the actor's history kept changing while this decision was made on it",
                envelope.expected_policy_revision.clone().unwrap_or_default(),
            );
            // Y5 (#701's confirmation round, item 5): the final decision is this refusal, not the permit the
            // exposure gate was applied to — so the gate is not counted.
            evaluator_permitted = false;
            break (Err(ae::PreflightRefusal::NotEstablished(refused)), history, false);
        }
    };
    if evaluator_permitted {
        ctx.exposure_counters.record(&exposure);
    }
    // Row K2's tally: a permit admitted under a tally rule is published under the actor's gate (a KV read and
    // write), so two permits of one actor at this point do not lose each other's update.
    if let Ok(Some(_)) = &outcome {
        for counter in counters.iter().filter(|c| c.scope == ae::HistoryScope::FleetTally) {
            super::fleet_history::publish_permit(ctx, counter, &point, &envelope.actor, history_now);
        }
    }
    // Counted: the next decision on this actor's history may proceed — before any seat claim, which can wait on a
    // quorum for seconds and must hold up no other call on this stripe (#642's review, finding 1). The permit is
    // counted locally already, provisionally: a claim that fails takes it back.
    drop(_gate);
    Decided::Settle(Box::new(Settling {
        ctx: Arc::clone(ctx),
        envelope,
        counters,
        outcome,
        history,
        admitted,
        point,
        enforcement_point: enforcement_point.to_string(),
        route: route.cloned(),
        exposure_shadow: match &exposure {
            crate::agent::exposure::Gate::ShadowWouldHold(n) | crate::agent::exposure::Gate::ShadowWouldNotEstablish(n) => Some(n.clone()),
            _ => None,
        },
        shadow_admit: false,
        signed_decision: verified_evidence,
        relay,
        mandate_until_ms,
        held_claim: None,
    }))
}

/// Test hook: a pause, per node, after the evidence journal acknowledges a record and before the history observes it.
#[cfg(all(test, feature = "gateway", feature = "tls"))]
pub(crate) static TEST_RECORD_PAUSE_MS: std::sync::LazyLock<papaya::HashMap<String, u64>> =
    std::sync::LazyLock::new(papaya::HashMap::new);

/// Takes back a provisionally counted permit if the settling it belongs to is dropped before its decision is settled.
#[cfg(all(feature = "gateway", feature = "tls"))]
struct RetractOnDrop {
    armed: bool,
    ctx: Arc<TaskCtx>,
    point: String,
    actor: String,
    attempt: String,
}

#[cfg(all(feature = "gateway", feature = "tls"))]
impl Drop for RetractOnDrop {
    fn drop(&mut self) {
        if self.armed && let Some(index) = self.ctx.history_index.get() {
            index.retract(&self.point, &self.actor, &self.attempt);
        }
    }
}

#[cfg(all(feature = "gateway", feature = "tls"))]
impl Settling {
    /// **A take, claim or emit door on the shadow rung** (adopter-surface Y11, #708's review, finding 3): the evaluator's
    /// refusal is recorded as it was decided, with what the exposure gate would have done, and the door admits — the
    /// `observe` rung holds nothing. The record's execution is `attempted`, then the door's own outcome.
    pub(crate) fn admit_in_shadow(&mut self) {
        self.shadow_admit = true;
    }

    /// **A second decision for the same call** (deprecations §181): `held` is the grant use an earlier decision of this
    /// call claimed. A grant this decision establishes under the same holder, scope, term and point is admitted on that
    /// claim — neither read as used nor claimed again — and this decision owns no release of it.
    pub(crate) fn reuse_claim(&mut self, held: Option<&GrantClaim>) {
        self.held_claim = held.cloned();
    }

    /// Whether settling may wait on a consensus round: a permit relying on a fleet-consensus counter.
    pub(crate) fn will_claim(&self) -> bool {
        matches!(self.outcome, Ok(Some(_)))
            && self.counters.iter().any(|c| c.scope == super::action_evaluator::HistoryScope::FleetConsensus)
    }

    /// Claim the permit's seats and record the decision: the rest of [`ae_preflight`].
    pub(crate) async fn finish(self) -> Preflight {
        use super::action_evaluator as ae;
        let Settling { ctx, envelope, counters, mut outcome, history, admitted, point, enforcement_point, route, exposure_shadow, shadow_admit, signed_decision, relay, mandate_until_ms, held_claim } = self;
        let ctx = &ctx;
        let enforcement_point = enforcement_point.as_str();
        let (operation, resource) = (envelope.operation.clone(), envelope.resource.clone());
        let history_index = ctx.history_index.get();
        // Dropped before it is recorded — its serve loop abandoned it (#642's review, round 3, finding 4) — a permit
        // counted provisionally is taken back, as a refused one is.
        let mut provisional = RetractOnDrop {
            armed: admitted,
            ctx: Arc::clone(ctx),
            point: point.clone(),
            actor: envelope.actor.clone(),
            attempt: envelope.attempt_id.clone(),
        };

        // Row K2's check-then-act: a permit relying on a consensus counter holds a seat before it is admitted — the
        // seat, not the evaluator's reading of the counter, is what bounds the fleet, and consensus serialises the
        // seat's contenders, so no local gate is needed across the claim. A claim that fails takes the permit back:
        // every seat held is a denial; an undecidable or too-late claim is not established.
        let mut seats = Vec::new();
        // The decisions behind the seats, with their windows: released a window after this permit is admitted (M1).
        let mut to_release = Vec::new();
        if let Ok(Some(permit)) = &outcome {
            let mut refused = None;
            for counter in counters.iter().filter(|c| c.scope == ae::HistoryScope::FleetConsensus) {
                let scope = counter.scope.label();
                let line = format!("history scope={scope} counter={} limit={} window_ms={}", counter.key, counter.count, counter.window_ms);
                match super::fleet_history::claim_seat(ctx, counter, &point, &envelope.actor, &envelope.attempt_id).await {
                    super::fleet_history::Claim::Seat(seat, env) => {
                        to_release.push((seat.slot.clone(), env, counter.window_ms));
                        seats.push(seat);
                    }
                    super::fleet_history::Claim::Full => {
                        refused = Some(ae::PreflightRefusal::Denied(
                            ae::Decision::deny(
                                format!(
                                    "the allowance permits at most {} in {} ms and every seat of the fleet-wide counter \
                                     is held (scope {scope})",
                                    counter.count, counter.window_ms
                                ),
                                permit.policy_revision.clone(),
                            )
                            .checking([line, format!("seat claim: all {} seats held", counter.count)]),
                        ));
                        break;
                    }
                    super::fleet_history::Claim::NotEstablished(why) => {
                        refused = Some(ae::PreflightRefusal::NotEstablished(
                            ae::Decision::indeterminate(
                                format!("the fleet-wide count at scope {scope} could not be claimed, so the limit is not established"),
                                permit.policy_revision.clone(),
                            )
                            .checking([line])
                            .with_errors([format!("seat claim not established at scope {scope}: {why}")]),
                        ));
                        break;
                    }
                }
            }
            if let Some(refusal) = refused {
                if admitted && let Some(index) = history_index {
                    index.retract(&point, &envelope.actor, &envelope.attempt_id);
                }
                outcome = Err(refusal);
            }
        }
        // Adopter-surface X3 (second PR): a grant admits **one call at each door**. Claimed here — once per call,
        // after the permit's history and seats and before its record — not inside the history loop, whose retry would
        // meet its own marker (#678's review, finding 2). Critique plan row CR2: the use is read from this node's own
        // journal first, then from the marker key, where anything other than *never written* reads used
        // (`grant_use::reads_used`) — so a member's tombstone or overwrite re-arms nothing; the authority's map is
        // the atomic half (two concurrent presentations meet there). A used grant **denies**, naming the door, and
        // gives back the history permit; a grant admitted here is spent at this door whether or not the work
        // completes, as a nonce is — a refusal earlier in this settling (a full fleet counter) spends nothing.
        let grant_use = match (&outcome, &envelope.mandate, ctx.execution_authority.get()) {
            (Ok(Some(permit)), Some(b), Some(authority))
                if b.scope.starts_with(crate::mandate::grant::GRANT_SCOPE_PREFIX)
                    && b.state == ae::MandateState::Established
                    // Already claimed for this call by an earlier decision (`reuse_claim`): admitted on that claim.
                    && !held_claim.as_ref().is_some_and(|c| c.holder == b.holder.as_str() && c.scope == b.scope && c.term == b.term.as_str() && c.point == point) =>
            {
                let marker = format!("grant/{}/{}/used/{point}", super::gateway_authority::grant_holder_segment(b.holder.as_str()), b.term.as_str());
                let used = super::super::grant_use::reads_used(ctx, &marker)
                    || !authority.claim_grant_use(b.holder.as_str(), &b.scope, b.term.as_str(), &point, envelope.not_after_ms);
                Some((marker, used, permit.policy_revision.clone(), (b.holder.as_str().to_string(), b.scope.clone(), b.term.as_str().to_string())))
            }
            _ => None,
        };
        let mut claimed: Option<GrantClaim> = None;
        match grant_use {
            Some((_, true, policy_revision, _)) => {
                if admitted && let Some(index) = history_index {
                    index.retract(&point, &envelope.actor, &envelope.attempt_id);
                }
                outcome = Err(ae::PreflightRefusal::Denied(
                    ae::Decision::deny(crate::mandate::MandateRefusal::GrantUsed { door: point.clone() }.to_string(), policy_revision)
                        .checking(["grant used once at each door"]),
                ));
            }
            Some((marker, false, policy_revision, (holder, scope, term))) => {
                // The use is on this node's disk before the work runs, or the work does not run (external review
                // 2026-10-31, F2; D2) — in the journal, fsynced, then the signed marker in the KV. A use that cannot
                // be recorded ran nothing, so it is not spent: the claim is released, and a retry once the disk is
                // repaired runs once. A marker write that **lost to a newer value at the key** (CR2: the receipt's
                // `Superseded`) means something was written there that this door did not read — a tombstone or a
                // value at a later stamp — so the call is refused by name and the grant stays used at this door.
                let use_id = super::super::grant_use::new_use_id(ctx, &marker, &envelope.attempt_id);
                match super::super::grant_use::record_use(ctx, &marker, &use_id, mandate_until_ms.unwrap_or(envelope.not_after_ms)).await {
                    Err(reason) => {
                        if let Some(authority) = ctx.execution_authority.get() {
                            authority.release_grant_use(&holder, &scope, &term, &point);
                        }
                        if admitted && let Some(index) = history_index {
                            index.retract(&point, &envelope.actor, &envelope.attempt_id);
                        }
                        outcome = Err(ae::PreflightRefusal::Denied(
                            ae::Decision::deny(format!("grant use not recorded durably at {point}: {reason}"), policy_revision)
                                .checking(["grant use recorded durably before the work"]),
                        ));
                    }
                    Ok(super::super::grant_use::MarkerWrite::Superseded) => {
                        if admitted && let Some(index) = history_index {
                            index.retract(&point, &envelope.actor, &envelope.attempt_id);
                        }
                        outcome = Err(ae::PreflightRefusal::Denied(
                            ae::Decision::deny(
                                format!(
                                    "the grant's use marker at {point} was superseded by a newer value at its key, so the use is not established and the call does not run; the grant stays used at this door ({})",
                                    super::super::grant_use::GRANT_USE_SUPERSEDED
                                ),
                                policy_revision,
                            )
                            .checking(["grant use marker's write receipt: applied, not superseded"]),
                        ));
                    }
                    // The store applied nothing of the marker (its live-entry cap): a call admitted now would leave
                    // no marker at this node's key, so it does not run. The use stands in the journal and the claim is
                    // kept, as for a superseded write — the record reached the WAL and the gossip queue before the
                    // apply was refused.
                    Ok(super::super::grant_use::MarkerWrite::NotStored) => {
                        if admitted && let Some(index) = history_index {
                            index.retract(&point, &envelope.actor, &envelope.attempt_id);
                        }
                        outcome = Err(ae::PreflightRefusal::Denied(
                            ae::Decision::deny(
                                format!(
                                    "the grant's use marker at {point} was refused by this node's store (its live-entry cap is reached), so the use is not established where another door reads it and the call does not run; the grant stays used at this door ({})",
                                    super::super::grant_use::GRANT_USE_NOT_STORED
                                ),
                                policy_revision,
                            )
                            .checking(["grant use marker's write receipt: applied, not refused by the store"]),
                        ));
                    }
                    Ok(super::super::grant_use::MarkerWrite::Current) => claimed = Some(GrantClaim { holder, scope, term, point: point.clone(), marker, use_id }),
                }
            }
            None => {}
        }
        let (decision, execution) = match &outcome {
            Ok(Some(d)) => (d.clone(), ae::Execution::Attempted),
            // No evaluator — unreachable here, one was fetched above. Nothing decided, nothing to
            // record, nothing to refuse.
            Ok(None) => return Preflight::Inert,
            // Y11: a door on the shadow rung admits what the evaluator refused, and its record says so.
            Err(refusal) if shadow_admit => {
                let mut d = refusal.decision().clone();
                d.checked.push(format!("shadow — the {} is recorded and the door admits under the observe profile (adopter-surface Y11)", refusal.reason()));
                d.checked.extend(exposure_shadow.iter().map(|n| format!("exposure: {n}")));
                (d, ae::Execution::Attempted)
            }
            Err(refusal) => (refusal.decision().clone(), ae::Execution::None),
        };

        // Every decision, permits included — the refusal counter below has no denominator on its own,
        // so a denial *rate* is not computable from it and an alert on denial volume fires on traffic
        // growth. Labels are the evidence document's own vocabulary (`DecisionKind`/`MappingKind`), so
        // a reader never has to translate between a dashboard and a record. Both label sets are small
        // closed sets: nothing here is labelled by principal, operation or resource, whose value spaces
        // grow with traffic.
        #[cfg(feature = "metrics")]
        {
            let verdict = ae::DecisionKind::from(decision.verdict).label();
            let mapping = ae::MappingKind::from(envelope.mapping.status).label();
            metrics::counter!("mycelium_ae_decisions_total", "verdict" => verdict, "mapping" => mapping)
                .increment(1);
        }

        let mut evidence = ae::AeEvidence::for_decision(&envelope, &decision, execution, enforcement_point);
        evidence.signed_decision = signed_decision;
        if let Some(h) = &history {
            // The history this decision read, as a decision input: a replay finds the attempts in the journal. With
            // a fleet scope, the counters' state and coverage, and the seats the permit claimed (row K2).
            evidence = evidence.with_history(ae::HistoryInput::of(h).with_seats(seats));
        }
        if let Some(r) = route {
            // Row R: the class, the destination decided on and the destinations already refused.
            evidence = evidence.with_route(r);
        }
        // Disarmed **before** the record is awaited (#642's review, round 4, finding 3): once the record is handed to
        // the journal, an abort leaves its delivery unknown — the record may be on disk — so the permit stays counted
        // rather than being taken back from under a record that exists. The retractions below are the only ones.
        provisional.armed = false;
        // A door on the shadow rung admits what was refused: the action waits for this record as for a permit's.
        let recording = if outcome.is_err() && !shadow_admit { Recording::OfRefusal { presenter: relay.as_deref().unwrap_or(&envelope.actor) } } else { Recording::Awaited };
        let recorded = ae_record(ctx, &evidence, recording).await;
        let journal_sha256 = match recorded {
            Ok(hash) => hash,
            Err(e) => {
            // Not recorded, so not done: a permit counted into the history is taken back.
            if admitted && let Some(index) = history_index {
                index.retract(&point, &envelope.actor, &envelope.attempt_id);
            }
            warn!(actor = %envelope.actor, %operation, %resource,
                  "AE preflight: the decision could not be recorded, so the action is refused: {e}");
            #[cfg(feature = "metrics")]
            metrics::counter!("mycelium_ae_preflight_refusals_total", "reason" => "evidence_not_recorded")
                .increment(1);
            return Preflight::Refuse(ae::PreflightRefusal::NotRecorded(decision));
            }
        };

        match outcome {
            Ok(_) => {
                // Admitted: each seat is held for a window from now, then released (the lease is the crash fallback).
                for (slot, env, window_ms) in to_release {
                    super::fleet_history::release_after_window(ctx, slot, env, window_ms);
                }
                let mandate_established = envelope.mandate.as_ref().is_some_and(|b| b.state == ae::MandateState::Established);
                Preflight::Proceed { evidence: Box::new(evidence), journal_sha256, mandate_established, grant_claim: claimed, cancellable: decision.cancellable }
            }
            // The shadow rung observes: what it admits was refused, so no later re-assessment refuses it either. (The
            // provider has no shadow rung; this is a gateway door's.)
            Err(_) if shadow_admit => Preflight::Proceed { evidence: Box::new(evidence), journal_sha256, mandate_established: false, grant_claim: None, cancellable: false },
            Err(refusal) => {
                warn!(actor = %envelope.actor, %operation, %resource,
                      "AE preflight refused: {refusal}");
                #[cfg(feature = "metrics")]
                metrics::counter!("mycelium_ae_preflight_refusals_total", "reason" => refusal.reason()).increment(1);
                Preflight::Refuse(refusal)
            }
        }
    }
}

/// What this gateway **observed** of a dispatch, in §5's vocabulary.
///
/// The rule that matters is the last arm. A timeout — or any transport error — leaves the call's
/// fate genuinely open: the provider may have run it and failed to answer. Reporting `Failed` there
/// would claim knowledge nobody has, and a consumer reading `failed` will act on it. So the honest
/// answer is `Unknown`, which item 1 names `DeliveryUnknown` and which this project has as a hot
/// invariant: *a timeout is never a negative*.
///
/// The one case where "nothing ran" can be stated is a dispatch this gateway refused before sending.
#[cfg(all(feature = "gateway", feature = "tls"))]
pub(crate) fn observed_execution(
    dispatched: &Result<Bytes, GatewayDispatchError>,
) -> super::action_evaluator::Execution {
    use super::action_evaluator::Execution;
    match dispatched {
        Ok(_) => Execution::Completed,
        // The provider refused the call, and no effect ran; or it withdrew the call while it ran, and some or all of its work may have been done.
        Err(GatewayDispatchError::Refused(r)) => if r.may_have_run() { Execution::Unknown } else { Execution::Failed },
        Err(GatewayDispatchError::ProviderWithoutContext(_))
        | Err(GatewayDispatchError::ContextTooLarge)
        | Err(GatewayDispatchError::Exchange(_))
        | Err(GatewayDispatchError::CallNotDurable)
        | Err(GatewayDispatchError::StoreFull)
        | Err(GatewayDispatchError::CancelledBeforeSent)
        | Err(GatewayDispatchError::NotSent)
        | Err(GatewayDispatchError::Busy) => Execution::None,
        Err(_) => Execution::Unknown,
    }
}

/// [`observed_execution`], with the reply read at a door whose providers answer in a form of the node's (`/mcp`, the LLM
/// doors): an error is `Failed`, and `Unknown` where the call lost its authority while it ran (`cancelled`), as some or all of
/// its work may have been done.
#[cfg(all(feature = "gateway", feature = "tls"))]
pub(crate) fn observed_of_reply(dispatched: &Result<Bytes, GatewayDispatchError>) -> super::action_evaluator::Execution {
    use super::action_evaluator::Execution;
    let observed = observed_execution(dispatched);
    let Some(reply) = dispatched.as_ref().ok().filter(|reply| reply_reports_failure(reply)) else { return observed };
    let v: serde_json::Value = serde_json::from_slice(reply).unwrap_or_default();
    if v["error"]["data"]["reason"] == "cancelled" || v["data"]["reason"] == "cancelled" { Execution::Unknown } else { Execution::Failed }
}

/// Did the provider's JSON-RPC reply carry an error?
///
/// A reply that arrived is a *completed* RPC; whether the tool inside it succeeded is a different
/// question, and the consumer's `effect` reads `failed` from this. Unparseable bytes count as failed:
/// something answered, and it was not an answer.
#[cfg(all(feature = "gateway", feature = "tls"))]
pub(crate) fn reply_reports_failure(bytes: &[u8]) -> bool {
    serde_json::from_slice::<serde_json::Value>(bytes)
        .map(|v| v.get("error").is_some())
        .unwrap_or(true)
}

/// Record what became of a dispatch this gateway permitted (AE0 §5's execution record).
///
/// **Why this is not optional.** Without it every permitted call exports as `effect: unknown`, even
/// when this gateway watched the provider answer — so the evidence could say what an agent was
/// *allowed* to do and never what it *did*, which is most of what anyone wants to know.
///
/// The record is appended beside the decision, never over it: `operation_id`, `attempt_id` and the
/// principal are carried through unchanged so a consumer can correlate them, and the decision stands
/// exactly as written.
///
/// A failure to record here does **not** retract the dispatch — it already happened, and pretending
/// otherwise would be the one lie worse than silence. It is logged, and the reference record carries
/// the journal's own state.
#[cfg(all(feature = "gateway", feature = "tls"))]
pub(crate) async fn ae_record_execution(
    ctx: &Arc<TaskCtx>,
    preflight: &Preflight,
    execution: super::action_evaluator::Execution,
) {
    let Preflight::Proceed { evidence: decided, .. } = preflight else { return };
    if let Err(e) = ae_record(ctx, &decided.as_execution(execution), Recording::Awaited).await {
        // Whatever the outcome was has happened; the evidence for it has not. For `Execution::None` the outcome is
        // that nothing ran: the journal is left holding the permit's `Attempted` with no record saying otherwise.
        if execution == super::action_evaluator::Execution::None {
            warn!(
                operation_id = %decided.operation_id,
                attempt_id = %decided.attempt_id,
                "AE: nothing ran after this permit, and the record saying so could not be established \
                 (the journal holds the permit's `attempted` alone): {e}"
            );
        } else {
            warn!(
                operation_id = %decided.operation_id,
                attempt_id = %decided.attempt_id,
                "AE: the dispatch has happened, and its execution record could not be established: {e}"
            );
        }
    }
}

/// What waits for a record ([`ae_record`]).
#[cfg(all(feature = "gateway", feature = "tls"))]
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Recording<'a> {
    /// An action: a permit's record, or an execution's.
    Awaited,
    /// Nothing: a refusal's, of what `presenter` sent.
    OfRefusal { presenter: &'a str },
}

/// Record one AE decision: **journal first, then a reference into the chain** (AE0 §5).
///
/// The decision document goes to the node-local [journal](super::evidence_journal) — durable,
/// append-only, never gossiped. What is sealed into the tamper-evident chain is an
/// [`AeReference`](super::action_evaluator::AeReference): the verdict, the identities, the policy
/// revision, the catalogue id, and the journal record's **content hash**. Nothing else, because the
/// chain reaches every node and the evidence is not for every node.
///
/// `recording` says whether anything waits for the record. For a refusal nothing does ([`record_refusal_later`]): this returns at
/// once, and never `Err`.
///
/// `Err` means *refuse the dispatch*. Which failures refuse is the operator's
/// [`EvidenceProfile`](super::evidence_journal::EvidenceProfile): the strict profile gates the
/// effect on durable evidence, the lenient one proceeds and the reference record says it did. `Ok` carries
/// the record's content hash when the journal established it (X4: the `parent` of the work this decision starts).
#[cfg(all(feature = "gateway", feature = "tls"))]
pub(super) async fn ae_record(
    ctx: &Arc<TaskCtx>,
    evidence: &super::action_evaluator::AeEvidence,
    recording: Recording<'_>,
) -> Result<Option<String>, String> {
    use super::action_evaluator::{AeReference, EvidenceState};
    use super::evidence_journal::{EvidenceProfile, JournalError};
    use super::refusal_rate::Refused;

    // A refusal is under its presenter's budget, but a provider's: a member gateway names the principal there, and could spend
    // another's. What is left out is counted by presenter at either.
    let now = super::refusal_rate::Now::read(ctx);
    let at_a_gateway = super::evidence_journal::point_of(&evidence.enforcement_point) == "gateway";
    let mut with_lines = None;
    // The presenter, and at a gateway whose count it goes to with what its record is to say.
    let refused = match recording {
        Recording::Awaited => None,
        Recording::OfRefusal { presenter } if !at_a_gateway => Some((presenter, None)),
        Recording::OfRefusal { presenter } => {
            let budget = Some(u64::from(ctx.config.evidence_refusals_per_minute)).filter(|b| *b > 0);
            match ctx.refusal_rate.refused(presenter, budget, now) {
                Refused::Count => {
                    #[cfg(feature = "metrics")]
                    metrics::counter!("mycelium_evidence_refusals_not_recorded_total", "reason" => "rate").increment(1);
                    return Ok(None);
                }
                Refused::Record { lines, said, entry } => {
                    if !lines.is_empty() {
                        warn!(presenter = ?presenter, ?lines, "AE: refusals are left out of the evidence journal");
                        let mut told = evidence.clone();
                        told.checked.extend(lines);
                        with_lines = Some(told);
                    }
                    Some((presenter, Some((entry, said))))
                }
            }
        }
    };
    let evidence = with_lines.as_ref().unwrap_or(evidence);
    let bytes = serde_json::to_vec(evidence).map_err(|e| e.to_string())?;

    // Nothing runs on a refusal, so its caller has its own answer at once, whatever becomes of the record.
    if let Some((presenter, counted)) = refused
        && let Some(journal) = ctx.evidence_journal.get()
    {
        if !record_refusal_later(ctx, journal, evidence, bytes) {
            match counted {
                Some((entry, said)) => ctx.refusal_rate.no_room(&entry, said, now),
                None => ctx.refusal_rate.no_room_at_the_provider(presenter, now),
            }
        }
        return Ok(None);
    }
    let (journal_sha256, state, refuse) = match ctx.evidence_journal.get() {
        // No journal: nothing is recorded, and the reference says exactly that rather than being
        // absent. `with_action_evaluator` warns at attach time so this is never a surprise.
        None => (None, EvidenceState::NotConfigured, None),
        Some(journal) => match journal.append(bytes).await {
            Ok(appended) => {
                #[cfg(test)]
                {
                    // A pause between the journal's acknowledgement and the history's update — where an abort lands
                    // after the record is on disk (#642's review, round 4, finding 3).
                    let pause = TEST_RECORD_PAUSE_MS.pin().get(&ctx.node_id.to_string()).copied();
                    if let Some(ms) = pause {
                        mycelium_core::sim_seam::sleep_ms("ae/record-test-pause", ms).await;
                    }
                }
                // On the record, so in the actor's history this point keeps (post-360 row K).
                if let Some(index) = ctx.history_index.get() {
                    index.observe(evidence);
                }
                (Some(super::action_evaluator::hex32(&appended.content_hash)), EvidenceState::OnDisk, None)
            }
            Err(e) => {
                // A lost acknowledgement is *unknown*, not failed: the record may be on disk, and
                // claiming failure would assert knowledge nobody has.
                let state = match e {
                    JournalError::DeliveryUnknown => EvidenceState::Unknown,
                    _ => EvidenceState::NotEstablished,
                };
                let refuse =
                    matches!(journal.profile(), EvidenceProfile::Strict).then(|| e.to_string());
                // Lenient proceeds without the record, so after a restart the journal will not hold this
                // decision: no history reaching back past it can be complete (post-360 row K).
                if refuse.is_none()
                    && let Some(index) = ctx.history_index.get()
                {
                    index.note_lost(evidence.at_ms);
                }
                (None, state, refuse)
            }
        },
    };

    ae_seal_reference(ctx, &AeReference::for_evidence(evidence, journal_sha256.clone(), state));
    match refuse {
        Some(why) => Err(why),
        None => Ok(journal_sha256),
    }
}

/// **A refusal's record, which nobody waits for** (#1079): its place in the journal's queue is taken before this returns, and it is
/// chained once it is written. Without a place it is counted, and neither recorded nor chained: `false`.
///
/// The actor's history counts it from now on, as the next decision is to see it; where the record is then lost, the history says that
/// it is not complete, as after any other lost record.
#[cfg(all(feature = "gateway", feature = "tls"))]
fn record_refusal_later(
    ctx: &Arc<TaskCtx>, journal: &Arc<super::evidence_journal::EvidenceJournal>, evidence: &super::action_evaluator::AeEvidence, bytes: Vec<u8>,
) -> bool {
    use super::action_evaluator::{AeReference, EvidenceState};
    use super::evidence_journal::JournalError;
    let Some(handed_over) = journal.append_refusal(bytes) else { return false };
    if handed_over.is_ok()
        && let Some(index) = ctx.history_index.get()
    {
        index.observe(evidence);
    }
    let settle = {
        let (ctx, evidence) = (Arc::clone(ctx), evidence.clone());
        move |written: Result<super::evidence_journal::Appended, JournalError>| {
            let (sha256, state) = match &written {
                Ok(appended) => (Some(super::action_evaluator::hex32(&appended.content_hash)), EvidenceState::OnDisk),
                Err(e) => {
                    warn!(operation_id = %evidence.operation_id, "AE: a refusal was answered, and its record could not be established: {e}");
                    if let Some(index) = ctx.history_index.get() {
                        index.note_lost(evidence.at_ms);
                    }
                    (None, if *e == JournalError::DeliveryUnknown { EvidenceState::Unknown } else { EvidenceState::NotEstablished })
                }
            };
            ae_seal_reference(&ctx, &AeReference::for_evidence(&evidence, sha256, state));
        }
    };
    match handed_over {
        Ok(pending) => ctx.spawn_task(pending.settled(settle)),
        Err(e) => settle(Err(e)),
    }
    true
}

/// Seal the safe reference record into the tamper-evident chain.
///
/// Best-effort by design: the journal is what gates the effect (AE0 §5 names it, not the chain and
/// not the sink, as the ack-capable contract), and the chain adds ordering and hash-linking on top.
/// A node without a `tls` identity gets a warning, not a refused dispatch — its evidence is still
/// durable, just not chain-linked.
///
/// The audit record's `target` is the **catalogue id**, never the resource: `ae:{catalogue}` is the
/// most specific thing §5 permits to gossip.
#[cfg(all(feature = "gateway", feature = "tls", feature = "compliance"))]
pub(super) fn ae_seal_reference(ctx: &Arc<TaskCtx>, reference: &super::action_evaluator::AeReference) {
    use super::action_evaluator::DecisionKind;
    let detail = match serde_json::to_string(reference) {
        Ok(d) => d,
        Err(e) => {
            warn!("AE: the reference record did not serialise: {e}");
            return;
        }
    };
    let outcome = match reference.decision {
        DecisionKind::Permit => super::audit::AuditOutcome::Success,
        DecisionKind::Deny => super::audit::AuditOutcome::Denied,
        DecisionKind::Indeterminate => super::audit::AuditOutcome::Error,
    };
    if let Err(e) = super::audit::seal_and_write(
        ctx,
        super::audit::AuditAction::Invoke,
        reference.principal.clone(),
        format!("ae:{}", reference.catalogue),
        outcome,
        Some(detail),
    ) {
        warn!("AE: the reference record could not be chained: {e}");
    }
}

/// Without `compliance` there is no audit chain to link into. The journal still holds the evidence.
#[cfg(all(feature = "gateway", feature = "tls", not(feature = "compliance")))]
pub(super) fn ae_seal_reference(_ctx: &Arc<TaskCtx>, _reference: &super::action_evaluator::AeReference) {}

/// HTTP shape of a refused gateway dispatch (item 7): `412 Precondition Failed` — the
/// precondition being a provider that enforces the caller context, or a context to send.
pub(super) fn dispatch_refused(e: GatewayDispatchError) -> Response {
    // The provider's own refusal: `403` with its reason, or `409` for a call it withdrew while it ran, which may have done some of its work.
    if let GatewayDispatchError::Refused(r) = &e {
        let status = if r.may_have_run() { StatusCode::CONFLICT } else { StatusCode::FORBIDDEN };
        return (status, Json(json!({ "ok": false, "error": e.reason(), "reason": r.reason, "detail": r.message, "data": r.data }))).into_response();
    }
    let provider = match &e {
        GatewayDispatchError::ProviderWithoutContext(n) => Some(n.to_string()),
        _ => None,
    };
    let status = match e {
        GatewayDispatchError::ContextTooLarge => StatusCode::PAYLOAD_TOO_LARGE,
        // I5: the IdP, upstream of this gateway, did not give the exchanged token.
        GatewayDispatchError::Exchange(_) => StatusCode::BAD_GATEWAY,
        // I4: this gateway's disk would not take the call's `call:` records — the node's state, not the request's.
        GatewayDispatchError::CallNotDurable => StatusCode::SERVICE_UNAVAILABLE,
        // ER43's review, M3: this gateway's store refused the call's records at its live-entry cap — named as the
        // KV and grant doors name it.
        GatewayDispatchError::StoreFull => StatusCode::INSUFFICIENT_STORAGE,
        // I4, PR 3: the caller's own cancel reached the call before it was sent — a stop, not a refusal (as `409`
        // answers a provider's `cancelled`).
        GatewayDispatchError::CancelledBeforeSent => StatusCode::CONFLICT,
        // #864: this gateway's own queue to the provider stayed full until the call's timeout — the node's state, not
        // the request's; nothing was sent, so a retry is safe.
        GatewayDispatchError::NotSent => StatusCode::SERVICE_UNAVAILABLE,
        // The provider is full, and nothing ran.
        GatewayDispatchError::Busy => StatusCode::SERVICE_UNAVAILABLE,
        // No answer to a call that was sent: unknown, never a refusal.
        GatewayDispatchError::Rpc(_) => StatusCode::GATEWAY_TIMEOUT,
        GatewayDispatchError::MissingContext | GatewayDispatchError::ProviderWithoutContext(_) => StatusCode::PRECONDITION_FAILED,
        GatewayDispatchError::Refused(_) => StatusCode::FORBIDDEN, // answered above
    };
    (status, Json(json!({ "ok": false, "error": e.reason(), "detail": e.to_string(), "provider": provider })))
        .into_response()
}

/// One row of [`OWNED_KV_PREFIXES`]: a namespace the substrate or a companion owns, and whether the raw listing
/// (`GET /gateway/kv/keys`) leaves its key **names** out as well as refusing its values.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct OwnedPrefix {
    pub(crate) prefix: &'static str,
    /// The names are themselves the record: who asked for a grant and which request, who was sent mail, how long
    /// the audit chain is and where its checkpoints stand, which principals hold a client certificate, who holds
    /// which mandate or right, which gateway principal runs which schedule.
    pub(crate) names_hidden: bool,
}

const fn listed(prefix: &'static str) -> OwnedPrefix { OwnedPrefix { prefix, names_hidden: false } }
const fn hidden(prefix: &'static str) -> OwnedPrefix { OwnedPrefix { prefix, names_hidden: true } }

/// KV namespaces the substrate or a companion owns (`src/lib.rs` § KV namespace ownership) — the ONE table both
/// directions of the raw KV routes read. The raw routes refuse them: each has its own door, guarded by its own
/// scope, and a write through `kv:write` would bypass it — a governance intent without `govern:write`, a prompt
/// template without `llm:write`, another node enrolled in a group (a node joins itself), a forged capability or
/// requirement, a forged mailbox sender, a planted `sys/caller-context/` marker, a deleted acceptor ballot (the
/// reviews of #544; the kv:write decision of 2026-10-07) — and a read through `kv:read` would bypass it the same
/// way: a grant record without `grant:read`, the audit chain without `audit:read` (the kv:read decision of
/// 2026-11-12). A row's `names_hidden` says whether the listing leaves its key names out too; the three
/// sub-prefixes of `sys/` are rows only for that flag (`sys/` already owns them).
/// `every_namespace_in_the_table_is_classified_for_the_raw_kv_routes` keeps this in step with the table.
///
/// **A new row is classified, not defaulted.** `listed` discloses every key name under the prefix to any
/// `kv:read` token, so choose it only for names that carry no principal, request, recipient or chain position,
/// and add the row to the matching list in `the_read_and_write_doors_classify_by_the_one_table`
/// (`kv_read_tests.rs`), which pins both sets and fails on a row in neither.
pub(crate) const OWNED_KV_PREFIXES: &[OwnedPrefix] = &[
    listed("sys/"), hidden("sys/audit/"), hidden("sys/audit-checkpoint/"), hidden("sys/client-cert/"),
    listed("consensus/"), listed("grp/"), hidden("audit/"), listed("cap/"), listed("req/"), listed("cap-group/"),
    listed("gcap/"), hidden("mailbox/"), listed("tools/"), listed("agent/"), listed("svc/"), listed("log/"),
    listed("clog/"), listed("lock/"), listed("prompts/"), listed("skills/"), listed("installable/"), listed("comp/"),
    listed("wiki/"), listed("tuple/"), listed("facts/"), hidden("mandate/"), listed("knowledge/"), hidden("rights/"),
    listed("cn/"),
    hidden("grant/"),  // adopter-surface X3: grant requests and answers (POST /gateway/grants/{agent}/{request})
    hidden("call/"),   // identity-and-lifecycle I4: a `call:` mandate's checkpoints, written by the gateway that issued it; no route writes or reads it; a name carries the gateway and the call's term
    hidden("sched/"),  // adopter-surface Y2: a schedule's last run, written by its holder after the work (src/schedule.rs); a client's carries its principal in the name
    listed("faults/"), // adopter-surface X6: `mycelium test --faults`'s own writes on the fleet it builds; no route writes it
];

/// Namespaces the table assigns to an application writing through the gateway's KV routes — the LangGraph
/// checkpointer's index rows, the Strands session store's rows (`strands-session-mycelium`), the mesh manifest (application-owned, `mesh_manifest.rs`) and the schema
/// registry (`publish_schema` from Rust; this is a non-Rust application's door). (`agent/{node}/provision/{item}/error`,
/// an application's provisioning report, is the one owned-namespace subtree the raw routes also accept.) And `ui/`,
/// the `ui/viz` + `ui/label` link a node advertises for its own page (adopter-surface Y3; the cross-origin layer
/// reads its values).
pub(crate) const APPLICATION_KV_PREFIXES: &[&str] = &["ckpt/", "ckptw/", "strands/", "manifest/", "schemas/", "ui/"];

/// One row of [`OWNED_LOG_STREAMS`]: a stream prefix a component owns, and how its entries are read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct OwnedStream {
    pub(crate) prefix: &'static str,
    /// What a refused **read** is told: the route that reads the stream where there is one, else that the
    /// component reads it in process.
    pub(crate) read_through: &'static str,
}

/// Streams under `log/` that a substrate component or companion owns: the commitment net's records, a wiki's
/// durable proposals, `mycelium-reason`'s traces — the ONE table both directions of the log routes read. The log
/// routes take a stream name, so without this they reach those as well: under `consensus:write` an append could
/// forge a reason trace and a compact delete a commitment's offers (the review of #549), and under
/// `consensus:read` a scan or a subscribe read a commitment's offers, closes, reports and assessments, a wiki's
/// proposals and a trace without `llm:read` (the follow-up to the kv:read decision of 2026-11-12, critique plan
/// row CR1). A commitment's **award** was never in a log: it is the consensus slot `cn/{requirement}/award`, which
/// the slot routes refuse by their own table ([`SLOT_FAMILIES`]).
///
/// **The key names follow from this table too.** The raw listing (`GET /gateway/kv/keys`) leaves out every name
/// under `log/{row}` and `clog/{row}` — an entry's requirement or run id, its time and its writer; a group's
/// claim and position — and refuses a prefix inside one ([`in_owned_stream_keyspace`], read by
/// [`raw_kv_name_hidden`] and [`refuse_hidden_prefix`]). They are derived, not rows of [`OWNED_KV_PREFIXES`], so
/// the two tables cannot drift; an application stream's names stay listed.
///
/// **A new row names its read.** `the_log_doors_classify_by_the_one_table` (`log_read_tests.rs`) pins the rows
/// and fails on one it does not know.
///
/// **What keeps a new component stream from being open by default, and what does not.** Gated:
/// `every_log_stream_in_the_table_is_classified_for_the_log_routes` (`log_read_tests.rs`) reads
/// `src/lib.rs` § KV namespace ownership and fails on a `log/{name}/…` key there whose `{name}/` is neither a row
/// here nor on that test's stated application list — and on a row here the ownership table does not name; and
/// `scripts/check-kv-namespaces.sh` fails a `format!("{name}/…")` or a constant in production code whose head has
/// no row in that table and no allow-list entry, which is how a new stream name reaches the table. **Not gated:**
/// nothing derives the streams from the `append` call sites, and `check-kv-namespaces.sh` leaves the log verbs out
/// of its call set. A component that passes a stream name as a plain literal to `append` / `scan_log` /
/// `subscribe_log*`, or assembles it from pieces, or uses a head that already has a KV row or an allow-list entry
/// (as `cn/`, `wiki/` and `reason/` have), and that adds no `log/{name}/…` row to the ownership table, is open on
/// all five log routes until someone adds the row here.
pub(crate) const OWNED_LOG_STREAMS: &[OwnedStream] = &[
    OwnedStream {
        prefix: "cn/",
        read_through: "a commitment's offers, closes, reports and assessments are read in process through \
                       mycelium-commitment by the application that embeds it; no route reads them",
    },
    OwnedStream {
        prefix: "wiki/",
        read_through: "a wiki's durable proposals are read in process by the application that embeds the wiki; \
                       no route reads them",
    },
    OwnedStream {
        prefix: "reason/",
        read_through: "a reasoning trace is read through GET /gateway/reason/trace/{run_id} (llm:read), where \
                       mycelium-reason's routes are merged",
    },
];

/// The row of [`OWNED_LOG_STREAMS`] that owns `stream`, if one does — the one predicate the append, compact,
/// scan and both subscribe doors classify by. A stream is the text between `log/` and the entry's HLC segment,
/// compared as bytes: the store does no normalisation, so `CN/x`, `/cn/x` and ` cn/x` are other (application)
/// streams whose keys do not lie under `log/cn/`, and a query string is percent-decoded before it reaches here.
pub(crate) fn owned_log_stream(stream: &str) -> Option<&'static OwnedStream> {
    OWNED_LOG_STREAMS.iter().find(|p| stream.starts_with(p.prefix) || stream == p.prefix.trim_end_matches('/'))
}

/// Whether `key_or_prefix` lies inside a component-owned stream's keys: `log/{row}…` (its entries) or
/// `clog/{row}…` (its consumer groups' claims and positions), for a row of [`OWNED_LOG_STREAMS`]. Derived from that
/// table, so a stream the log routes refuse is a stream whose key names the raw listing hides.
pub(crate) fn in_owned_stream_keyspace(key_or_prefix: &str) -> bool {
    ["log/", "clog/"].iter().any(|ns| {
        key_or_prefix.strip_prefix(ns).is_some_and(|rest| OWNED_LOG_STREAMS.iter().any(|p| rest.starts_with(p.prefix)))
    })
}

pub(super) fn refuse_owned_stream(stream: &str) -> Option<axum::response::Response> {
    owned_log_stream(stream).map(|_| (
        StatusCode::FORBIDDEN,
        Json(json!({ "ok": false, "error": "protected_stream",
            "message": "this log stream belongs to a component (commitment, wiki, reason) and is written through it" })),
    ).into_response())
}

/// The log **read** doors — `GET /gateway/overlay/log/scan`, `/log/subscribe` and `/log/group/subscribe` — read
/// application streams only, as the append and compact doors write them ([`owned_log_stream`], the same
/// predicate). An owned stream is refused `403 protected_stream` whatever the token's scopes, before the store is
/// read, a watcher registered, a claim proposed or an event sent, so the answer does not say whether the stream
/// exists. The message names the route that reads the stream where there is one.
pub(super) fn refuse_owned_stream_read(stream: &str) -> Option<axum::response::Response> {
    let owned = owned_log_stream(stream)?;
    warn!(stream, "gateway: a component-owned log stream refused on a log read route");
    Some((
        StatusCode::FORBIDDEN,
        Json(json!({ "ok": false, "error": "protected_stream", "message": owned.read_through })),
    ).into_response())
}

/// One row of [`SLOT_FAMILIES`]: a consensus slot family a component or one of the substrate's own verbs proposes
/// in, how its decision is read, and the route that proposes in it.
#[cfg(feature = "consensus")]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct SlotFamily {
    pub(crate) prefix: &'static str,
    /// What a refused **read** on `GET /consensus/{slot}` is told — the route that reads the decision where there
    /// is one, else that the component reads it in process. `None`: the route serves the family (`lock/`,
    /// `leader/`: the operator's read of a holder, which no other route gives without proposing; `consistent/`,
    /// whose slot holds an application key's value — an owned key's is refused by the key, see
    /// [`refuse_owned_slot_read`]).
    pub(crate) read_through: Option<&'static str>,
    /// What a refused **proposal** on `POST /gateway/consensus/cross_group_propose` is told: the route or the
    /// component that proposes in the family.
    pub(crate) proposed_through: &'static str,
}

/// Consensus slot families that are not an application's to propose in — the ONE table both directions of the
/// routes that take a slot name read: `GET /consensus/{slot}` and `POST /gateway/consensus/cross_group_propose`
/// (the maintainer's decision of 2026-11-12, the follow-up to the kv:read and log-read decisions; critique plan
/// row CR1). A slot name is its own namespace, not a KV key: `leader/`, `consistent/`, `electorate/`
/// and `ae-seat/` are no row of [`OWNED_KV_PREFIXES`], and an application may name a slot `agent/…` or `tools/…`,
/// so that table does not classify slots.
///
/// - **Component-owned** — `cn/` (a commitment's award, `cn/{requirement}/award`: requirement, awardee, declarer),
///   `clog/` (a consumer group's claim, `clog/{stream}/{group}/claim`: the holder), `electorate/` (an electorate's
///   genesis, retirement and migration records: its members — a governance read, behind `govern:read`), `ae-seat/`
///   (a fleet counter's seats: the attempt that holds each). Refused on read **and** on proposal: until this table a `consensus:read` token read each, around
///   `govern:read` for an electorate, and a `consensus:write` token could propose in each but an electorate's (which
///   Layer III's electorate door already refused a cross-group proposal) through the cross-group route — an
///   award's slot taken before the declarer's, a planted claim.
/// - **The exclusive verbs' own** — `lock/`, `leader/`, `consistent/`: read by this route (see
///   [`SlotFamily::read_through`]), proposed only through the route that owns the verb, which is where the lease,
///   the holder's value, the converged-holder read and the owned-key refusal live.
///
/// Matched by whole prefix, and by the bare name (`cn`), as the KV and stream tables match; compared as bytes
/// after the path or body is decoded — `Cn/x` and `/cn/x` are other (application) slots, whose keys are not the
/// component's.
///
/// **A new family is classified, not defaulted.** `every_slot_family_is_classified_for_the_slot_routes`
/// (`slot_guard_tests.rs`) pins the rows and fails on a family in `SAFETY_SLOT_FAMILIES`,
/// `FLEET_EXCLUSIVE_PREFIXES`, `FLEET_EXCLUSIVE_SUFFIXED`, `ELECTORATE_SLOT_PREFIX`, `SEAT_SLOT_PREFIX` or the
/// slot-name section of `scripts/kv-namespaces-nonkeys.txt` that has no row here. **Not gated:** a component that
/// proposes on a slot built from a literal in none of those lists is open on both routes until its row is added.
///
/// **What this does not cover.** The slot **names** stay listed: `GET /gateway/kv/keys?prefix=consensus/` answers
/// the keys under `consensus/{committed,ballot,lease,decided,life}/…`, so a `kv:read` token still sees a
/// requirement id, an electorate's group or a seat's two digests in a key name (critique plan row CR24). And this
/// is the gateway's door: a member of the fleet proposes on any slot through the library, and Layer III's own
/// rules (the electorate door, the award's signature) are what bound that.
#[cfg(feature = "consensus")]
pub(crate) const SLOT_FAMILIES: &[SlotFamily] = &[
    SlotFamily {
        prefix: "cn/",
        read_through: Some("a commitment's award is read in process through mycelium-commitment (`award_of`, \
                            `award_of_verified`) by the application that embeds it; no route reads it"),
        proposed_through: "a commitment's award is proposed in process through mycelium-commitment \
                           (`commit_award_linearizable`) by the declarer; no route proposes it",
    },
    SlotFamily {
        prefix: "clog/",
        read_through: Some("a consumer group's claim is held by the node serving GET \
                            /gateway/overlay/log/group/subscribe for it; no route reads it"),
        proposed_through: "a consumer group's claim is proposed by the node serving GET \
                           /gateway/overlay/log/group/subscribe (consensus:read) for it",
    },
    SlotFamily {
        prefix: "electorate/",
        read_through: Some("the electorates — each group, its epoch, its members, its retirement and its migration — \
                            are read through GET /gateway/govern (govern:read)"),
        proposed_through: "an electorate is declared, retired and migrated through POST /gateway/govern/electorate \
                           (govern:write)",
    },
    SlotFamily {
        prefix: "ae-seat/",
        read_through: Some("a fleet counter's seats belong to the action evaluator, which reads them in process; \
                            no route reads them"),
        proposed_through: "a fleet counter's seat is claimed by the action evaluator when it admits a call; no \
                           route proposes one",
    },
    SlotFamily {
        prefix: "lock/",
        read_through: None,
        proposed_through: "locks are taken through POST /gateway/overlay/lock/acquire (consensus:write)",
    },
    SlotFamily {
        prefix: "leader/",
        read_through: None,
        proposed_through: "a leader is elected through POST /gateway/overlay/elect (consensus:write)",
    },
    SlotFamily {
        prefix: "consistent/",
        read_through: None,
        proposed_through: "a consistent write goes through POST /gateway/overlay/consistent/set (consensus:write)",
    },
];

/// The row of [`SLOT_FAMILIES`] `slot` belongs to, if any — the one predicate both slot routes classify by.
#[cfg(feature = "consensus")]
pub(crate) fn slot_family(slot: &str) -> Option<&'static SlotFamily> {
    SLOT_FAMILIES.iter().find(|f| slot.starts_with(f.prefix) || slot == f.prefix.trim_end_matches('/'))
}

#[cfg(feature = "consensus")]
fn protected_slot(message: &str) -> axum::response::Response {
    (
        StatusCode::FORBIDDEN,
        Json(json!({ "ok": false, "error": "protected_slot", "message": message })),
    ).into_response()
}

/// `GET /consensus/{slot}` reads application slots, a lock's and a leader's — never a component's
/// ([`SLOT_FAMILIES`]). A component-owned slot is refused `403 protected_slot` whatever the token's scopes,
/// before the store is read, in the same words whether or not anything was ever decided there; the message names
/// the route that reads the decision where there is one. A `consistent/{key}` slot holds `{key}`'s value, so it
/// is read exactly when `GET /gateway/overlay/consistent/get?key={key}` would read it ([`raw_kv_writable`]): an
/// owned key's slot — written by an in-process `consistent_set` — is refused with that key's own message.
#[cfg(feature = "consensus")]
pub(super) fn refuse_owned_slot_read(slot: &str) -> Option<axum::response::Response> {
    let family = slot_family(slot)?;
    let message = match family.read_through {
        Some(message) => message,
        None => match slot.strip_prefix("consistent/") {
            Some(key) if !raw_kv_writable(key) => protected_read_door(key),
            _ => return None,
        },
    };
    warn!(slot, "gateway: a component-owned consensus slot refused on the slot read route");
    Some(protected_slot(message))
}

/// `POST /gateway/consensus/cross_group_propose` proposes on application slots only: every family of
/// [`SLOT_FAMILIES`] is refused `403 protected_slot` whatever the token's scopes, before anything is proposed or
/// written, naming the route or the component that proposes in it. The exclusive verbs' families are refused
/// here too: a lock, a leadership and a consistent write each have a route, and a value proposed around it is a
/// lock no guard releases, a leader that is not a node, or a consistent value whose key was never checked.
#[cfg(feature = "consensus")]
pub(super) fn refuse_owned_slot_proposal(slot: &str) -> Option<axum::response::Response> {
    let family = slot_family(slot)?;
    warn!(slot, "gateway: a proposal on a component-owned consensus slot refused on the cross-group route");
    Some(protected_slot(family.proposed_through))
}

/// Whether the raw KV routes write `key` — and read it: an application key, not one the substrate or a companion
/// owns. One predicate for both directions ([`refuse_protected_key`], [`refuse_protected_key_read`]), so a key
/// the write doors refuse is a key the read doors refuse.
pub(crate) fn raw_kv_writable(key: &str) -> bool {
    if APPLICATION_KV_PREFIXES.iter().any(|p| key.starts_with(p)) {
        return true;
    }
    if let Some(rest) = key.strip_prefix("agent/")
        && let Some((_node, sub)) = rest.split_once('/')
        && sub.starts_with("provision/")
    {
        return true;
    }
    !OWNED_KV_PREFIXES.iter().any(|p| key.starts_with(p.prefix) || key == p.prefix.trim_end_matches('/'))
}

/// Whether the raw listing leaves `key`'s name out: an owned key ([`raw_kv_writable`] is false) under a row of
/// [`OWNED_KV_PREFIXES`] marked `names_hidden`, or inside a component-owned stream's keys under `log/` or `clog/`
/// ([`in_owned_stream_keyspace`], derived from [`OWNED_LOG_STREAMS`]).
pub(crate) fn raw_kv_name_hidden(key: &str) -> bool {
    !raw_kv_writable(key)
        && (OWNED_KV_PREFIXES.iter().any(|p| p.names_hidden && (key.starts_with(p.prefix) || key == p.prefix.trim_end_matches('/')))
            || in_owned_stream_keyspace(key))
}

/// The read doors that take a KV key from the request — `GET /gateway/kv` and `GET /gateway/overlay/consistent/get`,
/// whose fallback reads the raw key — read application keys only, as the write doors write them
/// ([`raw_kv_writable`], the same predicate). An owned key is refused `403 protected_key` whatever the token's
/// scopes, naming the route that reads the namespace where it has one. The refusal does not say whether the key
/// exists.
pub(super) fn refuse_protected_key_read(key: &str) -> Option<axum::response::Response> {
    if raw_kv_writable(key) {
        return None;
    }
    warn!(key, "gateway: an owned KV key refused on a raw KV read route");
    Some(protected_read_refusal(key))
}

/// `GET /gateway/kv/keys?prefix=P`: a prefix inside a namespace whose names are hidden is refused as a read of
/// one of its keys is; any other prefix is answered, with hidden names left out ([`raw_kv_name_hidden`]).
pub(super) fn refuse_hidden_prefix(prefix: &str) -> Option<axum::response::Response> {
    let inside_hidden = OWNED_KV_PREFIXES.iter().any(|p| p.names_hidden && prefix.starts_with(p.prefix))
        || in_owned_stream_keyspace(prefix);
    if !inside_hidden {
        return None;
    }
    warn!(prefix, "gateway: a listing inside a names-hidden namespace refused on the raw KV keys route");
    Some(protected_read_refusal(prefix))
}

fn protected_read_refusal(key: &str) -> axum::response::Response {
    (
        StatusCode::FORBIDDEN,
        Json(json!({ "ok": false, "error": "protected_key", "message": protected_read_door(key) })),
    ).into_response()
}

/// What a refused read of the owned key `key` is told: the route that reads its namespace, where it has one.
fn protected_read_door(key: &str) -> &'static str {
    if key.starts_with("sys/audit/") {
        "the audit trail is read through GET /gateway/audit (audit:read)"
    } else if key.starts_with("sys/govern/") || key.starts_with("sys/topology-override/") {
        "the governors' state, the electorates and the topology overrides in force are read through GET /gateway/govern (govern:read)"
    } else if key.starts_with("grant/") {
        "grant requests are read through GET /gateway/grants/pending and GET /gateway/grants/request/{request} (grant:read)"
    } else if key.starts_with("call/") {
        "`call/` holds a call: mandate's revocation checkpoints; a provider reads its own copy when it admits the call, and no route reads it"
    } else if key.starts_with("grp/") {
        "a group's roster is read through GET /gateway/mesh/group?group=G (mesh:read)"
    } else if key.starts_with("prompts/") {
        "prompt templates are read through GET /gateway/prompts and /gateway/prompts/{ns}/{name} (llm:read)"
    } else if let Some(owned) = key.strip_prefix("log/").or_else(|| key.strip_prefix("clog/")).and_then(owned_log_stream) {
        // A component's stream: the log read routes refuse it too, so the message does not send the caller there.
        owned.read_through
    } else if key.starts_with("log/") || key.starts_with("clog/") {
        "logs are read through GET /gateway/overlay/log/scan (consensus:read)"
    } else if key.starts_with("cap/") {
        "capabilities are resolved through GET /gateway/capability/resolve (cap:read)"
    } else if key.starts_with("mailbox/") {
        "a mailbox is read by its recipient through GET /gateway/mailbox/{kind} (mesh:read)"
    } else if key.starts_with("consensus/") {
        "an application slot's decision, a lock's and a leader's are read through GET /consensus/{slot} \
         (consensus:read); a component's slot (a commitment's award, a consumer group's claim, an electorate, a \
         fleet counter's seat, a capability's authorisation policy) is read through the component, and an \
         electorate through GET /gateway/govern (govern:read)"
    } else if key.starts_with("sched/") {
        // A gateway client's schedule is `sched/{id}~{principal}/…`; an application's holds no `~` and has no route.
        if key.split('/').nth(1).is_some_and(|id| id.contains(crate::schedule::CLIENT_SCOPE_SEPARATOR)) {
            "a gateway client's own schedule's last run is read through GET /gateway/schedules/last?id=ID (schedule:run)"
        } else {
            "a schedule's records are read in process by the application that runs it; a gateway client reads its own \
             schedule's last run through GET /gateway/schedules/last?id=ID (schedule:run), which serves no other schedule"
        }
    } else {
        "this namespace is read through the substrate or the companion that owns it, not through the KV routes \
         (src/lib.rs § KV namespace ownership); the KV routes read application keys"
    }
}

/// The doors that take a KV key from the request — `POST`/`DELETE /gateway/kv`, `POST /gateway/kv/quorum`, and
/// `POST /gateway/overlay/consistent/set`, which writes the raw key once consensus commits — write application
/// keys only ([`raw_kv_writable`]). An owned key is refused `403` whatever the token's scopes, as
/// [`refuse_protected_kind`] does for RPC kinds, naming the door to use. Layer I still accepts these keys from
/// a peer — detection, not prevention; this is the gateway's door.
pub(super) fn refuse_protected_key(key: &str) -> Option<axum::response::Response> {
    if raw_kv_writable(key) {
        return None;
    }
    warn!(key, "gateway: an owned KV key refused on a raw KV route");
    let door = if key.starts_with("sys/govern/") {
        "governance intents are published through /gateway/govern/{tuning,timing,membership} (govern:write)"
    } else if key.starts_with("sys/client-cert/") {
        "a client certificate is published through /gateway/identity/client-cert (identity:write)"
    } else if key.starts_with("sys/topology-override/") {
        "the topology override is set through POST /gateway/govern/topology-override (govern:write)"
    } else if key.starts_with("grp/") {
        "a node joins a group itself: POST /gateway/mesh/group on that node (mesh:write), or POST /gateway/govern/group (govern:write) for a group under a membership intent"
    } else if key.starts_with("prompts/") {
        "prompt templates are written through /gateway/prompts/{ns}/{name} (llm:write)"
    } else if key.starts_with("log/") || key.starts_with("clog/") {
        "logs are appended through /gateway/overlay/log/append (consensus:write)"
    } else if key.starts_with("cap/") {
        "capabilities are advertised through /gateway/capability/advertise (cap:write)"
    } else if key.starts_with("req/") {
        "requirements are declared through POST /gateway/units/declare (cap:write)"
    } else if key.starts_with("mailbox/") {
        "mailbox entries are delivered through POST /gateway/mailbox/deliver (mesh:write), which records the sender"
    } else if key.starts_with("installable/") {
        "catalogue lines are published through POST /gateway/artifacts/publish (artifact:publish, signature-checked) where mycelium-wasm-host's routes are merged, or by a librarian"
    } else if key.starts_with("lock/") {
        "locks are taken through /gateway/overlay/lock/acquire (consensus:write)"
    } else if key.starts_with("grant/") {
        "grant requests are written by the agent's state machine and answered through POST /gateway/grants/{agent}/{request} (grant:issue)"
    } else if key.starts_with("call/") {
        "`call/` holds a call: mandate's revocation checkpoints, written by the gateway that issued the mandate; a write here could hide a call's cancellation from the provider running it, and no route writes it"
    } else if key.starts_with("sched/") {
        "`sched/` is written by a schedule's holder after its work runs (`GossipAgent::run_schedule`); a forged last run would skip or repeat slots, and no route writes it"
    } else if key.starts_with("faults/") {
        "`faults/` is written by `mycelium test --faults` on the in-process fleet it builds for one run, never on an adopter's node; no route writes it"
    } else {
        "this namespace is written by the substrate or the companion that owns it, not through the KV routes \
         (src/lib.rs § KV namespace ownership); the KV routes write application keys"
    };
    Some((
        StatusCode::FORBIDDEN,
        Json(json!({ "ok": false, "error": "protected_key", "message": door })),
    ).into_response())
}
