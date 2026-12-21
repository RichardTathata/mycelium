//! #911: **a grant decision refused on authority grounds before the evaluator ran is recorded, counted and logged**.
//! The node promises to record what it decided at an enforcement point; refusing a decider's decision as not
//! authoritative here is a decision about authority. Each refusal on the decision route (`POST
//! /gateway/grants/{agent}/{request}`) and the revoke route that precedes the preflight is a `Decided` record at
//! `gateway:grants/issue` — verdict `Deny`, or `Indeterminate` where authority could not be established, execution
//! `None`, the code in `checked`, the presented `signed_decision` — and a count under its code on `/stats`
//! (`grant_decisions_refused`), beside every counter that already moved. Discovery and shape refusals stay unrecorded.
//! A child of `client_grant_tests`, for its fleet and decision helpers.
//!
//! Seen failing first, one plant for the whole file: `record_refusal` returning at its top (no count, no record) —
//! every recorded case below failed, naming itself, and the discovery controls passed.

use super::*;
use crate::agent::action_evaluator::{AeEvidence, DecisionKind, Execution, RecordKind};
use crate::agent::http::grants::REFUSED_BEFORE_EVALUATION;

const RELAY: &str = "token:fleet/relay";

/// The refusal records for `code`.
fn refusals<'a>(journal: &'a [AeEvidence], code: &str) -> Vec<&'a AeEvidence> {
    let line = format!("{REFUSED_BEFORE_EVALUATION}{code}");
    journal.iter().filter(|r| r.kind == RecordKind::Decided && r.checked == [line.clone()]).collect()
}

fn refused(stats: &serde_json::Value, code: &str) -> u64 {
    stats["grant_decisions_refused"][code].as_u64().unwrap_or(0)
}

/// One case: what it was answered, and what its record must say.
struct Case {
    name: &'static str,
    answer: (u16, serde_json::Value),
    status: u16,
    code: &'static str,
    verdict: DecisionKind,
    operation: &'static str,
    subject: String,
    resource: String,
    /// `Some(verified)`: a signed decision was presented, and whether its `signed_with` is on the record.
    signed: Option<bool>,
    /// How many refusals under `code` this test makes in all.
    count: u64,
}

/// Each case's answer, its one record and its count — every failure named, so a plant shows each case it breaks.
fn check(cases: &[Case], journal: &[AeEvidence], stats: &serde_json::Value) {
    let mut failed = Vec::new();
    for c in cases {
        if code(&c.answer) != (c.status, Some(c.code.to_string())) {
            failed.push(format!("{}: answered {:?}, not {} {}: {}", c.name, code(&c.answer), c.status, c.code, c.answer.1));
            continue;
        }
        let records = refusals(journal, c.code);
        let mine: Vec<_> = records.iter().filter(|r| r.subject == c.subject && r.resource == c.resource && r.operation == c.operation).collect();
        match mine.as_slice() {
            [r] => {
                if r.decision != c.verdict || r.execution != Execution::None || r.enforcement_point != "gateway:grants/issue" || !r.policy_revision.is_empty() {
                    failed.push(format!("{}: the record says {:?}/{:?} at {} under {:?}", c.name, r.decision, r.execution, r.enforcement_point, r.policy_revision));
                }
                if r.reason != c.answer.1["detail"].as_str().unwrap_or_default() {
                    failed.push(format!("{}: the record's reason is not the refusal's detail: {:?}", c.name, r.reason));
                }
                match (c.signed, &r.signed_decision) {
                    (None, None) => {}
                    (Some(verified), Some(d)) if d["signed"].is_object() && d["signed_with"].is_object() == verified && d["relayed_by"].is_string() => {}
                    (want, got) => failed.push(format!("{}: signed_decision {got:?}, wanted {want:?}", c.name)),
                }
            }
            other => failed.push(format!("{}: {} records for {} by {} on {} (all {}: {:?})", c.name, other.len(), c.code, c.subject, c.resource, records.len(), records.iter().map(|r| (&r.subject, &r.resource)).collect::<Vec<_>>())),
        }
        if refused(stats, c.code) != c.count {
            failed.push(format!("{}: counted {} under {}, not {}: {}", c.name, refused(stats, c.code), c.code, c.count, stats["grant_decisions_refused"]));
        }
    }
    assert!(failed.is_empty(), "NOT RECORDED AS DECIDED:\n{}", failed.join("\n"));
}

