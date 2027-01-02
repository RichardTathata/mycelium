//! Identity-and-lifecycle I4, PR 3: the cancel doors — the cancel-forward, the cancel receipt, MCP
//! `notifications/cancelled` and A2A `tasks/cancel` — end to end over two nodes (`call_mint_tests`' gateway and
//! provider). Each test names the plant it was seen failing against.
//!
//! **A test that holds the revoke write (`hold_revoke_writes`) to order a cancel's answer, and bounds that answer once
//! the write is released, runs its gateway without `[persistence]` and without an evidence journal** (`no_journal`;
//! none of them reads it). The gate is the test's stand-in for the durable write's wait, and its "answered once on
//! disk" assertions read the gate (`finish_revoke`'s `before_revoke_write`), not the disk. "Not yet on disk" is read
//! from `Issued::durable_seq`, never from the KV: the gateway's KV may hold the revoking checkpoint before its sync,
//! because the re-assertion writes what the gateway holds as issued without an fsync (#794's review, K1), so each such
//! test drives that write itself (`call_issuer::test_hooks::durable_around_a_late_reassertion`; the wiki's *A held
//! revoke write is not an empty KV*). Under the gate a real WAL adds only the runner's disk, whose `fdatasync` has no bound of its own, and a
//! `Lenient` journal up to 5 s a door decision. On PR #1000's CI a stall consistent with the disk held the released
//! write past the F1 test's 15 s (`docs/wiki/dev/testing/testing.md`, *A held write needs no disk under it*). Without
//! a WAL, `finish_revoke` writes through `kv_set_with_receipt`: the same gate, the same hooks, the same KV and gossip.
//! A required-sync write's ordering (nothing applied before the sync) is pinned in core, by
//! `a_refused_required_sync_write_leaves_nothing_visible` and the `hold_after_sync_under` test in `src/lib_tests.rs`;
//! **no test pins it for the revoke write itself.** The crash test, `a_gateway_crash_between_…`, aborts the cancel at
//! the gate, before `write_durable`, so it pins only that a crash before the write leaves no record. The two `…_while_the_revoke_write_is_held` modes keep the WAL: `mode` is its sync mode,
//! and their 30 s bound after the release outlasts a 16 s stall.

#[allow(unused_imports)] // by the features of the build
use crate::agent::rpc::Said;
use super::call_cancel::{self, CallSink, DoorCancel, CANCEL_RPC_KIND, MAX_MCP_CANCEL_ENTRIES};
use super::call_issuer;
use super::call_mint_tests::{node, pair_on_own_runtimes, released, until, Opts, F_MS, MCP, N};
use super::gateway_authority::call_checkpoint_key;
use crate::mandate::authority::SignedRevocationCheckpoint;
use crate::{CancelClass, NodeId};
use bytes::Bytes;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

/// The provider's answer to a cancel-forward of `checkpoint`, sent by `from` as a self envelope.
async fn forward_from(from: &super::TaskCtx, to: &NodeId, checkpoint: &SignedRevocationCheckpoint) -> serde_json::Value {
    let payload = serde_json::to_vec(&serde_json::json!({ "v": 1, "checkpoint": checkpoint })).unwrap();
    let reply = super::rpc::rpc_call_ctx(from, to.clone(), Arc::from(CANCEL_RPC_KIND), Bytes::from(payload), Duration::from_secs(10)).await.expect("the provider answers");
    serde_json::from_slice(&reply).unwrap()
}

fn stat(n: &super::call_mint_tests::N, family: &str, label: &str) -> u64 {
    let c = &n.ctx().call_issuer;
    let map = match family {
        "receipts" => &c.cancel_receipts,
        _ => &c.cancel_forwards_refused,
    };
    map.pin().get(label).copied().unwrap_or(0)
}

/// §9 O17: `n`'s cancel answer bound held at `ms` while this lives (`call_cancel::test_hooks::CANCEL_BOUND_MS`).
pub(super) struct Bound(String);

impl Drop for Bound {
    fn drop(&mut self) {
        call_cancel::test_hooks::CANCEL_BOUND_MS.pin().remove(&self.0);
    }
}

pub(super) fn bound(n: &super::call_mint_tests::N, ms: u64) -> Bound {
    call_cancel::test_hooks::CANCEL_BOUND_MS.pin().insert(n.a.node_id().to_string(), ms);
    Bound(n.a.node_id().to_string())
}

/// §9 O17: the bound a test that is not about it runs a door's cancel under — `cancel_answer_timeout_ms`' cap, past
/// every wait such a test holds a write for, so its answer is the one it asserts and never the bound's.
pub(super) const NOT_THIS_TESTS_BOUND_MS: u64 = mycelium_core::config::CANCEL_ANSWER_TIMEOUT_CAP_MS;

/// **The cancel-forward stops a running call without the KV** (the maintainer's H1: the primary path). A client's
/// call through `g`'s `/mcp` runs at `p`; the gateway's revoking checkpoint is signed and sent to `p` directly — and
/// **written nowhere**: `p`'s KV still holds the first checkpoint, sequence 1. `p` holds the revocation, its sweep
/// stops the call, and it answers `stopped`: the tool's future was dropped, the stop record names the term. Seen
/// failing first with `answer` planted to skip `hold_call_revocation` (answer `not_running`): the call ran on.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_cancel_forward_stops_a_running_call_without_the_kv() {
    let (g, p, cert_dir) = pair_on_own_runtimes(Opts { mint: true, ..Opts::default() }).await;
    let g = Arc::new(g);
    let g2 = Arc::clone(&g);
    let answered = tokio::spawn(async move { g2.client_call("slow").await });
    p.running(1).await;
    p.began(1).await;
    let term = g.ctx().call_issuer.issued_terms().pop().expect("minted");
    let cp = call_checkpoint_key(&g.gateway(), &term);
    assert!(until(|| p.kv(&cp).is_some(), Duration::from_secs(10)).await, "the first checkpoint reached the provider");

    let revoking = call_issuer::test_sign_checkpoint(g.ctx(), &term, 2, g.now(), true);
    let v = forward_from(g.ctx(), p.a.node_id(), &revoking).await;
    assert_eq!(v["class"], "stopped", "the provider answers its own confirmed stop: {v}");
    let reply = tokio::time::timeout(Duration::from_secs(10), answered).await.expect("the client is answered").unwrap();
    assert!(reply.to_string().contains("cancelled"), "{reply}");
    p.running(0).await;
    assert_eq!((p.started.load(Ordering::SeqCst), p.finished.load(Ordering::SeqCst)), (1, 0), "the tool never finished");
    assert_eq!(p.authority.named_stop_records().last().and_then(|s| s.term.clone()), Some(term.clone()));
    let held = serde_json::from_slice::<SignedRevocationCheckpoint>(&p.kv(&cp).unwrap()).unwrap();
    assert_eq!(held.checkpoint.seq, 1, "the provider's KV still holds the first checkpoint: the stop came from the forward");
    g.a.shutdown().await;
    p.a.shutdown().await;
    let _ = std::fs::remove_dir_all(&cert_dir);
}

/// **`GossipAgent::cancel_call` returns the receipt the provider answered, and counts it.** The gateway revokes and
/// records, forwards, and the receipt is `Stopped` — the provider's confirmed stop; `GET /stats`'
/// `call_cancel_receipts.stopped` counts it. A second cancel of the same term is `NotRunning`: the revoke is
/// idempotent, the provider still holds the revocation and runs nothing under it. An unknown term is refused,
/// nothing forwarded. Seen failing first with `cancel` planted to return `NotForwarded` without forwarding: the
/// receipt said nothing of the provider's stop.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn cancel_call_returns_the_providers_receipt_and_counts_it() {
    let (g, p, cert_dir) = pair_on_own_runtimes(Opts { mint: true, ..Opts::default() }).await;
    let g = Arc::new(g);
    let g2 = Arc::clone(&g);
    let answered = tokio::spawn(async move { g2.client_call("slow").await });
    p.running(1).await;
    p.began(1).await;
    let term = g.ctx().call_issuer.issued_terms().pop().expect("minted");
    let receipt = g.a.cancel_call(&term).await.expect("recorded");
    assert_eq!((receipt.term.as_str(), &receipt.class), (term.as_str(), &CancelClass::Stopped), "{receipt:?}");
    let reply = tokio::time::timeout(Duration::from_secs(10), answered).await.expect("answered").unwrap();
    assert!(reply.to_string().contains("cancelled"), "{reply}");
    assert_eq!(p.finished.load(Ordering::SeqCst), 0);
    assert_eq!(stat(&g, "receipts", "stopped"), 1);
    // The revocation also reached the provider by the KV, and on a slower machine (CI's) it stopped the call before
    // the forward arrived: the provider answers from the stop record it keeps, not `NotRunning` (#799's CI, first
    // run — the fail-first evidence of the fix). A second cancel of the stopped term is that case, every time.
    let again = g.a.cancel_call(&term).await.expect("idempotent");
    assert_eq!(again.class, CancelClass::Stopped, "the work under the term was stopped here, and its record says so: {again:?}");
    assert_eq!(g.a.cancel_call("c1").await, Err(crate::CancelRefusal::UnknownTerm));
    let stats: serde_json::Value = reqwest::Client::new().get(format!("http://127.0.0.1:{}/stats", g.http_port)).send().await.unwrap().json().await.unwrap();
    assert_eq!(stats["call_cancel_receipts"]["stopped"].as_u64(), Some(2), "{}", stats["call_cancel_receipts"]);
    g.a.shutdown().await;
    p.a.shutdown().await;
    let _ = std::fs::remove_dir_all(&cert_dir);
}

/// Run what `work` makes under `kernel`, at the wall time `now`, on a thread and a runtime of its own: a kernel belongs to its thread,
/// and on a test's own every task of the test, and of a node started there, would record into it.
#[cfg(feature = "sim")]
async fn under<T: Send + 'static, F: std::future::Future<Output = T>>(
    kernel: mycelium_sim::Kernel, now: u64, work: impl FnOnce() -> F + Send + 'static,
) -> (T, mycelium_sim::Kernel) {
    use mycelium_core::sim_seam::{install, pause_clock_for_replay, resume_clock_after_replay, take, SimContext};
    tokio::task::spawn_blocking(move || {
        tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap().block_on(async move {
            let replaying = kernel.mode() == mycelium_sim::Mode::Replay;
            install(SimContext { kernel, sources: mycelium_sim::Sources::seeded(9, now), node: "n".into(), offsets: Default::default() });
            if replaying { pause_clock_for_replay(); }
            let out = work().await;
            if replaying { resume_clock_after_replay(); }
            (out, take().expect("installed").kernel)
        })
    }).await.unwrap_or_else(|e| std::panic::resume_unwind(e.into_panic()))
}

/// **A recording of a provider answering a cancel replays** (#833): it stops the call, waits for the work to end, and says
/// `stopped`; then the same for a second call, from the first one's recording. The work's end wins the wait, so the recording holds
/// no wait. Seen failing first, as `replay diverged` at `authority/cancel-confirm`.
#[cfg(feature = "sim")]
#[tokio::test]
async fn a_recorded_answer_to_a_cancel_replays() {
    let (g, p, cert_dir) = pair_on_own_runtimes(Opts { mint: true, ..Opts::default() }).await;
    let g = Arc::new(g);
    let by = crate::mandate::PrincipalId::new(super::gateway_caller::node_principal(g.a.node_id())).expect("a principal");
    let mut recorded = None;
    for run in 1..=2 {
        let g2 = Arc::clone(&g);
        let answered = tokio::spawn(async move { g2.client_call("slow").await });
        p.running(1).await;
        p.began(run).await;
        // The newest: the first call's term is still listed in the second run. A term is `c` and a number.
        let term = g.ctx().call_issuer.issued_terms().into_iter().max_by_key(|t| (t.len(), t.clone())).expect("minted");
        let revoking = call_issuer::test_sign_checkpoint(g.ctx(), &term, 2, g.now(), true);
        let kernel = recorded.clone().map_or_else(mycelium_sim::Kernel::recording, mycelium_sim::Kernel::replaying);
        let (ctx, by) = (Arc::clone(p.ctx()), by.clone());
        let (said, kernel) = under(kernel, g.now(), move || async move { call_cancel::answer(&ctx, &by, &revoking, true).await }).await;
        assert_eq!(serde_json::from_slice::<serde_json::Value>(&said).unwrap()["class"], "stopped", "run {run}");
        let trace = kernel.trace().clone();
        if run == 1 {
            assert!(!trace.entries().is_empty() && !trace.to_text().contains("cancel-confirm"), "the work's end did not win the wait:\n{}", trace.to_text());
            recorded = Some(trace);
        } else {
            assert!(kernel.is_exhausted(), "the replay stopped at {} of {}", kernel.position(), trace.entries().len());
        }
        let _ = tokio::time::timeout(Duration::from_secs(10), answered).await.expect("the call was stopped");
    }
    g.a.shutdown().await;
    p.a.shutdown().await;
    let _ = std::fs::remove_dir_all(&cert_dir);
}

/// **A recording of a cancel-forward that nobody answers replays** (#833): it sends again on its back-off, answers its caller when
/// the receipt is due, and stops at the end of the call's window, in the recorded order. Seen failing first, as `replay diverged` at
/// `authority/cancel-forward-retry`: the wait's length was what was left on the machine's clock.
#[cfg(feature = "sim")]
#[tokio::test]
async fn a_recorded_forward_that_nobody_answers_replays() {
    let (g, p, cert_dir) = pair_on_own_runtimes(Opts { mint: true, ..Opts::default() }).await;
    let me = g.a.node_id().to_string();
    // An hour ahead of the node's own clock, which goes on in both runs.
    let now = g.now() + 3_600_000;
    let revoking = call_issuer::test_sign_checkpoint(g.ctx(), "c7", 2, now, true);
    let mut recorded = None;
    for run in 1..=2 {
        call_cancel::test_hooks::DROP_FIRST_SENDS.pin().insert(me.clone(), Arc::new(std::sync::atomic::AtomicU32::new(16)));
        // Both runs are one node, which decides by the highest time it has read: the first run's, in the second. A replay begins where its recording did,
        // so the clock is taken back by more than it follows down.
        g.ctx().hlc.decides().at(now - mycelium_core::decision_clock::FOLLOWS_DOWN_MS - 3_600_000);
        let kernel = recorded.clone().map_or_else(mycelium_sim::Kernel::recording, mycelium_sim::Kernel::replaying);
        let (ctx, target, revoking) = (Arc::clone(g.ctx()), p.a.node_id().clone(), revoking.clone());
        let (said, kernel) = under(kernel, now, move || async move {
            let mut said = None;
            call_cancel::forward_once(&ctx, "c7", target, &revoking, now + 2_000, false, |class| said = Some(class)).await;
            said
        }).await;
        assert_eq!(said, Some(CancelClass::DeliveryUnknown), "run {run}");
        let trace = kernel.trace().clone();
        let retries = trace.to_text().matches("\tauthority/cancel-forward-retry#").count();
        assert_eq!(retries, 3, "0.5 s, 1.5 s and 3.5 s after the first, the last past the window:\n{}", trace.to_text());
        if run == 2 { assert!(kernel.is_exhausted(), "the replay stopped at {} of {}", kernel.position(), trace.entries().len()); }
        recorded = Some(trace);
    }
    call_cancel::test_hooks::DROP_FIRST_SENDS.pin().remove(&me);
    g.a.shutdown().await;
    p.a.shutdown().await;
    let _ = std::fs::remove_dir_all(&cert_dir);
}

/// **A cancel-forward from a node other than the term's issuing gateway is refused `cancel_not_from_issuer`, and the
/// call keeps running** (exit 7). `p` itself relays the gateway's genuine, gateway-signed revoking checkpoint to
/// itself: refused by name, counted, nothing held — and the call still runs. Then the gateway's own forward stops it.
/// Seen failing first with `admit` planted to take the issuer from the checkpoint instead of the sender: the relayed
/// checkpoint stopped the call.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_cancel_forward_from_another_node_is_refused_and_the_call_keeps_running() {
    let (g, p, cert_dir) = pair_on_own_runtimes(Opts { mint: true, ..Opts::default() }).await;
    let g = Arc::new(g);
    let g2 = Arc::clone(&g);
    let answered = tokio::spawn(async move { g2.client_call("slow").await });
    p.running(1).await;
    let term = g.ctx().call_issuer.issued_terms().pop().expect("minted");
    let revoking = call_issuer::test_sign_checkpoint(g.ctx(), &term, 2, g.now(), true);
    let v = forward_from(p.ctx(), p.a.node_id(), &revoking).await;
    assert_eq!((v["class"].as_str(), v["reason"].as_str()), (Some("refused"), Some("cancel_not_from_issuer")), "{v}");
    assert_eq!(stat(&p, "forwards", "cancel_not_from_issuer"), 1);
    tokio::time::sleep(Duration::from_millis(3 * F_MS / 20 + 200)).await;
    assert_eq!(p.authority.running_count(), 1, "the call keeps running");
    assert!(!answered.is_finished());
    let v = forward_from(g.ctx(), p.a.node_id(), &revoking).await;
    assert_eq!(v["class"], "stopped", "{v}");
    let _ = tokio::time::timeout(Duration::from_secs(10), answered).await;
    g.a.shutdown().await;
    p.a.shutdown().await;
    let _ = std::fs::remove_dir_all(&cert_dir);
}

/// **No answer is `DeliveryUnknown`, never a negative, and the KV still stops the call** (exit 8's receipt half; the
/// receipts ADR). With the gateway's forwards suppressed, `cancel_call`'s receipt is `DeliveryUnknown` — and the
/// revocation it recorded reaches the provider by the KV and stops the call within *F*. Seen failing first with a
/// failed forward mapped to `NotRunning`.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn no_answer_is_delivery_unknown_and_the_kv_still_stops_the_call() {
    let (g, p, cert_dir) = pair_on_own_runtimes(Opts { mint: true, ..Opts::default() }).await;
    let g = Arc::new(g);
    let g2 = Arc::clone(&g);
    let answered = tokio::spawn(async move { g2.client_call("slow").await });
    p.running(1).await;
    let term = g.ctx().call_issuer.issued_terms().pop().expect("minted");
    call_cancel::test_hooks::SUPPRESS_FORWARD.pin().insert(g.a.node_id().to_string(), ());
    let asked = std::time::Instant::now();
    let receipt = g.a.cancel_call(&term).await.expect("recorded");
    assert_eq!(receipt.class, CancelClass::DeliveryUnknown, "{receipt:?}");
    let reply = tokio::time::timeout(Duration::from_secs(10), answered).await.expect("answered").unwrap();
    assert!(reply.to_string().contains("cancelled"), "{reply}");
    assert!(asked.elapsed() < Duration::from_millis(F_MS), "the KV path stopped it within F: {:?}", asked.elapsed());
    call_cancel::test_hooks::SUPPRESS_FORWARD.pin().remove(&g.a.node_id().to_string());
    g.a.shutdown().await;
    p.a.shutdown().await;
    let _ = std::fs::remove_dir_all(&cert_dir);
}

/// **A call that reaches the provider after its cancel-forward is refused `revoked`** — the provider held the
/// revocation it was sent, so the call never runs, whatever arrives later. The gateway mints a call and records it
/// without sending; `cancel_call` answers `NotRegistered` (the provider never saw it) and holds the term's window; the envelope, sent
/// now, is refused `call_mandate_not_established` with `data.cause` `revoked`, the tool not started. Seen failing
/// first with `hold_call_revocation` planted to hold nothing for a scope it has no window for (`NotHeld`).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_call_arriving_after_its_cancel_forward_is_refused_revoked() {
    let (g, p, cert_dir) = pair_on_own_runtimes(Opts { mint: true, ..Opts::default() }).await;
    let (framed, term) = g.framed(p.a.node_id(), "quick").await;
    let receipt = g.a.cancel_call(&term).await.expect("recorded");
    // The call has not reached the provider, which never registered it: it cannot say the call is not running
    // (#799's review, M1).
    assert_eq!(receipt.class, CancelClass::NotRegistered, "{receipt:?}");
    let scope = format!("call:{term}");
    assert!(p.authority.holds_call_window(&crate::mandate::PrincipalId::new(g.gateway()).unwrap(), &scope), "the provider holds the revoked term");
    let v = g.send(p.a.node_id(), framed).await;
    assert_eq!((v["error"]["data"]["detail"].as_str(), v["error"]["data"]["cause"].as_str()), (Some("call_mandate_not_established"), Some("revoked")), "{v}");
    assert_eq!(p.started.load(Ordering::SeqCst), 0, "nothing ran");
    g.a.shutdown().await;
    p.a.shutdown().await;
    let _ = std::fs::remove_dir_all(&cert_dir);
}

/// **Exit 8: work whose agent made no promise to stop is `Unbounded`, never `Stopped`.** Under a plain (not
/// cancellable) rule, a call to a tool registered with `register_mcp_tool_unstoppable` is admitted and registered
/// unconfirmed under its `call:` mandate; its cancel's receipt is `Unbounded`, and the stop record claims no
/// confirmation. Seen failing first with `call_registrations` planted to count every registration as confirmed: the
/// receipt said `Stopped`.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_cancel_of_work_whose_agent_made_no_promise_to_stop_is_unbounded() {
    let (g, p, cert_dir) = pair_on_own_runtimes(Opts { mint: true, plain: true, more_doors: true, ..Opts::default() }).await;
    let key = format!("tools/unstoppable/{}", p.a.node_id());
    assert!(until(|| g.kv(&key).is_some(), Duration::from_secs(20)).await);
    let g = Arc::new(g);
    let g2 = Arc::clone(&g);
    let _answered = tokio::spawn(async move { g2.client_call("unstoppable").await });
    p.running(1).await;
    let term = g.ctx().call_issuer.issued_terms().pop().expect("minted");
    let receipt = g.a.cancel_call(&term).await.expect("recorded");
    assert_eq!(receipt.class, CancelClass::Unbounded, "{receipt:?}");
    assert_eq!(stat(&g, "receipts", "unbounded"), 1);
    g.a.shutdown().await;
    p.a.shutdown().await;
    let _ = std::fs::remove_dir_all(&cert_dir);
}

/// One MCP request to `n`'s `/mcp` under `token`.
pub(super) async fn mcp(n: &super::call_mint_tests::N, token: &str, body: serde_json::Value) -> (u16, String) {
    let resp = reqwest::Client::new().post(format!("http://127.0.0.1:{}/mcp", n.http_port)).bearer_auth(token).json(&body).send().await.expect("the gateway answers");
    (resp.status().as_u16(), resp.text().await.unwrap_or_default())
}

/// **Exit 7, MCP: `notifications/cancelled` cancels the caller's own call, and another principal's finds nothing.**
/// Alice's `tools/call` (id 7) runs at the provider. Bob's `notifications/cancelled` for request 7 is answered `202`,
/// counted `unmatched`, and the call keeps running. Alice's is answered `202`, and the call stops: her `tools/call` is
/// answered `cancelled`, the tool never finishes, and the receipt is counted `stopped`. Seen failing first with the
/// table's key planted without its principal: Bob's notification stopped Alice's call.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn notifications_cancelled_cancels_the_callers_own_call_and_no_one_elses() {
    let (g, p, cert_dir) = pair_on_own_runtimes(Opts { mint: true, ..Opts::default() }).await;
    let g = Arc::new(g);
    let g2 = Arc::clone(&g);
    let answered = tokio::spawn(async move {
        mcp(&g2, "alice-secret", serde_json::json!({"jsonrpc": "2.0", "id": 7, "method": "tools/call", "params": {"name": "slow", "arguments": {"aisle": 4}}})).await
    });
    p.running(1).await;
    let cancel = serde_json::json!({"jsonrpc": "2.0", "method": "notifications/cancelled", "params": {"requestId": 7, "reason": "user"}});
    let (status, body) = mcp(&g, "bob-secret", cancel.clone()).await;
    assert_eq!((status, body.as_str()), (202, ""), "a notification has no reply");
    assert_eq!(g.ctx().call_issuer.mcp_cancels.unmatched.load(Ordering::Relaxed), 1, "bob's cancel found no call of his");
    tokio::time::sleep(Duration::from_millis(3 * F_MS / 20 + 200)).await;
    assert_eq!(p.authority.running_count(), 1, "alice's call keeps running");
    let (status, _) = mcp(&g, "alice-secret", cancel).await;
    assert_eq!(status, 202);
    let (_, reply) = tokio::time::timeout(Duration::from_secs(10), answered).await.expect("alice is answered").unwrap();
    assert!(reply.contains("cancelled"), "{reply}");
    p.running(0).await;
    assert_eq!(p.finished.load(Ordering::SeqCst), 0);
    assert_eq!(g.ctx().call_issuer.mcp_cancels.cancelled.load(Ordering::Relaxed), 1);
    assert!(until(|| stat(&g, "receipts", "stopped") == 1, Duration::from_secs(10)).await, "the forward's receipt is counted");
    g.a.shutdown().await;
    p.a.shutdown().await;
    let _ = std::fs::remove_dir_all(&cert_dir);
}

/// **The `/mcp` table is bounded**: at [`MAX_MCP_CANCEL_ENTRIES`] a new call is not registered and is counted
/// `table_full`; a key already in flight is not registered again (`collisions`); a registration's drop removes its
/// entry; and entries older than `call_mandate_ttl_secs` are evicted to make room, a fresh one kept. Seen failing first
/// with the cap check taken out: the table grew past it.
///
/// The table's clock is held (`test_hooks::MCP_TABLE_NOW_MS`) at one instant through the fill, and then stepped past
/// the window (#958): with the running clock, a fill slower than the 1 s window left its first entries stale, the
/// one-over-the-cap call evicted them and was registered, and the test failed `full` on CI. Seen failing first with
/// the clock stepped 1.5 s halfway through the fill: `full`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_mcp_cancel_table_is_bounded_and_counts_what_it_refuses() {
    let n = node(Opts { ttl_secs: Some(1), ..Opts::default() }).await;
    let clock = TableClock(n.a.node_id().to_string());
    let at = |ms: u64| clock.set(ms);
    let t0 = n.now();
    at(t0);
    let key = |i: usize| ("token:gw/alice".to_string(), String::new(), i.to_string());
    let mut held = Vec::with_capacity(MAX_MCP_CANCEL_ENTRIES);
    for i in 0..MAX_MCP_CANCEL_ENTRIES {
        held.push(call_cancel::register_mcp_call(n.ctx(), key(i)).expect("room"));
    }
    let t = &n.ctx().call_issuer.mcp_cancels;
    // Full, and nothing is past the window: the eviction scan runs (the first always may) and frees nothing.
    assert!(call_cancel::register_mcp_call(n.ctx(), key(MAX_MCP_CANCEL_ENTRIES)).is_none(), "full");
    assert_eq!(t.full.load(Ordering::Relaxed), 1);
    drop(held.pop());
    assert!(call_cancel::register_mcp_call(n.ctx(), key(0)).is_none(), "a key in flight");
    assert_eq!(t.collisions.load(Ordering::Relaxed), 1);
    let again = call_cancel::register_mcp_call(n.ctx(), key(MAX_MCP_CANCEL_ENTRIES - 1)).expect("a dropped registration's entry is gone");
    drop(again);
    std::mem::forget(held);
    // One millisecond past the window every entry is stale, and a new call gets room; one stamped now is kept.
    let ttl_ms = n.ctx().config.call_mandate_ttl_secs * 1_000;
    at(t0 + ttl_ms + 1);
    let _fills = call_cancel::register_mcp_call(n.ctx(), key(MAX_MCP_CANCEL_ENTRIES + 2)).expect("one below the cap");
    let k = key(MAX_MCP_CANCEL_ENTRIES + 1);
    assert!(call_cancel::register_mcp_call(n.ctx(), k).is_some(), "stale entries are evicted");
    assert_eq!(t.full.load(Ordering::Relaxed), 1, "the eviction made room: not counted full");
    assert!(call_cancel::test_hooks::mcp_sink(n.ctx(), &key(MAX_MCP_CANCEL_ENTRIES + 2)).is_some(), "the fresh entry is kept");
    assert!(call_cancel::test_hooks::mcp_sink(n.ctx(), &key(0)).is_none(), "the stale entry is gone");
    n.a.shutdown().await;
}

/// The `/mcp` table's held clock for one node (`test_hooks::MCP_TABLE_NOW_MS`), cleared on drop — so a test that
/// panics partway does not leave its node's clock held for a later test of the same node id (#961's review nit).
struct TableClock(String);

impl TableClock {
    fn set(&self, ms: u64) {
        call_cancel::test_hooks::MCP_TABLE_NOW_MS.pin().insert(self.0.clone(), ms);
    }
}

impl Drop for TableClock {
    fn drop(&mut self) {
        call_cancel::test_hooks::MCP_TABLE_NOW_MS.pin().remove(&self.0);
    }
}

/// #961's review nit: **a held table clock is released when its test panics**. Seen failing first with the clear done
/// by hand after the work (the shape before): the panic skipped it and the clock stayed held.
#[test]
fn a_held_table_clock_is_released_when_its_test_panics() {
    let id = "127.0.0.250:1".to_string();
    let r = std::panic::catch_unwind(|| {
        let clock = TableClock(id.clone());
        clock.set(7);
        panic!("a test failing partway");
    });
    assert!(r.is_err());
    assert!(call_cancel::test_hooks::MCP_TABLE_NOW_MS.pin().get(&id).is_none(), "the clock is still held");
}

/// **A cancel that arrives before the mint sends nothing.** The door's handle is cancelled first (`BeforeMint`);
/// the dispatch then mints, writes its records, sees the flag, revokes the term on disk and refuses
/// `cancelled_before_sent`: the provider never runs the tool. Seen failing first with the dispatch's check taken
/// out: the call was sent and ran.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_cancel_before_the_mint_sends_nothing_and_revokes_the_term() {
    let (g, p, cert_dir) = pair_on_own_runtimes(Opts { mint: true, ..Opts::default() }).await;
    let sink = Arc::new(CallSink::default());
    assert!(matches!(call_cancel::cancel_at_door(g.ctx(), &sink).await, Ok(DoorCancel::BeforeMint)));
    let caller = super::gateway_caller::ResolvedPrincipal { principal: "token:gw/alice".into(), scopes: vec!["mcp:invoke".into()], subject_token: None };
    let payload = serde_json::json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": "quick", "arguments": {"aisle": 4}}}).to_string();
    let dispatch = super::gateway_caller::gateway_rpc_call_with_mandate(g.ctx(), Some(&caller), p.a.node_id().clone(), Arc::from(MCP), Bytes::from(payload), Duration::from_secs(5), None, None, None);
    let out = call_cancel::CALL_SINK.scope(Arc::clone(&sink), dispatch).await;
    assert_eq!(out.err(), Some(super::gateway_caller::GatewayDispatchError::CancelledBeforeSent));
    let term = sink.term().expect("the dispatch filled the term").to_string();
    let cp = call_checkpoint_key(&g.gateway(), &term);
    let held = serde_json::from_slice::<SignedRevocationCheckpoint>(&g.kv(&cp).unwrap()).unwrap();
    assert!(held.checkpoint.revoked.iter().any(|t| t.as_str() == term), "the term is revoked on record");
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(p.started.load(Ordering::SeqCst), 0, "nothing was sent");
    g.a.shutdown().await;
    p.a.shutdown().await;
    let _ = std::fs::remove_dir_all(&cert_dir);
}

/// One A2A request to `n`'s `/a2a` under `token`.
#[cfg(feature = "a2a")]
pub(super) async fn a2a(n: &super::call_mint_tests::N, token: &str, method: &str, params: serde_json::Value) -> serde_json::Value {
    let body = serde_json::json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params});
    let resp = reqwest::Client::new().post(format!("http://127.0.0.1:{}/a2a", n.http_port)).bearer_auth(token).json(&body).send().await.expect("the gateway answers");
    resp.json().await.unwrap_or_default()
}

