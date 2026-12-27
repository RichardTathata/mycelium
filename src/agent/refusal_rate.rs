//! **How many refusals of one presenter this node records** (#1079). Nothing runs on a refusal, so its record can be left out; a
//! presenter that is refused without end would otherwise fill the evidence journal and the audit chain, a synced write and a
//! gossiped reference for each.
//!
//! **The presenter is who sent the request**: the caller, or the relay that carried a signed decision, and never the decider the
//! decision names. Each has a budget for a minute at each point (`point_of`: all doors of a gateway are one). The first refusal
//! past it is recorded with a line that says so; the others are counted here, by presenter, and the next one recorded says how many
//! were left out. So a flood cannot hide who made it.
//!
//! **Bounded:** [`MAX_PRESENTERS`] are told apart. Past that, new ones share one budget, so inventing names buys no room; a presenter
//! that has a place keeps it, and its budget, whatever the others do.
use std::collections::HashMap;
use std::sync::Mutex;

/// The minute a budget is for.
pub(crate) const WINDOW_MS: u64 = 60_000;
/// How many presenters have a budget of their own.
pub(crate) const MAX_PRESENTERS: usize = 4_096;
/// How long a presenter whose refusals were left out keeps its place, and the count, after its last one.
const KEPT_MS: u64 = 86_400_000;
/// What stands for the presenters past [`MAX_PRESENTERS`].
const OTHERS: &str = "others";

/// Refusals answered and not recorded.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct LeftOut {
    /// Past the presenter's budget.
    pub rate: u64,
    /// As many refusals as may wait for the journal's disk already did.
    pub queue_room: u64,
}

impl LeftOut {
    fn all(&self) -> u64 {
        self.rate + self.queue_room
    }
    fn and(self, other: Self) -> Self {
        Self { rate: self.rate + other.rate, queue_room: self.queue_room + other.queue_room }
    }
}

/// A presenter whose refusals this node has left out of its records, and how many, since the node started
/// ([`GossipAgent::evidence_refusals_not_recorded`](crate::GossipAgent::evidence_refusals_not_recorded)).
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
#[non_exhaustive]
pub struct RefusalsNotRecorded {
    /// Where it was refused: `gateway`, or `provider`.
    pub point: String,
    /// Who sent the requests; `None` for the ones past the number this node tells apart, together.
    pub presenter: Option<String>,
    /// Past the presenter's budget for a minute.
    pub rate: u64,
    /// With as many refusals waiting for the journal's disk as may.
    pub queue_room: u64,
    /// When the last one was left out, ms since the epoch.
    pub last_ms: u64,
}

#[derive(Default)]
struct Presenter {
    window: u64,
    refused: u64,
    /// Left out and not yet said in a record.
    unsaid: LeftOut,
    ever: LeftOut,
    last_ms: u64,
}

impl Presenter {
    fn leave_out(&mut self, one: LeftOut, now: u64) {
        (self.unsaid, self.ever, self.last_ms) = (self.unsaid.and(one), self.ever.and(one), now);
    }
    fn may_go(&self, now: u64) -> bool {
        now >= self.window.saturating_add(WINDOW_MS) && (self.ever.all() == 0 || now >= self.last_ms.saturating_add(KEPT_MS))
    }
}

#[derive(Default)]
struct Presenters {
    by: HashMap<(String, String), Presenter>,
    others: Presenter,
    /// No look for places that may go before this: under a flood of names each look would cost the whole table.
    next_look: u64,
}

impl Presenters {
    /// The entry of `presenter` at `point`, and the name it goes by in a record.
    fn of(&mut self, point: &str, presenter: &str, now: u64) -> (&mut Presenter, String) {
        let key = (point.to_string(), presenter.to_string());
        if !self.by.contains_key(&key) && self.by.len() >= MAX_PRESENTERS {
            if now >= self.next_look {
                self.by.retain(|_, p| !p.may_go(now));
                self.next_look = now.saturating_add(WINDOW_MS);
            }
            if self.by.len() >= MAX_PRESENTERS {
                return (&mut self.others, format!("callers past the {MAX_PRESENTERS} this node tells apart"));
            }
        }
        (self.by.entry(key).or_default(), presenter.to_string())
    }
}

