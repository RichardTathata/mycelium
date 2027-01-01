//! A cancel of a call stands against what a member writes (#1225): at the provider, at the gateway, and after the gateway's restart.

use super::call_cancel::test_hooks::SUPPRESS_FORWARD;
use super::call_issuer::{self, RevokeRefusal};
use super::call_mint_tests::{node, pair_on_own_runtimes, released, test_dir, until, Opts, N};
use super::gateway_authority::{call_checkpoint_key, call_revocation_key, CallTag};
use crate::node_id::NodeId;
use bytes::Bytes;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

/// A member's write, or its deletion, at `key` in `n`'s store, stamped `ahead_ms` ahead of `n`'s clock.
fn member_writes(n: &N, key: &str, value: Option<&Bytes>, ahead_ms: u64) {
    let member = NodeId::new("127.0.0.1", 1).unwrap();
    let stamp = crate::hlc::pack(n.now() + ahead_ms, 0);
    let update = crate::framing::make_gossip_update_stamped(&member, 5, Arc::from(key), value.cloned().unwrap_or_default(), value.is_none(), stamp);
    crate::store::apply_and_notify(&n.ctx().kv_state, &update);
}

/// The sequence of the checkpoint `n` holds at `key`.
fn seq_at(n: &N, key: &str) -> Option<u64> {
    serde_json::from_slice::<serde_json::Value>(&n.kv(key)?).ok()?["checkpoint"]["seq"].as_u64()
}

fn cleared(dirs: &[&std::path::PathBuf]) {
    for d in dirs {
        let _ = std::fs::remove_dir_all(d);
    }
}

/// **A running call is stopped by its cancel while a member writes the first checkpoint back all the time** and deletes the record of the cancel,
/// also where the gateway cannot reach the provider itself. Then both records are the gateway's again. Seen failing first, with the cancel at one key
/// that is not written again: the call ran on.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_running_call_is_stopped_while_a_member_keeps_hiding_its_cancel() {
    let (g, p, cert_dir) = pair_on_own_runtimes(Opts { mint: true, ..Opts::default() }).await;
    let (g, p) = (Arc::new(g), Arc::new(p));
    let g2 = Arc::clone(&g);
    let answered = tokio::spawn(async move { g2.client_call("slow").await });
    p.running(1).await;
    let term = g.ctx().call_issuer.issued_terms().pop().unwrap();
    let (at, own) = (call_checkpoint_key(&g.gateway(), &term), call_issuer::revocation_key(g.ctx(), &term).unwrap());
    assert!(until(|| p.kv(&at).is_some(), Duration::from_secs(20)).await);
    let first = p.kv(&at).unwrap();
    SUPPRESS_FORWARD.pin().insert(g.a.node_id().to_string(), ());
    let stop = Arc::new(AtomicBool::new(false));
    let member = tokio::spawn({
        let (p, stop, at, own) = (Arc::clone(&p), Arc::clone(&stop), at.clone(), own.clone());
        async move {
            while !stop.load(Ordering::SeqCst) {
                let _ = p.a.kv().set(at.clone(), first.clone());
                let _ = p.a.kv().delete(own.clone());
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        }
    });
    let cancelled = g.a.cancel_call(&term).await;
    let stopped = until(|| p.authority.running_count() == 0, Duration::from_secs(20)).await;
    stop.store(true, Ordering::SeqCst);
    let _ = member.await;
    let whole = until(|| [&g, &p].iter().all(|n| seq_at(n, &at) == Some(2) && seq_at(n, &own) == Some(2)), Duration::from_secs(60)).await;
    let finished = p.finished.load(Ordering::SeqCst);
    SUPPRESS_FORWARD.pin().remove(&g.a.node_id().to_string());
    g.a.shutdown().await;
    p.a.shutdown().await;
    let _ = answered.await;
    cleared(&[&g.dir, &p.dir, &cert_dir]);
    assert!(stopped && finished == 0, "stopped {stopped}, finished {finished}; the cancel answered {cancelled:?}");
    assert!(whole, "both records are the gateway's again");
}

