//! A node whose clock ran ahead, or is behind, beside others whose clocks are right. Each node here has a thread of its own, and so a clock of its own
//! (`sim_seam::step_wall_clock_for_test` is per thread).

use crate::config::{GossipConfig, PersistenceConfig, SyncMode};
use crate::node_id::NodeId;
use crate::test_util::alloc_port;
use crate::{CapFilter, Capability, GossipAgent};
use mycelium_core::sim_seam::step_wall_clock_for_test as step;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

const DAY: i64 = 86_400_000;
const MINUTE: i64 = 60_000;

pub(super) struct Node {
    pub(super) a: Arc<GossipAgent>,
    pub(super) rt: tokio::runtime::Handle,
    /// `true`: with a shutdown; `false`: as a process that is killed.
    stop: tokio::sync::oneshot::Sender<bool>,
    thread: std::thread::JoinHandle<()>,
}

impl Node {
    /// Started on a thread whose clock is `ahead_ms` off.
    pub(super) async fn start(cfg: GossipConfig, ahead_ms: i64) -> Self {
        let (ready, is_ready) = tokio::sync::oneshot::channel();
        let (stop, stopped) = tokio::sync::oneshot::channel::<bool>();
        let thread = std::thread::spawn(move || {
            let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
            rt.block_on(async move {
                step(ahead_ms);
                let a = Arc::new(GossipAgent::new(NodeId::new("127.0.0.1", cfg.bind_port).unwrap(), cfg));
                a.start().await.unwrap();
                let _ = ready.send((Arc::clone(&a), tokio::runtime::Handle::current()));
                if stopped.await == Ok(true) { a.shutdown().await; }
            });
        });
        let (a, rt) = is_ready.await.expect("the node starts");
        Self { a, rt, stop, thread }
    }

    /// On the node's own thread, by its own clock.
    pub(super) async fn on<T: Send + 'static>(&self, f: impl FnOnce(&GossipAgent) -> T + Send + 'static) -> T {
        let a = Arc::clone(&self.a);
        self.rt.spawn(async move { f(&a) }).await.unwrap()
    }

    pub(super) async fn clock(&self, ahead_ms: i64) {
        self.on(move |_| step(ahead_ms)).await;
    }

    async fn set(&self, key: impl Into<String>, value: &'static str) {
        let key = key.into();
        self.on(move |a| { let _ = a.kv().set(key, value.as_bytes().to_vec()); }).await;
    }

    async fn offer(&self) -> crate::CapabilityReg {
        self.on(|a| a.capabilities().advertise_capability(Capability::new("p", "tool"), Duration::from_secs(1))).await
    }

    async fn finds_it(&self) -> bool {
        self.on(|a| a.capabilities().resolve(&CapFilter::new("p", "tool")).len() == 1).await
    }

    fn get(&self, key: &str) -> Option<String> {
        self.a.kv().get(key).map(|v| String::from_utf8_lossy(&v).into_owned())
    }

    fn refused(&self) -> u64 {
        self.a.task_ctx.transport_bounds.kv_stamps_refused()
    }

    pub(super) async fn stopped(self) {
        self.ends(true).await;
    }

    /// Without a shutdown: no last snapshot, and its log stays as it is.
    async fn killed(self) {
        self.ends(false).await;
    }

    async fn ends(self, shutdown: bool) {
        let Self { a, stop, thread, .. } = self;
        drop(a);
        let _ = stop.send(shutdown);
        tokio::task::spawn_blocking(move || thread.join()).await.unwrap().unwrap();
    }
}

pub(super) fn config(port: u16, peers: &[u16], data: Option<PathBuf>) -> GossipConfig {
    let mut cfg = GossipConfig::default();
    cfg.bind_port = port;
    cfg.bootstrap_peers = peers.iter().map(|p| NodeId::new("127.0.0.1", *p).unwrap()).collect();
    cfg.reconnect_backoff_secs = 1;
    cfg.health_check_interval_secs = 1;
    cfg.persistence = data.map(|d| {
        let mut p = PersistenceConfig::new(d);
        p.sync_mode = SyncMode::Flush;
        p
    });
    cfg
}

