//! **#864: a node's own RPC request is never dropped silently on a full queue toward its target**
//! (`docs/design/gateway-own-flood.md`, PR 1). Two plaintext nodes, or a line of three; the requester's data writer to
//! the target held in a write ([`TEST_WRITE_HOLD`]) with its channel full, or held in its connect. Assertions are
//! structural — what the target served, what the requester answered and counted — never a duration. Each was seen
//! failing first with the request sent as before #864 (`emit_signal` through the shard; its hand-off drops a frame
//! whose writer queue is full), or with the plant its doc names.

use crate::agent::rpc::RpcError;
use crate::test_util::alloc_port;
use crate::{GossipAgent, GossipConfig, NodeId};
use bytes::Bytes;
use mycelium_core::ops::TEST_REQUESTS_WAITING;
use mycelium_core::writer::{WriteHold, TEST_CONNECT_HOLD, TEST_WRITE_HOLD};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

/// Wait for a condition, bounded (a liveness bound, not an assertion on time).
async fn until(within: Duration, mut f: impl FnMut() -> bool) -> bool {
    let deadline = tokio::time::Instant::now() + within;
    while tokio::time::Instant::now() < deadline {
        if f() {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    f()
}

fn id(port: u16) -> NodeId {
    NodeId::new("127.0.0.1", port).unwrap()
}

fn data_connected(a: &GossipAgent, peer: &NodeId) -> bool {
    a.peer_writers.pin().get(peer).is_some_and(|e| e.is_live() && e.connected.load(Ordering::Acquire))
}

/// Requests now waiting at `a`… toward `peer` for room (the test hook in `emit_request`).
fn waiting_toward(peer: &NodeId) -> u64 {
    TEST_REQUESTS_WAITING.pin().get(&peer.to_string()).map_or(0, |c| c.load(Ordering::SeqCst))
}

type HookMap = std::sync::LazyLock<papaya::HashMap<String, Arc<WriteHold>>>;

/// Removes the hooks it set when dropped, so a failing test leaves no hold behind.
struct Hooks(Vec<(&'static HookMap, String)>);

impl Hooks {
    fn hold(&mut self, map: &'static HookMap, key: String) -> Arc<WriteHold> {
        let h = WriteHold::new();
        map.pin().insert(key.clone(), Arc::clone(&h));
        self.0.push((map, key));
        h
    }
}

impl Drop for Hooks {
    fn drop(&mut self) {
        for (map, key) in &self.0 {
            if let Some(h) = map.pin().remove(key) {
                h.release();
            }
        }
    }
}

/// Two plaintext nodes, A bootstrapping to B; B serves `room.echo`, counting each request it serves.
async fn pair() -> (Arc<GossipAgent>, Arc<GossipAgent>, NodeId, Arc<AtomicUsize>) {
    let (pa, pb) = (alloc_port(), alloc_port());
    let (na, nb) = (id(pa), id(pb));
    let mut cb = GossipConfig::default();
    cb.bind_port = pb;
    cb.health_check_max_jitter_ms = 50;
    let b = Arc::new(GossipAgent::new(nb.clone(), cb));
    b.start().await.unwrap();
    let mut ca = GossipConfig::default();
    ca.bind_port = pa;
    ca.bootstrap_peers = vec![nb.clone()];
    ca.health_check_max_jitter_ms = 50;
    let a = Arc::new(GossipAgent::new(na.clone(), ca));
    a.start().await.unwrap();
    assert!(until(Duration::from_secs(15), || data_connected(&a, &nb) && b.peers().contains(&na)).await, "A and B never connected");
    let served = Arc::new(AtomicUsize::new(0));
    serve(&b, &served);
    (a, b, nb, served)
}

fn serve(b: &Arc<GossipAgent>, served: &Arc<AtomicUsize>) {
    let mut rx = b.service().rpc_rx("room.echo");
    let (b2, s) = (Arc::clone(b), Arc::clone(served));
    tokio::spawn(async move {
        while let Some(req) = rx.recv().await {
            s.fetch_add(1, Ordering::SeqCst);
            b2.service().rpc_respond(&req, req.payload());
        }
    });
}

/// Hold A's data writer to `nb` in a write, then fill its channel with A's own gossip.
async fn hold_and_fill(a: &GossipAgent, nb: &NodeId, hooks: &mut Hooks) -> Arc<WriteHold> {
    let hold = hooks.hold(&TEST_WRITE_HOLD, nb.to_string());
    let mut i = 0u64;
    assert!(until(Duration::from_secs(10), || {
        i += 1;
        let _ = a.kv().set(format!("room/fill/{i}"), b"x".to_vec());
        hold.reached.load(Ordering::SeqCst) >= 1
    }).await, "A's data writer never reached its hold");
    assert!(until(Duration::from_secs(20), || {
        for _ in 0..64 {
            i += 1;
            let _ = a.kv().set(format!("room/fill/{i}"), b"x".to_vec());
        }
        a.peer_writers.pin().get(nb).is_some_and(|e| e.tx.capacity() == 0)
    }).await, "A's data writer channel to B never filled");
    assert!(data_connected(a, nb), "the held writer still holds its socket");
    hold
}

/// **The held writer, released in time: the request waits for room and is served exactly once.** A's writer to B is
/// held with its channel full of A's own gossip; A calls B. The request waits (the hook sees it waiting, by
/// structure); the hold is released; B serves it once and A has the answer, counted `direct` and `room_waits`.
/// Seen failing first with the request sent as before #864: the shard's hand-off found the writer's queue full and
/// dropped it — nothing ever waited, B served nothing, and the call timed out.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_request_behind_a_full_writer_waits_for_room_and_is_served_once() {
    let (a, b, nb, served) = pair().await;
    let mut hooks = Hooks(Vec::new());
    let hold = hold_and_fill(&a, &nb, &mut hooks).await;
    let a2 = Arc::clone(&a);
    let nb2 = nb.clone();
    let call = tokio::spawn(async move { a2.service().rpc_call(nb2, "room.echo", Bytes::from_static(b"once"), Duration::from_secs(30)).await });
    let waited = until(Duration::from_secs(10), || waiting_toward(&nb) == 1).await;
    hold.release();
    let reply = tokio::time::timeout(Duration::from_secs(40), call).await.expect("answered").unwrap();
    let s = &a.task_ctx.request_sends;
    let (direct, room_waits, not_sent) = (s.direct.load(Ordering::Relaxed), s.room_waits.load(Ordering::Relaxed), s.not_sent.load(Ordering::Relaxed));
    drop(hooks);
    a.shutdown().await;
    b.shutdown().await;
    assert!(waited, "DROPPED: the request never waited for room behind the full writer");
    assert_eq!(reply, Ok(Bytes::from_static(b"once")));
    assert_eq!(served.load(Ordering::SeqCst), 1, "served exactly once");
    assert_eq!((direct, room_waits, not_sent), (1, 1, 0));
}

/// **The held writer, past the call's timeout: `NotSent`, and nothing reaches the target.** As above with a 1.5 s
/// timeout and the hold kept: A answers [`RpcError::NotSent`] — nothing left A — counted `not_sent`; once the hold is
/// released and A's writer has drained everything it held, B has served nothing. Seen failing first with the request
/// sent as before #864: the answer was `Timeout` (unknown) for a request that had been dropped on A.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_request_whose_writer_stays_full_past_its_timeout_is_not_sent() {
    let (a, b, nb, served) = pair().await;
    let mut hooks = Hooks(Vec::new());
    let hold = hold_and_fill(&a, &nb, &mut hooks).await;
    let reply = a.service().rpc_call(nb.clone(), "room.echo", Bytes::from_static(b"never"), Duration::from_millis(1_500)).await;
    let not_sent = a.task_ctx.request_sends.not_sent.load(Ordering::Relaxed);
    hold.release();
    let unsent = a.task_ctx.gossip_txs.unsent().clone();
    let drained = until(Duration::from_secs(30), || unsent.get() == 0).await;
    drop(hooks);
    a.shutdown().await;
    b.shutdown().await;
    assert_eq!(reply, Err(RpcError::NotSent), "the request never left A: a negative, not unknown");
    assert_eq!(not_sent, 1);
    assert!(drained, "A's writer drained what it held");
    assert_eq!(served.load(Ordering::SeqCst), 0, "B never received the request");
}

/// **Q4: a writer with no connected socket is not waited on; the request goes through the shard, counted.** A's
/// writer to B is ended (its eviction signal) and respawned into a connect held open, so it exists, live, without a socket (as in its
/// reconnect backoff, where it drops whatever it takes). A calls B: the request is given to the shard — counted
/// `via_shard` and `via_shard_unconnected`, nothing `direct` — and once the connect is released it is delivered and
/// served once. Seen failing first with Q4's test planted out (the unconnected writer offered the request directly):
/// counted `direct`, `via_shard_unconnected` 0.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_request_to_a_writer_without_a_socket_goes_through_the_shard_counted() {
    let (a, b, nb, served) = pair().await;
    let mut hooks = Hooks(Vec::new());
    let connect = hooks.hold(&TEST_CONNECT_HOLD, nb.to_string());
    if let Some(e) = a.peer_writers.pin().get(&nb) {
        let _ = e.peer_shutdown.send(true);
    }
    // The next frame toward B — A's own gossip, or the writes below — respawns the writer, which stops in its connect.
    let mut i = 0u64;
    assert!(until(Duration::from_secs(10), || {
        i += 1;
        let _ = a.kv().set(format!("room/respawn/{i}"), b"x".to_vec());
        connect.reached.load(Ordering::SeqCst) >= 1
    }).await, "A's respawned writer never reached its connect");
    assert!(a.peer_writers.pin().get(&nb).is_some_and(|e| e.is_live() && !e.connected.load(Ordering::Acquire)), "the writer is live without a socket");
    let a2 = Arc::clone(&a);
    let nb2 = nb.clone();
    let call = tokio::spawn(async move { a2.service().rpc_call(nb2, "room.echo", Bytes::from_static(b"q4"), Duration::from_secs(30)).await });
    let s = &a.task_ctx.request_sends;
    let routed = until(Duration::from_secs(10), || s.via_shard_unconnected.load(Ordering::Relaxed) == 1).await;
    connect.release();
    let reply = tokio::time::timeout(Duration::from_secs(40), call).await.expect("answered").unwrap();
    let counts = (s.direct.load(Ordering::Relaxed), s.via_shard.load(Ordering::Relaxed), s.via_shard_unconnected.load(Ordering::Relaxed), s.not_sent.load(Ordering::Relaxed));
    drop(hooks);
    a.shutdown().await;
    b.shutdown().await;
    assert!(routed, "Q4: the request was not given to the shard while A's writer had no socket: {counts:?}");
    assert_eq!(reply, Ok(Bytes::from_static(b"q4")));
    assert_eq!(served.load(Ordering::SeqCst), 1);
    assert_eq!(counts, (0, 1, 1, 0), "(direct, via_shard, via_shard_unconnected, not_sent)");
}

/// **The relay fallback: a target with no writer of its own is reached through the shard, counted.** A strict line
/// A → R → P (A capped to one active connection, SWIM off): A has no writer to P, so its request goes to the shard —
/// counted `via_shard`, not `unconnected`, nothing `direct` — and R relays it; P serves it once and A has the answer.
/// Seen failing first with the fallback planted out (no connected writer answered `NotSent`): the call was refused
/// though P was reachable.
///
/// **The line is strict because P cannot learn A** (`max_peers = 1`: P's table holds only R, because R is the only
/// node that dials it — A is capped to R — and the cap drops every peer R's Pings list). A's cap bounds only the peers A dials: a node answers a peer that
/// dials it on its own writer — the ping-back to a connection's first Ping, the reply to a `StateRequest`. With P
/// uncapped, P heard of A from R, and its health tick 10 s after start pinged A and pulled A's state; A's answers
/// opened a writer to P, and the assertion below failed whenever the line took that long to link (a loaded CI run).
/// Seen failing first with the check moved past P's second tick: A had a writer to P (spawned by the ping-back or
/// the `StateResponse`), on main and with the first-Ping answer of 2026-12-15 reverted; with `max_peers = 1` it has none.
///
/// **And because A does not learn P** (`max_peers = 1` at A too). A node that knows more members than its set holds asks up to three of them for a route
/// without SWIM (`route_ask`), on links of its own, and its own call goes straight to a member it knows (#1194). R's Pings name P: at its next health tick A, with one
/// place and two members, dialled P, and a loaded CI run came past that tick before the check.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_request_with_no_direct_writer_is_relayed_through_the_shard_counted() {
    let (pa, pr, pp) = (alloc_port(), alloc_port(), alloc_port());
    let mk = |port: u16, boots: Vec<NodeId>, max_active: usize, max_peers: usize| {
        let mut c = GossipConfig::default();
        c.bind_port = port;
        c.bootstrap_peers = boots;
        c.reconnect_backoff_secs = 1;
        c.max_active_connections = max_active;
        c.max_peers = max_peers;
        c.swim_failure_detector = false;
        // SWIM off: a link forms only at the dialler's first health-monitor Ping, after the start-up jitter (by default
        // up to 5 s, a third of this poll's budget). Capped, as in `lib_tests::test_individual_signal_reaches_unpeered_target_via_relay` (#1135).
        c.health_check_max_jitter_ms = 50;
        Arc::new(GossipAgent::new(id(port), c))
    };
    let unbounded = GossipConfig::default().max_peers;
    let p = mk(pp, vec![], 0, 1);
    let r = mk(pr, vec![id(pp)], 0, unbounded);
    let a = mk(pa, vec![id(pr)], 1, 1);
    p.start().await.unwrap();
    r.start().await.unwrap();
    a.start().await.unwrap();
    // Linked both ways: R knows A and P, and P knows R — P's answer goes back by relay too.
    let linked = || r.peers().contains(&id(pa)) && r.peers().contains(&id(pp)) && p.peers().contains(&id(pr)) && a.peers().contains(&id(pr));
    assert!(until(Duration::from_secs(15), linked).await, "the line never linked");
    let served = Arc::new(AtomicUsize::new(0));
    serve(&p, &served);
    assert!(!p.peers().contains(&id(pa)), "P never learns A, so never dials it");
    assert!(a.peer_writers.pin().get(&id(pp)).is_none(), "A has no writer to P: the line is strict");
    let reply = a.service().rpc_call(id(pp), "room.echo", Bytes::from_static(b"relayed"), Duration::from_secs(20)).await;
    let s = &a.task_ctx.request_sends;
    let counts = (s.direct.load(Ordering::Relaxed), s.via_shard.load(Ordering::Relaxed), s.via_shard_unconnected.load(Ordering::Relaxed), s.not_sent.load(Ordering::Relaxed));
    let straight = a.peer_writers.pin().get(&id(pp)).is_some();
    a.shutdown().await;
    r.shutdown().await;
    p.shutdown().await;
    assert!(!straight, "A called P on a link of its own, not through R");
    assert_eq!(reply, Ok(Bytes::from_static(b"relayed")), "{counts:?} served {}", served.load(Ordering::SeqCst));
    assert_eq!(served.load(Ordering::SeqCst), 1);
    assert_eq!(counts, (0, 1, 0, 0), "(direct, via_shard, via_shard_unconnected, not_sent)");
}

