//! **Row A's interleavings against the decision record** — `docs/design/lock-lifecycle.md` §9, the
//! rows that need the record itself (writing an envelope, delivering a `CommitTerm`, reading the top),
//! plus C1 and C2. Written first against the new API; the black-box rows are in
//! `lock_lifecycle_tests`.

use crate::consensus::{consensus_kind, encode_consensus_msg, ConsensusConfig, ConsensusMsg, ConsensusResult};
use crate::consensus_life::{self as life, Envelope, SlotView, Term};
use crate::signal::SignalScope;
use crate::{GossipAgent, GossipConfig, NodeId};
use bytes::Bytes;
use std::sync::Arc;
use std::time::Duration;

fn port() -> u16 { crate::test_util::alloc_port() }

async fn node(p: u16, peers: &[u16]) -> GossipAgent {
    let mut cfg = GossipConfig::default();
    cfg.bind_address = "127.0.0.1".parse().unwrap();
    cfg.bind_port = p;
    cfg.bootstrap_peers = peers.iter().map(|q| NodeId::new("127.0.0.1", *q).unwrap()).collect();
    let a = GossipAgent::new(NodeId::new("127.0.0.1", p).unwrap(), cfg);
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

fn top(a: &GossipAgent, slot: &str) -> SlotView { life::read_slot(&a.task_ctx.kv_state, slot, wall()) }

fn top_env(a: &GossipAgent, slot: &str) -> Envelope {
    match top(a, slot) { SlotView::Top(t) => t.env, other => panic!("no top record for {slot}: {other:?}") }
}

fn decided(a: &GossipAgent, slot: &str) -> u64 {
    a.task_ctx.kv_state.store.pin().get(format!("consensus/decided/{slot}").as_str())
        .and_then(|e| e.data.clone()).map(|b| crate::consensus::decode_ballot(&b)).unwrap_or(0)
}

fn other_node() -> NodeId { NodeId::new("127.0.0.1", 1).unwrap() }

/// Deliver `msg` to `a`'s listener and return once it has been processed: a probe `CommitTerm`
/// emitted after it is applied after it (the listener drains its queue in order).
async fn deliver(a: &GossipAgent, msg: &ConsensusMsg, probe: &str) {
    let env = Envelope::new(probe, Bytes::from_static(b"p"), Term::Permanent, 1, other_node(), 1);
    let probe_msg = ConsensusMsg::CommitTerm { slot: Arc::from(probe), ballot: 1, envelope: env.encode() };
    let key = life::record_key(probe, 1);
    let done = until_emit(a, msg, &probe_msg, || a.task_ctx.kv_state.store.pin().get(key.as_str()).is_some_and(|e| e.data.is_some())).await;
    assert!(done, "the probe COMMIT behind the message was never applied");
}

async fn until_emit(a: &GossipAgent, msg: &ConsensusMsg, probe: &ConsensusMsg, done: impl Fn() -> bool) -> bool {
    for _ in 0..200 {
        let _ = a.mesh().emit(consensus_kind::COMMIT, SignalScope::Cluster, encode_consensus_msg(msg));
        let _ = a.mesh().emit(consensus_kind::COMMIT, SignalScope::Cluster, encode_consensus_msg(probe));
        tokio::time::sleep(Duration::from_millis(25)).await;
        if done() { return true; }
    }
    done()
}

/// C1: `elect_leader` is leased by default (30 s); `release_leadership` steps down; permanence is an
/// explicit opt-in.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn c1_elect_leader_is_leased_by_default_with_a_release_path() {
    let (a, _l) = solo().await;
    a.mesh().join_group("c1");
    let l = a.consensus().elect_leader_receipt("c1").await.expect("elects");
    assert_eq!(l.leader, *a.node_id());
    assert!(matches!(top_env(&a, "leader/c1").term, Term::Lease { ms: 30_000, .. }), "the default lease");
    assert!(a.consensus().release_leadership("c1").await, "the leader may release");
    assert_eq!(a.consensus().consensus_get("leader/c1"), None, "released leadership reads as no leader");
    assert!(!a.consensus().release_leadership("c1").await, "nothing left to release");
    a.mesh().join_group("c1-perm");
    a.consensus().elect_leader_with("c1-perm", crate::LeaderTerm::Permanent).await.expect("elects");
    assert_eq!(top_env(&a, "leader/c1-perm").term, Term::Permanent);
    a.shutdown().await;
}

/// Row 13 (R2-3): a live permanent leader whose decision a stale-view node re-committed at a higher
/// ballot (the same envelope, adopted) releases — and the release ends the re-commit too.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn row13_a_release_ends_an_adopted_recommit() {
    let (a, _l) = solo().await;
    a.mesh().join_group("r13b");
    a.consensus().elect_leader_with("r13b", crate::LeaderTerm::Permanent).await.expect("elects");
    let env = top_env(&a, "leader/r13b");
    let higher = decided(&a, "leader/r13b") + 3;
    deliver(&a, &ConsensusMsg::CommitTerm { slot: Arc::from("leader/r13b"), ballot: higher, envelope: env.encode() }, "probe/r13b").await;
    assert!(matches!(top(&a, "leader/r13b"), SlotView::Top(t) if t.ballot == higher), "the re-commit is the top");
    assert!(a.consensus().release_leadership("r13b").await, "a live permanent leader was refused its release");
    assert_eq!(a.consensus().consensus_get("leader/r13b"), None, "the adopted re-commit outlived the release");
    a.shutdown().await;
}