macro_rules! within {
    ($secs:expr, $cond:expr) => {{
        let from = Instant::now();
        loop {
            if $cond { break Some(from.elapsed()); }
            if from.elapsed() > Duration::from_secs($secs) { break None; }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }};
}

#[cfg(feature = "consensus")]
pub(super) use within;

/// **A clock that was a year ahead for a while costs the fleet nothing, and the node a restart.** What the node writes meanwhile is applied nowhere else, so
/// its keys and its capability stay as they were. After the restart, with `[persistence]` too, its later writes win and its capability is found. What it had
/// written is still there, dated again, and a second restart does not bring the old stamps back. Seen failing first before the rule: both keys read `ahead`
/// everywhere, and nobody found the capability. With the snapshot taking the old records of the log too, the second restart brought `ahead` back.
#[tokio::test]
async fn a_clock_a_year_ahead_for_a_while_costs_one_restart() {
    for persist in [false, true] {
        let dir = std::env::temp_dir().join(format!("far-ahead-{persist}-{}", alloc_port()));
        let (pb, pn) = (alloc_port(), alloc_port());
        let b = Node::start(config(pb, &[], None), 0).await;
        let cfg = config(pn, &[pb], persist.then(|| dir.clone()));
        let n = Node::start(cfg.clone(), 0).await;
        let offered = n.offer().await;
        n.set("k/old", "before").await;
        let met = within!(20, b.get("k/old").is_some() && b.finds_it().await).is_some();

        n.clock(366 * DAY).await;
        n.set("k/old", "ahead").await;
        n.set("k/then", "ahead").await;
        let turned_down = within!(20, b.refused() >= 3).is_some();
        tokio::time::sleep(Duration::from_secs(2)).await;
        n.clock(0).await;
        let at_peer = (b.get("k/old"), b.get("k/then"));

        drop(offered);
        // Killed, so its log holds the old stamps when it starts again: a clean stop leaves an empty one.
        n.killed().await;
        let n = Node::start(cfg.clone(), 0).await;
        let kept = n.get("k/then");
        let dated_again = n.a.task_ctx.transport_bounds.kv_dated_again.load(std::sync::atomic::Ordering::Relaxed);
        let _offered = n.offer().await;
        n.set("k/old", "later").await;
        let wins = within!(30, b.get("k/old").as_deref() == Some("later") && n.get("k/old").as_deref() == Some("later")).is_some();
        let found = within!(30, b.finds_it().await && n.finds_it().await).is_some();
        let said = within!(30, b.get("k/then").as_deref() == Some("ahead")).is_some();
        b.set("k/then", "a peer's").await;
        let gives_way = within!(20, n.get("k/then").as_deref() == Some("a peer's")).is_some();
        // And again: a clean stop would write a snapshot of the store alone, over the one that merged the old log.
        n.killed().await;

        let n = Node::start(cfg, 0).await;
        let after = within!(20, (n.get("k/old").as_deref(), n.get("k/then").as_deref()) == (Some("later"), Some("a peer's"))).is_some();
        let again = n.a.task_ctx.transport_bounds.kv_dated_again.load(std::sync::atomic::Ordering::Relaxed);
        n.stopped().await;
        b.stopped().await;
        let _ = std::fs::remove_dir_all(&dir);

        assert!(met && turned_down, "persist {persist}: setup {met} {turned_down}");
        assert_eq!(at_peer, (Some("before".into()), None), "persist {persist}: nothing from ahead is applied at the peer");
        assert_eq!(kept.as_deref(), persist.then_some("ahead"), "persist {persist}: what it wrote is not thrown away");
        assert_eq!((dated_again > 0, again), (persist, 0), "persist {persist}: dated again once");
        assert!(wins && found && gives_way && after, "persist {persist}: {wins} {found} {gives_way} {after}");
        assert_eq!(said, persist, "persist {persist}: what it kept reaches the peer");
    }
}

/// **A node whose clock is eleven minutes behind says so, holds what it had, and has everything again once the clock is right.** Two others write
/// meanwhile. The time it takes is that of a pull: about `health_check_interval_secs` × `peer_eviction_intervals` after the clock is right.
#[tokio::test]
async fn a_node_eleven_minutes_behind_catches_up_once_its_clock_is_right() {
    let (pa, pb, ps) = (alloc_port(), alloc_port(), alloc_port());
    let a = Node::start(config(pa, &[], None), 0).await;
    let b = Node::start(config(pb, &[pa], None), 0).await;
    let s = Node::start(config(ps, &[pa, pb], None), 0).await;
    a.set("k/had", "1").await;
    let met = within!(20, s.get("k/had").is_some() && s.a.peers().len() == 2 && b.a.peers().len() == 2).is_some();
    s.clock(-11 * MINUTE).await;
    for i in 0..50 {
        a.set(format!("k/a{i}"), "v").await;
        b.set(format!("k/b{i}"), "v").await;
    }
    let all = |n: &Node| (0..50).all(|i| n.get(&format!("k/a{i}")).is_some() && n.get(&format!("k/b{i}")).is_some());
    let others = within!(20, all(&a) && all(&b)).is_some();
    let behind = within!(20, s.a.task_ctx.transport_bounds.clock_behind()).is_some();
    let held = (0..50).filter(|i| s.get(&format!("k/a{i}")).is_some() || s.get(&format!("k/b{i}")).is_some()).count();
    let had = s.get("k/had");
    s.clock(0).await;
    let caught_up = within!(40, all(&s));
    a.set("k/after", "v").await;
    let agrees = within!(20, !s.a.task_ctx.transport_bounds.clock_behind()).is_some();
    println!("FIGURES caught up after {caught_up:?}");
    for n in [s, b, a] { n.stopped().await; }
    assert!(met && others, "setup: {met} {others}");
    assert!(behind, "it does not say that its clock is behind");
    assert_eq!((held, had.as_deref()), (0, Some("1")));
    assert!(caught_up.is_some() && agrees, "{caught_up:?} {agrees}");
}

/// **A start with a clock that is behind throws nothing away.** What the node wrote lately looks like written ahead then, and is dated again, downwards, while its
/// peer holds the same entries under the higher stamps. Once the clock is right everything agrees again, with what the peer wrote meanwhile, and the next start
/// dates nothing again and changes nothing.
#[tokio::test]
async fn a_start_with_a_slow_clock_loses_nothing_and_agrees_again() {
    let dir = std::env::temp_dir().join(format!("far-behind-{}", alloc_port()));
    let (pb, pn) = (alloc_port(), alloc_port());
    let b = Node::start(config(pb, &[], None), 0).await;
    let cfg = config(pn, &[pb], Some(dir.clone()));
    let n = Node::start(cfg.clone(), 0).await;
    for i in 0..20 { n.set(format!("k/{i}"), "v").await; }
    n.on(|a| { let _ = a.kv().delete("k/3".to_string()); }).await;
    let state = |x: &Node| -> Vec<(String, u64, Option<String>)> {
        let mut all: Vec<_> = x.a.task_ctx.kv_state.store.pin().iter().filter(|(k, _)| k.starts_with("k/"))
            .map(|(k, e)| (k.to_string(), e.timestamp, e.data.as_ref().map(|d| String::from_utf8_lossy(d).into_owned()))).collect();
        all.sort();
        all
    };
    // Two stores agree when what is live has one stamp and one value in both, and the same keys are deleted. The stamp of a deletion may differ: it is not in the
    // digest by which two nodes find out that they differ, and it goes with the next sweep.
    let agree_on = |x: &Node, y: &Node| {
        let seen = |n: &Node| state(n).into_iter().map(|(k, stamp, v)| (k, v.is_some().then_some(stamp), v)).collect::<Vec<_>>();
        seen(x) == seen(y)
    };
    let values = |x: &Node| state(x).into_iter().map(|(k, _, v)| (k, v)).collect::<Vec<_>>();
    let met = within!(20, state(&b).len() == 20 && agree_on(&b, &n)).is_some();
    let before = state(&n);
    n.stopped().await;

    let n = Node::start(cfg.clone(), -20 * MINUTE).await;
    let dated = n.a.task_ctx.transport_bounds.kv_dated_again.load(std::sync::atomic::Ordering::Relaxed);
    let (kept, lower) = (values(&n), state(&n).iter().zip(&before).all(|(now, was)| now.1 < was.1));
    b.set("k/5", "a peer's").await;
    b.set("k/new", "a peer's").await;
    tokio::time::sleep(Duration::from_secs(5)).await;
    let meanwhile = values(&n);
    n.clock(0).await;
    let agree = within!(40, agree_on(&n, &b) && n.get("k/5").as_deref() == Some("a peer's") && n.get("k/new").is_some());
    n.set("k/7", "later").await;
    println!("FIGURES agree again after {agree:?}");
    let wins = within!(20, b.get("k/7").as_deref() == Some("later") && agree_on(&n, &b)).is_some();
    if agree.is_none() || !wins { println!("FIGURES differ: node {:?}\nFIGURES peer {:?}", state(&n), state(&b)); }
    let settled = state(&n);
    n.stopped().await;

    let n = Node::start(cfg, 0).await;
    let again = n.a.task_ctx.transport_bounds.kv_dated_again.load(std::sync::atomic::Ordering::Relaxed);
    let same = state(&n) == settled && agree_on(&n, &b);
    n.stopped().await;
    b.stopped().await;
    let _ = std::fs::remove_dir_all(&dir);
    let had: Vec<_> = before.iter().map(|(k, _, v)| (k.clone(), v.clone())).collect();
    assert!(met && dated >= 20, "setup: {met} {dated}");
    assert_eq!((&kept, &meanwhile, lower), (&had, &had, true), "nothing is lost, the deletion is still one, and the stamps went down");
    assert!(agree.is_some() && wins, "once the clock is right: {agree:?} {wins}");
    assert_eq!((again, same), (0, true), "the second start changes nothing");
}

/// **What is dated again keeps its order**: of one key the entry that the old stamps call the newest, a deletion over a value and a value over a deletion, and
/// at one stamp what the store itself would choose; between keys the order of the old stamps. An entry beside it that is not from ahead loses.
#[tokio::test]
async fn what_is_dated_again_keeps_its_order() {
    use mycelium_core::framing::SyncEntry;
    use mycelium_core::hlc::pack;
    let a = GossipAgent::new(NodeId::new("127.0.0.1", alloc_port()).unwrap(), GossipConfig::default());
    let now = mycelium_core::sim_seam::wall_now_ms();
    let far = |n: u64| pack(now + DAY as u64, n);
    let e = |key: &str, stamp: u64, value: Option<&'static str>| SyncEntry {
        key: key.into(), timestamp: stamp, is_tombstone: value.is_none(), value: bytes::Bytes::from_static(value.unwrap_or("").as_bytes()),
    };
    let mut ahead = super::lifecycle::FromAhead::new(a.task_ctx.hlc.refuses_past(now));
    let edge = pack(now + 2 * mycelium_core::hlc::DEFAULT_MAX_CLOCK_DRIFT_MS, 0);
    for entry in [
        e("two", far(1), Some("first")), e("two", far(30), Some("last")), e("two", far(2), Some("second")),
        e("deleted", far(3), Some("v")), e("deleted", far(20), None),
        e("back", far(10), Some("v")), e("back", far(4), None),
        e("tie", far(5), Some("v")), e("tie", far(5), None),
        e("beside", edge, Some("near")), e("beside", far(6), Some("far")),
    ] {
        if let Some(near) = ahead.keep(entry) {
            assert_eq!((near.timestamp, &*near.key), (edge, "beside"), "only what is within the limit is applied as it stands");
            let u = crate::framing::make_gossip_update_stamped(a.node_id(), 1, near.key, near.value, near.is_tombstone, near.timestamp);
            crate::store::apply_and_notify(&a.task_ctx.kv_state, &u);
        }
    }
    ahead.date_again(&a.task_ctx, false, 0);
    let store = a.task_ctx.kv_state.store.pin();
    let held = |k: &str| store.get(k).map(|e| e.data.as_ref().map(|d| String::from_utf8_lossy(d).into_owned())).unwrap();
    assert_eq!((held("two").as_deref(), held("deleted"), held("back").as_deref(), held("tie"), held("beside").as_deref()),
        (Some("last"), None, Some("v"), None, Some("far")));
    let stamp = |k: &str| store.get(k).unwrap().timestamp;
    let order = ["tie", "back", "deleted", "two"].map(stamp);
    assert!(order.windows(2).all(|w| w[0] < w[1]), "the order between keys: {order:?}");
    assert!(stamp("beside") > edge && order[3] < pack(now + DAY as u64, 0));
}

