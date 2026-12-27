//! The ids that changed at a primary and that one other store has yet to hear of.

use super::claim::Request;
use super::copy::Pace;
use crate::item_ledger::{Body, Change, ItemId, Ledger, Term, Value};
use std::collections::BTreeSet;

/// Past this many ids a list is given up, and its mirror makes a pass instead.
pub const LIST_IDS: usize = 65_536;

/// It holds ids, not values: each item is sent as it stands when it is sent, so what changes ten times in between crosses once.
#[derive(Debug)]
pub(super) struct List {
    /// The life of the store it is for.
    pub to: Term,
    /// Goes up when the list is given up: what changed since the last number was read may be lost.
    pub number: u64,
    /// The look at which it was last given up, and how often it has been.
    pub given_up: Option<(u64, u64)>,
    /// The look at which that store was last heard.
    pub heard: u64,
    ids: BTreeSet<ItemId>,
    /// The message under way: its call, and what stood under each id when it was made.
    sending: Option<(u64, Vec<(ItemId, Value)>)>,
    /// No message before this look: the last one was refused, or was one item and got no answer.
    not_before: u64,
    pace: Pace,
}

impl List {
    pub fn new(to: Term, number: u64, heard: u64, pace: Pace) -> List {
        List { to, number, given_up: None, heard, ids: BTreeSet::new(), sending: None, not_before: 0, pace }
    }

    /// `true`: that was too many, and the list was given up.
    pub fn add(&mut self, ids: impl IntoIterator<Item = ItemId>, look: u64) -> bool {
        self.ids.extend(ids);
        if self.ids.len() <= LIST_IDS {
            return false;
        }
        self.ids.clear();
        self.number += 1;
        self.given_up = Some((look, self.given_up.map_or(0, |g| g.1) + 1));
        true
    }

    pub fn has(&self, id: ItemId) -> bool {
        self.ids.contains(&id)
    }

    pub fn len(&self) -> usize {
        self.ids.len()
    }

    pub fn wait_ms(&self) -> u64 {
        self.pace.wait_ms
    }

    /// The next message, if one is due and none is under way.
    pub fn next<B: Body>(&mut self, ledger: &Ledger<B>, of: Term, call: u64, look: u64) -> Option<Request<B>> {
        if self.sending.is_some() || look < self.not_before || self.ids.is_empty() {
            return None;
        }
        let mut ids = self.ids.iter().copied().peekable();
        let changes = ledger.message(&mut ids, &self.pace.limits);
        let listed = |c: &Change<B>| match c {
            Change::Live { at, .. } => at.id,
            Change::Done(run) => run.first(),
        };
        let sent = changes.iter().map(listed).filter_map(|id| ledger.value(id).map(|v| (id, v))).collect();
        self.sending = Some((call, sent));
        Some(Request::Values { to: self.to, of, changes, leases: Vec::new() })
    }

    pub fn is_waiting_for(&self, call: u64) -> bool {
        self.sending.as_ref().is_some_and(|s| s.0 == call)
    }

    /// The other store has them. An id that changed again meanwhile stays.
    pub fn answered<B: Body>(&mut self, ledger: &Ledger<B>) {
        for (id, sent) in self.sending.take().into_iter().flat_map(|s| s.1) {
            if ledger.value(id) == Some(sent) {
                self.ids.remove(&id);
            }
        }
        self.pace.answered();
    }

    /// No answer: again, and less of it. One item that got none waits for the next look.
    pub fn unanswered(&mut self, look: u64) {
        self.sending = None;
        if self.pace.at_least() {
            self.not_before = look + 1;
        }
        self.pace.unanswered();
    }

    /// The other store cannot take it now: the same at the next look.
    pub fn refused(&mut self, look: u64) {
        self.sending = None;
        self.not_before = look + 1;
    }
}
