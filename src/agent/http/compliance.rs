//! `/gateway/audit`, `/gateway/transparency`, `/gateway/identity/revoke`, `/gateway/records/{decision,evidence}/{sha256}`
//! — the `compliance` routes.

use super::*;

/// `GET /gateway/audit` — query the tamper-evident audit trail (compliance, scope
/// `audit:read`). Optional `?node=` selects one stream (default: all known
/// streams); optional `?limit=` caps the records returned per stream (most
/// recent), while verification always runs over the full stream. Each stream
/// reports `verified` + any `verify_error`, the chain-tip `head_hash`, and each
/// record's stable `content_hash` (the M16-citable identifier).
#[cfg(feature = "compliance")]
#[derive(Deserialize)]
pub(super) struct AuditQuery {
    node:  Option<String>,
    limit: Option<usize>,
}

#[cfg(feature = "compliance")]
pub(super) fn hex32(bytes: &[u8; 32]) -> String {
    use std::fmt::Write;
    let mut s = String::with_capacity(64);
    for b in bytes {
        let _ = write!(s, "{b:02x}");
    }
    s
}

#[cfg(feature = "compliance")]
pub(super) async fn gw_audit(
    State(ctx): State<Arc<HttpCtx>>,
    Query(q): Query<AuditQuery>,
) -> Response {
    let asked = match q.node.as_deref().map(str::parse::<crate::node_id::NodeId>) {
        Some(Err(_)) => return (StatusCode::BAD_REQUEST, Json(json!({"error": "invalid node id"}))).into_response(),
        Some(Ok(node)) => Some(node),
        None => None,
    };
    let limit = q.limit.unwrap_or(usize::MAX);
    // Reading a stream costs its length in signatures: off the runtime.
    let tc = Arc::clone(&ctx.agent_ctx);
    let taken = tokio::task::spawn_blocking(move || match asked {
        Some(node) => {
            let rows = super::audit::StreamRows::of(&tc, &node);
            vec![(node, rows)]
        }
        None => super::audit::StreamRows::of_all(&tc).into_values().collect(),
    });
    let Ok(taken) = taken.await else { return StatusCode::INTERNAL_SERVER_ERROR.into_response() };
    let mut streams = Vec::with_capacity(taken.len());
    for (node, rows) in taken {
        // The turn is waited for here, not on a thread of the pool, where the journals write too.
        let (tc, turn) = (Arc::clone(&ctx.agent_ctx), ctx.agent_ctx.audit_history.turn().await);
        match tokio::task::spawn_blocking(move || stream_answer(&tc, &node, rows, limit, turn)).await {
            Ok(stream) => streams.push(stream),
            Err(_) => return StatusCode::INTERNAL_SERVER_ERROR.into_response(),
        }
    }
    // Whose refusals this gateway's evidence leaves out (#1079): the journal and the streams above hold nothing of them.
    let left_out = ctx.agent_ctx.refusal_rate.left_out();
    // 64 of each point, so that the names one gateway sends to a provider push nobody else off the list.
    let presenters = left_out.len();
    let mut of_point = std::collections::BTreeMap::<String, usize>::new();
    let shown: Vec<_> = left_out.into_iter().filter(|p| { let n = of_point.entry(p.point.clone()).or_default(); *n += 1; *n <= 64 }).collect();
    Json(json!({ "streams": streams, "refusals_not_recorded": { "presenters": presenters, "most": shown } })).into_response()
}

