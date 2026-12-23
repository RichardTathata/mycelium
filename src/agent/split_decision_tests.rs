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

use crate::agent::split_decision::{grace_ms, Door, EvidenceState, Resolution, SplitDetector, SplitEvidence, SplitKind};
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
    let slot = "e3/slot";
    plant(&a, slot, 1, &env(slot, b"x", Term::Permanent, 1, other(2), 1));
    let forged = env(slot, b"forged", Term::Permanent, 2, other(9), 2);
    let _ = b.kv().set(life::record_key(slot, 2), forged.encode().to_vec());
    assert!(until(|| !rows(&a).is_empty(), 20_000).await, "A never judged the signed record");
    let row = only_row(&a, slot);
    assert_eq!(row.kind, SplitKind::AboveLive);
    assert_eq!(row.hi_arrival.as_ref().map(|a| a.door.clone()), Some(Door::SignedCopy { copier: b.node_id().id_hash() }));
    assert!(row.commit.is_none(), "a KV copy carries no author");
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
    let slot = "e5/slot";
    plant(&a, slot, 1, &env(slot, b"x", Term::Permanent, 1, other(2), 1));
    let _ = b.kv().set(life::record_key(slot, 2), env(slot, b"y", Term::Permanent, 2, other(3), 2).encode().to_vec());
    assert!(until(|| !rows(&a).is_empty(), 15_000).await, "A never judged the frame");
    let row = only_row(&a, slot);
    assert_eq!(row.hi_arrival.as_ref().map(|a| a.door.clone()), Some(Door::Unsigned { claimed_sender: b.node_id().id_hash() }));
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
    no_split(&a);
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
    assert!(matches!(only_row(&a, slot).state, EvidenceState::Resolved { how: Resolution::MarkerCollectable, .. }),
        "{:?}", only_row(&a, slot));
    assert_eq!(det(&a).undeterminable(), before + 1);
    det(&a).sweep(&a.task_ctx, row.confirm_after_wall_ms);
    no_split(&a);
    a.shutdown().await;
}

/// **N6: a legacy re-carry wrapped by another carrier** keeps the value: never a split. The same value under another
/// identity above a live record is counted on its own after the grace (`consensus_split_same_value_other_identity`).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_re_carry_by_another_carrier_never_counts() {
    let (a, _l) = solo().await;
    let slot = "n6/slot";
    plant(&a, slot, 1, &env(slot, b"x", Term::Permanent, 1, other(2), 1));
    let wrapped = Envelope::wrap_legacy(slot, Bytes::from_static(b"x"), Term::Permanent, other(3), 3, 3);
    deliver(&a, &commit(slot, 3, &wrapped), "probe/n6").await;
    let row = only_row(&a, slot);
    assert_eq!(row.kind, SplitKind::SameValueOtherIdentity);
    det(&a).sweep(&a.task_ctx, row.confirm_after_wall_ms);
    no_split(&a);
    assert_eq!(a.system_stats().consensus_split_same_value_other_identity, 1);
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
    det(&a).note_record(&a.task_ctx, slot, 1, Door::AntiEntropy, exp + drift(&a) + 1);
    assert!(rows(&a).iter().all(|r| &*r.slot != slot), "{:?}", rows(&a));
    assert_eq!(det(&a).undeterminable(), before + 1);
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
    deliver(&a, &commit(slot, 4, &env(slot, b"y", Term::Permanent, 4, other(3), 4)), "probe/r8").await;
    assert!(rows(&a).iter().all(|r| &*r.slot != slot), "{:?}", rows(&a));
    assert!(det(&a).undeterminable() > before);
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
