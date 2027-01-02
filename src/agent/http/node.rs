//! The node-level routes: the public probes (`/health`, `/ready`, `/stats`, `/metrics`, `/bulk/{id}`) and
//! the gated `/consensus/{*slot}`.

use super::*;

// ── Handlers ─────────────────────────────────────────────────────────────────

/// `GET /metrics` — Prometheus text-format scrape endpoint.
///
/// Available when the `metrics` cargo feature is enabled. Returns
/// `text/plain; version=0.0.4` as expected by Prometheus scrapers.
/// When the feature is disabled, returns 404.
pub(super) async fn metrics_handler(State(ctx): State<Arc<HttpCtx>>) -> impl IntoResponse {
    #[cfg(feature = "metrics")]
    {
        // The staleness gauge is shown, and valued, from one view taken now (deprecations §190). With no peer heard,
        // staleness is unknown and the `0` a gauge holds would read as the freshest view in the fleet; the recorder
        // cannot unset a gauge, so the sample is left out of the scrape. With a peer heard, the gauge is set from this
        // view before rendering — the last detector tick's value may be from before the node was isolated (#902's
        // review).
        let vc = crate::agent::emergent::compute_view_confidence(&ctx.agent_ctx);
        if vc.staleness_known() {
            metrics::gauge!("mycelium_emergent_max_staleness_ms").set(vc.max_staleness_ms as f64);
        }
        // Read at the scrape: a loop that is dead publishes nothing itself.
        for (kind, dead) in ctx.agent_ctx.loops.dead(running(&ctx)) {
            metrics::gauge!("gossip_loops_dead", "loop" => kind).set(dead as f64);
        }
        let mut body = ctx.prometheus.render();
        if !vc.staleness_known() {
            body = without_metric(&body, "mycelium_emergent_max_staleness_ms");
        }
        (
            StatusCode::OK,
            [(axum::http::header::CONTENT_TYPE, "text/plain; version=0.0.4")],
            body,
        ).into_response()
    }
    #[cfg(not(feature = "metrics"))]
    {
        let _ = ctx;
        (StatusCode::NOT_FOUND, "metrics feature not enabled").into_response()
    }
}

/// The Prometheus text `body` without the metric `name`: its `# HELP` and `# TYPE` lines and every sample of it.
#[cfg(feature = "metrics")]
fn without_metric(body: &str, name: &str) -> String {
    let named = |rest: &str| rest.strip_prefix(name).is_some_and(|r| r.starts_with([' ', '{']));
    body.lines()
        .filter(|l| {
            let meta = l.strip_prefix("# HELP ").or_else(|| l.strip_prefix("# TYPE "));
            !named(meta.unwrap_or(l))
        })
        .flat_map(|l| [l, "\n"])
        .collect()
}

/// Whether the node still runs: a loop that ended because it is stopping is no dead loop.
fn running(ctx: &HttpCtx) -> bool {
    !*ctx.agent_ctx.shutdown_tx.borrow()
}
/// **The generation of the HTTP API**, which `GET /health` tells anyone: the major version whose routes and answers this node has. An SDK
/// reads it before its first call and refuses another one. The node's exact version is not here: who reaches the port would learn it.
pub(crate) const API_GENERATION: u32 = 3;

pub(super) async fn health_handler(State(ctx): State<Arc<HttpCtx>>) -> impl IntoResponse {
    // The WAL writer's state, so a writer refusing appends after a failed write is visible here and
    // not only in the log (the adversarial review of #584). Liveness is unchanged: the process is
    // alive, and the body says what its disk is doing.
    let persistence = match ctx.agent_ctx.wal.get() {
        None => json!({ "configured": false }),
        Some(wal) => {
            let reason = wal.refusing_appends();
            json!({
                "configured": true,
                "wal_refusing_appends": reason.is_some(),
                "reason": reason,
                "dropped_appends": wal.dropped_appends(),
                "uncovered_drops": wal.uncovered_drops(),
                "inbound_in_flight": wal.inbound_in_flight(),
            })
        }
    };
    let [(_, shards), (_, gc), (_, monitor)] = ctx.agent_ctx.loops.dead(running(&ctx));
    #[allow(unused_mut)]
    let mut body = json!({
        "status":  "ok",
        "api":     API_GENERATION,
        "node_id": ctx.agent_ctx.node_id.to_string(),
        "persistence": persistence,
        // A loop that ended while the node runs: nothing starts it again but a restart of the node.
        "loops": { "dead_shards": shards, "gc_alive": gc == 0, "health_monitor_alive": monitor == 0 },
    });
    // Alive, and perhaps soon believed by nobody: `status` stays, as for the disk.
    #[cfg(feature = "tls")]
    if let Some((ends, end)) = crate::agent::renewal::own_end(&ctx.agent_ctx) {
        let days = crate::agent::renewal::days_left(ends, mycelium_core::sim_seam::wall_now_ms());
        body["certificate"] = json!({ "state": end.as_str(), "ends_ms": ends, "days_left": days });
    }
    Json(body)
}

/// Readiness probe: returns 200 once soft-state keys (capabilities, locality)
/// have been written to the local store after startup or restart.
/// Returns 503 while WAL replay is still pending or the first advertisement
/// tick has not yet fired.
///
/// Use `/health` for liveness; use `/ready` before routing traffic. Ready = the node has completed
/// startup and serves KV/signals/membership; capability discovery gossips independently and does not
/// gate readiness (so a node advertising no soft state is still ready — audit 2026-07-15 pass 4).
pub(super) async fn ready_handler(State(ctx): State<Arc<HttpCtx>>) -> impl IntoResponse {
    if ctx.agent_ctx.soft_state_advertised.load(std::sync::atomic::Ordering::Acquire) {
        (StatusCode::OK, Json(json!({ "status": "ready", "node_id": ctx.agent_ctx.node_id.to_string() }))).into_response()
    } else {
        (StatusCode::SERVICE_UNAVAILABLE, Json(json!({ "status": "starting", "node_id": ctx.agent_ctx.node_id.to_string() }))).into_response()
    }
}

/// `GET /bulk/{corr_id}`
///
/// Serves a staged bulk-call payload by nonce (hex-encoded 16-char string).
/// Used by the `bulk_serve` target to fetch the caller's staged data over HTTP.
/// Returns 200 + raw bytes on hit, 404 when the nonce is not found.
pub(super) async fn bulk_staging_handler(
    Path(corr_id): Path<String>,
    State(ctx):    State<Arc<HttpCtx>>,
) -> impl IntoResponse {
    let nonce = match u64::from_str_radix(corr_id.trim_start_matches("0x"), 16) {
        Ok(n)  => n,
        Err(_) => return StatusCode::BAD_REQUEST.into_response(),
    };
    match ctx.agent_ctx.bulk_transport.get(nonce) {
        Some(bytes) => (StatusCode::OK, bytes.to_vec()).into_response(),
        None        => StatusCode::NOT_FOUND.into_response(),
    }
}

