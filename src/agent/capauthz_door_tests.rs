//! **Capability authorization at every resolver door** (ER35 PR B, review round 1 of #969, finding 2). The capauthz
//! policy (`sys/capauthz/{ns}/{name}`) was enforced only in `resolve_for_caller`, though its module doc, the agent's
//! `set_capability_authz` doc and the shared-responsibility matrix all said every resolver routes around an
//! unauthorised advertiser. Each door below is fed one unauthorised advertiser (a peer with no signed role claim) under
//! a policy requiring a role, beside the control without the policy; each test was seen failing first.

use crate::capability::{CapEntry, CapFilter, Capability, WiringStatus};
use crate::node_id::NodeId;
use std::sync::Arc;

use super::TaskCtx;

fn peer(n: u16) -> NodeId {
    NodeId::new("127.0.0.9", n).unwrap()
}

fn put(ctx: &TaskCtx, key: &str, value: bytes::Bytes) {
    let now = mycelium_core::sim_seam::wall_now_ms();
    let upd = crate::framing::make_gossip_update_stamped(&peer(9999), 5, Arc::from(key), value, false, crate::hlc::pack(now, 0));
    crate::store::apply_and_notify(&ctx.kv_state, &upd);
}

/// An unauthorised advertiser of `compute/queue` (`cap/`), and one group contributor (`gcap/`), both fresh.
fn seed(ctx: &TaskCtx) -> (NodeId, NodeId) {
    let (direct, member) = (peer(7401), peer(7402));
    let entry = CapEntry { capability: Capability::new("compute", "queue"), refresh_interval_ms: 10_000 }.encode();
    put(ctx, &format!("cap/{direct}/compute/queue"), entry.clone());
    put(ctx, &format!("gcap/pool/compute/queue/{member}"), entry);
    (direct, member)
}

/// The policy: only an advertiser holding `gpu-provider` may provide `compute/queue`. Neither peer holds it.
fn require_role(ctx: &TaskCtx) {
    let policy = super::capauthz::CapAuthzPolicy { required_roles: vec!["gpu-provider".into()] };
    put(ctx, &super::capauthz::capauthz_key("compute", "queue"), policy.encode());
}

fn violations(ctx: &TaskCtx) -> u64 {
    ctx.cap_authz_violations.load(std::sync::atomic::Ordering::Relaxed)
}

/// `resolve_filter_against_kv` — the gateway's lookups (`/gateway/cap/resolve`, `shard/*`, `llm/call`, `llm/stream`),
/// `/a2a` `tasks/send`, sharding, the requirement watch and opacity. Seen failing first: the unauthorised advertiser
/// was resolved.
#[test]
fn the_shared_resolver_routes_around_an_unauthorised_advertiser() {
    use super::capability_ops::{resolve_filter_against_kv, resolve_filter_at};
    let ctx = super::bare_task_ctx_for_tests();
    let (direct, _) = seed(&ctx);
    let filter = CapFilter::new("compute", "queue");
    assert_eq!(resolve_filter_against_kv(&ctx, &filter).len(), 1, "the control, before the policy");
    require_role(&ctx);
    let before = violations(&ctx);
    assert!(resolve_filter_against_kv(&ctx, &filter).is_empty(), "an unauthorised advertiser was resolved");
    assert!(violations(&ctx) > before, "the refusal is counted");
    // The as-gossiped reading (the membership governor, the coverage-gap detector) is unchanged.
    let now = mycelium_core::sim_seam::wall_now_ms();
    assert_eq!(resolve_filter_at(&ctx.kv_state, &filter, now).into_iter().map(|(n, _)| n).collect::<Vec<_>>(), vec![direct]);
}

/// `wiring_snapshot` — `resolve_wiring`, `watch_wiring`, `signal_wired_via` and their locality variants, and a group's
/// `requires`; a `gcap/` contributor is an advertiser too. Seen failing first: `Wired` with both providers.
#[test]
fn wiring_routes_around_an_unauthorised_advertiser_and_contributor() {
    let ctx = super::bare_task_ctx_for_tests();
    seed(&ctx);
    let filter = CapFilter::new("compute", "queue");
    assert!(matches!(super::wiring::wiring_snapshot(&ctx, &filter), WiringStatus::Wired { providers } if providers.len() == 2));
    require_role(&ctx);
    let status = super::wiring::wiring_snapshot(&ctx, &filter);
    assert!(matches!(status, WiringStatus::Unwired { .. }), "{status:?}");
}

/// `demand_snapshot` — `demand`, `watch_demand`, `GET /gateway/demand`. Seen failing first: two providers counted.
#[test]
fn demand_counts_no_unauthorised_provider() {
    let ctx = super::bare_task_ctx_for_tests();
    seed(&ctx);
    let filter = CapFilter::new("compute", "queue");
    assert_eq!(super::demand::demand_snapshot(&ctx, &filter).providers.len(), 2);
    require_role(&ctx);
    let status = super::demand::demand_snapshot(&ctx, &filter);
    assert!(status.providers.is_empty(), "{status:?}");
}

/// `watch_capabilities`' re-read (`capability_watch_view`): its first snapshot is `resolve`'s and left the advertiser
/// out, but each re-read added it back as `Added`. Seen failing first: the view held the unauthorised advertiser.
#[test]
fn a_capability_watch_reread_routes_around_an_unauthorised_advertiser() {
    let ctx = super::bare_task_ctx_for_tests();
    seed(&ctx);
    let filter = CapFilter::new("compute", "queue");
    let now = mycelium_core::sim_seam::wall_now_ms();
    assert_eq!(super::capability_handle::capability_watch_view(&ctx, &filter, now).len(), 1, "the control");
    require_role(&ctx);
    assert!(super::capability_handle::capability_watch_view(&ctx, &filter, now).is_empty());
}
