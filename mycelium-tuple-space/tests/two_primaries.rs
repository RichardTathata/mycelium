//! Issue #1176, the tuple space's form: two primaries of one namespace become one, and the hand-over loses nothing that
//! was accepted, brings back nothing that was completed, and keeps each lane's order. The blackboard's twin of this file
//! has the reasoning; the cases here add what only the space has: lanes, keys, `complete` and parked takes.

use bytes::Bytes;
use mycelium::capability::CapFilter;
use mycelium::{GossipAgent, GossipConfig, NodeId};
use mycelium_tuple_space::{TupleConfig, TupleError, TupleRole, TupleSpace};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

const REFRESH: Duration = Duration::from_millis(400);

async fn agent_at(id: &NodeId, peers: &[&NodeId]) -> Arc<GossipAgent> {
    let mut cfg = GossipConfig::default();
    cfg.bind_port = id.to_string().rsplit(':').next().unwrap().parse().unwrap();
    cfg.health_check_max_jitter_ms = 50;
    cfg.bootstrap_peers = peers.iter().map(|p| (*p).clone()).collect();
    cfg.swim_failure_detector = false;
    let agent = Arc::new(GossipAgent::new(id.clone(), cfg));
    agent.start().await.expect("agent start");
    agent
}

fn node_id() -> NodeId {
    NodeId::new("127.0.0.1", mycelium::test_util::alloc_port()).unwrap()
}

/// `n` node ids, the ring's winner first.
fn ranked(ns: &str, n: usize) -> Vec<NodeId> {
    let ids: Vec<NodeId> = (0..n).map(|_| node_id()).collect();
    let ring = format!("tuple/{ns}.primary");
    mycelium::election::rank(&ring, &ids, mycelium::election::Rule::CURRENT).into_iter().cloned().collect()
}

fn temp_wal(name: &str) -> PathBuf {
    let p = std::env::temp_dir().join(format!("mts-two-{}-{name}.wal", std::process::id()));
    let _ = std::fs::remove_file(&p);
    p
}

fn cfg(ns: &str, role: TupleRole, wal: Option<&Path>) -> TupleConfig {
    TupleConfig {
        namespace: Arc::from(ns),
        role,
        persist: wal.is_some(),
        wal_path: wal.map(Path::to_path_buf).unwrap_or_default(),
        checkpoint_every: 1,
        cap_refresh: REFRESH,
        heartbeat_interval: Duration::from_millis(200),
        ..Default::default()
    }
}

struct Node {
    agent: Arc<GossipAgent>,
    ts: Arc<TupleSpace>,
}
impl Node {
    async fn start(id: &NodeId, peers: &[&NodeId], c: TupleConfig) -> Node {
        let agent = agent_at(id, peers).await;
        let ts = TupleSpace::new(Arc::clone(&agent), c).await.expect("space");
        Node { agent, ts }
    }
    async fn stop(self) {
        self.ts.shutdown().await;
        self.agent.shutdown().await;
    }
    async fn put(&self, stage: &str, label: &str) -> u64 {
        self.ts.put(stage, Bytes::from(label.to_string())).await.unwrap_or_else(|e| panic!("put {label}: {e}"))
    }
    /// Queued in `stage` in this node's own store.
    fn queued(&self, stage: &str) -> u32 {
        self.ts.local_depth(Some(stage)).unwrap_or_default().iter().map(|d| d.depth).sum()
    }
    /// Take everything queued in `stage`, in order, without acking it.
    async fn drain(&self, stage: &str) -> Vec<String> {
        let mut out = Vec::new();
        while let Ok((_, p)) = self.ts.take(stage, Duration::from_millis(100)).await {
            out.push(String::from_utf8_lossy(&p).into_owned());
        }
        out
    }
    fn seen(&self, ns: &str) -> String {
        let of = |role: &str| -> Vec<String> {
            self.agent.capabilities().resolve(&CapFilter::new("tuple", format!("{ns}.{role}"))).into_iter().map(|(n, _)| n.to_string()).collect()
        };
        format!(
            "{}: primary={} secondary={}; resolves primary {:?} secondary {:?} draining {:?}; holds {:?}",
            self.agent.node_id(), self.ts.is_primary(), self.ts.is_secondary(), of("primary"), of("secondary"), of("draining"),
            self.ts.local_depth(None)
        )
    }
}

