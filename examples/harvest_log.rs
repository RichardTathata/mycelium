//! **The allotments' harvest log**: append, read in one order, follow, take turns, and change what an entry looks like.
//!
//! Three nodes: two plots that write down what they pick, and a pantry that reads it. What this program asserts:
//!
//!   1. Two plots write into one log, and every node reads the same entries in the same order.
//!   2. A reader that follows the log gets a new entry without asking for it.
//!   3. A group of readers shares one place in the log: when one stops, another goes on where it was.
//!   4. An entry in the old form is turned into the new one by a rule that somebody published, and where there is no
//!      rule the answer is an error. A node that knows a form refuses another under the same name.
//!   5. Every node can compare what should be there (two plots) with what is, and name the gap.
//!   6. Old entries can be dropped, on both nodes that still run.
//!
//! What it does not show:
//!
//!   * An entry that reaches a node late. A group does not go back for an entry that sorts before its place.
//!   * Who wrote an entry. Entries are not signed, and any member can write or delete one.
//!   * Two readers of one group at the same time. Both would get the same entries. Here one stops before the other starts.
//!   * Two forms published under one name at the same moment. Both may be accepted, and one of them wins.
//!   * A restart. Nothing is on disk, and the entries are gone when the last node stops.
//!
//! Run:  cargo run --example harvest_log

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use mycelium::schema_evolution::{MigrationError, MigrationRule, SchemaMigration};
use mycelium::{Capability, GossipAgent, GossipConfig, LogEntry, MeshManifest, NodeId, SchemaPublishResult, manifest_keys};
use serde_json::{Value, json};
use tokio::sync::mpsc::Receiver;

const LOG: &str = "allotments/harvest";
const GROUP: &str = "pantry";
const V1: &str = "riverside/harvest/v1";
const V2: &str = "riverside/harvest/v2";

#[path = "../tests/support/ports.rs"]
mod ports;

async fn node(port: u16, peer: Option<u16>) -> Arc<GossipAgent> {
    let mut cfg = GossipConfig::default();
    cfg.bind_port = port;
    cfg.bootstrap_peers = peer.map(|p| NodeId::new("127.0.0.1", p).unwrap()).into_iter().collect();
    let agent = Arc::new(GossipAgent::new(NodeId::new("127.0.0.1", port).unwrap(), cfg));
    agent.start().await.expect("the node starts");
    agent
}