/// **Exit 7, A2A: `tasks/cancel` revokes the call's term before it removes the task, and the call stops; another
/// principal's cancel is refused and the call keeps running.** Alice's `tasks/send` to the skill `depot/dispatch`
/// (served at the provider by a receiver that declared it stops) runs; Bob's `tasks/cancel` is refused as not the
/// task's creator and the skill keeps running; Alice's is answered `canceled` once the gateway has recorded the
/// revocation, the skill is told its authority lapsed, and the task is gone — her send's late answer does not bring
/// it back. Seen failing first with `handle_tasks_cancel`'s `cancel_at_door` taken out: the skill ran on.
#[cfg(feature = "a2a")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn tasks_cancel_revokes_before_it_removes_and_only_for_the_tasks_owner() {
    let (g, p, cert_dir) = pair_on_own_runtimes(Opts { mint: true, more_doors: true, ..Opts::default() }).await;
    let _bound = bound(&g, NOT_THIS_TESTS_BOUND_MS); // §9 O17: the bound is not this test's subject
    assert!(until(|| crate::store::scan_kv_prefix(&g.ctx().kv_state, "cap/").iter().any(|(k, _)| k.contains("depot")), Duration::from_secs(20)).await, "the gateway sees the skill");
    let g = Arc::new(g);
    let g2 = Arc::clone(&g);
    let send = serde_json::json!({"id": "t-1", "skillId": "depot/dispatch", "message": {"role": "user", "parts": [{"type": "text", "text": "go"}]}});
    let answered = tokio::spawn(async move { a2a(&g2, "alice-secret", "tasks/send", send).await });
    let started = until(|| p.authority.running_count() == 1 || answered.is_finished(), Duration::from_secs(20)).await;
    assert!(started && p.authority.running_count() == 1, "the skill runs under its call: mandate: {:?}", if answered.is_finished() { Some(answered.await.unwrap()) } else { None });
    let v = a2a(&g, "bob-secret", "tasks/cancel", serde_json::json!({"id": "t-1"})).await;
    assert!(v.get("error").is_some(), "bob is not the task's creator: {v}");
    tokio::time::sleep(Duration::from_millis(3 * F_MS / 20 + 200)).await;
    assert_eq!(p.authority.running_count(), 1, "the skill keeps running");
    let v = a2a(&g, "alice-secret", "tasks/cancel", serde_json::json!({"id": "t-1"})).await;
    assert_eq!(v["result"]["status"]["state"], "canceled", "{v}");
    let term = g.ctx().call_issuer.issued_terms().pop().expect("minted");
    let held = serde_json::from_slice::<SignedRevocationCheckpoint>(&g.kv(&call_checkpoint_key(&g.gateway(), &term)).unwrap()).unwrap();
    assert!(held.checkpoint.revoked.iter().any(|t| t.as_str() == term), "revoked on record before the answer");
    let _ = tokio::time::timeout(Duration::from_secs(10), answered).await.expect("the send is answered");
    p.running(0).await;
    assert_eq!(p.finished.load(Ordering::SeqCst), 0, "the skill stopped");
    let v = a2a(&g, "alice-secret", "tasks/get", serde_json::json!({"id": "t-1"})).await;
    assert_eq!(v["result"]["status"]["state"], "canceled", "the cancelled task stays cancelled (ER26: its record reads so): {v}");
    g.a.shutdown().await;
    p.a.shutdown().await;
    let _ = std::fs::remove_dir_all(&cert_dir);
}

// ── #799's review: the fixes, each seen failing first against the plant its doc comment names ───────────────────

/// **H1: `collect` keeps the live issued calls and drops the dead, past a resize of `issued`.** 4 000 terms are held
/// as issued — every other one already past its window + 2·skew — far past papaya's first incremental resize, then
/// `collect` runs. Seen failing first with `collect`'s `papaya::HashMap::retain` put back: papaya 0.1.9's `retain`
/// reads each entry through its tagged pointer after the resize, and the test binary aborts
/// (`misaligned pointer dereference`, `raw/mod.rs`).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn collect_keeps_the_live_issued_calls_and_drops_the_dead_past_a_resize() {
    let n = node(Opts { mint: true, ..Opts::default() }).await;
    let now = n.now();
    let live: std::collections::BTreeSet<String> = (0..4_000u64).filter(|i| i % 2 == 0).map(|i| format!("t{i}")).collect();
    for i in 0..4_000u64 {
        let until = if i % 2 == 0 { now + 3_600_000 } else { 1 };
        call_issuer::test_hold_issued(n.ctx(), &format!("t{i}"), until);
    }
    let _ = call_issuer::collect(n.ctx(), now).await;
    let held: std::collections::BTreeSet<String> = n.ctx().call_issuer.issued_terms().into_iter().collect();
    assert_eq!(held, live, "only the live terms are held after collect");
    n.a.shutdown().await;
}

/// **M1 (the reviewer's probe A): a provider that does not enforce never answers `NotRunning` for a call it runs.**
/// The provider has an execution authority and no provider enforcement, so it registers nothing. A client's 30 s call
/// runs there; its cancel's receipt is `NotRegistered` — the provider cannot see the work — while the tool still
/// runs. Seen failing first with 722ead12's answer planted back (no enforcement check, an unregistered scope
/// answered `not_running`): `NotRunning` with the tool started and unfinished.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_unenforcing_provider_answers_not_registered_never_not_running() {
    let (g, p, cert_dir) = pair_on_own_runtimes(Opts { mint: true, no_enforce: true, ..Opts::default() }).await;
    let g = Arc::new(g);
    let g2 = Arc::clone(&g);
    let answered = tokio::spawn(async move { g2.client_call("slow").await });
    p.began(1).await;
    let term = g.ctx().call_issuer.issued_terms().pop().expect("minted");
    let receipt = g.a.cancel_call(&term).await.expect("recorded");
    assert_eq!(receipt.class, CancelClass::NotRegistered, "{receipt:?}");
    assert_eq!((p.finished.load(Ordering::SeqCst), answered.is_finished()), (0, false), "the call still runs, which is what NotRegistered allows");
    // And it holds nothing (#799's confirm round, M1): a hold here would refuse nothing, since nothing is checked at
    // admission. Seen failing first with the enforcement check taken out of `answer`: one window was held.
    assert_eq!(p.authority.view_sizes().2, 0, "an unenforcing provider holds no revocation");
    g.a.shutdown().await;
    p.a.shutdown().await;
    let _ = std::fs::remove_dir_all(&cert_dir);
}

/// **M1's narrower case: a plain rule's call whose `call:` slot did not establish is `NotRegistered`.** Under a rule
/// that is not cancellable, a call whose second slot is not a mandate runs unregistered at the enforcing provider;
/// a revocation forwarded for its term is answered `NotRegistered`. Seen failing first against the same plant:
/// `not_running`.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_plain_rules_call_with_no_call_mandate_is_not_registered() {
    let (g, p, cert_dir) = pair_on_own_runtimes(Opts { mint: true, plain: true, ..Opts::default() }).await;
    // Framed by the gateway with a second slot that is not a mandate (`malformed`): under the plain rule the call
    // runs, unregistered. Its term is `c{n}` of the envelope, as any minted term would be.
    let n_seen = std::sync::Mutex::new(0u64);
    let bogus = |n: u64| {
        *n_seen.lock().unwrap() = n;
        Some(serde_json::json!({ "not": "a mandate" }))
    };
    let payload = serde_json::json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": "slow", "arguments": {"aisle": 4}}}).to_string();
    let stripped = super::gateway_caller::frame_envelope_minting_at(g.ctx(), p.a.node_id(), MCP, &g.gateway(), &[], Bytes::from(payload), None, None, None, None, g.now(), Some(&bogus)).expect("fits");
    let term = format!("c{}", *n_seen.lock().unwrap());
    let (g2, target) = (Arc::new(g), p.a.node_id().clone());
    let g3 = Arc::clone(&g2);
    let _running = tokio::spawn(async move { g3.send(&target, stripped).await });
    p.began(1).await;
    assert_eq!(p.authority.running_count(), 0, "unregistered");
    let revoking = call_issuer::test_sign_checkpoint(g2.ctx(), &term, 2, g2.now(), true);
    let v = forward_from(g2.ctx(), p.a.node_id(), &revoking).await;
    assert_eq!(v["class"], "not_registered", "{v}");
    g2.a.shutdown().await;
    p.a.shutdown().await;
    let _ = std::fs::remove_dir_all(&cert_dir);
}

/// **L3 (the reviewer's probe B): the hold alone refuses a call that arrives after its cancel.** The revoking
/// checkpoint is forwarded and written nowhere, so the provider's KV holds only sequence 1; the call sent afterwards
/// is refused `revoked` and nothing runs. Seen failing first with `hold_call_revocation` planted to plant the window
/// and answer `Held` without offering the checkpoint: the call ran.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_hold_alone_refuses_a_call_that_arrives_after_its_cancel() {
    let (g, p, cert_dir) = pair_on_own_runtimes(Opts { mint: true, ..Opts::default() }).await;
    let (framed, term) = g.framed(p.a.node_id(), "quick").await;
    let revoking = call_issuer::test_sign_checkpoint(g.ctx(), &term, 2, g.now(), true);
    let v = forward_from(g.ctx(), p.a.node_id(), &revoking).await;
    assert_eq!(v["class"], "not_registered", "{v}");
    let cp = call_checkpoint_key(&g.gateway(), &term);
    assert!(until(|| p.kv(&cp).is_some(), Duration::from_secs(10)).await);
    let held = serde_json::from_slice::<SignedRevocationCheckpoint>(&p.kv(&cp).unwrap()).unwrap();
    assert_eq!(held.checkpoint.seq, 1, "the KV holds only the first checkpoint");
    let v = g.send(p.a.node_id(), framed).await;
    assert_eq!((v["error"]["data"]["detail"].as_str(), v["error"]["data"]["cause"].as_str()), (Some("call_mandate_not_established"), Some("revoked")), "{v}");
    assert_eq!(p.started.load(Ordering::SeqCst), 0, "nothing ran");
    g.a.shutdown().await;
    p.a.shutdown().await;
    let _ = std::fs::remove_dir_all(&cert_dir);
}

/// **L2: an unconfirmed release the KV made before the forward arrived is `Unbounded`, never `Stopped`.** Under a plain
/// rule a tool registered unstoppable runs registered unconfirmed; the gateway's revoke reaches the provider by the KV
/// (no forward), the sweep releases the work, and only then is the cancel forwarded: the provider answers from the
/// unconfirmed stop record. Seen failing first with the `Some(false)` arm planted to answer `stopped`.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_unconfirmed_release_recorded_before_the_forward_is_unbounded() {
    let (g, p, cert_dir) = pair_on_own_runtimes(Opts { mint: true, plain: true, more_doors: true, ..Opts::default() }).await;
    let key = format!("tools/unstoppable/{}", p.a.node_id());
    assert!(until(|| g.kv(&key).is_some(), Duration::from_secs(20)).await);
    let g = Arc::new(g);
    let g2 = Arc::clone(&g);
    let _answered = tokio::spawn(async move { g2.client_call("unstoppable").await });
    p.running(1).await;
    let term = g.ctx().call_issuer.issued_terms().pop().expect("minted");
    assert_eq!(call_issuer::revoke_call(g.ctx(), &term).await, Ok(true), "revoked, by the KV only");
    p.running(0).await;
    let receipt = g.a.cancel_call(&term).await.expect("recorded");
    assert_eq!(receipt.class, CancelClass::Unbounded, "{receipt:?}");
    g.a.shutdown().await;
    p.a.shutdown().await;
    let _ = std::fs::remove_dir_all(&cert_dir);
}

/// **M2 (the reviewer's probe D): a pre-0.2 re-send of a pending task starts no second call, so its cancel reaches
/// the task's only call and the task stays cancelled.** Alice sends `t-r`, then re-sends it while it is pending: the
/// re-send is answered the pending task and nothing more runs (`running_count` stays 1). Her `tasks/cancel` stops
/// that call, and `tasks/get` afterwards finds no task. Seen failing first with the `InFlight` arm taken out
/// (722ead12's reservation): the re-send ran a second call (`started` 2).
#[cfg(feature = "a2a")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_resent_pending_task_runs_no_second_call_and_its_cancel_stays() {
    let (g, p, cert_dir) = pair_on_own_runtimes(Opts { mint: true, more_doors: true, ..Opts::default() }).await;
    let _bound = bound(&g, NOT_THIS_TESTS_BOUND_MS); // §9 O17: the bound is not this test's subject
    assert!(until(|| crate::store::scan_kv_prefix(&g.ctx().kv_state, "cap/").iter().any(|(k, _)| k.contains("depot")), Duration::from_secs(20)).await);
    let g = Arc::new(g);
    let send = serde_json::json!({"id": "t-r", "skillId": "depot/dispatch", "message": {"role": "user", "parts": [{"type": "text", "text": "go"}]}});
    let (g2, s2) = (Arc::clone(&g), send.clone());
    let first = tokio::spawn(async move { a2a(&g2, "alice-secret", "tasks/send", s2).await });
    p.running(1).await;
    let again = a2a(&g, "alice-secret", "tasks/send", send.clone()).await;
    assert_eq!(again["result"]["id"], "t-r", "the re-send is answered the task: {again}");
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!((p.authority.running_count(), p.started.load(Ordering::SeqCst)), (1, 1), "no second call");
    let v = a2a(&g, "alice-secret", "tasks/cancel", serde_json::json!({"id": "t-r"})).await;
    assert_eq!(v["result"]["status"]["state"], "canceled", "{v}");
    let _ = tokio::time::timeout(Duration::from_secs(10), first).await.expect("the send is answered");
    p.running(0).await;
    let v = a2a(&g, "alice-secret", "tasks/get", serde_json::json!({"id": "t-r"})).await;
    assert_eq!(v["result"]["status"]["state"], "canceled", "the cancelled task stays cancelled (ER26: its record reads so): {v}");
    g.a.shutdown().await;
    p.a.shutdown().await;
    let _ = std::fs::remove_dir_all(&cert_dir);
}

// ── Engineering review ER26: one reading of a cancelled A2A task (R9-01's remainder, R9-02) ────────────────────

/// An SSE response read one event at a time: each event's `data` as JSON; a keep-alive comment is skipped.
#[cfg(feature = "a2a")]
struct Sse {
    resp: reqwest::Response,
    buf:  String,
}

#[cfg(feature = "a2a")]
impl Sse {
    async fn open(n: &super::call_mint_tests::N, token: &str, method: &str, params: serde_json::Value) -> Self {
        let body = serde_json::json!({"jsonrpc": "2.0", "id": 9, "method": method, "params": params});
        let resp = reqwest::Client::new().post(format!("http://127.0.0.1:{}/a2a", n.http_port)).bearer_auth(token).json(&body).send().await.expect("the gateway answers");
        assert_eq!(resp.status(), 200);
        Sse { resp, buf: String::new() }
    }

    /// The next event, or `None` once the stream has ended; bounded, so a stream that stalls fails the test.
    async fn next(&mut self) -> Option<serde_json::Value> {
        loop {
            if let Some(at) = self.buf.find("\n\n") {
                let event: String = self.buf.drain(..at + 2).collect();
                let data: String = event.lines().filter_map(|l| l.strip_prefix("data:")).map(str::trim_start).collect();
                if data.is_empty() {
                    continue;
                }
                return Some(serde_json::from_str(&data).expect("an event's data is JSON"));
            }
            match tokio::time::timeout(Duration::from_secs(20), self.resp.chunk()).await.expect("the stream moves") {
                Ok(Some(chunk)) => self.buf.push_str(&String::from_utf8_lossy(&chunk)),
                _ => return None,
            }
        }
    }
}

/// A 0.3 event's state: a `Task`'s or a status update's `status.state`; `None` for an artifact update.
#[cfg(feature = "a2a")]
fn state_of(event: &serde_json::Value) -> Option<String> {
    event["result"]["status"]["state"].as_str().map(str::to_string)
}

/// **ER26 (R9-01's remainder): a unary send whose task is cancelled while its skill runs is answered `canceled`, as
/// its cancel and its poll are.** Alice's `tasks/send` runs the skill at the provider; her `tasks/cancel` answers
/// `canceled`; the skill stops, and the send — whose answer, the stop's own text, arrived during or after the cancel —
/// is answered the cancelled task, not `completed`; `tasks/get` reads `canceled`. Seen failing first on main
/// (1d718dcc): the send answered `completed` with the artifact "stopped: authority lapsed" (`a2a.rs`'s
/// `reservation.complete(..); Ok(task)`), and `tasks/get` `-32001`.
#[cfg(feature = "a2a")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_cancelled_unary_send_is_answered_canceled_as_its_cancel_and_its_poll_are() {
    let (g, p, cert_dir) = pair_on_own_runtimes(Opts { mint: true, more_doors: true, ..Opts::default() }).await;
    let _bound = bound(&g, NOT_THIS_TESTS_BOUND_MS); // §9 O17: the bound is not this test's subject
    assert!(until(|| crate::store::scan_kv_prefix(&g.ctx().kv_state, "cap/").iter().any(|(k, _)| k.contains("depot")), Duration::from_secs(20)).await, "the gateway sees the skill");
    let g = Arc::new(g);
    let g2 = Arc::clone(&g);
    let send = serde_json::json!({"id": "t-u", "skillId": "depot/dispatch", "message": {"role": "user", "parts": [{"type": "text", "text": "go"}]}});
    let answered = tokio::spawn(async move { a2a(&g2, "alice-secret", "tasks/send", send).await });
    p.running(1).await;
    let v = a2a(&g, "alice-secret", "tasks/cancel", serde_json::json!({"id": "t-u"})).await;
    assert_eq!(v["result"]["status"]["state"], "canceled", "{v}");
    let sent = tokio::time::timeout(Duration::from_secs(15), answered).await.expect("the send is answered").unwrap();
    p.running(0).await;
    assert_eq!(p.finished.load(Ordering::SeqCst), 0, "the skill stopped");
    assert_eq!(sent["result"]["status"]["state"], "canceled", "the send reads what its cancel answered: {sent}");
    assert!(sent["result"].get("artifacts").is_none(), "a cancelled task carries no result: {sent}");
    let v = a2a(&g, "alice-secret", "tasks/get", serde_json::json!({"id": "t-u"})).await;
    assert_eq!(v["result"]["status"]["state"], "canceled", "{v}");
    g.a.shutdown().await;
    p.a.shutdown().await;
    let _ = std::fs::remove_dir_all(&cert_dir);
}

/// **ER26 (R9-01's remainder): a stream whose task is cancelled ends `canceled`, never `completed`.** Alice's 0.3
/// `message/stream` runs the skill at the provider; her `tasks/cancel` answers `canceled`, and the stream's terminal
/// event is the status `canceled` (`final`), with no artifact and no `completed` before or after it; `tasks/get`
/// reads `canceled`. Seen failing first on main (1d718dcc): the stream ended with the artifact "stopped: authority
/// lapsed" and `completed` (`a2a.rs`'s `Step::Completed` after `reservation.complete`).
#[cfg(feature = "a2a")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_cancelled_stream_ends_canceled_and_never_completed() {
    let (g, p, cert_dir) = pair_on_own_runtimes(Opts { mint: true, more_doors: true, ..Opts::default() }).await;
    let _bound = bound(&g, NOT_THIS_TESTS_BOUND_MS); // §9 O17: the bound is not this test's subject
    assert!(until(|| crate::store::scan_kv_prefix(&g.ctx().kv_state, "cap/").iter().any(|(k, _)| k.contains("depot")), Duration::from_secs(20)).await, "the gateway sees the skill");
    let message = serde_json::json!({"messageId": "m-1", "role": "user", "parts": [{"kind": "text", "text": "go"}]});
    let mut stream = Sse::open(&g, "alice-secret", "message/stream", serde_json::json!({"message": message, "metadata": {"skillId": "depot/dispatch"}})).await;
    let first = stream.next().await.expect("the submitted task");
    let task_id = first["result"]["id"].as_str().expect("the task's id").to_string();
    p.running(1).await;
    let v = a2a(&g, "alice-secret", "tasks/cancel", serde_json::json!({"id": task_id})).await;
    assert_eq!(v["result"]["status"]["state"], "canceled", "{v}");
    let mut events = vec![first];
    while let Some(e) = stream.next().await {
        events.push(e);
    }
    p.running(0).await;
    let last = events.last().unwrap();
    assert_eq!((state_of(last).as_deref(), last["result"]["final"].as_bool()), (Some("canceled"), Some(true)), "the terminal event: {events:?}");
    assert!(events.iter().all(|e| state_of(e).as_deref() != Some("completed") && e["result"]["kind"] != "artifact-update"), "no completion: {events:?}");
    let v = a2a(&g, "alice-secret", "tasks/get", serde_json::json!({"id": task_id})).await;
    assert_eq!(v["result"]["status"]["state"], "canceled", "{v}");
    g.a.shutdown().await;
    p.a.shutdown().await;
    let _ = std::fs::remove_dir_all(&cert_dir);
}

/// **ER26 (R9-02): what a stream says, a poll reads.** Alice's 0.3 `message/stream` runs the skill at the provider;
/// once the stream has said `working`, `tasks/get` reads `working` — the record is moved before the event is sent.
/// Then the task is cancelled, so the skill stops. Seen failing first on main (1d718dcc): `tasks/get` read `submitted`
/// after the stream's `working`.
#[cfg(feature = "a2a")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_streams_working_is_what_a_poll_reads() {
    let (g, p, cert_dir) = pair_on_own_runtimes(Opts { mint: true, more_doors: true, ..Opts::default() }).await;
    let _bound = bound(&g, NOT_THIS_TESTS_BOUND_MS); // §9 O17: the bound is not this test's subject
    assert!(until(|| crate::store::scan_kv_prefix(&g.ctx().kv_state, "cap/").iter().any(|(k, _)| k.contains("depot")), Duration::from_secs(20)).await, "the gateway sees the skill");
    let message = serde_json::json!({"messageId": "m-2", "role": "user", "parts": [{"kind": "text", "text": "go"}]});
    let mut stream = Sse::open(&g, "alice-secret", "message/stream", serde_json::json!({"message": message, "metadata": {"skillId": "depot/dispatch"}})).await;
    let first = stream.next().await.expect("the submitted task");
    let task_id = first["result"]["id"].as_str().expect("the task's id").to_string();
    let working = stream.next().await.expect("the next event");
    assert_eq!(state_of(&working).as_deref(), Some("working"), "{working}");
    let v = a2a(&g, "alice-secret", "tasks/get", serde_json::json!({"id": task_id})).await;
    assert_eq!(v["result"]["status"]["state"], "working", "the poll reads what the stream said: {v}");
    p.running(1).await;
    let v = a2a(&g, "alice-secret", "tasks/cancel", serde_json::json!({"id": task_id})).await;
    assert_eq!(v["result"]["status"]["state"], "canceled", "{v}");
    while stream.next().await.is_some() {}
    p.running(0).await;
    g.a.shutdown().await;
    p.a.shutdown().await;
    let _ = std::fs::remove_dir_all(&cert_dir);
}

/// **ER26's round 1, item 1: a send whose task's first cancel was not recorded and whose second was reads the second.**
/// Alice's skill runs, and her send's answer is held before it parks (`HOLD_PARK`, round 2: so neither cancel can find
/// it parked, whenever the stop arrives). Her first `tasks/cancel`'s durable write is refused (`-32603`, kept); her
/// second is recorded (`canceled`). Then the send's answer — the stop the first forward caused — is let through: the
/// send, ending after both cancels, is answered what the record says, `canceled`, not the first cancel's `-32603`.
/// Seen failing first on f24de43d: the first cancel's `Undecided` was a `OnceLock` the second could not change, and the
/// send answered `-32603` "kept, cancel it again" while the record said `canceled`.
#[cfg(feature = "a2a")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_send_after_a_refused_then_a_recorded_cancel_reads_canceled() {
    let (g, p, cert_dir) = pair_on_own_runtimes(Opts { mint: true, more_doors: true, ..Opts::default() }).await;
    let _bound = bound(&g, NOT_THIS_TESTS_BOUND_MS); // §9 O17: the bound is not this test's subject
    assert!(until(|| crate::store::scan_kv_prefix(&g.ctx().kv_state, "cap/").iter().any(|(k, _)| k.contains("depot")), Duration::from_secs(20)).await, "the gateway sees the skill");
    let g = Arc::new(g);
    let g2 = Arc::clone(&g);
    let send = serde_json::json!({"id": "t-rr", "skillId": "depot/dispatch", "message": {"role": "user", "parts": [{"type": "text", "text": "go"}]}});
    let answered = tokio::spawn(async move { a2a(&g2, "alice-secret", "tasks/send", send).await });
    p.running(1).await;
    let node = g.a.node_id().to_string();
    let park = Arc::new(tokio::sync::Semaphore::new(0));
    call_cancel::test_hooks::HOLD_PARK.pin().insert("t-rr".to_string(), Arc::clone(&park));
    call_issuer::test_hooks::REFUSE_REVOKE_WRITES.pin().insert(node.clone(), Arc::new(std::sync::atomic::AtomicUsize::new(1)));
    let v = a2a(&g, "alice-secret", "tasks/cancel", serde_json::json!({"id": "t-rr"})).await;
    assert_eq!(v["error"]["code"], -32603, "the first cancel is not recorded: {v}");
    let v = a2a(&g, "alice-secret", "tasks/cancel", serde_json::json!({"id": "t-rr"})).await;
    assert_eq!(v["result"]["status"]["state"], "canceled", "the second is: {v}");
    call_issuer::test_hooks::REFUSE_REVOKE_WRITES.pin().remove(&node);
    p.running(0).await;
    assert!(until(|| call_cancel::test_hooks::AT_PARK_GATE.pin().contains("t-rr"), Duration::from_secs(10)).await, "the stop's answer reached the send");
    park.add_permits(1);
    let sent = tokio::time::timeout(Duration::from_secs(15), answered).await.expect("the send is answered").unwrap();
    call_cancel::test_hooks::HOLD_PARK.pin().remove("t-rr");
    assert_eq!(sent["result"]["status"]["state"], "canceled", "the send reads the record the second cancel wrote: {sent}");
    let v = a2a(&g, "alice-secret", "tasks/get", serde_json::json!({"id": "t-rr"})).await;
    assert_eq!(v["result"]["status"]["state"], "canceled", "{v}");
    g.a.shutdown().await;
    p.a.shutdown().await;
    let _ = std::fs::remove_dir_all(&cert_dir);
}

// ER26's round 1, item 2 (two concurrent cancels answer what the record says) is, since §9 O17, one write joined:
// `a_repeat_cancel_while_the_write_is_held_starts_no_second_write` below.

/// **ER26's round 2: a later cancel reads its own forward's answer, not an earlier forward's.** The lost-answer case:
/// the first cancel's forward stops the skill but its answer is lost, so that cancel answers unknown (delivery-unknown since #1028's review, M1; `-32603` before) and the
/// task is kept. The answer path recovers; Alice cancels again: her cancel forwards again, the provider answers from its
/// stop record (`stopped`), and the cancel records `canceled` — which `tasks/get` reads. Seen failing first on 9c8c302a:
/// the forward's answer was a `OnceLock` holding the first forward's `DeliveryUnknown`, so every later cancel answered
/// `-32603` "cancel it again" until the task's TTL, though its own forward had been answered.
#[cfg(feature = "a2a")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_second_cancel_after_a_lost_forward_answer_reads_its_own_forward() {
    let (g, p, cert_dir) = pair_on_own_runtimes(Opts { mint: true, no_journal: true, more_doors: true, ..Opts::default() }).await;
    assert!(until(|| crate::store::scan_kv_prefix(&g.ctx().kv_state, "cap/").iter().any(|(k, _)| k.contains("depot")), Duration::from_secs(20)).await, "the gateway sees the skill");
    let g = Arc::new(g);
    let _bound = bound(&g, NOT_THIS_TESTS_BOUND_MS); // §9 O17: the bound is not this test's subject
    let g2 = Arc::clone(&g);
    let send = serde_json::json!({"id": "t-again", "skillId": "depot/dispatch", "message": {"role": "user", "parts": [{"type": "text", "text": "go"}]}});
    let answered = tokio::spawn(async move { a2a(&g2, "alice-secret", "tasks/send", send).await });
    p.running(1).await;
    let node = g.a.node_id().to_string();
    let held = call_issuer::test_hooks::hold_revoke_writes(g.a.node_id());
    call_cancel::test_hooks::LOSE_FORWARD_ANSWER.pin().insert(node.clone(), ());
    let g2 = Arc::clone(&g);
    let cancel = tokio::spawn(async move { a2a(&g2, "alice-secret", "tasks/cancel", serde_json::json!({"id": "t-again"})).await });
    assert!(until(|| held.reached() == 1, Duration::from_secs(10)).await, "the cancel reached its durable write");
    p.running(0).await;
    assert!(until(|| stat(&g, "receipts", "delivery_unknown") >= 1, Duration::from_secs(10)).await, "the forward's answer was lost");
    held.release(1);
    let v = tokio::time::timeout(Duration::from_secs(15), cancel).await.expect("the cancel is answered").unwrap();
    assert_delivery_unknown(&v); // outcome unknown (#1028's review, M1)
    let _ = tokio::time::timeout(Duration::from_secs(10), answered).await.expect("the send is answered");
    call_cancel::test_hooks::LOSE_FORWARD_ANSWER.pin().remove(&node);
    drop(held);
    let v = tokio::time::timeout(Duration::from_secs(15), a2a(&g, "alice-secret", "tasks/cancel", serde_json::json!({"id": "t-again"}))).await.expect("the second cancel is answered");
    assert_eq!(v["result"]["status"]["state"], "canceled", "the second cancel reads its own forward's answer: {v}");
    let v = a2a(&g, "alice-secret", "tasks/get", serde_json::json!({"id": "t-again"})).await;
    assert_eq!(v["result"]["status"]["state"], "canceled", "{v}");
    g.a.shutdown().await;
    p.a.shutdown().await;
    let _ = std::fs::remove_dir_all(&cert_dir);
}

/// **ER26's round 3: a cancel after the provider has answered decisively sends no forward again.** Alice's skill
/// runs; her first cancel's durable write is held until the stop its forward caused has parked the send's answer, then
/// refused: the provider answered `stopped`, the task is kept (`-32603`). Her second cancel records the revocation and
/// reads the held `stopped` — `canceled` — without forwarding again: the gateway's forward attempts do not move. Seen
/// failing first on a24e1504: the second cancel sent a forward (attempts + 1).
#[cfg(feature = "a2a")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_cancel_after_a_decisive_forward_answer_sends_no_forward() {
    let (g, p, cert_dir) = pair_on_own_runtimes(Opts { mint: true, no_journal: true, more_doors: true, ..Opts::default() }).await;
    assert!(until(|| crate::store::scan_kv_prefix(&g.ctx().kv_state, "cap/").iter().any(|(k, _)| k.contains("depot")), Duration::from_secs(20)).await, "the gateway sees the skill");
    let g = Arc::new(g);
    let _bound = bound(&g, NOT_THIS_TESTS_BOUND_MS); // §9 O17: the bound is not this test's subject
    let g2 = Arc::clone(&g);
    let id = "t-decided";
    let send = serde_json::json!({"id": id, "skillId": "depot/dispatch", "message": {"role": "user", "parts": [{"type": "text", "text": "go"}]}});
    let answered = tokio::spawn(async move { a2a(&g2, "alice-secret", "tasks/send", send).await });
    p.running(1).await;
    let node = g.a.node_id().to_string();
    let held = call_issuer::test_hooks::hold_revoke_writes(g.a.node_id());
    call_issuer::test_hooks::REFUSE_REVOKE_WRITES.pin().insert(node.clone(), Arc::new(std::sync::atomic::AtomicUsize::new(1)));
    let g2 = Arc::clone(&g);
    let cancel = tokio::spawn(async move { a2a(&g2, "alice-secret", "tasks/cancel", serde_json::json!({"id": "t-decided"})).await });
    assert!(until(|| held.reached() == 1, Duration::from_secs(10)).await, "the cancel reached its durable write");
    assert!(until(|| call_cancel::test_hooks::PARKED_TASKS.pin().contains(id), Duration::from_secs(10)).await, "the stop's answer is parked");
    assert!(until(|| stat(&g, "receipts", "stopped") >= 1, Duration::from_secs(10)).await, "the provider answered stopped");
    drop(held);
    let v = tokio::time::timeout(Duration::from_secs(15), cancel).await.expect("the first cancel is answered").unwrap();
    call_issuer::test_hooks::REFUSE_REVOKE_WRITES.pin().remove(&node);
    assert_eq!(v["error"]["code"], -32603, "not recorded, kept: {v}");
    let _ = tokio::time::timeout(Duration::from_secs(10), answered).await.expect("the send is answered");
    let attempts = forwards(&g)["attempts"].as_u64();
    let v = tokio::time::timeout(Duration::from_secs(15), a2a(&g, "alice-secret", "tasks/cancel", serde_json::json!({"id": id}))).await.expect("the second cancel is answered");
    assert_eq!(v["result"]["status"]["state"], "canceled", "the held stopped answer, recorded: {v}");
    assert_eq!(forwards(&g)["attempts"].as_u64(), attempts, "no forward sent again: {}", forwards(&g));
    g.a.shutdown().await;
    p.a.shutdown().await;
    let _ = std::fs::remove_dir_all(&cert_dir);
}

