//! A space's stores on real nodes: that a mirror gets what the primary holds, that neither a crash, a stop nor a lost log hides or
//! loses an item, that two primaries become one, and what is refused at the start. Each node has a runtime of its own, so that it can
//! be killed. Who serves when, and every order of events, is the ledger's to show (`src/item_ledger/role/`, `mycelium-model`).

use bytes::Bytes;
use mycelium::{GossipAgent, GossipConfig, NodeId};
use mycelium_tuple_space::{ItemRef, TupleConfig, TupleError, TupleRole, TupleSpace};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

const KIB: usize = 1024;

struct Node {
    rt: Rt,
    port: u16,
    agent: Arc<GossipAgent>,
    ts: Arc<TupleSpace>,
    cfg: TupleConfig,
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
    async fn start(port: u16, bootstrap: u16, cfg: TupleConfig) -> Node {
        Self::start_with(port, bootstrap, cfg, true).await
    }

    /// `join_first`: open the space only once a peer is known, so an `Auto` pair elects from one ring. A restarted
    /// node does not wait: it opens the space after `agent.start()`, as the crate doc shows.
    async fn start_with(port: u16, bootstrap: u16, cfg: TupleConfig, join_first: bool) -> Node {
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
                    let ts = TupleSpace::new(Arc::clone(&agent), c).await.map_err(|e| e.to_string())?;
                    Ok::<_, String>((agent, ts))
                })
                .await
                .unwrap();
            match built {
                Ok((agent, ts)) => return Node { rt, port, agent, ts, cfg },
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
        let (ts, agent) = (Arc::clone(&self.ts), Arc::clone(&self.agent));
        self.rt.spawn(async move {
            ts.shutdown().await;
            agent.shutdown().await;
        }).await.unwrap();
    }

    fn mirrored(&self) -> usize {
        self.ts.local_depth(None).map(|d| d.iter().map(|s| s.depth as usize).sum()).unwrap_or(0)
    }
    fn role(&self) -> &'static str {
        match (self.ts.is_primary(), self.ts.is_secondary()) {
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

fn cfg(ns: &str, role: TupleRole, wal: Option<&Path>) -> TupleConfig {
    let mut c = TupleConfig::default();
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
    let p = std::env::temp_dir().join(format!("mts-stores-{}-{name}.wal", std::process::id()));
    let _ = std::fs::remove_dir_all(&p);
    p
}

async fn pair(ns: &str, role: TupleRole, logs: Option<[&Path; 2]>) -> (Node, Node) {
    let (pa, pb) = (mycelium::test_util::alloc_port(), mycelium::test_util::alloc_port());
    let second = if role == TupleRole::Primary { TupleRole::Secondary } else { role };
    let a = Node::start(pa, pa, cfg(ns, role, logs.map(|l| l[0]))).await;
    let b = Node::start(pb, pa, cfg(ns, second, logs.map(|l| l[1]))).await;
    let settled = eventually(Duration::from_secs(40), || BTreeSet::from([a.role(), b.role()]) == BTreeSet::from(["primary", "secondary"])).await;
    assert!(settled, "{ns}: {} and {}", a.role(), b.role());
    if a.ts.is_primary() { (a, b) } else { (b, a) }
}

/// Everything that can be taken, each acked; fails if an item comes twice.
async fn drain(from: &Node) -> BTreeSet<ItemRef> {
    let mut got = BTreeSet::new();
    while let Ok((id, _)) = from.ts.take("s", Duration::from_millis(300)).await {
        from.ts.ack(id).await.unwrap();
        assert!(got.insert(id), "{id} came twice");
    }
    got
}

fn temp_dirs(ns: &str) -> [PathBuf; 2] {
    [temp_wal(&format!("{ns}-1")), temp_wal(&format!("{ns}-2"))]
}

// ── A mirror gets what the primary holds ─────────────────────────────────────

/// More than a frame, in many items and in a few large ones, put before the mirror is there; and the primary dies.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_mirror_that_joins_late_gets_all_and_serves_it() {
    for (ns, logged, sizes) in [("many", false, vec![60 * KIB; 240]), ("large", true, vec![3 * KIB * KIB; 5])] {
        let path = temp_wal(ns);
        let (pa, pb) = (mycelium::test_util::alloc_port(), mycelium::test_util::alloc_port());
        let a = Node::start(pa, pa, cfg(ns, TupleRole::Primary, logged.then_some(path.as_path()))).await;
        let mut put = BTreeSet::new();
        for n in &sizes {
            put.insert(a.ts.put("s", Bytes::from(vec![7; *n])).await.unwrap());
        }
        let b = Node::start(pb, pa, cfg(ns, TupleRole::Secondary, None)).await;
        assert!(eventually(Duration::from_secs(40), || b.mirrored() == sizes.len()).await, "{ns}: {} of {}", b.mirrored(), sizes.len());
        a.crash();
        assert!(eventually(Duration::from_secs(40), || b.ts.is_primary()).await, "{ns}: the mirror takes over");
        assert_eq!(drain(&b).await, put, "{ns}");
        let _ = std::fs::remove_dir_all(&path);
    }
}

