//! #1149: a gateway KV write (`POST /gateway/kv` → `kv_set_with_receipt`) timed against a peer's restart.
//!
//! The Docker cluster suite saw one such write exceed curl's 5 s bound shortly after a peer came back. This
//! drives the same shape in process — a persisted `Flush` node with a gateway, two peers, one of them stopped and
//! started again on the same port — and times every write on the persisted node through the restart and the
//! rejoin's anti-entropy.
//!
//! **The bound, [`SLOWEST_WRITE`]:** the slowest write measured here is 10–16 ms. On a loaded CI runner a `Flush`
//! write's `fdatasync` and the scheduler can add hundreds of milliseconds, so the bound is 3 s, about 200 times
//! the measured worst, and still under the suite's 5 s curl bound. A write that waits on the peer's restart
//! waits for as long as C is away, and the test checks that C was away for longer than the bound, so such a wait
//! fails the test rather than slipping under it. Seen failing with a planted wait in `gw_kv_set` that held each
//! write while any peer's writer was backing off (the slowest write 5.1 s, C away 5.9 s); passing without it.

use crate::config::{PersistenceConfig, SyncMode};
use crate::test_util::{alloc_port, peered};
use crate::{GossipAgent, GossipConfig, NodeId};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// The slowest write the test accepts (module doc).
const SLOWEST_WRITE: Duration = Duration::from_secs(3);

/// How long one write may take before the loop records it as stalled and moves on, so a stalled write fails the
/// assertion below instead of hanging the test.
const WRITE_GIVE_UP: Duration = Duration::from_secs(10);

fn id(p: u16) -> NodeId {
    NodeId::new("127.0.0.1", p).unwrap()
}

fn cfg(port: u16, boots: Vec<NodeId>) -> GossipConfig {
    let mut c = GossipConfig::default();
    c.bind_port = port;
    c.bootstrap_peers = boots;
    c.reconnect_backoff_secs = 2; // the demo's
    c.gossip_shards = 2; // the demo's
    c.health_check_interval_secs = 1;
    c.health_check_max_jitter_ms = 50;
    c
}

/// A structural poll for `what`, up to 60 s (the repo has no shared async poll helper; each test module keeps its own).
async fn poll(what: &str, mut f: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(60);
    while !f() {
        assert!(Instant::now() < deadline, "never: {what}");
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn gateway_kv_writes_stay_prompt_across_a_peer_restart() {
    let (pa, pb, pc, http) = (alloc_port(), alloc_port(), alloc_port(), alloc_port());
    let dir = std::env::temp_dir().join(format!("kv-write-stall-{pa}"));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    let mut ca = cfg(pa, vec![id(pb), id(pc)]);
    ca.http_port = Some(http);
    ca.persistence = Some(PersistenceConfig {
        base_path: dir.clone(),
        sync_mode: SyncMode::Flush,
        snapshot_wal_threshold: 10_000,
        snapshot_interval_secs: 300,
        on_unreadable: Default::default(),
    });
    let a = Arc::new(GossipAgent::new(id(pa), ca));
    let b = Arc::new(GossipAgent::new(id(pb), cfg(pb, vec![id(pa), id(pc)])));
    let c = Arc::new(GossipAgent::new(id(pc), cfg(pc, vec![id(pa), id(pb)])));
    for n in [&a, &b, &c] {
        n.start().await.unwrap();
    }
    poll("the three nodes peer, every pair", || peered(&a, &b) && peered(&a, &c) && peered(&b, &c)).await;

    // Writer loop on A: the gateway route and the library verb, alternately, each timed.
    let stop = Arc::new(AtomicBool::new(false));
    let worst_ms = Arc::new(AtomicU64::new(0));
    let count = Arc::new(AtomicU64::new(0));
    let writer = {
        let (stop, worst_ms, count, a) = (Arc::clone(&stop), Arc::clone(&worst_ms), Arc::clone(&count), Arc::clone(&a));
        tokio::spawn(async move {
            let http_client = reqwest::Client::new();
            let mut i = 0u64;
            while !stop.load(Ordering::Acquire) {
                let t = Instant::now();
                // A write that does not answer within `WRITE_GIVE_UP` is recorded at that length (it exceeds the bound).
                if i.is_multiple_of(2) {
                    let body = serde_json::json!({"key": format!("pipeline/s1149/{i}"), "value_b64": "dg=="});
                    let post = http_client.post(format!("http://127.0.0.1:{http}/gateway/kv")).json(&body).send();
                    if let Ok(resp) = tokio::time::timeout(WRITE_GIVE_UP, post).await {
                        assert_eq!(resp.expect("POST /gateway/kv").status().as_u16(), 200);
                    }
                } else {
                    let op = mycelium_core::receipt::OperationId::generate(a.node_id());
                    let kv = a.kv();
                    let set = kv.set_with_receipt(&op, format!("pipeline/s1149/{i}"), "v");
                    if let Ok(r) = tokio::time::timeout(WRITE_GIVE_UP, set).await {
                        r.expect("set_with_receipt");
                    }
                }
                worst_ms.fetch_max(t.elapsed().as_millis() as u64, Ordering::Relaxed);
                count.fetch_add(1, Ordering::Relaxed);
                i += 1;
            }
        })
    };
    poll("A's writer has written", || count.load(Ordering::Relaxed) >= 10).await;

    // Restart C on the same port, while A writes.
    let away = Instant::now();
    c.shutdown_with_timeout(Duration::from_secs(5)).await;
    drop(c);
    // As in the suite (node-c was down about 27 s): A stops counting C as a peer before C returns.
    poll("A drops C", || !a.peers().contains(&id(pc))).await;
    let c2 = Arc::new(GossipAgent::new(id(pc), cfg(pc, vec![id(pa), id(pb)])));
    c2.start().await.unwrap();
    poll("C rejoins A and B", || peered(&a, &c2) && peered(&b, &c2)).await;
    let away = away.elapsed();
    let before = count.load(Ordering::Relaxed);
    poll("C receives A's writes by anti-entropy", || c2.kv().get("pipeline/s1149/0").is_some()).await;
    poll("A keeps writing after the rejoin", || count.load(Ordering::Relaxed) >= before + 200).await;
    stop.store(true, Ordering::Release);
    writer.await.unwrap();

    let worst = Duration::from_millis(worst_ms.load(Ordering::Relaxed));
    eprintln!("#1149: {} writes on A, the slowest {worst:?}; C away {away:?}", count.load(Ordering::Relaxed));
    // The test means something only if C was away longer than the bound: a write held for C's absence must exceed it.
    assert!(away > SLOWEST_WRITE, "C was away {away:?}, under the {SLOWEST_WRITE:?} bound: the test proves nothing");
    assert!(worst < SLOWEST_WRITE, "a write on A took {worst:?} across C's restart (bound {SLOWEST_WRITE:?})");

    for n in [&a, &b, &c2] {
        n.shutdown_with_timeout(Duration::from_secs(5)).await;
    }
    let _ = std::fs::remove_dir_all(&dir);
}
