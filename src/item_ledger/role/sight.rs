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
    /// The entry's timestamp. Only whether it changed is asked, never what time it says.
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
}

impl Sight {
    pub fn new(node: NodeId, look_ms: u64) -> Sight {
        Sight { node, look_ms, seen: Vec::new(), writes: HashMap::new(), looked: false, heard: false }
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
        Look { others, heard: self.heard || alone, alone, settle_ms, sees_itself }
    }
}
