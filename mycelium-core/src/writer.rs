use crate::framing::{addressed_frame, individual_frame, relayed_frame, write_frame, WireMessage};
use crate::node_id::NodeId;
use crate::store::store_hash_acc;
use crate::stream::GossipStream;
use crate::tls::NodeTls;
use bytes::Bytes;
use std::{
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        Arc,
    },
    time::Duration,
};
use tokio::{
    io::{AsyncWriteExt, BufWriter},
    net::TcpStream,
    sync::{mpsc, watch},
    time as ttime,
};
use tracing::{debug, warn};

/// The writer channel a StateRequest goes out on; a full one skips a state sync.
const STATE_REQ_CHAN: &str = "writer/state-request";

/// **Test-only** pause, per destination peer (`NodeId` as a string), before a writer's connect — so a
/// test can hold a dequeued frame inside a slow connect while the node shuts down, or, past the connect timeout, make
/// a peer this node cannot dial while others can (§226's tests). Under `test-support` too, so the full crate's tests
/// reach it, as they reach [`TEST_CONNECT_HOLD`]: the map is empty, and the read inert, unless a test fills it, and a
/// release build refuses the feature (`scripts/check-release-blockers.sh`). `test-support` comes in through the full
/// crate's dev-dependency, so examples compile it too, as they do every hook under it (unlike `test-frame-filter`,
/// kept out of them; `mycelium-core/Cargo.toml`).
#[cfg(any(test, feature = "test-frame-filter", feature = "test-support"))]
#[doc(hidden)]
pub static TEST_CONNECT_PAUSE_MS: std::sync::LazyLock<papaya::HashMap<String, u64>> =
    std::sync::LazyLock::new(papaya::HashMap::new);

/// **Test-only** count of a data writer's dial attempts, per **source node and destination peer**: inert unless a test
/// inserts the key ([`test_dial_key`]), as for [`TEST_CONNECT_PAUSE_MS`]. The source node is told apart by its
/// `dropped_frames` counter, one `Arc` per node, which every data writer of that node holds (#874 PR 3b's Undialable
/// cell: dials per voter to one proposer).
#[cfg(any(test, feature = "test-frame-filter", feature = "test-support"))]
#[doc(hidden)]
pub static TEST_DIALS: std::sync::LazyLock<papaya::HashMap<String, Arc<AtomicU64>>> =
    std::sync::LazyLock::new(papaya::HashMap::new);

/// **Test-only** pause before a data writer's connect, per **source node and destination peer** (keyed as
/// [`TEST_DIALS`]): past the connect bound, one node cannot dial one peer while every other node can (#874 PR 3b's
/// Undialable cell: its voters cannot dial the proposer; relays can). Inert unless a test fills it.
#[cfg(any(test, feature = "test-frame-filter", feature = "test-support"))]
#[doc(hidden)]
pub static TEST_CONNECT_PAUSE_FROM_MS: std::sync::LazyLock<papaya::HashMap<String, u64>> =
    std::sync::LazyLock::new(papaya::HashMap::new);

/// **Test-only** address a node's data writer dials for a peer instead of the peer's, keyed as [`TEST_DIALS`]: the peer refuses
/// this node and takes every other's connections. Inert unless a test fills it.
#[cfg(any(test, feature = "test-frame-filter", feature = "test-support"))]
#[doc(hidden)]
pub static TEST_DIAL_TO: std::sync::LazyLock<papaya::HashMap<String, std::net::SocketAddr>> = std::sync::LazyLock::new(papaya::HashMap::new);

/// The key of [`TEST_DIALS`] for the node whose `dropped_frames` counter is `dropped_frames`, dialling `peer`.
#[cfg(any(test, feature = "test-frame-filter", feature = "test-support"))]
#[doc(hidden)]
pub fn test_dial_key(dropped_frames: &Arc<AtomicU64>, peer: &str) -> String {
    format!("{:p}|{peer}", Arc::as_ptr(dropped_frames))
}

/// **Test-only** pause, per destination peer (`NodeId` as a string), in each batch a writer writes,
/// after the queue is drained into the buffer and before the flush — so a test can hold dequeued frames
/// inside the write while the node shuts down.
#[cfg(any(test, feature = "test-frame-filter"))]
#[doc(hidden)]
pub static TEST_WRITE_PAUSE_MS: std::sync::LazyLock<papaya::HashMap<String, u64>> =
    std::sync::LazyLock::new(papaya::HashMap::new);

/// **Test-only** hold on a writer's batch, after the queue is drained into the buffer and before the
/// flush, **until released** (not a finite sleep, as [`TEST_WRITE_PAUSE_MS`] is). Keyed by
/// [`hook_key`]: the destination peer (`NodeId` as a string) for its data writer, `control/{peer}` for
/// its control lane (B1), so a test can hold one connection to a peer and not the other.
#[cfg(any(test, feature = "test-frame-filter", feature = "test-support"))]
#[doc(hidden)]
pub static TEST_WRITE_HOLD: std::sync::LazyLock<papaya::HashMap<String, Arc<WriteHold>>> =
    std::sync::LazyLock::new(papaya::HashMap::new);

/// **Test-only** hold before a writer's connect, until released — keyed as [`TEST_WRITE_HOLD`]. The
/// writer holds the frame that opened it, and its channel fills behind it.
#[cfg(any(test, feature = "test-frame-filter", feature = "test-support"))]
#[doc(hidden)]
pub static TEST_CONNECT_HOLD: std::sync::LazyLock<papaya::HashMap<String, Arc<WriteHold>>> =
    std::sync::LazyLock::new(papaya::HashMap::new);

/// **Test-only** hold after a writer's idle deadline fires and before it closes its queue, until released — keyed
/// as [`TEST_WRITE_HOLD`]. A frame sent in the hold is accepted (`Sent`) by a writer that has already chosen to
/// stop: the race of #867's enumeration, row 9.
#[cfg(test)]
static TEST_IDLE_EXIT_HOLD: std::sync::LazyLock<papaya::HashMap<String, Arc<WriteHold>>> =
    std::sync::LazyLock::new(papaya::HashMap::new);

/// **Test-only** record of a writer's idle decisions, keyed as [`TEST_WRITE_HOLD`] (#955's review, round 3): each time
/// its idle deadline fires, whether it kept the lane open with a keepalive (a warm-up within the window) or closed.
#[cfg(any(test, feature = "test-support"))]
#[doc(hidden)]
pub static TEST_IDLE_DECISIONS: std::sync::LazyLock<papaya::HashMap<String, Arc<IdleDecisions>>> =
    std::sync::LazyLock::new(papaya::HashMap::new);

/// **Test-only:** the counts behind [`TEST_IDLE_DECISIONS`].
#[cfg(any(test, feature = "test-support"))]
#[doc(hidden)]
#[derive(Default)]
pub struct IdleDecisions {
    /// Idle deadlines that wrote a keepalive and re-armed.
    pub keepalives: AtomicU64,
    /// Idle deadlines that closed the writer.
    pub closes: AtomicU64,
    /// Idle deadlines a data writer **backing off** let pass without closing (§226's review, R2-S1).
    pub held_backing_off: AtomicU64,
}

/// **Test-only** hold on a control lane's yield stop path — after its tick or its per-batch check chose to yield and
/// counted it, and before it closes its queue — until released, keyed as [`TEST_WRITE_HOLD`]. The lane's entry is
/// still in the map and live in the hold: the window in which a control frame's `may_open` met it (#944, window a).
#[cfg(any(test, feature = "test-support"))]
#[doc(hidden)]
pub static TEST_YIELD_EXIT_HOLD: std::sync::LazyLock<papaya::HashMap<String, Arc<WriteHold>>> =
    std::sync::LazyLock::new(papaya::HashMap::new);

/// **Test-only** hold in a control lane's yield tick, after the tick fired and before the lane reads `should_yield`,
/// until released — keyed as [`TEST_WRITE_HOLD`]. In the hold the task is past its `select!`: the window in which a
/// control frame's `may_open` could count and evict the lane before the task counted the same yield (#944, window b).
#[cfg(any(test, feature = "test-support"))]
#[doc(hidden)]
pub static TEST_YIELD_CHECK_HOLD: std::sync::LazyLock<papaya::HashMap<String, Arc<WriteHold>>> =
    std::sync::LazyLock::new(papaya::HashMap::new);

/// **Test-only** hold before a control lane's per-batch yield check — after it took a frame and found no stop signal,
/// before it reads `should_yield` — until released, keyed as [`TEST_WRITE_HOLD`]. The per-batch twin of
/// [`TEST_YIELD_CHECK_HOLD`] (#945's review, F2).
#[cfg(any(test, feature = "test-support"))]
#[doc(hidden)]
pub static TEST_BATCH_YIELD_CHECK_HOLD: std::sync::LazyLock<papaya::HashMap<String, Arc<WriteHold>>> =
    std::sync::LazyLock::new(papaya::HashMap::new);

/// **Test-only** hold on every writer's stop path, whatever made it stop, before it closes its queue — keyed as
/// [`TEST_WRITE_HOLD`]. The entry is still live in its map in the hold (#945's review, F1).
#[cfg(test)]
static TEST_STOP_HOLD: std::sync::LazyLock<papaya::HashMap<String, Arc<WriteHold>>> =
    std::sync::LazyLock::new(papaya::HashMap::new);

/// **Test-only:** run by [`claim_or_spawn`] after it spawns a writer and before it upgrades its claim, with the new
/// writer's sender — keyed as [`TEST_WRITE_HOLD`] — so a test can evict the claim in that window (the lost spawn
/// race, #867's enumeration, row 8).
#[cfg(test)]
#[allow(clippy::type_complexity)]
static TEST_BEFORE_UPGRADE: std::sync::LazyLock<papaya::HashMap<String, Arc<dyn Fn(&crate::outbound::WriterTx) + Send + Sync>>> =
    std::sync::LazyLock::new(papaya::HashMap::new);

/// **Test-only (Linux):** keyed as [`TEST_WRITE_HOLD`], a writer's dial binds its socket to the peer's own address
/// before it connects — the source port the kernel picks by chance in #895, chosen here so the self-connect is certain.
#[cfg(all(test, target_os = "linux"))]
static TEST_DIAL_FROM_PEER_ADDR: std::sync::LazyLock<papaya::HashSet<String>> =
    std::sync::LazyLock::new(papaya::HashSet::new);

/// **Test-only:** a hold a writer waits in until [`WriteHold::release`].
#[cfg(any(test, feature = "test-frame-filter", feature = "test-support"))]
#[doc(hidden)]
pub struct WriteHold {
    released: watch::Sender<bool>,
    /// How many batches have reached the hold.
    pub reached: AtomicU64,
}

#[cfg(any(test, feature = "test-frame-filter", feature = "test-support"))]
impl WriteHold {
    /// A hold not yet released.
    pub fn new() -> Arc<Self> {
        Arc::new(Self { released: watch::channel(false).0, reached: AtomicU64::new(0) })
    }
    /// Let every batch waiting in the hold, and every later one, go on — a hold released before any batch reaches
    /// it included (`send_replace` stores the value with no receiver; `send` would not).
    pub fn release(&self) {
        self.released.send_replace(true);
    }
    async fn wait(&self) {
        self.reached.fetch_add(1, Ordering::SeqCst);
        let mut rx = self.released.subscribe();
        let _ = rx.wait_for(|v| *v).await;
    }
}

/// The key a writer's test hooks are looked up by: the peer for a data writer, `control/{peer}` for a
/// control lane.
#[cfg(any(test, feature = "test-frame-filter", feature = "test-support"))]
fn hook_key(peer: &NodeId, lane: bool) -> String {
    if lane { format!("control/{peer}") } else { peer.to_string() }
}

/// Clears a writer's `connected` flag on every exit of its task — a `break`, an abort, a panic.
struct ConnectedFlag(Arc<AtomicBool>);

impl ConnectedFlag {
    fn set(&self, v: bool) {
        self.0.store(v, Ordering::Release);
    }
}

impl Drop for ConnectedFlag {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

/// The time bounds one peer writer runs under (row B, post-360 hardening): how long it may sit idle,
/// how long a connect plus TLS handshake may take, and the progress bound its writes and flushes run
/// under. Built from [`GossipConfig`](crate::config::GossipConfig) by [`WriterTiming::from_config`].
#[derive(Clone, Debug)]
pub struct WriterTiming {
    /// Idle eviction (`writer_idle_timeout_secs`); zero = never.
    pub idle:    Duration,
    /// TCP connect + TLS handshake (`handshake_timeout_ms`).
    pub connect: Duration,
    /// The progress bound on each batch of writes and its flush (`peer_write_stall_timeout_ms`) —
    /// progress, not whole frames (#602's review, finding 1).
    pub stall:   crate::stall::StallBound,
    /// Where an expired progress bound is counted (`SystemStats::outbound_stalls`); `None` counts
    /// nothing (tests).
    pub stalls:  Option<Arc<AtomicU64>>,
    /// Where a data writer counts the frames of a batch whose write failed or was interrupted
    /// (`SystemStats::frames_fate_unknown`, #867); `None` counts them only in the writer's entry. A control lane
    /// counts them in its own `dropped` instead.
    pub fate_unknown: Option<Arc<AtomicU64>>,
    /// Where a data writer counts the frames that never left because it stopped — evicted, shut down, idle
    /// (`SystemStats::frames_dropped_on_evict`, #867); they are in `dropped_frames` as well. `None` counts them
    /// only there.
    pub dropped_on_evict: Option<Arc<AtomicU64>>,
    /// Where a dial that connected to itself is counted (`SystemStats::outbound_self_connects_refused`, #895): the
    /// writer drops the socket and fails the connect. `None` counts it only in the log line (tests).
    pub self_connects: Option<Arc<AtomicU64>>,
    /// Where a data writer counts the `Individual` frames it lost, by door (`GET /stats` `individual_frames_dropped`).
    /// `None` counts them only in the counters above (a control lane, whose frames also go by the shared path; tests).
    pub individual_drops: Option<Arc<crate::bounds::IndividualDrops>>,
    /// The hop budget this node's own frames leave with (`default_ttl`). A frame it relays has at least one hop less, which
    /// tells the two apart ([`relayed_frame`](crate::framing)).
    pub own_ttl: u8,
    /// How long at a stretch a peer whose port refuses, or that closes each connection, passes for gone
    /// ([`PeerLink::found_gone`]): the longest this node's configuration takes to declare a dead member dead.
    pub gone_at_most: Duration,
    /// Where this node's own calls go at a first contact that fails ([`Calls`](crate::outbound::Calls)); `None`: they are dropped.
    pub calls: Option<crate::outbound::Calls>,
}

impl WriterTiming {
    /// The bounds `cfg` states.
    pub fn from_config(cfg: &crate::config::GossipConfig) -> Self {
        Self {
            idle:    Duration::from_secs(cfg.writer_idle_timeout_secs),
            connect: Duration::from_millis(cfg.handshake_timeout_ms),
            stall:   crate::stall::StallBound::write_from_config(cfg),
            stalls:  None,
            fate_unknown: None,
            dropped_on_evict: None,
            self_connects: None,
            individual_drops: None,
            own_ttl: cfg.default_ttl,
            gone_at_most: declared_dead_within(cfg),
            calls: None,
        }
    }

    /// Counts expired progress bounds into `stalls`.
    pub fn counting(mut self, stalls: Arc<AtomicU64>) -> Self {
        self.stalls = Some(stalls);
        self
    }

    /// Counts into the node's transport counters: expired progress bounds (`outbound_stalls`), batches of unknown
    /// fate (`frames_fate_unknown`), frames dropped as a writer stopped (`frames_dropped_on_evict`) and dials refused
    /// because they connected to themselves (`outbound_self_connects_refused`, #895).
    pub fn counting_bounds(mut self, bounds: &crate::bounds::TransportBounds) -> Self {
        self.stalls = Some(Arc::clone(&bounds.outbound_stalls));
        self.self_connects = Some(Arc::clone(&bounds.outbound_self_connects_refused));
        self.fate_unknown = Some(Arc::clone(&bounds.frames_fate_unknown));
        self.dropped_on_evict = Some(Arc::clone(&bounds.frames_dropped_on_evict));
        self.individual_drops = Some(Arc::clone(&bounds.individual_drops));
        self.calls = bounds.calls.get().cloned();
        self
    }

    /// The defaults' connect and write bounds with the given idle timeout.
    pub fn with_idle(idle: Duration) -> Self {
        Self { idle, ..Self::from_config(&crate::config::GossipConfig::default()) }
    }
}

/// While a writer backs off, a frame addressed to the peer ([`addressed_frame`]) may dial again after a gap: the first
/// after a dial nothing answered, doubled by each further one, up to the most, and jittered as the backoff is. A peer that
/// closes what it accepts is asked at the longest gap from the start, one that refuses the handshake later still
/// (`gap_after`).
const REDIAL_GAP_FIRST: Duration = Duration::from_millis(100);
const REDIAL_GAP_MOST: Duration = Duration::from_secs(1);

/// The least time between two warnings of one writer about dials that failed.
const DIAL_WARN_EVERY_NS: u64 = 10_000_000_000;

/// The gap after a failed dial, `next` holding the one an unanswered dial takes. A peer that answered and refused the
/// handshake may be holding its one slot for this node's control lane, which gives it up within a yield tick: two ticks at
/// least, so the writer is refused once (M1).
fn gap_after(refused: bool, backoff: Duration, next: &mut Duration) -> Duration {
    if refused {
        let ticks = Duration::from_millis(2 * crate::control_lane::yield_tick_ms(backoff));
        return ticks + jittered(ticks / 4);
    }
    let gap = *next;
    *next = (gap * 2).min(REDIAL_GAP_MOST);
    jittered(gap)
}

/// What a writer's task and its owner tell each other: shared by the entry and the task.
#[derive(Debug, Default)]
pub struct PeerLink {
    /// Signalled once by [`retire_peer_writer`]: write what is queued, then stop.
    retired: tokio::sync::Notify,
    /// Whether the peer's process was gone when this writer last tried it: its port refused the dial, it closed the
    /// connection, or it cut one handshake off — for `WriterTiming::gone_at_most` at a stretch. It
    /// says something only while the writer backs off: every failure sets it before `backing_off`, and a connection leaves
    /// it. Cleared there, a frame routed between the two stores met a writer backing off from a peer that is not gone.
    gone:    AtomicBool,
    /// Whether the link was opened to call a peer outside the forwarding set: it closes after [`CALLED_IDLE`].
    called:  AtomicBool,
    /// The gap the last failed dial set, for the tests.
    #[cfg(test)]
    gap_ms:  AtomicU64,
}

impl PeerLink {
    /// Whether the peer's process was gone when this writer last tried it. No relay reaches a process that is not there, so
    /// a frame for it goes to this writer alone and waits for its next dial: one copy, which one process can run. After a
    /// dial that timed out, a handshake refused with a reason or cut off twice running, or a stalled write, the peer may be alive and reached by others.
    pub fn found_gone(&self) -> bool {
        self.gone.load(Ordering::Acquire)
    }

    /// Whether this link was opened to call a peer outside the forwarding set.
    pub fn is_called(&self) -> bool {
        self.called.load(Ordering::Relaxed)
    }

    /// The peer is outside the forwarding set (`true`), or is in it now.
    pub fn set_called(&self, v: bool) {
        self.called.store(v, Ordering::Relaxed);
    }

