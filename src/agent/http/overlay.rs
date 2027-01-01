//! The overlays: consensus (cross-group, consistent KV, the lock, the election), the ordered log, reliable
//! delivery.

use super::*;

// ── Overlay gateway helpers ───────────────────────────────────────────────────

/// Build a `ConsensusEngine` from `TaskCtx`, skipping the opacity/load-balance
/// heuristics used by `ConsensusHandle::cluster_propose` — those are performance
/// hints, not correctness requirements, and are not available from `TaskCtx`.
///
/// The **topology gate is not a hint**: `group` names the group a proposal is scoped to, and its
/// policy is read from the one place the library path reads it — the node configuration's
/// `topology_policies[group]` (`ConsensusHandle::group_propose`) — together with this node's own
/// `locality_path`, which its self-vote carries into the gate. A cluster-scoped or cross-group
/// proposal passes `None`, as `cluster_propose` and `cross_group_propose` do. Before this the
/// gateway built every engine with no policy, so a `Hard` group committed over HTTP on voters the
/// library would refuse (`docs/guide/deprecations.md` §224).
#[cfg(feature = "consensus")]
pub(super) fn overlay_make_engine(ctx: &Arc<TaskCtx>, group: Option<&str>) -> crate::consensus::ConsensusEngine {
    let topology_policy = group.and_then(|g| ctx.config.topology_policies.get(g).cloned());
    super::helpers::make_consensus_engine_ctx(ctx, false, false, 3, topology_policy)
}

/// Thin system-wide propose from `TaskCtx` (quorum = floor(N/2)+1 over live peers).
#[cfg(feature = "consensus")]
pub(super) async fn overlay_cluster_propose(
    ctx:    &Arc<TaskCtx>,
    slot:   &str,
    value:  Bytes,
    config: crate::consensus::ConsensusConfig,
) -> crate::consensus::Proposed {
    let n_nodes = (ctx.peers.len() + 1).max(1);
    let quorum  = super::helpers::compute_quorum_size(config.quorum_size, n_nodes);
    overlay_make_engine(ctx, None)
        .propose_receipt(
            crate::signal::SignalScope::Cluster,
            Arc::from(slot),
            value,
            quorum,
            config,
            None,
        )
        .await
}

/// The gateway's mirror of `ConsensusHandle::exclusive_propose`: the lock, consistent-write and log-claim routes
/// decide in the fleet's exclusive-default electorate group, or the whole cluster when none is declared (P2).
#[cfg(feature = "consensus")]
pub(super) async fn overlay_exclusive_propose(
    ctx:    &Arc<TaskCtx>,
    slot:   &str,
    value:  Bytes,
    config: crate::consensus::ConsensusConfig,
) -> crate::consensus::Proposed {
    let config = crate::consensus::ConsensusConfig { safety_sensitive: true, ..config };
    match super::electorate::exclusive_electorate(ctx) {
        Ok(Some(group)) => overlay_group_propose(ctx, &group, slot, value, config).await,
        Ok(None) => overlay_cluster_propose(ctx, slot, value, config).await,
        Err(detail) => Err(crate::consensus::ConsensusResult::ElectorateMismatch {
            slot: Arc::from(slot), group: None, detail: Arc::from(detail.as_str()),
        }),
    }
}

/// Thin group propose from `TaskCtx`.
#[cfg(feature = "consensus")]
pub(super) async fn overlay_group_propose(
    ctx:    &Arc<TaskCtx>,
    group:  &str,
    slot:   &str,
    value:  Bytes,
    config: crate::consensus::ConsensusConfig,
) -> crate::consensus::Proposed {
    let prefix  = crate::signal::grp_prefix(group);
    let members = crate::store::scan_kv_prefix(ctx.kv_state.as_ref(), &prefix);
    // The electorate must be established, not inferred from absence — the HTTP surface enforces
    // the same contract as the library path (`ConsensusHandle::group_propose`), because a caller
    // must not get a different answer for reaching the same election through a socket.
    let declared_min = super::helpers::declared_electorate_min(ctx, group);
    match super::helpers::resolve_electorate(members.len(), declared_min) {
        super::helpers::Electorate::Established(_) => {}
        super::helpers::Electorate::Unavailable { observed, declared_min } =>
            return Err(crate::consensus::ConsensusResult::ElectorateUnavailable {
                slot:  Arc::from(slot),
                group: Arc::from(group),
                observed_members: observed,
                declared_min,
            }),
    }
    // NO `+ 1`: the `grp/{group}/` roster already includes self (a node joins by writing its own
    // member key), so `+ 1` double-counts self and over-sizes the quorum — a solo group `{self}`
    // then needs 2 votes and can only ever cast 1 → spurious Timeout where the library path
    // (`member_ids.len().max(1)`, consensus_handle.rs) commits at quorum 1 (audit 2026-07-15 pass 2).
    let n       = members.len().max(1);
    let quorum  = super::helpers::compute_quorum_size(config.quorum_size, n);
    overlay_make_engine(ctx, Some(group))
        .propose_receipt(
            crate::signal::SignalScope::Group(Arc::from(group)),
            Arc::from(slot),
            value,
            quorum,
            config,
            None,
        )
        .await
}

// ── Cross-group consensus ─────────────────────────────────────────────────────

#[cfg(feature = "consensus")]
#[derive(serde::Deserialize)]
pub(super) struct CrossGroupProposeBody {
    slot:      String,
    value_b64: Option<String>,
    groups:    Vec<crate::consensus::GroupQuorum>,
    /// Marks the proposal safety-sensitive (P2): refused under `consensus_require_electorate`, since a
    /// cross-group proposal is never an electorate.
    #[serde(default)]
    safety_sensitive: bool,
}

/// `POST /gateway/consensus/cross_group_propose` — multi-group proposal.
///
/// Body: `{"slot": "S", "value_b64": "...", "groups": [{"group":"G","quorum":0.5,"veto":false}]}`
/// Returns `{"ok":true,"local_durability":"on_disk"}` on commit (`commit_json`), or an error status.
///
/// The one **consensus** route whose caller names the slot, so the one that could propose in a family another
/// door owns: an application slot only. (Not the only door that reaches a slot: the raw signal routes carry a
/// caller-chosen kind — `signals.rs` — and refuse the consensus kinds themselves, `refuse_internal_kind`; that
/// is not this guard's.) A slot in a family of `SLOT_FAMILIES` — a commitment's award, a consumer group's
/// claim, an electorate, a fleet counter's seat, a capability's authorisation policy, and the exclusive verbs'
/// `lock/`, `leader/` and `consistent/` — is **403** `protected_slot` whatever the token's scopes, before anything
/// is proposed or written (`refuse_owned_slot_proposal`).
#[cfg(feature = "consensus")]
pub(super) async fn gw_cross_group_propose(
    State(ctx): State<Arc<HttpCtx>>,
    Json(body):  Json<CrossGroupProposeBody>,
) -> axum::response::Response {
    use base64::Engine as _;
    if let Some(refused) = refuse_owned_slot_proposal(&body.slot) {
        return refused;
    }
    let value = if let Some(b64) = body.value_b64.as_deref() {
        match base64::engine::general_purpose::STANDARD.decode(b64) {
            Ok(v)  => Bytes::from(v),
            Err(_) => return (StatusCode::BAD_REQUEST, Json(json!({"error":"invalid base64 value"}))).into_response(),
        }
    } else {
        Bytes::new()
    };
    if body.groups.is_empty() {
        return (StatusCode::BAD_REQUEST, Json(json!({"error":"groups must not be empty"}))).into_response();
    }

    let engine = overlay_make_engine(&ctx.agent_ctx, None);
    let result = engine.cross_propose(
        Arc::from(body.slot.as_str()),
        value,
        &body.groups,
        crate::consensus::ConsensusConfig { safety_sensitive: body.safety_sensitive, ..crate::consensus::ConsensusConfig::default() },
    ).await;

    match super::consensus_handle::receipt_from(result) {
        Ok(receipt) => Json(commit_json(&receipt.local_durability)).into_response(),
        Err(err) => commit_error_response(err),
    }
}

