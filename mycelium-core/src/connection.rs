use crate::context::{CoreCtx, InboundObserver};
use crate::error::GossipError;
use crate::framing::{
    is_connection_closed,
    read_frame, shard_for_key, sync_entry_from, ForwardHint,
    GossipUpdate, SyncEntry, WireMessage, ANTI_ENTROPY_NONCE, DATA_TAG,
    NONCE_OFFSET, TTL_OFFSET,
};
use crate::signal::{parse_own_grp_key, Signal, SignalScope};
use crate::store::{apply_and_notify_reporting, intern_key, store_hash_acc};
use crate::node_id::NodeId;
use crate::writer::{get_or_spawn_writer, request_state, WriterEntry};
use bytes::{Bytes, BytesMut};
use std::{
    net::SocketAddr,
    sync::Arc,
    time::Duration,
};
use crate::stream::GossipStream;
use tokio::{io::{AsyncBufReadExt, BufReader}, sync::watch};
use tracing::{error, warn};

/// `sys/` sub-prefixes whose node-id segment immediately follows the prefix.
/// Only the named node should ever originate writes to these keys; a remote
/// write naming *this* node is a namespace-ownership violation. `sys/quorum/`
/// is deliberately excluded — peers legitimately write quorum evidence naming
/// the node they observed.
///
/// The last three (2026-10-10): `sys/consensus-accepted/{node}/{slot}` is the acceptor's durable
/// promise and acceptance, written only by that node's `persist_acceptor` and restored at start by
/// `prewarm_accepted` — a peer writing ours is forging a promise we never made; and the identity
/// record's two other forms, `sys/identity-signed/{node}` and `sys/identity-proof/{node}`, written
/// only by the node itself at start and on rotation, like `sys/identity/`. None is a sub-prefix of
/// another (`sys/identity/` does not match `sys/identity-signed/…`).
/// Post-360 plan row Q adds the certificate record (`sys/identity-cert/{node}/{key}`) and the
/// revocation log (`sys/revocation/{node}/…`): only the node writes either, and a peer overwriting or
/// tombstoning one is hiding the node's standing or its revocations (`docs/design/revocation-authority.md`
/// §4; the owner republishes).
/// And the node's audit stream and its checkpoints (`sys/audit/{node}/…`, `sys/audit-checkpoint/{node}/…`):
/// only the node seals into its own stream, so a peer writing there is planting a record — kept and
/// reported as unverified, never sealed over, and now counted here too.
const SELF_OWNED_SYS_PREFIXES: [&str; 15] = [
    // The name of its process (`process`).
    crate::signal::kv_ns::PROCESS,
    "sys/identity/", "sys/load/", "sys/role/", "sys/tuple/", "sys/caller-context/",
    "sys/consensus-accepted/", "sys/identity-signed/", "sys/identity-proof/",
    "sys/identity-cert/", "sys/revocation/", "sys/audit/", "sys/audit-checkpoint/",
    // Post-360 row K2: an enforcement point's fleet tally and heartbeat — unsigned, so this is its only signal.
    "sys/ae-tally/",
    // Adopter-surface Y5: a node's exposure summary for the fleet tally — unsigned, the same signal.
    "sys/ae-exposure/",
];

/// Whether `key` lies in a `sys/` namespace this node owns — a self-owned prefix whose node-id
/// segment is `self_node`.
fn names_self_owned_sys_key(key: &str, self_node: &str) -> bool {
    SELF_OWNED_SYS_PREFIXES.iter().any(|prefix| {
        key.strip_prefix(prefix).is_some_and(|rest| rest.split('/').next() == Some(self_node))
    })
}

/// Who an inbound update says wrote it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Origin {
    /// A gossip frame: `GossipUpdate::sender` is the originating node's `id_hash` (relays keep it).
    Sender(u64),
    /// An anti-entropy entry: a `SyncEntry` names no writer — it is what the peer holds.
    Unknown,
}

/// The `sys/` tripwire's rule: does an inbound update to a key this node owns count as a foreign
/// write? Only when it **changed what this node holds** (`outcome` is `Applied`) **and** this node
/// did not write it:
/// - a gossip frame whose originator is this node (a relay's echo) never counts;
/// - an anti-entropy entry names no originator, so it counts only when it replaced a value this
///   node held with a different one. Re-delivering what this node holds is not applied; an older
///   entry loses to LWW; and an entry for a key this node holds **nothing** under is this node's
///   own record coming back (a restart without persistence, a record it never re-wrote) — a repair,
///   never counted. A forgery that reaches this node only by anti-entropy *before* it holds its own
///   record is therefore not seen here; a signed record still fails verification at read.
///
/// Until 2026-10-10 every inbound entry naming this node counted, so anti-entropy repair after a
/// restart counted dozens of "violations" (the adversarial review of #591 measured 62) and the
/// counter stopped being an alarm.
fn counts_as_foreign_write(
    origin: Origin,
    self_hash: u64,
    prior: Option<&Option<Bytes>>,
    incoming: &GossipUpdate,
    outcome: crate::receipt::LocalApplication,
) -> bool {
    use crate::receipt::LocalApplication;
    if outcome != LocalApplication::Applied {
        return false; // already current, superseded by newer, or refused: nothing changed
    }
    match origin {
        Origin::Sender(sender) => sender != self_hash,
        Origin::Unknown => {
            let incoming = (!incoming.is_tombstone).then_some(&incoming.value);
            matches!(prior, Some(held) if held.as_ref() != incoming)
        }
    }
}

/// `sys/` namespace-ownership tripwire — **detection, not prevention**.
///
/// Called on each *inbound* (remote) update that names a key this node owns
/// ([`names_self_owned_sys_key`]), after it was applied, with what the key held before
/// (`prior`) and how the apply went. Counted per [`counts_as_foreign_write`]: bump the
/// diagnostic counter and `warn!`. The write itself is left to LWW — Layer I never learns
/// the `sys/` ownership convention (that would invert the layer dependency, as
/// the consensus commit-conflict tripwire comment explains). Signed keys
/// (`identity`, `role`) additionally fail signature verification at read;
/// unsigned keys (`load`, `tuple`) rely on this signal alone.
fn flag_foreign_sys_write(
    update: &GossipUpdate,
    origin: Origin,
    self_hash: u64,
    prior: Option<&Option<Bytes>>,
    outcome: crate::receipt::LocalApplication,
    counter: &std::sync::atomic::AtomicU64,
) {
    if counts_as_foreign_write(origin, self_hash, prior, update, outcome) {
        counter.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        warn!(
            key = %update.key,
            "sys/ namespace violation: inbound remote write to a self-owned \
             sys/ key; applied per LWW but flagged \
             (see SystemStats::sys_namespace_violations)"
        );
    }
}

/// Applies an inbound update and runs the `sys/` tripwire on it: reads what a self-owned key held
/// first (only for such keys — every other key costs one prefix test), applies, then judges. Then
/// reports the arrival to the installed [`InboundObserver`] when the key is under one of its prefixes
/// — after the apply and whatever LWW made of it, so an older copy of this node's own record that
/// lost to a newer local write is still reported (the "repair" of `counts_as_foreign_write` is
/// exactly the copy an acceptor restarted over an empty store must compare with its memory;
/// `mycelium::agent::acceptor_guard`). Core reports; the observer decides.
fn apply_inbound(
    kv_state: &crate::store::KvState,
    update: &GossipUpdate,
    origin: Origin,
    self_node: &str,
    self_hash: u64,
    counter: &std::sync::atomic::AtomicU64,
    observer: Option<&InboundObserver>,
) -> crate::receipt::LocalApplication {
    let outcome = if names_self_owned_sys_key(&update.key, self_node) {
        let prior = kv_state.store.pin().get(update.key.as_ref()).map(|e| e.data.clone());
        let outcome = apply_and_notify_reporting(kv_state, update);
        flag_foreign_sys_write(update, origin, self_hash, prior.as_ref(), outcome, counter);
        outcome
    } else {
        apply_and_notify_reporting(kv_state, update)
    };
    if let Some(o) = observer && o.watches(&update.key) {
        (o.on_inbound)(update);
    }
    outcome
}

/// One inbound record: [`apply_inbound`], then hand it to the WAL (persistence.rs durability
/// invariant 1 — apply, then persist, never the reverse). The three inbound sites — a `Data` frame,
/// a `SignedData` frame and an anti-entropy `StateResponse` entry — all go through here, so the
/// window between the apply and the append is one place.
#[allow(clippy::too_many_arguments)]
async fn apply_inbound_then_append(
    wal: Option<&std::sync::Arc<crate::persistence::WalHandle>>,
    kv_state: &crate::store::KvState,
    update: &GossipUpdate,
    origin: Origin,
    self_node: &str,
    self_hash: u64,
    counter: &std::sync::atomic::AtomicU64,
    observer: Option<&InboundObserver>,
) -> crate::receipt::LocalApplication {
    // Opened before the apply, closed once the record is queued: a replica-sync answer that
    // finds this record in the store while it is open declines the claim (external review
    // 2026-10-31, F3; `mycelium::agent::replica_sync`). Without a WAL nothing is claimed.
    // The window closes once the record is on the WAL's channel (`WalHandle::append_inbound` says
    // why that is enough), not at a `flush` ack — and under `flush` the reader no longer waits for
    // that ack at all: the record is queued within the bounded inbound lead (backpressure kept) and synced
    // by the writer's batch, while the reader goes on to its next frame (§9 O11, PR 2).
    let window = wal.map(|w| w.begin_inbound());
    let outcome = apply_inbound(kv_state, update, origin, self_node, self_hash, counter, observer);
    // ER43's review, S1(b): the WAL logs what the store applied. A record this node's own cap refused is not appended
    // — a restart would apply what the store declined, and the snapshot's WAL-tail merge applies no cap. Counted as the
    // store counts every refusal; the window closes without a dropped append (the store holds nothing for it).
    if outcome == crate::receipt::LocalApplication::Refused {
        if let Some(window) = window {
            window.not_applied();
        }
        return outcome;
    }
    if let (Some(wal), Some(window)) = (wal, window) {
        #[cfg(any(test, feature = "test-support"))]
        wal.inbound_pause_point(&update.key).await;
        let _ = wal.append_inbound(sync_entry_from(update), window).await;
    }
    outcome
}

/// What [`TEST_BEFORE_PEER_INSERT`] holds.
#[cfg(any(test, feature = "test-frame-filter"))]
#[doc(hidden)]
pub type PeerInsertHook = std::sync::Arc<dyn Fn(&NodeId) + Send + Sync>;

/// **Test-only** hook, per Ping sender (`NodeId` as a string), called after the Ping arm's removal
/// check and before its insert of the sender into `peers`, so a test can land a removal in that window
/// (#801's confirm round).
#[cfg(any(test, feature = "test-frame-filter"))]
#[doc(hidden)]
pub static TEST_BEFORE_PEER_INSERT: std::sync::LazyLock<papaya::HashMap<String, PeerInsertHook>> =
    std::sync::LazyLock::new(papaya::HashMap::new);

/// Shared state threaded into every inbound connection handler.
#[derive(Clone)]
pub struct ConnContext {
    /// Shared Layers I+II context (node_id, gossip_txs, seen, hlc,
    /// signal_boundary, signal_handlers, kv_state, wal, default_ttl, …).
    /// The upper crate passes `Arc::clone(&task_ctx.core)`.
    pub task_ctx:            Arc<CoreCtx>,
    /// Last time each peer was heard from. `Instant`, with the *interval* owned by the replay
    /// kernel (`sim_seam::mono_elapsed`) — see `CoreCtx::peers`.
    pub peers:               Arc<papaya::HashMap<NodeId, std::time::Instant>>,
    pub shutdown:            Arc<watch::Sender<bool>>,
    pub peer_writers:        Arc<papaya::HashMap<NodeId, WriterEntry>>,
    pub backoff:             Duration,
    pub n_shards:            usize,
    pub intern_keys:         bool,
    pub intern_max_keys:     usize,
    /// Cap on the peer table. Piggybacked peers are silently ignored once this
    /// is reached; bootstrap peers and direct senders are always admitted.
    pub max_peers:           usize,
    /// Writer bounds forwarded to `get_or_spawn_writer` / `request_state`: idle timeout (zero
    /// means none), connect and write timeouts (row B).
    pub writer_timing: crate::writer::WriterTiming,
    /// Fan-out list publisher (same channel the health monitor feeds). A peer
    /// learned here must become sendable IMMEDIATELY: waiting for the health
    /// monitor's next tick left inbound-only nodes mute for live sends —
    /// including Individual-scoped RPC responses — for up to two
    /// health-check intervals.
    pub peer_list_tx: tokio::sync::watch::Sender<Arc<[NodeId]>>,
}

/// How often a per-connection warning gate lets a repeated warning through.
const WARN_EVERY_NS: u64 = 60_000_000_000;

/// The sealed identity record's version byte (`helpers::SEALED_IDENTITY_V1`).
#[cfg(feature = "tls")]
const SEALED_IDENTITY_V1: u8 = 1;

/// Whether an unsigned frame is a **sealed identity record that authenticates itself** — with a CA-verified
/// certificate record (row Q), the only unsigned frame a TLS node accepts (#611's second review); every
/// other unsigned frame is refused, unconditionally since row F2.
///
/// A node publishes `sys/identity-signed/{self}` before its TLS identity is installed (it must: a
/// *signed* identity frame is dropped as from an unknown signer at every peer that does not hold the
/// key yet, and is then not forwarded). The record is `version ‖ history ‖ signer ‖ sig`, and it is
/// exempt only when it proves itself at the transport:
/// - the key is `sys/identity-signed/{n}`, and the frame is not a tombstone;
/// - the value parses as a sealed record (version 1, a whole number of 32-byte keys, a 96-byte proof);
/// - `signer` is one of the record's own keys, and `sig` verifies under it over
///   `mycelium.identity/proof/1 ‖ u32 len ‖ history`;
/// - when this node already holds keys for `n` — gossiped (`peer_keys`) or CA-anchored
///   (`peer_anchor_keys`) — `signer` is one of them: a rotation chains to what is held, and a
///   stranger's self-signed record for a known node is not a proof of anything.
///
/// The frame's `sender` plays no part — it is whatever the writer put there, which is what the first
/// cut trusted. Everything else in the identity family (a bare `sys/identity/{n}`, a proof alone,
/// garbage in the sealed slot, any tombstone) is refused under the flag like any unsigned frame.
/// How an unsigned frame stands against the identity exemption ([`self_authenticating_identity`]).
#[cfg(feature = "tls")]
#[derive(Debug, PartialEq, Eq)]
enum IdentityFrame {
    /// A sealed record that authenticates itself and supersedes what this node holds: exempt.
    Exempt,
    /// A sealed record that authenticates itself but whose history lacks a key this node already
    /// holds or has stored for the node — a superseded record replayed (#611's third review, N4).
    Stale,
    /// A sealed record whose signer is a key its node has revoked, or — for a node a certificate record
    /// anchors — a key without standing (post-360 plan row Q): refused and counted, like [`Self::Stale`].
    Revoked,
    /// Anything else: an ordinary unsigned frame.
    Other,
}

/// Split a sealed identity record into `(history, proof)` — `helpers::parse_sealed_identity`'s rule.
#[cfg(feature = "tls")]
fn split_sealed(v: &[u8]) -> Option<(&[u8], &[u8])> {
    const PROOF: usize = 96;
    if v.len() < 1 + 32 + PROOF || v[0] != SEALED_IDENTITY_V1 { return None; }
    let (history, proof) = v[1..].split_at(v.len() - 1 - PROOF);
    if history.is_empty() || !history.len().is_multiple_of(32) { return None; }
    Some((history, proof))
}

