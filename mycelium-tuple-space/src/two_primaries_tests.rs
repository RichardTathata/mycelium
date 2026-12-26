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
    let (raw, _, _) = store.state_chunk(0, usize::MAX, usize::MAX);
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

/// A candidate counts itself, whether or not its own advertisement resolves — which it does not while the node's hybrid
/// clock runs further ahead of its wall clock than an advertisement may be. It waited for ever with no role, and the
/// namespace with no primary once the other node died. Here the advertisement is simply gone.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_candidate_that_does_not_resolve_itself_still_serves() {
    let g = agent(mycelium::test_util::alloc_port(), &[]).await;
    let x = space(&g, "unseen", TupleRole::Auto, None).await;
    until("it is a candidate", &[&x], || x.role_reg.lock().is_some()).await;
    drop(x.role_reg.lock().take());
    until("it serves", &[&x], || x.is_primary()).await;
    x.shutdown().await;
    g.shutdown().await;
}
