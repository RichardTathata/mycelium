//! What crosses between a caller and the primary: the requests, their answers, and who answers them.
//!
//! Kinds are namespaced per board — `blackboard.{ns}.{op}` — so two boards on one agent never share
//! a handler channel. What two stores say to each other goes by `blackboard.{ns}.store`, and is not here. Payloads are compact
//! length-prefixed binary; base64/JSON appears only at the HTTP gateway boundary.

use bytes::Bytes;
use mycelium::NodeId;
use mycelium::item_ledger::ItemId;
use mycelium::item_ledger::caller::REACH;
use std::collections::BTreeMap;
use std::sync::Arc;

use crate::facts::{Content, Facts};
use crate::{AttrMatch, Blackboard, BlackboardError, BoardDepth, ClaimId, Claimed, Fact, Miss, Predicate};

const ST_OK: u8 = 0;
/// `[available u64][high_watermark u64]`
const ST_BACKPRESSURE: u8 = 2;
const ST_NOT_FOUND: u8 = 3;
/// And what it was, as text.
const ST_ERR: u8 = 4;
/// This node does not serve. Nothing was done. And the node that does, if it is known.
const ST_MOVED: u8 = 5;
/// Nothing was done: another change of the fact is being written.
const ST_BUSY: u8 = 6;
/// The facts that match do not fit one message.
const ST_TOO_LARGE: u8 = 7;

/// What an answer may take.
const LARGEST_ANSWER: usize = mycelium::MAX_FRAME_BYTES - FRAME_HEADROOM;

/// Room kept in a frame for what travels around an answer.
const FRAME_HEADROOM: usize = 64 * 1024;

pub(crate) fn rpc_kind(ns: &str, op: &str) -> Arc<str> {
    Arc::from(format!("blackboard.{ns}.{op}"))
}

// ── Primitive codecs ─────────────────────────────────────────────────────────

fn put_str(buf: &mut Vec<u8>, s: &str) {
    buf.extend_from_slice(&(s.len() as u16).to_le_bytes());
    buf.extend_from_slice(s.as_bytes());
}
fn get_str(p: &[u8], off: &mut usize) -> Option<String> {
    let len = u16::from_le_bytes(p.get(*off..*off + 2)?.try_into().ok()?) as usize;
    *off += 2;
    let s = std::str::from_utf8(p.get(*off..*off + len)?).ok()?.to_string();
    *off += len;
    Some(s)
}
fn put_payload(buf: &mut Vec<u8>, b: &[u8]) {
    buf.extend_from_slice(&(b.len() as u32).to_le_bytes());
    buf.extend_from_slice(b);
}
fn get_payload(p: &[u8], off: &mut usize) -> Option<Bytes> {
    let len = u32::from_le_bytes(p.get(*off..*off + 4)?.try_into().ok()?) as usize;
    *off += 4;
    let b = Bytes::copy_from_slice(p.get(*off..*off + len)?);
    *off += len;
    Some(b)
}
fn put_attrs(buf: &mut Vec<u8>, attrs: &BTreeMap<String, String>) {
    buf.extend_from_slice(&(attrs.len() as u16).to_le_bytes());
    for (k, v) in attrs {
        put_str(buf, k);
        put_str(buf, v);
    }
}
fn get_attrs(p: &[u8], off: &mut usize) -> Option<BTreeMap<String, String>> {
    let n = u16::from_le_bytes(p.get(*off..*off + 2)?.try_into().ok()?) as usize;
    *off += 2;
    let mut m = BTreeMap::new();
    for _ in 0..n {
        let k = get_str(p, off)?;
        let v = get_str(p, off)?;
        m.insert(k, v);
    }
    Some(m)
}
/// One entry per constraint (ER29: a key may carry several).
fn put_predicate(buf: &mut Vec<u8>, pred: &Predicate) {
    buf.extend_from_slice(&(pred.len() as u16).to_le_bytes());
    for (k, m) in pred.constraints() {
        put_str(buf, k);
        match m {
            AttrMatch::Present => buf.push(0),
            AttrMatch::Equals(v) => {
                buf.push(1);
                put_str(buf, v);
            }
        }
    }
}
fn get_predicate(p: &[u8], off: &mut usize) -> Option<Predicate> {
    let n = u16::from_le_bytes(p.get(*off..*off + 2)?.try_into().ok()?) as usize;
    *off += 2;
    let mut pred = Predicate::new();
    for _ in 0..n {
        let k = get_str(p, off)?;
        let kind = *p.get(*off)?;
        *off += 1;
        match kind {
            0 => pred = pred.present(k),
            1 => {
                let v = get_str(p, off)?;
                pred = pred.eq(k, v);
            }
            _ => return None,
        }
    }
    Some(pred)
}
/// Each string is written behind a 16-bit length, in the log and on the wire, and their number as 16 bits: past either, the
/// bytes that follow are misread (#1180).
fn check_field(what: &'static str, size: usize) -> Result<(), BlackboardError> {
    let limit = usize::from(u16::MAX);
    if size > limit { Err(BlackboardError::AttributesTooLong { what, size, limit }) } else { Ok(()) }
}

