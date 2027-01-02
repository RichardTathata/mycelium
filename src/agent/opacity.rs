use crate::framing::{dispatch_gossip_try_send, make_gossip_update, ForwardHint};
use crate::signal::{
    decode_load_state, encode_load_state, kv_ns, LoadState, OpacityHandle, OpacityHint,
    OpacityState,
};
use crate::store::{apply_and_notify, KvState};
use bytes::Bytes;
use std::{
    sync::Arc,
    time::Duration,
};
use tokio::time;

use super::{GossipAgent, TaskCtx};
use super::helpers::{emit_signal, kv_get, kv_scan_prefix};
use crate::control::{self, ConfidenceBound, ControlSpec, Profile};

impl GossipAgent {
    /// Returns all peer load states newer than `max_age`, sorted highest-fill first.
    pub fn peer_load(&self, max_age: Duration) -> Vec<(Arc<str>, Arc<str>, LoadState)> {
        self.capabilities().peer_load(max_age)
    }

    /// Returns a `watch::Receiver` that fires whenever `load/{node_id}/{kind}` changes.
    #[must_use]
    pub fn peer_load_rx(
        &self,
        node_id: &crate::node_id::NodeId,
        kind: &str,
    ) -> tokio::sync::watch::Receiver<Option<LoadState>> {
        self.capabilities().peer_load_rx(node_id, kind)
    }

    /// Starts an adaptive opacity governor for `kind`.
    pub fn manage_opacity(
        &self,
        kind:  impl Into<Arc<str>>,
        scope: crate::signal::SignalScope,
        hint:  OpacityHint,
    ) -> OpacityHandle {
        self.capabilities().manage_opacity(kind, scope, hint)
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
        self.capabilities().manage_opacity_gated(kind, scope, hint, gate)
    }

    /// Returns the combined load signal for `kind`.
    pub fn opacity(&self, kind: &str) -> f32 {
        self.capabilities().opacity(kind)
    }

    /// True if this node's own pheromone trail for `kind` records `is_opaque`.
    pub fn is_opaque(&self, kind: &str) -> bool {
        self.capabilities().is_opaque(kind)
    }

    /// Effective load for `kind` — max of the durable pheromone `fill_ratio`
    /// and the live in-memory channel fill.
    pub fn effective_opacity(&self, kind: &str) -> f32 {
        self.capabilities().effective_opacity(kind)
    }

    /// True if `node`'s pheromone trail for `kind` records `is_opaque`
    /// and was written within `max_age`.
    pub fn is_node_opaque(&self, node: &crate::node_id::NodeId, kind: &str, max_age: Duration) -> bool {
        self.capabilities().is_node_opaque(node, kind, max_age)
    }
}

// ── Free helpers for ConsensusHandle / opacity ctx ───────────────────────────

/// Returns the combined load signal for `kind` via a `TaskCtx` reference.
/// Used by `ConsensusHandle` methods that don't have a `GossipAgent` reference.
pub(super) fn opacity_ctx(ctx: &TaskCtx, kind: &str) -> f32 {
    let handler_fill = ctx.signal_handlers.fill_ratio(&Arc::from(kind));
    handler_fill.max(crate::framing::gossip_shard_fill(&ctx.gossip_txs))
}

/// Effective load for `kind` via a `TaskCtx` reference — max of durable pheromone
/// and live in-memory channel fill.
pub(super) fn effective_opacity_ctx(ctx: &TaskCtx, kind: &str) -> f32 {
    let load_key = format!("{}{}/{}", kv_ns::LOAD, ctx.node_id, kind);
    let pheromone = kv_get(ctx, &load_key)
        .and_then(|b| crate::signal::decode_load_state(&b))
        .map(|s| s.fill_ratio)
        .unwrap_or(0.0);
    pheromone.max(opacity_ctx(ctx, kind))
}

/// Count of `member_ids` nodes that have any opaque load entry fresher than `max_age`
/// via a `TaskCtx` reference.
#[cfg(feature = "consensus")]
pub(super) fn count_opaque_members_ctx(
    ctx:        &TaskCtx,
    member_ids: &ahash::AHashSet<String>,
    max_age:    std::time::Duration,
) -> usize {
    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH).unwrap_or_default()
        .as_millis() as u64;
    let max_age_ms = max_age.as_millis() as u64;
    kv_scan_prefix(ctx, kv_ns::LOAD)
        .into_iter()
        .filter(|(k, bytes)| {
            let tail = k.strip_prefix(kv_ns::LOAD).unwrap_or("");
            let slash = tail.find('/').unwrap_or(tail.len());
            member_ids.contains(&tail[..slash])
                && crate::signal::decode_load_state(bytes)
                    .map(|s| s.is_opaque
                        && now_ms.saturating_sub(s.written_at_ms) <= max_age_ms)
                    .unwrap_or(false)
        })
        .count()
}

/// Count of all nodes with any opaque load entry fresher than `max_age`
/// via a `TaskCtx` reference.
#[cfg(feature = "consensus")]
pub(super) fn count_opaque_system_ctx(ctx: &TaskCtx, max_age: std::time::Duration) -> usize {
    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH).unwrap_or_default()
        .as_millis() as u64;
    let max_age_ms = max_age.as_millis() as u64;
    kv_scan_prefix(ctx, kv_ns::LOAD)
        .into_iter()
        .filter(|(_, bytes)| {
            crate::signal::decode_load_state(bytes)
                .map(|s| s.is_opaque && now_ms.saturating_sub(s.written_at_ms) <= max_age_ms)
                .unwrap_or(false)
        })
        .count()
}

