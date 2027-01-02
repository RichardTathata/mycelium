//! Transport resource bounds (row B, post-360 hardening, 2026-10-10): the counters that make each
//! bound legible, and the per-peer anti-entropy reply slot.
//!
//! **Why a slot and not a cooldown.** A `StateRequest` is answered with a dump of every divergent
//! entry — up to the whole store — handed to the requester's writer channel. The per-connection
//! cooldown limits how often one *connection* is answered, and a reconnect resets it; a peer that
//! accepts and never reads parks its writer, so the dumps queued for it piled up, one whole-store
//! copy per reconnect. A [`ReplySlot`] is held by every frame of one reply (through
//! [`bytes::Bytes::from_owner`]) and released when the last of them has been written or dropped, so
//! a peer has **at most one** reply in flight — queued, being written, or waiting on the writer —
//! and a request that arrives while it is answered is skipped and counted. The writer's own write
//! progress bound (`peer_write_stall_timeout_ms`) is what guarantees a held
//! slot is released.

use crate::node_id::NodeId;
use bytes::Bytes;
use std::sync::{
    atomic::{AtomicBool, AtomicU64, Ordering},
    Arc,
};

/// Counters for the transport bounds, plus the per-peer anti-entropy reply slots. One per node,
/// on [`CoreCtx::transport_bounds`](crate::CoreCtx::transport_bounds).
#[derive(Default)]
pub struct TransportBounds {
    /// Inbound gossip connections this node closed because a bound elapsed: the TLS handshake or
    /// the first frame's first byte did not arrive within `handshake_timeout_ms`, or an established connection
    /// was silent for `inbound_idle_timeout_secs`. See `SystemStats::inbound_connections_timed_out`.
    pub inbound_timed_out: AtomicU64,
    /// Gateway connections (`http_port`) closed because the TLS handshake or the request's preface missed
    /// `handshake_timeout_ms` (external review 2026-10-31, R5). See `SystemStats::gateway_connections_timed_out`.
    pub gateway_timed_out: AtomicU64,
    /// Times the gateway's accept loop found every `gateway_max_connections` permit held and stopped accepting
    /// until one returned. See `SystemStats::gateway_connection_cap_waits`.
    pub gateway_cap_waits: AtomicU64,
    /// Gateway connections open now, each holding a `gateway_max_connections` permit.
    /// See `SystemStats::gateway_connections_open`.
    pub gateway_open: AtomicU64,
    /// Inbound gossip connections closed because a frame **in progress** stalled: no byte for
    /// `peer_read_stall_timeout_ms`, or below `peer_min_rate_bytes_per_sec` (#602's review, finding 1) —
    /// counted apart from `inbound_timed_out`, which is silence between frames.
    pub inbound_frames_stalled: AtomicU64,
    /// Times an inbound connection was not read for a while because too many nonces were held ([`seen`](crate::seen)).
    pub seen_set_waits: AtomicU64,
    /// Outbound writer connections failed because the peer accepted no byte for
    /// `peer_write_stall_timeout_ms` (#602's re-review, finding 9). See `SystemStats::outbound_stalls`.
    pub outbound_stalls: Arc<AtomicU64>,
    /// Frames a peer data writer had taken into a batch whose write failed (an I/O error, the write stall) or was
    /// interrupted by an eviction or shutdown (#867's enumeration, rows 4 and 7). Some of the batch may have reached
    /// the peer, so its fate is **unknown**: neither delivered nor dropped, and not in `dropped_frames`.
    /// `GET /stats` `frames_fate_unknown`, `SystemStats::frames_fate_unknown`.
    pub frames_fate_unknown: Arc<AtomicU64>,
    /// Frames that never left a peer data writer because it stopped — evicted, shut down, or idled out as a frame
    /// was accepted (#867's enumeration, rows 7, 8 and 9): its queue, and a frame it held before any write. Also in
    /// `dropped_frames`, of which this is the eviction door. `GET /stats` `frames_dropped_on_evict`.
    pub frames_dropped_on_evict: Arc<AtomicU64>,
    /// Copies of `Individual` frames this node dropped, by door ([`IndividualDoor`]), and the connections its peers closed.
    /// `GET /stats` `individual_frames_dropped` and `connections_closed_by_peer`.
    pub individual_drops: Arc<IndividualDrops>,
    /// Outbound dials (a peer data writer's or a control lane's) refused because the socket connected to itself — a
    /// TCP simultaneous open with its own ephemeral port, on a dial to a closed port on this host (#895). The socket is
    /// dropped at once, releasing the port a down peer must bind to come back; the dial fails as a connect failure.
    /// `GET /stats` `outbound_self_connects_refused`, `SystemStats::outbound_self_connects_refused`.
    pub outbound_self_connects_refused: Arc<AtomicU64>,
    /// `StateRequest`s this node did not answer because a reply to the same peer was still in
    /// flight. See `SystemStats::anti_entropy_replies_skipped`.
    pub anti_entropy_replies_skipped: AtomicU64,
    /// Peers with an anti-entropy reply in flight. Bounded by the peer table: an entry is only
    /// claimed for a sender the connection handler has already found in `peers`, and is removed when
    /// the reply's last frame is gone.
    replying_to: Arc<papaya::HashMap<NodeId, ()>>,
    /// The links this node opens to call peers outside its forwarding set. Set once, as the node is built.
    pub calls: std::sync::OnceLock<crate::outbound::Calls>,
    /// The inbound connections open now, and the calls' connections closed to make room for a member's.
    pub inbound_links: Arc<InboundLinks>,
    /// The routes this node asks for when nobody forwards to it, and those it keeps for peers that asked.
    pub route_asks: Arc<crate::route_ask::RouteAsks>,
    /// Inbound connections refused because their source address was at `max_connections_per_source`
    /// (the final review of #602, item 8). See `SystemStats::inbound_per_source_refused`.
    pub per_source_refused: AtomicU64,
    /// Inbound connections per source address — kept only when `max_connections_per_source` is set.
    per_source: Arc<papaya::HashMap<std::net::IpAddr, Arc<AtomicU64>>>,
    /// Unsigned KV `Data` frames this TLS node refused — every one but a self-authenticating identity
    /// or certificate record.
    /// `GET /stats` `kv_unsigned_frames_refused`.
    pub kv_unsigned_refused: AtomicU64,
    /// `SignedData` frames dropped because their `signer` is not the update's `sender` (#611's review,
    /// finding 1). `GET /stats` `kv_signer_mismatch`.
    pub kv_signer_mismatch: AtomicU64,
    /// Unsigned frames this TLS node accepted under the identity exemption: a sealed identity record
    /// that authenticates itself (#611's second review). Every node's start publishes one, so a steady
    /// trickle is normal; a burst is someone replaying or probing. `GET /stats` `kv_identity_exempt_frames`.
    pub kv_identity_exempt: AtomicU64,
    /// Unsigned sealed identity records refused because their history lacks a key this node already
    /// holds or has stored for that node — a superseded record replayed (#611's third review, N4).
    /// `GET /stats` `kv_identity_stale_refused`.
    pub kv_identity_stale_refused: AtomicU64,
    /// `SignedData` frames and unsigned sealed identity records refused because the key that signed
    /// them is one their node has revoked (post-360 plan row Q) — a compromised key still in use, or a
    /// record signed before the revocation replayed. `GET /stats` `kv_revoked_key_refused`.
    pub kv_revoked_key_refused: AtomicU64,
    /// Certificate records that calls brought and that were checked: at most as many as [`ProofAllowance`] gives one connection.
    pub call_records_checked: AtomicU64,
    /// The same, under a key its node **retired** when it replaced it and never called stolen: the last frames before a
    /// rotation can arrive after the record that ends their key, and their content comes with the next state pull.
    /// `GET /stats` `kv_retired_key_refused`.
    pub kv_retired_key_refused: AtomicU64,
    /// Inbound KV entries whose stamp was **beyond this node's drift bound** (`max_clock_drift_ms`),
    /// one counter per door ([`StampDoor`]): what the clock's clamp caught. Those beyond twice the bound are among them, and were not applied
    /// ([`kv_stamps_refused`](Self::kv_stamps_refused)). Always zero when the bound is 0.
    /// Entries, not keys or peers: an entry that loses last-writer-wins is counted too.
    /// `GET /stats` `kv_future_stamps` (and `kv_future_stamps_by_door`), `SystemStats::kv_future_stamps`.
    kv_future_stamps: [AtomicU64; 3],
    /// Those of them that were not applied, because their stamp is more than twice the bound ahead (`Hlc::admit`). Forwarded all the same.
    /// `GET /stats` `kv_stamps_refused` and `kv_stamps_refused_by_door`.
    kv_stamps_refused: [AtomicU64; 3],
    /// Entries of this node's own files that were dated again at its start: written while its clock ran ahead. `GET /stats` `kv_dated_again`.
    pub kv_dated_again: AtomicU64,
    /// The sender of the last live entry refused for its stamp, `0` once one was taken; and whether two senders were refused with none taken
    /// between them: then it is this node's clock that is behind. `GET /stats` `clock_behind_fleet`.
    refused_sender: AtomicU64,
    clock_behind: AtomicBool,
    /// Frames the gossip read loop (`connection.rs`, `handle_connection`) refused because their origin is a
    /// **removed member** (closure plan C5), one counter per frame ([`RemovedFrame`]). **Detection, not
    /// prevention**: the refusal is C5's and is unchanged; this makes a removed member that does not know it was
    /// removed, and keeps sending, visible. Frames, not members: a removed member's every frame counts, and a
    /// member can raise the figure at will by naming a removed member as a frame's origin (it is not
    /// authenticated on an unsigned frame). A frame dropped earlier — rate limit, `Data` fast-path dedup,
    /// decode — is not counted. The UDP side counts apart (`SwimState::removed_refused`), and a TLS handshake refused
    /// for a removed member's certificate is counted at the connection (`KeyStanding::handshakes_refused_at`,
    /// [`HandshakeRefusal::Removed`]).
    /// `GET /stats` `removed_member_frames_refused` (and `removed_member_frames_refused_by_frame`),
    /// `SystemStats::removed_member_frames_refused`.
    removed_member_frames_refused: [AtomicU64; 5],
    /// Inbound mesh TLS sessions this node closed because the peer **its certificate names** — the key the handshake
    /// authenticated, never a frame's origin — was removed while the session was open (C5's follow-up to #936,
    /// review round 1). Re-judged on the session's next frame after the removed set grows, as a change of roots is;
    /// that frame is not processed. A session without TLS has no authenticated peer and is never closed so.
    /// `GET /stats` `sessions_closed_by_removal`, `SystemStats::sessions_closed_by_removal`.
    sessions_closed_by_removal: AtomicU64,
    /// Received signals whose hop budget (`ttl`) exceeded this node's own `default_ttl`, relayed with the budget
    /// clamped to it (#960) — as a received KV write's has always been. **Detection, not prevention**: the clamp
    /// is what limits the relay; this makes a peer asking for more reach visible. In a fleet that shares one
    /// `default_ttl` no originator sends more, so a non-zero count names a peer configured with a larger one (a
    /// mixed fleet, `deprecations.md` §212) or a frame built by hand. Signals, not peers; counted before the
    /// relay, whether or not the clamped budget leaves a hop; never a frame addressed to this node, which ends here.
    /// `GET /stats` `signal_ttl_clamped`, metric `gossip_signal_ttl_clamped_total`.
    signal_ttl_clamped: AtomicU64,
    /// Peers of another wire version, refused at the first byte that names it, one counter per door ([`WireDoor`]): a
    /// connection closed at a frame, a failure-detector datagram dropped. Nothing of either is decoded. A 2.x node keeps
    /// dialling and keeps probing, so the count climbs while one is configured to reach this node.
    /// `GET /stats` `wire_version_refused` (and `wire_version_refused_by_door`), metric
    /// `gossip_wire_version_refused_total{door}`, `SystemStats::wire_version_refused`.
    wire_version_refused: [AtomicU64; 2],
    /// The one warning a minute this node gives for them, whichever door and however many peers.
    wire_version_warned: SharedWarnGate,
    /// Frames and datagrams of this node's own wire version that could not be read, one counter per door ([`WireDoor`]).
    /// Each is dropped; a frame's connection stays. Before 3.0.0 the likeliest cause is a peer whose build means other bytes by
    /// the same version ([`WIRE_DIGEST`](crate::framing::WIRE_DIGEST)).
    /// `GET /stats` `wire_unreadable` (and `wire_unreadable_by_door`), metric `gossip_wire_unreadable_total{door}`.
    wire_unreadable: [AtomicU64; 2],
    /// The one warning a minute this node gives for those.
    wire_unreadable_warned: SharedWarnGate,
    /// Connections closed since one end speaks TLS and the other does not ([`Self::note_other_mode`]).
    other_mode: AtomicU64,
    /// The one warning a minute this node gives for those.
    other_mode_warned: SharedWarnGate,
}

