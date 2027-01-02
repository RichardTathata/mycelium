//! SWIM-style UDP failure-detector transport (WS-B M5).
//!
//! **Stages 1–2 (this module so far):** the datagram type + a compact versioned codec
//! (Stage 1), and the failure detector (Stage 2) — direct probe → `Ack`, indirect probe
//! (`PingReq` relayed through `k` random peers) on timeout, driven by [`SwimState`] and
//! the [`run_swim_prober`] loop. It is wired up only when
//! [`crate::config::GossipConfig::swim_failure_detector`] is set, so it is inert for
//! existing deployments. The symmetric membership / peer-sampling layer that flattens
//! connection fan-out (and the `Alive`/`Suspect`/`Dead` incarnation gossip) arrives in
//! Stage 3 — see `docs/plans/v2-wsb-scale-transport.md` §"M5 execution staging".
//!
//! Heartbeats move to UDP because they are loss-tolerable and connection-free: a UDP
//! datagram leaves no entry in the Docker-bridge iptables FORWARD chain / conntrack
//! table, which is the O(N²) ceiling WS-B exists to break. TCP is retained for
//! anti-entropy and Data/Signal delivery, opened on demand.
//!
//! **Liveness integration (Stage 2):** a successful probe (direct *or* indirect) refreshes
//! the peer's last-seen timestamp in the shared `peers` map — the same signal the TCP ping
//! used to provide — so the existing staleness-based eviction in the health monitor works
//! unchanged. The TCP heartbeat ping is removed at the Stage 4 cutover.

use crate::node_id::NodeId;
use crate::swim_health::SwimHealth;
use crate::swim_membership::{ApplyEffect, MemberStatus, MemberUpdate, SwimMembership};
use crate::writer::{evict_peer_writer, WriterEntry};
use ahash::AHashMap;
use serde::{Deserialize, Serialize};
use std::net::SocketAddr;
use std::sync::{
    atomic::{AtomicBool, AtomicU64, Ordering},
    Arc, Mutex,
};
use std::time::{Duration, Instant};
use tokio::{net::UdpSocket, sync::oneshot, sync::watch};
use tracing::{debug, warn};

/// The version byte before every SWIM datagram, of its own beside the TCP frames'
/// [`WIRE_VERSION`](crate::framing::WIRE_VERSION) and under the same rule for changing it. A datagram that names another
/// is dropped undecoded and counted, so a node of another version is never a member here, nor made one elsewhere by this
/// node's gossip. 2.x's was 2, of the same layout.
pub const SWIM_DATAGRAM_VERSION: u8 = 3;

/// Soft cap on the size of a SWIM datagram we emit. Kept well under a typical
/// 1500-byte path MTU so probes never fragment; the Stage 3 membership piggyback
/// budgets its gossip against this.
pub const SWIM_MAX_DATAGRAM: usize = 512;

/// A SWIM control datagram carried over UDP.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum SwimDatagram {
    /// Direct liveness probe. The receiver merges `gossip`, applies it, and replies with
    /// [`SwimDatagram::Ack`] echoing `seq` and carrying its own gossip sample.
    Ping { seq: u64, from: NodeId, gossip: Vec<MemberUpdate> },
    /// Reply to a direct `Ping` (or relayed). Carries the responder's gossip sample so
    /// membership spreads on every probe round — discovery independent of forwarding.
    Ack { seq: u64, from: NodeId, gossip: Vec<MemberUpdate> },
    /// Indirect-probe request (SWIM): `from` could not reach `target` directly and
    /// asks the receiver to `Ping` `target` on its behalf and relay the `Ack` back.
    PingReq { seq: u64, from: NodeId, target: NodeId },
    /// Relayed acknowledgement: the receiver of a `PingReq` confirms that `target`
    /// answered, so the original prober can clear its suspicion.
    PingReqAck { seq: u64, target: NodeId },
}

impl SwimDatagram {
    /// Encode as `[version byte][body]`.
    pub fn encode(&self) -> Vec<u8> {
        let mut buf = Vec::with_capacity(48);
        buf.push(SWIM_DATAGRAM_VERSION);
        match crate::serde_fixint::to_vec(self) {
            Ok(body) => buf.extend_from_slice(&body),
            Err(e) => warn!("SWIM datagram encode failed: {e}"),
        }
        buf
    }

    /// Decode a datagram, returning `None` for an empty buffer, an unknown version,
    /// or a malformed body (all of which are dropped — UDP loss is tolerable).
    pub fn decode(bytes: &[u8]) -> Option<Self> {
        let (&ver, body) = bytes.split_first()?;
        if ver != SWIM_DATAGRAM_VERSION {
            return None;
        }
        crate::serde_fixint::from_slice(body).ok()
    }
}

/// **Test-only:** the hook [`SwimState`] calls between `BecameAlive`'s removal check and its insert.
#[cfg(test)]
type TestHook = Box<dyn Fn(&NodeId) + Send + Sync>;

/// The most nodes on the table beyond the peers that are not known to be of the fleet.
const MOST_CANDIDATES: usize = 1_000;

/// What a node with `[tls]` holds of another ([`SwimState::set_member`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Standing {
    /// Its certificate record: it is of the fleet.
    Known,
    /// No record yet, and it shows a certificate that would make one on the connection that this node has dialled to it.
    Linked,
    /// Neither.
    Stranger,
    /// Such a connection stands, and what it shows is not good: for another name, ended, revoked, or a removed member's.
    Refused,
}

impl From<bool> for Standing {
    fn from(known: bool) -> Self {
        if known { Standing::Known } else { Standing::Stranger }
    }
}

/// How long a peer that is listed for its connection alone stays listed once that has gone: a connection that is made again, or the record that is on its way, finds
/// it in its place.
const LINK_GONE_FOR: Duration = Duration::from_secs(10);

type MemberCheck = Box<dyn Fn(&NodeId) -> Standing + Send + Sync>;

/// Shared SWIM transport state: the UDP socket, this node's identity, a monotonic
/// probe-sequence counter, and the table of in-flight probes awaiting an acknowledgement.
/// Held in an `Arc` and shared between the listener loop (which resolves acks) and the
/// prober loop (which registers and awaits them).
pub struct SwimState {
    socket: Arc<UdpSocket>,
    self_id: NodeId,
    seq: AtomicU64,
    /// seq → completion sender. A probe registers an entry before sending; the listener
    /// removes + fires it when the matching `Ack` / `PingReqAck` arrives.
    pending: Mutex<Pending>,
    /// The SWIM membership table (Stage 3) — the source of truth gossiped over probes.
    membership: Mutex<SwimMembership>,
    /// Shared liveness/discovery map: gossip-learned `Alive` members are inserted here
    /// (so the bounded-fan-out reconcile + prober see the full cluster), and confirmed
    /// `Dead` members are removed + their TCP writer evicted.
    peers: Arc<papaya::HashMap<NodeId, Instant>>,
    peer_writers: Arc<papaya::HashMap<NodeId, WriterEntry>>,
    /// How many membership updates to piggyback on each `Ping`/`Ack` (bounded for MTU).
    gossip_updates: usize,
    /// The forwarding fan-out watch (same channel the health monitor publishes). A member
    /// learned Alive must become *sendable* immediately — mirroring the TCP Ping arm's
    /// event-driven activation. Without this, a SWIM-learned member was sendable only
    /// after the health monitor's next tick reconcile (up to startup-jitter + interval),
    /// and an early Individual-scoped RPC response hit "no peers at all" (the mailbox_llm
    /// cold-start drop, 2026-07-21).
    peer_list_tx: tokio::sync::watch::Sender<Arc<[NodeId]>>,
    /// Fan-out resolution inputs for the bounded activation (same `resolved_fanout` as
    /// the Ping arm — activation never un-bounds the active set).
    gossip_fanout: usize,
    max_active_connections: usize,
    /// The node's removed members (closure plan C5), set once by the agent before the tasks start
    /// ([`SwimState::set_removed`]). A removed member is never probed, relayed for, or taken back
    /// into `peers` by SWIM (#801's review, F2); unset (an embed without removal) removes no one.
    removed: std::sync::OnceLock<Arc<crate::removal::RemovedSet>>,
    /// Who is of the fleet, set once by a node with `[tls]` before the tasks start ([`SwimState::set_member`]); unset, whoever
    /// answers is.
    member: std::sync::OnceLock<MemberCheck>,
    /// The peers listed while they are [`Standing::Linked`] only, each with the moment its connection was first found gone.
    linked: papaya::HashMap<NodeId, Option<Instant>>,
    /// The node's control lanes (B1), set once by the agent before the tasks start
    /// ([`SwimState::set_control_lane`]): a member confirmed `Dead` loses its lane with its data writer.
    control_lane: std::sync::OnceLock<Arc<crate::control_lane::ControlLane>>,
    /// This node's local health and the evidence of life it holds for its members (§9 O15, #868), given
    /// at construction ([`SwimState::with_health`]) so the connection read loop stamps the same watch.
    health: Arc<SwimHealth>,
    /// SWIM datagrams and membership facts refused because they name a removed member
    /// ([`SwimState::removed_refused`]).
    removed_refused: AtomicU64,
    /// The node's transport counters, set once by the agent before the tasks start ([`SwimState::set_transport_bounds`]):
    /// where a datagram of another version is counted.
    transport_bounds: std::sync::OnceLock<Arc<crate::bounds::TransportBounds>>,
    /// **Test-only:** called between `BecameAlive`'s removal check and its insert into `peers`, so a
    /// test can land a removal in that window.
    #[cfg(test)]
    test_before_insert: std::sync::OnceLock<TestHook>,
}