/// **L5 (#799's confirm round): the `/mcp` table's eviction removes only the stale entry it scanned.** The table is
/// full of entries past `call_mandate_ttl_secs`; between the eviction's scan and its removals, key 0's old call ends
/// and a fresh call registers at key 0. The eviction must leave the fresh entry, so its cancel still finds it. Seen
/// failing first with the removal by key alone (`remove`): the fresh call lost its handle.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_mcp_tables_eviction_leaves_a_fresh_call_registered_at_a_stale_key() {
    let n = node(Opts { ttl_secs: Some(1), ..Opts::default() }).await;
    let key = |i: usize| ("token:gw/alice".to_string(), String::new(), i.to_string());
    let mut held = Vec::with_capacity(MAX_MCP_CANCEL_ENTRIES);
    for i in 0..MAX_MCP_CANCEL_ENTRIES {
        held.push(call_cancel::register_mcp_call(n.ctx(), key(i)).expect("room"));
    }
    tokio::time::sleep(Duration::from_millis(1_200)).await;
    let old = held.swap_remove(0);
    let fresh: Arc<std::sync::Mutex<Option<call_cancel::McpRegistration>>> = Arc::default();
    let (ctx, slot) = (Arc::clone(n.ctx()), Arc::clone(&fresh));
    call_cancel::test_hooks::AFTER_EVICT_SCAN.lock().unwrap().push((
        n.a.node_id().to_string(),
        Box::new(move || {
            drop(old);
            *slot.lock().unwrap() = Some(call_cancel::register_mcp_call(&ctx, key(0)).expect("the old call's place"));
        }),
    ));
    let _trigger = call_cancel::register_mcp_call(n.ctx(), key(MAX_MCP_CANCEL_ENTRIES)).expect("room after eviction");
    let fresh_sink = fresh.lock().unwrap().as_ref().expect("the hook ran").sink();
    let held_sink = call_cancel::test_hooks::mcp_sink(n.ctx(), &key(0)).expect("the fresh call is still registered");
    assert!(Arc::ptr_eq(&held_sink, &fresh_sink), "the table holds the fresh call's handle");
    std::mem::forget(held);
    n.a.shutdown().await;
}

// ── §9 O10: the cancel is forwarded at once; only the caller's acknowledgement waits for the disk ───────────────

/// What a burst ahead of a cancel is made of.
#[derive(Clone, Copy, Debug)]
enum Burst {
    /// Concurrent mints (`call_issuer::record`): two records each, gossiped to the provider ahead of a cancel.
    Mints,
}

/// How [`queue_burst`] spawns its units and waits for them to begin.
#[derive(Clone, Copy, Debug)]
enum Begin {
    /// The burst ahead of a cancel (#868): spawned [`BURST_CHUNK`] at a time, with at most `window` spawned and not yet
    /// begun, until all `n` are spawned and begun or `by` passes, whichever comes first — and then at least `floor`
    /// begun, or the round fails naming the starvation. The units not spawned by `by` are never spawned: spawned after
    /// the cancel they starved its path (the lane's TLS connect reached 1.9 s, #931's review), and spawned before it
    /// but not begun they sat ahead of its task in the runtime's queue.
    AllOrBy { by: std::time::Instant, floor: usize, window: usize, round: usize },
}

/// How many mints [`Begin::AllOrBy`] spawns before it waits for them to begin.
const BURST_CHUNK: usize = 256;

/// Of the bursts of this process: the mints whose record was not on disk within the journal's bound, and the longest any waited.
static LATE_MINTS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static SLOWEST_MINT_MS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// One unit of `burst`, spawned; counted in `begun` as its records are about to be written.
fn spawn_unit(g: &Arc<super::call_mint_tests::N>, target: &NodeId, burst: Burst, begun: &Arc<std::sync::atomic::AtomicUsize>) -> tokio::task::JoinHandle<()> {
    match burst {
        Burst::Mints => {
            let (g, target, begun) = (Arc::clone(g), target.clone(), Arc::clone(begun));
            tokio::spawn(async move {
                let payload = serde_json::json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": "quick", "arguments": {"aisle": 4}}}).to_string();
                let (_, minted) = super::gateway_caller::frame_minting(g.ctx(), &target, &g.gateway(), &[], MCP, Bytes::from(payload), None, None, None, None, g.now());
                begun.fetch_add(1, Ordering::SeqCst);
                let asked = std::time::Instant::now();
                match call_issuer::record(g.ctx(), minted.expect("minted")).await {
                    Ok(()) => {}
                    // The disk of a machine that is this busy may not have its record within the journal's bound: that call would be refused at its door. The subject here is the
                    // cancel behind the burst.
                    Err(mycelium_core::receipt::ReceiptError::DurabilityNotEstablished { .. }) => { LATE_MINTS.fetch_add(1, Ordering::SeqCst); }
                    Err(e) => panic!("a mint of the burst: {e}"),
                }
                SLOWEST_MINT_MS.fetch_max(asked.elapsed().as_millis() as u64, Ordering::SeqCst);
            })
        }
    }
}

/// Begin units of `burst` at `g`, ahead of whatever is asked next, as `begin` says: the units' tasks, still
/// writing; how many had begun when it returned; and how many of the `n` it did not spawn.
async fn queue_burst(g: &Arc<super::call_mint_tests::N>, target: &NodeId, burst: Burst, n: usize, begin: Begin) -> (Vec<tokio::task::JoinHandle<()>>, usize, usize) {
    let begun = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    match begin {
        Begin::AllOrBy { by, floor, window, round } => {
            let started = std::time::Instant::now();
            let mut tasks = Vec::with_capacity(n);
            loop {
                let left = by.saturating_duration_since(std::time::Instant::now());
                if left.is_zero() {
                    break;
                }
                if tasks.len() == n {
                    let _ = until(|| begun.load(Ordering::SeqCst) == n, left).await;
                    break;
                }
                // Room in the window: spawn the next chunk; else wait for room (or `by`).
                let spawned = tasks.len();
                if spawned - begun.load(Ordering::SeqCst).min(spawned) + BURST_CHUNK <= window.max(BURST_CHUNK) {
                    let k = BURST_CHUNK.min(n - spawned);
                    tasks.extend((0..k).map(|_| spawn_unit(g, target, burst, &begun)));
                } else {
                    let _ = until(|| spawned - begun.load(Ordering::SeqCst).min(spawned) + BURST_CHUNK <= window.max(BURST_CHUNK), left).await;
                }
            }
            let b = begun.load(Ordering::SeqCst);
            assert!(
                b >= floor,
                "round {round}: the machine is too starved for this test to show bound 1 (#868) — {b} of {n} mints had begun \
                 {:?} into queuing the burst, fewer than the {floor} that make a flood, before half the `slow` tool's run had gone",
                started.elapsed(),
            );
            let unspawned = n - tasks.len();
            (tasks, b, unspawned)
        }
    }
}

/// **The provider's stop arrives inside bound 1 behind the gateway's own flood, and does not wait for the disk.** A gateway and a
/// provider; a client's call runs at the provider; [`FLOOD`] mints are begun at the gateway, whose records it gossips; then `cancel_call`. Asserted, by
/// the order of events: the revocation's durable write is held at its gate (`hold_revoke_writes`), **the call stops at the provider while
/// it is held and the cancel unanswered**, inside *F* of the cancel, and the cancel is answered once the write is let go.
///
/// **No disk is in it.** The gateway has no `[persistence]`, so the mints' records are written in memory, and a disk that answers late
/// neither fails a mint nor thins the flood: with one, the mints were refused after 5 s on a slow CI disk. What a slow disk does to an
/// acknowledgement is the gate's part here, and `a_burst_of_calls_waits_for_a_place`'s (`call_journal_tests.rs`) for the mints' own entries.
///
/// The mints are queued only until half the `slow` tool's run less *F* has passed since the client's call; one not spawned by then is never
/// spawned, so nothing spawned after the cancel competes with its path for the runtime (mints spawned after it had starved
/// the lane's TLS connect to 1.9 s). They are spawned with a window of two chunks not yet begun.
///
/// **The order of the stop and the acknowledgement is not the promise** (#826's review). The acknowledgement waits for
/// the disk *and* the forward's answer. When the disk is the later of the two, the acknowledgement comes after the
/// stop by seconds; when the forward's answer is — a forward delayed behind the gateway's own gossip — the answer
/// releases the acknowledgement, and this test's poll of the provider can see the stop a few milliseconds after it
/// (#826's CI: the stop seen at 463.9 ms, the acknowledgement at 461.8 ms, the receipt `Stopped`). That is the poll's
/// race, not a broken promise: a `Stopped` receipt is the provider's answer, sent only after the work ended. So what
/// is asserted beside the held write is the receipt's rung — **when `cancel_call` returns `Stopped`, the provider's work has
/// stopped** — read inside the cancel's own task, not by a racing poll.
///
/// **Bound 1 is counted from the cancel** — `cancel_call`'s entry, read inside the task that calls it — **not from the
/// test's spawn of that task** (#868's family; main's runs 46795887362, 46951604858, 46968426836). The task waits for a
/// worker behind the burst's mint tasks before the gateway's cancel path runs at all; that wait is printed in every
/// round as its own figure (*the cancel's task first ran … after its spawn*) and not counted. Whether a gateway
/// saturated by its own work must answer for the wait before its cancel path runs is #868's open question.
/// `first_poll_delay` plants that wait (`bound_1_is_counted_from_the_cancel_not_from_a_late_first_poll_of_its_task`).
///
/// **`round_one`** (#864, #865, the maintainer's decisions of 2026-12-01): after the round that asserts, one more
/// round is **forced**, started behind that round's flood of the gateway's own gossip. It asserts only what #864 was
/// about: **the client's call registers at the provider, and no request was answered `not_sent`** — the call's request
/// was not lost behind the flood. Its bound 1 and receipt are printed, not asserted: on CI, after the marker wait below,
/// the gateway's data writer to the provider had no socket, the request went through the shard and the cancel-forward by
/// the shared path while the lane reconnected, and the stop came 3.56 s after the cancel (run 46659544068; why the
/// writer was unconnected is #867, not established).
///
/// **It starts once a marker the gateway writes after the previous flood has reached the
/// provider** (#865, option (a)). The marker is behind whatever was already in the gateway's writer queue to the
/// provider; it can pass frames still in a shard queue, so the wait can end early — weaker, but it never makes an
/// assertion pass falsely. The wait covers in-order latency behind the gateway's own gossip, which no promise bounds
/// (A1; on CI the provider applied about 125 `call/` records/s, #866, and the call's request, handed on, arrived after
/// the 20 s registration wait). It does not hide a drop: a request dropped on a full writer queue (#864's hop, fixed)
/// is the held-writer tests' (`src/request_room_tests.rs`, `call_not_sent_tests.rs`).
async fn the_stop_beats_the_acknowledgement_behind(burst: Burst, round_one: bool, first_poll_delay: Duration) {
    /// How many mints, and the fewest that make a flood.
    const FLOOD: usize = 10_000;
    const LEAST: usize = 1_000;
    let (g, p, cert_dir) = pair_on_own_runtimes(Opts { mint: true, no_journal: true, ..Opts::default() }).await;
    let g = Arc::new(g);
    let target = p.a.node_id().clone();
    let n = FLOOD;
    let seq_of = |term: &str| g.kv(&call_checkpoint_key(&g.gateway(), term)).and_then(|b| serde_json::from_slice::<SignedRevocationCheckpoint>(&b).ok()).map(|c| c.checkpoint.seq);
    // The gateway's disk is not done with a revocation before the test says so.
    let held = call_issuer::test_hooks::hold_revoke_writes(g.a.node_id());
    let call_records = |n: &super::call_mint_tests::N| crate::store::scan_kv_prefix(&n.ctx().kv_state, "call/").len();
    // The round that asserts, and after it, under `round_one`, the forced one.
    for round in 0..2 {
        let forced = round == 1;
        if forced {
            // #865: it starts once the previous round's flood has reached the provider — a marker the
            // gateway writes now is behind what its writer queue to the provider already holds (it can pass frames
            // still in a shard queue, so the wait can end early: weaker, never a false pass). This covers in-order latency behind
            // the gateway's own gossip, which no promise bounds (A1, `docs/design/gateway-own-flood.md`): on CI the
            // provider applied about 125 `call/` records/s and the call's request, handed on, arrived after the 20 s
            // below. A dropped request is not hidden by it: drops
            // are the held-writer tests' (`src/request_room_tests.rs`, `call_not_sent_tests.rs`). The marker's own
            // frame can be dropped on a full writer, so it is written again — when the gateway's outbound holds nothing
            // (the copy written before is then on the wire or lost), the provider still lacks it, and at least
            // `REWRITE` has passed since the last write: a few writes over the drain, not one per 10 ms poll (#865's
            // review, round 3). The 300 s bound matches the cancel's 300 s answer bound below; what sits ahead of the
            // marker is bounded by the writer's and shards' queue capacities and the TCP buffers, not by the burst `n`.
            const REWRITE: Duration = Duration::from_secs(3);
            let marker = format!("o13/after-round/{round}");
            let _ = g.a.kv().set(marker.clone(), b"m".to_vec());
            let written = std::cell::Cell::new(std::time::Instant::now());
            let reached = until(
                || {
                    if p.kv(&marker).is_some() {
                        return true;
                    }
                    if g.ctx().gossip_txs.unsent().get() == 0 && written.get().elapsed() >= REWRITE {
                        let _ = g.a.kv().set(marker.clone(), b"m".to_vec());
                        written.set(std::time::Instant::now());
                    }
                    false
                },
                Duration::from_secs(300),
            )
            .await;
            assert!(reached, "round {round}: the gateway's marker never reached the provider (its `call/` records: provider {}, gateway {})", call_records(&p), call_records(&g));
        }
        // #865/#867: the connection's state when the round's call is made, and again at a miss — whether the gateway's
        // data writer to the provider lost its socket before or after the call's request.
        let connection = |g: &super::call_mint_tests::N, p: &super::call_mint_tests::N| {
            let w = g.a.peer_writers.pin().get(&target).map(|e| (e.is_live(), e.connected.load(Ordering::Acquire), e.dropped.load(Ordering::Relaxed), e.tx.capacity()));
            let back = p.a.peer_writers.pin().get(g.a.node_id()).map(|e| (e.is_live(), e.connected.load(Ordering::Acquire)));
            let (gs, ps) = (g.a.system_stats(), p.a.system_stats());
            format!(
                "gateway's writer to the provider (live, connected, dropped in backoff, room) {w:?}, outbound_stalls {}, lane yielded {}, lanes open {}; \
                 provider: knows the gateway {}, its writer back (live, connected) {back:?}, inbound_frames_stalled {}, inbound_connections_timed_out {}",
                gs.outbound_stalls, gs.control_lane_yielded, gs.control_lanes_open,
                p.a.peers().contains(g.a.node_id()), ps.inbound_frames_stalled, ps.inbound_connections_timed_out,
            )
        };
        let at_call = connection(&g, &p);
        if round > 0 {
            eprintln!("round {round} at its call: {at_call}");
        }
        let g2 = Arc::clone(&g);
        // #868: the client's call starts two 30 s clocks — the `slow` tool's own run at the provider and `/mcp`'s dispatch
        // timeout at the gateway — and the cancel must come well inside both, or the round races them unseen.
        let called = std::time::Instant::now();
        let answered = tokio::spawn(async move { g2.client_call("slow").await });
        // #864/#865: on a miss, say which hop held the call. The bound is `N::running`'s.
        let mints_before = g.ctx().call_issuer.mints.load(Ordering::Relaxed);
        if !until(|| p.authority.running_count() == 1 || answered.is_finished(), Duration::from_secs(20)).await || p.authority.running_count() != 1 {
            let reply = if answered.is_finished() { answered.await.ok() } else { None };
            let waiting = mycelium_core::ops::TEST_REQUESTS_WAITING.pin().get(&target.to_string()).map_or(0, |c| c.load(Ordering::SeqCst));
            panic!(
                "round {round}: the client's call never registered at the provider (running_count {}); client answer {reply:?}; \
                 the gateway's mints {mints_before} -> {}, requests {} (counted once handed on; waiting for room now: {waiting}), \
                 outbound unsent {}; `call/` records: provider {}, gateway {}; at the call: {at_call}; now: {}",
                p.authority.running_count(), g.ctx().call_issuer.mints.load(Ordering::Relaxed), g.ctx().request_sends.to_json(),
                g.ctx().gossip_txs.unsent().get(), call_records(&p), call_records(&g), connection(&g, &p),
            );
        }
        // The client's call is the newest mint: the calibration's, and any earlier round's, came before it.
        let term = g.ctx().call_issuer.issued_terms().into_iter().max_by_key(|t| t[1..].parse::<u64>().unwrap_or(0)).expect("minted");
        // #868: the burst is spawned a chunk at a time until every mint has begun or `by` passes, whichever comes first.
        // On an oversubscribed machine beginning 10⁴ mints took 20–30 s, and a cancel asked that late raced the `slow`
        // tool's own end and `/mcp`'s dispatch timeout, both 30 s from the call. `by` is half the tool's run less *F*:
        // the cancel is then asked, and the stop is due inside bound 1, by half the run, leaving the other half for the
        // stop's answer to reach the client by the shared path, behind the flood (A1, unbounded; seconds on CI). The
        // mints not spawned by then are never spawned: nothing after the cancel may compete with its path for the
        // runtime.
        let by = called + Duration::from_secs(super::call_mint_tests::SLOW_TOOL_SECS) / 2 - Duration::from_millis(F_MS);
        // The forced round asks only whether the call registered behind the flood (#864): no floor.
        let floor = if forced { 0 } else { LEAST };
        let (tasks, begun, unspawned) = queue_burst(&g, &target, burst, n, Begin::AllOrBy { by, floor, window: 2 * BURST_CHUNK, round }).await;
        // Bound 1 is counted from the cancel: `cancel_call`'s entry, read inside the task that calls it. The task is
        // spawned on the runtime the burst's 10⁴ mint tasks fill, and its first poll can come late: probed locally at
        // 33–659 ms under load while the cancel path itself, to the provider's `WorkGuard` drop, took 4–364 ms; on CI's
        // runner, about 3× slower a mint, inferred (no probes ran there) late enough to fail bound 1 (main's runs
        // 46795887362, 46951604858, 46968426836). That wait is the caller's scheduling, before the gateway's cancel
        // path runs; it is printed on its own below, not counted in bound 1. Whether a gateway saturated by its own
        // work must answer for it is #868's question, kept open there.
        let spawned = std::time::Instant::now();
        let (g2, t2, at_provider) = (Arc::clone(&g), term.clone(), Arc::clone(&p.authority));
        let cancel = tokio::spawn(async move {
            // A planted delay before the cancel is asked: the shape of this task waiting for a worker behind the burst.
            if !first_poll_delay.is_zero() {
                tokio::time::sleep(first_poll_delay).await;
            }
            let asked = std::time::Instant::now();
            let r = g2.a.cancel_call(&t2).await;
            (r, asked, std::time::Instant::now(), at_provider.running_count())
        });
        // The gateway's record read in the same poll that sees the stop.
        let seq_at_stop = std::sync::atomic::AtomicU64::new(0);
        // B1's T1b: how far the burst had got to the provider when the stop was seen — its `call/` records there against
        // the gateway's. Reported: with the cancel on the control lane the stop does not wait for them.
        let records_at_stop = std::sync::atomic::AtomicUsize::new(0);
        let stop_seen = std::sync::OnceLock::new();
        let stopped = until(
            || {
                // The stop first, then the record: a first checkpoint read *after* the stop was seen proves the write
                // still pending when the call had already stopped.
                let done = p.authority.running_count() == 0;
                if done {
                    let _ = stop_seen.set(std::time::Instant::now());
                    seq_at_stop.store(seq_of(&term).unwrap_or(0), Ordering::SeqCst);
                    records_at_stop.store(call_records(&p), Ordering::SeqCst);
                }
                done
            },
            Duration::from_secs(120),
        )
        .await;
        let stop_seen = stop_seen.get().copied().unwrap_or_else(std::time::Instant::now);
        let seq_at_stop = seq_at_stop.load(Ordering::SeqCst);
        // The order: the call has stopped, the revocation is not on disk, and nobody has been told that it is.
        let unanswered_at_stop = !cancel.is_finished();
        assert!(until(|| held.reached() == round + 1, Duration::from_secs(30)).await, "the revocation reached its durable write");
        held.release(1);
        let answered_cancel = tokio::time::timeout(Duration::from_secs(300), cancel).await;
        // The cancel's own clock; a cancel that never answered falls back to the spawn, the earlier (stricter) instant.
        let asked = answered_cancel.as_ref().ok().and_then(|r| r.as_ref().ok()).map_or(spawned, |(_, asked, _, _)| *asked);
        let first_poll = asked.saturating_duration_since(spawned);
        // #868: from the client's call to the cancel actually asked, the first poll's wait included. Reported in every
        // round; read below only when the receipt or the client's answer shows the 30 s race.
        let call_to_cancel = asked.saturating_duration_since(called);
        let race = Duration::from_secs(super::call_mint_tests::SLOW_TOOL_SECS).min(super::http::mcp_dispatch_timeout(g.a.node_id()));
        let starved = |what: &str| -> String {
            format!(
                "round {round}: the machine was too starved for this test to show bound 1 (#868) — {what}: the cancel was asked {call_to_cancel:?} \
                 after the client's call ({begun} of {n} mints begun, the cancel's task first ran {first_poll:?} after its spawn), against the \
                 {race:?} after which the `slow` tool ends on its own and `/mcp` stops waiting"
            )
        };
        let stop_took = stop_seen.saturating_duration_since(asked);
        for t in tasks {
            t.await.expect("a mint of the burst ran");
        }
        eprintln!("round {round}: of {begun} mints {} had no record on disk within the journal's bound, the slowest took {} ms; of the waits over a second {} are not the disk's", LATE_MINTS.load(Ordering::SeqCst), SLOWEST_MINT_MS.load(Ordering::SeqCst),
            g.ctx().call_issuer.journal.journal().map_or(0, |j| j.waits_not_the_disk()));
        let gs = g.a.system_stats();
        let t1b = format!(
            "B1 T1b: at the stop the provider held {} `call/` records, the gateway {}; the gateway's lane: sent {}, full {}, connect {} ms, connect_failed {}, dropped {}; its requests (#864) {}",
            records_at_stop.load(Ordering::SeqCst), call_records(&g), gs.control_lane_sent, gs.control_lane_full,
            gs.control_lane_last_connect_ms, gs.control_lane_connect_failed, gs.control_lane_dropped, g.ctx().request_sends.to_json(),
        );
        if forced {
            // The forced round (#864/#865): registration after the flood is asserted above; nothing was answered
            // `not_sent`. Bound 1 and the receipt are recorded, not asserted — see the doc comment.
            let not_sent = g.ctx().request_sends.not_sent.load(Ordering::Relaxed);
            eprintln!(
                "§9 O10, round {round} (forced, #864; informational, not asserted) behind {n} {burst:?}, {begun} begun before the cancel, {unspawned} never spawned (asked {call_to_cancel:?} after the client's call): the call registered after round 0's flood; the provider's stop seen {stop_took:?} after the cancel (stopped {stopped}; F = {F_MS} ms; the cancel's task first ran {first_poll:?} after its spawn), the gateway's record then at sequence {seq_at_stop}; the cancel {:?}; forwards {}",
                answered_cancel.as_ref().map(|r| r.as_ref().map(|(receipt, _, acked, _)| (receipt, acked.saturating_duration_since(asked)))),
                g.ctx().call_issuer.cancel_forwards.to_json()
            );
            eprintln!("{t1b}");
            assert_eq!(not_sent, 0, "a request of the gateway's was answered not_sent behind the flood");
            g.a.shutdown().await;
            p.a.shutdown().await;
            let _ = std::fs::remove_dir_all(&cert_dir);
            return;
        }
        let (receipt, _, acked, running_at_ack) = answered_cancel.expect("the cancel is answered").unwrap();
        let ack_took = acked.saturating_duration_since(asked);
        eprintln!(
            "§9 O10, round {round} behind {n} {burst:?}, {begun} begun before the cancel, {unspawned} never spawned (the cancel asked {call_to_cancel:?} after the client's call): the provider's stop seen {stop_took:?} after the cancel (whose task first ran {first_poll:?} after its spawn, not counted), the gateway's record then at sequence {seq_at_stop}; the cancel acknowledged {ack_took:?} after it; receipt {receipt:?}; forwards {}",
            g.ctx().call_issuer.cancel_forwards.to_json()
        );
        eprintln!("{t1b}");
        assert!(stopped, "the call stopped at the provider while the gateway's disk was not done with the revocation");
        assert!(unanswered_at_stop, "cancel_call answered before its revocation was on disk");
        assert!(
            stop_took < Duration::from_millis(F_MS),
            "the provider's stop came {stop_took:?} after `cancel_call` began, outside bound 1 (F = {F_MS} ms), behind {n} {burst:?} (the cancel's task first ran {first_poll:?} after its spawn, not counted; acknowledged {ack_took:?} after it began)"
        );
        let receipt = receipt.expect("the revocation is on disk");
        // #868, after the fact: a call that ended on its own before the cancel reached it is the 30 s race, not a broken
        // promise. Not for the bound-1 plant, whose planted wait is its subject.
        if first_poll_delay.is_zero() && receipt.class == CancelClass::NotRunning && call_to_cancel + Duration::from_millis(F_MS) >= race {
            panic!("{}", starved("the receipt is NotRunning"));
        }
        // The receipt names its rung: a `Stopped` answer is given only once the work has ended.
        if receipt.class == CancelClass::Stopped {
            assert_eq!(running_at_ack, 0, "cancel_call answered Stopped ({ack_took:?}) while the provider still ran the call");
        }
        // The provider answers `stopped`; behind the mints' gossip the answer can reach the gateway's caller too late for
        // the forward's 5 s — its frame travels the connection in order behind that flood (§9 O13's family; the gateway's
        // reader does not wait on the WAL for it, under any mode since §9 O11's PR 2) — and is then `DeliveryUnknown`:
        // never a negative.
        assert!(matches!(receipt.class, CancelClass::Stopped | CancelClass::DeliveryUnknown), "the provider's stop, or no answer in time: {receipt:?}");
        assert_eq!(seq_of(&term), Some(2), "acknowledged with the revoking checkpoint in the gateway's own record");
        // The client's answer: 10 s more, after the cancel was acknowledged and the burst drained. A wait that lapses is
        // classified as a `/mcp` timeout would be (#868, CI job 146290588941, where this wait lapsed unclassified).
        let reply = match tokio::time::timeout(Duration::from_secs(10), answered).await {
            Ok(reply) => reply.unwrap(),
            Err(_) if first_poll_delay.is_zero() => {
                let since_call = called.elapsed();
                if call_to_cancel + Duration::from_millis(F_MS) >= race {
                    panic!("{}", starved(&format!("the client was not answered {since_call:?} after its call")));
                }
                panic!(
                    "round {round}: the client was not answered {since_call:?} after its call, although the cancel was asked {call_to_cancel:?} \
                     after it, well inside the {race:?} race, and the provider's stop was seen {stop_took:?} after the cancel: the stop's \
                     answer to the client was lost or held behind the gateway's flood (#868, CI job 146290588941)"
                );
            }
            Err(_) => panic!("the client is answered"),
        };
        if first_poll_delay.is_zero() && reply.to_string().contains("tool invocation timed out") {
            if call_to_cancel + Duration::from_millis(F_MS) >= race {
                panic!("{}", starved(&format!("`/mcp` timed the client out: {reply}")));
            }
            // Asked well inside the race, and still no answer for `/mcp`: the stop's reply to the client was lost or held
            // behind the flood — #868's own product failure (CI job 146290588941), not this machine's starvation.
            panic!(
                "round {round}: `/mcp` timed the client out although the cancel was asked {call_to_cancel:?} after the call, well inside \
                 the {race:?} race, and the provider's stop was seen {stop_took:?} after it: the stop's answer to the client was lost or \
                 held behind the gateway's flood (#868, CI job 146290588941): {reply}"
            );
        }
        assert!(reply.to_string().contains("cancelled"), "{reply}");
        assert_eq!(p.finished.load(Ordering::SeqCst), 0, "the tool never finished");
        if !round_one {
            break;
        }
    }
    g.a.shutdown().await;
    p.a.shutdown().await;
    let _ = std::fs::remove_dir_all(&cert_dir);
}

/// **§9 O10: the forward does not wait for the gateway's own durable write, under `mode`, whatever the disk does.** A
/// gateway with `[persistence]` under `mode` and a provider; a client's call runs at the provider; the gateway's revoke
/// write is **held at a gate** (`hold_revoke_writes`, before `finish_revoke`'s required-sync write) — the gateway's
/// disk not yet done with the revocation, deterministically. Asserted: the call stops at the provider inside *F*
/// (bound 1) **while `cancel_call` has not answered** and the gateway's KV still holds the first checkpoint; released,
/// the cancel is answered once the revocation is on disk, and the record is the revoking checkpoint.
///
/// These tests used to hold the disk with a burst sized to about 3·*F* of syncs: WAL-only appends under `flush`,
/// concurrent mints under the default mode. Since the WAL's writer commits what is queued under one sync (§9 O11,
/// #824) a burst drains in one or a few syncs: the `flush` burst no longer held the acknowledgement (#824's CI,
/// 2026-11-21), and the mints' calibration, at about 0.4 ms a mint, queued 10⁴ to 4·10⁴ of them — a test of the
/// forward behind the gateway's own gossip flood (§9 O13, B1's T1b on the control lane, #838: kept as the mints test
/// below), not behind its disk (#824's review, S1). The gate holds the disk without depending on it. Seen failing first, both modes, with the old order planted (`finish_revoke` awaited before the forward is
/// spawned in `call_cancel::cancel`): the call ran on at the provider until the gate was released.
async fn the_stop_beats_the_acknowledgement_while_the_revoke_write_is_held(mode: crate::config::SyncMode) {
    let (g, p, cert_dir) = pair_on_own_runtimes(Opts { mint: true, persist: true, wal: Some((mode, 1_000_000)), ..Opts::default() }).await;
    let g = Arc::new(g);
    let checkpoint_seq = |term: &str| serde_json::from_slice::<SignedRevocationCheckpoint>(&g.kv(&call_checkpoint_key(&g.gateway(), term)).unwrap()).unwrap().checkpoint.seq;
    let g2 = Arc::clone(&g);
    let answered = tokio::spawn(async move { g2.client_call("slow").await });
    p.running(1).await;
    p.began(1).await;
    let term = g.ctx().call_issuer.issued_terms().pop().expect("minted");
    let held = call_issuer::test_hooks::hold_revoke_writes(g.a.node_id());
    // Counted from before the spawn, which includes the task's first poll: no burst fills this runtime, so that wait is
    // small here (the mints test counts from `cancel_call`'s entry, where a burst does).
    let asked = std::time::Instant::now();
    let (g2, t2) = (Arc::clone(&g), term.clone());
    let cancel = tokio::spawn(async move { g2.a.cancel_call(&t2).await });
    assert!(until(|| held.reached() == 1, Duration::from_secs(10)).await, "the revoke reached its durable write");
    let stopped = until(|| p.authority.running_count() == 0, Duration::from_millis(F_MS)).await;
    let stop_took = asked.elapsed();
    assert!(stopped, "the call did not stop at the provider inside bound 1 (F = {F_MS} ms) while the gateway's revoke write was held: the forward waited for the gateway's own sync");
    assert!(!cancel.is_finished(), "cancel_call answered before its revocation was on disk");
    assert_eq!(call_issuer::test_hooks::durable_around_a_late_reassertion(g.ctx(), &term), (Some((2, 1)), Some((2, 1))), "held as issued, not yet on disk, and a re-assertion is no durable write (the KV may hold the revoke before its sync, K1)");
    held.release(1);
    let receipt = tokio::time::timeout(Duration::from_secs(30), cancel).await.expect("answered once on disk").unwrap().expect("on disk");
    eprintln!("§9 O10, {mode:?}, the gateway's revoke write held: the provider's stop seen {stop_took:?} after the cancel; receipt {receipt:?}");
    // The provider's answer is not held by the gateway's disk: since §9 O11's PR 2 the gateway's connection reader under
    // `flush` queues each inbound record without awaiting its sync. The receipt may still be `DeliveryUnknown` if the
    // answer misses the forward's window on a loaded machine — never a negative.
    assert!(matches!(receipt.class, CancelClass::Stopped | CancelClass::DeliveryUnknown), "{receipt:?}");
    assert_eq!(checkpoint_seq(&term), 2, "the revoking checkpoint is the gateway's record once acknowledged");
    let reply = tokio::time::timeout(Duration::from_secs(10), answered).await.expect("the client is answered").unwrap();
    assert!(reply.to_string().contains("cancelled"), "{reply}");
    assert_eq!(p.finished.load(Ordering::SeqCst), 0, "the tool never finished");
    drop(held);
    g.a.shutdown().await;
    p.a.shutdown().await;
    let _ = std::fs::remove_dir_all(&cert_dir);
}

