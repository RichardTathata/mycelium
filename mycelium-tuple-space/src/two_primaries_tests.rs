//! Issue #1176: what an operator does about two primaries, as `docs/operations/companions.md` ("Two primaries of one
//! namespace") says it, step by step, with every item counted; and what counts as a second primary. A change to the page
//! or to the code that breaks the recovery fails here.

use super::*;
use mycelium::election::RivalStats;
use mycelium::{GossipConfig, NodeId};
use std::path::Path;

const REFRESH: Duration = Duration::from_millis(400);

async fn space(a: &Arc<GossipAgent>, ns: &str, role: TupleRole, wal: Option<&Path>) -> Arc<TupleSpace> {
    space_at(a, ns, role, wal, REFRESH).await
}
async fn space_at(a: &Arc<GossipAgent>, ns: &str, role: TupleRole, wal: Option<&Path>, refresh: Duration) -> Arc<TupleSpace> {
    let c = TupleConfig {
        namespace: Arc::from(ns),
        role,
        persist: wal.is_some(),
        wal_path: wal.map(Path::to_path_buf).unwrap_or_default(),
        cap_refresh: refresh,
        heartbeat_interval: Duration::from_millis(200),
        ..Default::default()
    };
    TupleSpace::new(Arc::clone(a), c).await.unwrap()
}
async fn put(x: &Arc<TupleSpace>, label: &str) -> u64 {
    x.put("s", Bytes::from(label.to_string())).await.unwrap()
}
async fn take(x: &Arc<TupleSpace>) -> Option<(u64, String)> {
    let (id, p) = x.take("s", Duration::from_millis(100)).await.ok()?;
    Some((id, String::from_utf8_lossy(&p).into_owned()))
}
/// What this node's own store has queued, by label.
fn held(x: &TupleSpace) -> Vec<String> {
    let Some(store) = x.store() else { return Vec::new() };
    let raw = store.state_chunk(0, usize::MAX, usize::MAX).raw;
    let mut v: Vec<String> = store::decode_records(&raw)
        .into_iter()
        .filter_map(|r| match r {
            Record::Put { payload, .. } => Some(String::from_utf8_lossy(&payload).into_owned()),
            _ => None,
        })
        .collect();
    v.sort();
    v
}
/// Queued, and in flight.
fn outstanding(x: &TupleSpace) -> (u32, u32) {
    let d = x.local_depth(None).unwrap();
    (d.iter().map(|d| d.depth).sum(), d.iter().map(|d| d.inflight).sum())
}

fn node(port: u16) -> NodeId {
    NodeId::new("127.0.0.1", port).unwrap()
}

/// `n` ports whose node ids are in the order the companions compare them: as text.
fn ports_in_text_order(n: usize) -> Vec<u16> {
    let mut p: Vec<u16> = (0..n).map(|_| mycelium::test_util::alloc_port()).collect();
    p.sort_by_key(|p| node(*p).to_string());
    p
}

async fn agent(port: u16, peers: &[u16]) -> Arc<GossipAgent> {
    let mut cfg = GossipConfig::default();
    cfg.bind_port = port;
    cfg.reconnect_backoff_secs = 1;
    cfg.bootstrap_peers = peers.iter().map(|p| node(*p)).collect();
    let a = Arc::new(GossipAgent::new(node(port), cfg));
    a.start().await.unwrap();
    a
}

fn resolved(a: &GossipAgent, ns: &str, role: &str) -> usize {
    a.capabilities().resolve(&CapFilter::new("tuple", format!("{ns}.{role}"))).len()
}

fn dump(x: &TupleSpace) -> String {
    format!("{} primary={} secondary={} {:?} holds {:?}", x.agent.node_id(), x.is_primary(), x.is_secondary(), x.rivals(), held(x))
}

