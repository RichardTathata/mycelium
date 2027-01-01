//! Track 2a — group **MembershipGovernor**: coordinator-free elastic group sizing via intent +
//! local probabilistic self-election (see `docs/plans/elastic-sizing-intent-governed.md` §7.1).
//!
//! Bounds `[min, max]` (+ `drain`) for a group are published as a [`MembershipIntent`] over the
//! Track-1 transport. Each node, on a jittered tick + on gossip change, observes the live member
//! count `N` (`grp/{group}/*`), its eligibility (does it match the group's `CapabilityGroupDef`
//! filter), and its **own** load, then independently rolls to join/leave so the count converges
//! toward the band — **probabilistically** (Option B): join with `p ∝ (min−N)/eligible`, biased
//! toward idle nodes; leave with `p ∝ (N−max)/members`, biased toward busy nodes; drain wins.
//!
//! **Bounds are convergence targets, not guarantees** (sovereign veto wins; intent evaporates).
//! No coordinator, no barrier, no controller — each node acts on local information (Principles 1/5).
//! Reuses the emergent-group machinery (`emit_membership`, `CapabilityGroupDef` filter) and the
//! Track-1 `read_fresh_intent` / `publish_intent` transport; the engine is the self-election only.

use mycelium_core::decision::{DecisionRecord, InputSnapshot, OutcomeKind, Provenance, ViewStatus};
use crate::agent::{GossipAgent, TaskCtx};
use crate::capability::{CapFilter, CapabilityGroupDef};
use crate::node_id::NodeId;
use mycelium_core::kv_handle::KvHandle;
use serde::{Deserialize, Serialize};
use crate::control::{self, ActionClass, ActionId, ConfidenceBound, ControlSpec, Decision, Profile, SettleState};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;
use tracing::debug;

use super::capability_ops::scan_prefix_kv;

/// `sys/govern/membership/{group}` — one fleet intent per governed group.
pub const MEMBERSHIP_PREFIX: &str = "sys/govern/membership/";
/// Evaporation window for a membership intent (refresh within this or it self-heals away).
/// How long the governor keeps acting on a published `MembershipIntent`. The consensus reader
/// applies a **separate, shorter** TTL (30 s, `helpers::ELECTORATE_INTENT_TTL_MS`) to the same key
/// for the electorate floor — see the comment there for why the two differ.
pub const MEMBERSHIP_INTENT_TTL_MS: u64 = 5 * 60 * 1000;

/// Elastic-sizing intent for one group: keep the live member count within `[min, max]`, minus any
/// explicitly drained nodes. `max = None` is unbounded. Rides the Track-1 transport.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct MembershipIntent {
    pub group: String,
    pub min: usize,
    pub max: Option<usize>,
    pub drain: Vec<NodeId>,
    pub written_at_ms: u64,
    pub target: Option<NodeId>,
}

impl MembershipIntent {
    pub fn new(group: impl Into<String>, min: usize, max: Option<usize>) -> Self {
        Self { group: group.into(), min, max, drain: Vec::new(), written_at_ms: 0, target: None }
    }
    /// Names nodes that must leave (and stay out) — cooperative self-removal, not eviction.
    /// Whether the band is one: `min <= max` (or no `max`). An inverted band governs nothing — no group size is in
    /// it — so the publishers refuse it and every reader reads one as absent (ER31, R9-10): any member can write the
    /// key, so a reader does not trust it for being there.
    pub fn band_is_valid(&self) -> bool {
        self.max.is_none_or(|max| self.min <= max)
    }

    pub fn with_drain(mut self, nodes: Vec<NodeId>) -> Self {
        self.drain = nodes;
        self
    }
    /// Target this intent at a single node (per-node governance over gossip).
    pub fn for_node(mut self, node: NodeId) -> Self {
        self.target = Some(node);
        self
    }
}

impl super::intent::FleetIntent for MembershipIntent {
    fn written_at_ms(&self) -> u64 { self.written_at_ms }
    fn stamp(&mut self, now_ms: u64) { self.written_at_ms = now_ms; }
    fn target(&self) -> Option<&NodeId> { self.target.as_ref() }
}

/// Whose membership a reading of "governed" is about ([`governed_groups`], [`is_governed`]).
#[derive(Clone, Copy, Debug)]
pub(crate) enum GovernedFor<'a> {
    /// Whether the group's **population** is governed anywhere in the fleet: an intent `target`ed at one node still
    /// governs the group. The gateway's refusals read it so, as the conflict detector does. (The electorate floor,
    /// `helpers::declared_electorate_min`, also ignores `target` but reads by key under its own TTL: not this one.)
    #[cfg_attr(not(feature = "gateway"), allow(dead_code))]
    Fleet,
    /// Whether **this node's** membership of the group is the governor's: an intent `target`ed at another node does
    /// not govern it here — the governor's own reading (`intent::read_fresh_intent`), so the emergent watcher defers
    /// exactly where the governor acts.
    Node(&'a NodeId),
}