/// §9 O10 under `sync_mode = "flush"`, the gateway's revoke write held at its gate.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn under_flush_the_providers_stop_beats_the_acknowledgement_while_the_revoke_write_is_held() {
    the_stop_beats_the_acknowledgement_while_the_revoke_write_is_held(crate::config::SyncMode::Flush).await;
}

/// §9 O10 under the default `sync_mode` (`async`), the gateway's revoke write held at its gate: the revoke's write is a
/// required-sync write under any mode.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn under_the_default_mode_the_providers_stop_beats_the_acknowledgement_while_the_revoke_write_is_held() {
    the_stop_beats_the_acknowledgement_while_the_revoke_write_is_held(crate::config::SyncMode::default()).await;
}

/// §9 O10 behind concurrent mints: **§9 O13's test, B1's T1b.** The records of 10⁴ mints flood the gateway's own outbound queues, and the
/// cancel-forward keeps bound 1 behind that flood on the control lane (#838). That the forward does not wait for the disk is
/// the gated test above too, in both modes and without a flood. **#952**: the
/// lane opened with the cancel's own frame until then, so its TCP and mTLS connect, each await waiting behind the mints'
/// tasks, sat inside bound 1 — in every local round the stop came 6–117 ms after the lane's connect completed, and on CI
/// a 2 317 ms connect made a 2 467 ms stop (run 48509291704). The lane now opens with the call's dispatch
/// (`a_cancel_does_not_wait_for_its_lanes_connect`, in `call_cancel_lane_tests`).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn under_the_default_mode_the_providers_stop_beats_the_acknowledgement_behind_concurrent_mints() {
    the_stop_beats_the_acknowledgement_behind(Burst::Mints, true, Duration::ZERO).await;
}

/// **Bound 1 is counted from `cancel_call`'s entry, not from the test's spawn of the task that calls it.** The mints
/// test spawns its cancel on the runtime its own burst of 10⁴ mint tasks fills; on CI that task's first poll came late
/// enough to fail bound 1 with the product's own path well inside it (#868's family: main's runs 46795887362,
/// 46951604858, 46968426836). Here the task's first poll is delayed past *F* by a plant; the provider's stop must still
/// be inside *F* of the cancel. **It pins where the clock starts, not behaviour under load**: by the time the delayed
/// cancel runs, the burst has drained. Seen failing first with the clock started before the spawn, as main's test did.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn bound_1_is_counted_from_the_cancel_not_from_a_late_first_poll_of_its_task() {
    the_stop_beats_the_acknowledgement_behind(Burst::Mints, false, Duration::from_millis(F_MS + 500)).await;
}

/// **A cancel the disk refuses still stops the call, and the caller is told it is not durable** (§9 O10, the
/// maintainer's decision of 2026-11-20, reversing *"stands in this process only, and is not forwarded"*). A client's
/// call runs at the provider; the gateway's WAL is poisoned; `cancel_call` answers `NotDurable` — and the forward was
/// sent: the call stops at the provider, which answered `stopped` (counted, not returned), while the gateway's KV
/// still holds the first checkpoint (a required-sync write applies nothing it could not sync). Seen failing first on
/// main at 7e9486f7: nothing was forwarded, and the call ran on.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_cancel_the_disk_refuses_still_stops_the_call_and_cancel_call_says_not_durable() {
    let (g, p, cert_dir) = pair_on_own_runtimes(Opts { mint: true, persist: true, ..Opts::default() }).await;
    let g = Arc::new(g);
    let g2 = Arc::clone(&g);
    let answered = tokio::spawn(async move { g2.client_call("slow").await });
    p.running(1).await;
    p.began(1).await;
    let term = g.ctx().call_issuer.issued_terms().pop().expect("minted");
    // #1054: the mint's own checkpoint write woke the re-assertion; it is handled before the revoke, so a late drain
    // cannot write the revoking checkpoint to the KV (and by `append_try` to the WAL) before its sync (K1).
    assert!(until(|| call_issuer::test_hooks::reassertion_drained(g.ctx(), 1), Duration::from_secs(10)).await, "the mint's re-assertion wake was handled");
    g.ctx().call_issuer.journal.fail_for_test(&g.dir);
    let refused = g.a.cancel_call(&term).await;
    // #821's review, F2: the refusal carries what the provider answered, so the caller learns its call stopped.
    assert!(
        matches!(&refused, Err(call_cancel::CancelRefusal::NotDurableForwarded { class: CancelClass::Stopped, .. })),
        "the caller is told the cancel is not on disk, and that the provider stopped the call: {refused:?}"
    );
    let reply = tokio::time::timeout(Duration::from_secs(10), answered).await.expect("the call was stopped all the same").unwrap();
    assert!(reply.to_string().contains("cancelled"), "{reply}");
    p.running(0).await;
    assert_eq!(p.finished.load(Ordering::SeqCst), 0, "the tool never finished");
    assert_eq!(stat(&g, "receipts", "stopped"), 1, "the provider's answer is counted");
    let held = serde_json::from_slice::<SignedRevocationCheckpoint>(&g.kv(&call_checkpoint_key(&g.gateway(), &term)).unwrap()).unwrap();
    assert_eq!(held.checkpoint.seq, 1, "nothing applied to the gateway's KV: the revocation is in memory only");
    g.a.shutdown().await;
    p.a.shutdown().await;
    let _ = std::fs::remove_dir_all(&cert_dir);
}

/// A name of a process that the provider never had.
const GONE: u64 = 0xdead_0000_0000_0001;

/// A pair with a client's call running at the provider, and the gateway's belief about the provider's process: `GONE`, started at `since`.
async fn running_and_believed(since: u64) -> (Arc<super::call_mint_tests::N>, super::call_mint_tests::N, tokio::task::JoinHandle<serde_json::Value>, String, std::path::PathBuf) {
    let (g, p, cert_dir) = pair_on_own_runtimes(Opts { mint: true, persist: true, ..Opts::default() }).await;
    let g = Arc::new(g);
    let g2 = Arc::clone(&g);
    let answered = tokio::spawn(async move { g2.client_call("slow").await });
    p.running(1).await;
    p.began(1).await;
    let term = g.ctx().call_issuer.issued_terms().pop().expect("minted");
    g.ctx().names.answered(p.a.node_id(), GONE, since);
    (g, p, answered, term, cert_dir)
}

/// **A cancel that was signed for the provider's last process is signed again for the one that is there**, as soon as that says who it is; also where its clock was put right
/// meanwhile, so that it seems to have started before the last one. Seen failing first: the same bytes went out four times, each refused, and the receipt was `DeliveryUnknown` after five seconds while
/// the call ran on.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_cancel_signed_for_the_providers_last_process_is_signed_again_for_the_one_there() {
    for believed in [1, u64::MAX] {
        let (g, p, answered, term, cert_dir) = running_and_believed(believed).await;
        let asked = std::time::Instant::now();
        let receipt = g.a.cancel_call(&term).await.expect("on disk");
        let (took, f) = (asked.elapsed(), g.ctx().call_issuer.cancel_forwards.to_json());
        assert_eq!(receipt.class, CancelClass::Stopped, "{believed}: after {took:?}: {f}");
        assert!(took < Duration::from_millis(super::call_cancel::CANCEL_FORWARD_TIMEOUT_MS), "{took:?}");
        assert_eq!((&f["attempts"], &f["resigned"]), (&2.into(), &1.into()), "one that was refused, and one signed for the process there: {f}");
        let reply = tokio::time::timeout(Duration::from_secs(10), answered).await.expect("the call stopped").unwrap();
        assert!(reply.to_string().contains("cancelled"), "{reply}");
        g.a.shutdown().await;
        p.a.shutdown().await;
        let _ = std::fs::remove_dir_all(&cert_dir);
    }
}

/// **A call that only the provider's last process ran**: the one there now does not know it, and the cancel's answer says so.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_cancel_of_a_call_that_only_the_last_process_ran_is_answered_not_registered() {
    let (g, p, cert_dir) = pair_on_own_runtimes(Opts { mint: true, persist: true, ..Opts::default() }).await;
    let (_never_sent, term) = g.framed(&p.a.node_id().clone(), "quick").await;
    g.ctx().names.answered(p.a.node_id(), GONE, 1);
    let receipt = g.a.cancel_call(&term).await.expect("on disk");
    let f = g.ctx().call_issuer.cancel_forwards.to_json();
    g.a.shutdown().await;
    p.a.shutdown().await;
    let _ = std::fs::remove_dir_all(&cert_dir);
    assert_eq!((receipt.class, &f["attempts"]), (CancelClass::NotRegistered, &2.into()), "{f}");
}

/// **Nothing is signed anew for a name that another than the provider gives** under a call's own number: that changes neither the belief nor the forward.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_cancel_is_not_signed_anew_on_anothers_word() {
    let (g, p, answered, term, cert_dir) = running_and_believed(1).await;
    let pid = p.a.node_id().clone();
    // The provider is gone: the forward waits for its answer, and somebody else gives one.
    p.a.shutdown().await;
    g.ctx().names.answered(&pid, GONE, 1);
    let g2 = Arc::clone(&g);
    let t2 = term.clone();
    let again = tokio::spawn(async move { g2.a.cancel_call(&t2).await });
    assert!(until(|| !g.ctx().rpc_pending.lock().unwrap().is_empty(), Duration::from_secs(10)).await, "an attempt waits");
    let claim = g.ctx().reply_interceptor.as_ref().expect("the calls' answers are claimed");
    let (stranger, mut told) = (NodeId::new("127.0.0.1", 1).unwrap(), 0);
    while !again.is_finished() {
        let waiting: Vec<u64> = g.ctx().rpc_pending.lock().unwrap().keys().copied().collect();
        for nonce in waiting {
            let payload = [nonce.to_le_bytes(), u64::MAX.to_le_bytes()].concat();
            assert!(!claim(&crate::signal::Signal {
                kind: Arc::from(mycelium_core::process::PROCESS_IS), scope: crate::signal::SignalScope::Individual(g.a.node_id().clone()), payload: Bytes::from(payload),
                sender: stranger.clone(), nonce: 1, process: 0xbad, named: 0, straight: true,
            }), "not the word of the one it was sent to");
            told += 1;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(told > 0);
    assert_eq!(g.ctx().names.of(&pid), Some(GONE), "nobody else names its process");
    assert_eq!(g.ctx().call_issuer.cancel_forwards.to_json()["resigned"], 0);
    answered.abort();
    g.a.shutdown().await;
    let _ = std::fs::remove_dir_all(&cert_dir);
}

/// **A provider that restarts over and over gets no more attempts than a silent one**, each signed at most once.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_provider_that_restarts_over_and_over_gets_one_new_signature_an_answer() {
    let (g, p, answered, term, cert_dir) = running_and_believed(1).await;
    let (ctx, now) = (Arc::clone(p.ctx()), mycelium_core::sim_seam::wall_now_ms());
    // Another process every tenth of a millisecond, each started later than the last: whichever an attempt is signed for has gone when it arrives.
    let over = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let stop = Arc::clone(&over);
    let restarting = std::thread::spawn(move || {
        for n in 1u64.. {
            if stop.load(Ordering::SeqCst) { break; }
            ctx.names.draw(now + n);
            std::thread::sleep(Duration::from_micros(100));
        }
    });
    tokio::time::sleep(Duration::from_millis(50)).await;
    let asked = std::time::Instant::now();
    let receipt = g.a.cancel_call(&term).await.expect("on disk");
    let (took, f) = (asked.elapsed(), g.ctx().call_issuer.cancel_forwards.to_json());
    over.store(true, Ordering::SeqCst);
    restarting.join().unwrap();
    let of = |k: &str| f[k].as_u64().unwrap();
    println!("MEASURED restarting over and over: {:?} after {took:?}, {} attempts, {} new signatures", receipt.class, of("attempts"), of("resigned"));
    assert_eq!(receipt.class, CancelClass::DeliveryUnknown, "no process was there long enough: {f}");
    assert!(of("attempts") <= 5 && (1..of("attempts")).contains(&of("resigned")), "{f}");
    assert!(took < Duration::from_millis(super::call_cancel::CANCEL_FORWARD_TIMEOUT_MS + 1_000), "{took:?}");
    let _ = tokio::time::timeout(Duration::from_secs(60), answered).await;
    g.a.shutdown().await;
    p.a.shutdown().await;
    let _ = std::fs::remove_dir_all(&cert_dir);
}

/// §9 O10 at `/mcp`: a `notifications/cancelled` the disk refuses is answered `202` (a notification has no reply) and
/// the call stops at the provider all the same. Seen failing first on main at 7e9486f7: the call ran on.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_notifications_cancelled_the_disk_refuses_still_stops_the_call() {
    let (g, p, cert_dir) = pair_on_own_runtimes(Opts { mint: true, persist: true, ..Opts::default() }).await;
    let g = Arc::new(g);
    let g2 = Arc::clone(&g);
    let answered = tokio::spawn(async move {
        mcp(&g2, "alice-secret", serde_json::json!({"jsonrpc": "2.0", "id": 7, "method": "tools/call", "params": {"name": "slow", "arguments": {"aisle": 4}}})).await
    });
    p.running(1).await;
    g.ctx().call_issuer.journal.fail_for_test(&g.dir);
    let (status, _) = mcp(&g, "alice-secret", serde_json::json!({"jsonrpc": "2.0", "method": "notifications/cancelled", "params": {"requestId": 7, "reason": "user"}})).await;
    assert_eq!(status, 202);
    let (_, reply) = tokio::time::timeout(Duration::from_secs(10), answered).await.expect("the call was stopped all the same").unwrap();
    assert!(reply.contains("cancelled"), "{reply}");
    p.running(0).await;
    assert_eq!(p.finished.load(Ordering::SeqCst), 0);
    g.a.shutdown().await;
    p.a.shutdown().await;
    let _ = std::fs::remove_dir_all(&cert_dir);
}

/// §9 O10 at `/a2a`: a `tasks/cancel` the disk refuses is answered `-32603` and the task is kept (so it can be
/// cancelled again), and the skill is stopped at the provider all the same. Seen failing first on main at 7e9486f7:
/// the skill ran on.
#[cfg(feature = "a2a")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_tasks_cancel_the_disk_refuses_is_refused_keeps_the_task_and_still_stops_the_skill() {
    let (g, p, cert_dir) = pair_on_own_runtimes(Opts { mint: true, persist: true, more_doors: true, ..Opts::default() }).await;
    let _bound = bound(&g, NOT_THIS_TESTS_BOUND_MS); // §9 O17: the bound is not this test's subject
    assert!(until(|| crate::store::scan_kv_prefix(&g.ctx().kv_state, "cap/").iter().any(|(k, _)| k.contains("depot")), Duration::from_secs(20)).await, "the gateway sees the skill");
    let g = Arc::new(g);
    let g2 = Arc::clone(&g);
    let send = serde_json::json!({"id": "t-1", "skillId": "depot/dispatch", "message": {"role": "user", "parts": [{"type": "text", "text": "go"}]}});
    let answered = tokio::spawn(async move { a2a(&g2, "alice-secret", "tasks/send", send).await });
    let started = until(|| p.authority.running_count() == 1 || answered.is_finished(), Duration::from_secs(20)).await;
    assert!(started && p.authority.running_count() == 1, "the skill runs under its call: mandate");
    g.ctx().call_issuer.journal.fail_for_test(&g.dir);
    let v = a2a(&g, "alice-secret", "tasks/cancel", serde_json::json!({"id": "t-1"})).await;
    assert_eq!(v["error"]["code"], -32603, "not recorded, so not canceled here: {v}");
    p.running(0).await;
    assert_eq!(p.finished.load(Ordering::SeqCst), 0, "the skill was stopped all the same");
    let sent = tokio::time::timeout(Duration::from_secs(10), answered).await.expect("the send is answered").unwrap();
    // ER26: the send is told what the cancel was — not recorded, the task kept — and not `completed` with the stop's
    // text. Seen failing first on main (1d718dcc): `result.status.state` `completed`, "stopped: authority lapsed".
    assert_eq!(sent["error"]["code"], -32603, "the send reads the cancel's outcome, not a completion: {sent}");
    // Kept, and not as `completed`: the send's answer was the stop the cancel's forward caused.
    let v = a2a(&g, "alice-secret", "tasks/get", serde_json::json!({"id": "t-1"})).await;
    assert!(v.get("error").is_none() && v["result"]["status"]["state"] != "completed", "the task is kept for a second cancel: {v}");
    g.a.shutdown().await;
    p.a.shutdown().await;
    let _ = std::fs::remove_dir_all(&cert_dir);
}

/// **§9 O10 at every door: the forward goes out while the revocation's durable write is held, and the door answers
/// only once it returns.** The gateway's revoke writes are held at a gate (`hold_revoke_writes`) — the shape of a
/// WAL that has not got to the write yet, under any burst. Through `cancel_call`, `/mcp` `notifications/cancelled`
/// and (with `a2a`) `/a2a` `tasks/cancel` in turn: the call stops at the provider and its caller is answered
/// `cancelled` **while the cancel is unanswered** and the gateway's KV still holds the first checkpoint; released, the
/// cancel is answered and the record is the revoking checkpoint. Seen failing first with the old order planted back
/// (`finish_revoke` awaited before the forward is sent, in `cancel` and `cancel_at_door`): the call ran on until the
/// gate was released, *"running_count 1 (wanted 0)"*.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_forward_goes_out_while_the_durable_write_is_held_at_every_door() {
    let (g, p, cert_dir) = pair_on_own_runtimes(Opts { mint: true, no_journal: true, more_doors: cfg!(feature = "a2a"), ..Opts::default() }).await;
    let g = Arc::new(g);
    let _bound = bound(&g, NOT_THIS_TESTS_BOUND_MS); // §9 O17: the bound is not this test's subject
    let checkpoint_seq = |term: &str| serde_json::from_slice::<SignedRevocationCheckpoint>(&g.kv(&call_checkpoint_key(&g.gateway(), term)).unwrap()).unwrap().checkpoint.seq;

    // `cancel_call`.
    let g2 = Arc::clone(&g);
    let answered = tokio::spawn(async move { g2.client_call("slow").await });
    p.running(1).await;
    let term = g.ctx().call_issuer.issued_terms().pop().expect("minted");
    let held = call_issuer::test_hooks::hold_revoke_writes(g.a.node_id());
    let (g2, t2) = (Arc::clone(&g), term.clone());
    let cancel = tokio::spawn(async move { g2.a.cancel_call(&t2).await });
    assert!(until(|| held.reached() == 1, Duration::from_secs(10)).await, "the revoke reached its durable write");
    p.running(0).await;
    let reply = tokio::time::timeout(Duration::from_secs(10), answered).await.expect("the client is answered").unwrap();
    assert!(reply.to_string().contains("cancelled"), "{reply}");
    assert!(!cancel.is_finished(), "cancel_call answered before its revocation was on disk");
    assert_eq!(call_issuer::test_hooks::durable_around_a_late_reassertion(g.ctx(), &term), (Some((2, 1)), Some((2, 1))), "held as issued, not yet on disk, and a re-assertion is no durable write (the KV may hold the revoke before its sync, K1)");
    held.release(1);
    let receipt = tokio::time::timeout(Duration::from_secs(10), cancel).await.expect("answered once on disk").unwrap().expect("on disk");
    assert_eq!(receipt.class, CancelClass::Stopped, "{receipt:?}");
    assert_eq!(checkpoint_seq(&term), 2, "the revoking checkpoint is the gateway's record once acknowledged");

    // `/mcp` `notifications/cancelled`: since §9 O17 its `202` is answered at once, the write running on
    // (`mcp_notifications_cancelled_answers_202_while_the_write_is_held`).
    let g2 = Arc::clone(&g);
    let answered = tokio::spawn(async move {
        mcp(&g2, "alice-secret", serde_json::json!({"jsonrpc": "2.0", "id": 7, "method": "tools/call", "params": {"name": "slow", "arguments": {"aisle": 4}}})).await
    });
    p.running(1).await;
    let mcp_term = g.ctx().call_issuer.issued_terms().into_iter().find(|t| *t != term).expect("minted");
    let (status, _) = mcp(&g, "alice-secret", serde_json::json!({"jsonrpc": "2.0", "method": "notifications/cancelled", "params": {"requestId": 7, "reason": "user"}})).await;
    assert_eq!(status, 202);
    assert!(until(|| held.reached() == 2, Duration::from_secs(10)).await, "the door's revoke reached its durable write");
    p.running(0).await;
    let (_, reply) = tokio::time::timeout(Duration::from_secs(10), answered).await.expect("the client is answered").unwrap();
    assert!(reply.contains("cancelled"), "{reply}");
    held.release(1);
    assert!(until(|| checkpoint_seq(&mcp_term) == 2, Duration::from_secs(10)).await, "the released write is the gateway's record");

    // `/a2a` `tasks/cancel`: `canceled` waits for the disk.
    #[cfg(feature = "a2a")]
    {
        assert!(until(|| crate::store::scan_kv_prefix(&g.ctx().kv_state, "cap/").iter().any(|(k, _)| k.contains("depot")), Duration::from_secs(20)).await, "the gateway sees the skill");
        let g2 = Arc::clone(&g);
        let send = serde_json::json!({"id": "t-1", "skillId": "depot/dispatch", "message": {"role": "user", "parts": [{"type": "text", "text": "go"}]}});
        let answered = tokio::spawn(async move { a2a(&g2, "alice-secret", "tasks/send", send).await });
        p.running(1).await;
        let g2 = Arc::clone(&g);
        let cancel = tokio::spawn(async move { a2a(&g2, "alice-secret", "tasks/cancel", serde_json::json!({"id": "t-1"})).await });
        assert!(until(|| held.reached() == 3, Duration::from_secs(10)).await, "the door's revoke reached its durable write");
        p.running(0).await;
        assert!(!cancel.is_finished(), "tasks/cancel was answered before its revocation was on disk");
        held.release(1);
        let v = tokio::time::timeout(Duration::from_secs(10), cancel).await.expect("answered once on disk").unwrap();
        assert_eq!(v["result"]["status"]["state"], "canceled", "{v}");
        // ER26: the send, whose answer arrived while the cancel was recorded, waited for it and reads the same.
        let sent = tokio::time::timeout(Duration::from_secs(10), answered).await.expect("the send is answered").unwrap();
        assert_eq!(sent["result"]["status"]["state"], "canceled", "{sent}");
    }
    assert_eq!(p.finished.load(Ordering::SeqCst), 0, "no cancelled call finished");
    drop(held);
    g.a.shutdown().await;
    p.a.shutdown().await;
    let _ = std::fs::remove_dir_all(&cert_dir);
}

/// **§9 O10's crash bound, pinned.** The forward goes out before the revocation is on disk, and a required-sync write
/// applies nothing to the KV until its sync returns — so a gateway that crashes between the forward and the sync
/// leaves **no record** of the revocation, and its caller **no answer at all** (not a "not durable" one). The provider
/// holds the revocation in memory only (D-4: the hold and the window are not persisted). Here: a call runs at the
/// provider; `cancel_call` forwards and its write is held; the provider stops the call; the gateway "crashes" —
/// the cancel's task dropped before the write, the gateway shut down with its exit snapshot sabotaged, so only its
/// WAL carries its records into the restart. After the restart the gateway's KV holds the call's first checkpoint,
/// not the revoking one. The provider restarts; the call's envelope, presented again inside its window, **is
/// admitted and runs** — no record says otherwise. The bound: such a cancel lasts as long as the provider process
/// that holds it, and at most to the call's window. A cancel asked again after the restart puts the revocation
/// on disk and forwards it (the gateway's journal says where the call went), and that stops the re-presented call. Seen failing first with the forward planted after the write (the old order): the provider never
/// stopped the call while the write was held. The cancel waits for the mint's re-assertion wake to be handled (#1054):
/// drained after `begin_revoke`, it would write the revoking checkpoint to the KV and the WAL before its sync (K1), and
/// the restart would find it — seen failing so with that drain planted to wait for the revoke.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_gateway_crash_between_the_forward_and_the_sync_leaves_no_record_and_a_restarted_provider_admits_the_call_again() {
    use crate::test_util::{kv_dir_under, restore_start_snapshot, sabotage_exit_snapshot};
    let port = crate::test_util::alloc_port;
    let (gport, ghttp, pport, phttp) = (port(), port(), port(), port());
    let cert_dir = super::call_mint_tests::test_dir(&format!("ca-{gport}"));
    let gdir = super::call_mint_tests::test_dir(&gport.to_string());
    let pdir = super::call_mint_tests::test_dir(&pport.to_string());
    for d in [&cert_dir, &gdir, &pdir] {
        let _ = std::fs::remove_dir_all(d);
    }
    let gopts = Opts { mint: true, persist: true, cert_dir: Some(cert_dir.clone()), gossip_port: Some(gport), http_port: Some(ghttp), ..Opts::default() };
    let gid = NodeId::new("127.0.0.1", gport).unwrap();
    let popts = Opts { cert_dir: Some(cert_dir.clone()), bootstrap: vec![gid.clone()], tools: true, gossip_port: Some(pport), http_port: Some(phttp), ..Opts::default() };
    let knows = |x: &crate::GossipAgent, n: &NodeId| x.task_ctx.peer_keys.pin().get(n).is_some_and(|k| !k.is_empty());
    let g = node(gopts.clone()).await;
    let p = node(popts.clone()).await;
    assert!(until(|| knows(&g.a, p.a.node_id()) && knows(&p.a, &gid), Duration::from_secs(20)).await, "the nodes learned each other's keys");
    let pid = p.a.node_id().clone();

    let (framed, term) = g.framed(&pid, "slow").await;
    let g = Arc::new(g);
    let (g2, f2, pid2) = (Arc::clone(&g), framed.clone(), pid.clone());
    let first = tokio::spawn(async move { g2.send(&pid2, f2).await });
    p.running(1).await;
    // #1054: the mint's own checkpoint write woke the re-assertion; it is handled before the revoke, so a late drain
    // cannot write the revoking checkpoint to the KV (and by `append_try` to the WAL) before its sync (K1).
    assert!(until(|| call_issuer::test_hooks::reassertion_drained(g.ctx(), 1), Duration::from_secs(10)).await, "the mint's re-assertion wake was handled");
    let held = call_issuer::test_hooks::hold_revoke_writes(&gid);
    let (g2, t2) = (Arc::clone(&g), term.clone());
    let cancel = tokio::spawn(async move { g2.a.cancel_call(&t2).await });
    assert!(until(|| held.reached() == 1, Duration::from_secs(10)).await, "the revoke reached its durable write");
    p.running(0).await;
    let reply = tokio::time::timeout(Duration::from_secs(10), first).await.expect("the call stopped").unwrap();
    assert!(reply.to_string().contains("cancelled"), "{reply}");

    // The crash: the cancel never gets past its write, and its caller is never answered.
    cancel.abort();
    assert!(cancel.await.expect_err("dropped before its write").is_cancelled(), "the caller got no answer at all");
    let kv_dir = kv_dir_under(&gdir.join("persist"));
    sabotage_exit_snapshot(&kv_dir);
    g.a.shutdown().await;
    let old = Arc::downgrade(&g.a.task_ctx);
    drop(held);
    drop(g);
    assert!(released(old).await, "the gateway's previous instance let go of its context (its ports, WAL and journals)");
    restore_start_snapshot(&kv_dir);
    let g = node(gopts).await;
    let cp = call_checkpoint_key(&g.gateway(), &term);
    let after = serde_json::from_slice::<SignedRevocationCheckpoint>(&g.kv(&cp).expect("the first checkpoint is there, from the KV log or the journal")).unwrap();
    assert!(after.checkpoint.seq == 1 && after.checkpoint.revoked.is_empty(), "no record of the revocation after the gateway's restart: {:?}", after.checkpoint);

    // The provider restarts: the revocation it held in memory is gone, and the envelope, inside its window, runs.
    p.a.shutdown().await;
    let old = Arc::downgrade(&p.a.task_ctx);
    drop(p);
    assert!(released(old).await, "the provider's previous instance let go of its context (its ports and journals)");
    let p = node(popts).await;
    // The restarted provider gets the gateway's records by its own anti-entropy, unprompted.
    assert!(until(|| p.kv(&cp).is_some(), Duration::from_secs(20)).await, "the restarted provider holds the gateway's records");
    // The provider's key for the gateway arrives on its own schedule, unordered with the checkpoint: waited for, bounded.
    assert!(until(|| knows(&p.a, &gid), Duration::from_secs(5)).await, "the restarted provider holds the gateway's key");
    let g = Arc::new(g);
    let (g2, pid2) = (Arc::clone(&g), pid.clone());
    let again = tokio::spawn(async move { g2.send(&pid2, framed).await });
    let ran = until(|| p.authority.running_count() == 1 || again.is_finished(), Duration::from_secs(20)).await && p.authority.running_count() == 1;
    assert!(ran, "the call re-presented inside its window is admitted after the provider's restart: {:?}", if again.is_finished() { Some(again.await) } else { None });
    p.began(1).await;

    // The remedy: a cancel asked again is written durably and forwarded.
    let receipt = g.a.cancel_call(&term).await.expect("on disk now");
    assert_eq!(receipt.class, CancelClass::Stopped, "the gateway's journal says where the call went");
    let reply = tokio::time::timeout(Duration::from_secs(10), again).await.expect("the cancel stopped the re-presented call").unwrap();
    assert!(reply.to_string().contains("cancelled"), "{reply}");
    assert_eq!(p.finished.load(Ordering::SeqCst), 0);
    g.a.shutdown().await;
    p.a.shutdown().await;
    for d in [&cert_dir, &gdir, &pdir] {
        let _ = std::fs::remove_dir_all(d);
    }
}