/// Wait up to 30 s; on failure print what every node is, resolves and holds.
async fn until(what: &str, ns: &str, nodes: &[&Node], cond: impl Fn() -> bool) {
    for _ in 0..300 {
        if cond() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let state: Vec<String> = nodes.iter().map(|n| n.seen(ns)).collect();
    panic!("not within 30 s: {what}\n{}", state.join("\n"));
}

async fn both_primary(ns: &str, nodes: &[&Node]) {
    until("each node is primary while it sees no other", ns, nodes, || nodes.iter().all(|n| n.ts.is_primary())).await;
}

async fn connect(nodes: &[&Node]) -> Arc<GossipAgent> {
    let peers: Vec<&NodeId> = nodes.iter().map(|n| n.agent.node_id()).collect();
    agent_at(&node_id(), &peers).await
}

async fn one_primary(ns: &str, winner: &Node, losers: &[&Node]) {
    let all: Vec<&Node> = std::iter::once(winner).chain(losers.iter().copied()).collect();
    until("one primary, the others mirror it", ns, &all, || {
        winner.ts.is_primary() && losers.iter().all(|l| l.ts.is_secondary() && !l.ts.is_primary())
    })
    .await;
}

/// The labels of `side` in `all`, in the order they came out.
fn of<'a>(all: &'a [String], side: &str) -> Vec<&'a str> {
    all.iter().map(String::as_str).filter(|l| l.starts_with(side)).collect()
}

