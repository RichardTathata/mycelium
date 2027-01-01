//! The supervisor's door for **grants** (adopter-surface X3): `GET /gateway/grants/pending` (`grant:read`) lists the
//! requests agents have written under `grant/{agent}/{request}` and not yet answered; `POST /gateway/grants/{agent}/{request}`
//! (`grant:issue`) issues or refuses one. Issuing is an action the evaluator sees — *may this principal grant this
//! tool for this agent* — decided by the same preflight every door runs, with the issuer as the actor
//! (`grant.issue`, `tool:{tool}@{agent node}`), so a client holding `grant:issue` is not thereby an approver of
//! everything; a grant issued without that permit is refused and recorded. An issued grant is a scoped mandate
//! (`crate::mandate::grant::GRANT_SCOPE_PREFIX`) signed by **this node's** identity key, with the issuer named in its
//! `purpose` and on the evidence record: the supervisor is the actor of the decision, the node is the signing
//! authority an agent's verifier is entitled to trust (`EntitlementTable::entitle_grants`). The write of `…/issued`
//! answers with the receipt's rung, so a supervisor knows whether the grant has reached their node's disk or only its
//! memory; reaching the agent's node is gossip's, and the agent's wait observes it.

use super::*;
use crate::mandate::grant::{SignedMandateGrant, GRANT_SCOPE_PREFIX};
use crate::mandate::{Mandate, PrincipalId, TermId};
use mycelium_core::sig;
use super::super::state_machine::{bounded, grant_tool_name_too_long};

/// The longest id of a request on which a grant is issued; this library's are under 100 bytes.
const REQUEST_ID_AT_MOST: usize = 256;

/// The route's own vocabulary on a refusal.
fn refused(status: StatusCode, error: &str, detail: impl Into<String>) -> axum::response::Response {
    (status, Json(json!({ "ok": false, "error": error, "detail": detail.into() }))).into_response()
}

/// Every request record under `grant/` whose `…/issued` is absent, that no refusal answers and whose expiry is ahead.
fn pending(ctx: &TaskCtx, now_ms: u64) -> Vec<serde_json::Value> {
    let entries = crate::store::scan_kv_prefix(&ctx.kv_state, "grant/");
    let answered: std::collections::HashSet<String> = entries
        .iter()
        .filter_map(|(k, _)| k.strip_suffix("/issued").map(str::to_string))
        .collect();
    let mut out: Vec<serde_json::Value> = entries
        .iter()
        .filter(|(k, _)| k.matches('/').count() == 2 && !answered.contains(k.as_ref()))
        .filter_map(|(k, v)| {
            let mut rec: serde_json::Value = serde_json::from_slice(v).ok()?;
            // The signature last: a refusal of a request that is over anyway is not verified at every read.
            (rec["expires_at_ms"].as_u64()? > now_ms && !grant_refusals::stands(ctx, k, now_ms)).then(|| {
                rec["key"] = json!(k.as_ref());
                rec
            })
        })
        .collect();
    out.sort_by_key(|r| r["requested_at_ms"].as_u64().unwrap_or(0));
    out
}

/// `GET /gateway/grants/pending` — the open requests, oldest first.
pub(super) async fn gw_grants_pending(State(ctx): State<Arc<HttpCtx>>) -> impl IntoResponse {
    let now_ms = ctx.agent_ctx.hlc.decision_now_ms();
    let rows = pending(&ctx.agent_ctx, now_ms);
    set_pending_gauge(&ctx.agent_ctx, now_ms);
    Json(json!({ "ok": true, "pending": rows, "now_ms": now_ms }))
}

/// The gauge moves when a request is written (the state machine) and when one is answered (here), not only when
/// someone polls (#673's review, finding 9).
fn set_pending_gauge(ctx: &TaskCtx, now_ms: u64) {
    #[cfg(feature = "metrics")]
    metrics::gauge!("mycelium_grants_pending").set(super::super::state_machine::pending_grants(ctx, now_ms) as f64);
    #[cfg(not(feature = "metrics"))]
    let _ = (ctx, now_ms);
}

/// The signed decision in a body. One with no `f` was signed for 2.x, and its refusal says what to do.
fn read_signed<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<crate::agent::grant_decision::SignedDecision>, D::Error> {
    use serde::{de::Error as _, Deserialize as _};
    let Some(signed) = Option::<serde_json::Value>::deserialize(d)? else { return Ok(None) };
    let of_2_x = if signed.get("f").is_none() { crate::agent::client_sig::SIGNED_FOR_NO_FLEET } else { "" };
    serde_json::from_value(signed).map(Some).map_err(|e| D::Error::custom(format!("{e}{of_2_x}")))
}

#[derive(serde::Deserialize)]
pub(super) struct GrantDecisionBody {
    /// `"issue"` or `"refuse"`.
    decision: String,
    /// How long the grant stands, from now; default 300 s, at most 3 600 s.
    #[serde(default)]
    ttl_secs: Option<u64>,
    /// A refusal's reason, shown to the agent.
    #[serde(default)]
    reason: Option<String>,
    /// The decider's signature over this decision (identity-and-lifecycle I3, D3): required, whichever scope the bearer
    /// holds (§9 O6). Optional here so its absence is refused by name (`decision_unsigned`), not as a parse error.
    #[serde(default, deserialize_with = "read_signed")]
    signed: Option<crate::agent::grant_decision::SignedDecision>,
    /// Where a bearer's unsigned decision named what it was made on (identity-and-lifecycle I7-S, D4). A signed
    /// decision names its block inside `signed`, and a body carrying both is refused.
    #[serde(default)]
    shown: Option<crate::agent::grant_decision::Shown>,
}

/// A signed decision as it was presented, with the bearer that carried it (identity-and-lifecycle I3): kept on the
/// answer's record and on the evidence record (`signed_decision`), so the decision can be re-verified afterwards
/// (`SignedDecision::verify_signature`) — #754's review, finding 4.
///
/// Its fields are private to this module (#810's confirm round, D): a `Relayed` is built in one place,
/// [`decision_actor`], from a decision [`grant_decision::verify`](crate::agent::grant_decision::verify) admitted, so
/// the [`VerifiedDecision`] made from it cannot be assembled anywhere else in the crate.
pub(crate) struct Relayed {
    signed: crate::agent::grant_decision::SignedDecision,
    /// Which key signed it and the grade recorded with it (identity-and-lifecycle I7), as
    /// [`grant_decision::verify`](crate::agent::grant_decision::verify) established them: for a consent key the grade
    /// its certificate carries — the operator's statement, never an observation.
    signed_with: crate::agent::grant_decision::SignedWith,
    relay: String,
    decision: &'static str,
    ttl_secs: Option<u64>,
    reason: Option<String>,
}

impl Relayed {
    /// The evidence record's `signed_decision`: the body, the decision's terms, the relay, and `signed_with` — the
    /// key's kind and the grade the decision was evaluated with (I7).
    fn evidence(&self) -> serde_json::Value {
        json!({ "signed": self.signed, "signed_with": self.signed_with, "decision": self.decision, "ttl_secs": self.ttl_secs, "reason": self.reason, "relayed_by": self.relay })
    }

    /// What the preflight is handed: the signed decision for the evidence record, and which key signed with what
    /// grade for the envelope.
    fn verified(relayed: Option<&Relayed>) -> Option<VerifiedDecision> {
        relayed.map(|r| VerifiedDecision { evidence: r.evidence(), signed_with: r.signed_with.clone(), relay: r.relay.clone() })
    }

}

/// **A signed grant decision this module verified**, as the preflight takes it (#810's review, finding 5): the
/// evidence record's `signed_decision` and the envelope's `signed_with`. Its fields are private and it is built in
/// one place, [`Relayed::verified`], from a decision [`grant_decision::verify`](crate::agent::grant_decision::verify)
/// admitted — so no other door, in this crate or a companion, can put a grade on an envelope.
pub(crate) struct VerifiedDecision {
    evidence: serde_json::Value,
    signed_with: crate::agent::grant_decision::SignedWith,
    relay: String,
}

impl VerifiedDecision {
    #[cfg(all(test, feature = "compliance"))]
    pub(super) fn for_test(relay: &str) -> Self {
        Self { evidence: json!({}), signed_with: serde_json::from_value(json!({ "key": "ed25519", "grade": "service", "grade_source": "certificate_scheme" })).unwrap(), relay: relay.into() }
    }

    /// The evidence record's `signed_decision`, the envelope's `signed_with`, and the bearer that presented it.
    pub(super) fn into_parts(self) -> (serde_json::Value, crate::agent::grant_decision::SignedWith, String) {
        (self.evidence, self.signed_with, self.relay)
    }
}

/// Who answers a decision route's request (identity-and-lifecycle I3, D3, D5).
struct DecisionActor {
    /// The actor the evaluator decides with: the decider of the signed body.
    caller: ResolvedPrincipal,
    /// The signed body and the bearer that carried it.
    relayed: Relayed,
    /// An issue or refusal naming nothing of what its decider saw, admitted under `gateway_accept_unnamed_decisions`
    /// (I7-S, D2): counted once it is answered.
    unnamed: bool,
    /// What the decision names (I7-S): the signed block, compared with the record.
    named: Option<crate::agent::grant_decision::Shown>,
}

/// Who a decision route's answer is decided by, and who carried it.
///
/// A body carrying `signed` is the decider's: verified ([`grant_decision::verify`](crate::agent::grant_decision::verify)),
/// the decider holding `grant:issue` at this gateway, and the decider the actor — the bearer, which needs only
/// `grant:relay`, is named as the relay. **A body without `signed` is refused `decision_unsigned`, whichever scope the
/// bearer holds** (§9 O6, `deprecations.md` §259): a bearer is a credential anyone who holds it can present, and a
/// grant's authority is a decider's own promise.
///
/// What the decision names (identity-and-lifecycle I7-S) is the block inside `signed`. An issue or refusal naming none is refused `decision_names_nothing` unless
/// this gateway sets `gateway_accept_unnamed_decisions` (D2); a revocation names none.
///
/// A refusal on authority grounds is recorded, counted and logged ([`record_refusal`], #911), with the bearer that
/// presented the decision as its subject ([`record_refusal`] says why never the decider).
#[allow(clippy::too_many_arguments)]
async fn decision_actor(
    ctx: &Arc<TaskCtx>,
    caller: Option<&ResolvedPrincipal>,
    agent: &str,
    request: &str,
    decision: &'static str,
    ttl_secs: Option<u64>,
    reason: Option<&str>,
    signed: Option<&crate::agent::grant_decision::SignedDecision>,
    body_shown: Option<&crate::agent::grant_decision::Shown>,
) -> Result<DecisionActor, Box<axum::response::Response>> {
    match decision_actor_checked(ctx, caller, agent, request, decision, ttl_secs, reason, signed, body_shown) {
        Ok(actor) => Ok(actor),
        Err(refused_with) => {
            let (refusal, verified) = *refused_with;
            let bearer = caller.map(|c| c.principal.clone()).unwrap_or_else(|| gateway_caller::PRINCIPAL_ANONYMOUS.to_string());
            let presented = signed.map(|s| presented_decision(s, verified.as_ref(), decision, ttl_secs, reason, &bearer));
            record_refusal(ctx, &bearer, decision, agent, request, &refusal, presented).await;
            Err(Box::new(refusal.into_response()))
        }
    }
}

/// A signed decision as it was presented, for the evidence record of its refusal (#911). **Where its signature
/// verified**, the body, the decision's terms, the relay and `signed_with` — [`Relayed::evidence`]'s shape, so the
/// record re-verifies. **Where it did not** (a forgery, or a decision this node cannot judge yet: a certificate not on
/// record, no identity, no issuer), it is marked `"verified": false` and kept whole while the body and its reason
/// serialise to at most [`PRESENTED_WHOLE_BOUND`] bytes — a genuine decision is under 1 KiB, and an `Indeterminate`
/// record must stay re-verifiable once the node can judge it (#1078's review, N1). Above that its strings are the
/// caller's choosing (M1): the record keeps the SHA-256 of the body as re-serialised (serde JSON; unknown fields
/// dropped) and its identifying fields cut to [`PRESENTED_FIELD_BOUND`] bytes.
fn presented_decision(
    signed: &crate::agent::grant_decision::SignedDecision,
    verified: Option<&crate::agent::grant_decision::SignedWith>,
    decision: &str,
    ttl_secs: Option<u64>,
    reason: Option<&str>,
    relay: &str,
) -> serde_json::Value {
    if let Some(w) = verified {
        return json!({ "signed": signed, "signed_with": w, "decision": decision, "ttl_secs": ttl_secs, "reason": reason, "relayed_by": relay });
    }
    let bytes = serde_json::to_vec(signed).unwrap_or_default();
    if bytes.len() + reason.map_or(0, str::len) <= PRESENTED_WHOLE_BOUND {
        return json!({ "verified": false, "signed": signed, "decision": decision, "ttl_secs": ttl_secs, "reason": reason, "relayed_by": relay });
    }
    let cut = |s: &str| bounded(s, PRESENTED_FIELD_BOUND);
    let d: [u8; 32] = <sha2::Sha256 as sha2::Digest>::digest(&bytes).into();
    let digest = super::action_evaluator::hex32(&d);
    json!({
        "verified": false,
        "sha256": digest,
        "presented": {
            "decider": cut(&signed.decider), "node": cut(&signed.node), "agent": cut(&signed.agent), "request": cut(&signed.request),
            "t": signed.t, "grade": signed.grade.as_deref().map(cut),
        },
        "decision": decision, "ttl_secs": ttl_secs, "reason": reason.map(cut), "relayed_by": relay,
    })
}

/// How long each identifying field of a signed decision that did not verify is kept on its refusal's record.
const PRESENTED_FIELD_BOUND: usize = 256;

/// The largest signed decision that did not verify kept whole on its refusal's record, with its reason (N1).
const PRESENTED_WHOLE_BOUND: usize = 4 * 1024;

/// How long a refusal's detail is kept as its record's `reason` and in its log line (#1078's review, M1).
const REFUSAL_DETAIL_BOUND: usize = 512;

/// The grant decision and revoke routes' body limit (#1078's review, M1): a decision is a few hundred bytes; axum's
/// default for `Json` is 2 MiB. Over it, the route answers `413` before any handler runs, so nothing is recorded.
pub(super) const GRANT_DECISION_BODY_LIMIT: usize = 64 * 1024;

/// **A refusal on authority grounds before the preflight is recorded, counted and logged** (#911). The node promises
/// to record what it decided at an enforcement point, and refusing a decider's decision as not authoritative here is
/// a decision about authority. So each [`GrantRefusal::Authority`] the decision and revoke routes answer is counted
/// under its code (`/stats` `grant_decisions_refused`), logged, and — where an action evaluator is attached, the
/// enforcement point being configured — written to the evidence journal through [`ae_record`], as every evaluator
/// decision is: a `Decided` record at `gateway:grants/issue`, its verdict the refusal's (`Deny`, or `Indeterminate`
/// where authority could not be established — AE0 §9), `Execution::None`, the code in `checked` and the detail as its
/// `reason`, no policy revision (no policy decided it), the presented `signed_decision` when there is one —
/// [`AeEvidence::for_destination_refusal`](super::action_evaluator::AeEvidence::for_destination_refusal)'s shape. Its
/// `resource` is the request's key, `grant/{holder segment}/{request}`: a refusal before the request record is read,
/// or of a record that does not check, has no resource of the record's to name.
///
/// Every other refusal ([`GrantRefusal::Door`]) is not recorded here: a shape refusal, a request or grant that is not
/// there (discovery, not authority — `docs/guide/20-authorising-actions.md`, act 5), a decision already in flight, or
/// one after the preflight, which the preflight recorded.
///
/// **The subject is the bearer that presented the decision, never the decider it names.** The signed body, with the decider and (where its signature verified) `signed_with`, is in
/// `signed_decision`. A record's subject is history: the per-actor index observes every record at the point
/// `gateway`, the same history the decider's own calls at `/mcp` and `/a2a` are counted in, and keeps at most
/// `PER_ACTOR` entries per actor. Were a refusal written under the decider, a relay replaying one genuine signed
/// decision — refused `already_answered` each time — or presenting forged ones could fill the decider's history with
/// denials, evicting its permits and leaving its history-limited rules `Indeterminate`. Under the bearer, a flood is
/// the flooder's own, and attributed to the credential that sent it.
///
/// Nothing here bounds the journal: each refusal is one more record, as each evaluator refusal at `/mcp` or `/a2a` is, unless as
/// many as may wait for the disk already do ([`EvidenceJournal::append_refusal`](super::evidence_journal::EvidenceJournal)). The route admits only a bearer holding `grant:issue` or `grant:relay` (under `compliance`)
/// (`docs/features/grants.md`).
pub(super) async fn record_refusal(
    ctx: &Arc<TaskCtx>,
    subject: &str,
    decision: &str,
    agent: &str,
    request: &str,
    refusal: &GrantRefusal,
    signed_decision: Option<serde_json::Value>,
) {
    use super::action_evaluator as ae;
    let GrantRefusal::Authority { code, detail, verdict, evaluated, .. } = refusal else { return };
    ctx.grant_decision_refusals.note(code);
    // Bounded, and a field rendered by `Debug` (#1078's review, M1, M2): the detail carries a caller's text — a
    // decider, a node — so it is never the format string, where a newline would forge a log line.
    let detail = bounded(detail, REFUSAL_DETAIL_BOUND);
    tracing::warn!(code, subject, agent, request, decision, detail = ?detail, "a grant decision was refused on authority grounds before the evaluator ran");
    let Some(evaluator) = ctx.action_evaluator.get() else { return };
    let operation = format!("grant.{decision}");
    // The path's shape is checked before any refusal recorded here (#1078's review, L3), so it always parses.
    let Some((segment, _)) = super::gateway_authority::grant_holder_from_path(agent) else { return };
    let resource = format!("grant/{segment}/{request}");
    let mapping = ae::evaluator_facts(evaluator, &operation, &resource).map_or_else(|| ae::ActionMapping::unmapped("", ""), |(_, m, _)| m);
    let now_ms = ctx.hlc.moment().wall_ms;
    let operation_id = format!("gw:{}/{:016x}", ctx.node_id, mycelium_core::sim_seam::rng_u64_from("grant/refusal-record", 0));
    let envelope = ae::ActionEnvelope {
        attempt_id: format!("{operation_id}/00000000"),
        operation_id,
        actor: subject.to_string(),
        via: ctx.node_id.clone(),
        scopes: Vec::new(),
        operation,
        resource,
        arguments_digest: super::gateway_authority::arguments_digest(&json!({ "agent": agent, "request": request })),
        selected_arguments: serde_json::Map::new(),
        mapping,
        expected_policy_revision: None,
        issued_at_ms: now_ms,
        not_after_ms: now_ms,
        mandate: None,
        destination: None,
        data_class: None,
        correlation: None,
        parent: None,
        signed_with: None,
    };
    // The resource the evaluator decides this request on, where the refusal came after it was established —
    // `tool:{tool}@{node}` from a record that checked, or the grant's own — as a second `checked` line, so a refusal
    // joins the request's evaluator records (#1078's review, L4). Not `selected_arguments`: those are the envelope's,
    // and no record carries them (AE0 §5).
    let checked = std::iter::once(format!("{REFUSED_BEFORE_EVALUATION}{code}")).chain(evaluated.iter().map(|r| format!("{EVALUATED_RESOURCE}{r}")));
    let decided = ae::Decision::new(*verdict, detail, "").checking(checked);
    let mut evidence = ae::AeEvidence::for_decision(&envelope, &decided, ae::Execution::None, ENFORCEMENT_POINT_GRANT_ISSUE);
    evidence.signed_decision = signed_decision;
    if let Err(e) = ae_record(ctx, &evidence, super::authz::Recording::OfRefusal { presenter: subject }).await {
        // The refusal stands either way: nothing runs on it.
        tracing::warn!(code, subject, error = ?e, "a grant decision's refusal could not be recorded in the evidence journal; it is refused all the same");
    }
}

