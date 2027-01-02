//! A ledger and its log, changed together: a change is written down first and held after, or refused and neither.

use super::lease::{At, LeaseTable};
use super::role::{Claim, Doors, Effect, Here, Input, Machine, Stand};
use super::{
    Ack, Applied, Change, Conflict, Cut, History, IdSource, ItemId, ItemRef, Judge, LARGEST_BODY, Ledger, Log, LogConfig, LogError, Offer, Opened, PageError, Rewritten, Standing, Stored, Ticket, TooLong,
    Value,
};
use crate::NodeId;
use crate::sim_seam;
use parking_lot::Mutex;
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;
use tokio::sync::Notify;

/// Why a change was not made. Nothing was: neither written nor held.
#[derive(Debug)]
#[non_exhaustive]
pub enum StoreError {
    /// The item has gone on from that hop, or is done.
    NotFound,
    /// This store does not hold the item, or holds it at an earlier hop. Another store may.
    NotHere,
    /// Another change of this item at this hop is being written. It may yet be refused: ask again.
    Busy,
    /// This store does not serve callers now.
    Shut {
        why: Stand,
        /// The node that serves, if it is known.
        ask_instead: Option<NodeId>,
    },
    /// The item is larger than one may be.
    TooLong(TooLong),
    /// A message from another store that breaks a rule of the pages.
    Page(PageError),
    Log(LogError),
}

impl std::fmt::Display for StoreError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            StoreError::NotFound => f.write_str("the item has gone on from that hop, or is done"),
            StoreError::NotHere => f.write_str("the item is not here, or not yet at that hop"),
            StoreError::Busy => f.write_str("another change of the item is being written"),
            StoreError::Shut { ask_instead: Some(node), .. } => write!(f, "this node does not serve; {node} does"),
            StoreError::Shut { ask_instead: None, .. } => f.write_str("this node does not serve, and knows of none that does"),
            StoreError::TooLong(e) => write!(f, "the item is too large: {e}"),
            StoreError::Page(e) => e.fmt(f),
            StoreError::Log(e) => e.fmt(f),
        }
    }
}

impl std::error::Error for StoreError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            StoreError::TooLong(e) => Some(e),
            StoreError::Page(e) => Some(e),
            StoreError::Log(e) => Some(e),
            _ => None,
        }
    }
}

impl From<LogError> for StoreError {
    fn from(e: LogError) -> Self {
        match e {
            LogError::TooLong(e) => StoreError::TooLong(e),
            e => StoreError::Log(e),
        }
    }
}

/// What a store was opened with.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Opening {
    pub history: History,
    pub cut: Option<Cut>,
    pub kept: Vec<PathBuf>,
    /// While the history is incomplete: the name of the newest damaged file, for
    /// [`RoleConfig::accept_incomplete`](super::role::RoleConfig::accept_incomplete).
    pub lost_with: Option<String>,
}

/// What a message from another store did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct Taken {
    /// Items to queue.
    pub tickets: Vec<Ticket>,
    /// Items that were live here and are done: finished at another store.
    pub ended: Vec<ItemId>,
    /// To be counted and logged.
    pub conflicts: Vec<Conflict>,
    /// For [`Pass::confirm`](super::Pass::confirm) at the sender.
    pub ack: Option<Ack>,
}

/// A put or an advance that was accepted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Placed {
    /// The item, at the hop where it is now.
    pub at: ItemRef,
    /// To queue. `None` where another content of the item stands at that hop: that one was queued when it came.
    pub ticket: Option<Ticket>,
    /// Two contents of the item met at that hop, and one of them was dropped. To be counted and logged.
    pub conflict: Option<Conflict>,
}

/// What [`Store::maintain`] did.
#[derive(Debug, Default)]
#[non_exhaustive]
pub struct Maintained {
    pub rewritten: Option<Rewritten>,
    /// A sync failed, and the rewrite made up for it: nothing is lost, and the disk is not well.
    pub sync_failed: Option<LogError>,
}

struct Inner<B> {
    ledger: Ledger<B>,
    ids: IdSource,
    /// Items whose advance or completion is being written.
    marked: HashSet<ItemId>,
    /// Failed rewrites in a row, and how many calls of `maintain` to pass over before the next.
    failed: u32,
    pass_over: u32,
    leases: LeaseTable,
    /// Nothing is handed out until then.
    rests_until_ms: u64,
    driven: Option<Driven>,
}

