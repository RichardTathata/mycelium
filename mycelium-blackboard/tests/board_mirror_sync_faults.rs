//! Two faults of the mirror, shown through the public API with real nodes on loopback (2026-12-26).
//!
//! 1. **The first sync never finished.** A snapshot was one RPC answer holding the whole board, and a frame carries
//!    10 MiB: the primary's writer dropped the answer, the mirror waited out its 10 s and asked for the same again.
//! 2. **A primary restarted empty hides the mirror's facts.** The mirror promotes only when the primary's
//!    advertisement evaporates; a primary back before that is served from, empty, while the mirror holds the facts.
//!
//! 1 is fixed (#1180), and its tests run. 2 waits for its design (#1181): its failing tests assert the behaviour wanted
//! and are `#[ignore]`d with the reason; the controls beside them run in CI.

use bytes::Bytes;
use mycelium::{CapFilter, GossipAgent, GossipConfig, NodeId};
use mycelium_blackboard::{Blackboard, BlackboardError, BoardConfig, BoardRole, Predicate};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, Once};
use std::time::{Duration, Instant};

// ── What an operator would read: every INFO-and-above line, kept ─────────────

static LINES: Mutex<Vec<String>> = Mutex::new(Vec::new());
struct Capture;
struct Line(String);
impl tracing::field::Visit for Line {
    fn record_debug(&mut self, f: &tracing::field::Field, v: &dyn std::fmt::Debug) {
        self.0.push_str(&format!(" {}={v:?}", f.name()));
    }
}
impl tracing::Subscriber for Capture {
    fn enabled(&self, m: &tracing::Metadata<'_>) -> bool {
        *m.level() <= tracing::Level::INFO
    }
    fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        tracing::span::Id::from_u64(1)
    }
    fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}
    fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}
    fn event(&self, e: &tracing::Event<'_>) {
        let mut l = Line(e.metadata().level().to_string());
        e.record(&mut l);
        LINES.lock().unwrap().push(l.0);
    }
    fn enter(&self, _: &tracing::span::Id) {}
    fn exit(&self, _: &tracing::span::Id) {}
}
fn capture_logs() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| tracing::subscriber::set_global_default(Capture).expect("one subscriber"));
}
fn lines_with(a: &str, b: &str) -> Vec<String> {
    LINES.lock().unwrap().iter().filter(|l| l.contains(a) && l.contains(b)).cloned().collect()
}
/// WARN and ERROR lines naming `what` (a namespace or a node id).
fn alarms(what: &str) -> Vec<String> {
    lines_with(what, "").into_iter().filter(|l| l.starts_with("WARN") || l.starts_with("ERROR")).collect()
}

// ── Nodes, each on its own runtime so that one can be killed without a goodbye ─

struct Node {
    rt: Rt,
    port: u16,
    agent: Arc<GossipAgent>,
    ts: Arc<Blackboard>,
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

    /// `join_first`: open the space only once a peer is known, so an `Auto` pair elects from one ring. A restarted
    /// node does not wait: it opens the space after `agent.start()`, as the crate doc shows.
    async fn start_with(port: u16, bootstrap: u16, cfg: BoardConfig, join_first: bool) -> Node {
        capture_logs();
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
                    let ts = Blackboard::new(Arc::clone(&agent), c).await.map_err(|e| e.to_string())?;
                    Ok::<_, String>((agent, ts))
                })
                .await
                .unwrap();
            match built {
                Ok((agent, ts)) => return Node { rt, port, agent, ts },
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

    fn id(&self) -> String {
        format!("127.0.0.1:{}", self.port)
    }
    /// The first sync's own line: a mirror has no public reading of what it holds.
    fn synced(&self) -> bool {
        !lines_with("initial mirror sync drained", &format!("ns={}", self.ts.namespace())).is_empty()
    }
    fn role(&self) -> &'static str {
        match (self.ts.is_primary(), self.ts.is_secondary()) {
            (true, _) => "primary",
            (_, true) => "secondary",
            _ => "none",
        }
    }
    fn primaries(&self) -> Vec<String> {
        let f = CapFilter::new("blackboard", format!("{}.primary", self.ts.namespace()));
        self.agent.capabilities().resolve(&f).iter().map(|(n, _)| n.to_string()).collect()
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
    c.persist = wal.is_some();
    if let Some(w) = wal {
        c.wal_path = w.to_path_buf();
        c.checkpoint_every = 1;
    }
    c
}

