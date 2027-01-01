//! **Local health for the SWIM failure detector** — Lifeguard's local health multiplier, and
//! liveness read from traffic (identity-and-lifecycle §9 O15, #868).
//!
//! # Why
//!
//! "X is dead" is an observer's assessment, not a promise X made. An observer can only promise what
//! it saw, and an observer whose own scheduler runs late sees less than happened: a probe's ack that
//! arrived but was read after the timeout, a timer that fired seconds after it was due. Under CPU
//! starvation a node that acted on that evidence declared a healthy peer `Dead`, and `BecameDead`
//! closed the very links — the data writer and the control lane — that carried its own promises to
//! that peer (#868: a cancel's copies dropped, the client's reply left without a route).
//!
//! So the detector discounts its own evidence by what it knows of itself, and counts any other
//! evidence of life it holds:
//!
//! - **The local health score** ([`SwimHealth::score`], 0 to [`LOCAL_HEALTH_MAX_SCORE`]). The
//!   prober settles it once per protocol period ([`SwimHealth::settle_round`]): up one when the round
//!   saw this node, or its path to a peer, run slow — its tick fired more than half a probe timeout
//!   after it was due, a probe's timeout fired that late, an answer arrived for a probe that had
//!   already timed out (once per probe: a duplicate, or a `seq` never sent, is not counted), or the
//!   node had to refute a rumour about itself — and down one otherwise. The probe timeout and the
//!   suspicion timeout are both multiplied by `1 + score` ([`SwimHealth::multiplier`]), so at most by
//!   [`LOCAL_HEALTH_MAX_MULTIPLIER`].
//! - **A round that wakes late judges least.** The prober measures its own tick first, before it
//!   promotes anyone. In a round whose tick was late the score has not yet seen that lateness, and the
//!   read loops may not have drained what the suspects sent meanwhile, so that round promotes only a
//!   suspicion older than the cap's window (`T_s × 4`) — which keeps the bound below.
//! - **Liveness from traffic.** Every member held `Alive` or `Suspect` is *watched*: each frame a
//!   connection's read loop **accepts** from that origin — after the frame filter, the removal checks,
//!   dedup and the signer and signature checks, never a frame it drops — stamps the time it was read
//!   ([`SwimHealth::note_frame`]). A suspect is not promoted to `Dead` while such a frame was read after
//!   the suspicion began and within the last (stretched) suspicion timeout.
//! - **Another member's `Dead` is its assessment.** When a `Dead` about a member is gossiped to a node
//!   that has accepted a frame from that member within its own stretched suspicion timeout, the node
//!   takes it as a suspicion of its own: no `BecameDead`, its links kept, no `Dead` gossiped on its own
//!   account, the promotion left to its own evidence under the same bound. Its writer and lane are its
//!   own promises to the member, and it has first-hand evidence the member keeps its promises. Without
//!   a recent frame the `Dead` is applied, as before; a removed member's is never held.
//!
//! # What it does not change
//!
//! Nothing is carved out of eviction. A member declared `Dead` here still loses its data writer and
//! its control lane together (B1's M3), and a removed member is still dropped at the connection (C5).
//! A suspicion is refuted only by the suspect (a higher incarnation), as SWIM says, and a refutation
//! wins everywhere; traffic holds the promotion back, it does not clear the suspicion.
//!
//! # The bound
//!
//! A suspect is promoted at the first prober round at which both the suspicion and the last frame
//! read from it are at least `swim_suspicion_timeout_ms × multiplier` old (in a late round, `× 4`).
//! With the multiplier capped at [`LOCAL_HEALTH_MAX_MULTIPLIER`], a peer that is really gone is
//! declared `Dead` no later than `T_s × 4 + P + 2 × T_p × 4` after the later of the suspicion's start
//! and the last frame read from it (`T_s` the suspicion timeout, `T_p` the probe timeout, `P` the
//! protocol period; the last two terms are one round: its tick, a direct probe and an indirect one,
//! all stretched) — 18.9 s at the defaults (4 000, 300 and 500 ms), against 5.1 s at a multiplier of 1.
//! A suspicion held from a gossiped `Dead` starts when the gossip arrives, so the same bound holds on
//! every node. A node whose rounds run on time has a score of 0 and detects exactly as before.
//! **Assumed:** the observer's runtime runs its timers at all; a round that is itself starved is late
//! by however long the starvation lasts.
//!
//! # Concurrency
//!
//! No lock: the score and counters are atomics, the watch a `papaya` map of `AtomicU64` stamps raised
//! with `fetch_max` — no closure, so nothing reads the clock seam inside a retried operation.
//! [`SwimHealth::sync_watch`] is called with the SWIM membership mutex held, so the watched set is
//! never written from two stale snapshots at once; [`SwimHealth::note_frame`] only ever updates a key
//! that is present, never inserts one, so the map is bounded by the membership.

