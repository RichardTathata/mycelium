//! Hand-rolled wire codec for the closed `WireMessage` enum and its on-disk / control
//! cousins: an explicit, fixed-layout encoder/decoder, in place of the unmaintained `bincode` crate
//! (RUSTSEC-2025-0141), whose fixed-int layout it keeps. The bytes of every frame are pinned in
//! `tests/fixtures/wire/13.txt`; the rule for changing one is at [`crate::framing::WIRE_VERSION`].
//!
//! ## Fixed-int layout rules
//! - integers (`u8`/`u16`/`u32`/`u64`): little-endian, fixed width;
//! - `bool`: one byte, `0` / `1`;
//! - enum variant tag: `u32` LE discriminant (declaration order);
//! - `Option<T>`: one byte tag (`0` = None, `1` = Some) then `T`;
//! - collection / `str` / byte-slice length: `u64` LE, then the elements/bytes;
//! - fixed array `[u8; N]`: `N` raw bytes, no length prefix;
//! - tuple / struct: fields concatenated in declaration order.
//!
//! The `Data` variant keeps `nonce` at byte 4 and `ttl` at byte 20 (see
//! `framing::{NONCE_OFFSET, TTL_OFFSET, DATA_TAG}`) so the zero-copy forwarding path
//! is unchanged.

use crate::framing::{GossipUpdate, SyncEntry, WireMessage};
use crate::node_id::NodeId;
use crate::signal::SignalScope;
use bytes::{BufMut, Bytes, BytesMut};
use std::sync::Arc;

/// A decode failure. Carries a static reason for diagnostics; callers drop the frame
/// (UDP/gossip loss is tolerable) exactly as they do an unreadable one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CodecError(pub &'static str);

impl std::fmt::Display for CodecError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "wire codec decode error: {}", self.0)
    }
}
impl std::error::Error for CodecError {}

// ── Encode primitives ───────────────────────────────────────────────────────────

#[inline]
fn put_u32(b: &mut BytesMut, v: u32) { b.put_u32_le(v); }
#[inline]
fn put_u64(b: &mut BytesMut, v: u64) { b.put_u64_le(v); }
#[inline]
fn put_bool(b: &mut BytesMut, v: bool) { b.put_u8(v as u8); }
/// Length-prefixed byte slice: `u64` LE length then the raw bytes (matches bincode's
/// `&[u8]` / `String` / `Vec<u8>` encoding under fixed-int).
#[inline]
fn put_bytes(b: &mut BytesMut, bytes: &[u8]) {
    b.put_u64_le(bytes.len() as u64);
    b.put_slice(bytes);
}
#[inline]
fn put_str(b: &mut BytesMut, s: &str) { put_bytes(b, s.as_bytes()); }
#[inline]
fn put_len(b: &mut BytesMut, n: usize) { b.put_u64_le(n as u64); }

// ── Decode cursor ─────────────────────────────────────────────────────────────────

/// Bounds-checked reader over a frame buffer. Every read returns `Err` rather than
/// panicking on truncation, and length-prefixed reads cap allocation to the remaining
/// buffer (an element is ≥ 1 byte, so a claimed length can never exceed bytes left) —
/// a malformed length cannot drive an unbounded `Vec::with_capacity`.
pub struct Reader<'a> {
    buf: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    pub fn new(buf: &'a [u8]) -> Self {
        Reader { buf, pos: 0 }
    }

    #[inline]
    fn remaining(&self) -> usize { self.buf.len() - self.pos }

    #[inline]
    fn take(&mut self, n: usize) -> Result<&'a [u8], CodecError> {
        if self.remaining() < n {
            return Err(CodecError("unexpected end of frame"));
        }
        let s = &self.buf[self.pos..self.pos + n];
        self.pos += n;
        Ok(s)
    }

    #[inline]
    fn u8(&mut self) -> Result<u8, CodecError> { Ok(self.take(1)?[0]) }
    #[inline]
    fn bool(&mut self) -> Result<bool, CodecError> {
        match self.u8()? {
            0 => Ok(false),
            1 => Ok(true),
            _ => Err(CodecError("invalid bool tag")),
        }
    }
    #[inline]
    fn u32(&mut self) -> Result<u32, CodecError> {
        let s = self.take(4)?;
        Ok(u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
    }
    #[inline]
    fn u64(&mut self) -> Result<u64, CodecError> {
        let s = self.take(8)?;
        Ok(u64::from_le_bytes(s.try_into().unwrap()))
    }
    /// A `u64` length prefix, validated to fit within the remaining buffer.
    #[inline]
    fn len(&mut self) -> Result<usize, CodecError> {
        let n = self.u64()? as usize;
        if n > self.remaining() {
            return Err(CodecError("length prefix exceeds frame"));
        }
        Ok(n)
    }
    fn bytes(&mut self) -> Result<Bytes, CodecError> {
        let n = self.len()?;
        Ok(Bytes::copy_from_slice(self.take(n)?))
    }
    fn arc_str(&mut self) -> Result<Arc<str>, CodecError> {
        let n = self.len()?;
        let s = std::str::from_utf8(self.take(n)?).map_err(|_| CodecError("invalid utf-8"))?;
        Ok(Arc::from(s))
    }
    /// Capacity hint for a collection of `min_elem`-byte elements: bounded by the
    /// remaining buffer so a hostile length cannot pre-allocate gigabytes.
    #[inline]
    fn cap_hint(&self, len: usize, min_elem: usize) -> usize {
        len.min(self.remaining() / min_elem.max(1))
    }

    /// True once the whole buffer is consumed — callers reject trailing garbage.
    #[inline]
    pub fn is_empty(&self) -> bool { self.remaining() == 0 }
}

