//! **Outbound frames not yet on the wire**, counted node-wide, so a graceful shutdown can wait for them.
//!
//! A frame a node sends crosses three hands: a gossip shard queue (`GossipTxs`), the shard worker that
//! fans it out, and each peer writer's queue and write (`WriterTx` → `run_peer_writer`). Reading queue
//! emptiness cannot tell whether that is done — a frame a shard worker or a writer has dequeued is in
//! no queue — so `flush_outbound_before_shutdown` used to end while the shutdown sweep's last tombstone
//! was still in a writer's hand, and the signal stopped the writer (the shutdown-sweep flake,
//! 2026-10-19). [`Unsent`] closes that: a count of frames handed to the outbound path and not yet
//! written to a socket or dropped.
//!
//! **The protocol.** The count is raised *before* a frame becomes visible to its consumer and lowered
//! only after the consumer is done with it, so it can never read zero while a frame is in flight:
//! - a producer raises it by one before it enqueues (to a shard, [`GossipTxs::try_send_counted`] /
//!   [`GossipTxs::send_counted`]; to a writer, [`WriterTx::try_send_counted`] /
//!   [`WriterTx::send_counted`]) and lowers it again if the enqueue fails;
//! - the shard worker raises it once per writer it hands the frame to (through [`WriterTx`]) and then
//!   lowers it for its own copy ([`Held`], dropped at the end of the frame's handling);
//! - the writer lowers it for each frame once the frame is flushed to the socket, or dropped — oversize,
//!   reconnect backoff, a failed write, a failed connect, eviction, shutdown, or the task's abort
//!   ([`Held`] and [`CountedRx`]'s drop, which closes the queue and lowers it for every frame left).
//!
//! No path may keep a count it does not hold a frame for: a leak makes every later shutdown wait its
//! whole bound (never forever — the wait is bounded). The senders are not reachable raw, so a send
//! that skips the count does not compile.
//!
//! Lock-free (one `AtomicUsize`, `Relaxed` — see [`Unsent`]), so it adds no row to the lock-order table.
//! Cost: one or two atomic read-modify-writes per frame at each hand, on one shared cache line.

use crate::framing::ForwardHint;
use crate::local_wait::{LocalWait, WaitLog};
use crate::sim_seam::ChanVerdict;
use bytes::Bytes;
use std::sync::{
    atomic::{AtomicUsize, Ordering},
    Arc,
};
use tokio::sync::mpsc;

/// One item on a gossip shard queue: the encoded frame, the sender's id hash, and how to forward it.
pub type GossipItem = (Bytes, u64, ForwardHint);

/// What a bounded wait for room in a queue came to (`send_counted_until`, #864).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RoomVerdict {
    /// The item is in the queue, counted.
    Sent,
    /// The wait ended first: the item is in no queue and nothing is counted for it.
    GaveUp,
    /// The queue's consumer has stopped: nothing is counted.
    Closed,
}

/// Wait for a slot in `tx` until `give_up` completes. **Cancel-safe**: a slot is reserved before `unsent`
/// is raised and the item placed in the same step, so a wait that gives up — or whose future is dropped —
/// leaves no count behind (an awaited `send` raised first could not promise that).
async fn reserve_counted<T, F: std::future::Future>(tx: &mpsc::Sender<T>, unsent: &Unsent, item: T, give_up: F) -> RoomVerdict {
    tokio::select! { biased;
        permit = tx.reserve() => match permit {
            Ok(permit) => {
                unsent.add(1);
                permit.send(item);
                RoomVerdict::Sent
            }
            Err(_) => RoomVerdict::Closed,
        },
        _ = give_up => RoomVerdict::GaveUp,
    }
}

/// The node-wide count of outbound frames not yet on the wire (module docs).
///
/// **`Relaxed` is enough.** The count publishes no data; a reader only asks whether it is zero. Every
/// update is a read-modify-write on the one atomic, so all of them fall in its single modification order
/// whatever the ordering, and each reads the latest value. A frame's raise happens-before its release: by
/// program order on one thread (the producer's failed enqueue, the shard's hand-off raise before its own
/// release), or through the channel, whose send synchronises with the receive that precedes the writer's
/// release. So the count cannot pass through zero while a frame is in flight. The shutdown flush raised the
/// sweep's frames itself before it reads, so by read-after-write coherence its load cannot return a value
/// older than those raises: a stale read can only be non-zero (it waits longer), never a premature zero.
#[derive(Clone, Debug, Default)]
pub struct Unsent(Arc<UnsentInner>);