/// What a store that a driver runs has besides.
struct Driven {
    doors: Doors,
    /// The node is stopping: shut, whatever the role says.
    stopping: bool,
    /// Changed by callers, applied, and not yet told to the machine.
    changed: Vec<ItemId>,
    /// Puts that passed the doors and are not applied or refused yet. An advance or a completion is among the marked.
    puts: usize,
    wake: Arc<Notify>,
    /// How long after a look its view counts, and until when that is. A process that was stopped, or a runtime that is starved, has
    /// not looked: another store may serve by now, and callers wait for the next look.
    counts_ms: u64,
    counts_until_ms: u64,
}

impl<B> Inner<B> {
    /// Callers may change something here. Without a driver a store is its owner's alone.
    fn open_to_callers(&self) -> Result<(), StoreError> {
        match &self.driven {
            Some(Driven { doors: Doors::Shut { why, ask_instead }, .. }) => Err(StoreError::Shut { why: *why, ask_instead: ask_instead.clone() }),
            Some(Driven { stopping: true, .. }) => Err(StoreError::Shut { why: Stand::Serving, ask_instead: None }),
            Some(driven) if now_ms() > driven.counts_until_ms => Err(StoreError::Shut { why: Stand::Serving, ask_instead: None }),
            _ => Ok(()),
        }
    }
}

/// What the machine said in one step, with what the store says of itself after it.
pub(super) struct Stepped<B> {
    pub effects: Vec<Effect<B>>,
    pub claim: Claim,
}

/// One store of one node.
///
/// **No lock is held while a file is written.** A change is checked and its item marked; it is written; it is applied and
/// the mark taken away. What happens to the item in between can only raise it, so applying it then is right whatever it was.
/// The mark keeps two callers from both being told that they finished one item.
pub struct Store<B> {
    node: String,
    inner: Mutex<Inner<B>>,
    log: Option<Log>,
}

/// Takes the mark away however the change ends.
struct Mark<'a, B> {
    store: &'a Store<B>,
    id: ItemId,
}

impl<B> Drop for Mark<'_, B> {
    fn drop(&mut self) {
        self.store.inner.lock().marked.remove(&self.id);
    }
}

/// A put under way, however it ends.
struct Put<'a, B>(&'a Store<B>);

impl<B> Drop for Put<'_, B> {
    fn drop(&mut self) {
        if let Some(driven) = &mut self.0.inner.lock().driven {
            driven.puts -= 1;
            driven.wake.notify_one();
        }
    }
}

impl<B: Stored> Inner<B> {
    fn renew(&mut self, node: &str) {
        let newest = self.ledger.newest_term().max(Some(self.ids.term()));
        self.ids = IdSource::open(node, newest);
    }

    fn offer(&self, ticket: &Ticket, leased: bool) -> Offer {
        if self.ledger.value(ticket.at.id) != Some(ticket.value()) || leased {
            Offer::Drop
        } else if self.marked.contains(&ticket.at.id) {
            Offer::Keep
        } else {
            Offer::Take
        }
    }

    fn ticket_at(&self, at: ItemRef) -> Option<Ticket> {
        match self.ledger.value(at.id) {
            Some(Value { hop, standing: Standing::Live(print) }) if hop == at.hop => Some(Ticket { at, print }),
            _ => None,
        }
    }
}

/// How long nothing is handed out after a finish that the log did not take.
const REST_MS: u64 = 5_000;

/// This node's clock that only goes forward.
pub(super) fn now_ms() -> u64 {
    sim_seam::mono_now_ns() / 1_000_000
}

impl<B: Stored> Store<B> {
    /// Open the store of `node`: with a log, or for as long as the process lives.
    pub fn open(node: &str, log: Option<&LogConfig>) -> Result<(Store<B>, Opening), LogError> {
        match log {
            Some(config) => Ok(Store::with(node, Log::open(config)?)),
            None => Ok(Store::over(node, Ledger::new(), None, Opening { history: History::New, cut: None, kept: Vec::new(), lost_with: None })),
        }
    }

    pub(super) fn with(node: &str, opened: Opened<B>) -> (Store<B>, Opening) {
        let Opened { log, ledger, history, cut, kept, lost_with } = opened;
        Store::over(node, ledger, Some(log), Opening { history, cut, kept, lost_with })
    }

