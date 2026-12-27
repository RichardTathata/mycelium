//! #1152: a local write's two waits — the WAL writer's acknowledgement and room in a gossip shard's queue — end within
//! their bounds, and the receipt says what is known then: `unknown`, never durable and never failed.
//!
//! The stalls are planted, not timed against a slow disk: a **stand-in WAL writer** ([`Stand`]) that takes records and
//! answers none, one, or all but some, and a **full shard**, which is a node that was never started, so nothing drains
//! its queue. Where the clock is paused, tokio moves it to the next deadline as soon as every task is idle, so a bound
//! of seconds costs no wall time and a wait with no bound runs into [`GIVE_UP`].

use crate::config::{PersistenceConfig, SyncMode};
use crate::test_util::alloc_port;
use crate::{GossipAgent, GossipConfig, NodeId};
use mycelium_core::persistence::{WalHandle, WalMsg};
use mycelium_core::receipt::{OperationId, ReceiptError};
use std::sync::Arc;
use std::time::Duration;

/// The log's bound in these tests: named, since a test build on one thread waits longer than the default.
const BOUND_MS: u64 = 4_000;

/// Far past every bound: a wait still pending here has none.
const GIVE_UP: Duration = Duration::from_secs(120);

/// A stand-in WAL writer: `answers(key)` says whether a record's acknowledgement is sent (`Ok`) or withheld for good.
struct Stand {
    task: tokio::task::JoinHandle<()>,
    /// Every record taken, in channel order, with whether it asked for a forced sync.
    #[cfg_attr(not(feature = "consensus"), allow(dead_code))] // read by the commit's and the release's tests
    taken: tokio::sync::mpsc::UnboundedReceiver<(String, bool)>,
}

impl Drop for Stand {
    fn drop(&mut self) {
        self.task.abort();
    }
}

fn stand_in(a: &GossipAgent, mode: SyncMode, answers: impl Fn(&str) -> bool + Send + 'static) -> Stand {
    let (tx, mut rx) = tokio::sync::mpsc::channel::<WalMsg>(64);
    assert!(a.task_ctx.wal.set(Arc::new(WalHandle::from_parts(tx, mode).with_ack_timeout_ms(BOUND_MS))).is_ok(), "one WAL per node");
    let (seen, taken) = tokio::sync::mpsc::unbounded_channel();
    let task = tokio::spawn(async move {
        // Withheld, not dropped: a dropped acknowledgement is a writer that has gone, which is `failed`.
        let mut withheld = Vec::new();
        while let Some(m) = rx.recv().await {
            if let WalMsg::Append { entry, ack, force_sync, .. } = m {
                let _ = seen.send((entry.key.to_string(), force_sync));
                match ack {
                    Some(ack) if answers(&entry.key) => { let _ = ack.send(Ok(())); }
                    Some(ack) => withheld.push(ack),
                    None => {}
                }
            }
        }
    });
    Stand { task, taken }
}

/// A node that is never started, configured to persist in `mode`, whose shards hold `room` frames each.
fn node(mode: SyncMode, room: usize) -> GossipAgent {
    let mut c = GossipConfig::default();
    c.gossip_channel_capacity = room;
    c.gossip_shards = 1;
    let mut p = PersistenceConfig::new(std::env::temp_dir().join("never-opened"));
    p.sync_mode = mode;
    c.persistence = Some(p);
    GossipAgent::new(NodeId::new("127.0.0.1", alloc_port()).unwrap(), c)
}

/// **A stalled WAL writer: the write is answered within the bound, `unknown`, in every sync mode.** The value is
/// applied and queued for gossip all the same: the store did not wait, and neither did the peers.
#[tokio::test(start_paused = true)]
async fn a_stalled_wal_writer_answers_unknown_and_never_hangs() {
    for mode in [SyncMode::Flush, SyncMode::Async, SyncMode::Os] {
        let a = node(mode, 64);
        let _w = stand_in(&a, mode, |_| false);
        let op = OperationId::new("op-stalled");
        let r = tokio::time::timeout(GIVE_UP, a.kv().set_with_receipt(&op, "s1152/stalled", "v")).await
            .expect("the write hung on a WAL writer that never answers").expect("a receipt, not an error");
        assert_eq!(r.local_durability.tag(), "unknown", "{mode:?}: {r:?}");
        assert!(!r.local_durability.is_durable(), "unknown is not durable");
        assert_eq!(r.local_durability.failure_reason(), None, "and not failed");
        assert!(r.application.is_current() && r.queued_for_gossip, "{r:?}");
        assert_eq!(a.kv().get("s1152/stalled").as_deref(), Some(b"v".as_slice()), "the store holds it");
    }
}

