//! The health monitor's side of [`mycelium_core::route_ask`] (#922): whether this node needs to ask for a route, and whom.

use crate::framing::WireMessage;
use crate::signal::SignalScope;
use crate::NodeId;
use ahash::AHashSet;
use bytes::Bytes;
use mycelium_core::route_ask::{Ask, Asking, RouteAsks, ASKED, ROUTE_ASK, SILENT_TICKS};
use std::sync::atomic::Ordering;
use std::sync::Arc;

/// How many ticks a node that joins has before the others are taken to forward to it.
const JOINS_WITHIN: u64 = 3;
/// How many ticks those asked have: each takes this node into its set at its own next tick, and then dials it.
const STANDS_WITHIN: u64 = 2;

#[derive(Default)]
pub(super) struct InboundRoute {
    asking: Asking,
    /// Whom it asked last.
    asked:  Vec<NodeId>,
    /// For how many ticks it has known a member.
    known:  u64,
    /// `RouteAsks::frames` at the last tick, and for how many ticks it has not risen.
    frames: u64,
    silent: u64,
    /// Whether the log has said that it asks.
    said:   bool,
    /// Whether it has asked as one that has just come.
    came:   bool,
    /// `RouteAsks::pings` at the last tick.
    pings:  u64,
    /// `RouteAsks::missed` at the last tick, and whether it rose in this silence, or since the last request.
    missed: u64,
    shown:  bool,
    /// For how many ticks more a request just made is given time.
    stands: u64,
    /// A request holds that has not helped yet.
    waits:  bool,
}

