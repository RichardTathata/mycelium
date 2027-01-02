//! A board's stores on real nodes: that a mirror gets what the primary holds, that neither a crash, a stop nor a lost log hides or
//! loses a fact, that two primaries become one, and what is refused at the start. Each node has a runtime of its own, so that it can
//! be killed. Who serves when, and every order of events, is the ledger's to show (`src/item_ledger/role/`, `mycelium-model`).

use bytes::Bytes;
use mycelium::{GossipAgent, GossipConfig, NodeId};
use mycelium_blackboard::{Blackboard, BlackboardError, BoardConfig, BoardRole, ClaimId, Claimed, ItemId, Predicate};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

const KIB: usize = 1024;

struct Node {
    rt: Rt,
    port: u16,
    agent: Arc<GossipAgent>,
    bb: Arc<Blackboard>,
    cfg: BoardConfig,
}

/// A runtime may not be dropped inside another's task, as a failing assertion would do.
struct Rt(Option<tokio::runtime::Runtime>);
impl Drop for Rt {
    fn drop(&mut self) {
        if let Some(rt) = self.0.take() {
            rt.shutdown_background();
        }
    }
}
impl std::ops::Deref for Rt {
    type Target = tokio::runtime::Runtime;
    fn deref(&self) -> &tokio::runtime::Runtime {
        self.0.as_ref().expect("taken only by drop")
    }
}

impl Node {
    async fn start(port: u16, bootstrap: u16, cfg: BoardConfig) -> Node {
        Self::start_with(port, bootstrap, cfg, true).await
    }

    /// `join_first`: open the board only once a peer is known, so an `Auto` pair elects from one ring. A restarted
    /// node does not wait: it opens the board after `agent.start()`, as the crate doc shows.
    async fn start_with(port: u16, bootstrap: u16, cfg: BoardConfig, join_first: bool) -> Node {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let rt = Rt(Some(tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap()));
            let c = cfg.clone();
            let built = rt
                .spawn(async move {
                    let mut g = GossipConfig::default();
                    g.bind_port = port;
                    g.health_check_max_jitter_ms = 50;
                    if bootstrap != port {
                        g.bootstrap_peers = vec![NodeId::new("127.0.0.1", bootstrap).unwrap()];
                    }
                    g.swim_failure_detector = false; // as tests/failover.rs: evaporation timing, pinned
                    let agent = Arc::new(GossipAgent::new(NodeId::new("127.0.0.1", port).unwrap(), g));
                    agent.start().await.map_err(|e| e.to_string())?;
                    if join_first && bootstrap != port {
                        let end = Instant::now() + Duration::from_secs(10);
                        while agent.peers().is_empty() && Instant::now() < end {
                            tokio::time::sleep(Duration::from_millis(20)).await;
                        }
                    }
                    let bb = Blackboard::new(Arc::clone(&agent), c).await.map_err(|e| e.to_string())?;
                    Ok::<_, String>((agent, bb))
                })
                .await
                .unwrap();
            match built {
                Ok((agent, bb)) => return Node { rt, port, agent, bb, cfg },
                // The port, or the log's lock, of the node this one replaces is still held.
                Err(e) => {
                    drop(rt);
                    assert!(Instant::now() < deadline, "node on {port} did not start: {e}");
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
            }
        }
    }

    /// The process dies: no advertisement withdrawn, no log synced.
    fn crash(self) {
        drop(self);
    }

    /// An orderly stop, as a service manager's restart makes it.
    async fn stop(self) {
        let (bb, agent) = (Arc::clone(&self.bb), Arc::clone(&self.agent));
        self.rt.spawn(async move {
            bb.shutdown().await;
            agent.shutdown().await;
        }).await.unwrap();
    }

    fn mirrored(&self) -> usize {
        self.bb.local_depth().map_or(0, |d| d.available as usize)
    }
    fn role(&self) -> &'static str {
        match (self.bb.is_primary(), self.bb.is_secondary()) {
            (true, _) => "primary",
            (_, true) => "secondary",
            _ => "none",
        }
    }
}

