//! Capability / opacity / wiring operations — [`CapabilitiesHandle`].
//!
//! Consolidates capability advertisement, requirement declaration, wiring
//! resolution, demand tracking, emergent group definitions, and the full
//! opacity/load pheromone trail API.
//!
//! Obtain a handle via [`GossipAgent::capabilities`](crate::GossipAgent::capabilities).

use crate::capability::{
    CallerContext, CapabilityGroupDef, CapabilityGroupHandle,
    CapabilityReg, Capability, CapEntry, CapFilter, CapabilityEvent,
    ReqEntry, RequirementHandle, RequirementStatus, WiringStatus, WiringProvider,
};
use crate::node_id::NodeId;
use crate::signal::{LoadState, OpacityHandle, OpacityHint, OpacityState};
use ahash::AHashMap;
use bytes::Bytes;
use std::{sync::Arc, time::Duration};
use tokio::sync::{mpsc, watch};
use tracing::warn;

use super::TaskCtx;
use super::capability_ops::{
    Door,
    aggregate_fill, await_shutdown, expiry_sleep_ms, is_cap_locality_key, next_freshness_change_ms, now_ms,
    parse_cap_key_or_warn,
    resolve_filter_against_kv, scan_prefix_kv_with_ts, RegEntry,
    run_consolidated_opacity_watcher, debounce_window,
};
use super::demand::demand_snapshot;
use super::helpers::{
    group_members_ctx, kv_get, kv_subscribe,
    kv_subscribe_prefix_with_predicate, self_locality_ctx,
};
use mycelium_core::kv_persist::run_kv_persist_task;
use super::opacity::{
    effective_opacity_ctx, manage_opacity_ctx, manage_opacity_gated_ctx,
    opacity_ctx, peer_load_ctx,
};
use super::wiring::{
    annotate_provider_with_locality, apply_locality_pref, locality_depth,
    provider_depth, wiring_snapshot,
};
use crate::capability::DemandStatus;
use crate::locality::LocalityPreference;
use crate::signal::kv_ns;
use std::sync::atomic::Ordering;

/// Domain handle for capability, opacity, wiring, and demand operations.
/// Obtained via [`GossipAgent::capabilities()`](crate::GossipAgent::capabilities).
///
/// Covers capability advertisement, requirement declaration, wiring resolution,
/// demand tracking, emergent group definitions, and the load pheromone trail API.
///
/// The handle is `Clone + Send + Sync` and can be stored, moved across tasks,
/// or captured in closures.
#[derive(Clone)]
pub struct CapabilitiesHandle {
    pub(crate) ctx: Arc<TaskCtx>,
}

/// What `watch_capabilities` re-reads on each wake: every fresh `cap/` advertisement matching `filter`, keyed by
/// node and name, each advertiser admitted by the capability-authorization gate `resolve` applies — so a re-read
/// never adds an advertiser the first snapshot (`resolve`) routed around (ER35 PR B).
pub(super) fn capability_watch_view(ctx: &TaskCtx, filter: &CapFilter, now_ms_v: u64) -> AHashMap<(NodeId, Arc<str>, Arc<str>), Capability> {
    // `resolve`'s reach, silently: the first snapshot is `resolve`'s, so a re-read applying only verified policies
    // would add back, as `Added`, an advertiser an unverified policy had it leave out (round 2 of #971's review, R2-3).
    let read = super::capability_ops::AuthzRead::resolve_reach(ctx, super::capability_ops::Door::Background);
    let mut current: AHashMap<(NodeId, Arc<str>, Arc<str>), Capability> = AHashMap::new();
    for (key, bytes, hlc_ts) in scan_prefix_kv_with_ts(&ctx.kv_state, "cap/") {
        if is_cap_locality_key(&key) { continue; }
        let Some((node_id, ns, name)) = parse_cap_key_or_warn("cap/", &key) else { continue };
        let Some(entry) = super::capability_ops::decode_cap_entry(&bytes)
        else { continue; };
        if !entry.is_fresh(hlc_ts, now_ms_v) { continue; }
        // The caller's `max_age` bound, the rule `resolve` reads for it (D12; ER35, R10-04).
        if super::capability_ops::past_max_age(filter, hlc_ts, now_ms_v) { continue; }
        let cap = entry.capability;
        if !filter.matches(&cap) { continue; }
        if !read.admits(&node_id, &cap) { continue; }
        current.insert((node_id, ns, name), cap);
    }
    current
}

impl CapabilitiesHandle {
    // ── Capability advertisement ─────────────────────────────────────────────

    /// Advertises a [`Capability`] under `cap/{node_id}/{namespace}/{name}`.
    ///
    /// Re-asserts on every `interval` tick. Drop the returned [`CapabilityReg`]
    /// to tombstone the entry; shutdown tombstones it automatically.
    #[must_use]
    pub fn advertise_capability(
        &self,
        capability: Capability,
        interval:   Duration,
    ) -> CapabilityReg {
        if let Some(problem) = crate::capability::reserved_capability(&capability.namespace, &capability.name) {
            warn!(ns = %capability.namespace, name = %capability.name, problem, "advertise_capability: refused; nothing is advertised");
            let (cancel_tx, _) = tokio::sync::oneshot::channel::<()>();
            return CapabilityReg { _retract: cancel_tx };
        }
        self.advertise_unchecked(capability, interval)
    }

