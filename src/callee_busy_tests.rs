//! **A node that is full says so** (`mycelium_core::busy`): a call it did not run is answered `busy`, and no other is.

use crate::agent::rpc::RpcError;
use crate::restarted_peer_tests::{fleet, id, node, until};
use crate::test_util::alloc_port;
use crate::{GossipAgent, GossipConfig, NodeId};
use bytes::Bytes;
use std::collections::HashSet;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const SLOW: &str = "test.slow";
/// How many calls wait in one receiver's queue.
const QUEUE: usize = 256;
const LONG: Duration = Duration::from_secs(60);

/// `on` runs its calls one by one, each for `ms`, and notes which.
fn slowly(on: &Arc<GossipAgent>, ms: u64) -> Arc<Mutex<HashSet<Bytes>>> {
    let ran: Arc<Mutex<HashSet<Bytes>>> = Arc::default();
    let (mut rx, on, noted) = (on.service().rpc_rx(SLOW), Arc::clone(on), Arc::clone(&ran));
    tokio::spawn(async move {
        while let Some(req) = rx.recv().await {
            noted.lock().unwrap().insert(req.payload());
            tokio::time::sleep(Duration::from_millis(ms)).await;
            on.service().rpc_respond(&req, req.payload());
        }
    });
    ran
}

/// `n` calls of `from` to `to` at once, and what each was answered.
async fn burst(from: &Arc<GossipAgent>, to: &NodeId, n: usize) -> Vec<(Bytes, Result<Bytes, RpcError>)> {
    let mut calls = tokio::task::JoinSet::new();
    for i in 0..n {
        let (from, to, what) = (Arc::clone(from), to.clone(), Bytes::from(format!("call {i}")));
        calls.spawn(async move { (what.clone(), from.service().rpc_call(to, SLOW, what, LONG).await) });
    }
    calls.join_all().await
}

/// The callee's queue for the kind is full, and stays so: nothing reads it.
async fn full(callee: &Arc<GossipAgent>, caller: &Arc<GossipAgent>) -> crate::agent::rpc::RpcRequestRx {
    let rx = callee.service().rpc_rx(SLOW);
    for i in 0..QUEUE { let _ = caller.mesh().emit(SLOW, crate::signal::SignalScope::Individual(callee.node_id().clone()), Bytes::from(format!("{i:08}"))); }
    let kind = Arc::from(SLOW);
    assert!(until(LONG, || callee.task_ctx.signal_handlers.fill_ratio(&kind) >= 1.0).await, "the queue fills");
    rx
}

fn count(c: &AtomicU64) -> u64 { c.load(Ordering::Relaxed) }

async fn a_burst_is_answered(tune: impl Fn(&mut GossipConfig) + Copy) {
    let (nodes, _) = fleet(2, tune).await;
    let (a, b) = (&nodes[0], &nodes[1]);
    reached(a, b).await;
    let ran = slowly(b, 1);
    let mut wrong = Vec::new();
    // From another node, and from the callee itself.
    for (from, who) in [(a, "another node"), (b, "the callee itself")] {
        ran.lock().unwrap().clear();
        let answers = burst(from, b.node_id(), 1_000).await;
        let ran = ran.lock().unwrap();
        let (mut done, mut busy) = (0, 0);
        for (what, answer) in &answers {
            match answer {
                Ok(echo) if echo == what => done += 1,
                Err(RpcError::Busy) if !ran.contains(what) => busy += 1,
                other => wrong.push(format!("{who}: {what:?}: {other:?}, ran: {}", ran.contains(what))),
            }
        }
        if done != ran.len() || busy == 0 { wrong.push(format!("{who}: {done} answered, {busy} busy, {} ran", ran.len())); }
    }
    let (told, untold, drops) = (count(&b.task_ctx.busy.told), count(&b.task_ctx.busy.untold), b.task_ctx.signal_handlers.handler_drops());
    for n in &nodes { n.shutdown().await; }
    assert!(wrong.is_empty(), "{} of 2000: {:?}", wrong.len(), &wrong[..wrong.len().min(5)]);
    assert_eq!((told, untold), (drops, 0), "each call dropped for want of room was told");
}

