//! **Callers cannot crowd a node's members out.** `max_connections` is one pool; when its last eighth is taken, a connection
//! that carried nothing but calls to this node leaves (`mycelium_core::bounds::InboundLinks`), and loses nothing by it.

use crate::restarted_peer_tests::{id, node, until};
use crate::signal::SignalScope;
use crate::test_util::alloc_port;
use crate::{GossipAgent, NodeId};
use bytes::Bytes;
use mycelium_core::framing::{read_frame, write_frame, WireMessage};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::AsyncReadExt;
use tokio::net::TcpStream;

const CALL: &str = "t.call";

/// How often `p` was handed each payload.
type Heard = Arc<Mutex<HashMap<Bytes, usize>>>;

fn hear(p: &Arc<GossipAgent>) -> Heard {
    let (heard, mut rx) = (Heard::default(), p.mesh().signal_rx(CALL));
    let h = Arc::clone(&heard);
    tokio::spawn(async move { while let Some(s) = rx.recv().await { *h.lock().unwrap().entry(s.payload).or_default() += 1; } });
    heard
}

/// A node that only calls: a socket that carries requests for `to` and nothing else.
struct Caller { socket: TcpStream, me: NodeId, to: NodeId }

impl Caller {
    async fn dial(to: &NodeId) -> Self {
        Self { socket: TcpStream::connect(to.to_socket_addr()).await.unwrap(), me: id(alloc_port()), to: to.clone() }
    }
    async fn call(&mut self, n: u64) -> bool {
        let call = WireMessage::Signal {
            ttl: 1, nonce: 1_000_000 + n, from: 1, to: 0, sender: self.me.clone(), scope: SignalScope::Individual(self.to.clone()),
            kind: Arc::from(CALL), payload: Bytes::from(n.to_string()), hlc_seq: None,
        };
        write_frame(&mut self.socket, &mycelium_core::codec::wire_to_bytes(&call)).await.is_ok()
    }
    /// Whether the node has stopped sending on it, as a writer notices.
    async fn told_to_leave(&mut self, within: Duration) -> bool {
        matches!(tokio::time::timeout(within, self.socket.read(&mut [0u8; 1])).await, Ok(Ok(0)))
    }
}

async fn provider(slots: usize) -> (Arc<GossipAgent>, NodeId, Heard) {
    let port = alloc_port();
    let p = node(port, &[], |c| { c.max_connections = slots; c.swim_failure_detector = false; }).await;
    let heard = hear(&p);
    (p, id(port), heard)
}

/// Whether a member that knows only `p` gets a write to it.
async fn a_member_joins(p: &Arc<GossipAgent>, at: &NodeId) -> bool {
    let m = node(alloc_port(), std::slice::from_ref(at), |c| { c.swim_failure_detector = false; c.reconnect_backoff_secs = 1; }).await;
    let key = format!("member/{}", m.node_id());
    let came = until(Duration::from_secs(20), || { let _ = m.kv().set(key.clone(), b"x".to_vec()); p.kv().get(&key).is_some() }).await;
    m.shutdown().await;
    came
}

/// **Four callers hold four slots, and a member still joins.** So too with one slot. Seen failing first: with four, no write
/// of the member's arrived in 25 s.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn callers_that_hold_every_slot_do_not_keep_a_member_out() {
    for slots in [1, 4] {
        let (p, at, heard) = provider(slots).await;
        let mut callers = Vec::new();
        for n in 0..slots as u64 {
            let mut c = Caller::dial(&at).await;
            assert!(c.call(n).await);
            assert!(until(Duration::from_secs(10), || heard.lock().unwrap().contains_key(&Bytes::from(n.to_string()))).await, "caller {n} is served");
            // A caller closes when it is told to, as a node's writer does, so only those not told hold a slot.
            callers.push(tokio::spawn(async move { while !c.told_to_leave(Duration::from_secs(60)).await {} }));
        }
        assert!(a_member_joins(&p, &at).await, "CROWDED OUT: {slots} callers, {slots} slots");
        assert!(p.system_stats().inbound_call_links_closed >= 1);
        for c in callers { c.abort(); }
        p.shutdown().await;
    }
}

/// **A call written after the node stopped sending is served, once.** The caller had not noticed yet.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_call_under_way_when_its_connection_is_closed_is_served_once() {
    let (p, at, heard) = provider(4).await;
    let mut first = Caller::dial(&at).await;
    assert!(first.call(1).await);
    assert!(until(Duration::from_secs(10), || heard.lock().unwrap().len() == 1).await);
    let _others = [TcpStream::connect(at.to_socket_addr()).await.unwrap(), TcpStream::connect(at.to_socket_addr()).await.unwrap(), TcpStream::connect(at.to_socket_addr()).await.unwrap()];
    assert!(first.told_to_leave(Duration::from_secs(5)).await, "precondition: the caller's connection is the one to go");
    for n in 2..=20 { assert!(first.call(n).await, "call {n} is written"); }
    assert!(until(Duration::from_secs(5), || heard.lock().unwrap().len() == 20).await, "LOST: {} of 20", heard.lock().unwrap().len());
    assert!(heard.lock().unwrap().values().all(|n| *n == 1), "TWICE: {:?}", heard.lock().unwrap());
    p.shutdown().await;
}