/// Returns all peer load states newer than `max_age` via a `TaskCtx` reference.
pub(super) fn peer_load_ctx(
    ctx:     &TaskCtx,
    max_age: std::time::Duration,
) -> Vec<(Arc<str>, Arc<str>, crate::signal::LoadState)> {
    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH).unwrap_or_default()
        .as_millis() as u64;
    let max_age_ms = max_age.as_millis() as u64;
    let mut results: Vec<(Arc<str>, Arc<str>, crate::signal::LoadState)> =
        kv_scan_prefix(ctx, kv_ns::LOAD)
            .into_iter()
            .filter_map(|(key, bytes)| {
                let tail = key.strip_prefix(kv_ns::LOAD)?;
                let slash = tail.find('/')?;
                let node_str: Arc<str> = Arc::from(&tail[..slash]);
                let kind_str: Arc<str> = Arc::from(&tail[slash + 1..]);
                let state = crate::signal::decode_load_state(&bytes)?;
                if now_ms.saturating_sub(state.written_at_ms) > max_age_ms {
                    return None;
                }
                Some((node_str, kind_str, state))
            })
            .collect();
    results.sort_by(|a, b| b.2.fill_ratio.partial_cmp(&a.2.fill_ratio).unwrap_or(std::cmp::Ordering::Equal));
    results
}

// ── Free helpers for opaque-count callbacks ───────────────────────────────────

/// Counts group members with any opaque load entry fresher than `max_age_ms`.
///
/// Used by `group_propose` to build the mid-ballot opaque-recompute callback so that
/// the `propose()` function (Layer III) doesn't read `KvState` directly.
#[cfg(feature = "consensus")]
pub(super) fn count_opaque_members_in_kv(
    kv_state:   &KvState,
    member_ids: &ahash::AHashSet<String>,
    max_age_ms: u64,
    now_ms:     u64,
) -> usize {
    let prefix = kv_ns::LOAD;
    let seg = prefix.find('/').map_or(prefix, |i| &prefix[..i]);
    let store = kv_state.store.pin();
    let idx   = kv_state.prefix_index.pin();

    let is_opaque_member = |key: &Arc<str>| -> bool {
        if !key.starts_with(prefix) { return false; }
        let tail = key.strip_prefix(prefix).unwrap_or("");
        let slash = tail.find('/').unwrap_or(tail.len());
        if !member_ids.contains(&tail[..slash]) { return false; }
        store.get(key.as_ref())
            .and_then(|e| e.data.as_ref().and_then(decode_load_state))
            .map(|s| s.is_opaque && now_ms.saturating_sub(s.written_at_ms) <= max_age_ms)
            .unwrap_or(false)
    };

    if let Some(bucket) = idx.get(seg) {
        bucket.pin().iter().filter(|(k, _)| is_opaque_member(k)).count()
    } else {
        store.iter()
            .filter(|(k, v)| k.starts_with(prefix) && v.data.is_some() && is_opaque_member(k))
            .count()
    }
}

/// The freshness bound an opaque mark is counted within — the one the consensus counters use
/// (`count_opaque_system_ctx`, `count_opaque_all_in_kv`: two health-check intervals), so this
/// node reads its own marks the way a peer reads them.
pub(crate) fn opaque_freshness_ms(cfg: &crate::config::GossipConfig) -> u64 {
    cfg.health_check_interval_secs.saturating_mul(2_000)
}

/// The shortest bound the library itself reads a peer's mark with, whatever the configuration: `mycelium-reason`'s
/// `load_max_age` default.
const SHORTEST_FIXED_BOUND_MS: u64 = 10_000;

/// How often a mark that is still held is stamped again: a third of the shortest bound the library's own readers use
/// (ten seconds, [`opaque_freshness_ms`], `signal_window_secs`), so one renewal lost or late does not make a full node
/// read as free. 3.3 s at the defaults, and one gossiped KV write per held mark each time.
pub(crate) fn mark_renewal_ms(cfg: &crate::config::GossipConfig) -> u64 {
    let shortest = SHORTEST_FIXED_BOUND_MS.min(opaque_freshness_ms(cfg)).min(cfg.signal_window_secs.saturating_mul(1_000));
    (shortest / 3).max(250)
}

/// An opaque mark stamped now.
fn mark(fill_ratio: f32) -> Bytes {
    encode_load_state(&LoadState { fill_ratio, is_opaque: true, written_at_ms: mycelium_core::sim_seam::wall_now_ms() })
}

/// Writes this node's opaque mark under `key` and gossips it: a requirement's first write and every renewal. Through the
/// soft-state gate, which shutdown closes before its sweep (#627's review), so a renewal never follows the sweep's tombstone.
pub(super) fn write_mark(ctx: &TaskCtx, key: &Arc<str>, fill_ratio: f32) {
    let payload = mark(fill_ratio);
    ctx.soft_state_gate.write(|| {
        let upd = make_gossip_update(&ctx.node_id, ctx.default_ttl, Arc::clone(key), payload, false, &ctx.hlc);
        apply_and_notify(&ctx.kv_state, &upd);
        mycelium_core::ops::count_local_write(false);
        dispatch_gossip_try_send(&ctx.gossip_txs, crate::framing::local_kv_wire_msg(ctx, upd), ctx.node_id.id_hash(), ForwardHint::All, &ctx.kv_state.dropped_frames);
    });
}

