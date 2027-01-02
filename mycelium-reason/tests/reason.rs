//! Cross-node integration: the three wedges + the blob tier over real two-agent meshes.
//!
//! Robustness: assertions are **structural polls on generous timeouts**, never fixed
//! sleeps (testing.md); agents start via [`start_pair`]'s whole-pair retry (the bind-:0
//! TOCTOU flake class, 2026-07-07); every started agent is shut down at test end.
#![allow(clippy::field_reassign_with_default)] // GossipConfig is built the way mycelium's own tests do

mod common;

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use common::SlowEcho;
use mycelium::{CapEntry, CapFilter, Capability, EchoBackend, GossipAgent, GossipConfig, NodeId, PromptTemplate};
use mycelium_reason::{
    FsBlobStore, InferenceRouter, MeshBlobStore, ModelProfile, ModelQuery, RouterConfig,
    TraceRecorder, replay, require_model, serve_model, spawn_blob_server,
};

/// A free loopback port from the core's bind-verified, process-unique allocator
/// (`mycelium::test_util::alloc_port`, the `test-util` feature) — candidates sit below the OS
/// ephemeral floor, retiring the old bind-:0-and-drop TOCTOU flake class. Agents still start via
/// [`start_pair`]'s retry for any residual loss.
fn free_port() -> u16 {
    mycelium::test_util::alloc_port()
}

/// Start one agent, `None` if the bind lost the port race.
async fn try_start(port: u16, boot: Vec<u16>) -> Option<Arc<GossipAgent>> {
    let mut cfg = GossipConfig::default();
    cfg.bind_port = port;
    cfg.bootstrap_peers = boot.into_iter().map(|p| NodeId::new("127.0.0.1", p).unwrap()).collect();
    let agent = Arc::new(GossipAgent::new(NodeId::new("127.0.0.1", port).unwrap(), cfg));
    agent.start().await.ok().map(|_| agent)
}

/// Start a mutually-bootstrapped agent pair, retrying the *whole pair* on fresh ports
/// when a bind loses the `free_port` race (mutual bootstrap means both ports must be
/// fixed before either agent starts, so a per-agent retry can't work).
async fn start_pair() -> (Arc<GossipAgent>, Arc<GossipAgent>) {
    for _ in 0..16 {
        let (pa, pb) = (free_port(), free_port());
        let Some(a) = try_start(pa, vec![pb]).await else { continue };
        match try_start(pb, vec![pa]).await {
            Some(b) => return (a, b),
            None => a.shutdown_with_timeout(Duration::from_secs(5)).await,
        }
    }
    panic!("could not bind an agent pair after 16 attempts");
}

