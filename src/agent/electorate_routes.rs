//! **Electorate routes** (#874 PR 3a; `docs/design/consensus-votes-individual.md` §8, revised 2026-12-15 for §226;
//! `docs/guide/deprecations.md` §227).
//!
//! With `GossipConfig::consensus_votes_to_proposer` on, a voter sends its phase-2 votes `Individual` to the proposer,
//! and a vote with no direct route floods. An electorate route is a third kind of direct route, beside a forwarding
//! target and a pin (`connect_peer`): the consensus listener opens one to a proposer whose `Group(g)` proposal it
//! admitted, when the group is no larger than this node's fan-out `k` ([`route_wanted`], [`ElectorateRoutes::warm`]).
//! The gossip shard sends an `Individual` frame to a peer that is only routed directly **only while the route's writer
//! is connected** (#1013's review: the warm races the promise, and a failed dial lost what flooded before routes);
//! otherwise it floods it and hands the route's writer its copy too, so the writer connects or redials once its backoff
//! ends, as for a pin (`run_gossip_shard`, `route_connected!` and the `ForwardHint::Individual` arm). Targets and pins
//! keep §226's rule.
//!
//! **What the set holds.** A peer and a **warm stamp**, taken from a per-node sequence, never a clock (the sim-seam
//! rule). The set is separate from `pinned_peers`, so it never adds or removes an embedder's pin, and its peers are
//! never forwarding targets: a route carries only `Individual` frames addressed to the routed peer.
//!
//! **The bound.** At most `k` routes (`cap`), `k` as resolved when each entry opened: the set does not shrink when `k`
//! falls, and without `[tls]` hearsay in `peers` can inflate `k`, logarithmically. When the set is full a new route is
//! refused, unless an entry is **replaceable**: its writer has ended, is backing off, or its peer is now a forwarding
//! target or pinned ([`ElectorateRoutes::stale`]). A connected or dialling route is not replaced — approximately: its
//! state is judged once, so a writer that changes between the judgement and the removal is a window of one warm — so a
//! genuine route is not pushed out and a set filled with peers this node cannot dial (or, without `[tls]`, forged
//! proposers) cannot lock one out.
//!
//! **Release.** At each health tick ([`ElectorateRoutes::release_stale`]): an entry whose writer has ended, or whose
//! peer is now a forwarding target or pinned, is removed. An entry whose writer is backing off stays, so its redial
//! path stays; it leaves by replacement, by an eviction that ends its writer, or when its writer ends.
//!
//! **Concurrency.** papaya, no lock (so no lock-order row). One writer of new entries — the node's one consensus
//! listener task, assumed: with two the cap is best effort, by one — so the cap check and the insert are not raced by
//! another insert; the health tick only removes. A
//! removal is a `compute` that compares the stamp it read and nothing else, so it is retry-safe, and it never removes
//! an entry a concurrent warm re-stamped (the papaya rule, `docs/wiki/dev/concurrency/lock-free-and-atomics.md`): a
//! warm spawns its writer *before* it re-stamps, so a release that read the old stamp either sees the new writer or
//! finds a new stamp and aborts.

use crate::node_id::NodeId;
use mycelium_core::writer::WriterEntry;
use std::sync::{atomic::{AtomicU64, Ordering}, Arc};
use tokio::sync::watch;

/// A peer's data writer, as a route reads it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Writer {
    /// No live writer: never spawned, idled out, or ended by an eviction.
    Ended,
    /// Live, and its last connect or write failed (`WriterEntry::backing_off`, §226).
    BackingOff,
    /// Live: connected, or still on its dial.
    Live,
}

/// What a [`ElectorateRoutes::warm`] did.
#[cfg_attr(not(feature = "consensus"), allow(dead_code))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Warm {
    /// The peer already has a direct route: a forwarding target or a pin. No entry.
    Direct,
    /// A new entry; its writer spawned and pinged when none was live.
    Opened,
    /// An existing entry re-stamped; its writer spawned and pinged when none was live.
    Restamped,
    /// An existing entry whose writer is backing off: nothing done. The votes' copies drive its redial.
    Held,
    /// The set is full and no entry is replaceable: no route, and the votes flood.
    Refused,
}

/// The set of electorate routes on one node, and its counter.
pub(crate) struct ElectorateRoutes {
    routes:  papaya::HashMap<NodeId, u64>,
    /// The warm sequence: each warm takes the next value as its entry's stamp. Read only by a warm, so only in a
    /// build with `consensus`; without it no entry is ever inserted.
    #[cfg_attr(not(feature = "consensus"), allow(dead_code))]
    seq:     AtomicU64,
    /// `Individual` frames to a routed peer that flooded because the route's writer was not connected.
    floods:  AtomicU64,
    peer_writers: Arc<papaya::HashMap<NodeId, WriterEntry>>,
    pinned:       Arc<papaya::HashMap<NodeId, ()>>,
    /// The published active set — the forwarding targets the shards read.
    active:       watch::Sender<Arc<[NodeId]>>,
    max_forwarding_peers: usize,
}