/// One stream of `GET /gateway/audit`.
#[cfg(feature = "compliance")]
fn stream_answer(tc: &TaskCtx, node: &crate::node_id::NodeId, rows: super::audit::StreamRows, limit: usize, turn: Option<tokio::sync::OwnedSemaphorePermit>) -> serde_json::Value {
    use crate::agent::audit_history::Place;
    let read = super::audit::judge_rows(tc, node, &rows);
    drop(turn);
    let verify = read.verify();
    let (judged, seg) = (read.judged, read.seg);
    let records = &judged.records;
    let head_hash = records.last().map(|j| hex32(&j.signed.record.content_hash()));
    let shown: Vec<_> = records
        .iter()
        .rev()
        .take(limit)
        .rev()
        .map(|j| {
            let r = &j.signed.record;
            json!({
                "seq":          r.seq,
                "hlc":          r.hlc,
                "principal":    r.principal,
                "action":       format!("{:?}", r.action),
                "target":       r.target,
                "outcome":      format!("{:?}", r.outcome),
                "detail":       r.detail,
                "content_hash": hex32(&r.content_hash()),
                "standing":     standing_json(&j.standing),
            })
        })
        .collect();
    // How many records stand, on what basis, and how many do not and why. Never one yes for a stream.
    let mut tally = std::collections::BTreeMap::new();
    for j in records {
        *tally.entry(format!("{}:{}", j.standing.name(), j.standing.basis())).or_insert(0u64) += 1;
    }
    json!({
        "node":         node.to_string(),
        "count":        records.len(),
        "standing":     tally,
        "conflict_from_seq": judged.conflict,
        // This node saw the log go on to this seq, and that record is not here.
        "seen_beyond": judged.seen_beyond,
        // Each is one member's word; `agrees` is whether the record at that seq here is the one it saw; `missing` that there should be one and is none,
        // `pruned` that it lies below what is held: then there is nothing to agree with.
        "notes": tc.audit_history.notes_on(tc, node).iter().map(|n| {
            let place = judged.place_of(n.seq);
            json!({
                "witness": n.witness.to_string(), "seq": n.seq, "content_hash": hex32(&n.content_hash), "at_ms": n.at_ms,
                "agrees": match place { Place::Held(hash) => Some(hash == n.content_hash), Place::Missing => Some(false), Place::Pruned => None },
                "missing": place == Place::Missing, "pruned": place == Place::Pruned,
            })
        }).collect::<Vec<_>>(),
        // The points this node remembers of the other history: what `POST /gateway/audit/branch` on the node itself takes.
        "conflict_points": judged.unexplained.iter().map(|p| json!({ "seq": p.seq, "content_hash": hex32(&p.hash), "seen_at_ms": p.at_ms })).collect::<Vec<_>>(),
        "explained_branches": judged.explained.iter().map(|b| json!({
            "seq": b.seq, "content_hash": hex32(&b.content_hash), "reason": b.reason, "asked_by": b.asked_by, "said_at_seq": b.said_at_seq,
        })).collect::<Vec<_>>(),
        "verify_error": verify.err().map(|e| format!("{e:?}")),
        // Post-360 plan row Q: which records a key of the node signed and a hash links to the ones before (the prefix and the tail linked to it), and
        // which not — kept, never sealed over. **Not whose records they are**: a stolen key signs and links too; that is `standing`.
        "segments": {
            "signed_and_linked": seg.linked.len(),
            "unverified": seg.unverified.len(),
            "unverified_seqs": seg.unverified.iter().take(64).collect::<Vec<_>>(),
            // #995: records among `signed_and_linked` that link across a gap (signed by the node; the slots between them
            // and the previous record are held, or lost from the store below the head journal's high-water).
            "linked_across_gap": seg.linked_across_gap.len(),
            "linked_across_gap_seqs": seg.linked_across_gap.iter().take(64).collect::<Vec<_>>(),
            "malformed_keys": seg.malformed,
            "head_seq": seg.head.map(|(s, _)| s),
        },
        "head_hash":    head_hash,
        "records":      shown,
    })
}

#[cfg(feature = "compliance")]
#[derive(serde::Deserialize)]
pub(super) struct EvidenceQuery {
    node: Option<String>,
}

/// `GET /gateway/audit/evidence?node=<host:port>` (scope `audit:read`): a node's audit stream, this node's own by default, as an evidence
/// file ([`crate::verify_evidence`]), one JSON object a line.
#[cfg(feature = "compliance")]
pub(super) async fn gw_audit_evidence(State(ctx): State<Arc<HttpCtx>>, Query(q): Query<EvidenceQuery>) -> Response {
    let tc = Arc::clone(&ctx.agent_ctx);
    let node = match q.node.as_deref().map(str::parse::<crate::node_id::NodeId>) {
        None => tc.node_id.clone(),
        Some(Ok(node)) => node,
        Some(Err(_)) => return (StatusCode::BAD_REQUEST, Json(json!({"error": "invalid node id"}))).into_response(),
    };
    let held = !super::audit::read_stream(&tc, &node).is_empty();
    if !held {
        return (StatusCode::NOT_FOUND, Json(json!({"error": format!("this node holds no audit record of {node}")}))).into_response();
    }
    match tokio::task::spawn_blocking(move || super::audit_evidence::evidence(&tc, &node)).await {
        Ok(file) => ([(axum::http::header::CONTENT_TYPE, "application/x-ndjson")], file).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({"error": e.to_string()}))).into_response(),
    }
}

