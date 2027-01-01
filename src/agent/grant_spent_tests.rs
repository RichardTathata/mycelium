//! Identity-and-lifecycle I7-S, PR 2: **the spent-decision memory** — the addressed node's own record of the answers
//! it gave to grant requests, which a member's tombstone cannot delete, and the start fence where it cannot remember.
//! A child of `client_grant_tests`, for its fleet and decision helpers.
//!
//! The forged-record test has **a second member** tombstone each answer over gossip; the restart test restarts over
//! the same directory, with the journal and without what it held.

use super::*;
use crate::agent::action_evaluator::RecordKind;

fn key_of(request: &str) -> String {
    format!("grant/{}/{request}", crate::agent::gateway_authority::grant_holder_segment(FORECASTER))
}

fn memory(stats: &serde_json::Value, field: &str) -> Option<u64> {
    stats["grant_decision_memory"][field].as_u64()
}

/// Shut `a` down and wait until nothing holds its context: its journals are owned by one handle at a time, so a
/// restart over the same directory needs the last one gone.
async fn stopped(a: Arc<GossipAgent>) {
    a.shutdown().await;
    let held = Arc::downgrade(&a.task_ctx);
    drop(a);
    assert!(until(|| held.strong_count() == 0, Duration::from_secs(10)).await, "the stopped node's context is released");
}

/// **A decision replayed after a member tombstones its answer is refused, from the node's own record, and counted**
/// (#813's review, F1, the replay half; I7-S, PR 2). Two members: A, the gateway the decisions are addressed to, and B.
/// The treasurer signs an issue of one request, a refusal of a second, an issue and then a revocation of a third; a
/// bearer issues a fourth. Each is answered `200`. Then **B** tombstones each answer over gossip — `issued`, `refused`,
/// `checkpoint`, `issued` — and the same bodies are sent again, inside their window: the issues and the refusal are
/// refused `409 already_answered`, nothing is written again, the evaluator is not asked a second time, and `/stats`
/// counts three `answered_off_record`. The revocation A writes back by itself (#1167), while nobody asks; revoked again after that, it is
/// `already_revoked`. (Where it does not stand whole it is re-stated: `an_issuing_node_whose_store_is_full_revokes_all_the_same`.) Seen failing first:
/// before the change every issue and refusal replay was answered `200` — two `grant.issue` records from one
/// signature, a second refusal.
#[tokio::test]
async fn a_decision_replayed_after_a_member_tombstones_its_answer_is_refused_and_counted() {
    let dir_a = scratch("spent-a");
    let dir_b = scratch("spent-b");
    let certs = dir_a.join("tls");
    let http_a = alloc_port();
    let (a, _) = started_as(&dir_a, http_a, &Node { certs: certs.clone(), bootstrap: vec![], authority: true, port: None }, true).await;
    let (b, _) = started_as(&dir_b, alloc_port(), &Node { certs: certs.clone(), bootstrap: vec![a.node_id().clone()], authority: false, port: None }, false).await;
    let _ = forecaster_key_in(&a, &certs, &dir_a.join("client"));
    let treasurer = client_key_in(&a, &certs, &dir_a.join("client-treasurer"), "treasurer");
    let mut requests = Vec::new();
    for i in 0..4 {
        let (status, asked) = http(http_a, "fc-secret", reqwest::Method::POST, "/gateway/grants/request", Some(serde_json::json!({"tool": TOOL, "arguments": {"city": "Lyon", "n": i}}))).await;
        assert_eq!(status, 200, "{asked}");
        requests.push(asked["request"].as_str().unwrap().to_string());
    }
    let node = a.node_id().to_string();
    let now = mycelium_core::sim_seam::wall_now_ms();
    let issue = serde_json::json!({"decision": "issue", "ttl_secs": 600, "signed": signed_at(&treasurer, &node, &requests[0], "issue", Some(600), None, now)});
    let refuse = serde_json::json!({"decision": "refuse", "reason": "no", "signed": signed_at(&treasurer, &node, &requests[1], "refuse", None, Some("no"), now)});
    let issue_2 = serde_json::json!({"decision": "issue", "ttl_secs": 600, "signed": signed_at(&treasurer, &node, &requests[2], "issue", Some(600), None, now)});
    let revoke = serde_json::json!({"reason": "r", "signed": signed_at(&treasurer, &node, &requests[2], "revoke", None, Some("r"), now)});
    let bearer = serde_json::json!({"decision": "issue", "ttl_secs": 60});
    let first = [
        post_decision(http_a, "relay-secret", &requests[0], issue.clone()).await,
        post_decision(http_a, "relay-secret", &requests[1], refuse.clone()).await,
        post_decision(http_a, "relay-secret", &requests[2], issue_2).await,
        post_revoke(http_a, "relay-secret", &requests[2], revoke.clone()).await,
        post_decision(http_a, "treasurer-secret", &requests[3], bearer.clone()).await,
    ];

    // B tombstones each answer, over gossip.
    let answers = [format!("{}/issued", key_of(&requests[0])), format!("{}/refused", key_of(&requests[1])), format!("{}/checkpoint", key_of(&requests[2])), format!("{}/issued", key_of(&requests[3]))];
    let reached_b = until(|| answers.iter().all(|k| b.kv().get(k.as_str()).is_some()), Duration::from_secs(15)).await;
    for k in &answers {
        assert!(b.kv().delete(k.as_str()), "B tombstones {k}");
    }
    // Each by itself: the revocation does not stay deleted. That B's deletion of it reached A is what A counts when it writes it back.
    let at_a = |k: &String| mycelium_core::ops::kv_get(&a.task_ctx, k);
    let gone = until(|| [0, 1, 3].iter().all(|i| at_a(&answers[*i]).is_none()), Duration::from_secs(15)).await;
    let whole = || crate::agent::grant_revocations::stands_whole(&a.task_ctx, &key_of(&requests[2]));
    let written_back = until(|| a.task_ctx.grant_decisions_spent.reasserted.load(std::sync::atomic::Ordering::Relaxed) >= 1 && whole(), Duration::from_secs(15)).await;

    let replays = [
        ("ISSUE", post_decision(http_a, "relay-secret", &requests[0], issue).await, "already_answered"),
        ("REFUSAL", post_decision(http_a, "relay-secret", &requests[1], refuse).await, "already_answered"),
        ("BEARER", post_decision(http_a, "treasurer-secret", &requests[3], bearer).await, "already_answered"),
    ];
    let revoked_again = post_revoke(http_a, "relay-secret", &requests[2], revoke).await;
    let rewritten: Vec<bool> = answers.iter().map(|k| mycelium_core::ops::kv_get(&a.task_ctx, k).is_some()).collect();
    let (_, stats) = http(http_a, "treasurer-secret", reqwest::Method::GET, "/stats", None).await;
    b.shutdown().await;
    a.shutdown().await;
    let journal = journal_of(&dir_a);
    for d in [&dir_a, &dir_b] {
        let _ = std::fs::remove_dir_all(d);
    }

    for answer in &first {
        assert_eq!(answer.0, 200, "the first answer: {}", answer.1);
    }
    assert!(reached_b && gone && written_back, "the answers reached B {reached_b}, B's tombstones A {gone}, and A wrote its revocation back {written_back}");
    for (what, answer, done) in &replays {
        assert_eq!(code(answer), (409, Some((*done).into())), "REPLAYED: the {what} was admitted again: {}", answer.1);
        assert!(answer.1["detail"].as_str().unwrap_or_default().contains("its own record of the answer holds it"), "{what}: {}", answer.1);
    }
    assert_eq!(code(&revoked_again), (409, Some("already_revoked".into())), "it stands: {}", revoked_again.1);
    assert_eq!(rewritten, [false, false, true, false], "nothing written again but the revocation");
    assert_eq!((memory(&stats, "answered_off_record"), memory(&stats, "revocations_restated")), (Some(3), Some(0)), "COUNTED: {stats}");
    let decided = |op: &str| journal.iter().filter(|r| r.kind == RecordKind::Decided && evaluated(r) && r.operation == op).count();
    assert_eq!((decided("grant.issue"), decided("grant.refuse"), decided("grant.revoke")), (3, 1, 1), "EVALUATOR: asked once per answer");
}

