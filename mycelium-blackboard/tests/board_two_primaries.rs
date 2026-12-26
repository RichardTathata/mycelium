//! Issue #1176: two primaries of one namespace become one, and the hand-over loses nothing that was accepted and brings
//! back nothing that was completed. Each case makes the split the way it happens: boards that elect (or are configured
//! primary) while they cannot see each other, then a third node connects them.

use bytes::Bytes;
use mycelium::capability::CapFilter;
use mycelium::{GossipAgent, GossipConfig, NodeId};
use mycelium_blackboard::{Blackboard, BlackboardError, BoardConfig, BoardRole, BoardStore, Predicate};
use std::collections::BTreeMap;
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

/// `n` node ids, the ring's winner first.
fn ranked(ns: &str, n: usize) -> Vec<NodeId> {
    let ids: Vec<NodeId> = (0..n).map(|_| NodeId::new("127.0.0.1", mycelium::test_util::alloc_port()).unwrap()).collect();
    let ring = format!("blackboard/{ns}.primary");
    mycelium::election::rank(&ring, &ids, mycelium::election::Rule::CURRENT).into_iter().cloned().collect()
}

fn temp_wal(name: &str) -> PathBuf {
    let p = std::env::temp_dir().join(format!("mbb-two-{}-{name}.wal", std::process::id()));
    let _ = std::fs::remove_file(&p);
    p
}

fn cfg(ns: &str, role: BoardRole, wal: Option<&Path>) -> BoardConfig {
    BoardConfig {
        namespace: Arc::from(ns),
        role,
        persist: wal.is_some(),
        wal_path: wal.map(Path::to_path_buf).unwrap_or_default(),
        checkpoint_every: 1,
        cap_refresh: REFRESH,
        ..Default::default()
    }
}

fn item(label: &str) -> BTreeMap<String, String> {
    BTreeMap::from([("item".to_string(), label.to_string())])
}
fn only(label: &str) -> Predicate {
    Predicate::new().eq("item", label)
}
async fn post(bb: &Arc<Blackboard>, label: &str) -> u64 {
    bb.post(item(label), Bytes::from(label.to_string())).await.unwrap_or_else(|e| panic!("post {label}: {e}"))
}

struct Node {
    agent: Arc<GossipAgent>,
    bb: Arc<Blackboard>,
}
impl Node {
    async fn start(id: &NodeId, peers: &[&NodeId], c: BoardConfig) -> Node {
        let agent = agent_at(id, peers).await;
        let bb = Blackboard::new(Arc::clone(&agent), c).await.expect("board");
        Node { agent, bb }
    }
    async fn stop(self) {
        self.bb.shutdown().await;
        self.agent.shutdown().await;
    }
    /// What is claimable here, by label, repeats included. Empty when nobody serves.
    async fn labels(&self) -> Vec<String> {
        let mut v: Vec<String> = match self.bb.read(&Predicate::new()).await {
            Ok(f) => f.iter().map(|f| f.attributes["item"].clone()).collect(),
            Err(_) => Vec::new(),
        };
        v.sort();
        v
    }
    fn seen(&self, ns: &str) -> String {
        let of = |role: &str| -> Vec<String> {
            self.agent.capabilities().resolve(&CapFilter::new("blackboard", format!("{ns}.{role}"))).into_iter().map(|(n, _)| n.to_string()).collect()
        };
        format!(
            "{}: primary={} secondary={}; resolves primary {:?} secondary {:?} draining {:?}",
            self.agent.node_id(), self.bb.is_primary(), self.bb.is_secondary(), of("primary"), of("secondary"), of("draining")
        )
    }
}