#[derive(Debug, Default)]
struct UnsentInner {
    n:          AtomicUsize,
    underflows: std::sync::atomic::AtomicU64,
}

impl Unsent {
    /// Frames counted now.
    pub fn get(&self) -> usize {
        self.0.n.load(Ordering::Relaxed)
    }

    /// Releases that found fewer frames counted than they released — a frame released twice, or one
    /// released that was never counted. Zero unless the protocol is broken somewhere; the count saturates
    /// at zero rather than wrapping, so such a bug costs a shutdown its wait, never a wrapped count that
    /// would hold every later shutdown for its whole bound.
    pub fn underflows(&self) -> u64 {
        self.0.underflows.load(Ordering::Relaxed)
    }

    fn add(&self, n: usize) {
        self.0.n.fetch_add(n, Ordering::Relaxed);
    }

    fn sub(&self, n: usize) {
        if n == 0 { return; }
        let before = self.0.n
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |c| Some(c.saturating_sub(n)))
            .unwrap_or_else(|c| c);
        if before < n {
            self.0.underflows.fetch_add(1, Ordering::Relaxed);
            #[cfg(feature = "metrics")]
            metrics::counter!("gossip_outbound_count_underflows_total").increment(1);
            tracing::warn!(before, released = n, "outbound count released below zero (a frame released twice?); saturated at zero");
        }
    }

    /// A guard holding no frame, for a consumer handling one that is not in the count.
    pub fn held_none(&self) -> Held {
        self.held(0)
    }

    /// Hold `n` frames already counted, releasing them when the guard drops.
    pub(crate) fn held(&self, n: usize) -> Held {
        Held { unsent: self.clone(), n }
    }
}

/// Frames a consumer holds, already counted; released (the count lowered) on [`release`](Self::release)
/// or drop — so a `break`, an early return or an abort releases them too.
#[must_use]
#[derive(Debug)]
pub struct Held {
    unsent: Unsent,
    n:      usize,
}

impl Held {
    /// One more frame held.
    pub fn add_one(&mut self) {
        self.n += 1;
    }

    /// How many frames are held.
    pub fn len(&self) -> usize {
        self.n
    }

    /// Whether no frame is held.
    pub fn is_empty(&self) -> bool {
        self.n == 0
    }

    /// The frames held are someone else's to release now: hold none, releasing none.
    fn hand_over(&mut self) {
        self.n = 0;
    }

    /// Release every frame held now.
    pub fn release(&mut self) {
        self.unsent.sub(std::mem::take(&mut self.n));
    }

    /// Release one frame, handed on.
    pub(crate) fn release_one(&mut self) {
        if self.n > 0 { self.n -= 1; self.unsent.sub(1); }
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        self.release();
    }
}

/// A receiver of counted frames. Dropping it closes the queue and releases every frame left in it,
/// so a consumer that stops (or is aborted) leaves no count behind; a send after the close fails and
/// its producer lowers the count itself.
#[derive(Debug)]
pub struct CountedRx<T> {
    rx:     mpsc::Receiver<T>,
    unsent: Unsent,
}

impl<T> CountedRx<T> {
    /// Wrap `rx`, whose items were counted into `unsent` by their producers.
    pub fn new(rx: mpsc::Receiver<T>, unsent: Unsent) -> Self {
        Self { rx, unsent }
    }

    /// The next frame, held: the guard releases it.
    pub async fn recv(&mut self) -> Option<(T, Held)> {
        let item = self.rx.recv().await?;
        Some((item, self.unsent.held(1)))
    }

    /// The next frame if one is queued, without holding it: the caller adds it to a [`Held`] it owns.
    pub fn try_recv_into(&mut self, held: &mut Held) -> Option<T> {
        let item = self.rx.try_recv().ok()?;
        held.add_one();
        Some(item)
    }

    /// A guard holding no frame (a lane's warm-up, which has none in hand, #952).
    pub(crate) fn held_none(&self) -> Held {
        self.unsent.held(0)
    }

    /// Close the queue without dropping it: a send from now on is refused (`Closed`), and what is queued stays
    /// for [`recv`](Self::recv), which returns `None` once it is empty and no sender holds a permit (#867).
    pub fn close(&mut self) {
        self.rx.close();
    }