/// Wait until `cond` holds; the program ends with `what` when it does not within 30 seconds.
async fn until(what: &str, mut cond: impl FnMut() -> bool) {
    for _ in 0..300 {
        if cond() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("not within 30 s: {what}");
}

/// One harvest in the first form: the crop is under `what`, and the weight is text.
fn picked(what: &str, kg: &str) -> Vec<u8> {
    serde_json::to_vec(&json!({ "form": V1, "what": what, "kg": kg })).unwrap()
}

/// The crop of an entry in the first form.
fn crop(e: &LogEntry) -> String {
    serde_json::from_slice::<Value>(&e.value).unwrap()["what"].as_str().unwrap().to_string()
}

fn crops(agent: &GossipAgent) -> Vec<String> {
    agent.kv().scan_log(LOG, 0, u64::MAX).iter().map(crop).collect()
}

async fn next(rx: &mut Receiver<LogEntry>) -> LogEntry {
    tokio::time::timeout(Duration::from_secs(30), rx.recv()).await.expect("an entry within 30 s").expect("the log is open")
}

#[tokio::main]
async fn main() {
    let first = ports::alloc_port();
    let pantry = node(first, None).await;
    let north = node(ports::alloc_port(), Some(first)).await;
    let south = node(ports::alloc_port(), Some(first)).await;
    let all = [&pantry, &north, &south];
    until("every node has met the others", || all.iter().all(|a| a.peers().len() >= 2)).await;
    println!("three nodes: the pantry, and the plots north and south");

    // ── 1. Two plots, one log ──
    // ANCHOR: append
    north.kv().append(LOG, picked("potatoes", "12"));
    south.kv().append(LOG, picked("beans", "3"));
    north.kv().append(LOG, picked("leeks", "5"));
    // ANCHOR_END: append
    until("three entries on every node", || all.iter().all(|a| crops(a).len() == 3)).await;
    // ANCHOR: one-order
    let order = crops(&pantry);
    assert_eq!(crops(&north), order, "the plot in the north reads the same order");
    assert_eq!(crops(&south), order, "and so does the plot in the south");
    // ANCHOR_END: one-order
    println!("1. every node reads the same {} entries in the same order", order.len());

    // ── 2. Follow it ──
    // ANCHOR: follow
    let from = pantry.kv().scan_log(LOG, 0, u64::MAX).last().unwrap().hlc + 1;
    let mut live = pantry.kv().subscribe_log(LOG, from);
    south.kv().append(LOG, picked("plums", "8"));
    assert_eq!(crop(&next(&mut live).await), "plums", "the new entry, and none of the earlier ones");
    // ANCHOR_END: follow
    drop(live);
    println!("2. the pantry follows the log and gets: plums");

    // ── 3. Take turns ──
    until("four entries on every node", || all.iter().all(|a| crops(a).len() == 4)).await;
    let order = crops(&pantry);
    // ANCHOR: first-reader
    let mut reader = pantry.kv().subscribe_log_group(LOG, GROUP).await;
    for expected in &order {
        assert_eq!(&crop(&next(&mut reader).await), expected);
    }
    drop(reader);
    // ANCHOR_END: first-reader
    // The group's place is an entry like any other, so the next reader's node has to hold it before it starts.
    let place = format!("clog/{LOG}/{GROUP}/cursor");
    let last = pantry.kv().scan_log(LOG, 0, u64::MAX).last().unwrap().hlc;
    until("the group's place on the other node", || {
        north.kv().get(&place).is_some_and(|p| p.starts_with(format!("{last:016x}").as_bytes()))
    })
    .await;
    south.kv().append(LOG, picked("apples", "20"));
    until("the fifth entry in the north", || crops(&north).len() == 5).await;
    // ANCHOR: second-reader
    let mut reader = north.kv().subscribe_log_group(LOG, GROUP).await;
    let entry = next(&mut reader).await;
    assert_eq!(crop(&entry), "apples", "the second reader goes on, and does not begin again");
    assert!(entry.hlc > last);
    // ANCHOR_END: second-reader
    assert!(tokio::time::timeout(Duration::from_secs(1), reader.recv()).await.is_err(), "and there is nothing more to read");
    drop(reader);
    println!("3. one reader took {} entries; the next, on another node, went on with: apples", order.len());

    // ── 4. A new form ──
    // ANCHOR: publish
    let schemas = north.schemas();
    let old = br#"{"type":"object","required":["what","kg"]}"#;
    let new = br#"{"type":"object","required":["crop","kg","plot"]}"#;
    assert!(matches!(schemas.publish_schema(V1, old).await, Ok(SchemaPublishResult::Published)));
    assert!(matches!(schemas.publish_schema(V2, new).await, Ok(SchemaPublishResult::Published)));
    assert!(matches!(schemas.publish_schema(V1, new).await, Ok(SchemaPublishResult::Conflict { .. })), "v1 stays what it was");
    // ANCHOR_END: publish
    // ANCHOR: rules
    let published = north.publish_migration(&SchemaMigration {
        from: V1.into(),
        to: V2.into(),
        rules: vec![
            MigrationRule::Rename { from: "what".into(), to: "crop".into() },
            MigrationRule::Coerce { path: "kg".into(), to_type: "number".into() },
            MigrationRule::Default { path: "plot".into(), value: json!("not noted") },
        ],
    });
    assert!(published);
    // ANCHOR_END: rules
    until("the rules on the pantry's node", || pantry.get_migration(V1, V2).is_some()).await;
    // ANCHOR: migrate
    let mut kg = HashMap::new();
    for e in pantry.kv().scan_log(LOG, 0, u64::MAX) {
        let harvest = pantry.migrate_payload(V1, V2, &e.value).expect("there is a rule for this step");
        assert_eq!(harvest["plot"], "not noted");
        kg.insert(harvest["crop"].as_str().unwrap().to_string(), harvest["kg"].as_u64().expect("the weight is a number now"));
    }
    // ANCHOR_END: migrate
    assert_eq!(kg.values().sum::<u64>(), 48, "{kg:?}");
    assert_eq!(kg["potatoes"], 12);
    // ANCHOR: no-rule
    let no_rule = pantry.migrate_payload("riverside/harvest/v0", V2, &picked("kale", "1"));
    assert!(matches!(no_rule, Err(MigrationError::NoMigrationPath { .. })), "an error, and not a guess");
    // ANCHOR_END: no-rule
    println!("4. five old entries read in the new form: {} kg in all; a form without a rule is refused", kg.values().sum::<u64>());

    // ── 5. What should be there ──
    // ANCHOR: manifest
    let plan = br#"
        [mesh]
        name = "riverside-allotments"
        version = "1.0.0"
        [[group]]
        name = "plots"
        min_agents = 2
        [[group.capability]]
        ns = "allotment"
        name = "plot"
    "#;
    assert!(pantry.kv().set(manifest_keys::CURRENT, plan.to_vec()));
    // ANCHOR_END: manifest
    let as_plot = || Capability::new("allotment", "plot");
    let _north_plot = north.capabilities().advertise_capability(as_plot(), Duration::from_secs(5));
    let _south_plot = south.capabilities().advertise_capability(as_plot(), Duration::from_secs(5));
    // ANCHOR: compare
    let missing = |at: &GossipAgent| {
        let plan = MeshManifest::from_toml_bytes(&at.kv().get(manifest_keys::CURRENT)?)?;
        Some(plan.check_status(at).total_deficit())
    };
    until("both plots seen from the north", || missing(&north) == Some(0)).await;
    south.shutdown_with_timeout(Duration::from_secs(5)).await;
    until("one plot missing, seen from the north", || missing(&north) == Some(1)).await;
    // ANCHOR_END: compare
    println!("5. the plan asks for two plots; the plot in the south stops, and the north sees that one is missing");

    // ── 6. Clear out ──
    // ANCHOR: compact
    let keep_from = pantry.kv().scan_log(LOG, 0, u64::MAX)[3].hlc;
    pantry.kv().compact_log(LOG, keep_from);
    until("two entries left on both nodes", || crops(&pantry).len() == 2 && crops(&north) == crops(&pantry)).await;
    // ANCHOR_END: compact
    println!("6. three old entries dropped, on both nodes; left: {}", crops(&north).join(", "));

    for a in [&north, &pantry] {
        a.shutdown_with_timeout(Duration::from_secs(5)).await;
    }
    println!("All assertions passed.");
}
