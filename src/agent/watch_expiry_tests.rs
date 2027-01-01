//! **A standing watch learns of an expiry** (engineering review ER15, ticket R10-07). Freshness is judged at read
//! (`CapEntry::is_fresh`, rule `kv.expiry`), so an advertisement whose writer goes quiet changes nothing in the store:
//! the watch loops, which woke only on a key change, kept a provider that `resolve` no longer listed until some other
//! provider wrote. Each loop now also wakes when the next entry it reads changes freshness.

use crate::capability::{CapEntry, CapFilter, Capability, CapabilityEvent, RequirementStatus, ReqEntry, WiringStatus};
use crate::{GossipAgent, GossipConfig, NodeId};
use std::time::Duration;

async fn node() -> GossipAgent {
    let port = crate::test_util::alloc_port();
    let mut cfg = GossipConfig::default();
    cfg.bind_port = port;
    let agent = GossipAgent::new(NodeId::new("127.0.0.1", port).unwrap(), cfg);
    agent.start().await.unwrap();
    agent
}

/// Another node's advertisement of `compute/queue`, refreshed every `interval_ms`, as this node holds it — written
/// here, so the node that "advertised" it is quiet from the start.
fn seed(agent: &GossipAgent, peer: &NodeId, interval_ms: u64) {
    let entry = CapEntry { capability: Capability::new("compute", "queue"), refresh_interval_ms: interval_ms };
    assert!(agent.kv().set(format!("cap/{peer}/compute/queue"), entry.encode()));
}

fn peer(n: u16) -> NodeId {
    NodeId::new("127.0.0.9", n).unwrap()
}

async fn until(mut f: impl FnMut() -> bool, within: Duration) -> bool {
    let deadline = tokio::time::Instant::now() + within;
    loop {
        if f() {
            return true;
        }
        if tokio::time::Instant::now() >= deadline {
            return false;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

/// The reviewer's sequence: a 200 ms advertisement (a 600 ms lifetime), four standing watches, nothing written after.
/// By 1.1 s `resolve` is empty, and every watch has said so — one `Removed`, wiring `Unwired`, the requirement
/// `Unsatisfied`, demand with no provider — with no other provider writing. Seen failing first: no watch heard of the
/// expiry.
#[tokio::test]
async fn a_quiet_replica_publishes_provider_expiry_to_existing_watchers() {
    let agent = node().await;
    let filter = CapFilter::new("compute", "queue");
    let p = peer(7001);
    seed(&agent, &p, 200);
    let caps = agent.capabilities();
    let mut events = caps.watch_capabilities(filter.clone());
    let wiring = caps.watch_wiring(filter.clone());
    let requirement = caps.watch_requirement(filter.clone());
    let demand = caps.watch_demand(filter.clone());
    let first = tokio::time::timeout(Duration::from_secs(2), events.recv()).await.expect("the initial event").unwrap();
    assert!(matches!(&first, CapabilityEvent::Added { node_id, .. } if *node_id == p), "{first:?}");
    assert!(matches!(&*wiring.borrow(), WiringStatus::Wired { providers } if providers.len() == 1));
    assert!(matches!(&*requirement.borrow(), RequirementStatus::Satisfied { .. }));
    assert_eq!(demand.borrow().providers, vec![p.clone()]);

    let removed = tokio::time::timeout(Duration::from_millis(2_500), events.recv()).await;
    assert!(caps.resolve(&filter).is_empty(), "resolve no longer lists it");
    let removed = removed.expect("the watch heard of the expiry").unwrap();
    assert!(matches!(&removed, CapabilityEvent::Removed { node_id, .. } if *node_id == p), "{removed:?}");
    assert!(until(|| matches!(&*wiring.borrow(), WiringStatus::Unwired { .. }), Duration::from_secs(1)).await,
        "wiring published the expiry: {:?}", *wiring.borrow());
    assert!(until(|| matches!(&*requirement.borrow(), RequirementStatus::Unsatisfied { .. }), Duration::from_secs(1)).await,
        "the requirement is unsatisfied: {:?}", *requirement.borrow());
    assert!(until(|| demand.borrow().providers.is_empty(), Duration::from_secs(1)).await,
        "demand counts no provider: {:?}", *demand.borrow());
    // One removal, not one per wake.
    assert!(tokio::time::timeout(Duration::from_millis(400), events.recv()).await.is_err(), "no further event");
    agent.shutdown().await;
}

/// A refresh moves the boundary: an advertisement re-written inside its window is not reported gone, and once it goes
/// quiet it is. The same holds for a requirement's demanding node, which `watch_demand` reads. Seen failing first:
/// the quiet half — no removal ever came.
#[tokio::test]
async fn a_refresh_moves_the_expiry_boundary_and_a_quiet_one_expires() {
    let agent = node().await;
    let filter = CapFilter::new("compute", "queue");
    let p = peer(7002);
    seed(&agent, &p, 200);
    let demander = peer(7003);
    let req = ReqEntry { filter: filter.clone(), refresh_interval_ms: 200 };
    assert!(agent.kv().set(format!("req/{demander}/compute/queue"), req.encode()));
    let caps = agent.capabilities();
    let mut events = caps.watch_capabilities(filter.clone());
    let demand = caps.watch_demand(filter.clone());
    assert!(matches!(events.recv().await, Some(CapabilityEvent::Added { .. })));
    assert_eq!(demand.borrow().demanding_nodes, vec![demander.clone()]);
    // Refreshed every 150 ms for 1.2 s, twice the lifetime: nothing is removed. A machine that holds a refresh for most of a lifetime lets
    // the entry end, rightly, so the rounds go on until one had no such gap.
    let by = tokio::time::Instant::now() + Duration::from_secs(60);
    loop {
        seed(&agent, &p, 200);
        assert!(agent.kv().set(format!("req/{demander}/compute/queue"), req.encode()));
        assert!(until(|| caps.resolve(&filter).len() == 1 && demand.borrow().demanding_nodes.len() == 1, Duration::from_secs(20)).await);
        while events.try_recv().is_ok() {}
        let (mut last, mut gap) = (tokio::time::Instant::now(), Duration::ZERO);
        for _ in 0..8 {
            tokio::time::sleep(Duration::from_millis(150)).await;
            seed(&agent, &p, 200);
            assert!(agent.kv().set(format!("req/{demander}/compute/queue"), req.encode()));
            gap = gap.max(last.elapsed());
            last = tokio::time::Instant::now();
        }
        let removed = std::iter::from_fn(|| events.try_recv().ok()).find(|e| matches!(e, CapabilityEvent::Removed { .. }));
        let demands = demand.borrow().demanding_nodes == vec![demander.clone()];
        if removed.is_none() && demands { break; }
        assert!(gap > Duration::from_millis(400), "refreshed within {gap:?}, and reported gone: {removed:?}, still demanded {demands}");
        assert!(tokio::time::Instant::now() < by, "no round without a gap");
    }
    // Quiet now.
    let removed = tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            match events.recv().await {
                Some(CapabilityEvent::Removed { node_id, .. }) => return node_id,
                Some(_) => continue,
                None => panic!("the watch ended"),
            }
        }
    })
    .await
    .expect("a quiet advertisement expires at the watch");
    assert_eq!(removed, p);
    assert!(until(|| demand.borrow().demanding_nodes.is_empty(), Duration::from_secs(20)).await,
        "a quiet requirement leaves demand: {:?}", *demand.borrow());
    agent.shutdown().await;
}

