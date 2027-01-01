//! **A group's definition is the fleet's**: it stays when the node that declared it stops or dies, so the governors heal the pool without the
//! operator; a dropped handle retracts it. A requirement is its node's own, and goes with the node each way.

use crate::agent::membership_governor::{MEMBERSHIP_INTENT_TTL_MS, MEMBERSHIP_PREFIX};
use crate::capability::{CapFilter, Capability, CapabilityGroupDef, CapabilityGroupHandle, CapabilityReg};
use crate::config::{PersistenceConfig, SyncMode};
use crate::restarted_peer_tests::{node, until};
use crate::test_util::alloc_port;
use crate::{GossipAgent, GossipConfig, MembershipIntent};
use std::sync::Arc;
use std::time::Duration;

const LONG: Duration = Duration::from_secs(90);
const POOL: &str = "cap-group/pool";

fn tune(cfg: &mut GossipConfig) {
    cfg.health_check_interval_secs = 1;
}

fn define(o: &GossipAgent) -> CapabilityGroupHandle {
    o.capabilities().define_capability_group("pool", CapabilityGroupDef {
        filter: CapFilter::new("svc", "worker"), topology_policy: None, provides: vec![], requires: vec![],
    }, Duration::from_secs(1))
}

fn absent() -> CapFilter {
    CapFilter::new("absent", "tool")
}

fn defined(at: &GossipAgent) -> bool {
    at.kv().get(POOL).is_some()
}

fn wanted(at: &GossipAgent) -> bool {
    !at.capabilities().demand(&absent()).demanding_nodes.is_empty()
}

async fn workers(n: usize, seed: &GossipAgent) -> Vec<(Arc<GossipAgent>, CapabilityReg)> {
    let mut all = Vec::new();
    for _ in 0..n {
        let w = node(alloc_port(), &[seed.node_id().clone()], tune).await;
        let reg = w.capabilities().advertise_capability(Capability::new("svc", "worker"), Duration::from_secs(1));
        w.start_membership_governor();
        all.push((w, reg));
    }
    all
}

fn members(of: &[(Arc<GossipAgent>, CapabilityReg)]) -> usize {
    of.iter().filter(|(w, _)| w.groups().iter().any(|g| &**g == "pool")).count()
}

/// Operator stopped with its handle alive, then a member lost: the pool heals. And once the band has evaporated the governors do nothing more:
/// the definition alone makes an emergent group of everybody who matches.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_pool_heals_after_its_definer_stopped() {
    let o = node(alloc_port(), &[], tune).await;
    // Governed before it is defined, so nobody joins as an emergent group does.
    assert!(o.publish_membership_intent(MembershipIntent::new("pool", 2, Some(2))));
    let mut pool = workers(4, &o).await;
    let key = format!("{MEMBERSHIP_PREFIX}pool");
    assert!(until(LONG, || pool.iter().all(|(w, _)| w.kv().get(&key).is_some())).await);
    let _def = define(&o);
    assert!(until(LONG, || pool.iter().all(|(w, _)| defined(w)) && members(&pool) == 2).await, "the pool never reached its band");
    o.shutdown().await;
    assert!(defined(&o), "a stop is no retraction, at the stopping node either");

    let lost = pool.iter().position(|(w, _)| w.groups().iter().any(|g| &**g == "pool")).unwrap();
    let (w, _reg) = pool.swap_remove(lost);
    w.shutdown().await;
    assert!(until(LONG, || members(&pool) == 2).await, "the pool did not heal without its operator");
    assert!(pool.iter().all(|(w, _)| defined(w)));

    // The band as if published so long ago that it ends now.
    let mut band = MembershipIntent::new("pool", 2, Some(2));
    band.written_at_ms = mycelium_core::sim_seam::wall_now_ms() - MEMBERSHIP_INTENT_TTL_MS + 1_000;
    assert!(pool[0].0.kv().set(key, mycelium_core::serde_fixint::to_vec(&band).unwrap()));
    assert!(until(LONG, || members(&pool) == 3).await, "with no band the group is emergent: whoever matches is in it");
    tokio::time::sleep(Duration::from_secs(5)).await;
    assert_eq!(members(&pool), 3, "a governor acted on a band that had evaporated");
    for (w, _) in &pool { w.shutdown().await; }
}

/// The definer stops and comes back from its disk, and declares nothing this time: no retraction comes out of it late.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_definer_that_comes_back_from_disk_brings_no_retraction() {
    let dir = std::env::temp_dir().join(format!("mycelium-group-definition-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let a = node(alloc_port(), &[], tune).await;
    let (port, boot) = (alloc_port(), [a.node_id().clone()]);
    let on_disk = |cfg: &mut GossipConfig| {
        tune(cfg);
        let mut p = PersistenceConfig::new(dir.clone());
        p.sync_mode = SyncMode::Flush;
        cfg.persistence = Some(p);
    };
    let o = node(port, &boot, on_disk).await;
    let def = define(&o);
    assert!(until(LONG, || defined(&a)).await);
    o.shutdown().await;
    drop(def);
    assert!(defined(&o), "a handle dropped after the stop retracts nothing");
    drop(o);
    let o = node(port, &boot, on_disk).await;
    assert!(a.kv().set("from-a", "x") && o.kv().set("from-o", "x"));
    assert!(until(LONG, || o.kv().get("from-a").is_some() && a.kv().get("from-o").is_some()).await);
    tokio::time::sleep(Duration::from_secs(4)).await; // some rounds of anti-entropy
    assert!(defined(&a) && defined(&o), "the definer came back with a retraction nobody made");
    o.shutdown().await;
    a.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
}

/// A handle dropped retracts the definition, also when the stop follows at once; the requirement goes with the node.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_dropped_handle_retracts_also_right_before_a_stop() {
    let a = node(alloc_port(), &[], tune).await;
    for stops in [false, true, true, true] {
        let o = node(alloc_port(), &[a.node_id().clone()], tune).await;
        let (def, req) = (define(&o), o.capabilities().declare_requirement(absent(), Duration::from_secs(1)));
        assert!(until(LONG, || defined(&a) && wanted(&a)).await);
        drop(def);
        if stops { o.shutdown().await; } else { drop(req); }
        assert!(until(LONG, || !defined(&a) && !wanted(&a)).await, "stops: {stops}; defined {}, wanted {}", defined(&a), wanted(&a));
        tokio::time::sleep(Duration::from_secs(2)).await;
        assert!(!defined(&a), "a tick of the definer wrote it again");
        o.shutdown().await;
    }
    a.shutdown().await;
}

/// The definer dies without a word: the definition stays, its requirement ages out.
#[test]
fn a_definition_outlives_a_definer_that_died() {
    let runtime = || tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
    let (on_a, on_o) = (runtime(), runtime());
    let a = on_a.block_on(node(alloc_port(), &[], tune));
    let boot = [a.node_id().clone()];
    let o = on_o.block_on(node(alloc_port(), &boot, tune));
    let runs = on_o.enter();
    let _held = (define(&o), o.capabilities().declare_requirement(absent(), Duration::from_secs(1)));
    drop(runs);
    on_a.block_on(async { assert!(until(LONG, || defined(&a) && wanted(&a)).await) });
    on_o.shutdown_background();
    on_a.block_on(async {
        assert!(until(LONG, || !wanted(&a)).await, "a dead node's requirement is counted for ever");
        assert!(defined(&a) && defined(&o), "the definition went with its definer");
        a.shutdown().await;
    });
}
