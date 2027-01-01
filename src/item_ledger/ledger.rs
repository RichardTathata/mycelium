//! The ledger: live items, completed runs, and the one operation that changes them.

use super::{FAR_AHEAD_MS, IdSource, ItemId, ItemRef, LAST_COUNTER, Term, Ticket};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

/// The number of completed runs at which the ledger first logs a warning; it logs again at each doubling.
pub const DONE_RUNS_WARN: usize = 65_536;

/// The number of terms with completions at which [`Ledger::admit`] refuses those of a term that is new here, but for the items
/// held live. **Not a hard bound:** an item is always taken and can always be finished, so its term is then remembered too.
/// It bounds what is remembered for items this store never had. A warning is logged here and at each doubling.
pub const TERMS_KNOWN: usize = 65_536;

/// What an item says, in 128 bits: the start of a SHA-256 over its parts, each with its length. Orders two contents of
/// one hop.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Fingerprint(pub [u8; 16]);

impl Fingerprint {
    /// Of the parts a companion's item is made of (stage, key and payload, or attributes and payload), in a fixed order.
    pub fn of(parts: &[&[u8]]) -> Fingerprint {
        let mut h = Sha256::new();
        for p in parts {
            h.update((p.len() as u64).to_be_bytes());
            h.update(p);
        }
        let mut out = [0; 16];
        out.copy_from_slice(&h.finalize()[..16]);
        Fingerprint(out)
    }
}

/// What a companion keeps for a live item.
pub trait Body: Clone {
    /// The same at every node for the same content. **Kept, not computed here:** a ledger asks for it under its caller's
    /// lock, and a fingerprint of 10 MiB takes milliseconds.
    fn fingerprint(&self) -> Fingerprint;
    /// Its encoded length in a message, counted against a page: all of it, the stage, key or attributes as well as the
    /// payload.
    fn size(&self) -> usize;
}

/// Whether the item waits to be worked on at its hop, or that hop is finished. Done is above every content.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Standing {
    Live(Fingerprint),
    Done,
}

/// What a store knows of an item. The derived order is the order of the module's head: first the hop, then the standing.
/// An id a store knows nothing of has no value, and `None` is below every `Some`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Value {
    pub hop: u32,
    pub standing: Standing,
}

/// Neighbouring ids of one term, all done at one hop.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Run {
    first: ItemId,
    len: u32,
    hop: u32,
}

impl Run {
    /// `None` for an empty run, and for one that leaves its term.
    pub fn new(first: ItemId, len: u32, hop: u32) -> Option<Run> {
        let last = first.counter().checked_add(len.checked_sub(1)?)?;
        (last <= LAST_COUNTER).then_some(Run { first, len, hop })
    }

    /// One item, done at its hop.
    pub fn one(at: ItemRef) -> Run {
        Run { first: at.id, len: 1, hop: at.hop }
    }

    pub fn first(&self) -> ItemId {
        self.first
    }

    pub fn last(&self) -> ItemId {
        ItemId::new(self.first.term(), self.first.counter() + (self.len - 1)).expect("a run ends within its term")
    }

    /// The number of ids, at least 1. (Not `len`: a run is never empty.)
    pub fn count(&self) -> u32 {
        self.len
    }

    pub fn hop(&self) -> u32 {
        self.hop
    }

    /// The part from `from` on and before `to` (`None`: to the end of all ids).
    pub(super) fn within(self, from: ItemId, to: Option<ItemId>) -> Option<Run> {
        let term = self.first.term();
        let start = match from.term().cmp(&term) {
            std::cmp::Ordering::Greater => return None,
            std::cmp::Ordering::Equal => self.first.counter().max(from.counter()),
            std::cmp::Ordering::Less => self.first.counter(),
        };
        let mut end = self.last().counter() + 1;
        if let Some(to) = to {
            match to.term().cmp(&term) {
                std::cmp::Ordering::Less => return None,
                std::cmp::Ordering::Equal => end = end.min(to.counter()),
                std::cmp::Ordering::Greater => {}
            }
        }
        (start < end).then(|| piece(term, start, end, self.hop))
    }
}

