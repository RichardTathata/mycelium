//! **A request or a reply to a peer that restarted at the same address reaches it** (#746), **and a healthy fleet does
//! not lose one by its own doing** (#990). In process, default settings unless a test says otherwise. Assertions are on
//! what was served and answered, never on a duration; every wait has a deadline.

use crate::framing::WireMessage;
use crate::test_util::alloc_port;
use crate::{GossipAgent, GossipConfig, NodeId};
use bytes::Bytes;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

const ECHO: &str = "restart.echo";

fn id(port: u16) -> NodeId {
    NodeId::new("127.0.0.1", port).unwrap()
}

/// Wait for a condition, bounded.
async fn until(within: Duration, mut f: impl FnMut() -> bool) -> bool {
    let deadline = tokio::time::Instant::now() + within;
    while !f() {
        if tokio::time::Instant::now() >= deadline {
            return false;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    true
}

/// A started node on `port`, default settings but for `tune`.
async fn node(port: u16, boot: &[NodeId], tune: impl Fn(&mut GossipConfig)) -> Arc<GossipAgent> {
    let mut cfg = GossipConfig::default();
    cfg.bind_port = port;
    cfg.bootstrap_peers = boot.to_vec();
    tune(&mut cfg);
    let a = Arc::new(GossipAgent::new(id(port), cfg));
    a.start().await.expect("the node starts");
    a
}

/// `on` answers [`ECHO`] with the request's payload, counting each request its handler saw.
fn serve(on: &Arc<GossipAgent>, served: &Arc<AtomicUsize>) {
    let mut rx = on.service().rpc_rx(ECHO);
    let (on, served) = (Arc::clone(on), Arc::clone(served));
    tokio::spawn(async move {
        while let Some(req) = rx.recv().await {
            served.fetch_add(1, Ordering::SeqCst);
            on.service().rpc_respond(&req, req.payload());
        }
    });
}

async fn call(from: &GossipAgent, to: &NodeId, within: Duration) -> bool {
    from.service().rpc_call(to.clone(), ECHO, Bytes::from_static(b"x"), within).await.is_ok()
}

fn connected(from: &GossipAgent, to: &NodeId) -> bool {
    from.connected_peers().contains(to)
}

/// A and B with B bootstrapping to A and A to B, both writers connected by a call each way.
async fn linked(tune: impl Fn(&mut GossipConfig) + Copy) -> (Arc<GossipAgent>, Arc<GossipAgent>, Arc<AtomicUsize>, Arc<AtomicUsize>) {
    let (pa, pb) = (alloc_port(), alloc_port());
    let a = node(pa, &[id(pb)], tune).await;
    let b = node(pb, &[id(pa)], tune).await;
    let (sa, sb) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
    serve(&a, &sa);
    serve(&b, &sb);
    let deadline = Instant::now() + Duration::from_secs(40);
    while !(connected(&a, &id(pb)) && connected(&b, &id(pa)) && a.peers().contains(&id(pb)) && b.peers().contains(&id(pa))) {
        assert!(Instant::now() < deadline, "the pair never linked");
        let _ = call(&a, &id(pb), Duration::from_millis(500)).await;
        let _ = call(&b, &id(pa), Duration::from_millis(500)).await;
    }
    sa.store(0, Ordering::SeqCst);
    sb.store(0, Ordering::SeqCst);
    (a, b, sa, sb)
}

/// **The first reply to a peer that restarted reaches it** (#746). B holds a connected writer to A; A stops and a new
/// process takes its address; the new A calls B. B's handler ran and B's reply was written into the connection to A's
/// previous process.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_reply_to_a_restarted_peer_reaches_it() {
    let (a, b, _sa, sb) = linked(|_| {}).await;
    let (na, nb) = (a.node_id().clone(), b.node_id().clone());
    assert!(connected(&b, &na), "precondition: B holds a connected writer to A");
    a.shutdown().await;
    let a2 = node(na.to_socket_addr().port(), std::slice::from_ref(&nb), |_| {}).await;
    let ok = call(&a2, &nb, Duration::from_secs(3)).await;
    let ran = sb.load(Ordering::SeqCst);
    a2.shutdown().await;
    b.shutdown().await;
    assert_eq!(ran, 1, "B's handler ran the restarted A's request once");
    assert!(ok, "LOST: B served the request and its reply never reached the restarted A");
}

/// **The first request to a peer that restarted reaches it**, and runs once (#746, the other direction).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_request_to_a_restarted_peer_reaches_it() {
    let (a, b, _sa, _sb) = linked(|_| {}).await;
    let (na, nb) = (a.node_id().clone(), b.node_id().clone());
    assert!(connected(&b, &na), "precondition: B holds a connected writer to A");
    a.shutdown().await;
    let a2 = node(na.to_socket_addr().port(), std::slice::from_ref(&nb), |_| {}).await;
    let served = Arc::new(AtomicUsize::new(0));
    serve(&a2, &served);
    let ok = call(&b, &na, Duration::from_secs(3)).await;
    let ran = served.load(Ordering::SeqCst);
    a2.shutdown().await;
    b.shutdown().await;
    assert!(ok, "LOST: B's request never reached the restarted A (its handler ran {ran} time(s))");
    assert_eq!(ran, 1, "the restarted A ran the request once");
}