pub(crate) fn check_attributes(attributes: &BTreeMap<String, String>) -> Result<(), BlackboardError> {
    check_field("number of attributes", attributes.len())?;
    attributes.iter().try_for_each(|(k, v)| {
        check_field("attribute name, in bytes", k.len())?;
        check_field("attribute value, in bytes", v.len())
    })
}

pub(crate) fn check_predicate(pred: &Predicate) -> Result<(), BlackboardError> {
    check_field("number of constraints", pred.len())?;
    pred.constraints().try_for_each(|(k, m)| {
        check_field("attribute name, in bytes", k.len())?;
        match m {
            AttrMatch::Equals(v) => check_field("attribute value, in bytes", v.len()),
            AttrMatch::Present => Ok(()),
        }
    })
}

#[cfg(test)]
pub(crate) fn predicate_round_trip(pred: &Predicate) -> Option<Predicate> {
    whole(&enc_predicate_req(pred), get_predicate)
}

// ── Facts ────────────────────────────────────────────────────────────────────

fn put_fact(buf: &mut Vec<u8>, f: &Fact) {
    buf.extend_from_slice(&f.id.to_u128().to_le_bytes());
    put_attrs(buf, &f.attributes);
    put_payload(buf, &f.payload);
}
fn get_id(p: &[u8], off: &mut usize) -> Option<ItemId> {
    let id = ItemId::from_u128(u128::from_le_bytes(p.get(*off..*off + 16)?.try_into().ok()?))?;
    *off += 16;
    Some(id)
}
fn get_fact(p: &[u8], off: &mut usize) -> Option<Fact> {
    Some(Fact { id: get_id(p, off)?, attributes: get_attrs(p, off)?, payload: get_payload(p, off)? })
}

fn put_claim(buf: &mut Vec<u8>, c: ClaimId) {
    buf.extend_from_slice(&c.fact.to_u128().to_le_bytes());
    buf.extend_from_slice(&c.number.to_le_bytes());
}
fn get_claim(p: &[u8], off: &mut usize) -> Option<ClaimId> {
    let fact = get_id(p, off)?;
    let number = u64::from_le_bytes(p.get(*off..*off + 8)?.try_into().ok()?);
    *off += 8;
    (number > 0).then_some(ClaimId { fact, number })
}

/// All of `p`, and nothing left over.
fn whole<T>(p: &[u8], read: impl FnOnce(&[u8], &mut usize) -> Option<T>) -> Option<T> {
    let mut off = 0;
    read(p, &mut off).filter(|_| off == p.len())
}

// ── Requests ─────────────────────────────────────────────────────────────────

pub(crate) fn enc_post_req(attrs: &BTreeMap<String, String>, payload: &Bytes) -> Bytes {
    let mut buf = Vec::new();
    put_attrs(&mut buf, attrs);
    put_payload(&mut buf, payload);
    buf.into()
}
pub(crate) fn enc_predicate_req(pred: &Predicate) -> Bytes {
    let mut buf = Vec::new();
    put_predicate(&mut buf, pred);
    buf.into()
}
pub(crate) fn enc_claim_req(claim: ClaimId) -> Bytes {
    let mut buf = Vec::with_capacity(24);
    put_claim(&mut buf, claim);
    buf.into()
}