    fn over(node: &str, ledger: Ledger<B>, log: Option<Log>, opening: Opening) -> (Store<B>, Opening) {
        let ids = IdSource::open(node, ledger.newest_term());
        (Store { node: node.into(), inner: Mutex::new(Inner { ledger, ids, marked: HashSet::new(), failed: 0, pass_over: 0, leases: LeaseTable::default(), rests_until_ms: 0, driven: None }), log }, opening)
    }

    /// Look at what is held, without waiting for a file. **`look` runs under the store's lock:** it must not call the store or
    /// take another lock, and everybody waits for it. For pages: [`Pass::ask`](super::Pass::ask), [`Ledger::answer`].
    pub fn read<R>(&self, look: impl FnOnce(&Ledger<B>, &IdSource) -> R) -> R {
        let inner = self.inner.lock();
        look(&inner.ledger, &inner.ids)
    }

    pub fn log(&self) -> Option<&Log> {
        self.log.as_ref()
    }

    /// Issue ids of a new term from here on: this node was a mirror and takes the role, to fill or to serve. **Not when a
    /// store that filled starts to serve:** a new term would void every pass that it waited for.
    pub fn new_term(&self) {
        self.inner.lock().renew(&self.node);
    }

    /// From here on the doors are the machine's, and shut until it opens them. `wake` is notified when a caller has changed
    /// something.
    pub(super) fn begin_to_drive(&self, wake: Arc<Notify>, look_ms: u64) {
        self.inner.lock().driven = Some(Driven { doors: Doors::Shut { why: Stand::Candidate, ask_instead: None }, stopping: false, changed: Vec::new(), puts: 0, wake, counts_ms: super::role::view_counts_ms(look_ms), counts_until_ms: u64::MAX });
    }

    /// As a store that serves, and that looked last so that its view counts until `counts_until_ms`.
    #[cfg(test)]
    pub(super) fn serves_until(&self, counts_until_ms: u64) {
        self.begin_to_drive(Arc::default(), 1);
        let mut inner = self.inner.lock();
        let driven = inner.driven.as_mut().unwrap();
        (driven.doors, driven.counts_until_ms) = (Doors::Open, counts_until_ms);
    }

    /// No more callers, whatever the role is: what was accepted can still go to the mirrors.
    pub(super) fn stop(&self) {
        if let Some(driven) = &mut self.inner.lock().driven {
            driven.stopping = true;
        }
    }

    /// Callers' changes that passed the doors and are still being written: each may yet be accepted.
    pub(super) fn under_way(&self) -> usize {
        let inner = self.inner.lock();
        inner.marked.len() + inner.driven.as_ref().map_or(0, |d| d.puts)
    }

    /// Give the machine what callers changed and then `input`, in one step of the store: doors, leases and a new term take
    /// effect before anybody else sees the store.
    pub(super) fn step(&self, machine: &mut Machine<B>, input: Option<Input<B>>) -> Stepped<B> {
        let (log_accepts, incomplete) = self.log.as_ref().map_or((true, false), |log| (log.accepts(), log.is_incomplete()));
        let (now_ms, wall_ms) = (now_ms(), sim_seam::wall_now_ms());
        let mut inner = self.inner.lock();
        let inner = &mut *inner;
        let changed = inner.driven.as_mut().map(|d| std::mem::take(&mut d.changed)).unwrap_or_default();
        if let (Some(Input::Look(_)), Some(driven)) = (&input, &mut inner.driven) {
            driven.counts_until_ms = now_ms.saturating_add(driven.counts_ms);
        }
        let mut inputs = Vec::with_capacity(3);
        inputs.extend(input);
        inputs.extend((!changed.is_empty()).then_some(Input::Changed(changed)));
        let mut effects = Vec::new();
        while let Some(input) = inputs.pop() {
            let leases = At { table: &inner.leases, now_ms };
            let here = Here { ledger: &inner.ledger, ids: &inner.ids, leases: &leases, log_accepts, incomplete, now_ms, wall_ms };
            for effect in machine.step(&here, input) {
                match effect {
                    Effect::NewTerm => {
                        inner.renew(&self.node);
                        inputs.push(Input::Drawn);
                    }
                    Effect::Lease((at, left_ms)) => inner.leases.hold(at, now_ms.saturating_add(left_ms)),
                    Effect::Doors(doors) => {
                        if let Some(driven) = &mut inner.driven {
                            driven.doors = doors.clone();
                        }
                        effects.push(Effect::Doors(doors));
                    }
                    other => effects.push(other),
                }
            }
        }
        let leases = At { table: &inner.leases, now_ms };
        let here = Here { ledger: &inner.ledger, ids: &inner.ids, leases: &leases, log_accepts, incomplete, now_ms, wall_ms };
        Stepped { effects, claim: machine.claim(&here) }
    }