// ── NodeId (serializes as its address string) ─────────────────────────────────────

fn put_node_id(b: &mut BytesMut, n: &NodeId) { put_str(b, &n.to_string()); }
fn get_node_id(r: &mut Reader) -> Result<NodeId, CodecError> {
    let n = r.len()?;
    let s = std::str::from_utf8(r.take(n)?).map_err(|_| CodecError("invalid utf-8 in node id"))?;
    s.parse::<NodeId>().map_err(|_| CodecError("invalid node id"))
}

// ── SignalScope ─────────────────────────────────────────────────────────────────

fn put_scope(b: &mut BytesMut, s: &SignalScope) {
    match s {
        SignalScope::Cluster          => put_u32(b, 0),
        SignalScope::Group(g)        => { put_u32(b, 1); put_str(b, g); }
        SignalScope::Individual(n)   => { put_u32(b, 2); put_node_id(b, n); }
        SignalScope::Groups(gs)      => {
            put_u32(b, 3);
            put_len(b, gs.len());
            for g in gs { put_str(b, g); }
        }
    }
}
fn get_scope(r: &mut Reader) -> Result<SignalScope, CodecError> {
    Ok(match r.u32()? {
        0 => SignalScope::Cluster,
        1 => SignalScope::Group(r.arc_str()?),
        2 => SignalScope::Individual(get_node_id(r)?),
        3 => {
            let n = r.len()?;
            let mut gs = Vec::with_capacity(r.cap_hint(n, 8));
            for _ in 0..n { gs.push(r.arc_str()?); }
            SignalScope::Groups(gs)
        }
        _ => return Err(CodecError("invalid SignalScope tag")),
    })
}

// ── GossipUpdate / SyncEntry ──────────────────────────────────────────────────────

fn put_update(b: &mut BytesMut, u: &GossipUpdate) {
    put_u64(b, u.nonce);
    put_u64(b, u.sender);
    b.put_u8(u.ttl);
    put_bool(b, u.is_tombstone);
    put_u64(b, u.timestamp);
    put_str(b, &u.key);
    put_bytes(b, &u.value);
}
fn get_update(r: &mut Reader) -> Result<GossipUpdate, CodecError> {
    Ok(GossipUpdate {
        nonce:        r.u64()?,
        sender:       r.u64()?,
        ttl:          r.u8()?,
        is_tombstone: r.bool()?,
        timestamp:    r.u64()?,
        key:          r.arc_str()?,
        value:        r.bytes()?,
    })
}

/// Canonical signed-bytes encoding of a `GossipUpdate`'s hop-invariant fields, byte-exact
/// with the old `bincode` tuple encoding `(nonce, sender, is_tombstone, timestamp, key, value)`
/// under fixed-int. TTL is excluded (it is decremented on each forward), so the originator's
/// Ed25519 signature stays valid through every hop. See `framing::canonical_sign_bytes`.
pub fn canonical_update_bytes(u: &GossipUpdate) -> Vec<u8> {
    let mut b = BytesMut::with_capacity(48 + u.key.len() + u.value.len());
    put_u64(&mut b, u.nonce);
    put_u64(&mut b, u.sender);
    put_bool(&mut b, u.is_tombstone);
    put_u64(&mut b, u.timestamp);
    put_str(&mut b, &u.key);
    put_bytes(&mut b, &u.value);
    b.to_vec()
}

