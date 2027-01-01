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

/// Drains what `rx` holds now, as payloads.
fn drained(rx: &mut tokio::sync::mpsc::Receiver<crate::Signal>) -> Vec<Bytes> {
    let mut out = Vec::new();
    while let Ok(s) = rx.try_recv() { out.push(s.payload); }
    out
}

/// A **forced shed** of `kind` at `node`: its only work-bearing subscriber holds one signal and is never read, so the
/// kind's fill is 1.0 and a sheddable signal is shed with certainty; a **tap** (which never counts toward the fill)
/// receives whatever is admitted. Returns both receivers; the held one must outlive the test.
fn forced_shed(node: &GossipAgent, kind: &'static str) -> (tokio::sync::mpsc::Receiver<crate::Signal>, tokio::sync::mpsc::Receiver<crate::Signal>) {
    let held = node.mesh().signal_rx_with_capacity(kind, 1);
    let tap = node.task_ctx.signal_handlers.register_tap(Arc::from(kind), 16);
    assert!(node.mesh().emit(kind, SignalScope::Individual(node.node_id().clone()), Bytes::from_static(b"fills")));
    assert_eq!(node.task_ctx.signal_handlers.fill_ratio(&Arc::from(kind)), 1.0, "{kind}'s worker is full");
    (held, tap)
}

/// **Under a forced shed at the receiver, a consensus proposal and a phase-2 vote are still delivered; another kind
/// is still shed** (consensus messages are never shed, `signal::never_shed`; the carrier flake's cause, #873). B holds
/// each kind at fill 1.0 (`forced_shed`). A sends each kind once Cluster-scoped (sheddable) and then once Individual to
/// B (never shed; the same kind, so the same shard and writer, so it arrives second — the structural sign the first was
/// handled). B's tap sees both consensus signals and only the marker of the other kind, and B counts one shed, of the
/// other kind. Seen failing first without the exemption: the tap saw only the markers of the consensus kinds, and
/// `consensus.propose` and `consensus.vote` each read `shed_inbound = 1`.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn under_a_forced_shed_a_consensus_proposal_and_vote_are_delivered_and_another_kind_is_shed() {
    const KINDS: [&str; 3] = ["consensus.propose", "consensus.vote", "app.work"];
    let (pa, pb) = (alloc_port(), alloc_port());
    let a = GossipAgent::new(NodeId::new("127.0.0.1", pa).unwrap(), config(|c| c.bind_port = pa));
    let b = GossipAgent::new(NodeId::new("127.0.0.1", pb).unwrap(), config(|c| {
        c.bind_port = pb;
        c.bootstrap_peers = vec![NodeId::new("127.0.0.1", pa).unwrap()];
    }));
    a.start().await.unwrap();
    b.start().await.unwrap();
    assert!(until(Duration::from_secs(10), || !a.peers().is_empty() && !b.peers().is_empty()).await, "the two nodes connect");
    let mut held = Vec::new();
    let mut taps = Vec::new();
    for k in KINDS {
        let (h, t) = forced_shed(&b, k);
        held.push(h);
        taps.push(t);
    }
    for k in KINDS {
        assert!(a.mesh().emit(k, SignalScope::Cluster, Bytes::from_static(b"cluster")));
        assert!(a.mesh().emit(k, SignalScope::Individual(b.node_id().clone()), Bytes::from_static(b"marker")));
    }
    let mut seen: Vec<Vec<Bytes>> = vec![Vec::new(); KINDS.len()];
    let arrived = until(Duration::from_secs(10), || {
        for (i, t) in taps.iter_mut().enumerate() { seen[i].extend(drained(t)); }
        seen.iter().all(|s| s.iter().any(|p| p.as_ref() == b"marker"))
    }).await;
    assert!(arrived, "every marker reached B: {seen:?}");
    let got = |i: usize| seen[i].iter().filter(|p| p.as_ref() != b"fills").map(|p| String::from_utf8_lossy(p).into_owned()).collect::<Vec<_>>();
    assert_eq!(got(0), ["cluster", "marker"], "the consensus proposal was delivered under the shed");
    assert_eq!(got(1), ["cluster", "marker"], "the consensus vote was delivered under the shed");
    assert_eq!(got(2), ["marker"], "another kind is still shed");
    for k in ["consensus.propose", "consensus.vote"] {
        assert_eq!(drops_of(&b, k).at(SignalDropDoor::ShedInbound), 0, "{k}: {:?}", drops_of(&b, k));
    }
    assert_eq!(b.system_stats().signals_shed_inbound, 1, "the one shed is the other kind's");
    drop(held);
    a.shutdown().await;
    b.shutdown().await;
}