/// `GET /consensus/{*slot}` — inspect the committed value and current ballot for a slot.
///
/// Returns `{"slot": "…", "committed": "<base64>" | null, "ballot": <u64>,
/// "lease_ms": <u64> | null, "lease_expired": <bool>}`.
/// `committed` is the **live** value: `null` when nothing has been committed
/// yet *or* when an epoch lease has expired (the slot has reopened —
/// `lease_expired: true` distinguishes the two). `ballot` reflects the highest
/// ballot number seen for that slot (0 = never proposed).
///
/// Behind the gateway's bearer-then-scope layer (`consensus:read`), like `/gateway/*` — open only where the
/// gateway is. It reads an application's slots, a lock's (`lock/{name}`) and a leader's (`leader/{group}`) — the
/// operator's read of a holder. A **component-owned** slot — `cn/…` (a commitment's award), `clog/…` (a consumer
/// group's claim), `electorate/…`, `ae-seat/…`, `capauthz/…`, and `consistent/{key}` for an owned `{key}` — is
/// **403** `protected_slot` whatever the token's scopes, before the store is read, so the answer is the same
/// whether or not anything was decided there (`refuse_owned_slot_read`, over `SLOT_FAMILIES`). The slot is the
/// path tail, percent-decoded by the extractor before it is classified.
#[cfg(feature = "consensus")]
pub(super) async fn consensus_slot_handler(
    Path(slot):   Path<String>,
    State(ctx):   State<Arc<HttpCtx>>,
) -> axum::response::Response {
    use base64::Engine as _;
    if let Some(refused) = refuse_owned_slot_read(&slot) {
        return refused;
    }
    let lease_key     = format!("{}{}", crate::consensus::consensus_ns::LEASE,     slot);
    let ballot_key    = format!("{}{}", crate::consensus::consensus_ns::BALLOT,    slot);
    let live = crate::consensus::live_committed_value(&ctx.agent_ctx.kv_state, &slot);
    let store = ctx.agent_ctx.kv_state.store.pin();
    let committed_b64 = live
        .map(|b| base64::engine::general_purpose::STANDARD.encode(&b));
    // `lease_expired` exactly when the slot's top record has ended (released, or its lease past): not when a live top's large
    // value has not arrived, and not for a slot whose record is not here.
    let lease_expired = matches!(
        crate::consensus_life::read_slot(&ctx.agent_ctx.kv_state, &slot, mycelium_core::sim_seam::wall_now_ms()),
        crate::consensus_life::SlotView::Top(t) if t.ended);
    let lease_ms = store.get(lease_key.as_str())
        .and_then(|e| e.data.clone())
        .and_then(|b| crate::consensus::decode_lease_ms(&b));
    let ballot: u64 = store.get(ballot_key.as_str())
        .and_then(|e| e.data.clone())
        .map(|b| crate::consensus::decode_ballot(&b))
        .unwrap_or(0);
    Json(json!({
        "slot":          slot,
        "committed":     committed_b64,
        "ballot":        ballot,
        "lease_ms":      lease_ms,
        "lease_expired": lease_expired,
    })).into_response()
}

