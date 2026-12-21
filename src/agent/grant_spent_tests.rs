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
/// `revoked`, `issued` — and the same bodies are sent again, inside their window: the issues and the refusal are
/// refused `409 already_answered`, nothing is written again, the evaluator is not asked a second time, and `/stats`
/// counts three `answered_off_record`. The revocation is on the denial side and the memory never blocks one (#886's
/// review, D-b): it is **re-stated** — `…/revoked` written again, counted `revocations_restated`. Seen failing first:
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
    let answers = [format!("{}/issued", key_of(&requests[0])), format!("{}/refused", key_of(&requests[1])), format!("{}/revoked", key_of(&requests[2])), format!("{}/issued", key_of(&requests[3]))];
    let reached_b = until(|| answers.iter().all(|k| b.kv().get(k.as_str()).is_some()), Duration::from_secs(15)).await;
    for k in &answers {
        assert!(b.kv().delete(k.as_str()), "B tombstones {k}");
    }
    let gone = until(|| answers.iter().all(|k| mycelium_core::ops::kv_get(&a.task_ctx, k).is_none()), Duration::from_secs(15)).await;

    let replays = [
        ("ISSUE", post_decision(http_a, "relay-secret", &requests[0], issue).await, "already_answered"),
        ("REFUSAL", post_decision(http_a, "relay-secret", &requests[1], refuse).await, "already_answered"),
        ("BEARER", post_decision(http_a, "treasurer-secret", &requests[3], bearer).await, "already_answered"),
    ];
    let restated = post_revoke(http_a, "relay-secret", &requests[2], revoke).await;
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
    assert!(reached_b && gone, "the answers reached B and B's tombstones reached A");
    for (what, answer, done) in &replays {
        assert_eq!(code(answer), (409, Some((*done).into())), "REPLAYED: the {what} was admitted again: {}", answer.1);
        assert!(answer.1["detail"].as_str().unwrap_or_default().contains("its own record of the answer holds it"), "{what}: {}", answer.1);
    }
    assert_eq!(restated.0, 200, "RESTATED: a revocation is never blocked by the memory: {}", restated.1);
    assert_eq!(rewritten, [false, false, true, false], "nothing written again but the revocation");
    assert_eq!((memory(&stats, "answered_off_record"), memory(&stats, "revocations_restated")), (Some(3), Some(1)), "COUNTED: {stats}");
    let decided = |op: &str| journal.iter().filter(|r| r.kind == RecordKind::Decided && evaluated(r) && r.operation == op).count();
    assert_eq!((decided("grant.issue"), decided("grant.refuse"), decided("grant.revoke")), (3, 1, 2), "EVALUATOR: asked once per answer, and for the re-stated revocation");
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
        let signature = mycelium_core::tls::sign_bytes(key, &cp.canonical_bytes()).to_vec();
        bytes::Bytes::from(serde_json::to_vec(&crate::mandate::authority::SignedRevocationCheckpoint { checkpoint: cp, signature }).unwrap())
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
    a.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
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

/// **A revocation the journal will not take is written all the same** (#886's confirm round, item 2). A revocation's
/// promise is to reach the agent's node and the provider through `…/checkpoint` and `…/revoked`; the memory adds almost
/// nothing to it, so it is journaled best-effort. The gateway's decision journal is stalled (every append ends
/// `DeliveryUnknown`), and the treasurer's signed revocation of an issued grant is answered `200`: `…/revoked` and the
/// sequence-2 checkpoint are in the KV, a call presenting the grant is refused as revoked, and `/stats` counts one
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
    let record = mycelium_core::ops::kv_get(&a.task_ctx, &format!("{}/revoked", key_of(&request))).is_some();
    let checkpoint: serde_json::Value = mycelium_core::ops::kv_get(&a.task_ctx, &format!("{}/checkpoint", key_of(&request))).and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
    let called = mcp_call(http_port, &args, Some(presented(&grant, asked["resource"].as_str().unwrap(), &args, &key))).await;
    let (_, stats) = http(http_port, "treasurer-secret", reqwest::Method::GET, "/stats", None).await;
    a.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);

    assert_eq!(issued.0, 200, "{}", issued.1);
    assert_eq!(revoked.0, 200, "BLOCKED: a journal that will not take a revocation stopped it: {}", revoked.1);
    assert!(record, "…/revoked written");
    assert_eq!(checkpoint["checkpoint"]["seq"].as_u64(), Some(2), "the revoking checkpoint written: {checkpoint}");
    assert!(called.get("error").is_some() && called.to_string().contains("revoked"), "work under the grant is refused here: {called}");
    assert_eq!(memory(&stats, "revocation_journal_failures"), Some(1), "COUNTED: {stats}");
}

/// **A gateway's first start under `[persistence]` fences signed issues** (#886's review, finding 1; confirm round,
/// item 3). The test fleet seeds an empty journal for a fresh node directory (`config()`, standing for a node that ran
/// before and answered nothing); this node starts without one, as a newly created gateway does. A signed issue right
/// after its start is refused `409 decision_predates_start`. Seen failing first with `remembers` set for a journal
/// created at this start (the issue was answered `200`).
#[tokio::test]
async fn a_gateways_first_start_fences_signed_issues() {
    let dir = scratch("spent-first-start");
    let http_port = alloc_port();
    let node_cfg = Node { certs: dir.join("tls"), bootstrap: vec![], authority: true, port: None };
    let (id, cfg) = config(&dir, http_port, &node_cfg);
    let seeded = dir.join("persist").join(id.to_string()).join("grants").join("decisions.journal");
    std::fs::remove_file(&seeded).expect("config() seeded the journal; a first start has none");
    let a = Arc::new(GossipAgent::new(id, cfg));
    a.start().await.expect("starts");
    std::mem::forget(a.mcp().register_mcp_tool(TOOL, serde_json::json!({"type": "object"}), move |_| async move { Ok(serde_json::json!("sunny")) }));
    let _ = forecaster_key(&a, &dir);
    let treasurer = client_key_in(&a, &dir.join("tls"), &dir.join("client-treasurer"), "treasurer");
    let (status, asked) = http(http_port, "fc-secret", reqwest::Method::POST, "/gateway/grants/request", Some(serde_json::json!({"tool": TOOL, "arguments": {"city": "Sète"}}))).await;
    assert_eq!(status, 200, "{asked}");
    let request = asked["request"].as_str().unwrap().to_string();
    let node = a.node_id().to_string();
    let answer = post_decision(http_port, "relay-secret", &request, serde_json::json!({"decision": "issue", "ttl_secs": 600, "signed": signed_at(&treasurer, &node, &request, "issue", Some(600), None, mycelium_core::sim_seam::wall_now_ms())})).await;
    let (_, stats) = http(http_port, "treasurer-secret", reqwest::Method::GET, "/stats", None).await;
    a.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(code(&answer), (409, Some("decision_predates_start".into())), "FIRST START: {}", answer.1);
    assert_eq!(stats["grant_decision_memory"]["remembers"].as_bool(), Some(false), "{stats}");
}