impl ElectorateRoutes {
    pub(crate) fn new(
        peer_writers: Arc<papaya::HashMap<NodeId, WriterEntry>>,
        pinned: Arc<papaya::HashMap<NodeId, ()>>,
        active: watch::Sender<Arc<[NodeId]>>,
        max_forwarding_peers: usize,
    ) -> Self {
        Self {
            routes: papaya::HashMap::new(),
            seq: AtomicU64::new(0),
            floods: AtomicU64::new(0),
            peer_writers,
            pinned,
            active,
            max_forwarding_peers,
        }
    }

    /// A set attached to nothing: no writers, no pins, no active set (test fixtures that build a `TaskCtx`).
    #[cfg(test)]
    pub(crate) fn detached() -> Arc<Self> {
        Arc::new(Self::new(
            Arc::new(papaya::HashMap::new()), Arc::new(papaya::HashMap::new()),
            watch::channel(Arc::<[NodeId]>::from(Vec::new())).0, 0,
        ))
    }

    /// The data writers this set reads, which a warm spawns into.
    #[cfg(feature = "consensus")]
    pub(crate) fn peer_writers(&self) -> &papaya::HashMap<NodeId, WriterEntry> { &self.peer_writers }

    /// Inserts a route to `peer` as a warm would, with no writer spawned (a shard test's fixture).
    #[cfg(test)]
    pub(crate) fn insert_for_test(&self, peer: &NodeId) {
        self.routes.pin().insert(peer.clone(), self.seq.fetch_add(1, Ordering::Relaxed));
    }

    /// The number of routes (`SystemStats::electorate_routes`).
    pub(crate) fn len(&self) -> usize { self.routes.len() }

    /// Empties the set: the measurement's interleaved Undialable cell, before each ballot of its no-route arm.
    #[cfg(all(test, feature = "consensus"))]
    pub(crate) fn clear(&self) { self.routes.pin().clear(); }

    /// The routed peers, for the measurement's samples (§8.6's Cap and Many-groups cells).
    #[cfg(all(test, feature = "consensus"))]
    pub(crate) fn peers(&self) -> Vec<NodeId> { self.routes.pin().keys().cloned().collect() }

    /// `SystemStats::electorate_route_floods`.
    pub(crate) fn floods(&self) -> u64 { self.floods.load(Ordering::Relaxed) }

    /// Whether `peer` has a route. Read by the gossip shard for an `Individual` frame's target.
    pub(crate) fn contains(&self, peer: &NodeId) -> bool { self.routes.pin().contains_key(peer) }

    /// Counts one `Individual` frame to a routed peer that flooded because the route's writer was not connected.
    pub(crate) fn note_flood(&self) {
        self.floods.fetch_add(1, Ordering::Relaxed);
        #[cfg(feature = "metrics")]
        metrics::counter!("gossip_electorate_route_floods_total").increment(1);
    }

    fn writer(&self, peer: &NodeId) -> Writer {
        match self.peer_writers.pin().get(peer).filter(|e| e.is_live()) {
            None => Writer::Ended,
            Some(e) if e.backing_off.load(Ordering::Acquire) => Writer::BackingOff,
            Some(_) => Writer::Live,
        }
    }

    /// Whether `peer` already has a direct route of another kind: a forwarding target (the published active set, as
    /// the shards read it) or a pin. Also read by the vote's scope choice (`ConsensusEngine::phase2_vote_scope`).
    pub(crate) fn direct_otherwise(&self, peer: &NodeId) -> bool {
        self.pinned.pin().contains_key(peer)
            || self.active.borrow().iter().take(self.max_forwarding_peers).any(|p| p == peer)
    }

    /// Whether `peer`'s entry may go: its writer has ended, or its peer has another direct route; and, when a new
    /// route wants its slot (`for_insert`), also when its writer is backing off. A connected or dialling route with
    /// no other direct route is never stale.
    fn stale(&self, peer: &NodeId, for_insert: bool) -> bool {
        match self.writer(peer) {
            Writer::Ended => true,
            Writer::BackingOff if for_insert => true,
            _ => self.direct_otherwise(peer),
        }
    }