/// How often this node names a peer it refused for its wire version, and one whose message it could not read.
const WIRE_WARN_EVERY_NS: u64 = 60_000_000_000;

const _: () = assert!(WireDoor::ALL.len() == 2);

/// Where a peer of another wire version was refused, or a message could not be read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WireDoor {
    /// A TCP frame, at its header.
    Frame = 0,
    /// A UDP datagram of the failure detector, at its first byte.
    Datagram = 1,
}

impl WireDoor {
    /// Every door, in counter order.
    pub const ALL: [WireDoor; 2] = [WireDoor::Frame, WireDoor::Datagram];

    /// The door's name on `/stats` and in the metric's label.
    pub const fn name(self) -> &'static str {
        match self {
            WireDoor::Frame => "frame",
            WireDoor::Datagram => "datagram",
        }
    }
}

// One counter per door: a door added to `StampDoor::ALL` without one fails the build here.
const _: () = assert!(StampDoor::ALL.len() == 3);
// One counter per frame: a frame added to `RemovedFrame::ALL` without one fails the build here.
const _: () = assert!(RemovedFrame::ALL.len() == 5);

/// Where this node dropped a copy of an `Individual` frame — a request, a reply, a vote — by name. No anti-entropy
/// repairs one: if no other copy arrives, its sender sees a timeout, which is *unknown*. A copy, not always the only one:
/// a frame that floods goes to several peers.
///
/// **What this node knows it dropped, and nothing else.** A frame written on a connection the peer then closed may or may
/// not have been read: the close is counted ([`IndividualDrops::closed_by_peer`]), no frame is. A frame lost at its
/// target's own intake (a handler's full queue, its rate limit) is counted there.
///
/// `#[non_exhaustive]`: iterate [`IndividualDoor::ALL`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum IndividualDoor {
    /// This node's own frame, held for a route to its target until its time or room ran out: no peer to give it to.
    NoRoute,
    /// Another node's frame this node had no further peer to relay to.
    RelayNoRoute,
    /// The first hop: the gossip shard's queue was full, or its task has stopped.
    ShardFull,
    /// The peer writer's queue was full, or no writer could be had.
    WriterFull,
    /// Queued in a writer behind a frame whose dial failed.
    Backoff,
    /// In a writer's hand when its dial failed.
    DialFailed,
    /// Accepted by a writer that was stopped before it wrote the frame.
    WriterStopped,
    /// In a batch whose write failed or was interrupted: it may have arrived.
    FateUnknown,
    /// Its hop budget ended here, short of its target.
    HopsSpent,
    /// Larger than a frame may be.
    Oversize,
    /// Received, and dropped by this node's inbound rate limit.
    RateLimited,
    /// It names no process ([`process`](crate::process)), and by relays it could run in two: another node's, which no honest node sends; or this node's
    /// own, held for its target's name until its time ended.
    Unnamed,
    /// This node's own request, reply or vote for a target whose writer is backing off and which may be alive, or a call for one no
    /// link could be opened to: relays have it. Lost if none reaches the target either; no node can tell.
    LeftToRelays,
    /// The question for the name of a peer's process, or its answer ([`process::about_names`](crate::process::about_names)), lost at any of the other
    /// doors: nobody's work, and asked again.
    Question,
}

