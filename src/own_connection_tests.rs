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

/// The empty envelope: "the act of the node that sends this".
const OWN_ACT: &[u8] = &[0x00, b'G', b'W', b'C', 1, 0, 0];

/// **A member cannot call as another.** C sends B a request in A's name on its own connection, by the name of B's process as a relay does and without, with the empty
/// envelope and without any. No handler runs. A's own call is taken, unsigned, for A's. On the code before, B's handler ran the one with a name, as A.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_member_cannot_call_as_another() {
    let (nodes, _) = fleet(3, over(tls_dir("as-another"))).await;
    let (a, c, b) = (&nodes[0], &nodes[1], &nodes[2]);
    let ran = serve(b);
    let linked = until(Duration::from_secs(30), || connected(c, b.node_id()) && connected(a, b.node_id()) && !b.task_ctx.trusted_keys(a.node_id()).is_empty()).await;
    let mine = b.task_ctx.names.mine();
    for (to, frame) in [(mine, OWN_ACT), (mine, b"".as_slice()), (0, OWN_ACT), (0, b"")] {
        in_the_name_of(a.node_id(), c, b, to, frame, b"as-a");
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

/// **A call that turns to the relays is signed then, and runs once.** A's dials to B fail, and B is outside A's forwarding set: calls leave by two relays. B takes each for
/// A's act, and none unsigned.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_call_by_relays_is_signed_and_runs_once() {
    let (nodes, _, keeper) = by_relays(over(tls_dir("by-relays"))).await;
    let (a, b) = (&nodes[0], &nodes[3]);
    let ran = serve(b);
    let mut bodies = Vec::new();
    for body in ["one", "two", "three"] { bodies.push((body, call(a, b.node_id(), body).await)); }
    tokio::time::sleep(Duration::from_millis(500)).await;
    let ran = ran.lock().unwrap().clone();
    let refused = not_shown(b);
    keeper.abort();
    for n in &nodes { n.shutdown().await; }
    assert!(bodies.iter().all(|(_, r)| r.is_ok()), "{bodies:?}; ran {ran:?}, refused {refused}");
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
    let unknown = format!("{} {}", b.node_id(), a.node_id());
    crate::agent::gateway_caller::TEST_KEYS_NOT_LEARNED.pin().insert(unknown.clone());
    let calling = { let (a, to) = (Arc::clone(a), b.node_id().clone()); tokio::spawn(async move { call(&a, &to, "early").await }) };
    let refused = until(Duration::from_secs(20), || b.task_ctx.caller_refusals.to_json()["unknown_signer"].as_u64().is_some()).await;
    crate::agent::gateway_caller::TEST_KEYS_NOT_LEARNED.pin().remove(&unknown);
    let answer = calling.await.unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    let ran = ran.lock().unwrap().clone();
    keeper.abort();
    for n in &nodes { n.shutdown().await; }
    assert!(refused, "setup: the first copy was refused for want of the key");
    assert_eq!((answer, ran), (Ok(Bytes::from_static(b"early")), vec![(a.node_id().to_string(), true, Bytes::from_static(b"early"))]), "LOST or TWICE");
}

/// **An answer that comes after a refusal of the same copy is the call's**: a relay can make a refusal up and be quicker than the callee.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_answer_behind_a_refusal_of_the_same_copy_still_counts() {
    let (nodes, _) = fleet(2, over(tls_dir("behind-refusal"))).await;
    let (a, b) = (&nodes[0], &nodes[1]);
    let (on, mut rx) = (Arc::clone(b), b.service().rpc_rx(WHO));
    let answering = tokio::spawn(async move {
        let req = rx.recv().await.unwrap();
        on.service().rpc_respond(&req, crate::agent::rpc::caller_refusal_body(&crate::CallerError::UnknownSigner));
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
    for frame in [OWN_ACT, b"".as_slice()] {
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
/// route here calls one, and no other file or route does. With an empty envelope the route refuses; without one the provider does, and its handler never runs.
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
        let empty = send(route, body.clone(), OWN_ACT).await;
        let before = not_shown(p);
        let mut bare = (0, String::new());
        for _ in 0..100 {
            bare = send(route, body.clone(), b"").await;
            if until(Duration::from_millis(200), || not_shown(p) > before).await { break; }
        }
        out.push((route, empty.0, bare.0, not_shown(p) > before, bare.1));
    }
    let ran = ran.lock().unwrap().clone();
    for n in &nodes { n.shutdown().await; }
    assert_eq!(found, [("mesh.rs".to_string(), 1), ("signals.rs".to_string(), 1)], "a route that sends a signal: does it refuse a payload with an envelope, and is it tried here?");
    assert!(ready && out.iter().all(|(_, empty, bare, refused, _)| (*empty, *bare, *refused) == (400, 200, true)), "(route, empty envelope, bare, refused at the provider) {out:?}");
    assert!(ran.is_empty(), "AS THE GATEWAY: {ran:?}");
}

/// **A cancel that a node without an HTTP port passes on is signed**, as it goes in two copies and by any road. Seen failing first: it went as bare bytes, which a provider refuses.
#[cfg(feature = "gateway")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_cancel_is_signed_at_a_node_without_an_http_port() {
    let (nodes, _) = fleet(2, over(tls_dir("cancel"))).await;
    let (a, b) = (&nodes[0], &nodes[1]);
    let framed = crate::agent::rpc::frame_own(&a.task_ctx, b.node_id(), WHO, Bytes::from_static(b"stop"));
    let signed = framed.starts_with(&OWN_ACT[..5]) && framed[5..7] != [0, 0];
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