use crate::node_id::NodeId;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::time::Duration;

/// The highest local health score. Lifeguard's default is 8; Mycelium caps lower so that the
/// detection time of a peer that is really gone stays within the stated bound (module doc).
pub const LOCAL_HEALTH_MAX_SCORE: u32 = 3;

/// A frame stamp is not rewritten for a frame read less than this after the last one stamped.
const STAMP_GRAIN_NS: u64 = 1_000_000;

/// The most the probe and suspicion timeouts are stretched: `1 + LOCAL_HEALTH_MAX_SCORE`.
pub const LOCAL_HEALTH_MAX_MULTIPLIER: u32 = 1 + LOCAL_HEALTH_MAX_SCORE;

/// How many former members are remembered.
const FORMER_MAX: usize = 4096;

/// A node's view of its own health as a SWIM observer, and the evidence of life it holds for the
/// members it suspects. One per node, shared by the SWIM tasks and the connection read loop
/// ([`crate::context::CoreCtx::swim_health`]).
#[derive(Debug)]
pub struct SwimHealth {
    score: AtomicU32,
    /// Set when this node saw itself late outside the prober's own round — an ack for a probe that
    /// had already timed out, a refutation of a rumour about itself — and taken by the next
    /// [`Self::settle_round`].
    late_since_round: AtomicBool,
    stopping: std::sync::atomic::AtomicBool,
    stopped: tokio::sync::Notify,
    /// The nodes that were members ([`left`](Self::left)).
    former: papaya::HashMap<NodeId, ()>,
    /// The members' node-id hashes (every member this node holds `Alive` or `Suspect`) → when an
    /// accepted frame from that origin was last read, as nanoseconds after [`Self::base`] (`0`: none
    /// yet). Raised with `fetch_max`, so no closure runs and no stamp moves backwards.
    watched: papaya::HashMap<u64, AtomicU64>,
    /// The instant the stamps count from (taken once, at construction).
    base: std::time::Instant,
    /// How many origins are watched, written by [`Self::sync_watch`] alone, so the read loop's check
    /// for "no member at all" is one relaxed load. A frame read in the instant a first member is
    /// added may miss its stamp; the next frame takes it.
    watching: AtomicUsize,
    /// The configured suspicion timeout, in ms (`0` until the prober starts): the window a gossiped
    /// `Dead` is judged against (see [`Self::heard_recently`]).
    suspicion_ms: AtomicU64,
    held_by_traffic: AtomicU64,
    gossiped_dead_held: AtomicU64,
    /// The table whose health this is, for [`Self::certified`].
    table: std::sync::OnceLock<std::sync::Weak<crate::swim::SwimState>>,
}

impl Default for SwimHealth {
    fn default() -> Self {
        Self {
            score: AtomicU32::new(0),
            late_since_round: AtomicBool::new(false),
            watched: papaya::HashMap::new(),
            base: crate::sim_seam::mono_instant(),
            watching: AtomicUsize::new(0),
            former: papaya::HashMap::new(),
            stopping: std::sync::atomic::AtomicBool::new(false),
            stopped: tokio::sync::Notify::new(),
            suspicion_ms: AtomicU64::new(0),
            held_by_traffic: AtomicU64::new(0),
            gossiped_dead_held: AtomicU64::new(0),
            table: std::sync::OnceLock::new(),
        }
    }
}

impl SwimHealth {
    pub fn new() -> Self {
        Self::default()
    }

    /// The table to tell when a certificate record has been judged. Call once; a second call is ignored.
    pub fn set_table(&self, table: &std::sync::Arc<crate::swim::SwimState>) {
        let _ = self.table.set(std::sync::Arc::downgrade(table));
    }

    /// **This node trusts `node` by its certificate record from now on.** If SWIM holds it alive it is listed at once, not at the next period: what came with the record is passed on next, and
    /// whoever reads that may call `node` by way of this node, which then has to know a way there.
    pub fn certified(&self, node: &crate::node_id::NodeId) {
        if let Some(table) = self.table.get().and_then(std::sync::Weak::upgrade) {
            table.admit_if_alive(node);
        }
    }