    /// [`advertise_capability`](Self::advertise_capability) without the refusal of a reserved name — the path the
    /// substrate's own advertisements in a reserved namespace take (`mycelium::schedule`).
    pub(crate) fn advertise_unchecked(&self, capability: Capability, interval: Duration) -> CapabilityReg {
        let (cancel_tx, cancel_rx) = tokio::sync::oneshot::channel::<()>();
        // A name that is not a key segment, or the node's own locality entry, is refused: the handle
        // returned holds nothing and nothing is written (#613's review, finding 6).
        if let Some(problem) = crate::capability::capability_name_problem(&capability.namespace, &capability.name) {
            warn!(ns = %capability.namespace, name = %capability.name, problem, "advertise_capability: refused; nothing is advertised");
            return CapabilityReg { _retract: cancel_tx };
        }
        // The caller-context marker before the advertisement: a gateway that dispatches to this capability must find
        // it (#794's review, K2).
        super::gateway_caller::publish_caller_context_marker(&self.ctx);
        let shutdown_rx            = self.ctx.shutdown_tx.subscribe();
        let ctx: Arc<TaskCtx>      = Arc::clone(&self.ctx);
        let kv_key: Arc<str>       = Arc::from(format!(
            "cap/{}/{}/{}", ctx.node_id, capability.namespace, capability.name,
        ).as_str());
        let interval_ms = interval.as_millis() as u64;
        let entry = Arc::new(CapEntry { capability, refresh_interval_ms: interval_ms });
        let payload_fn: mycelium_core::kv_persist::PersistPayloadFn = {
            let e = Arc::clone(&entry);
            Arc::new(move || e.encode())
        };
        self.ctx.spawn_task(run_kv_persist_task(
            Arc::clone(&ctx.core), cancel_rx, shutdown_rx, kv_key, interval, payload_fn, None,
        ));
        #[cfg(test)]
        on_advertise::run(&self.ctx);
        CapabilityReg { _retract: cancel_tx }
    }

    // ── Resolution ───────────────────────────────────────────────────────────

    /// This node's own advertised capabilities that it has not stopped refreshing. A node judges its own entries
    /// on staleness only (rule `kv.expiry`): one written more than three refresh intervals ago — read back from
    /// persisted state after a restart, say — is left out, and one stamped ahead of this node's wall clock (its HLC
    /// ahead) is kept, as the node keeps serving it. [`resolve`](Self::resolve) judges every entry, this node's
    /// included, both ways.
    pub fn own_advertised(&self) -> Vec<Capability> {
        super::capability_ops::own_live_caps(&self.ctx.kv_state, &self.ctx.node_id)
    }

    /// Snapshot scan: returns every live capability in the local KV view matching `filter`.
    pub fn resolve(&self, filter: &CapFilter) -> Vec<(NodeId, Capability)> {
        self.resolve_for_caller(filter, &CallerContext::unrestricted())
    }

    /// Like `resolve`, but enforces `Capability::authorized_callers`.
    pub fn resolve_for_caller(
        &self,
        filter: &CapFilter,
        ctx:    &CallerContext,
    ) -> Vec<(NodeId, Capability)> {
        use super::capability_ops::{scan_prefix_kv_with_ts, is_cap_locality_key, parse_cap_key_or_warn};
        use super::wiring::rank_node_matches;
        let now_ms_val = now_ms();
        // Any policy, signed or not, as `resolve` has applied it since D4; counted (ER35 PR B).
        let read = super::capability_ops::AuthzRead::resolve_reach(&self.ctx, Door::Caller);
        let mut out = Vec::new();
        for (key, bytes, hlc_ts) in scan_prefix_kv_with_ts(&self.ctx.kv_state, "cap/") {
            if is_cap_locality_key(&key) { continue; }
            let Some((node_id, _ns, _name)) = parse_cap_key_or_warn("cap/", &key) else { continue };
            let Some(entry) = super::capability_ops::decode_cap_entry(&bytes)
            else {
                warn!(key = %key, "malformed Capability — peer sent bytes that did not decode");
                continue;
            };
            if !entry.is_fresh(hlc_ts, now_ms_val) { continue; }
            if super::capability_ops::past_max_age(filter, hlc_ts, now_ms_val) { continue; }
            let cap = entry.capability;
            // WS-F / Schema-Evo (E2): detect a schema-version mismatch — the provider matches the
            // requested (ns, name) + attributes but advertises a different schema_id than the
            // filter asked for. Count it (legible drift) rather than letting the schema-strict
            // matches() below silently exclude it. Detection-not-prevention: the provider is still
            // routed around; register a migration (tier 3) or reconcile the versions.
            if filter.schema_id.is_some()
                && filter.matches_ignoring_schema(&cap)
                && !filter.matches(&cap)
            {
                warn!(node = %node_id, ns = %cap.namespace, name = %cap.name,
                    expected = ?filter.schema_id, advertised = ?cap.schema_id,
                    "schema version mismatch — routing around the provider");
                self.ctx.schema_mismatch.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                continue;
            }
            if filter.matches(&cap) && ctx.can_see(&cap) {
                // WS-D / M6 (D4 enforce, D5 detect): if a capauthz policy governs `ns/name`, route
                // around an advertiser whose signed role does not satisfy it — and count the
                // rejection (detection-not-prevention; the advertisement still propagated per LWW).
                if !read.admits(&node_id, &cap) {
                    continue;
                }
                out.push((node_id, cap));
            }
        }
        if let Some(ranking) = &filter.ranking {
            rank_node_matches(&mut out, ranking);
        }
        out
    }

