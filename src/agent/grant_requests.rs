//! **A grant request, signed by the node that asked**: `grant/{holder}/{request}`. Any member can write there, so every reader goes by the
//! signature ([`at`], [`open`]): what does not verify is no request, and is counted.
//!
//! Three things are judged, in this order. The id names the node that asked ([`id`]), so no other node can put a second request beside one
//! under the same id. That node may ask for the holder: an agent's own node for the agent, and for a client a node that may speak for it
//! ([`gateway_caller::may_speak_for`]). And that node signed the record as it stands.
//!
//! What it does not do: say that the client asked. The gateway says so. And a member can still write over a request: an agent writes its
//! own again while it waits, and a client is told at its next read.

use super::{gateway_authority, gateway_caller, grant_refusals, TaskCtx};
use mycelium_core::{node_id::NodeId, sig};
use serde_json::Value;
use std::sync::atomic::Ordering;

/// The id of a request `node` makes: `{tick}-{node}-{tag}`. `tag` is this start's, so no earlier process made the same.
pub(crate) fn id(tick: u64, node: &NodeId, tag: &str) -> String {
    format!("{tick:016x}-{node}-{tag}")
}

/// Whether `request` is an id that `node` makes.
fn is_id_of(request: &str, node: &NodeId) -> bool {
    let after_tick = request.get(16..).and_then(|r| r.strip_prefix('-'));
    after_tick.and_then(|r| r.strip_prefix(node.to_string().as_str())).is_some_and(|r| r.starts_with('-'))
}

/// What the signature covers: the record without it, as RFC 8785 writes it. `None` for a number that form does not hold exactly.
fn payload(record: &Value) -> Option<Vec<u8>> {
    super::client_sig::canonical_json_exact(record).ok().map(String::into_bytes)
}

/// `record` as this node asks it: with `asked_by`, and its signature as `grant/request`; or why it cannot be signed.
pub(crate) fn signed(ctx: &TaskCtx, mut record: Value) -> Result<Vec<u8>, &'static str> {
    record["asked_by"] = gateway_caller::node_principal(&ctx.node_id).into();
    if let Some(fields) = record.as_object_mut() {
        fields.remove("sig");
    }
    let payload = payload(&record).ok_or("unsafe_integer: a number in it is past 2^53 - 1, which a signature does not hold exactly")?;
    let signed = gateway_caller::sign_as(ctx, &sig::domain::GRANT_REQUEST, &payload);
    record["sig"] = signed.ok_or("no_identity: a node signs what it asks for, and this one has no identity ([tls])")?.into();
    Ok(record.to_string().into_bytes())
}

/// The request in `bytes` at `base`, without its signature, if the node it names may ask it and signed it.
fn verified(ctx: &TaskCtx, base: &str, bytes: &[u8], mut record: Value) -> Option<Value> {
    let Value::String(carried) = record.as_object_mut()?.remove("sig")? else { return None };
    // The signed form writes `5` and `5.0` alike, so the signature does not tell them apart.
    record["expires_at_ms"].as_u64()?;
    let node: NodeId = record["asked_by"].as_str()?.strip_prefix("node:")?.parse().ok()?;
    let (holder, request) = (record["agent"].as_str()?, record["request"].as_str()?);
    let (segment, last) = base.strip_prefix("grant/")?.split_once('/')?;
    let its_own = last == request && gateway_authority::grant_holder_segment(holder) == segment && is_id_of(request, &node);
    if !its_own || !gateway_caller::may_speak_for(ctx, &node, holder) {
        return None;
    }
    let verdict = grant_refusals::verified_once(ctx, &ctx.grant_request_verdicts, &sig::domain::GRANT_REQUEST, (base, bytes), &node, || payload(&record), &carried);
    verdict.then_some(record)
}

/// [`verified`], counting what is not a request (`/stats` `grant_requests_unverified`, in reads).
fn read(ctx: &TaskCtx, base: &str, bytes: &[u8], record: Option<Value>) -> Option<Value> {
    let read = record.and_then(|r| verified(ctx, base, bytes, r));
    if read.is_none() {
        ctx.grant_requests_unverified.fetch_add(1, Ordering::Relaxed);
    }
    read
}