    /// Record the configured suspicion timeout (the prober does, at start).
    pub fn set_suspicion_timeout(&self, t: Duration) {
        self.suspicion_ms.store(t.as_millis().min(u128::from(u64::MAX)) as u64, Ordering::Relaxed);
    }

    /// The configured suspicion timeout, if the prober has recorded it.
    pub fn suspicion_timeout(&self) -> Option<Duration> {
        match self.suspicion_ms.load(Ordering::Relaxed) {
            0 => None,
            ms => Some(Duration::from_millis(ms)),
        }
    }

    /// How many `Dead` facts gossiped by other members this node took as a suspicion of its own,
    /// because it had read an accepted frame from the member within its own window (§9 O15, the
    /// review's design decision).
    pub fn gossiped_dead_held(&self) -> u64 {
        self.gossiped_dead_held.load(Ordering::Relaxed)
    }

    pub(crate) fn count_gossiped_dead_held(&self) {
        self.gossiped_dead_held.fetch_add(1, Ordering::Relaxed);
        #[cfg(feature = "metrics")]
        metrics::counter!("gossip_swim_gossiped_dead_held_total").increment(1);
    }

    /// The local health score, 0 (healthy) to [`LOCAL_HEALTH_MAX_SCORE`].
    pub fn score(&self) -> u32 {
        self.score.load(Ordering::Relaxed)
    }

    /// What the probe and suspicion timeouts are multiplied by: `1 + score`.
    pub fn multiplier(&self) -> u32 {
        1 + self.score().min(LOCAL_HEALTH_MAX_SCORE)
    }

    /// `base` stretched by the current [`Self::multiplier`].
    pub fn stretch(&self, base: Duration) -> Duration {
        base.saturating_mul(self.multiplier())
    }

    /// How many times a suspect reached its deadline and was not promoted to `Dead` because a frame
    /// from it had been read within the window (once per suspicion).
    pub fn suspicions_held_by_traffic(&self) -> u64 {
        self.held_by_traffic.load(Ordering::Relaxed)
    }

    /// Note that this node saw itself late outside a round (see [`Self::settle_round`]).
    pub fn note_late(&self) {
        self.late_since_round.store(true, Ordering::Relaxed);
    }

    /// Settle one prober round: the score goes up one if the round ran late (`late`) or anything was
    /// [noted late](Self::note_late) since the last round, and down one otherwise. One step a round,
    /// so the score reaches its cap after [`LOCAL_HEALTH_MAX_SCORE`] late rounds and decays as fast.
    pub fn settle_round(&self, late: bool) {
        let late = self.late_since_round.swap(false, Ordering::Relaxed) || late;
        // Retry-safe: the closure is a pure function of the value it is handed.
        let _ = self.score.fetch_update(Ordering::Relaxed, Ordering::Relaxed, |s| {
            if late { (s < LOCAL_HEALTH_MAX_SCORE).then_some(s + 1) } else { s.checked_sub(1) }
        });
        #[cfg(feature = "metrics")]
        metrics::gauge!("gossip_swim_local_health_multiplier").set(f64::from(self.multiplier()));
    }

    /// The latest a peer that is really gone is declared `Dead` by a node at the cap of its local
    /// health, counted from the later of its suspicion's start and the last frame read from it:
    /// `suspicion_timeout × 4`, then at most one prober round to notice it — the wait for the tick
    /// (`period`) and that round's direct and indirect probes (`2 × probe_timeout × 4`). Assumes the
    /// observer's timers run at all (module doc, *The bound*).
    pub fn worst_case_detection(suspicion_timeout: Duration, probe_timeout: Duration, period: Duration) -> Duration {
        let m = LOCAL_HEALTH_MAX_MULTIPLIER;
        suspicion_timeout
            .saturating_mul(m)
            .saturating_add(period)
            .saturating_add(probe_timeout.saturating_mul(2 * m))
    }

    /// **Test-only:** whether a lateness is noted for the next round.
    #[cfg(test)]
    pub(crate) fn late_noted(&self) -> bool {
        self.late_since_round.load(Ordering::Relaxed)
    }

    /// Whether a timer that was due after `due` but fired after `actual` ran late: by more than
    /// `slack` (half the configured probe timeout).
    pub fn ran_late(actual: Duration, due: Duration, slack: Duration) -> bool {
        actual > due.saturating_add(slack)
    }