/// **A consensus signal this node emits while a gossip shard is full is delivered to its own subscribers, not shed —
/// and, when not queued, counted; another kind is shed and counted.** An agent that is not started drains nothing, and
/// its shards hold one frame each: the first proposal fills its shard, so every later emit reads the shard fill as
/// 1.0 (a sheddable signal is shed with certainty) and the proposal's own shard is full. Taps see what is delivered.
/// Seen failing first without the exemption: the proposal's tap saw only the first, and `shed_local` read 1 for it.
#[test]
fn a_consensus_signal_emitted_into_a_full_shard_is_delivered_locally_and_counted_unqueued() {
    const PROPOSE: &str = "consensus.propose";
    let a = GossipAgent::new(NodeId::new("127.0.0.1", 0).unwrap(), config(|c| { c.gossip_channel_capacity = 1; c.gossip_shards = 1; }));
    let mut propose_tap = a.task_ctx.signal_handlers.register_tap(Arc::from(PROPOSE), 16);
    let mut other_tap = a.task_ctx.signal_handlers.register_tap(Arc::from("app.work"), 16);
    assert!(a.mesh().emit(PROPOSE, SignalScope::Cluster, Bytes::from_static(b"first")), "the first fits");
    assert!(!a.mesh().emit(PROPOSE, SignalScope::Cluster, Bytes::from_static(b"second")), "the second is not queued");
    let _ = a.mesh().emit("app.work", SignalScope::Cluster, Bytes::from_static(b"work"));
    assert_eq!(drained(&mut propose_tap), [Bytes::from_static(b"first"), Bytes::from_static(b"second")], "both proposals were delivered here");
    assert!(drained(&mut other_tap).is_empty(), "the other kind was shed");
    let after = drops_of(&a, PROPOSE);
    assert_eq!((after.at(SignalDropDoor::ShedLocal), after.at(SignalDropDoor::OutboundUnqueued)), (0, 1), "{after:?}");
    let s = a.system_stats();
    assert_eq!(s.signals_shed_local, 1, "the one local shed is the other kind's");
    assert!(s.signal_emits_unqueued >= 1);
    // An `Individual` frame the same shard refuses is counted by name as well; the Cluster ones above are not, nor the question for the
    // peer's name that goes out beside it, which is asked again and is nobody's work.
    let named = || a.task_ctx.transport_bounds.individual_drops.at(mycelium_core::bounds::IndividualDoor::ShardFull);
    assert_eq!(named(), 0);
    assert!(!a.mesh().emit(PROPOSE, SignalScope::Individual(NodeId::new("127.0.0.1", 1).unwrap()), Bytes::from_static(b"reply")));
    assert_eq!(named(), 1);
}