/// The largest payload is taken and mirrored, put or completed; one byte more is refused with that limit, on every node, and a refused
/// `complete` leaves the item with its worker.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_payload_is_refused_where_no_mirror_could_have_it() {
    let (a, b) = pair("huge", TupleRole::Primary, None).await;
    let refusal = |r: Result<ItemRef, TupleError>| match r {
        Err(TupleError::ItemTooLarge { size, limit }) => (size, limit),
        other => panic!("not refused by size: {other:?}"),
    };
    let huge = 11 * KIB * KIB;
    let (size, limit) = refusal(a.ts.put("s", Bytes::from(vec![0; huge])).await);
    assert!(size == huge && limit < mycelium::MAX_FRAME_BYTES && limit > 10_000_000);
    let over = Bytes::from(vec![7; limit + 1]);
    let id = a.ts.put("s", Bytes::from_static(b"x")).await.unwrap();
    assert_eq!(a.ts.take("s", Duration::from_secs(1)).await.unwrap().0, id);
    for node in [&a, &b] {
        assert_eq!(refusal(node.ts.put("s", over.clone()).await), (limit + 1, limit));
        assert_eq!(refusal(node.ts.put_keyed("s", "key", over.clone()).await).1, limit - 3, "the key takes its own bytes");
        refusal(node.ts.complete(id, "s", over.clone()).await);
        refusal(node.ts.complete_keyed(id, "s", "key", over.clone()).await);
    }
    // and a name that its length field cannot hold, at every door
    let (long, none) = ("n".repeat(65_536), Bytes::new());
    for node in [&a, &b] {
        let wait = Duration::from_millis(1);
        let refused = [
            node.ts.put(&long, none.clone()).await.err(),
            node.ts.put_keyed("s", &long, none.clone()).await.err(),
            node.ts.complete(id, &long, none.clone()).await.err(),
            node.ts.complete_keyed(id, "s", &long, none.clone()).await.err(),
            node.ts.take(&long, wait).await.err(),
            node.ts.take_by_key("s", &long, wait).await.err(),
            node.ts.depth(Some(&long)).await.err(),
        ];
        for (door, e) in refused.iter().enumerate() {
            assert!(matches!(e, Some(TupleError::NameTooLong { .. })), "door {door}: {e:?}");
        }
    }
    b.ts.complete(id, "s", Bytes::from(vec![9; limit])).await.expect("the largest, from another node, by the worker that still has it");
    a.ts.put("s", Bytes::from(vec![9; limit])).await.expect("the largest");
    assert!(eventually(Duration::from_secs(20), || b.mirrored() == 2).await, "{} of 2", b.mirrored());
}