/// **§226's line: B; R bootstrapping to B, its data writer to B connected; then A, bootstrapping to R, whose every
/// dial to B times out** — `TEST_CONNECT_PAUSE_MS` past A's 1 s `handshake_timeout_ms` — so A's writer to B fails its
/// connect and **backs off** (`WriterEntry::backing_off`), as toward a peer that does not answer this node. R's writer
/// is connected before the pause is set and does not idle out, so only A's dials fail: B is reachable through R and
/// not from A, the asymmetric reachability §226 is about. A's backoff is 1 s and the flag stays set through every
/// failed redial. `pin` pins B at A (`connect_peer`), whose warm-up Ping opens A's writer at once; without it A's own
/// gossip, flooded to its forwarding targets, does — so B is one of them. The pause is removed when `Pause` drops.
async fn backing_off_through_a_relay(pin: bool) -> (Arc<GossipAgent>, Arc<GossipAgent>, Arc<GossipAgent>, NodeId, Pause) {
    backing_off_through_a_relay_idle(pin, 0).await
}

/// [`backing_off_through_a_relay`] with A's `writer_idle_timeout_secs` set to `a_idle_secs`.
async fn backing_off_through_a_relay_idle(pin: bool, a_idle_secs: u64) -> (Arc<GossipAgent>, Arc<GossipAgent>, Arc<GossipAgent>, NodeId, Pause) {
    let (pa, pr, pb) = (alloc_port(), alloc_port(), alloc_port());
    let (na, nr, nb) = (id(pa), id(pr), id(pb));
    let mk = |port: u16, boots: Vec<NodeId>| {
        let mut c = GossipConfig::default();
        c.bind_port = port;
        c.bootstrap_peers = boots;
        c.health_check_max_jitter_ms = 50;
        c.writer_idle_timeout_secs = 0;
        c.reconnect_backoff_secs = 1;
        Arc::new(GossipAgent::new(id(port), c))
    };
    let b = mk(pb, vec![]);
    b.start().await.unwrap();
    let r = mk(pr, vec![nb.clone()]);
    r.start().await.unwrap();
    assert!(until(Duration::from_secs(15), || data_connected(&r, &nb) && b.peers().contains(&nr)).await, "R and B never connected");
    let pause = Pause::new(&nb);
    let a = {
        let mut c = GossipConfig::default();
        c.bind_port = pa;
        c.bootstrap_peers = vec![nr.clone()];
        c.health_check_max_jitter_ms = 50;
        c.writer_idle_timeout_secs = a_idle_secs;
        c.reconnect_backoff_secs = 1;
        c.handshake_timeout_ms = 1_000;
        Arc::new(GossipAgent::new(na.clone(), c))
    };
    a.start().await.unwrap();
    assert!(until(Duration::from_secs(15), || data_connected(&a, &nr) && r.peers().contains(&na)).await, "A and R never connected");
    let mut i = 0u64;
    assert!(until(Duration::from_secs(20), || {
        i += 1;
        if pin { a.connect_peer(nb.clone()); }
        let _ = a.kv().set(format!("route/spawn/{i}"), b"x".to_vec());
        backing_off(&a, &nb)
    }).await, "A's writer to B never backed off");
    assert!(data_connected(&r, &nb), "R's writer to B is connected: the relay reaches B");
    (a, r, b, nb, pause)
}

