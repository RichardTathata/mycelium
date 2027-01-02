//! **A call in more than one copy is run by the process it names** (`mycelium_core::process`), from the wire to the caller's answer. The gate under
//! restarts is in `restarted_peer_tests`.

use crate::agent::rpc::RpcError;
use crate::framing::WireMessage;
use crate::restarted_peer_tests::{id, node, others, send, serve, until, ECHO};
use crate::signal::SignalScope;
use crate::test_util::alloc_port;
use crate::{GossipAgent, NodeId};
use bytes::Bytes;
use mycelium_core::process::{PROCESS_ASK, PROCESS_IS};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

/// A signal to one node, as a relay passes it on.
fn signal(to_node: &NodeId, from_node: &NodeId, nonce: u64, to: u64, kind: &str, payload: &'static [u8]) -> WireMessage {
    WireMessage::Signal {
        ttl: 3, nonce, from: 0xF0, to, sender: from_node.clone(), scope: SignalScope::Individual(to_node.clone()),
        kind: Arc::from(kind), payload: Bytes::from_static(payload), hlc_seq: None,
    }
}

/// **The reader refuses what is for another process, answers once with its own name, and answers a question.** The caller is a socket, so each
/// frame is the test's.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_call_for_another_process_is_refused_with_this_ones_name() {
    let b = node(alloc_port(), &[], |_| {}).await;
    let served = Arc::new(AtomicUsize::new(0));
    serve(&b, &served);
    let (caller, me) = (id(alloc_port()), b.node_id().clone());
    let listener = tokio::net::TcpListener::bind(caller.to_socket_addr()).await.unwrap();
    let mut out = tokio::net::TcpStream::connect(me.to_socket_addr()).await.unwrap();
    send(&mut out, &WireMessage::Ping { sender: caller.clone(), known_peers: Vec::new() }).await;
    let (tx, mut answers) = tokio::sync::mpsc::unbounded_channel();
    let reading = tokio::spawn(async move {
        loop {
            let (mut s, _) = listener.accept().await.unwrap();
            let tx = tx.clone();
            tokio::spawn(async move {
                let mut buf = bytes::BytesMut::new();
                while crate::framing::read_frame(&mut s, &mut buf).await.is_ok() {
                    if let Ok(WireMessage::Signal { kind, payload, from, to, .. }) = mycelium_core::codec::decode_wire(&buf) { let _ = tx.send((kind, payload, from, to)); }
                }
            });
        }
    });
    let mine = b.task_ctx.names.mine();
    const CALL: &[u8] = b"\x01\0\0\0\0\0\0\0hello";
    // Two relays' copies of a call for another process, then one that names this one, then one with no name.
    for (nonce, to) in [(1, mine ^ 1), (1, mine ^ 1), (2, mine), (3, 0)] { send(&mut out, &signal(&me, &caller, nonce, to, ECHO, CALL)).await; }
    send(&mut out, &signal(&me, &caller, 4, 0, PROCESS_ASK, b"")).await;
    // Made-up senders that name no process: a refusal is owed to each, and no question goes out for it.
    for p in 1..=50u64 { send(&mut out, &match signal(&me, &id(40_000 + p as u16), 100 + p, mine ^ 1, ECHO, CALL) {
        WireMessage::Signal { ttl, nonce, to, sender, scope, kind, payload, hlc_seq, .. } => WireMessage::Signal { ttl, nonce, from: 0, to, sender, scope, kind, payload, hlc_seq },
        m => m,
    }).await; }
    assert!(until(Duration::from_secs(20), || b.task_ctx.names.refused.load(Ordering::Relaxed) == 52).await);
    let asked = b.task_ctx.names.asked.load(Ordering::Relaxed);
    let mut got = Vec::new();
    while let Ok(Some(a)) = tokio::time::timeout(Duration::from_secs(if got.len() < 4 { 20 } else { 1 }), answers.recv()).await { got.push(a); }
    let runs = served.load(Ordering::SeqCst);
    reading.abort();
    b.shutdown().await;
    assert_eq!(runs, 2, "TWICE: a call for another process was run");
    assert_eq!(asked, 0, "a made-up sender drew a question");
    let is: Vec<&Bytes> = got.iter().filter(|a| &*a.0 == PROCESS_IS).map(|a| &a.1).collect();
    assert_eq!(got.len(), 4, "two replies, one refusal for the two copies, one answer to the question: {got:?}");
    assert_eq!((&is[0][..8], &is[1][..8]), (&CALL[..8], &[0; 8][..]), "the refusal says which call, the answer to a question none");
    assert!(got.iter().all(|a| (a.2, a.3) == (mine, 0xF0)), "each names both processes: {got:?}");
}

