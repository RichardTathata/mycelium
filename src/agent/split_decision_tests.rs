//! **#1133 step 1: the split-decision detector**, door by door (E1–E7), the honest operations that must never trip it
//! (N1–N8), and the review's orderings. The pure predicate's tests are in `consensus_life::tests`.
//!
//! Each door's test was seen failing first with that door's hook planted out (snapshot, copy back, `touch`):
//! `consensus_split_decisions` stayed 0 and no evidence row was kept. The honest-case tests were seen failing with
//! the predicate planted naive (value differs and the lower record not released — no arrival-time lapse rule, no
//! marker grace); the commit message of the PR that added them records each run.
//!
//! Most tests drive the detector with an explicit wall time (`sweep`, `note_record`) rather than waiting out its
//! grace — the grace is at least one collector interval (60 s) — so nothing here sleeps on a timer it judges.

use crate::agent::split_decision::{grace_ms, Bound, Door, EvidenceState, Resolution, SplitDetector, SplitEvidence, SplitKind, Undeterminable};
use crate::consensus::{consensus_kind, encode_consensus_msg, Accepted, AcceptorSlot, ConsensusConfig, ConsensusMsg, MadeIn};
use crate::consensus_life::{self as life, Envelope, Term};
use crate::signal::SignalScope;
use crate::{GossipAgent, GossipConfig, NodeId};
use bytes::Bytes;
use std::sync::Arc;
use std::time::Duration;

fn port() -> u16 { crate::test_util::alloc_port() }

fn cfg(p: u16, peers: &[u16]) -> GossipConfig {
    let mut cfg = GossipConfig::default();
    cfg.bind_address = "127.0.0.1".parse().unwrap();
    cfg.bind_port = p;
    cfg.bootstrap_peers = peers.iter().map(|q| NodeId::new("127.0.0.1", *q).unwrap()).collect();
    cfg.health_check_max_jitter_ms = 50;
    cfg
}

async fn node(p: u16, peers: &[u16]) -> GossipAgent {
    let a = GossipAgent::new(NodeId::new("127.0.0.1", p).unwrap(), cfg(p, peers));
    a.start().await.unwrap();
    a
}

async fn solo() -> (GossipAgent, crate::ConsensusListenerHandle) {
    let a = node(port(), &[]).await;
    let l = a.consensus().start_consensus_listener(ConsensusConfig::default());
    (a, l)
}

async fn until(cond: impl Fn() -> bool, ms: u64) -> bool {
    for _ in 0..(ms / 25).max(1) {
        if cond() { return true; }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    cond()
}

fn wall() -> u64 { mycelium_core::sim_seam::wall_now_ms() }

fn other(p: u16) -> NodeId { NodeId::new("127.0.0.1", p).unwrap() }

fn det(a: &GossipAgent) -> &SplitDetector { &a.task_ctx.split_decisions }

fn rows(a: &GossipAgent) -> Vec<SplitEvidence> { det(a).evidence() }

fn grace(a: &GossipAgent) -> u64 { grace_ms(&a.task_ctx.config) }

fn drift(a: &GossipAgent) -> u64 { a.task_ctx.config.max_clock_drift_ms }

fn env(slot: &str, value: &'static [u8], term: Term, lineage: u64, proposer: NodeId, token: u64) -> Envelope {
    Envelope::new(slot, Bytes::from_static(value), term, lineage, proposer, token)
}

/// A lease long enough that the drift bound cannot lapse it during a test.
fn long_lease() -> Term { Term::Lease { ms: 3_600_000, expires_at_ms: wall() + 3_600_000 } }

/// A local write of a record (no door sees it — what a planted or restored record is).
fn plant(a: &GossipAgent, slot: &str, ballot: u64, e: &Envelope) {
    let _ = a.kv().set(life::record_key(slot, ballot), e.stored().0.to_vec());
}

/// An update applied to `a`'s store and handed to its inbound observer, as `connection::apply_inbound` does.
fn inbound(a: &GossipAgent, key: &str, value: Bytes, nonce: u64, sender: u64, tombstone: bool, timestamp: u64) {
    let upd = crate::framing::GossipUpdate {
        nonce, sender, ttl: 1, is_tombstone: tombstone, timestamp, key: Arc::from(key), value,
    };
    let _ = mycelium_core::store::apply_and_notify_reporting(&a.task_ctx.kv_state, &upd);
    (a.task_ctx.inbound_observer.get().expect("the observer is installed").on_inbound)(&upd);
}

fn stamp(a: &GossipAgent) -> u64 { a.task_ctx.hlc.tick() }

/// Deliver `msg` to `a`'s listener and return once processed: a probe COMMIT emitted after it is applied after it.
async fn deliver(a: &GossipAgent, msg: &ConsensusMsg, probe: &str) {
    let e = Envelope::new(probe, Bytes::from_static(b"p"), Term::Permanent, 1, other(1), 1);
    let probe_msg = ConsensusMsg::CommitTerm { slot: Arc::from(probe), ballot: 1, envelope: e.encode() };
    let key = life::record_key(probe, 1);
    let mut done = false;
    for _ in 0..200 {
        let _ = a.mesh().emit(consensus_kind::COMMIT, SignalScope::Cluster, encode_consensus_msg(msg));
        let _ = a.mesh().emit(consensus_kind::COMMIT, SignalScope::Cluster, encode_consensus_msg(&probe_msg));
        tokio::time::sleep(Duration::from_millis(25)).await;
        if a.task_ctx.kv_state.store.pin().get(key.as_str()).is_some_and(|e| e.data.is_some()) { done = true; break; }
    }
    assert!(done, "the probe COMMIT behind the message was never applied");
}

fn commit(slot: &str, ballot: u64, e: &Envelope) -> ConsensusMsg {
    ConsensusMsg::CommitTerm { slot: Arc::from(slot), ballot, envelope: e.encode() }
}

/// Tags `slot` as an electorate's in `a`'s acceptor memory — what a claim through an electorate's gate leaves.
fn tag_electorate(a: &GossipAgent, slot: &str) {
    crate::consensus::tag_slot_group(&a.task_ctx.consensus_accepted, &Arc::from(slot), &Arc::from("g"));
}

fn only_row(a: &GossipAgent, slot: &str) -> SplitEvidence {
    let mine: Vec<SplitEvidence> = rows(a).into_iter().filter(|r| &*r.slot == slot).collect();
    assert_eq!(mine.len(), 1, "one evidence row for {slot}: {mine:?}");
    mine.into_iter().next().unwrap()
}

/// How many fresh slots a test offers before it says no gossiped copy ever came first. An anti-entropy pull wins at most
/// a slot or two: a node pulls when a peer joins its set and then once per window, not once per write.
const GOSSIP_FIRST_TRIES: usize = 10;

/// Whether `row`'s upper record reached its node first by gossip, through `door`. An anti-entropy pull from a peer that
/// holds the record can deliver it before the gossiped frame does, and the evidence then rightly names `AntiEntropy`
/// (the door is the **first** copy's): `false`, and the caller offers a fresh slot. Any other door fails the test.
fn came_by_gossip(row: &SplitEvidence, door: Door) -> bool {
    match row.hi_arrival.as_ref().map(|r| &r.door) {
        Some(d) if *d == door => true,
        Some(Door::AntiEntropy) => false,
        _ => panic!("neither {door:?} nor an anti-entropy pull: {row:?}"),
    }
}

fn no_split(a: &GossipAgent) {
    assert_eq!(det(a).confirmed_total(), 0, "a split was confirmed: {:?}", rows(a));
    assert_eq!(det(a).pending(), 0, "a split is pending: {:?}", rows(a));
}

// ── E1–E7: each door counts ─────────────────────────────────────────────────────────────────────

/// **E1: this node's own commit above a live record of another value.** A lower live `X@1` sits under an ended `Y@2`
/// (a marker ends it) — a state honest history cannot reach (Y's decision needed X ended), planted straight into the
/// store; a carry ballot "never stops at a live record" and gets here the same way. The proposer reads the ended top,
/// commits `Z@3`, and its commit door judges `Z` against `X`: pending, then confirmed once the grace is over.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_proposers_commit_above_a_live_record_of_another_value_counts_a_split() {
    let (a, _l) = solo().await;
    let slot = "e1/slot";
    let x = env(slot, b"x", Term::Permanent, 1, other(2), 1);
    let y = env(slot, b"y", Term::Permanent, 2, other(3), 2);
    plant(&a, slot, 1, &x);
    plant(&a, slot, 2, &y);
    let _ = a.kv().set(life::marker_key(slot, 2, &other(3)), life::encode_marker(&y).to_vec());
    let _ = a.kv().set(format!("consensus/decided/{slot}"), crate::consensus::encode_ballot(2).to_vec());
    let r = a.consensus().cluster_propose(slot, Bytes::from_static(b"z"), ConsensusConfig::default()).await;
    assert!(matches!(r, crate::consensus::ConsensusResult::Committed { ballot: 3, .. }), "{r:?}");
    let row = only_row(&a, slot);
    assert_eq!((row.kind, row.lo_ballot, row.hi_ballot, row.state), (SplitKind::AboveLive, 1, 3, EvidenceState::Pending));
    assert_eq!(row.hi_arrival.as_ref().map(|a| a.door.clone()), Some(Door::Proposed));
    assert_eq!(row.lo.as_ref().map(|e| e.value_digest), Some(x.value_digest));
    assert_eq!(det(&a).pending(), 1);
    det(&a).sweep(&a.task_ctx, row.confirm_after_wall_ms);
    assert_eq!(det(&a).confirmed_of(SplitKind::AboveLive), 1);
    assert_eq!(a.system_stats().consensus_split_decisions, 1);
    assert_eq!(a.system_stats().consensus_split_decisions_pending, 0);
    a.shutdown().await;
}