    /// What the machine's operator sees.
    pub(super) fn status(&self, machine: &Machine<B>) -> super::role::Status {
        let (log_accepts, incomplete) = self.log.as_ref().map_or((true, false), |log| (log.accepts(), log.is_incomplete()));
        let (now_ms, wall_ms) = (now_ms(), sim_seam::wall_now_ms());
        let inner = self.inner.lock();
        let leases = At { table: &inner.leases, now_ms };
        machine.status(&Here { ledger: &inner.ledger, ids: &inner.ids, leases: &leases, log_accepts, incomplete, now_ms, wall_ms })
    }

    /// Work that could not be finished is not handed out: the log refuses, or it did not take a finish a moment ago. Only for that moment, since
    /// what is finished makes room.
    fn hands_out(&self, inner: &Inner<B>, now_ms: u64) -> Result<(), StoreError> {
        inner.open_to_callers()?;
        let refuses = self.log.as_ref().is_some_and(|log| log.refusing().is_some());
        if refuses || now_ms < inner.rests_until_ms { Err(StoreError::Shut { why: Stand::Serving, ask_instead: None }) } else { Ok(()) }
    }

    /// A finish was not written: see [`hands_out`](Self::hands_out).
    fn rest(&self, e: &StoreError) {
        if matches!(e, StoreError::Log(_)) {
            self.inner.lock().rests_until_ms = now_ms().saturating_add(REST_MS);
        }
    }

    /// Hand out the item of `ticket` for `for_ms`: with [`Offer::Take`] the caller has it, and nobody else until it is
    /// finished, [given back](Self::give_back) or the time is up. Refused where the store does not serve, **and while its log takes no
    /// finish**: the work would be done for nothing.
    pub fn lease(&self, ticket: &Ticket, for_ms: u64) -> Result<Offer, StoreError> {
        let now_ms = now_ms();
        let mut inner = self.inner.lock();
        self.hands_out(&inner, now_ms)?;
        let offer = inner.offer(ticket, inner.leases.runs(ticket.at, now_ms));
        if offer == Offer::Take {
            inner.leases.hold(ticket.at, now_ms.saturating_add(for_ms));
        }
        Ok(offer)
    }

    /// The caller does not want the item after all. Its ticket, to queue again, if the lease still ran.
    pub fn give_back(&self, at: ItemRef) -> Option<Ticket> {
        let mut inner = self.inner.lock();
        if inner.leases.release(at) { inner.ticket_at(at) } else { None }
    }

    /// Somebody has the item, or had it until a moment ago and [`lapsed`](Self::lapsed) has not said so yet: here, or at another store that
    /// gave way to this one.
    pub fn is_out(&self, at: ItemRef) -> bool {
        self.inner.lock().leases.has(at)
    }

    /// The items whose lease has run out since the last call and that are still to be done: to queue again.
    pub fn lapsed(&self) -> Vec<Ticket> {
        let now_ms = now_ms();
        let mut inner = self.inner.lock();
        inner.leases.ended(now_ms).into_iter().filter_map(|at| inner.ticket_at(at)).collect()
    }

    /// How long until the next lease runs out.
    pub fn next_lapse_ms(&self) -> Option<u64> {
        self.inner.lock().leases.next_end().map(|end| end.saturating_sub(now_ms()))
    }

    /// How many items are out.
    pub fn leased(&self) -> usize {
        self.inner.lock().leases.len()
    }

    /// Every item that nobody has, in id order: for the lanes of a store that begins to serve.
    pub fn waiting(&self) -> Vec<(Ticket, B)> {
        self.waiting_where(|_| true)
    }

