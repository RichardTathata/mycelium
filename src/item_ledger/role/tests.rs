//! The machine's rules one by one, on a network that does as each test says. Against every schedule: `mycelium-model`, `world`.

use super::*;
use crate::NodeId;
use crate::item_ledger::{Body, Change, Fingerprint, IdSource, ItemId, ItemRef, Ledger, Limits, Run, Term};
use std::collections::{HashMap, VecDeque};
use std::time::Duration;

#[derive(Clone, Debug, PartialEq)]
struct Blob(usize);
impl Body for Blob {
    fn fingerprint(&self) -> Fingerprint {
        Fingerprint([1; 16])
    }
    fn size(&self) -> usize {
        self.0
    }
}

#[derive(Default)]
struct Table(HashMap<ItemRef, u64>);
impl Leases for Table {
    fn left_ms(&self, at: ItemRef) -> Option<u64> {
        self.0.get(&at).copied()
    }
    fn running(&self) -> Vec<Lease> {
        self.0.iter().map(|(at, ms)| (*at, *ms)).collect()
    }
}

const LOOK: u64 = 10_000;
const WALL: u64 = 1_800_000_000_000;

struct One {
    id: NodeId,
    machine: Machine<Blob>,
    ledger: Ledger<Blob>,
    ids: IdSource,
    leases: Table,
    log_accepts: bool,
    incomplete: bool,
    doors: Option<Doors>,
    warned: Vec<Warning>,
    /// Out of sight: its advertisement is not seen, and what is sent to it is lost.
    gone: bool,
}

type Rule = Box<dyn FnMut(usize, usize, &Request<Blob>) -> bool>;

/// Nodes in the ring's order: the first stands before the second, other things being equal.
struct Net {
    nodes: Vec<One>,
    now: u64,
    queue: VecDeque<(usize, usize, u64, Request<Blob>, u64)>,
    /// Whether a request gets through, with its answer.
    carries: Rule,
    /// What was sent: from, to, the request's kind and the entries in it, and how long its sender waits.
    sent: Vec<(usize, usize, &'static str, usize, u64)>,
    /// Advertisements that a test holds back or makes up.
    says: HashMap<usize, Claim>,
    /// Nodes that do not find their own advertisement, nor any other.
    blind: std::collections::HashSet<usize>,
    /// How long a page takes to be answered.
    page_ms: u64,
    /// The next so many writes at a node are refused, though its log says that it accepts.
    refuse: HashMap<usize, usize>,
    /// The nodes have nobody to hear.
    alone: bool,
}

fn names(count: usize) -> Vec<NodeId> {
    let all: Vec<NodeId> = (0..count as u16).map(|i| NodeId::new("127.0.0.1", 41_000 + i).unwrap()).collect();
    crate::election::rank("ring", &all, crate::election::Rule::Rendezvous).into_iter().cloned().collect()
}

impl Net {
    fn new(parts: &[Part], change: impl Fn(usize, &mut RoleConfig)) -> Net {
        let nodes = names(parts.len())
            .into_iter()
            .enumerate()
            .map(|(i, id)| {
                let mut config = RoleConfig::new(id.clone(), "ring", parts[i], Duration::from_millis(LOOK));
                change(i, &mut config);
                One {
                    machine: Machine::new(config, None, 0),
                    id,
                    ledger: Ledger::new(),
                    ids: IdSource::for_test(Term::for_test(WALL, None, 1 + i as u64)),
                    leases: Table::default(),
                    log_accepts: true,
                    incomplete: false,
                    doors: None,
                    warned: Vec::new(),
                    gone: false,
                }
            })
            .collect();
        Net { nodes, now: 0, queue: VecDeque::new(), carries: Box::new(|_, _, _| true), sent: Vec::new(), says: HashMap::new(), blind: Default::default(), page_ms: 0, refuse: HashMap::new(), alone: false }
    }

    /// Open the store of `i` again, with this configuration: what it holds stays.
    fn reopen(&mut self, i: usize, part: Part, damaged: Option<&str>, change: impl Fn(&mut RoleConfig)) {
        let mut config = RoleConfig::new(self.nodes[i].id.clone(), "ring", part, Duration::from_millis(LOOK));
        change(&mut config);
        self.nodes[i].machine = Machine::new(config, damaged.map(String::from), self.now);
        self.nodes[i].incomplete = damaged.is_some();
        self.nodes[i].gone = false;
        self.draw(i);
    }

    fn draw(&mut self, i: usize) {
        let newest = self.nodes[i].ledger.newest_term();
        self.nodes[i].ids = IdSource::for_test(Term::for_test(WALL + self.now, newest, 7 + i as u64));
    }