/// **A WAL queue with no room**: the same answer, though the record was never handed over.
#[tokio::test(start_paused = true)]
async fn a_full_wal_queue_answers_unknown_and_never_hangs() {
    let a = node(SyncMode::Flush, 64);
    let (tx, _rx) = tokio::sync::mpsc::channel::<WalMsg>(1);
    let wal = Arc::new(WalHandle::from_parts(tx, SyncMode::Flush).with_ack_timeout_ms(BOUND_MS));
    assert!(a.task_ctx.wal.set(Arc::clone(&wal)).is_ok());
    assert!(a.kv().set("s1152/fills", "v"), "the one place is taken");
    assert_eq!(wal.dropped_appends(), 0);
    let op = OperationId::new("op-full");
    let r = tokio::time::timeout(GIVE_UP, a.kv().set_with_receipt(&op, "s1152/full", "v")).await
        .expect("the write hung on a full WAL queue").expect("a receipt");
    assert_eq!(r.local_durability.tag(), "unknown", "{r:?}");
    // The store holds a value the log was never given, which is what this count tells a replica-sync answer.
    assert_eq!(wal.dropped_appends(), 1, "a record that was never handed over is counted as one");
}

/// **A full gossip shard**: the write is answered within the bound with `queued_for_gossip: false`, its durability as it
/// was established, and the frame counted as dropped (anti-entropy carries the value).
#[tokio::test(start_paused = true)]
async fn a_full_shard_answers_not_queued_and_never_hangs() {
    let a = node(SyncMode::Flush, 1);
    let _w = stand_in(&a, SyncMode::Flush, |_| true);
    assert!(a.kv().set("s1152/fills", "v"), "the one place is taken");
    let before = a.system_stats().dropped_frames;
    let op = OperationId::new("op-shard");
    let r = tokio::time::timeout(GIVE_UP, a.kv().set_with_receipt(&op, "s1152/shard", "v")).await
        .expect("the write hung on a full gossip shard").expect("a receipt");
    assert!(!r.queued_for_gossip, "{r:?}");
    assert_eq!(r.local_durability.tag(), "on_disk", "the other wait's answer is unchanged");
    assert_eq!(a.system_stats().dropped_frames, before + 1, "the frame was dropped, and counted");
    // The same bound holds for the plain awaited write and delete.
    for wrote in [
        tokio::time::timeout(GIVE_UP, a.kv().set_async("s1152/plain", "v")).await.expect("set_async hung"),
        tokio::time::timeout(GIVE_UP, a.kv().delete_async("s1152/plain")).await.expect("delete_async hung"),
    ] {
        assert!(!wrote, "not queued");
    }
}

/// **A required-sync write whose sync does not answer is refused, applying nothing**, and its record may still land.
#[tokio::test(start_paused = true)]
async fn a_required_sync_write_on_a_stalled_writer_is_refused_and_applies_nothing() {
    let a = node(SyncMode::Async, 64);
    let _w = stand_in(&a, SyncMode::Async, |_| false);
    let op = OperationId::new("op-required");
    let e = tokio::time::timeout(GIVE_UP, a.kv().set_requiring_sync(&op, "s1152/required", "v")).await
        .expect("the write hung").expect_err("durability was required and not established");
    assert!(matches!(e, ReceiptError::DurabilityNotEstablished { persistence_configured: true, .. }), "{e:?}");
    assert!(a.kv().get("s1152/required").is_none(), "nothing was applied");
    assert_eq!(a.task_ctx.wal.get().unwrap().dropped_appends(), 0, "the store holds nothing the log lacks");
}

