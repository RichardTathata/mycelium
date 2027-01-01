//! **How many refusals of one presenter this node records** (#1079). Nothing runs on a refusal, so its record can be left out; a
//! presenter that is refused without end would otherwise fill the evidence journal and the audit chain, a synced write and a
//! gossiped reference for each.
//!
//! **The presenter is who sent the request**: the caller, or the relay that carried a signed decision, and never the decider the
//! decision names. Each has a budget for a minute at a gateway, all its doors together. The first refusal
//! past it is recorded with a line that says so; the others are counted here, by presenter, and the next one recorded says how many
//! were left out. So a flood cannot hide who made it, while this node runs: the counts are in memory.
//!
//! **Bounded:** [`MAX_PRESENTERS`] are told apart. Past that, new ones share one budget, so inventing names buys no room. A presenter
//! that has a place keeps it, and its budget, for its minute, and for a day after refusals of its were left out.
//!
//! **A provider's refusals have no budget and a table of their own**, for those left out for want of room: the names there are the word of
//! the gateway that sent the call, which could otherwise take every place here.
//!
//! Minutes and days are counted on the monotonic clock; a wall clock set back would freeze them.
use std::collections::HashMap;
use std::sync::Mutex;

/// The minute a budget is for.
pub(crate) const WINDOW_MS: u64 = 60_000;
/// How many presenters have a budget of their own.
pub(crate) const MAX_PRESENTERS: usize = 4_096;
/// How long a presenter whose refusals were left out keeps its place, and the count, after its last one.
const KEPT_MS: u64 = 86_400_000;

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
    /// Who sent the requests; `None` for the ones past the number this node tells apart, together. **At `provider` this is what the
    /// gateway that sent the call says**, and any member can be one.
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
    /// When the last one was, on the monotonic clock and as a date.
    last: Now,
}

/// This moment: on the monotonic clock, which every wait here is counted on, and as a date to show.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Now {
    pub mono_ms: u64,
    pub date_ms: u64,
}

impl Now {
    pub(crate) fn read(ctx: &super::TaskCtx) -> Self {
        Self { mono_ms: mycelium_core::sim_seam::mono_now_ns() / 1_000_000, date_ms: ctx.hlc.decision_now_ms() }
    }
}

impl Presenter {
    fn leave_out(&mut self, one: LeftOut, now: Now) {
        (self.unsaid, self.ever, self.last) = (self.unsaid.and(one), self.ever.and(one), now);
    }
    fn may_go(&self, now: u64) -> bool {
        now >= self.window.saturating_add(WINDOW_MS) && (self.ever.all() == 0 || now >= self.last.mono_ms.saturating_add(KEPT_MS))
    }
}

#[derive(Default)]
struct Presenters {
    by: HashMap<String, Presenter>,
    others: Presenter,
    /// No look for places that may go before this: under a flood of names each look would cost the whole table.
    next_look: u64,
}

/// Whose budget and counts a refusal goes to: its presenter's, or the one of all past [`MAX_PRESENTERS`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Entry {
    Own(String),
    Shared,
}

impl Presenters {
    /// The entry of `presenter`, made where there is a place.
    fn of(&mut self, presenter: &str, now: u64) -> Entry {
        if !self.by.contains_key(presenter) {
            if self.by.len() >= MAX_PRESENTERS && now >= self.next_look {
                self.by.retain(|_, p| !p.may_go(now));
                self.next_look = now.saturating_add(WINDOW_MS);
            }
            if self.by.len() >= MAX_PRESENTERS {
                return Entry::Shared;
            }
        }
        self.by.entry(presenter.to_string()).or_default();
        Entry::Own(presenter.to_string())
    }

    /// What `entry` stands for; made again if it has gone meanwhile.
    fn at(&mut self, entry: &Entry) -> &mut Presenter {
        match entry {
            Entry::Own(presenter) => self.by.entry(presenter.clone()).or_default(),
            Entry::Shared => &mut self.others,
        }
    }
}

/// What to do with a refusal's record.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Refused {
    /// Record it, with these lines beside what was checked. `said`: what they tell, to be told again if it finds no room; `entry`: whose.
    Record { lines: Vec<String>, said: LeftOut, entry: Entry },
    /// Past the budget: it is counted.
    Count,
}

/// Every presenter's budget. One leaf lock, never held across an await.
#[derive(Default)]
pub(crate) struct RefusalRate {
    presenters: Mutex<[Presenters; 2]>,
    past_budget: std::sync::atomic::AtomicU64,
}

/// The two tables of [`RefusalRate`], and what each is shown as.
const GATEWAY: usize = 0;
const PROVIDER: usize = 1;
const POINTS: [&str; 2] = ["gateway", "provider"];

