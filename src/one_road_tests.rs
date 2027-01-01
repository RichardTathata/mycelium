//! **A node's own call goes straight to its target, in the forwarding set or not** (#1194), and only to a target this node has reason to
//! know. What the tests count is calls answered, and connections opened.

use crate::restarted_peer_tests::{call, connected, doors, id, node, others, serve, until};
use crate::test_util::alloc_port;
use crate::{GossipAgent, NodeId};
use bytes::Bytes;
use mycelium_core::writer::{test_dial_key, TEST_CONNECT_PAUSE_FROM_MS, TEST_DIAL_TO};
use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const CALL: &str = "t.one-road";

/// Which processes of the target ran each call.
type Ran = Arc<Mutex<HashMap<Bytes, Vec<usize>>>>;

fn run_calls(on: &Arc<GossipAgent>, ran: &Ran, process: usize) {
    let mut rx = on.service().rpc_rx(CALL);
    let (on, ran) = (Arc::clone(on), Arc::clone(ran));
    tokio::spawn(async move {
        while let Some(r) = rx.recv().await {
            ran.lock().unwrap().entry(r.payload()).or_default().push(process);
            on.service().rpc_respond(&r, r.payload());
        }
    });
}

fn twice(ran: &Ran) -> usize {
    ran.lock().unwrap().values().filter(|v| v.len() > 1).count()
}

/// **The first call to a node that has just joined through another is answered, however large the fleet** (#1194). One relay, the
/// joiners stay, the gateway calls each at once. Before: 30 of 60 lost, all from the eighth on.
#[tokio::test(flavor = "multi_thread", worker_threads = 6)]
async fn the_first_call_to_a_node_that_joined_through_another_is_answered() {
    joiners_are_called(|_| {}).await;
}

/// **The same without group-aware forwarding**, where every frame goes to the whole forwarding set: a call to a peer outside it would end there. Seen failing
/// first.
#[tokio::test(flavor = "multi_thread", worker_threads = 6)]
async fn the_first_call_to_a_joiner_is_answered_without_group_aware_forwarding() {
    joiners_are_called(|c| c.group_aware_forwarding = false).await;
}

async fn joiners_are_called(tune: impl Fn(&mut crate::GossipConfig) + Copy) {
    let (relay, gateway) = (alloc_port(), alloc_port());
    let r = node(relay, &[], tune).await;
    let g = node(gateway, &[id(relay)], tune).await;
    assert!(until(Duration::from_secs(30), || connected(&g, &id(relay)) && connected(&r, &id(gateway))).await);
    let (mut up, mut lost) = (Vec::new(), Vec::new());
    for n in 0..15 {
        let port = alloc_port();
        let p = node(port, &[id(relay)], tune).await;
        serve(&p, &Arc::new(AtomicUsize::new(0)));
        assert!(until(Duration::from_secs(20), || g.peers().contains(&id(port))).await, "the gateway hears of it");
        if !call(&g, &id(port), Duration::from_secs(4)).await { lost.push(format!("joiner {n}: {:?}", doors(&g))); }
        up.push(p);
    }
    // The link was opened for the call, and closes when nothing uses it.
    let writers = || g.peer_writers.pin().values().filter(|e| e.is_live() && e.link.is_called()).count();
    let closed = until(Duration::from_secs(15), || writers() == 0).await;
    for a in up { a.shutdown().await; }
    g.shutdown().await;
    r.shutdown().await;
    assert!(lost.is_empty(), "LOST: {lost:#?}");
    assert!(closed, "HELD: links opened for one call stay");
}

