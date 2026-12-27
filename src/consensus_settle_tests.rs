//! What a proposal that did not commit is told ([`ConsensusEngine::settle`], #877, #882): the slot's live decision and
//! nothing else, and "committed" for its own decision only. A child of `consensus`, for the engine's private parts.

use super::*;
use crate::consensus_life::{marker_key, record_key, sentinel_key, Envelope, Term, SENTINEL};
use crate::GossipAgent;

const SLOT: &str = "settle/x";

async fn solo() -> (GossipAgent, ConsensusEngine) {
    let mut cfg = crate::GossipConfig::default();
    cfg.bind_port = crate::test_util::alloc_port();
    let a = GossipAgent::new(NodeId::new("127.0.0.1", cfg.bind_port).unwrap(), cfg);
    a.start().await.unwrap();
    let engine = crate::agent::electorate::engine(&a.task_ctx);
    (a, engine)
}

fn envelope(value: &'static [u8], proposer: &NodeId, lineage: u64, token: u64) -> Envelope {
    let expires_at_ms = mycelium_core::sim_seam::wall_now_ms() + 60_000;
    Envelope::new(SLOT, Bytes::from_static(value), Term::Lease { ms: 60_000, expires_at_ms }, lineage, proposer.clone(), token)
}

fn plant(e: &ConsensusEngine, ballot: u64, env: &Envelope) {
    e.kv_set_returning(sentinel_key(SLOT), Bytes::from_static(&SENTINEL));
    e.kv_set_returning(record_key(SLOT, ballot), env.stored().0);
}

fn timeout() -> Proposed {
    Err(ConsensusResult::Timeout { slot: Arc::from(SLOT), ballots_tried: 3, votes_last_ballot: 1, quorum_required: 2 })
}

/// A proposal of `own` whose ballots are spent, the last one refused before it could be proposed.
fn spent(own: &Envelope, claimed: bool) -> Ending {
    Ending { own: Some(own.clone()), claimed, spent: Some((LastAttempt::Contended, 1)), ..Ending::new(Duration::MAX) }
}