/// Four nodes, the last outside the first one's forwarding set for as long as the guard lives: the first's calls to it go by two relays.
pub(crate) async fn by_relays(tune: impl Fn(&mut crate::GossipConfig) + Copy) -> (Vec<Arc<GossipAgent>>, Vec<u16>, tokio::task::JoinHandle<()>) {
    let ports: Vec<u16> = (0..4).map(|_| alloc_port()).collect();
    let mut nodes = Vec::new();
    for i in 0..4 { nodes.push(node(ports[i], &others(&ports, i), |c| {
        // The first tick of each at its start and the next a minute on: a tick redraws the forwarding set, and the target could stand in it for a moment.
        (c.health_check_interval_secs, c.health_check_max_jitter_ms) = (60, 50);
        tune(c)
    }).await); }
    assert!(until(Duration::from_secs(60), || nodes.iter().all(|a| a.peers().len() == 3)).await, "the fleet never formed");
    let (a, last) = (Arc::clone(&nodes[0]), id(ports[3]));
    let set: Arc<[NodeId]> = vec![id(ports[1]), id(ports[2])].into();
    // No direct link either: the target refuses this node alone.
    let dial = mycelium_core::writer::test_dial_key(&a.task_ctx.kv_state.dropped_frames, last.as_str());
    mycelium_core::writer::TEST_DIAL_TO.pin().insert(dial, id(crate::test_util::refusing_port()).to_socket_addr());
    mycelium_core::writer::evict_peer_writer(&a.peer_writers, &last);
    let keeper = tokio::spawn(async move { loop {
        a.peer_list_tx.send_if_modified(|l| **l != *set && { *l = Arc::clone(&set); true });
        tokio::time::sleep(Duration::from_millis(5)).await;
    } });
    (nodes, ports, keeper)
}

async fn try_call(from: &GossipAgent, to: &NodeId, within: Duration) -> Result<Bytes, RpcError> {
    from.service().rpc_call(to.clone(), ECHO, Bytes::from_static(b"x"), within).await
}

/// **A caller with an old name is told, and not made to wait**: its call is not run, it hears at once that the callee restarted, and its next call is
/// answered. The library does not send the first again.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_call_under_the_last_processs_name_is_unknown_at_once_and_the_next_is_answered() {
    let (nodes, ports, keeper) = by_relays(|_| {}).await;
    let (last, served) = (id(ports[3]), Arc::new(AtomicUsize::new(0)));
    serve(&nodes[3], &served);
    let a = &nodes[0];
    let first = until_answered(a, &last).await;
    let ran = served.load(Ordering::SeqCst);
    // As if the node had restarted since: the record that says otherwise has not come.
    a.task_ctx.names.answered(&last, 0xDEAD, u64::MAX);
    let t = std::time::Instant::now();
    let refused = try_call(a, &last, Duration::from_secs(20)).await;
    let took = t.elapsed();
    let runs = served.load(Ordering::SeqCst) - ran;
    let next = try_call(a, &last, Duration::from_secs(20)).await;
    let turned_away = a.task_ctx.names.turned_away.load(Ordering::Relaxed);
    keeper.abort();
    for n in nodes { n.shutdown().await; }
    assert!(first, "precondition: calls by relays are answered");
    assert_eq!((refused, runs), (Err(RpcError::CalleeRestarted), 0), "TWICE: a call for another process was run");
    assert!(took < Duration::from_secs(10), "it waited: {took:?}");
    assert!(next.is_ok(), "LOST: the call after it: {next:?}");
    assert!(turned_away >= 1);
}

