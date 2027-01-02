//! **Who may provide a capability, at every resolver door.** Each door is fed one unauthorised advertiser (a peer with no signed
//! role claim) beside a control, and every one gives the same answer: a policy that a listed authority signed is applied, and
//! what none did is read as absent, and counted.

use crate::capability::{CapEntry, CapFilter, Capability, WiringStatus};
use crate::node_id::NodeId;
use std::sync::Arc;
use std::sync::atomic::Ordering::Relaxed;

use super::TaskCtx;
use super::capability_ops::Door;

fn peer(n: u16) -> NodeId {
    NodeId::new("127.0.0.9", n).unwrap()
}

fn put(ctx: &TaskCtx, key: &str, value: bytes::Bytes) {
    // Each after the one before it, within one millisecond too.
    static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    let stamp = crate::hlc::pack(now(), N.fetch_add(1, Relaxed) % 0xffff);
    let upd = crate::framing::make_gossip_update_stamped(&peer(9999), 5, Arc::from(key), value, false, stamp);
    crate::store::apply_and_notify(&ctx.kv_state, &upd);
}

fn queue_entry() -> bytes::Bytes {
    CapEntry { capability: Capability::new("compute", "queue"), refresh_interval_ms: 10_000 }.encode()
}

/// An unauthorised advertiser of `compute/queue` (`cap/`), and one group contributor (`gcap/`), both fresh.
fn seed(ctx: &TaskCtx) -> (NodeId, NodeId) {
    let (direct, member) = (peer(7401), peer(7402));
    put(ctx, &format!("cap/{direct}/compute/queue"), queue_entry());
    put(ctx, &format!("gcap/pool/compute/queue/{member}"), queue_entry());
    (direct, member)
}

const PATH: &str = "sys/capauthz/compute/queue";
const LISTED: u8 = 7;

/// A policy that names the listed authority and that it did not sign: only its signature shows that.
fn forged((namespace, name): (&str, &str)) -> crate::StandingRecord {
    let mut r = crate::test_util::policy_by(LISTED, fleet(), ("compute", "other"), &[], now());
    if let crate::Statement::Policy(p) = &mut r.statement {
        (p.namespace, p.name) = (namespace.into(), name.into());
    }
    r
}

/// Read the store to the end, as the node's task does.
fn read_all(ctx: &TaskCtx) {
    assert!((0..20).any(|_| !super::standing::ingest(ctx)), "NEVER DONE: the same values are read again at every pass");
}

/// Put `value` below the place of `compute/queue`, at its own path where it is a record about that, and read the store as the node's
/// task does.
fn put_policy(ctx: &TaskCtx, value: bytes::Bytes) {
    let own = crate::StandingRecord::decode(&value).ok().map(|r| r.path()).filter(|p| p.starts_with(PATH));
    put(ctx, &own.unwrap_or_else(|| format!("{PATH}/{}", "0".repeat(64))), value);
    read_all(ctx);
}

fn fleet() -> mycelium_core::sig::FleetId {
    mycelium_core::sig::FleetId::from_bytes([3; 32]).unwrap()
}

/// List authority [`LISTED`] for policies at this node, or none.
fn configure_authority(ctx: &TaskCtx, listed: bool) {
    // Before the first door asks: the list is read once.
    let list = if listed { vec![*crate::test_util::authority(LISTED).secret().public().id()] } else { vec![] };
    ctx.identity_ledger.standing.lists_for_test(fleet(), &[], &list);
}

fn policy(by: u8, roles: &[&str], at: u64) -> bytes::Bytes {
    crate::test_util::policy_by(by, fleet(), ("compute", "queue"), roles, at).encode().into()
}

fn now() -> u64 {
    mycelium_core::sim_seam::wall_now_ms()
}

/// The policy — only an advertiser holding `gpu-provider` may provide `compute/queue`; neither peer holds it — signed by the
/// listed authority.
fn require_role_signed(ctx: &TaskCtx) {
    put_policy(ctx, policy(LISTED, &["gpu-provider"], now()));
}

fn violations(ctx: &TaskCtx) -> u64 {
    ctx.cap_authz_violations.load(Relaxed)
}

fn unsigned_count(ctx: &TaskCtx) -> u64 {
    ctx.cap_authz_unsigned_policies.load(Relaxed)
}