/// **A reply is not dropped in a backoff the peer's return has ended** (#746). While A is down B writes, its dial is
/// refused and its writer backs off (far longer than this test); A comes back and calls B.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_reply_reaches_a_peer_that_came_back_during_the_backoff() {
    let (a, b, _sa, sb) = linked(|c| c.reconnect_backoff_secs = 120).await;
    let (na, nb) = (a.node_id().clone(), b.node_id().clone());
    a.shutdown().await;
    let mut n = 0u32;
    assert!(until(Duration::from_secs(20), || {
        n += 1;
        let _ = b.kv().set(format!("restart/while-down/{n}"), b"x".to_vec());
        b.writer_backing_off(&na)
    }).await, "precondition: B's writer to the stopped A backs off");
    let a2 = node(na.to_socket_addr().port(), std::slice::from_ref(&nb), |c| c.reconnect_backoff_secs = 120).await;
    let ok = call(&a2, &nb, Duration::from_secs(5)).await;
    let ran = sb.load(Ordering::SeqCst);
    a2.shutdown().await;
    b.shutdown().await;
    assert_eq!(ran, 1, "B's handler ran the restarted A's request once");
    assert!(ok, "LOST: B's reply was dropped in the backoff of a dial that failed before A came back");
}

/// **A health tick evicts no writer it has no other member to replace it with** (#990). A fleet of three knows no more
/// members than its fan-out, so the slow shuffle's victim is always picked again: the tick only closed a healthy
/// connection, with whatever its writer held.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_health_tick_does_not_evict_a_healthy_writer_in_a_small_fleet() {
    let tune = |c: &mut GossipConfig| { c.health_check_interval_secs = 1; c.health_check_max_jitter_ms = 10; };
    let ports = [alloc_port(), alloc_port(), alloc_port()];
    let a = node(ports[0], &[], tune).await;
    let b = node(ports[1], &[id(ports[0])], tune).await;
    let c = node(ports[2], &[id(ports[0])], tune).await;
    let others = [id(ports[1]), id(ports[2])];
    let mut n = 0u32;
    assert!(until(Duration::from_secs(20), || {
        n += 1;
        let _ = a.kv().set(format!("tick/warm/{n}"), b"x".to_vec());
        others.iter().all(|p| connected(&a, p))
    }).await, "A never connected to both");
    // The entry's own identity: an evicted writer is replaced by another.
    let senders = || others.iter().map(|p| a.peer_writers.pin().get(p).map(|e| e.tx.clone())).collect::<Vec<_>>();
    let before = senders();
    let ticks = 3;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(ticks);
    let mut replaced = 0;
    while tokio::time::Instant::now() < deadline && replaced == 0 {
        replaced = senders().iter().zip(&before).filter(|(now, was)| match (now, was) {
            (Some(now), Some(was)) => !now.same_channel(was),
            _ => true,
        }).count();
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    for x in [&a, &b, &c] { x.shutdown().await; }
    assert_eq!(replaced, 0, "EVICTED: a health tick closed a healthy writer in a fleet of three");
}

/// Reads frames from `s` until an `rpc.result` arrives; its payload.
async fn next_reply(s: &mut tokio::net::TcpStream) -> Bytes {
    let mut buf = bytes::BytesMut::new();
    loop {
        crate::framing::read_frame(s, &mut buf).await.expect("a frame");
        if let Ok(WireMessage::Signal { kind, payload, .. }) = mycelium_core::codec::decode_wire(&buf)
            && &*kind == crate::signal::signal_kind::RPC_RESULT
        {
            return payload;
        }
    }
}