impl SwimState {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        socket: Arc<UdpSocket>,
        self_id: NodeId,
        peers: Arc<papaya::HashMap<NodeId, Instant>>,
        peer_writers: Arc<papaya::HashMap<NodeId, WriterEntry>>,
        gossip_updates: usize,
        peer_list_tx: tokio::sync::watch::Sender<Arc<[NodeId]>>,
        gossip_fanout: usize,
        max_active_connections: usize,
    ) -> Arc<Self> {
        Self::with_health(socket, self_id, peers, peer_writers, gossip_updates, peer_list_tx, gossip_fanout,
                          max_active_connections, Arc::default())
    }

    /// [`Self::new`] with the node's local health (§9 O15): the one the connection read loop stamps
    /// accepted frames into ([`crate::context::CoreCtx::swim_health`]). Given at construction, so no
    /// SWIM task can run on another.
    #[allow(clippy::too_many_arguments)]
    pub fn with_health(
        socket: Arc<UdpSocket>,
        self_id: NodeId,
        peers: Arc<papaya::HashMap<NodeId, Instant>>,
        peer_writers: Arc<papaya::HashMap<NodeId, WriterEntry>>,
        gossip_updates: usize,
        peer_list_tx: tokio::sync::watch::Sender<Arc<[NodeId]>>,
        gossip_fanout: usize,
        max_active_connections: usize,
        health: Arc<SwimHealth>,
    ) -> Arc<Self> {
        let membership = Mutex::new(SwimMembership::new(self_id.clone()));
        Arc::new(Self {
            socket,
            self_id,
            seq: AtomicU64::new(1),
            pending: Mutex::new(Pending::default()),
            membership,
            peers,
            peer_writers,
            gossip_updates,
            peer_list_tx,
            gossip_fanout,
            max_active_connections,
            removed: std::sync::OnceLock::new(),
            member: std::sync::OnceLock::new(),
            linked: papaya::HashMap::new(),
            control_lane: std::sync::OnceLock::new(),
            health,
            removed_refused: AtomicU64::new(0),
            transport_bounds: std::sync::OnceLock::new(),
            #[cfg(test)]
            test_before_insert: std::sync::OnceLock::new(),
        })
    }

    /// Hand SWIM the node's removed-member set (closure plan C5). Call once, before the listener
    /// and prober start; a second call is ignored.
    pub fn set_removed(&self, removed: Arc<crate::removal::RemovedSet>) {
        let _ = self.removed.set(removed);
    }

    /// Who is of the fleet, for a node with `[tls]`: a node whose certificate by the fleet's CA this node holds, or is shown on a connection of its own. A datagram carries no
    /// proof of who sent it, so a member it makes known is **a candidate only**: probed, and not among `peers`, which quorums
    /// are counted from and work and state requests are sent to, until `member` says yes. Asked when SWIM finds it alive and
    /// once a period after that. Call once, before the listener and prober start; a second call is ignored.
    pub fn set_member<S: Into<Standing>>(&self, member: impl Fn(&NodeId) -> S + Send + Sync + 'static) {
        let _ = self.member.set(Box::new(move |n| member(n).into()));
    }

    fn standing(&self, node: &NodeId) -> Standing {
        self.member.get().map_or(Standing::Known, |m| m(node))
    }

    fn is_member(&self, node: &NodeId) -> bool {
        matches!(self.standing(node), Standing::Known | Standing::Linked)
    }

    /// Whether `node` may be on the table: it is, or is known to be of the fleet, or there is room for one more candidate. Without this whoever can send a datagram
    /// could fill the memory with names.
    fn has_room_for(&self, table: &SwimMembership, node: &NodeId) -> bool {
        table.holds(node) || self.is_member(node) || table.len() < self.peers.pin().len() + MOST_CANDIDATES
    }

    /// Take into `peers` the members held alive that were candidates and are known to be of the fleet by now.
    fn admit_candidates(&self, now: Instant) {
        if self.member.get().is_none() {
            return;
        }
        self.judge_linked(now);
        let alive = self.lock_membership().alive_members();
        for node in alive {
            if !self.peers.pin().contains_key(&node) && self.is_member(&node) {
                self.apply_effect(ApplyEffect::BecameAlive(node), now);
            }
        }
    }

    /// [`Self::admit_candidates`] for one node, when its record has come ([`SwimHealth::certified`]).
    pub(crate) fn admit_if_alive(&self, node: &NodeId) {
        if self.member.get().is_none() || self.peers.pin().contains_key(node) { return; }
        let alive = self.lock_membership().alive_members().contains(node);
        if alive && self.is_member(node) {
            self.apply_effect(ApplyEffect::BecameAlive(node.clone()), crate::sim_seam::mono_instant());
        }
    }

    /// Look again at the peers that are listed for their connection alone. One whose record has come is a peer like any other. One that shows a certificate that is no longer good
    /// is a candidate again at once, and its connection is closed; one whose connection has gone, after [`LINK_GONE_FOR`].
    fn judge_linked(&self, now: Instant) {
        let linked = self.linked.pin();
        for (node, gone) in linked.iter() {
            let ended = match self.standing(node) {
                Standing::Known => { linked.remove(node); continue; }
                Standing::Linked => { linked.insert(node.clone(), None); continue; }
                Standing::Refused => true,
                Standing::Stranger => {
                    let since = gone.unwrap_or(now);
                    if gone.is_none() { linked.insert(node.clone(), Some(since)); }
                    crate::sim_seam::mono_span(&since, &now) >= LINK_GONE_FOR
                }
            };
            if !ended { continue; }
            linked.remove(node);
            self.peers.pin().remove(node);
            if self.standing(node) == Standing::Refused {
                evict_peer_writer(&self.peer_writers, node);
                if let Some(l) = self.control_lane.get() { l.evict(node); }
            }
        }
    }

    /// Hand SWIM the node's control lanes (B1). Call once, before the listener and prober start; a
    /// second call is ignored.
    pub fn set_control_lane(&self, lane: Arc<crate::control_lane::ControlLane>) {
        let _ = self.control_lane.set(lane);
    }

    /// Hand SWIM the node's transport counters. Call once, before the listener and prober start; a second call is ignored.
    pub fn set_transport_bounds(&self, bounds: Arc<crate::bounds::TransportBounds>) {
        let _ = self.transport_bounds.set(bounds);
    }

    /// Does the datagram name another version? Counts it when it does.
    fn refuse_version(&self, datagram: &[u8], src: SocketAddr) -> bool {
        let Some(&version) = datagram.first().filter(|v| **v != SWIM_DATAGRAM_VERSION) else { return false };
        if let Some(bounds) = self.transport_bounds.get() {
            bounds.refuse_wire_version(crate::bounds::WireDoor::Datagram, src, version, SWIM_DATAGRAM_VERSION);
        }
        true
    }

    /// This node's local health as a SWIM observer (§9 O15).
    pub fn health(&self) -> &SwimHealth {
        &self.health
    }

    /// How many SWIM datagrams from, and membership facts naming, a removed member were refused.
    pub fn removed_refused(&self) -> u64 {
        self.removed_refused.load(Ordering::Relaxed)
    }

    /// Is `node` a removed member? Counts the refusal when it is.
    fn refuse_removed(&self, node: &NodeId) -> bool {
        let removed = self.removed.get().is_some_and(|r| r.is_node_removed(node));
        if removed {
            self.removed_refused.fetch_add(1, Ordering::Relaxed);
            debug!(%node, "SWIM: refused a removed member");
        }
        removed
    }

    fn is_removed(&self, node: &NodeId) -> bool {
        self.removed.get().is_some_and(|r| r.is_node_removed(node))
    }

    fn lock_membership(&self) -> std::sync::MutexGuard<'_, SwimMembership> {
        self.membership.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// A gossip sample to piggyback on an outgoing datagram.
    fn gossip(&self) -> Vec<MemberUpdate> {
        self.lock_membership().gossip_sample(self.gossip_updates)
    }

    /// A gossip sample for a datagram to `target`, carrying any `Suspect`/`Dead` fact this node
    /// holds about it, so the target can refute it (#798).
    fn gossip_for(&self, target: &NodeId) -> Vec<MemberUpdate> {
        self.lock_membership().gossip_sample_for(self.gossip_updates, target)
    }

    /// Merge inbound gossip and apply each effect to the shared `peers` map. Returns the
    /// updates we must re-gossip to refute a rumour about ourselves (if any).
    fn merge_gossip(&self, updates: &[MemberUpdate]) {
        let now = crate::sim_seam::mono_instant();
        let health = self.health();
        // A `Dead` another member gossips is that member's assessment. When this node has read an
        // accepted frame from the member within its own stretched window, it keeps its own promises to
        // the member: it takes the fact as a suspicion of its own and decides on its own evidence
        // (§9 O15, the review's design decision). Without a recent frame the `Dead` is applied.
        let own_window = health.suspicion_timeout().map(|t| health.stretch(t));
        let mut effects = Vec::new();
        {
            let mut m = self.lock_membership();
            let mut changed = false;
            for u in updates {
                if !self.has_room_for(&m, &u.node) { continue; }
                let was_member = m.is_probed(&u.node);
                let held = u.status == MemberStatus::Dead
                    && u.node != self.self_id
                    && !self.is_removed(&u.node)
                    && own_window.is_some_and(|w| health.heard_recently(u.node.id_hash(), &now, w));
                let eff = if held {
                    let before = m.fact(&u.node);
                    let as_suspect = MemberUpdate { status: MemberStatus::Suspect, ..u.clone() };
                    let eff = m.apply(&as_suspect, now);
                    if m.fact(&u.node) != before {
                        health.count_gossiped_dead_held();
                    }
                    eff
                } else {
                    m.apply(u, now)
                };
                // The watched set is the members held `Alive` or `Suspect`: re-synced only when this
                // update moved a node into or out of it (#936's review, round 3: a datagram that only
                // repeats a fact costs no O(members) re-sync under this mutex). A held `Dead` keeps the
                // member in it.
                changed |= was_member != m.is_probed(&u.node);
                effects.push(eff);
            }
            // The watch follows the table: a member learned here is stamped from now, a member that
            // became `Dead` stops being (§9 O15).
            if changed {
                health.sync_watch(&m.member_hashes());
            }
        }
        for eff in effects {
            // Refuting a rumour about ourselves: another member could not hear us in time, which may
            // be our own lateness (Lifeguard counts it toward local health).
            if matches!(eff, ApplyEffect::RefutedSelf(_)) {
                health.note_late();
            }
            self.apply_effect(eff, now);
        }
    }

    /// Apply a membership effect to the shared `peers` / writer maps. `BecameAlive` is the
    /// discovery hook (a node learned only via gossip becomes probeable + forwardable);
    /// `BecameDead` removes it and closes its connection. Refutation needs no side effect
    /// here — our bumped incarnation rides out on the next gossip sample.
    fn apply_effect(&self, eff: ApplyEffect, now: Instant) {
        match eff {
            ApplyEffect::BecameAlive(node) => {
                // A removed member is not a peer, however SWIM hears of it (#801's review, F2):
                // the TCP Ping arm refuses it the same way (`connection.rs`).
                if node != self.self_id && !self.refuse_removed(&node) && self.is_member(&node) {
                    #[cfg(test)]
                    if let Some(hook) = self.test_before_insert.get() { hook(&node); }
                    // Only one that this listing adds: a peer that is listed already, as a configured one is, is not judged by its connection.
                    if !self.peers.pin().contains_key(&node) && self.standing(&node) == Standing::Linked {
                        self.linked.pin().insert(node.clone(), None);
                    }
                    self.peers.pin().get_or_insert(node.clone(), now);
                    // Re-checked after the insert (#801's confirm round, C2). A removal
                    // (`membership_ops::apply`) stores the removed set, fences, then clears `peers`;
                    // one landing between the check above and this insert has already cleared it,
                    // and nothing would ever probe the member again, so the insert would outlive the
                    // removal. This side stores `peers`, fences, then loads the set. The two `SeqCst`
                    // fences close the store-buffering litmus — each side's load missing the
                    // other's store, which acquire/release and x86 allow, and which nothing else
                    // orders here because clearing a key not yet present writes nothing — so at
                    // least one side sees the other.
                    std::sync::atomic::fence(std::sync::atomic::Ordering::SeqCst);
                    if self.refuse_removed(&node) {
                        self.peers.pin().remove(&node);
                        return;
                    }
                    // Event-driven fan-out activation — the SWIM twin of the TCP Ping
                    // arm's append. Bounded by the same resolved fan-out `k`; the health
                    // monitor remains the steady-state reconciler/evictor. Without this,
                    // an Alive member was unsendable until the next tick reconcile.
                    let known_len = self.peers.pin().len();
                    self.peer_list_tx.send_if_modified(|current| {
                        // Size the cap by everything we're acquainted with: the live map
                        // PLUS what already sits in the published set — the watch is
                        // bootstrap-seeded before those peers surface in the map. Sizing
                        // by the map alone let an early BecameAlive find k=1 already
                        // "filled" by the bootstrap seed and refuse the only LIVE member
                        // (failover client stuck on a dead primary until the first tick
                        // reconcile — CI failover_preserves_items_and_ids, 2026-07-21).
                        let sizing = known_len.max(current.len() + 1);
                        let k = crate::config::resolved_fanout(
                            self.gossip_fanout, self.max_active_connections, sizing);
                        if current.contains(&node) || current.len() >= k.max(1) {
                            return false;
                        }
                        let mut next: Vec<NodeId> = current.to_vec();
                        next.push(node.clone());
                        *current = next.into();
                        true
                    });
                }
            }
            ApplyEffect::BecameDead(node) => {
                self.linked.pin().remove(&node);
                if self.peers.pin().remove(&node).is_some() { self.health().left(&node); }
                evict_peer_writer(&self.peer_writers, &node);
                if let Some(l) = self.control_lane.get() {
                    l.evict(&node);
                }
            }
            ApplyEffect::None | ApplyEffect::RefutedSelf(_) => {}
        }
    }

    /// Record that `node` is alive (a probe/`Ack` confirmed it) and refresh its liveness
    /// timestamp for the health-monitor staleness eviction.
    fn observe_alive(&self, node: &NodeId) {
        if *node == self.self_id {
            return;
        }
        let now = crate::sim_seam::mono_instant();
        let eff = {
            let mut m = self.lock_membership();
            if !self.has_room_for(&m, node) { return; }
            let eff = m.observe_alive(node, now);
            if matches!(eff, ApplyEffect::BecameAlive(_)) {
                self.health().sync_watch(&m.member_hashes());
            }
            eff
        };
        self.apply_effect(eff, now);
        refresh(&self.peers, node);
    }

    /// Locally suspect `node` at `now` (direct + indirect probes both failed). The suspicion is
    /// recorded in the table and rides out on subsequent gossip samples; it is promoted to `Dead` by
    /// [`SwimState::tick_suspicion_in`] if no one refutes it in time. The member stays watched (§9 O15).
    pub(crate) fn suspect_at(&self, node: &NodeId, now: Instant) {
        let mut m = self.lock_membership();
        let _ = m.suspect(node, now);
        self.health().sync_watch(&m.member_hashes());
    }

    /// [`Self::tick_suspicion_in`] in a round on time.
    #[cfg(test)]
    pub(crate) fn tick_suspicion_at(&self, now: Instant, timeout: Duration) {
        self.tick_suspicion_in(now, timeout, false);
    }

    /// Promote to `Dead`, at `now`, the suspects that have outlived `timeout` stretched by this node's
    /// local health, unless a frame from the suspect was read within that window (§9 O15, #868),
    /// removing the promoted from `peers` and closing their links.
    ///
    /// In a round whose own tick ran late (`late_round`) the window is the cap's, `timeout × 4`: the
    /// score has not yet seen this lateness (it settles after the round) and the read loops may not
    /// yet have drained what the suspects sent during the stall, so this round's evidence is the
    /// least trusted there is. The cap's window keeps the stated bound (#936's review, finding 1).
    pub(crate) fn tick_suspicion_in(&self, now: Instant, timeout: Duration, late_round: bool) {
        let health = self.health();
        let window = if late_round {
            timeout.saturating_mul(crate::swim_health::LOCAL_HEALTH_MAX_MULTIPLIER)
        } else {
            health.stretch(timeout)
        };
        let (dead, held) = {
            let mut m = self.lock_membership();
            let r = m.promote_expired_suspects_unless(now, window, |node, since| {
                health.heard_within(node.id_hash(), since, &now, window)
            });
            health.sync_watch(&m.member_hashes());
            r
        };
        health.count_held(held);
        for u in dead {
            self.apply_effect(ApplyEffect::BecameDead(u.node), now);
        }
    }

    /// Members to probe: `Alive` and `Suspect` (#798; see
    /// [`SwimMembership::probe_candidates`]), never a removed member.
    fn probe_candidates(&self) -> Vec<NodeId> {
        let mut c = self.lock_membership().probe_candidates();
        c.retain(|n| !self.is_removed(n));
        c
    }

    /// Members to relay an indirect probe of `target`: `Alive` only, as SWIM picks its `k`
    /// relays among members it believes up (#801's review, F1) — a suspect is a probe target, not
    /// a relay — never `target` itself or a removed member.
    fn relay_candidates(&self, target: &NodeId) -> Vec<NodeId> {
        let mut c = self.lock_membership().alive_members();
        c.retain(|n| n != target && !self.is_removed(n));
        c
    }

    /// The bootstrap peers this node does not probe — held `Dead`, or never heard of — other
    /// than this node itself and any removed member.
    fn unprobed_bootstrap(&self, bootstrap: &[NodeId]) -> Vec<NodeId> {
        let m = self.lock_membership();
        bootstrap.iter().filter(|b| **b != self.self_id && !m.is_probed(b) && !self.is_removed(b)).cloned().collect()
    }

    fn next_seq(&self) -> u64 {
        self.seq.fetch_add(1, Ordering::Relaxed)
    }

    /// Register interest in `seq`, returning a receiver that fires when the matching
    /// acknowledgement arrives, and the guard that removes the entry when dropped — on an
    /// acknowledgement, a timeout, or the probe's future being dropped mid-flight (the prober's
    /// task aborted or its runtime shut down, a relay's spawned probe likewise — the prober's
    /// `select!` does not poll shutdown while a probe runs inside its tick arm). `seq` is drawn from a
    /// monotonic counter, so the entry the guard removes is its own.
    fn register(&self, seq: u64) -> (PendingProbe<'_>, oneshot::Receiver<()>) {
        let (tx, rx) = oneshot::channel();
        self.pending.lock().unwrap_or_else(|e| e.into_inner()).waiting.insert(seq, tx);
        (PendingProbe { state: self, seq }, rx)
    }

    /// Resolve a pending probe (an `Ack`/`PingReqAck` arrived): whether a probe was waiting for it, its
    /// probe had already timed out (the answer is late), or the `seq` is unknown — a duplicate of an
    /// answer already taken, a `seq` too old to remember, or one this node never sent.
    fn resolve(&self, seq: u64) -> Resolution {
        let mut p = self.pending.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(tx) = p.waiting.remove(&seq) {
            // The receiver is gone only when the probe's timeout fired and its guard has not yet run.
            return if tx.send(()).is_ok() { Resolution::Waiting } else { Resolution::Expired };
        }
        if let Some(i) = p.expired.iter().position(|s| *s == seq) {
            p.expired.remove(i);
            return Resolution::Expired;
        }
        Resolution::Unknown
    }


    /// Direct probe: `Ping` the target and wait up to `timeout` for its `Ack`.
    /// Returns `true` iff the target acknowledged.
    pub async fn probe_direct(&self, target: SocketAddr, timeout: Duration) -> bool {
        self.probe_with(target, self.gossip(), timeout).await
    }

    /// Direct probe of a member: as [`Self::probe_direct`], with the `Ping`'s gossip carrying
    /// this node's `Suspect`/`Dead` fact about `target`, so a suspected or dead-declared node that
    /// is in fact up (a restart) hears it and refutes it in its `Ack` (#798).
    pub async fn probe_member(&self, target: &NodeId, timeout: Duration) -> bool {
        self.probe_with(probe_addr(target), self.gossip_for(target), timeout).await
    }

    async fn probe_with(&self, target: SocketAddr, gossip: Vec<MemberUpdate>, timeout: Duration) -> bool {
        self.probe_timed(target, gossip, timeout, Duration::MAX).await.acked
    }

    /// A direct probe that also says whether this node's own timer ran late (§9 O15): the probe timed
    /// out, and its timeout fired more than `slack` after it was due.
    async fn probe_timed(&self, target: SocketAddr, gossip: Vec<MemberUpdate>, timeout: Duration, slack: Duration) -> Probed {
        let seq = self.next_seq();
        let (_pending, rx) = self.register(seq);
        let ping = SwimDatagram::Ping {
            seq,
            from: self.self_id.clone(),
            gossip,
        }
        .encode();
        let started = crate::sim_seam::mono_instant();
        if self.socket.send_to(&ping, target).await.is_err() {
            return Probed::default();
        }
        await_ack(rx, timeout, slack, &started).await
    }

    /// Indirect probe: ask each `relay` to probe `target` on our behalf (`PingReq`) and
    /// wait up to `timeout` for the first relayed `PingReqAck`. Returns `true` iff any
    /// relay confirmed the target is alive.
    pub async fn probe_indirect(
        &self,
        target: &NodeId,
        relays: &[SocketAddr],
        timeout: Duration,
    ) -> bool {
        self.probe_indirect_timed(target, relays, timeout, Duration::MAX).await.acked
    }

    /// [`Self::probe_indirect`], also saying whether this node's own timer ran late (see
    /// [`Self::probe_timed`]).
    async fn probe_indirect_timed(&self, target: &NodeId, relays: &[SocketAddr], timeout: Duration, slack: Duration) -> Probed {
        if relays.is_empty() {
            return Probed::default();
        }
        let seq = self.next_seq();
        let (_pending, rx) = self.register(seq);
        let req = SwimDatagram::PingReq {
            seq,
            from: self.self_id.clone(),
            target: target.clone(),
        }
        .encode();
        let started = crate::sim_seam::mono_instant();
        let mut sent = false;
        for relay in relays {
            if self.socket.send_to(&req, *relay).await.is_ok() {
                sent = true;
            }
        }
        if !sent {
            return Probed::default();
        }
        await_ack(rx, timeout, slack, &started).await
    }
}