/// `start..end` of `term`, not empty and within the term by its caller's construction.
fn piece(term: Term, start: u32, end: u32, hop: u32) -> Run {
    Run { first: ItemId::new(term, start).expect("a piece of a run lies in its term"), len: end - start, hop }
}

/// The operand of [`Ledger::apply`], and what a log record and a message carry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Change<B> {
    /// The item stands at `at.hop` with this content: a put (hop 0) or an advance.
    Live { at: ItemRef, body: B },
    /// These ids are done at the run's hop.
    Done(Run),
}

/// Two contents met at one hop; `dropped` is gone from this store.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Conflict {
    pub at: ItemRef,
    pub kept: Fingerprint,
    pub dropped: Fingerprint,
}

/// What [`Ledger::apply`] did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[must_use]
#[non_exhaustive]
pub struct Applied {
    /// Something here now stands higher.
    pub changed: bool,
    /// The live item that now stands, to be queued in its lane.
    pub ticket: Option<Ticket>,
    /// Counted and logged by the caller, with the item.
    pub conflict: Option<Conflict>,
    /// Live items that this ended.
    pub ended: Vec<ItemId>,
}

/// By what a store judges completions that come from another store.
#[derive(Clone, Copy, Debug)]
#[non_exhaustive]
pub struct Judge<'a> {
    pub now_ms: u64,
    /// Where this store's own ids come from. Its term is also the name of the store's present life.
    pub own: &'a IdSource,
}

impl<'a> Judge<'a> {
    pub fn new(now_ms: u64, own: &'a IdSource) -> Judge<'a> {
        Judge { now_ms, own }
    }
}

/// What [`Ledger::admit`] makes of a run from another store.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct Admitted {
    /// What of it to take: the run as it came where nothing is refused and something would change, the parts that may be
    /// taken where some of it is refused, nothing where nothing would change. Log it, then apply it.
    pub take: Vec<Run>,
    /// Some of the run is refused.
    pub refused: bool,
}

/// When a gauge that only grows is worth a warning: at a first level, and at each doubling.
#[derive(Clone, Debug)]
pub(super) struct Alarm(usize);

impl Alarm {
    pub(super) fn at(level: usize) -> Alarm {
        Alarm(level)
    }