async fn send(s: &mut tokio::net::TcpStream, m: &WireMessage) {
    use tokio::io::AsyncWriteExt;
    crate::framing::write_frame(s, &mycelium_core::codec::wire_to_bytes(m)).await.unwrap();
    s.flush().await.unwrap();
}

/// **A reply to a caller the provider has not yet heard of waits until it has** (#817). The provider is a seed: no
/// bootstrap peers, nobody known. The caller here is a socket, so what it says and when is the test's: its request
/// first, its `Ping` only once the provider's handler has run.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_reply_to_a_caller_not_yet_known_waits_for_a_route() {
    let b = node(alloc_port(), &[], |_| {}).await;
    let served = Arc::new(AtomicUsize::new(0));
    serve(&b, &served);
    let caller = id(alloc_port());
    let listener = tokio::net::TcpListener::bind(caller.to_socket_addr()).await.unwrap();
    let mut out = tokio::net::TcpStream::connect(b.node_id().to_socket_addr()).await.unwrap();
    send(&mut out, &WireMessage::Signal {
        ttl: 5, nonce: 7701, sender: caller.clone(), scope: crate::signal::SignalScope::Individual(b.node_id().clone()),
        kind: Arc::from(ECHO), payload: Bytes::from_static(b"\x01\0\0\0\0\0\0\0hello"), hlc_seq: None,
    }).await;
    assert!(until(Duration::from_secs(20), || served.load(Ordering::SeqCst) == 1).await, "the provider ran the request");
    assert!(b.peers().is_empty(), "precondition: the provider has not heard of its caller");
    // A frame for another node whose hops end here is lost here, and counted by name.
    let hops = || b.task_ctx.transport_bounds.individual_drops.at(mycelium_core::bounds::IndividualDoor::HopsSpent);
    send(&mut out, &WireMessage::Signal {
        ttl: 1, nonce: 7703, sender: caller.clone(), scope: crate::signal::SignalScope::Individual(id(1)),
        kind: Arc::from(ECHO), payload: Bytes::new(), hlc_seq: None,
    }).await;
    let counted = until(Duration::from_secs(20), || hops() == 1).await;
    send(&mut out, &WireMessage::Ping { sender: caller.clone(), known_peers: Vec::new() }).await;
    let reply = tokio::time::timeout(Duration::from_secs(8), async {
        loop {
            let (mut s, _) = listener.accept().await.unwrap();
            if let Ok(r) = tokio::time::timeout(Duration::from_secs(4), next_reply(&mut s)).await { break r; }
        }
    }).await;
    b.shutdown().await;
    assert!(counted, "SILENT: a frame whose hops ended here was not counted");
    assert_eq!(reply.expect("LOST: the reply was dropped before the caller was known").as_ref(), b"\x01\0\0\0\0\0\0\0hello");
}

/// **A request nobody waits for any more is not run when the peer appears** (#1187's review). Three calls to a peer that is
/// not there time out; it then starts, and a call made now runs. The three do not.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_request_nobody_waits_for_is_not_run_when_the_peer_appears() {
    let a = node(alloc_port(), &[], |_| {}).await;
    let peer = id(alloc_port());
    for _ in 0..3 { assert!(!call(&a, &peer, Duration::from_millis(100)).await, "precondition: nobody is there"); }
    let b = node(peer.to_socket_addr().port(), &[a.node_id().clone()], |_| {}).await;
    let served = Arc::new(AtomicUsize::new(0));
    serve(&b, &served);
    assert!(call(&a, &peer, Duration::from_secs(9)).await, "a call its caller waits for is held for the peer and runs");
    let held = until(Duration::from_secs(2), || served.load(Ordering::SeqCst) > 1).await;
    a.shutdown().await;
    b.shutdown().await;
    assert!(!held, "LATE: a request ran after its caller had gone");
}

/// **A request the inbound rate limit drops is counted by name.** One frame a second is let through; the rest of a burst
/// on one connection is not.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_request_over_the_inbound_rate_limit_is_counted_by_name() {
    let b = node(alloc_port(), &[], |c| c.max_inbound_frames_per_sec = 1).await;
    let mut out = tokio::net::TcpStream::connect(b.node_id().to_socket_addr()).await.unwrap();
    let limited = || b.task_ctx.transport_bounds.individual_drops.at(mycelium_core::bounds::IndividualDoor::RateLimited);
    for nonce in 1..=20 {
        send(&mut out, &WireMessage::Signal {
            ttl: 5, nonce, sender: id(1), scope: crate::signal::SignalScope::Individual(b.node_id().clone()),
            kind: Arc::from(ECHO), payload: Bytes::new(), hlc_seq: None,
        }).await;
    }
    let counted = until(Duration::from_secs(20), || limited() > 0).await;
    b.shutdown().await;
    assert!(counted, "SILENT: a request over the rate limit was not counted");
}