async fn poll_until(mut cond: impl FnMut() -> bool, timeout: Duration) -> bool {
    let deadline = tokio::time::Instant::now() + timeout;
    while tokio::time::Instant::now() < deadline {
        if cond() {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    cond()
}

fn echo_template() -> PromptTemplate {
    PromptTemplate {
        system: "test".into(),
        user_template: "{{input}}".into(),
        max_tokens: 64,
        temperature: 0.0,
        metadata: HashMap::new(),
    }
}

fn profile(model: &str) -> ModelProfile {
    let mut profile = ModelProfile::new(model);
    profile.ctx_window = Some(8192);
    profile.family = Some("fable".into());
    profile
}

/// Wedge ①: both nodes serve; the router answers, and after the winning provider is
/// shut down the next call succeeds via the survivor (failover down the candidate list —
/// possibly through a stale cap entry for the dead node, which is the point).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn route_and_failover_across_providers() {
    let (agent_a, agent_b) = start_pair().await;
    let _reg_a = serve_model(&agent_a, profile("fable-mini"), echo_template(), Arc::new(EchoBackend))
        .await
        .unwrap();
    let _reg_b = serve_model(&agent_b, profile("fable-mini"), echo_template(), Arc::new(EchoBackend))
        .await
        .unwrap();

    let mut cfg = RouterConfig::default();
    cfg.max_attempts = 3;
    // fast per-attempt failover under test
    cfg.call_timeout = Duration::from_secs(2);
    cfg.failover_timeout = Duration::from_secs(1);
    cfg.load_max_age = Duration::from_secs(10);
    let router_a = InferenceRouter::new(Arc::clone(&agent_a), cfg.clone());
    let q = ModelQuery::new("fable-mini");

    // Both cap ads have gossiped.
    assert!(
        poll_until(|| router_a.candidates(&q).len() == 2, Duration::from_secs(20)).await,
        "both providers visible to the router"
    );

    let routed = router_a.call(&q, "hello mesh", &HashMap::new(), None).await.unwrap();
    assert_eq!(routed.output, "echo: hello mesh");
    assert_eq!(routed.model_used, "echo");
    let winner = routed.provider.clone();

    // Kill the winner; route again FROM THE SURVIVOR (the winner may have been the
    // router's own node). The survivor serves the model itself, so the call must
    // succeed — via a retry past the dead node if its cap entry is still live.
    let (survivor, dead) = if winner == *agent_a.node_id() {
        (Arc::clone(&agent_b), Arc::clone(&agent_a))
    } else {
        (Arc::clone(&agent_a), Arc::clone(&agent_b))
    };
    dead.shutdown_with_timeout(Duration::from_secs(5)).await;

    let router_s = InferenceRouter::new(Arc::clone(&survivor), cfg);
    let routed2 = router_s.call(&q, "after failover", &HashMap::new(), None).await.unwrap();
    assert_eq!(routed2.output, "echo: after failover");
    assert_ne!(routed2.provider, winner, "the survivor answered, not the dead winner");
    assert!(routed2.attempt <= 2, "at most one failed attempt against the dead node");

    agent_a.shutdown_with_timeout(Duration::from_secs(5)).await;
    agent_b.shutdown_with_timeout(Duration::from_secs(5)).await;
}

/// The liveness filter, tested against exactly the case that matters: a **fresh cap ad
/// for a node that is not a live SWIM member** — what an ungracefully-dead node leaves
/// behind (its `cap/` ad lingers ~90 s, but it is gone from `peers()` at once, and its
/// death may have raced its own cap-tombstone gossip). `resolve()` is liveness-blind, so
/// it returns the ghost; `candidates()` must drop it, leaving only self.
///
/// A graceful in-process `shutdown` cannot reproduce this — shutdown retracts the cap, so
/// `resolve()` alone would drop it and the filter would never be exercised. Here the cap
/// deliberately lingers, so **only** the liveness filter can prune it: this FAILS without
/// the filter (the ghost stays a candidate) and passes with it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn liveness_filter_drops_a_non_peer_cap() {
    let agent = {
        let mut started = None;
        for _ in 0..16 {
            if let Some(a) = try_start(free_port(), vec![]).await {
                started = Some(a);
                break;
            }
        }
        started.expect("single agent start")
    };
    let _reg = serve_model(&agent, profile("fable-mini"), echo_template(), Arc::new(EchoBackend))
        .await
        .unwrap();

    // Inject a fresh cap ad for a ghost node that is NOT (and never was) a peer — the
    // ungracefully-dead-node residue. `refresh_interval_ms = 30_000` ⇒ fresh for ~90 s,
    // far longer than this test runs.
    let ghost = NodeId::new("127.0.0.1", 59999).unwrap();
    let entry = CapEntry {
        capability: Capability::new("llm", "fable-mini"),
        refresh_interval_ms: 30_000,
    };
    assert!(
        agent.kv().set(format!("cap/{ghost}/llm/fable-mini"), entry.encode()),
        "ghost cap injected"
    );

    let router = InferenceRouter::new(Arc::clone(&agent), RouterConfig::default());
    let q = ModelQuery::new("fable-mini");

    // resolve() is liveness-blind → it sees BOTH self and the injected ghost.
    assert!(
        poll_until(
            || agent.capabilities().resolve(&CapFilter::new("llm", "fable-mini")).len() == 2,
            Duration::from_secs(5),
        )
        .await,
        "resolve() sees self + the ghost (it is liveness-blind)"
    );

    // candidates() is liveness-filtered → only self; the non-peer ghost is pruned.
    let c = router.candidates(&q);
    assert_eq!(c.len(), 1, "the non-peer ghost is pruned by liveness");
    assert_eq!(c[0].0, *agent.node_id(), "only self remains");

    agent.shutdown_with_timeout(Duration::from_secs(5)).await;
}

