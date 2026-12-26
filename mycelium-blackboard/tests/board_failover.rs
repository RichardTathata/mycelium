//! WS-G / G3 · Phase 3 (Gate G-G3.3): emergent primary/secondary failover.
//!
//! A fact posted to the primary is live-replicated to the secondary; the primary claims it
//! (in-flight, NOT acked); the primary is killed; the secondary promotes when the primary's
//! capability evaporates; and the in-flight claim **survives** — the fact re-queues on the new
//! primary and is re-claimable (at-least-once: a claimer that drops mid-work does not strand the
//! finite fact). Also covers the `Auto` election — that it settles on one primary that serves, and
//! (P10) that two rings over the same candidates do not both elect the same node.

use bytes::Bytes;
use mycelium::{GossipAgent, GossipConfig, NodeId};
use mycelium_blackboard::{Blackboard, BoardConfig, BoardRole, Predicate};
use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

/// The core's bind-verified, process-unique loopback allocator (`mycelium::test_util::alloc_port`,
/// the `test-util` feature) — retires the old bind-:0-and-drop TOCTOU flake class.
fn alloc_port() -> u16 {
    mycelium::test_util::alloc_port()
}

fn alloc_two_sorted_ports() -> (u16, u16) {
    loop {
        let (a, b) = (alloc_port(), alloc_port());
        if a != b {
            return (a.min(b), a.max(b));
        }
    }
}

async fn start_agent(port: u16, bootstrap: Option<u16>) -> Arc<GossipAgent> {
    let id = NodeId::new("127.0.0.1", port).expect("node id");
    let mut cfg = GossipConfig::default();
    cfg.bind_port = port;
    cfg.health_check_max_jitter_ms = 50;
    cfg.bootstrap_peers = bootstrap
        .map(|b| vec![NodeId::new("127.0.0.1", b).expect("bootstrap id")])
        .unwrap_or_default();
    // Failover hinges on capability-evaporation timing on a small loopback cluster; pin the
    // legacy failure detector for determinism (as the tuple-space failover tests do).
    cfg.swim_failure_detector = false;
    let agent = Arc::new(GossipAgent::new(id, cfg));
    agent.start().await.expect("agent start");
    agent
}