    /// Removes `peer`'s entry only if its stamp is still `stamp`. The closure compares and nothing else: retry-safe.
    fn remove_if_stamp(&self, peer: &NodeId, stamp: u64) -> bool {
        let removed = matches!(
            self.routes.pin().compute(peer.clone(), |e| match e {
                Some((_, s)) if *s == stamp => papaya::Operation::Remove,
                _ => papaya::Operation::Abort(()),
            }),
            papaya::Compute::Removed(..)
        );
        if removed { self.publish(); }
        removed
    }

    fn publish(&self) {
        #[cfg(feature = "metrics")]
        metrics::gauge!("gossip_electorate_routes").set(self.routes.len() as f64);
    }

    /// **Warms a route to `peer`**, the proposer of a `Group` proposal this node admitted, once the listener's own
    /// conditions hold ([`route_wanted`]). `cap` is this node's resolved fan-out `k`. `spawn` spawns `peer`'s data
    /// writer and hands it a `Ping`, as `connect_peer` does; it is called only when no live writer exists, and before
    /// the stamp is written (the release's race argument, module doc).
    ///
    /// Called by the node's one consensus listener task, so no other insert races the cap check.
    #[cfg(feature = "consensus")]
    pub(crate) fn warm(&self, peer: &NodeId, cap: usize, spawn: impl FnOnce()) -> Warm {
        if self.direct_otherwise(peer) { return Warm::Direct; }
        let writer = self.writer(peer);
        let guard = self.routes.pin();
        if guard.contains_key(peer) {
            match writer {
                // The writer redials when the shard hands it a vote's copy after its backoff; a `Ping` now would be
                // dropped in the backoff, counted, and change nothing.
                Writer::BackingOff => return Warm::Held,
                Writer::Ended => spawn(),
                Writer::Live => {}
            }
            guard.insert(peer.clone(), self.seq.fetch_add(1, Ordering::Relaxed));
            return Warm::Restamped;
        }
        if guard.len() >= cap {
            // Replace one replaceable entry, if any; a connected or dialling route is never replaced.
            let held: Vec<(NodeId, u64)> = guard.iter().map(|(p, s)| (p.clone(), *s)).collect();
            for (p, s) in held {
                if self.stale(&p, true) && self.remove_if_stamp(&p, s) { break; }
            }
            if guard.len() >= cap { return Warm::Refused; }
        }
        if writer == Writer::Ended { spawn(); }
        guard.insert(peer.clone(), self.seq.fetch_add(1, Ordering::Relaxed));
        self.publish();
        Warm::Opened
    }

    /// **The tick's release**: removes each entry whose writer has ended, or whose peer is now a forwarding target or
    /// pinned. An entry whose writer is backing off stays (its redial path). Each removal is stamp-checked against the
    /// stamp read before the entry was judged, so a warm that lands meanwhile keeps its entry.
    pub(crate) fn release_stale(&self) {
        self.release_stale_with(|_| {});
    }

    /// [`release_stale`](Self::release_stale) with `between` run after an entry is judged stale and before its
    /// removal — the window a concurrent warm can land in (a test's hook; a no-op otherwise).
    fn release_stale_with(&self, between: impl Fn(&NodeId)) {
        let held: Vec<(NodeId, u64)> = self.routes.pin().iter().map(|(p, s)| (p.clone(), *s)).collect();
        for (p, s) in held {
            if self.stale(&p, false) {
                between(&p);
                self.remove_if_stamp(&p, s);
            }
        }
    }
}

/// **The group's conditions for a route** (§8.2 point 2), once the listener has checked the switch and the `Group`
/// scope (`ConsensusEngine::warm_electorate_route`), beside [`ElectorateRoutes::warm`]'s own (the proposer not already
/// a forwarding target or pinned; the set's bound): the verified electorate (`g` members, from `electorate_view`; a
/// plain `grp/` roster is never read, so a group without one opens no route) no larger than `k`; the proposer a member; and the proposer in this node's own view of the membership (`peers`).
#[cfg(feature = "consensus")]
pub(crate) fn route_wanted(g: usize, k: usize, member: bool, in_peers: bool) -> bool {
    group_fits(g, k) && member && in_peers
}

/// **A group a route can serve** (§8.2 points 2 and 7): `g` members, no more than `k`, this node's resolved fan-out. A
/// larger group opens no route. Shared by [`route_wanted`] and the vote's scope choice
/// (`ConsensusEngine::phase2_vote_scope`), which sends a verified electorate's votes `Individual` only where a route can
/// carry them (#1003's review, round 2).
#[cfg(feature = "consensus")]
pub(crate) fn group_fits(g: usize, k: usize) -> bool {
    g <= k
}