/// Returns `true` if this node has any `sys/load/{node_id}/*` entry marking `is_opaque`.
///
/// **Unaged, by design.** A requirement's mark (`capability_ops.rs`), a group requirement's
/// (`emergent_groups.rs`) and the governor's own are **transitions**: whoever raised one lowers it, and
/// `BOUNDARY_TRANSPARENT` is emitted when it goes. Their stamps are renewed for the peers
/// ([`mark_renewal_ms`]), who cannot tell a mark still held from a dead node's. Ageing them here — tried 2026-10-09 and caught by
/// the adversarial review of #584 — made `is_overloaded()`, `SelfDegraded` and the deferral hook
/// read the node as transparent after two health intervals while the requirement still held it
/// opaque, disagreeing with `CapabilitiesHandle::is_opaque`. The one mark that is a stamp with no
/// owner to lower it is the snapshot's, which [`defer_snapshot_on_self_opacity`] ages alone.
///
/// Encapsulates the Layer I prefix scan here in Layer II (opacity.rs) so that
/// `ConsensusEngine` (Layer III) does not read `KvState` directly for this query.
pub(crate) fn is_self_opaque(kv_state: &KvState, node_id: &crate::node_id::NodeId) -> bool {
    any_self_mark(kv_state, node_id, |_, s| s.is_opaque)
}

/// Clear this node's own replayed opacity marks at start — every live `sys/load/{node_id}/…` the store holds once
/// persistence has replayed (F1 of the ER11 enumeration; the maintainer's decision of 2026-11-28). Those marks state
/// what a previous process observed; [`is_self_opaque`] reads them unaged, and the process now starting raised none of
/// them, so it would read itself opaque until something lowered a mark it does not know it holds. Each owner — a
/// requirement's watcher, a group requirement, the opacity governor — derives its mark again from what it observes
/// now. **Only this node's keys** (`sys/load/{node_id}/`, a self-owned `sys/` prefix): another node's mark is that
/// node's to state. Applied locally; the startup snapshot that follows persists the tombstones and anti-entropy
/// carries them to peers. Returns how many marks were cleared.
pub(crate) fn clear_own_replayed_marks(ctx: &mycelium_core::CoreCtx, node_id: &crate::node_id::NodeId) -> usize {
    let prefix = format!("{}{}/", kv_ns::LOAD, node_id);
    let held = crate::store::scan_kv_prefix(&ctx.kv_state, &prefix);
    for (key, _) in &held {
        let upd = make_gossip_update(&ctx.node_id, ctx.default_ttl, Arc::clone(key), Bytes::new(), true, &ctx.hlc);
        apply_and_notify(&ctx.kv_state, &upd);
        mycelium_core::ops::count_local_write(true);
    }
    held.len()
}

/// The kind under which `do_snapshot` marks the node opaque for the snapshot's duration.
const PERSISTENCE_KIND: &str = "persistence";

/// The snapshot-deferral hook's reading: any self-opacity mark defers the timer snapshot — except
/// the snapshot's **own** mark (`sys/load/{self}/persistence`), which counts only within
/// `max_age_ms` ([`opaque_freshness_ms`]). That mark is a stamp, not a transition: `do_snapshot`
/// raises and lowers it, and a failed snapshot used to return past the lowering, so a stale one
/// deferred every timer snapshot for ever while the fleet had stopped counting the node within
/// seconds (2026-10-09). Every other kind keeps [`is_self_opaque`]'s unaged reading.
pub(crate) fn defer_snapshot_on_self_opacity(kv_state: &KvState, node_id: &crate::node_id::NodeId, max_age_ms: u64) -> bool {
    let now_ms = mycelium_core::sim_seam::wall_now_ms();
    any_self_mark(kv_state, node_id, |kind, s| {
        s.is_opaque && (kind != PERSISTENCE_KIND || now_ms.saturating_sub(s.written_at_ms) <= max_age_ms)
    })
}

/// The one scan behind both readings: `pred(kind, state)` over every `sys/load/{node_id}/{kind}`.
fn any_self_mark(
    kv_state: &KvState,
    node_id: &crate::node_id::NodeId,
    pred: impl Fn(&str, &LoadState) -> bool,
) -> bool {
    let load_prefix = format!("{}{}/", kv_ns::LOAD, node_id);
    let seg = kv_ns::LOAD.split_once('/').map_or(kv_ns::LOAD, |(s, _)| s);
    let idx = kv_state.prefix_index.pin();
    idx.get(seg).map(|bucket| {
        let store = kv_state.store.pin();
        bucket.pin().iter()
            .filter(|(k, _)| k.starts_with(&*load_prefix))
            .any(|(k, _)| store.get(k.as_ref())
                .and_then(|e| e.data.as_ref().and_then(decode_load_state))
                .map(|s| pred(&k[load_prefix.len()..], &s))
                .unwrap_or(false)
            )
    }).unwrap_or(false)
}

/// Counts all nodes with any opaque load entry fresher than `max_age_ms`.
///
/// Used by `cluster_propose` to build the mid-ballot opaque-recompute callback.
#[cfg(feature = "consensus")]
pub(super) fn count_opaque_all_in_kv(
    kv_state:   &KvState,
    max_age_ms: u64,
    now_ms:     u64,
) -> usize {
    let prefix = kv_ns::LOAD;
    let seg = prefix.find('/').map_or(prefix, |i| &prefix[..i]);
    let store = kv_state.store.pin();
    let idx   = kv_state.prefix_index.pin();

    let is_opaque = |key: &Arc<str>| -> bool {
        if !key.starts_with(prefix) { return false; }
        store.get(key.as_ref())
            .and_then(|e| e.data.as_ref().and_then(decode_load_state))
            .map(|s| s.is_opaque && now_ms.saturating_sub(s.written_at_ms) <= max_age_ms)
            .unwrap_or(false)
    };

    if let Some(bucket) = idx.get(seg) {
        bucket.pin().iter().filter(|(k, _)| is_opaque(k)).count()
    } else {
        store.iter()
            .filter(|(k, v)| k.starts_with(prefix) && v.data.is_some() && is_opaque(k))
            .count()
    }
}