/// The prefix of the one `checked` line a refusal's record carries before its code (#911): what tells it from a record
/// the evaluator decided.
pub(crate) const REFUSED_BEFORE_EVALUATION: &str = "refused before the evaluator: ";

/// The prefix of a refusal record's second `checked` line, where it has one: the resource the evaluator decides the
/// request on — the evaluator records' `resource` (#1078's review, L4).
pub(crate) const EVALUATED_RESOURCE: &str = "evaluated resource: ";

/// [`decision_actor`]'s checks. A refusal carries the decision's `signed_with` when its signature verified.
#[allow(clippy::too_many_arguments)]
fn decision_actor_checked(
    ctx: &Arc<TaskCtx>,
    caller: Option<&ResolvedPrincipal>,
    agent: &str,
    request: &str,
    decision: &'static str,
    ttl_secs: Option<u64>,
    reason: Option<&str>,
    signed: Option<&crate::agent::grant_decision::SignedDecision>,
    body_shown: Option<&crate::agent::grant_decision::Shown>,
) -> Result<DecisionActor, Box<(GrantRefusal, Option<crate::agent::grant_decision::SignedWith>)>> {
    use crate::agent::grant_decision::{self as gd, DecisionRefusal};
    let refuse = |r: DecisionRefusal| Box::new((GrantRefusal::of_decision(r), None));
    // The path's shape before any refusal on authority grounds (#1078's review, L3): a refusal recorded names a
    // request key of a shape this node reads — never `r1/issued`.
    if request.contains('/') || agent.is_empty() || request.is_empty() {
        return Err(Box::new((GrantRefusal::door(StatusCode::BAD_REQUEST, "bad_request", "the agent is named and the request is one key segment"), None)));
    }
    let Some((_, holder)) = super::gateway_authority::grant_holder_from_path(agent) else {
        return Err(Box::new((GrantRefusal::door(StatusCode::BAD_REQUEST, "bad_request", format!("{agent} is neither a node principal, a client principal nor a client principal's hex segment")), None)));
    };
    let Some(signed) = signed else { return Err(refuse(DecisionRefusal::Unsigned)) };
    if body_shown.is_some() {
        return Err(Box::new((GrantRefusal::door(StatusCode::BAD_REQUEST, "bad_request", "a signed decision names what its decider saw inside `signed` (signed.shown), never beside it"), None)));
    }
    // As I1's doors refuse a signed call (#754's review, finding 5): without an issuer no decider is a principal here.
    if ctx.config.gateway_identity_issuer.is_none() {
        return Err(refuse(DecisionRefusal::IssuerUnset));
    }
    // The key and grade, then the targets (`holder` is the path's, what the decider signed): a target the decision
    // misses is refused after the signature verified, so its record keeps the `signed_with` (#1078's review, L1).
    let signed_with = gd::verify_key(ctx, signed, decision, ttl_secs, reason).map_err(refuse)?;
    if let Err(r) = gd::verify_targets(ctx, signed, &holder, request, ctx.hlc.moment()) {
        return Err(Box::new((GrantRefusal::of_decision(r), Some(signed_with))));
    }
    if !decider_holds_grant_issue(ctx, &signed.decider) {
        return Err(Box::new((GrantRefusal::of_decision(DecisionRefusal::DeciderLacksScope), Some(signed_with))));
    }
    // The grade this gateway's operator accepts for a consent principal (the maintainer, 2026-11-17: bound outside
    // the KV). `verify` established that the signed body and the certificate this node read name one grade; the
    // operator's own entry must name it too, or the decision is refused by name and counted — so which certificate
    // reached this node first decides nothing.
    if let Some(accepted) = consent_grade_accepted(ctx, &signed.decider)
        && accepted != signed_with.grade
    {
        ctx.client_certs.grade_not_accepted.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let refusal = DecisionRefusal::GradeNotAccepted(format!(
            "the decision is signed at the grade `{}`, the grade of {}'s consent certificate on record here; this gateway's gateway_consent_principals entry accepts `{accepted}` for it. If the key was re-certified, the certificate on record here is not the newest, or the entry's signed_with was not updated",
            signed_with.grade, signed.decider
        ));
        return Err(Box::new((GrantRefusal::of_decision(refusal), Some(signed_with))));
    }
    let relay = caller.map(|c| c.principal.clone()).unwrap_or_else(|| gateway_caller::PRINCIPAL_ANONYMOUS.to_string());
    Ok(DecisionActor {
        caller: ResolvedPrincipal { principal: signed.decider.clone(), scopes: vec!["grant:issue".to_string()], subject_token: None },
        relayed: Relayed { signed: signed.clone(), signed_with, relay, decision, ttl_secs, reason: reason.map(str::to_string) },
        unnamed: decision != "revoke" && signed.shown.is_none(),
        named: signed.shown.clone(),
    })
}

/// Who issued a grant, from the `purpose` this node writes on it ([`decide_grant`]): the decider alone. A decision a
/// relay carried is written `grant issued by {decider} (signed, relayed by {relay}) for request …`, and the relay
/// issued nothing.
fn purpose_issuer(purpose: &str) -> Option<&str> {
    let named = purpose.strip_prefix("grant issued by ")?.split(" for request ").next()?;
    named.split(" (signed, relayed by ").next()
}

/// One decision at a time per request on this node (#754's review, finding 1): held from before the request is read
/// until its answer is written (or refused), so a concurrent copy of a decision — issue or revoke — is
/// answered `409 decision_in_flight` while this one runs and `already_answered` / `already_revoked` after it. Two
/// gateways answering one request at once are not serialised by it (each would sign its own grant), stated.
struct DecisionClaim<'a> {
    ctx: &'a TaskCtx,
    key: String,
}

impl<'a> DecisionClaim<'a> {
    fn take(ctx: &'a TaskCtx, key: &str) -> Result<Self, GrantRefusal> {
        if ctx.grant_decisions_in_flight.pin().insert(key.to_string()) {
            Ok(Self { ctx, key: key.to_string() })
        } else {
            Err(GrantRefusal::door(StatusCode::CONFLICT, "decision_in_flight", format!("another decision on {key} is being answered at this node; retry: it will answer already_answered or already_revoked once that one is written")))
        }
    }
}

impl Drop for DecisionClaim<'_> {
    fn drop(&mut self) {
        self.ctx.grant_decisions_in_flight.pin().remove(&self.key);
    }
}

/// The sequence of the checkpoint written beside a grant (`…/checkpoint`), if one is **and it is this node's for this
/// request** ([`checkpoint_by`](grant_revocations::checkpoint_by)). Anything else is absent, counted
/// (`grant_decision_memory.checkpoints_unverified`): the owner-signed rule. A tombstone is absent and not counted; the
/// answers this node gave are its spent-decision memory's, read before this.
fn checkpoint_seq_held(ctx: &TaskCtx, key: &str, request: &str) -> Option<u64> {
    let bytes = mycelium_core::ops::kv_get(ctx, &format!("{key}/checkpoint"))?;
    let held = grant_revocations::checkpoint_by(ctx, request, &ctx.node_id, &bytes);
    if held.is_none() {
        ctx.grant_decisions_spent.checkpoints_unverified.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        tracing::warn!(key, "a grant's checkpoint is not this node's signature for this request: read as absent");
    }
    held.map(|c| c.seq)
}

/// The grant at `{key}/issued` and the node that issued it, if that node signed it for this request, **under a key that counts today**: this is
/// what is shown. One signed under a key its issuer has replaced is refused at every door, and whoever kept that key can write one.
fn issued_at(ctx: &TaskCtx, key: &str) -> Option<(SignedMandateGrant, crate::node_id::NodeId)> {
    let bytes = mycelium_core::ops::kv_get(ctx, &format!("{key}/issued"))?;
    let grant = serde_json::from_slice::<SignedMandateGrant>(&bytes).ok()?;
    let m = &grant.mandate;
    let issuer = m.established_by.as_str().strip_prefix("node:")?.parse::<crate::node_id::NodeId>().ok()?;
    let verified = super::gateway_authority::grant_answers_key(m, key)
        && gateway_caller::signed_by_node(ctx, &sig::domain::MANDATE_GRANT, &issuer, &m.canonical_bytes(), &grant.signature.to_base64());
    verified.then_some((grant, issuer))
}

/// How long the spent-decision memory holds an answer (identity-and-lifecycle I7-S, PR 2): until the latest of the
/// signed decision's admission span (its `t` plus the window behind, **plus one** — freshness admits `now == t +
/// behind`, and the memory drops an answer at its bound: #886's review, finding 4) and each of `bounds` (the request's
/// expiry as this node read it; an issued or revoked grant's `valid_until`). The memory caps the result at
/// `grant_spent::HOLD_CAP_MS` after now.
fn held_until(ctx: &TaskCtx, relayed: Option<&Relayed>, bounds: &[u64]) -> u64 {
    let (behind, _) = gateway_caller::client_issue_time_window(ctx);
    let span = relayed.map_or(0, |r| r.signed.t.saturating_add(behind).saturating_add(1));
    bounds.iter().copied().fold(span, u64::max)
}

/// The signature is fresh **at the instant the memory is read**, under the claim (#886's review, finding 4): `verify`
/// ran before the claim, and a decision it admitted at the edge of its window could reach the memory after the answer
/// it would replay was dropped. Refused `403 stale`, as `verify` refuses it.
fn fresh_under_claim(ctx: &TaskCtx, relayed: Option<&Relayed>, now: impl Into<crate::mandate::Moment>) -> Result<(), GrantRefusal> {
    match relayed {
        Some(r) if !gateway_caller::client_issue_time_fresh(ctx, r.signed.t, now) => {
            Err(GrantRefusal::of_decision(crate::agent::grant_decision::DecisionRefusal::Stale))
        }
        _ => Ok(()),
    }
}

/// Whether a failed answer write is known never to reach the disk, so its withdrawal may be journaled: the store
/// refused it (`StoreFull`, `Rejected`) or nothing was written (`Conflict`). `DurabilityNotEstablished` may still be in
/// the WAL and come back at a restart; `DeliveryUnknown` is unknown (#886's review, finding 3).
fn write_absent(e: &ReceiptError) -> bool {
    matches!(e, ReceiptError::StoreFull { .. } | ReceiptError::Rejected(_) | ReceiptError::Conflict { .. })
}

/// The start fence (identity-and-lifecycle I7-S, PR 2): a **signed issue** an earlier process could have admitted, at a
/// node that cannot remember what that process answered (no journal that existed before this start, or an entry that
/// did not decode), is refused `409 decision_predates_start`, counted. The `grant` fault class passes no
/// signature, so nothing to replay; a refusal and a revocation are not fenced — replaying either is idempotent or on the denial
/// side (#886's review, D-b).
///
/// **Lifted for a request this process minted** (#1068, PR 1; `deprecations.md` §249): a signed issue whose `shown`
/// block names exactly what this process minted at `key` after its start, under this start's tag, signed no earlier
/// than the mint less the drift bound ahead (`SpentDecisions::lifted_minted_here`) — no earlier process can have
/// answered it. Counted. An unnamed signed decision names nothing to compare, and stays fenced.
fn fence(ctx: &TaskCtx, relayed: Option<&Relayed>, key: &str) -> Result<(), GrantRefusal> {
    let Some(r) = relayed else { return Ok(()) };
    let (_, ahead) = gateway_caller::client_issue_time_window(ctx);
    let Some(from) = ctx.grant_decisions_spent.fenced(r.signed.t, ahead) else { return Ok(()) };
    if let Some(shown) = r.signed.shown.as_ref()
        && ctx.grant_decisions_spent.lifted_minted_here(key, shown, r.signed.t, ahead)
    {
        return Ok(());
    }
    ctx.grant_decisions_spent.count(crate::agent::grant_spent::Refusal::BeforeStart);
    // `Indeterminate` (#911): whether an earlier process answered it is what this node cannot establish.
    Err(GrantRefusal::authority(
        StatusCode::CONFLICT,
        "decision_predates_start",
        if from == u64::MAX {
            format!("the decision was signed at {}; this node's memory of its answers was never started, so it admits no signed issue", r.signed.t)
        } else {
            format!("the decision was signed at {} and could have been answered before this node started; it cannot vouch for the answers an earlier process gave (no [persistence], a journal created at this start, or an entry it could not read), so it admits only issues signed at or after {from} — sign it again then", r.signed.t)
        },
        super::action_evaluator::Verdict::Indeterminate,
    ))
}

/// The memory holds `answer` at `key` while the KV holds no record of it: refused as answered all the same, and counted
/// (identity-and-lifecycle I7-S, PR 2). The KV may lack it because a member tombstoned it, the collector removed it, or
/// the node stopped between the journal's fsync and the KV write (answered, with no KV record, until the answer's
/// bound) — the refusal does not say which.
fn answered_off_record(ctx: &TaskCtx, key: &str, answer: crate::agent::grant_spent::Answer, code: &'static str) -> GrantRefusal {
    ctx.grant_decisions_spent.count(crate::agent::grant_spent::Refusal::AnsweredOffRecord);
    GrantRefusal::authority(StatusCode::CONFLICT, code, format!("{key} was already answered at this node ({}): its own record of the answer holds it, though the KV holds no record of it — removed (a member's tombstone, the collector), or never written (the node stopped between its journal and its KV write)", answer.label()), super::action_evaluator::Verdict::Deny)
}

/// A holder this node does not know (#1078's review, L5): a fact about discovery, as `unknown_request` is — counted under
/// its code and logged, and not recorded.
fn not_a_member(ctx: &TaskCtx, detail: String) -> GrantRefusal {
    ctx.grant_decision_refusals.note("not_a_member");
    tracing::warn!(detail = ?bounded(&detail, REFUSAL_DETAIL_BOUND), "a grant decision names a holder this node does not know: refused not_a_member");
    GrantRefusal::door(StatusCode::CONFLICT, "not_a_member", detail)
}

/// The consent grade this gateway's `gateway_consent_principals` entry accepts for the consent principal `decider`
/// (`signed_with`); `None` for a service decider, which the table does not describe. A consent decider reaching
/// this has an entry ([`decider_holds_grant_issue`] ran first), and `validate()` requires every entry to name a
/// grade; an entry that names none (a configuration built in code and never validated) accepts no grade.
fn consent_grade_accepted(ctx: &TaskCtx, decider: &str) -> Option<String> {
    if !crate::agent::grant_decision::is_consent_principal(decider) {
        return None;
    }
    let issuer = super::gateway_identity_issuer(ctx);
    Some(ctx.config.gateway_consent_principals.iter().find(|p| gateway_caller::consent_principal(&issuer, &p.name) == decider).map(|p| p.signed_with.clone()).unwrap_or_default())
}