/// **A restarted gateway tells the provider of a cancel again, and writes it again**, with nobody asking: the earlier process had not
/// reached the provider, and a member has hidden the cancel there. Seen failing first: nothing was forwarded.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_cancel_made_before_a_restart_is_forwarded_and_written_again_after_it() {
    let opts = Opts { mint: true, persist: true, gossip_port: Some(crate::test_util::alloc_port()), http_port: Some(crate::test_util::alloc_port()), ..Opts::default() };
    let _ = std::fs::remove_dir_all(test_dir(&opts.gossip_port.unwrap().to_string()));
    let (g, p, cert_dir) = pair_on_own_runtimes(opts.clone()).await;
    let g = Arc::new(g);
    let g2 = Arc::clone(&g);
    let answered = tokio::spawn(async move { g2.client_call("slow").await });
    p.running(1).await;
    let (term, me) = (g.ctx().call_issuer.issued_terms().pop().unwrap(), g.a.node_id().clone());
    let (at, own) = (call_checkpoint_key(&g.gateway(), &term), call_issuer::revocation_key(g.ctx(), &term).unwrap());
    assert!(until(|| p.kv(&at).is_some(), Duration::from_secs(20)).await);
    let first = p.kv(&at).unwrap();
    // At the provider alone, and newer than what the gateway is about to write.
    member_writes(&p, &at, Some(&first), 10_000);
    member_writes(&p, &own, None, 10_000);
    SUPPRESS_FORWARD.pin().insert(me.to_string(), ());
    let cancelled = g.a.cancel_call(&term).await;
    g.a.shutdown().await;
    let _ = answered.await;
    let (old, dir) = (Arc::downgrade(&g.a.task_ctx), g.dir.clone());
    drop(g);
    assert!(released(old).await);
    SUPPRESS_FORWARD.pin().remove(&me.to_string());
    let g = node(Opts { cert_dir: Some(cert_dir.clone()), bootstrap: vec![p.a.node_id().clone()], ..opts }).await;
    let told = until(|| g.ctx().call_issuer.cancel_forwards.attempts.load(Ordering::Relaxed) > 0, Duration::from_secs(20)).await;
    let stopped = until(|| p.authority.running_count() == 0, Duration::from_secs(20)).await;
    let whole = until(|| [&g, &p].iter().all(|n| seq_at(n, &at) == Some(2) && seq_at(n, &own) == Some(2)), Duration::from_secs(60)).await;
    let finished = p.finished.load(Ordering::SeqCst);
    g.a.shutdown().await;
    p.a.shutdown().await;
    cleared(&[&dir, &p.dir, &cert_dir]);
    assert!(cancelled.is_ok(), "{cancelled:?}");
    assert!(told, "forwarded again");
    assert!(stopped && finished == 0, "stopped {stopped}, finished {finished}");
    assert!(whole, "both records are the gateway's again");
}

/// **A cancel is answered as made only where it stands.** With no room in the store its value takes the place of the first checkpoint, and a deletion
/// stands at the key of its own, which refuses a new call as well. With the first checkpoint deleted too there is room for neither, and
/// the cancel says so, with the call barred. Both are written when there is room, and the collector takes them with the window. Seen failing first: the
/// second was answered as made.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_cancel_without_room_bars_the_call_and_says_what_does_not_stand() {
    for persist in [true, false] {
        a_cancel_without_room(persist).await;
    }
}