/// `POST /gateway/audit/note` (scope `audit:write`): ask three other nodes to note this node's audit stream now
/// ([`GossipAgent::audit_note_now`](crate::GossipAgent::audit_note_now)).
#[cfg(feature = "compliance")]
pub(super) async fn gw_audit_note(State(ctx): State<Arc<HttpCtx>>) -> Response {
    match super::audit_witness::ask_now(&ctx.agent_ctx).await {
        Ok((seq, asked)) => Json(json!({
            "node": ctx.agent_ctx.node_id.to_string(),
            "seq": seq,
            "noted_by": asked.iter().filter(|a| a.answer.is_ok()).count(),
            "asked": asked.iter().map(|a| match &a.answer {
                Ok((upto, at_ms)) => json!({ "witness": a.witness.to_string(), "seq": upto, "at_ms": at_ms }),
                Err(why) => json!({ "witness": a.witness.to_string(), "error": why }),
            }).collect::<Vec<_>>(),
        })).into_response(),
        Err(why) => (StatusCode::CONFLICT, Json(json!({"error": why}))).into_response(),
    }
}

#[cfg(feature = "compliance")]
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct BranchBody {
    branches: Vec<BranchPoint>,
    reason: String,
}

#[cfg(feature = "compliance")]
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct BranchPoint {
    seq: u64,
    content_hash: String,
}

/// `POST /gateway/audit/branch` (scope `identity:write`): this node says in its own log that a second history of it was its own too
/// ([`GossipAgent::explain_audit_branch`](crate::GossipAgent::explain_audit_branch)). The caller's principal is on the record.
#[cfg(feature = "compliance")]
pub(super) async fn gw_audit_branch(State(ctx): State<Arc<HttpCtx>>, caller: Option<axum::Extension<ResolvedPrincipal>>, Json(body): Json<BranchBody>) -> Response {
    let mut points = Vec::with_capacity(body.branches.len());
    for b in &body.branches {
        let Some(hash) = super::audit_start::unhex32(&b.content_hash) else {
            return (StatusCode::BAD_REQUEST, Json(json!({"error": format!("the content hash at seq {} is not 64 hex characters", b.seq)}))).into_response();
        };
        points.push((b.seq, hash));
    }
    let who = caller.map_or_else(|| "gateway".to_string(), |c| c.0.principal);
    match super::audit_start::explain(&ctx.agent_ctx, &points, &body.reason, &who) {
        Ok(sealed) => Json(json!({ "ok": true, "content_hash": sealed.content_hash().map(|h| hex32(&h)), "waiting": sealed.content_hash().is_none() })).into_response(),
        Err(e) => (StatusCode::UNPROCESSABLE_ENTITY, Json(json!({"error": e.to_string()}))).into_response(),
    }
}

/// A record's standing as every answer here shows it: whether it counts, on what basis, and what is known of the key.
#[cfg(feature = "compliance")]
fn standing_json(s: &crate::AuditStanding) -> serde_json::Value {
    let (at, witnesses) = match s {
        crate::AuditStanding::Attested { basis: crate::AuditBasis::SeenHere { at_ms }, .. } => (Some(at_ms), None),
        crate::AuditStanding::Attested { basis: crate::AuditBasis::Witnessed { witnesses, at_ms }, .. } => (Some(at_ms), Some(witnesses)),
        _ => (None, None),
    };
    json!({ "is": s.name(), "basis": s.basis(), "why": s.explain(), "key": s.key(), "seen_at_ms": at, "witnesses": witnesses })
}

/// `GET /gateway/transparency` (scope `transparency:read`) — the revocation transparency log
/// (WS-D / D2). With no query: each node's Merkle `root` + `count` (the head). With `?node=&key=`
/// (key = 64-hex of a revoked verifying key): a **client-checkable inclusion proof** that the
/// revocation is in that node's log — `leaf`, `index`, the Merkle audit `proof`, and the `root` to
/// verify against (run `transparency::verify_inclusion` locally; no trust in this server needed).
#[cfg(feature = "compliance")]
#[derive(Deserialize)]
pub(super) struct TransparencyQuery {
    node: Option<String>,
    key:  Option<String>,
}

#[cfg(feature = "compliance")]
pub(super) fn parse_hex32(s: &str) -> Option<[u8; 32]> {
    // `s.len()` is a BYTE length; the loop below byte-slices `&s[i*2..i*2+2]` assuming 1 byte/char.
    // Without the ASCII guard a 64-byte string containing a multibyte UTF-8 char panics on a
    // non-char-boundary slice — and with `panic = "abort"` (release) that aborts the node. Hex is
    // ASCII, so reject non-ASCII up front (audit 2026-07-15 pass 2).
    if s.len() != 64 || !s.is_ascii() {
        return None;
    }
    let mut out = [0u8; 32];
    for (i, b) in out.iter_mut().enumerate() {
        *b = u8::from_str_radix(&s[i * 2..i * 2 + 2], 16).ok()?;
    }
    Some(out)
}