/// Puts and completions while the mirror is filled: it holds what the primary holds, no less and no more.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn writes_while_a_mirror_fills_are_neither_lost_nor_undone() {
    let (pa, pb) = (mycelium::test_util::alloc_port(), mycelium::test_util::alloc_port());
    let a = Node::start(pa, pa, cfg("busy", TupleRole::Primary, None)).await;
    let mut live = BTreeSet::new();
    for _ in 0..400 {
        live.insert(a.ts.put("s", Bytes::from(vec![1; 60 * KIB])).await.unwrap());
    }
    let b = Node::start(pb, pa, cfg("busy", TupleRole::Secondary, None)).await;
    let (end, mut during, mut after) = (Instant::now() + Duration::from_secs(40), 0, 0);
    while after < 20 {
        assert!(Instant::now() < end, "the mirror holds {}", b.mirrored());
        live.insert(a.ts.put("s", Bytes::from_static(b"new")).await.unwrap());
        let (id, _) = a.ts.take("s", Duration::from_secs(1)).await.unwrap();
        a.ts.ack(id).await.unwrap();
        live.remove(&id);
        during += 1;
        after += u32::from(b.mirrored() >= live.len());
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    assert!(eventually(Duration::from_secs(15), || b.mirrored() == live.len()).await, "{} of {}", b.mirrored(), live.len());
    // as many, and the last one posted may still be under way in the place of the last one finished
    tokio::time::sleep(Duration::from_secs(1)).await;
    a.crash();
    assert!(eventually(Duration::from_secs(40), || b.ts.is_primary()).await, "the mirror takes over");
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

/// Three items at the primary, mirrored; it ends and is back. A client must get all three, each once.
async fn restart(name: &str, role: TupleRole, log: bool, lose_log: bool, end: End) {
    let what = format!("{name} {role:?} log={log} lost={lose_log} {end:?}");
    let ns = format!("{name}-{role:?}-{log}-{lose_log}-{end:?}");
    let dirs = temp_dirs(&ns);
    let (p, m) = pair(&ns, role, log.then_some([&dirs[0], &dirs[1]])).await;
    let mut put = BTreeSet::new();
    for i in 0..3u8 {
        put.insert(p.ts.put("s", Bytes::from(vec![i])).await.unwrap());
    }
    assert!(eventually(Duration::from_secs(15), || m.mirrored() == 3).await, "{what}: the mirror holds the items");
    let client = Node::start(mycelium::test_util::alloc_port(), m.port, cfg(&ns, TupleRole::Client, None)).await;
    let (port, peer) = (p.port, m.port);
    // `pair` may have swapped the two: the log goes with the port
    let config = p.cfg.clone();
    if end == End::Stop { p.stop().await } else { p.crash() }
    if end == End::Late {
        assert!(eventually(Duration::from_secs(40), || m.ts.is_primary()).await, "{what}: the mirror takes over");
    }
    if lose_log {
        std::fs::remove_dir_all(&config.wal_path).unwrap();
    }
    let p = Node::start_with(port, peer, config, false).await;
    let mut got = BTreeSet::new();
    while got.len() < 3 {
        let (id, _) = client.ts.take("s", Duration::from_secs(45)).await.unwrap_or_else(|e| panic!("{what}: {e}; {} {}, {} {}", p.role(), p.mirrored(), m.role(), m.mirrored()));
        client.ts.ack(id).await.unwrap();
        assert!(got.insert(id), "{what}: {id} came twice");
    }
    assert_eq!(got, put, "{what}");
    let one = || BTreeSet::from([p.role(), m.role()]) == BTreeSet::from(["primary", "secondary"]);
    assert!(eventually(Duration::from_secs(40), one).await, "{what}: one primary and its mirror, not {} and {}", p.role(), m.role());
    for dir in dirs {
        let _ = std::fs::remove_dir_all(dir);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_primary_that_is_back_with_its_log_serves_its_items() {
    tokio::join!(restart("log", TupleRole::Primary, true, false, End::Crash), restart("log", TupleRole::Primary, true, false, End::Stop));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_primary_that_is_back_empty_does_not_hide_what_its_mirror_has() {
    restart("empty", TupleRole::Primary, false, false, End::Crash).await;
    restart("empty", TupleRole::Primary, false, false, End::Stop).await;
    restart("empty", TupleRole::Primary, false, false, End::Late).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_primary_whose_log_was_lost_does_not_hide_what_its_mirror_has() {
    restart("lost", TupleRole::Primary, true, true, End::Crash).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_auto_primary_that_is_back_empty_does_not_hide_what_its_mirror_has() {
    restart("auto", TupleRole::Auto, false, false, End::Crash).await;
    restart("auto", TupleRole::Auto, false, false, End::Stop).await;
    restart("auto", TupleRole::Auto, false, false, End::Late).await;
}

// ── Callers while the role moves ─────────────────────────────────────────────

/// A put, a parked take, a complete and an ack that are made while nobody serves wait for the next primary.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn callers_ride_out_a_change_of_primary() {
    for stop in [true, false] {
        let ns = &format!("ride-{stop}");
        let (p, m) = pair(ns, TupleRole::Primary, None).await;
        let client = Node::start(mycelium::test_util::alloc_port(), m.port, cfg(ns, TupleRole::Client, None)).await;
        let (a, b) = (client.ts.put("s", Bytes::from_static(b"a")).await.unwrap(), client.ts.put("s", Bytes::from_static(b"b")).await.unwrap());
        for _ in 0..2 {
            client.ts.take("s", Duration::from_secs(5)).await.unwrap();
        }
        assert!(eventually(Duration::from_secs(10), || m.mirrored() == 2).await);
        if stop {
            p.stop().await;
        } else {
            p.crash();
            // until then its advertisement stands, and a request to it gets no answer, which is not asked for again
            assert!(eventually(Duration::from_secs(40), || m.ts.is_primary()).await);
        }
        let begun = Instant::now();
        let (put, next, acked) = tokio::join!(m.ts.put("t", Bytes::from_static(b"c")), m.ts.complete(a, "u", Bytes::new()), m.ts.ack(b));
        acked.unwrap();
        assert!(!stop || begun.elapsed() < Duration::from_secs(3), "a stop hands the role over: {:?}", begun.elapsed());
        assert_eq!(client.ts.take("u", Duration::from_secs(20)).await.unwrap().0, next.unwrap());
        assert_eq!(client.ts.take("t", Duration::from_secs(20)).await.unwrap().0, put.unwrap());
        assert!(client.ts.take("s", Duration::from_millis(300)).await.is_err(), "both are finished");
    }
}

/// A worker that waits at a primary which is stopped is told so, and waits at the next one.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_take_that_waits_moves_on_when_the_primary_stops() {
    let ns = "parked";
    let (p, m) = pair(ns, TupleRole::Primary, None).await;
    let client = Node::start(mycelium::test_util::alloc_port(), m.port, cfg(ns, TupleRole::Client, None)).await;
    let (ts, begun) = (Arc::clone(&client.ts), Instant::now());
    let waits = client.rt.spawn(async move { ts.take("s", Duration::from_secs(20)).await });
    let parked = || p.ts.local_depth(Some("s")).is_some_and(|d| d.iter().any(|s| s.waiters == 1));
    assert!(eventually(Duration::from_secs(10), parked).await);
    p.stop().await;
    let at = m.ts.put("s", Bytes::from_static(b"x")).await.unwrap();
    assert_eq!(waits.await.unwrap().unwrap().0, at);
    assert!(begun.elapsed() < Duration::from_secs(10), "{:?}", begun.elapsed());
}

/// A node whose store has stopped still answers for a moment, since some of its callers have not heard of it yet.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn one_that_has_stopped_answers_a_request_that_was_on_its_way() {
    let ns = "late";
    let (p, m) = pair(ns, TupleRole::Primary, None).await;
    let client = Node::start(mycelium::test_util::alloc_port(), p.port, cfg(ns, TupleRole::Client, None)).await;
    client.ts.put("s", Bytes::from_static(b"x")).await.unwrap(); // the way there is open
    let said = |node: &Node| !client.agent.kv().scan_prefix(&format!("cap/{}/tuple/late.", node.agent.node_id())).is_empty();
    assert!(eventually(Duration::from_secs(10), || said(&p) && said(&m)).await);
    let (at, ts) = (p.agent.node_id().clone(), Arc::clone(&p.ts));
    let stops = p.rt.spawn(async move { ts.shutdown().await });
    while said(&p) {
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
    let agent = Arc::clone(&client.agent);
    let answer = client.rt.spawn(async move { agent.service().rpc_call(at, "tuple.late.depth", Bytes::from_static(&[0, 0]), Duration::from_secs(2)).await });
    assert!(answer.await.unwrap().is_ok(), "the last node that the client knew of says nothing");
    stops.await.unwrap();
}

// ── Two primaries become one (#1176) ─────────────────────────────────────────

/// Two stores of one earlier life, each served alone for a while: no item is lost when they meet, what one of them finished stays finished,
/// and of two results for one item one stands at both and the other is counted.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn two_primaries_that_meet_become_one() {
    for (ns, role) in [("met-auto", TupleRole::Auto), ("met-fixed", TupleRole::Primary)] {
        let dirs = temp_dirs(ns);
        let logs = [dirs[0].as_path(), dirs[1].as_path()];
        let (a, b) = pair(ns, role, Some(logs)).await;
        let mut ids = Vec::new();
        for i in 0..6u8 {
            ids.push(a.ts.put("s", Bytes::from(vec![i])).await.unwrap());
        }
        assert!(eventually(Duration::from_secs(15), || b.mirrored() == 6).await);
        let (ca, cb) = (a.cfg.clone(), b.cfg.clone());
        b.stop().await;
        a.stop().await;
        // each alone, with what both held
        let (pa, pb) = (mycelium::test_util::alloc_port(), mycelium::test_util::alloc_port());
        let fixed = |mut c: TupleConfig| { c.role = role; c };
        let a = Node::start(pa, pa, fixed(ca)).await;
        let b = Node::start(pb, pb, fixed(cb)).await;
        assert!(eventually(Duration::from_secs(40), || a.ts.is_primary() && b.ts.is_primary()).await, "{ns}: both serve");
        let (only_a, only_b) = (a.ts.put("s", Bytes::from_static(b"a")).await.unwrap(), b.ts.put("s", Bytes::from_static(b"b")).await.unwrap());
        a.ts.ack(ids[0]).await.unwrap();
        b.ts.ack(ids[1]).await.unwrap();
        let results = [a.ts.complete(ids[2], "s", Bytes::from_static(b"from a")).await.unwrap(), b.ts.complete(ids[2], "s", Bytes::from_static(b"from b")).await.unwrap()];
        assert_eq!(results[0], results[1], "both are told that their result is accepted");
        a.agent.connect_peer(NodeId::new("127.0.0.1", pb).unwrap());
        b.agent.connect_peer(NodeId::new("127.0.0.1", pa).unwrap());
        let one = || BTreeSet::from([a.role(), b.role()]) == BTreeSet::from(["primary", "secondary"]) && a.mirrored() == 6 && b.mirrored() == 6;
        assert!(eventually(Duration::from_secs(60), one).await, "{ns}: {} {}, {} {}", a.role(), a.mirrored(), b.role(), b.mirrored());
        assert!(eventually(Duration::from_secs(10), || a.ts.results_dropped() + b.ts.results_dropped() >= 1).await, "{ns}: a result was dropped and nobody says so");
        let served = if a.ts.is_primary() { &a } else { &b };
        assert_eq!(drain(served).await, BTreeSet::from([ids[3], ids[4], ids[5], results[0], only_a, only_b]), "{ns}");
        for dir in dirs {
            let _ = std::fs::remove_dir_all(dir);
        }
    }
}

/// Two that served apart meet through a third node, which mirrors the space. That one has the work of both, and so has whoever serves
/// after the primary dies.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_mirror_of_two_primaries_has_the_work_of_both() {
    let ns = "third";
    let (pa, pb, pc) = (mycelium::test_util::alloc_port(), mycelium::test_util::alloc_port(), mycelium::test_util::alloc_port());
    let a = Node::start(pa, pa, cfg(ns, TupleRole::Primary, None)).await;
    let b = Node::start(pb, pb, cfg(ns, TupleRole::Primary, None)).await;
    assert!(eventually(Duration::from_secs(40), || a.ts.is_primary() && b.ts.is_primary()).await, "both serve");
    let mut live = BTreeSet::new();
    for i in 0..4u8 {
        live.insert(a.ts.put("s", Bytes::from(vec![b'a', i])).await.unwrap());
        live.insert(b.ts.put("s", Bytes::from(vec![b'b', i])).await.unwrap());
    }
    for node in [&a, &b] {
        let (id, _) = node.ts.take("s", Duration::from_secs(1)).await.unwrap();
        node.ts.ack(id).await.unwrap();
        live.remove(&id);
    }
    let c = Node::start(pc, pa, cfg(ns, TupleRole::Secondary, None)).await;
    c.agent.connect_peer(NodeId::new("127.0.0.1", pb).unwrap());
    b.agent.connect_peer(NodeId::new("127.0.0.1", pc).unwrap());
    let nodes = [&a, &b, &c];
    let one = || nodes.iter().filter(|n| n.ts.is_primary()).count() == 1 && nodes.iter().filter(|n| n.ts.is_secondary()).count() == 2;
    let all = || nodes.iter().all(|n| n.mirrored() == live.len());
    let seen = || nodes.map(|n| format!("{} {}", n.role(), n.mirrored())).join(", ");
    assert!(eventually(Duration::from_secs(60), || one() && all()).await, "{}", seen());
    assert!(!c.ts.is_primary(), "a configured primary that holds something comes before it");
    let (primary, other) = if a.ts.is_primary() { (a, b) } else { (b, a) };
    primary.crash();
    assert!(eventually(Duration::from_secs(40), || c.ts.is_primary() || other.ts.is_primary()).await, "a mirror takes over");
    let serves = if c.ts.is_primary() { &c } else { &other };
    assert_eq!(drain(serves).await, live);
}

/// Two serve apart, and a worker at the one that gives way has an item that was put at the other. Its finish goes to that other, which never handed
/// the item out itself and knows of it only by the lease that came along.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_worker_of_the_one_that_gave_way_finishes_what_it_has() {
    for round in 0..8 {
        let ns = &format!("heir-{round}");
        let (pa, pb) = (mycelium::test_util::alloc_port(), mycelium::test_util::alloc_port());
        let a = Node::start(pa, pa, cfg(ns, TupleRole::Primary, None)).await;
        let b = Node::start(pb, pb, cfg(ns, TupleRole::Primary, None)).await;
        assert!(eventually(Duration::from_secs(40), || a.ts.is_primary() && b.ts.is_primary()).await);
        for n in [&a, &b] {
            n.ts.put("rest", Bytes::new()).await.unwrap(); // neither store is empty
        }
        let take = |n: &Node, stage: &'static str| {
            let ts = Arc::clone(&n.ts);
            n.rt.spawn(async move { ts.take(stage, Duration::from_secs(40)).await.map(|t| (t.0, ts.is_primary())) })
        };
        let (at_a, at_b) = (take(&a, "put-at-b"), take(&b, "put-at-a"));
        a.ts.put("put-at-a", Bytes::new()).await.unwrap();
        b.ts.put("put-at-b", Bytes::new()).await.unwrap();
        a.agent.connect_peer(NodeId::new("127.0.0.1", pb).unwrap());
        b.agent.connect_peer(NodeId::new("127.0.0.1", pa).unwrap());
        let got = [(&a, at_a.await.unwrap()), (&b, at_b.await.unwrap())];
        assert!(eventually(Duration::from_secs(60), || a.ts.is_primary() != b.ts.is_primary()).await);
        let served = got.into_iter().filter_map(|(n, t)| t.ok().map(|(at, served)| (n, at, served)));
        let gave_way: Vec<_> = served.filter(|(n, _, served)| *served && !n.ts.is_primary()).collect();
        for (n, at, _) in &gave_way {
            n.ts.ack(*at).await.unwrap();
        }
        if !gave_way.is_empty() {
            return;
        }
    }
    panic!("in no round had the one that gave way handed out an item of the other");
}