fn temp_wal(name: &str) -> PathBuf {
    let p = std::env::temp_dir().join(format!("mbb-mirror-sync-{}-{name}.wal", std::process::id()));
    let _ = std::fs::remove_file(&p);
    p
}

// ── Fault 1: the first sync ──────────────────────────────────────────────────

/// Post facts of `sizes` at a primary, then join a mirror; whether its first sync finishes within `within`.
async fn first_sync(ns: &str, sizes: &[usize], wal: bool, within: Duration) -> (bool, Node, Node) {
    let path = wal.then(|| temp_wal(ns));
    let (pa, pb) = (mycelium::test_util::alloc_port(), mycelium::test_util::alloc_port());
    let a = Node::start(pa, pa, cfg(ns, BoardRole::Primary, path.as_deref())).await;
    for (i, n) in sizes.iter().enumerate() {
        a.ts.post(BTreeMap::new(), Bytes::from(vec![i as u8; *n])).await.expect("post");
    }
    let b = Node::start(pb, pa, cfg(ns, BoardRole::Secondary, None)).await;
    let done = eventually(within, || b.synced()).await;
    eprintln!(
        "[{ns}] facts={} bytes={} synced={done} | primary dropped_frames={} oversized={:?} | mirror alarms={:?} ns alarms={:?} digest_resyncs={}",
        sizes.len(), sizes.iter().sum::<usize>(), a.agent.system_stats().dropped_frames,
        lines_with("Dropping oversized frame", &b.id()), alarms(&a.id()), alarms(&format!("ns={ns}")), b.ts.mirror_digest_resyncs(),
    );
    if let Some(p) = path {
        let _ = std::fs::remove_file(p);
    }
    (done, a, b)
}

/// The primary dies; how many facts the promoted mirror serves.
async fn after_failover(a: Node, b: &Node) -> u64 {
    a.crash();
    assert!(eventually(Duration::from_secs(20), || b.ts.is_primary()).await, "the mirror promotes");
    b.ts.depth().await.unwrap().available
}

const KIB: usize = 1024;
const MIB: usize = 1024 * KIB;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_mirror_of_a_board_that_fits_a_frame_finishes_its_first_sync() {
    let (done, a, b) = first_sync("fit", &[MIB; 9], false, Duration::from_secs(20)).await;
    assert!(done, "the control must sync");
    assert_eq!(after_failover(a, &b).await, 9);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_mirror_of_a_large_board_finishes_its_first_sync() {
    let (mem, _a, _b) = first_sync("big-mem", &[MIB; 12], false, Duration::from_secs(25)).await;
    let (log, _a, _b) = first_sync("big-log", &[MIB; 12], true, Duration::from_secs(25)).await;
    assert!(mem && log, "transient board synced: {mem}; logged board synced: {log}");
}

/// What the unfinished sync cost: the promoted mirror served only what was posted since it joined.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_failover_keeps_the_facts_posted_before_the_mirror_joined() {
    let (_, a, b) = first_sync("big-failover", &[MIB; 12], false, Duration::from_secs(12)).await;
    a.ts.post(BTreeMap::new(), Bytes::from_static(b"after the join")).await.unwrap();
    tokio::time::sleep(Duration::from_secs(1)).await; // the replicate: a mirror's holdings have no reading to poll
    let held = after_failover(a, &b).await;
    eprintln!("[big-failover] promoted with {held} of 13 facts; alarms {:?}", alarms("ns=big-failover"));
    assert_eq!(held, 13);
}