/// `POST /gateway/identity/revoke` (scope `identity:write`, `compliance`): call one of **this node's** earlier keys stolen.
/// Body: `{ "revoked_key": "<64 hex>", "stolen_since_ms": <wall clock ms>, "reason": "..."? }`.
///
/// The time is required and has no default: `422 stolen_since_ms_required` says what each mistake costs. The key this node signs
/// with is refused (`422`): replace it first. Answers the time that holds, an earlier one said before or the one given.
#[cfg(feature = "compliance")]
pub(super) async fn gw_identity_revoke(
    State(ctx): State<Arc<HttpCtx>>,
    Json(body):  Json<serde_json::Value>,
) -> Response {
    let key_s = match body["revoked_key"].as_str() {
        Some(s) => s,
        None => return (StatusCode::BAD_REQUEST,
            Json(json!({"error": "missing revoked_key (64 hex chars)"}))).into_response(),
    };
    let Some(revoked_key) = parse_hex32(key_s) else {
        return (StatusCode::BAD_REQUEST,
            Json(json!({"error": "revoked_key must be 64 hex chars"}))).into_response();
    };
    let Some(stolen_since_ms) = body["stolen_since_ms"].as_u64() else {
        return (StatusCode::UNPROCESSABLE_ENTITY, Json(json!({
            "error": "stolen_since_ms is required, in milliseconds since 1970: the last moment the key was certainly safe. Too late, \
                      and what a thief signed before it counts as this node's own, with nothing to show it; too early, and \
                      honest records after it count for nothing. In doubt, give an early time",
            "reason": "stolen_since_ms_required",
        }))).into_response();
    };
    let reason = match &body["reason"] {
        serde_json::Value::Null => None,
        serde_json::Value::String(why) => Some(why.clone()),
        _ => return (StatusCode::BAD_REQUEST, Json(json!({"error": "reason must be a string"}))).into_response(),
    };
    // Off the executor (SF-F1): `revoke_key` waits, on this thread, until a fold that started after its write has
    // run — on a tokio worker that wait held every task the worker runs for as long as another thread's fold took.
    let tc = Arc::clone(&ctx.agent_ctx);
    let revoked = tokio::task::spawn_blocking(move || super::revocation::revoke_key(&tc, revoked_key, stolen_since_ms, reason)).await;
    match revoked {
        Ok(Ok(holds)) => {
            audit_govern(&ctx.agent_ctx, "identity/revoke", body.to_string());
            Json(json!({"ok": true, "revoked_key": key_s, "stolen_since_ms": holds})).into_response()
        }
        Ok(Err(e))  => (StatusCode::UNPROCESSABLE_ENTITY,
            Json(json!({"error": e.to_string()}))).into_response(),
        Err(e)      => (StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error": format!("the revocation did not finish: {e}")}))).into_response(),
    }
}

/// `GET /gateway/identity/revoke` (scope `identity:write`, `compliance`): what the `POST` can name, and what it refuses. This node's
/// keys, `{ "node", "keys": [{ "revoked_key", "key_id", "first_issued_ms", "in_use", "cut_off_ms"?, "stolen_since_ms"? }] }`, the one in
/// use first. It changes nothing.
#[cfg(feature = "compliance")]
pub(super) async fn gw_identity_own_keys(State(ctx): State<Arc<HttpCtx>>) -> Response {
    // Off the executor: it checks every certificate record under this node's name, and any member can write one.
    let tc = Arc::clone(&ctx.agent_ctx);
    match tokio::task::spawn_blocking(move || super::revocation::own_keys(&tc)).await {
        Ok(keys) => Json(json!({ "node": ctx.agent_ctx.node_id.to_string(), "keys": keys })).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({"error": format!("the node's keys could not be read: {e}")}))).into_response(),
    }
}