/// A node that was killed as the primary is back as a client, its space made before the node was started, as where the gateway has the
/// space's routes. What the earlier life published comes back from the peers, and is withdrawn all the same.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn what_a_killed_primary_published_goes_when_it_is_back_as_a_client() {
    let ns = "ghost";
    let peer = mycelium::test_util::alloc_port();
    let peer = Node::start(peer, peer, cfg(ns, TupleRole::Client, None)).await;
    let mut first = cfg(ns, TupleRole::Primary, None);
    first.start_empty = true;
    let p = Node::start(mycelium::test_util::alloc_port(), peer.port, first).await;
    let (port, left) = (p.port, format!("sys/tuple/{}/{ns}/", p.agent.node_id()));
    let seen = |at: &Node| at.agent.kv().scan_prefix(&left).len();
    assert!(eventually(Duration::from_secs(20), || p.ts.is_primary() && seen(&peer) > 0).await);
    p.crash();
    let rt = Rt(Some(tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap()));
    let boot = peer.port;
    let _back = rt.spawn(async move {
        let mut g = GossipConfig::default();
        g.bind_port = port;
        g.bootstrap_peers = vec![NodeId::new("127.0.0.1", boot).unwrap()];
        let agent = Arc::new(GossipAgent::new(NodeId::new("127.0.0.1", port).unwrap(), g));
        let ts = TupleSpace::new(Arc::clone(&agent), cfg(ns, TupleRole::Client, None)).await.unwrap();
        for _ in 0..100 {
            if agent.start().await.is_ok() {
                return (agent, ts);
            }
            tokio::time::sleep(Duration::from_millis(50)).await; // the port is still held
        }
        panic!("the node did not start again");
    }).await.unwrap();
    assert!(eventually(Duration::from_secs(20), || seen(&peer) == 0).await, "{} keys still say what it was", seen(&peer));
}