/// Whether `decider` holds `grant:issue` at this gateway.
///
/// - A **service** (`token:{issuer}/{name}`): a named token of this gateway's issuer whose principal it is and whose
///   scopes admit it. A gateway without `compliance` has no scope model, so every service decider holds it there.
/// - A **consent principal** (`consent:{issuer}/{name}`, identity-and-lifecycle I7, A): an entry of
///   `gateway_consent_principals` naming it with `grant:issue` — its own table, never a named token's, **in every
///   build**: a consent key decides only where an operator wrote it down, so a build without a scope model admits no
///   consent decider it was not given. Each table answers for its own kind only, so granting or revoking one
///   principal never moves the other.
fn decider_holds_grant_issue(ctx: &TaskCtx, decider: &str) -> bool {
    if crate::agent::grant_decision::is_consent_principal(decider) {
        let issuer = super::gateway_identity_issuer(ctx);
        return ctx
            .config
            .gateway_consent_principals
            .iter()
            .any(|p| gateway_caller::consent_principal(&issuer, &p.name) == decider && p.scopes.iter().any(|s| s == "grant:issue"));
    }
    #[cfg(feature = "compliance")]
    {
        let issuer = super::gateway_identity_issuer(ctx);
        ctx.config
            .gateway_named_tokens
            .iter()
            .any(|t| gateway_caller::named_token_principal(&issuer, &t.name) == decider && t.scopes.iter().any(|s| s == "grant:issue" || s == "*"))
    }
    #[cfg(not(feature = "compliance"))]
    {
        let _ = (ctx, decider);
        true
    }
}

/// What a supervisor answers a request with.
pub(crate) enum GrantDecision {
    /// Issue the grant, standing `ttl_secs` from now (default 300 s, at most 3 600 s).
    Issue { ttl_secs: Option<u64> },
    /// Refuse it, with a reason shown to the agent.
    Refuse { reason: Option<String> },
}

/// Why a grant was not issued, refused or revoked — the door's own refusals, and the evaluator's.
#[derive(Debug)]
pub(crate) enum GrantRefusal {
    /// The door's: an unknown or expired request, an answer already written, no identity, a write that failed.
    Door { status: StatusCode, code: &'static str, detail: String },
    /// The evaluator's: the issuer is not admitted to this answer on this resource.
    Policy { reason: &'static str, detail: String, data: serde_json::Value },
    /// The door's, **on authority grounds, before the evaluator** (#911): the decision presented does not carry
    /// authority here (`Deny`), or this node could not establish whether it does (`Indeterminate`). Answered as a
    /// door's refusal is; recorded, counted and logged where it is answered ([`record_refusal`]).
    Authority { status: StatusCode, code: &'static str, detail: String, verdict: super::action_evaluator::Verdict, evaluated: Option<String> },
}

impl GrantRefusal {
    fn door(status: StatusCode, code: &'static str, detail: impl Into<String>) -> Self {
        GrantRefusal::Door { status, code, detail: detail.into() }
    }

    /// A refusal on authority grounds before the evaluator, with the verdict its record carries (#911).
    pub(super) fn authority(status: StatusCode, code: &'static str, detail: impl Into<String>, verdict: super::action_evaluator::Verdict) -> Self {
        GrantRefusal::Authority { status, code, detail: detail.into(), verdict, evaluated: None }
    }

    /// This refusal, naming the resource the evaluator decides the request on (#1078's review, L4).
    fn on_resource(self, resource: &str) -> Self {
        match self {
            GrantRefusal::Authority { status, code, detail, verdict, .. } => GrantRefusal::Authority { status, code, detail, verdict, evaluated: Some(resource.to_string()) },
            other => other,
        }
    }

    /// A [`DecisionRefusal`](crate::agent::grant_decision::DecisionRefusal), as a refusal on authority grounds.
    fn of_decision(r: crate::agent::grant_decision::DecisionRefusal) -> Self {
        Self::authority(r.status(), r.code(), r.detail(), r.verdict())
    }

    /// The door's answer.
    fn into_response(self) -> axum::response::Response {
        match self {
            GrantRefusal::Door { status, code, detail } | GrantRefusal::Authority { status, code, detail, .. } => refused(status, code, detail),
            GrantRefusal::Policy { reason, detail, data } => (StatusCode::FORBIDDEN, Json(json!({ "ok": false, "error": reason, "detail": detail, "data": data }))).into_response(),
        }
    }
}

impl std::fmt::Display for GrantRefusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            GrantRefusal::Door { code, detail, .. } | GrantRefusal::Authority { code, detail, .. } => write!(f, "{code}: {detail}"),
            GrantRefusal::Policy { reason, detail, .. } => write!(f, "{reason}: {detail}"),
        }
    }
}

/// An answer written: the receipt the write returned (`POST /gateway/kv`'s shape, its `key` the record's).
pub(crate) struct GrantOutcome {
    pub receipt: serde_json::Value,
}

/// `POST /gateway/grants/{agent}/{request}` — issue or refuse a pending request.
pub(super) async fn gw_grant_decide(
    State(ctx): State<Arc<HttpCtx>>,
    caller: Option<Extension<ResolvedPrincipal>>,
    Path((agent, request)): Path<(String, String)>,
    Json(body): Json<GrantDecisionBody>,
) -> axum::response::Response {
    let caller = caller.map(|Extension(c)| c);
    let (decision_word, ttl, reason): (&'static str, _, _) = match body.decision.as_str() {
        "issue" => ("issue", body.ttl_secs, None),
        "refuse" => ("refuse", None, body.reason.clone()),
        other => return refused(StatusCode::BAD_REQUEST, "bad_request", format!("decision must be \"issue\" or \"refuse\", not {other:?}")),
    };
    let actor = match decision_actor(&ctx.agent_ctx, caller.as_ref(), &agent, &request, decision_word, ttl, reason.as_deref(), body.signed.as_ref(), body.shown.as_ref()).await {
        Ok(a) => a,
        Err(refusal) => return *refusal,
    };
    let decision = if decision_word == "issue" { GrantDecision::Issue { ttl_secs: ttl } } else { GrantDecision::Refuse { reason } };
    match decide_grant(&ctx.agent_ctx, Some(&actor.caller), Some(&actor.relayed), actor.named.as_ref(), &agent, &request, decision).await {
        Ok(outcome) => {
            if actor.unnamed {
                ctx.agent_ctx.unsigned_actions.note_unnamed(decision_word);
            }
            Json(outcome.receipt).into_response()
        }
        Err(refusal) => refusal.into_response(),
    }
}

/// One field of a block, as text for a refusal's detail.
fn shown_field(shown: &crate::agent::grant_decision::Shown, field: &str) -> String {
    match field {
        "tool" => format!("{:?}", shown.tool),
        "resource" => format!("{:?}", shown.resource),
        "arguments_digest" => format!("{:?}", shown.arguments_digest),
        _ => shown.request_expires_at_ms.to_string(),
    }
}

/// Issue or refuse the pending request `grant/{agent}/{request}` as `caller` — the route's whole decision, callable
/// without the route (adopter-surface X3, fourth PR: the `grant` fault class plays the supervisor on a fleet with no
/// gateway port). Issuing and refusing are actions the evaluator decides with the caller as the actor; the grant is
/// signed by this node's identity; the answer and the grant's first checkpoint are written under the request.
///
/// `relayed` is the decision `caller` signed and the bearer that carried it (identity-and-lifecycle I3), kept on the
/// records. One decision per request at a time on this node ([`DecisionClaim`]).
///
/// **The record is checked against itself, and against what the decision names** (identity-and-lifecycle I7-S). For
/// every decision: the record's `request` and `agent` are the path's, and its resource is
/// `tool:{tool}@{node}` — else `409 unreadable_request`, naming the field. Then `named`, what the decider saw (the
/// signed block), is compared field by field with the record — the digest byte for byte,
/// never recomputed — and a difference is `409 decision_names_another_request`, naming the field, counted; a block
/// whose `request_expires_at_ms` has passed is `410 expired`, from the signed value. The route refuses a decision
/// naming nothing before this, unless the gateway accepts one (D2); the `grant` fault class passes `None`.
///
/// A refusal on authority grounds before the preflight is recorded, counted and logged ([`record_refusal`], #911),
/// with the bearer as its subject: the relay of a signed decision (`relayed`), else `caller`.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn decide_grant(
    ctx: &Arc<TaskCtx>,
    caller: Option<&ResolvedPrincipal>,
    relayed: Option<&Relayed>,
    named: Option<&crate::agent::grant_decision::Shown>,
    agent: &str,
    request: &str,
    decision: GrantDecision,
) -> Result<GrantOutcome, GrantRefusal> {
    let word = match decision {
        GrantDecision::Issue { .. } => "issue",
        GrantDecision::Refuse { .. } => "refuse",
    };
    let answered = decide_grant_checked(ctx, caller, relayed, named, agent, request, decision).await;
    if let Err(refusal) = &answered {
        let subject = presenter(caller, relayed);
        record_refusal(ctx, &subject, word, agent, request, refusal, relayed.map(Relayed::evidence)).await;
    }
    answered
}

/// Who presented a decision at this node: the relay of a signed one, else the caller (#911).
fn presenter(caller: Option<&ResolvedPrincipal>, relayed: Option<&Relayed>) -> String {
    match relayed {
        Some(r) => r.relay.clone(),
        None => caller.map(|c| c.principal.clone()).unwrap_or_else(|| gateway_caller::PRINCIPAL_ANONYMOUS.to_string()),
    }
}