/// Whether an unsigned frame is a **sealed identity record that authenticates itself** — with a CA-verified
/// certificate record (row Q), the only unsigned frame a TLS node accepts (#611's second review); every
/// other unsigned frame is refused, unconditionally since row F2.
///
/// A node publishes `sys/identity-signed/{self}` before its TLS identity is installed (it must: a
/// *signed* identity frame is dropped as from an unknown signer at every peer that does not hold the
/// key yet, and is then not forwarded). The record is `version ‖ history ‖ signer ‖ sig`, and it is
/// exempt only when it proves itself at the transport:
/// - the key is `sys/identity-signed/{n}`, and the frame is not a tombstone;
/// - the value parses as a sealed record (version 1, a whole number of 32-byte keys, a 96-byte proof);
/// - `signer` is one of the record's own keys, and `sig` verifies under it over
///   `mycelium.identity/proof/1 ‖ u32 len ‖ history`;
/// - `signer` is not a key `n` has revoked here, nor a removed member's key (post-360 plan row Q) —
///   such a record is [`IdentityFrame::Revoked`], refused and counted;
/// - when this node already holds keys for `n` — gossiped (`peer_keys`) or CA-anchored
///   (`peer_anchor_keys`) — `signer` is one of them: a rotation chains to what is held, and a
///   stranger's self-signed record for a known node is not a proof of anything;
/// - **the history contains every key this node holds or has stored for `n`** (`peer_keys`,
///   `peer_anchor_keys`, and the histories of the stored `sys/identity-signed/{n}` and
///   `sys/identity/{n}`): a node's history only grows, so a record missing one is superseded — a
///   genuine pre-rotation record replayed with a fresh timestamp (#611's third review, N4) — and is
///   [`IdentityFrame::Stale`], refused and counted.
///
/// The frame's `sender` plays no part — it is whatever the writer put there, which is what the first
/// cut trusted. Everything else in the identity family (a bare `sys/identity/{n}`, a proof alone,
/// garbage in the sealed slot, any tombstone) is [`IdentityFrame::Other`]. **Never trust on first
/// use:** a record for a node with no judged certificate record is [`IdentityFrame::Other`] too (3.0; the legacy class is
/// closed for every CA, [`crate::tls::roots_close_legacy`]). A node is first known by its certificate record.
#[cfg(feature = "tls")]
fn self_authenticating_identity(ctx: &CoreCtx, update: &GossipUpdate) -> IdentityFrame {
    use crate::signal::kv_ns;
    if update.is_tombstone { return IdentityFrame::Other; }
    if let Some(rest) = update.key.strip_prefix(kv_ns::IDENTITY_CERT) {
        return if certificate_record_proves_itself(ctx, rest, update.value.as_ref()) { IdentityFrame::Exempt } else { IdentityFrame::Other };
    }
    let Some(node) = update.key.strip_prefix(kv_ns::IDENTITY_SIGNED).and_then(|n| n.parse::<NodeId>().ok()) else {
        return IdentityFrame::Other;
    };
    let Some((history, proof)) = split_sealed(update.value.as_ref()) else { return IdentityFrame::Other; };
    let mut signer = [0u8; 32];
    signer.copy_from_slice(&proof[..32]);
    if !history.chunks_exact(32).any(|k| k == signer) { return IdentityFrame::Other; }
    if !crate::unenveloped::identity_history_is_by(&signer, history, &proof[32..]) { return IdentityFrame::Other; }
    // Post-360 plan row Q: a key `n` has revoked proves nothing for `n`, first sighting or not.
    if ctx.is_key_revoked(&node, &signer) {
        return IdentityFrame::Revoked;
    }
    // Nor does one no judged certificate names for `n`. That is not a revocation: this node has not judged that
    // certificate yet, and until it has, the record is an unsigned frame like any other.
    if ctx.key_standing.is_distrusted(&node, &signer) {
        return IdentityFrame::Other;
    }
    let gossiped = ctx.peer_keys.pin().get(&node).cloned().unwrap_or_default();
    let anchored = ctx.peer_anchor_keys.pin().get(&node).cloned().unwrap_or_default();
    let certified = ctx.key_standing.get(&node).and_then(|s| s.anchored.clone()).unwrap_or_default();
    let held = !(gossiped.is_empty() && anchored.is_empty() && certified.is_empty());
    let chains = gossiped.contains(&signer) || anchored.contains(&signer) || certified.contains(&signer);
    if held && !chains {
        return IdentityFrame::Other;
    }
    // History only grows: every key held or stored for `n` must be in this record (N4).
    let store = ctx.kv_state.store.pin();
    let stored = |prefix: &str| store.get(format!("{prefix}{node}").as_str()).and_then(|e| e.data.clone());
    let stored_sealed = stored(kv_ns::IDENTITY_SIGNED);
    let stored_bare = stored(kv_ns::IDENTITY);
    let mut known: Vec<&[u8]> = Vec::new();
    known.extend(gossiped.iter().map(|k| &k[..]));
    known.extend(anchored.iter().map(|k| &k[..]));
    if let Some((h, _)) = stored_sealed.as_deref().and_then(split_sealed) { known.extend(h.chunks_exact(32)); }
    if let Some(b) = stored_bare.as_deref() { known.extend(b.chunks_exact(32)); }
    if known.iter().all(|k| history.chunks_exact(32).any(|h| h == *k)) { IdentityFrame::Exempt } else { IdentityFrame::Stale }
}

/// Whether `sys/identity-cert/{rest}` = `bytes` is a certificate record that proves itself: the fleet's CA issued the
/// certificate **and endorsed its key pair**, it is valid now ([`crate::tls::NodeTls::verify_node_record`]), it names the
/// node of its path by URI, and its key is the one its path names. Everything else under the prefix is an ordinary unsigned
/// frame. A record's two signatures are checked once and remembered, so one sent over and over costs a hash for each copy.
#[cfg(feature = "tls")]
fn certificate_record_proves_itself(ctx: &CoreCtx, rest: &str, bytes: &[u8]) -> bool {
    let Some((node, key_hex)) = rest.split_once('/') else { return false };
    let Ok(node) = node.parse::<NodeId>() else { return false };
    let Some(tls) = ctx.tls.get() else { return false };
    let Ok(record) = crate::tls::NodeRecord::parse(bytes) else { return false };
    let hex: String = record.identity.key.iter().map(|b| format!("{b:02x}")).collect();
    if hex != key_hex || !record.identity.node_uris.contains(&crate::tls::node_uri(&node)) {
        return false;
    }
    let digest = crate::tls::sha256(bytes);
    let now = crate::sim_seam::wall_now_ms();
    if ctx.key_standing.is_proven(&digest, tls.roots_generation(), now) {
        return true;
    }
    let (generation, verdict, _) = tls.verify_node_record_knowing(&record, None, now);
    if verdict.is_ok() {
        ctx.key_standing.proven(digest, generation, crate::tls::CertSpan::of(record.cert, now));
    }
    verdict.is_ok()
}

/// The node a sealed identity record is of, and the key that signed it.
#[cfg(feature = "tls")]
fn sealed_signer(update: &GossipUpdate) -> Option<(NodeId, [u8; 32])> {
    let node = update.key.strip_prefix(crate::signal::kv_ns::IDENTITY_SIGNED)?.parse().ok()?;
    Some((node, split_sealed(update.value.as_ref())?.1.first_chunk().copied()?))
}

/// Count a frame refused under a key its node has ended: a retired one apart, as no sign of a theft.
#[cfg(feature = "tls")]
fn count_ended_key(ctx: &CoreCtx, retired: bool) {
    let bounds = &ctx.transport_bounds;
    let counter = if retired { &bounds.kv_retired_key_refused } else { &bounds.kv_revoked_key_refused };
    counter.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
}

/// The node and key a certificate record's path names; `None` for any other key.
#[cfg(feature = "tls")]
fn certificate_path(key: &str) -> Option<(NodeId, [u8; 32])> {
    let (node, hex) = key.strip_prefix(crate::signal::kv_ns::IDENTITY_CERT)?.split_once('/')?;
    let mut bytes = [0u8; 32];
    if hex.len() != 64 || !hex.is_ascii() {
        return None;
    }
    for (i, b) in bytes.iter_mut().enumerate() {
        *b = u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).ok()?;
    }
    Some((node.parse().ok()?, bytes))
}

/// The value the store holds at `key` now.
#[cfg(feature = "tls")]
fn stored(ctx: &CoreCtx, key: &str) -> Option<Bytes> {
    ctx.kv_state.store.pin().get(key).and_then(|e| e.data.clone())
}

/// **Judge a certificate record that has just been applied, before the reader reads on**, so whatever its sender sent
/// behind it — a signed write, a call, a vote — finds the key trusted. The identity watcher judges it too, a moment later,
/// and what is refused in that moment is not sent again.
///
/// Only when it can matter, and once: the store holds exactly these bytes (a delete marker or a later record may have won),
/// the key is not trusted yet, and these bytes were not judged before under the same roots. **Only the node the record
/// names is judged.** So a member that sends one record over and over costs this node a hash or two for each copy.
#[cfg(feature = "tls")]
fn judge_applied_record(ctx: &CoreCtx, (node, key): &(NodeId, [u8; 32]), path: &str, record: &[u8]) {
    let Some(tls) = ctx.tls.get() else { return };
    let waits = || !ctx.trusted_keys(node).contains(key) && !ctx.is_key_revoked(node, key);
    if !waits() || stored(ctx, path).as_deref() != Some(record) {
        return;
    }
    let generation = tls.roots_generation();
    if let Some(judge) = tls.record_judge()
        && ctx.key_standing.judge_again(crate::tls::sha256(record), generation)
    {
        judge(node);
    }
}

/// **Take the certificate record that a call of `of`'s brings**, before the call is handed on, so that this node can check whose it is. A caller adds it to the next copy
/// where it heard that its key is not known here: who passes records on does so once, and who misses one waits for the next exchange of state.
///
/// Only a record that proves itself as one from a connection does: this fleet's CA made it, it names `of`, and the call is signed with its key. A check costs signatures and
/// is asked for by whoever sends the call, so it comes out of this connection's `allowance`; with none left the call is judged as if it had brought nothing.
///
/// **Nothing newer and nothing ended is undone.** An ended key is not looked at. A record that stands at its path and proves itself stays; only an empty place, or one with
/// something else in it, is written, under this node's own time and not one the caller names: just past what is there, which a member may have dated ahead. Then the key is judged like any other.
#[cfg(feature = "tls")]
async fn take_record_of_a_call(ctx: &CoreCtx, of: &NodeId, brought: crate::tls::Brought, allowance: &mut crate::bounds::ProofAllowance, wal: Option<&Arc<crate::persistence::WalHandle>>) {
    let crate::tls::Brought { record, signed_by } = brought;
    let Ok(key) = crate::tls::NodeRecord::parse(&record).map(|r| r.identity.key) else { return };
    if ctx.trusted_keys(of).contains(&key) || ctx.is_key_revoked(of, &key) || ctx.removed.is_node_removed(of) || ctx.removed.is_key_removed(&key) {
        return;
    }
    if !allowance.take(crate::sim_seam::mono_now_ns()) { return; }
    ctx.transport_bounds.call_records_checked.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let rest = format!("{of}/{}", key.iter().map(|b| format!("{b:02x}")).collect::<String>());
    if !certificate_record_proves_itself(ctx, &rest, &record) || !signed_by(&key) { return; }
    let path = format!("{}{rest}", crate::signal::kv_ns::IDENTITY_CERT);
    let over = ctx.kv_state.store.pin().get(path.as_str()).map_or(0, |e| e.timestamp.saturating_add(1));
    let held = stored(ctx, &path).filter(|held| certificate_record_proves_itself(ctx, &rest, held));
    let record = match held {
        Some(held) => held,
        None => {
            let update = GossipUpdate { nonce: ANTI_ENTROPY_NONCE, sender: ctx.node_id.id_hash(), ttl: 1, is_tombstone: false, timestamp: ctx.hlc.tick().max(over), key: Arc::from(path.as_str()), value: record.clone() };
            apply_inbound_then_append(wal, &ctx.kv_state, &update, Origin::Sender(update.sender), ctx.node_id.as_str(), ctx.node_id.id_hash(), &ctx.sys_namespace_violations, None).await;
            record
        }
    };
    judge_applied_record(ctx, &(of.clone(), key), &path, &record);
}

/// The node whose revocation `update` carries, where the record **proves itself** ([`crate::tls::RevocationProof`]) and the frame is that node's own: the
/// one kind of write taken from a frame whose signature this node cannot check. A node says that its old key has ended under its new one, and a
/// peer that lacks the new key's certificate could otherwise not read it: it would go on trusting the old key until its next state pull.
#[cfg(feature = "tls")]
fn revocation_proves_itself(ctx: &CoreCtx, update: &GossipUpdate, allowance: &mut crate::bounds::ProofAllowance) -> Option<NodeId> {
    // Whose it is and who sent it come first: they cost no signature check.
    let node: NodeId = update.key.strip_prefix(crate::signal::kv_ns::REVOCATION)?.split('/').next()?.parse().ok()?;
    if update.is_tombstone || node.id_hash() != update.sender {
        return None;
    }
    let proof = ctx.tls.get()?.revocation_proof()?;
    proof(&update.key, &update.value, &mut || allowance.take(crate::sim_seam::mono_now_ns()))
}

/// Judge the node of a revocation that came so and is now in the store, before the reader reads on: the record carries the new key's certificate, so
/// what the node signed with that key behind it is taken too. Once for each record, as with a certificate record.
#[cfg(feature = "tls")]
fn judge_applied_revocation(ctx: &CoreCtx, node: &NodeId, update: &GossipUpdate) {
    let Some(tls) = ctx.tls.get() else { return };
    if stored(ctx, &update.key).as_ref() == Some(&update.value)
        && let Some(judge) = tls.record_judge()
        && ctx.key_standing.judge_again(crate::tls::sha256(&update.value), tls.roots_generation())
    {
        judge(node);
    }
}

/// Another connection may be judging this node's record now: wait for the outcome, a moment away. For at most 200 ms, so a
/// judging that hangs holds up no reader. Whoever calls this has let go of its own [`KeyStanding::judging`], or two readers
/// would wait for each other.
///
/// [`KeyStanding::judging`]: crate::removal::KeyStanding::judging
#[cfg(feature = "tls")]
async fn judged_elsewhere(ctx: &CoreCtx, node: u64) {
    for _ in 0..200 {
        if !ctx.key_standing.is_judging(node) {
            return;
        }
        crate::sim_seam::sleep_ms("connection/judge-record", 1).await;
    }
}

/// Pass a certificate record that was new here on to every peer this node forwards to, **ahead of the frames behind it**:
/// straight onto each peer's connection queue, where a frame its shard still holds comes later. A write the new node signed
/// is forwarded too, and a peer that heard it first would refuse it. Only a new record is passed on, by whoever hears it, so
/// a reconnect or a restart floods nothing: the next node already holds it.
///
/// `true` says that every such peer's queue took it, not that it left: a writer in its reconnect backoff drops what it takes
/// (unless it waits to dial with a frame addressed to the peer, which takes the queue behind it along), and the shard's way
/// would lead to the same writer. Nothing tries again. The writes behind it are dropped there too, and those
/// after the backoff are refused as from an unknown signer, until the peer's next state pull brings the record and them.
#[cfg(feature = "tls")]
fn pass_record_on(ctx: &CoreCtx, writers: &papaya::HashMap<NodeId, crate::writer::WriterEntry>, forward_to: &[NodeId], from: &NodeId, update: &GossipUpdate, ttl: u8) -> bool {
    // signed-dispatch: allow (a certificate record proves itself, and leaves unsigned from every door)
    let frame = crate::codec::wire_to_bytes(&WireMessage::Data(GossipUpdate { ttl, ..update.clone() }));
    let writers = writers.pin();
    let mut all = true;
    for peer in forward_to.iter().filter(|p| *p != &ctx.node_id && *p != from) {
        let sent = writers.get(peer).is_some_and(|w| w.tx.try_send_counted("writer/certificate", frame.clone()) == crate::sim_seam::ChanVerdict::Sent);
        all &= sent;
    }
    all
}

/// Stamp an accepted frame's origin as alive for the SWIM failure detector (§9 O15): only a member
/// this node watches, never a removed member. Every arm drops a removed member's frames before its
/// stamp; the check here is the stamp's own second line, so a future arm that forgets C5 still
/// stamps nothing.
fn stamp_alive(ctx: &CoreCtx, origin: u64) {
    if ctx.swim_health.is_watching() && !ctx.removed.is_hash_removed(origin) {
        ctx.swim_health.note_frame(origin);
    }
}

/// A signal for another process of this node, or one a relay brought with no name: counted, not run, and answered with this process's name, so that
/// the caller knows at once that nothing here ran it, and whom to call now. Not answered: a copy of one this process has, or an answer,
/// for which nobody waits.
fn refuse_for_another_process(ctx: &crate::CoreCtx, sender: &NodeId, from: u64, (nonce, ts): (u64, u64), kind: &str, payload: &bytes::Bytes) {
    use crate::signal::signal_kind::{BULK_RESULT, CALL_REFUSED, RPC_RESULT};
    let n = ctx.names.refused.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    #[cfg(feature = "metrics")]
    metrics::counter!("gossip_other_process_refused_total").increment(1);
    if n.is_multiple_of(256) {
        tracing::info!(%sender, kind, refused = n + 1, "a signal for another process of this node: not run");
    }
    // Each relay's copy comes here: one answer for all of them.
    let again = ctx.seen.mark_and_check(nonce, ts);
    if again || [RPC_RESULT, BULK_RESULT, CALL_REFUSED, crate::process::PROCESS_IS, crate::busy::CALL_BUSY].contains(&kind) { return; }
    crate::ops::emit_answer(ctx, Arc::from(crate::process::PROCESS_IS), sender.clone(), from, ctx.names.answer(payload));
}
/// How long a connection asked to make room is read on.
const LEAVES_WITHIN: Duration = Duration::from_secs(1);

/// The type of the record a TLS connection begins with.
pub const TLS_HANDSHAKE: u8 = 22;