/// The commit's JSON — HTTP parity with [`CommitReceipt`](crate::CommitReceipt) (`docs/design/contracts-receipts.md`
/// §5). `"local_durability"` is [`LocalDurability::tag`](crate::LocalDurability::tag), the names the SDKs read, and the
/// only answer about this node's disk; `"local_durability_error"` is present **only** when it is `failed`, and
/// `"local_durability_detail"` **only** when it is `unknown`.
#[cfg(feature = "consensus")]
pub(super) fn commit_json(durability: &crate::LocalDurability) -> serde_json::Value {
    let mut body = json!({ "ok": true, "local_durability": durability.tag() });
    if let Some((field, why)) = durability.json_explanation() {
        body[field] = json!(why);
    }
    body
}

/// A refused commit, in the statuses the two overlay verbs have always used: delivery unknown is
/// `504` (the value *may* have committed elsewhere — the body says so), a lost or untried
/// proposal is `409`.
#[cfg(feature = "consensus")]
pub(super) fn commit_error_response(err: crate::CommitError) -> axum::response::Response {
    use crate::CommitError;
    match err {
        CommitError::DeliveryUnknown { ballots_tried, .. } =>
            (StatusCode::GATEWAY_TIMEOUT, Json(json!({ "ok": false, "error": format!("consensus timed out after {ballots_tried} ballot(s)") }))).into_response(),
        CommitError::Superseded { .. } =>
            (StatusCode::CONFLICT, Json(json!({ "ok": false, "error": "superseded" }))).into_response(),
        CommitError::TopologyUnsatisfied { .. } =>
            (StatusCode::CONFLICT, Json(json!({ "ok": false, "error": "topology_unsatisfied" }))).into_response(),
        CommitError::NotAMember { group, .. } => not_a_member_response(&group),
        CommitError::ElectorateNotGoverned { group, .. } => electorate_not_governed_response(group.as_deref()),
        CommitError::ElectorateStale { group, epoch, seen_epoch, .. } => electorate_stale_response(&group, epoch, seen_epoch),
        CommitError::ClockApart { detail, .. } => clock_apart_response(&detail),
        CommitError::ElectorateMismatch { group, detail, .. } => electorate_mismatch_response(group.as_deref(), &detail),
        // `CommitError` is `#[non_exhaustive]` in `mycelium-core`: a refusal this build does not
        // name is still a refusal, and its `Display` says what it is.
        other => (StatusCode::CONFLICT, Json(json!({ "ok": false, "error": other.to_string() }))).into_response(),
    }
}

// ── Overlay: consistent KV ────────────────────────────────────────────────────

/// `POST /gateway/overlay/consistent/set` — consensus-durable KV write (ballot-serialized).
///
/// Body: `{"key": "K", "value_b64": "V"}`.
#[cfg(feature = "consensus")]
pub(super) async fn gw_overlay_consistent_set(
    State(ctx): State<Arc<HttpCtx>>,
    Json(body):  Json<serde_json::Value>,
) -> impl IntoResponse {
    use base64::Engine as _;
    let key = match body["key"].as_str() {
        Some(k) => k.to_string(),
        None    => return (StatusCode::BAD_REQUEST, Json(json!({"error":"missing key"}))).into_response(),
    };
    if let Some(refused) = refuse_protected_key(&key) {
        return refused;
    }
    let value = if let Some(b64) = body["value_b64"].as_str() {
        match base64::engine::general_purpose::STANDARD.decode(b64) {
            Ok(v)  => Bytes::from(v),
            Err(_) => return (StatusCode::BAD_REQUEST, Json(json!({"error":"invalid base64 value"}))).into_response(),
        }
    } else {
        Bytes::new()
    };

    let slot = format!("consistent/{key}");
    let result = overlay_exclusive_propose(
        &ctx.agent_ctx, &slot, value.clone(),
        crate::consensus::ConsensusConfig::default(),
    ).await;

    match super::consensus_handle::receipt_from(result) {
        Ok(receipt) => {
            let key_arc: Arc<str> = Arc::from(key.as_str());
            write_and_persist(&ctx.agent_ctx, key_arc, value, false);
            Json(commit_json(&receipt.local_durability)).into_response()
        }
        Err(err) => commit_error_response(err),
    }
}

/// `GET /gateway/overlay/consistent/get?key=K` — read latest ballot-committed value (local, eventually consistent).
/// An owned key is `403 protected_key`, as on `GET /gateway/kv`.
#[cfg(feature = "consensus")]
pub(super) async fn gw_overlay_consistent_get(
    Query(q):   Query<KvKeyQuery>,
    State(ctx): State<Arc<HttpCtx>>,
) -> impl IntoResponse {
    use base64::Engine as _;
    // The fallback below reads the raw key, so this door reads what `consistent/set` writes — application keys —
    // and refuses an owned one as `GET /gateway/kv` does: until 2026-11-12 a `consensus:read` token read any
    // owned key's value here.
    if let Some(refused) = refuse_protected_key_read(&q.key) {
        return refused;
    }
    // The same read the library's `consistent_get` makes (review D6): the slot's live decision, from its
    // record, then the raw key. It read the raw
    // `consensus/committed/consistent/…` key, which disagreed with the library once decisions became
    // records (and never applied a lease).
    let value = crate::consensus::live_committed_value(
            &ctx.agent_ctx.kv_state, &format!("consistent/{}", q.key))
        .or_else(|| {
            ctx.agent_ctx.kv_state.store.pin()
                .get(q.key.as_str())
                .and_then(|e| e.data.clone())
        });
    match value {
        Some(v) => Json(json!({ "found": true, "value_b64": base64::engine::general_purpose::STANDARD.encode(&v) })).into_response(),
        None    => Json(json!({ "found": false })).into_response(),
    }
}

// ── Overlay: distributed lock ─────────────────────────────────────────────────

#[derive(Deserialize)]
#[cfg(feature = "consensus")]
pub(super) struct LockAcquireBody { name: String, ttl_secs: Option<u64> }