/// **A node that has just joined and calls first gets its reply**, though the one it calls may not know it yet. A reply opens no link
/// to a stranger, whose address a forger may have chosen; it waits a moment for it to become a member, and then goes by relay.
#[tokio::test(flavor = "multi_thread", worker_threads = 6)]
async fn the_first_call_of_a_node_that_has_just_joined_is_answered() {
    let (relay, gateway) = (alloc_port(), alloc_port());
    let r = node(relay, &[], |_| {}).await;
    let g = node(gateway, &[id(relay)], |_| {}).await;
    serve(&g, &Arc::new(AtomicUsize::new(0)));
    assert!(until(Duration::from_secs(30), || connected(&g, &id(relay)) && connected(&r, &id(gateway))).await);
    let (mut up, mut lost, mut took) = (Vec::new(), Vec::new(), Vec::new());
    for n in 0..15 {
        let port = alloc_port();
        let p = node(port, &[id(relay)], |_| {}).await;
        assert!(until(Duration::from_secs(20), || p.peers().contains(&id(gateway))).await, "the joiner hears of the gateway");
        let (known, t) = (g.peers().contains(&id(port)), Instant::now());
        let ok = call(&p, &id(gateway), Duration::from_secs(4)).await;
        took.push((known, t.elapsed().as_millis()));
        if !ok { lost.push(format!("joiner {n}, known to the gateway {known}: joiner {:?}, gateway {:?}", doors(&p), doors(&g))); }
        up.push(p);
    }
    println!("MEASURED a joiner calls first, (known to the callee, ms) {took:?}");
    for a in up { a.shutdown().await; }
    g.shutdown().await;
    r.shutdown().await;
    assert!(lost.is_empty(), "LOST: {lost:#?}");
}

/// A fleet of `n` in which each node knows every other, though past nine it forwards to some of them only.
async fn known_to_each_other(n: usize) -> (Vec<Arc<GossipAgent>>, Vec<u16>) {
    let ports: Vec<u16> = (0..n).map(|_| alloc_port()).collect();
    let mut nodes = Vec::new();
    for i in 0..n { nodes.push(node(ports[i], &others(&ports, i), |_| {}).await); }
    assert!(until(Duration::from_secs(60), || nodes.iter().all(|a| a.peers().len() == n - 1)).await, "the fleet of {n} never formed");
    (nodes, ports)
}

/// How the fourth node of [`only_relays_reach`] is out of the first one's reach.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Away {
    /// Its port refuses the first node's dials.
    Refuses,
    /// Nothing answers them.
    Silent,
    /// Its connections are all taken: it accepts and closes.
    Full,
}

/// A fleet of three that a fourth node joins, which is `away` from the first node only: relays reach it. It is in the first node's
/// forwarding set or not (`inside`), and the first node had a connection to it before (`met`) or not. Returns the calls lost of
/// `n`, one each 100 ms, the longest and how many ran twice.
async fn only_relays_reach(away: Away, inside: bool, met: bool, n: usize) -> (Vec<usize>, Duration, usize) {
    let ports: Vec<u16> = (0..4).map(|_| alloc_port()).collect();
    let mut nodes = Vec::new();
    for i in 0..3 {
        nodes.push(node(ports[i], &others(&ports[..3], i), |c| if i == 0 { c.health_check_interval_secs = 60; }).await);
    }
    assert!(until(Duration::from_secs(30), || nodes.iter().all(|a| a.peers().len() == 2)).await, "the fleet never formed");
    let (a, last) = (Arc::clone(&nodes[0]), id(ports[3]));
    let key = test_dial_key(&a.task_ctx.kv_state.dropped_frames, &last.to_string());
    let full = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let at = full.local_addr().unwrap();
    let full = tokio::spawn(async move { while let Ok((s, _)) = full.accept().await { drop(s); } });
    let leave = || match away {
        Away::Refuses => { TEST_DIAL_TO.pin().insert(key.clone(), id(crate::test_util::refusing_port()).to_socket_addr()); }
        Away::Silent => { TEST_CONNECT_PAUSE_FROM_MS.pin().insert(key.clone(), 3_600_000); }
        Away::Full => { TEST_DIAL_TO.pin().insert(key.clone(), at); }
    };
    if !met { leave(); }
    let ran = Ran::default();
    nodes.push(node(ports[3], &[id(ports[1])], |_| {}).await);
    run_calls(&nodes[3], &ran, 0);
    assert!(until(Duration::from_secs(30), || nodes.iter().all(|a| a.peers().len() == 3)).await, "it never joined");
    // The set is this test's: a health tick, one a minute, may put any member in it.
    let of: Arc<[NodeId]> = ports[1..if inside { 4 } else { 3 }].iter().map(|p| id(*p)).collect();
    let keep = || a.peer_list_tx.send_if_modified(|l| l.contains(&last) != inside && { *l = Arc::clone(&of); true });
    if met {
        keep();
        assert!(a.service().rpc_call(last.clone(), CALL, Bytes::from_static(b"first"), Duration::from_secs(10)).await.is_ok(), "precondition: it is reached");
        assert!(connected(&a, &last), "precondition: by a connection of its own");
        leave();
        mycelium_core::writer::evict_peer_writer(&a.peer_writers, &last);
    }
    let (mut lost, mut slowest) = (Vec::new(), Duration::ZERO);
    for c in 0..n {
        keep();
        let t = Instant::now();
        let ok = a.service().rpc_call(last.clone(), CALL, Bytes::from(format!("{away:?}/{c}")), Duration::from_secs(4)).await.is_ok();
        if ok { slowest = slowest.max(t.elapsed()); } else { lost.push(c); }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    println!("MEASURED relays only ({away:?}, in the set {inside}, met {met}): lost {lost:?} of {n}, the slowest answer {slowest:?}, {:?}", doors(&a));
    let more = twice(&ran);
    TEST_DIAL_TO.pin().remove(&key);
    TEST_CONNECT_PAUSE_FROM_MS.pin().remove(&key);
    full.abort();
    for x in &nodes { x.shutdown().await; }
    (lost, slowest, more)
}

/// **A peer that only relays reach is called through them, from the first call on** (a peer behind a translated address): outside
/// the forwarding set when its dial is refused or nothing answers it, in the set when nothing answers it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_first_call_to_a_peer_only_relays_reach_is_answered() {
    for (away, inside) in [(Away::Refuses, false), (Away::Silent, false), (Away::Silent, true)] {
        let (lost, slowest, more) = only_relays_reach(away, inside, false, 60).await;
        assert_eq!((lost, more), (vec![], 0), "(LOST, run twice), {away:?}, in the set {inside}");
        assert!(slowest < Duration::from_secs(2), "LATE: {slowest:?}, {away:?}, in the set {inside}");
    }
}