#[cfg(all(test, feature = "consensus"))]
mod tests {
    use super::*;
    use crate::SignalScope;
    use crate::GossipConfig;
    use mycelium_core::outbound::{Unsent, WriterTx};
    use std::sync::atomic::AtomicBool;
    use tokio::sync::mpsc;

    fn id(port: u16) -> NodeId { NodeId::new("127.0.0.1", port).unwrap() }

    /// A peer's writer as the route reads it.
    #[derive(Clone, Copy, PartialEq)]
    enum W { Connected, Dialling, BackingOff }

    /// `peer`'s entry in the writer table, live (the pending sentinel), in state `w`.
    fn entry(writers: &papaya::HashMap<NodeId, WriterEntry>, peer: &NodeId, w: W) {
        let (tx, _rx) = mpsc::channel(1);
        writers.pin().insert(peer.clone(), WriterEntry {
            tx: WriterTx::new(tx, Unsent::default()),
            peer_shutdown: Arc::new(watch::channel(false).0),
            abort_handle: None,
            dropped: Arc::default(),
            fate_unknown: Arc::default(),
            connected: Arc::new(AtomicBool::new(w == W::Connected)),
            backing_off: Arc::new(AtomicBool::new(w == W::BackingOff)),
            yielded: Arc::default(),
        });
    }

    struct Fixture {
        routes:  ElectorateRoutes,
        writers: Arc<papaya::HashMap<NodeId, WriterEntry>>,
        pinned:  Arc<papaya::HashMap<NodeId, ()>>,
        active:  watch::Sender<Arc<[NodeId]>>,
    }

    fn fixture() -> Fixture {
        let writers = Arc::new(papaya::HashMap::new());
        let pinned = Arc::new(papaya::HashMap::new());
        let active = watch::channel(Arc::<[NodeId]>::from(Vec::new())).0;
        let routes = ElectorateRoutes::new(Arc::clone(&writers), Arc::clone(&pinned), active.clone(), 8);
        Fixture { routes, writers, pinned, active }
    }

    impl Fixture {
        /// Warms `peer` with cap `cap`; the spawn installs a dialling writer, as `get_or_spawn_writer` would.
        fn warm(&self, peer: &NodeId, cap: usize) -> (Warm, bool) {
            let spawned = std::cell::Cell::new(false);
            let w = self.routes.warm(peer, cap, || { spawned.set(true); entry(&self.writers, peer, W::Dialling); });
            (w, spawned.get())
        }
        fn held(&self) -> Vec<NodeId> {
            let mut v: Vec<NodeId> = self.routes.routes.pin().keys().cloned().collect();
            v.sort_by_key(|p| p.to_string());
            v
        }
    }

    /// **The group's conditions, and the warm's own** (§8.2 point 2): no route for a proposer outside the group, one
    /// outside `peers`, or a group of `k + 1`; and no entry for a proposer already a forwarding target or pinned
    /// (`Warm::Direct`). Seen failing first (2026-12-15) twice: with
    /// `route_wanted` planted to `true`, at "a proposer outside the roster or electorate"; with `warm`'s direct-route check
    /// removed, at "a proposer already in targets" (`(Opened, true)`, not `(Direct, false)`).
    #[test]
    fn routes_open_only_to_admitted_members_of_groups_no_larger_than_k() {
        let k = 8;
        assert!(route_wanted(3, k, true, true), "the baseline opens a route");
        assert!(route_wanted(k, k, true, true), "a group of exactly k opens a route");
        assert!(!route_wanted(3, k, false, true), "a proposer outside the roster or electorate");
        assert!(!route_wanted(3, k, true, false), "a proposer outside this node's peers");
        assert!(!route_wanted(k + 1, k, true, true), "a group of k + 1");
        // The switch, the scope and where `g` and membership are read from: the listener-level test below.

        let f = fixture();
        let (target, pin) = (id(9701), id(9702));
        f.active.send_replace(Arc::from(vec![target.clone()]));
        f.pinned.pin().insert(pin.clone(), ());
        assert_eq!(f.warm(&target, k), (Warm::Direct, false), "a proposer already in targets");
        assert_eq!(f.warm(&pin, k), (Warm::Direct, false), "a pinned proposer");
        assert!(f.held().is_empty());
    }