/// Wedge ① constraints: a query whose `llm-meta` constraint no provider satisfies
/// yields no candidates, while a satisfiable one keeps them.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn metadata_constraints_filter_candidates() {
    use mycelium::{CapConstraint, CapValue};

    let (agent_a, agent_b) = start_pair().await;
    let _reg_b = serve_model(&agent_b, profile("fable-mini"), echo_template(), Arc::new(EchoBackend))
        .await
        .unwrap();

    let router = InferenceRouter::new(Arc::clone(&agent_a), RouterConfig::default());
    let plain = ModelQuery::new("fable-mini");
    assert!(
        poll_until(|| !router.candidates(&plain).is_empty(), Duration::from_secs(20)).await,
        "provider visible"
    );

    let mut fits = ModelQuery::new("fable-mini");
    fits.constraints = vec![("ctx_window".into(), CapConstraint::Gte(CapValue::Integer(4096)))];
    assert!(
        poll_until(|| router.candidates(&fits).len() == 1, Duration::from_secs(20)).await,
        "satisfiable constraint keeps the provider"
    );

    let mut too_big = ModelQuery::new("fable-mini");
    too_big.constraints = vec![("ctx_window".into(), CapConstraint::Gte(CapValue::Integer(1_000_000)))];
    assert!(router.candidates(&too_big).is_empty(), "unsatisfiable constraint drops it");

    agent_a.shutdown_with_timeout(Duration::from_secs(5)).await;
    agent_b.shutdown_with_timeout(Duration::from_secs(5)).await;
}

/// R9-04 (engineering review): the constraints were folded into one `CapFilter`, which keeps one constraint per
/// attribute, so a range on one attribute kept only its last bound — `[Gte 16384, Lte 1_000_000]` admitted an
/// 8192-token provider. Every constraint is now tested against the ad. Seen failing first.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_range_on_one_attribute_keeps_both_bounds() {
    use mycelium::{CapConstraint, CapValue};
    let agent = {
        let mut started = None;
        for _ in 0..16 {
            if let Some(a) = try_start(free_port(), vec![]).await {
                started = Some(a);
                break;
            }
        }
        started.expect("single agent start")
    };
    // ctx_window 8192.
    let _reg = serve_model(&agent, profile("fable-mini"), echo_template(), Arc::new(EchoBackend))
        .await
        .unwrap();
    let router = InferenceRouter::new(Arc::clone(&agent), RouterConfig::default());
    let range = |lo: i64, hi: i64| {
        let mut q = ModelQuery::new("fable-mini");
        q.constraints = vec![
            ("ctx_window".into(), CapConstraint::Gte(CapValue::Integer(lo))),
            ("ctx_window".into(), CapConstraint::Lte(CapValue::Integer(hi))),
        ];
        q
    };
    assert!(
        poll_until(|| router.candidates(&range(8192, 8192)).len() == 1, Duration::from_secs(10)).await,
        "a range holding 8192 keeps the provider"
    );
    assert!(router.candidates(&range(16_384, 1_000_000)).is_empty(), "the lower bound is kept");
    assert!(router.candidates(&range(0, 4096)).is_empty(), "the upper bound is kept");
    // A constraint on an attribute the ad does not carry fails, as a filter's does.
    let mut absent = ModelQuery::new("fable-mini");
    absent.constraints = vec![("quant".into(), CapConstraint::Eq(CapValue::Text("Q4".into())))];
    assert!(router.candidates(&absent).is_empty(), "a missing attribute does not match");

    agent.shutdown_with_timeout(Duration::from_secs(5)).await;
}

/// Wedge ②: events recorded on both nodes into one run gossip-converge; replay on
/// either node sees all of them, HLC-ordered.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn trace_records_converge_across_nodes() {
    let (agent_a, agent_b) = start_pair().await;

    let tr_a = TraceRecorder::new(Arc::clone(&agent_a), "run-xnode").unwrap();
    let tr_b = TraceRecorder::new(Arc::clone(&agent_b), "run-xnode").unwrap();
    tr_a.tool_call("demand-forecast", true);
    tr_a.record("custom", serde_json::json!({ "step": 1 }));
    tr_b.tool_call("surplus-match", true);
    tr_b.resume("fable-mini", 120, &[agent_b.node_id().clone()]);

    // Node B replays ALL four events (two of them written on A → gossip).
    assert!(
        poll_until(|| replay(&agent_b, "run-xnode").len() == 4, Duration::from_secs(20)).await,
        "all four events visible on node B"
    );
    let events = replay(&agent_b, "run-xnode");
    assert!(events.windows(2).all(|w| w[0].hlc <= w[1].hlc), "HLC-ordered");
    let nodes: std::collections::HashSet<_> = events.iter().map(|e| e.node.clone()).collect();
    assert!(nodes.contains(&agent_a.node_id().to_string()));
    assert!(nodes.contains(&agent_b.node_id().to_string()));
    // The narrative covers every event.
    assert_eq!(mycelium_reason::narrate(&events).len(), 4);

    agent_a.shutdown_with_timeout(Duration::from_secs(5)).await;
    agent_b.shutdown_with_timeout(Duration::from_secs(5)).await;
}