/// Free-function variant of `manage_opacity_impl` — no application gate.
pub(super) fn manage_opacity_ctx(
    ctx:  &Arc<TaskCtx>,
    kind: Arc<str>,
    scope: crate::signal::SignalScope,
    hint: OpacityHint,
) -> OpacityHandle {
    manage_opacity_gated_ctx(ctx, kind, scope, hint, None::<fn(&OpacityState) -> bool>)
}

/// The boundary transition an opacity-governor tick decides on. Extracted from the async tick loop
/// so the veto / library-override / hysteresis-clear decision is a **pure, deterministic** function —
/// testable without spawning the governor, whose 100 ms `time::interval` ticker starves under CI
/// parallel-test saturation (the source of a *recurring* flake: the integration test that waited on
/// the async emission was widened 3 s → 10 s → 30 s and still flaked twice). The invariant now lives
/// on the pure path; the async path is a wiring smoke.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum OpacityTransition {
    /// Emit `BOUNDARY_OPAQUE` — the node starts shedding.
    GoOpaque,
    /// Emit `BOUNDARY_TRANSPARENT` — the node stops shedding.
    GoTransparent,
    /// No boundary change this tick.
    Hold,
}

/// **Pure** — the trend-adjusted [`OpacityState`] for a tick, given the current + previous fill and
/// the already-`[0.4, 0.95]`-clamped threshold. A rising fill lowers the effective threshold
/// (trend adaptation); a falling one does not.
pub(crate) fn opacity_state_for(is_opaque: bool, fill_ratio: f32, prev_fill: f32, clamped_threshold: f32) -> OpacityState {
    let trend = fill_ratio - prev_fill;
    let trend_factor = (trend.max(0.0) * 2.0).min(0.4);
    let eff = clamped_threshold * (1.0 - trend_factor);
    OpacityState { fill_ratio, effective_threshold: eff, trend, is_opaque }
}

/// **Pure** — decide the boundary transition. The library **overrides** a vetoing gate once
/// `fill_ratio >= 1.0` (an unconditional shed at a full channel); below full, a `false` gate holds
/// the boundary transparent. Clearing requires fill to fall a full `hysteresis` below the effective
/// threshold (anti-oscillation).
pub(crate) fn opacity_transition(state: &OpacityState, gate_ok: bool, hysteresis: f32) -> OpacityTransition {
    if !state.is_opaque && state.fill_ratio >= state.effective_threshold {
        if gate_ok || state.fill_ratio >= 1.0 {
            OpacityTransition::GoOpaque
        } else {
            OpacityTransition::Hold
        }
    } else if state.is_opaque && state.fill_ratio < state.effective_threshold - hysteresis {
        OpacityTransition::GoTransparent
    } else {
        OpacityTransition::Hold
    }
}

/// **Pure** — the control contract's spacing over a proposed transition (item 4 PR 4b). Only the
/// **release** is spaced: `GoOpaque` is protective shedding, which the decisive rule says is never
/// held — a boundary that must shed sheds now, whatever it did a moment ago — and `Hold` is not an
/// action. The release is what flaps (opaque → transparent → opaque on a fill that hovers); the
/// hysteresis makes it rarer, the spacing bounds its rate outright.
pub(crate) fn spaced_transition(
    proposed: OpacityTransition,
    spec: &ControlSpec,
    last_action_ms: Option<u64>,
    now_ms: u64,
    profile: Profile,
) -> Spaced {
    // ADR §7: under `Legacy` the contract is not consulted; under `Observe` it is evaluated and
    // counted, holding nothing; the enforcing profiles hold.
    let too_soon = proposed == OpacityTransition::GoTransparent
        && profile != Profile::Legacy
        && !control::spacing_allows(spec, last_action_ms, now_ms);
    Spaced {
        transition: if too_soon && profile.enforces() { OpacityTransition::Hold } else { proposed },
        spaced: too_soon,
    }
}

/// What the release spacing decided: the transition to apply, and whether the proposed release
/// fell inside the spacing — held under an enforcing profile, counted under `Observe`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Spaced {
    pub transition: OpacityTransition,
    pub spaced: bool,
}