/// **Who may be asked**: the caller idle longest; never one that carried nothing yet, nor one that carried a member's frame. A
/// caller that does not leave is not read for longer than about a second.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn only_a_connection_that_carried_nothing_but_calls_is_asked_to_leave() {
    let (p, at, heard) = provider(5).await;
    let mut silent = Caller::dial(&at).await;
    let mut member = Caller::dial(&at).await;
    let ping = WireMessage::Ping { sender: id(alloc_port()), known_peers: vec![id(alloc_port())] };
    write_frame(&mut member.socket, &mycelium_core::codec::wire_to_bytes(&ping)).await.unwrap();
    assert!(member.call(1).await);
    let (mut idle, mut busy) = (Caller::dial(&at).await, Caller::dial(&at).await);
    assert!(idle.call(2).await && until(Duration::from_secs(5), || heard.lock().unwrap().len() == 2).await);
    assert!(busy.call(3).await && until(Duration::from_secs(5), || heard.lock().unwrap().len() == 3).await);
    let mut fifth = Caller::dial(&at).await;
    assert!(idle.told_to_leave(Duration::from_secs(5)).await, "the caller idle longest leaves");
    for (who, c) in [("one that carried nothing", &mut silent), ("a member", &mut member), ("the busier caller", &mut busy), ("the new one", &mut fifth)] {
        assert!(!c.told_to_leave(Duration::from_millis(200)).await, "CLOSED: {who}");
    }
    // `idle` writes without a pause, so its next byte is always there to read, and never closes: its slot comes free all the same.
    let ended = tokio::time::timeout(Duration::from_secs(5), async { let mut n = 100; while idle.call(n).await { n += 1; } }).await;
    assert!(ended.is_ok(), "HELD: a caller that will not leave keeps its slot");
    assert_eq!(p.system_stats().inbound_call_links_closed, 1);
    p.shutdown().await;
}

/// **A node's own writer loses nothing to it**: a peer that closes its side after every few frames and reads on gets every
/// frame, each once, and the writer never takes it for gone.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_caller_asked_to_leave_again_and_again_loses_no_call_and_does_not_take_the_node_for_gone() {
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let to = id(l.local_addr().unwrap().port());
    let heard = Heard::default();
    let h = Arc::clone(&heard);
    let peer = tokio::spawn(async move {
        while let Ok((s, _)) = l.accept().await {
            let h = Arc::clone(&h);
            tokio::spawn(async move {
                let (mut r, mut w) = s.into_split();
                let (mut buf, mut n) = (bytes::BytesMut::new(), 0);
                while read_frame(&mut r, &mut buf).await.is_ok() {
                    if let Ok(WireMessage::Signal { payload, kind, .. }) = mycelium_core::codec::decode_wire(&buf) && &*kind == CALL {
                        *h.lock().unwrap().entry(payload).or_default() += 1;
                        n += 1;
                        // Served for a while first, as a real one is before it is the idlest.
                        if n == 5 { tokio::time::sleep(Duration::from_millis(300)).await; let _ = tokio::io::AsyncWriteExt::shutdown(&mut w).await; }
                    }
                }
            });
        }
    });
    let a = node(alloc_port(), &[], |c| c.swim_failure_detector = false).await;
    a.connect_peer(to.clone());
    let gone = std::sync::atomic::AtomicBool::new(false);
    let see = || if a.peer_writers.pin().get(&to).is_some_and(|e| e.backing_off.load(std::sync::atomic::Ordering::SeqCst)) { gone.store(true, std::sync::atomic::Ordering::SeqCst); };
    for n in 0..200u64 {
        let _ = a.mesh().emit(CALL, SignalScope::Individual(to.clone()), Bytes::from(n.to_string()));
        tokio::time::sleep(Duration::from_millis(7)).await;
        see();
    }
    let all = until(Duration::from_secs(10), || heard.lock().unwrap().len() == 200).await;
    peer.abort();
    a.shutdown().await;
    assert!(all, "LOST: {} of 200", heard.lock().unwrap().len());
    assert!(heard.lock().unwrap().values().all(|n| *n == 1), "TWICE");
    assert!(!gone.load(std::sync::atomic::Ordering::SeqCst), "GONE: the writer backed off from a node that is there");
}
