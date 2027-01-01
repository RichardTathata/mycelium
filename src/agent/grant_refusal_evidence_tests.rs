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
use crate::agent::http::grants::{EVALUATED_RESOURCE, REFUSED_BEFORE_EVALUATION};

const RELAY: &str = "token:fleet/relay";

/// The refusal records for `code`.
fn refusals<'a>(journal: &'a [AeEvidence], code: &str) -> Vec<&'a AeEvidence> {
    let line = format!("{REFUSED_BEFORE_EVALUATION}{code}");
    journal.iter().filter(|r| r.kind == RecordKind::Decided && r.checked.first() == Some(&line)).collect()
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
    /// The resource the evaluator decides the request on, where the refusal came after it was established (L4).
    evaluated: Option<String>,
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
                // Verified: the body and `signed_with`, which re-verify. Not verified: the body, flagged, while it is small
                // (N1) — every forgery here is; a large one is a digest (`refusal_bound_tests`).
                match (c.signed, &r.signed_decision) {
                    (None, None) => {}
                    (Some(true), Some(d)) if d["signed"].is_object() && d["signed_with"].is_object() && d["relayed_by"].is_string() => {}
                    (Some(false), Some(d))
                        if d["verified"] == false && d["signed"]["k"].is_string() && d["signed"]["sig"].is_string() && d.get("signed_with").is_none() && d["relayed_by"].is_string() => {}
                    (want, got) => failed.push(format!("{}: signed_decision {got:?}, wanted {want:?}", c.name)),
                }
                let second = r.checked.get(1).cloned();
                if second != c.evaluated.as_ref().map(|e| format!("{EVALUATED_RESOURCE}{e}")) || r.checked.len() > 2 {
                    failed.push(format!("{}: checked {:?}, wanted the evaluated resource {:?}", c.name, r.checked, c.evaluated));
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
/// route. A signed issue naming nothing (`decision_names_nothing`, which nothing counted or logged before); an unsigned
/// issue, the relay's and the treasurer's own; a decision signed by a key that is not the decider's; one signed by a decider without
/// `grant:issue`; a stale one; one signed for another request; one addressed to another node; a signature that does not
/// decode; a service naming a consent grade; a block without a grade. Each is answered as before and leaves one
/// `Decided` record whose subject is the bearer that presented it — the relay, for every signed decision, whether its
/// signature verified (the decider without the scope: `signed_with` on the record) or not (a forgery) — never the
/// decider it names, whose history a relay could otherwise fill. The evaluator is never asked; nothing is issued. Two
/// discovery and shape refusals — a request that is not there, a decision word that is no decision — leave none, and a
/// request segment decoding to `r1/issued` is refused for its shape first (#1078's review, L3). A decision refused
/// after its signature verified — stale, retargeted, addressed elsewhere, a decider without the scope — keeps its
/// `signed_with` (L1); a forgery keeps a digest and bounded fields only (M1).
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

    let unnamed = post_decision(http_port, "relay-secret", &r0, signed_body(crate::sign_grant_decision(&treasurer, grant_test_signer::fleet_of(&treasurer, &node), DECIDER, &node, FORECASTER, &r0, "issue", Some(600), None, now))).await;
    let own_unsigned = http_raw(http_port, "treasurer-secret", reqwest::Method::POST, &on(&r0), Some(serde_json::json!({"decision": "issue", "shown": block}))).await;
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
    let absent = http(http_port, "treasurer-secret", reqwest::Method::POST, &on("no-such-request"), Some(serde_json::json!({"decision": "issue", "shown": block}))).await;
    let no_word = http_raw(http_port, "treasurer-secret", reqwest::Method::POST, &on(&r0), Some(serde_json::json!({"decision": "maybe", "shown": block}))).await;
    // A request segment that decodes to `r1/issued` (L3): refused for its shape before any refusal on authority, which
    // would otherwise have recorded `decision_unsigned` on a key of no request's shape.
    let slashed = http_raw(http_port, "treasurer-secret", reqwest::Method::POST, &on("r1/issued"), Some(serde_json::json!({"decision": "issue"}))).await;
    let (_, stats) = http(http_port, "treasurer-secret", reqwest::Method::GET, "/stats", None).await;
    let issued = mycelium_core::ops::kv_get(&a.task_ctx, &format!("{}/issued", key(FORECASTER, &r0))).is_some();
    a.shutdown().await;
    let journal = journal_of(&dir);
    let _ = std::fs::remove_dir_all(&dir);

    assert_eq!(code(&slashed), (400, Some("bad_request".into())), "SHAPE: a request segment holding `/`: {}", slashed.1);
    assert!(!journal.iter().any(|r| r.resource.contains("r1/issued")), "SHAPE: a refusal was recorded on a key of no request's shape");
    let resource = key(FORECASTER, &r0);
    let case = |name, answer, status, code, verdict, subject: &str, signed| Case { name, answer, status, code, verdict, operation: "grant.issue", subject: subject.into(), resource: resource.clone(), signed, count: 1, evaluated: None };
    let mut cases = vec![
        case("NAMES NOTHING", unnamed, 403, "decision_names_nothing", DecisionKind::Deny, RELAY, Some(false)),
        Case { count: 2, ..case("UNSIGNED", unsigned, 403, "decision_unsigned", DecisionKind::Deny, RELAY, None) },
        Case { count: 2, ..case("OWN BEARER, UNSIGNED", own_unsigned, 403, "decision_unsigned", DecisionKind::Deny, DECIDER, None) },
        case("LACKS SCOPE", lacks, 403, "decider_lacks_scope", DecisionKind::Deny, RELAY, Some(true)),
        case("STALE", stale, 403, "stale", DecisionKind::Deny, RELAY, Some(true)),
        case("RETARGETED", retargeted, 403, "decision_retargeted", DecisionKind::Deny, RELAY, Some(true)),
        case("ELSEWHERE", elsewhere, 409, "not_addressed_here", DecisionKind::Deny, RELAY, Some(true)),
        case("MALFORMED", malformed, 400, "decision_signature_malformed", DecisionKind::Indeterminate, RELAY, Some(false)),
        case("GRADE", mismatched, 403, "decision_grade_mismatch", DecisionKind::Deny, RELAY, Some(false)),
        case("UNGRADED", ungraded, 400, "decision_shown_ungraded", DecisionKind::Indeterminate, RELAY, Some(false)),
    ];
    // A key no certificate here names (round 3): refused, as absence fails closed, but `Indeterminate` — the record
    // could be not yet arrived, or tombstoned by any member.
    cases.push(case("FORGED", forged, 403, "not_the_decider", DecisionKind::Indeterminate, RELAY, Some(false)));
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
    let on_tool = Some(format!("tool:{TOOL}@{}", a.node_id()));
    let on = |holder: &str, r: &str| format!("/gateway/grants/{}/{}", segment(holder), segment(r));
    let record = |r: &str| -> serde_json::Value { mycelium_core::ops::kv_get(&a.task_ctx, &key(FORECASTER, r)).and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default() };
    let rewrite = |r: &str, f: &dyn Fn(&mut serde_json::Value)| {
        let mut rec = record(r);
        f(&mut rec);
        assert!(a.kv().set(key(FORECASTER, r), crate::agent::grant_requests::resigned(&a.task_ctx, &rec)));
        crate::Shown::from_record(&rec)
    };
    let bearer = |r: &str, shown: Option<crate::Shown>| {
        let path = on(FORECASTER, r);
        async move { http(http_port, "treasurer-secret", reqwest::Method::POST, &path, Some(serde_json::json!({"decision": "issue", "ttl_secs": 60, "shown": shown}))).await }
    };

    let mut other = asked_block(&requests[0]).unwrap();
    other.arguments_digest = "00".repeat(32);
    let another = bearer(&requests[0], Some(other)).await;
    let shown_1 = rewrite(&requests[1], &|rec| rec["resource"] = "tool:another@127.0.0.1:1".into());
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
    let stranger = http(http_port, "treasurer-secret", reqwest::Method::POST, &on("token:fleet/nobody", "x1"), Some(serde_json::json!({"decision": "issue", "shown": block}))).await;
    let consent = http(http_port, "treasurer-secret", reqwest::Method::POST, &on("consent:fleet/richard", "x2"), Some(serde_json::json!({"decision": "issue", "shown": block}))).await;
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
    // `not_a_member` is discovery (L5): answered and counted, never recorded.
    assert_eq!(code(&stranger), (409, Some("not_a_member".into())), "{}", stranger.1);
    assert!(refusals(&journal, "not_a_member").is_empty(), "DISCOVERY: a holder this node does not know was recorded");
    assert_eq!(refused(&stats, "not_a_member"), 1, "COUNTED: {}", stats["grant_decisions_refused"]);
    let case = |name, answer, status, code, verdict, r: &str, count, on: &Option<String>| Case { name, answer, status, code, verdict, operation: "grant.issue", subject: DECIDER.into(), resource: key(FORECASTER, r), signed: Some(true), count, evaluated: on.clone() };
    let mut cases = vec![
        // N2: established only by comparing against the unsigned request record.
        case("ANOTHER", another, 409, "decision_names_another_request", DecisionKind::Indeterminate, &requests[0], 1, &on_tool),
        case("UNREADABLE", unreadable, 409, "unreadable_request", DecisionKind::Indeterminate, &requests[1], 1, &None),
        // L2: the record's arguments and digest are unsigned bytes; the block's own expiry is the decision's statement.
        case("UNVERIFIED", unverified, 409, "arguments_unverified", DecisionKind::Indeterminate, &requests[2], 1, &on_tool),
        case("EXPIRED", expired, 410, "expired", DecisionKind::Deny, &requests[4], 2, &on_tool),
        // L2: answered by unsigned `…/issued` in the KV, then by this node's own journal.
        case("AGAIN", again, 409, "already_answered", DecisionKind::Indeterminate, &requests[3], 2, &on_tool),
    ];
    let mut consent_case = case("CONSENT", consent, 409, "consent_holder", DecisionKind::Deny, "x2", 1, &None);
    consent_case.resource = key("consent:fleet/richard", "x2");
    cases.push(consent_case);
    // The record's own expiry, which is unsigned: `Indeterminate` (L2).
    let mut fault = case("FAULT DOOR", fault_door, 410, "expired", DecisionKind::Indeterminate, &requests[4], 2, &on_tool);
    fault.subject = "token:fleet/auditor".into();
    fault.signed = None;
    cases.push(fault);
    // Two records under `already_answered` and one subject: tell them apart by verdict.
    let answered = refusals(&journal, "already_answered");
    assert_eq!(answered.len(), 2, "ANSWERED: one record per refusal: {answered:?}");
    assert_eq!(code(&off_record), (409, Some("already_answered".into())), "OFF RECORD: {}", off_record.1);
    let off: Vec<_> = answered.iter().filter(|r| r.decision == DecisionKind::Deny).collect();
    assert_eq!(off.len(), 1, "OFF RECORD: this node's own journal refuses it `Deny`: {answered:?}");
    assert_eq!(off[0].checked.get(1), on_tool.as_ref().map(|e| format!("{EVALUATED_RESOURCE}{e}")).as_ref(), "OFF RECORD: the evaluated resource");
    let journal_less: Vec<AeEvidence> = journal.iter().filter(|r| !(r.checked.first().is_some_and(|c| c.ends_with("already_answered")) && r.decision == DecisionKind::Deny)).cloned().collect();
    check(&cases, &journal_less, &stats);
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
    let node = a.node_id().to_string();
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
    a.task_ctx.grant_decisions_spent.forget_for_test(&key(FORECASTER, &requests[2]));
    let elsewhere = revoke(http_port, &requests[2]).await;
    let unsigned = post_revoke(http_port, "relay-secret", &requests[2], serde_json::json!({"reason": "r"})).await;
    let never = revoke(http_port, &requests[3]).await;
    // A grant issued before `bound:resource:` (a node holder's): its evaluated resource is derived, as the revoke does.
    let me = crate::agent::gateway_caller::node_principal(a.node_id());
    let p = |s: &str| crate::mandate::PrincipalId::new(s).unwrap();
    let mandate = crate::mandate::Mandate {
        holder: p(&me),
        established_by: p(&me),
        purpose: "an older grant".into(),
        scope: format!("{}old1", crate::mandate::grant::GRANT_SCOPE_PREFIX),
        operations: vec![format!("tools/call:tool:{TOOL}")],
        epoch: 1,
        term: crate::mandate::TermId::new("old1").unwrap(),
        valid_from_ms: 0,
        valid_until_ms: u64::MAX,
    };
    let older = crate::mandate::test_sign::grant(&a.task_ctx.tls.get().unwrap().signing_key(), mandate, a.fleet_id().unwrap());
    assert!(a.kv().set(format!("grant/{me}/old1/issued"), bytes::Bytes::from(serde_json::to_vec(&older).unwrap())));
    let older = || async { http(http_port, "treasurer-secret", reqwest::Method::POST, &format!("/gateway/grants/{}/old1/revoke", segment(&me)), Some(serde_json::json!({"reason": "r"}))).await };
    let (older_once, older_twice) = (older().await, older().await);
    let (_, stats) = http(http_port, "treasurer-secret", reqwest::Method::GET, "/stats", None).await;
    a.shutdown().await;
    let journal = journal_of(&dir);
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(older_once.0, 200, "{}", older_once.1);

    let case = |name, answer, status, code, verdict, subject: &str, r: &str| Case { name, answer, status, code, verdict, operation: "grant.revoke", subject: subject.into(), resource: key(FORECASTER, r), signed: Some(true), count: 1, evaluated: None };
    // What refuses it is this node's own signed revocation; the grant verified, so its resource is named (L4).
    let mut twice = case("TWICE", twice, 409, "already_revoked", DecisionKind::Deny, DECIDER, &requests[0]);
    twice.count = 2; // and the older grant's, below
    twice.evaluated = Some(format!("tool:{TOOL}@{node}"));
    check(
        &[
            twice,
            case("UNREADABLE", unreadable, 409, "unreadable_grant", DecisionKind::Indeterminate, DECIDER, &requests[1]),
            // N2: `established_by` is read from unsigned `…/issued` bytes.
            case("NOT THE ISSUER", elsewhere, 409, "not_the_issuer", DecisionKind::Indeterminate, DECIDER, &requests[2]),
            Case { signed: None, ..case("UNSIGNED", unsigned, 403, "decision_unsigned", DecisionKind::Deny, RELAY, &requests[2]) },
        ],
        &journal,
        &stats,
    );
    assert_eq!(code(&older_twice), (409, Some("already_revoked".into())), "{}", older_twice.1);
    let older_record = refusals(&journal, "already_revoked").into_iter().find(|r| r.resource == format!("grant/{me}/old1")).expect("the older grant's refusal is recorded");
    assert_eq!(older_record.checked.get(1), Some(&format!("{EVALUATED_RESOURCE}tool:{TOOL}@{node}")), "DERIVED: {:?}", older_record.checked);
    assert_eq!(stats["grant_issued_refused"]["revoke"].as_u64(), Some(1), "the owner-signed rule's counter still moves: {}", stats["grant_issued_refused"]);
    assert_eq!(code(&never), (404, Some("not_issued".into())), "{}", never.1);
    assert!(refusals(&journal, "not_issued").is_empty(), "DISCOVERY: a grant never issued was recorded");
}