/// **The memory survives a restart over its journal; where it cannot remember, the start fence holds** (I7-S, PR 2).
/// A gateway whose drift bound is 2 s issues a request under a signed decision. It restarts over the same directory;
/// a member's tombstone of the answer is then the KV's — and the same body, sent again, is refused `409
/// already_answered` and counted: the journal folded it back (`remembers` true). Then a frame that is no entry is
/// written into the journal and the gateway restarts again: it can no longer vouch for every earlier answer, so a
/// signed decision on a second request, signed before this start, is refused `409 decision_predates_start` and counted;
/// once the fence (the drift bound ahead, 2 s) has passed, a fresh signature on the same request is admitted, and the
/// first request's replay is still refused from the journal. Seen failing first: before the change the replay after
/// the restart was answered `200`; and with the fence planted out (`fenced` returning `None`), the signature from
/// before the start was admitted.
#[tokio::test]
async fn the_memory_survives_a_restart_and_the_start_fence_holds_where_it_cannot_remember() {
    let dir = scratch("spent-restart");
    let (http_port, port) = (alloc_port(), alloc_port());
    let node_cfg = Node { certs: dir.join("tls"), bootstrap: vec![], authority: true, port: Some(port) };
    let start = || async {
        let (id, mut cfg) = config(&dir, http_port, &node_cfg);
        cfg.max_clock_drift_ms = 2_000;
        let a = Arc::new(GossipAgent::new(id, cfg));
        a.start().await.expect("starts");
        std::mem::forget(a.mcp().register_mcp_tool(TOOL, serde_json::json!({"type": "object"}), move |_| async move { Ok(serde_json::json!("sunny")) }));
        a
    };
    let a = start().await;
    let _ = forecaster_key(&a, &dir);
    let treasurer = client_key_in(&a, &dir.join("tls"), &dir.join("client-treasurer"), "treasurer");
    let mut requests = Vec::new();
    for i in 0..2 {
        let (status, asked) = http(http_port, "fc-secret", reqwest::Method::POST, "/gateway/grants/request", Some(serde_json::json!({"tool": TOOL, "arguments": {"city": "Nancy", "n": i}, "window_secs": 600}))).await;
        assert_eq!(status, 200, "{asked}");
        requests.push(asked["request"].as_str().unwrap().to_string());
    }
    let node = a.node_id().to_string();
    let issue = serde_json::json!({"decision": "issue", "ttl_secs": 600, "signed": signed_at(&treasurer, &node, &requests[0], "issue", Some(600), None, mycelium_core::sim_seam::wall_now_ms())});
    let first = post_decision(http_port, "relay-secret", &requests[0], issue.clone()).await;
    let early = serde_json::json!({"decision": "issue", "ttl_secs": 600, "signed": signed_at(&treasurer, &node, &requests[1], "issue", Some(600), None, mycelium_core::sim_seam::wall_now_ms())});
    stopped(a).await;

    // The first restart: the journal is whole.
    let a = start().await;
    let issued = format!("{}/issued", key_of(&requests[0]));
    let held_after_restart = mycelium_core::ops::kv_get(&a.task_ctx, &issued).is_some();
    assert!(a.kv().delete(issued.as_str()), "a member's tombstone");
    let replay_after_restart = post_decision(http_port, "relay-secret", &requests[0], issue.clone()).await;
    let (_, stats_1) = http(http_port, "treasurer-secret", reqwest::Method::GET, "/stats", None).await;
    stopped(a).await;

    // A frame that is no entry: the memory can no longer vouch for every earlier answer.
    let journal_path = dir.join("persist").join(&node).join("grants").join("decisions.journal");
    {
        let raw = crate::agent::journal::Journal::open(&journal_path, "test/garbage").expect("the journal opens");
        raw.append(b"not an entry".to_vec()).await.expect("appended");
    }
    let a = start().await;
    let fenced = post_decision(http_port, "relay-secret", &requests[1], early).await;
    let replay_fenced = post_decision(http_port, "relay-secret", &requests[0], issue).await;
    let passed = until(|| a.task_ctx.grant_decisions_spent.fenced(mycelium_core::sim_seam::wall_now_ms(), 2_000).is_none(), Duration::from_secs(10)).await;
    let fresh = serde_json::json!({"decision": "issue", "ttl_secs": 600, "signed": signed_at(&treasurer, &node, &requests[1], "issue", Some(600), None, mycelium_core::sim_seam::wall_now_ms())});
    let after_fence = post_decision(http_port, "relay-secret", &requests[1], fresh).await;
    let (_, stats_2) = http(http_port, "treasurer-secret", reqwest::Method::GET, "/stats", None).await;
    a.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);

    assert_eq!(first.0, 200, "{}", first.1);
    assert!(held_after_restart, "the answer was on the WAL");
    assert_eq!(code(&replay_after_restart), (409, Some("already_answered".into())), "RESTART: the replay was admitted after the restart: {}", replay_after_restart.1);
    assert_eq!((memory(&stats_1, "answered_off_record"), stats_1["grant_decision_memory"]["remembers"].as_bool()), (Some(1), Some(true)), "{stats_1}");
    assert_eq!(code(&fenced), (409, Some("decision_predates_start".into())), "FENCE: a signature from before the start was admitted: {}", fenced.1);
    assert_eq!(code(&replay_fenced), (409, Some("already_answered".into())), "the journal's answers still hold: {}", replay_fenced.1);
    assert!(passed, "the fence passed");
    assert_eq!(after_fence.0, 200, "a fresh signature after the fence: {}", after_fence.1);
    assert_eq!(
        (memory(&stats_2, "before_start"), memory(&stats_2, "journal_undecoded"), stats_2["grant_decision_memory"]["remembers"].as_bool()),
        (Some(1), Some(1), Some(false)),
        "{stats_2}"
    );
}