/// **E2: a verified COMMIT above a live record of another value** — pending until the grace is over, then confirmed,
/// counted beside `commit_conflicts` (which keeps its meaning). The row keeps the COMMIT verbatim.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_commit_above_a_live_record_of_another_value_is_pending_then_confirmed() {
    let (a, _l) = solo().await;
    let slot = "e2/above";
    let x = env(slot, b"x", Term::Permanent, 1, other(2), 1);
    plant(&a, slot, 1, &x);
    let z = env(slot, b"z", Term::Permanent, 5, other(3), 5);
    deliver(&a, &commit(slot, 5, &z), "probe/e2a").await;
    let row = only_row(&a, slot);
    assert_eq!((row.kind, row.state), (SplitKind::AboveLive, EvidenceState::Pending));
    assert!(matches!(row.hi_arrival.as_ref().map(|a| &a.door), Some(Door::Committed { .. })), "{row:?}");
    assert_eq!(row.commit.as_ref().map(|c| c.ballot), Some(5), "the COMMIT is kept with the row");
    assert!(row.commit.as_ref().is_some_and(|c| c.signed.is_some()));
    // No `[tls]` here: the COMMIT's signer is not verified, and the proof is not transferable.
    assert!(row.commit.as_ref().is_some_and(|c| c.signer.is_none() && !c.verified));
    // The clock assumption the verdict rests on, and the time it was made.
    assert_eq!(row.lo_digest, x.decision_digest());
    assert_eq!((row.drift_ms, row.future_stamps), (drift(&a), a.system_stats().kv_future_stamps));
    assert_eq!(row.detected_wall_ms + grace(&a), row.confirm_after_wall_ms);
    assert!(mycelium_core::sim_seam::mono_elapsed(&row.detected_at) < Duration::from_secs(600));
    det(&a).sweep(&a.task_ctx, row.confirm_after_wall_ms - 1);
    assert_eq!(det(&a).confirmed_total(), 0, "confirmed inside the grace");
    det(&a).sweep(&a.task_ctx, row.confirm_after_wall_ms);
    assert_eq!(det(&a).confirmed_of(SplitKind::AboveLive), 1);
    assert!(a.system_stats().commit_conflicts >= 1, "the commit-conflict tripwire fires beside it, unchanged");
    a.shutdown().await;
}

/// **E2: a COMMIT at a held ballot carrying another envelope**, on an electorate's slot — a same-ballot split,
/// confirmed at once. The learner still writes the committer's record (no behaviour change).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_commit_at_a_held_ballot_with_another_envelope_is_a_same_ballot_split() {
    let (a, _l) = solo().await;
    let slot = "e2/same";
    tag_electorate(&a, slot);
    let x = env(slot, b"x", Term::Permanent, 4, other(2), 4);
    let y = env(slot, b"y", Term::Permanent, 4, other(3), 4);
    plant(&a, slot, 4, &x);
    deliver(&a, &commit(slot, 4, &y), "probe/e2s").await;
    let row = only_row(&a, slot);
    assert_eq!((row.kind, row.lo_ballot, row.hi_ballot), (SplitKind::SameBallot, 4, 4));
    assert!(matches!(row.state, EvidenceState::Confirmed { .. }));
    assert_eq!(row.lo.as_ref().map(|e| e.value_digest), Some(x.value_digest));
    assert_eq!(row.hi.value_digest, y.value_digest);
    assert_eq!(det(&a).confirmed_of(SplitKind::SameBallot), 1);
    assert_eq!(life::held_record(&a.task_ctx.kv_state, slot, 4).map(|e| e.value_digest), Some(y.value_digest),
        "the learner's write is unchanged");
    a.shutdown().await;
}

/// **The expected trip outside the safety profile** (review finding 1): the same state on a slot this node does not
/// know to be an electorate's — what two halves of an automatic-quorum cluster leave after a partition heals, each
/// having decided at one ballot with no member lying — is `outside_safety_profile`, never `same_ballot`.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_same_ballot_split_outside_an_electorate_is_outside_the_safety_profile() {
    let (a, _l) = solo().await;
    let slot = "e2/outside";
    plant(&a, slot, 4, &env(slot, b"x", Term::Permanent, 4, other(2), 4));
    deliver(&a, &commit(slot, 4, &env(slot, b"y", Term::Permanent, 4, other(3), 4)), "probe/e2o").await;
    let row = only_row(&a, slot);
    assert_eq!(row.kind, SplitKind::OutsideSafetyProfile);
    assert_eq!(row.basis, crate::agent::split_decision::QuorumBasis::NotElectorate);
    assert_eq!(det(&a).confirmed_of(SplitKind::SameBallot), 0);
    assert_eq!(det(&a).confirmed_of(SplitKind::OutsideSafetyProfile), 1);
    a.shutdown().await;
}

/// **E3: a signed gossip record above a live record names its copier, not an author** (review finding 2). Two TLS
/// nodes; B writes a forged record above the live one A holds; A's evidence names B's hash at door `SignedCopy` and
/// carries no COMMIT — the frame's signer is the first node seen to hold the record, which for a learner's re-gossip
/// is never the record's author.
#[cfg(feature = "tls")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_signed_gossip_record_above_a_live_record_names_its_copier() {
    let (pa, pb) = (port(), port());
    let dir = std::env::temp_dir().join(format!("myc-split-e3-{pa}"));
    let _ = std::fs::remove_dir_all(&dir);
    let mk = |p: u16, peers: &[u16]| {
        let mut c = cfg(p, peers);
        c.reconnect_backoff_secs = 1;
        c.tls = Some({ let mut t = crate::config::TlsConfig::default(); t.auto_cert_dir = dir.clone(); t });
        c
    };
    // B first: it generates the fleet CA that A then shares.
    let b = GossipAgent::new(other(pb), mk(pb, &[]));
    b.start().await.unwrap();
    let a = GossipAgent::new(other(pa), mk(pa, &[pb]));
    a.start().await.unwrap();
    crate::test_util::until_linked(&a, &b, Duration::from_secs(20)).await.expect("the TLS pair never linked");
    let mut gossip_first = false;
    for i in 0..GOSSIP_FIRST_TRIES {
        let slot = format!("e3/slot{i}");
        plant(&a, &slot, 1, &env(&slot, b"x", Term::Permanent, 1, other(2), 1));
        let forged = env(&slot, b"forged", Term::Permanent, 2, other(9), 2);
        let _ = b.kv().set(life::record_key(&slot, 2), forged.encode().to_vec());
        assert!(until(|| rows(&a).iter().any(|r| *r.slot == *slot), 20_000).await, "A never judged the signed record");
        let row = only_row(&a, &slot);
        assert_eq!(row.kind, SplitKind::AboveLive);
        assert!(row.commit.is_none(), "a KV copy carries no author");
        gossip_first = came_by_gossip(&row, Door::SignedCopy { copier: b.node_id().id_hash() });
        if gossip_first { break; }
    }
    assert!(gossip_first, "no gossiped copy came first in {GOSSIP_FIRST_TRIES} slots: {:?}", rows(&a));
    a.shutdown().await;
    b.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
}

