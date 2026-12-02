//! **Every consensus message this node loses is counted** (the maintainer's decision of 2026-12-02: the receiver's
//! load-shed of Layer III messages, uncounted until now, is a defect). Detection, not prevention: each test forces
//! one drop structurally — a subscriber channel held full, a gossip shard nothing drains — and reads the counter
//! that names it. Each was seen failing first with its count removed: the counter read 0.

use crate::test_util::alloc_port;
use crate::{GossipAgent, GossipConfig, NodeId, SignalScope};
use bytes::Bytes;
use mycelium_core::signal::{SignalDropDoor, WatchedSignalDrops};
use std::{sync::Arc, time::Duration};

/// Polls `f` until it holds or `within` passes; the caller asserts on what it returns.
async fn until(within: Duration, mut f: impl FnMut() -> bool) -> bool {
    let deadline = tokio::time::Instant::now() + within;
    while tokio::time::Instant::now() < deadline {
        if f() { return true; }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    f()
}

fn config(f: impl FnOnce(&mut GossipConfig)) -> GossipConfig {
    let mut c = GossipConfig::default();
    f(&mut c);
    c
}

fn drops_of(a: &GossipAgent, kind: &str) -> WatchedSignalDrops {
    a.system_stats().consensus_signal_drops.into_iter().find(|w| w.kind == kind)
        .unwrap_or_else(|| panic!("{kind} is a watched consensus kind"))
}

/// The four kinds the agent watches are the engine's own.
#[cfg(feature = "consensus")]
#[test]
fn the_watched_consensus_kinds_are_the_engines() {
    use crate::consensus_kind as k;
    assert_eq!(crate::agent::CONSENSUS_SIGNAL_KINDS, [k::PROPOSE, k::VOTE, k::COMMIT, k::NACK]);
    let a = GossipAgent::new(NodeId::new("127.0.0.1", 0).unwrap(), GossipConfig::default());
    let kinds: Vec<String> = a.system_stats().consensus_signal_drops.into_iter().map(|w| w.kind).collect();
    assert_eq!(kinds, ["consensus.commit", "consensus.nack", "consensus.propose", "consensus.vote"]);
}

/// **A Cluster- or Group-scope consensus vote received while its kind reads full is shed, and counted** — the
/// receiver's load-shed, the drop the carrier flake's second failure fitted (a phase-2 vote rides the proposal's
/// Group scope, so it takes this branch; Cluster takes the same one and needs no roster to have converged). B holds
/// its only `consensus.vote` subscriber full, so the kind's fill is 1.0 and the shed is certain. A then sends one
/// Cluster vote — shed — and one Individual vote, which bypasses the shed and is refused by the full channel: the
/// same kind, so the same shard and writer, so it arrives after the first, and its `handler_full` is the structural
/// sign that the Cluster vote has been handled. Seen failing first with the count removed from `connection.rs`:
/// `shed_inbound` read 0.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_shed_consensus_vote_is_counted_at_the_receiver() {
    const VOTE: &str = "consensus.vote";
    let (pa, pb) = (alloc_port(), alloc_port());
    let a = GossipAgent::new(NodeId::new("127.0.0.1", pa).unwrap(), config(|c| c.bind_port = pa));
    let b = GossipAgent::new(NodeId::new("127.0.0.1", pb).unwrap(), config(|c| {
        c.bind_port = pb;
        c.bootstrap_peers = vec![NodeId::new("127.0.0.1", pa).unwrap()];
    }));
    a.start().await.unwrap();
    b.start().await.unwrap();
    assert!(until(Duration::from_secs(10), || !a.peers().is_empty() && !b.peers().is_empty()).await, "the two nodes connect");

    // B's only subscriber of the kind holds one signal and is never read: the kind reads full.
    let _held = b.mesh().signal_rx_with_capacity(VOTE, 1);
    assert!(b.mesh().emit(VOTE, SignalScope::Individual(b.node_id().clone()), Bytes::from_static(b"fills")));
    assert_eq!(b.task_ctx.signal_handlers.fill_ratio(&Arc::from(VOTE)), 1.0, "B's vote subscriber is full");
    assert_eq!(drops_of(&b, VOTE).at(SignalDropDoor::ShedInbound), 0);

    assert!(a.mesh().emit(VOTE, SignalScope::Cluster, Bytes::from_static(b"shed")));
    assert!(a.mesh().emit(VOTE, SignalScope::Individual(b.node_id().clone()), Bytes::from_static(b"after")));
    assert!(until(Duration::from_secs(10), || drops_of(&b, VOTE).at(SignalDropDoor::HandlerFull) >= 1).await,
        "the Individual vote reached B's full channel: {:?}", drops_of(&b, VOTE));

    let at_b = drops_of(&b, VOTE);
    assert_eq!(at_b.at(SignalDropDoor::ShedInbound), 1, "the Cluster vote was shed at B, and counted: {at_b:?}");
    assert_eq!(b.system_stats().signals_shed_inbound, 1, "and in the total");
    a.shutdown().await;
    b.shutdown().await;
}