/// C1: a dead leader's lease lapses and a survivor's election succeeds, `Decided`.
#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
async fn c1_a_dead_leaders_lease_lapses_and_a_new_election_succeeds() {
    let (p1, p2, p3) = (port(), port(), port());
    // Each node dials only the nodes started before it.
    let a = node(p1, &[]).await;
    let b = node(p2, &[p1]).await;
    let c = node(p3, &[p1, p2]).await;
    let _ls: Vec<_> = [&a, &b, &c].iter().map(|n| n.consensus().start_consensus_listener(ConsensusConfig::default())).collect();
    for n in [&a, &b, &c] { n.mesh().join_group("c1d"); }
    assert!(until(|| [&a, &b, &c].iter().all(|n| n.mesh().group_members("c1d").len() >= 3), 30_000).await);
    let l = a.consensus().elect_leader_with("c1d", crate::LeaderTerm::Lease(Duration::from_secs(2))).await.expect("A elects");
    assert_eq!(l.leader, *a.node_id());
    assert!(until(|| b.consensus().consensus_get("leader/c1d").is_some(), 5_000).await, "B saw A's leadership");
    a.shutdown().await;
    let mut won = false;
    for _ in 0..60 {
        if let Ok(l) = b.consensus().elect_leader_receipt("c1d").await
            && l.leader == *b.node_id() && l.basis == crate::LeadershipBasis::Decided {
            won = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    assert!(won, "a dead leader was reported for ever");
    b.shutdown().await;
    c.shutdown().await;
}

/// C2: acceptor state for a finished decision shrinks to the node-owned floor; a promise to a later
/// ballot on a finished slot, and a live slot's state, survive.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn c2_acceptor_state_shrinks_to_a_floor_once_its_decision_is_over() {
    use crate::consensus::{accepted_key, decode_acceptor, prepare_slot, PrepareOutcome};
    let (a, _l) = solo().await;
    let ttl = Duration::from_secs(60);
    let g = a.consensus().distributed_lock("c2-done", ttl).await.expect("acquire");
    let done_ballot = decided(&a, "lock/c2-done");
    g.release();
    let g = a.consensus().distributed_lock("c2-inflight", ttl).await.expect("acquire");
    let inflight_ballot = decided(&a, "lock/c2-inflight");
    g.release();
    let inflight: Arc<str> = Arc::from("lock/c2-inflight");
    assert!(matches!(prepare_slot(&a.task_ctx.consensus_accepted, &inflight, inflight_ballot + 1, 7, 0), PrepareOutcome::Promised(_)));
    let held = a.consensus().distributed_lock("c2-live", ttl).await.expect("acquire");
    let mem = |s: &str| a.task_ctx.consensus_accepted.pin().get(s).cloned();
    let record = |s: &str| a.task_ctx.kv_state.store.pin().get(accepted_key(a.node_id(), s).as_str())
        .and_then(|e| e.data.clone()).and_then(|b| decode_acceptor(&b));

    assert!(a.consensus().collect_finished_acceptor_state().await >= 1);
    let done = mem("lock/c2-done").expect("the floor is kept");
    assert_eq!((done.promised, done.accepted.is_none()), (done_ballot, true), "shrunk to the floor");
    let rec = record("lock/c2-done").expect("the durable record is kept");
    assert_eq!((rec.promised, rec.accepted.is_none()), (done_ballot, true), "the durable record shrank too");
    assert_eq!(mem("lock/c2-inflight").map(|s| s.promised), Some(inflight_ballot + 1), "an in-flight promise was touched");
    assert!(mem("lock/c2-live").is_some_and(|s| s.accepted.is_some()), "a live slot's acceptance was collected");
    let g = a.consensus().distributed_lock("c2-done", ttl).await;
    assert!(g.is_ok(), "re-acquire after collection: {:?}", g.err());
    std::mem::forget(g);
    std::mem::forget(held);
    a.shutdown().await;
}

/// C2 / review round 2 finding 8: the shrink's compare-and-set re-check — a promise above the ended
/// ballot that arrived after the candidate was chosen is not shrunk.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn c2_the_shrink_rechecks_the_promise_inside_its_compare_and_set() {
    use crate::consensus::{prepare_slot, PrepareOutcome};
    let a = node(port(), &[]).await;
    let leased = ConsensusConfig { committed_lease_secs: Some(0), ..ConsensusConfig::default() };
    let ConsensusResult::Committed { ballot, .. } =
        a.consensus().cluster_propose("cas", Bytes::from_static(b"v"), leased).await else { panic!("commits") };
    let slot: Arc<str> = Arc::from("cas");
    assert!(matches!(prepare_slot(&a.task_ctx.consensus_accepted, &slot, ballot + 1, 9, 0), PrepareOutcome::Promised(_)));
    let engine = super::helpers::make_consensus_engine_ctx(&a.task_ctx, false, false, 0, None);
    assert!(!engine.shrink_acceptor_for_test(&slot, ballot), "a newer promise was shrunk");
    assert_eq!(a.task_ctx.consensus_accepted.pin().get(&slot).map(|s| s.promised), Some(ballot + 1));
    a.shutdown().await;
}

/// C2 / round 2 finding 4: one pass collects at most the budget.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn c2_collection_is_bounded_per_pass() {
    use crate::consensus::ACCEPTOR_COLLECT_BUDGET;
    let a = node(port(), &[]).await;
    let leased = ConsensusConfig { committed_lease_secs: Some(0), ..ConsensusConfig::default() };
    let n = ACCEPTOR_COLLECT_BUDGET + 6;
    for i in 0..n {
        let r = a.consensus().cluster_propose(&format!("budget/{i}"), Bytes::from_static(b"v"), leased.clone()).await;
        assert!(matches!(r, ConsensusResult::Committed { .. }), "{r:?}");
    }
    tokio::time::sleep(Duration::from_millis(20)).await;
    assert_eq!(a.consensus().collect_finished_acceptor_state().await, ACCEPTOR_COLLECT_BUDGET);
    assert_eq!(a.consensus().collect_finished_acceptor_state().await, n - ACCEPTOR_COLLECT_BUDGET);
    a.shutdown().await;
}

/// Row 5 (R1-1b): a late COMMIT below a newer decision writes the lower record; the top stays.
/// Row 6 / 19 (R1-1c, R3-3): a `CommitTerm` alone carries the whole decision — value and window.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn row05_06_19_a_commit_carries_the_whole_decision_and_a_lower_one_never_outranks() {
    let (a, _l) = solo().await;
    let b_env = Envelope::new("r05", Bytes::from_static(b"vB"), Term::Lease { ms: 60_000, expires_at_ms: wall() + 60_000 }, 9, other_node(), 5);
    deliver(&a, &ConsensusMsg::CommitTerm { slot: Arc::from("r05"), ballot: 9, envelope: b_env.encode() }, "probe/r05a").await;
    assert_eq!(a.consensus().consensus_get("r05").as_deref(), Some(b"vB".as_slice()), "the COMMIT alone carried value and window");
    assert!(matches!(top(&a, "r05"), SlotView::Top(t) if t.env.expires_at_ms() == b_env.expires_at_ms()));
    let a_env = Envelope::new("r05", Bytes::from_static(b"vA"), Term::Permanent, 5, other_node(), 3);
    deliver(&a, &ConsensusMsg::CommitTerm { slot: Arc::from("r05"), ballot: 5, envelope: a_env.encode() }, "probe/r05b").await;
    assert_eq!(a.consensus().consensus_get("r05").as_deref(), Some(b"vB".as_slice()), "a lower record outranked the top");
    a.shutdown().await;
}

/// Row 7 (R1-2): a legacy re-stamp of `committed` — live by the legacy reading — does not revive an
/// ended decision for an upgraded reader. (A reader of the legacy keys would read it live.)
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn row07_a_legacy_restamp_of_committed_is_not_read() {
    let (a, _l) = solo().await;
    let g = a.consensus().distributed_lock("r07", Duration::from_secs(60)).await.expect("acquire");
    let held = a.consensus().consensus_get("lock/r07").expect("held");
    g.release();
    assert_eq!(a.consensus().consensus_get("lock/r07"), None);
    // An older learner's re-stamp: the committed value, live for 60 s by the legacy reading.
    let _ = a.kv().set("consensus/committed/lock/r07", held);
    let _ = a.kv().set("consensus/lease/lock/r07", crate::consensus::encode_lease_ms(60_000));
    assert_eq!(a.consensus().consensus_get("lock/r07"), None, "the legacy keys revived a released lock");
    a.shutdown().await;
}

/// Row 8 (R1-3, Q2): a release ends the lineage — a renewal of it, committing after the release, is
/// ended too.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn row08_a_release_ends_every_renewal_of_its_lineage() {
    let (a, _l) = solo().await;
    a.mesh().join_group("r08");
    a.consensus().elect_leader_receipt("r08").await.expect("elects");
    let first = top_env(&a, "leader/r08");
    a.consensus().elect_leader_receipt("r08").await.expect("renews");
    let renewed = top_env(&a, "leader/r08");
    assert_eq!(renewed.lineage, first.lineage, "a renewal keeps the lineage");
    assert!(renewed.expires_at_ms() >= first.expires_at_ms(), "and takes a fresh window");
    assert!(a.consensus().release_leadership("r08").await);
    // A renewal that was in flight commits after the release, at a higher ballot.
    let late = Envelope { term: Term::Lease { ms: 30_000, expires_at_ms: wall() + 30_000 }, ..renewed.clone() };
    let b = decided(&a, "leader/r08") + 1;
    deliver(&a, &ConsensusMsg::CommitTerm { slot: Arc::from("leader/r08"), ballot: b, envelope: late.encode() }, "probe/r08").await;
    assert_eq!(a.consensus().consensus_get("leader/r08"), None, "a renewal outlived the release of its lineage");
    a.shutdown().await;
}