/// A folder with other people's files is not taken for a new log: they keep their modes, and nothing is made there.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_folder_that_holds_something_else_is_refused_untouched() {
    use std::os::unix::fs::PermissionsExt as _;
    let dir = temp_wal("shared");
    let deep = dir.join("sub/deep");
    std::fs::create_dir_all(&deep).unwrap();
    let file = deep.join("report.txt");
    std::fs::write(&file, b"theirs").unwrap();
    let all = [dir.clone(), dir.join("sub"), deep, file];
    let modes = || all.iter().map(|p| std::fs::metadata(p).unwrap().permissions().mode() & 0o777).collect::<Vec<_>>();
    for p in &all {
        std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let was = modes();
    let said = refused(cfg("shared", TupleRole::Primary, Some(&dir))).await;
    assert!(said.contains("holds other files"), "{said}");
    assert_eq!((modes(), std::fs::read_dir(&dir).unwrap().count()), (was, 1));
    std::fs::remove_dir_all(&dir).unwrap();
}

// ── A rolling restart under work ─────────────────────────────────────────────

const WORKERS: u8 = 8;

/// Ten more are finished from now on, and not in the time that a machine takes: how many a second is no matter here.
async fn goes_on(finished: &std::sync::atomic::AtomicU64, when: String) {
    use std::sync::atomic::Ordering::Relaxed;
    let so_far = finished.load(Relaxed);
    assert!(eventually(Duration::from_secs(30), || finished.load(Relaxed) >= so_far + 10).await, "{when}: {} finished, and no ten more in 30 s", so_far);
}