impl InboundRoute {
    /// One health tick: the requests to send, each with the member it goes to.
    pub(super) fn tick(&mut self, asks: &RouteAsks, now_ms: u64, members: &AHashSet<NodeId>, (me, process): (&NodeId, u64), (ttl, swim, set): (u8, bool, usize)) -> Vec<(NodeId, Bytes)> {
        let (frames, missed) = (asks.frames.load(Ordering::Relaxed), asks.missed.load(Ordering::Relaxed));
        self.known = if members.is_empty() { 0 } else { self.known + 1 };
        // A node that joins is not silent yet: the others learn of it and take it into their sets at their next ticks. What they
        // write until then reaches it by its pulls alone, though they forward to it a moment later.
        // **Without SWIM the sign is another, and surer**: whoever forwards to a node Pings it at every tick, so a tick without one says that nobody
        // does, whatever the others write. It has to be seen at once, for a peer not heard for three ticks is dropped, and then there is nobody to ask.
        let pings = asks.pings.load(Ordering::Relaxed);
        let (heard, joins) = if swim { (frames != self.frames, JOINS_WITHIN) } else { (pings != self.pings, 1) };
        self.pings = pings;
        self.silent = if heard || self.known <= joins { 0 } else { self.silent + 1 };
        let silent = self.silent;
        // As with a node that joins: what is written before the routes it asked for stand does not say that they do not help.
        let not_yet = silent <= 1 || self.stands > 0;
        self.stands = self.stands.saturating_sub(1);
        if not_yet { asks.silent_since.store(now_ms, Ordering::Relaxed); self.shown = false; } else if missed != self.missed { self.shown = true; }
        (self.frames, self.missed) = (frames, missed);
        if self.waits && silent == 0 { asks.helped.fetch_add(1, Ordering::Relaxed); self.waits = false; }
        let (needs, patience) = if swim { (silent >= SILENT_TICKS && self.shown, SILENT_TICKS) } else { (silent >= 1, 1) };
        // And one that has just come, to more peers than a forwarding set holds (`set`), asks at once: no set has a place for it. Thirty seconds at the
        // defaults are long for whoever joins. In a smaller fleet every set takes it in.
        // Its first ticks can find the seed alone in its list; and the answers to its own greetings are Pings too, which hide the other sign meanwhile.
        if self.known == 0 { self.came = false; }
        let comes_late = !swim && !self.came && self.known > 0 && self.known <= JOINS_WITHIN && members.len() > set;
        self.came |= comes_late;
        let ask = self.asking.tick(silent == 0 && !comes_late, needs || comes_late, patience);
        asks.holds.store(self.asking.holds(), Ordering::Relaxed);
        self.waits &= self.asking.holds();
        let Some(ask) = ask else { return Vec::new() };
        self.shown = false;
        self.stands = STANDS_WITHIN;
        let ticks = match ask {
            Ask::Anew(n) => {
                let before = std::mem::take(&mut self.asked);
                let mut others: Vec<&NodeId> = members.iter().filter(|m| *m != me && !before.contains(m)).collect();
                if others.len() < ASKED { others = members.iter().filter(|m| *m != me).collect(); }
                others.sort_by(|a, b| a.as_str().cmp(b.as_str()));
                for _ in 0..ASKED.min(others.len()) {
                    self.asked.push(others.swap_remove(mycelium_core::sim_seam::rng_usize_below("route-ask", others.len())).clone());
                }
                n
            }
            Ask::Again(n) => { self.asked.retain(|m| members.contains(m)); n }
        };
        if self.asked.is_empty() { return Vec::new(); }
        asks.asked.fetch_add(1, Ordering::Relaxed);
        self.waits |= matches!(ask, Ask::Anew(_));
        // Once for a person to read: a node that is alone with configured peers that are down asks for as long as it is.
        if !std::mem::replace(&mut self.said, true) {
            tracing::info!(members = ?self.asked, ticks, silent, "nobody forwards to this node: asked members for a route (`inbound_route` on /stats; said once)");
        } else {
            tracing::debug!(members = ?self.asked, ticks, silent, "nobody forwards to this node: asked members for a route");
        }
        self.asked.iter().map(|to| {
            let frame = WireMessage::Signal {
                ttl, nonce: mycelium_core::sim_seam::rng_u64_from("nonce", 1), from: process, to: 0, sender: me.clone(), scope: SignalScope::Individual(to.clone()),
                kind: Arc::from(ROUTE_ASK), payload: Bytes::copy_from_slice(&ticks.to_le_bytes()), hlc_seq: None,
            };
            (to.clone(), mycelium_core::codec::wire_to_bytes(&frame))
        }).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TICK: u64 = 10_000;

    /// `ticks` health ticks of a node that is forwarded to only while it is kept. The others write once a tick, each with its clock off
    /// by so many milliseconds, and a pull brings it 5 s later. Returns the tick of the first request, how many were made, and in how
    /// many ticks the node was deaf.
    fn deaf_node(ticks: u64, clocks: &[i64]) -> (Option<u64>, u64, u64) {
        let (mut route, asks, mut kept, mut first, mut deaf) = (InboundRoute::default(), RouteAsks::default(), 0u32, None, 0);
        let me = NodeId::new("127.0.0.1", 1).unwrap();
        let members: AHashSet<NodeId> = (2..12).map(|p| NodeId::new("127.0.0.1", p).unwrap()).collect();
        let start = 1_000_000_000u64;
        for t in 1..=ticks {
            let now = start + t * TICK;
            if kept > 0 {
                asks.frames.fetch_add(1, Ordering::Relaxed);
                kept -= 1;
            } else {
                deaf += 1;
                for off in clocks { asks.pulled((now - 5_000).checked_add_signed(*off).unwrap()); }
            }
            let sent = route.tick(&asks, now, &members, (&me, 1), (5, true, 8));
            if let Some((_, frame)) = sent.first() {
                first.get_or_insert(t);
                let Ok(WireMessage::Signal { payload, .. }) = mycelium_core::codec::decode_wire(frame) else { panic!("a signal") };
                kept = u32::from_le_bytes(payload[..4].try_into().unwrap());
            }
        }
        (first, asks.asked.load(Ordering::Relaxed), deaf)
    }

    /// **Clocks that are off delay a deaf node's request by as much as they are off, and prevent none.** At the longest the clock
    /// takes from another node, five minutes; and one writer that is right suffices.
    #[test]
    fn a_wrong_clock_delays_the_request_and_does_not_prevent_it() {
        let day = 6 * 60 * 24;
        let (first, _, deaf) = deaf_node(day, &[0]);
        assert_eq!(first, Some(JOINS_WITHIN + 3));
        assert!(deaf * 50 < day, "DEAF: {deaf} of {day} ticks");
        for (off, by) in [(-60_000, 8), (-300_000, 32), (60_000, 3), (300_000, 3)].map(|(off, by)| (off, by + JOINS_WITHIN)) {
            let (first, asked, deaf) = deaf_node(day, &[off]);
            println!("MEASURED writers off by {off} ms: first asked at tick {first:?}, {asked} requests and deaf in {deaf} of {day} ticks");
            assert!(first.unwrap() <= by, "LATE: clocks off by {off} ms, asked at {first:?}");
            assert!(deaf * 6 < day, "DEAF: clocks off by {off} ms, {deaf} of {day} ticks");
        }
        assert_eq!(deaf_node(100, &[-300_000, -300_000, 0]).0, Some(JOINS_WITHIN + 3), "one that is right suffices");
    }

    /// **A node that joins does not ask because of what the others wrote meanwhile**, though it got that by its pulls alone.
    #[test]
    fn what_is_written_while_a_node_joins_is_no_evidence() {
        let (mut route, asks) = (InboundRoute::default(), RouteAsks::default());
        let me = NodeId::new("127.0.0.1", 1).unwrap();
        let members: AHashSet<NodeId> = (2..12).map(|p| NodeId::new("127.0.0.1", p).unwrap()).collect();
        let mut asked = 0;
        // Written in each of the first ticks, pulled in the next; then an idle fleet.
        for t in 1..=50u64 {
            let now = 1_000_000_000 + t * TICK;
            if (2..=4).contains(&t) { asks.pulled(now - TICK - 5_000); }
            asked += route.tick(&asks, now, &members, (&me, 1), (5, true, 8)).len();
        }
        assert_eq!(asked, 0, "NOISE: a node that has just joined asked");
    }

    /// **A request is given time before another is made beside it**: what the others write before the asked members forward does not
    /// count, and what they write later does.
    #[test]
    fn what_is_written_before_the_routes_stand_does_not_double_the_request() {
        for (goes_on, requests) in [(false, 1), (true, 3)] {
            let (mut route, asks) = (InboundRoute::default(), RouteAsks::default());
            let me = NodeId::new("127.0.0.1", 1).unwrap();
            let members: AHashSet<NodeId> = (2..12).map(|p| NodeId::new("127.0.0.1", p).unwrap()).collect();
            for t in 1..=16u64 {
                let now = 1_000_000_000 + t * TICK;
                // The request goes out at tick 6. The tick after, a pull brings what was written just after it.
                if t <= 7 || goes_on { asks.pulled(now - 5_000); }
                route.tick(&asks, now, &members, (&me, 1), (5, true, 8));
            }
            assert_eq!(asks.asked.load(Ordering::Relaxed), requests, "the members asked never forward: {goes_on}");
        }
    }

    /// **A node that is forwarded to asks once at most because of a clock that is ahead**, for the shortest time.
    #[test]
    fn a_clock_that_is_ahead_costs_one_request() {
        let (mut route, asks) = (InboundRoute::default(), RouteAsks::default());
        let me = NodeId::new("127.0.0.1", 1).unwrap();
        let members: AHashSet<NodeId> = (2..12).map(|p| NodeId::new("127.0.0.1", p).unwrap()).collect();
        let mut asked = 0;
        // Written before the silence by a clock 30 s ahead, pulled in it once; then the fleet talks again.
        for t in 1..=100u64 {
            let now = 1_000_000_000 + t * TICK;
            if t == 6 { asks.pulled(now - 45_000 + 30_000); }
            if t > 9 { asks.frames.fetch_add(1, Ordering::Relaxed); }
            asked += route.tick(&asks, now, &members, (&me, 1), (5, true, 8)).len();
        }
        assert_eq!(asked, ASKED, "one request, to three members");
    }

    /// **Without SWIM a node that nobody forwards to asks before its list of peers empties, and never lets it empty again**: a peer not heard for three
    /// ticks is dropped. Those asked Ping it from the next tick on, for as long as it asked.
    #[test]
    fn without_swim_a_node_asks_before_its_list_empties() {
        for (set, asks_at) in [(8, 1), (10, 2)] {
            let (mut route, asks) = (InboundRoute::default(), RouteAsks::default());
            let me = NodeId::new("127.0.0.1", 1).unwrap();
            let members: AHashSet<NodeId> = (2..12).map(|p| NodeId::new("127.0.0.1", p).unwrap()).collect();
            let (mut kept, mut without, mut longest, mut first) = (0u32, 0u32, 0u32, None);
            for t in 1..=10_000u64 {
                // The answers to its greeting come in the first tick.
                if t == 1 || kept > 0 { asks.pings.fetch_add(1, Ordering::Relaxed); without = 0; } else { without += 1; }
                kept = kept.saturating_sub(1);
                longest = longest.max(without);
                if let Some((_, frame)) = route.tick(&asks, 1_000_000_000 + t * TICK, &members, (&me, 1), (5, false, set)).first() {
                    first.get_or_insert(t);
                    let Ok(WireMessage::Signal { payload, .. }) = mycelium_core::codec::decode_wire(frame) else { panic!("a signal") };
                    kept = u32::from_le_bytes(payload[..4].try_into().unwrap());
                }
            }
            assert_eq!(first, Some(asks_at), "LATE: ten members, sets of {set}");
            assert_eq!(longest, 1, "EMPTIED: so many ticks without a Ping");
        }
        // Its first tick finds the seed alone, and the answers to its greetings come for three ticks.
        let (mut route, asks) = (InboundRoute::default(), RouteAsks::default());
        let asked: Vec<u64> = (1..=3u64).filter(|t| {
            asks.pings.fetch_add(1, Ordering::Relaxed);
            let members: AHashSet<NodeId> = (2..if *t == 1 { 3 } else { 12 }).map(|p| NodeId::new("127.0.0.1", p).unwrap()).collect();
            !route.tick(&asks, 1_000_000_000 + t * TICK, &members, (&NodeId::new("127.0.0.1", 1).unwrap(), 1), (5, false, 8)).is_empty()
        }).collect();
        assert_eq!(asked, [2], "LATE: it asks as soon as it knows how many there are");
    }
}