/// **A burst of 1,000 calls to a slow node: each is answered or `busy`, none waits out its time, and no call that was told `busy` ran.**
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_burst_ends_in_answers_and_busy_alone() {
    a_burst_is_answered(|_| {}).await;
}

/// The same with the word signed.
#[cfg(feature = "tls")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_burst_ends_in_answers_and_busy_alone_under_tls() {
    a_burst_is_answered(crate::restarted_tls_tests::over(crate::restarted_tls_tests::tls_dir("busy"))).await;
}

/// **Under `[tls]` nobody but the callee can say that it did not run a call.** C, which sees the call's nonce, says so for B with no signature, under
/// its own, and under B's over other calls: A waits on, and has its answer. Believed, A would send a call again that ran.
#[cfg(feature = "tls")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_busy_its_node_did_not_sign_is_no_word() {
    use crate::framing::{ForwardHint, WireMessage};
    let (nodes, _) = fleet(3, crate::restarted_tls_tests::over(crate::restarted_tls_tests::tls_dir("forged-busy"))).await;
    let (a, b, c) = (&nodes[0], &nodes[1], &nodes[2]);
    reached(a, b).await;
    let mut rx = b.service().rpc_rx(SLOW);
    let calling = { let (a, b) = (Arc::clone(a), b.node_id().clone()); tokio::spawn(async move { a.service().rpc_call(b, SLOW, Bytes::from_static(b"x"), LONG).await }) };
    let req = tokio::time::timeout(LONG, rx.recv()).await.unwrap().unwrap();
    let (caller, process) = (a.node_id(), a.task_ctx.names.mine());
    let by_b = mycelium_core::busy::frame(&b.task_ctx, caller, process, &[req.nonce() ^ 1]);
    let mut moved = by_b.to_vec();
    moved[4..12].copy_from_slice(&req.nonce().to_le_bytes());
    let bare = [&1u32.to_le_bytes()[..], &req.nonce().to_le_bytes()].concat();
    for (i, forged) in [Bytes::from(bare), mycelium_core::busy::frame(&c.task_ctx, caller, process, &[req.nonce()]), Bytes::from(moved)].into_iter().enumerate() {
        let word = WireMessage::Signal {
            ttl: 3, nonce: 9_000 + i as u64, from: b.task_ctx.names.mine(), to: process, sender: b.node_id().clone(),
            scope: crate::signal::SignalScope::Individual(caller.clone()), kind: Arc::from(mycelium_core::busy::CALL_BUSY), payload: forged, hlc_seq: None,
        };
        mycelium_core::framing::dispatch_gossip_try_send(&c.task_ctx.gossip_txs, word, c.node_id().id_hash(), ForwardHint::Individual(caller.clone()), &c.task_ctx.kv_state.dropped_frames);
    }
    let refused = until(LONG, || count(&a.task_ctx.busy.refused) == 3).await;
    let waits = !calling.is_finished();
    b.service().rpc_respond(&req, b"ran".to_vec());
    let answer = calling.await.unwrap();
    let heard = count(&a.task_ctx.busy.heard);
    for n in &nodes { n.shutdown().await; }
    assert!(refused, "SILENT: a word that did not verify was not counted");
    assert!(waits && heard == 0, "TWICE: a made-up busy was believed");
    assert_eq!(answer, Ok(Bytes::from_static(b"ran")));
}

/// **A full node answers at once, by relays too**, and is not asked to run the call later.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_full_node_answers_at_once_by_relays() {
    let (nodes, ports, keeper) = crate::process_name_tests::by_relays(|_| {}).await;
    let (a, b, last) = (&nodes[0], &nodes[3], id(ports[3]));
    let mut rx = full(b, &nodes[1]).await;
    let begun = std::time::Instant::now();
    let answer = a.service().rpc_call(last, SLOW, Bytes::from_static(b"one"), LONG).await;
    let took = begun.elapsed();
    let mut queued = Vec::new();
    while let Ok(Some(req)) = tokio::time::timeout(Duration::from_millis(300), rx.recv()).await { queued.push(req.payload()); }
    keeper.abort();
    for n in &nodes { n.shutdown().await; }
    assert_eq!(answer, Err(RpcError::Busy));
    assert!(took < LONG / 2, "{took:?}");
    assert!(queued.len() == QUEUE && !queued.contains(&Bytes::from_static(b"one")), "TWICE: a call told busy is still run");
}

