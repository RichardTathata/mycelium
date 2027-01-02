//! A proposer whose clock does not agree with its electorate's (`ConsensusResult::ClockApart`): it proposes nothing of its own, and the others are not held up
//! by it. Each node has a thread and a clock of its own.

use super::far_ahead_tests::{config, within, Node};
use super::overlay_consistent::{ConsistencyError, LeaderTerm};
use crate::test_util::alloc_port;
use std::sync::Arc;
use std::time::{Duration, Instant};

const MINUTE: i64 = 60_000;

async fn fleet(n: usize) -> (Vec<Node>, Vec<crate::ConsensusListenerHandle>) {
    let ports: Vec<u16> = (0..n).map(|_| alloc_port()).collect();
    let (mut nodes, mut listeners) = (Vec::new(), Vec::new());
    for i in 0..n {
        let node = Node::start(config(ports[i], &ports[..i], None), 0).await;
        listeners.push(node.on(|a| a.consensus().start_consensus_listener(crate::ConsensusConfig::default())).await);
        nodes.push(node);
    }
    assert!(within!(20, nodes.iter().all(|x| x.a.peers().len() == n - 1)).is_some(), "the nodes meet");
    (nodes, listeners)
}

async fn lock(n: &Node, name: &'static str, secs: u64) -> Result<crate::LockGuard, ConsistencyError> {
    let a = Arc::clone(&n.a);
    n.rt.spawn(async move { a.consensus().distributed_lock(name, Duration::from_secs(secs)).await }).await.unwrap()
}

fn apart<T>(r: &Result<T, ConsistencyError>) -> Option<&str> {
    match r { Err(ConsistencyError::ClockApart { detail }) => Some(detail), _ => None }
}

async fn stop(nodes: Vec<Node>) {
    for n in nodes.into_iter().rev() { n.stopped().await; }
}

/// **A node whose clock is a year ahead, or twenty minutes behind, gets no lock, and is told so; another node gets it, and never do two hold it.** From a clock that
/// is behind a 30 s lock has ended for everybody else when it is granted. With the clock right again the one that was ahead still draws tokens from
/// then, and is told to restart. Seen failing first: ahead, nobody got the lock for the 26 s it was watched.
#[tokio::test]
async fn a_node_with_a_wrong_clock_gets_no_lock_and_another_does() {
    for off in [366 * 24 * 60 * MINUTE, -20 * MINUTE] {
        let (nodes, _listening) = fleet(3).await;
        nodes[0].clock(off).await;
        let wrong = lock(&nodes[0], "l", 30).await;
        let right = lock(&nodes[1], "l", 30).await;
        let also = lock(&nodes[0], "l", 30).await;
        nodes[0].clock(0).await;
        let after = lock(&nodes[0], "other", 5).await;
        let granted = right.is_ok();
        stop(nodes).await;
        assert!(apart(&wrong).is_some_and(|d| d.contains(if off > 0 { "ahead of" } else { "behind" })), "{off}: {:?}", wrong.err());
        assert!(granted && also.is_err(), "{off}: one holder, and it is the other node: {:?} {:?}", right.err(), also.err());
        if off > 0 { assert!(apart(&after).is_some_and(|d| d.contains("restart")), "{:?}", after.err()); } else { assert!(after.is_ok(), "{:?}", after.err()); }
    }
}

/// **Of two nodes whose clocks differ neither gets a lock**: each needs the other, and nobody can tell which of them is wrong. Each waits for phase 1's whole time,
/// for the one answer that disagrees does not rule out another that agrees, and no ballot more. Once the clocks agree both go on, without a restart.
#[tokio::test]
async fn of_two_nodes_whose_clocks_differ_neither_gets_a_lock() {
    let (nodes, _listening) = fleet(2).await;
    nodes[0].clock(-20 * MINUTE).await;
    let began = Instant::now();
    let each = [lock(&nodes[0], "l", 30).await, lock(&nodes[1], "l", 30).await];
    let took = began.elapsed();
    let named = [1, 0].map(|i: usize| nodes[i].a.node_id().to_string());
    nodes[0].clock(0).await;
    let began = Instant::now();
    let after = lock(&nodes[1], "l", 1).await;
    let freed = began.elapsed();
    let other = lock(&nodes[0], "m", 1).await;
    println!("FIGURES of two nodes, the clocks agree again: {freed:?}");
    stop(nodes).await;
    for (r, name) in each.iter().zip(&named) { assert!(apart(r).is_some_and(|d| d.contains(name.as_str()) && d.contains("must be set right")), "{:?}", r.as_ref().err()); }
    assert!(freed < Duration::from_secs(2) && other.is_ok(), "without a restart: {freed:?} {:?}", other.err());
    assert!(each.iter().all(|r| apart(r).is_some()), "{:?}", each.each_ref().map(|r| r.as_ref().err()));
    assert!(took < Duration::from_secs(13), "{took:?}");
    assert!(after.is_ok(), "{:?}", after.err());
}