/// `POST /gateway/overlay/lock/acquire` — acquire a named distributed lock.
///
/// Body: `{"name": "N", "ttl_secs": 30}`.
/// Returns `{"guard_id": "…", "token": "N"}` — the token is a **decimal string** (the
/// fencing HLC exceeds JS safe-integer range; compare it as a big integer).
#[cfg(feature = "consensus")]
pub(super) async fn gw_overlay_lock_acquire(
    State(ctx): State<Arc<HttpCtx>>,
    Json(body):  Json<LockAcquireBody>,
) -> impl IntoResponse {
    let ttl_secs = body.ttl_secs.unwrap_or(30).clamp(1, 3600);
    // #164: `{holder}:{nonce}` value + a real consensus lease from ttl + converged-holder
    // confirmation — the same fix as the Rust `distributed_lock`, through the same `Acquiring`. The pre-fix gateway lock
    // had all three bugs (no mutual exclusion, decorative ttl, unreleasable slot).
    let mut acquiring = crate::agent::ConsensusHandle { ctx: Arc::clone(&ctx.agent_ctx) }.acquiring(&body.name);
    let (slot, value) = (acquiring.slot().to_string(), acquiring.value().clone());
    let cfg = crate::consensus::ConsensusConfig {
        committed_lease_secs: Some(ttl_secs),
        rival_wait: crate::consensus::SINGLE_TRY_RIVAL_WAIT, // a single try, as `distributed_lock`
        ..crate::consensus::ConsensusConfig::default()
    };

    let started = mycelium_core::sim_seam::mono_instant();
    // #1116: hear whether this node's own acceptor accepts this acquire's envelope (the refusal path's evidence).
    let watch = crate::consensus::OwnClaimWatch::new(&ctx.agent_ctx.own_claim_watch, &slot, &value);
    let result = crate::consensus::outcome(overlay_exclusive_propose(&ctx.agent_ctx, &slot, value, cfg).await);
    acquiring.tried(watch.claimed_token(), started);

    let ttl = std::time::Duration::from_secs(ttl_secs);
    // The same guard the library issues (row A): ours only if the slot's top decision record says so; the token is
    // the decision's. A proposal that did not commit is read too (#1116): a rival may have committed this acquire's
    // own envelope, and the slot then names this node — `distributed_lock`'s rule, through the same helper.
    let granted = match &result {
        crate::consensus::ConsensusResult::Committed { .. } => Some(acquiring.guard_after_commit(started, ttl).await),
        crate::consensus::ConsensusResult::Timeout { .. }
        | crate::consensus::ConsensusResult::Superseded { .. }
        | crate::consensus::ConsensusResult::AlreadyDecided { .. } => acquiring.guard_after_refusal(watch.claimed_token(), started, ttl).await,
        _ => None,
    };
    if let Some(granted) = granted {
        let guard = match granted {
            Ok(g) => { acquiring.granted(); g }
            // The decision converged after the guard's own deadline (review D7): its own code.
            Err(crate::ConsistencyError::ExpiredBeforeGrant) => return expired_before_grant_response(),
            Err(_) => return (StatusCode::CONFLICT,
                Json(json!({ "ok": false, "error": "superseded" }))).into_response(),
        };
        let token = guard.token;
        let guard_id = format!("{:016x}", fastrand::u64(..));
        ctx.lock_guards.lock().unwrap_or_else(|e| e.into_inner()).insert(guard_id.clone(), guard);
        return Json(json!({ "ok": true, "guard_id": guard_id, "token": token.to_string() })).into_response();
    }

    match result {
        // A commit whose guard was not issued answered above.
        crate::consensus::ConsensusResult::Committed { .. } =>
            (StatusCode::CONFLICT, Json(json!({ "ok": false, "error": "superseded" }))).into_response(),
        crate::consensus::ConsensusResult::Timeout { ballots_tried, .. } =>
            (StatusCode::GATEWAY_TIMEOUT, Json(json!({ "ok": false, "error": format!("timeout after {ballots_tried} ballot(s)") }))).into_response(),
        crate::consensus::ConsensusResult::Superseded { .. } | crate::consensus::ConsensusResult::AlreadyDecided { .. } =>
            (StatusCode::CONFLICT, Json(json!({ "ok": false, "error": "superseded" }))).into_response(),
        crate::consensus::ConsensusResult::TopologyUnsatisfied { .. } =>
            (StatusCode::CONFLICT, Json(json!({ "ok": false, "error": "topology_unsatisfied" }))).into_response(),
        crate::consensus::ConsensusResult::ElectorateUnavailable {
            observed_members, declared_min, ..
        } => (StatusCode::CONFLICT, Json(json!({
            "ok": false,
            "error": "electorate_unavailable",
            "observed_members": observed_members,
            "declared_min": declared_min,
        }))).into_response(),
        crate::consensus::ConsensusResult::NotAMember { group, .. } => not_a_member_response(&group),
        crate::consensus::ConsensusResult::ElectorateNotGoverned { group, .. } => electorate_not_governed_response(group.as_deref()),
        crate::consensus::ConsensusResult::ElectorateStale { group, epoch, seen_epoch, .. } => electorate_stale_response(&group, epoch, seen_epoch),
        crate::consensus::ConsensusResult::ElectorateMismatch { group, detail, .. } => electorate_mismatch_response(group.as_deref(), &detail),
        crate::consensus::ConsensusResult::ClockApart { detail, .. } => clock_apart_response(&detail),
    }
}

/// `DELETE /gateway/overlay/lock/:guard_id` — release a held lock.
#[cfg(feature = "consensus")]
pub(super) async fn gw_overlay_lock_release(
    Path(guard_id): Path<String>,
    State(ctx):     State<Arc<HttpCtx>>,
) -> impl IntoResponse {
    let removed = ctx.lock_guards.lock().unwrap_or_else(|e| e.into_inner()).remove(&guard_id);
    if removed.is_some() {
        Json(json!({ "ok": true })).into_response()
    } else {
        (StatusCode::NOT_FOUND, Json(json!({ "ok": false, "error": "guard_not_found" }))).into_response()
    }
}

// ── Overlay: leader election ──────────────────────────────────────────────────

#[derive(Deserialize)]
#[cfg(feature = "consensus")]
pub(super) struct ElectBody {
    group:     String,
    /// The leadership's lease in seconds (row A, C1); default `DEFAULT_LEADER_LEASE` (30 s).
    #[serde(default)]
    ttl_secs:  Option<u64>,
    /// `true` asks for a permanent leadership — the pre-2.32.0 behaviour, now an explicit opt-in.
    #[serde(default)]
    permanent: bool,
}

/// `POST /gateway/overlay/elect` — elect a leader for `group`.
///
/// Body: `{"group": "G", "ttl_secs": 30, "permanent": false}` (both optional).
/// Returns `{"leader": "IP:PORT", "epoch": "N", "basis": "decided", "expires_at_ms": 1767225600000, "lease_ends_in_ms": 29950}`
/// on success. **Leased by default** (since 2.32.0, row A C1): the leadership lapses unless re-elected (calling again renews
/// it); step down with `DELETE /gateway/overlay/elect/{group}`.
///
/// - `epoch`, a **decimal string**: the fencing token. `basis`: `decided` when this node counted the votes for itself,
///   `observed` when it reads who leads.
/// - `lease_ends_in_ms`: `Leadership::deadline`, **counted from when this node received the request**. A client adds it to the
///   moment it sent the request, and has an instant that is not past the lease's end, however long the election or the
///   answer took, unless this node's clock was set back meanwhile or the client's machine slept.
///   `expires_at_ms` is the same end on the wall clock. Both are `null` for a permanent leadership.
#[cfg(feature = "consensus")]
pub(super) async fn gw_overlay_elect(
    State(ctx): State<Arc<HttpCtx>>,
    Json(body):  Json<ElectBody>,
) -> impl IntoResponse {
    let received = mycelium_core::sim_seam::mono_instant();
    let slot  = format!("leader/{}", body.group);
    let value = Bytes::from(ctx.agent_ctx.node_id.to_string().into_bytes());

    let term = if body.permanent {
        crate::agent::overlay_consistent::LeaderTerm::Permanent
    } else {
        crate::agent::overlay_consistent::LeaderTerm::Lease(body.ttl_secs.map_or(
            crate::agent::overlay_consistent::DEFAULT_LEADER_LEASE,
            |s| std::time::Duration::from_secs(s.clamp(1, 3600)),
        ))
    };
    let watch = crate::consensus::OwnClaimWatch::new(&ctx.agent_ctx.own_claim_watch, &slot, &value);
    let result = crate::consensus::outcome(overlay_group_propose(
        &ctx.agent_ctx, &body.group, &slot, value.clone(),
        // Counted here, as the library's: what another proposer carried through is `observed`.
        crate::consensus::ConsensusConfig { committed_lease_secs: term.lease_secs(), counted_here: true, ..crate::consensus::ConsensusConfig::default() },
    ).await);

    // #164 class: an optimistic `Committed` is NOT mutually exclusive — never return `self`.
    // Let the winning commit converge, then read the AUTHORITATIVE leader from the committed slot
    // (mirrors `elect_leader` + `distributed_lock`; returning self split-brained — audit 2026-07-15).
    let converge = matches!(result, crate::consensus::ConsensusResult::Committed { .. });
    match result {
        crate::consensus::ConsensusResult::Committed { .. }
        | crate::consensus::ConsensusResult::Superseded { .. }
        | crate::consensus::ConsensusResult::AlreadyDecided { .. } => {
            if converge {
                tokio::time::sleep(std::time::Duration::from_millis(1000)).await;
            }
            // The live leader: a leadership whose lease lapsed or that was released is no leader. Its record can still be on
            // its way when another member's acceptor has said what is decided, so that one is waited for, as the library does.
            let decided = crate::consensus::live_decision_told(&ctx.agent_ctx, &slot, watch.told()).await;
            if let Some(decided) = decided
                && let Some(leader) = std::str::from_utf8(&decided.value).ok().and_then(|s| s.parse::<crate::NodeId>().ok()) {
                    let l = crate::Leadership::read(leader, &decided, &ctx.agent_ctx.node_id, received, term);
                    let basis = if converge && l.leader == ctx.agent_ctx.node_id { "decided" } else { "observed" };
                    return Json(json!({
                        "ok": true, "leader": l.leader.to_string(), "epoch": l.epoch.to_string(), "basis": basis,
                        "expires_at_ms": l.expires_at_ms,
                        "lease_ends_in_ms": l.deadline.map(|at| at.saturating_duration_since(received).as_millis() as u64),
                    })).into_response();
                }
            if converge && crate::consensus::won_too_late(&ctx.agent_ctx, &slot, &value) { return expired_before_grant_response(); }
            (StatusCode::CONFLICT, Json(json!({ "ok": false, "error": "superseded" }))).into_response()
        }
        crate::consensus::ConsensusResult::Timeout { ballots_tried, .. } =>
            (StatusCode::GATEWAY_TIMEOUT, Json(json!({ "ok": false, "error": format!("timeout after {ballots_tried} ballot(s)") }))).into_response(),
        crate::consensus::ConsensusResult::TopologyUnsatisfied { .. } =>
            (StatusCode::CONFLICT, Json(json!({ "ok": false, "error": "topology_unsatisfied" }))).into_response(),
        // Nothing was proposed, so there is no leader. Answering from the committed slot here
        // would hand back a *stale* winner from an earlier, differently-constituted election —
        // which is the failure this refusal exists to prevent, one level down.
        crate::consensus::ConsensusResult::ElectorateUnavailable {
            observed_members, declared_min, ..
        } => (StatusCode::CONFLICT, Json(json!({
            "ok": false,
            "error": "electorate_unavailable",
            "observed_members": observed_members,
            "declared_min": declared_min,
            "detail": if observed_members == 0 {
                "the group roster is empty (unknown or unjoined group) — an election needs \
                 members, and absence is not authority"
            } else {
                "this node sees fewer members than the group declares; its view is partial"
            },
        }))).into_response(),
        // This node is not in the group: it may not elect a leader for it, least of all itself.
        crate::consensus::ConsensusResult::NotAMember { group, .. } => not_a_member_response(&group),
        crate::consensus::ConsensusResult::ElectorateNotGoverned { group, .. } => electorate_not_governed_response(group.as_deref()),
        crate::consensus::ConsensusResult::ElectorateStale { group, epoch, seen_epoch, .. } => electorate_stale_response(&group, epoch, seen_epoch),
        crate::consensus::ConsensusResult::ElectorateMismatch { group, detail, .. } => electorate_mismatch_response(group.as_deref(), &detail),
        crate::consensus::ConsensusResult::ClockApart { detail, .. } => clock_apart_response(&detail),
    }
}

