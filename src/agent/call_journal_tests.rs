//! The gateway's journal of the calls it issued ([`super::call_journal`]): over real nodes, and through the doors a client uses.

use super::call_cancel::CancelClass;
use super::call_cancel_tests::mcp;
use super::call_issuer::{self, call_window_key};
use super::call_journal::{self, CallHandle, CallJournal};
use super::call_mint_tests::{node, pair_on_own_runtimes, released, test_dir, until, Opts, N};
use super::gateway_authority::{call_checkpoint_key, CallTag};
use crate::node_id::NodeId;
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;

fn call_of(id: u64, tool: &str) -> serde_json::Value {
    serde_json::json!({"jsonrpc": "2.0", "id": id, "method": "tools/call", "params": {"name": tool, "arguments": {"aisle": 4}}})
}

fn cancel_of(id: u64) -> serde_json::Value {
    serde_json::json!({"jsonrpc": "2.0", "method": "notifications/cancelled", "params": {"requestId": id}})
}

/// Two tools of the provider's that run longer than any test here: a tool serves one call at a time, so two calls that are to run
/// need two.
const LONG: [&str; 2] = ["long-1", "long-2"];

fn tag() -> CallTag {
    CallTag::from_hex(&"5a".repeat(16)).unwrap()
}

fn sees(g: &N, p: &N, tool: &str) -> bool {
    g.kv(&format!("tools/{tool}/{}", p.a.node_id())).is_some() && super::gateway_caller::gateway_sends_to(g.ctx(), p.a.node_id())
}

/// Alice calls `tool` as `id`, and the provider then runs `n` calls. The request ends with the gateway it was sent to.
async fn alice_calls(g: &Arc<N>, p: &N, id: u64, tool: &'static str, n: usize) {
    assert!(until(|| sees(g, p, tool), Duration::from_secs(20)).await, "the gateway sees {tool}");
    let g2 = Arc::clone(g);
    let answered = tokio::spawn(async move { mcp(&g2, "alice-secret", call_of(id, tool)).await });
    let runs = until(|| p.authority.running_count() == n || answered.is_finished(), Duration::from_secs(20)).await && p.authority.running_count() == n;
    if !runs {
        let reply = if answered.is_finished() { Some(answered.await) } else { None };
        panic!("call {id}: {} run, not {n}; answered {reply:?}", p.authority.running_count());
    }
}

/// A persisting gateway on fixed ports, its provider, and how to start the gateway again.
async fn gateway_and_provider(more_doors: bool) -> (Arc<N>, N, PathBuf, Opts) {
    let opts = Opts {
        mint: true, persist: true, more_doors,
        gossip_port: Some(crate::test_util::alloc_port()), http_port: Some(crate::test_util::alloc_port()), ..Opts::default()
    };
    let _ = std::fs::remove_dir_all(test_dir(&opts.gossip_port.unwrap().to_string()));
    let (g, p, cert_dir) = pair_on_own_runtimes(opts.clone()).await;
    for tool in LONG {
        let finished = Arc::clone(&p.finished);
        std::mem::forget(p.a.mcp().register_mcp_tool(tool, serde_json::json!({"type": "object"}), move |_| {
            let finished = Arc::clone(&finished);
            async move {
                tokio::time::sleep(Duration::from_secs(300)).await;
                finished.fetch_add(1, Ordering::SeqCst);
                Ok(serde_json::json!("done"))
            }
        }));
    }
    let again = Opts { cert_dir: Some(cert_dir.clone()), bootstrap: vec![p.a.node_id().clone()], ..opts };
    (Arc::new(g), p, cert_dir, again)
}

/// Stop the gateway, do `between` with its files, and start it again.
async fn restarted(g: Arc<N>, p: &N, again: &Opts, between: impl FnOnce(&std::path::Path)) -> Arc<N> {
    g.a.shutdown().await;
    let (old, dir) = (Arc::downgrade(&g.a.task_ctx), g.dir.clone());
    drop(g);
    assert!(released(old).await, "the previous process let go of its files");
    between(&dir);
    let g = node(again.clone()).await;
    let knows = |x: &N, n: &NodeId| x.ctx().peer_keys.pin().get(n).is_some_and(|k| !k.is_empty());
    assert!(until(|| knows(&g, p.a.node_id()) && knows(p, g.a.node_id()), Duration::from_secs(20)).await, "the nodes know each other again");
    Arc::new(g)
}