/// A's live writer to `peer` is backing off (its last dial failed).
fn backing_off(a: &GossipAgent, peer: &NodeId) -> bool {
    a.peer_writers.pin().get(peer).is_some_and(|e| e.is_live() && e.backing_off.load(Ordering::Acquire))
}

/// Every writer's dial to `peer` sleeps past its connect timeout until this drops.
struct Pause(String);

impl Pause {
    fn new(peer: &NodeId) -> Self {
        mycelium_core::writer::TEST_CONNECT_PAUSE_MS.pin().insert(peer.to_string(), 600_000);
        Self(peer.to_string())
    }
}

impl Drop for Pause {
    fn drop(&mut self) {
        mycelium_core::writer::TEST_CONNECT_PAUSE_MS.pin().remove(&self.0);
    }
}

/// An Individual emit from A to B (§226's line) arrives at B while A's writer to B is backing off; once B answers A's
/// dials again, A's writer connects and the next emit takes the direct route.
async fn emit_arrives_through_the_relay(pin: bool) {
    let (a, r, b, nb, pause) = backing_off_through_a_relay(pin).await;
    let mut rx = b.mesh().signal_rx("route.probe");
    let fallbacks_before = a.system_stats().individual_flood_fallbacks;
    assert!(a.mesh().emit("route.probe", crate::SignalScope::Individual(nb.clone()), Bytes::from_static(b"p")));
    let got = tokio::time::timeout(Duration::from_secs(15), rx.recv()).await;
    let fallbacks = a.system_stats().individual_flood_fallbacks - fallbacks_before;
    // B comes back for A: the pause is removed, A's next frame toward B redials once the backoff ends, the writer
    // connects, and the direct route is taken again — the next emit is received and not counted a fallback.
    drop(pause);
    let mut i = 0u64;
    let reconnected = until(Duration::from_secs(20), || {
        i += 1;
        if pin { a.connect_peer(nb.clone()); }
        let _ = a.kv().set(format!("route/back/{i}"), b"x".to_vec());
        data_connected(&a, &nb) && !backing_off(&a, &nb)
    }).await;
    let mut late = None;
    if reconnected {
        let before = a.system_stats().individual_flood_fallbacks;
        assert!(a.mesh().emit("route.probe", crate::SignalScope::Individual(nb.clone()), Bytes::from_static(b"q")));
        let got = tokio::time::timeout(Duration::from_secs(15), rx.recv()).await;
        late = Some((got, a.system_stats().individual_flood_fallbacks - before));
    }
    a.shutdown().await;
    r.shutdown().await;
    b.shutdown().await;
    let got = got.unwrap_or_else(|_| panic!("pin = {pin}: B never received the emit while A's writer to B was backing off"));
    assert_eq!(got.map(|s| s.payload), Some(Bytes::from_static(b"p")));
    assert!(fallbacks >= 1, "the fallback is counted");
    assert!(reconnected, "pin = {pin}: A's writer to B never connected once B answered again");
    let (got, fallbacks) = late.expect("emitted once reconnected");
    assert_eq!(got.expect("B received the emit sent once reconnected").map(|s| s.payload), Some(Bytes::from_static(b"q")),
        "one copy of each emit: B's seen-set dropped any later copy of the first");
    assert_eq!(fallbacks, 0, "pin = {pin}: reconnected, the emit took the direct route");
}