fn key(holder: &str, request: &str) -> String {
    format!("grant/{}/{request}", crate::agent::gateway_authority::grant_holder_segment(holder))
}

/// **The refusals before the request is read** — `decision_actor`'s and `grant_decision::verify`'s, on the decision
/// route. A bearer's issue naming nothing (`decision_names_nothing`, which nothing counted or logged before); a
/// relay's unsigned issue; a decision signed by a key that is not the decider's; one signed by a decider without
/// `grant:issue`; a stale one; one signed for another request; one addressed to another node; a signature that does not
/// decode; a service naming a consent grade; a block without a grade. Each is answered as before and leaves one
/// `Decided` record whose subject is the bearer that presented it — the relay, for every signed decision, whether its
/// signature verified (the decider without the scope: `signed_with` on the record) or not (a forgery) — never the
/// decider it names, whose history a relay could otherwise fill. The evaluator is never asked; nothing is issued. Two
/// discovery and shape refusals — a request that is not there, a decision word that is no decision — leave none.
#[tokio::test]
async fn refusals_before_the_request_is_read_are_recorded_counted_and_attributed() {
    let (dir, http_port, a, _ran, treasurer, requests) = decision_fleet("refusal-actor", 3).await;
    let node = a.node_id().to_string();
    let nobody = client_key_in(&a, &dir.join("tls"), &dir.join("client-nobody"), "nobody");
    let now = mycelium_core::sim_seam::wall_now_ms();
    let r0 = requests[0].clone();
    let block = asked_block(&r0).expect("asked");
    let on = |r: &str| format!("/gateway/grants/{}/{}", segment(FORECASTER), segment(r));
    let signed_body = |s: crate::SignedDecision| serde_json::json!({"decision": "issue", "ttl_secs": 600, "signed": s});
    let issue = |t: u64| signed_at(&treasurer, &node, &r0, "issue", Some(600), None, t);

    let unnamed = http_raw(http_port, "treasurer-secret", reqwest::Method::POST, &on(&r0), Some(serde_json::json!({"decision": "issue"}))).await;
    let unsigned = http_raw(http_port, "relay-secret", reqwest::Method::POST, &on(&r0), Some(serde_json::json!({"decision": "issue", "shown": block}))).await;
    let stranger = ed25519_dalek::SigningKey::from_bytes(&[7u8; 32]);
    let forged = post_decision(http_port, "relay-secret", &r0, signed_body(signed_at(&stranger, &node, &r0, "issue", Some(600), None, now))).await;
    let lacks = post_decision(http_port, "relay-secret", &r0, signed_body(signed_by(&nobody, "token:fleet/nobody", &node, &r0, "issue", Some(600), None, now))).await;
    let stale = post_decision(http_port, "relay-secret", &r0, signed_body(issue(now - 3_600_000))).await;
    let retargeted = post_decision(http_port, "relay-secret", &r0, signed_body(signed_at(&treasurer, &node, &requests[1], "issue", Some(600), None, now))).await;
    let elsewhere = post_decision(http_port, "relay-secret", &r0, signed_body(signed_at(&treasurer, "127.0.0.1:1", &r0, "issue", Some(600), None, now))).await;
    let mut bad = issue(now);
    bad.k = "not base64".into();
    let malformed = post_decision(http_port, "relay-secret", &r0, signed_body(bad)).await;
    let mut graded = issue(now);
    graded.grade = Some("tty".into());
    let mismatched = post_decision(http_port, "relay-secret", &r0, signed_body(graded)).await;
    let mut ungraded = issue(now);
    ungraded.grade = None;
    let ungraded = post_decision(http_port, "relay-secret", &r0, signed_body(ungraded)).await;
    // Discovery and shape: no record.
    let absent = http_raw(http_port, "treasurer-secret", reqwest::Method::POST, &on("no-such-request"), Some(serde_json::json!({"decision": "issue", "shown": block}))).await;
    let no_word = http_raw(http_port, "treasurer-secret", reqwest::Method::POST, &on(&r0), Some(serde_json::json!({"decision": "maybe", "shown": block}))).await;
    let (_, stats) = http(http_port, "treasurer-secret", reqwest::Method::GET, "/stats", None).await;
    let issued = mycelium_core::ops::kv_get(&a.task_ctx, &format!("{}/issued", key(FORECASTER, &r0))).is_some();
    a.shutdown().await;
    let journal = journal_of(&dir);
    let _ = std::fs::remove_dir_all(&dir);

    let resource = key(FORECASTER, &r0);
    let case = |name, answer, status, code, verdict, subject: &str, signed| Case { name, answer, status, code, verdict, operation: "grant.issue", subject: subject.into(), resource: resource.clone(), signed, count: 1 };
    let mut cases = vec![
        case("NAMES NOTHING", unnamed, 403, "decision_names_nothing", DecisionKind::Deny, DECIDER, None),
        case("UNSIGNED", unsigned, 403, "decision_unsigned", DecisionKind::Deny, RELAY, None),
        case("LACKS SCOPE", lacks, 403, "decider_lacks_scope", DecisionKind::Deny, RELAY, Some(true)),
        case("STALE", stale, 403, "stale", DecisionKind::Deny, RELAY, Some(false)),
        case("RETARGETED", retargeted, 403, "decision_retargeted", DecisionKind::Deny, RELAY, Some(false)),
        case("ELSEWHERE", elsewhere, 409, "not_addressed_here", DecisionKind::Deny, RELAY, Some(false)),
        case("MALFORMED", malformed, 400, "decision_signature_malformed", DecisionKind::Indeterminate, RELAY, Some(false)),
        case("GRADE", mismatched, 403, "decision_grade_mismatch", DecisionKind::Deny, RELAY, Some(false)),
        case("UNGRADED", ungraded, 400, "decision_shown_ungraded", DecisionKind::Indeterminate, RELAY, Some(false)),
    ];
    cases.push(case("FORGED", forged, 403, "not_the_decider", DecisionKind::Deny, RELAY, Some(false)));
    check(&cases, &journal, &stats);
    assert!(!journal.iter().any(|r| r.subject == "token:fleet/nobody"), "ATTRIBUTED: a refused signed decision was recorded as its decider's");
    assert_eq!(code(&absent), (404, Some("unknown_request".into())), "{}", absent.1);
    assert_eq!(code(&no_word), (400, Some("bad_request".into())), "{}", no_word.1);
    assert!(refusals(&journal, "unknown_request").is_empty() && refusals(&journal, "bad_request").is_empty(), "DISCOVERY: a refusal that is no fact about authority was recorded");
    assert_eq!((refused(&stats, "unknown_request"), refused(&stats, "bad_request")), (0, 0), "{}", stats["grant_decisions_refused"]);
    assert!(!journal.iter().any(evaluated), "EVALUATOR: never asked: {:?}", journal.iter().filter(|r| evaluated(r)).map(|r| &r.checked).collect::<Vec<_>>());
    assert!(!issued, "nothing issued");
    assert_eq!(stats["grant_decisions_unnamed"].as_u64(), Some(0), "an unnamed decision refused is not one answered under the opt-out");
}