/// **#821's review, F1: a call that completes on its own while its cancel is being recorded is answered as completed,
/// never `canceled`, and its result stays readable.** The reviewer's probe: the skill `soon` runs at the provider and
/// completes on its own in 2 s; the gateway's revoke write is held and its forward held back until the skill has
/// completed, so the provider answers it `not_running` (the work ended with no stop of its own); `tasks/cancel` is
/// asked. The send answers `completed` while the cancel waits; released, the cancel answers `-32002` *"task already
/// completed"* and `tasks/get` returns the completed task with the skill's result. Seen failing first with the guard as
/// #821 first shipped it (any answer during the cancel left unrecorded): the cancel answered `canceled` and `tasks/get`
/// `-32001`. (With the forward suppressed instead — no answer at all — the confirm round's rule answers it unknown:
/// `a_stop_whose_forward_answer_is_lost_is_answered_unknown_never_completed`.)
#[cfg(feature = "a2a")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_call_that_completes_while_its_cancel_is_recorded_is_answered_completed_and_its_result_kept() {
    let (g, p, cert_dir) = pair_on_own_runtimes(Opts { mint: true, no_journal: true, more_doors: true, ..Opts::default() }).await;
    assert!(until(|| crate::store::scan_kv_prefix(&g.ctx().kv_state, "cap/").iter().any(|(k, _)| k.contains("depot")), Duration::from_secs(20)).await, "the gateway sees the skill");
    let g = Arc::new(g);
    let _bound = bound(&g, NOT_THIS_TESTS_BOUND_MS); // §9 O17: the bound is not this test's subject
    let g2 = Arc::clone(&g);
    let send = serde_json::json!({"id": "t-1", "skillId": "depot/dispatch", "message": {"role": "user", "parts": [{"type": "text", "text": "soon"}]}});
    let answered = tokio::spawn(async move { a2a(&g2, "alice-secret", "tasks/send", send).await });
    p.running(1).await;
    let held = call_issuer::test_hooks::hold_revoke_writes(g.a.node_id());
    let forward = Arc::new(tokio::sync::Semaphore::new(0));
    call_cancel::test_hooks::HOLD_FORWARD.pin().insert(g.a.node_id().to_string(), Arc::clone(&forward));
    let g2 = Arc::clone(&g);
    let cancel = tokio::spawn(async move { a2a(&g2, "alice-secret", "tasks/cancel", serde_json::json!({"id": "t-1"})).await });
    assert!(until(|| held.reached() == 1, Duration::from_secs(10)).await, "the cancel reached its durable write");
    // The skill completes on its own; its send's answer waits for the cancel's decision (ER26).
    assert!(until(|| p.finished.load(Ordering::SeqCst) == 1, Duration::from_secs(10)).await, "the skill finished: the provider stopped nothing");
    p.running(0).await;
    forward.add_permits(1);
    assert!(until(|| stat(&g, "receipts", "not_running") == 1, Duration::from_secs(10)).await, "the provider answered the forward not_running");
    assert!(!cancel.is_finished(), "the cancel waits for its write");
    held.release(1);
    let v = tokio::time::timeout(Duration::from_secs(15), cancel).await.expect("the cancel is answered").unwrap();
    call_cancel::test_hooks::HOLD_FORWARD.pin().remove(&g.a.node_id().to_string());
    forward.close();
    assert_eq!(v["error"]["code"], -32002, "a call that completed is not answered canceled: {v}");
    let sent = tokio::time::timeout(Duration::from_secs(10), answered).await.expect("the send is answered").unwrap();
    assert_eq!(sent["result"]["status"]["state"], "completed", "{sent}");
    let v = a2a(&g, "alice-secret", "tasks/get", serde_json::json!({"id": "t-1"})).await;
    assert_eq!(v["result"]["status"]["state"], "completed", "the result stays readable: {v}");
    assert!(v.to_string().contains("dispatched"), "the skill's own result: {v}");
    drop(held);
    g.a.shutdown().await;
    p.a.shutdown().await;
    let _ = std::fs::remove_dir_all(&cert_dir);
}

/// **#821's review, F3: a caller that drops `cancel_call`'s future stops neither the forward nor its count.** The
/// gateway's revoke write is held; `cancel_call` is asked and its future dropped once the write is reached. The call
/// still stops at the provider, and the provider's answer is still counted in `call_cancel_receipts`. Seen failing
/// first with the forward joined to the caller's future (`tokio::join!`, as #821 first shipped it): the answer was
/// never counted.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_dropped_cancel_call_still_forwards_and_counts_the_providers_answer() {
    let (g, p, cert_dir) = pair_on_own_runtimes(Opts { mint: true, persist: true, ..Opts::default() }).await;
    let g = Arc::new(g);
    let g2 = Arc::clone(&g);
    let answered = tokio::spawn(async move { g2.client_call("slow").await });
    p.running(1).await;
    let term = g.ctx().call_issuer.issued_terms().pop().expect("minted");
    let held = call_issuer::test_hooks::hold_revoke_writes(g.a.node_id());
    let (g2, t2) = (Arc::clone(&g), term.clone());
    let cancel = tokio::spawn(async move { g2.a.cancel_call(&t2).await });
    assert!(until(|| held.reached() == 1, Duration::from_secs(10)).await, "the revoke reached its durable write");
    cancel.abort();
    assert!(cancel.await.expect_err("dropped").is_cancelled());
    let reply = tokio::time::timeout(Duration::from_secs(10), answered).await.expect("the call stopped").unwrap();
    assert!(reply.to_string().contains("cancelled"), "{reply}");
    assert!(until(|| stat(&g, "receipts", "stopped") == 1, Duration::from_secs(10)).await, "the provider's answer is counted though the caller left");
    drop(held);
    g.a.shutdown().await;
    p.a.shutdown().await;
    let _ = std::fs::remove_dir_all(&cert_dir);
}

/// **#821's confirm round: a stop the provider did not confirm to the gateway is never answered as a completion** — and,
/// since ER26's round 1, **nothing reads it as one.** The reviewer's probe 1: the skill runs at the provider; the
/// gateway's revoke write is held, and its forward is delivered but its answer lost (`DeliveryUnknown`). The provider
/// stops the skill — its send's answer, the stop's own text, arrives while the cancel waits; released, the cancel
/// answers **outcome unknown** (delivery-unknown since #1028's review, M1; `-32603` before), the task is kept as it stood (pending, for a second cancel), and the send is
/// answered `-32603`; neither the send nor `tasks/get` reads `completed`. **This test pinned the wrong
/// behaviour until ER26's round 1**: the stop's text recorded as the task's result and given to the send as
/// `completed` (#821's confirm round chose it) — an unknown outcome read as a result. Seen failing first on 3276b116
/// (the two-way rule: the cancel answered `-32002`), and on f24de43d (the send answered `completed`, "stopped:
/// authority lapsed").
#[cfg(feature = "a2a")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_stop_whose_forward_answer_is_lost_is_answered_unknown_never_completed() {
    let (g, p, cert_dir) = pair_on_own_runtimes(Opts { mint: true, no_journal: true, more_doors: true, ..Opts::default() }).await;
    assert!(until(|| crate::store::scan_kv_prefix(&g.ctx().kv_state, "cap/").iter().any(|(k, _)| k.contains("depot")), Duration::from_secs(20)).await, "the gateway sees the skill");
    let g = Arc::new(g);
    let _bound = bound(&g, NOT_THIS_TESTS_BOUND_MS); // §9 O17: the bound is not this test's subject
    let g2 = Arc::clone(&g);
    let send = serde_json::json!({"id": "t-1", "skillId": "depot/dispatch", "message": {"role": "user", "parts": [{"type": "text", "text": "go"}]}});
    let answered = tokio::spawn(async move { a2a(&g2, "alice-secret", "tasks/send", send).await });
    p.running(1).await;
    let held = call_issuer::test_hooks::hold_revoke_writes(g.a.node_id());
    call_cancel::test_hooks::LOSE_FORWARD_ANSWER.pin().insert(g.a.node_id().to_string(), ());
    let g2 = Arc::clone(&g);
    let cancel = tokio::spawn(async move { a2a(&g2, "alice-secret", "tasks/cancel", serde_json::json!({"id": "t-1"})).await });
    assert!(until(|| held.reached() == 1, Duration::from_secs(10)).await, "the cancel reached its durable write");
    p.running(0).await;
    assert_eq!(p.finished.load(Ordering::SeqCst), 0, "the provider stopped the skill");
    assert!(until(|| stat(&g, "receipts", "delivery_unknown") == 1, Duration::from_secs(10)).await, "the forward's answer was lost");
    held.release(1);
    let v = tokio::time::timeout(Duration::from_secs(15), cancel).await.expect("the cancel is answered").unwrap();
    call_cancel::test_hooks::LOSE_FORWARD_ANSWER.pin().remove(&g.a.node_id().to_string());
    // #1028's review, M1: an unknown outcome is answered delivery-unknown, never in `NotDurable`'s shape.
    assert_delivery_unknown(&v);
    // The send waited for the cancel (ER26) and is given what the record says: still pending, outcome unknown.
    let sent = tokio::time::timeout(Duration::from_secs(10), answered).await.expect("the send is answered").unwrap();
    assert_eq!(sent["error"]["code"], -32603, "the send reads the cancel's unknown, not a result: {sent}");
    let v = a2a(&g, "alice-secret", "tasks/get", serde_json::json!({"id": "t-1"})).await;
    let state = v["result"]["status"]["state"].as_str().unwrap_or_default().to_string();
    assert!(state == "submitted" || state == "working", "kept as it stood, for a second cancel: {v}");
    assert!(!v.to_string().contains("stopped"), "the stop's text is no result: {v}");
    drop(held);
    g.a.shutdown().await;
    p.a.shutdown().await;
    let _ = std::fs::remove_dir_all(&cert_dir);
}

// ── §9 O13: the gateway re-sends an unanswered cancel-forward ───────────────────────────────────────────────────

fn forwards(n: &super::call_mint_tests::N) -> serde_json::Value {
    n.ctx().call_issuer.cancel_forwards.to_json()
}

/// **§9 O13: a cancel-forward whose first sends are dropped is sent again, and the provider's stop still arrives inside
/// bound 1** (the maintainer's decision of 2026-11-22: the gateway keeps its promise by its own effort). A client's call
/// runs at the provider; the gateway's revoke write is held, so the KV does not carry the revocation and only the
/// forward can stop the call; the gateway's first two sends are dropped before they leave (`DROP_FIRST_SENDS`, the
/// shape of #824's full outbound queue). The call stops inside *F* while the cancel is unanswered — on the third
/// attempt, two re-sends — and once the write is released the receipt is the provider's `Stopped`, counted
/// `answered_on_retry`. Seen failing first with the forward sending once, as main does (`MAX_CANCEL_FORWARD_ATTEMPTS`
/// planted to 1): the call ran on until the write was released.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_cancel_forward_whose_first_sends_are_dropped_is_sent_again_and_stops_the_call_inside_bound_1() {
    let (g, p, cert_dir) = pair_on_own_runtimes(Opts { mint: true, no_journal: true, ..Opts::default() }).await;
    let g = Arc::new(g);
    let g2 = Arc::clone(&g);
    let answered = tokio::spawn(async move { g2.client_call("slow").await });
    p.running(1).await;
    p.began(1).await;
    let term = g.ctx().call_issuer.issued_terms().pop().expect("minted");
    let held = call_issuer::test_hooks::hold_revoke_writes(g.a.node_id());
    call_cancel::test_hooks::DROP_FIRST_SENDS.pin().insert(g.a.node_id().to_string(), Arc::new(std::sync::atomic::AtomicU32::new(2)));
    // Counted from before the spawn, as the held-write test above: no burst fills this runtime (the mints test counts
    // from `cancel_call`'s entry).
    let asked = std::time::Instant::now();
    let (g2, t2) = (Arc::clone(&g), term.clone());
    let cancel = tokio::spawn(async move { g2.a.cancel_call(&t2).await });
    let stopped = until(|| p.authority.running_count() == 0, Duration::from_secs(10)).await;
    let stop_took = asked.elapsed();
    assert!(stopped, "the call stopped at the provider while the revoke write was held: only a re-sent forward could stop it ({})", forwards(&g));
    assert!(stop_took < Duration::from_millis(F_MS), "the provider's stop came {stop_took:?} after the cancel, outside bound 1 (F = {F_MS} ms)");
    assert!(!cancel.is_finished(), "the cancel waits for its write");
    held.release(1);
    let receipt = tokio::time::timeout(Duration::from_secs(15), cancel).await.expect("the cancel is answered").unwrap().expect("recorded");
    call_cancel::test_hooks::DROP_FIRST_SENDS.pin().remove(&g.a.node_id().to_string());
    assert_eq!(receipt.class, CancelClass::Stopped, "the provider's answer to the third attempt: {receipt:?}");
    let f = forwards(&g);
    assert_eq!((f["attempts"].as_u64(), f["retries"].as_u64(), f["answered_on_retry"].as_u64()), (Some(3), Some(2), Some(1)), "{f}");
    assert_eq!((f["answered_first"].as_u64(), f["unanswered"].as_u64()), (Some(0), Some(0)), "{f}");
    let stats: serde_json::Value = reqwest::Client::new().get(format!("http://127.0.0.1:{}/stats", g.http_port)).send().await.unwrap().json().await.unwrap();
    assert_eq!(stats["call_cancel_forwards"], f, "GET /stats carries the same counts");
    let reply = tokio::time::timeout(Duration::from_secs(10), answered).await.expect("the client is answered").unwrap();
    assert!(reply.to_string().contains("cancelled"), "{reply}");
    assert_eq!(p.finished.load(Ordering::SeqCst), 0, "the tool never finished");
    drop(held);
    g.a.shutdown().await;
    p.a.shutdown().await;
    let _ = std::fs::remove_dir_all(&cert_dir);
}

/// **§9 O13: a repeated cancel-forward is answered from what the provider holds, and changes nothing there.** The
/// gateway's revoke write is held and the answer to its first attempt lost (`LOSE_FIRST_ANSWERS`): the provider
/// stopped the call on that attempt, and the re-send — the same signed checkpoint — is answered `stopped`, from the stop
/// record, which the receipt carries. The provider then has one stop record of the term, and the same checkpoint
/// presented twice more directly is answered `stopped` each time, with its stop records, running work, refused holds
/// and refused forwards all unchanged. Seen failing first with the forward sending once, as main does
/// (`MAX_CANCEL_FORWARD_ATTEMPTS` planted to 1): the receipt was `DeliveryUnknown`.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_repeated_cancel_forward_is_answered_from_what_the_provider_holds_and_changes_nothing() {
    let (g, p, cert_dir) = pair_on_own_runtimes(Opts { mint: true, no_journal: true, ..Opts::default() }).await;
    let g = Arc::new(g);
    let g2 = Arc::clone(&g);
    let answered = tokio::spawn(async move { g2.client_call("slow").await });
    p.running(1).await;
    p.began(1).await;
    let term = g.ctx().call_issuer.issued_terms().pop().expect("minted");
    let held = call_issuer::test_hooks::hold_revoke_writes(g.a.node_id());
    call_cancel::test_hooks::LOSE_FIRST_ANSWERS.pin().insert(g.a.node_id().to_string(), Arc::new(std::sync::atomic::AtomicU32::new(1)));
    let (g2, t2) = (Arc::clone(&g), term.clone());
    let cancel = tokio::spawn(async move { g2.a.cancel_call(&t2).await });
    assert!(until(|| p.authority.running_count() == 0, Duration::from_secs(10)).await, "the first attempt stopped the call");
    held.release(1);
    let receipt = tokio::time::timeout(Duration::from_secs(15), cancel).await.expect("the cancel is answered").unwrap().expect("recorded");
    call_cancel::test_hooks::LOSE_FIRST_ANSWERS.pin().remove(&g.a.node_id().to_string());
    assert_eq!(receipt.class, CancelClass::Stopped, "the re-send is answered from the stop record: {receipt:?}");
    let f = forwards(&g);
    assert_eq!(f["answered_on_retry"].as_u64(), Some(1), "{f}");
    let of_term = |p: &super::call_mint_tests::N| p.authority.named_stop_records().iter().filter(|s| s.term.as_deref() == Some(term.as_str())).count();
    assert_eq!(of_term(&p), 1, "one stop of the term, though the provider was sent it twice");

    // The same signed checkpoint, presented twice more.
    let revoking = serde_json::from_slice::<SignedRevocationCheckpoint>(&g.kv(&call_checkpoint_key(&g.gateway(), &term)).unwrap()).unwrap();
    assert!(revoking.checkpoint.revoked.iter().any(|t| t.as_str() == term), "the revoking checkpoint the forward carried");
    let refused_before: u64 = p.ctx().call_issuer.cancel_forwards_refused.pin().iter().map(|(_, n)| *n).sum();
    let (stops, holds_refused) = (p.authority.named_stop_records().len(), p.authority.call_holds_refused());
    for _ in 0..2 {
        let v = forward_from(g.ctx(), p.a.node_id(), &revoking).await;
        assert_eq!(v["class"], "stopped", "a repeat is answered from what the provider holds: {v}");
    }
    assert_eq!(p.authority.named_stop_records().len(), stops, "no stop record added by a repeat");
    assert_eq!(of_term(&p), 1);
    assert_eq!(p.authority.call_holds_refused(), holds_refused, "no hold refused by a repeat");
    assert_eq!(p.ctx().call_issuer.cancel_forwards_refused.pin().iter().map(|(_, n)| *n).sum::<u64>(), refused_before, "no repeat refused");
    assert_eq!(p.authority.running_count(), 0);
    let reply = tokio::time::timeout(Duration::from_secs(10), answered).await.expect("the client is answered").unwrap();
    assert!(reply.to_string().contains("cancelled"), "{reply}");
    assert_eq!(p.finished.load(Ordering::SeqCst), 0, "the tool never finished");
    drop(held);
    g.a.shutdown().await;
    p.a.shutdown().await;
    let _ = std::fs::remove_dir_all(&cert_dir);
}

/// **§9 O13: no cancel-forward is re-sent past the call's window, or once the gateway is shutting down.** Every send of
/// the gateway's is dropped (`DROP_FIRST_SENDS` at `u32::MAX`), so no attempt is ever answered. With a 2 s window, a
/// call minted for the provider and cancelled: the receipt is `DeliveryUnknown` (never a negative), the attempts stop
/// before the gateway reads the window as ended, the forward ends `unanswered`, and nothing is sent after. Then a second
/// call, cancelled, and the gateway shut down once two attempts have gone: the shutdown is not held by the forward,
/// and no attempt is sent once it has begun. Seen failing first with the window test planted out of `forward` (attempts
/// sent past the window's end) and, separately, with the shutdown arms planted out (attempts sent while the shutdown
/// drained its tasks, and the shutdown held until it aborted them).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn no_cancel_forward_is_sent_past_the_calls_window_or_after_shutdown() {
    let (g, p, cert_dir) = pair_on_own_runtimes(Opts { mint: true, ttl_secs: Some(2), ..Opts::default() }).await;
    let g = Arc::new(g);
    let node = g.a.node_id().to_string();
    call_cancel::test_hooks::DROP_FIRST_SENDS.pin().insert(node.clone(), Arc::new(std::sync::atomic::AtomicU32::new(u32::MAX)));
    let last = Arc::new(std::sync::atomic::AtomicU64::new(0));
    call_cancel::test_hooks::LAST_ATTEMPT_AT.pin().insert(node.clone(), Arc::clone(&last));
    let attempts = || forwards(&g)["attempts"].as_u64().unwrap_or(0);

    // The window.
    let (_, term) = g.framed(p.a.node_id(), "quick").await;
    let window_end = call_issuer::test_hooks::window_end_ms(g.ctx(), &term).expect("held as issued");
    let asked_ms = g.now();
    let receipt = tokio::time::timeout(Duration::from_secs(20), g.a.cancel_call(&term)).await.expect("the cancel is answered").expect("recorded");
    assert_eq!(receipt.class, CancelClass::DeliveryUnknown, "no attempt answered: not a negative: {receipt:?}");
    assert!(until(|| forwards(&g)["unanswered"].as_u64() == Some(1), Duration::from_secs(30)).await, "the forward ended unanswered: {}", forwards(&g));
    let sent = attempts();
    let last_at = last.load(Ordering::SeqCst);
    assert!(last_at < window_end, "the last attempt ({last_at}) was sent before the window's end ({window_end})");
    let most = 2 + window_end.saturating_sub(asked_ms) / call_cancel::CANCEL_FORWARD_RETRY_MS;
    assert!((2..=most).contains(&sent), "{sent} attempts between the cancel and the window's end ({most} at most)");
    tokio::time::sleep(Duration::from_millis(2 * call_cancel::CANCEL_FORWARD_RETRY_MS + 500)).await;
    assert_eq!(attempts(), sent, "nothing is sent once the forward has ended");

    // The shutdown.
    let (_, term) = g.framed(p.a.node_id(), "quick").await;
    let (g2, t2) = (Arc::clone(&g), term.clone());
    let cancel = tokio::spawn(async move { g2.a.cancel_call(&t2).await });
    assert!(until(|| attempts() >= sent + 2, Duration::from_secs(10)).await, "the second forward re-sent");
    let before = attempts();
    let began = std::time::Instant::now();
    g.a.shutdown().await;
    let took = began.elapsed();
    let after = attempts();
    tokio::time::sleep(Duration::from_millis(2 * call_cancel::CANCEL_FORWARD_RETRY_MS + 500)).await;
    assert_eq!(attempts(), after, "nothing is sent after the shutdown");
    // One attempt may leave in the shutdown's first 250 ms, before its signal (the outbound flush); none after it.
    assert!(after <= before + 1, "{} attempts sent while the gateway shut down", after - before);
    assert!(took < Duration::from_secs(4), "the shutdown was not held by the forward: {took:?}");
    let _ = tokio::time::timeout(Duration::from_secs(10), cancel).await;
    call_cancel::test_hooks::DROP_FIRST_SENDS.pin().remove(&node);
    call_cancel::test_hooks::LAST_ATTEMPT_AT.pin().remove(&node);
    p.a.shutdown().await;
    let _ = std::fs::remove_dir_all(&cert_dir);
}

/// **#826's review, F1: a re-sent forward that reaches the provider while its first attempt still waits for the work
/// to end joins that wait** — it takes no confirm-wait permit of its own, so it is never answered `stop_requested` at
/// once ahead of the first attempt's waited `stopped`. The provider may wait on one answer at a time
/// (`CONFIRM_WAITS_CAP` = 1); its skill takes 800 ms to stop once asked (`linger`), so the gateway's second attempt,
/// 500 ms in, arrives during the first's wait. The receipt is `Stopped`, a re-send was sent, and the provider counts it
/// joined. Seen failing first with the join planted out of `serve` (every request answered on its own): the re-send
/// found no permit, was answered `stop_requested` at once, and the receipt was `StopRequested`. Since §9 O14 the re-send
/// is the first attempt's signed bytes and joins the wait as an exact repeat, before the receive boundary (counted
/// `provider_exact_repeats`); seen failing with that lookup planted off (the re-send dropped at the replay window,
/// nothing joined).
#[cfg(feature = "a2a")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_resent_forward_joins_the_providers_wait_and_does_not_overtake_its_answer() {
    let (g, p, cert_dir) = pair_on_own_runtimes(Opts { mint: true, more_doors: true, ..Opts::default() }).await;
    assert!(until(|| crate::store::scan_kv_prefix(&g.ctx().kv_state, "cap/").iter().any(|(k, _)| k.contains("depot")), Duration::from_secs(20)).await, "the gateway sees the skill");
    let g = Arc::new(g);
    call_cancel::test_hooks::CONFIRM_WAITS_CAP.pin().insert(p.a.node_id().to_string(), 1);
    let g2 = Arc::clone(&g);
    let send = serde_json::json!({"id": "t-1", "skillId": "depot/dispatch", "message": {"role": "user", "parts": [{"type": "text", "text": "linger"}]}});
    let answered = tokio::spawn(async move { a2a(&g2, "alice-secret", "tasks/send", send).await });
    p.running(1).await;
    let term = g.ctx().call_issuer.issued_terms().pop().expect("minted");
    let receipt = tokio::time::timeout(Duration::from_secs(20), g.a.cancel_call(&term)).await.expect("answered").expect("recorded");
    call_cancel::test_hooks::CONFIRM_WAITS_CAP.pin().remove(&p.a.node_id().to_string());
    let (f, pf_at_receipt) = (forwards(&g), forwards(&p));
    assert_eq!(receipt.class, CancelClass::Stopped, "the first attempt's waited answer, not a re-send's unwaited one: {receipt:?}; gateway {f}, provider {pf_at_receipt}");
    assert!(f["retries"].as_u64() >= Some(1), "a re-send went while the provider waited: {f}");
    // §9 O14: the re-send is the first attempt's signed bytes, so it joins the wait as an exact repeat, before the
    // receive boundary; a re-send signed afresh would join it in `serve` (`provider_joined`). Either is a join.
    // Waited for, not read once (#929): a joined repeat is counted by its own task once the lead's answer wakes it —
    // the answer that settled this receipt is already on its way — and a re-send still queued at the provider when
    // the lead answered is counted when it is taken; nothing orders either count before the gateway's receipt.
    let joined = || {
        let pf = forwards(&p);
        pf["provider_joined"].as_u64().unwrap_or(0) + pf["provider_exact_repeats"].as_u64().unwrap_or(0)
    };
    assert!(until(|| joined() >= 1, Duration::from_secs(10)).await, "the provider joined it to the wait: {}", forwards(&p));
    let _ = tokio::time::timeout(Duration::from_secs(10), answered).await.expect("the send is answered");
    g.a.shutdown().await;
    p.a.shutdown().await;
    let _ = std::fs::remove_dir_all(&cert_dir);
}

/// **#826's review, F2: one forward per term.** Every send of the gateway's is dropped, so no forward is ever answered.
/// Three `cancel_call`s of one term at once run **one** forward — the two later ones join it (`joined` 2) and are
/// answered its receipt, `DeliveryUnknown` — so its attempts are one schedule's, not three. A fourth cancel, after the
/// receipt, replaces the forward still re-sending (`superseded` 1) and starts afresh: a cancel asked again is forwarded
/// again, and still only one runs. Seen failing first with the join planted out of `forward_once` (each cancel its own
/// forward): `joined` 0 and three schedules' attempts.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn repeated_cancels_of_one_term_run_one_forward() {
    let (g, p, cert_dir) = pair_on_own_runtimes(Opts { mint: true, ..Opts::default() }).await;
    let g = Arc::new(g);
    let node = g.a.node_id().to_string();
    call_cancel::test_hooks::DROP_FIRST_SENDS.pin().insert(node.clone(), Arc::new(std::sync::atomic::AtomicU32::new(u32::MAX)));
    let (_, term) = g.framed(p.a.node_id(), "quick").await;
    let began = std::time::Instant::now();
    let cancels: Vec<_> = (0..3)
        .map(|_| {
            let (g2, t2) = (Arc::clone(&g), term.clone());
            tokio::spawn(async move { g2.a.cancel_call(&t2).await })
        })
        .collect();
    for c in cancels {
        let r = tokio::time::timeout(Duration::from_secs(20), c).await.expect("answered").unwrap().expect("recorded");
        assert_eq!(r.class, CancelClass::DeliveryUnknown, "the one forward's receipt: {r:?}");
    }
    let took = began.elapsed();
    let f = forwards(&g);
    assert_eq!(f["joined"].as_u64(), Some(2), "two cancels joined the first's forward: {f}");
    // One schedule: an attempt at once and the back-off's after it (§9 O14: 500 ms, doubling), and one in flight.
    let took_ms = took.as_millis() as u64;
    let (mut most, mut at) = (1u64, 0u64);
    loop {
        at += call_cancel::retry_delay_ms(most as u32);
        if at > took_ms {
            break;
        }
        most += 1;
    }
    let most = most + 1;
    assert!(f["attempts"].as_u64() <= Some(most), "{f}: one forward's attempts in {took:?} ({most} at most)");
    let r = tokio::time::timeout(Duration::from_secs(20), g.a.cancel_call(&term)).await.expect("answered").expect("recorded");
    assert_eq!(r.class, CancelClass::DeliveryUnknown);
    assert!(until(|| forwards(&g)["superseded"].as_u64() == Some(1), Duration::from_secs(10)).await, "the settled forward was replaced: {}", forwards(&g));
    call_cancel::test_hooks::DROP_FIRST_SENDS.pin().remove(&node);
    g.a.shutdown().await;
    p.a.shutdown().await;
    let _ = std::fs::remove_dir_all(&cert_dir);
}

/// **#826's confirm round: a panic in the provider's answer leaves no entry for a repeat to wait on** — on the gateway's
/// real path since §9 O14, where a re-send is the same signed bytes (#869's review, S1). The provider's next answer
/// panics (`PANIC_IN_ANSWER`): that forward is answered nothing, and its lead request, dropped unanswered, abandons its
/// exact-repeat entry. The same bytes sent again are answered at once — the copy is promoted and processed afresh
/// (`provider_exact_repeats_promoted` 1), not joined to the dead answer (`provider_joined` unchanged) nor dropped by
/// the replay window — and goes through the provider's check, served holding its admission, as a lead does (#869's
/// round 2; seen failing first with the promoted copy returned before the check: checked 0, served without an
/// admission) — and a third copy is answered that answer from the set. Seen failing first as the reviewer's
/// probe did on #869's first head, and again with that head's behaviour planted back (the lead's drop abandoning
/// nothing): the copy answered nothing, `provider_exact_repeats_unanswered` 1 — it joined the dead entry, waited 2 s
/// and was dropped, as every copy would until a re-sign at about 271.5 s.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_panic_in_the_providers_answer_leaves_nothing_for_a_repeat_to_wait_on() {
    let (g, p, cert_dir) = pair_on_own_runtimes(Opts { mint: true, ..Opts::default() }).await;
    let to = p.a.node_id().clone();
    let (_, term) = g.framed(&to, "quick").await;
    let revoking = call_issuer::test_sign_checkpoint(g.ctx(), &term, 2, g.now(), true);
    let framed = signed_once(g.ctx(), &to, &revoking);
    call_cancel::test_hooks::PANIC_IN_ANSWER.pin().insert(to.to_string(), ());
    let lost = super::rpc::rpc_call_framed(g.ctx(), to.clone(), Arc::from(CANCEL_RPC_KIND), framed.clone(), Duration::from_millis(1_500)).await;
    assert!(lost.is_err(), "the panicking answer answered nothing");
    let joined_before = forwards(&p)["provider_joined"].as_u64();
    let (checked, unadmitted) = (super::rpc::enforce_hooks::checked(&to), call_cancel::test_hooks::served_unadmitted(&to));
    let began = std::time::Instant::now();
    let v = send_framed(g.ctx(), &to, &framed).await;
    let took = began.elapsed();
    assert_eq!(v.as_ref().map(|v| v["class"].clone()), Some(serde_json::json!("not_registered")), "the same bytes answered afresh: {}", forwards(&p));
    assert!(took < Duration::from_millis(1_500), "answered at once, not after the dead answer's wait: {took:?}");
    assert_eq!(forwards(&p)["provider_exact_repeats_promoted"].as_u64(), Some(1), "{}", forwards(&p));
    assert_eq!(forwards(&p)["provider_joined"].as_u64(), joined_before, "the repeat did not join the dead answer");
    // #869's round 2: the promoted copy takes the lead's path — the provider's check, and the admission it holds.
    assert_eq!(super::rpc::enforce_hooks::checked(&to), checked + 1, "the promoted copy went through the provider's check");
    assert_eq!(call_cancel::test_hooks::served_unadmitted(&to), unadmitted, "and was served holding its admission");
    let again = send_framed(g.ctx(), &to, &framed).await;
    assert_eq!(again, v, "a third copy is answered that answer");
    assert_eq!(repeats(&p), (1, 0), "{}", forwards(&p));
    g.a.shutdown().await;
    p.a.shutdown().await;
    let _ = std::fs::remove_dir_all(&cert_dir);
}