/// Three nodes with logs, each stopped and started again in turn, as an upgrade of the node does it, while a client goes on putting and finishing.
/// Every item that was accepted is finished, none twice, and nobody waits long.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_rolling_restart_under_work_loses_nothing_and_repeats_nothing() {
    let ns = "rolling";
    let ports: Vec<u16> = (0..3).map(|_| mycelium::test_util::alloc_port()).collect();
    let dirs: Vec<PathBuf> = (0..3).map(|i| temp_wal(&format!("{ns}-{i}"))).collect();
    let mut nodes: Vec<Option<Node>> = Vec::new();
    for i in 0..3 {
        nodes.push(Some(Node::start(ports[i], ports[0], cfg(ns, TupleRole::Auto, Some(&dirs[i]))).await));
    }
    let settled = |nodes: &[Option<Node>]| {
        let n = |f: fn(&Node) -> bool| nodes.iter().flatten().filter(|n| f(n)).count();
        n(|n| n.ts.is_primary()) == 1 && n(|n| n.ts.is_secondary()) == 2
    };
    assert!(eventually(Duration::from_secs(60), || settled(&nodes)).await, "one serves, two mirror");
    // the client knows all three, so that it loses none of its ways
    let client = Node::start(mycelium::test_util::alloc_port(), ports[0], cfg(ns, TupleRole::Client, None)).await;
    for p in &ports[1..] {
        client.agent.connect_peer(NodeId::new("127.0.0.1", *p).unwrap());
    }
    let over = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let left = Arc::new(std::sync::atomic::AtomicI64::new(0));
    let finished = Arc::new(std::sync::atomic::AtomicU64::new(0));
    let workers: Vec<_> = (0..WORKERS).map(|w| {
        let (ts, over, left, finished) = (Arc::clone(&client.ts), Arc::clone(&over), Arc::clone(&left), Arc::clone(&finished));
        client.rt.spawn(async move {
            use std::sync::atomic::Ordering::Relaxed;
            let (mut put, mut done, mut longest) = (BTreeSet::new(), Vec::new(), Duration::ZERO);
            let mut since = Instant::now();
            loop {
                if !over.load(Relaxed) {
                    left.fetch_add(1, Relaxed);
                    let begun = Instant::now();
                    put.insert(ts.put("s", Bytes::from(vec![w; 4])).await.unwrap_or_else(|e| panic!("a put, after {:?}: {e}", begun.elapsed())));
                    longest = longest.max(begun.elapsed());
                } else if left.load(Relaxed) == 0 {
                    return (put, done, longest);
                }
                // a take waits for its own timeout, which may end while the primary changes
                match ts.take("s", Duration::from_secs(1)).await {
                    Ok((id, _)) => {
                        let begun = Instant::now();
                        ts.ack(id).await.unwrap_or_else(|e| panic!("an ack, after {:?}: {e}", begun.elapsed()));
                        longest = longest.max(begun.elapsed());
                        left.fetch_sub(1, Relaxed);
                        finished.fetch_add(1, Relaxed);
                        done.push(id);
                        since = Instant::now();
                    }
                    Err(TupleError::Timeout) => assert!(since.elapsed() < Duration::from_secs(30), "nothing came; {} are left", left.load(Relaxed)),
                    Err(e) => panic!("a take: {e}"),
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
    }).collect();
    for i in 0..3 {
        tokio::time::sleep(Duration::from_secs(1)).await;
        nodes[i].take().unwrap().stop().await;
        tokio::time::sleep(Duration::from_millis(500)).await;
        goes_on(&finished, format!("while node {i} is away")).await;
        nodes[i] = Some(Node::start_with(ports[i], ports[(i + 1) % 3], cfg(ns, TupleRole::Auto, Some(&dirs[i])), false).await);
        assert!(eventually(Duration::from_secs(60), || settled(&nodes)).await, "after node {i}: {:?}", nodes.iter().flatten().map(Node::role).collect::<Vec<_>>());
        goes_on(&finished, format!("with node {i} back")).await;
    }
    over.store(true, std::sync::atomic::Ordering::Relaxed);
    let (mut put, mut done, mut longest) = (BTreeSet::new(), Vec::new(), Duration::ZERO);
    for worker in workers {
        let (p, d, l) = worker.await.unwrap();
        put.extend(p);
        done.extend(d);
        longest = longest.max(l);
    }
    let once: BTreeSet<_> = done.iter().copied().collect();
    assert_eq!(done.len(), once.len(), "something was finished twice");
    assert_eq!(once, put);
    assert!(longest < Duration::from_secs(8), "{} items, the longest wait {longest:?}", put.len());
    for dir in dirs {
        let _ = std::fs::remove_dir_all(dir);
    }
}

// ── What is refused at the start ─────────────────────────────────────────────

async fn refused(cfg: TupleConfig) -> String {
    let port = mycelium::test_util::alloc_port();
    let mut g = GossipConfig::default();
    g.bind_port = port;
    let agent = Arc::new(GossipAgent::new(NodeId::new("127.0.0.1", port).unwrap(), g));
    agent.start().await.unwrap();
    let said = match TupleSpace::new(Arc::clone(&agent), cfg).await {
        Ok(_) => "started".into(),
        Err(e) => e.to_string(),
    };
    agent.shutdown().await;
    said
}

/// A log of Mycelium 2.x is refused by name and not touched, also where all its work is finished: that is for the operator to know.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_log_of_2x_is_refused_by_name() {
    // as 2.46 wrote them: the header, and one record that says item 7 is done
    let header = b"MTSWAL\x02\x00".to_vec();
    let finished = [&header[..], &[3], &7u64.to_le_bytes()].concat();
    for (name, bytes) in [("header-only", header.clone()), ("all-finished", finished)] {
        let path = temp_wal(name);
        std::fs::write(&path, &bytes).unwrap();
        for role in [TupleRole::Primary, TupleRole::Secondary, TupleRole::Auto] {
            let said = refused(cfg(name, role, Some(&path))).await;
            assert!(said.contains("tuple-space log of Mycelium 2.x") && said.contains("Finish its work with a 2.x release"), "{role:?}: {said}");
        }
        assert_eq!(std::fs::read(&path).unwrap(), bytes, "it was not changed");
        std::fs::remove_file(&path).unwrap();
    }
}

/// One node runs one store of a space; and only its user can read what the store keeps, whoever made the folder.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_store_is_one_on_its_node_and_private() {
    let dir = temp_wal("private");
    std::fs::create_dir_all(&dir).unwrap();
    #[cfg(unix)]
    std::fs::set_permissions(&dir, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    let port = mycelium::test_util::alloc_port();
    let a = Node::start(port, port, cfg("one", TupleRole::Primary, Some(&dir))).await;
    a.ts.put("s", Bytes::from_static(b"secret")).await.unwrap();
    let second = TupleSpace::new(Arc::clone(&a.agent), cfg("one", TupleRole::Secondary, None)).await;
    assert!(matches!(&second, Err(TupleError::Start(e)) if e.to_string().contains("tuple/one already")), "{:?}", second.err());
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