/// Wedge ③: the dependency pends while nothing serves the model, then resolves to the
/// peer once `serve_model` runs there.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn require_model_pends_then_resolves() {
    let (agent_a, agent_b) = start_pair().await;

    let dep = require_model(&agent_a, "fable-mini", Duration::from_millis(300));
    assert!(dep.providers().is_empty());
    let pending = dep.await_ready(Duration::from_millis(600)).await;
    assert!(pending.is_err(), "no provider yet → await_ready times out");

    let _reg_b = serve_model(&agent_b, profile("fable-mini"), echo_template(), Arc::new(EchoBackend))
        .await
        .unwrap();

    let providers = dep.await_ready(Duration::from_secs(20)).await.unwrap();
    assert!(
        providers.contains(agent_b.node_id()),
        "the serving peer is among the resolved providers"
    );

    agent_a.shutdown_with_timeout(Duration::from_secs(5)).await;
    agent_b.shutdown_with_timeout(Duration::from_secs(5)).await;
}

/// Blob tier: a blob stored on A is fetched (verified) by B over RPC and write-back
/// cached, so the second get is a local hit.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn blob_mesh_fetch_verifies_and_caches() {
    let (agent_a, agent_b) = start_pair().await;

    let dir_a = tempfile::tempdir().unwrap();
    let store_a = Arc::new(FsBlobStore::open(dir_a.path()).unwrap());
    let payload = Bytes::from(vec![7u8; 128 * 1024]); // 128 KiB — real but frame-friendly
    let id = store_a.put(&payload).unwrap();
    let _server = spawn_blob_server(&agent_a, Arc::clone(&store_a));

    let dir_b = tempfile::tempdir().unwrap();
    let store_b = Arc::new(FsBlobStore::open(dir_b.path()).unwrap());
    let mesh_b = MeshBlobStore::new(Arc::clone(&agent_b), Arc::clone(&store_b), Duration::from_secs(5));

    // B misses locally until A's blob-cache capability has gossiped; poll the fetch
    // itself (structural: success == the bytes arrived and verified).
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    let mut fetched = None;
    while tokio::time::Instant::now() < deadline {
        if let Some(bytes) = mesh_b.get(&id).await {
            fetched = Some(bytes);
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(fetched.expect("mesh fetch succeeded").as_ref(), payload.as_ref());
    assert!(store_b.contains(&id), "write-back cached locally");
    // Second get is a local hit (works even with the server gone).
    drop(_server);
    assert_eq!(mesh_b.get(&id).await.unwrap().as_ref(), payload.as_ref());

    // The empty blob (a typed None payload — the checkpointer mints it) is answered
    // from its content address alone: no local file, no provider, still a hit.
    let empty_id = mycelium_reason::BlobId::of(b"");
    assert!(!store_b.contains(&empty_id));
    assert_eq!(mesh_b.get(&empty_id).await.expect("empty blob resolves").len(), 0);

    agent_a.shutdown_with_timeout(Duration::from_secs(5)).await;
    agent_b.shutdown_with_timeout(Duration::from_secs(5)).await;
}

/// Regression (2026-07-16): a `TraceRecorder::record` → `replay` round-trip over a real agent must
/// return the recorded events. This guards the `log/` key-layout contract between `kv().append`
/// (which salts the key with the node id — core BUG 4, `log/{stream}/{hlc:016x}/{node}`) and
/// `replay`'s key parser: a stale parser read the node salt as the HLC and dropped every event, so
/// `replay` returned empty. No such round-trip test existed (the unit tests covered only `narrate`
/// formatting + JSON tolerance), so `cargo test -p mycelium-reason` was green while replay was broken
/// — only the live Python/reason CI job caught it. This closes that gap in-crate.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn trace_record_replay_round_trips() {
    let port = free_port();
    let mut cfg = GossipConfig::default();
    cfg.bind_port = port;
    let agent = Arc::new(GossipAgent::new(NodeId::new("127.0.0.1", port).unwrap(), cfg));
    agent.start().await.expect("agent start");

    let run_id = "rung5-roundtrip";
    let rec = TraceRecorder::new(Arc::clone(&agent), run_id).unwrap();
    rec.record("route", serde_json::json!({ "model": "m", "candidates": 1 }));
    rec.record("llm_call", serde_json::json!({ "provider": "127.0.0.1:9001", "ok": true }));

    let ok = poll_until(|| !replay(&agent, run_id).is_empty(), Duration::from_secs(5)).await;
    assert!(ok, "replay must return the recorded events, not empty (the BUG-4 key-salt regression)");

    let events = replay(&agent, run_id);
    assert_eq!(events.len(), 2, "both records must replay; got {events:?}");
    let kinds: std::collections::HashSet<&str> = events.iter().map(|e| e.kind.as_str()).collect();
    assert!(kinds.contains("route") && kinds.contains("llm_call"), "kinds: {kinds:?}");
    // HLC-ordered.
    assert!(events[0].hlc <= events[1].hlc, "events must be HLC-ordered");

    agent.shutdown_with_timeout(Duration::from_secs(5)).await;
}