/// **E4: an anti-entropy entry above a live record counts, writer unknown.** Through the core's inbound seam as the
/// anti-entropy door hands it over (nonce 0, sender this node's own hash); and **E7** at the same door — the record's
/// ballot is one this node's acceptor accepted another envelope at, on an electorate slot.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_anti_entropy_record_above_a_live_record_counts_with_writer_unknown() {
    let (a, _l) = solo().await;
    let me = a.node_id().id_hash();
    let slot = "e4/slot";
    plant(&a, slot, 1, &env(slot, b"x", Term::Permanent, 1, other(2), 1));
    let y = env(slot, b"y", Term::Permanent, 3, other(3), 3);
    inbound(&a, &life::record_key(slot, 3), y.encode(), crate::framing::ANTI_ENTROPY_NONCE, me, false, stamp(&a));
    let row = only_row(&a, slot);
    assert_eq!((row.kind, row.hi_arrival.as_ref().map(|a| a.door.clone())), (SplitKind::AboveLive, Some(Door::AntiEntropy)));
    // E7 at the same door: an acceptance of another envelope at the arriving record's ballot.
    let slot = "e4/own";
    tag_electorate(&a, slot);
    let accepted = env(slot, b"mine", Term::Permanent, 6, a.node_id().clone(), 6);
    a.task_ctx.consensus_accepted.pin().insert(Arc::from(slot), AcceptorSlot {
        promised: 6, promised_to: Some(me), accepted: Some((6, Accepted::Envelope(accepted.encode()))),
        groups: vec![Arc::from("g")], made_in: MadeIn::Unknown,
    });
    let theirs = env(slot, b"theirs", Term::Permanent, 6, other(3), 6);
    inbound(&a, &life::record_key(slot, 6), theirs.encode(), crate::framing::ANTI_ENTROPY_NONCE, me, false, stamp(&a));
    let row = only_row(&a, slot);
    assert_eq!((row.kind, row.lo_ballot, row.hi_ballot), (SplitKind::AgainstOwnAcceptance, 6, 6));
    assert_eq!(row.lo.as_ref().map(|e| e.value_digest), Some(accepted.value_digest));
    a.shutdown().await;
}

/// **E7 at the learner's door (E2)**: a verified COMMIT at a ballot this acceptor accepted another envelope at.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_record_at_a_ballot_this_acceptor_accepted_another_value_at_counts() {
    let (a, _l) = solo().await;
    let slot = "e7/slot";
    let accepted = env(slot, b"mine", Term::Permanent, 4, a.node_id().clone(), 4);
    a.task_ctx.consensus_accepted.pin().insert(Arc::from(slot), AcceptorSlot {
        promised: 4, promised_to: Some(a.node_id().id_hash()), accepted: Some((4, Accepted::Envelope(accepted.encode()))),
        groups: vec![Arc::from("g")], made_in: MadeIn::Unknown,
    });
    deliver(&a, &commit(slot, 4, &env(slot, b"theirs", Term::Permanent, 4, other(3), 4)), "probe/e7").await;
    assert_eq!(only_row(&a, slot).kind, SplitKind::AgainstOwnAcceptance);
    assert_eq!(det(&a).confirmed_of(SplitKind::AgainstOwnAcceptance), 1);
    a.shutdown().await;
}

/// **E5: an unsigned record frame counts with its claimed sender** — a real `Data` frame between two nodes without
/// `[tls]` (the default-feature lib run).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_unsigned_record_frame_counts_with_its_claimed_sender() {
    let (a, b) = crate::test_util::linked_pair(|c| c.health_check_max_jitter_ms = 50).await;
    if a.task_ctx.tls.get().is_some() { return; } // a build whose default config signs: E3 covers it
    let mut gossip_first = false;
    for i in 0..GOSSIP_FIRST_TRIES {
        let slot = format!("e5/slot{i}");
        plant(&a, &slot, 1, &env(&slot, b"x", Term::Permanent, 1, other(2), 1));
        let y = env(&slot, b"y", Term::Permanent, 2, other(3), 2);
        let _ = b.kv().set(life::record_key(&slot, 2), y.encode().to_vec());
        assert!(until(|| rows(&a).iter().any(|r| *r.slot == *slot), 15_000).await, "A never judged the frame");
        gossip_first = came_by_gossip(&only_row(&a, &slot), Door::Unsigned { claimed_sender: b.node_id().id_hash() });
        if gossip_first { break; }
    }
    assert!(gossip_first, "no gossiped copy came first in {GOSSIP_FIRST_TRIES} slots: {:?}", rows(&a));
    a.shutdown().await;
    b.shutdown().await;
}

/// **E6: the collector judges a slot before it tombstones the lower record** — a split no door saw (two local writes:
/// what a WAL replay restores). The lower record is still tombstoned (nothing changes in behaviour), and the evidence
/// keeps both envelopes. Best effort (review finding 7): a peer's collector can tombstone the lower record first.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_collector_snapshots_a_split_before_it_tombstones_the_lower_record() {
    let (a, _l) = solo().await;
    let slot = "e6/slot";
    let x = env(slot, b"x", Term::Permanent, 1, other(2), 1);
    let y = env(slot, b"y", Term::Permanent, 2, other(3), 2);
    plant(&a, slot, 1, &x);
    plant(&a, slot, 2, &y);
    assert!(rows(&a).is_empty(), "a local write is seen by no door");
    let engine = super::helpers::make_consensus_engine_ctx(&a.task_ctx, false, false, 0, None);
    engine.collect_records().await;
    let key = life::record_key(slot, 1);
    assert!(a.task_ctx.kv_state.store.pin().get(key.as_str()).is_some_and(|e| e.data.is_none()), "the lower record is still collected");
    assert!(det(&a).arrival(&key).is_none(), "and its first arrival forgotten");
    let row = only_row(&a, slot);
    assert_eq!((row.kind, row.lo_ballot, row.hi_ballot), (SplitKind::AboveLive, 1, 2));
    assert_eq!(row.lo.as_ref().map(|e| e.value_digest), Some(x.value_digest));
    assert_eq!(row.hi.value_digest, y.value_digest);
    assert_eq!(row.lo_arrival.as_ref().map(|a| a.door.clone()), Some(Door::Restored));
    // N7: the collector's tombstone, arriving at a peer's door, is nothing to judge.
    inbound(&a, &key, Bytes::new(), 7, other(9).id_hash(), true, stamp(&a));
    assert_eq!(rows(&a).len(), 1);
    a.shutdown().await;
}

// ── N1–N8: honest operation never trips ─────────────────────────────────────────────────────────

/// **N1: a leased leader renewing twice** keeps its identity: nothing is raised.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_leased_leader_renewing_twice_never_counts() {
    let (a, _l) = solo().await;
    a.mesh().join_group("n1");
    for _ in 0..3 { a.consensus().elect_leader_receipt("n1").await.expect("elects or renews"); }
    assert!(rows(&a).is_empty(), "a renewal raised a row: {:?}", rows(&a));
    let engine = super::helpers::make_consensus_engine_ctx(&a.task_ctx, false, false, 0, None);
    engine.collect_records().await;
    assert!(rows(&a).is_empty(), "the collector raised a row over renewals: {:?}", rows(&a));
    det(&a).sweep(&a.task_ctx, wall() + grace(&a));
    no_split(&a);
    assert_eq!(det(&a).same_value_other_identity(), 0);
    a.shutdown().await;
}