    /// Frames queued now.
    pub fn len(&self) -> usize {
        self.rx.len()
    }

    /// Whether no frame is queued.
    pub fn is_empty(&self) -> bool {
        self.rx.is_empty()
    }
}

impl<T> Drop for CountedRx<T> {
    fn drop(&mut self) {
        self.rx.close();
        let mut left = 0;
        while self.rx.try_recv().is_ok() {
            left += 1;
        }
        self.unsent.sub(left);
    }
}

/// The links a node opens to call peers outside its forwarding set: to whom, and how many.
#[derive(Clone, Debug)]
pub struct Calls {
    known: Known,
    /// Who has called this node from the address it names, and when: a node that has just joined can call before its membership
    /// is known here.
    callers: Arc<papaya::HashMap<crate::node_id::NodeId, u64>>,
    /// The peers outside the forwarding set this node has opened a link to, to call them, and when it last did.
    pub(crate) links: Arc<papaya::HashMap<crate::node_id::NodeId, u64>>,
    /// The peers this process has had a connection to ([`first_contact`](Self::first_contact)). At most [`MET_MAX`].
    met: Arc<papaya::HashMap<crate::node_id::NodeId, ()>>,
    /// The shards that take what a writer gives up, and this node.
    shards: GossipTxs,
    me: crate::node_id::NodeId,
}

/// How many peers a node remembers having connected to. Past it every peer counts as one it has.
const MET_MAX: usize = 4096;

/// How many links a node keeps to peers outside its forwarding set (a few more for an instant, when several shards open one).
pub const CALLED_LINKS: usize = 64;
/// How long a caller that is no member counts as known, for the reply to it; and how many are kept.
const CALLER_FOR: std::time::Duration = std::time::Duration::from_secs(10);
const CALLERS_MAX: usize = 1024;
/// A link used within this time is in use, and not closed to make room for another.
const IN_USE: std::time::Duration = std::time::Duration::from_secs(1);

/// The addresses a call may open a link to: those of nodes this one has reason to know.
///
/// **Not every target a call names.** A client of the gateway names the target of its call, and a request's `sender` is what its
/// sender wrote. A link to any address would let a client learn, by the time an answer takes, what listens where this node can
/// reach. So: a member now; one that was a member in this process, since a node that was away is declared dead and is none for a
/// moment when it is back; and what the configuration or the application pinned (`bootstrap_peers`, `connect_peer`). Never a
/// removed member. A call for any other goes by relay.
#[derive(Clone, Debug, Default)]
pub struct Known {
    pub members:   Arc<papaya::HashMap<crate::node_id::NodeId, std::time::Instant>>,
    pub removed:   Arc<crate::removal::RemovedSet>,
    /// Holds the former members ([`SwimHealth::was_member`](crate::swim_health::SwimHealth::was_member)).
    pub life:      Arc<crate::swim_health::SwimHealth>,
    pub bootstrap: Arc<[crate::node_id::NodeId]>,
    pub pinned:    Arc<papaya::HashMap<crate::node_id::NodeId, ()>>,
}

impl Known {
    /// Whether `peer` is one of them, removed or not.
    fn contains(&self, peer: &crate::node_id::NodeId) -> bool {
        self.members.pin().contains_key(peer) || self.pinned.pin().contains_key(peer) || self.bootstrap.contains(peer) || self.life.was_member(peer)
    }
}

impl Calls {
    /// For the node `me`, whose shards are `shards`, which has reason to know `known`.
    pub fn new(me: crate::node_id::NodeId, shards: GossipTxs, known: Known) -> Self {
        Self { known, callers: Arc::default(), links: Arc::default(), met: Arc::default(), shards, me }
    }

    /// Whether `peer` is a member that is called from outside the forwarding set, and another member may reach it. **What this node
    /// cannot send it goes by relay, always**: a call to such a peer that finds no link floods, so relays are as good a road as
    /// this node's own, and nothing about the peer is concluded from a dial that fails. A peer that no member has told of may
    /// not have started yet; its calls wait for the next dial.
    pub fn is_outside(&self, peer: &crate::node_id::NodeId) -> bool {
        let members = self.known.members.pin();
        self.links.pin().contains_key(peer) && members.contains_key(peer) && members.keys().any(|m| m != peer)
    }