/// At the gateway: `503 busy`, and a bulk call past the callee's limit is told the same.
#[cfg(feature = "gateway")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_doors_say_busy() {
    let http = alloc_port();
    let (pa, pb) = (alloc_port(), alloc_port());
    let a = node(pa, &[id(pb)], |c| c.http_port = Some(http)).await;
    let b = node(pb, &[id(pa)], |_| {}).await;
    assert!(until(LONG, || a.peers().len() == 1 && b.peers().len() == 1).await);
    reached(&a, &b).await;
    let _rx = full(&b, &a).await;
    let marker = format!("sys/caller-context/{}", b.node_id());
    assert!(until(LONG, || a.kv().get(&marker).is_some()).await, "the gateway knows the provider");
    let r = reqwest::Client::new().post(format!("http://127.0.0.1:{http}/gateway/rpc/call"))
        .json(&serde_json::json!({ "target": b.node_id().to_string(), "method": SLOW, "payload_b64": "eA==", "timeout_secs": 60 }))
        .send().await.unwrap();
    let (status, body) = (r.status().as_u16(), r.json::<serde_json::Value>().await.unwrap());
    // One bulk call runs, which is the limit; the next is told.
    b.set_max_concurrent_bulk_handlers(1);
    let _serving = b.service().bulk_serve("rv.bulk", |_, _| async { std::future::pending::<Bytes>().await });
    let first = { let (a, b) = (Arc::clone(&a), b.node_id().clone()); tokio::spawn(async move { a.service().bulk_call(b, "rv.bulk", Bytes::from_static(b"1"), LONG).await }) };
    let runs = until(LONG, || b.system_stats().active_bulk_handlers == 1).await;
    let second = a.service().bulk_call(b.node_id().clone(), "rv.bulk", Bytes::from_static(b"2"), LONG).await;
    first.abort();
    a.shutdown().await;
    b.shutdown().await;
    assert_eq!((status, body["error"].as_str()), (503, Some("busy")), "{body}");
    assert!(runs, "precondition: the first bulk call runs");
    assert!(matches!(second, Err(crate::BulkError::Busy)), "{second:?}");
}

/// At the gateway it is a negative: nothing ran, whatever door asks (and in the evidence: `a_timeout_or_transport_error_is_unknown_never_failed`).
#[cfg(all(feature = "gateway", feature = "tls"))]
#[test]
fn busy_is_a_negative_at_every_door() {
    use crate::agent::gateway_caller::GatewayDispatchError::Busy;
    assert_eq!((Busy.json_rpc_code(), Busy.reason(), Busy.refused_before_sending()), (-32029, "busy", true));
}

/// **A later copy that was not run says nothing of the first.** The provider refuses the first copy of an envelope `unknown_signer`, and is full when the
/// second comes: the caller is told the refusal, and not that nothing ran.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn busy_for_a_second_copy_does_not_speak_for_the_first() {
    use crate::agent::gateway_caller::{call_until_known, CallerError};
    let (nodes, _) = fleet(2, |_| {}).await;
    let (a, b) = (&nodes[0], &nodes[1]);
    reached(a, b).await;
    let mut rx = b.service().rpc_rx(SLOW);
    let calling = { let (a, b) = (Arc::clone(a), b.node_id().clone()); tokio::spawn(async move { call_until_known(&a.task_ctx, b, Arc::from(SLOW), Bytes::from_static(b"x"), LONG, || false).await }) };
    let first = tokio::time::timeout(LONG, rx.recv()).await.unwrap().unwrap();
    let _rx = { for i in 0..QUEUE { let _ = b.mesh().emit(SLOW, crate::signal::SignalScope::Individual(b.node_id().clone()), Bytes::from(format!("{i:08}"))); } rx };
    crate::agent::rpc::rpc_refuse_ctx(&b.task_ctx, &first, crate::agent::rpc::caller_refusal_body(&CallerError::UnknownSigner));
    let answer = tokio::time::timeout(LONG, calling).await.expect("the second copy is answered").unwrap();
    let heard = count(&a.task_ctx.busy.heard);
    for n in &nodes { n.shutdown().await; }
    assert!(matches!(&answer, Err(crate::RpcError::Refused(r)) if r.reason == "unknown_signer"), "TWICE: the first copy may have run: {answer:?}");
    assert_eq!(heard, 1);
}