/// The boundary the wake is set to agrees with `is_fresh` at every edge: fresh up to and including the window's
/// last millisecond, stale the next; an entry stamped ahead comes into view on its window's first millisecond; an
/// entry already stale never changes. A pin of the helper, not a fail-first test.
#[test]
fn the_freshness_boundary_agrees_with_is_fresh() {
    use super::capability_ops::{expiry_sleep_ms, freshness_change_ms};
    let entry = CapEntry { capability: Capability::new("a", "b"), refresh_interval_ms: 100 };
    let stamp = |ms: u64| crate::hlc::pack(ms, 0);
    let written = 1_000_000u64;
    for now in [written, written + 150, written + 300] {
        let at = freshness_change_ms(written, 100, now).expect("fresh: it will go stale");
        assert_eq!(at, written + 301);
        assert!(entry.is_fresh(stamp(written), at - 1) && !entry.is_fresh(stamp(written), at));
    }
    assert_eq!(freshness_change_ms(written, 100, written + 301), None, "stale stays stale");
    let ahead = written + 1_000;
    let at = freshness_change_ms(ahead, 100, written).expect("ahead: it will come into view");
    assert!(!entry.is_fresh(stamp(ahead), at - 1) && entry.is_fresh(stamp(ahead), at));
    assert_eq!(freshness_change_ms(u64::MAX, u64::MAX, 0).map(|_| ()), Some(()), "no overflow");
    assert_eq!(expiry_sleep_ms(written, written + 5), 10, "floored");
    assert_eq!(expiry_sleep_ms(u64::MAX, 0), 24 * 60 * 60 * 1000, "capped");
}

// ── ER15's siblings: the two opacity loops judge satisfaction at read too ─────────────────────────────────────────

/// A requirement's opacity (`declare_requirement`'s consolidated watcher) follows its last provider's expiry: met by
/// a quiet provider at declaration, so not opaque, then opaque once the provider's window passes — with nothing
/// written. Seen failing first: the opacity key was never written, so the unmet need was invisible to demand.
#[tokio::test]
async fn a_requirements_opacity_follows_its_last_providers_expiry() {
    let agent = node().await;
    seed(&agent, &peer(7004), 200);
    let filter = CapFilter::new("compute", "queue");
    let _req = agent.capabilities().declare_requirement(filter, Duration::from_secs(30));
    let key = format!("sys/load/{}/req/compute/queue", agent.node_id());
    tokio::time::sleep(Duration::from_millis(150)).await;
    assert!(agent.kv().get(&key).is_none(), "met at declaration: not opaque");
    assert!(until(|| agent.kv().get(&key).is_some(), Duration::from_millis(2_500)).await,
        "the provider expired and the requirement went opaque");
    agent.shutdown().await;
}