/// The groups the fresh membership intents govern, as `for_` reads them. An intent names its group **by its body**,
/// as the governor reads it (`converge`); it is fresh within [`MEMBERSHIP_INTENT_TTL_MS`] of `now_ms` (wall clock,
/// saturating — a future-dated stamp reads as fresh, as it does for the governor).
fn fresh_intent_groups(ctx: &TaskCtx, now_ms: u64, for_: GovernedFor<'_>) -> impl Iterator<Item = String> {
    scan_prefix_kv(&ctx.kv_state, MEMBERSHIP_PREFIX).into_iter().filter_map(move |(_key, bytes)| {
        let intent = mycelium_core::serde_fixint::from_slice::<MembershipIntent>(&bytes).ok()?;
        if now_ms.saturating_sub(intent.written_at_ms) > MEMBERSHIP_INTENT_TTL_MS {
            return None; // evaporated — not governed
        }
        if !intent.band_is_valid() {
            return None; // an inverted band governs nothing (ER31); the governor counts it
        }
        if let GovernedFor::Node(me) = for_
            && intent.target.as_ref().is_some_and(|t| t != me)
        {
            return None; // targeted at another node — not governed for this one
        }
        Some(intent.group)
    })
}

/// **The one definition of a governed group** (ER9, D9c): a group under a fresh membership intent (read as `for_`
/// says), or an electorate group (P2), which is governed for good — its membership moves only by a decided step, so
/// it never lapses back to emergent membership. Its population is governed: the emergent watcher neither joins nor
/// leaves it on a capability match (it only projects for a live member that matches the filter), and the gateway
/// moves a node in or out of it only through `/gateway/govern/group`. One wall reading, `now_ms`, from the caller.
pub(crate) fn governed_groups(ctx: &Arc<TaskCtx>, now_ms: u64, for_: GovernedFor<'_>) -> ahash::AHashSet<Arc<str>> {
    let mut set: ahash::AHashSet<Arc<str>> = fresh_intent_groups(ctx, now_ms, for_).map(|g| Arc::from(g.as_str())).collect();
    for d in super::electorate::all_views(ctx) {
        set.insert(Arc::from(d.group.as_str()));
    }
    set
}

/// Whether `group` is governed — [`governed_groups`]'s definition, for one group.
pub(crate) fn is_governed(ctx: &Arc<TaskCtx>, group: &str, now_ms: u64, for_: GovernedFor<'_>) -> bool {
    super::electorate::view(ctx, group).is_some() || fresh_intent_groups(ctx, now_ms, for_).any(|g| g == group)
}

/// What a node decides this tick for one group.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum MembershipAction {
    Join,
    Leave,
    Hold,
}

/// Join probability for an eligible non-member: the deficit spread over the eligible non-member
/// population, biased by the node's **own** load (idle ⇒ up to ×1.5, busy ⇒ down to ×0.5 — but a
/// needed busy node keeps a non-zero floor so convergence still completes). `0.0` if not under min.
pub fn join_probability(n: usize, min: usize, eligible_non_members: usize, my_load: f64) -> f64 {
    if n >= min || eligible_non_members == 0 {
        return 0.0;
    }
    let base = (min - n) as f64 / eligible_non_members as f64;
    let bias = 1.0 + (0.5 - my_load.clamp(0.0, 1.0)); // load 0 → 1.5, load 1 → 0.5
    (base * bias).clamp(0.0, 1.0)
}

/// Leave probability for a member over max: the excess spread over members, biased toward busy
/// nodes (they shed first). `0.0` if not over max.
pub fn leave_probability(n: usize, max: usize, members: usize, my_load: f64) -> f64 {
    if n <= max || members == 0 {
        return 0.0;
    }
    let base = (n - max) as f64 / members as f64;
    let bias = 1.0 + (my_load.clamp(0.0, 1.0) - 0.5); // load 1 → 1.5, load 0 → 0.5
    (base * bias).clamp(0.0, 1.0)
}

/// Pure self-election decision: drain wins; else roll against the join/leave probabilities.
/// `roll` ∈ [0, 1). Kept pure (no I/O) so it is exhaustively unit-testable.
pub fn decide(am_member: bool, is_drain: bool, join_p: f64, leave_p: f64, roll: f64) -> MembershipAction {
    if am_member && is_drain {
        return MembershipAction::Leave;
    }
    if !am_member && roll < join_p {
        return MembershipAction::Join;
    }
    if am_member && roll < leave_p {
        return MembershipAction::Leave;
    }
    MembershipAction::Hold
}

/// The eligible set for a group, and whether this node is in it. A peer counts when its `cap/` advertisement matching
/// `filter` is fresh (`CapEntry::is_fresh`): a crashed node's ad is never tombstoned, and counting it inflated
/// `eligible_non_members` and lowered every live node's `join_p` (the review of #730). This node judges its own
/// entries as it serves them — staleness only (`capability_ops::own_live_caps`) — so a node whose HLC runs ahead
/// does not judge itself ineligible while it serves the skill (#734's confirm round). One `now_ms` per pass.
/// A peer refused by the capability-authorization policy is not eligible either, nor is this node itself without the
/// role (ER35 PR B): one rule at every door.
pub(super) fn eligible_set(ctx: &super::TaskCtx, filter: &CapFilter, me: &NodeId, now_ms: u64) -> (HashSet<NodeId>, bool) {
    let kv_state = &ctx.kv_state;
    let read = super::capability_ops::AuthzRead::new(ctx, super::capability_ops::Door::Background);
    let mut eligible: HashSet<NodeId> = super::capability_ops::resolve_filter_at(kv_state, filter, now_ms)
        .into_iter().filter(|(node, cap)| read.admits(node, cap)).collect::<Vec<_>>()
        .into_iter().map(|(node, _)| node).filter(|node| node != me).collect();
    let am = super::capability_ops::own_live_caps_at(kv_state, me, now_ms).iter().any(|c| filter.matches(c) && read.admits(me, c));
    if am {
        eligible.insert(me.clone());
    }
    (eligible, am)
}