    /// **A full set refuses a new route unless an entry is replaceable** (§8.2 point 2, revised for §226): with cap 2
    /// and both routes connected or dialling, a third is refused and no writer is spawned for it; an entry whose writer
    /// is backing off, has ended, or whose peer became a forwarding target or pinned is replaced. Seen failing first
    /// (2026-12-15) with `stale` planted to `false` for an insert: "an entry backing off is replaced", `Refused`.
    #[test]
    fn a_full_route_set_refuses_a_new_route_unless_an_entry_is_stale() {
        let f = fixture();
        let (a, b, c) = (id(9711), id(9712), id(9713));
        assert_eq!(f.warm(&a, 2), (Warm::Opened, true));
        assert_eq!(f.warm(&b, 2), (Warm::Opened, true));
        entry(&f.writers, &a, W::Connected);
        assert_eq!(f.warm(&c, 2), (Warm::Refused, false), "connected and dialling routes are never replaced");
        assert_eq!(f.held(), vec![a.clone(), b.clone()]);

        // Each replaceable state, in turn, gives up its slot to the newcomer.
        type Make<'a> = &'a dyn Fn(&NodeId);
        let cases: [(&str, Make); 4] = [
            ("backing off", &|p| entry(&f.writers, p, W::BackingOff)),
            ("ended", &|p| { f.writers.pin().remove(p); }),
            ("now a forwarding target", &|p| { f.active.send_replace(Arc::from(vec![p.clone()])); }),
            ("now pinned", &|p| { f.pinned.pin().insert(p.clone(), ()); }),
        ];
        for (i, (why, make)) in cases.iter().enumerate() {
            let newcomer = id(9720 + i as u16);
            let victim = f.held().into_iter().find(|p| *p != a).expect("a victim");
            make(&victim);
            let (w, _) = f.warm(&newcomer, 2);
            assert_eq!(w, Warm::Opened, "an entry {why} is replaced");
            assert!(!f.held().contains(&victim), "{why}: the replaced entry is gone");
            assert!(f.held().contains(&a), "{why}: the connected route stays");
            assert_eq!(f.held().len(), 2);
            // Reset what made the victim replaceable, so the next case starts from live routes.
            f.active.send_replace(Arc::from(Vec::new()));
            f.pinned.pin().clear();
        }
    }

    /// **A route is released when its writer ends, and a concurrent warm survives** (§8.2 point 5). The tick removes an
    /// entry whose writer has ended and one whose peer became a forwarding target; it keeps a connected route and one
    /// whose writer is backing off (its redial path). A warm that lands between the tick's judgement and its removal
    /// (the hook) spawns a writer and re-stamps, and the stamp-checked removal aborts: the entry stays. A warm on an
    /// entry backing off is `Held`: no spawn, no `Ping`. Seen failing first (2026-12-15) with `remove_if_stamp` planted
    /// to remove whatever the stamp: the re-warmed entry (port 9735) was gone.
    #[test]
    fn a_route_is_released_when_its_writer_ends_and_a_concurrent_warm_survives() {
        let f = fixture();
        let (live, backing, ended, target, raced) = (id(9731), id(9732), id(9733), id(9734), id(9735));
        for p in [&live, &backing, &ended, &target, &raced] { assert_eq!(f.warm(p, 8).0, Warm::Opened); }
        entry(&f.writers, &live, W::Connected);
        entry(&f.writers, &backing, W::BackingOff);
        f.writers.pin().remove(&ended);
        f.writers.pin().remove(&raced);
        f.active.send_replace(Arc::from(vec![target.clone()]));

        assert_eq!(f.warm(&backing, 8), (Warm::Held, false), "a warm leaves a backing-off route alone: no Ping");
        f.routes.release_stale_with(|p| {
            if *p == raced {
                // A warm lands here: the listener admitted another proposal from `raced`.
                let spawned = std::cell::Cell::new(false);
                assert_eq!(f.routes.warm(p, 8, || { spawned.set(true); entry(&f.writers, p, W::Dialling); }), Warm::Restamped);
                assert!(spawned.get(), "no live writer: the warm spawns one");
            }
        });
        assert_eq!(f.held(), vec![live, backing, raced], "ended and target released; the raced warm survives");
    }

    /// A node's consensus engine over an unstarted agent: what the listener calls `warm_electorate_route` on.
    fn engine(a: &crate::GossipAgent) -> crate::consensus::ConsensusEngine {
        crate::consensus::ConsensusEngine {
            task_ctx: Arc::clone(&a.task_ctx),
            abstain_when_opaque: false,
            use_trust_slices: false,
            max_abstain_ballots: 0,
            self_locality: None,
            topology_policy: None,
        }
    }

    fn agent(switch_on: bool) -> crate::GossipAgent {
        let mut cfg = GossipConfig::default();
        cfg.bind_port = crate::test_util::alloc_port();
        cfg.consensus_votes_to_proposer = switch_on;
        crate::GossipAgent::new(NodeId::new("127.0.0.1", cfg.bind_port).unwrap(), cfg)
    }