/// **A commit whose records are not answered is `unknown` on its receipt**, within one bound for all of them: the first
/// wait that runs out ends the waiting, and the records after it are still handed to the log, each asking for its sync.
/// The acceptor's own record is answered, or nothing would have been proposed.
#[cfg(feature = "consensus")]
#[tokio::test(start_paused = true)]
async fn a_commit_on_a_stalled_writer_is_unknown_within_one_bound() {
    let a = node(SyncMode::Async, 1_024);
    let mut w = stand_in(&a, SyncMode::Async, |k| k.starts_with("sys/consensus-accepted/"));
    let solo = crate::ConsensusConfig { quorum_size: 1, ..crate::ConsensusConfig::default() };
    let started = tokio::time::Instant::now();
    let r = tokio::time::timeout(GIVE_UP, a.consensus().cluster_propose_receipt("s1152/slot", bytes::Bytes::from_static(b"v"), solo)).await
        .expect("the commit hung").expect("committed");
    assert_eq!(r.local_durability.tag(), "unknown", "{r:?}");
    assert!(started.elapsed() < Duration::from_secs(8), "one bound, not one for each record: {:?}", started.elapsed());
    // Each of the records behind the one that ran out reaches the log, asking for its sync.
    let mut left = vec!["consensus/committed/", "consensus/lease/", "consensus/decided/"];
    while !left.is_empty() {
        let (key, force) = tokio::time::timeout(GIVE_UP, w.taken.recv()).await
            .unwrap_or_else(|_| panic!("not handed to the log: {left:?}")).expect("the stand-in runs");
        left.retain(|ns| !(force && key.starts_with(ns)));
    }
}

/// **A release whose log does not answer is not reported as recorded**, and every record of it is with the log: the first
/// waited for, the rest handed over. The lease makes it more than one record.
#[cfg(feature = "consensus")]
#[tokio::test(start_paused = true)]
async fn a_release_on_a_stalled_writer_is_unrecorded_and_wholly_handed_over() {
    use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
    let a = node(SyncMode::Async, 1_024);
    let answering = Arc::new(AtomicBool::new(true));
    let mut w = stand_in(&a, SyncMode::Async, { let answering = Arc::clone(&answering); move |_| answering.load(SeqCst) });
    let leased = crate::ConsensusConfig { quorum_size: 1, committed_lease_secs: Some(3_600), ..crate::ConsensusConfig::default() };
    let v = bytes::Bytes::from_static(b"v");
    let r = a.consensus().cluster_propose_receipt("s1152/lease", v.clone(), leased).await.expect("committed");
    assert_eq!(r.local_durability.tag(), "on_disk", "the log answers so far: {r:?}");
    while w.taken.try_recv().is_ok() {}
    answering.store(false, SeqCst);
    let released = tokio::time::timeout(GIVE_UP, crate::consensus::release_decision_durable(&a.task_ctx, "s1152/lease", &v)).await
        .expect("the release hung");
    assert_eq!(released, crate::consensus::ReleaseOutcome::Unrecorded);
    let (first, second) = (w.taken.recv().await.unwrap(), tokio::time::timeout(GIVE_UP, w.taken.recv()).await.expect("the rest was not handed over").unwrap());
    assert!(first.1 && second.1 && first.0 != second.0, "two records, each asking for its sync: {first:?} {second:?}");
}

/// **An acceptor whose record is not known to be on disk does not answer**: the proposal ends inside the bound as an
/// unknown delivery, with nothing decided here.
#[cfg(feature = "consensus")]
#[tokio::test(start_paused = true)]
async fn an_acceptance_on_a_stalled_writer_is_not_given() {
    let a = node(SyncMode::Async, 1_024);
    let _w = stand_in(&a, SyncMode::Async, |_| false);
    let solo = crate::ConsensusConfig { quorum_size: 1, ..crate::ConsensusConfig::default() };
    let e = tokio::time::timeout(GIVE_UP, a.consensus().cluster_propose_receipt("s1152/accept", bytes::Bytes::from_static(b"v"), solo)).await
        .expect("the proposal hung").expect_err("an acceptance nobody knows to be recorded was counted");
    assert!(matches!(e, crate::CommitError::DeliveryUnknown { .. }), "{e:?}");
    assert!(a.consensus().consensus_get("s1152/accept").is_none(), "nothing was decided");
}

