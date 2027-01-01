//! The end of the lease that was **decided** (#1201): on `Leadership`, in the elect route's answer, and as the moment a log
//! group's consumer stops. A decision can be older than the call that hears of it, so none of the three counts from its call.

use super::remainder_tests::{gateway_agent, put_log};
use crate::consensus::{lease_deadline, ConsensusConfig};
use crate::consensus_life::{Envelope, Term};
use crate::{GossipAgent, LeaderTerm, LeadershipBasis};
use bytes::Bytes;
use std::sync::Arc;
use std::time::{Duration, Instant};

fn wall() -> u64 { mycelium_core::sim_seam::wall_now_ms() }

/// This node's acceptor holds what an earlier call of its own proposed for `slot` and nobody decided: a lease of 30 s with
/// `left_ms` of it left. The next call's phase 1 must carry it.
fn an_earlier_call_proposed(a: &GossipAgent, slot: &str, left_ms: u64) -> Envelope {
    let me = a.node_id();
    let term = Term::Lease { ms: 30_000, expires_at_ms: wall() + left_ms };
    let earlier = Envelope::new(slot, Bytes::from(me.to_string()), term, 1, me.clone(), a.task_ctx.hlc.tick());
    assert!(crate::consensus::claim_envelope(&a.task_ctx.consensus_accepted, &Arc::from(slot), 1, &earlier.encode(), me.id_hash(), 0));
    earlier
}

/// **A leader sees the end of the lease that was decided, not of the one it asked for.** Seen failing first with the deadline
/// counted from the call: 20 s past the end every other node reads.
#[tokio::test]
async fn a_leadership_ends_with_the_lease_that_was_decided() {
    let (a, base, client) = gateway_agent().await;
    let _l = a.consensus().start_consensus_listener(ConsensusConfig::default());
    for g in ["lib", "http", "own", "perm"] { a.mesh().join_group(g); }

    let earlier = an_earlier_call_proposed(&a, "leader/lib", 10_000);
    let l = a.consensus().elect_leader_with("lib", LeaderTerm::Lease(Duration::from_secs(30))).await.expect("elected");
    assert_eq!((&l.leader, l.epoch, l.basis), (a.node_id(), earlier.token, LeadershipBasis::Decided), "the earlier call's envelope was not carried: nothing is tested");
    assert_eq!(l.expires_at_ms, earlier.expires_at_ms());
    let left = l.deadline.expect("a lease").saturating_duration_since(Instant::now());
    assert!(left <= Duration::from_millis(10_000), "PAST ITS LEASE: it may lead for {left:?} of a lease with 10 s left when it called");
    assert!(left > Duration::from_secs(5) && !l.is_over(), "{left:?}");

    // The route, which counts from when it was asked.
    let earlier = an_earlier_call_proposed(&a, "leader/http", 10_000);
    let elect = |body: serde_json::Value| client.post(format!("{base}/gateway/overlay/elect")).json(&body).send();
    let sent = Instant::now();
    let said: serde_json::Value = elect(serde_json::json!({"group": "http", "ttl_secs": 30})).await.unwrap().json().await.unwrap();
    assert_eq!(said["epoch"], earlier.token.to_string(), "{said}");
    assert_eq!((said["basis"].as_str(), said["expires_at_ms"].as_u64()), (Some("decided"), earlier.expires_at_ms()), "{said}");
    let ends = sent + Duration::from_millis(said["lease_ends_in_ms"].as_u64().expect("a lease"));
    let by_wall = Instant::now() + Duration::from_millis(earlier.expires_at_ms().unwrap() - wall());
    assert!(ends <= by_wall + Duration::from_millis(5), "PAST ITS LEASE by {:?}: {said}", ends - by_wall);
    assert!(ends > sent + Duration::from_secs(9), "counted from the answer and not from the request: {said}");

    // The controls: a lease of its own, and none.
    let began = Instant::now();
    let own = a.consensus().elect_leader_with("own", LeaderTerm::Lease(Duration::from_secs(30))).await.expect("elected");
    let ends = own.deadline.expect("a lease");
    assert!(ends <= began + Duration::from_millis(30_010) && ends > began + Duration::from_secs(25), "{:?}", ends - began);
    let perm: serde_json::Value = elect(serde_json::json!({"group": "perm", "permanent": true})).await.unwrap().json().await.unwrap();
    assert!(perm["ok"] == true && perm["lease_ends_in_ms"].is_null() && perm.get("lease_ends_in_ms").is_some(), "{perm}");
    a.shutdown().await;
}