    /// Whether relays may be the only road to `peer`, whose host answers no dial at all, so that its calls go to them: this process
    /// has never had a connection to it, and another member may reach it. For a peer in the set, too; one that refuses may only
    /// not have started yet, as every node of a small fleet at its start.
    pub fn is_silent_stranger(&self, peer: &crate::node_id::NodeId) -> bool {
        let met = self.met.pin();
        met.len() < MET_MAX && !met.contains_key(peer) && self.known.members.pin().keys().any(|m| m != peer)
    }

    /// A connection to `peer` was made.
    pub(crate) fn met(&self, peer: &crate::node_id::NodeId) {
        let met = self.met.pin();
        if met.len() < MET_MAX && !met.contains_key(peer) { met.insert(peer.clone(), ()); }
    }

    /// Whether an encoded frame is this node's own signal to one node **and names its process**: only such a one may be given to relays
    /// ([`process`](crate::process)).
    pub(crate) fn may_be_relayed(&self, frame: &[u8]) -> bool {
        crate::framing::individual_frame(frame) && crate::framing::signal_is_for(frame) != 0 && crate::framing::sent_by(frame) == Some(self.me.as_str().as_bytes())
    }

    /// Whether what this node sends `peer` next may have to go to relays from its writer's queue, so that it must name its process there: no
    /// connection stands, and the peer is [outside](Self::is_outside) the set or [was never met](Self::is_silent_stranger).
    pub fn may_need_relays(&self, peer: &crate::node_id::NodeId, connected: bool) -> bool {
        !connected && (self.is_outside(peer) || self.is_silent_stranger(peer))
    }

    /// Gives `frame`, for `peer`, to the relays. The writer has taken it from its queue and never written it, so there is one
    /// copy. `false`: the shard had no room, and it is lost.
    pub(crate) fn give_to_relays(&self, frame: Bytes, peer: &crate::node_id::NodeId) -> bool {
        let shard = peer.id_hash() as usize % self.shards.len().max(1);
        matches!(self.shards.try_send_counted(shard, "writer/first-contact", (frame, self.me.id_hash(), ForwardHint::Relays(peer.clone()))), ChanVerdict::Sent)
    }

    /// Whether a call may open a link to `peer`, which is outside the forwarding set and has no writer. It is one this
    /// node [knows](Known), or, for a **reply**, one that has just called from there ([`called_by`](Self::called_by)). And there is room, if need be in the place of the link idle longest. `false`: the call goes by relay.
    pub fn may_open(&self, peer: &crate::node_id::NodeId, reply: bool, writers: &papaya::HashMap<crate::node_id::NodeId, crate::writer::WriterEntry>) -> bool {
        let called = |p| self.callers.pin().get(p).is_some_and(|at| crate::sim_seam::mono_since(*at) < CALLER_FOR);
        if self.known.removed.is_node_removed(peer) || !self.known.contains(peer) && !(reply && called(peer)) { return false; }
        let links = self.links.pin();
        if links.len() >= CALLED_LINKS {
            let w = writers.pin();
            let ended: Vec<_> = links.iter().filter(|(p, _)| !w.get(*p).is_some_and(|e| e.is_live() && e.link.is_called())).map(|(p, _)| p.clone()).collect();
            for p in ended { links.remove(&p); }
        }
        if links.len() < CALLED_LINKS { return true; }
        let idlest = links.iter().map(|(p, at)| (*at, p.clone())).min_by_key(|(at, _)| *at);
        match idlest {
            Some((at, p)) if crate::sim_seam::mono_since(at) > IN_USE => {
                links.remove(&p);
                crate::writer::retire_peer_writer(writers, &p, std::time::Duration::from_secs(5));
                true
            }
            _ => false,
        }
    }

    /// A call for this node named `sender`, and came on a connection that `is_its_own`: under TLS its certificate names `sender`,
    /// in plaintext it comes from the address `sender` names, which says the host and not the port. The reply may open a link
    /// to it: whoever sent the call is there, so it is no third party's address. A relayed call comes on another's connection,
    /// and so, in plaintext, does one from behind a translated address; its reply goes by relay unless its sender is known.
    pub fn called_by(&self, sender: &crate::node_id::NodeId, is_its_own: bool) {
        if !is_its_own || self.known.contains(sender) { return; }
        let map = self.callers.pin();
        if map.len() >= CALLERS_MAX && !map.contains_key(sender) {
            let past: Vec<_> = map.iter().filter(|(_, at)| crate::sim_seam::mono_since(**at) >= CALLER_FOR).map(|(p, _)| p.clone()).collect();
            for p in past { map.remove(&p); }
            if map.len() >= CALLERS_MAX { return; }
        }
        map.insert(sender.clone(), crate::sim_seam::mono_now_ns());
    }