/// Local reservations (2026-09-04): four concurrent calls from one router against two
/// equal-fill providers must land on **both**. Neither provider writes a load pheromone in
/// this test (no `manage_opacity`), so the fill is 0.0 for both and the pre-reservation
/// rank was `(0.0, id)` for every caller — all four went to the lower id (the thundering
/// herd). With reservations, each open call raises its provider's score by
/// `reservation_weight`, so the second caller prefers the other node. Deterministic
/// against the mechanism since 0.6.1 (rank and reserve under one lock — in 0.6.0 four
/// simultaneous callers could all snapshot the map before any reserved and herd onto one
/// provider; seen on CI 2026-09-06): the backend holds calls open for 400 ms, far longer
/// than the four dispatches take. Fails on the pre-fix router.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn reservations_spread_concurrent_calls_across_equal_providers() {
    let (agent_a, agent_b) = start_pair().await;
    let slow = || Arc::new(SlowEcho(Duration::from_millis(400)));
    let _reg_a = serve_model(&agent_a, profile("fable-mini"), echo_template(), slow()).await.unwrap();
    let _reg_b = serve_model(&agent_b, profile("fable-mini"), echo_template(), slow()).await.unwrap();

    let router = Arc::new(InferenceRouter::new(Arc::clone(&agent_a), RouterConfig::default()));
    let q = ModelQuery::new("fable-mini");
    assert!(
        poll_until(|| router.candidates(&q).len() == 2, Duration::from_secs(20)).await,
        "both providers visible to the router"
    );

    let mut tasks = tokio::task::JoinSet::new();
    for i in 0..4 {
        let router = Arc::clone(&router);
        let q = q.clone();
        tasks.spawn(async move {
            router.call(&q, &format!("call-{i}"), &HashMap::new(), None).await.unwrap().provider
        });
    }
    let mut providers = std::collections::HashSet::new();
    while let Some(r) = tasks.join_next().await {
        providers.insert(r.unwrap());
    }
    assert_eq!(providers.len(), 2, "concurrent calls spread across both providers: {providers:?}");
    // Every reservation released once the calls returned.
    assert_eq!(router.inflight(agent_a.node_id()), 0);
    assert_eq!(router.inflight(agent_b.node_id()), 0);

    agent_a.shutdown_with_timeout(Duration::from_secs(5)).await;
    agent_b.shutdown_with_timeout(Duration::from_secs(5)).await;
}