/// **With two others that agree with each other it is told at once**: they are a quorum without it. The same for a proposal to several groups.
#[tokio::test]
async fn a_wrong_clock_is_told_at_once_where_a_quorum_disagrees() {
    let (nodes, _listening) = fleet(3).await;
    for n in &nodes { n.on(|a| a.mesh().join_group("g")).await; }
    assert!(within!(20, nodes.iter().all(|n| n.a.mesh().group_members("g").len() == 3)).is_some());
    nodes[0].clock(-20 * MINUTE).await;
    let began = Instant::now();
    let wrong = lock(&nodes[0], "l", 30).await;
    let took = began.elapsed();
    let across = |n: &Node| {
        let a = Arc::clone(&n.a);
        n.rt.spawn(async move {
            let groups = vec![crate::GroupQuorum { group: "g".into(), quorum: 0.5, veto: false }];
            a.consensus().cross_group_propose("x", bytes::Bytes::from_static(b"v"), groups, crate::ConsensusConfig::default()).await
        })
    };
    let (wrong_across, right_across) = (across(&nodes[0]).await.unwrap(), across(&nodes[1]).await.unwrap());
    stop(nodes).await;
    assert!(apart(&wrong).is_some() && took < Duration::from_secs(2), "{took:?} {:?}", wrong.err());
    assert!(matches!(wrong_across, crate::ConsensusResult::ClockApart { .. }), "{wrong_across:?}");
    assert!(matches!(right_across, crate::ConsensusResult::Committed { .. }), "{right_across:?}");
}

/// **One acceptor with a wrong clock holds up nobody**, also when it always answers before the good one: phase 1 then hears the good one too.
#[tokio::test]
async fn one_acceptor_with_a_wrong_clock_stops_no_healthy_proposer() {
    let (nodes, _listening) = fleet(3).await;
    nodes[1].clock(20 * MINUTE).await;
    let mut took = Vec::new();
    for name in ["a", "b", "c", "d", "e"] {
        // The good acceptor is busy for a while, so the other one's answer is the first.
        nodes[2].rt.spawn(async { std::thread::sleep(Duration::from_millis(300)) });
        tokio::time::sleep(Duration::from_millis(50)).await;
        let began = Instant::now();
        let held = lock(&nodes[0], name, 30).await;
        took.push((held.is_ok(), began.elapsed()));
    }
    println!("FIGURES with the wrong one first: {took:?}");
    stop(nodes).await;
    assert!(took.iter().all(|(held, t)| *held && *t < Duration::from_secs(3)), "{took:?}");
}

/// **A leader whose clock goes wrong cannot renew, and its earlier lease goes on to its end**; then another node is elected.
#[tokio::test]
async fn a_renewal_from_a_wrong_clock_is_refused_and_the_old_lease_stands() {
    let (nodes, _listening) = fleet(3).await;
    for n in &nodes { n.on(|a| a.mesh().join_group("g")).await; }
    assert!(within!(20, nodes.iter().all(|n| n.a.mesh().group_members("g").len() == 3)).is_some());
    let elect = |n: &Node| { let a = Arc::clone(&n.a); n.rt.spawn(async move { a.consensus().elect_leader_with("g", LeaderTerm::Lease(Duration::from_secs(8))).await }) };
    let first = elect(&nodes[0]).await.unwrap().map(|l| l.leader);
    nodes[0].clock(20 * MINUTE).await;
    let renewed = elect(&nodes[0]).await.unwrap();
    let meanwhile = elect(&nodes[1]).await.unwrap().map(|l| l.leader);
    let next = within!(30, elect(&nodes[1]).await.unwrap().is_ok_and(|l| l.leader == *nodes[1].a.node_id()));
    let me = nodes[0].a.node_id().clone();
    stop(nodes).await;
    assert_eq!(first.unwrap(), me);
    assert!(renewed.is_err(), "renewed by a wrong clock: {renewed:?}");
    assert_eq!(meanwhile.unwrap(), me, "the old lease stands");
    assert!(next.is_some(), "and ends");
}

/// The two others stand still from here on, and answer `n`'s call when its lease of 1 s has run out.
fn frozen(nodes: &[Node]) {
    for n in &nodes[1..] {
        let (stands, still) = std::sync::mpsc::channel();
        n.rt.spawn(async move { let _ = stands.send(()); std::thread::sleep(Duration::from_millis(2_500)) });
        still.recv().expect("it stands still");
    }
}