/// The most fact bytes one frame carries on loopback, where the whole board as one answer added 116 bytes to them. A page
/// stays well below; before #1180 there were no pages.
const FRAME_ROOM: usize = mycelium::MAX_FRAME_BYTES - 1 - 116;
/// Ten facts without attributes, 14 bytes each beyond the payload, summing to `bytes`.
fn ten_facts(bytes: usize) -> Vec<usize> {
    let payload = bytes - 10 * 14;
    let mut v = vec![payload / 10; 10];
    v[9] += payload % 10;
    v
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_board_that_exactly_fills_a_frame_syncs() {
    assert!(first_sync("edge", &ten_facts(FRAME_ROOM), false, Duration::from_secs(20)).await.0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_board_one_byte_past_a_frame_syncs() {
    assert!(first_sync("over", &ten_facts(FRAME_ROOM + 1), false, Duration::from_secs(12)).await.0);
}

/// Facts around the largest a frame carries, as for the tuple space: with a mirror the largest is taken and mirrored, one
/// byte more refused with that limit; with none it is taken, and a later mirror gets everything else.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_fact_no_frame_can_carry_is_refused_or_named() {
    let huge = 11 * MIB;
    let (done, a, b) = first_sync("huge", &[KIB, huge, 6 * MIB, KIB], false, Duration::from_secs(20)).await;
    assert!(done, "a fact that cannot go does not hold the others up");
    assert_eq!((a.ts.sync_oversized_facts(), b.ts.mirror_sync_failures()), (1, 0));
    assert_eq!(lines_with("no frame can carry", "ns=huge").len(), 1);

    let post = |n: &Node, size: usize| {
        let (ts, attrs) = (Arc::clone(&n.ts), BTreeMap::from([("k".to_string(), "value".to_string())]));
        async move { ts.post(attrs, Bytes::from(vec![7; size])).await }
    };
    let Err(BlackboardError::FactTooLarge { size, limit }) = post(&a, huge).await else { panic!("not refused by size") };
    let largest = limit - (size - huge); // what the attributes and the encoding leave
    assert!(size > huge && size < huge + 100 && limit < mycelium::MAX_FRAME_BYTES);
    for n in [&a, &b] {
        let refused = post(n, largest + 1).await;
        assert!(matches!(refused, Err(BlackboardError::FactTooLarge { size, limit }) if size == limit + 1), "{refused:?}");
    }
    post(&a, largest).await.expect("the largest is taken");
    let c = Node::start(mycelium::test_util::alloc_port(), a.port, cfg("huge", BoardRole::Secondary, None)).await;
    assert!(eventually(Duration::from_secs(20), || lines_with("initial mirror sync drained", "ns=huge").len() == 2).await);
    // Well past the four probes that start a re-sync: the fact no mirror can hold is not a difference to repair.
    tokio::time::sleep(Duration::from_secs(16)).await;
    assert_eq!((b.ts.mirror_digest_resyncs(), c.ts.mirror_digest_resyncs()), (0, 0));
    drop(b);
    assert_eq!(after_failover(a, &c).await, 4, "all but the one no frame can carry");
}

/// Attributes alone can be larger than a frame, each within its own limit: refused with an empty payload too, by the primary
/// and from another node, and the error gives the whole fact's size. The mirror still holds all that was accepted.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn attributes_larger_than_a_frame_are_refused_whatever_the_payload() {
    let (done, a, b) = first_sync("attributes", &[10], false, Duration::from_secs(20)).await;
    assert!(done);
    let attributes: BTreeMap<String, String> = (0..180).map(|i| (format!("k{i}"), "v".repeat(60_000))).collect();
    let mut accepted = 1;
    for n in [&a, &b] {
        for payload in [&b""[..], b"x"] {
            match n.ts.post(attributes.clone(), Bytes::from_static(payload)).await {
                Ok(_) => accepted += 1,
                Err(BlackboardError::FactTooLarge { size, limit }) => {
                    assert!(size > 180 * 60_000 && limit < mycelium::MAX_FRAME_BYTES, "{size}, {limit}")
                }
                Err(e) => panic!("on {}: {e}", n.id()),
            }
        }
    }
    a.ts.post(BTreeMap::new(), Bytes::from_static(b"after")).await.unwrap();
    accepted += 1;
    tokio::time::sleep(Duration::from_secs(1)).await; // the replicate: a mirror's holdings have no reading to poll
    let held = after_failover(a, &b).await;
    assert_eq!((held, accepted), (2, 2), "held after the failover, and accepted");
}

/// Posts, claims and acks while the pages go over: the promoted mirror holds what the primary held, no less and no more.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn writes_during_the_sync_are_neither_lost_nor_undone() {
    for (ns, wal) in [("busy-mem", false), ("busy-log", true)] {
        let path = wal.then(|| temp_wal(ns));
        let (pa, pb) = (mycelium::test_util::alloc_port(), mycelium::test_util::alloc_port());
        let a = Node::start(pa, pa, cfg(ns, BoardRole::Primary, path.as_deref())).await;
        let mut live = BTreeSet::new();
        for _ in 0..30 {
            live.insert(a.ts.post(BTreeMap::new(), Bytes::from(vec![1; MIB])).await.unwrap());
        }
        let b = Node::start(pb, pa, cfg(ns, BoardRole::Secondary, None)).await;
        // Until the sync is over and for a while past it: one fact posted, one claimed and acked, one claimed and kept.
        let (end, mut during) = (Instant::now() + Duration::from_secs(25), 0);
        while !b.synced() || during < 20 {
            assert!(Instant::now() < end, "{ns}: no sync");
            for _ in 0..2 {
                live.insert(a.ts.post(BTreeMap::new(), Bytes::from_static(b"new")).await.unwrap());
            }
            let f = a.ts.claim(&Predicate::new()).await.unwrap().unwrap();
            a.ts.ack(f.id).await.unwrap();
            live.remove(&f.id);
            a.ts.claim(&Predicate::new()).await.unwrap().unwrap();
            during += 1;
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        tokio::time::sleep(Duration::from_secs(2)).await; // the last replicates: a mirror's holdings have no reading to poll
        a.crash();
        assert!(eventually(Duration::from_secs(20), || b.ts.is_primary()).await, "the mirror promotes");
        let held: BTreeSet<u64> = b.ts.read(&Predicate::new()).await.unwrap().iter().map(|f| f.id).collect();
        assert_eq!(held, live, "{ns}, with {during} rounds of writes");
        if let Some(p) = path {
            let _ = std::fs::remove_file(p);
        }
    }
}

/// A node that calls itself the board's primary and answers every `snapshot` request with `answer`, given how many came before.
async fn false_primary(ns: &str, answer: fn(u64) -> Vec<u8>) -> (Rt, u16, mycelium::CapabilityReg) {
    let port = mycelium::test_util::alloc_port();
    let rt = Rt(Some(tokio::runtime::Builder::new_multi_thread().worker_threads(1).enable_all().build().unwrap()));
    let ns = ns.to_string();
    let reg = rt.spawn(async move {
        let mut g = GossipConfig::default();
        g.bind_port = port;
        g.swim_failure_detector = false;
        let agent = Arc::new(GossipAgent::new(NodeId::new("127.0.0.1", port).unwrap(), g));
        agent.start().await.unwrap();
        let mut rx = agent.service().rpc_rx(format!("blackboard.{ns}.snapshot"));
        let reg = agent.capabilities().advertise_capability(mycelium::Capability::new("blackboard", format!("{ns}.primary")), Duration::from_secs(1));
        tokio::spawn(async move {
            let mut n = 0;
            while let Some(req) = rx.recv().await {
                agent.service().rpc_respond(&req, Bytes::from(answer(n)));
                n += 1;
            }
        });
        reg
    }).await.unwrap();
    (rt, port, reg)
}

/// A writer on a node that is neither primary nor mirror is told the limit too, before it looks for a primary.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_client_is_told_that_its_fact_is_too_large() {
    let port = mycelium::test_util::alloc_port();
    let c = Node::start(port, port, cfg("client", BoardRole::Client, None)).await;
    let over = Bytes::from(vec![0; mycelium::MAX_FRAME_BYTES]);
    let refused = c.ts.post(BTreeMap::new(), over).await;
    assert!(matches!(refused, Err(BlackboardError::FactTooLarge { .. })), "{refused:?}");
}