fn journal_of(dir: &std::path::Path, node: &NodeId) -> PathBuf {
    call_journal::path(&dir.join("persist"), node)
}

/// **A restarted gateway cancels what it sent before, at every door, whatever a member has done to its records.** Three calls run at the
/// provider: one sent to `/mcp`, one the caller cancels by its term, and with `a2a` a task. A member writes over both KV records of each while
/// the gateway is down. After the restart the client's own names find its calls, and nobody else's do; each cancel is forwarded and
/// the provider stops the work. The gateway's two records are its own again. Seen failing first without the journal: the cancels
/// found no call, and by its term the call was `UnknownTerm`. The gateway's key is replaced after the restart as well.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn after_a_restart_a_call_is_cancelled_at_every_door_whatever_a_member_wrote() {
    let tasks = usize::from(cfg!(feature = "a2a"));
    let (g, p, cert_dir, again) = gateway_and_provider(cfg!(feature = "a2a")).await;
    alice_calls(&g, &p, 7, LONG[0], 1).await;
    let by_id = g.ctx().call_issuer.issued_terms();
    alice_calls(&g, &p, 8, LONG[1], 2).await;
    let by_term = g.ctx().call_issuer.issued_terms().into_iter().find(|t| !by_id.contains(t)).unwrap();
    #[cfg(feature = "a2a")]
    {
        assert!(until(|| crate::store::scan_kv_prefix(&g.ctx().kv_state, "cap/").iter().any(|(k, _)| k.contains("depot")), Duration::from_secs(20)).await);
        let send = serde_json::json!({"id": "t-1", "skillId": "depot/dispatch", "message": {"role": "user", "parts": [{"type": "text", "text": "go"}]}});
        drop(tokio::spawn({ let g = Arc::clone(&g); async move { super::call_cancel_tests::a2a(&g, "alice-secret", "tasks/send", send).await } }));
        p.running(3).await;
    }
    let (terms, gateway) = (g.ctx().call_issuer.issued_terms(), g.gateway());
    assert_eq!(terms.len(), 2 + tasks);
    let me = g.a.node_id().clone();
    let own: Vec<String> = terms.iter().map(|t| call_issuer::revocation_key(g.ctx(), t).unwrap()).collect();

    let g = restarted(g, &p, &again, |dir| {
        // Neither the principal nor what the client called its call is on the disk.
        let file = String::from_utf8_lossy(&std::fs::read(journal_of(dir, &me)).unwrap()).to_string();
        assert!(!file.contains("alice") && !file.contains("t-1"), "{file}");
        for term in &terms {
            assert!(file.contains(term));
            for key in [call_checkpoint_key(&gateway, term), call_window_key(&gateway, term)] {
                super::state_machine::write_owned_kv(p.ctx(), &key, b"a member's".to_vec());
            }
        }
    }).await;
    let stats = &g.ctx().call_issuer;
    assert_eq!(stats.journal.restored.load(Ordering::Relaxed), 2 + tasks as u64);
    assert_eq!(p.authority.running_count(), 2 + tasks, "they run on through the restart");
    let ours = |key: String| g.kv(&key).is_some_and(|v| v.as_ref() != b"a member's");
    for term in &terms {
        let keys = || [call_checkpoint_key(&gateway, term), call_window_key(&gateway, term)];
        assert!(until(|| ours(keys()[0].clone()), Duration::from_secs(20)).await, "the checkpoint is the gateway's again");
        assert!(ours(keys()[1].clone()), "and the window");
    }

    // Its key is replaced too, before anything is cancelled.
    g.a.rotate_identity(Duration::from_millis(50)).await.expect("rotated");
    let new = g.ctx().tls.get().unwrap().verifying_key_bytes();
    assert!(until(|| super::gateway_caller::verifying_keys_for(p.ctx(), &me) == vec![new], Duration::from_secs(20)).await, "the provider knows the new key alone");

    // Another principal's cancel finds nothing.
    let _ = mcp(&g, "bob-secret", cancel_of(7)).await;
    assert_eq!(stats.mcp_cancels.unmatched.load(Ordering::Relaxed), 1);
    let _ = mcp(&g, "alice-secret", cancel_of(7)).await;
    p.running(1 + tasks).await;
    assert_eq!(g.a.cancel_call(&by_term).await.expect("on disk").class, CancelClass::Stopped, "forwarded to the provider the entry names");
    p.running(tasks).await;
    #[cfg(feature = "a2a")]
    {
        use super::call_cancel_tests::a2a;
        let id = serde_json::json!({"id": "t-1"});
        let v = a2a(&g, "bob-secret", "tasks/cancel", id.clone()).await;
        assert_eq!(v["error"]["code"], -32001, "bob has no such task: {v}");
        for asked in ["once", "again"] {
            let v = a2a(&g, "alice-secret", "tasks/cancel", id.clone()).await;
            assert_eq!(v["result"]["status"]["state"], "canceled", "asked {asked}: {v}");
        }
        p.running(0).await;
        let v = a2a(&g, "bob-secret", "tasks/cancel", id).await;
        assert_eq!(v["error"]["code"], -32004, "now it is alice's here: {v}");
    }
    assert_eq!(p.finished.load(Ordering::SeqCst), 0, "none finished");
    // At the keys the calls had before, which the mandates they were sent with tell: after a restart and under another key too.
    for key in &own {
        let v: serde_json::Value = serde_json::from_slice(&g.kv(key).unwrap_or_else(|| panic!("nothing at {key}"))).unwrap();
        assert_eq!(v["checkpoint"]["seq"], 2, "{key}");
    }

    // The cancels are on disk too: a second restart holds the calls as revoked.
    let g = restarted(g, &p, &again, |_| {}).await;
    for term in &terms {
        assert!(g.ctx().call_issuer.is_revoked(term), "{term}");
    }
    g.a.shutdown().await;
    p.a.shutdown().await;
    for d in [&g.dir, &p.dir, &cert_dir] {
        let _ = std::fs::remove_dir_all(d);
    }
}

