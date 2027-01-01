//! The raw KV routes: get / set / delete / keys / quorum, and the gossip write they share.

use super::*;

// ── KV gateway handlers ───────────────────────────────────────────────────────

#[derive(Deserialize)]
pub(super) struct KvKeyQuery { pub(super) key: String }

/// `GET /gateway/kv?key=K` — read a single KV entry.
///
/// Returns `{"found": true, "value_b64": "…"}` or `{"found": false}`. Application keys only, as the write doors:
/// a key in a namespace the substrate or a companion owns is `403 protected_key` whatever the scopes, naming the
/// route that reads it ([`refuse_protected_key_read`]) — until 2026-11-12 a `kv:read` token read every one of
/// them here: a grant record, the audit chain, a mailbox entry.
pub(super) async fn gw_kv_get(
    Query(q):   Query<KvKeyQuery>,
    State(ctx): State<Arc<HttpCtx>>,
) -> impl IntoResponse {
    if let Some(refused) = refuse_protected_key_read(&q.key) {
        return refused;
    }
    match ctx.agent_ctx.kv_state.store.pin().get(q.key.as_str()).and_then(|e| e.data.clone()) {
        Some(bytes) => {
            use base64::Engine as _;
            let v = base64::engine::general_purpose::STANDARD.encode(&bytes);
            Json(json!({ "found": true, "value_b64": v })).into_response()
        }
        None => Json(json!({ "found": false })).into_response(),
    }
}

/// `POST /gateway/kv` — write a KV entry.
///
/// Body: `{"key": "…", "value_b64": "…"}`. Returns `{"ok": true, "operation_id", "application", "local_durability",
/// "local_durability_error"?}` — the write's **receipt** (rung 1 as `application` — `applied`, `already_current` or
/// `superseded`, since ER43; rung 2 as
/// `local_durability`, the same vocabulary the consensus commits and the SDKs carry). Until
/// 2026-09-26 the route discarded the receipt and answered a bare `{"ok": true}`, so an HTTP or SDK
/// client could not learn rung 2 for an ordinary set (doc-coverage run 17). Additive: `ok` is
/// unchanged.
///
/// A write this node's store refuses at its live-entry cap is `507 store_full` ([`store_full`], ER43) — never `200`.
pub(super) async fn gw_kv_set(
    State(ctx): State<Arc<HttpCtx>>,
    headers: axum::http::HeaderMap,
    Json(body):  Json<serde_json::Value>,
) -> impl IntoResponse {
    use base64::Engine as _;
    super::mcp_bridge::note_misplaced_causal_headers(&ctx.agent_ctx, &headers, "kv");

    let key = match body["key"].as_str() {
        Some(k) => Arc::from(k),
        None    => return (StatusCode::BAD_REQUEST, Json(json!({"error":"missing key"}))).into_response(),
    };
    if let Some(refused) = refuse_protected_key(&key) {
        return refused;
    }
    // A write must say what it writes. Until 2026-09-24 a missing `value_b64` silently wrote an
    // EMPTY value and answered `{"ok": true}` — so a misspelled field name erased a key and
    // reported success. The overlay test helper had been sending `value` since it was written, and
    // every sentinel it ever wrote was empty; nothing noticed, because the check that consumed them
    // only counted keys. An explicitly empty value is legitimate (`"value_b64": ""`); an *omitted*
    // one must not become one. Tombstoning has its own verb (`DELETE`), so silent-empty had no
    // legitimate caller.
    let value = match body.get("value_b64") {
        Some(serde_json::Value::String(b64)) => {
            match base64::engine::general_purpose::STANDARD.decode(b64) {
                Ok(v)  => Bytes::from(v),
                Err(_) => return (StatusCode::BAD_REQUEST,
                                  Json(json!({"error":"invalid base64 in 'value_b64'"}))).into_response(),
            }
        }
        Some(_) => return (StatusCode::BAD_REQUEST,
                           Json(json!({"error":"'value_b64' must be a base64 string"}))).into_response(),
        None    => return (StatusCode::BAD_REQUEST,
                           Json(json!({"error":"missing 'value_b64' (use \"\" for an empty value, or DELETE to tombstone)"}))).into_response(),
    };

    // X4: the write's causal fields, `correlation` and `parent` at the body's top level (this route has no `_meta`),
    // validated by the one rule and echoed on the receipt; malformed is 400, never corrected.
    let causal = match crate::agent::causal::causal_fields(&json!({ "_meta": { "correlation": body.get("correlation"), "parent": body.get("parent") } })) {
        Ok(c) => c,
        Err(e) => return (StatusCode::BAD_REQUEST, Json(json!({"error": e.to_string().replace("_meta.", "")}))).into_response(),
    };

    let tc = Arc::clone(&ctx.agent_ctx);
    let op = mycelium_core::receipt::OperationId::generate(&tc.node_id);
    let attempt = mycelium_core::receipt::AttemptId::fresh(&op);
    let op_id = op.to_string();
    match mycelium_core::ops::kv_set_with_receipt(&tc, op, attempt, key, value, None).await {
        Ok(r) => {
            let r = r.with_causal(causal.correlation, causal.parent);
            let mut body = json!({
                "ok": true,
                "operation_id": r.operation_id.to_string(),
                "application": r.application.tag(),
                "local_durability": r.local_durability.tag(),
            });
            if let Some(c) = &r.correlation { body["correlation"] = json!(c); }
            if let Some(p) = &r.parent { body["parent"] = json!(p); }
            if let Some((field, why)) = r.local_durability.json_explanation() {
                body[field] = json!(why);
            }
            Json(body).into_response()
        }
        Err(e @ mycelium_core::receipt::ReceiptError::StoreFull { .. }) => store_full(Some(&op_id), &e),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR,
                   Json(json!({ "ok": false, "error": e.to_string() }))).into_response(),
    }
}

