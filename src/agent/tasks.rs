use crate::connection::{handle_connection, ConnContext};
use crate::stream::GossipStream;
use crate::tls::NodeTls;
use crate::error::GossipError;
use crate::framing::{ForwardHint, WireMessage};
use mycelium_core::framing::CallName;
use crate::locality::LocalityPath;
use crate::node_id::NodeId;
use crate::seen::ShardedSeen;
use crate::signal::SignalHandlers;
use crate::store::intern_pool_len;
use crate::config::resolved_fanout;
use crate::writer::{evict_peer_writer, get_or_spawn_writer, reap_finished_writers, request_state, retire_peer_writer, WriterEntry};
use mycelium_core::bounds::IndividualDoor;
use super::parked::{Parked, ParkedFrame};
use ahash::{AHashMap, AHashSet};
use bytes::Bytes;
use std::{
    net::SocketAddr,
    sync::{
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
        Arc,
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use tokio::{
    net::TcpListener,
    sync::{watch, Semaphore},
    task::JoinSet,
    time,
};
use tracing::{debug, error, warn};

/// The inventory's named RNG streams (§2.2) used here: peer selection and shuffles draw from
/// `select`, tick jitter from `jitter`. Separate streams so adding a shuffle does not move a
/// jitter, and a scenario replay attributes a divergence to the code that actually changed.
const SELECT_STREAM: &str = "select";
/// Tick jitter's stream.
const JITTER_STREAM: &str = "jitter";


// ── Liveness guards ────────────────────────────────────────────────────────────

/// Clears an `AtomicBool` liveness flag on drop — handles both clean exit and panics.
pub(super) struct AliveGuard(pub(super) Arc<AtomicBool>);
impl Drop for AliveGuard {
    fn drop(&mut self) {
        // Relaxed: liveness flags are purely diagnostic (read by system_stats()).
        // No ordering invariant depends on them — a brief observation lag is acceptable.
        self.0.store(false, Ordering::Relaxed);
    }
}

/// Decrements the listener count on drop and logs an error if the exit was unexpected.
/// Ensures the count is always balanced even on panics.
pub(super) struct ListenerGuard {
    pub(super) count:       Arc<AtomicUsize>,
    pub(super) shutdown_tx: Arc<watch::Sender<bool>>,
}
impl Drop for ListenerGuard {
    fn drop(&mut self) {
        // Relaxed: diagnostic counter read by system_stats(); no ordering dependency.
        let prev = self.count.fetch_sub(1, Ordering::Relaxed);
        if !*self.shutdown_tx.borrow() {
            if prev == 1 {
                error!("All listener tasks exited unexpectedly; node can no longer accept inbound connections");
            } else {
                error!("Listener task exited unexpectedly; {} listener task(s) remain", prev - 1);
            }
        }
    }
}

// ── Listener context ───────────────────────────────────────────────────────────

/// Bundled context cloned into every listener task.
///
/// Embeds a [`ConnContext`] for the 17 fields shared with connection handlers,
/// plus 4 listener-only fields. This eliminates the structural duplication that
/// existed when both structs listed the same Arcs independently.
#[derive(Clone)]
pub(super) struct ListenerContext {
    pub(super) conn:           ConnContext,
    pub(super) conn_sem:       Arc<Semaphore>,
    pub(super) listener_alive: Arc<AtomicUsize>,
    pub(super) max_conn:       usize,
    /// Bind address for listener restart on fatal accept error.
    pub(super) addr:           SocketAddr,
    /// TCP accept-queue depth used when recreating the listener socket.
    pub(super) tcp_backlog:    u32,
    /// Optional TLS server config for mTLS peer connections.
    pub(super) tls:            Option<Arc<NodeTls>>,
}

// ── Task implementations ───────────────────────────────────────────────────────

pub(super) async fn run_listener_task(mut listener: TcpListener, lctx: ListenerContext) {
    let ListenerContext { conn, conn_sem, listener_alive, max_conn, addr, tcp_backlog, tls } = lctx;
    let mut shutdown_rx = conn.shutdown.subscribe();
    let mut conn_set: JoinSet<()> = JoinSet::new();
    let mut retry_delay = false;
    let mut need_restart = false;
    listener_alive.fetch_add(1, Ordering::Relaxed);
    let _guard = ListenerGuard { count: Arc::clone(&listener_alive), shutdown_tx: Arc::clone(&conn.shutdown) };
    let mut restart_backoff = Duration::from_millis(100);

    loop {
        if retry_delay {
            retry_delay = false;
            tokio::select! {
                _ = time::sleep(Duration::from_millis(50)) => {}
                _ = shutdown_rx.wait_for(|v| *v) => break,
            }
        }

        // Restart path: backoff sleep then rebind the socket.
        // Handled at the top of the loop (outside any select!) to avoid nested borrows.
        if need_restart {
            need_restart = false;
            if *shutdown_rx.borrow() { break; }
            time::sleep(restart_backoff).await;
            if *shutdown_rx.borrow() { break; }
            restart_backoff = (restart_backoff * 2).min(Duration::from_secs(30));
            match new_listener(addr, tcp_backlog).await {
                Ok(new) => {
                    listener = new;
                    error!("Listener on {} restarted successfully", addr);
                }
                Err(e) => {
                    error!("Listener restart failed for {}: {}; retrying", addr, e);
                    need_restart = true;
                }
            }
            continue;
        }

        tokio::select! {
            result = listener.accept() => {
                match result {
                    Ok((socket, peer_addr)) => {
                        restart_backoff = Duration::from_millis(100);
                        if let Err(e) = socket.set_nodelay(true) {
                            warn!("set_nodelay failed for {}: {}", peer_addr, e);
                        }
                        let cfg = &conn.task_ctx.config;
                        let Some(source) = conn.task_ctx.transport_bounds
                            .admit_source(peer_addr.ip(), cfg.max_connections_per_source) else {
                            debug!("max_connections_per_source reached for {}; dropping", peer_addr.ip());
                            continue;
                        };
                        match Arc::clone(&conn_sem).try_acquire_owned() {
                            Ok(permit) => {
                                let links = &conn.task_ctx.transport_bounds.inbound_links;
                                let place = links.opened(conn_sem.available_permits(), max_conn);
                                conn_set.spawn(serve_inbound((permit, source, place), socket, peer_addr, conn.clone(), tls.clone()));
                                links.make_room(conn_sem.available_permits(), max_conn);
                            }
                            Err(_) => {
                                drop(source);
                                // Too late for this one; its next dial finds a slot if a caller's could be freed.
                                conn.task_ctx.transport_bounds.inbound_links.make_room(0, max_conn);
                                warn!("Connection limit ({}) reached, dropping {}", max_conn, peer_addr);
                            }
                        }
                    }
                    Err(e) => {
                        use std::io::ErrorKind;
                        if matches!(e.kind(), ErrorKind::InvalidInput | ErrorKind::InvalidData) {
                            error!("Fatal accept error on {}: {}; restarting in {:?}", addr, e, restart_backoff);
                            need_restart = true;
                        } else {
                            warn!("Accept error (transient, retrying in 50ms): {}", e);
                            retry_delay = true;
                        }
                    }
                }
                while conn_set.try_join_next().is_some() {}
            }
            _ = shutdown_rx.wait_for(|v| *v) => break,
        }
    }

    while conn_set.join_next().await.is_some() {}
}

#[allow(clippy::too_many_arguments)]
/// Shared context for the gossip-shard family — built once in `start_gossip_loop`, cloned
/// per shard (every field is `Arc`/`Copy`/cheap-`Clone`). Same idiom as `ListenerContext`:
/// field-name initialization makes the silent positional swap impossible (`dropped_frames`
/// vs `individual_flood_fallbacks` and `backoff` vs `idle_timeout` are same-typed pairs
/// that would compile swapped as positional args), and the next `pinned_peers`-style
/// addition is one field + one init line instead of a multi-file positional thread.
/// Per-spawn values (`shard_idx`, `gossip_rx`, `peer_list_rx`, `alive`) stay positional.
#[derive(Clone)]
pub(super) struct GossipShardContext {
    // identity + routing state
    pub(super) self_id:         NodeId,
    /// The names of the peers' processes: a call that leaves by relays carries one.
    pub(super) names:           Arc<mycelium_core::process::Names>,
    /// Looks for a peer's name once more (`mycelium_core::ops::seek_process`), for the signals held until it is known.
    pub(super) seek_name:       Arc<dyn Fn(&NodeId) + Send + Sync>,
    pub(super) bootstrap_peers: Arc<[NodeId]>,
    pub(super) peer_writers:    Arc<papaya::HashMap<NodeId, WriterEntry>>,
    pub(super) pinned_peers:    Arc<papaya::HashMap<NodeId, ()>>,
    /// #874 PR 3a: the electorate routes, a third kind of direct route for an `Individual` frame (§227).
    pub(super) electorate_routes: Arc<super::electorate_routes::ElectorateRoutes>,
    pub(super) prefix_index:    Arc<crate::store::PrefixIndex>,
    pub(super) grp_generation:  Arc<AtomicU64>,
    pub(super) self_locality:   Option<LocalityPath>,
    pub(super) peer_localities: Arc<papaya::HashMap<NodeId, LocalityPath>>,
    // policy knobs
    pub(super) backoff:                Duration,
    pub(super) idle_timeout:           mycelium_core::writer::WriterTiming,
    pub(super) max_forwarding_peers:   usize,
    pub(super) group_aware_forwarding: bool,
    pub(super) epidemic_extra_peers:   usize,
    // counters + lifecycle
    pub(super) dropped_frames:             Arc<AtomicU64>,
    /// The node's outbound count (`mycelium_core::outbound`): each frame this shard hands to a writer is
    /// counted before its own copy is released.
    pub(super) unsent:                     mycelium_core::outbound::Unsent,
    pub(super) individual_flood_fallbacks: Arc<AtomicU64>,
    pub(super) shutdown_tx:                Arc<watch::Sender<bool>>,
    pub(super) hot:                        Arc<mycelium_core::context::HotConfig>,
    pub(super) tls:                        Option<Arc<NodeTls>>,
    /// The links this node opens to call peers outside its forwarding set; `None` in tests that call nobody.
    pub(super) calls:                      Option<mycelium_core::outbound::Calls>,
}

/// **Test-only** pause, per node (`NodeId` as a string), after a shard worker dequeues a frame and before
/// it hands the frame to any writer — so a test can hold a frame in the shard's hand while the node shuts down.
/// Blocking, as the real hand-off is: no await sits between the dequeue and the hand-off.
#[cfg(test)]
pub(crate) static TEST_SHARD_PAUSE_MS: std::sync::LazyLock<papaya::HashMap<String, u64>> =
    std::sync::LazyLock::new(papaya::HashMap::new);

/// **Test-only** answer for a shard worker's writer lookup, per peer (`NodeId` as a string), in place of
/// `get_or_spawn_writer` — so a test can hand the worker no writer, or a closed one, without a shutdown or a race (#953).
#[cfg(test)]
#[allow(clippy::type_complexity)]
pub(crate) static TEST_WRITER_FOR: std::sync::LazyLock<
    papaya::HashMap<String, Arc<dyn Fn() -> Option<mycelium_core::outbound::WriterTx> + Send + Sync>>,
> = std::sync::LazyLock::new(papaya::HashMap::new);

/// **Test-only** tally of the frames a node hands to its peer writers, and of the consensus messages it
/// decodes (#874 PR 1, `docs/design/consensus-votes-individual.md` § Measured). Keyed by node (`NodeId` as a
/// string), so tests running in parallel never count each other's frames; a node with no entry pays one
/// map lookup per frame and nothing else. Never in a shipped build.
#[cfg(all(test, feature = "consensus"))]
pub(crate) mod send_tally {
    use std::sync::{atomic::{AtomicU64, Ordering}, Arc, LazyLock};

    /// One node's counts, and how its frames are labelled. A classifier returning `None` leaves the frame
    /// uncounted.
    pub(crate) struct Tally {
        /// Labels one frame the shard is about to hand to writers: the node, then the encoded frame.
        pub(crate) classify_frame:  fn(&crate::node_id::NodeId, &[u8]) -> Option<String>,
        /// Labels one signal the consensus engine decodes (and, under `[tls]`, verifies).
        pub(crate) classify_decode: fn(&crate::node_id::NodeId, &crate::signal::Signal) -> Option<String>,
        pub(crate) counts:          papaya::HashMap<String, Arc<AtomicU64>>,
    }

    impl Tally {
        /// Release, paired with [`snapshot`](Self::snapshot)'s Acquire: a reader that sees a count also sees every
        /// count this thread made before it (a frame's sends before its `done|`). The measurement's double collect
        /// (`consensus_vote_cost_tests::consistent_snapshot`) relies on that order to read one instant; with Relaxed,
        /// a weakly ordered CPU could show a new `done|` beside an old send count in both reads.
        pub(crate) fn count(&self, label: &str) {
            // `get_or_insert_with` is retry-safe: the closure only builds a zero counter.
            let c = Arc::clone(self.counts.pin().get_or_insert_with(label.to_string(), || Arc::new(AtomicU64::new(0))));
            c.fetch_add(1, Ordering::Release);
        }
        pub(crate) fn snapshot(&self) -> Vec<(String, u64)> {
            self.counts.pin().iter().map(|(k, v)| (k.clone(), v.load(Ordering::Acquire))).collect()
        }
    }

    pub(crate) static TALLIES: LazyLock<papaya::HashMap<String, Arc<Tally>>> = LazyLock::new(papaya::HashMap::new);

    /// Counts `done|<label>` when dropped: held for one frame's handling in the shard, so a frame whose `frame|`
    /// count has no matching `done|` count is still being handed to writers. Every exit from the iteration drops it.
    pub(crate) struct Done(pub(crate) Arc<Tally>, pub(crate) String);

    impl Drop for Done {
        fn drop(&mut self) {
            self.0.count(&format!("done|{}", self.1));
        }
    }

    /// The tally registered for `node`, if any.
    pub(crate) fn for_node(node: &crate::node_id::NodeId) -> Option<Arc<Tally>> {
        TALLIES.pin().get(&node.to_string()).cloned()
    }
}

pub(super) async fn run_gossip_shard(
    shard_idx:        usize,
    mut gossip_rx:    mycelium_core::outbound::CountedRx<(Bytes, u64, ForwardHint)>,
    mut peer_list_rx: watch::Receiver<Arc<[NodeId]>>,
    alive:            Arc<AtomicBool>,
    ctx:              GossipShardContext,
) {
    let GossipShardContext {
        self_id, names, seek_name, bootstrap_peers, peer_writers, pinned_peers, electorate_routes, prefix_index, grp_generation,
        self_locality, peer_localities, backoff, idle_timeout, max_forwarding_peers,
        group_aware_forwarding, epidemic_extra_peers, dropped_frames, unsent,
        individual_flood_fallbacks, shutdown_tx, hot, tls, calls,
    } = ctx;
    alive.store(true, Ordering::Relaxed);
    let _alive_guard = AliveGuard(Arc::clone(&alive));
    let mut shutdown_rx = shutdown_tx.subscribe();
    let mut cached_peer_list: Arc<[NodeId]> = peer_list_rx.borrow().clone();
    let mut targets: AHashSet<NodeId> = AHashSet::new();
    targets.extend(bootstrap_peers.iter().cloned());
    let remaining = max_forwarding_peers.saturating_sub(targets.len());
    targets.extend(cached_peer_list.iter().take(remaining).cloned());
    // Sender plus the kernel stream it records on — see `writer_stream`; the name is built once
    // per peer, and dies with the sender it names.
    let mut sender_cache: AHashMap<NodeId, (mycelium_core::outbound::WriterTx, Arc<str>)> = AHashMap::new();
    // Per-group member set cache. Keyed by group name; value is (generation, member set).
    // Invalidated whenever grp_generation advances (any grp/ KV change).
    let mut group_member_cache: AHashMap<Arc<str>, (u64, AHashSet<NodeId>)> = AHashMap::new();
    // Test-only (#874 PR 1): the label the current frame's sends are counted under, set per frame below.
    #[cfg(all(test, feature = "consensus"))]
    let mut tally_label: Option<(Arc<send_tally::Tally>, String)>;

    // The `Individual` frames this shard loses, by door; whether the frame in hand is one; and how many hand-offs to a
    // writer it has had, taken or refused.
    let note_individual = |door: IndividualDoor, target: &NodeId| {
        if let Some(d) = idle_timeout.individual_drops.as_ref() { d.note(door, 1, target); }
    };
    let mut individual: bool;
    let mut about_names: bool;
    let mut hand_offs: usize;
    // How many of them a writer took.
    let taken = std::cell::Cell::new(0usize);
    // This node's own `Individual` frames that no peer could be handed to ([`Parked`]), and those to route again.
    let mut parked = Parked::default();
    let mut again: std::collections::VecDeque<ParkedFrame> = std::collections::VecDeque::new();
    let mut peer_list_open = true;
    let mut learned = names.learned();
    // When the names that held signals wait for are looked for again, in monotonic nanoseconds.
    let mut seek_at: Option<u64> = None;
    const SEEK_MS: u64 = mycelium_core::process::ASK_AGAIN_NS / 1_000_000;
    // What a writer that is backing off is handed when relays carry the frame: something to redial for, which changes
    // nothing at a peer that knows this node.
    let redial = mycelium_core::codec::wire_to_bytes(&WireMessage::Ping { sender: self_id.clone(), known_peers: Vec::new() });

    // The writer for `peer`: `get_or_spawn_writer`, or in a test the hook's answer (`TEST_WRITER_FOR`).
    macro_rules! writer_for {
        ($peer:expr) => {{
            let peer: &NodeId = $peer;
            #[cfg(test)]
            let hooked = TEST_WRITER_FOR.pin().get(&peer.to_string()).cloned();
            #[cfg(not(test))]
            let hooked: Option<fn() -> Option<mycelium_core::outbound::WriterTx>> = None;
            match hooked {
                Some(h) => h(),
                None => get_or_spawn_writer(
                    peer, &peer_writers, hot.writer_depth(), backoff, &idle_timeout, &shutdown_tx, &dropped_frames, tls.clone(), &unsent,
                ),
            }
        }};
    }
    // A copy no writer took, counted (#953) — unless the node is stopping: the stop is why there is no writer, or why
    // the writer closed, and a clean shutdown is not a loss (#953's review).
    macro_rules! count_unhanded {
        () => {
            if !*shutdown_tx.borrow() { dropped_frames.fetch_add(1, Ordering::Relaxed); }
        };
        ($peer:expr) => {
            count_unhanded!();
            if individual && !*shutdown_tx.borrow() { note_individual(IndividualDoor::WriterFull.of(about_names), $peer); }
        };
    }

    macro_rules! send_to_peer {
        ($peer:expr, $data:expr) => {{
            let peer: &NodeId = $peer;
            hand_offs += 1;
            let (tx, stream) = if let Some(e) = sender_cache.get(peer) {
                e.clone()
            } else {
                let Some(t) = writer_for!(peer) else {
                    // No writer to take this peer's copy: the node is shutting down, or the writer this claim spawned
                    // was replaced before it could install it and its successor's queue is already closed. Counted
                    // (#953): this `continue` was silent.
                    count_unhanded!(peer);
                    debug!("No writer for {}; frame dropped", peer);
                    continue;
                };
                let e = (t, writer_stream("forward", peer));
                sender_cache.insert(peer.clone(), e.clone());
                e
            };
            match tx.try_send_counted(&stream, $data.clone()) {
                mycelium_core::sim_seam::ChanVerdict::Sent => {
                    taken.set(taken.get() + 1);
                    #[cfg(all(test, feature = "consensus"))]
                    if let Some((t, l)) = &tally_label { t.count(l); }
                }
                mycelium_core::sim_seam::ChanVerdict::Full => {
                    dropped_frames.fetch_add(1, Ordering::Relaxed);
                    if individual { note_individual(IndividualDoor::WriterFull.of(about_names), peer); }
                    warn!("Peer writer channel full, dropping forward to {}", peer);
                }
                mycelium_core::sim_seam::ChanVerdict::Closed => {
                    debug!("Peer writer for {} closed; respawning and retrying", peer);
                    sender_cache.remove(peer);
                    let Some(new_tx) = writer_for!(peer) else {
                        // As above: no writer to respawn (shutdown, or a lost claim). Counted (#953).
                        count_unhanded!(peer);
                        debug!("No writer to respawn for {}; frame dropped", peer);
                        continue;
                    };
                    sender_cache.insert(peer.clone(), (new_tx.clone(), Arc::clone(&stream)));
                    // The retry is a second event on the *same* stream: same peer, same logical
                    // channel, and the trace orders the two.
                    match new_tx.try_send_counted(&stream, $data.clone()) {
                        mycelium_core::sim_seam::ChanVerdict::Sent => {
                            taken.set(taken.get() + 1);
                            #[cfg(all(test, feature = "consensus"))]
                            if let Some((t, l)) = &tally_label { t.count(l); }
                        }
                        mycelium_core::sim_seam::ChanVerdict::Full => {
                            dropped_frames.fetch_add(1, Ordering::Relaxed);
                            if individual { note_individual(IndividualDoor::WriterFull.of(about_names), peer); }
                            warn!("Respawned writer for {} is full; frame dropped", peer);
                        }
                        mycelium_core::sim_seam::ChanVerdict::Closed => {
                            // The writer handed back stopped between the claim's check and this send. Counted as its
                            // full sibling is (#953): this arm only logged at debug.
                            count_unhanded!(peer);
                            warn!("Respawned writer for {} closed immediately; frame dropped", peer);
                        }
                    }
                }
            }
        }};
    }

    // Whether an `Individual` frame may take the direct route to `peer` (a forwarding target, a pin or an electorate
    // route, §227), §226: yes unless its live writer is **backing off** (its last connect or write failed,
    // `WriterEntry::backing_off`) — a connected writer, one still on its first dial, and no writer at all (the next
    // frame spawns one, which dials) take it, as before §226. **So does one backing off because the peer's process was gone**
    // (`PeerLink::found_gone`: its port refused, or it closed the connection): no relay reaches a process that is not there,
    // and after a restart every node's writer is in this state, so a frame flooded with no copy to the writer was left by
    // each node to the others and carried by none; flooded *with* one, it could run in two processes. The entry is read once, and the shard's cached sender
    // for `peer` is checked against it (§226's review, M1): a cached queue of a writer since replaced is swapped for
    // the entry's, so the state judged is the state of the queue the frame goes into; with no live entry the cached
    // sender is dropped and the next lookup spawns. A snapshot all the same: a writer whose dial fails after the read takes the frame in hand with it
    // (counted), and the frames after it flood.
    macro_rules! direct_route_usable {
        ($peer:expr) => {{
            let peer: &NodeId = $peer;
            let guard = peer_writers.pin();
            match guard.get(peer).filter(|e| e.is_live()) {
                Some(e) => {
                    if sender_cache.get(peer).is_some_and(|(tx, _)| !tx.same_channel(&e.tx)) {
                        sender_cache.insert(peer.clone(), (e.tx.clone(), writer_stream("forward", peer)));
                    }
                    !e.backing_off.load(Ordering::Acquire) || e.link.found_gone()
                }
                None => {
                    sender_cache.remove(peer);
                    true
                }
            }
        }};
    }

    // Whether a peer that is **only** an electorate route (neither a forwarding target nor pinned) may take its direct
    // route: only while its writer is **connected** (#1013's review, S1). A route is warmed at the proposal, ahead of the
    // promise, so its writer is usually still dialling when the promise leaves; under §226's rule a dialling writer is
    // direct, and a dial that failed lost the promise (and a `PROPOSE`'s votes) that flooded before routes. Dialling,
    // backing off or ended, the frame floods and the writer is handed its copy (below), so it connects. The cached
    // sender is checked against the entry, as in `direct_route_usable!`.
    macro_rules! route_connected {
        ($peer:expr) => {{
            let peer: &NodeId = $peer;
            let guard = peer_writers.pin();
            match guard.get(peer).filter(|e| e.is_live()) {
                Some(e) => {
                    if sender_cache.get(peer).is_some_and(|(tx, _)| !tx.same_channel(&e.tx)) {
                        sender_cache.insert(peer.clone(), (e.tx.clone(), writer_stream("forward", peer)));
                    }
                    e.connected.load(Ordering::Acquire) && !e.backing_off.load(Ordering::Acquire)
                }
                None => {
                    sender_cache.remove(peer);
                    false
                }
            }
        }};
    }

    macro_rules! take_peer_list {
        () => {{
            cached_peer_list = peer_list_rx.borrow_and_update().clone();
            // The published list IS the bounded active set (WS-B M4): use it directly
            // as the forwarding fan-out. Bootstrap peers are NOT re-pinned here — the
            // health monitor keeps them in the active set only while still discovering,
            // then de-pins them, so a well-known seed stops being a forwarding target
            // for every node (which would pin O(N) inbound connections on it).
            targets.clear();
            targets.extend(cached_peer_list.iter().take(max_forwarding_peers).cloned());
            sender_cache.retain(|k, _| targets.contains(k));
            // A peer called from outside the set that is in it now has a member's link, which does not close after a call.
            for t in &targets {
                if let Some(e) = peer_writers.pin().get(t) && e.link.is_called() { e.link.set_called(false); }
                if let Some(c) = calls.as_ref() { c.in_the_set(t); }
            }
            // Whoever reads the change routes the held frames again: a new frame may read it before the `changed` arm.
            again.extend(parked.take_all());
        }};
    }

    // Gives `peer`'s writer something to redial for, if nothing waits in its queue already.
    macro_rules! nudge {
        ($peer:expr) => {{
            let peer: &NodeId = $peer;
            if let Some(tx) = writer_for!(peer)
                && tx.capacity() == tx.max_capacity()
            {
                let _ = tx.try_send_counted(&writer_stream("redial", peer), redial.clone());
            }
        }};
    }

    // A frame that is no longer held, by what it waited for.
    macro_rules! note_given_up {
        ($frame:expr) => {{
            let f: &ParkedFrame = $frame;
            if let Some(target) = f.target() {
                let door = if f.nameless { IndividualDoor::Unnamed } else { IndividualDoor::NoRoute };
                note_individual(door.of(mycelium_core::framing::about_names(&f.data)), target);
            }
        }};
    }

    // An `Individual` frame that had no peer to go to (none was tried). This node's own waits for the forwarding set to
    // change; another node's ends here, and is counted.
    macro_rules! settle {
        ($data:expr, $sender_hash:expr, $hint:expr, $name:expr, $since:expr, $until:expr, $reply:expr, $sealed:expr) => {
            if hand_offs == 0
                && let ForwardHint::Individual(target) = &$hint
                && target.id_hash() != $sender_hash
            {
                if $sender_hash != self_id.id_hash() {
                    note_individual(IndividualDoor::RelayNoRoute.of(mycelium_core::framing::about_names(&$data)), target);
                } else {
                    // It waits for the name if there is a road and no name for it; else for the road.
                    let nameless = $name == Some(CallName::AsKnown) && !targets.is_empty() && names.of(target).is_none();
                    let f = ParkedFrame { data: $data.clone(), sender_hash: $sender_hash, hint: $hint.clone(), name: $name, nameless, since: $since, until: $until, reply: $reply, sealed: $sealed.clone() };
                    for gone in parked.park(f, nameless) { note_given_up!(&gone); }
                }
            }
        };
    }

    loop {
        // Here and not in an arm below: new frames come first there, and a steady stream of them must not keep a held one waiting.
        if parked.first_left_ms().is_some() {
            if learned.has_changed().unwrap_or(false) {
                learned.borrow_and_update();
                again.extend(parked.take_all());
            }
            let nameless = if targets.is_empty() { Vec::new() } else { parked.nameless() };
            if nameless.is_empty() {
                seek_at = None;
            } else if seek_at.is_none_or(|at| mycelium_core::sim_seam::mono_now_ns() >= at) {
                for peer in &nameless { seek_name(peer); }
                seek_at = Some(mycelium_core::sim_seam::mono_now_ns().saturating_add(SEEK_MS * 1_000_000));
            }
        } else {
            seek_at = None;
        }
        // A frame to route again, now that the forwarding set has changed, before any new one.
        let retried = again.pop_front();
        tokio::select! { biased;
            result = async {
                match retried {
                    Some(f) => Some((f, unsent.held_none())),
                    None => gossip_rx.recv().await.map(|((data, sender_hash, hint), held)| {
                        let (hint, name, until, reply, sealed) = match hint {
                            ForwardHint::Own(target, name, until, sealed) => (ForwardHint::Individual(target), Some(name), until, false, sealed),
                            ForwardHint::Reply(target) => (ForwardHint::Individual(target), None, None, true, None),
                            hint => (hint, None, None, false, None),
                        };
                        (ParkedFrame { data, sender_hash, hint, name, nameless: false, since: None, until, reply, sealed }, held)
                    }),
                }
            } => {
                // `_held` keeps this frame counted until its handling ends — after each writer it is
                // handed to has counted its own copy — so the outbound count never reads zero while
                // the frame is between this queue and a writer's (`mycelium_core::outbound`).
                let (frame, _held) = match result {
                    Some(u) => u,
                    None => break,
                };
                // Held too long already, whether its time ended in the wait or just before this change of the set.
                if frame.since.is_some() && frame.left_ms() == 0 {
                    note_given_up!(&frame);
                    continue;
                }
                let ParkedFrame { data, sender_hash, hint, name, since, until, reply, sealed, .. } = frame;
                #[cfg(test)]
                {
                    let pause = TEST_SHARD_PAUSE_MS.pin().get(&self_id.to_string()).copied();
                    if let Some(ms) = pause { std::thread::sleep(std::time::Duration::from_millis(ms)); }
                }
                #[cfg(all(test, feature = "consensus"))]
                {
                    // Each frame is counted once as `frame|<label>` as it enters this node's shard (its emission at
                    // the origin, its relay elsewhere), then once per writer it is handed to, as `<label>`.
                    tally_label = send_tally::for_node(&self_id)
                        .and_then(|t| (t.classify_frame)(&self_id, &data).map(|l| (t, l)));
                    if let Some((t, l)) = &tally_label { t.count(&format!("frame|{l}")); }
                }
                #[cfg(all(test, feature = "consensus"))]
                let _done = tally_label.as_ref().map(|(t, l)| send_tally::Done(Arc::clone(t), l.clone()));

                individual = matches!(hint, ForwardHint::Individual(_) | ForwardHint::Relays(_));
                about_names = individual && mycelium_core::framing::about_names(&data);
                hand_offs = 0;
                taken.set(0);

                if peer_list_rx.has_changed().unwrap_or(false) {
                    take_peer_list!();
                }

                // An Individual frame whose target is THIS node terminated here: both a local
                // self-emit (e.g. mailbox deliver-to-self) and a relayed frame arriving at its
                // destination traverse this queue, because forwarding is unconditional.
                // Forwarding past the target is pure waste — no other node can terminate it, so
                // it floods until seen-set/TTL kill it, and it counts/warns as topology pressure
                // against ourselves (observed in the #161 hosted run, from scenario 10's
                // deliver-to-self). Terminating an *arrived* frame is not a scope-admission
                // decision — admission already delivered it locally; there is nowhere to route.
                if let ForwardHint::Individual(target) = &hint
                    && *target == self_id {
                        continue;
                    }

                // Its target's writer has given it up unsent, so this is its one road.
                if let ForwardHint::Relays(target) = &hint {
                    for peer in targets.iter().filter(|p| *p != target) { send_to_peer!(peer, data); }
                    note_individual(if hand_offs == 0 || taken.get() == 0 { IndividualDoor::NoRoute } else { IndividualDoor::LeftToRelays }, target);
                    nudge!(target);
                    continue;
                }

                // This node's own request or reply.
                let own_call = (until.is_some() || reply) && sender_hash == self_id.id_hash();

                if targets.is_empty() {
                    // A flood frame with no peers is normal during startup;
                    // an Individual frame (RPC/vote) with no peer to go to is held
                    // for one (`settle!`): dropped, its caller sees only a timeout.
                    if let ForwardHint::Individual(target) = &hint {
                        // A pin is a route even with no forwarding targets (early startup, or a node whose only route
                        // is its pin), whatever `group_aware_forwarding` says — with it off, a pin is otherwise never
                        // a route (every frame goes to the forwarding targets), so this is the one place it is (§226).
                        // Direct unless its writer is backing off; then its writer is still handed the copy, so it
                        // redials. There is nothing to flood to, so that copy is counted a fallback — it is the only
                        // hand-off, and a writer in its backoff drops it — as is a frame with no pin, which no
                        // hand-off takes.
                        let pinned = target.id_hash() != sender_hash && pinned_peers.pin().contains_key(target);
                        let direct = pinned && direct_route_usable!(target);
                        if !direct {
                            let c = individual_flood_fallbacks.fetch_add(1, Ordering::Relaxed);
                            if c == 0 || c.is_multiple_of(256) {
                                warn!(target_node = %target, held = !pinned,
                                    "Individual-scoped frame has no forwarding targets: held for a route, or handed to \
                                     its pin's writer in that writer's reconnect backoff");
                            }
                        }
                        if pinned {
                            send_to_peer!(target, data);
                        }
                    }
                    settle!(data, sender_hash, hint, name, since, until, reply, sealed);
                    continue;
                }

                // **What relays are given** (`mycelium_core::process`): this node's own call under the name of the process it is for, or nothing,
                // if it has none. Anything else goes as it is. `data` itself, with no name, is for the peer's own writer alone. **A call that is not
                // signed is signed here**, when it is turned to the relays, and the one that is not goes nowhere then: a name and a signature go together.
                let by_relays = match (&name, &hint) {
                    (Some(name), ForwardHint::Individual(target)) => match name {
                        CallName::Process(p) | CallName::Again(p) => Some(*p),
                        CallName::StraightOnly => None,
                        CallName::AsKnown => names.of(target),
                    }.map(Some),
                    _ => Some(None),
                };
                let given = std::cell::OnceCell::new();
                let relayed = || given.get_or_init(|| match (by_relays, &sealed) {
                    (Some(Some(_)), Some(sealed)) => sealed.bytes(),
                    (Some(Some(p)), None) => mycelium_core::framing::signal_for(&data, p),
                    _ => data.clone(),
                }).clone();
                if by_relays.is_none()
                    && let ForwardHint::Individual(target) = &hint
                    && !(group_aware_forwarding && if targets.contains(target) || pinned_peers.pin().contains_key(target) {
                        direct_route_usable!(target)
                    } else {
                        electorate_routes.contains(target) && route_connected!(target)
                    })
                {
                    let in_set = targets.contains(target) || pinned_peers.pin().contains_key(target);
                    if matches!(name, Some(CallName::StraightOnly)) || (!group_aware_forwarding && targets.contains(target)) {
                        // A peer outside the set is dialled only if this node has reason to know it, as below.
                        let calls = calls.as_ref().filter(|_| !in_set && !electorate_routes.contains(target));
                        let live = peer_writers.pin().get(target).is_some_and(|e| e.is_live());
                        if calls.is_none_or(|c| live || c.may_open(target, false, &peer_writers)) {
                            if let Some(c) = calls { c.used(target); }
                            send_to_peer!(target, data);
                            if calls.is_some() && let Some(e) = peer_writers.pin().get(target) { e.link.set_called(true); }
                        }
                    } else if targets.contains(target) || pinned_peers.pin().contains_key(target) {
                        // Never a dial to an address that only a frame named (`parked`).
                        nudge!(target);
                    }
                    settle!(data, sender_hash, hint, name, since, until, reply, sealed);
                    continue;
                }
                // None: for the peer's own writer alone, if that writer began to back off since it was looked at above.
                let for_relays = by_relays.is_some();

                // Without group-aware forwarding every frame goes to the whole set; but this node's own call to a peer outside it would end there.
                let own_road = own_call && matches!(&hint, ForwardHint::Individual(t) if !targets.contains(t));
                if !group_aware_forwarding && !own_road {
                    for peer in targets.iter().filter(|p| p.id_hash() != sender_hash && for_relays) {
                        send_to_peer!(peer, relayed());
                    }
                } else {
                    match &hint {
                        ForwardHint::All => {
                            for peer in targets.iter().filter(|p| p.id_hash() != sender_hash) {
                                send_to_peer!(peer, data);
                            }
                        }
                        ForwardHint::Individual(target) => {
                            // (self-targeted frames already terminated via the early continue above)
                            if target.id_hash() != sender_hash {
                                // A direct route is a candidate if the target is an active forwarding
                                // target OR was explicitly pinned via `connect_peer` (RPC-heavy pairs,
                                // e.g. a tuple-space secondary → primary — #150). The pin survives the
                                // seed-de-pinning target rebuild, so those RPCs keep a direct route
                                // instead of degrading to flood-relay latency. OR it holds an electorate
                                // route (#874 PR 3a, §227): a proposer whose `Group` proposal this node's
                                // consensus listener admitted, in a group of at most `k` members.
                                let is_target = targets.contains(target);
                                let pinned = pinned_peers.pin().contains_key(target);
                                let routed = electorate_routes.contains(target);
                                // …and is taken unless that peer's writer is backing off (§226,
                                // `direct_route_usable!`). A writer in its backoff drops what it dequeues,
                                // so a frame sent to it alone was lost, never flooded — for as long as this
                                // node could not dial the target, even with relays that reach it.
                                // A forwarding target or a pin by §226's rule; a peer that is only routed while its
                                // writer is connected (`route_connected!`, #1013's review).
                                //
                                // **This node's own call goes straight to its target whether or not it is one of these**
                                // (#1194), as a first contact does: past about nine nodes a newcomer is in nobody's
                                // forwarding set, and a call left to the others ended with them.
                                let in_set = is_target || pinned;
                                let calls = calls.as_ref().filter(|_| own_call);
                                if let Some(c) = calls.filter(|_| in_set || routed) { c.in_the_set(target); }
                                let direct = if in_set {
                                    direct_route_usable!(target)
                                } else {
                                    routed && route_connected!(target) || calls.is_some_and(|c| {
                                        if peer_writers.pin().get(target).is_some_and(|e| e.is_live()) {
                                            direct_route_usable!(target)
                                        } else {
                                            sender_cache.remove(target);
                                            c.may_open(target, reply, &peer_writers)
                                        }
                                    })
                                };
                                if direct {
                                    // Direct route: the targeted-send optimization.
                                    if let Some(c) = calls.filter(|_| !in_set && !routed) { c.used(target); }
                                    // Its writer may give it up to the relays, and only a call that names its process may go there.
                                    let connected = peer_writers.pin().get(target).is_some_and(|e| e.is_live() && e.connected.load(Ordering::Acquire));
                                    if for_relays && calls.is_some_and(|c| c.may_need_relays(target, connected)) {
                                        send_to_peer!(target, relayed());
                                    } else {
                                        send_to_peer!(target, data);
                                    }
                                    if calls.is_some() && let Some(e) = peer_writers.pin().get(target) {
                                        e.link.set_called(!in_set && !routed);
                                    }
                                } else if is_target || pinned || routed {
                                    // A direct route whose writer is backing off (or, for a peer that is only
                                    // routed, not connected): flood, as below, counted as a fallback. The
                                    // writer of a target, a pin or this node's own route is then given something to
                                    // redial for: a writer dials only when it takes a frame, and a backing-off data
                                    // writer does not idle out (§226).
                                    let c = individual_flood_fallbacks.fetch_add(1, Ordering::Relaxed);
                                    if routed { electorate_routes.note_flood(); }
                                    if c == 0 || c.is_multiple_of(256) {
                                        warn!(target_node = %target, count = c + 1,
                                            "Individual-scoped frame's direct route is in its reconnect backoff; \
                                             flooding via relay");
                                    }
                                    // The target's own writer comes last: it needs something to redial for, and is given the
                                    // frame itself only if no relay took it. A relay's copy may reach the target's present
                                    // process before this node's dial reaches the next, which would run it again.
                                    for peer in targets.iter().filter(|p| p.id_hash() != sender_hash && *p != target && for_relays) {
                                        send_to_peer!(peer, relayed());
                                    }
                                    // A target's or a pin's writer redials on every node (§226). A route's only at the
                                    // frame's originator (lead's decision, PR 3b's Undialable cell): a relay holding
                                    // a route to the target added a copy per relayed frame, about 255 sends per
                                    // remote frame against 221 without routes. The originator's own frames still
                                    // drive its route's redial. `sender_hash` is the origin's (a relay passes the
                                    // signal's `sender`, an emit this node's own). `sender` is not authenticated: a
                                    // frame forged with `sender = self` only restores the one copy per frame a
                                    // relay handed before this rule, with no amplification.
                                    let originated = sender_hash == self_id.id_hash();
                                    if is_target || pinned || (routed && originated) {
                                        // The measurement's count of this rule (PR 3b's Undialable cell): each copy
                                        // handed to a peer that is only routed, labelled by whether this node
                                        // originated the frame — a relayed one, which the rule forbids, would show.
                                        #[cfg(all(test, feature = "consensus"))]
                                        if routed && !pinned && !is_target
                                            && let Some((t, l)) = &tally_label
                                        {
                                            t.count(&format!("copy|{}|{l}", if originated { "originated" } else { "relayed" }));
                                        }
                                        if taken.get() == 0 {
                                            send_to_peer!(target, data);
                                        } else {
                                            note_individual(IndividualDoor::LeftToRelays.of(about_names), target);
                                            nudge!(target);
                                        }
                                    }
                                } else {
                                    // No direct route: fall back to unconditional
                                    // flooding so the signal still reaches the
                                    // target via intermediate hops (each applies
                                    // this same rule; seen-set dedups, hop-TTL
                                    // bounds it). Dropping here silently breaks
                                    // RPC requests, RPC responses, and consensus
                                    // votes between non-peered pairs — exactly
                                    // what partial meshes built with
                                    // max_active_connections produce. Forwarding
                                    // must stay unconditional; only *admission*
                                    // is scoped (Boundary::admits).
                                    let c = individual_flood_fallbacks.fetch_add(1, Ordering::Relaxed);
                                    if c == 0 || c.is_multiple_of(256) {
                                        warn!(target_node = %target, count = c + 1,
                                            "Individual-scoped frame has no direct route; \
                                             flooding via relay (topology pressure — consider \
                                             peering RPC-heavy pairs directly)");
                                    }
                                    for peer in targets.iter().filter(|p| p.id_hash() != sender_hash && for_relays) {
                                        send_to_peer!(peer, relayed());
                                    }
                                    if own_call && taken.get() > 0 {
                                        note_individual(IndividualDoor::LeftToRelays.of(about_names), target);
                                        // A link opened for calls dials on, if there is one.
                                        if peer_writers.pin().get(target).is_some_and(|e| e.is_live()) { nudge!(target); }
                                    }
                                }
                            }
                        }
                        // Taken as `Individual` where the frame was received.
                        ForwardHint::Own(..) | ForwardHint::Reply(_) | ForwardHint::Relays(_) => {}
                        ForwardHint::Group(name) => {
                            // Acquire: pairs with Release in store.rs grp_generation.fetch_add.
                            // Ensures that a new gen value is only observed after the grp/ KV
                            // write that caused it is also visible, preventing a stale roster
                            // from being used immediately after a membership change.
                            let current_gen = grp_generation.load(Ordering::Acquire);
                            let members: &AHashSet<NodeId> = {
                                let entry = group_member_cache.entry(Arc::clone(name));
                                let (roster_gen, set) = entry.or_insert((u64::MAX, AHashSet::new()));
                                if *roster_gen != current_gen {
                                    let prefix = crate::signal::grp_prefix(name);
                                    let idx_guard = prefix_index.pin();
                                    *set = idx_guard.get("grp")
                                        .map(|bucket| {
                                            bucket.pin().iter()
                                                .filter_map(|(key, _)| {
                                                    if !key.starts_with(&*prefix) { return None; }
                                                    key[prefix.len()..].parse::<NodeId>().ok()
                                                })
                                                .collect()
                                        })
                                        .unwrap_or_default();
                                    *roster_gen = current_gen;
                                }
                                set
                            };

                            for peer in targets.iter()
                                .filter(|p| p.id_hash() != sender_hash && members.contains(*p))
                            {
                                send_to_peer!(peer, data);
                            }

                            let mut non_members: Vec<&NodeId> = targets.iter()
                                .filter(|p| p.id_hash() != sender_hash && !members.contains(*p))
                                .collect();
                            if !non_members.is_empty() {
                                let k = epidemic_extra_peers.min(non_members.len());
                                // Shuffle first so that peers with equal locality scores
                                // (or no known locality) are picked uniformly across
                                // emissions. When a self_locality is configured, a stable
                                // sort by shared_prefix_len then biases toward topology-
                                // closer peers while preserving random tie-breaking.
                                mycelium_core::sim_seam::rng_shuffle(SELECT_STREAM, &mut non_members);
                                if let Some(self_loc) = self_locality.as_ref() {
                                    let pl_guard = peer_localities.pin();
                                    non_members.sort_by_key(|p| {
                                        let score = pl_guard.get(*p)
                                            .map(|loc| loc.shared_prefix_len(self_loc))
                                            .unwrap_or(0);
                                        std::cmp::Reverse(score)
                                    });
                                }
                                for peer in non_members.iter().take(k) {
                                    send_to_peer!(*peer, data);
                                }
                            }
                        }
                    }
                }
                settle!(data, sender_hash, hint, name, since, until, reply, sealed);
            }
            // After what is queued, which a stopping shard still hands on, and before the parked frames' waits.
            _ = shutdown_rx.wait_for(|v| *v) => break,
            // Parked frames wait for the forwarding set to change…
            changed = peer_list_rx.changed(), if peer_list_open && parked.first_left_ms().is_some() => match changed {
                Ok(()) => take_peer_list!(),
                Err(_) => peer_list_open = false,
            },
            // …or for the name of a peer's process…
            Ok(()) = learned.changed(), if parked.first_left_ms().is_some() => again.extend(parked.take_all()),
            // …or for the first of their times to end, or the next look for a name.
            _ = mycelium_core::sim_seam::sleep_ms("gossip/parked", parked.first_left_ms().unwrap_or(0).min(if seek_at.is_some() { SEEK_MS } else { u64::MAX })),
                if parked.first_left_ms().is_some() =>
            {
                for f in parked.take_expired() {
                    note_given_up!(&f);
                }
            }
        }
    }
    for f in parked.take_all().iter().chain(&again) {
        note_given_up!(f);
    }

    if !*shutdown_rx.borrow() {
        error!("Gossip shard {} exited unexpectedly; set/delete on this shard will be dropped", shard_idx);
    }
}

#[allow(clippy::too_many_arguments)]
/// Sticky reconciliation of the active-connection (ping) target set toward fan-out
/// `k` (WS-B M4 partial mesh). Prefers keeping existing live members — when the set
/// is already at `k` live peers it is a no-op, so there is no per-tick churn. Only
/// the deficit is filled (uniform-random from known peers) or the surplus trimmed.
///
/// Bootstrap peers are retained/added as a *discovery aid* while `retain_bootstrap`
/// is set (the caller passes `known.len() < AUTO_FANOUT_FLOOR` — an absolute floor,
/// so small clusters always keep their seed and only at scale, once a node has
/// discovered enough peers, is the seed de-pinned and sampled like any other peer,
/// stopping it accumulating O(N) inbound connections). Returns `(added, removed)` —
/// the caller fires anti-entropy for newly active peers and evicts the writers of
/// dropped ones.
/// The kernel stream a peer's writer channel records on.
///
/// **Per peer, not one stream for all forwards.** `targets` is an `AHashSet`, whose iteration order
/// is not stable across processes, so a single shared stream would hand one peer's recorded verdict
/// to another — the same argument that makes gossip shards separate streams.
///
/// **Forwards and pings are separate streams even though they share a channel.** They run in two
/// different tasks, and the interleaving of two tasks on one channel is itself nondeterministic;
/// giving each its own sequence is what lets each replay independently.
///
/// Built once per peer and cached beside the sender: the seam takes `&str` eagerly, so a name
/// formatted per frame would allocate on the forwarding path.
fn writer_stream(kind: &str, peer: &NodeId) -> Arc<str> {
    format!("writer/{kind}/{peer}").into()
}

/// The member at `offset` (mod the count) in address order: where a node's walk of its members starts (#937's review,
/// A). The caller draws `offset` at random through the replay seam, so nodes that start together spread their first
/// pulls instead of all starting at the lowest address. `None` when `members` is empty.
fn first_turn<'a>(members: impl Iterator<Item = &'a NodeId>, offset: usize) -> Option<&'a NodeId> {
    let mut sorted: Vec<&'a NodeId> = members.collect();
    if sorted.is_empty() { return None; }
    sorted.sort_by(|a, b| a.as_str().cmp(b.as_str()));
    Some(sorted[offset % sorted.len()])
}