fn put_sync_entry(b: &mut BytesMut, e: &SyncEntry) {
    put_str(b, &e.key);
    put_bytes(b, &e.value);
    put_u64(b, e.timestamp);
    put_bool(b, e.is_tombstone);
}
fn get_sync_entry(r: &mut Reader) -> Result<SyncEntry, CodecError> {
    Ok(SyncEntry {
        key:          r.arc_str()?,
        value:        r.bytes()?,
        timestamp:    r.u64()?,
        is_tombstone: r.bool()?,
    })
}

// ── WireMessage ─────────────────────────────────────────────────────────────────

/// Encode a `WireMessage` into `b`, byte-compatible with the old bincode fixed-int format.
pub fn encode_wire(b: &mut BytesMut, msg: &WireMessage) {
    match msg {
        WireMessage::Data(u) => { put_u32(b, 0); put_update(b, u); }
        WireMessage::Ping { sender, known_peers } => {
            put_u32(b, 1);
            put_node_id(b, sender);
            put_len(b, known_peers.len());
            for p in known_peers { put_node_id(b, p); }
        }
        WireMessage::StateRequest { sender, store_hash, bucket_hashes } => {
            put_u32(b, 2);
            put_node_id(b, sender);
            put_u64(b, *store_hash);
            put_len(b, bucket_hashes.len());
            for h in bucket_hashes { put_u64(b, *h); }
        }
        WireMessage::StateResponse { entries } => {
            put_u32(b, 3);
            put_len(b, entries.len());
            for e in entries { put_sync_entry(b, e); }
        }
        WireMessage::Signal { ttl, nonce, from, to, sender, scope, kind, payload, hlc_seq } => {
            put_u32(b, 4);
            b.put_u8(*ttl);
            put_u64(b, *nonce);
            // At a fixed place, so that the shard can name a frame it floods without encoding it again (`framing::SIGNAL_TO_OFFSET`).
            put_u64(b, *from);
            put_u64(b, *to);
            put_node_id(b, sender);
            put_scope(b, scope);
            put_str(b, kind);
            put_bytes(b, payload);
            match hlc_seq {
                None      => b.put_u8(0),
                Some(seq) => { b.put_u8(1); put_u64(b, *seq); }
            }
        }
        WireMessage::SignedData { update, signer, signature } => {
            put_u32(b, 5);
            put_update(b, update);
            put_u64(b, *signer);
            b.put_slice(&signature.0);
            b.put_slice(&signature.1);
        }
    }
}

/// Encode a `WireMessage` to an owned `Bytes` — convenience for call sites that
/// previously did `bincode::encode_into_std_write(msg, buf, cfg)?; buf.freeze()`.
/// Infallible (the codec cannot fail to serialize an in-memory message).
pub fn wire_to_bytes(msg: &WireMessage) -> Bytes {
    let mut b = BytesMut::with_capacity(256);
    encode_wire(&mut b, msg);
    b.freeze()
}