pub async fn handle_connection(
    socket: GossipStream,
    peer_addr: SocketAddr,
    ctx: ConnContext,
    place: crate::bounds::InboundLinkGuard,
) -> Result<(), GossipError> {

    let ConnContext {
        task_ctx, peers, shutdown, peer_writers, backoff, n_shards,
        intern_keys, intern_max_keys, max_peers, writer_timing, peer_list_tx,
    } = ctx;
    let node_id         = task_ctx.node_id.clone();
    let gossip_txs      = task_ctx.gossip_txs.clone();
    let seen            = Arc::clone(&task_ctx.seen);
    let max_ttl         = task_ctx.default_ttl;
    let hlc             = Arc::clone(&task_ctx.hlc);
    let signal_boundary = Arc::clone(&task_ctx.signal_boundary);
    let signal_handlers = Arc::clone(&task_ctx.signal_handlers);
    let kv_state        = Arc::clone(&task_ctx.kv_state);
    let sys_violations  = Arc::clone(&task_ctx.sys_namespace_violations);
    let inbound_observer = task_ctx.inbound_observer.get().cloned();
    let wal             = task_ctx.wal.get().cloned();
    let tls             = task_ctx.tls.get().cloned();
    // Identity-and-lifecycle I2 (#796's review, must-address 6): the peer's certificate and the roots generation it was
    // last judged under. The accept's own verdict is not tagged (its server config was loaded before this runs, and the
    // roots may have changed since), so the first frame re-judges it once under the current roots; after that, each
    // change of roots re-judges it on the next frame, and the session closes, that frame unprocessed, when the new roots
    // refuse the peer. No verifier runs on an established session, so an old-root peer's session used to outlive a narrow.
    #[cfg(feature = "tls")]
    let mut session: Option<(u64, Vec<u8>)> = tls.as_ref().and_then(|_| socket.peer_cert_der().map(|d| (u64::MAX, d)));
    // Closure plan C5 (#939's review, round 1): the key the handshake authenticated, and the removal generation it was
    // last judged under (`u64::MAX`: never, so the first frame judges it — a removal can land between the handshake and
    // here). The removal evicts this node's outbound writer to the member, but a session the member opened before its
    // removal stayed open while it kept sending, every frame refused at its arm. Now, on the first frame after the
    // removed set grows, a session whose **certificate's** key is removed closes, that frame unprocessed — never because
    // a frame names a removed origin (a member forwarding a removed member's frame is not the removed member).
    #[cfg(feature = "tls")]
    let session_key: Option<[u8; 32]> = session.as_ref().and_then(|(_, der)| crate::tls::ed25519_key_from_cert_der(der));
    #[cfg(feature = "tls")]
    let mut removal_judged: u64 = u64::MAX;
    // The nodes its certificate names: whose connection this is.
    #[cfg(feature = "tls")]
    let session_nodes: Vec<String> = session.as_ref().and_then(|(_, der)| crate::tls::cert_identity(der)).map_or_else(Vec::new, |id| {
        id.node_uris.iter().filter_map(|u| u.strip_prefix("mycelium://")).map(str::to_owned).collect()
    });
    // The member whose frames these count as: the node its certificate names, or where it comes from.
    let whose = {
        use std::hash::{DefaultHasher, Hash, Hasher};
        let mut h = DefaultHasher::new();
        #[cfg(feature = "tls")]
        let named = session_nodes.first();
        #[cfg(not(feature = "tls"))]
        let named: Option<&String> = None;
        match named { Some(node) => node.hash(&mut h), None => peer_addr.ip().hash(&mut h) }
        h.finish()
    };
    let mut socket = BufReader::with_capacity(8_192, crate::stall::StallGuard::new(socket));
    let frame_progress = crate::stall::StallBound::read_from_config(&task_ctx.config);
    let mut shutdown_rx = shutdown.subscribe();
    // BytesMut: recv_buf.split().freeze() at TTL_OFFSET is O(1) for zero-copy forwarding.
    let mut recv_buf: BytesMut = BytesMut::with_capacity(2_048);
    // Per-connection warning gates (#611's second review): a frame a peer can send in a loop is
    // counted every time and named at most once per `WARN_EVERY_NS`.
    #[cfg(feature = "tls")]
    let mut identity_exempt_warn = crate::bounds::WarnGate::default();
    let mut signer_mismatch_warn = crate::bounds::WarnGate::default();
    #[cfg(feature = "tls")]
    let mut proof_allowance = crate::bounds::ProofAllowance::default();
    // One of their own for records that calls bring: an honest relay passes calls on unread, and junk in them must not use up what a genuine revocation needs.
    #[cfg(feature = "tls")]
    let mut call_allowance = crate::bounds::ProofAllowance::default();
    // Its own gate (#624's review, finding 4): a 2.32 peer's stream of bare signatures must not use up the
    // minute's warning a signer mismatch or a revoked key would have had.
    #[cfg(feature = "tls")]
    let mut unjudged_warn = crate::bounds::WarnGate::default();
    let node_id_str = node_id.to_string();
    let self_hash   = node_id.id_hash();
    // Per-connection anti-entropy rate limit. StateRequest triggers an O(store_size) scan;
    // processing repeated requests from the same peer on the same connection faster than
    // the health-check interval provides no convergence benefit and adds CPU/alloc pressure.
    //
    // Set to interval - 1 so the health monitor's first tick (at t = startup_jitter +
    // interval_secs) arrives at least 1 s after this cooldown expires. Without the gap, the
    // startup StateRequest and the first-tick retry land at the same wall-clock instant,
    // creating a timing race where the retry is spuriously blocked by the cooldown.
    let anti_entropy_cooldown = Duration::from_secs(
        task_ctx.config.health_check_interval_secs.saturating_sub(1).max(1)
    );
    // Monotonic nanoseconds since the run began (clock seam), not an `Instant`: a cooldown is an
    // interval, and the seam is what lets a replay reproduce one without waiting for it.
    let mut last_state_sent: Option<u64> = None;
    // Per-connection inbound rate limiter. Resets every second; 0 = unlimited.
    // The limit is read from the hot cell each frame (WS-C M9) so it can be retuned live.
    let mut rate_window_start = crate::sim_seam::mono_now_ns();
    let mut rate_frame_count: u64 = 0;
    // M7 (WS-C) distributed rate-limiting: the immediate peer's identity (the sender key) + its
    // locally-decided throttle budget, refreshed once per window. Inert unless `rate_observation`.
    let m7_enabled = task_ctx.config.rate_observation_enabled;
    let peer_key: std::sync::Arc<str> = std::sync::Arc::from(peer_addr.to_string());
    let mut sender_throttle: u64 = 0;
    // Row B (post-360 hardening): how long the socket may stay silent. The first frame must arrive
    // within `handshake_timeout_ms` — a peer's writer connects *on* a frame and sends it at once —
    // and after that `inbound_idle_timeout_secs` (0 = never). Before this, a socket that connected
    // and said nothing held its `max_connections` permit for as long as it stayed open.
    let first_frame_bound = Duration::from_millis(task_ctx.config.handshake_timeout_ms);
    let idle_bound = match task_ctx.config.inbound_idle_timeout_secs {
        0 => None,
        n => Some(Duration::from_secs(n)),
    };
    let mut spoke = false;
    // Set once this node asked the connection to leave (`InboundLinks`): when it stops reading, whatever the peer does.
    // When it asked, by the monotonic clock.
    let mut leaves_at: Option<u64> = None;
    let mut brought = crate::seen::Brought::new(Arc::clone(&seen), whose);
    // The node whose `Ping` came here last.
    let mut pinged_by: Option<NodeId> = None;
    // Whether this connection's peer has been answered: its first Ping here gets the ping-back whether or not its
    // sender was already in `peers` (see the Ping arm; the random-partial-mesh gate, 2026-12-15).
    let mut greeted = false;
    // Test-only: the node this connection's peer last named itself (a `Ping` or `StateRequest`
    // sender) — what an anti-entropy entry is attributed to for the frame filter.
    #[cfg(any(test, feature = "test-frame-filter"))]
    let mut conn_peer: u64 = 0;

    loop {
        // The nonces this node holds have a bound (`seen`). Past it this connection is not read until there is room, and its peer waits. Asked before the first frame too,
        // or a member with a new connection for every few frames would never be asked.
        if brought.frames.is_multiple_of(crate::seen::LOOK_EVERY) {
            brought.charge();
            let full = || seen.must_wait(crate::seen::now_ms(), whose, 0, task_ctx.config.max_seen_entries);
            let mut waits = full();
            if waits { task_ctx.transport_bounds.count_seen_set_wait(&peer_addr); }
            while waits && !*shutdown_rx.borrow() {
                // It is this node that does not listen: its peer, perhaps a relay that only passes a flood on, is not silent, and not taken out of the peers for it.
                if let Some(peer) = &pinged_by {
                    peers.pin().update(peer.clone(), |_| crate::sim_seam::mono_instant());
                    stamp_alive(&task_ctx, peer.id_hash());
                }
                crate::sim_seam::sleep_ms("connection/seen-set-room", 100).await;
                waits = full();
            }
        }
        // A large frame grew the buffer (doubling, up to ~16 MiB for a 10 MB frame); give it back
        // before waiting on the next one rather than holding it for the connection's life (#602's
        // round 3, Q4). Frames forwarded zero-copy were split off and own their bytes.
        if recv_buf.capacity() > 1 << 20 {
            recv_buf = BytesMut::with_capacity(2_048);
        }
        let silence_bound = if spoke { idle_bound } else { Some(first_frame_bound) };
        if leaves_at.is_some_and(|asked| crate::sim_seam::mono_since(asked) >= LEAVES_WITHIN) { break; }
        // Two waits per frame (row B; #602's review, finding 1). First the frame's **first byte**,
        // under the silence bound — `handshake_timeout_ms` for a connection's first frame,
        // `inbound_idle_timeout_secs` after it. `fill_buf` consumes nothing, and `biased` keeps this
        // off the hot path: a frame already buffered never arms a timer. Then the rest of the frame
        // under the progress bound only, so a large frame on a slow link is read however long it
        // takes as a whole, while a stall mid-frame is closed and counted apart from silence.
        let arrived: Option<bool> = tokio::select! { biased;
            r = async { socket.fill_buf().await.map(|b| !b.is_empty()) } => match r {
                Ok(true)  => Some(true),
                Ok(false) => break, // closed between frames
                Err(e) if matches!(e.kind(),
                    std::io::ErrorKind::UnexpectedEof | std::io::ErrorKind::ConnectionReset
                    | std::io::ErrorKind::ConnectionAborted | std::io::ErrorKind::BrokenPipe) => break,
                Err(e) => { warn!("Read error from {}: {}", peer_addr, e); break; }
            },
            _ = shutdown_rx.wait_for(|v| *v) => break,
            _ = place.link.leave.notified(), if leaves_at.is_none() => None,
            _ = async {
                let left = LEAVES_WITHIN.saturating_sub(crate::sim_seam::mono_since(leaves_at.expect("guarded")));
                // As the silence bound below: a real socket's deadline, outside the replay kernel's coverage.
                tokio::time::sleep(left + Duration::from_millis(1)).await
            }, if leaves_at.is_some() => break,
            _ = async {
                match silence_bound {
                    // A real-socket deadline: outside the replay kernel's coverage, like the
                    // socket it bounds (inventory §2.4, row B).
                    Some(d) => tokio::time::sleep(d).await,
                    None    => std::future::pending().await,
                }
            } => Some(false),
        };
        // Asked to make room: this side stops sending, which the peer's writer sees as a close, and reads on until the peer
        // closes too. What the peer had written by then is served, and what it had not goes on its next connection.
        let Some(arrived) = arrived else {
            leaves_at = Some(crate::sim_seam::mono_now_ns());
            tokio::select! { biased;
                _ = tokio::io::AsyncWriteExt::shutdown(socket.get_mut()) => {}
                _ = tokio::time::sleep(LEAVES_WITHIN) => {}
            }
            continue;
        };
        if !arrived {
            task_ctx.transport_bounds.count_inbound_timeout();
            tracing::debug!(
                from = %peer_addr, first_frame = !spoke,
                "closing a silent inbound connection (handshake_timeout_ms / inbound_idle_timeout_secs)"
            );
            break;
        }
        socket.get_mut().arm(Some(frame_progress));
        tokio::select! { biased;
            result = read_frame(&mut socket, &mut recv_buf) => match result {
                Ok(())                             => {}
                Err(GossipError::Io(e)) if crate::stall::is_stall(&e) => {
                    task_ctx.transport_bounds.count_frame_stalled();
                    tracing::debug!(from = %peer_addr, "closing an inbound connection stalled mid-frame: {e}");
                    break;
                }
                Err(GossipError::UnsupportedWireVersion { received, current, .. }) => {
                    task_ctx.transport_bounds.refuse_wire_version(crate::bounds::WireDoor::Frame, peer_addr, received, current);
                    break;
                }
                // A TLS handshake record read as a frame's length: its type, and the 3 that every version of TLS begins with.
                Err(GossipError::FrameTooLarge { size, .. }) if tls.is_none() && size >> 16 == usize::from(TLS_HANDSHAKE) << 8 | 3 => {
                    task_ctx.transport_bounds.note_other_mode(peer_addr, true);
                    break;
                }
                Err(e) if is_connection_closed(&e) => break,
                Err(e) => { warn!("Read error from {}: {}", peer_addr, e); break; }
            },
            _ = shutdown_rx.wait_for(|v| *v) => break,
        }
        socket.get_mut().arm(None);

        brought.frames += 1;

        #[cfg(feature = "tls")]
        if let (Some(t), Some((judged_at, der))) = (tls.as_ref(), session.as_mut())
            && *judged_at != t.roots_generation()
        {
            let (now, trusted) = t.verify_member_cert_tagged(der);
            *judged_at = now;
            if !trusted {
                t.note_session_closed(true, der);
                warn!(from = %peer_addr, "closing an inbound session: its certificate does not verify against this node's new roots");
                break;
            }
        }

        #[cfg(feature = "tls")]
        if let Some(key) = session_key.as_ref() {
            let generation = task_ctx.removed.generation();
            if generation != removal_judged {
                removal_judged = generation;
                if task_ctx.removed.is_key_removed(key) {
                    task_ctx.transport_bounds.count_session_closed_by_removal();
                    warn!(from = %peer_addr, "closing an inbound session: its certificate's key is a removed member's (C5)");
                    break;
                }
            }
        }

        spoke = true;
        place.link.note(crate::framing::carried(&recv_buf, &node_id_str), &task_ctx.transport_bounds.inbound_links);

        // Inbound rate limiting: drop frames from a flooding peer. The effective limit is the
        // tightest of the global per-peer limit (`max_inbound_frames_per_sec`, M9-hot) and the M7
        // distributed throttle (a fair-share budget decided from cluster-wide aggregate evidence).
        let global_limit = task_ctx.hot.inbound_fps();
        if global_limit > 0 || m7_enabled {
            let elapsed = crate::sim_seam::mono_since(rate_window_start);
            if elapsed >= Duration::from_secs(1) {
                // Window rollover: publish this peer's observed rate as shared M7 evidence, then
                // refresh its locally-decided throttle budget for the new window.
                if m7_enabled {
                    if rate_frame_count > 0 {
                        crate::rate::publish_observation(&task_ctx, &peer_key, rate_frame_count);
                    }
                    sender_throttle = crate::rate::throttle_for(&task_ctx, &peer_key);
                }
                rate_frame_count = 0;
                rate_window_start = crate::sim_seam::mono_now_ns();
            }
            rate_frame_count += 1;
            let effective = match (global_limit, sender_throttle) {
                (0, t) => t,
                (g, 0) => g,
                (g, t) => g.min(t),
            };
            if effective > 0 && rate_frame_count > effective {
                if crate::framing::individual_frame(&recv_buf) {
                    task_ctx.transport_bounds.individual_drops.note(crate::bounds::IndividualDoor::RateLimited.of(crate::framing::about_names(&recv_buf)), 1, &peer_addr);
                }
                warn!(
                    from = %peer_addr,
                    fps  = rate_frame_count,
                    limit = effective,
                    "inbound rate limit exceeded; dropping frame"
                );
                continue;
            }
        }

        // Fast-path dedup. NONCE_OFFSET=4 points at the u64 nonce in fixed-int
        // encoding for Data frames (tag DATA_TAG = [0,0,0,0] LE).
        // Under TTL=5, ~80% of inbound Data frames are duplicates; this saves
        // a full decode + two heap allocations (Arc<str> key, Bytes value) on
        // every duplicate. Without `[tls]` a frame whose first bytes look like a
        // valid Data header marks that nonce, whoever made it.
        //
        // Non-Data variants fall through with no logging — that's intentional.
        // Signal, Ping, StateRequest, and StateResponse have variable-length
        // payloads ahead of any nonce, so we let the full decoder below handle
        // their dedup and dispatch. Logging here would be noisy on every Ping.
        if recv_buf.len() >= NONCE_OFFSET + 8
            && recv_buf[..4] == DATA_TAG
        {
            let nonce = u64::from_le_bytes(
                recv_buf[NONCE_OFFSET..NONCE_OFFSET + 8].try_into()
                    .expect("NONCE_OFFSET..NONCE_OFFSET+8 is always 8 bytes; length checked above"),
            );
            let ts = crate::seen::now_ms();
            // **A node with `[tls]` marks only what has proved itself**, by more than its nonce (the `Data` and `SignedData` arms): whoever passes
            // a write on knows that, and could have the write itself dropped as a copy of some other frame.
            #[cfg(feature = "tls")]
            let proving = tls.is_some();
            #[cfg(not(feature = "tls"))]
            let proving = false;
            #[cfg(any(test, feature = "test-support"))]
            if proving { seen.mark_and_check(nonce, ts); }
            if !proving && seen.mark_and_check(nonce, ts) {
                continue;
            }
        }

        let msg: WireMessage = match crate::codec::decode_wire(&recv_buf) {
            Ok(m) => m,
            Err(e) => {
                task_ctx.transport_bounds.note_unreadable(crate::bounds::WireDoor::Frame, peer_addr, &e);
                continue;
            }
        };

        // Liveness from traffic (identity-and-lifecycle §9 O15, #868): each arm stamps its frame's
        // origin with `stamp_alive` on its accept path only — after the frame filter, the removal
        // checks, dedup, the signer and signature checks — never on a frame it drops (#936's review,
        // finding 2). A `StateResponse` carries others' old writes and names no origin: never stamped.
        match msg {
            WireMessage::Ping { sender, known_peers } => {
                #[cfg(any(test, feature = "test-frame-filter"))]
                { conn_peer = sender.id_hash(); }
                // Closure plan C5: a removed member is not a peer, however it announces itself. Each C5
                // refusal on this loop is counted at its frame (`TransportBounds::count_removed_member_frame`).
                if task_ctx.removed.is_node_removed(&sender) {
                    task_ctx.transport_bounds.count_removed_member_frame(crate::bounds::RemovedFrame::Ping);
                    continue;
                }
                pinged_by = Some(sender.clone());
                let now = std::time::Instant::now();
                let sender_is_new = {
                    let guard = peers.pin();
                    // Never peer with OURSELVES. A spoofed/reflected Ping carrying this node's own
                    // NodeId must not enter the `peers` table — it would create a standing
                    // self-connection + inflate the fan-out counts, and persist (self never becomes
                    // Dead under SWIM). Mirrors the `known_peers` self-filter below; the direct
                    // `sender` was the one unguarded insert (audit 2026-07-15 pass 5).
                    let is_new = if sender == node_id {
                        false
                    } else {
                        #[cfg(any(test, feature = "test-frame-filter"))]
                        if let Some(hook) = TEST_BEFORE_PEER_INSERT.pin().get(&sender.to_string()).cloned() {
                            hook(&sender);
                        }
                        let is_new = guard.insert(sender.clone(), now).is_none();
                        // Re-checked after the insert (#801's confirm round, C2): a removal applied
                        // between the check above and the insert has already cleared `peers`, so the
                        // insert would outlive it. The removal (`membership_ops::apply`) stores the
                        // set, fences, then clears `peers`; this side stores `peers`, fences, then
                        // loads the set. The two `SeqCst` fences close the store-buffering litmus
                        // (each side's load missing the other's store, which acquire/release and x86
                        // allow — the clear of a key not yet present writes nothing to order by), so
                        // at least one side sees the other.
                        std::sync::atomic::fence(std::sync::atomic::Ordering::SeqCst);
                        if task_ctx.removed.is_node_removed(&sender) {
                            guard.remove(&sender);
                            task_ctx.transport_bounds.count_removed_member_frame(crate::bounds::RemovedFrame::Ping);
                            continue;
                        }
                        is_new
                    };
                    // Only add piggybacked peers while the table has room.
                    // The direct sender is always admitted (inserted above); only
                    // the forwarded list is capped.
                    let mut dropped_peers = 0usize;
                    for peer in known_peers {
                        if peer == node_id { continue; }
                        // Closure plan C5 (#801's confirm round, C3): a peer that has not applied a
                        // removal still lists the removed member; it is not re-introduced here.
                        if task_ctx.removed.is_node_removed(&peer) { continue; }
                        if guard.len() < max_peers {
                            guard.get_or_insert(peer.clone(), now);
                            // Re-checked after the insert, behind the same `SeqCst` fence, as the
                            // sender is (C2; the store-buffering litmus).
                            std::sync::atomic::fence(std::sync::atomic::Ordering::SeqCst);
                            if task_ctx.removed.is_node_removed(&peer) {
                                guard.remove(&peer);
                            }
                        } else {
                            dropped_peers += 1;
                        }
                    }
                    if dropped_peers > 0 {
                        warn!(
                            from = %sender, dropped = dropped_peers, max_peers,
                            "Ping: max_peers reached; dropped piggybacked peers"
                        );
                    }
                    is_new
                };
                stamp_alive(&task_ctx, sender.id_hash());
                task_ctx.transport_bounds.route_asks.pings.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                // The ping-back answers a sender new to `peers` OR, with SWIM off, a connection's first Ping. `peers`
                // also fills from other nodes' `known_peers`, so a sender heard of second-hand before its own Ping
                // arrived was not new, got no ping-back, and did not list this node — its bootstrap peer — until this
                // node's next health tick pinged it (10 s by default). Seen on the random partial-mesh gate
                // (2026-12-15): node 0 learned node 2 from node 4's Ping before 2's hello arrived. Bounded: one
                // answer per connection, so a pair exchanges at most three Pings per connection. Not under SWIM:
                // TCP Pings still arrive there (`GossipAgent::connect_peer` sends one), and SWIM, not the ping-back,
                // makes membership mutual. Activation and the state pull stay on a new sender only, so a known
                // sender's reconnect never re-pulls state (#927's periodic pull and the dialer's own pull cover it).
                let answer = sender_is_new || (!greeted && !task_ctx.config.swim_failure_detector && sender != node_id);
                greeted = true;
                if sender_is_new {
                    // Event-driven fan-out activation (WS-B M4: bounded). Add the new peer
                    // to the *current* active forwarding set so it is immediately sendable
                    // (signals, RPC responses, votes) — but only while the set is below the
                    // resolved fan-out `k`, so this never un-bounds it. Appending to the
                    // current published set (rather than republishing the full peer map)
                    // keeps it consistent with the health monitor's sticky set; once the set
                    // is at `k`, new peers are reached via multi-hop flooding instead. The
                    // health monitor remains the steady-state reconciler/evictor.
                    let known_len = peers.pin().len();
                    // send_if_modified, NOT borrow()+send(): two connection handlers racing
                    // through here (two peers dialing in at once — a fresh seed's normal
                    // startup) each saw the same borrowed snapshot and the second send()
                    // overwrote the first's peer — a lost update that left the loser
                    // unsendable until the health monitor's first reconcile (~10 s), which
                    // an early Individual-scoped RPC response then hit as a drop/timeout.
                    peer_list_tx.send_if_modified(|current| {
                        // Cap sizing includes the published set, not just the map — the
                        // watch is bootstrap-seeded before those peers appear in the map
                        // (see the SWIM twin in swim.rs::apply_effect for the failure).
                        let sizing = known_len.max(current.len() + 1);
                        let k = crate::config::resolved_fanout(
                            task_ctx.config.gossip_fanout, task_ctx.config.max_active_connections, sizing);
                        if current.contains(&sender) || current.len() >= k.max(1) {
                            return false;
                        }
                        let mut next: Vec<NodeId> = current.to_vec();
                        next.push(sender.clone());
                        *current = next.into();
                        true
                    });
                }
                if answer {
                    // Ping-back on first learn (2026-07-21): the reverse half of
                    // ping-before-pull. The activation above makes `sender` sendable
                    // FROM us, but they may not know US yet — their map fills only via
                    // *their* Ping arm. One Ping back closes both directions immediately.
                    // Loop-safe: fires only on `answer` (a new sender, or with SWIM off a
                    // connection's first Ping), so a connection answers no Ping after its first
                    // unless the sender is new (worst case three pings per connection). TCP
                    // Pings do arrive under SWIM (`connect_peer`), but only a new sender's is
                    // answered there.
                    //
                    // The ping-back MUST carry the peer-exchange sample like every tick
                    // ping: a seed's ping-back is often the newcomer's only introduction
                    // to the rest of the cluster before the first health tick — an
                    // empty-`known_peers` ping-back left a fresh trio mutually unknown
                    // when the introducer died pre-tick (the failover regression,
                    // 2026-07-21: client + secondary isolated, maps evicted to zero).
                    let pong_known: Vec<NodeId> = {
                        let guard = peers.pin();
                        guard.iter()
                            .filter(|(id, _)| **id != sender)
                            .map(|(id, _)| id.clone())
                            .take(task_ctx.config.ping_peer_sample_size)
                            .collect()
                    };
                    let pong = crate::codec::wire_to_bytes(&WireMessage::Ping {
                        sender: node_id.clone(),
                        known_peers: pong_known,
                    });
                    if let Some(tx) = crate::writer::get_or_spawn_writer(
                        &sender, &peer_writers, task_ctx.hot.writer_depth(), backoff,
                        &writer_timing, &shutdown, &kv_state.dropped_frames, tls.clone(), gossip_txs.unsent(),
                    ) {
                        // A dropped pong looks to the peer exactly like a dead node, so the drop
                        // is worth replaying rather than re-provoking.
                        let _ = tx.try_send_counted("writer/pong", pong);
                    }
                }
                if sender_is_new {
                    let bucket_hashes = crate::store::store_bucket_hashes(&kv_state);
                    request_state(&sender, &peer_writers, task_ctx.hot.writer_depth(), backoff, &writer_timing, &shutdown, &node_id, &kv_state.hash_acc, &kv_state.dropped_frames, bucket_hashes, tls.clone(), gossip_txs.unsent());
                }
            }

            WireMessage::StateRequest { sender, store_hash: their_hash, bucket_hashes: their_buckets } => {
                #[cfg(any(test, feature = "test-frame-filter"))]
                { conn_peer = sender.id_hash(); }
                // Closure plan C5: a removed member is not a peer and is sent nothing — no anti-entropy
                // reply, so not the store — whether or not it is still listed in `peers` (#936's review,
                // round 3: this arm had no removal check of its own). Counted, as every arm's C5 refusal is.
                if task_ctx.removed.is_node_removed(&sender) {
                    task_ctx.transport_bounds.count_removed_member_frame(crate::bounds::RemovedFrame::StateRequest);
                    continue;
                }
                // Trusted-domain check: sender must be a known peer. We do not verify that
                // peer_addr matches sender.to_socket_addr() — that would reject NAT'd topologies.
                // In the trusted domain a connected node could spoof the sender field; the
                // consequence is a StateResponse routed to another peer, which is harmless.
                if !peers.pin().contains_key(&sender) {
                    warn!("Ignoring StateRequest from unknown peer {} (reported as {})", peer_addr, sender);
                    continue;
                }
                stamp_alive(&task_ctx, sender.id_hash());
                // Rate-limit: one full anti-entropy scan per health-check interval per connection.
                // A reconnecting peer gets a fresh connection and a fresh cooldown window.
                if last_state_sent.is_some_and(|t| crate::sim_seam::mono_since(t) < anti_entropy_cooldown) {
                    tracing::debug!(
                        "Anti-entropy cooldown active for {}; ignoring repeated StateRequest",
                        sender
                    );
                    continue;
                }
                // Row B: at most one reply per peer in flight. The slot is held by every frame of
                // the reply and released when the last is written or dropped, so a peer that does
                // not read gets one dump, not one per reconnect (the cooldown above is
                // per-connection). Claimed before the dump is built — building it is the cost.
                let Some(slot) = task_ctx.transport_bounds.claim_reply(&sender) else {
                    tracing::debug!("Anti-entropy reply to {} still in flight; StateRequest skipped", sender);
                    continue;
                };
                // Anti-entropy fast-path: if the sender's store hash matches ours and is
                // non-zero (zero = "no digest" sentinel from v7 peers), send an empty
                // StateResponse to acknowledge we're alive without transferring entries.
                let my_hash = store_hash_acc(&kv_state.hash_acc);
                if their_hash != 0 && their_hash == my_hash {
                    let data: Bytes = crate::bounds::hold_slot(crate::codec::wire_to_bytes(
                        &WireMessage::StateResponse { entries: vec![] }), &slot);
                    drop(slot);
                    if let Some(tx) = get_or_spawn_writer(&sender, &peer_writers, task_ctx.hot.writer_depth(), backoff, &writer_timing, &shutdown, &kv_state.dropped_frames, tls.clone(), gossip_txs.unsent()) {
                        tokio::spawn(async move {
                            if !tx.send_counted(data).await {
                                tracing::error!("Fast-path StateResponse writer for {} has exited", sender);
                            }
                        });
                    }
                    last_state_sent = Some(crate::sim_seam::mono_now_ns());
                    continue;
                }
                // Merkle delta sync: the sender's `bucket_hashes` is its per-bucket
                // digest of its live store. We send every entry (incl. tombstones, so
                // deletes propagate) that falls in a bucket whose hash differs from ours,
                // plus a full dump when the digest is absent (no-digest sentinel: empty
                // store, first contact) or malformed.
                // The sender applies LWW, so sending a whole divergent bucket is safe —
                // entries it already has at an equal/newer timestamp are no-ops.
                let full_dump = their_buckets.len() != crate::store::ANTI_ENTROPY_BUCKETS;
                let entries: Vec<SyncEntry> = {
                    let guard = kv_state.store.pin();
                    if full_dump {
                        guard.iter()
                            .map(|(k, v)| SyncEntry {
                                key:          Arc::clone(k),
                                value:        v.data.clone().unwrap_or_default(),
                                timestamp:    v.timestamp,
                                is_tombstone: v.data.is_none(),
                            })
                            .collect()
                    } else {
                        let my_buckets = crate::store::store_bucket_hashes(&kv_state);
                        guard.iter()
                            .filter(|(k, _)| {
                                let b = crate::store::bucket_for_key(k);
                                my_buckets[b] != their_buckets[b] // bucket diverges
                            })
                            .map(|(k, v)| SyncEntry {
                                key:          Arc::clone(k),
                                value:        v.data.clone().unwrap_or_default(),
                                timestamp:    v.timestamp,
                                is_tombstone: v.data.is_none(),
                            })
                            .collect()
                    }
                };
                // Chunk the response so the total divergent set is never bounded by one
                // frame: each chunk stays under a conservative byte budget and the sender
                // applies chunks independently (entries bypass the seen-set, TTL = 1), so
                // N frames are semantically identical to one. Pre-2026-07-02 this was a
                // single frame and a >MAX_FRAME_BYTES store *silently could not bootstrap
                // a late joiner* (skipped with a warn, never retried). An individual entry
                // that alone exceeds the budget is skipped with a warn naming the key —
                // `kv_set` now rejects such writes, so only a legacy store can hold one —
                // and the rest of the sync still proceeds.
                let chunk_budget = crate::framing::MAX_KV_WRITE_BYTES;
                let mut chunks: Vec<Vec<SyncEntry>> = Vec::new();
                let mut chunk: Vec<SyncEntry> = Vec::new();
                let mut chunk_bytes = 0usize;
                for e in entries {
                    // Conservative per-entry envelope: key/value length prefixes,
                    // timestamp, tombstone flag (~25 B actual).
                    let e_bytes = e.key.len() + e.value.len() + 64;
                    if e_bytes > chunk_budget {
                        warn!(
                            "skipping anti-entropy for oversized entry '{}' ({} B > {} B budget) \
                             — entry cannot fit a gossip frame; peers will never receive it",
                            e.key, e.value.len(), chunk_budget,
                        );
                        continue;
                    }
                    if chunk_bytes + e_bytes > chunk_budget {
                        chunks.push(std::mem::take(&mut chunk));
                        chunk_bytes = 0;
                    }
                    chunk.push(e);
                    chunk_bytes += e_bytes;
                }
                // Always send the final chunk, even when empty: an empty StateResponse
                // doubles as the liveness ack (same as the fast-path above).
                chunks.push(chunk);
                let frames: Vec<Bytes> = chunks.into_iter()
                    .map(|entries| crate::bounds::hold_slot(
                        crate::codec::wire_to_bytes(&WireMessage::StateResponse { entries }), &slot))
                    .collect();
                drop(slot);
                // Use send().await (not try_send) — StateResponse is a rare,
                // join-time message. Dropping it causes permanent divergence
                // because StateRequest is only sent on first contact; there is
                // no automatic retry. Wrap in spawn so the connection handler
                // is not blocked waiting for the writer to drain.
                if let Some(tx) = get_or_spawn_writer(&sender, &peer_writers, task_ctx.hot.writer_depth(), backoff, &writer_timing, &shutdown, &kv_state.dropped_frames, tls.clone(), gossip_txs.unsent()) {
                    tokio::spawn(async move {
                        for data in frames {
                            if !tx.send_counted(data).await {
                                error!("StateResponse writer for {} has exited", sender);
                                break;
                            }
                        }
                    });
                }
                last_state_sent = Some(crate::sim_seam::mono_now_ns());
            }

            WireMessage::StateResponse { entries } => {
                for entry in entries {
                    #[cfg(any(test, feature = "test-frame-filter"))]
                    if crate::store::frame_filtered(&kv_state, &crate::store::FrameView::Kv { key: &entry.key, sender: conn_peer }) {
                        continue;
                    }
                    // Absorb the remote HLC stamp so our clock dominates anything
                    // anti-entropy hands us, even on a fresh restart where the
                    // local clock is otherwise far behind any prior cluster state.
                    // Not applied where the stamp is too far ahead ([`admitted`]): the peer that holds it offers it again.
                    if !admitted(&task_ctx, &hlc, crate::bounds::StampDoor::AntiEntropy, entry.timestamp, None) { continue; }
                    // Intern keys from anti-entropy the same way as Data messages so
                    // both paths share the same Arc<str> allocation for the same key.
                    let key = if intern_keys { intern_key(entry.key, intern_max_keys) } else { entry.key };
                    let update = GossipUpdate {
                        // StateResponse entries bypass the seen-set; TTL=1 prevents re-gossip.
                        nonce:        ANTI_ENTROPY_NONCE,
                        sender:       node_id.id_hash(),
                        ttl:          1,
                        is_tombstone: entry.is_tombstone,
                        timestamp:    entry.timestamp,
                        key,
                        value:        entry.value,
                    };
                    // Apply (running the `sys/` tripwire), then persist (persistence.rs durability
                    // invariant 1). An anti-entropy entry names no writer: `Origin::Unknown`.
                    let outcome = apply_inbound_then_append(wal.as_ref(), &kv_state, &update, Origin::Unknown, &node_id_str, self_hash, &sys_violations, inbound_observer.as_ref()).await;
                    if outcome == crate::receipt::LocalApplication::Applied {
                        task_ctx.transport_bounds.route_asks.pulled(crate::hlc::physical_ms(update.timestamp));
                    }
                    // A record of a node not trusted yet, brought by the pull: judged as one that came as a frame is.
                    #[cfg(feature = "tls")]
                    if let Some(rest) = update.key.strip_prefix(crate::signal::kv_ns::IDENTITY_CERT)
                        && let Some(of) = certificate_path(&update.key)
                        && !task_ctx.trusted_keys(&of.0).contains(&of.1)
                        && certificate_record_proves_itself(&task_ctx, rest, &update.value)
                    {
                        let judging = task_ctx.key_standing.judging(of.0.id_hash());
                        judge_applied_record(&task_ctx, &of, &update.key, &update.value);
                        drop(judging);
                        judged_elsewhere(&task_ctx, of.0.id_hash()).await;
                    }
                }
                #[cfg(feature = "metrics")]
                metrics::counter!("gossip_anti_entropy_rounds_total").increment(1);
            }

            WireMessage::Signal { ttl, nonce, from, to, sender, scope, kind, payload, hlc_seq } => {
                #[cfg(any(test, feature = "test-frame-filter"))]
                if crate::store::frame_filtered(&kv_state, &crate::store::FrameView::Signal {
                    kind: &kind, payload: &payload, sender: sender.id_hash() }) {
                    continue;
                }
                // Closure plan C5: a removed member's signals are dropped, not delivered or forwarded.
                if task_ctx.removed.is_node_removed(&sender) {
                    task_ctx.transport_bounds.count_removed_member_frame(crate::bounds::RemovedFrame::Signal);
                    continue;
                }
                let addressed_here = matches!(&scope, SignalScope::Individual(peer) if *peer == node_id);
                // Whether the frame came on its sender's own connection: under TLS its certificate names the sender, in plaintext it
                // comes from the sender's host.
                let its_own = || {
                    let by_address = || sender.to_socket_addr().ip().to_canonical() == peer_addr.ip().to_canonical();
                    #[cfg(feature = "tls")]
                    let its_own = if tls.is_some() { matches!(&session_nodes[..], [one] if one == sender.as_str()) } else { by_address() };
                    #[cfg(not(feature = "tls"))]
                    let its_own = by_address();
                    its_own
                };
                // #917's detector: a member forwards to this node (counted before the seen-set). A call or a reply its sender
                // brought here itself shows no such thing.
                if !(addressed_here && its_own()) {
                    signal_handlers.count_inbound_frame();
                    task_ctx.transport_bounds.route_asks.forwarded();
                }
                // #922: a member nobody forwards to asks for itself, on its own connection. It ends here, for no handler and no relay. Without SWIM it
                // may have left this node's list, for the same reason: it is taken at its word, as by a Ping.
                if &*kind == crate::route_ask::ROUTE_ASK {
                    let own_conn = its_own();
                    if addressed_here && !own_conn && task_ctx.transport_bounds.route_asks.astray.fetch_add(1, std::sync::atomic::Ordering::Relaxed) == 0 {
                        tracing::info!(%sender, from = %peer_addr, "a request for a route that does not come from the node it names is not taken: in plaintext, as from behind a translated address (said once)");
                    }
                    if addressed_here && own_conn && sender != node_id && (!task_ctx.config.swim_failure_detector || peers.pin().contains_key(&sender))
                        && let Some(ticks) = payload.first_chunk::<4>()
                    {
                        task_ctx.transport_bounds.route_asks.askers.ask(&sender, u32::from_le_bytes(*ticks));
                    }
                    continue;
                }
                let ts = crate::seen::now_ms();
                // RG5 step 1: the seen-set entry also records the clamped budget a first copy is passed on with
                // (none for a frame addressed to this node: its route ends here, #162), so a later copy carrying more
                // hops is counted — once per nonce — before it is dropped as before. Detection only: no forward and no
                // admission changes.
                let is_question = &*kind == crate::process::PROCESS_ASK;
                // Under TLS a certificate names the node whose connection this is. In plaintext a call with no name is taken from any: a
                // caller behind a translated address, or with several, has no other, and a relay that would take a name off could as well
                // make up the call.
                #[cfg(feature = "tls")]
                let unnamed_counts = tls.is_none() || session_nodes.iter().any(|n| n == sender.as_str());
                #[cfg(not(feature = "tls"))]
                let unnamed_counts = true;
                task_ctx.names.heard(&sender, from);
                // **It is for this process, or it is not run** (`process`), whatever its kind, before any signature and any handler. A question is
                // for whoever is there.
                if addressed_here && !is_question && !task_ctx.names.is_for_me(to, unnamed_counts) {
                    refuse_for_another_process(&task_ctx, &sender, from, (nonce, ts), &kind, &payload);
                    continue;
                }
                // No honest node sends a call by a relay without a name: passed on, it could run twice.
                if !addressed_here && to == 0 && !is_question && matches!(&scope, SignalScope::Individual(_)) {
                    if let SignalScope::Individual(peer) = &scope { task_ctx.transport_bounds.individual_drops.note(crate::bounds::IndividualDoor::Unnamed, 1, peer); }
                    continue;
                }
                let mark = seen.mark_signal(nonce, ts, (!addressed_here).then(|| ttl.min(max_ttl)));
                if let crate::seen::SignalMark::LaterWithMoreHops { spent_first } = mark {
                    signal_handlers.count_later_copy_more_hops(spent_first);
                }
                if mark.is_duplicate() {
                    continue;
                }
                stamp_alive(&task_ctx, sender.id_hash());
                // Before the call is handed on, and it alone: every other kind of frame has its record from the connection it came on.
                #[cfg(feature = "tls")]
                if addressed_here && sender != node_id && let Some(brought) = tls.as_ref().and_then(|t| t.call_reader()).and_then(|read| read(&kind, &payload)) {
                    take_record_of_a_call(&task_ctx, &sender, brought, &mut call_allowance, wal.as_ref()).await;
                }
                // A request with no signature counts on its sender's own connection alone, and only while the key that made the connection is the
                // sender's: a session outlives the end of its key.
                #[cfg(feature = "tls")]
                let straight = tls.is_none() || addressed_here && its_own() && session_key.as_ref().is_some_and(|k| task_ctx.trusted_keys(&sender).contains(k));
                #[cfg(not(feature = "tls"))]
                let straight = true;
                // The two kinds about names end here, for no handler and no relay.
                if addressed_here && is_question {
                    crate::ops::emit_answer(&task_ctx, Arc::from(crate::process::PROCESS_IS), sender, from, task_ctx.names.answer(&[]));
                    continue;
                }
                if addressed_here && &*kind == crate::process::PROCESS_IS {
                    // A call of this node's waits for it, and is told; or this node asked. Else it is any member's word, and changes nothing by itself.
                    let name = payload.clone();
                    let told = task_ctx.reply_interceptor.as_ref()
                        .is_some_and(|claim| claim(&Signal { kind, scope, payload, sender: sender.clone(), nonce, process: from, named: to, straight }));
                    if told {
                        task_ctx.names.turned_away.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    } else if !task_ctx.names.answered_question(&sender, from, &name)
                        && task_ctx.names.of(&sender).is_some_and(|known| known != from)
                    {
                        // Perhaps it refused a signal nobody waits for, and this node names a process that has gone: the peer is asked. Its record
                        // would say so too, unless its clock was set back.
                        crate::ops::ask_process(&task_ctx, &sender, false);
                    }
                    continue;
                }
                if addressed_here && let Some(calls) = task_ctx.transport_bounds.calls.get() {
                    calls.called_by(&sender, its_own());
                }
                // A peer that is full did not run some calls of this node's (`busy`).
                if addressed_here && &*kind == crate::busy::CALL_BUSY {
                    crate::busy::heard(&task_ctx, &sender, from, &payload);
                    continue;
                }
                // Advance HLC on ordered signals so local writes after this
                // observation carry a strictly greater timestamp.
                if let Some(seq) = hlc_seq {
                    hlc.observe(seq);
                }
                // Boundary check: act if admitted (forwarding is unconditional below).
                // Individual signals bypass opacity — no routing alternative exists.
                // Cluster/Group signals are subject to load-adaptive opacity: when handler
                // channels fill up the boundary probabilistically blocks admission,
                // shedding load to less-busy peers without coordination.
                if signal_boundary.read().admits(&scope) {
                    let mut fill = 0.0;
                    let admit = match &scope {
                        SignalScope::Individual(_) => true,
                        // Layer III's messages are never shed (`signal::never_shed`): a full channel still drops them,
                        // counted by door.
                        _ if crate::signal::never_shed(&kind) => true,
                        _ => {
                            let handler_fill = signal_handlers.fill_ratio(&kind);
                            fill = handler_fill.max(crate::framing::gossip_shard_fill(&gossip_txs));
                            fill == 0.0 || fastrand::f32() >= fill
                        }
                    };
                    if admit {
                        let raw_signal = Signal {
                            kind: Arc::clone(&kind), scope: scope.clone(),
                            payload: payload.clone(), sender: sender.clone(), nonce, process: from, named: to, straight,
                        };
                        // When ordered delivery is enabled and the signal carries an
                        // hlc_seq, route through the reorder buffer; otherwise deliver
                        // directly. Unordered signals (hlc_seq = None) always bypass.
                        let signals_to_deliver: Vec<Signal> =
                            if let (Some(seq), Some(rbuf)) = (hlc_seq, &task_ctx.reorder_buf) {
                                // Drain any stale entries before ingesting the new one.
                                let mut buf = rbuf.lock().unwrap_or_else(|e| e.into_inner());
                                let mut out = buf.flush_expired();
                                out.extend(buf.ingest(seq, raw_signal));
                                out
                            } else {
                                vec![raw_signal]
                            };

                        for sig in signals_to_deliver {
                        // Opt-in O(1) fast-path: the upper service layer may register a
                        // reply interceptor (`CoreCtx::reply_interceptor`) that claims
                        // correlated rpc.result / bulk.result signals — firing the waiting
                        // oneshot — and returns true to skip the signal_handlers fan-out.
                        // Core stays RPC-agnostic: it only asks "did anything claim this?".
                        let nonce_claimed = match task_ctx.reply_interceptor.as_ref() {
                            Some(claim) => claim(&sig),
                            None => false,
                        };
                        if !nonce_claimed && signal_handlers.deliver(&sig) { crate::busy::refuse(&task_ctx, &sig); }
                        // Quorum evidence: write sys/quorum/{kind}/{sender} to Layer I — through the helpers the
                        // emit path's local delivery shares (`ops::apply_quorum_evidence`, ER38 R10-10), so the two
                        // cannot drift. Applied first; persisted only if the store applied it (ER43's review, S1(b)).
                        if let Some(upd) = crate::ops::apply_quorum_evidence(&task_ctx, &sig) {
                            if let Some(ref wal) = wal
                                && !crate::ops::append_evidence_off_caller(wal, &sig.kind, &upd)
                            {
                                // Queued, not awaited (§9 O11, PR 2): under `flush` the reader does not pause
                                // for this record's sync — the writer's batch syncs it — and the bounded
                                // inbound lead still holds the reader (backpressure kept, nothing dropped).
                                // A control kind's or `rpc.result`'s goes off the reader instead (B1, M4).
                                let _ = wal.append_queued(sync_entry_from(&upd)).await;
                            }
                            crate::ops::gossip_evidence(&task_ctx, upd);
                        }
                        } // end for sig in signals_to_deliver
                    } else {
                        // Shed: no subscriber here sees it, and its nonce is already in the seen-set, so a
                        // relayed copy is a duplicate. Counted by door, and by kind for a watched kind.
                        signal_handlers.count_drop(&kind, crate::signal::SignalDropDoor::ShedInbound);
                        crate::ops::note_not_delivered(&task_ctx, &kind, &scope, Some(fill));
                    }
                } else {
                    crate::ops::note_not_delivered(&task_ctx, &kind, &scope, None);
                }
                // Always forward — epidemic propagation regardless of scope.
                // Signal frames have variable-length scope so TTL cannot be decremented
                // in-place at a fixed offset (unlike Data frames). Full re-encode required.
                // The hop budget is clamped to this node's own `default_ttl`, as a received write's is (#960): a
                // peer's TTL is its request, and how far this node relays is this node's promise. The clamp limits
                // reach for every scope alike and filters none — forwarding stays unconditional. Counted when it binds,
                // and only for a frame that goes on: one addressed to this node ends here (#162, the shard terminates
                // it), so its budget limits no reach and is not counted (#960's review, M1).
                let fwd_ttl = ttl.min(max_ttl);
                if fwd_ttl < ttl && !matches!(&scope, SignalScope::Individual(peer) if *peer == node_id) {
                    task_ctx.transport_bounds.count_signal_ttl_clamped();
                }
                if fwd_ttl > 1 {
                    let hint = match &scope {
                        SignalScope::Cluster             => ForwardHint::All,
                        SignalScope::Group(name)        => ForwardHint::Group(Arc::clone(name)),
                        SignalScope::Individual(peer)   => ForwardHint::Individual(peer.clone()),
                        SignalScope::Groups(_)          => ForwardHint::All,
                    };
                    let shard = shard_for_key(&kind, n_shards);
                    let fwd_kind = Arc::clone(&kind);
                    let mut fwd_buf = BytesMut::with_capacity(recv_buf.len());
                    crate::codec::encode_wire(&mut fwd_buf, &WireMessage::Signal {
                        ttl: fwd_ttl - 1, nonce, from, to,
                        sender: sender.clone(), scope, kind, payload, hlc_seq,
                    });
                    relay_signal(&gossip_txs, &signal_handlers, &task_ctx.transport_bounds.individual_drops, shard, &fwd_kind, (fwd_buf.freeze(), sender.id_hash(), hint), &peer_addr);
                } else if !matches!(&scope, SignalScope::Individual(peer) if *peer == node_id) {
                    // Its hop budget spent — as it arrived, or clamped to this node's `default_ttl` of 1 (#960):
                    // delivered here (if admitted), relayed to no one — counted (#953). For a
                    // Cluster or Group signal not a loss when other routes cover the rest (the TTL bounds the flood by
                    // design); for an Individual frame addressed to another node this can be its only copy, so a
                    // delivery failure. Either way the count names the node that did not relay.
                    signal_handlers.count_hops_spent();
                    if let SignalScope::Individual(peer) = &scope {
                        task_ctx.transport_bounds.individual_drops.note(crate::bounds::IndividualDoor::HopsSpent.of(crate::process::about_names(kind.as_bytes())), 1, peer);
                    }
                }
            }

            // signed-dispatch: allow (receive path — the frame a peer sent, not a local write)
            WireMessage::Data(mut update) => {
                task_ctx.transport_bounds.route_asks.forwarded();
                #[cfg(any(test, feature = "test-frame-filter"))]
                if crate::store::frame_filtered(&kv_state, &crate::store::FrameView::Kv { key: &update.key, sender: update.sender }) {
                    continue;
                }
                // Closure plan C5: a write originated by a removed member is not applied or forwarded.
                if task_ctx.removed.is_hash_removed(update.sender) {
                    task_ctx.transport_bounds.count_removed_member_frame(crate::bounds::RemovedFrame::Data);
                    continue;
                }
                // Post-360 plan row F: a TLS node signs every KV write it originates, so an unsigned
                // `Data` frame at a TLS node is either a peer still on 2.32 (whose agent sent its own
                // writes unsigned) or a member writing under another's `sender` hash by not signing.
                // Row F2: refused and counted, with no setting that changes it
                // (`docs/guide/deprecations.md` §40) — row F's one-release window (§35) is closed.
                #[cfg(feature = "tls")]
                let identity_frame = if tls.is_some() { self_authenticating_identity(&task_ctx, &update) } else { IdentityFrame::Other };
                #[cfg(feature = "tls")]
                if identity_frame == IdentityFrame::Stale {
                    // A superseded sealed record, replayed: refused (N4).
                    task_ctx.transport_bounds.kv_identity_stale_refused.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    if let Some(suppressed) = identity_exempt_warn.admit(crate::sim_seam::mono_now_ns(), WARN_EVERY_NS) {
                        warn!(from = %peer_addr, key = %update.key, suppressed,
                            "sealed identity record lacks keys already held for its node — refused (a replay, or the node restarted without its stored history, or was re-keyed)");
                    }
                    continue;
                }
                #[cfg(feature = "tls")]
                if identity_frame == IdentityFrame::Revoked {
                    // Signed by a key its node has revoked (row Q): refused.
                    let retired = sealed_signer(&update).is_some_and(|(node, signer)| task_ctx.is_key_retired(&node, &signer));
                    count_ended_key(&task_ctx, retired);
                    if !retired && let Some(suppressed) = identity_exempt_warn.admit(crate::sim_seam::mono_now_ns(), WARN_EVERY_NS) {
                        warn!(from = %peer_addr, key = %update.key, suppressed,
                            "sealed identity record signed by a key its node has revoked — refused");
                    }
                    continue;
                }
                #[cfg(feature = "tls")]
                if identity_frame == IdentityFrame::Exempt {
                    if seen.mark_and_check(seen.record_entry(&update), crate::seen::now_ms()) {
                        continue;
                    }
                    // The one exemption: a sealed identity record that proves itself. Counted, and
                    // said at most once a minute per connection, so a replay or a probe is visible.
                    task_ctx.transport_bounds.kv_identity_exempt.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    if let Some(suppressed) = identity_exempt_warn.admit(crate::sim_seam::mono_now_ns(), WARN_EVERY_NS) {
                        tracing::info!(from = %peer_addr, key = %update.key, suppressed,
                            "accepted an unsigned, self-authenticating identity or certificate record (the only unsigned frames a TLS node takes)");
                    }
                } else if tls.is_some() {
                    task_ctx.transport_bounds.kv_unsigned_refused.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    #[cfg(feature = "metrics")]
                    metrics::counter!("mycelium_kv_unsigned_frames_total", "outcome" => "refused").increment(1);
                    tracing::debug!(from = %peer_addr, sender = update.sender, "refusing an unsigned KV Data frame (a TLS node takes signed KV writes only)");
                    continue;
                }
                // The nonce was checked and inserted by the early-dedup path above.
                // Absorb the remote HLC stamp so any locally-originated update we
                // emit afterwards strictly dominates this one — preserves causal
                // happens-before across the cluster even under wall-clock skew.
                // A record that proves itself says nothing of who sent the frame, or when.
                #[cfg(feature = "tls")]
                let said_by = (identity_frame != IdentityFrame::Exempt).then_some(update.sender);
                #[cfg(not(feature = "tls"))]
                let said_by = Some(update.sender);
                if !admitted(&task_ctx, &hlc, crate::bounds::StampDoor::Data, update.timestamp, said_by) {
                    // Passed on as any other: another node's clock may say otherwise, and this one may be the slow one.
                    if let Some(sender) = said_by { stamp_alive(&task_ctx, sender); }
                    forward_data(&mut recv_buf, &update, max_ttl, n_shards, &gossip_txs, &kv_state.dropped_frames, &peer_addr);
                    continue;
                }
                if intern_keys { update.key = intern_key(update.key, intern_max_keys); }
                // Apply (running the `sys/` tripwire), then persist (persistence.rs durability
                // invariant 1). A gossip frame carries its originator's hash.
                if let Some(sender) = said_by { stamp_alive(&task_ctx, sender); }
                #[cfg(feature = "tls")]
                let record = if identity_frame == IdentityFrame::Exempt { certificate_path(&update.key) } else { None };
                // Said before the record is applied, for a frame its node signed that another connection reads meanwhile.
                #[cfg(feature = "tls")]
                let judging = record.as_ref().map(|(node, _)| (task_ctx.key_standing.judging(node.id_hash()), stored(&task_ctx, &update.key)));
                apply_inbound_then_append(wal.as_ref(), &kv_state, &update, Origin::Sender(update.sender), &node_id_str, self_hash, &sys_violations, inbound_observer.as_ref()).await;
                #[cfg(feature = "metrics")]
                metrics::counter!("gossip_messages_received_total").increment(1);
                #[cfg(feature = "tls")]
                if let (Some(of), Some((judging, held))) = (record, judging) {
                    judge_applied_record(&task_ctx, &of, &update.key, &update.value);
                    drop(judging);
                    // A second copy, from the peer's other connection or by another path: what follows it here waits for the
                    // first one's judging too.
                    if !task_ctx.trusted_keys(&of.0).contains(&of.1) {
                        judged_elsewhere(&task_ctx, of.0.id_hash()).await;
                    }
                    let new = held.as_ref() != Some(&update.value) && stored(&task_ctx, &update.key).as_ref() == Some(&update.value);
                    let forward_to = Arc::clone(&peer_list_tx.borrow());
                    if new && max_ttl > 1 && !pass_record_on(&task_ctx, &peer_writers, &forward_to, &of.0, &update, max_ttl - 1) {
                        // A peer with no connection yet, or a full queue: the shard makes the one and counts the other.
                        let shard = shard_for_key(&update.key, n_shards);
                        // signed-dispatch: allow (a certificate record proves itself, and leaves unsigned from every door)
                        let frame = crate::codec::wire_to_bytes(&WireMessage::Data(GossipUpdate { ttl: max_ttl - 1, ..update.clone() }));
                        forward_kv_frame(&gossip_txs, &kv_state.dropped_frames, shard, (frame, update.sender, ForwardHint::All), "certificate record", &peer_addr);
                    }
                    continue;
                }

                // Push-based boundary sync: if the received key is grp/{group}/{this_node},
                // update the boundary immediately rather than waiting for the GC-tick reconcile.
                if let Some(group_str) = parse_own_grp_key(&update.key, &node_id_str) {
                    // Gate on the STORE'S post-apply (LWW-resolved) value, NOT `update.is_tombstone`:
                    // apply_and_notify returns () and resolves LWW internally, so a stale reordered
                    // frame (e.g. a tombstone@50 losing to the stored live@100) is correctly rejected by
                    // the store — but trusting `update.is_tombstone` would still flip the boundary the
                    // wrong way (member↔non-member), silently mis-admitting Group signals until the next
                    // GC reconcile. Re-read the store so the boundary always matches the winning value,
                    // exactly as `reconcile_boundary_from_store` does (audit 2026-07-15 pass 4).
                    let is_member = kv_state.store.pin()
                        .get(update.key.as_ref())
                        .is_some_and(|e| e.data.is_some());
                    let mut bnd = signal_boundary.write();
                    if is_member {
                        bnd.groups.insert(Arc::from(group_str));
                    } else {
                        bnd.groups.remove(group_str);
                    }
                }

                forward_data(&mut recv_buf, &update, max_ttl, n_shards, &gossip_txs, &kv_state.dropped_frames, &peer_addr);
            }

            WireMessage::SignedData { mut update, signer, signature } => {
                task_ctx.transport_bounds.route_asks.forwarded();
                #[cfg(any(test, feature = "test-frame-filter"))]
                if crate::store::frame_filtered(&kv_state, &crate::store::FrameView::Kv { key: &update.key, sender: update.sender }) {
                    continue;
                }
                // Closure plan C5: a write originated or signed by a removed member is not applied.
                if task_ctx.removed.is_hash_removed(update.sender) || task_ctx.removed.is_hash_removed(signer) {
                    task_ctx.transport_bounds.count_removed_member_frame(crate::bounds::RemovedFrame::SignedData);
                    continue;
                }
                // #611's review, finding 1: the signature is checked against `signer`'s key, and the
                // update is applied as `update.sender`'s — so the two must be one node. Every local
                // writer signs as its own sender (`make_kv_wire_msg`); a frame that names another is a
                // member writing as someone else under its own valid signature.
                if signer != update.sender {
                    task_ctx.transport_bounds.kv_signer_mismatch.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    #[cfg(feature = "metrics")]
                    metrics::counter!("mycelium_kv_signer_mismatch_total").increment(1);
                    // Rate-limited per connection (#611's second review, N3): a peer sending these in a
                    // loop is counted on every frame and named once a minute, not logged per frame.
                    if let Some(suppressed) = signer_mismatch_warn.admit(crate::sim_seam::mono_now_ns(), WARN_EVERY_NS) {
                        warn!(
                            "SignedData from {} signed by {:#x} names sender {:#x} (key {}); a frame's signer must be its sender, dropping ({} more suppressed since the last warning)",
                            peer_addr, signer, update.sender, update.key, suppressed
                        );
                    }
                    continue;
                }
                // Dedup by nonce (no early fast-path — SignedData has a non-zero variant tag).
                let ts = crate::seen::now_ms();
                #[cfg(not(feature = "tls"))]
                if seen.mark_and_check(update.nonce, ts) {
                    continue;
                }

                // Signature verification: the signer's key must be known, or the write must be a revocation that proves itself.
                #[cfg(feature = "tls")]
                let mut by_own_proof: Option<NodeId> = None;
                #[cfg(feature = "tls")]
                {
                    #[cfg(any(test, feature = "test-support"))]
                    seen.mark_and_check(update.nonce, ts);
                    let entry = seen.signed_entry(update.nonce, signer, &signature);
                    let record = update.key.starts_with(crate::signal::kv_ns::REVOCATION).then(|| seen.record_entry(&update));
                    if let Some(held) = [Some(entry), record].into_iter().flatten().find(|e| seen.contains(*e)) {
                        seen.mark_and_check(held, ts);
                        continue;
                    }
                    // Retained key set per node (WS5): try every published key so a
                    // rotated-in signature verifies even before the old key ages out — every key the
                    // node still holds, that is: not one it has revoked (post-360 plan row Q).
                    // With them, what this node trusts for the signer (row Q): its anchored, unrevoked keys.
                    let look = || {
                        let (node, held) = task_ctx.peer_keys.pin().iter()
                            .find(|(k, _)| k.id_hash() == signer)
                            .map(|(node, held)| (node.clone(), held.clone()))
                            .or_else(|| task_ctx.key_standing.node_by_hash(signer).map(|n| (n, Vec::new())))?;
                        let trusted = task_ctx.trusted_keys(&node);
                        Some((node, held, trusted))
                    };
                    // The tagged message only: no other form of a KV signature is read.
                    let signed = crate::unenveloped::SignedKvUpdate::of(&update, &signature);
                    let signed_by = |k: &[u8; 32]| signed.is_by(k);
                    let mut found = look();
                    let mut good = found.as_ref().is_some_and(|(_, _, trusted)| trusted.iter().any(signed_by));
                    if !good {
                        // The certificate of the key may be there and not judged yet, on another connection: at most 200 ms, and this reader holds
                        // no other frame meanwhile.
                        judged_elsewhere(&task_ctx, signer).await;
                        let before = found.take();
                        found = look();
                        let new = |k: &&[u8; 32]| !before.as_ref().is_some_and(|(_, _, trusted)| trusted.contains(k));
                        good = found.as_ref().is_some_and(|(_, _, trusted)| trusted.iter().filter(new).any(signed_by));
                    }
                    if !good {
                        by_own_proof = revocation_proves_itself(&task_ctx, &update, &mut proof_allowance);
                    }
                    // Refused, and **not marked as seen**: the same write may come again by another path, when its key is trusted or from
                    // somebody who did not change it.
                    if !good && by_own_proof.is_none() {
                        if let Some((signer_node, mut held, pub_key_set)) = found {
                            if let Some(standing) = task_ctx.key_standing.get(&signer_node) {
                                held.extend(standing.anchored.iter().flatten().copied());
                            }
                            // Row Q: say so when the signature is good under a key the node has
                            // revoked — a compromised key still in use, counted for the operator.
                            // Only on this failure path; a valid frame pays nothing for it. A key held and
                            // neither trusted nor revoked is one whose certificate is not judged yet; and with no
                            // trusted key for the signer, nothing says the signature is bad: a key held from a bare
                            // identity record, which any member can write, is no answer.
                            let signed_by = held.iter()
                                .filter(|k| !pub_key_set.contains(k))
                                .find(|k| signed_by(k));
                            if signed_by.is_some_and(|k| task_ctx.is_key_revoked(&signer_node, k)) {
                                let retired = signed_by.is_some_and(|k| task_ctx.is_key_retired(&signer_node, k));
                                count_ended_key(&task_ctx, retired);
                                if !retired && let Some(suppressed) = signer_mismatch_warn.admit(crate::sim_seam::mono_now_ns(), WARN_EVERY_NS) {
                                    warn!(
                                        "SignedData from {} (signer={:#x}, key {}) is signed by a key its node has revoked, dropping ({} more suppressed since the last warning)",
                                        peer_addr, signer, update.key, suppressed
                                    );
                                }
                            } else if signed_by.is_some() || pub_key_set.is_empty() {
                                if let Some(suppressed) = unjudged_warn.admit(crate::sim_seam::mono_now_ns(), WARN_EVERY_NS) {
                                    warn!(
                                        "SignedData from {} (signer={:#x}, key {}) is signed by a key this node does not trust, dropping (identity not yet received; {} more suppressed since the last warning)",
                                        peer_addr, signer, update.key, suppressed
                                    );
                                }
                            } else {
                                warn!(
                                    "SignedData from {} (signer={:#x}) failed Ed25519 verification, dropping",
                                    peer_addr, signer
                                );
                            }
                        } else {
                            // Unknown signer → fail-closed. Accepting unverifiable frames during the bootstrap
                            // window would defeat the purpose of signed writes. The value can come back only by
                            // anti-entropy: this node's health monitor pulls on a resync window
                            // (`health_check_interval_secs × peer_eviction_intervals`; under SWIM from every
                            // forwarding member, without it from one in turn — `mycelium::agent::tasks::
                            // run_health_monitor`, #927). It arrives about a window after a pull that is answered
                            // by a member that holds it, not at once, and not as this frame: the `StateResponse`
                            // arm applies entries unverified (`Origin::Unknown`), with no signature. A reader of a
                            // security-bearing record verifies it at read under the owner-signed rule
                            // (`docs/wiki/dev/owner-signed-records.md`); this transport check does not repeat.
                            warn!(
                                "SignedData from unknown signer {:#x} via {}, dropping (identity not yet received)",
                                signer, peer_addr
                            );
                        }
                        continue;
                    }
                    // A record taken by its own proof leaves no entry for the frame's signature, which was not good and may be another frame's.
                    let before = record.is_some_and(|e| seen.mark_and_check(e, ts));
                    if (by_own_proof.is_none() && seen.mark_and_check(entry, ts)) || before {
                        continue;
                    }
                }

                // A gossip frame carries its originator's hash. But a record that proves itself says nothing of who sent the frame, or when: whoever holds
                // the record can send it.
                #[cfg(feature = "tls")]
                let proven_sender = by_own_proof.is_none();
                #[cfg(not(feature = "tls"))]
                let proven_sender = true;
                if proven_sender { stamp_alive(&task_ctx, update.sender); }
                // Absorb HLC and apply to local store, unless the stamp is too far ahead ([`admitted`]): then the frame is only passed on.
                let taken = admitted(&task_ctx, &hlc, crate::bounds::StampDoor::SignedData, update.timestamp, proven_sender.then_some(update.sender));
                if taken {
                    if intern_keys { update.key = intern_key(update.key, intern_max_keys); }
                    #[cfg(feature = "tls")]
                    let judging = by_own_proof.as_ref().map(|node| task_ctx.key_standing.judging(node.id_hash()));
                    // Apply (running the `sys/` tripwire), then persist (persistence.rs durability
                    // invariant 1).
                    apply_inbound_then_append(wal.as_ref(), &kv_state, &update, Origin::Sender(update.sender), &node_id_str, self_hash, &sys_violations, inbound_observer.as_ref()).await;
                    #[cfg(feature = "tls")]
                    if let Some(node) = &by_own_proof { judge_applied_revocation(&task_ctx, node, &update); }
                    #[cfg(feature = "tls")]
                    drop(judging);
                    #[cfg(feature = "metrics")]
                    metrics::counter!("gossip_messages_received_total").increment(1);
                }

                // Forward with TTL-1, preserving the originator's signature.
                // TTL is excluded from the signed bytes so the signature is still valid
                // after decrement. Re-encode (no zero-copy — no fixed TTL_OFFSET for SignedData).
                let fwd_ttl = update.ttl.min(max_ttl);
                if fwd_ttl > 1 {
                    let shard = shard_for_key(&update.key, n_shards);
                    let mut fwd_buf = BytesMut::with_capacity(256);
                    let fwd_msg = WireMessage::SignedData {
                        update: GossipUpdate { ttl: fwd_ttl - 1, ..update.clone() },
                        signer,
                        signature,
                    };
                    crate::codec::encode_wire(&mut fwd_buf, &fwd_msg);
                    forward_kv_frame(&gossip_txs, &kv_state.dropped_frames, shard, (fwd_buf.freeze(), update.sender, ForwardHint::All), "SignedData", &peer_addr);
                }
            }
        }
    }
    Ok(())
}


