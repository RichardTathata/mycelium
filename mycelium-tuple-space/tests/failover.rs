//! Phase 2 resilience: live replication to a secondary, capability-TTL
//! failure detection, promotion with id preservation, and the emergent Auto
//! election (the ring's negotiated rule picks one, loser becomes secondary).

use bytes::Bytes;
use mycelium::{GossipAgent, GossipConfig, NodeId};
use mycelium_tuple_space::{TupleConfig, TupleRole, TupleSpace};
use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;

/// A free ephemeral port (kernel-assigned), avoiding the PID-derived fixed-port collisions that
/// flaked under parallel CI / re-runs (lingering TIME_WAIT sockets, two test processes landing on
/// the same `pid % 400` base) — retired here by delegating to the core's bind-verified,
/// process-unique allocator (`mycelium::test_util::alloc_port`, the `test-util` feature).
fn alloc_port() -> u16 {
    mycelium::test_util::alloc_port()
}

/// Two distinct free ports, lower first. The ordering is no longer what decides the election —
/// rendezvous hashes the ring name into the weight — but it keeps the two ids stable and distinct,
/// which the tests below still rely on.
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
    // Failover hinges on capability-evaporation + ring liveness timing on a small
    // loopback cluster. SWIM (now default-on) swaps in UDP-probe liveness with different
    // eviction timing, making promotion/election non-deterministic in these tests. Pin
    // the legacy path; SWIM-on failover at scale is exercised by the G3 resilience test.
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

fn ts_cfg(ns: &str, role: TupleRole) -> TupleConfig {
    let mut tuples = TupleConfig::default();
    tuples.namespace = Arc::from(ns);
    tuples.role = role;
    // Fast evaporation so the failure detector fires within test budget:
    // promotion latency ≈ 3 × cap_refresh.
    tuples.cap_refresh = Duration::from_millis(300);
    tuples.heartbeat_interval = Duration::from_millis(200);
    tuples
}

/// What each node is, resolves and holds — an election test that fails prints it, because which of *none* and *two* it
/// was is the whole diagnosis.
fn seen(ns: &str, nodes: &[(&Arc<GossipAgent>, &Arc<TupleSpace>)]) -> String {
    let lines: Vec<String> = nodes
        .iter()
        .map(|(a, ts)| {
            let of = |role: &str| -> Vec<String> {
                a.capabilities().resolve(&mycelium::CapFilter::new("tuple", format!("{ns}.{role}"))).into_iter().map(|(n, _)| n.to_string()).collect()
            };
            format!(
                "{}: primary={} secondary={}; resolves primary {:?} secondary {:?} candidate {:?}; holds {:?}",
                a.node_id(), ts.is_primary(), ts.is_secondary(), of("primary"), of("secondary"), of("candidate"), ts.local_depth(None)
            )
        })
        .collect();
    lines.join("\n")
}

