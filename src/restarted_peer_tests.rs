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

pub(crate) const ECHO: &str = "restart.echo";

pub(crate) fn id(port: u16) -> NodeId {
    NodeId::new("127.0.0.1", port).unwrap()
}

/// Wait for a condition, bounded.
pub(crate) async fn until(within: Duration, mut f: impl FnMut() -> bool) -> bool {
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
pub(crate) async fn node(port: u16, boot: &[NodeId], tune: impl Fn(&mut GossipConfig)) -> Arc<GossipAgent> {
    let mut cfg = GossipConfig::default();
    cfg.bind_port = port;
    cfg.bootstrap_peers = boot.to_vec();
    tune(&mut cfg);
    // A node that stopped a moment ago in this process can still hold its SWIM port: a probe it was making for another member is
    // a task of its own, and keeps the socket until it ends, 275 ms measured. A process that ends takes it along.
    let free = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        let a = Arc::new(GossipAgent::new(id(port), cfg.clone()));
        match a.start().await {
            Ok(()) => return a,
            Err(e) if format!("{e:?}").contains("AddrInUse") && tokio::time::Instant::now() < free => tokio::time::sleep(Duration::from_millis(20)).await,
            Err(e) => panic!("the node starts: {e:?}"),
        }
    }
}

/// `on` answers [`ECHO`] with the request's payload, counting each request its handler saw.
pub(crate) fn serve(on: &Arc<GossipAgent>, served: &Arc<AtomicUsize>) {
    let mut rx = on.service().rpc_rx(ECHO);
    let (on, served) = (Arc::clone(on), Arc::clone(served));
    tokio::spawn(async move {
        while let Some(req) = rx.recv().await {
            served.fetch_add(1, Ordering::SeqCst);
            on.service().rpc_respond(&req, req.payload());
        }
    });
}

pub(crate) async fn call(from: &GossipAgent, to: &NodeId, within: Duration) -> bool {
    from.service().rpc_call(to.clone(), ECHO, Bytes::from_static(b"x"), within).await.is_ok()
}