fn handle(ctx: &Arc<TaskCtx>) -> super::capability_handle::CapabilitiesHandle {
    super::capability_handle::CapabilitiesHandle { ctx: Arc::clone(ctx) }
}

/// Every widened door's answer for `compute/queue`, as `(resolver, wiring wired, demand providers, watch view,
/// governor-eligible peers, coverage gap)`.
fn doors(ctx: &Arc<TaskCtx>) -> (usize, bool, usize, usize, usize, bool) {
    let filter = CapFilter::new("compute", "queue");
    let now = mycelium_core::sim_seam::wall_now_ms();
    let resolved = super::capability_ops::resolve_filter_against_kv(ctx, &filter, Door::Caller).len();
    let wired = matches!(super::wiring::wiring_snapshot(ctx, &filter, Door::Caller), WiringStatus::Wired { .. });
    let demand = super::demand::demand_snapshot(ctx, &filter, Door::Caller).providers.len();
    let view = super::capability_handle::capability_watch_view(ctx, &filter, now).len();
    let (eligible, _) = super::membership_governor::eligible_set(ctx, &filter, &peer(7499), now);
    let gap = super::emergent::detect_coverage_gaps(ctx, now).contains(&"compute/queue".to_string());
    (resolved, wired, demand, view, eligible.len(), gap)
}

fn seed_requirement(ctx: &TaskCtx) {
    let req = crate::capability::ReqEntry { filter: CapFilter::new("compute", "queue"), refresh_interval_ms: 10_000 };
    put(ctx, &format!("req/{}/compute/queue", peer(7403)), req.encode());
}

/// [`doors`] with everybody admitted, and with nobody.
const OPEN: (usize, bool, usize, usize, usize, bool) = (1, true, 2, 1, 1, false);
const SHUT: (usize, bool, usize, usize, usize, bool) = (0, false, 0, 0, 0, true);

/// **A policy signed by a listed authority is applied at every door**: the shared resolver (the gateway's lookups, `/a2a`,
/// sharding, the requirement watch and opacity), wiring and wired dispatch (a `gcap/` contributor too), demand, the watch's
/// re-read, the governor's eligibility and the coverage-gap detector; `resolve` too. One with no roles lifts it at each.
#[test]
fn a_policy_signed_by_a_configured_authority_is_applied_at_every_door() {
    let ctx = super::bare_task_ctx_for_tests();
    configure_authority(&ctx, true);
    seed(&ctx);
    seed_requirement(&ctx);
    assert_eq!(doors(&ctx), OPEN, "the control, before the policy");
    require_role_signed(&ctx);
    let before = violations(&ctx);
    assert_eq!(doors(&ctx), SHUT, "(resolver, wired, demand, view, eligible, gap)");
    assert!(handle(&ctx).resolve(&CapFilter::new("compute", "queue")).is_empty());
    assert!(violations(&ctx) > before, "a caller-facing refusal is counted");
    assert_eq!(unsigned_count(&ctx), 0);
    put_policy(&ctx, policy(LISTED, &[], now() + 1));
    assert_eq!(doors(&ctx), OPEN, "lifted");
}

/// **What no listed authority signed is read as absent at every door, and counted**: a policy by a pair this node does not list, for
/// another fleet, copied from another capability's path, in the form 2.x wrote, or no record at all. So no member closes a capability,
/// and the authority's own policy beside it is applied.
#[test]
fn what_no_listed_authority_signed_is_as_none_and_is_counted() {
    let elsewhere = mycelium_core::sig::FleetId::from_bytes([4; 32]).unwrap();
    let record = |by, fleet, cap| bytes::Bytes::from(crate::test_util::policy_by(by, fleet, cap, &["gpu-provider"], now()).encode());
    for (what, value) in [
        ("another key's", record(8, fleet(), ("compute", "queue"))),
        ("another fleet's", record(LISTED, elsewhere, ("compute", "queue"))),
        ("another capability's", record(LISTED, fleet(), ("compute", "other"))),
        ("2.x's", bytes::Bytes::from_static(b"MCAZS2\x01")),
        ("no record", bytes::Bytes::from_static(b"\x00")),
    ] {
        let ctx = super::bare_task_ctx_for_tests();
        seed(&ctx);
        seed_requirement(&ctx);
        configure_authority(&ctx, true);
        put_policy(&ctx, value);
        assert_eq!(doors(&ctx), OPEN, "CLOSED by a member: {what}");
        assert!(unsigned_count(&ctx) > 0, "{what}: counted");
        put_policy(&ctx, policy(LISTED, &["gpu-provider"], now()));
        assert_eq!(doors(&ctx), SHUT, "{what}: then the authority's");
    }
}