    pub(super) fn rings(&mut self, now: usize) -> bool {
        let due = now >= self.0;
        while now >= self.0 {
            self.0 = self.0.saturating_mul(2).max(1);
            if self.0 == usize::MAX {
                break;
            }
        }
        due
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Held<B> {
    hop: u32,
    print: Fingerprint,
    body: B,
}

/// What a store knows of its items. See the [module's head](super).
#[derive(Clone, Debug)]
pub struct Ledger<B> {
    live: BTreeMap<ItemId, Held<B>>,
    /// First id → length and hop. Runs of one hop that touch are always one, so equal stores hold equal runs.
    done: BTreeMap<ItemId, (u32, u32)>,
    /// Term → its runs in `done`.
    terms: BTreeMap<Term, u32>,
    /// The content of the live items, in bytes.
    bytes: u64,
    digest: u128,
    runs_alarm: Alarm,
    terms_alarm: Alarm,
}

impl<B> Default for Ledger<B> {
    fn default() -> Self {
        Ledger { live: BTreeMap::new(), done: BTreeMap::new(), terms: BTreeMap::new(), bytes: 0, digest: 0, runs_alarm: Alarm::at(DONE_RUNS_WARN), terms_alarm: Alarm::at(TERMS_KNOWN) }
    }
}

impl<B: Body> Ledger<B> {
    pub fn new() -> Self {
        Self::default()
    }

    /// What this store knows of `id`.
    pub fn value(&self, id: ItemId) -> Option<Value> {
        if let Some(h) = self.live.get(&id) {
            return Some(Value { hop: h.hop, standing: Standing::Live(h.print) });
        }
        self.run_at(id).map(|r| Value { hop: r.hop, standing: Standing::Done })
    }

    /// The content of the item, while it is live at that hop.
    pub fn body(&self, at: ItemRef) -> Option<&B> {
        self.live.get(&at.id).filter(|h| h.hop == at.hop).map(|h| &h.body)
    }

    /// Live items, in id order.
    pub fn live(&self) -> impl Iterator<Item = (Ticket, &B)> {
        self.live.iter().map(|(id, h)| (Ticket { at: ItemRef { id: *id, hop: h.hop }, print: h.print }, &h.body))
    }

    pub fn live_len(&self) -> usize {
        self.live.len()
    }

    /// The content of the live items, in bytes ([`Body::size`]).
    pub fn live_bytes(&self) -> u64 {
        self.bytes
    }

    /// Completed runs, in id order.
    pub fn done(&self) -> impl Iterator<Item = Run> + '_ {
        self.done.iter().map(|(first, (len, hop))| Run { first: *first, len: *len, hop: *hop })
    }

    /// The gauge: how many runs the completions take. One for each stretch of ids that finished at one hop.
    pub fn done_runs(&self) -> usize {
        self.done.len()
    }

    /// The second gauge: terms with completions here. They are not forgotten.
    pub fn terms_known(&self) -> usize {
        self.terms.len()
    }

    /// Nothing is known here, live or completed.
    pub fn is_empty(&self) -> bool {
        self.live.is_empty() && self.done.is_empty()
    }

    /// The newest term an item or a completion here belongs to, for [`IdSource::open`].
    pub fn newest_term(&self) -> Option<Term> {
        self.newest().map(ItemId::term)
    }

    /// The highest id of which this store knows anything. A [`Pass`](super::Pass) ends at the higher of the two stores'.
    pub fn newest(&self) -> Option<ItemId> {
        self.live.last_key_value().map(|e| *e.0).max(self.done.last_key_value().map(|(first, (len, hop))| Run { first: *first, len: *len, hop: *hop }.last()))
    }

    /// Equal for stores that know the same, whatever way they came to it. Kept up to date by each change.
    pub fn digest(&self) -> u128 {
        self.digest
    }

    /// **The one operation: hold this value if it is larger than what is held.** For a run, id by id.
    ///
    /// Applies what it is given. A run from another store goes through [`admit`](Self::admit) first.
    pub fn apply(&mut self, change: Change<B>) -> Applied {
        match change {
            Change::Live { at, body } => self.apply_live(at, body),
            Change::Done(run) => self.apply_done(run),
        }
    }

    fn apply_live(&mut self, at: ItemRef, body: B) -> Applied {
        let print = body.fingerprint();
        let (old, new) = (self.value(at.id), Value { hop: at.hop, standing: Standing::Live(print) });
        let mut out = Applied::default();
        if let Some(Value { hop, standing: Standing::Live(held) }) = old
            && hop == at.hop
            && held != print
        {
            out.conflict = Some(Conflict { at, kept: held.max(print), dropped: held.min(print) });
        }
        if Some(new) <= old {
            return out;
        }
        if matches!(old, Some(Value { standing: Standing::Done, .. })) {
            self.cut(Run::one(at));
        }
        self.remove_live(at.id);
        self.digest ^= mix(at.id, at.hop, 0, Some(print));
        self.bytes += body.size() as u64;
        self.live.insert(at.id, Held { hop: at.hop, print, body });
        out.changed = true;
        out.ticket = Some(Ticket { at, print });
        out
    }

    fn apply_done(&mut self, run: Run) -> Applied {
        let mut out = Applied::default();
        for gap in self.gaps(run) {
            let ended: Vec<ItemId> = self.live.range(gap.first..=gap.last()).map(|e| *e.0).collect();
            for id in &ended {
                self.remove_live(*id);
            }
            out.ended.extend(ended);
            self.cut(gap);
            self.join(gap);
            out.changed = true;
        }
        if self.runs_alarm.rings(self.done.len()) {
            tracing::warn!(runs = self.done.len(), live = self.live.len(), "item ledger: completions take many runs: items finish at many different hops, and this memory is not given back");
        }
        if self.terms_alarm.rings(self.terms.len()) {
            tracing::warn!(terms = self.terms.len(), "item ledger: completions of many terms are remembered, one for each opening of a store; those of a new term are refused from here on, but for items held here");
        }
        out
    }

    /// The parts of `run` that stand lower here: what applying it would change.
    pub(super) fn gaps(&self, run: Run) -> Vec<Run> {
        let (term, end) = (run.first.term(), run.last().counter() + 1);
        // what stands at or above: live items further on, and runs of this hop or a later one
        let live = self.live.range(run.first..=run.last()).filter(|(_, h)| h.hop > run.hop).map(|(id, _)| (id.counter(), id.counter() + 1));
        let mut above: Vec<(u32, u32)> = live.collect();
        above.extend(self.runs_over(run).filter(|r| r.hop >= run.hop).map(|r| (r.first.counter(), r.last().counter() + 1)));
        above.sort_unstable();
        let (mut out, mut at) = (Vec::new(), run.first.counter());
        for (from, to) in above {
            if from > at {
                out.push(piece(term, at, from, run.hop));
            }
            at = at.max(to);
        }
        if at < end {
            out.push(piece(term, at, end, run.hop));
        }
        out
    }

    /// Judge a run that comes from another store. **An item is never refused; only a completion is**, and only where
    /// remembering it would be wrong or for nothing: its term is dated more than [`FAR_AHEAD_MS`] ahead; it is of this
    /// store's own term and past what this store has issued; or it is of a term with no completion here yet, and
    /// [`TERMS_KNOWN`] are remembered.
    ///
    /// Of a refused run the ids this store holds live are still taken. They cost no memory that was not already held, and
    /// refusing them would offer finished work again.
    pub fn admit(&self, run: Run, judge: &Judge<'_>) -> Admitted {
        let far = run.first.term().date_ms() > judge.now_ms.saturating_add(FAR_AHEAD_MS);
        let not_issued = run.first.term() == judge.own.term() && !judge.own.has_issued(run.last());
        let term = run.first.term();
        let full = self.terms.len() >= TERMS_KNOWN && !self.terms.contains_key(&term) && judge.own.term() != term;
        let gaps = self.gaps(run);
        if !far && !not_issued && !full {
            return Admitted { take: if gaps.is_empty() { gaps } else { vec![run] }, refused: false };
        }
        let mut take: Vec<Run> = Vec::new();
        let mut asked = 0u64;
        for gap in &gaps {
            asked += u64::from(gap.len);
            for (id, _) in self.live.range(gap.first..=gap.last()) {
                match take.last_mut() {
                    Some(r) if r.first.counter() + r.len == id.counter() => r.len += 1,
                    _ => take.push(Run { first: *id, len: 1, hop: run.hop }),
                }
            }
        }
        let refused = take.iter().map(|r| u64::from(r.len)).sum::<u64>() < asked;
        Admitted { take, refused }
    }

    fn run_at(&self, id: ItemId) -> Option<Run> {
        let (first, (len, hop)) = self.done.range(..=id).next_back()?;
        let run = Run { first: *first, len: *len, hop: *hop };
        (run.last() >= id).then_some(run)
    }

    /// Runs that share an id with `run`, in order.
    pub(super) fn runs_over(&self, run: Run) -> impl Iterator<Item = Run> + '_ {
        self.runs_between(run.first, Some(run.last()))
    }