/// **The request at `base`, as the node that asked signed it**, lapsed or not.
pub(crate) fn at(ctx: &TaskCtx, base: &str) -> Option<Value> {
    let bytes = mycelium_core::ops::kv_get(ctx, base)?;
    read(ctx, base, &bytes, serde_json::from_slice(&bytes).ok())
}

/// The requests under `prefix` that stand: neither lapsed nor answered, by key. A lapsed one is passed over before its signature is
/// checked, and a checked one is checked again only when it or its node's keys change, so a member that fills the store costs one check
/// for each record it signs or pretends to, and none for one without a signature.
pub(crate) fn open(ctx: &TaskCtx, prefix: &str, now_ms: u64) -> Vec<(std::sync::Arc<str>, Value)> {
    let entries = crate::store::scan_kv_prefix(&ctx.kv_state, prefix);
    let issued: std::collections::HashSet<&str> = entries.iter().filter_map(|(k, _)| k.strip_suffix("/issued")).collect();
    entries
        .iter()
        .filter(|(k, _)| k.matches('/').count() == 2 && !issued.contains(k.as_ref()))
        .filter_map(|(k, bytes)| {
            let record: Option<Value> = serde_json::from_slice(bytes).ok();
            if record.as_ref().is_some_and(|r| r["expires_at_ms"].as_u64().is_some_and(|e| e <= now_ms)) {
                return None;
            }
            let record = read(ctx, k, bytes, record)?;
            (!grant_refusals::stands(ctx, k, now_ms)).then(|| (std::sync::Arc::clone(k), record))
        })
        .collect()
}

/// **An agent's own request, kept in the store while the agent waits**: another member can write over it or remove it, and the key that signed it
/// can be replaced.
pub(crate) struct Kept {
    base: String,
    record: Value,
    pace: super::grant_revocations::Pace,
    /// How often it was written again.
    pub(crate) times: u32,
}

impl Kept {
    /// `record` is the request at `base` as [`at`] reads it.
    pub(crate) fn new(base: String, record: Value) -> Self {
        Self { base, record, pace: Default::default(), times: 0 }
    }

    /// Write it again where it does not stand: at once, then at the pace a revocation is ([`super::grant_revocations::Pace`]), by the
    /// clock that is never set.
    pub(crate) fn look(&mut self, ctx: &TaskCtx) {
        let now_ms = mycelium_core::sim_seam::mono_now_ns() / 1_000_000;
        if at(ctx, &self.base).as_ref() == Some(&self.record) {
            self.pace.found_right(now_ms);
        } else if self.pace.wait(now_ms) == 0
            && let Ok(ours) = signed(ctx, self.record.clone())
        {
            let _ = mycelium_core::ops::kv_set_over(ctx, self.base.as_str().into(), ours.into());
            self.pace.written(now_ms);
            self.times += 1;
            tracing::warn!(key = %self.base, times = self.times, "this agent's grant request was no longer there as this node asked it: written again");
        }
    }
}

/// `record` changed, as the node that asked changes it itself.
#[cfg(all(test, feature = "compliance"))]
pub(crate) fn resigned(ctx: &TaskCtx, record: &Value) -> bytes::Bytes {
    signed(ctx, record.clone()).unwrap().into()
}

/// `record` as this node asks it for its own agent, under an id of its own, written; its key.
#[cfg(test)]
pub(crate) fn write_for_test(ctx: &std::sync::Arc<TaskCtx>, tick: u64, mut record: Value) -> Option<String> {
    let (agent, request) = (gateway_caller::node_principal(&ctx.node_id), id(tick, &ctx.node_id, "test"));
    let base = format!("grant/{agent}/{request}");
    (record["agent"], record["request"]) = (agent.into(), request.into());
    super::state_machine::write_owned_kv(ctx, &base, signed(ctx, record).ok()?);
    Some(base)
}

#[cfg(test)]
mod tests {
    /// **What a request signs is what the vectors state**, made without this code; the states are the record without its signature.
    #[test]
    fn a_requests_payload_is_the_vectors() {
        let file: serde_json::Value = serde_json::from_str(include_str!("../../tests/fixtures/sig-v3/grant__request.json")).unwrap();
        let vectors = file["vectors"].as_array().unwrap();
        assert!(!vectors.is_empty());
        for v in vectors {
            let hex: String = super::payload(&v["states"]).unwrap().iter().map(|b| format!("{b:02x}")).collect();
            assert_eq!(v["payload_hex"], hex.as_str());
        }
    }
}