/// `refresh_meta` is a no-op when the profile's attributes are unchanged (the refresher
/// relies on this so an unchanged probe re-advertises nothing), and replaces the ad — the
/// new attribute resolvable, the old value gone — when they differ.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn refresh_meta_is_a_noop_when_unchanged_and_replaces_when_changed() {
    use mycelium::{CapConstraint, CapValue};
    use mycelium_reason::llm_meta;

    let (agent_a, agent_b) = start_pair().await;
    let base = profile("fable-mini");
    let mut reg = serve_model(&agent_a, base.clone(), echo_template(), Arc::new(EchoBackend)).await.unwrap();
    let before = reg.advertised_meta().clone();

    assert!(!reg.refresh_meta(&agent_a, &base).await, "identical profile → no-op");
    assert_eq!(reg.advertised_meta(), &before);

    let warm = base.clone().with(llm_meta::WARM, CapValue::Bool(true));
    assert!(reg.refresh_meta(&agent_a, &warm).await, "changed attributes → replaced");
    assert_ne!(reg.advertised_meta(), &before);
    let q = CapFilter::new("llm-meta", "fable-mini").with(llm_meta::WARM, CapConstraint::Eq(CapValue::Bool(true)));
    assert!(
        poll_until(|| !agent_a.capabilities().resolve(&q).is_empty(), Duration::from_secs(5)).await,
        "the refreshed attribute resolves locally"
    );
    let stale = CapFilter::new("llm-meta", "fable-mini").with(llm_meta::WARM, CapConstraint::Eq(CapValue::Bool(false)));
    assert!(agent_a.capabilities().resolve(&stale).is_empty(), "no stale value alongside");
    assert!(!reg.refresh_meta(&agent_a, &warm).await, "and steady again");

    agent_a.shutdown_with_timeout(Duration::from_secs(5)).await;
    agent_b.shutdown_with_timeout(Duration::from_secs(5)).await;
}

/// Falsification probe (Run 60): the reservation guard is released on every exit path —
/// a per-attempt timeout (the RPC future completes with an error) and a **dropped**
/// in-flight call (the caller's future is cancelled mid-await). A leaked reservation would
/// bias every later rank against that provider for the router's lifetime.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn probe_reservations_release_on_timeout_and_cancellation() {
    let (agent_a, agent_b) = start_pair().await;
    // Both providers hold calls open far longer than the router's timeouts.
    let slow = || Arc::new(SlowEcho(Duration::from_secs(6)));
    let _ra = serve_model(&agent_a, profile("fable-mini"), echo_template(), slow()).await.unwrap();
    let _rb = serve_model(&agent_b, profile("fable-mini"), echo_template(), slow()).await.unwrap();

    let mut cfg = RouterConfig::default();
    cfg.max_attempts = 2;
    cfg.call_timeout = Duration::from_millis(600);
    cfg.failover_timeout = Duration::from_millis(300);
    let router = Arc::new(InferenceRouter::new(Arc::clone(&agent_a), cfg));
    let q = ModelQuery::new("fable-mini");
    assert!(poll_until(|| router.candidates(&q).len() == 2, Duration::from_secs(20)).await);

    // 1. Timeouts on both attempts → Exhausted, and nothing left reserved.
    let r = router.call(&q, "t", &HashMap::new(), None).await;
    assert!(matches!(r, Err(mycelium_reason::RouteError::Exhausted(_))), "{r:?}");
    assert_eq!(router.inflight(agent_a.node_id()), 0);
    assert_eq!(router.inflight(agent_b.node_id()), 0);

    // 2. Cancel a call mid-await (drop the future) → the guard's Drop releases it.
    let call = {
        let router = Arc::clone(&router);
        let q = q.clone();
        tokio::spawn(async move { router.call(&q, "c", &HashMap::new(), None).await.map(|_| ()) })
    };
    assert!(
        poll_until(|| router.inflight(agent_a.node_id()) + router.inflight(agent_b.node_id()) == 1, Duration::from_secs(5)).await,
        "one reservation held while the call is in flight"
    );
    call.abort();
    let _ = call.await;
    assert!(
        poll_until(|| router.inflight(agent_a.node_id()) + router.inflight(agent_b.node_id()) == 0, Duration::from_secs(5)).await,
        "cancellation released the reservation"
    );

    agent_a.shutdown_with_timeout(Duration::from_secs(5)).await;
    agent_b.shutdown_with_timeout(Duration::from_secs(5)).await;
}