async fn until_answered(a: &GossipAgent, to: &NodeId) -> bool {
    for _ in 0..20 { if try_call(a, to, Duration::from_secs(2)).await.is_ok() { return true; } }
    false
}

/// **A caller that knows no name asks, and its call is answered**; it asks once for many calls at a time.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_caller_that_knows_no_name_asks_first() {
    let (nodes, ports, keeper) = by_relays(|_| {}).await;
    let (last, served) = (id(ports[3]), Arc::new(AtomicUsize::new(0)));
    serve(&nodes[3], &served);
    let a = &nodes[0];
    let ready = until_answered(a, &last).await;
    let asked = || a.task_ctx.names.asked.load(Ordering::Relaxed);
    let (mut questions, mut lost) = (0, Vec::new());
    // Once more if the name was heard in the moment between: any late signal of the callee's tells it.
    for _ in 0..10 {
        // The record goes, and what it was told.
        let _ = a.kv().delete(format!("sys/process/{last}"));
        a.task_ctx.names.forget(&last);
        let before = asked();
        let mut calls = tokio::task::JoinSet::new();
        for _ in 0..16 { let (a, last) = (Arc::clone(a), last.clone()); calls.spawn(async move { try_call(&a, &last, Duration::from_secs(10)).await }); }
        lost.extend(calls.join_all().await.into_iter().filter_map(Result::err));
        questions = asked() - before;
        if questions > 0 { break; }
    }
    keeper.abort();
    for n in nodes { n.shutdown().await; }
    assert!(ready, "precondition: calls by relays are answered");
    assert!(lost.is_empty(), "LOST: {lost:?}");
    assert!((1..=8).contains(&questions), "{questions} questions for sixteen calls at once");
}

/// **Two starts of one node are two processes**, and each writes its own record.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_node_started_again_has_another_name_and_says_so() {
    let (pa, pb) = (alloc_port(), alloc_port());
    let a = node(pa, &[id(pb)], |_| {}).await;
    let mut names = Vec::new();
    let mut heard = Vec::new();
    for _ in 0..3 {
        let b = node(pb, &[id(pa)], |_| {}).await;
        let mine = b.task_ctx.names.mine();
        names.push(mine);
        heard.push(until(Duration::from_secs(30), || mycelium_core::ops::known_process(&a.task_ctx, &id(pb)) == Some(mine)).await);
        b.shutdown().await;
    }
    a.shutdown().await;
    assert_eq!(heard, [true; 3], "its peer still knows the last one");
    names.sort_unstable();
    names.dedup();
    assert_eq!(names.len(), 3);
}