/// Like [`manage_opacity_ctx`] but with a generic gate predicate (monomorphized, no vtable).
pub(super) fn manage_opacity_gated_ctx<F>(
    ctx:  &Arc<TaskCtx>,
    kind: Arc<str>,
    scope: crate::signal::SignalScope,
    hint: OpacityHint,
    gate: Option<F>,
) -> OpacityHandle
where
    F: Fn(&OpacityState) -> bool + Send + 'static,
{
    let (cancel_tx, mut cancel_rx) = tokio::sync::oneshot::channel::<()>();
    let mut shutdown_rx = ctx.shutdown_tx.subscribe();
    let ctx = Arc::clone(ctx);
    let clamped_threshold = hint.threshold.clamp(0.4, 0.95);
    // Pre-compute the KV key once; cloning Arc<str> is a single atomic increment.
    let load_key: Arc<str> = Arc::from(format!("{}{}/{}", kv_ns::LOAD, ctx.node_id, kind).as_str());
    let init_load_key = Arc::clone(&load_key);
    let (init_is_opaque, init_fill) = ctx.kv_state.store.pin()
        .get(&*init_load_key)
        .and_then(|e| e.data.as_ref())
        .and_then(decode_load_state)
        .map(|ls| (ls.is_opaque, ls.fill_ratio))
        .unwrap_or((false, ctx.signal_handlers.fill_ratio(&kind)));
    // Registered here, not when the task is first polled: of two governors of one kind the newest holds the mark, in the
    // order they were started, and a handle dropped lowers only what its own governor holds (`HeldKey`).
    let held = mycelium_core::kv_persist::HeldKey::register(&ctx.core, load_key);
    let spawn_ctx = Arc::clone(&ctx);
    spawn_ctx.spawn_task(async move {
        // Through the timer seam (item 6), one stream per kind — two loops on one stream would hand
        // each other their ticks on replay.
        let mut ticker = mycelium_core::sim_seam::interval_ms(
            format!("opacity/{kind}/tick"),
            100,
            time::MissedTickBehavior::Skip,
        );
        let mut prev_fill = init_fill;
        let mut is_opaque = init_is_opaque;
        // The boundary's contract (item 4 PR 4b): one actuator per kind, spacing from the hint,
        // no settle timeout and no confidence bound — the loop's own input *is* the effect
        // channel, so every tick re-reads the effect before proposing, and the fill is this
        // node's own view. Settling is therefore the next tick, not a state to time out.
        let spec = ControlSpec {
            governor: "opacity".into(),
            actuator: format!("boundary/{kind}"),
            spacing_ms: hint.release_spacing_ms,
            settle_timeout_ms: 0,
            bound: ConfidenceBound::from_config(&ctx.config),
            profile: Profile::Legacy,
        };
        let mut last_action_ms: Option<u64> = None;
        let renewal_ms = mark_renewal_ms(&ctx.config);
        let mut marked_at_ms: u64 = 0;
        let mut dropped = false;
        loop {
            tokio::select! { biased;
                _ = &mut cancel_rx               => { dropped = true; break; }
                _ = shutdown_rx.wait_for(|v| *v) => break,
                _ = ticker.tick() => {
                    let handler_fill = ctx.signal_handlers.fill_ratio(&kind);
                    let fill_ratio = handler_fill.max(crate::framing::gossip_shard_fill(&ctx.gossip_txs));
                    let state = opacity_state_for(is_opaque, fill_ratio, prev_fill, clamped_threshold);
                    prev_fill = fill_ratio;
                    let gate_ok = gate.as_ref().map(|g| g(&state)).unwrap_or(true);
                    let now_ms = mycelium_core::sim_seam::mono_now_ns() / 1_000_000;
                    let proposed = opacity_transition(&state, gate_ok, hint.hysteresis);
                    let profile = Profile::from_u8(ctx.control_profile.load(std::sync::atomic::Ordering::Relaxed));
                    let Spaced { transition, spaced } = spaced_transition(proposed, &spec, last_action_ms, now_ms, profile);
                    if spaced {
                        ctx.opacity_releases_spaced.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        tracing::debug!(kind = %kind, held = profile.enforces(), "opacity: release inside the spacing");
                    }
                    match transition {
                        OpacityTransition::GoOpaque => {
                            last_action_ms = Some(now_ms);
                            emit_signal(&ctx, Arc::from(crate::signal::signal_kind::BOUNDARY_OPAQUE), scope.clone(), hint.payload.clone());
                            is_opaque = true;
                            held.reassert(mark(fill_ratio));
                            marked_at_ms = now_ms;
                        }
                        OpacityTransition::GoTransparent => {
                            last_action_ms = Some(now_ms);
                            emit_signal(&ctx, Arc::from(crate::signal::signal_kind::BOUNDARY_TRANSPARENT), scope.clone(), Bytes::new());
                            is_opaque = false;
                            held.clear();
                        }
                        // Still full: the peers count the mark only while its stamp is young. No second signal.
                        OpacityTransition::Hold if is_opaque && now_ms.saturating_sub(marked_at_ms) >= renewal_ms => {
                            held.reassert(mark(fill_ratio));
                            marked_at_ms = now_ms;
                        }
                        OpacityTransition::Hold => {}
                    }
                }
            }
        }
        // Nobody else lowers this governor's mark, and the node reads its own unaged: left here, it would turn work away
        // for ever. An older governor of the kind, still running and full, gets its own mark back instead.
        let key = Arc::clone(held.key());
        held.withdraw().await;
        if dropped && is_opaque && kv_get(&ctx, &key).is_none() {
            emit_signal(&ctx, Arc::from(crate::signal::signal_kind::BOUNDARY_TRANSPARENT), scope, Bytes::new());
        }
    });
    OpacityHandle { _cancel: cancel_tx }
}

#[cfg(test)]
mod tests {
    use crate::signal::{Signal, SignalHandlers, SignalScope};
    use crate::{GossipAgent, GossipConfig, NodeId};
    use bytes::Bytes;
    use std::{sync::Arc, time::Duration};

    fn make_agent() -> GossipAgent {
        GossipAgent::new(NodeId::new("127.0.0.1", 0).unwrap(), GossipConfig::default())
    }