/// `DELETE /gateway/overlay/elect/{group}` — this node steps down as `group`'s leader (row A, C1).
///
/// Returns `{"ok": true}` when this node was the live leader and its release is on stable storage;
/// `404 not_leader` when nothing was released — the live leader this node sees is not itself, or the
/// slot's lifecycle record names a newer decision or is behind a higher decided ballot; `500
/// release_unrecorded` when the release was applied and gossiped but the WAL did not acknowledge it.
///
/// **Who may call it:** any principal holding `consensus:write` may step **this node** down from any
/// group it leads, and — through `POST /gateway/overlay/elect` — elect it with any `ttl_secs` or
/// `"permanent": true`. The scope is node-wide, not per group (`rbac.md`).
#[cfg(feature = "consensus")]
pub(super) async fn gw_overlay_elect_release(
    Path(group): Path<String>,
    State(ctx):  State<Arc<HttpCtx>>,
) -> impl IntoResponse {
    let value = Bytes::from(ctx.agent_ctx.node_id.to_string().into_bytes());
    match crate::consensus::release_decision_durable(&ctx.agent_ctx, &format!("leader/{group}"), &value).await {
        crate::consensus::ReleaseOutcome::Released => Json(json!({ "ok": true })).into_response(),
        crate::consensus::ReleaseOutcome::Refused =>
            (StatusCode::NOT_FOUND, Json(json!({ "ok": false, "error": "not_leader" }))).into_response(),
        // Applied and gossiped, not on stable storage: a crash may restore the leadership here.
        crate::consensus::ReleaseOutcome::Unrecorded =>
            (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({ "ok": false, "error": "release_unrecorded" }))).into_response(),
    }
}

/// **403 `not_a_member`**: this node is not in the named group's roster, so it did not propose.
/// A proposer counts its own vote toward a quorum drawn from the roster; from outside it that vote
/// is one the electorate does not contain (`ConsensusResult::NotAMember`). An authority refusal,
/// so 403 like `governed_group`, not the 409 of a roster that could not be established.
#[cfg(feature = "consensus")]
pub(super) fn not_a_member_response(group: &str) -> axum::response::Response {
    (StatusCode::FORBIDDEN, Json(json!({
        "ok": false,
        "error": "not_a_member",
        "group": group,
        "detail": "this node is not in the group's roster, so it may not propose to it — join the \
                   group first (POST /gateway/mesh/group, or /gateway/govern/group for a governed one)",
    }))).into_response()
}

/// **409 `electorate_stale`**: a member of the proposal's electorate answered for another epoch (P2). Nothing was
/// decided by this proposal; the electorate moved, and a retry reads the new one.
#[cfg(feature = "consensus")]
pub(super) fn electorate_stale_response(group: &str, epoch: u64, seen_epoch: u64) -> axum::response::Response {
    (StatusCode::CONFLICT, Json(json!({
        "ok": false, "error": "electorate_stale", "group": group, "epoch": epoch, "seen_epoch": seen_epoch,
    }))).into_response()
}

/// **409 `electorate_mismatch`**: the electorate and this node's view disagree (P2) — `detail` says how. Nothing was
/// proposed.
#[cfg(feature = "consensus")]
pub(super) fn electorate_mismatch_response(group: Option<&str>, detail: &str) -> axum::response::Response {
    (StatusCode::CONFLICT, Json(json!({
        "ok": false, "error": "electorate_mismatch", "group": group, "detail": detail,
    }))).into_response()
}

/// **409 `expired_before_grant`**: this call won, after its lease had run out. Nobody holds the slot.
fn expired_before_grant_response() -> axum::response::Response {
    (StatusCode::CONFLICT, Json(json!({ "ok": false, "error": "expired_before_grant",
        "detail": crate::ConsistencyError::ExpiredBeforeGrant.to_string() }))).into_response()
}

/// **503 `clock_apart`**: this node's clock does not agree with the electorate's, so nothing was proposed; `detail` says by how much. An operator's to put
/// right: trying again does not help before.
#[cfg(feature = "consensus")]
pub(super) fn clock_apart_response(detail: &str) -> axum::response::Response {
    (StatusCode::SERVICE_UNAVAILABLE, Json(json!({ "ok": false, "error": "clock_apart", "detail": detail }))).into_response()
}

/// **403 `electorate_not_governed`**: an exclusive outcome (a lock, a leader, a consistent write) was asked of a
/// scope with no electorate declaration — the whole cluster, or an undeclared group — on a node that requires one
/// (`consensus_require_electorate`, post-360 plan row P2). Nothing was proposed. An authority refusal, like
/// `not_a_member`: the fix is a governance act, not a retry.
#[cfg(feature = "consensus")]
pub(super) fn electorate_not_governed_response(group: Option<&str>) -> axum::response::Response {
    (StatusCode::FORBIDDEN, Json(json!({
        "ok": false,
        "error": "electorate_not_governed",
        "group": group,
        "detail": match group {
            Some(_) => "this group has no electorate declaration, and this node requires one for an exclusive \
                        outcome — declare it through POST /gateway/govern/electorate (govern:write)",
            None => "the whole cluster is not an electorate group, and this node requires one for an exclusive \
                     outcome — declare an electorate group with `exclusive_default`",
        },
    }))).into_response()
}

// ── Overlay: ordered log ──────────────────────────────────────────────────────

#[derive(Deserialize)]
pub(super) struct LogAppendBody { stream: String, value_b64: Option<String> }