/// **N3: a lock released and reacquired elsewhere**: the release marker ends the lower record on both nodes.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_lock_released_and_reacquired_elsewhere_never_counts() {
    // A listener on every node, registered before any ballot; the pair is linked both ways (#882) when handed out.
    let (a, b) = crate::test_util::linked_pair(|c| c.health_check_max_jitter_ms = 50).await;
    let _la = a.consensus().start_consensus_listener(ConsensusConfig::default());
    let _lb = b.consensus().start_consensus_listener(ConsensusConfig::default());
    let slot = "lock/n3";
    let ended = |n: &GossipAgent| matches!(life::read_slot(&n.task_ctx.kv_state, slot, wall()), life::SlotView::Top(t) if t.ended);
    let g = a.consensus().distributed_lock("n3", Duration::from_secs(3_600)).await.expect("A acquires");
    g.release();
    assert!(until(|| ended(&a) && ended(&b), 15_000).await, "the release never reached both nodes");
    let g2 = b.consensus().distributed_lock("n3", Duration::from_secs(3_600)).await.expect("B acquires after the release");
    let b_holds = |n: &GossipAgent| matches!(life::read_slot(&n.task_ctx.kv_state, slot, wall()),
        life::SlotView::Top(t) if !t.ended && t.env.proposer == *b.node_id());
    assert!(until(|| b_holds(&a) && b_holds(&b), 15_000).await, "B's lock never reached A");
    for n in [&a, &b] {
        det(n).sweep(&n.task_ctx, wall() + grace(n));
        no_split(n);
    }
    drop(g2);
    a.shutdown().await;
    b.shutdown().await;
}

/// **N4, and every marker ordering** (review finding 4): a marker that arrives after the newer record resolves the
/// pending row; one held before raises nothing; one seen and then collected still resolves it; a marker key seen only
/// as a tombstone resolves it as collected; and a lease past its expiry plus the drift bound with no marker seen is
/// undeterminable — never confirmed.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_marker_arriving_after_the_newer_record_resolves_the_pending_split() {
    let (a, _l) = solo().await;
    let peer = other(9).id_hash();
    // After: pending, then the marker arrives by gossip, then the sweep resolves it.
    let slot = "n4/after";
    let x = env(slot, b"x", Term::Permanent, 1, other(2), 1);
    plant(&a, slot, 1, &x);
    deliver(&a, &commit(slot, 2, &env(slot, b"z", Term::Permanent, 2, other(3), 2)), "probe/n4a").await;
    assert_eq!(only_row(&a, slot).state, EvidenceState::Pending);
    inbound(&a, &life::marker_key(slot, 1, &other(2)), life::encode_marker(&x), 11, peer, false, stamp(&a));
    let confirm_at = only_row(&a, slot).confirm_after_wall_ms;
    det(&a).sweep(&a.task_ctx, confirm_at);
    assert!(matches!(only_row(&a, slot).state, EvidenceState::Resolved { how: Resolution::Marker, .. }));
    // Before: the marker is held when the newer record arrives — nothing raised.
    let slot = "n4/before";
    let x = env(slot, b"x", Term::Permanent, 1, other(2), 1);
    plant(&a, slot, 1, &x);
    let _ = a.kv().set(life::marker_key(slot, 1, &other(2)), life::encode_marker(&x).to_vec());
    deliver(&a, &commit(slot, 2, &env(slot, b"z", Term::Permanent, 2, other(3), 2)), "probe/n4b").await;
    assert!(rows(&a).iter().all(|r| &*r.slot != slot), "a released record raised a row");
    // Seen, then collected before the sweep: a lease marker remembered resolves the row anyway.
    let slot = "n4/seen";
    let x = env(slot, b"x", long_lease(), 1, other(2), 1);
    plant(&a, slot, 1, &x);
    deliver(&a, &commit(slot, 2, &env(slot, b"z", Term::Permanent, 2, other(3), 2)), "probe/n4c").await;
    let mkey = life::marker_key(slot, 1, &other(2));
    inbound(&a, &mkey, life::encode_marker(&x), 12, peer, false, stamp(&a));
    inbound(&a, &mkey, Bytes::new(), 13, peer, true, stamp(&a));
    det(&a).sweep(&a.task_ctx, only_row(&a, slot).confirm_after_wall_ms);
    assert!(matches!(only_row(&a, slot).state, EvidenceState::Resolved { how: Resolution::Marker, .. }));
    // Only the marker key's tombstone: a marker existed and was collected.
    let slot = "n4/tomb";
    plant(&a, slot, 1, &env(slot, b"x", long_lease(), 1, other(2), 1));
    deliver(&a, &commit(slot, 2, &env(slot, b"z", Term::Permanent, 2, other(3), 2)), "probe/n4d").await;
    inbound(&a, &life::marker_key(slot, 1, &other(2)), Bytes::new(), 14, peer, true, stamp(&a));
    det(&a).sweep(&a.task_ctx, only_row(&a, slot).confirm_after_wall_ms);
    assert!(matches!(only_row(&a, slot).state, EvidenceState::Resolved { how: Resolution::MarkerCollected, .. }));
    // L2 (#1138 round 1): for a **permanent** lower record a bare tombstone of its marker key resolves nothing — a
    // permanent marker is never collected, and any member can tombstone a key that never held one. Seen failing first
    // with round 0's `released`, which resolved it `MarkerCollected`.
    let slot = "n4/tomb-permanent";
    plant(&a, slot, 1, &env(slot, b"x", Term::Permanent, 1, other(2), 1));
    deliver(&a, &commit(slot, 2, &env(slot, b"z", Term::Permanent, 2, other(3), 2)), "probe/n4f").await;
    inbound(&a, &life::marker_key(slot, 1, &other(2)), Bytes::new(), 15, peer, true, stamp(&a));
    let confirm_at = only_row(&a, slot).confirm_after_wall_ms;
    det(&a).sweep(&a.task_ctx, confirm_at);
    assert_eq!(only_row(&a, slot).state, EvidenceState::Confirmed { resolved_late: None }, "a bare tombstone hid a permanent split");
    assert_eq!(det(&a).confirmed_total(), 1, "only the permanent record under a bare tombstone confirms: {:?}", rows(&a));
    assert_eq!(det(&a).pending(), 0);
    a.shutdown().await;
}

/// **The last ordering: no marker seen, and the lower lease's expiry plus the drift bound passes before the grace
/// ends** — the marker may have been collected before it reached here, so the row resolves undeterminable, counted,
/// never confirmed. A node with a small drift bound, so the lease can be live at arrival and lapse inside the grace.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_lease_past_its_expiry_and_drift_with_no_marker_is_undeterminable_not_confirmed() {
    let p = port();
    let mut c = cfg(p, &[]);
    c.max_clock_drift_ms = 1_000;
    let a = GossipAgent::new(other(p), c);
    a.start().await.unwrap();
    let _l = a.consensus().start_consensus_listener(ConsensusConfig::default());
    let slot = "n4/lapse";
    let exp = wall() + 10_000;
    plant(&a, slot, 1, &env(slot, b"x", Term::Lease { ms: 1, expires_at_ms: exp }, 1, other(2), 1));
    deliver(&a, &commit(slot, 2, &env(slot, b"z", Term::Permanent, 2, other(3), 2)), "probe/n4e").await;
    let row = only_row(&a, slot);
    assert_eq!(row.state, EvidenceState::Pending);
    assert!(exp + drift(&a) < row.confirm_after_wall_ms, "the lease lapses inside the grace");
    let before = det(&a).undeterminable();
    det(&a).sweep(&a.task_ctx, exp + drift(&a) + 1);
    assert!(matches!(only_row(&a, slot).state, EvidenceState::Undeterminable { why: Undeterminable::MarkerCollectable, .. }),
        "{:?}", only_row(&a, slot));
    assert_eq!(det(&a).undeterminable(), before + 1);
    det(&a).sweep(&a.task_ctx, row.confirm_after_wall_ms);
    no_split(&a);
    a.shutdown().await;
}

