//! `POST /gateway/kv/quorum` answers as soon as it can: at the `min_acks`-th peer that holds the write on disk, or once it is plain that so many
//! cannot, and not when the last peer has spoken.

use crate::test_util::{alloc_port, memory, peered, refusing_port};
use crate::{GossipAgent, GossipConfig, NodeId};
use serde_json::{json, Value};
use std::time::{Duration, Instant};

/// Far more than an answer takes, and far less than [`WAIT`].
const SOON: Duration = Duration::from_secs(20);
/// The `timeout_secs` of a request that is to be answered before it.
const WAIT: u64 = 60;

async fn node(persists: bool, hub: Option<&GossipAgent>) -> (GossipAgent, u16) {
    let (port, http) = (alloc_port(), alloc_port());
    let mut cfg = GossipConfig::default();
    cfg.bind_port = port;
    cfg.http_port = Some(http);
    cfg.health_check_max_jitter_ms = 50;
    cfg.persistence = persists.then(memory);
    cfg.bootstrap_peers = hub.iter().map(|h| h.node_id().clone()).collect();
    let agent = GossipAgent::new(NodeId::new("127.0.0.1", port).unwrap(), cfg);
    agent.start().await.unwrap();
    for _ in 0..1_000 {
        if hub.is_none_or(|h| peered(h, &agent)) { break; }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(hub.is_none_or(|h| peered(h, &agent)), "the nodes find each other");
    (agent, http)
}

async fn write(http: u16, min_acks: usize, timeout_secs: u64) -> (Value, Duration) {
    let begun = Instant::now();
    let body = json!({"key": format!("app/{min_acks}/{timeout_secs}"), "value_b64": "dg==", "min_acks": min_acks, "timeout_secs": timeout_secs});
    let client = reqwest::Client::new();
    let answer = client.post(format!("http://127.0.0.1:{http}/gateway/kv/quorum")).json(&body).send().await.unwrap();
    assert_eq!(answer.status(), 200);
    (answer.json().await.unwrap(), begun.elapsed())
}

/// Four peers are listed: two that keep a log, one without `[persistence]`, and one that is dead.
#[tokio::test(flavor = "multi_thread")]
async fn a_write_with_min_acks_is_answered_when_so_many_hold_it_or_cannot() {
    let (a, http) = node(false, None).await;
    let (b, _) = node(true, Some(&a)).await;
    let (c, _) = node(true, Some(&a)).await;
    let (bare, _) = node(false, Some(&a)).await;
    // Listed for the length of the test: a list forgets who is silent only after minutes.
    let dead = NodeId::new("127.0.0.1", refusing_port()).unwrap();
    a.task_ctx.peers.pin().insert(dead, mycelium_core::sim_seam::mono_instant());

    for n in [1, 2] {
        let (said, took) = write(http, n, WAIT).await;
        assert_eq!((&said["ok"], said["acks_received"].as_u64().unwrap() >= n as u64), (&json!(true), true), "{said}");
        assert!(took < SOON, "{n} of 2 hold it, and the dead one is not waited for: {took:?}");
    }

    // Four of four: the one without [persistence] never can.
    let mut questions = bare.mesh().signal_rx(crate::agent::replica_sync::RPC_KIND);
    let (said, took) = write(http, 4, WAIT).await;
    assert_eq!((&said["ok"], &said["error"]), (&json!(false), &json!("too_few_replicas")), "{said}");
    assert_eq!((&said["application"], &said["peers_without_persistence"]), (&json!("applied"), &json!(1)), "{said}");
    assert!(took < SOON, "{took:?}");
    let mut asked = 0;
    while questions.try_recv().is_ok() { asked += 1; }
    // Twice, if the first question overtook the write: then it was answered `NotHeld`, and asked again.
    assert!((1..=2).contains(&asked), "a peer that has no log is asked once, not at every round: {asked} times");

    assert!(said["detail"].as_str().unwrap().starts_with("the write stands at this node"), "{said}");

    // Three of four: the dead one might yet come back, so only the time decides.
    let (said, took) = write(http, 3, 3).await;
    assert_eq!((&said["ok"], &said["error"], &said["acks_received"]), (&json!(false), &json!("timeout"), &json!(2)), "{said}");
    assert_eq!((&said["unknown_peers"], &said["peers_without_persistence"]), (&json!(2), &json!(1)), "{said}");
    assert!(took >= Duration::from_secs(3), "{took:?}");

    // A log that has failed may be mended: that peer is unknown, and not one of those that have none.
    c.task_ctx.wal.get().unwrap().poison_for_test("the disk is gone").await.unwrap();
    let (said, _) = write(http, 2, 4).await;
    assert_eq!((&said["error"], &said["acks_received"]), (&json!("timeout"), &json!(1)), "{said}");
    assert_eq!((&said["unknown_peers"], &said["peers_without_persistence"]), (&json!(3), &json!(1)), "{said}");

    // None asked for: a local write, answered without a question to anybody.
    while questions.try_recv().is_ok() {}
    let (said, _) = write(http, 0, WAIT).await;
    assert_eq!(said, json!({"ok": true, "acks_received": 0, "application": "applied"}));
    assert!(questions.try_recv().is_err(), "nobody is asked");

    for agent in [a, b, c, bare] { agent.shutdown().await; }
}

/// **A write that finds a newer value at its key is not `ok`, at any `min_acks`, and nobody is asked.** The peer has not heard of the newer value, so it
/// would say that it holds this one. Seen failing first: `{"ok": true, "acks_received": 1, "application": "superseded"}`.
#[tokio::test(flavor = "multi_thread")]
async fn a_write_that_finds_a_newer_value_is_not_ok() {
    let (a, http) = node(false, None).await;
    let (b, _) = node(true, Some(&a)).await;
    let mut questions = b.mesh().signal_rx(crate::agent::replica_sync::RPC_KIND);
    for min_acks in [0, 1, 9] {
        // Written by a node whose clock is a minute ahead of every stamp this one has seen.
        let ahead = crate::hlc::pack(a.task_ctx.hlc.decision_now_ms() + 60_000, 0);
        let key = format!("app/{min_acks}/{WAIT}");
        let newer = mycelium_core::framing::make_gossip_update_stamped(b.node_id(), 1, key.as_str().into(), bytes::Bytes::from_static(b"newer"), false, ahead);
        crate::store::apply_and_notify(&a.task_ctx.kv_state, &newer);
        let (said, took) = write(http, min_acks, WAIT).await;
        assert_eq!((&said["ok"], &said["error"], &said["application"], &said["acks_received"]), (&json!(false), &json!("superseded"), &json!("superseded"), &json!(0)), "{said}");
        assert!(said["detail"].as_str().unwrap().starts_with("a newer value stands at the key"), "{said}");
        assert!(took < SOON, "{took:?}");
        assert_eq!(a.kv().get(&key).as_deref(), Some(&b"newer"[..]));
    }
    assert!(questions.try_recv().is_err(), "nobody is asked");
    a.shutdown().await;
    b.shutdown().await;
}

/// More than the fleet has. A node that has just started knows nobody yet, so the first look does not decide.
#[tokio::test(flavor = "multi_thread")]
async fn more_acks_than_there_are_peers_is_said_after_a_second() {
    let (a, http) = node(false, None).await;
    let (said, took) = write(http, 1, WAIT).await;
    assert_eq!((&said["error"], &said["acks_received"]), (&json!("too_few_replicas"), &json!(0)), "{said}");
    assert!((Duration::from_secs(1)..SOON).contains(&took), "{took:?}");
    assert!(a.kv().get("app/1/60").is_some(), "the write stands");

    let late = async {
        tokio::time::sleep(Duration::from_millis(200)).await;
        node(true, Some(&a)).await
    };
    let ((b, _), held) = tokio::join!(late, async {
        // As a caller does that is told so: again, until the peer is there.
        for _ in 0..30 {
            let (said, _) = write(http, 1, WAIT).await;
            if said["ok"] == json!(true) { return true; }
        }
        false
    });
    assert!(held, "a peer that comes is asked");
    a.shutdown().await;
    b.shutdown().await;
}
