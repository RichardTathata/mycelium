//! How two stores compare: one asks range by range, the other answers. Pure: the caller sends, logs and applies.
//!
//! Whatever comes from another node is checked before it is used: its entries are in order, apart, within the range and no
//! more than a page holds. So what a message makes this store keep, log and send is bounded by a page. The time it takes is
//! bounded by a page and by the entries this store holds in the ranges it names: a question is cut to a page of those, and
//! one completed run in a [message](Ledger::receive) may span all of them.
//!
//! **A page names a life.** A store begins a new one, under a new term, each time it is opened, and it may then have lost
//! what it was sent before. A mirror that takes the role begins one too. A store that fills keeps its term when it starts to
//! serve: the passes it waited for were made with that term. So a pass is made with one term of the other store, questions, answers and
//! acknowledgements carry it, and one of another term ends the pass ([`PageError::OtherLife`]): begin a new one.

use super::{Body, Change, ItemId, ItemRef, Judge, Ledger, Run, Standing, Term, Ticket, Value};
use std::sync::atomic::{AtomicU64, Ordering};

/// The most one entry takes in a message besides an item's content: an id, a hop, a fingerprint, and room for a length or a
/// lease. A message's own head is counted as one more.
pub const ENTRY_BYTES: usize = 48;

/// The most entries one side puts in a message, and the most that is accepted. The same in every build, or a store set to
/// send more would never be answered.
pub const PAGE_ENTRIES: usize = 4096;

/// The largest [`Body::size`] that a page can carry: alone in its message, with room for the envelope around it. **A write
/// door refuses more**; an item over it could never reach another store.
pub const LARGEST_BODY: usize = crate::framing::MAX_FRAME_BYTES - 64 * 1024 - 2 * ENTRY_BYTES;

/// What one message may hold. Both sides cut by it, and the answering side by the smaller of its own and the ask's, so a
/// store on a slow link asks again for less.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Limits {
    /// Live items and completed runs together. At least 1 and at most [`PAGE_ENTRIES`] is used.
    pub entries: usize,
    /// The whole message, entries and content. One entry is always allowed, however large, and is then alone.
    pub bytes: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Limits { entries: PAGE_ENTRIES, bytes: 1024 * 1024 }
    }
}

impl Limits {
    pub fn new(entries: usize, bytes: usize) -> Limits {
        Limits { entries, bytes }
    }

    fn entries(&self) -> usize {
        self.entries.clamp(1, PAGE_ENTRIES)
    }
}

/// What the asking store knows of the ids from `from` and before `to` (`None`: to the end). Entries are in id order.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Ask {
    /// The term of the store that is asked.
    pub of: Term,
    pub from: ItemId,
    pub to: Option<ItemId>,
    /// The most the answer may hold.
    pub limits: Limits,
    pub live: Vec<Ticket>,
    pub done: Vec<Run>,
}

/// The answer, for the ids from `from`, the ask's, and before `to`, which may be sooner than was asked. Entries are in id
/// order.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Answer<B> {
    /// The term of the store that answers.
    pub of: Term,
    pub from: ItemId,
    pub to: Option<ItemId>,
    /// Items that stand higher here, each with its content: that an item went on is never said without it.
    pub live: Vec<(ItemRef, B)>,
    /// What is done here and was not in the ask.
    pub done: Vec<Run>,
    /// Items that stand higher at the asking store.
    pub want: Vec<ItemRef>,
    /// Runs of the ask that changed something here, and runs of it refused here.
    pub took: u32,
    pub refused: u32,
}

impl Ask {
    /// A question without entries, for a decoder to fill.
    pub fn new(of: Term, from: ItemId, to: Option<ItemId>, limits: Limits) -> Ask {
        Ask { of, from, to, limits, live: Vec::new(), done: Vec::new() }
    }
}