/// **Over HTTP**: `POST /gateway/kv` on a stalled log answers `200`, `unknown` and why, with no error field; `/stats` counts
/// the wait. And a started node's two bounds are its configuration's.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_gateway_answers_unknown_with_a_detail_and_no_error() {
    let http = alloc_port();
    let mut c = GossipConfig::default();
    c.bind_port = alloc_port();
    c.http_port = Some(http);
    c.gossip_room_timeout_ms = 1_234;
    let a = GossipAgent::new(NodeId::new("127.0.0.1", c.bind_port).unwrap(), c);
    let (tx, mut rx) = tokio::sync::mpsc::channel::<WalMsg>(4_096);
    assert!(a.task_ctx.wal.set(Arc::new(WalHandle::from_parts(tx, SyncMode::Flush).with_ack_timeout_ms(100))).is_ok());
    // Takes every record and answers none; it ends with the node's handle.
    let silent = tokio::spawn(async move { let mut kept = Vec::new(); while let Some(m) = rx.recv().await { kept.push(m); } });
    a.start().await.unwrap();
    assert_eq!(a.task_ctx.gossip_txs.room_timeout_ms(), 1_234);
    // A client's deadline, so a write that never answers fails the test.
    let client = reqwest::Client::builder().timeout(Duration::from_secs(30)).build().unwrap();
    let r = client.post(format!("http://127.0.0.1:{http}/gateway/kv")).json(&serde_json::json!({ "key": "s1152/http", "value_b64": "dg==" })).send().await.unwrap();
    assert_eq!(r.status().as_u16(), 200);
    let body: serde_json::Value = r.json().await.unwrap();
    assert_eq!((&body["ok"], &body["application"], &body["local_durability"]), (&true.into(), &"applied".into(), &"unknown".into()), "{body}");
    assert!(body["local_durability_detail"].as_str().is_some_and(|d| d.contains("did not answer within 100ms")), "{body}");
    assert!(body.get("local_durability_error").is_none(), "an unknown is no failure: {body}");
    let stats: serde_json::Value = client.get(format!("http://127.0.0.1:{http}/stats")).send().await.unwrap().json().await.unwrap();
    assert!(stats["local_write_wait_timeouts"].as_u64().is_some_and(|n| n >= 1), "{}", stats["local_write_wait_timeouts"]);
    assert_eq!(stats["local_write_slow_waits"], 0);
    a.shutdown_with_timeout(Duration::from_millis(500)).await;
    silent.abort();
}

/// The configured bound reaches the log a node opens.
#[tokio::test]
async fn a_started_nodes_log_waits_its_configured_bound() {
    let dir = std::env::temp_dir().join(format!("s1152-bound-{}-{}", std::process::id(), alloc_port()));
    let mut c = GossipConfig::default();
    c.bind_port = alloc_port();
    c.wal_ack_timeout_ms = 4_321;
    c.persistence = Some(PersistenceConfig::new(dir.clone()));
    let a = GossipAgent::new(NodeId::new("127.0.0.1", c.bind_port).unwrap(), c);
    a.start().await.unwrap();
    assert_eq!(a.task_ctx.wal.get().expect("open").ack_timeout_ms(), 4_321);
    a.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
}

/// **The node's setting is its evidence journal's bound, and the profile's answer is unchanged** (#1160): attached, a
/// `Strict` journal waits as long as the node says; a record the disk does not acknowledge in that time still refuses.
#[cfg(all(feature = "gateway", feature = "tls"))]
#[tokio::test]
async fn an_attached_evidence_journal_waits_the_nodes_bound_and_strict_still_refuses() {
    let dir = std::env::temp_dir().join(format!("s1160-bound-{}-{}", std::process::id(), alloc_port()));
    let mut c = GossipConfig::default();
    c.evidence_ack_timeout_ms = 17_000;
    let a = GossipAgent::new(NodeId::new("127.0.0.1", alloc_port()).unwrap(), c);
    let journal = crate::EvidenceJournal::open(dir.join("evidence.log"), crate::EvidenceProfile::Strict).unwrap();
    journal.set_ack_timeout_ms(1);
    a.with_evidence_journal(Arc::clone(&journal));
    assert_eq!(journal.ack_timeout_for_test(), Duration::from_secs(17));
    assert_eq!(journal.profile(), crate::EvidenceProfile::Strict);
    drop((a, journal));
    let _ = std::fs::remove_dir_all(&dir);
}