/// **N6: a legacy re-carry wrapped by another carrier** keeps the value: never a split, and never on the split counter or
/// gauge. The same value under another identity above a live record is counted on its own after the grace
/// (`consensus_same_value_other_identity`, its own gauge, outside the alert). Reachable honestly only in a mixed fleet:
/// a carry wrapping a pre-row-A acceptance of a value a live row-A record already holds (`migration.rs`, `wrap_legacy`).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_re_carry_by_another_carrier_is_never_a_split() {
    let (a, _l) = solo().await;
    let slot = "n6/slot";
    plant(&a, slot, 1, &env(slot, b"x", Term::Permanent, 1, other(2), 1));
    let wrapped = Envelope::wrap_legacy(slot, Bytes::from_static(b"x"), Term::Permanent, other(3), 3, 3);
    deliver(&a, &commit(slot, 3, &wrapped), "probe/n6").await;
    let row = only_row(&a, slot);
    assert_eq!(row.kind, SplitKind::SameValueOtherIdentity);
    det(&a).sweep(&a.task_ctx, row.confirm_after_wall_ms);
    no_split(&a);
    assert_eq!(a.system_stats().consensus_same_value_other_identity, 1);
    a.shutdown().await;
}

/// **N8: a content-addressed record and its inline copy are one envelope** at the learner's door.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_content_addressed_copy_of_a_held_record_never_counts() {
    let (a, _l) = solo().await;
    let slot = "n8/slot";
    tag_electorate(&a, slot);
    let big = Envelope::new(slot, Bytes::from(vec![5u8; life::LIFE_VALUE_CAP + 1]), Term::Permanent, 1, other(2), 1);
    plant(&a, slot, 1, &big); // the stripped form
    let _ = a.kv().set(life::value_key(slot, &big.value_digest), big.value.clone().unwrap().to_vec());
    deliver(&a, &commit(slot, 1, &big), "probe/n8").await;
    assert!(rows(&a).iter().all(|r| &*r.slot != slot), "{:?}", rows(&a));
    a.shutdown().await;
}

/// **A leader re-elected after its own lease lapsed** (review finding 5): the same value, a fresh lineage, the lower
/// record lapsed by the arrival-time rule — neither a split nor a same-value row.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_leader_reelected_after_its_lease_lapsed_never_counts() {
    let (a, _l) = solo().await;
    let slot = "leader/n9";
    let lapsed = Term::Lease { ms: 1_000, expires_at_ms: wall().saturating_sub(drift(&a) + 1) };
    plant(&a, slot, 1, &env(slot, b"me", lapsed, 1, other(2), 1));
    deliver(&a, &commit(slot, 2, &env(slot, b"me", long_lease(), 2, other(2), 2)), "probe/n9").await;
    assert!(rows(&a).iter().all(|r| &*r.slot != slot), "{:?}", rows(&a));
    a.shutdown().await;
}

// ── The review's negatives ──────────────────────────────────────────────────────────────────────

/// **A stale copy LWW refused is nothing** (review finding 3): the observer runs after the apply whatever LWW decided,
/// and the detector judges what the store holds — here a tombstone newer than the arriving record.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_stale_copy_rejected_by_a_held_tombstone_never_counts() {
    let (a, _l) = solo().await;
    let slot = "r3/stale";
    plant(&a, slot, 1, &env(slot, b"x", Term::Permanent, 1, other(2), 1));
    let key = life::record_key(slot, 2);
    let _ = a.kv().delete(key.as_str());
    inbound(&a, &key, env(slot, b"y", Term::Permanent, 2, other(3), 2).encode(), 21, other(9).id_hash(), false, 1);
    assert!(a.task_ctx.kv_state.store.pin().get(key.as_str()).is_some_and(|e| e.data.is_none()), "LWW kept the tombstone");
    assert!(rows(&a).is_empty(), "{:?}", rows(&a));
    a.shutdown().await;
}

/// **A resurrected lower record whose lease is past its expiry plus drift never confirms** (review findings 3 and 4):
/// its marker — released, then collected — may be gone from every node, so its absence is no evidence. Driven through
/// the door with an explicit arrival time past the lease.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_resurrected_lower_record_past_its_lease_is_undeterminable() {
    let (a, _l) = solo().await;
    let slot = "r4/resurrected";
    let exp = wall() + drift(&a) + 60_000;
    deliver(&a, &commit(slot, 2, &env(slot, b"z", Term::Permanent, 2, other(3), 2)), "probe/r4").await;
    plant(&a, slot, 1, &env(slot, b"x", Term::Lease { ms: 1, expires_at_ms: exp }, 1, other(2), 1));
    let before = det(&a).undeterminable();
    for _ in 0..3 { det(&a).note_record(&a.task_ctx, slot, 1, Door::AntiEntropy, exp + drift(&a) + 1); }
    let row = only_row(&a, slot);
    assert!(matches!(row.state, EvidenceState::Undeterminable { why: Undeterminable::MarkerCollectable, .. }), "{row:?}");
    assert_eq!(det(&a).undeterminable(), before + 1, "counted once, not per judgement (L1)");
    det(&a).sweep(&a.task_ctx, row.confirm_after_wall_ms);
    assert_eq!(det(&a).confirmed_total(), 0);
    a.shutdown().await;
}

/// **A restarted acceptor's digest-only acceptance is undeterminable, not a split** (review finding 8): the same
/// identity encoded differently cannot be told from a digest.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_restarted_acceptors_digest_only_acceptance_is_undeterminable() {
    let (a, _l) = solo().await;
    let slot = "r8/digest";
    a.task_ctx.consensus_accepted.pin().insert(Arc::from(slot), AcceptorSlot {
        promised: 4, promised_to: Some(1), accepted: Some((4, Accepted::DigestOnly([7; 32]))),
        groups: vec![Arc::from("g")], made_in: MadeIn::Unknown,
    });
    let before = det(&a).undeterminable();
    let y = env(slot, b"y", Term::Permanent, 4, other(3), 4);
    deliver(&a, &commit(slot, 4, &y), "probe/r8").await;
    let row = only_row(&a, slot);
    assert!(matches!(row.state, EvidenceState::Undeterminable { why: Undeterminable::AcceptanceDigest, .. }), "{row:?}");
    assert_eq!(det(&a).confirmed_total(), 0);
    // L1 (#1138 round 1): more copies of the record — another gossip copy, an anti-entropy round, a collector pass — do
    // not count it again. Seen failing first with round 0's counter, which moved on every judgement.
    let me = a.node_id().id_hash();
    for n in 0..3 { inbound(&a, &life::record_key(slot, 4), y.encode(), 40 + n, other(9).id_hash(), false, stamp(&a)); }
    inbound(&a, &life::record_key(slot, 4), y.encode(), crate::framing::ANTI_ENTROPY_NONCE, me, false, stamp(&a));
    assert_eq!(det(&a).undeterminable(), before + 1, "counted once, not per copy");
    // The digest of the record's inline encoding is the same acceptance: nothing.
    let slot = "r8/same";
    let y = env(slot, b"y", Term::Permanent, 4, other(3), 4);
    a.task_ctx.consensus_accepted.pin().insert(Arc::from(slot), AcceptorSlot {
        promised: 4, promised_to: Some(1), accepted: Some((4, Accepted::DigestOnly(crate::consensus::value_digest(&y.encode())))),
        groups: vec![Arc::from("g")], made_in: MadeIn::Unknown,
    });
    deliver(&a, &commit(slot, 4, &y), "probe/r8s").await;
    assert!(rows(&a).iter().all(|r| &*r.slot != slot), "{:?}", rows(&a));
    a.shutdown().await;
}

// ── #1138 round 1 ───────────────────────────────────────────────────────────────────────────────