/// **An issue reads `…/checkpoint` only as this node's, for this request** (I7-S, PR 2; #819's review: `seq` was read
/// unverified, so a member's forged sequence ≥ 2 blocked an issue as `already_revoked`). Three requests, a checkpoint
/// written beside each before it is issued:
/// - another request's genuine revocation checkpoint (sequence 2, this node's signature, the other grant's scope),
///   copied over: not this request's — read as absent, counted, and the issue admitted;
/// - a checkpoint for this request's scope at sequence 5, signed by a key that is not this node's: forged — read as
///   absent, counted, and the issue admitted;
/// - a checkpoint for this request's scope at sequence 2, signed by this node — what an earlier revocation of it would
///   have left, which this node's memory no longer holds: `409 already_revoked`, and the checkpoint unchanged.
///
/// Seen failing first: before the change the first two were refused `already_revoked`.
#[tokio::test]
async fn an_issue_reads_a_checkpoint_only_as_this_nodes_for_this_request() {
    let (dir, http_port, a, _ran, treasurer, requests) = decision_fleet("spent-checkpoint", 4).await;
    let node = a.node_id().to_string();
    let now = mycelium_core::sim_seam::wall_now_ms();
    let issue = |request: &str| serde_json::json!({"decision": "issue", "ttl_secs": 600, "signed": signed_at(&treasurer, &node, request, "issue", Some(600), None, now)});
    let _ = post_decision(http_port, "relay-secret", &requests[0], issue(&requests[0])).await;
    let revoked = post_revoke(http_port, "relay-secret", &requests[0], serde_json::json!({"reason": "r", "signed": signed_at(&treasurer, &node, &requests[0], "revoke", None, Some("r"), now)})).await;
    let copied = mycelium_core::ops::kv_get(&a.task_ctx, &format!("{}/checkpoint", key_of(&requests[0]))).unwrap();
    let checkpoint_for = |request: &str, seq: u64, key: &ed25519_dalek::SigningKey| {
        let cp = crate::mandate::authority::RevocationCheckpoint {
            authority: crate::mandate::PrincipalId::new(crate::agent::gateway_caller::node_principal(a.node_id())).unwrap(),
            scope: format!("{}{request}", crate::mandate::grant::GRANT_SCOPE_PREFIX),
            seq,
            issued_at_ms: now,
            revoked: std::iter::once(crate::mandate::TermId::new(request).unwrap()).collect(),
        };
        bytes::Bytes::from(serde_json::to_vec(&crate::mandate::test_sign::checkpoint(key, cp, a.fleet_id().unwrap())).unwrap())
    };
    let stranger = ed25519_dalek::SigningKey::from_bytes(&[7u8; 32]);
    let own = a.task_ctx.tls.get().unwrap().signing_key();
    let planted = [copied, checkpoint_for(&requests[2], 5, &stranger), checkpoint_for(&requests[3], 2, &own)];
    for (request, bytes) in requests[1..].iter().zip(planted.iter()) {
        assert!(a.kv().set(format!("{}/checkpoint", key_of(request)), bytes.clone()));
    }
    let answers: Vec<_> = futures_util::future::join_all(requests[1..].iter().map(|r| post_decision(http_port, "relay-secret", r, issue(r)))).await;
    let held: serde_json::Value = mycelium_core::ops::kv_get(&a.task_ctx, &format!("{}/checkpoint", key_of(&requests[3]))).and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
    let (_, stats) = http(http_port, "treasurer-secret", reqwest::Method::GET, "/stats", None).await;
    // The node takes its own up and writes it at the revocation key too (#1167), at some moment near the issue: the answer is the same once it
    // has, and where it stands at that key and is not remembered.
    let (spent, last) = (&a.task_ctx.grant_decisions_spent, key_of(&requests[3]));
    let now_held = || spent.held(&last, a.task_ctx.hlc.decision_now_ms());
    let taken_up = until(|| now_held() == Some(crate::agent::grant_spent::Answer::Revoked) && crate::agent::grant_revocations::stands_whole(&a.task_ctx, &last), Duration::from_secs(15)).await;
    let once_taken_up = post_decision(http_port, "relay-secret", &requests[3], issue(&requests[3])).await;
    spent.forget_for_test(&last);
    let not_remembered = post_decision(http_port, "relay-secret", &requests[3], issue(&requests[3])).await;
    a.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
    assert!(taken_up);
    for answer in [&once_taken_up, &not_remembered] {
        assert_eq!(code(answer), (409, Some("already_revoked".into())), "TAKEN UP: {}", answer.1);
    }
    assert_eq!(revoked.0, 200, "{}", revoked.1);
    assert_eq!(answers[0].0, 200, "COPIED: another request's checkpoint blocked the issue: {}", answers[0].1);
    assert_eq!(answers[1].0, 200, "FORGED: a checkpoint no key of this node signed blocked the issue: {}", answers[1].1);
    assert_eq!(code(&answers[2]), (409, Some("already_revoked".into())), "MONOTONIC: {}", answers[2].1);
    assert_eq!(held["checkpoint"]["seq"].as_u64(), Some(2), "the later checkpoint stands: {held}");
    assert_eq!(memory(&stats, "checkpoints_unverified"), Some(2), "COUNTED: {stats}");
}