/// Primary + secondary + client: items put through the primary survive its
/// death — the secondary's mirror serves them under their ORIGINAL ids, and
/// acked items do not resurrect.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn failover_preserves_items_and_ids() {
    let base = alloc_port();
    let a_primary = start_agent(base, None).await;
    let a_secondary = start_agent(alloc_port(), Some(base)).await;
    let a_client = start_agent(alloc_port(), Some(base)).await;
    wait_peered(&[&a_primary, &a_secondary, &a_client]).await;

    let primary = TupleSpace::new(Arc::clone(&a_primary), ts_cfg("fo", TupleRole::Primary))
        .await
        .expect("primary");
    let secondary =
        TupleSpace::new(Arc::clone(&a_secondary), ts_cfg("fo", TupleRole::Secondary))
            .await
            .expect("secondary");
    let client = TupleSpace::new(Arc::clone(&a_client), ts_cfg("fo", TupleRole::Client))
        .await
        .expect("client");

    // Wait until the client can see the primary.
    for _ in 0..100 {
        if client.depth(None).await.is_ok() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }

    // An item put before the primary knows of its mirror is not replicated to it.
    let mirror = mycelium::CapFilter::new("tuple", "fo.secondary");
    for _ in 0..100 {
        if !a_primary.capabilities().resolve(&mirror).is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(!a_primary.capabilities().resolve(&mirror).is_empty(), "the primary never saw its mirror");

    // 5 items in; ack 2 of them (take + terminal ack).
    let mut ids = HashSet::new();
    for i in 0..5u32 {
        let id = client
            .put("work", Bytes::from(format!("item-{i}")))
            .await
            .expect("put");
        ids.insert(id);
    }
    for _ in 0..2 {
        let (id, _) = client
            .take("work", Duration::from_secs(5))
            .await
            .expect("take");
        client.ack(id).await.expect("ack");
        ids.remove(&id);
    }
    assert_eq!(ids.len(), 3);

    // Replication is fire-and-forget: poll the secondary's local mirror
    // until it converges on exactly the 3 live items.
    let mirrored = || -> u32 { secondary.local_depth(Some("work")).map(|d| d.iter().map(|s| s.depth).sum()).unwrap_or(0) };
    for _ in 0..100 {
        if mirrored() == 3 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(mirrored(), 3, "the mirror holds the live items before the kill");

    // Kill the primary (graceful here; the ad is tombstoned — the same
    // detector path as TTL evaporation, just faster).
    primary.shutdown().await;
    a_primary.shutdown().await;

    // Secondary must promote and serve the 3 surviving items under their
    // original ids.
    for _ in 0..200 {
        if secondary.is_primary() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(secondary.is_primary(), "secondary never promoted:\n{}", seen("fo", &[(&a_secondary, &secondary), (&a_client, &client)]));

    // The client's view converges behind the promotion: it may briefly
    // resolve nothing (old ad tombstoned, new ad not yet gossiped) or the
    // dead node. Retry until the new primary serves.
    let mut survived = HashSet::new();
    let mut attempts = 0;
    while survived.len() < 3 {
        match client.take("work", Duration::from_secs(2)).await {
            Ok((id, _)) => {
                survived.insert(id);
            }
            Err(e) => {
                attempts += 1;
                let provs = a_client
                    .capabilities()
                    .resolve(&mycelium::CapFilter::new("tuple", "fo.primary"));
                eprintln!(
                    "[failover diag] attempt {attempts}: take err: {e} | primary-cap providers: {:?} | client peers: {:?}",
                    provs.iter().map(|(n, _)| n.to_string()).collect::<Vec<_>>(),
                    a_client.peers().iter().map(|p| p.to_string()).collect::<Vec<_>>(),
                );
                assert!(attempts < 30, "new primary never served the mirrored items");
                tokio::time::sleep(Duration::from_millis(200)).await;
            }
        }
    }
    assert_eq!(survived, ids, "items must survive under their original ids");

    // Acked items must NOT resurrect.
    let r = client.take("work", Duration::from_millis(300)).await;
    assert!(r.is_err(), "acked items resurrected after failover");

    // New ids issued by the promoted secondary must not collide with old ones.
    let fresh = client
        .put("work", Bytes::from_static(b"post-failover"))
        .await
        .expect("put after failover");
    assert!(
        !survived.contains(&fresh),
        "promoted secondary re-issued an existing id"
    );

    secondary.shutdown().await;
    client.shutdown().await;
    a_client.shutdown().await;
    a_secondary.shutdown().await;
}

/// Two Auto nodes: exactly one becomes primary, the other secondary — no coordinator, both
/// conclude from the ring — and the winner is **the one the election rule names**.
///
/// This test asserted *lowest node id wins* until 2026-09-24, four days after the rule became
/// rendezvous (`mycelium::election`). The assertion did not start failing; it started being a
/// **coin flip**, because the ports are kernel-assigned and `hash(ring, node)` has no reason to
/// favour the lower one. It passed twice on `main` by luck and failed on the next branch — which is
/// the only reason it was noticed. So the fix is not to pin the other answer: it is to assert the
/// property that is actually deterministic — *the fleet agrees with the pure function* — computed
/// here from the same ring name and candidate ids the node uses.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn auto_election_is_deterministic() {
    let (p_lo, p_hi) = alloc_two_sorted_ports();
    let a1 = start_agent(p_lo, None).await; // lower id → expected primary
    let a2 = start_agent(p_hi, Some(p_lo)).await;
    wait_peered(&[&a1, &a2]).await;

    let ts1 = TupleSpace::new(Arc::clone(&a1), ts_cfg("elect", TupleRole::Auto))
        .await
        .expect("ts1");
    let ts2 = TupleSpace::new(Arc::clone(&a2), ts_cfg("elect", TupleRole::Auto))
        .await
        .expect("ts2");

    for _ in 0..200 {
        let settled = (ts1.is_primary() && ts2.is_secondary())
            || (ts2.is_primary() && ts1.is_secondary());
        if settled {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    // Exactly one primary, whichever it is — the property that never depended on the rule.
    assert!(
        ts1.is_primary() != ts2.is_primary(),
        "split brain or no primary:\n{}",
        seen("elect", &[(&a1, &ts1), (&a2, &ts2)]),
    );

    // And it is the node the rule names. Both candidates are this build, so the negotiated rule is
    // `Rule::CURRENT`; the ring name is the one `run_election` builds for this namespace, and
    // hashing it is the whole point — a different ring would legitimately pick the other node.
    let ids = vec![
        NodeId::new("127.0.0.1", p_lo).expect("lo id"),
        NodeId::new("127.0.0.1", p_hi).expect("hi id"),
    ];
    let expected = mycelium::election::winner("tuple/elect.primary", &ids, mycelium::election::Rule::CURRENT)
        .expect("two candidates always elect someone")
        .clone();
    let winner_is_lo = expected == ids[0];
    assert_eq!(
        ts1.is_primary(), winner_is_lo,
        "the fleet elected the other node: rule says {expected}, lo={} hi={}\n{}",
        ids[0], ids[1], seen("elect", &[(&a1, &ts1), (&a2, &ts2)]),
    );
    assert!(
        if winner_is_lo { ts2.is_secondary() } else { ts1.is_secondary() },
        "loser did not become secondary:\n{}",
        seen("elect", &[(&a1, &ts1), (&a2, &ts2)]),
    );

    // The elected space actually works.
    let id = ts2.put("s", Bytes::from_static(b"x")).await.expect("put");
    let (got, _) = ts2.take("s", Duration::from_secs(5)).await.expect("take");
    assert_eq!(got, id);

    ts1.shutdown().await;
    ts2.shutdown().await;
    a2.shutdown().await;
    a1.shutdown().await;
}

/// The advisory inflight key appears in the gossip KV while an item is
/// claimed and disappears on ack.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn inflight_keys_track_claims() {
    let agent = start_agent(alloc_port(), None).await;

    let primary = TupleSpace::new(Arc::clone(&agent), ts_cfg("ifk", TupleRole::Primary))
        .await
        .expect("primary");

    let id = primary
        .put("s", Bytes::from_static(b"x"))
        .await
        .expect("put");
    let (got, _) = primary.take("s", Duration::from_secs(5)).await.expect("take");
    assert_eq!(got, id);

    let key = format!("tuple/inflight/ifk/{id}");
    assert!(
        agent.kv().get(&key).is_some(),
        "inflight key missing while item claimed"
    );

    primary.ack(id).await.expect("ack");
    assert!(
        agent.kv().get(&key).is_none(),
        "inflight key survived the ack"
    );

    primary.shutdown().await;
    agent.shutdown().await;
}

/// A secondary that starts before the primary's advertisement has propagated must NOT
/// promote — "evaporated" means *was there, then gone*, and never-seen is startup lag.
/// The pre-fix watch promoted after 2 empty resolves, which on a CPU-starved host created
/// a split-brain primary that never demoted (hosted-CI S13, #150). Once the primary
/// appears, the secondary must stay secondary and serve client ops through it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn secondary_startup_lag_is_not_evaporation() {
    let (pa, pb) = alloc_two_sorted_ports();
    let a1 = start_agent(pa, None).await;
    let a2 = start_agent(pb, Some(pa)).await;
    wait_peered(&[&a1, &a2]).await;

    // Secondary first, with no primary anywhere on the ring.
    let ts2 = TupleSpace::new(Arc::clone(&a2), ts_cfg("lag", TupleRole::Secondary))
        .await
        .expect("ts2");

    // The pre-fix watch promoted after ~2 × cap_refresh; sit past that, inside the
    // orphan grace (10 ticks), and assert no spurious promotion.
    tokio::time::sleep(Duration::from_millis(300 * 4)).await;
    assert!(
        !ts2.is_primary(),
        "secondary promoted on startup propagation lag (never saw a primary)"
    );

    // Primary appears late. The secondary must see it and stay secondary.
    let ts1 = TupleSpace::new(Arc::clone(&a1), ts_cfg("lag", TupleRole::Primary))
        .await
        .expect("ts1");
    tokio::time::sleep(Duration::from_millis(300 * 4)).await;
    assert!(!ts2.is_primary(), "secondary promoted despite a live primary");
    assert!(ts2.is_secondary(), "secondary lost its role");

    // And it functions: client ops through the secondary route to the primary.
    let id = ts2.put("s", Bytes::from_static(b"x")).await.expect("put");
    let (got, _) = ts2.take("s", Duration::from_secs(5)).await.expect("take");
    assert_eq!(got, id);

    ts1.shutdown().await;
    ts2.shutdown().await;
    a2.shutdown().await;
    a1.shutdown().await;
}

/// Bounded availability for the genuine orphan: a secondary whose primary NEVER appears
/// (dead before this process started — nothing to sight) must still promote once the
/// orphan grace (10 × cap_refresh) expires, not wait forever.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn never_seen_primary_promotes_after_orphan_grace() {
    let (pa, pb) = alloc_two_sorted_ports();
    let a1 = start_agent(pa, None).await;
    let a2 = start_agent(pb, Some(pa)).await;
    wait_peered(&[&a1, &a2]).await;

    let ts2 = TupleSpace::new(Arc::clone(&a2), ts_cfg("orph", TupleRole::Secondary))
        .await
        .expect("ts2");

    // Grace is 10 ticks of cap_refresh (300 ms) ≈ 3 s; poll well past it.
    let mut promoted = false;
    for _ in 0..40 {
        if ts2.is_primary() {
            promoted = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(300)).await;
    }
    assert!(promoted, "orphaned secondary never promoted (availability hole):\n{}", seen("orph", &[(&a2, &ts2)]));

    // The promoted space serves.
    let id = ts2.put("s", Bytes::from_static(b"x")).await.expect("put");
    let (got, _) = ts2.take("s", Duration::from_secs(5)).await.expect("take");
    assert_eq!(got, id);

    ts2.shutdown().await;
    a2.shutdown().await;
    a1.shutdown().await;
}