/// The member after `last` in address order, wrapping round to the first: whose turn the non-SWIM periodic re-sync takes
/// (#927, #937's review). `None` when `members` is empty. A member that left the set is simply passed over.
fn next_in_turn<'a>(members: impl Iterator<Item = &'a NodeId>, last: Option<&NodeId>) -> Option<&'a NodeId> {
    let mut first: Option<&'a NodeId> = None;
    let mut next: Option<&'a NodeId> = None;
    for m in members {
        if first.is_none_or(|f| m.as_str() < f.as_str()) { first = Some(m); }
        if let Some(l) = last
            && m.as_str() > l.as_str()
            && next.is_none_or(|n| m.as_str() < n.as_str())
        {
            next = Some(m);
        }
    }
    next.or(first)
}

/// How many members keep a route to each bootstrap peer through the SWIM de-pin (#917): the seed's
/// in-degree when the members' views agree, and so the seed's share of inbound forwarding writers and
/// anti-entropy pulls. Small and constant — below every `k` the fan-out resolves to (≥ 8 by default).
pub(crate) const BOOTSTRAP_KEEPERS: usize = 3;

/// **Test-only**: the nodes that keep no bootstrap peer, as when the nearest members have all lost it from their views (#922).
#[cfg(test)]
pub(crate) static TEST_NO_KEEPERS: std::sync::LazyLock<papaya::HashSet<String>> = std::sync::LazyLock::new(papaya::HashSet::new);