/// **A policy of a listed authority that is dated ahead of this node's clock closes the capability** until that time: no member can have made
/// it, and the clock that is wrong may be this node's. Where an earlier policy is in force, that stands. One by another key that is dated
/// ahead is as none.
#[test]
fn a_listed_authoritys_policy_dated_ahead_closes_the_capability() {
    let hour = now() + 3_600_000;
    let fed = |values: &[bytes::Bytes]| {
        let ctx = super::bare_task_ctx_for_tests();
        seed(&ctx);
        seed_requirement(&ctx);
        configure_authority(&ctx, true);
        values.iter().for_each(|v| put_policy(&ctx, v.clone()));
        doors(&ctx)
    };
    assert_eq!(fed(&[policy(LISTED, &["gpu-provider"], hour)]), SHUT, "OPEN: with a listed key's policy there");
    assert_eq!(fed(&[policy(LISTED, &[], hour)]), SHUT, "its time has not come, whatever it says");
    assert_eq!(fed(&[policy(LISTED, &["gpu-provider"], hour), policy(LISTED, &[], now())]), OPEN, "the one in force stands");
    assert_eq!(fed(&[policy(LISTED, &[], now()), policy(LISTED, &["gpu-provider"], hour)]), OPEN, "and whichever came first");
    assert_eq!(fed(&[policy(8, &["gpu-provider"], hour)]), OPEN, "CLOSED: by an unlisted key");
}

/// **A policy that waits behind a pile is as one that has not arrived**: the capability is open until it has been read, and nothing is counted
/// for it.
#[test]
fn a_policy_not_read_yet_is_as_one_that_has_not_arrived() {
    let ctx0 = super::bare_task_ctx_for_tests();
    configure_authority(&ctx0, true);
    for i in 0..100 {
        let r = forged(("a", &i.to_string()));
        put(&ctx0, &r.path(), r.encode().into());
    }
    let genuine = policy(LISTED, &["gpu-provider"], now());
    put(&ctx0, &crate::StandingRecord::decode(&genuine).unwrap().path(), genuine);
    // Which of them a pass checks is drawn: until one leaves the genuine one waiting.
    let waits = (0..60).any(|_| {
        let ctx = super::bare_task_ctx_for_tests();
        seed(&ctx);
        seed_requirement(&ctx);
        configure_authority(&ctx, true);
        for (path, bytes) in crate::store::scan_kv_prefix(&ctx0.kv_state, "sys/capauthz/") {
            put(&ctx, &path, bytes);
        }
        assert!(super::standing::ingest(&ctx), "setup: some wait");
        let now = doors(&ctx);
        assert!(now == OPEN || now == SHUT, "{now:?}");
        now == OPEN && unsigned_count(&ctx) == 0
    });
    assert!(waits, "COUNTED or CLOSED: what nobody has read");
    seed(&ctx0);
    seed_requirement(&ctx0);
    read_all(&ctx0);
    assert_eq!(doors(&ctx0), SHUT, "read, and applied");
}

/// **What a member writes over a policy, or in place of it, changes nothing at a node that has read it**: junk, an earlier policy
/// of the same authority, and a delete marker.
#[test]
fn the_last_verified_policy_stands_whatever_is_written_over_it() {
    let ctx = super::bare_task_ctx_for_tests();
    seed(&ctx);
    seed_requirement(&ctx);
    configure_authority(&ctx, true);
    let earlier = policy(LISTED, &[], 1_000);
    put_policy(&ctx, earlier.clone());
    assert_eq!(doors(&ctx), OPEN);
    put_policy(&ctx, policy(LISTED, &["gpu-provider"], 2_000));
    assert_eq!(doors(&ctx), SHUT);
    put_policy(&ctx, bytes::Bytes::from_static(b"junk"));
    assert_eq!(doors(&ctx), SHUT, "OPENED by junk");
    put_policy(&ctx, earlier);
    assert_eq!(doors(&ctx), SHUT, "OPENED by an earlier policy");
    for (path, _) in crate::store::scan_kv_prefix(&ctx.kv_state, PATH) {
        let deleted = crate::framing::make_gossip_update_stamped(&peer(9999), 5, path, bytes::Bytes::new(), true, crate::hlc::pack(now() + 1_000, 0));
        crate::store::apply_and_notify(&ctx.kv_state, &deleted);
    }
    read_all(&ctx);
    assert!(crate::store::scan_kv_prefix(&ctx.kv_state, PATH).is_empty(), "setup");
    assert_eq!(doors(&ctx), SHUT, "OPENED by a delete marker");
}