async fn contents_survive(ns: &str, persist: bool) {
    let ids = ranked(ns, 2);
    let wals = [temp_wal(&format!("{ns}-w")), temp_wal(&format!("{ns}-l"))];
    let wal = |i: usize| persist.then(|| wals[i].as_path());
    let w = Node::start(&ids[0], &[], cfg(ns, TupleRole::Auto, wal(0))).await;
    let l = Node::start(&ids[1], &[], cfg(ns, TupleRole::Auto, wal(1))).await;
    both_primary(ns, &[&w, &l]).await;
    for (n, side) in [(&w, "w"), (&l, "l")] {
        n.put("a", &format!("{side}-done")).await;
        let (id, _) = n.ts.take("a", Duration::from_secs(1)).await.unwrap();
        n.ts.ack(id).await.unwrap();
        for i in 0..6 {
            n.put("a", &format!("{side}{i}")).await;
        }
        n.ts.put_keyed("join", "order-7", Bytes::from(format!("{side}-keyed"))).await.unwrap();
        // Advanced a stage before the meeting: it is in `b`, and not in `a`.
        let (id, p) = n.ts.take("a", Duration::from_secs(1)).await.unwrap();
        n.ts.complete(id, "b", p).await.unwrap();
    }
    let c = connect(&[&w, &l]).await;
    one_primary(ns, &w, &[&l]).await;
    until("both stores hold the union", ns, &[&w, &l], || {
        [&w, &l].iter().all(|n| n.queued("a") == 10 && n.queued("b") == 2 && n.queued("join") == 2)
    })
    .await;
    // The mirror is a whole one: the winner goes, the loser promotes with everything, each side's lane in its order.
    w.stop().await;
    until("the mirror promotes", ns, &[&l], || l.ts.is_primary()).await;
    let a = l.drain("a").await;
    assert_eq!(of(&a, "w"), ["w1", "w2", "w3", "w4", "w5"], "{a:?}");
    assert_eq!(of(&a, "l"), ["l1", "l2", "l3", "l4", "l5"], "{a:?}");
    let mut b = l.drain("b").await;
    b.sort();
    assert_eq!(b, ["l0", "w0"]);
    let mut keyed = Vec::new();
    while let Ok((_, p)) = l.ts.take_by_key("join", "order-7", Duration::from_millis(100)).await {
        keyed.push(String::from_utf8_lossy(&p).into_owned());
    }
    keyed.sort();
    assert_eq!(keyed, ["l-keyed", "w-keyed"]);
    l.stop().await;
    c.shutdown().await;
    for p in wals {
        let _ = std::fs::remove_file(p);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_hand_over_keeps_every_item_once_transient() {
    contents_survive("keep-mem", false).await;
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_hand_over_keeps_every_item_once_persistent() {
    contents_survive("keep-wal", true).await;
}

/// Items taken from the loser are finished there: an ack ends one, a complete advances one — and the advanced item is
/// handed over in its new stage, once.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_item_taken_from_the_loser_is_finished_there() {
    let ns = "inflight";
    let ids = ranked(ns, 2);
    let w = Node::start(&ids[0], &[], cfg(ns, TupleRole::Auto, None)).await;
    let l = Node::start(&ids[1], &[], cfg(ns, TupleRole::Auto, None)).await;
    let client = Node::start(&node_id(), &[&ids[1]], cfg(ns, TupleRole::Client, None)).await;
    both_primary(ns, &[&w, &l]).await;
    for label in ["acked", "advanced", "remote", "idle"] {
        l.put("a", label).await;
    }
    let (acked, _) = l.ts.take("a", Duration::from_secs(1)).await.unwrap();
    let (advanced, _) = l.ts.take("a", Duration::from_secs(1)).await.unwrap();
    let (remote, p) = client.ts.take("a", Duration::from_secs(5)).await.expect("the client takes from the loser");
    assert_eq!(p.as_ref(), b"remote");
    let c = connect(&[&w, &l]).await;
    until("the idle item is handed over", ns, &[&w, &l], || w.queued("a") == 1).await;
    assert!(!l.ts.is_primary() && !l.ts.is_secondary(), "the loser waits for its takers: {}", l.seen(ns));
    l.ts.ack(acked).await.expect("an ack for an item taken from the loser");
    l.ts.complete(advanced, "b", Bytes::from_static(b"advanced")).await.expect("a complete at the loser");
    client.ts.complete(remote, "b", Bytes::from_static(b"remote")).await.expect("a remote complete reaches the loser");
    one_primary(ns, &w, &[&l]).await;
    assert_eq!(w.drain("a").await, ["idle"]);
    assert_eq!(w.drain("b").await, ["advanced", "remote"]);
    for n in [client, w, l] {
        n.stop().await;
    }
    c.shutdown().await;
}

/// A worker parked at the loser is woken with an error it can act on, not left to its timeout, and its next take
/// reaches the winner.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_parked_take_at_the_loser_is_woken() {
    let ns = "parked";
    let ids = ranked(ns, 2);
    let w = Node::start(&ids[0], &[], cfg(ns, TupleRole::Auto, None)).await;
    let l = Node::start(&ids[1], &[], cfg(ns, TupleRole::Auto, None)).await;
    both_primary(ns, &[&w, &l]).await;
    let parked = [None, Some("k")].map(|key| {
        let ts = Arc::clone(&l.ts);
        tokio::spawn(async move {
            match key {
                None => ts.take("a", Duration::from_secs(60)).await,
                Some(k) => ts.take_by_key("a", k, Duration::from_secs(60)).await,
            }
        })
    });
    tokio::time::sleep(Duration::from_millis(200)).await;
    let c = connect(&[&w, &l]).await;
    for p in parked {
        let r = tokio::time::timeout(Duration::from_secs(20), p).await.expect("woken long before its 60 s timeout").unwrap();
        let e = r.expect_err("nothing was there to take");
        assert!(!matches!(e, TupleError::Timeout), "an error that says to retry, got {e}");
    }
    one_primary(ns, &w, &[&l]).await;
    w.put("a", "x").await;
    let (id, p) = l.ts.take("a", Duration::from_secs(5)).await.expect("the next take reaches the winner");
    assert_eq!(p.as_ref(), b"x");
    l.ts.ack(id).await.unwrap();
    w.stop().await;
    l.stop().await;
    c.shutdown().await;
}

/// The loser dies half-way and returns from its WAL.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_loser_that_dies_half_way_finishes_after_its_restart() {
    let ns = "loser-dies";
    let ids = ranked(ns, 2);
    let (ww, lw) = (temp_wal("ld-w"), temp_wal("ld-l"));
    let w = Node::start(&ids[0], &[], cfg(ns, TupleRole::Auto, Some(&ww))).await;
    let l = Node::start(&ids[1], &[], cfg(ns, TupleRole::Auto, Some(&lw))).await;
    both_primary(ns, &[&w, &l]).await;
    for label in ["held", "done-at-winner", "idle"] {
        l.put("a", label).await;
    }
    l.ts.take("a", Duration::from_secs(1)).await.unwrap();
    let c = connect(&[&w, &l]).await;
    until("the idle items are handed over", ns, &[&w, &l], || w.queued("a") == 2).await;
    let (done, p) = w.ts.take("a", Duration::from_secs(1)).await.unwrap();
    assert_eq!(p.as_ref(), b"done-at-winner", "in the loser's order");
    w.ts.ack(done).await.unwrap();
    l.stop().await;
    let l = Node::start(&ids[1], &[c.node_id()], cfg(ns, TupleRole::Auto, Some(&lw))).await;
    one_primary(ns, &w, &[&l]).await;
    until("the held item arrives", ns, &[&w, &l], || w.queued("a") >= 2 && l.queued("a") >= 2).await;
    let mut got = w.drain("a").await;
    got.sort();
    assert_eq!(got, ["held", "idle"], "nothing twice, nothing completed");
    w.stop().await;
    l.stop().await;
    c.shutdown().await;
    for p in [ww, lw] {
        let _ = std::fs::remove_file(p);
    }
}