    /// `group`'s `grp/` roster, as `members`.
    fn roster(a: &crate::GossipAgent, group: &str, members: &[&NodeId]) {
        for m in members {
            assert!(a.kv().set(format!("{}{}", mycelium_core::signal::grp_prefix(group), m), b"1".to_vec()), "a roster key");
        }
    }

    /// `group`'s verified electorate, as `members` (what `electorate_view` returns once adopted).
    fn electorate(a: &crate::GossipAgent, group: &str, members: &[&NodeId]) {
        let mut ids: Vec<NodeId> = members.iter().map(|m| (*m).clone()).collect();
        ids.sort_by_key(|m| m.to_string());
        let decl = crate::agent::electorate::ElectorateDecl { group: group.into(), epoch: 1, members: ids, ..Default::default() };
        a.task_ctx.electorates.pin().insert(Arc::from(group), Arc::new(decl));
    }

    /// **The listener's own checks** (#1013's review, M1; electorates only since 2026-12-16), driven through
    /// `ConsensusEngine::warm_electorate_route` itself: a route opens for a member of a small verified electorate (the
    /// control); and none for a plain group's member, with the switch off, for a `Cluster` or `Groups` proposal, for an
    /// electorate larger than `k` (whatever the roster says), for a proposer outside the electorate (even if the roster
    /// names it), or for one outside `peers`. `k` = 8: the node knows ten peers. Seen failing first (2026-12-16) under
    /// three plants in `warm_electorate_route`: membership forced `true` failed at "an electorate non-member the roster
    /// names"; `g` forced to 0 failed at "an electorate of k + 1 whose roster is 2"; the switch check dropped failed at
    /// "the switch off".
    #[tokio::test]
    async fn the_listener_opens_a_route_only_with_the_switch_on_to_a_member_of_a_group_no_larger_than_k() {
        let (on, off) = (agent(true), agent(false));
        let peers: Vec<NodeId> = (0..10).map(|_| NodeId::new("127.0.0.1", crate::test_util::alloc_port()).unwrap()).collect();
        for a in [&on, &off] {
            for p in &peers { a.peers.pin().insert(p.clone(), mycelium_core::sim_seam::mono_instant()); }
        }
        let (me, off_me) = (on.node_id().clone(), off.node_id().clone());
        let outsider = NodeId::new("127.0.0.1", crate::test_util::alloc_port()).unwrap();
        let grp = |g: &str| SignalScope::Group(Arc::from(g));
        let opened = |a: &crate::GossipAgent, scope: SignalScope, p: &NodeId| {
            engine(a).warm_electorate_route(&scope, p);
            a.task_ctx.electorate_routes.contains(p)
        };
        let big: Vec<&NodeId> = peers[1..9].iter().chain([&me]).collect();
        electorate(&on, "e", &[&me, &peers[4]]);
        electorate(&on, "e-out", &[&me, &outsider]);
        roster(&on, "e-out", &[&me, &peers[5]]);
        electorate(&on, "e-big", &big);
        roster(&on, "e-big", &[&me, &peers[6]]);
        electorate(&on, "e-unpeered", &[&me, &outsider]);
        electorate(&on, "e2", &[&me, &peers[8]]);
        roster(&on, "r", &[&me, &peers[0]]);
        electorate(&off, "e", &[&off_me, &peers[4]]);

        assert!(opened(&on, grp("e"), &peers[4]), "control: an electorate member of a group of 2");
        assert!(!opened(&on, grp("r"), &peers[0]), "a plain group's member (a roster, not an electorate)");
        assert!(!opened(&on, grp("e-out"), &peers[5]), "an electorate non-member the roster names");
        assert!(!opened(&on, grp("e-big"), &peers[6]), "an electorate of k + 1 whose roster is 2");
        assert!(!opened(&on, grp("e-unpeered"), &outsider), "a member outside this node's peers");
        assert!(!opened(&on, SignalScope::Cluster, &peers[7]), "a Cluster proposal");
        assert!(!opened(&on, SignalScope::Groups(vec![Arc::from("e2")]), &peers[8]), "a Groups proposal");
        assert!(!opened(&off, grp("e"), &peers[4]), "the switch off");
        assert_eq!(on.task_ctx.electorate_routes.len(), 1, "only the control opened a route");
    }

    /// A node with ten peers (`k` = 8) and the switch on, and `p`, one of them, in the plain group `r` with it.
    fn plain_group_node() -> (crate::GossipAgent, NodeId) {
        let a = agent(true);
        let peers: Vec<NodeId> = (0..10).map(|_| NodeId::new("127.0.0.1", crate::test_util::alloc_port()).unwrap()).collect();
        for p in &peers { a.peers.pin().insert(p.clone(), mycelium_core::sim_seam::mono_instant()); }
        let me = a.node_id().clone();
        roster(&a, "r", &[&me, &peers[0]]);
        (a, peers[0].clone())
    }