/// The succession chain the pinning design claims but nothing executed until now (asked
/// 2026-07-10): A (primary) + B (secondary); A dies; B promotes; a NEW node C joins as
/// secondary of the *promoted* B — with no restart of B — and the pair must fully function:
/// C stays secondary (it sights B), client ops through C route to B, replication reaches C,
/// and when B later dies C promotes (second-generation failover) and serves surviving items
/// under their original ids. Pins are ring-driven, so none of this needs configuration.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn succession_chain_late_secondary_joins_promoted_primary() {
    let (pa, pb) = alloc_two_sorted_ports();
    let pc = loop {
        let p = alloc_port();
        if p != pa && p != pb {
            break p;
        }
    };
    let a1 = start_agent(pa, None).await;
    let a2 = start_agent(pb, Some(pa)).await;
    wait_peered(&[&a1, &a2]).await;

    let ts_a = TupleSpace::new(Arc::clone(&a1), ts_cfg("succ", TupleRole::Primary))
        .await
        .expect("ts_a");
    let ts_b = TupleSpace::new(Arc::clone(&a2), ts_cfg("succ", TupleRole::Secondary))
        .await
        .expect("ts_b");

    // Wait until B can see the primary (cap discovery, same pattern as the other tests).
    for _ in 0..100 {
        if ts_b.depth(None).await.is_ok() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }

    // Two items in generation 1 (A primary), put THROUGH B (client-op routing).
    let mut ids = HashSet::new();
    for i in 0..2u32 {
        let id = ts_b
            .put("work", Bytes::from(format!("gen1-{i}")))
            .await
            .expect("gen1 put");
        ids.insert(id);
    }
    // Wait for replication to B's mirror so gen-1 items survive A's death.
    for _ in 0..100 {
        let depth: u32 = ts_b
            .local_depth(Some("work"))
            .map(|d| d.iter().map(|s| s.depth).sum())
            .unwrap_or(0);
        if depth == 2 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }

    // Generation 2: A dies, B promotes (fast path — B sighted A).
    ts_a.shutdown().await;
    a1.shutdown().await;
    for _ in 0..200 {
        if ts_b.is_primary() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(ts_b.is_primary(), "B never promoted after A died:\n{}", seen("succ", &[(&a2, &ts_b)]));

    // C joins fresh, bootstrapped to B (A is gone), as secondary — NO restart of B.
    let a3 = start_agent(pc, Some(pb)).await;
    wait_peered(&[&a2, &a3]).await;
    let ts_c = TupleSpace::new(Arc::clone(&a3), ts_cfg("succ", TupleRole::Secondary))
        .await
        .expect("ts_c");

    // C must sight the promoted B and stay secondary (well past the old 2-tick trigger).
    tokio::time::sleep(Duration::from_millis(300 * 4)).await;
    assert!(!ts_c.is_primary(), "C spuriously promoted next to a live promoted B");
    assert!(ts_c.is_secondary(), "C lost its role");

    // Wait until C can see the promoted primary before using it.
    for _ in 0..100 {
        if ts_c.depth(None).await.is_ok() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }

    // Client ops through C route to the promoted B: two gen-2 items.
    for i in 0..2u32 {
        let id = ts_c
            .put("work", Bytes::from(format!("gen2-{i}")))
            .await
            .expect("gen2 put through C");
        ids.insert(id);
    }
    assert_eq!(ids.len(), 4, "ids must be unique across generations");

    // Replication must reach the late-joined C before B dies.
    for _ in 0..100 {
        let depth: u32 = ts_c
            .local_depth(Some("work"))
            .map(|d| d.iter().map(|s| s.depth).sum())
            .unwrap_or(0);
        if depth == 4 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }

    // Generation 3: B dies, C promotes and serves ALL items under original ids.
    ts_b.shutdown().await;
    a2.shutdown().await;
    for _ in 0..200 {
        if ts_c.is_primary() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(ts_c.is_primary(), "C never promoted after B died (second-generation failover):\n{}", seen("succ", &[(&a3, &ts_c)]));

    let mut survived = HashSet::new();
    let mut attempts = 0;
    while survived.len() < 4 {
        match ts_c.take("work", Duration::from_secs(2)).await {
            Ok((id, _)) => {
                survived.insert(id);
            }
            Err(_) => {
                attempts += 1;
                assert!(attempts < 30, "promoted C never served all items: got {survived:?} want {ids:?}");
                tokio::time::sleep(Duration::from_millis(200)).await;
            }
        }
    }
    assert_eq!(survived, ids, "items must survive two failovers under original ids");

    ts_c.shutdown().await;
    a3.shutdown().await;
}

/// Run-41 API-finding gate: pipeline ops must wait (bounded) for capability discovery under
/// the DEFAULT config — `BackpressureMode::Raise` means "don't block on a saturated primary",
/// not "race capability gossip". Pre-fix, `put` on a fresh client failed `NoProvider`
/// instantly while `take`/`complete` waited (#154 fixed only the read side; the succession
/// test needed a hand-rolled readiness poll to work around it).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn client_ops_wait_for_discovery_under_default_config() {
    let (pa, pb) = alloc_two_sorted_ports();
    let a1 = start_agent(pa, None).await;
    let a2 = start_agent(pb, Some(pa)).await;
    wait_peered(&[&a1, &a2]).await;

    let ts1 = TupleSpace::new(Arc::clone(&a1), ts_cfg("disc", TupleRole::Primary))
        .await
        .expect("primary");
    // Fresh client puts IMMEDIATELY — no readiness poll. Default mode (Raise): must still
    // succeed, because discovery-wait is not backpressure.
    let ts2 = TupleSpace::new(Arc::clone(&a2), ts_cfg("disc", TupleRole::Client))
        .await
        .expect("client");
    let id = ts2
        .put("work", Bytes::from_static(b"first"))
        .await
        .expect("immediate put after client creation must ride out discovery");
    let (got, _) = ts2.take("work", Duration::from_secs(5)).await.expect("take");
    assert_eq!(got, id);
    ts2.ack(id).await.expect("ack");

    ts1.shutdown().await;
    ts2.shutdown().await;
    a2.shutdown().await;
    a1.shutdown().await;
}

