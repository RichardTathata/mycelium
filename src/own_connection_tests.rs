//! **Whose call is it?** Under `[tls]` a request counts as its sender's act on a connection that the sender's own certificate made, with a key that still counts; or
//! with the sender's signature. On no other way, and refusing one way never makes a call run twice (`OwnCall`, `gateway_caller::verify_at`).

use crate::framing::WireMessage;
use crate::process_name_tests::by_relays;
use crate::restarted_peer_tests::{connected, doors, fleet, story, until};
use crate::restarted_tls_tests::{over, tls_dir};
use crate::signal::SignalScope;
use crate::{GossipAgent, NodeId, RequestPrincipal};
use bytes::{BufMut, Bytes, BytesMut};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const WHO: &str = "t.who-calls";

/// What a handler was given: whose act the node takes it for, whether it was signed, and the payload.
type Ran = Arc<Mutex<Vec<(String, bool, Bytes)>>>;

fn serve(on: &Arc<GossipAgent>) -> Ran {
    let (ran, mut rx) = (Ran::default(), on.service().rpc_rx(WHO));
    let (on, r) = (Arc::clone(on), Arc::clone(&ran));
    tokio::spawn(async move {
        while let Some(req) = rx.recv().await {
            let who = match on.request_principal(&req) { Ok(RequestPrincipal::Node(n)) => n.to_string(), other => format!("{other:?}") };
            r.lock().unwrap().push((who, req.has_caller_context(), req.payload()));
            on.service().rpc_respond(&req, req.payload());
        }
    });
    ran
}

fn not_shown(a: &GossipAgent) -> u64 {
    let refused = a.task_ctx.caller_refusals.to_json();
    ["missing", "sender_not_shown"].iter().filter_map(|why| refused[*why].as_u64()).sum()
}

async fn call(from: &GossipAgent, to: &NodeId, body: &'static str) -> Result<Bytes, crate::RpcError> {
    from.service().rpc_call(to.clone(), WHO, Bytes::from_static(body.as_bytes()), Duration::from_secs(20)).await
}

/// The scene of [`by_relays`] at rest: `b` has `a`'s key, and a call has gone round. The first after a link is cut can wait in the writer whose dial then fails, and be lost with
/// it (`dial_failed`), signed or not.
async fn settled(a: &Arc<GossipAgent>, b: &Arc<GossipAgent>) -> bool {
    let (on, mut rx) = (Arc::clone(b), b.service().rpc_rx("t.settle"));
    let serving = tokio::spawn(async move { while let Some(q) = rx.recv().await { on.service().rpc_respond(&q, q.payload()); } });
    let known = until(Duration::from_secs(90), || !b.task_ctx.trusted_keys(a.node_id()).is_empty()).await;
    let mut round = false;
    for _ in 0..10 {
        round = a.service().rpc_call(b.node_id().clone(), "t.settle", Bytes::from_static(b"?"), Duration::from_secs(3)).await.is_ok_and(|answer| &answer[..] == b"?");
        if round { break; }
    }
    serving.abort();
    known && round
}

/// What the nodes of [`by_relays`] know of a call from `a` to `b` that was lost.
fn lost_by(nodes: &[Arc<GossipAgent>], a: &GossipAgent, b: &GossipAgent) -> String {
    format!("caller {}; relays to the callee {} and {}, to the caller {} and {}; callee {}, refused {}", story(a, b.node_id()), story(&nodes[1], b.node_id()), story(&nodes[2], b.node_id()),
        story(&nodes[1], a.node_id()), story(&nodes[2], a.node_id()), story(b, a.node_id()), b.task_ctx.caller_refusals.to_json())
}

/// `via` sends `to`, on its own connection, a request in `named`'s name: `frame` stands between the nonce and the body.
fn in_the_name_of(named: &NodeId, via: &GossipAgent, to: &GossipAgent, process: u64, frame: &[u8], body: &[u8]) {
    let mut payload = BytesMut::new();
    payload.put_u64_le(fastrand::u64(1..));
    payload.put(frame);
    payload.put(body);
    let msg = WireMessage::Signal {
        ttl: 3, nonce: fastrand::u64(1..), from: 0xF0, to: process, sender: named.clone(), scope: SignalScope::Individual(to.node_id().clone()),
        kind: Arc::from(WHO), payload: payload.freeze(), hlc_seq: None,
    };
    let _ = via.peer_writers.pin().get(to.node_id()).expect("a writer").tx.try_send_counted("test", mycelium_core::codec::wire_to_bytes(&msg));
}

/// "The act of the node that sends this", with a time and an id of its own.
pub(crate) fn own_act() -> Vec<u8> {
    let mut frame = vec![0x00, b'G', b'W', b'C', 1, 0, 16];
    frame.extend(mycelium_core::sim_seam::wall_now_ms().to_le_bytes());
    frame.extend(fastrand::u64(1..).to_le_bytes());
    frame
}

/// **A member cannot call as another.** C sends B a request in A's name on its own connection, by the name of B's process as a relay does and without, as its own act
/// and without any envelope. No handler runs. A's own call is taken, unsigned, for A's. On the code before, B's handler ran the one with a name, as A.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_member_cannot_call_as_another() {
    let (nodes, _) = fleet(3, over(tls_dir("as-another"))).await;
    let (a, c, b) = (&nodes[0], &nodes[1], &nodes[2]);
    let ran = serve(b);
    let linked = until(Duration::from_secs(30), || connected(c, b.node_id()) && connected(a, b.node_id()) && !b.task_ctx.trusted_keys(a.node_id()).is_empty()).await;
    let mine = b.task_ctx.names.mine();
    for (to, frame) in [(mine, own_act()), (mine, vec![]), (0, own_act()), (0, vec![])] {
        in_the_name_of(a.node_id(), c, b, to, &frame, b"as-a");
    }
    // With a name it is refused at the boundary; without, where a name is missing on another's connection.
    let refused = until(Duration::from_secs(20), || not_shown(b) >= 2).await;
    let own = call(a, b.node_id(), "as-itself").await;
    let ran = ran.lock().unwrap().clone();
    for n in &nodes { n.shutdown().await; }
    assert!(linked, "setup");
    assert!(!ran.iter().any(|(_, _, body)| &body[..] == b"as-a"), "AS ANOTHER: {ran:?}");
    assert!(refused && own.is_ok());
    assert_eq!(ran, [(a.node_id().to_string(), false, Bytes::from_static(b"as-itself"))], "A's own, unsigned, as A");
}

/// **Calls from a node whose clock was ahead do not shut out its later ones.** An own act is dated, and is refused where a signed envelope of that date is: kept until its time
/// came, a day's worth would put the window's floor a day ahead. One that is late is taken, as it always was. Seen failing first: the call at the right time was a "replay".
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn calls_dated_ahead_do_not_shut_out_the_next() {
    use crate::agent::gateway_caller::{verify_received, CallerError, CALLER_CONTEXT_MAX_AGE_MS, REPLAY_WINDOW_PER_GATEWAY};
    let (nodes, _) = fleet(2, over(tls_dir("ahead"))).await;
    let (a, b) = (&nodes[0], &nodes[1]);
    let now = mycelium_core::sim_seam::wall_now_ms();
    let came_in = |frame: u64, at: u64, id: u64| {
        let mut payload = BytesMut::new();
        payload.put_u64_le(frame);
        payload.put(&[0x00, b'G', b'W', b'C', 1, 0, 16][..]);
        payload.put_u64_le(at);
        payload.put_u64_le(id);
        verify_received(&b.task_ctx, &crate::RpcRequest::from(crate::signal::Signal {
            kind: Arc::from(WHO), scope: SignalScope::Individual(b.node_id().clone()), payload: payload.freeze(), sender: a.node_id().clone(), nonce: frame, process: 0, named: 0, straight: true,
        })).map(|_| ())
    };
    let came = |at, id| came_in(id, at, id);
    let day = 86_400_000;
    let ahead = (0..=REPLAY_WINDOW_PER_GATEWAY as u64).filter(|i| matches!(came(now + day + i, i + 1), Err(CallerError::Stale { .. }))).count();
    // Two receivers of one kind read one frame, and both have the call; another frame with it is a copy.
    let (next, beside, again) = (came(now, 1 << 40), came(now, 1 << 40), came_in(7, now, 1 << 40));
    let late = came(now - day - CALLER_CONTEXT_MAX_AGE_MS, 1 << 41);
    for n in &nodes { n.shutdown().await; }
    assert!(next.is_ok() && late.is_ok(), "SHUT OUT: the next {next:?}, a late one {late:?}");
    assert!(beside.is_ok(), "the second receiver of the kind has it too: {beside:?}");
    assert!(matches!(again, Err(CallerError::Replayed { .. })), "once: {again:?}");
    assert_eq!(ahead, REPLAY_WINDOW_PER_GATEWAY + 1, "each one dated ahead is refused");
}