/// Wait up to 30 s; on failure print what every node is and resolves.
async fn until(what: &str, ns: &str, nodes: &[&Node], cond: impl AsyncFn() -> bool) {
    for _ in 0..300 {
        if cond().await {
            return;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let mut state = Vec::new();
    for n in nodes {
        state.push(format!("{}; serves {:?}", n.seen(ns), n.labels().await));
    }
    panic!("not within 30 s: {what}\n{}", state.join("\n"));
}

async fn both_primary(ns: &str, nodes: &[&Node]) {
    until("each node is primary while it sees no other", ns, nodes, async || nodes.iter().all(|n| n.bb.is_primary())).await;
}

/// The third node that ends the partition.
async fn connect(nodes: &[&Node]) -> Arc<GossipAgent> {
    let id = NodeId::new("127.0.0.1", mycelium::test_util::alloc_port()).unwrap();
    let peers: Vec<&NodeId> = nodes.iter().map(|n| n.agent.node_id()).collect();
    agent_at(&id, &peers).await
}

async fn one_primary(ns: &str, winner: &Node, losers: &[&Node]) {
    let all: Vec<&Node> = std::iter::once(winner).chain(losers.iter().copied()).collect();
    until("one primary, the others mirror it", ns, &all, async || {
        winner.bb.is_primary() && losers.iter().all(|l| l.bb.is_secondary() && !l.bb.is_primary())
    })
    .await;
}

fn sorted(v: &[&str]) -> Vec<String> {
    let mut v: Vec<String> = v.iter().map(|s| s.to_string()).collect();
    v.sort();
    v
}

async fn contents_survive(ns: &str, persist: bool) {
    let ids = ranked(ns, 2);
    let wals = [temp_wal(&format!("{ns}-w")), temp_wal(&format!("{ns}-l"))];
    let wal = |i: usize| persist.then(|| wals[i].as_path());
    let w = Node::start(&ids[0], &[], cfg(ns, BoardRole::Auto, wal(0))).await;
    let l = Node::start(&ids[1], &[], cfg(ns, BoardRole::Auto, wal(1))).await;
    both_primary(ns, &[&w, &l]).await;
    for label in ["w1", "w2", "w-done"] {
        post(&w.bb, label).await;
    }
    for label in ["l1", "l2", "l3", "l-done"] {
        post(&l.bb, label).await;
    }
    // Two facts of the same content on both sides: two facts, not one.
    post(&w.bb, "twin").await;
    post(&l.bb, "twin").await;
    for (n, label) in [(&w, "w-done"), (&l, "l-done")] {
        let f = n.bb.claim(&only(label)).await.unwrap().unwrap();
        n.bb.ack(f.id).await.unwrap();
    }
    let c = connect(&[&w, &l]).await;
    one_primary(ns, &w, &[&l]).await;
    let want = sorted(&["l1", "l2", "l3", "twin", "twin", "w1", "w2"]);
    until("both nodes read the union, once each", ns, &[&w, &l], async || w.labels().await == want && l.labels().await == want).await;

    // And the mirror is one: the winner goes, the loser promotes with everything.
    w.stop().await;
    until("the mirror promotes", ns, &[&l], async || l.bb.is_primary()).await;
    assert_eq!(l.labels().await, want, "the former loser mirrored the whole board");
    l.stop().await;
    c.shutdown().await;
    for p in wals {
        let _ = std::fs::remove_file(p);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_hand_over_keeps_every_fact_once_transient() {
    contents_survive("keep-mem", false).await;
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_hand_over_keeps_every_fact_once_persistent() {
    contents_survive("keep-wal", true).await;
}

/// A fact claimed at the loser stays the loser's until its consumer finishes: an ack that arrives after it stopped
/// serving is honoured and the fact is gone for good; a released one is handed over.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_claim_held_at_the_loser_is_finished_there() {
    let ns = "inflight";
    let ids = ranked(ns, 2);
    let w = Node::start(&ids[0], &[], cfg(ns, BoardRole::Auto, None)).await;
    let l = Node::start(&ids[1], &[], cfg(ns, BoardRole::Auto, None)).await;
    both_primary(ns, &[&w, &l]).await;
    for label in ["acked", "released", "idle"] {
        post(&l.bb, label).await;
    }
    let acked = l.bb.claim(&only("acked")).await.unwrap().unwrap();
    let released = l.bb.claim(&only("released")).await.unwrap().unwrap();
    let c = connect(&[&w, &l]).await;
    until("the idle fact is handed over", ns, &[&w, &l], async || w.labels().await == ["idle"]).await;
    assert!(!l.bb.is_primary() && !l.bb.is_secondary(), "the loser waits for its claims: {}", l.seen(ns));
    // A new post through the loser's handle goes to the winner.
    post(&l.bb, "after").await;
    l.bb.ack(acked.id).await.expect("an ack for a claim held at the loser");
    l.bb.release(released.id).await.expect("a release of a claim held at the loser");
    one_primary(ns, &w, &[&l]).await;
    assert_eq!(w.labels().await, sorted(&["after", "idle", "released"]));
    assert!(w.bb.claim(&only("acked")).await.unwrap().is_none(), "a completed fact came back");
    w.stop().await;
    l.stop().await;
    c.shutdown().await;
}

/// The same through a client: it claimed at the loser over RPC, and its ack reaches the loser, not the winner.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_remote_consumers_ack_reaches_the_board_it_claimed_from() {
    let ns = "remote-ack";
    let ids = ranked(ns, 2);
    let w = Node::start(&ids[0], &[], cfg(ns, BoardRole::Auto, None)).await;
    let l = Node::start(&ids[1], &[], cfg(ns, BoardRole::Auto, None)).await;
    let cid = NodeId::new("127.0.0.1", mycelium::test_util::alloc_port()).unwrap();
    let client = Node::start(&cid, &[&ids[1]], cfg(ns, BoardRole::Client, None)).await;
    both_primary(ns, &[&w, &l]).await;
    until("the client sees the loser", ns, &[&client], async || client.bb.depth().await.is_ok()).await;
    post(&client.bb, "job").await;
    let job = client.bb.claim(&only("job")).await.unwrap().unwrap();
    post(&w.bb, "winner's").await;
    let c = connect(&[&w, &l]).await;
    until("the client resolves the winner", ns, &[&w, &l, &client], async || client.labels().await == ["winner's"]).await;
    client.bb.ack(job.id).await.expect("the ack goes where the claim was made");
    one_primary(ns, &w, &[&l]).await;
    assert_eq!(w.labels().await, ["winner's"]);
    client.stop().await;
    w.stop().await;
    l.stop().await;
    c.shutdown().await;
}

/// Two primaries that issued the same ids for different facts, some completed: neither side's id names the other's fact.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn colliding_ids_are_two_facts() {
    let ns = "collide";
    let ids = ranked(ns, 2);
    let (ww, lw) = (temp_wal("collide-w"), temp_wal("collide-l"));
    for (wal, side) in [(&ww, "w"), (&lw, "l")] {
        let s = BoardStore::persistent(wal, 1).unwrap();
        for id in 1000..1006u64 {
            s.post_with_id(id, item(&format!("{side}{id}")), Bytes::new()).unwrap();
        }
        // Completed on one side, live on the other.
        s.discard(if side == "w" { 1000 } else { 1001 }).unwrap();
    }
    let w = Node::start(&ids[0], &[], cfg(ns, BoardRole::Auto, Some(&ww))).await;
    let l = Node::start(&ids[1], &[], cfg(ns, BoardRole::Auto, Some(&lw))).await;
    both_primary(ns, &[&w, &l]).await;
    let c = connect(&[&w, &l]).await;
    one_primary(ns, &w, &[&l]).await;
    let want = sorted(&["l1000", "l1002", "l1003", "l1004", "l1005", "w1001", "w1002", "w1003", "w1004", "w1005"]);
    until("both sides' facts, once each", ns, &[&w, &l], async || w.labels().await == want).await;
    w.stop().await;
    until("the mirror promotes", ns, &[&l], async || l.bb.is_primary()).await;
    assert_eq!(l.labels().await, want, "the mirror holds the winner's facts under colliding ids too");
    l.stop().await;
    c.shutdown().await;
    for p in [ww, lw] {
        let _ = std::fs::remove_file(p);
    }
}

/// The loser dies half-way (a claim held there keeps the hand-over open) and returns from its WAL: what it had handed
/// over is not handed over twice, and what it had not is.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_loser_that_dies_half_way_finishes_after_its_restart() {
    let ns = "loser-dies";
    let ids = ranked(ns, 2);
    let (ww, lw) = (temp_wal("ld-w"), temp_wal("ld-l"));
    let w = Node::start(&ids[0], &[], cfg(ns, BoardRole::Auto, Some(&ww))).await;
    let l = Node::start(&ids[1], &[], cfg(ns, BoardRole::Auto, Some(&lw))).await;
    both_primary(ns, &[&w, &l]).await;
    for label in ["held", "idle", "taken-at-winner"] {
        post(&l.bb, label).await;
    }
    l.bb.claim(&only("held")).await.unwrap().unwrap();
    let c = connect(&[&w, &l]).await;
    until("the idle facts are handed over", ns, &[&w, &l], async || w.labels().await == sorted(&["idle", "taken-at-winner"])).await;
    let done = w.bb.claim(&only("taken-at-winner")).await.unwrap().unwrap();
    w.bb.ack(done.id).await.unwrap();
    l.stop().await;
    let l = Node::start(&ids[1], &[c.node_id()], cfg(ns, BoardRole::Auto, Some(&lw))).await;
    one_primary(ns, &w, &[&l]).await;
    until("the held fact arrives, nothing twice", ns, &[&w, &l], async || w.labels().await == ["held", "idle"]).await;
    w.stop().await;
    l.stop().await;
    c.shutdown().await;
    for p in [ww, lw] {
        let _ = std::fs::remove_file(p);
    }
}

/// The winner dies during the hand-over: the loser serves again, with everything it held. The winner returns from its
/// WAL as the loser's mirror, bringing its own facts, and what had been handed to it is there once.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_winner_that_dies_half_way_leaves_the_loser_serving() {
    let ns = "winner-dies";
    let ids = ranked(ns, 2);
    let (ww, lw) = (temp_wal("wd-w"), temp_wal("wd-l"));
    let w = Node::start(&ids[0], &[], cfg(ns, BoardRole::Auto, Some(&ww))).await;
    let l = Node::start(&ids[1], &[], cfg(ns, BoardRole::Auto, Some(&lw))).await;
    both_primary(ns, &[&w, &l]).await;
    post(&w.bb, "winner's").await;
    for label in ["held", "idle", "done-at-winner"] {
        post(&l.bb, label).await;
    }
    let held = l.bb.claim(&only("held")).await.unwrap().unwrap();
    let c = connect(&[&w, &l]).await;
    until("the idle facts are handed over", ns, &[&w, &l], async || w.labels().await == sorted(&["done-at-winner", "idle", "winner's"])).await;
    let done = w.bb.claim(&only("done-at-winner")).await.unwrap().unwrap();
    w.bb.ack(done.id).await.unwrap();
    // Two rounds of the hand-over: the loser learns what the winner completed.
    tokio::time::sleep(REFRESH * 5).await;
    w.stop().await;
    until("the loser serves again", ns, &[&l], async || l.bb.is_primary()).await;
    assert_eq!(l.labels().await, ["idle"], "what it handed over is still served, the completed one is not");
    l.bb.ack(held.id).await.expect("the claim is still its consumer's");
    let w = Node::start(&ids[0], &[c.node_id()], cfg(ns, BoardRole::Auto, Some(&ww))).await;
    until("one primary with everything once", ns, &[&w, &l], async || {
        w.bb.is_primary() != l.bb.is_primary() && l.labels().await == sorted(&["idle", "winner's"])
    })
    .await;
    w.stop().await;
    l.stop().await;
    c.shutdown().await;
    for p in [ww, lw] {
        let _ = std::fs::remove_file(p);
    }
}