/// **The refusals after the request is read and before the preflight** (`decide_grant`). A block naming another
/// request's digest; a record that disagrees with itself; a record whose arguments hash to no digest it names; an
/// answered request, answered again — once from the KV, once (its `…/issued` tombstoned) from this node's own memory;
/// a block whose expiry has passed; a path naming a holder with no certificate here, and one naming a consent
/// principal. Each leaves one record, and the counters that moved before still move. Then the fault-class door
/// (`decide_grant` with no block) on a request whose record has expired: recorded with its caller as the subject.
#[tokio::test]
async fn refusals_after_the_request_is_read_are_recorded_and_the_old_counters_still_move() {
    let (dir, http_port, a, _ran, _treasurer, requests) = decision_fleet("refusal-decide", 6).await;
    let on = |holder: &str, r: &str| format!("/gateway/grants/{}/{}", segment(holder), segment(r));
    let record = |r: &str| -> serde_json::Value { mycelium_core::ops::kv_get(&a.task_ctx, &key(FORECASTER, r)).and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default() };
    let rewrite = |r: &str, f: &dyn Fn(&mut serde_json::Value)| {
        let mut rec = record(r);
        f(&mut rec);
        assert!(a.kv().set(key(FORECASTER, r), bytes::Bytes::from(serde_json::to_vec(&rec).unwrap())));
        crate::Shown::from_record(&rec)
    };
    let bearer = |r: &str, shown: Option<crate::Shown>| {
        let path = on(FORECASTER, r);
        async move { http_raw(http_port, "treasurer-secret", reqwest::Method::POST, &path, Some(serde_json::json!({"decision": "issue", "ttl_secs": 60, "shown": shown}))).await }
    };

    let mut other = asked_block(&requests[0]).unwrap();
    other.arguments_digest = "00".repeat(32);
    let another = bearer(&requests[0], Some(other)).await;
    let shown_1 = rewrite(&requests[1], &|rec| rec["request"] = "another-request".into());
    let unreadable = bearer(&requests[1], shown_1).await;
    let shown_2 = rewrite(&requests[2], &|rec| rec["arguments"] = serde_json::json!({"city": "Paris"}));
    let unverified = bearer(&requests[2], shown_2).await;
    let first = bearer(&requests[3], asked_block(&requests[3])).await;
    let again = bearer(&requests[3], asked_block(&requests[3])).await;
    assert!(a.kv().delete(format!("{}/issued", key(FORECASTER, &requests[3])).as_str()), "a member's tombstone");
    let off_record = bearer(&requests[3], asked_block(&requests[3])).await;
    let shown_4 = rewrite(&requests[4], &|rec| rec["expires_at_ms"] = 1.into());
    let expired = bearer(&requests[4], shown_4).await;
    let block = asked_block(&requests[5]);
    let stranger = http_raw(http_port, "treasurer-secret", reqwest::Method::POST, &on("token:fleet/nobody", "x1"), Some(serde_json::json!({"decision": "issue", "shown": block}))).await;
    let consent = http_raw(http_port, "treasurer-secret", reqwest::Method::POST, &on("consent:fleet/richard", "x2"), Some(serde_json::json!({"decision": "issue", "shown": block}))).await;
    // The fault class's door: no block, so the record's own expiry refuses it.
    let auditor = crate::agent::gateway_caller::ResolvedPrincipal { principal: "token:fleet/auditor".into(), scopes: vec!["grant:issue".into()], subject_token: None };
    let fault_door = crate::agent::http::decide_grant(&a.task_ctx, Some(&auditor), None, None, FORECASTER, &requests[4], crate::agent::http::GrantDecision::Issue { ttl_secs: None }).await;
    let fault_door = match fault_door {
        Err(crate::agent::http::GrantRefusal::Authority { status, code, detail, .. }) => (status.as_u16(), serde_json::json!({"error": code, "detail": detail})),
        other => (0, serde_json::json!(format!("{:?}", other.map(|_| ()).err()))),
    };
    let (_, stats) = http(http_port, "treasurer-secret", reqwest::Method::GET, "/stats", None).await;
    a.shutdown().await;
    let journal = journal_of(&dir);
    let _ = std::fs::remove_dir_all(&dir);

    assert_eq!(first.0, 200, "the control: {}", first.1);
    let case = |name, answer, status, code, verdict, r: &str, count| Case { name, answer, status, code, verdict, operation: "grant.issue", subject: DECIDER.into(), resource: key(FORECASTER, r), signed: None, count };
    let mut cases = vec![
        case("ANOTHER", another, 409, "decision_names_another_request", DecisionKind::Deny, &requests[0], 1),
        case("UNREADABLE", unreadable, 409, "unreadable_request", DecisionKind::Indeterminate, &requests[1], 1),
        case("UNVERIFIED", unverified, 409, "arguments_unverified", DecisionKind::Deny, &requests[2], 1),
        case("EXPIRED", expired, 410, "expired", DecisionKind::Deny, &requests[4], 2),
        case("NOT A MEMBER", stranger, 409, "not_a_member", DecisionKind::Deny, "x1", 1),
    ];
    cases[4].resource = key("token:fleet/nobody", "x1");
    let mut consent_case = case("CONSENT", consent, 409, "consent_holder", DecisionKind::Deny, "x2", 1);
    consent_case.resource = key("consent:fleet/richard", "x2");
    cases.push(consent_case);
    let mut fault = case("FAULT DOOR", fault_door, 410, "expired", DecisionKind::Deny, &requests[4], 2);
    fault.subject = "token:fleet/auditor".into();
    cases.push(fault);
    check(&cases, &journal, &stats);
    // The two answers to an answered request: one record each, from the KV and from the memory.
    for (name, answer) in [("AGAIN", &again), ("OFF RECORD", &off_record)] {
        assert_eq!(code(answer), (409, Some("already_answered".into())), "{name}: {}", answer.1);
    }
    let answered = refusals(&journal, "already_answered");
    assert_eq!(answered.len(), 2, "ANSWERED: one record per refusal: {answered:?}");
    assert!(answered.iter().all(|r| r.decision == DecisionKind::Deny && r.resource == key(FORECASTER, &requests[3])), "{answered:?}");
    assert_eq!(refused(&stats, "already_answered"), 2, "{}", stats["grant_decisions_refused"]);
    // The counters that moved before still move.
    assert_eq!(stats["grant_decisions_naming_another"].as_u64(), Some(1), "{stats}");
    assert_eq!(stats["grant_issues_arguments_unverified"].as_u64(), Some(1), "{stats}");
    assert_eq!(stats["grant_decision_memory"]["answered_off_record"].as_u64(), Some(1), "{}", stats["grant_decision_memory"]);
    // The evaluator decided the control alone.
    assert_eq!(journal.iter().filter(|r| r.kind == RecordKind::Decided && evaluated(r)).count(), 1, "EVALUATOR: asked about the control only");
}

