//! Which advertisements count.

use super::claim::Claim;
use super::machine::Look;
use super::peers::Peers;
use crate::NodeId;
use crate::item_ledger::Term;

/// An advertisement that is not renewed for this many looks is over.
pub const LAPSE_LOOKS: u64 = 3;

/// What this node's store holds under one node's key: read as it is, whether or not it resolves.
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
#[derive(Debug)]
pub struct Sight {
    node: NodeId,
    look_ms: u64,
    /// Of each node: the stamp, when it was first seen here, and how many were.
    seen: Peers<(u64, u64, u64)>,
    looked: bool,
    heard: bool,
}

impl Sight {
    pub fn new(node: NodeId, look_ms: u64) -> Sight {
        Sight { node, look_ms, seen: Peers::default(), looked: false, heard: false }
    }

    /// One look. `term`: this node's present life, `None` while it reads its log. `alone`: there is nobody to hear.
    pub fn look(&mut self, adverts: Vec<Advert>, term: Option<Term>, alone: bool, settle_ms: u64, now_ms: u64) -> Look {
        let mut others = Vec::new();
        let mut sees_itself = false;
        for Advert { node, stamp, claim } in &adverts {
            let (since, writes) = match self.seen.get(node) {
                Some((was, since, writes)) if was == stamp => (*since, *writes),
                was => {
                    let writes = was.map_or(1, |w| w.2 + 1);
                    // what was there at the first look may be from this node's own log: nobody was heard by that
                    self.heard |= self.looked && *node != self.node;
                    self.seen.set(node, (*stamp, now_ms, writes));
                    (now_ms, writes)
                }
            };
            if now_ms - since > LAPSE_LOOKS * self.look_ms {
                continue;
            }
            if *node == self.node {
                sees_itself = claim.term == term;
            } else {
                others.push((node.clone(), claim.clone(), writes));
            }
        }
        self.seen.retain(|node, _| adverts.iter().any(|a| a.node == *node));
        self.looked = true;
        Look { others, heard: self.heard || alone, alone, settle_ms, sees_itself }
    }
}