/// **§226: an Individual emit to a pinned peer whose writer backs off arrives through a relay**, and the route is
/// direct again once the peer answers. Seen failing first with the pre-§226 rule (a pin always takes the direct route):
/// B never received the emit while A's writer was backing off.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_individual_emit_to_a_pinned_peer_backing_off_arrives_through_a_relay() {
    emit_arrives_through_the_relay(true).await;
}

/// **§226: the same for a forwarding target, not pinned.** Seen failing first with the pre-§226 rule (a forwarding
/// target always takes the direct route): B never received the emit while A's writer was backing off.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_individual_emit_to_a_target_backing_off_arrives_through_a_relay() {
    emit_arrives_through_the_relay(false).await;
}

/// **§226 on #864's request path: a request to a pinned peer whose writer backs off is relayed and served.** The
/// request is given to the shard (`via_shard_unconnected`, Q4), which floods it; R relays it, B serves it once, and A
/// has the answer — all while A's dials to B time out. Seen failing first with the pre-§226 rule: the shard handed the
/// request straight back to the backing-off writer, and the call timed out (`Err(Timeout)`).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_request_to_a_pinned_peer_backing_off_is_relayed_and_served() {
    let (a, r, b, nb, pause) = backing_off_through_a_relay(true).await;
    let served = Arc::new(AtomicUsize::new(0));
    serve(&b, &served);
    let reply = a.service().rpc_call(nb, "room.echo", Bytes::from_static(b"pinned"), Duration::from_secs(15)).await;
    let s = &a.task_ctx.request_sends;
    let unconnected = s.via_shard_unconnected.load(Ordering::Relaxed);
    let n = served.load(Ordering::SeqCst);
    drop(pause);
    a.shutdown().await;
    r.shutdown().await;
    b.shutdown().await;
    assert_eq!(reply, Ok(Bytes::from_static(b"pinned")), "served {n}");
    assert_eq!(n, 1);
    assert_eq!(unconnected, 1, "the request went to the shard: A's writer to B had no socket");
}