impl IndividualDoor {
    /// Every door, in the order the counters are held.
    pub const ALL: &'static [IndividualDoor] = &[
        IndividualDoor::NoRoute, IndividualDoor::RelayNoRoute, IndividualDoor::ShardFull, IndividualDoor::WriterFull,
        IndividualDoor::Backoff, IndividualDoor::DialFailed, IndividualDoor::WriterStopped, IndividualDoor::FateUnknown,
        IndividualDoor::HopsSpent, IndividualDoor::Oversize,
        IndividualDoor::RateLimited, IndividualDoor::Unnamed, IndividualDoor::LeftToRelays, IndividualDoor::Question,
    ];

    /// The door a frame lost here is counted at: its own if it is `about_names`.
    pub const fn of(self, about_names: bool) -> Self {
        if about_names { IndividualDoor::Question } else { self }
    }

    /// The door's name on `/stats` (`individual_frames_dropped`) and as the metric's `door` label.
    pub const fn name(self) -> &'static str {
        match self {
            IndividualDoor::NoRoute => "no_route",
            IndividualDoor::RelayNoRoute => "relay_no_route",
            IndividualDoor::ShardFull => "shard_full",
            IndividualDoor::WriterFull => "writer_full",
            IndividualDoor::Backoff => "backoff",
            IndividualDoor::DialFailed => "dial_failed",
            IndividualDoor::WriterStopped => "writer_stopped",
            IndividualDoor::FateUnknown => "fate_unknown",
            IndividualDoor::HopsSpent => "hops_spent",
            IndividualDoor::Oversize => "oversize",
            IndividualDoor::RateLimited => "rate_limited",
            IndividualDoor::Unnamed => "unnamed",
            IndividualDoor::LeftToRelays => "left_to_relays",
            IndividualDoor::Question => "question",
        }
    }
}

const INDIVIDUAL_DOORS: usize = 14;
// One counter per door: a door added to `ALL` without one fails the build here.
const _: () = assert!(IndividualDoor::ALL.len() == INDIVIDUAL_DOORS);

/// Least time between two warnings of one door.
const INDIVIDUAL_WARN_EVERY_NS: u64 = 10_000_000_000;

/// The counts behind [`IndividualDoor`]. Every drop is counted; each door warns at most once in ten seconds, with the
/// number since its last warning, so one door's flood hides neither its own count nor another door.
#[derive(Debug, Default)]
pub struct IndividualDrops {
    counts: [AtomicU64; INDIVIDUAL_DOORS],
    /// When each door last warned (monotonic nanoseconds, plus one; zero: never), and its count then.
    warned: [(AtomicU64, AtomicU64); INDIVIDUAL_DOORS],
    closed_by_peer: AtomicU64,
    close_warned: AtomicU64,
}

/// Whether a warning last given at `at` (monotonic nanoseconds plus one; zero: never) is due again, claiming it if so.
fn warn_due(at: &AtomicU64, now: u64) -> bool {
    let last = at.load(Ordering::Relaxed);
    (last == 0 || now.saturating_sub(last) >= INDIVIDUAL_WARN_EVERY_NS)
        && at.compare_exchange(last, now, Ordering::Relaxed, Ordering::Relaxed).is_ok()
}

impl IndividualDrops {
    /// Counts `n` frames lost at `door` on the way to `peer`.
    pub fn note(&self, door: IndividualDoor, n: usize, peer: &dyn std::fmt::Display) {
        if n == 0 {
            return;
        }
        let i = door as usize;
        let total = self.counts[i].fetch_add(n as u64, Ordering::Relaxed) + n as u64;
        #[cfg(feature = "metrics")]
        metrics::counter!("gossip_individual_frames_dropped_total", "door" => door.name()).increment(n as u64);
        let now = crate::sim_seam::mono_now_ns().saturating_add(1);
        let (at, count) = &self.warned[i];
        if warn_due(at, now) {
            let since = total.saturating_sub(count.swap(total, Ordering::Relaxed));
            tracing::warn!(door = door.name(), %peer, since_last_warning = since, total,
                "copies of Individual-scoped frames (requests, replies, votes) dropped here; a sender none of whose copies arrived sees a timeout");
        }
    }

    /// Counts a connection `peer` closed under a data writer. What was written on it just before may not have been read; the
    /// connection cannot say, so nothing is counted lost.
    pub fn note_closed_by_peer(&self, peer: &dyn std::fmt::Display) {
        let total = self.closed_by_peer.fetch_add(1, Ordering::Relaxed) + 1;
        #[cfg(feature = "metrics")]
        metrics::counter!("gossip_connections_closed_by_peer_total").increment(1);
        let now = crate::sim_seam::mono_now_ns().saturating_add(1);
        if warn_due(&self.close_warned, now) {
            tracing::warn!(%peer, total, "a peer closed this node's connection to it (it stopped, restarted or refused this \
                node); whether it read what was written just before is unknown");
        }
    }

    /// Frames lost at `door` since start.
    pub fn at(&self, door: IndividualDoor) -> u64 {
        self.counts[door as usize].load(Ordering::Relaxed)
    }

    /// Connections closed by the peer under one of this node's data writers, since start.
    pub fn closed_by_peer(&self) -> u64 {
        self.closed_by_peer.load(Ordering::Relaxed)
    }
}

/// The five frames of the gossip read loop that refuse a removed member's (closure plan C5) — the
/// `Ping`, `StateRequest`, `Signal`, `Data` and `SignedData` arms of `connection.rs`'s `handle_connection` —
/// the breakdown of [`TransportBounds::removed_member_frames_refused`]. A `StateResponse` names no origin and is
/// not among them.
///
/// `#[non_exhaustive]`, as [`StampDoor`] is: a `match` outside this crate takes a wildcard arm, and
/// [`RemovedFrame::ALL`] is to be iterated, not indexed by length.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum RemovedFrame {
    /// A `Ping` whose `sender` is removed — at the arm's check, or at its re-check after the `peers` insert.
    Ping,
    /// A `StateRequest` whose `sender` is removed: no anti-entropy reply (#936's review, round 3).
    StateRequest,
    /// A `Signal` whose `sender` is removed: not delivered or forwarded.
    Signal,
    /// A `Data` write whose `sender` is removed: not applied or forwarded.
    Data,
    /// A `SignedData` write whose `sender` or `signer` is removed: not applied or forwarded.
    SignedData,
}

impl RemovedFrame {
    /// Every frame, in the order the counters are held.
    pub const ALL: &'static [RemovedFrame] = &[
        RemovedFrame::Ping, RemovedFrame::StateRequest, RemovedFrame::Signal, RemovedFrame::Data, RemovedFrame::SignedData,
    ];

    /// The frame's name on `/stats` (`removed_member_frames_refused_by_frame`) and as the metric's `frame` label.
    pub const fn name(self) -> &'static str {
        match self {
            RemovedFrame::Ping => "ping",
            RemovedFrame::StateRequest => "state_request",
            RemovedFrame::Signal => "signal",
            RemovedFrame::Data => "data",
            RemovedFrame::SignedData => "signed_data",
        }
    }
}