// ── Answers ──────────────────────────────────────────────────────────────────

fn malformed(what: &str) -> BlackboardError {
    BlackboardError::Rpc(format!("malformed {what}"))
}

/// What follows the status of an answer that says it was done.
fn done<T>(resp: &Bytes, what: &str, read: impl FnOnce(&[u8], &mut usize) -> Option<T>) -> Result<T, Miss> {
    let (status, rest) = resp.split_first().ok_or_else(|| malformed("empty answer"))?;
    let text = || std::str::from_utf8(rest).unwrap_or_default();
    Err(match *status {
        ST_OK => return whole(rest, read).ok_or_else(|| malformed(what).into()),
        ST_MOVED => Miss::Moved(text().parse::<NodeId>().ok()),
        ST_BUSY => Miss::Busy,
        ST_TOO_LARGE => BlackboardError::AnswerTooLarge { limit: LARGEST_ANSWER }.into(),
        ST_NOT_FOUND => BlackboardError::NotFound.into(),
        ST_BACKPRESSURE => {
            let n = |from: usize| rest.get(from..from + 8).and_then(|b| b.try_into().ok()).map_or(0, u64::from_le_bytes);
            BlackboardError::Backpressure { available: n(0), high_watermark: n(8) }.into()
        }
        _ => BlackboardError::Rpc(format!("the primary answered with an error: {}", text())).into(),
    })
}

pub(crate) fn dec_id_resp(resp: &Bytes) -> Result<ItemId, Miss> {
    done(resp, "id", get_id)
}
pub(crate) fn dec_unit_resp(resp: &Bytes) -> Result<(), Miss> {
    done(resp, "answer", |_, _| Some(()))
}
pub(crate) fn dec_facts_resp(resp: &Bytes) -> Result<Vec<Fact>, Miss> {
    done(resp, "facts", |p, off| {
        let n = u32::from_le_bytes(p.get(*off..*off + 4)?.try_into().ok()?);
        *off += 4;
        (0..n).map(|_| get_fact(p, off)).collect()
    })
}
/// Nothing, or the claim's number and the fact.
pub(crate) fn dec_claim_resp(resp: &Bytes) -> Result<Option<Claimed>, Miss> {
    done(resp, "claim", |p, off| {
        if p.is_empty() {
            return Some(None);
        }
        let claim = get_claim(p, off)?;
        let (attributes, payload) = (get_attrs(p, off)?, get_payload(p, off)?);
        Some(Some(Claimed { claim, fact: Fact { id: claim.fact, attributes, payload } }))
    })
}
fn claim_resp(claimed: Option<&Claimed>) -> Vec<u8> {
    let mut buf = vec![ST_OK];
    if let Some(c) = claimed {
        put_claim(&mut buf, c.claim);
        put_attrs(&mut buf, &c.fact.attributes);
        put_payload(&mut buf, &c.fact.payload);
    }
    buf
}
pub(crate) fn dec_depth_resp(resp: &Bytes) -> Result<BoardDepth, Miss> {
    done(resp, "depth", |p, off| {
        let n = |from: usize| Some(u64::from_le_bytes(p.get(from..from + 8)?.try_into().ok()?));
        *off += 16;
        Some(BoardDepth { available: n(0)?, inflight: n(8)? })
    })
}

fn with(status: u8, rest: &[u8]) -> Vec<u8> {
    [&[status], rest].concat()
}

fn facts_resp(facts: &[Fact]) -> Vec<u8> {
    let mut buf = vec![ST_OK];
    buf.extend_from_slice(&(facts.len() as u32).to_le_bytes());
    for f in facts {
        // before it is written: what matches may be far more than one answer holds
        if buf.len() + f.payload.len() > LARGEST_ANSWER {
            return vec![ST_TOO_LARGE];
        }
        put_fact(&mut buf, f);
    }
    if buf.len() > LARGEST_ANSWER { vec![ST_TOO_LARGE] } else { buf }
}