/// What to do with a refusal's record.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Refused {
    /// Record it, with these lines beside what was checked. `said`: what they tell, to be told again if it finds no room.
    Record { lines: Vec<String>, said: LeftOut },
    /// Past the budget: it is counted.
    Count,
}

/// Every presenter's budget. One leaf lock, never held across an await.
#[derive(Default)]
pub(crate) struct RefusalRate {
    presenters: Mutex<Presenters>,
    past_budget: std::sync::atomic::AtomicU64,
}

impl RefusalRate {
    fn lock(&self) -> std::sync::MutexGuard<'_, Presenters> {
        self.presenters.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// A refusal of `presenter` at `point`; `budget` for a minute, `None` for no bound.
    pub(crate) fn refused(&self, point: &str, presenter: &str, budget: Option<u64>, now: u64) -> Refused {
        let mut all = self.lock();
        let (p, who) = all.of(point, presenter, now);
        if now >= p.window.saturating_add(WINDOW_MS) {
            (p.window, p.refused) = (now, 0);
        }
        p.refused += 1;
        if budget.is_some_and(|b| p.refused > b + 1) {
            p.leave_out(LeftOut { rate: 1, queue_room: 0 }, now);
            self.past_budget.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            return Refused::Count;
        }
        let mut lines = Vec::new();
        let said = std::mem::take(&mut p.unsaid);
        if said.all() > 0 {
            lines.push(format!(
                "refusals of {who} at {point} answered and not recorded since its last record: {} past its budget, {} without room in the journal's queue",
                said.rate, said.queue_room
            ));
        }
        if budget == Some(p.refused - 1) {
            lines.push(format!("{who} was refused more than {} times in a minute at {point}: the next ones in it are answered and counted, not recorded", p.refused - 1));
        }
        Refused::Record { lines, said }
    }

    /// The refusal just let through found no room in the journal: it is left out, and what its record would have said is still to say.
    pub(crate) fn no_room(&self, point: &str, presenter: &str, said: LeftOut, now: u64) {
        let mut all = self.lock();
        let (p, _) = all.of(point, presenter, now);
        p.leave_out(LeftOut { rate: 0, queue_room: 1 }, now);
        p.unsaid = p.unsaid.and(said);
    }

    /// Every presenter with refusals left out, the most first.
    pub(crate) fn left_out(&self) -> Vec<RefusalsNotRecorded> {
        let all = self.lock();
        let of = |(point, presenter): (&str, Option<&str>), p: &Presenter| RefusalsNotRecorded {
            point: point.into(), presenter: presenter.map(Into::into), rate: p.ever.rate, queue_room: p.ever.queue_room, last_ms: p.last_ms,
        };
        let mut out: Vec<_> = all.by.iter().filter(|(_, p)| p.ever.all() > 0).map(|((at, who), p)| of((at, Some(who)), p)).collect();
        out.extend((all.others.ever.all() > 0).then(|| of((OTHERS, None), &all.others)));
        drop(all);
        out.sort_by(|a, b| (b.rate + b.queue_room).cmp(&(a.rate + a.queue_room)).then_with(|| (&a.point, &a.presenter).cmp(&(&b.point, &b.presenter))));
        out
    }

