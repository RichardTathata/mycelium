//! Which advertisements count.

use super::claim::Claim;
use super::machine::Look;
use crate::NodeId;
use crate::item_ledger::Term;
use std::collections::HashMap;

/// An advertisement that is not renewed for this many looks is over.
pub const LAPSE_LOOKS: u64 = 3;

/// How long what a node saw at a look counts for itself: as long as an advertisement counts for others, and 3 s at least, which a busy
/// machine may take.
pub fn view_counts_ms(look_ms: u64) -> u64 {
    (LAPSE_LOOKS * look_ms).max(3_000)
}

/// What this node's store holds under one node's key for one of its lives: read as it is, whether or not it resolves.
#[derive(Clone, Debug)]
pub struct Advert {
    pub node: NodeId,
    /// The entry's timestamp. Whether it changed says that its node lives; the time it says, only which of two nodes is ahead.
    pub stamp: u64,
    pub claim: Claim,
}

/// Turns the advertisements that are there into a view.
///
/// **An advertisement counts while it is renewed**, by this node's own clock that only goes forward, and not by comparing its
/// timestamp with the time. One peer whose clock is ahead draws every node's hybrid clock along, and by timestamps no
/// advertisement of anybody would count then: each node would see nobody, take itself for alone, and serve.
///
/// **Its own advertisement is the test of its sight.** A node that does not find it, in its present life, may not conclude
/// that nobody is there: [`Look::sees_itself`] says so.
///
/// **Each life of a node has a key of its own**, so that what an earlier one wrote, with a stamp of a clock that was ahead,
/// cannot stand in the way of what the present one says. Of several that a node has, the one written last counts.
/// One key: the stamp, and when it was first seen here.
#[derive(Debug)]
struct Watched {
    node: NodeId,
    term: Option<Term>,
    stamp: u64,
    since: u64,
}

#[derive(Debug)]
pub struct Sight {
    node: NodeId,
    look_ms: u64,
    seen: Vec<Watched>,
    /// How often each node has written since it was first seen, in all its lives. It never falls, also when what an earlier life wrote
    /// is removed.
    writes: HashMap<NodeId, u64>,
    looked: bool,
    heard: bool,
    /// `max_clock_drift_ms`; 0: no node refuses a stamp.
    drift_ms: u64,
    /// It was ahead at the last look.
    ahead: bool,
}

impl Sight {
    pub fn new(node: NodeId, look_ms: u64) -> Sight {
        Sight { node, look_ms, seen: Vec::new(), writes: HashMap::new(), looked: false, heard: false, drift_ms: 0, ahead: false }
    }

    /// Its node's `max_clock_drift_ms`.
    pub fn drift(self, drift_ms: u64) -> Sight {
        Sight { drift_ms, ..self }
    }

    /// The store that this one is ahead of, the furthest, and by how much: what this node writes may be refused there as stamped too far ahead
    /// ([`Hlc::admit`](mycelium_core::hlc::Hlc::admit)), and then that store cannot know of this one, while this one sees it. Only a store that could
    /// serve counts, and only one that was seen to write again.
    ///
    /// By the stamps of both, since those are what is refused; they stay ahead when a clock is set right. A stamp is refused from twice
    /// the drift bound on, and the other's may itself be one bound ahead of its clock, drawn along. So it begins below one bound; and ends well
    /// below that, so that it does not come and go.
    fn ahead_of(&mut self, adverts: &[Advert], term: Option<Term>, others: &[(NodeId, Claim, u64)]) -> Option<(NodeId, u64)> {
        let wall = |stamp: u64| mycelium_core::hlc::physical_ms(stamp);
        let mine = adverts.iter().find(|a| a.node == self.node && a.claim.term == term).map(|a| wall(a.stamp));
        let from = self.drift_ms / 4 * if self.ahead { 2 } else { 3 };
        let could = others.iter().filter(|(_, c, writes)| *writes > 1 && c.accepts && c.whole);
        let by = could.filter_map(|(n, c, _)| {
            let theirs = adverts.iter().find(|a| a.node == *n && a.claim.term == c.term)?;
            Some((n.clone(), mine?.saturating_sub(wall(theirs.stamp))))
        });
        let furthest = by.max_by_key(|b| b.1).filter(|b| from > 0 && b.1 > from);
        self.ahead = furthest.is_some();
        furthest
    }

    /// One look. `term`: this node's present life, `None` while it reads its log. `alone`: there is nobody to hear.
    pub fn look(&mut self, adverts: Vec<Advert>, term: Option<Term>, alone: bool, settle_ms: u64, now_ms: u64) -> Look {
        for Advert { node, stamp, claim } in &adverts {
            match self.seen.iter_mut().find(|s| s.node == *node && s.term == claim.term) {
                Some(seen) if seen.stamp == *stamp => {}
                known => {
                    // what was there at the first look may be from this node's own log: nobody was heard by that
                    self.heard |= self.looked && *node != self.node;
                    *self.writes.entry(node.clone()).or_default() += 1;
                    match known {
                        Some(seen) => (seen.stamp, seen.since) = (*stamp, now_ms),
                        None => self.seen.push(Watched { node: node.clone(), term: claim.term, stamp: *stamp, since: now_ms }),
                    }
                }
            }
        }
        self.seen.retain(|s| adverts.iter().any(|a| a.node == s.node && a.claim.term == s.term));
        let counts = |s: &&Watched| now_ms - s.since <= LAPSE_LOOKS * self.look_ms;
        let sees_itself = self.seen.iter().filter(counts).any(|s| s.node == self.node && s.term == term);
        let mut others: Vec<(NodeId, Claim, u64)> = Vec::new();
        for Advert { node, claim, .. } in adverts.iter().filter(|a| a.node != self.node) {
            if others.iter().any(|o| o.0 == *node) {
                continue;
            }
            let last = self.seen.iter().filter(counts).filter(|s| s.node == *node).max_by_key(|s| (s.since, s.term));
            let Some(last) = last else { continue };
            // a node that began another life was not away: each of its lives counts as writing on
            let writes = self.writes.get(node).copied().unwrap_or_default();
            let of_last = adverts.iter().find(|a| a.node == *node && a.claim.term == last.term);
            others.push((node.clone(), of_last.map_or(claim, |a| &a.claim).clone(), writes));
        }
        self.looked = true;
        let ahead_of = self.ahead_of(&adverts, term, &others);
        Look { others, heard: self.heard || alone, alone, settle_ms, sees_itself, ahead_of }
    }
}