fn miss_resp(e: Miss) -> Vec<u8> {
    match e {
        Miss::Moved(node) => with(ST_MOVED, node.map(|n| n.to_string()).unwrap_or_default().as_bytes()),
        Miss::Busy => vec![ST_BUSY],
        Miss::Error(BlackboardError::NotFound) => vec![ST_NOT_FOUND],
        Miss::Error(BlackboardError::Backpressure { available, high_watermark }) => with(ST_BACKPRESSURE, &[available.to_le_bytes(), high_watermark.to_le_bytes()].concat()),
        Miss::Error(e) => with(ST_ERR, e.to_string().as_bytes()),
    }
}

// ── The primary's side ───────────────────────────────────────────────────────

/// What a node with a store answers. On one that does not serve, where to go instead. Each ends when the agent shuts down.
pub(crate) fn spawn_handlers(bb: &Arc<Blackboard>) -> Vec<tokio::task::JoinHandle<()>> {
    let ns = bb.namespace();
    // Each name is written out in its call, where the raw-route test reads it.
    let ops = [(rpc_kind(ns, "post"), "post"), (rpc_kind(ns, "read"), "read"), (rpc_kind(ns, "claim"), "claim"), (rpc_kind(ns, "ack"), "ack"), (rpc_kind(ns, "release"), "release"), (rpc_kind(ns, "depth"), "depth"), (rpc_kind(ns, "reach"), REACH)];
    let serve = |(kind, op): (Arc<str>, &'static str)| {
        let (me, mut rx) = (Arc::clone(bb), bb.agent().service().rpc_rx(kind));
        tokio::spawn(async move {
            while let Some(req) = rx.recv().await {
                let reply = answer(&me, op, &req.payload()).unwrap_or_else(miss_resp);
                me.agent().service().rpc_respond(&req, Bytes::from(reply));
            }
        })
    };
    ops.into_iter().map(serve).collect()
}

fn answer(bb: &Blackboard, op: &str, p: &[u8]) -> Result<Vec<u8>, Miss> {
    let local = bb.local().ok_or(Miss::Moved(None))?;
    let wrong = || Miss::from(malformed("request"));
    Ok(match op {
        REACH => vec![ST_OK],
        "post" => {
            let (attributes, payload) = whole(p, |p, off| Some((get_attrs(p, off)?, get_payload(p, off)?))).ok_or_else(wrong)?;
            let id = bb.serve_post(&local, Content::new(attributes, payload))?;
            with(ST_OK, &id.to_u128().to_le_bytes())
        }
        "read" => facts_resp(&local.facts.read(local.open()?, &whole(p, get_predicate).ok_or_else(wrong)?)),
        "claim" => claim_resp(local.facts.claim(local.store(), &whole(p, get_predicate).ok_or_else(wrong)?)?.as_ref()),
        "ack" => {
            bb.serve_ack(&local, whole(p, get_claim).ok_or_else(wrong)?)?;
            vec![ST_OK]
        }
        "release" => {
            local.facts.release(local.open()?, whole(p, get_claim).ok_or_else(wrong)?)?;
            vec![ST_OK]
        }
        _ => {
            let depth = Facts::depth(local.open()?);
            with(ST_OK, &[depth.available.to_le_bytes(), depth.inflight.to_le_bytes()].concat())
        }
    })
}

#[cfg(test)]
mod wire_tests {
    use super::*;