    /// The snapshot-deferral hook read the snapshot's own `sys/load/{self}/persistence` mark as a
    /// reason to defer **however old it was**, while the fleet-side counters
    /// (`count_opaque_all_in_kv`, `count_opaque_system_ctx`) count a node opaque only within
    /// `max_age_ms`. A mark nobody lowered — a snapshot that failed past step 1, a crashed writer —
    /// therefore deferred every timer snapshot for ever, where a peer had stopped counting the node
    /// within seconds. Seen failing first: a mark an hour old read as a reason to defer.
    #[test]
    fn a_stale_self_opacity_mark_does_not_read_as_opaque() {
        use crate::signal::{encode_load_state, LoadState};
        let agent = make_agent();
        let key = format!("sys/load/{}/persistence", agent.node_id());
        let now = mycelium_core::sim_seam::wall_now_ms();
        let max_age_ms = super::opaque_freshness_ms(&agent.config);
        let stale = LoadState { fill_ratio: 1.0, is_opaque: true, written_at_ms: now - 3_600_000 };
        let _ = agent.kv().set(key.clone(), encode_load_state(&stale));
        assert!(!super::defer_snapshot_on_self_opacity(&agent.task_ctx.kv_state, agent.node_id(), max_age_ms),
            "a persistence mark older than the fleet's freshness bound is stale, not a reason to defer");
        let fresh = LoadState { fill_ratio: 1.0, is_opaque: true, written_at_ms: now };
        let _ = agent.kv().set(key, encode_load_state(&fresh));
        assert!(super::defer_snapshot_on_self_opacity(&agent.task_ctx.kv_state, agent.node_id(), max_age_ms), "a fresh mark defers");
        assert_eq!(max_age_ms, agent.config.health_check_interval_secs * 2 * 1000, "the same bound the consensus counters use");
    }

    /// The adversarial review of #584 (finding 1): the age bound aged **every** self-opacity mark —
    /// a requirement declared unmet (`capability_ops.rs`, stamped once) and the governor's own mark
    /// (written on `GoOpaque`, never re-stamped on `Hold`) read as transparent after two health
    /// intervals, so `is_overloaded()`, `SelfDegraded` and the deferral hook disagreed with
    /// `CapabilitiesHandle::is_opaque` while the requirement still held the node opaque and no
    /// `BOUNDARY_TRANSPARENT` had been emitted. Only the `persistence` mark is a stamp that can go
    /// stale without a transition; the other kinds keep transition semantics. Seen failing first:
    /// a requirement mark an hour old read as transparent.
    #[test]
    fn a_stale_requirement_mark_keeps_the_node_opaque_and_only_the_persistence_mark_ages() {
        use crate::signal::{encode_load_state, LoadState};
        let agent = make_agent();
        let now = mycelium_core::sim_seam::wall_now_ms();
        let max_age_ms = super::opaque_freshness_ms(&agent.config);
        let stale = |fill: f32| encode_load_state(&LoadState { fill_ratio: fill, is_opaque: true, written_at_ms: now - 3_600_000 });
        let req_key = format!("sys/load/{}/req/ai/llm", agent.node_id());
        let _ = agent.kv().set(req_key.clone(), stale(1.0));
        assert!(super::is_self_opaque(&agent.task_ctx.kv_state, agent.node_id()),
            "a requirement mark holds the node opaque however old it is — nothing lowered it");
        assert!(super::defer_snapshot_on_self_opacity(&agent.task_ctx.kv_state, agent.node_id(), max_age_ms),
            "the snapshot defers on an opacity that is still in force");
        let _ = agent.kv().delete(req_key);
        let persist_key = format!("sys/load/{}/persistence", agent.node_id());
        let _ = agent.kv().set(persist_key, stale(1.0));
        assert!(!super::defer_snapshot_on_self_opacity(&agent.task_ctx.kv_state, agent.node_id(), max_age_ms),
            "a persistence mark older than the bound is stale — it does not defer");
    }

    // ── The opacity decision, tested purely (no async governor, no ticker, no timeout). These are
    //    the deterministic authoritative gates for the veto/override + clear invariants that the
    //    integration tests (`test_manage_opacity_gate_…`) exercise through the flaky async path.

    /// Item 4 PR 4b — the release is spaced, the shed never is; and (ADR §7) the profile decides
    /// whether "spaced" means held: `Legacy` does not consult the spacing, `Observe` counts and
    /// proceeds, `EnforceLocal` holds.
    #[test]
    fn release_spacing_holds_the_release_and_never_the_shed() {
        use super::{spaced_transition, OpacityTransition, Spaced};
        use crate::control::{ConfidenceBound, ControlSpec, Profile};
        let spec = ControlSpec {
            governor: "opacity".into(),
            actuator: "boundary/k".into(),
            spacing_ms: 1_000,
            settle_timeout_ms: 0,
            bound: ConfidenceBound::default(),
            profile: Profile::Legacy,
        };
        let enforce = Profile::EnforceLocal;
        // A release inside the spacing is held; at the spacing, and with no prior action, it proceeds.
        assert_eq!(spaced_transition(OpacityTransition::GoTransparent, &spec, Some(0), 500, enforce),
            Spaced { transition: OpacityTransition::Hold, spaced: true });
        assert_eq!(spaced_transition(OpacityTransition::GoTransparent, &spec, Some(0), 1_000, enforce).transition, OpacityTransition::GoTransparent);
        assert_eq!(spaced_transition(OpacityTransition::GoTransparent, &spec, None, 1, enforce).transition, OpacityTransition::GoTransparent);
        // Protective shedding is never held, however recent the last action (the decisive rule).
        assert_eq!(spaced_transition(OpacityTransition::GoOpaque, &spec, Some(499), 500, enforce),
            Spaced { transition: OpacityTransition::GoOpaque, spaced: false });
        // `Hold` is not an action.
        assert_eq!(spaced_transition(OpacityTransition::Hold, &spec, Some(0), 1, enforce).transition, OpacityTransition::Hold);
        // Spacing 0 disables it.
        let off = ControlSpec { spacing_ms: 0, ..spec.clone() };
        assert_eq!(spaced_transition(OpacityTransition::GoTransparent, &off, Some(0), 0, enforce).transition, OpacityTransition::GoTransparent);
        // The ladder: Legacy neither holds nor counts; Observe counts and proceeds.
        assert_eq!(spaced_transition(OpacityTransition::GoTransparent, &spec, Some(0), 500, Profile::Legacy),
            Spaced { transition: OpacityTransition::GoTransparent, spaced: false });
        assert_eq!(spaced_transition(OpacityTransition::GoTransparent, &spec, Some(0), 500, Profile::Observe),
            Spaced { transition: OpacityTransition::GoTransparent, spaced: true });
    }