/// Row 10, turned round in 3.0: a committed key without a decision record is no decision, so it is neither read nor released.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn row10_a_committed_key_without_its_record_is_no_leader() {
    let a = node(port(), &[]).await;
    let _ = a.kv().set("consensus/committed/leader/r10", Bytes::from(a.node_id().to_string().into_bytes()));
    assert_eq!(a.consensus().consensus_get("leader/r10"), None, "read as a leader");
    assert!(!a.consensus().release_leadership("r10").await, "and released");
    a.shutdown().await;
}

/// **A watched slot is told of the decision's record, and of its release.** The committed key can come first and tells nothing yet:
/// a receiver that followed it was woken for it, and not again for the record.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_slots_watch_follows_its_record() {
    let a = node(port(), &[]).await;
    let mut rx = a.consensus().consensus_rx("app/w");
    let _ = a.kv().set("consensus/committed/app/w", Bytes::from_static(b"v"));
    assert!(tokio::time::timeout(Duration::from_millis(300), rx.changed()).await.is_err(), "woken with no record: {:?}", rx.borrow());
    let env = Envelope::new("app/w", Bytes::from_static(b"v"), Term::Permanent, 1, a.node_id().clone(), 7);
    let _ = a.kv().set(life::sentinel_key("app/w"), Bytes::from_static(&life::SENTINEL));
    let _ = a.kv().set(life::record_key("app/w", 3), env.stored().0);
    tokio::time::timeout(Duration::from_secs(5), rx.changed()).await.expect("told of the record").unwrap();
    assert_eq!((rx.borrow_and_update().clone(), a.consensus().consensus_get("app/w")), (Some(Bytes::from_static(b"v")), Some(Bytes::from_static(b"v"))));
    crate::consensus::release_envelope_try(&a.task_ctx, "app/w", &env);
    tokio::time::timeout(Duration::from_secs(5), rx.changed()).await.expect("told of the release").unwrap();
    assert_eq!(*rx.borrow(), None);
    a.shutdown().await;
}

/// Row 16 / review round 2 finding 9: a decision record far above every observed ballot is counted.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn row16_a_forged_record_ballot_is_counted() {
    let (a, _l) = solo().await;
    let forged = Envelope::new("r16", Bytes::from_static(b"f"), Term::Permanent, 1, other_node(), 1);
    let _ = a.kv().set(life::record_key("r16", u64::MAX - 1), forged.encode());
    let env = Envelope::new("r16", Bytes::from_static(b"v"), Term::Permanent, 3, other_node(), 1);
    deliver(&a, &ConsensusMsg::CommitTerm { slot: Arc::from("r16"), ballot: 3, envelope: env.encode() }, "probe/r16").await;
    assert!(a.system_stats().consensus_decided_floor_anomalies >= 1, "a forged record ballot went uncounted");
    a.shutdown().await;
}

/// Row 18 (R3-2): a released permanent leader, holding a higher decided ballot but not the newer
/// decision, cannot release again or address the newer decision — even one whose lineage number
/// equals its own (another proposer's); the newer leader reads live.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn row18_a_release_cannot_address_a_newer_decision() {
    let (a, _l) = solo().await;
    a.mesh().join_group("r18");
    a.consensus().elect_leader_with("r18", crate::LeaderTerm::Permanent).await.expect("elects");
    let mine = top_env(&a, "leader/r18");
    assert!(a.consensus().release_leadership("r18").await);
    let _ = a.kv().set("consensus/decided/leader/r18", crate::consensus::encode_ballot(9));
    assert!(!a.consensus().release_leadership("r18").await, "a released leader released again");
    let c = Envelope::new("leader/r18", Bytes::from_static(b"C"), Term::Permanent, mine.lineage, other_node(), 99);
    deliver(&a, &ConsensusMsg::CommitTerm { slot: Arc::from("leader/r18"), ballot: 9, envelope: c.encode() }, "probe/r18").await;
    assert_eq!(a.consensus().consensus_get("leader/r18").as_deref(), Some(b"C".as_slice()), "A's release ended the newer leader");
    a.shutdown().await;
}

/// Row 24 (review finding 1): a permanent decision's marker is never collected; a lease's only after
/// its expiry plus the drift bound; lower records are tombstoned; the sentinel keeps a slot whose
/// records are gone from ever reading the legacy way.
#[test]
fn row24_collection_never_drops_a_permanent_marker() {
    let kv = crate::consensus_life::test_kv(1024);
    let put = |k: String, v: Bytes| crate::store::apply_and_notify(&kv, &crate::framing::GossipUpdate {
        nonce: fastrand::u64(..), sender: 1, ttl: 1, is_tombstone: false, timestamp: 1, key: Arc::from(k.as_str()), value: v });
    let n = other_node();
    let perm = Envelope::new("s", Bytes::from_static(b"A"), Term::Permanent, 5, n.clone(), 1);
    let lease = Envelope::new("s", Bytes::from_static(b"L"), Term::Lease { ms: 1, expires_at_ms: 1_000 }, 7, n.clone(), 2);
    let top_env = Envelope::new("s", Bytes::from_static(b"C"), Term::Permanent, 9, n.clone(), 3);
    put(life::sentinel_key("s"), Bytes::from_static(&life::SENTINEL));
    for (b, e) in [(5, &perm), (7, &lease), (9, &top_env)] {
        put(life::record_key("s", b), e.encode());
        put(life::marker_key("s", e.lineage, &e.proposer), life::encode_marker(e));
    }
    let c = life::collectable(&kv, "s", 1_000 + 300_000 + 1, 300_000).expect("a top is held");
    assert!(c.dead_keys.contains(&life::record_key("s", 5)) && c.dead_keys.contains(&life::record_key("s", 7)), "lower records go");
    assert!(!c.dead_keys.contains(&life::record_key("s", 9)), "never the top");
    assert!(c.dead_keys.contains(&life::marker_key("s", 7, &n)), "an expired lease marker past the drift bound goes");
    assert!(!c.dead_keys.contains(&life::marker_key("s", 5, &n)), "a permanent marker is never collected");
    assert!(!c.dead_keys.contains(&life::sentinel_key("s")), "never the sentinel");
    let early = life::collectable(&kv, "s", 1_000 + 1, 300_000).expect("a top is held");
    assert!(!early.dead_keys.contains(&life::marker_key("s", 7, &n)), "not before the drift bound");
    // Every record gone, the sentinel kept: unknown — never the legacy fallback.
    for b in [5u64, 7, 9] {
        crate::store::apply_and_notify(&kv, &crate::framing::GossipUpdate {
            nonce: fastrand::u64(..), sender: 1, ttl: 1, is_tombstone: true, timestamp: 2, key: Arc::from(life::record_key("s", b).as_str()), value: Bytes::new() });
    }
    put("consensus/committed/s".into(), Bytes::from_static(b"legacy"));
    assert!(matches!(life::read_slot(&kv, "s", 0), SlotView::Unknown));
}

