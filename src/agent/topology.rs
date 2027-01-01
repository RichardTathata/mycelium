//! The agent's **peer-topology surface**: who this node is connected to, group membership,
//! and the direct-route pinning API for RPC-heavy pairs (`connect_peer`/`disconnect_peer`).
//!
//! Split out of the former `kv.rs` grab-bag (2026-07-10) — that file's name was a fossil
//! from before the KV code moved to `mycelium-core` (v2 M3); none of its methods were KV.

use std::sync::Arc;

use super::GossipAgent;

impl GossipAgent {
    /// Returns a snapshot of all currently live peer `NodeId`s.
    ///
    /// Useful at Layer 3 when a direct connection (e.g. HTTP) must be opened to
    /// a specific peer. The list reflects the peers table at the moment of the call;
    /// it may be stale by the time it is acted on — treat it as advisory.
    pub fn peers(&self) -> Vec<crate::node_id::NodeId> {
        self.peers.pin().iter().map(|(k, _)| k.clone()).collect()
    }

    /// The peers this node currently holds a **connection** to — the transport's own record,
    /// as opposed to [`peers`](Self::peers), which is what membership *believes*. The two agree
    /// at steady state; the reason both exist is the federation release gate (item 2 PR 9),
    /// which has to prove non-merger from *traces* as well as tables: a foreign node here is one
    /// bytes actually flowed to, whatever the membership table says. Data writers only: a control lane
    /// (B1) is not a peer connection here.
    ///
    /// A writer is listed while its task holds a connected socket (`WriterEntry::connected`, set after the
    /// handshake). A writer still dialling, in its reconnect backoff, or whose task has ended is not: before
    /// ER36 (R11-09) every entry of the writer table was listed, so a peer that never accepted a connection read
    /// as connected (`deprecations.md` §217). `SystemStats::cached_connections` still counts live writers,
    /// dialling ones included.
    pub fn connected_peers(&self) -> Vec<crate::node_id::NodeId> {
        self.peer_writers.pin().iter()
            .filter(|(_, e)| e.is_live() && e.connected.load(std::sync::atomic::Ordering::Acquire))
            .map(|(k, _)| k.clone())
            .collect()
    }

    /// Every peer this node holds a data writer to — connected, dialling, in its reconnect backoff, or ended and not yet
    /// reaped: the record of **whom it tried to reach**, beside [`connected_peers`](Self::connected_peers), whom it
    /// reaches now. ER36 review: the federation gate's traces leg asserts on both, so a foreign node this node only
    /// dialled — or wrote to and lost — still shows; it is what `connected_peers` listed before ER36 (R11-09).
    #[cfg(test)]
    pub(crate) fn writer_peers(&self) -> Vec<crate::node_id::NodeId> {
        self.peer_writers.pin().iter().map(|(k, _)| k.clone()).collect()
    }

    /// Whether this node's data writer to `peer` is in its reconnect backoff (`WriterEntry::backing_off`): its last
    /// connect or write failed and it has not connected since. `false` with no writer. #882's readiness test reads it.
    #[cfg(test)]
    pub(crate) fn writer_backing_off(&self, peer: &crate::node_id::NodeId) -> bool {
        self.peer_writers.pin().get(peer).is_some_and(|e| e.backing_off.load(std::sync::atomic::Ordering::Acquire))
    }

    /// Pin a **direct forwarding route** to `peer`.
    ///
    /// The forwarding target set de-pins non-active peers (the seed-scalability design), so an
    /// Individual-scoped RPC to a peer that isn't currently a forwarding target degrades to
    /// flood-relay — fine for one-shot signals, but too slow for a request-response RPC, which
    /// then times out. A relationship that is *RPC-heavy* toward a specific peer (e.g. a
    /// tuple-space secondary calling its primary) should pin that peer so its RPCs keep a direct
    /// route. Idempotent; the pin is honoured on every forwarding-target rebuild until
    /// [`disconnect_peer`](Self::disconnect_peer). Beyond pinning, this *actively warms* the link
    /// — writers connect lazily on first frame, so it spawns the writer and sends a Ping now,
    /// establishing the connection ahead of the first RPC rather than on its deadline. Call it a
    /// little ahead of the RPC (e.g. from a background keeper), not inline on the hot path, for
    /// the warm to win the race. See #150.
    pub fn connect_peer(&self, peer: crate::node_id::NodeId) {
        self.pinned_peers.pin().insert(peer.clone(), ());
        // Actively warm the direct link. Writers connect *lazily* on their first frame
        // (`mycelium_core::writer::run_peer_writer`), so an RPC to a freshly-pinned peer would
        // otherwise pay TCP(+TLS) setup on its own critical path and can miss its deadline — the
        // S13 cold-start miss (#150). Spawn the writer now and push a Ping so the connection is
        // established ahead of the first real RPC; on an already-live link this is just a cheap
        // keepalive that resets the writer's idle deadline. Best-effort — a full channel or
        // shutdown simply skips the warm (the pin still stands for the next rebuild).
        if let Some(tx) = mycelium_core::writer::get_or_spawn_writer(
            &peer,
            &self.peer_writers,
            self.task_ctx.hot.writer_depth(),
            std::time::Duration::from_secs(self.task_ctx.hot.reconnect_backoff_secs(self.config.reconnect_backoff_secs)),
            &mycelium_core::writer::WriterTiming::from_config(&self.config)
                .counting_bounds(&self.task_ctx.transport_bounds),
            &self.shutdown_tx,
            &self.kv_state.dropped_frames,
            self.task_ctx.tls.get().cloned(),
            self.task_ctx.gossip_txs.unsent(),
        ) {
            let ping = mycelium_core::codec::wire_to_bytes(&crate::framing::WireMessage::Ping {
                sender: self.node_id.clone(),
                known_peers: Vec::new(),
            });
            let _ = tx.try_send_counted("writer/ping", ping);
        }
    }

