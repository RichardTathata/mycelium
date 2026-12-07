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
//!   saw this node run late — its tick fired more than half a probe timeout after it was due, a probe's
//!   timeout fired that late, an ack arrived for a probe that had already timed out, or the node had to
//!   refute a rumour about itself — and down one otherwise. The probe timeout and the suspicion timeout
//!   are both multiplied by `1 + score` ([`SwimHealth::multiplier`]), so at most by
//!   [`LOCAL_HEALTH_MAX_MULTIPLIER`].
//! - **Liveness from traffic.** While a member is `Suspect` here, its node-id hash is *watched*: each
//!   frame the connection read loop decodes from that origin stamps the time it was read
//!   ([`SwimHealth::note_frame`]). A suspect is not promoted to `Dead` while such a frame was read
//!   after the suspicion began and within the last (stretched) suspicion timeout.
//!
//! # What it does not change
//!
//! Nothing is carved out of eviction. A member declared `Dead` still loses its data writer and its
//! control lane together (B1's M3), a removed member is still dropped at the connection (C5), and a
//! `Dead` fact gossiped by another member is still applied: this node discounts only its *own*
//! evidence. A suspicion is refuted only by the suspect (a higher incarnation), as SWIM says; traffic
//! holds the promotion back, it does not clear the suspicion.
//!
//! # The bound
//!
//! A suspect is promoted at the first prober round at which both the suspicion and the last frame
//! read from it are at least `swim_suspicion_timeout_ms × multiplier` old. With the multiplier capped
//! at [`LOCAL_HEALTH_MAX_MULTIPLIER`], a peer that is really gone is declared `Dead` no later than
//! `T_s × 4 + P + 2 × T_p × 4` after the later of the suspicion's start and the last frame read from
//! it (`T_s` the suspicion timeout, `T_p` the probe timeout, `P` the protocol period; the last two
//! terms are one round: its tick, a direct probe and an indirect one, all stretched) — 18.9 s at the
//! defaults (4 000, 300 and 500 ms), against 5.1 s at a multiplier of 1. A node whose rounds run on
//! time has a score of 0 and detects exactly as before. **Assumed:** the observer's runtime runs its
//! timers at all; a round that is itself starved is late by however long the starvation lasts.
//!
//! # Concurrency
//!
//! No lock: the score and counters are atomics, the watch a `papaya` map updated by retry-safe
//! `compute` closures (see the wiki's lock-free page). [`SwimHealth::sync_watch`] is called with the
//! SWIM membership mutex held, so the watched set is never written from two stale snapshots at once;
//! [`SwimHealth::note_frame`] only ever updates a key that is present, never inserts one.

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::time::Duration;

/// The highest local health score. Lifeguard's default is 8; Mycelium caps lower so that the
/// detection time of a peer that is really gone stays within the stated bound (module doc).
pub const LOCAL_HEALTH_MAX_SCORE: u32 = 3;

/// The most the probe and suspicion timeouts are stretched: `1 + LOCAL_HEALTH_MAX_SCORE`.
pub const LOCAL_HEALTH_MAX_MULTIPLIER: u32 = 1 + LOCAL_HEALTH_MAX_SCORE;

/// A node's view of its own health as a SWIM observer, and the evidence of life it holds for the
/// members it suspects. One per node, shared by the SWIM tasks and the connection read loop
/// ([`crate::context::CoreCtx::swim_health`]).
#[derive(Debug, Default)]
pub struct SwimHealth {
    score: AtomicU32,
    /// Set when this node saw itself late outside the prober's own round — an ack for a probe that
    /// had already timed out, a refutation of a rumour about itself — and taken by the next
    /// [`Self::settle_round`].
    late_since_round: AtomicBool,
    /// Suspects' node-id hashes → when a frame from that origin was last read since the watch began
    /// (`None`: none yet).
    watched: papaya::HashMap<u64, Option<std::time::Instant>>,
    /// How many origins are watched, written by [`Self::sync_watch`] alone, so the read loop's check
    /// for "nothing suspected" is one relaxed load. A frame read in the instant a first suspect is
    /// added may miss its stamp; the next frame takes it.
    watching: AtomicUsize,
    held_by_traffic: AtomicU64,
}

impl SwimHealth {
    pub fn new() -> Self {
        Self::default()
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

    /// A frame from the node whose id hash is `origin` was just read. Cheap when nothing is
    /// suspected (one relaxed load); otherwise one `papaya` update of a key that is present.
    pub fn note_frame(&self, origin: u64) {
        if self.watching.load(Ordering::Relaxed) == 0 {
            return;
        }
        self.note_frame_at(origin, crate::sim_seam::mono_instant());
    }

    /// [`Self::note_frame`] at a given instant.
    pub fn note_frame_at(&self, origin: u64, at: std::time::Instant) {
        // Retry-safe: `at` is captured by value. Only a watched key is updated (never inserted, so a
        // frame from a member that is not suspected costs nothing and the map stays bounded by the
        // suspects), and never moved backwards by a racing older stamp.
        let _ = self.watched.pin().compute(origin, |e| match e {
            Some((_, Some(cur))) if !crate::sim_seam::mono_before(cur, &at) => papaya::Operation::Abort(()),
            Some(_) => papaya::Operation::Insert(Some(at)),
            None => papaya::Operation::Abort(()),
        });
    }

    /// Whether any member is suspected here, so a frame may be worth stamping (one relaxed load).
    pub fn is_watching(&self) -> bool {
        self.watching.load(Ordering::Relaxed) != 0
    }

    /// Whether `origin` is watched (a suspect here).
    pub fn is_watched(&self, origin: u64) -> bool {
        self.watched.pin().contains_key(&origin)
    }

    /// When a frame from `origin` was last read since its watch began.
    pub fn last_heard(&self, origin: u64) -> Option<std::time::Instant> {
        self.watched.pin().get(&origin).copied().flatten()
    }

    /// Make the watched set the given suspects' hashes: a new suspect is watched with no frame yet,
    /// a member no longer suspected stops being watched. **Call with the membership mutex held**, so
    /// two callers never apply two stale snapshots in turn.
    pub fn sync_watch(&self, suspects: &[u64]) {
        let map = self.watched.pin();
        for h in suspects {
            map.get_or_insert(*h, None);
        }
        let gone: Vec<u64> = map.iter().map(|(k, _)| *k).filter(|k| !suspects.contains(k)).collect();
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