/// Row 28 (review finding 8): a slot named `lock/a/<16 hex>` cannot inject a top record into `lock/a`.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn row28_a_nested_slot_name_cannot_inject_a_record() {
    let a = node(port(), &[]).await;
    assert!(matches!(a.consensus().cluster_propose("lock/a/0000000000000009", Bytes::from_static(b"x"), ConsensusConfig::default()).await,
        ConsensusResult::Committed { .. }));
    assert!(matches!(top(&a, "lock/a"), SlotView::NoRecord), "a nested slot's record was read as lock/a's");
    assert_eq!(a.consensus().consensus_get("lock/a"), None);
    a.shutdown().await;
}

/// **#1116's interleaving: a rival commits this node's own envelope after this node's ballots are spent.** Shared by
/// the library door's test below and the gateway route's (`http_tests`).
///
/// `a` and `b` are a peered pair with a listener on each; `acquire` is `a`'s acquisition of `slot`, run as a task.
/// - `b`'s listener holds every proposal for `slot` (`hold_proposals`), so it never votes for `a`'s: `a`'s first
///   ballot promises, `a` accepts its own envelope and proposes it, and waits for a vote that cannot come.
/// - Once `a`'s proposal has reached the hold, `a`'s next two claims are refused unmade (`TEST_REFUSE_OWN_CLAIMS`),
///   so its remaining ballots end without a proposal and it returns `Timeout` — its ballots spent.
/// - Meanwhile `b` proposes a value of its own; its phase 1 hears `a`'s acceptance, adopts it, and `a`'s listener
///   votes for it: `b` commits **`a`'s envelope** under `b`'s ballot, and is told `Superseded`. The test waits until
///   `a`'s slot names it.
/// - Then the hold is released and `a`'s acquisition runs to its end.
///
/// Returns the acquisition's result, the decision `a`'s slot held before it ended (proposer `a`, `a`'s value), and
/// how many of the refusals were left unused (0: the path ran as described).
pub(crate) async fn rival_commits_own_envelope<T: Send + 'static>(
    a: &GossipAgent, b: &GossipAgent, slot: &str, acquire: impl std::future::Future<Output = T> + Send + 'static,
) -> (T, Envelope, u32) {
    rival_commits_after(a, b, slot, 2, acquire).await
}

/// [`rival_commits_own_envelope`] for a proposal of `later + 1` ballots.
async fn rival_commits_after<T: Send + 'static>(
    a: &GossipAgent, b: &GossipAgent, slot: &str, later: u32, acquire: impl std::future::Future<Output = T> + Send + 'static,
) -> (T, Envelope, u32) {
    use std::sync::atomic::{AtomicU32, Ordering};
    let hold = crate::consensus::hold_proposals(b.node_id(), slot);
    let task = tokio::spawn(acquire);
    assert!(until(|| hold.reached() >= 1, 10_000).await, "a's proposal never reached b's listener");
    let refusals = Arc::new(AtomicU32::new(later));
    crate::consensus::TEST_REFUSE_OWN_CLAIMS.pin().insert(a.node_id().to_string(), (slot.to_string(), Arc::clone(&refusals)));
    let leased = ConsensusConfig { committed_lease_secs: Some(60), ..ConsensusConfig::default() };
    let rival = b.consensus().exclusive_propose(slot, Bytes::from_static(b"the rival's own value"), leased).await;
    // A proposer that commits an adopted value is told `Superseded` (its own value did not win); the slot says what did.
    assert!(matches!(rival, ConsensusResult::Superseded { .. }), "the rival did not adopt a's value: {rival:?}");
    let prefix = format!("{}:", a.node_id());
    let names_a = || matches!(top(a, slot), SlotView::Top(t)
        if !t.ended && t.env.proposer == *a.node_id() && t.value.as_ref().is_some_and(|v| v.starts_with(prefix.as_bytes())));
    assert!(until(names_a, 10_000).await, "the rival's commit of a's envelope never reached a: {:?}", top(a, slot));
    let decided = top_env(a, slot);
    drop(hold);
    let out = task.await.expect("the acquisition task");
    crate::consensus::TEST_REFUSE_OWN_CLAIMS.pin().remove(&a.node_id().to_string());
    (out, decided, refusals.load(Ordering::SeqCst))
}

/// A peered pair with a listener on each.
async fn linked_pair() -> (GossipAgent, GossipAgent, crate::ConsensusListenerHandle, crate::ConsensusListenerHandle) {
    let (p1, p2) = (port(), port());
    let a = node(p1, &[p2]).await;
    let b = node(p2, &[p1]).await;
    let la = a.consensus().start_consensus_listener(ConsensusConfig::default());
    let lb = b.consensus().start_consensus_listener(ConsensusConfig::default());
    assert!(until(|| crate::test_util::peered(&a, &b), 10_000).await, "the pair never peered");
    (a, b, la, lb)
}

/// **#1116: an acquire whose own envelope a rival committed is acquired** — `distributed_lock` (and so `try_lock` and
/// `LockService::lock`, which call it). Before, the `Timeout` became `Err` while the slot named this node and this
/// acquire's nonce, and every acquirer was `Superseded` until the lease ended: the lock held by nobody.
///
/// Seen failing first (2026-12-22) on the unfixed door: `Err(Timeout { ballots_tried: 3 })`, the slot's decision
/// proposer `a` with `a`'s value.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_acquire_whose_own_envelope_a_rival_committed_is_acquired() {
    let (a, b, _la, _lb) = linked_pair().await;
    let ca = a.consensus();
    let (got, decided, left) = rival_commits_own_envelope(&a, &b, "lock/own-after-timeout",
        async move { ca.distributed_lock("own-after-timeout", Duration::from_secs(60)).await }).await;
    assert_eq!(left, 0, "a's later claims were not both refused: the interleaving did not run as described");
    let guard = match got {
        Ok(g) => g,
        Err(e) => panic!("the acquire answered {e:?} while its slot names it: proposer {}, value {:?}",
            decided.proposer, decided.value.as_ref().map(|v| String::from_utf8_lossy(v).into_owned())),
    };
    assert_eq!(guard.token, decided.token, "the guard's token is the decision's");
    // The guard is the lock's one handle: releasing it frees the slot for the next acquirer.
    guard.release();
    let ended = |n: &GossipAgent| matches!(top(n, "lock/own-after-timeout"), SlotView::Top(t) if t.ended);
    assert!(until(|| ended(&a) && ended(&b), 10_000).await, "the release never reached both nodes");
    b.consensus().distributed_lock("own-after-timeout", Duration::from_secs(5)).await
        .expect("the released lock is free to the next acquirer");
    // #1133 N2: the rival's adoption of `a`'s envelope is one decision — the split detector raised nothing on either node.
    for n in [&a, &b] {
        let rows = n.task_ctx.split_decisions.evidence();
        assert!(rows.iter().all(|r| !r.slot.starts_with("lock/own-after-timeout")), "an adoption raised a split row: {rows:?}");
    }
    a.shutdown().await;
    b.shutdown().await;
}