/// **A task that ended by itself before its cancel is not found, and never `canceled`**, after a restart: nobody at this gateway saw
/// its result.
#[cfg(feature = "a2a")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn after_a_restart_a_task_that_ended_is_not_said_to_be_canceled() {
    use super::call_cancel_tests::a2a;
    let (g, p, cert_dir, again) = gateway_and_provider(true).await;
    assert!(until(|| crate::store::scan_kv_prefix(&g.ctx().kv_state, "cap/").iter().any(|(k, _)| k.contains("depot")), Duration::from_secs(20)).await);
    let send = serde_json::json!({"id": "t-1", "skillId": "depot/dispatch", "message": {"role": "user", "parts": [{"type": "text", "text": "soon"}]}});
    drop(tokio::spawn({ let g = Arc::clone(&g); async move { a2a(&g, "alice-secret", "tasks/send", send).await } }));
    p.running(1).await;
    let g = restarted(g, &p, &again, |_| {}).await;
    assert!(until(|| p.finished.load(Ordering::SeqCst) == 1, Duration::from_secs(20)).await);
    p.running(0).await;
    for _ in 0..2 {
        let v = a2a(&g, "alice-secret", "tasks/cancel", serde_json::json!({"id": "t-1"})).await;
        assert_eq!(v["error"]["code"], -32001, "{v}");
    }
    g.a.shutdown().await;
    p.a.shutdown().await;
    for d in [&g.dir, &p.dir, &cert_dir] {
        let _ = std::fs::remove_dir_all(d);
    }
}