/// An emergent group's `requires` opacity follows its provider's expiry the same way. Seen failing first: the
/// member stayed non-opaque after its only provider expired.
#[tokio::test]
async fn a_groups_requirement_opacity_follows_its_providers_expiry() {
    use crate::capability::CapabilityGroupDef;
    let agent = node().await;
    let life = Duration::from_secs(30);
    let _worker = agent.capabilities().advertise_capability(Capability::new("svc", "worker"), life);
    seed(&agent, &peer(7005), 400);
    let def = CapabilityGroupDef {
        filter: CapFilter::new("svc", "worker"), topology_policy: None,
        provides: vec![], requires: vec![CapFilter::new("compute", "queue")],
    };
    let _g = agent.capabilities().define_capability_group("pool", def, life);
    let member = crate::signal::grp_member_key("pool", agent.node_id());
    assert!(until(|| agent.kv().get(&member).is_some(), Duration::from_secs(10)).await, "joined");
    let key = format!("sys/load/{}/group-req/pool/0", agent.node_id());
    assert!(agent.kv().get(&key).is_none(), "met when the member joined: not opaque");
    assert!(until(|| agent.kv().get(&key).is_some(), Duration::from_millis(3_500)).await,
        "the provider expired and the member went opaque");
    agent.shutdown().await;
}

// ── ER15 review round 1: `max_age` and the boundary grid (the reviewer's probes) ──────────────────────────

/// `watch_requirement` resolves through `resolve_filter_against_kv`, which also drops an entry older than the
/// filter's `max_age`, so the wake comes at that boundary too. Seen failing first: the wake came only from the 3×
/// window, 30 s away, and the watch stayed `Satisfied`.
#[tokio::test]
async fn a_requirement_watch_follows_its_filters_max_age() {
    let agent = node().await;
    seed(&agent, &peer(7101), 10_000); // a 30 s window
    let filter = CapFilter::new("compute", "queue").with_max_age(Duration::from_millis(300));
    let caps = agent.capabilities();
    let req = caps.watch_requirement(filter.clone());
    assert!(matches!(&*req.borrow(), RequirementStatus::Satisfied { .. }), "{:?}", *req.borrow());
    tokio::time::sleep(Duration::from_millis(600)).await;
    assert!(caps.resolve(&filter).is_empty(), "resolve drops it past max_age");
    assert!(until(|| matches!(&*req.borrow(), RequirementStatus::Unsatisfied { .. }), Duration::from_secs(3)).await,
        "the standing watch heard of the max_age expiry: {:?}", *req.borrow());
    agent.shutdown().await;
}

/// The same for a requirement's opacity (`declare_requirement`). Seen failing first: never went opaque.
#[tokio::test]
async fn a_requirements_opacity_follows_its_filters_max_age() {
    let agent = node().await;
    seed(&agent, &peer(7102), 10_000);
    let filter = CapFilter::new("compute", "queue").with_max_age(Duration::from_millis(300));
    let _req = agent.capabilities().declare_requirement(filter, Duration::from_secs(30));
    let key = format!("sys/load/{}/req/compute/queue", agent.node_id());
    tokio::time::sleep(Duration::from_millis(150)).await;
    assert!(agent.kv().get(&key).is_none(), "met at declaration");
    assert!(until(|| agent.kv().get(&key).is_some(), Duration::from_secs(3)).await,
        "past max_age the requirement went opaque");
    agent.shutdown().await;
}

/// The helper against `is_fresh`, exhaustively over a small grid, future stamps included (a pin; passes on ER15).
#[test]
fn the_freshness_boundary_agrees_with_is_fresh_on_a_grid() {
    use super::capability_ops::freshness_change_ms;
    let stamp = |ms: u64| crate::hlc::pack(ms, 0);
    for interval in [0u64, 1, 2, 5] {
        let entry = CapEntry { capability: Capability::new("a", "b"), refresh_interval_ms: interval };
        for written in 0u64..60 {
            for now in 0u64..60 {
                let fresh = entry.is_fresh(stamp(written), now);
                match freshness_change_ms(written, interval, now) {
                    None => for later in now..200 { assert!(!entry.is_fresh(stamp(written), later) || later < now, "w{written} n{now} i{interval} turned fresh at {later}"); },
                    Some(at) => {
                        assert!(at > now, "boundary not in the future: w{written} n{now} i{interval} at {at}");
                        for t in now..at { assert_eq!(entry.is_fresh(stamp(written), t), fresh, "changed early at {t}"); }
                        assert_ne!(entry.is_fresh(stamp(written), at), fresh, "no change at {at}: w{written} n{now} i{interval}");
                    }
                }
            }
        }
    }
}

// ── ER35, R10-04: the caller's `max_age` at every local entry point (decision D12) ─────────────────────────────────

/// Write `entry` at `key` into this node's store stamped `written_ms` on the wall clock — the record's age set
/// explicitly, so a test does not depend on how long scheduling takes (ER35 review round 1, finding 3).
fn put_stamped(agent: &GossipAgent, key: &str, value: bytes::Bytes, written_ms: u64) {
    let upd = crate::framing::make_gossip_update_stamped(
        &peer(7999), 5, std::sync::Arc::from(key), value, false, crate::hlc::pack(written_ms, 0));
    crate::store::apply_and_notify(agent.kv_state_for_tests(), &upd);
}

fn cap_entry(interval_ms: u64) -> bytes::Bytes {
    CapEntry { capability: Capability::new("compute", "queue"), refresh_interval_ms: interval_ms }.encode()
}

/// Another node's `cap/` advertisement of `compute/queue`, refreshed every `interval_ms`, written at `written_ms`.
fn seed_at(agent: &GossipAgent, node: &NodeId, interval_ms: u64, written_ms: u64) {
    put_stamped(agent, &format!("cap/{node}/compute/queue"), cap_entry(interval_ms), written_ms);
}

