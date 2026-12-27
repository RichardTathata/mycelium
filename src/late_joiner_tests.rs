//! **A node that restarts with no state of its own gets the fleet's within about a health tick** — the in-process twin of
//! the cluster suite's scenario 05 (`tests/integration/scenarios/05_late_joiner.sh`): a node stops, the others see it
//! dead and write, and it starts empty at the same address, no persistence anywhere.
//!
//! Its first pull is usually lost: it learns its peers from their SWIM acks before they have learned that it is back, and
//! a node answers a `StateRequest` from a peer it knows only.

use crate::test_util::alloc_port;
use crate::{GossipAgent, GossipConfig, NodeId};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// The suite's own node configuration (`examples/three_node_demo.rs`, `make_agent`).
fn suite(c: &mut GossipConfig) {
    c.default_ttl = 240;
    c.reconnect_backoff_secs = 2;
    c.gossip_shards = 2;
    c.health_check_max_jitter_ms = 200;
}

fn id(port: u16) -> NodeId {
    NodeId::new("127.0.0.1", port).unwrap()
}

async fn until(within: Duration, mut f: impl FnMut() -> bool) -> bool {
    let deadline = tokio::time::Instant::now() + within;
    while !f() {
        if tokio::time::Instant::now() >= deadline {
            return false;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    true
}

/// A node that names every other of `ports` as a bootstrap peer, as the suite's do.
async fn node(ports: &[u16], i: usize, tune: impl Fn(&mut GossipConfig)) -> Arc<GossipAgent> {
    let mut cfg = GossipConfig::default();
    tune(&mut cfg);
    cfg.bind_port = ports[i];
    cfg.bootstrap_peers = ports.iter().filter(|p| **p != ports[i]).map(|p| id(*p)).collect();
    let a = Arc::new(GossipAgent::new(id(ports[i]), cfg));
    a.start().await.expect("the node starts");
    a
}

/// A fleet of `n`; its last node restarts empty `rounds` times. How long each restart took to hold a key written at every
/// other node while it was down, in ms; `None` past `within`.
pub(crate) async fn restarts(n: usize, rounds: usize, tune: impl Fn(&mut GossipConfig) + Copy, within: Duration) -> Vec<Option<u128>> {
    let ports: Vec<u16> = (0..n).map(|_| alloc_port()).collect();
    let mut rest = Vec::new();
    for i in 0..n - 1 { rest.push(node(&ports, i, tune).await); }
    let mut last = node(&ports, n - 1, tune).await;
    let me = id(ports[n - 1]);
    let mut took = Vec::new();
    for round in 0..rounds {
        assert!(until(Duration::from_secs(60), || last.peers().len() == n - 1 && rest.iter().all(|a| a.peers().contains(&me))).await,
            "the fleet formed");
        last.shutdown().await;
        assert!(until(Duration::from_secs(60), || rest.iter().all(|a| !a.peers().contains(&me))).await, "the others see it dead");
        let keys: Vec<String> = (0..n - 1).map(|i| format!("late/{round}/{i}")).collect();
        for (a, k) in rest.iter().zip(&keys) { let _ = a.kv().set(k.clone(), b"x".to_vec()); }
        // The writes' own frames have been tried and lost before it starts, so only a pull can bring them.
        assert!(until(Duration::from_secs(60), || rest.iter().all(|a| a.task_ctx.gossip_txs.unsent().get() == 0)).await, "the writes are settled");
        let t0 = Instant::now();
        last = node(&ports, n - 1, tune).await;
        let all = until(within, || keys.iter().all(|k| last.kv().get(k).is_some())).await;
        took.push(all.then(|| t0.elapsed().as_millis()));
    }
    last.shutdown().await;
    for a in rest { a.shutdown().await; }
    took
}

/// A tick a second and a periodic pull a minute apart, so which of the two brought the state cannot be mistaken.
pub(crate) fn window_of_a_minute(c: &mut GossipConfig) {
    suite(c);
    c.health_check_interval_secs = 1;
    c.peer_eviction_intervals = 60;
}

/// **A pull nobody answered is made again at the next tick** (scenario 05). A node restarts empty, in a fleet of four and
/// of two; its peers ignore a first pull that reaches them before they have learned it is back. Four restarts each.
#[tokio::test(flavor = "multi_thread", worker_threads = 6)]
async fn a_node_restarted_empty_does_not_wait_for_the_periodic_pull() {
    let fleets: Vec<_> = [4, 2, 2].map(|n| (n, tokio::spawn(restarts(n, 4, window_of_a_minute, Duration::from_secs(20))))).into();
    for (n, f) in fleets {
        let took = f.await.unwrap();
        assert!(took.iter().all(Option::is_some), "LATE: in a fleet of {n} a restarted node was still without the state: {took:?}");
    }
}

/// **In a settled small fleet a write that reached no one by gossip is repaired by the tick's pull**, not a window later.
/// The write is made at one node and handed to no writer.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_tick_pulls_from_one_member_in_a_fleet_no_larger_than_the_fan_out() {
    let ports: Vec<u16> = (0..3).map(|_| alloc_port()).collect();
    let mut fleet = Vec::new();
    for i in 0..3 { fleet.push(node(&ports, i, window_of_a_minute).await); }
    assert!(until(Duration::from_secs(60), || fleet.iter().all(|a| a.peers().len() == 2)).await, "the fleet formed");
    // Round 0 may ride a node's first pulls; the later ones cannot.
    let local = |a: &GossipAgent, key: &str| mycelium_core::ops::kv_write_local(&a.task_ctx, Arc::from(key), Some(bytes::Bytes::from_static(b"x")));
    let mut late = Vec::new();
    for round in 0..3 {
        let key = format!("tick/{round}");
        local(&fleet[round], &key); // at each in turn: whoever a node pulls from, it must come round to the others
        if !until(Duration::from_secs(20), || fleet.iter().all(|a| a.kv().get(&key).is_some())).await { late.push(round); }
    }
    for a in fleet { a.shutdown().await; }
    assert!(late.is_empty(), "LATE: the write waited for the periodic pull, rounds {late:?}");
}

/// Measured (`--ignored --nocapture`): 24 restarts, in six fleets at once, at each setting and size.
#[tokio::test(flavor = "multi_thread", worker_threads = 6)]
#[ignore = "a measurement"]
async fn measure_a_restarted_empty_nodes_time_to_full_state() {
    for (what, tune) in [("suite", suite as fn(&mut GossipConfig)), ("default", (|_: &mut GossipConfig| {}) as fn(&mut GossipConfig))] {
        for n in [4, 2] {
            let fleets: Vec<_> = (0..6).map(|_| tokio::spawn(restarts(n, 4, tune, Duration::from_secs(60)))).collect();
            let mut took = Vec::new();
            for f in fleets { took.extend(f.await.unwrap()); }
            took.sort_by_key(|t| t.unwrap_or(u128::MAX));
            println!("MEASURED {what}, {n} nodes, {} restarts, over 20 s: {}, ms {:?}", took.len(),
                took.iter().filter(|t| t.is_none_or(|t| t > 20_000)).count(), took.iter().map(|t| t.map_or(-1, |t| t as i64)).collect::<Vec<_>>());
        }
    }
}