/// **"Committed" is this proposal's own live decision, and no other.** Each case plants what the slot holds when a
/// proposal of `own` has spent its ballots. Seen failing first with the check planted as "the value is the caller's": the
/// unclaimed, the renewed and the replaced cases read `Committed`.
#[tokio::test]
async fn a_spent_proposal_is_told_committed_only_for_its_own_live_decision() {
    let (a, e) = solo().await;
    let (me, rival) = (a.node_id().clone(), NodeId::new("127.0.0.1", 1).unwrap());
    let own = envelope(b"mine", &me, 1, 10);

    // Nothing decided: the timeout stands.
    assert!(matches!(e.settle(timeout(), &spent(&own, true), Duration::ZERO).await, Err(ConsensusResult::Timeout { .. })), "nothing decided");

    // Its own envelope, adopted by a rival and committed under the rival's ballot.
    plant(&e, 3, &own);
    match e.settle(timeout(), &spent(&own, true), Duration::ZERO).await {
        Ok(r) => assert_eq!((r.ballot, &*r.value, r.local_durability), (3, b"mine".as_slice(), crate::LocalDurability::NotConfigured)),
        other => panic!("its own decision was reported as {other:?}"),
    }
    // The same record, with nothing accepted here during this proposal: a member that heard the proposal can write it.
    assert!(matches!(e.settle(timeout(), &spent(&own, false), Duration::ZERO).await, Err(ConsensusResult::AlreadyDecided { ballot: 3, .. })), "UNCLAIMED");
    // A renewal that did not get through: the earlier term still stands, and this one was not committed. It is told so.
    let renewal = envelope(b"mine", &me, 1, 11);
    assert_eq!(renewal.identity(), own.identity(), "a renewal keeps the identity, so the identity cannot tell them apart");
    let mut end = Ending { claimed: true, spent: Some((LastAttempt::Contended, 1)), ..Ending::new(Duration::MAX) };
    end.proposes(&e, SLOT, &renewal, true, 1);
    assert!(matches!(e.settle(timeout(), &end, Duration::ZERO).await, Err(ConsensusResult::Timeout { .. })), "NOT RENEWED: the term it wanted to extend was read as an answer");
    // Nor when it stopped at that term because it had come to carry another's value.
    let stopped = Err(ConsensusResult::AlreadyDecided { slot: Arc::from(SLOT), ballot: 3 });
    assert!(matches!(e.settle(stopped, &end, Duration::ZERO).await, Err(ConsensusResult::Timeout { .. })), "NOT RENEWED: stopped at its own earlier term");
    // The earlier term arrived only after the renewal was proposed: decided meanwhile, and not this proposal's.
    assert!(matches!(e.settle(timeout(), &spent(&renewal, true), Duration::ZERO).await, Err(ConsensusResult::AlreadyDecided { .. })), "RENEWED");
    // A caller that takes only votes counted here is not told committed for a record.
    let counted = Ending { counted_here: true, ..spent(&own, true) };
    assert!(matches!(e.settle(timeout(), &counted, Duration::ZERO).await, Err(ConsensusResult::AlreadyDecided { .. })), "NOT COUNTED HERE");

    // Another value was decided above it: the older record is still held, and is not what the slot says.
    plant(&e, 5, &envelope(b"theirs", &rival, 5, 20));
    assert!(matches!(e.settle(timeout(), &spent(&own, true), Duration::ZERO).await, Err(ConsensusResult::Superseded { ballot: 5, .. })), "SUPERSEDED: told committed for a decision another one replaced");

    // Its own decision again, and over: released.
    plant(&e, 7, &own);
    assert!(e.settle(timeout(), &spent(&own, true), Duration::ZERO).await.is_ok(), "plant: live at 7");
    release_envelope(&a.task_ctx, SLOT, &own);
    assert!(a.kv().get(&marker_key(SLOT, own.lineage, &me)).is_some(), "plant: the release marker");
    assert!(matches!(e.settle(timeout(), &spent(&own, true), Duration::ZERO).await, Err(ConsensusResult::Timeout { .. })), "OVER: told committed for a decision that has ended");
    a.shutdown().await;
}

/// **A refusal names the caller's value, not the one the proposal had adopted by then.** After phase 1 adopts a rival's
/// value the proposal carries it, and stopping at the live decision of that value used to read `AlreadyDecided`, "decided
/// for your value", to a caller whose value lost. Seen failing first on the unfixed loop's rule: `AlreadyDecided`.
#[tokio::test]
async fn a_refusal_is_judged_by_the_callers_value() {
    let (a, e) = solo().await;
    let theirs = envelope(b"theirs", &NodeId::new("127.0.0.1", 1).unwrap(), 2, 20);
    plant(&e, 2, &theirs);
    let own = envelope(b"mine", a.node_id(), 1, 10);
    let end = Ending { own: Some(own), claimed: false, spent: None, ..Ending::new(Duration::MAX) };
    let said = Err(ConsensusResult::AlreadyDecided { slot: Arc::from(SLOT), ballot: 2 });
    assert!(matches!(e.settle(said, &end, Duration::ZERO).await, Err(ConsensusResult::Superseded { .. })), "told its value was decided");
    a.shutdown().await;
}

