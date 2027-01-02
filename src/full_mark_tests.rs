//! **A node that stays full reads as full at its peers for as long as it is, and a node that died full ages out.** A peer counts a mark under
//! `sys/load/{node}/…` only while its stamp is young, so whoever holds one stamps it again. One test for each of the three writers.

use crate::agent::opacity::{mark_renewal_ms, opaque_freshness_ms};
use crate::capability::{CapFilter, Capability, CapabilityGroupDef};
use crate::restarted_peer_tests::{node, until};
use crate::signal::{decode_load_state, signal_kind, OpacityHandle, OpacityHint, SignalScope};
use crate::test_util::{alloc_port, linked_pair};
use crate::{GossipAgent, GossipConfig};
use std::time::Duration;

const LONG: Duration = Duration::from_secs(60);

/// Two health intervals are two seconds, the library's shortest bound here.
fn tune(cfg: &mut GossipConfig) {
    cfg.health_check_interval_secs = 1;
}

fn bound(a: &GossipAgent) -> Duration {
    Duration::from_millis(opaque_freshness_ms(&a.config))
}

/// The stamp of `b`'s mark for `kind` as `a` holds it.
fn stamp(a: &GossipAgent, b: &GossipAgent, kind: &str) -> Option<u64> {
    a.kv().get(&format!("sys/load/{}/{kind}", b.node_id())).and_then(|v| decode_load_state(&v)).filter(|s| s.is_opaque).map(|s| s.written_at_ms)
}

/// `b` raised its mark for `kind` once and holds it: at a stamp past twice the bound after the first, `a` reads `b` as full within the bound.
async fn stays_full_at_its_peer(a: &GossipAgent, b: &GossipAgent, kind: &str) {
    assert!(until(LONG, || stamp(a, b, kind).is_some()).await, "{kind}: the mark never reached the peer");
    let first = stamp(a, b, kind).unwrap();
    let past = first + 2 * bound(a).as_millis() as u64;
    assert!(until(LONG, || stamp(a, b, kind).is_some_and(|at| at > past)).await, "{kind}: the mark of a node still full kept its first stamp");
    assert!(until(LONG, || a.is_node_opaque(b.node_id(), kind, bound(a))).await, "{kind}: a node still full reads as free at its peer");
}

/// After a shutdown the sweep's word stands: no renewal follows it.
async fn is_gone_after_its_stop(a: &GossipAgent, b: &GossipAgent, kind: &str) {
    b.shutdown().await;
    assert!(until(LONG, || stamp(a, b, kind).is_none()).await, "{kind}: the mark of a stopped node stayed");
    tokio::time::sleep(Duration::from_millis(3 * mark_renewal_ms(&b.config))).await;
    assert!(stamp(a, b, kind).is_none(), "{kind}: a renewal followed the shutdown's sweep");
}

fn governor(b: &GossipAgent, kind: &str) -> OpacityHandle {
    let mut hint = OpacityHint::default();
    hint.threshold = 0.5;
    b.manage_opacity(kind, SignalScope::Cluster, hint)
}

/// Fills the queue of a receiver of `kind` that reads nothing.
fn fill(b: &GossipAgent, kind: &str) {
    for _ in 0..4_096 {
        if b.capabilities().opacity(kind) >= 1.0 { return; }
        let _ = b.mesh().emit(kind, SignalScope::Individual(b.node_id().clone()), bytes::Bytes::new());
    }
    panic!("the receiver never filled");
}

/// A governor's handle dropped while the node is full lowers the mark, here and at the peer, and says so; of two governors of one kind the older
/// one's drop takes nothing from the newer, and the newer one's gives the mark back.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_dropped_governor_lowers_its_mark_and_no_others() {
    let (a, b) = linked_pair(tune).await;
    let kind = "test.slow";
    let _full = b.mesh().signal_rx(kind);
    let mut told = b.mesh().signal_rx(signal_kind::BOUNDARY_TRANSPARENT);
    fill(&b, kind);
    for older_first in [true, false] {
        let older = governor(&b, kind);
        assert!(until(LONG, || b.is_opaque(kind)).await);
        let newer = governor(&b, kind);
        let (first, second) = if older_first { (older, newer) } else { (newer, older) };
        drop(first);
        // Longer than a renewal, so a mark taken away and written again is seen.
        let end = tokio::time::Instant::now() + Duration::from_millis(3 * mark_renewal_ms(&b.config));
        while tokio::time::Instant::now() < end {
            assert!(b.is_opaque(kind), "older first {older_first}: the drop took the other governor's mark");
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
        drop(second);
        assert!(until(LONG, || !b.is_opaque(kind) && stamp(&a, &b, kind).is_none()).await, "older first {older_first}: nobody lowered the mark");
        assert!(tokio::time::timeout(LONG, told.recv()).await.is_ok_and(|s| s.is_some()), "nobody was told");
        assert!(tokio::time::timeout(Duration::from_millis(300), told.recv()).await.is_err(), "told twice: the first drop lowered nothing");
    }
    b.shutdown().await;
    a.shutdown().await;
}

