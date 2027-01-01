//! What crosses between a caller and the primary: the requests, their answers, and who answers them.
//!
//! RPC kinds are namespaced per tuple space — `tuple.{ns}.put` etc. — so two
//! `TupleSpace` instances with different namespaces can coexist on one agent
//! without sharing a handler channel. What two stores say to each other goes by `tuple.{ns}.store`, and is not here.
//!
//! Payloads are compact binary (length-prefixed fields), not JSON: items can
//! be megabytes and the internal RPC path must stay zero-inflation.
//! Base64/JSON appears only at the HTTP gateway boundary.

use bytes::Bytes;
use mycelium::NodeId;
use mycelium::item_ledger::caller::REACH;
use mycelium::item_ledger::{ItemId, ItemRef};
use std::sync::Arc;
use std::time::Duration;

use crate::queues::Item;
use crate::{Miss, TupleError, TupleSpace};

// ─── Status codes (first byte of every response) ────────────────────────────

const ST_OK: u8 = 0;
const ST_TIMEOUT: u8 = 1;
const ST_BACKPRESSURE: u8 = 2;
const ST_NOT_FOUND: u8 = 3;
/// And what it was, as text.
const ST_ERR: u8 = 4;
/// This node does not serve. Nothing was done. And the node that does, if it is known.
const ST_MOVED: u8 = 5;
/// Nothing was done: another change of the item is being written.
const ST_BUSY: u8 = 6;

pub(crate) fn rpc_kind(ns: &str, op: &str) -> Arc<str> {
    Arc::from(format!("tuple.{ns}.{op}"))
}

// ─── Requests ────────────────────────────────────────────────────────────────
// A name is `[u16 len][text]`, an item `[u128 id][u32 hop]`, and a payload the rest. Where there is a key, the operation says so.

const AT_BYTES: usize = 20;

fn put_name(buf: &mut Vec<u8>, name: &str) {
    buf.extend_from_slice(&(name.len() as u16).to_le_bytes());
    buf.extend_from_slice(name.as_bytes());
}

fn put_at(buf: &mut Vec<u8>, at: ItemRef) {
    buf.extend_from_slice(&at.id.to_u128().to_le_bytes());
    buf.extend_from_slice(&at.hop.to_le_bytes());
}

fn names(stage: &str, key: Option<&str>, more: usize) -> Vec<u8> {
    let mut buf = Vec::with_capacity(4 + stage.len() + key.map_or(0, str::len) + more);
    put_name(&mut buf, stage);
    if let Some(key) = key {
        put_name(&mut buf, key);
    }
    buf
}

pub(crate) fn enc_put_req(stage: &str, key: Option<&str>, payload: &Bytes) -> Bytes {
    let mut buf = names(stage, key, payload.len());
    buf.extend_from_slice(payload);
    buf.into()
}

pub(crate) fn enc_take_req(stage: &str, key: Option<&str>, timeout: Duration) -> Bytes {
    let mut buf = names(stage, key, 8);
    buf.extend_from_slice(&(timeout.as_millis() as u64).to_le_bytes());
    buf.into()
}

pub(crate) fn enc_complete_req(id: ItemRef, next_stage: &str, key: Option<&str>, payload: &Bytes) -> Bytes {
    let mut buf = Vec::with_capacity(AT_BYTES + 4 + next_stage.len() + key.map_or(0, str::len) + payload.len());
    put_at(&mut buf, id);
    put_name(&mut buf, next_stage);
    if let Some(key) = key {
        put_name(&mut buf, key);
    }
    buf.extend_from_slice(payload);
    buf.into()
}

pub(crate) fn enc_ack_req(id: ItemRef) -> Bytes {
    let mut buf = Vec::with_capacity(AT_BYTES);
    put_at(&mut buf, id);
    buf.into()
}

pub(crate) fn enc_depth_req(stage: Option<&str>) -> Bytes {
    names(stage.unwrap_or_default(), None, 0).into()
}

fn take_name(p: &mut Bytes) -> Option<Arc<str>> {
    let len = usize::from(u16::from_le_bytes(*p.first_chunk()?));
    let name = std::str::from_utf8(p.get(2..2 + len)?).ok()?.into();
    *p = p.slice(2 + len..);
    Some(name)
}