/// [`decide_grant`]'s decision, without the record of a refusal before the preflight.
#[allow(clippy::too_many_arguments)]
async fn decide_grant_checked(
    ctx: &Arc<TaskCtx>,
    caller: Option<&ResolvedPrincipal>,
    relayed: Option<&Relayed>,
    named: Option<&crate::agent::grant_decision::Shown>,
    agent: &str,
    request: &str,
    decision: GrantDecision,
) -> Result<GrantOutcome, GrantRefusal> {
    let issuer = caller.map(|c| c.principal.clone()).unwrap_or_else(|| gateway_caller::PRINCIPAL_ANONYMOUS.to_string());
    if request.contains('/') || agent.is_empty() || request.is_empty() {
        return Err(GrantRefusal::door(StatusCode::BAD_REQUEST, "bad_request", "the agent is named and the request is one key segment"));
    }
    // Any member can write a request under an id of its own making. What a provider remembers of a grant's end is bounded by how long a
    // grant's key can be (`grant_revocations::GRANT_KEY_AT_MOST`), so no grant gets a longer one.
    if matches!(decision, GrantDecision::Issue { .. }) && (request.len() > REQUEST_ID_AT_MOST || !request.bytes().all(|b| b.is_ascii_graphic())) {
        return Err(GrantRefusal::door(StatusCode::BAD_REQUEST, "malformed_request_id", format!("a request's id is at most {REQUEST_ID_AT_MOST} bytes of printable ASCII, and this library makes no other: no grant is issued on this one")));
    }
    // A grant is issued for an agent on this node, or on a fleet member this node knows the identity key of (adopter-
    // surface X3, second PR): the grant and its checkpoint travel to the agent's node in the KV, where its authority is
    // fed them, and that node's entitlement table decides whether this node may issue (`entitle_grants_from_fleet`).
    // A principal that is no member's is refused by name.
    // Identity-and-lifecycle I1: the path names the holder — a node principal as written, a client principal as itself
    // (the record's `agent`, as the SDKs send it) or as its hex key segment.
    let Some((segment, holder_principal)) = super::gateway_authority::grant_holder_from_path(agent) else {
        return Err(GrantRefusal::door(StatusCode::BAD_REQUEST, "bad_request", format!("{agent} is neither a node principal, a client principal nor a client principal's hex segment")));
    };
    // A consent principal never holds a grant (identity-and-lifecycle I7, *not built*; #810's review): its key decides
    // and is never fed as a possession key, so a grant issued to it could never be presented. Refused by name, before
    // the request is read — reaching here takes a request record a member wrote under a `consent:` holder.
    if crate::agent::grant_decision::is_consent_principal(&holder_principal) {
        return Err(GrantRefusal::authority(StatusCode::CONFLICT, "consent_holder", format!("{holder_principal} is a consent principal: it decides grants and never holds one, since a consent key proves no possession"), super::action_evaluator::Verdict::Deny));
    }
    let is_client = !holder_principal.starts_with("node:");
    if is_client {
        // A client holder must be able to prove possession: its certificate is on record here.
        if crate::agent::client_cert::current_mark(ctx, &holder_principal).is_none() {
            return Err(not_a_member(ctx, format!("{holder_principal} has no client certificate on record here; a grant held by a client is issued only to a principal whose current key this node knows")));
        }
    } else if holder_principal != gateway_caller::node_principal(&ctx.node_id) && !is_member_agent(ctx, &holder_principal) {
        return Err(not_a_member(ctx, format!("{agent} is neither this node's agent nor a fleet member whose identity key this node holds; a grant is issued for an agent on a member node")));
    }
    let key = format!("grant/{segment}/{request}");
    // Before the answer is read, held until it is written (#754's review, finding 1).
    let _claim = DecisionClaim::take(ctx, &key)?;
    let Some(bytes) = mycelium_core::ops::kv_get(ctx, &key) else {
        return Err(GrantRefusal::door(StatusCode::NOT_FOUND, "unknown_request", format!("no grant request at {key}")));
    };
    let rec: serde_json::Value = match serde_json::from_slice(&bytes) {
        Ok(v) => v,
        Err(e) => return Err(GrantRefusal::authority(StatusCode::CONFLICT, "unreadable_request", format!("{key}: {e}"), super::action_evaluator::Verdict::Indeterminate)),
    };
    let now = ctx.hlc.moment();
    let now_ms = now.ended_ms;
    let (Some(tool), Some(digest), Some(resource)) = (rec["tool"].as_str(), rec["arguments_digest"].as_str(), rec["resource"].as_str()) else {
        return Err(GrantRefusal::authority(StatusCode::CONFLICT, "unreadable_request", format!("{key} lacks tool, arguments_digest or resource"), super::action_evaluator::Verdict::Indeterminate));
    };
    // The record against itself (I7-S; the owner-signed rule's check of a body against its path), for every decision.
    let disagrees = |field: &str, why: String| Err(GrantRefusal::authority(StatusCode::CONFLICT, "unreadable_request", format!("{key}: the record's {field} {why}"), super::action_evaluator::Verdict::Indeterminate));
    if rec["request"].as_str() != Some(request) {
        return disagrees("request", format!("is {}, not the path's {request}", rec["request"]));
    }
    if rec["agent"].as_str() != Some(holder_principal.as_str()) {
        return disagrees("agent", format!("is {}, not the path's {holder_principal}", rec["agent"]));
    }
    let Some(node) = rec["node"].as_str() else {
        return disagrees("node", "is absent: the resource cannot be checked against it".into());
    };
    if resource != format!("tool:{tool}@{node}") {
        return disagrees("resource", format!("{resource} is not tool:{tool}@{node}"));
    }
    // What the decider saw, against the record (I7-S): a member who rewrote the record after it was read moves no
    // decision onto it. Compared before the answer is read, so a rewritten answered request names the rewrite; the
    // block's expiry after it.
    if let Some(named) = named {
        let held = crate::agent::grant_decision::Shown::new(tool, resource, digest, rec["expires_at_ms"].as_u64().unwrap_or(0));
        if let Some(field) = named.differs_from(&held) {
            ctx.unsigned_actions.note_naming_another(field);
            return Err(GrantRefusal::authority(StatusCode::CONFLICT, "decision_names_another_request", format!("the decision names {field} {}; this node's record {key} names {} — the record was rewritten after the decider read it, or the decision is for another request", shown_field(named, field), shown_field(&held, field)), super::action_evaluator::Verdict::Indeterminate).on_resource(resource));
        }
    }
    // An answer already written is said as such, before any expiry: an honest re-send after the window is told it
    // was answered, never that the agent refused the call (#820's review, M1).
    // This node's own record first (I7-S, PR 2): a request it answered stays answered whatever the KV now holds — read
    // with the signature fresh at this instant.
    fresh_under_claim(ctx, relayed, now).map_err(|r| r.on_resource(resource))?;
    let on_record = mycelium_core::ops::kv_get(ctx, &format!("{key}/issued")).is_some() || grant_refusals::at(ctx, &key).is_some();
    if let Some(answer) = ctx.grant_decisions_spent.held(&key, now_ms)
        && !on_record
    {
        let code = if answer == crate::agent::grant_spent::Answer::Revoked { "already_revoked" } else { "already_answered" };
        return Err(answered_off_record(ctx, &key, answer, code).on_resource(resource));
    }
    // `Indeterminate` (#1078's review, L2): what refuses it is the existence of `…/issued`, bytes any member can write, or a refusal
    // that any member can sign in its own name; this node's own record of its answer (above) is `Deny`.
    if on_record {
        return Err(GrantRefusal::authority(StatusCode::CONFLICT, "already_answered", format!("{key} was already issued or refused"), super::action_evaluator::Verdict::Indeterminate).on_resource(resource));
    }
    if let Some(named) = named
        && named.request_expires_at_ms <= now_ms
    {
        // `Deny`: the expiry is the decision's own statement — the decider's signed block.
        return Err(GrantRefusal::authority(StatusCode::GONE, "expired", format!("{key} expired at {} by the decision's own block; the agent has refused the call", named.request_expires_at_ms), super::action_evaluator::Verdict::Deny).on_resource(resource));
    }
    if rec["expires_at_ms"].as_u64().is_none_or(|e| e <= now_ms) {
        // `Indeterminate` (#1078's review, L2): the expiry is the request record's, which is unsigned.
        return Err(GrantRefusal::authority(StatusCode::GONE, "expired", format!("{key} expired; the agent has refused the call"), super::action_evaluator::Verdict::Indeterminate).on_resource(resource));
    }
    let request_expires_ms = rec["expires_at_ms"].as_u64().unwrap_or(0);
    if matches!(decision, GrantDecision::Issue { .. }) {
        // A record whose arguments are shown and hash to no RFC 8785 digest it names — a request recorded under the
        // pre-I3 form, refused at use since identity-and-lifecycle §9 O5 (`deprecations.md` §241), or arguments
        // rewritten under the digest — is not issued: its grant could only be refused where it is presented. `dev`
        // refuses to show such a record for the same reason, by the same name. Arguments the record withholds or cuts
        // (a summary naming `withheld`) cannot be checked here and are issued as before; the grant binds the digest.
        // Counted (`/stats` `grant_issues_arguments_unverified`), as the owner-signed rule counts a record read as absent.
        let shown = &rec["arguments"];
        if !shown.is_null()
            && shown.get("withheld").is_none()
            && !crate::agent::client_sig::holds_unsafe_integer(shown)
            && !super::gateway_authority::recorded_digest_matches(&rec["arguments_digest"], shown)
        {
            ctx.unsigned_actions.note_issue_arguments_unverified();
            return Err(GrantRefusal::authority(StatusCode::CONFLICT, "arguments_unverified", format!("{key}: the arguments it records hash to no RFC 8785 digest it names (a request recorded under the pre-I3 digest is refused since identity-and-lifecycle §9 O5); ask again for a new request"), super::action_evaluator::Verdict::Indeterminate).on_resource(resource));
        }
        fence(ctx, relayed, &key).map_err(|r| r.on_resource(resource))?;
    }

    // Issuing — and refusing, which stops an agent's work just as surely — is an action: the evaluator decides with
    // the issuer as the actor (`grant.issue` / `grant.refuse` on the request's resource). The arguments the policy
    // may need are the request's own facts.
    let operation = match &decision {
        GrantDecision::Issue { .. } => "grant.issue",
        GrantDecision::Refuse { .. } => "grant.refuse",
    };
    // The evaluator sees the holder's principal, a client's as a node's (#743's review, item 8), never its key segment.
    let arguments = json!({ "tool": tool, "agent": holder_principal, "arguments_digest": digest, "request": request });
    let preflight = ae_preflight_grant_decision(ctx, caller, operation, resource, &arguments, Relayed::verified(relayed)).await;
    let policy_revision: Option<String> = match &preflight {
        Preflight::Refuse(r) => {
            return Err(GrantRefusal::Policy { reason: r.reason(), detail: r.to_string(), data: r.error_data() });
        }
        Preflight::Proceed { evidence, .. } => Some(evidence.policy_revision.clone()),
        // No evaluator: nothing decides who may grant or refuse, so no one may — a grant is authority, and authority
        // that no policy established is not granted by holding a scope.
        Preflight::Inert => {
            return Err(GrantRefusal::door(StatusCode::FORBIDDEN, "no_evaluator", "no action evaluator is attached: nothing can decide who may grant, so no answer is written"));
        }
    };
    // An earlier answer of the other kind, whose write was not established, is gone from this node's disk before this one
    // is written: the two would otherwise both come back at a restart.
    let other = if matches!(decision, GrantDecision::Issue { .. }) { "refused" } else { "issued" };
    if let Err(e) = taken_back(ctx, &format!("{key}/{other}")).await {
        ae_record_execution(ctx, &preflight, super::action_evaluator::Execution::None).await;
        return Err(GrantRefusal::door(StatusCode::SERVICE_UNAVAILABLE, "not_durable", format!("an earlier answer to {key} was not established on this node's disk and could not be taken back there, so this one is not written — the request is still pending; retry once the WAL writer is repaired: {e}")));
    }
    match decision {
        GrantDecision::Refuse { reason } => {
            // Who relayed it, and the decision as its decider signed it, are on this node's evidence record.
            let signed = grant_refusals::Refusal::signed(ctx, &key, &issuer, reason.unwrap_or_default(), now.wall_ms).and_then(|r| serde_json::to_vec(&r).ok());
            let Some(record) = signed else {
                ae_record_execution(ctx, &preflight, super::action_evaluator::Execution::None).await;
                return Err(GrantRefusal::door(StatusCode::FORBIDDEN, "no_identity", "refusing a grant needs this node's identity ([tls]) to sign the answer: nothing is written"));
            };
            // On this node's own record before the KV's (I7-S, PR 2): an answer a member can tombstone is not the only
            // memory of it.
            let spent = &ctx.grant_decisions_spent;
            if let Err(e) = spent.record(&key, crate::agent::grant_spent::Answer::Refused, held_until(ctx, relayed, &[request_expires_ms]), now).await {
                ae_record_execution(ctx, &preflight, super::action_evaluator::Execution::None).await;
                return Err(GrantRefusal::door(StatusCode::SERVICE_UNAVAILABLE, "not_durable", format!("the refusal was not recorded in this node's decision journal, so no answer is written — the request is still pending; retry once the journal is repaired: {e}")));
            }
            // On disk or `503 not_durable` (#713's review, round 2): a `200` carrying `local_durability: failed` is the
            // shape the revoke lost; an answer that is not on disk is not an answer the agent can be held to.
            let written = write_record_durable(ctx, format!("{key}/refused"), record).await;
            ae_record_execution(ctx, &preflight, execution_of(&written)).await;
            // Counted only once it stands (#713's review, round 4): a refusal the disk did not take is no refusal, and
            // the pending set it would have left is unchanged — the revoke arm's shape.
            match written {
                Ok(receipt) => {
                    #[cfg(feature = "metrics")]
                    metrics::counter!("mycelium_grants_refused_total").increment(1);
                    set_pending_gauge(ctx, now_ms);
                    Ok(GrantOutcome { receipt })
                }
                // Sent, and written over: it is this node's answer all the same, and nothing of it is taken back.
                Err(e) if is_superseded(&e) => {
                    set_pending_gauge(ctx, now_ms);
                    Err(GrantRefusal::door(not_written(&e).0, not_written(&e).1, format!("the refusal is signed and was sent, and another member keeps writing over its record: whoever read it in time goes by it, and this node answers so. To whom the other record came first the request reads as open until it expires: {}", why(&e))))
                }
                Err(e) => {
                    spent.withdraw(&key, crate::agent::grant_spent::Answer::Refused, now.wall_ms, write_absent(&e)).await;
                    if !write_absent(&e) {
                        take_back(ctx, format!("{key}/refused"));
                    }
                    Err(GrantRefusal::door(not_written(&e).0, not_written(&e).1, unanswered("refusal", &e)))
                }
            }
        }
        GrantDecision::Issue { ttl_secs } => {
            // Nor where something stands at the revocation key: every door would refuse the grant.
            if grant_revocations::is_barred(ctx, &key) {
                // This node's own, which it does not remember answering with: its own word, and nobody else's doing.
                if grant_revocations::revocation_of(ctx, &key, &ctx.node_id).is_some() {
                    ae_record_execution(ctx, &preflight, super::action_evaluator::Execution::None).await;
                    return Err(GrantRefusal::door(StatusCode::CONFLICT, "already_revoked", format!("{key} was revoked by this node: its signed revocation stands at {}", grant_revocations::revocation_key(&key))));
                }
                ctx.grant_decision_refusals.note("revocation_key_taken");
                ae_record_execution(ctx, &preflight, super::action_evaluator::Execution::None).await;
                return Err(GrantRefusal::door(StatusCode::CONFLICT, "revocation_key_taken", format!("{}: {}, so no door would admit a call under it. Have the agent ask again", grant_revocations::revocation_key(&key), super::gateway_authority::GRANT_BARRED)));
            }
            // Never below a checkpoint already written (#754's review, finding 1): a later one — a revocation's —
            // stands. Checked before the first checkpoint is offered or written (#756's review, L5), so a refused issue
            // has run nothing: its execution is `None` (M1). Under the claim, and with revocation only at this node
            // after the grant is read, an issue reaching here finds none or its own earlier attempt's; this refuses the
            // impossible case rather than lowering it.
            if checkpoint_seq_held(ctx, &key, request).is_some_and(|held| held > 1) {
                ae_record_execution(ctx, &preflight, super::action_evaluator::Execution::None).await;
                return Err(GrantRefusal::door(StatusCode::CONFLICT, "already_revoked", format!("{key} carries a later checkpoint than an issue writes")));
            }
            // Every return after the permit records an execution (#756's review, L1): `None` where nothing ran.
            let Some(tls) = ctx.tls.get() else {
                ae_record_execution(ctx, &preflight, super::action_evaluator::Execution::None).await;
                return Err(GrantRefusal::door(StatusCode::FORBIDDEN, "no_identity", "issuing a grant needs this node's identity ([tls]) to sign it"));
            };
            let ttl_ms = ttl_secs.unwrap_or(300).min(crate::mandate::grant::GRANT_TTL_CAP_SECS) * 1_000;
            let node_principal = gateway_caller::node_principal(&ctx.node_id);
            let (Some(holder), Some(established_by), Some(term)) = (PrincipalId::new(&holder_principal), PrincipalId::new(&node_principal), TermId::new(request)) else {
                ae_record_execution(ctx, &preflight, super::action_evaluator::Execution::None).await;
                return Err(GrantRefusal::door(StatusCode::CONFLICT, "unreadable_request", "the agent principal or request id is not a valid identifier"));
            };
            let mandate = Mandate {
                holder,
                established_by,
                purpose: match relayed {
                    // A decider that carried its own decision has no relay to name.
                    Some(r) if r.relay != issuer => format!("grant issued by {issuer} (signed, relayed by {}) for request {request}", r.relay),
                    _ => format!("grant issued by {issuer} for request {request}"),
                },
                scope: format!("{GRANT_SCOPE_PREFIX}{request}"),
                // The resource this decision evaluated is signed beside the binding: the revocation evaluates the same
                // one, with no request record or live provider to read (#743's review, item 1).
                operations: Mandate::grant_operations_on(format!("tools/call:tool:{tool}"), digest, policy_revision.as_deref(), resource),
                epoch: 1,
                term,
                valid_from_ms: now.wall_ms,
                valid_until_ms: now.wall_ms + ttl_ms,
            };
            let key_of_node = sig::SecretKey::ed25519(&tls.signing_key());
            let grant = SignedMandateGrant::sign(mandate, &key_of_node, tls.fleet()).map_err(cannot_sign)?;
            // A grant's revocation standing must be *known* for it to be established: the issuing node is the grant's
            // authority, so it publishes the first checkpoint for the grant's scope (nothing revoked) — offered to its
            // own execution authority here, and written beside the grant for another node's authority to feed from
            // (carrying it there is the second PR's). A revocation is the next checkpoint naming the term.
            let checkpoint = crate::mandate::authority::RevocationCheckpoint {
                authority: grant.mandate.established_by.clone(),
                scope: grant.mandate.scope.clone(),
                seq: 1,
                issued_at_ms: now.wall_ms,
                revoked: std::collections::BTreeSet::new(),
            };
            let signed_checkpoint = crate::mandate::authority::SignedRevocationCheckpoint::sign(checkpoint, &key_of_node, tls.fleet()).map_err(cannot_sign)?;
            // On this node's own record before anything is offered or written (I7-S, PR 2), held while the grant
            // stands too: a re-issue under it would lower a revocation's checkpoint.
            let spent = &ctx.grant_decisions_spent;
            let issued = crate::agent::grant_spent::Answer::Issued;
            if let Err(e) = spent.record_issue(&key, &grant, held_until(ctx, relayed, &[request_expires_ms, grant.mandate.valid_until_ms]), now).await {
                ae_record_execution(ctx, &preflight, super::action_evaluator::Execution::None).await;
                return Err(GrantRefusal::door(StatusCode::SERVICE_UNAVAILABLE, "not_durable", format!("the issue was not recorded in this node's decision journal, so no grant is issued: {e}")));
            }
            if let Some(authority) = ctx.execution_authority.get() {
                let _ = authority.offer_checkpoint(&signed_checkpoint, now, Some(tls.fleet()), &gateway_member_keys(ctx));
            }
            // The checkpoint is on disk before the grant is: a grant whose first checkpoint a restart cannot find is
            // not established at a verifier (external review 2026-10-31, R3 — the sibling of the use marker).
            match serde_json::to_vec(&signed_checkpoint) {
                Ok(cp) => {
                    if let Err(e) = write_record_durable(ctx, format!("{key}/checkpoint"), cp).await {
                        // The grant itself was not written or sent, whatever became of its checkpoint: a restart is not to remember one.
                        spent.withdraw(&key, issued, now.wall_ms, write_absent(&e) || is_superseded(&e)).await;
                        ae_record_execution(ctx, &preflight, super::action_evaluator::Execution::Failed).await;
                        return Err(GrantRefusal::door(not_written(&e).0, not_written(&e).1, format!("the grant's checkpoint was not recorded durably, so no grant is issued: {}", why(&e))));
                    }
                }
                Err(e) => {
                    // Nothing written yet (the checkpoint was only offered in memory, as a grant never issued names).
                    spent.withdraw(&key, issued, now.wall_ms, true).await;
                    ae_record_execution(ctx, &preflight, super::action_evaluator::Execution::None).await;
                    return Err(GrantRefusal::door(StatusCode::INTERNAL_SERVER_ERROR, "serialise", e.to_string()));
                }
            }
            let bytes = match serde_json::to_vec(&grant) {
                Ok(b) => b,
                Err(e) => {
                    // The checkpoint is on disk already, the grant is not: a partial write — no grant was written.
                    spent.withdraw(&key, issued, now.wall_ms, true).await;
                    ae_record_execution(ctx, &preflight, super::action_evaluator::Execution::Failed).await;
                    return Err(GrantRefusal::door(StatusCode::INTERNAL_SERVER_ERROR, "serialise", e.to_string()));
                }
            };
            // On disk or `503 not_durable` (#713's review, round 2), by the path the checkpoint above took — the
            // checkpoint guards this write: a writer that refuses appends refuses it first, and no grant is issued.
            #[cfg(all(test, feature = "compliance"))]
            test_hold_issue(&ctx.node_id).await;
            let written = write_record_durable(ctx, format!("{key}/issued"), bytes).await;
            // The execution record says what the write did (#673's review, finding 8).
            ae_record_execution(ctx, &preflight, execution_of(&written)).await;
            // Counted only once it stands (#713's review, round 4): no grant stands after a refused write, so none is
            // counted issued and the pending set is unchanged — the revoke arm's shape.
            match written {
                Ok(receipt) => {
                    #[cfg(feature = "metrics")]
                    metrics::counter!("mycelium_grants_issued_total").increment(1);
                    set_pending_gauge(ctx, now_ms);
                    Ok(GrantOutcome { receipt })
                }
                // Each try sent the signed grant, and its holder may have it: taken back from memory, it could be neither revoked nor
                // issued again. So it stays this node's answer, with the grant, and the revoke route goes by that.
                Err(e) if is_superseded(&e) => {
                    set_pending_gauge(ctx, now_ms);
                    Err(GrantRefusal::door(not_written(&e).0, not_written(&e).1, format!("the grant is signed and was sent, and another member keeps writing over its record: its holder may have it, and it may be in force until {}. It is this node's answer to the request, which is not issued again. If the grant is not to stand, revoke it here; if the holder did not get it, have it ask again: {}", grant.mandate.valid_until_ms, why(&e))))
                }
                Err(e) => {
                    spent.withdraw(&key, issued, now.wall_ms, write_absent(&e)).await;
                    if !write_absent(&e) {
                        take_back(ctx, format!("{key}/issued"));
                    }
                    Err(GrantRefusal::door(not_written(&e).0, not_written(&e).1, unanswered("grant", &e)))
                }
            }
        }
    }
}

/// `GET /gateway/grants/stream` (`grant:read`) — the open requests as they come (adopter-surface X3, third PR). On
/// connect, every request standing now, one `grant_request` event each (a supervisor connecting late sees the
/// backlog); then each new request as its record lands; a `grant_answered` event for each answer to a request this
/// stream reported — issued, refused, revoked, by anyone at any node, since the records gossip; an issue followed by
/// a revocation is two — and a `grant_expired` event once for one that lapses unanswered. Woken by writes under
/// `grant/` and by the soonest reported expiry; a request already reported is reported once. The stream's task ends
/// when the client goes or the node shuts down, a send to a client that has stopped reading included.
pub(super) async fn gw_grants_stream(State(ctx): State<Arc<HttpCtx>>) -> axum::response::Response {
    let (out, _task) = grants_stream(Arc::clone(&ctx.agent_ctx), ctx.shutdown_rx.clone(), 256);
    Sse::new(tokio_stream::StreamExt::map(tokio_stream::wrappers::ReceiverStream::new(out), Ok::<_, std::convert::Infallible>)).keep_alive(KeepAlive::default()).into_response()
}