/// The members of `members` this node can count: itself, and every node in its peer table. A node it has evicted
/// is dark and holds no floor (adopter-surface X6; `membership.governed` revision 2). With **no** peer at all the
/// table says nothing about anyone — a node restarting over persisted `grp/` entries, or isolated — so the roster
/// is read as written rather than as a fleet of one (#675's review, finding 8: the old reading, not an over-fill).
fn live_members(ctx: &TaskCtx, members: HashSet<NodeId>) -> HashSet<NodeId> {
    let peers = ctx.peers.pin();
    if peers.is_empty() {
        return members;
    }
    members.into_iter().filter(|m| *m == ctx.node_id || peers.contains_key(m)).collect()
}

/// Current live members of `group` (`grp/{group}/{node}`, tombstones excluded). **Live is the store's LWW
/// truth** — an entry with a value, whatever the value — as the signal boundary, the projection watcher
/// (`emergent_groups::live_member_ts`), `ops::group_members_ctx` and consensus read it (ER9-F2): the scan already
/// drops tombstones, and an empty value is a live entry. Before, an empty value read as "left" here only, so the
/// governor counted a member the boundary admitted and the watcher projected as absent.
pub(super) fn group_members(kv_state: &crate::store::KvState, group: &str) -> HashSet<NodeId> {
    let prefix = crate::signal::grp_prefix(group);
    let mut set = HashSet::new();
    for (key, _) in scan_prefix_kv(kv_state, &prefix) {
        if let Some(node_str) = key.strip_prefix(&prefix)
            && let Ok(node) = node_str.parse::<NodeId>()
        {
            set.insert(node);
        }
    }
    set
}

/// One convergence pass over every governed group on this node.
/// One governed group's control state — the actuator's spacing and settling (item 4 PR 4a).
struct GroupState {
    /// When this node last acted on the group, on the monotonic seam. The cooldown, as spacing.
    last_action_ms: Option<u64>,
    /// Whether the last action has been observed to take effect.
    settle: SettleState,
    /// What the pending action was: `Some(true)` a join, `Some(false)` a leave. Observed when the
    /// group's membership reflects it.
    pending_join: Option<bool>,
    /// The governor's own sequence for this actuator — the stable action id.
    seq: u64,
}

/// **Which class of action a membership decision is** — pure, so the mapping is a tested fact
/// rather than a comment (adaptive-stability §2, and the PR 4a amendment that added `DeficitFill`).
///
/// - a join into an *empty* group is a rescue from zero;
/// - a join into a group below its declared `min` is a deficit fill — by cost a rescue, not
///   speculation: a wrong fill is one extra member, a wrong hold is a group stuck below its bound;
/// - a leave because the group reads *over* `max` is routine scale-down, the one class here that
///   uncertainty holds, because the observation may be a partition and leaving on a partition makes
///   it worse;
/// - a **drain** is an operator's instruction carried by a fresh intent, not an inference from the
///   fleet view, so the confidence predicate has nothing to say about it: `None`;
/// - a hold is not an action.
pub fn classify(action: &MembershipAction, n: usize, is_drain: bool) -> Option<ActionClass> {
    match action {
        MembershipAction::Join if n == 0 => Some(ActionClass::RescueFromZero),
        MembershipAction::Join => Some(ActionClass::DeficitFill),
        MembershipAction::Leave if is_drain => None,
        MembershipAction::Leave => Some(ActionClass::RoutineScaleDown),
        MembershipAction::Hold => None,
    }
}

/// The view a *held* decision rested on, as the record states it — from the `ViewConfidence` the pass
/// already computed: no peer heard inside the window is a partial view, otherwise a stale one.
fn held_view_status(view: &super::emergent::ViewConfidence) -> ViewStatus {
    if view.staleness_known() { ViewStatus::Stale } else { ViewStatus::Partial }
}

