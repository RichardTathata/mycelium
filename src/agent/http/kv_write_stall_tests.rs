//! #1149: a gateway KV write (`POST /gateway/kv` → `kv_set_with_receipt`) timed against a peer's restart.
//!
//! The Docker cluster suite saw one such write exceed curl's 5 s bound shortly after a peer came back. This
//! drives the same shape in process — a persisted `Flush` node with a gateway, two peers, one of them stopped and
//! started again on the same port — and times every write on the persisted node through the restart and the
//! rejoin's anti-entropy.
//!
//! **What it proves.** The writes on A that overlap the **window in which A's peer table lacks C** — from the first
//! poll that finds C gone to the first that finds it back — each finish within [`SLOWEST_WRITE`], and that window
//! lasts at least two of A's reconnect backoffs (C is kept down for them, as the suite's node-c was down for 27 s).
//! So a write that waits while A lacks C, or waits out one reconnect backoff (jittered to `[backoff / 2, 3 × backoff /
//! 2]` = 2–6 s here), fails the test. What it does not cover: the waits before A notices C is gone (C's own shutdown,
//! A's detection), which a separate assertion bounds the same way over the whole run.
//!
//! **The bound, [`SLOWEST_WRITE`] = 1.5 s:** the slowest write measured is 10–100 ms on a lightly loaded machine, and
//! 52–71 ms with six copies running under a busy-looping CPU (#1155's review). At that load 1.5 s is about 20 times the
//! slowest; at a load average of 77 on 12 cores it was about 2.3 times. It is under the shortest jittered
//! backoff here (2 s, from `reconnect_backoff_secs = 4`). A write's time counts less what the machine was late by for a sleeping
//! thread meanwhile: a machine that gives the process no turn holds every write, and is not what this looks for. Seen failing with three planted waits in `gw_kv_set`:
//! - held while any peer's writer was backing off;
//! - held while A's peer table lacked C (#1155's review, plant A);
//! - one reconnect backoff (4 s) for a write that started while a peer's writer was backing off.

use crate::config::{PersistenceConfig, SyncMode};
use crate::test_util::{alloc_port, peered};
use crate::{GossipAgent, GossipConfig, NodeId};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// The slowest write the test accepts (module doc).
const SLOWEST_WRITE: Duration = Duration::from_millis(1_500);

/// A's reconnect backoff: long enough that one jittered backoff (≥ 2 s) exceeds [`SLOWEST_WRITE`].
const BACKOFF_SECS: u64 = 4;

/// How long one write may take before the loop records it as stalled and moves on, so a stalled write fails the
/// assertion below instead of hanging the test.
const WRITE_GIVE_UP: Duration = Duration::from_secs(10);

fn id(p: u16) -> NodeId {
    NodeId::new("127.0.0.1", p).unwrap()
}

fn cfg(port: u16, boots: Vec<NodeId>) -> GossipConfig {
    let mut c = GossipConfig::default();
    c.bind_port = port;
    c.bootstrap_peers = boots;
    c.reconnect_backoff_secs = BACKOFF_SECS;
    c.gossip_shards = 2; // the demo's
    c.health_check_interval_secs = 1;
    c.health_check_max_jitter_ms = 50;
    c
}