    /// What the store takes as a fact's content fits an answer with the fact's id, whatever its attributes are.
    #[test]
    fn every_answer_reads_back_and_no_cut_one_does() {
        let id = |n: u32| ItemId::from_u128(u128::from(n)).unwrap();
        let attributes = BTreeMap::from([("kind".to_string(), "surplus".to_string()), (String::new(), String::new())]);
        let facts = vec![Fact { id: id(1), attributes: attributes.clone(), payload: Bytes::from_static(b"3.2 kWh") }, Fact { id: id(2), attributes: BTreeMap::new(), payload: Bytes::new() }];
        let bytes = Bytes::from(facts_resp(&facts));
        assert_eq!(dec_facts_resp(&bytes).ok().as_ref(), Some(&facts));
        for cut in 0..bytes.len() {
            assert!(dec_facts_resp(&bytes.slice(..cut)).is_err(), "cut at {cut}");
        }
        assert!(dec_facts_resp(&Bytes::from([&bytes[..], &[0]].concat())).is_err(), "and nothing may be left over");
        let big = Fact { payload: Bytes::from(vec![0; 6 << 20]), ..facts[0].clone() };
        let told = Bytes::from(facts_resp(&[big.clone(), big]));
        assert!(told.len() == 1 && matches!(dec_facts_resp(&told), Err(Miss::Error(BlackboardError::AnswerTooLarge { .. }))));
        for claimed in [None, Some(Claimed { claim: ClaimId { fact: id(1), number: 7 }, fact: Fact { id: id(1), attributes: attributes.clone(), payload: Bytes::from_static(b"x") } })] {
            let bytes = Bytes::from(claim_resp(claimed.as_ref()));
            assert_eq!(dec_claim_resp(&bytes).ok(), Some(claimed));
            assert!((2..bytes.len()).all(|cut| dec_claim_resp(&bytes.slice(..cut)).is_err()), "a cut claim is no claim");
        }
        let largest = Fact { id: id(3), payload: Bytes::from(vec![0; mycelium::item_ledger::LARGEST_BODY - Content::size_of(&attributes, 0)]), attributes };
        assert_eq!(facts_resp(&[largest])[0], ST_OK);
    }

    #[test]
    fn a_refusal_keeps_what_it_says() {
        let back = |e: Miss| dec_unit_resp(&Bytes::from(miss_resp(e))).unwrap_err();
        let node = NodeId::new("127.0.0.1", 7100).unwrap();
        assert!(matches!(back(Miss::Moved(Some(node.clone()))), Miss::Moved(Some(n)) if n == node));
        assert!(matches!(back(Miss::Moved(None)), Miss::Moved(None)));
        assert!(matches!(back(Miss::Busy), Miss::Busy));
        assert!(matches!(back(BlackboardError::NotFound.into()), Miss::Error(BlackboardError::NotFound)));
        assert!(matches!(back(BlackboardError::Backpressure { available: 7, high_watermark: 5 }.into()), Miss::Error(BlackboardError::Backpressure { available: 7, high_watermark: 5 })));
        assert!(matches!(back(BlackboardError::Rpc("why".into()).into()), Miss::Error(BlackboardError::Rpc(s)) if s.contains("why")));
    }
}

/// External review 2026-10-31, F1 (plan row R1): every operation this board serves as an RPC kind is mapped by the
/// gateway's raw-route gate (`mycelium::companion_kind_scope`) to the scope the board's own route requires. The
/// operations are read from this crate's source — the literal in each `rpc_kind(…, "op")` call — rather than listed a second time, so a verb registered or called here is
/// checked against the table without anyone remembering to. Which verbs are reads (`read` and `depth`) is this test's own statement, matching the board's route table in
/// `http.rs`; a new read verb needs adding here and in the core table both. Doc-comment lines are skipped so the
/// scan reads code, not prose (#714's review, round 2).
#[cfg(test)]
mod raw_route_scope_tests {
    fn ops_in(src: &str) -> Vec<String> {
        let src = src.lines().filter(|l| !l.trim_start().starts_with("///")).collect::<Vec<_>>().join("\n");
        let src = src.as_str();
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

    #[test]
    fn every_served_operation_maps_to_the_boards_own_scope() {
        let mut ops = ops_in(include_str!("rpc.rs"));
        ops.extend(ops_in(include_str!("lib.rs")));
        ops.sort();
        ops.dedup();
        assert!(ops.len() >= 7, "the scan found too few operations: {ops:?}");
        for op in &ops {
            let kind = super::rpc_kind("ns", op);
            let expected = if matches!(op.as_str(), "read" | "depth" | "reach") { "board:read" } else { "board:write" };
            assert_eq!(mycelium::companion_kind_scope(&kind), Some(expected), "{kind}");
        }
    }
}