fn take_at(p: &mut Bytes) -> Option<ItemRef> {
    let id = ItemId::from_u128(u128::from_le_bytes(*p.first_chunk()?))?;
    let hop = u32::from_le_bytes(p.get(16..AT_BYTES)?.try_into().ok()?);
    *p = p.slice(AT_BYTES..);
    Some(ItemRef { id, hop })
}

/// The stage, the key where the operation has one, and what follows.
fn read_names(mut p: Bytes, keyed: bool) -> Option<(Arc<str>, Option<Arc<str>>, Bytes)> {
    let stage = take_name(&mut p)?;
    let key = if keyed { Some(take_name(&mut p)?) } else { None };
    Some((stage, key, p))
}

/// The stage a take or keyed take request names, for the take door's resource (adopter-surface Y11): a raw gateway
/// call of the kind is decided on `tuple:{ns}/{stage}`, as the take door is. `None` for a payload that is not a take.
pub(crate) fn stage_of(p: &[u8]) -> Option<Arc<str>> {
    take_name(&mut Bytes::copy_from_slice(p))
}

// ─── Answers ─────────────────────────────────────────────────────────────────

/// `[status][item]`
pub(crate) fn dec_id_resp(resp: &Bytes) -> Result<ItemRef, Miss> {
    match status_of(resp)? {
        ST_OK => take_at(&mut resp.slice(1..)).ok_or_else(|| malformed("id response").into()),
        other => Err(missed(other, resp)),
    }
}

/// `[status][item][payload…]`
pub(crate) fn dec_take_resp(resp: &Bytes) -> Result<(ItemRef, Bytes), Miss> {
    match status_of(resp)? {
        ST_OK => {
            let mut rest = resp.slice(1..);
            let at = take_at(&mut rest).ok_or_else(|| malformed("take response"))?;
            Ok((at, rest))
        }
        other => Err(missed(other, resp)),
    }
}

pub(crate) fn dec_unit_resp(resp: &Bytes) -> Result<(), Miss> {
    match status_of(resp)? {
        ST_OK => Ok(()),
        other => Err(missed(other, resp)),
    }
}

/// `[status][u32 count] × ([u16 len][stage][u32 depth][u32 waiters][u32 inflight])`
pub(crate) fn dec_depth_resp(resp: &Bytes) -> Result<Vec<crate::TupleDepth>, Miss> {
    if status_of(resp)? != ST_OK {
        return Err(missed(resp[0], resp));
    }
    let mut out = Vec::new();
    let data = &resp[1..];
    let count = u32::from_le_bytes(
        data.get(..4)
            .and_then(|s| s.try_into().ok())
            .ok_or_else(|| malformed("depth response"))?,
    );
    let mut p = 4usize;
    for _ in 0..count {
        let len = u16::from_le_bytes(
            data.get(p..p + 2)
                .and_then(|s| s.try_into().ok())
                .ok_or_else(|| malformed("depth entry"))?,
        ) as usize;
        p += 2;
        let stage = std::str::from_utf8(
            data.get(p..p + len).ok_or_else(|| malformed("depth stage"))?,
        )
        .map_err(|_| malformed("depth stage utf8"))?;
        p += len;
        let next_u32 = |p: &mut usize| -> Result<u32, TupleError> {
            let v = u32::from_le_bytes(
                data.get(*p..*p + 4)
                    .and_then(|s| s.try_into().ok())
                    .ok_or_else(|| malformed("depth field"))?,
            );
            *p += 4;
            Ok(v)
        };
        let depth = next_u32(&mut p)?;
        let waiters = next_u32(&mut p)?;
        let inflight = next_u32(&mut p)?;
        out.push(crate::TupleDepth {
            stage: Arc::from(stage),
            depth,
            waiters,
            inflight,
        });
    }
    Ok(out)
}

fn status_of(resp: &Bytes) -> Result<u8, TupleError> {
    resp.first().copied().ok_or_else(|| malformed("empty response"))
}