/// The winner dies half-way: the loser serves again with all it had, and takes the winner's back when it returns.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_winner_that_dies_half_way_leaves_the_loser_serving() {
    let ns = "winner-dies";
    let ids = ranked(ns, 2);
    let (ww, lw) = (temp_wal("wd-w"), temp_wal("wd-l"));
    let w = Node::start(&ids[0], &[], cfg(ns, TupleRole::Auto, Some(&ww))).await;
    let l = Node::start(&ids[1], &[], cfg(ns, TupleRole::Auto, Some(&lw))).await;
    both_primary(ns, &[&w, &l]).await;
    for label in ["held", "done-at-winner", "idle"] {
        l.put("a", label).await;
    }
    let (held, _) = l.ts.take("a", Duration::from_secs(1)).await.unwrap();
    let c = connect(&[&w, &l]).await;
    until("the idle items are handed over", ns, &[&w, &l], || w.queued("a") == 2).await;
    let (done, _) = w.ts.take("a", Duration::from_secs(1)).await.unwrap();
    w.ts.ack(done).await.unwrap();
    w.put("b", "winner's").await;
    tokio::time::sleep(REFRESH * 5).await; // the loser learns what the winner completed
    w.stop().await;
    until("the loser serves again", ns, &[&l], || l.ts.is_primary() && l.queued("a") == 1).await;
    l.ts.ack(held).await.expect("the take is still its worker's");
    let w = Node::start(&ids[0], &[c.node_id()], cfg(ns, TupleRole::Auto, Some(&ww))).await;
    one_primary(ns, &l, &[&w]).await;
    until("the winner's own item comes back", ns, &[&w, &l], || l.queued("b") == 1).await;
    assert_eq!(l.drain("a").await, ["idle"]);
    assert_eq!(l.drain("b").await, ["winner's"]);
    w.stop().await;
    l.stop().await;
    c.shutdown().await;
    for p in [ww, lw] {
        let _ = std::fs::remove_file(p);
    }
}

