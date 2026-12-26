//! A ledger and its log, changed together: a change is written down first and held after, or refused and neither.

use super::{
    Ack, Applied, Change, Conflict, Cut, History, IdSource, ItemId, ItemRef, Judge, LARGEST_BODY, Ledger, Log, LogConfig, LogError, Offer, Opened, PageError, Rewritten, Standing, Stored, Ticket, TooLong,
    Value,
};
use parking_lot::Mutex;
use std::collections::HashSet;
use std::path::PathBuf;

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
}

/// What a message from another store did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct Taken {
    /// Items to queue.
    pub tickets: Vec<Ticket>,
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

impl<B: Stored> Store<B> {
    /// Open the store of `node`: with a log, or for as long as the process lives.
    pub fn open(node: &str, log: Option<&LogConfig>) -> Result<(Store<B>, Opening), LogError> {
        match log {
            Some(config) => Ok(Store::with(node, Log::open(config)?)),
            None => Ok(Store::over(node, Ledger::new(), None, Opening { history: History::New, cut: None, kept: Vec::new() })),
        }
    }

    pub(super) fn with(node: &str, opened: Opened<B>) -> (Store<B>, Opening) {
        let Opened { log, ledger, history, cut, kept } = opened;
        Store::over(node, ledger, Some(log), Opening { history, cut, kept })
    }

    fn over(node: &str, ledger: Ledger<B>, log: Option<Log>, opening: Opening) -> (Store<B>, Opening) {
        let ids = IdSource::open(node, ledger.newest_term());
        (Store { node: node.into(), inner: Mutex::new(Inner { ledger, ids, marked: HashSet::new(), failed: 0, pass_over: 0 }), log }, opening)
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
        let mut inner = self.inner.lock();
        let newest = inner.ledger.newest_term().max(Some(inner.ids.term()));
        inner.ids = IdSource::open(&self.node, newest);
    }

    /// A new item at hop 0.
    pub fn put(&self, body: B) -> Result<Placed, StoreError> {
        fits(&body)?;
        let id = {
            let mut inner = self.inner.lock();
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
        self.place(next, body)
    }

    fn place(&self, at: ItemRef, body: B) -> Result<Placed, StoreError> {
        let did = self.commit(vec![Change::Live { at, body }])?.into_iter().next().unwrap_or_default();
        Ok(Placed { at, ticket: did.ticket, conflict: did.conflict })
    }

    /// The item at `at` is done.
    pub fn finish(&self, at: ItemRef) -> Result<(), StoreError> {
        let _mark = self.mark(at)?;
        self.commit(vec![Change::Done(super::Run::one(at))])?;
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
        for did in self.commit(changes)? {
            taken.tickets.extend(did.ticket);
            taken.conflicts.extend(did.conflict);
        }
        Ok(taken)
    }

    /// What to do with a ticket that comes up in its lane. `leased`: somebody has the item. Its ticket arrives again when the
    /// lease ends. A kept ticket is free when the change that keeps it returns: that caller wakes the takes that wait.
    pub fn offer(&self, ticket: &Ticket, leased: bool) -> Offer {
        let inner = self.inner.lock();
        if inner.ledger.value(ticket.at.id) != Some(ticket.value()) || leased {
            Offer::Drop
        } else if inner.marked.contains(&ticket.at.id) {
            Offer::Keep
        } else {
            Offer::Take
        }
    }

    /// Sync the log, and rewrite it when that is worth it or needed. **Blocks on the disk:** call it off the runtime, about
    /// every second. After a rewrite that failed it passes over 2, 4, 8 … up to 64 calls.
    pub fn maintain(&self) -> Result<Maintained, LogError> {
        let Some(log) = &self.log else { return Ok(Maintained::default()) };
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

    /// Write, then hold.
    fn commit(&self, changes: Vec<Change<B>>) -> Result<Vec<Applied>, StoreError> {
        if let Some(log) = &self.log {
            log.append(&changes)?;
        }
        let mut inner = self.inner.lock();
        Ok(changes
            .into_iter()
            .map(|change| {
                if let Change::Live { at, .. } = &change {
                    inner.ids.step_over(at.id);
                }
                inner.ledger.apply(change)
            })
            .collect())
    }
}

fn fits<B: Stored>(body: &B) -> Result<(), StoreError> {
    if body.size() > LARGEST_BODY { Err(StoreError::TooLong(TooLong { bytes: body.size(), most: LARGEST_BODY })) } else { Ok(()) }
}