fn missed(status: u8, resp: &Bytes) -> Miss {
    let text = || std::str::from_utf8(&resp[1..]).unwrap_or_default();
    match status {
        ST_MOVED => Miss::Moved(text().parse::<NodeId>().ok()),
        ST_BUSY => Miss::Busy,
        ST_TIMEOUT => TupleError::Timeout.into(),
        ST_NOT_FOUND => TupleError::NotFound.into(),
        ST_BACKPRESSURE => {
            let retry_after_ms = resp.get(1..9).and_then(|s| <[u8; 8]>::try_from(s).ok()).map_or(500, u64::from_le_bytes);
            TupleError::Backpressure { retry_after_ms }.into()
        }
        _ => TupleError::Rpc(format!("the primary answered with an error: {}", text())).into(),
    }
}

fn malformed(what: &str) -> TupleError {
    TupleError::Rpc(format!("malformed {what}"))
}

fn item_resp(done: Result<(ItemRef, Bytes), Miss>) -> Vec<u8> {
    match done {
        Ok((at, payload)) => {
            let mut buf = Vec::with_capacity(1 + AT_BYTES + payload.len());
            buf.push(ST_OK);
            put_at(&mut buf, at);
            buf.extend_from_slice(&payload);
            buf
        }
        Err(e) => miss_resp(e),
    }
}

fn miss_resp(e: Miss) -> Vec<u8> {
    let with = |status: u8, rest: &[u8]| [&[status], rest].concat();
    match e {
        Miss::Moved(node) => with(ST_MOVED, node.map(|n| n.to_string()).unwrap_or_default().as_bytes()),
        Miss::Busy => vec![ST_BUSY],
        Miss::Error(TupleError::Backpressure { retry_after_ms }) => with(ST_BACKPRESSURE, &retry_after_ms.to_le_bytes()),
        Miss::Error(TupleError::NotFound) => vec![ST_NOT_FOUND],
        Miss::Error(TupleError::Timeout) => vec![ST_TIMEOUT],
        Miss::Error(e) => with(ST_ERR, e.to_string().as_bytes()),
    }
}

fn depth_resp(depths: &[crate::TupleDepth]) -> Vec<u8> {
    let mut buf = vec![ST_OK];
    buf.extend_from_slice(&(depths.len() as u32).to_le_bytes());
    for d in depths {
        put_name(&mut buf, &d.stage);
        for n in [d.depth, d.waiters, d.inflight] {
            buf.extend_from_slice(&n.to_le_bytes());
        }
    }
    buf
}

// ─── The primary's side ──────────────────────────────────────────────────────

/// Upper bound on a single parked take. Workers needing longer should re-call;
/// this keeps a forgotten handler task from parking forever.
const MAX_TAKE_PARK: Duration = Duration::from_secs(600);

/// What a node with a store answers. On one that does not serve, where to go instead. Each ends when the agent shuts down.
pub(crate) fn spawn_handlers(ts: &Arc<TupleSpace>) -> Vec<tokio::task::JoinHandle<()>> {
    let ns = ts.namespace();
    // Each name is written out in its call, where the raw-route test reads it.
    let changes = [(rpc_kind(ns, "put"), "put"), (rpc_kind(ns, "put_keyed"), "put_keyed"), (rpc_kind(ns, "complete"), "complete"), (rpc_kind(ns, "complete_keyed"), "complete_keyed"), (rpc_kind(ns, "ack"), "ack"), (rpc_kind(ns, "depth"), "depth"), (rpc_kind(ns, "reach"), REACH)];
    let takes = [(rpc_kind(ns, "take"), false), (rpc_kind(ns, "take_by_key"), true)];
    let mut handles = Vec::new();
    for (kind, op) in changes {
        let (me, mut rx) = (Arc::clone(ts), ts.agent().service().rpc_rx(kind));
        // One at a time: the order of one producer's puts is the order in the lane.
        handles.push(tokio::spawn(async move {
            while let Some(req) = rx.recv().await {
                let reply = answer(&me, op, req.payload());
                me.agent().service().rpc_respond(&req, Bytes::from(reply));
            }
        }));
    }
    for (kind, keyed) in takes {
        let (me, mut rx) = (Arc::clone(ts), ts.agent().service().rpc_rx(kind));
        // A take parks: a task for each.
        handles.push(tokio::spawn(async move {
            while let Some(req) = rx.recv().await {
                let me = Arc::clone(&me);
                tokio::spawn(async move {
                    let reply = match read_names(req.payload(), keyed) {
                        Some((stage, key, rest)) if rest.len() == 8 => {
                            let park = Duration::from_millis(u64::from_le_bytes(rest[..8].try_into().unwrap_or_default())).min(MAX_TAKE_PARK);
                            item_resp(match me.local() {
                                Some(local) => me.serve_take(&local, &stage, key.as_deref(), park, req.sender()).await,
                                None => Err(Miss::Moved(None)),
                            })
                        }
                        _ => miss_resp(malformed("request").into()),
                    };
                    me.agent().service().rpc_respond(&req, Bytes::from(reply));
                });
            }
        }));
    }
    handles
}