/// **Full means that nobody took it**: not where one receiver of two has room, not where nobody serves the kind; and an observer that has a copy
/// has not taken the call.
#[test]
fn a_signal_one_receiver_took_is_not_refused() {
    let me = NodeId::new("127.0.0.1", 1).unwrap();
    let h = crate::signal::SignalHandlers::new(Duration::from_secs(60));
    let sig = crate::signal::Signal { kind: Arc::from("k"), scope: crate::signal::SignalScope::Individual(me.clone()), payload: Bytes::from_static(b"12345678"), sender: me, nonce: 1, process: 1, named: 1, straight: true };
    assert!(!h.deliver(&sig), "nobody serves the kind");
    let _tap = h.register_tap(Arc::from("k"), 8);
    let _one = h.register_with_capacity(Arc::from("k"), 1);
    assert!(!h.deliver(&sig), "taken");
    assert!(h.deliver(&sig), "full, and the observer's copy is no work");
    let _two = h.register_with_capacity(Arc::from("k"), 1);
    assert!(!h.deliver(&sig), "the second one took it");
    assert!(h.deliver(&sig));
}

/// Gives `to` a signal through `via` that says it is from `sender`'s process `from`, as a member on a call's path can write one.
#[cfg(feature = "tls")]
pub(crate) fn posing_as(sender: &NodeId, from: u64, via: &Arc<GossipAgent>, to: &Arc<GossipAgent>, kind: &str, nonce: u64, payload: Bytes) {
    use crate::framing::{ForwardHint, WireMessage};
    let word = WireMessage::Signal {
        ttl: 3, nonce, from, to: to.task_ctx.names.mine(), sender: sender.clone(), scope: crate::signal::SignalScope::Individual(to.node_id().clone()),
        kind: Arc::from(kind), payload, hlc_seq: None,
    };
    mycelium_core::framing::dispatch_gossip_try_send(&via.task_ctx.gossip_txs, word, via.node_id().id_hash(), ForwardHint::Individual(to.node_id().clone()), &via.task_ctx.kv_state.dropped_frames);
}

/// `callee` answers a call of `caller`, by a connection that stands, and the caller knows its process: a first call between two nodes that have just met can be lost on a
/// slow machine, and `busy` is believed of a process that is known.
pub(crate) async fn reached(caller: &Arc<GossipAgent>, callee: &Arc<GossipAgent>) {
    let mut rx = callee.service().rpc_rx("t.warm");
    let answers = { let b = Arc::clone(callee); tokio::spawn(async move { while let Some(r) = rx.recv().await { b.service().rpc_respond(&r, r.payload()); } }) };
    let mut met = false;
    for _ in 0..60 {
        met = caller.service().rpc_call(callee.node_id().clone(), "t.warm", Bytes::from_static(b"w"), Duration::from_secs(2)).await.is_ok()
            && (caller.node_id() == callee.node_id() || crate::restarted_peer_tests::connected(caller, callee.node_id()) && mycelium_core::ops::known_process(&caller.task_ctx, callee.node_id()).is_some());
        if met { break; }
    }
    answers.abort();
    assert!(met, "precondition: a call is answered, by a connection that stands");
}