    fn here<R>(&self, i: usize, f: impl FnOnce(&Machine<Blob>, &Here<'_, Blob>) -> R) -> R {
        let n = &self.nodes[i];
        f(&n.machine, &Here { ledger: &n.ledger, ids: &n.ids, leases: &n.leases, log_accepts: n.log_accepts, incomplete: n.incomplete, now_ms: self.now, wall_ms: WALL + self.now })
    }

    fn status(&self, i: usize) -> Status {
        self.here(i, |m, h| m.status(h))
    }

    fn stands(&self) -> Vec<Stand> {
        self.nodes.iter().map(|n| n.machine.stand()).collect()
    }

    fn put(&mut self, i: usize, size: usize) -> ItemRef {
        let at = ItemRef { id: self.nodes[i].ids.issue().unwrap(), hop: 0 };
        let _ = self.nodes[i].ledger.apply(Change::Live { at, body: Blob(size) });
        self.step(i, Input::Changed(vec![at.id]));
        at
    }

    fn finish(&mut self, i: usize, at: ItemRef) {
        let _ = self.nodes[i].ledger.apply(Change::Done(Run::one(at)));
        self.step(i, Input::Changed(vec![at.id]));
    }

    fn step(&mut self, i: usize, input: Input<Blob>) -> Vec<Reply<Blob>> {
        let mut inputs = VecDeque::from([input]);
        let mut answers = Vec::new();
        while let Some(input) = inputs.pop_front() {
            let n = &mut self.nodes[i];
            let here = Here { ledger: &n.ledger, ids: &n.ids, leases: &n.leases, log_accepts: n.log_accepts, incomplete: n.incomplete, now_ms: self.now, wall_ms: WALL + self.now };
            for e in n.machine.step(&here, input) {
                match e {
                    Effect::Send { call, to, request, wait_ms } => {
                        let to = self.nodes.iter().position(|n| n.id == to).unwrap();
                        let (kind, entries) = match &request {
                            Request::State { .. } => ("state", 0),
                            Request::Compare { ask, .. } => ("compare", ask.limits.entries),
                            Request::Values { changes, .. } => ("values", changes.len()),
                        };
                        self.sent.push((i, to, kind, entries, wait_ms));
                        self.queue.push_back((i, to, call, request, wait_ms));
                    }
                    Effect::Answer { reply, .. } => answers.push(reply),
                    Effect::Write { write, changes } => {
                        let refused = self.refuse.get_mut(&i).filter(|n| **n > 0).map(|n| *n -= 1).is_some();
                        let ok = self.nodes[i].log_accepts && !refused;
                        if ok {
                            for c in changes {
                                let _ = self.nodes[i].ledger.apply(c);
                            }
                        }
                        inputs.push_back(Input::Written { write, ok });
                    }
                    Effect::NewTerm => {
                        self.draw(i);
                        inputs.push_back(Input::Drawn);
                    }
                    Effect::MadeWhole => self.nodes[i].incomplete = false,
                    Effect::Advertise => {}
                    Effect::Doors(d) => self.nodes[i].doors = Some(d),
                    Effect::Lease((at, ms)) => {
                        let lease = self.nodes[i].leases.0.entry(at).or_insert(ms);
                        *lease = ms.max(*lease);
                    }
                    Effect::Warn(w) => self.nodes[i].warned.push(w),
                }
                if self.nodes[i].machine.stand() == Stand::Opening {
                    unreachable!()
                }
            }
        }
        answers
    }

    /// Everything that is under way, and what follows from it.
    fn drain(&mut self) {
        for _ in 0..200_000 {
            let Some((from, to, call, request, wait_ms)) = self.queue.pop_front() else { return };
            let through = !self.nodes[to].gone && !self.nodes[from].gone && (self.carries)(from, to, &request);
            let reply = if through {
                self.now += if matches!(request, Request::Compare { .. }) { self.page_ms } else { 0 };
                let who = self.nodes[from].id.clone();
                self.step(to, Input::Request { token: call, from: who, request }).pop()
            } else {
                // a list's message is under way beside everything else, and costs no time of its own
                self.now += if matches!(request, Request::Values { .. }) { 0 } else { wait_ms };
                None
            };
            self.step(from, Input::Reply { call, reply });
        }
        panic!("the machines never stop talking");
    }

    fn look(&mut self, i: usize) {
        let others: Vec<(NodeId, Claim, u64)> = (0..self.nodes.len())
            .filter(|j| *j != i && !self.blind.contains(&i) && !self.nodes[*j].gone && !self.nodes[i].gone)
            .map(|j| (self.nodes[j].id.clone(), self.says.get(&j).cloned().unwrap_or_else(|| self.here(j, |m, h| m.claim(h))), self.now))
            .collect();
        let heard = !others.is_empty();
        if !self.nodes[i].gone {
            let look = Look { others, heard: heard || self.alone, alone: self.alone, settle_ms: 2 * LOOK, sees_itself: !self.blind.contains(&i) };
            self.step(i, Input::Look(look));
        }
    }

    /// `rounds` looks of every node, with all that follows.
    fn run(&mut self, rounds: usize) {
        for _ in 0..rounds {
            self.now += LOOK;
            for i in 0..self.nodes.len() {
                self.look(i);
                self.drain();
            }
        }
    }

    fn equal(&self) -> bool {
        self.nodes.windows(2).all(|w| w[0].ledger.digest() == w[1].ledger.digest())
    }
}

use Stand::{Candidate, Filling, Mirror as Mirrors, Serving};

// ── who begins ──

#[test]
fn of_two_that_start_together_one_serves_and_the_other_mirrors_it() {
    let mut net = Net::new(&[Part::Auto, Part::Auto], |_, _| {});
    net.look(0);
    assert_eq!((net.stands()[0], net.nodes[0].doors.clone()), (Candidate, Some(Doors::Shut { why: Candidate, ask_instead: None })));
    net.run(5);
    assert_eq!((net.stands(), net.nodes[0].doors.clone()), (vec![Serving, Mirrors], Some(Doors::Open)));
    let first = net.nodes[0].id.clone();
    assert_eq!(net.nodes[1].doors, Some(Doors::Shut { why: Mirrors, ask_instead: Some(first.clone()) }));
    let view = [(net.nodes[0].id.clone(), net.here(0, |m, h| m.claim(h))), (net.nodes[1].id.clone(), net.here(1, |m, h| m.claim(h)))];
    assert_eq!(choose("ring", view.iter().map(|(n, c)| (n, c))), Some(&first));
    // and it follows what changes
    let at = net.put(0, 10);
    net.drain();
    assert!(net.equal());
    net.finish(0, at);
    net.drain();
    assert!(net.equal() && net.nodes[1].ledger.live_len() == 0);
}

/// Without peers, or told to, a store serves at its first look; with peers an empty one takes its time.
#[test]
fn who_has_nobody_to_wait_for_does_not_wait() {
    for (part, alone, start_empty, serves_at) in [
        (Part::Primary, true, false, 1),
        (Part::Primary, false, true, 1),
        (Part::Auto, true, false, 2),     // its view holds still, and the settle is over
        (Part::Primary, false, false, 5), // twice the settle after the first hearing: nobody ever answered
    ] {
        let mut net = Net::new(&[part], |_, c| c.start_empty = start_empty);
        net.alone = alone;
        let mut looks = 0;
        while net.stands()[0] != Serving {
            net.run(1);
            looks += 1;
            assert!(looks < 20);
        }
        assert_eq!(looks, serves_at, "{part:?}");
    }
}

/// A configured node with a history listens until it has heard one other node, at most two seconds.
#[test]
fn a_configured_node_listens_before_it_serves_and_does_not_take_the_role_back() {
    let start = || {
        let mut net = Net::new(&[Part::Primary, Part::Mirror], |_, _| {});
        net.put(0, 10);
        net.run(3);
        assert_eq!(net.stands(), [Serving, Mirrors]);
        net.nodes[0].gone = true;
        net.run(4);
        assert_eq!(net.stands()[1], Serving, "the mirror took the role");
        net.put(1, 20);
        net.reopen(0, Part::Primary, None, |_| {});
        net
    };
    // it hears of the one that serves: it mirrors that, and says so
    let mut net = start();
    net.look(0);
    net.drain();
    assert_eq!(net.stands(), [Mirrors, Serving]);
    let of = net.nodes[1].id.clone();
    assert_eq!(net.nodes[0].warned, [Warning::ConfiguredAsMirror { of }]);
    assert!(net.status(0).configured_as_mirror && net.status(0).counters.configured_as_mirror == 1);
    net.run(20);
    assert_eq!(net.stands(), [Mirrors, Serving], "and it stays so");
    assert!(net.equal());

    // it hears nobody: it serves after two seconds and not before
    let mut net = start();
    net.nodes[1].gone = true;
    net.look(0);
    assert_eq!((net.stands()[0], net.here(0, |m, _| m.look_at_ms())), (Candidate, Some(net.now + FIRST_HEARING_MS)));
    net.now += FIRST_HEARING_MS - 1;
    net.look(0);
    assert_eq!(net.stands()[0], Candidate);
    net.now += 1;
    net.look(0);
    assert_eq!((net.stands()[0], net.here(0, |m, _| m.look_at_ms())), (Serving, None));
    // and when it hears of the other later, the role is its own again, by copy first, and nothing is lost
    net.nodes[1].gone = false;
    net.run(4);
    assert_eq!(net.stands(), [Serving, Mirrors]);
    let to = net.nodes[0].id.clone();
    assert!(net.nodes[1].warned.contains(&Warning::GaveWay { to }) && net.equal());
    assert_eq!((net.nodes[0].ledger.live_len(), net.status(1).counters.gave_way, net.status(1).counters.gave_way_configured), (2, 1, 0));
}

#[test]
fn of_two_configured_primaries_the_worse_gives_way_and_it_is_counted_as_a_fault() {
    let mut net = Net::new(&[Part::Primary, Part::Primary], |_, c| c.start_empty = true);
    net.nodes[1].gone = true;
    net.run(1);
    net.nodes[1].gone = false;
    net.nodes[0].gone = true;
    net.run(1);
    net.nodes[0].gone = false;
    assert_eq!(net.stands(), [Serving, Serving]);
    net.put(0, 1);
    net.put(1, 1);
    net.run(4);
    assert_eq!(net.stands(), [Serving, Mirrors]);
    let other = net.nodes[0].id.clone();
    assert!(net.nodes[1].warned.contains(&Warning::TwoConfigured { other }) && net.equal());
    assert_eq!(net.status(1).counters.gave_way_configured, 1);
}

// ── filling ──

/// A primary that comes back empty holds what its mirror holds before it serves, under the term it filled with.
#[test]
fn an_empty_primary_fills_from_its_mirror_and_serves_under_the_same_term() {
    let mut net = Net::new(&[Part::Primary, Part::Mirror], |_, _| {});
    net.put(0, 10);
    net.run(3);
    net.nodes[0].ledger = Ledger::new();
    net.reopen(0, Part::Primary, None, |_| {});
    net.look(0);
    net.look(0);
    assert_eq!(net.stands()[0], Filling);
    let term = net.nodes[0].ids.term();
    let s = net.status(0);
    assert_eq!((s.waiting_for.len(), s.expected, s.counters.fills, s.limit_at_ms), (1, 1, 1, Some(net.now + FILL_LOOKS * LOOK)));
    let mut messages = 0;
    while net.stands()[0] != Serving {
        if net.queue.is_empty() {
            net.now += LOOK;
            (0..2).for_each(|i| net.look(i));
        }
        let Some((from, to, call, request, _)) = net.queue.pop_front() else { continue };
        let who = net.nodes[from].id.clone();
        let reply = net.step(to, Input::Request { token: call, from: who, request }).pop();
        net.step(from, Input::Reply { call, reply });
        messages += 1;
        assert!(messages < 100);
    }
    // the very step in which it begins to serve
    assert_eq!((net.stands(), net.nodes[0].ledger.live_len()), (vec![Serving, Mirrors], 1));
    assert_eq!(net.nodes[0].ids.term(), term);
    assert_eq!(net.status(0).waiting_for, [], "what the mirror said while it filled counts");
}

/// The advertisement says "ended with your term", and the mirror, asked, no longer does.
#[test]
fn an_old_advertisement_does_not_open_the_doors() {
    let mut net = Net::new(&[Part::Primary, Part::Mirror], |_, _| {});
    net.put(0, 10);
    net.run(3);
    net.nodes[0].ledger = Ledger::new();
    net.reopen(0, Part::Primary, None, |_| {});
    let (primary, term) = (net.nodes[0].id.clone(), net.nodes[0].ids.term());
    let old = Claim { stand: Mirrors, follows: Some(primary), ended: Some(term), ..net.here(1, |m, h| m.claim(h)) };
    net.says.insert(1, old);
    net.nodes[1].log_accepts = false; // so it does not begin a pass
    for _ in 0..6 {
        net.now += LOOK;
        net.look(0);
        net.drain();
        assert_eq!(net.stands()[0], Filling);
    }
    assert!(net.sent.iter().filter(|s| (s.0, s.2) == (0, "state")).count() >= 4, "it asked each time");
    assert_eq!(net.status(0).waiting_for.len(), 1);
}

/// A mirror that says nothing, and a node that goes on reading its log, are waited for up to the limit, and then named.
#[test]
fn the_wait_is_bounded_and_the_missing_are_named() {
    for stand in [Mirrors, Stand::Opening] {
        let mut net = Net::new(&[Part::Primary, Part::Mirror], |_, _| {});
        let claim = Claim { stand, held: 7, ..net.here(1, |m, h| m.claim(h)) };
        net.says.insert(1, claim);
        net.nodes[1].log_accepts = false;
        let mut looks = 0;
        while net.stands()[0] != Serving {
            net.now += LOOK;
            net.look(0);
            net.drain();
            looks += 1;
            assert!(looks < 40);
        }
        assert_eq!(looks, 1 + FILL_LOOKS as usize);
        let missing = vec![net.nodes[1].id.clone()];
        assert_eq!(net.nodes[0].warned, [Warning::FillLimit { missing: missing.clone() }]);
        let s = net.status(0);
        assert_eq!((s.stand, s.waiting_for, s.expected, s.counters.fill_limit_reached), (Serving, missing, 7, 1), "and it goes on saying so");
    }
}

/// A store whose log was damaged waits without a limit, for a mirror or for the operator to name that very file.
#[test]
fn a_damaged_store_serves_only_with_a_mirrors_word_or_the_operators() {
    let file = "damaged-0000000000000003";
    let alone = |accept: Option<&str>| {
        let mut net = Net::new(&[Part::Primary], |_, _| {});
        net.put(0, 10);
        net.reopen(0, Part::Primary, Some(file), |c| c.accept_incomplete = accept.map(String::from));
        net.run(30);
        (net.stands()[0], net.status(0).incomplete, net.status(0).limit_at_ms)
    };
    assert_eq!(alone(None), (Filling, Some(file.into()), None));
    assert_eq!(alone(Some("damaged-0000000000000002")), (Filling, Some(file.into()), None), "the last damage's name is not this one's");
    assert_eq!(alone(Some(file)).0, Serving);
    // with a mirror it fills, serves, and its log is told, however often that takes
    let mut net = Net::new(&[Part::Primary, Part::Mirror], |_, _| {});
    net.put(0, 10);
    net.put(0, 10);
    net.run(3);
    let first = net.nodes[0].ledger.live().next().unwrap().0;
    net.nodes[0].ledger = Ledger::new();
    net.reopen(0, Part::Primary, Some(file), |_| {});
    let _ = net.nodes[0].ledger.apply(Change::Live { at: first.at, body: Blob(10) });
    net.run(5);
    assert_eq!((net.stands()[0], net.nodes[0].incomplete, net.status(0).incomplete, net.nodes[0].ledger.live_len()), (Serving, false, None, 2));
}

// ── taking the role ──

/// Two mirrors lose their primary: the worse one waits longer. If the better one dies meanwhile, it takes the role then.
#[test]
fn the_worse_mirror_waits_two_looks_longer_for_the_better_one() {
    for better_dies in [false, true] {
        let mut net = Net::new(&[Part::Mirror, Part::Mirror, Part::Primary], |_, _| {});
        net.put(2, 10);
        net.run(3);
        assert_eq!(net.stands(), [Mirrors, Mirrors, Serving]);
        net.nodes[2].gone = true;
        net.run(1);
        net.nodes[0].gone = better_dies;
        let mut took = Vec::new();
        for look in 2..=6 {
            net.run(1);
            took.extend((0..2).filter(|i| net.stands()[*i] == Serving).map(|i| (look, i)));
        }
        let first = took[0];
        if better_dies {
            assert_eq!(first, (2, 1), "nobody better is seen any more");
        } else {
            assert_eq!((first, net.stands()), ((2, 0), vec![Serving, Mirrors, Serving]));
            assert_eq!(net.status(1).counters.promoted, 0);
        }
    }
    // the better one is seen, and never takes the role
    let mut net = Net::new(&[Part::Mirror, Part::Mirror, Part::Primary], |_, _| {});
    net.put(2, 10);
    net.run(3);
    net.nodes[2].gone = true;
    let looks = |net: &mut Net| {
        for look in 1..20 {
            net.now += LOOK;
            net.look(1);
            net.drain();
            if net.stands()[1] == Serving {
                return look;
            }
        }
        panic!("it waits for ever")
    };
    assert_eq!(looks(&mut net), GONE_LOOKS + BETTER_MIRROR_LOOKS);
}

#[test]
fn a_mirror_that_never_saw_a_primary_waits_longer_and_fills_if_it_holds_nothing() {
    let mut net = Net::new(&[Part::Mirror], |_, _| {});
    net.run(NEVER_SEEN_LOOKS as usize - 1);
    assert_eq!(net.stands()[0], Mirrors);
    let term = net.nodes[0].ids.term();
    net.run(1);
    assert_eq!((net.stands()[0], net.status(0).counters.fills), (Serving, 1), "nobody to fill from");
    assert_ne!(net.nodes[0].ids.term(), term, "who takes the role takes a new term");
}

/// From the review of #1182: a mirror comes back with what it held. An item was completed while it was away, and the primary
/// stops before the mirror's first pass is over, though new work already reaches it. It does not know what it lacks, so it waits
/// for that primary, up to the limit, and does not offer the item again.
#[test]
fn a_mirror_that_has_not_compared_yet_waits_for_its_primary_before_it_serves() {
    for comes_back in [true, false] {
        let mut net = Net::new(&[Part::Primary, Part::Mirror], |_, c| c.start_empty = true);
        net.run(1);
        let done = net.put(0, 1);
        net.run(2);
        net.nodes[1].gone = true;
        net.finish(0, done);
        net.run(1);
        // back, with its log; its pass does not get through, and what is new does
        net.reopen(1, Part::Mirror, None, |_| {});
        net.carries = Box::new(|_, _, r| !matches!(r, Request::Compare { .. }));
        net.run(1);
        let new = net.put(0, 1);
        net.drain();
        assert!(net.nodes[1].ledger.body(new).is_some() && net.nodes[1].ledger.body(done).is_some());
        net.nodes[0].gone = true;
        net.run(GONE_LOOKS as usize + 1);
        let primary = net.nodes[0].id.clone();
        assert_eq!((net.stands()[1], net.status(1).waiting_for), (Filling, vec![primary.clone()]));
        net.carries = Box::new(|_, _, _| true);
        if comes_back {
            net.reopen(0, Part::Primary, None, |_| {});
            net.run(4);
            assert_eq!(net.stands(), [Serving, Mirrors]);
            assert!(net.equal() && net.nodes[1].ledger.body(done).is_none(), "it learns that the item is done, and never offered it");
        } else {
            net.run(FILL_LOOKS as usize);
            assert_eq!((net.stands()[1], net.status(1).waiting_for), (Serving, vec![primary.clone()]), "it goes on saying so");
            assert!(net.nodes[1].warned.contains(&Warning::FillLimit { missing: vec![primary] }));
        }
    }
    // one that had taken its primary in serves at once, as ever
    let mut net = Net::new(&[Part::Primary, Part::Mirror], |_, c| c.start_empty = true);
    net.run(1);
    net.put(0, 1);
    net.run(2);
    net.nodes[0].gone = true;
    net.run(GONE_LOOKS as usize);
    assert_eq!(net.stands()[1], Serving);
}

/// #1183: a mirror takes the role while its primary lives. Each refuses what the other replicates; then they become one.
#[test]
fn a_mirror_that_promotes_beside_its_living_primary() {
    let mut net = Net::new(&[Part::Auto, Part::Auto], |_, _| {});
    net.run(5);
    net.put(0, 10);
    net.run(1);
    for _ in 0..3 {
        net.nodes[0].gone = true;
        net.now += LOOK;
        net.look(1);
        net.nodes[0].gone = false;
    }
    assert_eq!(net.stands(), [Serving, Serving]);
    assert_ne!(net.nodes[0].ids.term(), net.nodes[1].ids.term());
    let (a, b) = (net.put(0, 1), net.put(1, 1));
    assert_ne!(a.id, b.id);
    net.drain();
    assert_eq!((net.nodes[0].ledger.live_len(), net.nodes[1].ledger.live_len()), (2, 2), "the list was for the mirror's last life");
    net.run(4);
    assert_eq!(net.stands(), [Serving, Mirrors]);
    assert!(net.equal() && net.nodes[0].ledger.live_len() == 3);
}

// ── giving way ──

/// It copies while it serves, and shuts its doors only when the other holds all and says once more that it serves.
#[test]
fn a_primary_serves_until_its_copy_is_over() {
    let mut net = Net::new(&[Part::Auto, Part::Auto], |_, c| c.start_empty = true);
    for i in 0..2 {
        net.nodes[1 - i].gone = true;
        net.run(6);
        net.nodes[1 - i].gone = false;
    }
    assert_eq!(net.stands(), [Serving, Serving]);
    for i in 0..20 {
        net.put(i % 2, 10);
    }
    (0..2).for_each(|_| net.look(1));
    let mut served_while_copying = 0;
    while let Some((from, to, call, request, _)) = net.queue.pop_front() {
        if net.status(1).giving_way_to.is_some() {
            assert_eq!(net.nodes[1].doors, Some(Doors::Open));
            served_while_copying += 1;
            if served_while_copying < 5 {
                net.put(1, 10); // and it takes in work
            }
        }
        let who = net.nodes[from].id.clone();
        let reply = net.step(to, Input::Request { token: call, from: who, request }).pop();
        net.step(from, Input::Reply { call, reply });
        if net.stands()[1] == Mirrors {
            assert_eq!(net.nodes[0].ledger.live_len(), 24, "what it took in while it copied is there too, and is offered");
        }
    }
    assert!(served_while_copying >= 4, "{served_while_copying}");
    assert_eq!(net.stands(), [Serving, Mirrors]);
    net.run(1);
    assert!(net.equal());
    assert_eq!(net.nodes[0].ledger.live_len(), 24);
}

/// Two that serve, each with an item that the other does not hold: the first stands before the second.
fn two_that_serve() -> Net {
    let mut net = Net::new(&[Part::Auto, Part::Auto], |_, c| c.start_empty = true);
    for i in 0..2 {
        net.nodes[1 - i].gone = true;
        net.run(6);
        net.nodes[1 - i].gone = false;
    }
    assert_eq!(net.stands(), [Serving, Serving]);
    net.put(0, 1);
    net.put(1, 1);
    net
}

/// The one that stands before it does not answer: this one goes on serving.
#[test]
fn a_primary_does_not_give_way_to_one_that_does_not_answer() {
    let mut net = two_that_serve();
    net.carries = Box::new(|_, to, _| to != 0);
    net.run(6);
    assert_eq!((net.stands(), net.status(1).rivals.rivals, net.nodes[1].doors.clone()), (vec![Serving, Serving], 1, Some(Doors::Open)));
    net.carries = Box::new(|_, _, _| true);
    net.run(4);
    assert_eq!(net.stands(), [Serving, Mirrors]);
}

/// The one that stands before it says that it does not serve any more, whatever its advertisement says.
#[test]
fn a_primary_does_not_give_way_to_an_old_advertisement() {
    for empty in [false, true] {
        let mut net = two_that_serve();
        let old = net.here(0, |m, h| m.claim(h));
        net.reopen(0, Part::Mirror, None, |_| {});
        net.says.insert(0, old);
        if empty {
            net.nodes[1].ledger = Ledger::new(); // it would need no copy
        }
        for _ in 0..5 {
            net.now += LOOK;
            net.look(1);
            net.drain();
            assert_eq!((net.stands()[1], net.nodes[1].doors.clone()), (Serving, Some(Doors::Open)), "empty: {empty}");
        }
    }
}

/// The other's log refuses for a moment, in the middle of the copy. It is well when this one asks again, and does not hold
/// what it was sent: the copy begins anew.
#[test]
fn a_copy_that_was_refused_in_part_is_no_copy() {
    let mut net = two_that_serve();
    (0..2).for_each(|_| net.look(1));
    let mut refused = 0;
    while let Some((from, to, call, request, _)) = net.queue.pop_front() {
        net.nodes[0].log_accepts = refused > 0 || !(from == 1 && matches!(&request, Request::Values { .. }));
        refused += usize::from(!net.nodes[0].log_accepts);
        let who = net.nodes[from].id.clone();
        let reply = net.step(to, Input::Request { token: call, from: who, request }).pop();
        net.step(from, Input::Reply { call, reply });
        assert!(net.stands()[1] == Serving || net.nodes[0].ledger.live_len() == 2, "it gave up what the other does not have");
    }
    net.nodes[0].log_accepts = true;
    assert_eq!((refused, net.stands()[1]), (1, Serving));
    net.run(4);
    assert_eq!(net.stands(), [Serving, Mirrors]);
}

/// Of two, the one whose log refuses gives way, though it would stand first. What it holds it sends before that: sending needs
/// no log. When its log is well again it takes in what it lacks.
#[test]
fn a_primary_whose_log_refuses_gives_way_and_brings_what_it_holds() {
    let mut net = two_that_serve();
    net.nodes[0].log_accepts = false;
    net.run(4);
    assert_eq!((net.stands(), net.nodes[1].ledger.live_len(), net.nodes[0].ledger.live_len()), (vec![Mirrors, Serving], 2, 1));
    net.run(3);
    assert_eq!(net.status(1).waiting_for, [], "the other has all of it, whatever its own log does");
    net.nodes[0].log_accepts = true;
    net.run(5);
    assert!(net.equal());
}

/// Its log refuses and nobody else serves. It goes on until a mirror holds all that it holds; then that one takes the role.
#[test]
fn a_primary_whose_log_goes_on_refusing_lets_a_mirror_take_over() {
    let mut net = Net::new(&[Part::Primary, Part::Mirror], |_, c| c.start_empty = true);
    net.run(1);
    net.put(0, 1);
    net.run(3);
    net.nodes[0].log_accepts = false;
    net.run(2);
    assert_eq!(net.stands(), [Serving, Mirrors], "it may only have been a moment");
    net.run(1);
    assert_eq!(net.stands(), [Mirrors, Mirrors]);
    let heir = net.nodes[1].id.clone();
    assert!(net.nodes[0].warned.contains(&Warning::SteppedDown { for_node: heir }));
    net.run(3);
    assert_eq!((net.stands(), net.status(0).counters.stepped_down), (vec![Mirrors, Serving], 1));
    // a mirror that has not taken in all of it does not get the role, nor does one whose own log refuses
    for own_log in [false, true] {
        let mut net = Net::new(&[Part::Primary, Part::Mirror], |_, c| c.start_empty = true);
        net.run(1);
        net.nodes[1].log_accepts = own_log;
        net.put(0, 1);
        net.carries = Box::new(move |_, _, r| own_log && !matches!(r, Request::Compare { .. }) || matches!(r, Request::State { .. }));
        net.nodes[1].ledger = Ledger::new();
        net.reopen(1, Part::Mirror, None, |_| {});
        net.nodes[0].log_accepts = false;
        net.run(8);
        assert_eq!(net.stands(), [Serving, Mirrors], "own log accepts: {own_log}");
    }
}

/// The review's case: a damaged store and an empty mirror, which has "ended" at once because it has nothing.
#[test]
fn only_a_mirror_that_knew_a_store_can_make_up_for_its_damage() {
    let file = "damaged-0000000000000003";
    let mut net = Net::new(&[Part::Primary, Part::Mirror], |_, _| {});
    net.put(0, 1);
    net.put(0, 1);
    net.run(3);
    let lost = net.nodes[0].ledger.live().next().unwrap().0.at;
    let damage = |net: &mut Net| {
        let kept = net.nodes[0].ledger.live().last().unwrap().0.at;
        net.nodes[0].ledger = Ledger::new();
        let _ = net.nodes[0].ledger.apply(Change::Live { at: kept, body: Blob(1) });
        net.reopen(0, Part::Primary, Some(file), |_| {});
    };
    // a new mirror in the place of the one that knew it
    damage(&mut net);
    net.nodes[1].ledger = Ledger::new();
    net.reopen(1, Part::Mirror, None, |_| {});
    net.run(30);
    let s = net.status(0);
    assert_eq!((net.stands()[0], s.needs_a_mirror_that_knew_it, s.incomplete.as_deref()), (Filling, true, Some(file)));
    // the same with the one that knew it
    let mut net = Net::new(&[Part::Primary, Part::Mirror], |_, _| {});
    net.put(0, 1);
    net.put(0, 1);
    net.run(3);
    damage(&mut net);
    net.look(0);
    net.look(0);
    assert!(net.status(0).incomplete.is_some());
    net.run(5);
    let s = net.status(0);
    assert_eq!((net.stands()[0], s.needs_a_mirror_that_knew_it, s.incomplete, net.nodes[0].incomplete), (Serving, false, None, false));
    assert_eq!(net.nodes[0].ledger.live_len(), 2);
    assert_ne!(lost.id, ItemId::FIRST);
}

/// A damaged store that mirrors one that never knew it is a good mirror, and still incomplete: it says so, and waits when it
/// has to take the role.
#[test]
fn a_damaged_store_stays_incomplete_beside_a_primary_that_never_knew_it() {
    let mut net = Net::new(&[Part::Primary, Part::Mirror], |_, c| c.start_empty = true);
    net.run(1);
    net.put(0, 1);
    net.reopen(1, Part::Mirror, Some("damaged-0000000000000001"), |_| {});
    net.run(6);
    assert!(net.equal() && net.status(0).waiting_for.is_empty());
    assert!(net.status(1).incomplete.is_some() && net.nodes[1].incomplete);
    net.nodes[0].gone = true;
    net.run(20);
    assert_eq!(net.stands()[1], Filling);
}

/// The review's case: an item is handed out while the copy runs, after its lease could go with it. The doors shut, and the
/// lease goes over before this node says that it is a mirror.
#[test]
fn a_lease_of_the_last_moment_goes_over_before_the_role_does() {
    let mut net = two_that_serve();
    let at = net.put(1, 1);
    (0..2).for_each(|_| net.look(1));
    let mut shut_first = false;
    while let Some((from, to, call, request, _)) = net.queue.pop_front() {
        if from == 1 && matches!(&request, Request::Values { .. }) && net.nodes[1].leases.0.is_empty() {
            net.nodes[1].leases.0.insert(at, 5_000); // the item is on its way without it
        }
        let who = net.nodes[from].id.clone();
        let reply = net.step(to, Input::Request { token: call, from: who, request }).pop();
        net.step(from, Input::Reply { call, reply });
        let shut = matches!(net.nodes[1].doors, Some(Doors::Shut { .. }));
        shut_first |= shut && net.stands()[1] == Serving;
        assert!(net.stands()[1] == Serving || net.nodes[0].leases.0.contains_key(&at), "it is a mirror, and the lease is not over");
    }
    assert!(shut_first && net.stands() == [Serving, Mirrors]);
}

/// A caller's change was being written when the doors shut. It is told after: "ended" is taken back until the primary has it.
#[test]
fn a_change_that_was_being_written_when_the_doors_shut_is_not_left_behind() {
    let mut net = two_that_serve();
    net.run(4);
    assert_eq!((net.stands(), net.status(0).waiting_for.len()), (vec![Serving, Mirrors], 0));
    net.put(1, 1);
    assert_eq!(net.here(1, |m, h| m.claim(h)).ended, None);
    net.look(1);
    net.drain();
    assert!(net.equal());
}

// ── passes: slow, stuck, growing, behind ──

/// #1183: a link that carries ten entries before a request times out. The pass asks for half until it gets through.
#[test]
fn a_slow_link_gets_smaller_pages_and_the_pass_ends() {
    let mut net = Net::new(&[Part::Primary, Part::Mirror], |_, c| c.start_empty = true);
    net.run(1);
    for _ in 0..200 {
        net.put(0, 10);
    }
    net.carries = Box::new(|_, _, r| match r {
        Request::Compare { ask, .. } => ask.limits.entries <= 10,
        Request::Values { changes, .. } => changes.len() <= 10,
        Request::State { .. } => true,
    });
    net.drain(); // the primary's list gets through as well
    assert!(net.equal(), "{} of 200", net.nodes[1].ledger.live_len());
    net.nodes[1].ledger = Ledger::new();
    net.reopen(1, Part::Mirror, None, |_| {});
    net.sent.clear();
    net.run(1);
    assert!(net.equal(), "{} of 200", net.nodes[1].ledger.live_len());
    let sizes: Vec<usize> = net.sent.iter().filter(|s| (s.0, s.2) == (1, "compare")).map(|s| s.3).collect();
    assert!(sizes.windows(2).take(9).all(|w| w[1] <= w[0]) && sizes.contains(&8), "{sizes:?}");
}

/// #1183: a link that carries nothing but the smallest messages. The pass stays where it is and says so; the waits grow to a
/// minute and no further; when the link is well it goes on from there.
#[test]
fn a_pass_that_does_not_get_on_says_where_and_goes_on_from_there() {
    let mut net = Net::new(&[Part::Primary, Part::Mirror], |_, c| {
        c.start_empty = true;
        c.limits = Limits::new(4, 1 << 20);
    });
    net.run(1);
    let items: Vec<ItemRef> = (0..40).map(|_| net.put(0, 10)).collect();
    net.reopen(1, Part::Mirror, None, |c| c.limits = Limits::new(4, 1 << 20));
    net.queue.clear();
    let past = items[20].id;
    let tries = std::rc::Rc::new(std::cell::Cell::new(0));
    let t = std::rc::Rc::clone(&tries);
    net.carries = Box::new(move |_, _, r| match r {
        Request::Compare { ask, .. } if ask.from >= past && t.get() < 12 => {
            t.set(t.get() + 1);
            false
        }
        Request::Values { .. } => false, // the list is as stuck
        _ => true,
    });
    net.look(1);
    let mut stuck = None;
    while tries.get() < 11 {
        let Some((from, to, call, request, wait_ms)) = net.queue.pop_front() else {
            net.now += LOOK;
            net.look(1);
            continue;
        };
        let reply = if (net.carries)(from, to, &request) {
            let who = net.nodes[from].id.clone();
            net.step(to, Input::Request { token: call, from: who, request }).pop()
        } else {
            net.now += wait_ms;
            None
        };
        net.step(from, Input::Reply { call, reply });
        stuck = net.status(1).stuck_at.or(stuck);
    }
    assert!(stuck.is_some_and(|id| id >= past), "{stuck:?}");
    let waits: Vec<u64> = net.sent.iter().filter(|s| (s.0, s.2) == (1, "compare")).map(|s| s.4).collect();
    assert_eq!((waits.iter().max(), waits.iter().min()), (Some(&LONGEST_WAIT_MS), Some(&5_000)));
    let before = net.sent.len();
    net.run(2);
    assert_eq!(net.status(1).stuck_at, None);
    assert!(net.nodes[1].ledger.live_len() == 40 && net.sent[before..].iter().filter(|s| s.2 == "compare").count() < 30, "not from the beginning");
}

/// #1183: a primary that takes in two items for each one that a page brings.
#[test]
fn a_mirror_of_a_primary_that_keeps_growing_ends_its_pass_and_has_every_item() {
    let mut net = Net::new(&[Part::Primary, Part::Mirror], |_, c| {
        c.start_empty = true;
        c.limits = Limits::new(4, 1 << 20);
    });
    net.run(1);
    net.nodes[1].gone = true;
    for _ in 0..80 {
        net.put(0, 1);
    }
    net.run(20);
    net.nodes[1].gone = false;
    net.reopen(1, Part::Mirror, None, |c| c.limits = Limits::new(4, 1 << 20));
    net.look(1);
    let mut asked = 0;
    while let Some((from, to, call, request, _)) = net.queue.pop_front() {
        if matches!(request, Request::Compare { .. }) {
            asked += 1;
            assert!(asked < 40, "the pass does not end");
            for _ in 0..8 {
        net.put(0, 1);
    }
        }
        let who = net.nodes[from].id.clone();
        let reply = net.step(to, Input::Request { token: call, from: who, request }).pop();
        net.step(from, Input::Reply { call, reply });
    }
    assert!(net.equal() && asked >= 20, "{asked}");
}

/// More changes than a list holds: it is given up, and the mirror makes a pass. After it the mirror rests as long as the pass
/// took, and the operator sees at the primary who is behind, and is warned once.
#[test]
fn a_mirror_that_cannot_keep_up_makes_passes_for_half_of_the_time_at_most() {
    for page_ms in [100, 7 * LOOK] {
        let mut net = Net::new(&[Part::Primary, Part::Mirror], |_, c| c.start_empty = true);
        net.run(3);
        net.nodes[0].warned.clear();
        net.page_ms = page_ms;
        let (term, begun) = (net.nodes[0].ids.term(), net.now);
        let mut next = net.nodes[0].ids.issue().unwrap().counter();
        let mut in_passes = 0;
        let looks = 60;
        for _ in 0..looks {
            // the primary's work of one look, which no link carries
            net.carries = Box::new(|_, _, r| !matches!(r, Request::Values { .. }));
            let ids: Vec<ItemId> = (0..=LIST_IDS as u32).map(|k| ItemId::new(term, next + k).unwrap()).collect();
            let _ = net.nodes[0].ledger.apply(Change::Done(Run::new(ids[0], ids.len() as u32, 0).unwrap()));
            next += ids.len() as u32;
            net.nodes[0].ids.step_over(ids[ids.len() - 1]);
            net.step(0, Input::Changed(ids));
            net.sent.clear();
            net.run(1);
            in_passes += net.sent.iter().filter(|s| s.2 == "compare").count() as u64 * page_ms;
        }
        let all = net.now - begun;
        assert!(in_passes > 0 && in_passes * 2 <= all + 2 * page_ms, "{in_passes} of {all} ms in passes");
        if page_ms > LOOK {
            assert!(in_passes * 4 > all, "{in_passes} of {all} ms: it rests for longer than a pass takes");
        }
        let node = net.nodes[1].id.clone();
        assert_eq!(net.nodes[0].warned, [Warning::Behind { node: node.clone() }]);
        let s = net.status(0);
        assert_eq!((s.behind[0].node.clone(), s.behind[0].lists_dropped, s.counters.lists_dropped), (node, looks, looks));
        assert_eq!(s.waiting_for, [], "it has compared: what it held is here");
        // left alone, it comes into step
        net.carries = Box::new(|_, _, _| true);
        let mut looks = 0;
        while !net.equal() {
            net.run(1);
            looks += 1;
            assert!(looks < 40, "{:?}", net.status(1));
        }
    }
}

/// One list too long, and the link is well again: the mirror sees the new number at its next compare and makes a pass. It does
/// not wait until four digests differ.
#[test]
fn a_list_that_was_given_up_leads_to_a_pass_soon() {
    let mut net = Net::new(&[Part::Primary, Part::Mirror], |_, c| c.start_empty = true);
    net.run(3);
    let term = net.nodes[0].ids.term();
    let ids: Vec<ItemId> = (0..=LIST_IDS as u32).map(|k| ItemId::new(term, k).unwrap()).collect();
    let _ = net.nodes[0].ledger.apply(Change::Done(Run::new(ids[0], ids.len() as u32, 0).unwrap()));
    net.nodes[0].ids.step_over(ids[ids.len() - 1]);
    net.step(0, Input::Changed(ids));
    net.drain();
    assert!(!net.equal());
    net.run(COMPARE_LOOKS as usize + 2);
    assert!(net.equal());
}

/// An item changes while the message about it is on its way: the answer is to the old state, and the new one goes too.
#[test]
fn a_change_during_a_message_is_sent_as_well() {
    let mut net = Net::new(&[Part::Primary, Part::Mirror], |_, c| c.start_empty = true);
    net.run(3);
    let at = net.put(0, 1);
    assert_eq!(net.queue.len(), 1);
    net.finish(0, at);
    assert_eq!(net.queue.len(), 1, "one message at a time");
    net.drain();
    assert!(net.equal() && net.nodes[1].ledger.live_len() == 0);
}

/// What one mirror brings to the primary, the primary sends to the other mirrors, and not back to the one it is from.
#[test]
fn what_a_pass_brings_goes_to_the_others_and_not_back() {
    let mut net = Net::new(&[Part::Primary, Part::Mirror, Part::Mirror], |_, c| c.start_empty = true);
    net.run(3);
    net.nodes[1].gone = true;
    net.put(1, 1); // it was a primary for a while, say
    net.reopen(1, Part::Mirror, None, |_| {});
    net.sent.clear();
    net.look(1);
    net.drain();
    assert!(net.equal());
    let values = |to: usize| net.sent.iter().filter(|s| (s.0, s.1, s.2) == (0, to, "values")).count();
    assert_eq!((values(1), values(2)), (0, 1));
}

/// A write is refused in the middle of a pass by a log that is well again at once. What the mirror did not take in it does not
/// claim to know, and it takes it in soon.
#[test]
fn a_mirror_that_could_not_write_a_page_does_not_say_that_it_holds_all() {
    let mut net = Net::new(&[Part::Primary, Part::Mirror], |_, c| c.start_empty = true);
    net.run(1);
    net.put(0, 1);
    net.drain();
    net.nodes[1].ledger = Ledger::new();
    net.reopen(1, Part::Mirror, None, |_| {});
    net.refuse.insert(1, 1);
    net.look(1);
    net.drain();
    let term = net.nodes[0].ids.term();
    let claim = net.here(1, |m, h| m.claim(h));
    assert_eq!((claim.ended, claim.knows.iter().any(|k| k.term == Some(term)), net.equal()), (Some(term), false, false));
    net.run(COMPARE_LOOKS as usize + 1);
    let claim = net.here(1, |m, h| m.claim(h));
    assert!(net.equal() && claim.knows.iter().any(|k| k.term == Some(term)));
}

/// A primary whose log refuses cannot take in a completion, and answers all the same what the mirror needs to take over.
#[test]
fn a_primary_whose_log_refuses_can_still_be_read() {
    let mut net = Net::new(&[Part::Primary, Part::Mirror], |_, c| c.start_empty = true);
    net.run(1);
    net.nodes[1].gone = true;
    net.put(0, 1);
    let done = net.put(1, 1);
    net.finish(1, done);
    net.nodes[0].log_accepts = false;
    net.reopen(1, Part::Mirror, None, |_| {});
    net.look(1);
    net.drain();
    let claim = net.here(1, |m, h| m.claim(h));
    assert_eq!((net.nodes[1].ledger.live_len(), claim.ended, claim.knows.len()), (1, None, 1));
    net.run(REFUSED_LOOKS as usize + 3);
    assert_eq!(net.stands(), [Mirrors, Serving]);
}

/// The list and its digests have failed silently: four differences in a row, and a pass.
#[test]
fn a_mirror_that_differs_makes_a_pass_after_four_differences() {
    let mut net = Net::new(&[Part::Primary, Part::Mirror], |_, c| c.start_empty = true);
    net.run(3);
    let at = ItemRef { id: net.nodes[0].ids.issue().unwrap(), hop: 0 };
    let _ = net.nodes[0].ledger.apply(Change::Live { at, body: Blob(1) }); // and nobody is told
    net.sent.clear();
    let mut looks = 0;
    while !net.equal() {
        net.run(1);
        looks += 1;
        assert!(looks < 30);
    }
    assert!((10..=12).contains(&looks), "four compares, three looks apart: {looks}");
}

// ── leases, and what is refused ──

/// An item that was handed out by the store that gives way is known to be leased by the one that goes on, once.
#[test]
fn leases_go_with_the_copy_and_are_told_once_to_each_life() {
    let mut net = Net::new(&[Part::Auto, Part::Auto], |_, c| c.start_empty = true);
    for i in 0..2 {
        net.nodes[1 - i].gone = true;
        net.run(6);
        net.nodes[1 - i].gone = false;
    }
    net.put(0, 1);
    let (leased, free) = (net.put(1, 1), net.put(1, 1));
    net.nodes[1].leases.0.insert(leased, 5_000);
    net.run(4);
    assert_eq!(net.stands(), [Serving, Mirrors]);
    assert_eq!((net.nodes[0].leases.0.get(&leased), net.nodes[0].leases.0.get(&free)), (Some(&5_000), None));
    // the primary's worker gave it back: another pass must not lease it again
    net.nodes[0].leases.0.clear();
    let at = ItemRef { id: net.nodes[0].ids.issue().unwrap(), hop: 0 };
    let _ = net.nodes[0].ledger.apply(Change::Live { at, body: Blob(1) });
    net.run(COMPARE_LOOKS as usize * DIFFERENCES as usize + 1);
    assert!(net.equal() && net.nodes[0].leases.0.is_empty());
}

#[test]
fn a_message_for_another_life_role_or_sender_does_nothing() {
    let mut net = Net::new(&[Part::Primary, Part::Mirror, Part::Mirror], |_, c| c.start_empty = true);
    net.run(3);
    let (primary, mirror, other) = (net.nodes[0].id.clone(), net.nodes[1].id.clone(), net.nodes[2].id.clone());
    let (p, m) = (net.nodes[0].ids.term(), net.nodes[1].ids.term());
    let lost = Term::for_test(WALL - 5, None, 5);
    let at = ItemRef { id: ItemId::new(lost, 0).unwrap(), hop: 0 };
    let mut say = |to: usize, from: &NodeId, request: Request<Blob>| match net.step(to, Input::Request { token: 1, from: from.clone(), request }).pop() {
        Some(Reply::No(why)) => Some(why),
        Some(_) => None,
        None => panic!("no answer"),
    };
    let values = |to: Term, of: Term| Request::Values { to, of, changes: vec![Change::Live { at, body: Blob(1) }], leases: vec![] };
    let ask = |of: Term| Request::Compare { ask: crate::item_ledger::Ask::new(of, ItemId::FIRST, None, Limits::default()), leases: vec![] };
    assert_eq!(say(1, &primary, values(lost, p)), Some(Refusal::OtherLife), "for the mirror's last life");
    assert_eq!(say(1, &primary, values(m, lost)), Some(Refusal::NotYet), "from the primary's last life");
    assert_eq!(say(1, &other, values(m, p)), Some(Refusal::NotMine(Mirrors)));
    assert_eq!(say(1, &other, ask(m)), Some(Refusal::NotMine(Mirrors)));
    assert_eq!(say(0, &mirror, ask(lost)), Some(Refusal::OtherLife));
    assert_eq!(say(0, &mirror, values(p, m)), None);
    // a lease on the item at another hop than it has here is of no use
    let later = Request::Values { to: p, of: m, changes: vec![], leases: vec![(at.next().unwrap(), 5_000)] };
    assert_eq!(say(0, &mirror, later), None);
    assert!(net.nodes[0].leases.0.is_empty());
    net.nodes[0].log_accepts = false;
    let done = Request::Values { to: p, of: m, changes: vec![Change::Done(Run::one(at))], leases: vec![] };
    let refused = net.step(0, Input::Request { token: 2, from: mirror.clone(), request: done.clone() }).pop();
    assert!(matches!(refused, Some(Reply::No(Refusal::Log))), "no answer says that it was taken");
    // the same with the completions of a question
    let mut question = crate::item_ledger::Ask::new(p, ItemId::FIRST, None, Limits::default());
    question.done = vec![Run::one(at)];
    let refused = net.step(0, Input::Request { token: 3, from: mirror, request: Request::Compare { ask: question, leases: vec![] } }).pop();
    assert!(matches!(refused, Some(Reply::No(Refusal::Log))));
    assert_eq!(net.nodes[0].ledger.live_len(), 1);
}

#[test]
fn who_stands_first_is_decided_by_what_it_holds_then_the_operator_then_a_log_then_the_ring() {
    let n = names(2);
    let base = Claim { stand: Serving, accepts: true, logged: false, ..Claim::opening(false) };
    let claim = |empty: bool, configured: bool, logged: bool| Claim { empty, configured, logged, ..base.clone() };
    let first = |a: &Claim, b: &Claim| stands_before("ring", (&n[1], a), (&n[0], b));
    assert!(first(&claim(false, false, false), &claim(true, true, true)));
    assert!(first(&claim(false, true, false), &claim(false, false, true)));
    assert!(first(&claim(false, false, true), &claim(false, false, false)));
    // of two mirrors, the one that lost nothing, and then the one that has taken in a primary's store, whatever else they are
    let mirror = |whole: bool, knows: bool, configured: bool| Claim {
        stand: Mirrors,
        whole,
        knows: if knows { vec![Knows { node: n[0].clone(), term: None, before: true }] } else { vec![] },
        ..claim(false, configured, configured)
    };
    assert!(first(&mirror(true, false, false), &mirror(false, true, true)));
    assert!(first(&mirror(true, true, false), &mirror(true, false, true)));
    assert!(first(&Claim { accepts: true, ..mirror(false, false, false) }, &Claim { accepts: false, ..mirror(true, true, true) }));
    assert!(!first(&base, &base) && stands_before("ring", (&n[0], &base), (&n[1], &base)));
    assert!(!stands_before("ring", (&n[0], &base), (&n[0], &base)), "nobody stands before itself");
}

// ── what counts as seen ──

fn advert(node: &NodeId, stamp: u64, stand: Stand, term: Term) -> Advert {
    Advert { node: node.clone(), stamp, claim: Claim { stand, term: Some(term), accepts: true, ..Claim::opening(false) } }
}

fn seen(look: Look) -> (Vec<NodeId>, bool, bool) {
    (look.others.into_iter().map(|o| o.0).collect(), look.heard, look.sees_itself)
}

/// One peer's clock is 30 s ahead, and every hybrid clock with it: the stamps are of a time that has not come. They are
/// renewed, so they count. One that is not renewed lapses, however new its stamp says it is.
#[test]
fn an_advertisement_counts_while_it_is_renewed_whatever_its_clock_says() {
    let (n, term) = (names(3), Term::for_test(WALL, None, 1));
    let mut sight = Sight::new(n[0].clone(), LOOK);
    let ahead = WALL + 30_000;
    for look in 0..8 {
        let now = look * LOOK;
        let renewed = |i: usize| advert(&n[i], ahead + now + i as u64, Candidate, term);
        let dead = advert(&n[2], ahead * 2, Serving, term);
        let (others, heard, itself) = seen(sight.look(vec![renewed(0), renewed(1), dead], Some(term), false, 2 * LOOK, now));
        let expected: &[NodeId] = if look <= LAPSE_LOOKS { &n[1..3] } else { &n[1..2] };
        assert_eq!((others.as_slice(), heard, itself), (expected, look > 0, true), "look {look}");
    }
    // it comes back: a new stamp counts again
    let back = vec![advert(&n[0], 1, Candidate, term), advert(&n[2], 7, Stand::Opening, term)];
    assert_eq!(seen(sight.look(back, Some(term), false, 2 * LOOK, 9 * LOOK)).0, [n[2].clone()]);
}

/// What a node finds of itself from an earlier life is not itself, and nobody was heard by what was there from the start.
#[test]
fn a_node_does_not_take_its_last_life_for_itself() {
    let (n, last, now) = (names(2), Term::for_test(WALL, None, 1), Term::for_test(WALL + 5, None, 2));
    let mut sight = Sight::new(n[0].clone(), LOOK);
    let there = vec![advert(&n[0], 1, Serving, last), advert(&n[1], 1, Mirrors, last)];
    assert_eq!(seen(sight.look(there.clone(), Some(now), false, 2 * LOOK, 0)), (vec![n[1].clone()], false, false));
    assert_eq!(seen(sight.look(there, Some(now), false, 2 * LOOK, LOOK)), (vec![n[1].clone()], false, false));
    let written = vec![advert(&n[0], 2, Stand::Opening, now), advert(&n[1], 2, Mirrors, last)];
    assert_eq!(seen(sight.look(written, Some(now), false, 2 * LOOK, 2 * LOOK)), (vec![n[1].clone()], true, true));
}

/// Three nodes that see nothing, not even themselves: none takes the role, each says why and writes its advertisement again.
/// One that serves goes on. When they see again, one leads.
#[test]
fn a_node_that_cannot_see_itself_does_not_think_that_it_is_alone() {
    let mut net = Net::new(&[Part::Auto, Part::Auto, Part::Primary], |_, _| {});
    net.blind = (0..3).collect();
    net.run(30);
    assert!(!net.stands().contains(&Serving) && !net.stands().contains(&Filling), "{:?}", net.stands());
    for i in 0..3 {
        assert_eq!((&net.nodes[i].warned[..], net.status(i).blind, net.status(i).counters.blind), (&[Warning::Blind][..], true, 1), "once");
    }
    let n = &mut net.nodes[0];
    let here = Here { ledger: &n.ledger, ids: &n.ids, leases: &n.leases, log_accepts: true, incomplete: false, now_ms: net.now, wall_ms: WALL };
    let effects = n.machine.step(&here, Input::Look(Look { heard: true, settle_ms: 2 * LOOK, ..Look::default() }));
    assert!(effects.iter().any(|e| matches!(e, Effect::Advertise)));
    net.blind.clear();
    net.run(12);
    assert_eq!(net.stands().iter().filter(|s| **s == Serving).count(), 1);
    // now it goes blind again: who serves goes on, and a mirror does not take the role from it
    let was = net.stands();
    net.blind = (0..3).collect();
    net.run(30);
    assert_eq!(net.stands(), was);
}

/// A primary was killed and came back as a mirror, and the advertisement of its last life is still there. It is not renewed, so
/// the other mirror follows it for three looks more and no longer, and nothing is lost by asking it meanwhile.
#[test]
fn the_advertisement_of_a_life_that_is_over_lapses() {
    let mut net = Net::new(&[Part::Primary, Part::Mirror], |_, _| {});
    net.put(0, 10);
    net.run(3);
    let old = Advert { node: net.nodes[0].id.clone(), stamp: WALL * 2, claim: net.here(0, |m, h| m.claim(h)) };
    net.reopen(0, Part::Mirror, None, |_| {});
    let (me, term) = (net.nodes[1].id.clone(), net.nodes[1].ids.term());
    let mut sight = Sight::new(me.clone(), LOOK);
    let mut looks = 0;
    while net.stands()[1] != Serving {
        net.now += LOOK;
        looks += 1;
        let itself = Advert { node: me.clone(), stamp: looks, claim: net.here(1, |m, h| m.claim(h)) };
        let input = sight.look(vec![old.clone(), itself], Some(term), false, 2 * LOOK, net.now);
        net.step(1, Input::Look(input));
        net.drain();
        assert!(looks < 20, "{:?}", net.status(1));
    }
    assert_eq!(looks, 1 + LAPSE_LOOKS + u64::from(GONE_LOOKS));
    assert_eq!(net.nodes[1].ledger.live_len(), 1);
}