/// A member's rendezvous rank for a bootstrap peer: SHA-256 over both canonical addresses, so every node
/// computes the same rank for the same pair, on any platform and in any process (not `ahash`, whose output
/// depends on the CPU's instruction set). Ties, which need a 64-bit collision, break on the address.
pub(super) fn bootstrap_keeper_rank<'a>(bootstrap: &NodeId, member: &'a NodeId) -> (u64, &'a str) {
    use sha2::{Digest, Sha256};
    let mut h = Sha256::new();
    h.update(b"mycelium/bootstrap-keeper/v1\0");
    h.update(bootstrap.as_str().as_bytes());
    h.update(b"\0");
    h.update(member.as_str().as_bytes());
    let d = h.finalize();
    let mut top = [0u8; 8];
    top.copy_from_slice(&d[..8]);
    (u64::from_be_bytes(top), member.as_str())
}

#[cfg(test)]
/// Whether `me` keeps `bootstrap` in its forwarding set through the de-pin (#917): true iff fewer than
/// `keepers` of the members `me` knows (other than `bootstrap`) rank nearer `bootstrap` than `me` does.
///
/// **A promise about the node's own forwarding only**, computed from its own membership view — no
/// coordinator, no message. Collectively: with agreeing views exactly `keepers` members keep the
/// bootstrap peer — fewer when `select_bootstrap_keeps`' cap binds (k − 1 < the node's kept bootstrap
/// peers: several shared seeds and a small k) — and a view missing a fraction of the membership over-counts (about `keepers / fraction`).
/// **No forwarder can promise the collective "never 0"** (#917's review): at least one member keeps the peer
/// while one of the `keepers` nearest-ranked members still holds it in its own view; when all of them have
/// lost it, a member that holds it still defers to them and no one keeps it. The peer's own
/// `inbound_signal_silent_rounds` is the reading of that case.
pub(crate) fn keeps_bootstrap_route(
    me:        &NodeId,
    bootstrap: &NodeId,
    known:     &AHashSet<NodeId>,
    keepers:   usize,
) -> bool {
    keeper_position(me, bootstrap, known, keepers).is_some()
}

/// How many members of `known` rank nearer `bootstrap` than `me` does, if fewer than `keepers` (else `None`).
fn keeper_position(me: &NodeId, bootstrap: &NodeId, known: &AHashSet<NodeId>, keepers: usize) -> Option<usize> {
    if keepers == 0 || me == bootstrap { return None; }
    let mine = bootstrap_keeper_rank(bootstrap, me);
    let mut nearer = 0usize;
    for p in known {
        if p == bootstrap || p == me { continue; }
        if bootstrap_keeper_rank(bootstrap, p) < mine {
            nearer += 1;
            if nearer >= keepers { return None; }
        }
    }
    Some(nearer)
}

/// The bootstrap peers `me` keeps through the de-pin (#917): each one it holds in its view (`known`) and keeps by
/// [`keeps_bootstrap_route`], **at most `k − 1` of them** (#917's review): a kept peer is pinned in one of the `k`
/// slots, so capping them keeps the active set within `k` — a hard `max_active_connections` stays hard — and leaves
/// at least one slot to the shuffle. Past the cap the best-placed are kept (fewest members nearer, then the rank).
/// **At `k = 1` nothing is kept:** the de-pin applies in full, as before #917, and a seed every node names may again
/// sit in no forwarding set (`inbound_signal_silent_rounds` reports it).
pub(crate) fn select_bootstrap_keeps(
    me:        &NodeId,
    bootstrap: &AHashSet<NodeId>,
    known:     &AHashSet<NodeId>,
    keepers:   usize,
    k:         usize,
) -> AHashSet<NodeId> {
    let cap = k.saturating_sub(1);
    if cap == 0 { return AHashSet::new(); }
    let mut kept: Vec<(usize, u64, &NodeId)> = bootstrap.iter()
        .filter(|b| known.contains(*b))
        .filter_map(|b| keeper_position(me, b, known, keepers).map(|pos| (pos, bootstrap_keeper_rank(b, me).0, b)))
        .collect();
    if kept.len() > cap {
        kept.sort_by(|x, y| (x.0, x.1, x.2.as_str()).cmp(&(y.0, y.1, y.2.as_str())));
        kept.truncate(cap);
    }
    kept.into_iter().map(|(_, _, b)| b.clone()).collect()
}

fn reconcile_active_targets(
    active:           &mut AHashSet<NodeId>,
    known:            &AHashSet<NodeId>,   // current live peers (excludes self)
    bootstrap:        &AHashSet<NodeId>,   // excludes self
    k:                usize,
    retain_bootstrap: bool,
) -> (Vec<NodeId>, Vec<NodeId>) {
    // 1. Retention: keep members still alive; while still discovering also keep
    //    bootstrap peers even if they have not pinged back yet (our only route in).
    let mut removed: Vec<NodeId> = active
        .iter()
        .filter(|p| !(known.contains(*p) || retain_bootstrap && bootstrap.contains(*p)))
        .cloned()
        .collect();
    for p in &removed { active.remove(p); }

    // 2. Candidate pool: known peers not already active; while discovering, bootstrap too.
    let mut pool: Vec<NodeId> = known.iter().filter(|p| !active.contains(*p)).cloned().collect();
    if retain_bootstrap {
        for b in bootstrap {
            if !active.contains(b) && !known.contains(b) { pool.push(b.clone()); }
        }
    }

    // 3. Fill the deficit up to k with uniform-random picks.
    let mut added = Vec::new();
    while active.len() < k && !pool.is_empty() {
        let pick = pool.swap_remove(mycelium_core::sim_seam::rng_usize_below(SELECT_STREAM, pool.len()));
        if active.insert(pick.clone()) { added.push(pick); }
    }

    // 4. Trim the surplus (k shrank) — drop random members, never a bootstrap peer
    //    while still discovering.
    if active.len() > k {
        let drop_n = active.len() - k;
        let mut victims: Vec<NodeId> = active.iter()
            .filter(|p| !(retain_bootstrap && bootstrap.contains(*p)))
            .cloned()
            .collect();
        for i in 0..drop_n.min(victims.len()) {
            let j = i + mycelium_core::sim_seam::rng_usize_below(SELECT_STREAM, victims.len() - i);
            victims.swap(i, j);
            active.remove(&victims[i]);
            removed.push(victims[i].clone());
        }
    }

    (added, removed)
}