/// `POST /gateway/identity/client-cert` (scope `identity:write`, `compliance`) — identity-and-lifecycle I1.
///
/// Publishes a service's **client certificate** (`mycelium tls issue --client <name> --issuer <issuer>`) as its
/// principal's record, `sys/client-cert/{principal-hex}/{key-hex}`. Body: `{ "cert_pem": "<PEM>" }`. The
/// gateway judges it first — a client certificate (one `mycelium-client://{issuer}/{name}`, no node name),
/// issued by the fleet CA and valid now, its issuance no later than the wall clock plus the skew bound — and
/// refuses one older than the principal's newest already read (`409 superseded`: publishing it would change
/// nothing). Publishing a newer certificate **supersedes** the principal's earlier key at every node that
/// reads the record. Audited as a governance write. `{ "principal", "key", "grade", "issued_ms" }` on success.
///
/// **A consent certificate** (identity-and-lifecycle I7: `mycelium tls issue --client <name> --consent`, one
/// `mycelium-consent://{issuer}/{name}` over a P-256 key, with its grade) is published here too, under
/// `consent:{issuer}/{name}`: `key` is then its point's 130 hex digits and `grade` its grade, with `grade_source:
/// "operator"` (both `null` for a client certificate). **The grade is the certificate's claim** — what the operator who
/// ran `tls issue --grade` was told at enrolment and vouches for, signed by the fleet CA — and no node can check it.
/// A newer consent certificate supersedes only the consent principal's earlier key. A consent certificate whose grade
/// sits under the retired documentation-PEN arc (`1.3.6.1.4.1.32473.7.1`) is refused here by name (`422
/// consent_grade_oid_provisional`), as one would be were the grade's gate closed.
#[cfg(feature = "compliance")]
pub(super) async fn gw_identity_client_cert(
    State(ctx): State<Arc<HttpCtx>>,
    caller: Option<Extension<ResolvedPrincipal>>,
    Json(body):  Json<serde_json::Value>,
) -> Response {
    use rustls::pki_types::pem::PemObject;
    let Some(pem) = body["cert_pem"].as_str() else {
        return (StatusCode::BAD_REQUEST, Json(json!({"error": "missing cert_pem (one PEM certificate)"}))).into_response();
    };
    let Ok(der) = rustls::pki_types::CertificateDer::from_pem_slice(pem.as_bytes()) else {
        return (StatusCode::BAD_REQUEST, Json(json!({"error": "cert_pem holds no PEM certificate"}))).into_response();
    };
    // #741's review, item 7: this door publishes only its own issuer's certificates — the issuer is what qualifies this
    // gateway's principals, so a certificate for another issuer names no principal this gateway serves.
    let Some(issuer) = ctx.agent_ctx.config.gateway_identity_issuer.as_deref() else {
        let why = "gateway_identity_issuer_unset";
        return (StatusCode::CONFLICT, Json(json!({"error": "set gateway_identity_issuer: this gateway's principals are qualified by its node id, which no client certificate names", "reason": why}))).into_response();
    };
    // A consent certificate (identity-and-lifecycle I7) is published through this door too, under the same rule.
    let named_issuer = mycelium_core::tls::client_identity(der.as_ref())
        .map(|id| id.issuer)
        .or_else(|| mycelium_core::tls::consent_identity(der.as_ref()).map(|id| id.issuer));
    if named_issuer.is_some_and(|named| named != issuer) {
        return (StatusCode::UNPROCESSABLE_ENTITY, Json(json!({"error": format!("the certificate names another issuer than this gateway's ({issuer})"), "reason": "issuer_mismatch"}))).into_response();
    }
    match super::client_cert::publish(&ctx.agent_ctx, der.as_ref()) {
        Ok(p) => {
            // The bearer who published, beside the principal published for (#741's review, item 7).
            let by = caller.as_ref().map(|Extension(c)| c.principal().to_string());
            // The grade is what the operator who issued the certificate was told at enrolment, and vouches for; no
            // node can check it (I7, H2; #800's review, finding 6) — so it is answered beside who stated it.
            let grade = p.grade.map(|g| g.as_str());
            let grade_source = grade.map(|_| "operator");
            audit_govern(&ctx.agent_ctx, "identity/client-cert", json!({"principal": p.principal, "key": p.key_hex, "grade": grade, "grade_source": grade_source, "by": by}).to_string());
            Json(json!({"ok": true, "principal": p.principal, "key": p.key_hex, "grade": grade, "grade_source": grade_source, "issued_ms": p.issued_ms})).into_response()
        }
        Err(e) => {
            let status = match e {
                super::client_cert::PublishRefusal::NoTls => StatusCode::CONFLICT,
                super::client_cert::PublishRefusal::Superseded => StatusCode::CONFLICT,
                _ => StatusCode::UNPROCESSABLE_ENTITY,
            };
            (status, Json(json!({"error": e.to_string(), "reason": e.to_string()}))).into_response()
        }
    }
}