impl<B> Answer<B> {
    /// An answer without entries, for a decoder to fill.
    pub fn new(of: Term, from: ItemId, to: Option<ItemId>) -> Answer<B> {
        Answer { of, from, to, live: Vec::new(), done: Vec::new(), want: Vec::new(), took: 0, refused: 0 }
    }
}

/// A message from another node breaks a rule of the pages. Nothing of it is used.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum PageError {
    /// The range is empty or backwards; or an answer is not to the question this pass is at, or ends past it.
    Range,
    /// Entries out of order, over one another, outside the range, or never asked about.
    Order,
    /// More than [`PAGE_ENTRIES`].
    Size,
    /// The other store has begun a new life since the pass began, or the question was for an earlier one of this store. What
    /// it was sent before may be gone: drop the pass and begin another.
    OtherLife,
}

impl std::fmt::Display for PageError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            PageError::Range => "a page whose range is empty, or is not the one that was asked",
            PageError::Order => "a page whose entries are out of order, overlap, or lie outside its range",
            PageError::Size => "a page with more entries than one may have",
            PageError::OtherLife => "a page for another life of a store: it was opened again, or began to serve again",
        })
    }
}

impl std::error::Error for PageError {}

/// What to do with one answer: log and apply `changes`, send each of `send` as one message and wait until the other store
/// has [received](Ledger::receive) it, and then [`Pass::confirm`]. If any of that fails, drop the step: the pass asks about
/// the same range again.
#[derive(Clone, Debug)]
#[non_exhaustive]
#[must_use]
pub struct Step<B> {
    pub changes: Vec<Change<B>>,
    pub send: Vec<Vec<Change<B>>>,
    pub then: Unconfirmed,
}

/// What a step will have done once all of it is done.
#[derive(Clone, Debug)]
#[must_use = "a pass gets on only by `Pass::confirm`"]
pub struct Unconfirmed {
    pass: u64,
    messages: usize,
    from: ItemId,
    to: Option<ItemId>,
    moved: u64,
    refused_here: u64,
    refused_there: u64,
}

/// What a store makes of a message of changes.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Received<B> {
    /// What stands higher than what is held. Log it, then apply it.
    pub take: Vec<Change<B>>,
    /// What to answer the sender, once `take` is logged and applied.
    pub ack: Ack,
}

/// The acknowledgement of a message, for the sender's [`Pass::confirm`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ack {
    /// The term of the store that received it.
    pub of: Term,
    /// Completions it refused.
    pub refused: u32,
}

/// One walk over all ids up to an end that is fixed when it begins: the newest id of either store. New ids sort last, so a
/// walk without an end might never catch a store that takes in work faster than it is read.
///
/// **What changes at either store after its newest id was read, the walk need not see.** So each store that takes in work
/// first begins to keep the ids that change, to send them to the other, and only then reads its [newest](Ledger::newest) id.
/// The other order loses an item that comes in between (`mycelium-model`, `feed`).
///
/// Once it [`is_over`](Self::is_over), each store knows all that the other knew when the walk began, or something further on,
/// whatever either took in or finished meanwhile. Only completions that one of them refuses are left out, and they are
/// counted. A walk that also moved nothing has [`ended`](Self::ended): the two knew the same of each range when it was asked.
///
/// **Each [`Answer`] and each [`Ack`] must be the reply to its own request**, matched by a random nonce, as the RPCs of
/// Mycelium are. Both carry the term of the store that sends them, and none of the store that gets them, so the pass cannot
/// see that an answer was meant for an earlier life of this store, or that two acknowledgements are copies of one. A
/// transport without such replies has to add both: the asking store's term, and in an `Ack` the last id of its message.
#[derive(Clone, Debug)]
pub struct Pass {
    /// Tells its steps from those of another pass.
    pass: u64,
    of: Term,
    /// Before this id; `None`: to the last there can be.
    end: Option<ItemId>,
    /// What either store had not issued yet, of its present term, when the pass began: from the first such id and before the
    /// next term. Where a term is dated ahead of the clock, a store's own new ids sort before the end.
    unissued: Vec<(ItemId, Option<ItemId>)>,
    /// `None` once the walk is over.
    at: Option<ItemId>,
    moved: u64,
    refused_here: u64,
    refused_there: u64,
}