    /// `peer` is in the forwarding set, or has a route of its own: its link is not one opened for calls, or is one no longer.
    pub fn in_the_set(&self, peer: &crate::node_id::NodeId) {
        let links = self.links.pin();
        if links.contains_key(peer) { links.remove(peer); }
    }

    /// A call goes to `peer` on a link opened for calls. Said before the call is given to the writer, whose first dial asks.
    pub fn used(&self, peer: &crate::node_id::NodeId) {
        self.links.pin().insert(peer.clone(), crate::sim_seam::mono_now_ns());
    }

}

/// The gossip shard queues, with the count every send through them raises.
///
/// The senders are not exposed: a send goes through [`try_send_counted`](Self::try_send_counted) or
/// [`send_counted`](Self::send_counted), so none skips the count.
#[derive(Clone, Debug)]
pub struct GossipTxs {
    txs:    Arc<[mpsc::Sender<GossipItem>]>,
    unsent: Unsent,
    /// Set by the node as it stops, before its shards are told to: a shard refusal (`Closed`) seen after it is the
    /// node stopping, not a loss to count (#953's review). Shared by every clone.
    stopping: Arc<std::sync::atomic::AtomicBool>,
    /// How long [`send_counted`](Self::send_counted) waits for room (`GossipConfig::gossip_room_timeout_ms`).
    room_timeout_ms: u64,
    /// The waits for room that were slow, and the ones that ran out. Shared by every clone.
    waits: Arc<WaitLog>,
    /// Awaited sends begun, so a recording names the one that ran out. Shared by every clone.
    awaited: Arc<std::sync::atomic::AtomicU64>,
    /// Test-only: refusals by verdict — `Full`, `Closed` while running, `Closed` while stopping — so a test can tell
    /// backpressure from a dead shard from the stop's own closes (#953's CI failure).
    #[cfg(any(test, feature = "test-support"))]
    refusals: Arc<[std::sync::atomic::AtomicU64; 3]>,
}

impl GossipTxs {
    /// The shard queues, counted into `unsent`.
    pub fn new(txs: Vec<mpsc::Sender<GossipItem>>, unsent: Unsent) -> Self {
        Self {
            txs: txs.into(), unsent, stopping: Arc::default(),
            room_timeout_ms: crate::config::DEFAULT_GOSSIP_ROOM_TIMEOUT_MS, waits: Arc::default(), awaited: Arc::default(),
            #[cfg(any(test, feature = "test-support"))]
            refusals: Arc::default(),
        }
    }

    /// These queues, with the bound a [`send_counted`](Self::send_counted) waits for room.
    pub fn with_room_timeout_ms(mut self, ms: u64) -> Self {
        self.room_timeout_ms = ms;
        self
    }

    /// The configured bound ([`with_room_timeout_ms`](Self::with_room_timeout_ms)).
    pub fn room_timeout_ms(&self) -> u64 {
        self.room_timeout_ms
    }

    /// The waits for room in a shard ([`LocalWait::ShardRoom`]): how many were slow, and how many ran out.
    pub fn waits(&self) -> &WaitLog {
        &self.waits
    }

    /// Test-only: shard refusals since start, `(full, closed while running, closed while stopping)`.
    #[cfg(any(test, feature = "test-support"))]
    pub fn test_refusals(&self) -> (u64, u64, u64) {
        let r = |i: usize| self.refusals[i].load(Ordering::Relaxed);
        (r(0), r(1), r(2))
    }

    /// Marks the node as stopping. Called before the shutdown signal reaches the shard tasks, so a sender that finds a
    /// shard `Closed` because of the stop reads `true` here: the flag's Release store is ordered before the signal, and
    /// the shard's exit (its receiver dropped, which the sender observes) after it.
    pub fn mark_stopping(&self) {
        self.stopping.store(true, Ordering::Release);
    }

    /// Whether the node is stopping ([`mark_stopping`](Self::mark_stopping)). A shard `Closed` while this is `false`
    /// is a shard task that exited on its own (a dead shard) — a loss to count; while `true`, the stop's own doing.
    pub fn is_stopping(&self) -> bool {
        self.stopping.load(Ordering::Acquire)
    }