/// Run-42 falsification probe (resource management): `shutdown` with a take waiter PARKED on
/// an empty stage must complete promptly — a parked oneshot must not wedge the drain. The
/// parked take itself resolves by its own timeout contract (documented at-least-once
/// boundary; a shutdown is not a delivery).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn shutdown_with_parked_take_waiter_is_prompt() {
    let base = alloc_port();
    let agent = start_agent(base, None).await;
    let ts = TupleSpace::new(Arc::clone(&agent), ts_cfg("park", TupleRole::Primary))
        .await
        .expect("primary");

    // Park a waiter on an empty stage (2 s take timeout bounds the test).
    let ts2 = Arc::clone(&ts);
    let waiter = tokio::spawn(async move { ts2.take("empty", Duration::from_secs(2)).await });
    tokio::time::sleep(Duration::from_millis(200)).await; // let it park

    // Shutdown must complete well under the waiter's timeout.
    let t0 = std::time::Instant::now();
    ts.shutdown().await;
    agent.shutdown_with_timeout(Duration::from_secs(5)).await;
    assert!(
        t0.elapsed() < Duration::from_secs(4),
        "shutdown wedged on a parked take waiter: {:?}",
        t0.elapsed()
    );

    // The parked take resolves (Err) without panicking.
    let r = waiter.await.expect("parked take panicked");
    assert!(r.is_err(), "parked take on an empty stage cannot succeed");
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
    let ring = format!("tuple/{ns}.primary");
    mycelium::election::rank(&ring, &ids, mycelium::election::Rule::CURRENT)
        .into_iter()
        .map(|n| n.to_string().rsplit(':').next().unwrap().parse().unwrap())
        .collect()
}