/// **A signed issue the start fence refuses is recorded `Indeterminate`** (`decision_predates_start`): whether an
/// earlier process answered it is what this node cannot establish. The memory's own counter still moves. The request
/// is a member's record at a key this process did not mint (a request it minted itself is not fenced since #1068).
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
    let minted = asked["request"].as_str().unwrap().to_string();
    // A copy of the record, under this node's signature, at an id this process did not mint.
    let request = format!("{:016x}{}", u64::MAX, &minted[16..]);
    let mut rec: serde_json::Value = serde_json::from_slice(&mycelium_core::ops::kv_get(&a.task_ctx, &key(FORECASTER, &minted)).unwrap()).unwrap();
    rec["request"] = serde_json::json!(request);
    assert!(a.kv().set(key(FORECASTER, &request), crate::agent::grant_requests::resigned(&a.task_ctx, &rec)), "one it did not mint, which only it can sign");
    let node = a.node_id().to_string();
    let signed = crate::sign_grant_decision_naming(&treasurer, grant_test_signer::fleet_of(&treasurer, &node), DECIDER, &node, FORECASTER, &request, "issue", Some(600), None, mycelium_core::sim_seam::wall_now_ms(), &crate::Shown::from_record(&rec).unwrap());
    let answer = post_decision(http_port, "relay-secret", &request, serde_json::json!({"decision": "issue", "ttl_secs": 600, "signed": signed})).await;
    let (_, stats) = http(http_port, "treasurer-secret", reqwest::Method::GET, "/stats", None).await;
    a.shutdown().await;
    let journal = journal_of(&dir);
    let _ = std::fs::remove_dir_all(&dir);
    // A verified decider's decision, relayed: the relay is the subject, and the decider's `signed_with` is on the record.
    check(
        &[Case { name: "FENCED", answer, status: 409, code: "decision_predates_start", verdict: DecisionKind::Indeterminate, operation: "grant.issue", subject: RELAY.into(), resource: key(FORECASTER, &request), signed: Some(true), count: 1, evaluated: Some(format!("tool:{TOOL}@{node}")) }],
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
    let grant = crate::mandate::test_sign::grant(&ed25519_dalek::SigningKey::from_bytes(&[0; 32]), mandate, crate::mandate::test_sign::FLEET);
    assert!(a.kv().set(format!("grant/{me}/r1/issued"), bytes::Bytes::from(serde_json::to_vec(&grant).unwrap())));
    let caller = crate::agent::gateway_caller::ResolvedPrincipal { principal: "token:fleet/auditor".into(), scopes: vec!["grant:issue".into()], subject_token: None };
    let answered = crate::agent::http::grants::revoke_grant(&a.task_ctx, Some(&caller), None, &me, "r1").await;
    let counted = a.task_ctx.grant_decision_refusals.snapshot();
    a.task_ctx.evidence_journal.get().unwrap().refusals_recorded().await;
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
        (R::KeyNotOnRecord(s()), Indeterminate),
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
    assert_eq!((R::CertificateUnread(s()).code(), R::KeyNotOnRecord(s()).code()), ("not_the_decider", "not_the_decider"), "answered as before");
}