/// **Under `[tls]` a call with no name counts only on its sender's own connection.** C passes on a call of A's to B: with no name it is refused,
/// under B's name it is run. A relay that is honest passes no such call on.
#[cfg(feature = "tls")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_relay_cannot_take_the_name_off_under_tls() {
    use crate::restarted_tls_tests::{over, tls_dir};
    let (nodes, _) = crate::restarted_peer_tests::fleet(3, over(tls_dir("names"))).await;
    let (a, b, c) = (nodes[0].node_id().clone(), &nodes[1], &nodes[2]);
    let served = Arc::new(AtomicUsize::new(0));
    serve(b, &served);
    let mine = b.task_ctx.names.mine();
    // Signed by the caller, as a call is that goes by relays; the signature names B's process.
    let ready = until(Duration::from_secs(20), || mycelium_core::ops::known_process(&nodes[0].task_ctx, b.node_id()) == Some(mine)).await;
    let mut call = 1u64.to_le_bytes().to_vec();
    call.extend_from_slice(&crate::agent::gateway_caller::frame_self(&nodes[0].task_ctx, b.node_id(), ECHO, Bytes::from_static(b"hello")));
    let pass_on = |nonce, to| {
        let frame = match signal(b.node_id(), &a, nonce, to, ECHO, b"") {
            WireMessage::Signal { ttl, nonce, from, to, sender, scope, kind, hlc_seq, .. } => WireMessage::Signal { ttl, nonce, from, to, sender, scope, kind, payload: Bytes::from(call.clone()), hlc_seq },
            m => m,
        };
        mycelium_core::framing::dispatch_gossip_try_send(&c.task_ctx.gossip_txs, frame, c.node_id().id_hash(), mycelium_core::framing::ForwardHint::Individual(b.node_id().clone()),
            &c.task_ctx.kv_state.dropped_frames)
    };
    let refused = || b.task_ctx.names.refused.load(Ordering::Relaxed);
    assert!(pass_on(11, 0));
    let was_refused = until(Duration::from_secs(20), || refused() == 1).await;
    let ran_unnamed = served.load(Ordering::SeqCst);
    assert!(pass_on(12, mine));
    let ran_named = until(Duration::from_secs(20), || served.load(Ordering::SeqCst) == 1).await;
    // To a third node: an honest relay ends it.
    let unnamed = || b.task_ctx.transport_bounds.individual_drops.at(mycelium_core::bounds::IndividualDoor::Unnamed);
    mycelium_core::framing::dispatch_gossip_try_send(&c.task_ctx.gossip_txs, signal(&id(1), &a, 13, 0, ECHO, b""), c.node_id().id_hash(),
        mycelium_core::framing::ForwardHint::All, &c.task_ctx.kv_state.dropped_frames);
    let ended = until(Duration::from_secs(20), || unnamed() == 1).await;
    // The sender's own word, on its own connection.
    let own = try_call(&nodes[0], b.node_id(), Duration::from_secs(20)).await;
    for n in &nodes { n.shutdown().await; }
    assert!(ready, "setup: the caller knows B's name");
    assert!(was_refused && ran_unnamed == 0, "TWICE: a relay took the name off");
    assert!(ran_named, "LOST: a call a relay passed on under the right name");
    assert!(ended, "TWICE: a relay passed on a call with no name");
    assert!(own.is_ok(), "{own:?}");
}

/// **Under `[tls]` only the node itself writes its name.** C writes B's record, with a start later than any: A reads it as absent, and its calls
/// go on. In plaintext a member can do this, and costs calls their answer.
#[cfg(feature = "tls")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_name_another_member_wrote_is_read_as_absent_under_tls() {
    use crate::restarted_tls_tests::{over, tls_dir};
    let (nodes, _) = crate::restarted_peer_tests::fleet(3, over(tls_dir("record"))).await;
    let (a, b, c) = (&nodes[0], &nodes[1], &nodes[2]);
    let known = || mycelium_core::ops::known_process(&a.task_ctx, b.node_id());
    let mine = b.task_ctx.names.mine();
    let key = format!("sys/process/{}", b.node_id());
    // The record itself, not a name heard in passing.
    let own = mycelium_core::ops::process_record(&b.task_ctx);
    let there = until(Duration::from_secs(30), || a.kv().get(&key).as_ref() == Some(&own)).await;
    a.task_ctx.names.forget(b.node_id());
    let read = known();
    // C's word for it: bare, under C's own signature, and B's signature under another name.
    let sig_c = String::from_utf8(mycelium_core::ops::process_record(&c.task_ctx).to_vec()).unwrap().split(' ').nth(2).unwrap().to_string();
    let sig_b = String::from_utf8(own.to_vec()).unwrap().split(' ').nth(2).unwrap().to_string();
    let mut wrong = Vec::new();
    for forged in [format!("{:016x} {}", 7, u64::MAX), format!("{:016x} {} {sig_c}", 7, u64::MAX), format!("{:016x} {} {sig_b}", 7, u64::MAX)] {
        let _ = c.kv().set(key.clone(), forged.clone().into_bytes());
        assert!(until(Duration::from_secs(20), || a.kv().get(&key).is_some_and(|v| v == forged.as_bytes())).await, "the forged record came");
        if known() != Some(mine) { wrong.push(forged); }
        a.task_ctx.names.forget(b.node_id());
        if known() == Some(7) { wrong.push("with nothing known".into()); }
        a.task_ctx.names.heard(b.node_id(), mine);
    }
    let refused = a.task_ctx.names.records_refused.load(Ordering::Relaxed);
    for n in &nodes { n.shutdown().await; }
    assert!(there);
    assert_eq!(read, Some(mine), "the node's own record");
    assert!(wrong.is_empty(), "believed: {wrong:?}");
    assert!(refused >= 3, "SILENT: {refused}");
}