/// One write from an overlay door — a consistent value after its commit, a log entry, a compaction's tombstone:
/// applied, **handed to the WAL** when the node persists, then gossiped — what `KvHandle::append`, `compact_log` and
/// `consistent_set` do through `kv_set` and `kv_delete` (ER11). Before, these doors applied and gossiped only, so a
/// node that exited without `shutdown()` lost what a client appended through the gateway and brought back what it
/// compacted. The rung is the buffered one at most (`append_try`).
pub(super) fn write_and_persist(ctx: &crate::agent::TaskCtx, key: Arc<str>, value: Bytes, tombstone: bool) {
    let update = crate::framing::make_gossip_update(&ctx.node_id, ctx.default_ttl, key, value, tombstone, &ctx.hlc);
    crate::store::apply_and_notify(&ctx.kv_state, &update); // apply, then persist (persistence.rs invariant 1)
    mycelium_core::ops::count_local_write(tombstone);
    if let Some(wal) = ctx.wal.get() {
        wal.append_try(crate::framing::sync_entry_from(&update));
    }
    crate::framing::dispatch_gossip_try_send(
        &ctx.gossip_txs,
        crate::framing::local_kv_wire_msg(ctx, update),
        ctx.node_id.id_hash(),
        crate::framing::ForwardHint::All,
        &ctx.kv_state.dropped_frames,
    );
}

/// `POST /gateway/overlay/log/append` — append to `stream`.
///
/// Body: `{"stream": "S", "value_b64": "V"}`.
/// Returns `{"hlc": N}`.
pub(super) async fn gw_overlay_log_append(
    State(ctx): State<Arc<HttpCtx>>,
    Json(body):  Json<LogAppendBody>,
) -> impl IntoResponse {
    use base64::Engine as _;
    if let Some(refused) = refuse_owned_stream(&body.stream) {
        return refused;
    }
    let value = if let Some(b64) = body.value_b64.as_deref() {
        match base64::engine::general_purpose::STANDARD.decode(b64) {
            Ok(v)  => Bytes::from(v),
            Err(_) => return (StatusCode::BAD_REQUEST, Json(json!({"error":"invalid base64 value"}))).into_response(),
        }
    } else {
        Bytes::new()
    };

    let hlc = ctx.agent_ctx.hlc.tick();
    // Salt with the node id so two nodes appending in the same wall-ms don't collide on one key
    // and silently drop an entry via LWW (audit 2026-07-15); HLC stays the first key segment.
    let node = &ctx.agent_ctx.node_id;
    let key: Arc<str> = Arc::from(format!("log/{}/{hlc:016x}/{node}", body.stream).as_str());
    write_and_persist(&ctx.agent_ctx, key, value, false);
    Json(json!({ "hlc": hlc })).into_response()
}

#[derive(Deserialize)]
pub(super) struct LogScanQuery { stream: String, from: Option<u64>, to: Option<u64> }

/// `GET /gateway/overlay/log/scan?stream=S&from=0&to=MAX` — range scan.
///
/// Returns `[{"hlc": N, "value_b64": "…"}]`. A stream a component owns (`cn/`, `wiki/`, `reason/`) is refused
/// 403 `protected_stream`, as the append and compact doors refuse it ([`refuse_owned_stream_read`]) — until
/// 2026-11-12 a `consensus:read` token read every one of them here.
pub(super) async fn gw_overlay_log_scan(
    Query(q):   Query<LogScanQuery>,
    State(ctx): State<Arc<HttpCtx>>,
) -> impl IntoResponse {
    use base64::Engine as _;
    if let Some(refused) = refuse_owned_stream_read(&q.stream) {
        return refused;
    }
    let from = q.from.unwrap_or(0);
    let to   = q.to.unwrap_or(u64::MAX);
    // `(hlc, key)`: the core's order (`KvHandle::scan_log`), so two same-HLC entries come back in the
    // same order on every node and every call (post-360 row E).
    let entries: Vec<LogEntry> = mycelium_core::log_cursor::rows_after(
            &ctx.agent_ctx.kv_state, &q.stream, &mycelium_core::log_cursor::LogPosition::Start)
        .into_iter()
        .filter(|r| r.hlc >= from && r.hlc < to)
        .map(|r| LogEntry { hlc: r.hlc, value: r.value })
        .collect();
    let arr: Vec<serde_json::Value> = entries.iter().map(|e| json!({
        "hlc":       e.hlc,
        "value_b64": base64::engine::general_purpose::STANDARD.encode(&e.value),
    })).collect();
    Json(arr).into_response()
}

#[derive(Deserialize)]
pub(super) struct LogCompactBody { stream: String, before_hlc: u64 }

/// `POST /gateway/overlay/log/compact` — tombstone entries with HLC < `before_hlc`.
pub(super) async fn gw_overlay_log_compact(
    State(ctx): State<Arc<HttpCtx>>,
    Json(body):  Json<LogCompactBody>,
) -> impl IntoResponse {
    if let Some(refused) = refuse_owned_stream(&body.stream) {
        return refused;
    }
    let prefix = format!("log/{}/", body.stream);
    for (k, _) in crate::store::scan_kv_prefix(&ctx.agent_ctx.kv_state, &prefix) {
        let suffix = k.strip_prefix(&prefix).unwrap_or("");
        if let Some(hlc) = suffix.split('/').next().and_then(|s| u64::from_str_radix(s, 16).ok())
            && hlc < body.before_hlc {
                write_and_persist(&ctx.agent_ctx, k, Bytes::new(), true);
            }
    }
    Json(json!({ "ok": true })).into_response()
}

#[derive(Deserialize)]
pub(super) struct LogSubscribeQuery { stream: String, since: Option<u64> }

/// `GET /gateway/overlay/log/subscribe?stream=S&since=0` — SSE stream of log entries. A stream a component
/// owns is refused 403 `protected_stream` with a JSON body, before a watcher is registered or an event sent
/// ([`refuse_owned_stream_read`]).
///
/// The core's contract ([`KvHandle::subscribe_log`](mycelium_core::KvHandle::subscribe_log), engineering review
/// ER8): every live entry at or after `since` is sent once per stream; the backlog and each batch in `(hlc, key)`
/// order, a late entry — a peer's at the same stamp, or one stamped below the last sent — when it arrives, so a
/// client can see a stamp lower than the one before. `since` is a floor, not a resume token. The stream's task
/// ends when the client disconnects (its receiver is dropped), at once, or when the node shuts down.
pub(super) async fn gw_overlay_log_subscribe(
    Query(q):   Query<LogSubscribeQuery>,
    State(ctx): State<Arc<HttpCtx>>,
) -> axum::response::Response {
    if let Some(refused) = refuse_owned_stream_read(&q.stream) {
        return refused;
    }
    let prefix      = format!("log/{}/", q.stream);
    let prefix_arc: Arc<str> = Arc::from(prefix.as_str());
    let mut watcher  = super::capability_ops::subscribe_prefix_on_kv(&ctx.agent_ctx.kv_state, Arc::clone(&prefix_arc));
    let mut shutdown = ctx.shutdown_rx.clone();
    let stream_name  = q.stream.clone();
    let kv_state     = Arc::clone(&ctx.agent_ctx.kv_state);
    // Comparisons only: a crafted `log/{stream}/ffffffffffffffff/…` entry (the key is any-node-writable) is
    // sent like any other and moves nothing — the `hlc + 1` floor it once overflowed or pinned is gone.
    let mut cursor   = mycelium_core::log_cursor::LiveCursor::new(q.since.unwrap_or(0));

    let (tx, rx) = tokio::sync::mpsc::channel::<Event>(256);
    tokio::spawn(async move {
        loop {
            for row in cursor.pending(&kv_state, &stream_name) {
                use base64::Engine as _;
                let data  = json!({
                    "stream":    stream_name,
                    "hlc":       row.hlc,
                    "value_b64": base64::engine::general_purpose::STANDARD.encode(&row.value),
                });
                tokio::select! {
                    sent = tx.send(Event::default().data(data.to_string())) => if sent.is_err() { return; },
                    _ = shutdown.wait_for(|v| *v) => return,
                }
                cursor.mark(&row);
            }
            tokio::select! {
                _ = tx.closed() => return,
                changed = watcher.changed() => if changed.is_err() { return; },
                _ = shutdown.wait_for(|v| *v) => return,
            }
        }
    });

    Sse::new(ReceiverStream::new(rx).map(Ok::<_, Infallible>)).keep_alive(KeepAlive::default()).into_response()
}

