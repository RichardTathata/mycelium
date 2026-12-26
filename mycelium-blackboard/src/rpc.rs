//! RPC wire encoding and primary-side handlers (WS-G / G3 · Phase 3).
//!
//! Kinds are namespaced per board — `blackboard.{ns}.{op}` — so two boards on one agent never share
//! a handler channel. Payloads are compact length-prefixed binary; base64/JSON appears only at the
//! HTTP gateway boundary (Phase 4).
//!
//! **Replication is `Post`/`Ack`-only.** A `Claim` (and `Release`) does not change a mirror's
//! *liveness*: a claimed-but-unacked fact stays claimable in the mirror, which is exactly the
//! at-least-once re-queue a promotion wants. So the primary replicates only `Post` (a new fact) and
//! `Ack` (a consumed fact); the mirror is always a complete live view with no byte-offset replay.

use bytes::Bytes;
use std::collections::BTreeMap;
use std::sync::Arc;

use crate::{AttrMatch, Blackboard, Fact, Predicate};

pub(crate) const ST_OK: u8 = 0;
/// A `post` refused at admission (item 4 PR 5): `[ST_BACKPRESSURE][available u64][high_watermark u64]`.
/// Code 2 was unused; a pre-2.8 client decodes it through `status_err` as a generic `Rpc` error,
/// which is the same refusal with less detail, never a false success.
pub(crate) const ST_BACKPRESSURE: u8 = 2;
pub(crate) const ST_NOT_FOUND: u8 = 3;
pub(crate) const ST_ERR: u8 = 4;

const REP_POST: u8 = 1;
const REP_ACK: u8 = 2;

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
/// One entry per constraint (ER29: a key may carry several). An older primary decodes a repeated key with its old
/// "the later replaces the earlier" rule: it still reads `eq` + `present` right (the encoder never sends both), and
/// reads two different equalities on one key as the last — a mixed-version limit, stated in the deprecations entry.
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
fn put_fact(buf: &mut Vec<u8>, f: &Fact) {
    buf.extend_from_slice(&f.id.to_le_bytes());
    put_attrs(buf, &f.attributes);
    put_payload(buf, &f.payload);
}
/// How many bytes [`put_fact`] appends.
pub(crate) fn fact_len(f: &Fact) -> usize {
    empty_fact_len(&f.attributes) + f.payload.len()
}

/// [`fact_len`] with no payload.
pub(crate) fn empty_fact_len(attributes: &BTreeMap<String, String>) -> usize {
    8 + 2 + attributes.iter().map(|(k, v)| 4 + k.len() + v.len()).sum::<usize>() + 4
}

/// Each string is written behind a 16-bit length, in the log and on the wire, and their number as 16 bits: past either, the
/// bytes that follow are misread (#1180).
fn check_field(what: &'static str, size: usize) -> Result<(), crate::BlackboardError> {
    let limit = usize::from(u16::MAX);
    if size > limit { Err(crate::BlackboardError::AttributesTooLong { what, size, limit }) } else { Ok(()) }
}

pub(crate) fn check_attributes(attributes: &BTreeMap<String, String>) -> Result<(), crate::BlackboardError> {
    check_field("number of attributes", attributes.len())?;
    attributes.iter().try_for_each(|(k, v)| {
        check_field("attribute name, in bytes", k.len())?;
        check_field("attribute value, in bytes", v.len())
    })
}

pub(crate) fn check_predicate(pred: &Predicate) -> Result<(), crate::BlackboardError> {
    check_field("number of constraints", pred.len())?;
    pred.constraints().try_for_each(|(k, m)| {
        check_field("attribute name, in bytes", k.len())?;
        match m {
            AttrMatch::Equals(v) => check_field("attribute value, in bytes", v.len()),
            AttrMatch::Present => Ok(()),
        }
    })
}

/// Room kept in a frame for what travels around the facts: the RPC and answer headers, and the signal envelope, which
/// carries both node ids (90 bytes on loopback; a DNS name is at most 253).
const FRAME_HEADROOM: usize = 64 * 1024;