/// **A journal that did not exist before this start remembers nothing** (#886's review, finding 1, the reviewer's probe
/// as a test). A gateway issues under a signed decision; it stops; **only** its `grants/decisions.journal` is deleted,
/// the WAL kept; it restarts, so the KV comes back with the answer and the memory without it. A member tombstones
/// `…/issued`, and the same signed body is sent again: refused `409 decision_predates_start` — the node cannot vouch
/// for what an earlier process answered, so it fences the issues that process could have admitted — and one
/// `grant.issue` record stands. Seen failing first: with `remembers` set for a journal created at this start, the
/// replay was answered `200`, two `grant.issue` records from one signature.
#[tokio::test]
async fn a_journal_deleted_with_the_wal_kept_remembers_nothing_and_the_fence_holds() {
    let dir = scratch("spent-deleted");
    let (http_port, port) = (alloc_port(), alloc_port());
    let node_cfg = Node { certs: dir.join("tls"), bootstrap: vec![], authority: true, port: Some(port) };
    let start = || async {
        let (id, cfg) = config(&dir, http_port, &node_cfg);
        let a = Arc::new(GossipAgent::new(id, cfg));
        a.start().await.expect("starts");
        std::mem::forget(a.mcp().register_mcp_tool(TOOL, serde_json::json!({"type": "object"}), move |_| async move { Ok(serde_json::json!("sunny")) }));
        a
    };
    let a = start().await;
    let _ = forecaster_key(&a, &dir);
    let treasurer = client_key_in(&a, &dir.join("tls"), &dir.join("client-treasurer"), "treasurer");
    let (status, asked) = http(http_port, "fc-secret", reqwest::Method::POST, "/gateway/grants/request", Some(serde_json::json!({"tool": TOOL, "arguments": {"city": "Metz"}, "window_secs": 600}))).await;
    assert_eq!(status, 200, "{asked}");
    let request = asked["request"].as_str().unwrap().to_string();
    let node = a.node_id().to_string();
    let issue = serde_json::json!({"decision": "issue", "ttl_secs": 600, "signed": signed_at(&treasurer, &node, &request, "issue", Some(600), None, mycelium_core::sim_seam::wall_now_ms())});
    let first = post_decision(http_port, "relay-secret", &request, issue.clone()).await;
    stopped(a).await;
    let journal_path = dir.join("persist").join(&node).join("grants").join("decisions.journal");
    let deleted = std::fs::remove_file(&journal_path).is_ok();

    let a = start().await;
    let issued = format!("{}/issued", key_of(&request));
    let back_from_wal = mycelium_core::ops::kv_get(&a.task_ctx, &issued).is_some();
    assert!(a.kv().delete(issued.as_str()), "a member's tombstone");
    let replay = post_decision(http_port, "relay-secret", &request, issue).await;
    let (_, stats) = http(http_port, "treasurer-secret", reqwest::Method::GET, "/stats", None).await;
    a.shutdown().await;
    let journal = journal_of(&dir);
    let _ = std::fs::remove_dir_all(&dir);

    assert_eq!(first.0, 200, "{}", first.1);
    assert!(deleted && back_from_wal, "the journal deleted, the answer back from the WAL");
    assert_eq!(code(&replay), (409, Some("decision_predates_start".into())), "REPLAYED: a deleted journal let the same signed body be admitted again: {}", replay.1);
    assert_eq!((memory(&stats, "before_start"), stats["grant_decision_memory"]["remembers"].as_bool()), (Some(1), Some(false)), "{stats}");
    assert_eq!(journal.iter().filter(|r| r.kind == RecordKind::Decided && evaluated(r) && r.operation == "grant.issue").count(), 1, "one grant.issue record");
}

/// **An answer whose write did not establish durability is not withdrawn from the journal** (#886's review, finding
/// 3). The WAL may still hold such a write and restore it at a restart (`ReceiptError::DurabilityNotEstablished`), so
/// a withdrawal journaled for it would leave the KV answering while the memory had forgotten. A gateway's WAL writer is
/// poisoned; a signed issue is refused `503 not_durable` (in this process the answer is forgotten, so a retry could be
/// made); the gateway restarts; a member tombstones whatever the WAL brought back of the answer; the same signed body
/// is refused `409 already_answered` from the journal. Seen failing first: with the withdrawal journaled on every
/// failed write, the replay after the restart was answered `200`.
#[tokio::test]
async fn an_answer_whose_durability_was_not_established_stays_on_the_journal_across_a_restart() {
    let dir = scratch("spent-undurable");
    let (http_port, port) = (alloc_port(), alloc_port());
    let node_cfg = Node { certs: dir.join("tls"), bootstrap: vec![], authority: true, port: Some(port) };
    let start = || async {
        let (id, cfg) = config(&dir, http_port, &node_cfg);
        let a = Arc::new(GossipAgent::new(id, cfg));
        a.start().await.expect("starts");
        std::mem::forget(a.mcp().register_mcp_tool(TOOL, serde_json::json!({"type": "object"}), move |_| async move { Ok(serde_json::json!("sunny")) }));
        a
    };
    let a = start().await;
    let _ = forecaster_key(&a, &dir);
    let treasurer = client_key_in(&a, &dir.join("tls"), &dir.join("client-treasurer"), "treasurer");
    let (status, asked) = http(http_port, "fc-secret", reqwest::Method::POST, "/gateway/grants/request", Some(serde_json::json!({"tool": TOOL, "arguments": {"city": "Toul"}, "window_secs": 600}))).await;
    assert_eq!(status, 200, "{asked}");
    let request = asked["request"].as_str().unwrap().to_string();
    let node = a.node_id().to_string();
    let issue = serde_json::json!({"decision": "issue", "ttl_secs": 600, "signed": signed_at(&treasurer, &node, &request, "issue", Some(600), None, mycelium_core::sim_seam::wall_now_ms())});
    a.task_ctx.wal.get().expect("the node persists").poison_for_test("the disk is gone").await.unwrap();
    let refused = post_decision(http_port, "relay-secret", &request, issue.clone()).await;
    stopped(a).await;

    let a = start().await;
    for suffix in ["issued", "checkpoint"] {
        let k = format!("{}/{suffix}", key_of(&request));
        if mycelium_core::ops::kv_get(&a.task_ctx, &k).is_some() {
            assert!(a.kv().delete(k.as_str()), "a member's tombstone");
        }
    }
    let replay = post_decision(http_port, "relay-secret", &request, issue).await;
    a.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);

    assert_eq!(code(&refused), (503, Some("not_durable".into())), "{}", refused.1);
    assert_eq!(code(&replay), (409, Some("already_answered".into())), "RESTORED: an answer the WAL may restore was forgotten by the journal: {}", replay.1);
}