/// The three doors a remote KV entry's stamp comes through (`connection.rs`'s `StateResponse`, `Data`
/// and `SignedData` arms) — the breakdown of [`TransportBounds::kv_future_stamps`].
///
/// `#[non_exhaustive]`: [`StampDoor::ALL`] is to be iterated, not indexed by length.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum StampDoor {
    /// An anti-entropy `StateResponse` entry.
    AntiEntropy,
    /// A live, unsigned `Data` frame.
    Data,
    /// A live `SignedData` frame.
    SignedData,
}

impl StampDoor {
    /// Every door, in the order the counters are held.
    pub const ALL: &'static [StampDoor] = &[StampDoor::AntiEntropy, StampDoor::Data, StampDoor::SignedData];

    /// The door's name on `/stats` (`kv_future_stamps_by_door`) and as the metric's `door` label.
    pub const fn name(self) -> &'static str {
        match self {
            StampDoor::AntiEntropy => "anti_entropy",
            StampDoor::Data => "data",
            StampDoor::SignedData => "signed_data",
        }
    }
}

/// Why a mesh TLS handshake was refused by the fleet's own checks — the checks both certificate verifiers
/// (`tls.rs`, `RemovalAwareClientVerifier` for a peer dialling in, `RemovalAwareServerVerifier` for a peer this node
/// dials) run **after** the CA chain verified, and the two causes named where it did not (another fleet's CA, a certificate that
/// ended): the breakdown of `KeyStanding::handshakes_refused`. Any other chain the fleet CA did not issue is rustls's own refusal and
/// is not among them.
///
/// `#[non_exhaustive]`, as [`StampDoor`] is: a `match` outside this crate takes a wildcard arm, and
/// [`HandshakeRefusal::ALL`] is to be iterated, not indexed by length.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum HandshakeRefusal {
    /// The certificate's Ed25519 identity key is a removed member's (closure plan C5).
    Removed,
    /// The certificate carries no Ed25519 identity key, so it is no member's (#611's review, finding 6) — a
    /// consent certificate (P-256) is refused here first.
    NoIdentityKey,
    /// The certificate's names cannot be read, so whether it is a client's cannot be told (fails closed).
    UnreadableNames,
    /// A client certificate (`mycelium-client://`, identity-and-lifecycle I1).
    Client,
    /// A consent certificate's scheme (`mycelium-consent://`, I7) under an Ed25519 key.
    Consent,
    /// The certificate's key was revoked by its node, by a revocation this node counted (post-360 row Q).
    Revoked,
    /// The certificate's issuer is another fleet's CA, by name.
    OtherFleet,
    /// The certificate has ended. Counted only where a CA this node trusts issued it.
    Ended,
}

// One counter per reason: a reason added to `HandshakeRefusal::ALL` without one fails the build at the holder.
impl HandshakeRefusal {
    /// Every reason, in the order the counters are held.
    pub const ALL: &'static [HandshakeRefusal] = &[
        HandshakeRefusal::Removed, HandshakeRefusal::NoIdentityKey, HandshakeRefusal::UnreadableNames,
        HandshakeRefusal::Client, HandshakeRefusal::Consent, HandshakeRefusal::Revoked, HandshakeRefusal::OtherFleet,
        HandshakeRefusal::Ended,
    ];

    /// The reason's name on `/stats` (`mesh_handshakes_refused_by_reason`) and as the metric's `reason` label.
    pub const fn name(self) -> &'static str {
        match self {
            HandshakeRefusal::Removed => "removed",
            HandshakeRefusal::NoIdentityKey => "no_identity_key",
            HandshakeRefusal::UnreadableNames => "unreadable_names",
            HandshakeRefusal::Client => "client",
            HandshakeRefusal::Consent => "consent",
            HandshakeRefusal::Revoked => "revoked",
            HandshakeRefusal::OtherFleet => "other_fleet",
            HandshakeRefusal::Ended => "ended",
        }
    }
}

/// One connection's place under the per-source cap; given back when dropped. It holds the very
/// counter it incremented, so the give-back never looks the address up again: a lookup could find a
/// fresh counter installed after this one's entry was removed, decrement the wrong one and
/// undercount — or wrap it to `u64::MAX` and refuse the source for good (#602's round 5, item 4).
pub struct SourceGuard {
    ip:      std::net::IpAddr,
    counter: Option<Arc<AtomicU64>>,
    map:     Option<Arc<papaya::HashMap<std::net::IpAddr, Arc<AtomicU64>>>>,
}

impl Drop for SourceGuard {
    fn drop(&mut self) {
        let (Some(counter), Some(map)) = (&self.counter, &self.map) else { return };
        if counter.fetch_sub(1, Ordering::AcqRel) == 1 {
            // Last one from this source: remove the entry only if it is still *this* counter and still
            // at zero, so the table holds only sources with a connection and a newer counter is left be.
            map.pin().compute(self.ip, |e| match e {
                Some((_, c)) if Arc::ptr_eq(c, counter) && c.load(Ordering::Acquire) == 0 => papaya::Operation::Remove,
                _ => papaya::Operation::Abort(()),
            });
        }
    }
}

/// One inbound connection, as far as making room goes ([`InboundLinks`]).
#[derive(Debug, Default)]
pub struct InboundLink {
    /// 0: nothing yet. 1: requests and replies for this node only. 2: something a member sends.
    class:     std::sync::atomic::AtomicU8,
    /// When its last frame came, in monotonic nanoseconds.
    last:      AtomicU64,
    leaving:   std::sync::atomic::AtomicBool,
    /// It was accepted into the slots kept for members.
    in_the_last: bool,
    pub(crate) leave: tokio::sync::Notify,
}

impl InboundLink {
    /// A frame arrived that says `c` of the connection.
    pub(crate) fn note(&self, c: crate::framing::Carried, of: &InboundLinks) {
        let class = match c {
            crate::framing::Carried::Nothing => 0,
            crate::framing::Carried::Call => 1,
            crate::framing::Carried::Mesh => 2,
        };
        let before = self.class.load(Ordering::Relaxed);
        if before < class { self.class.store(class, Ordering::Relaxed); }
        self.last.store(crate::sim_seam::mono_now_ns(), Ordering::Relaxed);
        // A caller that has one of the slots kept for members is served, and gives it back at once.
        if self.in_the_last && before == 0 && class == 1 { of.ask_to_leave(self); }
    }
}

/// The inbound connections open now, and which of them can make room for another.
///
/// `max_connections` is one pool. A node that many others call would fill it with their connections, and refuse the members
/// it gossips with. So when the last eighth of the pool is taken, the connection that has been idle longest **among those
/// that carried nothing but calls to this node** is asked to leave. One that has carried nothing yet may be a member just
/// joining, and stays. A member whose first frame happens to be a call can be chosen, once: it dials again.
#[derive(Debug, Default)]
pub struct InboundLinks {
    open: papaya::HashMap<u64, Arc<InboundLink>>,
    next: AtomicU64,
    /// See `SystemStats::inbound_call_links_closed`.
    pub asked_to_leave: AtomicU64,
}

/// How many slots of `max` are kept for members: an eighth, one at least.
pub fn slots_kept_free(max: usize) -> usize {
    (max / 8).max(1)
}

impl InboundLinks {
    /// A connection was accepted, and leaves `free` slots of `max`. The guard takes it out again.
    pub fn opened(self: &Arc<Self>, free: usize, max: usize) -> InboundLinkGuard {
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        let link = Arc::new(InboundLink { in_the_last: free < slots_kept_free(max), ..InboundLink::default() });
        self.open.pin().insert(id, Arc::clone(&link));
        InboundLinkGuard { link, id, of: Arc::clone(self) }
    }