/// **An id the client gives another call after the restart means that call.** The one it named before is not cancelled by it any more.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_id_used_again_after_a_restart_names_the_new_call_only() {
    let (g, p, cert_dir, again) = gateway_and_provider(false).await;
    alice_calls(&g, &p, 7, LONG[0], 1).await;
    let g = restarted(g, &p, &again, |_| {}).await;
    alice_calls(&g, &p, 7, LONG[1], 2).await;
    let _ = mcp(&g, "alice-secret", cancel_of(7)).await;
    p.running(1).await;
    // Its request is answered, so the door's table holds it no more.
    assert!(until(|| super::call_cancel::test_hooks::mcp_calls_held(g.ctx()) == 0, Duration::from_secs(10)).await);
    let _ = mcp(&g, "alice-secret", cancel_of(7)).await;
    assert!(until(|| g.ctx().call_issuer.mcp_cancels.unmatched.load(Ordering::Relaxed) == 1, Duration::from_secs(5)).await, "the second names nothing");
    assert_eq!(p.authority.running_count(), 1, "the call from before runs on");
    g.a.shutdown().await;
    p.a.shutdown().await;
    for d in [&g.dir, &p.dir, &cert_dir] {
        let _ = std::fs::remove_dir_all(d);
    }
}

/// **A new call that is refused leaves an earlier one its id**: alice's `tools/call` under 7 for a tool that there is not, and with `a2a` a `tasks/send`
/// under `t-1` for a skill that there is not, and the call each named before the restart is cancelled by it all the same. Seen failing first:
/// the cancels found nothing, and the calls ran on.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_refused_call_leaves_the_earlier_one_its_id() {
    let tasks = usize::from(cfg!(feature = "a2a"));
    let (g, p, cert_dir, again) = gateway_and_provider(cfg!(feature = "a2a")).await;
    alice_calls(&g, &p, 7, LONG[0], 1).await;
    #[cfg(feature = "a2a")]
    let send = |skill: &str| serde_json::json!({"id": "t-1", "skillId": skill, "message": {"role": "user", "parts": [{"type": "text", "text": "go"}]}});
    #[cfg(feature = "a2a")]
    {
        assert!(until(|| crate::store::scan_kv_prefix(&g.ctx().kv_state, "cap/").iter().any(|(k, _)| k.contains("depot")), Duration::from_secs(20)).await);
        let (g, send) = (Arc::clone(&g), send("depot/dispatch"));
        drop(tokio::spawn(async move { super::call_cancel_tests::a2a(&g, "alice-secret", "tasks/send", send).await }));
        p.running(2).await;
    }
    let g = restarted(g, &p, &again, |_| {}).await;
    let (_, refused) = mcp(&g, "alice-secret", call_of(7, "no-such-tool")).await;
    // Refused between its registration and its dispatch, as a caller that went away.
    drop(super::call_cancel::register_mcp_call(g.ctx(), ("token:gw/alice".into(), String::new(), "7".into())).expect("registered"));
    let _ = mcp(&g, "alice-secret", cancel_of(7)).await;
    p.running(tasks).await;
    #[cfg(feature = "a2a")]
    {
        use super::call_cancel_tests::a2a;
        let refused = a2a(&g, "alice-secret", "tasks/send", send("no-such/skill")).await;
        assert!(refused.get("error").is_some(), "{refused}");
        let v = a2a(&g, "alice-secret", "tasks/cancel", serde_json::json!({"id": "t-1"})).await;
        assert_eq!(v["result"]["status"]["state"], "canceled", "{v}");
        p.running(0).await;
    }
    g.a.shutdown().await;
    p.a.shutdown().await;
    for d in [&g.dir, &p.dir, &cert_dir] {
        let _ = std::fs::remove_dir_all(d);
    }
    assert!(refused.contains("error"), "{refused}");
}

