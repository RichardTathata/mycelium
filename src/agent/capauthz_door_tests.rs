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

const OPERATOR: u16 = 7490;

/// The policy — only an advertiser holding `gpu-provider` may provide `compute/queue`; neither peer holds it —
/// **signed** by an operator node whose key this node trusts (the legacy trust root, `peer_keys`).
fn require_role_signed(ctx: &TaskCtx) {
    let key = ed25519_dalek::SigningKey::from_bytes(&[7u8; 32]);
    ctx.peer_keys.pin().insert(peer(OPERATOR), vec![key.verifying_key().to_bytes()]);
    put(ctx, &super::capauthz::capauthz_key("compute", "queue"),
        super::capauthz::signed_record_for_tests("compute", "queue", roles(), &peer(OPERATOR), &key));
}

/// The same policy as a legacy **unsigned** record — what any member can write (forged, or written before signing).
fn require_role_unsigned(ctx: &TaskCtx) {
    let policy = super::capauthz::CapAuthzPolicy { required_roles: roles() };
    put(ctx, &super::capauthz::capauthz_key("compute", "queue"), policy.encode());
}

/// The same policy **signed by a key this node does not trust** for the named signer.
fn require_role_untrusted(ctx: &TaskCtx) {
    let trusted = ed25519_dalek::SigningKey::from_bytes(&[7u8; 32]);
    let stray = ed25519_dalek::SigningKey::from_bytes(&[9u8; 32]);
    ctx.peer_keys.pin().insert(peer(OPERATOR), vec![trusted.verifying_key().to_bytes()]);
    put(ctx, &super::capauthz::capauthz_key("compute", "queue"),
        super::capauthz::signed_record_for_tests("compute", "queue", roles(), &peer(OPERATOR), &stray));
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

/// (c) **A signed policy is applied at every door**: the shared resolver (the gateway's lookups, `/a2a`, sharding,
/// the requirement watch and opacity), wiring and wired dispatch (a `gcap/` contributor too), demand, the watch's
/// re-read, the governor's eligibility and the coverage-gap detector; `resolve` too. Seen failing first: every door
/// but `resolve` still saw the unauthorised advertiser.
#[test]
fn a_signed_policy_is_applied_at_every_door() {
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

/// (a) **A forged unsigned policy keeps its old reach**: it still applies at `resolve`, as it has since D4, but no
/// widened door reads it — a requiring node does not turn opaque, demand keeps its providers, the gateway and a wired
/// dispatch still route — and a caller-facing read counts it on `cap_authz_unsigned_policies`. Seen failing first:
/// with every door reading any policy, one forged record emptied them all.
#[test]
fn an_unsigned_policy_applies_at_resolve_only_and_is_counted() {
    let ctx = super::bare_task_ctx_for_tests();
    seed(&ctx);
    seed_requirement(&ctx);
    require_role_unsigned(&ctx);
    assert_eq!(doors(&ctx), (1, true, 2, 1, 1, false), "(resolver, wired, demand, view, eligible, gap)");
    assert!(handle(&ctx).resolve(&CapFilter::new("compute", "queue")).is_empty(), "resolve applies it, as before");
    assert!(unsigned_count(&ctx) > 0, "an unsigned policy met at a caller-facing door is counted");
}

/// (b) **A policy signed by a key this node does not trust for its signer** is treated as unsigned. Seen failing first,
/// as (a).
#[test]
fn a_policy_signed_by_an_untrusted_key_applies_at_resolve_only() {
    let ctx = super::bare_task_ctx_for_tests();
    seed(&ctx);
    seed_requirement(&ctx);
    require_role_untrusted(&ctx);
    assert_eq!(doors(&ctx), (1, true, 2, 1, 1, false));
    assert!(handle(&ctx).resolve(&CapFilter::new("compute", "queue")).is_empty());
    assert!(unsigned_count(&ctx) > 0);
}

/// A signed record copied under another capability's key does not verify there (the path is signed).
#[test]
fn a_signed_policy_copied_to_another_path_does_not_verify() {
    let ctx = super::bare_task_ctx_for_tests();
    let key = ed25519_dalek::SigningKey::from_bytes(&[7u8; 32]);
    ctx.peer_keys.pin().insert(peer(OPERATOR), vec![key.verifying_key().to_bytes()]);
    put(&ctx, &super::capauthz::capauthz_key("other", "thing"),
        super::capauthz::signed_record_for_tests("compute", "queue", roles(), &peer(OPERATOR), &key));
    assert!(matches!(super::capauthz::read_policy(&ctx, "other", "thing"), super::capauthz::PolicyRead::Unverified(_)));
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