/// **#1005's review, S1: a writer still on its first dial takes the frame direct, and no fallback is counted.** A
/// pins B (a pair, no relay) with A's dial to B held (`TEST_CONNECT_HOLD`): its writer is live, not connected, not
/// backing off. An emit to B is handed to that writer alone — not counted a fallback — and B receives it once the dial
/// is released. Seen failing first with #1005's first rule (direct only while connected): the emit was counted a
/// fallback (left 1, right 0).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_frame_to_a_dialling_writer_goes_direct_and_arrives_once_it_connects() {
    let (pa, pb) = (alloc_port(), alloc_port());
    let (na, nb) = (id(pa), id(pb));
    let mut cb = GossipConfig::default();
    cb.bind_port = pb;
    cb.health_check_max_jitter_ms = 50;
    let b = Arc::new(GossipAgent::new(nb.clone(), cb));
    b.start().await.unwrap();
    let mut rx = b.mesh().signal_rx("route.probe");
    let mut hooks = Hooks(Vec::new());
    let connect = hooks.hold(&TEST_CONNECT_HOLD, nb.to_string());
    let mut ca = GossipConfig::default();
    ca.bind_port = pa;
    ca.health_check_max_jitter_ms = 50;
    let a = Arc::new(GossipAgent::new(na.clone(), ca));
    a.start().await.unwrap();
    a.connect_peer(nb.clone());
    assert!(until(Duration::from_secs(10), || connect.reached.load(Ordering::SeqCst) >= 1).await, "A's dial to B never began");
    let dialling = a.peer_writers.pin().get(&nb).is_some_and(|e| e.is_live() && !e.connected.load(Ordering::Acquire) && !e.backing_off.load(Ordering::Acquire));
    let before = a.system_stats().individual_flood_fallbacks;
    assert!(a.mesh().emit("route.probe", crate::SignalScope::Individual(nb.clone()), Bytes::from_static(b"d")));
    // The shard has handled the emit once the writer's queue holds it beside the warm-up Ping (the dial holds both).
    let handed = until(Duration::from_secs(10), || a.peer_writers.pin().get(&nb).is_some_and(|e| e.tx.max_capacity() - e.tx.capacity() >= 1)).await;
    let fallbacks = a.system_stats().individual_flood_fallbacks - before;
    connect.release();
    let got = tokio::time::timeout(Duration::from_secs(15), rx.recv()).await;
    drop(hooks);
    a.shutdown().await;
    b.shutdown().await;
    assert!(dialling, "A's writer to B was dialling: live, not connected, not backing off");
    assert!(handed, "the emit reached A's writer queue");
    assert_eq!(fallbacks, 0, "a dialling writer takes the direct route");
    assert_eq!(got.expect("B received the emit").map(|s| s.payload), Some(Bytes::from_static(b"d")));
}