/// `507 store_full` — the answer every KV write door gives a write this node's own store refused at its live-entry
/// cap (engineering review ER43): rung 1 by name (`application: refused`) and no `local_durability`, since nothing was
/// handed to the WAL or gossiped. Until 2026-11-30 the doors answered `200 {"ok": true}` for it. `operation_id` is
/// the receipt path's operation, where the door made one; a door that mints none names none (ER43's review, nit).
pub(super) fn store_full(operation_id: Option<&str>, e: &mycelium_core::receipt::ReceiptError) -> axum::response::Response {
    let mut body = json!({
        "ok": false,
        "error": "store_full",
        "application": mycelium_core::receipt::LocalApplication::Refused.tag(),
        "detail": e.to_string(),
    });
    if let Some(op) = operation_id {
        body["operation_id"] = json!(op);
    }
    (StatusCode::INSUFFICIENT_STORAGE, Json(body)).into_response()
}

/// `DELETE /gateway/kv?key=K` — tombstone a KV entry.
///
/// Returns `{"ok": true}`.
pub(super) async fn gw_kv_delete(
    Query(q):   Query<KvKeyQuery>,
    State(ctx): State<Arc<HttpCtx>>,
) -> impl IntoResponse {
    if let Some(refused) = refuse_protected_key(&q.key) {
        return refused;
    }
    kv_write(&ctx.agent_ctx, Arc::from(q.key.as_str()), Bytes::new(), true);
    Json(json!({ "ok": true })).into_response()
}

#[derive(Deserialize)]
pub(super) struct KvKeysQuery { prefix: Option<String> }

/// `GET /gateway/kv/keys?prefix=P` — list live KV keys, optionally filtered by prefix.
///
/// Returns `{"keys": ["key1", "key2", …]}` — names, never values. The names of the namespaces
/// `OWNED_KV_PREFIXES` marks `names_hidden` (grants, mailboxes, the audit chain and its checkpoints, client certificates, mandates,
/// rights, schedules) are **left out** of every listing, and a `prefix` inside one of them is `403 protected_key`, naming
/// the route that reads it; the other owned namespaces' names stay listed (the Ops Console's namespace map and
/// its `grp/` and `sys/identity` panels read them).
pub(super) async fn gw_kv_keys(
    Query(q):   Query<KvKeysQuery>,
    State(ctx): State<Arc<HttpCtx>>,
) -> impl IntoResponse {
    if let Some(refused) = q.prefix.as_deref().and_then(refuse_hidden_prefix) {
        return refused;
    }
    let keys: Vec<String> = if let Some(ref pfx) = q.prefix {
        crate::store::scan_kv_prefix(&ctx.agent_ctx.kv_state, pfx.as_str())
            .into_iter()
            .filter(|(k, _)| !raw_kv_name_hidden(k))
            .map(|(k, _)| k.as_ref().to_string())
            .collect()
    } else {
        ctx.agent_ctx.kv_state.store.pin()
            .iter()
            .filter(|(k, v)| v.data.is_some() && !raw_kv_name_hidden(k))
            .map(|(k, _)| k.as_ref().to_string())
            .collect()
    };
    Json(json!({ "keys": keys })).into_response()
}