/// Evict `peer`'s data writer **and its control lane** (B1, M3): every site that stops writing to a
/// peer closes both connections.
fn evict_links(
    peer_writers: &papaya::HashMap<NodeId, WriterEntry>,
    control_lane: &mycelium_core::control_lane::ControlLane,
    peer:         &NodeId,
) {
    evict_peer_writer(peer_writers, peer);
    control_lane.evict(peer);
}

/// [`evict_links`] for a peer that is alive and only leaves this node's forwarding set: its data writer writes what it
/// has accepted before it stops, within `within` ([`retire_peer_writer`]). The lane carries copies of frames the data
/// path carries too, so it closes at once.
fn retire_links(
    peer_writers: &papaya::HashMap<NodeId, WriterEntry>,
    control_lane: &mycelium_core::control_lane::ControlLane,
    peer:         &NodeId,
    within:       Duration,
) {
    retire_peer_writer(peer_writers, peer, within);
    control_lane.evict(peer);
}

/// **Make this node's connections anew, after its key has changed**: each that stands is closed once its queue is written, and the next frame to the peer opens
/// one under the new key. A connection in use would never end by itself, and under the old key it shows nothing of whose calls these are: the peer would refuse
/// each, and have it again, signed.
#[cfg(feature = "tls")]
pub(super) fn remake_links(ctx: &super::TaskCtx, peer_writers: &papaya::HashMap<NodeId, WriterEntry>) {
    let peers: Vec<NodeId> = peer_writers.pin().keys().cloned().collect();
    for peer in &peers {
        retire_links(peer_writers, &ctx.control_lane, peer, Duration::from_millis(ctx.config.handshake_timeout_ms));
    }
}

#[allow(clippy::too_many_arguments)]
/// Context for the health monitor (spawned once) — same idiom as `GossipShardContext`.
pub(super) struct HealthMonitorContext {
    /// The routes this node asks for, and those it keeps for others (#922).
    pub(super) route_asks:      Arc<mycelium_core::route_ask::RouteAsks>,
    /// The name of this process, which a request for a route carries, and the hops it is given.
    pub(super) names:           Arc<mycelium_core::process::Names>,
    pub(super) own_ttl:         u8,
    /// Remembers the members that time out (`SwimHealth::left`).
    pub(super) health:          Arc<mycelium_core::swim_health::SwimHealth>,
    // identity + peer state
    pub(super) node_id:         NodeId,
    pub(super) bootstrap_peers: Arc<[NodeId]>,
    pub(super) peers:           Arc<papaya::HashMap<NodeId, std::time::Instant>>,
    pub(super) peer_writers:    Arc<papaya::HashMap<NodeId, WriterEntry>>,
    /// The control lanes (B1): every data writer this monitor evicts loses its lane too (M3).
    pub(super) control_lane:    Arc<mycelium_core::control_lane::ControlLane>,
    pub(super) peer_list_tx:    watch::Sender<Arc<[NodeId]>>,
    // shared substrate state
    pub(super) hlc:             Arc<crate::hlc::Hlc>,
    pub(super) kv_state:        Arc<crate::store::KvState>,
    pub(super) hash_acc:        Arc<AtomicU64>,
    pub(super) dropped_frames:  Arc<AtomicU64>,
    /// The node's outbound count, which the pings and state requests this monitor sends raise.
    pub(super) unsent:          mycelium_core::outbound::Unsent,
    pub(super) signal_handlers: Arc<SignalHandlers>,
    // policy knobs
    pub(super) interval_secs:            u64,
    pub(super) backoff:                  Duration,
    pub(super) idle_timeout:             mycelium_core::writer::WriterTiming,
    pub(super) peer_eviction_intervals:  u64,
    pub(super) ping_peer_sample_size:    usize,
    pub(super) max_active_connections:   usize,
    pub(super) gossip_fanout:            usize,
    pub(super) swim_enabled:             bool,
    pub(super) health_check_max_jitter:  u64,
    pub(super) signal_window_secs:       u64,
    // lifecycle
    pub(super) shutdown_tx:          Arc<watch::Sender<bool>>,
    pub(super) hot:                  Arc<mycelium_core::context::HotConfig>,
    pub(super) health_monitor_alive: Arc<AtomicBool>,
    /// Ticks on which the bootstrap de-pin ran (#917) — see `GossipAgent::depin_rounds`.
    pub(super) depin_rounds:         Arc<AtomicU64>,
    /// #874 PR 3a: the electorate routes, whose stale entries each tick releases (§227).
    pub(super) electorate_routes:    Arc<super::electorate_routes::ElectorateRoutes>,
    pub(super) tls:                  Option<Arc<NodeTls>>,
}