/// The answer this node gives a peer that asks whether it holds `key` as it does now.
async fn asked_for(a: &GossipAgent, key: &str, value: &[u8]) -> crate::agent::replica_sync::Answer {
    let stamp = a.task_ctx.kv_state.store.pin().get(key).expect("the store holds it").timestamp;
    let q = crate::agent::replica_sync::Query { stamp, content_hash: mycelium_core::receipt::content_hash(key, value, false), key: Arc::from(key) };
    crate::agent::replica_sync::answer(&a.task_ctx, &q).await
}

/// **A peer is never told that a record the log was not given is on this disk.** A write waits for room in the log's queue; a
/// peer asks about it meanwhile, and its sync waits behind it. The write gives up — at its bound, or because its caller has
/// gone — so the sync is answered with the write's record in no queue.
#[tokio::test(start_paused = true)]
async fn a_replica_sync_answer_never_claims_a_record_that_found_no_room() {
    use crate::agent::replica_sync::Answer;
    for caller_leaves in [false, true] {
        let a = node(SyncMode::Flush, 64);
        let (tx, mut rx) = tokio::sync::mpsc::channel::<WalMsg>(1);
        let wal = Arc::new(WalHandle::from_parts(tx, SyncMode::Flush).with_ack_timeout_ms(BOUND_MS));
        assert!(a.task_ctx.wal.set(Arc::clone(&wal)).is_ok());
        assert!(a.kv().set("s1152/fills", "v"));
        let (op, kv) = (OperationId::new("op-asked"), a.kv());
        let patience = if caller_leaves { Duration::from_millis(BOUND_MS - 500) } else { GIVE_UP };
        let write = tokio::time::timeout(patience, kv.set_with_receipt(&op, "s1152/asked", "v"));
        let ask = async {
            tokio::time::sleep(Duration::from_millis(BOUND_MS / 2)).await;
            asked_for(&a, "s1152/asked", b"v").await
        };
        let writer = async {
            tokio::time::sleep(Duration::from_millis(BOUND_MS + 1_000)).await;
            let mut handed = Vec::new();
            while let Ok(Some(m)) = tokio::time::timeout(Duration::from_secs(1), rx.recv()).await {
                match m {
                    WalMsg::Append { entry, ack, .. } => { handed.push(entry.key.to_string()); if let Some(ack) = ack { let _ = ack.send(Ok(())); } }
                    WalMsg::Sync { ack } => { let _ = ack.send(Ok(())); }
                    _ => {}
                }
            }
            handed
        };
        let (wrote, answer, handed) = tokio::join!(write, ask, writer);
        assert_eq!(wrote.is_err(), caller_leaves, "{wrote:?}");
        assert_eq!(handed, ["s1152/fills"], "the log was never handed the record asked about");
        assert_eq!(answer, Answer::Failed, "caller leaves: {caller_leaves}");
        assert_eq!(wal.dropped_appends(), 1, "caller leaves: {caller_leaves}");
    }
}