    /// Ask each bootstrap peer for its state now. With SWIM on a starting node asks nobody before its first health tick,
    /// which waits for up to half an interval, so that nodes that start together do not all ask one seed at once. A companion's
    /// store cannot wait for that: it has to know who serves before it does. A peer answers only a node that it knows, so a
    /// `Ping` goes first, on the same connection.
    pub(crate) fn ask_bootstrap_for_state(&self) {
        let backoff = std::time::Duration::from_secs(self.task_ctx.hot.reconnect_backoff_secs(self.config.reconnect_backoff_secs));
        let timing = mycelium_core::writer::WriterTiming::from_config(&self.config).counting_bounds(&self.task_ctx.transport_bounds);
        let (depth, dropped) = (self.task_ctx.hot.writer_depth(), &self.kv_state.dropped_frames);
        let (tls, unsent) = (self.task_ctx.tls.get().cloned(), self.task_ctx.gossip_txs.unsent());
        let hello = mycelium_core::codec::wire_to_bytes(&crate::framing::WireMessage::Ping { sender: self.node_id.clone(), known_peers: Vec::new() });
        let digest = crate::store::store_bucket_hashes(&self.kv_state);
        for peer in self.config.bootstrap_peers.iter().filter(|p| **p != self.node_id) {
            let writer = mycelium_core::writer::get_or_spawn_writer(peer, &self.peer_writers, depth, backoff, &timing, &self.shutdown_tx, dropped, tls.clone(), unsent);
            if let Some(tx) = writer {
                let _ = tx.try_send_counted("writer/hello", hello.clone());
                mycelium_core::writer::request_state(peer, &self.peer_writers, depth, backoff, &timing, &self.shutdown_tx, &self.node_id, &self.kv_state.hash_acc, dropped, digest.clone(), tls.clone(), unsent);
            }
        }
    }

    /// Drop a direct-route pin previously set by [`connect_peer`](Self::connect_peer). The peer
    /// reverts to normal forwarding-target eligibility (flood-relay when not active).
    pub fn disconnect_peer(&self, peer: &crate::node_id::NodeId) {
        self.pinned_peers.pin().remove(peer);
        // B1, M3: a control lane to the peer closes too (it reopens on the next control frame).
        self.task_ctx.control_lane.evict(peer);
        // §226's review, R2-S1: a data writer backing off no longer closes on idle, so the pin's writer to a peer this
        // node cannot dial would stay until an eviction or shutdown. Dropping the pin ends it; a connected or dialling
        // writer is left to idle out as before. A writer that connects between the read and the eviction is ended too,
        // and the peer's next frame spawns another.
        if self.peer_writers.pin().get(peer).is_some_and(|e| e.backing_off.load(std::sync::atomic::Ordering::Acquire)) {
            mycelium_core::writer::evict_peer_writer(&self.peer_writers, peer);
        }
    }

    /// Returns the groups this node has currently joined.
    ///
    /// Reflects the local [`Boundary`](crate::signal::Boundary) state at the moment of the call. Useful for
    /// diagnostics and Layer 3 routing decisions that depend on group membership.
    pub fn groups(&self) -> Vec<Arc<str>> {
        self.task_ctx.signal_boundary.read().groups.iter().cloned().collect()
    }

    /// Returns per-peer cumulative drop counts (only peers with at least one drop).
    ///
    /// Each entry is the total number of gossip frames dropped to that peer due to
    /// reconnect backoff since the peer writer was last spawned. Useful for identifying
    /// slow or unreachable peers that inflate the global `dropped_frames` counter.
    ///
    /// Data writers only: a control lane's lost copies are counted apart, in
    /// `SystemStats::control_lane_dropped` (B1).
    pub fn peer_drop_counts(&self) -> Vec<(crate::node_id::NodeId, u64)> {
        use std::sync::atomic::Ordering;
        self.peer_writers.pin()
            .iter()
            .map(|(k, v)| (k.clone(), v.dropped.load(Ordering::Relaxed)))
            .filter(|(_, n)| *n > 0)
            .collect()
    }
}