/// The loser dies half-way and does not return, but it had a mirror: the mirror gives the winner what the loser had not,
/// once, and mirrors the winner from then on.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_dead_losers_mirror_finishes_the_hand_over() {
    let ns = "loser-mirror";
    let ids = ranked(ns, 2);
    let w = Node::start(&ids[0], &[], cfg(ns, BoardRole::Auto, None)).await;
    let l = Node::start(&ids[1], &[], cfg(ns, BoardRole::Auto, None)).await;
    both_primary(ns, &[&w, &l]).await;
    let mid = NodeId::new("127.0.0.1", mycelium::test_util::alloc_port()).unwrap();
    let mwal = temp_wal("loser-mirror-m");
    let m = Node::start(&mid, &[&ids[1]], cfg(ns, BoardRole::Secondary, Some(&mwal))).await;
    until("the mirror sees the loser", ns, &[&m, &l], async || m.bb.depth().await.is_ok()).await;
    tokio::time::sleep(REFRESH * 4).await; // its first sync
    for label in ["held", "idle", "acked"] {
        post(&l.bb, label).await;
    }
    post(&w.bb, "winner's").await;
    let acked = l.bb.claim(&only("acked")).await.unwrap().unwrap();
    l.bb.ack(acked.id).await.unwrap();
    l.bb.claim(&only("held")).await.unwrap().unwrap();
    tokio::time::sleep(REFRESH * 2).await; // replication to the mirror
    let c = connect(&[&w, &l, &m]).await;
    until("the idle fact is handed over", ns, &[&w, &l, &m], async || w.labels().await == ["idle", "winner's"]).await;
    l.stop().await;
    let want = sorted(&["held", "idle", "winner's"]);
    until("the mirror brings what the loser held", ns, &[&w, &m], async || w.labels().await == want).await;
    // Handing over comes first and mirroring after it: a winner that died in between would take its own facts along. The
    // mirror's log is where its copy of them shows.
    until("the mirror holds the winner's own fact", ns, &[&w, &m], async || {
        std::fs::read(&mwal).is_ok_and(|b| b.windows(8).any(|x| x == b"winner's"))
    })
    .await;
    w.stop().await;
    until("the mirror promotes", ns, &[&m], async || m.bb.is_primary()).await;
    assert_eq!(m.labels().await, want, "and it mirrors the winner's board, nothing twice");
    m.stop().await;
    c.shutdown().await;
    let _ = std::fs::remove_file(&mwal);
}