    #[test]
    fn opacity_gate_vetoes_below_full_then_the_library_overrides_at_full() {
        use super::{opacity_state_for, opacity_transition, OpacityTransition};
        let veto = |_: &crate::signal::OpacityState| false;

        // Below full (fill == threshold == 0.75, no trend ⇒ eff 0.75): threshold met, but the gate
        // vetoes and fill < 1.0 ⇒ Hold (the boundary stays transparent).
        let s = opacity_state_for(false, 0.75, 0.75, 0.75);
        assert_eq!(opacity_transition(&s, veto(&s), 0.20), OpacityTransition::Hold);

        // At full (fill == 1.0): the library overrides the veto ⇒ GoOpaque (unconditional shed).
        let s = opacity_state_for(false, 1.0, 0.75, 0.75);
        assert_eq!(opacity_transition(&s, veto(&s), 0.20), OpacityTransition::GoOpaque);

        // Gate open + above threshold (below full): GoOpaque, no override needed.
        let s = opacity_state_for(false, 0.80, 0.80, 0.75);
        assert_eq!(opacity_transition(&s, true, 0.20), OpacityTransition::GoOpaque);

        // Below threshold with an open gate: nothing to do.
        let s = opacity_state_for(false, 0.50, 0.50, 0.75);
        assert_eq!(opacity_transition(&s, true, 0.20), OpacityTransition::Hold);
    }

    #[test]
    fn opacity_clears_only_after_fill_falls_a_full_hysteresis_below_threshold() {
        use super::{opacity_state_for, opacity_transition, OpacityTransition};
        // Draining (no positive trend) ⇒ eff = 0.75; the clear line is 0.75 - 0.20 = 0.55.
        let just_inside = opacity_state_for(true, 0.60, 1.0, 0.75); // 0.60 > 0.55 ⇒ still opaque
        assert_eq!(opacity_transition(&just_inside, true, 0.20), OpacityTransition::Hold);
        let past = opacity_state_for(true, 0.50, 1.0, 0.75);        // 0.50 < 0.55 ⇒ clear
        assert_eq!(opacity_transition(&past, true, 0.20), OpacityTransition::GoTransparent);
    }

    /// **Probe — Semantic Correctness (analysis Run 31, the library-override boundary).** The
    /// decision/scheduling split (which fixed the recurring flake) must not have shifted the
    /// semantics: the library override of a vetoing gate triggers at `fill >= 1.0` and *not a hair
    /// below*. Falsifies an off-by-epsilon that the extraction could have introduced.
    #[test]
    fn probe_r31_opacity_override_boundary_is_exactly_at_full() {
        use super::{opacity_state_for, opacity_transition, OpacityTransition};
        // 0.999 with a vetoing gate: below full ⇒ Hold (the gate is respected, no override).
        let s = opacity_state_for(false, 0.999, 0.999, 0.75);
        assert_eq!(opacity_transition(&s, false, 0.20), OpacityTransition::Hold,
            "no override a hair below full");
        // Exactly 1.0: the library overrides the veto ⇒ GoOpaque.
        let s = opacity_state_for(false, 1.0, 1.0, 0.75);
        assert_eq!(opacity_transition(&s, false, 0.20), OpacityTransition::GoOpaque,
            "override triggers exactly at a full channel");
    }

    #[test]
    fn opacity_zero_when_channel_empty() {
        let handlers = SignalHandlers::new(Duration::from_secs(600));
        let kind: Arc<str> = Arc::from("probe");
        let _rx = handlers.register_with_capacity(Arc::clone(&kind), 8);
        assert_eq!(handlers.fill_ratio(&kind), 0.0);
    }

    #[test]
    fn opacity_one_when_channel_full() {
        let handlers = SignalHandlers::new(Duration::from_secs(600));
        let kind: Arc<str> = Arc::from("probe");
        let _rx = handlers.register_with_capacity(Arc::clone(&kind), 4);
        let sender = NodeId::new("127.0.0.1", 1).unwrap();
        let sig = Signal {
            kind: Arc::clone(&kind),
            scope: SignalScope::Cluster,
            payload: Bytes::new(),
            sender,
            nonce: 1, process: 0, named: 0, straight: true
        };
        for _ in 0..4 {
            handlers.deliver(&sig);
        }
        assert_eq!(handlers.fill_ratio(&kind), 1.0);
    }

    #[tokio::test]
    async fn individual_scope_bypasses_opacity() {
        let node_id = NodeId::new("127.0.0.1", 1).unwrap();
        let agent = GossipAgent::new(node_id.clone(), GossipConfig::default());
        let mut agent_rx = agent.mesh().signal_rx_with_capacity("invoke", 4);
        let admitted = agent.mesh().emit("invoke", SignalScope::Individual(node_id.clone()), Bytes::from_static(b"req"));
        let _ = admitted;
        let result = tokio::time::timeout(Duration::from_millis(100), agent_rx.recv()).await;
        assert!(result.is_ok() && result.unwrap().is_some(),
            "Individual signal must be delivered regardless of opacity");
    }

    #[test]
    fn opacity_exposed_on_agent() {
        let agent = make_agent();
        assert_eq!(agent.opacity("task"), 0.0, "no handler: fully transparent");
        let _rx = agent.mesh().signal_rx_with_capacity("task", 1);
        assert_eq!(agent.opacity("task"), 0.0, "empty channel: fully transparent");
        let _ = agent.mesh().emit("task", SignalScope::Cluster, Bytes::new());
        assert_eq!(agent.opacity("task"), 1.0, "full channel: fully opaque");
    }
}

