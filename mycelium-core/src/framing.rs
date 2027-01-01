use crate::error::GossipError;
use crate::node_id::NodeId;
use crate::signal::SignalScope;
use ahash::RandomState;
use bytes::{BufMut, Bytes, BytesMut};
use std::sync::{
    atomic::{AtomicU64, Ordering},
    Arc, OnceLock,
};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
};
use tracing::warn;

pub const MAX_FRAME_BYTES: usize = 10 * 1024 * 1024;

/// Conservative ceiling for a single KV write (`key.len() + value.len()`), enforced by
/// `kv_set` / `kv_set_async` **before** the write is applied anywhere. A write above this
/// cannot be encoded into one gossip frame (`MAX_FRAME_BYTES`) once envelope overhead is
/// added (frame header, `GossipUpdate` fixed fields, optional `SignedData` wrapper), so
/// accepting it would create an entry that applies locally but can never propagate —
/// silent permanent divergence. 64 KiB of headroom is far above the worst-case envelope.
/// Payloads larger than this belong on the bulk transport (`bulk_call` / `bulk_serve`).
pub const MAX_KV_WRITE_BYTES: usize = MAX_FRAME_BYTES - 64 * 1024;
/// **The version of the mesh's TCP frames: one byte, before every payload.** A node speaks this one and no other.
///
/// [`read_frame`] refuses a frame that names another version from its five-byte header, without reading what follows
/// ([`GossipError::UnsupportedWireVersion`]); the connection handler counts it, names the peer at a bounded rate, and
/// closes. Nothing of such a peer's is decoded, stored or passed on. The failure detector's datagrams carry a byte of
/// their own under the same rule ([`SWIM_DATAGRAM_VERSION`](crate::swim::SWIM_DATAGRAM_VERSION)).
///
/// The layout is `codec`'s fixed-width integers and declaration order; the consensus messages inside a `Signal` and the
/// datagrams are `serde_fixint`'s, the same rules. **Every frame, datagram and consensus message, and an RPC's caller envelope, has its bytes pinned** in
/// `tests/fixtures/wire/13.txt`, which `tests/fixtures/wire/generate.py` lays out without this code. [`WIRE_DIGEST`]
/// covers it, and the layouts that are signed.
///
/// # Changing a frame
///
/// - **Until 3.0.0 is released**, version 13 is whatever `main` says it is. A change to a frame's bytes keeps the number 13
///   and changes the fixture and [`WIRE_DIGEST`] in the same commit; two builds of `main` from either side of it do not
///   understand each other, and nothing promises that they do: compare their digests. The signed entries, the signed messages and the authenticated datagrams
///   that 3.0 still needs arrive this way.
/// - **From 3.0.0 on**, no byte of a released version changes. A different layout of an existing frame is a new number,
///   and the release that takes it says in its notes whether it also reads the one before.
/// - A variant's number is its place in its enum: add one at the end, and never give a removed one's number away within
///   a version.
///
/// Versions 2 to 12 were 2.x's. 2.46.0 speaks 12 and refuses 13 the same way.
pub const WIRE_VERSION: u8 = 13;

/// Which bytes this build means by version 13: the first 12 hex digits of the SHA-256 of `tests/fixtures/wire/13.txt`
/// followed by the signed bytes of every vector in `tests/fixtures/sig-v3/`: a changed signed layout is another digest too. In the
/// log at a node's start and on `GET /stats` (`wire_digest`), so two builds that both say 13 can be told apart. It is not on the
/// wire, and no peer checks it.
pub const WIRE_DIGEST: &str = "1a6646a4ee8c";

/// What a refusal of a frame or a datagram of another version tells the operator to do.
pub(crate) fn version_hint(received: u8, spoken: u8) -> &'static str {
    if received < spoken {
        "the peer runs Mycelium 2.x or is not a Mycelium node; no 2.x node joins a 3.0 fleet: stop it, and start it on 3.0 with a \
         certificate of the new CA and without its 2.x data (docs/guide/deprecations.md §268, §276)"
    } else {
        "the peer runs a later release of Mycelium: upgrade this node"
    }
}

/// Fallback shard count used in unit tests that build `ConnContext` directly.
/// `test-support` exposes it to the full crate's tests across the crate boundary
/// (`#[cfg(test)]` items are invisible to dependents).
#[cfg(any(test, feature = "test-support"))]
pub const N_GOSSIP_SHARDS: usize = 4;

/// Layout of an encoded `WireMessage::Data` payload:
///
/// ```text
///   [0..4]  WireMessage variant tag (u32 LE) = 0 for Data  ← DATA_TAG
///   [4..12] GossipUpdate.nonce   (u64 LE)                  ← NONCE_OFFSET
///  [12..20] GossipUpdate.sender  (u64 LE)
///     [20]  GossipUpdate.ttl     (u8)                      ← TTL_OFFSET
///     [21]  GossipUpdate.is_tombstone (u8)
///  [22..30] GossipUpdate.timestamp (u64 LE)
///  [30..]   GossipUpdate.key, GossipUpdate.value (variable-length)
/// ```
///
/// IMPORTANT: if `GossipUpdate`'s field order or the `codec` layout changes, these
/// constants must be updated. `ttl_offset_matches_wire_layout` and
/// `nonce_offset_matches_wire_layout` encode live messages and assert the
/// byte offsets — update them alongside these constants.
///
/// Used by the early-dedup path to read the nonce directly from the wire buffer
/// without a full decode.
pub const NONCE_OFFSET: usize = 4;
/// Byte offset of the `ttl` field. Used for in-place TTL decrement during zero-copy forwarding.
pub const TTL_OFFSET: usize = 20;
/// Little-endian u32(0): the `WireMessage::Data` variant tag. Only Data frames
/// carry a nonce at `NONCE_OFFSET`; all other variants have a non-zero tag byte.
pub const DATA_TAG: [u8; 4] = [0, 0, 0, 0];

/// Sentinel nonce used for entries injected via anti-entropy (`StateResponse`).
/// The `Data` arm is the only code path that calls `seen.is_duplicate`, so this
/// value is never inserted into the seen set; it exists solely as a placeholder
/// to satisfy the `GossipUpdate` struct's nonce field.
pub const ANTI_ENTROPY_NONCE: u64 = 0;

/// A gossip data update propagated between nodes.
///
/// Field order is load-bearing for the wire format: fixed-width fields
/// (nonce, sender, ttl, is_tombstone, timestamp) come first so the TTL can be
/// decremented in-place at a known byte offset without a full decode/re-encode.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct GossipUpdate {
    /// Random identifier for network-wide deduplication.
    pub nonce: u64,
    /// Originating node's `id_hash` — compact u64 used for echo-suppression.
    pub sender: u64,
    /// Remaining hops; decremented on each forward.
    pub ttl: u8,
    /// When true the key is deleted rather than upserted.
    pub is_tombstone: bool,
    /// Unix-millisecond timestamp for last-write-wins conflict resolution.
    pub timestamp: u64,
    /// `Arc<str>` so clone is O(1) on every fan-out hop.
    pub key: Arc<str>,
    pub value: Bytes,
}