/// A structural poll for `what`, up to 60 s (the repo has no shared async poll helper; each test module keeps its own).
/// `failed` is checked on every turn, so a writer that stopped on a bad answer fails the test at once, with its reason.
async fn poll(what: &str, failed: &Mutex<Option<String>>, mut f: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        if let Some(why) = failed.lock().unwrap().clone() {
            panic!("A's writer stopped: {why}");
        }
        if f() {
            return;
        }
        assert!(Instant::now() < deadline, "never: {what}");
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn gateway_kv_writes_stay_prompt_across_a_peer_restart() {
    let (pa, pb, pc, http) = (alloc_port(), alloc_port(), alloc_port(), alloc_port());
    let dir = std::env::temp_dir().join(format!("kv-write-stall-{pa}"));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    let mut ca = cfg(pa, vec![id(pb), id(pc)]);
    ca.http_port = Some(http);
    ca.persistence = Some({ let mut persistence = PersistenceConfig::new(dir.clone()); persistence.sync_mode = SyncMode::Flush; persistence });
    let a = Arc::new(GossipAgent::new(id(pa), ca));
    let b = Arc::new(GossipAgent::new(id(pb), cfg(pb, vec![id(pa), id(pc)])));
    let c = Arc::new(GossipAgent::new(id(pc), cfg(pc, vec![id(pa), id(pb)])));
    for n in [&a, &b, &c] {
        n.start().await.unwrap();
    }
    let failed: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
    poll("the three nodes peer, every pair", &failed, || peered(&a, &b) && peered(&a, &c) && peered(&b, &c)).await;

    // Writer loop on A: the gateway route and the library verb, alternately, each timed as (start, duration).
    let stop = Arc::new(AtomicBool::new(false));
    let count = Arc::new(AtomicU64::new(0));
    let writes: Arc<Mutex<Vec<(Instant, Duration)>>> = Arc::new(Mutex::new(Vec::new()));
    // How late this machine was for a 10 ms sleep of a thread of its own, all through. A thread and not a task: a runtime that the node
    // itself blocks is a fault, and shows as a slow write on a machine that was on time.
    let late: Arc<Mutex<Vec<(Instant, Duration)>>> = Arc::default();
    // The same of a task, to compare: late where the thread was on time is this runtime held by the node's own code. Printed only.
    let held: Arc<Mutex<Vec<(Instant, Duration)>>> = Arc::default();
    let tasks_lateness = {
        let held = Arc::clone(&held);
        tokio::spawn(async move {
            loop {
                let t = Instant::now();
                tokio::time::sleep(Duration::from_millis(10)).await;
                held.lock().unwrap().push((t, t.elapsed().saturating_sub(Duration::from_millis(12))));
            }
        })
    };
    let lateness = {
        let (late, stop) = (Arc::clone(&late), Arc::clone(&stop));
        std::thread::spawn(move || {
            while !stop.load(Ordering::Acquire) && Arc::strong_count(&late) > 1 {
                let t = Instant::now();
                std::thread::sleep(Duration::from_millis(10));
                late.lock().unwrap().push((t, t.elapsed().saturating_sub(Duration::from_millis(12))));
            }
        })
    };
    let writer = {
        let (stop, count, writes, failed, a) =
            (Arc::clone(&stop), Arc::clone(&count), Arc::clone(&writes), Arc::clone(&failed), Arc::clone(&a));
        tokio::spawn(async move {
            let http_client = reqwest::Client::new();
            let (mut i, mut resets) = (0u64, 0);
            while !stop.load(Ordering::Acquire) {
                let t = Instant::now();
                // A write that does not answer within `WRITE_GIVE_UP` is recorded at that length (it exceeds the bound).
                if i.is_multiple_of(2) {
                    let body = serde_json::json!({"key": format!("pipeline/s1149/{i}"), "value_b64": "dg=="});
                    let post = http_client.post(format!("http://127.0.0.1:{http}/gateway/kv")).json(&body).send();
                    if let Ok(resp) = tokio::time::timeout(WRITE_GIVE_UP, post).await {
                        let status = resp.map(|r| r.status().as_u16());
                        // A connection the gateway gave up, its timers run out while the machine held the process, is opened again.
                        if let Err(e) = &status && resets < 5 {
                            eprintln!("#1149: the connection failed, once more: {e:?}");
                            resets += 1;
                            continue;
                        }
                        if status.as_ref().ok() != Some(&200) {
                            *failed.lock().unwrap() = Some(format!("POST /gateway/kv answered {status:?}"));
                            return;
                        }
                    }
                } else {
                    let op = mycelium_core::receipt::OperationId::generate(a.node_id());
                    let kv = a.kv();
                    let set = kv.set_with_receipt(&op, format!("pipeline/s1149/{i}"), "v");
                    if let Ok(Err(e)) = tokio::time::timeout(WRITE_GIVE_UP, set).await {
                        *failed.lock().unwrap() = Some(format!("set_with_receipt: {e}"));
                        return;
                    }
                }
                writes.lock().unwrap().push((t, t.elapsed()));
                count.fetch_add(1, Ordering::Relaxed);
                i += 1;
            }
        })
    };
    poll("A's writer has written", &failed, || count.load(Ordering::Relaxed) >= 10).await;

    // Stop C while A writes. The window opens when A's peer table first lacks C.
    c.shutdown_with_timeout(Duration::from_secs(5)).await;
    drop(c);
    poll("A drops C", &failed, || !a.peers().contains(&id(pc))).await;
    let gone = Instant::now();
    // C stays down for two of A's reconnect backoffs (the scenario's downtime, not a wait for a condition): A's writer
    // to C fails its dials and backs off meanwhile.
    poll("C has been away two reconnect backoffs", &failed, || gone.elapsed() >= Duration::from_secs(2 * BACKOFF_SECS)).await;
    let c2 = Arc::new(GossipAgent::new(id(pc), cfg(pc, vec![id(pa), id(pb)])));
    c2.start().await.unwrap();
    poll("A sees C again", &failed, || a.peers().contains(&id(pc))).await;
    let back = Instant::now();
    poll("C rejoins A and B", &failed, || peered(&a, &c2) && peered(&b, &c2)).await;
    let before = count.load(Ordering::Relaxed);
    poll("C receives A's writes by anti-entropy", &failed, || c2.kv().get("pipeline/s1149/0").is_some()).await;
    poll("A keeps writing after the rejoin", &failed, || count.load(Ordering::Relaxed) >= before + 20).await;
    stop.store(true, Ordering::Release);
    writer.await.unwrap();
    lateness.join().unwrap();
    tasks_lateness.abort();

    let writes = writes.lock().unwrap().clone();
    // The writes that overlap the window: started before C was back, finished after C was gone.
    let in_window: Vec<_> = writes.iter().filter(|(t, d)| *t < back && *t + *d > gone).copied().collect();
    let window = back - gone;
    let late = late.lock().unwrap().clone();
    // Only what is more than a timer's own slack.
    let held = held.lock().unwrap().clone();
    let during = |(t, d): &(Instant, Duration), probe: &[(Instant, Duration)]| -> Duration { probe.iter().filter(|(l, o)| *l < *t + *d && *l + *o > *t && *o >= Duration::from_millis(100)).map(|(_, o)| *o).sum() };
    let late_by = |w: &(Instant, Duration)| during(w, &late);
    // What a write took beside what the machine held everybody for.
    let own = |w: &(Instant, Duration)| w.1.saturating_sub(late_by(w));
    let worst_in_window = in_window.iter().map(own).max().unwrap_or_default();
    let worst = writes.iter().map(own).max().unwrap_or_default();
    let mut slowest = writes.clone();
    slowest.sort_by_key(|(_, d)| std::cmp::Reverse(*d));
    for w in slowest.iter().take(4) {
        let nth = writes.iter().position(|x| x.0 == w.0).unwrap();
        eprintln!("#1149: write {nth} ({}) took {:?}, {:?} after C was gone, {:?} after it was back; meanwhile a thread was late by {:?}, a task by {:?}",
            if nth % 2 == 0 { "gateway" } else { "library" }, w.1, w.0.saturating_duration_since(gone), w.0.saturating_duration_since(back), late_by(w), during(w, &held));
    }
    eprintln!("#1149: slow waits {}, timed out {}", a.system_stats().local_write_slow_waits, a.system_stats().local_write_wait_timeouts);
    eprintln!(
        "#1149: {} writes on A, {} in the {window:?} window A lacked C; slowest there {worst_in_window:?}, overall {worst:?}",
        writes.len(), in_window.len()
    );
    assert!(window >= Duration::from_secs(BACKOFF_SECS), "A lacked C only {window:?}, under one reconnect backoff");
    assert!(in_window.len() >= 10, "only {} writes overlapped the window: it tests nothing", in_window.len());
    assert!(worst_in_window < SLOWEST_WRITE,
            "a write on A took {worst_in_window:?} while A lacked C (bound {SLOWEST_WRITE:?})");
    assert!(worst < SLOWEST_WRITE, "a write on A took {worst:?} across C's restart (bound {SLOWEST_WRITE:?})");

    for n in [&a, &b, &c2] {
        n.shutdown_with_timeout(Duration::from_secs(5)).await;
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// **A receipt write's slow WAL ack is counted and logged, naming the wait** (#1149's diagnostics; `local_wait::WaitLog`).
/// A node with no persistence is handed a stand-in WAL writer that holds this write's acknowledgement past
/// [`SLOW_WAIT`](mycelium_core::local_wait::SLOW_WAIT) — the planted slow ack — and answers every other record at once.
/// Counted for `wal_ack`, and not for `shard_room` (that queue had room), nor as a wait that ran out.
/// Seen failing with the comparison planted ten times higher (nothing was counted).
#[tokio::test]
async fn a_slow_wal_ack_on_the_receipt_path_is_logged_by_name() {
    use mycelium_core::local_wait::{LocalWait, SLOW_WAIT};
    use mycelium_core::persistence::{WalHandle, WalMsg};
    const KEY: &str = "s1149/slow-ack";
    let a = GossipAgent::new(id(alloc_port()), GossipConfig::default());
    let (tx, mut rx) = tokio::sync::mpsc::channel::<WalMsg>(64);
    assert!(a.task_ctx.wal.set(Arc::new(WalHandle::from_parts(tx, SyncMode::Flush))).is_ok());
    let stand_in = tokio::spawn(async move {
        while let Some(m) = rx.recv().await {
            if let WalMsg::Append { entry, ack: Some(ack), .. } = m {
                if &*entry.key == KEY {
                    // The planted slow ack: held past the threshold, then answered.
                    tokio::time::sleep(SLOW_WAIT + Duration::from_millis(200)).await;
                }
                let _ = ack.send(Ok(()));
            }
        }
    });
    let op = mycelium_core::receipt::OperationId::generate(a.node_id());
    let r = a.kv().set_with_receipt(&op, KEY, "v").await.expect("the write is answered");
    assert_eq!(r.local_durability.tag(), "buffered", "the receipt is unchanged by the warn");
    let wal = a.task_ctx.wal.get().unwrap();
    assert_eq!((wal.waits().slow(LocalWait::WalAck), wal.waits().unlogged(LocalWait::WalAck)), (1, 0), "the slow ack is counted and logged");
    assert_eq!(a.task_ctx.gossip_txs.waits().slow(LocalWait::ShardRoom), 0, "a wait that was not slow was counted");
    assert_eq!((a.system_stats().local_write_slow_waits, a.system_stats().local_write_wait_timeouts), (1, 0));
    stand_in.abort();
}