/// The loser dies half-way for good, and its mirror gives the winner what the loser had not.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_dead_losers_mirror_finishes_the_hand_over() {
    let ns = "loser-mirror";
    let ids = ranked(ns, 2);
    let w = Node::start(&ids[0], &[], cfg(ns, TupleRole::Auto, None)).await;
    let l = Node::start(&ids[1], &[], cfg(ns, TupleRole::Auto, None)).await;
    both_primary(ns, &[&w, &l]).await;
    let m = Node::start(&node_id(), &[&ids[1]], cfg(ns, TupleRole::Secondary, None)).await;
    for label in ["acked", "held", "idle"] {
        l.put("a", label).await;
    }
    until("the mirror holds the loser's items", ns, &[&m, &l], || m.queued("a") == 3).await;
    let (acked, _) = l.ts.take("a", Duration::from_secs(1)).await.unwrap();
    l.ts.ack(acked).await.unwrap();
    l.ts.take("a", Duration::from_secs(1)).await.unwrap();
    until("the ack is replicated", ns, &[&m, &l], || m.queued("a") == 2).await;
    let c = connect(&[&w, &l, &m]).await;
    until("the idle item is handed over", ns, &[&w, &l, &m], || w.queued("a") == 1).await;
    l.stop().await;
    until("the mirror brings what the loser held", ns, &[&w, &m], || w.queued("a") == 2 && m.queued("a") == 2).await;
    w.stop().await;
    until("the mirror promotes", ns, &[&m], || m.ts.is_primary()).await;
    let mut got = m.drain("a").await;
    got.sort();
    assert_eq!(got, ["held", "idle"]);
    m.stop().await;
    c.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn three_primaries_become_one() {
    let ns = "three";
    let ids = ranked(ns, 3);
    let mut nodes = Vec::new();
    for id in &ids {
        nodes.push(Node::start(id, &[], cfg(ns, TupleRole::Auto, None)).await);
    }
    let all: Vec<&Node> = nodes.iter().collect();
    both_primary(ns, &all).await;
    for (i, n) in all.iter().enumerate() {
        n.put("a", &format!("n{i}")).await;
    }
    let c = connect(&all).await;
    one_primary(ns, all[0], &all[1..]).await;
    until("all three's items", ns, &all, || all.iter().all(|n| n.queued("a") == 3)).await;
    let mut got = all[0].drain("a").await;
    got.sort();
    assert_eq!(got, ["n0", "n1", "n2"]);
    for n in nodes {
        n.stop().await;
    }
    c.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_configured_primary_is_never_demoted() {
    let ns = "pinned";
    let ids = ranked(ns, 2);
    let auto = Node::start(&ids[0], &[], cfg(ns, TupleRole::Auto, None)).await;
    let pinned = Node::start(&ids[1], &[], cfg(ns, TupleRole::Primary, None)).await;
    both_primary(ns, &[&auto, &pinned]).await;
    auto.put("a", "auto's").await;
    let c = connect(&[&auto, &pinned]).await;
    one_primary(ns, &pinned, &[&auto]).await;
    assert_eq!(pinned.queued("a"), 1);
    auto.stop().await;
    let second = Node::start(&ids[0], &[c.node_id()], cfg(ns, TupleRole::Primary, None)).await;
    until("they see each other", ns, &[&second, &pinned], || {
        second.agent.capabilities().resolve(&CapFilter::new("tuple", format!("{ns}.primary"))).len() == 2
    })
    .await;
    tokio::time::sleep(REFRESH * 8).await;
    assert!(second.ts.is_primary() && pinned.ts.is_primary(), "two configured primaries both stay:\n{}\n{}", second.seen(ns), pinned.seen(ns));
    second.stop().await;
    pinned.stop().await;
    c.shutdown().await;
}

/// Producers and workers of a two-stage pipeline that keep going through the hand-over: every accepted item comes out
/// of the last stage once.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn nothing_accepted_is_lost_under_load() {
    use std::sync::atomic::{AtomicBool, Ordering};
    let ns = "load";
    let ids = ranked(ns, 2);
    let w = Node::start(&ids[0], &[], cfg(ns, TupleRole::Auto, None)).await;
    let l = Node::start(&ids[1], &[], cfg(ns, TupleRole::Auto, None)).await;
    both_primary(ns, &[&w, &l]).await;
    let (stop_put, stop_work) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicBool::new(false)));
    let mut producers = Vec::new();
    let mut workers = Vec::new();
    for (side, ts) in [("w", &w.ts), ("l", &l.ts)] {
        let (ts1, stop) = (Arc::clone(ts), Arc::clone(&stop_put));
        producers.push(tokio::spawn(async move {
            let mut accepted = Vec::new();
            for i in 0u32.. {
                if stop.load(Ordering::Relaxed) {
                    break;
                }
                let label = format!("{side}{i:05}");
                if ts1.put("a", Bytes::from(label.clone())).await.is_ok() {
                    accepted.push(label);
                }
                tokio::time::sleep(Duration::from_millis(8)).await;
            }
            accepted
        }));
        let (ts2, stop) = (Arc::clone(ts), Arc::clone(&stop_work));
        workers.push(tokio::spawn(async move {
            let mut out = Vec::new();
            while !stop.load(Ordering::Relaxed) {
                if let Ok((id, p)) = ts2.take("a", Duration::from_millis(50)).await {
                    match ts2.complete(id, "b", p).await {
                        Ok(_) | Err(TupleError::NotFound) => {}
                        Err(e) => panic!("complete: {e}"),
                    }
                }
                if let Ok((id, p)) = ts2.take("b", Duration::from_millis(50)).await {
                    match ts2.ack(id).await {
                        Ok(()) => out.push(String::from_utf8_lossy(&p).into_owned()),
                        Err(TupleError::NotFound) => {}
                        Err(e) => panic!("ack: {e}"),
                    }
                }
            }
            out
        }));
    }
    let c = connect(&[&w, &l]).await;
    one_primary(ns, &w, &[&l]).await;
    tokio::time::sleep(Duration::from_secs(1)).await;
    stop_put.store(true, Ordering::Relaxed);
    let mut accepted = Vec::new();
    for h in producers {
        accepted.extend(h.await.unwrap());
    }
    tokio::time::sleep(Duration::from_secs(1)).await;
    stop_work.store(true, Ordering::Relaxed);
    let mut seen = Vec::new();
    for h in workers {
        seen.extend(h.await.unwrap());
    }
    seen.extend(w.drain("a").await);
    seen.extend(w.drain("b").await);
    let n = seen.len();
    seen.sort();
    seen.dedup();
    assert_eq!(n, seen.len(), "a completed item is not served again, nor one item twice");
    accepted.sort();
    let missing: Vec<&String> = accepted.iter().filter(|a| seen.binary_search(a).is_err()).collect();
    assert!(missing.is_empty(), "{} accepted of {} are neither done nor in the space: {missing:?}", missing.len(), accepted.len());
    w.stop().await;
    l.stop().await;
    c.shutdown().await;
}