    /// Runs with an id from `from` to `last` (that one included; `None`: to the end), whole.
    pub(super) fn runs_between(&self, from: ItemId, last: Option<ItemId>) -> impl Iterator<Item = Run> + '_ {
        let before = self.run_at(from).filter(|r| r.first < from);
        let upper = last.map_or(std::ops::Bound::Unbounded, std::ops::Bound::Included);
        before.into_iter().chain(self.done.range((std::ops::Bound::Included(from), upper)).map(|(first, (len, hop))| Run { first: *first, len: *len, hop: *hop }))
    }

    /// Live entries from `from` and before `to`, as [`live`](Self::live).
    pub(super) fn live_between(&self, from: ItemId, to: Option<ItemId>) -> impl Iterator<Item = (Ticket, &B)> {
        let upper = to.map_or(std::ops::Bound::Unbounded, std::ops::Bound::Excluded);
        self.live.range((std::ops::Bound::Included(from), upper)).map(|(id, h)| (Ticket { at: ItemRef { id: *id, hop: h.hop }, print: h.print }, &h.body))
    }

    fn remove_live(&mut self, id: ItemId) {
        if let Some(h) = self.live.remove(&id) {
            self.digest ^= mix(id, h.hop, 0, Some(h.print));
            self.bytes -= h.body.size() as u64;
        }
    }

    fn insert_run(&mut self, r: Run) {
        self.digest ^= mix(r.first, r.hop, r.len, None);
        self.done.insert(r.first, (r.len, r.hop));
        *self.terms.entry(r.first.term()).or_default() += 1;
    }

    fn remove_run(&mut self, first: ItemId) -> Option<Run> {
        let (len, hop) = self.done.remove(&first)?;
        self.digest ^= mix(first, hop, len, None);
        if let std::collections::btree_map::Entry::Occupied(mut runs) = self.terms.entry(first.term()) {
            *runs.get_mut() -= 1;
            if *runs.get() == 0 {
                runs.remove();
            }
        }
        Some(Run { first, len, hop })
    }

    /// Take the ids of `gap` out of the runs that hold them; what sticks out on either side stays.
    fn cut(&mut self, gap: Run) {
        let (term, start, end) = (gap.first.term(), gap.first.counter(), gap.last().counter() + 1);
        for r in self.runs_over(gap).collect::<Vec<_>>() {
            self.remove_run(r.first);
            let (from, to) = (r.first.counter(), r.last().counter() + 1);
            if from < start {
                self.insert_run(piece(term, from, start, r.hop));
            }
            if to > end {
                self.insert_run(piece(term, end, to, r.hop));
            }
        }
    }

    /// Insert `run`, whose ids no run holds, and make it one with a neighbour of the same hop.
    fn join(&mut self, mut run: Run) {
        let term = run.first.term();
        if let Some(before) = run.first.counter().checked_sub(1).and_then(|c| self.run_at(ItemId::new(term, c)?))
            && before.hop == run.hop
        {
            self.remove_run(before.first);
            run = Run { first: before.first, len: before.len + run.len, hop: run.hop };
        }
        if let Some(next) = ItemId::new(term, run.last().counter() + 1)
            && self.done.get(&next).is_some_and(|(_, hop)| *hop == run.hop)
            && let Some(after) = self.remove_run(next)
        {
            run.len += after.len;
        }
        self.insert_run(run);
    }
}

/// One entry's share of the digest. `len` is 0 for a live item and at least 1 for a run.
fn mix(id: ItemId, hop: u32, len: u32, print: Option<Fingerprint>) -> u128 {
    let print = print.map_or(0, |p| u128::from_be_bytes(p.0));
    let words = [(id.to_u128() >> 64) as u64, id.to_u128() as u64, u64::from(hop) << 32 | u64::from(len), (print >> 64) as u64, print as u64];
    // splitmix64's finaliser, chained from two starts: 128 bits, so a chance match is out of reach
    let chain = |start: u64| {
        words.iter().fold(start, |acc, w| {
            let mut z = (acc ^ w).wrapping_add(0x9E37_79B9_7F4A_7C15);
            z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
            z ^ (z >> 31)
        })
    };
    u128::from(chain(1)) << 64 | u128::from(chain(2))
}