    /// **A plain-group proposal on an ordinary slot opens no route** (maintainer's decision, 2026-12-16): its scope is
    /// outside the signed payload and its roster is not owner-signed, so nothing binds the group (and since the same
    /// day no plain-group slot opens one: the tests below). Seen failing first (2026-12-16) with #1016's slot-family check
    /// removed from `warm_electorate_route`: "an ordinary plain-group slot" opened a route.
    #[tokio::test]
    async fn a_plain_group_proposal_on_an_ordinary_slot_opens_no_route() {
        let (a, p) = plain_group_node();
        engine(&a).warm_electorate_route(&SignalScope::Group(Arc::from("r")), &p);
        assert!(!a.task_ctx.electorate_routes.contains(&p), "an ordinary plain-group slot");
    }

    /// **The re-scope attack opens no route** (maintainer's decision, 2026-12-16). P's genuine `PREPARE` for an ordinary
    /// slot — the bytes a `[tls]` signature covers, which do not include the scope — re-emitted by another member under
    /// a forged group `h` whose roster is `grp/h/{X}` and `grp/h/{P}`, reaches X's own consensus listener
    /// (`run_consensus_listener`). X admits and answers it (a plain group's ordinary slot is answered, as before), but
    /// opens no route to P. Without `[tls]` here: the listener decodes the same payload either way, and the scope is
    /// the attack. The answer is awaited structurally (the slot's promise in X's acceptor memory). Seen failing first
    /// (2026-12-16) with the slot-family check removed: X held a route to P.
    #[tokio::test]
    async fn a_prepare_re_scoped_under_a_forged_group_opens_no_route() {
        use crate::consensus::{consensus_kind, encode_consensus_msg, run_consensus_listener, ConsensusMsg};
        let x = agent(true);
        let peers: Vec<NodeId> = (0..10).map(|_| NodeId::new("127.0.0.1", crate::test_util::alloc_port()).unwrap()).collect();
        for p in &peers { x.peers.pin().insert(p.clone(), mycelium_core::sim_seam::mono_instant()); }
        let (p, forger) = (peers[0].clone(), peers[1].clone());
        let me = x.node_id().clone();
        roster(&x, "h", &[&me, &p]);
        let (_cancel, cancel_rx) = tokio::sync::oneshot::channel();
        let (tx_propose, rx_propose) = tokio::sync::mpsc::channel(4);
        let (_tx_commit, rx_commit) = tokio::sync::mpsc::channel(4);
        let listener = tokio::spawn(run_consensus_listener(engine(&x), cancel_rx, x.shutdown_tx.subscribe(), rx_propose, rx_commit));
        let slot = "app/rescoped";
        let prepare = encode_consensus_msg(&ConsensusMsg::Prepare { slot: Arc::from(slot), ballot: 1, proposer: p.clone() });
        tx_propose.send(crate::Signal {
            kind: Arc::from(consensus_kind::PROPOSE), scope: SignalScope::Group(Arc::from("h")), payload: prepare,
            sender: forger, nonce: 1,
        }).await.unwrap();
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(10);
        while !x.task_ctx.consensus_accepted.pin().contains_key(slot) {
            assert!(tokio::time::Instant::now() < deadline, "X's listener never answered the re-scoped PREPARE");
            tokio::task::yield_now().await;
        }
        assert!(!x.task_ctx.electorate_routes.contains(&p), "a re-scoped PREPARE aimed a route at P");
        listener.abort();
    }

