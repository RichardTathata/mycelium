//! **A frame is taken once, also by a node that has been quiet** (`mycelium_core::seen`), from the wire to the handler.

use crate::framing::WireMessage;
use crate::restarted_peer_tests::{id, node, send};
use crate::signal::SignalScope;
use crate::test_util::alloc_port;
use bytes::Bytes;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// A signal comes to a node whose HLC has not moved for half an hour, as on a node that writes and hears no write. The GC ticks, and the signal's second copy comes: it is
/// dropped. Before, the nonce was marked with the HLC's last time and judged by the wall clock, so the tick forgot it and the handler was given the signal twice.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_late_second_copy_to_a_quiet_node_is_dropped() {
    let b = node(alloc_port(), &[], |_| {}).await;
    let mut rx = b.mesh().signal_rx("t.once");
    let (caller, me) = (id(alloc_port()), b.node_id().clone());
    let mut wire = tokio::net::TcpStream::connect(me.to_socket_addr()).await.unwrap();
    send(&mut wire, &WireMessage::Ping { sender: caller.clone(), known_peers: Vec::new() }).await;
    let signal = |nonce: u64| WireMessage::Signal {
        ttl: 3, nonce, from: 0xF0, to: b.task_ctx.names.mine(), sender: caller.clone(), scope: SignalScope::Individual(me.clone()), kind: Arc::from("t.once"),
        payload: Bytes::copy_from_slice(&nonce.to_le_bytes()), hlc_seq: None,
    };
    let quiet_since = (mycelium_core::sim_seam::wall_now_ms() - 30 * 60_000) << 16;
    // Held there while the signal comes: nothing this node does of itself counts as traffic.
    let held = { let b = Arc::clone(&b); tokio::spawn(async move { loop { b.task_ctx.hlc.force_state_for_tests(quiet_since); tokio::task::yield_now().await; } }) };
    tokio::time::sleep(Duration::from_millis(50)).await;
    send(&mut wire, &signal(7)).await;
    assert_eq!(rx.recv().await.unwrap().nonce, 7);
    held.abort();
    // A second GC, whose first tick is at once.
    let gc = tokio::spawn(super::tasks::run_gc_task(b.gc_context()));
    tokio::time::sleep(Duration::from_secs(1)).await;
    for nonce in [7, 8] { send(&mut wire, &signal(nonce)).await; }
    let next = tokio::time::timeout(Duration::from_secs(30), rx.recv()).await.unwrap().unwrap().nonce;
    gc.abort();
    b.shutdown().await;
    assert_eq!(next, 8, "TWICE: the second copy was given to the handler");
}

/// **A node that has no room for more nonces leaves a connection unread, and does not take its peer for silent meanwhile**: a flood comes through honest relays too. SWIM is off,
/// and a peer that is not heard for three seconds is taken out.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_peer_that_is_not_read_for_want_of_room_stays_a_peer() {
    let b = node(alloc_port(), &[], |c| { c.swim_failure_detector = false; c.health_check_interval_secs = 1; c.max_seen_entries = 1_000; }).await;
    let (caller, me) = (id(alloc_port()), b.node_id().clone());
    // Somebody listens there, so the peer is silent and not gone.
    let _listens = tokio::net::TcpListener::bind(caller.to_socket_addr()).await.unwrap();
    let mut wire = tokio::net::TcpStream::connect(me.to_socket_addr()).await.unwrap();
    send(&mut wire, &WireMessage::Ping { sender: caller.clone(), known_peers: Vec::new() }).await;
    let seen = Arc::clone(&b.task_ctx.seen);
    seen.hold_at_most(40_000);
    tokio::task::spawn_blocking(move || {
        let now = mycelium_core::seen::now_ms();
        for n in 0..50_000u64 { seen.mark_and_check((n | 1 << 40).wrapping_mul(0x9E37_79B9_7F4A_7C15), now); }
    }).await.unwrap();
    // More than a member may bring in a minute and be read whatever is held.
    for nonce in 1..=6_000u64 {
        let ping = WireMessage::Ping { sender: caller.clone(), known_peers: Vec::new() };
        let signal = WireMessage::Signal {
            ttl: 3, nonce, from: 0xF0, to: b.task_ctx.names.mine(), sender: caller.clone(), scope: SignalScope::Individual(me.clone()), kind: Arc::from("t.once"),
            payload: Bytes::from_static(b"x"), hlc_seq: None,
        };
        // It is heard until it is not read, however slowly this runs.
        if nonce % 50 == 1 { send(&mut wire, &ping).await; }
        send(&mut wire, &signal).await;
    }
    let waits = crate::restarted_peer_tests::until(Duration::from_secs(60), || b.system_stats().seen_set_waits == 1).await;
    let (begun, mut stayed) = (Instant::now(), true);
    while begun.elapsed() < Duration::from_secs(8) {
        stayed &= b.peers().contains(&caller);
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let read_on = b.task_ctx.seen.contains(6_000);
    b.shutdown().await;
    assert!(waits, "the connection was read on");
    assert!(!read_on, "it was read on past the bound");
    assert!(stayed, "DROPPED: a peer this node did not listen to was taken out as silent");
}

/// **A member does not pass its share by many short connections** (the third review): each ends before it has brought as many frames as a connection is looked at after.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn short_connections_are_charged_to_their_member() {
    const AT_MOST: usize = 10_000;
    let b = node(alloc_port(), &[], |c| c.max_seen_entries = 100).await;
    b.task_ctx.seen.hold_at_most(AT_MOST);
    let (me, caller) = (b.node_id().clone(), id(alloc_port()));
    let begun = Instant::now();
    for c in 1..=120u64 {
        let mut wire = tokio::net::TcpStream::connect(me.to_socket_addr()).await.unwrap();
        let mut out: Vec<u8> = Vec::new();
        for i in 0..255 {
            let signal = WireMessage::Signal {
                ttl: 1, nonce: (c << 32 | i).wrapping_mul(0x9E37_79B9_7F4A_7C15), from: 0xF0, to: b.task_ctx.names.mine(), sender: caller.clone(),
                scope: SignalScope::Individual(me.clone()), kind: Arc::from("t.short"), payload: Bytes::from_static(b"x"), hlc_seq: None,
            };
            crate::framing::write_frame(&mut out, &mycelium_core::codec::wire_to_bytes(&signal)).await.unwrap();
        }
        let _ = tokio::time::timeout(Duration::from_millis(500), async { use tokio::io::AsyncWriteExt; let _ = wire.write_all(&out).await; let _ = wire.shutdown().await; }).await;
    }
    let waited = crate::restarted_peer_tests::until(Duration::from_secs(20), || b.system_stats().seen_set_waits > 0).await;
    tokio::time::sleep(Duration::from_secs(1)).await;
    let (held, took) = (b.task_ctx.seen.len(), begun.elapsed());
    b.shutdown().await;
    // What the connections open at once bring beside each other is charged as they end.
    assert!(held < AT_MOST + AT_MOST / 2, "UNBOUNDED: {held} nonces are held where {AT_MOST} may be, after {took:?}");
    assert!(waited, "no connection waited");
}
