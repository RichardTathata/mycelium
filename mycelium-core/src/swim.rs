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
use crate::swim_membership::{ApplyEffect, MemberUpdate, SwimMembership};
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

/// Version byte prefixed to every SWIM datagram. Lets the wire evolve independently
/// of the TCP `WIRE_VERSION`; a receiver drops datagrams it does not understand
/// (loss-tolerable — the failure detector simply retries / falls back to indirect).
/// v2 (Stage 3) adds the piggybacked membership `gossip` to `Ping`/`Ack`.
pub const SWIM_DATAGRAM_VERSION: u8 = 2;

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
    /// Encode as `[version byte][bincode body]`.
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
    pending: Mutex<AHashMap<u64, oneshot::Sender<()>>>,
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
    /// The node's control lanes (B1), set once by the agent before the tasks start
    /// ([`SwimState::set_control_lane`]): a member confirmed `Dead` loses its lane with its data writer.
    control_lane: std::sync::OnceLock<Arc<crate::control_lane::ControlLane>>,
    /// SWIM datagrams and membership facts refused because they name a removed member
    /// ([`SwimState::removed_refused`]).
    removed_refused: AtomicU64,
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
        let membership = Mutex::new(SwimMembership::new(self_id.clone()));
        Arc::new(Self {
            socket,
            self_id,
            seq: AtomicU64::new(1),
            pending: Mutex::new(AHashMap::new()),
            membership,
            peers,
            peer_writers,
            gossip_updates,
            peer_list_tx,
            gossip_fanout,
            max_active_connections,
            removed: std::sync::OnceLock::new(),
            control_lane: std::sync::OnceLock::new(),
            removed_refused: AtomicU64::new(0),
            #[cfg(test)]
            test_before_insert: std::sync::OnceLock::new(),
        })
    }

    /// Hand SWIM the node's removed-member set (closure plan C5). Call once, before the listener
    /// and prober start; a second call is ignored.
    pub fn set_removed(&self, removed: Arc<crate::removal::RemovedSet>) {
        let _ = self.removed.set(removed);
    }

    /// Hand SWIM the node's control lanes (B1). Call once, before the listener and prober start; a
    /// second call is ignored.
    pub fn set_control_lane(&self, lane: Arc<crate::control_lane::ControlLane>) {
        let _ = self.control_lane.set(lane);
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
        let now = Instant::now();
        let mut effects = Vec::new();
        {
            let mut m = self.lock_membership();
            for u in updates {
                effects.push(m.apply(u, now));
            }
        }
        for eff in effects {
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
                if node != self.self_id && !self.refuse_removed(&node) {
                    #[cfg(test)]
                    if let Some(hook) = self.test_before_insert.get() { hook(&node); }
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
                self.peers.pin().remove(&node);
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
        let now = Instant::now();
        let eff = self.lock_membership().observe_alive(node, now);
        self.apply_effect(eff, now);
        refresh(&self.peers, node);
    }

    /// Locally suspect `node` (direct + indirect probes both failed). The suspicion is
    /// recorded in the table and rides out on subsequent gossip samples; it is promoted
    /// to `Dead` by [`SwimState::tick_suspicion`] if no one refutes it in time.
    fn suspect(&self, node: &NodeId) {
        let _ = self.lock_membership().suspect(node, Instant::now());
    }

    /// Promote suspects that have outlived `timeout` to `Dead`, removing them from `peers`.
    fn tick_suspicion(&self, timeout: Duration) {
        let now = Instant::now();
        let dead = self.lock_membership().promote_expired_suspects(now, timeout);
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
        self.pending.lock().unwrap_or_else(|e| e.into_inner()).insert(seq, tx);
        (PendingProbe { state: self, seq }, rx)
    }

    /// Resolve a pending probe (an `Ack`/`PingReqAck` arrived). No-op if unknown/expired.
    fn resolve(&self, seq: u64) {
        if let Some(tx) = self.pending.lock().unwrap_or_else(|e| e.into_inner()).remove(&seq) {
            let _ = tx.send(());
        }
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
        let seq = self.next_seq();
        let (_pending, rx) = self.register(seq);
        let ping = SwimDatagram::Ping {
            seq,
            from: self.self_id.clone(),
            gossip,
        }
        .encode();
        if self.socket.send_to(&ping, target).await.is_err() {
            return false;
        }
        tokio::time::timeout(timeout, rx).await.map(|r| r.is_ok()).unwrap_or(false)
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
        if relays.is_empty() {
            return false;
        }
        let seq = self.next_seq();
        let (_pending, rx) = self.register(seq);
        let req = SwimDatagram::PingReq {
            seq,
            from: self.self_id.clone(),
            target: target.clone(),
        }
        .encode();
        let mut sent = false;
        for relay in relays {
            if self.socket.send_to(&req, *relay).await.is_ok() {
                sent = true;
            }
        }
        if !sent {
            return false;
        }
        tokio::time::timeout(timeout, rx).await.map(|r| r.is_ok()).unwrap_or(false)
    }
}

/// A probe's claim on its `seq` in [`SwimState::pending`], removed when dropped (see [`SwimState::register`]).
struct PendingProbe<'a> {
    state: &'a SwimState,
    seq:   u64,
}