    /// Push-based stream of [`CapabilityEvent`]s for capabilities matching `filter`. The stream re-reads on a key
    /// change and when the next advertisement it reads changes freshness, so a provider that goes quiet is `Removed`
    /// once its window passes, with nothing written (ER15, R10-07).
    pub fn watch_capabilities(&self, filter: CapFilter) -> mpsc::Receiver<CapabilityEvent> {
        let (tx, rx) = mpsc::channel::<CapabilityEvent>(64);
        let needle = format!("/{}/{}", filter.namespace, filter.name);
        let expiry_needle = needle.clone();
        let mut prefix_rx = kv_subscribe_prefix_with_predicate(
            &self.ctx,
            Arc::<str>::from("cap/"),
            move |k| k.ends_with(&needle),
        );
        let kv_state = Arc::clone(&self.ctx.kv_state);
        let ctx = Arc::clone(&self.ctx);
        let mut shutdown_rx = self.ctx.shutdown_tx.subscribe();

        // The instant the initial view is judged at, read before it: the first wake is computed from it (see
        // `judged_at` in the loop).
        let initial_judged = now_ms();
        let initial = self.resolve(&filter);
        #[cfg(test)] super::capability_ops::test_after_snapshot(&self.ctx.node_id);
        let mut known: AHashMap<(NodeId, Arc<str>, Arc<str>), Capability> = AHashMap::new();
        for (node_id, cap) in &initial {
            known.insert((node_id.clone(), Arc::clone(&cap.namespace), Arc::clone(&cap.name)), cap.clone());
        }
        let tx_initial = tx.clone();
        let initial_owned = initial;
        self.ctx.spawn_task(async move {
            // Every send is raced against shutdown, shutdown polled first: with the receiver full an un-raced send
            // parked the task past the node's shutdown (the R7-04 sibling found while reviewing #967).
            for (node_id, cap) in initial_owned {
                tokio::select! { biased;
                    _ = await_shutdown(&mut shutdown_rx) => return,
                    r = tx_initial.send(CapabilityEvent::Added { node_id, capability: cap }) => if r.is_err() { return; },
                }
            }
            // The filter's `max_age` is applied below as `resolve` applies it, so its boundary wakes the loop too (ER35).
            let max_age = filter.max_age;
            let next_change = |kv: &crate::store::KvState, now: u64| {
                next_freshness_change_ms(kv, "cap/", |k| k.ends_with(&expiry_needle), max_age, now)
            };
            #[cfg(test)] super::capability_ops::test_judge_lag(&ctx.node_id).await; // the initial judgement's lag too
            let mut wake_at = next_change(&kv_state, initial_judged);
            loop {
                let sleep = wake_at.map(|at| expiry_sleep_ms(at, now_ms()));
                tokio::select! { biased;
                    _ = await_shutdown(&mut shutdown_rx) => return,
                    changed = prefix_rx.changed() => {
                        if changed.is_err() { return; }
                        let window = debounce_window("capabilities/watch-debounce");
                        tokio::pin!(window);
                        loop {
                            tokio::select! { biased;
                                _ = &mut window => break,
                                r = prefix_rx.changed() => { if r.is_err() { return; } }
                            }
                        }
                    }
                    _ = mycelium_core::sim_seam::sleep_ms("capabilities/watch-expiry", sleep.unwrap_or(0)), if sleep.is_some() => {}
                }
                // The next wake is computed from the instant the view is judged at, read before it, never from a later
                // read: an entry the view judged fresh whose window ended between two reads was read as stale already,
                // so as never changing again, and its expiry was missed until some other write.
                let judged_at = now_ms();
                let current = capability_watch_view(&ctx, &filter, judged_at);
                let removed: Vec<_> = known.keys().filter(|k| !current.contains_key(*k)).cloned().collect();
                for k in &removed {
                    known.remove(k);
                    let ev = CapabilityEvent::Removed { node_id: k.0.clone(), namespace: Arc::clone(&k.1), name: Arc::clone(&k.2) };
                    tokio::select! { biased;
                        _ = await_shutdown(&mut shutdown_rx) => return,
                        _ = tx.send(ev) => {}
                    }
                }
                for (k, cap) in &current {
                    let changed = match known.get(k) { None => true, Some(old) => old != cap };
                    if changed {
                        known.insert(k.clone(), cap.clone());
                        let ev = CapabilityEvent::Added { node_id: k.0.clone(), capability: cap.clone() };
                        tokio::select! { biased;
                            _ = await_shutdown(&mut shutdown_rx) => return,
                            _ = tx.send(ev) => {}
                        }
                    }
                }
                if tx.is_closed() { return; }
                #[cfg(test)] super::capability_ops::test_judge_lag(&ctx.node_id).await;
                wake_at = next_change(&kv_state, judged_at);
            }
        });
        rx
    }

    // ── Requirements ─────────────────────────────────────────────────────────