async fn wait_peered(agents: &[&Arc<GossipAgent>]) {
    for _ in 0..400 {
        if agents.iter().all(|a| !a.peers().is_empty()) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("agents never peered");
}

fn bb_cfg(ns: &str, role: BoardRole) -> BoardConfig {
    let mut board = BoardConfig::default();
    board.namespace = Arc::from(ns);
    board.role = role;
    board.persist = false;
    board.cap_refresh = Duration::from_secs(1);
    board.claim_timeout_secs = 300;
    board
}

fn surplus() -> BTreeMap<String, String> {
    BTreeMap::from([("kind".to_string(), "surplus".to_string()), ("feeder".to_string(), "4".to_string())])
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn inflight_claim_survives_primary_failover() {
    let (p_lo, p_hi) = alloc_two_sorted_ports();
    let agent_a = start_agent(p_lo, None).await; // primary (lower port)
    let agent_b = start_agent(p_hi, Some(p_lo)).await; // secondary
    wait_peered(&[&agent_a, &agent_b]).await;

    let bb_a = Blackboard::new(Arc::clone(&agent_a), bb_cfg("microgrid", BoardRole::Primary)).await.unwrap();
    let bb_b = Blackboard::new(Arc::clone(&agent_b), bb_cfg("microgrid", BoardRole::Secondary)).await.unwrap();

    // Let the secondary discover the primary + sync, and the primary see it: a fact posted before is not replicated to it.
    tokio::time::sleep(Duration::from_secs(2)).await;
    let mirror = mycelium::CapFilter::new("blackboard", "microgrid.secondary");
    wait_for("the primary to see its mirror", || !agent_a.capabilities().resolve(&mirror).is_empty()).await;

    // Post a finite surplus fact; give live replication time to reach the mirror.
    let _id = bb_a.post(surplus(), Bytes::from("3.2 kWh")).await.unwrap();
    tokio::time::sleep(Duration::from_secs(1)).await;

    // The primary claims it (in-flight, NOT acked — a Claim is not replicated).
    let pred = Predicate::new().eq("kind", "surplus");
    let claimed = bb_a.claim(&pred).await.unwrap().expect("primary claims the fact");
    assert_eq!(claimed.payload.as_ref(), b"3.2 kWh");

    // Kill the primary. Its capability evaporates; the secondary promotes.
    bb_a.shutdown().await;
    agent_a.shutdown().await;

    // The in-flight claim re-queues on the promoted secondary and is re-claimable.
    let mut recovered = None;
    for _ in 0..120 {
        if let Ok(Some(f)) = bb_b.claim(&pred).await {
            recovered = Some(f);
            break;
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    let f = recovered.unwrap_or_else(|| panic!("G-G3.3: the in-flight claim must survive failover and be re-claimable:\n{}", state("microgrid", &[(&agent_b, &bb_b)])));
    assert_eq!(f.payload.as_ref(), b"3.2 kWh", "the same finite fact survives under its payload");

    // And acking it on the new primary terminates it (no resurrection).
    bb_b.ack(f.id).await.unwrap();
    assert!(bb_b.claim(&pred).await.unwrap().is_none(), "an acked fact does not re-serve");

    bb_b.shutdown().await;
    agent_b.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn auto_election_settles_on_one_primary_that_serves() {
    let (p_lo, p_hi) = alloc_two_sorted_ports();
    let agent_lo = start_agent(p_lo, None).await;
    let agent_hi = start_agent(p_hi, Some(p_lo)).await;
    wait_peered(&[&agent_lo, &agent_hi]).await;

    let bb_lo = Blackboard::new(Arc::clone(&agent_lo), bb_cfg("elect", BoardRole::Auto)).await.unwrap();
    let bb_hi = Blackboard::new(Arc::clone(&agent_hi), bb_cfg("elect", BoardRole::Auto)).await.unwrap();

    // After the settle window, exactly one primary exists and serves. *Which* node wins is the
    // ring's negotiated election rule's business and is asserted separately, by the P10 test below
    // — this one is about the ring settling at all.
    let pred = Predicate::new();
    let mut posted = false;
    for _ in 0..120 {
        // A client post resolves the elected primary; once election settles, this succeeds.
        if bb_lo.post(surplus(), Bytes::from("x")).await.is_ok() {
            posted = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    assert!(posted, "an Auto cluster must elect a primary that serves posts:\n{}", state("elect", &[(&agent_lo, &bb_lo), (&agent_hi, &bb_hi)]));
    // The elected primary serves the fact to a reader on either node.
    let mut seen = false;
    for _ in 0..40 {
        if bb_hi.read(&pred).await.map(|v| !v.is_empty()).unwrap_or(false) {
            seen = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    assert!(seen, "the elected primary serves reads to the other node:\n{}", state("elect", &[(&agent_lo, &bb_lo), (&agent_hi, &bb_hi)]));

    bb_lo.shutdown().await;
    bb_hi.shutdown().await;
    agent_lo.shutdown().await;
    agent_hi.shutdown().await;
}

/// Audit 2026-07-15 pass 3: a secondary that starts before the primary's advertisement has
/// propagated must NOT promote — "evaporated" means *was there, then gone*; never-seen is startup
/// lag. The pre-fix blackboard watch promoted after two empty resolves with neither a seen-primary
/// gate nor an orphan grace, creating a split-brain primary that never demoted. Ported from the
/// tuple-space guard (`secondary_startup_lag_is_not_evaporation`).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn secondary_startup_lag_is_not_evaporation() {
    let fast = |ns: &str, role| { let mut board = bb_cfg(ns, role); board.cap_refresh = Duration::from_millis(300); board };
    let (pa, pb) = alloc_two_sorted_ports();
    let a1 = start_agent(pa, None).await;
    let a2 = start_agent(pb, Some(pa)).await;
    wait_peered(&[&a1, &a2]).await;

    // Secondary first, with no primary anywhere on the ring.
    let bb2 = Blackboard::new(Arc::clone(&a2), fast("lag", BoardRole::Secondary)).await.unwrap();

    // Past the pre-fix ~2×cap_refresh promotion point, well inside the 10-tick orphan grace.
    tokio::time::sleep(Duration::from_millis(300 * 4)).await;
    assert!(!bb2.is_primary(), "secondary promoted on startup propagation lag (never saw a primary)");

    // Primary appears late — the secondary must see it and stay secondary.
    let bb1 = Blackboard::new(Arc::clone(&a1), fast("lag", BoardRole::Primary)).await.unwrap();
    tokio::time::sleep(Duration::from_millis(300 * 4)).await;
    assert!(!bb2.is_primary(), "secondary promoted despite a live primary");
    assert!(bb2.is_secondary(), "secondary lost its role");

    bb1.shutdown().await;
    bb2.shutdown().await;
    a2.shutdown().await;
    a1.shutdown().await;
}

/// Audit 2026-07-15 pass 3: bounded availability for the genuine orphan — a secondary whose primary
/// NEVER appears (dead before this process started) must still promote once the orphan grace
/// (10 × cap_refresh) expires, not wait forever. Ported from the tuple-space
/// `never_seen_primary_promotes_after_orphan_grace`.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn never_seen_primary_promotes_after_orphan_grace() {
    let fast = |ns: &str, role| { let mut board = bb_cfg(ns, role); board.cap_refresh = Duration::from_millis(300); board };
    let (pa, pb) = alloc_two_sorted_ports();
    let a1 = start_agent(pa, None).await;
    let a2 = start_agent(pb, Some(pa)).await;
    wait_peered(&[&a1, &a2]).await;

    let bb2 = Blackboard::new(Arc::clone(&a2), fast("orph", BoardRole::Secondary)).await.unwrap();

    // Grace ≈ 10 × 300 ms = 3 s; poll well past it.
    let mut promoted = false;
    for _ in 0..40 {
        if bb2.is_primary() { promoted = true; break; }
        tokio::time::sleep(Duration::from_millis(300)).await;
    }
    assert!(promoted, "orphaned secondary never promoted (availability hole):\n{}", state("orph", &[(&a2, &bb2)]));

    bb2.shutdown().await;
    a2.shutdown().await;
    a1.shutdown().await;
}

/// **The P10 fix, end to end.** Two rings, the same three candidates — and they must not both
/// elect the same node.
///
/// Under the old rule (*lowest candidate node id wins*) this test could not have passed: every
/// ring applies the same ordering to the same candidates, so every ring returns the same winner,
/// and a fleet running several companions puts every single-writer job on one node — a coordinator
/// nobody declared (`docs/design/legible-emergence-taxonomy.md`, P10).
///
/// The namespaces are **chosen at runtime** rather than hard-coded: the test asks
/// `mycelium::election` which two rings this particular set of ports lands on different nodes, then
/// runs those two. That keeps the assertion exact and deterministic — it compares against the
/// winner the rule names, not against a hope — where a fixed pair of names would be a coin flip on
/// whatever ports the allocator handed out.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_rings_over_the_same_candidates_do_not_elect_the_same_node() {
    use mycelium::capability::CapFilter;
    use mycelium::election::{winner, Rule};

    let ports: Vec<u16> = (0..3).map(|_| alloc_port()).collect();
    let ids: Vec<NodeId> = ports.iter().map(|p| NodeId::new("127.0.0.1", *p).unwrap()).collect();

    // Find two rings this candidate set splits between different nodes.
    let ring_of = |ns: &str| format!("blackboard/{ns}.primary");
    let mut pair: Option<(String, String, NodeId, NodeId)> = None;
    'outer: for i in 0..40 {
        for j in (i + 1)..40 {
            let (a, b) = (format!("ring-{i}"), format!("ring-{j}"));
            let wa = winner(&ring_of(&a), &ids, Rule::Rendezvous).unwrap().clone();
            let wb = winner(&ring_of(&b), &ids, Rule::Rendezvous).unwrap().clone();
            if wa != wb {
                pair = Some((a, b, wa, wb));
                break 'outer;
            }
        }
    }
    let (ns_a, ns_b, want_a, want_b) = pair.expect("some two rings must split three candidates");

    let agents: Vec<Arc<GossipAgent>> = {
        let mut v = Vec::new();
        for (i, p) in ports.iter().enumerate() {
            v.push(start_agent(*p, if i == 0 { None } else { Some(ports[0]) }).await);
        }
        v
    };
    wait_peered(&agents.iter().collect::<Vec<_>>()).await;

    // Every node is a candidate in BOTH rings — the homogeneous fleet that concentrates.
    let mut boards = Vec::new();
    for agent in &agents {
        for ns in [&ns_a, &ns_b] {
            boards.push(Blackboard::new(Arc::clone(agent), bb_cfg(ns, BoardRole::Auto)).await.unwrap());
        }
    }

    // Poll until both rings have settled on exactly one primary each.
    let primary_of = |ns: &str| -> Option<NodeId> {
        let f = CapFilter::new("blackboard", format!("{ns}.primary"));
        let found = agents[0].capabilities().resolve(&f);
        (found.len() == 1).then(|| found[0].0.clone())
    };
    let mut got: Option<(NodeId, NodeId)> = None;
    for _ in 0..160 {
        if let (Some(a), Some(b)) = (primary_of(&ns_a), primary_of(&ns_b)) {
            got = Some((a, b));
            break;
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    // What each node sees, when a ring has none or two: which of the two it was is the whole diagnosis.
    let seen: Vec<String> = [&ns_a, &ns_b]
        .iter()
        .flat_map(|ns| boards.iter().filter(|b| b.namespace().as_ref() == ns.as_str()).zip(&agents).map(move |(b, a)| format!("{ns}: {}", state(ns, &[(a, b)]))))
        .collect();
    let (got_a, got_b) = got.unwrap_or_else(|| panic!("both rings must elect one primary (want {want_a}, {want_b}):\n{}", seen.join("\n")));

    assert_eq!(got_a, want_a, "ring {ns_a} must land where the rendezvous rule says");
    assert_eq!(got_b, want_b, "ring {ns_b} must land where the rendezvous rule says");
    assert_ne!(got_a, got_b, "two rings over one candidate set must not hand both jobs to one node");

    for b in boards.drain(..) {
        b.shutdown().await;
    }
    for a in agents {
        a.shutdown().await;
    }
}

// ── ER6 (R11-01, R11-04): a promoted board does not bring back, or reuse, what was completed ──

fn temp_wal(name: &str) -> std::path::PathBuf {
    let p = std::env::temp_dir().join(format!("mbb-failover-{}-{name}.wal", std::process::id()));
    let _ = std::fs::remove_file(&p);
    p
}

fn persist_cfg(ns: &str, role: BoardRole, wal: &std::path::Path) -> BoardConfig {
    let mut board = bb_cfg(ns, role);
    board.persist = true;
    board.wal_path = wal.to_path_buf();
    board.checkpoint_every = 1;
    board.cap_refresh = Duration::from_millis(500);
    board
}

fn item(label: &str) -> BTreeMap<String, String> {
    BTreeMap::from([("item".to_string(), label.to_string())])
}

async fn wait_for(what: &str, cond: impl Fn() -> bool) {
    for _ in 0..400 {
        if cond() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("timed out waiting for {what}");
}

/// The marker reaches this WAL only through the mirror's own append (a replicated or snapshot `Post`).
fn wal_holds(wal: &std::path::Path, marker: &str) -> bool {
    std::fs::read(wal).is_ok_and(|b| b.windows(marker.len()).any(|w| w == marker.as_bytes()))
}

async fn claim_and_ack(bb: &Arc<Blackboard>, label: &str) -> u64 {
    let f = bb.claim(&Predicate::new().eq("item", label)).await.unwrap().expect("claimable");
    bb.ack(f.id).await.unwrap();
    f.id
}

/// R11-01: a persistent mirror holds fact R, goes away; the primary acks R and posts M; the mirror
/// returns from its own WAL, syncs (M arrives), and promotes. R was completed: it must not be
/// claimable on the new primary, and M must be.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_returning_mirror_retires_facts_completed_during_its_absence() {
    let (p_lo, p_hi) = alloc_two_sorted_ports();
    let a = start_agent(p_lo, None).await;
    let b = start_agent(p_hi, Some(p_lo)).await;
    wait_peered(&[&a, &b]).await;
    let (pwal, mwal) = (temp_wal("r1101-primary"), temp_wal("r1101-mirror"));
    let primary = Blackboard::new(Arc::clone(&a), persist_cfg("r1101", BoardRole::Primary, &pwal)).await.unwrap();
    let retired = primary.post(item("done-while-away"), Bytes::from("done-while-away")).await.unwrap();

    let mirror = Blackboard::new(Arc::clone(&b), persist_cfg("r1101", BoardRole::Secondary, &mwal)).await.unwrap();
    wait_for("the fact in the mirror's WAL", || wal_holds(&mwal, "done-while-away")).await;
    mirror.shutdown().await;
    drop(mirror);
    let secondaries = mycelium::CapFilter::new("blackboard", "r1101.secondary");
    wait_for("the primary sees no secondary", || a.capabilities().resolve(&secondaries).is_empty()).await;
    // A node that asked to sync is replicated to for two `cap_refresh` more. Past that, only its sync can bring what follows.
    tokio::time::sleep(Duration::from_millis(1_300)).await;

    assert_eq!(claim_and_ack(&primary, "done-while-away").await, retired);
    let marker = primary.post(item("posted-while-away"), Bytes::from("posted-while-away")).await.unwrap();

    let returning = Blackboard::new(Arc::clone(&b), persist_cfg("r1101", BoardRole::Secondary, &mwal)).await.unwrap();
    wait_for("the snapshot in the returning mirror's WAL", || wal_holds(&mwal, "posted-while-away")).await;
    // The sync applies what it brings before it retires what was completed.
    wait_for("the sync to retire the completed fact", || returning.mirror_retired() == 1).await;
    assert!(!returning.is_primary());
    primary.shutdown().await;
    a.shutdown().await;
    wait_for("the returning mirror promotes", || returning.is_primary()).await;

    let live: Vec<u64> = returning.read(&Predicate::new()).await.unwrap().iter().map(|f| f.id).collect();
    assert!(live.contains(&marker), "the fact posted while the mirror was away survives: {live:?}");
    let again = returning.claim(&Predicate::new().eq("item", "done-while-away")).await.unwrap();
    assert!(again.is_none(), "fact {retired} was acked on the old primary and is claimable again: {again:?}");

    returning.shutdown().await;
    b.shutdown().await;
    drop(returning);
    let _ = std::fs::remove_file(&pwal);
    let _ = std::fs::remove_file(&mwal);
}

/// R11-04: a mirror whose store's id space is older than the primary's (ER3 masks this only when the
/// mirror's store is the younger) syncs one live fact after the primary acked two higher ids, then
/// promotes. Its next id must be above every id the primary issued — and stay so across a reopen.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_new_mirror_preserves_the_highest_allocated_fact_id_on_promotion() {
    let (p_lo, p_hi) = alloc_two_sorted_ports();
    let a = start_agent(p_lo, None).await;
    let b = start_agent(p_hi, Some(p_lo)).await;
    wait_peered(&[&a, &b]).await;
    let (pwal, mwal) = (temp_wal("r1104-primary"), temp_wal("r1104-mirror"));
    // The mirror node's store has history from before the primary's store was created.
    {
        let old = mycelium_blackboard::BoardStore::persistent(&mwal, 1).unwrap();
        let id = old.post(item("older-life"), Bytes::new()).unwrap();
        old.claim(&Predicate::new()).unwrap();
        old.ack(id).unwrap();
    }
    let primary = Blackboard::new(Arc::clone(&a), persist_cfg("r1104", BoardRole::Primary, &pwal)).await.unwrap();
    let marker = primary.post(item("kept"), Bytes::from("kept")).await.unwrap();
    let _first = primary.post(item("first"), Bytes::from("first")).await.unwrap();
    let _last = primary.post(item("last"), Bytes::from("last")).await.unwrap();
    claim_and_ack(&primary, "first").await;
    let last = claim_and_ack(&primary, "last").await;

    let mirror = Blackboard::new(Arc::clone(&b), persist_cfg("r1104", BoardRole::Secondary, &mwal)).await.unwrap();
    wait_for("the live fact in the mirror's WAL", || wal_holds(&mwal, "kept")).await;
    primary.shutdown().await;
    a.shutdown().await;
    wait_for("the mirror promotes", || mirror.is_primary()).await;
    let ids: Vec<u64> = mirror.read(&Predicate::new().eq("item", "kept")).await.unwrap().iter().map(|f| f.id).collect();
    assert_eq!(ids, vec![marker]);
    let next = mirror.post(item("new-after-promotion"), Bytes::new()).await.unwrap();
    assert!(next > last, "the promoted board issued {next}, at or below {last}, an id the old primary acked");

    mirror.shutdown().await;
    b.shutdown().await;
    drop(mirror);
    let mut reopened = None;
    for _ in 0..40 {
        if let Ok(s) = mycelium_blackboard::BoardStore::persistent(&mwal, 1) {
            reopened = Some(s);
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let reopened = reopened.expect("the promoted board's WAL reopens");
    let after = reopened.post(item("after-reopen"), Bytes::new()).unwrap();
    assert!(after > next, "the reopened board issued {after}, at or below {next}");
    drop(reopened);
    let _ = std::fs::remove_file(&pwal);
    let _ = std::fs::remove_file(&mwal);
}

// ── Issue #1176: the first election, and two primaries ─────────────────────────────────────────────

/// An agent that keeps its KV on disk under `dir` when given.
async fn agent_with(port: u16, peers: &[u16], dir: Option<&std::path::Path>) -> Arc<GossipAgent> {
    agent_backing_off(port, peers, dir, 5).await
}

/// [`agent_with`] at a given reconnect backoff, in seconds.
async fn agent_backing_off(port: u16, peers: &[u16], dir: Option<&std::path::Path>, backoff: u64) -> Arc<GossipAgent> {
    let id = |p: u16| NodeId::new("127.0.0.1", p).unwrap();
    let mut cfg = GossipConfig::default();
    cfg.bind_port = port;
    cfg.health_check_max_jitter_ms = 50;
    cfg.swim_failure_detector = false;
    cfg.bootstrap_peers = peers.iter().map(|p| id(*p)).collect();
    cfg.reconnect_backoff_secs = backoff;
    cfg.persistence = dir.map(mycelium::config::PersistenceConfig::new);
    let agent = Arc::new(GossipAgent::new(id(port), cfg));
    agent.start().await.expect("agent start");
    agent
}

/// `n` ports, the one the ring elects first.
fn ranked_ports(ns: &str, n: usize) -> Vec<u16> {
    let ids: Vec<NodeId> = (0..n).map(|_| NodeId::new("127.0.0.1", alloc_port()).unwrap()).collect();
    let ring = format!("blackboard/{ns}.primary");
    mycelium::election::rank(&ring, &ids, mycelium::election::Rule::CURRENT)
        .into_iter()
        .map(|n| n.to_string().rsplit(':').next().unwrap().parse().unwrap())
        .collect()
}

fn resolved(a: &GossipAgent, ns: &str, role: &str) -> Vec<String> {
    let f = mycelium::CapFilter::new("blackboard", format!("{ns}.{role}"));
    a.capabilities().resolve(&f).into_iter().map(|(n, _)| n.to_string()).collect()
}

fn state(ns: &str, nodes: &[(&Arc<GossipAgent>, &Arc<Blackboard>)]) -> String {
    let of = |a: &GossipAgent| ["primary", "secondary", "candidate"].map(|r| format!("{r} {:?}", resolved(a, ns, r))).join(", ");
    nodes
        .iter()
        .map(|(a, x)| format!("{} primary={} secondary={} {:?}; resolves {}", a.node_id(), x.is_primary(), x.is_secondary(), x.rivals(), of(a)))
        .collect::<Vec<_>>()
        .join("\n")
}

/// Two `Auto` primaries that elected before they could see each other: once a third node connects them, each counts the
/// other for as long as both serve; a primary that is alone counts none. They stay two — that is the known gap.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_primaries_that_meet_are_counted() {
    let ns = "met";
    let cfg = || { let mut c = bb_cfg(ns, BoardRole::Auto); c.cap_refresh = Duration::from_millis(400); c };
    let ports = [alloc_port(), alloc_port(), alloc_port()];
    let a = agent_with(ports[0], &[], None).await;
    let b = agent_with(ports[1], &[], None).await;
    let xa = Blackboard::new(Arc::clone(&a), cfg()).await.unwrap();
    let xb = Blackboard::new(Arc::clone(&b), cfg()).await.unwrap();
    let both = [(&a, &xa), (&b, &xb)];
    let wait = async |what: &str, cond: &dyn Fn() -> bool| {
        for _ in 0..300 {
            if cond() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        panic!("not within 30 s: {what}\n{}", state(ns, &both));
    };
    wait("each elects itself while it sees no other", &|| xa.is_primary() && xb.is_primary()).await;
    tokio::time::sleep(Duration::from_millis(1_500)).await;
    let none = mycelium::election::RivalStats::default();
    assert_eq!((xa.rivals(), xb.rivals()), (none, none), "neither has met another:\n{}", state(ns, &both));

    let c = agent_with(ports[2], &[ports[0], ports[1]], None).await;
    // One split can be more than one episode, if a view flickers.
    let counted = |r: mycelium::election::RivalStats| r.rivals == 1 && r.detected >= 1;
    wait("each counts the other", &|| counted(xa.rivals()) && counted(xb.rivals())).await;
    xb.shutdown().await;
    wait("one is left, and the episode is over", &|| xa.rivals().rivals == 0).await;
    assert!(xa.rivals().detected >= 1);
    xa.shutdown().await;
    for g in [a, b, c] {
        g.shutdown().await;
    }
}

/// A node restarted under its old address is sent nothing until its peers dial it again, though its own dial works. It
/// must not elect itself meanwhile beside a primary it cannot see — nor take the advertisements its own log restores
/// from the life before for a peer that was heard.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_restarted_candidate_waits_until_it_hears_a_peer() {
    restarted_candidate("deaf", false).await;
}

/// The same, where one node it reaches at once knows of no primary: hearing that one is not enough, and the settle
/// outlasts the backoff of the peers that do know.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_restarted_candidate_does_not_settle_for_the_first_peer_it_hears() {
    restarted_candidate("half-deaf", true).await;
}

async fn restarted_candidate(ns: &str, stranger: bool) {
    let cfg = || { let mut c = bb_cfg(ns, BoardRole::Auto); c.cap_refresh = Duration::from_millis(400); c };
    let dir = std::env::temp_dir().join(format!("mycelium-blackboard-{ns}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let ports = ranked_ports(ns, 2);
    let hub_port = alloc_port();
    let hub = agent_with(hub_port, &[], None).await;
    let a = agent_with(ports[1], &[hub_port], None).await;
    let b = agent_with(ports[0], &[hub_port], Some(&dir)).await;
    wait_peered(&[&hub, &a, &b]).await;
    let xa = Blackboard::new(Arc::clone(&a), cfg()).await.unwrap();
    // It has heard nobody either (the others advertise nothing), so it elects at the bound, 20 s.
    for _ in 0..800 {
        if xa.is_primary() && !resolved(&b, ns, "primary").is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(xa.is_primary() && !resolved(&b, ns, "primary").is_empty(), "{}", state(ns, &[(&a, &xa)]));
    b.shutdown().await;
    drop(b);
    // The hub notices, and backs off.
    tokio::time::sleep(Duration::from_secs(1)).await;

    let stranger_port = alloc_port();
    let d = agent_with(stranger_port, &[], None).await;
    let _ad = d.capabilities().advertise_capability(mycelium::Capability::new("some", "thing"), Duration::from_millis(400));
    let peers = if stranger { vec![hub_port, stranger_port] } else { vec![hub_port] };
    let b = agent_with(ports[0], &peers, Some(&dir)).await;
    let own = format!("cap/{}/", b.node_id());
    assert!(b.kv().scan_prefix("cap/").iter().any(|(k, _)| !k.starts_with(&own)), "its log restores another node's advertisement");
    let xb = Blackboard::new(Arc::clone(&b), cfg()).await.unwrap();
    for _ in 0..200 {
        assert!(!xb.is_primary(), "it elected itself beside a living primary:\n{}", state(ns, &[(&a, &xa), (&b, &xb)]));
        if xb.is_secondary() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(xb.is_secondary(), "{}", state(ns, &[(&a, &xa), (&b, &xb)]));
    xb.shutdown().await;
    xa.shutdown().await;
    for g in [b, a, d, hub] {
        g.shutdown().await;
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// The only peer a candidate was given starts after the candidate's settle, 4 s, and before the bound, 8 s; that peer
/// knows the primary. The candidate waits for it — though its own log restores an advertisement from an earlier life.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_candidate_waits_past_its_settle_for_the_peer_it_was_given() {
    let ns = "late-peer";
    let cfg = || { let mut c = bb_cfg(ns, BoardRole::Auto); c.cap_refresh = Duration::from_millis(400); c };
    let dir = std::env::temp_dir().join(format!("mycelium-blackboard-{ns}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let ports = ranked_ports(ns, 2);
    let hub_port = alloc_port();
    let a = agent_with(ports[1], &[], None).await;
    let xa = Blackboard::new(Arc::clone(&a), cfg()).await.unwrap();
    {
        let earlier = agent_backing_off(ports[0], &[], Some(&dir), 2).await;
        assert!(earlier.kv().set("cap/127.0.0.1:1/some/thing", Bytes::from_static(b"of an earlier life")));
        tokio::time::sleep(Duration::from_millis(500)).await;
        earlier.shutdown().await;
    }
    let b = agent_backing_off(ports[0], &[hub_port], Some(&dir), 2).await;
    assert!(b.kv().get("cap/127.0.0.1:1/some/thing").is_some(), "its log restores another node's advertisement");
    let xb = Blackboard::new(Arc::clone(&b), cfg()).await.unwrap();
    let begun = std::time::Instant::now();
    let mut hub = None;
    while begun.elapsed() < Duration::from_secs(20) && !xb.is_secondary() {
        if hub.is_none() && begun.elapsed() >= Duration::from_secs(5) {
            hub = Some(agent_with(hub_port, &[ports[0], ports[1]], None).await);
        }
        assert!(!xb.is_primary(), "{:?} on, it elected itself beside a living primary:\n{}", begun.elapsed(), state(ns, &[(&a, &xa), (&b, &xb)]));
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(xb.is_secondary(), "{}", state(ns, &[(&a, &xa), (&b, &xb)]));
    xb.shutdown().await;
    xa.shutdown().await;
    for g in [Some(b), Some(a), hub].into_iter().flatten() {
        g.shutdown().await;
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// A seed is given no peers, but one that a peer has found has somebody to hear: it does not elect at its settle, 4 s, on
/// its own silence. Here the peer names a primary after that, and before the bound, 8 s.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_seed_that_a_peer_has_found_waits_to_hear_it() {
    let ns = "seed";
    let ports = [alloc_port(), alloc_port()];
    let seed = agent_backing_off(ports[0], &[], None, 1).await;
    let peer = agent_with(ports[1], &[ports[0]], None).await;
    wait_peered(&[&seed, &peer]).await;
    let refresh = Duration::from_secs(2);
    let x = Blackboard::new(Arc::clone(&seed), { let mut c = bb_cfg(ns, BoardRole::Auto); c.cap_refresh = refresh; c }).await.unwrap();
    let begun = std::time::Instant::now();
    let mut ad = None;
    while begun.elapsed() < Duration::from_secs(20) && !x.is_secondary() {
        if ad.is_none() && begun.elapsed() >= Duration::from_secs(5) {
            let primary = mycelium::Capability::new("blackboard", format!("{ns}.primary"));
            ad = Some(peer.capabilities().advertise_capability(primary, refresh));
        }
        assert!(!x.is_primary(), "{:?} on, it elected itself beside its peer's primary:\n{}", begun.elapsed(), state(ns, &[(&seed, &x)]));
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(x.is_secondary(), "{}", state(ns, &[(&seed, &x)]));
    x.shutdown().await;
    peer.shutdown().await;
    seed.shutdown().await;
}

/// A candidate that comes into view just before the first election makes the electing node look once more, though it
/// would win against it: others may be arriving with it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_election_waits_for_a_view_that_holds_still() {
    let ns = "moving";
    let refresh = Duration::from_secs(2);
    let cfg = || { let mut c = bb_cfg(ns, BoardRole::Auto); c.cap_refresh = refresh; c };
    let ports = ranked_ports(ns, 2);
    let a = agent_backing_off(ports[0], &[], None, 1).await;
    let b = agent_with(ports[1], &[ports[0]], None).await;
    wait_peered(&[&a, &b]).await;
    let xa = Blackboard::new(Arc::clone(&a), cfg()).await.unwrap();
    // The settle is 4 s, the last look before its end at 2 s.
    tokio::time::sleep(Duration::from_millis(2_800)).await;
    let xb = Blackboard::new(Arc::clone(&b), cfg()).await.unwrap();
    let mut arrived = None;
    let mut elected = None;
    for _ in 0..1_000 {
        if arrived.is_none() && resolved(&a, ns, "candidate").len() == 2 {
            arrived = Some(std::time::Instant::now());
        }
        if xa.is_primary() {
            elected = Some(std::time::Instant::now());
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let (Some(arrived), Some(elected)) = (arrived, elected) else { panic!("no election:\n{}", state(ns, &[(&a, &xa), (&b, &xb)])) };
    let held = elected.duration_since(arrived);
    assert!(held >= Duration::from_millis(1_700), "it elected {held:?} after a candidate arrived:\n{}", state(ns, &[(&a, &xa), (&b, &xb)]));
    xb.shutdown().await;
    xa.shutdown().await;
    b.shutdown().await;
    a.shutdown().await;
}

/// A node whose only peer never answers still serves, within twice the settle, which twice the reconnect backoff
/// sets here.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_candidate_whose_peer_never_answers_serves_in_the_end() {
    let ns = "alone";
    let a = agent_with(alloc_port(), &[alloc_port()], None).await;
    let x = Blackboard::new(Arc::clone(&a), { let mut c = bb_cfg(ns, BoardRole::Auto); c.cap_refresh = Duration::from_millis(400); c }).await.unwrap();
    let begun = std::time::Instant::now();
    tokio::time::sleep(Duration::from_secs(4)).await;
    assert!(!x.is_primary(), "it has heard nobody, and the bound has not passed");
    // Twice the settle of 2 × 5 s.
    while !x.is_primary() && begun.elapsed() < Duration::from_secs(40) {
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(x.is_primary(), "{}", state(ns, &[(&a, &x)]));
    x.shutdown().await;
    a.shutdown().await;
}