/// **A peer outside the forwarding set that this node reached before is no exception**: when it turns this node alone away its calls
/// go by relay, all of them if it refuses or is silent. One whose connections are all taken accepts first, so what is written
/// into the first of them is lost with it: two calls at most.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_peer_outside_the_set_that_turns_this_node_away_is_called_by_relay() {
    let runs = [Away::Refuses, Away::Silent, Away::Full].map(|away| tokio::spawn(async move { (away, only_relays_reach(away, false, true, 60).await) }));
    for r in runs {
        let (away, (lost, slowest, more)) = r.await.unwrap();
        assert!(lost.len() <= if away == Away::Full { 2 } else { 0 }, "LOST: {} of 60, {away:?}: {lost:?}", lost.len());
        assert_eq!(more, 0, "TWICE, {away:?}");
        assert!(slowest < Duration::from_secs(2), "LATE: {slowest:?}, {away:?}");
    }
}

/// **A node that starts later than its fleet is reached by the first call made once it listens**, though calls to it were refused
/// until then: every fleet's start. Those calls are not the relays', which have no connection to it either. A health tick takes a
/// configured node that nobody has heard from out of the forwarding set, so it is tried in the set and out of it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_first_call_to_a_node_that_starts_later_is_answered() {
    for inside in [true, false] {
        let ports: Vec<u16> = (0..3).map(|_| alloc_port()).collect();
        let slow_tick = |c: &mut crate::GossipConfig| c.health_check_interval_secs = 60;
        let mut nodes = vec![node(ports[0], &others(&ports, 0), slow_tick).await, node(ports[1], &others(&ports, 1), |_| {}).await];
        assert!(until(Duration::from_secs(30), || connected(&nodes[0], &id(ports[1]))).await, "the two never met");
        // Its handler is there before its port is.
        let mut cfg = crate::GossipConfig::default();
        cfg.bind_port = ports[2];
        cfg.bootstrap_peers = others(&ports, 2);
        let (late, ran) = (Arc::new(GossipAgent::new(id(ports[2]), cfg)), Ran::default());
        run_calls(&late, &ran, 0);
        let set: Arc<[NodeId]> = ports[1..if inside { 3 } else { 2 }].iter().map(|p| id(*p)).collect();
        let mut calls = Vec::new();
        for n in 0..40 {
            if n < 20 {
                nodes[0].peer_list_tx.send_if_modified(|l| **l != *set && { *l = Arc::clone(&set); true });
            } else if n == 20 {
                late.start().await.unwrap();
            }
            let (a, to) = (Arc::clone(&nodes[0]), id(ports[2]));
            calls.push(tokio::spawn(async move { a.service().rpc_call(to, CALL, Bytes::from(format!("late/{n}")), Duration::from_secs(5)).await.is_ok() }));
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        let mut lost = Vec::new();
        for (n, c) in calls.into_iter().enumerate() { if !c.await.unwrap() { lost.push(n); } }
        println!("MEASURED a node that starts at call 20 (in the set before {inside}): lost {lost:?}, {:?}", doors(&nodes[0]));
        nodes.push(late);
        for x in &nodes { x.shutdown().await; }
        assert!(lost.iter().all(|n| *n < 20), "LOST: a call made once its target listened (in the set before {inside}): {lost:?}");
        assert_eq!(twice(&ran), 0, "TWICE");
    }
}