    /// The count these queues raise.
    pub fn unsent(&self) -> &Unsent {
        &self.unsent
    }

    /// Number of shards.
    pub fn len(&self) -> usize {
        self.txs.len()
    }

    /// Whether there are no shards.
    pub fn is_empty(&self) -> bool {
        self.txs.is_empty()
    }

    /// `(capacity left, max capacity)` per shard, for fill and depth readings.
    pub fn capacities(&self) -> impl Iterator<Item = (usize, usize)> + '_ {
        self.txs.iter().map(|tx| (tx.capacity(), tx.max_capacity()))
    }

    /// Enqueue `item` on `shard` without waiting, through the channel-readiness seam, counted.
    pub fn try_send_counted(&self, shard: usize, stream: &str, item: GossipItem) -> ChanVerdict {
        self.unsent.add(1);
        let verdict = crate::sim_seam::chan_try_send(stream, &self.txs[shard], item);
        if verdict != ChanVerdict::Sent {
            self.unsent.sub(1);
        }
        #[cfg(any(test, feature = "test-support"))]
        match verdict {
            ChanVerdict::Sent => {}
            ChanVerdict::Full => { self.refusals[0].fetch_add(1, Ordering::Relaxed); }
            ChanVerdict::Closed => { self.refusals[if self.is_stopping() { 2 } else { 1 }].fetch_add(1, Ordering::Relaxed); }
        }
        verdict
    }

    /// Enqueue `item` on `shard`, waiting for room at most the configured bound, counted. `what` names the write or the
    /// signal kind in the log. [`RoomVerdict::GaveUp`]: the bound ran out and the item is in no queue.
    ///
    /// The frame is counted **before** the wait, so a shutdown's flush waits for it too; giving up, or dropping this
    /// future, takes it off again.
    pub async fn send_counted(&self, shard: usize, what: &str, item: GossipItem) -> RoomVerdict {
        let nth = self.awaited.fetch_add(1, Ordering::Relaxed);
        self.unsent.add(1);
        let mut waiting = self.unsent.held(1);
        let ran_out = || {
            self.waits.ran_out(LocalWait::ShardRoom, what, std::time::Duration::from_millis(self.room_timeout_ms));
            RoomVerdict::GaveUp
        };
        // A frame the recording's shard had no room for is not sent by a replay whose shard has.
        if crate::sim_seam::ran_out_when_recorded("gossip/room", nth, self.room_timeout_ms).await {
            return ran_out();
        }
        let tx = &self.txs[shard];
        let permit = match tx.try_reserve() {
            Ok(permit) => permit,
            Err(mpsc::error::TrySendError::Closed(())) => return RoomVerdict::Closed,
            // Full: the clock is read only here, so a send that finds room costs what it did. Off the recording: how long
            // this host's shard took is no choice of the run.
            Err(mpsc::error::TrySendError::Full(())) => {
                let started = crate::sim_seam::mono_instant();
                let never = std::sync::atomic::AtomicBool::new(false);
                match crate::sim_seam::timeout_nth(["gossip/room"; 2], nth, self.room_timeout_ms, &never, tx.reserve()).await {
                    Some(Ok(permit)) => {
                        self.waits.completed(LocalWait::ShardRoom, what, crate::sim_seam::mono_instant().saturating_duration_since(started));
                        permit
                    }
                    Some(Err(_)) => return RoomVerdict::Closed,
                    None => return ran_out(),
                }
            }
        };
        permit.send(item);
        waiting.hand_over();
        RoomVerdict::Sent
    }

    /// Enqueue `item` on `shard`, waiting for room only until `give_up` completes, counted; cancel-safe
    /// (`reserve_counted`). A requester's own frame that must not be dropped on a full shard (#864).
    pub async fn send_counted_until<F: std::future::Future>(&self, shard: usize, item: GossipItem, give_up: F) -> RoomVerdict {
        reserve_counted(&self.txs[shard], &self.unsent, item, give_up).await
    }
}

/// A peer writer's queue, with the count every send through it raises. The sender is not exposed.
#[derive(Clone, Debug)]
pub struct WriterTx {
    tx:     mpsc::Sender<Bytes>,
    unsent: Unsent,
}

impl WriterTx {
    /// A writer queue counted into `unsent`.
    pub fn new(tx: mpsc::Sender<Bytes>, unsent: Unsent) -> Self {
        Self { tx, unsent }
    }