    /// For tests outside this crate: as [`found_gone`](Self::found_gone) reads it.
    #[cfg(any(test, feature = "test-support"))]
    #[doc(hidden)]
    pub fn set_found_gone(&self, v: bool) {
        self.gone.store(v, Ordering::Release);
    }
}

/// How long a peer that refuses this node's dials, or closes its connections at once, passes for a process that is not
/// there: as long as `cfg` may take to declare a dead member dead, which removes it and its writer. One still a member
/// after that refuses only this node, and relays may reach it.
fn declared_dead_within(cfg: &crate::config::GossipConfig) -> Duration {
    let tick = Duration::from_secs(cfg.health_check_interval_secs);
    if cfg.swim_failure_detector {
        let ms = Duration::from_millis;
        // A tick more for the first probe to pick the member.
        crate::swim_health::SwimHealth::worst_case_detection(
            ms(cfg.swim_suspicion_timeout_ms), ms(cfg.swim_probe_timeout_ms), ms(cfg.swim_probe_interval_ms),
        ).saturating_add(tick)
    } else {
        // The silence allowed, and the ticks at its two ends.
        tick.saturating_mul(cfg.peer_eviction_intervals.saturating_add(2).min(u64::from(u32::MAX)) as u32)
    }
}

/// Whether a TCP connect that failed so was answered by the peer's host with no process behind the port: refused, or reset
/// because the listener went away as it was dialled, which a node that is stopping does.
fn answered_by_no_process(e: std::io::ErrorKind) -> bool {
    use std::io::ErrorKind::{ConnectionAborted, ConnectionRefused, ConnectionReset};
    matches!(e, ConnectionRefused | ConnectionReset | ConnectionAborted)
}

/// Whether a TLS handshake that failed so was cut off, not refused with a reason: a node that is stopping closes what it
/// accepted a moment ago. So does one at its connection cap.
fn cut_off(e: std::io::ErrorKind) -> bool {
    e == std::io::ErrorKind::UnexpectedEof || e == std::io::ErrorKind::BrokenPipe || answered_by_no_process(e)
}

/// How long a first contact may take before the calls that wait for it go to the relays; the dial goes on. On a slow road, a round
/// trip of 300 ms and a TLS handshake, the first call goes that way: that costs the relays' work and no connection.
const FIRST_CONTACT: Duration = Duration::from_millis(500);

/// How long a link opened to call a peer outside the forwarding set stays without a frame. The peer holds one inbound connection
/// for each of its callers; a pair that calls often keeps its link, and `connect_peer` pins one.
const CALLED_IDLE: Duration = Duration::from_secs(2);

/// The least a connection lasts that was made to a process, not merely accepted and closed.
const LIVED: Duration = Duration::from_millis(250);

/// When a writer's failed dials are warned about: once an interval, with the frames dropped and the dials failed since the
/// last warning.
#[derive(Default)]
struct DialReport {
    gate:   crate::bounds::WarnGate,
    unsaid: usize,
}

impl DialReport {
    /// A dial failed at `now_ns` and `dropped` frames went with it: what to warn, if a warning is due.
    fn failed(&mut self, now_ns: u64, dropped: usize) -> Option<(usize, u64)> {
        self.unsaid += dropped;
        let before = self.gate.admit(now_ns, DIAL_WARN_EVERY_NS)?;
        Some((std::mem::take(&mut self.unsaid), before + 1))
    }
}

/// The connection a writer holds.
type Conn = BufWriter<crate::stall::StallGuard<GossipStream>>;

/// Completes when the peer has closed or reset `conn` (never, with none). A gossip connection carries frames one way, from
/// the writer, so the only thing its reading side can say is that it has ended; bytes a peer sends on it are discarded.
/// Cancel-safe: a read that is dropped has taken nothing.
async fn peer_closed(conn: &mut Option<Conn>) {
    use tokio::io::AsyncReadExt;
    let Some(c) = conn.as_mut() else { return std::future::pending().await };
    let mut buf = [0u8; 256];
    loop {
        match c.read(&mut buf).await {
            Ok(0) | Err(_) => return,
            Ok(_) => {}
        }
    }
}

/// [`peer_closed`], asked without waiting for a peer that has not.
///
/// The kernel is asked first: the runtime learns of a close only when it next polls the socket, and a frame can be in hand
/// before that. Bytes ahead of the close hide it from that question, so they are read, with a turn for the runtime between
/// tries, until the socket is empty or ended; [`CLOSE_LOOKS`] tries at most, for a peer that never stops sending.
async fn is_closed_now(conn: &mut Option<Conn>) -> bool {
    for _ in 0..CLOSE_LOOKS {
        let Some(c) = conn.as_ref() else { return false };
        let mut byte = [std::mem::MaybeUninit::uninit(); 1];
        match socket2::SockRef::from(c.get_ref().get_ref().tcp()).peek(&mut byte) {
            Ok(0) => return true,
            Ok(_) => {}
            Err(e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::Interrupted) => return false,
            Err(_) => return true,
        }
        {
            let closed = peer_closed(conn);
            tokio::pin!(closed);
            if std::future::poll_fn(|cx| std::task::Poll::Ready(closed.as_mut().poll(cx).is_ready())).await {
                return true;
            }
        }
        tokio::task::yield_now().await;
    }
    false
}

/// How often [`is_closed_now`] looks behind bytes a peer has sent.
const CLOSE_LOOKS: usize = 32;

/// Returns a jittered backoff in `[backoff/2, backoff*3/2]`.
fn jittered(backoff: Duration) -> Duration {
    let half = backoff.as_millis() as u64 / 2;
    backoff / 2 + Duration::from_millis(fastrand::u64(0..=half * 2))
}

/// Long-lived task that owns the TCP connection to one peer.
///
/// Receives pre-serialized frames over `rx` and writes them in order.
/// After the first frame is written, the task drains any additional queued frames
/// into the `BufWriter` before flushing — coalescing multiple small gossip messages
/// into a single (or fewer) kernel write calls. Reconnects transparently after write
/// failures; backs off for `backoff` after each connect failure so a dead peer
/// doesn't cause a connect storm. Exits on global shutdown, per-peer eviction
/// signal, or when all senders drop.
///
/// Every frame it takes from `rx` stays counted in the node's outbound count
/// ([`crate::outbound`]) until it is flushed to the socket or dropped — by any path,
/// a `break` and an abort included — so a graceful shutdown waits for it *before* the
/// signal rather than racing it (the shutdown-sweep flake, 2026-10-19).
///
/// **Every frame it accepted and did not write is counted, by what is known of it** (#867's enumeration). A frame
/// that never left — taken during the reconnect backoff, held through a failed connect, oversize, or queued (or in
/// hand before any write) when the task stops — is in `dropped_frames` and `peer_dropped`; those lost as the task
/// stops are also in [`WriterTiming::dropped_on_evict`]. A batch whose write failed or was interrupted may have
/// partly arrived: an ack names its rung, and this one is unknown, so it is in [`WriterTiming::fate_unknown`] and
/// `peer_fate_unknown`, never in `dropped_frames`. On every exit the queue is closed **before** it is counted, so a
/// frame offered after is refused (`Closed`, and its sender respawns a writer) rather than accepted and lost.
///
/// **It notices that the peer has gone before it writes** (#746). TCP takes a write to a peer whose process has ended,
/// so the first frame after a restart used to vanish into the old connection, counted as written. The task watches its
/// socket for the peer's close while it waits, and asks once more with a frame in hand: a closed connection is dropped,
/// and the frame — which has not left — goes on a new one. The second connection in a row that ends sooner than `backoff`
/// after it was made counts as a failed connect (a peer that accepts and closes is not redialled per frame). Nothing
/// already written is ever sent again: the process that has gone may have acted on it. Nor is a frame this node only relays
/// carried over a close, since another relay may have delivered it to that process. How much of it the peer read, the
/// connection cannot say, so the close is counted and no frame is ([`TransportBounds::connections_closed_by_peer`](crate::bounds::TransportBounds)).
///
/// `connected` is set while the task holds a connected socket (after the handshake, until the socket
/// is dropped or the task exits) — what the control lane's rules read (B1, M1).
///
/// With `lane` set the task is a peer's **control lane** (B1, [`crate::control_lane`]) and differs in
/// four ways: it closes when the peer's data writer has no connected socket (before each batch and on a
/// [`yield_tick_ms`](crate::control_lane::yield_tick_ms) tick, counted
/// `yielded`); a failed connect starts the lane's refused backoff and ends the task; a failed write ends
/// the task; and every frame it takes and does not write — a batch of unknown fate included — is counted in the
/// lane's `dropped` only, once. It never sits in a reconnect backoff: the next control frame — or a gateway's
/// warm-up at a cancellable call's dispatch (`ControlLane::warm`, #952) — opens a new lane, if the rules allow. A lane
/// a warm-up spawned connects at once with no frame in hand and writes an empty `StateResponse` as its first frame.
#[allow(clippy::too_many_arguments)]
pub async fn run_peer_writer(
    peer: NodeId,
    mut rx: crate::outbound::CountedRx<Bytes>,
    backoff: Duration,
    timing: WriterTiming,
    mut shutdown_rx: watch::Receiver<bool>,
    mut peer_shutdown_rx: watch::Receiver<bool>,
    dropped_frames: Arc<AtomicU64>,
    peer_dropped: Arc<AtomicU64>,
    peer_fate_unknown: Arc<AtomicU64>,
    tls: Option<Arc<NodeTls>>,
    connected: Arc<AtomicBool>,
    backing_off: Arc<AtomicBool>,
    yielded: Arc<AtomicBool>,
    link: Arc<PeerLink>,
    lane: Option<Arc<crate::control_lane::ControlLane>>,
) {
    let connected = ConnectedFlag(connected);
    #[cfg(any(test, feature = "test-frame-filter", feature = "test-support"))]
    let hook = hook_key(&peer, lane.is_some());
    // Frames taken (or accepted) that never left (#867's enumeration, rows 2, 3, 5, 7–9). A lane's go to the lane's
    // `dropped` (its shared copy went by the shared path), never to the data path's `dropped_frames`; a data
    // writer's to `dropped_frames` and its entry's `dropped`.
    let count_never_left = |n: usize| {
        if n == 0 {
            return;
        }
        let n = n as u64;
        if let Some(l) = lane.as_ref() {
            l.stats.dropped.fetch_add(n, Ordering::Relaxed);
            #[cfg(feature = "metrics")]
            metrics::counter!("gossip_control_lane_dropped_total").increment(n);
        } else {
            dropped_frames.fetch_add(n, Ordering::Relaxed);
            peer_dropped.fetch_add(n, Ordering::Relaxed);
            #[cfg(feature = "metrics")]
            metrics::counter!("gossip_frames_dropped_total").increment(n);
        }
    };
    // A batch whose write failed or was interrupted (rows 4 and 7): some of it may have reached the peer, so it is
    // neither delivered nor dropped. A lane counts it in its `dropped`, as it always has.
    let count_fate_unknown = |n: usize| {
        if n == 0 {
            return;
        }
        if lane.is_some() {
            count_never_left(n);
            return;
        }
        if let Some(c) = timing.fate_unknown.as_ref() {
            c.fetch_add(n as u64, Ordering::Relaxed);
        }
        peer_fate_unknown.fetch_add(n as u64, Ordering::Relaxed);
        #[cfg(feature = "metrics")]
        metrics::counter!("gossip_frames_fate_unknown_total").increment(n as u64);
    };
    let mut yield_tick = lane.as_ref().map(|_| crate::sim_seam::interval_ms(
        format!("{}/{peer}", crate::control_lane::YIELD_STREAM),
        crate::control_lane::yield_tick_ms(backoff),
        tokio::time::MissedTickBehavior::Delay,
    ));
    // `Individual` frames lost, by door: a request, a reply or a vote is not repaired by anti-entropy.
    let note_individual = |door: crate::bounds::IndividualDoor, n: usize| {
        if let Some(d) = timing.individual_drops.as_ref() { d.note(door, n, &peer); }
    };
    let mut redial_gap = REDIAL_GAP_FIRST;
    let mut dial_report = DialReport::default();
    // Since when the peer has been gone without a connection that lasted, and whether it still passes for gone.
    let mut gone_since: Option<u64> = None;
    // Whether the last dial was cut off in its handshake. A node that is stopping does that once, and then its port refuses;
    // one that does it again is alive and turns this node away, and relays may reach it.
    let mut cut_before = false;
    let still_gone = |since: &mut Option<u64>| {
        let now = crate::sim_seam::mono_now_ns();
        crate::sim_seam::mono_since(*since.get_or_insert(now)) < timing.gone_at_most
    };
    // How many of the frames queued now were queued before the last connection ended. One that another node sent may have
    // reached the process that has gone by another relay: it is dropped, not carried to the next process.
    let mut from_before = 0usize;
    // Gives `$frame` to the relays if it is this node's own request, reply or vote: `true` once this writer no longer has it. It
    // is offered only before the connection it would go on exists.
    macro_rules! to_relays {
        ($frame:expr, $held:expr) => {{
            match timing.calls.as_ref().filter(|_| individual_frame(&$frame) && !relayed_frame(&$frame, timing.own_ttl)) {
                Some(c) => {
                    if !c.give_to_relays($frame.clone(), &peer) {
                        count_never_left(1);
                        note_individual(crate::bounds::IndividualDoor::ShardFull, 1);
                    }
                    $held.release_one();
                    true
                }
                None => false,
            }
        }};
    }
    // A dial failed with `$frame` in hand: that frame and the `$behind` queued with it are dropped, so no frame waits out
    // one failure after another and reaches the peer long after a copy that flooded.
    // At a first contact this node's own calls among them go to the relays instead.
    macro_rules! drop_after_failed_dial {
        ($frame:expr, $held:expr, $carry:expr, $behind:expr, $first:expr, $why:expr) => {{
            // Empty: the frame that was here has gone to the relays already.
            if !$frame.is_empty() && !($first && to_relays!($frame, $held)) {
                // Row 3 of #867's enumeration: the frame in hand never left.
                count_never_left(1);
                note_individual(crate::bounds::IndividualDoor::DialFailed, usize::from(individual_frame(&$frame)));
            }
            let mut behind = 0;
            for _ in 0..$carry.len().saturating_add($behind) {
                let Some(f) = $carry.pop_front().or_else(|| rx.try_recv_into(&mut $held)) else { break };
                if $first && to_relays!(f, $held) { continue; }
                count_never_left(1);
                behind += usize::from(individual_frame(&f));
            }
            note_individual(crate::bounds::IndividualDoor::Backoff, behind);
            // What was queued when a connection ended has gone with it.
            from_before = 0;
            match dial_report.failed(crate::sim_seam::mono_now_ns(), $held.len()) {
                Some((frames, dials)) => warn!("{}; {frames} frame(s) dropped since the last such warning, in {dials} failed dial(s)", $why),
                None => debug!("{}; {} frame(s) dropped", $why, $held.len()),
            }
        }};
    }
    let mut conn: Option<Conn> = None;
    let mut connected_at: u64 = 0;
    // Whether a connection that ended after `lived` counts as a failed connect: the second in a row that lasted less
    // than `LIVED`. One that lasted longer was made to a process that served it: a peer that restarted, or one that closed a
    // caller's connection to make room (`InboundLinks`), and is redialled at once. The first is redialled at once too;
    // a peer that accepts and closes every time is dialled at the backoff's gaps.
    let mut quick_closes = 0u32;
    let is_outside = || lane.is_none() && timing.calls.as_ref().is_some_and(|c| c.is_outside(&peer));
    // A peer called from outside the forwarding set is backed off from at the first: relays have its calls meanwhile.
    let mut closes_quickly = |lived: Duration| {
        quick_closes = if lived < LIVED { quick_closes.saturating_add(1) } else { 0 };
        quick_closes > u32::from(!is_outside())
    };
    // Identity-and-lifecycle I2 (#796's review, must-address 6): the roots generation the session's handshake was judged
    // under, and the peer's certificate. When the node's roots change, the session is re-judged before its next write,
    // and dropped when the new roots refuse the peer — no verifier runs on an established session, so without this an
    // old-root peer kept receiving after a narrow. The reconnect then handshakes under the new roots.
    #[cfg(feature = "tls")]
    let mut session: Option<(u64, Vec<u8>)> = None;
    #[cfg(feature = "tls")]
    let mut own_record: Option<Bytes> = None;
    // Stores (fail_time, actual_backoff) where actual_backoff is jittered so
    // simultaneous reconnects after a partition don't all fire at the same instant.
    // (when it failed, how long to wait) — monotonic nanoseconds from the clock seam, so a replay
    // reproduces a reconnect backoff instead of spending it. Then the gap after
    // which a frame addressed to the peer may dial all the same.
    let mut last_fail: Option<(u64, Duration, Duration)> = None;
    // Idle eviction: track when we last took or wrote a frame (refreshed after every batch's write, #867). None = no
    // timeout configured.
    let idle_timeout = timing.idle;
    // The one place the deadline is armed: at the start, when a batch's first frame is taken, and after its write.
    let idle_from_now = || {
        let idle = if link.is_called() && (idle_timeout.is_zero() || idle_timeout > CALLED_IDLE) { CALLED_IDLE } else { idle_timeout };
        (!idle.is_zero()).then(|| ttime::Instant::now() + idle)
    };
    let mut idle_deadline: Option<ttime::Instant> = idle_from_now();
    // A lane spawned by a warm-up (`ControlLane::warm`, #952) connects at once, with no frame in hand, and writes an
    // empty `StateResponse` as its first frame. A flag, never a queued frame: it takes no slot of the lane's channel.
    let mut warm_start = lane.as_ref().is_some_and(|l| l.take_warm_up(&peer));
    // A lane whose peer was warmed within the last idle window (`ControlLane::warm`, #955's review round 2): its idle
    // arm writes an empty `StateResponse` and re-arms instead of closing — a keepalive that also resets the receiver's
    // `inbound_idle_timeout_secs`, so a lane held open by warm-ups is never closed under the gateway at the far end.
    let warmed_within_idle = || lane.as_ref().is_some_and(|l| l.warmed_within(&peer, idle_timeout));
    let mut keepalive = false;
    // §226's review, R2-S1: a data writer backing off does not close on idle. Its `backing_off` flag is what makes the
    // shard flood a pinned or target peer's frames; closed, the flag went with it, the next frame spawned a writer with
    // a clear flag, took the direct route, and was lost at its failed dial — every frame, for a peer reached less
    // often than the idle timeout. So it stays until it connects, is evicted (SWIM `BecameDead`, the active set's
    // trim, a removal, `disconnect_peer`), its queue closes, or the node stops: at most one writer per peer this node
    // cannot dial. Its idle deadline is disarmed while it stays (`None`: the arm never fires, so an empty queue does
    // not spin) and re-armed by its next write or failed connect.
    let mut disarm_idle = false;
    let mut closed_while_idle = false;

    // What the task holds as it stops: the frames in hand that never left, the frames of a batch whose write was
    // interrupted (fate unknown), and the guard that keeps them in the outbound count until they are counted here.
    let stop: Stop = loop {
        // biased: data path checked first so a burst of frames drains before shutdown.
        // The idle arm uses pending() when no timeout is configured so it never fires.
        // `held` keeps the frame (and the batch `write` adds to it) counted until the end of this
        // iteration — written, or dropped by any `continue`/`break` below.
        // `None`: the yield tick fired.
        let mut warm_up = std::mem::take(&mut warm_start);
        let taken: Option<(Bytes, crate::outbound::Held)> = if warm_up { Some((Bytes::new(), rx.held_none())) } else { tokio::select! { biased;
            msg = rx.recv() => match msg {
                Some(d) => Some(d),
                None => break Stop::default(), // all senders dropped: the queue is closed and empty
            },
            _ = shutdown_rx.wait_for(|v| *v) => break Stop::default(),
            _ = peer_shutdown_rx.wait_for(|v| *v) => break Stop::default(),
            // Retired: no frame is taken from now on, and what is queued is written before `recv` ends the loop.
            _ = link.retired.notified() => { rx.close(); None }
            _ = peer_closed(&mut conn) => { closed_while_idle = true; None }
            _ = async {
                match idle_deadline {
                    Some(d) => ttime::sleep_until(d).await,
                    None    => std::future::pending().await,
                }
            } => {
                if lane.is_none() && backing_off.load(Ordering::Acquire) {
                    #[cfg(any(test, feature = "test-support"))]
                    if let Some(d) = TEST_IDLE_DECISIONS.pin().get(&hook) {
                        d.held_backing_off.fetch_add(1, Ordering::SeqCst);
                    }
                    disarm_idle = true;
                    None
                } else {
                let keep = warmed_within_idle();
                #[cfg(any(test, feature = "test-support"))]
                if let Some(d) = TEST_IDLE_DECISIONS.pin().get(&hook) {
                    if keep { d.keepalives.fetch_add(1, Ordering::SeqCst) } else { d.closes.fetch_add(1, Ordering::SeqCst) };
                }
                if keep { keepalive = true; None } else {
                    // Closing idle: a lane drops what its warm-ups left for `peer` (#955's review, round 3).
                    if let Some(l) = lane.as_ref() { l.forget_warm_ups(&peer); }
                    break Stop { idle: true, ..Stop::default() }
                }
                }
            },
            // A control lane's yield tick (M1): an idle lane still closes within the tick of the data
            // writer losing its socket. A data writer never takes this arm. A ticker made once per lane, not
            // a sleep armed per iteration: a frame's arrival does not cancel and re-arm it, and the seam's
            // ticker asks a cancelled tick again rather than skipping it (#832's review, F6).
            _ = async {
                match yield_tick.as_mut() {
                    Some(t) => t.tick().await,
                    None => std::future::pending().await,
                }
            } => None,
        } };
        if std::mem::take(&mut disarm_idle) {
            idle_deadline = None;
        }
        // The peer closed the connection (it restarted, stopped, or refused this node): noticed as it waited, or now, with
        // a frame in hand that must not go into it.
        let closed_now = std::mem::take(&mut closed_while_idle) || (taken.is_some() && is_closed_now(&mut conn).await);
        if closed_now {
            from_before = rx.len();
            let lived = Duration::from_nanos(crate::sim_seam::mono_now_ns().saturating_sub(connected_at));
            debug!("{peer} closed the connection after {lived:?}");
            if lane.is_none() {
                if let Some(d) = timing.individual_drops.as_ref() { d.note_closed_by_peer(&peer); }
                if lived >= LIVED { gone_since = None; }
                if closes_quickly(lived) {
                    last_fail = Some((crate::sim_seam::mono_now_ns(), jittered(backoff), jittered(REDIAL_GAP_MOST)));
                    link.gone.store(!is_outside() && still_gone(&mut gone_since), Ordering::Release);
                    // Set before `connected` is cleared, as at a failed write (R2-M2).
                    backing_off.store(true, Ordering::Release);
                }
            }
            conn = None;
            connected.set(false);
            #[cfg(feature = "tls")]
            {
                session = None;
            }
            if lane.is_some() {
                // As at a failed write: the lane closes, and the next control frame opens a new one if the rules allow. The
                // frame in hand has gone by the shared path too.
                break match taken {
                    Some((data, held)) => Stop::never_left(held, &data),
                    None => Stop::default(),
                };
            }
        }
        // The idle arm's keepalive: written as a warm-up's first frame is, nothing in hand, nothing counted.
        let taken = if std::mem::take(&mut keepalive) {
            warm_up = true;
            Some((Bytes::new(), rx.held_none()))
        } else {
            taken
        };
        if let Some((data, held)) = &taken {
            // The frame in hand at a close was taken before it was counted.
            let before = closed_now || from_before > 0;
            if !closed_now { from_before = from_before.saturating_sub(held.len()); }
            if before && relayed_frame(data, timing.own_ttl) {
                count_never_left(held.len());
                note_individual(crate::bounds::IndividualDoor::RelayLate, 1);
                continue;
            }
        }
        let Some((mut data, mut held)) = taken else {
            // The tick fired. Checked after the `select!`, which has ended, so a test hold here is past it.
            #[cfg(any(test, feature = "test-support"))]
            {
                let hold = TEST_YIELD_CHECK_HOLD.pin().get(&hook).cloned();
                if let Some(h) = hold { h.wait().await; }
            }
            if let Some(l) = lane.as_ref()
                && l.should_yield(&peer)
            {
                // Counted once per lane (#944): a control frame's `may_open` may have counted this yield already.
                if !yielded.swap(true, Ordering::AcqRel) {
                    l.stats.yielded.fetch_add(1, Ordering::Relaxed);
                    #[cfg(feature = "metrics")]
                    metrics::counter!("gossip_control_lane_yielded_total").increment(1);
                }
                debug!("Control lane to {peer} yields: its data writer has no connected socket");
                break Stop { yielded: true, ..Stop::default() };
            }
            continue;
        };
        // Told to stop while frames were queued (#875's review, M1/M2): the biased `select!` takes a frame before it
        // sees the signal, so without this check a stopping writer wrote a batch the write `select!` then abandoned
        // (counted fate-unknown though it never left), or, in its backoff, burned its queue through the backoff drop
        // (counted dropped, not on the eviction door). The frame in hand never left.
        if *shutdown_rx.borrow() || *peer_shutdown_rx.borrow() {
            break Stop::never_left(held, &data);
        }
        // A control lane yields before each batch, too (M1).
        #[cfg(any(test, feature = "test-support"))]
        if lane.is_some() {
            let hold = TEST_BATCH_YIELD_CHECK_HOLD.pin().get(&hook).cloned();
            if let Some(h) = hold { h.wait().await; }
        }
        if let Some(l) = lane.as_ref()
            && l.should_yield(&peer)
        {
            // Counted once per lane (#944), as at the tick.
            if !yielded.swap(true, Ordering::AcqRel) {
                l.stats.yielded.fetch_add(1, Ordering::Relaxed);
                #[cfg(feature = "metrics")]
                metrics::counter!("gossip_control_lane_yielded_total").increment(1);
            }
            debug!("Control lane to {peer} yields: its data writer has no connected socket");
            break Stop { yielded: true, ..Stop::never_left(held, &data) };
        }
        idle_deadline = idle_from_now();

        if let Some((fail_time, fail_backoff, fail_gap)) = last_fail
            && crate::sim_seam::mono_since(fail_time) < fail_backoff {
                // The backoff waits out a dead peer, and cannot tell one that has just restarted. A frame addressed to the
                // peer — a request, a reply, an anti-entropy answer — has no one else to carry it, so it dials after a
                // gap; a write, which anti-entropy repairs, is dropped.
                if addressed_frame(&data) {
                    let gap = fail_gap.min(fail_backoff).saturating_sub(crate::sim_seam::mono_since(fail_time));
                    // Another node's frame does not wait: other relays have it, and by the next dial one may have delivered
                    // it to a process that has gone again.
                    if !gap.is_zero() && relayed_frame(&data, timing.own_ttl) {
                        count_never_left(1);
                        note_individual(crate::bounds::IndividualDoor::RelayLate, 1);
                        continue;
                    }
                    // Nor does this node's own for a peer outside the forwarding set: it goes by relay.
                    if !gap.is_zero() && is_outside() && to_relays!(data, held) { continue; }
                    if !gap.is_zero() {
                        let ms = u64::try_from(gap.as_millis()).unwrap_or(u64::MAX).saturating_add(1);
                        tokio::select! { biased;
                            _ = shutdown_rx.wait_for(|v| *v) => break Stop::never_left(held, &data),
                            _ = peer_shutdown_rx.wait_for(|v| *v) => break Stop::never_left(held, &data),
                            _ = crate::sim_seam::sleep_ms("writer/addressed-redial", ms) => {}
                        }
                    }
                } else {
                    count_never_left(1);
                    debug!("Dropping frame to {} during reconnect backoff", peer);
                    continue;
                }
            }

        #[cfg(feature = "tls")]
        if conn.is_some()
            && let (Some(t), Some((judged_at, der))) = (tls.as_ref(), session.as_ref())
            && *judged_at != t.roots_generation()
        {
            let (now, trusted) = t.verify_member_cert_tagged(der);
            if trusted {
                session = Some((now, der.clone()));
            } else {
                t.note_session_closed(false, der);
                warn!("Dropping the session to {peer}: its certificate does not verify against this node's new roots");
                conn = None;
                connected.set(false);
                session = None;
            }
        }

        // Lazily establish (or re-establish) the connection. The connect and the TLS handshake are
        // bounded together by `timing.connect`, and shutdown or eviction interrupts them (row B):
        // a peer that accepts TCP and never answers the handshake used to park this task.
        let mut before_queue = std::collections::VecDeque::new();
        if conn.is_none() {
            // Read before the client config is loaded (inside `tls_connect`): `activate` stores the config before it
            // bumps the generation, so a handshake tagged with the current generation ran under the current roots.
            #[cfg(feature = "tls")]
            let judged_at = tls.as_ref().map_or(0, |t| t.roots_generation());
            let connect_started = crate::sim_seam::mono_now_ns();
            // Whether the TCP connect succeeded before the attempt failed: a lane refused in its handshake (a
            // per-source cap's accept-and-close) backs off long; a lane whose peer is down does not (F3).
            let tcp_up = std::sync::atomic::AtomicBool::new(false);
            // Whether the peer's process was gone: nothing listened on its port, or it cut the handshake off for the first time.
            let nobody = std::sync::atomic::AtomicBool::new(false);
            let cut = std::sync::atomic::AtomicBool::new(false);
            let queued_at_dial = rx.len();
            let was_cut = cut_before;
            // Asked when the dial has failed or been slow, not as it begins: the peer may have entered the forwarding set since, or left.
            let first_contact = |silent: bool| is_outside() || silent && lane.is_none() && timing.calls.as_ref().is_some_and(|c| c.is_silent_stranger(&peer));
            // Frames taken from the queue at a slow first contact that are no calls: they go before what is queued then. In `held`.
            let mut carry = std::collections::VecDeque::<Bytes>::new();
            let attempt = async {
                // `test-support` as for the map (see `TEST_CONNECT_PAUSE_MS`): inert unless a test fills it.
                #[cfg(any(test, feature = "test-frame-filter", feature = "test-support"))]
                {
                    let from = test_dial_key(&dropped_frames, &hook);
                    if let Some(c) = TEST_DIALS.pin().get(&from) {
                        c.fetch_add(1, Ordering::Relaxed);
                    }
                    let pause_from = TEST_CONNECT_PAUSE_FROM_MS.pin().get(&from).copied();
                    if let Some(ms) = pause_from { crate::sim_seam::sleep_ms("writer/test-connect-pause", ms).await; }
                    let pause = TEST_CONNECT_PAUSE_MS.pin().get(&hook).copied();
                    if let Some(ms) = pause { crate::sim_seam::sleep_ms("writer/test-connect-pause", ms).await; }
                }
                #[cfg(any(test, feature = "test-frame-filter", feature = "test-support"))]
                {
                    let hold = TEST_CONNECT_HOLD.pin().get(&hook).cloned();
                    if let Some(h) = hold { h.wait().await; }
                }
                let dial_to = peer.to_socket_addr();
                #[cfg(any(test, feature = "test-frame-filter", feature = "test-support"))]
                let dial_to = TEST_DIAL_TO.pin().get(&test_dial_key(&dropped_frames, &hook)).copied().unwrap_or(dial_to);
                #[cfg(all(test, target_os = "linux"))]
                let dialled = if TEST_DIAL_FROM_PEER_ADDR.pin().contains(&hook) {
                    async {
                        let sock = tokio::net::TcpSocket::new_v4()?;
                        sock.bind(peer.to_socket_addr())?;
                        sock.connect(peer.to_socket_addr()).await
                    }.await
                } else {
                    TcpStream::connect(dial_to).await
                };
                #[cfg(not(all(test, target_os = "linux")))]
                let dialled = TcpStream::connect(dial_to).await;
                let dialled = dialled.map_err(|e| {
                    nobody.store(answered_by_no_process(e.kind()), std::sync::atomic::Ordering::Relaxed);
                    format!("Connect to {peer} failed: {e}")
                })?;
                // #895: a dial to a closed port on this host can connect to itself (TCP simultaneous open with its own
                // ephemeral port). Kept, it would hold the port the peer must bind to come back. This node promises only
                // about its own socket: one whose two ends are one address is never the peer, so it is dropped before a
                // byte is written, counted, and the dial fails as a connect failure — the same backoff, and for a lane a
                // down peer, not a refusal (`tcp_up` stays false). Closed with a reset, so the port is free at once.
                let s = match crate::self_connect::check(dialled) {
                    Ok(s) => s,
                    Err(e) => {
                        if let Some(c) = timing.self_connects.as_ref() { c.fetch_add(1, Ordering::Relaxed); }
                        #[cfg(feature = "metrics")]
                        metrics::counter!("gossip_outbound_self_connects_total").increment(1);
                        nobody.store(true, Ordering::Relaxed);
                        return Err(format!("Connect to {peer} refused: {e}"));
                    }
                };
                tcp_up.store(true, Ordering::Relaxed);
                let _ = s.set_nodelay(true);
                #[cfg(unix)]
                {
                    use socket2::{SockRef, TcpKeepalive};
                    let ka = TcpKeepalive::new()
                        .with_time(Duration::from_secs(30))
                        .with_interval(Duration::from_secs(10));
                    let _ = SockRef::from(&s).set_tcp_keepalive(&ka);
                }
                // Optional TLS upgrade before buffering.
                tls_connect(s, &peer, &tls).await.map_err(|e| {
                    cut.store(cut_off(e.kind()), std::sync::atomic::Ordering::Relaxed);
                    nobody.store(cut_off(e.kind()) && !was_cut, std::sync::atomic::Ordering::Relaxed);
                    format!("TLS handshake to {peer} failed: {e}")
                })
            };
            // `None`: shutdown or eviction interrupted the connect, with the frame in hand never sent (row 7).
            // Past `FIRST_CONTACT` the calls waiting for a first contact go to the relays, and the shard, which reads this writer
            // as backing off from a peer that may be alive, floods those that come. One task does both, so none is also written.
            let mut attempt = std::pin::pin!(ttime::timeout(timing.connect, attempt));
            let mut waits = lane.is_none() && timing.calls.is_some();
            let outcome = loop {
                tokio::select! { biased;
                    _ = shutdown_rx.wait_for(|v| *v) => break None,
                    _ = peer_shutdown_rx.wait_for(|v| *v) => break None,
                    r = &mut attempt => break Some(r),
                    // Not through the clock seam: a wait that a `select!` drops leaves nothing in a recording (inventory §2.4).
                    _ = ttime::sleep(FIRST_CONTACT), if waits => {
                        // Asked again after as long: the peer may leave the forwarding set while the dial goes on.
                        waits = !first_contact(!tcp_up.load(Ordering::Relaxed));
                        if waits { continue; }
                        link.gone.store(false, Ordering::Release);
                        backing_off.store(true, Ordering::Release);
                        // An empty frame opens the connection in its place, as a lane's warm-up does.
                        if !data.is_empty() && to_relays!(data, held) { data = Bytes::new(); warm_up = true; }
                        for _ in 0..rx.len() {
                            let Some(f) = rx.try_recv_into(&mut held) else { break };
                            if !to_relays!(f, held) { carry.push_back(f); }
                        }
                    }
                }
            };
            let Some(outcome) = outcome else { break Stop::never_left(held, &data) };
            cut_before = cut.load(Ordering::Relaxed);
            match outcome {
                Ok(Ok(gs)) => {
                    // Identity-auth Phase 1b: harvest the peer's CA-validated Ed25519 key
                    // from its cert (outbound side, so it correlates to the NodeId we
                    // dialed) and record it as an authenticated anchor. Non-fatal — a
                    // missing key never affects connectivity.
                    #[cfg(feature = "tls")]
                    if let Some(ref t) = tls
                        && let Some(anchor_key) = gs.peer_ed25519_key()
                    {
                        t.record_anchor(&peer, anchor_key, judged_at);
                    }
                    #[cfg(feature = "tls")]
                    {
                        session = gs.peer_cert_der().map(|der| (judged_at, der));
                    }
                    // This node's certificate record goes first: the peer trusts this node's key by it alone, and refuses
                    // every signed frame, vote and call that comes before it. On a control lane too: a call can leave on one
                    // before any data connection is up.
                    #[cfg(feature = "tls")]
                    {
                        own_record = tls.as_ref().and_then(|t| t.own_record());
                    }
                    // 16 KB buffer coalesces a full burst of small gossip frames into
                    // one or two kernel write calls; explicit flush sends after drain.
                    conn = Some(BufWriter::with_capacity(16_384, crate::stall::StallGuard::new(gs)));
                    if let Some(c) = timing.calls.as_ref() { c.met(&peer); }
                    before_queue = carry;
                    connected.set(true);
                    connected_at = crate::sim_seam::mono_now_ns();
                    last_fail = None;
                    redial_gap = REDIAL_GAP_FIRST;
                    backing_off.store(false, Ordering::Release);
                    if let Some(l) = lane.as_ref() {
                        let ms = crate::sim_seam::mono_since(connect_started).as_millis() as u64;
                        l.stats.last_connect_ms.store(ms, Ordering::Relaxed);
                        #[cfg(feature = "metrics")]
                        metrics::histogram!("gossip_control_lane_connect_ms").record(ms as f64);
                    }
                }
                Ok(Err(e)) => {
                    if let Some(l) = lane.as_ref() {
                        // A lane refused in its handshake (a per-source cap closes the socket) backs off
                        // long, so it cannot keep taking the slot a data reconnect needs (M1); a peer that
                        // is down waits only the reconnect backoff (F3).
                        let refused = tcp_up.load(Ordering::Relaxed);
                        l.note_refused(&peer, refused, jittered(backoff));
                        warn!("Control lane: {e}; no lane to {peer} for the {} backoff", if refused { "refused" } else { "reconnect" });
                        break Stop::never_left(held, &data);
                    }
                    let gap = gap_after(tcp_up.load(Ordering::Relaxed), backoff, &mut redial_gap);
                    #[cfg(test)]
                    link.gap_ms.store(gap.as_millis() as u64, Ordering::SeqCst);
                    last_fail = Some((crate::sim_seam::mono_now_ns(), jittered(backoff), gap));
                    // Before `backing_off`, which is what the shard reads first.
                    if !nobody.load(Ordering::Relaxed) { gone_since = None; }
                    // No route to its host is silence too; a refusal is an answer, and so is a connection.
                    let first_contact = first_contact(!nobody.load(Ordering::Relaxed) && !tcp_up.load(Ordering::Relaxed));
                    link.gone.store(!first_contact && nobody.load(Ordering::Relaxed) && still_gone(&mut gone_since), Ordering::Release);
                    backing_off.store(true, Ordering::Release);
                    // #867's review: idle counts from here, so a connect slower than the idle timeout does not end the
                    // writer at once and take its backoff with it.
                    idle_deadline = idle_from_now();
                    // A frame queued while a dial was refused has had none itself, and the peer may listen by now: it gets the
                    // next one. After any other failure relays may have it, and the queue goes with the dial.
                    let behind = if nobody.load(Ordering::Relaxed) && !first_contact { queued_at_dial } else { usize::MAX };
                    drop_after_failed_dial!(data, held, carry, behind, first_contact, e);
                    continue;
                }
                Err(_) => {
                    if let Some(l) = lane.as_ref() {
                        // A timeout is a slow peer, never a per-source refusal (an immediate accept-and-close):
                        // the reconnect backoff, whether or not the TCP connect succeeded (#832's review, F3).
                        let refused = false;
                        l.note_refused(&peer, refused, jittered(backoff));
                        warn!("Control lane connect to {peer} timed out after {:?}; no lane for the {} backoff", timing.connect, if refused { "refused" } else { "reconnect" });
                        break Stop::never_left(held, &data);
                    }
                    let gap = gap_after(tcp_up.load(Ordering::Relaxed), backoff, &mut redial_gap);
                    #[cfg(test)]
                    link.gap_ms.store(gap.as_millis() as u64, Ordering::SeqCst);
                    last_fail = Some((crate::sim_seam::mono_now_ns(), jittered(backoff), gap));
                    // Before `backing_off`, which is what the shard reads first.
                    if !nobody.load(Ordering::Relaxed) { gone_since = None; }
                    let first_contact = first_contact(!tcp_up.load(Ordering::Relaxed));
                    link.gone.store(!first_contact && nobody.load(Ordering::Relaxed) && still_gone(&mut gone_since), Ordering::Release);
                    backing_off.store(true, Ordering::Release);
                    idle_deadline = idle_from_now(); // as above (#867's review)
                    drop_after_failed_dial!(data, held, carry, usize::MAX, first_contact, format_args!("Connect to {peer} timed out after {:?} (handshake_timeout_ms)", timing.connect));
                    continue;
                }
            }
        }

        // Connected. A warm-up writes the lane's first frame — a receiver closes an inbound connection whose first frame
        // has not begun within `handshake_timeout_ms` — as an empty `StateResponse`, which changes nothing at the
        // receiver but its anti-entropy round counter (#952).
        let data = if warm_up { crate::codec::wire_to_bytes(&WireMessage::StateResponse { entries: Vec::new() }) } else { data };

        // Write this frame and any others already queued, then flush once.
        //
        // `FrameTooLarge` is a *frame* problem, not a *connection* problem: `write_frame`
        // checks the size before touching the stream, so the connection is still clean —
        // drop that frame with a warn and keep going. Treating it as a write failure
        // (pre-2026-07-02 behaviour) tore down a healthy connection and dropped every
        // queued frame behind one oversized payload.
        // The batch's oversize frames, counted as dropped already: not counted again if the batch's write fails.
        let oversize = std::sync::atomic::AtomicUsize::new(0); // `Sync`: the write future is `Send`
        let frame_fits = |peer: &NodeId, res: Result<(), crate::error::GossipError>| -> Result<bool, bool> {
            match res {
                Ok(())                                                => Ok(true),
                Err(crate::error::GossipError::FrameTooLarge { size, limit }) => {
                    count_never_left(1);
                    oversize.fetch_add(1, Ordering::Relaxed);
                    warn!("Dropping oversized frame to {} ({} B > {} B limit); connection kept", peer, size, limit);
                    Ok(false)
                }
                Err(crate::error::GossipError::Io(e)) => Err(crate::stall::is_stall(&e)),
                Err(_) => Err(false),
            }
        };
        // The writes and the flush must make progress (row B; #602's review, finding 1): a peer that
        // accepts and never reads fills the socket buffers and used to park this task in a write
        // forever — with its channel, and every anti-entropy reply queued on it, behind it. The bound
        // is on progress (`peer_write_stall_timeout_ms` without a byte accepted), not on a
        // whole frame, so a large frame to a slow but healthy peer still crosses. Shutdown and eviction
        // interrupt the writes too; before, they were polled only between frames.
        let stall = timing.stall;
        // Relayed frames of the batch from before the last connection ended, taken and not written.
        let late = std::sync::atomic::AtomicUsize::new(0);
        // The batch's `Individual` frames, counted as each is put in the buffer.
        let individual = std::sync::atomic::AtomicUsize::new(0);
        let tally = |f: &[u8]| if individual_frame(f) { individual.fetch_add(1, Ordering::Relaxed); };
        let untally = |f: &[u8]| if individual_frame(f) {
            individual.fetch_sub(1, Ordering::Relaxed);
            note_individual(crate::bounds::IndividualDoor::Oversize, 1);
        };
        #[cfg(feature = "tls")]
        let first = own_record.take();
        // `Ok(())` written; `Err(stalled)` failed — `stalled` when the progress bound fired.
        let write = async {
            let c = conn.as_mut().expect("infallible: conn is Some while loop body runs; only set None after break");
            c.get_mut().arm(Some(stall));
            let mut wrote_any = false;
            #[cfg(feature = "tls")]
            if let Some(first) = &first {
                wrote_any |= frame_fits(&peer, write_frame(c, first).await)?;
            }
            tally(&data);
            let fits = frame_fits(&peer, write_frame(c, &data).await)?;
            if !fits { untally(&data); }
            wrote_any |= fits;
            while let Some(more) = before_queue.pop_front().or_else(|| rx.try_recv_into(&mut held)) {
                let before = from_before > 0;
                from_before = from_before.saturating_sub(1);
                if before && relayed_frame(&more, timing.own_ttl) {
                    late.fetch_add(1, Ordering::Relaxed);
                    continue;
                }
                tally(&more);
                let fits = frame_fits(&peer, write_frame(c, &more).await)?;
                if !fits { untally(&more); }
                wrote_any |= fits;
            }
            // The test pause sits after the queue is drained into the buffer and before the flush: the
            // frames are in this writer's hand and in no queue, which is what the shutdown flush cannot see.
            #[cfg(any(test, feature = "test-frame-filter"))]
            {
                let pause = TEST_WRITE_PAUSE_MS.pin().get(&hook).copied();
                if let Some(ms) = pause { crate::sim_seam::sleep_ms("writer/test-pause", ms).await; }
            }
            #[cfg(any(test, feature = "test-frame-filter", feature = "test-support"))]
            {
                let hold = TEST_WRITE_HOLD.pin().get(&hook).cloned();
                if let Some(h) = hold { h.wait().await; }
            }
            if wrote_any {
                c.flush().await.map_err(|e| crate::stall::is_stall(&e))?;
            }
            c.get_mut().arm(None);
            Ok::<(), bool>(())
        };
        // `None`: shutdown or eviction interrupted the batch's write (row 7).
        let written = tokio::select! { biased;
            _ = shutdown_rx.wait_for(|v| *v) => None,
            _ = peer_shutdown_rx.wait_for(|v| *v) => None,
            r = write => Some(r),
        };
        // The batch's frames whose fate a failed or interrupted write leaves unknown: all it took but the oversize.
        let late = late.load(Ordering::Relaxed);
        count_never_left(late);
        note_individual(crate::bounds::IndividualDoor::RelayLate, late);
        let unknown = held.len().saturating_sub(oversize.load(Ordering::Relaxed) + late);
        let individual = individual.load(Ordering::Relaxed);
        let Some(written) = written else {
            note_individual(crate::bounds::IndividualDoor::FateUnknown, individual);
            break Stop::fate_unknown(held, unknown)
        };

        if let Err(stalled) = written {
            if stalled {
                if let Some(ref n) = timing.stalls { n.fetch_add(1, Ordering::Relaxed); }
                #[cfg(feature = "metrics")]
                metrics::counter!("gossip_outbound_stalls_total").increment(1);
                warn!("Write to {} made no progress within {:?} (peer_write_stall_timeout_ms)", peer, stall.stall);
            }
            // §226's review, R2-M2: a data writer's `backing_off` is set before `connected` is cleared, so the shard
            // never reads this writer as neither (dialling: direct) between the two stores.
            // A connection that worked for longer than the backoff and then failed is most often a peer that restarted: the
            // next frame redials at once, and a dial that fails backs off. A stalled peer, or one that keeps closing
            // what it accepts, waits.
            let lived = Duration::from_nanos(crate::sim_seam::mono_now_ns().saturating_sub(connected_at));
            let backs_off = closes_quickly(lived) || stalled;
            if lane.is_none() && backs_off {
                if stalled || lived >= LIVED { gone_since = None; }
                link.gone.store(!stalled && !is_outside() && still_gone(&mut gone_since), Ordering::Release);
                backing_off.store(true, Ordering::Release);
            }
            conn = None;
            connected.set(false);
            #[cfg(feature = "tls")]
            {
                session = None;
            }
            if lane.is_some() {
                // The batch in hand was lost with the socket; a lane does not back off and retry, it
                // closes, and the next control frame (or a dispatch's warm-up, #952) opens a new one if the rules allow.
                warn!("Write to control lane {} failed; the lane closes", peer);
                break Stop::fate_unknown(held, unknown);
            }
            // Row 4 of #867's enumeration: the batch may have partly arrived — fate unknown, not dropped. What is
            // queued behind it is taken during the backoff and dropped there (row 2), or goes on a new connection.
            from_before = rx.len();
            count_fate_unknown(unknown);
            note_individual(crate::bounds::IndividualDoor::FateUnknown, individual);
            if backs_off {
                last_fail = Some((crate::sim_seam::mono_now_ns(), jittered(backoff), jittered(REDIAL_GAP_MOST)));
            }
            warn!("Write to {} failed; {} frame(s) of the batch may or may not have arrived (fate unknown), and {} queued \
                   frame(s) {}", peer, unknown, rx.len(),
                  if backs_off { "will be dropped during backoff" } else { "go on a new connection" });
        }
        // #867: idle counts from the end of the last write, not from the batch's first frame. A batch drains the queue
        // for as long as it is refilled, so against a slow peer it can outlast the idle timeout; with the deadline set
        // only at its first frame, the writer closed its connection the moment its queue was first empty.
        idle_deadline = idle_from_now();
        // Written (or dropped by a failed write): no longer in flight.
        held.release();
    };

    // #944, #945's review F1: the lane's ending is accounted for — by its own yield (counted above) or by whatever else
    // stopped it (idle, a failed connect or write, a closed queue, a stop signal). Claimed before the stop path, with no
    // await since the loop chose to stop, so a control frame's `may_open` that meets the lane while it stops does not
    // count a yield it never made. One `may_open` that claims the flag between the choice and this store did close the
    // lane beside an unconnected data writer, and counts that once. A data writer's flag is never read.
    yielded.store(true, Ordering::Release);
    // The task stops (rows 7–9 of #867's enumeration): evicted, shut down, idle, a lane's yield or failure. Close the
    // queue first, so a frame offered from now on is refused (`Closed`) and its sender respawns a writer or counts it,
    // rather than accepted here and lost; then take what it holds — `recv` returns `None` only once the queue is empty
    // and no sender holds a permit, so a frame sent in the instant of the close is taken too. The frames stay in the
    // outbound count until they are counted.
    #[cfg(test)]
    if stop.idle {
        let hold = TEST_IDLE_EXIT_HOLD.pin().get(&hook).cloned();
        if let Some(h) = hold { h.wait().await; }
    }
    #[cfg(any(test, feature = "test-support"))]
    if stop.yielded {
        let hold = TEST_YIELD_EXIT_HOLD.pin().get(&hook).cloned();
        if let Some(h) = hold { h.wait().await; }
    }
    #[cfg(test)]
    {
        let hold = TEST_STOP_HOLD.pin().get(&hook).cloned();
        if let Some(h) = hold { h.wait().await; }
    }
    rx.close();
    let mut queued = Vec::new();
    let mut individual = stop.individual;
    while let Some((frame, h)) = rx.recv().await {
        individual += usize::from(individual_frame(&frame));
        queued.push(h);
    }
    note_individual(crate::bounds::IndividualDoor::WriterStopped, individual);
    let never_left = stop.never_left + queued.len();
    count_never_left(never_left);
    if lane.is_none()
        && never_left > 0
        && let Some(c) = timing.dropped_on_evict.as_ref()
    {
        c.fetch_add(never_left as u64, Ordering::Relaxed);
        #[cfg(feature = "metrics")]
        metrics::counter!("gossip_frames_dropped_on_evict_total").increment(never_left as u64);
    }
    count_fate_unknown(stop.unknown);
    if never_left + stop.unknown > 0 {
        debug!("Writer to {peer} stops{}: {never_left} frame(s) dropped, {} of unknown fate",
               if stop.idle { " idle" } else { "" }, stop.unknown);
    }
    drop(queued);
    drop(stop);
}

/// What [`run_peer_writer`] holds as it stops: frames in hand that never left, frames of a batch whose write was
/// interrupted (fate unknown), and the guard that keeps them in the outbound count until they are counted.
#[derive(Default)]
struct Stop {
    /// The idle deadline fired.
    idle:       bool,
    /// A control lane yielded (its tick or its per-batch check). Read only by a test hold (#944).
    #[cfg_attr(not(any(test, feature = "test-support")), allow(dead_code))]
    yielded:    bool,
    never_left: usize,
    /// Of `never_left`, the `Individual` frames.
    individual: usize,
    unknown:    usize,
    _held:      Option<crate::outbound::Held>,
}

impl Stop {
    /// The frame(s) in hand, never written.
    fn never_left(held: crate::outbound::Held, frame: &[u8]) -> Self {
        Self { never_left: held.len(), individual: usize::from(!held.is_empty() && individual_frame(frame)), _held: Some(held), ..Self::default() }
    }