/// **The revoke route's refusals before its preflight**: a revocation of a revoked grant; of a record that is no grant;
/// of a grant this node did not issue; and a relay's unsigned revocation. Each leaves one `grant.revoke` record, and
/// `grant_issued_refused.revoke` still counts the unreadable grant. A revocation of a grant never issued — discovery —
/// leaves none.
#[tokio::test]
async fn the_revoke_routes_refusals_before_the_preflight_are_recorded() {
    let (dir, http_port, a, _ran, _treasurer, requests) = decision_fleet("refusal-revoke", 4).await;
    let issue = serde_json::json!({"decision": "issue", "ttl_secs": 600});
    assert_eq!(post_decision(http_port, "treasurer-secret", &requests[0], issue.clone()).await.0, 200);
    assert_eq!(revoke(http_port, &requests[0]).await.0, 200);
    let twice = revoke(http_port, &requests[0]).await;
    assert!(a.kv().set(format!("{}/issued", key(FORECASTER, &requests[1])), bytes::Bytes::from_static(b"not a grant")));
    let unreadable = revoke(http_port, &requests[1]).await;
    assert_eq!(post_decision(http_port, "treasurer-secret", &requests[2], issue).await.0, 200);
    let issued_at = format!("{}/issued", key(FORECASTER, &requests[2]));
    let mut grant: serde_json::Value = serde_json::from_slice(&mycelium_core::ops::kv_get(&a.task_ctx, &issued_at).unwrap()).unwrap();
    grant["mandate"]["established_by"] = "node:127.0.0.1:1".into();
    assert!(a.kv().set(issued_at.clone(), bytes::Bytes::from(serde_json::to_vec(&grant).unwrap())));
    let elsewhere = revoke(http_port, &requests[2]).await;
    let unsigned = post_revoke(http_port, "relay-secret", &requests[2], serde_json::json!({"reason": "r"})).await;
    let never = revoke(http_port, &requests[3]).await;
    let (_, stats) = http(http_port, "treasurer-secret", reqwest::Method::GET, "/stats", None).await;
    a.shutdown().await;
    let journal = journal_of(&dir);
    let _ = std::fs::remove_dir_all(&dir);

    let case = |name, answer, status, code, verdict, subject: &str, r: &str| Case { name, answer, status, code, verdict, operation: "grant.revoke", subject: subject.into(), resource: key(FORECASTER, r), signed: None, count: 1 };
    check(
        &[
            case("TWICE", twice, 409, "already_revoked", DecisionKind::Deny, DECIDER, &requests[0]),
            case("UNREADABLE", unreadable, 409, "unreadable_grant", DecisionKind::Indeterminate, DECIDER, &requests[1]),
            case("NOT THE ISSUER", elsewhere, 409, "not_the_issuer", DecisionKind::Deny, DECIDER, &requests[2]),
            case("UNSIGNED", unsigned, 403, "decision_unsigned", DecisionKind::Deny, RELAY, &requests[2]),
        ],
        &journal,
        &stats,
    );
    assert_eq!(stats["grant_issued_refused"]["revoke"].as_u64(), Some(1), "the owner-signed rule's counter still moves: {}", stats["grant_issued_refused"]);
    assert_eq!(code(&never), (404, Some("not_issued".into())), "{}", never.1);
    assert!(refusals(&journal, "not_issued").is_empty(), "DISCOVERY: a grant never issued was recorded");
}