pub(super) async fn run_health_monitor(ctx: HealthMonitorContext) {
    let HealthMonitorContext {
        node_id, bootstrap_peers, peers, peer_writers, control_lane, peer_list_tx, hlc, kv_state, hash_acc,
        dropped_frames, unsent, signal_handlers, interval_secs, backoff, idle_timeout,
        peer_eviction_intervals, ping_peer_sample_size, max_active_connections, gossip_fanout,
        swim_enabled, health_check_max_jitter, signal_window_secs, shutdown_tx, hot,
        health_monitor_alive, depin_rounds, electorate_routes, tls, health, route_asks, names, own_ttl,
    } = ctx;
    let bootstrap_set: AHashSet<NodeId> = bootstrap_peers.iter().cloned().collect();
    let mut shutdown_rx = shutdown_tx.subscribe();
    health_monitor_alive.store(true, Ordering::Relaxed);
    let _alive_guard = AliveGuard(Arc::clone(&health_monitor_alive));

    let max_jitter = if health_check_max_jitter > 0 { health_check_max_jitter } else { interval_secs * 500 };
    let jitter_ms = mycelium_core::sim_seam::rng_u64_below(JITTER_STREAM, max_jitter.max(1));
    tokio::select! {
        biased;
        _ = shutdown_rx.wait_for(|v| *v) => return,
        // Through the timer seam (#887): the monitor's first sends and reads follow this wait, so where it ends among
        // the node's other waits is recorded, and a replay takes the same turn.
        _ = mycelium_core::sim_seam::sleep_ms("health/jitter", jitter_ms) => {}
    }

    // Startup anti-entropy pull from the bootstrap peers. Skipped under SWIM: it would
    // make every node open a TCP connection to the (shared) seed at once — the dominant
    // source of the seed's startup connection spike — and under SWIM the initial KV state
    // is instead pulled via anti-entropy on the first forwarding-set members (uniform
    // random), so the seed is not a universal anti-entropy target.
    if !swim_enabled {
        // Ping-before-pull (2026-07-21): announce our NodeId FIRST. Peer learning is
        // Ping-borne — only Ping carries a full NodeId, and the StateRequest below is
        // IGNORED by a receiver that does not know us yet (trusted-domain check). Without
        // this frame, the dialer stayed invisible to its bootstrap until this tick loop's
        // first ping and mute toward it until the bootstrap's — the mailbox_llm cold-start
        // RPC drop. FIFO on the writer channel guarantees the peer processes the Ping
        // (learns us, ping-backs — see the Ping arm) before the StateRequest (now trusted).
        // Carry the peer-exchange sample like every tick ping does (usually empty this
        // early) — an empty-`known_peers` ping is the anomaly that broke introduction
        // (failover_preserves_items_and_ids, 2026-07-21).
        let startup_known: Vec<NodeId> = {
            let guard = peers.pin();
            guard.iter().map(|(id, _)| id.clone()).take(ping_peer_sample_size).collect()
        };
        let hello = mycelium_core::codec::wire_to_bytes(
            &WireMessage::Ping { sender: node_id.clone(), known_peers: startup_known });
        for peer in &bootstrap_set {
            if *peer == node_id { continue; }
            if let Some(tx) = mycelium_core::writer::get_or_spawn_writer(
                peer, &peer_writers, hot.writer_depth(), backoff, &idle_timeout,
                &shutdown_tx, &dropped_frames, tls.clone(), &unsent,
            ) {
                let _ = tx.try_send_counted("writer/hello", hello.clone());
            }
        }
        // Send our current Merkle digest so any state restored from WAL/snapshot is not
        // re-pulled; an empty store yields an all-zero digest ⇒ responder full-dumps.
        let digest = crate::store::store_bucket_hashes(&kv_state);
        for peer in &bootstrap_set {
            request_state(peer, &peer_writers, hot.writer_depth(), backoff, &idle_timeout, &shutdown_tx, &node_id, &hash_acc, &dropped_frames, digest.clone(), tls.clone(), &unsent);
        }
    }

    // M10 (WS-C): the tick cadence is live-reconfigurable. We re-read the hot value each loop and
    // recreate the interval only when it changes, so a `TimingIntent` (or local `set_timing`) retunes
    // the health-check cadence with no task restart — preserving the immediate-first-tick + Skip
    // semantics. `0` ⇒ keep the static config value.
    let mut current_health_secs = hot.health_interval_secs(interval_secs);
    // Through the timer seam (item 6): the health cadence is a schedule a replay reproduces.
    let mut ticker = mycelium_core::sim_seam::interval_ms(
        "health/tick",
        current_health_secs.max(1).saturating_mul(1000),
        time::MissedTickBehavior::Skip,
    );
    // With SWIM (M5 cutover) the forwarding set starts empty and is NOT seeded with the
    // bootstrap peers: liveness + discovery ride UDP probing/gossip, so the forwarding
    // fan-out is a pure uniform-random sample of the membership — no node permanently
    // pins the seed (the residual M4 left). Without SWIM, keep the v1 behaviour (seed the
    // ping set with bootstrap so the TCP ping path bootstraps discovery).
    let mut cached_ping_targets: AHashSet<NodeId> =
        if swim_enabled { AHashSet::new() } else { bootstrap_set.clone() };
    cached_ping_targets.remove(&node_id);
    // Bootstrap set excluding self — the discovery-aid set for fan-out reconciliation.
    let bootstrap_no_self: AHashSet<NodeId> =
        bootstrap_set.iter().filter(|p| **p != node_id).cloned().collect();
    let mut last_peer_set: AHashSet<NodeId> = AHashSet::new();
    // #917: the bootstrap peers this node keeps in its active (= forwarding) set through the de-pin — those for
    // which it is one of the `BOOTSTRAP_KEEPERS` nearest members by rendezvous rank (`keeps_bootstrap_route`).
    let mut bootstrap_keeps: AHashSet<NodeId> = AHashSet::new();
    // #917's detector: the inbound signal-frame count at the last tick, and the silent streak since.
    let mut last_inbound_frames: u64 = signal_handlers.inbound_frames();
    let mut inbound_silent_rounds: u64 = 0;
    let mut route_asking = super::inbound_route::InboundRoute::default();
    // Sender plus its kernel stream, as in the forwarding task — a different stream family, because
    // this is a different task sending on the same channel.
    let mut ping_sender_cache: AHashMap<NodeId, (mycelium_core::outbound::WriterTx, Arc<str>)> = AHashMap::new();
    // SWIM anti-entropy de-churning state. `last_anti_entropy` records when we last fired a
    // StateRequest to each peer, so a churning forwarding set cannot re-trigger a sync storm
    // (each re-add used to re-request state, and the responder spawns a persistent idle-timeout
    // reply writer — so a popular peer like the seed accreted O(N) warm writers; Stage-4
    // divergence). The resync cooldown reuses the liveness window: re-sync a forwarding member
    // about once per it.
    let mut last_anti_entropy: AHashMap<NodeId, Instant> = AHashMap::new();
    let resync_cooldown =
        Duration::from_secs(interval_secs.saturating_mul(peer_eviction_intervals).max(1));
    // Without SWIM (#927; #937's review): one periodic pull per window, from the forwarding members in turn. The
    // window starts at the startup pull above; `resync_turn` is the member pulled last (with SWIM, in a tick with no pull
    // due).
    let mut last_periodic_pull: Instant = mycelium_core::sim_seam::mono_instant();
    let mut resync_turn: Option<NodeId> = None;

    loop {
        // M10: adopt a live cadence change on the next cycle (recreate only on change).
        let want_health_secs = hot.health_interval_secs(interval_secs);
        if want_health_secs != current_health_secs {
            current_health_secs = want_health_secs;
            ticker = mycelium_core::sim_seam::interval_ms(
                "health/tick",
                current_health_secs.max(1).saturating_mul(1000),
                time::MissedTickBehavior::Skip,
            );
            tracing::info!(secs = current_health_secs, "M10: health-check interval retuned live");
        }
        tokio::select! {
            biased;
            _ = shutdown_rx.wait_for(|v| *v) => break,
            _ = ticker.tick() => {
                let mut current_peer_set: AHashSet<NodeId> = AHashSet::new();
                let mut known: Vec<NodeId> = Vec::new();
                {
                    let guard = peers.pin();
                    for (id, _) in guard.iter() {
                        known.push(id.clone());
                        current_peer_set.insert(id.clone());
                    }
                }
                // Build the TCP heartbeat ping only when SWIM is off (it owns liveness +
                // discovery otherwise). A serialize failure skips just this tick's ping —
                // the reconcile/eviction below still runs.
                let ping_data: Option<Bytes> = if swim_enabled {
                    None
                } else {
                    for i in 0..ping_peer_sample_size.min(known.len()) {
                        let j = i + mycelium_core::sim_seam::rng_usize_below(SELECT_STREAM, known.len() - i);
                        known.swap(i, j);
                    }
                    known.truncate(ping_peer_sample_size);
                    Some(mycelium_core::codec::wire_to_bytes(
                        &WireMessage::Ping { sender: node_id.clone(), known_peers: known },
                    ))
                };

                // #917's detector, the node's reading about itself: a tick with peers known and no signal frame
                // from any of them since the last extends the streak; a frame resets it.
                let inbound_now = signal_handlers.inbound_frames();
                inbound_silent_rounds = if current_peer_set.is_empty() || inbound_now != last_inbound_frames {
                    0
                } else {
                    inbound_silent_rounds.saturating_add(1)
                };
                last_inbound_frames = inbound_now;
                signal_handlers.set_inbound_silent_rounds(inbound_silent_rounds);
                #[cfg(feature = "metrics")]
                metrics::gauge!("gossip_inbound_signal_silent_rounds").set(inbound_silent_rounds as f64);
                // #922: nobody forwards to this node, and its pulls show that others talk. With SWIM it is a seed that every set gave up; without, a
                // node that joined when every set was full, since nothing is shuffled there.
                // Who knows nobody asks its configured peers, if no `Ping` comes. Not at once as a late joiner does, or a whole fleet would take the seed's
                // three places as it starts.
                let (whom, set) = if swim_enabled || !current_peer_set.is_empty() {
                    (&current_peer_set, crate::config::resolved_fanout(gossip_fanout, max_active_connections, current_peer_set.len()))
                } else {
                    (&bootstrap_no_self, usize::MAX)
                };
                for (member, frame) in route_asking.tick(&route_asks, hlc.decision_now_ms(), whom, (&node_id, names.mine()), (own_ttl, swim_enabled, set)) {
                    if let Some(tx) = mycelium_core::writer::get_or_spawn_writer(
                        &member, &peer_writers, hot.writer_depth(), backoff, &idle_timeout,
                        &shutdown_tx, &dropped_frames, tls.clone(), &unsent,
                    ) {
                        // A member that lost this node from its view learns it again by the `Ping`; without SWIM the request says it itself, and a
                        // Ping would pass for one of a member that forwards.
                        if swim_enabled {
                            let mut some: Vec<NodeId> = current_peer_set.iter().cloned().collect();
                            some.sort_by(|a, b| a.as_str().cmp(b.as_str()));
                            some.truncate(ping_peer_sample_size);
                            let hello = WireMessage::Ping { sender: node_id.clone(), known_peers: some };
                            let _ = tx.try_send_counted("writer/route-ask", mycelium_core::codec::wire_to_bytes(&hello));
                        }
                        let _ = tx.try_send_counted("writer/route-ask", frame);
                    }
                }
                let view_changed = current_peer_set != last_peer_set;
                if view_changed {
                    // Fire a StateRequest for each bootstrap peer that just appeared in the
                    // active peer set (sent us a Ping) for the first time. Handles the reconnect
                    // case where the startup StateRequest's response was dropped by writer
                    // backoff: the peer may already be an active target but is "new" to
                    // last_peer_set, so we re-trigger once the cooldown has cleared.
                    // Skipped under SWIM (same reason as the startup pull): it would re-pin the
                    // shared seed as a universal anti-entropy target.
                    if !swim_enabled {
                        let reconnect_iter = current_peer_set.iter()
                            .filter(|p| bootstrap_set.contains(*p) && !last_peer_set.contains(*p));
                        let mut reconnect_peers = reconnect_iter.peekable();
                        if reconnect_peers.peek().is_some() {
                            let digest = crate::store::store_bucket_hashes(&kv_state);
                            for peer in reconnect_peers {
                                request_state(peer, &peer_writers, hot.writer_depth(), backoff,
                                    &idle_timeout, &shutdown_tx, &node_id, &hash_acc,
                                    &dropped_frames, digest.clone(), tls.clone(), &unsent);
                            }
                        }
                    }
                    last_peer_set = current_peer_set.clone();
                }

                // WS-B M4 partial mesh: reconcile the active-connection set toward the
                // resolved fan-out every tick. Sticky — a no-op once converged — so it does
                // not churn; it only fills the deficit or trims the surplus. Newly active
                // peers get anti-entropy; dropped peers have their writers evicted so the
                // TCP connection actually closes (the connection count is bounded by k, not N).
                let k = resolved_fanout(gossip_fanout, max_active_connections, current_peer_set.len());
                // #917: which of this node's bootstrap peers it keeps a route to, by its own view. A pure
                // function of the membership (and of `k`, itself a function of its size), so recomputed only
                // when the view changes.
                if swim_enabled && view_changed {
                    bootstrap_keeps = select_bootstrap_keeps(
                        &node_id, &bootstrap_no_self, &current_peer_set, BOOTSTRAP_KEEPERS, k);
                }
                #[cfg(test)]
                if TEST_NO_KEEPERS.pin().contains(node_id.as_str()) { bootstrap_keeps.clear(); }
                // The peers that asked this node to forward to them, beside the kept bootstrap peers and within the same bound (#922).
                let bootstrap_keeps = {
                    let mut kept = bootstrap_keeps.clone();
                    for p in route_asks.askers.tick() {
                        if kept.len() + 1 >= k { break; }
                        // Without SWIM also one that has left this node's list: nobody it forwards to may be this node, and our Ping brings it back.
                        if !swim_enabled || current_peer_set.contains(&p) { kept.insert(p); }
                    }
                    kept
                };
                // Without SWIM: keep the seed pinned until we've discovered a healthy number
                // of peers (absolute floor), then de-pin — small clusters stay full mesh.
                // With SWIM: never pin the bootstrap in the forwarding set; discovery is
                // handled by UDP gossip, so the seed is just one uniform-random candidate.
                let retain_bootstrap =
                    !swim_enabled && current_peer_set.len() < crate::config::AUTO_FANOUT_FLOOR;
                // SWIM cutover, part 1 — CONTINUOUS bootstrap de-pin. Every node discovers the
                // seed first and the early greedy fill pins it into all N forwarding sets. The
                // seed is also the one peer every node reliably reaches (it IS the bootstrap), so
                // under membership churn — e.g. UDP-loss-induced false failures transiently
                // shrinking the known-peer pool over the Docker bridge — it keeps getting
                // re-sampled into the forwarding set, and a *one-time* de-pin can never undo that
                // (Stage-4 Docker re-validation: 43/50 workers stayed pinned to the seed even with
                // fully-converged membership). So re-evict the bootstrap every tick once we know
                // more than ~1.33× our forwarding slots. The threshold is `> k + k/3` (not `2k`):
                // SWIM's UDP gossip only converges membership to a sparse value at scale over a
                // lossy bridge (~24 known at N=100), which barely reached the old `2k` so the
                // de-pin never engaged; `k + k/3` engages at that sparse membership while keeping
                // a floor of `> k` (a node needs ≥1 non-bootstrap peer to swap the seed for).
                // Below the threshold (small clusters / a node still discovering) the seed is kept
                // — connectivity over flatness.
                //
                // **Except the keepers (#917).** When every node names the same seed, a de-pin applied by
                // every node left the seed in no node's forwarding set — and that set is the only route a
                // relay or the Individual flood fallback takes, so the seed received nothing. Each node
                // still promises only about its own forwarding: it keeps a bootstrap peer iff, by its own
                // view, it is one of the `BOOTSTRAP_KEEPERS` members nearest that peer by rendezvous rank.
                // With agreeing views exactly that many nodes keep the seed (fewer when the k − 1 cap binds:
                // several shared seeds and a small k), and at least one does while one
                // of the nearest three still holds the seed in its view; when all three have lost it the
                // in-degree can be 0, which the seed reads itself (`inbound_signal_silent_rounds`). A node
                // keeps at most `k − 1` (none at `k = 1`). The seed's load is a constant (≤ an ordinary node's
                // `k`), not `O(N)` — the de-pin's purpose stands.
                let depin_threshold = k + k / 3;
                let depin_active = swim_enabled && k > 0 && current_peer_set.len() > depin_threshold;
                if depin_active {
                    depin_rounds.fetch_add(1, Ordering::Relaxed);
                    for b in &bootstrap_no_self {
                        if bootstrap_keeps.contains(b) { continue; }
                        if cached_ping_targets.remove(b) {
                            ping_sender_cache.remove(b);
                            last_anti_entropy.remove(b);
                            retire_links(&peer_writers, &control_lane, b, idle_timeout.connect);
                        }
                    }
                }
                // SWIM cutover, part 2 — slow uniform shuffle. Drop ONE random member per tick
                // once at capacity so the active set drifts into a moving uniform sample (no
                // member stays permanently retained) WITHOUT the churn storm of the old bulk
                // ~k/3 eviction: every freed slot is re-filled by `reconcile` and each fill used
                // to re-fire anti-entropy, re-warming reply writers cluster-wide. One swap/tick
                // is enough to keep the sample fresh; the decoupled anti-entropy below makes the
                // cost of the swap a single bounded StateRequest, not an O(N) ripple.
                // A kept bootstrap peer (#917) is never the one shuffled out.
                let mut shuffled_out: Option<NodeId> = None;
                let shufflable: Vec<&NodeId> = if swim_enabled && cached_ping_targets.len() >= k && k > 1 {
                    cached_ping_targets.iter().filter(|p| !bootstrap_keeps.contains(*p)).collect()
                } else {
                    Vec::new()
                };
                if !shufflable.is_empty() {
                    let v = shufflable[mycelium_core::sim_seam::rng_usize_below(SELECT_STREAM, shufflable.len())].clone();
                    cached_ping_targets.remove(&v);
                    shuffled_out = Some(v);
                }
                // Reconcile toward `k`. Once de-pinning, exclude the bootstrap from the candidate
                // POOL too — not just the active set — otherwise reconcile re-adds it at `k/known`,
                // which at the sparse scale-membership SWIM reaches (known ≪ N) wildly
                // over-represents the seed (e.g. k=12 of known=24 ⇒ a 50% re-add rate, so the seed
                // stays pinned on ~half the cluster despite the de-pin). Excluding it from the pool
                // keeps the seed's fan-in flat (independent of N), not `k/known` — but not zero: the
                // keepers below forward to it, or nothing would reach it (#917).
                //
                // A keeper (#917) pins its kept bootstrap peers into the set first and passes them to
                // reconcile as the retained set, so the trim never drops them; a node that keeps none
                // reconciles exactly as before.
                let mut pinned_now: Vec<NodeId> = Vec::new();
                for b in &bootstrap_keeps {
                    if cached_ping_targets.insert(b.clone()) { pinned_now.push(b.clone()); }
                }
                let (mut added, removed) = if depin_active {
                    let mut pool = current_peer_set.clone();
                    for b in &bootstrap_no_self {
                        if !bootstrap_keeps.contains(b) { pool.remove(b); }
                    }
                    reconcile_active_targets(&mut cached_ping_targets, &pool, &bootstrap_keeps, k, true)
                } else if swim_enabled {
                    reconcile_active_targets(&mut cached_ping_targets, &current_peer_set, &bootstrap_keeps, k, true)
                } else {
                    // Who asked has its place, three at most; for it somebody else goes, a configured peer that is heard last. While this node still
                    // discovers, it keeps the configured peers whether it has heard them or not.
                    let mut kept = bootstrap_keeps.clone();
                    for b in bootstrap_peers.iter() {
                        if kept.len() < k && cached_ping_targets.contains(b) && current_peer_set.contains(b) { kept.insert(b.clone()); }
                    }
                    if retain_bootstrap { kept.extend(bootstrap_no_self.iter().cloned()); }
                    reconcile_active_targets(&mut cached_ping_targets, &current_peer_set, &kept, k, true)
                };
                added.extend(pinned_now);
                // Reconcile draws from every member, so it may have picked the shuffled one again — always, in a fleet no
                // larger than the fan-out — and then its link stays: closing it cost a healthy connection, with any request
                // or reply its writer held, and opened it again (#990).
                if let Some(v) = shuffled_out.filter(|v| !cached_ping_targets.contains(v)) {
                    ping_sender_cache.remove(&v);
                    last_anti_entropy.remove(&v);
                    retire_links(&peer_writers, &control_lane, &v, idle_timeout.connect);
                }
                // Publish the bounded active set to the gossip shards: it is BOTH the ping
                // set and the forwarding fan-out, so a node opens persistent writers to only
                // ~k peers (not N). Cluster-wide delivery still holds via multi-hop epidemic
                // flooding + the seen-set; Individual frames to a non-active target fall back
                // to flooding (regression-gated). Republish only when the set changes.
                if !added.is_empty() || !removed.is_empty() {
                    let active: Arc<[NodeId]> = cached_ping_targets.iter().cloned().collect();
                    let _ = peer_list_tx.send(active);
                }
                // #874 PR 3a: release the electorate routes whose writer has ended, or whose peer is now a forwarding
                // target (just published) or pinned. A route whose writer is backing off stays: the votes' copies
                // redial it (§227).
                electorate_routes.release_stale();
                // Anti-entropy. With SWIM: sync each CURRENT forwarding member at most once per
                // `resync_cooldown`, decoupled from the add/remove churn — the forwarding set is bounded by k, so
                // a popular peer (the seed) is anti-entropy-targeted by only ~k nodes per window, not by every
                // node that briefly churned it into its set, which is what made it accrete O(N) warm reply
                // writers (Stage-4 seed_out divergence). When stores already agree the responder's hash
                // fast-path makes the exchange empty.
                //
                // Without SWIM: sync each newly added forwarding member at once (the v1 on-add trigger), and
                // once per `resync_cooldown` pull from ONE live forwarding member, taken in turn (#927, #937's
                // review). Not every member: without SWIM nothing de-pins the bootstrap peers, so every node
                // keeps its seed in its set, and a pull from every member per window made a shared seed answer
                // about N full-digest pulls per window. One in turn costs the requester one pull per window and a
                // responder about N/k on average; each node's walk starts at a random member, so nodes started
                // together do not all reach the lowest address in the same window.
                //
                // **The periodic pull is the repair every receive-side drop relies on (#927).** A frame is
                // dropped on the receive path and not re-sent: a `SignedData` whose signer's identity has not
                // arrived (fail-closed, `mycelium_core::connection`), a writer's reconnect backoff, a full queue, a
                // `kv_write_local` that is never gossiped. The writer promised its write once; only the receiver
                // can keep itself current, and it does so by pulling. Until #927 the pull ran without SWIM only on
                // events — startup, a first ping, a bootstrap peer appearing, a forwarding-set add — so a frame
                // dropped between two settled peers was never repaired. A pull repairs a write only if the member
                // it reaches holds it and the pull is answered: queued is not answered (the writer can drop the
                // frame in its backoff, the responder can skip it inside its cooldown or with a reply in flight),
                // so the bound is about one window per answered pull from a member that holds the value.
                let now = mycelium_core::sim_seam::mono_instant();
                if swim_enabled {
                    let mut due_peers: Vec<&NodeId> = cached_ping_targets.iter()
                        .filter(|peer| last_anti_entropy
                            .get(*peer)
                            .is_none_or(|t| mycelium_core::sim_seam::mono_span(t, &now) >= resync_cooldown))
                        .collect();
                    // With no pull due, one member is asked all the same, in turn: every tick pulls from someone. A pull is
                    // queued, not answered — a node that has just restarted asks peers that have not yet learned it is
                    // back, and they ignore it — so counting it as made and waiting out the window left such a node
                    // without the fleet's state for 30 to 40 s. It also bounds the repair of a dropped write by the ticks
                    // it takes to come round, as the shuffle's churn did by accident while it re-opened a link each tick.
                    if due_peers.is_empty() {
                        let members = || cached_ping_targets.iter().filter(|p| current_peer_set.contains(*p));
                        let turn = match resync_turn.as_ref() {
                            Some(last) => next_in_turn(members(), Some(last)),
                            None => {
                                let n = members().count();
                                (n > 0).then(|| mycelium_core::sim_seam::rng_usize_below(SELECT_STREAM, n))
                                    .and_then(|offset| first_turn(members(), offset))
                            }
                        };
                        resync_turn = turn.cloned();
                        due_peers.extend(turn);
                    }
                    // One digest per tick (not per peer) — a full store scan amortised
                    // across every due peer; the Merkle delta keeps each response small.
                    if !due_peers.is_empty() {
                        let digest = crate::store::store_bucket_hashes(&kv_state);
                        for peer in due_peers {
                            request_state(peer, &peer_writers, hot.writer_depth(), backoff,
                                &idle_timeout, &shutdown_tx, &node_id, &hash_acc,
                                &dropped_frames, digest.clone(), tls.clone(), &unsent);
                            last_anti_entropy.insert(peer.clone(), now);
                        }
                    }
                    last_anti_entropy.retain(|p, _| current_peer_set.contains(p));
                } else {
                    // Half a tick of slack: the ticks fall a few milliseconds either side of the window's end,
                    // and without it a 6 s window on a 3 s tick waits for the third tick, 9 s.
                    let slack = Duration::from_secs(current_health_secs.max(1)) / 2;
                    let window_over = mycelium_core::sim_seam::mono_span(&last_periodic_pull, &now)
                        >= resync_cooldown.saturating_sub(slack);
                    let turn = if window_over {
                        let members = || cached_ping_targets.iter()
                            .filter(|p| current_peer_set.contains(*p) && !added.contains(*p));
                        match resync_turn.as_ref() {
                            Some(last) => next_in_turn(members(), Some(last)).cloned(),
                            // The first turn starts at a random member (#937's review, A): nodes started together
                            // would otherwise all walk from the lowest address in step, and a seed that sorts first
                            // would take about N pulls in one window every k windows. Through the replay seam.
                            None => {
                                let n = members().count();
                                (n > 0).then(|| mycelium_core::sim_seam::rng_usize_below(SELECT_STREAM, n))
                                    .and_then(|offset| first_turn(members(), offset).cloned())
                            }
                        }
                    } else {
                        None
                    };
                    if !added.is_empty() || turn.is_some() {
                        let digest = crate::store::store_bucket_hashes(&kv_state);
                        for peer in &added {
                            request_state(peer, &peer_writers, hot.writer_depth(), backoff,
                                &idle_timeout, &shutdown_tx, &node_id, &hash_acc,
                                &dropped_frames, digest.clone(), tls.clone(), &unsent);
                        }
                        if let Some(peer) = turn {
                            // The window restarts only on a request actually queued; the turn moves on either
                            // way, so a member whose writer refuses does not hold the repair up.
                            if request_state(&peer, &peer_writers, hot.writer_depth(), backoff,
                                &idle_timeout, &shutdown_tx, &node_id, &hash_acc,
                                &dropped_frames, digest, tls.clone(), &unsent) {
                                last_periodic_pull = now;
                            }
                            resync_turn = Some(peer);
                        }
                    }
                }
                for peer in &removed {
                    ping_sender_cache.remove(peer);
                    if current_peer_set.contains(peer) {
                        retire_links(&peer_writers, &control_lane, peer, idle_timeout.connect);
                    } else {
                        evict_links(&peer_writers, &control_lane, peer);
                    }
                }
                // TCP heartbeat ping. With SWIM (M5 cutover) liveness + discovery ride UDP
                // probing/gossip, so the TCP ping is gone: forwarding writers stay warm via
                // actual gossip traffic and idle-close otherwise — which is precisely the
                // "no persistent heartbeat connections" goal (a closed idle writer leaves no
                // iptables FORWARD / conntrack entry). Without SWIM, ping as before.
                if let Some(ping_data) = ping_data.as_ref() {
                    for peer in &cached_ping_targets {
                        let (tx, stream) = if let Some(e) = ping_sender_cache.get(peer) {
                            e.clone()
                        } else {
                            let Some(t) = get_or_spawn_writer(
                                peer, &peer_writers, hot.writer_depth(), backoff, &idle_timeout, &shutdown_tx, &dropped_frames, tls.clone(), &unsent,
                            ) else { continue; };
                            let e = (t, writer_stream("ping", peer));
                            ping_sender_cache.insert(peer.clone(), e.clone());
                            e
                        };
                        match tx.try_send_counted(&stream, ping_data.clone()) {
                            mycelium_core::sim_seam::ChanVerdict::Sent => {}
                            mycelium_core::sim_seam::ChanVerdict::Full => {
                                warn!("Peer writer channel full, dropping ping to {}", peer);
                            }
                            mycelium_core::sim_seam::ChanVerdict::Closed => {
                                debug!("Peer writer for {} closed; respawning for ping retry", peer);
                                ping_sender_cache.remove(peer);
                                let Some(new_tx) = get_or_spawn_writer(
                                    peer, &peer_writers, hot.writer_depth(), backoff, &idle_timeout, &shutdown_tx, &dropped_frames, tls.clone(), &unsent,
                                ) else { continue; };
                                ping_sender_cache.insert(peer.clone(), (new_tx.clone(), Arc::clone(&stream)));
                                if new_tx.try_send_counted(&stream, ping_data.clone())
                                    != mycelium_core::sim_seam::ChanVerdict::Sent
                                {
                                    debug!("Respawned writer for {} could not accept ping", peer);
                                }
                            }
                        }
                    }
                }

                // Advance the HLC's physical floor by ticking it; if wall time
                // has moved past the previous physical, the logical resets to
                // 0. This keeps the clock fresh for seen-set TTL eviction
                // even when this node has no outbound traffic and would
                // otherwise let its HLC drift behind real time.
                let _ = hlc.tick();

                signal_handlers.trim_sender_log(Duration::from_secs(signal_window_secs));

                // Staleness eviction is the TCP-ping liveness model: a peer not heard from
                // within the window is dropped. Under SWIM this is WRONG — the prober
                // refreshes only one peer per period, so each peer is touched every
                // ~N×period, which is slower than any sane window; the health monitor would
                // evict live peers faster than SWIM refreshes them and collapse the
                // membership. With SWIM, liveness + eviction are owned entirely by the
                // failure detector (a confirmed-Dead member is removed via apply_effect), so
                // skip staleness eviction here.
                let eviction_window = Duration::from_secs(interval_secs.saturating_mul(peer_eviction_intervals));
                let maybe_peer_cutoff = if swim_enabled {
                    None
                } else {
                    std::time::Instant::now().checked_sub(eviction_window)
                };

                if let Some(peer_cutoff) = maybe_peer_cutoff {
                    let guard = peers.pin();
                    let stale_peers: Vec<NodeId> = guard
                        .iter()
                        .filter(|(_, t)| mycelium_core::sim_seam::mono_before(t, &peer_cutoff))
                        .map(|(id, _)| id.clone())
                        .collect();
                    for id in &stale_peers {
                        let removed = matches!(
                            guard.compute(id.clone(), |existing| match existing {
                                Some((_, t)) if mycelium_core::sim_seam::mono_before(t, &peer_cutoff) => papaya::Operation::Remove,
                                _ => papaya::Operation::Abort(()),
                            }),
                            papaya::Compute::Removed(..)
                        );
                        if removed {
                            warn!("Peer {} timed out, removing", id);
                            health.left(id);
                            evict_links(&peer_writers, &control_lane, id);
                        }
                    }
                }
            }
        }
    }

    if !*shutdown_rx.borrow() {
        error!("Health monitor task exited unexpectedly; peer eviction and pings have stopped");
    }
}

/// On unix, create a TCP listener with `SO_REUSEPORT` so multiple listener tasks
/// can be bound to the same address.
#[cfg(unix)]
pub(super) async fn new_listener(addr: SocketAddr, backlog: u32) -> Result<TcpListener, GossipError> {
    let sock = if addr.is_ipv6() {
        tokio::net::TcpSocket::new_v6()
    } else {
        tokio::net::TcpSocket::new_v4()
    }.map_err(GossipError::Io)?;
    sock.set_reuseport(true).map_err(GossipError::Io)?;
    sock.set_reuseaddr(true).map_err(GossipError::Io)?;
    sock.bind(addr).map_err(GossipError::Io)?;
    sock.listen(backlog).map_err(GossipError::Io)
}