/// **A consensus signal this node emits while a gossip shard is full is shed before its own subscribers, and not
/// queued — each counted.** An agent that is not started drains nothing, and its shards hold one frame each: the
/// first proposal fills its shard, so the second reads the shard fill as 1.0 (shed with certainty) and finds the shard
/// full. Seen failing first with the two counts removed from `ops.rs`: both read 0.
#[test]
fn a_consensus_signal_emitted_into_a_full_shard_is_counted_shed_and_unqueued() {
    const PROPOSE: &str = "consensus.propose";
    let a = GossipAgent::new(NodeId::new("127.0.0.1", 0).unwrap(), config(|c| c.gossip_channel_capacity = 1));
    assert!(a.mesh().emit(PROPOSE, SignalScope::Cluster, Bytes::from_static(b"first")), "the first fits");
    let before = drops_of(&a, PROPOSE);
    assert_eq!((before.at(SignalDropDoor::ShedLocal), before.at(SignalDropDoor::OutboundUnqueued)), (0, 0));
    assert!(!a.mesh().emit(PROPOSE, SignalScope::Cluster, Bytes::from_static(b"second")), "the second is not queued");
    let after = drops_of(&a, PROPOSE);
    assert_eq!((after.at(SignalDropDoor::ShedLocal), after.at(SignalDropDoor::OutboundUnqueued)), (1, 1), "{after:?}");
    let s = a.system_stats();
    assert_eq!((s.signals_shed_local, s.signal_emits_unqueued), (1, 1));
}

/// **The engine counts the consensus messages it receives and does not act on**: a payload that does not decode
/// (`unverified`), and — with `abstain_when_opaque` — a proposal skipped while this node reads itself opaque
/// (`abstained`). Each message is a `consensus.propose` this node sends itself, so its own listener handles it in
/// order. Seen failing first with both counts removed from `consensus.rs`: `unverified` stayed 0.
#[cfg(feature = "consensus")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_engine_counts_what_it_refuses_and_what_it_abstains_from() {
    use std::sync::atomic::Ordering::Relaxed;
    let p = alloc_port();
    let a = GossipAgent::new(NodeId::new("127.0.0.1", p).unwrap(), config(|c| c.bind_port = p));
    a.start().await.unwrap();
    let _l = a.consensus().start_consensus_listener(crate::ConsensusConfig {
        abstain_when_opaque: true, ..crate::ConsensusConfig::default()
    });
    let refused = || (a.task_ctx.consensus_refused.unverified.load(Relaxed), a.task_ctx.consensus_refused.abstained.load(Relaxed));
    let me = || SignalScope::Individual(a.node_id().clone());
    assert_eq!(refused(), (0, 0));

    assert!(a.mesh().emit(crate::consensus_kind::PROPOSE, me(), Bytes::from_static(b"not a consensus message")));
    assert!(until(Duration::from_secs(10), || refused().0 == 1).await, "the undecodable proposal is counted: {:?}", refused());

    // This node reads itself opaque: the next proposal is abstained from, whatever it holds.
    let mark = mycelium_core::signal::LoadState { fill_ratio: 1.0, is_opaque: true, written_at_ms: mycelium_core::sim_seam::wall_now_ms() };
    assert!(a.kv().set(format!("{}{}/test", mycelium_core::signal::kv_ns::LOAD, a.node_id()), mycelium_core::signal::encode_load_state(&mark)));
    assert!(a.mesh().emit(crate::consensus_kind::PROPOSE, me(), Bytes::from_static(b"not a consensus message")));
    assert!(until(Duration::from_secs(10), || refused().1 == 1).await, "the abstention is counted: {:?}", refused());
    assert_eq!(refused(), (1, 1), "abstained from, not decoded");
    a.shutdown().await;
}