/// Hands a received signal's relay copy to its gossip shard. Forwarding is unconditional, so the shard's refusal is
/// where a relayed signal is lost before it leaves this node's reader, counted by door and by kind for a watched kind:
/// a full shard (`forward_full`), or a dead one (`forward_closed` — a shard task that exited while the node runs; #953,
/// which found this arm only logging). A shard closed because the node is stopping (`GossipTxs::is_stopping`) is not
/// counted: a clean shutdown is not a loss (#953's review). What the shard then fails to hand a peer writer is counted
/// there (`dropped_frames`, `run_gossip_shard`).
fn relay_signal(
    gossip_txs: &crate::outbound::GossipTxs, signal_handlers: &crate::signal::SignalHandlers, drops: &crate::bounds::IndividualDrops,
    shard: usize, kind: &str, item: crate::outbound::GossipItem, peer_addr: &impl std::fmt::Display,
) {
    let individual = match &item.2 { ForwardHint::Individual(peer) => Some(peer.clone()), _ => None };
    let note = || if let Some(peer) = &individual { drops.note(crate::bounds::IndividualDoor::ShardFull.of(crate::process::about_names(kind.as_bytes())), 1, peer); };
    // Channel-readiness seam (item 6 PR 3): the drop is a kernel decision, so a recorded
    // run replays it instead of needing the timing that caused it.
    match gossip_txs.try_send_counted(shard, &crate::framing::gossip_stream(shard), item) {
        crate::sim_seam::ChanVerdict::Sent => {}
        crate::sim_seam::ChanVerdict::Full => {
            note();
            signal_handlers.count_drop(kind, crate::signal::SignalDropDoor::ForwardFull);
            warn!("Gossip shard {} full, dropping signal forward from {}", shard, peer_addr);
        }
        // A shard stopped because the node is stopping is not a loss to count (#953's review): only a dead one is.
        crate::sim_seam::ChanVerdict::Closed if gossip_txs.is_stopping() => {}
        crate::sim_seam::ChanVerdict::Closed => {
            note();
            signal_handlers.count_drop(kind, crate::signal::SignalDropDoor::ForwardClosed);
            error!("Gossip shard {} dead, dropping signal forward from {}", shard, peer_addr);
        }
    }
}

