//! **Capability authorization at every resolver door** (ER35 PR B; round 1 of #969's review, finding 2, and round 2 of
//! #971's, B1–B3). The capauthz policy (`sys/capauthz/{ns}/{name}`) was enforced only in `resolve_for_caller`, though
//! its docs said every resolver routes around an unauthorised advertiser. Now a **signed** policy (signed under a key
//! this node trusts for its signer) is applied at every door; an unsigned or unverified one keeps exactly its old
//! reach — `resolve` only — and is counted. Each door is fed one unauthorised advertiser (a peer with no signed role
//! claim) beside a control; each test was seen failing first.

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
    let now = mycelium_core::sim_seam::wall_now_ms();
    let upd = crate::framing::make_gossip_update_stamped(&peer(9999), 5, Arc::from(key), value, false, crate::hlc::pack(now, 0));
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

fn roles() -> Vec<String> {
    vec!["gpu-provider".into()]
}

const AUTHORITY: &str = "operator:capauthz";

fn authority_key() -> ed25519_dalek::SigningKey {
    ed25519_dalek::SigningKey::from_bytes(&[7u8; 32])
}

/// Configure `operator:capauthz` as this node's one capauthz authority, with its key (round 3, option B).
fn configure_authority(ctx: &TaskCtx) {
    let external = crate::knowledge::issuer::TrustedExternalIssuers::new();
    let shared: crate::knowledge::issuer::SharedExternalIssuers = external.into();
    shared.trust(crate::knowledge::IssuerId::new(AUTHORITY).unwrap(), authority_key().verifying_key().to_bytes()).unwrap();
    let auth = crate::capability::CapAuthzAuthorities::new([crate::knowledge::IssuerId::new(AUTHORITY).unwrap()], shared);
    assert!(ctx.capauthz_authorities.set(Arc::new(auth)).is_ok());
}

fn now() -> u64 {
    mycelium_core::sim_seam::wall_now_ms()
}

fn put_policy(ctx: &TaskCtx, record: bytes::Bytes) {
    put(ctx, &super::capauthz::capauthz_key("compute", "queue"), record);
}

/// The policy — only an advertiser holding `gpu-provider` may provide `compute/queue`; neither peer holds it —
/// signed by the configured authority, with the authority configured.
fn require_role_signed(ctx: &TaskCtx) {
    configure_authority(ctx);
    put_policy(ctx, super::capauthz::signed_record_for_tests("compute", "queue", roles(), AUTHORITY, now(), &authority_key()));
}