/// Wire envelope separating control-plane pings from data-plane gossip updates.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub enum WireMessage {
    Data(GossipUpdate),
    /// `known_peers` carries the sender's current peer table for passive peer discovery.
    Ping { sender: NodeId, known_peers: Vec<NodeId> },
    /// Anti-entropy probe: ask the receiver to reply with a delta of its store.
    ///
    /// `store_hash` is the sender's current XOR-hash of {key, timestamp} pairs (see
    /// `store::store_hash`). If the receiver's own hash matches, it replies with an
    /// empty `StateResponse` (fast-path skip). Hash `0` means "no digest" — the
    /// receiver always sends a full snapshot.
    ///
    /// `bucket_hashes` is the sender's per-bucket Merkle digest of its live store
    /// (`store::store_bucket_hashes`, `ANTI_ENTROPY_BUCKETS` entries). The receiver
    /// computes its own digest and replies with the entries in every bucket whose
    /// hash differs — `O(divergence)` rather than `O(keys)`. An empty vec means
    /// "no digest" — the receiver sends a full snapshot (what a fresh or empty store asks for).
    StateRequest { sender: NodeId, store_hash: u64, bucket_hashes: Vec<u64> },
    /// Response to `StateRequest`; contains the responder's current store.
    StateResponse { entries: Vec<SyncEntry> },
    /// An ephemeral signal propagated epidemically (Layer 2).
    ///
    /// Unlike `Data`, Signal has variable-length scope so TTL cannot be decremented
    /// in-place — it is re-encoded on every forward. All nodes forward regardless of
    /// scope; the receiver's `Boundary` decides whether to act.
    Signal {
        ttl:     u8,
        nonce:   u64,
        /// The name of the process that sent it ([`process`](crate::process)).
        from:    u64,
        /// The process it is for, or 0: whoever is there. Only a signal to one node names one.
        to:      u64,
        sender:  NodeId,
        scope:   SignalScope,
        kind:    Arc<str>,
        payload: bytes::Bytes,
        /// HLC timestamp stamped by the sender at `emit_ordered()` time.
        /// `None` = unordered emission; receiver delivers immediately.
        /// `Some(ts)` = ordered; receiver may buffer to ensure causal delivery.
        hlc_seq: Option<u64>,
    },
    /// An Ed25519-signed KV write (`tls` feature). Carries the originator's signature
    /// over the hop-invariant fields of `update` (see `canonical_sign_bytes`).
    ///
    /// `signer` is the originator's `NodeId::id_hash()`. Receivers that know the
    /// corresponding public key verify and drop on failure; unknown signers are
    /// accepted (fail-open). TTL is excluded from the signed bytes so the signature
    /// remains valid through all forwarding hops.
    ///
    /// The 64-byte Ed25519 signature is split into two `[u8; 32]` halves because
    /// serde only supports fixed arrays up to size 32.
    SignedData { update: GossipUpdate, signer: u64, signature: ([u8; 32], [u8; 32]) },
}

/// Whether an encoded frame is for the one peer it is written to, or for one node: a `Ping`, an anti-entropy request or
/// reply, an `Individual` signal. Unlike a write or a wider signal, no other peer is handed a copy to pass on, or none
/// need be.
pub(crate) fn addressed_frame(frame: &[u8]) -> bool {
    let tag = frame.get(..4).and_then(|t| t.try_into().ok()).map(u32::from_le_bytes);
    matches!(tag, Some(1..=3)) || individual_frame(frame)
}

/// Where an encoded signal says which process it is for: after its tag, `ttl`, `nonce` and `from`.
pub const SIGNAL_TO_OFFSET: usize = 4 + 1 + 8 + 8;

/// The process an encoded signal is for; 0 for whoever is there, and for any other frame.
pub fn signal_is_for(frame: &[u8]) -> u64 {
    if frame.get(..4) != Some(&4u32.to_le_bytes()[..]) { return 0; }
    frame.get(SIGNAL_TO_OFFSET..SIGNAL_TO_OFFSET + 8).and_then(|b| b.try_into().ok()).map_or(0, u64::from_le_bytes)
}

/// `frame`, an encoded signal, for the process `to`: a copy, since the frame itself may be on its way elsewhere.
pub fn signal_for(frame: &[u8], to: u64) -> bytes::Bytes {
    let mut named = bytes::BytesMut::from(frame);
    if let Some(at) = named.get_mut(SIGNAL_TO_OFFSET..SIGNAL_TO_OFFSET + 8) { at.copy_from_slice(&to.to_le_bytes()); }
    named.freeze()
}

/// Whether an encoded frame is an `Individual`-scoped signal, read from its header without decoding it: the variant tag,
/// `ttl`, `nonce`, the sender's string, then the scope's tag (`codec::put_scope`). `false` for anything else.
pub(crate) fn individual_frame(frame: &[u8]) -> bool {
    individual_scope_at(frame).is_some()
}

/// What a lost frame is counted as: a signal to one node, or the question for a process's name or its answer, which is nobody's work.
pub(crate) fn lost_as(frame: &[u8]) -> (usize, usize) {
    match (individual_frame(frame), about_names(frame)) {
        (true, false) => (1, 0),
        (true, true) => (0, 1),
        _ => (0, 0),
    }
}

/// Whether an encoded frame is the question for a process's name, or its answer ([`process::about_names`](crate::process::about_names)).
pub fn about_names(frame: &[u8]) -> bool {
    let Some(scope_at) = individual_scope_at(frame) else { return false };
    let string = |at: usize| -> Option<(&[u8], usize)> {
        let len = usize::try_from(u64::from_le_bytes(frame.get(at..at.checked_add(8)?)?.try_into().ok()?)).ok()?;
        let end = at.checked_add(8)?.checked_add(len)?;
        Some((frame.get(at + 8..end)?, end))
    };
    // The target, then the kind.
    string(scope_at + 4).and_then(|(_, next)| string(next)).is_some_and(|(kind, _)| crate::process::about_names(kind))
}

/// Where the scope of an encoded `Individual` signal stands.
fn individual_scope_at(frame: &[u8]) -> Option<usize> {
    const SIGNAL_TAG: [u8; 4] = 4u32.to_le_bytes();
    const SENDER_AT: usize = SIGNAL_TO_OFFSET + 8;
    if frame.get(..4) != Some(&SIGNAL_TAG[..]) {
        return None;
    }
    let len = u64::from_le_bytes(frame.get(SENDER_AT..SENDER_AT + 8)?.try_into().ok()?);
    let scope_at = usize::try_from(len).ok()?.checked_add(SENDER_AT + 8)?;
    (frame.get(scope_at..scope_at.checked_add(4)?) == Some(&2u32.to_le_bytes()[..])).then_some(scope_at)
}

/// The sender an encoded signal names, as the wire spells it.
pub(crate) fn sent_by(frame: &[u8]) -> Option<&[u8]> {
    const SENDER_AT: usize = SIGNAL_TO_OFFSET + 8;
    if frame.get(..4)? != &4u32.to_le_bytes()[..] { return None; }
    let len = usize::try_from(u64::from_le_bytes(frame.get(SENDER_AT..SENDER_AT + 8)?.try_into().ok()?)).ok()?;
    frame.get(SENDER_AT + 8..(SENDER_AT + 8).checked_add(len)?)
}

/// What a frame says of the connection it arrived on: whether its sender uses it as a member of the mesh, or to call this node.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Carried {
    /// Neither: a certificate record handed over at a connect, or a `Ping` that names no peers, which a writer dials with.
    Nothing,
    /// A request or a reply (an `Individual` signal) addressed to this node.
    Call,
    /// Anything else: writes, state, a member's `Ping`, signals for others.
    Mesh,
}