/// The task behind [`gw_grants_stream`], over a channel of `capacity`: it ends when the client goes or the node shuts
/// down, a send to a client that has stopped reading included (raced against shutdown, as #969's
/// `watch_capabilities`; before, a full channel held the task past shutdown).
fn grants_stream(
    tc: Arc<TaskCtx>,
    mut shutdown: tokio::sync::watch::Receiver<bool>,
    capacity: usize,
) -> (tokio::sync::mpsc::Receiver<Event>, tokio::task::JoinHandle<()>) {
    use crate::agent::capability_ops::{await_shutdown, send_unless_shutdown};
    use std::collections::HashSet;
    let mut rx = mycelium_core::kv_handle::KvHandle::from_core(Arc::clone(&tc.core)).subscribe_prefix("grant/");
    let (tx, out) = tokio::sync::mpsc::channel::<Event>(capacity);
    let task = tokio::spawn(async move {
        // The requests this stream reported and not yet seen answered or expired, by key, with their expiry; the
        // answers already sent.
        let (mut reported, mut answered): (std::collections::HashMap<String, u64>, HashSet<String>) = (Default::default(), HashSet::new());
        loop {
            let now_ms = tc.hlc.decision_now_ms();
            for rec in pending(&tc, now_ms) {
                let key = rec["key"].as_str().unwrap_or_default().to_string();
                let expires = rec["expires_at_ms"].as_u64().unwrap_or(u64::MAX);
                if !reported.contains_key(&key) && !answered.iter().any(|a| a.starts_with(&format!("{key}/"))) {
                    reported.insert(key, expires);
                    if !send_unless_shutdown(&tx, Event::default().event("grant_request").data(rec.to_string()), &mut shutdown).await {
                        return;
                    }
                }
            }
            // A request this stream reported that expired unanswered: said once (#679's review, finding 6).
            let expired: Vec<String> = reported.iter().filter(|(_, e)| **e <= now_ms).map(|(k, _)| k.clone()).collect();
            for key in expired {
                let answered_already = answered.iter().any(|a| a.starts_with(&format!("{key}/")));
                reported.remove(&key);
                if !answered_already {
                    let data = json!({ "key": key, "request": key.rsplit('/').next().unwrap_or_default(), "outcome": "expired", "at_ms": now_ms });
                    if !send_unless_shutdown(&tx, Event::default().event("grant_expired").data(data.to_string()), &mut shutdown).await {
                        return;
                    }
                }
            }
            // An answer to a request this stream reported, as the node that gave it signed it.
            for (k, _) in crate::store::scan_kv_prefix(&tc.kv_state, "grant/") {
                let Some((base, record)) = k.rsplit_once('/').filter(|(_, o)| matches!(*o, "issued" | "refused" | "checkpoint" | "revoked")) else { continue };
                // An answer of a request this stream reported — or one it reported and has since seen answered (an
                // issue followed by a revocation is two answers, each once).
                let known = reported.contains_key(base) || answered.iter().any(|a| a.starts_with(&format!("{base}/")));
                // A revocation stands at two keys, and is one answer.
                let answer = if record == "checkpoint" { format!("{base}/revoked") } else { k.to_string() };
                if !known || answered.contains(&answer) {
                    continue;
                }
                let request = base.rsplit('/').next().unwrap_or_default();
                let (outcome, issuer, reason, at_ms, node) = match record {
                    "refused" => {
                        let Some(r) = grant_refusals::at(&tc, base) else { continue };
                        ("refused", Some(r.issuer), json!(r.reason), Some(r.at_ms), r.node)
                    }
                    "issued" => {
                        let Some((grant, node)) = issued_at(&tc, base) else { continue };
                        ("issued", purpose_issuer(&grant.mandate.purpose).map(str::to_string), serde_json::Value::Null, Some(grant.mandate.valid_from_ms), node.to_string())
                    }
                    _ => {
                        let Some((node, revoked)) = issued_at(&tc, base).and_then(|(_, issuer)| grant_revocations::revocation_of(&tc, base, &issuer).map(|r| (issuer, r))) else { continue };
                        // Who asked for it and why is on the issuing node's evidence record.
                        ("revoked", None, serde_json::Value::Null, Some(revoked.issued_at_ms), node.to_string())
                    }
                };
                answered.insert(answer);
                if outcome != "revoked" {
                    reported.remove(base);
                }
                let data = json!({ "key": base, "request": request, "outcome": outcome, "issuer": issuer, "node": node, "reason": reason, "at_ms": at_ms });
                if !send_unless_shutdown(&tx, Event::default().event("grant_answered").data(data.to_string()), &mut shutdown).await {
                    return;
                }
            }
            // A write under `grant/` wakes the scan; the client going ends the task at once, not at the next write
            // (#679's review, finding 7); the expiry of a reported request is checked on a timer, since nothing writes
            // when a request merely lapses.
            let soonest = reported.values().copied().min().map(|e| e.saturating_sub(now_ms).max(50)).unwrap_or(60_000);
            tokio::select! { biased;
                _ = await_shutdown(&mut shutdown) => return,
                changed = rx.changed() => { if changed.is_err() { return; } }
                _ = tx.closed() => return,
                _ = mycelium_core::sim_seam::sleep_ms("grants/stream-expiry", soonest) => {}
            }
        }
    });
    (out, task)
}

/// The node providing `tool`, as `/mcp` resolves it — the one function, so a grant names the provider the call will be
/// sent to, a provider whose caller-context marker this gateway does not hold passed over at both (#802).
fn tool_provider(ctx: &TaskCtx, tool: &str) -> gateway_caller::Chosen {
    super::mcp_bridge::tool_provider(ctx, tool, gateway_caller::PassedOverDoor::GrantRequest)
}

/// The most requests one client principal may have standing unanswered at once: past it the door refuses by name
/// (`429 too_many_pending`) rather than write another fsynced record and wake every supervisor's stream (#743's
/// review, item 5). A request for the same tool and arguments is the standing one, answered again, not counted twice.
/// **A soft bound:** the scan and the write are not one step, so requests racing at one gateway — or arriving at two,
/// whose records meet only by gossip — can each pass it, and a duplicate can be written beside the standing one. It
/// bounds a client that waits for its answers, not one that sends in parallel; the gateway's rate limits are the
/// hard bound.
pub(crate) const MAX_PENDING_GRANT_REQUESTS_PER_CLIENT: usize = 16;

#[derive(serde::Deserialize)]
pub(super) struct GrantRequestBody {
    /// The tool the grant is for.
    tool: String,
    /// The call's arguments; the grant binds their digest.
    #[serde(default)]
    arguments: serde_json::Value,
    /// The arguments' data class, in the operator's vocabulary. A classified argument set is **withheld** from the
    /// gossiped record (a client has no agent policy listing renderable classes); the grant binds the digest either way.
    #[serde(default)]
    arguments_class: Option<String>,
    /// How long the request stands unanswered; default 60 s, at most 600 s.
    #[serde(default)]
    window_secs: Option<u64>,
}

/// `POST /gateway/grants/request` (`mcp:invoke`) — a **client principal asks for a grant** (identity-and-lifecycle
/// I1). The caller — a principal with a client certificate on record here, whose key can prove possession — names a
/// tool and the call's arguments; the gateway resolves the tool's provider and writes the request under
/// `grant/{hex(principal)}/{request}`, in the record shape a node agent's state machine writes
/// ([`grant_request_record`](super::super::state_machine::grant_request_record)), where a supervisor's
/// `GET /gateway/grants/pending` and `POST /gateway/grants/{agent}/{request}` find it. A request standing for the
/// same tool and arguments is answered again (`"reused": true`), as the agent's door waits on its own; past
/// [`MAX_PENDING_GRANT_REQUESTS_PER_CLIENT`] standing requests the door refuses. The request is sealed into the audit
/// chain where the build keeps one (`compliance`). Answers the request id and key; `GET
/// /gateway/grants/request/{request}` reads the answer. The request id names this node, so two gateways serving one
/// client never write one key.
pub(super) async fn gw_grant_request(
    State(ctx): State<Arc<HttpCtx>>,
    caller: Option<Extension<ResolvedPrincipal>>,
    Json(body): Json<GrantRequestBody>,
) -> axum::response::Response {
    let tc = &ctx.agent_ctx;
    let Some(principal) = caller.map(|Extension(c)| c.principal().to_string()) else {
        return refused(StatusCode::UNAUTHORIZED, "no_principal", "a grant is requested by an authenticated principal");
    };
    if principal.starts_with("node:") || crate::agent::client_cert::current_mark(tc, &principal).is_none() {
        return refused(StatusCode::CONFLICT, "not_a_client_holder", format!("{principal} has no client certificate on record here: a grant held by a client needs a key that proves possession (mycelium tls issue --client, then POST /gateway/identity/client-cert)"));
    }
    if body.tool.is_empty() || body.tool.contains('/') {
        return refused(StatusCode::BAD_REQUEST, "bad_request", "tool is one key segment");
    }
    // A decision on the request names the tool twice; bounded, so the decision routes' body limit never refuses one.
    // The one bound the agent's own request makes too (#1089).
    if let Some(detail) = grant_tool_name_too_long(&body.tool) {
        return refused(StatusCode::BAD_REQUEST, "tool_name_too_long", detail);
    }
    // Identity-and-lifecycle I3 (§9 O1): the digest a grant binds is RFC 8785, which cannot bind an integer past
    // ±(2^53 − 1) exactly; such arguments are refused here, before a grant is asked for.
    if crate::agent::client_sig::holds_unsafe_integer(&body.arguments) {
        return refused(StatusCode::BAD_REQUEST, "unsafe_integer", "the arguments hold an integer outside +-(2^53 - 1), which a grant cannot bind exactly: send it as a string");
    }
    let now = tc.hlc.moment();
    let now_ms = now.ended_ms;
    let segment = super::gateway_authority::grant_holder_segment(&principal);
    let prefix = format!("grant/{segment}/");
    let digest = super::action_evaluator::hex32(&super::gateway_authority::arguments_digest(&body.arguments));
    // The caller's standing requests: unanswered and unexpired. One for the same tool and digest is the answer.
    let entries = crate::store::scan_kv_prefix(&tc.kv_state, &prefix);
    let answered: std::collections::HashSet<&str> = entries.iter().filter_map(|(k, _)| k.strip_suffix("/issued")).collect();
    let standing: Vec<serde_json::Value> = entries
        .iter()
        .filter(|(k, _)| k.strip_prefix(prefix.as_str()).is_some_and(|rest| !rest.contains('/')) && !answered.contains(k.as_ref()))
        .filter_map(|(k, v)| serde_json::from_slice::<serde_json::Value>(v).ok().map(|mut r| { r["key"] = json!(k.as_ref()); r }))
        .filter(|r| r["expires_at_ms"].as_u64().is_some_and(|e| e > now_ms) && !grant_refusals::stands(tc, r["key"].as_str().unwrap_or_default(), now_ms))
        .collect();
    // The RFC 8785 digest only: a request asked before identity-and-lifecycle I3 recorded the legacy form and was the
    // same request for I3's window (`deprecations.md` §93); since §9 O5 it is not (§241). The answer names the digest
    // the grant will bind.
    if let Some(r) = standing.iter().find(|r| r["tool"] == body.tool.as_str() && super::gateway_authority::recorded_digest_matches(&r["arguments_digest"], &body.arguments)) {
        return Json(json!({ "ok": true, "reused": true, "request": r["request"], "key": r["key"], "resource": r["resource"], "arguments_digest": r["arguments_digest"], "expires_at_ms": r["expires_at_ms"] })).into_response();
    }
    if standing.len() >= MAX_PENDING_GRANT_REQUESTS_PER_CLIENT {
        return refused(StatusCode::TOO_MANY_REQUESTS, "too_many_pending", format!("{principal} has {} grant requests standing unanswered, the most one client may (MAX_PENDING_GRANT_REQUESTS_PER_CLIENT); wait for an answer or an expiry", standing.len()));
    }
    let chosen = tool_provider(tc, &body.tool);
    let Some(provider) = chosen.node.clone() else {
        let mut answer = json!({ "ok": false, "error": "no_provider", "detail": format!("no node provides {}", body.tool) });
        // #802's review, M2: additive — a provider is advertised, its caller-context marker not yet held here.
        if let Some(data) = chosen.not_promised_data() {
            answer["data"] = data;
        }
        return (StatusCode::NOT_FOUND, Json(answer)).into_response();
    };
    let window_ms = body.window_secs.unwrap_or(60).clamp(1, 600) * 1_000;
    // The id names the writer: two gateways serving one client tick their own clocks, and the key does not name them.
    // It ends with this start's tag (#1068, PR 1): an id no earlier process minted, nor had a decision signed for.
    let request = format!("{:016x}-{}-{}", tc.grant_decisions_spent.mint_tick(&tc.hlc), tc.node_id, tc.grant_decisions_spent.start_tag());
    let key = format!("{prefix}{request}");
    let record = super::super::state_machine::grant_request_record(tc, &super::super::state_machine::GrantRequestFacts {
        request: &request,
        agent: &principal,
        node: &provider,
        tool: &body.tool,
        arguments: &body.arguments,
        digest_hex: &digest,
        class: body.arguments_class.as_deref(),
        renderable: &[],
        now_ms: now.wall_ms,
        expires_at_ms: now.wall_ms + window_ms,
    });
    // Remembered before the write (#1068, PR 1), so a decision racing the write's answer finds it; forgotten if the
    // write fails.
    if let Some(shown) = crate::agent::grant_decision::Shown::from_record(&record) {
        tc.grant_decisions_spent.note_minted(&key, shown, now.wall_ms);
    }
    match write_record_durable(tc, key.clone(), record.to_string().into_bytes()).await {
        Ok(_) => {
            super::super::state_machine::count_grant_requested(tc, now_ms);
            audit_request(tc, &principal, &key, &record);
            Json(json!({ "ok": true, "reused": false, "request": request, "key": key, "resource": record["resource"], "arguments_digest": digest, "expires_at_ms": now.wall_ms + window_ms })).into_response()
        }
        Err(e) => {
            tc.grant_decisions_spent.forget_minted(&key);
            refused(not_written(&e).0, not_written(&e).1, format!("the request was not recorded durably: {}", why(&e)))
        }
    }
}

/// A client's grant request, sealed into the audit chain (`Write` on its key, the caller as the principal, the tool,
/// digest and resource as the detail). A seal that fails is warned about; a build without `compliance` keeps no chain.
fn audit_request(ctx: &Arc<TaskCtx>, principal: &str, key: &str, record: &serde_json::Value) {
    #[cfg(feature = "compliance")]
    {
        let detail = json!({ "tool": record["tool"], "resource": record["resource"], "arguments_digest": record["arguments_digest"], "expires_at_ms": record["expires_at_ms"] }).to_string();
        if let Err(e) = super::audit::seal_and_write(ctx, super::audit::AuditAction::Write, principal, key, super::audit::AuditOutcome::Success, Some(detail)) {
            warn!(key, "a client's grant request was recorded but not audited: {e}");
        }
    }
    #[cfg(not(feature = "compliance"))]
    let _ = (ctx, principal, key, record);
}

/// `GET /gateway/grants/request/{request}` (`mcp:invoke`) — the caller's own request and its answer: `pending`,
/// `issued` (with the signed grant, which the caller presents as `_meta.mandate` with its possession proof),
/// `refused` (with the reason), `revoked`, or `expired`. Only the caller's own requests are read.
pub(super) async fn gw_grant_request_status(
    State(ctx): State<Arc<HttpCtx>>,
    caller: Option<Extension<ResolvedPrincipal>>,
    Path(request): Path<String>,
) -> axum::response::Response {
    let tc = &ctx.agent_ctx;
    let Some(principal) = caller.map(|Extension(c)| c.principal().to_string()) else {
        return refused(StatusCode::UNAUTHORIZED, "no_principal", "a grant is read by an authenticated principal");
    };
    if request.is_empty() || request.contains('/') {
        return refused(StatusCode::BAD_REQUEST, "bad_request", "request is one key segment");
    }
    let key = format!("grant/{}/{request}", super::gateway_authority::grant_holder_segment(&principal));
    let read = |suffix: &str| mycelium_core::ops::kv_get(tc, &format!("{key}{suffix}")).and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok());
    let Some(rec) = read("") else {
        return refused(StatusCode::NOT_FOUND, "unknown_request", format!("no grant request of yours at {request}"));
    };
    let now_ms = tc.hlc.decision_now_ms();
    // The grant its issuer signed for this request, or none: another request's, or one its named issuer did not sign, is read as
    // absent and counted (the owner-signed rule). So is a revocation that is not that issuer's.
    let issued = issued_at(tc, &key);
    if issued.is_none() && read("/issued").is_some() {
        super::gateway_authority::IssuedRefused::note(&tc.grant_issued_refused.status);
    }
    // Revoked is what the issuer signed, or what this node remembers revoking. Anything else at the revocation key ends the grant at
    // every door too, and is said as what it is: nobody knows who meant what by it.
    let ours = tc.grant_decisions_spent.held(&key, now_ms) == Some(crate::agent::grant_spent::Answer::Revoked);
    let body = if let Some(c) = issued.as_ref().and_then(|(_, issuer)| grant_revocations::revocation_of(tc, &key, issuer)) {
        json!({ "ok": true, "state": "revoked", "revocation": { "authority": c.authority.as_str(), "checkpoint_seq": c.seq, "at_ms": c.issued_at_ms } })
    } else if ours {
        json!({ "ok": true, "state": "revoked", "revocation": { "authority": gateway_caller::node_principal(&tc.node_id) } })
    } else if issued.is_some() && grant_revocations::is_barred(tc, &key) {
        json!({ "ok": true, "state": "barred", "detail": super::gateway_authority::GRANT_BARRED })
    } else if let Some(r) = grant_refusals::at(tc, &key) {
        // Before the grant, as the waiting agent reads them: where both stand, the denial does.
        json!({ "ok": true, "state": "refused", "refusal": { "request": request, "node": r.node, "issuer": r.issuer, "reason": r.reason, "at_ms": r.at_ms } })
    } else if grant_refusals::remembered(tc, &key, now_ms) {
        // A member removed the record; this node answered, and knows no more than that.
        json!({ "ok": true, "state": "refused", "refusal": { "request": request, "node": tc.node_id.to_string() } })
    } else if let Some((g, _)) = issued {
        json!({ "ok": true, "state": "issued", "grant": g })
    } else if rec["expires_at_ms"].as_u64().is_none_or(|e| e <= now_ms) {
        json!({ "ok": true, "state": "expired", "request": rec })
    } else {
        json!({ "ok": true, "state": "pending", "request": rec })
    };
    Json(body).into_response()
}