    /// `free` slots of `max` are left: ask one connection to leave if that is too few, those already leaving counted in.
    pub fn make_room(&self, free: usize, max: usize) {
        let map = self.open.pin();
        let leaving = map.values().filter(|l| l.leaving.load(Ordering::Relaxed)).count();
        if free + leaving >= slots_kept_free(max) { return; }
        let idlest = map.values()
            .filter(|l| l.class.load(Ordering::Relaxed) == 1 && !l.leaving.load(Ordering::Relaxed))
            .min_by_key(|l| l.last.load(Ordering::Relaxed));
        if let Some(l) = idlest { self.ask_to_leave(l); }
    }

    fn ask_to_leave(&self, l: &InboundLink) {
        if !l.leaving.swap(true, Ordering::AcqRel) {
            self.asked_to_leave.fetch_add(1, Ordering::Relaxed);
            #[cfg(feature = "metrics")]
            metrics::counter!("gossip_inbound_call_links_closed_total").increment(1);
            l.leave.notify_one();
        }
    }
}

/// Holds an inbound connection's place in [`InboundLinks`].
#[derive(Debug)]
pub struct InboundLinkGuard {
    pub(crate) link: Arc<InboundLink>,
    id: u64,
    of: Arc<InboundLinks>,
}

impl Drop for InboundLinkGuard {
    fn drop(&mut self) {
        self.of.open.pin().remove(&self.id);
    }
}

impl TransportBounds {
    /// Admits one more inbound connection from `ip` under an opt-in per-source cap (`0` = off), and
    /// returns the guard that gives the slot back. `None` = the source is at its cap (#602's round 4).
    /// Keys the **exact** address: an IPv6 host varying its low 64 bits is many sources to it.
    pub fn admit_source(&self, ip: std::net::IpAddr, cap: usize) -> Option<SourceGuard> {
        if cap == 0 {
            return Some(SourceGuard { ip, counter: None, map: None });
        }
        let map = self.per_source.pin();
        loop {
            let count = match map.get(&ip) {
                Some(c) => Arc::clone(c),
                None => {
                    let fresh = Arc::new(AtomicU64::new(0));
                    let mut held = None;
                    map.compute(ip, |e| match e {
                        Some((_, c)) => { held = Some(Arc::clone(c)); papaya::Operation::Abort(()) }
                        None => { held = Some(Arc::clone(&fresh)); papaya::Operation::Insert(Arc::clone(&fresh)) }
                    });
                    held.expect("compute sets it on both arms")
                }
            };
            if count.fetch_add(1, Ordering::AcqRel) >= cap as u64 {
                count.fetch_sub(1, Ordering::AcqRel);
                self.per_source_refused.fetch_add(1, Ordering::Relaxed);
                #[cfg(feature = "metrics")]
                metrics::counter!("gossip_inbound_per_source_refused_total").increment(1);
                return None;
            }
            // A give-back may have removed this counter between the lookup and the increment; count
            // against the table's current one instead, so no connection is counted where nobody looks.
            if !map.get(&ip).is_some_and(|c| Arc::ptr_eq(c, &count)) {
                count.fetch_sub(1, Ordering::AcqRel);
                continue;
            }
            return Some(SourceGuard { ip, counter: Some(count), map: Some(Arc::clone(&self.per_source)) });
        }
    }

    /// Claims `peer`'s reply slot, or returns `None` (and counts the skip) when a reply to `peer`
    /// is still in flight.
    pub fn claim_reply(&self, peer: &NodeId) -> Option<Arc<ReplySlot>> {
        let claimed = self.replying_to.pin().try_insert(peer.clone(), ()).is_ok();
        if !claimed {
            self.anti_entropy_replies_skipped.fetch_add(1, Ordering::Relaxed);
            #[cfg(feature = "metrics")]
            metrics::counter!("gossip_anti_entropy_replies_skipped_total").increment(1);
            return None;
        }
        Some(Arc::new(ReplySlot { peer: peer.clone(), map: Arc::clone(&self.replying_to) }))
    }

    /// Whether a reply to `peer` is in flight (tests and diagnostics).
    pub fn reply_in_flight(&self, peer: &NodeId) -> bool {
        self.replying_to.pin().contains_key(peer)
    }

    /// Counts one inbound KV entry stamped beyond the drift bound, at `door` (CR13, step 1). A relaxed
    /// increment; called only for an entry the clamp caught, so the ordinary entry pays one branch.
    pub fn count_future_stamp(&self, door: StampDoor) {
        self.kv_future_stamps[door as usize].fetch_add(1, Ordering::Relaxed);
        #[cfg(feature = "metrics")]
        metrics::counter!("mycelium_kv_future_stamps_total", "door" => door.name()).increment(1);
    }

    /// Counts an entry that was not applied, at `door`. `from`: who wrote it, where the frame says.
    pub fn count_refused_stamp(&self, door: StampDoor, from: Option<u64>) {
        self.count_future_stamp(door);
        self.kv_stamps_refused[door as usize].fetch_add(1, Ordering::Relaxed);
        #[cfg(feature = "metrics")]
        metrics::counter!("mycelium_kv_stamps_refused_total", "door" => door.name()).increment(1);
        let Some(from) = from else { return };
        let before = self.refused_sender.swap(from, Ordering::Relaxed);
        if before != 0 && before != from && !self.clock_behind.swap(true, Ordering::Relaxed) {
            tracing::error!(
                "THIS NODE'S CLOCK IS BEHIND: what two other nodes write is dated too far ahead of it, one after the other, and is not applied here. \
                 Set the clock right (NTP); the node then takes from its peers what it missed"
            );
        }
    }

    /// A live entry of another node was taken: that node's clock and this one's agree.
    pub fn stamp_taken(&self) {
        if self.refused_sender.load(Ordering::Relaxed) != 0 {
            self.refused_sender.store(0, Ordering::Relaxed);
            if self.clock_behind.swap(false, Ordering::Relaxed) {
                tracing::info!("this node's clock agrees with its peers' again");
            }
        }
    }

    /// Whether this node's clock is behind those of at least two others, as the entries say that it refuses.
    pub fn clock_behind(&self) -> bool {
        self.clock_behind.load(Ordering::Relaxed)
    }

    /// Entries not applied at `door`.
    pub fn kv_stamps_refused_at(&self, door: StampDoor) -> u64 {
        self.kv_stamps_refused[door as usize].load(Ordering::Relaxed)
    }

    /// Entries not applied at every door: `GET /stats` `kv_stamps_refused`.
    pub fn kv_stamps_refused(&self) -> u64 {
        StampDoor::ALL.iter().map(|d| self.kv_stamps_refused_at(*d)).sum()
    }

    /// Entries counted at `door` ([`Self::count_future_stamp`]).
    pub fn kv_future_stamps_at(&self, door: StampDoor) -> u64 {
        self.kv_future_stamps[door as usize].load(Ordering::Relaxed)
    }

    /// Entries counted at every door: `GET /stats` `kv_future_stamps`.
    pub fn kv_future_stamps(&self) -> u64 {
        StampDoor::ALL.iter().map(|d| self.kv_future_stamps_at(*d)).sum()
    }

    /// Counts one frame the read loop refused because its origin is a removed member, at `frame` (closure
    /// plan C5). A relaxed increment, on the refusal path only.
    pub fn count_removed_member_frame(&self, frame: RemovedFrame) {
        self.removed_member_frames_refused[frame as usize].fetch_add(1, Ordering::Relaxed);
        #[cfg(feature = "metrics")]
        metrics::counter!("gossip_removed_member_frames_refused_total", "frame" => frame.name()).increment(1);
    }

    /// Frames refused at `frame` ([`Self::count_removed_member_frame`]).
    pub fn removed_member_frames_refused_at(&self, frame: RemovedFrame) -> u64 {
        self.removed_member_frames_refused[frame as usize].load(Ordering::Relaxed)
    }