#[cfg(not(unix))]
pub(super) async fn new_listener(addr: SocketAddr, backlog: u32) -> Result<TcpListener, GossipError> {
    let sock = if addr.is_ipv6() {
        tokio::net::TcpSocket::new_v6()
    } else {
        tokio::net::TcpSocket::new_v4()
    }.map_err(GossipError::Io)?;
    sock.set_reuseaddr(true).map_err(GossipError::Io)?;
    sock.bind(addr).map_err(GossipError::Io)?;
    sock.listen(backlog).map_err(GossipError::Io)
}

#[allow(clippy::too_many_arguments)]
/// Context for the GC task (spawned once) — same idiom as `GossipShardContext`.
pub(super) struct GcContext {
    pub(super) node_id:            NodeId,
    pub(super) kv_state:           Arc<crate::store::KvState>,
    pub(super) live_entries:       Arc<AtomicUsize>,
    pub(super) seen:               Arc<ShardedSeen>,
    pub(super) peer_writers:       Arc<papaya::HashMap<NodeId, WriterEntry>>,
    /// The control lanes (B1): reaped at the same sweep, their own gauge published (M3).
    pub(super) control_lane:       Arc<mycelium_core::control_lane::ControlLane>,
    pub(super) signal_boundary:    Arc<parking_lot::RwLock<crate::signal::Boundary>>,
    // policy knobs
    pub(super) interval_secs:      u64,
    pub(super) default_ttl:        u8,
    pub(super) propagation_window: u64,
    pub(super) max_seen_entries:   usize,
    pub(super) intern_max_keys:    usize,
    // lifecycle
    pub(super) shutdown_tx:        Arc<watch::Sender<bool>>,
    pub(super) gc_alive:           Arc<AtomicBool>,
}

pub(super) async fn run_gc_task(ctx: GcContext) {
    let GcContext {
        node_id, kv_state, live_entries, seen, peer_writers, control_lane, signal_boundary, interval_secs,
        default_ttl, propagation_window, max_seen_entries, intern_max_keys, shutdown_tx,
        gc_alive,
    } = ctx;
    let store         = &kv_state.store;
    let subscriptions = &kv_state.subscriptions;
    gc_alive.store(true, Ordering::Relaxed);
    let _alive_guard = AliveGuard(Arc::clone(&gc_alive));
    let mut shutdown_rx = shutdown_tx.subscribe();
    let initial = store.pin().iter().filter(|(_, v)| v.data.is_some()).count();
    live_entries.store(initial, Ordering::Relaxed);

    let gc_interval = Duration::from_secs(interval_secs.saturating_mul(10).max(60));
    // Through the timer seam (item 6).
    let mut ticker = mycelium_core::sim_seam::interval_ms(
        "gc/tick",
        gc_interval.as_millis() as u64,
        time::MissedTickBehavior::Skip,
    );

    loop {
        tokio::select! {
            biased;
            _ = shutdown_rx.wait_for(|v| *v) => break,
            _ = ticker.tick() => {
                let wall_ts = SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_millis() as u64;
                let tombstone_cutoff = wall_ts.saturating_sub(
                    (default_ttl as u64)
                        .saturating_mul(propagation_window)
                        .saturating_mul(10)
                        .saturating_mul(1_000),
                );

                let live = crate::store::sweep_stale_tombstones(store, tombstone_cutoff);
                live_entries.store(live, Ordering::Relaxed);
                // The sweep removed tombstones: the gauges move with it, not at the next write (deprecations §188).
                #[cfg(feature = "metrics")]
                crate::store::set_entry_gauges(&kv_state);

                let pool_len = intern_pool_len();
                if intern_max_keys > 0 && pool_len > intern_max_keys {
                    // Pool exceeded cap: evict entries with no external holders so new keys
                    // can be interned rather than falling back to unshared allocations.
                    crate::store::shrink_intern_pool(intern_max_keys);
                    debug!(
                        "Intern pool shrunk from {} to {} entries (cap {})",
                        pool_len, intern_pool_len(), intern_max_keys
                    );
                } else {
                    let pool_warn = if intern_max_keys > 0 {
                        intern_max_keys.saturating_mul(2)
                    } else {
                        100_000
                    };
                    if pool_len > pool_warn {
                        warn!(
                            "Key intern pool has {} entries (warn threshold {}). \
                             High key churn detected — set intern_max_keys or intern_keys=false \
                             to prevent unbounded memory growth.",
                            pool_len, pool_warn
                        );
                    }
                }

                {
                    let sub_guard = subscriptions.pin();
                    let stale: Vec<Arc<str>> = sub_guard
                        .iter()
                        .filter_map(|(k, tx)| if tx.is_closed() { Some(Arc::clone(k)) } else { None })
                        .collect();
                    for key in &stale {
                        sub_guard.compute(Arc::clone(key), |existing| match existing {
                            Some((_, tx)) if tx.is_closed() => papaya::Operation::Remove,
                            _ => papaya::Operation::Abort(()),
                        });
                    }
                }

                // Evict closed prefix_watchers and prefix_predicate_watchers whose
                // subscribers have been dropped without a matching write ever hitting
                // their prefix (the lazy write-path eviction doesn't fire in that case).
                {
                    let pw_guard = kv_state.prefix_watchers.pin();
                    let stale: Vec<Arc<str>> = pw_guard
                        .iter()
                        .filter_map(|(k, tx)| if tx.is_closed() { Some(Arc::clone(k)) } else { None })
                        .collect();
                    for key in stale {
                        pw_guard.compute(key, |existing| match existing {
                            Some((_, tx)) if tx.is_closed() => papaya::Operation::Remove,
                            _ => papaya::Operation::Abort(()),
                        });
                    }
                }
                {
                    let ppw_guard = kv_state.prefix_predicate_watchers.pin();
                    let stale: Vec<u64> = ppw_guard
                        .iter()
                        .filter_map(|(id, w)| if w.tx.is_closed() { Some(*id) } else { None })
                        .collect();
                    for id in stale {
                        ppw_guard.compute(id, |existing| match existing {
                            Some((_, w)) if w.tx.is_closed() => papaya::Operation::Remove,
                            _ => papaya::Operation::Abort(()),
                        });
                    }
                }

                let window_ms = u64::from(default_ttl).saturating_mul(propagation_window).saturating_mul(4_000);
                if seen.collect(mycelium_core::seen::now_ms(), max_seen_entries, window_ms) {
                    warn!("Seen-set emergency trim; {} entries remain", seen.len());
                }

                {
                    let finished: Vec<NodeId> = {
                        let guard = peer_writers.pin();
                        guard.iter()
                            .filter(|(_, e)| !e.is_live())
                            .map(|(k, _)| k.clone())
                            .collect()
                    };
                    // Re-checks liveness under the map guard so a peer re-claimed with a fresh LIVE
                    // writer between the collect above and here is not blind-removed (audit
                    // 2026-07-15 pass 2). peer_writers was the one blind `remove` in this GC pass.
                    reap_finished_writers(&peer_writers, finished);
                    // B1, M3: the lanes' finished writers too; their gauge is not the peers'.
                    control_lane.reap();
                }

                // Boundary reconcile — catch-all for updates missed by the push-based path.
                {
                    let node_id_str = node_id.to_string();
                    let mut bnd = signal_boundary.write();
                    crate::signal::reconcile_boundary_from_store(store, &mut bnd, &node_id_str);
                }
            }
        }
    }

    if !*shutdown_rx.borrow() {
        error!("GC task exited unexpectedly; tombstone expiry and subscription eviction have stopped");
    }
}

/// Serves one accepted inbound connection holding `permit` (and, under `max_connections_per_source`,
/// its source's place): bounds the TLS handshake (row B), then runs the read loop. Both are released
/// when this returns.
async fn serve_inbound(
    (permit, source, place): (tokio::sync::OwnedSemaphorePermit, mycelium_core::bounds::SourceGuard, mycelium_core::bounds::InboundLinkGuard),
    socket: tokio::net::TcpStream,
    peer_addr: SocketAddr,
    ctx: ConnContext,
    tls: Option<Arc<NodeTls>>,
) {
    let _permit = permit;
    let _source = source;
    let handshake = Duration::from_millis(ctx.task_ctx.config.handshake_timeout_ms);
    // The handshake is bounded (row B): before, a socket that connected and never completed TLS held
    // its permit for as long as it stayed open. A real-socket deadline, outside the replay kernel like
    // the socket (inventory §2.4).
    let speaks_tls = tls.is_some();
    let accept = async {
        // A TLS connection begins with a handshake record, type 22. A frame does not: its first byte is the highest of a length
        // that no frame has.
        let mut first = [0u8; 1];
        if speaks_tls && socket.peek(&mut first).await? == 1 && first[0] != mycelium_core::connection::TLS_HANDSHAKE {
            return Ok(None);
        }
        tls_accept(socket, &tls).await.map(Some)
    };
    let gs = match time::timeout(handshake, accept).await {
        Ok(Ok(None)) => { ctx.task_ctx.transport_bounds.note_other_mode(peer_addr, false); return; }
        Ok(Ok(Some(gs))) => gs,
        Ok(Err(e)) => { warn!("TLS accept from {}: {}", peer_addr, e); return; }
        Err(_) => {
            ctx.task_ctx.transport_bounds.count_inbound_timeout();
            debug!("TLS accept from {} timed out after {:?} (handshake_timeout_ms)", peer_addr, handshake);
            return;
        }
    };
    if let Err(e) = handle_connection(gs, peer_addr, ctx, place).await {
        warn!("Connection error from {}: {}", peer_addr, e);
    }
}

/// Upgrades a plain `TcpStream` to a `GossipStream` by performing a TLS server
/// handshake when `tls` is `Some`. Returns the plain stream unchanged otherwise.
async fn tls_accept(
    stream: tokio::net::TcpStream,
    tls: &Option<Arc<NodeTls>>,
) -> Result<GossipStream, std::io::Error> {
    #[cfg(feature = "tls")]
    if let Some(node_tls) = tls {
        let acceptor = tokio_rustls::TlsAcceptor::from(node_tls.server_config());
        let tls_stream = acceptor.accept(stream).await?;
        return Ok(GossipStream::TlsServer(tls_stream));
    }
    let _ = tls;
    Ok(GossipStream::Plain(stream))
}

#[cfg(test)]
mod reconcile_tests {
    use super::{bootstrap_keeper_rank, first_turn, keeps_bootstrap_route, next_in_turn, reconcile_active_targets, select_bootstrap_keeps, BOOTSTRAP_KEEPERS};
    use crate::node_id::NodeId;
    use ahash::AHashSet;

    fn id(p: u16) -> NodeId { NodeId::new("127.0.0.1", p).unwrap() }
    fn set(ps: &[u16]) -> AHashSet<NodeId> { ps.iter().map(|p| id(*p)).collect() }

    /// #937's review: the non-SWIM periodic re-sync takes every member in turn, whatever the set's iteration order,
    /// passes over one that left, and wraps round.
    #[test]
    fn the_resync_turn_cycles_through_every_member_and_wraps() {
        let members = set(&[30, 10, 20]);
        let mut last: Option<NodeId> = None;
        let mut order = Vec::new();
        for _ in 0..4 {
            let n = next_in_turn(members.iter(), last.as_ref()).cloned().unwrap();
            order.push(n.clone());
            last = Some(n);
        }
        assert_eq!(order, vec![id(10), id(20), id(30), id(10)]);
        // The last-pulled member left the set: the turn goes to the next one after it.
        let fewer = set(&[10, 30]);
        assert_eq!(next_in_turn(fewer.iter(), Some(&id(20))), Some(&id(30)));
        assert_eq!(next_in_turn(AHashSet::<NodeId>::new().iter(), Some(&id(20))), None);
    }

    /// #937's review, A: the walk starts where the node's random offset puts it, so two nodes drawing different offsets
    /// start at different members (and then walk in order from there).
    #[test]
    fn the_resync_turn_starts_at_the_drawn_offset() {
        let members = set(&[30, 10, 20]);
        let a = first_turn(members.iter(), 0).cloned().unwrap();
        let b = first_turn(members.iter(), 1).cloned().unwrap();
        assert_ne!(a, b, "two different offsets start at different members");
        assert_eq!((a, b), (id(10), id(20)));
        assert_eq!(first_turn(members.iter(), 5), Some(&id(30)), "the offset wraps");
        assert_eq!(next_in_turn(members.iter(), Some(&id(30))), Some(&id(10)), "and the walk goes on in order");
        assert_eq!(first_turn(AHashSet::<NodeId>::new().iter(), 2), None);
    }

    #[test]
    fn fills_up_to_k_from_known() {
        let mut active = AHashSet::new();
        let known = set(&[10, 11, 12, 13, 14]);
        let (added, removed) = reconcile_active_targets(&mut active, &known, &AHashSet::new(), 3, false);
        assert_eq!(active.len(), 3);
        assert_eq!(added.len(), 3);
        assert!(removed.is_empty());
        assert!(active.iter().all(|p| known.contains(p)));
    }

    #[test]
    fn is_sticky_no_churn_once_converged() {
        let known = set(&[10, 11, 12, 13, 14, 15, 16, 17, 18, 19]);
        let mut active = AHashSet::new();
        reconcile_active_targets(&mut active, &known, &AHashSet::new(), 4, false);
        let snapshot = active.clone();
        // Re-run with the same inputs repeatedly: no member changes.
        for _ in 0..20 {
            let (added, removed) = reconcile_active_targets(&mut active, &known, &AHashSet::new(), 4, false);
            assert!(added.is_empty(), "stable set should add nothing");
            assert!(removed.is_empty(), "stable set should remove nothing");
            assert_eq!(active, snapshot, "active set must not churn");
        }
    }

    #[test]
    fn drops_dead_peers_and_refills() {
        let mut active = set(&[10, 11, 12]);
        // 11 died (no longer known); 13/14 are fresh.
        let known = set(&[10, 12, 13, 14]);
        let (added, removed) = reconcile_active_targets(&mut active, &known, &AHashSet::new(), 3, false);
        assert!(removed.contains(&id(11)));
        assert!(!active.contains(&id(11)));
        assert_eq!(active.len(), 3);
        assert_eq!(added.len(), 1); // refilled the slot freed by 11
        assert!(active.iter().all(|p| known.contains(p)));
    }

    /// #917: with agreeing views exactly `BOOTSTRAP_KEEPERS` members keep the seed; with partial views that all hold
    /// the seed the globally nearest member always does; with views that lost it, in-degree ≥ 1 holds exactly while
    /// one of the three nearest-ranked members still holds it (#917's review).
    #[test]
    fn bootstrap_keepers_are_exact_under_agreeing_views_and_nonzero_while_a_nearest_member_holds_the_seed() {
        let seed = id(1);
        for n in [5u16, 14, 30, 100, 300] {
            let members: Vec<NodeId> = (2..2 + n).map(id).collect();
            let mut all = set(&[1]);
            all.extend(members.iter().cloned());
            let keepers = members.iter()
                .filter(|m| {
                    let mut view = all.clone();
                    view.remove(*m);
                    keeps_bootstrap_route(m, &seed, &view, BOOTSTRAP_KEEPERS)
                })
                .count();
            assert_eq!(keepers, BOOTSTRAP_KEEPERS.min(members.len()), "n={n}");
            // Partial views: each member sees the seed and a pseudo-random quarter of the rest.
            for salt in 0..20u64 {
                let keepers = members.iter().enumerate()
                    .filter(|(i, m)| {
                        let view: AHashSet<NodeId> = members.iter().enumerate()
                            .filter(|(j, _)| j != i && (*i as u64 * 31 + *j as u64 * 17 + salt).is_multiple_of(4))
                            .map(|(_, p)| p.clone())
                            .chain(std::iter::once(seed.clone()))
                            .collect();
                        keeps_bootstrap_route(m, &seed, &view, BOOTSTRAP_KEEPERS)
                    })
                    .count();
                assert!(keepers >= 1, "n={n} salt={salt}: no member kept the seed");
            }
        }
        // Views that have lost the seed (#917's review). What the rule guarantees: if any of the
        // `BOOTSTRAP_KEEPERS` nearest-ranked members still holds the seed in its view, at most two members rank
        // nearer it, so it keeps the seed — in-degree ≥ 1. What it does not: when all of them have lost the seed,
        // a member that holds it still defers to them, and the in-degree can be 0 (the residual the seed's own
        // `inbound_signal_silent_rounds` reports).
        for n in [14u16, 30, 100] {
            let members: Vec<NodeId> = (2..2 + n).map(id).collect();
            let mut by_rank = members.clone();
            by_rank.sort_by(|x, y| bootstrap_keeper_rank(&seed, x).cmp(&bootstrap_keeper_rank(&seed, y)));
            let nearest: Vec<NodeId> = by_rank[..BOOTSTRAP_KEEPERS].to_vec();
            for salt in 0..40u64 {
                // Member i holds the seed unless (i·7 + salt) is a multiple of 3; full views of the rest otherwise.
                let holds = |i: usize| !(i as u64 * 7 + salt).is_multiple_of(3);
                let view_of = |i: usize| -> AHashSet<NodeId> {
                    let mut v: AHashSet<NodeId> = members.iter().enumerate()
                        .filter(|(j, _)| *j != i).map(|(_, p)| p.clone()).collect();
                    if holds(i) { v.insert(seed.clone()); }
                    v
                };
                let keepers = members.iter().enumerate()
                    .filter(|(i, m)| holds(*i) && keeps_bootstrap_route(m, &seed, &view_of(*i), BOOTSTRAP_KEEPERS))
                    .count();
                let a_nearest_holds = members.iter().enumerate()
                    .any(|(i, m)| holds(i) && nearest.contains(m));
                if a_nearest_holds {
                    assert!(keepers >= 1, "n={n} salt={salt}: a nearest member holds the seed, yet no keeper");
                } else {
                    assert_eq!(keepers, 0, "n={n} salt={salt}: full views defer to the three nearest, which lost it");
                }
            }
            // The residual, stated: the three nearest have lost the seed, every other member holds it and sees
            // them — no member keeps it.
            let keepers = members.iter()
                .filter(|m| {
                    if nearest.contains(*m) { return false; }
                    let mut v: AHashSet<NodeId> = members.iter().filter(|p| p != m).cloned().collect();
                    v.insert(seed.clone());
                    keeps_bootstrap_route(m, &seed, &v, BOOTSTRAP_KEEPERS)
                })
                .count();
            assert_eq!(keepers, 0, "n={n}: the residual — in-degree 0 when the three nearest have all lost the seed");
        }
        // The rank is the same function on every node: the seed never keeps itself, and 0 keepers keeps none.
        assert!(!keeps_bootstrap_route(&seed, &seed, &set(&[2, 3]), BOOTSTRAP_KEEPERS));
        assert!(!keeps_bootstrap_route(&id(2), &seed, &set(&[1]), 0));
    }