async fn eventually(within: Duration, cond: impl Fn() -> bool) -> bool {
    let end = Instant::now() + within;
    while Instant::now() < end {
        if cond() {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    cond()
}

fn cfg(ns: &str, role: BoardRole, wal: Option<&Path>) -> BoardConfig {
    let mut c = BoardConfig::default();
    c.namespace = Arc::from(ns);
    c.role = role;
    c.cap_refresh = Duration::from_secs(1);
    c.hurry = 10; // a look is a third of the default
    c.persist = wal.is_some();
    if let Some(w) = wal {
        c.wal_path = w.to_path_buf();
        c.checkpoint_every = 1;
    }
    c
}

fn temp_wal(name: &str) -> PathBuf {
    let p = std::env::temp_dir().join(format!("mbb-stores-{}-{name}.wal", std::process::id()));
    let _ = std::fs::remove_dir_all(&p);
    p
}

async fn pair(ns: &str, role: BoardRole, logs: Option<[&Path; 2]>) -> (Node, Node) {
    let (pa, pb) = (mycelium::test_util::alloc_port(), mycelium::test_util::alloc_port());
    let second = if role == BoardRole::Primary { BoardRole::Secondary } else { role };
    let a = Node::start(pa, pa, cfg(ns, role, logs.map(|l| l[0]))).await;
    let b = Node::start(pb, pa, cfg(ns, second, logs.map(|l| l[1]))).await;
    let settled = eventually(Duration::from_secs(40), || BTreeSet::from([a.role(), b.role()]) == BTreeSet::from(["primary", "secondary"])).await;
    assert!(settled, "{ns}: {} and {}", a.role(), b.role());
    if a.bb.is_primary() { (a, b) } else { (b, a) }
}

/// Attributes of a fact that no other has.
fn named(n: impl std::fmt::Display) -> BTreeMap<String, String> {
    BTreeMap::from([("item".to_string(), n.to_string())])
}

async fn post(at: &Node, n: impl std::fmt::Display, payload: impl Into<Bytes>) -> ItemId {
    at.bb.post(named(n), payload.into()).await.unwrap()
}

async fn claim(at: &Node, n: impl std::fmt::Display) -> Option<ClaimId> {
    at.bb.claim(&Predicate::new().eq("item", n.to_string())).await.unwrap().map(|c| c.claim)
}

async fn ack(at: &Node, n: impl std::fmt::Display) {
    let claim = claim(at, n).await.expect("it can be claimed");
    at.bb.ack(claim).await.unwrap();
}

/// Everything that can be claimed, each acked; fails if a fact comes twice.
async fn drain(from: &Node) -> BTreeSet<ItemId> {
    let mut got = BTreeSet::new();
    while let Some(Claimed { claim, fact }) = from.bb.claim(&Predicate::new()).await.unwrap() {
        from.bb.ack(claim).await.unwrap();
        assert!(got.insert(fact.id), "{} came twice", fact.id);
    }
    got
}

fn temp_dirs(ns: &str) -> [PathBuf; 2] {
    [temp_wal(&format!("{ns}-1")), temp_wal(&format!("{ns}-2"))]
}

// ── A mirror gets what the primary holds ─────────────────────────────────────

/// More than a frame, in many facts and in a few large ones, put before the mirror is there; and the primary dies.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_mirror_that_joins_late_gets_all_and_serves_it() {
    for (ns, logged, sizes) in [("many", false, vec![60 * KIB; 240]), ("large", true, vec![3 * KIB * KIB; 5])] {
        let path = temp_wal(ns);
        let (pa, pb) = (mycelium::test_util::alloc_port(), mycelium::test_util::alloc_port());
        let a = Node::start(pa, pa, cfg(ns, BoardRole::Primary, logged.then_some(path.as_path()))).await;
        let mut put = BTreeSet::new();
        for (i, n) in sizes.iter().enumerate() {
            put.insert(post(&a, i, vec![7; *n]).await);
        }
        let b = Node::start(pb, pa, cfg(ns, BoardRole::Secondary, None)).await;
        assert!(eventually(Duration::from_secs(40), || b.mirrored() == sizes.len()).await, "{ns}: {} of {}", b.mirrored(), sizes.len());
        a.crash();
        assert!(eventually(Duration::from_secs(40), || b.bb.is_primary()).await, "{ns}: the mirror takes over");
        assert_eq!(drain(&b).await, put, "{ns}");
        let _ = std::fs::remove_dir_all(&path);
    }
}

/// The largest fact is taken and mirrored; one byte more is refused with that limit, on every node, whether the payload makes it so or the
/// attributes. A name or value that its length field cannot hold is refused at every door.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_fact_is_refused_where_no_mirror_could_have_it() {
    let (a, b) = pair("huge", BoardRole::Primary, None).await;
    let refusal = |r: Result<ItemId, BlackboardError>| match r {
        Err(BlackboardError::FactTooLarge { size, limit }) => (size, limit),
        other => panic!("not refused by size: {other:?}"),
    };
    let huge = 11 * KIB * KIB;
    let (size, limit) = refusal(a.bb.post(named("x"), Bytes::from(vec![0; huge])).await);
    let around = size - huge;
    assert!(limit < mycelium::MAX_FRAME_BYTES && limit > 10_000_000);
    let many: BTreeMap<String, String> = (0..170).map(|i| (i.to_string(), "v".repeat(65_000))).collect();
    let (long, word) = ("n".repeat(65_536), "w".to_string());
    for node in [&a, &b] {
        assert_eq!(refusal(node.bb.post(named("x"), Bytes::from(vec![7; limit - around + 1])).await), (limit + 1, limit));
        refusal(node.bb.post(many.clone(), Bytes::new()).await);
        for p in [Predicate::new().present(long.clone()), Predicate::new().eq(word.clone(), long.clone())] {
            assert!(matches!(node.bb.read(&p).await, Err(BlackboardError::AttributesTooLong { .. })));
            assert!(matches!(node.bb.claim(&p).await, Err(BlackboardError::AttributesTooLong { .. })));
        }
        for attributes in [BTreeMap::from([(long.clone(), word.clone())]), BTreeMap::from([(word.clone(), long.clone())])] {
            assert!(matches!(node.bb.post(attributes, Bytes::new()).await, Err(BlackboardError::AttributesTooLong { .. })));
        }
        post(node, "x", vec![9; limit - around]).await;
    }
    assert!(eventually(Duration::from_secs(20), || b.mirrored() == 2).await, "{} of 2", b.mirrored());
    // both match, and do not fit one answer: the caller on the other node is told so, and by a narrower question it gets one
    assert_eq!(a.bb.read(&Predicate::new()).await.unwrap().len(), 2);
    let told = b.bb.read(&Predicate::new()).await.unwrap_err().to_string();
    assert!(told.contains("narrow the predicate"), "{told}");
    assert!(b.bb.claim(&Predicate::new()).await.unwrap().is_some());
}