/// **#826's confirm round: a panic in the gateway's forward leaves no entry for a later cancel to join.** The
/// gateway's next forward panics (`PANIC_IN_FORWARD`): that cancel's receipt is `DeliveryUnknown`, never a negative. A
/// second cancel of the term runs a forward of its own — it does not join the dead one (`joined` 0) — and is answered
/// the provider's class. Seen failing first with the entry's guard planted out: the second cancel joined the dead
/// forward, sent nothing and was answered `DeliveryUnknown` after 6 s.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_panic_in_the_gateways_forward_leaves_nothing_for_a_later_cancel_to_join() {
    let (g, p, cert_dir) = pair_on_own_runtimes(Opts { mint: true, ..Opts::default() }).await;
    let (_, term) = g.framed(p.a.node_id(), "quick").await;
    call_cancel::test_hooks::PANIC_IN_FORWARD.pin().insert(g.a.node_id().to_string(), ());
    let r = tokio::time::timeout(Duration::from_secs(20), g.a.cancel_call(&term)).await.expect("answered").expect("recorded");
    assert_eq!(r.class, CancelClass::DeliveryUnknown, "the panicked forward answered nothing: {r:?}");
    let r = tokio::time::timeout(Duration::from_secs(20), g.a.cancel_call(&term)).await.expect("answered").expect("recorded");
    assert_eq!(r.class, CancelClass::NotRegistered, "a forward of its own, answered by the provider: {r:?}");
    assert_eq!(forwards(&g)["joined"].as_u64(), Some(0), "{}", forwards(&g));
    g.a.shutdown().await;
    p.a.shutdown().await;
    let _ = std::fs::remove_dir_all(&cert_dir);
}

// ── §9 O14: the gateway signs once and backs off; the provider answers an exact repeat from its own answer ──────────

/// A cancel-forward's frame for `to`, signed once by `from` as its own envelope — what `forward` sends on every attempt.
fn signed_once(from: &super::TaskCtx, to: &NodeId, checkpoint: &SignedRevocationCheckpoint) -> Bytes {
    let payload = serde_json::to_vec(&serde_json::json!({ "v": 1, "checkpoint": checkpoint })).unwrap();
    super::rpc::frame_own(from, to, CANCEL_RPC_KIND, Bytes::from(payload))
}

/// Send `framed` from `from` to `to` by the shared path, a fresh correlation nonce, and read the answer.
async fn send_framed(from: &super::TaskCtx, to: &NodeId, framed: &Bytes) -> Option<serde_json::Value> {
    let reply = super::rpc::rpc_call_framed(from, to.clone(), Arc::from(CANCEL_RPC_KIND), framed.clone(), Duration::from_secs(10)).await.said().ok()?;
    serde_json::from_slice(&reply).ok()
}

/// The same frame with one byte more in the payload it signs: its envelope, id and signature unchanged, its bytes not.
fn not_identical(framed: &Bytes) -> Bytes {
    let mut v = framed.to_vec();
    v.push(b' ');
    Bytes::from(v)
}

fn repeats(n: &N) -> (u64, u64) {
    let f = forwards(n);
    (f["provider_exact_repeats"].as_u64().unwrap_or(0), f["provider_exact_repeats_unanswered"].as_u64().unwrap_or(0))
}

/// **§9 O14: an exact repeat is answered from the provider's own answer, without a verify, and counted.** The gateway's
/// revoking checkpoint, signed once, is sent; then the same bytes again under a new correlation nonce — what a re-send
/// is. The repeat is answered the first answer, counted `provider_exact_repeats` (on `GET /stats` too), and never
/// reaches the receive boundary or the serve loop: the replay window, which would have dropped it unanswered, counts
/// nothing, and the loop serves nothing more. Seen failing first with the lookup planted off (`serve` not calling
/// `answers_exact_repeats`): the repeat reached the replay window, was dropped as `Replayed`, and was never answered.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_exact_repeat_is_answered_from_the_providers_answer_without_a_verify() {
    let (g, p, cert_dir) = pair_on_own_runtimes(Opts { mint: true, ..Opts::default() }).await;
    let to = p.a.node_id().clone();
    let (_, term) = g.framed(&to, "quick").await;
    let revoking = call_issuer::test_sign_checkpoint(g.ctx(), &term, 2, g.now(), true);
    let framed = signed_once(g.ctx(), &to, &revoking);
    let first = send_framed(g.ctx(), &to, &framed).await.expect("the first is answered");
    assert!(first["class"].is_string(), "{first}");
    let (served, replayed, late) = (call_cancel::test_hooks::served(&to), p.ctx().caller_replay.replayed.load(Ordering::Relaxed), p.a.system_stats().control_late_duplicates);
    let again = send_framed(g.ctx(), &to, &framed).await;
    assert_eq!(again.as_ref(), Some(&first), "the repeat is answered the provider's first answer");
    assert_eq!(repeats(&p), (1, 0), "counted: {}", forwards(&p));
    assert_eq!(p.ctx().caller_replay.replayed.load(Ordering::Relaxed), replayed, "the receive boundary never saw the repeat");
    assert_eq!(p.a.system_stats().control_late_duplicates, late, "not a late twin");
    assert_eq!(call_cancel::test_hooks::served(&to), served, "no new work: the serve loop served nothing more");
    let stats: serde_json::Value = reqwest::Client::new().get(format!("http://127.0.0.1:{}/stats", p.http_port)).send().await.unwrap().json().await.unwrap();
    assert_eq!(stats["call_cancel_forwards"]["provider_exact_repeats"], 1, "GET /stats carries it");
    g.a.shutdown().await;
    p.a.shutdown().await;
    let _ = std::fs::remove_dir_all(&cert_dir);
}

/// **§9 O14: a frame with the same envelope id that is not byte-identical takes the full path.** After the genuine frame
/// is answered, the same envelope — id, issue time and signatures unchanged — over a payload one byte longer is sent: it
/// is verified as now, and refused there (`bad_signature`: the envelope signs the payload's digest), never answered the
/// genuine frame's cached answer. Seen failing first with the key planted to the envelope's bytes alone (the payload it
/// signs left out): the altered frame was answered the cached class.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_frame_with_the_same_id_that_is_not_byte_identical_takes_the_full_path() {
    let (g, p, cert_dir) = pair_on_own_runtimes(Opts { mint: true, ..Opts::default() }).await;
    let to = p.a.node_id().clone();
    let (_, term) = g.framed(&to, "quick").await;
    let revoking = call_issuer::test_sign_checkpoint(g.ctx(), &term, 2, g.now(), true);
    let framed = signed_once(g.ctx(), &to, &revoking);
    let first = send_framed(g.ctx(), &to, &framed).await.expect("answered");
    let altered = send_framed(g.ctx(), &to, &not_identical(&framed)).await.expect("the altered frame is answered at the receive boundary");
    assert_eq!(altered["reason"], "bad_signature", "verified, and refused there — not answered {first}: {altered}");
    assert_eq!(repeats(&p), (0, 0), "not a repeat: {}", forwards(&p));
    g.a.shutdown().await;
    p.a.shutdown().await;
    let _ = std::fs::remove_dir_all(&cert_dir);
}

/// **§9 O14: a forged copy arriving first does not suppress the genuine cancel.** A client's call runs at the provider.
/// A copy of the gateway's frame altered in the payload it signs arrives first, from the gateway's own address: it
/// fails verification, is refused, enters nothing, and stops nothing. The genuine frame then takes the full path — it is
/// not a repeat of anything — and stops the call: `stopped`. Seen failing first with the key planted to the envelope's
/// bytes alone and a frame the boundary refused remembered too: the genuine frame was answered the forged copy's
/// refusal (`bad_signature`) and the call ran on.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_forged_copy_arriving_first_does_not_suppress_the_genuine_cancel() {
    let (g, p, cert_dir) = pair_on_own_runtimes(Opts { mint: true, ..Opts::default() }).await;
    let g = Arc::new(g);
    let g2 = Arc::clone(&g);
    let answered = tokio::spawn(async move { g2.client_call("slow").await });
    p.running(1).await;
    p.began(1).await;
    let to = p.a.node_id().clone();
    let term = g.ctx().call_issuer.issued_terms().pop().expect("minted");
    let revoking = call_issuer::test_sign_checkpoint(g.ctx(), &term, 2, g.now(), true);
    let framed = signed_once(g.ctx(), &to, &revoking);
    let forged = send_framed(g.ctx(), &to, &not_identical(&framed)).await.expect("the forged copy is refused, by name");
    assert_eq!(forged["reason"], "bad_signature", "{forged}");
    assert_eq!(p.authority.running_count(), 1, "the forged copy stopped nothing");
    let served = call_cancel::test_hooks::served(&to);
    let genuine = send_framed(g.ctx(), &to, &framed).await.expect("the genuine cancel is answered");
    assert_eq!(genuine["class"], "stopped", "the genuine cancel was acted on, not suppressed: {genuine}");
    assert_eq!(call_cancel::test_hooks::served(&to), served + 1, "the genuine frame took the full path");
    assert_eq!(repeats(&p), (0, 0), "{}", forwards(&p));
    p.running(0).await;
    let reply = tokio::time::timeout(Duration::from_secs(10), answered).await.expect("the client is answered").unwrap();
    assert!(reply.to_string().contains("cancelled"), "{reply}");
    g.a.shutdown().await;
    p.a.shutdown().await;
    let _ = std::fs::remove_dir_all(&cert_dir);
}

/// **§9 O14: a replayed captured envelope gets only the cached answer, never new work.** The gateway's frame stops a
/// running call (`stopped`, one stop record). The captured bytes replayed from the gateway's address are answered that
/// same `stopped`: no stop record, hold, refusal or served request more. Replayed from another sender (the provider's
/// own address, which is not the envelope's `via`) they are answered nothing at all and counted
/// `provider_exact_repeats_unanswered`. Seen failing first with the lookup planted off (the replay dropped unanswered at
/// the replay window) and with the `via` check planted out of `take_repeat` (the replay from another sender was
/// answered, `provider_exact_repeats` 4).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_replayed_captured_envelope_gets_only_the_cached_answer_never_new_work() {
    let (g, p, cert_dir) = pair_on_own_runtimes(Opts { mint: true, ..Opts::default() }).await;
    let g = Arc::new(g);
    let g2 = Arc::clone(&g);
    let answered = tokio::spawn(async move { g2.client_call("slow").await });
    p.running(1).await;
    p.began(1).await;
    let to = p.a.node_id().clone();
    let term = g.ctx().call_issuer.issued_terms().pop().expect("minted");
    let revoking = call_issuer::test_sign_checkpoint(g.ctx(), &term, 2, g.now(), true);
    let framed = signed_once(g.ctx(), &to, &revoking);
    let first = send_framed(g.ctx(), &to, &framed).await.expect("answered");
    assert_eq!(first["class"], "stopped", "{first}");
    let (stops, holds_refused, served) = (p.authority.named_stop_records().len(), p.authority.call_holds_refused(), call_cancel::test_hooks::served(&to));
    let refused: u64 = p.ctx().call_issuer.cancel_forwards_refused.pin().iter().map(|(_, n)| *n).sum();
    for _ in 0..3 {
        let replay = send_framed(g.ctx(), &to, &framed).await;
        assert_eq!(replay.as_ref(), Some(&first), "the cached answer");
    }
    assert_eq!(repeats(&p), (3, 0), "{}", forwards(&p));
    assert_eq!(p.authority.named_stop_records().len(), stops, "no stop record");
    assert_eq!(p.authority.call_holds_refused(), holds_refused, "no hold");
    assert_eq!(p.ctx().call_issuer.cancel_forwards_refused.pin().iter().map(|(_, n)| *n).sum::<u64>(), refused, "no refusal");
    assert_eq!(call_cancel::test_hooks::served(&to), served, "nothing served");
    // From a sender that is not the envelope's `via`: dropped unanswered.
    let p2 = Arc::clone(p.ctx());
    let (to2, framed2) = (to.clone(), framed.clone());
    let replay = tokio::spawn(async move { send_framed(&p2, &to2, &framed2).await });
    assert!(until(|| repeats(&p).1 == 1, Duration::from_secs(10)).await, "the replay from another sender was dropped: {}", forwards(&p));
    assert_eq!(repeats(&p).0, 3, "and not answered");
    replay.abort();
    let _ = tokio::time::timeout(Duration::from_secs(10), answered).await.expect("the client is answered");
    g.a.shutdown().await;
    p.a.shutdown().await;
    let _ = std::fs::remove_dir_all(&cert_dir);
}

/// **§9 O14: a forward signs its envelope once and re-sends the same bytes; it signs again near the provider's
/// freshness bound.** The answers to the gateway's first two attempts are lost (`LOSE_FIRST_ANSWERS`), so it sends
/// three. On the shipped margin the three frames are byte-identical, the provider serves the first and answers the two
/// re-sends from that answer (`provider_exact_repeats` 2), and the receipt is that answer (`answered_on_retry`). With
/// the margin set below the gap (`RESIGN_AFTER_MS` = 1 ms) every re-send is signed afresh (`resigned` 2): three
/// distinct frames, each served on the full path. Seen failing first with each attempt framed afresh, as main did (three
/// distinct frames on the shipped margin), with `needs_resign` planted to `false` (one frame under the 1 ms margin), and
/// with the lookup planted off (the re-sends dropped at the replay window: the receipt `DeliveryUnknown`).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_forward_re_sends_its_signed_bytes_and_signs_again_near_max_age() {
    let (g, p, cert_dir) = pair_on_own_runtimes(Opts { mint: true, ..Opts::default() }).await;
    let (gn, to) = (g.a.node_id().to_string(), p.a.node_id().clone());
    let sent = Arc::new(papaya::HashMap::new());
    call_cancel::test_hooks::SENT_FRAMES.pin().insert(gn.clone(), Arc::clone(&sent));
    let distinct = |frames: &[(u64, Bytes)]| frames.iter().map(|(_, b)| b.clone()).collect::<std::collections::HashSet<_>>().len();
    for (resign, frames_wanted, repeats_wanted) in [(None, 1, 2), (Some(1u64), 3, 0)] {
        sent.pin().clear();
        if let Some(ms) = resign {
            call_cancel::test_hooks::RESIGN_AFTER_MS.pin().insert(gn.clone(), ms);
        }
        let (served, before, resigned) = (call_cancel::test_hooks::served(&to), repeats(&p).0, forwards(&g)["resigned"].as_u64().unwrap_or(0));
        call_cancel::test_hooks::LOSE_FIRST_ANSWERS.pin().insert(gn.clone(), Arc::new(std::sync::atomic::AtomicU32::new(2)));
        let (_, term) = g.framed(&to, "quick").await;
        let receipt = tokio::time::timeout(Duration::from_secs(20), g.a.cancel_call(&term)).await.expect("answered").expect("recorded");
        call_cancel::test_hooks::LOSE_FIRST_ANSWERS.pin().remove(&gn);
        call_cancel::test_hooks::RESIGN_AFTER_MS.pin().remove(&gn);
        assert_eq!(receipt.class, CancelClass::NotRegistered, "the third attempt's answer: {receipt:?}");
        let frames = call_cancel::test_hooks::sent_frames(g.a.node_id());
        assert_eq!(frames.len(), 3, "three attempts: {}", forwards(&g));
        assert_eq!(distinct(&frames), frames_wanted, "frames signed, margin {resign:?}");
        assert_eq!(forwards(&g)["resigned"].as_u64().unwrap_or(0) - resigned, frames_wanted as u64 - 1, "{}", forwards(&g));
        assert_eq!(call_cancel::test_hooks::served(&to) - served, frames_wanted as u64, "each distinct frame served once");
        assert_eq!(repeats(&p).0 - before, repeats_wanted, "{}", forwards(&p));
    }
    call_cancel::test_hooks::SENT_FRAMES.pin().remove(&gn);
    g.a.shutdown().await;
    p.a.shutdown().await;
    let _ = std::fs::remove_dir_all(&cert_dir);
}

/// **§9 O14: a storm of cancels at a slow provider sends fewer attempts and loses fewer to its channel.** 64 terms are
/// minted toward the provider and cancelled at once while its cancel serve loop takes nothing (`HOLD_SERVE`), so its
/// 256-deep subscriber channel fills as a slow provider's does. Measured structurally, at the moment every receipt has
/// settled (`DeliveryUnknown`, 5 s): each forward has sent at most four attempts (0, 0.5, 1.5, 3.5 s; ten on the flat
/// 500 ms schedule), and the channel lost at most what exceeded its depth. Released, every forward is answered — the
/// provider serves exactly one frame per forward and answers each re-send still queued from that answer — and none ends
/// unanswered. Seen failing first with main's gateway planted back (the flat 500 ms schedule, each attempt framed
/// afresh): 640 attempts by the receipts, ten each; and with the provider's lookup planted off: the re-sends of the
/// signed-once frame dropped at the replay window, and no forward answered in 60 s.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_storm_at_a_slow_provider_sends_fewer_attempts_and_drops_fewer() {
    const TERMS: u64 = 64;
    let (g, p, cert_dir) = pair_on_own_runtimes(Opts { mint: true, ..Opts::default() }).await;
    let g = Arc::new(g);
    let to = p.a.node_id().clone();
    let mut terms = Vec::new();
    for _ in 0..TERMS {
        terms.push(g.framed(&to, "quick").await.1);
    }
    let minted = crate::store::scan_kv_prefix(&g.ctx().kv_state, "call/").len();
    assert!(until(|| crate::store::scan_kv_prefix(&p.ctx().kv_state, "call/").len() >= minted, Duration::from_secs(60)).await, "the mints' records reached the provider");
    let gate = Arc::new(tokio::sync::Semaphore::new(0));
    call_cancel::test_hooks::HOLD_SERVE.pin().insert(to.to_string(), Arc::clone(&gate));
    let (served, drops, attempts) = (call_cancel::test_hooks::served(&to), p.ctx().signal_handlers.handler_drops(), forwards(&g)["attempts"].as_u64().unwrap_or(0));
    let cancels: Vec<_> = terms.iter().cloned().map(|t| {
        let g = Arc::clone(&g);
        tokio::spawn(async move { g.a.cancel_call(&t).await })
    }).collect();
    for c in cancels {
        let r = tokio::time::timeout(Duration::from_secs(60), c).await.expect("a cancel is answered").unwrap().expect("recorded");
        assert_eq!(r.class, CancelClass::DeliveryUnknown, "the provider takes nothing: no answer, never a negative");
    }
    let sent = forwards(&g)["attempts"].as_u64().unwrap_or(0) - attempts;
    let lost = p.ctx().signal_handlers.handler_drops() - drops;
    // At most four each by the receipt; a fifth (7.5 s) only for a cancel that returned late.
    assert!(sent <= 5 * TERMS, "FLAT: {sent} attempts by the receipts, four each at most ({}): {}", 4 * TERMS, forwards(&g));
    assert!(lost <= TERMS, "the channel lost {lost} of {sent}");
    gate.add_permits(1 << 20);
    let f = &g.ctx().call_issuer.cancel_forwards;
    assert!(until(|| f.answered_after_receipt.load(Ordering::Relaxed) >= TERMS, Duration::from_secs(60)).await, "every forward was answered: {}", forwards(&g));
    assert_eq!(f.unanswered.load(Ordering::Relaxed), 0, "{}", forwards(&g));
    assert_eq!(call_cancel::test_hooks::served(&to) - served, TERMS, "one frame served per forward; its re-sends answered from it: {}", forwards(&p));
    // Waited for (#929): a queued re-send taken after the last forward's answer is counted after that answer arrived.
    assert!(until(|| repeats(&p).0 >= 1, Duration::from_secs(10)).await, "the queued re-sends were answered as repeats: {}", forwards(&p));
    call_cancel::test_hooks::HOLD_SERVE.pin().remove(&to.to_string());
    g.a.shutdown().await;
    p.a.shutdown().await;
    let _ = std::fs::remove_dir_all(&cert_dir);
}

/// Emit `framed` from `from` to `to` under the correlation nonce `nonce`, by the shared path, answered to nobody: a
/// test reads what the provider did from its counters.
fn emit_raw(from: &super::TaskCtx, to: &NodeId, nonce: u64, framed: &Bytes) {
    let mut buf = Vec::with_capacity(8 + framed.len());
    buf.extend_from_slice(&nonce.to_le_bytes());
    buf.extend_from_slice(framed);
    super::helpers::emit_signal(from, Arc::from(CANCEL_RPC_KIND), crate::signal::SignalScope::Individual(to.clone()), Bytes::from(buf));
}

/// **#869's review, M1: a frame the cancel's own check refuses does not occupy the exact-repeat set.** A member's own
/// signed envelope carrying the gateway's checkpoint verifies at the receive boundary and is refused by `admit`
/// (`cancel_not_from_issuer`): the set holds nothing more, and the same bytes again are not answered from it. The
/// gateway's own frame, accepted, is held. Seen failing first with #869's first head's order planted back (the frame
/// remembered at the receive boundary, before `admit`): the set held one more after the refusal.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_frame_the_cancel_check_refuses_does_not_occupy_the_set() {
    let (g, p, cert_dir) = pair_on_own_runtimes(Opts { mint: true, ..Opts::default() }).await;
    let to = p.a.node_id().clone();
    let (_, term) = g.framed(&to, "quick").await;
    let revoking = call_issuer::test_sign_checkpoint(g.ctx(), &term, 2, g.now(), true);
    let set = &p.ctx().call_issuer.cancel_forwards.repeats;
    let held = set.held();
    let junk = signed_once(p.ctx(), &to, &revoking);
    let refused = send_framed(p.ctx(), &to, &junk).await.expect("refused, by name");
    assert_eq!(refused["reason"], "cancel_not_from_issuer", "{refused}");
    assert_eq!(set.held(), held, "the refused frame occupies nothing");
    let genuine = signed_once(g.ctx(), &to, &revoking);
    send_framed(g.ctx(), &to, &genuine).await.expect("answered");
    assert_eq!(set.held(), held + 1, "the accepted frame is held");
    g.a.shutdown().await;
    p.a.shutdown().await;
    let _ = std::fs::remove_dir_all(&cert_dir);
}

/// **#869's review, M2: no nonce is answered twice, and an entry answers no more than its nonce cap.** The gateway's
/// frame is answered (awaited, so its answer is recorded before any repeat: a repeat arriving earlier would join it, and
/// past eight waiters be dropped — PR CI's first run); the same bytes under 31 new nonces are answered from the set (32
/// in all, the cap);
/// a 33rd new nonce is dropped unanswered, and so is the same again; a nonce already answered is a late duplicate,
/// never answered twice. Seen failing first with #869's first head's rule planted back (past the cap, a nonce not
/// recorded and answered): 33 answered, none dropped.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_entry_answers_no_nonce_twice_and_no_more_than_its_cap() {
    let (g, p, cert_dir) = pair_on_own_runtimes(Opts { mint: true, ..Opts::default() }).await;
    let to = p.a.node_id().clone();
    let (_, term) = g.framed(&to, "quick").await;
    let revoking = call_issuer::test_sign_checkpoint(g.ctx(), &term, 2, g.now(), true);
    let framed = signed_once(g.ctx(), &to, &revoking);
    let served = call_cancel::test_hooks::served(&to);
    send_framed(g.ctx(), &to, &framed).await.expect("the lead is answered");
    let cap = super::exact_repeats::MAX_NONCES_PER_ENTRY as u64;
    for n in 2..=cap {
        emit_raw(g.ctx(), &to, n, &framed);
    }
    assert!(until(|| repeats(&p).0 == cap - 1, Duration::from_secs(10)).await, "the cap's nonces answered: {}", forwards(&p));
    let late = p.a.system_stats().control_late_duplicates;
    emit_raw(g.ctx(), &to, 1_000, &framed);
    emit_raw(g.ctx(), &to, 1_000, &framed);
    assert!(until(|| repeats(&p).1 == 2, Duration::from_secs(10)).await, "past the cap, dropped unanswered: {}", forwards(&p));
    emit_raw(g.ctx(), &to, 5, &framed);
    assert!(until(|| p.a.system_stats().control_late_duplicates == late + 1, Duration::from_secs(10)).await, "a nonce answered already is a late duplicate");
    assert_eq!(repeats(&p), (cap - 1, 2), "nothing more answered: {}", forwards(&p));
    assert_eq!(call_cancel::test_hooks::served(&to), served + 1, "and nothing served");
    g.a.shutdown().await;
    p.a.shutdown().await;
    let _ = std::fs::remove_dir_all(&cert_dir);
}

/// **#869's review, M3: a foreign sender's replay is counted as dropped, before it is read as a twin.** The gateway's
/// frame is answered under nonce 7; the same bytes and nonce sent from the provider's own address (not the envelope's
/// `via`) are `provider_exact_repeats_unanswered`, not `control_late_duplicates`. Seen failing first with #869's first
/// head's order planted back (the twin check first): nothing counted dropped.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_foreign_senders_replay_is_dropped_before_it_is_read_as_a_twin() {
    let (g, p, cert_dir) = pair_on_own_runtimes(Opts { mint: true, ..Opts::default() }).await;
    let to = p.a.node_id().clone();
    let (_, term) = g.framed(&to, "quick").await;
    let revoking = call_issuer::test_sign_checkpoint(g.ctx(), &term, 2, g.now(), true);
    let framed = signed_once(g.ctx(), &to, &revoking);
    let served = call_cancel::test_hooks::served(&to);
    emit_raw(g.ctx(), &to, 7, &framed);
    assert!(until(|| call_cancel::test_hooks::served(&to) == served + 1, Duration::from_secs(10)).await, "the lead was served");
    let late = p.a.system_stats().control_late_duplicates;
    emit_raw(p.ctx(), &to, 7, &framed);
    assert!(until(|| repeats(&p).1 == 1, Duration::from_secs(10)).await, "dropped as from another sender: {}", forwards(&p));
    assert_eq!(p.a.system_stats().control_late_duplicates, late, "not read as a twin");
    g.a.shutdown().await;
    p.a.shutdown().await;
    let _ = std::fs::remove_dir_all(&cert_dir);
}

/// RUSTSEC-2026-0650's payload, as `http_tests`' `raw_value_token_nesting` builds it: `layers` objects keyed
/// `$serde_json::private::RawValue`, each holding the next as a string inside 120 brackets.
fn raw_value_nesting(layers: usize) -> String {
    let mut nested = "1".to_string();
    for _ in 0..layers {
        let text = format!("{}{nested}{}", "[".repeat(120), "]".repeat(120)).replace('\\', "\\u005c").replace('"', "\\u0022");
        nested = format!(r#"{{"$serde_json::private::RawValue":"{text}"}}"#);
    }
    nested
}

/// **RUSTSEC-2026-0650 at a mesh door, not only the gateway's** (#934's review, M1). Every node serves the
/// cancel-forward, and `call_cancel::admit` parses the request's payload into `serde_json::Value` before it verifies
/// who sent it — so any peer that can reach the gossip port (in the default plaintext posture, anyone) can send the
/// advisory's payload (1.7 MB, under `MAX_FRAME_BYTES`) as an RPC. The receiving node must refuse it as not JSON and
/// stay up. A stack overflow aborts the process, so the pair runs in a child: this test binary re-run on
/// [`child_sends_deeply_nested_raw_value_json_over_the_mesh`], waited on for at most two minutes and killed by PID
/// past that. Seen failing first on serde_json 1.0.143: the child aborted (`has overflowed its stack`).
#[test]
fn deeply_nested_raw_value_json_at_the_cancel_forward_is_refused_not_a_crash() {
    use std::process::{Command, Stdio};
    let name = format!("{}::child_sends_deeply_nested_raw_value_json_over_the_mesh", module_path!().trim_start_matches("mycelium::"));
    let child = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", &name, "--nocapture", "--test-threads=1"])
        .env("MYCELIUM_DEEP_JSON_MESH", "1")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn the child");
    let pid = child.id();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || { let _ = tx.send(child.wait_with_output()); });
    let out = match rx.recv_timeout(Duration::from_secs(120)) {
        Ok(out) => out.expect("wait for the child"),
        Err(_) => {
            let _ = Command::new("kill").args(["-9", &pid.to_string()]).status();
            panic!("the child did not finish within 120 s (killed, pid {pid})");
        }
    };
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "the child must exit cleanly, not crash: {:?}\nstdout:\n{stdout}\nstderr:\n{stderr}", out.status);
    assert!(stdout.contains("deep-json-mesh: refused malformed"), "the child ran the request: {stdout}");
}

/// The child half of the test above: two plaintext nodes, A bootstrapping to B; A sends the payload to B's
/// cancel-forward. A no-op unless the parent set the variable.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn child_sends_deeply_nested_raw_value_json_over_the_mesh() {
    if std::env::var("MYCELIUM_DEEP_JSON_MESH").is_err() {
        return;
    }
    use crate::test_util::alloc_port;
    use crate::{GossipAgent, GossipConfig};
    let (pa, pb) = (alloc_port(), alloc_port());
    let (na, nb) = (NodeId::new("127.0.0.1", pa).unwrap(), NodeId::new("127.0.0.1", pb).unwrap());
    let mut cb = GossipConfig::default();
    cb.bind_port = pb;
    let b = GossipAgent::new(nb.clone(), cb);
    b.start().await.unwrap();
    let mut ca = GossipConfig::default();
    ca.bind_port = pa;
    ca.bootstrap_peers = vec![nb.clone()];
    let a = GossipAgent::new(na.clone(), ca);
    a.start().await.unwrap();
    assert!(until(|| a.peers().contains(&nb) && b.peers().contains(&na), Duration::from_secs(15)).await, "A and B never connected");

    let body = raw_value_nesting(400);
    assert!(body.len() < mycelium_core::framing::MAX_KV_WRITE_BYTES, "fits a frame: {}", body.len());
    let reply = super::rpc::rpc_call_ctx(&a.task_ctx, nb.clone(), Arc::from(CANCEL_RPC_KIND), Bytes::from(body), Duration::from_secs(30))
        .await
        .expect("B answers");
    let v: serde_json::Value = serde_json::from_slice(&reply).unwrap();
    assert_eq!((v["class"].as_str(), v["reason"].as_str()), (Some("refused"), Some("malformed")), "{v}");
    // B is still up: it answers the next request too.
    let again = super::rpc::rpc_call_ctx(&a.task_ctx, nb.clone(), Arc::from(CANCEL_RPC_KIND), Bytes::from_static(b"{}"), Duration::from_secs(10))
        .await
        .expect("B answers again");
    assert!(!again.is_empty());
    println!("deep-json-mesh: refused malformed");
    a.shutdown().await;
    b.shutdown().await;
}

// ── #956: a stop the provider no longer keeps is never read as a completion ─────────────────────────────────────

/// The term minted by `call`, the one `issued_terms` gains while it runs.
async fn term_of<F: std::future::Future>(g: &N, call: F) -> (String, F::Output) {
    let before: std::collections::HashSet<String> = g.ctx().call_issuer.issued_terms().into_iter().collect();
    let out = call.await;
    let term = g.ctx().call_issuer.issued_terms().into_iter().find(|t| !before.contains(t)).expect("a term was minted");
    (term, out)
}

/// **#956, the provider: a stop it no longer keeps is answered `forgotten`, never `not_running`; a call that finished
/// on its own is still `not_running`.** A client's `slow` call is cancelled and stopped at the provider (`stopped`), and
/// the provider then evicts its stop records (`evict_stop_records`, as 1 024 newer stops would). A `quick` call admitted
/// after that eviction completes on its own: a forward of its term is `not_running` — no record pushed since it was
/// registered has aged out, so the provider knows. The stopped call's term forwarded again is `forgotten`: the provider
/// saw the call and holds no record of how it ended. Seen failing first on 619a3752 with the fix planted out
/// (`call_stop_may_be_forgotten` answering `false`, `read_repeat` returning its class): the stopped call was answered `not_running`.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_provider_that_evicted_a_stop_answers_forgotten_never_not_running() {
    let (g, p, cert_dir) = pair_on_own_runtimes(Opts { mint: true, ..Opts::default() }).await;
    let g = Arc::new(g);
    let g2 = Arc::clone(&g);
    let answered = tokio::spawn(async move { g2.client_call("slow").await });
    p.running(1).await;
    p.began(1).await;
    let slow = g.ctx().call_issuer.issued_terms().pop().expect("minted");
    assert_eq!(g.a.cancel_call(&slow).await.expect("recorded").class, CancelClass::Stopped);
    let _ = tokio::time::timeout(Duration::from_secs(10), answered).await.expect("the client is answered");
    p.running(0).await;
    let revoking = |term: &str| call_issuer::test_sign_checkpoint(g.ctx(), term, 2, g.now(), true);
    assert_eq!(forward_from(g.ctx(), p.a.node_id(), &revoking(&slow)).await["class"], "stopped", "kept: answered from the record");
    p.authority.evict_stop_records();

    let (quick, reply) = term_of(&g, g.client_call("quick")).await;
    assert!(reply.get("result").is_some(), "the quick call completed: {reply}");
    p.running(0).await;
    let v = forward_from(g.ctx(), p.a.node_id(), &revoking(&quick)).await;
    assert_eq!(v["class"], "not_running", "evicted before it was registered: the provider still knows it finished on its own: {v}");

    let v = forward_from(g.ctx(), p.a.node_id(), &revoking(&slow)).await;
    assert_eq!(v["class"], "forgotten", "the stop aged out: not known, never 'finished on its own': {v}");
    g.a.shutdown().await;
    p.a.shutdown().await;
    let _ = std::fs::remove_dir_all(&cert_dir);
}