/// **A cancel made while the file could not be read is taken over from the KV** once the file is back: the call is held as cancelled, and is so after
/// another restart; what a member writes over the checkpoint is answered with the cancel. Seen failing first: with the first checkpoint.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_cancel_made_without_the_journal_is_kept_when_it_is_back() {
    let (g, p, cert_dir, again) = gateway_and_provider(false).await;
    alice_calls(&g, &p, 7, LONG[0], 1).await;
    let (term, me) = (g.ctx().call_issuer.issued_terms().pop().unwrap(), g.a.node_id().clone());
    let g = restarted(g, &p, &again, |dir| {
        let path = journal_of(dir, &me);
        std::fs::rename(&path, path.with_extension("kept")).unwrap();
        std::fs::create_dir(&path).unwrap();
    }).await;
    assert!(!g.ctx().call_issuer.journal.is_open());
    g.a.cancel_call(&term).await.expect("in the KV, synced");
    let g = restarted(g, &p, &again, |dir| {
        let path = journal_of(dir, &me);
        std::fs::remove_dir(&path).unwrap();
        std::fs::rename(path.with_extension("kept"), &path).unwrap();
    }).await;
    assert!(until(|| g.ctx().call_issuer.is_revoked(&term), Duration::from_secs(20)).await, "held as cancelled");
    let key = call_checkpoint_key(&g.gateway(), &term);
    super::state_machine::write_owned_kv(g.ctx(), &key, b"a member's".to_vec());
    let seq = || g.kv(&key).and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok()).and_then(|v| v["checkpoint"]["seq"].as_u64());
    assert!(until(|| seq() == Some(2), Duration::from_secs(20)).await, "{:?}", seq());
    let g = restarted(g, &p, &again, |dir| std::fs::remove_dir_all(dir.join("persist").join(me.to_string()).join("kv")).unwrap()).await;
    assert!(g.ctx().call_issuer.is_revoked(&term), "from the journal alone");
    g.a.shutdown().await;
    p.a.shutdown().await;
    for d in [&g.dir, &p.dir, &cert_dir] {
        let _ = std::fs::remove_dir_all(d);
    }
}

/// **Each call is answered within the time one entry may take, however many wait**, on a new file too, whose salt the first of them writes. Seen failing
/// first: twelve calls at a disk that does not answer in time were refused one after another.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn no_call_waits_for_the_others_time() {
    let dir = test_dir(&format!("journal-slow-{}", crate::test_util::alloc_port()));
    std::fs::create_dir_all(&dir).unwrap();
    let j = Arc::new(CallJournal::default());
    let bound = Duration::from_millis(400);
    j.slow_for_test(&dir.join("issued.journal"), 3 * bound, bound);
    let target = NodeId::new("127.0.0.1", 4_000).unwrap();
    let began = std::time::Instant::now();
    let mut calls = tokio::task::JoinSet::new();
    for n in 0..1_500 {
        let (j, target) = (Arc::clone(&j), target.clone());
        calls.spawn(async move { j.issued(&format!("c{n}"), &target, tag(), 1_000, 9_000, None).await });
    }
    let sent = calls.join_all().await.into_iter().filter(Result::is_ok).count();
    let took = began.elapsed();
    drop(j.close());
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(sent, 0);
    assert!(took < 4 * bound, "the last was answered after {took:?}");
}

/// **A file that cannot be read stops no start** and is counted; the doctor's words name it; and the gateway still puts each call and
/// each cancel on disk, in its KV log, as one with no journal does.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_journal_that_cannot_be_read_stops_no_start_and_no_call() {
    let opts = Opts { mint: true, persist: true, tools: true, gossip_port: Some(crate::test_util::alloc_port()), ..Opts::default() };
    let dir = test_dir(&opts.gossip_port.unwrap().to_string());
    let _ = std::fs::remove_dir_all(&dir);
    let path = journal_of(&dir, &NodeId::new("127.0.0.1", opts.gossip_port.unwrap()).unwrap());
    assert_eq!(call_journal::finding(&path), None, "nothing to say of a file that is not there");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    // A directory in its place: it can be neither read nor opened.
    std::fs::create_dir(&path).unwrap();
    assert!(call_journal::finding(&path).unwrap().contains("cannot be read"));
    let n = node(opts).await;
    let journal = &n.ctx().call_issuer.journal;
    assert_eq!((journal.is_open(), journal.unreadable.load(Ordering::Relaxed)), (false, 1));
    assert!(n.client_call("quick").await["error"].is_null());
    let term = n.ctx().call_issuer.issued_terms().pop().unwrap();
    n.ctx().wal.get().expect("persists").poison_for_test("the disk is gone").await.unwrap();
    assert!(matches!(call_issuer::revoke_call(n.ctx(), &term).await, Err(call_issuer::RevokeRefusal::NotDurable(_))), "the KV log is what it is written to");
    n.a.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
}