/// Another node's projection of `compute/queue` into group `pool`, refreshed every `interval_ms`, written at
/// `written_ms`.
fn seed_gcap_at(agent: &GossipAgent, contributor: &NodeId, interval_ms: u64, written_ms: u64) {
    put_stamped(agent, &format!("gcap/pool/compute/queue/{contributor}"), cap_entry(interval_ms), written_ms);
}

fn wall_now() -> u64 {
    mycelium_core::sim_seam::wall_now_ms()
}

/// The reviewer's sequence (R10-04): advertisements inside their freshness windows but past the caller's 300 ms
/// `max_age` — a `cap/` entry with a 30 s window and a group projection with a 3 s one, each 2.5 s old (the
/// projection's bound is widened to twice its 1 s cadence, 2 s, which 2.5 s is also past). `resolve` drops them; so
/// does every other snapshot entry point that takes the filter — wiring with and without locality, a wired dispatch
/// with and without locality, and demand's providers. Demand's *demanding* side is a requirement, not a capability,
/// so the bound does not touch it. Ages are stamped explicitly. Seen failing first: `resolve` was empty while wiring
/// was `Wired`, the dispatch was `Emitted` and demand counted both providers.
#[tokio::test]
async fn every_snapshot_entry_point_honours_the_filters_max_age() {
    use crate::capability::WiredEmitOutcome;
    use crate::locality::LocalityPreference;
    let agent = node().await;
    let (direct, member, demander) = (peer(7201), peer(7202), peer(7203));
    let written = wall_now().saturating_sub(2_500);
    seed_at(&agent, &direct, 10_000, written); // a 30 s window
    seed_gcap_at(&agent, &member, 1_000, written); // a 3 s window
    let req = ReqEntry { filter: CapFilter::new("compute", "queue"), refresh_interval_ms: 10_000 };
    assert!(agent.kv().set(format!("req/{demander}/compute/queue"), req.encode()));
    let unbounded = CapFilter::new("compute", "queue");
    let loose = unbounded.clone().with_max_age(Duration::from_secs(20));
    let bounded = unbounded.clone().with_max_age(Duration::from_millis(300));
    let caps = agent.capabilities();
    // The controls: without a bound, or inside a loose one, every entry point sees both providers.
    for f in [&unbounded, &loose] {
        assert_eq!(caps.resolve(f).len(), 1);
        assert!(matches!(caps.resolve_wiring(f), WiringStatus::Wired { providers } if providers.len() == 2));
        assert_eq!(caps.demand(f).providers.len(), 2);
    }
    // Past the bound, none does.
    assert!(caps.resolve(&bounded).is_empty(), "resolve drops it past max_age");
    assert!(matches!(caps.resolve_wiring(&bounded), WiringStatus::Unwired { .. }),
        "resolve_wiring: {:?}", caps.resolve_wiring(&bounded));
    assert!(matches!(caps.resolve_wiring_with_locality(&bounded, LocalityPreference::Any), WiringStatus::Unwired { .. }),
        "resolve_wiring_with_locality");
    assert!(matches!(caps.signal_wired_via(&bounded, "job", bytes::Bytes::new()), WiredEmitOutcome::Unwired { .. }),
        "signal_wired_via dispatched to a provider past max_age");
    assert!(matches!(caps.signal_wired_via_locality(&bounded, "job", bytes::Bytes::new(), LocalityPreference::Any),
        WiredEmitOutcome::Unwired { .. }), "signal_wired_via_locality");
    let demand = caps.demand(&bounded);
    assert!(demand.providers.is_empty(), "demand counted a provider past max_age: {demand:?}");
    assert_eq!(demand.demanding_nodes, vec![demander], "the demanding side is not a capability's age");
    agent.shutdown().await;
}

/// The standing watches apply the bound the snapshot does, and wake at it with nothing written: `watch_capabilities`
/// reports the provider `Removed`, `watch_wiring` goes `Unwired`, `watch_demand` counts no provider. Both entries are
/// stamped now, inside a 1 s `max_age` (the projection's widened bound, twice its 400 ms cadence, is under it) and a
/// window longer than that, so the bound — not freshness — removes them. Seen failing first: no watch applied
/// `max_age`, so each kept the provider for its window.
#[tokio::test]
async fn every_standing_watch_follows_its_filters_max_age() {
    let agent = node().await;
    let p = peer(7211);
    let written = wall_now();
    seed_at(&agent, &p, 10_000, written);
    seed_gcap_at(&agent, &peer(7212), 400, written); // a 1.2 s window
    let filter = CapFilter::new("compute", "queue").with_max_age(Duration::from_secs(1));
    let caps = agent.capabilities();
    let mut events = caps.watch_capabilities(filter.clone());
    let wiring = caps.watch_wiring(filter.clone());
    let demand = caps.watch_demand(filter.clone());
    let first = tokio::time::timeout(Duration::from_secs(2), events.recv()).await.expect("the initial event").unwrap();
    assert!(matches!(&first, CapabilityEvent::Added { node_id, .. } if *node_id == p), "{first:?}");
    assert!(matches!(&*wiring.borrow(), WiringStatus::Wired { providers } if providers.len() == 2));
    assert_eq!(demand.borrow().providers.len(), 2);

    let removed = tokio::time::timeout(Duration::from_secs(20), events.recv()).await
        .expect("watch_capabilities heard of the max_age expiry").unwrap();
    assert!(matches!(&removed, CapabilityEvent::Removed { node_id, .. } if *node_id == p), "{removed:?}");
    assert!(until(|| matches!(&*wiring.borrow(), WiringStatus::Unwired { .. }), Duration::from_secs(20)).await,
        "watch_wiring: {:?}", *wiring.borrow());
    assert!(until(|| demand.borrow().providers.is_empty(), Duration::from_secs(20)).await,
        "watch_demand: {:?}", *demand.borrow());
    agent.shutdown().await;
}