/// **Who wins after the lease has run out is told that, and the slot is free, for a clock that is behind as soon as it has heard of it**: by a clock two minutes behind too, where the lease has not ended. A lock, a lock that is waited
/// for, and a leadership. Another's lock is `Superseded` as before. Seen failing first: `Superseded`, though nobody else had asked, and then the other waited.
#[tokio::test]
async fn a_lease_that_ran_out_before_the_answer_is_told_so_and_frees_the_slot() {
    let (nodes, _listening) = fleet(3).await;
    for n in &nodes { n.on(|a| a.mesh().join_group("g")).await; }
    let met = within!(20, nodes.iter().all(|n| n.a.mesh().group_members("g").len() == 3)).is_some();
    nodes[1].clock(-2 * MINUTE).await;
    frozen(&nodes);
    let late = lock(&nodes[0], "l", 1).await;
    // By its clock the lease that was given back still runs, so it waits until it has heard that it was.
    let (mut next, mut asked, began) = (lock(&nodes[1], "l", 30).await, 1, Instant::now());
    while matches!(next, Err(ConsistencyError::Superseded)) && began.elapsed() < Duration::from_secs(5) {
        tokio::time::sleep(Duration::from_millis(20)).await;
        (next, asked) = (lock(&nodes[1], "l", 30).await, asked + 1);
    }
    println!("FIGURES the slot is free for a clock that is behind after {asked} tries, {:?}", began.elapsed());
    // Another's lock, held by a node whose clock is right: one of node 1's, two minutes behind, would be over for the others.
    let held = lock(&nodes[2], "m", 30).await;
    let taken = lock(&nodes[0], "m", 1).await;
    frozen(&nodes);
    let a = Arc::clone(&nodes[0].a);
    let waited = nodes[0].rt.spawn(async move { a.consensus().locks().lock("w", Duration::from_secs(1), Duration::from_secs(20)).await.map(|_| ()) }).await.unwrap();
    frozen(&nodes);
    let a = Arc::clone(&nodes[0].a);
    let leader = nodes[0].rt.spawn(async move { a.consensus().elect_leader_with("g", LeaderTerm::Lease(Duration::from_secs(1))).await.map(|l| l.leader) }).await.unwrap();
    let (late, next, held, taken) = (late.map(|_| ()), next.map(|_| ()), held.map(|_| ()), taken.map(|_| ()));
    stop(nodes).await;
    assert!(met);
    assert!(matches!(late, Err(ConsistencyError::ExpiredBeforeGrant)), "{late:?}");
    assert!(next.is_ok(), "nobody holds it: {next:?}");
    assert!(held.is_ok(), "{held:?}");
    assert!(matches!(taken, Err(ConsistencyError::Superseded)), "{taken:?}");
    assert!(waited.is_ok(), "it tries again: {waited:?}");
    assert!(matches!(leader, Err(ConsistencyError::ExpiredBeforeGrant)), "{leader:?}");
}

/// **Only a decision of one's own whose lease has run out is "won too late"**: one that still holds is not, and is not released by the question; nor is one that was released.
#[tokio::test]
async fn a_lease_that_still_holds_or_was_released_is_not_won_too_late() {
    let (nodes, _listening) = fleet(1).await;
    let n = &nodes[0];
    n.on(|a| a.mesh().join_group("g")).await;
    let a = Arc::clone(&n.a);
    let (held, still, released, after) = n.rt.spawn(async move {
        let me = bytes::Bytes::from(a.node_id().to_string().into_bytes());
        let late = || crate::consensus::won_too_late(&a.task_ctx, "leader/g", &me);
        a.consensus().elect_leader_with("g", LeaderTerm::Lease(Duration::from_secs(60))).await.unwrap();
        let held = late();
        let still = crate::consensus::live_decision(&a.task_ctx.kv_state, "leader/g").is_some();
        let released = a.consensus().release_leadership("g").await;
        (held, still, released, late())
    }).await.unwrap();
    stop(nodes).await;
    assert!(!held && still, "asking changed it: {held} {still}");
    assert!(released && !after, "{released} {after}");
}