/// **Does an entry with this stamp enter the store?** Not where the stamp is more than twice `max_clock_drift_ms` ahead of this node's wall clock
/// ([`Hlc::admit`](crate::hlc::Hlc::admit)): in the order of writes it would stand over every later one until that time, its owner's own among them. The one
/// question for all three doors by which another node's entry comes in.
///
/// Layer I keeps to *detection, not prevention* for the laws of the layers above it: it does not ask whose key this is or what the value means.
/// This is no such law. The order of writes is Layer I's own, it rests on clocks that agree to within a bound, and a stamp outside it says nothing about
/// what came first.
fn admitted(task_ctx: &CoreCtx, hlc: &crate::hlc::Hlc, door: crate::bounds::StampDoor, stamp: u64, from: Option<u64>) -> bool {
    let bounds = &task_ctx.transport_bounds;
    match hlc.admit(stamp) {
        None => { bounds.count_refused_stamp(door, from); false }
        Some((_, beyond)) => {
            if beyond { bounds.count_future_stamp(door); }
            // A live entry of about now. An old one says nothing about whose clock is right.
            if from.is_some() && hlc.about_now(stamp) { bounds.stamp_taken(); }
            true
        }
    }
}

/// Passes a received `Data` frame on, one hop less, in the buffer it came in.
fn forward_data(
    recv_buf: &mut BytesMut, update: &GossipUpdate, max_ttl: u8, n_shards: usize,
    gossip_txs: &crate::outbound::GossipTxs, dropped: &std::sync::atomic::AtomicU64, peer_addr: &impl std::fmt::Display,
) {
    // Clamp inbound TTL to config.default_ttl before forwarding.
    let fwd_ttl = update.ttl.min(max_ttl);
    if fwd_ttl > 1 {
        let shard = shard_for_key(&update.key, n_shards);
        // Zero-copy forward: TTL decremented in-place at TTL_OFFSET. split().freeze() is O(1).
        recv_buf[TTL_OFFSET] = fwd_ttl - 1;
        let data = recv_buf.split().freeze();
        forward_kv_frame(gossip_txs, dropped, shard, (data, update.sender, ForwardHint::All), "Data", peer_addr);
    }
}