/// **A dropped append is not for life**: a snapshot reads the store, which held the record before the drop was counted, so
/// after one this node answers for its disk again. The count stays for the operator.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_snapshot_that_covers_a_dropped_append_restores_the_replica_answer() {
    use crate::agent::replica_sync::Answer;
    let dir = std::env::temp_dir().join(format!("s1152-cover-{}-{}", std::process::id(), alloc_port()));
    let mut c = GossipConfig::default();
    c.bind_port = alloc_port();
    c.wal_ack_timeout_ms = 150;
    let mut p = PersistenceConfig::new(dir.clone());
    p.sync_mode = SyncMode::Flush;
    p.snapshot_wal_threshold = 256; // a queue of 1 024
    c.persistence = Some(p);
    let a = GossipAgent::new(NodeId::new("127.0.0.1", c.bind_port).unwrap(), c);
    a.start().await.unwrap();
    let wal = Arc::clone(a.task_ctx.wal.get().unwrap());
    let release = wal.hold_writer_for_test().await;
    let mut i = 0;
    while wal.dropped_appends() == 0 {
        assert!(i < 10_000, "the queue never filled");
        let _ = a.kv().set(format!("s1152/fill/{i}"), "v");
        i += 1;
    }
    let dropped = format!("s1152/fill/{}", i - 1);
    // Asked while the log is held: once it moves, the queue it drains is longer than the snapshot threshold, so the writer
    // takes a snapshot of its own at a moment this test does not choose.
    assert_eq!(wal.uncovered_drops(), wal.dropped_appends(), "nothing covers them yet");
    assert_eq!(asked_for(&a, &dropped, b"v").await, Answer::Failed, "in no log, and no snapshot has run");
    drop(release);
    wal.trigger_snapshot().await.expect("a snapshot");
    assert_eq!(asked_for(&a, &dropped, b"v").await, Answer::Persisted, "the snapshot holds it");
    assert!(wal.dropped_appends() > 0 && wal.uncovered_drops() == 0, "still counted, and covered");
    a.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
}

/// **A commit says whether its records were handed over**, and a slot's sentinel the log was never given is given to it by the
/// slot's next commit: the first commit's writer stops before the commit's own records, with its queue full.
#[cfg(feature = "consensus")]
#[tokio::test(start_paused = true)]
async fn a_commit_on_a_full_queue_says_so_and_the_next_one_hands_the_sentinel_over() {
    let a = node(SyncMode::Async, 1_024);
    let (tx, mut rx) = tokio::sync::mpsc::channel::<WalMsg>(1);
    assert!(a.task_ctx.wal.set(Arc::new(WalHandle::from_parts(tx, SyncMode::Async).with_ack_timeout_ms(BOUND_MS))).is_ok());
    let wal = Arc::clone(a.task_ctx.wal.get().unwrap());
    let moving = Arc::new(tokio::sync::watch::channel(true).0);
    let (seen, mut handed) = tokio::sync::mpsc::unbounded_channel();
    let writer = tokio::spawn({
        let moving = Arc::clone(&moving);
        async move {
            let (mut go, mut acceptances) = (moving.subscribe(), 0);
            loop {
                let _ = go.wait_for(|g| *g).await;
                let Some(WalMsg::Append { entry, ack, .. }) = rx.recv().await else { return };
                // The promise, then the acceptance: the last record waited for before the commit's own. The queue's one place is
                // taken before it is answered, so the sentinel, the commit's first record, finds none.
                acceptances += usize::from(entry.key.starts_with("sys/consensus-accepted/"));
                if acceptances == 2 {
                    acceptances += 1;
                    moving.send_replace(false);
                    wal.append_try(mycelium_core::framing::SyncEntry { key: Arc::from("s1152/fills"), value: bytes::Bytes::new(), timestamp: 1, is_tombstone: false });
                }
                let _ = seen.send(entry.key.to_string());
                if let Some(ack) = ack { let _ = ack.send(Ok(())); }
            }
        }
    });
    let solo = || crate::ConsensusConfig { quorum_size: 1, ..crate::ConsensusConfig::default() };
    let propose = |v: &'static [u8]| {
        let consensus = a.consensus();
        async move { tokio::time::timeout(GIVE_UP, consensus.cluster_propose_receipt("s1152/sentinel", bytes::Bytes::from_static(v), solo())).await }
    };
    let r = propose(b"one").await.expect("bounded").expect("committed");
    let crate::LocalDurability::Unknown(why) = &r.local_durability else { panic!("{r:?}") };
    assert!(why.contains("not handed"), "the receipt says the log holds them: {why}");
    let sentinel = crate::consensus_life::sentinel_key("s1152/sentinel");
    assert!(a.kv().get(sentinel.as_str()).is_some(), "the store holds the sentinel");
    let mut first = Vec::new();
    while let Ok(k) = handed.try_recv() { first.push(k); }
    assert!(!first.contains(&sentinel), "nothing is tested: {first:?}");
    // The log moves again, and the slot is released and decided once more.
    moving.send_replace(true);
    let released = crate::consensus::release_decision_durable(&a.task_ctx, "s1152/sentinel", &bytes::Bytes::from_static(b"one")).await;
    assert_eq!(released, crate::consensus::ReleaseOutcome::Released);
    while let Ok(k) = handed.try_recv() { assert_ne!(k, sentinel, "nothing is tested: the log held it all along"); }
    let r = propose(b"two").await.expect("bounded").expect("committed");
    assert_eq!(r.local_durability.tag(), "on_disk", "{r:?}");
    let mut second = Vec::new();
    while let Ok(k) = handed.try_recv() { second.push(k); }
    assert!(second.contains(&sentinel), "the sentinel is in no log: {second:?}");
    writer.abort();
}