/// Decode one `WireMessage` from `buf`. Rejects trailing bytes (a well-formed frame
/// is consumed exactly).
pub fn decode_wire(buf: &[u8]) -> Result<WireMessage, CodecError> {
    let mut r = Reader::new(buf);
    let msg = match r.u32()? {
        0 => WireMessage::Data(get_update(&mut r)?),
        1 => {
            let sender = get_node_id(&mut r)?;
            let n = r.len()?;
            let mut known_peers = Vec::with_capacity(r.cap_hint(n, 8));
            for _ in 0..n { known_peers.push(get_node_id(&mut r)?); }
            WireMessage::Ping { sender, known_peers }
        }
        2 => {
            let sender = get_node_id(&mut r)?;
            let store_hash = r.u64()?;
            let n = r.len()?;
            let mut bucket_hashes = Vec::with_capacity(r.cap_hint(n, 8));
            for _ in 0..n { bucket_hashes.push(r.u64()?); }
            WireMessage::StateRequest { sender, store_hash, bucket_hashes }
        }
        3 => {
            let n = r.len()?;
            let mut entries = Vec::with_capacity(r.cap_hint(n, 18));
            for _ in 0..n { entries.push(get_sync_entry(&mut r)?); }
            WireMessage::StateResponse { entries }
        }
        4 => {
            let ttl = r.u8()?;
            let nonce = r.u64()?;
            let from = r.u64()?;
            let to = r.u64()?;
            let sender = get_node_id(&mut r)?;
            let scope = get_scope(&mut r)?;
            let kind = r.arc_str()?;
            let payload = r.bytes()?;
            let hlc_seq = match r.u8()? {
                0 => None,
                1 => Some(r.u64()?),
                _ => return Err(CodecError("invalid Option tag")),
            };
            WireMessage::Signal { ttl, nonce, from, to, sender, scope, kind, payload, hlc_seq }
        }
        5 => {
            let update = get_update(&mut r)?;
            let signer = r.u64()?;
            let lo: [u8; 32] = r.take(32)?.try_into().unwrap();
            let hi: [u8; 32] = r.take(32)?.try_into().unwrap();
            WireMessage::SignedData { update, signer, signature: (lo, hi) }
        }
        _ => return Err(CodecError("invalid WireMessage tag")),
    };
    if !r.is_empty() {
        return Err(CodecError("trailing bytes after WireMessage"));
    }
    Ok(msg)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn nid(p: u16) -> NodeId { NodeId::new("127.0.0.1", p).unwrap() }

    fn sample_messages() -> Vec<WireMessage> {
        let upd = GossipUpdate {
            nonce: 0xDEAD_BEEF_0102_0304, sender: 42, ttl: 7, is_tombstone: true,
            timestamp: 0x0001_0002_0003_0004, key: Arc::from("cap/n/k"),
            value: Bytes::from_static(b"hello world payload"),
        };
        vec![
            WireMessage::Data(GossipUpdate { is_tombstone: false, value: Bytes::new(), ..upd.clone() }),
            WireMessage::Data(upd.clone()),
            WireMessage::Ping { sender: nid(7000), known_peers: vec![] },
            WireMessage::Ping { sender: nid(7000), known_peers: vec![nid(7001), nid(7002)] },
            WireMessage::StateRequest { sender: nid(7000), store_hash: 0, bucket_hashes: vec![] },
            WireMessage::StateRequest { sender: nid(7000), store_hash: 99,
                bucket_hashes: vec![0, 1, 0xFFFF_FFFF_FFFF_FFFF, 42] },
            WireMessage::StateResponse { entries: vec![] },
            WireMessage::StateResponse { entries: vec![
                SyncEntry { key: Arc::from("k1"), value: Bytes::from_static(b"v1"), timestamp: 5, is_tombstone: false },
                SyncEntry { key: Arc::from("k2"), value: Bytes::new(), timestamp: 6, is_tombstone: true },
            ] },
            WireMessage::Signal { ttl: 3, nonce: 1, from: 0x1122334455667788, to: 0, sender: nid(7000), scope: SignalScope::Cluster,
                kind: Arc::from("sys.x"), payload: Bytes::from_static(b"p"), hlc_seq: None },
            WireMessage::Signal { ttl: 4, nonce: 2, from: 0x1122334455667788, to: 0, sender: nid(7000), scope: SignalScope::Group(Arc::from("g")),
                kind: Arc::from("g.x"), payload: Bytes::new(), hlc_seq: Some(123) },
            WireMessage::Signal { ttl: 5, nonce: 3, from: 0x1122334455667788, to: 0x99AABBCCDDEEFF01, sender: nid(7000), scope: SignalScope::Individual(nid(7009)),
                kind: Arc::from("i.x"), payload: Bytes::from_static(b"zz"), hlc_seq: None },
            WireMessage::Signal { ttl: 6, nonce: 4, from: 0x1122334455667788, to: 0, sender: nid(7000),
                scope: SignalScope::Groups(vec![Arc::from("a"), Arc::from("b")]),
                kind: Arc::from("gs.x"), payload: Bytes::new(), hlc_seq: Some(0) },
            WireMessage::SignedData { update: upd, signer: 7, signature: ([0xAB; 32], [0xCD; 32]) },
        ]
    }

    /// `sample_messages()` by the names `tests/fixtures/wire/13.txt` gives them.
    const NAMES: [&str; 13] = [
        "data", "data-tombstone", "ping-alone", "ping", "state-request-no-digest", "state-request", "state-response-empty",
        "state-response", "signal-cluster", "signal-group-ordered", "signal-individual", "signal-groups", "signed-data",
    ];

    /// **The bytes of every frame**, whole as they cross: length, version, payload. Each sample is written as it is pinned
    /// and read back as the same message, and there is a sample of every variant and every scope.
    #[tokio::test]
    async fn every_frame_is_the_pinned_bytes() {
        let pinned = crate::wire_fixture::read(crate::wire_fixture::THIS_RELEASE, "frame/");
        assert_eq!(pinned.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>(), NAMES);
        let mut variants = std::collections::BTreeSet::new();
        for (message, (name, bytes)) in sample_messages().iter().zip(&pinned) {
            variants.insert(match message {
                WireMessage::Data(_) => "data",
                WireMessage::Ping { .. } => "ping",
                WireMessage::StateRequest { .. } => "state request",
                WireMessage::StateResponse { .. } => "state response",
                WireMessage::Signal { scope, .. } => match scope {
                    SignalScope::Cluster => "cluster signal",
                    SignalScope::Group(_) => "group signal",
                    SignalScope::Individual(_) => "individual signal",
                    SignalScope::Groups(_) => "groups signal",
                },
                WireMessage::SignedData { .. } => "signed data",
            });
            let mut written = Vec::new();
            crate::framing::write_frame(&mut written, &wire_to_bytes(message)).await.unwrap();
            assert_eq!(&written, bytes, "{name}: written");
            let mut payload = BytesMut::new();
            crate::framing::read_frame(&mut bytes.as_slice(), &mut payload).await.unwrap();
            let read = decode_wire(&payload).unwrap();
            assert_eq!(format!("{read:?}"), format!("{message:?}"), "{name}: read");
        }
        assert_eq!(variants.len(), 9, "{variants:?}");
    }

    #[test]
    fn decode_rejects_truncation_and_trailing_garbage() {
        let m = WireMessage::Ping { sender: nid(7000), known_peers: vec![nid(7001)] };
        let mut full = BytesMut::new();
        encode_wire(&mut full, &m);
        // truncations never panic, always Err
        for cut in 0..full.len() {
            assert!(decode_wire(&full[..cut]).is_err(), "truncation at {cut} must error");
        }
        // trailing garbage rejected
        let mut extra = full.clone();
        extra.put_u8(0xFF);
        assert!(decode_wire(&extra).is_err(), "trailing byte must error");
    }

    #[test]
    fn canonical_update_bytes_matches_golden_tuple() {
        // Golden bytes of the `(nonce, sender, is_tombstone, timestamp, key, value)` tuple that the
        // Ed25519 signature covers — pins the signed-bytes layout (was the bincode tuple encoding).
        const CANON: &[u8] = &[0x44, 0x33, 0x22, 0x11, 0xdd, 0xcc, 0xbb, 0xaa, 0x99, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x01, 0x08, 0x07, 0x06, 0x05, 0x04, 0x03, 0x02, 0x01, 0x0e, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x73, 0x79, 0x73, 0x2f, 0x69, 0x64, 0x65, 0x6e, 0x74, 0x69, 0x74, 0x79, 0x2f, 0x78, 0x14, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x73, 0x69, 0x67, 0x6e, 0x65, 0x64, 0x20, 0x70, 0x61, 0x79, 0x6c, 0x6f, 0x61, 0x64, 0x20, 0x62, 0x79, 0x74, 0x65, 0x73];
        let u = GossipUpdate {
            nonce: 0xAABB_CCDD_1122_3344, sender: 0x99, ttl: 7, is_tombstone: true,
            timestamp: 0x0102_0304_0506_0708, key: Arc::from("sys/identity/x"),
            value: Bytes::from_static(b"signed payload bytes"),
        };
        assert_eq!(canonical_update_bytes(&u), CANON, "canonical signed bytes must match the golden");
    }

    #[test]
    fn data_fast_path_offsets_preserved() {
        // nonce@4, ttl@20, tag = DATA_TAG — the zero-copy forward path depends on these.
        let m = WireMessage::Data(GossipUpdate {
            nonce: 0x1122_3344_5566_7788, sender: 0, ttl: 9, is_tombstone: false,
            timestamp: 0, key: Arc::from("k"), value: Bytes::new(),
        });
        let mut b = BytesMut::new();
        encode_wire(&mut b, &m);
        assert_eq!(&b[0..4], &crate::framing::DATA_TAG, "data tag");
        assert_eq!(&b[crate::framing::NONCE_OFFSET..crate::framing::NONCE_OFFSET + 8],
                   &0x1122_3344_5566_7788u64.to_le_bytes(), "nonce offset");
        assert_eq!(b[crate::framing::TTL_OFFSET], 9, "ttl offset");
    }

    #[test]
    fn adversarial_bytes_never_panic() {
        // Err, never a panic or an allocation the input does not pay for.
        let mut rng = fastrand::Rng::with_seed(0xC0DEC);
        for _ in 0..20_000 {
            let len = rng.usize(0..64);
            let mut v = vec![0u8; len];
            for byte in &mut v { *byte = rng.u8(..); }
            let _ = decode_wire(&v); // must not panic
        }
        // A hostile length prefix (claims gigabytes) must be bounded by the buffer, not allocated.
        let mut oversized = Vec::new();
        oversized.extend_from_slice(&1u32.to_le_bytes());          // Ping tag
        oversized.extend_from_slice(&u64::MAX.to_le_bytes());      // known_peers len = u64::MAX
        assert!(decode_wire(&oversized).is_err(), "oversized length prefix must error, not OOM");
    }
}