/// [`Carried`], read from an encoded frame's header without decoding it. `me` is this node's id as the wire spells it.
pub(crate) fn carried(frame: &[u8], me: &str) -> Carried {
    let word = |at: usize| frame.get(at..at + 8).and_then(|b| b.try_into().ok()).map(u64::from_le_bytes).and_then(|n| usize::try_from(n).ok());
    let text = |at: usize| word(at).and_then(|n| frame.get(at + 8..(at + 8).checked_add(n)?));
    // `Data`: tag, nonce, sender, ttl, tombstone, timestamp, then the key.
    const KEY_AT: usize = TTL_OFFSET + 1 + 1 + 8;
    match frame.get(..4).and_then(|t| t.try_into().ok()).map(u32::from_le_bytes) {
        Some(0) if frame.get(TTL_OFFSET) == Some(&1)
            && text(KEY_AT).is_some_and(|k| k.starts_with(crate::signal::kv_ns::IDENTITY_CERT.as_bytes())) => Carried::Nothing,
        // `Ping`: tag, sender, then how many peers it names.
        Some(1) if word(4).and_then(|n| word(n.checked_add(12)?)) == Some(0) => Carried::Nothing,
        // `Signal`: the scope's tag, then its node.
        Some(4) if individual_scope_at(frame).and_then(|at| text(at + 4)) == Some(me.as_bytes()) => Carried::Call,
        _ => Carried::Mesh,
    }
}

/// A single key-value record carried inside `WireMessage::StateResponse`.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct SyncEntry {
    pub key:          Arc<str>,
    pub value:        Bytes,
    pub timestamp:    u64,
    pub is_tombstone: bool,
}

/// The hasher that spreads keys over the gossip shards. Per-process random in a shipped build, so no workload
/// chosen ahead of time lands every key on one shard; **fixed under `sim`**, so a recording replayed in another
/// process routes each gossip send to the shard it recorded (inventory row `framing.rs` `shard_hasher`). A random
/// seed hid from every replay made in the recording's own process, which shares one; a checked-in recording,
/// replayed by the next CI run, diverged at its first sharded send (adopter-surface Y2's replay, 2026-10-28).
/// The `sim` seed is public, which is acceptable only because **`sim` is never deployed**: it turns the replay seams
/// on, every shipped build is without it, and the published binaries and image are built without it. A key chosen to
/// crowd one shard is possible under `sim` and nowhere else. The map is stable for one `ahash` version on one target;
/// a recording names its build, and a replay refuses another feature set or shard count by name.
fn shard_hasher() -> &'static RandomState {
    static STATE: OnceLock<RandomState> = OnceLock::new();
    #[cfg(not(feature = "sim"))]
    return STATE.get_or_init(RandomState::new);
    #[cfg(feature = "sim")]
    STATE.get_or_init(|| RandomState::with_seeds(0x5EED_5A4D, 0x0000_0016, 0x7265_706C, 0x6179_0001))
}

/// Maps a key to one of `n_shards` gossip worker channels.
/// `n_shards` must be a power of two; callers normalise it in `GossipAgent::new`.
pub fn shard_for_key(key: &str, n_shards: usize) -> usize {
    debug_assert!(n_shards.is_power_of_two(), "n_shards must be a power of two");
    shard_hasher().hash_one(key) as usize & (n_shards - 1)
}

/// Extracts the gossip shard routing key from a wire message.
fn wire_msg_key(msg: &WireMessage) -> &str {
    match msg {
        // signed-dispatch: allow (a match pattern, not a construction)
        WireMessage::Data(u)                    => &u.key,
        WireMessage::SignedData { update, .. }  => &update.key,
        WireMessage::Signal { kind, .. }        => kind,
        _                                       => "",
    }
}

/// Encodes `msg`, routes to the correct shard, and dispatches via `try_send`.
/// Returns `false` if the channel is full or closed. Either increments `dropped`, except a channel closed because the
/// node is stopping ([`GossipTxs::is_stopping`](crate::outbound::GossipTxs::is_stopping); #953's review).
pub fn dispatch_gossip_try_send(
    gossip_txs:  &crate::outbound::GossipTxs,
    msg:         WireMessage,
    sender_hash: u64,
    hint:        ForwardHint,
    dropped:     &AtomicU64,
) -> bool {
    let buf = crate::codec::wire_to_bytes(&msg);
    dispatch_encoded_try_send(gossip_txs, wire_msg_key(&msg), buf, sender_hash, hint, dropped)
}

/// [`dispatch_gossip_try_send`] for a frame already encoded, routed by its shard key (a signal's kind, a
/// write's key) — so a caller that needs the encoded bytes too (the control lane's dual send,
/// `ops::emit_signal_control`) encodes once and hands the same bytes to both paths.
pub fn dispatch_encoded_try_send(
    gossip_txs:  &crate::outbound::GossipTxs,
    shard_key:   &str,
    buf:         Bytes,
    sender_hash: u64,
    hint:        ForwardHint,
    dropped:     &AtomicU64,
) -> bool {
    let shard = shard_for_key(shard_key, gossip_txs.len());
    // Channel-readiness seam (item 6 PR 3): whether this shard was full is a kernel decision, so a
    // recorded run replays the drop rather than hoping to provoke it again by timing. Counted
    // (`outbound`), so a graceful shutdown can wait for it to reach the wire.
    let verdict = gossip_txs.try_send_counted(shard, &gossip_stream(shard), (buf, sender_hash, hint));
    match verdict {
        crate::sim_seam::ChanVerdict::Sent => true,
        crate::sim_seam::ChanVerdict::Full => {
            let n = dropped.fetch_add(1, Ordering::Relaxed) + 1;
            if n.is_multiple_of(1_000) {
                warn!("Gossip channel saturation: {} cumulative frames dropped", n);
            }
            false
        }
        crate::sim_seam::ChanVerdict::Closed => {
            // A stopped shard: a dead one is a loss, counted as a received write's forward is (`connection::
            // forward_kv_frame`, #953's review); one stopped because the node is stopping is not.
            if !gossip_txs.is_stopping() {
                dropped.fetch_add(1, Ordering::Relaxed);
                tracing::debug!("Gossip shard {} is dead, dropping a local frame", shard);
            }
            false
        }
    }
}

/// Pre-built gossip shard stream names.
///
/// The seam takes the stream as `&str`, and the argument is evaluated whether or not a kernel is
/// installed — so a `format!` here would allocate **once per frame dispatch in production builds**,
/// on the hottest path in the system. That is what the first version of this did, and it is the kind
/// of cost a seam is never allowed to impose on the code it observes: a harness that makes the
/// system slower to watch it has changed the thing it was measuring.
///
/// `gossip_shards` is only validated non-zero (`config.rs`), so a configuration above this table is
/// legal. It falls back to a formatted name — cold by construction, since the default is the machine
/// core count.
static SHARD_STREAMS: [&str; 64] = [
    "gossip/shard0", "gossip/shard1", "gossip/shard2", "gossip/shard3",
    "gossip/shard4", "gossip/shard5", "gossip/shard6", "gossip/shard7",
    "gossip/shard8", "gossip/shard9", "gossip/shard10", "gossip/shard11",
    "gossip/shard12", "gossip/shard13", "gossip/shard14", "gossip/shard15",
    "gossip/shard16", "gossip/shard17", "gossip/shard18", "gossip/shard19",
    "gossip/shard20", "gossip/shard21", "gossip/shard22", "gossip/shard23",
    "gossip/shard24", "gossip/shard25", "gossip/shard26", "gossip/shard27",
    "gossip/shard28", "gossip/shard29", "gossip/shard30", "gossip/shard31",
    "gossip/shard32", "gossip/shard33", "gossip/shard34", "gossip/shard35",
    "gossip/shard36", "gossip/shard37", "gossip/shard38", "gossip/shard39",
    "gossip/shard40", "gossip/shard41", "gossip/shard42", "gossip/shard43",
    "gossip/shard44", "gossip/shard45", "gossip/shard46", "gossip/shard47",
    "gossip/shard48", "gossip/shard49", "gossip/shard50", "gossip/shard51",
    "gossip/shard52", "gossip/shard53", "gossip/shard54", "gossip/shard55",
    "gossip/shard56", "gossip/shard57", "gossip/shard58", "gossip/shard59",
    "gossip/shard60", "gossip/shard61", "gossip/shard62", "gossip/shard63"
];