/// **A grant refused after its issue timed out stays refused at a restart** (#1152's review). The gateway's log stops
/// answering; the treasurer's issue is answered `503`, its record with the log. The log answers again and writes it; the
/// treasurer refuses the request, `200`. After a restart the holder is told `refused`, and no grant is at the key. And with
/// no refusal at all, a restart after such an issue brings no grant back that nobody was given; the request then reads
/// `pending`, and a decision on it is refused `already_answered`, since the decision journal keeps the issue it was not
/// certain of: the agent asks again.
#[tokio::test]
async fn a_grant_refused_after_its_issue_timed_out_stays_refused_across_a_restart() {
    for then_refused in [true, false] {
        let dir = scratch("spent-late-issue");
        let (http_port, port) = (alloc_port(), alloc_port());
        let node_cfg = Node { certs: dir.join("tls"), bootstrap: vec![], authority: true, port: Some(port) };
        let start = || async {
            let (id, mut cfg) = config(&dir, http_port, &node_cfg);
            cfg.wal_ack_timeout_ms = 400;
            let a = Arc::new(GossipAgent::new(id, cfg));
            a.start().await.expect("starts");
            std::mem::forget(a.mcp().register_mcp_tool(TOOL, serde_json::json!({"type": "object"}), move |_| async move { Ok(serde_json::json!("sunny")) }));
            a
        };
        let a = start().await;
        let _ = forecaster_key(&a, &dir);
        let treasurer = client_key_in(&a, &dir.join("tls"), &dir.join("client-treasurer"), "treasurer");
        let (status, asked) = http(http_port, "fc-secret", reqwest::Method::POST, "/gateway/grants/request", Some(serde_json::json!({"tool": TOOL, "arguments": {"city": "Metz"}, "window_secs": 600}))).await;
        assert_eq!(status, 200, "{asked}");
        let request = asked["request"].as_str().unwrap().to_string();
        let node = a.node_id().to_string();
        let signed = |what: &str, ttl: Option<u64>, why: Option<&str>| signed_at(&treasurer, &node, &request, what, ttl, why, mycelium_core::sim_seam::wall_now_ms());
        let wal = Arc::clone(a.task_ctx.wal.get().expect("the node persists"));
        // The issue's checkpoint is written, and the log stops before the grant itself. On a disk that needs more than the 400 ms for the
        // checkpoint the issue ends there, `not_durable`, and is asked for again, as it says.
        let hold = crate::agent::http::hold_issue_after_checkpoint(a.node_id());
        let post = || {
            let (request, issue) = (request.clone(), serde_json::json!({"decision": "issue", "ttl_secs": 600, "signed": signed("issue", Some(600), None)}));
            tokio::spawn(async move { post_decision(http_port, "relay-secret", &request, issue).await })
        };
        let (mut answer, cp, by) = (post(), format!("{}/checkpoint", key_of(&request)), std::time::Instant::now() + Duration::from_secs(20));
        while mycelium_core::ops::kv_get(&a.task_ctx, &cp).is_none() {
            assert!(std::time::Instant::now() < by, "the checkpoint");
            if answer.is_finished() {
                let ended = answer.await.unwrap();
                assert_eq!(code(&ended), (503, Some("not_durable".into())), "{}", ended.1);
                answer = post();
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        let release = wal.hold_writer_for_test().await;
        drop(hold);
        let issued = answer.await.unwrap();
        drop(release);
        assert_eq!(code(&issued), (503, Some("not_durable".into())), "{}", issued.1);
        assert!(!issued.1["detail"].as_str().unwrap().contains("no grant stands"), "nobody knows that yet: {}", issued.1);
        let deadline = std::time::Instant::now() + Duration::from_secs(20);
        while wal.sync().await.is_err() { assert!(std::time::Instant::now() < deadline, "the log never answered again"); }
        if then_refused {
            // The node's bound of 400 ms is for the issue. The refusal first takes the issue back on the same disk, and one
            // that needs longer is answered `not_durable`, the request still pending: the treasurer asks again, as told.
            let refused = loop {
                let refuse = serde_json::json!({"decision": "refuse", "reason": "no", "signed": signed("refuse", None, Some("no"))});
                let answer = post_decision(http_port, "relay-secret", &request, refuse).await;
                if code(&answer) != (503, Some("not_durable".into())) || std::time::Instant::now() > deadline { break answer; }
            };
            assert_eq!(refused.0, 200, "{}", refused.1);
        }
        // A crash: what the log holds now is what the next start reads, with no snapshot of this process's store over it.
        let kv = std::fs::read_dir(&dir).unwrap().filter_map(|e| e.ok()).map(|e| e.path()).find_map(|p| wal_file_under(&p)).expect("wal.bin");
        let bytes = std::fs::read(&kv).unwrap();
        stopped(a).await;
        drop(wal);
        let _ = std::fs::remove_file(kv.with_file_name("snapshot.bin"));
        std::fs::write(&kv, bytes).unwrap();

        let a = start().await;
        let (_, now) = http(http_port, "fc-secret", reqwest::Method::GET, &format!("/gateway/grants/request/{request}"), None).await;
        let grant = mycelium_core::ops::kv_get(&a.task_ctx, &format!("{}/issued", key_of(&request)));
        if !then_refused {
            let refuse = serde_json::json!({"decision": "refuse", "reason": "no", "signed": signed("refuse", None, Some("no"))});
            let late = post_decision(http_port, "relay-secret", &request, refuse).await;
            assert_eq!(code(&late), (409, Some("already_answered".into())), "{}", late.1);
        }
        a.shutdown().await;
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(now["state"], if then_refused { "refused" } else { "pending" }, "{now}");
        assert!(grant.is_none(), "a grant nobody was given is back at the key");
    }
}

/// `wal.bin` under `dir`, wherever the node put it.
fn wal_file_under(dir: &Path) -> Option<std::path::PathBuf> {
    if dir.file_name().is_some_and(|n| n == "wal.bin") {
        return Some(dir.to_path_buf());
    }
    std::fs::read_dir(dir).ok()?.filter_map(|e| e.ok()).find_map(|e| wal_file_under(&e.path()))
}

/// **A revocation the journal will not take is written all the same** (#886's confirm round, item 2). A revocation's
/// promise is to reach the agent's node and the provider through `…/checkpoint`; the memory adds almost
/// nothing to it, so it is journaled best-effort. The gateway's decision journal is stalled (every append ends
/// `DeliveryUnknown`), and the treasurer's signed revocation of an issued grant is answered `200`: the
/// sequence-2 checkpoint is in the KV, a call presenting the grant is refused as revoked, and `/stats` counts one
/// `revocation_journal_failures`. Seen failing first against the round-1 behaviour (`503 not_durable` before the KV
/// records, nothing written).
#[tokio::test]
async fn a_revocation_the_journal_will_not_take_is_written_all_the_same() {
    let dir = scratch("spent-revoke-stalled");
    let http_port = alloc_port();
    let (a, _ran) = started(&dir, http_port).await;
    let key = forecaster_key(&a, &dir);
    let treasurer = client_key_in(&a, &dir.join("tls"), &dir.join("client-treasurer"), "treasurer");
    let args = serde_json::json!({"city": "Arles"});
    let (status, asked) = http(http_port, "fc-secret", reqwest::Method::POST, "/gateway/grants/request", Some(serde_json::json!({"tool": TOOL, "arguments": args}))).await;
    assert_eq!(status, 200, "{asked}");
    let request = asked["request"].as_str().unwrap().to_string();
    let node = a.node_id().to_string();
    let now = mycelium_core::sim_seam::wall_now_ms();
    let issued = post_decision(http_port, "relay-secret", &request, serde_json::json!({"decision": "issue", "ttl_secs": 600, "signed": signed_at(&treasurer, &node, &request, "issue", Some(600), None, now)})).await;
    let grant: crate::mandate::grant::SignedMandateGrant = serde_json::from_slice(&mycelium_core::ops::kv_get(&a.task_ctx, &format!("{}/issued", key_of(&request))).unwrap()).unwrap();
    a.task_ctx.grant_decisions_spent.stall_journal_for_test();
    let revoked = post_revoke(http_port, "relay-secret", &request, serde_json::json!({"reason": "r", "signed": signed_at(&treasurer, &node, &request, "revoke", None, Some("r"), now)})).await;
    let checkpoint: serde_json::Value = mycelium_core::ops::kv_get(&a.task_ctx, &format!("{}/checkpoint", key_of(&request))).and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
    let called = mcp_call(http_port, &args, Some(presented(&grant, asked["resource"].as_str().unwrap(), &args, &key))).await;
    let (_, stats) = http(http_port, "treasurer-secret", reqwest::Method::GET, "/stats", None).await;
    a.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);

    assert_eq!(issued.0, 200, "{}", issued.1);
    assert_eq!(revoked.0, 200, "BLOCKED: a journal that will not take a revocation stopped it: {}", revoked.1);
    assert_eq!(checkpoint["checkpoint"]["seq"].as_u64(), Some(2), "the revoking checkpoint written: {checkpoint}");
    assert!(called.get("error").is_some() && called.to_string().contains("revoked"), "work under the grant is refused here: {called}");
    assert_eq!(memory(&stats, "revocation_journal_failures"), Some(1), "COUNTED: {stats}");
}

/// A node on its **first** start under `[persistence]` (the seeded journal removed: it remembers no earlier process),
/// serving the tool, its forecaster's and treasurer's certificates published.
async fn first_start(dir: &Path, http_port: u16, accept_unnamed: bool) -> (Arc<GossipAgent>, ed25519_dalek::SigningKey) {
    let node_cfg = Node { certs: dir.join("tls"), bootstrap: vec![], authority: true, port: None };
    let (id, mut cfg) = config(dir, http_port, &node_cfg);
    cfg.gateway_accept_unnamed_decisions = accept_unnamed;
    let seeded = dir.join("persist").join(id.to_string()).join("grants").join("decisions.journal");
    std::fs::remove_file(&seeded).expect("config() seeded the journal; a first start has none");
    let a = Arc::new(GossipAgent::new(id, cfg));
    a.start().await.expect("starts");
    std::mem::forget(a.mcp().register_mcp_tool(TOOL, serde_json::json!({"type": "object"}), move |_| async move { Ok(serde_json::json!("sunny")) }));
    let _ = forecaster_key(&a, dir);
    let treasurer = client_key_in(&a, &dir.join("tls"), &dir.join("client-treasurer"), "treasurer");
    (a, treasurer)
}

/// The treasurer's signed issue of the forecaster's request `request` at `t`, naming `shown`.
fn issue_naming(key: &ed25519_dalek::SigningKey, node: &str, request: &str, shown: &crate::Shown, t: u64) -> serde_json::Value {
    serde_json::json!({"decision": "issue", "ttl_secs": 600, "signed": crate::sign_grant_decision_naming(key, grant_test_signer::fleet_of(key, node), DECIDER, node, FORECASTER, request, "issue", Some(600), None, t, shown)})
}

fn record_at(a: &GossipAgent, key: &str) -> serde_json::Value {
    serde_json::from_slice(&mycelium_core::ops::kv_get(&a.task_ctx, key).expect("the request record")).unwrap()
}

/// **A gateway's first start lifts the fence for a request it created, and only for one** (#1068, PR 1; the fence
/// itself: #886's review, finding 1; confirm round, item 3). A newly created gateway (`[persistence]`, no journal yet)
/// cannot remember an earlier process, so it fences signed issues for the drift bound — but no earlier process can have
/// answered a request this one created. Five requests through `/gateway/grants/request`, after the start:
/// - **(a)** a signed issue naming the block the door answered, signed at once: `200`, counted
///   `fence_lifted_minted_here`;
/// - **(c)** a record a member wrote at a key this process did not mint — request 1's record under another id that
///   carries this start's tag (visible in every id it mints): fenced;
/// - **(d)** request 2's record rewritten by a member (a later expiry), the decision naming the rewrite: the KV agrees
///   with the decision, the memory of what was minted does not — fenced;
/// - **(e)** request 3, signed earlier than its mint less the drift bound ahead: fenced;
/// - **(f)** request 4, signed but naming nothing, admitted under `gateway_accept_unnamed_decisions`: fenced.
///
/// Each fenced one is `409 decision_predates_start`, counted `before_start`. Seen failing first: on the unfixed fence
/// (a) was `409 decision_predates_start`; and, one build per plant, each control was answered `200` — (c) with the
/// lift reading no memory (any tagged key), (d) with the minted block not compared, (e) with the `t` bound dropped, (f)
/// with an unnamed decision lifted.
#[tokio::test]
async fn a_gateways_first_start_lifts_the_fence_only_for_a_request_it_created() {
    let dir = scratch("spent-first-start");
    let http_port = alloc_port();
    let (a, treasurer) = first_start(&dir, http_port, true).await;
    let mut requests = Vec::new();
    for i in 0..5 {
        let (status, asked) = http(http_port, "fc-secret", reqwest::Method::POST, "/gateway/grants/request", Some(serde_json::json!({"tool": TOOL, "arguments": {"city": "Sète", "n": i}}))).await;
        assert_eq!(status, 200, "{asked}");
        requests.push(asked["request"].as_str().unwrap().to_string());
    }
    let node = a.node_id().to_string();
    let ahead = a.task_ctx.config.max_clock_drift_ms;
    let now = mycelium_core::sim_seam::wall_now_ms();
    let block = |request: &str| crate::Shown::from_record(&record_at(&a, &key_of(request))).unwrap();

    // (a) This process minted it.
    let lifted = post_decision(http_port, "relay-secret", &requests[0], issue_naming(&treasurer, &node, &requests[0], &block(&requests[0]), now)).await;
    // (c) A member's record at a key this process did not mint, under an id carrying this start's tag.
    let forged = format!("{:016x}{}", u64::MAX, &requests[1][16..]);
    let mut rec = record_at(&a, &key_of(&requests[1]));
    rec["request"] = serde_json::json!(forged);
    assert!(a.kv().set(key_of(&forged), rec.to_string().into_bytes()), "a member's write");
    let not_minted = post_decision(http_port, "relay-secret", &forged, issue_naming(&treasurer, &node, &forged, &crate::Shown::from_record(&rec).unwrap(), now)).await;
    // (d) A member's rewrite of a minted request; the decision names the rewrite.
    let mut rec = record_at(&a, &key_of(&requests[2]));
    rec["expires_at_ms"] = serde_json::json!(rec["expires_at_ms"].as_u64().unwrap() + 1_000);
    assert!(a.kv().set(key_of(&requests[2]), rec.to_string().into_bytes()), "a member's rewrite");
    let rewritten = post_decision(http_port, "relay-secret", &requests[2], issue_naming(&treasurer, &node, &requests[2], &crate::Shown::from_record(&rec).unwrap(), now)).await;
    // (e) Signed before the mint less the drift bound ahead (the request's window is the default 60 s).
    let shown_3 = block(&requests[3]);
    let early_t = (shown_3.request_expires_at_ms - 60_000).saturating_sub(ahead).saturating_sub(1);
    let early = post_decision(http_port, "relay-secret", &requests[3], issue_naming(&treasurer, &node, &requests[3], &shown_3, early_t)).await;
    // (f) Signed, naming nothing.
    let unnamed = post_decision(http_port, "relay-secret", &requests[4], serde_json::json!({"decision": "issue", "ttl_secs": 600, "signed": crate::sign_grant_decision(&treasurer, grant_test_signer::fleet_of(&treasurer, &node), DECIDER, &node, FORECASTER, &requests[4], "issue", Some(600), None, now)})).await;
    let (_, stats) = http(http_port, "treasurer-secret", reqwest::Method::GET, "/stats", None).await;
    a.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);

    assert_eq!(lifted.0, 200, "MINTED HERE: a signed issue on a request this process created was fenced: {}", lifted.1);
    for (what, answer) in [("NOT MINTED", &not_minted), ("REWRITTEN", &rewritten), ("EARLY", &early), ("UNNAMED", &unnamed)] {
        assert_eq!(code(answer), (409, Some("decision_predates_start".into())), "{what}: the fence was lifted: {}", answer.1);
    }
    assert_eq!(
        (memory(&stats, "fence_lifted_minted_here"), memory(&stats, "before_start"), memory(&stats, "minted"), stats["grant_decision_memory"]["remembers"].as_bool()),
        (Some(1), Some(4), Some(5), Some(false)),
        "{stats}"
    );
}