#[derive(Deserialize)]
#[cfg(feature = "consensus")]
pub(super) struct LogGroupSubscribeQuery { stream: String, group: String }

/// `GET /gateway/overlay/log/group/subscribe?stream=S&group=G` — **single-active, exact-once**
/// ordered log consumption over SSE.
///
/// **Contract:** at most one consumer of `(stream, group)` is active at a time; it receives every
/// entry in HLC order, exactly once, and another subscriber takes over if it dies (failover). This
/// is *not* a load-balanced work queue — the group does not share entries across active consumers.
/// (For competitive, load-balanced exactly-once *work distribution*, use the `mycelium-tuple-space`
/// companion, which claims each item atomically. A single advancing offset cannot do per-item
/// competitive consumption — that is a different pattern; see the `log-group vs work-queue` note.)
///
/// **How it's achieved (#149):** the claim `clog/{stream}/{group}/claim` is a **leased consensus
/// commitment** (`committed_lease_secs`). Because two near-simultaneous proposers can both
/// *optimistically* commit — each checks only its *local* committed view at commit time (the
/// ~40% double-acquire race) — the propose return is not trusted for exclusivity. Instead, after a
/// commit we read the **converged committed holder** (`live_committed_value`): commit-keys are
/// LWW-resolved by HLC, so exactly one holder converges, and only that node proceeds; losers stand
/// by *without releasing* (their losing commit is LWW-overwritten by the winner's — a tombstone
/// would clear the winner's claim). The winner drains with a **private local offset** (exact-once
/// by construction — no cross-consumer offset hand-off) and **renews the lease** while active; on
/// its death the lease lapses and a standby takes over (failover). The earlier code used a
/// bare-LWW "lock" (no mutual exclusion → every consumer drained the whole stream).
///
/// **A stream a component owns is refused** 403 `protected_stream` ([`refuse_owned_stream_read`]) before the
/// claim is proposed: this door would otherwise read the stream *and* write a consensus claim and a position
/// under `clog/{stream}/…` for it, both under `consensus:read`.
#[cfg(feature = "consensus")]
pub(super) async fn gw_overlay_log_group_subscribe(
    Query(q):   Query<LogGroupSubscribeQuery>,
    State(ctx): State<Arc<HttpCtx>>,
) -> axum::response::Response {
    if let Some(refused) = refuse_owned_stream_read(&q.stream) {
        return refused;
    }
    Sse::new(log_group_events(Arc::clone(&ctx.agent_ctx), q.stream, q.group).map(|data| Ok::<_, Infallible>(Event::default().data(data.to_string()))))
        .keep_alive(KeepAlive::default())
        .into_response()
}

/// The event stream behind `GET /gateway/overlay/log/group/subscribe`: each item is one entry's data object.
#[cfg(feature = "consensus")]
pub(super) fn log_group_events(
    task_ctx:    Arc<TaskCtx>,
    stream_name: String,
    group_name:  String,
) -> impl futures_util::Stream<Item = serde_json::Value> {
    use mycelium_core::log_cursor;
    // False once this consumer has lost the claim: what is still queued is not handed on (nor
    // recorded) — the next holder delivers it.
    let active      = Arc::new(std::sync::atomic::AtomicBool::new(true));
    let still_active = Arc::clone(&active);
    let (record_ctx, record_stream, record_group) = (Arc::clone(&task_ctx), stream_name.clone(), group_name.clone());
    let consumer = log_consumer(&task_ctx);
    // Checked again as each entry is handed on: a client too slow to drain the channel stalls the task's
    // send, and with it the lease renewal — a lease that lapsed meanwhile may be another consumer's now.
    let claim_check = (Arc::clone(&task_ctx), format!("clog/{stream_name}/{group_name}/claim"),
                       consumer.clone());

    let (rx, _task) = log_group_task(task_ctx, stream_name, group_name, consumer, active, 64, LOG_CLAIM_LEASE);

    ReceiverStream::new(rx)
        .take_while(move |_| {
            let (ctx, slot, holder) = &claim_check;
            still_active.load(std::sync::atomic::Ordering::Acquire)
                && crate::consensus::live_committed_value(&ctx.kv_state, slot)
                    .as_deref() == Some(holder.as_ref())
        })
        .map(move |(data, row)| {
            // Post-360 row E: the position moves as the stream hands the entry to the connection, not
            // when it was queued — an entry queued (up to 64) or in flight when the stream dropped is
            // the next holder's to send.
            log_cursor::record(&record_ctx.core, &record_stream, &record_group, &row);
            data
        })
}

/// One consumer's claim value, `{node}:{mark}{nonce}`, the mark this start's own: two consumers of one group at one node are two, and
/// the second waits as one at another node does.
#[cfg(feature = "consensus")]
pub(super) fn log_consumer(ctx: &TaskCtx) -> Bytes {
    let draw = crate::agent::consensus_handle::lock_nonce;
    Bytes::from(format!("{}{:016x}", consumers_of(ctx, ctx.soft_state_gate.claim_mark(draw)), draw()))
}

/// What the claim values of this node's consumers begin with, for the start with this mark.
#[cfg(feature = "consensus")]
fn consumers_of(ctx: &TaskCtx, mark: u64) -> String { format!("{}:{mark:016x}", ctx.node_id) }

/// Releases a consumer's claim when its task ends, if this node reads it as decided for that consumer: the next one, and the
/// same client when it comes back, need not wait for the lease to run out.
#[cfg(feature = "consensus")]
struct LogClaim { ctx: Arc<TaskCtx>, slot: String, consumer: Bytes }

#[cfg(feature = "consensus")]
impl LogClaim {
    fn new(ctx: &Arc<TaskCtx>, slot: String, consumer: Bytes) -> Self {
        ctx.soft_state_gate.claimed();
        Self { ctx: Arc::clone(ctx), slot, consumer }
    }
}

#[cfg(feature = "consensus")]
impl Drop for LogClaim {
    fn drop(&mut self) {
        // Not while unwinding: under a replay the reading can diverge, and a second panic ends the process. The lease ends the claim.
        if !std::thread::panicking() { release_if(&self.ctx, &self.slot, |held| *held == self.consumer); }
        self.ctx.soft_state_gate.given_back();
    }
}

/// How long a claim that is being decided when this node leaves may take: it is released then, and one that was given up could still
/// be carried through by another node's proposer, and stand for a lease with nobody behind it.
#[cfg(feature = "consensus")]
const LEAVE_CLAIM_MS: u64 = 1_000;

/// Release `slot`'s live decision if its value is one that `ours` knows.
#[cfg(feature = "consensus")]
fn release_if(ctx: &TaskCtx, slot: &str, ours: impl FnOnce(&Bytes) -> bool) {
    if let crate::consensus_life::SlotView::Top(top) =
        crate::consensus_life::read_slot(&ctx.kv_state, slot, mycelium_core::sim_seam::wall_now_ms())
        && !top.ended && top.value.as_ref().is_some_and(ours) {
            crate::consensus::release_envelope_try(ctx, slot, &top.env);
    }
}

