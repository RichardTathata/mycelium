//! **#864 at the gateway's door: a client's call is never lost silently on the gateway's full writer**
//! (`docs/design/gateway-own-flood.md`, PR 1). A gateway minting `call:` mandates and a provider (`call_mint_tests`'s
//! `pair`); the gateway's data writer to the provider held in a write ([`TEST_WRITE_HOLD`]) with its channel full of
//! the gateway's own gossip — the shape of #864's flood, held deterministically. Released in time, the call waits and
//! runs once; held past the dispatch's timeout, the client is answered `not_sent` (-32028), the minted term is revoked,
//! and the provider never runs it. Each was seen failing first with the request sent as before #864 (the shard's
//! hand-off dropped it on the full queue).

use super::call_mint_tests::{pair, until, Opts};
use super::gateway_authority::call_checkpoint_key;
use crate::mandate::authority::SignedRevocationCheckpoint;
use mycelium_core::ops::TEST_REQUESTS_WAITING;
use mycelium_core::writer::{WriteHold, TEST_WRITE_HOLD};
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;

/// Releases and removes the gateway's write hold when dropped, so a failing test leaves none behind.
struct Held(String, Arc<WriteHold>);

impl Drop for Held {
    fn drop(&mut self) {
        if let Some(h) = TEST_WRITE_HOLD.pin().remove(&self.0) {
            h.release();
        }
    }
}

/// Hold `g`'s data writer to the provider in a write, then fill its channel with `g`'s own gossip.
async fn hold_and_fill(g: &super::call_mint_tests::N, provider: &crate::NodeId) -> Held {
    let hold = WriteHold::new();
    TEST_WRITE_HOLD.pin().insert(provider.to_string(), Arc::clone(&hold));
    let held = Held(provider.to_string(), Arc::clone(&hold));
    let i = std::sync::atomic::AtomicU64::new(0);
    assert!(until(|| {
        let n = i.fetch_add(1, Ordering::Relaxed);
        let _ = g.a.kv().set(format!("flood/{n}"), b"x".to_vec());
        hold.reached.load(Ordering::SeqCst) >= 1
    }, Duration::from_secs(10)).await, "the gateway's writer never reached its hold");
    assert!(until(|| {
        for _ in 0..64 {
            let n = i.fetch_add(1, Ordering::Relaxed);
            let _ = g.a.kv().set(format!("flood/{n}"), b"x".to_vec());
        }
        g.a.peer_writers.pin().get(provider).is_some_and(|e| e.tx.capacity() == 0)
    }, Duration::from_secs(20)).await, "the gateway's writer channel never filled");
    held
}

fn waiting_toward(peer: &crate::NodeId) -> u64 {
    TEST_REQUESTS_WAITING.pin().get(&peer.to_string()).map_or(0, |c| c.load(Ordering::SeqCst))
}

/// **Released in time, the client's call waits for room and runs exactly once.** The gateway's writer to the provider
/// is held full; a client calls `slow` through `/mcp`. The request waits (seen waiting, by structure); the hold is
/// released; the provider registers the call and runs it once, and the gateway counted one wait. Seen failing first
/// with the request sent as before #864: nothing waited, and the provider never registered the call — #864's
/// `running_count 0 (wanted 1)`.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_clients_call_behind_the_gateways_full_writer_waits_for_room_and_runs_once() {
    let (g, p, cert_dir) = pair(Opts { mint: true, ..Opts::default() }).await;
    let g = Arc::new(g);
    let provider = p.a.node_id().clone();
    // The call lies behind a thousand records, which a loaded machine needs more than twenty seconds to read.
    let me = g.a.node_id().to_string();
    super::http::TEST_DISPATCH_TIMEOUT_MS.pin().insert(me.clone(), 180_000);
    let held = hold_and_fill(&g, &provider).await;
    let g2 = Arc::clone(&g);
    let answered = tokio::spawn(async move { g2.client_call("slow").await });
    let waited = until(|| waiting_toward(&provider) == 1, Duration::from_secs(10)).await;
    held.1.release();
    let runs = || p.authority.running_count() == 1 && p.started.load(Ordering::SeqCst) == 1;
    let registered = until(|| runs() || answered.is_finished(), Duration::from_secs(150)).await && runs();
    // On a miss, say why: the client's answer, if it has one, what the gateway still has to write or lost, and how much of its gossip, which the
    // call waits behind, the provider has read.
    let answer = if !registered && answered.is_finished() { Some(answered.await) } else { answered.abort(); None };
    let held_of = |n: &super::call_mint_tests::N| n.a.kv().scan_prefix("flood/").len();
    let behind = format!(
        "{} of {} gossip records at the provider; the gateway's frames: {} unsent, {} dropped, {} of unknown fate",
        held_of(&p), held_of(&g), g.ctx().gossip_txs.unsent().get(), g.ctx().kv_state.dropped_frames.load(Ordering::Relaxed),
        g.ctx().transport_bounds.frames_fate_unknown.load(Ordering::Relaxed),
    );
    let s = &g.ctx().request_sends;
    let (room_waits, not_sent) = (s.room_waits.load(Ordering::Relaxed), s.not_sent.load(Ordering::Relaxed));
    let started = p.started.load(Ordering::SeqCst);
    drop(held);
    super::http::TEST_DISPATCH_TIMEOUT_MS.pin().remove(&me);
    g.a.shutdown().await;
    p.a.shutdown().await;
    let _ = std::fs::remove_dir_all(&cert_dir);
    assert!(waited, "DROPPED: the client's request never waited for room behind the gateway's full writer");
    assert!(registered, "the provider never registered the call (running {}, started {started}); the client was answered {answer:?}; {behind}", p.authority.running_count());
    assert_eq!(started, 1, "run exactly once");
    assert_eq!((room_waits, not_sent), (1, 0));
}

