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
    Ending { own: Some(own.clone()), claimed, spent: Some((LastAttempt::Contended, 1)) }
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
    // A renewal that did not get through: the earlier term still stands, and this one was not committed.
    let renewal = envelope(b"mine", &me, 1, 11);
    assert_eq!(renewal.identity(), own.identity(), "a renewal keeps the identity, so the identity cannot tell them apart");
    assert!(matches!(e.settle(timeout(), &spent(&renewal, true), Duration::ZERO).await, Err(ConsensusResult::AlreadyDecided { .. })), "RENEWED");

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
    let end = Ending { own: Some(own), claimed: false, spent: None };
    let said = Err(ConsensusResult::AlreadyDecided { slot: Arc::from(SLOT), ballot: 2 });
    assert!(matches!(e.settle(said, &end, Duration::ZERO).await, Err(ConsensusResult::Superseded { .. })), "told its value was decided");
    a.shutdown().await;
}

/// **It waits for a decision only when another proposer was ahead before the vote, and no longer than it was given.**
#[tokio::test]
async fn only_a_refused_ballot_waits_and_only_as_long_as_it_may() {
    let (a, e) = solo().await;
    let own = envelope(b"mine", a.node_id(), 1, 10);
    let wait = Duration::from_millis(400);
    for (last, waits) in [(LastAttempt::Contended, true), (LastAttempt::Outrun, false), (LastAttempt::Vote, false),
        (LastAttempt::Prepare { others: 0 }, false), (LastAttempt::Blocked, false)] {
        let t = std::time::Instant::now();
        let end = Ending { own: Some(own.clone()), claimed: true, spent: Some((last, 0)) };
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