impl Pass {
    /// A pass over the store whose present life is `of`: the term it advertises or answered with. `newest`: the higher of the
    /// two stores' [newest](Ledger::newest) ids. `next`: the id that each will [issue next](super::IdSource::upcoming).
    pub fn new(of: Term, newest: Option<ItemId>, next: &[ItemId]) -> Pass {
        static PASSES: AtomicU64 = AtomicU64::new(0);
        Pass { pass: PASSES.fetch_add(1, Ordering::Relaxed), of, end: newest.unwrap_or(ItemId::FIRST).following(), unissued: next.iter().map(|id| (*id, ItemId::after_term(id.term()))).collect(), at: Some(ItemId::FIRST), moved: 0, refused_here: 0, refused_there: 0 }
    }

    /// The life of the store it is a pass over.
    pub fn of(&self) -> Term {
        self.of
    }

    /// The next question, or `None` when the walk is over. Asked again, with smaller limits too, it starts at the same id.
    pub fn ask<B: Body>(&self, ledger: &Ledger<B>, limits: &Limits) -> Option<Ask> {
        let from = self.at?;
        let to = self.unissued.iter().map(|u| u.0).filter(|start| *start > from).min();
        Some(ledger.ask(self.of, from, before(to, self.end), limits))
    }

    /// Read the answer to `ask`. The pass gets on only when the step is [confirmed](Self::confirm).
    ///
    /// **A wanted item is sent as it stands now:** it may have advanced or been finished since it was asked about, and the
    /// other store may have nothing of it.
    pub fn take<B: Body>(&self, ledger: &Ledger<B>, ask: &Ask, answer: Answer<B>, judge: &Judge<'_>, limits: &Limits) -> Result<Step<B>, PageError> {
        if ask.of != self.of || answer.of != self.of {
            return Err(PageError::OtherLife);
        }
        if self.at != Some(ask.from) || answer.from != ask.from || !before_or_at(answer.to, ask.to) {
            return Err(PageError::Range);
        }
        check(ask.from, answer.to, answer.live.iter().map(|x| x.0.id), &answer.done)?;
        check(ask.from, answer.to, answer.want.iter().map(|at| at.id), &[])?;
        if answer.want.iter().any(|at| ask.live.binary_search_by_key(&at.id, |t| t.at.id).is_err()) {
            return Err(PageError::Order);
        }
        let mut then = Unconfirmed { pass: self.pass, messages: 0, from: ask.from, to: answer.to, moved: answer.want.len() as u64 + u64::from(answer.took), refused_here: 0, refused_there: u64::from(answer.refused) };
        let send = ledger.messages(answer.want.iter().map(|at| at.id), limits);
        then.messages = send.len();
        let theirs = answer.live.into_iter().map(|(at, body)| Change::Live { at, body }).chain(answer.done.into_iter().map(Change::Done));
        let got = ledger.judge_all(theirs, judge);
        then.moved += got.take.len() as u64;
        then.refused_here = u64::from(got.ack.refused);
        Ok(Step { changes: got.take, send, then })
    }

    /// All of the step is done: its changes are logged and applied, and the other store has received each of its messages and
    /// answered with `acks`. An error, and the pass stays where it is, for a step of another pass or of a range this one has
    /// left, for a message without an acknowledgement, and for one by another life of the store.
    pub fn confirm(&mut self, step: Unconfirmed, acks: &[Ack]) -> Result<(), PageError> {
        if step.pass != self.pass || self.at != Some(step.from) || acks.len() != step.messages {
            return Err(PageError::Range);
        }
        if acks.iter().any(|a| a.of != self.of) {
            return Err(PageError::OtherLife);
        }
        self.at = self.past_unissued(step.to);
        self.moved += step.moved;
        self.refused_here += step.refused_here;
        self.refused_there += step.refused_there + acks.iter().map(|a| u64::from(a.refused)).sum::<u64>();
        Ok(())
    }