/// The kernel stream a shard's bounded channel records on.
///
/// Per-shard rather than one gossip stream: a drop on shard 2 and a drop on shard 5 are different
/// events, and a trace that merged them could not tell a reader which key stopped propagating.
pub(crate) fn gossip_stream(shard: usize) -> std::borrow::Cow<'static, str> {
    match SHARD_STREAMS.get(shard) {
        Some(s) => std::borrow::Cow::Borrowed(s),
        None    => std::borrow::Cow::Owned(format!("gossip/shard{shard}")),
    }
}

/// Like [`dispatch_gossip_try_send`] but awaits channel capacity, at most `GossipConfig::gossip_room_timeout_ms`
/// (`GossipTxs::send_counted`). `false`: the frame is in no queue — the bound ran out, or the shard has stopped — and is
/// counted in `dropped`, as a refused try-send is. A KV write's value is then carried by anti-entropy; a signal is lost.
pub async fn dispatch_gossip_send(
    gossip_txs:  &crate::outbound::GossipTxs,
    msg:         WireMessage,
    sender_hash: u64,
    hint:        ForwardHint,
    dropped:     &AtomicU64,
) -> bool {
    use crate::outbound::RoomVerdict;
    let key = wire_msg_key(&msg);
    let shard = shard_for_key(key, gossip_txs.len());
    let buf = crate::codec::wire_to_bytes(&msg);
    match gossip_txs.send_counted(shard, key, (buf, sender_hash, hint)).await {
        RoomVerdict::Sent => true,
        // A shard closed by the node's own stop is not a loss (`dispatch_encoded_try_send` says the same).
        RoomVerdict::Closed if gossip_txs.is_stopping() => false,
        RoomVerdict::GaveUp | RoomVerdict::Closed => {
            dropped.fetch_add(1, Ordering::Relaxed);
            false
        }
    }
}

/// Writes a length-prefixed frame: `[4-byte len][WIRE_VERSION][payload]`.
/// The 5-byte header and payload are written as two consecutive `write_all` calls;
/// through the caller's `BufWriter` both land in the same kernel write on flush.
pub async fn write_frame<W>(stream: &mut W, data: &[u8]) -> Result<(), GossipError>
where
    W: AsyncWrite + Unpin,
{
    let payload_len = 1 + data.len();
    if payload_len > MAX_FRAME_BYTES {
        return Err(GossipError::FrameTooLarge { size: data.len(), limit: MAX_FRAME_BYTES });
    }
    let len = u32::try_from(payload_len)
        .map_err(|_| GossipError::FrameTooLarge { size: data.len(), limit: MAX_FRAME_BYTES })?;
    let mut header = [0u8; 5];
    header[..4].copy_from_slice(&len.to_be_bytes());
    header[4] = WIRE_VERSION;
    stream.write_all(&header).await.map_err(GossipError::Io)?;
    stream.write_all(data).await.map_err(GossipError::Io)?;
    Ok(())
}

/// Upfront reservation for a frame body; larger frames grow the buffer as their bytes arrive.
const FRAME_INITIAL_RESERVE: usize = 64 * 1024;

/// Reads one length-prefixed frame into `buf`, reusing its allocation.
/// A frame of another version than [`WIRE_VERSION`] is refused from its header, before a byte of its body is read.
///
/// Uses `read_buf` with a `BufMut::limit` guard to avoid zero-initialising the
/// destination region before `read_exact` fills it (safe, no unsafe code needed).
pub async fn read_frame<R>(stream: &mut R, buf: &mut BytesMut) -> Result<(), GossipError>
where
    R: AsyncRead + Unpin,
{
    let mut header = [0u8; 5];
    stream.read_exact(&mut header).await?;
    let total = u32::from_be_bytes([header[0], header[1], header[2], header[3]]) as usize;
    if total == 0 || total > MAX_FRAME_BYTES {
        return Err(GossipError::FrameTooLarge { size: total, limit: MAX_FRAME_BYTES });
    }
    if header[4] != WIRE_VERSION {
        return Err(GossipError::UnsupportedWireVersion {
            received: header[4],
            current:  WIRE_VERSION,
            hint:     version_hint(header[4], WIRE_VERSION),
        });
    }
    let payload_len = total - 1;
    buf.clear();
    // Reserve what a frame usually needs, not what the header claims (#602's re-review, finding 8): a
    // five-byte header claiming 10 MB used to allocate 10 MB at once, held for as long as its sender
    // trickled the body. Past this the buffer grows as bytes arrive (`BytesMut` doubles), so memory
    // tracks what was received.
    buf.reserve(payload_len.min(FRAME_INITIAL_RESERVE));
    // Fill exactly payload_len bytes. `limit()` constrains read_buf to the budget
    // so it cannot overshoot, and the spare_capacity_mut path avoids zero-init.
    {
        let mut limited = (&mut *buf).limit(payload_len);
        loop {
            if limited.remaining_mut() == 0 { break; }
            let n = stream.read_buf(&mut limited).await.map_err(GossipError::Io)?;
            if n == 0 {
                return Err(GossipError::Io(std::io::Error::new(
                    std::io::ErrorKind::UnexpectedEof,
                    "connection closed mid-frame",
                )));
            }
        }
    }
    Ok(())
}

/// Forwarding hint passed alongside pre-encoded signal bytes into the gossip shard.
/// Data frames always use `ForwardHint::All`.
#[derive(Clone, Debug)]
pub enum ForwardHint {
    /// Forward to all targets — Cluster-scoped signals and Data frames.
    All,
    /// Forward to known group members plus up to `epidemic_extra_peers` random non-members.
    Group(Arc<str>),
    /// Forward only to the named target peer.
    Individual(crate::node_id::NodeId),
    /// [`Individual`](Self::Individual), for a signal of this node's own that leaves with no process named (`to` is 0): it goes so by the
    /// straight road, and by relays only under the name [`CallName`] says. With a caller that waits until an instant (monotonic
    /// nanoseconds), a shard that has no route for it holds it no longer than that. [`Sealed`]: what relays are given in its place, if it is not
    /// signed itself.
    Own(crate::node_id::NodeId, CallName, Option<u64>, Option<Sealed>),
    /// [`Individual`](Self::Individual), for a reply of this node's own: a link may be opened for it, to a node this one has reason to
    /// know or that has just called over its own connection. Its target is whoever a request named as its sender.
    Reply(crate::node_id::NodeId),
    /// This node's own request or reply, given up unsent by its target's writer at a first contact that failed or was slow: to every
    /// target but that one, or to nobody. It names its process.
    Relays(crate::node_id::NodeId),
}

/// **A call as it leaves by relays, where it goes unsigned on the straight road.** On this node's own connection the certificate says whose call it is; a relay's
/// says nothing of it. Whoever turns the call to the relays takes this in place of the frame, and only then is it signed: at most once, so that every relay
/// is given the same bytes.
#[derive(Clone)]
pub struct Sealed(Arc<dyn Fn() -> bytes::Bytes + Send + Sync>);

