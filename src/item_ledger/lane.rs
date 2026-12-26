//! The order in which a primary offers what is live.

use super::{Fingerprint, ItemRef};
use std::collections::VecDeque;

/// A live item as a lane or a page names it: at its hop, with the content that stood there.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Ticket {
    pub at: ItemRef,
    pub print: Fingerprint,
}

/// One lane's queue. It holds tickets, not items. The ledger decides what is live, so a ticket whose item has gone on, is
/// done, or was replaced by another content is passed over when it comes up, and nothing ever has to be searched for and
/// removed.
///
/// **The order:** as items arrive. Items that come in one page join at the back, in id order. A store that is opened, or
/// that takes over as primary, starts its lanes in id order, which is the order of the items' **first put**, not of their
/// arrival in the lane's stage.
#[derive(Clone, Debug, Default)]
pub struct Lane {
    queue: VecDeque<Ticket>,
}

impl Lane {
    /// The lane of a store that is opened or takes over.
    pub fn in_id_order(tickets: impl IntoIterator<Item = Ticket>) -> Lane {
        let mut lane = Lane::default();
        lane.join(tickets);
        lane
    }

    /// One item arrives: a put, an advance, or a lease that ended.
    pub fn arrive(&mut self, ticket: Ticket) {
        self.queue.push_back(ticket);
    }

    /// A hand-off that failed goes back to the front.
    pub fn put_back(&mut self, ticket: Ticket) {
        self.queue.push_front(ticket);
    }

    /// The items of one page arrive.
    pub fn join(&mut self, tickets: impl IntoIterator<Item = Ticket>) {
        let mut page: Vec<Ticket> = tickets.into_iter().collect();
        page.sort_unstable_by_key(|t| t.at);
        self.queue.extend(page);
    }

    /// The next item that `free` accepts: it still stands as the ticket says, and nobody has a lease on it. Tickets that
    /// `free` turns down are dropped.
    pub fn next(&mut self, mut free: impl FnMut(&Ticket) -> bool) -> Option<Ticket> {
        while let Some(t) = self.queue.pop_front() {
            if free(&t) {
                return Some(t);
            }
        }
        None
    }

    /// Tickets held, stale ones included: an upper bound of what the lane can offer.
    pub fn tickets(&self) -> usize {
        self.queue.len()
    }
}
