//! The code on the pages of `docs/develop/` that no example carries. `scripts/sync-snippets.py` copies each marked
//! region onto its page, and these tests run it. The nodes here are made and never started: each call acts on the
//! node's own store and its own handlers, so nothing crosses a network.

use std::time::Duration;

use bytes::Bytes;
use mycelium::{
    CapConstraint, CapFilter, CapValue, Capability, GossipAgent, GossipConfig, NodeId, RpcError, SchemaPublishResult, SignalScope,
};

fn node() -> GossipAgent {
    GossipAgent::new(NodeId::new("127.0.0.1", 7946).unwrap(), GossipConfig::default())
}

#[tokio::test]
async fn shared_state_is_written_read_scanned_and_deleted() {
    let agent = node();
    // ANCHOR: write-and-read
    let kv = agent.kv();

    // Write. This node has the value at once; its peers get it by gossip.
    let queued = kv.set("pantry/north/shelves", Bytes::from_static(b"12"));
    assert!(queued, "the write is queued for the peers");

    // Read from this node's own copy. No message is sent.
    assert_eq!(kv.get("pantry/north/shelves").as_deref(), Some(&b"12"[..]));

    // Read every live key under a prefix.
    let _ = kv.set("pantry/south/shelves", Bytes::from_static(b"7"));
    assert_eq!(kv.scan_prefix("pantry/").len(), 2);

    // Delete. Every node that hears of it drops the value too.
    let _ = kv.delete("pantry/south/shelves");
    assert!(kv.get("pantry/south/shelves").is_none());
    // ANCHOR_END: write-and-read
}

#[tokio::test]
async fn a_watch_sees_a_change() {
    let agent = node();
    let kv = agent.kv();
    // ANCHOR: watch
    let mut shelves = kv.subscribe("pantry/north/shelves");   // one key: the receiver holds its value
    let mut pantries = kv.subscribe_prefix("pantry/");        // a prefix: the receiver holds a count of changes
    assert!(shelves.borrow().is_none(), "nothing is written yet");

    let _ = kv.set("pantry/north/shelves", Bytes::from_static(b"11"));

    shelves.changed().await.expect("the node is running");
    assert_eq!(shelves.borrow_and_update().as_deref(), Some(&b"11"[..]));
    pantries.changed().await.expect("the node is running");
    assert_eq!(kv.scan_prefix("pantry/").len(), 1);           // read again: the watch says that, not what
    // ANCHOR_END: watch
}

#[tokio::test]
async fn a_signal_reaches_the_members_of_its_group() {
    let agent = node();
    // ANCHOR: group-signal
    const SURPLUS: &str = "coop/surplus";   // your own kind: put a name of yours before the slash

    let mesh = agent.mesh();
    let mut surplus = mesh.signal_rx(SURPLUS);   // listen first: nothing is kept for a late listener
    mesh.join_group("drivers");                  // this node now acts on signals for the drivers

    let _ = mesh.emit(SURPLUS, SignalScope::Group("drivers".into()), Bytes::from_static(b"6 crates"));
    let _ = mesh.emit(SURPLUS, SignalScope::Group("cooks".into()), Bytes::from_static(b"2 crates"));

    let heard = surplus.recv().await.expect("the channel is open");
    assert_eq!(&heard.payload[..], b"6 crates");
    assert!(surplus.try_recv().is_err(), "a signal for a group this node is not in is not delivered here");
    // ANCHOR_END: group-signal
}

#[tokio::test]
async fn a_suppressed_kind_is_dropped_and_still_counted() {
    let agent = node();
    let mesh = agent.mesh();
    let mut surplus = mesh.signal_rx("coop/surplus");
    // ANCHOR: suppress
    mesh.suppress("coop/surplus", Duration::from_secs(30));
    let _ = mesh.emit("coop/surplus", SignalScope::Cluster, Bytes::from_static(b"1 crate"));
    assert!(surplus.try_recv().is_err(), "dropped, and not kept for later");
    assert!(mesh.last_signal_age("coop/surplus").is_some(), "but the node knows that it came");

    mesh.unsuppress("coop/surplus");   // or wait for the time to pass
    // ANCHOR_END: suppress
    let _ = mesh.emit("coop/surplus", SignalScope::Cluster, Bytes::from_static(b"3 crates"));
    assert_eq!(&surplus.try_recv().expect("delivered again").payload[..], b"3 crates");
}

