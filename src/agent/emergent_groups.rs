//! Emergent group formation (Phase 3g/3h) plus the Phase-7 group-requirement
//! opacity coupling.
//!
//! `define_capability_group` publishes a `CapabilityGroupDef` under
//! `cap-group/{group}`; the agent-wide `watch_capability_group_definitions`
//! background task subscribes to `cap-group/`, `cap/{self}/`, this node's own
//! `grp/{group}/{self}` entries and the membership intents, and reconciles
//! whether this node should self-join each emergent group based on whether its
//! own capabilities match the group's filter, and which groups it projects.
//!
//! When the node projects a group, the watcher spawns one consolidated
//! `run_group_membership_task` per group that internally:
//! - re-asserts `gcap/{group}/{ns}/{name}/{self}` for every `provides`
//!   capability on a `GCAP_REASSERT_INTERVAL` ticker — the group-level
//!   projection that inter-group wiring (see `super::wiring`) discovers
//!   and routes to;
//! - tracks `sys/load/{self}/group-req/{group}/{idx}` opacity for every
//!   `requires` filter, writing when unsatisfied and tombstoning when
//!   satisfied, composing with load-based opacity through the existing
//!   `is_self_opaque` scanner.
//!
//! Pre-C3 each provide + each requirement was its own spawned tokio task.
//! After C3 it is one task per group, regardless of provides/requires count.
//!
//! **Governed groups (WS-C elastic sizing; ER9).** A group under a live
//! `sys/govern/membership/{group}` intent, and every electorate group, is *governed*
//! (`membership_governor::governed_groups`, the one definition). Its **membership** is not this
//! watcher's: it neither joins the group on a cap match nor leaves it on a mismatch, so the
//! [`MembershipGovernor`](super::membership_governor)'s `[min, max]` / `drain` can hold against the
//! otherwise-unconditional cap-match auto-join (#56). Its **projection** is: the watcher runs the
//! group's membership task exactly while `grp/{group}/{self}` is live in the store and the
//! definition's filter matches one of this node's own capabilities — whoever wrote the membership
//! (the governor, `/gateway/govern/group`, `join_group`, a peer) — and drops it when either stops,
//! which tombstones the `gcap/` keys and clears the opacity keys. A membership is never stated as a
//! capability the node does not hold (D9a). When an intent evaporates the group reverts to emergent
//! membership, and a matching node that is not in `grp/` is written back into it once (`was_governed`).
//!
//! **A projection never outlives the membership**, emergent groups included: an emergent group
//! this node is seen to leave while projecting it (`leave_group`, `DELETE /gateway/govern/group`,
//! a peer's tombstone) stops being projected and is not rejoined (`left`) until the node is a
//! member again or the filter or the definition goes, or the node restarts (the set is not
//! persisted, so a restart rejoins a group left by hand, as before ER9 — and heals a node a
//! forged tombstone kept out).

use crate::capability::{CapEntry, Capability, CapFilter, CapabilityGroupDef, WiringStatus};
use crate::node_id::NodeId;
use crate::signal::{LoadState, encode_load_state};
use ahash::{AHashMap, AHashSet};
use bytes::Bytes;
use std::{sync::Arc, time::Duration};
use tokio::{sync::{oneshot, watch}, time};
use tracing::warn;

use super::TaskCtx;
use mycelium_core::kv_persist::HeldKey;
use super::capability_ops::{
    await_shutdown, now_ms, scan_prefix_kv,
    subscribe_prefix_on_kv, debounce_window,
};
use super::wiring::wiring_snapshot;

/// Interval at which group-level `gcap/` projections are re-asserted by each
/// cap-joined member. Conservative default chosen to amortise gossip cost;
/// the projection KV entry itself only expires on tombstone, so a slow
/// re-advertise still keeps late joiners in sync via anti-entropy.
const GCAP_REASSERT_INTERVAL: Duration = Duration::from_secs(60);

/// Per-group bookkeeping for the emergent-group watcher: every cap-joined
/// group has one consolidated `run_group_membership_task` (C3) that owns
/// both the `gcap/` reassertion loop and per-requirement opacity tracking.
/// Dropping the projection closes `_cancel`, which the membership task
/// observes and exits gracefully — tombstoning every `gcap/` and
/// `sys/load/{self}/group-req/{group}/{idx}` key it owns.
struct GroupProjection {
    /// Snapshot of the def's `provides` used to detect changes during
    /// reconciliation. When this differs from a new def, the projection
    /// is rebuilt (cancel old, spawn new).
    provides: Vec<Capability>,
    /// Snapshot of the def's `requires`, used the same way.
    requires: Vec<CapFilter>,
    /// The stamp of `grp/{group}/{self}` when the projection began — the join this watcher wrote, or the live
    /// membership it found (ER9-F3). An emergent group's departure is written only over that same entry: a membership
    /// already gone (left by hand, through a route, by a peer), or written again since (a join by hand), is someone
    /// else's, and a fresh tombstone over it would win LWW over that later write.
    member_ts: Option<u64>,
    /// Cancel sender for the consolidated membership task. Drop or
    /// `send(())` to make the task tombstone everything it wrote and
    /// return.
    #[allow(dead_code)]
    _cancel:  oneshot::Sender<()>,
}

