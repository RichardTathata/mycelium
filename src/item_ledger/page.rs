//! How two stores compare: one asks range by range, the other answers. Pure: the caller sends, logs and applies.

use super::{Body, Change, ItemId, ItemRef, Judge, Ledger, Run, Standing, Ticket, Value};
use std::collections::BTreeMap;

/// The most one entry of a page takes in a message besides an item's content: an id, a hop, a fingerprint, and room for a
/// length or a lease.
pub const ENTRY_BYTES: usize = 48;

/// What one page may hold. Both sides cut by it, and the answering side by the smaller of its own and the ask's, so a store
/// on a slow link asks again for less.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    /// Live items and completed runs together, on each side. At least 1 is used.
    pub entries: usize,
    /// Content in one message. One item is always allowed, however large.
    pub bytes: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Limits { entries: 4096, bytes: 1024 * 1024 }
    }
}

/// What the asking store knows of the ids from `from` and before `to` (`None`: to the end).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ask {
    pub from: ItemId,
    pub to: Option<ItemId>,
    /// The most the answer may hold.
    pub limits: Limits,
    pub live: Vec<Ticket>,
    pub done: Vec<Run>,
}

/// The answer, for the ids from the ask's `from` and before `to`, which may be sooner than was asked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Answer<B> {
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

/// The other side's answer cannot belong to the ask.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PageError {
    /// It ends at or before the start of the ask, or past its end.
    Range,
}

impl std::fmt::Display for PageError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("the answer ends outside the range that was asked")
    }
}

impl std::error::Error for PageError {}

/// What to do with one answer, in this order: log and apply `changes`; send each of `send` as one message and wait for it.
#[derive(Clone, Debug)]
pub struct Step<B> {
    pub changes: Vec<Change<B>>,
    pub send: Vec<Vec<Change<B>>>,
}

/// One walk over all ids.
///
/// Once it [`is_over`](Self::is_over), every change is applied and every message is acknowledged, each store knows all that
/// the other knew when the walk began, whatever either took in meanwhile. Only completions that one of them refuses are left
/// out, and they are counted. A walk that also moved nothing has [`ended`](Self::ended): the two know the same.
#[derive(Clone, Debug)]
pub struct Pass {
    /// `None` once the walk is over.
    at: Option<ItemId>,
    moved: u64,
    refused_here: u64,
    refused_there: u64,
}

impl Default for Pass {
    fn default() -> Self {
        Pass { at: Some(ItemId::FIRST), moved: 0, refused_here: 0, refused_there: 0 }
    }
}

impl Pass {
    pub fn new() -> Pass {
        Pass::default()
    }

    /// The next question, or `None` when the walk is over.
    pub fn ask<B: Body>(&self, ledger: &Ledger<B>, limits: &Limits) -> Option<Ask> {
        self.at.map(|from| ledger.ask(from, None, limits))
    }

    /// Take the answer to `ask`, the one this pass gave last.
    pub fn take<B: Body>(&mut self, ledger: &Ledger<B>, ask: &Ask, answer: Answer<B>, judge: &Judge<'_>, limits: &Limits) -> Result<Step<B>, PageError> {
        if !after(answer.to, ask.from) || !before_or_at(answer.to, ask.to) {
            return Err(PageError::Range);
        }
        let inside = |id: ItemId| id >= ask.from && answer.to.is_none_or(|to| id < to);
        let mut changes = Vec::new();
        for (at, body) in answer.live {
            let new = Value { hop: at.hop, standing: Standing::Live(body.fingerprint()) };
            if inside(at.id) && ledger.value(at.id) < Some(new) {
                changes.push(Change::Live { at, body });
            }
        }
        for run in answer.done.into_iter().filter_map(|r| r.within(ask.from, answer.to)) {
            let judged = ledger.admit(run, judge);
            self.refused_here += u64::from(judged.refused);
            changes.extend(judged.take.into_iter().map(Change::Done));
        }
        let send = ledger.messages(answer.want.into_iter().filter(|at| inside(at.id)), limits);
        self.moved += changes.len() as u64 + send.iter().map(|m| m.len() as u64).sum::<u64>() + u64::from(answer.took);
        self.refused_there += u64::from(answer.refused);
        self.at = answer.to;
        Ok(Step { changes, send })
    }

    /// The walk is over and moved nothing.
    pub fn ended(&self) -> bool {
        self.at.is_none() && self.moved == 0
    }