    /// How many were left out past a budget since the node started, whoever they were of.
    pub(crate) fn past_budget(&self) -> u64 {
        self.past_budget.load(std::sync::atomic::Ordering::Relaxed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const T: u64 = 1_800_000_000_000;

    fn recorded(r: &RefusalRate, who: &str, n: usize, now: u64) -> usize {
        (0..n).filter(|_| r.refused("gateway", who, Some(5), now) != Refused::Count).count()
    }
    fn lines(r: Refused) -> Vec<String> {
        match r {
            Refused::Record { lines, .. } => lines,
            Refused::Count => vec!["counted".into()],
        }
    }

    /// A presenter's budget is a minute's, its first refusal past it is recorded with a line that says so, and the first of the next
    /// minute says how many were left out. Each presenter and each point has its own.
    #[test]
    fn a_presenter_has_a_budget_and_what_is_left_out_is_said() {
        let r = RefusalRate::default();
        for _ in 0..5 {
            assert_eq!(lines(r.refused("gateway", "a", Some(5), T)), Vec::<String>::new());
        }
        let sixth = lines(r.refused("gateway", "a", Some(5), T));
        assert!(sixth.len() == 1 && sixth[0].contains("a was refused more than 5 times in a minute at gateway"), "{sixth:?}");
        assert_eq!(recorded(&r, "a", 100, T + 59_999), 0);
        assert_eq!((recorded(&r, "b", 3, T), lines(r.refused("provider", "a", Some(5), T))), (3, vec![]), "another presenter, another point");
        let next = lines(r.refused("gateway", "a", Some(5), T + 60_000));
        assert!(next.len() == 1 && next[0].contains("not recorded since its last record: 100 past its budget, 0 without room"), "{next:?}");
        assert_eq!(lines(r.refused("gateway", "a", Some(5), T + 60_000)), Vec::<String>::new(), "said once");
        assert_eq!(r.past_budget(), 100);
        let who = r.left_out();
        assert_eq!((who.len(), who[0].presenter.as_deref(), who[0].rate, who[0].last_ms), (1, Some("a"), 100, T + 59_999), "and still counted");
        let free = RefusalRate::default();
        assert!((0..10_000).all(|_| free.refused("gateway", "a", None, T) == Refused::Record { lines: vec![], said: LeftOut::default() }), "no budget, no bound");
    }

    /// What a record would have said is said by the next one when it finds no room itself.
    #[test]
    fn a_record_without_room_loses_nothing_it_would_have_said() {
        let r = RefusalRate::default();
        recorded(&r, "a", 16, T);
        let Refused::Record { said, .. } = r.refused("gateway", "a", Some(5), T + 60_000) else { panic!("a new minute") };
        assert_eq!(said, LeftOut { rate: 10, queue_room: 0 });
        r.no_room("gateway", "a", said, T + 60_000);
        let next = lines(r.refused("gateway", "a", Some(5), T + 60_001));
        assert!(next[0].contains("10 past its budget, 1 without room"), "{next:?}");
        assert_eq!((r.left_out()[0].rate, r.left_out()[0].queue_room), (10, 1));
    }

    /// **New names buy no room.** With every place taken, those that come after share one budget, and one that has a place keeps
    /// its own. Places are free again once their minute is over; one with refusals left out is kept for a day, so that its count is.
    #[test]
    fn names_past_the_table_share_one_budget() {
        let r = RefusalRate::default();
        assert_eq!(recorded(&r, "kept", 8, T), 6);
        for i in 1..MAX_PRESENTERS {
            assert_eq!(recorded(&r, &format!("n{i}"), 1, T), 1);
        }
        let more: usize = (0..1_000).map(|i| recorded(&r, &format!("more{i}"), 1, T)).sum();
        assert_eq!(more, 6, "a thousand more names, one budget");
        assert_eq!(recorded(&r, "n1", 8, T), 5, "it had one of its six, and keeps the others");
        let who = r.left_out();
        assert_eq!((who[0].presenter.as_deref(), who[0].rate), (None, 994));
        let later = T + WINDOW_MS;
        assert_eq!(recorded(&r, "late", 7, later), 6, "their minute is over");
        assert!(r.lock().by.len() < 10);
        assert!(r.left_out().iter().any(|p| p.presenter.as_deref() == Some("kept") && p.rate == 2), "its count is kept");
    }
}