impl Drop for PendingProbe<'_> {
    fn drop(&mut self) {
        self.state.pending.lock().unwrap_or_else(|e| e.into_inner()).remove(&self.seq);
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
                let Some(dg) = SwimDatagram::decode(&buf[..n]) else {
                    debug!(%src, "dropping undecodable SWIM datagram ({n} bytes)");
                    continue;
                };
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
                        state.resolve(seq);
                    }
                    SwimDatagram::PingReqAck { seq, .. } => state.resolve(seq),
                    SwimDatagram::PingReq { seq, from: _, target } => {
                        // Relay: probe the target ourselves; if it answers, tell the
                        // requester (reply to `src`, the datagram's origin). Spawned so a
                        // slow/dead target cannot stall the recv loop.
                        let state = Arc::clone(&state);
                        tokio::spawn(async move {
                            if state.probe_member(&target, probe_timeout).await {
                                let ack = SwimDatagram::PingReqAck { seq, target }.encode();
                                let _ = state.socket.send_to(&ack, src).await;
                            }
                        });
                    }
                }
            }
            // `changed()` (not `wait_for`) avoids holding a !Send watch guard across the
            // await; shutdown is monotonic false→true, so any change means stop.
            _ = shutdown_rx.changed() => break,
        }
    }
    alive.store(false, Ordering::Relaxed);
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
    loop {
        tokio::select! {
            _ = ticker.tick() => {
                state.tick_suspicion(suspicion_timeout);
                ticks = ticks.wrapping_add(1);

                // Probe candidates: alive and suspected members (#798), falling back to
                // bootstrap peers while the table is still empty (join — we have no gossip yet).
                let mut members = state.probe_candidates();
                if !members.is_empty() && ticks.is_multiple_of(rejoin_every) {
                    let unprobed = state.unprobed_bootstrap(&bootstrap);
                    if !unprobed.is_empty() {
                        // In turn, not at random: no RNG draw, and every one is reached. Spawned,
                        // as a relay's probe is, so a dead peer's timeout never stretches this tick
                        // past the period (#801's review, F6).
                        let b = unprobed[((ticks / rejoin_every) % unprobed.len() as u64) as usize].clone();
                        let state = Arc::clone(&state);
                        tokio::spawn(async move {
                            if state.probe_member(&b, probe_timeout).await {
                                state.observe_alive(&b);
                            }
                        });
                    }
                }
                let joining = members.is_empty();
                if joining {
                    members = bootstrap.iter().filter(|b| !state.is_removed(b)).cloned().collect();
                }
                if members.is_empty() { continue; }
                let target = members[fastrand::usize(..members.len())].clone();

                if state.probe_member(&target, probe_timeout).await {
                    state.observe_alive(&target);
                    continue;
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
                    others.iter().take(indirect_k).map(probe_addr).collect()
                };
                if state.probe_indirect(&target, &relays, probe_timeout).await {
                    state.observe_alive(&target);
                } else {
                    state.suspect(&target);
                }
            }
            _ = shutdown_rx.changed() => break,
        }
    }
    alive.store(false, Ordering::Relaxed);
}

/// Refresh a peer's last-seen timestamp to now, only if it is still present (do not
/// resurrect a peer the eviction path just removed — retry-safe `compute`).
fn refresh(peers: &papaya::HashMap<NodeId, Instant>, peer: &NodeId) {
    let now = Instant::now();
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
        assert!(a.pending.lock().unwrap().is_empty());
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
        assert!(a.pending.lock().unwrap().is_empty(), "a dropped probe is no longer pending");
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
        assert!(a.pending.lock().unwrap().is_empty());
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
}