fn converge(ctx: &Arc<TaskCtx>, kv: &KvHandle, spec: &ControlSpec, groups: &mut HashMap<String, GroupState>) {
    let me = &ctx.node_id;
    let my_load = mycelium_core::framing::gossip_shard_fill(&ctx.gossip_txs) as f64;
    // One reading per pass: the monotonic seam, in milliseconds — spacing and settling are
    // intervals, never wall time.
    let now_ms = mycelium_core::sim_seam::mono_now_ns() / 1_000_000;
    // The node's profile, read once per pass. `Legacy` — the default — consults nothing.
    let profile = Profile::from_u8(ctx.control_profile.load(Ordering::Relaxed));
    let mut wall_now_ms: Option<u64> = None;
    for (key, _) in scan_prefix_kv(&ctx.kv_state, MEMBERSHIP_PREFIX) {
        let Some(intent) =
            super::intent::read_fresh_intent::<MembershipIntent>(kv, &key, me, MEMBERSHIP_INTENT_TTL_MS)
        else { continue };
        if !intent.band_is_valid() {
            // Read as absent, and counted each pass that finds it (ER31, R9-10): detection, not prevention — the
            // key is any member's to write, and the publishers refuse one.
            ctx.membership_intents_inverted.fetch_add(1, Ordering::Relaxed);
            debug!(group = %intent.group, min = intent.min, max = ?intent.max, "membership: an inverted band governs nothing");
            continue;
        }
        let group = intent.group.as_str();
        // An electorate group (P2) moves only through governance: the governor does not roll on it — not
        // toward the band, not even to honour a drain — so a slot never sees its electorate resized.
        if super::electorate::view(ctx, group).is_some() {
            debug!(group, "membership: an electorate group moves only through governance; not rolling on it");
            continue;
        }
        let state = groups.entry(group.to_string()).or_insert_with(|| GroupState {
            last_action_ms: None,
            settle: SettleState::Idle,
            pending_join: None,
            seq: 0,
        });
        // The group's filter (for eligibility) comes from its CapabilityGroupDef.
        let Some(def) = kv.get(&format!("cap-group/{group}")).and_then(|b| CapabilityGroupDef::decode(&b))
        else { continue };

        // The wall clock through the seam, read once per pass and only when a group is decided on.
        let wall_now = *wall_now_ms.get_or_insert_with(super::capability_ops::now_ms);
        let (eligible, am_eligible) = eligible_set(ctx, &def.filter, me, wall_now);
        // A member whose node this node has evicted is dark: its `grp/` entry still says member (nothing
        // re-asserts or withdraws it — a crash sends no departure), its node says nothing. Counted, it held the
        // floor with a node that was gone, and no survivor ever rolled to fill it (adopter-surface X6, found by
        // `mycelium test --faults partition` against the co-op fixture). The count is this node's: a member it
        // has not heard from is not one it can count on, which is the convergence target the ADR promises, never a
        // guarantee — a peer evicted here and alive elsewhere is re-counted when it is heard again.
        let members = live_members(ctx, group_members(&ctx.kv_state, group));
        let n = members.len();
        let am_member = members.contains(me);

        // Settling: the last action is observed once the membership reflects it.
        if state.pending_join == Some(am_member) {
            state.settle = SettleState::Idle;
            state.pending_join = None;
        }
        // Spacing — the cooldown, unchanged in meaning — then settling: no proposal on an actuator
        // whose last action is unobserved and inside the settle timeout. Past it, settled as unknown.
        // `membership.governed`'s records (plan I7), from the values this pass already has; built
        // only when a sink is attached, never under a lock, never a draw or a clock of their own.
        let trace = |outcome: OutcomeKind, reason: &str, view: ViewStatus, extra: Option<InputSnapshot>| {
            if let Some(sink) = ctx.decision_sink() {
                let mut r = DecisionRecord::new("membership.governed", crate::rules::catalogued_revision("membership.governed"), "governor tick", outcome, reason)
                    .node(me.to_string(), 0)
                    .target(group.to_string())
                    .view(view)
                    .no_parent()
                    .no_effect()
                    .input(InputSnapshot::new("group members this node has not evicted, and the intent's band (`grp/`, `sys/govern/membership/` as gossiped; the peer table)",
                        format!("n={n} min={} max={:?} member={am_member}", intent.min, intent.max), Provenance::Gossiped));
                if let Some(e) = extra { r = r.input(e); }
                let _ = sink.record(r);
            }
        };
        if !control::spacing_allows(spec, state.last_action_ms, now_ms) {
            trace(OutcomeKind::Deferral, "spacing", ViewStatus::Unknown, None);
            continue; // recently acted — damp flap
        }
        if control::may_propose(&state.settle, spec, now_ms).is_err() {
            trace(OutcomeKind::Deferral, "settling", ViewStatus::Unknown, None);
            continue;
        }
        if matches!(state.settle, SettleState::Pending { .. }) {
            debug!(group, "membership: last action unobserved past the settle timeout — settled as unknown");
            state.settle = SettleState::Idle;
            state.pending_join = None;
        }

        let is_drain = intent.drain.iter().any(|d| d == me);
        let eligible_non_members = eligible.difference(&members).count();

        let join_p = if am_eligible {
            join_probability(n, intent.min, eligible_non_members, my_load)
        } else {
            0.0
        };
        let leave_p = intent.max.map_or(0.0, |mx| leave_probability(n, mx, members.len(), my_load));

        // The roll comes from the `govern` stream (inventory §2.2), so a replay rolls the same.
        let roll = f64::from(mycelium_core::sim_seam::rng_f32("govern"));
        let action = decide(am_member, is_drain, join_p, leave_p, roll);
        let roll_input = || InputSnapshot::new("the `govern` draw against join/leave probability",
            format!("roll={roll:.3} join_p={join_p:.3} leave_p={leave_p:.3} eligible={am_eligible} drain={is_drain}"), Provenance::Local);
        if matches!(action, MembershipAction::Hold) {
            trace(OutcomeKind::NoAction, "hold", ViewStatus::Unknown, Some(roll_input()));
            continue;
        }

        // The confidence predicate, per input: this decision rests on the fleet view, so the fleet
        // view's confidence is what may hold it. Under `Legacy` nothing is consulted.
        if let Some(class) = classify(&action, n, is_drain) {
            let view = super::emergent::compute_view_confidence(ctx);
            let decision = control::decide(class, &view, &spec.bound, profile);
            // The control envelope, by class. `would-hold` is counted as itself: under `observe`
            // it is the number an operator watches before stepping the ladder up, and folding it
            // into `proceed` would hide exactly what the rung exists to show. Both labels are
            // closed sets (3 × 5); the actuator is deliberately not a label, since group names
            // are operator-chosen and unbounded.
            #[cfg(feature = "metrics")]
            metrics::counter!(
                "mycelium_control_decisions_total",
                "decision" => decision.label(),
                "class" => class.label(),
            )
            .increment(1);
            match decision {
                Decision::Proceed => {}
                Decision::WouldHold(why) => {
                    ctx.control_would_hold.fetch_add(1, Ordering::Relaxed);
                    debug!(group, ?class, ?why, "membership: observe profile — an enforcing profile would have held this");
                }
                Decision::Held(why) => {
                    debug!(group, ?class, ?why, "membership: held on uncertainty");
                    trace(OutcomeKind::Deferral, "view_not_confident", held_view_status(&view), Some(roll_input()));
                    continue;
                }
            }
        }

        let leaving = matches!(action, MembershipAction::Leave);
        trace(OutcomeKind::Action, if leaving { "leave" } else { "join" }, ViewStatus::Unknown, Some(roll_input()));
        state.seq += 1;
        let id = ActionId { governor: spec.governor.clone(), actuator: group.to_string(), seq: state.seq };
        if leaving {
            debug!(group, n, ?intent.max, %id, "membership: self-electing to LEAVE");
        } else {
            debug!(group, n, min = intent.min, %id, "membership: self-electing to JOIN");
        }
        super::emergent_groups::emit_membership(ctx, me, &Arc::from(group), leaving);
        state.last_action_ms = Some(now_ms);
        state.settle = SettleState::Pending { id, since_ms: now_ms };
        state.pending_join = Some(!leaving);
    }
}