/// A primary whose next page starts where this one did is a failed sync, counted and tried again, and not a loop.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_sync_that_gets_nowhere_fails() {
    // `[ok][no facts][more][from id 0]`
    let (_rt, port, _reg) = false_primary("still", |_| [&[0][..], &[0; 4], &[4], &[0; 8]].concat()).await;
    let mirror = Node::start(mycelium::test_util::alloc_port(), port, cfg("still", BoardRole::Secondary, None)).await;
    assert!(eventually(Duration::from_secs(15), || mirror.ts.mirror_sync_failures() >= 2).await, "no failure counted");
}

/// The mirror says that it is not syncing, once however often it fails, naming the board and the primary; it counts
/// every failure, and still syncs when a primary answers.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_mirror_that_cannot_sync_says_so_once() {
    capture_logs();
    let (_rt, port, reg) = false_primary("mute", |_| b"\xffnot an answer".to_vec()).await;
    let mirror = Node::start(mycelium::test_util::alloc_port(), port, cfg("mute", BoardRole::Secondary, None)).await;
    let failed = eventually(Duration::from_secs(30), || mirror.ts.mirror_sync_failures() >= 3).await;
    assert!(failed, "failures counted: {}", mirror.ts.mirror_sync_failures());
    let said = lines_with("sync from the primary failed", "ns=mute");
    assert_eq!(said.len(), 1, "{said:?}");
    assert!(said[0].starts_with("WARN") && said[0].contains(&format!("primary=127.0.0.1:{port}")), "{said:?}");

    // A real primary, and the false one gone.
    let real = Node::start(mycelium::test_util::alloc_port(), port, cfg("mute", BoardRole::Primary, None)).await;
    real.ts.post(BTreeMap::new(), Bytes::from_static(b"x")).await.unwrap();
    drop(reg);
    assert!(eventually(Duration::from_secs(30), || mirror.synced()).await, "the mirror syncs from the real primary");
}