/// What a probe found: whether it was acknowledged, and whether this node's own timer fired late.
#[derive(Debug, Default, Clone, Copy)]
struct Probed {
    acked: bool,
    late:  bool,
}

/// Wait up to `timeout` (counted from `started`) for a probe's acknowledgement. On a timeout, the
/// probe was late if the timer fired more than `slack` after it was due (§9 O15).
async fn await_ack(rx: oneshot::Receiver<()>, timeout: Duration, slack: Duration, started: &Instant) -> Probed {
    match tokio::time::timeout(timeout, rx).await {
        Ok(r) => Probed { acked: r.is_ok(), late: false },
        Err(_) => Probed { acked: false, late: SwimHealth::ran_late(crate::sim_seam::mono_elapsed(started), timeout, slack) },
    }
}

/// How many timed-out probes' `seq`s are remembered, so a late answer to one counts once.
const EXPIRED_REMEMBERED: usize = 64;

/// The probes waiting for an answer, and the `seq`s of the last [`EXPIRED_REMEMBERED`] that timed
/// out unanswered. One mutex for both (the lock-order table's `SwimState::pending` row).
#[derive(Default)]
struct Pending {
    waiting: AHashMap<u64, oneshot::Sender<()>>,
    expired: std::collections::VecDeque<u64>,
}

/// What an answer's `seq` resolved (see [`SwimState::resolve`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Resolution {
    Waiting,
    Expired,
    Unknown,
}

/// A probe's claim on its `seq` in [`SwimState::pending`], removed when dropped (see [`SwimState::register`]).
struct PendingProbe<'a> {
    state: &'a SwimState,
    seq:   u64,
}

impl Drop for PendingProbe<'_> {
    fn drop(&mut self) {
        let mut p = self.state.pending.lock().unwrap_or_else(|e| e.into_inner());
        // Still waiting: the probe timed out (or was dropped) unanswered. Remember its `seq`, so an
        // answer that comes after is told apart from a duplicate or a stranger (§9 O15).
        if p.waiting.remove(&self.seq).is_some() {
            if p.expired.len() >= EXPIRED_REMEMBERED {
                p.expired.pop_front();
            }
            p.expired.push_back(self.seq);
        }
    }
}

/// UDP listener: decodes inbound datagrams and drives the SWIM control plane.
///
/// - `Ping` → reply `Ack` (reflector).
/// - `PingReq` → relay: probe `target` directly on the requester's behalf, and on its
///   `Ack` send `PingReqAck` back to the requester (spawned so the recv loop never
///   blocks on the relayed probe).
/// - `Ack` → resolve the matching direct probe.
/// - `PingReqAck` → resolve the matching indirect probe.
///
/// Runs until shutdown. `probe_timeout` bounds the relayed direct probe.
pub async fn run_swim_listener(
    state: Arc<SwimState>,
    shutdown_tx: Arc<watch::Sender<bool>>,
    alive: Arc<AtomicBool>,
    probe_timeout: Duration,
) {
    alive.store(true, Ordering::Relaxed);
    let mut shutdown_rx = shutdown_tx.subscribe();
    let mut buf = vec![0u8; 2048];
    loop {
        tokio::select! {
            r = state.socket.recv_from(&mut buf) => {
                let (n, src) = match r {
                    Ok(v) => v,
                    Err(e) => { warn!("SWIM recv_from error: {e}"); continue; }
                };
                if state.refuse_version(&buf[..n], src) { continue; }
                let Some(dg) = SwimDatagram::decode(&buf[..n]) else {
                    if let Some(bounds) = state.transport_bounds.get() {
                        bounds.note_unreadable(crate::bounds::WireDoor::Datagram, src, &"undecodable");
                    }
                    continue;
                };
                handle_datagram(&state, dg, src, probe_timeout).await;
            }
            // `changed()` (not `wait_for`) avoids holding a !Send watch guard across the
            // await; shutdown is monotonic false→true, so any change means stop.
            // The state, not a change of it; the block lets its guard go before the arm runs.
            _ = async { let _ = shutdown_rx.wait_for(|v| *v).await; } => break,
        }
    }
    alive.store(false, Ordering::Relaxed);
}

/// What the listener does with one decoded datagram from `src` (split out of [`run_swim_listener`]
/// so a test can hand it one).
async fn handle_datagram(state: &Arc<SwimState>, dg: SwimDatagram, src: SocketAddr, probe_timeout: Duration) {
    if state.health().is_stopping() { return; }
    match dg {
        // A removed member's datagrams are dropped, as its TCP frames are (closure plan
        // C5; #801's review, F2): not answered, not merged, not relayed for.
        SwimDatagram::Ping { from, .. } | SwimDatagram::Ack { from, .. } | SwimDatagram::PingReq { from, .. }
            if state.refuse_removed(&from) => {}
        SwimDatagram::PingReq { target, .. } if state.refuse_removed(&target) => {}
        SwimDatagram::Ping { seq, from, gossip } => {
            state.merge_gossip(&gossip);
            // The pinging peer is alive (we just heard from it).
            state.observe_alive(&from);
            let ack = SwimDatagram::Ack {
                seq,
                from: state.self_id.clone(),
                gossip: state.gossip(),
            }
            .encode();
            if let Err(e) = state.socket.send_to(&ack, src).await {
                debug!(%src, "SWIM Ack send failed: {e}");
            }
        }
        SwimDatagram::Ack { seq, from, gossip } => {
            state.merge_gossip(&gossip);
            state.observe_alive(&from);
            // An answer to a probe that had already timed out: this node, or its path to the peer,
            // was slow (§9 O15, Lifeguard). A duplicate, or a `seq` this node never sent or no longer
            // remembers, is not counted.
            if state.resolve(seq) == Resolution::Expired {
                state.health().note_late();
            }
        }
        // Not counted when unmatched: every relay that reached the target answers, and
        // only the first finds the probe waiting.
        SwimDatagram::PingReqAck { seq, .. } => { let _ = state.resolve(seq); }
        SwimDatagram::PingReq { seq, from: _, target } => {
            // Relay: probe the target ourselves; if it answers, tell the
            // requester (reply to `src`, the datagram's origin). Spawned so a
            // slow/dead target cannot stall the recv loop.
            let state = Arc::clone(state);
            tokio::spawn(async move {
                // It holds the socket, and with it the port: it ends when the node stops.
                let alive = tokio::select! { a = state.probe_member(&target, probe_timeout) => a, _ = state.health().until_stopped() => false };
                if alive {
                    let ack = SwimDatagram::PingReqAck { seq, target }.encode();
                    let _ = state.socket.send_to(&ack, src).await;
                }
            });
        }
    }
}