    /// Declares a requirement and spawns an opacity watcher. Drop the returned
    /// [`RequirementHandle`] to retract both the requirement and active opacity entry.
    #[must_use]
    pub fn declare_requirement(&self, filter: CapFilter, interval: Duration) -> RequirementHandle {
        let (cancel_tx, cancel_rx) = tokio::sync::oneshot::channel::<()>();
        // Refused as `advertise_capability` refuses: a handle that holds nothing (#613's review, finding 6).
        if let Some(problem) = crate::capability::capability_name_problem(&filter.namespace, &filter.name) {
            warn!(ns = %filter.namespace, name = %filter.name, problem, "declare_requirement: refused; nothing is declared");
            let opacity_drop = crate::capability::OpacityDropGuard {
                cancelled: Arc::new(std::sync::atomic::AtomicBool::new(true)),
                notify:    Arc::clone(&self.ctx.filter_opacity_registry.notify),
            };
            return RequirementHandle { _retract: cancel_tx, _opacity_drop: opacity_drop };
        }
        let shutdown_rx             = self.ctx.shutdown_tx.subscribe();
        let ctx: Arc<TaskCtx>       = Arc::clone(&self.ctx);

        let kv_key: Arc<str> = Arc::from(format!(
            "req/{}/{}/{}", ctx.node_id, filter.namespace, filter.name,
        ).as_str());
        let opacity_key: Arc<str> = Arc::from(format!(
            "sys/load/{}/req/{}/{}", ctx.node_id, filter.namespace, filter.name,
        ).as_str());
        let interval_ms = interval.as_millis() as u64;
        let filter_arc = Arc::new(filter);
        let payload_fn: mycelium_core::kv_persist::PersistPayloadFn = {
            let e = Arc::new(ReqEntry { filter: (*filter_arc).clone(), refresh_interval_ms: interval_ms });
            Arc::new(move || e.encode())
        };
        self.ctx.spawn_task(run_kv_persist_task(
            Arc::clone(&ctx.core), cancel_rx, shutdown_rx, kv_key, interval, payload_fn, None,
        ));

        let cancelled = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let registry  = Arc::clone(&ctx.filter_opacity_registry);
        registry.entries.lock().unwrap_or_else(|e| e.into_inner()).push(RegEntry {
            opacity_key,
            filter:    Arc::clone(&filter_arc),
            cancelled: Arc::clone(&cancelled),
        });
        registry.notify.notify_one();

        if !registry.spawned.swap(true, Ordering::AcqRel) {
            let reg_arc = Arc::clone(&registry);
            let ctx2    = Arc::clone(&ctx);
            let sd_rx   = self.ctx.shutdown_tx.subscribe();
            self.ctx.spawn_task(run_consolidated_opacity_watcher(ctx2, sd_rx, reg_arc));
        }

        let opacity_drop = crate::capability::OpacityDropGuard {
            cancelled,
            notify: Arc::clone(&registry.notify),
        };
        RequirementHandle { _retract: cancel_tx, _opacity_drop: opacity_drop }
    }

    /// Push-based view of one requirement's current satisfaction status.
    pub fn watch_requirement(&self, filter: CapFilter) -> watch::Receiver<RequirementStatus> {
        let needle = format!("/{}/{}", filter.namespace, filter.name);
        let expiry_needle = needle.clone();
        // Subscribed before the initial snapshot, as `watch_capabilities` does: the subscription is a fresh channel, so a
        // write between a snapshot and a later subscription would fire nothing, and the watch would miss it until the
        // entry's next refresh.
        let mut prefix_rx = kv_subscribe_prefix_with_predicate(
            &self.ctx,
            Arc::<str>::from("cap/"),
            move |k| k.ends_with(&needle),
        );
        let initial_judged = now_ms(); // read before the view it judges, as `watch_capabilities`' `judged_at`
        let initial = self.resolve(&filter);
        #[cfg(test)] super::capability_ops::test_after_snapshot(&self.ctx.node_id);
        let initial_status = if initial.is_empty() {
            RequirementStatus::Unsatisfied { filter: filter.clone() }
        } else {
            RequirementStatus::Satisfied { providers: initial }
        };
        let (tx, rx) = watch::channel(initial_status);
        let kv_state = Arc::clone(&self.ctx.kv_state);
        let ctx = Arc::clone(&self.ctx);
        let mut shutdown_rx = self.ctx.shutdown_tx.subscribe();
        self.ctx.spawn_task(async move {
            // Also woken when the next advertisement it reads changes freshness (ER15, R10-07).
            // The filter's `max_age` counts as well: `resolve_filter_against_kv` drops an entry past it (review round 1).
            let max_age = filter.max_age;
            let next_change = |kv: &crate::store::KvState, now: u64| {
                next_freshness_change_ms(kv, "cap/", |k| k.ends_with(&expiry_needle), max_age, now)
            };
            #[cfg(test)] super::capability_ops::test_judge_lag(&ctx.node_id).await; // the initial judgement's lag too
            let mut wake_at = next_change(&kv_state, initial_judged);
            loop {
                let sleep = wake_at.map(|at| expiry_sleep_ms(at, now_ms()));
                let woke_on_change = tokio::select! { biased;
                    _ = await_shutdown(&mut shutdown_rx) => return,
                    changed = prefix_rx.changed() => {
                        if changed.is_err() { return; }
                        let window = debounce_window("requirement/watch-debounce");
                        tokio::pin!(window);
                        loop {
                            tokio::select! { biased;
                                _ = &mut window => break,
                                r = prefix_rx.changed() => { if r.is_err() { return; } }
                            }
                        }
                        true
                    }
                    _ = mycelium_core::sim_seam::sleep_ms("requirement/watch-expiry", sleep.unwrap_or(0)), if sleep.is_some() => false,
                };
                let judged_at = now_ms(); // before the read it judges (`watch_capabilities`)
                let providers = resolve_filter_against_kv(&ctx, &filter, Door::Background);
                let status = if providers.is_empty() {
                    RequirementStatus::Unsatisfied { filter: filter.clone() }
                } else {
                    RequirementStatus::Satisfied { providers }
                };
                if woke_on_change {
                    // As before: every key change is sent.
                    if tx.send(status).is_err() { return; }
                } else {
                    // A timer wake sends only what changed, so a receiver sees an expiry, not a tick.
                    tx.send_if_modified(|cur| { if *cur == status { return false; } *cur = status; true });
                    if tx.is_closed() { return; }
                }
                #[cfg(test)] super::capability_ops::test_judge_lag(&ctx.node_id).await;
                wake_at = next_change(&kv_state, judged_at);
            }
        });
        rx
    }

