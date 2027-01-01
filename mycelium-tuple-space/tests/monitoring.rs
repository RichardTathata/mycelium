//! Phase 3: sys/tuple metrics keys, the backpressure pheromone with
//! hysteresis, and the producer-side back-off it drives.

use bytes::Bytes;
use mycelium::{GossipAgent, GossipConfig, NodeId};
use mycelium_tuple_space::{TupleConfig, TupleError, TupleRole, TupleSpace};
use std::sync::Arc;
use std::time::Duration;

async fn start_agent(port: u16) -> Arc<GossipAgent> {
    let id = NodeId::new("127.0.0.1", port).expect("node id");
    let mut cfg = GossipConfig::default();
    cfg.bind_port = port;
    cfg.health_check_max_jitter_ms = 50;
    let agent = Arc::new(GossipAgent::new(id, cfg));
    agent.start().await.expect("agent start");
    agent
}

async fn kv_num(agent: &GossipAgent, key: &str) -> Option<u64> {
    agent
        .kv()
        .get(key)
        .and_then(|v| std::str::from_utf8(&v).ok().and_then(|s| s.parse().ok()))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn metrics_keys_reflect_activity() {
    let agent = start_agent(mycelium::test_util::alloc_port()).await;
    let mut cfg = TupleConfig::default();
    cfg.namespace = Arc::from("mon");
    cfg.role = TupleRole::Primary;
    // metrics cadence
    cfg.cap_refresh = Duration::from_millis(200);
    let ts = TupleSpace::new(Arc::clone(&agent), cfg).await.expect("ts");

    // 3 puts, 1 take (left in flight), 1 of the takes acked? No: take one,
    // keep it claimed so inflight=1, depth=2.
    for i in 0..3u32 {
        ts.put("s", Bytes::from(format!("{i}"))).await.expect("put");
    }
    ts.take("s", Duration::from_secs(5)).await.expect("take");

    let node = agent.node_id().to_string();
    let sb = format!("sys/tuple/{node}/mon/stage/s");
    // Poll one full metrics cadence.
    for _ in 0..50 {
        if kv_num(&agent, &format!("{sb}/put_total")).await == Some(3) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(kv_num(&agent, &format!("{sb}/put_total")).await, Some(3));
    assert_eq!(kv_num(&agent, &format!("{sb}/take_total")).await, Some(1));
    assert_eq!(kv_num(&agent, &format!("{sb}/depth")).await, Some(2));
    assert_eq!(kv_num(&agent, &format!("{sb}/inflight")).await, Some(1));
    let role = agent.kv().get(&format!("sys/tuple/{node}/mon/role"));
    assert_eq!(role.as_deref(), Some(&b"primary"[..]));

    ts.shutdown().await;
    agent.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn pressure_pheromone_hysteresis() {
    let agent = start_agent(mycelium::test_util::alloc_port()).await;
    let mut cfg = TupleConfig::default();
    cfg.namespace = Arc::from("bp");
    cfg.role = TupleRole::Primary;
    cfg.high_watermark = 10;
    cfg.cap_refresh = Duration::from_millis(200);
    let ts = TupleSpace::new(Arc::clone(&agent), cfg).await.expect("ts");

    // Saturate to the watermark; the 11th put must raise.
    for i in 0..10u32 {
        ts.put("s", Bytes::from(format!("{i}"))).await.expect("put");
    }
    let r = ts.put("s", Bytes::from_static(b"over")).await;
    assert!(matches!(r, Err(TupleError::Backpressure { .. })));
    // Item 4 PR 5: the refusal is counted at the primary and reported beside the admitted and the
    // taken — a visible outcome, not a silence — and the count is cumulative.
    let adm = ts.admission(Some("s")).expect("the primary reports admission");
    let s = adm.iter().find(|a| a.stage.as_ref() == "s").expect("stage s");
    assert_eq!((s.admitted, s.rejected, s.taken, s.high_watermark), (10, 1, 0, 10));
    let _ = ts.put("s", Bytes::from_static(b"over-again")).await;
    let s = ts.admission(Some("s")).unwrap().into_iter().find(|a| a.stage.as_ref() == "s").unwrap();
    assert_eq!(s.rejected, 2, "cumulative");

    // Pheromone appears within one metrics cadence.
    let node = agent.node_id().to_string();
    let pkey = format!("sys/tuple/{node}/bp/pressure/s");
    for _ in 0..50 {
        if agent.kv().get(&pkey).is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(agent.kv().get(&pkey).is_some(), "pressure pheromone never appeared");

    // Drain to 8 (above 70% of 10): pheromone must REMAIN (hysteresis band).
    for _ in 0..2 {
        let (id, _) = ts.take("s", Duration::from_secs(5)).await.expect("take");
        ts.ack(id).await.expect("ack");
    }
    tokio::time::sleep(Duration::from_millis(600)).await;
    assert!(
        agent.kv().get(&pkey).is_some(),
        "pheromone evaporated inside the hysteresis band"
    );

    // Drain below 7: pheromone must clear.
    for _ in 0..3 {
        let (id, _) = ts.take("s", Duration::from_secs(5)).await.expect("take");
        ts.ack(id).await.expect("ack");
    }
    for _ in 0..50 {
        if agent.kv().get(&pkey).is_none() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(
        agent.kv().get(&pkey).is_none(),
        "pheromone survived below the hysteresis floor"
    );

    ts.shutdown().await;
    agent.shutdown().await;
}

/// What a node publishes goes when its space stops, and what a life that was killed left goes when the next one starts, in any role: an
/// operator would read a primary, and its rivals, that are not there.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn what_an_earlier_life_published_is_gone() {
    let agent = start_agent(mycelium::test_util::alloc_port()).await;
    let base = format!("sys/tuple/{}/old/", agent.node_id());
    let left = ["role", "rivals/now", "pressure/s", "stage/s/depth"];
    let published = || agent.kv().scan_prefix(&base).len();
    for role in [TupleRole::Primary, TupleRole::Client] {
        for what in left {
            assert!(agent.kv().set(format!("{base}{what}"), Bytes::from_static(b"1")));
        }
        let mut cfg = TupleConfig::default();
        cfg.namespace = Arc::from("old");
        cfg.role = role;
        cfg.cap_refresh = Duration::from_millis(200);
        let ts = TupleSpace::new(Arc::clone(&agent), cfg).await.expect("ts");
        let stale = || left[1..].iter().filter(|what| agent.kv().get(&format!("{base}{what}")).is_some()).count();
        for _ in 0..200 {
            if stale() == 0 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert_eq!(stale(), 0, "{role:?}");
        if role == TupleRole::Primary {
            for _ in 0..100 {
                if published() > 0 {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            assert!(published() > 0);
        }
        ts.shutdown().await;
        assert_eq!(published(), 0, "{role:?}");
    }
    agent.shutdown().await;
}