/// **More calls at once than the journal's queue holds all get their entry**: they wait for a place, where a use of a grant or a decision
/// would be refused. Seen failing first: past 1 024 each was refused, and its call with it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_burst_of_calls_waits_for_a_place() {
    let dir = test_dir(&format!("journal-burst-{}", crate::test_util::alloc_port()));
    let _ = std::fs::remove_dir_all(&dir);
    let j = Arc::new(CallJournal::default());
    j.open(&dir.join("issued.journal"), 1_000, 10);
    let target = NodeId::new("127.0.0.1", 4_000).unwrap();
    let mut calls = tokio::task::JoinSet::new();
    for n in 0..5_000 {
        let (j, target) = (Arc::clone(&j), target.clone());
        calls.spawn(async move { j.issued(&format!("c{n}"), &target, tag(), 1_000, 9_000, None).await });
    }
    let refused = calls.join_all().await.into_iter().filter_map(Result::err).collect::<Vec<_>>();
    drop(j.close());
    let written = super::journal::read_journal(&dir.join("issued.journal")).unwrap().len();
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!((refused.first(), written), (None, 5_001), "each, and the salt");
}

fn handle(principal: &str, id: &str) -> CallHandle {
    CallHandle { door: "mcp", principal: principal.into(), names: ["s".into(), id.into()] }
}

/// **A file that drops calls says by when**, for a start whose clock was set back since: that time outlives every call, and the newest alone is kept. While a leap
/// of the clock is not believed it is two: until when calls from before went, and until when those that came after. A start takes the one it can
/// believe. Seen failing without the line.
#[tokio::test]
async fn a_file_that_drops_calls_says_by_when() {
    use crate::mandate::Moment;
    let dir = test_dir(&format!("journal-{}", crate::test_util::alloc_port()));
    let _ = std::fs::remove_dir_all(&dir);
    let path = dir.join("issued.journal");
    let target = NodeId::new("127.0.0.1", 4_000).unwrap();
    let j = CallJournal::default();
    j.open(&path, 1_000, 10);
    let many = |from: usize, at_ms: u64, until_ms: u64| { let (j, target) = (&j, &target); async move {
        for n in from..from + 1_100 { j.issued(&format!("c{n}"), target, tag(), at_ms, until_ms, None).await.unwrap(); }
    } };
    let says = || super::grant_journals::readings(&path);
    many(0, 1_000, 2_000).await;
    j.trim(0, 5_000, 10).await;
    let once = says();
    many(1_100, 5_001, 6_000).await;
    j.trim(0, 7_000, 10).await;
    let again = says();
    many(2_200, 90_000, 91_000).await;
    j.issued("before", &target, tag(), 7_500, 80_000, None).await.unwrap();
    j.trim(0, Moment { forget_ms: 8_000, leapt_ms: 90_000, ..95_000.into() }, 10).await;
    let mut leapt = says();
    leapt.sort_unstable();
    drop(j.close());
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!((once, again, leapt), (vec![5_000], vec![7_000], vec![7_500, 8_000, 95_000]), "the last with the call from before, which is kept");
}