/// **M6: a plant over a lease with less than the drift bound left is reported, never confirmed and never silent.** The
/// default bound is 300 s, so this is every plant over a 30 s leadership lease or a short lock: the row is kept, waits
/// out the grace (a marker would still resolve it), then turns undeterminable, counted once. Seen failing first against
/// round 0's two-way rule, under which the pair raised no row at all.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_plant_over_a_short_lease_is_undeterminable_not_silent_and_never_confirmed() {
    let (a, _l) = solo().await;
    let slot = "leader/m6";
    let short = Term::Lease { ms: 30_000, expires_at_ms: wall() + 30_000 };
    plant(&a, slot, 1, &env(slot, b"holder", short, 1, other(2), 1));
    deliver(&a, &commit(slot, 2, &env(slot, b"forged", Term::Permanent, 2, other(9), 2)), "probe/m6").await;
    let row = only_row(&a, slot);
    assert_eq!((row.kind, row.state, row.lapse_window), (SplitKind::AboveLive, EvidenceState::Pending, true), "{row:?}");
    assert_eq!(det(&a).pending(), 0, "a lapse-window row is not a split that can confirm");
    let before = det(&a).undeterminable();
    det(&a).sweep(&a.task_ctx, row.confirm_after_wall_ms);
    assert!(matches!(only_row(&a, slot).state, EvidenceState::Undeterminable { .. }), "{:?}", only_row(&a, slot));
    assert_eq!(det(&a).undeterminable(), before + 1);
    det(&a).sweep(&a.task_ctx, row.confirm_after_wall_ms + 1);
    assert_eq!(det(&a).undeterminable(), before + 1, "once");
    no_split(&a);
    a.shutdown().await;
}

/// **M1: more honest slots than the COMMIT bound keep the newest COMMIT and drop nothing.** Every verified COMMIT is
/// noted, renewals included; 1124 slots, each decided once, against a bound of 1024: the oldest are evicted (counted
/// apart), nothing is dropped, and the newest slot's COMMIT is held. Past the grace plus drift the sweep frees them all.
/// Driven through the detector's door directly (the listener's call is E2's test). Seen failing first against round 0's
/// map, which stopped keeping COMMITs at the bound.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn more_honest_slots_than_the_commit_bound_keep_the_newest_commit_and_drop_nothing() {
    let (a, _l) = solo().await;
    let w0 = wall();
    let n = crate::agent::split_decision::MAX_COMMITS + 100;
    for i in 0..n {
        det(&a).note_commit(&format!("m1/{i}"), 1, None, Some(Bytes::from_static(b"signed")), false, w0 + i as u64);
    }
    assert_eq!(det(&a).dropped(), 0, "a healthy fleet filled the COMMIT map");
    assert!(det(&a).commit_for(&format!("m1/{}", n - 1)).is_some(), "the newest slot's COMMIT is kept");
    assert!(det(&a).commit_for("m1/0").is_none(), "the oldest was evicted");
    assert_eq!(det(&a).commits_evicted(), 100);
    det(&a).sweep(&a.task_ctx, w0 + n as u64 + grace(&a) + drift(&a) + 1);
    assert!(det(&a).commit_for(&format!("m1/{}", n - 1)).is_none(), "aged out past the grace plus drift");
    a.shutdown().await;
}

/// **M2: first arrivals age out, and a full map is counted.** Honest per-resource locks put one first arrival per
/// record; each is dropped once it is older than the grace plus the drift bound, so the map does not fill for good.
/// When it is full, the arrival not kept is counted (`Bound::Arrivals`): that record's overwrite check and its arrival
/// time degrade visibly. The bound is lowered to 8 for the test. Seen failing first against round 0, which pruned an
/// arrival only when its record was tombstoned — the top never is, so the second batch was dropped.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn first_arrivals_age_out_and_a_full_map_is_counted() {
    let (a, _l) = solo().await;
    det(&a).set_caps_for_test((4096, 8, 65_536, 1024, 65_536));
    let w0 = wall();
    let note = |i: usize, at: u64| {
        let slot = format!("lock/m2-{i}");
        plant(&a, &slot, 1, &env("x", b"v", Term::Permanent, 1, other(2), 1).pipe_slot(&slot));
        det(&a).note_record(&a.task_ctx, &slot, 1, Door::AntiEntropy, at);
    };
    for i in 0..8 { note(i, w0); }
    assert_eq!(det(&a).arrivals_len(), 8);
    det(&a).sweep(&a.task_ctx, w0 + grace(&a) + drift(&a) + 1);
    assert_eq!(det(&a).arrivals_len(), 0, "aged out");
    for i in 8..16 { note(i, w0 + grace(&a) + drift(&a) + 2); }
    assert_eq!(det(&a).dropped_at(Bound::Arrivals), 0, "honest locks never filled the map");
    note(16, w0 + grace(&a) + drift(&a) + 2);
    assert_eq!(det(&a).dropped_at(Bound::Arrivals), 1, "a full map is counted, not silent");
    a.shutdown().await;
}

/// **M3: a carry conflict that leaves two records counts a split beside `commit_conflicts`.** *Simulated*, not a
/// migration: the state two chosen values leave on an electorate's slot — the predecessor's live record of one value,
/// then the successor's verified COMMIT of another above it (two merged defaults, a 2.32.0 member). A real carry
/// conflict whose other value was only *accepted* in the predecessor leaves no second record, and the detector does not
/// see it: `a_drop_needs_a_retirement_elsewhere_and_a_forced_drop_that_races_a_retirement_is_a_detected_conflict`
/// (`src/lib_tests.rs`) pins that. Seen failing first with E2's hooks planted out.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_carry_conflict_counts_a_split_beside_commit_conflicts() {
    let (a, _l) = solo().await;
    let slot = "work/m3";
    tag_electorate(&a, slot);
    plant(&a, slot, 5, &env(slot, b"chosen-in-predecessor", Term::Permanent, 5, other(2), 5));
    let conflicts = a.system_stats().commit_conflicts;
    deliver(&a, &commit(slot, 7, &env(slot, b"decided-in-successor", Term::Permanent, 7, other(3), 7)), "probe/m3").await;
    let row = only_row(&a, slot);
    assert_eq!((row.kind, row.basis), (SplitKind::AboveLive, crate::agent::split_decision::QuorumBasis::Electorate));
    det(&a).sweep(&a.task_ctx, row.confirm_after_wall_ms);
    assert_eq!(det(&a).confirmed_of(SplitKind::AboveLive), 1);
    assert_eq!(a.system_stats().commit_conflicts, conflicts + 1, "beside the commit-conflict tripwire");
    a.shutdown().await;
}