/// **A request the peer's previous process ran is not run again by the next one.** A takes B's request and restarts
/// without answering; B's writer notices and connects to the new process, which must see only what B sends from then on.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_request_the_old_process_ran_is_not_sent_to_the_new_one() {
    let (a, b, _sa, _sb) = linked(|_| {}).await;
    let (na, nb) = (a.node_id().clone(), b.node_id().clone());
    const ONCE: &str = "restart.once";
    let seen = |on: &Arc<GossipAgent>| {
        let seen = Arc::new(std::sync::Mutex::new(Vec::<Bytes>::new()));
        let mut rx = on.service().rpc_rx(ONCE);
        let log = Arc::clone(&seen);
        tokio::spawn(async move { while let Some(r) = rx.recv().await { log.lock().unwrap().push(r.payload()); } });
        seen
    };
    let old = seen(&a);
    let caller = Arc::clone(&b);
    let to = na.clone();
    let first = tokio::spawn(async move { caller.service().rpc_call(to, ONCE, Bytes::from_static(b"first"), Duration::from_secs(4)).await });
    assert!(until(Duration::from_secs(4), || !old.lock().unwrap().is_empty()).await, "the old process ran the request");
    a.shutdown().await;
    let a2 = node(na.to_socket_addr().port(), std::slice::from_ref(&nb), |_| {}).await;
    let new = seen(&a2);
    // Frames B's writer carries to the new process, after anything it might have kept for it.
    assert!(until(Duration::from_secs(20), || {
        let _ = b.mesh().emit(ONCE, crate::signal::SignalScope::Individual(na.clone()), Bytes::from_static(b"\x03\0\0\0\0\0\0\0later"));
        !new.lock().unwrap().is_empty()
    }).await, "B reaches the new process");
    let answer = first.await.unwrap();
    let (old, new) = (old.lock().unwrap().clone(), new.lock().unwrap().clone());
    a2.shutdown().await;
    b.shutdown().await;
    assert_eq!(old, [Bytes::from_static(b"first")], "the old process ran it once");
    assert!(new.iter().all(|p| p.as_ref() == b"later"), "TWICE: the new process was sent a request the old one ran: {new:?}");
    assert_eq!(answer, Err(crate::agent::rpc::RpcError::Timeout), "unanswered is unknown, not a negative");
}

/// Measured, not asserted (`--ignored --nocapture`): how long after a restart a reply, and a request, can be lost at
/// default settings — with the fleet quiet while the peer is down, and with it writing.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "a measurement"]
async fn measure_the_window_after_a_restart() {
    for (what, writing) in [("quiet", false), ("writing", true)] {
        for reply in [true, false] {
            let mut windows = Vec::new();
            for _ in 0..5 {
                let (a, b, _sa, _sb) = linked(|_| {}).await;
                let (na, nb) = (a.node_id().clone(), b.node_id().clone());
                a.shutdown().await;
                if writing {
                    let mut n = 0u32;
                    until(Duration::from_secs(1), || { n += 1; let _ = b.kv().set(format!("w/{n}"), b"x".to_vec()); false }).await;
                }
                let a2 = node(na.to_socket_addr().port(), std::slice::from_ref(&nb), |_| {}).await;
                serve(&a2, &Arc::new(AtomicUsize::new(0)));
                let (t0, mut lost) = (Instant::now(), 0);
                loop {
                    let ok = if reply { call(&a2, &nb, Duration::from_millis(250)).await } else { call(&b, &na, Duration::from_millis(250)).await };
                    if ok || t0.elapsed() > Duration::from_secs(40) { break; }
                    lost += 1;
                }
                windows.push((lost, t0.elapsed().as_millis()));
                a2.shutdown().await;
                b.shutdown().await;
            }
            println!("MEASURED {what} {}: (calls lost, ms to the first answered) {windows:?}", if reply { "reply" } else { "request" });
        }
    }
}