/// **A node whose clock is ahead is told so, also where its key is not known**: its records are dated ahead too, and may be refused for it. Seen failing first: `sender_not_shown`, and
/// for the signed copy `unknown_signer`, which is sent again for seconds and says nothing of clocks.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_node_whose_clock_is_ahead_is_told_so() {
    use crate::agent::gateway_caller::{frame_with_context_at, node_principal, verify_received, TEST_KEYS_NOT_LEARNED};
    let (nodes, _) = fleet(2, over(tls_dir("clock-ahead"))).await;
    let (a, b) = (&nodes[0], &nodes[1]);
    let unknown = format!("{} {}", b.node_id(), a.node_id());
    TEST_KEYS_NOT_LEARNED.pin().insert(unknown.clone());
    let said = |frame: Vec<u8>, nonce: u64| {
        let mut payload = BytesMut::new();
        payload.put_u64_le(nonce);
        payload.put(&frame[..]);
        verify_received(&b.task_ctx, &crate::RpcRequest::from(crate::signal::Signal {
            kind: Arc::from(WHO), scope: SignalScope::Individual(b.node_id().clone()), payload: payload.freeze(), sender: a.node_id().clone(), nonce, process: 0, named: 0, straight: false,
        })).map(|_| ()).map_err(|e| e.code())
    };
    let now = mycelium_core::sim_seam::wall_now_ms();
    let out = [now, now + 3_600_000].map(|at| {
        let mut own = own_act();
        own[7..15].copy_from_slice(&at.to_le_bytes());
        let signed = frame_with_context_at(&a.task_ctx, b.node_id(), WHO, &node_principal(a.node_id()), &[], Bytes::from_static(b"x"), None, None, at).expect("it fits");
        (said(own, 2 * at), said(signed.to_vec(), 2 * at + 1))
    });
    TEST_KEYS_NOT_LEARNED.pin().remove(&unknown);
    for n in &nodes { n.shutdown().await; }
    assert_eq!(out, [(Err("sender_not_shown"), Err("unknown_signer")), (Err("stale"), Err("stale"))], "(unsigned, signed), now and an hour ahead");
}

/// **Bytes that this node only passes on are not its call, on this node either.** A hosted component's `mesh.emit` and an application's own send bytes as they get them, to
/// every node, this one among them: they may say "the act of the node that sends this". No handler runs, here or there; the node's call to itself does.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn bytes_a_node_passes_on_are_not_its_call() {
    let (nodes, _) = fleet(2, over(tls_dir("passed-on"))).await;
    let (a, b) = (&nodes[0], &nodes[1]);
    let (here, there) = (serve(a), serve(b));
    let linked = until(Duration::from_secs(30), || connected(a, b.node_id()) && !b.task_ctx.trusted_keys(a.node_id()).is_empty()).await;
    let mut refused = true;
    for own in [true, false] {
        let bytes = || { let mut p = BytesMut::new(); p.put_u64_le(fastrand::u64(1..)); if own { p.put(&own_act()[..]); } p.put(&b"passed-on"[..]); p.freeze() };
        for (to_all, scope) in [(true, SignalScope::Cluster), (false, SignalScope::Individual(a.node_id().clone()))] {
            for by in 0..3 {
                // Each again until it is counted: a signal to all is shed at random where a queue is not empty.
                let before = (not_shown(a), not_shown(b));
                let mut counted = false;
                for _ in 0..50 {
                    let _ = match by {
                        0 => a.mesh().emit(WHO, scope.clone(), bytes()),
                        1 => a.mesh().emit_ordered(WHO, scope.clone(), bytes()),
                        _ => a.mesh().emit_async(WHO, scope.clone(), bytes()).await,
                    };
                    counted = until(Duration::from_millis(300), || not_shown(a) > before.0 && (!to_all || not_shown(b) > before.1)).await;
                    if counted { break; }
                }
                refused &= counted;
            }
        }
    }
    let (own, other) = (call(a, a.node_id(), "its-own").await, call(a, b.node_id(), "its-own").await);
    let (here, there) = (here.lock().unwrap().clone(), there.lock().unwrap().clone());
    let counted = (not_shown(a), not_shown(b));
    for n in &nodes { n.shutdown().await; }
    assert!(linked, "setup");
    let once = [(a.node_id().to_string(), false, Bytes::from_static(b"its-own"))];
    assert_eq!((&here[..], &there[..]), (&once[..], &once[..]), "PASSED ON, taken for the node's act");
    assert!(refused && own.is_ok() && other.is_ok(), "refused {counted:?}");
}

/// **A call that turns to the relays is signed then, and runs once.** A's dials to B fail, and B is outside A's forwarding set: calls leave by two relays. B takes each for
/// A's act, and none unsigned.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_call_by_relays_is_signed_and_runs_once() {
    let (nodes, _, keeper) = by_relays(over(tls_dir("by-relays"))).await;
    let (a, b) = (&nodes[0], &nodes[3]);
    let ran = serve(b);
    let known = settled(a, b).await;
    let mut bodies = Vec::new();
    for body in ["one", "two", "three"] { bodies.push((body, call(a, b.node_id(), body).await)); }
    tokio::time::sleep(Duration::from_millis(500)).await;
    let ran = ran.lock().unwrap().clone();
    let refused = not_shown(b);
    let why = lost_by(&nodes, a, b);
    keeper.abort();
    for n in &nodes { n.shutdown().await; }
    assert!(known, "setup: the callee has the caller's key");
    assert!(bodies.iter().all(|(_, r)| r.is_ok()), "{bodies:?}; ran {ran:?}, refused {refused}; {why}");
    let want: Vec<_> = ["one", "two", "three"].iter().map(|b| (a.node_id().to_string(), true, Bytes::from_static(b.as_bytes()))).collect();
    assert_eq!((ran, refused), (want, 0));
}