/// **What the file gives back, and what it does not**: a call whose window has not ended, with its provider, its cancel and its name;
/// not one that ended, not an entry of a later form, which is counted and named by the doctor; and a name joined or split
/// another way is another name. A rewrite keeps the same and the salt.
#[tokio::test]
async fn the_file_gives_back_the_calls_that_have_not_ended() {
    let dir = test_dir(&format!("journal-{}", crate::test_util::alloc_port()));
    let _ = std::fs::remove_dir_all(&dir);
    let path = dir.join("issued.journal");
    let target = NodeId::new("127.0.0.1", 4_000).unwrap();
    let j = CallJournal::default();
    assert!(j.open(&path, 1_000, 10).is_empty());
    assert!(j.earlier(&handle("alice", "1")).is_none());
    // Enough that ended to be worth a rewrite, and two first calls at once: one salt serves both.
    let (a, b) = (handle("alice", "1"), handle("alice", "2"));
    let (first, second) = tokio::join!(j.issued("c1", &target, tag(), 1_000, 9_000, Some(&a)), j.issued("c2", &target, tag(), 1_001, 9_000, Some(&b)));
    first.and(second).unwrap();
    j.issued("anonymous", &target, tag(), 1_002, 9_000, None).await.unwrap();
    j.revoked("c2", 2, 1_500, 9_000).await.unwrap();
    for n in 0..1_100 {
        j.issued(&format!("ended{n}"), &target, tag(), 1_000, 2_000, Some(&handle("alice", "gone"))).await.unwrap();
    }
    assert!(j.earlier(&a).is_none(), "a call of this process is found in the door's table, not here");
    drop(j.close());

    let read = |now: u64| {
        let path = path.clone();
        async move {
            let j = CallJournal::default();
            let deadline = std::time::Instant::now() + Duration::from_secs(10);
            loop {
                let calls = j.open(&path, now, 10);
                if j.is_open() || std::time::Instant::now() > deadline {
                    return (j, calls.into_iter().map(|c| (c.term, c.revoked)).collect::<Vec<_>>());
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        }
    };
    let expected = vec![("c1".to_string(), None), ("c2".to_string(), Some((2, 1_500))), ("anonymous".to_string(), None)];
    let (j, calls) = read(5_000).await;
    assert_eq!(calls, expected);
    let named = |j: &CallJournal| [&a, &b, &handle("alice", "gone"), &handle("bob", "1"), &CallHandle { names: ["s1".into(), String::new()], ..a.clone() }, &CallHandle { door: "a2a", ..a.clone() }].map(|h| j.earlier(h));
    let found = [Some("c1".to_string()), Some("c2".to_string()), None, None, None, None];
    assert_eq!(named(&j), found);
    let before = std::fs::metadata(&path).unwrap().len();
    j.trim(3, 5_000, 10).await;
    assert!(std::fs::metadata(&path).unwrap().len() * 100 < before, "rewritten to what is held");
    j.issued("after", &target, tag(), 5_000, 9_000, None).await.unwrap();
    drop(j.close());

    let (j, calls) = read(5_000).await;
    assert_eq!((calls.len(), named(&j)), (4, found.clone()), "the names are found after a rewrite: its salt is kept");
    j.forget_ended(|term| term == "c2");
    assert_eq!(named(&j)[..2], [None, Some("c2".to_string())]);
    drop(j.close());
    assert_eq!(call_journal::finding(&path), None);
    let mut file = std::fs::read(&path).unwrap();
    let later = br#"{"v":4,"e":"issued","term":"x"}"#;
    file.extend(super::journal::frame(later).unwrap());
    std::fs::write(&path, file).unwrap();
    assert!(call_journal::finding(&path).unwrap().contains("holds 1 entries"));
    let (j, calls) = read(9_011).await;
    assert_eq!((calls.len(), j.undecoded.load(Ordering::Relaxed)), (0, 1), "past their windows and the skew none is held");
    drop(j.close());
    let _ = std::fs::remove_dir_all(&dir);
}

/// **The doctor says so where it cannot look**: behind a directory that is the node's user's alone another user sees no file, which is not the same as
/// there being none. Seen failing first: nothing was said.
#[cfg(unix)]
#[test]
fn the_doctor_says_that_it_cannot_see_the_file() {
    use std::os::unix::fs::PermissionsExt as _;
    let d = test_dir(&format!("unseen-{}", crate::test_util::alloc_port()));
    let own = d.join("calls");
    std::fs::create_dir_all(&own).unwrap();
    let path = own.join("issued.journal");
    std::fs::write(&path, b"").unwrap();
    std::fs::set_permissions(&own, std::fs::Permissions::from_mode(0o000)).unwrap();
    // Root sees everything.
    let sees = std::fs::read_dir(&own).is_ok();
    let said = call_journal::finding(&path);
    std::fs::set_permissions(&own, std::fs::Permissions::from_mode(0o700)).unwrap();
    let _ = std::fs::remove_dir_all(&d);
    assert!(sees || said.as_ref().is_some_and(|s| s.contains("cannot be seen from this user")), "{said:?}");
}