/// C, a member that knows the nonce of a call of `caller` that runs at `callee`, tries to have `callee` say that it did not run it: it fills the kind's
/// queue there and sends the call's nonce in the caller's name, in a frame of its own and in one with the call's nonce. Returns once `callee` has read both.
#[cfg(feature = "tls")]
pub(crate) async fn has_a_running_call_refused(c: &Arc<GossipAgent>, caller: &Arc<GossipAgent>, callee: &Arc<GossipAgent>, kind: &'static str, call: u64) {
    let of = Arc::from(kind);
    let full = until(LONG, || {
        for _ in 0..8 { let _ = c.mesh().emit(kind, crate::signal::SignalScope::Individual(callee.node_id().clone()), Bytes::from_static(b"12345678")); }
        callee.task_ctx.signal_handlers.fill_ratio(&of) >= 1.0
    }).await;
    assert!(full, "precondition: the queue is full");
    // Below the RPC layer, where a node with rules of its own may refuse it.
    let mut seen = callee.mesh().signal_rx("t.behind");
    for nonce in [777_001, call] { posing_as(caller.node_id(), caller.task_ctx.names.mine(), c, callee, kind, nonce, Bytes::copy_from_slice(&call.to_le_bytes())); }
    // On the same connection, so it is read after them.
    posing_as(c.node_id(), c.task_ctx.names.mine(), c, callee, "t.behind", 777_002, Bytes::from_static(b"x"));
    assert!(tokio::time::timeout(LONG, seen.recv()).await.is_ok_and(|s| s.is_some()), "the frames arrived");
    tokio::time::sleep(Duration::from_millis(500)).await;
}

/// **Nobody can have the callee itself say of a call that runs that it did not** (the review's B1). Believed, A would send it again.
#[cfg(feature = "tls")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_member_cannot_have_a_running_call_refused() {
    let (nodes, _) = fleet(3, crate::restarted_tls_tests::over(crate::restarted_tls_tests::tls_dir("oracle"))).await;
    let (a, b, c) = (&nodes[0], &nodes[1], &nodes[2]);
    reached(a, b).await;
    let mut rx = b.service().rpc_rx(SLOW);
    let calling = { let (a, b) = (Arc::clone(a), b.node_id().clone()); tokio::spawn(async move { a.service().rpc_call(b, SLOW, Bytes::from_static(b"pay"), LONG).await }) };
    let req = tokio::time::timeout(LONG, rx.recv()).await.unwrap().unwrap();
    // B's seen-set is filled far past its bound, and its tick comes, while the call runs.
    let now = mycelium_core::seen::now_ms();
    for n in 0..100_000u64 { b.task_ctx.seen.mark_and_check(n | 1 << 63, now); }
    let over = b.task_ctx.seen.collect(mycelium_core::seen::now_ms() + mycelium_core::busy::BELIEVED_FOR.as_millis() as u64, 1_000, 0);
    assert!(over, "precondition: the flood is past the bound");
    has_a_running_call_refused(c, a, b, SLOW, req.nonce()).await;
    let waits = !calling.is_finished();
    b.service().rpc_respond(&req, b"paid".to_vec());
    let answer = calling.await.unwrap();
    let told = count(&b.task_ctx.busy.told);
    for n in &nodes { n.shutdown().await; }
    assert!(waits, "TWICE: the caller was told that a call which runs did not: {answer:?}");
    assert_eq!((answer, told), (Ok(Bytes::from_static(b"paid")), 0));
}