/// **A call framed for the straight road turns to the relays from its writer's queue**: A's dial hangs, and the calls that waited for it go by relays. None runs twice
/// or unsigned. **A call can be lost here, and is counted**: its writer drops what it holds when its dial fails while the peer stands in the forwarding set, as it did before calls were
/// signed (`dial_failed`, `backoff`). Its caller hears nothing until its time is over.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_call_that_waited_for_a_dial_and_turned_to_relays_runs_once() {
    let (nodes, _, keeper) = by_relays(over(tls_dir("turned"))).await;
    let (a, b) = (&nodes[0], &nodes[3]);
    let ran = serve(b);
    let known = settled(a, b).await;
    // The dial neither succeeds nor is refused.
    let key = mycelium_core::writer::test_dial_key(&a.task_ctx.kv_state.dropped_frames, b.node_id().as_str());
    mycelium_core::writer::TEST_CONNECT_PAUSE_FROM_MS.pin().insert(key.clone(), 60_000);
    mycelium_core::writer::evict_peer_writer(&a.peer_writers, b.node_id());
    let given_up = || doors(a).iter().filter(|(door, _)| ["dial_failed", "backoff"].contains(door)).map(|(_, n)| n).sum::<u64>();
    let before = given_up();
    let calls: Vec<_> = (0..8).map(|i| { let (a, to) = (Arc::clone(a), b.node_id().clone()); tokio::spawn(async move {
        a.service().rpc_call(to, WHO, Bytes::from(vec![i]), Duration::from_secs(30)).await
    }) }).collect();
    let (mut answered, mut lost) = (0, Vec::new());
    for (i, c) in calls.into_iter().enumerate() { match c.await.unwrap() { Ok(_) => answered += 1, Err(e) => lost.push((i, e)) } }
    let why = format!("{lost:?}; caller {}; relays {} and {}; callee {}, refused {}", story(a, b.node_id()), story(&nodes[1], b.node_id()), story(&nodes[2], b.node_id()), story(b, a.node_id()), not_shown(b));
    tokio::time::sleep(Duration::from_millis(500)).await;
    mycelium_core::writer::TEST_CONNECT_PAUSE_FROM_MS.pin().remove(&key);
    let ran = ran.lock().unwrap().clone();
    let counted = given_up() - before;
    keeper.abort();
    for n in &nodes { n.shutdown().await; }
    let mut bodies: Vec<u8> = ran.iter().map(|(_, _, b)| b[0]).collect();
    bodies.sort_unstable();
    let distinct: std::collections::BTreeSet<u8> = bodies.iter().copied().collect();
    assert!(known, "setup: the callee has the caller's key; {why}");
    assert_eq!(distinct.len(), bodies.len(), "TWICE: {bodies:?}; {why}");
    assert!(answered == bodies.len() && answered > 0, "a call ran and its caller was not told: {answered}, {bodies:?}; {why}");
    assert!(8 - answered as u64 <= counted, "LOST and not counted: {answered} of 8 answered, {counted} counted; {why}");
    assert!(ran.iter().all(|(who, signed, _)| *who == a.node_id().to_string() && *signed), "{ran:?}");
}

/// **After a change of key the calls go unsigned on a new connection**, and none is refused meanwhile. Then a key certified later for A says that the one in use is stolen: no call of
/// A's runs from there on, though the connection stands.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_connection_whose_key_has_ended_proves_nothing() {
    let dir = tls_dir("ended");
    let (nodes, _) = fleet(2, over(dir)).await;
    let (a, b) = (&nodes[0], &nodes[1]);
    let ran = serve(b);
    let before = call(a, b.node_id(), "before").await.is_ok();
    let k1 = a.rotate_identity(Duration::from_millis(500)).await.unwrap();
    let turned = until(Duration::from_secs(60), || b.task_ctx.trusted_keys(a.node_id()) == vec![k1]).await;
    let after = call(a, b.node_id(), "after").await.is_ok();
    let counted = not_shown(b);
    let made = || a.peer_writers.pin().get(b.node_id()).filter(|w| w.is_live()).map(|w| w.link.connections_made());
    let link = made();
    let later = ed25519_dalek::SigningKey::from_bytes(&[0x71; 32]);
    let later_record = crate::test_util::certified(dir, a.node_id(), later.verifying_key().to_bytes());
    let tls = a.task_ctx.tls.get().unwrap();
    let (path, word) = crate::test_util::revocation_by(a.node_id(), tls.fleet(), (&crate::test_util::secret_pair(&later), &later_record), (k1, &tls.node_record()),
        crate::RevocationKind::Stolen, b.task_ctx.hlc.tick());
    let _ = b.kv().set(path, word);
    let turned = turned && until(Duration::from_secs(20), || !b.task_ctx.trusted_keys(a.node_id()).contains(&k1)).await;
    let ended = a.service().rpc_call(b.node_id().clone(), WHO, Bytes::from_static(b"ended"), Duration::from_secs(6)).await;
    let stands = link.is_some() && made() == link;
    let ran = ran.lock().unwrap().clone();
    for n in &nodes { n.shutdown().await; }
    let as_a = |body: &'static str| (a.node_id().to_string(), false, Bytes::from_static(body.as_bytes()));
    assert!(before && turned && after && stands, "setup: {before} {turned} {after} {stands}");
    assert_eq!(counted, 0, "a call after the change of key was refused first");
    assert_eq!(ran, [as_a("before"), as_a("after")], "ENDED: a call under an ended key ran; its caller heard {ended:?}");
}

/// **A call that meets a connection of the old key is refused once, sent again signed, and runs once.**
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_call_on_a_connection_of_the_old_key_is_sent_again_signed() {
    let (nodes, _) = fleet(2, over(tls_dir("old-link"))).await;
    let (a, b) = (&nodes[0], &nodes[1]);
    let ran = serve(b);
    crate::agent::KEEPS_ITS_LINKS.pin().insert(a.node_id().clone());
    let before = call(a, b.node_id(), "before").await.is_ok();
    let made = || a.peer_writers.pin().get(b.node_id()).map(|w| w.link.connections_made());
    let link = made();
    let k1 = a.rotate_identity(Duration::from_millis(500)).await.unwrap();
    let turned = until(Duration::from_secs(60), || b.task_ctx.trusted_keys(a.node_id()) == vec![k1]).await;
    let after = call(a, b.node_id(), "after").await.is_ok();
    let (stands, counted) = (link.is_some() && made() == link, not_shown(b));
    let ran: Vec<_> = ran.lock().unwrap().iter().map(|(who, signed, body)| (*who == a.node_id().to_string(), *signed, body.clone())).collect();
    for n in &nodes { n.shutdown().await; }
    assert!(before && turned && stands, "setup: {before} {turned} {stands}");
    assert!(after && counted == 1, "answered {after}, refused {counted}");
    assert_eq!(ran, [(true, false, Bytes::from_static(b"before")), (true, true, Bytes::from_static(b"after"))], "TWICE or LOST");
}

/// **A call by relays that comes before the caller's key is sent again until it is known, and runs once**: the signed form, at the waits a gateway's call has.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_call_by_relays_before_the_callers_key_is_sent_again_and_runs_once() {
    let (nodes, _, keeper) = by_relays(over(tls_dir("no-key-yet"))).await;
    let (a, b) = (&nodes[0], &nodes[3]);
    let ran = serve(b);
    let known = settled(a, b).await;
    let unknown = format!("{} {}", b.node_id(), a.node_id());
    crate::agent::gateway_caller::TEST_KEYS_NOT_LEARNED.pin().insert(unknown.clone());
    let calling = { let (a, to) = (Arc::clone(a), b.node_id().clone()); tokio::spawn(async move { call(&a, &to, "early").await }) };
    let refused = until(Duration::from_secs(20), || b.task_ctx.caller_refusals.to_json()["unknown_signer"].as_u64().is_some()).await;
    crate::agent::gateway_caller::TEST_KEYS_NOT_LEARNED.pin().remove(&unknown);
    let answer = calling.await.unwrap();
    let why = lost_by(&nodes, a, b);
    tokio::time::sleep(Duration::from_millis(300)).await;
    let ran = ran.lock().unwrap().clone();
    keeper.abort();
    for n in &nodes { n.shutdown().await; }
    assert!(known && refused, "setup: the callee has the key, and refused the first copy for want of it: {known} {refused}");
    assert_eq!((answer, ran), (Ok(Bytes::from_static(b"early")), vec![(a.node_id().to_string(), true, Bytes::from_static(b"early"))]), "LOST or TWICE; {why}");
}