/// **The one rule**: the record's end, no later than the term from the call's start. A term or a record that never ends is an
/// end this node can compute: seen failing first for the term, `overflow when adding duration to instant`.
#[test]
fn a_lease_deadline_is_the_earlier_of_its_two_ends() {
    let (now, s) = (Instant::now(), Duration::from_secs);
    let near = |got: Option<Instant>, want: Duration| {
        let left = got.expect("a lease").saturating_duration_since(now);
        assert!(left <= want + s(1) && left + s(1) >= want, "{left:?}, not {want:?}");
    };
    near(lease_deadline(None, Some(wall() + 10_000)), s(10));
    near(lease_deadline(Some((now, s(30))), Some(wall() + 10_000)), s(10));
    near(lease_deadline(Some((now, s(4))), Some(wall() + 10_000)), s(4));
    near(lease_deadline(Some((now, s(30))), Some(wall() - 1)), s(0));
    assert_eq!(lease_deadline(Some((now, s(30))), None), None, "permanent");
    assert!(lease_deadline(None, Some(u64::MAX)).unwrap() > now + s(3_600));
    near(lease_deadline(Some((now, Duration::MAX)), Some(wall() + 10_000)), s(10));
}

/// **A log group's consumer stops when its lease ends**, though its renewal is still running and wins the claim again: by then
/// another consumer may have had it and moved the position. The other member holds the renewal's proposal until the lease,
/// 6 s, has lapsed, and then votes for it. Seen failing first: the task went on, from the position it held in memory.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_log_group_consumer_stops_at_the_end_of_its_lease() {
    let (a, b) = crate::test_util::linked_pair(|_| {}).await;
    let _la = a.consensus().start_consensus_listener(ConsensusConfig::default());
    let _lb = b.consensus().start_consensus_listener(ConsensusConfig::default());
    let slot = "clog/le.s/g/claim";
    put_log(&a, "le.s", 0x100, "10.0.0.1:1", "first");
    let active = Arc::new(std::sync::atomic::AtomicBool::new(true));
    let (mut rx, task) = super::log_group_task(Arc::clone(&a.task_ctx), "le.s".into(), "g".into(), super::log_consumer(&a.task_ctx), Arc::clone(&active), 8, Duration::from_secs(6));
    let row = tokio::time::timeout(Duration::from_secs(20), rx.recv()).await.expect("the claim is won").expect("a row");
    assert_eq!(row.1.hlc, 0x100);
    let hold = crate::consensus::hold_proposals(b.node_id(), slot);
    let give_up = Instant::now() + Duration::from_secs(20);
    while crate::consensus::live_decision(&a.task_ctx.kv_state, slot).is_some() {
        assert!(Instant::now() < give_up, "the lease never lapsed: nothing is tested");
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    assert!(hold.reached() >= 1, "no renewal was under way when the lease lapsed: nothing is tested");
    drop(hold);
    put_log(&a, "le.s", 0x200, "10.0.0.1:1", "after the lease");
    let ended = tokio::time::timeout(Duration::from_secs(4), task).await.is_ok();
    let after = rx.try_recv().ok().map(|(_, row)| row.hlc);
    assert!(ended && after.is_none(), "OUTLIVED ITS LEASE: ended {ended}, and it queued {after:x?}");
    assert!(!active.load(std::sync::atomic::Ordering::Acquire), "what is queued would still be handed on");
    a.shutdown().await;
    b.shutdown().await;
}

