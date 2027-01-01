//! **The time a node decides by**: whether a grant has ended, a checkpoint is too old, a call was asked too long ago.
//!
//! It is this node's own. The stamps of other nodes do not enter: a member chooses what it stamps, and could otherwise end another node's
//! mandates early and have its grants last longer. For the order of writes there is [`Hlc`](crate::hlc::Hlc), which follows them.
//!
//! [`Moment`] holds three answers to "what time is it", from one reading of the wall clock:
//!
//! - **`ended_ms`, for what ends**: the highest wall time this node has read. A clock that is set back brings nothing back that had ended.
//!   When the wall clock is behind by more than [`FOLLOWS_DOWN_MS`] the reading follows it, for then it was ahead by a fault and would end
//!   everything until time caught up: it is said in the log and counted ([`DecisionClock::set_back`]).
//! - **`wall_ms`, for what begins and for what this node issues**: the wall clock as it is. What is issued by a reading that stands ahead would
//!   last longer by as much.
//! - **`forget_ms`, for what may be forgotten**: as `ended_ms`, but a leap forward of more than [`FOLLOWS_DOWN_MS`] is believed only when the
//!   clock has gone on for that long after it. A clock that is wrong for a moment must not take with it the memory of what was used or revoked.
//!   A table that refuses when it is full must not wait for that: [`Moment::may_forget`] lets go of what came after the leap as it ends.
//!
//! **What it rests on:** the node's own clock. One that is slow by *d* lets things end *d* late. One that is set back while the node is down is
//! known only by what the node's journals hold ([`DecisionClock::was`]).

use std::sync::atomic::{AtomicU64, Ordering};

/// How far the wall clock must be behind the highest reading for that to follow it. Above the longest life of a grant (an hour) and the time its use
/// is remembered past that.
pub const FOLLOWS_DOWN_MS: u64 = 2 * 60 * 60 * 1_000;

/// One reading of the clock, for each of the three things it is asked. From a bare number all three are that number.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Moment {
    /// What ends at or before this has ended.
    pub ended_ms: u64,
    /// The wall clock: what begins later than this has not begun, and what is issued now is dated so.
    pub wall_ms: u64,
    /// What has ended by this may be forgotten.
    pub forget_ms: u64,
    /// The time the clock leapt to, while that is not believed yet; else `u64::MAX`.
    pub leapt_ms: u64,
    /// Between two leaps, neither believed yet: from where the first came to, up to the reading before the second. Else nothing.
    pub between_ms: (u64, u64),
}

impl From<u64> for Moment {
    fn from(ms: u64) -> Self {
        Self { ended_ms: ms, wall_ms: ms, forget_ms: ms, leapt_ms: u64::MAX, between_ms: (u64::MAX, 0) }
    }
}

impl Moment {
    /// **May what ends at `until_ms` be forgotten**, of things that last no longer than [`FOLLOWS_DOWN_MS`]? What had ended before a leap; and what ends after
    /// the time the clock leapt to, and has by now. That came after the leap: what was there before ends before that time, for it lasts no longer than
    /// the leap is wide. So what came before a clock went wrong is kept until the leap is believed, and what comes after goes as it ends.
    ///
    /// Not for what may last longer, a grant signed for a day: it can have been there before, and end after. The settings that could make a call's records or
    /// an exchanged token last longer, `max_drain_secs` and `max_clock_drift_ms`, are bounded for this (`GossipConfig::validate`).
    pub fn may_forget(self, until_ms: u64) -> bool {
        until_ms <= self.forget_ms || self.since_leap().iter().any(|(from, to)| (from..=to).contains(&&until_ms))
    }

    /// The ends, from and to, of what came after a leap that is not believed and may be forgotten. After a second leap the first goes on for what had ended
    /// before the second; what ends in the gap between is kept, for that leap may be the wrong one.
    pub fn since_leap(self) -> [(u64, u64); 2] {
        [self.between_ms, (self.leapt_ms, self.ended_ms)]
    }

    /// Is the time the clock shows believed? For what is not forgotten at a time of its own.
    pub fn is_believed(self) -> bool {
        self.leapt_ms == u64::MAX
    }

    /// Each reading `ms` earlier: for what is dated by its beginning, and ends `ms` after it.
    pub fn back(self, ms: u64) -> Self {
        let back = |at: u64| if at == u64::MAX { at } else { at.saturating_sub(ms) };
        Self { ended_ms: back(self.ended_ms), wall_ms: back(self.wall_ms), forget_ms: back(self.forget_ms), leapt_ms: back(self.leapt_ms), between_ms: (back(self.between_ms.0), back(self.between_ms.1)) }
    }