/// **An answer that comes after a refusal of the same copy is the call's**: a relay can make a refusal up and be quicker than the callee.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_answer_behind_a_refusal_of_the_same_copy_still_counts() {
    let (nodes, _) = fleet(2, over(tls_dir("behind-refusal"))).await;
    let (a, b) = (&nodes[0], &nodes[1]);
    let (on, mut rx) = (Arc::clone(b), b.service().rpc_rx(WHO));
    let answering = tokio::spawn(async move {
        let req = rx.recv().await.unwrap();
        crate::agent::rpc::rpc_refuse_ctx(&on.task_ctx, &req, crate::agent::rpc::caller_refusal_body(&crate::CallerError::UnknownSigner));
        tokio::time::sleep(Duration::from_millis(20)).await;
        on.service().rpc_respond(&req, Bytes::from_static(b"the answer"));
        // Further copies are heard, and answered by nobody.
        while rx.recv().await.is_some() {}
    });
    let answer = a.service().rpc_call(b.node_id().clone(), WHO, Bytes::from_static(b"x"), Duration::from_secs(8)).await;
    answering.abort();
    for n in &nodes { n.shutdown().await; }
    assert_eq!(answer, Ok(Bytes::from_static(b"the answer")), "LOST: the answer behind a made-up refusal");
}

/// **A relay that keeps the answer and says in the callee's name that the sender was not shown gets no second run.** The caller reaches the callee on its own connection, and the
/// answer comes back by relays: it has the call's number, and is not signed. The caller sends the call again, signed, and the callee knows its id. Seen failing first: the
/// handler ran twice, for either refusal.
#[cfg(feature = "test-frame-filter")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_refusal_made_up_from_the_answer_runs_nothing_twice() {
    use crate::agent::gateway_caller::CallerError;
    for why in [CallerError::NotShown, CallerError::UnknownSigner] {
        let (nodes, _, keeper) = by_relays(over(tls_dir("kept-answer"))).await;
        let (callee, relay, caller) = (&nodes[0], &nodes[1], &nodes[3]);
        let ran = serve(callee);
        let straight = until(Duration::from_secs(30), || connected(caller, callee.node_id()) && connected(relay, caller.node_id())).await;
        // To the end, by either relay: one answer that came through would be the call's.
        let kept: Arc<Mutex<Option<u64>>> = Arc::default();
        for n in &nodes[1..3] {
            let kept = Arc::clone(&kept);
            n.task_ctx.kv_state.frame_filter.pin().insert(77, Arc::new(move |v: &crate::store::FrameView<'_>| match v {
                crate::store::FrameView::Signal { kind, payload, .. } if *kind == "rpc.result" && payload.ends_with(b"once") => {
                    kept.lock().unwrap().get_or_insert(u64::from_le_bytes(payload[..8].try_into().unwrap()));
                    true
                }
                _ => false,
            }));
        }
        let calling = {
            let (from, to) = (Arc::clone(caller), callee.node_id().clone());
            tokio::spawn(async move { from.service().rpc_call(to, WHO, Bytes::from_static(b"once"), Duration::from_secs(8)).await })
        };
        let heard = until(Duration::from_secs(6), || kept.lock().unwrap().is_some()).await;
        let mut payload = kept.lock().unwrap().unwrap_or(0).to_le_bytes().to_vec();
        payload.extend(crate::agent::rpc::caller_refusal_body(&why));
        let msg = WireMessage::Signal {
            ttl: 3, nonce: fastrand::u64(1..), from: callee.task_ctx.names.mine(), to: caller.task_ctx.names.mine(), sender: callee.node_id().clone(),
            scope: SignalScope::Individual(caller.node_id().clone()), kind: Arc::from(crate::signal::signal_kind::CALL_REFUSED), payload: Bytes::from(payload), hlc_seq: None,
        };
        let _ = relay.peer_writers.pin().get(caller.node_id()).expect("a writer").tx.try_send_counted("test", mycelium_core::codec::wire_to_bytes(&msg));
        let answer = calling.await.unwrap();
        let (ran, repeats) = (ran.lock().unwrap().clone(), callee.task_ctx.caller_replay.replayed.load(std::sync::atomic::Ordering::Relaxed));
        keeper.abort();
        for n in &nodes { n.shutdown().await; }
        assert!(straight && heard, "setup, {why:?}: straight {straight}, heard {heard}");
        assert_eq!(ran.len(), 1, "TWICE, {why:?}: {ran:?}, the caller got {answer:?}");
        assert!(!ran[0].1 && repeats > 0, "the first went unsigned, and the signed repeat came and was dropped: {ran:?}, {repeats}");
        assert!(matches!(answer, Err(crate::RpcError::Timeout)), "the caller does not know, and is not told that it was refused: {answer:?}");
    }
}