/// **It waits for a decision only when another proposer was ahead, and no longer than it was given.**
#[tokio::test]
async fn only_a_refused_ballot_waits_and_only_as_long_as_it_may() {
    let (a, e) = solo().await;
    let own = envelope(b"mine", a.node_id(), 1, 10);
    let wait = Duration::from_millis(400);
    for (last, waits) in [(LastAttempt::Contended, true), (LastAttempt::Vote, false),
        (LastAttempt::Prepare { others: 0 }, false), (LastAttempt::Blocked, false)] {
        let t = std::time::Instant::now();
        let end = Ending { own: Some(own.clone()), claimed: true, spent: Some((last, 0)), ..Ending::new(Duration::MAX) };
        assert!(matches!(e.settle(timeout(), &end, wait).await, Err(ConsensusResult::Timeout { .. })));
        assert_eq!(t.elapsed() >= wait, waits, "{last:?} took {:?}", t.elapsed());
    }
    // A decision that lands while it waits ends the wait.
    let theirs = envelope(b"theirs", &NodeId::new("127.0.0.1", 1).unwrap(), 2, 20);
    let end = spent(&own, true);
    let (said, ()) = tokio::join!(e.settle(timeout(), &end, Duration::from_secs(30)), async {
        tokio::time::sleep(Duration::from_millis(100)).await;
        plant(&e, 2, &theirs);
    });
    assert!(matches!(said, Err(ConsensusResult::Superseded { .. })), "{said:?}");
    a.shutdown().await;
}

/// **Standing back ends when the rival has decided, when its promise is no longer good, when the caller's time is up, and at
/// its own bound** (#882). It holds only while this node's own acceptor is promised to another proposer, or has not yet heard
/// the ballot that refused this one.
#[tokio::test]
async fn a_proposer_stands_back_only_while_its_rival_may_win_and_never_past_its_bound() {
    let (a, e) = solo().await;
    let rival = NodeId::new("127.0.0.1", 1).unwrap();
    let slot: Arc<str> = Arc::from(SLOT);
    let promised_to = |to: u64| { a.task_ctx.consensus_accepted.pin().insert(Arc::clone(&slot), AcceptorSlot { promised: 5, promised_to: Some(to), ..AcceptorSlot::default() }); };
    let took = |may: Duration, refused_by: u64| { let e = &e; async move {
        let (t, end) = (std::time::Instant::now(), Ending::new(may));
        e.stand_back(SLOT, (5, refused_by), &mut Rivals::listen(&e.task_ctx), &end).await;
        t.elapsed()
    } };
    // Promised to itself, at the ballot that refused it: the one that is ahead draws at once.
    promised_to(a.node_id().id_hash());
    assert!(took(Duration::MAX, 5).await < Duration::from_millis(200), "it stood back for itself");
    // The refusal names a ballot this acceptor has not heard of: its rival's prepare is on its way.
    assert!(took(Duration::MAX, 9).await >= STAND_BACK_MAX);
    // Promised to a rival that says nothing more: the bound, or the caller's time if that is less.
    promised_to(rival.id_hash());
    let t = took(Duration::MAX, 5).await;
    assert!(t >= STAND_BACK_MAX && t < Duration::from_secs(5), "a rival that died cost {t:?}");
    let t = took(Duration::from_millis(100), 5).await;
    assert!(t >= Duration::from_millis(100) && t < STAND_BACK_MAX, "with 100 ms to spare it took {t:?}");
    // The rival decides while it waits.
    let (t, ()) = tokio::join!(took(Duration::MAX, 5), async {
        tokio::time::sleep(Duration::from_millis(100)).await;
        plant(&e, 5, &envelope(b"theirs", &rival, 5, 20));
    });
    assert!(t < STAND_BACK_MAX, "it waited {t:?}, past the rival's decision");
    // …and that decision ends: the promise it was made under holds nobody back.
    release_envelope(&a.task_ctx, SLOT, &envelope(b"theirs", &rival, 5, 20));
    assert!(e.live_digest(SLOT).is_none(), "plant: the decision is over");
    assert!(took(Duration::MAX, 5).await < Duration::from_millis(200), "a promise for a decision that is over held it back");
    a.shutdown().await;
}