/// **A request the agent's own door created after the start is not fenced** (#1068, PR 1, fail-first (b)). On a first
/// start under `[persistence]`, a node agent's grant-required call writes its request (`state_machine.rs`, the
/// door that mints `{tick}-{tag}`); the treasurer's signed issue, naming the record's block, signed at once, is
/// answered `200` and the agent's wait takes the grant. Seen failing first on the unfixed fence: `409
/// decision_predates_start`.
#[tokio::test]
async fn a_request_the_agents_door_created_after_the_start_is_not_fenced() {
    use crate::agent::state_machine::{AgentPolicy, ExecutionState};
    let dir = scratch("spent-agent-door");
    let http_port = alloc_port();
    let (a, treasurer) = first_start(&dir, http_port, false).await;
    let sm = a.agent_state_machine(AgentPolicy { require_grant_for: vec![TOOL.into()], grant_window: Some(Duration::from_secs(30)), ..AgentPolicy::default() });
    sm.transition(ExecutionState::Planning).await.unwrap();
    let args = serde_json::json!({"city": "Agde"});
    let (sm2, args2) = (Arc::clone(&sm), args.clone());
    let waiting = tokio::spawn(async move { sm2.transition_invoking(TOOL, &args2).await });
    let agent = crate::agent::gateway_caller::node_principal(a.node_id());
    let prefix = format!("grant/{agent}/");
    assert!(until(|| !crate::store::scan_kv_prefix(&a.task_ctx.kv_state, &prefix).is_empty(), Duration::from_secs(5)).await, "the agent wrote its request");
    let (key, bytes) = crate::store::scan_kv_prefix(&a.task_ctx.kv_state, &prefix).remove(0);
    let rec: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    let request = rec["request"].as_str().unwrap().to_string();
    let node = a.node_id().to_string();
    let signed = crate::sign_grant_decision_naming(&treasurer, grant_test_signer::fleet_of(&treasurer, &node), DECIDER, &node, &agent, &request, "issue", Some(600), None, mycelium_core::sim_seam::wall_now_ms(), &crate::Shown::from_record(&rec).unwrap());
    let answer = http(http_port, "relay-secret", reqwest::Method::POST, &format!("/gateway/grants/{}/{}", segment(&agent), segment(&request)), Some(serde_json::json!({"decision": "issue", "ttl_secs": 600, "signed": signed}))).await;
    let took = tokio::time::timeout(Duration::from_secs(10), waiting).await;
    let (_, stats) = http(http_port, "treasurer-secret", reqwest::Method::GET, "/stats", None).await;
    let tag = a.task_ctx.grant_decisions_spent.start_tag();
    a.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);

    assert!(key.ends_with(&format!("-{tag}")), "the agent's id carries this start's tag: {key}");
    assert_eq!(answer.0, 200, "AGENT'S DOOR: a signed issue on a request this process created was fenced: {}", answer.1);
    assert!(matches!(took, Ok(Ok(Ok(_)))), "the agent's wait took the grant: {took:?}");
    assert_eq!((memory(&stats, "fence_lifted_minted_here"), memory(&stats, "before_start")), (Some(1), Some(0)), "{stats}");
}