    /// The same moment for a reader that lets things begin `skew_ms` early, as two clocks may differ.
    pub fn allowing(self, skew_ms: u64) -> Self {
        Self { wall_ms: self.wall_ms.saturating_add(skew_ms), ..self }
    }
}

/// See the [module](self). Lock-free: each field is written with one atomic step, and a reader that meets two steps of another reads either the time
/// before or after it.
#[derive(Debug)]
pub struct DecisionClock {
    /// The highest wall time read.
    highest: AtomicU64,
    /// While a leap forward is not believed yet: the time it came to, else `0`; and the highest reading before it.
    leapt_to: AtomicU64,
    before_leap: AtomicU64,
    /// Of several leaps, none of them believed yet: where the first came to, and the highest reading before the second, `0` while there is one.
    first_leapt_to: AtomicU64,
    before_second: AtomicU64,
    set_back: AtomicU64,
}

impl DecisionClock {
    /// A clock that has read `wall_ms`.
    pub fn new(wall_ms: u64) -> Self {
        Self { highest: AtomicU64::new(wall_ms), leapt_to: AtomicU64::new(0), before_leap: AtomicU64::new(0), first_leapt_to: AtomicU64::new(0), before_second: AtomicU64::new(0), set_back: AtomicU64::new(0) }
    }

    /// The moment at which the wall clock says `wall_ms`.
    pub fn at(&self, wall_ms: u64) -> Moment {
        let held = self.highest.load(Ordering::Acquire);
        if held > wall_ms.saturating_add(FOLLOWS_DOWN_MS) {
            // One of those that see it counts it.
            if self.highest.compare_exchange(held, wall_ms, Ordering::AcqRel, Ordering::Acquire).is_ok() {
                self.leapt_to.store(0, Ordering::Release);
                self.went_back(held - wall_ms);
            }
            return wall_ms.into();
        }
        if wall_ms > held.saturating_add(FOLLOWS_DOWN_MS) {
            self.leap(held, wall_ms);
        }
        let ended_ms = self.highest.fetch_max(wall_ms, Ordering::AcqRel).max(wall_ms);
        match self.unbelieved(ended_ms) {
            None => Moment { ended_ms, wall_ms, ..ended_ms.into() },
            Some((forget_ms, leapt_ms, between_ms)) => Moment { ended_ms, wall_ms, forget_ms, leapt_ms, between_ms },
        }
    }

    /// The reading went from `before` to `to` at once. A second leap while the first is not believed keeps the time before the first.
    fn leap(&self, before: u64, to: u64) {
        if self.leapt_to.load(Ordering::Acquire) == 0 {
            self.before_leap.store(before, Ordering::Release);
            self.first_leapt_to.store(to, Ordering::Release);
            self.before_second.store(0, Ordering::Release);
        } else if to != self.leapt_to.load(Ordering::Acquire) {
            let _ = self.before_second.compare_exchange(0, before, Ordering::AcqRel, Ordering::Acquire);
        }
        self.leapt_to.store(to, Ordering::Release);
    }

    /// While a leap is not believed: the time before it, the time the last one came to, and what lies between two.
    fn unbelieved(&self, ended_ms: u64) -> Option<(u64, u64, (u64, u64))> {
        let leapt_to = self.leapt_to.load(Ordering::Acquire);
        if leapt_to == 0 {
            return None;
        }
        if ended_ms >= leapt_to.saturating_add(FOLLOWS_DOWN_MS) {
            let _ = self.leapt_to.compare_exchange(leapt_to, 0, Ordering::AcqRel, Ordering::Acquire);
            return None;
        }
        let between = match self.before_second.load(Ordering::Acquire) {
            0 => (u64::MAX, 0),
            before_second => (self.first_leapt_to.load(Ordering::Acquire), before_second),
        };
        Some((self.before_leap.load(Ordering::Acquire), leapt_to, between))
    }