/// **An envelope sent again is run by the process it was sent to first, or by none** (the review of this rule). An answer is not signed: a relay that
/// carried the first copy can make up the refusal `unknown_signer`, on which the caller sends the envelope again. B has restarted meanwhile and a
/// direct link stands, on which a copy with no name would run.
#[cfg(all(feature = "tls", feature = "gateway"))]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_envelope_sent_again_does_not_run_in_the_next_process() {
    use crate::agent::gateway_caller::{call_until_known, frame_self, CallerError};
    use crate::restarted_tls_tests::{over, tls_dir};
    let tune = over(tls_dir("again"));
    let (mut nodes, ports) = crate::restarted_peer_tests::fleet(3, tune).await;
    let b = nodes.remove(1);
    let (a, c, to) = (Arc::clone(&nodes[0]), Arc::clone(&nodes[1]), id(ports[1]));
    assert!(until(Duration::from_secs(30), || mycelium_core::ops::known_process(&a.task_ctx, &to) == Some(b.task_ctx.names.mine())).await, "A knows B's name");
    // B's first process runs the call and goes before it answers.
    let mut rx = b.service().rpc_rx(ECHO);
    let framed = frame_self(&a.task_ctx, &to, ECHO, Bytes::from_static(b"x"));
    let calling = { let (a, to) = (Arc::clone(&a), to.clone()); tokio::spawn(async move { call_until_known(&a.task_ctx, to, Arc::from(ECHO), framed, Duration::from_secs(60), || false).await }) };
    let nonce = tokio::time::timeout(Duration::from_secs(20), rx.recv()).await.unwrap().unwrap().nonce();
    drop(rx);
    b.shutdown().await;
    let b = node(ports[1], &[id(ports[0]), id(ports[2])], tune).await;
    let ran = Arc::new(AtomicUsize::new(0));
    serve(&b, &ran);
    let linked = until(Duration::from_secs(60), || { let _ = a.kv().set("k", b"x".to_vec()); a.connected_peers().contains(&to) && c.connected_peers().contains(a.node_id()) }).await;
    // C makes the refusal up.
    let mut forged = nonce.to_le_bytes().to_vec();
    forged.extend(crate::agent::rpc::caller_refusal_body(&CallerError::UnknownSigner));
    let reply = WireMessage::Signal {
        ttl: 3, nonce: 77, from: 1, to: a.task_ctx.names.mine(), sender: to.clone(), scope: SignalScope::Individual(a.node_id().clone()),
        kind: Arc::from(crate::signal::signal_kind::CALL_REFUSED), payload: Bytes::from(forged), hlc_seq: None,
    };
    mycelium_core::framing::dispatch_gossip_try_send(&c.task_ctx.gossip_txs, reply, c.node_id().id_hash(),
        mycelium_core::framing::ForwardHint::Individual(a.node_id().clone()), &c.task_ctx.kv_state.dropped_frames);
    let answer = calling.await.unwrap();
    let ran = ran.load(Ordering::SeqCst);
    for n in [&a, &b, &c] { n.shutdown().await; }
    assert!(linked, "precondition: a direct link stands");
    assert_eq!((ran, answer), (0, Err(RpcError::CalleeRestarted)), "TWICE: the envelope ran again");
}