/// The largest encoded fact, or page of facts, a peer can be sent (#1180): a frame less [`FRAME_HEADROOM`].
pub(crate) const MAX_FACT_BYTES: usize = mycelium::MAX_FRAME_BYTES - FRAME_HEADROOM;

/// The most a snapshot page holds, unless one fact alone is larger (#1180): half a frame, so an answer never nears the
/// limit at which the writer drops it.
pub(crate) const PAGE_BYTES: usize = mycelium::MAX_FRAME_BYTES / 2;

fn get_fact(p: &[u8], off: &mut usize) -> Option<Fact> {
    let id = u64::from_le_bytes(p.get(*off..*off + 8)?.try_into().ok()?);
    *off += 8;
    let attributes = get_attrs(p, off)?;
    let payload = get_payload(p, off)?;
    Some(Fact { id, attributes, payload })
}

// ── Request encoders (client side) ───────────────────────────────────────────

pub(crate) fn enc_post_req(attrs: &BTreeMap<String, String>, payload: &Bytes) -> Bytes {
    let mut buf = Vec::new();
    put_attrs(&mut buf, attrs);
    put_payload(&mut buf, payload);
    Bytes::from(buf)
}
pub(crate) fn enc_predicate_req(pred: &Predicate) -> Bytes {
    let mut buf = Vec::new();
    put_predicate(&mut buf, pred);
    Bytes::from(buf)
}
pub(crate) fn enc_id_req(id: u64) -> Bytes {
    Bytes::copy_from_slice(&id.to_le_bytes())
}
pub(crate) fn enc_replicate_post(f: &Fact) -> Bytes {
    let mut buf = vec![REP_POST];
    put_fact(&mut buf, f);
    Bytes::from(buf)
}
pub(crate) fn enc_replicate_ack(id: u64) -> Bytes {
    let mut buf = vec![REP_ACK];
    buf.extend_from_slice(&id.to_le_bytes());
    Bytes::from(buf)
}

// ── Response decoders (client side) ──────────────────────────────────────────

pub(crate) fn dec_id_resp(resp: &Bytes) -> Result<u64, crate::BlackboardError> {
    match resp.first() {
        Some(&ST_OK) => {
            let b: [u8; 8] = resp.get(1..9).and_then(|s| s.try_into().ok())
                .ok_or_else(|| crate::BlackboardError::Rpc("malformed id response".into()))?;
            Ok(u64::from_le_bytes(b))
        }
        _ => Err(status_err(resp)),
    }
}
pub(crate) fn dec_unit_resp(resp: &Bytes) -> Result<(), crate::BlackboardError> {
    match resp.first() {
        Some(&ST_OK) => Ok(()),
        Some(&ST_NOT_FOUND) => Err(crate::BlackboardError::NotFound),
        _ => Err(status_err(resp)),
    }
}
pub(crate) fn dec_facts_resp(resp: &Bytes) -> Result<Vec<Fact>, crate::BlackboardError> {
    dec_facts_at(resp).map(|(facts, _)| facts)
}

/// The facts of a facts response and the offset after them. Bytes after the facts are not read
/// here — a pre-ER6 decoder stopped at the same place, which is why the snapshot trailer is safe.
fn dec_facts_at(resp: &Bytes) -> Result<(Vec<Fact>, usize), crate::BlackboardError> {
    if resp.first() != Some(&ST_OK) {
        return Err(status_err(resp));
    }
    let mut off = 1;
    let n = u32::from_le_bytes(resp.get(off..off + 4)
        .and_then(|s| s.try_into().ok())
        .ok_or_else(|| crate::BlackboardError::Rpc("malformed facts response".into()))?) as usize;
    off += 4;
    let mut out = Vec::with_capacity(n);
    for _ in 0..n {
        out.push(get_fact(resp, &mut off).ok_or_else(|| crate::BlackboardError::Rpc("malformed fact".into()))?);
    }
    Ok((out, off))
}