/// `GET /gateway/grants/issued/{request}` (`grant:read`) — **what became of the requests with this id**, for a supervisor
/// about to revoke (#1167): one row for each holder that has one, with the grant where this node issued one.
///
/// `state` is what this node can vouch for: a grant and its revocation count under their issuer's signature, or not at all.
/// - `live`: a grant signed by this node, for this request and holder, that has neither ended nor been revoked;
/// - `ended`: such a grant, past its `valid_until_ms`;
/// - `revoked`: such a grant, and this node's revocation of it, in its journal or standing whole;
/// - `barred`: such a grant that no door takes for a new call, because something else stands at its revocation key: a revocation still
///   ends it, and stops the work under way;
/// - `issued_elsewhere`: a grant signed by another member, `issuer`, whose node is the one that can revoke it;
/// - `unreadable`: something at `…/issued` that is none of these;
/// - `refused` (as the node that answered signed it, or as this node remembers), `expired`, `pending`: no grant was issued.
///
/// `grant` is the signed grant; `arguments` is the request record's, unsigned.
pub(super) async fn gw_grants_issued(State(ctx): State<Arc<HttpCtx>>, Path(request): Path<String>) -> axum::response::Response {
    if request.is_empty() || request.contains('/') {
        return refused(StatusCode::BAD_REQUEST, "bad_request", "request is one key segment");
    }
    let tc = &ctx.agent_ctx;
    let now_ms = tc.hlc.decision_now_ms();
    // By key: the record of a request can be gone while its grant stands. And what this node issued, whatever is left of its records.
    let mut bases: std::collections::BTreeSet<String> = crate::store::scan_kv_prefix(&tc.kv_state, "grant/")
        .iter()
        .filter_map(|(k, _)| {
            let mut parts = k.split('/');
            (parts.nth(2) == Some(request.as_str())).then(|| k.split('/').take(3).collect::<Vec<_>>().join("/"))
        })
        .collect();
    bases.extend(tc.grant_decisions_spent.issued_for(&request, now_ms));
    let rows: Vec<serde_json::Value> = bases.iter().filter_map(|key| issued_row(tc, key, now_ms)).collect();
    Json(json!({ "ok": true, "request": request, "grants": rows, "now_ms": now_ms })).into_response()
}

/// One row of [`gw_grants_issued`]; `None` where the key holds neither a request nor an answer.
fn issued_row(ctx: &TaskCtx, key: &str, now_ms: u64) -> Option<serde_json::Value> {
    let read = |suffix: &str| mycelium_core::ops::kv_get(ctx, &format!("{key}{suffix}"));
    let record = read("").and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok());
    let ours = ctx.grant_decisions_spent.issued(key, now_ms);
    if ours.is_none() && read("/issued").is_none() {
        let state = match &record {
            _ if grant_refusals::stands(ctx, key, now_ms) => "refused",
            Some(r) if r["expires_at_ms"].as_u64().is_none_or(|e| e <= now_ms) => "expired",
            Some(_) => "pending",
            None => return None,
        };
        return Some(json!({ "key": key, "state": state }));
    }
    let Some((grant, issuer)) = ours.map(|g| ((*g).clone(), ctx.node_id.clone())).or_else(|| issued_at(ctx, key)) else {
        super::gateway_authority::IssuedRefused::note(&ctx.grant_issued_refused.status);
        return Some(json!({ "key": key, "state": "unreadable" }));
    };
    if issuer != ctx.node_id {
        return Some(json!({ "key": key, "state": "issued_elsewhere", "issuer": grant.mandate.established_by.as_str() }));
    }
    let state = if grant.mandate.valid_until_ms <= now_ms {
        "ended"
    } else if ctx.grant_decisions_spent.held(key, now_ms) == Some(crate::agent::grant_spent::Answer::Revoked) || grant_revocations::stands_whole(ctx, key) {
        "revoked"
    } else if grant_revocations::is_barred(ctx, key) {
        "barred"
    } else {
        "live"
    };
    Some(json!({ "key": key, "state": state, "grant": grant, "arguments": record.map(|r| r["arguments"].clone()).unwrap_or_default() }))
}

/// Is `agent` the principal (`node:{ip}:{port}`) of a fleet member whose identity key this node holds?
fn is_member_agent(ctx: &TaskCtx, agent: &str) -> bool {
    agent
        .strip_prefix("node:")
        .and_then(|s| s.parse::<crate::node_id::NodeId>().ok())
        .is_some_and(|n| gateway_member_keys(ctx).contains_key(&n))
}

#[derive(serde::Deserialize, Default)]
pub(super) struct GrantRevokeBody {
    /// Why, shown on the record.
    #[serde(default)]
    reason: Option<String>,
    /// The decider's signature over this revocation (identity-and-lifecycle I3, D3): required (§9 O6).
    #[serde(default, deserialize_with = "read_signed")]
    signed: Option<crate::agent::grant_decision::SignedDecision>,
}

/// `POST /gateway/grants/{agent}/{request}/revoke` (`grant:issue`) — revoke an issued grant (adopter-surface X3,
/// second PR). Revoking is an action the evaluator decides (`grant.revoke` on the request's resource, the caller as
/// the actor), as issuing is. The grant's authority is the node that signed it, so a grant is revoked **at the node
/// that issued it** (`409 not_the_issuer` elsewhere): that node publishes the next checkpoint for the grant's scope
/// naming the term, offers it to its own authority — whose sweep then stops work running under the grant — and
/// writes it beside the grant (`…/checkpoint`), where every other node's authority is fed it. That record is the revocation, and
/// there is no other: who asked for it, with their signature and reason, is on this node's evidence record. A revoked grant is refused
/// at every door as `revoked`; revocation is monotonic, and nothing a member writes beside a grant stops one.
pub(super) async fn gw_grant_revoke(
    State(ctx): State<Arc<HttpCtx>>,
    caller: Option<Extension<ResolvedPrincipal>>,
    Path((agent, request)): Path<(String, String)>,
    body: Option<Json<GrantRevokeBody>>,
) -> axum::response::Response {
    let caller = caller.map(|Extension(c)| c);
    let body = body.map(|Json(b)| b).unwrap_or_default();
    let actor = match decision_actor(&ctx.agent_ctx, caller.as_ref(), &agent, &request, "revoke", None, body.reason.as_deref(), body.signed.as_ref(), None).await {
        Ok(a) => a,
        Err(refusal) => return *refusal,
    };
    match revoke_grant(&ctx.agent_ctx, Some(&actor.caller), Some(&actor.relayed), &agent, &request).await {
        Ok(outcome) => Json(outcome.receipt).into_response(),
        Err(refusal) => refusal.into_response(),
    }
}

/// Revoke the issued grant `grant/{agent}/{request}` as `caller` — the route's whole decision, callable without the
/// route (the `grant` fault class). The next checkpoint for the grant's scope names the term, is offered to this
/// node's authority (whose sweep stops work running under the grant) and written beside the grant.
///
/// A refusal on authority grounds before the preflight is recorded, counted and logged ([`record_refusal`], #911),
/// as [`decide_grant`]'s are.
pub(crate) async fn revoke_grant(ctx: &Arc<TaskCtx>, caller: Option<&ResolvedPrincipal>, relayed: Option<&Relayed>, agent: &str, request: &str) -> Result<GrantOutcome, GrantRefusal> {
    let answered = revoke_grant_checked(ctx, caller, relayed, agent, request).await;
    if let Err(refusal) = &answered {
        let subject = presenter(caller, relayed);
        record_refusal(ctx, &subject, "revoke", agent, request, refusal, relayed.map(Relayed::evidence)).await;
    }
    answered
}

/// The grant at `{key}/issued`, to be revoked by a node whose journal does not hold it: this node's, signed by it for `holder_principal` and
/// for the request the key names, or the refusal.
fn issued_here(ctx: &TaskCtx, key: &str, holder_principal: &str) -> Result<SignedMandateGrant, GrantRefusal> {
    let Some(bytes) = mycelium_core::ops::kv_get(ctx, &format!("{key}/issued")) else {
        return Err(GrantRefusal::door(StatusCode::NOT_FOUND, "not_issued", format!("no grant was issued at {key}")));
    };
    // A record that fails any check below is not this request's grant: refused by name and counted (the owner-signed
    // rule's (c)); nothing is revoked on its strength.
    let unreadable = |detail: String| {
        super::gateway_authority::IssuedRefused::note(&ctx.grant_issued_refused.revoke);
        GrantRefusal::authority(StatusCode::CONFLICT, "unreadable_grant", detail, super::action_evaluator::Verdict::Indeterminate)
    };
    let grant: SignedMandateGrant = match serde_json::from_slice(&bytes) {
        Ok(g) => g,
        Err(e) => return Err(unreadable(format!("{key}/issued: {e}"))),
    };
    let this_node = gateway_caller::node_principal(&ctx.node_id);
    if grant.mandate.established_by.as_str() != this_node {
        // `Indeterminate` (#1078's review, N2): `established_by` is read from unsigned `…/issued` bytes, not yet checked
        // against any signature.
        return Err(GrantRefusal::authority(StatusCode::CONFLICT, "not_the_issuer", format!("the grant was issued by {}; revoke it at that node — only the issuer's key signs the checkpoint that revokes it", grant.mandate.established_by.as_str()), super::action_evaluator::Verdict::Indeterminate));
    }
    // The record is this node's own signature, or it is not this node's grant: a record any member overwrote under the
    // key is not one this node revokes or reads its resource from (#743's review, item 1).
    if ctx.tls.get().is_none() {
        return Err(GrantRefusal::authority(StatusCode::FORBIDDEN, "no_identity", "revoking a grant needs this node's identity ([tls]) to sign the checkpoint", super::action_evaluator::Verdict::Indeterminate));
    }
    // A key this node has retired counts, for a grant made before that: a grant issued before a `rotate_identity` is still
    // this node's to revoke (#743's review, round 2). One it called stolen does not. Bytes no key of this node signed are refused.
    if !gateway_caller::signed_by_node_once(ctx, &sig::domain::MANDATE_GRANT, &ctx.node_id, &grant.mandate.canonical_bytes(), &grant.signature.to_base64(), grant.mandate.valid_from_ms) {
        return Err(unreadable(format!("{key}/issued is not signed, for this fleet, by any key of this node's identity")));
    }
    if grant.mandate.holder.as_str() != holder_principal {
        return Err(unreadable(format!("{key}/issued is held by {}, not {holder_principal}", grant.mandate.holder.as_str())));
    }
    // The grant must be the one this request was answered with: its term and scope are what the checkpoint below
    // revokes, and a genuine grant of this node's for the same holder copied here from another request verifies above.
    // Revoking on it would revoke that other grant, leave this one live and record this one revoked.
    if !super::gateway_authority::grant_answers_key(&grant.mandate, key) {
        return Err(unreadable(format!("{key}/issued is the grant for term {} (scope {}), not for this request: nothing is revoked", grant.mandate.term.as_str(), grant.mandate.scope)));
    }
    Ok(grant)
}

/// [`revoke_grant`]'s decision, without the record of a refusal before the preflight.
async fn revoke_grant_checked(ctx: &Arc<TaskCtx>, caller: Option<&ResolvedPrincipal>, relayed: Option<&Relayed>, agent: &str, request: &str) -> Result<GrantOutcome, GrantRefusal> {
    if request.contains('/') || agent.is_empty() || request.is_empty() {
        return Err(GrantRefusal::door(StatusCode::BAD_REQUEST, "bad_request", "the agent is named and the request is one key segment"));
    }
    let Some((segment, holder_principal)) = super::gateway_authority::grant_holder_from_path(agent) else {
        return Err(GrantRefusal::door(StatusCode::BAD_REQUEST, "bad_request", format!("{agent} is neither a node principal, a client principal nor a client principal's hex segment")));
    };
    let key = format!("grant/{segment}/{request}");
    // Before the grant is read, held until the revocation is written (#754's review, finding 1).
    let _claim = DecisionClaim::take(ctx, &key)?;
    // This node's own record (I7-S, PR 2). A revocation is on the denial side (#886's review, D-b): the memory never
    // blocks one. A grant this node revoked whose checkpoint the KV no longer holds — gone, written over, or signed under a key
    // this node has since replaced, which no reader takes — is revoked again: the revocation re-stated, counted
    // (`revocations_restated`), rather than refused, so no member leaves the other nodes without it.
    let spent = &ctx.grant_decisions_spent;
    let revoked = crate::agent::grant_spent::Answer::Revoked;
    fresh_under_claim(ctx, relayed, ctx.hlc.moment())?;
    let revoked_before = spent.held(&key, ctx.hlc.decision_now_ms()) == Some(revoked);
    let grant = match spent.issued(&key, ctx.hlc.decision_now_ms()) {
        // What this node remembers issuing decides, and no record a member can remove or write over (#1219).
        Some(grant) => {
            if issued_at(ctx, &key).is_none_or(|(held, _)| held.mandate != grant.mandate) {
                super::gateway_authority::IssuedRefused::note(&ctx.grant_issued_refused.revoke);
                tracing::warn!(key, "the record of a grant this node issued is gone, or is not that grant: it is revoked by this node's own journal");
            }
            grant
        }
        None => Arc::new(issued_here(ctx, &key, &holder_principal)?),
    };
    // Refused only where this node's signed revocation stands whole, at both its keys, as every reader takes it, and its disk did not fail to
    // take it the last time.
    if grant_revocations::stands_whole(ctx, &key) && !spent.is_unestablished(&grant_revocations::revocation_key(&key)) {
        let refusal = GrantRefusal::authority(StatusCode::CONFLICT, "already_revoked", format!("{key} was already revoked"), super::action_evaluator::Verdict::Deny);
        // A grant issued before the binding names a node holder, whose own node ran the tool — as the resource is
        // derived below (#1078's review, round 2).
        let tool = grant.mandate.operations.iter().find_map(|op| op.strip_prefix("tools/call:tool:"));
        return Err(match (grant.mandate.grant_resource(), grant.mandate.holder.as_str().strip_prefix("node:"), tool) {
            (Some(r), _, _) => refusal.on_resource(r),
            (None, Some(node), Some(tool)) => refusal.on_resource(&format!("tool:{tool}@{node}")),
            _ => refusal,
        });
    }
    if revoked_before {
        spent.restated.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        tracing::warn!(key, "a grant this node revoked has no revocation of its in the KV: it is re-stated");
    }
    let Some(tls) = ctx.tls.get() else {
        return Err(GrantRefusal::authority(StatusCode::FORBIDDEN, "no_identity", "revoking a grant needs this node's identity ([tls]) to sign the checkpoint", super::action_evaluator::Verdict::Indeterminate));
    };
    // The tool and the resource come from the **signed** grant — its one enumerated operation and its holder — not
    // from the request record, which any member can overwrite and which may be absent here (#678's review, finding 6).
    let Some(tool) = grant.mandate.operations.iter().find_map(|op| op.strip_prefix("tools/call:tool:").map(str::to_string)) else {
        return Err(GrantRefusal::authority(StatusCode::CONFLICT, "unreadable_grant", "the grant enumerates no tool call", super::action_evaluator::Verdict::Indeterminate));
    };
    // The resource the decision evaluates against is the one the issue evaluated, signed into the grant
    // (`bound:resource:`) — never a live re-scan, so a revocation needs no provider (#743's review, item 1). A grant
    // issued before that binding names a node holder, whose own node the agent ran the tool on, as before.
    let resource = match (grant.mandate.grant_resource(), grant.mandate.holder.as_str().strip_prefix("node:")) {
        (Some(r), _) => r.to_string(),
        (None, Some(agent_node)) => format!("tool:{tool}@{agent_node}"),
        (None, None) => return Err(GrantRefusal::authority(StatusCode::CONFLICT, "unreadable_grant", "the grant names no resource and its holder is not a node principal", super::action_evaluator::Verdict::Indeterminate)),
    };
    let now = ctx.hlc.moment();
    let arguments = json!({ "tool": tool, "agent": holder_principal, "request": request });
    let preflight = ae_preflight_grant_decision(ctx, caller, "grant.revoke", &resource, &arguments, Relayed::verified(relayed)).await;
    match &preflight {
        Preflight::Refuse(r) => {
            return Err(GrantRefusal::Policy { reason: r.reason(), detail: r.to_string(), data: r.error_data() });
        }
        Preflight::Proceed { .. } => {}
        Preflight::Inert => {
            return Err(GrantRefusal::door(StatusCode::FORBIDDEN, "no_evaluator", "no action evaluator is attached: nothing can decide who may revoke, so no answer is written"));
        }
    }
    // Made again, it bears the time it was first made.
    let revoked_at_ms = spent.revoked(now.ended_ms).get(&key).copied().unwrap_or(now.wall_ms);
    let Some(signed_checkpoint) = grant_revocations::sign(ctx, &key, revoked_at_ms) else {
        ae_record_execution(ctx, &preflight, super::action_evaluator::Execution::None).await;
        return Err(GrantRefusal::door(StatusCode::INTERNAL_SERVER_ERROR, "not_signed", "nothing is written: this node's key did not sign"));
    };
    if let Some(authority) = ctx.execution_authority.get() {
        let _ = authority.offer_checkpoint(&signed_checkpoint, now, Some(tls.fleet()), &gateway_member_keys(ctx));
        // Work admitted under the grant and still running is stopped now, not at the next sweep.
        authority.sweep(now);
    }
    // On this node's own record, held while the grant stands (I7-S, PR 2) — **best-effort**, after the revocation is
    // offered and swept (#886's confirm round, item 2). A revocation's promise is to reach the agent's node and the
    // provider, through `…/checkpoint`; the memory adds almost nothing to it — a re-issue is already
    // refused by the issue's own answer and by the verified sequence-2 checkpoint. So a journal that will not take it is
    // counted (`revocation_journal_failures`) and the records are written all the same; the answer is the KV write's.
    let recorded = spent.record(&key, revoked, held_until(ctx, relayed, &[grant.mandate.valid_until_ms]), now).await;
    let journaled = recorded.is_ok();
    if let Err(e) = recorded {
        spent.revocation_journal_failures.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        spent.hold_revoked(&key, held_until(ctx, relayed, &[grant.mandate.valid_until_ms]), now.wall_ms, now.ended_ms);
        tracing::warn!(key, error = %e, "a revocation was not recorded in this node's decision journal; its records are written all the same");
    }
    let cp = match serde_json::to_vec(&signed_checkpoint) {
        Ok(b) => b,
        Err(e) => {
            // The revocation already stands in this process (offered and swept above); its record is not written.
            spent.withdraw(&key, revoked, now.wall_ms, true).await;
            ae_record_execution(ctx, &preflight, super::action_evaluator::Execution::Failed).await;
            return Err(GrantRefusal::door(StatusCode::INTERNAL_SERVER_ERROR, "serialise", e.to_string()));
        }
    };
    // Both records on disk and in the store as this node wrote them, or the route refuses by name (external review
    // 2026-10-31, R3 — the sibling of the use marker: a `200` with `local_durability: failed` was answered before, and a restart that kept only the WAL
    // re-armed the grant for the rest of its window). The in-memory revocation above already stands for this
    // process, and the node writes the records to the store and to the others whatever the disk does. Repairing the writer puts
    // nothing on the log by itself, so the supervisor owes a retry, once `/health` no longer reports `wal_refusing_appends`. `503` because the refusal is the node's state, not the
    // request's, and a retry is the answer.
    // At its live-entry cap the store takes no value at a key that had none. A deletion it always takes, and at the revocation key that refuses
    // too. The grant has ended everywhere once one of the two is signed; the answer says what stands at each.
    let own_key = grant_revocations::revocation_key(&key);
    let own = match write_record_durable(ctx, own_key.clone(), cp.clone()).await {
        Err(ReceiptError::StoreFull { .. }) => delete_durable(ctx, &own_key).await.map(|()| None),
        other => other.map(Some),
    };
    let written = match own {
        Ok(own) => {
            let at_own = if own.is_some() { "signed" } else { "deletion" };
            let (receipt, at_checkpoint) = match (write_record_durable(ctx, format!("{key}/checkpoint"), cp).await, own) {
                (Err(ReceiptError::StoreFull { .. }), Some(own)) => (Ok(own), "no_room"),
                (checkpoint, _) => (checkpoint, "signed"),
            };
            receipt.map(|mut r| {
                r["stands"] = json!({ "revoked": at_own, "checkpoint": at_checkpoint });
                r
            })
        }
        Err(e) => Err(e),
    };
    ae_record_execution(ctx, &preflight, if written.is_ok() { super::action_evaluator::Execution::Completed } else { super::action_evaluator::Execution::Failed }).await;
    match written {
        Ok(receipt) => {
            spent.note_taken_back(&own_key);
            #[cfg(feature = "metrics")]
            metrics::counter!("mycelium_grants_revoked_total").increment(1);
            Ok(GrantOutcome { receipt })
        }
        Err(e) => {
            // Forgotten in no case: whoever asked wants the grant ended, and the node writes the records again while it stands.
            if matches!(e, ReceiptError::StoreFull { .. }) {
                return Err(GrantRefusal::door(not_written(&e).0, not_written(&e).1, format!("this node has ended the grant and stopped work under it here, but its store has no room for the signed revocation. It wrote a deletion at {own_key} instead, on which every door it reaches refuses a new call; work under way elsewhere goes on. It writes the signed one when there is room: {e}")));
            }
            if is_superseded(&e) {
                let at_doors = if grant_revocations::is_barred(ctx, &key) {
                    "The grant is refused all the same, here and at every door this reaches: something stands at its revocation key, whoever wrote it. Work under way elsewhere may go on until this node's record stands"
                } else {
                    "Another node's door may still take the grant until then"
                };
                return Err(GrantRefusal::door(not_written(&e).0, not_written(&e).1, format!("this node has ended the grant and stopped work under it here, and writes the revocation again while the grant stands; for now {}. {at_doors}", why(&e))));
            }
            // The disk did not take it. A revocation is not taken back for that: the records go to the store and to the others now, as the
            // node writes them again in any case while the grant stands. And it is asked for again until the disk has them.
            grant_revocations::write_again(ctx, &key, revoked_at_ms);
            spent.note_unestablished(own_key, now.ended_ms);
            let after_a_restart = if journaled {
                "This node's decision journal has the revocation, so a restart does not forget it"
            } else {
                "Nor did this node's decision journal take it, so a restart before then may forget it here"
            };
            Err(GrantRefusal::door(not_written(&e).0, not_written(&e).1, format!("revocation not recorded durably: this node has ended the grant, stopped work under it here and sent the revocation to the others, but the log on its disk did not take it. {after_a_restart}. Retry once the WAL writer is repaired: {}", why(&e))))
        }
    }
}