/// **#956, `GossipAgent::cancel_call`: a repeated cancel's `not_running` is `Forgotten`, from a provider of either
/// kind; a first forward's stands.** The `slow` call is cancelled (`Stopped`) and the provider evicts its stop records.
/// Cancelled again, the receipt is `Forgotten` — the provider's own answer; cancelled a third time with the provider
/// answering as one that predates `forgotten` (`not_running`), the gateway reads it `Forgotten` too: the term was
/// revoked before this cancel, so the earlier forward may have stopped the work. A `quick` call that completed on its own
/// and is cancelled once is `NotRunning`. Seen failing first on 619a3752 with the fix planted out (`call_stop_may_be_forgotten` answering `false`, `read_repeat` returning its class): the second
/// and third receipts were `NotRunning`.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_repeated_cancel_call_after_the_stop_was_evicted_is_forgotten_never_not_running() {
    let (g, p, cert_dir) = pair_on_own_runtimes(Opts { mint: true, persist: true, ..Opts::default() }).await;
    let g = Arc::new(g);
    let g2 = Arc::clone(&g);
    let answered = tokio::spawn(async move { g2.client_call("slow").await });
    p.running(1).await;
    p.began(1).await;
    let slow = g.ctx().call_issuer.issued_terms().pop().expect("minted");
    assert_eq!(g.a.cancel_call(&slow).await.expect("recorded").class, CancelClass::Stopped);
    let _ = tokio::time::timeout(Duration::from_secs(10), answered).await.expect("the client is answered");
    p.running(0).await;
    p.authority.evict_stop_records();
    let again = g.a.cancel_call(&slow).await.expect("idempotent");
    assert_eq!(again.class, CancelClass::Forgotten, "the provider no longer keeps the stop: {again:?}");
    call_cancel::test_hooks::ANSWER_AS_PREDATING.pin().insert(p.a.node_id().to_string(), ());
    let third = g.a.cancel_call(&slow).await.expect("idempotent");
    call_cancel::test_hooks::ANSWER_AS_PREDATING.pin().remove(&p.a.node_id().to_string());
    assert_eq!(third.class, CancelClass::Forgotten, "a predating provider's not_running to a repeat is not read as a completion: {third:?}");
    assert_eq!(stat(&g, "receipts", "forgotten"), 2);

    let (quick, _) = term_of(&g, g.client_call("quick")).await;
    p.running(0).await;
    let once = g.a.cancel_call(&quick).await.expect("recorded");
    assert_eq!(once.class, CancelClass::NotRunning, "a first forward's not_running stands: {once:?}");
    g.a.shutdown().await;
    p.a.shutdown().await;
    let _ = std::fs::remove_dir_all(&cert_dir);
}

/// **#956, a re-send within one forward: its `not_running` is `Forgotten`.** A `quick` call completes on its own; its
/// cancel's first send is dropped before it leaves (`DROP_FIRST_SENDS`), and the re-send is answered `not_running`. The
/// gateway cannot tell that from an earlier attempt that reached the provider, stopped the work and lost its answer, so
/// the receipt is `Forgotten` — the cost of the rule is that a completion seen only on a re-send reads as not known.
/// Seen failing first on 619a3752 with the fix planted out (`read_repeat` returning its class): the receipt was `NotRunning`.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_not_running_answered_to_a_re_send_is_forgotten() {
    let (g, p, cert_dir) = pair_on_own_runtimes(Opts { mint: true, persist: true, ..Opts::default() }).await;
    let (quick, _) = term_of(&g, g.client_call("quick")).await;
    p.running(0).await;
    call_cancel::test_hooks::DROP_FIRST_SENDS.pin().insert(g.a.node_id().to_string(), Arc::new(std::sync::atomic::AtomicU32::new(1)));
    let receipt = g.a.cancel_call(&quick).await.expect("recorded");
    call_cancel::test_hooks::DROP_FIRST_SENDS.pin().remove(&g.a.node_id().to_string());
    assert_eq!(receipt.class, CancelClass::Forgotten, "{receipt:?}");
    assert_eq!(forwards(&g)["answered_on_retry"].as_u64(), Some(1), "{}", forwards(&g));
    g.a.shutdown().await;
    p.a.shutdown().await;
    let _ = std::fs::remove_dir_all(&cert_dir);
}

/// #956's scenario at `/a2a`, with the provider answering as `predating` says.
#[cfg(feature = "a2a")]
async fn a2a_stop_evicted_then_cancelled_again(predating: bool) {
    let (g, p, cert_dir) = pair_on_own_runtimes(Opts { mint: true, no_journal: true, more_doors: true, ..Opts::default() }).await;
    assert!(until(|| crate::store::scan_kv_prefix(&g.ctx().kv_state, "cap/").iter().any(|(k, _)| k.contains("depot")), Duration::from_secs(20)).await, "the gateway sees the skill");
    let g = Arc::new(g);
    let _bound = bound(&g, NOT_THIS_TESTS_BOUND_MS); // §9 O17: the bound is not this test's subject
    let g2 = Arc::clone(&g);
    let send = serde_json::json!({"id": "t-1", "skillId": "depot/dispatch", "message": {"role": "user", "parts": [{"type": "text", "text": "go"}]}});
    let answered = tokio::spawn(async move { a2a(&g2, "alice-secret", "tasks/send", send).await });
    p.running(1).await;
    // 1–2. The first cancel's forward stops the skill and its answer is lost: the send's answer (the stop's text) is
    // parked, the outcome unknown, the task kept.
    let held = call_issuer::test_hooks::hold_revoke_writes(g.a.node_id());
    call_cancel::test_hooks::LOSE_FORWARD_ANSWER.pin().insert(g.a.node_id().to_string(), ());
    let g2 = Arc::clone(&g);
    let cancel = tokio::spawn(async move { a2a(&g2, "alice-secret", "tasks/cancel", serde_json::json!({"id": "t-1"})).await });
    assert!(until(|| held.reached() == 1, Duration::from_secs(10)).await, "the cancel reached its durable write");
    p.running(0).await;
    assert_eq!(p.finished.load(Ordering::SeqCst), 0, "the provider stopped the skill");
    assert!(until(|| stat(&g, "receipts", "delivery_unknown") == 1, Duration::from_secs(10)).await, "the forward's answer was lost");
    held.release(1);
    let v = tokio::time::timeout(Duration::from_secs(15), cancel).await.expect("the cancel is answered").unwrap();
    call_cancel::test_hooks::LOSE_FORWARD_ANSWER.pin().remove(&g.a.node_id().to_string());
    assert_delivery_unknown(&v); // outcome unknown (#1028's review, M1)
    let sent = tokio::time::timeout(Duration::from_secs(10), answered).await.expect("the send is answered").unwrap();
    assert_eq!(sent["error"]["code"], -32603, "{sent}");
    drop(held);
    // 3. The provider evicts the stop's record.
    p.authority.evict_stop_records();
    if predating {
        call_cancel::test_hooks::ANSWER_AS_PREDATING.pin().insert(p.a.node_id().to_string(), ());
    }
    // 4–5. A second cancel forwards again; the provider holds no record of the stop.
    let v = a2a(&g, "alice-secret", "tasks/cancel", serde_json::json!({"id": "t-1"})).await;
    call_cancel::test_hooks::ANSWER_AS_PREDATING.pin().remove(&p.a.node_id().to_string());
    assert_delivery_unknown(&v); // a stop the provider forgot is not known, never 'task already completed' (M1)
    let v = a2a(&g, "alice-secret", "tasks/get", serde_json::json!({"id": "t-1"})).await;
    let state = v["result"]["status"]["state"].as_str().unwrap_or_default().to_string();
    assert!(state == "submitted" || state == "working", "kept as it stood, for another cancel: {v}");
    assert!(!v.to_string().contains("stopped"), "the stop's text is no result: {v}");
    assert_eq!(stat(&g, "receipts", "forgotten"), 1, "the second forward's answer, read as not known");
    g.a.shutdown().await;
    p.a.shutdown().await;
    let _ = std::fs::remove_dir_all(&cert_dir);
}

/// **#956 at `/a2a`: a repeated `tasks/cancel` that meets a provider which evicted the stop's record never reads the
/// stopped task as `completed`.** The issue's scenario: the first cancel's forward stops the skill and its answer is lost
/// (task kept, `-32603`); the provider evicts its stop records; a second cancel forwards again and the provider answers
/// `forgotten`. The task is kept and the cancel answers delivery-unknown (`-32603` before #1028's review, M1); `tasks/get` holds no `completed` and no stop text. Seen
/// failing first on 619a3752 with the fix planted out (`call_stop_may_be_forgotten` answering `false`, `read_repeat` returning its class): the second cancel answered `-32002` *"task already
/// completed"* and `tasks/get` read `completed` with "stopped: authority lapsed".
#[cfg(feature = "a2a")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a2a_a_repeated_cancel_after_the_stop_was_evicted_is_unknown_never_completed() {
    a2a_stop_evicted_then_cancelled_again(false).await;
}

/// **#956 at `/a2a`, against a provider that predates `forgotten`:** the same scenario, the provider answering the
/// second forward `not_running`. The gateway reads a repeated forward's `not_running` as not known, so the task is kept
/// and the cancel answers delivery-unknown (`-32603` before #1028's review, M1). Seen failing first on 619a3752 with the fix planted out (`call_stop_may_be_forgotten` answering `false`, `read_repeat` returning its class): `-32002` *"task already completed"*.
#[cfg(feature = "a2a")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a2a_a_repeated_cancel_against_a_predating_provider_is_unknown_never_completed() {
    a2a_stop_evicted_then_cancelled_again(true).await;
}

// ── §9 O17: a cancel's answer is bounded; past the bound it is `DeliveryUnknown` ─────────────────────────────────

/// A pair with the skill `depot/dispatch` seen at the gateway and Alice's send of task `id` (`text` its message)
/// running at the provider; returns the gateway, the provider, the send's task and the certificate directory.
#[cfg(feature = "a2a")]
async fn a2a_running(id: &str, text: &str) -> (Arc<N>, N, tokio::task::JoinHandle<serde_json::Value>, std::path::PathBuf) {
    let (g, p, cert_dir) = pair_on_own_runtimes(Opts { mint: true, no_journal: true, more_doors: true, ..Opts::default() }).await;
    assert!(until(|| crate::store::scan_kv_prefix(&g.ctx().kv_state, "cap/").iter().any(|(k, _)| k.contains("depot")), Duration::from_secs(20)).await, "the gateway sees the skill");
    let g = Arc::new(g);
    let g2 = Arc::clone(&g);
    let send = serde_json::json!({"id": id, "skillId": "depot/dispatch", "message": {"role": "user", "parts": [{"type": "text", "text": text}]}});
    let answered = tokio::spawn(async move { a2a(&g2, "alice-secret", "tasks/send", send).await });
    p.running(1).await;
    (g, p, answered, cert_dir)
}

/// `tasks/cancel` of `id` at `g`, on a task of its own.
#[cfg(feature = "a2a")]
fn cancel_task(g: &Arc<N>, id: &str) -> tokio::task::JoinHandle<serde_json::Value> {
    let (g2, id) = (Arc::clone(g), id.to_string());
    tokio::spawn(async move { a2a(&g2, "alice-secret", "tasks/cancel", serde_json::json!({"id": id})).await })
}

/// The answer at the bound: a JSON-RPC result, the task as it stands (never `canceled`), marked delivery-unknown.
#[cfg(feature = "a2a")]
fn assert_delivery_unknown(v: &serde_json::Value) {
    assert!(v.get("error").is_none(), "a result, never an error (a timeout is never a negative): {v}");
    let state = v["result"]["status"]["state"].as_str().unwrap_or_default();
    assert!(state == "submitted" || state == "working", "the task as it stands, never canceled: {v}");
    assert_eq!(v["result"]["metadata"]["mycelium"]["cancel"], "delivery_unknown", "{v}");
}

fn door_stat(n: &N, field: &str) -> u64 {
    forwards(n)[field].as_u64().unwrap_or(0)
}

/// **§9 O17, promises 1, 2 and 6: a cancel whose record is held past the bound answers delivery-unknown within the
/// bound of its request.** Alice's skill runs; the gateway's revoke write is held at its gate (`hold_revoke_writes`);
/// the bound is 1 s. Her `tasks/cancel` is answered while the write is still held — a JSON-RPC result, the task as it
/// stood, `metadata.mycelium.cancel = "delivery_unknown"`, counted — and nothing is yet in the gateway's KV. Released,
/// the write lands and the task reads `canceled`. Seen failing first with the door's wait planted back to unbounded
/// (`settled_by` given no deadline, as before §9 O17): the cancel was not answered while the write was held.
#[cfg(feature = "a2a")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_cancel_whose_record_is_held_past_the_bound_answers_delivery_unknown() {
    let (g, p, answered, cert_dir) = a2a_running("t-b", "go").await;
    let _bound = bound(&g, 1_000);
    let term = g.ctx().call_issuer.issued_terms().pop().expect("minted");
    let held = call_issuer::test_hooks::hold_revoke_writes(g.a.node_id());
    let asked = std::time::Instant::now();
    let v = tokio::time::timeout(Duration::from_secs(5), cancel_task(&g, "t-b")).await.expect("answered within the bound, the write held").unwrap();
    eprintln!("§9 O17: answered {:?} after the request, the write held", asked.elapsed());
    assert_delivery_unknown(&v);
    assert!(asked.elapsed() >= Duration::from_millis(1_000), "not before the bound: the write had its chance");
    assert_eq!(held.reached(), 1, "the write is still held");
    assert_eq!(call_issuer::test_hooks::durable_around_a_late_reassertion(g.ctx(), &term), (Some((2, 1)), Some((2, 1))), "held as issued, not yet on disk, and a re-assertion is no durable write (the KV may hold the revoke before its sync, K1)");
    assert_eq!(door_stat(&g, "door_answers_delivery_unknown"), 1, "counted");
    held.release(1);
    let sent = tokio::time::timeout(Duration::from_secs(15), answered).await.expect("the send is answered").unwrap();
    assert_eq!(sent["result"]["status"]["state"], "canceled", "the write landed and decided: {sent}");
    let v = a2a(&g, "alice-secret", "tasks/get", serde_json::json!({"id": "t-b"})).await;
    assert_eq!(v["result"]["status"]["state"], "canceled", "{v}");
    drop(held);
    g.a.shutdown().await;
    p.a.shutdown().await;
    let _ = std::fs::remove_dir_all(&cert_dir);
}

/// **§9 O17, promise 5: after the bound, the released revoke is applied and gossiped.** As above, answered at the bound
/// while the write is held; then the gate is released: the revoking checkpoint is durable and stands in the gateway's KV, not
/// merely synced — and the provider's KV receives it by gossip. Seen failing first with the write planted under the
/// request with a timeout that drops it (`decide_cancel` raced against the bound in place of its own task): the
/// gateway's KV kept the first checkpoint.
#[cfg(feature = "a2a")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn after_the_bound_the_released_revoke_is_applied_and_gossiped() {
    let (g, p, answered, cert_dir) = a2a_running("t-g", "go").await;
    let _bound = bound(&g, 1_000);
    let term = g.ctx().call_issuer.issued_terms().pop().expect("minted");
    let cp = call_checkpoint_key(&g.gateway(), &term);
    let seq = |n: &N| n.kv(&cp).and_then(|b| serde_json::from_slice::<SignedRevocationCheckpoint>(&b).ok()).map_or(0, |c| c.checkpoint.seq);
    let held = call_issuer::test_hooks::hold_revoke_writes(g.a.node_id());
    let v = tokio::time::timeout(Duration::from_secs(5), cancel_task(&g, "t-g")).await.expect("answered within the bound").unwrap();
    assert_delivery_unknown(&v);
    assert_eq!(call_issuer::test_hooks::durable_around_a_late_reassertion(g.ctx(), &term), (Some((2, 1)), Some((2, 1))), "held as issued, not yet on disk, and a re-assertion is no durable write (the KV may hold the revoke before its sync, K1)");
    // The re-assertion's record carries the same bytes as the released write's, which finds them there and writes nothing more. So it is the durable
    // sequence that tells the released write, and the KV that the cancel stands at both.
    held.release(1);
    assert!(until(|| call_issuer::test_hooks::seq_and_durable_seq(g.ctx(), &term) == Some((2, 2)), Duration::from_secs(10)).await, "the released write is on disk");
    assert!(until(|| seq(&g) == 2, Duration::from_secs(10)).await, "the cancel stands in the gateway's KV");
    assert!(until(|| seq(&p) == 2, Duration::from_secs(10)).await, "and reaches the provider");
    let _ = tokio::time::timeout(Duration::from_secs(15), answered).await.expect("the send is answered");
    drop(held);
    g.a.shutdown().await;
    p.a.shutdown().await;
    let _ = std::fs::remove_dir_all(&cert_dir);
}

/// **§9 O17, promise 1: the bound covers a parked send's wait for the forward's answer.** Alice's skill runs; the
/// forward's answers are lost (`LOSE_FORWARD_ANSWER`), so a parked send is decided only once the forward's receipt
/// settles, 5 s after it left. The revoke write is held until the stop the forward caused has parked the send's answer,
/// then released; the bound is 3 s. The cancel is answered delivery-unknown before the forward's receipt has settled —
/// the parked wait did not hold it. Seen failing first with the door's wait planted back to unbounded: answered
/// `-32603` after the forward's 6 s.
#[cfg(feature = "a2a")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_parked_send_is_answered_within_the_bound() {
    let (g, p, answered, cert_dir) = a2a_running("t-p", "go").await;
    let _bound = bound(&g, 3_000);
    let node = g.a.node_id().to_string();
    let held = call_issuer::test_hooks::hold_revoke_writes(g.a.node_id());
    call_cancel::test_hooks::LOSE_FORWARD_ANSWER.pin().insert(node.clone(), ());
    let cancel = cancel_task(&g, "t-p");
    assert!(until(|| held.reached() == 1, Duration::from_secs(10)).await, "the cancel reached its durable write");
    assert!(until(|| call_cancel::test_hooks::PARKED_TASKS.pin().contains("t-p"), Duration::from_secs(10)).await, "the stop's answer is parked");
    held.release(1);
    let v = tokio::time::timeout(Duration::from_secs(10), cancel).await.expect("the cancel is answered").unwrap();
    let receipts_settled = stat(&g, "receipts", "delivery_unknown");
    // The answers stay lost until the send is answered: a re-send's answer would decide the parked send (§9 O13).
    let sent = tokio::time::timeout(Duration::from_secs(15), answered).await.expect("the send is answered").unwrap();
    call_cancel::test_hooks::LOSE_FORWARD_ANSWER.pin().remove(&node);
    assert_delivery_unknown(&v);
    assert_eq!(receipts_settled, 0, "answered before the forward's receipt settled: the parked wait is inside the bound");
    assert_eq!(sent["error"]["code"], -32603, "the outcome stayed unknown, and the send reads it so: {sent}");
    drop(held);
    g.a.shutdown().await;
    p.a.shutdown().await;
    let _ = std::fs::remove_dir_all(&cert_dir);
}

/// **§9 O17, promise 3: a send completing during the background write is decided once.** The skill `soon` completes on
/// its own in 2 s; the revoke write is held and the forward held back; the bound is 1 s. The cancel is answered at the
/// bound, delivery-unknown. The skill completes; its send's answer parks and **waits** — the guard moved with the write,
/// not with the answered request. The forward is let through (`not_running`) and the write released: the background
/// task records the completion, and the send, a repeat cancel and `tasks/get` all read it — `completed`, `-32002`,
/// `completed` with the skill's result. Seen failing first two ways: with the door's wait planted back to unbounded (not
/// answered at the bound), and with the guard planted to drop when the background task starts (the send answered
/// `-32603` while the write was held, and the record then said `completed`).
#[cfg(feature = "a2a")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_send_completing_during_the_background_write_is_decided_once() {
    let (g, p, answered, cert_dir) = a2a_running("t-s", "soon").await;
    let _bound = bound(&g, 1_000);
    let node = g.a.node_id().to_string();
    let held = call_issuer::test_hooks::hold_revoke_writes(g.a.node_id());
    let forward = Arc::new(tokio::sync::Semaphore::new(0));
    call_cancel::test_hooks::HOLD_FORWARD.pin().insert(node.clone(), Arc::clone(&forward));
    let v = tokio::time::timeout(Duration::from_secs(5), cancel_task(&g, "t-s")).await.expect("answered within the bound").unwrap();
    assert_delivery_unknown(&v);
    assert!(until(|| p.finished.load(Ordering::SeqCst) == 1, Duration::from_secs(10)).await, "the skill finished on its own");
    assert!(until(|| call_cancel::test_hooks::PARKED_TASKS.pin().contains("t-s"), Duration::from_secs(10)).await, "the send's answer is parked");
    assert!(!answered.is_finished(), "the send waits for the background write's decision (ER26)");
    forward.add_permits(1);
    assert!(until(|| stat(&g, "receipts", "not_running") == 1, Duration::from_secs(10)).await, "the provider answered the forward not_running");
    held.release(1);
    let sent = tokio::time::timeout(Duration::from_secs(15), answered).await.expect("the send is answered").unwrap();
    call_cancel::test_hooks::HOLD_FORWARD.pin().remove(&node);
    forward.close();
    assert_eq!(sent["result"]["status"]["state"], "completed", "{sent}");
    let v = a2a(&g, "alice-secret", "tasks/cancel", serde_json::json!({"id": "t-s"})).await;
    assert_eq!(v["error"]["code"], -32002, "a repeat reads the same record: {v}");
    let v = a2a(&g, "alice-secret", "tasks/get", serde_json::json!({"id": "t-s"})).await;
    assert_eq!(v["result"]["status"]["state"], "completed", "{v}");
    assert!(v.to_string().contains("dispatched"), "the skill's own result: {v}");
    drop(held);
    g.a.shutdown().await;
    p.a.shutdown().await;
    let _ = std::fs::remove_dir_all(&cert_dir);
}

/// **§9 O17, promise 4: a repeat cancel after the write lands returns `canceled`.** Answered delivery-unknown at a 1 s
/// bound while the write is held; released, the background task records `canceled`; the same cancel again is answered
/// `canceled`. Seen failing first with the door's wait planted back to unbounded: the first cancel was not answered at
/// the bound.
#[cfg(feature = "a2a")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_repeat_cancel_after_the_write_lands_returns_canceled() {
    let (g, p, answered, cert_dir) = a2a_running("t-l", "go").await;
    let _bound = bound(&g, 1_000);
    let held = call_issuer::test_hooks::hold_revoke_writes(g.a.node_id());
    let v = tokio::time::timeout(Duration::from_secs(5), cancel_task(&g, "t-l")).await.expect("answered within the bound").unwrap();
    assert_delivery_unknown(&v);
    held.release(1);
    let sent = tokio::time::timeout(Duration::from_secs(15), answered).await.expect("the send is answered").unwrap();
    assert_eq!(sent["result"]["status"]["state"], "canceled", "{sent}");
    let v = a2a(&g, "alice-secret", "tasks/cancel", serde_json::json!({"id": "t-l"})).await;
    assert_eq!(v["result"]["status"]["state"], "canceled", "the final state: {v}");
    assert!(v["result"].get("metadata").is_none(), "no marker on a decided answer: {v}");
    assert_eq!(held.reached(), 1, "one write");
    drop(held);
    g.a.shutdown().await;
    p.a.shutdown().await;
    let _ = std::fs::remove_dir_all(&cert_dir);
}

/// **§9 O17, promise 4: a repeat cancel while the write is held joins it and starts no second write** (and ER26's round
/// 1, item 2: the two cancels and the send answer what the one record says). The forward is not sent, the write held,
/// the bound past the test. A first cancel reaches the write; a second joins it (`door_writes_joined`) and reaches no
/// gate. One release lets the one write through: both cancels and the send answer `canceled`, and only one write ever
/// reached the gate. Seen failing first with the join planted out (`CallSink::door_write` always starting a fresh write,
/// as each cancel wrote before §9 O17): the second cancel reached the gate.
#[cfg(feature = "a2a")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_repeat_cancel_while_the_write_is_held_starts_no_second_write() {
    let (g, p, answered, cert_dir) = a2a_running("t-j", "go").await;
    let _bound = bound(&g, NOT_THIS_TESTS_BOUND_MS);
    let node = g.a.node_id().to_string();
    call_cancel::test_hooks::SUPPRESS_FORWARD.pin().insert(node.clone(), ());
    let held = call_issuer::test_hooks::hold_revoke_writes(g.a.node_id());
    let a = cancel_task(&g, "t-j");
    assert!(until(|| held.reached() == 1, Duration::from_secs(10)).await, "the first cancel reached its durable write");
    let b = cancel_task(&g, "t-j");
    let joined = until(|| door_stat(&g, "door_writes_joined") == 1, Duration::from_secs(10)).await;
    let reached = held.reached();
    held.release(1);
    let (a, b) = (tokio::time::timeout(Duration::from_secs(15), a).await, tokio::time::timeout(Duration::from_secs(15), b).await);
    call_cancel::test_hooks::SUPPRESS_FORWARD.pin().remove(&node);
    assert!(joined && reached == 1, "the repeat joined the write in flight (joined {joined}, writes {reached})");
    for v in [a.expect("the first cancel is answered").unwrap(), b.expect("the repeat is answered").unwrap()] {
        assert_eq!(v["result"]["status"]["state"], "canceled", "{v}");
    }
    assert_eq!(held.reached(), 1, "one write, ever");
    p.running(0).await;
    let sent = tokio::time::timeout(Duration::from_secs(15), answered).await.expect("the send is answered").unwrap();
    assert_eq!(sent["result"]["status"]["state"], "canceled", "{sent}");
    drop(held);
    g.a.shutdown().await;
    p.a.shutdown().await;
    let _ = std::fs::remove_dir_all(&cert_dir);
}

/// §9 O17's refused background write: a cancel answered at a 1 s bound while its write is held; a repeat joins the
/// write (its own bound past the test); the gate is released and the disk refuses the write. The repeat is answered
/// the `NotDurable` refusal, `-32603` — an error, told from the bound's result by structure. With `then_fresh`, a
/// further repeat starts a fresh write, which reaches the gate again and records `canceled`.
#[cfg(feature = "a2a")]
async fn a_refused_background_write_then(id: &str, then_fresh: bool) {
    let (g, p, answered, cert_dir) = a2a_running(id, "go").await;
    let bound_1s = bound(&g, 1_000);
    let node = g.a.node_id().to_string();
    let held = call_issuer::test_hooks::hold_revoke_writes(g.a.node_id());
    call_issuer::test_hooks::REFUSE_REVOKE_WRITES.pin().insert(node.clone(), Arc::new(std::sync::atomic::AtomicUsize::new(1)));
    let v = tokio::time::timeout(Duration::from_secs(5), cancel_task(&g, id)).await.expect("answered within the bound").unwrap();
    assert_delivery_unknown(&v);
    drop(bound_1s);
    let _bound = bound(&g, NOT_THIS_TESTS_BOUND_MS);
    let repeat = cancel_task(&g, id);
    assert!(until(|| door_stat(&g, "door_writes_joined") == 1, Duration::from_secs(10)).await, "the repeat joined the write in flight");
    held.release(1);
    let v = tokio::time::timeout(Duration::from_secs(15), repeat).await.expect("the repeat is answered").unwrap();
    call_issuer::test_hooks::REFUSE_REVOKE_WRITES.pin().remove(&node);
    assert_eq!(v["error"]["code"], -32603, "the write's final state: not durable — an error, not the bound's result: {v}");
    assert!(v.get("result").is_none(), "{v}");
    assert_eq!(held.reached(), 1);
    if then_fresh {
        let again = cancel_task(&g, id);
        assert!(until(|| held.reached() == 2, Duration::from_secs(10)).await, "a repeat after NotDurable starts a fresh write");
        held.release(1);
        let v = tokio::time::timeout(Duration::from_secs(15), again).await.expect("answered").unwrap();
        assert_eq!(v["result"]["status"]["state"], "canceled", "{v}");
        let v = a2a(&g, "alice-secret", "tasks/get", serde_json::json!({"id": id})).await;
        assert_eq!(v["result"]["status"]["state"], "canceled", "{v}");
    }
    drop(held);
    answered.abort();
    g.a.shutdown().await;
    p.a.shutdown().await;
    let _ = std::fs::remove_dir_all(&cert_dir);
}

/// **§9 O17, promise 4: a background write the disk refuses is answered `NotDurable` on repeat.** Seen failing first
/// with the door's wait planted back to unbounded (the first cancel was not answered at the bound), and with the join
/// planted out (the repeat started a write of its own, held at the gate).
#[cfg(feature = "a2a")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_background_write_the_disk_refuses_is_answered_not_durable_on_repeat() {
    a_refused_background_write_then("t-nd", false).await;
}

/// **§9 O17, promise 4: a repeat cancel after `NotDurable` starts a fresh write**, as before (the task is kept "so the
/// caller can cancel again"). Seen failing first with the settled write planted to stay in its call's slot
/// (`DoorWriteEnd` not removing it): the repeat joined the refused write and was answered `-32603` again.
#[cfg(feature = "a2a")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_repeat_cancel_after_not_durable_starts_a_fresh_write() {
    a_refused_background_write_then("t-fr", true).await;
}

/// **§9 O17 at `/mcp`: `notifications/cancelled` answers `202` while the write is held**, and the write runs on to its
/// apply. Alice's `tools/call` runs; the gateway's revoke write is held; her notification is answered `202` at once,
/// the forward stops the call, and nothing is in the gateway's KV yet; released, the revoking checkpoint is the
/// gateway's record. Seen failing first with the door planted to await the write (`finish_revoke` inline, as before
/// §9 O17): the `202` waited for the gate.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn mcp_notifications_cancelled_answers_202_while_the_write_is_held() {
    let (g, p, cert_dir) = pair_on_own_runtimes(Opts { mint: true, no_journal: true, ..Opts::default() }).await;
    let g = Arc::new(g);
    let g2 = Arc::clone(&g);
    let answered = tokio::spawn(async move {
        mcp(&g2, "alice-secret", serde_json::json!({"jsonrpc": "2.0", "id": 7, "method": "tools/call", "params": {"name": "slow", "arguments": {"aisle": 4}}})).await
    });
    p.running(1).await;
    let term = g.ctx().call_issuer.issued_terms().pop().expect("minted");
    let seq = || g.kv(&call_checkpoint_key(&g.gateway(), &term)).and_then(|b| serde_json::from_slice::<SignedRevocationCheckpoint>(&b).ok()).map_or(0, |c| c.checkpoint.seq);
    let held = call_issuer::test_hooks::hold_revoke_writes(g.a.node_id());
    let cancel = serde_json::json!({"jsonrpc": "2.0", "method": "notifications/cancelled", "params": {"requestId": 7, "reason": "user"}});
    let (status, body) = tokio::time::timeout(Duration::from_secs(5), mcp(&g, "alice-secret", cancel)).await.expect("202 at once, the write held");
    assert_eq!((status, body.as_str()), (202, ""));
    assert!(until(|| held.reached() == 1, Duration::from_secs(10)).await, "the write runs on in the background");
    let (_, reply) = tokio::time::timeout(Duration::from_secs(10), answered).await.expect("the call stopped").unwrap();
    assert!(reply.contains("cancelled"), "{reply}");
    assert_eq!(call_issuer::test_hooks::durable_around_a_late_reassertion(g.ctx(), &term), (Some((2, 1)), Some((2, 1))), "held as issued, not yet on disk, and a re-assertion is no durable write (the KV may hold the revoke before its sync, K1)");
    let key = call_checkpoint_key(&g.gateway(), &term);
    held.release(1);
    assert!(until(|| call_issuer::test_hooks::seq_and_durable_seq(g.ctx(), &term) == Some((2, 2)), Duration::from_secs(10)).await, "the released write is on disk");
    assert!(until(|| seq() == 2, Duration::from_secs(10)).await, "and stands in the gateway's KV");
    // #1028's review, M4: and the provider's KV receives the cancel. Its bytes are the re-assertion's (the same checkpoint, deterministically signed), so this does not tell by which
    // of the two it came.
    let at_provider = || p.kv(&key).and_then(|b| serde_json::from_slice::<SignedRevocationCheckpoint>(&b).ok()).map_or(0, |c| c.checkpoint.seq);
    assert!(until(|| at_provider() == 2, Duration::from_secs(10)).await, "the cancel reaches the provider");
    drop(held);
    g.a.shutdown().await;
    p.a.shutdown().await;
    let _ = std::fs::remove_dir_all(&cert_dir);
}