    /// The walk is over; if it has not [`ended`](Self::ended), another is due.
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

fn before_or_at(end: Option<ItemId>, other: Option<ItemId>) -> bool {
    match (end, other) {
        (_, None) => true,
        (None, Some(_)) => false,
        (Some(a), Some(b)) => a <= b,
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
    /// What stands here from `from` and before `to`, at most `limits.entries` of it, and where it stopped. A run that
    /// crosses an end is cut there.
    fn entries(&self, from: ItemId, to: Option<ItemId>, limits: &Limits) -> (Vec<Entry>, Option<ItemId>) {
        if !after(to, from) {
            return (Vec::new(), to); // the ends come from another node; a backward range would panic in the maps
        }
        let mut runs = self.runs_between(from, to).filter_map(|(r, _)| r.within(from, to)).map(Entry::Done).peekable();
        let mut live = self.live_between(from, to).map(|(t, _)| Entry::Live(t)).peekable();
        let mut out = Vec::new();
        loop {
            let next = match (runs.peek(), live.peek()) {
                (None, None) => return (out, to),
                (Some(r), Some(l)) if r.first() < l.first() => runs.next(),
                (Some(_), None) => runs.next(),
                (_, Some(_)) => live.next(),
            };
            let Some(entry) = next else { return (out, to) };
            if out.len() == limits.entries.max(1) {
                return (out, Some(entry.first()));
            }
            out.push(entry);
        }
    }

    /// The question about the ids from `from` and before `to`, cut to `limits`.
    pub fn ask(&self, from: ItemId, to: Option<ItemId>, limits: &Limits) -> Ask {
        let (entries, to) = self.entries(from, to, limits);
        let mut ask = Ask { from, to, limits: *limits, live: Vec::new(), done: Vec::new() };
        for e in entries {
            match e {
                Entry::Live(t) => ask.live.push(t),
                Entry::Done(r) => ask.done.push(r),
            }
        }
        ask
    }

    /// Answer `ask`, cut to `limits` again: this store may hold more in the range than the other. Changes nothing. The
    /// second part is what the ask's completions change here: log and apply it.
    pub fn answer(&self, ask: &Ask, judge: &Judge<'_>, limits: &Limits) -> (Answer<B>, Vec<Change<B>>) {
        let limits = &Limits { entries: limits.entries.min(ask.limits.entries), bytes: limits.bytes.min(ask.limits.bytes) };
        let theirs: BTreeMap<ItemId, Ticket> = ask.live.iter().map(|t| (t.at.id, *t)).collect();
        let mut their_runs = ask.done.clone();
        their_runs.sort_unstable_by_key(|r| r.first());
        let value = |id: ItemId| -> Option<Value> {
            if let Some(t) = theirs.get(&id) {
                return Some(t.value());
            }
            let i = their_runs.partition_point(|r| r.first() <= id).checked_sub(1)?;
            (their_runs[i].last() >= id).then(|| Value { hop: their_runs[i].hop(), standing: Standing::Done })
        };
        let (entries, mut to) = self.entries(ask.from, ask.to, limits);
        let mut out = Answer { to, live: Vec::new(), done: Vec::new(), want: Vec::new(), took: 0, refused: 0 };
        let mut bytes = 0;
        for e in entries {
            match e {
                Entry::Live(t) if value(t.at.id) < Some(t.value()) => {
                    let Some(body) = self.body(t.at) else { continue };
                    if !out.live.is_empty() && bytes + body.size() > limits.bytes {
                        to = Some(t.at.id);
                        break;
                    }
                    bytes += body.size();
                    out.live.push((t.at, body.clone()));
                }
                Entry::Live(_) => {}
                Entry::Done(r) if their_runs.binary_search_by_key(&r.first(), |t| t.first()).is_ok_and(|i| their_runs[i] == r) => {}
                Entry::Done(r) => out.done.push(r),
            }
        }
        out.to = to;
        let mut changes = Vec::new();
        for run in their_runs.iter().filter_map(|r| r.within(ask.from, to)) {
            let judged = self.admit(run, judge);
            out.took += u32::from(!judged.take.is_empty());
            out.refused += u32::from(judged.refused);
            changes.extend(judged.take.into_iter().map(Change::Done));
        }
        let inside = |id: ItemId| id >= ask.from && to.is_none_or(|to| id < to);
        out.want = theirs.values().filter(|t| inside(t.at.id) && self.value(t.at.id) < Some(t.value())).map(|t| t.at).collect();
        (out, changes)
    }

    /// The items `wanted` that still stand at their hop, in messages cut to `limits`.
    pub fn messages(&self, wanted: impl Iterator<Item = ItemRef>, limits: &Limits) -> Vec<Vec<Change<B>>> {
        let (mut out, mut bytes): (Vec<Vec<Change<B>>>, usize) = (Vec::new(), 0);
        for at in wanted {
            let Some(body) = self.body(at) else { continue };
            let fits = out.last().is_some_and(|m| m.len() < limits.entries.max(1) && bytes + body.size() <= limits.bytes);
            if !fits {
                out.push(Vec::new());
                bytes = 0;
            }
            bytes += body.size();
            if let Some(m) = out.last_mut() {
                m.push(Change::Live { at, body: body.clone() });
            }
        }
        out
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