/// **A group projection is judged against its own cadence** (ER35 review round 1, finding 1). `gcap/` is rewritten
/// every `GCAP_REASSERT_INTERVAL` (60 s); a caller who follows the guidance and sets `max_age` 20 s must not lose a
/// healthy group for most of every cycle. The bound for a projection is `max(max_age, 2 × its interval)`: one 40 s old
/// stays wired and in demand; one 130 s old (still inside its 180 s freshness window) is past it and dropped. `cap/`
/// stays strict: an advertisement with the same 60 s interval at 40 s is past a 20 s bound. Ages stamped explicitly.
/// Seen failing first: the 40 s projection was `Unwired` and not in `demand.providers`.
#[tokio::test]
async fn a_group_projection_is_judged_against_twice_its_own_cadence() {
    let agent = node().await;
    let filter = CapFilter::new("compute", "queue").with_max_age(Duration::from_secs(20));
    let now = wall_now();
    let member = peer(7221);
    seed_gcap_at(&agent, &member, 60_000, now.saturating_sub(40_000));
    let caps = agent.capabilities();
    assert!(matches!(caps.resolve_wiring(&filter), WiringStatus::Wired { providers } if providers.len() == 1),
        "a 40 s projection under a 20 s max_age: {:?}", caps.resolve_wiring(&filter));
    assert_eq!(caps.demand(&filter).providers, vec![member.clone()]);
    // Past twice its cadence, it goes: a second group's projection, 130 s old (a rewrite of the first key with an
    // older stamp would lose to LWW), is dropped while the 40 s one stays.
    let old = peer(7223);
    put_stamped(&agent, &format!("gcap/stale/compute/queue/{old}"), cap_entry(60_000), now.saturating_sub(130_000));
    assert!(matches!(caps.resolve_wiring(&filter), WiringStatus::Wired { providers } if providers.len() == 1),
        "the 130 s projection is dropped: {:?}", caps.resolve_wiring(&filter));
    assert_eq!(caps.demand(&filter).providers, vec![member.clone()]);
    let unbounded = CapFilter::new("compute", "queue");
    assert!(matches!(caps.resolve_wiring(&unbounded), WiringStatus::Wired { providers } if providers.len() == 2),
        "the control: inside its freshness window, both are wired without a bound");
    // `cap/` is strict.
    seed_at(&agent, &peer(7222), 60_000, now.saturating_sub(40_000));
    assert!(caps.resolve(&filter).is_empty());
    assert!(matches!(caps.resolve_wiring(&filter), WiringStatus::Wired { providers } if providers.len() == 1),
        "only the group, not the 40 s `cap/` advertisement: {:?}", caps.resolve_wiring(&filter));
    assert_eq!(caps.demand(&filter).providers, vec![member]);
    agent.shutdown().await;
}

/// A watch's wake agrees with the widened bound: a 40 s old projection with a 60 s cadence, under a 20 s `max_age`,
/// next changes at twice its cadence (120 s after it was written), not at 20 s — a wake at 20 s would publish the
/// flap. Seen failing first: the 20 s bound was already past, so the wake came only at the freshness boundary,
/// `written + 180 001`.
#[test]
fn a_group_projections_wake_is_at_its_widened_bound() {
    use super::capability_ops::next_freshness_change_ms;
    let kv = crate::store::KvState::new(0);
    let now = 1_000_000_000u64;
    let written = now - 40_000;
    let upd = crate::framing::make_gossip_update_stamped(&peer(7231), 5,
        std::sync::Arc::from("gcap/pool/compute/queue/127.0.0.9:7232"), cap_entry(60_000), false, crate::hlc::pack(written, 0));
    crate::store::apply_and_notify(&kv, &upd);
    let at = next_freshness_change_ms(&kv, "gcap/", |_| true, Some(Duration::from_secs(20)), now);
    assert_eq!(at, Some(written + 120_001));
}

/// A `max_age` whose milliseconds exceed `u64` saturates rather than wrapping (finding 6): `as u64` turned
/// `from_secs(u64::MAX / 1000 + 1)` into 384 ms, so a bound meant as "forever" dropped a 1 s old provider. Seen
/// failing first.
#[test]
fn a_huge_max_age_saturates_and_drops_nothing() {
    use super::capability_ops::past_max_age;
    let filter = CapFilter::new("compute", "queue").with_max_age(Duration::from_secs(u64::MAX / 1000 + 1));
    let now = 1_000_000_000u64;
    assert!(!past_max_age(&filter, crate::hlc::pack(now - 1_000, 0), now));
}

