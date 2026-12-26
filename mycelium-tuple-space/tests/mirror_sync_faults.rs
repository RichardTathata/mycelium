//! Two faults of the mirror, shown through the public API with real nodes on loopback (2026-12-26).
//!
//! 1. **The first sync never finished.** The backfill asked for up to 32 MiB in one RPC answer, and a frame carries
//!    10 MiB: the primary's writer dropped the answer, the mirror waited out its 10 s and asked for the same again.
//! 2. **A primary restarted empty hides the mirror's items.** The mirror promotes only when the primary's
//!    advertisement evaporates; a primary back before that is served from, empty, while the mirror holds the items.
//!
//! 1 is fixed (#1180), and its tests run. 2 waits for its design (#1181): its failing tests assert the behaviour wanted
//! and are `#[ignore]`d with the reason; the controls beside them run in CI.

use bytes::Bytes;
use mycelium::{CapFilter, GossipAgent, GossipConfig, NodeId};
use mycelium_tuple_space::{TupleConfig, TupleError, TupleRole, TupleSpace};
use std::collections::BTreeSet;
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
    ts: Arc<TupleSpace>,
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
                    let ts = TupleSpace::new(Arc::clone(&agent), c).await.map_err(|e| e.to_string())?;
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
    fn mirrored(&self) -> usize {
        self.ts.local_depth(None).map(|d| d.iter().map(|s| s.depth as usize).sum()).unwrap_or(0)
    }
    /// The depth this node publishes for stage `s`, as `GET /gateway/tuple/overview` reads it, seen from `at`.
    fn published_depth(&self, at: &Node) -> String {
        let key = format!("sys/tuple/{}/{}/stage/s/depth", self.id(), self.ts.namespace());
        at.agent.kv().get(&key).map_or("none".into(), |v| String::from_utf8_lossy(&v).into_owned())
    }
    fn role(&self) -> &'static str {
        match (self.ts.is_primary(), self.ts.is_secondary()) {
            (true, _) => "primary",
            (_, true) => "secondary",
            _ => "none",
        }
    }
    fn primaries(&self) -> Vec<String> {
        let f = CapFilter::new("tuple", format!("{}.primary", self.ts.namespace()));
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

fn cfg(ns: &str, role: TupleRole, wal: Option<&Path>) -> TupleConfig {
    let mut c = TupleConfig::default();
    c.namespace = Arc::from(ns);
    c.role = role;
    c.cap_refresh = Duration::from_secs(1);
    c.heartbeat_interval = Duration::from_millis(500);
    c.persist = wal.is_some();
    if let Some(w) = wal {
        c.wal_path = w.to_path_buf();
        c.checkpoint_every = 1;
    }
    c
}

fn temp_wal(name: &str) -> PathBuf {
    let p = std::env::temp_dir().join(format!("mts-mirror-sync-{}-{name}.wal", std::process::id()));
    let _ = std::fs::remove_file(&p);
    p
}

// ── Fault 1: the first sync ──────────────────────────────────────────────────

/// Put `sizes` at a primary, then join a mirror; whether it holds them all within `within`.
async fn first_sync(ns: &str, sizes: &[usize], wal: bool, chunk: Option<usize>, within: Duration) -> (bool, Node, Node) {
    let path = wal.then(|| temp_wal(ns));
    let (pa, pb) = (mycelium::test_util::alloc_port(), mycelium::test_util::alloc_port());
    let a = Node::start(pa, pa, cfg(ns, TupleRole::Primary, path.as_deref())).await;
    for (i, n) in sizes.iter().enumerate() {
        a.ts.put("s", Bytes::from(vec![i as u8; *n])).await.expect("put");
    }
    let mut m = cfg(ns, TupleRole::Secondary, None);
    if let Some(c) = chunk {
        m.replay_chunk_bytes = c;
    }
    let b = Node::start(pb, pa, m).await;
    let done = eventually(within, || b.mirrored() == sizes.len()).await;
    let dropped = lines_with("Dropping oversized frame", &b.id());
    eprintln!(
        "[{ns}] items={} bytes={} synced={done} mirrored={} | primary dropped_frames={} oversized={:?} | published depths: primary {} mirror {} | mirror alarms={:?} ns alarms={:?}",
        sizes.len(), sizes.iter().sum::<usize>(), b.mirrored(), a.agent.system_stats().dropped_frames,
        dropped, a.published_depth(&a), b.published_depth(&a), alarms(&a.id()), alarms(&format!("ns={ns}")),
    );
    if let Some(p) = path {
        let _ = std::fs::remove_file(p);
    }
    (done, a, b)
}

const KIB: usize = 1024;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_mirror_finishes_its_first_sync_when_200_items_fit_a_frame() {
    // 200 records, the entry bound, are 9.8 MiB.
    for (ns, wal) in [("fit-mem", false), ("fit-log", true)] {
        let (done, a, b) = first_sync(ns, &[50 * KIB; 240], wal, None, Duration::from_secs(20)).await;
        assert!(done, "{ns}: the control must sync");
        a.stop().await;
        b.stop().await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_mirror_of_a_large_transient_store_finishes_its_first_sync() {
    let (done, _a, _b) = first_sync("big-mem", &[60 * KIB; 240], false, None, Duration::from_secs(35)).await;
    assert!(done, "the mirror never finished its first sync");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_mirror_of_a_large_logged_store_finishes_its_first_sync() {
    let (done, _a, _b) = first_sync("big-log", &[60 * KIB; 240], true, None, Duration::from_secs(35)).await;
    assert!(done, "the mirror never finished its first sync");
}

/// The most record bytes one frame carries on loopback, where an answer adds 116 bytes to them: 18 of its own header, 8
/// of the RPC's nonce and 90 of the signal's envelope. A chunk stays well below; before #1180 one could pass it.
const FRAME_ROOM: usize = mycelium::MAX_FRAME_BYTES - 1 - 116;
/// Ten items whose log records, 20 bytes each beyond the payload, sum to `records` bytes.
fn ten_items(records: usize) -> Vec<usize> {
    let payload = records - 10 * 20;
    let mut v = vec![payload / 10; 10];
    v[9] += payload % 10;
    v
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_store_that_exactly_fills_a_frame_syncs() {
    assert!(first_sync("edge-log", &ten_items(FRAME_ROOM), true, None, Duration::from_secs(20)).await.0);
    // A transient store's last chunk ends with a 21-byte record naming the last id issued.
    assert!(first_sync("edge-mem", &ten_items(FRAME_ROOM - 21), false, None, Duration::from_secs(20)).await.0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_store_one_byte_past_a_frame_syncs() {
    let log = first_sync("over-log", &ten_items(FRAME_ROOM + 1), true, None, Duration::from_secs(12)).await.0;
    let mem = first_sync("over-mem", &ten_items(FRAME_ROOM - 20), false, None, Duration::from_secs(12)).await.0;
    assert!(log && mem, "logged store synced: {log}; transient store synced: {mem}");
}

/// `replay_chunk_bytes` smaller than an item: each chunk still holds one.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_item_larger_than_the_replay_chunk_syncs() {
    for (ns, wal) in [("tiny-mem", false), ("tiny-log", true)] {
        let (done, _a, _b) = first_sync(ns, &[100 * KIB; 3], wal, Some(64 * KIB), Duration::from_secs(12)).await;
        assert!(done, "{ns}: the mirror never finished its first sync");
    }
}

/// `replay_chunk_bytes` far above a frame: the primary keeps to its own bound.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_mirror_that_asks_for_too_much_still_syncs() {
    for (ns, wal) in [("greedy-mem", false), ("greedy-log", true)] {
        let (done, _a, _b) = first_sync(ns, &[60 * KIB; 240], wal, Some(1 << 30), Duration::from_secs(20)).await;
        assert!(done, "{ns}: the mirror never finished its first sync");
    }
}

/// Items around the largest a frame carries. With a mirror, the largest is taken and mirrored, and one byte more is
/// refused with that limit, by the primary and by a producer elsewhere; with none it is taken, and a mirror that joins
/// later gets everything else, while the primary counts and names what it could not send.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_item_no_frame_can_carry_is_refused_or_named() {
    for (ns, wal) in [("huge-mem", false), ("huge-log", true)] {
        let huge = 11 * KIB * KIB;
        let (done, a, b) = first_sync(ns, &[KIB, huge, KIB], wal, None, Duration::from_secs(8)).await;
        assert!(!done && b.mirrored() == 2, "{ns}: the other two items are mirrored, not {}", b.mirrored());
        assert_eq!(b.ts.mirror_sync_failures(), 0, "{ns}: passing an item over is not a failed sync");
        assert_eq!(a.ts.sync_oversized_items(), 1);
        let named = lines_with("no frame can carry", &format!("ns={ns}"));
        assert!(named.len() == 1 && named[0].contains("stage=s"), "{named:?}");

        let refusal = |r: Result<u64, TupleError>| match r {
            Err(TupleError::ItemTooLarge { size, limit }) => (size, limit),
            other => panic!("{ns}: not refused by size: {other:?}"),
        };
        let (size, limit) = refusal(a.ts.put("s", Bytes::from(vec![0; huge])).await);
        assert!(size == huge && limit < mycelium::MAX_FRAME_BYTES);
        let over = Bytes::from(vec![7; limit + 1]);
        assert_eq!(refusal(a.ts.put("s", over.clone()).await), (limit + 1, limit));
        assert_eq!(refusal(b.ts.put("s", over.clone()).await), (limit + 1, limit), "{ns}: from another node");
        let (_, keyed) = refusal(a.ts.put_keyed("s", "key", over.clone()).await);
        assert_eq!(keyed, limit - 5, "{ns}: the key takes its own bytes from the record");
        // A `complete` refused for size leaves the item with its worker.
        let (id, _) = a.ts.take("s", Duration::from_secs(1)).await.unwrap();
        refusal(a.ts.complete(id, "s", over.clone()).await);
        refusal(a.ts.complete_keyed(id, "s", "key", over).await);
        a.ts.ack(id).await.expect("the item is still held");

        a.ts.put("largest", Bytes::from(vec![9; limit - 6])).await.expect("the largest is taken");
        // Above `mirror_payload_limit` it is not replicated live: a mirror gets it from a sync.
        let c = Node::start(mycelium::test_util::alloc_port(), a.port, cfg(ns, TupleRole::Secondary, None)).await;
        assert!(eventually(Duration::from_secs(20), || c.mirrored() == 2).await, "{ns}: the largest item syncs; {} of 2", c.mirrored());
    }
}

/// Puts and completions while the chunks go over: the promoted mirror holds what the primary held, no less and no more.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn writes_during_the_sync_are_neither_lost_nor_undone() {
    for (ns, wal) in [("busy-mem", false), ("busy-log", true)] {
        let path = wal.then(|| temp_wal(ns));
        let (pa, pb) = (mycelium::test_util::alloc_port(), mycelium::test_util::alloc_port());
        let a = Node::start(pa, pa, cfg(ns, TupleRole::Primary, path.as_deref())).await;
        let mut live = BTreeSet::new();
        for _ in 0..400 {
            live.insert(a.ts.put("s", Bytes::from(vec![1; 60 * KIB])).await.unwrap());
        }
        let b = Node::start(pb, pa, cfg(ns, TupleRole::Secondary, None)).await;
        // Until the sync is over and for a while past it: one item put, one taken and acked.
        let (end, mut during) = (Instant::now() + Duration::from_secs(25), 0);
        while lines_with("backfill drained", &format!("ns={ns}")).is_empty() || during < 20 {
            assert!(Instant::now() < end, "{ns}: no sync");
            live.insert(a.ts.put("s", Bytes::from_static(b"new")).await.unwrap());
            let (id, _) = a.ts.take("s", Duration::from_secs(1)).await.unwrap();
            a.ts.ack(id).await.unwrap();
            live.remove(&id);
            during += 1;
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        assert!(eventually(Duration::from_secs(15), || b.mirrored() == live.len()).await, "{ns}: {} of {}", b.mirrored(), live.len());
        a.crash();
        assert!(eventually(Duration::from_secs(20), || b.ts.is_primary()).await, "the mirror promotes");
        let mut held = BTreeSet::new();
        while let Ok((id, _)) = b.ts.take("s", Duration::from_millis(50)).await {
            held.insert(id);
        }
        assert_eq!(held, live, "{ns}, with {during} writes");
        if let Some(p) = path {
            let _ = std::fs::remove_file(p);
        }
    }
}

/// A node that calls itself the space's primary and answers every `wal_replay` request with `answer`, given how many came before.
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
        let mut rx = agent.service().rpc_rx(format!("tuple.{ns}.wal_replay"));
        let reg = agent.capabilities().advertise_capability(mycelium::Capability::new("tuple", format!("{ns}.primary")), Duration::from_secs(1));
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
async fn a_client_is_told_that_its_item_is_too_large() {
    let port = mycelium::test_util::alloc_port();
    let c = Node::start(port, port, cfg("client", TupleRole::Client, None)).await;
    let over = Bytes::from(vec![0; mycelium::MAX_FRAME_BYTES]);
    let refused = c.ts.put("s", over).await;
    assert!(matches!(refused, Err(TupleError::ItemTooLarge { .. })), "{refused:?}");
}

/// A primary whose answers do not move the mirror on is a failed sync, counted and tried again, and not a loop: one whose
/// next offset stands still, and one whose log is compacted (a new epoch) at every answer.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_sync_that_gets_nowhere_fails() {
    fn chunk(epoch: u64) -> Vec<u8> {
        // `[ok][epoch][not done][next offset 0]`, no records
        [&[0][..], &epoch.to_le_bytes(), &[0], &0u64.to_le_bytes()].concat()
    }
    for (ns, answer) in [("still", (|_| chunk(0)) as fn(u64) -> Vec<u8>), ("epochs", |n| chunk(n + 1))] {
        let (_rt, port, _reg) = false_primary(ns, answer).await;
        let mirror = Node::start(mycelium::test_util::alloc_port(), port, cfg(ns, TupleRole::Secondary, None)).await;
        assert!(eventually(Duration::from_secs(15), || mirror.ts.mirror_sync_failures() >= 2).await, "{ns}: no failure counted");
    }
}

/// More chunks than a sync used to be allowed (10 000), here of one item each.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_sync_of_more_than_ten_thousand_chunks_finishes() {
    let wal = temp_wal("chunks");
    let mut c = cfg("chunks", TupleRole::Primary, Some(&wal));
    (c.high_watermark, c.checkpoint_every) = (20_000, 1_000);
    let (pa, pb) = (mycelium::test_util::alloc_port(), mycelium::test_util::alloc_port());
    let a = Node::start(pa, pa, c).await;
    for _ in 0..10_050 {
        a.ts.put("s", Bytes::from_static(b"x")).await.unwrap();
    }
    let mut c = cfg("chunks", TupleRole::Secondary, None);
    (c.replay_chunk_size, c.replay_chunk_bytes) = (1, 64);
    let b = Node::start(pb, pa, c).await;
    let done = eventually(Duration::from_secs(60), || !lines_with("backfill drained", "ns=chunks").is_empty()).await;
    assert!(done && b.mirrored() == 10_050, "mirrored {}, {} failures", b.mirrored(), b.ts.mirror_sync_failures());
    let _ = std::fs::remove_file(&wal);
}

/// The mirror says that it is not syncing, once however often it fails, naming the space and the primary; it counts
/// every failure, and still syncs when a primary answers.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_mirror_that_cannot_sync_says_so_once() {
    capture_logs();
    let (_rt, port, reg) = false_primary("mute", |_| b"\xffnot an answer".to_vec()).await;
    let mirror = Node::start(mycelium::test_util::alloc_port(), port, cfg("mute", TupleRole::Secondary, None)).await;
    let failed = eventually(Duration::from_secs(30), || mirror.ts.mirror_sync_failures() >= 3).await;
    assert!(failed, "failures counted: {}", mirror.ts.mirror_sync_failures());
    let said = lines_with("sync from the primary failed", "ns=mute");
    assert_eq!(said.len(), 1, "{said:?}");
    assert!(said[0].starts_with("WARN") && said[0].contains(&format!("primary=127.0.0.1:{port}")), "{said:?}");

    // A real primary, and the false one gone.
    let real = Node::start(mycelium::test_util::alloc_port(), port, cfg("mute", TupleRole::Primary, None)).await;
    real.ts.put("s", Bytes::from_static(b"x")).await.unwrap();
    drop(reg);
    assert!(eventually(Duration::from_secs(30), || mirror.mirrored() == 1).await, "the mirror syncs from the real primary");
}

/// What avoided it before the fix still works: `replay_chunk_bytes` on the mirror.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_smaller_replay_chunk_lets_a_large_store_sync() {
    for (ns, wal) in [("knob-mem", false), ("knob-log", true)] {
        let (done, a, b) = first_sync(ns, &[60 * KIB; 240], wal, Some(8 * KIB * KIB), Duration::from_secs(20)).await;
        assert!(done, "{ns}: an 8 MiB chunk must sync");
        a.stop().await;
        b.stop().await;
    }
}