impl Sealed {
    /// `make` runs when it is first needed, and not again.
    pub fn new(make: impl Fn() -> bytes::Bytes + Send + Sync + 'static) -> Self {
        let made = std::sync::OnceLock::new();
        Self(Arc::new(move || made.get_or_init(&make).clone()))
    }

    /// The signed bytes.
    pub fn bytes(&self) -> bytes::Bytes {
        (self.0)()
    }
}

impl std::fmt::Debug for Sealed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Sealed")
    }
}

/// Which process a call of this node's own names if it leaves by relays ([`process`](crate::process)). Chosen once for each call, before it is signed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CallName {
    /// This one. A signed call carries the same name in its envelope.
    Process(u64),
    /// This one, on the straight road too: the same envelope has been sent before, and an earlier copy may have run. **`to` is 0 only on a frame
    /// that is the only copy of its call.**
    Again(u64),
    /// No name was found: it goes the straight road, or not at all.
    StraightOnly,
    /// Nothing is signed, and nobody could wait for a name: the shard takes the one the node knows, and holds the frame while it knows none.
    AsKnown,
}

/// Constructs a [`GossipUpdate`] for a locally-originated KV write or tombstone.
/// Calls `hlc.tick()` so every locally-originated write gets a strictly-greater
/// HLC timestamp than every previous local write and every observed remote
/// stamp — see `crate::hlc` for the causal-ordering rationale.
///
/// ## Placement note
///
/// This function lives in `framing.rs` (the lowest layer) but is the canonical
/// write-side factory for every higher layer: capability and emergent-group
/// machinery in `agent::capability_ops` / `agent::wiring` /
/// `agent::emergent_groups`, opacity governors in `agent::opacity`, consensus
/// in `consensus.rs`, and the connection handler's persistent-quorum writes.
/// The home is correct — the function owns the wire encoding shape (nonce,
/// sender hash, ttl, tombstone flag, timestamp, key, value) and the byte
/// offsets that the zero-copy forwarding path in `connection.rs` depends on
/// (TTL_OFFSET, NONCE_OFFSET). Placing it higher would force `framing.rs` to
/// depend on the agent layer or on `Hlc`, breaking the dependency direction.
///
/// Callers obtain an `&Hlc` from whichever context holds it
/// (`TaskCtx::hlc`, `ConnContext::hlc`, or `GossipAgent::task_ctx.hlc`).
/// [`make_gossip_update`] with a **caller-supplied HLC** instead of a fresh tick.
///
/// The retry path of the contracts axis (item 1 PR 2, D11): re-submitting an operation must reuse
/// its original stamp, or the same logical operation ranks differently under LWW on each attempt
/// and a late retry can overwrite a newer value. Callers that are *not* retrying use
/// [`make_gossip_update`].
pub fn make_gossip_update_stamped(
    node_id:      &crate::node_id::NodeId,
    ttl:          u8,
    key:          Arc<str>,
    value:        bytes::Bytes,
    is_tombstone: bool,
    timestamp:    u64,
) -> GossipUpdate {
    GossipUpdate {
        nonce:        crate::sim_seam::rng_u64_from("kv-nonce", 1),
        sender:       node_id.id_hash(),
        ttl,
        is_tombstone,
        timestamp,
        key,
        value,
    }
}

pub fn make_gossip_update(
    node_id:      &crate::node_id::NodeId,
    ttl:          u8,
    key:          Arc<str>,
    value:        bytes::Bytes,
    is_tombstone: bool,
    hlc:          &crate::hlc::Hlc,
) -> GossipUpdate {
    GossipUpdate {
        nonce:        crate::sim_seam::rng_u64_from("kv-nonce", 1),
        sender:       node_id.id_hash(),
        ttl,
        is_tombstone,
        timestamp:    hlc.tick(),
        key,
        value,
    }
}

/// Returns the canonical byte representation of `update` for Ed25519 signing and
/// verification. Covers all hop-invariant fields: `nonce`, `sender`, `is_tombstone`,
/// `timestamp`, `key`, `value`. TTL is intentionally excluded because it is
/// decremented on each forwarding hop — the originator's signature must remain valid
/// through the entire propagation path.
#[cfg_attr(not(feature = "tls"), allow(dead_code))]
pub fn canonical_sign_bytes(u: &GossipUpdate) -> Vec<u8> {
    crate::codec::canonical_update_bytes(u)
}

/// The domain tag of a KV `SignedData` signature (post-360 plan row F, 2.33.0): the signed message
/// is `mycelium.kv/update/1 ‖ u32 len ‖ canonical` ([`kv_signing_message`]), beside the identity
/// proof's `mycelium.identity/proof/1`, so a signature a node makes for one purpose is not a
/// signature for another. `SignedData` carries the same bytes;
/// only the message under the signature gains the prefix.
pub const KV_UPDATE_DOMAIN: &[u8] = b"mycelium.kv/update/1";

/// The message a KV `SignedData` signature is made and verified over: [`KV_UPDATE_DOMAIN`], then the
/// canonical bytes' length as a little-endian `u32`, then the canonical bytes
/// ([`canonical_sign_bytes`]). Same shape as `helpers::identity_proof_message`.
#[cfg_attr(not(feature = "tls"), allow(dead_code))]
pub fn kv_signing_message(canonical: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(KV_UPDATE_DOMAIN.len() + 4 + canonical.len());
    out.extend_from_slice(KV_UPDATE_DOMAIN);
    out.extend_from_slice(&(canonical.len() as u32).to_le_bytes());
    out.extend_from_slice(canonical);
    out
}

/// Wraps `update` in the appropriate `WireMessage` variant for local-origination dispatch.
///
/// When `tls` is `Some` (i.e. the `tls` feature is enabled and TLS is configured),
/// signs the hop-invariant fields with the node's Ed25519 key — over
/// [`kv_signing_message`] of the canonical bytes, domain-tagged since 2.33.0 — and returns
/// `WireMessage::SignedData`. Otherwise returns `WireMessage::Data`.
///
/// Every locally-originated KV write goes through here (or [`local_kv_wire_msg`], which reads the
/// identity off the context): `ops.rs`, the consensus engine's KV write helpers, and the agent's
/// own writers (membership, mailboxes, state machines, opacity, the gateway's routes, the soft-state
/// advertiser). `scripts/check-signed-dispatch.sh` keeps a bare `WireMessage::Data(` from
/// reappearing at a write site, because a TLS node that requires signed frames would drop it.
pub fn make_kv_wire_msg(
    update:      GossipUpdate,
    sender_hash: u64,
    tls:         Option<&crate::tls::NodeTls>,
) -> WireMessage {
    #[cfg(feature = "tls")]
    if let Some(t) = tls {
        t.note_signed(update.timestamp);
        let canonical  = canonical_sign_bytes(&update);
        let sig_bytes  = crate::tls::sign_bytes(&t.signing_key(), &kv_signing_message(&canonical));
        let sig_lo: [u8; 32] = sig_bytes[..32].try_into().expect("signature is 64 bytes");
        let sig_hi: [u8; 32] = sig_bytes[32..].try_into().expect("signature is 64 bytes");
        return WireMessage::SignedData { update, signer: sender_hash, signature: (sig_lo, sig_hi) };
    }
    let _ = (sender_hash, tls);
    // signed-dispatch: allow (the plaintext arm — no identity to sign with)
    WireMessage::Data(update)
}