    /// An **accepted** frame from the member whose id hash is `origin` was just read — call it only
    /// on a read path's accept branch, after every refusal (signature, signer, removal, dedup), never
    /// on a frame this node drops. Cheap when no member is watched (one relaxed load); otherwise one
    /// `papaya` read and one `fetch_max` on a key that is present (never an insert).
    pub fn note_frame(&self, origin: u64) {
        if self.watching.load(Ordering::Relaxed) == 0 {
            return;
        }
        self.note_frame_at(origin, crate::sim_seam::mono_instant());
    }

    /// [`Self::note_frame`] at a given instant.
    pub fn note_frame_at(&self, origin: u64, at: std::time::Instant) {
        // Instant arithmetic, not a clock read: `at` was read through the seam by the caller.
        let ns = at.saturating_duration_since(self.base).as_nanos().clamp(1, u128::from(u64::MAX)) as u64;
        if let Some(stamp) = self.watched.pin().get(&origin) {
            // A load first: on a busy connection most frames find a stamp under a millisecond old, and
            // skip the write (no contended cache line between read loops). A stamp is then at most
            // 1 ms older than the frame it stands for, which can only bring a promotion earlier by that
            // much, never hold one off.
            let cur = stamp.load(Ordering::Relaxed);
            // `cur == 0` is "never stamped": the first frame always stamps, however soon after the
            // base it is read (a grain test alone skipped a first frame read within 1 ms of it).
            if cur == 0 || ns > cur.saturating_add(STAMP_GRAIN_NS) {
                stamp.fetch_max(ns, Ordering::Relaxed);
            }
        }
    }

    /// Whether any member is watched, so a frame may be worth stamping (one relaxed load).
    pub fn is_watching(&self) -> bool {
        self.watching.load(Ordering::Relaxed) != 0
    }

    /// Whether `origin` is watched (a member here, `Alive` or `Suspect`).
    pub fn is_watched(&self, origin: u64) -> bool {
        self.watched.pin().contains_key(&origin)
    }

    /// When an accepted frame from `origin` was last read while it was watched.
    pub fn last_heard(&self, origin: u64) -> Option<std::time::Instant> {
        match self.watched.pin().get(&origin).map(|a| a.load(Ordering::Relaxed)) {
            None | Some(0) => None,
            Some(ns) => Some(self.base + Duration::from_nanos(ns)),
        }
    }

    /// Make the watched set the given members' hashes: a new member is watched with no frame yet, a
    /// member no longer held (`Dead`, or gone from the table) stops being watched. **Call with the
    /// membership mutex held**, so two callers never apply two stale snapshots in turn.
    pub fn sync_watch(&self, members: &[u64]) {
        let keep: ahash::AHashSet<u64> = members.iter().copied().collect();
        let map = self.watched.pin();
        for h in members {
            map.get_or_insert_with(*h, || AtomicU64::new(0));
        }
        let gone: Vec<u64> = map.iter().map(|(k, _)| *k).filter(|k| !keep.contains(k)).collect();
        for k in gone {
            map.remove(&k);
        }
        self.watching.store(map.len(), Ordering::Relaxed);
    }

    /// Whether a frame from `origin` was read after `since` (the suspicion's start) and less than
    /// `window` before `now` — the suspect is alive by its traffic.
    pub(crate) fn heard_within(&self, origin: u64, since: &std::time::Instant, now: &std::time::Instant, window: Duration) -> bool {
        self.last_heard(origin).is_some_and(|h| {
            crate::sim_seam::mono_before(since, &h) && crate::sim_seam::mono_span(&h, now) < window
        })
    }

    /// Whether an accepted frame from `origin` was read less than `window` before `now`.
    pub(crate) fn heard_recently(&self, origin: u64, now: &std::time::Instant, window: Duration) -> bool {
        self.last_heard(origin).is_some_and(|h| crate::sim_seam::mono_span(&h, now) < window)
    }

    /// This node begins to stop: from here on it answers no probe and makes none. **Called before its port closes**, so that no
    /// peer hears from SWIM that a node is there whose port refuses it.
    pub fn stop(&self) {
        self.stopping.store(true, Ordering::SeqCst);
        self.stopped.notify_waiters();
    }

    /// Whether [`stop`](Self::stop) was called.
    pub(crate) fn is_stopping(&self) -> bool {
        self.stopping.load(Ordering::SeqCst)
    }

    /// Ends when [`stop`](Self::stop) is called.
    pub(crate) async fn until_stopped(&self) {
        let told = self.stopped.notified();
        tokio::pin!(told);
        // Registered before the flag is read, or a stop between the two would be missed.
        told.as_mut().enable();
        if !self.is_stopping() { told.await; }
    }