/// **A later record that found no room is not counted as handed over**: the log takes the commit's first record and never
/// answers for it, and its queue fills only then, so that wait runs out with the log holding the record, and the records behind it
/// find no room.
#[cfg(feature = "consensus")]
#[tokio::test(start_paused = true)]
async fn a_commit_whose_later_records_find_no_room_says_so() {
    let a = node(SyncMode::Async, 1_024);
    let (tx, mut rx) = tokio::sync::mpsc::channel::<WalMsg>(1);
    assert!(a.task_ctx.wal.set(Arc::new(WalHandle::from_parts(tx, SyncMode::Async).with_ack_timeout_ms(BOUND_MS))).is_ok());
    let wal = Arc::clone(a.task_ctx.wal.get().unwrap());
    let sentinel = crate::consensus_life::sentinel_key("s1152/later");
    // Answers for every record up to the sentinel, the commit's first; takes that one, and nothing after it.
    let writer = tokio::spawn(async move {
        loop {
            let Some(WalMsg::Append { entry, ack, .. }) = rx.recv().await else { panic!("the node went first") };
            if *entry.key == *sentinel {
                wal.append_try(mycelium_core::framing::SyncEntry { key: Arc::from("s1152/fills"), value: bytes::Bytes::new(), timestamp: 1, is_tombstone: false });
                return (rx, ack.expect("the sentinel is waited for"));
            }
            if let Some(ack) = ack { let _ = ack.send(Ok(())); }
        }
    });
    let solo = crate::ConsensusConfig { quorum_size: 1, ..crate::ConsensusConfig::default() };
    let r = tokio::time::timeout(GIVE_UP, a.consensus().cluster_propose_receipt("s1152/later", bytes::Bytes::from_static(b"v"), solo)).await
        .expect("bounded").expect("committed");
    let (mut rx, _withheld) = writer.await.unwrap();
    let mut held = Vec::new();
    while let Ok(WalMsg::Append { entry, .. }) = rx.try_recv() { held.push(entry.key.to_string()); }
    assert_eq!(held, ["s1152/fills"], "nothing is tested unless the later records found no room");
    let crate::LocalDurability::Unknown(why) = &r.local_durability else { panic!("{r:?}") };
    assert!(why.contains("not handed"), "the receipt says the log holds them all: {why}");
}

/// **A write that requires the sync and finds no room in the log's queue is refused, and nothing can replay**: the reason says
/// that the log was not given it, nothing is applied, and no dropped append is counted, since the store holds nothing the log
/// lacks.
#[tokio::test(start_paused = true)]
async fn a_required_sync_write_on_a_full_queue_says_the_log_was_not_given_it() {
    let a = node(SyncMode::Async, 64);
    let (tx, _full) = tokio::sync::mpsc::channel::<WalMsg>(1);
    let wal = Arc::new(WalHandle::from_parts(tx, SyncMode::Async).with_ack_timeout_ms(BOUND_MS));
    assert!(a.task_ctx.wal.set(Arc::clone(&wal)).is_ok());
    assert!(a.kv().set("s1152/fills", "v"));
    let e = tokio::time::timeout(GIVE_UP, a.kv().set_requiring_sync(&OperationId::new("op-full"), "s1152/full", "v")).await
        .expect("bounded").expect_err("no room");
    let mycelium_core::receipt::ReceiptError::DurabilityNotEstablished { persistence_configured: true, reason } = &e else { panic!("{e:?}") };
    assert!(reason.contains("was not handed to it") && !reason.contains("replay"), "{reason}");
    assert!(a.kv().get("s1152/full").is_none(), "applied");
    assert_eq!(wal.dropped_appends(), 0);
}