#[tokio::test]
async fn a_log_keeps_every_entry_in_order() {
    let agent = node();
    // ANCHOR: log
    let kv = agent.kv();
    let first = kv.append("garden/harvest", "3 kg beans");
    kv.append("garden/harvest", "5 kg potatoes");

    // Read what is there now, in order. The two bounds are stamps: from this one, up to but not with that one.
    let all = kv.scan_log("garden/harvest", 0, u64::MAX);
    assert_eq!(all.len(), 2);
    assert_eq!(all[0].hlc, first);

    // Or follow it: first what is there, then each new entry as it reaches this node.
    let mut live = kv.subscribe_log("garden/harvest", 0);
    assert_eq!(&live.recv().await.expect("open").value[..], b"3 kg beans");
    assert_eq!(&live.recv().await.expect("open").value[..], b"5 kg potatoes");
    kv.append("garden/harvest", "1 kg garlic");
    assert_eq!(&live.recv().await.expect("open").value[..], b"1 kg garlic");

    // Drop the entries before a stamp, on every node. Nothing else removes them.
    kv.compact_log("garden/harvest", all[1].hlc);
    assert_eq!(kv.scan_log("garden/harvest", 0, u64::MAX).len(), 2);
    // ANCHOR_END: log
}

#[tokio::test]
async fn a_schema_id_is_not_given_two_meanings() -> Result<(), Box<dyn std::error::Error>> {
    let agent = node();
    // ANCHOR: publish-schema
    let schemas = agent.schemas();
    let v1 = br#"{"type": "object", "required": ["crop", "kg"]}"#;
    assert_eq!(schemas.publish_schema("garden/harvest/v1", v1).await?, SchemaPublishResult::Published);
    assert_eq!(schemas.publish_schema("garden/harvest/v1", v1).await?, SchemaPublishResult::Unchanged);

    // Other content under the same id is not written. Publish it as v2 instead.
    let other = br#"{"type": "object", "required": ["crop", "grams"]}"#;
    match schemas.publish_schema("garden/harvest/v1", other).await? {
        SchemaPublishResult::Conflict { existing } => assert_eq!(&existing[..], &v1[..]),
        result => panic!("expected a conflict, got {result:?}"),
    }
    // ANCHOR_END: publish-schema

    // ANCHOR: use-schema
    let _reg = agent.capabilities().advertise_capability(
        Capability::new("garden", "weigh").with_schema_id("garden/harvest/v1"),
        Duration::from_secs(30),
    );
    let v1_only = CapFilter::new("garden", "weigh").with_schema("garden/harvest/v1");
    let v2_only = CapFilter::new("garden", "weigh").with_schema("garden/harvest/v2");
    // ANCHOR_END: use-schema
    tokio::time::timeout(Duration::from_secs(10), async {
        while agent.capabilities().resolve(&v1_only).is_empty() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await?;
    assert!(agent.capabilities().resolve(&v2_only).is_empty());
    Ok(())
}

#[tokio::test]
async fn a_directory_of_schemas_is_published() -> Result<(), Box<dyn std::error::Error>> {
    let agent = node();
    let dir = std::env::temp_dir().join(format!("mycelium-develop-pages-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("garden/harvest"))?;
    std::fs::write(dir.join("garden/harvest/v1.json"), r#"{"type": "object"}"#)?;
    // ANCHOR: seed-schemas
    // `garden/harvest/v1.json` in the directory becomes the id `garden/harvest/v1`.
    let mut refused = Vec::new();
    for (id, result) in agent.schemas().seed_schemas_from_dir(&dir).await {
        match result {
            Ok(SchemaPublishResult::Published | SchemaPublishResult::Unchanged) => {}
            Ok(other) => refused.push(format!("{id}: {other:?}")),   // a conflict: give it a new version
            Err(e) => refused.push(format!("{id}: {e}")),
        }
    }
    assert!(refused.is_empty(), "{refused:?}");
    // ANCHOR_END: seed-schemas
    assert!(agent.schemas().get_schema("garden/harvest/v1").is_some());
    std::fs::remove_dir_all(&dir)?;
    Ok(())
}

#[tokio::test]
async fn an_old_payload_is_moved_to_the_new_schema() -> Result<(), Box<dyn std::error::Error>> {
    let agent = node();
    // ANCHOR: migrate
    use mycelium::schema_evolution::{MigrationError, MigrationRule, SchemaMigration};

    // One node publishes the step from v1 to v2. It is data, not code, and it spreads like any other key.
    let _ = agent.publish_migration(&SchemaMigration {
        from: "garden/harvest/v1".into(),
        to: "garden/harvest/v2".into(),
        rules: vec![
            MigrationRule::Rename { from: "crop".into(), to: "plant".into() },
            MigrationRule::Default { path: "bed".into(), value: serde_json::json!("unknown") },
        ],
    });

    // A reader that wants v2 asks for the move, before it parses.
    let old = br#"{"crop": "beans", "kg": 3}"#;
    let new = agent.migrate_payload("garden/harvest/v1", "garden/harvest/v2", old)?;
    assert_eq!(new, serde_json::json!({"plant": "beans", "kg": 3, "bed": "unknown"}));

    // With no registered way from one to the other there is an error, and never a guess.
    let none = agent.migrate_payload("garden/harvest/v1", "garden/harvest/v9", old);
    assert!(matches!(none, Err(MigrationError::NoMigrationPath { .. })));
    // ANCHOR_END: migrate
    Ok(())
}

/// Wait until this node sees a provider: an offer is written by a task of its own.
async fn seen(agent: &GossipAgent, filter: &CapFilter) {
    tokio::time::timeout(Duration::from_secs(10), async {
        while agent.capabilities().resolve(filter).is_empty() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the offer is visible on the node that made it");
}

#[tokio::test]
async fn a_service_is_offered_found_and_called() -> Result<(), Box<dyn std::error::Error>> {
    let agent = node();
    // ANCHOR: serve
    // Listen before you offer, so that the first caller finds somebody at home.
    let mut requests = agent.service().rpc_rx("garden.weigh");
    let service = agent.service();
    tokio::spawn(async move {
        while let Some(request) = requests.recv().await {
            let crates: u32 = std::str::from_utf8(&request.payload()).ok().and_then(|s| s.parse().ok()).unwrap_or(0);
            service.rpc_respond(&request, format!("{} kg", crates * 12));
        }
    });

    // The offer. Keep the handle: when it is dropped, the offer is taken back.
    let _offer = agent.capabilities().advertise_capability(
        Capability::new("garden", "weigh").with("max_kg", CapValue::Integer(200)),
        Duration::from_secs(30),
    );
    // ANCHOR_END: serve
    let filter = CapFilter::new("garden", "weigh");
    seen(&agent, &filter).await;

    // ANCHOR: find-and-call
    // Who can weigh at least 100 kg? The answer comes from this node's own copy of the offers.
    let heavy = CapFilter::new("garden", "weigh").with("max_kg", CapConstraint::Gte(CapValue::Integer(100)));
    let (provider, _offer_seen) = agent.capabilities().resolve(&heavy).into_iter().next().ok_or("nobody offers it")?;

    let answer = agent.service().rpc_call(provider, "garden.weigh", "6", Duration::from_secs(5)).await;
    match answer {
        Ok(weight) => assert_eq!(&weight[..], b"72 kg"),
        Err(RpcError::NotSent) => return Err("nothing left this node, so nothing ran: try again".into()),
        Err(e) => return Err(format!("it may have run, or not: {e:?}").into()),
    }
    // ANCHOR_END: find-and-call

    // ANCHOR: ask-many
    let everyone = agent.capabilities().resolve(&filter).into_iter().map(|(id, _)| id).collect();
    let answers = agent.service().scatter_gather(everyone, "garden.weigh", "2", Duration::from_secs(5), 1).await?;
    assert_eq!(&answers[0].payload[..], b"24 kg");   // and answers[0].node_id says who sent it
    // ANCHOR_END: ask-many
    Ok(())
}

#[tokio::test]
async fn a_need_nobody_meets_is_visible() {
    let agent = node();
    // ANCHOR: demand
    let scales = CapFilter::new("garden", "weigh");
    let _need = agent.capabilities().declare_requirement(scales.clone(), Duration::from_secs(30));

    // Any node can look at the two sides: who needs it, and who has it.
    let mut demand = agent.capabilities().watch_demand(scales);
    let now = demand.wait_for(|d| !d.demanding_nodes.is_empty()).await.expect("the node is running").clone();
    assert!(now.providers.is_empty(), "one node needs scales, and nobody has any");
    // ANCHOR_END: demand
}

#[cfg(feature = "consensus")]
#[tokio::test]
async fn one_holder_works_under_a_lock() -> Result<(), Box<dyn std::error::Error>> {
    let agent = node();
    // ANCHOR: lock
    let locks = agent.consensus().locks();
    let lease = Duration::from_secs(30);      // the lock ends by itself after this time
    let patience = Duration::from_secs(10);   // how long to wait for it

    let token = locks.with_lock("van-3", lease, patience, |guard| {
        let token = guard.token;              // give this number to whatever the work writes to
        async move { token }
    })
    .await?;
    // ANCHOR_END: lock
    let next = locks.with_lock("van-3", lease, patience, |guard| {
        let token = guard.token;
        async move { token }
    })
    .await?;
    assert!(next > token, "each holder has a higher number than the one before");
    Ok(())
}

#[cfg(feature = "consensus")]
#[tokio::test]
async fn a_value_is_agreed() -> Result<(), Box<dyn std::error::Error>> {
    let agent = node();
    // ANCHOR: agree-value
    use mycelium::ConsistencyError;

    match agent.consensus().consistent_set("market/opening", Bytes::from_static(b"09:00")).await {
        Ok(()) => {}                                // this value was decided
        Err(ConsistencyError::Superseded) => {}     // another value was decided: read it
        Err(ConsistencyError::Timeout { .. }) => {} // nobody knows: it may still be decided. Read, then try again
        Err(other) => return Err(other.into()),     // nothing was decided, and the error says why
    }
    let opening = agent.consensus().consistent_get("market/opening");
    // ANCHOR_END: agree-value
    assert_eq!(opening.as_deref(), Some(&b"09:00"[..]));
    Ok(())
}
