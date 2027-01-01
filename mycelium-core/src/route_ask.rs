//! **A node that nobody forwards to asks for a route** (#922): what it asks, when, and whom a member keeps for it.
//!
//! No forwarder can promise that somebody forwards to a peer, since none knows the others' views (#917). The peer can tell, about
//! itself: it receives no forwarded frame, neither a write nor a signal, and its state pulls bring what no frame had brought. It then asks a few members, each of
//! which promises only its own forwarding, for a time it bounds itself.

use crate::node_id::NodeId;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};

/// The signal's kind. Its payload is the time asked for, in the keeper's health ticks (`u32`, little-endian); **who** asks is the
/// frame's sender, on its sender's own connection.
pub const ROUTE_ASK: &str = "sys.route-ask.v1";
/// Silent ticks, with evidence, after which a node asks.
pub const SILENT_TICKS: u64 = 3;
/// How many members it asks.
pub const ASKED: usize = 3;
/// How many askers a member keeps at once.
pub const ASKERS_MAX: usize = 3;
/// The time first asked for, and the longest, in ticks.
pub const FIRST: u32 = 6;
pub const LONGEST: u32 = 48;
/// Of the requests of a node that needs its route for good, every this many-th is let run out, to see whether it still does.
const LET_GO_EVERY: u32 = 8;

/// The peers this node keeps in its forwarding set because they asked.
///
/// **Who asks all the time keeps nobody out for good.** A place is its holder's for [`LONGEST`] ticks without a break; from then on the next to ask
/// while none is free takes the place held longest, whatever its holder has renewed. So three that never stop asking hold up a fourth for that long
/// at most, here; it asks other members meanwhile.
#[derive(Debug, Default)]
pub struct Askers {
    places: papaya::HashMap<NodeId, Place>,
}

/// One asker's place: for how many ticks more, and for how many already.
#[derive(Debug, Default)]
struct Place {
    left: AtomicU32,
    held: AtomicU32,
}

impl Askers {
    /// `who`, a member, asked on its own connection for `ticks`. `false`: [`ASKERS_MAX`] others have their places still.
    pub fn ask(&self, who: &NodeId, ticks: u32) -> bool {
        let places = self.places.pin();
        let ticks = ticks.clamp(1, LONGEST);
        if let Some(p) = places.get(who) { p.left.store(ticks, Ordering::Relaxed); return true; }
        if places.len() >= ASKERS_MAX {
            let longest = places.iter().map(|(n, p)| (p.held.load(Ordering::Relaxed), n.clone())).max_by(|a, b| (a.0, b.1.as_str()).cmp(&(b.0, a.1.as_str())));
            match longest {
                Some((held, n)) if held >= LONGEST => { places.remove(&n); }
                _ => return false,
            }
        }
        places.insert(who.clone(), Place { left: AtomicU32::new(ticks), held: AtomicU32::new(0) });
        // Two that came at once on two connections: the later one goes.
        if places.len() > ASKERS_MAX { places.remove(who); return false; }
        true
    }

    /// One health tick: whom to keep during it.
    pub fn tick(&self) -> Vec<NodeId> {
        let places = self.places.pin();
        let (mut kept, mut over) = (Vec::new(), Vec::new());
        for (who, p) in places.iter() {
            let n = p.left.load(Ordering::Relaxed);
            if n == 0 { over.push(who.clone()); continue; }
            p.left.store(n - 1, Ordering::Relaxed);
            p.held.fetch_add(1, Ordering::Relaxed);
            kept.push(who.clone());
        }
        for who in over { places.remove(&who); }
        kept.sort_by(|a, b| a.as_str().cmp(b.as_str()));
        kept
    }
}

/// When this node asks, one step a health tick.
///
/// **A request ends by itself.** While it holds, frames come and pulls bring nothing they had missed, so the node cannot see
/// whether it still needs it; it sees that when the request has run out. If it must ask again within the time the last one held,
/// it asks for twice as long, up to [`LONGEST`]. A node that needs even that again asks anew at half time, so that nothing lapses,
/// and lets every eighth request run out.
#[derive(Debug, Default)]
pub struct Asking {
    hold:    u32,
    left:    u32,
    since:   u32,
    renewed: u32,
    lasting: bool,
}