    /// Frames refused at every arm: `GET /stats` `removed_member_frames_refused`.
    pub fn removed_member_frames_refused(&self) -> u64 {
        RemovedFrame::ALL.iter().map(|f| self.removed_member_frames_refused_at(*f)).sum()
    }

    /// Inbound mesh sessions closed because their certificate's key was removed while they were open
    /// ([`Self::count_session_closed_by_removal`]): `GET /stats` `sessions_closed_by_removal`.
    pub fn sessions_closed_by_removal(&self) -> u64 {
        self.sessions_closed_by_removal.load(Ordering::Relaxed)
    }

    /// Counts one inbound mesh session closed because its certificate's key was removed while it was open.
    pub fn count_session_closed_by_removal(&self) {
        self.sessions_closed_by_removal.fetch_add(1, Ordering::Relaxed);
        #[cfg(feature = "metrics")]
        metrics::counter!("gossip_sessions_closed_by_removal_total").increment(1);
    }

    /// Counts one received signal whose `ttl` exceeded this node's `default_ttl` and was clamped to it (#960).
    pub fn count_signal_ttl_clamped(&self) {
        self.signal_ttl_clamped.fetch_add(1, Ordering::Relaxed);
        #[cfg(feature = "metrics")]
        metrics::counter!("gossip_signal_ttl_clamped_total").increment(1);
    }

    /// Received signals relayed with their hop budget clamped to this node's `default_ttl`
    /// ([`Self::count_signal_ttl_clamped`]): `GET /stats` `signal_ttl_clamped`.
    pub fn signal_ttl_clamped(&self) -> u64 {
        self.signal_ttl_clamped.load(Ordering::Relaxed)
    }

    /// Counts one frame or datagram from `peer` refused because it names version `received`, and names the peer in the log
    /// at most once a minute for the whole node, with what to do about it.
    pub fn refuse_wire_version(&self, door: WireDoor, peer: std::net::SocketAddr, received: u8, spoken: u8) {
        self.refuse_wire_version_at(crate::sim_seam::mono_now_ns(), door, peer, received, spoken);
    }

    /// [`Self::refuse_wire_version`] at `now_ns`; whether it was logged.
    fn refuse_wire_version_at(&self, now_ns: u64, door: WireDoor, peer: std::net::SocketAddr, received: u8, spoken: u8) -> bool {
        self.wire_version_refused[door as usize].fetch_add(1, Ordering::Relaxed);
        #[cfg(feature = "metrics")]
        metrics::counter!("gossip_wire_version_refused_total", "door" => door.name()).increment(1);
        let Some(suppressed) = self.wire_version_warned.admit(now_ns, WIRE_WARN_EVERY_NS) else { return false };
        tracing::warn!(
            from = %peer, door = door.name(), received, spoken,
            "refused a peer of another wire version: {} ({suppressed} more refused since the last warning)",
            crate::framing::version_hint(received, spoken)
        );
        true
    }

    /// Counts one frame or datagram of this node's own wire version from `peer` that could not be read, and names the peer in
    /// the log at most once a minute for the whole node.
    pub fn note_unreadable(&self, door: WireDoor, peer: std::net::SocketAddr, why: &dyn std::fmt::Display) {
        self.note_unreadable_at(crate::sim_seam::mono_now_ns(), door, peer, why);
    }

    /// [`Self::note_unreadable`] at `now_ns`; whether it was logged.
    fn note_unreadable_at(&self, now_ns: u64, door: WireDoor, peer: std::net::SocketAddr, why: &dyn std::fmt::Display) -> bool {
        self.wire_unreadable[door as usize].fetch_add(1, Ordering::Relaxed);
        #[cfg(feature = "metrics")]
        metrics::counter!("gossip_wire_unreadable_total", "door" => door.name()).increment(1);
        let Some(suppressed) = self.wire_unreadable_warned.admit(now_ns, WIRE_WARN_EVERY_NS) else { return false };
        tracing::warn!(
            from = %peer, door = door.name(), wire_digest = crate::framing::WIRE_DIGEST,
            "dropped a message that could not be read ({why}): the peer names this node's wire version, so it may run a different \
             build; compare wire_digest on both nodes' /stats ({suppressed} more since the last warning)"
        );
        true
    }

    /// Counts one connection from `peer` that this node closes because one of the two speaks TLS and the other does not
    /// (`peer_has_tls`: the peer does), and says so at most once a minute for the whole node.
    pub fn note_other_mode(&self, peer: std::net::SocketAddr, peer_has_tls: bool) {
        self.other_mode.fetch_add(1, Ordering::Relaxed);
        let Some(suppressed) = self.other_mode_warned.admit(crate::sim_seam::mono_now_ns(), WIRE_WARN_EVERY_NS) else { return };
        if peer_has_tls {
            tracing::warn!(
                from = %peer,
                "closed a connection: the peer has [tls] and this node runs without it, so neither is a member to the other. Give this \
                 node a certificate of the peer's CA and configure [tls] ({suppressed} more since the last warning)"
            );
        } else {
            tracing::warn!(
                from = %peer,
                "closed a connection: this node has [tls] and the peer spoke without it, as a node with allow_plaintext_mesh does, so \
                 neither is a member to the other. Give the peer a certificate of this node's CA ({suppressed} more since the last warning)"
            );
        }
    }

    /// Connections closed since one end speaks TLS and the other does not.
    pub fn other_mode(&self) -> u64 {
        self.other_mode.load(Ordering::Relaxed)
    }

    /// Unreadable messages at `door` ([`Self::note_unreadable`]).
    pub fn wire_unreadable_at(&self, door: WireDoor) -> u64 {
        self.wire_unreadable[door as usize].load(Ordering::Relaxed)
    }

    /// Refusals at `door` ([`Self::refuse_wire_version`]).
    pub fn wire_version_refused_at(&self, door: WireDoor) -> u64 {
        self.wire_version_refused[door as usize].load(Ordering::Relaxed)
    }

    /// Refusals at both doors: `GET /stats` `wire_version_refused`.
    pub fn wire_version_refused(&self) -> u64 {
        WireDoor::ALL.iter().map(|d| self.wire_version_refused_at(*d)).sum()
    }

    /// Counts one inbound connection closed because a frame in progress stalled.
    pub fn count_frame_stalled(&self) {
        self.inbound_frames_stalled.fetch_add(1, Ordering::Relaxed);
        #[cfg(feature = "metrics")]
        metrics::counter!("gossip_inbound_frames_stalled_total").increment(1);
    }

    /// Counts one wait of the connection of `peer` for room in the seen-set.
    pub(crate) fn count_seen_set_wait(&self, peer: &std::net::SocketAddr) {
        let n = self.seen_set_waits.fetch_add(1, Ordering::Relaxed);
        #[cfg(feature = "metrics")]
        metrics::counter!("gossip_seen_set_waits_total").increment(1);
        if n.is_multiple_of(256) { tracing::warn!(%peer, waits = n + 1, "the memory of frames already taken is full: a connection is not read until there is room"); }
    }

    /// Counts one gateway connection closed by its handshake or preface deadline.
    pub fn count_gateway_timeout(&self) {
        self.gateway_timed_out.fetch_add(1, Ordering::Relaxed);
        #[cfg(feature = "metrics")]
        metrics::counter!("gateway_connections_timed_out_total").increment(1);
    }

    /// Counts one wait of the gateway's accept loop at `gateway_max_connections`.
    pub fn count_gateway_cap_wait(&self) {
        self.gateway_cap_waits.fetch_add(1, Ordering::Relaxed);
        #[cfg(feature = "metrics")]
        metrics::counter!("gateway_connection_cap_waits_total").increment(1);
    }