#[cfg(test)]
mod restart_tests {
    use crate::{GossipAgent, GossipConfig, NodeId};
    use crate::signal::{encode_load_state, kv_ns, LoadState};
    use std::sync::Arc;

    /// F1's review (2026-11-29, finding a): a requirement declared **before** `start()` on a persisting node keeps its
    /// opacity mark. The watcher, spawned at `declare_requirement`, writes the mark at once; `start()` then clears the
    /// node's own marks, and before the fix the watcher — which wrote only on a transition — never wrote it again, so
    /// the node read transparent while the requirement was unwired. The watcher now reconciles: a mark it holds and
    /// does not find live is written again.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_requirement_declared_before_start_keeps_its_mark() {
        use crate::config::{PersistenceConfig, SyncMode};
        let port = crate::test_util::alloc_port();
        let id = NodeId::new("127.0.0.1", port).unwrap();
        let base = std::env::temp_dir().join(format!("mycelium-f1-declared-early-{port}"));
        let _ = std::fs::remove_dir_all(&base);
        let mut cfg = GossipConfig::default();
        cfg.bind_port = port;
        cfg.persistence = Some({
            let mut persistence = PersistenceConfig::new(base.clone());
            persistence.sync_mode = SyncMode::Flush;
            persistence.snapshot_wal_threshold = 1_000;
            persistence.snapshot_interval_secs = 3_600;
            persistence
        });
        let a = Arc::new(GossipAgent::new(id.clone(), cfg));
        let _req = a.capabilities().declare_requirement(crate::CapFilter::new("f1", "unwired"), std::time::Duration::from_secs(3600));
        a.start().await.unwrap();
        let key = format!("{}{}/req/f1/unwired", kv_ns::LOAD, id);
        let mut live = false;
        for _ in 0..200 {
            if a.kv().get(&key).is_some() && super::is_self_opaque(&a.task_ctx.kv_state, &id) { live = true; break; }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        assert!(live, "an unwired requirement declared before start must keep the node's mark raised after start");
        a.shutdown().await;
        let _ = std::fs::remove_dir_all(&base);
    }

    /// F1 of the ER11 enumeration (the maintainer's decision of 2026-11-28): a node clears **its own** opacity marks
    /// at start and lets its watchers derive them again, so it states only what it observes now. Before the fix a
    /// mark a snapshot caught raised — a requirement's, the governor's — was replayed after an abrupt exit and read
    /// unaged by `is_self_opaque`, though the new process had raised nothing. Control: another node's mark, which
    /// this node does not own, is left as it was.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_restarted_node_does_not_inherit_its_own_opacity_marks() {
        use crate::config::{PersistenceConfig, SyncMode};
        let port = crate::test_util::alloc_port();
        let id = NodeId::new("127.0.0.1", port).unwrap();
        let other = NodeId::new("127.0.0.1", 1).unwrap();
        let base = std::env::temp_dir().join(format!("mycelium-f1-own-marks-{port}"));
        let _ = std::fs::remove_dir_all(&base);
        let dir = base.join(id.to_string()).join("kv");
        let mut cfg = GossipConfig::default();
        cfg.bind_port = port;
        cfg.persistence = Some({
            let mut persistence = PersistenceConfig::new(base.clone());
            persistence.sync_mode = SyncMode::Flush;
            persistence.snapshot_wal_threshold = 1_000;
            persistence.snapshot_interval_secs = 3_600;
            persistence
        });
        let mark = || encode_load_state(&LoadState {
            fill_ratio: 1.0, is_opaque: true, written_at_ms: mycelium_core::sim_seam::wall_now_ms(),
        });
        let own_key = format!("{}{}/requirement-x", kv_ns::LOAD, id);
        let other_key = format!("{}{}/requirement-x", kv_ns::LOAD, other);
        let a = Arc::new(GossipAgent::new(id.clone(), cfg.clone()));
        a.start().await.unwrap();
        let _ = a.kv().set(own_key.clone(), mark());
        let _ = a.kv().set(other_key.clone(), mark());
        assert!(super::is_self_opaque(&a.task_ctx.kv_state, &id), "control: the mark reads opaque while held");
        let r = a.kv().set_with_receipt(&crate::OperationId::new("f1-fence"), "f1/fence", "on-disk").await.unwrap();
        assert_eq!(r.local_durability, crate::LocalDurability::OnDisk);
        let crash = base.join("crash");
        std::fs::create_dir_all(&crash).unwrap();
        for f in ["snapshot.bin", "wal.bin"] {
            if dir.join(f).exists() { std::fs::copy(dir.join(f), crash.join(f)).unwrap(); }
        }
        a.shutdown().await;
        for f in ["snapshot.bin", "wal.bin"] {
            let _ = std::fs::remove_file(dir.join(f));
            if crash.join(f).exists() { std::fs::copy(crash.join(f), dir.join(f)).unwrap(); }
        }
        let b = Arc::new(GossipAgent::new(id.clone(), cfg));
        b.start().await.unwrap();
        assert!(b.kv().get("f1/fence").is_some(), "the barrier replayed");
        assert_eq!(b.kv().get(&own_key), None, "the node's own replayed mark is cleared at start");
        assert!(!super::is_self_opaque(&b.task_ctx.kv_state, &id), "the restarted node does not read itself opaque");
        assert!(b.kv().get(&other_key).is_some(), "another node's mark is not this node's to clear");
        b.shutdown().await;
        let _ = std::fs::remove_dir_all(&base);
    }
}