    /// `node` is no longer a member: declared dead, or silent for too long. Remembered, so that a call may still open a link to it
    /// when it is back and not yet a member again; at most `FORMER_MAX` of them, the first ones.
    pub fn left(&self, node: &NodeId) {
        let map = self.former.pin();
        if map.len() < FORMER_MAX { map.insert(node.clone(), ()); }
    }

    /// Whether `node` was a member in this process and left without being removed.
    pub fn was_member(&self, node: &NodeId) -> bool {
        self.former.pin().contains_key(node)
    }

    pub(crate) fn count_held(&self, n: u64) {
        if n == 0 {
            return;
        }
        self.held_by_traffic.fetch_add(n, Ordering::Relaxed);
        #[cfg(feature = "metrics")]
        metrics::counter!("gossip_swim_suspicions_held_by_traffic_total").increment(n);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_score_steps_once_a_round_within_its_cap() {
        let h = SwimHealth::new();
        assert_eq!(h.multiplier(), 1);
        for _ in 0..10 {
            h.settle_round(true);
        }
        assert_eq!(h.score(), LOCAL_HEALTH_MAX_SCORE);
        assert_eq!(h.multiplier(), LOCAL_HEALTH_MAX_MULTIPLIER);
        assert_eq!(h.stretch(Duration::from_millis(300)), Duration::from_millis(1200));
        h.settle_round(false);
        assert_eq!(h.score(), LOCAL_HEALTH_MAX_SCORE - 1);
        for _ in 0..10 {
            h.settle_round(false);
        }
        assert_eq!(h.score(), 0, "never below zero");
    }

    #[test]
    fn a_lateness_noted_between_rounds_counts_once_in_the_next() {
        let h = SwimHealth::new();
        h.note_late();
        h.note_late();
        h.settle_round(false);
        assert_eq!(h.score(), 1);
        h.settle_round(false);
        assert_eq!(h.score(), 0, "taken by the round that settled it");
    }

    #[test]
    fn the_stated_bound_at_the_defaults() {
        let ms = Duration::from_millis;
        assert_eq!(SwimHealth::worst_case_detection(ms(4000), ms(300), ms(500)), ms(18_900));
    }

    #[test]
    fn a_timer_is_late_only_past_its_slack() {
        let ms = Duration::from_millis;
        assert!(!SwimHealth::ran_late(ms(450), ms(300), ms(150)));
        assert!(SwimHealth::ran_late(ms(451), ms(300), ms(150)));
    }

    #[test]
    fn only_a_watched_origin_is_stamped_and_never_backwards() {
        let h = SwimHealth::new();
        let t0 = crate::sim_seam::mono_instant();
        h.note_frame_at(7, t0);
        assert!(!h.is_watched(7), "a frame never creates a watch");
        h.sync_watch(&[7]);
        assert_eq!(h.last_heard(7), None);
        let t1 = t0 + Duration::from_secs(1);
        h.note_frame_at(7, t1);
        h.note_frame_at(7, t0);
        assert_eq!(h.last_heard(7), Some(t1));
        h.sync_watch(&[]);
        assert!(!h.is_watched(7));
    }

    /// A first frame read within the stamp grain of the base still stamps (#936, round 3: the grain
    /// test alone skipped it, and `a_replayed_duplicate_stamps_no_one` timed out on the tls line).
    #[test]
    fn a_first_frame_right_after_the_base_is_stamped() {
        let h = SwimHealth::new();
        h.sync_watch(&[5]);
        h.note_frame_at(5, h.base + Duration::from_micros(10));
        assert!(h.last_heard(5).is_some());
    }

    #[test]
    fn heard_within_needs_a_frame_after_the_suspicion_and_inside_the_window() {
        let h = SwimHealth::new();
        let t0 = crate::sim_seam::mono_instant();
        let s = Duration::from_secs;
        h.sync_watch(&[9]);
        assert!(!h.heard_within(9, &t0, &(t0 + s(1)), s(4)), "nothing read");
        h.note_frame_at(9, t0 + s(2));
        assert!(h.heard_within(9, &t0, &(t0 + s(5)), s(4)));
        assert!(!h.heard_within(9, &t0, &(t0 + s(6)), s(4)), "the frame is a window old");
        assert!(!h.heard_within(9, &(t0 + s(3)), &(t0 + s(5)), s(4)), "the frame predates the suspicion");
    }
}