/// Posts and acks while the mirror is filled: it holds what the primary holds, no less and no more.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn writes_while_a_mirror_fills_are_neither_lost_nor_undone() {
    let (pa, pb) = (mycelium::test_util::alloc_port(), mycelium::test_util::alloc_port());
    let a = Node::start(pa, pa, cfg("busy", BoardRole::Primary, None)).await;
    let mut live = BTreeSet::new();
    for i in 0..400 {
        live.insert(post(&a, i, vec![1; 60 * KIB]).await);
    }
    let b = Node::start(pb, pa, cfg("busy", BoardRole::Secondary, None)).await;
    let (end, mut during, mut after) = (Instant::now() + Duration::from_secs(40), 0, 0);
    while after < 20 {
        assert!(Instant::now() < end, "the mirror holds {}", b.mirrored());
        live.insert(post(&a, "new", "new").await);
        let Claimed { claim, fact } = a.bb.claim(&Predicate::new()).await.unwrap().unwrap();
        a.bb.ack(claim).await.unwrap();
        live.remove(&fact.id);
        during += 1;
        after += u32::from(b.mirrored() >= live.len());
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    assert!(eventually(Duration::from_secs(15), || b.mirrored() == live.len()).await, "{} of {}", b.mirrored(), live.len());
    // as many, and the last one posted may still be under way in the place of the last one finished
    tokio::time::sleep(Duration::from_secs(1)).await;
    a.crash();
    assert!(eventually(Duration::from_secs(40), || b.bb.is_primary()).await, "the mirror takes over");
    assert_eq!(drain(&b).await, live, "with {during} writes");
}

// ── A primary that ends and is back (#1181) ──────────────────────────────────

#[derive(Clone, Copy, Debug, PartialEq)]
enum End {
    Crash,
    Stop,
    /// Back only after the mirror took over.
    Late,
}