    /// Picks a group member that satisfies all requirement filters with the lowest load.
    pub fn suggest_leader_with_requirements(
        &self,
        group:        &str,
        requirements: &[CapFilter],
    ) -> Option<NodeId> {
        let members = group_members_ctx(&self.ctx, group);
        if members.is_empty() { return None; }
        // Caller-facing, one read across the loop, so a refused advertiser is counted once (R2-4).
        let read = super::capability_ops::AuthzRead::new(&self.ctx, Door::Caller);
        let now = now_ms();
        let mut candidates: Vec<NodeId> = members.into_iter()
            .filter(|m| {
                requirements.iter().all(|req| {
                    super::capability_ops::resolve_filter_in(&read, req, now).iter().any(|(provider, _)| provider == m)
                })
            })
            .collect();
        if candidates.is_empty() { return None; }
        candidates.sort_by(|a, b| {
            let la = aggregate_fill(&self.ctx.kv_state, a);
            let lb = aggregate_fill(&self.ctx.kv_state, b);
            la.partial_cmp(&lb).unwrap_or(std::cmp::Ordering::Equal)
        });
        candidates.into_iter().next()
    }

    // ── Emergent groups ──────────────────────────────────────────────────────

    /// Publishes a [`CapabilityGroupDef`] to the mesh and re-asserts it on every `interval`.
    ///
    /// **Capability groups** control **emergent discovery**: each node independently evaluates
    /// the group's capability filter against its own advertised capabilities. Nodes that match
    /// self-join and project their capabilities into `gcap/{group}/...`; no coordinator assigns
    /// membership. The group becomes visible to `resolve_wiring` and `watch_wiring` automatically.
    ///
    /// This is distinct from **signal boundary groups** (`MeshHandle::join_group`), which control
    /// **explicit routing**: a node joins by calling `join_group` directly, and
    /// `SignalScope::Group(name)` then delivers only to current members.
    ///
    /// Drop the returned [`CapabilityGroupHandle`] to retract the definition. This node's stop, or its death, does not:
    /// the definition stays in the fleet, and the groups' members with it.
    #[must_use]
    pub fn define_capability_group(
        &self,
        group:    impl Into<Arc<str>>,
        def:      CapabilityGroupDef,
        interval: Duration,
    ) -> CapabilityGroupHandle {
        let group: Arc<str> = group.into();
        let (cancel_tx, cancel_rx) = tokio::sync::oneshot::channel::<()>();
        // A group name, or a `provides` name, that is not a key segment is refused: the handle holds
        // nothing and no definition is published (#613's review, finding 6).
        let problem = crate::capability::capability_group_name_problem(&group)
            .or_else(|| def.provides.iter().find_map(|c| crate::capability::capability_name_problem(&c.namespace, &c.name)));
        if let Some(problem) = problem {
            warn!(group = %group, problem, "define_capability_group: refused; nothing is defined");
            return CapabilityGroupHandle { _kept: None, _retract: cancel_tx, group };
        }
        let shutdown_rx            = self.ctx.shutdown_tx.subscribe();
        let ctx: Arc<TaskCtx>      = Arc::clone(&self.ctx);
        let kv_key: Arc<str>       = Arc::from(format!("cap-group/{}", group).as_str());
        let def_arc                = Arc::new(def);
        let payload_fn: mycelium_core::kv_persist::PersistPayloadFn = {
            let def = Arc::clone(&def_arc);
            Arc::new(move || def.encode())
        };
        let (kept, task) = mycelium_core::kv_persist::run_kv_persist_task_kept(
            Arc::clone(&ctx.core), cancel_rx, shutdown_rx, kv_key, interval, payload_fn,
        );
        self.ctx.spawn_task(task);
        CapabilityGroupHandle { _kept: Some(kept), _retract: cancel_tx, group }
    }

    // ── Wiring ───────────────────────────────────────────────────────────────

    /// Resolves the wiring state for `filter` against the local KV view.
    pub fn resolve_wiring(&self, filter: &CapFilter) -> WiringStatus {
        wiring_snapshot(&self.ctx, filter, Door::Caller)
    }

    /// Like `resolve` but annotates each provider with its shared locality depth.
    pub fn resolve_with_locality(
        &self,
        filter: &CapFilter,
        pref:   LocalityPreference,
    ) -> Vec<(NodeId, Capability, usize)> {
        let self_loc = self_locality_ctx(&self.ctx);
        let mut annotated: Vec<(NodeId, Capability, usize)> = self.resolve(filter)
            .into_iter()
            .map(|(node_id, cap)| {
                let depth = locality_depth(&self.ctx.kv_state, self_loc.as_ref(), &node_id);
                (node_id, cap, depth)
            })
            .collect();
        apply_locality_pref(&mut annotated, pref, |(_, _, d)| *d);
        annotated
    }