/// **A group has one active consumer, on one node or on two**, and the second takes over when the first goes, from the position
/// the first left. Each of six entries is handed on once. Seen failing first on one node: the claim's value was the node's,
/// so both held it, and both were served.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_second_consumer_of_a_group_waits_and_takes_over() {
    use tokio_stream::StreamExt as _;
    let (a, b) = crate::test_util::linked_pair(|_| {}).await;
    let _la = a.consensus().start_consensus_listener(ConsensusConfig::default());
    let _lb = b.consensus().start_consensus_listener(ConsensusConfig::default());
    for (stream, second_node) in [("two.one-node", &a), ("two.two-nodes", &b)] {
        let mk = |n: &GossipAgent| Box::pin(super::log_group_events(Arc::clone(&n.task_ctx), stream.into(), "g".into()));
        let within = Duration::from_secs(15);
        let mut first = mk(&a);
        for i in 0..3 { put_log(&a, stream, 0x100 + i, "10.0.0.1:1", "x"); }
        let mut got = Vec::new();
        for _ in 0..3 { got.push(tokio::time::timeout(within, first.next()).await.expect("the first is served").expect("open")["hlc"].as_u64().unwrap()); }
        let mut second = mk(second_node);
        // Both are open when the fourth entry comes: a second consumer that held the claim too would be served it as well.
        assert!(tokio::time::timeout(Duration::from_secs(3), second.next()).await.is_err(), "{stream}: TWO ACTIVE before the fourth entry");
        put_log(&a, stream, 0x103, "10.0.0.1:1", "x");
        got.push(tokio::time::timeout(within, first.next()).await.expect("the first is served").expect("open")["hlc"].as_u64().unwrap());
        assert!(tokio::time::timeout(Duration::from_secs(3), second.next()).await.is_err(), "{stream}: TWO ACTIVE: both consumers were served the fourth entry");
        // The position the first recorded has to be at the second's node before it takes over.
        let at = format!("clog/{stream}/g/cursor");
        let end = Instant::now() + within;
        while second_node.kv().get(at.as_str()) != a.kv().get(at.as_str()) { assert!(Instant::now() < end, "the cursor's gossip"); tokio::time::sleep(Duration::from_millis(25)).await; }
        drop(first);
        for i in 4..6 { put_log(&a, stream, 0x100 + i, "10.0.0.1:1", "x"); }
        for _ in 0..2 { got.push(tokio::time::timeout(within, second.next()).await.expect("the second took over before the lease ran out").expect("open")["hlc"].as_u64().unwrap()); }
        assert_eq!(got, [0x100, 0x101, 0x102, 0x103, 0x104, 0x105], "{stream}: each entry once, in order");
    }
    a.shutdown().await;
    b.shutdown().await;
}

/// **A node that shuts down releases its consumers' claims**: the next consumer, at another node, takes over well before the lease
/// of 30 s runs out.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_shutdown_releases_a_groups_claim() {
    use tokio_stream::StreamExt as _;
    let (a, b) = crate::test_util::linked_pair(|_| {}).await;
    let _la = a.consensus().start_consensus_listener(ConsensusConfig::default());
    let _lb = b.consensus().start_consensus_listener(ConsensusConfig::default());
    let mk = |n: &GossipAgent| Box::pin(super::log_group_events(Arc::clone(&n.task_ctx), "down.s".into(), "g".into()));
    let within = Duration::from_secs(15);
    let mut first = mk(&a);
    put_log(&b, "down.s", 0x100, "10.0.0.1:1", "x");
    assert_eq!(tokio::time::timeout(within, first.next()).await.expect("served").expect("open")["hlc"], 0x100);
    let mut second = mk(&b);
    assert!(tokio::time::timeout(Duration::from_secs(2), second.next()).await.is_err(), "two active");
    a.shutdown().await;
    assert!(tokio::time::timeout(within, first.next()).await.expect("the stream ends").is_none());
    let claim = "clog/down.s/g/claim";
    let end = Instant::now() + within;
    while crate::consensus::live_decision(&b.task_ctx.kv_state, claim).is_some_and(|d| d.value.starts_with(format!("{}:", a.node_id()).as_bytes())) {
        assert!(Instant::now() < end, "the claim outlived its node's shutdown");
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    b.shutdown().await;
}