/// **A signed issue the start fence refuses is recorded `Indeterminate`** (`decision_predates_start`): whether an
/// earlier process answered it is what this node cannot establish. The memory's own counter still moves.
#[tokio::test]
async fn a_decision_the_start_fence_refuses_is_recorded_indeterminate() {
    let dir = scratch("refusal-fence");
    let http_port = alloc_port();
    let (id, cfg) = config(&dir, http_port, &Node { certs: dir.join("tls"), bootstrap: vec![], authority: true, port: None });
    std::fs::remove_file(dir.join("persist").join(id.to_string()).join("grants").join("decisions.journal")).expect("config() seeded the journal");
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
    let journal = journal_of(&dir);
    let _ = std::fs::remove_dir_all(&dir);
    // A verified decider's decision, relayed: the relay is the subject, and the decider's `signed_with` is on the record.
    check(
        &[Case { name: "FENCED", answer, status: 409, code: "decision_predates_start", verdict: DecisionKind::Indeterminate, operation: "grant.issue", subject: RELAY.into(), resource: key(FORECASTER, &request), signed: Some(true), count: 1 }],
        &journal,
        &stats,
    );
    assert_eq!(stats["grant_decision_memory"]["before_start"].as_u64(), Some(1), "{}", stats["grant_decision_memory"]);
}