/// **Of proposers that drew the same ballot, one goes ahead** (#882). Each one's own acceptor is promised to itself, so only
/// the prepares they hear tell them apart: the node that sorts higher does not wait, the other does. Seen failing first
/// without the comparison: neither waited, and with three members 8 of 120 elections had no leader.
#[tokio::test]
async fn of_two_proposers_at_one_ballot_the_one_that_sorts_lower_stands_back() {
    let (a, e) = solo().await;
    let me = a.node_id().id_hash();
    let slot: Arc<str> = Arc::from(SLOT);
    a.task_ctx.consensus_accepted.pin().insert(Arc::clone(&slot), AcceptorSlot { promised: 5, promised_to: Some(me), ..AcceptorSlot::default() });
    // Every port: this node's own hash can sort above, or below, all of a hundred (CI on #1199).
    let other = |above: bool| (1..=65_535).map(|p| NodeId::new("127.0.0.1", p).unwrap()).find(|n| (n.id_hash() > me) == above).unwrap();
    for (rival, ballot, waits) in [(other(true), 5, true), (other(false), 5, false), (other(false), 6, true), (other(true), 4, false)] {
        let mut rivals = Rivals::listen(&a.task_ctx);
        let prepare = ConsensusMsg::PrepareTerm { slot: Arc::clone(&slot), ballot, proposer: rival.clone() };
        assert!(a.mesh().emit(consensus_kind::PROPOSE, SignalScope::Individual(a.node_id().clone()), encode_consensus_msg(&prepare)));
        // The control: a prepare for another slot whose name holds this one's says nothing about it.
        let nested = ConsensusMsg::PrepareTerm { slot: Arc::from("settle/x/deeper"), ballot: 99, proposer: rival };
        assert!(a.mesh().emit(consensus_kind::PROPOSE, SignalScope::Individual(a.node_id().clone()), encode_consensus_msg(&nested)));
        assert_eq!(e.rival_ahead(SLOT, (5, 5), &mut rivals), waits, "a rival at ballot {ballot}, sorting {}", if waits == (ballot == 5) { "higher" } else { "lower" });
    }
    a.shutdown().await;
}

/// **A decision a rival committed is claimed for this disk as this node's own commit is** (#1152): a log that does not answer
/// costs one bound for all the records, the answer is `Unknown`, and every record is in the log's hands. Seen failing first
/// with a wait for each record, and `Failed`, which says that the log answered.
#[tokio::test(start_paused = true)]
async fn an_own_decision_a_rival_committed_waits_once_for_a_log_that_does_not_answer() {
    use mycelium_core::persistence::{WalHandle, WalMsg};
    const BOUND_MS: u64 = 4_000;
    let mut cfg = crate::GossipConfig::default();
    cfg.persistence = Some(crate::config::PersistenceConfig::new(std::env::temp_dir().join("never-opened")));
    cfg.bind_port = crate::test_util::alloc_port();
    let a = GossipAgent::new(NodeId::new("127.0.0.1", cfg.bind_port).unwrap(), cfg);
    let (tx, mut log) = tokio::sync::mpsc::channel(64);
    assert!(a.task_ctx.wal.set(Arc::new(WalHandle::from_parts(tx, crate::config::SyncMode::Flush).with_ack_timeout_ms(BOUND_MS))).is_ok());
    let e = crate::agent::electorate::engine(&a.task_ctx);
    let own = envelope(b"mine", a.node_id(), 1, 10);
    plant(&e, 3, &own);

    let since = tokio::time::Instant::now();
    let r = e.settle(timeout(), &spent(&own, true), Duration::ZERO).await.expect("its own decision");
    let took = since.elapsed();
    assert!(matches!(r.local_durability, crate::LocalDurability::Unknown(_)), "{r:?}");
    assert!(took < Duration::from_millis(BOUND_MS * 3 / 2), "one bound, not one a record: {took:?}");
    let mut handed = Vec::new();
    while let Ok(m) = log.try_recv() { if let WalMsg::Append { entry, .. } = m { handed.push(entry.key.to_string()); } }
    for key in [sentinel_key(SLOT), record_key(SLOT, 3), format!("{}{SLOT}", consensus_ns::DECIDED)] {
        assert!(handed.contains(&key), "{key} was not handed to the log: {handed:?}");
    }
}