    /// Where the walk goes on after `to`: `None` at the end.
    fn past_unissued(&self, to: Option<ItemId>) -> Option<ItemId> {
        let mut at = to?;
        while let Some((_, end)) = self.unissued.iter().find(|(start, end)| *start <= at && after(*end, at)) {
            at = (*end)?;
        }
        Some(at).filter(|at| after(self.end, *at))
    }

    /// The walk is over and moved nothing.
    pub fn ended(&self) -> bool {
        self.at.is_none() && self.moved == 0
    }

    pub fn is_over(&self) -> bool {
        self.at.is_none()
    }

    /// Completions refused by the store that asks, and by the one that answers.
    pub fn refused(&self) -> (u64, u64) {
        (self.refused_here, self.refused_there)
    }
}

/// Ends of a range: `None` is after every id.
fn after(end: Option<ItemId>, id: ItemId) -> bool {
    end.is_none_or(|e| e > id)
}

/// The earlier of two ends.
fn before(a: Option<ItemId>, b: Option<ItemId>) -> Option<ItemId> {
    a.into_iter().chain(b).min()
}

fn before_or_at(end: Option<ItemId>, other: Option<ItemId>) -> bool {
    match (end, other) {
        (_, None) => true,
        (None, Some(_)) => false,
        (Some(a), Some(b)) => a <= b,
    }
}

/// One pass over what a message lists, which bounds every later one: a range that gets on, no more than a page, each entry
/// after the end of the one before it and inside the range.
fn check(from: ItemId, to: Option<ItemId>, live: impl ExactSizeIterator<Item = ItemId>, done: &[Run]) -> Result<(), PageError> {
    if !after(to, from) {
        return Err(PageError::Range);
    }
    if live.len() + done.len() > PAGE_ENTRIES {
        return Err(PageError::Size);
    }
    let (mut live, mut done) = (live.peekable(), done.iter().peekable());
    let mut last: Option<ItemId> = None;
    loop {
        let run = done.next_if(|r| live.peek().is_none_or(|l| r.first() <= *l));
        let Some((a, b)) = run.map(|r| (r.first(), r.last())).or_else(|| live.next().map(|l| (l, l))) else { return Ok(()) };
        if a < from || !after(to, b) || last.is_some_and(|last| a <= last) {
            return Err(PageError::Order);
        }
        last = Some(b);
    }
}

enum Entry {
    Live(Ticket),
    Done(Run),
}

impl Entry {
    fn first(&self) -> ItemId {
        match self {
            Entry::Live(t) => t.at.id,
            Entry::Done(r) => r.first(),
        }
    }
}

impl<B: Body> Ledger<B> {
    /// What stands here from `from` and before `to`, a range that is not backwards, at most `most` of it, and where it
    /// stopped. A run that crosses an end is cut there.
    fn entries(&self, from: ItemId, to: Option<ItemId>, most: usize) -> (Vec<Entry>, Option<ItemId>) {
        let mut runs = self.runs_between(from, to).filter_map(|r| r.within(from, to)).map(Entry::Done).peekable();
        let mut live = self.live_between(from, to).map(|(t, _)| Entry::Live(t)).peekable();
        let mut out = Vec::new();
        loop {
            let next = match (runs.peek(), live.peek()) {
                (Some(r), Some(l)) if r.first() < l.first() => runs.next(),
                (_, Some(_)) => live.next(),
                (_, None) => runs.next(),
            };
            let Some(entry) = next else { return (out, to) };
            if out.len() == most {
                return (out, Some(entry.first()));
            }
            out.push(entry);
        }
    }