    /// Feeds `msgs` (scope, message) to `x`'s own consensus listener, as if relayed by `forger`, then a sentinel
    /// `PREPARE` at the cluster's scope; returns once the sentinel is answered (its promise in `x`'s acceptor memory),
    /// so every message before it has been handled — the listener takes them in order.
    async fn through_the_listener(x: &crate::GossipAgent, forger: &NodeId, msgs: Vec<(SignalScope, crate::consensus::ConsensusMsg)>) {
        use crate::consensus::{consensus_kind, encode_consensus_msg, run_consensus_listener, ConsensusMsg};
        let (_cancel, cancel_rx) = tokio::sync::oneshot::channel();
        let (tx_propose, rx_propose) = tokio::sync::mpsc::channel(8);
        let (_tx_commit, rx_commit) = tokio::sync::mpsc::channel(4);
        let listener = tokio::spawn(run_consensus_listener(engine(x), cancel_rx, x.shutdown_tx.subscribe(), rx_propose, rx_commit));
        let sentinel = "app/sentinel";
        let someone = NodeId::new("127.0.0.1", crate::test_util::alloc_port()).unwrap();
        let tail = (SignalScope::Cluster, ConsensusMsg::Prepare { slot: Arc::from(sentinel), ballot: 1, proposer: someone });
        for (n, (scope, msg)) in msgs.into_iter().chain([tail]).enumerate() {
            tx_propose.send(crate::Signal {
                kind: Arc::from(consensus_kind::PROPOSE), scope, payload: encode_consensus_msg(&msg),
                sender: forger.clone(), nonce: n as u64 + 1,
            }).await.unwrap();
        }
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(10);
        while !x.task_ctx.consensus_accepted.pin().contains_key(sentinel) {
            assert!(tokio::time::Instant::now() < deadline, "the listener never answered the sentinel");
            tokio::task::yield_now().await;
        }
        listener.abort();
    }

    /// **A plain group's `leader/{g}` proposal opens no route** (maintainer's decision, 2026-12-16: verified
    /// electorates only). A `leader/{g}` `PREPARE` carries no freshness, so a genuine one could be replayed for ever,
    /// and without `[tls]` one can be forged outright: here, a `leader/h` `PREPARE` naming P under a forged two-member
    /// group `h` (`grp/h/{X}`, `grp/h/{P}`), the reviewer's probe on #1016, reaches X's listener. Seen failing first
    /// (2026-12-16) against #1016's head (`22854be5`, the `leader/` exception): X held a route to P.
    #[tokio::test]
    async fn a_plain_groups_leader_slot_opens_no_route() {
        use crate::consensus::ConsensusMsg;
        let (x, p) = plain_group_node();
        let me = x.node_id().clone();
        roster(&x, "h", &[&me, &p]);
        let forger = NodeId::new("127.0.0.1", crate::test_util::alloc_port()).unwrap();
        through_the_listener(&x, &forger, vec![
            (SignalScope::Group(Arc::from("h")), ConsensusMsg::Prepare { slot: Arc::from("leader/h"), ballot: 1, proposer: p.clone() }),
            (SignalScope::Group(Arc::from("r")), ConsensusMsg::Prepare { slot: Arc::from("leader/r"), ballot: 1, proposer: p.clone() }),
        ]).await;
        assert!(!x.task_ctx.electorate_routes.contains(&p), "a plain group's leader slot aimed a route at P");
    }

    /// **A genesis `PREPARE` under a plain group opens no route** (the reviewer's genesis probe on #1016): an
    /// `electorate/{g}/{epoch}` slot under `Group(g)` with no verified electorate yet, admitted by a node with
    /// `[persistence]` (a genesis is answered only by one). Seen failing first (2026-12-16) against #1016's head
    /// (`22854be5`, whose exception covered the genesis family too): X held a route to P.
    #[tokio::test]
    async fn a_genesis_prepare_under_a_plain_group_opens_no_route() {
        use crate::config::{OnUnreadable, PersistenceConfig, SyncMode};
        use crate::consensus::ConsensusMsg;
        let mut cfg = GossipConfig::default();
        cfg.bind_port = crate::test_util::alloc_port();
        cfg.consensus_votes_to_proposer = true;
        cfg.persistence = Some(PersistenceConfig {
            base_path: std::env::temp_dir().join(format!("mycelium-routes-genesis-{}", cfg.bind_port)),
            sync_mode: SyncMode::Flush, snapshot_wal_threshold: 1_000, snapshot_interval_secs: 3_600,
            on_unreadable: OnUnreadable::Refuse,
        });
        let x = crate::GossipAgent::new(NodeId::new("127.0.0.1", cfg.bind_port).unwrap(), cfg);
        let peers: Vec<NodeId> = (0..10).map(|_| NodeId::new("127.0.0.1", crate::test_util::alloc_port()).unwrap()).collect();
        for p in &peers { x.peers.pin().insert(p.clone(), mycelium_core::sim_seam::mono_instant()); }
        let p = peers[0].clone();
        let me = x.node_id().clone();
        roster(&x, "r", &[&me, &p]);
        through_the_listener(&x, &peers[1], vec![(
            SignalScope::Group(Arc::from("r")),
            ConsensusMsg::PrepareIn { slot: Arc::from("electorate/r/1"), ballot: 1, proposer: p.clone(), epoch: 0, electorate: [0; 32] },
        )]).await;
        assert!(!x.task_ctx.electorate_routes.contains(&p), "a genesis PREPARE under a plain group aimed a route at P");
    }
}