/// Hands a received KV write's forward copy (`Data`, a previous-version `Data` re-encoded, `SignedData`) to its gossip
/// shard. A refusal — the shard full, or dead — drops the forward, counted in `dropped_frames` as a local write's
/// refusal is (`framing::dispatch_encoded_try_send`); a shard closed because the node is stopping is not counted, in
/// either (#953's review). Before #953 these three
/// arms only logged, though `dropped_frames` was documented as counting internal forwarding. The write itself is
/// applied here; a peer the forward does not reach takes it by anti-entropy.
fn forward_kv_frame(
    gossip_txs: &crate::outbound::GossipTxs, dropped_frames: &std::sync::atomic::AtomicU64,
    shard: usize, item: crate::outbound::GossipItem, what: &str, peer_addr: &impl std::fmt::Display,
) {
    // Channel-readiness seam (item 6 PR 3): the drop is a kernel decision, so a recorded
    // run replays it instead of needing the timing that caused it.
    match gossip_txs.try_send_counted(shard, &crate::framing::gossip_stream(shard), item) {
        crate::sim_seam::ChanVerdict::Sent => {}
        crate::sim_seam::ChanVerdict::Full => {
            dropped_frames.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            warn!("Gossip shard {} full, dropping {} forward from {}", shard, what, peer_addr);
        }
        crate::sim_seam::ChanVerdict::Closed if gossip_txs.is_stopping() => {}
        crate::sim_seam::ChanVerdict::Closed => {
            dropped_frames.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            error!("Gossip shard {} dead, dropping {} forward from {}", shard, what, peer_addr);
        }
    }
}