/// `POST /gateway/kv/quorum` — write + wait for peer acknowledgements.
///
/// Since item 1 PR 4b this route **asks** each peer whether it holds the operation, rather than
/// watching the gossip stream for evidence the substrate cannot carry (`contracts-receipts.md`
/// §1a — before 4b it timed out however widely the write spread). `acks_received` counts peers that
/// answered *persisted*: their store holds this exact stamp and content and their WAL `fdatasync`
/// returned `Ok`, so they hold it across their own restart.
///
/// On timeout, `unknown_peers` counts those that did not answer *persisted* — **unknown, never
/// "did not persist"**. A peer may be unreachable, mid-restart, on a build without the handler, or
/// already holding a newer value for the key. The write itself is applied and gossiped either way,
/// so a timeout here never means the value was not written.
///
/// Request body:
/// ```json
/// { "key": "...", "value_b64": "<base64>", "min_acks": 2, "timeout_secs": 5.0 }
/// ```
/// Success, as soon as `min_acks` peers have answered: `{ "ok": true, "acks_received": 2, "application": "applied" }`, at least `min_acks`.
///
/// Timeout: `{ "ok": false, "error": "timeout", "application": "applied", "acks_received": 0, "unknown_peers": 3,
/// "peers_without_persistence": 1, "detail": "…" }` (`application`, rung 1 at this node, since ER43's review; `detail` says that the write stands).
///
/// `"error": "too_few_replicas"`, with the same fields, where waiting longer in this call would not help: for a second, or at the timeout, this node has known fewer
/// than `min_acks` peers that could answer so. `unknown_peers` counts those without `[persistence]` too. A peer whose
/// log has failed is not one of them: it may be mended, and is asked again until the timeout.
/// `{ "ok": false, "error": "superseded", "application": "superseded", "acks_received": 0, "detail": "…" }` at once, at any `min_acks`, where a
/// newer value stood at the key already. One that comes while the peers are asked changes nothing: the write held when it was made.
///
/// A write the store refuses at its live-entry cap, at any `min_acks`: `507 store_full` ([`store_full`], ER43).
#[derive(Deserialize)]
pub(super) struct KvQuorumBody {
    key:         String,
    #[serde(default)]
    value_b64:   String,
    min_acks:    usize,
    #[serde(default = "default_quorum_timeout")]
    timeout_secs: f64,
}

pub(super) fn default_quorum_timeout() -> f64 { 5.0 }