/// What [`Asking::tick`] says to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ask {
    /// Members not asked last time, for so many ticks.
    Anew(u32),
    /// The members asked last time.
    Again(u32),
}

impl Asking {
    /// `hears`: a forwarded frame came since the last tick (without SWIM, a Ping). `needs`: nobody forwards to this node, by the signs it has.
    /// `patience`: how many ticks a request is given before others are asked.
    pub fn tick(&mut self, hears: bool, needs: bool, patience: u64) -> Option<Ask> {
        if self.left > 0 {
            self.since = self.since.saturating_add(1);
            self.left -= 1;
            // It did not help: those asked refused, or are gone.
            if needs && u64::from(self.since) > patience { return Some(self.anew()); }
            if self.lasting && self.left == LONGEST / 2 && self.renewed + 1 < LET_GO_EVERY {
                self.renewed += 1;
                self.left = LONGEST;
                return Some(Ask::Again(LONGEST));
            }
            if self.left == 0 { self.since = 0; }
            return None;
        }
        // Only the time it was forwarded to unasked says that it needs less: the evidence of a silence can be long in coming.
        self.since = self.since.saturating_add(u32::from(hears));
        if !needs { return None; }
        if self.hold == 0 || self.since > self.hold {
            self.hold = FIRST;
            self.lasting = false;
        } else {
            self.lasting = self.hold == LONGEST;
            self.hold = (self.hold * 2).min(LONGEST);
        }
        Some(self.anew())
    }

    fn anew(&mut self) -> Ask {
        self.left = self.hold;
        self.since = 0;
        self.renewed = 0;
        Ask::Anew(self.hold)
    }

    /// Whether a request holds.
    pub fn holds(&self) -> bool {
        self.left > 0
    }
}

/// Both sides, and what `/stats` says of them.
#[derive(Debug, Default)]
pub struct RouteAsks {
    pub askers: Askers,
    /// Frames a member forwarded to this node: writes and signals, but no call or reply its sender brought here itself.
    pub frames: AtomicU64,
    /// Pings that came. Without SWIM whoever forwards to this node Pings it at every tick.
    pub pings:  AtomicU64,
    /// Entries a state pull brought that no frame had ([`pulled`](Self::pulled)).
    pub missed: AtomicU64,
    /// Since when no frame has come, in milliseconds of the node's clock.
    pub silent_since: AtomicU64,
    /// Requests sent, a request to several members counted once; and those after which a forwarded frame came while the request held.
    pub asked:  AtomicU64,
    pub helped: AtomicU64,
    /// Requests to this node that came on another's connection, and so were not taken. Logged once.
    pub astray: AtomicU64,
    /// Whether one holds now.
    pub holds:  std::sync::atomic::AtomicBool,
}

impl RouteAsks {
    /// A frame came that a member forwarded to this node.
    pub fn forwarded(&self) {
        self.frames.fetch_add(1, Ordering::Relaxed);
    }