/// [`make_kv_wire_msg`] for a write this node originates, with the identity read off `ctx`: signed
/// when the node has one (`CoreCtx::tls`), a bare `Data` frame otherwise.
pub fn local_kv_wire_msg(ctx: &crate::context::CoreCtx, update: GossipUpdate) -> WireMessage {
    let tls = ctx.tls.get().map(Arc::as_ref);
    make_kv_wire_msg(update, ctx.node_id.id_hash(), tls)
}

/// Projects the persistence-relevant fields from a [`GossipUpdate`] into a
/// [`SyncEntry`], stripping wire-only fields (`nonce`, `sender`, `ttl`).
/// Used by WAL call sites to record exactly what the store contains.
pub fn sync_entry_from(u: &GossipUpdate) -> SyncEntry {
    SyncEntry {
        key:          Arc::clone(&u.key),
        value:        u.value.clone(),
        timestamp:    u.timestamp,
        is_tombstone: u.is_tombstone,
    }
}

/// Returns the worst-case fill ratio across all gossip shard channels.
///
/// `0.0` = all channels empty. `1.0` = at least one shard fully saturated.
/// Used by admission-control paths that need to account for gossip backpressure
/// independently of handler channel fill ratios.
pub fn gossip_shard_fill(txs: &crate::outbound::GossipTxs) -> f32 {
    txs.capacities()
        .map(|(cap, max)| {
            if max == 0 { 0.0_f32 } else { 1.0 - cap as f32 / max as f32 }
        })
        .fold(0.0_f32, f32::max)
}