/// **M4: every split gauge exists at 0 before the first split**, so `delta(mycelium_consensus_split_decisions[10m]) > 0`
/// sees the first one; and the same-value count has a gauge of its own, never a `kind` of the split gauge. Seen failing
/// first against round 0's lazily created counter, which also took `kind="same_value_other_identity"`.
#[cfg(feature = "metrics")]
#[test]
fn the_split_gauges_start_at_zero_and_same_value_is_its_own_series() {
    use metrics::{Counter, Gauge, GaugeFn, Histogram, Key, KeyName, Metadata, Recorder, SharedString, Unit};
    #[derive(Clone, Default)]
    struct Gauges(Arc<papaya::HashMap<String, u64>>);
    struct One(String, Gauges);
    impl GaugeFn for One {
        fn increment(&self, _: f64) {}
        fn decrement(&self, _: f64) {}
        fn set(&self, v: f64) { self.1.0.pin().insert(self.0.clone(), v.to_bits()); }
    }
    impl Recorder for Gauges {
        fn describe_counter(&self, _: KeyName, _: Option<Unit>, _: SharedString) {}
        fn describe_gauge(&self, _: KeyName, _: Option<Unit>, _: SharedString) {}
        fn describe_histogram(&self, _: KeyName, _: Option<Unit>, _: SharedString) {}
        fn register_counter(&self, _: &Key, _: &Metadata<'_>) -> Counter { Counter::noop() }
        fn register_gauge(&self, key: &Key, _: &Metadata<'_>) -> Gauge {
            let labels: Vec<String> = key.labels().map(|l| format!("{}={}", l.key(), l.value())).collect();
            Gauge::from_arc(Arc::new(One(format!("{}{{{}}}", key.name(), labels.join(",")), self.clone())))
        }
        fn register_histogram(&self, _: &Key, _: &Metadata<'_>) -> Histogram { Histogram::noop() }
    }
    let rec = Gauges::default();
    let d = SplitDetector::default();
    metrics::with_local_recorder(&rec, || d.publish_metrics());
    let read = |name: &str| rec.0.pin().get(name).map(|b| f64::from_bits(*b));
    for k in SplitKind::SPLITS {
        assert_eq!(read(&format!("mycelium_consensus_split_decisions{{kind={}}}", k.name())), Some(0.0), "{k:?} at 0 before any split");
    }
    assert_eq!(read("mycelium_consensus_split_decisions{kind=same_value_other_identity}"), None, "not a split");
    assert_eq!(read("mycelium_consensus_same_value_other_identity{}"), Some(0.0));
    assert_eq!(read("mycelium_consensus_split_undeterminable{}"), Some(0.0));
}

/// **M5: a record this node collected and then sees again is a replay, never `above_live`** (critique finding 12). A
/// permanent decision `X` ended without a marker here: its adoption `X'` sat above it, the collector tombstoned `X@1`.
/// Another value `Y@3` then arrives above `X'` — a genuine split row (2, 3). A replay of `X@1` is told from a first
/// arrival by this node's collected watermark: undeterminable, and only the genuine row confirms. Seen failing first
/// against round 0, which forgot the key at collection and confirmed (1, 3) as `above_live` too.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_collected_record_replayed_is_undeterminable_never_above_live() {
    let (a, _l) = solo().await;
    let slot = "m5/slot";
    let x = env(slot, b"x", Term::Permanent, 1, other(2), 1);
    plant(&a, slot, 1, &x);
    plant(&a, slot, 2, &x); // the same decision re-committed above it (an adoption): one decision, no row
    let engine = super::helpers::make_consensus_engine_ctx(&a.task_ctx, false, false, 0, None);
    engine.collect_records().await;
    assert!(a.task_ctx.kv_state.store.pin().get(life::record_key(slot, 1).as_str()).is_some_and(|e| e.data.is_none()));
    assert!(rows(&a).is_empty(), "{:?}", rows(&a));
    deliver(&a, &commit(slot, 3, &env(slot, b"y", Term::Permanent, 3, other(3), 3)), "probe/m5").await;
    // The replay of the collected record, by gossip.
    inbound(&a, &life::record_key(slot, 1), x.encode(), 51, other(9).id_hash(), false, stamp(&a));
    let replay = rows(&a).into_iter().find(|r| r.lo_ballot == 1).expect("the replay is kept as evidence");
    assert!(matches!(replay.state, EvidenceState::Undeterminable { why: Undeterminable::Resurrected, .. }), "{replay:?}");
    let genuine = rows(&a).into_iter().find(|r| r.lo_ballot == 2).expect("the genuine split");
    det(&a).sweep(&a.task_ctx, genuine.confirm_after_wall_ms);
    assert_eq!(det(&a).confirmed_of(SplitKind::AboveLive), 1, "only the genuine split confirms: {:?}", rows(&a));
    a.shutdown().await;
}

/// **L3: a slot whose name is over the byte bound is not judged, and is counted** — so every bound is in bytes.
/// Seen failing first against round 0, which kept such a name four times per row.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_slot_name_over_the_byte_bound_is_counted_not_judged() {
    let (a, _l) = solo().await;
    let slot = "s".repeat(crate::agent::split_decision::MAX_SLOT_BYTES + 1);
    plant(&a, &slot, 1, &env("x", b"x", Term::Permanent, 1, other(2), 1).pipe_slot(&slot));
    plant(&a, &slot, 2, &env("x", b"y", Term::Permanent, 2, other(3), 2).pipe_slot(&slot));
    det(&a).note_record(&a.task_ctx, &slot, 2, Door::AntiEntropy, wall());
    assert!(rows(&a).is_empty());
    assert_eq!(det(&a).dropped_at(Bound::SlotName), 1);
    a.shutdown().await;
}

/// **L5: E4 through the real anti-entropy door.** B holds a record A never got by gossip (applied to B's store alone,
/// not dispatched); A's anti-entropy round pulls it from B as a `StateResponse` entry, and A's evidence names the door
/// `AntiEntropy`. A short health-check interval drives the rounds.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_record_pulled_by_anti_entropy_is_judged_at_its_door() {
    let (a, b) = crate::test_util::linked_pair(|c| { c.health_check_max_jitter_ms = 50; c.health_check_interval_secs = 1; }).await;
    let slot = "l5/ae";
    plant(&a, slot, 1, &env(slot, b"x", Term::Permanent, 1, other(2), 1));
    let y = env(slot, b"y", Term::Permanent, 2, other(3), 2);
    let upd = crate::framing::GossipUpdate {
        nonce: 77, sender: b.node_id().id_hash(), ttl: 1, is_tombstone: false, timestamp: b.task_ctx.hlc.tick(),
        key: Arc::from(life::record_key(slot, 2).as_str()), value: y.encode(),
    };
    mycelium_core::store::apply_and_notify(&b.task_ctx.kv_state, &upd);
    assert!(until(|| !rows(&a).is_empty(), 30_000).await, "A never pulled the record by anti-entropy");
    let row = only_row(&a, slot);
    assert_eq!(row.hi_arrival.as_ref().map(|r| r.door.clone()), Some(Door::AntiEntropy), "{row:?}");
    a.shutdown().await;
    b.shutdown().await;
}

/// **L5: a relayed COMMIT names its committer only where it was verified, and a copier elsewhere** (review finding 2).
/// Three TLS nodes. A signs a COMMIT and emits it; only B runs a listener, so B verifies it and writes the record,
/// re-gossiping it under B's own key. C never sees the COMMIT processed: its first copy is B's. B's evidence names A as
/// the verified signer; C's names B as a copier and carries no author.
#[cfg(feature = "tls")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_relayed_commit_names_its_signer_where_verified_and_a_copier_elsewhere() {
    let (pa, pb, pc) = (port(), port(), port());
    let dir = std::env::temp_dir().join(format!("myc-split-l5-{pa}"));
    let _ = std::fs::remove_dir_all(&dir);
    let mk = |p: u16, peers: &[u16]| {
        let mut c = cfg(p, peers);
        c.reconnect_backoff_secs = 1;
        c.tls = Some({ let mut t = crate::config::TlsConfig::default(); t.auto_cert_dir = dir.clone(); t });
        c
    };
    // B first: it generates the fleet CA the others share. Each later node dials only nodes already listening.
    let b = GossipAgent::new(other(pb), mk(pb, &[]));
    b.start().await.unwrap();
    let a = GossipAgent::new(other(pa), mk(pa, &[pb]));
    a.start().await.unwrap();
    let c = GossipAgent::new(other(pc), mk(pc, &[pb, pa]));
    c.start().await.unwrap();
    for (x, y) in [(&a, &b), (&b, &c), (&a, &c)] {
        crate::test_util::until_linked(x, y, Duration::from_secs(20)).await.expect("the TLS trio never linked");
    }
    let _lb = b.consensus().start_consensus_listener(ConsensusConfig::default());
    let engine = super::helpers::make_consensus_engine_ctx(&a.task_ctx, false, false, 0, None);
    let mut gossip_first = false;
    for i in 0..GOSSIP_FIRST_TRIES {
        let slot = format!("l5/relay{i}");
        plant(&c, &slot, 1, &env(&slot, b"x", Term::Permanent, 1, other(2), 1));
        assert!(until(|| life::held_record(&b.task_ctx.kv_state, &slot, 1).is_some(), 15_000).await, "B never held the live record");
        let forged = env(&slot, b"forged", Term::Permanent, 2, a.node_id().clone(), 2);
        let signed = engine.sign_payload(encode_consensus_msg(&commit(&slot, 2, &forged)));
        let has_row = |n: &GossipAgent| rows(n).iter().any(|r| *r.slot == *slot);
        for _ in 0..200 {
            let _ = a.mesh().emit(consensus_kind::COMMIT, SignalScope::Cluster, signed.clone());
            if has_row(&b) && has_row(&c) { break; }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        let at_b = only_row(&b, &slot);
        assert!(matches!(at_b.hi_arrival.as_ref().map(|r| &r.door), Some(Door::Committed { signer: Some(s), .. }) if s == a.node_id()), "{at_b:?}");
        assert!(at_b.commit.as_ref().is_some_and(|p| p.verified && p.signer.as_ref() == Some(a.node_id())));
        let at_c = only_row(&c, &slot);
        assert!(at_c.commit.is_none(), "a KV copy carries no author");
        gossip_first = came_by_gossip(&at_c, Door::SignedCopy { copier: b.node_id().id_hash() });
        if gossip_first { break; }
    }
    assert!(gossip_first, "no gossiped copy came first in {GOSSIP_FIRST_TRIES} slots: {:?}", rows(&c));
    for n in [&a, &b, &c] { n.shutdown().await; }
    let _ = std::fs::remove_dir_all(&dir);
}