/// **The word is believed for half a minute after the call began**, since the callee forgets a nonce after a minute at the earliest.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn busy_is_not_believed_of_a_call_that_began_long_ago() {
    let (nodes, _) = fleet(2, |_| {}).await;
    let (a, b) = (&nodes[0], &nodes[1]);
    reached(a, b).await;
    let mut rx = b.service().rpc_rx(SLOW);
    let calling = { let (a, b) = (Arc::clone(a), b.node_id().clone()); tokio::spawn(async move { a.service().rpc_call(b, SLOW, Bytes::from_static(b"x"), LONG).await }) };
    let req = tokio::time::timeout(LONG, rx.recv()).await.unwrap().unwrap();
    let ago = mycelium_core::busy::BELIEVED_FOR.as_nanos() as u64;
    for p in a.task_ctx.rpc_pending.lock().unwrap().values_mut() { p.3 = p.3.saturating_sub(ago); }
    let word = || mycelium_core::busy::frame(&b.task_ctx, a.node_id(), a.task_ctx.names.mine(), &[req.nonce()]);
    let say = || mycelium_core::ops::emit_answer(&b.task_ctx, Arc::from(mycelium_core::busy::CALL_BUSY), a.node_id().clone(), a.task_ctx.names.mine(), word());
    let mut ends = b.service().rpc_rx("t.none");
    say();
    let _ = tokio::time::timeout(Duration::from_secs(1), ends.recv()).await;
    let late = calling.is_finished();
    for p in a.task_ctx.rpc_pending.lock().unwrap().values_mut() { p.3 = mycelium_core::sim_seam::mono_now_ns(); }
    say();
    let answer = tokio::time::timeout(LONG, calling).await.expect("in time it is believed").unwrap();
    for n in &nodes { n.shutdown().await; }
    assert!(!late, "believed of a call that began {:?} ago", mycelium_core::busy::BELIEVED_FOR);
    assert_eq!(answer, Err(RpcError::Busy));
}

/// **A bulk call that one of two servers took is not called busy by the other** (the review's B2); one that none took is.
#[cfg(feature = "gateway")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_bulk_call_is_busy_only_if_no_server_took_it() {
    let (pa, pb, http) = (alloc_port(), alloc_port(), alloc_port());
    let a = node(pa, &[id(pb)], |c| c.http_port = Some(http)).await;
    let b = node(pb, &[id(pa)], |_| {}).await;
    assert!(until(LONG, || a.peers().len() == 1 && b.peers().len() == 1).await);
    reached(&a, &b).await;
    b.set_max_concurrent_bulk_handlers(1);
    let (ran, go) = (Arc::new(AtomicU64::new(0)), Arc::new(tokio::sync::Semaphore::new(0)));
    let serve = || {
        let (ran, go) = (Arc::clone(&ran), Arc::clone(&go));
        b.service().bulk_serve("t.twin", move |_, what| { let (ran, go) = (Arc::clone(&ran), Arc::clone(&go)); async move { ran.fetch_add(1, Ordering::SeqCst); go.acquire().await.unwrap().forget(); what } })
    };
    let (_one, _two) = (serve(), serve());
    let call = |what: &'static str| { let (a, b) = (Arc::clone(&a), b.node_id().clone()); tokio::spawn(async move { a.service().bulk_call(b, "t.twin", Bytes::from_static(what.as_bytes()), LONG).await }) };
    let mut wrong = Vec::new();
    for i in 0..5 {
        let before = count(&ran);
        let first = call("first");
        assert!(until(LONG, || count(&ran) == before + 1).await, "one server took it");
        // While it runs there is no room for another: neither server takes that one.
        let second = tokio::time::timeout(LONG, call("second")).await.unwrap().unwrap();
        go.add_permits(1);
        let first = first.await.unwrap();
        if first != Ok(Bytes::from_static(b"first")) || second != Err(crate::BulkError::Busy) || count(&ran) != before + 1 { wrong.push((i, first, second, count(&ran) - before)); }
        assert!(until(LONG, || b.system_stats().active_bulk_handlers == 0).await);
    }
    a.shutdown().await;
    b.shutdown().await;
    assert!(wrong.is_empty(), "(round, the call that ran, the one with no room, handlers run): {wrong:?}");
}