/// **A node that restarts with its clock set back is known by its new name all the same.** Its new process states an earlier start than the record of
/// the last one, a genuine record, which the caller believes; the refusal of its first call says otherwise, and the old record written back does
/// not undo that.
#[cfg(feature = "tls")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_clock_set_back_does_not_bring_the_last_processs_name_back() {
    use crate::restarted_tls_tests::{over, tls_dir};
    let (nodes, ports, keeper) = by_relays(over(tls_dir("clock"))).await;
    let (a, b, c, last) = (&nodes[0], &nodes[3], &nodes[1], id(ports[3]));
    let served = Arc::new(AtomicUsize::new(0));
    serve(b, &served);
    let ready = until_answered(a, &last).await;
    let known = || mycelium_core::ops::known_process(&a.task_ctx, &last);
    let key = format!("sys/process/{last}");
    // Written again while the caller does not hold it: B writes its own record over another, and the caller may hear of B's first.
    let holds = |record: &Bytes| { let held = a.kv().get(&key).is_some_and(|v| v == *record); if !held { let _ = c.kv().set(key.clone(), record.clone()); } held };
    let (mut believed, mut now, mut old, mut old_record, mut first, mut learned) = (false, 0, 0, Bytes::new(), Ok(Bytes::new()), None);
    // A call of the node's own can go out under the old name as soon as it believes that, and be told before this looks or calls: then once more, with another old name.
    for _ in 0..8 {
        // The last process started an hour from now; this one now.
        now = b.task_ctx.hlc.decision_now_ms();
        b.task_ctx.names.draw(now + 3_600_000);
        (old, old_record) = (b.task_ctx.names.mine(), mycelium_core::ops::process_record(&b.task_ctx));
        b.task_ctx.names.draw(now);
        believed = until(Duration::from_secs(5), || holds(&old_record) && known() == Some(old)).await;
        if !believed { continue; }
        first = try_call(a, &last, Duration::from_secs(20)).await;
        learned = known();
        if first.is_err() { break; }
    }
    let holds_old = || holds(&old_record);
    let again = until(Duration::from_secs(20), holds_old).await;
    let (kept, next) = (known(), try_call(a, &last, Duration::from_secs(20)).await);
    // One that only sends, and waits for nothing: the refusals name another process, so it asks.
    a.task_ctx.names.answered(&last, old, now + 3_600_000);
    let heard = Arc::new(AtomicUsize::new(0));
    let mut rx = b.mesh().signal_rx("t.one-way");
    let h = Arc::clone(&heard);
    tokio::spawn(async move { while rx.recv().await.is_some() { h.fetch_add(1, Ordering::SeqCst); } });
    let one_way = until(Duration::from_secs(20), || { let _ = a.mesh().emit("t.one-way", SignalScope::Individual(last.clone()), Bytes::new()); heard.load(Ordering::SeqCst) > 0 }).await;
    let mine = b.task_ctx.names.mine();
    keeper.abort();
    for n in &nodes { n.shutdown().await; }
    assert!(ready, "precondition: calls by relays are answered");
    assert!(believed && again, "precondition: the caller believes the last process's record ({believed}), and holds it again after the refusal ({again})");
    assert_eq!((first, learned, kept), (Err(RpcError::CalleeRestarted), Some(mine), Some(mine)));
    assert!(next.is_ok(), "LOST: {next:?}");
    assert!(one_way, "LOST for good: signals nobody waits for");
}