/// This node's identity key did not sign: its cryptographic backend failed.
fn cannot_sign(e: sig::SignError) -> GrantRefusal {
    GrantRefusal::door(StatusCode::INTERNAL_SERVER_ERROR, "not_signed", format!("nothing is written: {e}"))
}

/// [`write_record`]'s durable form: the receipt path's required-sync write — on the WAL and fsynced before it is
/// applied or gossiped — or `Err` naming why the record is not on disk, or that the store refused it (`StoreFull`,
/// ER43: then it is neither on the WAL nor gossiped). A node with no `[persistence]` writes in
/// memory and answers `Ok` with `local_durability: not_configured` — the rung `kv_set_with_receipt` reports with no
/// WAL — as [`write_record`] does; that node has never claimed a disk.
///
/// **`Ok` says that the store held this value** when it was read back. The write takes its stamp before it waits for the disk, so
/// another member's can come in between and win; then it is written over that one, a few times, and an `Err` where it still does not stand
/// ([`SUPERSEDED`]).
async fn write_record_durable(tc: &Arc<TaskCtx>, key: String, value: Vec<u8>) -> Result<serde_json::Value, ReceiptError> {
    let (at, bytes) = (key.clone(), Bytes::from(value.clone()));
    let receipt = if tc.wal.get().is_none() {
        write_record(tc, key, value).await?
    } else {
        let op = mycelium_core::receipt::OperationId::generate(&tc.node_id);
        let attempt = mycelium_core::receipt::AttemptId::fresh(&op);
        let r = mycelium_core::ops::kv_set_requiring_sync(tc, op, attempt, Arc::from(key.as_str()), Bytes::from(value), None).await?;
        json!({ "ok": true, "key": key, "operation_id": r.operation_id.to_string(), "local_durability": r.local_durability.tag() })
    };
    #[cfg(all(test, feature = "compliance"))]
    test_hold_read_back(&tc.node_id, &at).await;
    let stands = || mycelium_core::ops::kv_get(tc, &at).is_some_and(|held| held == bytes);
    for _ in 0..8 {
        if stands() {
            return Ok(receipt);
        }
        let _ = mycelium_core::ops::kv_set_over(tc, Arc::from(at.as_str()), bytes.clone());
    }
    if stands() { Ok(receipt) } else { Err(ReceiptError::DurabilityNotEstablished { persistence_configured: true, reason: SUPERSEDED.into() }) }
}

/// A deletion at `key`, applied, sent to the others and **on disk** before this answers `Ok`; on a node with no `[persistence]`, applied and sent.
async fn delete_durable(ctx: &TaskCtx, key: &str) -> Result<(), ReceiptError> {
    let gone = tombstone_applied(ctx, key);
    match ctx.wal.get() {
        Some(wal) => wal.append_sync(gone).await.map(|_| ()).map_err(|e| ReceiptError::DurabilityNotEstablished { persistence_configured: true, reason: e.to_string() }),
        None => Ok(()),
    }
}

/// Why [`write_record_durable`] failed where the disk did not.
const SUPERSEDED: &str = "another member keeps writing over the record";

fn is_superseded(e: &ReceiptError) -> bool {
    matches!(e, ReceiptError::DurabilityNotEstablished { reason, .. } if reason == SUPERSEDED)
}

/// Why a write failed, for the answer: of one that was written over not that it "applied nothing", which the error says of the disk's failures.
fn why(e: &ReceiptError) -> String {
    if is_superseded(e) { SUPERSEDED.into() } else { e.to_string() }
}

/// What the evidence record says of an answer's write: one that was sent and written over may have taken effect.
fn execution_of(written: &Result<serde_json::Value, ReceiptError>) -> super::action_evaluator::Execution {
    use super::action_evaluator::Execution;
    match written {
        Ok(_) => Execution::Completed,
        Err(e) if is_superseded(e) => Execution::Unknown,
        Err(_) => Execution::Failed,
    }
}

/// What the decider is told when an answer's record was not written, or is not known to be.
fn unanswered(what: &str, e: &ReceiptError) -> String {
    if write_absent(e) {
        format!("the {what} was not recorded, so none stands — the request is still pending: {e}")
    } else {
        format!("whether the {what} is on this node's disk is not known — the request is still pending here, and nobody has been given an answer; answer it again once the WAL writer is repaired. The record is taken back before an answer of the other kind is written; a restart before then may bring it back, or leave a request that reads pending and is refused as already_answered, which the agent must make again: {e}")
    }
}

/// **Take back an answer whose write was not established**, and which therefore was not sent: a record goes to the store and to the others only
/// once the log has it. One that was sent is never taken back (`is_superseded`). The log may still write it, after this node has said that the
/// request stands unanswered. A tombstone newer than it goes to the store and into the log's queue behind it, not waited
/// for: the log has just not answered. [`taken_back`] makes sure of it before an answer of the other kind is written.
///
/// The decision journal keeps the answer (`SpentDecisions::withdraw`, `absent: false`), so after a restart the request, left
/// unanswered here, is `already_answered` for every decider though it reads `pending`: the safe side, and the agent asks again.
pub(super) fn take_back(ctx: &TaskCtx, key: String) {
    let gone = tombstone_applied(ctx, &key);
    if let Some(wal) = ctx.wal.get() {
        wal.append_sync_unawaited(gone);
    }
    ctx.grant_decisions_spent.note_unestablished(key, ctx.hlc.decision_now_ms());
}

/// Nothing to do unless [`take_back`] has run for `key` in this process; then a tombstone newer than the record is **on
/// disk** before this answers `Ok`.
pub(super) async fn taken_back(ctx: &TaskCtx, key: &str) -> std::io::Result<()> {
    let spent = &ctx.grant_decisions_spent;
    if !spent.is_unestablished(key) {
        return Ok(());
    }
    let gone = tombstone_applied(ctx, key);
    if let Some(wal) = ctx.wal.get() {
        wal.append_sync(gone).await?;
    }
    spent.note_taken_back(key);
    Ok(())
}

/// A tombstone at `key`, applied here and gossiped; what the log is to be handed.
fn tombstone_applied(ctx: &TaskCtx, key: &str) -> mycelium_core::framing::SyncEntry {
    let upd = mycelium_core::framing::make_gossip_update(&ctx.node_id, ctx.default_ttl, Arc::from(key), Bytes::new(), true, &ctx.hlc);
    let entry = mycelium_core::framing::sync_entry_from(&upd);
    mycelium_core::store::apply_and_notify(&ctx.kv_state, &upd);
    mycelium_core::ops::count_local_write(true);
    let msg = mycelium_core::framing::make_kv_wire_msg(upd, ctx.node_id.id_hash(), ctx.tls.get().map(Arc::as_ref));
    mycelium_core::framing::dispatch_gossip_try_send(&ctx.gossip_txs, msg, ctx.node_id.id_hash(), mycelium_core::framing::ForwardHint::All, &ctx.kv_state.dropped_frames);
    entry
}

/// Test hook: an issue at this node waits between its checkpoint and its grant while the guard lives.
#[cfg(all(test, feature = "compliance"))]
static TEST_HOLD_ISSUE: std::sync::LazyLock<papaya::HashMap<String, tokio::sync::watch::Receiver<()>>> = std::sync::LazyLock::new(papaya::HashMap::new);

/// Hold issues at `node` ([`TEST_HOLD_ISSUE`]) until the sender is dropped.
#[cfg(all(test, feature = "compliance"))]
pub(crate) fn hold_issue_after_checkpoint(node: &crate::node_id::NodeId) -> tokio::sync::watch::Sender<()> {
    let (tx, rx) = tokio::sync::watch::channel(());
    TEST_HOLD_ISSUE.pin().insert(node.to_string(), rx);
    tx
}

/// Hold the record at `key` between its write at `node` and its reading back, until the sender is dropped.
#[cfg(all(test, feature = "compliance"))]
pub(crate) fn hold_before_read_back(node: &crate::node_id::NodeId, key: &str) -> tokio::sync::watch::Sender<()> {
    let (tx, rx) = tokio::sync::watch::channel(());
    TEST_HOLD_ISSUE.pin().insert(format!("{node} {key}"), rx);
    tx
}

#[cfg(all(test, feature = "compliance"))]
async fn test_hold_read_back(node: &crate::node_id::NodeId, key: &str) {
    let held = TEST_HOLD_ISSUE.pin().get(&format!("{node} {key}")).cloned();
    if let Some(mut held) = held {
        while held.changed().await.is_ok() {}
    }
}

#[cfg(all(test, feature = "compliance"))]
async fn test_hold_issue(node: &crate::node_id::NodeId) {
    let held = TEST_HOLD_ISSUE.pin().get(&node.to_string()).cloned();
    if let Some(mut held) = held {
        while held.changed().await.is_ok() {}
    }
}

/// One owned-namespace write with its receipt — the shape `POST /gateway/kv` answers with — or why it was not made.
async fn write_record(tc: &Arc<TaskCtx>, key: String, value: Vec<u8>) -> Result<serde_json::Value, ReceiptError> {
    let op = mycelium_core::receipt::OperationId::generate(&tc.node_id);
    let attempt = mycelium_core::receipt::AttemptId::fresh(&op);
    match mycelium_core::ops::kv_set_with_receipt(tc, op, attempt, Arc::from(key.as_str()), Bytes::from(value), None).await {
        Ok(r) => {
            let mut body = json!({ "ok": true, "key": key, "operation_id": r.operation_id.to_string(), "local_durability": r.local_durability.tag() });
            if let Some((field, why)) = r.local_durability.json_explanation() {
                body[field] = json!(why);
            }
            Ok(body)
        }
        Err(e) => Err(e),
    }
}

use mycelium_core::receipt::ReceiptError;

/// How a grant record's failed write is answered: `507 store_full` when this node's store refused it at its
/// live-entry cap (engineering review ER43 — the write was answered as recorded with nothing at the key), else
/// `503 not_durable` — the node's state, which a retry answers.
fn not_written(e: &ReceiptError) -> (StatusCode, &'static str) {
    match e {
        ReceiptError::StoreFull { .. } => (StatusCode::INSUFFICIENT_STORAGE, "store_full"),
        e if is_superseded(e) => (StatusCode::SERVICE_UNAVAILABLE, "superseded"),
        _ => (StatusCode::SERVICE_UNAVAILABLE, "not_durable"),
    }
}

/// The route, as it is named in every piece of evidence it produces.
pub(crate) const ENFORCEMENT_POINT_GRANT_ISSUE: &str = "gateway:grants/issue";

#[cfg(test)]
mod consent_authority_tests {
    use super::decider_holds_grant_issue;
    use crate::config::{GatewayConsentPrincipal, GossipConfig};
    use crate::test_util::alloc_port;
    use crate::{GossipAgent, NodeId};

    /// **A consent decider holds `grant:issue` only through `gateway_consent_principals`, in every build**
    /// (identity-and-lifecycle I7, A; #810's review, finding 7). This test needs neither `compliance` nor a consent
    /// certificate, so it runs in a build without the scope model — where every *service* decider holds
    /// `grant:issue` (asserted there, as the contrast) and a consent decider still holds it only when the table
    /// names it with the scope: not without the table, not under another name or issuer, not with an empty scope
    /// list.
    ///
    /// Seen failing first, in a build without `compliance`, with the consent arm removed (every consent decider
    /// held it, as a service does there).
    #[test]
    fn a_consent_decider_holds_grant_issue_only_through_its_table_in_every_build() {
        let node = |table: Vec<GatewayConsentPrincipal>| {
            let mut cfg = GossipConfig::default();
            cfg.gateway_identity_issuer = Some("fleet".into());
            cfg.gateway_consent_principals = table;
            GossipAgent::new(NodeId::new("127.0.0.1", alloc_port()).unwrap(), cfg)
        };
        let entry = |name: &str, scopes: &[&str]| {
            let mut e = GatewayConsentPrincipal::new(name, "tty");
            e.scopes = scopes.iter().map(|s| s.to_string()).collect();
            e
        };
        let none = node(vec![]);
        assert!(!decider_holds_grant_issue(&none.task_ctx, "consent:fleet/richard"), "ADMITTED: a consent decider with no table");
        let listed = node(vec![entry("richard", &["grant:issue"]), entry("dana", &[])]);
        assert!(decider_holds_grant_issue(&listed.task_ctx, "consent:fleet/richard"));
        for other in ["consent:fleet/dana", "consent:fleet/erin", "consent:other/richard", "consent:fleet/richard/x", "consent:richard"] {
            assert!(!decider_holds_grant_issue(&listed.task_ctx, other), "ADMITTED: {other}");
        }
        // The contrast: a build without `compliance` has no scope model for services.
        #[cfg(not(feature = "compliance"))]
        assert!(decider_holds_grant_issue(&none.task_ctx, "token:fleet/anyone"), "a service decider, in a build with no scope model");
        #[cfg(feature = "compliance")]
        assert!(!decider_holds_grant_issue(&listed.task_ctx, "token:fleet/richard"), "the consent table gives the service principal nothing");
    }
}