    /// Those of them that `pick` chooses. It runs under the store's lock, for every item: it must not call the store or take a lock.
    pub fn waiting_where(&self, pick: impl Fn(&B) -> bool) -> Vec<(Ticket, B)> {
        let now_ms = now_ms();
        let inner = self.inner.lock();
        inner.ledger.live().filter(|(t, b)| pick(b) && !inner.leases.runs(t.at, now_ms)).map(|(t, b)| (t, b.clone())).collect()
    }

    /// Hand out the first item, in id order, that `pick` chooses and nobody has: for a companion without lanes. Two that ask at once
    /// never get the same one. `pick` as in [`waiting_where`](Self::waiting_where).
    pub fn lease_first(&self, pick: impl Fn(&B) -> bool, for_ms: u64) -> Result<Option<(Ticket, B)>, StoreError> {
        let now_ms = now_ms();
        let mut inner = self.inner.lock();
        self.hands_out(&inner, now_ms)?;
        let free = |t: &Ticket| !inner.leases.runs(t.at, now_ms) && !inner.marked.contains(&t.at.id);
        let first = inner.ledger.live().find(|(t, b)| free(t) && pick(b)).map(|(t, b)| (t, b.clone()));
        if let Some((ticket, _)) = &first {
            inner.leases.hold(ticket.at, now_ms.saturating_add(for_ms));
        }
        Ok(first)
    }

    /// Somebody has the item at that hop.
    pub fn is_leased(&self, at: ItemRef) -> bool {
        let now_ms = now_ms();
        self.inner.lock().leases.runs(at, now_ms)
    }

    /// How many live items nobody has, and how many somebody has.
    pub fn counts(&self) -> (usize, usize) {
        let now_ms = now_ms();
        let inner = self.inner.lock();
        let out = inner.leases.running(now_ms).filter(|at| inner.ticket_at(*at).is_some()).count();
        (inner.ledger.live_len() - out, out)
    }

    /// Every item that somebody has: for a store that begins to serve, to which a former primary's leases came.
    pub fn handed_out(&self) -> Vec<(Ticket, B)> {
        let now_ms = now_ms();
        let inner = self.inner.lock();
        inner.ledger.live().filter(|(t, _)| inner.leases.runs(t.at, now_ms)).map(|(t, b)| (t, b.clone())).collect()
    }

    /// The content of the item, while it is live at that hop.
    pub fn body(&self, at: ItemRef) -> Option<B> {
        self.inner.lock().ledger.body(at).cloned()
    }

    /// A new item at hop 0.
    pub fn put(&self, body: B) -> Result<Placed, StoreError> {
        fits(&body)?;
        let _put;
        let id = {
            let mut inner = self.inner.lock();
            inner.open_to_callers()?;
            if let Some(driven) = &mut inner.driven {
                driven.puts += 1;
            }
            _put = Put(self);
            match inner.ids.issue() {
                Some(id) => id,
                None => {
                    inner.ids = IdSource::open(&self.node, Some(inner.ids.term()));
                    inner.ids.issue().ok_or(StoreError::NotHere)?
                }
            }
        };
        let at = ItemRef { id, hop: 0 };
        self.place(at, body)
    }

    /// The item at `at` goes on to the next hop as `body`.
    pub fn advance(&self, at: ItemRef, body: B) -> Result<Placed, StoreError> {
        fits(&body)?;
        let next = at.next().ok_or(StoreError::NotFound)?;
        let _mark = self.mark(at)?;
        self.place(next, body).inspect_err(|e| self.rest(e))
    }

    fn place(&self, at: ItemRef, body: B) -> Result<Placed, StoreError> {
        let did = self.commit(vec![Change::Live { at, body }], true)?.into_iter().next().unwrap_or_default();
        Ok(Placed { at, ticket: did.ticket, conflict: did.conflict })
    }

    /// The item at `at` is done.
    pub fn finish(&self, at: ItemRef) -> Result<(), StoreError> {
        let _mark = self.mark(at)?;
        self.commit(vec![Change::Done(super::Run::one(at))], true).inspect_err(|e| self.rest(e))?;
        Ok(())
    }

    /// Take in a message of changes from another store.
    pub fn receive(&self, message: Vec<Change<B>>, now_ms: u64) -> Result<Taken, StoreError> {
        let got = {
            let inner = self.inner.lock();
            inner.ledger.receive(message, &Judge::new(now_ms, &inner.ids)).map_err(StoreError::Page)?
        };
        let mut taken = self.carry(got.take)?;
        taken.ack = Some(got.ack);
        Ok(taken)
    }