impl RefusalRate {
    fn lock(&self) -> std::sync::MutexGuard<'_, [Presenters; 2]> {
        self.presenters.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// A refusal of `presenter` at a gateway; `budget` for a minute, `None` for no bound.
    pub(crate) fn refused(&self, presenter: &str, budget: Option<u64>, now: Now) -> Refused {
        let (mut all, point) = (self.lock(), POINTS[GATEWAY]);
        let entry = all[GATEWAY].of(presenter, now.mono_ms);
        let who = match &entry {
            Entry::Own(presenter) => presenter.clone(),
            Entry::Shared => format!("callers past the {MAX_PRESENTERS} this node tells apart"),
        };
        let p = all[GATEWAY].at(&entry);
        if now.mono_ms >= p.window.saturating_add(WINDOW_MS) {
            (p.window, p.refused) = (now.mono_ms, 0);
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
        Refused::Record { lines, said, entry }
    }

    /// The refusal just let through found no room in the journal: it is left out, and what its record would have said is still to say.
    pub(crate) fn no_room(&self, entry: &Entry, said: LeftOut, now: Now) {
        let mut all = self.lock();
        let p = all[GATEWAY].at(entry);
        p.leave_out(LeftOut { rate: 0, queue_room: 1 }, now);
        p.unsaid = p.unsaid.and(said);
    }

    /// A refusal at the provider's door, whose `presenter` the sending gateway named, found no room.
    pub(crate) fn no_room_at_the_provider(&self, presenter: &str, now: Now) {
        let mut all = self.lock();
        let entry = all[PROVIDER].of(presenter, now.mono_ms);
        all[PROVIDER].at(&entry).leave_out(LeftOut { rate: 0, queue_room: 1 }, now);
    }

    /// Every presenter with refusals left out, the most first.
    pub(crate) fn left_out(&self) -> Vec<RefusalsNotRecorded> {
        let all = self.lock();
        let of = |point: usize, presenter: Option<&String>, p: &Presenter| RefusalsNotRecorded {
            point: POINTS[point].into(), presenter: presenter.cloned(), rate: p.ever.rate, queue_room: p.ever.queue_room, last_ms: p.last.date_ms,
        };
        let mut out = Vec::new();
        for (point, table) in all.iter().enumerate() {
            out.extend(table.by.iter().filter(|(_, p)| p.ever.all() > 0).map(|(who, p)| of(point, Some(who), p)));
            out.extend((table.others.ever.all() > 0).then(|| of(point, None, &table.others)));
        }
        drop(all);
        out.sort_by(|a, b| (b.rate + b.queue_room).cmp(&(a.rate + a.queue_room)).then_with(|| (&a.point, &a.presenter).cmp(&(&b.point, &b.presenter))));
        out
    }

    /// How many were left out past a budget since the node started, whoever they were of.
    pub(crate) fn past_budget(&self) -> u64 {
        self.past_budget.load(std::sync::atomic::Ordering::Relaxed)
    }
}

#[cfg(all(test, feature = "compliance"))]
impl RefusalRate {
    /// As if a minute had passed.
    pub(crate) fn a_minute_later_for_test(&self) {
        // The clock may be younger than a minute, and a window cannot begin before it.
        self.lock()[GATEWAY].by.values_mut().for_each(|p| (p.window, p.refused) = (p.window.saturating_sub(WINDOW_MS), 0));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const T: u64 = 10_000_000;

    /// `mono_ms` on the monotonic clock, at a date that does not matter.
    fn at(mono_ms: u64) -> Now {
        Now { mono_ms, date_ms: 7 }
    }
    fn recorded(r: &RefusalRate, who: &str, n: usize, now: u64) -> usize {
        (0..n).filter(|_| r.refused(who, Some(5), at(now)) != Refused::Count).count()
    }
    fn lines(r: Refused) -> Vec<String> {
        match r {
            Refused::Record { lines, .. } => lines,
            Refused::Count => vec!["counted".into()],
        }
    }

    /// A presenter's budget is a minute's, its first refusal past it is recorded with a line that says so, and the first of the next
    /// minute says how many were left out. Each presenter has its own. The minute is the monotonic clock's: a date that goes back by an
    /// hour changes nothing. Seen failing first on a wall clock: the next minute came an hour later.
    #[test]
    fn a_presenter_has_a_budget_and_what_is_left_out_is_said() {
        let r = RefusalRate::default();
        for _ in 0..5 {
            assert_eq!(lines(r.refused("a", Some(5), at(T))), Vec::<String>::new());
        }
        let sixth = lines(r.refused("a", Some(5), at(T)));
        assert!(sixth.len() == 1 && sixth[0].contains("a was refused more than 5 times in a minute at gateway"), "{sixth:?}");
        assert_eq!(recorded(&r, "a", 99, T + 59_998), 0);
        assert_eq!(r.refused("a", Some(5), Now { mono_ms: T + 59_999, date_ms: 3_600_009 }), Refused::Count);
        assert_eq!(recorded(&r, "b", 3, T), 3, "another presenter");
        let next = lines(r.refused("a", Some(5), Now { mono_ms: T + 60_000, date_ms: 9 }));
        assert!(next.len() == 1 && next[0].contains("not recorded since its last record: 100 past its budget, 0 without room"), "{next:?}");
        assert_eq!(lines(r.refused("a", Some(5), at(T + 60_000))), Vec::<String>::new(), "said once");
        assert_eq!(r.past_budget(), 100);
        let who = r.left_out();
        assert_eq!((who.len(), who[0].presenter.as_deref(), who[0].rate, who[0].last_ms), (1, Some("a"), 100, 3_600_009), "and still counted");
        let free = RefusalRate::default();
        assert!((0..10_000).all(|_| lines(free.refused("a", None, at(T))).is_empty()), "no budget, no bound");
    }

    /// What a record would have said is said by the next one when it finds no room itself, under the name it was counted under: a caller
    /// of the shared budget that has a place of its own by then is not told the others' count.
    #[test]
    fn a_record_without_room_loses_nothing_it_would_have_said() {
        let r = RefusalRate::default();
        recorded(&r, "a", 16, T);
        let Refused::Record { said, entry, .. } = r.refused("a", Some(5), at(T + 60_000)) else { panic!("a new minute") };
        assert_eq!(said, LeftOut { rate: 10, queue_room: 0 });
        r.no_room(&entry, said, at(T + 60_000));
        let next = lines(r.refused("a", Some(5), at(T + 60_001)));
        assert!(next[0].contains("10 past its budget, 1 without room"), "{next:?}");
        assert_eq!((r.left_out()[0].rate, r.left_out()[0].queue_room), (10, 1));

        let full = RefusalRate::default();
        for i in 0..MAX_PRESENTERS {
            recorded(&full, &format!("n{i}"), 1, T);
        }
        recorded(&full, "late", 16, T);
        let Refused::Record { said, entry, .. } = full.refused("late", Some(5), at(T + WINDOW_MS - 1)).or_the_next_minute(&full) else { panic!("recorded") };
        assert_eq!((said.rate, &entry), (11, &Entry::Shared));
        // The others' minute is over, so `late` gets a place; the count stays the shared one's.
        assert_eq!(recorded(&full, "late", 1, T + 2 * WINDOW_MS), 1);
        full.no_room(&entry, said, at(T + 2 * WINDOW_MS));
        assert!(full.left_out().iter().all(|p| p.presenter.is_none()), "{:?}", full.left_out());
    }

    impl Refused {
        /// The shared budget's next minute, with every place still taken.
        fn or_the_next_minute(self, r: &RefusalRate) -> Self {
            assert_eq!(self, Refused::Count);
            r.lock()[GATEWAY].next_look = u64::MAX;
            let next = r.refused("late", Some(5), at(T + WINDOW_MS));
            r.lock()[GATEWAY].next_look = 0;
            next
        }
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
        assert!(r.lock()[GATEWAY].by.len() < 10);
        assert!(r.left_out().iter().any(|p| p.presenter.as_deref() == Some("kept") && p.rate == 2), "its count is kept");
    }

    /// **The names a member gateway sends to a provider take no place from this gateway's callers** (the review of the rate, M1): more of
    /// them than there are places, each with a refusal left out, so each would keep its place for a day. A caller that comes then has its own
    /// budget. Seen failing first, with one table for both: it shared one, and none of its refusals was recorded.
    #[test]
    fn a_providers_names_take_no_place_from_a_gateways_callers() {
        let r = RefusalRate::default();
        (0..MAX_PRESENTERS + 10).for_each(|i| r.no_room_at_the_provider(&format!("made up {i}"), at(T)));
        assert_eq!((recorded(&r, "honest", 700, T), recorded(&r, "another", 3, T)), (6, 3));
        let shown = r.left_out();
        assert!(shown.iter().any(|p| (p.point.as_str(), p.presenter.as_deref(), p.rate) == ("gateway", Some("honest"), 694)));
        assert_eq!(shown.iter().find(|p| p.presenter.is_none()).map(|p| (p.point.as_str(), p.queue_room)), Some(("provider", 10)));
    }
}