/// The snapshot trailer's extension tag (ER6): `[u8 1][u64 next_id][u32 n] n × ([u64 start][u32 len])`.
const SNAP_EXT_FENCE: u8 = 1;
/// The largest `next_id` a trailer may carry: ids stay below 2^53 (ER3, `fresh_id_base`).
const MAX_TRAILER_NEXT_ID: u64 = 1 << 53;
/// The digest extension (ER6 PR B), after the trailer of a digest-only answer:
/// `[u8 3][u64 live count][u64 xor of the live ids' mixes]`. Tag 3, not 2: a development build of
/// PR B sent tag 2 with a replication sequence first, and a mirror must not read that as this.
const SNAP_EXT_DIGEST: u8 = 3;
/// What a page other than the last ends with (#1180): `[u8 4][u64 next_from]`.
const SNAP_EXT_MORE: u8 = 4;
/// A `snapshot` request body asking for the digest only (ER6 PR B); any other is the page's first id, a `u64`.
pub(crate) const SNAP_REQ_DIGEST: u8 = 1;

/// A primary's live-set digest (ER6 PR B).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct SnapshotDigest {
    pub(crate) count: u64,
    pub(crate) mix: u64,
}

/// A decoded `snapshot` response: a page's facts with where the next starts or, on the last, the trailer; or no
/// facts, a trailer and the digest.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct DecodedSnapshot {
    pub(crate) facts: Vec<Fact>,
    pub(crate) more: Option<u64>,
    pub(crate) trailer: Option<SnapshotTrailer>,
    pub(crate) digest: Option<SnapshotDigest>,
}

/// The digest-only answer: no facts, the trailer with no acked runs (`next_id` refreshes the
/// mirror's fence on every probe), then the digest.
pub(crate) fn digest_to_bytes(next_id: u64, digest: SnapshotDigest) -> Vec<u8> {
    let mut buf = snapshot_to_bytes(&crate::store::MirrorSnapshot { next_id, ..Default::default() });
    buf.push(SNAP_EXT_DIGEST);
    buf.extend_from_slice(&digest.count.to_le_bytes());
    buf.extend_from_slice(&digest.mix.to_le_bytes());
    buf
}

/// What a primary's snapshot says beyond its live facts (ER6): the id it issues next, and the acked
/// ids it remembers, as sorted runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SnapshotTrailer {
    pub(crate) next_id: u64,
    pub(crate) acked: Vec<(u64, u32)>,
}

impl SnapshotTrailer {
    /// Every acked id the runs name.
    pub(crate) fn acked_ids(&self) -> impl Iterator<Item = u64> + '_ {
        self.acked.iter().flat_map(|(start, len)| (0..u64::from(*len)).filter_map(move |i| start.checked_add(i)))
    }
}

/// The `snapshot` response: the facts as `read` answers them, then where the next page starts or the trailer.
pub(crate) fn snapshot_to_bytes(snap: &crate::store::MirrorSnapshot) -> Vec<u8> {
    let mut buf = facts_to_bytes(&snap.facts);
    if let Some(from) = snap.more {
        buf.push(SNAP_EXT_MORE);
        buf.extend_from_slice(&from.to_le_bytes());
        return buf;
    }
    buf.push(SNAP_EXT_FENCE);
    buf.extend_from_slice(&snap.next_id.to_le_bytes());
    buf.extend_from_slice(&(snap.acked.len() as u32).to_le_bytes());
    for (start, len) in &snap.acked {
        buf.extend_from_slice(&start.to_le_bytes());
        buf.extend_from_slice(&len.to_le_bytes());
    }
    buf
}