/// A group's `requires` is read from `cap-group/{group}` as gossiped, and `max_age` is not gossiped (D12: it is the
/// caller's own acceptance criterion, never imposed on peers), so a definition carries none to its members: they
/// judge a requirement by the `kv.expiry` window alone. A pin of the stated contract, not a fail-first test.
#[test]
fn a_groups_requires_carries_no_max_age_to_its_members() {
    use crate::capability::CapabilityGroupDef;
    let def = CapabilityGroupDef {
        filter: CapFilter::new("svc", "worker"), topology_policy: None, provides: vec![],
        requires: vec![CapFilter::new("compute", "queue").with_max_age(Duration::from_millis(300))],
    };
    let read = CapabilityGroupDef::decode(&def.encode()).expect("decodes");
    assert_eq!(read.requires[0].max_age, None);
}

/// **A full receiver does not hold `watch_capabilities` past shutdown** (the R7-04 sibling found while reviewing #967).
/// The loop's sends were awaited un-raced, so with the 64-slot receiver full the task sat in `send` and never saw the
/// node shut down (shutdown then waited out its drain timeout and aborted it). 70 providers: the 65th initial `Added`
/// blocks; the shutdown signal is raised (directly, so the drain's abort cannot mask the task's own behaviour); then,
/// draining, the receiver gets the 64 already queued and then `None` — the task ended at the signal and sent nothing
/// more. Seen failing first: all 70 arrived after the signal.
#[tokio::test]
async fn a_full_capability_watch_ends_at_shutdown_and_sends_nothing_more() {
    let agent = node().await;
    let now = wall_now();
    for n in 0..70u16 {
        seed_at(&agent, &peer(7300 + n), 10_000, now);
    }
    let mut events = agent.capabilities().watch_capabilities(CapFilter::new("compute", "queue"));
    // The receiver holds 64; wait (structurally) until it is full, so the task is parked in its 65th send.
    while events.len() < 64 {
        tokio::task::yield_now().await;
    }
    let _ = agent.task_ctx_for_tests().shutdown_tx.send(true);
    let mut received = 0usize;
    while let Some(ev) = events.recv().await {
        assert!(matches!(ev, CapabilityEvent::Added { .. }), "{ev:?}");
        received += 1;
    }
    assert_eq!(received, 64, "events sent after shutdown");
    agent.shutdown().await;
}

// ── The wake is computed from the instant the view was judged at (the flake of 2026-12-15) ─────────────────────────

/// Two providers of `compute/queue` with a 200 ms interval (a 600 ms window): `a` stamped now, `b` 150 ms ahead. A
/// watch wakes at `a`'s boundary and judges `b` still fresh; `b`'s own boundary, 150 ms later, must wake it again. The
/// node's loops are made to lag 300 ms between judging and computing the next wake (`TEST_JUDGE_LAG_MS`), the gap a
/// busy runtime leaves now and then. Computed from a clock read after the lag, `b` read as stale already, "never
/// changes", and the watch kept it until some other write: `a_refresh_moves_the_expiry_boundary_and_a_quiet_one_expires`
/// failed so under 30 CPU burners (a requirement stamped 1 ms after the advertisement, the read 1 ms late).
async fn lagged_node_with_two_providers() -> (GossipAgent, NodeId, NodeId) {
    let agent = node().await;
    super::capability_ops::TEST_JUDGE_LAG_MS.pin().insert(agent.node_id().to_string(), 300);
    let (a, b) = (peer(7401), peer(7402));
    let now = wall_now();
    seed_at(&agent, &a, 200, now);
    seed_at(&agent, &b, 200, now + 150);
    (agent, a, b)
}

async fn unlag(agent: GossipAgent) {
    super::capability_ops::TEST_JUDGE_LAG_MS.pin().remove(&agent.node_id().to_string());
    agent.shutdown().await;
}

/// `watch_capabilities`, `watch_requirement`, `watch_wiring` and `watch_demand` each hear the second expiry. Seen
/// failing first with the wake read after the lag: `b` was never `Removed`, and every other watch kept it.
#[tokio::test]
async fn a_watch_that_judged_a_provider_fresh_wakes_at_its_boundary_however_late_it_computes_the_wake() {
    let (agent, a, b) = lagged_node_with_two_providers().await;
    let filter = CapFilter::new("compute", "queue");
    let caps = agent.capabilities();
    let mut events = caps.watch_capabilities(filter.clone());
    let requirement = caps.watch_requirement(filter.clone());
    let wiring = caps.watch_wiring(filter.clone());
    let demand = caps.watch_demand(filter.clone());
    let mut removed = Vec::new();
    let heard = tokio::time::timeout(Duration::from_secs(3), async {
        while removed.len() < 2 {
            match events.recv().await {
                Some(CapabilityEvent::Removed { node_id, .. }) => removed.push(node_id),
                Some(_) => {}
                None => panic!("the watch ended"),
            }
        }
    }).await;
    // Each watch is read before any is asserted, so a failure names every watch that missed the expiry.
    let missed: Vec<&str> = [
        ("watch_capabilities", heard.is_ok()),
        ("watch_requirement", until(|| matches!(&*requirement.borrow(), RequirementStatus::Unsatisfied { .. }), Duration::from_secs(1)).await),
        ("watch_wiring", until(|| matches!(&*wiring.borrow(), WiringStatus::Unwired { .. }), Duration::from_secs(1)).await),
        ("watch_demand", until(|| demand.borrow().providers.is_empty(), Duration::from_secs(1)).await),
    ].into_iter().filter(|(_, heard)| !heard).map(|(w, _)| w).collect();
    assert!(missed.is_empty(), "missed {b}'s expiry: {missed:?} (watch_capabilities heard {removed:?} of [{a}, {b}])");
    unlag(agent).await;
}