/// How long the writer's record takes to reach the reader when one of them dialled the other before it listened, ms; `None`
/// past `within`. `writer_first`: the writer was up first, and wrote into its backoff. Otherwise the reader was, so it is
/// the reader's own first pull that finds its writer backing off.
async fn first_contact(writer_first: bool, within: Duration) -> Option<u128> {
    let (pw, pr) = (alloc_port(), alloc_port());
    let record = "contact/record";
    let (w, r, t0);
    if writer_first {
        w = node(pw, &[id(pr)], |_| {}).await;
        let _ = w.kv().set(record, b"x".to_vec());
        assert!(until(Duration::from_secs(20), || w.writer_backing_off(&id(pr))).await, "precondition: the first dial fails");
        t0 = Instant::now();
        r = node(pr, &[id(pw)], |_| {}).await;
    } else {
        r = node(pr, &[id(pw)], |_| {}).await;
        let _ = r.kv().set("contact/other", b"x".to_vec());
        assert!(until(Duration::from_secs(20), || r.writer_backing_off(&id(pw))).await, "precondition: the first dial fails");
        t0 = Instant::now();
        w = node(pw, &[], |_| {}).await;
        let _ = w.kv().set(record, b"x".to_vec());
    }
    let seen = until(within, || r.kv().get(record).is_some()).await.then(|| t0.elapsed().as_millis());
    w.shutdown().await;
    r.shutdown().await;
    seen
}

/// **A record written before its reader was up reaches it at first contact, not at the next periodic pull** (the symptom
/// of #563: a capability not seen for 30 s). The first anti-entropy request or reply used to be dropped in the backoff of
/// a dial that had failed before the peer listened, and the next was due 30 s on. The bound is well under that.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_record_reaches_a_peer_that_was_not_up_at_the_first_dial() {
    for writer_first in [true, false] {
        assert!(first_contact(writer_first, Duration::from_secs(20)).await.is_some(),
            "LATE: the record waited for the periodic pull (the writer up first: {writer_first})");
    }
}

/// Measured (`--ignored --nocapture`): [`first_contact`], six runs each way.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "a measurement"]
async fn measure_first_contact_after_a_failed_dial() {
    for writer_first in [true, false] {
        let mut seen = Vec::new();
        for _ in 0..6 { seen.push(first_contact(writer_first, Duration::from_secs(60)).await); }
        println!("MEASURED first contact after a failed dial, writer up first {writer_first}: ms to the record {seen:?}");
    }
}

/// Measured (`--ignored --nocapture`): calls lost in a healthy fleet of three with a 1 s health tick, as the Eve fleet
/// runs, calling back to back both ways for 60 s.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "a measurement"]
async fn measure_calls_lost_in_a_healthy_fleet() {
    let tune = |c: &mut GossipConfig| { c.health_check_interval_secs = 1; c.reconnect_backoff_secs = 1; };
    let ports = [alloc_port(), alloc_port(), alloc_port()];
    let a = node(ports[0], &[], tune).await;
    let b = node(ports[1], &[id(ports[0])], tune).await;
    let c = node(ports[2], &[id(ports[0])], tune).await;
    let fleet = [&a, &b, &c];
    assert!(until(Duration::from_secs(20), || fleet.iter().all(|x| x.peers().len() == 2)).await);
    for x in fleet { serve(x, &Arc::new(AtomicUsize::new(0))); }
    let deadline = Instant::now() + Duration::from_secs(60);
    let mut tasks = Vec::new();
    for from in [&a, &b, &c] {
        for to in ports.iter().map(|p| id(*p)).filter(|p| p != from.node_id()) {
            let from = Arc::clone(from);
            tasks.push(tokio::spawn(async move {
                let (mut n, mut lost) = (0u64, 0u64);
                while Instant::now() < deadline {
                    n += 1;
                    if !call(&from, &to, Duration::from_secs(2)).await { lost += 1; }
                }
                (n, lost)
            }));
        }
    }
    let (mut n, mut lost) = (0, 0);
    for t in tasks { let (x, y) = t.await.unwrap(); n += x; lost += y; }
    let evict: u64 = fleet.iter().map(|x| x.system_stats().frames_dropped_on_evict).sum();
    let unknown: u64 = fleet.iter().map(|x| x.system_stats().frames_fate_unknown).sum();
    println!("MEASURED healthy fleet: {n} calls, {lost} lost; frames_dropped_on_evict {evict}, frames_fate_unknown {unknown}");
    for x in fleet { x.shutdown().await; }
}