/// Decode a `snapshot` response. One that ends with neither the next page's start nor a trailer, or whose trailer is cut
/// short, is an error: a mirror must not take part of a board for all of it.
pub(crate) fn dec_snapshot_resp(resp: &Bytes) -> Result<DecodedSnapshot, crate::BlackboardError> {
    let (facts, mut off) = dec_facts_at(resp)?;
    let bad = || crate::BlackboardError::Rpc("malformed snapshot trailer".into());
    let u64_at = |at: usize| resp.get(at..at + 8).and_then(|s| s.try_into().ok()).map(u64::from_le_bytes);
    let u32_at = |at: usize| resp.get(at..at + 4).and_then(|s| s.try_into().ok()).map(u32::from_le_bytes);
    let ext = resp.get(off).copied();
    off += 1;
    if ext == Some(SNAP_EXT_MORE) {
        return Ok(DecodedSnapshot { facts, more: Some(u64_at(off).ok_or_else(bad)?), trailer: None, digest: None });
    }
    if ext != Some(SNAP_EXT_FENCE) {
        return Err(bad());
    }
    let next_id = u64_at(off).ok_or_else(bad)?;
    // Ids stay below 2^53 (ER3); a larger fence would wrap the mirror's `post` (review I2).
    if next_id > MAX_TRAILER_NEXT_ID {
        return Err(bad());
    }
    let n = u32_at(off + 8).ok_or_else(bad)? as usize;
    off += 12;
    if resp.len() < off.saturating_add(n.saturating_mul(12)) {
        return Err(bad());
    }
    // No honest primary names more ids than a board remembers; a run's `u32` length would
    // otherwise turn 12 bytes into billions of discards and WAL appends (review I2).
    let mut named = 0u64;
    let mut acked = Vec::with_capacity(n);
    for _ in 0..n {
        let (start, len) = (u64_at(off).ok_or_else(bad)?, u32_at(off + 8).ok_or_else(bad)?);
        named += u64::from(len);
        if named > crate::wal::TOMBSTONE_MEMORY as u64 {
            return Err(bad());
        }
        acked.push((start, len));
        off += 12;
    }
    let trailer = Some(SnapshotTrailer { next_id, acked });
    if resp.get(off) != Some(&SNAP_EXT_DIGEST) {
        return Ok(DecodedSnapshot { facts, more: None, trailer, digest: None });
    }
    off += 1;
    let digest = SnapshotDigest { count: u64_at(off).ok_or_else(bad)?, mix: u64_at(off + 8).ok_or_else(bad)? };
    Ok(DecodedSnapshot { facts, more: None, trailer, digest: Some(digest) })
}
/// `[ST_OK][u8 present][fact?]` → `Option<Fact>`.
pub(crate) fn dec_opt_fact_resp(resp: &Bytes) -> Result<Option<Fact>, crate::BlackboardError> {
    if resp.first() != Some(&ST_OK) {
        return Err(status_err(resp));
    }
    match resp.get(1) {
        Some(0) => Ok(None),
        Some(1) => {
            let mut off = 2;
            Ok(Some(get_fact(resp, &mut off).ok_or_else(|| crate::BlackboardError::Rpc("malformed claim".into()))?))
        }
        _ => Err(crate::BlackboardError::Rpc("malformed claim response".into())),
    }
}

fn status_err(resp: &Bytes) -> crate::BlackboardError {
    match resp.first() {
        Some(&ST_NOT_FOUND) => crate::BlackboardError::NotFound,
        Some(&ST_BACKPRESSURE) => {
            let word = |at: usize| resp.get(at..at + 8).and_then(|s| s.try_into().ok()).map(u64::from_le_bytes);
            match (word(1), word(9)) {
                (Some(available), Some(high_watermark)) => {
                    crate::BlackboardError::Backpressure { available, high_watermark }
                }
                _ => crate::BlackboardError::Rpc("malformed backpressure response".into()),
            }
        }
        _ => crate::BlackboardError::Rpc("board primary returned error".into()),
    }
}

fn facts_to_bytes(facts: &[Fact]) -> Vec<u8> {
    let mut buf = vec![ST_OK];
    buf.extend_from_slice(&(facts.len() as u32).to_le_bytes());
    for f in facts {
        put_fact(&mut buf, f);
    }
    buf
}

// ── Primary handlers ─────────────────────────────────────────────────────────