/// The winner dies half-way and its mirror lives. Whichever of the two then serves, everything is there once.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_dead_winners_mirror_and_the_loser_become_one_board() {
    let ns = "winner-mirror";
    let ids = ranked(ns, 2);
    let w = Node::start(&ids[0], &[], cfg(ns, BoardRole::Auto, None)).await;
    let l = Node::start(&ids[1], &[], cfg(ns, BoardRole::Auto, None)).await;
    both_primary(ns, &[&w, &l]).await;
    let mid = NodeId::new("127.0.0.1", mycelium::test_util::alloc_port()).unwrap();
    let m = Node::start(&mid, &[&ids[0]], cfg(ns, BoardRole::Secondary, None)).await;
    until("the mirror sees the winner", ns, &[&m, &w], async || m.bb.depth().await.is_ok()).await;
    tokio::time::sleep(REFRESH * 4).await;
    post(&w.bb, "winner's").await;
    for label in ["held", "idle"] {
        post(&l.bb, label).await;
    }
    let held = l.bb.claim(&only("held")).await.unwrap().unwrap();
    let c = connect(&[&w, &l, &m]).await;
    until("the idle fact is handed over", ns, &[&w, &l, &m], async || w.labels().await == ["idle", "winner's"]).await;
    tokio::time::sleep(REFRESH * 4).await; // replication to the mirror
    w.stop().await;
    until("one primary with everything once", ns, &[&l, &m], async || {
        l.bb.is_primary() != m.bb.is_primary() && (l.bb.is_secondary() || m.bb.is_secondary() || l.bb.is_handing_over())
            && l.labels().await == ["idle", "winner's"] && m.labels().await == ["idle", "winner's"]
    })
    .await;
    l.bb.release(held.id).await.expect("the claim is still its consumer's");
    let want = sorted(&["held", "idle", "winner's"]);
    until("the held fact too", ns, &[&l, &m], async || l.labels().await == want && m.labels().await == want).await;
    l.stop().await;
    m.stop().await;
    c.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn three_primaries_become_one() {
    let ns = "three";
    let ids = ranked(ns, 3);
    let mut nodes = Vec::new();
    for id in &ids {
        nodes.push(Node::start(id, &[], cfg(ns, BoardRole::Auto, None)).await);
    }
    let all: Vec<&Node> = nodes.iter().collect();
    both_primary(ns, &all).await;
    for (i, n) in all.iter().enumerate() {
        post(&n.bb, &format!("n{i}")).await;
    }
    let c = connect(&all).await;
    one_primary(ns, all[0], &all[1..]).await;
    until("all three's facts", ns, &all, async || all[0].labels().await == ["n0", "n1", "n2"]).await;
    for n in nodes {
        n.stop().await;
    }
    c.shutdown().await;
}