    /// A state pull brought an entry new to this node, written at `written`. It shows that others talk and nobody forwards to this
    /// node if it was written **in this silence**. What was written before is no such sign: a node that has just joined gets what
    /// the others wrote as they started. One whose frame is still on its way does no harm: the frame has the rest of the health
    /// tick to come, and then the silence is over before the node decides.
    ///
    /// `written` is its writer's clock, `silent_since` this node's, floored at every stamp it has seen. **A writer that is behind
    /// delays the evidence by as much and does not prevent it**: a silence goes on and its beginning stays. One writer that is
    /// right suffices. The same if this node is ahead of all. A writer that is ahead can make an entry from before the silence
    /// count: one request too many, for the shortest time.
    pub fn pulled(&self, written: u64) {
        if written > self.silent_since.load(Ordering::Relaxed) {
            self.missed.fetch_add(1, Ordering::Relaxed);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(n: u16) -> NodeId { NodeId::new("127.0.0.1", 15_700 + n).unwrap() }

    /// **A member keeps three askers and no more, each for the time it asked, 48 ticks at most.**
    #[test]
    fn a_member_keeps_three_askers_for_a_bounded_time() {
        let a = Askers::default();
        assert!(a.ask(&id(1), 2) && a.ask(&id(2), u32::MAX) && a.ask(&id(3), 0));
        assert!(!a.ask(&id(4), 6), "CROWDED: a fourth");
        assert_eq!(a.tick().len(), 3);
        assert_eq!(a.tick(), [id(1), id(2)], "asked for nothing: one tick");
        assert!(a.ask(&id(1), 1), "asked again, it takes no second place");
        assert_eq!(a.tick(), [id(1), id(2)]);
        for n in 3..LONGEST { assert_eq!(a.tick(), [id(2)], "tick {n}"); }
        assert!(a.tick().is_empty(), "HELD: past the longest time");
        assert!(a.ask(&id(4), 6));
    }

    /// **Three that ask again at every tick hold a fourth up for the longest time and no longer**, and the fourth has the same time then.
    #[test]
    fn who_asks_all_the_time_keeps_nobody_out_for_good() {
        let a = Askers::default();
        let (mut in_at, mut out_at) = (None, None);
        for t in 0..3 * LONGEST {
            for n in 1..=3 { a.ask(&id(n), LONGEST); }
            if in_at.is_none() && a.ask(&id(4), LONGEST) { in_at = Some(t); }
            let kept = a.tick();
            assert!(kept.len() <= ASKERS_MAX, "CROWDED: {kept:?}");
            if in_at.is_some() && out_at.is_none() && !kept.contains(&id(4)) { out_at = Some(t); }
        }
        assert_eq!(in_at, Some(LONGEST), "KEPT OUT: the fourth");
        assert!(out_at.is_none_or(|t| t >= 2 * LONGEST - 1), "PUSHED OUT: at tick {out_at:?}");
    }

    /// Runs `ticks` of a node whose peers forward to it only while it is kept (`on_its_own`: always). Returns the ticks it was
    /// deaf, and what it asked.
    fn run(ticks: u32, on_its_own: impl Fn(u32) -> bool) -> (u32, Vec<(u32, Ask)>) {
        let (mut a, mut kept, mut silent, mut deaf, mut asks) = (Asking::default(), 0u32, 0u64, 0, Vec::new());
        for t in 0..ticks {
            let heard = kept > 0 || on_its_own(t);
            kept = kept.saturating_sub(1);
            silent = if heard { 0 } else { silent + 1 };
            deaf += u32::from(!heard);
            if let Some(ask) = a.tick(heard, silent >= SILENT_TICKS, SILENT_TICKS) {
                let (Ask::Anew(n) | Ask::Again(n)) = ask;
                kept = n;
                asks.push((t, ask));
            }
        }
        (deaf, asks)
    }

    /// **A node that needs a route for good is deaf for about one tick in seventy**, and one that no longer does stops asking.
    #[test]
    fn a_node_asks_for_longer_each_time_and_stops_when_it_need_not() {
        let (_, asks) = run(200, |_| false);
        let anew: Vec<u32> = asks.iter().filter_map(|(_, a)| if let Ask::Anew(n) = a { Some(*n) } else { None }).collect();
        assert_eq!(anew[..5], [6, 12, 24, 48, 48]);
        let (deaf, _) = run(10_000, |_| false);
        assert!(deaf * 60 < 10_000, "DEAF: {deaf} of 10000 ticks");
        assert_eq!(run(10_000, |_| true).1, [], "NOISE: a node that hears asks nothing");
        let (_, asks) = run(3_000, |t| t >= 1_000);
        let last = asks.last().unwrap().0;
        assert!(last < 1_000 + LET_GO_EVERY * LONGEST / 2, "FOR EVER: it still asked at tick {last}");
        // Needed once more, long after: it begins with the shortest again.
        let (_, asks) = run(3_000, |t| (1_000..2_500).contains(&t));
        let again = asks.iter().find(|(t, _)| *t >= 2_500).unwrap();
        assert_eq!(again.1, Ask::Anew(FIRST));
    }

    /// **A request that does not help is made anew, of others**, and not every tick.
    #[test]
    fn a_request_that_does_not_help_is_made_anew() {
        let mut a = Asking::default();
        let made: Vec<u32> = (0..12).filter(|_| a.tick(false, true, SILENT_TICKS).is_some()).collect();
        assert_eq!(made, [0, 4, 8], "one in four ticks");
        assert!(a.holds());
    }
}