pub(crate) fn spawn_primary_handlers(bb: &Arc<Blackboard>) -> Vec<tokio::task::JoinHandle<()>> {
    let ns = &bb.cfg().namespace;
    let mut handles = Vec::with_capacity(6);

    macro_rules! handler {
        ($op:literal, $req:ident, $body:expr) => {{
            let me = Arc::clone(bb);
            let mut rx = bb.agent().service().rpc_rx(rpc_kind(ns, $op));
            handles.push(tokio::spawn(async move {
                while let Some($req) = rx.recv().await {
                    let reply: Vec<u8> = $body(&me, &$req);
                    me.agent().service().rpc_respond(&$req, Bytes::from(reply));
                }
            }));
        }};
    }

    handler!("post", req, |me: &Arc<Blackboard>, req: &mycelium::RpcRequest| {
        let p = req.payload();
        let mut off = 0;
        match (get_attrs(&p, &mut off), get_payload(&p, &mut off)) {
            (Some(attrs), Some(payload)) => match me.serve_post(attrs, payload) {
                Ok(id) => { let mut b = vec![ST_OK]; b.extend_from_slice(&id.to_le_bytes()); b }
                Err(crate::BlackboardError::Backpressure { available, high_watermark }) => {
                    let mut b = vec![ST_BACKPRESSURE];
                    b.extend_from_slice(&available.to_le_bytes());
                    b.extend_from_slice(&high_watermark.to_le_bytes());
                    b
                }
                Err(_) => vec![ST_ERR],
            },
            _ => vec![ST_ERR],
        }
    });

    handler!("read", req, |me: &Arc<Blackboard>, req: &mycelium::RpcRequest| {
        let p = req.payload();
        let mut off = 0;
        match get_predicate(&p, &mut off) {
            Some(pred) => facts_to_bytes(&me.serve_read(&pred)),
            None => vec![ST_ERR],
        }
    });

    handler!("claim", req, |me: &Arc<Blackboard>, req: &mycelium::RpcRequest| {
        let p = req.payload();
        let mut off = 0;
        match get_predicate(&p, &mut off) {
            Some(pred) => match me.serve_claim(&pred) {
                Ok(Some(f)) => { let mut b = vec![ST_OK, 1]; put_fact(&mut b, &f); b }
                Ok(None) => vec![ST_OK, 0],
                Err(_) => vec![ST_ERR],
            },
            None => vec![ST_ERR],
        }
    });

    handler!("ack", req, |me: &Arc<Blackboard>, req: &mycelium::RpcRequest| {
        let p = req.payload();
        match p.get(..8).and_then(|s| <[u8; 8]>::try_from(s).ok()) {
            Some(b) => match me.serve_ack(u64::from_le_bytes(b)) {
                Ok(()) => vec![ST_OK],
                Err(crate::BlackboardError::NotFound) => vec![ST_NOT_FOUND],
                Err(_) => vec![ST_ERR],
            },
            None => vec![ST_ERR],
        }
    });

    handler!("release", req, |me: &Arc<Blackboard>, req: &mycelium::RpcRequest| {
        let p = req.payload();
        match p.get(..8).and_then(|s| <[u8; 8]>::try_from(s).ok()) {
            Some(b) => match me.serve_release(u64::from_le_bytes(b)) {
                Ok(()) => vec![ST_OK],
                Err(crate::BlackboardError::NotFound) => vec![ST_NOT_FOUND],
                Err(_) => vec![ST_ERR],
            },
            None => vec![ST_ERR],
        }
    });

    handler!("snapshot", req, |me: &Arc<Blackboard>, req: &mycelium::RpcRequest| {
        let p = req.payload();
        let from = <[u8; 8]>::try_from(p.as_ref()).ok().map(u64::from_le_bytes);
        match (me.store(), from) {
            (Some(store), Some(from)) => {
                me.note_joining(req.sender());
                let page = store.mirror_snapshot(from, PAGE_BYTES);
                me.note_oversized(&page.oversized);
                snapshot_to_bytes(&page)
            }
            // A digest probe (ER6 PR B).
            (Some(store), None) if p.as_ref() == [SNAP_REQ_DIGEST] => {
                let (count, mix) = store.live_digest(&store.oversized_ids());
                digest_to_bytes(store.mirror_snapshot_next_id(), SnapshotDigest { count, mix })
            }
            _ => vec![ST_ERR],
        }
    });

    handler!("depth", req, |me: &Arc<Blackboard>, _req: &mycelium::RpcRequest| {
        match me.store() {
            Some(store) => {
                let d = store.depth();
                let mut b = vec![ST_OK];
                b.extend_from_slice(&d.available.to_le_bytes());
                b.extend_from_slice(&d.inflight.to_le_bytes());
                b
            }
            None => vec![ST_ERR],
        }
    });

    handles
}