/// What becomes of ten signals nobody waits for, sent to a node whose name is not known, over two relays: when the last came; or, after
/// fifteen seconds, those that came and the doors that counted the others. `lose`: how many questions are lost on their way, and how many answers;
/// `record`: the callee's record comes after a second, which had not come before.
#[cfg(feature = "test-frame-filter")]
async fn one_way(lose: (usize, usize), record: bool) -> (Option<Duration>, Vec<u8>, u64, String) {
    use mycelium_core::bounds::IndividualDoor;
    use mycelium_core::store::FrameView;
    let (nodes, ports, keeper) = by_relays(|_| {}).await;
    let (a, c, last) = (&nodes[0], &nodes[3], id(ports[3]));
    serve(c, &Arc::new(AtomicUsize::new(0)));
    assert!(until_answered(a, &last).await, "precondition: calls by relays are answered");
    let left = |n: usize| Arc::new(AtomicUsize::new(n));
    let take = |left: &AtomicUsize| left.fetch_update(Ordering::SeqCst, Ordering::SeqCst, |n| n.checked_sub(1)).is_ok();
    let (questions, answers) = (left(lose.0), left(lose.1));
    c.task_ctx.kv_state.frame_filter.pin().insert(1221, Arc::new(move |v: &FrameView<'_>| matches!(v, FrameView::Signal { kind, .. } if *kind == PROCESS_ASK) && take(&questions)));
    a.task_ctx.kv_state.frame_filter.pin().insert(1221, Arc::new(move |v: &FrameView<'_>| matches!(v, FrameView::Signal { kind, .. } if *kind == PROCESS_IS) && take(&answers)));
    // Where no question is to arrive A hears nothing else of the callee either: any signal of its tells the name.
    // And its record, which it writes again when it finds another or none.
    let (silent, callee, record_key) = (lose.0 > 100, last.id_hash(), format!("sys/process/{last}"));
    a.task_ctx.kv_state.frame_filter.pin().insert(1222, Arc::new(move |v: &FrameView<'_>| silent && match v {
        FrameView::Signal { sender, .. } => *sender == callee,
        FrameView::Kv { key, .. } => *key == record_key,
    }));
    let key = format!("sys/process/{last}");
    let _ = a.kv().delete(key.clone());
    a.task_ctx.names.forget(&last);
    let mut rx = c.mesh().signal_rx("t.one-way");
    let lost = |d| a.task_ctx.transport_bounds.individual_drops.at(d);
    let before = lost(IndividualDoor::Unnamed);
    let t = std::time::Instant::now();
    for i in 0..10u8 { assert!(a.mesh().emit("t.one-way", SignalScope::Individual(last.clone()), vec![i])); }
    let mut came = Vec::new();
    while came.len() < 10 && t.elapsed() < Duration::from_secs(15) {
        if record && t.elapsed() > Duration::from_secs(1) && a.kv().get(&key).is_none() { let _ = a.kv().set(key.clone(), mycelium_core::ops::process_record(&c.task_ctx)); }
        if let Ok(Some(s)) = tokio::time::timeout(Duration::from_millis(50), rx.recv()).await { came.push(s.payload[0]); }
    }
    let took = (came.len() == 10).then(|| t.elapsed());
    let unnamed = lost(IndividualDoor::Unnamed) - before;
    // What a failure is read from.
    let n = &a.task_ctx.names;
    let writers = nodes[1..3].iter().map(|r| r.peer_writers.pin().get(&last).map(|e| (e.connected.load(Ordering::SeqCst), e.backing_off.load(Ordering::SeqCst)))).collect::<Vec<_>>();
    let story = format!("asked {}, knows {:?}; the relays' writers to it (connected, backing off) {writers:?}; peers {:?}; doors {:?}", n.asked.load(Ordering::Relaxed), n.of(&last), nodes.iter().map(|x| x.peers().len()).collect::<Vec<_>>(),
        nodes.iter().map(|x| crate::restarted_peer_tests::doors(x)).collect::<Vec<_>>());
    keeper.abort();
    for n in &nodes { n.task_ctx.kv_state.frame_filter.pin().remove(&1221); n.task_ctx.kv_state.frame_filter.pin().remove(&1222); }
    for n in nodes { n.shutdown().await; }
    (took, came, unnamed, story)
}

/// **A signal to one node that nobody waits for arrives though the question for the node's name, or its answer, is lost** (#1232's strict run): the node that
/// holds it asks again, a little later each time, and takes the record when that comes first. With no name
/// to be had they are held ten seconds and then counted, each, as `unnamed`.
#[cfg(feature = "test-frame-filter")]
#[tokio::test(flavor = "multi_thread", worker_threads = 6)]
async fn a_signal_nobody_waits_for_outlives_a_lost_question() {
    const ALL: usize = 1_000_000;
    // A question comes by two relays, an answer straight.
    let cases = [("the first question is lost", (2, 0), false), ("the first answer is lost", (0, 1), false), ("the first two of both are lost", (4, 2), false),
        ("no question arrives and the record comes", (ALL, 0), true), ("nothing ever comes", (ALL, 0), false)];
    let runs: Vec<_> = cases.map(|(what, lose, record)| (what, tokio::spawn(one_way(lose, record)))).into_iter().collect();
    let mut wrong = Vec::new();
    for (what, run) in runs {
        let (took, came, unnamed, story) = run.await.unwrap();
        println!("MEASURED {what}: all ten after {took:?}, {} came, counted unnamed {unnamed}", came.len());
        let mut each = came.clone();
        each.sort_unstable();
        let all = each == (0..10).collect::<Vec<u8>>();
        let right = if what.starts_with("nothing") { came.is_empty() && unnamed == 10 } else { all && took.is_some_and(|t| t < Duration::from_secs(9)) };
        if !right { wrong.push(format!("{what}: {took:?} {came:?} {unnamed}; {story}")); }
    }
    assert!(wrong.is_empty(), "LOST: {wrong:#?}");
}

/// **Nobody can take the room of a node's own signals** (the review of the repeat): not eighty questions of made-up senders that name no process, nor two
/// hundred signals of its own to seventy nodes that are not there. Signals to a node that is there arrive all the same, and the questions to the others
/// grow rare.
#[tokio::test(flavor = "multi_thread", worker_threads = 6)]
async fn nobody_takes_the_room_of_held_signals() {
    let (nodes, ports, keeper) = by_relays(|c| c.gossip_shards = 1).await;
    let (a, c, last) = (&nodes[0], &nodes[3], id(ports[3]));
    serve(c, &Arc::new(AtomicUsize::new(0)));
    let ready = until_answered(a, &last).await;
    let asked = || a.task_ctx.names.asked.load(Ordering::Relaxed);
    let mut rx = c.mesh().signal_rx("t.one-way");
    let forget = || { let _ = a.kv().delete(format!("sys/process/{last}")); a.task_ctx.names.forget(&last); };
    let mut came = [0usize; 2];
    for (round, came) in came.iter_mut().enumerate() {
        if round == 0 {
            let mut out = tokio::net::TcpStream::connect(a.node_id().to_socket_addr()).await.unwrap();
            for p in 0..80u64 {
                let WireMessage::Signal { ttl, nonce, to, sender, scope, kind, payload, hlc_seq, .. } = signal(a.node_id(), &id(41_000 + p as u16), 9_000 + p, 0, PROCESS_ASK, b"") else { unreachable!() };
                send(&mut out, &WireMessage::Signal { ttl, nonce, from: 0, to, sender, scope, kind, payload, hlc_seq }).await;
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
        } else {
            for p in 0..200u16 { let _ = a.mesh().emit("t.one-way", SignalScope::Individual(id(42_000 + p % 70)), Bytes::new()); tokio::time::sleep(Duration::from_millis(1)).await; }
        }
        forget();
        for i in 0..10u8 { assert!(a.mesh().emit("t.one-way", SignalScope::Individual(last.clone()), vec![i])); }
        let t = std::time::Instant::now();
        while *came < 10 && t.elapsed() < Duration::from_secs(8) { if let Ok(Some(_)) = tokio::time::timeout(Duration::from_millis(50), rx.recv()).await { *came += 1; } }
    }
    let before = asked();
    tokio::time::sleep(Duration::from_secs(4)).await;
    let later = asked() - before;
    let story = crate::restarted_peer_tests::doors(a);
    keeper.abort();
    for n in nodes { n.shutdown().await; }
    assert!(ready, "precondition: calls by relays are answered");
    assert_eq!(came, [10, 10], "LOST: the room was taken; {story:?}");
    // Forty-eight places, so as many targets at most, each asked every other second by now.
    assert!(later <= 48 * 4, "{later} questions in four seconds for nodes that are not there");
}