    /// **At the start: this node had read `readings` before it went down**, as its journals say. Called once, before anything is judged. The newest
    /// counts that the wall clock can be behind of; one later than that was written by a clock that was wrong then, or this one is wrong now, which is
    /// said and counted as a clock that went back is. A node that was away for long forgets nothing for a while: it cannot tell that from a clock
    /// that leapt.
    pub fn was(&self, readings: impl IntoIterator<Item = u64>) {
        let now = self.highest.load(Ordering::Acquire);
        let (mut times, beyond): (Vec<u64>, Vec<u64>) = readings.into_iter().partition(|ms| *ms <= now.saturating_add(FOLLOWS_DOWN_MS));
        if let Some(ms) = beyond.iter().max() {
            self.went_back(ms - now);
        }
        if times.is_empty() {
            return;
        }
        // The leap may be before this start, and what was written since be dated after it: the first one that the time since does not bear out.
        times.push(now);
        times.sort_unstable();
        let newest = times[times.len() - 1];
        if let Some(pair) = times.windows(2).find(|p| p[1] - p[0] > FOLLOWS_DOWN_MS && newest < p[1].saturating_add(FOLLOWS_DOWN_MS)) {
            self.leap(pair[0], pair[1]);
        }
        self.highest.fetch_max(newest, Ordering::AcqRel);
    }

    fn went_back(&self, back_ms: u64) {
        self.set_back.fetch_add(1, Ordering::Relaxed);
        tracing::warn!(
            back_ms,
            "this node's clock is more than two hours behind what it was: what has ended is judged by it again from here. Either it was wrong before, or \
             it is wrong now, and then grants that had ended count again (check NTP on this node)"
        );
    }

    /// How often the reading followed the wall clock down.
    pub fn set_back(&self) -> u64 {
        self.set_back.load(Ordering::Relaxed)
    }
}

/// For tests of what fills up: the clocks of a node that starts after a day of silence, and of one whose clock leaps by a day while it runs; each with the
/// time its next two hours begin at.
#[cfg(any(test, feature = "test-support"))]
#[doc(hidden)]
pub fn after_a_silent_day_and_after_a_leap() -> [(DecisionClock, u64); 2] {
    const T: u64 = 1_800_000_000_000;
    const DAY: u64 = 86_400_000;
    let silent = DecisionClock::new(T + DAY);
    silent.was([T]);
    let leapt = DecisionClock::new(T);
    let _ = leapt.at(T + DAY);
    [(silent, T + DAY), (leapt, T + DAY)]
}

#[cfg(test)]
mod tests {
    use super::*;

    const T: u64 = 1_800_000_000_000;
    const MIN: u64 = 60_000;
    const DAY: u64 = 24 * 60 * MIN;

    /// A clock set back by up to two hours: what had ended has ended, and what is issued is dated by the clock as it is.
    #[test]
    fn a_clock_set_back_brings_nothing_back() {
        let c = DecisionClock::new(T);
        assert_eq!(c.at(T + MIN), (T + MIN).into());
        for back in [1, MIN, FOLLOWS_DOWN_MS] {
            assert_eq!(c.at(T + MIN - back), Moment { ended_ms: T + MIN, wall_ms: T + MIN - back, forget_ms: T + MIN, leapt_ms: u64::MAX, between_ms: (u64::MAX, 0) }, "{back}");
        }
        assert_eq!(c.set_back(), 0);
        assert_eq!(c.at(T + 2 * MIN), (T + 2 * MIN).into(), "time has caught up");
    }

    /// A clock that is a day ahead for a moment: everything ends in that moment, nothing may be forgotten in it, and after it all is as before.
    #[test]
    fn a_clock_that_is_ahead_for_a_moment_leaves_no_trace_but_a_count() {
        let c = DecisionClock::new(T);
        assert_eq!(c.at(T + DAY), Moment { ended_ms: T + DAY, wall_ms: T + DAY, forget_ms: T, leapt_ms: T + DAY, between_ms: (u64::MAX, 0) });
        assert_eq!(c.at(T + DAY + 1), Moment { ended_ms: T + DAY + 1, wall_ms: T + DAY + 1, forget_ms: T, leapt_ms: T + DAY, between_ms: (u64::MAX, 0) });
        assert_eq!(c.at(T + 2), (T + 2).into());
        assert_eq!(c.set_back(), 1);
        assert_eq!(c.at(T + 3), (T + 3).into());
        assert_eq!(c.set_back(), 1, "once for each time");
    }

