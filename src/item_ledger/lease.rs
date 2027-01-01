//! Who has which item, and until when. It is under the store's lock, with the ledger and the doors.

use super::ItemRef;
use super::role::{Lease, Leases};
use std::collections::{BTreeSet, HashMap};

/// Times are this node's clock that only goes forward, in milliseconds.
#[derive(Debug, Default)]
pub(super) struct LeaseTable {
    until: HashMap<ItemRef, u64>,
    by_end: BTreeSet<(u64, ItemRef)>,
}

impl LeaseTable {
    /// The item is leased until `end`, or for longer if it already was.
    pub fn hold(&mut self, at: ItemRef, end: u64) {
        match self.until.get(&at) {
            Some(was) if *was >= end => {}
            _ => {
                self.release(at);
                self.until.insert(at, end);
                self.by_end.insert((end, at));
            }
        }
    }

    pub fn release(&mut self, at: ItemRef) -> bool {
        let was = self.until.remove(&at);
        was.is_some_and(|end| self.by_end.remove(&(end, at)))
    }

    /// Somebody has the item, or had it until a moment ago: a lease that is over stands until [`ended`](Self::ended) takes it out.
    pub fn has(&self, at: ItemRef) -> bool {
        self.until.contains_key(&at)
    }

    pub fn runs(&self, at: ItemRef, now_ms: u64) -> bool {
        self.until.get(&at).is_some_and(|end| *end > now_ms)
    }

    /// Take out those that have ended.
    pub fn ended(&mut self, now_ms: u64) -> Vec<ItemRef> {
        let mut out = Vec::new();
        while let Some((end, at)) = self.by_end.first().copied()
            && end <= now_ms
        {
            self.by_end.pop_first();
            self.until.remove(&at);
            out.push(at);
        }
        out
    }

    pub fn running(&self, now_ms: u64) -> impl Iterator<Item = ItemRef> + '_ {
        self.by_end.iter().filter(move |(end, _)| *end > now_ms).map(|(_, at)| *at)
    }

    pub fn next_end(&self) -> Option<u64> {
        self.by_end.first().map(|e| e.0)
    }

    pub fn len(&self) -> usize {
        self.until.len()
    }
}

/// The table at one moment, as the machine reads it.
pub(super) struct At<'a> {
    pub table: &'a LeaseTable,
    pub now_ms: u64,
}

impl Leases for At<'_> {
    fn left_ms(&self, at: ItemRef) -> Option<u64> {
        self.table.until.get(&at).and_then(|end| end.checked_sub(self.now_ms)).filter(|left| *left > 0)
    }

    fn running(&self) -> Vec<Lease> {
        self.table.by_end.iter().filter(|(end, _)| *end > self.now_ms).map(|(end, at)| (*at, end - self.now_ms)).collect()
    }
}