/// Three facts at the primary, mirrored; it ends and is back. A client must get all three, each once.
async fn restart(name: &str, role: BoardRole, log: bool, lose_log: bool, end: End) {
    let what = format!("{name} {role:?} log={log} lost={lose_log} {end:?}");
    let ns = format!("{name}-{role:?}-{log}-{lose_log}-{end:?}");
    let dirs = temp_dirs(&ns);
    let (p, m) = pair(&ns, role, log.then_some([&dirs[0], &dirs[1]])).await;
    let mut put = BTreeSet::new();
    for i in 0..3u8 {
        put.insert(post(&p, i, vec![i]).await);
    }
    assert!(eventually(Duration::from_secs(15), || m.mirrored() == 3).await, "{what}: the mirror holds the facts");
    let client = Node::start(mycelium::test_util::alloc_port(), m.port, cfg(&ns, BoardRole::Client, None)).await;
    let (port, peer) = (p.port, m.port);
    // `pair` may have swapped the two: the log goes with the port
    let config = p.cfg.clone();
    if end == End::Stop { p.stop().await } else { p.crash() }
    if end == End::Late {
        assert!(eventually(Duration::from_secs(40), || m.bb.is_primary()).await, "{what}: the mirror takes over");
    }
    if lose_log {
        std::fs::remove_dir_all(&config.wal_path).unwrap();
    }
    let p = Node::start_with(port, peer, config, false).await;
    let mut got = BTreeSet::new();
    let end = Instant::now() + Duration::from_secs(60);
    while got.len() < 3 {
        // a call waits for ten looks, 10 s here: less than a node that is back may take to hear the others
        let mut told = client.bb.claim(&Predicate::new()).await;
        while matches!(told, Err(BlackboardError::NoProvider)) && Instant::now() < end {
            told = client.bb.claim(&Predicate::new()).await;
        }
        let Ok(Some(Claimed { claim, fact })) = told else { panic!("{what}: {told:?}; {} {}, {} {}", p.role(), p.mirrored(), m.role(), m.mirrored()) };
        client.bb.ack(claim).await.unwrap();
        assert!(got.insert(fact.id), "{what}: {} came twice", fact.id);
    }
    assert_eq!(got, put, "{what}");
    let one = || BTreeSet::from([p.role(), m.role()]) == BTreeSet::from(["primary", "secondary"]);
    assert!(eventually(Duration::from_secs(40), one).await, "{what}: one primary and its mirror, not {} and {}", p.role(), m.role());
    for dir in dirs {
        let _ = std::fs::remove_dir_all(dir);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_primary_that_is_back_with_its_log_serves_its_facts() {
    tokio::join!(restart("log", BoardRole::Primary, true, false, End::Crash), restart("log", BoardRole::Primary, true, false, End::Stop));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_primary_that_is_back_empty_does_not_hide_what_its_mirror_has() {
    restart("empty", BoardRole::Primary, false, false, End::Crash).await;
    restart("empty", BoardRole::Primary, false, false, End::Stop).await;
    restart("empty", BoardRole::Primary, false, false, End::Late).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_primary_whose_log_was_lost_does_not_hide_what_its_mirror_has() {
    restart("lost", BoardRole::Primary, true, true, End::Crash).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_auto_primary_that_is_back_empty_does_not_hide_what_its_mirror_has() {
    restart("auto", BoardRole::Auto, false, false, End::Crash).await;
    restart("auto", BoardRole::Auto, false, false, End::Stop).await;
    restart("auto", BoardRole::Auto, false, false, End::Late).await;
}

// ── Callers while the role moves ─────────────────────────────────────────────

/// What is asked while nobody serves waits for the next primary.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn callers_ride_out_a_change_of_primary() {
    for stop in [true, false] {
        let ns = &format!("ride-{stop}");
        let (p, m) = pair(ns, BoardRole::Primary, None).await;
        let client = Node::start(mycelium::test_util::alloc_port(), m.port, cfg(ns, BoardRole::Client, None)).await;
        let (a, b) = (post(&client, "a", "a").await, post(&client, "b", "b").await);
        let claimed = claim(&client, "a").await.unwrap();
        assert_eq!((claimed.fact, claim(&client, "b").await.map(|c| c.fact)), (a, Some(b)));
        assert!(eventually(Duration::from_secs(10), || m.bb.local_depth().is_some_and(|d| d.available + d.inflight == 2)).await);
        if stop {
            p.stop().await;
        } else {
            p.crash();
            // until then its advertisement stands, and a request to it gets no answer, which is not asked for again
            assert!(eventually(Duration::from_secs(40), || m.bb.is_primary()).await);
        }
        let begun = Instant::now();
        let (posted, acked) = tokio::join!(client.bb.post(named("c"), Bytes::new()), client.bb.ack(claimed));
        acked.unwrap();
        assert!(!stop || begun.elapsed() < Duration::from_secs(5), "a stop hands the role over: {:?}", begun.elapsed());
        assert_eq!(client.bb.read(&Predicate::new().eq("item", "c")).await.unwrap()[0].id, posted.unwrap());
        // who had claimed the other still has it after a stop; a crash forgets that, and it is offered again
        assert_eq!(claim(&client, "b").await.map(|c| c.fact), (!stop).then_some(b));
    }
}

// ── Two primaries become one (#1176) ─────────────────────────────────────────

/// Two stores of one earlier life, each served alone for a while: no fact is lost when they meet, and what
/// one of them finished stays finished.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn two_primaries_that_meet_become_one() {
    for (ns, role) in [("met-auto", BoardRole::Auto), ("met-fixed", BoardRole::Primary)] {
        let dirs = temp_dirs(ns);
        let logs = [dirs[0].as_path(), dirs[1].as_path()];
        let (a, b) = pair(ns, role, Some(logs)).await;
        let mut ids = Vec::new();
        for i in 0..6 {
            ids.push(post(&a, i, "").await);
        }
        assert!(eventually(Duration::from_secs(15), || b.mirrored() == 6).await);
        let (ca, cb) = (a.cfg.clone(), b.cfg.clone());
        b.stop().await;
        a.stop().await;
        // each alone, with what both held
        let (pa, pb) = (mycelium::test_util::alloc_port(), mycelium::test_util::alloc_port());
        let fixed = |mut c: BoardConfig| { c.role = role; c };
        let a = Node::start(pa, pa, fixed(ca)).await;
        let b = Node::start(pb, pb, fixed(cb)).await;
        assert!(eventually(Duration::from_secs(40), || a.bb.is_primary() && b.bb.is_primary()).await, "{ns}: both serve");
        let (only_a, only_b) = (post(&a, "a", "").await, post(&b, "b", "").await);
        ack(&a, 0).await;
        ack(&b, 1).await;
        // claimed and acked at both: each is told that it is done, and it is
        ack(&a, 2).await;
        ack(&b, 2).await;
        a.agent.connect_peer(NodeId::new("127.0.0.1", pb).unwrap());
        b.agent.connect_peer(NodeId::new("127.0.0.1", pa).unwrap());
        let one = || BTreeSet::from([a.role(), b.role()]) == BTreeSet::from(["primary", "secondary"]) && a.mirrored() == 5 && b.mirrored() == 5;
        assert!(eventually(Duration::from_secs(60), one).await, "{ns}: {} {}, {} {}", a.role(), a.mirrored(), b.role(), b.mirrored());
        assert_eq!(a.bb.facts_dropped() + b.bb.facts_dropped(), 0);
        let served = if a.bb.is_primary() { &a } else { &b };
        assert_eq!(drain(served).await, BTreeSet::from([ids[3], ids[4], ids[5], only_a, only_b]), "{ns}");
        for dir in dirs {
            let _ = std::fs::remove_dir_all(dir);
        }
    }
}

/// Two that served apart meet through a third node, which mirrors the board. That one has the work of both, and so has whoever serves
/// after the primary dies.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_mirror_of_two_primaries_has_the_work_of_both() {
    let ns = "third";
    let (pa, pb, pc) = (mycelium::test_util::alloc_port(), mycelium::test_util::alloc_port(), mycelium::test_util::alloc_port());
    let a = Node::start(pa, pa, cfg(ns, BoardRole::Primary, None)).await;
    let b = Node::start(pb, pb, cfg(ns, BoardRole::Primary, None)).await;
    assert!(eventually(Duration::from_secs(40), || a.bb.is_primary() && b.bb.is_primary()).await, "both serve");
    let mut live = BTreeSet::new();
    for i in 0..4 {
        live.insert(post(&a, format!("a{i}"), "").await);
        live.insert(post(&b, format!("b{i}"), "").await);
    }
    for node in [&a, &b] {
        let Claimed { claim, fact } = node.bb.claim(&Predicate::new()).await.unwrap().unwrap();
        node.bb.ack(claim).await.unwrap();
        live.remove(&fact.id);
    }
    let c = Node::start(pc, pa, cfg(ns, BoardRole::Secondary, None)).await;
    c.agent.connect_peer(NodeId::new("127.0.0.1", pb).unwrap());
    b.agent.connect_peer(NodeId::new("127.0.0.1", pc).unwrap());
    let nodes = [&a, &b, &c];
    let one = || nodes.iter().filter(|n| n.bb.is_primary()).count() == 1 && nodes.iter().filter(|n| n.bb.is_secondary()).count() == 2;
    let all = || nodes.iter().all(|n| n.mirrored() == live.len());
    let seen = || nodes.map(|n| format!("{} {}", n.role(), n.mirrored())).join(", ");
    assert!(eventually(Duration::from_secs(60), || one() && all()).await, "{}", seen());
    assert!(!c.bb.is_primary(), "a configured primary that holds something comes before it");
    let (primary, other) = if a.bb.is_primary() { (a, b) } else { (b, a) };
    primary.crash();
    assert!(eventually(Duration::from_secs(40), || c.bb.is_primary() || other.bb.is_primary()).await, "a mirror takes over");
    let serves = if c.bb.is_primary() { &c } else { &other };
    assert_eq!(drain(serves).await, live);
}

// ── A rolling restart under work ─────────────────────────────────────────────

/// Ten more are finished from now on, and not in the time that a machine takes: how many a second is no matter here.
async fn goes_on(finished: &std::sync::atomic::AtomicU64, when: String) {
    use std::sync::atomic::Ordering::Relaxed;
    let so_far = finished.load(Relaxed);
    assert!(eventually(Duration::from_secs(30), || finished.load(Relaxed) >= so_far + 10).await, "{when}: {} finished, and no ten more in 30 s", so_far);
}

/// Three nodes with logs, each stopped and started again in turn, as an upgrade of the node does it, while a client goes on posting and acking.
/// Every fact that was accepted is acked, none twice, and nobody waits long.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_rolling_restart_under_work_loses_nothing_and_repeats_nothing() {
    let ns = "rolling";
    let ports: Vec<u16> = (0..3).map(|_| mycelium::test_util::alloc_port()).collect();
    let dirs: Vec<PathBuf> = (0..3).map(|i| temp_wal(&format!("{ns}-{i}"))).collect();
    let mut nodes: Vec<Option<Node>> = Vec::new();
    for i in 0..3 {
        nodes.push(Some(Node::start(ports[i], ports[0], cfg(ns, BoardRole::Auto, Some(&dirs[i]))).await));
    }
    let settled = |nodes: &[Option<Node>]| {
        let n = |f: fn(&Node) -> bool| nodes.iter().flatten().filter(|n| f(n)).count();
        n(|n| n.bb.is_primary()) == 1 && n(|n| n.bb.is_secondary()) == 2
    };
    assert!(eventually(Duration::from_secs(60), || settled(&nodes)).await, "one serves, two mirror");
    // the client knows all three, so that it loses none of its ways
    let client = Node::start(mycelium::test_util::alloc_port(), ports[0], cfg(ns, BoardRole::Client, None)).await;
    for p in &ports[1..] {
        client.agent.connect_peer(NodeId::new("127.0.0.1", *p).unwrap());
    }
    let (bb, over) = (Arc::clone(&client.bb), Arc::new(std::sync::atomic::AtomicBool::new(false)));
    let finished = Arc::new(std::sync::atomic::AtomicU64::new(0));
    let (stop, acked) = (Arc::clone(&over), Arc::clone(&finished));
    let work = client.rt.spawn(async move {
        let (mut put, mut done, mut longest) = (BTreeSet::new(), Vec::new(), Duration::ZERO);
        for n in 0u32.. {
            let begun = Instant::now();
            if !stop.load(std::sync::atomic::Ordering::Relaxed) {
                put.insert(bb.post(named(n), Bytes::new()).await.unwrap());
            }
            let Some(Claimed { claim, fact }) = bb.claim(&Predicate::new()).await.unwrap() else { break };
            bb.ack(claim).await.unwrap();
            acked.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            done.push(fact.id);
            longest = longest.max(begun.elapsed());
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        (put, done, longest)
    });
    for i in 0..3 {
        tokio::time::sleep(Duration::from_secs(1)).await;
        nodes[i].take().unwrap().stop().await;
        tokio::time::sleep(Duration::from_millis(500)).await;
        goes_on(&finished, format!("while node {i} is away")).await;
        nodes[i] = Some(Node::start_with(ports[i], ports[(i + 1) % 3], cfg(ns, BoardRole::Auto, Some(&dirs[i])), false).await);
        assert!(eventually(Duration::from_secs(60), || settled(&nodes)).await, "after node {i}: {:?}", nodes.iter().flatten().map(Node::role).collect::<Vec<_>>());
        goes_on(&finished, format!("with node {i} back")).await;
    }
    over.store(true, std::sync::atomic::Ordering::Relaxed);
    let (put, done, longest) = work.await.unwrap();
    let once: BTreeSet<_> = done.iter().copied().collect();
    assert_eq!(done.len(), once.len(), "something was finished twice");
    assert_eq!(once, put);
    assert!(longest < Duration::from_secs(8), "{} facts, the longest wait {longest:?}", put.len());
    for dir in dirs {
        let _ = std::fs::remove_dir_all(dir);
    }
}

// ── What is refused at the start ─────────────────────────────────────────────

async fn refused(cfg: BoardConfig) -> String {
    let port = mycelium::test_util::alloc_port();
    let mut g = GossipConfig::default();
    g.bind_port = port;
    let agent = Arc::new(GossipAgent::new(NodeId::new("127.0.0.1", port).unwrap(), g));
    agent.start().await.unwrap();
    let said = match Blackboard::new(Arc::clone(&agent), cfg).await {
        Ok(_) => "started".into(),
        Err(e) => e.to_string(),
    };
    agent.shutdown().await;
    said
}

/// A log of Mycelium 2.x is refused by name and not touched, also where all its work is finished: that is for the operator to know.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_log_of_2x_is_refused_by_name() {
    // as 2.46 wrote them: the header, and one record that says fact 7 is done
    let header = b"MBBWAL\x01\x00".to_vec();
    let finished = [&header[..], &[3], &7u64.to_le_bytes()].concat();
    for (name, bytes) in [("header-only", header.clone()), ("all-finished", finished)] {
        let path = temp_wal(name);
        std::fs::write(&path, &bytes).unwrap();
        for role in [BoardRole::Primary, BoardRole::Secondary, BoardRole::Auto] {
            let said = refused(cfg(name, role, Some(&path))).await;
            assert!(said.contains("blackboard log of Mycelium 2.x") && said.contains("Finish its work with a 2.x release"), "{role:?}: {said}");
        }
        assert_eq!(std::fs::read(&path).unwrap(), bytes, "it was not changed");
        std::fs::remove_file(&path).unwrap();
    }
}

/// One node runs one store of a board; and only its user can read what the store keeps, whoever made the folder.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_store_is_one_on_its_node_and_private() {
    let dir = temp_wal("private");
    std::fs::create_dir_all(&dir).unwrap();
    #[cfg(unix)]
    std::fs::set_permissions(&dir, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    let port = mycelium::test_util::alloc_port();
    let a = Node::start(port, port, cfg("one", BoardRole::Primary, Some(&dir))).await;
    post(&a, "x", "secret").await;
    let second = Blackboard::new(Arc::clone(&a.agent), cfg("one", BoardRole::Secondary, None)).await;
    assert!(matches!(&second, Err(BlackboardError::Start(e)) if e.to_string().contains("blackboard/one already")), "{:?}", second.err());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&dir), 0o700);
        let files: Vec<PathBuf> = std::fs::read_dir(&dir).unwrap().map(|e| e.unwrap().path()).collect();
        assert!(files.len() >= 2, "the log and its lock: {files:?}");
        for file in files {
            assert_eq!(mode(&file), 0o600, "{}", file.display());
        }
    }
    a.stop().await;
    let _ = std::fs::remove_dir_all(&dir);
}