/// **`rpc_call_when_free` waits for room and runs the call once**, for no longer than its time.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_call_when_free_outlasts_a_full_queue() {
    let (nodes, _) = fleet(2, |_| {}).await;
    let (a, b) = (&nodes[0], &nodes[1]);
    reached(a, b).await;
    let mut rx = full(b, a).await;
    let begun = std::time::Instant::now();
    let never = a.service().rpc_call_when_free(b.node_id().clone(), SLOW, Bytes::from_static(b"no"), Duration::from_secs(2)).await;
    let gave_up = begun.elapsed();
    let calling = { let (a, b) = (Arc::clone(a), b.node_id().clone()); tokio::spawn(async move { a.service().rpc_call_when_free(b, SLOW, Bytes::from_static(b"yes"), LONG).await }) };
    let before = count(&a.task_ctx.busy.heard);
    assert!(until(LONG, || count(&a.task_ctx.busy.heard) > before).await, "told busy once more");
    let mut ran = 0;
    while let Ok(Some(req)) = tokio::time::timeout(Duration::from_secs(3), rx.recv()).await {
        if req.payload() == b"yes"[..] { ran += 1; }
        b.service().rpc_respond(&req, req.payload());
    }
    let answer = calling.await.unwrap();
    for n in &nodes { n.shutdown().await; }
    assert_eq!(never, Err(RpcError::Busy));
    assert!((Duration::from_millis(700)..Duration::from_secs(20)).contains(&gave_up), "{gave_up:?}");
    assert_eq!((answer, ran), (Ok(Bytes::from_static(b"yes")), 1));
}

/// **Nor can the process after it**: the callee ran the call and restarted, so it remembers no nonce. What it says of the call is that it restarted, and the call may have run.
#[cfg(feature = "tls")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_restarted_callee_does_not_speak_for_the_process_before_it() {
    let over = crate::restarted_tls_tests::over(crate::restarted_tls_tests::tls_dir("oracle-restarted"));
    let (nodes, ports) = fleet(3, over).await;
    let [a, b, c]: [_; 3] = nodes.try_into().ok().unwrap();
    reached(&a, &b).await;
    let mut rx = b.service().rpc_rx(SLOW);
    let calling = { let (a, b) = (Arc::clone(&a), b.node_id().clone()); tokio::spawn(async move { a.service().rpc_call(b, SLOW, Bytes::from_static(b"pay"), LONG).await }) };
    let call = tokio::time::timeout(LONG, rx.recv()).await.unwrap().unwrap().nonce();
    drop(rx);
    b.shutdown().await;
    drop(b);
    let b = node(ports[1], &crate::restarted_peer_tests::others(&ports, 1), over).await;
    let _unread = b.service().rpc_rx(SLOW);
    assert!(until(LONG, || b.peers().len() == 2 && c.connected_peers().contains(b.node_id())).await, "precondition: the new process is met");
    has_a_running_call_refused(&c, &a, &b, SLOW, call).await;
    let answer = tokio::time::timeout(LONG, calling).await.unwrap().unwrap();
    for n in [&a, &b, &c] { n.shutdown().await; }
    assert!(matches!(answer, Err(RpcError::CalleeRestarted | RpcError::Timeout)), "TWICE: told of a call the last process ran: {answer:?}");
}

/// **Nor of a call that a node makes to itself**, which goes by no connection.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[cfg(feature = "tls")]
async fn a_member_cannot_have_a_nodes_call_to_itself_refused() {
    let (nodes, _) = fleet(2, crate::restarted_tls_tests::over(crate::restarted_tls_tests::tls_dir("oracle-self"))).await;
    let (b, c) = (&nodes[0], &nodes[1]);
    let mut rx = b.service().rpc_rx(SLOW);
    let calling = { let b = Arc::clone(b); tokio::spawn(async move { b.service().rpc_call(b.node_id().clone(), SLOW, Bytes::from_static(b"pay"), LONG).await }) };
    let req = tokio::time::timeout(LONG, rx.recv()).await.unwrap().unwrap();
    has_a_running_call_refused(c, b, b, SLOW, req.nonce()).await;
    let waits = !calling.is_finished();
    b.service().rpc_respond(&req, b"paid".to_vec());
    let answer = calling.await.unwrap();
    for n in &nodes { n.shutdown().await; }
    assert!(waits, "TWICE: the caller was told that a call which runs did not: {answer:?}");
    assert_eq!(answer, Ok(Bytes::from_static(b"paid")));
}