/// **§9 O17: a call cancelled before it was sent is answered within the bound.** The door's handle is cancelled before
/// the mint; the gateway's revoke writes are held and the bound is 500 ms. The dispatch mints, sees the flag and answers
/// `cancelled_before_sent` while the revoke is held at its gate (counted `revokes_past_bound`) and the revoking
/// checkpoint is not on disk; released, the write runs on and the term is revoked on disk and on record. Seen failing
/// first with the revoke planted back inline (`call_issuer::revoke` awaited in `cancelled_before_sent`): the dispatch
/// waited for the gate.
///
/// What is held is the durable write, not the KV: the gateway's KV may hold the revoking checkpoint before its sync,
/// because the re-assertion writes what the gateway holds as issued without an fsync (`begin_revoke`'s note; #794's
/// review, K1). Here the mint's own checkpoint write wakes the re-assertion; drained after `begin_revoke` — late on a
/// loaded runner — it found the first checkpoint in the KV under the revoking one held and wrote that over it, which
/// is how this test once read "not yet on record" false (CI run 50539545674). It cannot tell that wake from a member
/// writing the first checkpoint back (#775's H1), where writing at once is the point, so the test reads the disk
/// (`durable_seq`), not the KV, and drives that late drain itself so both orders are run every time. Seen failing
/// first on the KV reading with the drain driven: "not yet on record".
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_call_cancelled_before_sent_answers_within_the_bound() {
    let (g, p, cert_dir) = pair_on_own_runtimes(Opts { mint: true, no_journal: true, ..Opts::default() }).await;
    let _bound = bound(&g, 500);
    let sink = Arc::new(CallSink::default());
    assert!(matches!(call_cancel::cancel_at_door(g.ctx(), &sink).await, Ok(DoorCancel::BeforeMint)));
    let held = call_issuer::test_hooks::hold_revoke_writes(g.a.node_id());
    let caller = super::gateway_caller::ResolvedPrincipal { principal: "token:gw/alice".into(), scopes: vec!["mcp:invoke".into()], subject_token: None };
    let payload = serde_json::json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": "quick", "arguments": {"aisle": 4}}}).to_string();
    let dispatch = super::gateway_caller::gateway_rpc_call_with_mandate(g.ctx(), Some(&caller), p.a.node_id().clone(), Arc::from(MCP), Bytes::from(payload), Duration::from_secs(5), None, None, None);
    let out = tokio::time::timeout(Duration::from_secs(5), call_cancel::CALL_SINK.scope(Arc::clone(&sink), dispatch)).await.expect("answered within the bound, the revoke held");
    assert_eq!(out.err(), Some(super::gateway_caller::GatewayDispatchError::CancelledBeforeSent));
    assert_eq!(held.reached(), 1, "the revoke is held");
    assert_eq!(door_stat(&g, "revokes_past_bound"), 1, "counted");
    let term = sink.term().expect("the dispatch filled the term").to_string();
    let cp = call_checkpoint_key(&g.gateway(), &term);
    let revoked = || g.kv(&cp).and_then(|b| serde_json::from_slice::<SignedRevocationCheckpoint>(&b).ok()).is_some_and(|c| c.checkpoint.revoked.iter().any(|t| t.as_str() == term));
    let on_disk = || call_issuer::test_hooks::seq_and_durable_seq(g.ctx(), &term);
    assert_eq!(call_issuer::test_hooks::durable_around_a_late_reassertion(g.ctx(), &term), (Some((2, 1)), Some((2, 1))), "held as issued, not yet on disk, and a re-assertion is no durable write (the KV may hold the revoke before its sync, K1)");
    assert_eq!(held.reached(), 1, "still held");
    held.release(1);
    assert!(until(|| on_disk() == Some((2, 2)), Duration::from_secs(10)).await, "the write ran on: the revoking checkpoint is on disk");
    assert!(revoked(), "and the term is revoked on record");
    assert_eq!(p.started.load(Ordering::SeqCst), 0, "nothing was sent");
    drop(held);
    g.a.shutdown().await;
    p.a.shutdown().await;
    let _ = std::fs::remove_dir_all(&cert_dir);
}

// ── #1028's review: an unknown outcome is delivery-unknown (M1), each generation's spelling (M2), a dropped revoke (M5) ──

/// **M1: a panic after the durable write is answered delivery-unknown, never in `NotDurable`'s shape.** The cancel's
/// background task panics once its write has returned (`PANIC_AFTER_WRITE`); the bound is past the test, so the answer
/// comes from the write's end (`DoorWriteEnd`'s default), not from the bound. Then a repeat writes afresh — the slot
/// was freed — and records `canceled`. Seen failing first with `DoorWriteEnd`'s default planted back to a pending text
/// (`DoorSettled::Record`, as #1028 first shipped it): answered `-32603`.
#[cfg(feature = "a2a")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_panic_after_the_durable_write_answers_delivery_unknown() {
    let (g, p, answered, cert_dir) = a2a_running("t-panic", "go").await;
    let _bound = bound(&g, NOT_THIS_TESTS_BOUND_MS);
    let node = g.a.node_id().to_string();
    call_cancel::test_hooks::PANIC_AFTER_WRITE.pin().insert(node.clone(), ());
    let v = tokio::time::timeout(Duration::from_secs(15), cancel_task(&g, "t-panic")).await.expect("answered when the write's task ended").unwrap();
    call_cancel::test_hooks::PANIC_AFTER_WRITE.pin().remove(&node);
    assert_delivery_unknown(&v);
    assert_eq!(door_stat(&g, "door_answers_delivery_unknown"), 1, "counted");
    let v = tokio::time::timeout(Duration::from_secs(15), cancel_task(&g, "t-panic")).await.expect("the repeat is answered").unwrap();
    assert_eq!(v["result"]["status"]["state"], "canceled", "a repeat writes afresh and records it: {v}");
    let _ = tokio::time::timeout(Duration::from_secs(15), answered).await.expect("the send is answered");
    g.a.shutdown().await;
    p.a.shutdown().await;
    let _ = std::fs::remove_dir_all(&cert_dir);
}

/// **M1: a lost forward answer, inside the bound, is answered delivery-unknown.** The send's answer parks while the
/// write is held; the forward's answers are lost; the bound is past the test. Released, the write lands and the parked
/// send is undecided once the forward's receipt settles: the cancel is answered delivery-unknown, not `-32603`, and
/// counted. Seen failing first with `decide_cancel`'s unknown arm planted back to a pending text
/// (`DoorSettled::Record`): answered `-32603`.
#[cfg(feature = "a2a")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_lost_forward_answer_inside_the_bound_answers_delivery_unknown() {
    let (g, p, answered, cert_dir) = a2a_running("t-lost", "go").await;
    let _bound = bound(&g, NOT_THIS_TESTS_BOUND_MS);
    let node = g.a.node_id().to_string();
    let held = call_issuer::test_hooks::hold_revoke_writes(g.a.node_id());
    call_cancel::test_hooks::LOSE_FORWARD_ANSWER.pin().insert(node.clone(), ());
    let cancel = cancel_task(&g, "t-lost");
    assert!(until(|| held.reached() == 1, Duration::from_secs(10)).await, "the cancel reached its durable write");
    assert!(until(|| call_cancel::test_hooks::PARKED_TASKS.pin().contains("t-lost"), Duration::from_secs(10)).await, "the stop's answer is parked");
    held.release(1);
    let v = tokio::time::timeout(Duration::from_secs(20), cancel).await.expect("the cancel is answered").unwrap();
    let sent = tokio::time::timeout(Duration::from_secs(15), answered).await.expect("the send is answered").unwrap();
    call_cancel::test_hooks::LOSE_FORWARD_ANSWER.pin().remove(&node);
    assert_delivery_unknown(&v);
    assert!(stat(&g, "receipts", "delivery_unknown") >= 1, "the forward's receipt settled unknown before the answer");
    assert_eq!(door_stat(&g, "door_answers_delivery_unknown"), 1, "counted");
    assert!(sent["result"]["status"]["state"] != "completed", "never completed: {sent}");
    drop(held);
    g.a.shutdown().await;
    p.a.shutdown().await;
    let _ = std::fs::remove_dir_all(&cert_dir);
}

/// M2's scenario: Alice's unary send by `method` (`message/send`, 0.3, or `SendMessage`, 1.0) runs the skill; its task
/// id is read from the gateway's reservations (`RESERVED_TASKS`); the revoke write is held and the bound is 1 s; the
/// cancel by `cancel_method` is answered at the bound. Returns that answer.
#[cfg(feature = "a2a")]
async fn at_the_bound_in(method: &str, message: serde_json::Value, cancel_method: &str) -> serde_json::Value {
    let (g, p, cert_dir) = pair_on_own_runtimes(Opts { mint: true, no_journal: true, more_doors: true, ..Opts::default() }).await;
    assert!(until(|| crate::store::scan_kv_prefix(&g.ctx().kv_state, "cap/").iter().any(|(k, _)| k.contains("depot")), Duration::from_secs(20)).await, "the gateway sees the skill");
    let g = Arc::new(g);
    let node = g.a.node_id().to_string();
    let mine = || call_cancel::test_hooks::RESERVED_TASKS.pin().iter().filter(|(_, n)| **n == node).map(|(id, _)| id.clone()).collect::<Vec<_>>();
    let (g2, method) = (Arc::clone(&g), method.to_string());
    let params = serde_json::json!({"message": message, "metadata": {"skillId": "depot/dispatch"}});
    let answered = tokio::spawn(async move { a2a(&g2, "alice-secret", &method, params).await });
    p.running(1).await;
    let ids = mine();
    assert_eq!(ids.len(), 1, "one task reserved at this gateway: {ids:?}");
    let _bound = bound(&g, 1_000);
    let held = call_issuer::test_hooks::hold_revoke_writes(g.a.node_id());
    let v = tokio::time::timeout(Duration::from_secs(5), a2a(&g, "alice-secret", cancel_method, serde_json::json!({"id": ids[0]}))).await.expect("answered within the bound");
    held.release(1);
    let _ = tokio::time::timeout(Duration::from_secs(15), answered).await.expect("the send is answered");
    drop(held);
    g.a.shutdown().await;
    p.a.shutdown().await;
    let _ = std::fs::remove_dir_all(&cert_dir);
    v
}

/// **M2: a 0.3 task (`message/send`) cancelled by `tasks/cancel` is answered at the bound in 0.3's shape** — `kind`
/// `task`, the lower-case state as it stands, the marker. Seen failing first with the door's wait planted back to
/// unbounded: not answered within the bound.
#[cfg(feature = "a2a")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn at_the_bound_a_0_3_task_is_answered_in_0_3s_spelling() {
    let message = serde_json::json!({"kind": "message", "messageId": "m-03", "role": "user", "parts": [{"kind": "text", "text": "go"}]});
    let v = at_the_bound_in("message/send", message, "tasks/cancel").await;
    assert!(v.get("error").is_none(), "{v}");
    assert_eq!(v["result"]["kind"], "task", "{v}");
    let state = v["result"]["status"]["state"].as_str().unwrap_or_default();
    assert!(state == "submitted" || state == "working", "0.3's spelling, as it stands: {v}");
    assert_eq!(v["result"]["metadata"]["mycelium"]["cancel"], "delivery_unknown", "{v}");
}

/// **M2: a 1.0 task (`SendMessage`) cancelled by `CancelTask` is answered at the bound in 1.0's shape** —
/// `TASK_STATE_SUBMITTED` or `TASK_STATE_WORKING`, the marker. Seen failing first with the door's wait planted back to
/// unbounded: not answered within the bound.
#[cfg(feature = "a2a")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn at_the_bound_cancel_task_is_answered_in_1_0s_spelling() {
    let message = serde_json::json!({"messageId": "m-10", "role": "ROLE_USER", "parts": [{"text": "go"}]});
    let v = at_the_bound_in("SendMessage", message, "CancelTask").await;
    assert!(v.get("error").is_none(), "{v}");
    let state = v["result"]["status"]["state"].as_str().unwrap_or_default();
    assert!(state == "TASK_STATE_SUBMITTED" || state == "TASK_STATE_WORKING", "1.0's spelling, as it stands: {v}");
    assert_eq!(v["result"]["metadata"]["mycelium"]["cancel"], "delivery_unknown", "{v}");
}

/// **M5: a dispatch-side revoke whose task drops its done signal is answered unknown and counted, not as written.** The
/// door's handle is cancelled before the mint; the revoke's task drops its sender without a word
/// (`DROP_REVOKE_SENDER`, as a task dropped at shutdown does); the bound is past the test. The dispatch answers
/// `cancelled_before_sent` at once and counts `revokes_past_bound`; the revoke itself ran on, so the term is revoked on
/// record. Seen failing first with the dropped sender planted back to "written" (`done_rx`'s error read as done): not
/// counted.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_dispatch_side_revoke_whose_task_drops_its_signal_is_counted_unknown() {
    let (g, p, cert_dir) = pair_on_own_runtimes(Opts { mint: true, no_journal: true, ..Opts::default() }).await;
    let _bound = bound(&g, NOT_THIS_TESTS_BOUND_MS);
    let node = g.a.node_id().to_string();
    let sink = Arc::new(CallSink::default());
    assert!(matches!(call_cancel::cancel_at_door(g.ctx(), &sink).await, Ok(DoorCancel::BeforeMint)));
    call_cancel::test_hooks::DROP_REVOKE_SENDER.pin().insert(node.clone(), ());
    let caller = super::gateway_caller::ResolvedPrincipal { principal: "token:gw/alice".into(), scopes: vec!["mcp:invoke".into()], subject_token: None };
    let payload = serde_json::json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": "quick", "arguments": {"aisle": 4}}}).to_string();
    let dispatch = super::gateway_caller::gateway_rpc_call_with_mandate(g.ctx(), Some(&caller), p.a.node_id().clone(), Arc::from(MCP), Bytes::from(payload), Duration::from_secs(5), None, None, None);
    let out = tokio::time::timeout(Duration::from_secs(10), call_cancel::CALL_SINK.scope(Arc::clone(&sink), dispatch)).await.expect("answered");
    call_cancel::test_hooks::DROP_REVOKE_SENDER.pin().remove(&node);
    assert_eq!(out.err(), Some(super::gateway_caller::GatewayDispatchError::CancelledBeforeSent));
    assert_eq!(door_stat(&g, "revokes_past_bound"), 1, "a dropped signal is not a write done: counted");
    let term = sink.term().expect("the dispatch filled the term").to_string();
    let cp = call_checkpoint_key(&g.gateway(), &term);
    let revoked = || g.kv(&cp).and_then(|b| serde_json::from_slice::<SignedRevocationCheckpoint>(&b).ok()).is_some_and(|c| c.checkpoint.revoked.iter().any(|t| t.as_str() == term));
    assert!(until(revoked, Duration::from_secs(10)).await, "the revoke itself ran on");
    g.a.shutdown().await;
    p.a.shutdown().await;
    let _ = std::fs::remove_dir_all(&cert_dir);
}

/// **A cancelled call is not sent again, and its cancel is** (#753). The provider does not know the gateway's key: the call
/// and its cancel are both refused `unknown_signer`. A second after the cancel it learns the key. No copy of the call may come
/// then, and the provider must hear of the cancel.
///
/// Seen failing first: a copy came after the cancel, and, where the gateway's records had not reached the provider, ran.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_cancelled_call_is_not_sent_again_and_its_cancel_is() {
    let (g, p, dir) = pair_on_own_runtimes(Opts { mint: true, ..Opts::default() }).await;
    let g = Arc::new(g);
    let (key, hook) = (format!("{} {}", p.a.node_id(), g.a.node_id()), &super::gateway_caller::TEST_KEYS_NOT_LEARNED);
    hook.pin().insert(key.clone());
    let copies = Arc::new(AtomicU64::new(0));
    {
        let (mut rx, n) = (p.a.mesh().signal_rx(MCP), Arc::clone(&copies));
        tokio::spawn(async move { while rx.recv().await.is_some() { n.fetch_add(1, Ordering::SeqCst); } });
    }
    let caller = Arc::clone(&g);
    let answered = tokio::spawn(async move { caller.client_call("slow").await });
    let sent_twice = until(|| copies.load(Ordering::SeqCst) >= 2, Duration::from_secs(20)).await;
    let term = g.ctx().call_issuer.issued_terms().pop().expect("the call's term");
    let sent = copies.load(Ordering::SeqCst);
    let learns = async {
        tokio::time::sleep(Duration::from_secs(1)).await;
        hook.pin().remove(&key);
    };
    let (receipt, ()) = tokio::join!(g.a.cancel_call(&term), learns);
    // Past every wait after which a copy would be sent.
    let sent_again = until(|| copies.load(Ordering::SeqCst) > sent, Duration::from_secs(4)).await;
    let ran = p.started.load(Ordering::SeqCst) > 0;
    let answer = tokio::time::timeout(Duration::from_secs(20), answered).await;
    g.a.shutdown().await;
    p.a.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
    assert!(sent_twice, "setup: the call was refused and sent again");
    assert!(!sent_again && !ran, "SENT after its cancel: {sent_again}, ran: {ran}");
    let class = receipt.map(|r| r.class);
    assert!(matches!(class, Ok(CancelClass::NotRunning | CancelClass::NotRegistered)), "the provider heard of the cancel once it knew the key: {class:?}");
    let answer = answer.expect("the caller is answered").unwrap();
    assert_eq!(answer["error"]["data"]["reason"], "cancelled_before_sent", "every copy was refused, so nothing ran: the caller is told that the call was cancelled: {answer}");
}

/// **A cancel the provider first refused unread is read as a first cancel** (#753). The call has ended on its own; the
/// provider does not know the gateway's key when the cancel comes, and learns it a moment later. Its `not_running` answers
/// the first attempt it could act on, so it stands, and is not read as a stop that may have been forgotten.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_cancel_refused_unread_and_sent_again_keeps_its_first_answer() {
    let (g, p, dir) = pair_on_own_runtimes(Opts { mint: true, ..Opts::default() }).await;
    let answer = g.client_call("quick").await;
    let ended = until(|| p.authority.running_count() == 0, Duration::from_secs(20)).await;
    let term = g.ctx().call_issuer.issued_terms().pop().expect("the call's term");
    let (key, hook) = (format!("{} {}", p.a.node_id(), g.a.node_id()), &super::gateway_caller::TEST_KEYS_NOT_LEARNED);
    hook.pin().insert(key.clone());
    let learns = async {
        tokio::time::sleep(Duration::from_millis(400)).await;
        hook.pin().remove(&key);
    };
    let (receipt, ()) = tokio::join!(g.a.cancel_call(&term), learns);
    g.a.shutdown().await;
    p.a.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
    assert!(ended && answer.get("result").is_some(), "setup: {answer}");
    assert_eq!(receipt.map(|r| r.class).ok(), Some(CancelClass::NotRunning));
}

/// **A skill that is stopped while it runs is a call that may have run, to a partner and to a client here.** The call's
/// authority lapses, the skill stops and answers a text of its own; the federated caller reads `OutcomeUnknown` and the A2A
/// client an error with the reason `cancelled`, and neither a completed task that holds the text. Then the same for a skill
/// that does not stop, and answers its result after the lapse.
#[cfg(feature = "a2a")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_skill_stopped_while_it_runs_is_never_a_completed_call() {
    use crate::federation::{client::ClientError, gateway::Repeatability};
    let (g, p, cert_dir) = pair_on_own_runtimes(Opts { mint: true, more_doors: true, ..Opts::default() }).await;
    let g = Arc::new(g);
    assert!(until(|| crate::store::scan_kv_prefix(&g.ctx().kv_state, "cap/").iter().any(|(k, _)| k.contains("depot")), Duration::from_secs(20)).await);
    let client = Arc::new(crate::federation_call_tests::caller(&[("gw", g.http_port)]));
    client.connect().await.unwrap();
    // Cancels the call that is running: the one term not seen before.
    let mut seen: Vec<String> = Vec::new();
    let mut said = Vec::new();
    let mut began = 0;
    for text in ["go", "deaf"] {
        for door in ["federated", "tasks/send", "tasks/sendSubscribe"] {
            let (g2, client) = (Arc::clone(&g), Arc::clone(&client));
            let asked = tokio::spawn(async move {
                if door == "federated" {
                    let answer = client.call("depot/dispatch", text, Repeatability::AtMostOnce).await;
                    let unknown = matches!(&answer, Err(ClientError::OutcomeUnknown { code: Some(-32003), .. }));
                    return (unknown, format!("{answer:?}"));
                }
                let send = serde_json::json!({"skillId": "depot/dispatch", "message": {"role": "user", "parts": [{"type": "text", "text": text}]}});
                let body = serde_json::json!({"jsonrpc": "2.0", "id": 1, "method": door, "params": send});
                let r = reqwest::Client::new().post(format!("http://127.0.0.1:{}/a2a", g2.http_port)).bearer_auth("alice-secret").json(&body).send().await.unwrap();
                let answer = r.text().await.unwrap();
                (answer.contains("cancelled"), answer)
            });
            began += 1;
            p.running(1).await;
            p.began(began).await;
            let term = g.ctx().call_issuer.issued_terms().into_iter().find(|t| !seen.contains(t)).expect("minted");
            let _ = g.a.cancel_call(&term).await;
            seen.push(term);
            let (as_it_should, answer) = tokio::time::timeout(Duration::from_secs(15), asked).await.expect("answered").unwrap();
            p.running(0).await;
            said.push((text, door, as_it_should, answer));
        }
    }
    g.a.shutdown().await;
    p.a.shutdown().await;
    let _ = std::fs::remove_dir_all(&cert_dir);
    for (text, door, as_it_should, answer) in said {
        assert!(as_it_should && !answer.contains("completed") && !answer.contains("stopped: authority"), "{text} at {door}: {answer}");
    }
}

/// Alice's send of `text` is cancelled, and ends by the provider's `cancelled` before the cancel decides: the forward's receipt
/// `class`, the cancel's answer, and the send's. `lost`: the forward's answers do not come.
#[cfg(feature = "a2a")]
async fn cancelled_by_the_provider(opts: Opts, text: &str, class: &str, lost: bool) -> (serde_json::Value, serde_json::Value) {
    let (g, p, cert_dir) = pair_on_own_runtimes(Opts { mint: true, no_journal: true, more_doors: true, ..opts }).await;
    assert!(until(|| crate::store::scan_kv_prefix(&g.ctx().kv_state, "cap/").iter().any(|(k, _)| k.contains("depot")), Duration::from_secs(20)).await, "the gateway sees the skill");
    let g = Arc::new(g);
    let _bound = bound(&g, NOT_THIS_TESTS_BOUND_MS);
    let (g2, id) = (Arc::clone(&g), format!("t-{class}-{text}"));
    let send = serde_json::json!({"id": id, "skillId": "depot/dispatch", "message": {"role": "user", "parts": [{"type": "text", "text": text}]}});
    let answered = tokio::spawn(async move { a2a(&g2, "alice-secret", "tasks/send", send).await });
    p.running(1).await;
    let node = g.a.node_id().to_string();
    let held = call_issuer::test_hooks::hold_revoke_writes(g.a.node_id());
    if lost { call_cancel::test_hooks::LOSE_FORWARD_ANSWER.pin().insert(node.clone(), ()); }
    let cancel = cancel_task(&g, &id);
    assert!(until(|| held.reached() == 1, Duration::from_secs(10)).await, "the cancel reached its durable write");
    let parked = until(|| call_cancel::test_hooks::PARKED_TASKS.pin().contains(id.as_str()), Duration::from_secs(10)).await;
    held.release(1);
    let v = tokio::time::timeout(Duration::from_secs(20), cancel).await.expect("the cancel is answered").unwrap();
    let sent = tokio::time::timeout(Duration::from_secs(15), answered).await.expect("the send is answered").unwrap();
    call_cancel::test_hooks::LOSE_FORWARD_ANSWER.pin().remove(&node);
    let receipts = stat(&g, "receipts", class);
    drop(held);
    g.a.shutdown().await;
    p.a.shutdown().await;
    let _ = std::fs::remove_dir_all(&cert_dir);
    assert!(parked, "the send's end is held for the cancel: {v}");
    assert!(receipts >= 1, "the forward was answered {class}");
    (v, sent)
}

/// **The provider's `cancelled` is no proof that the work stopped**: a skill that ran on after the lapse is answered so too. So the
/// cancel of a send that has ended is `canceled` by the forward's `stopped` alone; where the forward's answer is lost, where the skill has not ended, or
/// never promised to stop, it is unknown, and the send is answered no result.
#[cfg(feature = "a2a")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_call_answered_cancelled_is_canceled_only_where_its_stop_is_confirmed() {
    let (v, sent) = cancelled_by_the_provider(Opts::default(), "go", "stopped", false).await;
    assert_eq!((&v["result"]["status"]["state"], &sent["result"]["status"]["state"]), (&"canceled".into(), &"canceled".into()), "{v} {sent}");
    // It went on to its end, which the provider cannot tell from a stop: `canceled` says that no result comes, no more.
    let (v, sent) = cancelled_by_the_provider(Opts::default(), "deaf", "stopped", false).await;
    assert_eq!((&v["result"]["status"]["state"], &sent["result"]["status"]["state"]), (&"canceled".into(), &"canceled".into()), "{v} {sent}");
    for (opts, text, class, lost) in [
        (Opts::default(), "go", "delivery_unknown", true),
        (Opts::default(), "deaf", "delivery_unknown", true),
        (Opts::default(), "slow to stop", "stop_requested", false),
        (Opts { plain: true, no_promise: true, ..Opts::default() }, "go", "unbounded", false),
    ] {
        let (v, sent) = cancelled_by_the_provider(opts, text, class, lost).await;
        assert_delivery_unknown(&v);
        assert_eq!(sent["error"]["code"], -32603, "{class}: {sent}");
        assert!(!sent.to_string().contains("completed"), "{class}: {sent}");
    }
}

/// **A receipt that is due is given before one more attempt is sent.** The provider refuses every attempt `unknown_signer`, and the
/// gateway's thread is held past both the next attempt and the receipt: the receipt names the refusal. Seen failing first: the attempt
/// went out, had no answer yet, and the receipt said `delivery_unknown`.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_forward_held_past_both_bounds_keeps_the_refusals_reason() {
    let (g, p, dir) = pair_on_own_runtimes(Opts { mint: true, ..Opts::default() }).await;
    let (key, hook) = (format!("{} {}", p.a.node_id(), g.a.node_id()), &super::gateway_caller::TEST_KEYS_NOT_LEARNED);
    hook.pin().insert(key.clone());
    let now = g.now();
    let revoking = call_issuer::test_sign_checkpoint(g.ctx(), "c7", 2, now, true);
    let (ctx, target) = (Arc::clone(g.ctx()), p.a.node_id().clone());
    let said = tokio::task::spawn_blocking(move || {
        tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap().block_on(async move {
            let (tx, rx) = tokio::sync::oneshot::channel();
            // Attempts leave after 0, 0.1, 0.3, 0.7 and 1.5 s, the next after 3.1; the receipt is due after 5.
            let held = async {
                tokio::time::sleep(Duration::from_millis(2_300)).await;
                std::thread::sleep(Duration::from_secs(3));
                std::future::pending::<()>().await
            };
            tokio::select! {
                class = rx => class.expect("settled"),
                _ = call_cancel::forward_once(&ctx, "c7", target, &revoking, now + 60_000, false, |class| { let _ = tx.send(class); }) => panic!("the forward ended first"),
                _ = held => unreachable!(),
            }
        })
    }).await.unwrap();
    hook.pin().remove(&key);
    g.a.shutdown().await;
    p.a.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(said, CancelClass::Refused("unknown_signer".into()));
}

/// **A cancel does not wait for a skill that still runs**: it is `canceled` once it is recorded, and the skill may run on.
#[cfg(feature = "a2a")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_cancel_of_a_skill_that_still_runs_is_canceled_at_once() {
    let (g, p, answered, cert_dir) = a2a_running("t-runs", "slow to stop").await;
    let _bound = bound(&g, NOT_THIS_TESTS_BOUND_MS);
    let v = tokio::time::timeout(Duration::from_secs(20), cancel_task(&g, "t-runs")).await.expect("the cancel is answered").unwrap();
    let runs = p.authority.running_count();
    let sent = tokio::time::timeout(Duration::from_secs(15), answered).await.expect("the send is answered").unwrap();
    g.a.shutdown().await;
    p.a.shutdown().await;
    let _ = std::fs::remove_dir_all(&cert_dir);
    assert_eq!((v["result"]["status"]["state"].as_str(), runs), (Some("canceled"), 1), "{v}");
    assert_eq!(sent["result"]["status"]["state"], "canceled", "{sent}");
}

/// **`not_running` beside a call answered `cancelled` is unknown, not a completion**: there is no result to record. The provider has
/// stopped the skill on a revocation that came another way, has dropped the stop's record since, and answers the forward as if the call
/// had ended by itself.
#[cfg(feature = "a2a")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_call_answered_cancelled_that_does_not_run_is_unknown() {
    let (g, p, answered, cert_dir) = a2a_running("t-not-running", "go").await;
    let _bound = bound(&g, NOT_THIS_TESTS_BOUND_MS);
    let (node, provider) = (g.a.node_id().to_string(), p.a.node_id().to_string());
    let held = call_issuer::test_hooks::hold_revoke_writes(g.a.node_id());
    let forward = Arc::new(tokio::sync::Semaphore::new(0));
    call_cancel::test_hooks::HOLD_FORWARD.pin().insert(node.clone(), Arc::clone(&forward));
    let cancel = cancel_task(&g, "t-not-running");
    assert!(until(|| held.reached() == 1, Duration::from_secs(10)).await, "the cancel reached its durable write");
    let term = g.ctx().call_issuer.issued_terms().pop().expect("minted");
    let v = forward_from(g.ctx(), p.a.node_id(), &call_issuer::test_sign_checkpoint(g.ctx(), &term, 2, g.now(), true)).await;
    assert_eq!(v["class"], "stopped", "{v}");
    assert!(until(|| call_cancel::test_hooks::PARKED_TASKS.pin().contains("t-not-running"), Duration::from_secs(10)).await, "the send's end is held");
    p.authority.evict_stop_records();
    call_cancel::test_hooks::ANSWER_AS_PREDATING.pin().insert(provider.clone(), ());
    forward.add_permits(1);
    let not_running = until(|| stat(&g, "receipts", "not_running") == 1, Duration::from_secs(10)).await;
    held.release(1);
    let v = tokio::time::timeout(Duration::from_secs(20), cancel).await.expect("the cancel is answered").unwrap();
    let sent = tokio::time::timeout(Duration::from_secs(15), answered).await.expect("the send is answered").unwrap();
    call_cancel::test_hooks::ANSWER_AS_PREDATING.pin().remove(&provider);
    call_cancel::test_hooks::HOLD_FORWARD.pin().remove(&node);
    forward.close();
    drop(held);
    g.a.shutdown().await;
    p.a.shutdown().await;
    let _ = std::fs::remove_dir_all(&cert_dir);
    assert!(not_running, "the provider answered the forward not_running");
    assert_delivery_unknown(&v);
    assert_eq!(sent["error"]["code"], -32603, "{sent}");
}