    /// Enqueue `frame` without waiting, through the channel-readiness seam, counted.
    pub fn try_send_counted(&self, stream: &str, frame: Bytes) -> ChanVerdict {
        self.unsent.add(1);
        let verdict = crate::sim_seam::chan_try_send(stream, &self.tx, frame);
        if verdict != ChanVerdict::Sent {
            self.unsent.sub(1);
        }
        verdict
    }

    /// Enqueue `frame`, waiting for room, counted. `false` when the writer has stopped.
    pub async fn send_counted(&self, frame: Bytes) -> bool {
        self.unsent.add(1);
        let sent = self.tx.send(frame).await.is_ok();
        if !sent {
            self.unsent.sub(1);
        }
        sent
    }

    /// Enqueue `frame`, waiting for room only until `give_up` completes, counted; cancel-safe
    /// (`reserve_counted`). A requester's own request to this writer's peer (#864).
    pub async fn send_counted_until<F: std::future::Future>(&self, frame: Bytes, give_up: F) -> RoomVerdict {
        reserve_counted(&self.tx, &self.unsent, frame, give_up).await
    }

    /// Room left in the queue.
    pub fn capacity(&self) -> usize {
        self.tx.capacity()
    }

    /// The queue's bound.
    pub fn max_capacity(&self) -> usize {
        self.tx.max_capacity()
    }

    /// Whether `other` sends into the same queue — the same writer (§226's review, M1: a cached sender checked
    /// against the writer table's entry before the entry's state is trusted for it).
    pub fn same_channel(&self, other: &WriterTx) -> bool {
        self.tx.same_channel(&other.tx)
    }