/// A requirement's opacity (`declare_requirement`'s consolidated watcher) goes opaque at the second provider's
/// expiry. Seen failing first with the wake read after the lag: never opaque.
#[tokio::test]
async fn a_requirements_opacity_follows_its_last_providers_expiry_however_late_it_computes_the_wake() {
    let (agent, _, _) = lagged_node_with_two_providers().await;
    let _req = agent.capabilities().declare_requirement(CapFilter::new("compute", "queue"), Duration::from_secs(30));
    let key = format!("sys/load/{}/req/compute/queue", agent.node_id());
    assert!(until(|| agent.kv().get(&key).is_some(), Duration::from_secs(3)).await,
        "the last provider expired and the requirement went opaque");
    unlag(agent).await;
}

/// An emergent group member's `requires` opacity, the same. Its providers have a 400 ms interval (1.2 s windows), so
/// they outlast the member's join. Seen failing first with the wake read after the lag: never opaque.
#[tokio::test]
async fn a_groups_requirement_opacity_follows_its_last_providers_expiry_however_late_it_computes_the_wake() {
    use crate::capability::CapabilityGroupDef;
    let agent = node().await;
    super::capability_ops::TEST_JUDGE_LAG_MS.pin().insert(agent.node_id().to_string(), 300);
    let life = Duration::from_secs(30);
    let _worker = agent.capabilities().advertise_capability(Capability::new("svc", "worker"), life);
    let now = wall_now();
    seed_at(&agent, &peer(7403), 400, now);
    seed_at(&agent, &peer(7404), 400, now + 150);
    let def = CapabilityGroupDef {
        filter: CapFilter::new("svc", "worker"), topology_policy: None,
        provides: vec![], requires: vec![CapFilter::new("compute", "queue")],
    };
    let _g = agent.capabilities().define_capability_group("pool", def, life);
    let member = crate::signal::grp_member_key("pool", agent.node_id());
    assert!(until(|| agent.kv().get(&member).is_some(), Duration::from_secs(10)).await, "joined");
    let key = format!("sys/load/{}/group-req/pool/0", agent.node_id());
    // The member joined while a provider was fresh, so the expiry under test is still ahead: a join slow enough to
    // pass both windows would let the test pass on the old order (#1011's review, item 4).
    assert!(agent.kv().get(&key).is_none(), "met when the member joined: not opaque");
    assert!(until(|| agent.kv().get(&key).is_some(), Duration::from_secs(4)).await,
        "the last provider expired and the member went opaque");
    unlag(agent).await;
}

/// **The first wake, too, comes from the clock read before the initial judgement** (#1011's review, item 1). One
/// provider whose window ends 150 ms after the watches start, and a 300 ms lag between each loop's initial judgement
/// and its first wake. Computed from a read after the lag, the provider was stale already, "never changes", and no
/// wake was armed. Seen failing first with every `next_change(.., initial_judged)` read at `now_ms()` instead: every
/// watch missed the expiry. (A requirement's opacity watcher is not in it: `declare_requirement` notifies the watcher
/// before spawning it, so its first pass runs at once and the loop's own `judged_at` decides; a `req/` write likewise
/// wakes `watch_demand`, which is why no requirement is declared here.)
#[tokio::test]
async fn the_first_wake_comes_from_the_initial_judgement_however_late_it_computes_it() {
    let agent = node().await;
    super::capability_ops::TEST_JUDGE_LAG_MS.pin().insert(agent.node_id().to_string(), 300);
    let p = peer(7411);
    seed_at(&agent, &p, 200, wall_now().saturating_sub(450)); // a 600 ms window: 150 ms left
    let filter = CapFilter::new("compute", "queue");
    let caps = agent.capabilities();
    let mut events = caps.watch_capabilities(filter.clone());
    let requirement = caps.watch_requirement(filter.clone());
    let wiring = caps.watch_wiring(filter.clone());
    let demand = caps.watch_demand(filter.clone());
    let removed = tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            match events.recv().await {
                Some(CapabilityEvent::Removed { node_id, .. }) => return node_id,
                Some(_) => {}
                None => panic!("the watch ended"),
            }
        }
    }).await;
    let missed: Vec<&str> = [
        ("watch_capabilities", removed.is_ok()),
        ("watch_requirement", until(|| matches!(&*requirement.borrow(), RequirementStatus::Unsatisfied { .. }), Duration::from_secs(20)).await),
        ("watch_wiring", until(|| matches!(&*wiring.borrow(), WiringStatus::Unwired { .. }), Duration::from_secs(20)).await),
        ("watch_demand", until(|| demand.borrow().providers.is_empty(), Duration::from_secs(20)).await),
    ].into_iter().filter(|(_, heard)| !heard).map(|(w, _)| w).collect();
    assert!(missed.is_empty(), "missed {p}'s expiry: {missed:?}");
    unlag(agent).await;
}

// ── Subscribe before the snapshot (#1011's review, item 3) ──────────────────────────────────────────────────────────