    /// #917's review: kept peers never take more than `k − 1` slots, so the active set stays within `k` (a hard
    /// `max_active_connections`) and at least one slot keeps shuffling; at `k = 1` nothing is kept. Seen failing
    /// first with the kept set uncapped (three kept at `k = 2`).
    #[test]
    fn kept_bootstrap_peers_never_take_every_slot() {
        // A member that is nearest to each of three bootstrap peers in a view of only those peers.
        let boots = set(&[1, 2, 3]);
        let me = id(10);
        let known = set(&[1, 2, 3]);
        assert_eq!(select_bootstrap_keeps(&me, &boots, &known, BOOTSTRAP_KEEPERS, 8).len(), 3, "k=8 keeps all three");
        for k in [1usize, 2, 3] {
            let kept = select_bootstrap_keeps(&me, &boots, &known, BOOTSTRAP_KEEPERS, k);
            assert!(kept.len() < k.max(1), "k={k}: {} kept peers leave no slot to shuffle", kept.len());
            // Through reconcile, with more live peers than k: the active set never exceeds k.
            let mut active = kept.clone();
            let pool = set(&[1, 2, 3, 20, 21, 22, 23]);
            let _ = reconcile_active_targets(&mut active, &pool, &kept, k, true);
            assert!(active.len() <= k, "k={k}: active set of {} exceeds k", active.len());
        }
        // The best-ranked are the ones kept: with room for one, it is one this member keeps at all.
        let one = select_bootstrap_keeps(&me, &boots, &known, BOOTSTRAP_KEEPERS, 2);
        assert!(one.iter().all(|b| keeps_bootstrap_route(&me, b, &known, BOOTSTRAP_KEEPERS)));
    }

    #[test]
    fn retains_bootstrap_while_discovering_then_depins() {
        let boot = set(&[1]); // the seed
        // Still discovering (retain_bootstrap = true): seed kept even if not yet pinged back.
        let mut active = set(&[1]);
        let known_small = set(&[2, 3]);
        let (_a, removed) = reconcile_active_targets(&mut active, &known_small, &boot, 8, true);
        assert!(active.contains(&id(1)), "bootstrap kept while discovering");
        assert!(!removed.contains(&id(1)));

        // Discovered enough (retain_bootstrap = false): seed no longer force-held, and
        // since it has left the live set it is dropped and sampled like any other peer.
        let mut active2 = set(&[1, 20, 21, 22]);
        let known_big = set(&[20, 21, 22, 23, 24, 25, 26, 27, 28, 29]); // seed not among them
        let (_a2, removed2) = reconcile_active_targets(&mut active2, &known_big, &boot, 4, false);
        assert!(!active2.contains(&id(1)), "seed de-pinned once discovery floor crossed");
        assert!(removed2.contains(&id(1)));
        assert_eq!(active2.len(), 4);
    }

    #[test]
    fn small_cluster_keeps_full_connectivity_with_bootstrap_retained() {
        // Regression for the n=7 partial-mesh gate: with k == known and retain_bootstrap
        // true, every known peer (incl. the bootstrap edge) stays active — no partition.
        let boot = set(&[1]);
        let known = set(&[1, 2, 3, 4, 5, 6]); // 6 known incl. seed
        let mut active = set(&[1]);
        let (_added, removed) = reconcile_active_targets(&mut active, &known, &boot, 6, true);
        assert_eq!(active.len(), 6, "all known peers stay connected in a small cluster");
        assert!(active.contains(&id(1)), "bootstrap edge retained");
        assert!(removed.is_empty());
    }

    #[test]
    fn trims_surplus_when_k_shrinks() {
        let known = set(&[10, 11, 12, 13, 14, 15]);
        let mut active = known.clone(); // 6 active
        let (added, removed) = reconcile_active_targets(&mut active, &known, &AHashSet::new(), 2, false);
        assert!(added.is_empty());
        assert_eq!(active.len(), 2);
        assert_eq!(removed.len(), 4);
    }
}