/// **A node that leaves does not take its claims up again**: with the shutdown's release done, the consumers that wait at the same
/// node stay without. Seen failing first: one of them held the claim within a second.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_leaving_node_takes_no_claim_up_again() {
    use tokio_stream::StreamExt as _;
    let (a, b) = crate::test_util::linked_pair(|_| {}).await;
    let _la = a.consensus().start_consensus_listener(ConsensusConfig::default());
    let _lb = b.consensus().start_consensus_listener(ConsensusConfig::default());
    let mk = || Box::pin(super::log_group_events(Arc::clone(&a.task_ctx), "leave.s".into(), "g".into()));
    let mut first = mk();
    put_log(&a, "leave.s", 0x100, "10.0.0.1:1", "x");
    assert_eq!(tokio::time::timeout(Duration::from_secs(15), first.next()).await.expect("served").expect("open")["hlc"], 0x100);
    let _waiting: Vec<_> = (0..4).map(|_| mk()).collect();
    a.task_ctx.soft_state_gate.close();
    super::leave_log_groups(&a.task_ctx, Duration::from_secs(5)).await;
    let end = Instant::now() + Duration::from_secs(4);
    while Instant::now() < end {
        assert!(crate::consensus::live_decision(&a.task_ctx.kv_state, "clog/leave.s/g/claim").is_none(), "taken up again");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    a.shutdown().await;
    b.shutdown().await;
}

/// **A claim that is being decided when its node leaves is released too.** The listeners are held on the claim's proposal, the node begins
/// to leave, and the claim is decided 300 ms later; and a renewal, the same way. Seen failing first for the claim: the release was
/// done, and it committed after it. A renewal is of its claim's lineage, so the release that names the lineage ended it before too.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_claim_under_way_when_its_node_leaves_is_released() {
    use tokio_stream::StreamExt as _;
    for renewal in [false, true] {
        let (a, b) = crate::test_util::linked_pair(|_| {}).await;
        let _la = a.consensus().start_consensus_listener(ConsensusConfig::default());
        let _lb = b.consensus().start_consensus_listener(ConsensusConfig::default());
        let slot = "clog/way.s/g/claim";
        put_log(&a, "way.s", 0x100, "10.0.0.1:1", "x");
        let hold = || [crate::consensus::hold_proposals(a.node_id(), slot), crate::consensus::hold_proposals(b.node_id(), slot)];
        let early = (!renewal).then(hold);
        let active = Arc::new(std::sync::atomic::AtomicBool::new(true));
        let (rx, task) = super::log_group_task(Arc::clone(&a.task_ctx), "way.s".into(), "g".into(), super::log_consumer(&a.task_ctx), active, 8, Duration::from_secs(9));
        let mut rows = tokio_stream::wrappers::ReceiverStream::new(rx);
        if renewal { assert!(tokio::time::timeout(Duration::from_secs(20), rows.next()).await.expect("the claim is won").is_some()); }
        let held = early.unwrap_or_else(hold);
        let give_up = Instant::now() + Duration::from_secs(20);
        while held.iter().all(|h| h.reached() == 0) {
            assert!(Instant::now() < give_up, "no proposal was under way: nothing is tested");
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        a.task_ctx.soft_state_gate.close();
        let decided_late = async {
            tokio::time::sleep(Duration::from_millis(300)).await;
            drop(held);
        };
        tokio::join!(super::leave_log_groups(&a.task_ctx, Duration::from_secs(5)), decided_late);
        // From here the shutdown flushes and stops the writers, so nothing may stand at this node, not for a moment: what is given back
        // later does not get out. The other node hears of it by gossip.
        let until = Instant::now() + Duration::from_secs(3);
        while Instant::now() < until {
            let stands = |n: &GossipAgent| crate::consensus::live_decision(&n.task_ctx.kv_state, slot).is_some();
            assert!(!stands(&a), "renewal {renewal}: LEFT BEHIND: a claim stands after its node gave its claims back");
            assert!(!stands(&b) || Instant::now() < until - Duration::from_secs(1), "renewal {renewal}: the claim stands at the other node");
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        assert!(task.is_finished(), "the consumer goes on");
        a.shutdown().await;
        b.shutdown().await;
    }
}

/// **A claim carried through for a consumer that has ended is released by the shutdown's last look**, whether another consumer waits at the
/// node or none does. Seen failing first: with none nothing was looked at, and the claim stood for its lease.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_claim_of_an_ended_consumer_is_released_by_the_leaving() {
    let (a, b) = crate::test_util::linked_pair(|_| {}).await;
    let _la = a.consensus().start_consensus_listener(ConsensusConfig::default());
    let _lb = b.consensus().start_consensus_listener(ConsensusConfig::default());
    let stands = |slot: &str| crate::consensus::live_decision(&a.task_ctx.kv_state, slot);
    let mut consumers = Vec::new();
    for waits in [false, true] {
        let (stream, slot) = (format!("gone.{waits}"), format!("clog/gone.{waits}/g/claim"));
        let gone = super::log_consumer(&a.task_ctx);
        let cfg = ConsensusConfig { committed_lease_secs: Some(30), ..ConsensusConfig::default() };
        let _ = a.consensus().cluster_propose(slot.as_str(), gone.clone(), cfg).await;
        assert!(stands(&slot).is_some_and(|d| d.value == gone), "the case is not the one meant");
        if waits { consumers.push(super::log_group_events(Arc::clone(&a.task_ctx), stream, "g".into())); }
        // The gate closes once, with the second case: the first has nobody to end.
        if waits { a.task_ctx.soft_state_gate.close(); }
        super::leave_log_groups(&a.task_ctx, Duration::from_secs(5)).await;
        assert!(stands(&slot).is_none(), "a consumer waits {waits}: LEFT BEHIND");
    }
    a.shutdown().await;
    b.shutdown().await;
}