/// **A body over the decision routes' limit is refused before any handler work, and writes nothing** (#1078's review,
/// M1). A decision is a few hundred bytes; axum's `Json` default let a 2 MiB body through, every string of a forged
/// signed decision on its refusal's record. At the 64 KiB limit, a relay's unsigned issue and its unsigned revocation
/// with a 70 000-byte `reason` are refused `413`: no refusal record and no count. Under the limit, the same issue is
/// refused `decision_unsigned`, recorded (the control). Seen failing first with the limit removed: both over-limit
/// bodies were refused `decision_unsigned` and recorded.
#[tokio::test]
async fn a_body_over_the_decision_routes_limit_is_refused_before_anything_is_recorded() {
    let (dir, http_port, a, _ran, _treasurer, requests) = decision_fleet("refusal-limit", 1).await;
    let big = "x".repeat(70_000);
    let path = format!("/gateway/grants/{}/{}", segment(FORECASTER), segment(&requests[0]));
    let issue = http_raw(http_port, "relay-secret", reqwest::Method::POST, &path, Some(serde_json::json!({"decision": "refuse", "reason": big}))).await;
    let revoke = http_raw(http_port, "relay-secret", reqwest::Method::POST, &format!("{path}/revoke"), Some(serde_json::json!({"reason": big}))).await;
    let (_, before) = http(http_port, "treasurer-secret", reqwest::Method::GET, "/stats", None).await;
    // The tool name is bounded where a request is asked, so no legitimate decision nears the limit (round 2).
    let long_tool = http(http_port, "fc-secret", reqwest::Method::POST, "/gateway/grants/request", Some(serde_json::json!({"tool": "t".repeat(1025), "arguments": {}}))).await;
    let at_bound = http(http_port, "fc-secret", reqwest::Method::POST, "/gateway/grants/request", Some(serde_json::json!({"tool": "t".repeat(1024), "arguments": {}}))).await;
    let control = http_raw(http_port, "relay-secret", reqwest::Method::POST, &path, Some(serde_json::json!({"decision": "refuse", "reason": "short"}))).await;
    a.shutdown().await;
    let journal = journal_of(&dir);
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!((issue.0, revoke.0), (413, 413), "OVER THE LIMIT: {} / {}", issue.1, revoke.1);
    assert_eq!(code(&long_tool), (400, Some("tool_name_too_long".into())), "TOOL NAME: {}", long_tool.1);
    assert_ne!(at_bound.1["error"], "tool_name_too_long", "a name at the bound is not refused for its length: {}", at_bound.1);
    assert_eq!(before["grant_decisions_refused"], serde_json::json!({}), "nothing counted over the limit");
    assert_eq!(code(&control), (403, Some("decision_unsigned".into())), "the control: {}", control.1);
    assert_eq!(refusals(&journal, "decision_unsigned").len(), 1, "only the control is recorded: {journal:?}");
}