    /// A batch whose write was interrupted: `unknown` of its frames (the rest were oversize, counted already).
    fn fate_unknown(held: crate::outbound::Held, unknown: usize) -> Self {
        Self { unknown, _held: Some(held), ..Self::default() }
    }
}

/// Peer writer map entry. Keeps writer lifecycle co-located with peer state, bounding the
/// global task_handles vec to the small fixed set of system tasks (listener, shards, health).
///
/// `abort_handle` is `Clone` (unlike `JoinHandle`), satisfying papaya's `V: Clone` bound
/// for `compute()`. The task runs as a detached tokio task; it exits via `peer_shutdown`
/// or the global shutdown signal.
///
/// `abort_handle = None` is the *pending* sentinel: a caller has claimed the spawn slot
/// and installed the channel, but the writer task has not been spawned yet. Concurrent
/// callers that see `None` return the pre-installed `tx` directly — they share the same
/// channel and their frames will be drained once the task starts.
#[derive(Clone)]
pub struct WriterEntry {
    pub tx:            crate::outbound::WriterTx,
    pub peer_shutdown: Arc<watch::Sender<bool>>,
    /// `None` = spawn in progress (pending sentinel); `Some` = task running or finished.
    pub abort_handle:  Option<tokio::task::AbortHandle>,
    /// Cumulative frames to this peer that never left: dropped during the reconnect backoff, held through a failed
    /// connect, oversize, or queued when the writer stopped (#867). Subset of the global `dropped_frames` counter;
    /// useful for identifying slow peers.
    pub dropped:       Arc<AtomicU64>,
    /// Cumulative frames to this peer of a batch whose write failed or was interrupted: some may have arrived, so
    /// their fate is unknown (#867). Subset of the global `frames_fate_unknown`; never in `dropped`.
    pub fate_unknown:  Arc<AtomicU64>,
    /// Whether the task holds a connected socket now — set after its handshake, cleared when the socket
    /// is dropped and when the task ends. One flag for the entry's whole life (the pending sentinel and
    /// the live entry share it). Read by the control lane's rules (B1, M1): no lane opens to a peer whose
    /// data writer exists unconnected, and an open lane yields when it becomes so; and by
    /// `GossipAgent::connected_peers`, which lists a peer only while its data writer's flag is set (ER36, R11-09).
    pub connected:     Arc<AtomicBool>,
    /// Whether the task's last connect or write failed and it has not connected since (§226): in its reconnect
    /// backoff, where it drops what it takes, or redialling after one. Clear for a writer still on its first dial (the
    /// pending sentinel included) and for a connected one. Set and cleared only by the task, which a data writer alone
    /// does (a control lane ends at a failure instead). Read by the gossip shard: an `Individual` frame skips a direct
    /// route whose writer is backing off and floods. Shared, as `connected` is, by the pending sentinel and the live entry.
    /// A data writer with it set does not close on idle (§226's review, R2-S1): it runs until it connects (the flag
    /// clears and the idle timeout applies again), is evicted, its queue closes, or the node stops.
    pub backing_off:   Arc<AtomicBool>,
    /// A control lane's: whether its ending is accounted for (#944). Claimed once, by the first of: its task's yield
    /// (tick or per-batch check, counted in `yielded`); its task stopping for any other reason (idle, a failed connect or
    /// write, a closed queue, a stop signal — not counted); or a control frame's
    /// [`ControlLane::may_open`](crate::control_lane::ControlLane::may_open) evicting it beside an unconnected data
    /// writer (counted). So `yielded` counts lanes **closed beside an unconnected data writer**, each once — a lane
    /// `may_open` evicts as a just-claimed pending entry whose task never ran included. Shared by the pending sentinel,
    /// the live entry and the task, as `connected` is. A data writer's is set as it stops and never read.
    pub yielded:       Arc<AtomicBool>,
    /// What the task and its owner tell each other beside the flags above.
    pub link:          Arc<PeerLink>,
}

impl WriterEntry {
    /// Returns `true` if the writer task is alive or its spawn is still pending.
    pub fn is_live(&self) -> bool {
        self.abort_handle.as_ref().is_none_or(|h| !h.is_finished())
    }