#[cfg(test)]
mod shard_drop_tests {
    use crate::framing::WireMessage;
    use mycelium_core::framing::CallName;
    use super::{run_gossip_shard, GossipShardContext, TEST_WRITER_FOR};
    use crate::framing::ForwardHint;
    use crate::node_id::NodeId;
    use bytes::Bytes;
    use mycelium_core::outbound::{CountedRx, GossipTxs, Unsent, WriterTx};
    use std::sync::{atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering}, Arc};
    use std::time::Duration;
    use tokio::sync::{mpsc, watch};

    /// One shard worker toward `target`, its stop signal, its `dropped_frames` and outbound count.
    struct Shard {
        txs:      GossipTxs,
        unsent:   Unsent,
        lost:     Arc<mycelium_core::bounds::IndividualDrops>,
        dropped:  Arc<AtomicU64>,
        shutdown: Arc<watch::Sender<bool>>,
        writers:  Arc<papaya::HashMap<NodeId, mycelium_core::writer::WriterEntry>>,
        fallbacks: Arc<AtomicU64>,
        names:    Arc<mycelium_core::process::Names>,
        /// How often the shard looked for each peer's name.
        sought:   Arc<papaya::HashMap<NodeId, u64>>,
        task:     tokio::task::JoinHandle<()>,
        _peers:   watch::Sender<Arc<[NodeId]>>,
    }

    /// Starts a shard worker whose only forwarding target is `target`, with `frames` already queued and the stop
    /// already signalled when `stopped`.
    fn shard(target: &NodeId, frames: usize, stopped: bool) -> Shard {
        shard_with(vec![target.clone()], &[], frames, stopped)
    }

    /// As [`shard`], with `bootstrap` as its forwarding targets and `pinned` pinned (`connect_peer`).
    fn shard_with(bootstrap: Vec<NodeId>, pinned: &[NodeId], frames: usize, stopped: bool) -> Shard {
        shard_routed(bootstrap, pinned, &[], frames, stopped)
    }

    /// As [`shard_with`], with electorate routes to `routed` (#874 PR 3a).
    fn shard_routed(bootstrap: Vec<NodeId>, pinned: &[NodeId], routed: &[NodeId], frames: usize, stopped: bool) -> Shard {
        let unsent = Unsent::default();
        let (tx, rx) = mpsc::channel(8);
        let txs = GossipTxs::new(vec![tx], unsent.clone());
        for _ in 0..frames {
            assert_eq!(txs.try_send_counted(0, "t", (Bytes::from_static(b"frame"), 0, ForwardHint::All)),
                mycelium_core::sim_seam::ChanVerdict::Sent);
        }
        let shutdown = Arc::new(watch::channel(stopped).0);
        let names = Arc::new(mycelium_core::process::Names::default());
        let sought: Arc<papaya::HashMap<NodeId, u64>> = Arc::default();
        let dropped = Arc::new(AtomicU64::new(0));
        let writers = Arc::new(papaya::HashMap::new());
        let fallbacks = Arc::new(AtomicU64::new(0));
        let lost = Arc::new(mycelium_core::bounds::IndividualDrops::default());
        let ctx = GossipShardContext {
            self_id:         NodeId::new("127.0.0.1", 8).unwrap(),
            names:           Arc::clone(&names),
            seek_name:       { let sought = Arc::clone(&sought); Arc::new(move |p: &NodeId| { sought.pin().compute(p.clone(), |n| papaya::Operation::<u64, ()>::Insert(n.map_or(0, |(_, n)| *n) + 1)); }) },
            bootstrap_peers: Arc::from(bootstrap),
            peer_writers:    Arc::clone(&writers),
            pinned_peers:    Arc::new(pinned.iter().map(|p| (p.clone(), ())).collect()),
            electorate_routes: {
                let r = crate::agent::electorate_routes::ElectorateRoutes::detached();
                for p in routed { r.insert_for_test(p); }
                r
            },
            prefix_index:    Arc::new(papaya::HashMap::new()),
            grp_generation:  Arc::new(AtomicU64::new(0)),
            self_locality:   None,
            peer_localities: Arc::new(papaya::HashMap::new()),
            backoff:         Duration::ZERO,
            idle_timeout:    {
                let mut t = mycelium_core::writer::WriterTiming::with_idle(Duration::ZERO);
                t.individual_drops = Some(Arc::clone(&lost));
                t
            },
            max_forwarding_peers:   8,
            group_aware_forwarding: true,
            epidemic_extra_peers:   0,
            dropped_frames:             Arc::clone(&dropped),
            unsent:                     unsent.clone(),
            individual_flood_fallbacks: Arc::clone(&fallbacks),
            shutdown_tx:    Arc::clone(&shutdown),
            hot:            Arc::new(mycelium_core::context::HotConfig::from_config(&crate::config::GossipConfig::default())),
            tls:            None,
            calls:          None,
        };
        let (peers, peer_list_rx) = watch::channel(Arc::<[NodeId]>::from(Vec::new()));
        let rx = CountedRx::new(rx, unsent.clone());
        let task = tokio::spawn(run_gossip_shard(0, rx, peer_list_rx, Arc::new(AtomicBool::new(false)), ctx));
        Shard { txs, unsent, dropped, lost, shutdown, writers, fallbacks, names, sought, task, _peers: peers }
    }

    impl Shard {
        /// Waits until every queued frame's handling has ended (the outbound count is back to 0), stops the worker,
        /// and returns `dropped_frames`.
        async fn settle_and_stop(self) -> u64 {
            let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
            while self.unsent.get() != 0 {
                assert!(tokio::time::Instant::now() < deadline, "the shard never finished its frames");
                tokio::task::yield_now().await;
            }
            let _ = self.shutdown.send(true);
            tokio::time::timeout(Duration::from_secs(30), self.task).await.expect("the worker stops").unwrap();
            drop(self.txs);
            self.dropped.load(Ordering::Relaxed)
        }
    }

    /// A writer queue whose writer has stopped.
    fn closed_writer(unsent: &Unsent) -> WriterTx {
        let (tx, rx) = mpsc::channel(1);
        drop(rx);
        WriterTx::new(tx, unsent.clone())
    }

    /// Installs `answer` as the worker's writer lookup for `target` until the guard drops.
    struct Hook(String);
    impl Drop for Hook { fn drop(&mut self) { TEST_WRITER_FOR.pin().remove(&self.0); } }
    fn hook(target: &NodeId, answer: impl Fn() -> Option<WriterTx> + Send + Sync + 'static) -> Hook {
        TEST_WRITER_FOR.pin().insert(target.to_string(), Arc::new(answer));
        Hook(target.to_string())
    }

    /// **A shard copy no writer takes, on the first lookup, is counted in `dropped_frames`** (#953): the lookup finds
    /// no writer (a lost claim, here the test hook's answer) while the node runs. Before #953 that `continue` was
    /// silent. Seen failing first with the count removed: left 0, right 1.
    #[tokio::test]
    async fn a_shard_copy_with_no_writer_is_counted() {
        let target = NodeId::new("127.0.0.1", 9531).unwrap();
        let _h = hook(&target, || None);
        assert_eq!(shard(&target, 1, false).settle_and_stop().await, 1);
    }

    /// **The same on the respawn**: the first writer is closed, and the respawn finds none. Counted once. Seen failing
    /// first with the count removed: left 0, right 1.
    #[tokio::test]
    async fn a_shard_copy_with_no_writer_to_respawn_is_counted() {
        let target = NodeId::new("127.0.0.1", 9532).unwrap();
        let s = shard(&target, 0, false);
        let (unsent, calls) = (s.unsent.clone(), Arc::new(AtomicUsize::new(0)));
        let _h = hook(&target, move || (calls.fetch_add(1, Ordering::Relaxed) == 0).then(|| closed_writer(&unsent)));
        s.txs.try_send_counted(0, "t", (Bytes::from_static(b"frame"), 0, ForwardHint::All));
        assert_eq!(s.settle_and_stop().await, 1);
    }

    /// **A respawned writer closed at once is counted** (#953; the arm logged at debug only): both lookups hand back a
    /// stopped writer. Seen failing first with the count removed: left 0, right 1.
    #[tokio::test]
    async fn a_respawned_writer_closed_at_once_is_counted() {
        let target = NodeId::new("127.0.0.1", 9533).unwrap();
        let s = shard(&target, 0, false);
        let unsent = s.unsent.clone();
        let _h = hook(&target, move || Some(closed_writer(&unsent)));
        s.txs.try_send_counted(0, "t", (Bytes::from_static(b"frame"), 0, ForwardHint::All));
        assert_eq!(s.settle_and_stop().await, 1);
    }

    /// **A copy the shard drops because the node is stopping is not counted** (#953's review: a clean shutdown is not
    /// a loss). The frames are queued with the stop already signalled; the worker's biased select takes them first and
    /// the real lookup, `get_or_spawn_writer`, refuses to spawn during shutdown. Seen failing first with the count not
    /// gated on the stop: left 3, right 0.
    #[tokio::test]
    async fn a_copy_dropped_because_the_node_is_stopping_is_not_counted() {
        let target = NodeId::new("127.0.0.1", 9534).unwrap();
        let s = shard(&target, 3, true);
        let writers = Arc::clone(&s.writers);
        assert_eq!(s.settle_and_stop().await, 0);
        assert!(writers.pin().is_empty(), "no writer was spawned during shutdown");
    }

    /// A writer queue the test reads, counted apart from the shard's own outbound count (so the shard settles while
    /// the copies wait here), handed out by the worker's lookup for `peer` until the hook drops. The same queue serves
    /// as the writer table's entry for `peer` ([`entry`]), so every copy to `peer` lands in the one receiver.
    fn tap(peer: &NodeId) -> (Hook, mpsc::Receiver<Bytes>, WriterTx) {
        let (tx, rx) = mpsc::channel(8);
        let tx = WriterTx::new(tx, Unsent::default());
        let h = { let tx = tx.clone(); hook(peer, move || Some(tx.clone())) };
        (h, rx, tx)
    }

    /// A writer's state, as the shard reads it from the writer table.
    #[derive(Clone, Copy, Debug, PartialEq)]
    enum W { Connected, Dialling, BackingOff }

    /// `peer`'s entry in the writer table: a live one (the pending sentinel) sending into `tx`, in state `w`.
    fn entry(writers: &papaya::HashMap<NodeId, mycelium_core::writer::WriterEntry>, peer: &NodeId, w: W, tx: &WriterTx) {
        writers.pin().insert(peer.clone(), mycelium_core::writer::WriterEntry {
            tx: tx.clone(),
            peer_shutdown: Arc::new(watch::channel(false).0),
            abort_handle: None,
            dropped: Arc::default(),
            fate_unknown: Arc::default(),
            connected: Arc::new(AtomicBool::new(w == W::Connected)),
            backing_off: Arc::new(AtomicBool::new(w == W::BackingOff)),
            yielded: Arc::default(),
            link: Arc::default(),
        });
    }

    fn copies(rx: &mut mpsc::Receiver<Bytes>) -> usize {
        let mut n = 0;
        while rx.try_recv().is_ok() { n += 1; }
        n
    }

    fn individual(s: &Shard, to: &NodeId) {
        s.txs.try_send_counted(0, "t", (Bytes::from_static(b"frame"), 0, ForwardHint::Individual(to.clone())));
    }

    /// **§226: an Individual frame to a pinned peer whose writer is backing off floods** — here to the shard's one
    /// forwarding target, a relay — and the pin is handed its copy too, so its writer redials once its backoff ends.
    /// A connected writer, one still on its first dial, and no writer at all take the direct route alone, as before
    /// §226 (no flood, no fallback counted). Seen failing first with the pre-§226 rule (a pin always takes the direct
    /// route): backing off, the relay took 0 copies, not 1. Seen failing first with #1005's first rule (direct only
    /// while connected): dialling, the relay took 1 copy, not 0 (#1005's review, S1).
    #[tokio::test]
    async fn an_individual_frame_to_a_pin_whose_writer_backs_off_floods() {
        let (relay, pin) = (NodeId::new("127.0.0.1", 15_761).unwrap(), NodeId::new("127.0.0.1", 15_762).unwrap());
        for w in [Some(W::BackingOff), Some(W::Dialling), Some(W::Connected), None] {
            let (_hr, mut at_relay, _) = tap(&relay);
            let (_hp, mut at_pin, pin_tx) = tap(&pin);
            let s = shard_with(vec![relay.clone()], std::slice::from_ref(&pin), 0, false);
            if let Some(w) = w { entry(&s.writers, &pin, w, &pin_tx); }
            individual(&s, &pin);
            let fallbacks = Arc::clone(&s.fallbacks);
            assert_eq!(s.settle_and_stop().await, 0);
            let floods = w == Some(W::BackingOff);
            assert_eq!(fallbacks.load(Ordering::Relaxed), u64::from(floods), "writer {w:?}: counted a fallback");
            assert_eq!((copies(&mut at_relay), copies(&mut at_pin)), (usize::from(floods), 1), "writer {w:?}: (relay, pin) copies");
        }
    }

    /// **A route's writer is handed a flooded frame's copy only at the frame's originator** (lead's decision, from PR
    /// 3b's Undialable cell). A peer that is only routed, its writer dialling or backing off: the frame floods to the
    /// relay either way; the route's writer takes a copy when this node emitted the frame (`sender_hash` its own), and
    /// none when it relays another node's. A pin is handed the copy either way (§226). Seen failing first (2026-12-16)
    /// with the hand-off on every node (`routed && true`): relayed, the route took 1 copy, not 0.
    #[tokio::test]
    async fn a_relayed_frame_hands_a_routes_writer_no_copy_and_an_originated_one_does() {
        let (relay, routed) = (NodeId::new("127.0.0.1", 15_771).unwrap(), NodeId::new("127.0.0.1", 15_772).unwrap());
        let me = NodeId::new("127.0.0.1", 8).unwrap().id_hash();
        for w in [W::Dialling, W::BackingOff] {
            for (origin, label) in [(0u64, "relayed"), (me, "originated")] {
                let (_hr, mut at_relay, _) = tap(&relay);
                let (_hp, mut at_routed, routed_tx) = tap(&routed);
                let s = shard_routed(vec![relay.clone()], &[], std::slice::from_ref(&routed), 0, false);
                entry(&s.writers, &routed, w, &routed_tx);
                s.txs.try_send_counted(0, "t", (Bytes::from_static(b"frame"), origin, ForwardHint::Individual(routed.clone())));
                assert_eq!(s.settle_and_stop().await, 0);
                let want = usize::from(origin == me);
                assert_eq!((copies(&mut at_relay), copies(&mut at_routed)), (1, want), "{w:?}, {label}: (relay, route) copies");
            }
            // A pin keeps §226's hand-off on a relayed frame.
            let (_hr, mut at_relay, _) = tap(&relay);
            let (_hp, mut at_pin, pin_tx) = tap(&routed);
            let s = shard_routed(vec![relay.clone()], std::slice::from_ref(&routed), std::slice::from_ref(&routed), 0, false);
            entry(&s.writers, &routed, W::BackingOff, &pin_tx);
            s.txs.try_send_counted(0, "t", (Bytes::from_static(b"frame"), 0, ForwardHint::Individual(routed.clone())));
            assert_eq!(s.settle_and_stop().await, 0);
            assert_eq!((copies(&mut at_relay), copies(&mut at_pin)), (1, 1), "{w:?}: a pinned and routed peer, relayed");
        }
    }

    /// **§226: the same for a target among the forwarding targets**: backing off, the frame floods to every forwarding
    /// target, the target included; otherwise it takes the direct route alone. Seen failing first with the pre-§226
    /// rule: backing off, the relay took 0 copies, not 1; and with #1005's first rule: dialling, 1, not 0.
    #[tokio::test]
    async fn an_individual_frame_to_a_target_whose_writer_backs_off_floods() {
        let (relay, target) = (NodeId::new("127.0.0.1", 15_763).unwrap(), NodeId::new("127.0.0.1", 15_764).unwrap());
        for w in [Some(W::BackingOff), Some(W::Dialling), Some(W::Connected), None] {
            let (_hr, mut at_relay, _) = tap(&relay);
            let (_ht, mut at_target, target_tx) = tap(&target);
            let s = shard_with(vec![relay.clone(), target.clone()], &[], 0, false);
            if let Some(w) = w { entry(&s.writers, &target, w, &target_tx); }
            individual(&s, &target);
            let fallbacks = Arc::clone(&s.fallbacks);
            assert_eq!(s.settle_and_stop().await, 0);
            let floods = w == Some(W::BackingOff);
            assert_eq!(fallbacks.load(Ordering::Relaxed), u64::from(floods), "writer {w:?}: counted a fallback");
            assert_eq!((copies(&mut at_relay), copies(&mut at_target)), (usize::from(floods), 1), "writer {w:?}: (relay, target) copies");
        }
    }

    /// **§226: with no forwarding targets at all, a pin is still a route** (early startup, or a node whose only route is
    /// its pin). Not backing off, the pin takes the frame directly, not counted; backing off, it is still handed the copy
    /// so its writer redials, counted a fallback (there is nothing to flood to). Seen failing first with the pre-fix
    /// empty-set arm (every Individual frame dropped): the pin took 0 copies, not 1.
    #[tokio::test]
    async fn with_no_forwarding_targets_a_pin_still_takes_the_frame() {
        let pin = NodeId::new("127.0.0.1", 15_767).unwrap();
        for w in [Some(W::Connected), Some(W::Dialling), Some(W::BackingOff), None] {
            let (_hp, mut at_pin, pin_tx) = tap(&pin);
            let s = shard_with(vec![], std::slice::from_ref(&pin), 0, false);
            if let Some(w) = w { entry(&s.writers, &pin, w, &pin_tx); }
            individual(&s, &pin);
            let fallbacks = Arc::clone(&s.fallbacks);
            assert_eq!(s.settle_and_stop().await, 0);
            assert_eq!(copies(&mut at_pin), 1, "writer {w:?}: the pin's copies");
            assert_eq!(fallbacks.load(Ordering::Relaxed), u64::from(w == Some(W::BackingOff)), "writer {w:?}: counted a fallback");
        }
    }

    /// The shard's own id hash, as an emit of this node passes it.
    fn own_hash() -> u64 { NodeId::new("127.0.0.1", 8).unwrap().id_hash() }

    async fn settled(s: &Shard) {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
        while s.unsent.get() != 0 {
            assert!(tokio::time::Instant::now() < deadline, "the shard never finished its frames");
            tokio::task::yield_now().await;
        }
    }

    /// **This node's own Individual frame with no peer to go to waits for one, and another node's does not** (#817,
    /// #990). With no forwarding target the frame is held; the forwarding set then names a member, and the frame goes
    /// to it, once. A relayed frame with nowhere to go is counted at once and never sent later: another relay may have
    /// delivered it.
    #[tokio::test]
    async fn an_own_frame_with_no_route_waits_for_one_and_a_relayed_one_does_not() {
        let (target, relay) = (NodeId::new("127.0.0.1", 15_781).unwrap(), NodeId::new("127.0.0.1", 15_782).unwrap());
        let (_ht, mut at_target, _) = tap(&target);
        let (_hr, mut at_relay, _) = tap(&relay);
        let s = shard_with(vec![], &[], 0, false);
        for origin in [own_hash(), 7] {
            s.txs.try_send_counted(0, "t", (Bytes::from_static(b"frame"), origin, ForwardHint::Individual(target.clone())));
        }
        settled(&s).await;
        assert_eq!((s.lost.at(super::IndividualDoor::NoRoute), s.lost.at(super::IndividualDoor::RelayNoRoute)), (0, 1), "held, and counted");
        // A member that is not the target: the held frame floods to it, as any Individual frame would.
        s._peers.send(Arc::from(vec![relay.clone()])).unwrap();
        let got = tokio::time::timeout(Duration::from_secs(30), at_relay.recv()).await;
        assert_eq!(got.expect("LOST: the held frame was never routed").as_deref(), Some(&b"frame"[..]));
        s._peers.send(Arc::from(vec![relay.clone(), target.clone()])).unwrap();
        individual(&s, &target);
        let lost = Arc::clone(&s.lost);
        assert_eq!(s.settle_and_stop().await, 0);
        assert_eq!((copies(&mut at_relay), copies(&mut at_target)), (0, 1), "the held frame went once, the relayed one not at all");
        assert_eq!(lost.at(super::IndividualDoor::NoRoute), 0);
    }

    /// **A held frame goes out on the first change of the forwarding set, whoever reads the change.** Another frame is
    /// already queued when the set changes, so the worker takes that one first and reads the new set with it.
    #[tokio::test]
    async fn a_held_frame_is_routed_when_a_new_frame_reads_the_change_first() {
        let target = NodeId::new("127.0.0.1", 15_785).unwrap();
        let (_ht, mut at_target, _) = tap(&target);
        let s = shard_with(vec![], &[], 0, false);
        s.txs.try_send_counted(0, "t", (Bytes::from_static(b"held"), own_hash(), ForwardHint::Individual(target.clone())));
        settled(&s).await;
        s._peers.send(Arc::from(vec![target.clone()])).unwrap();
        individual(&s, &target);
        let mut got = Vec::new();
        for _ in 0..2 {
            let f = tokio::time::timeout(Duration::from_secs(5), at_target.recv()).await;
            got.push(f.unwrap_or_else(|_| panic!("LOST: the held frame missed the change; delivered: {got:?}")).unwrap());
        }
        assert_eq!(got, [Bytes::from_static(b"frame"), Bytes::from_static(b"held")]);
        s.settle_and_stop().await;
    }

    /// **What each road is given of a call of this node's own** (`mycelium_core::process`): the peer's own writer the call with no name,
    /// relays the call under the name chosen for it, and nobody but the peer's own writer a call with none. A signal nobody waits for goes to relays
    /// under the name the node knows, and is held while it knows none. Never a copy with no name to a relay: it could run in two processes.
    #[tokio::test]
    async fn a_call_leaves_by_relays_under_its_name_or_not_at_all() {
        let (relay, target) = (NodeId::new("127.0.0.1", 15_791).unwrap(), NodeId::new("127.0.0.1", 15_792).unwrap());
        let (_hr, mut at_relay, _) = tap(&relay);
        let (_ht, mut at_target, _) = tap(&target);
        let call = |nonce: u64| mycelium_core::codec::wire_to_bytes(&WireMessage::Signal {
            ttl: 5, nonce, from: 1, to: 0, sender: NodeId::new("127.0.0.1", 8).unwrap(),
            scope: crate::signal::SignalScope::Individual(target.clone()), kind: Arc::from("k"), payload: Bytes::new(), hlc_seq: None,
        });
        let own = |s: &Shard, nonce, name| s.txs.try_send_counted(0, "t", (call(nonce), own_hash(), ForwardHint::Own(target.clone(), name, None, None)));
        let to = |f: Bytes| (mycelium_core::framing::signal_is_for(&f), f[5]);
        let drain = |rx: &mut mpsc::Receiver<Bytes>| { let mut v = Vec::new(); while let Ok(f) = rx.try_recv() { v.push(to(f)); } v };

        // The target is in the forwarding set: straight, with no name.
        let s = shard_with(vec![relay.clone(), target.clone()], &[], 0, false);
        own(&s, 1, CallName::Process(77));
        settled(&s).await;
        assert_eq!((drain(&mut at_target), drain(&mut at_relay)), (vec![(0, 1)], vec![]));
        s.settle_and_stop().await;

        // It is not.
        let s = shard_with(vec![relay.clone()], &[], 0, false);
        own(&s, 2, CallName::Process(77));
        own(&s, 3, CallName::StraightOnly);
        for nonce in [4, 6, 7] { own(&s, nonce, CallName::AsKnown); }
        settled(&s).await;
        assert_eq!((drain(&mut at_relay), drain(&mut at_target)), (vec![(77, 2)], vec![(0, 3)]), "TWICE: a relay got a call with no name");
        // It goes on looking while it holds the signal, also under a stream of other frames.
        let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
        while s.sought.pin().get(&target).copied().unwrap_or(0) < 3 {
            assert!(tokio::time::Instant::now() < deadline, "LOST: nobody asks for the name again");
            s.txs.try_send_counted(0, "t", (Bytes::from_static(b"busy"), 0, ForwardHint::Group(Arc::from("nobody"))));
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
        s.names.answered(&target, 88, 1);
        for nonce in [4, 6, 7] {
            let f = tokio::time::timeout(Duration::from_secs(5), at_relay.recv()).await.expect("LOST: held after the name was learned").unwrap();
            assert_eq!(to(f), (88, nonce), "the held signals leave in the order they were sent");
        }
        own(&s, 5, CallName::Process(77));
        settled(&s).await;
        assert_eq!(drain(&mut at_relay), [(77, 5)], "the name it was signed for, not the one learned since");
        s.settle_and_stop().await;
    }

    /// **A held frame no route appears for is counted `no_route` when its time ends**, not only when the node stops, and
    /// its time runs from when it was first held: a change of the forwarding set that brings no route does not start it
    /// again.
    #[tokio::test]
    async fn a_held_frame_past_its_time_is_counted() {
        let target = NodeId::new("127.0.0.1", 15_783).unwrap();
        let s = shard_with(vec![], &[], 0, false);
        s.txs.try_send_counted(0, "t", (Bytes::from_static(b"frame"), own_hash(), ForwardHint::Individual(target)));
        settled(&s).await;
        assert_eq!(s.lost.at(super::IndividualDoor::NoRoute), 0, "held at first");
        let began = tokio::time::Instant::now();
        let held = Duration::from_millis(crate::agent::parked::PARKED_MS);
        while began.elapsed() < held * 7 / 10 { tokio::time::sleep(Duration::from_millis(20)).await; }
        s._peers.send(Arc::from(Vec::new())).unwrap();
        let deadline = began + held + Duration::from_secs(30);
        while s.lost.at(super::IndividualDoor::NoRoute) == 0 {
            assert!(tokio::time::Instant::now() < deadline, "SILENT: the held frame was never counted");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(began.elapsed() < held * 15 / 10, "AGAIN: its time started over when it was held again: {:?}", began.elapsed());
        s.settle_and_stop().await;
    }

    /// **What is still held when the shard stops is counted.**
    #[tokio::test]
    async fn frames_held_when_the_shard_stops_are_counted() {
        let target = NodeId::new("127.0.0.1", 15_786).unwrap();
        let s = shard_with(vec![], &[], 0, false);
        for _ in 0..3 {
            s.txs.try_send_counted(0, "t", (Bytes::from_static(b"frame"), own_hash(), ForwardHint::Individual(target.clone())));
        }
        settled(&s).await;
        let lost = Arc::clone(&s.lost);
        assert_eq!(lost.at(super::IndividualDoor::NoRoute), 0);
        s.settle_and_stop().await;
        assert_eq!(lost.at(super::IndividualDoor::NoRoute), 3, "SILENT: frames held at the stop");
    }

    /// **A request is held only while its caller waits.** Two requests with no route, one whose caller waits a moment and
    /// one a minute; the route appears after the first caller has gone, and only the second request is sent.
    #[tokio::test]
    async fn a_request_whose_caller_has_gone_is_not_sent_when_a_route_appears() {
        let target = NodeId::new("127.0.0.1", 15_787).unwrap();
        let (_ht, mut at_target, _) = tap(&target);
        let s = shard_with(vec![], &[], 0, false);
        let now = mycelium_core::sim_seam::mono_now_ns();
        for (frame, waits_ms) in [(&b"gone"[..], 50u64), (&b"waits"[..], 60_000)] {
            s.txs.try_send_counted(0, "t", (Bytes::from_static(frame), own_hash(), ForwardHint::Own(target.clone(), CallName::AsKnown, Some(now + waits_ms * 1_000_000), None)));
        }
        let deadline = tokio::time::Instant::now() + Duration::from_secs(8);
        while s.lost.at(super::IndividualDoor::NoRoute) == 0 {
            assert!(tokio::time::Instant::now() < deadline, "HELD: past its caller");
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        s._peers.send(Arc::from(vec![target.clone()])).unwrap();
        let got = tokio::time::timeout(Duration::from_secs(30), at_target.recv()).await.expect("the request still awaited is sent");
        assert_eq!(got.as_deref(), Some(&b"waits"[..]));
        settled(&s).await;
        assert_eq!(copies(&mut at_target), 0);
        s.settle_and_stop().await;
    }

    /// **A writer that is backing off is handed the frame only when no relay took it** (#1187's review: a request run by a
    /// peer's old process, by a relay, and again by its new one, by this node's late dial). With a relay the target's
    /// writer gets a `Ping`, which makes it redial; alone, or with the relay's queue full, the frame itself. A
    /// target and a pin alike, this node's own frame and a relayed one. When the target's process was gone at the last try,
    /// no relay can reach it either: the frame goes to the writer alone.
    #[tokio::test]
    async fn a_backing_off_writer_gets_the_frame_only_when_no_relay_can_have_delivered_it() {
        let (relay, target) = (NodeId::new("127.0.0.1", 15_788).unwrap(), NodeId::new("127.0.0.1", 15_789).unwrap());
        for (relayed, pin, own, gone) in [
            (true, false, false, false), (true, true, false, false), (false, false, false, false), (false, true, false, false),
            (true, false, true, false), (false, false, true, true), (false, true, false, true), (false, false, false, true),
        ] {
            let (full, _full_rx) = mpsc::channel(1);
            let full = WriterTx::new(full, Unsent::default());
            assert_eq!(full.try_send_counted("t", Bytes::from_static(b"x")), mycelium_core::sim_seam::ChanVerdict::Sent);
            let (_hr, mut at_relay, relay_tx) = tap(&relay);
            let _hf = (!relayed && !gone).then(|| hook(&relay, move || Some(full.clone())));
            let (_ht, mut at_target, target_tx) = tap(&target);
            let boot = if pin { vec![relay.clone()] } else { vec![relay.clone(), target.clone()] };
            let pins: &[NodeId] = if pin { std::slice::from_ref(&target) } else { &[] };
            let s = shard_with(boot, pins, 0, false);
            entry(&s.writers, &target, W::BackingOff, &target_tx);
            s.writers.pin().get(&target).unwrap().link.set_found_gone(gone);
            let origin = if own { own_hash() } else { 7 };
            s.txs.try_send_counted(0, "t", (Bytes::from_static(b"frame"), origin, ForwardHint::Individual(target.clone())));
            let lost = Arc::clone(&s.lost);
            s.settle_and_stop().await;
            let the_frame = !relayed;
            let got = at_target.try_recv().expect("the writer is given something to redial for");
            let is_ping = matches!(mycelium_core::codec::decode_wire(&got), Ok(super::WireMessage::Ping { .. }));
            assert_eq!((is_ping, got.as_ref() == b"frame"), (!the_frame, the_frame), "relayed {relayed}, pin {pin}, own {own}, gone {gone}: {got:?}");
            assert_eq!(copies(&mut at_relay), usize::from(relayed));
            assert_eq!(lost.at(super::IndividualDoor::LeftToRelays), u64::from(!the_frame), "SILENT: the copy this node kept back");
            drop(relay_tx);
        }
    }

    /// **An Individual frame a full writer queue refuses is counted by name**, beside `dropped_frames`.
    #[tokio::test]
    async fn an_individual_frame_a_full_writer_refuses_is_counted_by_name() {
        let target = NodeId::new("127.0.0.1", 15_784).unwrap();
        let (tx, _rx) = mpsc::channel(1);
        let tx = WriterTx::new(tx, Unsent::default());
        let _h = hook(&target, move || Some(tx.clone()));
        let s = shard_with(vec![target.clone()], &[], 0, false);
        for _ in 0..3 { individual(&s, &target); }
        let lost = Arc::clone(&s.lost);
        assert_eq!(s.settle_and_stop().await, 2);
        assert_eq!(lost.at(super::IndividualDoor::WriterFull), 2);
    }

    /// **#1005's review, M1: the state judged is the state of the queue the frame goes into.** The shard caches each
    /// peer's sender. A first frame caches the target's writer; that writer is then replaced in the writer table (an
    /// eviction, and another door installing a new one) while the old queue stays open. The next frame goes into the
    /// new writer's queue — the one whose state was read — not the old cached one. Seen failing first with the cache
    /// trusted as before: the old queue took the second copy (left (2, 0), right (1, 1)).
    #[tokio::test]
    async fn a_replaced_writer_is_not_sent_to_through_the_shards_cached_sender() {
        let target = NodeId::new("127.0.0.1", 15_768).unwrap();
        let (_h, mut at_old, old_tx) = tap(&target);
        let s = shard_with(vec![target.clone()], &[], 0, false);
        entry(&s.writers, &target, W::Connected, &old_tx);
        individual(&s, &target);
        let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
        while s.unsent.get() != 0 {
            assert!(tokio::time::Instant::now() < deadline, "the shard never finished the first frame");
            tokio::task::yield_now().await;
        }
        let (new_tx, mut at_new) = mpsc::channel(8);
        entry(&s.writers, &target, W::Connected, &WriterTx::new(new_tx, Unsent::default()));
        individual(&s, &target);
        assert_eq!(s.settle_and_stop().await, 0);
        assert_eq!((copies(&mut at_old), copies(&mut at_new)), (1, 1), "(old queue, new queue) copies");
    }
}