/// **A node that lists no authority ignores every policy, and counts those it meets.** Otherwise any member could close every
/// capability of a fleet that never used policies.
#[test]
fn a_node_that_lists_no_authority_ignores_every_policy() {
    for value in [policy(LISTED, &["gpu-provider"], now()), bytes::Bytes::from_static(b"junk")] {
        let ctx = super::bare_task_ctx_for_tests();
        seed(&ctx);
        seed_requirement(&ctx);
        configure_authority(&ctx, false);
        put_policy(&ctx, value);
        assert_eq!(doors(&ctx), OPEN);
        assert_eq!(handle(&ctx).resolve(&CapFilter::new("compute", "queue")).len(), 1);
        assert!(unsigned_count(&ctx) > 0);
        assert_eq!(violations(&ctx), 0);
    }
}

/// **Each signature is checked once**, however often a door asks and whatever else is written; and none of a record that names a key this
/// node does not list.
#[test]
fn a_policys_signature_is_checked_once() {
    let ctx = super::bare_task_ctx_for_tests();
    configure_authority(&ctx, true);
    seed(&ctx);
    require_role_signed(&ctx);
    let checked = || ctx.identity_ledger.standing.checked.load(Relaxed);
    for _ in 0..5 {
        doors(&ctx);
    }
    assert_eq!(checked(), 1);
    put_policy(&ctx, policy(8, &[], now()));
    assert_eq!(checked(), 1, "an unlisted key's");
    put_policy(&ctx, forged(("compute", "queue")).encode().into());
    for _ in 0..5 {
        doors(&ctx);
    }
    assert_eq!(checked(), 2);
}

/// R2-4: **`suggest_leader_with_requirements` is caller-facing and counts a refusal once**, however many members it
/// checks. Seen failing first: counted 0 (a background read per member).
#[test]
fn a_leader_suggestion_counts_a_refused_advertiser_once() {
    let ctx = super::bare_task_ctx_for_tests();
    configure_authority(&ctx, true);
    seed(&ctx);
    require_role_signed(&ctx);
    for n in 0..3u16 {
        put(&ctx, &crate::signal::grp_member_key("pool", &peer(7600 + n)), bytes::Bytes::from_static(b"1"));
    }
    let before = violations(&ctx);
    assert_eq!(handle(&ctx).suggest_leader_with_requirements("pool", &[CapFilter::new("compute", "queue")]), None);
    assert_eq!(violations(&ctx), before + 1, "one refused advertiser, counted once across three members");
}

/// B2: **a background re-evaluation counts nothing**; a caller-facing read counts each refused advertiser once. Seen
/// failing first: every evaluation counted, background watchers included, and a read counted a refusal per entry.
#[test]
fn a_background_read_counts_nothing_and_a_caller_read_counts_each_refusal_once() {
    let ctx = super::bare_task_ctx_for_tests();
    configure_authority(&ctx, true);
    seed(&ctx);
    seed_requirement(&ctx);
    require_role_signed(&ctx);
    let filter = CapFilter::new("compute", "queue");
    let now = mycelium_core::sim_seam::wall_now_ms();
    let before = violations(&ctx);
    let _ = super::capability_handle::capability_watch_view(&ctx, &filter, now);
    let _ = super::wiring::wiring_snapshot(&ctx, &filter, Door::Background);
    let _ = super::demand::demand_snapshot(&ctx, &filter, Door::Background);
    let _ = super::capability_ops::resolve_filter_against_kv(&ctx, &filter, Door::Background);
    let _ = super::membership_governor::eligible_set(&ctx, &filter, &peer(7499), now);
    let _ = super::emergent::detect_coverage_gaps(&ctx, now);
    assert_eq!(violations(&ctx), before, "a background read counted");
    let _ = super::wiring::wiring_snapshot(&ctx, &filter, Door::Caller);
    assert_eq!(violations(&ctx), before + 2, "one caller read: the advertiser and the contributor, once each");
}