#[cfg(feature = "compliance")]
pub(super) async fn gw_transparency(
    State(ctx): State<Arc<HttpCtx>>,
    Query(q): Query<TransparencyQuery>,
) -> Response {
    let tc = &ctx.agent_ctx;

    // Inclusion-proof mode: ?node=&key=.
    if let (Some(node_s), Some(key_s)) = (q.node.as_deref(), q.key.as_deref()) {
        let Ok(node) = node_s.parse::<crate::node_id::NodeId>() else {
            return (StatusCode::BAD_REQUEST, Json(json!({"error": "invalid node id"}))).into_response();
        };
        let Some(revoked_key) = parse_hex32(key_s) else {
            return (StatusCode::BAD_REQUEST, Json(json!({"error": "key must be 64 hex chars"}))).into_response();
        };
        return match super::transparency::inclusion_proof(tc, &node, &revoked_key) {
            Some((leaf, index, proof, root)) => Json(json!({
                "node":        node.to_string(),
                "revoked_key": key_s,
                "included":    true,
                "root":        hex32(&root),
                "leaf":        hex32(&leaf),
                "index":       index,
                "proof":       proof.iter().map(|s| json!({
                    "sibling":  hex32(&s.sibling),
                    "on_right": s.on_right,
                })).collect::<Vec<_>>(),
            })).into_response(),
            None => Json(json!({
                "node": node.to_string(), "revoked_key": key_s, "included": false,
            })).into_response(),
        };
    }

    // Head mode: every node's revocation-log root + count.
    let heads: Vec<_> = super::transparency::revocation_heads(tc).into_iter().map(|(node, root, count)| {
        json!({ "node": node.to_string(), "root": hex32(&root), "count": count })
    }).collect();
    Json(json!({ "nodes": heads })).into_response()
}

// ── A record by its hash (adopter-surface Y4) ─────────────────────────────────────────────────────

/// The schema id of a `/gateway/records/…` answer; a change to its shape is a new one.
#[cfg(feature = "compliance")]
pub(crate) const RECORD_READ_SCHEMA: &str = "mycelium.record/1";

/// What a decision lookup does not read, said in every decision answer.
#[cfg(feature = "compliance")]
const DECISION_UNSEARCHED: &str = "decision sinks not registered with this route (a stem provisioner's, an activation \
    hook's, any other the embedder holds) are not searched — register one with GossipAgent::with_decision_record_source";

/// What an evidence lookup can say about loss, said in every evidence answer.
#[cfg(feature = "compliance")]
const EVIDENCE_SCOPE: &str = "this node's evidence journal as it was opened: a repair at an earlier open, or a journal \
    at another path, is not known here";

/// The lowercase hex SHA-256 a span names, or `None`: 64 characters of `0-9a-f`, nothing else (a prefix is
/// `mycelium explain --closure`'s, not this route's — a span always carries the whole hash).
#[cfg(feature = "compliance")]
fn record_hash(given: &str) -> Option<&str> {
    (given.len() == 64 && given.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))).then_some(given)
}

#[cfg(feature = "compliance")]
fn bad_record_hash() -> Response {
    (StatusCode::BAD_REQUEST, Json(json!({
        "schema": RECORD_READ_SCHEMA,
        "error": "bad_hash",
        "detail": "a record is asked for by its full content hash: 64 lowercase hex characters, as a span's \
                   mycelium.record_sha256 carries it",
    }))).into_response()
}

#[cfg(feature = "compliance")]
fn record_read_failed(hash: &str, error: &str, detail: String) -> Response {
    (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({
        "schema": RECORD_READ_SCHEMA, "sha256": hash, "error": error, "detail": detail,
    }))).into_response()
}

/// The body of a record that was found: the exact bytes the hash is over (`record_b64` — what a holder verifies), the
/// record parsed for reading, and what this node can say about it.
#[cfg(feature = "compliance")]
fn found_record(hash: &str, kind: &str, source: serde_json::Value, bytes: &[u8], chain: serde_json::Value) -> Response {
    use base64::Engine as _;
    let matches = crate::causal::content_hash(bytes) == hash;
    Json(json!({
        "schema": RECORD_READ_SCHEMA,
        "sha256": hash,
        "kind": kind,
        "found": true,
        "source": source,
        "record_b64": base64::engine::general_purpose::STANDARD.encode(bytes),
        "record": serde_json::from_slice::<serde_json::Value>(bytes).ok(),
        "verification": {
            "hash": if matches { "matches" } else { "mismatch" },
            "chain": chain,
        },
    })).into_response()
}

/// A record that was not found: the one meaning this node can give, or `undetermined` with every meaning it cannot
/// rule out, what it searched, and what it could not.
#[cfg(feature = "compliance")]
fn record_not_found(
    hash: &str,
    kind: &str,
    cannot_rule_out: Vec<&'static str>,
    searched: serde_json::Value,
    unsearched: &str,
) -> Response {
    let meaning = match cannot_rule_out.as_slice() {
        [one] => *one,
        _ => "undetermined",
    };
    (StatusCode::NOT_FOUND, Json(json!({
        "schema": RECORD_READ_SCHEMA,
        "sha256": hash,
        "kind": kind,
        "found": false,
        "not_found": meaning,
        "cannot_rule_out": cannot_rule_out,
        "searched": searched,
        "unsearched": unsearched,
    }))).into_response()
}