    /// Whether a frame handed to this entry can still be taken: the task is live and its queue open. A writer that
    /// is stopping closes its queue first (#867), and the claim then installs a new one rather than hand out a queue
    /// that refuses every send — a sender's one retry after `Closed` would otherwise find the same closed queue.
    fn takes_frames(&self) -> bool {
        self.is_live() && !self.tx.is_closed()
    }
}

/// Returns the frame sender for `peer`'s writer task, spawning a new task on first use.
///
/// Uses a *claim-then-spawn* protocol to ensure exactly one task is spawned per peer:
///
/// 1. **Fast path** — if a live entry (or a pending spawn) exists, return its `tx`.
/// 2. **Claim** — atomically insert a pending sentinel (`abort_handle = None`) with a
///    pre-created channel. Concurrent callers that lose the CAS return the winner's `tx`.
/// 3. **Spawn** — the claim winner spawns the writer task outside `compute()` (so papaya
///    retry loops don't create duplicate tasks), then updates the entry with the real handle.
#[allow(clippy::too_many_arguments)]
pub fn get_or_spawn_writer(
    peer: &NodeId,
    writers: &papaya::HashMap<NodeId, WriterEntry>,
    chan_depth: usize,
    backoff: Duration,
    timing: &WriterTiming,
    shutdown_tx: &Arc<watch::Sender<bool>>,
    dropped_frames: &Arc<AtomicU64>,
    tls: Option<Arc<NodeTls>>,
    unsent: &crate::outbound::Unsent,
) -> Option<crate::outbound::WriterTx> {
    claim_or_spawn(peer, writers, chan_depth, backoff, timing, shutdown_tx, dropped_frames, tls, unsent, None)
}

/// [`get_or_spawn_writer`] for `peer`'s **control lane** (B1): in `lane`'s own map, at
/// [`CONTROL_LANE_DEPTH`](crate::control_lane::CONTROL_LANE_DEPTH), its drops counted in the lane's
/// `dropped`, and the lane gauge published instead of `gossip_peers_connected` (M3).
pub(crate) fn get_or_spawn_lane(
    peer: &NodeId,
    lane: &Arc<crate::control_lane::ControlLane>,
    backoff: Duration,
    timing: &WriterTiming,
    shutdown_tx: &Arc<watch::Sender<bool>>,
    tls: Option<Arc<NodeTls>>,
    unsent: &crate::outbound::Unsent,
) -> Option<crate::outbound::WriterTx> {
    claim_or_spawn(
        peer, lane.writers(), crate::control_lane::CONTROL_LANE_DEPTH, backoff, timing, shutdown_tx,
        &lane.stats.dropped, tls, unsent, Some(Arc::clone(lane)),
    )
}

/// The claim-then-spawn protocol behind [`get_or_spawn_writer`] and [`get_or_spawn_lane`].
#[allow(clippy::too_many_arguments)]
fn claim_or_spawn(
    peer: &NodeId,
    writers: &papaya::HashMap<NodeId, WriterEntry>,
    chan_depth: usize,
    backoff: Duration,
    timing: &WriterTiming,
    shutdown_tx: &Arc<watch::Sender<bool>>,
    dropped_frames: &Arc<AtomicU64>,
    tls: Option<Arc<NodeTls>>,
    unsent: &crate::outbound::Unsent,
    lane: Option<Arc<crate::control_lane::ControlLane>>,
) -> Option<crate::outbound::WriterTx> {
    // Guard: refuse to spawn during shutdown.
    if *shutdown_tx.borrow() {
        return None;
    }

    let guard = writers.pin();

    // Fast path: live writer or pending spawn already exists, its queue open.
    if let Some(entry) = guard.get(peer)
        && entry.takes_frames() {
            return Some(entry.tx.clone());
        }

    // Claim the spawn slot by installing a pending sentinel atomically.
    // Creating the channel here is O(1) (no OS resources); the task only runs if we win.
    let (tx, rx) = mpsc::channel(chan_depth);
    let (tx, rx) = (crate::outbound::WriterTx::new(tx, unsent.clone()), crate::outbound::CountedRx::new(rx, unsent.clone()));
    let (peer_shutdown_tx, peer_shutdown_rx) = watch::channel(false);
    let peer_shutdown = Arc::new(peer_shutdown_tx);
    let dropped = Arc::new(AtomicU64::new(0));
    let fate_unknown = Arc::new(AtomicU64::new(0));
    let connected = Arc::new(AtomicBool::new(false));
    let backing_off = Arc::new(AtomicBool::new(false));
    let yielded = Arc::new(AtomicBool::new(false));
    let link = Arc::new(PeerLink::default());
    let pending = WriterEntry {
        tx: tx.clone(),
        peer_shutdown: Arc::clone(&peer_shutdown),
        abort_handle: None,
        dropped: Arc::clone(&dropped),
        fate_unknown: Arc::clone(&fate_unknown),
        connected: Arc::clone(&connected),
        backing_off: Arc::clone(&backing_off),
        yielded: Arc::clone(&yielded),
        link: Arc::clone(&link),
    };

    let claim = guard.compute(peer.clone(), |existing| match existing {
        Some((_, e)) if e.takes_frames() => papaya::Operation::Abort(e.tx.clone()),
        _                                => papaya::Operation::Insert(pending.clone()),
    });

    if let papaya::Compute::Aborted(winner_tx) = claim {
        // Another caller already holds the slot (live writer or pending spawn). Use theirs.
        return Some(winner_tx);
    }

    // We won the claim. Spawn the task (outside compute so retries don't duplicate it).
    let join_handle = tokio::spawn(run_peer_writer(
        peer.clone(),
        rx,
        backoff,
        timing.clone(),
        shutdown_tx.subscribe(),
        peer_shutdown_rx,
        Arc::clone(dropped_frames),
        dropped,
        fate_unknown,
        tls,
        Arc::clone(&connected),
        backing_off,
        yielded,
        link,
        lane.clone(),
    ));
    let abort_handle = join_handle.abort_handle();
    drop(join_handle); // detach — task exits via peer_shutdown or global shutdown signal
    #[cfg(test)]
    {
        let hook = TEST_BEFORE_UPGRADE.pin().get(&hook_key(peer, lane.is_some())).cloned();
        if let Some(h) = hook { h(&tx); }
    }

    // Upgrade *my own* pending sentinel to a live entry — identified by the unique `peer_shutdown`
    // Arc this call created. Matching on `abort_handle.is_none()` alone (the old code) let a
    // concurrent evict + re-claim (a DIFFERENT caller's fresh pending, also handle == None) be
    // clobbered: the map then advertised a channel whose task was already told to die, while the
    // successor's task ran orphaned — a leaked task + a second connection to the peer (audit 2026-07-15).
    let upgraded = guard.compute(peer.clone(), |existing| match existing {
        Some((_, e)) if e.abort_handle.is_none() && Arc::ptr_eq(&e.peer_shutdown, &peer_shutdown) =>
            papaya::Operation::Insert(WriterEntry {
                tx: tx.clone(),
                peer_shutdown: Arc::clone(&peer_shutdown),
                abort_handle: Some(abort_handle.clone()),
                dropped: Arc::clone(&e.dropped),
                fate_unknown: Arc::clone(&e.fate_unknown),
                connected: Arc::clone(&e.connected),
                backing_off: Arc::clone(&e.backing_off),
                yielded: Arc::clone(&e.yielded),
                link: Arc::clone(&e.link),
            }),
        _ => papaya::Operation::Abort(()),
    });
    // The gauge selector (M3): a lane is never counted as a peer.
    if lane.is_some() {
        crate::control_lane::publish_lane_gauge(writers);
    } else {
        publish_connected_gauge(writers);
    }

    if matches!(upgraded, papaya::Compute::Inserted(..) | papaya::Compute::Updated { .. }) {
        Some(tx)
    } else {
        // My pending was evicted/replaced before I could upgrade — I no longer own the slot. Tell the task I
        // spawned to stop so it doesn't run orphaned, and hand back the live winner's sender. Told, not aborted
        // (#867's enumeration, row 8): concurrent callers may have queued frames on my pending channel, and an
        // aborted task drops them uncounted; told to stop, it counts them as it does on any eviction. Every wait in
        // its loop races `peer_shutdown`, so it stops at its next step.
        let _ = peer_shutdown.send(true);
        guard.get(peer).filter(|e| e.takes_frames()).map(|e| e.tx.clone())
    }
}

/// Removes `peer`'s writer from the map and signals its task to exit.
pub fn evict_peer_writer(writers: &papaya::HashMap<NodeId, WriterEntry>, peer: &NodeId) {
    // Remove-and-capture atomically, then signal *exactly the entry we removed*. The old
    // `get`-then-blind-`remove` had a TOCTOU: between reading the entry (to send its shutdown) and
    // the unconditional `remove`, a concurrent `get_or_spawn_writer` could re-claim the slot with a
    // fresh LIVE writer — which `remove` then deleted from the map *without signaling its task*,
    // orphaning it (leaked task + a second connection to the peer, unreachable by any later evict or
    // shutdown drain). Mirror of the get_or_spawn_writer upgrade-clobber guard (audit 2026-07-15
    // pass 2). Killing whatever writer is currently installed is the intended semantics — evict means
    // "stop writing to this peer" — the fix only ensures the removed task is always told to die.
    let guard = writers.pin();
    if let papaya::Compute::Removed(_, entry) = guard.compute(peer.clone(), |existing| match existing {
        Some(_) => papaya::Operation::Remove,
        None    => papaya::Operation::Abort(()),
    }) {
        let _ = entry.peer_shutdown.send(true);
    }
}

/// Removes `peer`'s writer from the map and lets its task **write what it has accepted** before it stops: for a peer this
/// node only stops forwarding to (the shuffle, the de-pin, a trimmed fan-out), whose queue may hold a request or a reply.
/// The task takes no further frame, so a later one opens a new writer. Told to stop outright after `within`, so a slow
/// peer holds one task and its queue for that long at most. A peer that is dead or removed is
/// [evicted](evict_peer_writer) instead.
pub fn retire_peer_writer(writers: &papaya::HashMap<NodeId, WriterEntry>, peer: &NodeId, within: Duration) {
    let guard = writers.pin();
    if let papaya::Compute::Removed(_, entry) = guard.compute(peer.clone(), |existing| match existing {
        Some(_) => papaya::Operation::Remove,
        None    => papaya::Operation::Abort(()),
    }) {
        entry.link.retired.notify_one();
        // Holds the entry's `peer_shutdown` until the task has ended: dropped, it reads as a stop.
        let stop = Arc::clone(&entry.peer_shutdown);
        let ms = u64::try_from(within.as_millis()).unwrap_or(u64::MAX);
        tokio::spawn(async move {
            tokio::select! {
                _ = stop.closed() => {}
                _ = crate::sim_seam::sleep_ms("writer/retire", ms) => { let _ = stop.send(true); }
            }
        });
    }
}

/// Reaps writer entries for peers whose task has already finished (idle-exit). Re-checks liveness
/// **inside** the map's `compute` guard, so a peer re-claimed with a fresh LIVE writer between the
/// caller's collection of `finished` and this removal is never blind-removed — a blind `remove`
/// would delete the live entry from the map without signaling its task, orphaning it (leaked task +
/// a second connection to the peer). Signals nothing: a finished task needs no shutdown. This is the
/// passive-reap counterpart to [`evict_peer_writer`]'s active eviction (audit 2026-07-15 pass 2).
pub fn reap_finished_writers(
    writers:  &papaya::HashMap<NodeId, WriterEntry>,
    finished: impl IntoIterator<Item = NodeId>,
) {
    reap_writers_only(writers, finished);
    publish_connected_gauge(writers);
}

/// [`reap_finished_writers`] without publishing a gauge — for a map that is not the data writers' (the
/// control lanes publish their own, [`crate::control_lane::ControlLane::reap`]).
pub(crate) fn reap_writers_only(
    writers:  &papaya::HashMap<NodeId, WriterEntry>,
    finished: impl IntoIterator<Item = NodeId>,
) {
    let guard = writers.pin();
    for peer in finished {
        guard.compute(peer, |existing| match existing {
            Some((_, e)) if !e.is_live() => papaya::Operation::Remove,
            _                            => papaya::Operation::Abort(()),
        });
    }
}

/// Zero-gaps Z9 (D9): `gossip_peers_connected` is the number of **live writers** in `writers` —
/// the transport's writers, not the view (`mycelium_emergent_peers_known` is the view) — published where the map
/// changes (a claim won, a reap) so it mirrors `SystemStats::cached_connections` without a poll. A live writer may
/// be dialling or in its reconnect backoff, not holding a socket (ER36, R11-09); `connected_peers` lists only the
/// ones that hold one.
pub fn publish_connected_gauge(writers: &papaya::HashMap<NodeId, WriterEntry>) {
    #[cfg(feature = "metrics")]
    {
        let live = writers.pin().iter().filter(|(_, e)| e.is_live()).count();
        metrics::gauge!("gossip_peers_connected").set(live as f64);
    }
    #[cfg(not(feature = "metrics"))]
    let _ = writers;
}

/// Serialises and enqueues a `StateRequest` into `peer`'s writer channel,
/// spawning the writer task if needed.
///
/// `bucket_hashes` is the sender's per-bucket Merkle digest of its live store
/// (`store::store_bucket_hashes`), used by the receiver to send only divergent-bucket
/// entries (Merkle anti-entropy). Pass `vec![]` for a full-dump request (the
/// "no digest" sentinel — e.g. when the local store is empty).
///
/// Returns whether the request was queued on the peer's writer. `true` is not an answer: the writer can still drop
/// the frame (reconnect backoff, a closed socket), and the responder can skip it (its cooldown, a reply in flight).
#[allow(clippy::too_many_arguments)]
pub fn request_state(
    peer: &NodeId,
    peer_writers: &papaya::HashMap<NodeId, WriterEntry>,
    writer_depth: usize,
    backoff: Duration,
    timing: &WriterTiming,
    shutdown_tx: &Arc<watch::Sender<bool>>,
    sender: &NodeId,
    hash_acc: &AtomicU64,
    dropped_frames: &Arc<AtomicU64>,
    bucket_hashes: Vec<u64>,
    tls: Option<Arc<NodeTls>>,
    unsent: &crate::outbound::Unsent,
) -> bool {
    let hash = store_hash_acc(hash_acc);
    let data: Bytes = crate::codec::wire_to_bytes(
        &WireMessage::StateRequest { sender: sender.clone(), store_hash: hash, bucket_hashes },
    );
    let Some(tx) = get_or_spawn_writer(peer, peer_writers, writer_depth, backoff, timing, shutdown_tx, dropped_frames, tls, unsent) else { return false; };
    if tx.try_send_counted(STATE_REQ_CHAN, data) != crate::sim_seam::ChanVerdict::Sent {
        warn!("StateRequest writer for {}: channel full or closed; state sync skipped", peer);
        return false;
    }
    true
}

/// Upgrades a plain `TcpStream` to a `GossipStream`, performing a TLS client
/// handshake when `tls` is `Some`. Returns the plain stream unchanged otherwise.
async fn tls_connect(
    stream: TcpStream,
    #[allow(unused_variables)] peer: &NodeId,
    tls: &Option<Arc<NodeTls>>,
) -> Result<GossipStream, std::io::Error> {
    #[cfg(feature = "tls")]
    if let Some(node_tls) = tls {
        use rustls::pki_types::ServerName;
        let ip = peer.to_socket_addr().ip();
        let server_name = ServerName::try_from(ip.to_string().as_str())
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidInput, e.to_string()))?
            .to_owned();
        let connector = tokio_rustls::TlsConnector::from(node_tls.client_config());
        let tls_stream = connector.connect(server_name, stream).await?;
        return Ok(GossipStream::TlsClient(tls_stream));
    }
    let _ = tls; // suppress unused warning when feature is disabled
    Ok(GossipStream::Plain(stream))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicU64;
    use tokio::sync::{mpsc, watch};

    fn id(p: u16) -> NodeId { NodeId::new("127.0.0.1", p).unwrap() }

    /// A port nothing listens on, so a connect to it is refused at once: one from **15700..15800, the band reserved for
    /// refusing ports** (testing.md § Ports). Nothing binds there — no allocator walks it (`alloc_port` is
    /// 16000..32000), no harness hard-codes a listener in it, and it is below every OS ephemeral floor, so neither a
    /// `bind(:0)` nor an outbound connection's source port can land on it and a dial to it cannot self-connect (#895).
    /// A port anything listens on, on any address, is skipped (`nothing_listens_on`), so a foreign listener there is
    /// never dialled; the root crate's `test_util::refusing_port` is the same rule. Two tests sharing a number is
    /// harmless: both only dial it.
    ///
    /// Not a listener bound to `:0` and dropped (#897): that number is in the ephemeral range, where another socket can
    /// be handed it and turn the "dead" peer live. Not a socket held bound and never listening either: macOS drops the
    /// SYN to it, so the connect times out instead of being refused.
    fn refusing_port() -> u16 {
        use std::sync::atomic::AtomicU32;
        const LO: u32 = 15_700;
        const SPAN: u32 = 100;
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let _ = NEXT.compare_exchange(0, std::process::id() % SPAN + 1, Ordering::Relaxed, Ordering::Relaxed);
        for _ in 0..SPAN {
            let p = (LO + NEXT.fetch_add(1, Ordering::Relaxed) % SPAN) as u16;
            if nothing_listens_on(p) {
                return p;
            }
        }
        panic!("every port in the refusing band 15700..15800 is taken");
    }

    /// Whether nothing listens on `p` on **any** address: a bind of `0.0.0.0` and then of `[::]`, each **without**
    /// `SO_REUSEADDR`, fails beside a listener on that wildcard or on any one address of its family (and, on a dual-stack
    /// host, beside a `[::]` listener for the IPv4 bind). A `std` bind of 127.0.0.1 sets `SO_REUSEADDR`, and on macOS
    /// it succeeds beside a `0.0.0.0` listener, which then accepts the "refused" connect (#914's review). Neither probe
    /// listens, so neither leaves a TIME_WAIT. A host with no IPv6 cannot hold a `[::]` listener: there only `AddrInUse`
    /// counts as held.
    fn nothing_listens_on(p: u16) -> bool {
        use socket2::{Domain, Socket, Type};
        let probe = |domain: Domain, addr: std::net::SocketAddr| {
            Socket::new(domain, Type::STREAM, None).and_then(|s| s.bind(&addr.into()))
        };
        if probe(Domain::IPV4, std::net::SocketAddr::from(([0, 0, 0, 0], p))).is_err() {
            return false;
        }
        !matches!(probe(Domain::IPV6, std::net::SocketAddr::from(([0u16; 8], p))),
            Err(e) if e.kind() == std::io::ErrorKind::AddrInUse)
    }

    /// **A wildcard listener holds a refusing-band port** (#914's review): a listener on `0.0.0.0` or `[::]` takes
    /// the connects to 127.0.0.1, so `refusing_port` must skip its port. A `std` bind of 127.0.0.1 sets
    /// `SO_REUSEADDR`, and on macOS that bind succeeds beside a wildcard listener. Mirrors the root crate's
    /// `test_util::tests::a_port_a_wildcard_listener_holds_is_not_refusing`.
    #[test]
    fn a_port_a_wildcard_listener_holds_is_not_refusing() {
        for wildcard in ["0.0.0.0", "::"] {
            // Held on a port the OS picks and kept for the whole check: never a refusing-band port, which another
            // test's `refusing_port` may have handed out and would then connect to (#914's review).
            let Ok(held) = std::net::TcpListener::bind((wildcard, 0)) else {
                assert_eq!(wildcard, "::", "no port could be held on 0.0.0.0");
                continue; // a host without IPv6
            };
            let p = held.local_addr().expect("the held listener's address").port();
            assert!(!nothing_listens_on(p), "port {p} is held on {wildcard}, and the probe called it free");
        }
    }

    /// A LIVE entry (pending sentinel: `abort_handle == None` ⇒ `is_live()`), returning a receiver on
    /// its `peer_shutdown` so a test can assert whether the entry's task was told to exit.
    fn live_entry() -> (WriterEntry, watch::Receiver<bool>) {
        let (tx, _rx) = mpsc::channel(1);
        let tx = crate::outbound::WriterTx::new(tx, Default::default());
        let (ps, ps_rx) = watch::channel(false);
        (WriterEntry { tx, peer_shutdown: Arc::new(ps), abort_handle: None, dropped: Arc::new(AtomicU64::new(0)), fate_unknown: Arc::default(), connected: Arc::default(), backing_off: Arc::default(), yielded: Arc::default(), link: Arc::default() }, ps_rx)
    }

    /// A NOT-live entry: the abort handle of a task that has already run to completion.
    async fn finished_entry() -> WriterEntry {
        let (tx, _rx) = mpsc::channel(1);
        let tx = crate::outbound::WriterTx::new(tx, Default::default());
        let (ps, _ps_rx) = watch::channel(false);
        let jh = tokio::spawn(async {});
        let ah = jh.abort_handle();
        jh.await.unwrap();
        assert!(ah.is_finished(), "precondition: task finished ⇒ entry not live");
        WriterEntry { tx, peer_shutdown: Arc::new(ps), abort_handle: Some(ah), dropped: Arc::new(AtomicU64::new(0)), fate_unknown: Arc::default(), connected: Arc::default(), backing_off: Arc::default(), yielded: Arc::default(), link: Arc::default() }
    }

    /// The reconnect backoff drops frames while it is running, and stops dropping once it expires.
    ///
    /// **This behaviour had no test in `mycelium-core` at all.** Breaking `sim_seam::mono_since` to
    /// return zero left all 180 core tests green and failed exactly one test in the outer crate, by
    /// a route with nothing to do with reconnecting. A conversion whose behaviour nothing checks is
    /// a conversion nobody can review — so the clock seam's first call site gets the test its
    /// absence made obvious.
    #[tokio::test]
    async fn the_reconnect_backoff_drops_frames_while_it_runs_and_stops_once_it_expires() {
        // A port nothing listens on, so `connect` is refused at once and the test is decided by the
        // backoff rather than by a network timeout.
        let port = refusing_port();

        let (tx, rx) = mpsc::channel::<Bytes>(8);
        let unsent = crate::outbound::Unsent::default();
        let (tx, rx) = (crate::outbound::WriterTx::new(tx, unsent.clone()), crate::outbound::CountedRx::new(rx, unsent.clone()));
        let (_sd, sd_rx)   = watch::channel(false);
        let (_psd, psd_rx) = watch::channel(false);
        let dropped      = Arc::new(AtomicU64::new(0));
        let peer_dropped = Arc::new(AtomicU64::new(0));

        // `jittered` returns `[backoff/2, backoff*3/2]`, so 200 ms means a wait somewhere in
        // 100..300 ms. Every assertion below sits well outside that band, so none of them depends
        // on which value the draw produced.
        // A released hold the connect passes through: its `reached` counts the connect attempts (#867).
        let attempts = WriteHold::new();
        attempts.release();
        TEST_CONNECT_HOLD.pin().insert(id(port).to_string(), Arc::clone(&attempts));
        let handle = tokio::spawn(run_peer_writer(
            id(port), rx, Duration::from_millis(200), WriterTiming::with_idle(Duration::ZERO),
            sd_rx, psd_rx, Arc::clone(&dropped), Arc::clone(&peer_dropped), Arc::default(), None, Arc::default(), Arc::default(), Arc::default(), Arc::default(), None,
        ));
        let tried = || attempts.reached.load(Ordering::SeqCst);

        /// Wait for a condition rather than for a duration — the two fixed waits below are the
        /// backoff itself, which is the thing under test.
        async fn until(mut f: impl FnMut() -> bool) -> bool {
            for _ in 0..200 {
                if f() { return true; }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            false
        }

        // Frame 1 provokes the failed connect that arms the backoff. #867's enumeration, row 3: the frame in hand
        // never left, so it is counted dropped — node-wide and for the peer.
        assert!(tx.send_counted(Bytes::from_static(b"one")).await);
        assert!(until(|| tried() == 1 && peer_dropped.load(Ordering::Relaxed) == 1).await,
                "ROW 3: a frame held through a refused connect must be counted dropped: attempts {}, dropped {}",
                tried(), peer_dropped.load(Ordering::Relaxed));

        // Frame 2 arrives inside the backoff: dropped, with no connect attempted.
        assert!(tx.send_counted(Bytes::from_static(b"two")).await);
        assert!(
            until(|| peer_dropped.load(Ordering::Relaxed) == 2).await,
            "a frame sent inside the reconnect backoff must be dropped"
        );
        assert_eq!(tried(), 1, "a frame inside the backoff attempts no connect");

        // Past the longest the jitter can make the backoff.
        tokio::time::sleep(Duration::from_millis(400)).await;
        assert!(tx.send_counted(Bytes::from_static(b"three")).await);
        assert!(until(|| tried() == 2).await, "once the backoff has elapsed the frame must provoke a fresh connect");
        assert!(until(|| peer_dropped.load(Ordering::Relaxed) == 3).await, "and its refusal drops it, counted");
        assert_eq!(dropped.load(Ordering::Relaxed), 3, "the node-wide count holds the peer's");
        // Every frame was dropped — a refused connect, the backoff, a refused connect — and each
        // released its place in the outbound count, so a shutdown has nothing to wait for.
        assert!(until(|| unsent.get() == 0).await, "frames dropped to a dead peer left {} counted", unsent.get());

        TEST_CONNECT_HOLD.pin().remove(&id(port).to_string());
        handle.abort();
    }

    #[tokio::test]
    async fn regression_evict_signals_exactly_the_entry_it_removes() {
        // evict must remove-and-signal atomically: the removed entry's task is always told to exit.
        // The old get-then-blind-`remove` could signal one entry and remove another (a re-claimed
        // successor), leaving the removed task orphaned (audit 2026-07-15 pass 2).
        let writers: papaya::HashMap<NodeId, WriterEntry> = papaya::HashMap::new();
        let (e, mut ps_rx) = live_entry();
        writers.pin().insert(id(1), e);
        evict_peer_writer(&writers, &id(1));
        assert!(writers.pin().get(&id(1)).is_none(), "entry must be removed");
        assert!(*ps_rx.borrow_and_update(), "the removed entry's task must be signaled to exit");
    }

    #[tokio::test]
    async fn regression_reap_keeps_reclaimed_live_writer() {
        // The GC collects finished peers, then reaps under a fresh guard. If the slot was re-claimed
        // with a LIVE writer in between, the reap must NOT remove it — a blind remove orphaned the
        // live task (audit 2026-07-15 pass 2).
        let writers: papaya::HashMap<NodeId, WriterEntry> = papaya::HashMap::new();
        // 1. A finished entry, "collected" into `finished`.
        writers.pin().insert(id(1), finished_entry().await);
        let finished = vec![id(1)];
        // 2. Peer re-claimed with a fresh LIVE writer before the reap runs.
        let (live, _ps_rx) = live_entry();
        writers.pin().insert(id(1), live);
        // 3. The real reap path.
        reap_finished_writers(&writers, finished);
        assert!(writers.pin().get(&id(1)).is_some(), "reap must not remove the re-claimed LIVE writer");
        assert!(writers.pin().get(&id(1)).unwrap().is_live());
    }

    #[tokio::test]
    async fn reap_removes_a_still_finished_writer() {
        // The common case still works: a peer that is still finished at reap time is removed.
        let writers: papaya::HashMap<NodeId, WriterEntry> = papaya::HashMap::new();
        writers.pin().insert(id(1), finished_entry().await);
        reap_finished_writers(&writers, vec![id(1)]);
        assert!(writers.pin().get(&id(1)).is_none(), "a still-finished writer must be reaped");
    }

    /// A listener that accepts every connection and never reads from it, so a writer's socket
    /// buffers fill and its next write blocks. Returns the peer id and the task holding the sockets.
    async fn never_reading_peer() -> (NodeId, tokio::task::JoinHandle<()>) {
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = l.local_addr().unwrap().port();
        let h = tokio::spawn(async move {
            let mut held = Vec::new();
            while let Ok((s, _)) = l.accept().await {
                held.push(s);
            }
        });
        (id(port), h)
    }

    /// Fill `tx` with ~32 MB, far past any socket buffer, so the writer is parked in a write.
    async fn flood(tx: &crate::outbound::WriterTx) {
        let frame = Bytes::from(vec![7u8; 512 * 1024]);
        for _ in 0..64 {
            if tx.try_send_counted("t", frame.clone()) != crate::sim_seam::ChanVerdict::Sent { break; }
        }
        // Let the writer connect and block in its write.
        tokio::time::sleep(Duration::from_millis(500)).await;
    }

    async fn finished_within(writers: &papaya::HashMap<NodeId, WriterEntry>, peer: &NodeId,
                             ah: tokio::task::AbortHandle, within: Duration) -> bool {
        let _ = (writers, peer);
        let deadline = tokio::time::Instant::now() + within;
        while tokio::time::Instant::now() < deadline {
            if ah.is_finished() { return true; }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        ah.is_finished()
    }

    /// Finding (23): shutdown and eviction were polled only between frames, so a writer blocked in
    /// a write to a peer that accepts and never reads never saw either. The write bound here is a
    /// minute, so what ends the writer is the eviction, not the timeout.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_peer_that_never_reads_does_not_block_eviction() {
        let (peer, _hold) = never_reading_peer().await;
        let writers: papaya::HashMap<NodeId, WriterEntry> = papaya::HashMap::new();
        let (sd, _sd_rx) = watch::channel(false);
        let sd = Arc::new(sd);
        let timing = WriterTiming { idle: Duration::ZERO, connect: Duration::from_secs(5), stall: crate::stall::StallBound { stall: Duration::from_secs(60), min_rate: 0 }, stalls: None, fate_unknown: None, dropped_on_evict: None, self_connects: None, individual_drops: None, own_ttl: 5, gone_at_most: Duration::from_secs(20), calls: None };
        let tx = get_or_spawn_writer(&peer, &writers, 4096, Duration::from_millis(100), &timing,
                                     &sd, &Arc::new(AtomicU64::new(0)), None, &Default::default()).unwrap();
        flood(&tx).await;
        let ah = writers.pin().get(&peer).unwrap().abort_handle.clone().unwrap();
        assert!(!ah.is_finished(), "precondition: the writer is running");
        evict_peer_writer(&writers, &peer);
        assert!(finished_within(&writers, &peer, ah, Duration::from_secs(3)).await,
                "an evicted writer blocked in a write to a peer that never reads must still exit");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_peer_that_never_reads_does_not_block_shutdown() {
        let (peer, _hold) = never_reading_peer().await;
        let writers: papaya::HashMap<NodeId, WriterEntry> = papaya::HashMap::new();
        let (sd, _sd_rx) = watch::channel(false);
        let sd = Arc::new(sd);
        let timing = WriterTiming { idle: Duration::ZERO, connect: Duration::from_secs(5), stall: crate::stall::StallBound { stall: Duration::from_secs(60), min_rate: 0 }, stalls: None, fate_unknown: None, dropped_on_evict: None, self_connects: None, individual_drops: None, own_ttl: 5, gone_at_most: Duration::from_secs(20), calls: None };
        let tx = get_or_spawn_writer(&peer, &writers, 4096, Duration::from_millis(100), &timing,
                                     &sd, &Arc::new(AtomicU64::new(0)), None, &Default::default()).unwrap();
        flood(&tx).await;
        let ah = writers.pin().get(&peer).unwrap().abort_handle.clone().unwrap();
        let _ = sd.send(true);
        assert!(finished_within(&writers, &peer, ah, Duration::from_secs(3)).await,
                "a writer blocked in a write to a peer that never reads must still see shutdown");
    }

    /// The write bound: a stalled write fails the connection, and what was queued behind it is
    /// dropped (and counted) instead of waiting on the peer forever — which is what releases an
    /// anti-entropy reply's slot.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_stalled_write_times_out_and_the_queue_drains() {
        let (peer, _hold) = never_reading_peer().await;
        let writers: papaya::HashMap<NodeId, WriterEntry> = papaya::HashMap::new();
        let (sd, _sd_rx) = watch::channel(false);
        let sd = Arc::new(sd);
        let stalls = Arc::new(AtomicU64::new(0));
        let timing = WriterTiming { idle: Duration::ZERO, connect: Duration::from_secs(5), stall: crate::stall::StallBound { stall: Duration::from_millis(300), min_rate: 0 }, stalls: Some(Arc::clone(&stalls)), fate_unknown: None, dropped_on_evict: None, self_connects: None, individual_drops: None, own_ttl: 5, gone_at_most: Duration::from_secs(20), calls: None };
        let tx = get_or_spawn_writer(&peer, &writers, 4096, Duration::from_secs(30), &timing,
                                     &sd, &Arc::new(AtomicU64::new(0)), None, &Default::default()).unwrap();
        flood(&tx).await;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        while tx.capacity() < tx.max_capacity() && tokio::time::Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert_eq!(tx.capacity(), tx.max_capacity(), "the queue behind a stalled write must drain");
        let dropped = writers.pin().get(&peer).unwrap().dropped.load(Ordering::Relaxed);
        assert!(dropped > 0, "the frames behind the stalled write are dropped and counted");
        assert!(stalls.load(Ordering::Relaxed) >= 1, "the expired progress bound is counted as an outbound stall");
        let _ = sd.send(true);
    }

    /// **#867: a writer busy for longer than its idle timeout is not idle when its batch ends.** The idle timeout counts
    /// from the writer's last write, not from the first frame of the batch it is writing. Before, the deadline was set
    /// when a batch's first frame was dequeued and not again until the next batch: a batch that outlasted
    /// `writer_idle_timeout_secs` — a long flood to a peer that applies slowly, the queue refilled behind every write —
    /// ended with the deadline already past, and the writer closed its connection the moment its queue was first empty,
    /// although it had written a moment before. On CI the gateway's data writer to its provider did that after a minute
    /// of flood (run 46659544068): the next request found no live writer and went through the shard, and the control
    /// lane, which opens only beside a connected data writer, had to reconnect. Here the batch is held past the idle
    /// timeout (the fixed wait is that timeout, the thing under test); once it is written, the writer must still be
    /// connected, and a frame sent then goes out on the same connection. Seen failing first: the writer had exited at
    /// once, and the next frame found its queue closed.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_writer_busy_past_its_idle_timeout_is_not_idle_when_its_batch_ends() {
        use tokio::io::AsyncReadExt;
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let peer = id(l.local_addr().unwrap().port());
        let (received, accepted) = (Arc::new(AtomicU64::new(0)), Arc::new(AtomicU64::new(0)));
        let (r, a) = (Arc::clone(&received), Arc::clone(&accepted));
        let _reader = tokio::spawn(async move {
            while let Ok((mut s, _)) = l.accept().await {
                a.fetch_add(1, Ordering::SeqCst);
                let r = Arc::clone(&r);
                tokio::spawn(async move {
                    let mut buf = vec![0u8; 4096];
                    while let Ok(n) = s.read(&mut buf).await {
                        if n == 0 { break; }
                        r.fetch_add(n as u64, Ordering::SeqCst);
                    }
                });
            }
        });
        async fn until(f: impl Fn() -> bool, within: Duration) -> bool {
            let deadline = tokio::time::Instant::now() + within;
            while tokio::time::Instant::now() < deadline {
                if f() { return true; }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            f()
        }
        let hold = WriteHold::new();
        TEST_WRITE_HOLD.pin().insert(peer.to_string(), Arc::clone(&hold));
        let idle = Duration::from_secs(2);
        let timing = WriterTiming { idle, connect: Duration::from_secs(5), stall: crate::stall::StallBound { stall: Duration::from_secs(60), min_rate: 0 }, stalls: None, fate_unknown: None, dropped_on_evict: None, self_connects: None, individual_drops: None, own_ttl: 5, gone_at_most: Duration::from_secs(20), calls: None };
        let writers: papaya::HashMap<NodeId, WriterEntry> = papaya::HashMap::new();
        let (sd, _sd_rx) = watch::channel(false);
        let sd = Arc::new(sd);
        let tx = get_or_spawn_writer(&peer, &writers, 16, Duration::from_secs(30), &timing,
                                     &sd, &Arc::new(AtomicU64::new(0)), None, &Default::default()).unwrap();
        let state = || writers.pin().get(&peer).map(|e| (e.is_live(), e.connected.load(Ordering::Acquire)));
        // A frame is 5 bytes of header and its payload.
        assert!(tx.send_counted(Bytes::from_static(b"one")).await);
        assert!(until(|| hold.reached.load(Ordering::SeqCst) == 1, Duration::from_secs(10)).await, "the writer reached its batch's write");
        assert_eq!(state(), Some((true, true)), "precondition: connected, writing its batch");
        // The batch outlasts the idle timeout.
        tokio::time::sleep(idle + idle / 2).await;
        hold.release();
        assert!(until(|| received.load(Ordering::SeqCst) == 8, Duration::from_secs(10)).await, "the batch reached the peer");
        // Well inside the idle timeout after that write, the writer is still connected.
        assert!(!until(|| state() != Some((true, true)), idle / 10).await,
                "a writer that wrote a moment ago closed as idle: (live, connected) {:?}", state());
        assert!(tx.send_counted(Bytes::from_static(b"two")).await, "the writer's queue is open");
        assert!(until(|| received.load(Ordering::SeqCst) == 16, Duration::from_secs(10)).await, "the next frame reached the peer");
        assert_eq!(accepted.load(Ordering::SeqCst), 1, "on the same connection");
        // Idle for real now: the writer still closes.
        assert!(until(|| state().is_some_and(|(live, _)| !live), idle * 5).await, "an idle writer closes");
        TEST_WRITE_HOLD.pin().remove(&peer.to_string());
        let _ = sd.send(true);
    }

    /// **#867's review: a connect that fails after longer than the idle timeout does not leave the writer idle.** A
    /// failed connect arms the reconnect backoff and goes back for the next frame; with the idle deadline still the one
    /// set when the frame was taken, a connect slower than `writer_idle_timeout_secs` (validation allows
    /// `handshake_timeout_ms` up to 600 s against a 30 s idle) came back with the deadline past, and the writer exited at
    /// once — taking its backoff with it, so the next writer reconnected without one. Here the connect is paused past
    /// its 1 s bound, against a 0.5 s idle; the writer must outlive the failure by the idle timeout. The bound is the
    /// thing under test: the deadline cannot fire early, so the writer's end is never before the connect bound plus the
    /// idle timeout from the frame's send. Seen failing first: the writer ended at the connect's timeout.
    ///
    /// §226's review, R2-S1: a data writer backing off no longer closes on idle at all, so the idle deadline that fires
    /// after the failure is now **held** (`IdleDecisions::held_backing_off`), and the writer still runs; eviction ends
    /// it. Seen failing first with the hold planted out: the writer closed at that deadline (`closes` 1, the handle
    /// finished).
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_connect_that_fails_past_the_idle_timeout_keeps_the_writer_for_its_backoff() {
        // Never dialled: the connect is paused past its bound. A port no other test keys a hook by.
        let peer = id(9);
        TEST_CONNECT_PAUSE_MS.pin().insert(peer.to_string(), 60_000);
        let decisions = Arc::new(IdleDecisions::default());
        TEST_IDLE_DECISIONS.pin().insert(peer.to_string(), Arc::clone(&decisions));
        let (tx, rx) = mpsc::channel::<Bytes>(8);
        let unsent = crate::outbound::Unsent::default();
        let (tx, rx) = (crate::outbound::WriterTx::new(tx, unsent.clone()), crate::outbound::CountedRx::new(rx, unsent.clone()));
        let (_sd, sd_rx) = watch::channel(false);
        let (psd, psd_rx) = watch::channel(false);
        let (idle, connect) = (Duration::from_millis(500), Duration::from_millis(1_000));
        let timing = WriterTiming { idle, connect, stall: crate::stall::StallBound { stall: Duration::from_secs(60), min_rate: 0 }, stalls: None, fate_unknown: None, dropped_on_evict: None, self_connects: None, individual_drops: None, own_ttl: 5, gone_at_most: Duration::from_secs(20), calls: None };
        let sent = std::time::Instant::now();
        let handle = tokio::spawn(run_peer_writer(
            peer.clone(), rx, Duration::from_secs(30), timing, sd_rx, psd_rx,
            Arc::new(AtomicU64::new(0)), Arc::new(AtomicU64::new(0)), Arc::default(), None, Arc::default(), Arc::default(), Arc::default(), Arc::default(), None,
        ));
        assert!(tx.send_counted(Bytes::from_static(b"one")).await);
        let idled = wait_until(|| decisions.held_backing_off.load(Ordering::SeqCst) + decisions.closes.load(Ordering::SeqCst) >= 1,
            Duration::from_secs(30)).await;
        let lived = sent.elapsed();
        let (held, closes, running) = (decisions.held_backing_off.load(Ordering::SeqCst), decisions.closes.load(Ordering::SeqCst), !handle.is_finished());
        // Eviction still ends a writer backing off.
        let _ = psd.send(true);
        let ended = tokio::time::timeout(Duration::from_secs(30), handle).await.is_ok();
        TEST_CONNECT_PAUSE_MS.pin().remove(&peer.to_string());
        TEST_IDLE_DECISIONS.pin().remove(&peer.to_string());
        assert!(idled, "the idle deadline never fired after the failed connect");
        assert!(lived >= connect + idle - Duration::from_millis(50),
                "the idle deadline fired {lived:?} after the frame: at its failed connect ({connect:?}), not the idle timeout after it");
        assert_eq!((held, closes, running), (1, 0, true), "(held, closed, still running): a writer backing off does not close on idle");
        assert!(ended, "eviction ends a writer backing off");
    }

    /// The adversarial review of #602, finding 1: the old `peer_write_timeout_ms` bounded each *whole* frame,
    /// so a 10 MB frame needed ≥ 2.8 Mbit/s and a large value to a slow but healthy peer was dropped
    /// on every attempt. A peer that keeps reading, however slowly, must receive the frame: ~5 s for
    /// the frame here, against a 5 s no-progress bound — loosened from 2 s after #602's re-review
    /// called it timing-sensitive: the receiver's 16 KiB window makes TCP's persist timer pause the
    /// sender for hundreds of ms at a time, and a loaded CI box stretches that.
    /// Seen failing first with the whole-frame bound at 300 ms: received 939 745 of 4 194 309 bytes.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_slow_reader_that_keeps_reading_receives_a_large_frame() {
        use tokio::io::AsyncReadExt;
        // A small receive buffer so the kernel cannot absorb the frame on the reader's behalf.
        let sock = tokio::net::TcpSocket::new_v4().unwrap();
        sock.set_recv_buffer_size(16 * 1024).unwrap();
        sock.bind("127.0.0.1:0".parse().unwrap()).unwrap();
        let l = sock.listen(16).unwrap();
        let peer = id(l.local_addr().unwrap().port());
        let received = Arc::new(AtomicU64::new(0));
        let r = Arc::clone(&received);
        let _reader = tokio::spawn(async move {
            let (mut s, _) = l.accept().await.unwrap();
            let mut buf = vec![0u8; 16 * 1024];
            loop {
                match s.read(&mut buf).await {
                    Ok(0) | Err(_) => break,
                    Ok(n) => { r.fetch_add(n as u64, Ordering::Relaxed); }
                }
                tokio::time::sleep(Duration::from_millis(20)).await; // ≈ 800 KB/s
            }
        });
        let writers: papaya::HashMap<NodeId, WriterEntry> = papaya::HashMap::new();
        let (sd, _sd_rx) = watch::channel(false);
        let sd = Arc::new(sd);
        let timing = WriterTiming { idle: Duration::ZERO, connect: Duration::from_secs(5), stall: crate::stall::StallBound { stall: Duration::from_secs(5), min_rate: 0 }, stalls: None, fate_unknown: None, dropped_on_evict: None, self_connects: None, individual_drops: None, own_ttl: 5, gone_at_most: Duration::from_secs(20), calls: None };
        let tx = get_or_spawn_writer(&peer, &writers, 16, Duration::from_secs(30), &timing,
                                     &sd, &Arc::new(AtomicU64::new(0)), None, &Default::default()).unwrap();
        let frame_len = 4 * 1024 * 1024;
        assert!(tx.send_counted(Bytes::from(vec![1u8; frame_len])).await);
        let want = (frame_len + 5) as u64;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
        while received.load(Ordering::Relaxed) < want && tokio::time::Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert_eq!(received.load(Ordering::Relaxed), want,
                   "a reader making steady progress must receive the whole frame");
        let _ = sd.send(true);
    }

    // ── #895: a dial that connects to itself ──

    /// #895: a dial to a down peer on this host that connected to itself (TCP simultaneous open with its own ephemeral
    /// port) is dropped before a byte is written and counted, so the peer can bind its own port again. The dial here
    /// binds its socket to the peer's address first — on Linux a certain self-connect; in production the kernel picks
    /// that source port by chance. Seen failing first with the guard removed: the writer kept the socket as a live
    /// connection, and the peer's bind of its port, with `SO_REUSEADDR` as the node's listener sets it, failed with
    /// `AddrInUse`.
    #[cfg(target_os = "linux")]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_dial_that_connects_to_itself_is_dropped_and_counted_and_the_peer_binds_its_port() {
        // A port nothing listens on, from the refusing band (#897): the peer is down.
        let port = refusing_port();
        let peer = id(port);
        TEST_DIAL_FROM_PEER_ADDR.pin().insert(peer.to_string());
        let (tx, rx, _unsent) = queue(8);
        let (sd, sd_rx) = watch::channel(false);
        let (_psd, psd_rx) = watch::channel(false);
        let self_connects = Arc::new(AtomicU64::new(0));
        let timing = WriterTiming {
            idle: Duration::ZERO, connect: Duration::from_secs(5),
            stall: crate::stall::StallBound { stall: Duration::from_secs(60), min_rate: 0 },
            stalls: None, fate_unknown: None, dropped_on_evict: None, self_connects: Some(Arc::clone(&self_connects)),
            individual_drops: None, own_ttl: 5, gone_at_most: Duration::from_secs(20), calls: None,
        };
        let connected = Arc::new(AtomicBool::new(false));
        let dropped = Arc::new(AtomicU64::new(0));
        // A 60 s backoff: one dial in the test's life.
        let handle = tokio::spawn(run_peer_writer(
            peer.clone(), rx, Duration::from_secs(60), timing, sd_rx, psd_rx,
            Arc::clone(&dropped), Arc::new(AtomicU64::new(0)), Arc::default(), None, Arc::clone(&connected), Arc::default(), Arc::default(), Arc::default(), None,
        ));
        assert!(tx.send_counted(Bytes::from_static(b"one")).await);
        // Structural: the dial is over once it has either connected or been refused.
        assert!(wait_until(|| connected.load(Ordering::SeqCst) || self_connects.load(Ordering::SeqCst) > 0, Duration::from_secs(30)).await,
                "the writer's dial never finished");
        // The peer comes back on its own port, as `agent/tasks.rs::new_listener` binds it.
        let sock = tokio::net::TcpSocket::new_v4().unwrap();
        sock.set_reuseaddr(true).unwrap();
        let bound = sock.bind(peer.to_socket_addr());
        TEST_DIAL_FROM_PEER_ADDR.pin().remove(&peer.to_string());
        let _ = sd.send(true);
        tokio::time::timeout(Duration::from_secs(30), handle).await.expect("the writer stops at shutdown").unwrap();
        assert!(bound.is_ok(), "the peer could not bind its own port: {bound:?} — the writer kept a self-connected socket");
        assert!(!connected.load(Ordering::SeqCst), "a self-connected socket was taken as a connection to the peer");
        assert_eq!(self_connects.load(Ordering::SeqCst), 1, "the refused self-connect is counted once");
        assert_eq!(dropped.load(Ordering::SeqCst), 1, "the frame held through the failed dial never left, and is counted");
    }

    /// #895: the node's transport counters carry the self-connect count to every data writer.
    #[test]
    fn counting_bounds_counts_self_connects_on_the_node() {
        let bounds = crate::bounds::TransportBounds::default();
        let t = WriterTiming::with_idle(Duration::ZERO).counting_bounds(&bounds);
        assert!(Arc::ptr_eq(t.self_connects.as_ref().unwrap(), &bounds.outbound_self_connects_refused));
    }

    // ── #867's enumeration: every frame a writer accepted and did not write is counted, by what is known of it ──

    /// Wait for `f` for at most `within`, polling: a bound on the wait, not a duration the test depends on.
    async fn wait_until(f: impl Fn() -> bool, within: Duration) -> bool {
        let deadline = tokio::time::Instant::now() + within;
        while tokio::time::Instant::now() < deadline {
            if f() { return true; }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        f()
    }

    /// A writer queue counted into a fresh outbound count.
    fn queue(depth: usize) -> (crate::outbound::WriterTx, crate::outbound::CountedRx<Bytes>, crate::outbound::Unsent) {
        let (tx, rx) = mpsc::channel::<Bytes>(depth);
        let unsent = crate::outbound::Unsent::default();
        (crate::outbound::WriterTx::new(tx, unsent.clone()), crate::outbound::CountedRx::new(rx, unsent.clone()), unsent)
    }

    /// What a writer counts into: the node's `dropped_frames`, `frames_fate_unknown` and `frames_dropped_on_evict`,
    /// and its entry's `dropped` and `fate_unknown`.
    #[derive(Default)]
    struct Counts {
        dropped:      Arc<AtomicU64>,
        fate:         Arc<AtomicU64>,
        evict:        Arc<AtomicU64>,
        peer_dropped: Arc<AtomicU64>,
        peer_fate:    Arc<AtomicU64>,
    }

    impl Counts {
        fn timing(&self, idle: Duration, connect: Duration, stall: Duration) -> WriterTiming {
            WriterTiming {
                idle, connect, stall: crate::stall::StallBound { stall, min_rate: 0 }, stalls: None,
                fate_unknown: Some(Arc::clone(&self.fate)), dropped_on_evict: Some(Arc::clone(&self.evict)),
                self_connects: None,
                individual_drops: None, own_ttl: 5, gone_at_most: Duration::from_secs(20), calls: None,
            }
        }

        /// `(dropped_frames, frames_fate_unknown, frames_dropped_on_evict, entry dropped, entry fate_unknown)`.
        fn read(&self) -> (u64, u64, u64, u64, u64) {
            let r = |a: &AtomicU64| a.load(Ordering::SeqCst);
            (r(&self.dropped), r(&self.fate), r(&self.evict), r(&self.peer_dropped), r(&self.peer_fate))
        }

        /// A data writer to `peer` counting into these, with its shutdown and eviction senders.
        fn spawn(&self, peer: NodeId, rx: crate::outbound::CountedRx<Bytes>, timing: WriterTiming)
            -> (tokio::task::JoinHandle<()>, watch::Sender<bool>, watch::Sender<bool>) {
            let (sd, sd_rx) = watch::channel(false);
            let (psd, psd_rx) = watch::channel(false);
            let h = tokio::spawn(run_peer_writer(
                peer, rx, Duration::from_secs(30), timing, sd_rx, psd_rx, Arc::clone(&self.dropped),
                Arc::clone(&self.peer_dropped), Arc::clone(&self.peer_fate), None, Arc::default(), Arc::default(), Arc::default(), Arc::default(), None,
            ));
            (h, sd, psd)
        }
    }

    /// A listener that accepts and reads everything, counting the bytes.
    async fn reading_peer() -> (NodeId, Arc<AtomicU64>) {
        use tokio::io::AsyncReadExt;
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let peer = id(l.local_addr().unwrap().port());
        let received = Arc::new(AtomicU64::new(0));
        let r = Arc::clone(&received);
        tokio::spawn(async move {
            while let Ok((mut s, _)) = l.accept().await {
                let r = Arc::clone(&r);
                tokio::spawn(async move {
                    let mut buf = vec![0u8; 4096];
                    while let Ok(n) = s.read(&mut buf).await {
                        if n == 0 { break; }
                        r.fetch_add(n as u64, Ordering::SeqCst);
                    }
                });
            }
        });
        (peer, received)
    }

    /// **#867's review (nit): a connect refused after longer than the idle timeout does not leave the writer idle**
    /// — the `Ok(Err)` arm; [`a_connect_that_fails_past_the_idle_timeout_keeps_the_writer_for_its_backoff`] is the
    /// timeout arm. The connect is paused past the 0.5 s idle timeout and then refused (nothing listens on the port);
    /// the writer must outlive the refusal by the idle timeout. The fixed wait is the pause, the thing under test.
    /// Seen failing first with the `Ok(Err)` arm's `idle_deadline = idle_from_now()` removed: the writer ended at the
    /// refusal, 1.0 s after the frame. Since §226's review (R2-S1) the deadline after the refusal is held, not a close,
    /// and the node's shutdown ends the writer. Seen failing first with the hold planted out: `closes` 1.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_connect_refused_past_the_idle_timeout_keeps_the_writer_for_its_backoff() {
        let port = refusing_port();
        let peer = id(port);
        let pause = Duration::from_millis(1_000);
        TEST_CONNECT_PAUSE_MS.pin().insert(peer.to_string(), pause.as_millis() as u64);
        let decisions = Arc::new(IdleDecisions::default());
        TEST_IDLE_DECISIONS.pin().insert(peer.to_string(), Arc::clone(&decisions));
        let (tx, rx, _unsent) = queue(8);
        let c = Counts::default();
        let idle = Duration::from_millis(500);
        let sent = std::time::Instant::now();
        let (handle, sd, _psd) = c.spawn(peer.clone(), rx, c.timing(idle, Duration::from_secs(5), Duration::from_secs(60)));
        assert!(tx.send_counted(Bytes::from_static(b"one")).await);
        let idled = wait_until(|| decisions.held_backing_off.load(Ordering::SeqCst) + decisions.closes.load(Ordering::SeqCst) >= 1,
            Duration::from_secs(30)).await;
        let lived = sent.elapsed();
        let (held, closes, running) = (decisions.held_backing_off.load(Ordering::SeqCst), decisions.closes.load(Ordering::SeqCst), !handle.is_finished());
        // The node's shutdown still ends a writer backing off.
        let _ = sd.send(true);
        let ended = tokio::time::timeout(Duration::from_secs(30), handle).await.is_ok();
        TEST_CONNECT_PAUSE_MS.pin().remove(&peer.to_string());
        TEST_IDLE_DECISIONS.pin().remove(&peer.to_string());
        assert!(idled, "the idle deadline never fired after the refusal");
        assert!(lived >= pause + idle - Duration::from_millis(50),
                "the idle deadline fired {lived:?} after the frame: at its refused connect ({pause:?}), not the idle timeout after it");
        assert_eq!((held, closes, running), (1, 0, true), "(held, closed, still running): a writer backing off does not close on idle");
        assert!(ended, "shutdown ends a writer backing off");
        assert_eq!(c.read(), (1, 0, 0, 1, 0), "the refused connect's frame is counted dropped once (row 3)");
    }

    /// **#867's enumeration, row 3: a connect that times out drops the frame in hand, counted.** The frame never left,
    /// so it is in `dropped_frames` and the entry's `dropped`, as a frame taken during the backoff is (row 2) — not of
    /// unknown fate, and not an eviction. The connect is paused past its 0.3 s bound, the bound under test. Seen
    /// failing first with the count removed: `(0, 0, 0, 0, 0)`.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_connect_that_times_out_counts_its_frame_dropped() {
        // Never dialled: the connect is paused past its bound. A port no other test keys a hook by.
        let peer = id(10);
        TEST_CONNECT_PAUSE_MS.pin().insert(peer.to_string(), 60_000);
        let (tx, rx, unsent) = queue(8);
        let c = Counts::default();
        let (handle, _sd, _psd) = c.spawn(peer.clone(), rx, c.timing(Duration::ZERO, Duration::from_millis(300), Duration::from_secs(60)));
        assert!(tx.send_counted(Bytes::from_static(b"one")).await);
        let counted = wait_until(|| c.read().0 == 1, Duration::from_secs(10)).await;
        TEST_CONNECT_PAUSE_MS.pin().remove(&peer.to_string());
        assert!(counted, "ROW 3: the frame held through a connect that timed out was not counted: {:?}", c.read());
        assert_eq!(c.read(), (1, 0, 0, 1, 0), "dropped, node-wide and for the peer; not fate-unknown, not an eviction");
        assert!(wait_until(|| unsent.get() == 0, Duration::from_secs(5)).await, "and released from the outbound count");
        handle.abort();
    }

    /// **#867's enumeration, row 4: a failed write's batch is of unknown fate, not dropped.** Some of a batch may have
    /// reached the peer before the write failed, so it is counted in `frames_fate_unknown` (node and entry) and never
    /// in `dropped_frames`; what was queued behind it is taken during the backoff and dropped there (row 2). Here the
    /// peer never reads: 64 frames of 512 KiB are queued while the connect is held, so the first batch takes every one
    /// still queued as it writes, and the write stalls (the 0.3 s progress bound, the bound under test). Every frame is
    /// in exactly one of the two counts. Seen failing first with the count removed: `frames_fate_unknown` 0.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_failed_write_counts_its_batch_as_fate_unknown_not_dropped() {
        let (peer, _hold) = never_reading_peer().await;
        let connect = WriteHold::new();
        TEST_CONNECT_HOLD.pin().insert(peer.to_string(), Arc::clone(&connect));
        let c = Counts::default();
        let stalls = Arc::new(AtomicU64::new(0));
        let mut timing = c.timing(Duration::ZERO, Duration::from_secs(5), Duration::from_millis(300));
        timing.stalls = Some(Arc::clone(&stalls));
        let n = 64u64;
        let (tx, rx, unsent) = queue(n as usize);
        let (_handle, sd, _psd) = c.spawn(peer.clone(), rx, timing);
        let frame = Bytes::from(vec![7u8; 512 * 1024]);
        for _ in 0..n {
            assert_eq!(tx.try_send_counted("t", frame.clone()), crate::sim_seam::ChanVerdict::Sent);
        }
        assert!(wait_until(|| connect.reached.load(Ordering::SeqCst) == 1, Duration::from_secs(10)).await, "the writer reached its connect");
        connect.release();
        let all = wait_until(|| { let (d, f, ..) = c.read(); d + f == n }, Duration::from_secs(20)).await;
        TEST_CONNECT_HOLD.pin().remove(&peer.to_string());
        let (dropped, fate, evict, peer_dropped, peer_fate) = c.read();
        assert!(all && fate >= 1, "ROW 4: a stalled write's batch was not counted fate-unknown: dropped {dropped}, fate-unknown {fate} of {n}");
        assert_eq!(stalls.load(Ordering::SeqCst), 1, "one write stalled");
        assert_eq!((peer_dropped, peer_fate), (dropped, fate), "the entry's counts are the node's");
        assert_eq!(evict, 0, "no eviction");
        assert!(wait_until(|| unsent.get() == 0, Duration::from_secs(5)).await, "every frame left the outbound count");
        let _ = sd.send(true);
    }

    /// **#867's enumeration, row 7: an evicted writer counts the frame in hand and its queue as dropped.** None of them
    /// left — the connect never finished — so all five are in `dropped_frames`, the entry's `dropped` and
    /// `frames_dropped_on_evict`. Before, the eviction released them from the outbound count and counted nothing.
    /// Seen failing first with the exit's count removed: `(0, 0, 0, 0, 0)`.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn an_evicted_writer_counts_the_frame_in_hand_and_its_queue_as_dropped() {
        let peer = id(12); // never dialled: the connect is held
        let connect = WriteHold::new();
        TEST_CONNECT_HOLD.pin().insert(peer.to_string(), Arc::clone(&connect));
        let c = Counts::default();
        let writers: papaya::HashMap<NodeId, WriterEntry> = papaya::HashMap::new();
        let sd = Arc::new(watch::channel(false).0);
        let unsent = crate::outbound::Unsent::default();
        let tx = get_or_spawn_writer(&peer, &writers, 16, Duration::from_secs(30),
            &c.timing(Duration::ZERO, Duration::from_secs(5), Duration::from_secs(60)), &sd, &c.dropped, None, &unsent).unwrap();
        let (entry_dropped, entry_fate, ah) = {
            let g = writers.pin();
            let e = g.get(&peer).unwrap();
            (Arc::clone(&e.dropped), Arc::clone(&e.fate_unknown), e.abort_handle.clone().unwrap())
        };
        assert!(tx.send_counted(Bytes::from_static(b"in hand")).await);
        assert!(wait_until(|| connect.reached.load(Ordering::SeqCst) == 1, Duration::from_secs(10)).await, "the writer holds a frame in its connect");
        for _ in 0..4 {
            assert_eq!(tx.try_send_counted("t", Bytes::from_static(b"queued")), crate::sim_seam::ChanVerdict::Sent);
        }
        evict_peer_writer(&writers, &peer);
        assert!(wait_until(|| ah.is_finished(), Duration::from_secs(5)).await, "the evicted writer stops");
        TEST_CONNECT_HOLD.pin().remove(&peer.to_string());
        let (dropped, fate, evict, ..) = c.read();
        assert_eq!((dropped, fate, evict), (5, 0, 5), "ROW 7: an eviction's frames (dropped, fate-unknown, on evict)");
        assert_eq!((entry_dropped.load(Ordering::SeqCst), entry_fate.load(Ordering::SeqCst)), (5, 0), "and the entry's");
        assert_eq!(unsent.get(), 0, "released once counted");
        assert_eq!(tx.try_send_counted("t", Bytes::from_static(b"late")), crate::sim_seam::ChanVerdict::Closed,
                   "a frame offered after the stop is refused, not accepted and lost");
    }

    /// **#867's enumeration, row 7: a shutdown in the middle of a write counts the batch as of unknown fate and the
    /// queue behind it as dropped.** The batch (three frames) is held in its write with a reading peer; two more frames
    /// queue behind it; the node shuts down. The batch may have reached the peer — fate unknown — while the queue never
    /// left. Seen failing first with the exit's count removed: `(0, 0, 0, 0, 0)`.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_shutdown_mid_write_counts_the_batch_fate_unknown_and_the_queue_dropped() {
        let (peer, _received) = reading_peer().await;
        let (connect, write) = (WriteHold::new(), WriteHold::new());
        TEST_CONNECT_HOLD.pin().insert(peer.to_string(), Arc::clone(&connect));
        TEST_WRITE_HOLD.pin().insert(peer.to_string(), Arc::clone(&write));
        let c = Counts::default();
        let (tx, rx, unsent) = queue(16);
        let (handle, sd, _psd) = c.spawn(peer.clone(), rx, c.timing(Duration::ZERO, Duration::from_secs(5), Duration::from_secs(60)));
        // Three frames: one in the connect, two queued behind it, so the batch takes all three.
        for _ in 0..3 {
            assert_eq!(tx.try_send_counted("t", Bytes::from_static(b"batch")), crate::sim_seam::ChanVerdict::Sent);
        }
        assert!(wait_until(|| connect.reached.load(Ordering::SeqCst) == 1, Duration::from_secs(10)).await, "held in its connect");
        connect.release();
        assert!(wait_until(|| write.reached.load(Ordering::SeqCst) == 1, Duration::from_secs(10)).await, "held in its batch's write");
        for _ in 0..2 {
            assert_eq!(tx.try_send_counted("t", Bytes::from_static(b"queued")), crate::sim_seam::ChanVerdict::Sent);
        }
        let _ = sd.send(true);
        tokio::time::timeout(Duration::from_secs(10), handle).await.expect("the writer stops at the shutdown").unwrap();
        TEST_CONNECT_HOLD.pin().remove(&peer.to_string());
        TEST_WRITE_HOLD.pin().remove(&peer.to_string());
        assert_eq!(c.read(), (2, 3, 2, 2, 3),
                   "ROW 7: (dropped, fate-unknown, on evict, entry dropped, entry fate-unknown) after a shutdown mid-write");
        assert_eq!(unsent.get(), 0, "released once counted");
    }

    /// **#867's enumeration, row 7, for a control lane: what it does not write is counted once, in its own
    /// `dropped`.** A lane shares the writer's loop; its frames are duplicates whose shared copy went by the shared
    /// path, so they are never in the data path's counters. Evicted with a frame in its connect and two queued, the
    /// lane's `dropped` is 3 — not 0 (uncounted, as before) and not 6 (counted twice) — and the node's counters are
    /// untouched. Seen failing first with the exit's count removed: the lane's `dropped` was 0.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn an_evicted_lane_counts_its_frames_once_in_its_own_dropped() {
        let peer = id(13); // never dialled: the connect is held
        let key = hook_key(&peer, true);
        let connect = WriteHold::new();
        TEST_CONNECT_HOLD.pin().insert(key.clone(), Arc::clone(&connect));
        let lane = Arc::new(crate::control_lane::ControlLane::new(true, Arc::new(papaya::HashMap::new())));
        let c = Counts::default();
        let sd = Arc::new(watch::channel(false).0);
        let unsent = crate::outbound::Unsent::default();
        let tx = get_or_spawn_lane(&peer, &lane, Duration::from_secs(30),
            &c.timing(Duration::ZERO, Duration::from_secs(5), Duration::from_secs(60)), &sd, None, &unsent).unwrap();
        let ah = lane.writers().pin().get(&peer).unwrap().abort_handle.clone().unwrap();
        assert!(tx.send_counted(Bytes::from_static(b"in hand")).await);
        assert!(wait_until(|| connect.reached.load(Ordering::SeqCst) == 1, Duration::from_secs(10)).await, "the lane holds a frame in its connect");
        for _ in 0..2 {
            assert_eq!(tx.try_send_counted("t", Bytes::from_static(b"queued")), crate::sim_seam::ChanVerdict::Sent);
        }
        lane.evict(&peer);
        assert!(wait_until(|| ah.is_finished(), Duration::from_secs(5)).await, "the evicted lane stops");
        TEST_CONNECT_HOLD.pin().remove(&key);
        assert_eq!(lane.stats.dropped.load(Ordering::SeqCst), 3, "ROW 7 (lane): counted once in the lane's `dropped`");
        assert_eq!(c.read(), (0, 0, 0, 0, 0), "and in none of the data path's counters");
        assert_eq!(unsent.get(), 0);
    }

    /// **#867's enumeration, row 8: a writer that loses its spawn race counts the frames queued on its channel.** A
    /// claim's pending entry is evicted between the spawn and the upgrade (the test hook stands in for SWIM or a
    /// de-pin evicting it in that window), after concurrent callers queued three frames on the pending channel. The
    /// claimer used to abort the task it spawned, which dropped them uncounted; told to stop, the task counts them as
    /// any eviction does. A current-thread runtime, so the task cannot run before the claim returns. Seen failing first
    /// with the abort restored: `(0, 0, 0, 0, 0)`.
    #[tokio::test]
    async fn a_writer_that_loses_its_spawn_race_counts_the_frames_queued_on_its_channel() {
        let peer = id(14);
        let writers: Arc<papaya::HashMap<NodeId, WriterEntry>> = Arc::new(papaya::HashMap::new());
        let (w, p) = (Arc::clone(&writers), peer.clone());
        TEST_BEFORE_UPGRADE.pin().insert(peer.to_string(), Arc::new(move |tx: &crate::outbound::WriterTx| {
            evict_peer_writer(&w, &p);
            for _ in 0..3 {
                assert_eq!(tx.try_send_counted("t", Bytes::from_static(b"queued")), crate::sim_seam::ChanVerdict::Sent);
            }
        }));
        let c = Counts::default();
        let sd = Arc::new(watch::channel(false).0);
        let unsent = crate::outbound::Unsent::default();
        let got = get_or_spawn_writer(&peer, &writers, 16, Duration::from_secs(30),
            &c.timing(Duration::ZERO, Duration::from_secs(5), Duration::from_secs(60)), &sd, &c.dropped, None, &unsent);
        TEST_BEFORE_UPGRADE.pin().remove(&peer.to_string());
        assert!(got.is_none(), "the claim was evicted: there is no writer to hand out");
        assert!(wait_until(|| unsent.get() == 0, Duration::from_secs(5)).await, "the frames left the outbound count");
        let (dropped, fate, evict, ..) = c.read();
        assert_eq!((dropped, fate, evict), (3, 0, 3), "ROW 8: the lost spawn's frames (dropped, fate-unknown, on evict)");
    }

    /// **#945's review, F1: a lane that stops idle is not counted as a yield.** The lane's idle deadline fires and it is
    /// held on its stop path, its entry still live. The peer's data writer then exists without a socket, and a control
    /// frame's `may_open` meets the stopping lane and evicts it. The lane never yielded, so `yielded` stays 0. Seen
    /// failing first on #945's first head, where only a yield claimed the flag: `yielded` = 1.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_lane_that_stops_idle_is_not_counted_as_a_yield() {
        let peer = id(16); // never dialled: no frame is sent
        let key = hook_key(&peer, true);
        let hold = WriteHold::new();
        TEST_STOP_HOLD.pin().insert(key.clone(), Arc::clone(&hold));
        let data: Arc<papaya::HashMap<NodeId, WriterEntry>> = Arc::new(papaya::HashMap::new());
        let lane = Arc::new(crate::control_lane::ControlLane::new(true, Arc::clone(&data)));
        let c = Counts::default();
        let sd = Arc::new(watch::channel(false).0);
        let unsent = crate::outbound::Unsent::default();
        // A 30 s backoff makes the yield tick 1 s; the idle bound is 0.2 s and no data writer exists, so the lane stops idle.
        let _tx = get_or_spawn_lane(&peer, &lane, Duration::from_secs(30),
            &c.timing(Duration::from_millis(200), Duration::from_secs(5), Duration::from_secs(60)), &sd, None, &unsent).unwrap();
        assert!(wait_until(|| hold.reached.load(Ordering::SeqCst) == 1, Duration::from_secs(10)).await, "the lane idled out");
        assert!(lane.writers().pin().get(&peer).is_some_and(|e| e.is_live()), "the stopping lane is still live in the map");
        let (e, _ps) = live_entry(); // a data writer without a socket
        data.pin().insert(peer.clone(), e);
        assert_eq!(lane.may_open(&peer), Err(crate::control_lane::LaneVerdict::DataUnconnected));
        hold.release();
        TEST_STOP_HOLD.pin().remove(&key);
        assert!(lane.writers().pin().get(&peer).is_none(), "the control frame evicted the stopping lane");
        assert_eq!(lane.stats.yielded.load(Ordering::SeqCst), 0, "COUNTED: an idle stop was counted as a yield");
    }

    /// **#945's review, F1: a lane whose write fails is not counted as a yield** — the likely real case: the peer drops,
    /// the lane's write fails, the data writer goes into its backoff, and a cancel arrives while the lane stops. The
    /// lane connects to a listener that resets each connection; frames are offered until a write fails and the lane is
    /// held on its stop path (`Stop::fate_unknown`). A control frame's `may_open` then meets it beside an unconnected
    /// data writer. Seen failing first on #945's first head: `yielded` = 1.
    ///
    /// The listener resets the connection only once the lane holds it connected. Reset at accept, the reset could
    /// reach the lane's socket before its connect was polled to completion, and the connect itself then failed
    /// (`ECONNRESET`, counted in `connect_failed`), which is not the case under test: 16 runs in 200 under load
    /// (2026-12-15), against 0 in 200 with the reset held, the two interleaved. No deterministic fail-first: the writer
    /// has no hold between the kernel's handshake and the connect's poll to plant the late poll in.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_lane_whose_write_failed_is_not_counted_as_a_yield() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let peer = id(listener.local_addr().unwrap().port());
        let (reset_now, reset_rx) = watch::channel(false);
        let resetter = tokio::spawn(async move {
            while let Ok((s, _)) = listener.accept().await {
                let _ = reset_rx.clone().wait_for(|v| *v).await;
                #[allow(deprecated)]
                let _ = s.set_linger(Some(Duration::ZERO)); // closed with a reset
                drop(s);
            }
        });
        let key = hook_key(&peer, true);
        let hold = WriteHold::new();
        TEST_STOP_HOLD.pin().insert(key.clone(), Arc::clone(&hold));
        let data: Arc<papaya::HashMap<NodeId, WriterEntry>> = Arc::new(papaya::HashMap::new());
        let lane = Arc::new(crate::control_lane::ControlLane::new(true, Arc::clone(&data)));
        let c = Counts::default();
        let sd = Arc::new(watch::channel(false).0);
        let unsent = crate::outbound::Unsent::default();
        let tx = get_or_spawn_lane(&peer, &lane, Duration::from_secs(30),
            &c.timing(Duration::ZERO, Duration::from_secs(5), Duration::from_secs(60)), &sd, None, &unsent).unwrap();
        // The first frame opens the lane; the reset waits until the lane holds the socket connected.
        assert_eq!(tx.try_send_counted("t", Bytes::from_static(b"frame")), crate::sim_seam::ChanVerdict::Sent);
        let connected = lane.writers().pin().get(&peer).map(|e| Arc::clone(&e.connected)).expect("the lane's entry");
        assert!(wait_until(|| connected.load(Ordering::Acquire), Duration::from_secs(10)).await, "the lane connected");
        reset_now.send_replace(true);
        // Offer frames until one's write fails: the first may land in the socket buffer before the reset arrives.
        let mut stopped = false;
        for _ in 0..50 {
            let _ = tx.try_send_counted("t", Bytes::from_static(b"frame"));
            if wait_until(|| hold.reached.load(Ordering::SeqCst) == 1, Duration::from_millis(200)).await {
                stopped = true;
                break;
            }
        }
        assert!(stopped, "the lane's write failed and it stopped");
        assert_eq!(lane.stats.connect_failed.load(Ordering::SeqCst), 0, "precondition: it connected, so the write failed");
        assert!(lane.writers().pin().get(&peer).is_some_and(|e| e.is_live()), "the stopping lane is still live in the map");
        let (e, _ps) = live_entry(); // the data writer, in its backoff without a socket
        data.pin().insert(peer.clone(), e);
        assert_eq!(lane.may_open(&peer), Err(crate::control_lane::LaneVerdict::DataUnconnected));
        hold.release();
        TEST_STOP_HOLD.pin().remove(&key);
        resetter.abort();
        assert_eq!(lane.stats.yielded.load(Ordering::SeqCst), 0, "COUNTED: a failed write was counted as a yield");
    }

    /// **#867's enumeration, row 9: a frame accepted as the writer idles out is counted.** The idle deadline fires and
    /// the writer is held before it closes its queue (the test hook); a frame sent then is accepted (`Sent`) by a
    /// writer that has already chosen to stop. Before, its queue was dropped with the frame in it, uncounted. The queue
    /// is closed before it is counted, so a frame offered after is refused. Not drained to the peer: a drain after the
    /// close would either leave the stopping writer in the map, so a sender's one retry after `Closed` finds the same
    /// closed queue, or let a new writer open beside it, so the drained frames could arrive after frames sent later.
    /// The idle bound (0.2 s) is the bound under test. Seen failing first with the exit's count removed: `(0, 0, 0, 0, 0)`.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_frame_accepted_as_the_writer_idles_out_is_counted_dropped() {
        let peer = id(15); // never dialled: no frame reaches a connect
        let hold = WriteHold::new();
        TEST_IDLE_EXIT_HOLD.pin().insert(peer.to_string(), Arc::clone(&hold));
        let (tx, rx, unsent) = queue(8);
        let c = Counts::default();
        let (handle, _sd, _psd) = c.spawn(peer.clone(), rx, c.timing(Duration::from_millis(200), Duration::from_secs(5), Duration::from_secs(60)));
        assert!(wait_until(|| hold.reached.load(Ordering::SeqCst) == 1, Duration::from_secs(10)).await, "the writer idled out");
        assert_eq!(tx.try_send_counted("t", Bytes::from_static(b"raced")), crate::sim_seam::ChanVerdict::Sent,
                   "precondition: the stopping writer's queue still accepts");
        hold.release();
        tokio::time::timeout(Duration::from_secs(10), handle).await.expect("the writer stops").unwrap();
        TEST_IDLE_EXIT_HOLD.pin().remove(&peer.to_string());
        assert_eq!(c.read(), (1, 0, 1, 1, 0), "ROW 9: the accepted frame is counted dropped, on the eviction door");
        assert_eq!(unsent.get(), 0);
        assert_eq!(tx.try_send_counted("t", Bytes::from_static(b"late")), crate::sim_seam::ChanVerdict::Closed);
    }

    /// **#867: a stopping writer whose queue is closed is replaced, not handed out.** A writer closes its queue as it
    /// stops and counts what is in it; until its task ends the entry is still live. A sender that found the queue
    /// closed retries once through the claim, which handed it the same closed queue, and the frame was lost uncounted
    /// at the sender (the shard's "closed immediately"). The claim now installs a new writer. Seen failing first
    /// without the check: the claim returned the closed queue.
    #[tokio::test]
    async fn a_stopping_writer_whose_queue_is_closed_is_replaced_not_handed_out() {
        let peer = id(16);
        let writers: papaya::HashMap<NodeId, WriterEntry> = papaya::HashMap::new();
        let (tx, rx) = mpsc::channel(4);
        drop(rx);
        let running = tokio::spawn(std::future::pending::<()>());
        writers.pin().insert(peer.clone(), WriterEntry {
            tx: crate::outbound::WriterTx::new(tx, Default::default()), peer_shutdown: Arc::new(watch::channel(false).0),
            abort_handle: Some(running.abort_handle()), dropped: Arc::default(), fate_unknown: Arc::default(), connected: Arc::default(), backing_off: Arc::default(), yielded: Arc::default(),
            link: Arc::default(),
        });
        assert!(writers.pin().get(&peer).unwrap().is_live(), "precondition: its task still runs");
        let sd = Arc::new(watch::channel(false).0);
        let got = get_or_spawn_writer(&peer, &writers, 4, Duration::from_secs(30), &WriterTiming::with_idle(Duration::ZERO),
            &sd, &Arc::default(), None, &Default::default()).unwrap();
        assert!(!got.is_closed(), "a sender's retry was handed the stopping writer's closed queue");
        running.abort();
        let _ = sd.send(true);
    }

    /// **#875's review, M1: a connected writer told to stop with frames queued does not write them, and counts them on
    /// the eviction door.** The biased `select!` takes a queued frame before it sees `peer_shutdown`; the writer then
    /// began a batch whose write the write `select!` abandoned at once, so a frame that never left was counted of
    /// unknown fate and the eviction door was short by one. A current-thread runtime and no await between the sends and
    /// the eviction, so the writer is parked in its first `select!` with both frames queued. Seen failing first without
    /// the check after the first `select!`: `(1, 1, 1, 1, 1)`.
    #[tokio::test]
    async fn an_evicted_connected_writer_counts_its_queue_on_the_eviction_door_not_as_fate_unknown() {
        let (peer, received) = reading_peer().await;
        let (tx, rx, unsent) = queue(8);
        let c = Counts::default();
        let (handle, _sd, psd) = c.spawn(peer.clone(), rx, c.timing(Duration::ZERO, Duration::from_secs(5), Duration::from_secs(60)));
        assert!(tx.send_counted(Bytes::from_static(b"first")).await);
        assert!(wait_until(|| received.load(Ordering::SeqCst) > 0, Duration::from_secs(10)).await, "the writer connected and wrote");
        for _ in 0..2 {
            assert_eq!(tx.try_send_counted("t", Bytes::from_static(b"queued")), crate::sim_seam::ChanVerdict::Sent);
        }
        let _ = psd.send(true);
        tokio::time::timeout(Duration::from_secs(10), handle).await.expect("the evicted writer stops").unwrap();
        assert_eq!(c.read(), (2, 0, 2, 2, 0), "M1: (dropped, fate-unknown, on evict, entry dropped, entry fate-unknown)");
        assert_eq!(unsent.get(), 0);
    }

    /// **#875's review, M2: a writer in its reconnect backoff told to stop with frames queued counts them on the
    /// eviction door.** It used to take each queued frame through the backoff drop: counted in `dropped_frames`, but
    /// `frames_dropped_on_evict` read 0. The connect is refused (nothing listens), which arms a 30 s backoff. Seen
    /// failing first without the check after the first `select!`: on evict 0.
    #[tokio::test]
    async fn an_evicted_writer_in_its_backoff_counts_its_queue_on_the_eviction_door() {
        let port = refusing_port();
        let (tx, rx, unsent) = queue(8);
        let c = Counts::default();
        let (handle, _sd, psd) = c.spawn(id(port), rx, c.timing(Duration::ZERO, Duration::from_secs(5), Duration::from_secs(60)));
        assert!(tx.send_counted(Bytes::from_static(b"first")).await);
        assert!(wait_until(|| c.read().0 == 1, Duration::from_secs(10)).await, "the refused connect dropped the first frame");
        for _ in 0..2 {
            assert_eq!(tx.try_send_counted("t", Bytes::from_static(b"queued")), crate::sim_seam::ChanVerdict::Sent);
        }
        let _ = psd.send(true);
        tokio::time::timeout(Duration::from_secs(10), handle).await.expect("the evicted writer stops").unwrap();
        assert_eq!(c.read(), (3, 0, 2, 3, 0), "M2: the two queued at the eviction are on the eviction door");
        assert_eq!(unsent.get(), 0);
    }

    /// A listener on a port of its own, and the peer it stands for.
    async fn listening() -> (tokio::net::TcpListener, NodeId) {
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let peer = id(l.local_addr().unwrap().port());
        (l, peer)
    }

    /// The next frame `s` delivers, or `None` once it has ended.
    // `None` also when none comes in time: the caller's assertion then names what is missing, where a wait without end would hang the suite.
    // Longer than `within`, so that a test that waits for the end by it still sees a hang.
    async fn next_frame(s: &mut tokio::net::TcpStream) -> Option<Bytes> {
        let mut buf = bytes::BytesMut::new();
        tokio::time::timeout(Duration::from_secs(30), crate::framing::read_frame(s, &mut buf)).await.ok()?.ok().map(|_| buf.freeze())
    }

    async fn within<T>(what: &str, f: impl Future<Output = T>) -> T {
        tokio::time::timeout(Duration::from_secs(20), f).await.unwrap_or_else(|_| panic!("{what}"))
    }

    async fn reaches(what: &str, mut f: impl FnMut() -> bool) {
        within(what, async { while !f() { tokio::time::sleep(Duration::from_millis(2)).await; } }).await;
    }

    /// An encoded `Individual` signal, told apart by `n`.
    fn individual_signal(n: u64) -> Bytes {
        crate::codec::wire_to_bytes(&WireMessage::Signal {
            ttl: 3, nonce: n, sender: id(1), scope: crate::signal::SignalScope::Individual(id(2)),
            kind: Arc::from("t"), payload: Bytes::from_static(b"p"), hlc_seq: None,
        })
    }

    /// [`individual_signal`] as another node's, relayed: one hop fewer than this node's own.
    fn relayed_signal(n: u64) -> Bytes {
        let mut f = individual_signal(n).to_vec();
        f[4] = 2;
        Bytes::from(f)
    }

    /// Lets a close reach the other end's kernel while no task here runs: this thread is the test's whole runtime, so the
    /// writer has had no turn since the close. A close still on its way cannot be seen by anyone, on loopback either.
    fn let_the_close_arrive() {
        std::thread::sleep(Duration::from_millis(100));
    }

    /// Counts for a data writer with every node-wide counter, and its timing.
    fn counted(idle: Duration) -> (Arc<crate::bounds::TransportBounds>, WriterTiming) {
        let b = Arc::new(crate::bounds::TransportBounds::default());
        let t = WriterTiming { idle, connect: Duration::from_secs(5), own_ttl: 3, ..WriterTiming::with_idle(idle) }.counting_bounds(&b);
        (b, t)
    }

    struct Writer {
        writers: papaya::HashMap<NodeId, WriterEntry>,
        sd:      Arc<watch::Sender<bool>>,
        dropped: Arc<AtomicU64>,
        unsent:  crate::outbound::Unsent,
        tx:      crate::outbound::WriterTx,
    }

    fn writer(peer: &NodeId, backoff: Duration, t: &WriterTiming) -> Writer {
        let (writers, sd, dropped) = (papaya::HashMap::new(), Arc::new(watch::channel(false).0), Arc::new(AtomicU64::new(0)));
        let unsent = crate::outbound::Unsent::default();
        let tx = get_or_spawn_writer(peer, &writers, 16, backoff, t, &sd, &dropped, None, &unsent).unwrap();
        Writer { writers, sd, dropped, unsent, tx }
    }

    /// **#746: a frame in hand when the peer has gone is written on a new connection, and nothing already written is
    /// sent again.** The peer takes one frame and closes; the next frame must arrive on the connection after, alone. The
    /// close is counted; no frame is, since the peer read this one.
    #[tokio::test]
    async fn a_frame_for_a_peer_that_went_away_goes_on_a_new_connection() {
        let (l, peer) = listening().await;
        let (b, t) = counted(Duration::ZERO);
        let w = writer(&peer, Duration::from_secs(60), &t);
        let (first, second) = (individual_signal(1), individual_signal(2));
        assert_eq!(w.tx.try_send_counted("t", first.clone()), crate::sim_seam::ChanVerdict::Sent);
        let (mut s, _) = within("the first dial", l.accept()).await.unwrap();
        assert_eq!(next_frame(&mut s).await, Some(first));
        reaches("the first frame is written", || w.unsent.get() == 0).await;
        drop(s);
        let_the_close_arrive();
        assert_eq!(w.tx.try_send_counted("t", second.clone()), crate::sim_seam::ChanVerdict::Sent);
        let (mut s, _) = within("LOST: the frame went into the closed connection", l.accept()).await.unwrap();
        assert_eq!(next_frame(&mut s).await, Some(second), "the frame in hand, and not the one already written");
        assert_eq!(w.dropped.load(Ordering::SeqCst), 0);
        assert_eq!(b.individual_drops.closed_by_peer(), 1);
        assert!(crate::bounds::IndividualDoor::ALL.iter().all(|d| b.individual_drops.at(*d) == 0), "nothing was dropped here");
        let _ = w.sd.send(true);
    }

    /// **A writer learns that its peer has gone without a frame to write** (#746): its connection stops reading as one, which
    /// is what the control lane and a request's choice of path go by.
    #[tokio::test]
    async fn a_waiting_writer_learns_that_its_peer_has_gone() {
        let (l, peer) = listening().await;
        let (_b, t) = counted(Duration::ZERO);
        let w = writer(&peer, Duration::from_secs(60), &t);
        let _ = w.tx.try_send_counted("t", individual_signal(1));
        let (s, _) = within("the first dial", l.accept()).await.unwrap();
        let connected = || w.writers.pin().get(&peer).is_some_and(|e| e.connected.load(Ordering::SeqCst));
        reaches("the writer connects", connected).await;
        drop(s);
        reaches("STALE: the writer still reads as connected", || !connected()).await;
        let _ = w.sd.send(true);
    }

    /// **An `Individual` frame lost in a batch, or too large to send, is counted by name**, beside the counters for every
    /// frame: a write interrupted by an eviction, and a frame over the limit.
    #[tokio::test]
    async fn an_individual_frame_lost_in_a_batch_or_too_large_is_counted_by_name() {
        use crate::bounds::IndividualDoor::{FateUnknown, Oversize};
        let (l, peer) = listening().await;
        let hold = WriteHold::new();
        TEST_WRITE_HOLD.pin().insert(peer.to_string(), Arc::clone(&hold));
        let (b, t) = counted(Duration::ZERO);
        let w = writer(&peer, Duration::from_secs(60), &t);
        let _ = w.tx.try_send_counted("t", individual_signal(1));
        let _ = w.tx.try_send_counted("t", crate::codec::wire_to_bytes(&WireMessage::Signal {
            ttl: 3, nonce: 2, sender: id(1), scope: crate::signal::SignalScope::Individual(id(2)), kind: Arc::from("t"),
            payload: Bytes::from(vec![0; crate::framing::MAX_FRAME_BYTES]), hlc_seq: None,
        }));
        let _conn = within("the dial", l.accept()).await.unwrap();
        reaches("the batch reaches its hold", || hold.reached.load(Ordering::SeqCst) == 1).await;
        evict_peer_writer(&w.writers, &peer);
        reaches("the batch is accounted for", || w.unsent.get() == 0).await;
        TEST_WRITE_HOLD.pin().remove(&peer.to_string());
        assert_eq!((b.individual_drops.at(FateUnknown), b.individual_drops.at(Oversize)), (1, 1));
    }

    /// **A frame this node relays is not carried to the peer's next process** (#1187's review, a probe: three requests run by
    /// both, two relays, forty restarts). One relay had delivered the frame to the process that then went; the other had it
    /// in hand, or queued, when its connection ended. This node's own frames, queued among them, go on the new connection.
    #[tokio::test]
    async fn a_relayed_frame_is_not_carried_over_a_close() {
        let relayed = relayed_signal;
        for in_hand in [true, false] {
            let (l, peer) = listening().await;
            let (b, t) = counted(Duration::ZERO);
            let w = writer(&peer, Duration::from_secs(60), &t);
            let _ = w.tx.try_send_counted("t", individual_signal(1));
            let (mut s, _) = within("the first dial", l.accept()).await.unwrap();
            assert!(next_frame(&mut s).await.is_some());
            reaches("the first frame is written", || w.unsent.get() == 0).await;
            drop(s);
            let_the_close_arrive();
            // The writer has had no turn since the close: all of these are from before it.
            let frames = if in_hand { vec![relayed(2), individual_signal(3), relayed(4)] } else { vec![individual_signal(3), relayed(4), relayed(5)] };
            for f in frames { assert_eq!(w.tx.try_send_counted("t", f), crate::sim_seam::ChanVerdict::Sent); }
            let (mut s, _) = within("the next process", l.accept()).await.unwrap();
            assert_eq!(next_frame(&mut s).await, Some(individual_signal(3)));
            reaches("the frames are accounted for", || w.unsent.get() == 0).await;
            // One relayed after the close goes: this process is the one it was sent to.
            for n in [6, 7] { let _ = w.tx.try_send_counted("t", relayed(n)); }
            for n in [6, 7] {
                let got = within("LOST: a frame relayed after the close", next_frame(&mut s)).await;
                assert_eq!(got, Some(relayed(n)), "TWICE: a frame from before the close (in hand: {in_hand})");
            }
            assert_eq!(b.individual_drops.at(crate::bounds::IndividualDoor::RelayLate), 2);
            assert_eq!(w.dropped.load(Ordering::SeqCst), 2);
            let _ = w.sd.send(true);
        }
    }

    /// **The same when the peer sent bytes before it closed**, which hide the close from a look at the socket's next byte.
    #[tokio::test]
    async fn a_close_behind_unread_bytes_is_seen_too() {
        for _ in 0..5 {
            let (l, peer) = listening().await;
            let (_b, t) = counted(Duration::ZERO);
            let w = writer(&peer, Duration::from_secs(60), &t);
            let _ = w.tx.try_send_counted("t", individual_signal(1));
            let (mut s, _) = within("the first dial", l.accept()).await.unwrap();
            assert!(next_frame(&mut s).await.is_some());
            reaches("the first frame is written", || w.unsent.get() == 0).await;
            // Written and closed without a turn for the writer between, then the frame: it is in hand before the runtime
            // has told the writer of either.
            assert!(s.try_write(b"bytes").is_ok());
            drop(s);
            let_the_close_arrive();
            let _ = w.tx.try_send_counted("t", individual_signal(2));
            let (mut s, _) = within("LOST: the frame went into the closed connection", l.accept()).await.unwrap();
            assert_eq!(next_frame(&mut s).await, Some(individual_signal(2)));
            let _ = w.sd.send(true);
        }
    }

    /// **A peer that accepts and closes is not redialled for every frame, nor left for a whole backoff**: two dials, then
    /// one about a second.
    #[tokio::test]
    async fn a_peer_that_accepts_and_closes_is_backed_off() {
        let (l, peer) = listening().await;
        let accepted = Arc::new(AtomicU64::new(0));
        let a = Arc::clone(&accepted);
        let _closing = tokio::spawn(async move {
            while let Ok((s, _)) = l.accept().await { a.fetch_add(1, Ordering::SeqCst); drop(s); }
        });
        let (_b, t) = counted(Duration::ZERO);
        let w = writer(&peer, Duration::from_secs(60), &t);
        let backing_off = || w.writers.pin().get(&peer).is_some_and(|e| e.backing_off.load(Ordering::SeqCst));
        reaches("the writer never backed off", || {
            let _ = w.tx.try_send_counted("t", individual_signal(1));
            backing_off()
        }).await;
        let before = accepted.load(Ordering::SeqCst);
        let began = crate::sim_seam::mono_now_ns();
        for _ in 0..3 {
            let _ = w.tx.try_send_counted("t", individual_signal(1));
            reaches("the frame is taken", || w.unsent.get() == 0).await;
        }
        assert!(accepted.load(Ordering::SeqCst) > before, "LEFT: no frame asked again within the backoff");
        // Three frames, each after a gap of at least half a second.
        assert!(crate::sim_seam::mono_since(began) >= Duration::from_millis(1_400), "STORM: a dial for each frame");
        let _ = w.sd.send(true);
    }

    /// **In its backoff a writer dials for a frame addressed to its peer, and for no write** (#746). The peer's port refuses,
    /// so the writer backs off for far longer than the test; writes are dropped without a dial. The peer then listens
    /// again, and the next `Individual` frame reaches it — the queue behind a failed dial does not.
    #[tokio::test]
    async fn a_frame_addressed_to_the_peer_dials_during_the_backoff() {
        let (l, peer) = listening().await;
        let addr = l.local_addr().unwrap();
        drop(l);
        let (b, t) = counted(Duration::ZERO);
        let w = writer(&peer, Duration::from_secs(600), &t);
        let dials = Arc::new(AtomicU64::new(0));
        let key = test_dial_key(&w.dropped, &peer.to_string());
        TEST_DIALS.pin().insert(key.clone(), Arc::clone(&dials));
        let write = Bytes::from_static(b"\0\0\0\0a write");
        let _ = w.tx.try_send_counted("t", write.clone());
        reaches("the first dial fails", || w.unsent.get() == 0 && w.dropped.load(Ordering::SeqCst) == 1).await;
        for _ in 0..8 { let _ = w.tx.try_send_counted("t", write.clone()); }
        reaches("the writes are taken", || w.unsent.get() == 0).await;
        assert_eq!(dials.load(Ordering::SeqCst), 1, "a write does not dial in the backoff");
        // Still refused: one dial for the frame in hand, and those queued behind it go with it.
        for n in 0..8 { let _ = w.tx.try_send_counted("t", individual_signal(n)); }
        reaches("the frames are taken", || w.unsent.get() == 0).await;
        let refused = dials.load(Ordering::SeqCst);
        assert!((2..=3).contains(&refused), "one dial for a burst, or two if it was split: {refused}");
        assert_eq!(b.individual_drops.at(crate::bounds::IndividualDoor::DialFailed), refused - 1);
        assert_eq!(b.individual_drops.at(crate::bounds::IndividualDoor::Backoff), 8 - (refused - 1), "the rest, by name");
        // One at a time: a dial for each, after gaps that double (each at least half of 200, 400, 800 and 1000 ms) and end
        // at the most.
        let began = crate::sim_seam::mono_now_ns();
        for n in 0..4 {
            let _ = w.tx.try_send_counted("t", individual_signal(n));
            reaches("the frame is taken", || w.unsent.get() == 0).await;
        }
        assert_eq!(dials.load(Ordering::SeqCst), refused + 4);
        let took = crate::sim_seam::mono_since(began);
        assert!(took >= Duration::from_millis(1_100), "STORM: four dials in {took:?}, the gaps between them did not grow");
        let sock = tokio::net::TcpSocket::new_v4().unwrap();
        sock.set_reuseaddr(true).unwrap();
        sock.bind(addr).unwrap();
        let l = sock.listen(8).unwrap();
        let answer = crate::codec::wire_to_bytes(&WireMessage::StateResponse { entries: Vec::new() });
        let _ = w.tx.try_send_counted("t", answer.clone());
        let (mut s, _) = within("LOST: dropped in the backoff of a peer that is back", l.accept()).await.unwrap();
        assert_eq!(next_frame(&mut s).await, Some(answer));
        TEST_DIALS.pin().remove(&key);
        let _ = w.sd.send(true);
    }

    /// **A call that waits has one road, also when its peer enters or leaves the forwarding set meanwhile**: the set as it is when
    /// the dial is refused decides. In it by then, the call is this writer's, and lost with its dial; out of it, the relays' alone.
    #[tokio::test]
    async fn the_set_as_it_is_when_the_dial_is_refused_decides_who_has_the_call() {
        for enters in [true, false] {
            let (l, peer) = listening().await;
            drop(l);
            TEST_CONNECT_PAUSE_MS.pin().insert(peer.to_string(), 300);
            let (_, calls, mut shard) = calling(&peer);
            if enters { calls.used(&peer); }
            let (b, mut t) = counted(Duration::ZERO);
            t.calls = Some(calls.clone());
            let w = writer(&peer, Duration::from_secs(600), &t);
            let _ = w.tx.try_send_counted("t", individual_signal(1));
            tokio::time::sleep(Duration::from_millis(50)).await;
            if enters { calls.in_the_set(&peer); } else { calls.used(&peer); }
            reaches("the dial is refused", || w.unsent.get() == 0).await;
            let given = shard.try_recv().is_ok();
            let dropped = b.individual_drops.at(crate::bounds::IndividualDoor::DialFailed);
            assert_eq!((given, dropped), (!enters, u64::from(enters)), "one road, and a loss that is counted; enters {enters}");
            TEST_CONNECT_PAUSE_MS.pin().remove(&peer.to_string());
            let _ = w.sd.send(true);
        }
    }

    /// One frame through a data writer's first dial, on this thread and under `kernel`: a peer called from outside the forwarding set
    /// that listens. Returns the trace, and whether the peer got the frame.
    #[cfg(feature = "sim")]
    async fn first_dial_under(kernel: mycelium_sim::Kernel, paused: bool) -> (mycelium_sim::Trace, bool) {
        crate::sim_seam::install(crate::sim_seam::SimContext {
            kernel, sources: mycelium_sim::Sources::seeded(1, 1_789_000_000_000), node: "n1".into(), offsets: Default::default(),
        });
        if paused { crate::sim_seam::pause_clock_for_replay(); }
        let (l, peer) = listening().await;
        let (_, calls, _shard) = calling(&peer);
        calls.used(&peer);
        let (_b, mut t) = counted(Duration::ZERO);
        t.calls = Some(calls);
        let w = writer(&peer, Duration::from_secs(1), &t);
        let _ = w.tx.try_send_counted("t", individual_signal(1));
        let peer_gets = async { let (mut s, _) = l.accept().await.unwrap(); next_frame(&mut s).await };
        // Bounded in the machine's time: a writer that diverged has gone, and the paused clock would end any other wait at once.
        let (tx, mut gave_up) = tokio::sync::oneshot::channel();
        std::thread::spawn(move || { std::thread::sleep(Duration::from_secs(5)); let _ = tx.send(()); });
        let got = tokio::select! { f = peer_gets => f == Some(individual_signal(1)), _ = &mut gave_up => false };
        let _ = w.sd.send(true);
        if paused { crate::sim_seam::resume_clock_after_replay(); }
        (crate::sim_seam::take().expect("kernel installed").kernel.trace().clone(), got)
    }

    /// **A first dial that was recorded replays, on a running clock and on a paused one.** Its limit is dropped when the dial
    /// answers, and a wait that was dropped is in no recording: taken through the clock seam, a replay asked the trace for it and diverged.
    #[cfg(feature = "sim")]
    #[tokio::test]
    async fn a_recorded_first_dial_replays_on_both_clocks() {
        use mycelium_sim::Kernel;
        let (recorded, got) = first_dial_under(Kernel::recording(), false).await;
        assert!(got, "precondition: the recording's dial is answered");
        for paused in [false, true] {
            let (replayed, got) = first_dial_under(Kernel::replaying(recorded.clone()), paused).await;
            assert!(got, "DIVERGED: the frame did not come, on a paused clock {paused}");
            assert_eq!(replayed.to_text(), recorded.to_text(), "paused {paused}");
        }
    }

    /// A data writer's timing, the calls of a node that knows `peer` and one other member, and the shard they go back to.
    fn calling(peer: &NodeId) -> (WriterTiming, crate::outbound::Calls, tokio::sync::mpsc::Receiver<crate::outbound::GossipItem>) {
        let members = Arc::new(papaya::HashMap::new());
        for p in [peer.clone(), id(7)] { members.pin().insert(p, std::time::Instant::now()); }
        let (tx, shard) = tokio::sync::mpsc::channel(8);
        let calls = crate::outbound::Calls::new(1, crate::outbound::GossipTxs::new(vec![tx], Default::default()), crate::outbound::Known { members, ..Default::default() });
        (counted(Duration::ZERO).1, calls, shard)
    }

    /// **For a peer outside the forwarding set, this node's own calls go to the relays when a dial is refused or slow, once**: what the
    /// writer gives up it does not write as well, and the writes queued with them stay, in order. For a peer in the set they do not: it
    /// may have gone, and its next process be on its way.
    #[tokio::test]
    async fn a_dial_that_fails_gives_its_calls_to_the_relays_for_a_peer_outside_the_set() {
        use crate::framing::ForwardHint;
        let write = Bytes::from_static(b"\0\0\0\0a write");
        for slow in [false, true] {
            let (l, peer) = listening().await;
            let mut l = Some(l);
            if slow { TEST_CONNECT_PAUSE_MS.pin().insert(peer.to_string(), 1_000); } else { l = None; }
            let (_, calls, mut shard) = calling(&peer);
            calls.used(&peer);
            let (b, mut t) = counted(Duration::ZERO);
            t.calls = Some(calls.clone());
            let w = writer(&peer, Duration::from_secs(600), &t);
            for f in [individual_signal(1), write.clone(), individual_signal(2), relayed_signal(9)] { let _ = w.tx.try_send_counted("t", f); }
            for n in [1, 2] {
                let (f, _, hint) = within("LOST: a call at a first contact", shard.recv()).await.unwrap();
                assert_eq!(f, individual_signal(n), "slow {slow}");
                assert!(matches!(hint, ForwardHint::Relays(p) if p == peer));
            }
            if let Some(l) = l {
                let (mut s, _) = within("the dial goes on", l.accept()).await.unwrap();
                assert_ne!(next_frame(&mut s).await, Some(individual_signal(1)), "TWICE: given up and written");
                assert_eq!(next_frame(&mut s).await, Some(write.clone()), "LOST: a write queued during the dial");
                assert_eq!(next_frame(&mut s).await, Some(relayed_signal(9)), "TWICE or LOST: the second call was given up, the relayed one not");
                let _ = w.tx.try_send_counted("t", individual_signal(3));
                assert_eq!(next_frame(&mut s).await, Some(individual_signal(3)), "connected: the straight road");
                TEST_CONNECT_PAUSE_MS.pin().remove(&peer.to_string());
                drop(l);
                drop(s);
                let_the_close_arrive();
                // Refused by a peer it had a connection to: outside the set all the same.
                let _ = w.tx.try_send_counted("t", individual_signal(4));
                assert_eq!(within("LOST: a call for a peer reached before", shard.recv()).await.unwrap().0, individual_signal(4));
                // In the set it waits for the next dial, and is lost with it.
                calls.in_the_set(&peer);
                let _ = w.tx.try_send_counted("t", individual_signal(5));
                reaches("the refused call is dropped", || b.individual_drops.at(crate::bounds::IndividualDoor::DialFailed) == 1).await;
            } else {
                reaches("the queue is empty", || w.unsent.get() == 0).await;
                assert_eq!(w.dropped.load(Ordering::SeqCst), 2, "the write and the other node's frame, not the calls");
            }
            assert!(shard.try_recv().is_err(), "TWICE: a call for a peer in the set went to the relays");
            let _ = w.sd.send(true);
        }
    }

    /// The gaps a writer asks a silent peer at double from 100 ms to a second; a refused handshake leaves the control lane two
    /// yield ticks. Jitter moves each by half at most.
    #[test]
    fn the_gap_between_dials_grows_to_a_second_and_a_refusal_waits_for_the_lane() {
        let backoff = Duration::from_secs(5);
        let mut next = REDIAL_GAP_FIRST;
        for want in [100, 200, 400, 800, 1_000, 1_000] {
            let gap = gap_after(false, backoff, &mut next).as_millis();
            assert!((want / 2..=want * 3 / 2).contains(&gap), "{gap} ms, about {want} expected");
        }
        for secs in [1, 5, 300] {
            let backoff = Duration::from_secs(secs);
            let tick = Duration::from_millis(crate::control_lane::yield_tick_ms(backoff));
            assert!(gap_after(true, backoff, &mut next) >= 2 * tick, "TWICE: a refused writer dials before the lane has yielded");
        }
    }

    /// **Failed dials are warned about once an interval, with the frames and dials since the last warning.**
    #[test]
    fn failed_dials_are_warned_about_once_an_interval_with_all_they_dropped() {
        let mut r = DialReport::default();
        let t = 7_000_000_000;
        assert_eq!(r.failed(t, 1), Some((1, 1)), "the first is said at once");
        for n in 0..5 { assert_eq!(r.failed(t + n, 2), None, "FLOOD: a warning within the interval"); }
        assert_eq!(r.failed(t + DIAL_WARN_EVERY_NS, 3), Some((13, 6)), "and what went unsaid comes with the next");
        assert_eq!(r.failed(t + 2 * DIAL_WARN_EVERY_NS, 1), Some((1, 1)));
    }

    /// Binds `addr` again, as a node that comes back on its own port does.
    fn listen_again(addr: std::net::SocketAddr) -> tokio::net::TcpListener {
        let sock = tokio::net::TcpSocket::new_v4().unwrap();
        sock.set_reuseaddr(true).unwrap();
        sock.bind(addr).unwrap();
        sock.listen(8).unwrap()
    }

    /// **A connect that succeeds starts the gaps over**, and leaves `found_gone` to the next failure. A dead peer's gap
    /// grows to a second; the peer comes back, is connected to and goes again; the next failed dial sets the first gap.
    #[tokio::test]
    async fn a_connection_starts_the_gaps_over() {
        let (l, peer) = listening().await;
        let addr = l.local_addr().unwrap();
        drop(l);
        let (_b, t) = counted(Duration::ZERO);
        let w = writer(&peer, Duration::from_secs(600), &t);
        let link = Arc::clone(&w.writers.pin().get(&peer).unwrap().link);
        let gap = || link.gap_ms.load(Ordering::SeqCst);
        for n in 0..5 {
            let _ = w.tx.try_send_counted("t", individual_signal(n));
            reaches("the frame is taken", || w.unsent.get() == 0).await;
        }
        assert!(gap() >= 500, "precondition: the gap has grown: {} ms", gap());
        assert!(link.found_gone(), "the port refused");
        let l = listen_again(addr);
        let _ = w.tx.try_send_counted("t", individual_signal(10));
        let (s, _) = within("the peer is back", l.accept()).await.unwrap();
        reaches("the frame is written", || w.unsent.get() == 0).await;
        assert!(link.found_gone(), "RACE: cleared while the entry may still read as backing off");
        drop(l);
        drop(s);
        let_the_close_arrive();
        let _ = w.tx.try_send_counted("t", individual_signal(11));
        reaches("the frame is taken", || w.unsent.get() == 0).await;
        assert!(link.found_gone());
        assert!((50..=150).contains(&gap()), "GROWN: the gap after a connection is the first one again: {} ms", gap());
        let _ = w.sd.send(true);
    }

    /// **What goes with a failed dial is no longer waiting from before a close** (#1187's review, `rv_m1`): the frames relayed
    /// once the peer is back all reach it. Eleven writes wait when the connection ends, and are dropped with the dial.
    #[tokio::test]
    async fn frames_relayed_once_the_peer_is_back_are_not_taken_for_late_ones() {
        let (l, peer) = listening().await;
        let addr = l.local_addr().unwrap();
        let (b, t) = counted(Duration::ZERO);
        let w = writer(&peer, Duration::from_secs(600), &t);
        let _ = w.tx.try_send_counted("t", individual_signal(1));
        let (mut s, _) = within("the first dial", l.accept()).await.unwrap();
        assert!(next_frame(&mut s).await.is_some());
        reaches("the first frame is written", || w.unsent.get() == 0).await;
        drop(l);
        drop(s);
        let_the_close_arrive();
        for _ in 0..11 { let _ = w.tx.try_send_counted("t", Bytes::from_static(b"\0\0\0\0a write")); }
        reaches("the dial fails", || w.dropped.load(Ordering::SeqCst) == 11).await;
        let l = listen_again(addr);
        // A frame of this node's own waits for the dial; the relayed ones queue behind it.
        let _ = w.tx.try_send_counted("t", individual_signal(2));
        for n in 0..12 { let _ = w.tx.try_send_counted("t", relayed_signal(100 + n)); }
        let (mut s, _) = within("the peer is back", l.accept()).await.unwrap();
        assert_eq!(within("the node's own frame", next_frame(&mut s)).await, Some(individual_signal(2)));
        for n in 0..12 {
            assert_eq!(within("LOST: a frame relayed after the peer came back", next_frame(&mut s)).await, Some(relayed_signal(100 + n)));
        }
        assert_eq!(b.individual_drops.at(crate::bounds::IndividualDoor::RelayLate), 0);
        let _ = w.sd.send(true);
    }

    /// **A relayed frame does not wait for the next dial** (#1187's review: 17 930 of 49 382 requests ran twice when copies
    /// did). The writer is between dials: another node's frame is dropped and counted at once, and this node's own is the one
    /// the peer gets when it is back. Once the gap has passed a relayed frame dials.
    #[tokio::test]
    async fn a_relayed_frame_does_not_wait_out_the_gap() {
        let (l, peer) = listening().await;
        let addr = l.local_addr().unwrap();
        drop(l);
        let (b, t) = counted(Duration::ZERO);
        let w = writer(&peer, Duration::from_secs(600), &t);
        for n in 0..5 {
            let _ = w.tx.try_send_counted("t", individual_signal(n));
            reaches("the frame is taken", || w.unsent.get() == 0).await;
        }
        let l = listen_again(addr); // the gap after the last dial is half a second at least
        let _ = w.tx.try_send_counted("t", relayed_signal(20));
        let _ = w.tx.try_send_counted("t", individual_signal(21));
        let (mut s, _) = within("the peer is back", l.accept()).await.unwrap();
        assert_eq!(within("the node's own frame", next_frame(&mut s)).await, Some(individual_signal(21)), "TWICE: a relayed frame waited");
        assert_eq!(b.individual_drops.at(crate::bounds::IndividualDoor::RelayLate), 1);
        let _ = w.sd.send(true);
    }

    /// **A refused dial costs what was waiting when it began, no more** (#746): a frame queued while the dial was under way
    /// has had none, and the peer may be listening by now. It gets the next dial. One more frame waits when the dial begins,
    /// and goes with it: no frame waits out one failure after another.
    #[tokio::test]
    async fn a_frame_queued_during_a_refused_dial_gets_one_of_its_own() {
        let (l, peer) = listening().await;
        let addr = l.local_addr().unwrap();
        drop(l);
        let (b, t) = counted(Duration::ZERO);
        let hold = WriteHold::new();
        TEST_CONNECT_HOLD.pin().insert(peer.to_string(), Arc::clone(&hold));
        let w = writer(&peer, Duration::from_secs(600), &t);
        // Both are queued before the writer's task first runs.
        for n in [1, 2] { let _ = w.tx.try_send_counted("t", individual_signal(n)); }
        reaches("the dial begins", || hold.reached.load(Ordering::SeqCst) == 1).await;
        let _ = w.tx.try_send_counted("t", individual_signal(3));
        hold.release();
        reaches("the dial is refused", || w.dropped.load(Ordering::SeqCst) >= 2).await;
        let l = listen_again(addr);
        TEST_CONNECT_HOLD.pin().remove(&peer.to_string());
        let (mut s, _) = within("LOST: the frame queued during the dial went with it", l.accept()).await.unwrap();
        assert_eq!(within("the third frame", next_frame(&mut s)).await, Some(individual_signal(3)));
        use crate::bounds::IndividualDoor::{Backoff, DialFailed};
        assert_eq!((b.individual_drops.at(DialFailed), b.individual_drops.at(Backoff)), (1, 1));
        let _ = w.sd.send(true);
    }

    /// **At the most links a call opens one in the place of the idlest, never of one in use**, and none to an address that is no
    /// member's: a request's sender is not authenticated, and a reply must not dial where a forger points.
    #[tokio::test]
    async fn a_call_opens_a_link_to_a_member_only_and_in_the_place_of_the_idlest() {
        use crate::outbound::{Calls, CALLED_LINKS};
        let members = Arc::new(papaya::HashMap::new());
        for p in 1..=200 { members.pin().insert(id(p), std::time::Instant::now()); }
        let known = crate::outbound::Known {
            members, bootstrap: Arc::from(vec![id(501)]), pinned: Arc::new([(id(502), ())].into_iter().collect()), ..Default::default()
        };
        let (tx, _shard) = tokio::sync::mpsc::channel(8);
        let calls = Calls::new(1, crate::outbound::GossipTxs::new(vec![tx], Default::default()), known.clone());
        let writers = papaya::HashMap::new();
        assert!(!calls.may_open(&id(999), true, &writers), "FORGED: a reply to an address that is no member's");
        assert!(!calls.may_open(&id(999), false, &writers), "PROBE: a request to an address this node has no reason to know");
        assert!(calls.may_open(&id(501), false, &writers) && calls.may_open(&id(502), false, &writers), "one that is configured, and one pinned");
        known.life.left(&id(999));
        assert!(calls.may_open(&id(999), false, &writers), "LOST: a request to a member that was declared dead and may be back");
        known.removed.remove(&id(999), Vec::new());
        assert!(!calls.may_open(&id(999), false, &writers), "REMOVED: a link to a removed member");
        // One that has just called from the address it names is known enough for its reply; one that names another's is not.
        let there = NodeId::new("10.0.0.9", 7000).unwrap();
        calls.called_by(&there, false);
        assert!(!calls.may_open(&there, true, &writers), "FORGED: a call that came from another address than it names");
        calls.called_by(&there, true);
        assert!(calls.may_open(&there, true, &writers), "LOST: the reply to a caller that has just joined");
        assert!(!calls.may_open(&there, false, &writers), "PROBE: having called makes nobody a target for requests");
        let mut told = Vec::new();
        for p in 1..=CALLED_LINKS as u16 {
            assert!(calls.may_open(&id(p), true, &writers), "link {p}");
            let (e, stop) = live_entry();
            e.link.set_called(true);
            writers.pin().insert(id(p), e);
            told.push(stop);
            calls.used(&id(p));
        }
        assert!(!calls.may_open(&id(100), true, &writers), "CLOSED: one in use");
        // The fifth was last used at the start of the run, more than a second ago.
        reaches("a second has passed", || crate::sim_seam::mono_now_ns() > 1_100_000_000).await;
        for p in 1..=CALLED_LINKS as u16 { calls.used(&id(p)); }
        calls.links.pin().insert(id(5), 1);
        assert!(calls.may_open(&id(100), true, &writers), "the idlest makes room");
        assert!(writers.pin().get(&id(5)).is_none() && writers.pin().len() == CALLED_LINKS - 1, "and only it is closed");
        // A peer that is in the forwarding set by now holds no place.
        calls.links.pin().insert(id(5), 1);
        writers.pin().get(&id(6)).unwrap().link.set_called(false);
        assert!(calls.may_open(&id(101), true, &writers));
    }

    /// **A dial the host answers for a process that is not there says so, whichever way**: a listener that closes as it is
    /// dialled resets the connection. Taken for a peer that may be alive, the first call after the restart was left to relays
    /// that had no route either. A host that does not answer, or cannot be reached, says nothing.
    #[test]
    fn a_reset_dial_finds_the_process_gone_as_a_refused_one_does() {
        use std::io::ErrorKind as K;
        for k in [K::ConnectionRefused, K::ConnectionReset, K::ConnectionAborted] { assert!(answered_by_no_process(k), "{k:?}"); }
        for k in [K::TimedOut, K::HostUnreachable, K::NetworkUnreachable, K::AddrNotAvailable, K::PermissionDenied] { assert!(!answered_by_no_process(k), "{k:?}"); }
    }

    /// **A connection that lasted ends the time a peer has been gone.** The peer refuses until it no longer passes for gone; it
    /// comes back, a connection to it lasts, and it goes again: it is found gone anew, or the restart after a long outage would
    /// lose its first call.
    #[tokio::test]
    async fn a_connection_that_lasted_starts_the_time_a_peer_is_gone_over() {
        let (l, peer) = listening().await;
        let addr = l.local_addr().unwrap();
        drop(l);
        let (_b, mut t) = counted(Duration::ZERO);
        t.gone_at_most = Duration::from_secs(1);
        let w = writer(&peer, Duration::from_secs(600), &t);
        let link = Arc::clone(&w.writers.pin().get(&peer).unwrap().link);
        let backing_off = || w.writers.pin().get(&peer).is_some_and(|e| e.backing_off.load(Ordering::SeqCst));
        let send = || { if w.unsent.get() == 0 { let _ = w.tx.try_send_counted("t", individual_signal(1)); } };
        reaches("the peer is found gone", || { send(); backing_off() && link.found_gone() }).await;
        reaches("and stops passing for it", || { send(); backing_off() && !link.found_gone() }).await;
        let l = listen_again(addr);
        send();
        let (s, _) = within("the peer is back", l.accept()).await.unwrap();
        reaches("the connection is up", || { send(); !backing_off() }).await;
        let up = crate::sim_seam::mono_now_ns();
        reaches("and lasts", || crate::sim_seam::mono_since(up) > LIVED).await;
        drop(l);
        drop(s);
        let_the_close_arrive();
        send();
        reaches("the next dial is refused", || { send(); backing_off() }).await;
        assert!(link.found_gone(), "STALE: the time of the last outage was counted on");
        let _ = w.sd.send(true);
    }

    /// **A peer passes for gone until it would have been declared dead**, by the configuration it runs under. Shorter, and the
    /// writers of a whole fleet stop dialling with the frame for a member that is about to come back.
    #[test]
    fn a_peer_passes_for_gone_until_it_would_have_been_declared_dead() {
        let mut c = crate::config::GossipConfig::default();
        assert_eq!(WriterTiming::from_config(&c).gone_at_most, Duration::from_millis(4 * 4_000 + 500 + 8 * 300 + 10_000));
        c.swim_failure_detector = false;
        assert_eq!(WriterTiming::from_config(&c).gone_at_most, Duration::from_secs(5 * 10));
    }

    /// **A peer passes for gone for a while, not for ever**: one that refuses this node's dials, or closes each connection it
    /// accepts, and is still a member some seconds on may be refusing only this node, and frames for it flood again.
    #[tokio::test]
    async fn a_peer_that_goes_on_refusing_stops_passing_for_gone() {
        for accepts in [false, true] {
            let (l, peer) = listening().await;
            let closing = accepts.then(|| tokio::spawn(async move { while let Ok((s, _)) = l.accept().await { drop(s); } }));
            let (_b, mut t) = counted(Duration::ZERO);
            t.gone_at_most = Duration::from_secs(2);
            let w = writer(&peer, Duration::from_secs(600), &t);
            let link = Arc::clone(&w.writers.pin().get(&peer).unwrap().link);
            let began = crate::sim_seam::mono_now_ns();
            let send = || { if w.unsent.get() == 0 { let _ = w.tx.try_send_counted("t", individual_signal(1)); } };
            reaches("the peer is found gone", || { send(); link.found_gone() }).await;
            reaches("FOR EVER: a peer that refuses still passes for gone", || { send(); !link.found_gone() && w.writers.pin().get(&peer).is_some_and(|e| e.backing_off.load(Ordering::SeqCst)) }).await;
            assert!(crate::sim_seam::mono_since(began) >= Duration::from_secs(2), "EARLY (accepts: {accepts})");
            let _ = w.sd.send(true);
            if let Some(c) = closing { c.abort(); }
        }
    }

    /// **A failed write ends a connection as a close does**: a relayed frame queued behind it is not carried over. The
    /// writer is held between its batch and the flush while the peer resets the connection, and the frames are queued then.
    #[tokio::test]
    async fn a_relayed_frame_is_not_carried_over_a_failed_write() {
        let (l, peer) = listening().await;
        let (b, t) = counted(Duration::ZERO);
        let w = writer(&peer, Duration::from_secs(600), &t);
        let hold = WriteHold::new();
        TEST_WRITE_HOLD.pin().insert(peer.to_string(), Arc::clone(&hold));
        let _ = w.tx.try_send_counted("t", individual_signal(1));
        let (s, _) = within("the first dial", l.accept()).await.unwrap();
        reaches("the batch reaches its hold", || hold.reached.load(Ordering::SeqCst) == 1).await;
        socket2::SockRef::from(&s).set_linger(Some(Duration::ZERO)).unwrap();
        drop(s);
        let_the_close_arrive();
        for f in [relayed_signal(2), individual_signal(3), relayed_signal(4)] { let _ = w.tx.try_send_counted("t", f); }
        TEST_WRITE_HOLD.pin().remove(&peer.to_string());
        hold.release();
        let (mut s, _) = within("the next process", l.accept()).await.unwrap();
        assert_eq!(within("the node's own frame", next_frame(&mut s)).await, Some(individual_signal(3)), "TWICE: a relayed frame was carried over");
        reaches("the frames are accounted for", || w.unsent.get() == 0).await;
        assert_eq!((b.individual_drops.at(crate::bounds::IndividualDoor::FateUnknown), b.individual_drops.at(crate::bounds::IndividualDoor::RelayLate)), (1, 2));
        let _ = w.sd.send(true);
    }

    /// **A retired writer writes what it accepted; an evicted one drops it** (#990). Held in its connect with one frame in
    /// hand and one queued, the writer leaves the map, a later frame is refused (its sender opens a new writer), and on
    /// release a retired one delivers both.
    #[tokio::test]
    async fn a_retired_writer_writes_what_it_accepted() {
        for retire in [true, false] {
            let (l, peer) = listening().await;
            let hold = WriteHold::new();
            TEST_CONNECT_HOLD.pin().insert(peer.to_string(), Arc::clone(&hold));
            let (b, t) = counted(Duration::ZERO);
            let w = writer(&peer, Duration::from_secs(60), &t);
            for n in [1, 2] { assert_eq!(w.tx.try_send_counted("t", individual_signal(n)), crate::sim_seam::ChanVerdict::Sent); }
            reaches("the writer reaches its connect", || hold.reached.load(Ordering::SeqCst) == 1).await;
            if retire { retire_peer_writer(&w.writers, &peer, Duration::from_secs(60)) } else { evict_peer_writer(&w.writers, &peer) }
            assert!(w.writers.pin().is_empty(), "a later frame finds no entry");
            hold.release();
            TEST_CONNECT_HOLD.pin().remove(&peer.to_string());
            if retire {
                let (mut s, _) = within("LOST: the retired writer never dialled", l.accept()).await.unwrap();
                assert_eq!((next_frame(&mut s).await, next_frame(&mut s).await), (Some(individual_signal(1)), Some(individual_signal(2))));
                assert_eq!(within("the retired writer stops", next_frame(&mut s)).await, None);
            }
            reaches("the frames are accounted for", || w.unsent.get() == 0).await;
            assert!(w.tx.is_closed());
            let lost = if retire { 0 } else { 2 };
            assert_eq!(w.dropped.load(Ordering::SeqCst), lost, "retired: {retire}");
            assert_eq!(b.individual_drops.at(crate::bounds::IndividualDoor::WriterStopped), lost, "retired: {retire}");
        }
    }

    /// **A retired writer that cannot finish is stopped at its bound**: its peer never lets the connect end.
    #[tokio::test]
    async fn a_retired_writer_is_stopped_at_its_bound() {
        let (_l, peer) = listening().await;
        let hold = WriteHold::new();
        TEST_CONNECT_HOLD.pin().insert(peer.to_string(), Arc::clone(&hold));
        let (b, mut t) = counted(Duration::ZERO);
        t.connect = Duration::from_secs(600);
        let w = writer(&peer, Duration::from_secs(60), &t);
        let _ = w.tx.try_send_counted("t", individual_signal(1));
        reaches("the writer reaches its connect", || hold.reached.load(Ordering::SeqCst) == 1).await;
        retire_peer_writer(&w.writers, &peer, Duration::from_millis(50));
        reaches("HELD: the retired writer outlives its bound", || w.unsent.get() == 0).await;
        assert_eq!(b.individual_drops.at(crate::bounds::IndividualDoor::WriterStopped), 1);
        hold.release();
        TEST_CONNECT_HOLD.pin().remove(&peer.to_string());
    }

    /// An `Individual` signal is told from every other frame by its header, and a truncated one is not read past its end.
    #[test]
    fn an_individual_frame_is_known_by_its_header() {
        use crate::signal::SignalScope;
        let f = individual_signal(1);
        assert!(individual_frame(&f));
        for n in 0..f.len().min(4 + 1 + 8 + 8 + id(1).as_str().len() + 4) {
            assert!(!individual_frame(&f[..n]), "{n} bytes");
        }
        let signal = |scope| crate::codec::wire_to_bytes(&WireMessage::Signal {
            ttl: 3, nonce: 1, sender: id(1), scope, kind: Arc::from("t"), payload: Bytes::new(), hlc_seq: None });
        for scope in [SignalScope::Cluster, SignalScope::Group(Arc::from("g")), SignalScope::Groups(vec![])] {
            assert!(!individual_frame(&signal(scope)));
        }
        let ping = crate::codec::wire_to_bytes(&WireMessage::Ping { sender: id(1), known_peers: vec![] });
        assert!(!individual_frame(&ping));
        assert!(addressed_frame(&ping) && addressed_frame(&f));
        assert!(!addressed_frame(&signal(SignalScope::Cluster)) && !addressed_frame(&[0; 40]) && !addressed_frame(&[1]));
        let mut long = f.to_vec();
        long[13..21].copy_from_slice(&u64::MAX.to_le_bytes());
        assert!(!individual_frame(&long), "a length past the frame");
    }
}