    /// Locality-aware version of [`resolve_wiring`](Self::resolve_wiring).
    pub fn resolve_wiring_with_locality(
        &self,
        filter: &CapFilter,
        pref:   LocalityPreference,
    ) -> WiringStatus {
        let self_loc = self_locality_ctx(&self.ctx);
        let raw = wiring_snapshot(&self.ctx, filter, Door::Caller);
        let WiringStatus::Wired { providers } = raw else { return raw; };
        let mut annotated: Vec<WiringProvider> = providers.into_iter()
            .map(|p| annotate_provider_with_locality(p, &self.ctx.kv_state, self_loc.as_ref()))
            .collect();
        apply_locality_pref(&mut annotated, pref, provider_depth);
        if annotated.is_empty() {
            WiringStatus::Unwired { filter: filter.clone() }
        } else {
            WiringStatus::Wired { providers: annotated }
        }
    }

    /// Push-based view of the wiring state for `filter`.
    pub fn watch_wiring(&self, filter: CapFilter) -> watch::Receiver<WiringStatus> {
        let cap_needle  = format!("/{}/{}",  filter.namespace, filter.name);
        let gcap_needle = format!("/{}/{}/", filter.namespace, filter.name);
        let (cap_expiry, gcap_expiry) = (cap_needle.clone(), gcap_needle.clone());
        // Subscribed before the initial snapshot (`watch_requirement`).
        let mut cap_rx  = kv_subscribe_prefix_with_predicate(
            &self.ctx, Arc::<str>::from("cap/"),  move |k| k.ends_with(&cap_needle));
        let mut gcap_rx = kv_subscribe_prefix_with_predicate(
            &self.ctx, Arc::<str>::from("gcap/"), move |k| k.contains(&gcap_needle));
        let initial_judged = now_ms(); // read before the snapshot it judges (`watch_capabilities`' `judged_at`)
        let initial  = wiring_snapshot(&self.ctx, &filter, Door::Background);
        #[cfg(test)] super::capability_ops::test_after_snapshot(&self.ctx.node_id);
        let (tx, rx) = watch::channel(initial);
        let kv_state = Arc::clone(&self.ctx.kv_state);
        let ctx = Arc::clone(&self.ctx);
        let mut shutdown_rx = self.ctx.shutdown_tx.subscribe();
        self.ctx.spawn_task(async move {
            // Also woken when the next `cap/` or `gcap/` entry it reads changes freshness (ER15, R10-07), or crosses the
            // filter's `max_age`, which `wiring_snapshot` applies (ER35, R10-04).
            let max_age = filter.max_age;
            let next_change = |kv: &crate::store::KvState, now: u64| {
                [
                    next_freshness_change_ms(kv, "cap/", |k| k.ends_with(&cap_expiry), max_age, now),
                    next_freshness_change_ms(kv, "gcap/", |k| k.contains(&gcap_expiry), max_age, now),
                ].into_iter().flatten().min()
            };
            #[cfg(test)] super::capability_ops::test_judge_lag(&ctx.node_id).await; // the initial judgement's lag too
            let mut wake_at = next_change(&kv_state, initial_judged);
            loop {
                let sleep = wake_at.map(|at| expiry_sleep_ms(at, now_ms()));
                let woke_on_change = tokio::select! { biased;
                    _ = await_shutdown(&mut shutdown_rx) => return,
                    r = cap_rx.changed()  => { if r.is_err() { return; } true }
                    r = gcap_rx.changed() => { if r.is_err() { return; } true }
                    _ = mycelium_core::sim_seam::sleep_ms("wiring/watch-expiry", sleep.unwrap_or(0)), if sleep.is_some() => false,
                };
                if woke_on_change {
                    let window = debounce_window("wiring/watch-debounce");
                    tokio::pin!(window);
                    loop {
                        tokio::select! { biased;
                            _ = &mut window => break,
                            r = cap_rx.changed()  => { if r.is_err() { return; } }
                            r = gcap_rx.changed() => { if r.is_err() { return; } }
                        }
                    }
                }
                let judged_at = now_ms(); // before the snapshot it judges (`watch_capabilities`)
                let next = wiring_snapshot(&ctx, &filter, Door::Background);
                // Compare-and-publish inside one hold (lock-free-and-atomics rule: watch
                // state is mutated only via send_if_modified) — a separate borrow()+send()
                // is the shape the 2026-07-21 sweep flags, even when no lost update is possible.
                tx.send_if_modified(|cur| { if *cur == next { return false; } *cur = next; true });
                if tx.is_closed() { return; }
                #[cfg(test)] super::capability_ops::test_judge_lag(&ctx.node_id).await;
                wake_at = next_change(&kv_state, judged_at);
            }
        });
        rx
    }

    /// Emits `kind` to the best wired provider for `filter`.
    pub fn signal_wired_via(
        &self,
        filter:  &CapFilter,
        kind:    impl Into<Arc<str>>,
        payload: impl Into<Bytes>,
    ) -> crate::capability::WiredEmitOutcome {
        super::wiring::signal_wired_via_ctx(&self.ctx, filter, kind.into(), payload.into(), None)
    }