/// B3: **this node is not eligible for a governed group without the role** — its own advertisement goes through the
/// same gate as a peer's. Seen failing first: it judged itself eligible.
#[test]
fn this_node_without_the_role_is_not_eligible_for_a_governed_group() {
    let ctx = super::bare_task_ctx_for_tests();
    configure_authority(&ctx, true);
    let me = ctx.node_id.clone();
    put(&ctx, &format!("cap/{me}/compute/queue"), queue_entry());
    let filter = CapFilter::new("compute", "queue");
    let now = mycelium_core::sim_seam::wall_now_ms();
    let (_, am) = super::membership_governor::eligible_set(&ctx, &filter, &me, now);
    assert!(am, "the control, before the policy");
    require_role_signed(&ctx);
    let (eligible, am) = super::membership_governor::eligible_set(&ctx, &filter, &me, now);
    assert!(!am && !eligible.contains(&me), "a node without the role judged itself eligible");
}

/// B3: **the A2A card does not offer a skill only a refused provider serves**, as `tasks/send` will not route to it.
/// Seen failing first: the card listed it.
#[cfg(feature = "a2a")]
#[test]
fn the_a2a_card_leaves_out_a_skill_only_a_refused_provider_serves() {
    let ctx = super::bare_task_ctx_for_tests();
    configure_authority(&ctx, true);
    let (direct, _) = seed(&ctx);
    put(&ctx, &format!("sys/caller-context/{direct}"), bytes::Bytes::from_static(b"1"));
    assert!(super::a2a::card_skill_ids(&ctx).contains("compute/queue"), "the control, before the policy");
    require_role_signed(&ctx);
    assert!(!super::a2a::card_skill_ids(&ctx).contains("compute/queue"));
}

/// #971's nit: **the state machine's Planning gate is a caller-facing door** (`check_sync_guards`, `AuthzRead` at
/// `Door::Caller`). At a node that lists no authority the gate ignores a policy — the unauthorised advertiser still satisfies
/// the requirement, so `Idle → Planning` proceeds — and counts it; under a verified one the gate refuses
/// and counts the refused advertiser once. Seen failing first with `Door::Background` planted at the gate: neither
/// was counted. Once per transition: the guards run twice (the snapshot check, then the commit's re-validation), and
/// each built its own read, so a successful transition counted an unsigned policy twice — seen failing first: left 2,
/// right 1; one read now spans the transition.
#[tokio::test]
async fn the_planning_gate_is_a_caller_facing_door() {
    use super::state_machine::{AgentPolicy, AgentStateMachine, ExecutionState, PolicyViolation};
    let policy = || AgentPolicy { required_capabilities: vec![CapFilter::new("compute", "queue")], ..AgentPolicy::default() };

    let ctx = super::bare_task_ctx_for_tests();
    seed(&ctx);
    configure_authority(&ctx, false);
    put_policy(&ctx, bytes::Bytes::from_static(b"junk"));
    let before = unsigned_count(&ctx);
    let sm = AgentStateMachine::new(Arc::clone(&ctx), policy());
    sm.transition(ExecutionState::Planning).await.expect("a policy is ignored at the gate");
    assert_eq!(unsigned_count(&ctx), before + 1, "the policy the gate met is counted once per transition");
    assert_eq!(violations(&ctx), 0, "nothing refused");

    let ctx = super::bare_task_ctx_for_tests();
    configure_authority(&ctx, true);
    seed(&ctx);
    require_role_signed(&ctx);
    let before = violations(&ctx);
    let sm = AgentStateMachine::new(Arc::clone(&ctx), policy());
    let r = sm.transition(ExecutionState::Planning).await;
    assert!(matches!(r, Err(PolicyViolation::RequiredCapabilityMissing(_))), "{r:?}");
    assert_eq!(violations(&ctx), before + 1, "the refused advertiser, counted once");
}
