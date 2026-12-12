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
    // Refresh every 150 ms for 1.2 s — twice the lifetime: nothing is removed.
    for _ in 0..8 {
        tokio::time::sleep(Duration::from_millis(150)).await;
        seed(&agent, &p, 200);
        assert!(agent.kv().set(format!("req/{demander}/compute/queue"), req.encode()));
    }
    match events.try_recv() {
        Err(_) => {}
        Ok(CapabilityEvent::Added { .. }) => {} // a refresh of an unchanged value is not re-reported, but tolerate it
        Ok(other) => panic!("a refreshed advertisement was reported gone: {other:?}"),
    }
    assert_eq!(demand.borrow().demanding_nodes, vec![demander.clone()], "a refreshed requirement still demands");
    // Quiet now.
    let removed = tokio::time::timeout(Duration::from_millis(2_500), async {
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
    assert!(until(|| demand.borrow().demanding_nodes.is_empty(), Duration::from_secs(1)).await,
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

/// Another node's projection of `compute/queue` into group `pool`, as this node holds it (written here, so quiet).
fn seed_gcap(agent: &GossipAgent, contributor: &NodeId, interval_ms: u64) {
    let entry = CapEntry { capability: Capability::new("compute", "queue"), refresh_interval_ms: interval_ms };
    assert!(agent.kv().set(format!("gcap/pool/compute/queue/{contributor}"), entry.encode()));
}

/// The reviewer's sequence (R10-04): an advertisement inside its 30 s freshness window but past the caller's 300 ms
/// `max_age`. `resolve` drops it; so does every other snapshot entry point that takes the filter — wiring with and
/// without locality, a wired dispatch with and without locality, and demand's providers, `cap/` and `gcap/` alike.
/// Demand's *demanding* side is a requirement, not a capability, so the bound does not touch it. Seen failing first:
/// `resolve` was empty while wiring was `Wired`, the dispatch was `Emitted` and demand counted both providers.
#[tokio::test]
async fn every_snapshot_entry_point_honours_the_filters_max_age() {
    use crate::capability::WiredEmitOutcome;
    use crate::locality::LocalityPreference;
    let agent = node().await;
    let (direct, member, demander) = (peer(7201), peer(7202), peer(7203));
    seed(&agent, &direct, 10_000); // a 30 s window
    seed_gcap(&agent, &member, 10_000);
    let req = ReqEntry { filter: CapFilter::new("compute", "queue"), refresh_interval_ms: 10_000 };
    assert!(agent.kv().set(format!("req/{demander}/compute/queue"), req.encode()));
    let unbounded = CapFilter::new("compute", "queue");
    let bounded = unbounded.clone().with_max_age(Duration::from_millis(300));
    let caps = agent.capabilities();
    assert_eq!(caps.resolve(&bounded).len(), 1, "inside max_age at first");
    assert!(matches!(caps.resolve_wiring(&bounded), WiringStatus::Wired { providers } if providers.len() == 2));
    assert_eq!(caps.demand(&bounded).providers.len(), 2);

    tokio::time::sleep(Duration::from_millis(600)).await;
    // The control: without a bound, every entry point still sees both providers.
    assert!(matches!(caps.resolve_wiring(&unbounded), WiringStatus::Wired { providers } if providers.len() == 2));
    assert_eq!(caps.demand(&unbounded).providers.len(), 2);
    // With it, none does.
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
/// reports the provider `Removed`, `watch_wiring` goes `Unwired`, `watch_demand` counts no provider. Seen failing
/// first: no watch applied `max_age`, so each kept the provider for its 30 s window.
#[tokio::test]
async fn every_standing_watch_follows_its_filters_max_age() {
    let agent = node().await;
    let p = peer(7211);
    seed(&agent, &p, 10_000);
    seed_gcap(&agent, &peer(7212), 10_000);
    let filter = CapFilter::new("compute", "queue").with_max_age(Duration::from_millis(300));
    let caps = agent.capabilities();
    let mut events = caps.watch_capabilities(filter.clone());
    let wiring = caps.watch_wiring(filter.clone());
    let demand = caps.watch_demand(filter.clone());
    let first = tokio::time::timeout(Duration::from_secs(2), events.recv()).await.expect("the initial event").unwrap();
    assert!(matches!(&first, CapabilityEvent::Added { node_id, .. } if *node_id == p), "{first:?}");
    assert!(matches!(&*wiring.borrow(), WiringStatus::Wired { providers } if providers.len() == 2));
    assert_eq!(demand.borrow().providers.len(), 2);

    let removed = tokio::time::timeout(Duration::from_secs(3), events.recv()).await
        .expect("watch_capabilities heard of the max_age expiry").unwrap();
    assert!(matches!(&removed, CapabilityEvent::Removed { node_id, .. } if *node_id == p), "{removed:?}");
    assert!(until(|| matches!(&*wiring.borrow(), WiringStatus::Unwired { .. }), Duration::from_secs(3)).await,
        "watch_wiring: {:?}", *wiring.borrow());
    assert!(until(|| demand.borrow().providers.is_empty(), Duration::from_secs(3)).await,
        "watch_demand: {:?}", *demand.borrow());
    agent.shutdown().await;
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