/// This node's consumers give their claims back, for a shutdown: before its flush, so that the release reaches the others and a
/// consumer at another node need not wait for the lease to run out. Called with the soft-state gate closed, which ends every consumer
/// here, each with its stream. A claim or a renewal under way is decided first, or given up after [`LEAVE_CLAIM_MS`], so that none
/// commits after the release; one given up can still be carried through by another node's proposer, and stands for its lease then.
/// Waits `at_most` that long, and answers how long it was. At once on a node that never had a consumer.
#[cfg(feature = "consensus")]
pub(crate) async fn leave_log_groups(ctx: &Arc<TaskCtx>, at_most: Duration) -> Duration {
    use mycelium_core::sim_seam::{deadline_ms, fence, mono_instant, FENCE_GIVEN_BACK};
    let Some(mark) = ctx.soft_state_gate.claims_marked() else { return Duration::ZERO };
    let began = mono_instant();
    if ctx.soft_state_gate.has_claims() {
        let ms = u64::try_from(at_most.as_millis()).unwrap_or(u64::MAX).min(LEAVE_CLAIM_MS + 500);
        if deadline_ms("clog/given-back", ms).unless(ctx.soft_state_gate.claims_given_back()).await.is_none() {
            tracing::warn!("shutdown: a log group's consumer did not give its claim back in time; its lease ends it");
        }
        fence(FENCE_GIVEN_BACK).await;
    }
    // A last look, also with no consumer left: one's proposal can carry another's value through after that other has ended, and then
    // nobody else gives it back. By the committed key and by the record, since either can come first.
    let ours = consumers_of(ctx, mark);
    let mine = |value: &Bytes| value.starts_with(ours.as_bytes());
    let mut slots = std::collections::BTreeSet::new();
    let kept = crate::consensus::consensus_ns::COMMITTED;
    for (key, value) in crate::store::scan_kv_prefix(&ctx.kv_state, &format!("{kept}clog/")) {
        if mine(&value) { slots.insert(key[kept.len()..].to_string()); }
    }
    let records = format!("{}{}", crate::consensus_life::LIFE_PREFIX, crate::consensus_life::escape_slot("clog/"));
    for (_, record) in crate::store::scan_kv_prefix(&ctx.kv_state, &records) {
        if let Some(env) = crate::consensus_life::Envelope::decode(&record)
            && env.value.as_ref().is_some_and(mine) { slots.insert(env.slot); }
    }
    for slot in slots { release_if(ctx, &slot, mine); }
    began.elapsed()
}

/// The lease of a log group's claim, renewed every third of it.
#[cfg(feature = "consensus")]
const LOG_CLAIM_LEASE: Duration = Duration::from_secs(30);

/// The task behind [`log_group_events`], over a channel of `capacity`: it claims the group, then queues the
/// group's entries in order. It ends when the client goes, the claim is lost, its lease ends, or the node shuts down — a send to a
/// client that has stopped reading included (raced against shutdown, as #969's `watch_capabilities`; before, a full
/// channel held the task past shutdown, and an idle or standing-by task looped on, re-proposing its claim).
#[cfg(feature = "consensus")]
pub(super) fn log_group_task(
    task_ctx:    Arc<TaskCtx>,
    stream_name: String,
    group_name:  String,
    holder:      Bytes,
    active:      Arc<std::sync::atomic::AtomicBool>,
    capacity:    usize,
    lease:       Duration,
) -> (tokio::sync::mpsc::Receiver<(serde_json::Value, mycelium_core::log_cursor::LogRow)>, tokio::task::JoinHandle<()>) {
    use mycelium_core::log_cursor::{self, LogPosition, LogRow};
    use mycelium_core::sim_seam::{deadline_ms, deadline_ms_from, sleep_ms, within, Deadline, First};
    let kv_state    = Arc::clone(&task_ctx.kv_state);
    let mut shutdown = task_ctx.shutdown_tx.subscribe();
    let (tx, rx) = tokio::sync::mpsc::channel::<(serde_json::Value, LogRow)>(capacity);
    let claim_slot = format!("clog/{stream_name}/{group_name}/claim");
    // One claim value for the consumer's life (`log_consumer`, no expiry inside it), so a re-propose is the
    // "same value" the lease path re-endorses; the lease governs expiry + failover. Counted from here, and not from the task's first
    // turn, which a busy machine gives it late: a shutdown in between would not wait for it.
    let claim = LogClaim::new(&task_ctx, claim_slot.clone(), holder.clone());
    let task = tokio::spawn(async move {
        let _claim = claim;
        let lease_secs = lease.as_secs().max(1);
        // When this consumer must stop: the end of the lease that was decided, whatever a renewal in flight will come to
        // (#1201). A claim won again after that is a new one, and another consumer may have moved the group's position. The rule is
        // `consensus::lease_deadline`'s, the earlier of two ends, here as two bounds: neither length is taken from what is left on
        // the machine's clock, so a recording and its replay ask for the same waits (#833).
        struct Held { token: u64, term: Deadline, end: Deadline }
        let claimed = |term: Deadline| {
            let held = crate::consensus::live_decision(&kv_state, &claim_slot).filter(|d| d.value == holder)?;
            let from = mycelium_core::sim_seam::mono_instant();
            // A record with no end is no claim this task makes.
            let left = held.expires_at_ms?.saturating_sub(mycelium_core::sim_seam::wall_now_ms());
            Some(Held { token: held.token, term, end: deadline_ms_from("clog/lease", from, left) })
        };
        // A single active consumer is an exclusive outcome (P2): flagged, and decided where the locks are.
        let mk_cfg = || crate::consensus::ConsensusConfig {
            committed_lease_secs: Some(lease_secs),
            safety_sensitive: true,
            counted_here: true, // a claim another proposer carried through is renewed on the next pass, by votes counted here
            ..crate::consensus::ConsensusConfig::default()
        };

        // Exact-once across a consumer group = a SINGLE active consumer (issue #149). The claim is a
        // *leased* consensus commitment. Two near-simultaneous proposers can both *optimistically*
        // commit (each checks only its local committed view at commit time), so the propose return
        // cannot be trusted for exclusivity — that is the ~40% double-acquire race. But the
        // commit-keys are LWW-resolved by HLC, so the CONVERGED holder is deterministic: propose,
        // let it converge, then read the authoritative committed holder. Exactly one wins; losers
        // stand by WITHOUT releasing (their losing commit is LWW-overwritten by the winner's —
        // tombstoning would clear the winner's claim). The lease gives failover if the holder dies.
        // This node has begun its shutdown, which waits until its consumers have given their claims back (`leave_log_groups`): none is
        // taken or renewed after that. The shutdown signal comes later, after the flush.
        let leaving = || task_ctx.soft_state_gate.is_closed();
        // A claim or a renewal, which has a little time to be decided once the node leaves.
        let propose = || async {
            tokio::select! { biased;
                decided = overlay_exclusive_propose(&task_ctx, &claim_slot, holder.clone(), mk_cfg()) => Some(decided),
                _ = async {
                    task_ctx.soft_state_gate.leaving().await;
                    mycelium_core::sim_seam::sleep_ms("clog/leave", LEAVE_CLAIM_MS).await;
                } => None,
            }
        };
        let mut held = loop {
            if tx.is_closed() || *shutdown.borrow() || leaving() { return; }
            let term = deadline_ms("clog/term", lease_secs * 1_000);
            let won = matches!(
                propose().await.map(crate::consensus::outcome),
                Some(crate::consensus::ConsensusResult::Committed { .. }),
            );
            if won {
                tokio::select! { biased;
                    _ = task_ctx.soft_state_gate.leaving() => return,
                    _ = sleep_ms("clog/converge", 1_000) => {} // let the winning commit converge
                }
                if let Some(claim) = claimed(term) { break claim; }
            }
            // Lost the race, or a live lease is held elsewhere — stand by; retry after it may lapse.
            tokio::select! { biased;
                _ = task_ctx.soft_state_gate.leaving() => return,
                _ = sleep_ms("clog/stand-by", 500) => {}
            }
        };

        // Resume from the group's recorded position (LWW read; the sole holder is the only writer),
        // `(hlc, key)` — the order the core sorts a log by (post-360 row E, `log_cursor`). The
        // position below is this task's *queued* position; the recorded one moves only as the stream
        // hands an entry on (the `map` after the channel).
        let mut position: LogPosition = log_cursor::read_position(&kv_state, &stream_name, &group_name);
        let renewal = || deadline_ms("clog/renew", (lease / 3).as_millis() as u64);
        let mut renew = renewal();
        // Nothing more is handed on, what is queued included.
        let stop = || active.store(false, std::sync::atomic::Ordering::Release);
        /// What a pass waited for.
        enum Pass { Sent, Idle, ClientGone, Leaving }

        loop {
            if *shutdown.borrow() { return; }
            let next = log_cursor::rows_after(&kv_state, &stream_name, &position).into_iter().next();
            let after = next.as_ref().map(LogPosition::past);
            let pass = async {
                let Some(row) = next else {
                    // Idle: the drain loop otherwise only notices a disconnected client via a failed
                    // `tx.send`, which never fires while the stream is idle — so the task looped forever
                    // RENEWING the exclusive `clog/{stream}/{group}/claim` lease, permanently blocking
                    // failover to a standby consumer (audit 2026-07-15 pass 4). Check the channel here so a
                    // client that disconnects during an idle stream releases the claim.
                    if tx.is_closed() { return Pass::ClientGone; }
                    return tokio::select! { biased;
                        _ = task_ctx.soft_state_gate.leaving() => Pass::Leaving,
                        _ = sleep_ms("clog/idle", 100) => Pass::Idle,
                    };
                };
                use base64::Engine as _;
                let data = json!({
                    "stream":    stream_name,
                    "hlc":       row.hlc,
                    "value_b64": base64::engine::general_purpose::STANDARD.encode(&row.value),
                });
                tokio::select! { biased;
                    _ = task_ctx.soft_state_gate.leaving() => Pass::Leaving,
                    sent = crate::agent::capability_ops::send_unless_shutdown(&tx, (data, row), &mut shutdown) =>
                        if sent { Pass::Sent } else { Pass::ClientGone },
                }
            };
            // The lease's end first, then the renewal: a bound that is due comes before the next entry.
            match within(&mut [&mut held.term, &mut held.end, &mut renew], pass).await {
                // Moved only for an entry that was queued: one that a bound cut off is read again.
                First::Other(Pass::Sent) => if let Some(after) = after { position = after; },
                First::Other(Pass::Idle) => {}
                First::Other(Pass::ClientGone) => return,
                First::Other(Pass::Leaving) => return stop(),
                First::Ran(2) => {
                    // Renew the lease while active (re-propose the SAME holder value → re-endorsed while
                    // live; a different proposer is superseded). If we somehow lost the claim (a partition
                    // let another win), stop — a single active consumer is the invariant.
                    // It stops at the end of its lease all the same: a renewal can take longer than what is left.
                    let term = deadline_ms("clog/term", lease_secs * 1_000);
                    let proposed = async {
                        tokio::select! { biased;
                            _ = crate::agent::capability_ops::await_shutdown(&mut shutdown) => {}
                            _ = propose() => {}
                        }
                    };
                    if let First::Ran(_) = within(&mut [&mut held.term, &mut held.end], proposed).await { return stop(); }
                    let Some(now) = claimed(term) else { return stop() };
                    held = if now.token == held.token {
                        // Not decided: the same lease, which no clock that was set back makes longer.
                        Held { token: held.token, term: held.term, end: held.end.sooner(now.end) }
                    } else { now };
                    renew = renewal();
                }
                First::Ran(_) => return stop(),
            }
        }
    });
    (rx, task)
}