/// Refuse `a`'s next `n` claims on `slot`, unmade: each ballot then ends before its vote, as when a rival is ahead.
fn refuse_claims(a: &GossipAgent, slot: &str, n: u32) -> Arc<std::sync::atomic::AtomicU32> {
    let left = Arc::new(std::sync::atomic::AtomicU32::new(n));
    crate::consensus::TEST_REFUSE_OWN_CLAIMS.pin().insert(a.node_id().to_string(), (slot.to_string(), Arc::clone(&left)));
    left
}

/// **A consistent write that a rival's phase 1 carried through is a write that succeeded** (#877, #882): `Ok`, and the
/// key holds the value. Seen failing first on the engine that did not read the slot: `Superseded`, though the slot held
/// this caller's value and no other had ever been decided.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_consistent_write_a_rival_committed_is_ok() {
    let (a, b, _la, _lb) = linked_pair().await;
    let (ca, value) = (a.consensus(), format!("{}:v", a.node_id()));
    let write = value.clone();
    let (got, _, left) = rival_commits_own_envelope(&a, &b, "consistent/carried", async move { ca.consistent_set("carried", write).await }).await;
    assert!(got.is_ok(), "the slot holds this caller's value and it was told {got:?} ({left} refusals unused)");
    assert_eq!(a.kv().get("carried").as_deref(), Some(value.as_bytes()), "the key the write names");
    a.shutdown().await;
    b.shutdown().await;
}

/// **A proposal whose ballots are spent hears the rival's decision instead of timing out**, and with no time given for
/// it answers at once. `a`'s three claims are refused, so nothing of `a`'s can be decided; `b` then commits its own value.
/// Seen failing first on the unfixed engine: `Timeout`, with the slot decided a moment later.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_spent_proposal_waits_for_the_rivals_decision_as_long_as_it_may() {
    let (a, b, _la, _lb) = linked_pair().await;
    let propose = |slot: &'static str, wait: Duration| {
        let ca = a.consensus();
        async move { ca.cluster_propose(slot, Bytes::from_static(b"a"), ConsensusConfig { rival_wait: wait, ..ConsensusConfig::default() }).await }
    };
    let left = refuse_claims(&a, "spent/now", 3);
    let t = std::time::Instant::now();
    let now = propose("spent/now", Duration::ZERO).await;
    assert!(matches!(now, ConsensusResult::Timeout { .. }), "{now:?}");
    assert!(t.elapsed() < Duration::from_secs(5), "with no time to wait it waited: {:?}", t.elapsed());
    assert_eq!(left.load(std::sync::atomic::Ordering::SeqCst), 0);

    let left = refuse_claims(&a, "spent/wait", 3);
    let waiting = tokio::spawn(propose("spent/wait", Duration::MAX));
    assert!(until(|| left.load(std::sync::atomic::Ordering::SeqCst) == 0, 10_000).await, "a's claims were not all refused");
    assert!(matches!(b.consensus().cluster_propose("spent/wait", Bytes::from_static(b"b"), ConsensusConfig::default()).await, ConsensusResult::Committed { .. }));
    let said = waiting.await.unwrap();
    crate::consensus::TEST_REFUSE_OWN_CLAIMS.pin().remove(&a.node_id().to_string());
    assert!(matches!(said, ConsensusResult::Superseded { .. }), "b decided the slot and a was told {said:?}");
    a.shutdown().await;
    b.shutdown().await;
}

/// **A seat claim whose own attempt a rival committed is not established** (#1125, open): the decision's record names this
/// attempt and carries no votes, so any member that heard the attempt could have written it. The seat stays held until its
/// lease ends, and the claim says why.
#[cfg(all(feature = "gateway", feature = "tls"))]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_seat_claim_whose_own_attempt_a_rival_committed_rests_on_no_record() {
    use crate::agent::fleet_history::{claim_seat, seat_slot, Claim};
    let (a, b, _la, _lb) = linked_pair().await;
    let counter = crate::FleetCounter::new(crate::HistoryScope::FleetConsensus, "c-own", 1, 60_000);
    let slot = seat_slot(&counter.key, "gateway", "actor", 0);
    let (ctx, attempt) = (Arc::clone(&a.task_ctx), format!("{}:attempt", a.node_id()));
    let (claim, _, left) = rival_commits_after(&a, &b, &slot, 3, async move { claim_seat(&ctx, &counter, "gateway", "actor", &attempt).await }).await;
    assert_eq!(left, 0, "the claim's later ballots were not all refused");
    assert!(matches!(&claim, Claim::NotEstablished(why) if why.contains("did not count the votes")), "{claim:?}");
    a.shutdown().await;
    b.shutdown().await;
}

/// **`LockService::lock` tries again after a contended `Timeout`, within its wait; the single tries do not, and a
/// `Timeout` nobody contended is returned at once** (#882). Seen failing first: `lock` surfaced the first `Timeout`.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn lock_tries_again_after_a_contended_timeout_and_try_lock_does_not() {
    let (a, _l) = solo().await;
    let locks = a.consensus().locks();
    let ttl = Duration::from_secs(60);
    let left = refuse_claims(&a, "lock/contended-try", 3);
    let once = locks.try_lock("contended-try", ttl).await;
    assert!(matches!(once, Err(crate::ConsistencyError::Timeout { .. })), "{once:?}");
    assert_eq!(left.load(std::sync::atomic::Ordering::SeqCst), 0);
    refuse_claims(&a, "lock/contended", 3);
    let guard = locks.lock("contended", ttl, Duration::from_secs(20)).await;
    assert!(guard.is_ok(), "one contended try ended the wait: {:?}", guard.err());
    crate::consensus::TEST_REFUSE_OWN_CLAIMS.pin().remove(&a.node_id().to_string());
    drop(guard);
    // This node's own disk refusing is a `Timeout` that is not contention, as a lost quorum is.
    let watch = crate::consensus::OwnClaimWatch::new(&a.task_ctx.own_claim_watch, "nobody/answers", &Bytes::from_static(b"v"));
    let alone = ConsensusConfig { quorum_size: 2, max_ballots: 1, phase1_timeout: Duration::from_millis(200), ..ConsensusConfig::default() };
    assert!(matches!(a.consensus().cluster_propose("nobody/answers", Bytes::from_static(b"v"), alone).await, ConsensusResult::Timeout { .. }));
    assert!(!watch.contended(), "a quorum that did not answer read as contention");
    drop(watch);
    a.shutdown().await;
}

/// **A lock's later try renews what a rival committed for its earlier one.** The tries of one `lock` call carry one
/// value, so an earlier try's envelope, committed after that try gave up, is this acquire's own lock and not a stranger's.
/// The control is a new acquire, with a value of its own: `Superseded` for the whole lease.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_later_try_of_one_lock_call_takes_what_an_earlier_try_was_decided_for() {
    let (a, _l) = solo().await;
    let c = a.consensus();
    let (mut acquiring, ttl) = (c.acquiring("late"), Duration::from_secs(60));
    let term = Term::Lease { ms: 60_000, expires_at_ms: wall() + 60_000 };
    let earlier = Envelope::new("lock/late", acquiring.value().clone(), term, 1, a.node_id().clone(), a.task_ctx.hlc.tick());
    deliver(&a, &ConsensusMsg::CommitTerm { slot: Arc::from("lock/late"), ballot: 9, envelope: earlier.encode() }, "probe/late").await;
    let stranger = c.distributed_lock("late", ttl).await;
    assert!(matches!(stranger, Err(crate::ConsistencyError::Superseded)), "{stranger:?}");
    let guard = c.acquire(&mut acquiring, ttl, Duration::ZERO).await.map_err(|r| r.error).expect("its own lock");
    acquiring.granted();
    assert!(guard.token > earlier.token, "renewed under a token of its own");
    drop(guard);
    a.shutdown().await;
}