#[cfg(test)]
mod tests {
    /// **A relayed signal lost to a full gossip shard is counted, by door and by watched kind** (consensus drop
    /// counters). The shard holds one frame and nothing drains it, so the second relay is refused: `forward_full`
    /// reads 1 in the total and in the watched kind's tally, and an unwatched kind is in the total only. Seen failing
    /// first with the count removed from `relay_signal`: the total read 0.
    #[test]
    fn a_relay_refused_by_a_full_shard_is_counted_by_door_and_kind() {
        use crate::signal::{SignalDropDoor, SignalHandlers};
        let (gtx, _grx) = tokio::sync::mpsc::channel::<crate::outbound::GossipItem>(1);
        let txs = crate::outbound::GossipTxs::new(vec![gtx], crate::outbound::Unsent::default());
        let h = SignalHandlers::new(std::time::Duration::from_secs(60));
        h.watch_drops(std::sync::Arc::from("consensus.vote"));
        let item = || (bytes::Bytes::from_static(b"frame"), 0, crate::framing::ForwardHint::All);
        super::relay_signal(&txs, &h, &crate::bounds::IndividualDrops::default(), 0, "consensus.vote", item(), &"peer");
        assert_eq!(h.drops_at(SignalDropDoor::ForwardFull), 0, "the first relay fits");
        super::relay_signal(&txs, &h, &crate::bounds::IndividualDrops::default(), 0, "consensus.vote", item(), &"peer");
        let named = crate::bounds::IndividualDrops::default();
        let to = crate::framing::ForwardHint::Individual(crate::node_id::NodeId::new("127.0.0.1", 1).unwrap());
        super::relay_signal(&txs, &h, &named, 0, "app.other", (bytes::Bytes::from_static(b"frame"), 0, to), &"peer");
        assert_eq!(named.at(crate::bounds::IndividualDoor::ShardFull), 1, "an Individual frame is counted by name too");
        assert_eq!(h.drops_at(SignalDropDoor::ForwardFull), 2, "both refused relays are in the total");
        let watched = h.watched_drops();
        assert_eq!(watched.len(), 1, "only the watched kind has a tally: {watched:?}");
        assert_eq!((watched[0].kind.as_str(), watched[0].at(SignalDropDoor::ForwardFull)), ("consensus.vote", 1));
    }

    /// **A relayed signal lost to a dead gossip shard is counted, by door and by kind** (#953). The shard's receiver
    /// is gone, as a shard task that exited leaves it: the relay is refused `Closed`, and `forward_closed` reads 1 in
    /// the total and in the watched kind's tally, `forward_full` 0 — and, once the node is marked stopping, a further
    /// refusal is not counted (#953's review). Seen failing first with the arm as it was (it only logged):
    /// `forward_closed` read 0; and with the stop gate removed: left 2, right 1.
    #[test]
    fn a_relay_refused_by_a_stopped_shard_is_counted_by_door_and_kind() {
        use crate::signal::{SignalDropDoor, SignalHandlers};
        let (gtx, grx) = tokio::sync::mpsc::channel::<crate::outbound::GossipItem>(4);
        drop(grx);
        let txs = crate::outbound::GossipTxs::new(vec![gtx], crate::outbound::Unsent::default());
        let h = SignalHandlers::new(std::time::Duration::from_secs(60));
        h.watch_drops(std::sync::Arc::from("consensus.vote"));
        super::relay_signal(&txs, &h, &crate::bounds::IndividualDrops::default(), 0, "consensus.vote", (bytes::Bytes::from_static(b"frame"), 0, crate::framing::ForwardHint::All), &"peer");
        assert_eq!((h.drops_at(SignalDropDoor::ForwardClosed), h.drops_at(SignalDropDoor::ForwardFull)), (1, 0));
        let watched = h.watched_drops();
        assert_eq!((watched[0].kind.as_str(), watched[0].at(SignalDropDoor::ForwardClosed)), ("consensus.vote", 1));
        assert_eq!(txs.unsent().get(), 0, "the refused relay holds no outbound count");
        // #953's review: once the node is stopping, a closed shard is the stop's doing, not a loss.
        txs.mark_stopping();
        super::relay_signal(&txs, &h, &crate::bounds::IndividualDrops::default(), 0, "consensus.vote", (bytes::Bytes::from_static(b"frame"), 0, crate::framing::ForwardHint::All), &"peer");
        assert_eq!(h.drops_at(SignalDropDoor::ForwardClosed), 1, "a stopping node's closed shard is not counted");
    }

    /// **A KV write's forward refused by its gossip shard is counted in `dropped_frames`** (#953), full or stopped —
    /// the helper every forwarding arm (`Data`, previous-version `Data`, `SignedData`) calls. Seen failing first with
    /// the arms as they were (they only logged): `dropped_frames` read 0; and with the stop gate removed: left 3, right 2.
    #[test]
    fn a_kv_forward_refused_by_its_shard_is_counted_in_dropped_frames() {
        use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
        let item = || (bytes::Bytes::from_static(b"frame"), 0, crate::framing::ForwardHint::All);
        let dropped = AtomicU64::new(0);
        let (gtx, _grx) = tokio::sync::mpsc::channel::<crate::outbound::GossipItem>(1);
        let txs = crate::outbound::GossipTxs::new(vec![gtx], crate::outbound::Unsent::default());
        super::forward_kv_frame(&txs, &dropped, 0, item(), "Data", &"peer");
        assert_eq!(dropped.load(Relaxed), 0, "the first forward fits");
        super::forward_kv_frame(&txs, &dropped, 0, item(), "Data", &"peer");
        assert_eq!(dropped.load(Relaxed), 1, "a full shard's refusal is counted");
        let (gtx, grx) = tokio::sync::mpsc::channel::<crate::outbound::GossipItem>(1);
        drop(grx);
        let stopped = crate::outbound::GossipTxs::new(vec![gtx], crate::outbound::Unsent::default());
        super::forward_kv_frame(&stopped, &dropped, 0, item(), "SignedData", &"peer");
        assert_eq!(dropped.load(Relaxed), 2, "a dead shard's refusal is counted");
        stopped.mark_stopping();
        super::forward_kv_frame(&stopped, &dropped, 0, item(), "Data", &"peer");
        assert_eq!(dropped.load(Relaxed), 2, "a stopping node's closed shard is not counted");
    }

    /// **The apply-to-append window closes when the record is on the WAL channel, not at its fsync**
    /// (external review 2026-10-31, F3; R8's review round 1). A replica-sync `sync()` sent after the record
    /// is queued is ordered behind it on the same channel, so holding the count until the ack only made a
    /// node with a slow disk answer `Failed`. Since §9 O11's PR 2 the inbound append under `flush` does not
    /// wait for the ack at all: a writer that takes the record and never answers stands in for a slow fsync,
    /// and the count is back to zero, the record carries no ack to wait on, and the append has returned.
    #[tokio::test]
    async fn the_inbound_window_closes_at_enqueue_not_at_the_flush_ack() {
        use crate::persistence::{WalHandle, WalMsg};
        let (tx, mut rx) = tokio::sync::mpsc::channel::<WalMsg>(4);
        let wal = std::sync::Arc::new(WalHandle::from_parts(tx, crate::config::SyncMode::Flush));
        let kv = crate::store::KvState::new(0);
        let hlc = crate::hlc::Hlc::with_max_drift(0);
        let node = crate::NodeId::new("127.0.0.1", 7001).unwrap();
        let upd = crate::framing::make_gossip_update(&node, 4, std::sync::Arc::from("k"), bytes::Bytes::from_static(b"v"), false, &hlc);
        let counter = std::sync::atomic::AtomicU64::new(0);

        let w = std::sync::Arc::clone(&wal);
        let task = tokio::spawn(async move {
            super::apply_inbound_then_append(Some(&w), &kv, &upd, super::Origin::Unknown, "self", 0, &counter, None).await;
        });
        // The writer has the record and answers nothing, as a slow fsync would.
        match rx.recv().await.expect("the record reached the writer") {
            WalMsg::Append { ack, .. } => assert!(ack.is_none(), "under flush the inbound append no longer waits for an ack (§9 O11, PR 2)"),
            _ => panic!("expected the inbound append"),
        }
        tokio::time::timeout(std::time::Duration::from_secs(10), task).await
            .expect("the append returned without the writer's answer").unwrap();
        assert_eq!(wal.inbound_in_flight(), 0, "the window closes once the record is queued, not when the fsync answers");
        assert_eq!(wal.dropped_appends(), 0, "a queued record is not a dropped one");
    }

    // ── §9 O11, PR 2: the reader under `flush` queues, and does not wait for each record's sync ──────────