/// **§226's review, R2-S1: traffic sparser than the idle timeout still floods.** A pins B, which it cannot dial, with a
/// 1 s `writer_idle_timeout_secs`. A first emit arrives through R. Then A's writer to B lets its idle deadline pass
/// (seen through `TEST_IDLE_DECISIONS`, so more than the idle timeout has passed with no frame), and a second emit
/// must arrive through R too. Seen failing first with the writer closing on idle as before: the writer closed, the
/// second emit spawned a writer with a clear `backing_off`, took the direct route and was lost at its failed dial (B
/// never received it).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn emits_to_an_unreachable_pin_sparser_than_the_idle_timeout_all_arrive_through_a_relay() {
    let (a, r, b, nb, pause) = backing_off_through_a_relay_idle(true, 1).await;
    let decisions = Arc::new(mycelium_core::writer::IdleDecisions::default());
    mycelium_core::writer::TEST_IDLE_DECISIONS.pin().insert(nb.to_string(), Arc::clone(&decisions));
    let mut rx = b.mesh().signal_rx("route.probe");
    assert!(a.mesh().emit("route.probe", crate::SignalScope::Individual(nb.clone()), Bytes::from_static(b"1")));
    let first = tokio::time::timeout(Duration::from_secs(15), rx.recv()).await;
    let idled = until(Duration::from_secs(20), || {
        decisions.held_backing_off.load(Ordering::SeqCst) + decisions.closes.load(Ordering::SeqCst) >= 1
    }).await;
    let closes = decisions.closes.load(Ordering::SeqCst);
    assert!(a.mesh().emit("route.probe", crate::SignalScope::Individual(nb.clone()), Bytes::from_static(b"2")));
    let second = tokio::time::timeout(Duration::from_secs(15), rx.recv()).await;
    mycelium_core::writer::TEST_IDLE_DECISIONS.pin().remove(&nb.to_string());
    drop(pause);
    a.shutdown().await;
    r.shutdown().await;
    b.shutdown().await;
    assert_eq!(first.expect("B received the first emit").map(|s| s.payload), Some(Bytes::from_static(b"1")));
    assert!(idled, "A's writer to B never reached its idle deadline");
    let second = second.unwrap_or_else(|_| panic!("B never received the emit sent after the idle timeout (idle closes {closes})"));
    assert_eq!(second.map(|s| s.payload), Some(Bytes::from_static(b"2")));
    assert_eq!(closes, 0, "A's writer to B, backing off, did not close on idle");
}