    /// One gateway connection opened (it holds a permit until [`Self::gateway_connection_closed`]).
    pub fn gateway_connection_opened(&self) {
        self.gateway_open.fetch_add(1, Ordering::Relaxed);
        // Increment, not `set(n)` after the atomic: two connections opening at once could otherwise publish
        // their values in the opposite order and leave the gauge one low (#719's review round 2, N2).
        #[cfg(feature = "metrics")]
        metrics::gauge!("gateway_connections_open").increment(1.0);
    }

    /// One gateway connection closed.
    pub fn gateway_connection_closed(&self) {
        self.gateway_open.fetch_sub(1, Ordering::Relaxed);
        #[cfg(feature = "metrics")]
        metrics::gauge!("gateway_connections_open").decrement(1.0);
    }

    /// Counts one inbound connection closed by a handshake, first-frame or idle bound.
    pub fn count_inbound_timeout(&self) {
        self.inbound_timed_out.fetch_add(1, Ordering::Relaxed);
        #[cfg(feature = "metrics")]
        metrics::counter!("gossip_inbound_connections_timed_out_total").increment(1);
    }
}

/// One peer's claimed anti-entropy reply slot; released when the last clone drops.
pub struct ReplySlot {
    peer: NodeId,
    map:  Arc<papaya::HashMap<NodeId, ()>>,
}

impl Drop for ReplySlot {
    fn drop(&mut self) {
        self.map.pin().remove(&self.peer);
    }
}

/// A frame that holds `slot` until the frame itself is dropped — after the writer wrote it, dropped
/// it during a reconnect backoff, or exited with it queued.
pub fn hold_slot(frame: Bytes, slot: &Arc<ReplySlot>) -> Bytes {
    Bytes::from_owner(SlotFrame { frame, _slot: Arc::clone(slot) })
}

struct SlotFrame {
    frame: Bytes,
    _slot: Arc<ReplySlot>,
}

impl AsRef<[u8]> for SlotFrame {
    fn as_ref(&self) -> &[u8] { self.frame.as_ref() }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// **An eighth of the slots is kept free, one at least**, and those already leaving count as free.
    #[test]
    fn a_caller_is_asked_to_leave_when_the_last_eighth_is_taken() {
        use crate::framing::Carried;
        assert_eq!([1, 4, 7, 8, 16, 1024].map(slots_kept_free), [1, 1, 1, 1, 2, 128]);
        for max in [1usize, 4, 1024] {
            let links = Arc::new(InboundLinks::default());
            let mut held = Vec::new();
            for n in 0..max {
                let g = links.opened(max - n - 1, max);
                g.link.note(Carried::Call, &links);
                held.push(g);
                links.make_room(max - n - 1, max);
            }
            let asked = held.iter().filter(|g| g.link.leaving.load(Ordering::Relaxed)).count();
            assert_eq!(asked, slots_kept_free(max), "{max} slots");
            assert_eq!(links.asked_to_leave.load(Ordering::Relaxed), asked as u64);
            drop(held);
            assert_eq!(links.open.pin().len(), 0);
        }
    }

    /// **A member's connection is never asked**, nor one that has carried nothing.
    #[test]
    fn a_connection_that_carried_a_members_frame_or_nothing_is_not_asked() {
        use crate::framing::Carried;
        let links = Arc::new(InboundLinks::default());
        let (none, record, member, after) = (links.opened(8, 8), links.opened(8, 8), links.opened(8, 8), links.opened(8, 8));
        record.link.note(Carried::Nothing, &links);
        member.link.note(Carried::Mesh, &links);
        member.link.note(Carried::Call, &links);
        after.link.note(Carried::Call, &links);
        after.link.note(Carried::Mesh, &links);
        links.make_room(0, 4);
        for (what, g) in [("nothing", &none), ("a record", &record), ("a member's, then a call", &member), ("a call, then a member's", &after)] {
            assert!(!g.link.leaving.load(Ordering::Relaxed), "{what}");
        }
    }

    /// **A caller that gets one of the slots kept for members gives it back after its first call**; a member that gets one keeps it.
    #[test]
    fn a_caller_in_a_slot_kept_for_members_leaves_at_its_first_call() {
        use crate::framing::Carried;
        let links = Arc::new(InboundLinks::default());
        let (early, late, member) = (links.opened(1, 8), links.opened(0, 8), links.opened(0, 8));
        early.link.note(Carried::Call, &links);
        late.link.note(Carried::Nothing, &links);
        assert!(!late.link.leaving.load(Ordering::Relaxed), "it has not shown what it is");
        late.link.note(Carried::Call, &links);
        member.link.note(Carried::Mesh, &links);
        member.link.note(Carried::Call, &links);
        assert_eq!([&early, &late, &member].map(|g| g.link.leaving.load(Ordering::Relaxed)), [false, true, false]);
        assert_eq!(links.asked_to_leave.load(Ordering::Relaxed), 1);
    }

    fn id(p: u16) -> NodeId { NodeId::new("127.0.0.1", p).unwrap() }

    fn ip(n: u8) -> std::net::IpAddr { std::net::IpAddr::from([10, 0, 0, n]) }

    /// The final review of #602, item 6: a guard dropped, then the source admitted again — the give-back
    /// removed the entry and the next admit installs a fresh counter, never a stale or wrapped one.
    #[test]
    fn a_source_is_readmitted_after_its_guard_drops() {
        let b = TransportBounds::default();
        let g = b.admit_source(ip(1), 1).expect("first");
        assert!(b.admit_source(ip(1), 1).is_none(), "at the cap");
        assert_eq!(b.per_source_refused.load(Ordering::Relaxed), 1);
        drop(g);
        assert!(b.per_source.pin().get(&ip(1)).is_none(), "the last give-back removes the entry");
        let g2 = b.admit_source(ip(1), 1).expect("readmitted");
        assert!(b.admit_source(ip(1), 1).is_none(), "and the cap holds again");
        drop(g2);
    }

    /// Concurrent admits and drops on one source never leave it refused for good, or over its cap.
    #[test]
    fn concurrent_admits_and_drops_keep_the_count_exact() {
        let b = Arc::new(TransportBounds::default());
        let threads: Vec<_> = (0..8).map(|_| {
            let b = Arc::clone(&b);
            std::thread::spawn(move || {
                for _ in 0..5_000 {
                    if let Some(g) = b.admit_source(ip(2), 3) { drop(g); }
                }
            })
        }).collect();
        for t in threads { t.join().unwrap(); }
        assert!(b.per_source.pin().get(&ip(2)).is_none_or(|c| c.load(Ordering::Acquire) == 0),
                "every guard was dropped: nothing may still be counted");
        let held: Vec<_> = (0..3).map(|_| b.admit_source(ip(2), 3).expect("the full cap is available again")).collect();
        assert!(b.admit_source(ip(2), 3).is_none());
        drop(held);
    }

    #[test]
    fn a_peer_has_one_reply_in_flight_until_its_last_frame_is_gone() {
        let b = TransportBounds::default();
        let slot = b.claim_reply(&id(1)).expect("first claim");
        let f1 = hold_slot(Bytes::from_static(b"one"), &slot);
        let f2 = hold_slot(Bytes::from_static(b"two"), &slot);
        drop(slot);
        assert!(b.claim_reply(&id(1)).is_none(), "a reply's frames are still queued");
        assert!(b.claim_reply(&id(2)).is_some(), "another peer is not affected");
        assert_eq!(&f1[..], b"one");
        drop(f1);
        assert!(b.reply_in_flight(&id(1)), "one frame is still queued");
        drop(f2);
        assert!(!b.reply_in_flight(&id(1)), "the last frame released the slot");
        assert!(b.claim_reply(&id(1)).is_some());
        assert_eq!(b.anti_entropy_replies_skipped.load(Ordering::Relaxed), 1);
    }
}