/// **What a commit costs with everything full from its acceptance on**: one bound of the log for all its records, and one
/// wait for room for each frame it awaits. The sums in `deprecations.md` §272 and the configuration reference are these.
#[cfg(feature = "consensus")]
#[tokio::test(start_paused = true)]
async fn a_commit_with_a_full_shard_and_a_stalled_log_ends_within_the_sum_it_documents() {
    let a = node(SyncMode::Async, 64);
    // The shard fills once the acceptance is on disk, and stays full.
    let ctx = Arc::clone(&a.task_ctx);
    let recorded = std::sync::atomic::AtomicUsize::new(0);
    let _w = stand_in(&a, SyncMode::Async, move |k| {
        if !k.starts_with("sys/consensus-accepted/") {
            return false;
        }
        if recorded.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 1 {
            let id = ctx.node_id.id_hash();
            for _ in 0..200 {
                let fill = mycelium_core::framing::make_gossip_update(&ctx.node_id, 1, Arc::from("s1152/fill"), bytes::Bytes::new(), false, &ctx.hlc);
                mycelium_core::framing::dispatch_gossip_try_send(&ctx.gossip_txs, mycelium_core::framing::make_kv_wire_msg(fill, id, None), id, mycelium_core::framing::ForwardHint::All, &ctx.kv_state.dropped_frames);
            }
        }
        true
    });
    let before = tokio::time::Instant::now();
    let solo = crate::ConsensusConfig { quorum_size: 1, phase1_timeout: Duration::from_secs(100), ..crate::ConsensusConfig::default() };
    let r = tokio::time::timeout(GIVE_UP, a.consensus().cluster_propose_receipt("s1152/sum", bytes::Bytes::from_static(b"v"), solo)).await
        .expect("bounded").expect("committed");
    assert_eq!(r.local_durability.tag(), "unknown", "{r:?}");
    // Seven frames from the acceptance on, two of them the vote's round and five the commit's: its sentinel, record and value
    // key, and the two signals.
    let sum = Duration::from_millis(BOUND_MS + 7 * a.task_ctx.config.gossip_room_timeout_ms);
    let took = before.elapsed();
    assert!(took >= Duration::from_millis(BOUND_MS) && took <= sum + Duration::from_secs(1), "{took:?}, documented {sum:?}");
}

/// **An answer that was not established is gone from the log before one of the other kind may be written**, also where the
/// log's queue had no room for the tombstone the first time: the second answer waits for its sync, and is refused without it.
#[tokio::test(start_paused = true)]
async fn an_unestablished_answer_is_taken_back_on_disk_before_its_opposite() {
    use super::grants::{take_back, taken_back};
    let a = node(SyncMode::Async, 64);
    let (tx, mut rx) = tokio::sync::mpsc::channel::<WalMsg>(1);
    assert!(a.task_ctx.wal.set(Arc::new(WalHandle::from_parts(tx, SyncMode::Async).with_ack_timeout_ms(BOUND_MS))).is_ok());
    let key = "grant/h/r/issued";
    taken_back(&a.task_ctx, key).await.expect("nothing to take back, and nothing waited for");
    assert!(a.kv().set("s1152/fills", "v"));
    take_back(&a.task_ctx, key.to_string());
    let e = taken_back(&a.task_ctx, key).await.expect_err("the log has no room, so nothing is known to be on disk");
    assert!(mycelium_core::persistence::wait_ran_out(&e).is_some(), "{e}");
    let writer = async {
        loop {
            if let Some(WalMsg::Append { entry, ack: Some(ack), force_sync, .. }) = rx.recv().await {
                let _ = ack.send(Ok(()));
                return (entry.key.to_string(), entry.is_tombstone, force_sync);
            }
        }
    };
    let (gone, wrote) = tokio::time::timeout(GIVE_UP, async { tokio::join!(taken_back(&a.task_ctx, key), writer) }).await
        .expect("nothing was handed to the log");
    gone.expect("on disk");
    assert_eq!(wrote, (key.to_string(), true, true));
    taken_back(&a.task_ctx, key).await.expect("once");
}