    /// Take in changes that were judged already, before what they came with is answered or confirmed: a [`Step`](super::Step)'s, or the second part of an
    /// [answer](Ledger::answer).
    pub fn carry(&self, changes: Vec<Change<B>>) -> Result<Taken, StoreError> {
        let mut taken = Taken::default();
        for did in self.commit(changes, false)? {
            taken.tickets.extend(did.ticket);
            taken.conflicts.extend(did.conflict);
            taken.ended.extend(did.ended);
        }
        Ok(taken)
    }

    /// What to do with a ticket that comes up in its lane. `leased`: somebody has the item. Its ticket arrives again when the
    /// lease ends. A kept ticket is free when the change that keeps it returns: that caller wakes the takes that wait.
    pub fn offer(&self, ticket: &Ticket, leased: bool) -> Offer {
        self.inner.lock().offer(ticket, leased)
    }

    /// Sync the log, and rewrite it when that is worth it or needed. **Blocks on the disk:** call it off the runtime, about
    /// every second. After a rewrite that failed it passes over 2, 4, 8 … up to 64 calls.
    pub fn maintain(&self) -> Result<Maintained, LogError> {
        let Some(log) = &self.log else { return Ok(Maintained::default()) };
        log.look_for_room();
        let synced = if log.refusing().is_none() { log.sync() } else { Ok(()) };
        let due = {
            let mut inner = self.inner.lock();
            inner.pass_over = inner.pass_over.saturating_sub(1);
            inner.pass_over == 0
        };
        let due = due && log.wants_rewrite(self.needs());
        if !due {
            return synced.map(|()| Maintained::default());
        }
        let done = log.rewrite();
        let mut inner = self.inner.lock();
        inner.failed = if done.is_ok() { 0 } else { (inner.failed + 1).min(6) };
        inner.pass_over = if inner.failed == 0 { 0 } else { (1 << inner.failed) + 1 };
        Ok(Maintained { rewritten: Some(done?), sync_failed: synced.err() })
    }

    /// What the log would be, rewritten, in bytes.
    fn needs(&self) -> u64 {
        let inner = self.inner.lock();
        super::log::needs(&inner.ledger)
    }

    fn mark(&self, at: ItemRef) -> Result<Mark<'_, B>, StoreError> {
        let mut inner = self.inner.lock();
        inner.open_to_callers()?;
        match inner.ledger.value(at.id) {
            Some(Value { hop, standing: Standing::Live(_) }) if hop == at.hop => {}
            Some(Value { hop, .. }) if hop >= at.hop => return Err(StoreError::NotFound),
            _ => return Err(StoreError::NotHere),
        }
        if !inner.marked.insert(at.id) {
            return Err(StoreError::Busy);
        }
        Ok(Mark { store: self, id: at.id })
    }

    /// Write, then hold. `by_a_caller`: the machine is told of it, after it is held and never before.
    fn commit(&self, changes: Vec<Change<B>>, by_a_caller: bool) -> Result<Vec<Applied>, StoreError> {
        if let Some(log) = &self.log {
            log.append(&changes)?;
        }
        let mut inner = self.inner.lock();
        let inner = &mut *inner;
        let mut told = Vec::new();
        let did = changes
            .into_iter()
            .map(|change| {
                let at = match &change {
                    Change::Live { at, .. } => {
                        inner.ids.step_over(at.id);
                        *at
                    }
                    Change::Done(run) => ItemRef { id: run.first(), hop: run.hop() },
                };
                if by_a_caller {
                    told.push(at.id);
                    // the lease was on what the item was before this
                    let before = if matches!(change, Change::Done(_)) { Some(at.hop) } else { at.hop.checked_sub(1) };
                    if let Some(hop) = before {
                        inner.leases.release(ItemRef { hop, ..at });
                    }
                }
                inner.ledger.apply(change)
            })
            .collect();
        if let Some(driven) = inner.driven.as_mut().filter(|_| !told.is_empty()) {
            driven.changed.append(&mut told);
            driven.wake.notify_one();
        }
        Ok(did)
    }
}

fn fits<B: Stored>(body: &B) -> Result<(), StoreError> {
    if body.size() > LARGEST_BODY { Err(StoreError::TooLong(TooLong { bytes: body.size(), most: LARGEST_BODY })) } else { Ok(()) }
}