/// **A policy is put in force by votes this node counted, and by no record** (#1127, open). `b` carries `a`'s policy through
/// after `a` was told `Timeout`; `a`, calling again, is told `AlreadyDecided`, and applies nothing. Nor does an old policy
/// called again replace a newer one: that failed first, on the engine that applied it for the record.
#[cfg(feature = "compliance")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_policy_is_applied_only_for_votes_counted_here() {
    let (a, b, _la, _lb) = linked_pair().await;
    let read = |key: &str| a.kv().get(key).map(|v| String::from_utf8_lossy(&v).to_string());
    let hold = crate::consensus::hold_proposals(b.node_id(), "capauthz/late/policy");
    let brief = ConsensusConfig { max_ballots: 1, phase1_timeout: Duration::from_secs(2), ..ConsensusConfig::default() };
    let roles = || vec!["operator".to_string()];
    let first = a.set_capability_authz_via_consensus("late", "policy", roles(), brief).await;
    assert!(matches!(first, ConsensusResult::Timeout { .. }), "{first:?}");
    assert!(hold.reached() >= 1, "b never held it");
    let carried = b.consensus().exclusive_propose("capauthz/late/policy", Bytes::from_static(b"b's own"), ConsensusConfig::default()).await;
    assert!(matches!(carried, ConsensusResult::Superseded { .. }), "b did not carry a's policy: {carried:?}");
    drop(hold);
    assert!(until(|| matches!(top(&a, "capauthz/late/policy"), SlotView::Top(_)), 10_000).await);
    let again = a.set_capability_authz_via_consensus("late", "policy", roles(), ConsensusConfig::default()).await;
    assert!(matches!(again, ConsensusResult::AlreadyDecided { .. }), "{again:?}");
    assert_eq!(read("sys/capauthz/late/policy"), None, "a policy in force for a record that carries no votes");

    let decided = a.set_capability_authz_via_consensus("n", "p", vec!["old".into()], ConsensusConfig::default()).await;
    assert!(matches!(decided, ConsensusResult::Committed { .. }), "{decided:?}");
    assert!(read("sys/capauthz/n/p").unwrap().contains("old"), "the control: votes counted here put it in force");
    a.set_capability_authz("n", "p", vec!["new".into()]);
    let again = a.set_capability_authz_via_consensus("n", "p", vec!["old".into()], ConsensusConfig::default()).await;
    assert!(matches!(again, ConsensusResult::AlreadyDecided { .. }), "{again:?}");
    assert!(read("sys/capauthz/n/p").unwrap().contains("new"), "OVERWRITTEN: an old policy called again replaced a newer one");
    a.shutdown().await;
    b.shutdown().await;
}

/// **A guard never outlives the lease that was decided.** The tries of one `lock` call carry one value, so a later try's
/// phase 1 can adopt the first one's undecided envelope and commit it, with the first one's window. `b` accepts `a`'s first
/// envelope and its votes are lost; `a` then loses two ballots and tries again. Seen failing first: the deadline counted
/// from the later try, 11.4 s past the lease's end, and `b` took the lock while `a`'s guard was good.
#[cfg(feature = "test-frame-filter")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_later_trys_guard_never_outlives_the_lease_that_was_decided() {
    use std::sync::atomic::Ordering::SeqCst;
    let (a, b, _la, _lb) = linked_pair().await;
    let ttl = Duration::from_secs(18);
    for (name, wait) in [("no-time-to-renew", Duration::ZERO), ("renewed", Duration::from_secs(60))] {
        let slot = format!("lock/{name}");
        let (bctx, held) = (Arc::clone(&b.task_ctx), slot.clone());
        a.task_ctx.kv_state.frame_filter.pin().insert(77, Arc::new(move |v: &crate::store::FrameView<'_>|
            matches!(v, crate::store::FrameView::Signal { kind, .. } if *kind == crate::consensus::consensus_kind::VOTE)
                && bctx.consensus_accepted.pin().get(held.as_str()).is_some_and(|s| s.accepted.is_some() && s.promised == s.accepted.as_ref().unwrap().0)));
        let c = a.consensus();
        // `lock` with a wait of its own; without one, the two tries by hand, which leave no time to renew.
        let task = tokio::spawn(async move {
            if !wait.is_zero() { return c.locks().lock(name, ttl, wait).await; }
            let mut acquiring = c.acquiring(name);
            let first = c.acquire(&mut acquiring, ttl, Duration::ZERO).await;
            assert!(first.is_err(), "the first try was decided: nothing is tested");
            let guard = c.acquire(&mut acquiring, ttl, Duration::ZERO).await.map_err(|r| r.error)?;
            acquiring.granted();
            Ok(guard)
        });
        assert!(until(|| b.task_ctx.consensus_accepted.pin().get(slot.as_str()).is_some_and(|s| s.accepted.is_some()), 10_000).await, "b accepted");
        let left = refuse_claims(&a, &slot, 2);
        assert!(until(|| left.load(SeqCst) == 0, 30_000).await, "refused");
        crate::consensus::TEST_REFUSE_OWN_CLAIMS.pin().remove(&a.node_id().to_string());
        a.task_ctx.kv_state.frame_filter.pin().remove(&77);
        let guard = task.await.unwrap().expect("acquired");
        let left = guard.deadline().saturating_duration_since(std::time::Instant::now());
        let over = (wall() + left.as_millis() as u64) as i64 - guard.expires_at_ms().unwrap() as i64;
        assert!(over <= 100, "{name}: TWO HOLDERS: the guard is good for {over} ms after its lease ends");
        if wait.is_zero() {
            assert!(left < ttl * 2 / 3, "{name}: the second try decided an envelope of its own, so nothing is tested: {left:?}");
        } else {
            assert!(left > ttl / 2, "{name}: {left:?} is left of {ttl:?}, and there was time to renew it");
            assert!(matches!(top(&a, &slot), SlotView::Top(t) if !t.ended && t.env.token == guard.token), "the renewed lease was released with the guard it replaced");
        }
        drop(guard);
        assert!(matches!(top(&a, &slot), SlotView::Top(t) if t.ended), "{name}: not released");
    }
    a.shutdown().await;
    b.shutdown().await;
}