/// **§226's review, R2-S1: `disconnect_peer` ends the pin's writer when it is backing off** — the idle arm no longer
/// does, so without this it would stay until an eviction or shutdown. Seen failing first without the eviction in
/// `disconnect_peer`: the writer was not told to stop.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn disconnect_peer_ends_a_pinned_writer_that_is_backing_off() {
    let (a, r, b, nb, pause) = backing_off_through_a_relay(true).await;
    let stop = a.peer_writers.pin().get(&nb).map(|e| Arc::clone(&e.peer_shutdown)).expect("A has a writer to B");
    a.disconnect_peer(&nb);
    let stopped = *stop.borrow();
    drop(pause);
    a.shutdown().await;
    r.shutdown().await;
    b.shutdown().await;
    assert!(stopped, "disconnect_peer told the backing-off writer to stop");
}

/// **A copy that never left is no answer to the call** (#753). B refuses A's call `unknown_signer`; by then A's writer to B is
/// held and full, so the next copy finds no room until the call's timeout. The answer is B's refusal, by which nothing
/// ran, and not `NotSent`, which would say that nothing was sent.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_copy_that_found_no_room_leaves_the_refusal_as_the_answer() {
    const REFUSAL: &[u8] = br#"{"error":"caller context refused: caller context signer is not a trusted key for the gateway","reason":"unknown_signer"}"#;
    let (a, b, nb, _served) = pair().await;
    let (came, comes) = tokio::sync::oneshot::channel::<()>();
    let (full, is_full) = tokio::sync::oneshot::channel::<()>();
    {
        let (b2, mut rx) = (Arc::clone(&b), b.service().rpc_rx("room.refused"));
        tokio::spawn(async move {
            let first = rx.recv().await.expect("the call");
            let _ = came.send(());
            let _ = is_full.await;
            b2.service().rpc_respond(&first, REFUSAL.to_vec());
        });
    }
    let (a2, nb2) = (Arc::clone(&a), nb.clone());
    let call = tokio::spawn(async move {
        crate::agent::gateway_caller::call_until_known(&a2.task_ctx, nb2, "room.refused".into(), Bytes::from_static(b"go"), Duration::from_secs(25), || false).await
    });
    tokio::time::timeout(Duration::from_secs(20), comes).await.expect("B has the call").unwrap();
    let mut hooks = Hooks(Vec::new());
    let hold = hold_and_fill(&a, &nb, &mut hooks).await;
    full.send(()).unwrap();
    let reply = tokio::time::timeout(Duration::from_secs(40), call).await.expect("answered").unwrap();
    let not_sent = a.task_ctx.request_sends.not_sent.load(Ordering::Relaxed);
    hold.release();
    drop(hooks);
    a.shutdown().await;
    b.shutdown().await;
    assert_eq!(not_sent, 1, "the second copy found no room");
    assert_eq!(reply, Ok(Bytes::from_static(REFUSAL)));
}