    /// The question about the ids from `from` and before `to`, cut to `limits`.
    fn ask(&self, of: Term, from: ItemId, to: Option<ItemId>, limits: &Limits) -> Ask {
        let fits = (limits.bytes / ENTRY_BYTES).saturating_sub(1).max(1);
        let (entries, to) = self.entries(from, to, limits.entries().min(fits));
        let mut ask = Ask::new(of, from, to, *limits);
        for e in entries {
            match e {
                Entry::Live(t) => ask.live.push(t),
                Entry::Done(r) => ask.done.push(r),
            }
        }
        ask
    }

    /// Answer `ask`, cut to `limits` again: this store may hold more in the range than the other. Changes nothing. The
    /// second part is what the ask's completions change here. **Log and apply it before the answer is sent; if the log refuses
    /// it, send no answer:** the asking store would take those completions as known here.
    pub fn answer(&self, ask: &Ask, judge: &Judge<'_>, limits: &Limits) -> Result<(Answer<B>, Vec<Change<B>>), PageError> {
        if ask.of != judge.own.term() {
            return Err(PageError::OtherLife);
        }
        check(ask.from, ask.to, ask.live.iter().map(|t| t.at.id), &ask.done)?;
        let (most, bytes) = (limits.entries().min(ask.limits.entries()), limits.bytes.min(ask.limits.bytes));
        let theirs = |id: ItemId| -> Option<Value> {
            if let Ok(i) = ask.live.binary_search_by_key(&id, |t| t.at.id) {
                return Some(ask.live[i].value());
            }
            let r = ask.done[..ask.done.partition_point(|r| r.first() <= id)].last()?;
            (r.last() >= id).then_some(Value { hop: r.hop(), standing: Standing::Done })
        };
        let (ours, end) = self.entries(ask.from, ask.to, most);
        let mut out = Answer::new(ask.of, ask.from, end);
        let (mut ours, mut asked) = (ours.into_iter().peekable(), ask.live.iter().peekable());
        let mut used = ENTRY_BYTES;
        // both sides' entries in id order, so that the answer can be cut anywhere
        while let Some(id) = ours.peek().map(Entry::first).into_iter().chain(asked.peek().map(|t| t.at.id)).min().filter(|id| after(end, *id)) {
            let here = ours.next_if(|e| e.first() == id).filter(|e| match e {
                Entry::Live(t) => theirs(id) < Some(t.value()),
                Entry::Done(r) => ask.done.binary_search_by_key(&id, |t| t.first()).map_or(true, |i| ask.done[i] != *r),
            });
            let want = asked.next_if(|t| t.at.id == id).filter(|t| self.value(id) < Some(t.value()));
            let body = here.as_ref().and_then(|e| if let Entry::Live(t) = e { self.body(t.at).map(|b| (t.at, b)) } else { None });
            let cost = ENTRY_BYTES * (usize::from(here.is_some()) + usize::from(want.is_some())) + body.map_or(0, |(_, b)| b.size());
            if used > ENTRY_BYTES && used.saturating_add(cost) > bytes && cost > 0 {
                out.to = Some(id);
                break;
            }
            used = used.saturating_add(cost);
            out.want.extend(want.map(|t| t.at));
            out.live.extend(body.map(|(at, b)| (at, b.clone())));
            if let Some(Entry::Done(r)) = here {
                out.done.push(r);
            }
        }
        out.done = out.done.iter().filter_map(|r| r.within(ask.from, out.to)).collect();
        let mut changes = Vec::new();
        for run in ask.done.iter().filter_map(|r| r.within(ask.from, out.to)) {
            let judged = self.admit(run, judge);
            out.took += u32::from(!judged.take.is_empty());
            out.refused += u32::from(judged.refused);
            changes.extend(judged.take.into_iter().map(Change::Done));
        }
        Ok((out, changes))
    }

    /// What this store now holds under `ids`, which are in order, in messages cut to `limits`: each item at the hop where it
    /// stands, or its completion.
    pub(super) fn messages(&self, ids: impl Iterator<Item = ItemId>, limits: &Limits) -> Vec<Vec<Change<B>>> {
        let mut ids = ids.peekable();
        std::iter::from_fn(|| ids.peek().is_some().then(|| self.message(&mut ids, limits))).filter(|m| !m.is_empty()).collect()
    }