/// **A revocation at a node with no identity is recorded `Indeterminate`** (`no_identity`): the node cannot establish
/// that the grant at the key is its own, nor sign the checkpoint that would revoke it. Through the fault class's door,
/// on a node with an evaluator and a journal and no `[tls]`.
#[tokio::test]
async fn a_revocation_at_a_node_with_no_identity_is_recorded_indeterminate() {
    use crate::agent::evidence_journal::{EvidenceJournal, EvidenceProfile};
    let dir = scratch("refusal-no-identity");
    let id = NodeId::new("127.0.0.1", alloc_port()).unwrap();
    let a = GossipAgent::new(id.clone(), GossipConfig::default());
    a.with_evidence_journal(EvidenceJournal::open(dir.join("evidence.log"), EvidenceProfile::Strict).unwrap());
    a.with_action_evaluator(Arc::new(crate::ReferenceEvaluator::new("rev").with_catalogue("cat", "1").map_action("grant.revoke", "*")));
    let me = crate::agent::gateway_caller::node_principal(&id);
    let p = |s: &str| crate::mandate::PrincipalId::new(s).unwrap();
    let mandate = crate::mandate::Mandate {
        holder: p(&me),
        established_by: p(&me),
        purpose: "test".into(),
        scope: format!("{}r1", crate::mandate::grant::GRANT_SCOPE_PREFIX),
        operations: vec![format!("tools/call:tool:{TOOL}")],
        epoch: 1,
        term: crate::mandate::TermId::new("r1").unwrap(),
        valid_from_ms: 0,
        valid_until_ms: u64::MAX,
    };
    let grant = crate::mandate::grant::SignedMandateGrant { mandate, signature: vec![0; 64] };
    assert!(a.kv().set(format!("grant/{me}/r1/issued"), bytes::Bytes::from(serde_json::to_vec(&grant).unwrap())));
    let caller = crate::agent::gateway_caller::ResolvedPrincipal { principal: "token:fleet/auditor".into(), scopes: vec!["grant:issue".into()], subject_token: None };
    let answered = crate::agent::http::grants::revoke_grant(&a.task_ctx, Some(&caller), None, &me, "r1", None).await;
    let counted = a.task_ctx.grant_decision_refusals.snapshot();
    drop(a);
    let journal = journal_of(&dir);
    let _ = std::fs::remove_dir_all(&dir);
    let detail = match &answered {
        Err(crate::agent::http::GrantRefusal::Authority { code: "no_identity", detail, verdict: crate::agent::action_evaluator::Verdict::Indeterminate, .. }) => detail.clone(),
        other => panic!("not refused no_identity: {:?}", other.as_ref().map(|_| ()).err()),
    };
    let records = refusals(&journal, "no_identity");
    assert_eq!(records.len(), 1, "RECORDED: {journal:?}");
    let r = records[0];
    assert_eq!((r.decision, r.execution, r.operation.as_str(), r.subject.as_str(), r.resource.as_str(), r.reason.as_str()), (DecisionKind::Indeterminate, Execution::None, "grant.revoke", "token:fleet/auditor", format!("grant/{me}/r1").as_str(), detail.as_str()));
    assert_eq!(counted.get("no_identity").and_then(|v| v.as_u64()), Some(1), "COUNTED: {counted:?}");
}