    /// Locality-aware version of [`signal_wired_via`](Self::signal_wired_via).
    pub fn signal_wired_via_locality(
        &self,
        filter:  &CapFilter,
        kind:    impl Into<Arc<str>>,
        payload: impl Into<Bytes>,
        pref:    LocalityPreference,
    ) -> crate::capability::WiredEmitOutcome {
        super::wiring::signal_wired_via_ctx(&self.ctx, filter, kind.into(), payload.into(), Some(pref))
    }

    // ── Demand ───────────────────────────────────────────────────────────────

    /// Snapshot count of declared demand vs. available providers for `filter`.
    pub fn demand(&self, filter: &CapFilter) -> DemandStatus {
        demand_snapshot(&self.ctx, filter, Door::Caller)
    }

    /// The distinct filters of the fresh requirements declared for `(ns, name)`, from every node — what is asked
    /// for, attributes included, where [`demand`](Self::demand) counts only that the name is wanted. A provisioner
    /// reads it to install the catalogue line that satisfies a requirement rather than the first line of that name
    /// (ER20). A snapshot of the KV as gossiped, as `demand` is.
    pub fn requirement_filters(&self, ns: &str, name: &str) -> Vec<CapFilter> {
        super::demand::requirement_filters(&self.ctx.kv_state, ns, name)
    }

    /// Push-based view of demand pressure for `filter`.
    pub fn watch_demand(&self, filter: CapFilter) -> watch::Receiver<DemandStatus> {
        let needle_endswith = format!("/{}/{}",  filter.namespace, filter.name);
        let needle_contains = format!("/{}/{}/", filter.namespace, filter.name);
        let req_needle  = needle_endswith.clone();
        let cap_needle  = needle_endswith;
        let gcap_needle = needle_contains;
        let (req_expiry, cap_expiry, gcap_expiry) = (req_needle.clone(), cap_needle.clone(), gcap_needle.clone());
        let mut req_rx  = kv_subscribe_prefix_with_predicate(
            &self.ctx, Arc::<str>::from("req/"),  move |k| k.ends_with(&req_needle));
        let mut cap_rx  = kv_subscribe_prefix_with_predicate(
            &self.ctx, Arc::<str>::from("cap/"),  move |k| k.ends_with(&cap_needle));
        let mut gcap_rx = kv_subscribe_prefix_with_predicate(
            &self.ctx, Arc::<str>::from("gcap/"), move |k| k.contains(&gcap_needle));
        // Subscribed above, before the initial snapshot (`watch_requirement`).
        let initial_judged = now_ms(); // read before the snapshot it judges (`watch_capabilities`' `judged_at`)
        let initial  = demand_snapshot(&self.ctx, &filter, Door::Background);
        #[cfg(test)] super::capability_ops::test_after_snapshot(&self.ctx.node_id);
        let (tx, rx) = watch::channel(initial);
        let mut shutdown_rx = self.ctx.shutdown_tx.subscribe();
        let kv_state = Arc::clone(&self.ctx.kv_state);
        let ctx = Arc::clone(&self.ctx);
        self.ctx.spawn_task(async move {
            // Also woken when the next `req/`, `cap/` or `gcap/` entry it reads changes freshness (ER15, R10-07), or an
            // advertisement crosses the filter's `max_age`, which `demand_snapshot` applies to providers only (ER35).
            let max_age = filter.max_age;
            let next_change = |kv: &crate::store::KvState, now: u64| {
                [
                    next_freshness_change_ms(kv, "req/", |k| k.ends_with(&req_expiry), None, now),
                    next_freshness_change_ms(kv, "cap/", |k| k.ends_with(&cap_expiry), max_age, now),
                    next_freshness_change_ms(kv, "gcap/", |k| k.contains(&gcap_expiry), max_age, now),
                ].into_iter().flatten().min()
            };
            #[cfg(test)] super::capability_ops::test_judge_lag(&ctx.node_id).await; // the initial judgement's lag too
            let mut wake_at = next_change(&kv_state, initial_judged);
            loop {
                let sleep = wake_at.map(|at| expiry_sleep_ms(at, now_ms()));
                let woke_on_change = tokio::select! { biased;
                    _ = await_shutdown(&mut shutdown_rx) => return,
                    r = req_rx.changed()  => { if r.is_err() { return; } true }
                    r = cap_rx.changed()  => { if r.is_err() { return; } true }
                    r = gcap_rx.changed() => { if r.is_err() { return; } true }
                    _ = mycelium_core::sim_seam::sleep_ms("demand/watch-expiry", sleep.unwrap_or(0)), if sleep.is_some() => false,
                };
                if woke_on_change {
                    let window = debounce_window("demand/watch-debounce");
                    tokio::pin!(window);
                    loop {
                        tokio::select! { biased;
                            _ = &mut window => break,
                            r = req_rx.changed()  => { if r.is_err() { return; } }
                            r = cap_rx.changed()  => { if r.is_err() { return; } }
                            r = gcap_rx.changed() => { if r.is_err() { return; } }
                        }
                    }
                }
                let judged_at = now_ms(); // before the snapshot it judges (`watch_capabilities`)
                let next = demand_snapshot(&ctx, &filter, Door::Background);
                tx.send_if_modified(|cur| { if *cur == next { return false; } *cur = next; true });
                if tx.is_closed() { return; }
                #[cfg(test)] super::capability_ops::test_judge_lag(&ctx.node_id).await;
                wake_at = next_change(&kv_state, judged_at);
            }
        });
        rx
    }

    // ── Opacity / load pheromone ─────────────────────────────────────────────