/// **An acceptor's promises and an audit chain survive both**: records written while the clock was a year ahead, a start with the right clock, one with a
/// clock that is twenty minutes behind, and the right one again. Every record is there with the bytes it had, and the chain's links hold.
#[cfg(feature = "compliance")]
#[tokio::test]
async fn promises_and_the_audit_chain_survive_both_starts() {
    use crate::{AuditAction, AuditOutcome};
    let dir = std::env::temp_dir().join(format!("far-chain-{}", alloc_port()));
    let mut cfg = config(alloc_port(), &[], Some(dir.join("data")));
    let mut tls = crate::TlsConfig::default();
    tls.auto_cert_dir = dir.join("certs");
    cfg.tls = Some(tls);
    async fn work(n: &Node, tag: &'static str) {
        let listener = n.on(|a| a.consensus().start_consensus_listener(crate::ConsensusConfig::default())).await;
        let a = Arc::clone(&n.a);
        let decided = n.rt.spawn(async move { a.consensus().consistent_set(format!("c/{tag}"), b"v".to_vec()).await.map(|_| ()).map_err(|e| format!("{e:?}")) }).await.unwrap();
        assert_eq!(decided, Ok(()), "{tag}");
        n.on(move |a| for i in 0..3 { a.audit(AuditAction::Write, "p", format!("{tag}/{i}"), AuditOutcome::Success, None).unwrap(); }).await;
        drop(listener);
    }
    let kept = |n: &Node| -> Vec<(String, Vec<u8>)> {
        let mut all: Vec<_> = n.a.task_ctx.kv_state.store.pin().iter()
            .filter(|(k, e)| e.data.is_some() && (k.starts_with("sys/consensus-accepted/") || k.starts_with("sys/audit/") || k.starts_with("consensus/")))
            .map(|(k, e)| (k.to_string(), e.data.clone().unwrap().to_vec())).collect();
        all.sort();
        all
    };
    let n = Node::start(cfg.clone(), 0).await;
    work(&n, "before").await;
    n.clock(366 * DAY).await;
    work(&n, "ahead").await;
    let written = kept(&n);
    n.stopped().await;
    for (start, clock) in [("right", 0), ("behind", -20 * MINUTE), ("right again", 0)] {
        let n = Node::start(cfg.clone(), clock).await;
        let now = kept(&n);
        let missing: Vec<_> = written.iter().filter(|(k, v)| !now.iter().any(|(k2, v2)| k == k2 && v == v2)).map(|(k, _)| k.clone()).collect();
        let me = n.a.node_id().clone();
        let (chain, records) = (n.a.audit_verify(&me).map(|_| ()).map_err(|e| format!("{e:?}")), n.a.audit_stream(&me).len());
        n.stopped().await;
        assert!(missing.is_empty(), "{start}: {missing:?}");
        assert_eq!(chain, Ok(()), "{start}");
        assert!(records >= 6, "{start}: {records}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// **Files that hold entries from a clock that ran ahead and cannot be read to their end, and a disk that takes no snapshot.** With `quarantine` what was readable is dated
/// again as at any start, so a later write wins. And where the first snapshot fails the node does not start, whatever the setting, and says why. Seen failing first: the
/// entry was gone, and the advice was the setting that it has.
#[tokio::test]
async fn entries_from_ahead_in_damaged_files_and_on_a_disk_that_takes_no_snapshot() {
    let dir = std::env::temp_dir().join(format!("far-damaged-{}", alloc_port()));
    let mut cfg = config(alloc_port(), &[], Some(dir.clone()));
    cfg.persistence.as_mut().unwrap().on_unreadable = crate::config::OnUnreadable::Quarantine;
    let kv = dir.join(format!("127.0.0.1:{}", cfg.bind_port)).join("kv");
    let n = Node::start(cfg.clone(), 0).await;
    n.clock(366 * DAY).await;
    for k in ["k/one", "k/two", "k/three", "k/four"] {
        n.set(k, "ahead").await;
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    n.killed().await;

    std::fs::create_dir_all(kv.join("snapshot.tmp")).unwrap(); // no file can be written over a directory
    let refused = GossipAgent::new(NodeId::new("127.0.0.1", cfg.bind_port).unwrap(), cfg.clone()).start().await.map(|_| ()).map_err(|e| e.to_string());
    std::fs::remove_dir(kv.join("snapshot.tmp")).unwrap();

    let log = kv.join("wal.bin");
    let mut bytes = std::fs::read(&log).unwrap();
    let at = bytes.windows(5).position(|w| w == b"k/two").unwrap();
    bytes[at] ^= 1;
    std::fs::write(&log, bytes).unwrap();
    let n = Node::start(cfg, 0).await;
    let read = (n.get("k/one"), n.get("k/three"));
    n.set("k/one", "later").await;
    let after = n.get("k/one");
    n.stopped().await;
    let _ = std::fs::remove_dir_all(&dir);
    assert!(refused.as_ref().is_err_and(|e| e.contains("dated again") && !e.contains("quarantine")), "{refused:?}");
    assert_eq!(read, (Some("ahead".into()), None), "up to the damage");
    assert_eq!(after.as_deref(), Some("later"));
}

/// **Files that are damaged and a start that is refused, whatever for: the directory stays as it was**, so what could be read of it is there for the next start. Here a
/// second file refuses, read after them: the journal of revocations. And where only the first snapshot fails, once the files are set aside, the node runs with what it read. Seen failing first:
/// the next start read nothing.
#[cfg(feature = "tls")]
#[tokio::test]
async fn a_refused_start_leaves_damaged_files_in_their_place() {
    let dir = std::env::temp_dir().join(format!("far-refused-{}", alloc_port()));
    let mut cfg = config(alloc_port(), &[], Some(dir.clone()));
    cfg.persistence.as_mut().unwrap().on_unreadable = crate::config::OnUnreadable::Quarantine;
    let mut tls = crate::TlsConfig::default();
    tls.auto_cert_dir = dir.join("certs");
    cfg.tls = Some(tls);
    let id = NodeId::new("127.0.0.1", cfg.bind_port).unwrap();
    let kv = dir.join(id.to_string()).join("kv");
    let n = Node::start(cfg.clone(), 0).await;
    n.set("k/before", "right").await;
    n.clock(366 * DAY).await;
    for k in ["k/one", "k/two", "k/three"] {
        n.set(k, "ahead").await;
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    n.killed().await;
    let log = kv.join("wal.bin");
    let mut bytes = std::fs::read(&log).unwrap();
    let at = bytes.windows(5).position(|w| w == b"k/two").unwrap();
    bytes[at] ^= 1;
    std::fs::write(&log, &bytes).unwrap();

    let journal = dir.join("identity").join("revocations.journal");
    let kept = journal.with_extension("kept");
    std::fs::rename(&journal, &kept).unwrap();
    std::fs::create_dir_all(&journal).unwrap(); // a journal that cannot be opened
    let refused = GossipAgent::new(id, cfg.clone()).start().await.map(|_| ()).map_err(|e| e.to_string());
    let same = std::fs::read(&log).ok() == Some(bytes) && crate::persistence::files_set_aside(&kv).is_empty() && crate::persistence::votes_withheld(&kv).unwrap().is_none();
    std::fs::remove_dir(&journal).unwrap();
    std::fs::rename(&kept, &journal).unwrap();

    std::fs::create_dir_all(kv.join("snapshot.tmp")).unwrap();
    let n = Node::start(cfg, 0).await;
    let read = (n.get("k/before"), n.get("k/one"));
    n.killed().await;
    let aside = crate::persistence::files_set_aside(&kv);
    let _ = std::fs::remove_dir_all(&dir);
    assert!(refused.as_ref().is_err_and(|e| e.contains("revocation journal")), "{refused:?}");
    assert!(same, "a refused start changed the directory");
    assert_eq!(read, (Some("right".into()), Some("ahead".into())), "what the damaged files still said");
    assert!(aside.iter().any(|f| f.starts_with("wal.bin")), "{aside:?}");
}