/// `signal::never_shed` is exactly the engine's four kinds: an invented `consensus.` kind is shed as any other.
#[test]
fn only_the_four_consensus_kinds_are_never_shed() {
    for k in mycelium_core::signal::signal_kind::CONSENSUS_KINDS { assert!(mycelium_core::signal::never_shed(k), "{k}"); }
    for k in ["consensus.other", "consensus", "app.work", "boundary.opaque", ""] {
        assert!(!mycelium_core::signal::never_shed(k), "{k}");
    }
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

/// **Every emitter counts a frame it could not queue** (#873's review, finding 3): `emit_signal_ordered` and
/// `emit_signal_control`'s shared copy, beside `emit_signal`. An agent that is not started drains nothing, and its
/// shards hold one frame: the first emit fills every later emit's view of its shard only if they share it, so each
/// emitter is driven on one kind until its own emit is refused. Seen failing first without the two counts: the
/// totals read 0 for the ordered and the control emits.
#[test]
fn every_emitter_counts_a_frame_it_could_not_queue() {
    let a = GossipAgent::new(NodeId::new("127.0.0.1", 0).unwrap(), config(|c| {
        c.gossip_channel_capacity = 1;
        c.gossip_shards = 1;
    }));
    let unqueued = || a.task_ctx.signal_handlers.drops_at(SignalDropDoor::OutboundUnqueued);
    assert!(a.mesh().emit("app.fill", SignalScope::Cluster, Bytes::from_static(b"fills")), "the one shard takes one frame");
    assert_eq!(unqueued(), 0);
    assert!(!a.mesh().emit_ordered("consensus.vote", SignalScope::Cluster, Bytes::from_static(b"ordered")), "the shard is full");
    assert_eq!(unqueued(), 1, "the ordered emit is counted");
    assert_eq!(drops_of(&a, "consensus.vote").at(SignalDropDoor::OutboundUnqueued), 1, "by kind, too");
    let sent = mycelium_core::ops::emit_signal_control(&a.task_ctx, Arc::from("consensus.nack"), a.node_id().clone(),
        Bytes::from_static(b"control"), mycelium_core::control_lane::ControlFrame::Request);
    assert!(!sent.shared, "the shared copy was not queued");
    assert_eq!(unqueued(), 2, "the control emit's shared copy is counted");
}

/// **A message that does not decode counts once, however many receivers here decode it** (#873's review, finding 4).
/// Two proposals are in flight on this node, each listening for votes; one undecodable `consensus.vote` reaches both.
/// Each proposal then reads a refusal of its own slot — after the bad vote, since each listens to votes first — and
/// ends, so by the time both have returned each has decoded the bad vote. Seen failing first counting per decode:
/// `unverified` read 2.
#[cfg(feature = "consensus")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_bad_vote_decoded_by_two_proposals_counts_once() {
    use crate::consensus::{encode_consensus_msg, ConsensusMsg};
    use std::sync::atomic::Ordering::Relaxed;
    let p = alloc_port();
    let a = Arc::new(GossipAgent::new(NodeId::new("127.0.0.1", p).unwrap(), config(|c| c.bind_port = p)));
    a.start().await.unwrap();
    let mut prepares = a.task_ctx.signal_handlers.register_tap(Arc::from("consensus.propose"), 16);
    let cfg = crate::ConsensusConfig {
        quorum_size: 3, max_ballots: 1, phase1_timeout: Duration::from_secs(60), ballot_retry_jitter_ms: 0,
        rival_wait: Duration::ZERO, // nobody decides these slots, and a refused proposal would wait 60 s for it
        ..crate::ConsensusConfig::default()
    };
    let run = |slot: &'static str| {
        let (a, cfg) = (Arc::clone(&a), cfg.clone());
        tokio::spawn(async move { a.consensus().cluster_propose(slot, Bytes::from_static(b"v"), cfg).await })
    };
    let (p1, p2) = (run("drops/one"), run("drops/two"));
    // Each proposal listens for votes before it sends its prepare: two prepares seen means both listen.
    let mut seen = 0;
    while seen < 2 {
        tokio::time::timeout(Duration::from_secs(30), prepares.recv()).await.expect("a prepare").expect("open");
        seen += 1;
    }
    let me = || SignalScope::Individual(a.node_id().clone());
    assert!(a.mesh().emit("consensus.vote", me(), Bytes::from_static(b"not a consensus message")));
    for slot in ["drops/one", "drops/two"] {
        let refusal = ConsensusMsg::Nack { slot: Arc::from(slot), seen_ballot: 1 << 40 };
        assert!(a.mesh().emit("consensus.nack", me(), encode_consensus_msg(&refusal)));
    }
    for p in [p1, p2] {
        let r = tokio::time::timeout(Duration::from_secs(30), p).await.expect("the refusal ends the proposal").unwrap();
        assert!(!matches!(r, crate::ConsensusResult::Committed { .. }), "{r:?}");
    }
    assert_eq!(a.task_ctx.consensus_refused.unverified.load(Relaxed), 1, "one bad message, counted once");
    a.shutdown().await;
}

/// **The drop counters are on `GET /stats`** (#873's review, finding 8): every door's total, the consensus kinds by
/// door, and the engine's refusals — read from the route after one undecodable proposal. Seen failing first with the
/// fields removed from the route.
#[cfg(all(feature = "consensus", feature = "gateway"))]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_drop_counters_are_on_stats() {
    use std::sync::atomic::Ordering::Relaxed;
    let (p, http) = (alloc_port(), alloc_port());
    let a = GossipAgent::new(NodeId::new("127.0.0.1", p).unwrap(), config(|c| { c.bind_port = p; c.http_port = Some(http); }));
    a.start().await.unwrap();
    let _l = a.consensus().start_consensus_listener(crate::ConsensusConfig::default());
    assert!(a.mesh().emit("consensus.propose", SignalScope::Individual(a.node_id().clone()), Bytes::from_static(b"junk")));
    assert!(until(Duration::from_secs(10), || a.task_ctx.consensus_refused.unverified.load(Relaxed) == 1).await);
    let stats: serde_json::Value = reqwest::Client::new().get(format!("http://127.0.0.1:{http}/stats"))
        .send().await.unwrap().json().await.unwrap();
    for k in ["signals_shed_inbound", "signals_shed_local", "signal_forwards_dropped", "signal_emits_unqueued", "signal_handler_drops",
              "signal_forwards_closed", "signal_relays_hops_spent", "signal_later_copies_more_hops",
              "signal_later_copies_more_hops_spent_first"] {
        assert!(stats[k].is_u64(), "{k}: {stats}");
    }
    assert_eq!(stats["consensus_messages_refused"], serde_json::json!({ "unverified": 1, "abstained": 0 }), "{stats}");
    let by_kind = stats["consensus_signal_drops"].as_object().unwrap_or_else(|| panic!("{stats}"));
    let mut kinds: Vec<&str> = by_kind.keys().map(String::as_str).collect();
    kinds.sort_unstable();
    assert_eq!(kinds, ["consensus.commit", "consensus.nack", "consensus.propose", "consensus.vote"]);
    for (kind, doors) in by_kind {
        assert_eq!(doors, &serde_json::json!({ "shed_inbound": 0, "shed_local": 0, "forward_full": 0, "handler_full": 0,
            "outbound_unqueued": 0, "forward_closed": 0 }), "{kind}");
    }
    a.shutdown().await;
}