impl GossipAgent {
    /// Publish (or refresh) an elastic-sizing intent for a group (WS-C / elastic Track 2a). Gossips
    /// to `sys/govern/membership/{group}`; nodes running [`start_membership_governor`] converge the
    /// member count toward `[min, max]`. Re-publish within [`MEMBERSHIP_INTENT_TTL_MS`] to keep it
    /// in force (it evaporates otherwise — self-heal to emergent membership). Intent, not command.
    ///
    /// [`start_membership_governor`]: Self::start_membership_governor
    ///
    /// An inverted band (`min > max`) governs nothing: it is refused, nothing is published, and `false` is returned
    /// (ER31, R9-10).
    pub fn publish_membership_intent(&self, intent: MembershipIntent) -> bool {
        if !intent.band_is_valid() {
            tracing::warn!(group = %intent.group, min = intent.min, max = ?intent.max,
                "publish_membership_intent: min is above max; nothing is published");
            return false;
        }
        let key = format!("{MEMBERSHIP_PREFIX}{}", intent.group);
        super::intent::publish_intent(&self.kv(), &key, intent)
    }

    /// Opt this node in to elastic membership self-election (WS-C / elastic Track 2a). Spawns a task
    /// that, each `health_check_interval` (jittered) and on `sys/govern/membership/` changes, runs
    /// the probabilistic self-election for every governed group. Exits on shutdown.
    pub fn start_membership_governor(&self) {
        let ctx = Arc::clone(&self.task_ctx);
        let kv = KvHandle::from_core(Arc::clone(&self.task_ctx.core));
        let mut shutdown = self.task_ctx.shutdown_tx.subscribe();
        let interval_secs = self.config.health_check_interval_secs.max(1);
        // WP5: an explicit, bounded parameter (`membership_cooldown_secs`), falling back to the
        // historical 3 × health-check interval. Read once here: live timing intents do not alter it.
        let cooldown = self.config.membership_cooldown();
        debug_assert!(cooldown >= Duration::from_secs(1));
        // The governor's contract (item 4 PR 4a): one actuator — a group's membership — with the
        // cooldown as its spacing and two health-check intervals as its settle timeout. The profile
        // field is the value the spec was built under; the live profile is the node's, read per pass.
        let spec = ControlSpec {
            governor: "membership".into(),
            actuator: "group-membership".into(),
            spacing_ms: cooldown.as_millis() as u64,
            settle_timeout_ms: interval_secs.saturating_mul(2).saturating_mul(1000),
            bound: ConfidenceBound::from_config(&self.config),
            profile: Profile::Legacy,
        };
        self.task_ctx.spawn_task(async move {
            let mut rx = kv.subscribe_prefix(MEMBERSHIP_PREFIX);
            // Through the timer seam (item 6): the governor's pass cadence is a recorded decision,
            // like its jitter below.
            let mut tick = mycelium_core::sim_seam::interval_ms(
                "membership/tick",
                interval_secs.saturating_mul(1000),
                tokio::time::MissedTickBehavior::Skip,
            );
            let mut groups: HashMap<String, GroupState> = HashMap::new();
            loop {
                // Jitter each pass so nodes don't all roll against the same instantaneous view —
                // from a stream of its own, not the health monitor's `jitter`: two tasks that draw from one stream take each
                // other's draws, and a stream advances (#891). Through the timer seam, so a replay waits the same.
                let jitter_ms = mycelium_core::sim_seam::rng_u64_below("membership/jitter", 250);
                mycelium_core::sim_seam::sleep_ms("membership/jitter", jitter_ms).await;
                converge(&ctx, &kv, &spec, &mut groups);
                tokio::select! {
                    biased;
                    _ = shutdown.wait_for(|v| *v) => break,
                    r = rx.changed() => { if r.is_err() { break; } }
                    _ = tick.tick() => {}
                }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// R9-10: an inverted band (`min > max`) governs nothing. The publisher refuses it; and since any member can write
    /// the key, every reader reads one as absent — the governor, the governed-group check, the conflict detector, the
    /// fleet snapshot and the electorate floor. Seen failing first: the intent was published, and read as governing.
    #[tokio::test]
    async fn an_inverted_membership_band_is_refused_and_read_as_absent() {
        let port = crate::test_util::alloc_port();
        let mut cfg = crate::GossipConfig::default();
        cfg.bind_port = port;
        let agent = crate::GossipAgent::new(NodeId::new("127.0.0.1", port).unwrap(), cfg);
        assert!(!agent.publish_membership_intent(MembershipIntent::new("inverted", 3, Some(1))), "refused");
        assert!(agent.kv().get(&format!("{MEMBERSHIP_PREFIX}inverted")).is_none(), "nothing published");
        // A member writes one anyway.
        let mut bad = MembershipIntent::new("forged", 3, Some(1));
        bad.written_at_ms = mycelium_core::sim_seam::wall_now_ms();
        assert!(agent.kv().set(format!("{MEMBERSHIP_PREFIX}forged"), mycelium_core::serde_fixint::to_vec(&bad).unwrap()));
        let ctx = &agent.task_ctx;
        let now = mycelium_core::sim_seam::wall_now_ms();
        assert!(!is_governed(ctx, "forged", now, GovernedFor::Fleet), "not governed");
        assert!(super::super::emergent::governed_group_statuses(&ctx.kv_state, now).is_empty(), "not in the snapshot");
        assert!(super::super::emergent::detect_governed_group_conflicts(&ctx.kv_state, now).is_empty(), "no conflict");
        #[cfg(any(feature = "consensus", feature = "gateway"))]
        assert_eq!(super::super::helpers::declared_electorate_min(ctx, "forged"), 0, "no electorate floor");
        // A band of one, and an unbounded one, are bands.
        assert!(agent.publish_membership_intent(MembershipIntent::new("one", 1, Some(1))));
        assert!(agent.publish_membership_intent(MembershipIntent::new("open", 3, None)));
    }

    /// **Live membership is the store's LWW truth** (ER9-F2): a `grp/` entry with an empty value is live — the signal
    /// boundary admits it and the projection watcher projects for it — so the governor and the fleet snapshot count
    /// it too. Seen failing first: both read the empty value as "left".
    #[test]
    fn an_empty_valued_membership_counts_as_a_member() {
        use crate::framing::make_gossip_update_stamped;
        use crate::store::{apply_and_notify, KvState};
        let kv = KvState::new(0);
        let (a, b) = (NodeId::new("127.0.0.1", 9001).unwrap(), NodeId::new("127.0.0.1", 9002).unwrap());
        let write = |node: &NodeId, value: &'static [u8], tomb: bool, ts: u64| apply_and_notify(&kv, &make_gossip_update_stamped(
            node, 5, std::sync::Arc::from(crate::signal::grp_member_key("pool", node).as_str()), bytes::Bytes::from_static(value), tomb, ts));
        write(&a, b"", false, crate::hlc::pack(1_000, 0));
        write(&b, b"\x01", false, crate::hlc::pack(1_000, 0));
        write(&b, b"", true, crate::hlc::pack(2_000, 0));
        assert_eq!(group_members(&kv, "pool"), HashSet::from([a.clone()]), "the empty value is live; the tombstone is not");
        let snapshot = super::super::emergent::membership_snapshot(&kv);
        assert_eq!(snapshot.get("pool").map(|m| m.len()), Some(1), "the fleet snapshot reads it as the governor does");
    }

    /// **A dead node is not eligible.** Its `cap/` entry is never tombstoned; it evaporates at the
    /// reader (`CapEntry::is_fresh`, rule `kv.expiry`). `resolve_eligible` never asked, so a crashed
    /// node stayed eligible indefinitely, inflating `eligible_non_members` and lowering every live
    /// node's `join_p` (the review of #730).
    #[test]
    fn a_node_whose_advertisement_has_gone_stale_is_not_eligible() {
        use crate::capability::{CapEntry, Capability};
        use crate::framing::make_gossip_update_stamped;
        use crate::store::apply_and_notify;
        let ctx = crate::agent::bare_task_ctx_for_tests();
        let kv = &*ctx.kv_state;
        let writer = NodeId::new("127.0.0.1", 9999).unwrap();
        let now = mycelium_core::sim_seam::wall_now_ms();
        for (port, written_ms) in [(9001u16, now), (9002, now - 60_000)] {
            let entry = CapEntry { capability: Capability::new("compute", "gpu"), refresh_interval_ms: 1_000 };
            let key = format!("cap/127.0.0.1:{port}/compute/gpu");
            apply_and_notify(kv, &make_gossip_update_stamped(&writer, 5, std::sync::Arc::from(key.as_str()),
                entry.encode(), false, crate::hlc::pack(written_ms, 0)));
        }
        let (eligible, _) = eligible_set(&ctx, &CapFilter::new("compute", "gpu"), &writer, now);
        assert_eq!(eligible, HashSet::from([NodeId::new("127.0.0.1", 9001).unwrap()]), "a stale node counted eligible");
    }

    /// **This node judges its own eligibility as it serves its own skill** (#734's confirm round, C): staleness
    /// only. With its HLC ahead of its wall clock, its own advertisement reads as future-stamped to the symmetric
    /// `is_fresh`, so it served the skill and judged itself ineligible. A peer's ad stamped that far ahead is still
    /// quarantined; one this node stopped refreshing is still not eligible.
    #[test]
    fn a_node_whose_own_stamp_runs_ahead_is_still_eligible() {
        use crate::capability::{CapEntry, Capability};
        use crate::framing::make_gossip_update_stamped;
        use crate::store::apply_and_notify;
        let ctx = crate::agent::bare_task_ctx_for_tests();
        let kv = &*ctx.kv_state;
        let me = NodeId::new("127.0.0.1", 9001).unwrap();
        let now = mycelium_core::sim_seam::wall_now_ms();
        for (port, written_ms) in [(9001u16, now + 60_000), (9002, now + 60_000), (9003, now)] {
            let entry = CapEntry { capability: Capability::new("compute", "gpu"), refresh_interval_ms: 1_000 };
            let key = format!("cap/127.0.0.1:{port}/compute/gpu");
            apply_and_notify(kv, &make_gossip_update_stamped(&me, 5, std::sync::Arc::from(key.as_str()),
                entry.encode(), false, crate::hlc::pack(written_ms, 0)));
        }
        let (eligible, am_eligible) = eligible_set(&ctx, &CapFilter::new("compute", "gpu"), &me, now);
        assert!(am_eligible, "this node judged itself ineligible with its own stamp ahead");
        assert_eq!(eligible, HashSet::from([me.clone(), NodeId::new("127.0.0.1", 9003).unwrap()]), "a peer stamped ahead was counted");

        let gone_ctx = crate::agent::bare_task_ctx_for_tests();
        let gone = &*gone_ctx.kv_state;
        let entry = CapEntry { capability: Capability::new("compute", "gpu"), refresh_interval_ms: 1_000 };
        apply_and_notify(gone, &make_gossip_update_stamped(&me, 5, std::sync::Arc::from(format!("cap/{me}/compute/gpu").as_str()),
            entry.encode(), false, crate::hlc::pack(now - 60_000, 0)));
        let (eligible, am_eligible) = eligible_set(&gone_ctx, &CapFilter::new("compute", "gpu"), &me, now);
        assert!(!am_eligible && eligible.is_empty(), "an own ad this node stopped refreshing counted eligible");
    }

    /// **The class mapping is a tested fact** (item 4 PR 4a). A join into an empty group is a
    /// rescue; a join below `min` is a deficit fill; a leave over `max` is routine scale-down — the
    /// one class here that uncertainty holds; a drain is an instruction, not an inference.
    #[test]
    fn a_membership_decision_classifies_by_cost_not_by_verb() {
        assert_eq!(classify(&MembershipAction::Join, 0, false), Some(ActionClass::RescueFromZero));
        assert_eq!(classify(&MembershipAction::Join, 2, false), Some(ActionClass::DeficitFill));
        assert_eq!(classify(&MembershipAction::Leave, 9, false), Some(ActionClass::RoutineScaleDown));
        assert_eq!(classify(&MembershipAction::Leave, 9, true), None, "a drain is an operator's instruction");
        assert_eq!(classify(&MembershipAction::Hold, 3, false), None);
    }

    /// The classes a join maps to are the ones uncertainty never holds; the class a leave maps to
    /// is the one it does. That asymmetry is the ADR's, and this pins that the governor lands on the
    /// right side of it for each verb.
    #[test]
    fn joins_are_never_held_and_an_over_max_leave_is() {
        for n in [0usize, 1, 5] {
            let class = classify(&MembershipAction::Join, n, false).expect("a join is an action");
            assert!(!control::holds_on_uncertainty(class), "a join at n={n} must never wait on the fleet");
        }
        let leave = classify(&MembershipAction::Leave, 9, false).expect("a leave is an action");
        assert!(control::holds_on_uncertainty(leave), "a leave on a possibly-partitioned view is held");
    }

    /// WP5 pin: the cooldown is an explicit config parameter. Unset ⇒ the historical
    /// `DEFAULT_MEMBERSHIP_COOLDOWN_TICKS × health_check_interval_secs`; set ⇒ exactly that, never below 1 s.
    #[test]
    fn cooldown_is_an_explicit_bounded_parameter() {
        let mut cfg = crate::GossipConfig::default();
        cfg.health_check_interval_secs = 10;
        assert_eq!(cfg.membership_cooldown(),
            Duration::from_secs(10 * crate::config::DEFAULT_MEMBERSHIP_COOLDOWN_TICKS),
            "unset: the documented default is 3 × the health-check interval");
        cfg.membership_cooldown_secs = Some(7);
        assert_eq!(cfg.membership_cooldown(), Duration::from_secs(7), "set: exactly the parameter");
        cfg.membership_cooldown_secs = Some(0);
        assert_eq!(cfg.membership_cooldown(), Duration::from_secs(1), "bounded below at 1 s");
        cfg.health_check_interval_secs = 1;
        cfg.membership_cooldown_secs = Some(3600);
        assert_eq!(cfg.membership_cooldown(), Duration::from_secs(3600), "independent of the ping cadence");
    }

    #[test]
    fn join_probability_zero_when_at_or_above_min() {
        assert_eq!(join_probability(2, 2, 5, 0.5), 0.0);
        assert_eq!(join_probability(3, 2, 5, 0.5), 0.0);
        assert_eq!(join_probability(0, 2, 0, 0.5), 0.0); // no eligible non-members
    }

    #[test]
    fn join_probability_scales_with_deficit_and_idle_bias() {
        // deficit 2 over 4 eligible non-members, neutral load (0.5) → base 0.5, bias 1.0.
        assert!((join_probability(0, 2, 4, 0.5) - 0.5).abs() < 1e-9);
        // idle (load 0) biases UP (×1.5); busy (load 1) biases DOWN (×0.5) — idle joins more.
        assert!(join_probability(0, 2, 4, 0.0) > join_probability(0, 2, 4, 1.0));
        // a fully-busy but needed node still keeps a non-zero floor (convergence completes).
        assert!(join_probability(0, 1, 4, 1.0) > 0.0);
    }

    #[test]
    fn leave_probability_zero_within_band_and_busy_bias() {
        assert_eq!(leave_probability(3, 3, 3, 0.5), 0.0);
        assert_eq!(leave_probability(2, 3, 3, 0.5), 0.0);
        // over max → busy nodes (load 1) more likely to shed than idle (load 0).
        assert!(leave_probability(5, 3, 5, 1.0) > leave_probability(5, 3, 5, 0.0));
    }

    #[test]
    fn decide_drain_leaves_even_within_band() {
        assert_eq!(decide(true, true, 0.0, 0.0, 0.99), MembershipAction::Leave);
        // drain only applies to members.
        assert_eq!(decide(false, true, 0.0, 0.0, 0.99), MembershipAction::Hold);
    }

    #[test]
    fn decide_rolls_join_and_leave() {
        // non-member, roll under join_p → Join; over → Hold.
        assert_eq!(decide(false, false, 0.7, 0.0, 0.5), MembershipAction::Join);
        assert_eq!(decide(false, false, 0.7, 0.0, 0.8), MembershipAction::Hold);
        // member, roll under leave_p → Leave; over → Hold.
        assert_eq!(decide(true, false, 0.0, 0.6, 0.5), MembershipAction::Leave);
        assert_eq!(decide(true, false, 0.0, 0.6, 0.7), MembershipAction::Hold);
        // a member is never told to "join"; a non-member never to "leave" (absent drain).
        assert_eq!(decide(true, false, 0.9, 0.0, 0.1), MembershipAction::Hold);
    }

    /// **The governor's jitter is its own stream**, beside the health monitor's, so that neither moves the other's draws in a recording
    /// (#891).
    #[cfg(feature = "sim")]
    #[tokio::test]
    async fn the_governors_jitter_is_a_stream_of_its_own_in_a_replay() {
        use mycelium_core::sim_seam::{install, sleep_ms, take, SimContext};
        install(SimContext { kernel: mycelium_sim::Kernel::recording(), sources: mycelium_sim::Sources::seeded(3, 1_700_000_000_000), node: "n".into(), offsets: Default::default() });
        let port = crate::test_util::alloc_port();
        let mut cfg = crate::GossipConfig::default();
        cfg.bind_port = port;
        let agent = crate::GossipAgent::new(NodeId::new("127.0.0.1", port).unwrap(), cfg);
        agent.start().await.unwrap();
        agent.start_membership_governor();
        // Both draw before their first wait.
        sleep_ms("test/settle", 50).await;
        agent.shutdown().await;
        let trace = take().expect("installed").kernel.trace().clone();
        let draws = |stream: &str| trace.entries().iter().filter(|c| c.kind == mycelium_sim::trace::ChoiceKind::Rng && c.stream == stream).count();
        // The monitor draws once, the governor at each pass.
        assert!(draws("jitter") == 1 && draws("membership/jitter") >= 1, "the monitor's one, and the governor's:\n{}", trace.to_text());
    }
}
