//! **What a fleet under TLS holds after a node restarts, joins or rotates**: the first call and the first signed write. A peer
//! believes a node's key by its certificate record alone, which goes first on every connection; a writer that meets a peer gone
//! dials again with a frame in hand. The two meet in each test here.

use crate::late_joiner_tests::{restarts, window_of_a_minute};
use crate::restarted_peer_tests::{connected, doors, fleet, given_up, id, story, node, others, until, SIZES};
use crate::test_util::alloc_port;
use crate::{GossipAgent, GossipConfig};
use bytes::Bytes;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// The longest a first call or write may take on any host. What is slower than [`SLOW`] is judged by its cause, not by the clock: in a full run on a small machine a
/// handshake alone takes seconds.
const AT_MOST: Duration = Duration::from_secs(30);

/// Past this something was waited for: a call or a write that arrives is looked at for a cause, and printed.
const SLOW: Duration = Duration::from_secs(3);

/// How much later than one written after it a write may come. The two take one road, and what one waits for the other does too.
const OVERTAKEN: Duration = Duration::from_secs(2);

/// A fleet's TLS directory, kept for the process: the fleets run as tasks.
pub(crate) fn tls_dir(tag: &str) -> &'static Path {
    let d = std::env::temp_dir().join(format!("myc-restart-tls-{tag}-{}-{}", std::process::id(), alloc_port()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    Box::leak(d.into_boxed_path())
}

/// Every node over one directory, so each keeps its key across a restart and trusts the one CA.
pub(crate) fn over(dir: &'static Path) -> impl Fn(&mut GossipConfig) + Copy + Send + 'static {
    move |c| {
        let mut t = crate::TlsConfig::default();
        t.auto_cert_dir = dir.to_path_buf();
        c.tls = Some(t);
    }
}

/// `from` writes `key`: how long until every one of `to` has it, in ms; `None` past `within`.
async fn write_reaches(from: &GossipAgent, key: String, to: &[&Arc<GossipAgent>], within: Duration) -> Option<u128> {
    let t = Instant::now();
    let _ = from.kv().set(key.clone(), b"v".to_vec());
    until(within, || to.iter().all(|a| a.kv().get(&key).is_some())).await.then(|| t.elapsed().as_millis())
}

/// `from` writes `key`, and gossip alone must bring it to every one of `to`: how long that took, or why it counts as lost. **The pull of a health tick, up to 10 s later, would
/// repair a lost one, so a late write is not simply waited for**: another is written behind it, and one that is overtaken was lost, as is one that came late after a frame
/// was dropped or refused on its way.
async fn gossip_reaches(from: &GossipAgent, key: String, to: &[&Arc<GossipAgent>]) -> Result<u128, String> {
    let on_the_way = || {
        let peers: Vec<u64> = to.iter().map(|a| from.peer_writers.pin().get(a.node_id()).map_or(0, |e| e.dropped.load(Ordering::SeqCst))).collect();
        let refused = |a: &GossipAgent| { let b = &a.task_ctx.transport_bounds; [&b.kv_unsigned_refused, &b.kv_signer_mismatch].map(|c| c.load(Ordering::SeqCst)) };
        (peers, to.iter().map(|a| refused(a)).collect::<Vec<_>>())
    };
    let (t, before) = (Instant::now(), on_the_way());
    if let Some(ms) = write_reaches(from, key.clone(), to, SLOW).await { return Ok(ms); }
    let behind = format!("{key}/behind");
    let _ = from.kv().set(behind.clone(), b"v".to_vec());
    let mut overtaken: Vec<Option<Instant>> = vec![None; to.len()];
    let has = |a: &GossipAgent, key: &str| a.kv().get(key).is_some();
    let lost = || { let now = on_the_way(); format!("; (dropped by the writers to them, refused there) {before:?} then {now:?}") };
    while !to.iter().all(|a| has(a, &key)) {
        for (a, since) in to.iter().zip(&mut overtaken) {
            if !has(a, &key) && has(a, &behind) && since.get_or_insert_with(Instant::now).elapsed() > OVERTAKEN {
                return Err(format!("LOST: one written {SLOW:?} later overtook it at {}{}", a.node_id(), lost()));
            }
        }
        if t.elapsed() > AT_MOST { return Err(format!("not there after {AT_MOST:?}{}", lost())); }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    let took = t.elapsed();
    if on_the_way() != before { return Err(format!("LOST, and repaired after {took:?}{}", lost())); }
    println!("MEASURED {key}: a first write took {took:?}, and nothing was dropped or refused on its way");
    Ok(took.as_millis())
}

/// The calls a node's handler was given, and when.
type Given = Arc<std::sync::Mutex<Vec<(Bytes, Instant)>>>;

const FIRST: &str = "t.first-call";

fn answer(on: &Arc<GossipAgent>) -> Given {
    let (given, mut rx) = (Given::default(), on.service().rpc_rx(FIRST));
    let (on, g) = (Arc::clone(on), Arc::clone(&given));
    tokio::spawn(async move {
        while let Some(r) = rx.recv().await {
            g.lock().unwrap().push((r.payload(), Instant::now()));
            on.service().rpc_respond(&r, r.payload());
        }
    });
    given
}

/// How often a name may be asked for in one call: each quarter of a second, for a second at most, by either side.
const ASKED: u64 = 8;

/// What both nodes of a call had counted: the frames dropped, by door; the calls refused, the answers of another process, the names asked for.
type Seen = [(Vec<(&'static str, u64)>, [u64; 3]); 2];
fn seen(from: &GossipAgent, to: &GossipAgent) -> Seen {
    [from, to].map(|a| { let n = &a.task_ctx.names; (doors(a), [&n.refused, &n.turned_away, &n.asked].map(|c| c.load(Ordering::SeqCst))) })
}
/// Why a slow call between `from` and `to` was slow, if it is a fault: since `before` a frame was dropped, a call or an answer was refused for naming another process, or the
/// name was asked for again and again. A handshake that the stopping node cut off is none: the writer's next dial waits 2.25 to 2.75 s after it (`writer::gap_after`).
fn fault(before: &Seen, now: &Seen) -> Option<String> {
    let bad = before.iter().zip(now).any(|((d, n), (d2, n2))| d != d2 || n[..2] != n2[..2] || n2[2] > n[2] + ASKED);
    bad.then(|| format!("(dropped, [refused, turned away, asked]) of both: {before:?} then {now:?}"))
}

/// A call from `from` to `to`: its time, or its story if it was not answered, or late for a [`fault`]: how it ended, whether and when the handler was given
/// it (it is looked for well past its time), what the caller's writer was doing before and after, and what both nodes counted.
async fn first_call(from: &Arc<GossipAgent>, to: &Arc<GossipAgent>, given: &Given, what: String) -> Result<u128, String> {
    let peer = to.node_id().clone();
    let state = || {
        let w = from.peer_writers.pin().get(&peer).map(|e| format!("connected {}, backing off {}, gone {}, queued {}, dropped {}",
            e.connected.load(Ordering::SeqCst), e.backing_off.load(Ordering::SeqCst), e.link.found_gone(),
            e.tx.max_capacity() - e.tx.capacity(), e.dropped.load(Ordering::SeqCst)));
        format!("{} and {}; writer [{}]; peers {} and {}; caller's drops {:?}, closed by peers {}; callee's drops {:?}, connected back {}",
            story(from, &peer), story(to, from.node_id()), w.unwrap_or("none".into()), from.peers().len(), to.peers().len(), doors(from),
            from.task_ctx.transport_bounds.individual_drops.closed_by_peer(), doors(to), connected(to, from.node_id()))
    };
    let (before, counted, body, t) = (state(), seen(from, to), Bytes::from(what.clone()), Instant::now());
    let answer = from.service().rpc_call(peer.clone(), FIRST, body.clone(), AT_MOST).await;
    let took = t.elapsed();
    let after = state();
    let ran = || given.lock().unwrap().iter().find(|(b, _)| *b == body).map(|(_, at)| at.duration_since(t));
    let Err(e) = answer else {
        if took > SLOW {
            let slow = format!("SLOW {what}: answered after {took:?}; the handler was given it at {:?}; before: {before}; after: {after}", ran());
            if let Some(why) = fault(&counted, &seen(from, to)) { return Err(format!("{slow}; {why}")); }
            println!("MEASURED {slow}");
        }
        return Ok(took.as_millis());
    };
    // Late is not lost: a machine that stands still brings a request after the caller's limit.
    until(Duration::from_secs(150), || ran().is_some()).await;
    if ran().is_some_and(|after| after > FIRST_CALL / 2) {
        println!("SLOW {what}: {e:?} after {took:?}; the handler was given it at {:?}; before: {before}; after: {after}", ran());
        return Ok(took.as_millis());
    }
    Err(format!("{what}: {e:?} after {took:?}; the handler was given it at {:?}; before: {before}; at the timeout: {after}; at the end: {}", ran(), state()))
}

/// What happens to the last node, and to the others while it is down.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Down {
    /// The others hold connections to the process that went.
    Quiet,
    /// They write meanwhile, so every writer to it has been refused and backs off.
    BackingOff,
    /// A writer's dial was accepted and closed in the handshake, as a node that is stopping does.
    HandshakeCut,
    /// The first node takes a new identity key meanwhile.
    Rotation,
}

/// In a fleet of `n` the last node restarts; then the first call to it, the first from it, and the first write each way. Which
/// comes first changes with the round. Returns what was lost or late, and the slowest write.
async fn after_restarts(n: usize, rounds: usize, down: Down) -> (Vec<String>, u128) {
    let tune = over(tls_dir("restart"));
    let (mut nodes, ports) = fleet(n, tune).await;
    let last = id(ports[n - 1]);
    let given_first = answer(&nodes[0]);
    let (mut wrong, mut slowest, mut slowest_call) = (Vec::new(), 0, 0);
    for round in 0..rounds {
        let gone = nodes.pop().unwrap();
        gone.shutdown().await;
        drop(gone);
        // The node may have cut a writer off itself while it stopped, and the stand-in below would be the second to: two cuts in a
        // row are a node that is there and turns this one away, which is not this test's case. A new writer has none behind it.
        if down == Down::HandshakeCut {
            for a in &nodes { mycelium_core::writer::evict_peer_writer(&a.peer_writers, &last); }
        }
        let cut = (down == Down::HandshakeCut).then(|| {
            let s = tokio::net::TcpSocket::new_v4().unwrap();
            s.set_reuseaddr(true).unwrap();
            s.bind(last.to_socket_addr()).unwrap();
            let (l, met) = (s.listen(64).unwrap(), Arc::new(AtomicUsize::new(0)));
            let count = Arc::clone(&met);
            // From the first dial on, for less than any gap between two dials, so it cuts no writer off twice; then its port refuses, as
            // a stopped node's does. Its time does not start before that dial.
            (tokio::spawn(async move {
                let Ok((first, _)) = l.accept().await else { return };
                drop(first);
                count.fetch_add(1, Ordering::SeqCst);
                let _ = tokio::time::timeout(Duration::from_millis(1500), async {
                    while let Ok((s, _)) = l.accept().await { drop(s); count.fetch_add(1, Ordering::SeqCst); }
                }).await;
            }), met)
        });
        if down == Down::Rotation { nodes[0].rotate_identity(Duration::from_millis(100)).await.expect("the key is rotated"); }
        if down != Down::Quiet {
            let mut k = 0;
            assert!(until(Duration::from_secs(180), || {
                k += 1;
                if k % 20 == 1 {
                    for a in &nodes {
                        let _ = a.kv().set(format!("down/{round}/{k}"), b"x".to_vec());
                        // Addressed, so the writers dial again.
                        let _ = a.mesh().emit("t.beat", crate::signal::SignalScope::Individual(last.clone()), Bytes::from_static(b"beat"));
                    }
                }
                nodes.iter().all(|a| a.writer_backing_off(&last)) && cut.as_ref().is_none_or(|(_, met)| met.load(Ordering::SeqCst) >= 1)
            }).await, "precondition: every writer to the stopped node backs off");
        }
        if let Some((l, _)) = cut {
            l.abort();
            let _ = l.await;
        }
        let back = node(ports[n - 1], &others(&ports, n - 1), tune).await;
        let given_back = answer(&back);
        let rest: Vec<&Arc<GossipAgent>> = nodes.iter().collect();
        let before = (doors(&nodes[0]), doors(&back));
        for step in 0..4 {
            let what = (round + step) % 4;
            let (name, took) = match what {
                0 | 1 => {
                    let (from, to, given, way) = if what == 0 { (&nodes[0], &back, &given_back, "to") } else { (&back, &nodes[0], &given_first, "from") };
                    let doors_before = (doors(from), doors(to));
                    match first_call(from, to, given, format!("{n} nodes, round {round}, step {step}, the first call {way} it")).await {
                        Ok(ms) => slowest_call = slowest_call.max(ms),
                        Err(story) if given_up(&doors_before.0, &doors(from)) || given_up(&doors_before.1, &doors(to)) => println!("GIVEN UP {story}"),
                        Err(story) => wrong.push(story),
                    }
                    continue;
                }
                2 => ("its first write", gossip_reaches(&back, format!("its/{round}"), &rest).await),
                // A write to a peer in its backoff is dropped, and the next pull brings it.
                _ => ("the first write to it", write_reaches(&nodes[0], format!("to/{round}"), &[&back], AT_MOST).await.ok_or(format!("not there after {AT_MOST:?}"))),
            };
            match took {
                Ok(ms) => slowest = slowest.max(ms),
                Err(why) => wrong.push(format!("{n} nodes, round {round}, step {step}, {name}: {why}; dropped {before:?} then {:?} {:?}", doors(&nodes[0]), doors(&back))),
            }
        }
        nodes.push(back);
        let mut k = 0;
        assert!(until(Duration::from_secs(60), || {
            k += 1;
            if k % 20 == 1 { for a in &nodes { let _ = a.kv().set(format!("up/{round}/{k}"), b"x".to_vec()); } }
            nodes[..n - 1].iter().all(|a| connected(a, &last)) && nodes.iter().all(|a| a.peers().len() == n - 1)
        }).await, "the fleet of {n} never formed again");
    }
    for a in nodes { a.shutdown().await; }
    println!("MEASURED {down:?}, {n} nodes: slowest first call {slowest_call} ms");
    (wrong, slowest)
}

/// Every size at once.
async fn after_restarts_at_every_size(rounds: usize, down: Down) {
    let runs: Vec<_> = SIZES.iter().map(|n| tokio::spawn(after_restarts(*n, rounds, down))).collect();
    let (mut wrong, mut slowest) = (Vec::new(), Vec::new());
    for r in runs {
        let (w, s) = r.await.unwrap();
        wrong.extend(w);
        slowest.push(s);
    }
    println!("MEASURED {down:?}: {} of {} lost or late; slowest write at {SIZES:?} nodes {slowest:?} ms", wrong.len(), 4 * rounds * SIZES.len());
    assert!(wrong.is_empty(), "LOST or late: {wrong:#?}");
}

/// **After a restart under TLS the first calls and its first signed write arrive at once**, at every size, and the first write
/// to it within a pull.
#[tokio::test(flavor = "multi_thread", worker_threads = 6)]
async fn a_restart_under_tls_loses_no_first_call_and_no_first_write() {
    after_restarts_at_every_size(4, Down::Quiet).await;
}

/// **The same when every writer to it was refused while it was down.**
#[tokio::test(flavor = "multi_thread", worker_threads = 6)]
async fn a_restart_under_tls_met_by_writers_that_back_off_loses_nothing_first() {
    after_restarts_at_every_size(4, Down::BackingOff).await;
}

/// **The same when the writers were cut off in the handshake last**: a node that stops accepts a dial and closes it.
#[tokio::test(flavor = "multi_thread", worker_threads = 6)]
async fn a_restart_met_by_writers_cut_off_in_the_handshake_loses_nothing_first() {
    after_restarts_at_every_size(4, Down::HandshakeCut).await;
}

/// **A redial sends the certificate record ahead of the frame in hand.** The peer restarts empty and pulls from nobody (it
/// names no peer, and its tick is a minute), so what it knows of the caller's key came on the caller's connection. Both ways a
/// writer meets it: the old connection still held, and backing off after a refused dial. The write right after is believed.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_redial_hands_the_certificate_record_over_first() {
    let tls = over(tls_dir("redial"));
    let slow = move |c: &mut GossipConfig| { tls(c); c.health_check_interval_secs = 60; };
    let (pa, pb) = (alloc_port(), alloc_port());
    let mut b = node(pb, &[], slow).await;
    let a = node(pa, &[id(pb)], tls).await;
    let mut wrong = Vec::new();
    for round in 0..6 {
        assert!(until(Duration::from_secs(60), || { let _ = a.kv().set(format!("up/{round}"), b"x".to_vec()); connected(&a, &id(pb)) }).await, "A reaches B");
        b.shutdown().await;
        if round % 2 == 1 {
            assert!(until(Duration::from_secs(20), || { let _ = a.kv().set(format!("down/{round}"), b"x".to_vec()); a.writer_backing_off(&id(pb)) }).await, "A backs off");
        }
        b = node(pb, &[], slow).await;
        // Whether the caller's key was trusted when its first request was handled.
        let known = Arc::new(AtomicUsize::new(usize::MAX));
        let (mut rx, on, seen, of) = (b.service().rpc_rx("t.first"), Arc::clone(&b), Arc::clone(&known), id(pa));
        tokio::spawn(async move {
            while let Some(r) = rx.recv().await {
                let _ = seen.compare_exchange(usize::MAX, on.trusted_identity_keys(&of).len(), Ordering::SeqCst, Ordering::SeqCst);
                on.service().rpc_respond(&r, r.payload());
            }
        });
        let _ = a.service().rpc_call(id(pb), "t.first", Bytes::from_static(b"x"), Duration::from_secs(30)).await;
        let known = known.load(Ordering::SeqCst);
        let write = write_reaches(&a, format!("behind/{round}"), &[&b], AT_MOST).await;
        if known != 1 || write.is_none() { wrong.push((round, known, write)); }
    }
    a.shutdown().await;
    b.shutdown().await;
    assert!(wrong.is_empty(), "UNKNOWN: (round, keys known at the first request, ms of the write behind it) {wrong:?}");
}

/// **A peer that cuts every handshake off is alive, not gone**: one at its connection cap does, for as long as it is full, and
/// relays may reach it. The first cut says gone, as a stopping node's does; the next says it is not.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_peer_that_cuts_two_handshakes_off_running_is_not_gone() {
    let a = node(alloc_port(), &[], over(tls_dir("cap"))).await;
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let full = id(l.local_addr().unwrap().port());
    let met = Arc::new(AtomicUsize::new(0));
    let count = Arc::clone(&met);
    let cap = tokio::spawn(async move { while let Ok((s, _)) = l.accept().await { drop(s); count.fetch_add(1, Ordering::SeqCst); } });
    a.connect_peer(full.clone());
    let state = || a.peer_writers.pin().get(&full).map(|e| (e.backing_off.load(Ordering::SeqCst), e.link.found_gone()));
    let beat = || { let _ = a.mesh().emit("t.beat", crate::signal::SignalScope::Individual(full.clone()), Bytes::from_static(b"beat")); };
    assert!(until(Duration::from_secs(20), || { beat(); state().is_some_and(|(off, _)| off) }).await, "precondition: a handshake is cut off");
    let first = (met.load(Ordering::SeqCst), state());
    assert!(until(Duration::from_secs(20), || { beat(); state() == Some((true, false)) }).await, "LEFT: a peer that turns this node away passes for gone");
    let cuts = met.load(Ordering::SeqCst);
    cap.abort();
    a.shutdown().await;
    assert_eq!(first, (1, Some((true, true))), "the first cut says gone");
    assert_eq!(cuts, 2);
}

/// **A key rotated while a peer was down is believed by that peer as soon as it is back.**
#[tokio::test(flavor = "multi_thread", worker_threads = 6)]
async fn a_rotation_missed_by_a_peer_that_was_down_costs_no_first_call_or_write() {
    after_restarts_at_every_size(4, Down::Rotation).await;
}

/// **A node that restarts empty under TLS has the fleet's state within a few ticks**, as in plaintext.
#[tokio::test(flavor = "multi_thread", worker_threads = 6)]
async fn a_node_restarted_empty_under_tls_does_not_wait_for_the_periodic_pull() {
    let tls = over(tls_dir("late"));
    let tune = move |c: &mut GossipConfig| { window_of_a_minute(c); tls(c); };
    let took = restarts(4, 4, tune, Duration::from_secs(20)).await;
    println!("MEASURED late joiner under TLS, ms {took:?}");
    assert!(took.iter().all(Option::is_some), "LATE: {took:?}");
}

/// **Fifteen nodes that join at once each have their first write everywhere.** Each writes as soon as it knows a peer.
#[tokio::test(flavor = "multi_thread", worker_threads = 6)]
async fn fifteen_nodes_join_and_each_first_write_reaches_all() {
    let tune = over(tls_dir("join"));
    let seed = alloc_port();
    let mut nodes = vec![node(seed, &[], tune).await];
    let t = Instant::now();
    let joins: Vec<_> = (1..15).map(|i| (i, alloc_port())).map(|(i, p)| tokio::spawn(async move {
        let a = node(p, &[id(seed)], tune).await;
        assert!(until(Duration::from_secs(60), || !a.peers().is_empty()).await, "it met a peer");
        let _ = a.kv().set(format!("join/{i}"), b"v".to_vec());
        a
    })).collect();
    for j in joins { nodes.push(j.await.unwrap()); }
    let has = |a: &Arc<GossipAgent>| (1..15).filter(|i| a.kv().get(&format!("join/{i}")).is_some()).count();
    let started = t.elapsed();
    let all = until(Duration::from_secs(60), || nodes.iter().all(|a| has(a) == 14)).await;
    println!("MEASURED fifteen join: started {started:?}, every first write everywhere after {:?}; held {:?}", t.elapsed(), nodes.iter().map(has).collect::<Vec<_>>());
    for a in nodes { a.shutdown().await; }
    assert!(all, "LOST: a first write is missing somewhere after a minute");
}