/// Arms the hook that writes `node`'s provider of `compute/{name}` right after the next initial snapshot `agent`
/// takes (`TEST_AFTER_SNAPSHOT`).
fn write_in_the_gap(agent: &GossipAgent, node: NodeId, name: &'static str) {
    let kv = std::sync::Arc::clone(agent.kv_state_for_tests());
    super::capability_ops::TEST_AFTER_SNAPSHOT.pin().insert(agent.node_id().to_string(), std::sync::Arc::new(move || {
        let upd = crate::framing::make_gossip_update_stamped(&peer(7999), 5,
            std::sync::Arc::from(format!("cap/{node}/compute/{name}").as_str()),
            CapEntry { capability: Capability::new("compute", name), refresh_interval_ms: 10_000 }.encode(), false,
            crate::hlc::pack(wall_now(), 0));
        crate::store::apply_and_notify(&kv, &upd);
    }));
}

/// Each standing watch hears a provider advertised between its initial snapshot and the rest of its setup. Taken
/// before the subscription, the snapshot missed it and the fresh subscription channel never fired for it, so the
/// watch kept "no provider" until the advertisement's next refresh. Seen failing first with the snapshot moved back
/// ahead of the subscription: `watch_requirement`, `watch_wiring` and `watch_demand` missed it; `watch_capabilities`,
/// subscribed first already, heard it (its control).
#[tokio::test]
async fn a_watch_hears_a_provider_advertised_just_after_its_initial_snapshot() {
    let agent = node().await;
    let caps = agent.capabilities();
    write_in_the_gap(&agent, peer(7501), "gap-caps");
    let mut events = caps.watch_capabilities(CapFilter::new("compute", "gap-caps"));
    write_in_the_gap(&agent, peer(7502), "gap-req");
    let requirement = caps.watch_requirement(CapFilter::new("compute", "gap-req"));
    write_in_the_gap(&agent, peer(7503), "gap-wiring");
    let wiring = caps.watch_wiring(CapFilter::new("compute", "gap-wiring"));
    write_in_the_gap(&agent, peer(7504), "gap-demand");
    let demand = caps.watch_demand(CapFilter::new("compute", "gap-demand"));
    let added = tokio::time::timeout(Duration::from_secs(1), events.recv()).await;
    let missed: Vec<&str> = [
        ("watch_capabilities", matches!(added, Ok(Some(CapabilityEvent::Added { .. })))),
        ("watch_requirement", until(|| matches!(&*requirement.borrow(), RequirementStatus::Satisfied { .. }), Duration::from_secs(1)).await),
        ("watch_wiring", until(|| matches!(&*wiring.borrow(), WiringStatus::Wired { .. }), Duration::from_secs(1)).await),
        ("watch_demand", until(|| !demand.borrow().providers.is_empty(), Duration::from_secs(1)).await),
    ].into_iter().filter(|(_, heard)| !heard).map(|(w, _)| w).collect();
    assert!(missed.is_empty(), "missed a provider advertised in the gap: {missed:?}");
    agent.shutdown().await;
}

/// An emergent group member's `requires` loop, the same: a provider advertised just after the member first judged
/// its requirement unmet clears its opacity. Seen failing first with the subscription moved back after the
/// judgement: the member stayed opaque.
#[tokio::test]
async fn a_group_member_hears_a_provider_advertised_just_after_it_first_judged_its_requirement() {
    use crate::capability::CapabilityGroupDef;
    let agent = node().await;
    let life = Duration::from_secs(30);
    let _worker = agent.capabilities().advertise_capability(Capability::new("svc", "worker"), life);
    write_in_the_gap(&agent, peer(7505), "gap-group");
    let def = CapabilityGroupDef {
        filter: CapFilter::new("svc", "worker"), topology_policy: None,
        provides: vec![], requires: vec![CapFilter::new("compute", "gap-group")],
    };
    let _g = agent.capabilities().define_capability_group("pool", def, life);
    let member = crate::signal::grp_member_key("pool", agent.node_id());
    assert!(until(|| agent.kv().get(&member).is_some(), Duration::from_secs(10)).await, "joined");
    let key = format!("sys/load/{}/group-req/pool/0", agent.node_id());
    assert!(until(|| super::capability_ops::TEST_AFTER_SNAPSHOT.pin().get(&agent.node_id().to_string()).is_none(),
        Duration::from_secs(5)).await, "the group loop took its first snapshot");
    assert!(until(|| agent.kv().get(&key).is_none(), Duration::from_secs(1)).await,
        "the provider advertised in the gap satisfied the member");
    agent.shutdown().await;
}

/// `watch_mesh_states`, the same: a state written just after its initial scan is seen. Seen failing first with the
/// subscription moved back after the scan: the receiver never saw it.
#[tokio::test]
async fn watch_mesh_states_hears_a_state_written_just_after_its_initial_scan() {
    let agent = node().await;
    let sm = agent.agent_state_machine(super::state_machine::AgentPolicy::default());
    let other = peer(7506);
    let kv = std::sync::Arc::clone(agent.kv_state_for_tests());
    let key = format!("agent/{other}/state");
    super::capability_ops::TEST_AFTER_SNAPSHOT.pin().insert(agent.node_id().to_string(), std::sync::Arc::new(move || {
        let upd = crate::framing::make_gossip_update_stamped(&peer(7999), 5, std::sync::Arc::from(key.as_str()),
            bytes::Bytes::from_static(b"Planning"), false, crate::hlc::pack(wall_now(), 0));
        crate::store::apply_and_notify(&kv, &upd);
    }));
    let states = sm.watch_mesh_states();
    assert!(until(|| states.borrow().iter().any(|(n, _)| *n == other), Duration::from_secs(1)).await,
        "missed the state written in the gap: {:?}", *states.borrow());
    agent.shutdown().await;
}