/// **A leader whose renewal was not decided is told so**, by the library and by the gateway's route's engine call: its own
/// earlier term still stands, and is no answer. Seen failing first: `Ok`, with itself as the leader, also when the other
/// member had not answered at all.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_leader_whose_renewal_was_not_decided_is_told() {
    let (a, b, _la, _lb) = linked_pair().await;
    for n in [&a, &b] { n.mesh().join_group("g"); }
    assert!(until(|| [&a, &b].iter().all(|n| n.mesh().group_members("g").len() == 2), 10_000).await, "the roster");
    let term = crate::LeaderTerm::Lease(Duration::from_secs(60));
    let first = a.consensus().elect_leader_with("g", term).await.expect("elected");
    assert_eq!(first.leader, *a.node_id());
    let left = refuse_claims(&a, "leader/g", 3);
    let again = a.consensus().elect_leader_with("g", term).await;
    crate::consensus::TEST_REFUSE_OWN_CLAIMS.pin().remove(&a.node_id().to_string());
    assert_eq!(left.load(std::sync::atomic::Ordering::SeqCst), 0, "not refused: nothing is tested");
    assert!(matches!(again, Err(crate::ConsistencyError::Timeout { .. })), "CONTENDED: its lease was not extended and it was told {again:?}");
    let _hold = crate::consensus::hold_proposals(b.node_id(), "leader/g");
    let cut_off = ConsensusConfig { committed_lease_secs: Some(60), max_ballots: 1, phase1_timeout: Duration::from_secs(1), ..ConsensusConfig::default() };
    let said = a.consensus().group_propose("g", "leader/g", Bytes::from(a.node_id().to_string()), cut_off).await;
    assert!(matches!(said, ConsensusResult::Timeout { .. }), "CUT OFF: {said:?}");
    // The control: nothing in the way, it renews.
    drop(_hold);
    let renewed = a.consensus().elect_leader_with("g", term).await.expect("renewed");
    assert!(renewed.basis == crate::LeadershipBasis::Decided && renewed.epoch > first.epoch, "{renewed:?}");
    a.shutdown().await;
    b.shutdown().await;
}

/// **An election that another member won names the winner, though the decision's record is still on its way**: `b` is
/// elected, and `a` hears of it from `b`'s acceptor alone. By the library and by the gateway's route. Seen failing first:
/// `Superseded` at once, and so on 2.46; now and then in elections by five members together on a loaded machine.
#[cfg(all(feature = "test-frame-filter", feature = "gateway"))]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_election_waits_for_the_winners_record() {
    let http = port();
    let first = std::sync::atomic::AtomicBool::new(true);
    let (a, b) = crate::test_util::linked_pair(|c| {
        if first.swap(false, std::sync::atomic::Ordering::SeqCst) { c.http_port = Some(http); }
    }).await;
    let _la = a.consensus().start_consensus_listener(ConsensusConfig::default());
    let _lb = b.consensus().start_consensus_listener(ConsensusConfig::default());
    let client = reqwest::Client::new();
    for group in ["late-lib", "late-http"] {
        for n in [&a, &b] { n.mesh().join_group(group); }
        assert!(until(|| [&a, &b].iter().all(|n| n.mesh().group_members(group).len() == 2), 10_000).await, "the roster");
        let slot = format!("leader/{group}");
        a.task_ctx.kv_state.frame_filter.pin().insert(5, Arc::new(|v: &crate::store::FrameView<'_>| match v {
            crate::store::FrameView::Kv { key, .. } => key.starts_with("consensus/"),
            crate::store::FrameView::Signal { kind, .. } => *kind == consensus_kind::COMMIT,
        }));
        let won = b.consensus().elect_leader_receipt(group).await.expect("b is elected");
        assert_eq!(won.leader, *b.node_id());
        assert!(!matches!(top(&a, &slot), SlotView::Top(_)), "a holds the record: nothing is tested");
        let said = async {
            if group == "late-lib" { return a.consensus().elect_leader(group).await.map(|l| l.to_string()).map_err(|e| format!("{e:?}")); }
            let said: serde_json::Value = client.post(format!("http://127.0.0.1:{http}/gateway/overlay/elect"))
                .json(&serde_json::json!({"group": group})).send().await.unwrap().json().await.unwrap();
            said["leader"].as_str().map(str::to_string).ok_or(said.to_string())
        };
        let arrives = async {
            tokio::time::sleep(Duration::from_millis(300)).await;
            a.task_ctx.kv_state.frame_filter.pin().remove(&5);
            let commit = ConsensusMsg::CommitTerm { slot: Arc::from(slot.as_str()), ballot: decided(&b, &slot), envelope: top_env(&b, &slot).encode() };
            deliver(&a, &commit, &format!("probe/{group}")).await;
        };
        let (said, ()) = tokio::join!(said, arrives);
        assert_eq!(said, Ok(b.node_id().to_string()), "{group}: told that another won, and not who");
    }
    a.shutdown().await;
    b.shutdown().await;
}

/// **What reaches a member before the winner's record is not taken for it** (#1201's review): the committed key alone, which was
/// read as a permanent leadership; and an earlier leader's record whose lease still runs, which was returned as the winner. `b`
/// is elected and `a` has heard of it from `b`'s acceptor; both come 200 ms before `b`'s record. By the library and by the gateway's route. Seen failing first, each.
#[cfg(all(feature = "test-frame-filter", feature = "gateway"))]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn what_comes_before_the_winners_record_is_not_taken_for_it() {
    let http = port();
    let is_a = std::sync::atomic::AtomicBool::new(true);
    let (a, b) = crate::test_util::linked_pair(|c| {
        if is_a.swap(false, std::sync::atomic::Ordering::SeqCst) { c.http_port = Some(http); }
    }).await;
    let _la = a.consensus().start_consensus_listener(ConsensusConfig::default());
    let _lb = b.consensus().start_consensus_listener(ConsensusConfig::default());
    let client = reqwest::Client::new();
    for (first, by_route) in [("committed-key", false), ("earlier-leader", false), ("committed-key", true), ("earlier-leader", true)] {
        let group = format!("{first}-{by_route}");
        for n in [&a, &b] { n.mesh().join_group(group.as_str()); }
        assert!(until(|| [&a, &b].iter().all(|n| n.mesh().group_members(&group).len() == 2), 10_000).await, "the roster");
        let slot = format!("leader/{group}");
        a.task_ctx.kv_state.frame_filter.pin().insert(5, Arc::new(|v: &crate::store::FrameView<'_>| match v {
            crate::store::FrameView::Kv { key, .. } => key.starts_with("consensus/"),
            crate::store::FrameView::Signal { kind, .. } => *kind == consensus_kind::COMMIT,
        }));
        let won = b.consensus().elect_leader_receipt(&group).await.expect("b is elected");
        let gone = NodeId::new("127.0.0.1", 9).unwrap();
        let term = Term::Lease { ms: 30_000, expires_at_ms: wall() + 20_000 };
        let earlier = Envelope::new(&slot, Bytes::from(gone.to_string()), term, 0, gone, 5);
        // Read before the plant, which gossips to `b` too and can be at the ballot `b` was decided at.
        let (ballot, winners) = (decided(&b, &slot) + 6, top_env(&b, &slot).encode());
        let arrives = async {
            tokio::time::sleep(Duration::from_millis(200)).await;
            if first == "committed-key" {
                let _ = a.kv().set(format!("consensus/committed/{slot}"), Bytes::from(b.node_id().to_string()));
            } else {
                let _ = a.kv().set(life::sentinel_key(&slot), Bytes::from_static(&life::SENTINEL));
                let _ = a.kv().set(life::record_key(&slot, 1), earlier.stored().0);
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
            a.task_ctx.kv_state.frame_filter.pin().remove(&5);
            deliver(&a, &ConsensusMsg::CommitTerm { slot: Arc::from(slot.as_str()), ballot, envelope: winners }, &format!("probe/{group}")).await;
        };
        let said = async {
            if !by_route {
                let l = a.consensus().elect_leader_receipt(&group).await.map_err(|e| format!("{e:?}"))?;
                return Ok((l.leader.to_string(), l.epoch.to_string(), l.expires_at_ms));
            }
            let said: serde_json::Value = client.post(format!("http://127.0.0.1:{http}/gateway/overlay/elect"))
                .json(&serde_json::json!({"group": group})).send().await.unwrap().json().await.unwrap();
            if said["ok"] != true { return Err(said.to_string()); }
            Ok((said["leader"].as_str().unwrap().into(), said["epoch"].as_str().unwrap().into(), said["expires_at_ms"].as_u64()))
        };
        let (said, ()) = tokio::join!(said, arrives);
        assert_eq!(said, Ok((won.leader.to_string(), won.epoch.to_string(), won.expires_at_ms)), "{group}: taken for the winner's record");
    }
    a.shutdown().await;
    b.shutdown().await;
}