/// Post-360 row H: a run id is **one path segment**. The stream is `reason/{run_id}/{node}`, so a run id
/// carrying `/` wrote into another run's prefix — a recorder for `victim/x` landed under
/// `log/reason/victim/`, and `replay("victim")` (and `anchor`, which seals what replay returns) carried
/// the injected event as the victim's own. Replay now reads only keys of the one shape a recorder writes
/// (`{node}/{hlc}/{salt}` under the run), and the recorder refuses such an id before it writes.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_run_id_with_a_slash_cannot_write_into_another_runs_trace() {
    let port = free_port();
    let mut cfg = GossipConfig::default();
    cfg.bind_port = port;
    let agent = Arc::new(GossipAgent::new(NodeId::new("127.0.0.1", port).unwrap(), cfg));
    agent.start().await.expect("agent start");
    let node = agent.node_id().to_string();

    // The victim's own event, in the shape `TraceRecorder::record` writes.
    agent.kv().append(&format!("reason/victim/{node}"), br#"{"node":"me","kind":"route","detail":{"model":"m"}}"#.to_vec());
    // What an unvalidated recorder for `victim/x` wrote: the same key shape, one segment deeper.
    agent.kv().append(&format!("reason/victim/x/{node}"), br#"{"node":"mallory","kind":"route","detail":{"model":"forged"}}"#.to_vec());

    let ok = poll_until(|| !replay(&agent, "victim").is_empty(), Duration::from_secs(5)).await;
    assert!(ok, "the victim's own event replays");
    let events = replay(&agent, "victim");
    assert_eq!(events.len(), 1, "only the victim's own event replays, not the one injected under victim/x: {events:?}");
    assert_eq!(events[0].detail["model"], "m");
    assert!(replay(&agent, "victim/x").is_empty(), "nothing replays under an id no recorder could have written");
    assert!(TraceRecorder::new(Arc::clone(&agent), "victim/x").is_err(), "and the recorder refuses the id before it writes");

    agent.shutdown_with_timeout(Duration::from_secs(5)).await;
}

/// **A cancelled call is final at the router** (identity-and-lifecycle I4, the entry condition #785's review set
/// for a gateway's mint): the router used to read any error reply as a failed attempt and try the next provider —
/// each attempt a new envelope and a new `call:` term the gateway's cancel does not cover, so the cancelled call
/// would run again. Both providers here answer the built-in `llm.invoke` provider's cancellation
/// (`data.reason` `cancelled`); the route stops at the first with `RouteError::Cancelled` and the second is never
/// asked. Seen failing first: with the router's `is_cancelled` check out, both were asked and the route answered
/// `Exhausted`.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_cancelled_call_is_not_retried_on_the_next_provider() {
    for refuses in [false, true] {
        a_cancelled_call_ends_the_route(refuses).await;
    }
}

/// `refuses`: the provider's node says it, in place of the provider's answer.
async fn a_cancelled_call_ends_the_route(refuses: bool) {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let (agent_a, agent_b) = start_pair().await;
    let asked = Arc::new(AtomicUsize::new(0));
    let mut ads = Vec::new();
    for agent in [&agent_a, &agent_b] {
        ads.push(agent.capabilities().advertise_capability(Capability::new("llm", "fable-c"), Duration::from_secs(60)));
        let mut rx = agent.service().rpc_rx(mycelium::signal_kind::LLM_INVOKE);
        let (agent, asked) = (Arc::clone(agent), Arc::clone(&asked));
        tokio::spawn(async move {
            while let Some(req) = rx.recv().await {
                asked.fetch_add(1, Ordering::SeqCst);
                let body = serde_json::json!({"error": "cancelled", "detail": "cancelled: the call's authority lapsed while it ran", "code": -32603, "data": {"reason": "cancelled"}});
                if refuses {
                    agent.service().rpc_refuse(&req, "cancelled", "the call's authority ended while it ran");
                } else {
                    agent.service().rpc_respond(&req, body.to_string().into_bytes());
                }
            }
        });
    }
    let mut cfg = RouterConfig::default();
    cfg.max_attempts = 3;
    cfg.call_timeout = Duration::from_secs(5);
    cfg.failover_timeout = Duration::from_secs(5);
    let router = InferenceRouter::new(Arc::clone(&agent_a), cfg);
    let q = ModelQuery::new("fable-c");
    assert!(poll_until(|| router.candidates(&q).len() == 2, Duration::from_secs(20)).await, "both providers visible");
    let out = router.call(&q, "stop me", &HashMap::new(), None).await;
    assert!(matches!(&out, Err(mycelium_reason::RouteError::Cancelled { failures, .. }) if failures.is_empty()), "{out:?}");
    assert_eq!(asked.load(Ordering::SeqCst), 1, "the second provider was never asked");
    drop(ads);
    agent_a.shutdown_with_timeout(Duration::from_secs(5)).await;
    agent_b.shutdown_with_timeout(Duration::from_secs(5)).await;
}