/// **A call goes straight to a member in no forwarding set, every time, at twelve nodes**: every node calls every other, twice.
#[tokio::test(flavor = "multi_thread", worker_threads = 6)]
async fn every_node_of_twelve_calls_every_other() {
    let (nodes, _) = known_to_each_other(12).await;
    let ran = Ran::default();
    for x in &nodes { run_calls(x, &ran, 0); }
    let mut lost = Vec::new();
    for round in 0..2 {
        let mut made = Vec::new();
        for (i, a) in nodes.iter().enumerate() {
            for (j, b) in nodes.iter().enumerate().filter(|(j, _)| *j != i) {
                let (a, to, body) = (Arc::clone(a), b.node_id().clone(), Bytes::from(format!("{round}/{i}/{j}")));
                made.push(tokio::spawn(async move { (i, j, a.service().rpc_call(to, CALL, body, Duration::from_secs(10)).await.is_ok()) }));
            }
        }
        for m in made { let (i, j, ok) = m.await.unwrap(); if !ok { lost.push((round, i, j)); } }
    }
    if !lost.is_empty() { for (i, x) in nodes.iter().enumerate() { println!("STORY node {i}: knows {}, forwards to {}, drops {:?}", x.peers().len(), x.peer_list_tx.borrow().len(), doors(x)); } }
    for x in &nodes { x.shutdown().await; }
    assert!(lost.is_empty(), "LOST {} of 264: {lost:?}", lost.len());
    assert_eq!(twice(&ran), 0, "TWICE");
}

/// **A client of the gateway cannot make the node dial an address of its choosing.** It names the target of a call, and the sender
/// a reply goes to; neither opens a connection to one this node has no reason to know, by any route that takes one. Seen failing
/// with requests let through to any address the application named.
#[cfg(feature = "gateway")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_gateway_call_to_an_unknown_address_opens_no_connection() {
    let http = alloc_port();
    let (pa, pb) = (alloc_port(), alloc_port());
    let a = node(pa, &[], |c| c.http_port = Some(http)).await;
    let b = node(pb, &[id(pa)], |_| {}).await;
    serve(&b, &Arc::new(AtomicUsize::new(0)));
    assert!(until(Duration::from_secs(20), || connected(&a, &id(pb))).await);
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let stranger = id(l.local_addr().unwrap().port()).to_string();
    let dialled = Arc::new(AtomicUsize::new(0));
    let count = Arc::clone(&dialled);
    let listening = tokio::spawn(async move { while let Ok((s, _)) = l.accept().await { count.fetch_add(1, Ordering::SeqCst); drop(s); } });
    let client = reqwest::Client::new();
    let mut said = Vec::new();
    for (route, body) in [
        ("rpc/call", serde_json::json!({"target": stranger, "method": CALL, "timeout_secs": 2})),
        ("scatter", serde_json::json!({"targets": [stranger], "method": CALL, "min_ok": 1, "timeout_secs": 2})),
        ("overlay/emit_reliable", serde_json::json!({"target": stranger, "kind": CALL, "timeout_secs": 2})),
        ("rpc/respond", serde_json::json!({"sender": stranger, "nonce_hex": "2a", "result_b64": "eA=="})),
    ] {
        let r = client.post(format!("http://127.0.0.1:{http}/gateway/{route}")).json(&body).timeout(Duration::from_secs(20)).send().await.unwrap();
        said.push((route, r.status().as_u16()));
    }
    // From the application itself as well: it goes by relay, as it did.
    let _ = a.service().rpc_call(stranger.parse().unwrap(), CALL, Bytes::new(), Duration::from_secs(1)).await;
    let known = client.post(format!("http://127.0.0.1:{http}/gateway/rpc/call")).timeout(Duration::from_secs(20))
        .json(&serde_json::json!({"target": id(pb).to_string(), "method": "restart.echo", "timeout_secs": 3})).send().await.unwrap().status().as_u16();
    listening.abort();
    for x in [&a, &b] { x.shutdown().await; }
    println!("MEASURED routes to a stranger {said:?}; the same to a member {known}");
    assert!(said.iter().all(|(_, s)| *s != 404 && *s != 405 && *s != 422), "a route was not reached: {said:?}");
    assert_eq!(dialled.load(Ordering::SeqCst), 0, "PROBE: a client's call opened a connection");
}