/// **Held past the dispatch's timeout: the client is answered `not_sent`, the term revoked, and nothing ran.** The
/// gateway's `/mcp` dispatch timeout is 1.5 s here; its writer to the provider stays held full. The client is answered
/// `-32028` `not_sent`; the minted term's checkpoint in the gateway's KV is the revoking one (sequence 2), as for a
/// call cancelled before it was sent; once the hold is released and the gateway's writer has drained, the provider
/// never registered or ran the call. Seen failing first with the request sent as before #864: answered `-32000`
/// `timeout`, the term not revoked.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_clients_call_the_gateway_never_handed_on_is_answered_not_sent_and_never_runs() {
    let (g, p, cert_dir) = pair(Opts { mint: true, ..Opts::default() }).await;
    let provider = p.a.node_id().clone();
    let me = g.a.node_id().to_string();
    super::http::TEST_DISPATCH_TIMEOUT_MS.pin().insert(me.clone(), 1_500);
    let held = hold_and_fill(&g, &provider).await;
    let reply = g.client_call("slow").await;
    super::http::TEST_DISPATCH_TIMEOUT_MS.pin().remove(&me);
    let term = g.ctx().call_issuer.issued_terms().pop().expect("minted");
    let seq = g.kv(&call_checkpoint_key(&g.gateway(), &term)).and_then(|b| serde_json::from_slice::<SignedRevocationCheckpoint>(&b).ok()).map(|c| c.checkpoint.seq);
    let not_sent = g.ctx().request_sends.not_sent.load(Ordering::Relaxed);
    drop(held);
    let unsent = g.ctx().gossip_txs.unsent().clone();
    let drained = until(|| unsent.get() == 0, Duration::from_secs(30)).await;
    let (running, started) = (p.authority.running_count(), p.started.load(Ordering::SeqCst));
    g.a.shutdown().await;
    p.a.shutdown().await;
    let _ = std::fs::remove_dir_all(&cert_dir);
    assert_eq!((reply["error"]["code"].as_i64(), reply["error"]["data"]["reason"].as_str()), (Some(-32028), Some("not_sent")), "{reply}");
    assert_eq!(not_sent, 1);
    assert_eq!(seq, Some(2), "the term of a call not sent is revoked on disk");
    assert!(drained, "the gateway's writer drained what it held");
    assert_eq!((running, started), (0, 0), "the provider never received the call");
}

/// **§9 O17: a `not_sent` dispatch is answered within the bound.** As above, the gateway's writer to the provider held
/// full past a 1.5 s dispatch timeout — and the gateway's revoke writes held at their gate, the cancel bound 500 ms.
/// The client is answered `not_sent` while the revoke is still held (counted `revokes_past_bound`); released, the term
/// is revoked on record, the write having run on. Seen failing first with the revoke planted back inline
/// (`call_issuer::revoke` awaited in the dispatch, as before §9 O17): the client's answer waited for the gate.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_not_sent_dispatch_answers_within_the_bound() {
    let (g, p, cert_dir) = pair(Opts { mint: true, ..Opts::default() }).await;
    let provider = p.a.node_id().clone();
    let me = g.a.node_id().to_string();
    super::http::TEST_DISPATCH_TIMEOUT_MS.pin().insert(me.clone(), 1_500);
    super::call_cancel::test_hooks::CANCEL_BOUND_MS.pin().insert(me.clone(), 500);
    let revoke_held = super::call_issuer::test_hooks::hold_revoke_writes(g.a.node_id());
    let held = hold_and_fill(&g, &provider).await;
    let reply = tokio::time::timeout(Duration::from_secs(15), g.client_call("slow")).await;
    let reached = revoke_held.reached();
    let past_bound = g.ctx().call_issuer.cancel_forwards.revokes_past_bound.load(Ordering::Relaxed);
    super::http::TEST_DISPATCH_TIMEOUT_MS.pin().remove(&me);
    super::call_cancel::test_hooks::CANCEL_BOUND_MS.pin().remove(&me);
    let term = g.ctx().call_issuer.issued_terms().pop().expect("minted");
    let seq = || g.kv(&call_checkpoint_key(&g.gateway(), &term)).and_then(|b| serde_json::from_slice::<SignedRevocationCheckpoint>(&b).ok()).map(|c| c.checkpoint.seq);
    let before_release = super::call_issuer::test_hooks::durable_around_a_late_reassertion(g.ctx(), &term);
    revoke_held.release(1);
    // On disk, not only in the KV: the re-assertion above may have put the revoking checkpoint there already.
    let on_disk = until(|| super::call_issuer::test_hooks::seq_and_durable_seq(g.ctx(), &term) == Some((2, 2)), Duration::from_secs(10)).await;
    let on_record = seq();
    drop(revoke_held);
    drop(held);
    g.a.shutdown().await;
    p.a.shutdown().await;
    let _ = std::fs::remove_dir_all(&cert_dir);
    let reply = reply.expect("answered within the bound, the revoke held");
    assert_eq!((reply["error"]["code"].as_i64(), reply["error"]["data"]["reason"].as_str()), (Some(-32028), Some("not_sent")), "{reply}");
    assert_eq!((reached, past_bound), (1, 1), "the revoke was held at its gate when the client was answered, and counted");
    assert_eq!(before_release, (Some((2, 1)), Some((2, 1))), "not yet on disk when answered: held as issued, not yet on disk, and a re-assertion is no durable write (the KV may hold the revoke before its sync, K1)");
    assert!(on_disk, "the write ran on: the revoking checkpoint is on disk");
    assert_eq!(on_record, Some(2), "and the term is revoked on record");
}