/// A warning gate for a frame a peer can send in a loop (#611's second review): the first occurrence
/// is let through, then at most one per `every_ns`, each reporting how many were suppressed since the
/// last. Owned by one connection's task, so no lock. The time comes from the caller (the clock seam).
#[derive(Default, Debug)]
pub struct WarnGate {
    last_ns: Option<u64>,
    suppressed: u64,
}

impl WarnGate {
    /// `Some(suppressed)` when a warning may be emitted now, `None` when it is suppressed (and counted).
    pub fn admit(&mut self, now_ns: u64, every_ns: u64) -> Option<u64> {
        match self.last_ns {
            Some(last) if now_ns.saturating_sub(last) < every_ns => {
                self.suppressed += 1;
                None
            }
            _ => {
                self.last_ns = Some(now_ns);
                Some(std::mem::take(&mut self.suppressed))
            }
        }
    }
}

/// **How many revocations one connection may have checked**: so many at once, and then one more each [`EVERY_NS`](Self::EVERY_NS). What a peer
/// sends in the shape of one costs up to five signature checks, and nobody vouches for it before. A record found genuine is remembered, and costs
/// none the next time. Each connection has its own, so junk on one takes nothing from a genuine record on another.
#[cfg(feature = "tls")]
#[derive(Debug)]
pub(crate) struct ProofAllowance {
    left: u32,
    since_ns: Option<u64>,
}

#[cfg(feature = "tls")]
impl Default for ProofAllowance {
    fn default() -> Self {
        Self { left: Self::AT_ONCE, since_ns: None }
    }
}

#[cfg(feature = "tls")]
impl ProofAllowance {
    /// As many as a node keeps of one peer's ended keys.
    pub(crate) const AT_ONCE: u32 = 64;
    pub(crate) const EVERY_NS: u64 = 250_000_000;

    /// Take one, if one is left at `now_ns`.
    pub(crate) fn take(&mut self, now_ns: u64) -> bool {
        let since = *self.since_ns.get_or_insert(now_ns);
        let due = now_ns.saturating_sub(since) / Self::EVERY_NS;
        self.left = self.left.saturating_add(u32::try_from(due).unwrap_or(u32::MAX)).min(Self::AT_ONCE);
        self.since_ns = Some(since.saturating_add(due.saturating_mul(Self::EVERY_NS)));
        if self.left == 0 {
            return false;
        }
        self.left -= 1;
        true
    }
}

#[cfg(all(test, feature = "tls"))]
mod proof_allowance_tests {
    use super::ProofAllowance;

    /// So many at once, one more for each interval, and never more than so many saved up.
    #[test]
    fn a_connection_has_so_many_checks_and_then_one_an_interval() {
        let (mut a, t) = (ProofAllowance::default(), ProofAllowance::EVERY_NS);
        let mut taken = |now: u64| (0..1_000).filter(|_| a.take(now)).count();
        assert_eq!((taken(7), taken(7 + t - 1), taken(7 + t), taken(7 + 4 * t)), (64, 0, 1, 3));
        assert_eq!(taken(7 + 4_000 * t), 64);
    }
}

/// A [`WarnGate`] several tasks share, for what a peer can repeat on a new connection each time. Two that find it open at
/// once leave one warning.
#[derive(Default, Debug)]
pub struct SharedWarnGate {
    /// When the last warning went out, plus one; 0 before the first.
    last: AtomicU64,
    suppressed: AtomicU64,
}

impl SharedWarnGate {
    /// `Some(suppressed)` when a warning may be emitted now, `None` when it is suppressed (and counted).
    pub fn admit(&self, now_ns: u64, every_ns: u64) -> Option<u64> {
        let last = self.last.load(Ordering::Relaxed);
        let open = last == 0 || now_ns.saturating_sub(last - 1) >= every_ns;
        if open && self.last.compare_exchange(last, now_ns.saturating_add(1), Ordering::Relaxed, Ordering::Relaxed).is_ok() {
            return Some(self.suppressed.swap(0, Ordering::Relaxed));
        }
        self.suppressed.fetch_add(1, Ordering::Relaxed);
        None
    }
}

#[cfg(test)]
mod warn_gate_tests {
    use super::{SharedWarnGate, TransportBounds, WarnGate, WireDoor};

    /// **Each of the two warnings about a peer's messages comes at most once a minute for the node**, whichever door and
    /// however many peers, and every one is counted. The two do not use up each other's.
    #[test]
    fn a_node_names_a_refused_and_an_unreadable_peer_once_a_minute_each() {
        const S: u64 = 1_000_000_000;
        let b = TransportBounds::default();
        let peer = |n: u64| std::net::SocketAddr::from(([10, 0, 0, 1], 7000 + n as u16));
        let door = |n: u64| WireDoor::ALL[n as usize % 2];
        let (mut refused, mut unreadable) = (Vec::new(), Vec::new());
        for s in 0..=120 {
            if b.refuse_wire_version_at(s * S, door(s), peer(s), 12, 13) { refused.push(s); }
            if b.note_unreadable_at(s * S, door(s), peer(s), &"why") { unreadable.push(s); }
        }
        assert_eq!((refused, unreadable), (vec![0, 60, 120], vec![0, 60, 120]));
        assert_eq!(WireDoor::ALL.map(|d| (b.wire_version_refused_at(d), b.wire_unreadable_at(d))), [(61, 61), (60, 60)]);
    }

    /// The shared gate lets the same ones through as the owned one, and one of many at once.
    #[test]
    fn a_shared_gate_lets_one_through_per_interval_however_many_ask() {
        let g = SharedWarnGate::default();
        assert_eq!(g.admit(0, 100), Some(0));
        assert_eq!((g.admit(50, 100), g.admit(99, 100)), (None, None));
        let through = std::thread::scope(|s| {
            let all: Vec<_> = (0..8).map(|_| s.spawn(|| g.admit(100, 100))).collect();
            all.into_iter().filter_map(|t| t.join().unwrap()).count()
        });
        assert_eq!(through, 1);
        assert_eq!(g.admit(150, 100), None);
    }

    /// The first warning passes, the next within the interval are suppressed and counted, and the
    /// first after it reports how many were swallowed.
    #[test]
    fn a_warning_gate_lets_one_through_per_interval_and_counts_the_rest() {
        let mut g = WarnGate::default();
        assert_eq!(g.admit(1_000, 100), Some(0));
        assert_eq!(g.admit(1_050, 100), None);
        assert_eq!(g.admit(1_099, 100), None);
        assert_eq!(g.admit(1_100, 100), Some(2));
        assert_eq!(g.admit(1_150, 100), None);
    }
}

#[cfg(test)]
mod individual_drops_tests {
    use super::*;

    /// Every loss is counted at its own door, under its own name, and a warning is due once an interval for each door.
    #[test]
    fn a_door_counts_every_loss_and_another_door_does_not_silence_it() {
        let d = IndividualDrops::default();
        for (i, door) in IndividualDoor::ALL.iter().enumerate() {
            assert_eq!(*door as usize, i, "{} is held at its own place", door.name());
            d.note(*door, i + 1, &"peer");
            let warned = d.warned[i].1.load(Ordering::Relaxed);
            d.note(*door, 1, &"peer");
            assert_eq!(d.at(*door), i as u64 + 2);
            assert_eq!(warned, i as u64 + 1, "the first loss of {} warns, whatever other doors have said", door.name());
            assert_eq!(d.warned[i].1.load(Ordering::Relaxed), warned, "the next within the interval does not");
        }
        d.note(IndividualDoor::NoRoute, 0, &"peer");
        assert_eq!(d.at(IndividualDoor::NoRoute), 2);
        let names: std::collections::BTreeSet<_> = IndividualDoor::ALL.iter().map(|d| d.name()).collect();
        assert_eq!(names.len(), IndividualDoor::ALL.len());
    }
}