// ── Fault 2: a primary back, empty, before the mirror notices ────────────────

#[derive(Clone, Copy, PartialEq, Debug)]
enum End {
    Crash,
    Stop,
    /// A crash, and back only once the mirror has promoted.
    Late,
}

/// Three facts at the primary, mirrored; the primary ends and is back at once; whether all three can be claimed.
async fn restart(ns: &str, role: BoardRole, log: bool, lose_log: bool, end: End) -> (bool, Node, Node, Node) {
    restart_at(ns, role, log, lose_log, end, Duration::from_secs(1)).await
}

/// [`restart`] with the advertisement interval given: under `Auto` who wins turns on it, and on the 10 s an RPC waits.
async fn restart_at(ns: &str, role: BoardRole, log: bool, lose_log: bool, end: End, refresh: Duration) -> (bool, Node, Node, Node) {
    let (w1, w2) = (temp_wal(&format!("{ns}-1")), temp_wal(&format!("{ns}-2")));
    let (x, y) = (mycelium::test_util::alloc_port(), mycelium::test_util::alloc_port());
    // The first primary has the lower id: with two primaries, every client uses the one whose id sorts first.
    let ids = [x.min(y), x.max(y)].map(|p| NodeId::new("127.0.0.1", p).unwrap());
    let (pa, pb) = (x.min(y), x.max(y));
    // Under `Auto` the ring's name decides, so choose one that elects that node.
    let ns = &(0..64)
        .map(|i| format!("{ns}-{i}"))
        .find(|n| mycelium::election::winner(&format!("blackboard/{n}.primary"), &ids, mycelium::election::Rule::CURRENT) == Some(&ids[0]))
        .expect("one of 64 rings elects the first node");
    let mirror_role = if role == BoardRole::Primary { BoardRole::Secondary } else { role };
    let mut one = cfg(ns, role, log.then_some(w1.as_path()));
    let mut two = cfg(ns, mirror_role, log.then_some(w2.as_path()));
    (one.cap_refresh, two.cap_refresh) = (refresh, refresh);
    let a = Node::start(pa, pa, one.clone()).await;
    let b = Node::start(pb, pa, two.clone()).await;
    assert!(
        eventually(Duration::from_secs(60), || {
            let r = [a.role(), b.role()];
            r.contains(&"primary") && r.contains(&"secondary")
        }).await,
        "one primary, one mirror"
    );
    // `Auto` may elect either node: `p` the primary, `m` the mirror.
    let (p, m, again, wal, boot) =
        if a.ts.is_primary() { (a, b, one, &w1, pb) } else { (b, a, two, &w2, pa) };
    // The mirror's first sync (an empty board) is over before the posts, so each reaches it by replication.
    assert!(eventually(Duration::from_secs(60), || m.synced()).await, "the mirror's first sync");
    let mut put = BTreeSet::new();
    for i in 0..3u8 {
        put.insert(p.ts.post(BTreeMap::new(), Bytes::from(vec![i])).await.unwrap());
    }
    tokio::time::sleep(Duration::from_secs(1)).await; // the replicates: a mirror's holdings have no reading to poll
    // A third node, which holds nothing: what any client of the space gets.
    let c = Node::start(mycelium::test_util::alloc_port(), m.port, cfg(ns, BoardRole::Client, None)).await;
    assert!(eventually(Duration::from_secs(15), || c.primaries().len() == 1).await, "the client sees the primary");

    let (port, t0) = (p.port, Instant::now());
    match end {
        End::Crash => p.crash(),
        End::Late => {
            p.crash();
            assert!(eventually(Duration::from_secs(20) + refresh * 5, || m.ts.is_primary()).await, "the mirror promotes");
        }
        End::Stop => p.stop().await,
    }
    if lose_log {
        std::fs::remove_file(wal).unwrap();
    }
    let p = Node::start_with(port, boot, again, false).await;
    let back = t0.elapsed();
    if end == End::Late {
        // What follows is the lasting state, not the moment before the client hears of the second primary.
        eventually(Duration::from_secs(5), || c.primaries().len() == 2).await;
    }
    let seen_by_mirror = m.primaries();

    let mut got = BTreeSet::new();
    let deadline = Instant::now() + Duration::from_secs(16) + refresh * 5;
    while got.len() < 3 && Instant::now() < deadline {
        if let Ok(Some(f)) = c.ts.claim(&Predicate::new()).await {
            got.insert(f.id);
        } else {
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }
    eprintln!(
        "[{ns}] {role:?} log={log} lose_log={lose_log} {end:?}: back in {back:?} (mirror then saw primaries {seen_by_mirror:?}); claimed {}/3 after {:?}; \
         restarted={}({}), mirror={}({}) unvouched={} digest_resyncs={}; the client sees primaries {:?}; alarms {:?}",
        got.len(), t0.elapsed(), p.id(), p.role(), m.id(), m.role(), m.ts.mirror_unvouched(), m.ts.mirror_digest_resyncs(), c.primaries(), alarms(&format!("ns={ns}")),
    );
    let ok = got == put;
    for w in [&w1, &w2] {
        let _ = std::fs::remove_file(w);
    }
    (ok, p, m, c)
}

const REASON: &str = "the facts the mirror holds must be served after the primary's restart";

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_restarted_primary_with_its_log_serves_its_facts() {
    for end in [End::Crash, End::Stop] {
        let (ok, p, m, c) = restart(&format!("log-{end:?}"), BoardRole::Primary, true, false, end).await;
        assert!(ok, "{end:?}: {REASON}");
        for n in [p, m, c] {
            n.stop().await;
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "#1181: a configured primary without a log is back, empty, before its advertisement evaporates"]
async fn a_crashed_primary_without_a_log_leaves_its_facts_served() {
    assert!(restart("nolog-crash", BoardRole::Primary, false, false, End::Crash).await.0, "{REASON}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "#1181: a configured primary without a log is back, empty, before the mirror confirms its absence"]
async fn a_stopped_primary_without_a_log_leaves_its_facts_served() {
    assert!(restart("nolog-stop", BoardRole::Primary, false, false, End::Stop).await.0, "{REASON}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "#1181: a log lost or moved aside is an empty primary, as without a log"]
async fn a_primary_whose_log_was_lost_leaves_its_facts_served() {
    assert!(restart("lostlog", BoardRole::Primary, true, true, End::Crash).await.0, "{REASON}");
}

// Under `Auto`, at the default interval of 10 s: the mirror promotes, and the restarted node joins it. Served at each
// of the four offsets in the interval tried, for both kinds of end. At an interval of 1 s a crash was not: the
// restarted node elects itself after 2 s, before it has heard of the ring.

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "#1181, the case that is served: passes, and slow: about 70 s at the default interval"]
async fn a_crashed_auto_primary_without_a_log_leaves_its_facts_served() {
    assert!(restart_at("auto-crash", BoardRole::Auto, false, false, End::Crash, Duration::from_secs(10)).await.0, "{REASON}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "#1181, the case that is served: passes, and slow: about 50 s at the default interval"]
async fn a_stopped_auto_primary_without_a_log_leaves_its_facts_served() {
    assert!(restart_at("auto-stop", BoardRole::Auto, false, false, End::Stop, Duration::from_secs(10)).await.0, "{REASON}");
}

/// The case after the window: the mirror has promoted, and the configured primary comes back beside it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "#1181: a configured primary back after the promotion is a second primary, neither steps down, and clients use the lower id"]
async fn a_configured_primary_back_after_the_promotion_does_not_hide_the_facts() {
    assert!(restart("late", BoardRole::Primary, false, false, End::Late).await.0, "{REASON}");
}

/// The control under `Auto`: down until the mirror has promoted, the restarted node joins as its mirror.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_auto_primary_back_after_the_promotion_joins_as_a_mirror() {
    let (ok, p, _m, _c) = restart_at("auto-late", BoardRole::Auto, false, false, End::Late, Duration::from_secs(3)).await;
    assert!(ok, "{REASON}");
    assert!(eventually(Duration::from_secs(30), || p.ts.is_secondary()).await, "it mirrors the promoted node");
}

/// One fact claimed by `c` within 20 s.
async fn got_one(c: &Node) -> bool {
    let end = Instant::now() + Duration::from_secs(20);
    while Instant::now() < end {
        if matches!(c.ts.claim(&Predicate::new()).await, Ok(Some(_))) {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    false
}

/// Out of reach, not lost: once the empty primary stays down, the mirror promotes and serves the facts.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stopping_the_empty_primary_brings_the_facts_back() {
    let (ok, p, m, c) = restart("recover", BoardRole::Primary, false, false, End::Crash).await;
    if ok {
        return; // fault 2 fixed: nothing to recover
    }
    // The one sign of it: after four mismatched digests the mirror re-syncs and counts what the primary cannot vouch for.
    assert!(eventually(Duration::from_secs(40), || m.ts.mirror_unvouched() == 3).await, "the mirror counts them");
    eprintln!("[recover] unvouched=3 digest_resyncs={} alarms={:?}", m.ts.mirror_digest_resyncs(), alarms(&format!("ns={}", m.ts.namespace())));
    p.stop().await;
    assert!(eventually(Duration::from_secs(20), || m.ts.is_primary()).await, "the mirror promotes");
    for _ in 0..3 {
        assert!(got_one(&c).await, "the promoted mirror serves what it held");
    }
}