async fn a_cancel_without_room(persist: bool) {
    const CAP: usize = 1_000_000;
    let n = node(Opts { mint: true, tools: true, persist, cap: CAP, ..Opts::default() }).await;
    let me = n.a.node_id().clone();
    let terms = [n.framed(&me, "quick").await.1, n.framed(&me, "quick").await.1];
    let keys = terms.each_ref().map(|t| (call_checkpoint_key(&n.gateway(), t), call_issuer::revocation_key(n.ctx(), t).unwrap()));
    let live = n.ctx().kv_state.live_count.swap(CAP, Ordering::SeqCst);
    let first = call_issuer::revoke_call(n.ctx(), &terms[0]).await;
    let (signed, barred) = (seq_at(&n, &keys[0].0), super::grant_revocations::entry(n.ctx(), &keys[0].1).map(|(_, v)| v.is_none()));
    n.ctx().kv_state.live_count.store(CAP + 1, Ordering::SeqCst);
    mycelium_core::ops::kv_delete(n.ctx(), Arc::from(keys[1].0.as_str()));
    let second = call_issuer::revoke_call(n.ctx(), &terms[1]).await;
    let barred_too = super::grant_revocations::entry(n.ctx(), &keys[1].1).is_some_and(|(_, v)| v.is_none());
    n.ctx().kv_state.live_count.store(live, Ordering::SeqCst);
    let whole = until(|| keys.iter().all(|(a, b)| seq_at(&n, a) == Some(2) && seq_at(&n, b) == Some(2)), Duration::from_secs(40)).await;
    let collected = call_issuer::collect(n.ctx(), n.now() + 7_200_000).await.call_records;
    let left = keys.iter().filter(|(a, b)| n.kv(a).is_some() || n.kv(b).is_some()).count();
    n.a.shutdown().await;
    cleared(&[&n.dir]);
    assert_eq!((first, signed, barred), (Ok(true), Some(2), Some(true)));
    assert_eq!((second, barred_too), (Err(RevokeRefusal::NotStanding { forwarded: true }), true), "persist {persist}");
    assert!(whole, "both are written when there is room");
    assert_eq!((collected, left), (6, 0));
}

/// **Every cancel of a call says whether it stands, the second as the first**, with the gateway's journal and without `[persistence]`: a member holds the
/// records by the latest stamp there is, which nothing is written over. With the revocation's key free the cancel stands there. Seen failing first:
/// asked again it was answered as made, with neither record there; and without `[persistence]` the first answer was that no disk took it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_cancel_asked_again_says_again_what_does_not_stand() {
    for (persist, both) in [(true, false), (true, true), (false, false), (false, true)] {
        let n = node(Opts { mint: true, tools: true, persist, ..Opts::default() }).await;
        let (_framed, term) = n.framed(&n.a.node_id().clone(), "quick").await;
        let own = call_issuer::revocation_key(n.ctx(), &term).unwrap();
        let ahead = crate::hlc::physical_ms(u64::MAX) - n.now();
        for (key, value) in [(call_checkpoint_key(&n.gateway(), &term), Some(Bytes::from_static(b"~"))), (own.clone(), None)].into_iter().take(1 + usize::from(both)) {
            member_writes(&n, &key, value.as_ref(), ahead);
            // And the last counter of that millisecond.
            let member = NodeId::new("127.0.0.1", 1).unwrap();
            let update = crate::framing::make_gossip_update_stamped(&member, 5, Arc::from(key), value.clone().unwrap_or_default(), value.is_none(), u64::MAX);
            crate::store::apply_and_notify(&n.ctx().kv_state, &update);
        }
        let answers = [call_issuer::revoke_call(n.ctx(), &term).await, call_issuer::revoke_call(n.ctx(), &term).await];
        let at_own = seq_at(&n, &own);
        n.a.shutdown().await;
        cleared(&[&n.dir]);
        if both {
            assert_eq!(answers, [Err(RevokeRefusal::NotStanding { forwarded: true }), Err(RevokeRefusal::NotStanding { forwarded: true })], "persist {persist}");
        } else {
            assert_eq!((answers, at_own), ([Ok(true), Ok(false)], Some(2)), "persist {persist}");
        }
    }
}