/// **An earlier process's request, under an id this start mints again, is not lifted** (#1068, PR 1; the scoping
/// critic's finding: the HLC is in memory only, so an id of `{tick}` alone can recur after a restart). In its first
/// process, P1, a gateway's clock is pushed ahead (as a peer's stamp may push it, within the drift bound) and the
/// forecaster asks for a grant; the treasurer signs an issue naming the block, and P1 issues it. The gateway stops, its
/// decision journal is lost with the WAL kept (so it cannot remember, and fences), and it starts as P2. Its clock is
/// pushed to P1's millisecond, its door is told to mint at P1's tick (`SpentDecisions::mint_tick`: a background write
/// between the push and the door's own tick took it, #1185), and the forecaster asks the same — so P2 mints at P1's
/// tick, with P1's block (both asserted). A member tombstones
/// P1's answer, and P1's signed issue is replayed: `409 decision_predates_start`, since P2's ids carry P2's start tag
/// and P1's does not. Seen failing first with the start tag left out of the ids and of the lift's check: P2 minted P1's
/// id again and the replay was answered `200` — a second grant from one signature.
#[tokio::test]
async fn an_earlier_processs_request_under_an_id_minted_again_is_not_lifted() {
    let dir = scratch("spent-minted-again");
    let (http_port, port) = (alloc_port(), alloc_port());
    let node_cfg = Node { certs: dir.join("tls"), bootstrap: vec![], authority: true, port: Some(port) };
    let start = || async {
        let (id, cfg) = config(&dir, http_port, &node_cfg);
        let a = Arc::new(GossipAgent::new(id, cfg));
        a.start().await.expect("starts");
        std::mem::forget(a.mcp().register_mcp_tool(TOOL, serde_json::json!({"type": "object"}), move |_| async move { Ok(serde_json::json!("sunny")) }));
        let _ = forecaster_key(&a, &dir);
        a
    };
    let ask = |a: Arc<GossipAgent>| async move {
        let (status, asked) = http(http_port, "fc-secret", reqwest::Method::POST, "/gateway/grants/request", Some(serde_json::json!({"tool": TOOL, "arguments": {"city": "Sète"}, "window_secs": 600}))).await;
        assert_eq!((status, &asked["reused"]), (200, &serde_json::json!(false)), "minted, not a standing request answered again: {asked}");
        let request = asked["request"].as_str().unwrap().to_string();
        (request.clone(), record_at(&a, &key_of(&request)))
    };
    let p1 = start().await;
    let treasurer = client_key_in(&p1, &dir.join("tls"), &dir.join("client-treasurer"), "treasurer");
    // Both ask at one instant, ahead of both starts. The nodes and this test are on one thread, and share its clock.
    let at = mycelium_core::sim_seam::wall_now_ms() + 30_000;
    mycelium_core::sim_seam::pin_wall_clock_for_test(Some(at));
    let (request_1, record_1) = ask(Arc::clone(&p1)).await;
    mycelium_core::sim_seam::pin_wall_clock_for_test(None);
    let node = p1.node_id().to_string();
    let issue = issue_naming(&treasurer, &node, &request_1, &crate::Shown::from_record(&record_1).unwrap(), mycelium_core::sim_seam::wall_now_ms());
    let first = post_decision(http_port, "relay-secret", &request_1, issue.clone()).await;
    stopped(p1).await;
    let journal_path = dir.join("persist").join(&node).join("grants").join("decisions.journal");
    let deleted = std::fs::remove_file(&journal_path).is_ok();

    let p2 = start().await;
    // The clock at P1's millisecond, so the same expiry; the door's tick is P1's. P1's request is answered (its
    // `…/issued` is back from the WAL), so the door mints rather than reuse it.
    let tick_1 = u64::from_str_radix(&request_1[..16], 16).unwrap();
    p2.task_ctx.grant_decisions_spent.next_mint_for_test.store(tick_1, std::sync::atomic::Ordering::Release);
    mycelium_core::sim_seam::pin_wall_clock_for_test(Some(at));
    let (request_2, record_2) = ask(Arc::clone(&p2)).await;
    mycelium_core::sim_seam::pin_wall_clock_for_test(None);
    // Past P1's writes, so the tombstone is the later one.
    p2.task_ctx.hlc.force_state_for_tests(mycelium_core::hlc::pack(mycelium_core::sim_seam::wall_now_ms() + 60_000, 0));
    let issued = format!("{}/issued", key_of(&request_1));
    assert!(p2.kv().delete(issued.as_str()), "a member's tombstone");
    let tombstoned = mycelium_core::ops::kv_get(&p2.task_ctx, &issued).is_none();
    let replay = post_decision(http_port, "relay-secret", &request_1, issue).await;
    let (_, stats) = http(http_port, "treasurer-secret", reqwest::Method::GET, "/stats", None).await;
    p2.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);

    assert_eq!(first.0, 200, "{}", first.1);
    assert!(deleted && tombstoned, "the journal deleted, the WAL kept; P1's answer tombstoned");
    assert_eq!(request_2[..16], request_1[..16], "P2 minted at P1's tick");
    assert_eq!(crate::Shown::from_record(&record_2), crate::Shown::from_record(&record_1), "with P1's block, so only the start tag tells the two apart");
    assert_eq!(code(&replay), (409, Some("decision_predates_start".into())), "MINTED AGAIN: an earlier process's signed issue was lifted: {}", replay.1);
    assert_eq!((memory(&stats, "fence_lifted_minted_here"), memory(&stats, "before_start"), stats["grant_decision_memory"]["remembers"].as_bool()), (Some(0), Some(1), Some(false)), "{stats}");
}