/// **The inline doors do not scan a slot a member has grown** (#1138 round 1: the CI investigation, and L4). A slot of
/// more than `MAX_INLINE_SLOT_KEYS` keys is not judged where a copy arrives: the copy costs an O(1) size check, is
/// counted `deferred`, and the collector's pass judges the slot once, off the connection reader. Before this, every
/// copy re-scanned the whole slot on the reader: a 3000-record flood of one slot took about 28 s to cross one
/// connection, against 1.7 s with the detector's door planted out (timed in-process; the numbers are in the PR thread).
/// Seen failing first without the size check: the copy was judged inline and raised its row at once.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_grown_slot_is_judged_by_the_collector_not_on_every_copy() {
    let (a, _l) = solo().await;
    let slot = "grown/slot";
    let n = crate::agent::split_decision::MAX_INLINE_SLOT_KEYS as u64 + 10;
    let x = env(slot, b"x", Term::Permanent, 1, other(2), 1);
    for b in 1..=n { plant(&a, slot, b, &Envelope { lineage: 1, ..x.clone() }); } // one decision, re-committed: no split
    let forged = env(slot, b"forged", Term::Permanent, n + 1, other(9), n + 1);
    inbound(&a, &life::record_key(slot, n + 1), forged.encode(), 61, other(9).id_hash(), false, stamp(&a));
    assert!(rows(&a).is_empty(), "judged inline: {:?}", rows(&a).len());
    assert_eq!(det(&a).dropped_at(Bound::Deferred), 1, "deferred, counted");
    let engine = super::helpers::make_consensus_engine_ctx(&a.task_ctx, false, false, 0, None);
    engine.collect_records().await;
    assert!(rows(&a).iter().any(|r| r.hi_ballot == n + 1 && r.kind == SplitKind::AboveLive), "the collector judged the slot");
    a.shutdown().await;
}

/// **B1 (#1138 round 2): a slot grown past the inline bound still counts an overwrite of its top and a record against
/// this acceptor's acceptance.** 300 junk keys under the slot's scope defer only the scan of its other records; the
/// arrival (with its time, taken inline — F1), the same-key overwrite check and the acceptance check stay inline. Seen
/// failing first against round 1, whose deferral returned before the arrival was recorded: no arrival, no row.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_junk_grown_slot_still_counts_an_overwrite_of_its_top_and_a_record_against_own_acceptance() {
    let (a, _l) = solo().await;
    let slot = "b1/grown";
    tag_electorate(&a, slot);
    let prefix = life::slot_prefix(slot);
    for i in 0..300 { let _ = a.kv().set(format!("{prefix}junk/{i:04}"), b"x".to_vec()); }
    assert!(life::slot_key_count(&a.task_ctx.kv_state, slot) > crate::agent::split_decision::MAX_INLINE_SLOT_KEYS);
    let peer = other(9).id_hash();
    let key = life::record_key(slot, 5);
    let x = env(slot, b"x", Term::Permanent, 5, other(2), 5);
    let before = wall();
    inbound(&a, &key, x.encode(), 71, peer, false, stamp(&a));
    let first = det(&a).arrival(&key).expect("F1: a deferred slot's top gets its arrival inline");
    assert!(first.at_wall_ms >= before && first.door == Door::Unsigned { claimed_sender: peer }, "{first:?}");
    assert!(det(&a).dropped_at(Bound::Deferred) >= 1, "only the scan is deferred, counted");
    // A same-key overwrite of the live top, at its own ballot key.
    inbound(&a, &key, env(slot, b"forged", Term::Permanent, 5, other(9), 5).encode(), 72, peer, false, stamp(&a));
    assert!(rows(&a).iter().any(|r| r.kind == SplitKind::SameBallot && r.lo_ballot == 5), "the overwrite went unseen: {:?}", rows(&a));
    // A record at a ballot this acceptor accepted another envelope at.
    let mine = env(slot, b"mine", Term::Permanent, 6, a.node_id().clone(), 6);
    a.task_ctx.consensus_accepted.pin().insert(Arc::from(slot), AcceptorSlot {
        promised: 6, promised_to: Some(1), accepted: Some((6, Accepted::Envelope(mine.encode()))),
        groups: vec![Arc::from("g")], made_in: MadeIn::Unknown,
    });
    inbound(&a, &life::record_key(slot, 6), env(slot, b"theirs", Term::Permanent, 6, other(3), 6).encode(), 73, peer, false, stamp(&a));
    assert!(rows(&a).iter().any(|r| r.kind == SplitKind::AgainstOwnAcceptance && r.lo_ballot == 6), "{:?}", rows(&a));
    assert_eq!(det(&a).confirmed_of(SplitKind::SameBallot) + det(&a).confirmed_of(SplitKind::AgainstOwnAcceptance), 2);
    a.shutdown().await;
}

/// **F4: the gauges are published when the collector starts**, before any split and long before its first sweep (60 s),
/// so every series exists at 0 for an alert's `delta`. Seen failing first with the start-time publish removed: nothing
/// was published inside the bound.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_gauges_are_published_when_the_collector_starts() {
    let (a, _l) = solo().await;
    assert!(until(|| det(&a).published() >= 1, 5_000).await, "the collector started without publishing the gauges");
    assert!(rows(&a).is_empty());
    a.shutdown().await;
}

/// **F5: a confirmed row is pruned once its lower record is gone and a grace has passed**; its count stands. Seen
/// failing first against round 1, which kept confirmed rows until the bound.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_confirmed_row_is_pruned_once_its_lower_record_is_gone() {
    let (a, _l) = solo().await;
    let slot = "f5/slot";
    plant(&a, slot, 1, &env(slot, b"x", Term::Permanent, 1, other(2), 1));
    deliver(&a, &commit(slot, 2, &env(slot, b"z", Term::Permanent, 2, other(3), 2)), "probe/f5").await;
    let confirm_at = only_row(&a, slot).confirm_after_wall_ms;
    det(&a).sweep(&a.task_ctx, confirm_at);
    assert!(matches!(only_row(&a, slot).state, EvidenceState::Confirmed { .. }));
    det(&a).sweep(&a.task_ctx, confirm_at + grace(&a) + 1);
    assert_eq!(rows(&a).iter().filter(|r| &*r.slot == slot).count(), 1, "kept while its lower record is held");
    let engine = super::helpers::make_consensus_engine_ctx(&a.task_ctx, false, false, 0, None);
    engine.collect_records().await;
    assert!(life::held_record(&a.task_ctx.kv_state, slot, 1).is_none(), "the lower record is collected");
    det(&a).sweep(&a.task_ctx, confirm_at + grace(&a) + 1);
    assert!(rows(&a).iter().all(|r| &*r.slot != slot), "a settled confirmed row is pruned: {:?}", rows(&a));
    assert_eq!(det(&a).confirmed_of(SplitKind::AboveLive), 1, "the count stands");
    a.shutdown().await;
}

trait PipeSlot { fn pipe_slot(self, slot: &str) -> Envelope; }
impl PipeSlot for Envelope {
    /// The same envelope for another slot (its digest unchanged: the slot is not in the value).
    fn pipe_slot(self, slot: &str) -> Envelope { Envelope { slot: slot.to_string(), ..self } }
}