/// The same at the gateway's two doors: **409 `expired_before_grant`**. Seen failing first: `superseded`.
#[cfg(feature = "gateway")]
#[tokio::test]
async fn the_gateway_says_that_a_lease_ran_out_before_the_answer() {
    let ports: Vec<u16> = (0..4).map(|_| alloc_port()).collect();
    let (mut nodes, mut listeners) = (Vec::new(), Vec::new());
    for i in 0..3 {
        let mut cfg = config(ports[i], &ports[..i], None);
        if i == 0 { cfg.http_port = Some(ports[3]); cfg.gateway_auth_token = Some("t".into()); }
        let node = Node::start(cfg, 0).await;
        listeners.push(node.on(|a| a.consensus().start_consensus_listener(crate::ConsensusConfig::default())).await);
        node.on(|a| a.mesh().join_group("g")).await;
        nodes.push(node);
    }
    let met = within!(20, nodes.iter().all(|n| n.a.peers().len() == 2 && n.a.mesh().group_members("g").len() == 3)).is_some();
    // Nobody is slow: a leader for 1 s is one. Seen failing first: the route waited a whole second before it looked, and no such lease was ever granted.
    let brief = reqwest::Client::new().post(format!("http://127.0.0.1:{}/gateway/overlay/elect", ports[3])).header("authorization", "Bearer t")
        .json(&serde_json::json!({"group": "g", "ttl_secs": 1})).send().await.unwrap();
    let brief = (brief.status().as_u16(), brief.json::<serde_json::Value>().await.unwrap());
    let mut said = Vec::new();
    for (path, body) in [("lock/acquire", serde_json::json!({"name": "l", "ttl_secs": 1})), ("elect", serde_json::json!({"group": "g", "ttl_secs": 1}))] {
        frozen(&nodes);
        let r = reqwest::Client::new().post(format!("http://127.0.0.1:{}/gateway/overlay/{path}", ports[3])).header("authorization", "Bearer t").json(&body).send().await.unwrap();
        said.push((r.status().as_u16(), r.json::<serde_json::Value>().await.unwrap()));
    }
    stop(nodes).await;
    assert!(met);
    assert_eq!((brief.0, brief.1["basis"].as_str()), (200, Some("decided")), "{brief:?}");
    for (status, body) in &said {
        assert_eq!((*status, body["error"].as_str()), (409, Some("expired_before_grant")), "{said:?}");
        assert!(body["detail"].as_str().is_some_and(|d| d.contains("longer lease")), "{body}");
    }
}

/// **An electorate is founded also with one member whose clock is wrong**, for it takes every member; and a value that another node proposed goes on through such a
/// node. Then no lease is decided in it by that member, and by the others one is.
#[cfg(feature = "tls")]
#[tokio::test]
async fn an_electorate_is_founded_with_one_wrong_clock() {
    let dir = std::env::temp_dir().join(format!("lease-clock-{}", alloc_port()));
    let ports: Vec<u16> = (0..3).map(|_| alloc_port()).collect();
    let (mut nodes, mut listeners) = (Vec::new(), Vec::new());
    for i in 0..3 {
        let mut cfg = config(ports[i], &ports[..i], Some(dir.join(format!("data-{i}"))));
        let mut tls = crate::TlsConfig::default();
        tls.auto_cert_dir = dir.join("certs");
        cfg.tls = Some(tls);
        let node = Node::start(cfg, 0).await;
        listeners.push(node.on(|a| a.consensus().start_consensus_listener(crate::ConsensusConfig::default())).await);
        nodes.push(node);
    }
    for n in &nodes { n.on(|a| a.mesh().join_group("g")).await; }
    let met = within!(30, nodes.iter().all(|n| n.a.peers().len() == 2 && n.a.mesh().group_members("g").len() == 3)).is_some();
    // Behind by more than the bound, and less than the rule on stamps allows, so that it still takes what the others write.
    nodes[0].clock(-7 * MINUTE).await;
    let a = Arc::clone(&nodes[1].a);
    let founded = nodes[1].rt.spawn(async move { a.declare_electorate("g", false).await.map(|d| d.epoch).map_err(|e| e.to_string()) }).await.unwrap();
    let elect = |n: &Node| { let a = Arc::clone(&n.a); n.rt.spawn(async move { a.consensus().elect_leader_with("g", LeaderTerm::Lease(Duration::from_secs(30))).await.map(|l| l.leader) }) };
    let knows = within!(20, { let a = Arc::clone(&nodes[0].a); nodes[0].rt.spawn(async move { crate::agent::electorate::engine(&a.task_ctx).electorate_view("g").is_some() }).await.unwrap() }).is_some();
    let by_the_wrong_one = elect(&nodes[0]).await.unwrap();
    let by_another = elect(&nodes[1]).await.unwrap();
    let other = nodes[1].a.node_id().clone();
    stop(nodes).await;
    let _ = std::fs::remove_dir_all(&dir);
    assert!(met && knows, "setup: {met} {knows}");
    assert_eq!(founded, Ok(1), "all three, the one with the wrong clock among them");
    assert!(apart(&by_the_wrong_one).is_some(), "{by_the_wrong_one:?}");
    assert_eq!(by_another.ok(), Some(other));
}