    /// Whether the writer has stopped.
    pub fn is_closed(&self) -> bool {
        self.tx.is_closed()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every way a frame leaves the path lowers the count exactly once: delivered, refused at the
    /// enqueue, or left in a queue whose consumer stopped.
    #[tokio::test]
    async fn every_exit_lowers_the_count_once() {
        let unsent = Unsent::default();
        let (tx, rx) = mpsc::channel(2);
        let wtx = WriterTx::new(tx, unsent.clone());
        let mut rx = CountedRx::new(rx, unsent.clone());
        assert_eq!(wtx.try_send_counted("t", Bytes::from_static(b"a")), ChanVerdict::Sent);
        assert_eq!(wtx.try_send_counted("t", Bytes::from_static(b"b")), ChanVerdict::Sent);
        assert_eq!(wtx.try_send_counted("t", Bytes::from_static(b"c")), ChanVerdict::Full, "a full queue refuses");
        assert_eq!(unsent.get(), 2, "a refused enqueue is not counted");
        let (_a, mut held) = rx.recv().await.unwrap();
        assert_eq!(unsent.get(), 2, "a dequeued frame stays counted while held");
        held.release();
        assert_eq!(unsent.get(), 1);
        drop(rx);
        assert_eq!(unsent.get(), 0, "a frame left in a stopped writer's queue is released");
        assert!(!wtx.send_counted(Bytes::from_static(b"d")).await, "a send after the stop fails");
        assert_eq!(unsent.get(), 0, "and is not counted");
    }

    /// Releasing more than is counted saturates at zero and is counted, rather than wrapping (a wrapped
    /// count would hold every later shutdown for its whole bound).
    #[test]
    fn an_over_release_saturates_at_zero() {
        let unsent = Unsent::default();
        unsent.add(1);
        unsent.sub(3);
        assert_eq!(unsent.get(), 0, "the count saturated at zero");
        assert_eq!(unsent.underflows(), 1, "the over-release was counted");
        unsent.add(2);
        assert_eq!(unsent.get(), 2, "and counts normally after it");
    }

    /// A held frame is released when its guard drops — a `break` or an abort releases it.
    #[test]
    fn a_dropped_guard_releases() {
        let unsent = Unsent::default();
        unsent.add(3);
        {
            let mut held = unsent.held(1);
            held.add_one();
        }
        assert_eq!(unsent.get(), 1);
    }

    /// #864: a bounded wait for room counts the frame only once it is in the queue. Giving up, or dropping the wait,
    /// leaves no count behind; room that comes in time counts it once; a stopped consumer counts nothing. Seen failing
    /// first with the count raised before an awaited `send` (a dropped wait left 1 counted, and every later shutdown
    /// flush would have waited out its bound).
    #[tokio::test]
    async fn a_bounded_wait_for_room_counts_only_a_frame_it_queued() {
        let unsent = Unsent::default();
        let (tx, mut rx) = mpsc::channel(1);
        let wtx = WriterTx::new(tx, unsent.clone());
        assert_eq!(wtx.try_send_counted("t", Bytes::from_static(b"a")), ChanVerdict::Sent);
        assert_eq!(unsent.get(), 1);
        // Full: the wait gives up.
        assert_eq!(wtx.send_counted_until(Bytes::from_static(b"b"), std::future::ready(())).await, RoomVerdict::GaveUp);
        assert_eq!(unsent.get(), 1, "a wait that gave up counts nothing");
        // Full: the wait is dropped mid-way.
        {
            let wait = wtx.send_counted_until(Bytes::from_static(b"c"), std::future::pending::<()>());
            tokio::pin!(wait);
            assert!(futures_poll_once(wait.as_mut()).await.is_none(), "still waiting for room");
        }
        assert_eq!(unsent.get(), 1, "a dropped wait counts nothing");
        // Room in time: counted once.
        let wait = wtx.send_counted_until(Bytes::from_static(b"d"), std::future::pending::<()>());
        let taken = rx.recv().await;
        assert_eq!(taken.as_deref(), Some(&b"a"[..]));
        unsent.sub(1);
        assert_eq!(wait.await, RoomVerdict::Sent);
        assert_eq!(unsent.get(), 1, "the frame that found room is counted once");
        // A stopped consumer: nothing counted.
        drop(rx);
        let (gtx, grx) = mpsc::channel::<GossipItem>(1);
        drop(grx);
        let g = GossipTxs::new(vec![gtx], unsent.clone());
        assert_eq!(
            g.send_counted_until(0, (Bytes::from_static(b"e"), 0, ForwardHint::All), std::future::pending::<()>()).await,
            RoomVerdict::Closed
        );
        assert_eq!(unsent.get(), 1);
    }

    /// **A shard with no room gives up at the bound** (#1152): the item is in no queue, nothing is left counted (so a
    /// shutdown's flush does not wait for it), and the wait is counted. While it waits the frame **is** counted; a wait
    /// dropped by its caller counts nothing; one that finds room is sent.
    #[tokio::test]
    async fn a_send_to_a_full_shard_gives_up_at_the_bound_and_leaves_no_count() {
        let unsent = Unsent::default();
        let (tx, mut rx) = mpsc::channel::<GossipItem>(1);
        let g = GossipTxs::new(vec![tx], unsent.clone()).with_room_timeout_ms(30);
        let item = |b: &'static [u8]| (Bytes::from_static(b), 0, ForwardHint::All);
        assert_eq!(g.send_counted(0, "k", item(b"a")).await, RoomVerdict::Sent);
        assert_eq!(g.send_counted(0, "k", item(b"b")).await, RoomVerdict::GaveUp);
        assert_eq!((unsent.get(), g.waits().timed_out(LocalWait::ShardRoom)), (1, 1));
        {
            let mut waiting = std::pin::pin!(g.send_counted(0, "k", item(b"c")));
            assert!(futures_poll_once(waiting.as_mut()).await.is_none(), "the shard is full");
            assert_eq!(unsent.get(), 2, "a frame waiting for room holds the shutdown's flush");
        }
        assert_eq!(unsent.get(), 1, "a dropped wait counts nothing");
        let waiting = g.send_counted(0, "k", item(b"d"));
        let taken = async { rx.recv().await.map(|i| i.0) };
        assert_eq!(tokio::join!(waiting, taken), (RoomVerdict::Sent, Some(Bytes::from_static(b"a"))));
        assert_eq!(rx.recv().await.map(|i| i.0), Some(Bytes::from_static(b"d")));
        drop(rx);
        assert_eq!(g.send_counted(0, "k", item(b"e")).await, RoomVerdict::Closed);
        assert_eq!((unsent.get(), unsent.underflows()), (2, 0), "only the two sent, which nobody released here");
    }

    /// Poll `f` once: `Some` if it completed.
    async fn futures_poll_once<F: std::future::Future + Unpin>(mut f: F) -> Option<F::Output> {
        std::future::poll_fn(|cx| match std::pin::Pin::new(&mut f).poll(cx) {
            std::task::Poll::Ready(v) => std::task::Poll::Ready(Some(v)),
            std::task::Poll::Pending => std::task::Poll::Ready(None),
        })
        .await
    }
}