/// What the unfinished sync cost: the promoted mirror served only what was put since it joined.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_failover_keeps_the_items_put_before_the_mirror_joined() {
    let (_, a, b) = first_sync("big-failover", &[60 * KIB; 240], false, None, Duration::from_secs(12)).await;
    a.ts.put("s", Bytes::from_static(b"after the join")).await.unwrap();
    eventually(Duration::from_secs(10), || b.mirrored() == 241).await; // the last by live replication
    a.crash();
    assert!(eventually(Duration::from_secs(20), || b.ts.is_primary()).await, "the mirror promotes");
    eprintln!("[big-failover] promoted with {} of 241 items; alarms {:?}", b.mirrored(), alarms("ns=big-failover"));
    assert_eq!(b.mirrored(), 241);
}

// ── Fault 2: a primary back, empty, before the mirror notices ────────────────

#[derive(Clone, Copy, PartialEq, Debug)]
enum End {
    Crash,
    Stop,
    /// A crash, and back only once the mirror has promoted.
    Late,
}

/// Three items at the primary, mirrored; the primary ends and is back at once; whether all three can be taken.
async fn restart(ns: &str, role: TupleRole, log: bool, lose_log: bool, end: End) -> (bool, Node, Node, Node) {
    restart_at(ns, role, log, lose_log, end, Duration::from_secs(1)).await
}