/// **A gateway back without its journal reads no more than a bound of what stands at a call's revocation keys**, and its answer says what it did: it finds its own
/// earlier cancel among the newest, and behind more forged ones it does not; held out of both keys it says that nothing was forwarded. Seen failing first:
/// every record was verified, and the text said that the provider had been told.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_gateway_without_its_journal_reads_a_bounded_number_and_says_what_it_did() {
    let n = node(Opts { mint: true, tools: true, ..Opts::default() }).await;
    let (_framed, term) = n.framed(&n.a.node_id().clone(), "quick").await;
    let (at, window) = (call_checkpoint_key(&n.gateway(), &term), call_issuer::call_window_key(&n.gateway(), &term));
    let own = call_issuer::revocation_key(n.ctx(), &term).unwrap();
    call_issuer::revoke_call(n.ctx(), &term).await.unwrap();
    let cancel = n.kv(&own).unwrap();
    let forged = Bytes::from(String::from_utf8_lossy(&cancel).replacen("\"seq\":2", "\"seq\":3", 1));
    assert_ne!(forged, cancel);
    // As after a restart with an empty disk: it holds nothing of the call, so its own loop writes nothing again.
    call_issuer::test_forget_issued(n.ctx(), &term);
    for key in [&at, &window] {
        member_writes(&n, key, None, 1_000);
    }
    let forge = |n_of_them: u32, ahead_ms: u64| for i in 0..n_of_them {
        let key = call_revocation_key(&n.gateway(), &term, &CallTag::from_hex(&format!("{i:032x}")).unwrap());
        member_writes(&n, &key, Some(&forged), ahead_ms);
    };
    forge(200, 1_000);
    let found = call_issuer::begin_revoke(n.ctx(), &term).map(|p| p.repeat);
    call_issuer::test_forget_issued(n.ctx(), &term);
    // While it held the call its loop may have written the cancel again, at every key and newer than those: all of it is past once more.
    for key in [&at, &window] {
        member_writes(&n, key, None, 60_000);
    }
    forge(300, 60_000);
    let hidden = call_issuer::begin_revoke(n.ctx(), &term).map(|p| p.repeat);
    // The checkpoint alone is known, and then held.
    member_writes(&n, &at, Some(&cancel), 120_000);
    let member = NodeId::new("127.0.0.1", 1).unwrap();
    let pending = call_issuer::begin_revoke(n.ctx(), &term).unwrap();
    crate::store::apply_and_notify(&n.ctx().kv_state, &crate::framing::make_gossip_update_stamped(&member, 5, Arc::from(at.as_str()), Bytes::from_static(b"~"), false, u64::MAX));
    let held = call_issuer::finish_revoke(n.ctx(), &pending).await;
    n.a.shutdown().await;
    cleared(&[&n.dir]);
    assert_eq!(found, Ok(true), "its own, among 200 newer ones");
    assert_eq!(hidden, Err(RevokeRefusal::UnknownTerm), "behind 300");
    assert_eq!(held, Err(RevokeRefusal::NotStanding { forwarded: false }));
    let said = super::call_cancel::CancelRefusal::from(held.unwrap_err()).to_string();
    assert!(said.contains("was not forwarded"), "{said}");
}

/// **Nobody bars a call by its id**, which is the gateway's next clock tick and can be guessed: what tells the key is in the mandate alone, not in
/// the KV. Seen failing first, by the reviewer: 6,000 deletions for ids to come barred the next 20 calls of 20.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_call_is_not_barred_by_who_guesses_its_id() {
    let (g, p, cert_dir) = pair_on_own_runtimes(Opts { mint: true, ..Opts::default() }).await;
    let (framed, term) = g.framed(p.a.node_id(), "quick").await;
    let guessed = call_revocation_key(&g.gateway(), &term, &CallTag::from_hex(&"00".repeat(16)).unwrap());
    let plain = guessed.rsplit_once('-').unwrap().0.to_string();
    for key in [&guessed, &plain] {
        member_writes(&p, key, None, 0);
    }
    let own = call_issuer::revocation_key(g.ctx(), &term).unwrap();
    let told = own.rsplit_once('-').unwrap().1.to_string();
    let in_kv = |n: &N| crate::store::scan_kv_prefix(&n.ctx().kv_state, "").iter().any(|(k, v)| k.contains(&told) || String::from_utf8_lossy(v).contains(&told));
    let (known_g, known_p) = (in_kv(&g), in_kv(&p));
    let answer = g.send(p.a.node_id(), framed).await;
    g.a.shutdown().await;
    p.a.shutdown().await;
    cleared(&[&g.dir, &p.dir, &cert_dir]);
    assert!(answer["error"].is_null() && !answer["result"].is_null(), "{answer}");
    assert_eq!((known_g, known_p), (false, false), "the KV does not say what tells the key");
}

