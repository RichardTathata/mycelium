//! #917: a seed every node bootstraps to keeps an inbound path once SWIM's bootstrap de-pin has run.
//!
//! Every node of a 14-node mesh bootstraps to node 0. Once a node knows more than `k + k/3` peers (13 > 8 + 2 here) the
//! health monitor de-pins its bootstrap peers from the active set — the set that is also the node's forwarding set. Before
//! the fix every node de-pinned node 0, so node 0 sat in no node's forwarding set: neither a Cluster nor an Individual
//! signal reached it, and a ballot it proposed timed out with no votes. The test waits structurally until the de-pin has
//! run on every node (`GossipAgent::depin_rounds`, two ticks so the second publish is the de-pinned one), then sends.
//! A signal sent just after the mesh settles passes either way; only one sent after the de-pin tests the defect.
#![cfg(test)]

use crate::consensus::{ConsensusConfig, ConsensusResult};
use crate::test_util::alloc_port;
use crate::{GossipAgent, GossipConfig, NodeId, SignalScope};
use bytes::Bytes;
use std::sync::atomic::Ordering;
use std::{sync::Arc, time::Duration};

async fn until(within: Duration, mut f: impl FnMut() -> bool) -> bool {
    let deadline = tokio::time::Instant::now() + within;
    while tokio::time::Instant::now() < deadline {
        if f() {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    f()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
async fn a_shared_seed_receives_signals_and_commits_its_ballot_after_the_depin() {
    const N: usize = 14;
    let ports: Vec<u16> = (0..N).map(|_| alloc_port()).collect();
    let ids: Vec<NodeId> = ports.iter().map(|p| NodeId::new("127.0.0.1", *p).unwrap()).collect();
    let mut agents = Vec::new();
    for i in 0..N {
        let mut cfg = GossipConfig::default();
        cfg.bind_port = ports[i];
        cfg.bootstrap_peers = if i == 0 { vec![] } else { vec![ids[0].clone()] };
        cfg.health_check_max_jitter_ms = 50;
        assert!(cfg.swim_failure_detector, "the de-pin runs under SWIM, the default");
        agents.push(Arc::new(GossipAgent::new(ids[i].clone(), cfg)));
    }
    for a in &agents {
        a.start().await.unwrap();
    }
    // A consensus listener and a signal tap on every node, before anything is sent.
    let _listeners: Vec<_> =
        agents.iter().map(|a| a.consensus().start_consensus_listener(ConsensusConfig::default())).collect();
    let mut taps: Vec<_> =
        agents.iter().map(|a| a.task_ctx.signal_handlers.register_tap(Arc::from("seed917"), 1024)).collect();

    // Full membership everywhere, then the de-pin's precondition holds on every node.
    let k = mycelium_core::config::resolved_fanout(0, 0, N - 1);
    assert!(N - 1 > k + k / 3, "N={N} must exceed the de-pin threshold (k={k})");
    assert!(
        until(Duration::from_secs(60), || agents.iter().all(|a| a.peers().len() == N - 1)).await,
        "membership never converged",
    );
    // Structural: the de-pin has run on every node, twice — the second tick's publish is a de-pinned set.
    let rounds_at = |a: &GossipAgent| a.depin_rounds.load(Ordering::Relaxed);
    let base: Vec<u64> = agents.iter().map(|a| rounds_at(a)).collect();
    assert!(
        until(Duration::from_secs(60), || agents.iter().zip(&base).all(|(a, b)| rounds_at(a) >= b + 2)).await,
        "the de-pin never ran on every node",
    );

    let in_degree = |j: usize| agents.iter().filter(|a| a.peer_list_tx.borrow().contains(&ids[j])).count();
    assert!(in_degree(0) >= 1, "the seed is in no node's forwarding set after the de-pin (#917)");
    // Which nodes hold it: every keeper by rendezvous rank — exactly `BOOTSTRAP_KEEPERS` here, as the views agree.
    let keepers: Vec<usize> = (1..N)
        .filter(|i| {
            let view: ahash::AHashSet<NodeId> = agents[*i].peers().into_iter().collect();
            crate::agent::tasks::keeps_bootstrap_route(&ids[*i], &ids[0], &view, crate::agent::tasks::BOOTSTRAP_KEEPERS)
        })
        .collect();
    assert_eq!(keepers.len(), crate::agent::tasks::BOOTSTRAP_KEEPERS, "agreeing views name exactly the keepers");
    for i in &keepers {
        assert!(agents[*i].peer_list_tx.borrow().contains(&ids[0]), "keeper {i} does not forward to the seed");
    }

    // Signals to the seed: Cluster and Individual. The control: an Individual one to an ordinary node.
    //
    // A received Cluster signal is admitted with a probability set by the receiver's fill (#973's wiki note), and a
    // 14-node mesh's gossip shards are not empty, so one Cluster signal can be shed at a hop and miss a node or two
    // with nothing wrong. The property is that the seed is reachable at all after the de-pin: before #917's fix no
    // frame of any scope reached it, whatever was sent. So a fresh Cluster signal (a new nonce, a new roll) is sent
    // each round until every node holds one, inside the same 15 s deadline; a seed in no forwarding set still gets none.
    let src = N - 1;
    assert!(agents[src].mesh().emit("seed917", SignalScope::Individual(ids[0].clone()), Bytes::from_static(b"to-seed")));
    assert!(agents[src].mesh().emit("seed917", SignalScope::Individual(ids[3].clone()), Bytes::from_static(b"to-3")));
    let mut got: Vec<Vec<String>> = vec![Vec::new(); N];
    let has = |g: &Vec<String>, p: &str| g.iter().any(|x| x == p);
    let has_cluster = |g: &Vec<String>| g.iter().any(|x| x.starts_with("cluster"));
    let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
    let mut rounds = 0u32;
    loop {
        rounds += 1;
        let payload = Bytes::from(format!("cluster-{rounds}"));
        assert!(agents[src].mesh().emit("seed917", SignalScope::Cluster, payload));
        let left = deadline.saturating_duration_since(tokio::time::Instant::now());
        let done = until(left.min(Duration::from_secs(1)), || {
            for (i, t) in taps.iter_mut().enumerate() {
                while let Ok(s) = t.try_recv() {
                    got[i].push(String::from_utf8_lossy(&s.payload).into_owned());
                }
            }
            has(&got[3], "to-3")
                && has(&got[0], "to-seed")
                && got.iter().enumerate().all(|(i, g)| i == src || has_cluster(g))
        })
        .await;
        if done || tokio::time::Instant::now() >= deadline {
            break;
        }
    }
    assert!(has(&got[3], "to-3"), "control: an Individual signal to node 3 was lost");
    assert!(has_cluster(&got[0]), "the seed received no Cluster signal in {rounds} rounds (#917); got {:?}", got[0]);
    assert!(has(&got[0], "to-seed"), "the seed received no Individual signal (#917); got {:?}", got[0]);
    let reached = got.iter().enumerate().filter(|(i, g)| *i != src && has_cluster(g)).count();
    assert_eq!(reached, N - 1, "a Cluster signal reached {reached} of {} in {rounds} rounds", N - 1);

    // A ballot the seed proposes needs the votes of the others to reach it.
    let cfg = ConsensusConfig { phase1_timeout: Duration::from_secs(2), max_ballots: 3, ..ConsensusConfig::default() };
    let r0 = agents[0].consensus().cluster_propose("seed917/seed", Bytes::from_static(b"v"), cfg.clone()).await;
    assert!(matches!(r0, ConsensusResult::Committed { .. }), "the seed's own ballot did not commit (#917): {r0:?}");
    let r3 = agents[3].consensus().cluster_propose("seed917/n3", Bytes::from_static(b"v"), cfg).await;
    assert!(matches!(r3, ConsensusResult::Committed { .. }), "control: node 3's ballot did not commit: {r3:?}");

    for a in agents {
        a.shutdown().await;
    }
}

/// #917's detector, the node's reading about itself: `inbound_signal_silent_rounds` rises while no peer forwards a
/// signal frame to this node, and resets once one does. Two nodes, a 1 s health tick; node B sends nothing until A's
/// streak is at least 2, then sends until A reads 0. Structural polls only.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_node_reads_its_own_inbound_silence_and_its_end() {
    let (pa, pb) = (alloc_port(), alloc_port());
    let (na, nb) = (NodeId::new("127.0.0.1", pa).unwrap(), NodeId::new("127.0.0.1", pb).unwrap());
    let mk = |port: u16, me: &NodeId, boot: Vec<NodeId>| {
        let mut cfg = GossipConfig::default();
        cfg.bind_port = port;
        cfg.bootstrap_peers = boot;
        cfg.health_check_interval_secs = 1;
        cfg.health_check_max_jitter_ms = 50;
        Arc::new(GossipAgent::new(me.clone(), cfg))
    };
    let a = mk(pa, &na, vec![]);
    let b = mk(pb, &nb, vec![na.clone()]);
    a.start().await.unwrap();
    b.start().await.unwrap();
    assert!(until(Duration::from_secs(30), || a.peers().contains(&nb) && b.peers().contains(&na)).await, "no mesh");

    assert!(
        until(Duration::from_secs(30), || a.system_stats().inbound_signal_silent_rounds >= 2).await,
        "A's silent streak never rose while nothing was sent to it: {}",
        a.system_stats().inbound_signal_silent_rounds,
    );
    let mut sent = 0u64;
    let ended = {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
        let mut ok = false;
        while tokio::time::Instant::now() < deadline {
            let _ = b.mesh().emit("seed917.silence", SignalScope::Cluster, Bytes::from(sent.to_be_bytes().to_vec()));
            sent += 1;
            if a.system_stats().inbound_signal_silent_rounds == 0 { ok = true; break; }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        ok
    };
    assert!(ended, "A's silent streak did not reset once B forwarded to it");
    a.shutdown().await;
    b.shutdown().await;
}

/// How many of `agents` have `who` in their forwarding set.
fn forward_to(agents: &[Arc<GossipAgent>], who: &NodeId) -> usize {
    agents.iter().filter(|a| a.peer_list_tx.borrow().contains(who)).count()
}

/// A fleet of fourteen on a 1 s tick whose members have all given their seed (node 0) up, as when the nearest ones have lost it
/// from their views. Returned once the de-pin has run on each.
async fn a_seed_nobody_keeps() -> (Vec<Arc<GossipAgent>>, Vec<NodeId>) {
    const N: usize = 14;
    let ids: Vec<NodeId> = (0..N).map(|_| NodeId::new("127.0.0.1", alloc_port()).unwrap()).collect();
    let mut agents = Vec::new();
    for i in 0..N {
        let mut cfg = GossipConfig::default();
        cfg.bind_port = ids[i].to_socket_addr().port();
        cfg.bootstrap_peers = if i == 0 { vec![] } else { vec![ids[0].clone()] };
        cfg.health_check_interval_secs = 1;
        cfg.health_check_max_jitter_ms = 50;
        crate::agent::tasks::TEST_NO_KEEPERS.pin().insert(ids[i].to_string());
        agents.push(Arc::new(GossipAgent::new(ids[i].clone(), cfg)));
    }
    for a in &agents { a.start().await.unwrap(); }
    // Nobody asks while the fleet forms.
    let seen = std::cell::RefCell::new(vec![0u64; N]);
    let began = std::time::Instant::now();
    let watch = || for (i, a) in agents.iter().enumerate() {
        let n = a.system_stats().inbound_route_asked;
        if n > seen.borrow()[i] {
            seen.borrow_mut()[i] = n;
            assert_eq!(i, 0, "NOISE: node {i} asked {:?} after the start, and {} forward to it", began.elapsed(), forward_to(&agents, &ids[i]));
        }
    };
    assert!(until(Duration::from_secs(60), || { watch(); agents.iter().all(|a| a.peers().len() == N - 1) }).await, "membership never converged");
    let base: Vec<u64> = agents.iter().map(|a| a.depin_rounds.load(Ordering::Relaxed)).collect();
    assert!(until(Duration::from_secs(60), || { watch(); agents.iter().zip(&base).all(|(a, b)| a.depin_rounds.load(Ordering::Relaxed) >= b + 2) }).await, "no de-pin");
    (agents, ids)
}

/// **A seed that nobody forwards to asks, and hears again** (#922). The others signal and write twice a second for 60 s.
#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
async fn a_seed_nobody_forwards_to_asks_for_a_route_and_hears_again() {
    let (agents, ids) = a_seed_nobody_keeps().await;
    let mut tap = agents[0].task_ctx.signal_handlers.register_tap(Arc::from("seed922"), 4096);
    let mut heard = [false; 60];
    let before: Vec<u64> = agents.iter().map(|a| a.system_stats().inbound_route_asked).collect();
    for t in 0..600u32 {
        if t % 5 == 0 {
            let from = &agents[1 + (t as usize / 5) % 13];
            assert!(from.mesh().emit("seed922", SignalScope::Cluster, Bytes::from(t.to_be_bytes().to_vec())));
            let _ = from.kv().set(format!("seed922/{t}"), t.to_be_bytes().to_vec());
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
        while tap.try_recv().is_ok() { heard[t as usize / 10] = true; }
    }
    let s = agents[0].system_stats();
    let deaf = heard.iter().skip(10).filter(|h| !**h).count();
    println!("MEASURED a seed nobody keeps: asked {}, helped {}, deaf in {deaf} of the last 50 s; {}", s.inbound_route_asked, s.inbound_route_helped,
        heard.iter().map(|h| if *h { '#' } else { '.' }).collect::<String>());
    let others: Vec<(usize, usize)> = (1..agents.len()).filter(|i| agents[*i].system_stats().inbound_route_asked > before[*i]).map(|i| (i, forward_to(&agents, &ids[i]))).collect();
    for a in agents { a.shutdown().await; }
    assert!(s.inbound_route_asked >= 1 && s.inbound_route_helped >= 1, "asked {}, helped {}", s.inbound_route_asked, s.inbound_route_helped);
    assert!(deaf <= 20, "DEAF: in {deaf} of 50 s");
    assert!(others.is_empty(), "NOISE: a node that is forwarded to asked: (node, how many forward to it) {others:?}");
}

/// **An idle fleet pays three links for a seed that nobody keeps, and none for anyone else**, however long it lasts: silence alone is no
/// evidence, and the library's own heartbeats, one a node every ten seconds, reach every node by frame but that seed.
#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
async fn an_idle_fleet_pays_three_links_for_a_seed_nobody_keeps() {
    let (agents, ids) = a_seed_nobody_keeps().await;
    let holding = || forward_to(&agents[1..], &ids[0]);
    let mut asked: Vec<u64> = agents.iter().map(|a| a.system_stats().inbound_route_asked).collect();
    let mut noise = Vec::new();
    let (mut most, mut held) = (0, 0);
    for _ in 0..600 {
        let now = holding();
        most = most.max(now);
        held += usize::from(now > 0);
        for i in 1..agents.len() {
            let n = agents[i].system_stats().inbound_route_asked;
            if n > asked[i] { asked[i] = n; noise.push((i, forward_to(&agents, &ids[i]))); }
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let stats: Vec<_> = agents.iter().map(|a| { let s = a.system_stats(); (s.inbound_route_asked, s.inbound_route_helped) }).collect();
    println!("MEASURED an idle fleet for 60 s: (asked, helped) {stats:?}, at most {most} keep the seed, somebody did for {} s", held / 10);
    for a in agents { a.shutdown().await; }
    assert!(stats[0].0 >= 1 && stats[0].1 >= 1, "the seed misses the heartbeats, and asks: {stats:?}");
    assert!(noise.is_empty(), "NOISE: a node that is forwarded to asked: (node, how many forward to it) {noise:?}");
    assert!(most <= mycelium_core::route_ask::ASKED, "MORE: {most} keep the seed");
}

/// **A member asks for itself only**: a request that names another host, or a node that is no member, keeps nobody. One that names
/// the sender's own host does, and no handler sees any of them.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_route_is_kept_for_a_member_that_asks_itself() {
    use mycelium_core::framing::{write_frame, WireMessage};
    let me = NodeId::new("127.0.0.1", alloc_port()).unwrap();
    let mut cfg = GossipConfig::default();
    cfg.bind_port = me.to_socket_addr().port();
    cfg.health_check_interval_secs = 60;
    let a = Arc::new(GossipAgent::new(me.clone(), cfg));
    a.start().await.unwrap();
    let mut tap = a.task_ctx.signal_handlers.register_tap(Arc::from(mycelium_core::route_ask::ROUTE_ASK), 16);
    let (own, elsewhere, stranger) = (NodeId::new("127.0.0.1", alloc_port()).unwrap(), NodeId::new("127.0.0.2", 4000).unwrap(), NodeId::new("127.0.0.1", alloc_port()).unwrap());
    for p in [&own, &elsewhere] { a.peers.pin().insert(p.clone(), std::time::Instant::now()); }
    let mut s = tokio::net::TcpStream::connect(me.to_socket_addr()).await.unwrap();
    // The node itself among them: in plaintext anybody on its host can name it.
    a.peers.pin().insert(me.clone(), std::time::Instant::now());
    for (n, who) in [&elsewhere, &stranger, &me, &own].into_iter().enumerate() {
        let ask = WireMessage::Signal {
            ttl: 5, nonce: 922_000 + n as u64, from: 1, to: 0, sender: who.clone(), scope: SignalScope::Individual(me.clone()),
            kind: Arc::from(mycelium_core::route_ask::ROUTE_ASK), payload: Bytes::copy_from_slice(&6u32.to_le_bytes()), hlc_seq: None,
        };
        write_frame(&mut s, &mycelium_core::codec::wire_to_bytes(&ask)).await.unwrap();
    }
    let askers = &a.task_ctx.transport_bounds.route_asks.askers;
    let mut kept = Vec::new();
    // Read in order on one connection, so the last one's effect shows that the others were judged.
    assert!(until(Duration::from_secs(10), || { kept = askers.tick(); !kept.is_empty() }).await, "LOST: a member's own request");
    assert_eq!(kept, [own], "FORGED: a route kept for another than the asker");
    assert!(tap.try_recv().is_err(), "a handler saw it");
    a.shutdown().await;
}

/// **A call its sender brings here itself does not say that anyone forwards to this node**, one that another brought does: a seed that many
/// call would otherwise never ask.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_call_brought_straight_does_not_count_as_forwarded() {
    use mycelium_core::framing::{write_frame, WireMessage};
    let me = NodeId::new("127.0.0.1", alloc_port()).unwrap();
    let mut cfg = GossipConfig::default();
    cfg.bind_port = me.to_socket_addr().port();
    cfg.health_check_interval_secs = 60;
    let a = Arc::new(GossipAgent::new(me.clone(), cfg));
    a.start().await.unwrap();
    let mut heard = a.mesh().signal_rx("t.call");
    let (own, elsewhere) = (NodeId::new("127.0.0.1", alloc_port()).unwrap(), NodeId::new("127.0.0.2", 4000).unwrap());
    let mut s = tokio::net::TcpStream::connect(me.to_socket_addr()).await.unwrap();
    let frames = || a.task_ctx.transport_bounds.route_asks.frames.load(Ordering::Relaxed);
    let mut counted = Vec::new();
    for (n, who) in [&own, &elsewhere].into_iter().enumerate() {
        let before = frames();
        let call = WireMessage::Signal {
            ttl: 5, nonce: 923_000 + n as u64, from: 1, to: 0, sender: who.clone(), scope: SignalScope::Individual(me.clone()),
            kind: Arc::from("t.call"), payload: Bytes::new(), hlc_seq: None,
        };
        write_frame(&mut s, &mycelium_core::codec::wire_to_bytes(&call)).await.unwrap();
        // Counted before it is delivered.
        tokio::time::timeout(Duration::from_secs(10), heard.recv()).await.expect("the call arrives").unwrap();
        counted.push(frames() - before);
    }
    a.shutdown().await;
    assert_eq!(counted, [0, 1], "HIDDEN: a caller's own call, then one that another brought");
}

/// **A node that joins a settled fleet hears it, without SWIM too** (#922). Nothing is shuffled there, so once every member's forwarding set is full a
/// newcomer stays in none of them: it gets no fleet-wide signal, for good. The seed is no such case without SWIM: nobody takes it out.
#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
async fn a_node_that_joins_a_settled_fleet_without_swim_is_forwarded_to() {
    const N: usize = 14;
    let ids: Vec<NodeId> = (0..=N).map(|_| NodeId::new("127.0.0.1", alloc_port()).unwrap()).collect();
    let make = |i: usize| {
        let mut cfg = GossipConfig::default();
        cfg.bind_port = ids[i].to_socket_addr().port();
        cfg.bootstrap_peers = if i == 0 { vec![] } else { vec![ids[0].clone()] };
        cfg.health_check_interval_secs = 1;
        cfg.health_check_max_jitter_ms = 50;
        cfg.swim_failure_detector = false;
        Arc::new(GossipAgent::new(ids[i].clone(), cfg))
    };
    let mut agents: Vec<_> = (0..N).map(make).collect();
    for a in &agents { a.start().await.unwrap(); }
    assert!(until(Duration::from_secs(60), || agents.iter().all(|a| a.peers().len() == N - 1)).await, "membership never converged");
    assert!(until(Duration::from_secs(60), || agents.iter().all(|a| a.peer_list_tx.borrow().len() >= 8)).await, "the sets never filled");
    let mut seed = usize::MAX;
    for _ in 0..100 { seed = seed.min(forward_to(&agents, &ids[0])); tokio::time::sleep(Duration::from_millis(100)).await; }
    agents.push(make(N));
    let (late, others) = (Arc::clone(&agents[N]), agents[..N].to_vec());
    let mut tap = late.task_ctx.signal_handlers.register_tap(Arc::from("seed922"), 4096);
    late.start().await.unwrap();
    let joined = std::time::Instant::now();
    let (mut heard, mut line) = (None, String::new());
    for t in 0..400u32 {
        if t % 5 == 0 {
            let from = &others[1 + (t as usize / 5) % (N - 1)];
            let _ = from.mesh().emit("seed922", SignalScope::Cluster, Bytes::from(t.to_be_bytes().to_vec()));
            let _ = from.kv().set(format!("seed922/{t}"), t.to_be_bytes().to_vec());
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
        let mut now = false;
        while tap.try_recv().is_ok() { now = true; }
        if now && heard.is_none() { heard = Some(joined.elapsed()); }
        if t % 10 == 9 { line.push(char::from_digit(forward_to(&others, &ids[N]).min(9) as u32, 10).unwrap()); }
    }
    let (kept, s) = (forward_to(&others, &ids[N]), late.system_stats());
    println!("MEASURED without SWIM: the seed stands in {seed} sets of {} at least; a newcomer heard the fleet after {heard:?}, asked {}, and stands in {line} sets, second by second", N - 1, s.inbound_route_asked);
    for a in agents { a.shutdown().await; }
    assert!(seed >= 1, "the seed was left out");
    assert!(heard.is_some() && kept >= 1, "DEAF: nobody forwards to a node that joined 40 s ago");
}

/// **Ten nodes that join a fleet of fourteen at once all hear it, and no forwarding set grows beyond its bound** (#922): without SWIM, with two configured
/// peers, which every node that was there before keeps.
#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
async fn ten_nodes_that_join_at_once_without_swim_all_hear_the_fleet() {
    const OLD: usize = 14;
    const ALL: usize = 24;
    let ids: Vec<NodeId> = (0..ALL).map(|_| NodeId::new("127.0.0.1", alloc_port()).unwrap()).collect();
    let agents: Vec<_> = (0..ALL).map(|i| {
        let mut cfg = GossipConfig::default();
        cfg.bind_port = ids[i].to_socket_addr().port();
        cfg.bootstrap_peers = ids[..2].iter().filter(|p| **p != ids[i]).cloned().collect();
        cfg.health_check_interval_secs = 1;
        cfg.health_check_max_jitter_ms = 50;
        cfg.swim_failure_detector = false;
        // The bound stays what it is when the fleet grows, so that no place comes free by itself.
        cfg.max_active_connections = 8;
        Arc::new(GossipAgent::new(ids[i].clone(), cfg))
    }).collect();
    for a in &agents[..OLD] { a.start().await.unwrap(); }
    assert!(until(Duration::from_secs(60), || agents[..OLD].iter().all(|a| a.peers().len() == OLD - 1 && a.peer_list_tx.borrow().len() == 8)).await, "the fourteen never settled");
    let mut taps: Vec<_> = agents[OLD..].iter().map(|a| a.task_ctx.signal_handlers.register_tap(Arc::from("join922"), 4096)).collect();
    for a in &agents[OLD..] { a.start().await.unwrap(); }
    let joined = std::time::Instant::now();
    let (mut heard, mut largest, mut without) = (vec![None; ALL - OLD], 0, 0);
    for t in 0..600u32 {
        if t % 5 == 0 {
            let from = &agents[(t as usize / 5) % OLD];
            let _ = from.mesh().emit("join922", SignalScope::Cluster, Bytes::from(t.to_be_bytes().to_vec()));
            let _ = from.kv().set(format!("join922/{t}"), t.to_be_bytes().to_vec());
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
        for (tap, h) in taps.iter_mut().zip(heard.iter_mut()) {
            while tap.try_recv().is_ok() { h.get_or_insert(joined.elapsed().as_millis()); }
        }
        largest = largest.max(agents.iter().map(|a| a.peer_list_tx.borrow().len()).max().unwrap_or(0));
        without += agents[..OLD].iter().enumerate().filter(|(i, a)| (0..2).any(|s| s != *i && !a.peer_list_tx.borrow().contains(&ids[s]))).count();
    }
    let late = heard.iter().flatten().max().copied();
    let degree: Vec<usize> = ids[OLD..].iter().map(|p| forward_to(&agents, p)).collect();
    println!("MEASURED ten join fourteen without SWIM: {} heard, the last after {late:?} ms of {heard:?}; the largest set {largest}; {degree:?} forward to each at the end; \
        looks at a set without a configured peer {without}", heard.iter().flatten().count());
    for a in agents { a.shutdown().await; }
    assert!(heard.iter().all(Option::is_some), "DEAF: {heard:?}");
    assert!(late.unwrap() < 30_000, "LATE: {late:?} ms");
    assert!(largest <= 8, "GROWN: a set of {largest}");
    assert_eq!(without, 0, "PUSHED OUT: a configured peer");
}

/// **Configured peers that are gone take no place from those that live** (#922's review), without SWIM: a node whose file names ten dead peers and one that
/// lives forwards to eight live ones. And a configured peer that was away is forwarded to again when it is back. Seen failing first: the dead kept their places,
/// and that node forwarded to one live peer or none.
#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
async fn configured_peers_that_are_gone_keep_no_place_without_swim() {
    const N: usize = 14;
    let ids: Vec<NodeId> = (0..N).map(|_| NodeId::new("127.0.0.1", alloc_port()).unwrap()).collect();
    let dead: Vec<NodeId> = (0..10).map(|_| NodeId::new("127.0.0.1", alloc_port()).unwrap()).collect();
    let make = |i: usize| {
        let mut cfg = GossipConfig::default();
        cfg.bind_port = ids[i].to_socket_addr().port();
        // Two seeds; the last node's file names the dead as well.
        cfg.bootstrap_peers = ids[..2].iter().filter(|p| **p != ids[i]).cloned().collect();
        if i == N - 1 { cfg.bootstrap_peers = dead.iter().chain([&ids[0]]).cloned().collect(); }
        cfg.health_check_interval_secs = 1;
        cfg.health_check_max_jitter_ms = 50;
        cfg.reconnect_backoff_secs = 1;
        cfg.swim_failure_detector = false;
        Arc::new(GossipAgent::new(ids[i].clone(), cfg))
    };
    let mut agents: Vec<_> = (0..N).map(make).collect();
    for a in &agents { a.start().await.unwrap(); }
    let live = |a: &GossipAgent| a.peer_list_tx.borrow().iter().filter(|p| !dead.contains(p)).count();
    let all_known = until(Duration::from_secs(60), || agents.iter().all(|a| a.peers().len() >= N - 1)).await;
    let mends = until(Duration::from_secs(15), || live(&agents[N - 1]) >= 8).await;
    let set = agents[N - 1].peer_list_tx.borrow().len();
    let living = live(&agents[N - 1]);

    // The second seed goes for longer than a peer may be silent, and comes back. That the others drop it meanwhile is not asked here: they tell each other of it.
    agents[1].shutdown().await;
    tokio::time::sleep(Duration::from_secs(8)).await;
    agents[1] = make(1);
    let mut tap = agents[1].task_ctx.signal_handlers.register_tap(Arc::from("back922"), 4096);
    agents[1].start().await.unwrap();
    let back = std::time::Instant::now();
    let mut heard = None;
    while heard.is_none() && back.elapsed() < Duration::from_secs(20) {
        let _ = agents[3].mesh().emit("back922", SignalScope::Cluster, Bytes::new());
        tokio::time::sleep(Duration::from_millis(200)).await;
        if tap.try_recv().is_ok() { heard = Some(back.elapsed()); }
    }
    let stands = agents.iter().enumerate().filter(|(i, a)| *i != 1 && a.peer_list_tx.borrow().contains(&ids[1])).count();
    println!("MEASURED ten dead peers in the file: {living} live of a set of {set}; a seed that came back heard the fleet after {heard:?} and stands in {stands} sets");
    for a in agents { a.shutdown().await; }
    assert!(all_known, "precondition: the fleet forms");
    assert!(mends && set <= 8, "DEAD: {living} live ones in a set of {set}");
    assert!(heard.is_some() && stands >= 1, "LOST: a seed that came back");
}