    /// The first of those messages, and `ids` moved on past what is in it.
    pub(super) fn message(&self, ids: &mut std::iter::Peekable<impl Iterator<Item = ItemId>>, limits: &Limits) -> Vec<Change<B>> {
        let (mut out, mut used) = (Vec::new(), ENTRY_BYTES);
        while let Some(id) = ids.peek().copied() {
            let (change, cost) = match self.value(id) {
                Some(Value { hop, standing: Standing::Live(_) }) => {
                    let at = ItemRef { id, hop };
                    let Some(body) = self.body(at) else { break };
                    let cost = ENTRY_BYTES + body.size();
                    if !out.is_empty() && (out.len() >= limits.entries() || used + cost > limits.bytes) {
                        break;
                    }
                    (Change::Live { at, body: body.clone() }, cost)
                }
                Some(Value { hop, standing: Standing::Done }) => {
                    if !out.is_empty() && (out.len() >= limits.entries() || used + ENTRY_BYTES > limits.bytes) {
                        break;
                    }
                    (Change::Done(Run::one(ItemRef { id, hop })), ENTRY_BYTES)
                }
                None => {
                    ids.next(); // never: a store does not forget what it was asked about
                    continue;
                }
            };
            used += cost;
            out.push(change);
            ids.next();
        }
        out
    }

    /// Read a message of changes from another store: a step's, or a change it replicates. **In id order, and one change an
    /// item**; otherwise none of it is taken. Items are always taken, completions are [judged](Self::admit).
    pub fn receive(&self, message: Vec<Change<B>>, judge: &Judge<'_>) -> Result<Received<B>, PageError> {
        if message.len() > PAGE_ENTRIES {
            return Err(PageError::Size);
        }
        let ends = |c: &Change<B>| match c {
            Change::Live { at, .. } => (at.id, at.id),
            Change::Done(r) => (r.first(), r.last()),
        };
        if message.windows(2).any(|w| ends(&w[0]).1 >= ends(&w[1]).0) {
            return Err(PageError::Order);
        }
        Ok(self.judge_all(message.into_iter(), judge))
    }

    fn judge_all(&self, changes: impl Iterator<Item = Change<B>>, judge: &Judge<'_>) -> Received<B> {
        let mut out = Received { take: Vec::new(), ack: Ack { of: judge.own.term(), refused: 0 } };
        for change in changes {
            match change {
                Change::Live { at, ref body } => {
                    if self.value(at.id) < Some(Value { hop: at.hop, standing: Standing::Live(body.fingerprint()) }) {
                        out.take.push(change);
                    }
                }
                Change::Done(run) => {
                    let judged = self.admit(run, judge);
                    out.ack.refused += u32::from(judged.refused);
                    out.take.extend(judged.take.into_iter().map(Change::Done));
                }
            }
        }
        out
    }
}

impl Unconfirmed {
    /// Go on without having sent this step's messages: the other store does not take them.
    pub(super) fn unsent(self) -> Unconfirmed {
        Unconfirmed { messages: 0, ..self }
    }
}

impl Ask {
    /// The most this takes in a message.
    pub fn size(&self) -> usize {
        ENTRY_BYTES * (1 + self.live.len() + self.done.len())
    }
}

impl<B: Body> Answer<B> {
    /// The most this takes in a message.
    pub fn size(&self) -> usize {
        ENTRY_BYTES * (1 + self.live.len() + self.done.len() + self.want.len()) + self.live.iter().map(|(_, b)| b.size()).sum::<usize>()
    }
}

impl Ticket {
    /// What a store that holds this item live knows of it.
    pub fn value(&self) -> Value {
        Value { hop: self.at.hop, standing: Standing::Live(self.print) }
    }
}