/// **A record that is answered as written is the one that stands**, also where a member's is stamped ahead of this node's clock, in every writer whose caller
/// goes on from it. Seen failing first: each answered `Ok`, and the store held the member's.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_durable_write_answers_for_what_stands() {
    for persist in [true, false] {
        let n = node(Opts { persist, ..Opts::default() }).await;
        let theirs = Bytes::from_static(b"a member's");
        let mut stood = Vec::new();
        for key in ["call/x/c1/checkpoint", "grant/x/r1/consumed"] {
            member_writes(&n, key, Some(&theirs), 10_000);
            let wrote = if key.starts_with("call/") {
                call_issuer::write_durable(n.ctx(), key.into(), b"ours".to_vec()).await.is_ok()
            } else {
                super::state_machine::write_owned_kv_durable(n.ctx(), key, b"ours".to_vec()).await.is_ok()
            };
            stood.push((wrote, n.kv(key)));
        }
        n.a.shutdown().await;
        cleared(&[&n.dir]);
        assert_eq!(stood, vec![(true, Some(Bytes::from_static(b"ours"))); 2], "persist {persist}");
    }
}

/// **A member that writes without end costs a bounded number of records**: both at once, then after 1, 2, 4, 8, 16 and each 30 s.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_gateway_writes_a_cancel_again_at_a_slowing_pace() {
    let n = node(Opts { mint: true, tools: true, ..Opts::default() }).await;
    let me = n.a.node_id().clone();
    let (_framed, term) = n.framed(&me, "quick").await;
    call_issuer::revoke_call(n.ctx(), &term).await.unwrap();
    n.a.shutdown().await; // its own loop
    let writes = std::cell::Cell::new(1_000);
    let written = call_issuer::test_hooks::written_again_in_an_hour(n.ctx(), &term, || {
        writes.set(writes.get() + 1);
        member_writes(&n, &call_checkpoint_key(&n.gateway(), &term), Some(&Bytes::from_static(b"{}")), writes.get());
        member_writes(&n, &call_issuer::revocation_key(n.ctx(), &term).unwrap(), None, writes.get());
    }).await;
    cleared(&[&n.dir]);
    assert!((230..=260).contains(&written), "{written}");
}

/// **At `/a2a` a cancel that does not stand is told by its reason**, and not by the sentence alone: a member holds both records by the latest
/// stamp there is, `tasks/cancel` is answered `-32603` with `data.reason` `cancel_not_standing`, and the call has stopped all the same.
#[cfg(feature = "a2a")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_cancel_that_does_not_stand_has_a_reason_at_a2a() {
    let (g, p, cert_dir) = pair_on_own_runtimes(Opts { mint: true, more_doors: true, ..Opts::default() }).await;
    let _bound = super::call_cancel_tests::bound(&g, super::call_cancel_tests::NOT_THIS_TESTS_BOUND_MS);
    assert!(until(|| crate::store::scan_kv_prefix(&g.ctx().kv_state, "cap/").iter().any(|(k, _)| k.contains("depot")), Duration::from_secs(20)).await);
    let g = Arc::new(g);
    let send = serde_json::json!({"id": "t-1", "skillId": "depot/dispatch", "message": {"role": "user", "parts": [{"type": "text", "text": "go"}]}});
    let g2 = Arc::clone(&g);
    let answered = tokio::spawn(async move { super::call_cancel_tests::a2a(&g2, "alice-secret", "tasks/send", send).await });
    p.running(1).await;
    let term = g.ctx().call_issuer.issued_terms().pop().expect("minted");
    let member = NodeId::new("127.0.0.1", 1).unwrap();
    for (key, value) in [(call_checkpoint_key(&g.gateway(), &term), Some(Bytes::from_static(b"~"))), (call_issuer::revocation_key(g.ctx(), &term).unwrap(), None)] {
        let update = crate::framing::make_gossip_update_stamped(&member, 5, Arc::from(key), value.clone().unwrap_or_default(), value.is_none(), u64::MAX);
        crate::store::apply_and_notify(&g.ctx().kv_state, &update);
    }
    let v = super::call_cancel_tests::a2a(&g, "alice-secret", "tasks/cancel", serde_json::json!({"id": "t-1"})).await;
    let stopped = until(|| p.authority.running_count() == 0, Duration::from_secs(20)).await;
    answered.abort();
    g.a.shutdown().await;
    p.a.shutdown().await;
    cleared(&[&cert_dir]);
    assert_eq!((v["error"]["code"].as_i64(), v["error"]["data"]["reason"].as_str()), (Some(-32603), Some("cancel_not_standing")), "{v}");
    assert!(stopped, "the provider was told");
}