/// **A consumer counts from its start**, before its task has had a turn, so that a shutdown right after it waits for it too. Seen failing
/// first: on this one thread the task has no turn before the count is read.
#[tokio::test(flavor = "current_thread")]
async fn a_consumer_counts_before_its_tasks_first_turn() {
    let (a, b) = crate::test_util::linked_pair(|_| {}).await;
    let _stream = super::log_group_events(Arc::clone(&a.task_ctx), "first.s".into(), "g".into());
    assert!(a.task_ctx.soft_state_gate.has_claims(), "a shutdown now would pass it by");
    a.shutdown().await;
    b.shutdown().await;
}

/// **A claim carried through for a consumer that has ended is released by the shutdown's last look**, whether it is known by its record or
/// by its committed key, and though no consumer is left. One that another process made under the same node id is not. Seen failing
/// first: with no consumer left nothing was looked at, a record alone was not found, and the other process lost its claim.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_last_look_releases_this_processs_claims_and_no_others() {
    let (a, b) = crate::test_util::linked_pair(|_| {}).await;
    let _la = a.consensus().start_consensus_listener(ConsensusConfig::default());
    let _lb = b.consensus().start_consensus_listener(ConsensusConfig::default());
    let gone = super::log_consumer(&a.task_ctx);
    let another = Bytes::from(format!("{}:{:016x}{:016x}", a.node_id(), 1, 2));
    let slot = |case: &str| format!("clog/last.{case}/g/claim");
    for (case, value) in [("both", &gone), ("record", &gone), ("another", &another)] {
        let cfg = ConsensusConfig { committed_lease_secs: Some(30), ..ConsensusConfig::default() };
        let _ = a.consensus().cluster_propose(slot(case).as_str(), value.clone(), cfg).await;
    }
    let _ = a.kv().delete(format!("consensus/committed/{}", slot("record")));
    let stands = |case: &str| crate::consensus::live_decision(&a.task_ctx.kv_state, &slot(case)).is_some();
    assert!(stands("both") && stands("record") && stands("another"), "the case is not the one meant");
    a.task_ctx.soft_state_gate.close();
    super::leave_log_groups(&a.task_ctx, Duration::from_secs(5)).await;
    assert_eq!((stands("both"), stands("record"), stands("another")), (false, false, true));
    a.shutdown().await;
    b.shutdown().await;
}

/// **A shutdown's timeout holds with a consumer that does not come to its end**: the wait for the claims is part of it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_shutdowns_timeout_counts_the_wait_for_the_claims() {
    let (a, b) = crate::test_util::linked_pair(|_| {}).await;
    let _ = super::log_consumer(&a.task_ctx);
    a.task_ctx.soft_state_gate.claimed(); // and never given back
    a.task_ctx.soft_state_gate.close();
    let waited = super::leave_log_groups(&a.task_ctx, Duration::from_millis(200)).await;
    assert!(waited >= Duration::from_millis(200) && waited < Duration::from_millis(1_000), "{waited:?}");
    b.shutdown().await;
}