/// Compute the UDP probe address for a peer. Peers advertise their gossip TCP address
/// (`NodeId`); under the same-port SWIM convention the UDP port equals that TCP port.
fn probe_addr(peer: &NodeId) -> SocketAddr {
    peer.to_socket_addr()
}

/// The SWIM prober loop. Every protocol period it (1) promotes expired suspects to
/// `Dead`, then (2) picks a random member and probes it (direct → indirect on timeout).
/// A successful probe records the member `Alive` (and refreshes its liveness timestamp);
/// a member that answers neither probe is marked `Suspect`, which gossips out and, if not
/// refuted within `suspicion_timeout`, is promoted to `Dead` and evicted. Membership
/// learned via the gossip piggyback (not just direct contact) makes discovery — and the
/// resulting de-pinning of well-known seeds — independent of the bounded forwarding set.
/// Runs until shutdown.
#[allow(clippy::too_many_arguments)]
pub async fn run_swim_prober(
    state: Arc<SwimState>,
    bootstrap: Arc<[NodeId]>,
    shutdown_tx: Arc<watch::Sender<bool>>,
    alive: Arc<AtomicBool>,
    interval: Duration,
    probe_timeout: Duration,
    indirect_k: usize,
    suspicion_timeout: Duration,
) {
    alive.store(true, Ordering::Relaxed);
    // The window a gossiped `Dead` is judged against (§9 O15).
    state.health().set_suspicion_timeout(suspicion_timeout);
    let mut shutdown_rx = shutdown_tx.subscribe();
    // `.max(1ms)`: `tokio::time::interval(Duration::ZERO)` PANICS ("period must be non-zero"), and
    // this task is spawned fire-and-forget, so a zero `swim_probe_interval_ms` (env-settable, and NOT
    // caught by `validate()` before the pass-4 fix) aborts the whole node under the release
    // `panic="abort"` profile. Defense-in-depth mirroring the GC/health tickers (audit 2026-07-15 pass 4).
    // Through the timer seam (item 6); the 1 ms floor stays, the seam wraps the same interval.
    let period = interval.max(Duration::from_millis(1));
    let mut ticker = crate::sim_seam::interval_ms(
        "swim/probe",
        period.as_millis() as u64,
        tokio::time::MissedTickBehavior::Skip,
    );
    // Rejoin (#798): once every suspicion window, counted in protocol periods (a count, not a
    // clock), probe one bootstrap peer this node does not probe — one it holds `Dead`, or has not
    // heard of. A bootstrap peer that restarted after it was declared dead, and has no bootstrap
    // peers of its own (a seed), starts with an empty table: without this nobody would contact it
    // again, and the cluster would stay partitioned from it for good.
    let rejoin_every = (suspicion_timeout.as_millis() / period.as_millis()).max(1) as u64;
    let mut ticks: u64 = 0;
    // Local health (§9 O15, #868): a timer of this node's that fires more than half a probe timeout
    // after it was due is evidence about this node, not about the member it probes.
    let slack = probe_timeout / 2;
    let mut round_ended: Option<Instant> = None;
    loop {
        tokio::select! {
            biased;
            // The state, not a change of it; the block lets its guard go before the arm runs.
            _ = async { let _ = shutdown_rx.wait_for(|v| *v).await; } => break,
            _ = ticker.tick() => {
                ticks = ticks.wrapping_add(1);
                let round = ProberRound {
                    bootstrap: &bootstrap, period, probe_timeout, indirect_k, suspicion_timeout, slack, rejoin_every, ticks,
                    previous_end: round_ended.as_ref(),
                    clock: &crate::sim_seam::mono_instant,
                };
                let late = prober_round(&state, round).await;
                state.health().settle_round(late);
                round_ended = Some(crate::sim_seam::mono_instant());
            }
        }
    }
    alive.store(false, Ordering::Relaxed);
}

/// One protocol period's settings, for [`prober_round`].
struct ProberRound<'a> {
    bootstrap:         &'a [NodeId],
    period:            Duration,
    probe_timeout:     Duration,
    indirect_k:        usize,
    suspicion_timeout: Duration,
    slack:             Duration,
    rejoin_every:      u64,
    ticks:             u64,
    /// When the previous round ended (`None` before the first).
    previous_end:      Option<&'a Instant>,
    /// Where the round reads the time its decisions are made at — lateness, promotion, suspicion:
    /// `sim_seam::mono_instant` in production; a test hands a counted clock, so the bound is checked
    /// in round time, not against a starved runner's wall clock (#936's review, round 3).
    clock:             &'a (dyn Fn() -> Instant + Sync),
}

/// One protocol period of [`run_swim_prober`]: promote expired suspects, then probe one member
/// (direct, then indirect), the probe timeout stretched by this node's local health. Returns whether
/// this round saw this node run late: its tick, or one of its probe timers.
async fn prober_round(state: &Arc<SwimState>, r: ProberRound<'_>) -> bool {
    if state.health().is_stopping() { return false; }
    // Measured first, before any promotion (#936's review, finding 1): the tick is due at most one
    // period after the previous round ended (`Skip`: a round longer than the period moves the next
    // tick to the next one due, never further). Read only when this node knows anyone: a node alone
    // has no evidence to discount, and its recorded runs take no extra clock read.
    let anyone = !state.probe_candidates().is_empty() || r.bootstrap.iter().any(|b| !state.is_removed(b));
    let now = (r.clock)();
    let tick_late = anyone
        && r.previous_end.is_some_and(|e| SwimHealth::ran_late(crate::sim_seam::mono_span(e, &now), r.period, r.slack));
    if tick_late {
        // Woken after a stall: let the read loops run first, so what the suspects sent meanwhile is
        // stamped before anyone is judged.
        tokio::task::yield_now().await;
    }
    state.tick_suspicion_in(now, r.suspicion_timeout, tick_late);
    state.admit_candidates(now);
    let probe_timeout = state.health().stretch(r.probe_timeout);

    // Probe candidates: alive and suspected members (#798), falling back to
    // bootstrap peers while the table is still empty (join — we have no gossip yet).
    let mut members = state.probe_candidates();
    if !members.is_empty() && r.ticks.is_multiple_of(r.rejoin_every) {
        let unprobed = state.unprobed_bootstrap(r.bootstrap);
        if !unprobed.is_empty() {
            // In turn, not at random: no RNG draw, and every one is reached. Spawned,
            // as a relay's probe is, so a dead peer's timeout never stretches this tick
            // past the period (#801's review, F6).
            let b = unprobed[((r.ticks / r.rejoin_every) % unprobed.len() as u64) as usize].clone();
            let state = Arc::clone(state);
            tokio::spawn(async move {
                let alive = tokio::select! { a = state.probe_member(&b, probe_timeout) => a, _ = state.health().until_stopped() => false };
                if alive {
                    state.observe_alive(&b);
                }
            });
        }
    }
    let joining = members.is_empty();
    if joining {
        members = r.bootstrap.iter().filter(|b| !state.is_removed(b)).cloned().collect();
    }
    if members.is_empty() {
        // Not `false`: a round whose own tick was late says so even when promotion emptied the table.
        return tick_late;
    }
    let target = members[fastrand::usize(..members.len())].clone();

    let direct = state.probe_timed(probe_addr(&target), state.gossip_for(&target), probe_timeout, r.slack).await;
    if direct.acked {
        state.observe_alive(&target);
        return tick_late;
    }
    // Direct probe failed — ask k random *other* members, believed up, to probe
    // indirectly (while joining, the other bootstrap peers).
    let relays: Vec<SocketAddr> = {
        let mut others: Vec<NodeId> = if joining {
            members.iter().filter(|p| **p != target).cloned().collect()
        } else {
            state.relay_candidates(&target)
        };
        fastrand::shuffle(&mut others);
        others.iter().take(r.indirect_k).map(probe_addr).collect()
    };
    let indirect = state.probe_indirect_timed(&target, &relays, probe_timeout, r.slack).await;
    if indirect.acked {
        state.observe_alive(&target);
    } else {
        state.suspect_at(&target, (r.clock)());
    }
    tick_late || direct.late || indirect.late
}