pub(crate) fn dec_depth_resp(resp: &Bytes) -> Result<crate::BoardDepth, crate::BlackboardError> {
    if resp.first() != Some(&ST_OK) {
        return Err(status_err(resp));
    }
    let available = u64::from_le_bytes(resp.get(1..9).and_then(|s| s.try_into().ok())
        .ok_or_else(|| crate::BlackboardError::Rpc("malformed depth".into()))?);
    let inflight = u64::from_le_bytes(resp.get(9..17).and_then(|s| s.try_into().ok())
        .ok_or_else(|| crate::BlackboardError::Rpc("malformed depth".into()))?);
    Ok(crate::BoardDepth { available, inflight })
}

/// The mirror's `replicate` handler: applies `Post`/`Ack` shipped by the live primary.
pub(crate) fn spawn_mirror_handlers(bb: &Arc<Blackboard>) -> Vec<tokio::task::JoinHandle<()>> {
    let ns = &bb.cfg().namespace;
    let me = Arc::clone(bb);
    let mut rx = bb.agent().service().rpc_rx(rpc_kind(ns, "replicate"));
    vec![tokio::spawn(async move {
        while let Some(req) = rx.recv().await {
            let p = req.payload();
            me.note_primary_seen(req.sender());
            let applied = me.apply_replicated(&p);
            me.agent().service().rpc_respond(&req, Bytes::from_static(if applied { &[ST_OK] } else { &[ST_ERR] }));
        }
    })]
}

impl Blackboard {
    /// Apply one replicated record (`Post` or `Ack`) into the mirror store. `false`, and nothing applied, once this node is
    /// a primary (`MirrorGate`).
    pub(crate) fn apply_replicated(&self, p: &[u8]) -> bool {
        let Some(_inside) = self.gate.enter() else { return false };
        let Some(store) = self.store() else { return false };
        match p.first() {
            Some(&REP_POST) => {
                let mut off = 1;
                // The store dedupes a re-delivery and refuses a remembered acked id (ER6).
                if let Some(f) = get_fact(p, &mut off) {
                    let id = f.id;
                    if let Err(e) = store.post_with_id(id, f.attributes, f.payload) {
                        self.note_mirror_gap(id, &e);
                    }
                }
            }
            Some(&REP_ACK) => {
                if let Some(b) = p.get(1..9).and_then(|s| <[u8; 8]>::try_from(s).ok()) {
                    let id = u64::from_le_bytes(b);
                    // The primary acked it too: no longer a refused-but-live id (review I1).
                    self.forget_refused_live(id);
                    // Remembered as acked whether or not the fact is here, so a `Post` arriving after
                    // it is refused (ER6). A refused `Ack` record leaves the fact live in the log (not
                    // counted): a restart re-queues it — at-least-once, never a loss.
                    if let Err(e) = store.discard(id) {
                        tracing::error!(id, error = %e, "blackboard: mirror ack not logged");
                    }
                }
            }
            _ => {}
        }
        true
    }
}

/// A predicate through the wire encoder and decoder, for the tests that pin what crosses (ER29).
#[cfg(test)]
pub(crate) fn predicate_round_trip(pred: &Predicate) -> Option<Predicate> {
    let mut buf = Vec::new();
    put_predicate(&mut buf, pred);
    let mut off = 0;
    get_predicate(&buf, &mut off).filter(|_| off == buf.len())
}

#[cfg(test)]
mod admission_tests {
    use super::*;