fn resolved(a: &GossipAgent, ns: &str, role: &str) -> Vec<String> {
    let f = mycelium::CapFilter::new("tuple", format!("{ns}.{role}"));
    a.capabilities().resolve(&f).into_iter().map(|(n, _)| n.to_string()).collect()
}

fn state(ns: &str, nodes: &[(&Arc<GossipAgent>, &Arc<TupleSpace>)]) -> String {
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
    let cfg = || { let mut c = ts_cfg(ns, TupleRole::Auto); c.cap_refresh = Duration::from_millis(400); c };
    let ports = [alloc_port(), alloc_port(), alloc_port()];
    let a = agent_with(ports[0], &[], None).await;
    let b = agent_with(ports[1], &[], None).await;
    let xa = TupleSpace::new(Arc::clone(&a), cfg()).await.unwrap();
    let xb = TupleSpace::new(Arc::clone(&b), cfg()).await.unwrap();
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
    // The overview's source: `sys/tuple/{node}/{ns}/rivals/…`.
    let key = format!("sys/tuple/{}/{ns}/rivals/now", a.node_id());
    wait("the counters are published", &|| a.kv().get(&key).as_deref() == Some(b"1")).await;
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
    let cfg = || { let mut c = ts_cfg(ns, TupleRole::Auto); c.cap_refresh = Duration::from_millis(400); c };
    let dir = std::env::temp_dir().join(format!("mycelium-tuple-{ns}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let ports = ranked_ports(ns, 2);
    let hub_port = alloc_port();
    let hub = agent_with(hub_port, &[], None).await;
    let a = agent_with(ports[1], &[hub_port], None).await;
    let b = agent_with(ports[0], &[hub_port], Some(&dir)).await;
    wait_peered(&[&hub, &a, &b]).await;
    let xa = TupleSpace::new(Arc::clone(&a), cfg()).await.unwrap();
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
    let xb = TupleSpace::new(Arc::clone(&b), cfg()).await.unwrap();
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
    let cfg = || { let mut c = ts_cfg(ns, TupleRole::Auto); c.cap_refresh = Duration::from_millis(400); c };
    let dir = std::env::temp_dir().join(format!("mycelium-tuple-{ns}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let ports = ranked_ports(ns, 2);
    let hub_port = alloc_port();
    let a = agent_with(ports[1], &[], None).await;
    let xa = TupleSpace::new(Arc::clone(&a), cfg()).await.unwrap();
    {
        let earlier = agent_backing_off(ports[0], &[], Some(&dir), 2).await;
        assert!(earlier.kv().set("cap/127.0.0.1:1/some/thing", Bytes::from_static(b"of an earlier life")));
        tokio::time::sleep(Duration::from_millis(500)).await;
        earlier.shutdown().await;
    }
    let b = agent_backing_off(ports[0], &[hub_port], Some(&dir), 2).await;
    assert!(b.kv().get("cap/127.0.0.1:1/some/thing").is_some(), "its log restores another node's advertisement");
    let xb = TupleSpace::new(Arc::clone(&b), cfg()).await.unwrap();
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
    let x = TupleSpace::new(Arc::clone(&seed), { let mut c = ts_cfg(ns, TupleRole::Auto); c.cap_refresh = refresh; c }).await.unwrap();
    let begun = std::time::Instant::now();
    let mut ad = None;
    while begun.elapsed() < Duration::from_secs(20) && !x.is_secondary() {
        if ad.is_none() && begun.elapsed() >= Duration::from_secs(5) {
            let primary = mycelium::Capability::new("tuple", format!("{ns}.primary"));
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
    let cfg = || { let mut c = ts_cfg(ns, TupleRole::Auto); c.cap_refresh = refresh; c };
    let ports = ranked_ports(ns, 2);
    let a = agent_backing_off(ports[0], &[], None, 1).await;
    let b = agent_with(ports[1], &[ports[0]], None).await;
    wait_peered(&[&a, &b]).await;
    let xa = TupleSpace::new(Arc::clone(&a), cfg()).await.unwrap();
    // The settle is 4 s, the last look before its end at 2 s.
    tokio::time::sleep(Duration::from_millis(2_800)).await;
    let xb = TupleSpace::new(Arc::clone(&b), cfg()).await.unwrap();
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
    let x = TupleSpace::new(Arc::clone(&a), { let mut c = ts_cfg(ns, TupleRole::Auto); c.cap_refresh = Duration::from_millis(400); c }).await.unwrap();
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