pub(super) async fn gw_kv_quorum(
    State(ctx): State<Arc<HttpCtx>>,
    Json(body): Json<KvQuorumBody>,
) -> impl IntoResponse {
    use base64::Engine as _;

    if let Some(refused) = refuse_protected_key(&body.key) {
        return refused;
    }
    let value = match base64::engine::general_purpose::STANDARD.decode(&body.value_b64) {
        Ok(v)  => Bytes::from(v),
        Err(_) => return (StatusCode::BAD_REQUEST,
            Json(json!({ "error": "invalid base64" }))).into_response(),
    };

    let key: Arc<str> = Arc::from(body.key.as_str());
    // `try_from_secs_f64`, NOT `from_secs_f64`: the latter PANICS on a negative, non-finite, or
    // over-large value. `timeout_secs` is an untrusted client `f64`, and with `panic = "abort"` in
    // the release profile a panic aborts the whole node — so `{"timeout_secs":-1}` on the (default
    // loopback-open) gateway was an unauthenticated single-request node kill (audit 2026-07-15 pass 2).
    let timeout = match Duration::try_from_secs_f64(body.timeout_secs) {
        Ok(d)  => d,
        Err(_) => return (StatusCode::BAD_REQUEST,
            Json(json!({ "error": "timeout_secs must be a finite, non-negative number" }))).into_response(),
    };
    let tc             = Arc::clone(&ctx.agent_ctx);

    if body.min_acks == 0 {
        // ER43: the store's refusal is read here too — this path answered `{"ok": true}` for it.
        let application = kv_write(&tc, Arc::clone(&key), value, false).1;
        if application == Some(mycelium_core::receipt::LocalApplication::Refused) {
            let e = mycelium_core::receipt::ReceiptError::StoreFull { key, cap: tc.kv_state.max_store_entries };
            return store_full(None, &e);
        }
        if application == Some(mycelium_core::receipt::LocalApplication::Superseded) { return lost_to_a_newer_value(); }
        // ER43's review, M4: rung 1 named on the 200, as `POST /gateway/kv` names it.
        let mut answer = json!({ "ok": true, "acks_received": 0 });
        if let Some(a) = application {
            answer["application"] = json!(a.tag());
        }
        return Json(answer).into_response();
    }

    // Item 1 PR 4b: write, then **ask** the peers. The previous implementation installed a
    // tracker and watched the gossip stream for evidence of its own write, which this substrate
    // cannot carry (contracts-receipts.md §1a), so it timed out however widely the write spread.
    let op = mycelium_core::receipt::OperationId::generate(&tc.node_id);
    let attempt = mycelium_core::receipt::AttemptId::fresh(&op);
    let op_id = op.to_string();
    let receipt = match mycelium_core::ops::kv_set_with_receipt(
        &tc, op, attempt, Arc::clone(&key), value, None,
    ).await {
        Ok(r) => r,
        Err(e @ mycelium_core::receipt::ReceiptError::StoreFull { .. }) => return store_full(Some(&op_id), &e),
        Err(e) => return (StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "ok": false, "error": e.to_string() }))).into_response(),
    };
    // No question to anybody: a peer that has not heard of the newer value would say that it holds this one, and that says nothing of what is read.
    if !receipt.application.is_current() { return lost_to_a_newer_value(); }
    let replica = super::replica_sync::ask(
        &tc,
        super::replica_sync::Query {
            stamp: receipt.stamp,
            content_hash: receipt.content_hash,
            key: Arc::clone(&key),
        },
        timeout,
        Some(body.min_acks),
    )
    .await;
    let acks = replica.sync.persisted_by.len();
    if acks >= body.min_acks {
        return Json(json!({ "ok": true, "acks_received": acks, "application": receipt.application.tag() })).into_response();
    }
    let (error, why) = if replica.too_few {
        ("too_few_replicas", "this node knows fewer peers than min_acks that could hold the write on disk")
    } else {
        ("timeout", "fewer peers than min_acks said in time that they hold the write on disk")
    };
    Json(json!({
        "ok": false,
        "error": error,
        "detail": format!("the write stands at this node and is gossiped on, so it is not to be sent again; {why}"),
        "application": receipt.application.tag(),
        "acks_received": acks,
        // Peers that did not answer "persisted" — unknown, never "did not persist".
        "unknown_peers": replica.sync.missing.len(),
        "peers_without_persistence": replica.without_persistence,
    })).into_response()
}

/// The answer to a write with `min_acks` that found a newer value at its key: not `ok`, whatever number was asked for.
fn lost_to_a_newer_value() -> Response {
    Json(json!({
        "ok": false,
        "error": "superseded",
        "detail": "a newer value stands at the key, so this write is not the one that is read and nobody was asked about it; sending the same again helps only if this value is still wanted",
        "application": mycelium_core::receipt::LocalApplication::Superseded.tag(),
        "acks_received": 0,
    })).into_response()
}

/// Applies a KV write (set or delete) and fans out to gossip peers: `(queued, application)`. A write the store
/// refused at its live-entry cap is neither appended nor gossiped (ER43): `(false, Some(Refused))`.
pub(super) fn kv_write(ctx: &Arc<TaskCtx>, key: Arc<str>, value: Bytes, tombstone: bool) -> (bool, Option<mycelium_core::receipt::LocalApplication>) {
    use crate::framing::{dispatch_gossip_try_send, make_gossip_update, ForwardHint};
    use crate::store::apply_and_notify_reporting;
    let update = make_gossip_update(&ctx.node_id, ctx.default_ttl, key, value, tombstone, &ctx.hlc);
    let application = apply_and_notify_reporting(&ctx.kv_state, &update); // apply, then persist (persistence.rs invariant 1)
    if application == mycelium_core::receipt::LocalApplication::Refused {
        return (false, Some(application));
    }
    mycelium_core::ops::count_local_write(tombstone);
    if let Some(wal) = ctx.wal.get() {
        wal.append_try(crate::framing::sync_entry_from(&update));
    }
    let queued = dispatch_gossip_try_send(
        &ctx.gossip_txs,
        crate::framing::local_kv_wire_msg(ctx, update),
        ctx.node_id.id_hash(),
        ForwardHint::All,
        &ctx.kv_state.dropped_frames,
    );
    (queued, Some(application))
}