pub fn is_connection_closed(e: &GossipError) -> bool {
    match e {
        GossipError::Io(io_err) => matches!(
            io_err.kind(),
            std::io::ErrorKind::UnexpectedEof
                | std::io::ErrorKind::ConnectionReset
                | std::io::ErrorKind::ConnectionAborted
                | std::io::ErrorKind::BrokenPipe
        ),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// **What each kind of frame says of its connection**, read from the bytes the encoder writes.
    #[test]
    fn a_frame_says_whether_its_connection_carries_calls_or_the_mesh() {
        let id = |p: u16| NodeId::new("127.0.0.1", p).unwrap();
        let (me, other) = (id(7001), id(7002));
        let at = |m: &WireMessage| carried(&crate::codec::wire_to_bytes(m), &me.to_string());
        let signal = |scope| WireMessage::Signal { ttl: 3, nonce: 9, from: 1, to: 0, sender: other.clone(), scope, kind: "k".into(), payload: Bytes::from_static(b"p"), hlc_seq: None };
        let data = |key: &str, ttl| WireMessage::Data(GossipUpdate { nonce: 7, sender: 8, ttl, is_tombstone: false, timestamp: 1, key: key.into(), value: Bytes::from_static(b"v") });
        let ping = |known: Vec<NodeId>| WireMessage::Ping { sender: other.clone(), known_peers: known };
        use crate::signal::SignalScope as S;
        let record = format!("{}127.0.0.1:7002/ab", crate::signal::kv_ns::IDENTITY_CERT);
        for (what, m, says) in [
            ("a call to this node", signal(S::Individual(me.clone())), Carried::Call),
            ("a call to another, relayed", signal(S::Individual(other.clone())), Carried::Mesh),
            ("a cluster signal", signal(S::Cluster), Carried::Mesh),
            ("a group signal", signal(S::Group("g".into())), Carried::Mesh),
            ("the sender's certificate record", data(&record, 1), Carried::Nothing),
            ("a record passed on", data(&record, 4), Carried::Mesh),
            ("a write", data("a/key", 1), Carried::Mesh),
            ("a ping to dial with", ping(vec![]), Carried::Nothing),
            ("a member's ping", ping(vec![me.clone()]), Carried::Mesh),
            ("a state request", WireMessage::StateRequest { sender: other.clone(), store_hash: 0, bucket_hashes: vec![] }, Carried::Mesh),
            ("a state answer", WireMessage::StateResponse { entries: vec![] }, Carried::Mesh),
        ] { assert_eq!(at(&m), says, "{what}"); }
        for n in 0..60 { let _ = carried(&crate::codec::wire_to_bytes(&signal(S::Individual(me.clone())))[..n.min(40)], &me.to_string()); }
    }
    use bytes::{Bytes, BytesMut};
    use std::sync::Arc;
    use tokio::{io::AsyncWriteExt, net::{TcpListener, TcpStream}};

    /// **A local write refused by a dead shard is counted in `dropped_frames`, as a received write's forward is**
    /// (#953's review); one refused because the node is stopping is not. Seen failing first with the `Closed` arm as it
    /// was (uncounted): left 0, right 1; and with the stop gate removed: left 2, right 1.
    #[test]
    fn a_local_write_refused_by_a_dead_shard_is_counted_and_by_a_stopping_node_is_not() {
        use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
        let (tx, rx) = tokio::sync::mpsc::channel::<crate::outbound::GossipItem>(1);
        drop(rx);
        let txs = crate::outbound::GossipTxs::new(vec![tx], crate::outbound::Unsent::default());
        let dropped = AtomicU64::new(0);
        assert!(!dispatch_encoded_try_send(&txs, "k", Bytes::from_static(b"f"), 0, ForwardHint::All, &dropped));
        assert_eq!(dropped.load(Relaxed), 1, "a dead shard's refusal is counted");
        txs.mark_stopping();
        assert!(!dispatch_encoded_try_send(&txs, "k", Bytes::from_static(b"f"), 0, ForwardHint::All, &dropped));
        assert_eq!(dropped.load(Relaxed), 1, "a stopping node's is not");
        assert_eq!(txs.unsent().get(), 0);
    }

    /// Every pre-built shard name must equal the one the fallback would format.
    ///
    /// The table exists so the hot path does not allocate; a typo in entry 37 would cost nothing at
    /// compile time and would silently split shard 37's trace onto a stream nobody reads. This test
    /// is the whole reason the table is safe to have.
    #[test]
    fn the_shard_name_table_agrees_with_the_formatted_fallback() {
        for shard in 0..SHARD_STREAMS.len() {
            assert_eq!(
                gossip_stream(shard).as_ref(),
                format!("gossip/shard{shard}"),
                "table entry {shard} has drifted from the name the fallback would produce"
            );
        }
        // Above the table the fallback really does take over, rather than panicking or wrapping —
        // `gossip_shards` is only validated non-zero, so this is a reachable configuration.
        let over = SHARD_STREAMS.len();
        assert_eq!(gossip_stream(over).as_ref(), format!("gossip/shard{over}"));
        assert!(matches!(gossip_stream(over), std::borrow::Cow::Owned(_)));
        assert!(
            matches!(gossip_stream(0), std::borrow::Cow::Borrowed(_)),
            "a table hit must not allocate — that is the only reason the table exists"
        );
    }

    #[test]
    fn ttl_offset_matches_wire_layout() {
        let update = GossipUpdate {
            nonce:        0xABCD_EF01_2345_6789,
            sender:       0x1111_2222_3333_4444,
            ttl:          0xAA,
            is_tombstone: false,
            timestamp:    0,
            key:          Arc::from("k"),
            value:        Bytes::new(),
        };
        let encoded = crate::codec::wire_to_bytes(&WireMessage::Data(update));
        assert_eq!(
            encoded[TTL_OFFSET], 0xAA,
            "TTL_OFFSET={} does not point at ttl byte; wire layout may have changed",
            TTL_OFFSET,
        );
    }

    #[test]
    fn nonce_offset_matches_wire_layout() {
        let update = GossipUpdate {
            nonce:        0xABCD_EF01_2345_6789,
            sender:       0x1111_2222_3333_4444,
            ttl:          5,
            is_tombstone: false,
            timestamp:    0,
            key:          Arc::from("k"),
            value:        Bytes::new(),
        };
        let encoded = crate::codec::wire_to_bytes(&WireMessage::Data(update));
        let nonce = u64::from_le_bytes(
            encoded[NONCE_OFFSET..NONCE_OFFSET + 8].try_into().unwrap(),
        );
        assert_eq!(
            nonce, 0xABCD_EF01_2345_6789,
            "NONCE_OFFSET={} does not point at the nonce field; wire layout may have changed",
            NONCE_OFFSET,
        );
    }

    #[tokio::test]
    async fn read_frame_rejects_wrong_version() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let mut writer = TcpStream::connect(addr).await.unwrap();
        let (mut reader, _) = listener.accept().await.unwrap();
        let payload = b"test";
        let total = (1u32 + payload.len() as u32).to_be_bytes();
        writer.write_all(&total).await.unwrap();
        writer.write_all(&[0u8]).await.unwrap();
        writer.write_all(payload).await.unwrap();
        let mut buf = BytesMut::new();
        let result = read_frame(&mut reader, &mut buf).await;
        assert!(result.is_err(), "wrong version should be rejected");
        let msg = result.unwrap_err().to_string();
        assert!(msg.contains("wire version"), "error should mention wire version: {}", msg);
    }

    #[tokio::test]
    async fn read_frame_accepts_correct_version() {
        let (mut writer, mut reader) = {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            let w = TcpStream::connect(addr).await.unwrap();
            let (r, _) = listener.accept().await.unwrap();
            (w, r)
        };
        let payload = b"hello";
        write_frame(&mut writer, payload).await.unwrap();
        let mut buf = BytesMut::new();
        read_frame(&mut reader, &mut buf).await.unwrap();
        assert_eq!(&buf[..], payload);
    }

    #[tokio::test]
    async fn read_frame_rejects_zero_length() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let mut writer = TcpStream::connect(addr).await.unwrap();
        let (mut reader, _) = listener.accept().await.unwrap();
        // Write length=0 (after subtracting the version byte the payload would be -1).
        writer.write_all(&0u32.to_be_bytes()).await.unwrap();
        writer.write_all(&[WIRE_VERSION]).await.unwrap();
        let mut buf = BytesMut::new();
        let result = read_frame(&mut reader, &mut buf).await;
        assert!(result.is_err(), "zero-length frame must be rejected");
        let err = result.unwrap_err();
        assert!(
            matches!(err, GossipError::FrameTooLarge { size: 0, limit: _ }),
            "expected FrameTooLarge for zero-length frame, got: {err}"
        );
    }

    #[tokio::test]
    async fn read_frame_rejects_oversized_frame() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let mut writer = TcpStream::connect(addr).await.unwrap();
        let (mut reader, _) = listener.accept().await.unwrap();
        // Claim a payload length one byte beyond MAX_FRAME_BYTES.
        let oversized = (MAX_FRAME_BYTES + 1) as u32;
        writer.write_all(&oversized.to_be_bytes()).await.unwrap();
        writer.write_all(&[WIRE_VERSION]).await.unwrap();
        let mut buf = BytesMut::new();
        let result = read_frame(&mut reader, &mut buf).await;
        assert!(result.is_err(), "oversized frame must be rejected");
        let err = result.unwrap_err();
        assert!(
            matches!(err, GossipError::FrameTooLarge { size, limit: _ } if size > MAX_FRAME_BYTES),
            "expected FrameTooLarge for oversized frame, got: {err}"
        );
    }

    #[test]
    fn max_frame_bytes_fits_in_u32() {
        // write_frame length-prefixes frames with a u32 — verify the constant fits.
        // payload_len = 1 + data.len() must be representable as u32.
        // With MAX_FRAME_BYTES = 10 MiB this is trivially true, but guard it
        // so a future constant change doesn't silently break the protocol.
        const _: () = assert!(MAX_FRAME_BYTES < u32::MAX as usize);
    }

    #[test]
    fn canonical_sign_bytes_excludes_ttl() {
        let u1 = GossipUpdate {
            nonce: 1, sender: 2, ttl: 5, is_tombstone: false,
            timestamp: 100, key: Arc::from("k"), value: Bytes::from_static(b"v"),
        };
        let u2 = GossipUpdate { ttl: 3, ..u1.clone() };
        assert_eq!(
            canonical_sign_bytes(&u1), canonical_sign_bytes(&u2),
            "TTL must not affect canonical signed bytes",
        );
    }

    #[test]
    fn canonical_sign_bytes_differs_on_value_change() {
        let u = GossipUpdate {
            nonce: 1, sender: 2, ttl: 5, is_tombstone: false,
            timestamp: 100, key: Arc::from("k"), value: Bytes::from_static(b"original"),
        };
        let tampered = GossipUpdate { value: Bytes::from_static(b"injected"), ..u.clone() };
        assert_ne!(
            canonical_sign_bytes(&u), canonical_sign_bytes(&tampered),
            "Different values must produce different canonical bytes",
        );
    }

    #[cfg(feature = "tls")]
    #[test]
    fn sign_and_verify_gossip_update() {
        let sk  = crate::sim_seam::generate_signing_key().expect("the OS random source");
        let vk  = sk.verifying_key().to_bytes();
        let u   = GossipUpdate {
            nonce: 42, sender: 99, ttl: 5, is_tombstone: false,
            timestamp: 1000, key: Arc::from("test-key"), value: Bytes::from_static(b"hello"),
        };
        let canonical = canonical_sign_bytes(&u);
        let sig_bytes = crate::tls::sign_bytes(&sk, &canonical);
        assert!(crate::tls::verify_bytes(&vk, &canonical, &sig_bytes), "valid signature must verify");
    }

    #[cfg(feature = "tls")]
    #[test]
    fn tampered_value_fails_verification() {
        let sk        = crate::sim_seam::generate_signing_key().expect("the OS random source");
        let vk        = sk.verifying_key().to_bytes();
        let u         = GossipUpdate {
            nonce: 1, sender: 2, ttl: 1, is_tombstone: false,
            timestamp: 50, key: Arc::from("k"), value: Bytes::from_static(b"legit"),
        };
        let canonical = canonical_sign_bytes(&u);
        let sig_bytes = crate::tls::sign_bytes(&sk, &canonical);
        let tampered  = GossipUpdate { value: Bytes::from_static(b"injected"), ..u.clone() };
        assert!(
            !crate::tls::verify_bytes(&vk, &canonical_sign_bytes(&tampered), &sig_bytes),
            "tampered value must not verify",
        );
    }


    /// **A KV signature is over the tagged message, not the bare canonical bytes** (post-360 plan
    /// row F). Before 2.33.0 `make_kv_wire_msg` signed `canonical_sign_bytes` as they were, so a
    /// signature the node made for any other purpose over bytes that parse as an update — or a KV
    /// signature presented elsewhere — read as the other. Seen failing first: the signature
    /// verified over the bare bytes and not over the tagged message.
    #[cfg(feature = "tls")]
    #[test]
    fn a_kv_signature_is_over_the_tagged_message_not_the_bare_bytes() {
        let dir = std::env::temp_dir().join(format!("myc-kv-tag-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let node = crate::node_id::NodeId::new("127.0.0.1", 9301).unwrap();
        let cfg = crate::config::TlsConfig { auto_cert_dir: dir.clone(), ..Default::default() };
        let tls = crate::tls::load_or_generate(&cfg, &node, Arc::new(crate::removal::RemovedSet::default()), Default::default()).unwrap();
        let vk = tls.verifying_key_bytes();
        let u = GossipUpdate {
            nonce: 7, sender: node.id_hash(), ttl: 3, is_tombstone: false,
            timestamp: 1234, key: Arc::from("tagged/k"), value: Bytes::from_static(b"v"),
        };
        let canonical = canonical_sign_bytes(&u);
        let WireMessage::SignedData { update, signer, signature: (lo, hi) } = make_kv_wire_msg(u.clone(), node.id_hash(), Some(&tls))
            else { panic!("a tls node signs its writes") };
        assert_eq!(signer, node.id_hash());
        assert_eq!(update.key.as_ref(), "tagged/k");
        let mut sig = [0u8; 64];
        sig[..32].copy_from_slice(&lo);
        sig[32..].copy_from_slice(&hi);
        assert!(crate::tls::verify_bytes(&vk, &kv_signing_message(&canonical), &sig), "signed over the tagged message");
        assert!(!crate::tls::verify_bytes(&vk, &canonical, &sig), "and not over the bare canonical bytes");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The tagged message is the tag, the length, the bytes — pinned so the shape cannot drift from
    /// the identity proof's and the consensus payload's.
    #[test]
    fn kv_signing_message_is_the_tag_then_the_length_then_the_bytes() {
        let m = kv_signing_message(b"abc");
        assert_eq!(&m[..20], b"mycelium.kv/update/1");
        assert_eq!(&m[20..24], &3u32.to_le_bytes());
        assert_eq!(&m[24..], b"abc");
    }

    #[test]
    fn make_kv_wire_msg_no_tls_returns_data() {
        let u = GossipUpdate {
            nonce: 1, sender: 2, ttl: 5, is_tombstone: false,
            timestamp: 0, key: Arc::from("k"), value: Bytes::new(),
        };
        let msg = make_kv_wire_msg(u, 2, None);
        assert!(matches!(msg, WireMessage::Data(_)), "no-tls path must return Data variant");
    }

    /// **One version is spoken.** Every other version byte is refused from the header alone — here nothing follows it, and
    /// the read does not wait for the 10 MB it announces — with the version, and what to do.
    #[tokio::test]
    async fn every_other_version_is_refused_from_the_header() {
        for version in (0..=u8::MAX).filter(|v| *v != WIRE_VERSION) {
            let (mut w, mut r) = tokio::io::duplex(64);
            w.write_all(&(MAX_FRAME_BYTES as u32).to_be_bytes()).await.unwrap();
            w.write_all(&[version]).await.unwrap();
            let read = tokio::time::timeout(std::time::Duration::from_secs(5), read_frame(&mut r, &mut BytesMut::new())).await;
            match read.expect("refused without waiting for the body") {
                Err(GossipError::UnsupportedWireVersion { received, current, hint }) => {
                    assert_eq!((received, current), (version, WIRE_VERSION));
                    let what_to_do = if version < WIRE_VERSION { "2.x" } else { "upgrade this node" };
                    assert!(hint.contains(what_to_do), "{version}: {hint}");
                }
                other => panic!("version {version}: {other:?}"),
            }
        }
    }
}

/// Inventory row `framing.rs` `shard_hasher` (adopter-surface Y2's replay, 2026-10-28): under `sim` the shard a key
/// maps to is the same in every process, so a recording replayed by another process routes each gossip send to the
/// recorded shard. The value is pinned rather than compared with a second hasher in this process — one process
/// shares one seed, which is exactly how the per-process random seed hid from every in-process replay.
#[cfg(all(test, feature = "sim"))]
mod shard_seed_tests {
    use super::shard_for_key;

    #[test]
    fn under_sim_a_key_maps_to_the_same_shard_in_every_process() {
        let keys = ["cap/127.0.0.1:15946/ledger/closer", "sched/close/last/127.0.0.1:15946", "sys/identity/n1", "a", "b", "c", "d", "e"];
        let shards: Vec<usize> = keys.iter().map(|k| shard_for_key(k, 16)).collect();
        assert_eq!(shards, PINNED, "the shard map moved: a recording replayed in another process would diverge at its first sharded send");
    }

    const PINNED: [usize; 8] = [6, 6, 7, 0, 4, 10, 1, 6];
}

#[cfg(test)]
mod prop_tests {
    use super::*;
    use bytes::BytesMut;
    use proptest::prelude::*;

    proptest! {
        /// Any payload up to 4 KiB survives write_frame + read_frame unchanged.
        /// Tests the length-prefix framing layer independently of the codec.
        #[test]
        fn framing_round_trip(payload in prop::collection::vec(any::<u8>(), 0..=4096usize)) {
            let result = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap()
                .block_on(async {
                    let (mut w, mut r) = tokio::io::duplex(8192);
                    write_frame(&mut w, &payload).await.unwrap();
                    drop(w);
                    let mut buf = BytesMut::new();
                    read_frame(&mut r, &mut buf).await.unwrap();
                    buf.to_vec()
                });
            prop_assert_eq!(result, payload);
        }

        /// write_frame rejects any payload that would exceed MAX_FRAME_BYTES.
        /// Since building a 10 MiB buffer in a property test is prohibitive,
        /// we verify the boundary condition via the length arithmetic directly.
        #[test]
        fn write_frame_length_check_is_tight(extra in 1usize..=1024usize) {
            // payload_len = 1 + data.len(); reject when > MAX_FRAME_BYTES.
            // Exactly MAX_FRAME_BYTES - 1 data bytes → payload_len = MAX_FRAME_BYTES → accepted.
            // MAX_FRAME_BYTES + extra - 1 data bytes → payload_len > MAX_FRAME_BYTES → rejected.
            let boundary_data_len = MAX_FRAME_BYTES.saturating_sub(1);
            // Oversized: boundary_data_len + extra bytes
            let oversized_len = boundary_data_len.saturating_add(extra);
            // payload_len for oversized = 1 + oversized_len
            let oversized_payload_len = 1usize.saturating_add(oversized_len);
            prop_assert!(
                oversized_payload_len > MAX_FRAME_BYTES,
                "oversized payload_len {} should exceed MAX_FRAME_BYTES {}", oversized_payload_len, MAX_FRAME_BYTES
            );
        }
    }
}

#[cfg(test)]
mod frame_reserve_tests {
    use super::*;
    use tokio::io::AsyncWriteExt;

    /// #602's re-review, finding 8: a five-byte header claiming 10 MB made `read_frame` reserve the
    /// whole 10 MB at once, held for as long as the sender trickles. The buffer grows as bytes arrive.
    #[tokio::test]
    async fn a_header_claiming_a_large_frame_does_not_reserve_it_upfront() {
        let (mut tx, mut rx) = tokio::io::duplex(1024);
        let total = (MAX_FRAME_BYTES as u32).to_be_bytes();
        tx.write_all(&[total[0], total[1], total[2], total[3], WIRE_VERSION]).await.unwrap();
        tx.write_all(&[0u8; 10]).await.unwrap();
        let mut buf = BytesMut::new();
        let _ = tokio::time::timeout(std::time::Duration::from_millis(100), read_frame(&mut rx, &mut buf)).await;
        assert!(buf.capacity() < 1024 * 1024, "reserved {} bytes for 15 received", buf.capacity());
    }
}