    /// A WAL writer under `flush` with the test faults, over a fresh directory; its channel holds
    /// `(4 · 256).max(1024)` = 1 024 messages.
    fn flush_writer(tag: &str) -> (std::path::PathBuf, Arc<crate::store::KvState>, Arc<crate::persistence::WalHandle>, Arc<crate::persistence::WalFaults>) {
        static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!("myc-o11-2-{tag}-{}-{}", std::process::id(), N.fetch_add(1, std::sync::atomic::Ordering::Relaxed)));
        std::fs::create_dir_all(&dir).unwrap();
        let kv = crate::store::KvState::new(0);
        let faults = Arc::new(crate::persistence::WalFaults::default());
        let wal = Arc::new(crate::persistence::spawn_wal_writer_with_faults(
            dir.clone(), crate::config::SyncMode::Flush, 256, Arc::clone(&kv),
            crate::NodeId::new("127.0.0.1", 7002).unwrap(), Arc::new(crate::hlc::Hlc::new()), Arc::clone(&faults),
        ));
        (dir, kv, wal, faults)
    }

    /// Hold the writer at its next sync with one record of its own (`o11/held`), and return once it is
    /// there: everything queued afterwards waits behind that sync.
    async fn hold_at_sync(wal: &Arc<crate::persistence::WalHandle>, faults: &crate::persistence::WalFaults) -> tokio::task::JoinHandle<std::io::Result<()>> {
        use std::sync::atomic::Ordering::SeqCst;
        faults.hold_sync.store(true, SeqCst);
        let w = Arc::clone(wal);
        let held = tokio::spawn(async move {
            w.append_sync(crate::framing::SyncEntry { key: Arc::from("o11/held"), value: Bytes::from_static(b"h"), timestamp: 1, is_tombstone: false }).await
        });
        tokio::time::timeout(std::time::Duration::from_secs(10), faults.reached.notified()).await.expect("the writer reached its sync");
        held
    }

    /// The reader's step for each of `n` inbound records `{prefix}{i}` — what the `Data`, `SignedData`
    /// and anti-entropy arms each call — run one after another, as one connection's reader runs them.
    fn read_records(wal: &Arc<crate::persistence::WalHandle>, kv: &Arc<crate::store::KvState>, prefix: &'static str, n: usize) -> tokio::task::JoinHandle<()> {
        let (w, kv) = (Arc::clone(wal), Arc::clone(kv));
        tokio::spawn(async move {
            let counter = std::sync::atomic::AtomicU64::new(0);
            for i in 0..n {
                let upd = GossipUpdate {
                    sender: 0x5EED, key: Arc::from(format!("{prefix}{i}")), value: Bytes::from_static(b"v"),
                    timestamp: 1_000 + i as u64, nonce: 1 + i as u64, ttl: 3, is_tombstone: false,
                };
                super::apply_inbound_then_append(Some(&w), &kv, &upd, Origin::Sender(0x5EED), "self", 0, &counter, None).await;
            }
        })
    }

    fn held_keys(kv: &crate::store::KvState, prefix: &str) -> usize {
        kv.store.pin().keys().filter(|k| k.starts_with(prefix)).count()
    }

    /// **Under `flush`, every inbound record the reader applied is on disk after its batch's sync — and
    /// the reader's records share that sync** (§9 O11, PR 2). With the writer held at a sync, one
    /// connection's reader takes 200 records: all 200 are applied and queued **while the sync is still
    /// held** (the reader did not wait for any of them); released, the writer commits them as one batch
    /// under one sync, and a replay of the directory holds every one. Counted, not timed: two syncs.
    ///
    /// Seen failing first, with main's reader (dc3f3af0) planted back: it applied one record and waited
    /// for that record's sync — *"the reader waited for a sync: 1 of 200 applied while the writer was
    /// held"*.
    #[tokio::test]
    async fn under_flush_every_record_the_reader_applied_is_on_disk_after_its_batchs_sync() {
        use std::sync::atomic::Ordering::SeqCst;
        const N: usize = 200;
        let (dir, kv, wal, faults) = flush_writer("on-disk");
        let (log_tx, mut log) = tokio::sync::mpsc::unbounded_channel();
        assert!(faults.batches.set(log_tx).is_ok());
        let held = hold_at_sync(&wal, &faults).await;

        let reader = read_records(&wal, &kv, "o11/in/", N);
        let finished = tokio::time::timeout(std::time::Duration::from_secs(10), reader).await;
        assert!(finished.is_ok(), "the reader waited for a sync: {} of {N} applied while the writer was held", held_keys(&kv, "o11/in/"));
        assert_eq!(held_keys(&kv, "o11/in/"), N, "every record applied");
        assert_eq!(faults.syncs.load(SeqCst), 1, "only the held sync has run");
        assert_eq!(wal.inbound_in_flight(), 0, "every applied record is on the writer's channel");

        faults.hold_sync.store(false, SeqCst);
        faults.release.notify_one();
        held.await.unwrap().expect("the held record is synced");
        let mut committed = Vec::new();
        while committed.iter().map(|b: &crate::persistence::BatchSeen| b.appends).sum::<usize>() < N + 1 {
            let b = tokio::time::timeout(std::time::Duration::from_secs(10), log.recv()).await.expect("the reader's records are committed").unwrap();
            committed.push(b);
        }
        assert!(committed.iter().all(|b| b.synced), "under flush every batch holding an append is synced: {committed:?}");
        assert_eq!(committed.len(), 2, "the held record, then the reader's 200 as one batch: {committed:?}");
        assert_eq!(faults.syncs.load(SeqCst), 2, "201 records, two syncs");
        assert_eq!(wal.dropped_appends(), 0);

        let mut on_disk = std::collections::HashSet::new();
        crate::persistence::replay(&dir, None, |e| { on_disk.insert(e.key.to_string()); }).await.unwrap();
        for i in 0..N {
            assert!(on_disk.contains(&format!("o11/in/{i}")), "o11/in/{i} was applied and is not on disk");
        }
        drop(wal);
        std::fs::remove_dir_all(&dir).ok();
    }

    /// Wait until the reader stops: what it has applied no longer moves across many turns of this one-thread
    /// runtime, its window open (`inbound_in_flight` 1: a record applied and not yet queued). No sleep — the
    /// reader runs only when this task yields, so a reader that can go on does within those turns.
    async fn until_the_reader_stops(kv: &crate::store::KvState, wal: &crate::persistence::WalHandle, reader: &tokio::task::JoinHandle<()>, prefix: &str) -> bool {
        for _ in 0..10_000 {
            let before = held_keys(kv, prefix);
            for _ in 0..200 { tokio::task::yield_now().await; }
            if reader.is_finished() { return false; }
            if held_keys(kv, prefix) == before && before > 0 && wal.inbound_in_flight() == 1 { return true; }
        }
        false
    }

    /// **Backpressure is kept, within a bounded lead that leaves the node room for its own writes** (§9 O11,
    /// PR 2, and round 1 of its review). The reader no longer waits for a record's sync, but every reader
    /// shares one inbound lead — half the writer's channel, 512 of its 1 024 here — and a record holds its
    /// unit until its batch has synced. With the writer held at a sync, one reader takes exactly the lead and
    /// the one record it has applied and cannot yet queue (its window open), and no more; a local
    /// fire-and-forget append (`append_try`, what `kv_set`, the mailbox, consensus's ballots and many others
    /// use) still finds room and is not dropped. Released, the batch syncs, the lead comes back, the reader
    /// goes on, and every record reaches the disk with none counted dropped.
    ///
    /// Seen failing first, with the lead planted out (the reader's send unbounded, as at #948's first head):
    /// the reader filled the channel, 1 025 applied, and the local append was dropped (*"dropped_appends 1"*).
    /// Before that, with main's reader (dc3f3af0) planted back: held one record in, at its ack. And against
    /// a plant that queues without blocking (`append_queued` under `flush` as `append_try`): all 1 300 ran
    /// through and 276 were dropped.
    #[tokio::test]
    async fn under_flush_a_writer_held_at_its_sync_holds_the_reader_at_its_bounded_lead_and_leaves_room_for_local_appends() {
        use std::sync::atomic::Ordering::SeqCst;
        const N: usize = 1_300;
        const LEAD: usize = 512;
        let (dir, kv, wal, faults) = flush_writer("lead");
        assert_eq!(wal.inbound_lead_cap(), LEAD, "half the writer's channel");
        let held = hold_at_sync(&wal, &faults).await;

        let reader = read_records(&wal, &kv, "o11/bp/", N);
        let stopped = until_the_reader_stops(&kv, &wal, &reader, "o11/bp/").await;
        let applied = held_keys(&kv, "o11/bp/");
        assert!(stopped, "the reader was not held: {applied} of {N} applied, inbound_in_flight {}, finished {}, dropped {}", wal.inbound_in_flight(), reader.is_finished(), wal.dropped_appends());
        // The reviewer's probe: a local write while the readers are held.
        wal.append_try(crate::framing::SyncEntry { key: Arc::from("o11/local"), value: Bytes::from_static(b"l"), timestamp: 1, is_tombstone: false });
        assert_eq!(wal.dropped_appends(), 0, "a local append was dropped behind the readers' un-synced records: {applied} applied, dropped_appends {}", wal.dropped_appends());
        assert_eq!(applied, LEAD + 1, "the lead's 512 and the one waiting for a unit of it, and no more");
        assert!(wal.inbound_lead_waits() >= 1, "the reader's wait at the lead is counted");
        assert!(!reader.is_finished(), "the reader is held while the writer is");
        assert_eq!(faults.syncs.load(SeqCst), 1, "only the held sync has run");

        faults.hold_sync.store(false, SeqCst);
        faults.release.notify_one();
        held.await.unwrap().expect("the held record is synced");
        tokio::time::timeout(std::time::Duration::from_secs(60), reader).await.expect("synced, the lead comes back and the reader goes on").unwrap();
        assert_eq!(held_keys(&kv, "o11/bp/"), N);
        wal.sync().await.expect("everything queued is synced");
        assert_eq!(wal.dropped_appends(), 0, "the lead held the reader; nothing was dropped");
        assert_eq!(wal.inbound_lead_cap(), LEAD);
        let mut on_disk = std::collections::HashSet::new();
        crate::persistence::replay(&dir, None, |e| { on_disk.insert(e.key.to_string()); }).await.unwrap();
        assert_eq!((0..N).filter(|i| on_disk.contains(&format!("o11/bp/{i}"))).count(), N, "every record reached the disk");
        drop(wal);
        std::fs::remove_dir_all(&dir).ok();
    }

    /// **The lead comes back when a batch syncs, and only then** (§9 O11, PR 2's review, round 1). Held at its
    /// lead behind a writer held at a sync, the reader stays held; the writer released, the reader's queued
    /// records sync and the reader takes the rest — observed by structure (the reader finishes, every record
    /// applied, nothing dropped), not by time. And a writer
    /// that has gone gives the lead back too: its queued records' units are dropped with its channel, so a
    /// reader waiting at the lead is answered (the writer gone), not left waiting.
    #[tokio::test]
    async fn the_inbound_lead_is_given_back_after_the_sync_and_when_the_writer_is_gone() {
        use crate::persistence::{WalHandle, WalMsg};
        use std::sync::atomic::Ordering::SeqCst;
        let (dir, kv, wal, faults) = flush_writer("lead-back");
        let held = hold_at_sync(&wal, &faults).await;
        let reader = read_records(&wal, &kv, "o11/lb/", 600);
        assert!(until_the_reader_stops(&kv, &wal, &reader, "o11/lb/").await, "held at the lead");
        faults.hold_sync.store(false, SeqCst);
        faults.release.notify_one();
        held.await.unwrap().expect("the held record is synced");
        tokio::time::timeout(std::time::Duration::from_secs(60), reader).await.expect("the reader goes on").unwrap();
        wal.sync().await.expect("synced");
        assert_eq!(held_keys(&kv, "o11/lb/"), 600);
        assert_eq!(wal.dropped_appends(), 0);
        drop(wal);
        std::fs::remove_dir_all(&dir).ok();

        // A writer that takes the records and then goes: the reader waiting at the lead is answered.
        let (tx, mut rx) = tokio::sync::mpsc::channel::<WalMsg>(4); // a lead of 2
        let gone = Arc::new(WalHandle::from_parts(tx, crate::config::SyncMode::Flush));
        let kv = crate::store::KvState::new(0);
        let reader = read_records(&gone, &kv, "o11/lg/", 5);
        assert!(until_the_reader_stops(&kv, &gone, &reader, "o11/lg/").await, "held at a lead of 2");
        assert_eq!(held_keys(&kv, "o11/lg/"), 3);
        while rx.try_recv().is_ok() {} // taken, never synced: each unit is dropped with its message
        drop(rx);
        tokio::time::timeout(std::time::Duration::from_secs(10), reader).await.expect("a gone writer does not leave the reader waiting").unwrap();
    }

    /// **The lead is given back when a batch's sync fails and when a poisoned writer refuses the batch** (§9
    /// O11, PR 2's review, round 2). A unit kept past either would shrink the lead for good, and in time hold
    /// every reader. First a failed sync (`WalFaults::fail_sync`): the reader's records are members of a
    /// failed batch; then a writer poisoned (`poison_for_test`, which no repairing snapshot follows, since the
    /// refused batch wrote nothing): its records are refused. After each, once a `sync` behind the records
    /// has been answered, no unit of the lead is in use. Counted, not timed.
    ///
    /// Seen failing first with each unit kept past `commit_batch` (`std::mem::forget` of the member's lead, on
    /// the failed path and on the refused path, one plant each).
    #[tokio::test]
    async fn the_inbound_lead_is_given_back_after_a_failed_sync_and_a_poisoned_refusal() {
        use std::sync::atomic::Ordering::SeqCst;
        let (dir, kv, wal, faults) = flush_writer("lead-failed");
        faults.fail_sync.store(true, SeqCst);
        let reader = read_records(&wal, &kv, "o11/lf/", 50);
        tokio::time::timeout(std::time::Duration::from_secs(10), reader).await.expect("the reader is not held").unwrap();
        let _ = wal.sync().await; // answered behind every record the reader queued
        assert!(wal.dropped_appends() > 0, "the failed sync failed the reader's records");
        assert_eq!(wal.inbound_lead_in_use(), 0, "a failed batch kept {} units of the lead", wal.inbound_lead_in_use());

        wal.poison_for_test("o11 round 2").await.expect("poisoned");
        let before = wal.dropped_appends();
        let reader = read_records(&wal, &kv, "o11/lp/", 50);
        tokio::time::timeout(std::time::Duration::from_secs(10), reader).await.expect("the reader is not held").unwrap();
        assert!(wal.sync().await.is_err(), "the writer is still poisoned");
        assert_eq!(wal.dropped_appends() - before, 50, "every record refused");
        assert_eq!(wal.inbound_lead_in_use(), 0, "a refused batch kept {} units of the lead", wal.inbound_lead_in_use());
        drop(wal);
        std::fs::remove_dir_all(&dir).ok();
    }

    use super::{counts_as_foreign_write, names_self_owned_sys_key, Origin};
    use crate::framing::GossipUpdate;
    use crate::receipt::LocalApplication::{self, AlreadyCurrent, Applied, Superseded};
    use bytes::Bytes;
    use std::sync::Arc;

    /// Whether `key` names a self-owned `sys/` key of `self_node` — 1 or 0, for the prefix tests.
    fn flagged(key: &str, self_node: &str) -> u64 {
        u64::from(names_self_owned_sys_key(key, self_node))
    }

    const ME: u64 = 0xAAAA;
    const PEER: u64 = 0xBBBB;

    fn upd(value: &'static [u8], ts: u64) -> GossipUpdate {
        GossipUpdate {
            nonce: 1, sender: 0, ttl: 1, is_tombstone: false, timestamp: ts,
            key: Arc::from("sys/consensus-accepted/me/slot"), value: Bytes::from_static(value),
        }
    }

    fn counts(origin: Origin, prior: Option<Option<&'static [u8]>>, value: &'static [u8], outcome: LocalApplication) -> bool {
        let prior = prior.map(|p| p.map(Bytes::from_static));
        counts_as_foreign_write(origin, ME, prior.as_ref(), &upd(value, 9), outcome)
    }

    /// The adversarial review of #591, finding 1: anti-entropy re-delivering this node's own
    /// record is a repair, never a violation — whether this node holds the same bytes, a newer
    /// value, or (a restart without persistence) nothing at all.
    #[test]
    fn anti_entropy_repair_of_my_own_record_is_not_counted() {
        assert!(!counts(Origin::Unknown, Some(Some(b"mine")), b"mine", AlreadyCurrent), "byte-identical");
        assert!(!counts(Origin::Unknown, Some(Some(b"newer")), b"older", Superseded), "older than mine");
        assert!(!counts(Origin::Unknown, None, b"mine", Applied), "I hold nothing: my own record coming back");
    }

    /// …and a gossip frame this node originated, echoed back by a relay, is not counted either.
    #[test]
    fn my_own_frame_echoed_back_is_not_counted() {
        assert!(!counts(Origin::Sender(ME), None, b"mine", Applied));
        assert!(!counts(Origin::Sender(ME), Some(Some(b"old")), b"mine", Applied));
    }

    /// The positive cases: a peer's write that changed what I hold, by frame or by anti-entropy.
    #[test]
    fn a_peers_write_that_changed_my_record_is_counted() {
        assert!(counts(Origin::Sender(PEER), None, b"forged", Applied), "a peer's frame, new key");
        assert!(counts(Origin::Sender(PEER), Some(Some(b"mine")), b"forged", Applied), "a peer's frame, overwrite");
        assert!(counts(Origin::Unknown, Some(Some(b"mine")), b"forged", Applied), "anti-entropy replaced mine");
        assert!(counts(Origin::Unknown, Some(None), b"forged", Applied), "anti-entropy revived my tombstone");
        // A peer's write that LWW discarded changed nothing.
        assert!(!counts(Origin::Sender(PEER), Some(Some(b"mine")), b"forged", Superseded));
    }

    #[test]
    fn flags_remote_write_to_each_self_owned_prefix() {
        let me = "127.0.0.1:8080";
        assert_eq!(flagged("sys/identity/127.0.0.1:8080", me), 1);
        assert_eq!(flagged("sys/load/127.0.0.1:8080/cpu", me), 1);
        assert_eq!(flagged("sys/role/127.0.0.1:8080", me), 1);
        assert_eq!(flagged("sys/tuple/127.0.0.1:8080/orders/depth", me), 1);
        // The acceptor's durable record and the two identity records are self-owned too: a peer
        // writing ours is forging our promise/acceptance or our identity (2026-10-10).
        assert_eq!(flagged("sys/consensus-accepted/127.0.0.1:8080/slot-1", me), 1);
        assert_eq!(flagged("sys/consensus-accepted/127.0.0.1:8080/leader/g", me), 1); // a slot with a `/`
        assert_eq!(flagged("sys/identity-signed/127.0.0.1:8080", me), 1);
        assert_eq!(flagged("sys/identity-proof/127.0.0.1:8080", me), 1);
        assert_eq!(flagged("sys/caller-context/127.0.0.1:8080", me), 1);
        assert_eq!(flagged("sys/caller-context/10.0.0.5:9000", me), 0);
    }

    #[test]
    fn the_acceptor_and_identity_records_of_another_node_are_not_ours() {
        let me = "127.0.0.1:8080";
        assert_eq!(flagged("sys/consensus-accepted/10.0.0.5:9000/slot-1", me), 0);
        assert_eq!(flagged("sys/identity-signed/10.0.0.5:9000", me), 0);
        assert_eq!(flagged("sys/identity-proof/10.0.0.5:9000", me), 0);
        // Segment-exact under the new prefixes as well.
        assert_eq!(flagged("sys/consensus-accepted/127.0.0.1:80800/slot-1", me), 0);
    }

    #[test]
    fn ignores_other_nodes_and_unowned_namespaces() {
        let me = "127.0.0.1:8080";
        // Same prefix, a *different* node id → legitimate, not flagged.
        assert_eq!(flagged("sys/load/10.0.0.5:9000/cpu", me), 0);
        // sys/quorum is excluded — peers legitimately attest about us.
        assert_eq!(flagged("sys/quorum/work.done/127.0.0.1:8080", me), 0);
        // Non-sys keys are never flagged.
        assert_eq!(flagged("cap/orders/127.0.0.1:8080", me), 0);
        assert_eq!(flagged("grp/team/127.0.0.1:8080", me), 0);
        // A node id that only *prefixes* ours must not match (segment-exact).
        assert_eq!(flagged("sys/load/127.0.0.1:80800/cpu", me), 0);
    }
}