fn answer(ts: &TupleSpace, op: &str, mut p: Bytes) -> Vec<u8> {
    let Some(local) = ts.local() else { return miss_resp(Miss::Moved(None)) };
    let done = (|| {
        Some(match op {
            "put" | "put_keyed" => {
                let (stage, key, payload) = read_names(p, op == "put_keyed")?;
                item_resp(ts.serve_put(&local, Item::new(&stage, key.as_deref(), payload)).map(|at| (at, Bytes::new())))
            }
            "complete" | "complete_keyed" => {
                let at = take_at(&mut p)?;
                let (stage, key, payload) = read_names(p, op == "complete_keyed")?;
                item_resp(ts.serve_complete(&local, at, Item::new(&stage, key.as_deref(), payload)).map(|at| (at, Bytes::new())))
            }
            "ack" => {
                let at = take_at(&mut p).filter(|_| p.is_empty())?;
                ts.serve_ack(&local, at).map_or_else(miss_resp, |()| vec![ST_OK])
            }
            REACH => vec![ST_OK],
            _ => {
                let stage = take_name(&mut p)?;
                match ts.open_depth(&local, Some(&*stage).filter(|s| !s.is_empty())) {
                    Ok(depths) => depth_resp(&depths),
                    Err(e) => miss_resp(e),
                }
            }
        })
    })();
    done.unwrap_or_else(|| miss_resp(malformed("request").into()))
}

/// External review 2026-10-31, F1 (plan row R1): every operation this space serves as an RPC kind is mapped by the
/// gateway's raw-route gate (`mycelium::companion_kind_scope`) to the scope the space's own route requires. The
/// operations are read from this crate's source — the literal in each `rpc_kind(…, "op")` call, which every
/// `rpc_rx` registration and `rpc_call` here carries — rather than listed a second time, so a verb registered or
/// called here is checked against the table without anyone remembering to. Which verbs are reads (`depth`) is this test's own statement, matching the
/// space's route table in `http.rs`; a new read verb needs adding here and in the core table both. Doc-comment lines
/// are skipped so the scan reads code, not prose (#714's review, round 2).
#[cfg(test)]
mod raw_route_scope_tests {
    fn ops_in(src: &str) -> Vec<String> {
        let src = src.lines().filter(|l| !l.trim_start().starts_with("///")).collect::<Vec<_>>().join("\n");
        src.match_indices("rpc_kind(")
            .filter_map(|(i, _)| {
                let rest = &src[i..];
                let close = rest.find(')')?;
                let args = &rest[..close];
                let q1 = args.rfind('"')?;
                let q0 = args[..q1].rfind('"')?;
                Some(args[q0 + 1..q1].to_string())
            })
            .collect()
    }

    /// The operations that this crate calls: `self.call(node, "op", …)`, and where a key decides, the two in the line before.
    fn ops_called(src: &str) -> Vec<String> {
        let quoted = |s: &str| s.split('"').skip(1).step_by(2).map(String::from).collect::<Vec<_>>();
        src.lines().filter(|l| l.contains("self.call(node, \"") || l.contains("let op = if")).flat_map(quoted).collect()
    }

    #[test]
    fn every_served_operation_maps_to_the_spaces_own_scope() {
        let mut ops = ops_in(include_str!("rpc.rs"));
        ops.extend(ops_in(include_str!("lib.rs")));
        ops.extend(ops_called(include_str!("lib.rs")));
        ops.sort();
        ops.dedup();
        assert!(ops.len() >= 8, "the scan found too few operations: {ops:?}");
        for op in &ops {
            let kind = super::rpc_kind("ns", op);
            let expected = if matches!(op.as_str(), "depth" | "reach") { "tuple:read" } else { "tuple:write" };
            assert_eq!(mycelium::companion_kind_scope(&kind), Some(expected), "{kind}");
        }
    }
}