/// The governor's mark, and one BOUNDARY_OPAQUE signal however long the node stays full.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_governor_that_stays_full_reads_as_full_at_its_peer() {
    let (a, b) = linked_pair(tune).await;
    let kind = "test.slow";
    let _full = b.mesh().signal_rx(kind);
    let mut told = b.mesh().signal_rx(signal_kind::BOUNDARY_OPAQUE);
    let _governor = governor(&b, kind);
    fill(&b, kind);
    stays_full_at_its_peer(&a, &b, kind).await;
    let mut signals = 0;
    while let Ok(Some(_)) = tokio::time::timeout(Duration::from_millis(200), told.recv()).await { signals += 1; }
    assert_eq!(signals, 1, "a renewal is not a second transition");
    is_gone_after_its_stop(&a, &b, kind).await;
    a.shutdown().await;
}

/// A requirement nobody meets.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_requirement_that_stays_unmet_reads_as_full_at_its_peer() {
    let (a, b) = linked_pair(tune).await;
    let _req = b.capabilities().declare_requirement(CapFilter::new("absent", "tool"), Duration::from_secs(30));
    stays_full_at_its_peer(&a, &b, "req/absent/tool").await;
    is_gone_after_its_stop(&a, &b, "req/absent/tool").await;
    a.shutdown().await;
}

/// A group's requirement nobody meets, at a member.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_group_requirement_that_stays_unmet_reads_as_full_at_its_peer() {
    let (a, b) = linked_pair(tune).await;
    let life = Duration::from_secs(30);
    let _worker = b.capabilities().advertise_capability(Capability::new("svc", "worker"), life);
    let _pool = b.capabilities().define_capability_group("pool", CapabilityGroupDef {
        filter: CapFilter::new("svc", "worker"), topology_policy: None, provides: vec![], requires: vec![CapFilter::new("absent", "tool")],
    }, life);
    stays_full_at_its_peer(&a, &b, "group-req/pool/0").await;
    is_gone_after_its_stop(&a, &b, "group-req/pool/0").await;
    a.shutdown().await;
}

/// A node that died while full, with no word to anybody: its mark is still held by the peer, and no longer counts.
#[test]
fn a_node_that_died_full_ages_out() {
    let runtime = || tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
    let (on_a, on_b) = (runtime(), runtime());
    let a = on_a.block_on(node(alloc_port(), &[], tune));
    let boot = [a.node_id().clone()];
    let b = on_b.block_on(node(alloc_port(), &boot, tune));
    let (kind, _runs) = ("req/absent/tool", on_b.enter());
    let _req = b.capabilities().declare_requirement(CapFilter::new("absent", "tool"), Duration::from_secs(30));
    on_a.block_on(async {
        assert!(until(LONG, || a.is_node_opaque(b.node_id(), kind, bound(&a))).await, "the mark never reached the peer");
    });
    drop(_runs);
    on_b.shutdown_background();
    on_a.block_on(async {
        assert!(until(LONG, || !a.is_node_opaque(b.node_id(), kind, bound(&a))).await, "a dead node reads as full for ever");
        assert!(stamp(&a, &b, kind).is_some(), "it aged out; nobody lowered it");
        a.shutdown().await;
    });
}

/// The renewal leaves room for one that is lost, within each bound the library reads with.
#[test]
fn a_mark_is_renewed_three_times_within_the_shortest_bound() {
    let mut cfg = GossipConfig::default();
    assert_eq!(mark_renewal_ms(&cfg), 3_333, "ten seconds is the shortest at the defaults");
    cfg.health_check_interval_secs = 1;
    assert_eq!(mark_renewal_ms(&cfg), 666, "two health intervals");
    (cfg.health_check_interval_secs, cfg.signal_window_secs) = (10, 1);
    assert_eq!(mark_renewal_ms(&cfg), 333, "the signal window");
    cfg.signal_window_secs = 0;
    assert_eq!(mark_renewal_ms(&cfg), 250, "never a loop without a pause");
}