/// Refresh a peer's last-seen timestamp to now, only if it is still present (do not
/// resurrect a peer the eviction path just removed — retry-safe `compute`).
fn refresh(peers: &papaya::HashMap<NodeId, Instant>, peer: &NodeId) {
    let now = crate::sim_seam::mono_instant();
    peers.pin().compute(peer.clone(), |existing| match existing {
        Some(_) => papaya::Operation::Insert(now),
        None => papaya::Operation::Abort(()),
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::swim_membership::MemberStatus;

    fn id(p: u16) -> NodeId { NodeId::new("127.0.0.1", p).unwrap() }
    fn upd(p: u16) -> MemberUpdate { MemberUpdate { node: id(p), incarnation: 0, status: MemberStatus::Alive } }

    /// The bootstrap-seeded-watch trap (CI `failover_preserves_items_and_ids`,
    /// 2026-07-21): the forwarding watch already holds a bootstrap entry that has not
    /// yet surfaced in the peers map. An early `BecameAlive` must still activate the
    /// live member — sizing the fan-out cap by the map alone found k=1 already
    /// "filled" by the seed and refused the only live peer, leaving the node sending
    /// to a dead primary until the first tick reconcile.
    #[tokio::test]
    async fn became_alive_activates_despite_bootstrap_seeded_watch() {
        let socket = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
        let port = socket.local_addr().unwrap().port();
        let me = NodeId::new("127.0.0.1", port).unwrap();
        let peers = Arc::new(papaya::HashMap::new());
        let writers = Arc::new(papaya::HashMap::new());
        let bootstrap = id(9101);
        let live = id(9102);
        let (plt, rx) = watch::channel::<Arc<[NodeId]>>(vec![bootstrap.clone()].into());
        let state = SwimState::new(socket, me, Arc::clone(&peers), writers, 6, plt, 0, 0);
        state.apply_effect(ApplyEffect::BecameAlive(live.clone()), Instant::now());
        let published = rx.borrow().clone();
        assert!(published.contains(&live),
            "BecameAlive must activate the live member even with a bootstrap-seeded watch");
        assert!(published.contains(&bootstrap), "activation appends, never replaces");
    }

    /// **The bytes of every datagram**, whole as they cross, written and read.
    #[test]
    fn every_datagram_is_the_pinned_bytes() {
        let told = |p, incarnation, status| MemberUpdate { node: id(p), incarnation, status };
        let gossip = vec![told(8003, 0, MemberStatus::Alive), told(8004, 2, MemberStatus::Suspect), told(8005, 3, MemberStatus::Dead)];
        let sent = [
            ("ping", SwimDatagram::Ping { seq: 7, from: id(8000), gossip }),
            ("ack", SwimDatagram::Ack { seq: 7, from: id(8001), gossip: vec![] }),
            ("ping-req", SwimDatagram::PingReq { seq: 42, from: id(8000), target: id(8002) }),
            ("ping-req-ack", SwimDatagram::PingReqAck { seq: 42, target: id(8002) }),
        ];
        // A variant added to the enum stops compiling here until it is pinned.
        for (_, dg) in &sent {
            match dg {
                SwimDatagram::Ping { .. } | SwimDatagram::Ack { .. } | SwimDatagram::PingReq { .. } | SwimDatagram::PingReqAck { .. } => {}
            }
        }
        let pinned = crate::wire_fixture::read(crate::wire_fixture::THIS_RELEASE, "datagram/");
        assert_eq!(sent.iter().map(|(n, dg)| (n.to_string(), dg.encode())).collect::<Vec<_>>(), pinned);
        for ((name, dg), (_, bytes)) in sent.iter().zip(&pinned) {
            assert_eq!(SwimDatagram::decode(bytes).as_ref(), Some(dg), "{name}");
        }
    }

    #[test]
    fn datagram_round_trips_all_variants() {
        let cases = [
            SwimDatagram::Ping { seq: 7, from: id(8000), gossip: vec![upd(8003), upd(8004)] },
            SwimDatagram::Ack { seq: 7, from: id(8001), gossip: vec![] },
            SwimDatagram::PingReq { seq: 42, from: id(8000), target: id(8002) },
            SwimDatagram::PingReqAck { seq: 42, target: id(8002) },
        ];
        for dg in cases {
            let encoded = dg.encode();
            assert_eq!(encoded[0], SWIM_DATAGRAM_VERSION, "version byte prefixed");
            assert!(encoded.len() <= SWIM_MAX_DATAGRAM, "stays under the MTU budget");
            assert_eq!(SwimDatagram::decode(&encoded), Some(dg));
        }
    }

    #[test]
    fn decode_rejects_empty_unknown_version_and_garbage() {
        assert_eq!(SwimDatagram::decode(&[]), None);
        // Unknown version byte.
        let mut bad = SwimDatagram::Ping { seq: 1, from: id(8000), gossip: vec![] }.encode();
        bad[0] = SWIM_DATAGRAM_VERSION.wrapping_add(1);
        assert_eq!(SwimDatagram::decode(&bad), None);
        // Right version, garbage body.
        assert_eq!(SwimDatagram::decode(&[SWIM_DATAGRAM_VERSION, 0xFF, 0xFF, 0xFF]), None);
    }

    const PT: Duration = Duration::from_millis(500);

    /// Spin up a live SWIM node (socket + state + running listener) on an ephemeral
    /// port, returning its state, identity, shutdown handle, and its `peers` map.
    async fn spawn_node() -> (Arc<SwimState>, NodeId, Arc<watch::Sender<bool>>, Arc<papaya::HashMap<NodeId, Instant>>) {
        spawn_node_gossiping(6).await
    }

    /// [`spawn_node`] with `gossip_updates` slots per datagram.
    async fn spawn_node_gossiping(gossip_updates: usize) -> (Arc<SwimState>, NodeId, Arc<watch::Sender<bool>>, Arc<papaya::HashMap<NodeId, Instant>>) {
        let socket = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
        let port = socket.local_addr().unwrap().port();
        let node = NodeId::new("127.0.0.1", port).unwrap();
        let peers = Arc::new(papaya::HashMap::new());
        let writers = Arc::new(papaya::HashMap::new());
        let (peer_list_tx, _) = watch::channel::<Arc<[NodeId]>>(Vec::new().into());
        let state = SwimState::new(Arc::clone(&socket), node.clone(), Arc::clone(&peers), writers, gossip_updates,
                                   peer_list_tx, 0, 0);
        let (sh, _) = watch::channel(false);
        let sh = Arc::new(sh);
        let alive = Arc::new(AtomicBool::new(false));
        tokio::spawn(run_swim_listener(Arc::clone(&state), Arc::clone(&sh), alive, PT));
        (state, node, sh, peers)
    }

    /// A `NodeId` that never answers a probe, for as long as the returned socket lives: bound and never read. Not a
    /// socket bound and dropped (#897): once released, the port is any other socket's to take, and a live SWIM
    /// listener there would answer the "dead" node's probes.
    async fn dead_node() -> (UdpSocket, NodeId) {
        let s = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let port = s.local_addr().unwrap().port();
        (s, NodeId::new("127.0.0.1", port).unwrap())
    }

    #[tokio::test]
    async fn direct_probe_succeeds_against_live_peer_and_times_out_against_dead() {
        let (a, _aid, _ash, _ap) = spawn_node().await;
        let (_b, bid, _bsh, _bp) = spawn_node().await;
        assert!(a.probe_direct(probe_addr(&bid), PT).await, "live peer acks");

        let (_hold, dead) = dead_node().await;
        assert!(!a.probe_direct(probe_addr(&dead), Duration::from_millis(300)).await,
            "dead target times out");
        // No pending state should leak after either probe.
        assert!(a.pending.lock().unwrap().waiting.is_empty());
    }

    /// **A probe dropped mid-flight leaves nothing pending.** A probe is dropped mid-flight when the prober's task is
    /// aborted or its runtime shuts down, and a relay's spawned probe likewise; the entry was removed only after the wait returned, so a
    /// dropped probe left its `seq` in `pending` for the life of the state.
    #[tokio::test]
    async fn a_probe_dropped_mid_flight_leaves_nothing_pending() {
        let (a, _aid, _ash, _ap) = spawn_node().await;
        let (_hold, dead) = dead_node().await;
        let probe = a.probe_direct(probe_addr(&dead), Duration::from_secs(30));
        assert!(tokio::time::timeout(Duration::from_millis(100), probe).await.is_err(), "the probe was dropped first");
        let (_r, rid, _rsh, _rp) = spawn_node().await;
        let relays = [probe_addr(&rid)];
        let probe = a.probe_indirect(&dead, &relays, Duration::from_secs(30));
        assert!(tokio::time::timeout(Duration::from_millis(100), probe).await.is_err(), "the probe was dropped first");
        assert!(a.pending.lock().unwrap().waiting.is_empty(), "a dropped probe is no longer pending");
    }

    #[tokio::test]
    async fn indirect_probe_succeeds_via_relay() {
        let (a, _aid, _ash, _ap) = spawn_node().await;
        let (_r, rid, _rsh, _rp) = spawn_node().await; // relay
        let (_c, cid, _csh, _cp) = spawn_node().await; // live target
        // A reaches C only by asking R to probe on its behalf.
        assert!(
            a.probe_indirect(&cid, &[probe_addr(&rid)], PT).await,
            "relay confirms the live target"
        );
        assert!(a.pending.lock().unwrap().waiting.is_empty());
    }

    #[tokio::test]
    async fn indirect_probe_fails_when_target_is_dead() {
        let (a, _aid, _ash, _ap) = spawn_node().await;
        let (_r, rid, _rsh, _rp) = spawn_node().await; // relay is alive…
        let (_hold, dead) = dead_node().await; // …but the target is not
        assert!(
            !a.probe_indirect(&dead, &[probe_addr(&rid)], Duration::from_millis(400)).await,
            "no relay can confirm a dead target"
        );
    }

    #[tokio::test]
    async fn indirect_probe_with_no_relays_is_false() {
        let (a, _aid, _ash, _ap) = spawn_node().await;
        let (_hold, dead) = dead_node().await;
        assert!(!a.probe_indirect(&dead, &[], PT).await);
    }

    #[tokio::test]
    async fn gossip_spreads_membership_for_discovery() {
        // The Stage-3 property: B learns about C purely from A's gossip, without ever
        // probing C — discovery decoupled from direct contact / the forwarding set.
        let (a, _aid, _ash, _ap) = spawn_node().await;
        let (_b, bid, _bsh, b_peers) = spawn_node().await;
        let cid = id(60123); // a node A "knows" but B has never contacted

        // Seed A's membership with C as alive, then have A probe B (carrying gossip).
        a.lock_membership().apply(
            &MemberUpdate { node: cid.clone(), incarnation: 0, status: MemberStatus::Alive },
            Instant::now(),
        );
        assert!(a.probe_direct(probe_addr(&bid), PT).await, "A reaches B");

        // B should have learned C from A's piggybacked gossip and inserted it into peers.
        // (Allow a brief moment for the listener to process the Ping.)
        let mut found = false;
        for _ in 0..20 {
            if b_peers.pin().contains_key(&cid) { found = true; break; }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert!(found, "B discovered C via gossip without probing it");
    }

    /// **A node that SWIM makes known is a candidate until it is known to be of the fleet**: alive in the table and not among the
    /// peers; a peer one period after the check says yes, and not before. Seen failing first: it was a peer at once.
    #[tokio::test]
    async fn a_node_learned_by_datagram_is_no_peer_until_it_is_known_to_be_a_member() {
        let (a, _aid, _ash, a_peers) = spawn_node().await;
        let (_b, bid, _bsh, _bp) = spawn_node().await;
        let known = Arc::new(AtomicBool::new(false));
        let check = Arc::clone(&known);
        a.set_member(move |_| check.load(Ordering::SeqCst));
        assert!(a.probe_direct(probe_addr(&bid), PT).await);
        a.observe_alive(&bid);
        let now = Instant::now();
        a.admit_candidates(now);
        assert!(a.lock_membership().alive_members().contains(&bid), "SWIM holds it alive");
        assert!(a_peers.pin().is_empty() && a.peer_list_tx.borrow().is_empty(), "and it is no peer");
        known.store(true, Ordering::SeqCst);
        a.observe_alive(&bid);
        assert!(a_peers.pin().is_empty(), "a member held alive changes nothing by being alive");
        a.admit_candidates(now);
        assert!(a_peers.pin().contains_key(&bid) && a.peer_list_tx.borrow().contains(&bid));
    }

    /// **A candidate is listed when its record has been judged, before any tick.** One that SWIM does not hold alive is not.
    #[tokio::test]
    async fn a_candidate_is_listed_when_its_record_has_come() {
        let (a, _aid, _ash, peers) = spawn_node().await;
        let known = Arc::new(AtomicBool::new(false));
        let check = Arc::clone(&known);
        a.set_member(move |_| check.load(Ordering::SeqCst));
        a.health().set_table(&a);
        let [b, c] = [9, 10].map(|p| NodeId::new("127.9.9.9", p).unwrap());
        a.observe_alive(&b);
        a.health().certified(&b);
        assert!(!peers.pin().contains_key(&b), "not of the fleet yet");
        known.store(true, Ordering::SeqCst);
        a.health().certified(&b);
        a.health().certified(&c);
        assert!(peers.pin().contains_key(&b) && !peers.pin().contains_key(&c));

        // Nor is a removed member, whatever record of it comes.
        let (d, removed) = (NodeId::new("127.9.9.9", 11).unwrap(), Arc::new(crate::removal::RemovedSet::default()));
        known.store(false, Ordering::SeqCst);
        a.set_removed(Arc::clone(&removed));
        a.observe_alive(&d);
        removed.remove(&d, []);
        known.store(true, Ordering::SeqCst);
        a.health().certified(&d);
        assert!(!peers.pin().contains_key(&d));
    }

    /// **A peer that is listed for its connection alone**: it stays while that stands, and for ten seconds after, so it does not come and go while its record is on its way; then
    /// it is a candidate again. What its connection shows being no longer good ends it at once. Its record makes it a peer like any other.
    #[tokio::test]
    async fn a_peer_listed_for_its_connection_goes_with_it_and_not_at_once() {
        let (a, _aid, _ash, peers) = spawn_node().await;
        let says = Arc::new(parking_lot::Mutex::new(Standing::Linked));
        let check = Arc::clone(&says);
        a.set_member(move |_| *check.lock());
        let (b, start) = (NodeId::new("127.9.9.9", 9).unwrap(), Instant::now());
        let at = |s: u64| start + Duration::from_secs(s);
        let listed = || peers.pin().contains_key(&b);
        a.observe_alive(&b);
        a.admit_candidates(at(0));
        assert!(listed(), "its connection names it");
        for (then, from, until) in [(Standing::Stranger, 1, 10), (Standing::Linked, 11, 40), (Standing::Stranger, 41, 50)] {
            *says.lock() = then;
            for s in from..=until { a.admit_candidates(at(s)); assert!(listed(), "{then:?} at {s} s"); }
        }
        a.admit_candidates(at(51));
        assert!(!listed(), "ten seconds without");
        *says.lock() = Standing::Linked;
        a.admit_candidates(at(52));
        assert!(listed(), "and back with the connection");
        *says.lock() = Standing::Refused;
        a.admit_candidates(at(53));
        assert!(!listed(), "what it shows is no longer good: at once");
        *says.lock() = Standing::Linked;
        a.admit_candidates(at(54));
        *says.lock() = Standing::Known;
        a.admit_candidates(at(55));
        *says.lock() = Standing::Stranger;
        for s in 56..100 { a.admit_candidates(at(s)); }
        assert!(listed(), "its record had come: the connection no longer matters");

        // One that was listed before, as a configured peer is, is not judged by its connection.
        let c = NodeId::new("127.9.9.8", 9).unwrap();
        peers.pin().insert(c.clone(), at(100));
        *says.lock() = Standing::Linked;
        a.observe_alive(&c);
        *says.lock() = Standing::Stranger;
        for s in 101..120 { a.admit_candidates(at(s)); }
        assert!(peers.pin().contains_key(&c), "listed by other means");
    }

    /// **Names that nobody vouches for do not fill the table**, and one of the fleet is taken when it is full.
    #[tokio::test]
    async fn candidates_are_bounded_and_a_member_is_taken_past_the_bound() {
        let (a, _aid, _ash, _ap) = spawn_node().await;
        let member = NodeId::new("127.9.9.9", 9).unwrap();
        let known = member.clone();
        a.set_member(move |n| *n == known);
        let rumour = |node: NodeId| MemberUpdate { node, incarnation: 0, status: MemberStatus::Alive };
        let names: Vec<MemberUpdate> = (0..MOST_CANDIDATES + 500).map(|n| rumour(NodeId::new(&format!("127.1.{}.{}", n / 250, n % 250 + 1), 7).unwrap())).collect();
        a.merge_gossip(&names);
        assert_eq!(a.lock_membership().len(), MOST_CANDIDATES);
        a.observe_alive(&names.last().unwrap().node);
        assert_eq!(a.lock_membership().len(), MOST_CANDIDATES, "nor by a datagram of its own");
        a.merge_gossip(&[rumour(member.clone())]);
        assert!(a.lock_membership().holds(&member) && a.peers.pin().contains_key(&member));
    }

    /// Start `state`'s prober with fast timings (period 50 ms, probe timeout 100 ms, suspicion
    /// `suspicion`), stopped by `sh`.
    fn start_prober(state: &Arc<SwimState>, bootstrap: Vec<NodeId>, sh: &Arc<watch::Sender<bool>>, suspicion: Duration) {
        tokio::spawn(run_swim_prober(
            Arc::clone(state), bootstrap.into(), Arc::clone(sh), Arc::new(AtomicBool::new(false)),
            Duration::from_millis(50), Duration::from_millis(100), 1, suspicion,
        ));
    }

    /// Polls `cond` every 25 ms for up to `within`.
    async fn eventually(within: Duration, mut cond: impl FnMut() -> bool) -> bool {
        let deadline = tokio::time::Instant::now() + within;
        while tokio::time::Instant::now() < deadline {
            if cond() { return true; }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        cond()
    }

    /// **#798, a restarted seed is suspected.** The Eve fleet's shape: the seed `a` has no
    /// bootstrap peers; `b` and `c` bootstrap from it. `a` restarts, a probe lands while it is
    /// down, and the suspicion gossips to both — then `a` is back, with an empty table. The state
    /// is planted directly: `a` is a fresh node; `b` and `c` know each other `Alive` and hold `a`
    /// `Suspect`. The prober probed `Alive` members only, so neither ever contacted `a`: it never
    /// heard the rumour, never refuted it, never learned of `b` or `c`, and was declared `Dead`
    /// a suspicion window later — the gateway's writes reached no one. A suspect stays in the
    /// probe rotation, and the probe carries the rumour, so `a` refutes it and is back on both.
    #[tokio::test]
    async fn a_restarted_seed_that_is_suspected_is_probed_and_refutes() {
        let (a, aid, ash, a_peers) = spawn_node().await;
        let (b, bid, bsh, _) = spawn_node().await;
        let (c, cid, csh, _) = spawn_node().await;
        let now = Instant::now();
        for (me, other) in [(&b, &cid), (&c, &bid)] {
            let mut m = me.lock_membership();
            m.apply(&MemberUpdate { node: other.clone(), incarnation: 0, status: MemberStatus::Alive }, now);
            m.apply(&MemberUpdate { node: aid.clone(), incarnation: 0, status: MemberStatus::Suspect }, now);
        }
        // A suspicion window long enough that `Dead` is never reached while the test watches.
        let suspicion = Duration::from_secs(30);
        start_prober(&a, vec![], &ash, suspicion);
        start_prober(&b, vec![aid.clone()], &bsh, suspicion);
        start_prober(&c, vec![aid.clone()], &csh, suspicion);
        assert!(
            eventually(Duration::from_secs(5), || {
                a_peers.pin().contains_key(&bid) && a_peers.pin().contains_key(&cid)
            }).await,
            "the restarted seed learns its peers: a suspect is probed"
        );
        assert!(
            eventually(Duration::from_secs(5), || {
                [&b, &c].iter().all(|n| n.lock_membership().alive_members().contains(&aid))
            }).await,
            "both peers hold the seed Alive again: it refuted the suspicion"
        );
        assert!(a.lock_membership().self_incarnation() >= 1, "the seed out-incarnated the rumour");
        for sh in [ash, bsh, csh] { let _ = sh.send(true); }
    }

    /// **#798, a restarted seed is declared dead.** As above, with the seed down for longer than
    /// the suspicion window, so `b` and `c` hold it `Dead`. Nothing contacted a `Dead` member, and
    /// the seed has no bootstrap peers of its own: the partition was permanent. A bootstrap peer
    /// held `Dead` is probed once a suspicion window (rejoin), with the `Dead` fact in the
    /// `Ping`, so the seed refutes it and both peers take it back.
    #[tokio::test]
    async fn a_restarted_seed_that_is_declared_dead_is_rejoined() {
        let (a, aid, ash, a_peers) = spawn_node().await;
        let (b, bid, bsh, _) = spawn_node().await;
        let (c, cid, csh, _) = spawn_node().await;
        let now = Instant::now();
        for (me, other) in [(&b, &cid), (&c, &bid)] {
            let mut m = me.lock_membership();
            m.apply(&MemberUpdate { node: other.clone(), incarnation: 0, status: MemberStatus::Alive }, now);
            m.apply(&MemberUpdate { node: aid.clone(), incarnation: 0, status: MemberStatus::Dead }, now);
        }
        // Rejoin every 300 ms / 50 ms = 6 periods.
        let suspicion = Duration::from_millis(300);
        start_prober(&a, vec![], &ash, suspicion);
        start_prober(&b, vec![aid.clone()], &bsh, suspicion);
        start_prober(&c, vec![aid.clone()], &csh, suspicion);
        assert!(
            eventually(Duration::from_secs(5), || {
                a_peers.pin().contains_key(&bid) && a_peers.pin().contains_key(&cid)
            }).await,
            "the restarted seed learns its peers: a dead bootstrap peer is re-probed"
        );
        assert!(
            eventually(Duration::from_secs(5), || {
                [&b, &c].iter().all(|n| n.lock_membership().alive_members().contains(&aid))
            }).await,
            "both peers hold the seed Alive again: it refuted its death"
        );
        for sh in [ash, bsh, csh] { let _ = sh.send(true); }
    }

    /// **A dead bootstrap peer's cost is bounded** (#801's review, F3). A bootstrap peer that is
    /// gone costs one rejoin `Ping` per suspicion window, each carrying the `Dead` fact, and stays
    /// `Dead`. The peer's address is a sink that reads and never answers: over 2 s at period 50 ms
    /// and window 300 ms it receives between 2 and ⌈2000 / 300⌉ + 1 = 8 `Ping`s. Before the rejoin it
    /// received none; probing it every period would be about 40.
    #[tokio::test]
    async fn a_dead_bootstrap_peer_that_is_gone_costs_one_ping_a_window_and_stays_dead() {
        let (b, _bid, bsh, b_peers) = spawn_node().await;
        let (_c, cid, _csh, _) = spawn_node().await;
        let sink = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let gone = NodeId::new("127.0.0.1", sink.local_addr().unwrap().port()).unwrap();
        let now = Instant::now();
        {
            let mut m = b.lock_membership();
            m.apply(&MemberUpdate { node: cid.clone(), incarnation: 0, status: MemberStatus::Alive }, now);
            m.apply(&MemberUpdate { node: gone.clone(), incarnation: 0, status: MemberStatus::Dead }, now);
        }
        let window = Duration::from_millis(300);
        start_prober(&b, vec![gone.clone()], &bsh, window);
        let mut pings = Vec::new();
        let mut buf = vec![0u8; 2048];
        let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
        while let Ok(Ok((n, _))) = tokio::time::timeout_at(deadline, sink.recv_from(&mut buf)).await {
            if let Some(SwimDatagram::Ping { gossip, .. }) = SwimDatagram::decode(&buf[..n]) {
                pings.push(gossip);
            }
        }
        let _ = bsh.send(true);
        assert!((2..=8).contains(&pings.len()), "{} rejoin pings in 2 s at one a 300 ms window", pings.len());
        let dead = MemberUpdate { node: gone.clone(), incarnation: 0, status: MemberStatus::Dead };
        assert!(pings.iter().all(|g| g.contains(&dead)), "every rejoin ping carries the Dead fact");
        assert_eq!(b.lock_membership().fact(&gone).map(|f| f.status), Some(MemberStatus::Dead));
        assert!(!b_peers.pin().contains_key(&gone), "a gone peer is not resurrected");
    }

    /// **Relays are members believed up** (#801's review, F1). Suspects are probe targets since
    /// #798, but an indirect probe's relays are drawn from `Alive` members only, as SWIM's are: with
    /// half a fleet dead, three suspect relays would falsely suspect a live target whose direct ping
    /// was lost. Never the target itself, never a removed member.
    #[tokio::test]
    async fn relays_are_alive_members_only() {
        let (a, _aid, _ash, _) = spawn_node().await;
        let now = Instant::now();
        let (target, up, suspected, dead, removed) = (id(9201), id(9202), id(9203), id(9204), id(9205));
        {
            let mut m = a.lock_membership();
            for n in [&target, &up, &suspected, &dead, &removed] {
                m.apply(&MemberUpdate { node: n.clone(), incarnation: 0, status: MemberStatus::Alive }, now);
            }
            m.suspect(&suspected, now);
            m.apply(&MemberUpdate { node: dead.clone(), incarnation: 0, status: MemberStatus::Dead }, now);
        }
        let set = Arc::new(crate::removal::RemovedSet::default());
        set.remove(&removed, []);
        a.set_removed(set);
        assert_eq!(a.relay_candidates(&target), vec![up.clone()], "relays: Alive, not the target, not removed");
        let mut probed = a.probe_candidates();
        probed.sort_by_key(|n| n.to_string());
        assert_eq!(probed, vec![target, up, suspected], "targets: Alive and Suspect, not removed");
    }

    /// **A removed member is never re-admitted by SWIM** (closure plan C5; #801's review, F2).
    /// `r` is up and removed at `a`; `a` holds it (1) `Suspect`, or (2) `Dead` and in its
    /// bootstrap peers, and (3) `r` probes `a` itself. Before this, `a` probed the suspect with the
    /// rumour, rejoin-probed the dead bootstrap peer, and answered and merged `r`'s pings, so `r`
    /// refuted or was simply heard, and came back into `a`'s `peers` and fan-out watch. Now `a`
    /// never sends `r` a datagram, drops `r`'s, never puts it in `peers`, and counts the refusals.
    #[tokio::test]
    async fn a_removed_member_is_never_probed_or_taken_back_into_peers() {
        for (status, in_bootstrap) in [(MemberStatus::Suspect, false), (MemberStatus::Dead, true)] {
            let (a, aid, ash, a_peers) = spawn_node().await;
            let (_c, cid, _csh, _) = spawn_node().await;
            let (r, rid, rsh, r_peers) = spawn_node().await;
            let removed = Arc::new(crate::removal::RemovedSet::default());
            removed.remove(&rid, []);
            a.set_removed(Arc::clone(&removed));
            let now = Instant::now();
            {
                let mut m = a.lock_membership();
                m.apply(&MemberUpdate { node: cid.clone(), incarnation: 0, status: MemberStatus::Alive }, now);
                m.apply(&MemberUpdate { node: rid.clone(), incarnation: 0, status }, now);
            }
            let bootstrap = if in_bootstrap { vec![rid.clone()] } else { vec![] };
            start_prober(&a, bootstrap, &ash, Duration::from_millis(300));
            // (3) `r` itself keeps probing `a`.
            start_prober(&r, vec![aid.clone()], &rsh, Duration::from_secs(30));
            tokio::time::sleep(Duration::from_millis(1_500)).await;
            let _ = ash.send(true);
            let _ = rsh.send(true);
            assert!(!a_peers.pin().contains_key(&rid), "{status:?}: a removed member re-entered peers");
            assert!(!r_peers.pin().contains_key(&aid), "{status:?}: a answered or probed the removed member");
            assert!(a.removed_refused() > 0, "{status:?}: the refusals are counted");
        }
    }

    /// **A third party's gossip does not re-admit a removed member** (#801's confirm round, C1).
    /// `a` holds `r` `Suspect`; `r` is removed **after** start (the set SWIM holds is the live one);
    /// then `c`, which holds `Alive(r)@1`, probes `a`. Its gossip reaches `a`'s table directly — no
    /// datagram from `r`, no probe of `r` — and only the `BecameAlive` gate keeps `r` out of `peers`.
    /// Seen failing with the gate planted out.
    #[tokio::test]
    async fn a_third_partys_gossip_does_not_readmit_a_removed_member() {
        let (a, aid, _ash, a_peers) = spawn_node().await;
        let (c, _cid, _csh, _) = spawn_node().await;
        let rid = id(9301);
        let removed = Arc::new(crate::removal::RemovedSet::default());
        a.set_removed(Arc::clone(&removed));
        let now = Instant::now();
        a.lock_membership().apply(&MemberUpdate { node: rid.clone(), incarnation: 0, status: MemberStatus::Suspect }, now);
        c.lock_membership().apply(&MemberUpdate { node: rid.clone(), incarnation: 1, status: MemberStatus::Alive }, now);
        removed.remove(&rid, []);
        assert!(c.probe_member(&aid, PT).await, "c reaches a");
        assert_eq!(a.lock_membership().fact(&rid).map(|f| (f.incarnation, f.status)), Some((1, MemberStatus::Alive)),
            "a merged c's Alive(r)@1, so the gate is what decides");
        assert!(!a_peers.pin().contains_key(&rid), "a removed member re-entered peers by third-party gossip");
        assert!(a.removed_refused() > 0, "the refusal is counted");
    }

    /// **A removal that lands between `BecameAlive`'s check and its insert still wins** (#801's
    /// confirm round, C2). The hook removes `r` the way `membership_ops::apply` does — the set
    /// first, then `peers` — after the check has passed and before the insert. Without the
    /// re-check after the insert, `r` stayed in `peers`. Seen failing with the re-check planted out.
    #[tokio::test]
    async fn a_removal_between_the_check_and_the_insert_still_wins() {
        let (a, _aid, _ash, a_peers) = spawn_node().await;
        let rid = id(9302);
        let removed = Arc::new(crate::removal::RemovedSet::default());
        a.set_removed(Arc::clone(&removed));
        let (set, peers) = (Arc::clone(&removed), Arc::clone(&a_peers));
        let _ = a.test_before_insert.set(Box::new(move |n: &NodeId| {
            set.remove(n, []);
            peers.pin().remove(n);
        }));
        a.apply_effect(ApplyEffect::BecameAlive(rid.clone()), Instant::now());
        assert!(!a_peers.pin().contains_key(&rid), "the removal landed in the window and the member stayed");
        assert!(a.removed_refused() > 0);
    }

    /// **The rumour reaches the suspect when the roster is larger than the sample** (#801's
    /// review: part 2 end to end). `b` gossips one slot per datagram and holds 20 members newer than
    /// its suspicion of the restarted `a`, so a plain sample never holds that suspicion; the probe's
    /// targeted sample does, and `a` refutes it in its `Ack`.
    #[tokio::test]
    async fn the_rumour_reaches_the_suspect_through_a_roster_larger_than_the_sample() {
        let (a, aid, _ash, _) = spawn_node_gossiping(1).await;
        let (b, _bid, _bsh, _) = spawn_node_gossiping(1).await;
        let t0 = Instant::now();
        {
            let mut m = b.lock_membership();
            m.apply(&MemberUpdate { node: aid.clone(), incarnation: 0, status: MemberStatus::Suspect }, t0);
            for p in 0..20u16 {
                m.apply(&upd(61_000 + p), t0 + Duration::from_millis(1 + u64::from(p)));
            }
            assert!(!m.gossip_sample(1).iter().any(|u| u.node == aid), "the plain sample misses the rumour");
        }
        assert!(b.probe_member(&aid, PT).await, "a answers");
        assert!(a.lock_membership().self_incarnation() >= 1, "a heard the rumour and out-incarnated it");
        assert!(
            eventually(Duration::from_secs(2), || b.lock_membership().alive_members().contains(&aid)).await,
            "b took a's refutation"
        );
    }

    #[tokio::test]
    async fn refresh_only_touches_present_peers() {
        let peers: papaya::HashMap<NodeId, Instant> = papaya::HashMap::new();
        let present = id(9001);
        let absent = id(9002);
        let old = Instant::now() - Duration::from_secs(60);
        peers.pin().insert(present.clone(), old);

        refresh(&peers, &present);
        refresh(&peers, &absent);

        let g = peers.pin();
        assert!(*g.get(&present).unwrap() > old, "present peer refreshed");
        assert!(g.get(&absent).is_none(), "absent peer not resurrected");
    }

    // ── Local health and liveness from traffic (identity-and-lifecycle §9 O15, #868) ──────────────
    //
    // Deterministic: no listener, no prober loop and no waiting. The observer's rounds are settled by
    // hand (what `run_swim_prober` does with its lateness sensors) and its suspicion ticks are given
    // their instants, so each test is a timeline.

    const SUSPICION: Duration = Duration::from_millis(4000);

    /// A SWIM node with no tasks running, holding `peer` as an `Alive` member and in `peers`.
    async fn observer_of(peer: &NodeId) -> (Arc<SwimState>, Arc<papaya::HashMap<NodeId, Instant>>) {
        let socket = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
        let port = socket.local_addr().unwrap().port();
        let peers = Arc::new(papaya::HashMap::new());
        let (plt, _) = watch::channel::<Arc<[NodeId]>>(Vec::new().into());
        let state = SwimState::new(socket, NodeId::new("127.0.0.1", port).unwrap(), Arc::clone(&peers),
                                   Arc::new(papaya::HashMap::new()), 6, plt, 0, 0);
        // As the prober records it at start: the window a gossiped `Dead` is judged against.
        state.health().set_suspicion_timeout(SUSPICION);
        state.observe_alive(peer);
        assert!(peers.pin().contains_key(peer));
        (state, peers)
    }

    fn status(state: &SwimState, node: &NodeId) -> MemberStatus {
        state.lock_membership().fact(node).unwrap().status
    }

    /// #868's defect: a gateway starved by its own work misses a live provider's ack, suspects it,
    /// and `swim_suspicion_timeout_ms` later declares it `Dead` — closing the data writer and the
    /// control lane that carry its cancel. Its rounds ran late (the lateness sensors), so its local
    /// health stretches the suspicion; once it is scheduled again its next probe carries the rumour
    /// (#798) and the provider refutes it.
    #[tokio::test]
    async fn a_starved_observer_does_not_declare_a_live_peer_dead_on_its_own_late_evidence() {
        let provider = id(9301);
        let (gateway, peers) = observer_of(&provider).await;
        let t0 = crate::sim_seam::mono_instant();
        // Round 1: the ack arrived after the probe's timeout fired late — suspected, a late round.
        gateway.suspect_at(&provider, t0);
        gateway.health().settle_round(true);
        // The starvation lasts two more rounds.
        gateway.health().settle_round(true);
        gateway.health().settle_round(true);
        assert_eq!(gateway.health().multiplier(), 4);

        gateway.tick_suspicion_at(t0 + SUSPICION, SUSPICION);
        assert_eq!(status(&gateway, &provider), MemberStatus::Suspect,
            "a suspicion this node formed while late is not acted on at the unstretched timeout");
        assert!(peers.pin().contains_key(&provider), "the provider's links stay up");

        // The gateway is scheduled again: its probe carries the suspicion and the provider refutes it.
        gateway.merge_gossip(&[MemberUpdate { node: provider.clone(), incarnation: 1, status: MemberStatus::Alive }]);
        assert_eq!(status(&gateway, &provider), MemberStatus::Alive);
        gateway.tick_suspicion_at(t0 + SUSPICION * 5, SUSPICION);
        assert_eq!(status(&gateway, &provider), MemberStatus::Alive);
        assert!(peers.pin().contains_key(&provider));
    }

    /// The bound: a peer that is really gone is declared `Dead` within the stretched suspicion timeout
    /// of the later of the suspicion's start and its last frame, even with this node's local health at
    /// its cap, and its links are closed (B1's M3 unchanged).
    #[tokio::test]
    async fn a_peer_that_is_gone_is_declared_dead_within_the_stated_bound() {
        let gone = id(9302);
        let (state, peers) = observer_of(&gone).await;
        for _ in 0..10 {
            state.health().settle_round(true);
        }
        let window = SUSPICION * crate::swim_health::LOCAL_HEALTH_MAX_MULTIPLIER;
        assert_eq!(state.health().stretch(SUSPICION), window, "the cap holds however late the rounds ran");
        let t0 = crate::sim_seam::mono_instant();
        state.suspect_at(&gone, t0);
        // Its last frame was read a second into the suspicion; then it went.
        let last = t0 + Duration::from_secs(1);
        state.health().note_frame_at(gone.id_hash(), last);

        state.tick_suspicion_at(last + window - Duration::from_millis(1), SUSPICION);
        assert_eq!(status(&state, &gone), MemberStatus::Suspect);
        state.tick_suspicion_at(last + window, SUSPICION);
        assert_eq!(status(&state, &gone), MemberStatus::Dead, "declared at the stretched window, not later");
        assert!(!peers.pin().contains_key(&gone), "BecameDead still closes its links");

        // A node whose rounds run on time detects exactly as before: at the unstretched timeout.
        let other = id(9303);
        let (healthy, _) = observer_of(&other).await;
        healthy.suspect_at(&other, t0);
        healthy.tick_suspicion_at(t0 + SUSPICION, SUSPICION);
        assert_eq!(status(&healthy, &other), MemberStatus::Dead);
    }

    /// A peer whose probe acks are lost (a one-way UDP path, a firewall) but whose frames keep
    /// arriving on its connections is alive by its traffic: not promoted to `Dead` while frames are
    /// read within the window, counted once, and promoted the window after they stop.
    #[tokio::test]
    async fn traffic_from_a_peer_whose_acks_are_lost_keeps_it_from_dead() {
        let peer = id(9304);
        let (state, peers) = observer_of(&peer).await;
        assert_eq!(state.health().multiplier(), 1, "this observer is healthy");
        let t0 = crate::sim_seam::mono_instant();
        state.suspect_at(&peer, t0);
        assert!(state.health().is_watched(peer.id_hash()), "a suspect's traffic is watched");
        let s = Duration::from_secs;
        for k in 1..=10 {
            state.health().note_frame_at(peer.id_hash(), t0 + s(k));
            state.tick_suspicion_at(t0 + s(k) + Duration::from_millis(500), SUSPICION);
            assert_eq!(status(&state, &peer), MemberStatus::Suspect, "alive by its traffic at {k} s");
        }
        assert!(peers.pin().contains_key(&peer));
        assert_eq!(state.health().suspicions_held_by_traffic(), 1, "once per suspicion");
        // Its frames stop at 10 s: Dead one window later.
        state.tick_suspicion_at(t0 + s(10) + SUSPICION - Duration::from_millis(1), SUSPICION);
        assert_eq!(status(&state, &peer), MemberStatus::Suspect);
        state.tick_suspicion_at(t0 + s(10) + SUSPICION, SUSPICION);
        assert_eq!(status(&state, &peer), MemberStatus::Dead);
        assert!(!state.health().is_watched(peer.id_hash()), "a dead member is no longer watched");
    }

    /// Every member is watched, a gossiped suspect included (rule 1 of the verification policy: the
    /// prober's own suspicion, above, and one gossiped by another member). A frame read before a
    /// suspicion began is no evidence against it.
    #[tokio::test]
    async fn a_gossiped_suspicion_is_watched_and_a_frame_before_it_is_no_evidence() {
        let peer = id(9305);
        let (state, peers) = observer_of(&peer).await;
        let t_before = crate::sim_seam::mono_instant();
        state.merge_gossip(&[MemberUpdate { node: peer.clone(), incarnation: 0, status: MemberStatus::Suspect }]);
        assert_eq!(status(&state, &peer), MemberStatus::Suspect);
        assert!(state.health().is_watched(peer.id_hash()), "a gossiped suspect is watched");
        // A stamp older than the suspicion's start does not hold it.
        state.health().note_frame_at(peer.id_hash(), t_before);
        let started = crate::sim_seam::mono_instant();
        state.tick_suspicion_at(started + SUSPICION + Duration::from_secs(1), SUSPICION);
        assert_eq!(status(&state, &peer), MemberStatus::Dead, "a frame from before the suspicion is not evidence against it");

        assert!(!peers.pin().contains_key(&peer));
    }

    /// The listener's lateness sensor: an ack for a probe that has already timed out is noted, and
    /// counts toward the next round; a `PingReqAck` that finds its probe gone is not (every relay
    /// that reached the target answers, and only the first is awaited).
    #[tokio::test]
    async fn an_ack_after_its_probe_timed_out_counts_toward_local_health() {
        let peer = id(9307);
        let (state, _) = observer_of(&peer).await;
        let src: SocketAddr = "127.0.0.1:9".parse().unwrap();
        // A probe that timed out unanswered: its guard is dropped while it still waits.
        let seq = state.next_seq();
        drop(state.register(seq));
        handle_datagram(&state, SwimDatagram::PingReqAck { seq, target: peer.clone() }, src, PT).await;
        assert!(!state.health().late_noted(), "a relay's late answer is not counted");
        // The PingReqAck took the expired seq: expire another for the Ack.
        let seq = state.next_seq();
        drop(state.register(seq));
        handle_datagram(&state, SwimDatagram::Ack { seq, from: peer.clone(), gossip: vec![] }, src, PT).await;
        assert!(state.health().late_noted());
        state.health().settle_round(false);
        assert_eq!(state.health().multiplier(), 2, "the round saw it");

        // The same answer again (a duplicate), and an answer to a seq this node never sent, are not
        // lateness (#936's review, finding 5).
        handle_datagram(&state, SwimDatagram::Ack { seq, from: peer.clone(), gossip: vec![] }, src, PT).await;
        assert!(!state.health().late_noted(), "a duplicate of a late answer counts once");
        handle_datagram(&state, SwimDatagram::Ack { seq: 9_999_999, from: peer.clone(), gossip: vec![] }, src, PT).await;
        assert!(!state.health().late_noted(), "a seq never sent is not lateness");

        // An ack a probe is waiting for is on time.
        let seq = state.next_seq();
        let (_pending, _rx) = state.register(seq);
        handle_datagram(&state, SwimDatagram::Ack { seq, from: peer.clone(), gossip: vec![] }, src, PT).await;
        assert!(!state.health().late_noted());
    }

    // ── #936's review ──────────────────────────────────────────────────────────────────────────────

    const FAST_PROBE: Duration = Duration::from_millis(20);

    fn round<'a>(previous_end: Option<&'a Instant>) -> ProberRound<'a> {
        ProberRound {
            bootstrap: &[], period: PT, probe_timeout: FAST_PROBE, indirect_k: 3, suspicion_timeout: SUSPICION,
            slack: FAST_PROBE / 2, rejoin_every: 8, ticks: 1, previous_end,
            clock: &crate::sim_seam::mono_instant,
        }
    }

    /// Finding 1: a single long stall. The suspicion's round was late (score 1, window 8 s); the
    /// prober then was not scheduled for 9 s. The round that wakes measures its own tick first, and
    /// in a late round promotes nothing younger than the cap's window (16 s), so the suspect's frames,
    /// still in the starved read loops, are not judged absent. Driven as the reviewer's probe drives it.
    #[tokio::test]
    async fn a_long_stall_does_not_promote_in_the_round_that_wakes_from_it() {
        let peer = id(9399);
        let (state, peers) = observer_of(&peer).await;
        let now = crate::sim_seam::mono_instant();
        let t0 = now - Duration::from_secs(9);
        state.suspect_at(&peer, t0);
        state.health().settle_round(true);
        let late = prober_round(&state, round(Some(&t0))).await;
        assert!(late, "the round knows its own tick was late");
        assert_eq!(status(&state, &peer), MemberStatus::Suspect, "not promoted in the round that woke from a 9 s stall");
        assert!(peers.pin().contains_key(&peer));
    }

    /// Finding 1, the early return: a late round whose promotion empties the table (a suspicion older
    /// than the cap's window: the bound holds even in a late round) still reports its lateness.
    #[tokio::test]
    async fn a_late_round_that_empties_the_table_still_reports_its_lateness() {
        let peer = id(9398);
        let (state, _) = observer_of(&peer).await;
        let now = crate::sim_seam::mono_instant();
        let t0 = now - SUSPICION * crate::swim_health::LOCAL_HEALTH_MAX_MULTIPLIER - Duration::from_secs(1);
        state.suspect_at(&peer, t0);
        let late = prober_round(&state, round(Some(&t0))).await;
        assert_eq!(status(&state, &peer), MemberStatus::Dead, "past the cap's window: the bound holds");
        assert!(late, "the emptied table does not lose the round's lateness");
    }

    /// The bound, by real prober rounds (finding 4; made deterministic in round 3). `prober_round`
    /// runs against a member that never answers — real probes, real timeouts — with local health held
    /// at its cap, and its clock is a counter: round *k* starts at `k × (P + 2·T_p·4)`, the longest a
    /// round can take at the cap. The member must be declared `Dead` within the stated bound plus the
    /// first round that suspects it, counted in round time, so a starved runner cannot flake it.
    #[tokio::test]
    async fn real_rounds_declare_a_gone_peer_dead_within_the_stated_bound() {
        let (_hold, gone) = dead_node().await;
        let (state, peers) = observer_of(&gone).await;
        for _ in 0..crate::swim_health::LOCAL_HEALTH_MAX_SCORE {
            state.health().settle_round(true);
        }
        let (period, probe, suspicion) = (PT, FAST_PROBE, Duration::from_millis(200));
        let m = crate::swim_health::LOCAL_HEALTH_MAX_MULTIPLIER;
        let round_len = period + probe * (2 * m);
        let bound = crate::swim_health::SwimHealth::worst_case_detection(suspicion, probe, period) + round_len;
        let base = crate::sim_seam::mono_instant();
        let at = Arc::new(AtomicU64::new(0));
        let clock_at = Arc::clone(&at);
        let clock = move || base + Duration::from_nanos(clock_at.load(Ordering::Relaxed));
        let mut k: u32 = 0;
        loop {
            at.store((round_len * k).as_nanos() as u64, Ordering::Relaxed);
            let r = ProberRound {
                bootstrap: &[], period, probe_timeout: probe, indirect_k: 3, suspicion_timeout: suspicion,
                slack: probe / 2, rejoin_every: u64::MAX, ticks: u64::from(k) + 1, previous_end: None, clock: &clock,
            };
            let _ = prober_round(&state, r).await;
            state.health().settle_round(true); // held at the cap: the worst case
            if !peers.pin().contains_key(&gone) {
                break;
            }
            k += 1;
            assert!(k < 200, "never declared dead");
        }
        let took = round_len * k;
        assert!(took <= bound, "declared at round {k}, {took:?} of round time, past the bound {bound:?}");
    }

    /// Round 3, finding 5: `merge_gossip` re-syncs the watch only when an update moves a node into or
    /// out of the membership, and the watch still follows the table: a member first heard of through
    /// gossip (as `Suspect`, so no `BecameAlive`) is watched at once, a repeated fact changes nothing, and
    /// a member gossiped `Dead` (not heard) stops being watched.
    #[tokio::test]
    async fn the_watch_follows_membership_changes_from_gossip() {
        let p = id(9320);
        let (g, _) = observer_of(&p).await;
        let q = id(9321);
        g.merge_gossip(&[MemberUpdate { node: q.clone(), incarnation: 0, status: MemberStatus::Suspect }]);
        assert!(g.health().is_watched(q.id_hash()), "a member first heard of as a suspect is watched");
        g.merge_gossip(&[MemberUpdate { node: q.clone(), incarnation: 0, status: MemberStatus::Suspect }]);
        assert!(g.health().is_watched(q.id_hash()));
        g.merge_gossip(&[MemberUpdate { node: q.clone(), incarnation: 0, status: MemberStatus::Dead }]);
        assert!(!g.health().is_watched(q.id_hash()), "a member that became Dead is not watched");
        assert!(g.health().is_watched(p.id_hash()), "the others still are");
    }

    /// Finding 3: a `Dead` gossiped by another member, about a member this node has read an accepted
    /// frame from within its own window, is taken as this node's own suspicion — no `BecameDead`, the
    /// links kept, no `Dead` gossiped on its account — and the member's refutation still wins.
    #[tokio::test]
    async fn a_gossiped_death_of_a_peer_this_node_hears_is_its_own_suspicion() {
        let p = id(9311);
        let (g, peers) = observer_of(&p).await;
        g.health().note_frame(p.id_hash());
        let dead = MemberUpdate { node: p.clone(), incarnation: 0, status: MemberStatus::Dead };
        g.merge_gossip(std::slice::from_ref(&dead));
        assert_eq!(status(&g, &p), MemberStatus::Suspect, "held as this node's own suspicion");
        assert!(peers.pin().contains_key(&p), "its links stay up");
        assert_eq!(g.health().gossiped_dead_held(), 1);
        assert!(g.gossip().iter().all(|u| !(u.node == p && u.status == MemberStatus::Dead)), "no Dead gossiped on its account");
        // Repeated by other members while it is still heard: no change, counted once.
        g.health().note_frame(p.id_hash());
        g.merge_gossip(std::slice::from_ref(&dead));
        assert_eq!(status(&g, &p), MemberStatus::Suspect);
        assert_eq!(g.health().gossiped_dead_held(), 1);
        // Its frames keep it from Dead on this node's own evidence.
        let s = Duration::from_secs;
        let t = crate::sim_seam::mono_instant();
        g.health().note_frame_at(p.id_hash(), t + s(3));
        g.tick_suspicion_at(t + s(5), SUSPICION);
        assert_eq!(status(&g, &p), MemberStatus::Suspect);
        // A refutation at a higher incarnation wins here as everywhere.
        g.merge_gossip(&[MemberUpdate { node: p.clone(), incarnation: 1, status: MemberStatus::Alive }]);
        assert_eq!(status(&g, &p), MemberStatus::Alive);
    }

    /// Finding 3: without a recent frame from the member, a gossiped `Dead` is applied as before.
    #[tokio::test]
    async fn a_gossiped_death_of_a_peer_this_node_has_not_heard_is_applied() {
        let p = id(9312);
        let (g, peers) = observer_of(&p).await;
        g.merge_gossip(&[MemberUpdate { node: p.clone(), incarnation: 0, status: MemberStatus::Dead }]);
        assert_eq!(status(&g, &p), MemberStatus::Dead);
        assert!(!peers.pin().contains_key(&p), "applied, links closed");
        assert_eq!(g.health().gossiped_dead_held(), 0);
    }

    /// Finding 3, the bound: a member really gone, whose gossiped `Dead` this node held because it had
    /// just heard it, is declared `Dead` here one window after this node's own suspicion began.
    #[tokio::test]
    async fn a_held_gossiped_death_of_a_peer_really_gone_is_declared_within_the_bound() {
        let p = id(9313);
        let (g, peers) = observer_of(&p).await;
        g.health().note_frame(p.id_hash()); // its last frame
        let before = crate::sim_seam::mono_instant();
        g.merge_gossip(&[MemberUpdate { node: p.clone(), incarnation: 0, status: MemberStatus::Dead }]);
        let after = crate::sim_seam::mono_instant();
        assert_eq!(status(&g, &p), MemberStatus::Suspect);
        let window = g.health().stretch(SUSPICION);
        g.tick_suspicion_at(before + window - Duration::from_millis(1), SUSPICION);
        assert_eq!(status(&g, &p), MemberStatus::Suspect);
        g.tick_suspicion_at(after + window, SUSPICION);
        assert_eq!(status(&g, &p), MemberStatus::Dead);
        assert!(!peers.pin().contains_key(&p));
    }

    /// Finding 3: removal (C5) is its own path. A removed member's gossiped `Dead` is never held.
    #[tokio::test]
    async fn a_removed_members_gossiped_death_is_never_held() {
        let p = id(9314);
        let (g, _) = observer_of(&p).await;
        g.health().note_frame(p.id_hash());
        let removed = Arc::new(crate::removal::RemovedSet::default());
        removed.remove(&p, []);
        g.set_removed(removed);
        g.merge_gossip(&[MemberUpdate { node: p.clone(), incarnation: 0, status: MemberStatus::Dead }]);
        assert_eq!(status(&g, &p), MemberStatus::Dead);
    }
}