    /// Item 4 PR 5: the refusal crosses the RPC as itself — available and watermark intact — and a
    /// truncated frame is a malformed response, never a false success.
    #[test]
    fn a_backpressure_status_round_trips_with_its_numbers() {
        let mut b = vec![ST_BACKPRESSURE];
        b.extend_from_slice(&7u64.to_le_bytes());
        b.extend_from_slice(&5u64.to_le_bytes());
        match dec_id_resp(&Bytes::from(b.clone())) {
            Err(crate::BlackboardError::Backpressure { available, high_watermark }) => {
                assert_eq!((available, high_watermark), (7, 5))
            }
            other => panic!("expected the refusal with its numbers, got {other:?}"),
        }
        b.truncate(9);
        assert!(matches!(dec_id_resp(&Bytes::from(b)), Err(crate::BlackboardError::Rpc(_))), "truncated is malformed");
    }
}

#[cfg(test)]
mod snapshot_trailer_tests {
    use super::*;
    use crate::store::MirrorSnapshot;

    fn facts() -> Vec<Fact> {
        vec![Fact { id: 7, attributes: BTreeMap::from([("k".to_string(), "v".to_string())]), payload: Bytes::from("p") }]
    }

    /// The last page round-trips with its trailer, another with where the next starts; an answer that ends with
    /// neither, or cut short, is an error and never a whole board (#1180).
    #[test]
    fn a_page_round_trips_and_a_cut_one_is_refused() {
        let last = snapshot_to_bytes(&MirrorSnapshot { facts: facts(), next_id: 99, acked: vec![(8, 3)], ..Default::default() });
        let got = dec_snapshot_resp(&Bytes::from(last.clone())).unwrap();
        assert_eq!((got.facts, got.more, got.digest), (facts(), None, None));
        let trailer = got.trailer.expect("the trailer");
        assert_eq!(trailer.next_id, 99);
        assert_eq!(trailer.acked_ids().collect::<Vec<_>>(), vec![8, 9, 10]);

        let page = snapshot_to_bytes(&MirrorSnapshot { facts: facts(), more: Some(8), ..Default::default() });
        let got = dec_snapshot_resp(&Bytes::from(page.clone())).unwrap();
        assert_eq!(got, DecodedSnapshot { facts: facts(), more: Some(8), trailer: None, digest: None });

        for cut in [&last[..last.len() - 1], &page[..page.len() - 1], &facts_to_bytes(&facts())[..]] {
            assert!(dec_snapshot_resp(&Bytes::copy_from_slice(cut)).is_err());
        }
    }

    /// The size every limit is computed from is the size encoded.
    #[test]
    fn fact_len_is_what_put_fact_writes() {
        let mut two = facts().remove(0);
        two.attributes.insert("another".into(), String::new());
        for f in [facts().remove(0), two, Fact { id: 1, attributes: BTreeMap::new(), payload: Bytes::new() }] {
            let mut buf = Vec::new();
            put_fact(&mut buf, &f);
            assert_eq!(buf.len(), fact_len(&f));
        }
    }

    /// Review I2: one 12-byte run `(0, u32::MAX)` named about 4.3 billion ids for the mirror to
    /// discard and log. A trailer naming more ids than any board remembers is refused.
    #[test]
    fn a_trailer_naming_more_than_the_memory_is_refused() {
        let forged = snapshot_to_bytes(&MirrorSnapshot { next_id: 10, acked: vec![(0, u32::MAX)], ..Default::default() });
        assert!(dec_snapshot_resp(&Bytes::from(forged)).is_err());
        let over = (crate::wal::TOMBSTONE_MEMORY as u32) + 1;
        let forged = snapshot_to_bytes(&MirrorSnapshot { next_id: 10, acked: vec![(0, over - 1), (1 << 40, 1)], ..Default::default() });
        assert!(dec_snapshot_resp(&Bytes::from(forged)).is_err(), "summed across runs");
        let honest = snapshot_to_bytes(&MirrorSnapshot { next_id: 10, acked: vec![(0, over - 1)], ..Default::default() });
        assert!(dec_snapshot_resp(&Bytes::from(honest)).is_ok());
    }