// ── Overlay: reliable delivery ────────────────────────────────────────────────

#[derive(Deserialize)]
pub(super) struct EmitReliableBody {
    target:       String,
    kind:         String,
    payload_b64:  Option<String>,
    timeout_secs: Option<u64>,
    /// Adopter-surface Y11: the causal fields (`correlation`, `parent`), read only when an exposure rule selects
    /// `overlay.emit_reliable`.
    #[serde(default, rename = "_meta")]
    meta:         Option<serde_json::Value>,
}

/// `POST /gateway/overlay/emit_reliable` — send with explicit ACK.
///
/// Body: `{"target": "IP:PORT", "kind": "K", "payload_b64": "V", "timeout_secs": 5}`, and `_meta` with the causal
/// fields where an exposure rule selects `overlay.emit_reliable` (Y11).
/// Returns `{"ack": "acknowledged" | "timeout"}`.
pub(super) async fn gw_overlay_emit_reliable(
    State(ctx): State<Arc<HttpCtx>>,
    caller: Option<Extension<ResolvedPrincipal>>,
    Json(body):  Json<EmitReliableBody>,
) -> impl IntoResponse {
    use base64::Engine as _;
    let caller = caller.map(|Extension(c)| c);
    let target: crate::node_id::NodeId = match body.target.parse() {
        Ok(n)  => n,
        Err(_) => return (StatusCode::BAD_REQUEST, Json(json!({"error":"invalid target node id"}))).into_response(),
    };
    let payload = if let Some(b64) = body.payload_b64.as_deref() {
        match base64::engine::general_purpose::STANDARD.decode(b64) {
            Ok(v)  => Bytes::from(v),
            Err(_) => return (StatusCode::BAD_REQUEST, Json(json!({"error":"invalid base64 payload"}))).into_response(),
        }
    } else {
        Bytes::new()
    };
    let timeout = Duration::from_secs(body.timeout_secs.unwrap_or(5).clamp(1, 300));
    let kind: Arc<str> = Arc::from(body.kind.as_str());
    // Closure plan C1: a raw route never carries protected work around the door that checks it. A companion's kind
    // was already refused by the auth layer unless the token holds the companion's family scope (external review
    // 2026-10-31 F1, `authz::companion_kind_gate`): a kind sent here can reach an `rpc_rx` receiver for it.
    if let Some(refused) = refuse_protected_kind(&ctx.agent_ctx.config, &kind) {
        return refused;
    }

    // Adopter-surface Y11: decided only when an exposure rule selects `overlay.emit_reliable` on this kind, the body's
    // `_meta` its causal fields.
    let params = match &body.meta {
        Some(m) => json!({ "_meta": m }),
        None => json!({}),
    };
    let door = crate::agent::door::decide(
        &ctx.agent_ctx, crate::agent::door::DoorActor::Caller(caller.as_ref()), crate::agent::door::OP_OVERLAY_EMIT_RELIABLE,
        &crate::agent::door::signal_resource(&kind), &params, "gateway:overlay/emit_reliable", None,
    ).await;
    let pass = match door {
        Ok(p) => p,
        Err(r) => return crate::agent::door::refusal_response(&r),
    };
    // #708's review, finding 1: a reliable emit of a companion's door kind runs that door's decision as well, always —
    // a take rule stricter than the overlay's, or an evaluator denying the take, still applies (round 3: one act, two
    // records and two counts when both doors are selected).
    // The kind's door refusing ends the call before anything was sent: the overlay's pass gives its use back and records
    // that nothing happened (deprecations §181). The kind's decision is handed the overlay's pass, so a grant both would
    // claim is claimed once — which fires only if both decide the same operation and resource; here they decide
    // different ones, and possession binds both, so a grant establishes at one of them only.
    let kind_door = match crate::agent::door::decide_raw(&ctx.agent_ctx, caller.as_ref(), &kind, &payload, &params, "gateway:overlay/emit_reliable", Some(&pass)).await {
        Ok(p) => p,
        Err(r) => {
            pass.give_back_unsent("kind_door_refused").await;
            pass.finish(crate::agent::door::DoorOutcome::Nothing).await;
            return crate::agent::door::refusal_response(&r);
        }
    };
    let dispatched = gateway_caller::gateway_rpc_call(&ctx.agent_ctx, caller.as_ref(), target, kind, payload, timeout).await;
    let outcome = super::mesh::door_outcome(&dispatched);
    // The gateway's own refusal before sending ran nothing: a grant's use either door claimed is given back (§181).
    pass.give_back_if_refused_before_sending(&dispatched).await;
    pass.finish(outcome).await;
    if let Some(p) = kind_door {
        p.give_back_if_refused_before_sending(&dispatched).await;
        p.finish(outcome).await;
    }
    match dispatched {
        Ok(_) => Json(json!({ "ack": "acknowledged" })).into_response(),
        Err(GatewayDispatchError::Rpc(super::rpc::RpcError::Timeout | super::rpc::RpcError::CalleeRestarted)) => Json(json!({ "ack": "timeout" })).into_response(),
        // #864: a request never handed on is unacknowledged too, read here as `emit_reliable` reads it in process (its
        // `AckResult` has two values): `timeout`, the safe direction, never a false negative (the maintainer's decision,
        // #865's review). This route does answer the gateway's other refusals before sending as 4xx/5xx
        // (`dispatch_refused`), so `503 not_sent` here, telling a caller a retry is safe, is a possible follow-up
        // (`docs/design/gateway-own-flood.md`). `GET /stats` `rpc_requests.not_sent` counts it.
        Err(GatewayDispatchError::NotSent | GatewayDispatchError::Busy) => Json(json!({ "ack": "timeout" })).into_response(),
        Err(e) => dispatch_refused(e),
    }
}
