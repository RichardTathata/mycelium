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
    let mut rx = b.service().rpc_rx(SLOW);
    let calling = { let (a, b) = (Arc::clone(a), b.node_id().clone()); tokio::spawn(async move { call_until_known(&a.task_ctx, b, Arc::from(SLOW), Bytes::from_static(b"x"), LONG, || false).await }) };
    let first = tokio::time::timeout(LONG, rx.recv()).await.unwrap().unwrap();
    let _rx = { for i in 0..QUEUE { let _ = b.mesh().emit(SLOW, crate::signal::SignalScope::Individual(b.node_id().clone()), Bytes::from(format!("{i:08}"))); } rx };
    let refusal = Bytes::from(crate::agent::rpc::caller_refusal_body(&CallerError::UnknownSigner));
    b.service().rpc_respond(&first, refusal.clone());
    let answer = tokio::time::timeout(LONG, calling).await.expect("the second copy is answered").unwrap();
    let heard = count(&a.task_ctx.busy.heard);
    for n in &nodes { n.shutdown().await; }
    assert_eq!((answer, heard), (Ok(refusal), 1), "TWICE: the first copy may have run");
}

/// **Full means that nobody took it**: not where one receiver of two has room, not where nobody serves the kind; and an observer that has a copy
/// has not taken the call.
#[test]
fn a_signal_one_receiver_took_is_not_refused() {
    let me = NodeId::new("127.0.0.1", 1).unwrap();
    let h = crate::signal::SignalHandlers::new(Duration::from_secs(60));
    let sig = crate::signal::Signal { kind: Arc::from("k"), scope: crate::signal::SignalScope::Individual(me.clone()), payload: Bytes::from_static(b"12345678"), sender: me, nonce: 1, process: 1, named: 1 };
    assert!(!h.deliver(&sig), "nobody serves the kind");
    let _tap = h.register_tap(Arc::from("k"), 8);
    let _one = h.register_with_capacity(Arc::from("k"), 1);
    assert!(!h.deliver(&sig), "taken");
    assert!(h.deliver(&sig), "full, and the observer's copy is no work");
    let _two = h.register_with_capacity(Arc::from("k"), 1);
    assert!(!h.deliver(&sig), "the second one took it");
    assert!(h.deliver(&sig));
}