    /// A leap that stays is believed after two hours. Another one in between starts the wait again, from the time before the first.
    #[test]
    fn a_leap_that_stays_is_believed_after_a_while() {
        let c = DecisionClock::new(T);
        let forget = |ms: u64| c.at(ms).forget_ms;
        assert_eq!(forget(T + DAY), T);
        assert_eq!(forget(T + DAY + FOLLOWS_DOWN_MS - 1), T);
        assert_eq!(forget(T + 3 * DAY), T, "a second leap");
        assert_eq!(forget(T + 3 * DAY + FOLLOWS_DOWN_MS - 1), T);
        assert_eq!(forget(T + 3 * DAY + FOLLOWS_DOWN_MS), T + 3 * DAY + FOLLOWS_DOWN_MS);
        assert_eq!(c.at(T + 3 * DAY + FOLLOWS_DOWN_MS + 1), (T + 3 * DAY + FOLLOWS_DOWN_MS + 1).into());
    }

    /// **While a leap is not believed, what came after it goes as it ends, and what was there before stays.** Also after a second leap.
    #[test]
    fn what_came_after_a_leap_is_forgotten_as_it_ends() {
        let c = DecisionClock::new(T);
        let _ = c.at(T + DAY);
        let now = c.at(T + DAY + 10 * MIN);
        let gone = |ends: [u64; 6]| ends.map(|until| now.may_forget(until));
        assert_eq!(gone([T, T + 1, T + 62 * MIN, T + DAY, T + DAY + 10 * MIN, T + DAY + 10 * MIN + 1]), [true, false, false, true, true, false]);
        let _ = c.at(T + 3 * DAY);
        let now = c.at(T + 3 * DAY + MIN);
        // Before the first; after it, and over before the second; running when the second came; after it.
        assert_eq!([T + 62 * MIN, T + DAY + 9 * MIN, T + DAY + 30 * MIN, T + 3 * DAY + 1].map(|until| now.may_forget(until)), [false, true, false, true]);
        let back = now.back(MIN);
        assert_eq!((back.may_forget(T - MIN), back.may_forget(T), back.may_forget(T + 3 * DAY), back.may_forget(T + 3 * DAY + 1)), (true, false, true, false));
        assert!(Moment::from(T).back(MIN).is_believed() && !now.is_believed());
    }

    /// What the journals say at the start: the newest time counts, whatever the order, and one that was written long ago holds back forgetting alone. A time
    /// that lies too far ahead of the clock is passed over for the newest that does not, and said.
    #[test]
    fn a_start_goes_on_from_what_the_journals_say() {
        let started = |journals: &[u64]| {
            let c = DecisionClock::new(T);
            c.was(journals.iter().copied());
            (c.at(T), c.set_back())
        };
        for journals in [[T + MIN, T - MIN], [T - MIN, T + MIN]] {
            assert_eq!(started(&journals), (Moment { ended_ms: T + MIN, wall_ms: T, forget_ms: T + MIN, leapt_ms: u64::MAX, between_ms: (u64::MAX, 0) }, 0), "{journals:?}");
        }
        for journals in [[T - DAY, T - 2 * DAY], [T - 2 * DAY, T - DAY]] {
            assert_eq!(started(&journals), (Moment { ended_ms: T, wall_ms: T, forget_ms: T - DAY, leapt_ms: T, between_ms: (u64::MAX, 0) }, 0), "{journals:?}");
        }
        assert_eq!(started(&[]), (T.into(), 0));
        // Off for a week: it starts by its own clock and not by the time it went down, and has all it remembered.
        assert_eq!(started(&[T - 7 * DAY]), (Moment { ended_ms: T, wall_ms: T, forget_ms: T - 7 * DAY, leapt_ms: T, between_ms: (u64::MAX, 0) }, 0));
        // It leapt before this start, and went on for a while; then for long enough.
        assert_eq!(started(&[T - DAY, T - MIN]), (Moment { ended_ms: T, wall_ms: T, forget_ms: T - DAY, leapt_ms: T - MIN, between_ms: (u64::MAX, 0) }, 0));
        assert_eq!(started(&[T - DAY, T - 3 * 60 * MIN, T - MIN]).0.forget_ms, T - 3 * 60 * MIN, "another stretch of silence is as good as a leap");
        assert_eq!(started(&[T - DAY, T - 120 * MIN, T - MIN]), (T.into(), 0));
        assert_eq!(started(&[T + MIN, T + DAY]), (Moment { ended_ms: T + MIN, wall_ms: T, forget_ms: T + MIN, leapt_ms: u64::MAX, between_ms: (u64::MAX, 0) }, 1), "one entry by a clock that was wrong");
        assert_eq!(started(&[T + DAY, T + 2 * DAY]), (T.into(), 1));
    }
}