/// **An acquire that ends without a guard releases what it was decided**, whether it gave up or its caller went away. Its
/// first try's envelope is decided after that try; it cannot renew it. Seen failing first: `Superseded`, by its own lock,
/// which nobody then held for the whole lease.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_acquire_that_gives_up_or_is_dropped_releases_its_own_lock() {
    let (a, _l) = solo().await;
    let c = a.consensus();
    let ttl = Duration::from_secs(60);
    for name in ["gave-up", "dropped"] {
        let slot = format!("lock/{name}");
        let mut acquiring = c.acquiring(name);
        let term = Term::Lease { ms: 60_000, expires_at_ms: wall() + 60_000 };
        let earlier = Envelope::new(&slot, acquiring.value().clone(), term, 1, a.node_id().clone(), a.task_ctx.hlc.tick());
        deliver(&a, &ConsensusMsg::CommitTerm { slot: Arc::from(slot.as_str()), ballot: 9, envelope: earlier.encode() }, &format!("probe/{name}")).await;
        if name == "gave-up" {
            refuse_claims(&a, &slot, 3);
            let last = c.acquire(&mut acquiring, ttl, Duration::ZERO).await.map_err(|r| (r.error, r.contended));
            crate::consensus::TEST_REFUSE_OWN_CLAIMS.pin().remove(&a.node_id().to_string());
            assert!(matches!(last, Err((crate::ConsistencyError::Timeout { .. }, true))), "a renewal that was not decided: {last:?}");
        }
        assert!(matches!(top(&a, &slot), SlotView::Top(t) if !t.ended), "decided for this acquire");
        drop(acquiring);
        assert!(matches!(top(&a, &slot), SlotView::Top(t) if t.ended), "{name}: HELD BY NOBODY for the whole lease");
    }
    // The control: another acquire's lock is not released.
    let held = c.distributed_lock("held", ttl).await.expect("acquired");
    drop(c.acquiring("held"));
    assert!(matches!(top(&a, "lock/held"), SlotView::Top(t) if !t.ended && t.env.token == held.token), "released another's lock");
    a.shutdown().await;
}

/// **#1116's negative: an earlier acquire's lease from this same node is not this acquire's.** A live decision whose
/// proposer is this node but whose value carries another nonce is a lock held by that earlier guard; a second acquire
/// is `Superseded` and the earlier guard still holds it.
///
/// Seen failing with the door's check planted as "the proposer is this node" alone (guard issued for the top's
/// value): the second acquire was handed a guard of the first's decision.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_earlier_acquires_lease_from_this_node_is_not_this_acquires() {
    let (a, _l) = solo().await;
    let first = a.consensus().distributed_lock("own-stale", Duration::from_secs(60)).await.expect("the first acquire");
    let held = top_env(&a, "lock/own-stale");
    assert_eq!(held.proposer, *a.node_id());
    let second = a.consensus().distributed_lock("own-stale", Duration::from_secs(60)).await;
    assert!(matches!(second, Err(crate::ConsistencyError::Superseded)), "a second acquire took the first's lease: {second:?}");
    assert!(matches!(top(&a, "lock/own-stale"), SlotView::Top(t) if !t.ended && t.env == held), "the first guard's decision moved");
    assert!(!first.is_expired());
    drop(first);
    a.shutdown().await;
}

/// **#1116 review round 1, M1: a forged record is not a grant without this node's own acceptance.** A member that heard
/// this node's proposal holds its `{holder}:{nonce}` value (it travels inline), and `consensus/life/` records are
/// unsigned: it can plant a live record naming this node and that value above the legitimate winner's. The refusal
/// path grants only when this node's own acceptor accepted this acquire's envelope and the record carries that
/// envelope's token. Here nothing was accepted locally (`own_token` is `None`), and a record with the value but another
/// token is refused too.
///
/// Seen failing first (2026-12-22) on #1123's first head, whose refusal path read the slot alone: the forged record
/// was granted (`Some(Ok(LockGuard { .. }))`).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_forged_record_of_this_acquires_value_is_not_a_grant_without_its_own_acceptance() {
    let (a, _l) = solo().await;
    let slot = "lock/forged-own";
    let value = Bytes::from(format!("{}:00000000deadbeef", a.node_id()).into_bytes());
    let term = Term::Lease { ms: 60_000, expires_at_ms: wall() + 60_000 };
    let forged = Envelope::new(slot, value.clone(), term, 9, a.node_id().clone(), 4242);
    deliver(&a, &ConsensusMsg::CommitTerm { slot: Arc::from(slot), ballot: 9, envelope: forged.encode() }, "probe/forged-own").await;
    assert!(matches!(top(&a, slot), SlotView::Top(t) if !t.ended && t.env == forged), "the forged record is the live top");
    let started = mycelium_core::sim_seam::mono_instant();
    let ttl = Duration::from_secs(60);
    // Its drop would release the forged decision, which names this acquire's value: another concern than the grant's.
    let acquiring = || { let mut one = a.consensus().acquiring_of("forged-own", value.clone()); one.granted(); one };
    let granted = acquiring().guard_after_refusal(None, started, ttl).await;
    assert!(granted.is_none(), "a forged record was granted with no local acceptance: {granted:?}");
    // With a local acceptance of another envelope of the same value (another token), the record is not this acquire's.
    let granted = acquiring().guard_after_refusal(Some(4243), started, ttl).await;
    assert!(granted.is_none(), "a record whose token is not this node's own acceptance was granted: {granted:?}");
    a.shutdown().await;
}

/// **The own-claim watch is filled only by this node's own claim, for the value a door registered** (#1116, M1):
/// a committed acquire's watch holds its envelope's token; an unregistered proposal creates no entry; the entry is gone
/// once the watch drops.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_own_claim_watch_holds_this_nodes_own_claim_and_nothing_else() {
    let (a, _l) = solo().await;
    let leased = ConsensusConfig { committed_lease_secs: Some(60), ..ConsensusConfig::default() };
    let value = Bytes::from(format!("{}:0000000000000001", a.node_id()).into_bytes());
    {
        let watch = crate::consensus::OwnClaimWatch::new(&a.task_ctx.own_claim_watch, "lock/watched", &value);
        assert_eq!(watch.claimed_token(), None);
        assert!(matches!(a.consensus().exclusive_propose("lock/watched", value.clone(), leased.clone()).await, ConsensusResult::Committed { .. }));
        assert_eq!(watch.claimed_token(), Some(top_env(&a, "lock/watched").token), "the watch holds the claimed envelope's token");
    }
    assert!(a.task_ctx.own_claim_watch.pin().is_empty(), "a dropped watch left its entry");
    assert!(matches!(a.consensus().exclusive_propose("lock/unwatched", value, leased).await, ConsensusResult::Committed { .. }));
    assert!(a.task_ctx.own_claim_watch.pin().is_empty(), "an unwatched proposal created an entry");
    a.shutdown().await;
}