/// **Each `DecisionRefusal`'s verdict, by AE0 §9's rule** (#911): `Indeterminate` where the node could not establish
/// whether the decision carries authority, `Deny` where it established that it does not. Every variant is named, so a
/// new one is classified here when it is added.
#[test]
fn each_decision_refusal_carries_its_verdict() {
    use crate::agent::action_evaluator::Verdict::{Deny, Indeterminate};
    use crate::agent::grant_decision::DecisionRefusal as R;
    let s = String::new;
    for (r, v) in [
        (R::Malformed, Indeterminate),
        (R::NotTheDecider(s()), Deny),
        (R::CertificateUnread(s()), Indeterminate),
        (R::Retargeted, Deny),
        (R::NotAddressedHere(s()), Deny),
        (R::Stale, Deny),
        (R::DeciderLacksScope, Deny),
        (R::Unsigned, Deny),
        (R::Unverifiable, Indeterminate),
        (R::IssuerUnset, Indeterminate),
        (R::ConsentUnread, Indeterminate),
        (R::GradeEmpty, Indeterminate),
        (R::GradeMissing, Deny),
        (R::GradeMismatch(s()), Deny),
        (R::RecordingOutsideSim, Deny),
        (R::GradeNotAccepted(s()), Deny),
        (R::ShownUngraded, Indeterminate),
        (R::ShownMissing, Deny),
        (R::NamesNothing, Deny),
        (R::ShownOnRevoke, Indeterminate),
    ] {
        assert_eq!(r.verdict(), v, "{}", r.code());
    }
    assert_eq!(R::CertificateUnread(s()).code(), "not_the_decider", "answered as before");
}