/// **A call names the process it is for, also where a connection stands and the name is not known yet**: it asks first, so that a second copy can name the same one. Where the
/// peer does not tell it, the call goes once: a process that starts meanwhile would take a second copy for a first. Seen failing first: 0 on every copy, and five of them.
#[cfg(feature = "test-frame-filter")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_call_asks_for_the_name_or_goes_once() {
    let (nodes, _) = fleet(2, over(tls_dir("asks-name"))).await;
    let (a, b) = (&nodes[0], &nodes[1]);
    let ran = serve(b);
    let mut frames = b.mesh().signal_rx(WHO);
    let linked = until(Duration::from_secs(30), || connected(a, b.node_id()) && !b.task_ctx.trusted_keys(a.node_id()).is_empty()).await;
    // A holds no record of B's process from here on, and has heard nothing of it.
    a.task_ctx.kv_state.frame_filter.pin().insert(78, Arc::new(|v: &crate::store::FrameView<'_>| matches!(v, crate::store::FrameView::Kv { key, .. } if key.starts_with("sys/process/"))));
    let forget = || { let _ = a.kv().delete(format!("sys/process/{}", b.node_id())); a.task_ctx.names.forget(b.node_id()); };
    let unknown = format!("{} {}", b.node_id(), a.node_id());
    let refusals = || b.task_ctx.caller_refusals.to_json()["unknown_signer"].as_u64().unwrap_or(0);
    let signed = async |body: &'static str| {
        let (ctx, to, kind) = (&a.task_ctx, b.node_id().clone(), Arc::<str>::from(WHO));
        let _ = crate::agent::rpc::name_for(ctx, &to, Duration::from_secs(10)).await;
        let framed = crate::agent::gateway_caller::frame_self(ctx, &to, WHO, Bytes::from_static(body.as_bytes()));
        crate::agent::gateway_caller::call_until_known(ctx, to, kind, framed, Duration::from_secs(10), || false).await
    };
    let mut names = || -> Vec<u64> { std::iter::from_fn(|| frames.try_recv().ok()).map(|f| f.named).collect() };
    crate::agent::gateway_caller::TEST_KEYS_NOT_LEARNED.pin().insert(unknown.clone());
    forget();
    let told = signed("told").await;
    let (with_name, before) = (names(), refusals());
    // B tells nobody its name.
    b.task_ctx.kv_state.frame_filter.pin().insert(78, Arc::new(|v: &crate::store::FrameView<'_>| matches!(v, crate::store::FrameView::Signal { kind, .. } if *kind == mycelium_core::process::PROCESS_ASK)));
    // Any signal of B's tells its name, so A hears none but the refusals, which come after the call is signed.
    a.task_ctx.kv_state.frame_filter.pin().insert(79, Arc::new(|v: &crate::store::FrameView<'_>| matches!(v, crate::store::FrameView::Signal { kind, .. } if *kind != crate::signal::signal_kind::CALL_REFUSED)));
    tokio::time::sleep(Duration::from_millis(200)).await;
    forget();
    let untold = signed("untold").await;
    let (without, refused) = (names(), refusals() - before);
    crate::agent::gateway_caller::TEST_KEYS_NOT_LEARNED.pin().remove(&unknown);
    let (ran, mine) = (ran.lock().unwrap().clone(), b.task_ctx.names.mine());
    for n in &nodes { n.shutdown().await; }
    assert!(linked && told.is_err() && ran.is_empty(), "setup: refused each time for want of the key: {linked} {told:?} {ran:?}");
    assert!(with_name.len() > 2 && with_name[1..].iter().all(|n| *n == mine), "NAMELESS: a second copy for whoever is there: {with_name:x?}, {mine:x}");
    assert_eq!((without, refused), (vec![0], 1), "a call for no named process went again; {untold:?}");
}

/// **A bulk call that comes before its caller's key is sent again until the key is there, and runs once**; and where the key never comes the caller is told so, and does not wait
/// its time out. Seen failing first: both ended in `Timeout`.
#[cfg(feature = "gateway")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_bulk_call_before_the_callers_key_is_sent_again_and_runs_once() {
    let tls = over(tls_dir("bulk-early"));
    let (nodes, _) = fleet(2, move |c: &mut crate::GossipConfig| { tls(c); c.http_port = Some(crate::test_util::alloc_port()); c.http_addr = "127.0.0.1".into(); }).await;
    let (a, b) = (&nodes[0], &nodes[1]);
    let (ran, r) = { let ran = Arc::new(Mutex::new(Vec::new())); (Arc::clone(&ran), ran) };
    let _serving = b.service().bulk_serve("t.bulk", move |_, p| { r.lock().unwrap().push(p.len()); async move { p } });
    let mut tickets = b.mesh().signal_rx(crate::signal::signal_kind::INVOKE_BULK);
    let linked = until(Duration::from_secs(30), || connected(a, b.node_id()) && !b.task_ctx.trusted_keys(a.node_id()).is_empty()).await;
    let refusals = || b.task_ctx.caller_refusals.to_json()["unknown_signer"].as_u64().unwrap_or(0);
    let bulk = |len: usize| { let (a, to) = (Arc::clone(a), b.node_id().clone()); async move { a.service().bulk_call(to, "t.bulk", Bytes::from(vec![7; len]), Duration::from_secs(30)).await } };
    let unknown = format!("{} {}", b.node_id(), a.node_id());
    crate::agent::gateway_caller::TEST_KEYS_NOT_LEARNED.pin().insert(unknown.clone());
    let calling = tokio::spawn(bulk(5_000));
    let refused = until(Duration::from_secs(20), || refusals() > 0).await;
    crate::agent::gateway_caller::TEST_KEYS_NOT_LEARNED.pin().remove(&unknown);
    let early = calling.await.unwrap();
    crate::agent::gateway_caller::TEST_KEYS_NOT_LEARNED.pin().insert(unknown.clone());
    let named: Vec<u64> = std::iter::from_fn(|| tickets.try_recv().ok()).map(|ticket| ticket.named).collect();
    let t = std::time::Instant::now();
    let never = bulk(6_000).await;
    let took = t.elapsed();
    crate::agent::gateway_caller::TEST_KEYS_NOT_LEARNED.pin().remove(&unknown);
    let (held, process) = (a.task_ctx.bulk_transport.staged_count(), b.task_ctx.names.mine());
    let ran = ran.lock().unwrap().clone();
    for n in &nodes { n.shutdown().await; }
    assert!(linked && refused, "setup: {linked} {refused}");
    assert_eq!((early.map(|p| p.len()), ran), (Ok(5_000), vec![5_000]), "LOST or TWICE");
    assert!(matches!(&never, Err(crate::BulkError::Refused(r)) if r.reason == "unknown_signer") && took < Duration::from_secs(20), "the caller is told: {never:?} after {took:?}");
    assert_eq!(held, 0, "no payload is held after its call");
    assert!(named.len() > 1 && named[0] == 0 && named[1..].iter().all(|n| *n == process), "a ticket sent again is for the process the first was for: {named:?}, {process}");
}

/// The path of `of`'s certificate record.
#[cfg(feature = "test-frame-filter")]
fn record_path(of: &GossipAgent) -> String {
    let key = of.task_ctx.tls.get().unwrap().verifying_key_bytes();
    format!("sys/identity-cert/{}/{}", of.node_id(), key.iter().map(|b| format!("{b:02x}")).collect::<String>())
}

/// `callee` hears nothing of the identity of `of` from here on, by any frame that carries a write: as when the one that passes it on has missed it.
#[cfg(feature = "test-frame-filter")]
fn misses_the_records(callee: &GossipAgent, of: &NodeId) {
    let mine = ["sys/identity-cert/", "sys/revocation/", "sys/identity-signed/", "sys/identity-proof/", "sys/identity/"].map(|p| format!("{p}{of}"));
    callee.task_ctx.kv_state.frame_filter.pin().insert(79, Arc::new(move |v: &crate::store::FrameView<'_>| matches!(v, crate::store::FrameView::Kv { key, .. } if mine.iter().any(|m| key.starts_with(m.as_str())))));
}

/// `frame`, a signed call without its number, with `record` in its envelope.
#[cfg(feature = "test-frame-filter")]
fn with_record(frame: &[u8], record: &[u8]) -> Vec<u8> {
    use base64::Engine as _;
    let len = u16::from_be_bytes([frame[5], frame[6]]) as usize;
    let mut env: serde_json::Value = serde_json::from_slice(&frame[7..7 + len]).unwrap();
    env["nr"] = base64::engine::general_purpose::STANDARD.encode(record).into();
    let env = serde_json::to_vec(&env).unwrap();
    [&frame[..5], &u16::try_from(env.len()).unwrap().to_be_bytes()[..], &env, &frame[7 + len..]].concat()
}

/// **A call to a node that has missed the caller's certificate brings it**, and gets through on its second copy. Who passes records on does so once, and who misses one waits for
/// the next exchange of state, a minute here: 1 of 144 starts of four nodes ended so, and no call by relays was answered meanwhile. The record is stored under the callee's own
/// time. Seen failing first: `unknown_signer` after a second and a half, each time.
#[cfg(feature = "test-frame-filter")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_call_by_relays_brings_the_record_that_the_callee_has_missed() {
    let (nodes, _, keeper) = by_relays(over(tls_dir("brings"))).await;
    let (a, b) = (&nodes[0], &nodes[3]);
    let ran = serve(b);
    let known = settled(a, b).await;
    misses_the_records(b, a.node_id());
    a.rotate_identity(Duration::from_millis(300)).await.expect("a new key");
    let path = record_path(a);
    let (key, missed) = (a.task_ctx.tls.get().unwrap().verifying_key_bytes(), b.kv().get(&path).is_none());
    let unknown = missed && !b.task_ctx.trusted_keys(a.node_id()).contains(&key);
    let refusals = || b.task_ctx.caller_refusals.to_json()["unknown_signer"].as_u64().unwrap_or(0);
    let before = refusals();
    let t = std::time::Instant::now();
    let answer = a.service().rpc_call(b.node_id().clone(), WHO, Bytes::from_static(b"brings"), Duration::from_secs(2)).await;
    let (took, refused, learned) = (t.elapsed(), refusals() - before, b.task_ctx.trusted_keys(a.node_id()).contains(&key));
    let next = call(a, b.node_id(), "next").await;
    let stamp = |n: &GossipAgent| n.task_ctx.kv_state.store.pin().get(path.as_str()).map(|e| e.timestamp);
    let (at_a, at_b) = (stamp(a), stamp(b));
    let (ran, again) = (ran.lock().unwrap().iter().map(|(_, _, body)| body.clone()).collect::<Vec<_>>(), refusals() - before);
    keeper.abort();
    for n in &nodes { n.shutdown().await; }
    assert!(known && unknown, "setup: the callee does not know the new key: {known} {missed} {unknown}");
    assert_eq!((answer, next), (Ok(Bytes::from_static(b"brings")), Ok(Bytes::from_static(b"next"))), "NOT TAKEN after {took:?}, refused {refused}");
    assert_eq!((ran, refused, again, learned), (vec![Bytes::from_static(b"brings"), Bytes::from_static(b"next")], 1, 1, true), "(run, refused, refused in all, learned)");
    assert!(at_a.is_some() && at_b.is_some() && at_a != at_b, "under the callee's own time: {at_a:?} {at_b:?}");
}

/// **A bulk call brings it too**, on the caller's own connection, where the record is the first frame and was missed.
#[cfg(all(feature = "gateway", feature = "test-frame-filter"))]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_bulk_call_brings_the_record_too() {
    let tls = over(tls_dir("brings-bulk"));
    let (nodes, _) = fleet(2, move |c: &mut crate::GossipConfig| { tls(c); c.http_port = Some(crate::test_util::alloc_port()); c.http_addr = "127.0.0.1".into(); }).await;
    let (a, b) = (&nodes[0], &nodes[1]);
    let _serving = b.service().bulk_serve("t.bulk", move |_, p| async move { p });
    let linked = until(Duration::from_secs(30), || connected(a, b.node_id()) && !b.task_ctx.trusted_keys(a.node_id()).is_empty()).await;
    misses_the_records(b, a.node_id());
    a.rotate_identity(Duration::from_millis(300)).await.expect("a new key");
    let key = a.task_ctx.tls.get().unwrap().verifying_key_bytes();
    let unknown = !b.task_ctx.trusted_keys(a.node_id()).contains(&key);
    let answer = a.service().bulk_call(b.node_id().clone(), "t.bulk", Bytes::from(vec![7; 5_000]), Duration::from_secs(2)).await;
    for n in &nodes { n.shutdown().await; }
    assert!(linked && unknown, "setup: {linked} {unknown}");
    assert_eq!(answer.map(|p| p.len()), Ok(5_000));
}

/// **Only the caller's own record is taken from a call, and a bounded number is looked at.** C passes calls in A's name on to B, each signed by A, with: C's record; one that another
/// fleet's CA made for A's name, in a call signed with its key; A's real one in a call that A's key did not sign; A's for a key that has ended. Each is refused as without a record, and nothing is stored. Then
/// junk without end: B checks as many as it does at once for one connection, and A's own call, by the other relay, gets through meanwhile, though something else stands where its record belongs. A node that was removed brings nothing.
#[cfg(feature = "test-frame-filter")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_record_in_a_call_is_taken_only_for_its_own_caller() {
    let (nodes, _, keeper) = by_relays(over(tls_dir("whose-record"))).await;
    let (a, c, b) = (&nodes[0], &nodes[1], &nodes[3]);
    let ran = serve(b);
    let known = settled(a, b).await;
    let tls = |n: &GossipAgent| Arc::clone(n.task_ctx.tls.get().unwrap());
    let mine = b.task_ctx.names.mine();
    let signed = |body: &'static [u8]| crate::agent::gateway_caller::frame_self(&a.task_ctx, b.node_id(), WHO, Bytes::from_static(body)).to_vec();
    // A's first key, its record and a call under it, then a second key: B hears that the first has ended. Then a third, of which it hears nothing.
    let (old_record, old_call, old_key) = (tls(a).node_record(), signed(b"ended"), tls(a).verifying_key_bytes());
    a.rotate_identity(Duration::from_millis(300)).await.expect("a second key");
    let ended = until(Duration::from_secs(20), || b.task_ctx.is_key_revoked(a.node_id(), &old_key)).await;
    misses_the_records(b, a.node_id());
    a.rotate_identity(Duration::from_millis(300)).await.expect("a third key");
    let (path, key) = (record_path(a), tls(a).verifying_key_bytes());
    let held = || b.kv().scan_prefix(&format!("sys/identity-cert/{}/", a.node_id())).len();
    let (before, counted) = (held(), || b.task_ctx.transport_bounds.call_records_checked.load(std::sync::atomic::Ordering::Relaxed));
    let other = {
        let mut cfg = crate::TlsConfig::default();
        cfg.auto_cert_dir = tls_dir("another-fleet").to_path_buf();
        crate::tls::load_or_generate(&cfg, a.node_id(), Arc::default(), Arc::default()).expect("another fleet's identity for the same name")
    };
    let theirs = crate::agent::gateway_caller::signed_anew(&Bytes::from(signed(b"as-a")), tls(b).fleet(), WHO, &mycelium_core::sig::SecretKey::ed25519(&other.signing_key()), &other.node_record()).to_vec();
    let refused = || { let r = b.task_ctx.caller_refusals.to_json(); ["unknown_signer", "bad_signature"].iter().filter_map(|w| r[*w].as_u64()).sum::<u64>() };
    let mut wrong = Vec::new();
    let mut forged = signed(b"as-a");
    // The signature is of another body: A's key did not sign this call.
    *forged.last_mut().unwrap() ^= 1;
    for (what, frame) in [("C's record", with_record(&signed(b"as-a"), &tls(c).node_record())), ("another fleet's", theirs),
                          ("not signed with it", with_record(&forged, &tls(a).node_record())), ("an ended key's", with_record(&old_call, &old_record))] {
        let n = refused();
        in_the_name_of(a.node_id(), c, b, mine, &frame, b"");
        let told = until(Duration::from_secs(10), || refused() > n).await;
        if !told || held() != before || b.task_ctx.trusted_keys(a.node_id()).contains(&key) || b.task_ctx.trusted_keys(a.node_id()).contains(&old_key) { wrong.push((what, told, held())); }
    }
    let begun = (std::time::Instant::now(), counted());
    for i in 0..400u32 {
        let mut junk = tls(a).node_record();
        let at = junk.len() - 1 - (i as usize % 64);
        junk[at] ^= 1 + (i / 64) as u8;
        in_the_name_of(a.node_id(), c, b, mine, &with_record(&signed(b"junk"), &junk), b"");
        if i % 16 == 15 { tokio::time::sleep(Duration::from_millis(1)).await; }
    }
    // C passes nothing else on, so that A's call comes by the other relay alone.
    let set: Arc<[NodeId]> = vec![nodes[2].node_id().clone()].into();
    keeper.abort();
    a.peer_list_tx.send_if_modified(|l| { *l = Arc::clone(&set); true });
    // Any member can write something at the path first: that is no record, and gives way.
    // Dated ahead, as far as a node takes it: an ordinary stamp would not win over that.
    let ahead = mycelium_core::hlc::pack(mycelium_core::sim_seam::wall_now_ms() + 300_000, 0);
    mycelium_core::store::apply_and_notify(&b.task_ctx.kv_state, &mycelium_core::framing::GossipUpdate {
        nonce: 1, sender: c.node_id().id_hash(), ttl: 1, is_tombstone: false, timestamp: ahead, key: Arc::from(path.as_str()), value: Bytes::from_static(b"not a record") });
    // A signed the junk calls itself: one that B comes to once it has A's record is a call like any other, and runs.
    let _ = until(Duration::from_secs(20), || refused() >= 400).await;
    let honest = a.service().rpc_call(b.node_id().clone(), WHO, Bytes::from_static(b"honest"), Duration::from_secs(2)).await;
    let ran: Vec<_> = ran.lock().unwrap().iter().map(|(_, _, body)| body.clone()).collect();
    // C, an honest relay, passes junk calls on and A's next revocation behind them: that has a bound of its own, and ends A's third key.
    let others = ["sys/identity-cert/", "sys/identity-signed/", "sys/identity-proof/", "sys/identity/"].map(|p| format!("{p}{}", a.node_id()));
    b.task_ctx.kv_state.frame_filter.pin().insert(79, Arc::new(move |v: &crate::store::FrameView<'_>| matches!(v, crate::store::FrameView::Kv { key, .. } if others.iter().any(|m| key.starts_with(m.as_str())))));
    a.peer_list_tx.send_modify(|l| *l = vec![c.node_id().clone()].into());
    c.peer_list_tx.send_modify(|l| *l = vec![a.node_id().clone(), b.node_id().clone()].into());
    let (junk, done) = (with_record(&signed(b"junk"), &other.node_record()), std::cell::Cell::new(false));
    let flood = async { while !done.get() { for _ in 0..8 { in_the_name_of(a.node_id(), c, b, mine, &junk, b""); } tokio::time::sleep(Duration::from_millis(5)).await; } };
    let change = async {
        a.rotate_identity(Duration::from_millis(300)).await.expect("a fourth key");
        let heard = until(Duration::from_secs(3), || b.task_ctx.is_key_revoked(a.node_id(), &key)).await;
        done.set(true);
        heard
    };
    let ((), revoked) = tokio::join!(flood, change);
    let (checked, most) = (counted() - begun.1, 64 + u64::try_from(begun.0.elapsed().as_millis() / 250).unwrap() + 8);
    // D has a new key, of which B hears nothing, and is removed.
    let d = &nodes[2];
    misses_the_records(b, d.node_id());
    d.rotate_identity(Duration::from_millis(300)).await.expect("a new key");
    b.task_ctx.removed.remove(d.node_id(), Vec::new());
    let (of_d, n) = (record_path(d), counted());
    let call = crate::agent::gateway_caller::frame_self(&d.task_ctx, b.node_id(), WHO, Bytes::from_static(b"removed"));
    in_the_name_of(d.node_id(), c, b, mine, &with_record(&call, &tls(d).node_record()), b"");
    tokio::time::sleep(Duration::from_millis(500)).await;
    let (of_removed, looked) = (b.kv().get(&of_d).is_some() || b.task_ctx.trusted_keys(d.node_id()).contains(&tls(d).verifying_key_bytes()), counted() - n);
    for n in &nodes { n.shutdown().await; }
    assert!(known && ended, "setup: {known} {ended}");
    assert!(wrong.is_empty(), "TAKEN, or not told: (what, told, records held, {before} before) {wrong:?}; {path}");
    assert!((1..=most).contains(&checked), "{checked} records checked, at most {most}");
    assert!(revoked, "HELD UP: a genuine revocation, by junk in calls that an honest relay passed on");
    assert_eq!((honest, ran), (Ok(Bytes::from_static(b"honest")), vec![Bytes::from_static(b"honest")]), "HELD UP by the junk, or something else ran");
    assert_eq!((of_removed, looked), (false, 0), "a removed node's record: (taken, records looked at); {of_d}");
}

/// **A call under a mandate has room for the record**, which has a bound of its own; one that would fill the frame goes without it, as it went before, and is never refused for its
/// size. What is no record gets none of that room.
#[tokio::test]
async fn a_call_with_no_room_for_the_record_goes_without() {
    let (nodes, _) = fleet(2, over(tls_dir("no-room"))).await;
    let (a, b) = (&nodes[0], &nodes[1]);
    let most = mycelium_core::framing::MAX_KV_WRITE_BYTES;
    let framed = |n: usize| crate::agent::gateway_caller::frame_self(&a.task_ctx, b.node_id(), WHO, Bytes::from(vec![7; n]));
    let grown = |n: usize| { let f = framed(n); let w = crate::agent::gateway_caller::with_own_record(&a.task_ctx, &f); (w.len() - f.len(), w.len()) };
    let (small, large, over) = (grown(10), grown(most - 1_000), grown(most + 30_000));
    let mandate = serde_json::json!({ "m": "x".repeat(7_000) });
    let under = crate::agent::gateway_caller::frame_with_context_and_mandate(&a.task_ctx, b.node_id(), WHO, "token:x/y", &[], Bytes::from_static(b"x"), Some(&mandate), None).expect("it fits by itself");
    let with = crate::agent::gateway_caller::with_own_record(&a.task_ctx, &under);
    let read = |f: &Bytes| matches!(crate::agent::gateway_caller::split_frame(f), crate::agent::gateway_caller::Frame::Framed { .. });
    let room = (with.len() > 8_192 + 7, read(&with));
    // The same bytes under another field's name.
    let stuffed = { let mut f = with.to_vec(); let at = f.windows(5).position(|w| w == b"\"nr\":").unwrap(); f[at + 1..at + 3].copy_from_slice(b"ot"); Bytes::from(f) };
    for n in &nodes { n.shutdown().await; }
    assert_eq!(room, (true, true), "a call under a mandate brings the record, and is read");
    assert!(!read(&stuffed), "room for something else than a record");
    assert!(small.0 > 500 && small.0 < 16_384, "{small:?}");
    assert_eq!((large.0, over.0), (0, 0), "just under, and over, the limit for what a frame carries");
    assert!(small.1 < most);
}

/// **A removed member's calls end with its removal**, while its connection still stands.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_removed_members_standing_connection_proves_nothing() {
    let (nodes, _) = fleet(2, over(tls_dir("removed"))).await;
    let (a, b) = (&nodes[0], &nodes[1]);
    let ran = serve(b);
    let before = call(a, b.node_id(), "before").await.is_ok();
    b.task_ctx.removed.remove(a.node_id(), b.task_ctx.trusted_keys(a.node_id()));
    let _ = a.service().rpc_call(b.node_id().clone(), WHO, Bytes::from_static(b"removed"), Duration::from_secs(3)).await;
    let ran = ran.lock().unwrap().len();
    for n in &nodes { n.shutdown().await; }
    assert!(before, "setup");
    assert_eq!(ran, 1, "REMOVED: the call ran");
}

/// **Each node's own connection carries its calls, and a new one does as well.** Both ways at once; then with the caller's connection gone and the other's to it standing; then
/// on a new one. All unsigned, each once.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn calls_go_unsigned_both_ways_and_after_a_reconnect() {
    let (nodes, _) = fleet(2, over(tls_dir("both-ways"))).await;
    let (a, b) = (&nodes[0], &nodes[1]);
    let (at_a, at_b) = (serve(a), serve(b));
    let both = until(Duration::from_secs(30), || connected(a, b.node_id()) && connected(b, a.node_id())).await;
    let mut ok = vec![call(a, b.node_id(), "1").await.is_ok(), call(b, a.node_id(), "1").await.is_ok()];
    mycelium_core::writer::evict_peer_writer(&a.peer_writers, b.node_id());
    let other_stands = connected(b, a.node_id());
    ok.push(call(a, b.node_id(), "2").await.is_ok());
    ok.push(call(a, b.node_id(), "3").await.is_ok());
    let (at_a, at_b) = (at_a.lock().unwrap().clone(), at_b.lock().unwrap().clone());
    let refused = not_shown(a) + not_shown(b);
    for n in &nodes { n.shutdown().await; }
    let of = |n: &GossipAgent, bodies: &[&'static str]| -> Vec<_> { bodies.iter().map(|b| (n.node_id().to_string(), false, Bytes::from_static(b.as_bytes()))).collect() };
    assert!(both && other_stands && ok.iter().all(|x| *x), "{both} {other_stands} {ok:?}");
    assert_eq!((at_a, at_b, refused), (of(b, &["1"]), of(a, &["1", "2", "3"]), 0));
}

/// **A ticket for a bulk call in another's name fetches nothing**, over plain HTTP as well; the caller's own is served.
#[cfg(feature = "gateway")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_bulk_ticket_in_anothers_name_fetches_nothing() {
    let tls = over(tls_dir("bulk"));
    let (nodes, _) = fleet(3, move |c: &mut crate::GossipConfig| { tls(c); c.http_port = Some(crate::test_util::alloc_port()); c.http_addr = "127.0.0.1".into(); }).await;
    let (a, c, b) = (&nodes[0], &nodes[1], &nodes[2]);
    let ran = Arc::new(Mutex::new(Vec::new()));
    let r = Arc::clone(&ran);
    let _serving = b.service().bulk_serve("t.bulk", move |who, p| { r.lock().unwrap().push((who, p.len())); async move { p } });
    let linked = until(Duration::from_secs(30), || connected(c, b.node_id())).await;
    // A really holds something under this nonce, so that a fetch would succeed.
    let nonce = 0x0BAD_CAFE;
    let _held = a.task_ctx.bulk_transport.stage(nonce, Bytes::from_static(b"held by A"));
    let ticket = crate::agent::bulk::encode_ticket(nonce, a.task_ctx.bulk_transport.http_port(), a.task_ctx.bulk_transport.https(), "t.bulk");
    for frame in [own_act(), vec![]] {
        let frame = &frame[..];
        let mut payload = BytesMut::from(&ticket[..8]);
        payload.put(frame);
        payload.put(&ticket[8..]);
        let msg = WireMessage::Signal {
            ttl: 3, nonce: fastrand::u64(1..), from: 0xF0, to: b.task_ctx.names.mine(), sender: a.node_id().clone(), scope: SignalScope::Individual(b.node_id().clone()),
            kind: Arc::from(crate::signal::signal_kind::INVOKE_BULK), payload: payload.freeze(), hlc_seq: None,
        };
        let _ = c.peer_writers.pin().get(b.node_id()).expect("a writer").tx.try_send_counted("test", mycelium_core::codec::wire_to_bytes(&msg));
    }
    let refused = until(Duration::from_secs(20), || not_shown(b) >= 2).await;
    let own = a.service().bulk_call(b.node_id().clone(), "t.bulk", Bytes::from(vec![7; 5_000]), Duration::from_secs(20)).await;
    let ran = ran.lock().unwrap().clone();
    for n in &nodes { n.shutdown().await; }
    assert!(linked && refused && own.is_ok(), "{linked} {refused} {own:?}");
    assert_eq!(ran, [(a.node_id().clone(), 5_000)], "AS ANOTHER: the payload was fetched for C's ticket");
}

/// **A client cannot have its gateway call in the gateway's name**, by any route that sends a client's bytes as they are. Those are found by the functions that send a signal: each
/// route here calls one, and no other file or route does. Bytes that say they are the node's own act the route refuses; others the provider does, and its handler never runs.
#[cfg(feature = "gateway")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_client_cannot_call_as_its_gateway() {
    use base64::Engine as _;
    let found: Vec<(String, usize)> = {
        let mut v: Vec<_> = std::fs::read_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/src/agent/http")).unwrap().map(|e| e.unwrap().path())
            .filter(|p| p.extension().is_some_and(|x| x == "rs") && !p.to_string_lossy().ends_with("_tests.rs"))
            .map(|p| (p.file_name().unwrap().to_string_lossy().into_owned(), std::fs::read_to_string(&p).unwrap()))
            .map(|(name, src)| (name, ["emit_signal(", "emit_signal_async(", "emit_signal_ordered(", "emit_sharded(", ".emit("].iter().map(|f| {
                src.lines().filter(|l| !l.trim_start().starts_with("//") && l.contains(f)).count()
            }).sum())).filter(|(_, n)| *n > 0).collect();
        v.sort();
        v
    };
    let tls = over(tls_dir("raw-routes"));
    let (nodes, _) = fleet(2, move |c: &mut crate::GossipConfig| { tls(c); c.http_port = Some(crate::test_util::alloc_port()); c.http_addr = "127.0.0.1".into(); }).await;
    let (g, p) = (&nodes[0], &nodes[1]);
    let ran = serve(p);
    let _cap = p.capabilities().advertise_capability(crate::Capability::new("raw", "route"), Duration::from_secs(60));
    let port = g.config.http_port.unwrap();
    let client = reqwest::Client::new();
    let ready = until(Duration::from_secs(30), || connected(g, p.node_id())).await;
    let send = async |route: &str, mut body: serde_json::Value, frame: &[u8]| {
        let mut bytes = fastrand::u64(1..).to_le_bytes().to_vec();
        bytes.extend_from_slice(frame);
        bytes.extend_from_slice(b"as the gateway");
        body["kind"] = WHO.into();
        body["payload_b64"] = base64::engine::general_purpose::STANDARD.encode(bytes).into();
        let r = client.post(format!("http://127.0.0.1:{port}{route}")).json(&body).send().await.unwrap();
        (r.status().as_u16(), r.text().await.unwrap())
    };
    let (signal, to_all) = (serde_json::json!({ "scope": format!("node:{}", p.node_id()) }), serde_json::json!({ "scope": "cluster" }));
    let shard = serde_json::json!({ "ns": "raw", "name": "route", "shard_key": "k" });
    let mut out = Vec::new();
    for (route, body) in [("/gateway/signal/emit", &signal), ("/gateway/signal/emit", &to_all), ("/gateway/shard/emit", &shard)] {
        let as_own = send(route, body.clone(), &own_act()).await;
        let before = not_shown(p);
        let mut bare = (0, String::new());
        for _ in 0..100 {
            bare = send(route, body.clone(), b"").await;
            if until(Duration::from_millis(200), || not_shown(p) > before).await { break; }
        }
        out.push((route, as_own.0, bare.0, not_shown(p) > before, bare.1));
    }
    let ran = ran.lock().unwrap().clone();
    for n in &nodes { n.shutdown().await; }
    assert_eq!(found, [("mesh.rs".to_string(), 1), ("signals.rs".to_string(), 1)], "a route that sends a signal: does it refuse a payload with an envelope, and is it tried here?");
    assert!(ready && out.iter().all(|(_, as_own, bare, refused, _)| (*as_own, *bare, *refused) == (400, 200, true)), "(route, as its own act, bare, refused at the provider) {out:?}");
    assert!(ran.is_empty(), "AS THE GATEWAY: {ran:?}");
}

/// **A cancel that a node without an HTTP port passes on is signed**, as it goes in two copies and by any road. Seen failing first: it went as bare bytes, which a provider refuses.
#[cfg(feature = "gateway")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_cancel_is_signed_at_a_node_without_an_http_port() {
    let (nodes, _) = fleet(2, over(tls_dir("cancel"))).await;
    let (a, b) = (&nodes[0], &nodes[1]);
    let framed = crate::agent::rpc::frame_own(&a.task_ctx, b.node_id(), WHO, Bytes::from_static(b"stop"));
    let signed = framed.starts_with(&own_act()[..5]) && framed[7..].starts_with(b"{\"");
    for n in &nodes { n.shutdown().await; }
    assert!(a.config.http_port.is_none() && signed, "{framed:?}");
}