/// **`shutdown()` returns with the SWIM port free, and a node that has begun to stop answers no probe.** A probe it was making for
/// another member held the socket for 275 ms after it had returned, and an application that starts its node again met its own
/// port in use; and an answer from a node whose port is closed said that it was there and turned its peers away.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_stopped_node_has_left_its_swim_port_and_a_stopping_one_is_silent() {
    use mycelium_core::swim::SwimDatagram;
    for _ in 0..5 {
        let port = alloc_port();
        let a = node(port, &[], |_| {}).await;
        let asker = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let me = id(asker.local_addr().unwrap().port());
        let ask = SwimDatagram::PingReq { seq: 1, from: me.clone(), target: id(crate::test_util::refusing_port()) }.encode();
        asker.send_to(&ask, ("127.0.0.1", port)).await.unwrap();
        // Answered: the node has read what came before, so the probe is under way.
        let ping = SwimDatagram::Ping { seq: 2, from: me.clone(), gossip: Vec::new() }.encode();
        asker.send_to(&ping, ("127.0.0.1", port)).await.unwrap();
        let mut buf = [0u8; 2048];
        tokio::time::timeout(Duration::from_secs(5), asker.recv_from(&mut buf)).await.expect("a running node answers").unwrap();
        a.task_ctx.swim_health.stop();
        // Its own probe of the asker may have left a moment before, so only an answer to this one counts.
        let late = SwimDatagram::Ping { seq: 77, from: me.clone(), gossip: Vec::new() }.encode();
        asker.send_to(&late, ("127.0.0.1", port)).await.unwrap();
        let answered = tokio::time::timeout(Duration::from_millis(150), async {
            loop {
                let (n, _) = asker.recv_from(&mut buf).await.unwrap();
                if matches!(SwimDatagram::decode(&buf[..n]), Some(SwimDatagram::Ack { seq: 77, .. })) { break; }
            }
        }).await;
        assert!(answered.is_err(), "HEARD: a node that is stopping answered a probe");
        // A task that ends a little later than the node's own.
        let held = a.swim_socket.get().unwrap().upgrade().expect("the node runs");
        tokio::spawn(async move { tokio::time::sleep(Duration::from_millis(200)).await; drop(held); });
        a.shutdown().await;
        std::net::UdpSocket::bind(("127.0.0.1", port)).expect("HELD: the port is in use after shutdown() returned");
    }
}

/// Measured (`--ignored --nocapture`): what a call costs that finds no link, as from a pair that calls every few seconds, against
/// one that finds it open. Plaintext and TLS.
#[cfg(feature = "tls")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "a measurement"]
async fn measure_what_a_call_pays_for_its_link() {
    let over = crate::restarted_tls_tests::over(crate::restarted_tls_tests::tls_dir("cost"));
    for tls in [false, true] {
        let (nodes, ports) = crate::restarted_peer_tests::fleet(2, move |c| if tls { over(c) }).await;
        serve(&nodes[1], &Arc::new(AtomicUsize::new(0)));
        let to = id(ports[1]);
        for closed in [false, true] {
            let mut took = Vec::new();
            for _ in 0..40 {
                if closed {
                    // Both links close when idle: the caller's to its target and the target's back.
                    mycelium_core::writer::evict_peer_writer(&nodes[0].peer_writers, &to);
                    mycelium_core::writer::evict_peer_writer(&nodes[1].peer_writers, nodes[0].node_id());
                }
                let t = Instant::now();
                assert!(call(&nodes[0], &to, Duration::from_secs(4)).await);
                took.push(t.elapsed().as_micros());
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            took.sort_unstable();
            println!("MEASURED tls {tls}, links closed {closed}: median {} us, slowest of 40 {} us", took[20], took[39]);
        }
        for x in nodes { x.shutdown().await; }
    }
}