    /// Review I2: a trailer's `next_id` of `u64::MAX` made the mirror persist `Claim{u64::MAX-1}`
    /// and its next `post` wrap to 0. Ids stay below 2^53 (ER3); a larger fence is refused.
    #[test]
    fn a_trailer_next_id_beyond_two_to_the_53_is_refused() {
        for next_id in [u64::MAX, (1u64 << 53) + 1] {
            let forged = snapshot_to_bytes(&MirrorSnapshot { next_id, ..Default::default() });
            assert!(dec_snapshot_resp(&Bytes::from(forged)).is_err(), "{next_id}");
        }
        let edge = snapshot_to_bytes(&MirrorSnapshot { next_id: 1u64 << 53, ..Default::default() });
        assert!(dec_snapshot_resp(&Bytes::from(edge)).is_ok());
    }

    /// ER6 PR B: the digest-only answer round-trips — no facts, the fence, the digest — and a
    /// pre-ER6 mirror reading it sees an empty facts list (it never asks for one).
    #[test]
    fn a_digest_answer_round_trips() {
        let d = SnapshotDigest { count: 2, mix: 0xdead_beef };
        let bytes = Bytes::from(digest_to_bytes(123, d));
        let got = dec_snapshot_resp(&bytes).unwrap();
        assert!(got.facts.is_empty());
        assert_eq!(got.trailer, Some(SnapshotTrailer { next_id: 123, acked: Vec::new() }));
        assert_eq!(got.digest, Some(d));
        assert!(dec_facts_resp(&bytes).unwrap().is_empty());
        // The first build's tag 2 (with a sequence) is not read as a digest.
        let mut first_build = digest_to_bytes(123, d);
        let tag_at = first_build.len() - 17;
        first_build[tag_at] = 2;
        assert_eq!(dec_snapshot_resp(&Bytes::from(first_build)).unwrap().digest, None);
    }
}

/// External review 2026-10-31, F1 (plan row R1): every operation this board serves as an RPC kind is mapped by the
/// gateway's raw-route gate (`mycelium::companion_kind_scope`) to the scope the board's own route requires. The
/// operations are read from this crate's source — the literal in each `rpc_kind(…, "op")` call and in each
/// `handler!("op", …)` registration — rather than listed a second time, so a verb registered or called here is
/// checked against the table without anyone remembering to. Which verbs are reads (`read`, `depth`, and `snapshot`,
/// the replica-sync read that answers every fact) is this test's own statement, matching the board's route table in
/// `http.rs`; a new read verb needs adding here and in the core table both. Doc-comment lines are skipped so the
/// scan reads code, not prose (#714's review, round 2).
#[cfg(test)]
mod raw_route_scope_tests {
    fn ops_in(src: &str) -> Vec<String> {
        let src = src.lines().filter(|l| !l.trim_start().starts_with("///")).collect::<Vec<_>>().join("\n");
        let src = src.as_str();
        let registered = src.match_indices("handler!(\"").filter_map(|(i, m)| {
            let rest = &src[i + m.len()..];
            Some(rest[..rest.find('"')?].to_string())
        });
        registered.chain(src.match_indices("rpc_kind(")
            .filter_map(|(i, _)| {
                let rest = &src[i..];
                let close = rest.find(')')?;
                let args = &rest[..close];
                let q1 = args.rfind('"')?;
                let q0 = args[..q1].rfind('"')?;
                Some(args[q0 + 1..q1].to_string())
            }))
            .collect()
    }

    #[test]
    fn every_served_operation_maps_to_the_boards_own_scope() {
        let mut ops = ops_in(include_str!("rpc.rs"));
        ops.extend(ops_in(include_str!("lib.rs")));
        ops.sort();
        ops.dedup();
        assert!(ops.len() >= 8, "the scan found too few operations: {ops:?}");
        for op in &ops {
            let kind = super::rpc_kind("ns", op);
            let expected = if matches!(op.as_str(), "read" | "depth" | "snapshot") { "board:read" } else { "board:write" };
            assert_eq!(mycelium::companion_kind_scope(&kind), Some(expected), "{kind}");
        }
    }
}