/// [`restart`] with the advertisement interval given: under `Auto` who wins turns on it, and on the 10 s an RPC waits.
async fn restart_at(ns: &str, role: TupleRole, log: bool, lose_log: bool, end: End, refresh: Duration) -> (bool, Node, Node, Node) {
    let (w1, w2) = (temp_wal(&format!("{ns}-1")), temp_wal(&format!("{ns}-2")));
    let (x, y) = (mycelium::test_util::alloc_port(), mycelium::test_util::alloc_port());
    // The first primary has the lower id: with two primaries, every client uses the one whose id sorts first.
    let ids = [x.min(y), x.max(y)].map(|p| NodeId::new("127.0.0.1", p).unwrap());
    let (pa, pb) = (x.min(y), x.max(y));
    // Under `Auto` the ring's name decides, so choose one that elects that node.
    let ns = &(0..64)
        .map(|i| format!("{ns}-{i}"))
        .find(|n| mycelium::election::winner(&format!("tuple/{n}.primary"), &ids, mycelium::election::Rule::CURRENT) == Some(&ids[0]))
        .expect("one of 64 rings elects the first node");
    let mirror_role = if role == TupleRole::Primary { TupleRole::Secondary } else { role };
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
    let mut put = BTreeSet::new();
    for i in 0..3u8 {
        put.insert(p.ts.put("s", Bytes::from(vec![i])).await.unwrap());
    }
    assert!(eventually(Duration::from_secs(15), || m.mirrored() == 3).await, "the mirror holds the items");

    // A third node, which holds nothing: what any client of the space gets.
    let c = Node::start(mycelium::test_util::alloc_port(), m.port, cfg(ns, TupleRole::Client, None)).await;
    assert!(eventually(Duration::from_secs(15), || c.primaries().len() == 1).await, "the client sees the primary");

    if role == TupleRole::Auto && end != End::Late {
        tokio::time::sleep(refresh * 2 / 5).await; // an offset in the interval at which both become primary
    }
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
        if let Ok((id, _)) = c.ts.take("s", Duration::from_secs(1)).await {
            got.insert(id);
        } else {
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }
    eprintln!(
        "[{ns}] {role:?} log={log} lose_log={lose_log} {end:?}: back in {back:?} (mirror then saw primaries {seen_by_mirror:?}); taken {}/3 after {:?}; \
         restarted={}({}) holds {}, mirror={}({}) holds {}; the client sees primaries {:?}, published depths {} and {}; alarms {:?}",
        got.len(), t0.elapsed(), p.id(), p.role(), p.mirrored(), m.id(), m.role(), m.mirrored(), c.primaries(), p.published_depth(&c), m.published_depth(&c), alarms(&format!("ns={ns}")),
    );
    let ok = got == put;
    for w in [&w1, &w2] {
        let _ = std::fs::remove_file(w);
    }
    (ok, p, m, c)
}