/// `GET /gateway/records/decision/{sha256}` (scope `audit:read`, `compliance`) — one **decision record** by its content
/// hash (adopter-surface Y4): the hash a span's `mycelium.record_sha256` carries, the hash of the record's trace line.
///
/// **Where it looks.** The record index ([`record_index`](super::record_index)): every sink registered with the route
/// — the agent's own ([`GossipAgent::with_decision_trace`](crate::GossipAgent::with_decision_trace)) and any other
/// ([`GossipAgent::with_decision_record_source`](crate::GossipAgent::with_decision_record_source)) — read through the
/// sink's record-index tap, so the route **never takes a sink's ring lock** and never makes a decision point drop a
/// record; then the trace the embedder declared it writes
/// ([`GossipAgent::with_decision_trace_file`](crate::GossipAgent::with_decision_trace_file)). Both off the async workers.
///
/// **Found:** 200 with the line's bytes; `verification.hash` is `matches` when SHA-256 over them is the hash asked, and
/// `verification.chain` is `not_chained` — a decision record is best-effort trace, not evidence, and nothing seals it.
///
/// **Not found:** 404, always `undetermined` — a decision record may sit in a sink this route was never given, so
/// *never existed* is never the whole answer. `cannot_rule_out` names, from the counters searched:
/// - `not_written` — when no sink is registered (a sink the route cannot see may have dropped it), when a registered
///   sink has dropped records, or when the declared trace file does not exist (yet);
/// - `evicted` — when no sink is registered (the embedder's sink may have let it go unwritten), when the index let
///   records go, or when a registered sink kept records the index never received (`missed`: kept before it was
///   registered, or a tap copy dropped);
/// - `not_searched` — always: it may be in an unregistered sink (`unsearched` says which);
/// - `never_existed` — always.
#[cfg(feature = "compliance")]
pub(super) async fn gw_record_decision(
    State(ctx): State<Arc<HttpCtx>>,
    Path(given): Path<String>,
) -> Response {
    let Some(hash) = record_hash(&given) else { return bad_record_hash() };
    let tc = Arc::clone(&ctx.agent_ctx);
    let wanted = hash.to_string();
    let read = tokio::task::spawn_blocking(move || {
        let index = tc.record_index.lookup(&wanted);
        let trace = tc.decision_trace_file.get().map(|path| {
            crate::closure::find_in_trace(path, &wanted).map_err(|e| format!("{}: {e}", path.display()))
        });
        (index, trace)
    })
    .await;
    let (index, trace) = match read {
        Ok(r) => r,
        Err(e) => return record_read_failed(hash, "index_unreadable", e.to_string()),
    };
    if let Some(line) = &index.line {
        let source = json!({ "from": "sink", "label": index.label });
        return found_record(hash, "decision", source, line.as_bytes(), json!({ "state": "not_chained" }));
    }
    let trace = match trace.transpose() {
        Ok(t) => t,
        Err(detail) => return record_read_failed(hash, "trace_unreadable", detail),
    };
    if let Some(line) = trace.as_ref().and_then(|t| t.line.as_ref()) {
        return found_record(hash, "decision", json!({ "from": "trace" }), line.as_bytes(), json!({ "state": "not_chained" }));
    }
    let registered = !index.sources.is_empty();
    let dropped = index.sources.iter().any(|s| s.dropped.total() > 0);
    let missed = index.sources.iter().any(|s| s.missed > 0);
    let trace_missing = trace.as_ref().is_some_and(|t| !t.exists);
    let mut cannot: Vec<&'static str> = Vec::new();
    if !registered || dropped || trace_missing {
        cannot.push("not_written");
    }
    if !registered || index.evicted > 0 || missed {
        cannot.push("evicted");
    }
    cannot.extend(["not_searched", "never_existed"]);
    let trace_searched = match &trace {
        None => json!({ "declared": false }),
        Some(t) => json!({
            "declared": true, "exists": t.exists, "records": t.records, "unparsed": t.unparsed, "oversized": t.oversized,
        }),
    };
    let searched = json!({
        "index": { "sources": index.sources, "held": index.held, "evicted": index.evicted },
        "trace": trace_searched,
    });
    record_not_found(hash, "decision", cannot, searched, DECISION_UNSEARCHED)
}