/// The same policy as a legacy **unsigned** record — what any member can write.
fn require_role_unsigned(ctx: &TaskCtx) {
    let policy = super::capauthz::CapAuthzPolicy { required_roles: roles() };
    put_policy(ctx, policy.encode());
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
/// governor-eligible peers, coverage gap)`. The watch view has `resolve`'s reach (R2-3), so an unverified policy, which
/// `resolve` applies, empties it as it empties `resolve`.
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

/// (b) **A policy signed by a configured capauthz authority is applied at every door**: the shared resolver (the
/// gateway's lookups, `/a2a`, sharding, the requirement watch and opacity), wiring and wired dispatch (a `gcap/`
/// contributor too), demand, the watch's re-read, the governor's eligibility and the coverage-gap detector; `resolve`
/// too. Seen failing first: every door but `resolve` still saw the unauthorised advertiser.
#[test]
fn a_policy_signed_by_a_configured_authority_is_applied_at_every_door() {
    let ctx = super::bare_task_ctx_for_tests();
    seed(&ctx);
    seed_requirement(&ctx);
    assert_eq!(doors(&ctx), (1, true, 2, 1, 1, false), "the control, before the policy");
    require_role_signed(&ctx);
    let before = violations(&ctx);
    assert_eq!(doors(&ctx), (0, false, 0, 0, 0, true), "(resolver, wired, demand, view, eligible, gap)");
    assert!(handle(&ctx).resolve(&CapFilter::new("compute", "queue")).is_empty());
    assert!(violations(&ctx) > before, "a caller-facing refusal is counted");
    assert_eq!(unsigned_count(&ctx), 0);
}

/// (a) **A policy signed by an ordinary member's own key is unverified**, though the key is the member's current one:
/// a policy is the operator's promise, checked against a configured authority, never against whoever wrote it. It
/// reaches `resolve` only, as on main, and is counted. Seen failing first: verified under the signer's own keys, it
/// reached every door.
#[test]
fn a_policy_signed_by_a_members_own_key_reaches_resolve_only() {
    let ctx = super::bare_task_ctx_for_tests();
    seed(&ctx);
    seed_requirement(&ctx);
    configure_authority(&ctx);
    let member = peer(7490);
    let member_key = ed25519_dalek::SigningKey::from_bytes(&[9u8; 32]);
    ctx.peer_keys.pin().insert(member.clone(), vec![member_key.verifying_key().to_bytes()]);
    let issuer = crate::knowledge::IssuerId::for_node(&member);
    put_policy(&ctx, super::capauthz::signed_record_for_tests("compute", "queue", roles(), &issuer.to_string(), now(), &member_key));
    assert!(matches!(super::capauthz::read_policy(&ctx, "compute", "queue"), super::capauthz::PolicyRead::Unverified(_)));
    assert_eq!(doors(&ctx), (1, true, 2, 0, 1, false), "(resolver, wired, demand, view, eligible, gap)");
    assert!(handle(&ctx).resolve(&CapFilter::new("compute", "queue")).is_empty(), "resolve applies it, as on main");
    assert!(unsigned_count(&ctx) > 0);
}

/// (c) **With no authorities configured, behaviour is main's at every door**: even a policy signed by the authority's
/// key applies at `resolve` only. The one difference from main is a fix: `watch_capabilities`' re-read now agrees with
/// its first snapshot (`resolve`) instead of adding back, as `Added`, an advertiser `resolve` left out (R2-3). Seen failing first: verified by its signer's keys alone, it reached every door.
#[test]
fn with_no_authorities_configured_every_door_behaves_as_main() {
    let ctx = super::bare_task_ctx_for_tests();
    seed(&ctx);
    seed_requirement(&ctx);
    put_policy(&ctx, super::capauthz::signed_record_for_tests("compute", "queue", roles(), AUTHORITY, now(), &authority_key()));
    assert_eq!(doors(&ctx), (1, true, 2, 0, 1, false));
    assert!(handle(&ctx).resolve(&CapFilter::new("compute", "queue")).is_empty());
    // And the legacy unsigned record, the same.
    require_role_unsigned(&ctx);
    assert_eq!(doors(&ctx), (1, true, 2, 0, 1, false));
    assert!(handle(&ctx).resolve(&CapFilter::new("compute", "queue")).is_empty());
}

/// An unsigned policy, with an authority configured: `resolve` only, counted.
#[test]
fn an_unsigned_policy_applies_at_resolve_only_and_is_counted() {
    let ctx = super::bare_task_ctx_for_tests();
    seed(&ctx);
    seed_requirement(&ctx);
    configure_authority(&ctx);
    require_role_unsigned(&ctx);
    assert_eq!(doors(&ctx), (1, true, 2, 0, 1, false));
    assert!(handle(&ctx).resolve(&CapFilter::new("compute", "queue")).is_empty());
    assert!(unsigned_count(&ctx) > 0);
}

/// **A policy dated past the clock-drift bound is refused** (unverified: `resolve` only) **and counted** — the cheap
/// part of R2-1. Seen failing first: verified.
#[test]
fn a_future_dated_policy_is_refused_and_counted() {
    let ctx = super::bare_task_ctx_for_tests();
    seed(&ctx);
    seed_requirement(&ctx);
    configure_authority(&ctx);
    put_policy(&ctx, super::capauthz::signed_record_for_tests("compute", "queue", roles(), AUTHORITY, now() + 3_600_000, &authority_key()));
    assert!(matches!(super::capauthz::read_policy(&ctx, "compute", "queue"), super::capauthz::PolicyRead::Unverified(_)));
    assert_eq!(doors(&ctx), (1, true, 2, 0, 1, false));
    assert!(unsigned_count(&ctx) > 0);
}

/// A signed record copied under another capability's key does not verify there (the path is signed). A pin.
#[test]
fn a_signed_policy_copied_to_another_path_does_not_verify() {
    let ctx = super::bare_task_ctx_for_tests();
    configure_authority(&ctx);
    put(&ctx, &super::capauthz::capauthz_key("other", "thing"),
        super::capauthz::signed_record_for_tests("compute", "queue", roles(), AUTHORITY, now(), &authority_key()));
    assert!(matches!(super::capauthz::read_policy(&ctx, "other", "thing"), super::capauthz::PolicyRead::Unverified(_)));
}

/// R2-3: **the watch's re-read matches its first snapshot under an unverified policy** — `resolve`'s reach, so the
/// first wake adds back no advertiser the snapshot left out. Seen failing first: the re-read held it (an `Added`).
#[test]
fn a_watch_reread_matches_resolve_under_an_unsigned_policy() {
    let ctx = super::bare_task_ctx_for_tests();
    seed(&ctx);
    require_role_unsigned(&ctx);
    let filter = CapFilter::new("compute", "queue");
    assert!(handle(&ctx).resolve(&filter).is_empty(), "the first snapshot leaves it out");
    assert!(super::capability_handle::capability_watch_view(&ctx, &filter, now()).is_empty(), "the re-read adds it back");
}

/// R2-4: **`suggest_leader_with_requirements` is caller-facing and counts a refusal once**, however many members it
/// checks. Seen failing first: counted 0 (a background read per member).
#[test]
fn a_leader_suggestion_counts_a_refused_advertiser_once() {
    let ctx = super::bare_task_ctx_for_tests();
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
    let (direct, _) = seed(&ctx);
    put(&ctx, &format!("sys/caller-context/{direct}"), bytes::Bytes::from_static(b"1"));
    assert!(super::a2a::card_skill_ids(&ctx).contains("compute/queue"), "the control, before the policy");
    require_role_signed(&ctx);
    assert!(!super::a2a::card_skill_ids(&ctx).contains("compute/queue"));
}

/// #971's nit: **the state machine's Planning gate is a caller-facing door** (`check_sync_guards`, `AuthzRead` at
/// `Door::Caller`). Under an unsigned policy the gate does not trust it — the unauthorised advertiser still satisfies
/// the requirement, so `Idle → Planning` proceeds — and the policy is counted; under a signed one the gate refuses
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
    require_role_unsigned(&ctx);
    let before = unsigned_count(&ctx);
    let sm = AgentStateMachine::new(Arc::clone(&ctx), policy());
    sm.transition(ExecutionState::Planning).await.expect("an unsigned policy is not trusted at the gate");
    assert_eq!(unsigned_count(&ctx), before + 1, "the unsigned policy the gate met is counted once per transition");
    assert_eq!(violations(&ctx), 0, "nothing refused");

    let ctx = super::bare_task_ctx_for_tests();
    seed(&ctx);
    require_role_signed(&ctx);
    let before = violations(&ctx);
    let sm = AgentStateMachine::new(Arc::clone(&ctx), policy());
    let r = sm.transition(ExecutionState::Planning).await;
    assert!(matches!(r, Err(PolicyViolation::RequiredCapabilityMissing(_))), "{r:?}");
    assert_eq!(violations(&ctx), before + 1, "the refused advertiser, counted once");
}