/// The watcher's wake sources (ER9 item 5). All four feed the one debounce loop; none is a timer — every
/// refresh of an own advertisement already wakes the watcher, which is what notices an evaporated intent.
pub(crate) struct WatcherWakes {
    /// `cap-group/` — a definition written, changed or tombstoned.
    pub(crate) defs:    watch::Receiver<u64>,
    /// `cap/{self}/` — this node's own capabilities.
    pub(crate) own:     watch::Receiver<u64>,
    /// `grp/` keys ending in `/{self}` — this node's memberships, whoever wrote them: a governed group's
    /// projection follows them.
    pub(crate) grp:     watch::Receiver<u64>,
    /// `sys/govern/membership/` — an intent published, changed or tombstoned: a group becomes governed or not.
    pub(crate) intents: watch::Receiver<u64>,
}

/// Background task: watches `cap-group/` for emergent group definitions and keeps this node's
/// `grp/` membership in sync with whether its own capabilities match each def's filter — for
/// emergent groups — and its `gcap/` projections in sync with its membership — for governed ones.
/// See the module doc.
pub(crate) async fn watch_capability_group_definitions(
    ctx:             Arc<TaskCtx>,
    own_node_id:     NodeId,
    wakes:           WatcherWakes,
    mut shutdown_rx: watch::Receiver<bool>,
) {
    let WatcherWakes { defs: mut def_rx, own: mut own_rx, grp: mut grp_rx, intents: mut intent_rx } = wakes;
    // Tracks the groups we are projecting — `gcap/` and opacity — emergent and governed alike.
    // Dropping a `GroupProjection` closes its cancel sender, which the membership task observes
    // and exits gracefully via a tombstone.
    let mut joined: AHashMap<Arc<str>, GroupProjection> = AHashMap::new();
    // The groups governed for this node at the last pass, task-local: what tells an intent's
    // evaporation (governed → emergent) apart from an emergent group the application left by hand.
    let mut was_governed: AHashSet<Arc<str>> = AHashSet::new();
    // The emergent groups this node was seen to leave while projecting them (by hand, through a
    // route, or by a peer's tombstone), task-local: not projected and not rejoined until the node
    // is a member again, or the filter or the definition goes.
    let mut left: AHashSet<Arc<str>> = AHashSet::new();

    // Initial reconciliation in case definitions or own caps already exist.
    let mut age_out = reconcile_emergent_groups(&ctx, &own_node_id, &shutdown_rx, &mut joined, &mut was_governed, &mut left);

    'outer: loop {
        tokio::select! { biased;
            _ = await_shutdown(&mut shutdown_rx) => break 'outer,
            // An own capability that ages out is not written, so no wake reports it (ER9-F2): look again when the
            // first one does, while there is a projection it could end.
            _ = mycelium_core::sim_seam::sleep_ms("emergent/own-age-out", age_out.unwrap_or(0)), if age_out.is_some() => {}
            r = def_rx.changed()    => { if r.is_err() { break 'outer; } }
            r = own_rx.changed()    => { if r.is_err() { break 'outer; } }
            r = grp_rx.changed()    => { if r.is_err() { break 'outer; } }
            r = intent_rx.changed() => { if r.is_err() { break 'outer; } }
        }
        // Coalesce burst writes (anti-entropy sync, bulk cap-group push)
        // into a single reconcile pass. See `debounce_window`.
        let window = debounce_window("emergent/debounce");
        tokio::pin!(window);
        loop {
            tokio::select! { biased;
                _ = await_shutdown(&mut shutdown_rx) => break 'outer,
                _ = &mut window => break,
                r = def_rx.changed()    => { if r.is_err() { break 'outer; } }
                r = own_rx.changed()    => { if r.is_err() { break 'outer; } }
                r = grp_rx.changed()    => { if r.is_err() { break 'outer; } }
                r = intent_rx.changed() => { if r.is_err() { break 'outer; } }
            }
        }
        age_out = reconcile_emergent_groups(&ctx, &own_node_id, &shutdown_rx, &mut joined, &mut was_governed, &mut left);
    }

    // Best-effort: tombstone the emergent memberships we hold so peers see us leave
    // the emergent groups cleanly. A governed group's membership is not ours to write
    // (the governor's, a route's or the application's). "Governed" is read again here,
    // not taken from the last pass, which can be a debounce window or an evaporation old;
    // the wall reading goes through the seam and is taken only when there is a projection
    // to decide on, so a recording with no group holds the reads it held before. Dropping
    // `joined` also fires the membership tasks' cancel senders, which tombstone the
    // `gcap/` entries.
    let governed_now = if joined.is_empty() {
        AHashSet::new()
    } else {
        super::membership_governor::governed_groups(
            &ctx, now_ms(), super::membership_governor::GovernedFor::Node(&own_node_id),
        )
    };
    for (g, projection) in &joined {
        if !governed_now.contains(g.as_ref()) {
            leave_if_ours(&ctx, &own_node_id, g, projection);
        }
    }
    drop(joined);
}

/// The stamp of `grp/{group}/{own}` while it is live in the store, else `None` — live as the LWW truth, read as the
/// connection's boundary sync reads it (`mycelium-core/src/connection.rs`, `parse_own_grp_key`).
fn live_member_ts(ctx: &TaskCtx, own: &NodeId, group: &str) -> Option<u64> {
    let key = crate::signal::grp_member_key(group, own);
    ctx.kv_state.store.pin().get(key.as_str()).filter(|e| e.data.is_some()).map(|e| e.timestamp)
}

/// Leave an emergent group this watcher projected, only if `grp/{group}/{own}` is still the entry the projection
/// began on (ER9-F3): a membership already gone gets no fresh departure, and a later join by hand is not undone.
fn leave_if_ours(ctx: &TaskCtx, own: &NodeId, group: &Arc<str>, projection: &GroupProjection) {
    if projection.member_ts.is_some() && live_member_ts(ctx, own, group) == projection.member_ts {
        emit_membership(ctx, own, group, true);
    }
}

/// This node's own capabilities, for the group projection: those it has not stopped refreshing. A node
/// restarted over persisted `cap/` entries it no longer advertises would otherwise join the groups they match and
/// project a fresh `gcap/` that demand and wiring count (#734's review, finding 3).
fn own_capabilities(kv_state: &crate::store::KvState, own: &NodeId, now_ms: u64) -> Vec<Capability> {
    super::capability_ops::own_live_caps_at(kv_state, own, now_ms)
}

/// One reconciliation pass: snapshot own caps + every `cap-group/` def, decide which groups we
/// should project, and update `gcap/{group}/{ns}/{name}/{self}` projections accordingly — and,
/// for **emergent** groups only, the `grp/{group}/{self}` membership too. "Am I a member" is split
/// from "do I project" (ER9): an emergent group is joined and projected on a filter match; a
/// governed group is projected while this node is a live member of it and matches the filter,
/// and its membership is left to whoever governs it.
///
/// Returns how long, in ms, until the first of this node's own live capabilities ages out — while
/// it projects any group — so the watcher looks again then (ER9-F2); `None` otherwise.
fn reconcile_emergent_groups(
    ctx:          &Arc<TaskCtx>,
    own:          &NodeId,
    shutdown_rx:  &watch::Receiver<bool>,
    joined:       &mut AHashMap<Arc<str>, GroupProjection>,
    was_governed: &mut AHashSet<Arc<str>>,
    left:         &mut AHashSet<Arc<str>>,
) -> Option<u64> {
    // Own capabilities snapshot (used both for filter matching and for the
    // provides decision; we project everything the def specifies, regardless
    // of whether we hold the same direct capability ourselves — the def is
    // the group's collective assertion, not a per-member echo of its own caps).
    // Current cap-group definitions, keyed by group name.
    let mut defs: AHashMap<Arc<str>, CapabilityGroupDef> = AHashMap::new();
    for (key, bytes) in scan_prefix_kv(&ctx.kv_state, "cap-group/") {
        let Some(group_name) = key.strip_prefix("cap-group/") else { continue };
        let Some(def) = CapabilityGroupDef::decode(&bytes) else {
            warn!(key = %key, "malformed CapabilityGroupDef under cap-group/ — peer sent bytes that did not decode");
            continue;
        };
        // A definition whose group name or `provides` name is not a key segment would project
        // `gcap/{group}/{ns}/{name}/{self}` and `grp/{group}/{self}` keys no reader parses. No upgraded door
        // writes one, but a 2.33 peer or state persisted before the upgrade can (#629's review, finding 1).
        let problem = crate::capability::capability_group_name_problem(group_name)
            .or_else(|| def.provides.iter().find_map(|c| crate::capability::capability_name_problem(&c.namespace, &c.name)));
        if let Some(problem) = problem {
            warn!(key = %key, problem, "CapabilityGroupDef skipped: a name in it is not a key segment");
            continue;
        }
        defs.insert(Arc::from(group_name), def);
    }

    // One wall reading serves the pass — the own entries' staleness here and the intents' below —
    // taken where the pass always took it, so a recording holds the reads it held before own
    // entries were judged (#734's confirm round: a second read in this event-driven pass diverged a replay).
    let now = now_ms();
    let own_caps = own_capabilities(&ctx.kv_state, own, now);

    // The groups whose membership is not this watcher's — the one definition, read for this node
    // (an intent `target`ed at another node does not govern it here, as the governor reads it).
    let governed = super::membership_governor::governed_groups(
        ctx, now, super::membership_governor::GovernedFor::Node(own),
    );

    // want_projected: every group whose filter one of our own capabilities matches, **while this
    // node is a member of it** — a projection is the node's statement that it is a member, so it
    // never outlives the membership (ER9 review). Governed groups: only while `grp/{g}/{self}` is
    // live (D9a: a join made for the node by an intent, a route or a peer does not make it state a
    // capability it does not hold, and a member that stops matching stops projecting). Emergent
    // groups: this watcher writes the membership when it first projects the group (`to_join`);
    // once projected, a group seen not live — left by hand, through `DELETE /gateway/govern/group`,
    // or tombstoned by a peer — drops its projection and goes into `left`, and is not rejoined
    // until the node is a member again or the filter or the definition goes. The one exception is
    // an evaporation: a group that has just stopped being governed, and this node is not in its
    // roster (the governor drained it), is written back into it once (item 4) — unless the node
    // had left it itself.
    left.retain(|g| defs.get(g).is_some_and(|d| own_caps.iter().any(|c| d.filter.matches(c))));
    let mut want_projected: AHashSet<Arc<str>> = AHashSet::new();
    let mut to_join: Vec<Arc<str>> = Vec::new();
    // The stamp of each matching group's membership as this pass read it — the read its decisions rest on — and, for a
    // group it joins, the stamp of the join it writes (ER9-F3 review): a projection begins on one of these, never on a
    // second read that a hand leave-and-join or a peer's write could have landed before.
    let mut member_stamps: AHashMap<Arc<str>, Option<u64>> = AHashMap::new();
    for (group, def) in &defs {
        if !own_caps.iter().any(|c| def.filter.matches(c)) { continue; }
        let member_ts = live_member_ts(ctx, own, group);
        member_stamps.insert(Arc::clone(group), member_ts);
        let member = member_ts.is_some();
        if member { left.remove(group.as_ref()); }
        if governed.contains(group.as_ref()) {
            if member { want_projected.insert(Arc::clone(group)); }
            continue;
        }
        if left.contains(group.as_ref()) { continue; }
        let evaporated = was_governed.contains(group.as_ref()) && !member;
        if !member && joined.contains_key(group.as_ref()) && !evaporated {
            // Seen to leave: stop projecting, do not rejoin — unless it is a drain. `governed` was
            // read at the top of the pass and the membership here, so an intent that arrived in
            // between, and a governor that drained this node on it, would read as a hand leave and
            // later lose the evaporation rejoin. The intents are read again for this group before it
            // goes into `left`, under the pass's one wall reading (an intent that new is fresh by it;
            // no second read, so a recording holds the reads it held before). Governed now: the
            // projection is dropped and the next pass treats the group as governed. Not tested: the
            // window lies between two reads of one pass and no test can place a write inside it
            // deterministically.
            if !super::membership_governor::is_governed(
                ctx, group, now, super::membership_governor::GovernedFor::Node(own),
            ) {
                left.insert(Arc::clone(group));
            }
            continue;
        }
        if !member { to_join.push(Arc::clone(group)); }
        want_projected.insert(Arc::clone(group));
    }
    for group in &to_join {
        let written = emit_membership(ctx, own, group, false);
        member_stamps.insert(Arc::clone(group), Some(written));
        // An evaporation rejoin of a group already projected (ER9-F3 review): the projection now rests on the join this
        // pass wrote, so its departure is written over that one — the old stamp would match nothing, and the node
        // would stay in a group it no longer matches.
        if let Some(projection) = joined.get_mut(group.as_ref()) {
            projection.member_ts = Some(written);
        }
    }

    // Project newly-wanted groups; spawn one consolidated membership task per
    // group (provides + requires handled internally).
    for group in &want_projected {
        let def      = defs.get(group).expect("present, scanned above");
        let provides = def.provides.clone();
        let requires = def.requires.clone();

        if !joined.contains_key(group.as_ref()) {
            let _cancel = spawn_group_membership(
                ctx, own, group, &provides, &requires, shutdown_rx,
            );
            // The join this pass wrote, or the membership it found (`member_stamps`).
            let member_ts = member_stamps.get(group.as_ref()).copied().flatten();
            joined.insert(Arc::clone(group), GroupProjection {
                provides, requires, member_ts, _cancel,
            });
            continue;
        }
        // Already projecting — rebuild the membership task only when the def
        // actually changed.
        let (current_provides, current_requires) = {
            let current = joined.get(group).expect("just checked");
            (current.provides.clone(), current.requires.clone())
        };
        if current_provides == provides && current_requires == requires { continue; }
        // Spawn a fresh projection with the new def, then drop the old one (cancelling its task): the new
        // registrations are made first, so the old task's withdrawal writes nothing over them (ER9-F2) — dropped
        // first, the old task could tombstone a key before the new one held it. The membership is the same one.
        let old = joined.remove(group.as_ref());
        let member_ts = old.as_ref().and_then(|p| p.member_ts);
        let _cancel = spawn_group_membership(
            ctx, own, group, &provides, &requires, shutdown_rx,
        );
        joined.insert(Arc::clone(group), GroupProjection {
            provides, requires, member_ts, _cancel,
        });
        drop(old);
    }

    // Stop projecting groups we no longer want — the def disappeared, our caps stopped matching,
    // or this node is no longer a member. Dropping the `GroupProjection` tombstones the gcap
    // entries and clears the opacity keys: for a governed group, that is the tombstone on a
    // drain. Only an emergent group's membership is tombstoned here
    // (`emit_membership(leaving = true)`), and not one in `left` (already not a member); a
    // governed group's is the governor's call (drain / over-max), a route's or the
    // application's, never this watcher's.
    let to_drop: Vec<Arc<str>> = joined.keys()
        .filter(|g| !want_projected.contains(g.as_ref()))
        .cloned()
        .collect();
    for g in to_drop {
        let projection = joined.remove(&g).expect("a key of joined");
        // Not a membership already gone, or written again since (ER9-F3): `leave_if_ours`.
        if !governed.contains(g.as_ref()) && !left.contains(g.as_ref()) {
            leave_if_ours(ctx, own, &g, &projection);
        }
    }
    *was_governed = governed;
    if joined.is_empty() {
        return None;
    }
    super::capability_ops::own_caps_age_out_in_ms(&ctx.kv_state, own, now)
}

/// Spawns the single consolidated membership task for `group` and returns its
/// cancel sender. The task owns both the `gcap/` reassertion loop for every
/// `provides` capability AND opacity tracking for every `requires` filter.
/// Pre-C3 this was `provides.len() + requires.len()` separate tokio tasks
/// per group; after C3 it is one.
fn spawn_group_membership(
    ctx:         &Arc<TaskCtx>,
    own:         &NodeId,
    group:       &Arc<str>,
    provides:    &[Capability],
    requires:    &[CapFilter],
    shutdown_rx: &watch::Receiver<bool>,
) -> oneshot::Sender<()> {
    let (cancel_tx, cancel_rx) = oneshot::channel::<()>();
    // Registered here, when the projection is made — not when the task is first polled — so a rebuild's new
    // registrations are newer than the old task's, and the old task's withdrawal writes nothing over them (ER9-F2).
    let gcap_keys: Vec<HeldKey> = provides.iter().map(|c| HeldKey::register(
        &ctx.core, Arc::from(format!("gcap/{}/{}/{}/{}", group, c.namespace, c.name, own).as_str()),
    )).collect();
    let opacity_keys: Vec<HeldKey> = (0..requires.len()).map(|i| HeldKey::register(
        &ctx.core, Arc::from(format!("sys/load/{}/group-req/{}/{}", own, group, i).as_str()),
    )).collect();
    tokio::spawn(run_group_membership_task(
        Arc::clone(ctx),
        provides.to_vec(),
        requires.to_vec(),
        MembershipKeys { gcap: gcap_keys, opacity: opacity_keys },
        cancel_rx,
        shutdown_rx.clone(),
    ));
    cancel_tx
}

/// A membership task's registrations of the keys it writes ([`HeldKey`], ER10): one `gcap/` key per `provides`
/// entry and one opacity key per `requires` filter, in the definition's order.
struct MembershipKeys {
    gcap:    Vec<HeldKey>,
    opacity: Vec<HeldKey>,
}

/// Consolidated per-group membership task. Owns:
/// - the reassertion ticker that re-writes every `gcap/{group}/{ns}/{name}/{self}`
///   on `GCAP_REASSERT_INTERVAL`;
/// - the opacity tracker that writes/clears `sys/load/{self}/group-req/{group}/{idx}`
///   for every requirement filter as wiring status changes.
///
/// Wakes on cancel, shutdown, the reassert ticker, or any `cap/`/`gcap/`
/// change (debounced by [`debounce_window`]; cancel and shutdown end the
/// debounce too). On exit it withdraws its registrations, which writes only what
/// that leaves: nothing under a newer registration of the key — a rebuild's new
/// task (ER9-F2) — and a tombstone when it was the last.
async fn run_group_membership_task(
    ctx:             Arc<TaskCtx>,
    provides:        Vec<Capability>,
    requires:        Vec<CapFilter>,
    keys:            MembershipKeys,
    mut cancel_rx:   oneshot::Receiver<()>,
    mut shutdown_rx: watch::Receiver<bool>,
) {
    let MembershipKeys { gcap: gcap_keys, opacity: opacity_keys } = keys;
    // A requirement's key live in the store is this node's own (`sys/load/{self}/…`): a rebuild's old task's
    // opacity, which this one now holds and clears if its requirement is satisfied.
    let mut opaque_written: Vec<bool> = opacity_keys.iter().map(|k| {
        ctx.kv_state.store.pin().get(k.key().as_ref()).is_some_and(|e| e.data.is_some())
    }).collect();

    let write_provide = |key: &HeldKey, cap: &Capability| {
        let payload = CapEntry {
            capability:          cap.clone(),
            refresh_interval_ms: GCAP_REASSERT_INTERVAL.as_millis() as u64,
        }.encode();
        // Through the soft-state gate: closed by shutdown before its sweep (#627's review).
        key.reassert(payload);
    };
    let write_opaque = |key: &HeldKey| {
        let payload = encode_load_state(&LoadState {
            fill_ratio:    1.0,
            is_opaque:     true,
            written_at_ms: now_ms(),
        });
        // Through the soft-state gate: closed by shutdown before its sweep (#627's review).
        key.reassert(payload);
    };
    let is_satisfied = |filter: &CapFilter| -> bool {
        !matches!(wiring_snapshot(&ctx, filter, super::capability_ops::Door::Background), WiringStatus::Unwired { .. })
    };

    // Initial writes: project all provides and evaluate every requirement.
    for (key, cap) in gcap_keys.iter().zip(&provides) {
        write_provide(key, cap);
    }
    // Subscribed before the requirements are first judged (after this node's own projections, which would only wake
    // it): a provider written between the judgement and a later subscription fired nothing, and the member stayed
    // opaque until some other write (#1011's review, item 3).
    let mut cap_rx  = subscribe_prefix_on_kv(&ctx.kv_state, Arc::<str>::from("cap/"));
    let mut gcap_rx = subscribe_prefix_on_kv(&ctx.kv_state, Arc::<str>::from("gcap/"));
    // The first wake is computed from the instant read before the evaluation, never a later one (`watch_capabilities`'
    // `judged_at`). Read only when there is a requirement to judge: with none the loop is event-driven, and a clock
    // read per wake would be one more recorded choice for nothing (#734's
    // hazard, recorded in `watch_capability_group_definitions`).
    let initial_judged = (!requires.is_empty()).then(now_ms);
    for (i, filter) in requires.iter().enumerate() {
        match (opaque_written[i], is_satisfied(filter)) {
            (_, false) => { write_opaque(&opacity_keys[i]); opaque_written[i] = true; }
            (true, true) => { opacity_keys[i].clear(); opaque_written[i] = false; }
            (false, true) => {}
        }
    }
    #[cfg(test)] super::capability_ops::test_after_snapshot(&ctx.node_id);

    // Through the timer seam (item 6).
    let mut ticker = mycelium_core::sim_seam::interval_ms(
        "gcap/reassert",
        GCAP_REASSERT_INTERVAL.as_millis() as u64,
        time::MissedTickBehavior::Skip,
    );
    ticker.tick().await; // Consume the immediate first tick — we just wrote.

    // Each requirement's satisfaction is judged at read (`kv.expiry`), so the loop also wakes when the next `cap/` or
    // `gcap/` entry of a required name changes freshness — a member whose only provider goes quiet turns opaque once
    // its window passes, with nothing written (ER15's sibling). No requirement, no timer. `is_satisfied` reads through
    // `wiring_snapshot`, which applies a filter's `max_age`; a filter read from `cap-group/` never carries one (it is
    // not gossiped, D12), but the wake takes the least of any so the two agree (ER35, R10-04) — an early wake re-reads.
    let max_age = requires.iter().filter_map(|f| f.max_age).min();
    let next_change = |now: Option<u64>| {
        let now = now?; // `None`: no requirement, no timer
        let ends: Vec<String> = requires.iter().map(|f| format!("/{}/{}", f.namespace, f.name)).collect();
        let contains: Vec<String> = requires.iter().map(|f| format!("/{}/{}/", f.namespace, f.name)).collect();
        [
            super::capability_ops::next_freshness_change_ms(&ctx.kv_state, "cap/", |k| ends.iter().any(|n| k.ends_with(n.as_str())), max_age, now),
            super::capability_ops::next_freshness_change_ms(&ctx.kv_state, "gcap/", |k| contains.iter().any(|n| k.contains(n.as_str())), max_age, now),
        ].into_iter().flatten().min()
    };
    #[cfg(test)] super::capability_ops::test_judge_lag(&ctx.node_id).await; // the initial judgement's lag too
    let mut wake_at = next_change(initial_judged);
    // A requirement's mark still held is stamped again, or the peers read this member as free once it is old. Ticked
    // only while one is held.
    let mut renew = mycelium_core::sim_seam::interval_ms(
        format!("group/requires-renew/{}", opacity_keys.first().map_or("", |k| k.key())),
        super::opacity::mark_renewal_ms(&ctx.config), time::MissedTickBehavior::Skip,
    );

    'main: loop {
        let held = opaque_written.iter().any(|w| *w);
        let sleep = wake_at.map(|at| super::capability_ops::expiry_sleep_ms(at, super::capability_ops::now_ms()));
        tokio::select! { biased;
            _ = &mut cancel_rx                   => break 'main,
            _ = await_shutdown(&mut shutdown_rx) => break 'main,
            _ = ticker.tick() => {
                for (key, cap) in gcap_keys.iter().zip(&provides) {
                    write_provide(key, cap);
                }
                continue 'main;
            }
            _ = renew.tick(), if held => {
                for (key, _) in opacity_keys.iter().zip(&opaque_written).filter(|(_, w)| **w) { write_opaque(key); }
                continue 'main;
            }
            r = cap_rx.changed()  => { if r.is_err() { break 'main; } }
            r = gcap_rx.changed() => { if r.is_err() { break 'main; } }
            _ = mycelium_core::sim_seam::sleep_ms("group/requires-expiry", sleep.unwrap_or(0)), if sleep.is_some() => {}
        }
        // Coalesce: drain further cap/gcap fires for the debounce window
        // before recomputing every requirement's satisfaction once.
        let window = debounce_window("group/requires-debounce");
        tokio::pin!(window);
        loop {
            // Cancel and shutdown end the window too (ER9-F2): a cancelled task that sat out the window wrote
            // its opacity, and withdrew, after its replacement had started.
            tokio::select! { biased;
                _ = &mut cancel_rx                   => break 'main,
                _ = await_shutdown(&mut shutdown_rx) => break 'main,
                _ = &mut window => break,
                r = cap_rx.changed()  => { if r.is_err() { break 'main; } }
                r = gcap_rx.changed() => { if r.is_err() { break 'main; } }
            }
        }
        let judged_at = (!requires.is_empty()).then(now_ms); // before the evaluation it judges (`initial_judged`)
        for (i, filter) in requires.iter().enumerate() {
            let satisfied = is_satisfied(filter);
            match (opaque_written[i], satisfied) {
                (false, false) => { write_opaque(&opacity_keys[i]); opaque_written[i] = true; }
                (true,  true)  => { opacity_keys[i].clear(); opaque_written[i] = false; }
                _ => {}
            }
        }
        #[cfg(test)] super::capability_ops::test_judge_lag(&ctx.node_id).await;
        wake_at = next_change(judged_at);
    }

    // Withdraw every registration (an ordered send for what that leaves, so the final tombstones leave the agent
    // before the task is dropped): a key a newer registration holds — a rebuild's — is not written; the last
    // registration of a key tombstones it.
    for key in gcap_keys.into_iter().chain(opacity_keys) {
        key.withdraw().await;
    }
}

/// Writes (or tombstones) `grp/{group}/{node_id}` for this node, mirroring the
/// effect of `GossipAgent::{join_group, leave_group}` from a spawned task
/// without holding an agent reference.
///
/// Returns the stamp it wrote — what a projection that rests on this join records (ER9-F3 review), rather than a
/// later read of the store another writer could have changed.
pub(crate) fn emit_membership(ctx: &TaskCtx, own: &NodeId, group: &Arc<str>, leaving: bool) -> u64 {
    use crate::framing::{dispatch_gossip_try_send, ForwardHint, make_gossip_update};
    use crate::store::apply_and_notify;
    let key: Arc<str> = Arc::from(format!("grp/{}/{}", group, own).as_str());
    let payload = if leaving { Bytes::new() } else { Bytes::from_static(&[1u8]) };
    let upd = make_gossip_update(
        &ctx.node_id, ctx.default_ttl, key, payload, leaving, &ctx.hlc,
    );
    let written = upd.timestamp;
    apply_and_notify(&ctx.kv_state, &upd);
    mycelium_core::ops::count_local_write(leaving);
    dispatch_gossip_try_send(
        &ctx.gossip_txs, crate::framing::local_kv_wire_msg(ctx, upd),
        ctx.node_id.id_hash(), ForwardHint::All, &ctx.kv_state.dropped_frames,
    );
    if leaving {
        // Also update local boundary so signal admission stops immediately.
        ctx.signal_boundary.write().groups.remove(group);
    } else {
        ctx.signal_boundary.write().groups.insert(Arc::clone(group));
    }
    written
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::framing::make_gossip_update_stamped;
    use crate::store::{apply_and_notify, KvState};

    /// **A stale own advertisement is not projected into a group** (#734's review, finding 3). A node restarted
    /// over persisted `cap/` entries it no longer refreshes read them back as its own capabilities, so it joined
    /// the groups they match and projected a *fresh* `gcap/` that demand and wiring count. Its own check judges
    /// staleness only: an entry stamped ahead (its HLC ahead of the wall clock) is still its own.
    #[test]
    fn a_stale_own_advertisement_is_not_projected_into_a_group() {
        let kv = KvState::new(0);
        let own = NodeId::new("127.0.0.1", 9001).unwrap();
        let now = mycelium_core::sim_seam::wall_now_ms();
        for (name, written_ms) in [("live", now), ("ahead", now + 60_000), ("gone", now - 60_000)] {
            let entry = CapEntry { capability: Capability::new("demo", name), refresh_interval_ms: 1_000 };
            let key = format!("cap/{own}/demo/{name}");
            apply_and_notify(&kv, &make_gossip_update_stamped(&own, 5, Arc::from(key.as_str()),
                entry.encode(), false, crate::hlc::pack(written_ms, 0)));
        }
        let mut names: Vec<String> = own_capabilities(&kv, &own, now).into_iter().map(|c| c.name.to_string()).collect();
        names.sort();
        assert_eq!(names, vec!["ahead".to_string(), "live".to_string()], "a stale own ad was projected");
    }


    /// **The evaporation rejoin of a group the watcher still projects** (ER9-F3 review, the reviewer's probe): a
    /// governed group this node projects is drained (its `grp/` entry tombstoned) and stops being governed in the same
    /// pass (an intent that expired: no write). The pass writes the evaporation rejoin (`to_join`), but the projection
    /// is already in `joined` with an unchanged definition, so `member_ts` keeps the stamp of the membership the drain removed. When the node's capability
    /// later stops matching, `leave_if_ours` compares the live stamp (the rejoin's) with that old one and writes no
    /// departure: the node stays in the emergent group it no longer matches, and the watcher wrote that membership.
    #[tokio::test]
    async fn an_evaporation_rejoin_of_a_projected_group_refreshes_its_stamp() {
        use crate::capability::{Capability, CapFilter, CapabilityGroupDef};
        let port = crate::test_util::alloc_port();
        let mut cfg = crate::GossipConfig::auto();
        cfg.bind_port = port;
        let a = crate::GossipAgent::new(NodeId::new("127.0.0.1", port).unwrap(), cfg);
        a.start().await.unwrap();
        let life = std::time::Duration::from_secs(30);
        let _w = a.capabilities().advertise_capability(Capability::new("svc", "worker"), life);
        let def = CapabilityGroupDef {
            filter: CapFilter::new("svc", "worker"), topology_policy: None, provides: vec![], requires: vec![],
        };
        let _g = a.capabilities().define_capability_group("pool", def, life);
        let ctx = Arc::clone(&a.task_ctx);
        let own = a.node_id().clone();
        let t = std::time::Instant::now();
        while live_member_ts(&ctx, &own, "pool").is_none() {
            assert!(t.elapsed() < std::time::Duration::from_secs(10), "never joined");
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        let (_sd_tx, sd_rx) = watch::channel(false);
        let mut joined: AHashMap<Arc<str>, GroupProjection> = AHashMap::new();
        let mut was_governed: AHashSet<Arc<str>> = AHashSet::new();
        let mut left: AHashSet<Arc<str>> = AHashSet::new();
        reconcile_emergent_groups(&ctx, &own, &sd_rx, &mut joined, &mut was_governed, &mut left);
        assert!(joined.get("pool").and_then(|p| p.member_ts).is_some(), "projected over the live membership");
        // The drain (a governor's leave for this node) and, by this pass, the group no longer governed.
        emit_membership(&ctx, &own, &Arc::from("pool"), true);
        was_governed.insert(Arc::from("pool"));
        reconcile_emergent_groups(&ctx, &own, &sd_rx, &mut joined, &mut was_governed, &mut left);
        let live = live_member_ts(&ctx, &own, "pool");
        let held = joined.get("pool").and_then(|p| p.member_ts);
        drop(joined);
        a.shutdown().await;
        assert!(live.is_some(), "the evaporation rejoin wrote the membership");
        assert_eq!(held, live, "the projection must carry the stamp of the join this pass wrote");
    }
}