pub(super) async fn stats_handler(State(ctx): State<Arc<HttpCtx>>) -> impl IntoResponse {
    let kv = &ctx.agent_ctx.kv_state;
    let task_count = ctx.agent_ctx.task_handles
        .lock().unwrap_or_else(|e| e.into_inner())
        .len();
    let mut body = json!({
        "node_id":       ctx.agent_ctx.node_id.to_string(),
        "cluster_name":  ctx.agent_ctx.config.cluster_name,
        // Live entries, and the tombstones held beside them (deprecations §188: `store_entries` counted both).
        "store_entries": kv.live_count.load(std::sync::atomic::Ordering::SeqCst),
        "store_tombstones": crate::store::tombstone_count(kv),
        // SWIM membership-view size — the map the de-pin reads; the direct diagnostic
        // for connection-fan-out / scale behaviour (small here ⇒ de-pin precondition unmet).
        "peers":         ctx.agent_ctx.peers.pin().len(),
        "dropped_frames": kv.dropped_frames.load(std::sync::atomic::Ordering::Relaxed),
        // #867: a peer writer's batch whose write failed or was interrupted (may have arrived: not a drop), and the
        // frames dropped as a writer stopped (a subset of `dropped_frames`).
        "frames_fate_unknown": ctx.agent_ctx.transport_bounds.frames_fate_unknown.load(std::sync::atomic::Ordering::Relaxed),
        "frames_dropped_on_evict": ctx.agent_ctx.transport_bounds.frames_dropped_on_evict.load(std::sync::atomic::Ordering::Relaxed),
        // #895: dials refused because the socket connected to itself (a down peer's port on this host).
        "outbound_self_connects_refused": ctx.agent_ctx.transport_bounds.outbound_self_connects_refused.load(std::sync::atomic::Ordering::Relaxed),
        "individual_flood_fallbacks": kv.individual_flood_fallbacks.load(std::sync::atomic::Ordering::Relaxed),
        "task_count":    task_count,
        "commit_conflicts": ctx.agent_ctx.commit_conflicts
            .load(std::sync::atomic::Ordering::Relaxed),
        "consensus_decided_floor_anomalies": ctx.agent_ctx.decided_floor_anomaly_slots.pin().len() as u64
            + ctx.agent_ctx.decided_floor_anomalies_unrecorded.load(std::sync::atomic::Ordering::Relaxed),
        "consensus_ballot_space_exhausted": ctx.agent_ctx.ballot_space_exhausted
            .load(std::sync::atomic::Ordering::Relaxed),
        "sys_namespace_violations": ctx.agent_ctx.sys_namespace_violations
            .load(std::sync::atomic::Ordering::Relaxed),
        // Inbound KV entries stamped beyond `max_clock_drift_ms`, and the door each came through. Zero when the bound is 0.
        "kv_future_stamps": ctx.agent_ctx.transport_bounds.kv_future_stamps(),
        "kv_future_stamps_by_door": mycelium_core::bounds::StampDoor::ALL.iter()
            .map(|d| (d.name().to_string(), json!(ctx.agent_ctx.transport_bounds.kv_future_stamps_at(*d))))
            .collect::<serde_json::Map<String, serde_json::Value>>(),
        // Closure plan C5: frames the gossip read loop refused because their origin is a removed member —
        // the total, and the frame each was (`ping`, `state_request`, `signal`, `data`, `signed_data`).
        "removed_member_frames_refused": ctx.agent_ctx.transport_bounds.removed_member_frames_refused(),
        "removed_member_frames_refused_by_frame": mycelium_core::bounds::RemovedFrame::ALL.iter()
            .map(|f| (f.name().to_string(), json!(ctx.agent_ctx.transport_bounds.removed_member_frames_refused_at(*f))))
            .collect::<serde_json::Map<String, serde_json::Value>>(),
        // Mesh TLS handshakes refused by the fleet's own certificate checks (C5's follow-up to #936) — the total, and
        // the reason (`removed`, `no_identity_key`, `unreadable_names`, `client`, `consent`, `revoked`).
        "mesh_handshakes_refused": ctx.agent_ctx.key_standing.handshakes_refused(),
        // C5: inbound mesh sessions closed because their certificate's key was removed while they were open.
        "sessions_closed_by_removal": ctx.agent_ctx.transport_bounds.sessions_closed_by_removal(),
        // #960: received signals relayed with their hop budget clamped to this node's `default_ttl`.
        "signal_ttl_clamped": ctx.agent_ctx.transport_bounds.signal_ttl_clamped(),
        "mesh_handshakes_refused_by_reason": mycelium_core::bounds::HandshakeRefusal::ALL.iter()
            .map(|r| (r.name().to_string(), json!(ctx.agent_ctx.key_standing.handshakes_refused_at(*r))))
            .collect::<serde_json::Map<String, serde_json::Value>>(),
        "identity_anchor_conflicts": ctx.agent_ctx.identity_anchor_conflicts
            .load(std::sync::atomic::Ordering::Relaxed),
        "cap_authz_violations": ctx.agent_ctx.cap_authz_violations
            .load(std::sync::atomic::Ordering::Relaxed),
        "cap_authz_unsigned_policies": ctx.agent_ctx.cap_authz_unsigned_policies
            .load(std::sync::atomic::Ordering::Relaxed),
        "locality_withdrawals": ctx.agent_ctx.locality_withdrawals
            .load(std::sync::atomic::Ordering::Relaxed),
        "schema_mismatch": ctx.agent_ctx.schema_mismatch
            .load(std::sync::atomic::Ordering::Relaxed),
        "governance_changes": ctx.agent_ctx.governance_changes
            .load(std::sync::atomic::Ordering::Relaxed),
        "governance_unaudited": ctx.agent_ctx.governance_unaudited
            .load(std::sync::atomic::Ordering::Relaxed),
        "rate_limited_senders": mycelium_core::rate::throttled_sender_count(&ctx.agent_ctx.core),
        "rpc_reply_sender_mismatches": ctx.agent_ctx.rpc_reply_sender_mismatches
            .load(std::sync::atomic::Ordering::Relaxed),
        "rpc_respond_duplicates": ctx.rpc_respond_duplicates.load(std::sync::atomic::Ordering::Relaxed),
        // Legible-Emergence Phase 1 (emergent detectors). The conflict gauge is always present
        // (0 unless the detector loop is running); `view_confidence` — the RT1/RT2 "this is a
        // per-node estimate, not fleet truth" header — is attached only when detectors are enabled.
        "governed_group_conflicts": ctx.agent_ctx.governed_group_conflicts
            .load(std::sync::atomic::Ordering::Relaxed),
        "capability_coverage_gaps": ctx.agent_ctx.capability_coverage_gaps
            .load(std::sync::atomic::Ordering::Relaxed),
        "membership_flaps": ctx.agent_ctx.membership_flaps
            .load(std::sync::atomic::Ordering::Relaxed),
        // ER31 (R9-10): membership intents with an inverted band, read as absent by the governor.
        "membership_intents_inverted": ctx.agent_ctx.membership_intents_inverted
            .load(std::sync::atomic::Ordering::Relaxed),
        // P10 — the largest share of the fleet's single-writer roles on one node. A **percentage,
        // not a count**: the reading is present whether or not it trips, so an operator can watch
        // it climb rather than learn about it at the threshold.
        "role_concentration_pct": ctx.agent_ctx.role_concentration_pct
            .load(std::sync::atomic::Ordering::Relaxed),
        "opacity_oscillations": ctx.agent_ctx.opacity_oscillations
            .load(std::sync::atomic::Ordering::Relaxed),
        "opaque_node_pct": ctx.agent_ctx.config.emergent_detectors_enabled
            .then(|| super::emergent::compute_opaque_node_pct(&ctx.agent_ctx)),
        "view_confidence": ctx.agent_ctx.config.emergent_detectors_enabled
            .then(|| super::emergent::compute_view_confidence(&ctx.agent_ctx)),
    });
    // Those of them that were not applied, being beyond twice that; whether two other nodes agree that this one's clock is behind; and what it dated again
    // at its start.
    let stamps = &ctx.agent_ctx.transport_bounds;
    body["kv_stamps_refused"] = json!(stamps.kv_stamps_refused());
    body["kv_stamps_refused_by_door"] = mycelium_core::bounds::StampDoor::ALL.iter()
        .map(|d| (d.name().to_string(), json!(stamps.kv_stamps_refused_at(*d)))).collect::<serde_json::Map<String, serde_json::Value>>().into();
    body["clock_behind_fleet"] = json!(stamps.clock_behind());
    body["kv_dated_again"] = json!(stamps.kv_dated_again.load(std::sync::atomic::Ordering::Relaxed));
    // How often this node's clock went back by so much that what has ended is judged by it again from there.
    body["clock_set_back"] = json!(ctx.agent_ctx.hlc.decides().set_back());
    for (name, value) in feature_gated_counters() {
        body[name] = json!(value);
    }
    // Copies of `Individual` frames (requests, replies, votes) this node dropped, by door; and the connections its peers
    // closed, on which the last frames written may not have been read.
    let lost = &ctx.agent_ctx.transport_bounds.individual_drops;
    body["individual_frames_dropped"] = mycelium_core::bounds::IndividualDoor::ALL.iter()
        .map(|d| (d.name().to_string(), json!(lost.at(*d))))
        .collect::<serde_json::Map<String, serde_json::Value>>().into();
    body["connections_closed_by_peer"] = json!(lost.closed_by_peer());
    // #874 PR 3a (§227): the electorate routes held, and the frames to a routed peer that flooded — for a peer that is
    // only routed, whenever the route's writer is not connected (#1013's rule, `route_connected!`); for a routed peer
    // that is also a forwarding target or pinned, only while its writer is backing off (§226, `direct_route_usable!`).
    // #1152: this node's own writes that waited over a second for the log or a shard, and those that stopped waiting.
    body["local_write_slow_waits"] = json!(ctx.agent_ctx.local_waits(mycelium_core::local_wait::WaitLog::slow));
    body["local_write_wait_timeouts"] = json!(ctx.agent_ctx.local_waits(mycelium_core::local_wait::WaitLog::timed_out));
    body["local_write_wait_timeouts_behind_snapshot"] = json!(ctx.agent_ctx.wal.get().map_or(0, |w| w.timeouts_behind_snapshot()));
    body["electorate_routes"] = json!(ctx.agent_ctx.electorate_routes.len());
    body["electorate_route_floods"] = json!(ctx.agent_ctx.electorate_routes.floods());
    // Post-360 row R: client serve streams closed because an in-process receiver took their kind.
    body["signal_client_evictions"] = json!(ctx.agent_ctx.signal_handlers.client_evictions());
    // Signals this node lost, by door, for every kind; and what it lost of each consensus kind, by door — a consensus
    // message lost at any door is not re-sent inside its ballot. Its two shed doors are structurally 0 (`never_shed`).
    {
        use mycelium_core::signal::SignalDropDoor;
        let h = &ctx.agent_ctx.signal_handlers;
        body["signal_handler_drops"] = json!(h.handler_drops());
        // #917: consecutive health ticks with no signal frame from a peer (this node in no forwarding set, or a quiet fleet).
        body["inbound_signal_silent_rounds"] = json!(h.inbound_silent_rounds());
        // #922: what it did about it.
        let asks = &ctx.agent_ctx.transport_bounds.route_asks;
        body["inbound_route"] = json!({
            "asked": asks.asked.load(std::sync::atomic::Ordering::Relaxed),
            "helped": asks.helped.load(std::sync::atomic::Ordering::Relaxed),
            "holds": asks.holds.load(std::sync::atomic::Ordering::Relaxed),
        });
        body["signals_shed_inbound"] = json!(h.drops_at(SignalDropDoor::ShedInbound));
        body["signals_shed_local"] = json!(h.drops_at(SignalDropDoor::ShedLocal));
        body["signal_forwards_dropped"] = json!(h.drops_at(SignalDropDoor::ForwardFull));
        body["signal_emits_unqueued"] = json!(h.drops_at(SignalDropDoor::OutboundUnqueued));
        // #953: a relay refused by a stopped shard, and a received signal not relayed because its hop budget was spent
        // (not a loss: the TTL bounds the flood; it names a member that did not relay).
        body["signal_forwards_closed"] = json!(h.drops_at(SignalDropDoor::ForwardClosed));
        body["signal_relays_hops_spent"] = json!(h.relays_hops_spent());
        // RG5 step 1: messages a later copy of which carried more hops than the first one passed on, dropped as seen;
        // the subset whose first copy was spent (relayed to no one).
        body["signal_later_copies_more_hops"] = json!(h.later_copies_more_hops());
        body["signal_later_copies_more_hops_spent_first"] = json!(h.later_copies_more_hops_spent_first());
        body["consensus_signal_drops"] = h.watched_drops().into_iter()
            .map(|w| (w.kind.clone(), SignalDropDoor::ALL.iter().map(|d| (d.name().to_string(), json!(w.at(*d))))
                .collect::<serde_json::Map<String, serde_json::Value>>().into()))
            .collect::<serde_json::Map<String, serde_json::Value>>().into();
    }
    #[cfg(feature = "consensus")]
    {
        body["consensus_messages_refused"] = ctx.agent_ctx.consensus_refused.to_json();
        // #1133 step 1: split decisions this node confirmed (the total and by kind), the rows pending now, the
        // same-value rows (not splits), the rows it could not judge, detection a bound left incomplete (by bound), and
        // COMMITs evicted to make room.
        let s = &ctx.agent_ctx.split_decisions;
        body["consensus_split_decisions"] = json!(s.confirmed_total());
        body["consensus_split_decisions_by_kind"] = crate::agent::split_decision::SplitKind::SPLITS.iter()
            .map(|k| (k.name().to_string(), json!(s.confirmed_of(*k))))
            .collect::<serde_json::Map<String, serde_json::Value>>().into();
        body["consensus_split_decisions_pending"] = json!(s.pending());
        body["consensus_same_value_other_identity"] = json!(s.same_value_other_identity());
        body["consensus_split_undeterminable"] = json!(s.undeterminable());
        body["consensus_split_evidence_dropped"] = json!(s.dropped());
        body["consensus_split_evidence_dropped_by_bound"] = crate::agent::split_decision::Bound::ALL.iter()
            .map(|b| (b.name().to_string(), json!(s.dropped_at(*b))))
            .collect::<serde_json::Map<String, serde_json::Value>>().into();
        body["consensus_split_commits_evicted"] = json!(s.commits_evicted());
    }
    // Post-360 row E: caller envelopes dropped as replays.
    {
        let r = &ctx.agent_ctx.caller_replay;
        body["caller_envelopes_replayed"] = json!(r.replayed.load(std::sync::atomic::Ordering::Relaxed));
        body["calls_refused_by_caller"] = ctx.agent_ctx.caller_refusals.to_json();
        body["calls_from_unnamed_gateways"] = ctx.agent_ctx.unnamed_gateways.to_json();
        body["calls_with_another_gateways_token"] = ctx.agent_ctx.unnamed_gateways.other_tokens();
        // #974: gateway-hosted calls dropped unanswered because no dispatcher waits for them.
        body["gateway_hosted_calls_dropped"] = json!(ctx.agent_ctx.gateway_hosted_dropped.load(std::sync::atomic::Ordering::Relaxed));
    }
    // Post-360 row K (#811's review, finding 3): 1 once this node's evidence journal could not be read into the actor
    // histories — every rule with a limit over history is then not established here until a restart over a readable
    // journal, while rules with no limit decide as usual. 0 while it is being read, once read, and with no journal.
    #[cfg(feature = "tls")]
    {
        // #1160: evidence appends that waited over a second for the disk, and those that stopped waiting at the bound.
        let journal = ctx.agent_ctx.evidence_journal.get();
        body["evidence_slow_appends"] = json!(journal.map_or(0, |j| j.slow_appends()));
        body["evidence_append_timeouts"] = json!(journal.map_or(0, |j| j.append_timeouts()));
        // Of the two, those the disk does not explain: the process had no thread or CPU for the journal.
        body["evidence_waits_not_the_disk"] = json!(journal.map_or(0, |j| j.waits_not_the_disk()));
        // #1079: refusals answered and not recorded, by why. What a gap in the refusals is seen by.
        body["evidence_refusals_not_recorded"] = json!({
            "queue_room": journal.map_or(0, |j| j.refusals_without_room()),
            "rate": ctx.agent_ctx.refusal_rate.past_budget(),
        });
        body["evidence_history_unreadable"] = json!(ctx.agent_ctx.history_index.get().map_or(0u64, |i| u64::from(i.unreadable())));
    }
    // Declared MCP bridges (`[[mcp_bridge]]`): each one's state, tool count, connects and failures — never a credential.
    body["mcp_bridges"] = json!(super::super::mcp_declared::statuses(&ctx.agent_ctx));
    // #802's review, M1: providers each choosing door passed over for want of their caller-context marker.
    body["providers_passed_over_unpromised"] = ctx.agent_ctx.passed_over.to_json();
    // #864: this node's own RPC requests by how each left — to the target's writer (waiting for room when it was full),
    // through a gossip shard (no connected writer: relays, a first contact, a writer in its backoff), or not at all
    // within the call's timeout (`not_sent`, answered as such).
    body["rpc_requests"] = ctx.agent_ctx.request_sends.to_json();
    // Calls that name a process (`mycelium_core::process`).
    let (names, n) = (&ctx.agent_ctx.names, |c: &std::sync::atomic::AtomicU64| c.load(std::sync::atomic::Ordering::Relaxed));
    body["votes_withheld"] = json!(ctx.agent_ctx.votes_withheld.get());
    body["process_names"] = json!({ "refused": n(&names.refused), "turned_away": n(&names.turned_away), "asked": n(&names.asked), "records_refused": n(&names.records_refused) });
    // Calls not run because their callee was full (`mycelium_core::busy`).
    let busy = &ctx.agent_ctx.busy;
    body["busy_calls"] = json!({ "told": n(&busy.told), "untold": n(&busy.untold), "heard": n(&busy.heard), "refused": n(&busy.refused) });
    // Identity-and-lifecycle I1: client signatures' `cn`s dropped as replays, and new instances refused at the cap.
    #[cfg(feature = "tls")]
    {
        let c = &ctx.agent_ctx.client_replay;
        body["client_signatures_replayed"] = json!(c.replayed.load(std::sync::atomic::Ordering::Relaxed));
        body["client_instances_refused"] = json!(c.instances_refused.load(std::sync::atomic::Ordering::Relaxed));
    }
    // Identity-and-lifecycle I1 and §9 O3: unsigned calls from a principal with a client certificate on record, refused
    // — at this gateway's doors, by kind, and received at this node as a provider. The window's keys
    // (`gateway_actions_unsigned`, `provider_actions_unsigned`, counted and served until O3) stay, at zero, so a
    // dashboard reading them does not break — as §40 kept row F's window counters.
    #[cfg(feature = "tls")]
    {
        let u = &ctx.agent_ctx.unsigned_actions;
        body["gateway_actions_unsigned_refused"] = json!({
            "tools/call": u.tools_call.load(std::sync::atomic::Ordering::Relaxed),
            "skill.invoke": u.skill_invoke.load(std::sync::atomic::Ordering::Relaxed),
        });
        body["gateway_actions_unsigned"] = json!({ "tools/call": 0, "skill.invoke": 0 });
        body["provider_actions_unsigned_refused"] = json!(u.at_provider.load(std::sync::atomic::Ordering::Relaxed));
        body["provider_actions_unsigned"] = json!(0);
        // Grant decisions answered with no decider's signature: none since §9 O6 refuses one, and kept at zero so a
        // dashboard does not break on a missing key. The refusals are `grant_decisions_refused.decision_unsigned`.
        body["grant_decisions_unsigned"] = json!(0);
        // Identity-and-lifecycle I7-S: decisions refused because what they name is not this node's record.
        body["grant_decisions_naming_another"] = json!(u.decisions_naming_another.load(std::sync::atomic::Ordering::Relaxed));
        // Identity-and-lifecycle §9 O5: issues refused because the record's arguments hash to no RFC 8785 digest it names.
        body["grant_issues_arguments_unverified"] = json!(u.issues_arguments_unverified.load(std::sync::atomic::Ordering::Relaxed));
    }
    // Identity-and-lifecycle I7 (#810's review, finding 4): consent certificates this node did not read because of
    // their grade's OID (the retired documentation-PEN arc, or a closed gate), and decisions it refused because a current consent key's certificate —
    // the one its principal's mark names — was not at the key's path, so its grade could not be read. The second is
    // the sign that an older certificate was written back over a newer one at a node holding the newer mark; the third,
    // decisions refused because the certificate's grade is not the one `gateway_consent_principals` accepts, is the
    // sign of the same write at a node that never read the newer one (or of an entry not updated). In memory.
    #[cfg(feature = "tls")]
    {
        let c = &ctx.agent_ctx.client_certs;
        body["consent_certificates_provisional"] = json!(c.provisional_grade.load(std::sync::atomic::Ordering::Relaxed));
        body["consent_grades_unread"] = json!(c.grade_unread.load(std::sync::atomic::Ordering::Relaxed));
        body["consent_grades_not_accepted"] = json!(c.grade_not_accepted.load(std::sync::atomic::Ordering::Relaxed));
    }
    #[cfg(feature = "tls")]
    {
        let a = ctx.agent_ctx.execution_authority.get();
        // Reads of a grant's `…/issued` that each reader treated as absent — reads, not records (the SDKs poll every
        // 0.5 s): another request's grant copied under the key, or at the revoke route one that is not this node's
        // signature or names another holder (the owner-signed rule).
        {
            let r = &ctx.agent_ctx.grant_issued_refused;
            let n = |v: &std::sync::atomic::AtomicU64| v.load(std::sync::atomic::Ordering::Relaxed);
            body["grant_issued_refused"] = json!({ "revoke": n(&r.revoke), "agent_wait": n(&r.agent_wait), "status": n(&r.status) });
            // Reads, too: something at `…/refused` that no node signed for that request (#1222).
            body["grant_refusals_unverified"] = json!(n(&ctx.agent_ctx.grant_refusals_unverified));
            // And something at a grant request that its node may not ask, or did not sign.
            body["grant_requests_unverified"] = json!(n(&ctx.agent_ctx.grant_requests_unverified));
        }
        // #911: grant decisions the decision and revoke routes refused on authority grounds before the evaluator ran,
        // by refusal code — each also an evidence record where an action evaluator is attached. In memory.
        body["grant_decisions_refused"] = serde_json::Value::Object(ctx.agent_ctx.grant_decision_refusals.snapshot());
        // #1089: grant requests the agent did not write — a tool name over the bound, or a full store — each refused
        // at once, by name, instead of waited out. In memory.
        body["grant_requests_refused"] = ctx.agent_ctx.grant_request_refusals.snapshot();
        // Critique plan row CR2: what this node's doors found at a grant's use-marker key that was not a verified
        // marker or *never written* — each read as used — and its own marker or release writes that lost to a newer
        // value (`deprecations.md` §106). In memory, so zero again after a restart.
        {
            use crate::agent::grant_use::Odd;
            let g = &ctx.agent_ctx.grant_uses;
            body["grant_use"] = json!(Odd::ALL.iter().map(|o| (o.label(), g.counted(*o))).collect::<std::collections::BTreeMap<_, _>>());
            // Entries of this node's grant-use journal that did not decode at start: each is a use it has forgotten.
            // Values that arrived at a key somebody observes and found its queue full: read from the store instead.
            body["kv_arrivals_missed"] = json!(ctx.agent_ctx.kv_state.arrivals_missed.load(std::sync::atomic::Ordering::Relaxed));
            // The deletions at grants' revocation keys this node remembers, and those that found no room (#1167).
            body["grant_endings"] = json!({ "held": g.ended_len(), "refused": g.ended_refused.load(std::sync::atomic::Ordering::Relaxed) });
            body["grant_use_journal_undecoded"] = json!(g.undecoded.load(std::sync::atomic::Ordering::Relaxed));
        }
        // Identity-and-lifecycle I7-S, PR 2: the spent-decision memory — decisions refused because this node's own record
        // holds the answer the KV no longer does, and signed decisions refused at the start fence; copies of a grant's
        // checkpoint an issue read as absent; journal entries that did not decode; whether the memory remembers every
        // earlier answer (a journal, every entry decoded) and how many answers it holds. Counters in memory.
        {
            let m = &ctx.agent_ctx.grant_decisions_spent;
            let n = |v: &std::sync::atomic::AtomicU64| v.load(std::sync::atomic::Ordering::Relaxed);
            body["grant_decision_memory"] = json!({
                "answered_off_record": n(&m.answered_off_record),
                "before_start": n(&m.before_start),
                "checkpoints_unverified": n(&m.checkpoints_unverified),
                "journal_undecoded": n(&m.undecoded),
                "compactions_failed": n(&m.compactions_failed),
                "revocations_restated": n(&m.restated),
                "revocations_reasserted": n(&m.reasserted),
                "revocation_journal_failures": n(&m.revocation_journal_failures),
                "remembers": m.remembers(),
                "held": m.len(),
                // #1068, PR 1: signed issues the start fence let through because this process minted their request,
                // requests minted past the memory's bound (fenced as any other), and the requests it remembers minting.
                "fence_lifted_minted_here": n(&m.fence_lifted_minted_here),
                "minted_unrecorded": n(&m.minted_unrecorded),
                "minted": m.minted_len(),
            });
        }
        // Identity-and-lifecycle I4: copies of a `call:` checkpoint read from the KV and treated as absent — unparsed,
        // misplaced, or not signed by the gateway their key names.
        body["call_checkpoints_refused"] = json!(a.map_or(0, |a| a.call_checkpoints_refused()));
        // …an older copy written back over a newer one this node holds; no value where it had read one; and `call:`
        // mandates not established because this node holds as many windows as it keeps.
        body["call_checkpoints_stale"] = json!(a.map_or(0, |a| a.call_checkpoints_stale()));
        body["call_checkpoints_missing"] = json!(a.map_or(0, |a| a.call_checkpoints_missing()));
        body["call_windows_refused"] = json!(a.map_or(0, |a| a.call_windows_refused()));
        // I4, PR 3a (#799's review, M3): cancel-forwards whose revocation was not held — the holds' own budget full.
        body["call_holds_refused"] = json!(a.map_or(0, |a| a.call_holds_refused()));
        // Identity-and-lifecycle I4, PR 2: the gateway's mints — made, and not made (no derivable operation, or its
        // table full); its checkpoints written again over another value; and what the collector removed, and the
        // `call/` pairs neither of whose records verifies, which it never collects.
        let c = &ctx.agent_ctx.call_issuer;
        let n = |v: &std::sync::atomic::AtomicU64| v.load(std::sync::atomic::Ordering::Relaxed);
        body["call_mints"] = json!(n(&c.mints));
        body["call_mints_refused"] = json!(n(&c.mints_refused));
        body["call_checkpoints_reasserted"] = json!(n(&c.reasserted));
        body["call_records_collected"] = json!(n(&c.call_records_collected));
        body["call_records_unverifiable"] = json!(n(&c.call_records_unverifiable));
        body["grant_records_collected"] = json!(n(&c.grant_records_collected));
        // The gateway's own journal of the calls it issued: whether it takes entries, what the start took over from it, and what it
        // could not read.
        body["call_journal"] = json!({
            "open": c.journal.takes_entries(),
            "restored": n(&c.journal.restored),
            "unreadable": n(&c.journal.unreadable),
            "undecoded": n(&c.journal.undecoded),
            "trims_failed": n(&c.journal.trims_failed),
        });
        // Identity-and-lifecycle I4, PR 3: this gateway's cancel receipts by class — what each provider answered for
        // its own stop, or why there is no answer (`delivery_unknown` is never a negative); the cancel-forwards this
        // node refused as a provider, by reason; and the `/mcp` door's `notifications/cancelled` table: cancels made,
        // cancels that found no call of their caller's, and calls not registered (the table full, or the key in flight).
        body["call_cancel_receipts"] = json!(c.cancel_receipts.pin().iter().map(|(k, v)| (k.to_string(), *v)).collect::<std::collections::BTreeMap<_, _>>());
        body["call_cancel_forwards_refused"] = json!(c.cancel_forwards_refused.pin().iter().map(|(k, v)| (k.to_string(), *v)).collect::<std::collections::BTreeMap<_, _>>());
        // §9 O13: this gateway's cancel-forward attempts (first sends and re-sends) and how each forward ended — the
        // evidence on which a lane of its own for control signals (the maintainer's deferred option B) is decided.
        body["call_cancel_forwards"] = c.cancel_forwards.to_json();
        let m = &c.mcp_cancels;
        body["mcp_cancels"] = json!({
            "cancelled": n(&m.cancelled),
            "unmatched": n(&m.unmatched),
            "table_full": n(&m.full),
            "collisions": n(&m.collisions),
        });
        // …and answers a receiver that declared it stops on a lapse sent more than `LAPSE_ANSWER_GRACE_MS` after its
        // call's authority lapsed, by kind: an assessment of the receiver's promise, never a refusal.
        body["rpc_rx_answered_after_lapse"] = json!(ctx.agent_ctx.rpc_rx_late_answers.pin().iter().map(|(k, v)| (k.clone(), *v)).collect::<std::collections::BTreeMap<_, _>>());
        // …the same for an SDK subscriber on `rpc/serve` that declared it stops on a `cancel` event (I4, PR 3b)…
        body["rpc_serve_answered_after_lapse"] = json!(ctx.agent_ctx.rpc_serve_late_answers.pin().iter().map(|(k, v)| (k.clone(), *v)).collect::<std::collections::BTreeMap<_, _>>());
        // …and the node's own stops where another agent does the work, by door: it stopped waiting, answered the
        // requester `cancelled` and told the other agent; what that agent did is not counted here.
        body["door_stops"] = json!(ctx.agent_ctx.door_stops.pin().iter().map(|(k, v)| (k.to_string(), *v)).collect::<std::collections::BTreeMap<_, _>>());
    }
    // Identity-and-lifecycle I5: exchanged OIDC tokens refused at this provider's replay window, by reason — `replayed`
    // (presented twice, by any gateway), `provider_window_full` (the provider's 262 144), `window_full` (a gateway's
    // 65 536), `principal_window_full` (a principal's 16 384).
    #[cfg(feature = "compliance")]
    {
        let w = &ctx.agent_ctx.exchanged_token_replay;
        let n = |c: &std::sync::atomic::AtomicU64| c.load(std::sync::atomic::Ordering::Relaxed);
        body["exchanged_tokens_refused"] = json!({
            "replayed": n(&w.replayed),
            "provider_window_full": n(&w.provider_full),
            "window_full": n(&w.gateway_full),
            "principal_window_full": n(&w.principal_full),
        });
    }
    // #695's review: federated credentials refused at this gateway's edge as replayed, and as
    // undecidable (the partner's window full). Zero without an edge.
    #[cfg(feature = "tls")]
    {
        let (replayed, undecidable) = ctx.agent_ctx.federation_edge.get().map_or((0, 0), |e| e.replays_refused());
        body["federation_replays_refused"] = json!(replayed);
        body["federation_replays_undecidable"] = json!(undecidable);
        // A refused call presented again with the same credential: refused, never served, not a replay.
        body["federation_credentials_already_answered"] =
            json!(ctx.agent_ctx.federation_edge.get().map_or(0, |e| e.already_answered()));
        // A trusted partner's credential, made for another domain: refused at the auth layer.
        body["federation_wrong_destination_refused"] =
            json!(ctx.agent_ctx.federation_edge.get().map_or(0, |e| e.wrong_destination_refused()));
        // The consumer side: partners' catalogues this node's clients did not rely on.
        body["federation_catalogues_refused"] =
            json!(ctx.agent_ctx.federation_clients.get().into_iter().flatten().map(|c| c.catalogues_refused()).sum::<u64>());
    }
    // Peers of another wire version, refused at a frame's header or a datagram's first byte.
    body["wire_version_refused"] = json!(ctx.agent_ctx.transport_bounds.wire_version_refused());
    body["wire_version_refused_by_door"] = mycelium_core::bounds::WireDoor::ALL.iter()
        .map(|d| (d.name().to_string(), json!(ctx.agent_ctx.transport_bounds.wire_version_refused_at(*d))))
        .collect::<serde_json::Map<String, serde_json::Value>>().into();
    // The version this node speaks, which bytes its build means by it, and messages of that version it could not read.
    body["wire_version"] = json!(mycelium_core::framing::WIRE_VERSION);
    body["wire_digest"] = json!(mycelium_core::framing::WIRE_DIGEST);
    let unreadable = |d| ctx.agent_ctx.transport_bounds.wire_unreadable_at(d);
    body["wire_unreadable"] = json!(mycelium_core::bounds::WireDoor::ALL.map(unreadable).iter().sum::<u64>());
    body["wire_unreadable_by_door"] = mycelium_core::bounds::WireDoor::ALL.iter()
        .map(|d| (d.name().to_string(), json!(unreadable(*d)))).collect::<serde_json::Map<String, serde_json::Value>>().into();
    // Adopter-surface X4: a `correlation` or `parent` carried as a header or in the caller envelope — never read.
    body["causal_fields_misplaced"] = json!(ctx.agent_ctx.misplaced_causal_counts());
    // Post-360 plan rows F and F2 (`deprecations.md` §35, §40), per node: unsigned KV `Data` frames a TLS node refused,
    // and signed frames refused because their signer was not their sender. Frames, not peers.
    #[cfg(feature = "tls")]
    {
        let b = &ctx.agent_ctx.transport_bounds;
        let load = |c: &std::sync::atomic::AtomicU64| c.load(std::sync::atomic::Ordering::Relaxed);
        body["kv_unsigned_frames_refused"] = json!(load(&b.kv_unsigned_refused));
        body["kv_signer_mismatch"] = json!(load(&b.kv_signer_mismatch));
        body["kv_identity_exempt_frames"] = json!(load(&b.kv_identity_exempt));
        body["kv_identity_stale_refused"] = json!(load(&b.kv_identity_stale_refused));
        body["kv_revoked_key_refused"] = json!(load(&b.kv_revoked_key_refused));
        body["kv_retired_key_refused"] = json!(load(&b.kv_retired_key_refused));
        // Post-360 plan row Q: certificate records issued past the skew bound (ignored), records past a
        // cap (skipped), and counted revocations the journal could not take (the node saturated).
        let l = &ctx.agent_ctx.identity_ledger;
        body["identity_cert_future"] = json!(load(&l.cert_future));
        body["identity_cert_refused"] = json!(load(&l.cert_refused));
        if let Some((ends, _)) = crate::agent::renewal::own_end(&ctx.agent_ctx) {
            body["identity_cert_ends_ms"] = json!(ends);
            body["identity_cert_days_left"] = json!(crate::agent::renewal::days_left(ends, mycelium_core::sim_seam::wall_now_ms()));
        }
        body["identity_records_over_cap"] = json!(load(&l.over_cap));
        body["revocation_journal_refused"] = json!(load(&l.journal_refused));
        // Identity-and-lifecycle I2 (PR 2a; #805's review F7): kept anchor certificates dropped because they fail this
        // node's roots, kept anchors the journal could not take (budget, or not handed over), and failed appends.
        body["identity_anchors_dropped"] = json!(load(&l.anchors_dropped));
        body["identity_anchor_journal_refused"] = json!(load(&l.anchor_journal_refused));
        body["identity_anchor_append_failed"] = json!(load(&l.anchor_append_failed));
        // The anchor journal's compaction (the maintainer's decision of 2026-11-17): journaled records removed because
        // this node no longer keeps their certificates, and compactions that failed (the journal as it was).
        body["identity_anchor_journal_compacted"] = json!(load(&l.compaction.removed));
        body["identity_anchor_compaction_failed"] = json!(load(&l.compaction.failed));
        // I2 (PR 2b): whether this node holds a pinned CA commitment, commitments refused because they conflict with
        // it (the operator's file at a start, distinct KV copies), and KV copies no trusted root signed (read as absent).
        #[cfg(feature = "tls")]
        {
            let c = &ctx.agent_ctx.ca_commitment;
            body["ca_commitment_pinned"] = json!(!c.pinned().is_empty());
            // One pin per committing CA (the decision of 2026-11-18).
            body["ca_commitment_pins"] = json!(c.pinned().len());
            body["ca_commitment_conflict"] = json!(load(&c.conflicts));
            body["ca_commitment_unverified"] = json!(load(&c.unverified));
            // The operator's own file, at this start: a commitment from a CA this node does not trust (yet), not pinned.
            body["ca_commitment_file_untrusted_ca"] = json!(load(&c.file_untrusted_ca));
            // A gauge: KV copies the last scan did not read (oversize, or past the per-scan bound).
            body["ca_commitment_scan_skipped"] = json!(load(&c.scan_skipped));
        }
        // #805's review F10: mesh sessions closed by a change of roots, by side and by why.
        #[cfg(feature = "tls")]
        if let Some(t) = ctx.agent_ctx.tls.get() {
            let c = t.sessions_closed_by_roots();
            body["sessions_closed_by_roots"] = json!({
                "inbound_old_root": c[0], "inbound_predates_change": c[1],
                "outbound_old_root": c[2], "outbound_predates_change": c[3],
            });
        }
        // Row Q: this node's own persisted audit records that did not verify at start (kept, never
        // sealed over).
        #[cfg(feature = "compliance")]
        {
            let (unverified, count, malformed, held, overflow, across, journal_failed, journal_unacked, journal_stalled) = {
                let g = ctx.agent_ctx.audit_chain.lock().unwrap_or_else(|e| e.into_inner());
                (g.unverified, g.unverified_count, g.malformed, g.held_count, g.runs_overflow, g.linked_across_gap, g.head_journal_failed,
                 g.head_journal_unacked_streak, g.head_journal_stalled)
            };
            body["audit_unverified_records"] = json!(count);
            body["audit_unverified_from_seq"] = json!(unverified.map(|(a, _)| a));
            body["audit_malformed_keys"] = json!(malformed);
            // #995: slots of this node's stream held by a value that is not its record, or by a tombstone — skipped,
            // never sealed at (this node may have signed and offered a record there before).
            body["audit_held_slots"] = json!(held);
            // Skipped runs counted but not kept in the bounded run lists (an interleaved plant fills them).
            body["audit_skipped_runs_overflow"] = json!(overflow);
            // Records linked across a gap, as last computed (at start, and at each segment-by-segment read of the
            // stream).
            body["audit_linked_across_gap"] = json!(across);
            // Streams in which two branches both have support, and streams with more separate chains than this node remembers.
            let (conflicts, full) = ctx.agent_ctx.audit_history.troubles();
            body["audit_streams_in_conflict"] = json!(conflicts);
            body["audit_streams_full"] = json!(full);
            // Records that wait for this node's log to come from its peers, and those that waited and are in no log.
            {
                let g = ctx.agent_ctx.audit_chain.lock().unwrap_or_else(|e| e.into_inner());
                body["audit_waiting"] = json!(g.waiting.as_ref().map_or(0, Vec::len));
                body["audit_waiting_dropped"] = json!(g.waiting_dropped);
            }
            // The head journal's writer is poisoned or gone, and mirroring is stopped until a restart (sticky).
            body["audit_head_journal_failed"] = json!(journal_failed);
            // #1088: records in a row the head journal did not acknowledge (a full queue, a lost ack), 0 after the
            // next acknowledged one; at 3 it is reported stalled — its disk may be hung — until it acknowledges again.
            body["audit_head_journal_unacknowledged_streak"] = json!(journal_unacked);
            body["audit_head_journal_stalled"] = json!(journal_stalled);
            // #989: sealed records the attached sink never received (channel full or closed, or queued at shutdown).
            body["audit_sink_unmirrored"] = json!(ctx.agent_ctx.audit_sink_unmirrored.load(std::sync::atomic::Ordering::Relaxed));
        }
    }
    // Every field of `SystemStats`, whether or not it is named above: a new one is here without being added.
    if let (Some(body), Ok(serde_json::Value::Object(all))) = (body.as_object_mut(), serde_json::to_value(ctx.agent_ctx.system_stats(running(&ctx)))) {
        for (name, value) in all {
            body.entry(name).or_insert(value);
        }
    }
    Json(body)
}