const REASON: &str = "the items the mirror holds must be served after the primary's restart";

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_restarted_primary_with_its_log_serves_its_items() {
    for end in [End::Crash, End::Stop] {
        let (ok, p, m, c) = restart(&format!("log-{end:?}"), TupleRole::Primary, true, false, end).await;
        assert!(ok, "{end:?}: {REASON}");
        for n in [p, m, c] {
            n.stop().await;
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "#1181: a configured primary without a log is back, empty, before its advertisement evaporates"]
async fn a_crashed_primary_without_a_log_leaves_its_items_served() {
    assert!(restart("nolog-crash", TupleRole::Primary, false, false, End::Crash).await.0, "{REASON}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "#1181: a configured primary without a log is back, empty, before the mirror confirms its absence"]
async fn a_stopped_primary_without_a_log_leaves_its_items_served() {
    assert!(restart("nolog-stop", TupleRole::Primary, false, false, End::Stop).await.0, "{REASON}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "#1181: a log lost or moved aside is an empty primary, as without a log"]
async fn a_primary_whose_log_was_lost_leaves_its_items_served() {
    assert!(restart("lostlog", TupleRole::Primary, true, true, End::Crash).await.0, "{REASON}");
}

// Under `Auto`, at the default interval of 10 s: the mirror promotes only after asking the old primary for its log, an
// RPC that can take its whole 10 s, and does not look again before it takes over; the restarted node elects itself
// after 20 s. Which comes first turns on where in the interval the primary ended: 3 of 4 offsets tried ended with two
// primaries, for each kind of end.

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "#1181, under Auto (at most offsets, about 100 s): both nodes become primary, neither steps down, and clients use the empty one, whose id is lower"]
async fn a_crashed_auto_primary_without_a_log_leaves_its_items_served() {
    assert!(restart_at("auto-crash", TupleRole::Auto, false, false, End::Crash, Duration::from_secs(10)).await.0, "{REASON}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "#1181, under Auto (at most offsets, about 100 s): both nodes become primary, neither steps down, and clients use the empty one, whose id is lower"]
async fn a_stopped_auto_primary_without_a_log_leaves_its_items_served() {
    assert!(restart_at("auto-stop", TupleRole::Auto, false, false, End::Stop, Duration::from_secs(10)).await.0, "{REASON}");
}

/// The case after the window: the mirror has promoted, and the configured primary comes back beside it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "#1181: a configured primary back after the promotion is a second primary, neither steps down, and clients use the lower id"]
async fn a_configured_primary_back_after_the_promotion_does_not_hide_the_items() {
    assert!(restart("late", TupleRole::Primary, false, false, End::Late).await.0, "{REASON}");
}

/// The control under `Auto`: down until the mirror has promoted, the restarted node joins as its mirror.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_auto_primary_back_after_the_promotion_joins_as_a_mirror() {
    let (ok, p, _m, _c) = restart_at("auto-late", TupleRole::Auto, false, false, End::Late, Duration::from_secs(3)).await;
    assert!(ok, "{REASON}");
    assert!(eventually(Duration::from_secs(30), || p.ts.is_secondary()).await, "it mirrors the promoted node");
}

/// One item taken by `c` within 20 s.
async fn got_one(c: &Node) -> bool {
    let end = Instant::now() + Duration::from_secs(20);
    while Instant::now() < end {
        if c.ts.take("s", Duration::from_secs(1)).await.is_ok() {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    false
}

/// Out of reach, not lost: once the empty primary stays down, the mirror promotes and serves the items.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stopping_the_empty_primary_brings_the_items_back() {
    let (ok, p, m, c) = restart("recover", TupleRole::Primary, false, false, End::Crash).await;
    if ok {
        return; // fault 2 fixed: nothing to recover
    }
    p.stop().await;
    assert!(eventually(Duration::from_secs(20), || m.ts.is_primary()).await, "the mirror promotes");
    for _ in 0..3 {
        assert!(got_one(&c).await, "the promoted mirror serves what it held");
    }
}