    /// Returns all peer load states newer than `max_age`, sorted highest-fill first.
    pub fn peer_load(&self, max_age: Duration) -> Vec<(Arc<str>, Arc<str>, LoadState)> {
        peer_load_ctx(&self.ctx, max_age)
    }

    /// Returns a `watch::Receiver` that fires whenever `load/{node_id}/{kind}` changes.
    #[must_use]
    pub fn peer_load_rx(
        &self,
        node_id: &NodeId,
        kind: &str,
    ) -> tokio::sync::watch::Receiver<Option<LoadState>> {
        use crate::signal::decode_load_state;
        let mut raw_rx = kv_subscribe(&self.ctx, format!("{}{}/{}", kv_ns::LOAD, node_id, kind));
        let initial = raw_rx.borrow().as_ref().and_then(decode_load_state);
        let (tx, rx) = tokio::sync::watch::channel(initial);
        tokio::spawn(async move {
            loop {
                if raw_rx.changed().await.is_err() { break; }
                let decoded = raw_rx.borrow().as_ref().and_then(decode_load_state);
                if tx.send(decoded).is_err() { break; }
            }
        });
        rx
    }

    /// Starts an adaptive opacity governor for `kind`.
    ///
    /// Returns an [`OpacityHandle`] whose drop stops the governor.
    pub fn manage_opacity(
        &self,
        kind:  impl Into<Arc<str>>,
        scope: crate::signal::SignalScope,
        hint:  OpacityHint,
    ) -> OpacityHandle {
        manage_opacity_ctx(&self.ctx, kind.into(), scope, hint)
    }

    /// Like [`manage_opacity`](Self::manage_opacity) but with an application gate.
    pub fn manage_opacity_gated<F>(
        &self,
        kind:  impl Into<Arc<str>>,
        scope: crate::signal::SignalScope,
        hint:  OpacityHint,
        gate:  F,
    ) -> OpacityHandle
    where
        F: Fn(&OpacityState) -> bool + Send + 'static,
    {
        manage_opacity_gated_ctx(&self.ctx, kind.into(), scope, hint, Some(gate))
    }

    /// Returns the combined load signal for `kind`. `0.0` = transparent, `1.0` = fully saturated.
    pub fn opacity(&self, kind: &str) -> f32 {
        opacity_ctx(&self.ctx, kind)
    }

    /// True if this node's own pheromone trail for `kind` records `is_opaque`.
    pub fn is_opaque(&self, kind: &str) -> bool {
        kv_get(&self.ctx, &format!("{}{}/{}", kv_ns::LOAD, self.ctx.node_id, kind))
            .and_then(|b| crate::signal::decode_load_state(&b))
            .map(|s| s.is_opaque)
            .unwrap_or(false)
    }

    /// Effective load — max of durable pheromone fill ratio and live in-memory channel fill.
    pub fn effective_opacity(&self, kind: &str) -> f32 {
        effective_opacity_ctx(&self.ctx, kind)
    }

    /// True if `node`'s pheromone trail for `kind` records `is_opaque` within `max_age`.
    ///
    /// A node that stays full stamps its mark again every third of the shortest bound the library's own readers use: ten
    /// seconds, two `health_check_interval_secs` or `signal_window_secs`, so about every 3.3 s at the defaults. A
    /// `max_age` below that bound can read a full node as free between two renewals; the stamp is the other node's clock,
    /// so allow for its skew too.
    pub fn is_node_opaque(&self, node: &NodeId, kind: &str, max_age: Duration) -> bool {
        use std::time::{SystemTime, UNIX_EPOCH};
        let now_ms_val = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis() as u64;
        kv_get(&self.ctx, &format!("{}{}/{}", kv_ns::LOAD, node, kind))
            .and_then(|b| crate::signal::decode_load_state(&b))
            .map(|s| s.is_opaque && now_ms_val.saturating_sub(s.written_at_ms) <= max_age.as_millis() as u64)
            .unwrap_or(false)
    }

    // ── Leader suggestion ────────────────────────────────────────────────────

    /// Returns the group member with the lowest observed load for `kind`.
    pub fn suggest_leader(&self, group: &str, kind: &str, max_age: Duration) -> NodeId {
        super::helpers::suggest_leader_ctx(&self.ctx, group, kind, max_age)
    }
}

/// Test-only hook run at the moment a capability's advertisement is handed to its persist task —
/// what a test needs to see what a caller resolving the ad at once would find (keyed by node).
#[cfg(test)]
pub(crate) mod on_advertise {
    use super::TaskCtx;
    use std::sync::Arc;

    pub(crate) type Hook = Arc<dyn Fn(&TaskCtx) + Send + Sync>;
    static HOOKS: std::sync::LazyLock<papaya::HashMap<String, Hook>> = std::sync::LazyLock::new(papaya::HashMap::new);

    pub(crate) fn run(ctx: &TaskCtx) {
        let hook = HOOKS.pin().get(&ctx.node_id.to_string()).cloned();
        if let Some(hook) = hook {
            hook(ctx);
        }
    }

    #[cfg(feature = "llm")] // its one user is the `llm` build's ordering test
    pub(crate) fn set(node: &crate::node_id::NodeId, hook: Hook) { HOOKS.pin().insert(node.to_string(), hook); }

    #[cfg(feature = "llm")] // its one user is the `llm` build's ordering test
    pub(crate) fn clear(node: &crate::node_id::NodeId) { HOOKS.pin().remove(&node.to_string()); }
}