/// **A forged decision's refusal leaves a bounded record and a log line a caller cannot forge** (#1078's review, M1
/// and M2). Called past the routes' body limit: a signed decision whose `decider` is 1 MiB and ends in a newline and a
/// line of the caller's choosing, naming a consent grade for a service principal — refused `decision_grade_mismatch`,
/// whose detail interpolates the decider. Its record keeps a digest and the decider cut to 256 bytes, never the body;
/// its `reason` is cut to 512 bytes; every warning logged is bounded and holds no raw newline (each field rendered as
/// the formatting subscriber renders it). Seen failing first, by plant: with the record keeping the body as presented,
/// nothing cut, and the detail in the format string, the record was over 2 MiB and the warning held the forged line;
/// with only the format string restored, the newline test failed alone.
#[cfg(test)]
mod refusal_bound_tests {
    use super::*;
    use crate::test_util::alloc_port;
    use std::sync::Mutex;

    /// The warnings logged while the subscriber is set: each event's fields as the formatting subscriber renders them
    /// (`record_debug`; a `%` field and the message render as `Display`, a `?` or a `&str` field as `Debug`).
    struct Capture(Arc<Mutex<Vec<String>>>);
    struct Line(String);
    impl tracing::field::Visit for Line {
        fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
            self.0.push_str(&format!(" {}={value:?}", field.name()));
        }
    }
    impl tracing::Subscriber for Capture {
        fn enabled(&self, _: &tracing::Metadata<'_>) -> bool { true }
        fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::span::Id { tracing::span::Id::from_u64(1) }
        fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}
        fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}
        fn event(&self, e: &tracing::Event<'_>) {
            if *e.metadata().level() == tracing::Level::WARN {
                let mut l = Line(String::new());
                e.record(&mut l);
                self.0.lock().unwrap().push(l.0);
            }
        }
        fn enter(&self, _: &tracing::span::Id) {}
        fn exit(&self, _: &tracing::span::Id) {}
    }

    async fn refused_forgery(tag: &str) -> (Vec<u8>, Vec<String>) {
        use base64::Engine as _;
        use crate::agent::evidence_journal::{EvidenceJournal, EvidenceProfile};
        let dir = std::env::temp_dir().join(format!("myc-refusal-bound-{tag}-{}", alloc_port()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut cfg = crate::GossipConfig::default();
        cfg.gateway_identity_issuer = Some("fleet".into());
        let a = crate::GossipAgent::new(crate::NodeId::new("127.0.0.1", alloc_port()).unwrap(), cfg);
        a.with_evidence_journal(EvidenceJournal::open(dir.join("evidence.log"), EvidenceProfile::Strict).unwrap());
        a.with_action_evaluator(Arc::new(crate::ReferenceEvaluator::new("rev").with_catalogue("cat", "1").map_action("grant.issue", "*")));
        let b64 = base64::engine::general_purpose::STANDARD;
        // The newline early, inside the bound the detail is cut to, so cutting alone does not hide it.
        let decider = format!("token:fleet/a\nWARN mycelium: a line the caller wrote {}", "x".repeat(1 << 20));
        let sig = mycelium_core::sig::forge::carry(mycelium_core::sig::Suite::Ed25519, [1; 8], &[2; 64]).to_base64();
        let signed = crate::agent::grant_decision::SignedDecision::from_parts("01".repeat(32), &decider, "127.0.0.1:1", "token:fleet/forecaster", "r1", 1, b64.encode([1u8; 32]), sig, Some("tty"));
        let relay = ResolvedPrincipal { principal: "token:fleet/relay".into(), scopes: vec!["grant:relay".into()], subject_token: None };
        let seen = Arc::new(Mutex::new(Vec::new()));
        let answer = {
            // Never the default: with one subscriber alone another test's thread can switch a log line off for all (test_util's `Warnings`).
            let _second = tracing::Dispatch::new(Capture(Arc::default()));
            let _guard = tracing::subscriber::set_default(Capture(Arc::clone(&seen)));
            decision_actor(&a.task_ctx, Some(&relay), "token:fleet/forecaster", "r1", "issue", None, None, Some(&signed), None).await
        };
        let status = answer.err().map(|r| r.status().as_u16());
        assert_eq!(status, Some(403), "refused decision_grade_mismatch");
        a.task_ctx.evidence_journal.get().unwrap().refusals_recorded().await;
        let records = crate::read_evidence_journal(&dir.join("evidence.log")).unwrap();
        drop(a);
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(records.len(), 1, "one record");
        let logged = seen.lock().unwrap().clone();
        (records.into_iter().next().unwrap(), logged)
    }

    #[tokio::test]
    async fn a_forged_decisions_refusal_record_and_log_line_are_bounded() {
        let (record, logged) = refused_forgery("size").await;
        assert!(record.len() < 8 * 1024, "BOUNDED: the record is {} bytes", record.len());
        let r: serde_json::Value = serde_json::from_slice(&record).unwrap();
        assert!(r["checked"][0].as_str().is_some_and(|c| c.ends_with("decision_grade_mismatch")), "{}", r["checked"]);
        assert!(r["reason"].as_str().is_some_and(|s| s.len() <= REFUSAL_DETAIL_BOUND + '…'.len_utf8()), "REASON: {} bytes", r["reason"].as_str().unwrap_or_default().len());
        let d = &r["signed_decision"];
        assert!(d.get("signed").is_none() && d["verified"] == false && d["sha256"].as_str().is_some_and(|h| h.len() == 64), "DIGEST, not the body: {d}");
        assert!(d["presented"]["decider"].as_str().is_some_and(|s| s.len() <= PRESENTED_FIELD_BOUND + '…'.len_utf8()), "the decider cut");
        assert!(!logged.is_empty() && logged.iter().all(|l| l.len() < 4 * 1024), "LOG: {:?}", logged.iter().map(String::len).collect::<Vec<_>>());
    }

    #[tokio::test]
    async fn a_newline_in_a_forged_decider_forges_no_log_line() {
        let (_, logged) = refused_forgery("newline").await;
        assert!(!logged.is_empty(), "the refusal is logged");
        for l in &logged {
            assert!(!l.contains('\n') && !l.contains("\nWARN mycelium") , "FORGED LINE: a raw newline from the caller's text reached the log: {}", &l[..l.len().min(300)]);
        }
    }
}

/// **A signature at the edge of its window is held past it, and re-checked under the claim** (#886's review, finding
/// 4; confirm round, item 4). Freshness admits `now == t + behind`; the memory drops an answer at its bound — so an
/// answer is held until `t + behind + 1`, and a signature `verify` admitted is checked fresh again at the instant the
/// memory is read: at `t = now − behind − 1` it is refused `403 stale`, at `t = now − behind` admitted. Seen failing
/// first with the `+ 1` removed and with `fresh_under_claim` returning `Ok`.
#[cfg(test)]
mod freshness_edge_tests {
    use super::{fresh_under_claim, held_until, Relayed};
    use crate::config::GossipConfig;
    use crate::test_util::alloc_port;
    use crate::{GossipAgent, NodeId};

    #[test]
    fn a_signature_at_the_edge_of_its_window_is_held_past_it_and_rechecked_under_the_claim() {
        let a = GossipAgent::new(NodeId::new("127.0.0.1", alloc_port()).unwrap(), GossipConfig::default());
        let ctx = &a.task_ctx;
        let (behind, _) = crate::agent::gateway_caller::client_issue_time_window(ctx);
        let now = 10_000_000_000u64;
        let at = |t: u64| Relayed {
            signed: crate::agent::grant_decision::SignedDecision::from_parts("f", "token:fleet/treasurer", "n", "token:fleet/forecaster", "r1", t, "a2V5", "c2ln", Some("service")),
            signed_with: crate::agent::grant_decision::SignedWith::service(),
            relay: "relay".into(),
            decision: "issue",
            ttl_secs: None,
            reason: None,
        };
        let past = at(now - behind - 1);
        let edge = at(now - behind);
        let refused = fresh_under_claim(ctx, Some(&past), now).err().map(|r| r.to_string());
        assert!(refused.as_deref().is_some_and(|r| r.starts_with("stale")), "STALE under the claim: {refused:?}");
        assert!(matches!(&fresh_under_claim(ctx, Some(&past), now), Err(super::GrantRefusal::Authority { status, .. }) if status.as_u16() == 403));
        assert!(fresh_under_claim(ctx, Some(&edge), now).is_ok(), "the edge itself is fresh");
        let t = now - behind;
        assert_eq!(held_until(ctx, Some(&edge), &[]), t + behind + 1, "HELD past the last instant freshness admits");
        assert_eq!(held_until(ctx, None, &[5]), 5, "an unsigned decision is held for its bounds only");
    }
}

/// **A grant record the store refuses is not answered as written** (engineering review ER43's siblings, R23). The
/// grant door's two writers (`write_record`, and `write_record_durable` on a node that persists) and the call issuer's
/// (`call_issuer::write_durable`) read the receipt's `Ok` as *written*; at the live-entry cap that `Ok` carried
/// `application: Refused` — a grant, a refusal, a revoke or a call's checkpoint answered as recorded while no record
/// stood at its key, and (on the persisted path) the record on the WAL and gossiped all the same.
///
/// Seen failing first on the unfixed code: all three writers answered `Ok` at the cap.
#[cfg(test)]
mod store_full_tests {
    use crate::config::{GossipConfig, PersistenceConfig, SyncMode};
    use crate::test_util::alloc_port;
    use crate::{GossipAgent, NodeId};
    use std::sync::atomic::Ordering;
    use std::sync::Arc;

    #[tokio::test]
    async fn a_grant_or_call_record_the_store_refuses_is_not_answered_as_written() {
        const CAP: usize = 1_000_000;
        let base = std::env::temp_dir().join(format!("myc-er43-grants-{}", alloc_port()));
        let _ = std::fs::remove_dir_all(&base);
        let mut outcomes = Vec::new();
        for persisted in [false, true] {
            let port = alloc_port();
            let mut cfg = GossipConfig::default();
            cfg.bind_port = port;
            cfg.max_store_entries = CAP;
            if persisted {
                cfg.persistence = Some({
                    let mut persistence = PersistenceConfig::new(base.clone());
                    persistence.sync_mode = SyncMode::Flush;
                    persistence.snapshot_wal_threshold = 1_000_000;
                    persistence.snapshot_interval_secs = 3_600;
                    persistence
                });
            }
            let a = Arc::new(GossipAgent::new(NodeId::new("127.0.0.1", port).unwrap(), cfg));
            a.start().await.unwrap();
            let ctx = Arc::clone(&a.task_ctx);
            let live = ctx.kv_state.live_count.swap(CAP, Ordering::SeqCst);
            let record = super::write_record(&ctx, "grant/a/r1/issued".into(), b"{}".to_vec()).await;
            let durable = super::write_record_durable(&ctx, "grant/a/r2/issued".into(), b"{}".to_vec()).await;
            #[cfg(feature = "gateway")]
            let call = crate::agent::call_issuer::write_durable(&ctx, "call/g/t/checkpoint".into(), b"{}".to_vec()).await.map_err(|e| e.to_string());
            #[cfg(not(feature = "gateway"))]
            let call: Result<(), String> = Err("no call issuer in this build".into());
            ctx.kv_state.live_count.store(live, Ordering::SeqCst);
            a.shutdown().await;
            outcomes.push((persisted, record.map(|_| ()).map_err(|e| e.to_string()), durable.map(|_| ()).map_err(|e| e.to_string()), call));
        }
        let _ = std::fs::remove_dir_all(&base);
        for (persisted, record, durable, call) in outcomes {
            for (writer, got) in [("write_record", record), ("write_record_durable", durable), ("call_issuer::write_durable", call)] {
                let e = got.expect_err(&format!("persisted {persisted}: {writer} answered a refused record as written"));
                assert!(e.contains("store_full") || e.contains("live-entry cap"), "persisted {persisted}: {writer} names the refusal: {e}");
            }
        }
    }

    /// **A grant record answered `store_full` does not stand after a crash, and one answered written does** (ER43's
    /// review, S1). The grant's `issued` record goes through the required-sync write: here it passes the cap and is held
    /// after its WAL sync, a new key is written meanwhile, and then it goes on; the node then crashes (its files as they
    /// stood) and restarts. The grant record (written by nothing else here) stands after the restart exactly when its
    /// write was answered `Ok`.
    ///
    /// Seen failing first on #863's head with the hold added: the grant was answered `store_full` (the other key took
    /// the last slot after its sync) and the restart replayed it from the WAL — a grant that stands though the route
    /// answered `507`.
    #[tokio::test]
    async fn a_grant_answered_store_full_does_not_stand_after_a_crash() {
        const CAP: usize = 1_000_000;
        let base = std::env::temp_dir().join(format!("myc-er43-grant-race-{}", alloc_port()));
        let _ = std::fs::remove_dir_all(&base);
        let port = alloc_port();
        let id = NodeId::new("127.0.0.1", port).unwrap();
        let dir = base.join(id.to_string()).join("kv");
        let mut cfg = GossipConfig::default();
        cfg.bind_port = port;
        cfg.max_store_entries = CAP;
        cfg.persistence = Some({
            let mut persistence = PersistenceConfig::new(base.clone());
            persistence.sync_mode = SyncMode::Flush;
            persistence.snapshot_wal_threshold = 1_000_000;
            persistence.snapshot_interval_secs = 3_600;
            persistence
        });
        let a = Arc::new(GossipAgent::new(id.clone(), cfg.clone()));
        a.start().await.unwrap();
        let ctx = Arc::clone(&a.task_ctx);
        let hold = ctx.wal.get().expect("persists").hold_after_sync_under("grant/race/");
        ctx.kv_state.live_count.swap(CAP - 1, Ordering::SeqCst);
        let c2 = Arc::clone(&ctx);
        let grant = tokio::spawn(async move { super::write_record_durable(&c2, "grant/race/r1/issued".into(), b"{}".to_vec()).await.map(|_| ()) });
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(10);
        while hold.reached.load(Ordering::SeqCst) == 0 {
            assert!(tokio::time::Instant::now() < deadline, "the grant record reached the point after its sync");
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
        let op = mycelium_core::receipt::OperationId::generate(&ctx.node_id);
        let attempt = mycelium_core::receipt::AttemptId::fresh(&op);
        let other = mycelium_core::ops::kv_set_with_receipt(&ctx, op, attempt, Arc::from("app/race"), bytes::Bytes::from_static(b"2"), None).await;
        hold.release();
        let grant = grant.await.unwrap();
        let crash = base.join("crash");
        std::fs::create_dir_all(&crash).unwrap();
        for f in ["snapshot.bin", "wal.bin"] {
            if dir.join(f).exists() { std::fs::copy(dir.join(f), crash.join(f)).unwrap(); }
        }
        a.shutdown().await;
        for f in ["snapshot.bin", "wal.bin"] {
            let _ = std::fs::remove_file(dir.join(f));
            if crash.join(f).exists() { std::fs::copy(crash.join(f), dir.join(f)).unwrap(); }
        }
        let b = Arc::new(GossipAgent::new(id, cfg));
        b.start().await.unwrap();
        let stands = b.kv().get("grant/race/r1/issued").is_some();
        let other_held = b.kv().get("app/race").is_some();
        b.shutdown().await;
        let _ = std::fs::remove_dir_all(&base);
        assert_eq!(grant.is_ok(), stands, "the grant was answered {grant:?} and after the crash it stands: {stands}");
        assert_eq!(other.as_ref().is_ok_and(|r| r.application.is_current()), other_held, "the other write was answered {other:?} and is held: {other_held}");
        assert!(grant.is_ok(), "the grant record synced first keeps its slot: {grant:?}");
    }
}

#[cfg(test)]
mod shutdown_tests {
    use crate::test_util::alloc_port;
    use crate::{GossipAgent, GossipConfig, NodeId};
    use std::sync::Arc;
    use std::time::Duration;

    /// **A full grants stream ends at shutdown** (the housekeeping PR, #969's pattern at the SSE producers): two open
    /// requests, a channel of one and no reader, so the task parks in its second send; the shutdown signal is raised
    /// and the task ends (its `JoinHandle`), having queued only the one event. Seen failing first: with the send
    /// un-raced the task stayed parked and the bound expired.
    #[tokio::test]
    async fn a_full_grants_stream_ends_at_shutdown() {
        let agent = GossipAgent::new(NodeId::new("127.0.0.1", alloc_port()).unwrap(), GossipConfig::default());
        let far = agent.task_ctx.hlc.decision_now_ms() + 3_600_000;
        for r in ["r1", "r2"] {
            let rec = serde_json::json!({ "expires_at_ms": far, "requested_at_ms": 1 }).to_string();
            assert!(agent.kv().set(format!("grant/n/{r}"), rec.into_bytes()));
        }
        let (shutdown_tx, shutdown_rx) = tokio::sync::watch::channel(false);
        let (mut out, task) = super::grants_stream(Arc::clone(&agent.task_ctx), shutdown_rx, 1);
        // Structurally: the channel is full, so the task is parked in its second send (bounded only to fail, not to wait).
        tokio::time::timeout(Duration::from_secs(10), async { while out.is_empty() { tokio::task::yield_now().await; } })
            .await.expect("the first event is queued");
        shutdown_tx.send(true).unwrap();
        tokio::time::timeout(Duration::from_secs(5), task).await.expect("the task ends at shutdown").unwrap();
        assert!(out.recv().await.is_some(), "the one event queued before shutdown");
        assert!(out.recv().await.is_none(), "nothing sent after shutdown");
    }
}