/// A configured `Primary` is never demoted: an `Auto` one yields to it even where the ring's rule would pick the `Auto`
/// one, and two configured ones both stay.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_configured_primary_is_never_demoted() {
    let ns = "pinned";
    let ids = ranked(ns, 2);
    let auto = Node::start(&ids[0], &[], cfg(ns, BoardRole::Auto, None)).await;
    let pinned = Node::start(&ids[1], &[], cfg(ns, BoardRole::Primary, None)).await;
    both_primary(ns, &[&auto, &pinned]).await;
    post(&auto.bb, "auto's").await;
    post(&pinned.bb, "pinned's").await;
    let c = connect(&[&auto, &pinned]).await;
    one_primary(ns, &pinned, &[&auto]).await;
    until("the pinned board holds both", ns, &[&auto, &pinned], async || pinned.labels().await == ["auto's", "pinned's"]).await;
    auto.stop().await;

    let second = Node::start(&ids[0], &[c.node_id()], cfg(ns, BoardRole::Primary, None)).await;
    until("they see each other", ns, &[&second, &pinned], async || {
        second.agent.capabilities().resolve(&CapFilter::new("blackboard", format!("{ns}.primary"))).len() == 2
    })
    .await;
    tokio::time::sleep(REFRESH * 8).await;
    assert!(second.bb.is_primary() && pinned.bb.is_primary(), "two configured primaries both stay:\n{}\n{}", second.seen(ns), pinned.seen(ns));
    second.stop().await;
    pinned.stop().await;
    c.shutdown().await;
}