pub(crate) fn connected(from: &GossipAgent, to: &NodeId) -> bool {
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

/// The fleet sizes the tests of a restart run at. With four nodes or more a caller has two relays, each with another to pass
/// a frame on to, so a rule that leaves the frame to "the others" can leave it to nobody (#1187's review, N1).
pub(crate) const SIZES: [usize; 4] = [2, 3, 4, 6];

/// A fleet of `n` that all name each other, every node's writer to the last one connected.
pub(crate) async fn fleet(n: usize, tune: impl Fn(&mut GossipConfig) + Copy) -> (Vec<Arc<GossipAgent>>, Vec<u16>) {
    let ports: Vec<u16> = (0..n).map(|_| alloc_port()).collect();
    let mut nodes = Vec::new();
    for i in 0..n { nodes.push(node(ports[i], &others(&ports, i), tune).await); }
    let last = id(ports[n - 1]);
    let mut k = 0;
    assert!(until(Duration::from_secs(60), || {
        k += 1;
        for a in &nodes { let _ = a.kv().set(format!("fleet/{k}"), b"x".to_vec()); }
        nodes.iter().all(|a| a.peers().len() == n - 1) && nodes[..n - 1].iter().all(|a| connected(a, &last))
    }).await, "the fleet of {n} never formed");
    (nodes, ports)
}

pub(crate) fn others(ports: &[u16], i: usize) -> Vec<NodeId> {
    ports.iter().enumerate().filter(|(j, _)| *j != i).map(|(_, p)| id(*p)).collect()
}

/// The `Individual` frames `a` has dropped, by door.
pub(crate) fn doors(a: &GossipAgent) -> Vec<(&'static str, u64)> {
    let d = &a.task_ctx.transport_bounds.individual_drops;
    mycelium_core::bounds::IndividualDoor::ALL.iter().map(|x| (x.name(), d.at(*x))).filter(|(_, n)| *n > 0).collect()
}

/// What `a` knows of `peer`, for the story of a call that was lost: the name of its process, the questions for names and what was refused, and its writer.
pub(crate) fn story(a: &GossipAgent, peer: &NodeId) -> String {
    let (n, get) = (&a.task_ctx.names, |c: &std::sync::atomic::AtomicU64| c.load(Ordering::Relaxed));
    let writer = a.peer_writers.pin().get(peer).map(|e| format!("live {}, connected {}, backing off {}, gone {}, queued {}", e.is_live(), e.connected.load(Ordering::SeqCst),
        e.backing_off.load(Ordering::SeqCst), e.link.found_gone(), e.tx.max_capacity() - e.tx.capacity()));
    format!("[knows the peer's name {}, asked {}, refused here {}, turned away {}, members {}, forwards to it {}, writer {}, doors {:?}]", n.of(peer).is_some(), get(&n.asked), get(&n.refused),
        get(&n.turned_away), a.peers().len(), a.peer_list_tx.borrow().contains(peer), writer.unwrap_or("none".into()), doors(a))
}

/// Whether a node gave up a peer between two readings of its [`doors`]: declared dead, the peer's writer ends, and a call that waited in it is lost
/// and unknown. A node that is away for some seconds can be declared dead after its return, so no test here asks for such a call.
pub(crate) fn given_up(before: &[(&'static str, u64)], after: &[(&'static str, u64)]) -> bool {
    let ended = |d: &[(&'static str, u64)]| d.iter().filter(|(door, _)| *door == "writer_stopped").map(|(_, n)| n).sum::<u64>();
    ended(after) > ended(before)
}

/// In a fleet of `n`, the last node restarts `rounds` times; the first call after each, to it or from it by turns, must be
/// answered. With `backing_off` the others write while it is down, so every writer to it has been refused and backs off;
/// without, each still holds its connection to the process that went. It is down for `down` at least. Returns the rounds whose first call was lost.
async fn first_calls_lost(n: usize, rounds: usize, backing_off: bool, down: Duration) -> Vec<String> {
    // In a long outage the node stays a member, as it does until it is declared dead: without SWIM that is half a minute.
    let tune = |c: &mut GossipConfig| if !down.is_zero() { c.swim_failure_detector = false; };
    let (mut nodes, ports) = fleet(n, tune).await;
    let last = id(ports[n - 1]);
    let served = Arc::new(AtomicUsize::new(0));
    serve(&nodes[0], &served);
    let first = nodes[0].node_id().clone();
    let mut lost = Vec::new();
    for round in 0..rounds {
        let gone = nodes.pop().unwrap();
        gone.shutdown().await;
        drop(gone);
        if backing_off {
            let mut k = 0;
            let stopped = std::time::Instant::now();
            assert!(until(Duration::from_secs(60) + down, || {
                k += 1;
                // Over a long outage at a rate that does not fill a writer's queue between two dials.
                if !down.is_zero() && k % 20 != 1 { return stopped.elapsed() >= down && nodes.iter().all(|a| a.writer_backing_off(&last)); }
                for a in &nodes {
                    let _ = a.kv().set(format!("down/{round}/{k}"), b"x".to_vec());
                    // Addressed frames, so the writers go on dialling.
                    if !down.is_zero() { let _ = a.mesh().emit("t.beat", crate::signal::SignalScope::Individual(last.clone()), Bytes::from_static(b"beat")); }
                }
                stopped.elapsed() >= down && nodes.iter().all(|a| a.writer_backing_off(&last))
            }).await, "precondition: every writer to the stopped node backs off");
        }
        let back = node(ports[n - 1], &others(&ports, n - 1), tune).await;
        serve(&back, &served);
        let to_it = round % 2 == 0;
        let dropped = |a: &GossipAgent| doors(a);
        let before = (dropped(&nodes[0]), dropped(&back));
        let stories = || format!("the first node {}, the restarted one {}", story(&nodes[0], &last), story(&back, &first));
        let told = stories();
        // Lost, or late? A request that is lost never reaches the handler, and a machine that stands still brings it after the caller's
        // limit: that one is waited for. One that was handled in the first half of the limit and not answered lost its reply.
        const LIMIT: Duration = Duration::from_secs(30);
        let (asked, had) = (std::time::Instant::now(), served.load(Ordering::SeqCst));
        let (from, to) = if to_it { (&nodes[0], &last) } else { (&back, &first) };
        let (in_time, handled) = tokio::join!(call(from, to, LIMIT), async {
            until(Duration::from_secs(150), || served.load(Ordering::SeqCst) > had).await.then(|| asked.elapsed())
        });
        let answered = in_time || handled.is_some_and(|after| after > LIMIT / 2);
        if asked.elapsed() > Duration::from_secs(4) { println!("SLOW: {n} nodes, round {round}: answered {in_time}, handled after {handled:?}"); }
        if !answered && !given_up(&before.0, &dropped(&nodes[0])) && !given_up(&before.1, &dropped(&back)) {
            lost.push(format!(
                "{n} nodes, round {round}, {} the restarted node; requests served by the fleet so far {}; before: {told}; after: {}",
                if to_it { "to" } else { "from" }, served.load(Ordering::SeqCst), stories(),
            ));
        }
        nodes.push(back);
        // Connected again before it goes down once more, as the fleet was at the start.
        let mut k = 0;
        assert!(until(Duration::from_secs(60), || {
            k += 1;
            for a in &nodes { let _ = a.kv().set(format!("up/{round}/{k}"), b"x".to_vec()); }
            nodes[..n - 1].iter().all(|a| connected(a, &last)) && nodes.iter().all(|a| a.peers().len() == n - 1)
        }).await, "the fleet of {n} never formed again");
    }
    for a in nodes { a.shutdown().await; }
    lost
}

/// Every size at once, `rounds` restarts each.
async fn first_calls_at_every_size(rounds: usize, backing_off: bool, down: Duration) {
    let runs: Vec<_> = SIZES.iter().map(|n| tokio::spawn(first_calls_lost(*n, rounds, backing_off, down))).collect();
    let mut lost = Vec::new();
    for r in runs { lost.extend(r.await.unwrap()); }
    assert!(lost.is_empty(), "LOST: {lost:?}");
}

/// **The first call to a node that restarted, and the first from it, are answered** (#746), in a fleet of two to six. The
/// others hold connections to its previous process, and a frame written into one of those is gone.
#[tokio::test(flavor = "multi_thread", worker_threads = 6)]
async fn the_first_call_after_a_restart_is_answered_at_every_fleet_size() {
    first_calls_at_every_size(4, false, Duration::ZERO).await;
}

/// **The same when every other node was refused while it was down** (#1187's review, `c14`): each writer backs off, so each
/// node leaves the frame to the others, and somebody has to carry it.
#[tokio::test(flavor = "multi_thread", worker_threads = 6)]
async fn the_first_call_after_a_restart_is_answered_when_every_writer_backs_off() {
    first_calls_at_every_size(4, true, Duration::ZERO).await;
}

/// **And when it was down for a while and is still a member**, with frames for it refused all the time. A writer that stopped
/// taking it for gone after five seconds lost the first call at four nodes and six.
#[tokio::test(flavor = "multi_thread", worker_threads = 6)]
async fn the_first_call_after_a_long_outage_is_answered_at_every_fleet_size() {
    first_calls_at_every_size(2, true, Duration::from_secs(8)).await;
}

/// **In a quiet fleet the first call by relay is answered**: the callee is outside the caller's forwarding set, and neither relay has a
/// link to it, as after an idle time. Nothing went wrong before their dials, so the call waits for them.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_first_call_by_relays_without_a_link_is_answered() {
    let ports: Vec<u16> = (0..4).map(|_| alloc_port()).collect();
    let mut nodes = Vec::new();
    for i in 0..4 { nodes.push(node(ports[i], &others(&ports, i), |c| c.health_check_interval_secs = 60).await); }
    assert!(until(Duration::from_secs(60), || nodes.iter().all(|a| a.peers().len() == 3)).await, "the fleet never formed");
    let (last, served) = (id(ports[3]), Arc::new(AtomicUsize::new(0)));
    serve(&nodes[3], &served);
    let set: Arc<[NodeId]> = vec![id(ports[1]), id(ports[2])].into();
    let mut lost = Vec::new();
    for round in 0..10 {
        nodes[0].peer_list_tx.send_if_modified(|l| **l != *set && { *l = Arc::clone(&set); true });
        for relay in &nodes[1..3] { mycelium_core::writer::retire_peer_writer(&relay.peer_writers, &last, Duration::from_secs(1)); }
        let linked = |n: &Arc<GossipAgent>| n.peer_writers.pin().get(&last).is_some_and(|e| e.is_live());
        assert!(until(Duration::from_secs(5), || !nodes[1..3].iter().any(linked)).await, "precondition: no relay has a link");
        if !call(&nodes[0], &last, Duration::from_secs(2)).await { lost.push(round); }
    }
    for a in nodes { a.shutdown().await; }
    assert!(lost.is_empty(), "LOST: the first call in rounds {lost:?} of 10");
}

/// Where the callee of [`restarts_under_calls`] is for its caller.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Callee {
    InTheSet,
    /// Outside the caller's forwarding set: each call leaves in two copies, one by each relay.
    Outside,
    OutsideAndSilent,
    OutsideNowAndThen,
}

/// Four nodes, of which the last restarts eight times under calls of the first. Returns the requests run by two processes, and all.
async fn restarts_under_calls(callee: Callee) -> (usize, usize) {
    use mycelium_core::writer::{test_dial_key, TEST_CONNECT_PAUSE_FROM_MS};
    let ports: Vec<u16> = (0..4).map(|_| alloc_port()).collect();
    let mut nodes = Vec::new();
    for i in 0..4 { nodes.push(node(ports[i], &others(&ports, i), |c| if i == 0 { c.health_check_interval_secs = 60; }).await); }
    assert!(until(Duration::from_secs(60), || nodes.iter().all(|a| a.peers().len() == 3)).await, "the fleet never formed");
    let last = id(ports[3]);
    // The forwarding set is this test's, and so is whether the caller can dial the callee.
    let keeper = (callee != Callee::InTheSet).then(|| {
        let (a, key) = (Arc::clone(&nodes[0]), test_dial_key(&nodes[0].task_ctx.kv_state.dropped_frames, &last.to_string()));
        let set: Arc<[NodeId]> = vec![id(ports[1]), id(ports[2])].into();
        let begun = std::time::Instant::now();
        tokio::spawn(async move { loop {
            a.peer_list_tx.send_if_modified(|l| **l != *set && { *l = Arc::clone(&set); true });
            let silent = match callee { Callee::Outside | Callee::InTheSet => false, Callee::OutsideAndSilent => begun.elapsed() > Duration::from_secs(2), Callee::OutsideNowAndThen => begun.elapsed().as_millis() / 700 % 2 == 1 };
            if silent { TEST_CONNECT_PAUSE_FROM_MS.pin().insert(key.clone(), 3_600_000); } else { TEST_CONNECT_PAUSE_FROM_MS.pin().remove(&key); }
            tokio::time::sleep(Duration::from_millis(5)).await;
        } })
    });
    let runs: Arc<std::sync::Mutex<std::collections::HashMap<Bytes, Vec<usize>>>> = Arc::default();
    let log = |on: &Arc<GossipAgent>, process: usize| {
        let mut rx = on.service().rpc_rx(ECHO);
        let (runs, on) = (Arc::clone(&runs), Arc::clone(on));
        tokio::spawn(async move {
            while let Some(r) = rx.recv().await {
                runs.lock().unwrap().entry(r.payload()).or_default().push(process);
                on.service().rpc_respond(&r, r.payload());
            }
        });
    };
    let mut b = nodes.pop().unwrap();
    log(&b, 0);
    let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let callers: Vec<_> = (0..8).map(|w| {
        let (a, to, stop) = (Arc::clone(&nodes[0]), last.clone(), Arc::clone(&stop));
        tokio::spawn(async move {
            let mut k = 0u64;
            while !stop.load(Ordering::Relaxed) {
                k += 1;
                let _ = a.service().rpc_call(to.clone(), ECHO, Bytes::from(format!("{w}/{k}")), Duration::from_millis(400)).await;
                tokio::time::sleep(Duration::from_millis(3)).await;
            }
        })
    }).collect();
    for process in 1..=8 {
        // Each process runs something before it goes, and goes soon.
        let ran = |p: usize| runs.lock().unwrap().values().filter(|v| v.contains(&p)).count();
        assert!(until(Duration::from_secs(60), || ran(process - 1) > 20).await, "{callee:?}: process {} runs requests", process - 1);
        b.shutdown().await;
        b = node(ports[3], &others(&ports, 3), |_| {}).await;
        log(&b, process);
    }
    stop.store(true, Ordering::Relaxed);
    for c in callers { c.await.unwrap(); }
    if let Some(k) = keeper { k.abort(); }
    b.shutdown().await;
    for a in nodes { a.shutdown().await; }
    let runs = runs.lock().unwrap();
    (runs.values().filter(|v| v.len() > 1).count(), runs.len())
}

/// **Nor when a node restarts again and again under calls** (#1187's review, `c1`). Four nodes, so the caller has two relays;
/// each process lives for less than a second, so its writers are between dials much of the time, and a copy kept waiting
/// beside one a relay took would meet the next process: 17 930 of 49 382 requests ran twice under such a rule.
#[tokio::test(flavor = "multi_thread", worker_threads = 6)]
async fn no_request_runs_in_two_processes_of_a_node_that_keeps_restarting() {
    let (twice, of) = restarts_under_calls(Callee::InTheSet).await;
    assert_eq!(twice, 0, "TWICE: {twice} of {of} requests");
}

/// **Nor when the callee is outside the caller's forwarding set**, where each call goes by two relays. #1187 ran 1 210 of some 11 000 such
/// requests twice under load, 21 to 71 in a run that ran any: a relay's writer kept them until its next dial, and the callee's
/// next process ran what the last one had run by the other relay. Three fleets at once.
#[tokio::test(flavor = "multi_thread", worker_threads = 6)]
async fn no_request_by_two_relays_runs_in_two_processes_of_a_node_that_keeps_restarting() {
    let runs = [Callee::Outside, Callee::OutsideAndSilent, Callee::OutsideNowAndThen, Callee::Outside, Callee::OutsideAndSilent, Callee::OutsideNowAndThen]
        .map(|c| (c, tokio::spawn(restarts_under_calls(c))));
    let mut wrong = Vec::new();
    for (c, r) in runs {
        let (twice, of) = r.await.unwrap();
        if twice > 0 { wrong.push(format!("{c:?}: {twice} of {of}")); }
    }
    assert!(wrong.is_empty(), "TWICE: {wrong:?}");
}

/// **A request is run by one process of a node that restarts, whatever road it took** (#1187's review, `c10`). A cannot dial
/// B — its dials end at their bound — and C relays; B restarts at the moment A's road heals. A's writer must not hand the
/// next process what C delivered to the last.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_request_a_relay_delivered_is_not_run_again_when_the_road_heals() {
    use mycelium_core::writer::{evict_peer_writer, test_dial_key, TEST_CONNECT_PAUSE_FROM_MS};
    let (pa, pb, pc) = (alloc_port(), alloc_port(), alloc_port());
    let c = node(pc, &[], |_| {}).await;
    let a = node(pa, &[id(pc)], |c| c.handshake_timeout_ms = 200).await;
    let runs: Arc<std::sync::Mutex<std::collections::HashMap<Bytes, Vec<usize>>>> = Arc::default();
    let log = |on: &Arc<GossipAgent>, process: usize| {
        let mut rx = on.service().rpc_rx(ECHO);
        let runs = Arc::clone(&runs);
        tokio::spawn(async move { while let Some(r) = rx.recv().await { runs.lock().unwrap().entry(r.payload()).or_default().push(process); } });
    };
    let mut b = node(pb, &[id(pc)], |_| {}).await;
    log(&b, 0);
    assert!(until(Duration::from_secs(60), || a.peers().len() == 2).await);
    let key = test_dial_key(&a.task_ctx.kv_state.dropped_frames, &id(pb).to_string());
    let mut n = 0u64;
    let mut request = || {
        n += 1;
        let payload = Bytes::from([n.to_le_bytes(), n.to_le_bytes()].concat());
        let _ = a.mesh().emit(ECHO, crate::signal::SignalScope::Individual(id(pb)), payload);
    };
    for process in 1..=6 {
        TEST_CONNECT_PAUSE_FROM_MS.pin().insert(key.clone(), 3_600_000);
        evict_peer_writer(&a.peer_writers, &id(pb));
        // Requests until A's dials have ended at their bound and C has carried some.
        let before = runs.lock().unwrap().len();
        assert!(until(Duration::from_secs(20), || {
            request();
            a.writer_backing_off(&id(pb)) && runs.lock().unwrap().len() > before + 20
        }).await, "precondition: A backs off and C relays");
        TEST_CONNECT_PAUSE_FROM_MS.pin().remove(&key);
        b.shutdown().await;
        b = node(pb, &[id(pc)], |_| {}).await;
        log(&b, process);
        let ran = || runs.lock().unwrap().values().filter(|v| v.contains(&process)).count();
        assert!(until(Duration::from_secs(20), || { request(); ran() > 20 }).await, "the new process runs requests");
    }
    let twice: Vec<_> = runs.lock().unwrap().iter().filter(|(_, v)| v.len() > 1).map(|(k, v)| (k.clone(), v.clone())).collect();
    let run = runs.lock().unwrap().len();
    for x in [&a, &b, &c] { x.shutdown().await; }
    assert!(twice.is_empty(), "TWICE: {} of {run} requests, e.g. {:?}", twice.len(), &twice[..twice.len().min(3)]);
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
pub(crate) async fn next_reply(s: &mut tokio::net::TcpStream) -> Bytes {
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

pub(crate) async fn send(s: &mut tokio::net::TcpStream, m: &WireMessage) {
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
        ttl: 5, nonce: 7701, from: 1, to: 0, sender: caller.clone(), scope: crate::signal::SignalScope::Individual(b.node_id().clone()),
        kind: Arc::from(ECHO), payload: Bytes::from_static(b"\x01\0\0\0\0\0\0\0hello"), hlc_seq: None,
    }).await;
    assert!(until(Duration::from_secs(20), || served.load(Ordering::SeqCst) == 1).await, "the provider ran the request");
    assert!(b.peers().is_empty(), "precondition: the provider has not heard of its caller");
    // A frame for another node whose hops end here is lost here, and counted by name.
    let hops = || b.task_ctx.transport_bounds.individual_drops.at(mycelium_core::bounds::IndividualDoor::HopsSpent);
    send(&mut out, &WireMessage::Signal {
        ttl: 1, nonce: 7703, from: 1, to: 1, sender: caller.clone(), scope: crate::signal::SignalScope::Individual(id(1)),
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
            ttl: 5, nonce, from: 1, to: 0, sender: id(1), scope: crate::signal::SignalScope::Individual(b.node_id().clone()),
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