/// **A recorded consumer replays**: its claim, the entries it queues, its renewal or the end of its lease, what it waits for between them,
/// and the shutdown that ends it. Seen failing first: none of its waits was recorded, and the replay came to its next reading too early.
///
/// One consumer, and its renewal a quarter of a second away from the other loops' ticks. A proposal is a few messages between tasks of one
/// node, each with readings that no replay can hold back; a timer of another task that the recording's machine completed between two
/// of them is out of place in the replay. Two consumers meet that often, the one polling while the other proposes.
#[cfg(feature = "sim")]
#[test]
fn a_recorded_log_group_consumer_replays() {
    use mycelium_core::sim_seam::{install, pause_clock_for_replay, resume_clock_after_replay, sleep_ms, take, SimContext};
    use mycelium_sim::{Kernel, Mode, Sources};
    // A node whole on this thread: its claim is decided by its own vote.
    fn run(kernel: Kernel, port: u16, lease_ms: u64, shutdown: bool) -> (Vec<u64>, Kernel) {
        tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap().block_on(async move {
            let replaying = kernel.mode() == Mode::Replay;
            install(SimContext { kernel, sources: Sources::seeded(5, 1_700_000_000_000), node: "n".into(), offsets: Default::default() });
            if replaying { pause_clock_for_replay(); }
            let mut cfg = crate::GossipConfig::default();
            cfg.bind_port = port;
            let a = GossipAgent::new(crate::NodeId::new("127.0.0.1", port).unwrap(), cfg);
            a.start().await.unwrap();
            let _l = a.consensus().start_consensus_listener(ConsensusConfig::default());
            put_log(&a, "rec.s", 0x100, "10.0.0.1:1", "x");
            let active = Arc::new(std::sync::atomic::AtomicBool::new(true));
            let (mut rx, _task) = super::log_group_task(Arc::clone(&a.task_ctx), "rec.s".into(), "g".into(), super::log_consumer(&a.task_ctx), active, 8, Duration::from_millis(lease_ms));
            sleep_ms("test/settle", 2_600).await;
            put_log(&a, "rec.s", 0x200, "10.0.0.1:1", "x");
            sleep_ms("test/settle", 2_500).await;
            // Without a shutdown the last recorded choice is the wait above.
            if shutdown { a.shutdown().await; }
            let kernel = take().expect("installed").kernel;
            if replaying { resume_clock_after_replay(); }
            let mut got = Vec::new();
            while let Ok((_, row)) = rx.try_recv() { got.push(row.hlc); }
            (got, kernel)
        })
    }
    // A recording's wall clock counts every task's waits, one after the other, so it runs several times as fast as the machine's: a lease of
    // 30 s outlives the run, and one of 6.75 s is renewed or runs out in it, which of the two is the recording's to say.
    for (lease_ms, shutdown) in [(30_000, false), (30_000, true), (6_750, false), (6_750, true)] {
        let case = format!("a lease of {lease_ms} ms, shutdown {shutdown}");
        let port = crate::test_util::alloc_port();
        let (recorded, kernel) = run(Kernel::recording(), port, lease_ms, shutdown);
        let trace = kernel.trace().clone();
        let ran_out = trace.entries().iter().filter(|c| ["clog/renew#", "clog/lease#", "clog/term#"].iter().any(|s| c.stream.starts_with(s))).count();
        assert!(recorded.first() == Some(&0x100) && if lease_ms == 30_000 { recorded == [0x100, 0x200] } else { ran_out > 0 },
            "{case}: not the one meant: {recorded:x?}, {ran_out} bounds ran out:\n{}", trace.to_text());
        let (replayed, kernel) = run(Kernel::replaying(trace.clone()), port, lease_ms, shutdown);
        assert_eq!(replayed, recorded, "{case}");
        assert!(kernel.is_exhausted(), "{case}: the replay stopped at {} of {}", kernel.position(), trace.len());
    }
}