/// Writers and consumers that keep working through the hand-over: every accepted post is consumed, and an error is an
/// error a caller can retry — never an accepted fact that disappears.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn nothing_accepted_is_lost_under_load() {
    let ns = "load";
    let ids = ranked(ns, 2);
    let w = Node::start(&ids[0], &[], cfg(ns, BoardRole::Auto, None)).await;
    let l = Node::start(&ids[1], &[], cfg(ns, BoardRole::Auto, None)).await;
    both_primary(ns, &[&w, &l]).await;
    let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let mut writers = Vec::new();
    let mut consumers = Vec::new();
    for (side, bb) in [("w", &w.bb), ("l", &l.bb)] {
        let (bb1, stop1) = (Arc::clone(bb), Arc::clone(&stop));
        writers.push(tokio::spawn(async move {
            let mut accepted = Vec::new();
            for i in 0u32.. {
                if stop1.load(std::sync::atomic::Ordering::Relaxed) {
                    break;
                }
                let label = format!("{side}{i:05}");
                if bb1.post(item(&label), Bytes::new()).await.is_ok() {
                    accepted.push(label);
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            accepted
        }));
        let (bb2, stop2) = (Arc::clone(bb), Arc::clone(&stop));
        consumers.push(tokio::spawn(async move {
            let mut done = Vec::new();
            while !stop2.load(std::sync::atomic::Ordering::Relaxed) {
                if let Ok(Some(f)) = bb2.claim(&Predicate::new()).await {
                    tokio::time::sleep(Duration::from_millis(15)).await;
                    match bb2.ack(f.id).await {
                        Ok(()) => done.push(f.attributes["item"].clone()),
                        Err(BlackboardError::NotFound) => {}
                        Err(e) => panic!("ack: {e}"),
                    }
                } else {
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
            }
            done
        }));
    }
    let c = connect(&[&w, &l]).await;
    one_primary(ns, &w, &[&l]).await;
    tokio::time::sleep(Duration::from_secs(1)).await;
    stop.store(true, std::sync::atomic::Ordering::Relaxed);
    let mut accepted = Vec::new();
    for h in writers {
        accepted.extend(h.await.unwrap());
    }
    let mut seen = Vec::new();
    for h in consumers {
        seen.extend(h.await.unwrap());
    }
    seen.extend(w.labels().await);
    let consumed = seen.len();
    seen.sort();
    seen.dedup();
    assert_eq!(consumed, seen.len(), "a completed fact is not served again, nor one fact twice");
    accepted.sort();
    let missing: Vec<&String> = accepted.iter().filter(|a| seen.binary_search(a).is_err()).collect();
    assert!(missing.is_empty(), "{} accepted of {} are neither consumed nor on the board: {missing:?}", missing.len(), accepted.len());
    w.stop().await;
    l.stop().await;
    c.shutdown().await;
}