async fn until(what: &str, of: &[&Arc<TupleSpace>], cond: impl Fn() -> bool) {
    for _ in 0..600 {
        if cond() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("not within 30 s: {what}\n{}", of.iter().map(|x| dump(x)).collect::<Vec<_>>().join("\n"));
}

/// Steps 2 and 3 of the page: through the other node, take each item, put it again through the kept one, then ack it.
async fn move_the_work(from: &Arc<TupleSpace>, to: &Arc<TupleSpace>) {
    while let Some((id, label)) = take(from).await {
        put(to, &label).await;
        from.ack(id).await.unwrap();
    }
    assert_eq!(outstanding(from), (0, 0), "the other node is empty: {}", dump(from));
}

fn labels(prefixes: &[&str]) -> Vec<String> {
    let mut v: Vec<String> = prefixes.iter().flat_map(|p| (0..5).map(move |i| format!("{p}{i}"))).collect();
    v.sort();
    v
}

async fn drain(x: &Arc<TupleSpace>) -> Vec<String> {
    let mut v = Vec::new();
    while let Some((id, label)) = take(x).await {
        x.ack(id).await.unwrap();
        v.push(label);
    }
    v.sort();
    v
}

struct Dir(PathBuf);
impl Dir {
    fn new(tag: &str) -> Dir {
        let d = std::env::temp_dir().join(format!("mycelium-tuple-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        Dir(d)
    }
}
impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// An earlier life of the namespace: `a` its primary, `b` its mirror, both with logs, everything in it completed.
async fn earlier_life(ns: &str, p: &[u16], a: &Path, b: &Path) {
    let ga = agent(p[0], &[]).await;
    let gb = agent(p[1], &[p[0]]).await;
    let xa = space(&ga, ns, TupleRole::Primary, Some(a)).await;
    let xb = space(&gb, ns, TupleRole::Secondary, Some(b)).await;
    until("the mirror sees its primary", &[&xa, &xb], || resolved(&gb, ns, "primary") == 1 && resolved(&ga, ns, "secondary") == 1).await;
    tokio::time::sleep(REFRESH * 3).await;
    put(&xa, "old").await;
    until("the item is mirrored", &[&xa, &xb], || held(&xb) == ["old"]).await;
    assert_eq!(drain(&xa).await, ["old"]);
    until("so is its ack", &[&xa, &xb], || held(&xb).is_empty()).await;
    xb.shutdown().await;
    xa.shutdown().await;
    gb.shutdown().await;
    ga.shutdown().await;
}

async fn recovery(ns: &str, role: TupleRole, logs: bool) {
    let dir = Dir::new(ns);
    let p = ports_in_text_order(2);
    let (wa, wb) = (dir.0.join("a.wal"), dir.0.join("b.wal"));
    if logs {
        earlier_life(ns, &p, &wa, &wb).await;
    }
    let (la, lb) = if logs { (Some(wa.as_path()), Some(wb.as_path())) } else { (None, None) };
    let ga = agent(p[0], &[]).await;
    let gb = agent(p[1], &[]).await;
    let kept = space(&ga, ns, role, la).await;
    let other = space(&gb, ns, role, lb).await;
    until("both serve while neither sees the other", &[&kept, &other], || kept.is_primary() && other.is_primary()).await;
    // A mirror that has only ever seen the other node.
    let gc_port = mycelium::test_util::alloc_port();
    let gc = agent(gc_port, &[p[1]]).await;
    let mirror = space(&gc, ns, TupleRole::Secondary, None).await;
    until("it mirrors the other node", &[&other, &mirror], || resolved(&gb, ns, "secondary") == 1 && resolved(&gc, ns, "primary") == 1).await;
    tokio::time::sleep(REFRESH * 3).await;
    let mut ids = Vec::new();
    for i in 0..5 {
        ids.push(put(&kept, &format!("a{i}")).await);
        ids.push(put(&other, &format!("b{i}")).await);
    }
    ids.sort_unstable();
    ids.dedup();
    assert_eq!(ids.len(), 10, "ten items, ten ids");

    let hub_port = mycelium::test_util::alloc_port();
    let hub = agent(hub_port, &p).await;
    until("each counts the other", &[&kept, &other], || kept.rivals().rivals == 1 && other.rivals().rivals == 1).await;
    // Step 1, the one to keep, is the first by text: what every other node already calls.
    assert_eq!(space(&hub, ns, TupleRole::Client, None).await.resolve_primary().unwrap(), *ga.node_id());
    move_the_work(&other, &kept).await;
    let all = labels(&["a", "b"]);
    assert_eq!(held(&kept), all, "before the restart");

    // Step 4. A configured `Primary` returns as `Secondary`.
    other.shutdown().await;
    gb.shutdown().await;
    drop(other);
    let gb = agent(p[1], &[hub_port]).await;
    let back = if role == TupleRole::Primary { TupleRole::Secondary } else { role };
    let other = space(&gb, ns, back, lb).await;
    until("the other is the kept one's mirror", &[&kept, &other], || other.is_secondary() && held(&other) == all).await;
    until("nobody counts a rival", &[&kept, &other], || kept.rivals().rivals == 0 && other.rivals().rivals == 0).await;
    let counters = |g: &GossipAgent| g.kv().scan_prefix(&format!("sys/tuple/{}/{ns}/rivals/", node(p[1]))).len();
    until("the restarted node's counters are gone from the overview", &[&kept, &other], || counters(&hub) == 0).await;
    // Step 5. The mirror never held what the kept node had before they met.
    mirror.shutdown().await;
    gc.shutdown().await;
    drop(mirror);
    let gc = agent(gc_port, &[hub_port]).await;
    let mirror = space(&gc, ns, TupleRole::Secondary, None).await;
    until("so is the mirror that followed the other node", &[&kept, &mirror], || mirror.is_secondary() && held(&mirror) == all).await;
    // One mirror takes over here: two that promote together are two primaries again.
    mirror.shutdown().await;
    gc.shutdown().await;
    kept.shutdown().await;
    ga.shutdown().await;
    until("the mirror takes over", &[&other], || other.is_primary()).await;
    assert_eq!(drain(&other).await, all, "after the failover: every item, once");
    other.shutdown().await;
    gb.shutdown().await;
    hub.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_documented_recovery_keeps_every_item() {
    recovery("recover", TupleRole::Auto, false).await;
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_documented_recovery_keeps_every_item_with_logs_of_one_life() {
    recovery("recover-logs", TupleRole::Auto, true).await;
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_documented_recovery_keeps_every_item_of_two_configured_primaries() {
    recovery("recover-pinned", TupleRole::Primary, true).await;
}

/// A third node mirrors both primaries, whose logs are of one earlier life: each replicates to it. Emptying one must not
/// take the other's items off the mirror.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn emptying_one_primary_leaves_a_shared_mirror_whole() {
    let ns = "shared-mirror";
    let dir = Dir::new(ns);
    let p = ports_in_text_order(2);
    let (wa, wb) = (dir.0.join("a.wal"), dir.0.join("b.wal"));
    earlier_life(ns, &p, &wa, &wb).await;
    let ga = agent(p[0], &[]).await;
    let gb = agent(p[1], &[]).await;
    let kept = space(&ga, ns, TupleRole::Auto, Some(&wa)).await;
    let other = space(&gb, ns, TupleRole::Auto, Some(&wb)).await;
    until("both serve", &[&kept, &other], || kept.is_primary() && other.is_primary()).await;
    let gc = agent(mycelium::test_util::alloc_port(), &p).await;
    let mirror = space(&gc, ns, TupleRole::Secondary, None).await;
    until("both see the mirror, and it them", &[&kept, &other, &mirror], || {
        resolved(&ga, ns, "secondary") == 1 && resolved(&gb, ns, "secondary") == 1 && resolved(&gc, ns, "primary") == 2
    })
    .await;
    tokio::time::sleep(REFRESH * 3).await;
    for i in 0..5 {
        put(&kept, &format!("a{i}")).await;
    }
    until("the kept one's items are mirrored", &[&kept, &mirror], || held(&mirror).len() == 5).await;
    for i in 0..5 {
        put(&other, &format!("b{i}")).await;
    }
    move_the_work(&other, &kept).await;
    other.shutdown().await;
    gb.shutdown().await;
    let all = labels(&["a", "b"]);
    assert_eq!(held(&kept), all);
    until("the mirror holds what the kept one holds", &[&kept, &mirror], || held(&mirror) == all).await;
    kept.shutdown().await;
    ga.shutdown().await;
    until("the mirror takes over", &[&mirror], || mirror.is_primary()).await;
    assert_eq!(drain(&mirror).await, all, "after the failover: every item, once");
    mirror.shutdown().await;
    gc.shutdown().await;
}

/// A primary that died leaves its advertisement for up to three refreshes. The one that replaces it is alone, and says so.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_dead_primarys_advertisement_is_not_a_rival() {
    let ns = "ghost";
    let g = agent(mycelium::test_util::alloc_port(), &[]).await;
    let x = space(&g, ns, TupleRole::Primary, None).await;
    let live = format!("cap/{}/tuple/{ns}.primary", g.node_id());
    until("it advertises", &[&x], || g.kv().get(&live).is_some()).await;
    let ghost = format!("cap/{}/tuple/{ns}.primary", node(1));
    let _ = g.kv().set(ghost, g.kv().get(&live).unwrap());
    assert_eq!(resolved(&g, ns, "primary"), 2, "the dead one still resolves");
    while resolved(&g, ns, "primary") == 2 {
        assert_eq!(x.rivals(), RivalStats::default());
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    x.shutdown().await;
    g.shutdown().await;
}

/// Another primary's advertisement that comes and goes within a look counts for nothing, however often.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_primary_seen_on_one_look_is_not_a_rival() {
    let ns = "one-look";
    let p = ports_in_text_order(2);
    let ga = agent(p[0], &[]).await;
    let gb = agent(p[1], &[p[0]]).await;
    let refresh = Duration::from_secs(1);
    let x = space_at(&ga, ns, TupleRole::Primary, None, refresh).await;
    until("they have met", &[&x], || !ga.peers().is_empty() && !gb.peers().is_empty()).await;
    for _ in 0..5 {
        let ad = gb.capabilities().advertise_capability(Capability::new("tuple", format!("{ns}.primary")), refresh);
        until("it resolves", &[&x], || resolved(&ga, ns, "primary") == 2).await;
        tokio::time::sleep(Duration::from_millis(700)).await;
        drop(ad);
        until("it is gone", &[&x], || resolved(&ga, ns, "primary") == 1).await;
        tokio::time::sleep(Duration::from_millis(1_100)).await;
        assert_eq!(x.rivals(), RivalStats::default());
    }
    x.shutdown().await;
    gb.shutdown().await;
    ga.shutdown().await;
}

/// The published counters go when the node stops, and when it starts in any role: an earlier life that crashed left them.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_published_counters_do_not_outlive_their_node() {
    let g = agent(mycelium::test_util::alloc_port(), &[]).await;
    let keys = ["now", "detected"].map(|c| format!("sys/tuple/{}/left/rivals/{c}", g.node_id()));
    let write = || keys.iter().for_each(|k| assert!(g.kv().set(k.clone(), Bytes::from_static(b"1"))));
    write();
    let x = space(&g, "left", TupleRole::Client, None).await;
    assert!(keys.iter().all(|k| g.kv().get(k).is_none()), "after a start");
    write();
    x.shutdown().await;
    assert!(keys.iter().all(|k| g.kv().get(k).is_none()), "after a stop");
    g.shutdown().await;
}

/// A node with no space of its own whose clock runs `ahead`, writing all the time, until told to stop.
fn fast_node(peers: &[u16], ahead: Duration) -> (u16, impl FnOnce()) {
    let (port, peers) = (mycelium::test_util::alloc_port(), peers.to_vec());
    let (stop, stopped) = std::sync::mpsc::channel::<()>();
    let fast = std::thread::spawn(move || {
        mycelium::sim_seam::step_wall_clock_for_test(ahead.as_millis() as i64);
        tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap().block_on(async move {
            let g = agent(port, &peers).await;
            let _ad = g.capabilities().advertise_capability(Capability::new("some", "thing"), REFRESH);
            while stopped.try_recv().is_err() {
                let _ = g.kv().set("x/y", Bytes::from_static(b"z"));
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            g.shutdown().await;
        });
    });
    (port, move || {
        stop.send(()).unwrap();
        fast.join().unwrap();
    })
}

/// Another node's clock is ahead: the cluster's stamps follow it, and no advertisement resolves on a node whose clock is
/// right. No `Auto` node may take that for being alone, however far ahead: at 20 refreshes no advertisement resolves
/// anywhere, at 3.5 each does for a part of its refresh. When the clock is right again exactly one serves.
async fn a_clock_ahead(ns: &str, ahead: Duration) {
    let p = ports_in_text_order(3);
    let (h, stop) = fast_node(&p, ahead);
    tokio::time::sleep(Duration::from_millis(500)).await;
    let mut nodes = Vec::new();
    for i in 0..3 {
        let peers: Vec<u16> = p.iter().copied().filter(|q| *q != p[i]).chain([h]).collect();
        let g = agent(p[i], &peers).await;
        nodes.push((space(&g, ns, TupleRole::Auto, None).await, g));
        tokio::time::sleep(REFRESH / 3).await;
    }
    let primaries = || nodes.iter().filter(|(x, _)| x.is_primary()).count();
    let all = || nodes.iter().map(|(x, _)| dump(x)).collect::<Vec<_>>().join("\n");
    // Past twice the settle (4 s), where an election acts on the view it has.
    for _ in 0..140 {
        assert!(primaries() <= 1, "while the clock is ahead:\n{}", all());
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    stop();
    until("one serves once the clock is right", &nodes.iter().map(|(x, _)| x).collect::<Vec<_>>(), || primaries() == 1).await;
    for _ in 0..60 {
        assert_eq!(primaries(), 1, "after it:\n{}", all());
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    for (x, g) in &nodes {
        x.shutdown().await;
        g.shutdown().await;
    }
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_clock_far_ahead_never_makes_two_primaries() {
    a_clock_ahead("clock-far", REFRESH * 20).await;
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_clock_just_too_far_ahead_never_makes_two_primaries() {
    a_clock_ahead("clock-near", REFRESH * 7 / 2).await;
}

/// The same clock hides a living primary from its mirror, which must not promote beside it, and does once it is gone.
async fn a_clock_ahead_of_a_pair(ns: &str, ahead: Duration) {
    let p = ports_in_text_order(2);
    let ga = agent(p[0], &[]).await;
    let gb = agent(p[1], &[p[0]]).await;
    let a = space(&ga, ns, TupleRole::Primary, None).await;
    let b = space(&gb, ns, TupleRole::Secondary, None).await;
    until("a primary and its mirror", &[&a, &b], || resolved(&gb, ns, "primary") == 1 && resolved(&ga, ns, "secondary") == 1).await;
    tokio::time::sleep(REFRESH * 3).await;
    let (_, stop) = fast_node(&p, ahead);
    for _ in 0..140 {
        assert!(!b.is_primary(), "promoted while the clock is ahead:\n{}\n{}", dump(&a), dump(&b));
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    stop();
    until("it sees its primary again", &[&a, &b], || resolved(&gb, ns, "primary") == 1).await;
    tokio::time::sleep(REFRESH * 4).await;
    assert!(!b.is_primary(), "promoted after it: {}", dump(&b));
    a.shutdown().await;
    ga.shutdown().await;
    until("it promotes when the primary is gone", &[&b], || b.is_primary()).await;
    b.shutdown().await;
    gb.shutdown().await;
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_clock_far_ahead_promotes_no_mirror() {
    a_clock_ahead_of_a_pair("clock-pair-far", REFRESH * 20).await;
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_clock_just_too_far_ahead_promotes_no_mirror() {
    a_clock_ahead_of_a_pair("clock-pair-near", REFRESH * 7 / 2).await;
}

/// A primary that was killed left its advertisement, which still resolves when it comes back as a mirror; a primary sends
/// nothing to a node that seems to be one. Everything put from its return on must reach it.
async fn killed_primary_returns(ns: &str, back: TupleRole) {
    let refresh = Duration::from_secs(2);
    let p = ports_in_text_order(2);
    let ga = agent(p[0], &[]).await;
    let kept = space_at(&ga, ns, TupleRole::Primary, None, refresh).await;
    let live = format!("cap/{}/tuple/{ns}.primary", ga.node_id());
    until("it advertises", &[&kept], || ga.kv().get(&live).is_some()).await;
    let ghost = format!("cap/{}/tuple/{ns}.primary", node(p[1]));
    let _ = ga.kv().set(ghost, ga.kv().get(&live).unwrap());
    let gb = agent(p[1], &[p[0]]).await;
    let other = space_at(&gb, ns, back, None, refresh).await;
    let began = std::time::Instant::now();
    while began.elapsed() < refresh * 5 {
        put(&kept, &format!("{:05}", began.elapsed().as_millis())).await;
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(other.is_secondary(), "{}", dump(&other));
    tokio::time::sleep(refresh).await;
    let (have, all) = (held(&other), held(&kept));
    let missing: Vec<&String> = all.iter().filter(|x| !have.contains(x)).collect();
    assert!(missing.is_empty(), "{} of {} never reached the mirror: {missing:?}", missing.len(), all.len());
    other.shutdown().await;
    kept.shutdown().await;
    gb.shutdown().await;
    ga.shutdown().await;
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_primary_killed_and_back_misses_nothing() {
    killed_primary_returns("killed-auto", TupleRole::Auto).await;
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_primary_killed_and_back_as_a_secondary_misses_nothing() {
    killed_primary_returns("killed-secondary", TupleRole::Secondary).await;
}

/// A promotion first reads what it can from the last primary it heard, for up to 30 s. A primary that appears meanwhile
/// is one to mirror, not to promote beside.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_promotion_looks_again_after_its_last_read() {
    let ns = "looks-again";
    let p = ports_in_text_order(2);
    let ga = agent(p[0], &[]).await;
    let gb = agent(p[1], &[p[0]]).await;
    let a = space(&ga, ns, TupleRole::Primary, None).await;
    let b = space(&gb, ns, TupleRole::Secondary, None).await;
    until("mirrored", &[&a, &b], || resolved(&gb, ns, "primary") == 1 && resolved(&ga, ns, "secondary") == 1).await;
    tokio::time::sleep(REFRESH * 3).await;
    // Neither resolves the other, so nothing from the primary replaces the last one heard, below.
    drop(b.role_reg.lock().take());
    until("the mirror's advertisement is gone", &[&a, &b], || resolved(&ga, ns, "secondary") == 0).await;
    drop(a.primary_reg.lock().take());
    until("its advertisement is gone", &[&a, &b], || resolved(&gb, ns, "primary") == 0).await;
    // The last one heard is a node that does not answer: the read lasts until its call times out, 10 s.
    let began = std::time::Instant::now();
    while began.elapsed() < REFRESH * 5 {
        *b.last_heartbeat_sender.lock() = Some(node(1));
        b.mirror_gap.store(true, Ordering::Release);
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
    assert!(!b.is_primary(), "still reading");
    let ad = || ga.capabilities().advertise_capability(Capability::new("tuple", format!("{ns}.primary")), REFRESH);
    *a.primary_reg.lock() = Some(ad());
    until("the primary is seen again", &[&a, &b], || resolved(&gb, ns, "primary") == 1).await;
    assert!(!b.is_primary(), "seen before the read ended");
    tokio::time::sleep(Duration::from_secs(12)).await;
    assert!(b.is_secondary() && !b.is_primary(), "promoted beside a primary it sees: {}", dump(&b));
    // It watches again: the primary's end is still its turn.
    a.shutdown().await;
    ga.shutdown().await;
    until("it promotes when the primary is gone", &[&b], || b.is_primary()).await;
    b.shutdown().await;
    gb.shutdown().await;
}
