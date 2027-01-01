//! The community-microgrid worked example: one shared fact pool, no dispatcher.
//!
//! A neighbourhood energy co-op shares ONE fact pool, no dispatcher. The example shows the
//! blackboard's defining split end to end:
//!
//! - **Reading is unconditional + concurrent (`rd`)**: a forecaster and a tariff agent both observe
//!   every surplus fact — non-destructively, as many readers as you like.
//! - **Consuming a finite fact is competitive + exactly-once (`in`)**: two storage executors race to
//!   claim each surplus; exactly one charges against it, and every surplus is consumed exactly once.
//!
//! Run: `cargo run -p mycelium-blackboard --example microgrid`. Exits 0 on success.
//!
//! The `--8<--` section comments mark the regions the docs page `docs/examples/microgrid.md` quotes.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use mycelium::{GossipAgent, GossipConfig, NodeId};
use mycelium_blackboard::{Blackboard, BoardConfig, BoardRole, Claimed, Predicate};
use tokio::sync::Mutex;

const SURPLUS_FACTS: u64 = 12;

#[tokio::main]
async fn main() {
    let port = mycelium::test_util::alloc_port();
    let agent = Arc::new(GossipAgent::new(
        NodeId::new("127.0.0.1", port).unwrap(),
        {
            let mut cfg = GossipConfig::default();
            cfg.bind_port = port;
            cfg.cluster_name = Some(std::env::var("GOSSIP_CLUSTER_NAME").unwrap_or_else(|_| "microgrid".to_string()));
            cfg
        },
    ));
    agent.start().await.unwrap();
    let bb = Blackboard::new(
        Arc::clone(&agent),
        { let mut board = BoardConfig::default(); board.namespace = Arc::from("microgrid"); board.role = BoardRole::Primary; board },
    )
    .await
    .unwrap();

    // --8<-- [start:post]
    // ── The inverter posts finite surplus facts (gossiped to all readers). ──
    for i in 0..SURPLUS_FACTS {
        let attrs = BTreeMap::from([
            ("kind".to_string(), "surplus".to_string()),
            ("feeder".to_string(), "4".to_string()),
            ("kwh".to_string(), format!("{:.1}", 1.0 + i as f64 * 0.3)),
        ]);
        bb.post(attrs, Bytes::from(format!("surplus-{i}"))).await.unwrap();
    }
    println!("inverter: posted {SURPLUS_FACTS} surplus facts on feeder 4");
    // --8<-- [end:post]

    // --8<-- [start:read]
    // ── Non-destructive readers (rd): forecaster + tariff agent both see the pool. ──
    let surplus = Predicate::new().eq("kind", "surplus");
    let forecaster = bb.read(&surplus).await.unwrap().len();
    let tariff = bb.read(&surplus).await.unwrap().len();
    assert_eq!(forecaster, SURPLUS_FACTS as usize);
    assert_eq!(tariff, SURPLUS_FACTS as usize);
    println!("forecaster: sees {forecaster} surplus facts (shared, non-destructive)");
    println!("tariff agent: sees {tariff} surplus facts (same facts, concurrently)");
    // --8<-- [end:read]

    // --8<-- [start:claim]
    // ── Two storage executors compete (in): each surplus claimed by exactly one. ──
    let claimed_ids: Arc<Mutex<Vec<mycelium_blackboard::ItemId>>> = Arc::new(Mutex::new(Vec::new()));
    let mut handles = Vec::new();
    for name in ["community-battery", "ev-charger"] {
        let (bb2, ids, pred) = (Arc::clone(&bb), Arc::clone(&claimed_ids), surplus.clone());
        handles.push(tokio::spawn(async move {
            let mut mine = 0u64;
            let mut empties = 0;
            loop {
                match bb2.claim(&pred).await.unwrap() {
                    // --8<-- [end:claim]
                    // --8<-- [start:ack]
                    Some(Claimed { claim, fact }) => {
                        // ... charge against the finite surplus ...
                        ids.lock().await.push(fact.id);
                        bb2.ack(claim).await.unwrap(); // consumed exactly once
                        mine += 1;
                        empties = 0;
                    }
                    // --8<-- [end:ack]
                    // --8<-- [start:drain]
                    None => {
                        empties += 1;
                        if empties >= 3 {
                            break; // pool drained
                        }
                        tokio::time::sleep(Duration::from_millis(20)).await;
                    }
                    // --8<-- [end:drain]
                }
            }
            println!("executor {name}: charged from {mine} surplus facts");
            mine
        }));
    }

    let mut total = 0u64;
    for h in handles {
        total += h.await.unwrap();
    }

    // --8<-- [start:verify]
    // ── Verify the exactly-once invariant. ──
    let mut ids = Arc::try_unwrap(claimed_ids).unwrap().into_inner();
    ids.sort_unstable();
    let unique = {
        let mut u = ids.clone();
        u.dedup();
        u.len()
    };
    assert_eq!(total, SURPLUS_FACTS, "every surplus fact is consumed");
    assert_eq!(unique, ids.len(), "no surplus fact is claimed twice");
    assert_eq!(ids.len(), SURPLUS_FACTS as usize, "exactly the posted facts, once each");
    // --8<-- [end:verify]

    println!(
        "microgrid: all {total} surplus facts consumed exactly once (rd shared, in competitive)"
    );

    bb.shutdown().await;
    agent.shutdown().await;
}