/// `GET /gateway/records/evidence/{sha256}` (scope `audit:read`, `compliance`) — one **evidence record** by its content
/// hash (adopter-surface Y4): the hash a span's `mycelium.record_sha256` carries, the journal frame's, the hash the
/// audit chain's reference record cites as `journal_sha256`.
///
/// **Where it looks.** This node's evidence journal, page by page, and its own audit stream — off the async workers.
/// The journal never drops a record it acknowledged.
///
/// **Found:** 200 with the frame's bytes, and the record **verified here** two ways — `verification.hash`: SHA-256 over
/// the bytes is the hash asked (`matches`), which a holder recomputes from `record_b64`; `verification.chain`: the
/// reference record in this node's signed, hash-linked audit stream that cites the hash — one in the stream's verified
/// segment preferred over one that is not — `referenced` with its `seq`, whether it is `linked`, and its content hash,
/// or `not_referenced` (no reference cites it: pruned to a checkpoint, or a journal the chain never referenced). The
/// stream itself is read with `GET /gateway/audit`.
///
/// **Not found:** 404, `not_found` one of — `not_written` (no evidence journal is attached: this node writes no
/// evidence now); `never_existed` (the journal, as opened, holds no such record and lost none when it was opened);
/// `undetermined` with `cannot_rule_out: ["evicted", "never_existed"]` when the journal truncated records at this open.
/// Scoped to this open (`unsearched` says so): a repair at an earlier open, or a journal at another path, is not known,
/// and a hash from another node's span is `never_existed` **here** — each node's journal is its own.
#[cfg(feature = "compliance")]
pub(super) async fn gw_record_evidence(
    State(ctx): State<Arc<HttpCtx>>,
    Path(given): Path<String>,
) -> Response {
    let Some(hash) = record_hash(&given) else { return bad_record_hash() };
    let tc = Arc::clone(&ctx.agent_ctx);
    let Some(journal) = tc.evidence_journal.get() else {
        return record_not_found(hash, "evidence", vec!["not_written"], json!({ "journal": { "attached": false } }), EVIDENCE_SCOPE);
    };
    let (path, truncated) = (journal.path().to_path_buf(), journal.truncated_at_open());
    let wanted = hash.to_string();
    let scan = tokio::task::spawn_blocking(move || -> std::io::Result<(Option<FoundEvidence>, u64)> {
        let mut cursor = evidence_journal::EvidenceCursor::default();
        let mut records = 0u64;
        loop {
            let page = evidence_journal::read_evidence_journal_from(&path, cursor, 256, 1 << 20)?;
            for entry in page.entries {
                if super::action_evaluator::hex32(&entry.content_hash) == wanted {
                    let chain = chain_reference(&tc, &wanted);
                    return Ok((Some((entry.bytes, chain)), records));
                }
                records += 1;
            }
            if !page.more || page.next == cursor {
                return Ok((None, records));
            }
            cursor = page.next;
        }
    })
    .await;
    let (found, records) = match scan {
        Ok(Ok(r)) => r,
        Ok(Err(e)) => return record_read_failed(hash, "journal_unreadable", e.to_string()),
        Err(e) => return record_read_failed(hash, "journal_unreadable", e.to_string()),
    };
    match found {
        Some((bytes, chain)) => found_record(hash, "evidence", json!({ "from": "journal" }), &bytes, chain),
        None => {
            let cannot = if truncated { vec!["evicted", "never_existed"] } else { vec!["never_existed"] };
            record_not_found(hash, "evidence", cannot, json!({
                "journal": { "attached": true, "records": records, "truncated_at_open": truncated },
            }), EVIDENCE_SCOPE)
        }
    }
}

/// An evidence frame's bytes and the chain's answer for it.
#[cfg(feature = "compliance")]
type FoundEvidence = (Vec<u8>, serde_json::Value);

/// The reference record in this node's own audit stream that cites `hash` as its `journal_sha256` — one in the
/// stream's verified segment if any is, so an unverified record cannot hide a genuine one — and whether it verifies.
#[cfg(feature = "compliance")]
fn chain_reference(tc: &TaskCtx, hash: &str) -> serde_json::Value {
    let read = super::audit::read_judged(tc, &tc.node_id);
    let records = read.judged.records;
    let linked: std::collections::HashSet<u64> = read.seg.linked.into_iter().collect();
    let cites = |j: &&crate::JudgedRecord| {
        j.signed.record.detail.as_deref().and_then(|d| serde_json::from_str::<serde_json::Value>(d).ok()).is_some_and(|v| {
            v["schema"] == super::action_evaluator::AE_REFERENCE_SCHEMA && v["journal_sha256"] == hash
        })
    };
    let citing: Vec<_> = records.iter().filter(cites).collect();
    let chosen = citing.iter().find(|j| j.standing.is_attested() && linked.contains(&j.signed.record.seq)).or_else(|| citing.first());
    match chosen {
        None => json!({ "state": "not_referenced" }),
        Some(j) => json!({
            "state": "referenced",
            "seq": j.signed.record.seq,
            "linked": linked.contains(&j.signed.record.seq),
            "standing": standing_json(&j.standing),
            "reference_content_hash": hex32(&j.signed.record.content_hash()),
            "citing_records": citing.len(),
        }),
    }
}