/// **The numbers that answer a call, take a signal's place or name a handle cannot be worked out**: none comes from `fastrand`, whose next number follows from the ones before.
/// With its state set back before each draw, every kind gives another number all the same. Seen failing for each that drew there.
#[test]
fn a_number_that_answers_a_call_does_not_follow_from_others() {
    let hlc = crate::hlc::Hlc::new();
    let me = NodeId::new("127.0.0.1", 1).unwrap();
    type Draw = Box<dyn Fn() -> String>;
    let draws: Vec<(&str, Draw)> = vec![
        ("a call's or a bulk payload's", Box::new(|| crate::agent::rpc::draw_nonce().to_string())),
        ("a signal's", Box::new(|| mycelium_core::sim_seam::rng_u64_from("nonce", 1).to_string())),
        ("a write's", Box::new(move || crate::framing::make_gossip_update(&me, 1, "k".into(), Bytes::new(), false, &hlc).nonce.to_string())),
        #[cfg(feature = "gateway")]
        ("a handle's", Box::new(crate::agent::new_handle_id_for_test)),
    ];
    for (what, draw) in draws {
        let mut got = std::collections::HashSet::new();
        for _ in 0..32 { fastrand::seed(7); got.insert(draw()); }
        assert_eq!(got.len(), 32, "WORKED OUT: {what} number follows from `fastrand`'s state");
    }
}