/// The `/stats` counters that exist only in some builds — each present exactly when the code that
/// increments it is compiled, so a reader never sees a `0` for a counter this build cannot raise.
/// Returned as a list (possibly empty) so the caller's loop is the same in every build.
pub(super) fn feature_gated_counters() -> Vec<(&'static str, u64)> {
    // Answers this node's acceptor withheld because its promise or acceptance did not reach the WAL.
    let acceptor_unrecorded: Option<(&'static str, u64)> = {
        #[cfg(feature = "consensus")]
        { Some(("consensus_acceptor_unrecorded", crate::consensus::acceptor_answers_unrecorded())) }
        #[cfg(not(feature = "consensus"))]
        { None }
    };
    // The acceptor's memory guard (`acceptor_guard`): persistence refusals, an empty store, forgotten promises.
    let acceptor_guard: [Option<(&'static str, u64)>; 4] = {
        #[cfg(feature = "consensus")]
        { [Some(("electorate_persistence_refused", crate::electorate_persistence_refused())),
           Some(("acceptor_memory_empty_for_electorate", crate::acceptor_memory_empty_for_electorate())),
           Some(("acceptor_promises_forgotten", crate::acceptor_promises_forgotten())),
           Some(("consensus_votes_without_persistence", crate::consensus_votes_without_persistence()))] }
        #[cfg(not(feature = "consensus"))]
        { [None, None, None, None] }
    };
    [acceptor_unrecorded].into_iter().chain(acceptor_guard).flatten().collect()
}

#[cfg(feature = "tls")]
#[derive(Deserialize)]
pub(super) struct RevokedQuery {
    node: Option<String>,
    #[serde(default)]
    records: bool,
}

/// `GET /gateway/identity/revoked` (scope `transparency:read`): the keys this fleet's nodes have ended, as this node counts
/// them, of every node or of `?node=`. Each has the node, the key, the `kind` (`retired`, `stolen`), the cut-off, when it was
/// written, the key that signed it (`ca` for the fleet's CA) and the reason given. With `?records=true` each also has its `record`, base64: the
/// signed bytes with both certificates, which prove themselves, so a reader trusts this gateway only for the list being
/// whole.
#[cfg(feature = "tls")]
pub(super) async fn gw_identity_revoked(State(ctx): State<Arc<HttpCtx>>, Query(q): Query<RevokedQuery>) -> Response {
    use base64::Engine as _;
    use crate::agent::revocation::{all_counted_revocations, counted_revocations};
    let counted = match q.node.as_deref().map(str::parse::<crate::node_id::NodeId>) {
        Some(Ok(n)) => { let of = counted_revocations(&ctx.agent_ctx, &n); vec![(n, of)] }
        Some(Err(_)) => return (StatusCode::BAD_REQUEST, Json(json!({"error": "invalid node id"}))).into_response(),
        None => all_counted_revocations(&ctx.agent_ctx),
    };
    let hex = |k: &[u8; 32]| k.iter().map(|b| format!("{b:02x}")).collect::<String>();
    let mut out = Vec::new();
    for signed in counted.iter().flat_map(|(_, of)| of) {
        let r = &signed.revocation;
        let mut entry = json!({
            "node": r.node_id.to_string(),
            "revoked_key": hex(&r.revoked_key),
            "kind": r.kind.as_str(),
            "cut_off": r.cut_off,
            "cut_off_ms": mycelium_core::hlc::physical_ms(r.cut_off),
            "written_ms": mycelium_core::hlc::physical_ms(r.stamp),
            "revoked_by": hex(&signed.revoker()),
            "reason": r.reason,
        });
        if q.records {
            entry["record"] = json!(base64::engine::general_purpose::STANDARD.encode(signed.encode()));
        }
        out.push(entry);
    }
    for signed in counted.iter().flat_map(|(n, _)| ctx.agent_ctx.identity_ledger.ca_ended.records(n)) {
        let mut entry = ca_revocation_json(&signed);
        if q.records {
            entry["record"] = json!(base64::engine::general_purpose::STANDARD.encode(signed.encode()));
        }
        out.push(entry);
    }
    // What `mycelium tls renew` needs, whose host sees no fleet: the members removed, and the fleet this list is of.
    let removed: Vec<String> = ctx.agent_ctx.removed.nodes().iter().map(|n| n.to_string()).collect();
    let fleet = ctx.agent_ctx.tls.get().map(|t| t.fleet().to_string());
    // And by whose word: an authority's key comes off a list when nothing rests on it alone.
    let standing: Vec<_> = crate::agent::standing::counted(&ctx.agent_ctx).iter().map(|(record, in_force)| {
        let mut said = crate::authority::record_json(record);
        said["in_force"] = json!(in_force);
        said
    }).collect();
    // Whose list it is, and of when: a list of one node, or an old one, says nothing of the rest.
    Json(json!({
        "fleet_id": fleet, "node": q.node, "listed_at_ms": mycelium_core::sim_seam::wall_now_ms(), "revocations": out, "removed_members": removed, "standing": standing,
    })).into_response()
}

#[cfg(feature = "tls")]
fn ca_revocation_json(signed: &crate::SignedCaRevocation) -> serde_json::Value {
    let r = &signed.revocation;
    json!({
        "node": r.node_id.to_string(),
        "revoked_key": r.revoked_key.iter().map(|b| format!("{b:02x}")).collect::<String>(),
        "kind": r.kind.as_str(),
        "cut_off": r.cut_off,
        "cut_off_ms": mycelium_core::hlc::physical_ms(r.cut_off),
        "written_ms": mycelium_core::hlc::physical_ms(r.stamp),
        "revoked_by": "ca",
        "reason": r.reason,
    })
}

/// `POST /gateway/authority/carry` (scope `identity:write`): carry what an authority signed into the fleet, a member's removal or a
/// policy over a capability. The body is the file `mycelium authority` wrote. It counts by its own signature, whichever node it is
/// given to: `422` when no key this node lists signed it, when it is for another fleet, when its text is not what it says, and for
/// a policy when a later one is in force. **A removal cannot be undone.** The answer is what the record says, with `in_force`,
/// `false` where a later one of the same key stands, and `stored`, `false` where this node's store did not take it and so no other
/// node learns of it from here.
#[cfg(feature = "tls")]
pub(super) async fn gw_authority_carry(State(ctx): State<Arc<HttpCtx>>, body: String) -> Response {
    let tc = Arc::clone(&ctx.agent_ctx);
    match tokio::task::spawn_blocking(move || crate::agent::standing::carry(&tc, &body)).await {
        Ok(Ok(carried)) => {
            let mut said = crate::authority::record_json(&carried.record);
            (said["in_force"], said["stored"]) = (json!(carried.in_force), json!(carried.stored));
            #[cfg(feature = "compliance")]
            super::govern::audit_govern(&ctx.agent_ctx, "authority/carry", said.to_string());
            Json(said).into_response()
        }
        Ok(Err(e)) => (StatusCode::UNPROCESSABLE_ENTITY, Json(json!({"error": e.to_string()}))).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({"error": format!("the record was not taken: {e}")}))).into_response(),
    }
}

/// `POST /gateway/identity/carry` (scope `identity:write`): carry a revocation made by the fleet's CA into the fleet. The body is
/// the file `mycelium tls revoke` wrote. It counts by its own signature, whichever node it is given to: `422` when no CA this
/// node trusts signed it. Answers what it says, as `GET /gateway/identity/revoked` lists it.
#[cfg(feature = "tls")]
pub(super) async fn gw_identity_carry(State(ctx): State<Arc<HttpCtx>>, body: String) -> Response {
    // Off the executor: it waits, on this thread, until a fold has run.
    let tc = Arc::clone(&ctx.agent_ctx);
    match tokio::task::spawn_blocking(move || crate::agent::ca_ended::carry(&tc, &body)).await {
        Ok(Ok(signed)) => {
            let said = ca_revocation_json(&signed);
            #[cfg(feature = "compliance")]
            super::govern::audit_govern(&ctx.agent_ctx, "identity/carry", said.to_string());
            Json(said).into_response()
        }
        Ok(Err(e)) => (StatusCode::UNPROCESSABLE_ENTITY, Json(json!({"error": e.to_string()}))).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({"error": format!("the revocation did not finish: {e}")}))).into_response(),
    }
}
