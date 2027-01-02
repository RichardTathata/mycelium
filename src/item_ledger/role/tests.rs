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

/// Leases by their end, and the time.
#[derive(Default)]
struct Table(HashMap<ItemRef, u64>, u64);
impl Leases for Table {
    fn left_ms(&self, at: ItemRef) -> Option<u64> {
        self.0.get(&at).and_then(|end| end.checked_sub(self.1)).filter(|left| *left > 0)
    }
    fn running(&self) -> Vec<Lease> {
        self.0.keys().filter_map(|at| self.left_ms(*at).map(|left| (*at, left))).collect()
    }
}

const LOOK: u64 = 10_000;
// the times as looks of that length
const FILL_LOOKS: u64 = FILL_MS / LOOK;
const FILL_TOTAL_LOOKS: u64 = FILL_TOTAL_MS / LOOK;
const NEVER_SEEN_LOOKS: u32 = (NEVER_SEEN_MS / LOOK) as u32;
const COMPARE_LOOKS: u64 = COMPARE_MS / LOOK;
const REFUSED_LOOKS: u32 = (REFUSED_MS / LOOK) as u32;
const SILENT_LOOKS: u64 = SILENT_MS / LOOK;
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
    /// The wall clock went on by this much while the steady one stood still.
    slept: i64,
    /// One that is gone does not run at all. Else it is cut off, and if it serves it goes on looking, and sees nobody.
    asleep: bool,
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
        Net { nodes, now: 0, slept: 0, asleep: false, queue: VecDeque::new(), carries: Box::new(|_, _, _| true), sent: Vec::new(), says: HashMap::new(), blind: Default::default(), page_ms: 0, refuse: HashMap::new(), alone: false }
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
        f(&n.machine, &Here { ledger: &n.ledger, ids: &n.ids, leases: &n.leases, log_accepts: n.log_accepts, incomplete: n.incomplete, now_ms: self.now, wall_ms: (WALL + self.now).saturating_add_signed(self.slept) })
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

    fn put_many(&mut self, i: usize, times: std::ops::Range<usize>) {
        for _ in times {
            self.put(i, 1);
        }
    }

    /// A worker has it for `ms`.
    fn grant(&mut self, i: usize, at: ItemRef, ms: u64) {
        self.nodes[i].leases.0.insert(at, self.now + ms);
    }

    fn finish(&mut self, i: usize, at: ItemRef) {
        let _ = self.nodes[i].ledger.apply(Change::Done(Run::one(at)));
        self.step(i, Input::Changed(vec![at.id]));
    }

    fn step(&mut self, i: usize, input: Input<Blob>) -> Vec<Reply<Blob>> {
        let mut inputs = VecDeque::from([input]);
        let (mut answers, mut look) = (Vec::new(), false);
        while let Some(input) = inputs.pop_front() {
            let n = &mut self.nodes[i];
            n.leases.1 = self.now;
            let here = Here { ledger: &n.ledger, ids: &n.ids, leases: &n.leases, log_accepts: n.log_accepts, incomplete: n.incomplete, now_ms: self.now, wall_ms: (WALL + self.now).saturating_add_signed(self.slept) };
            for e in n.machine.step(&here, input) {
                match e {
                    Effect::Send { call, to, request, wait_ms } => {
                        let to = self.nodes.iter().position(|n| n.id == to).unwrap();
                        let (kind, entries) = match &request {
                            Request::State { .. } => ("state", 0),
                            Request::Compare { ask, .. } => ("compare", ask.limits.entries),
                            Request::Values { changes, .. } => ("values", changes.len()),
                            Request::Leaves { you, .. } => (if *you { "serve" } else { "leaves" }, 0),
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
                        let end = self.now + ms;
                        let lease = self.nodes[i].leases.0.entry(at).or_insert(end);
                        *lease = end.max(*lease);
                    }
                    Effect::Warn(w) => self.nodes[i].warned.push(w),
                    Effect::Look => look = true,
                }
                if self.nodes[i].machine.stand() == Stand::Opening {
                    unreachable!()
                }
            }
        }
        if look {
            self.look(i);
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
        if self.nodes[i].gone && !self.asleep && self.nodes[i].machine.stand() == Stand::Serving {
            self.step(i, Input::Look(Look { others: Vec::new(), heard: true, alone: false, settle_ms: 2 * LOOK, sees_itself: true, ahead_of: None }));
        }
        if !self.nodes[i].gone {
            let look = Look { others, heard: heard || self.alone, alone: self.alone, settle_ms: 2 * LOOK, sees_itself: !self.blind.contains(&i), ahead_of: None };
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
    net.carries = Box::new(|from, _, _| from == 0); // so it does not begin a pass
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
        let claim = Claim { stand, held: 7, empty: false, ..net.here(1, |m, h| m.claim(h)) };
        net.says.insert(1, claim);
        net.carries = Box::new(|from, _, _| from == 0);
        let (mut looks, start) = (0, net.now + LOOK);
        while net.stands()[0] != Serving {
            net.now += LOOK;
            net.look(0);
            net.drain();
            looks += 1;
            assert!(looks < 40);
        }
        let waited = net.now - start; // a message that is lost takes its time here
        assert!((FILL_LOOKS * LOOK..(FILL_LOOKS + 2) * LOOK).contains(&waited), "{waited} ms");
        let missing = vec![net.nodes[1].id.clone()];
        assert_eq!(net.nodes[0].warned, [Warning::FillLimit { missing: missing.clone() }]);
        let s = net.status(0);
        assert_eq!((s.stand, s.waiting_for, s.expected, s.counters.fill_limit_reached), (Serving, missing, 7, 1), "and it goes on saying so");
    }
}

/// A store whose log was damaged waits without a limit, until the operator names that very file.
#[test]
fn a_damaged_store_that_is_alone_serves_only_with_the_operators_word() {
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
            if net.stands()[1] != Mirrors {
                return look; // and waits for what the other may know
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
        net.look(0);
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

/// The other's log refuses for three looks, in the middle of the copy, and the copy goes on without what it should take. That
/// log is well when this one would ask again, and does not hold what it was sent: the copy begins anew.
#[test]
fn a_copy_that_was_refused_in_part_is_no_copy() {
    let mut net = two_that_serve();
    let mut refused = 0;
    for _ in 0..6 {
        net.now += LOOK;
        net.look(1);
        while let Some((from, to, call, request, _)) = net.queue.pop_front() {
            net.nodes[0].log_accepts = refused >= 3 || !(from == 1 && matches!(&request, Request::Values { .. }));
            refused += usize::from(!net.nodes[0].log_accepts);
            let who = net.nodes[from].id.clone();
            let reply = net.step(to, Input::Request { token: call, from: who, request }).pop();
            net.step(from, Input::Reply { call, reply });
            assert!(net.stands()[1] == Serving || net.nodes[0].ledger.live_len() == 2, "it gave up what the other does not have");
        }
        net.nodes[0].log_accepts = true;
    }
    assert_eq!(refused, 3);
    net.run(2);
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

/// B1 of the second review: a power cut, and one log is damaged. The other node has lost nothing: it takes the role, whatever the
/// operator set, and the damaged one follows it, brings what it has left, and is whole again. Seen failing first: the whole one
/// followed the damaged one for ever, and nobody served.
#[test]
fn beside_a_damaged_store_one_that_lost_nothing_takes_the_role() {
    let file = "damaged-0000000000000003";
    for (parts, both_restart) in [([Part::Primary, Part::Mirror], true), ([Part::Primary, Part::Mirror], false), ([Part::Auto, Part::Auto], true), ([Part::Mirror, Part::Primary], true)] {
        let mut net = Net::new(&parts, |_, _| {});
        net.run(3 + 2 * NEVER_SEEN_LOOKS as usize);
        let (d, w) = if net.stands()[0] == Serving { (0, 1) } else { (1, 0) };
        let shared = net.put(d, 1);
        net.run(1);
        // the mirror is behind: it does not hear of these
        net.nodes[w].gone = true;
        let (done, late, lost) = (shared, net.put(d, 1), net.put(d, 1));
        net.finish(d, done);
        net.nodes[w].gone = false;
        net.queue.clear();
        let mut left = Ledger::new();
        for c in [Change::Live { at: late, body: Blob(1) }, Change::Done(Run::one(done))] {
            let _ = left.apply(c);
        }
        net.nodes[d].ledger = left;
        net.reopen(d, parts[d], Some(file), |_| {});
        if both_restart {
            net.reopen(w, parts[w], None, |_| {});
        }
        let mut offered = false;
        for _ in 0..12 {
            net.run(1);
            offered |= net.stands()[w] == Serving && net.nodes[w].ledger.value(done.id).unwrap().standing != crate::item_ledger::Standing::Done;
        }
        let name = format!("{parts:?}, both restart: {both_restart}");
        assert_eq!((net.stands()[w], net.stands()[d]), (Serving, Mirrors), "{name}");
        assert!(net.equal() && net.nodes[w].ledger.live_len() == 1 && net.nodes[w].ledger.value(lost.id).is_none(), "{name}: what was left came over");
        let s = net.status(d);
        assert_eq!((s.incomplete, net.nodes[d].incomplete, s.needs_a_whole_store), (None, false, false), "{name}");
        if both_restart {
            // it cannot know what it lacks: it takes in first what the other has left, and says what may be gone
            assert!(!offered, "{name}: it offered an item that was done");
            let at = net.nodes[d].id.clone();
            assert_eq!(net.status(w).lost_at, std::slice::from_ref(&at), "{name}");
            assert!(net.nodes[w].warned.contains(&Warning::Lost { at }), "{name}");
            assert_eq!(net.status(w).counters.fill_limit_reached, 0, "{name}");
        }
    }
}

/// The damaged one is gone again before it has brought what it has left. The whole one waits for it to the limit, and names it when it
/// serves: once it is out of sight nothing else would say that items may be missing.
#[test]
fn a_damaged_store_that_is_gone_before_it_gave_what_it_had_is_waited_for_and_named() {
    let mut net = Net::new(&[Part::Primary, Part::Mirror], |_, _| {});
    net.run(5);
    net.put(0, 2);
    net.run(2);
    net.queue.clear();
    net.reopen(0, Part::Primary, Some("damaged-0000000000000003"), |_| {});
    net.reopen(1, Part::Mirror, None, |_| {});
    net.carries = Box::new(|_, _, _| false); // it is seen, and nothing it says comes
    for _ in 0..40 {
        if net.stands()[1] == Filling {
            break;
        }
        net.run(1);
    }
    assert_eq!(net.stands(), [Filling, Filling]);
    net.nodes[0].gone = true;
    net.run(4);
    assert_eq!(net.stands()[1], Filling);
    let at = net.nodes[0].id.clone();
    assert_eq!(net.status(1).waiting_for, std::slice::from_ref(&at));
    net.run(40);
    assert_eq!(net.stands()[1], Serving);
    assert!(net.nodes[1].warned.contains(&Warning::FillLimit { missing: vec![at] }), "{:?}", net.nodes[1].warned);
}

/// The mirror had everything to the last that it heard, and has not restarted.
#[test]
fn a_mirror_that_knew_the_damaged_store_whole_serves_at_once_and_misses_nothing() {
    let mut net = Net::new(&[Part::Primary, Part::Mirror], |_, _| {});
    net.put(0, 1);
    let lost = net.put(0, 1);
    net.run(3);
    net.nodes[0].ledger = Ledger::new();
    net.reopen(0, Part::Primary, Some("damaged-0000000000000003"), |_| {});
    let mut looks = 0;
    while net.stands()[1] != Serving {
        net.run(1);
        looks += 1;
        assert!(looks <= GONE_LOOKS, "{:?}", net.stands());
    }
    net.run(3);
    assert!(net.equal() && net.nodes[0].ledger.value(lost.id).is_some());
    assert_eq!((net.status(1).counters.fill_limit_reached, net.status(0).incomplete), (0, None));
}

/// An empty node does not serve beside a damaged one, and does not take what is left there for a whole store: the loss would be
/// hidden. Two damaged ones wait as well. The operator accepts one of them, and it is whole for the others.
#[test]
fn an_empty_node_or_another_damaged_one_does_not_hide_a_loss() {
    let file = "damaged-0000000000000003";
    for other_damaged in [false, true] {
        let mut net = Net::new(&[Part::Auto, Part::Auto], |_, _| {});
        for (i, damaged) in [(0, other_damaged), (1, true)] {
            if damaged {
                let at = ItemRef { id: net.nodes[i].ids.issue().unwrap(), hop: 0 };
                let _ = net.nodes[i].ledger.apply(Change::Live { at, body: Blob(1) });
            }
            net.reopen(i, Part::Auto, damaged.then_some(file), |_| {});
        }
        net.run(40);
        assert!(!net.stands().contains(&Serving), "{:?}", net.stands());
        let fills = net.stands().iter().position(|s| *s == Filling).unwrap();
        assert!(net.status(fills).needs_a_whole_store);
        assert_eq!(net.nodes[0].ledger.live_len(), usize::from(other_damaged), "nothing went over");
        net.reopen(1, Part::Auto, Some(file), |c| c.accept_incomplete = Some(file.into()));
        net.run(20);
        assert_eq!(net.stands().iter().filter(|s| **s == Serving).count(), 1, "{:?}", net.stands());
        assert!(net.equal() && net.nodes[1].ledger.live_len() == 1 + usize::from(other_damaged));
        assert_eq!(net.status(0).incomplete, None);
    }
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
            net.grant(1, at, 90_000); // the item is on its way without it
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
        Request::State { .. } | Request::Leaves { .. } => true,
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
    assert_eq!((claim.ended, claim.knows.iter().any(|k| k.term == Some(term)), net.equal()), (None, false, false));
    // one refusal costs a look, and not the pass
    net.sent.clear();
    net.run(1);
    let claim = net.here(1, |m, h| m.claim(h));
    assert!(net.equal() && claim.ended == Some(term) && claim.knows.iter().any(|k| k.term == Some(term)));
    assert_eq!(net.sent.iter().filter(|s| (s.0, s.2) == (1, "state")).count(), 1, "it went on from there: no new pass was begun");
}

/// The same for three looks: the pass goes on without that page, and the mirror does not claim to know what it could not write.
#[test]
fn a_mirror_whose_log_refuses_for_long_does_not_say_that_it_holds_all() {
    let mut net = Net::new(&[Part::Primary, Part::Mirror], |_, c| c.start_empty = true);
    net.run(3); // it knew an earlier life of the primary whole
    net.reopen(0, Part::Primary, None, |c| c.start_empty = true);
    net.nodes[1].gone = true;
    net.run(1);
    net.put(0, 1);
    net.queue.clear();
    net.nodes[1].gone = false;
    net.refuse.insert(1, 3);
    for _ in 0..3 {
        net.look(1);
        net.drain();
    }
    let term = net.nodes[0].ids.term();
    let claim = net.here(1, |m, h| m.claim(h));
    assert_eq!((claim.ended, claim.knows.iter().any(|k| k.term == Some(term)), net.equal()), (Some(term), false, false), "it has given all it had");
    assert!(claim.knows.iter().any(|k| k.before), "and what it knew before it still knows");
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
    // it might be well again at the next look; after three the pass goes on without what that log should take
    for knows in [0, 0, 1] {
        net.look(1);
        net.drain();
        let claim = net.here(1, |m, h| m.claim(h));
        assert_eq!((claim.ended, claim.knows.len()), (None, knows));
    }
    assert_eq!(net.nodes[1].ledger.live_len(), 1);
    net.run(REFUSED_LOOKS as usize + 3);
    assert_eq!(net.stands(), [Mirrors, Serving]);
}

/// The same with an item that the mirror has and the primary lacks: the question is answered each time, and what is sent is
/// refused each time.
#[test]
fn a_primary_that_refuses_items_for_long_is_read_to_the_end() {
    let mut net = Net::new(&[Part::Primary, Part::Mirror], |_, c| c.start_empty = true);
    net.run(1);
    net.nodes[1].gone = true;
    net.put(0, 1);
    let at = ItemRef { id: ItemId::new(Term::for_test(5, None, 5), 0).unwrap(), hop: 0 };
    let _ = net.nodes[1].ledger.apply(Change::Live { at, body: Blob(1) });
    net.nodes[0].log_accepts = false;
    net.reopen(1, Part::Mirror, None, |_| {});
    net.run(REFUSED_LOOKS as usize + 3);
    assert_eq!((net.stands(), net.nodes[1].ledger.live_len()), (vec![Mirrors, Serving], 2));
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
    net.grant(1, leased, 500_000);
    let end = net.nodes[1].leases.0[&leased];
    net.run(4);
    assert_eq!(net.stands(), [Serving, Mirrors]);
    assert_eq!((net.nodes[0].leases.0.get(&leased), net.nodes[0].leases.0.get(&free)), (Some(&end), None));
    // the primary's worker gave it back: another pass must not lease it again
    net.nodes[0].leases.0.clear();
    let at = ItemRef { id: net.nodes[0].ids.issue().unwrap(), hop: 0 };
    let _ = net.nodes[0].ledger.apply(Change::Live { at, body: Blob(1) });
    net.run(COMPARE_LOOKS as usize * DIFFERENCES as usize + 1);
    assert!(net.equal() && net.nodes[0].leases.0.is_empty());
}

/// An item that was given back and handed out again has another lease, and the store that takes over is told of that one too.
#[test]
fn a_lease_that_is_granted_anew_is_told_again() {
    let mut net = two_that_serve();
    let at = net.put(1, 1);
    net.grant(1, at, 20_000);
    let mut anew = 0;
    net.look(1);
    while let Some((from, to, call, request, _)) = net.queue.pop_front() {
        let who = net.nodes[from].id.clone();
        let reply = net.step(to, Input::Request { token: call, from: who, request }).pop();
        net.step(from, Input::Reply { call, reply });
        if anew == 0 && net.nodes[0].leases.0.contains_key(&at) {
            net.grant(1, at, 90_000); // given back meanwhile, and out again
            anew = net.now + 90_000;
        }
    }
    net.run(3);
    assert_eq!(net.stands(), [Serving, Mirrors]);
    assert!(anew > 0 && net.nodes[0].leases.0.get(&at) == Some(&anew));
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

/// A store is ahead from three quarters of one drift bound on, until it is less than half of it ahead; of one that could serve and that it saw write
/// again, by the stamps of both. The other is not ahead of it, and without a bound nobody is.
#[test]
fn a_store_is_ahead_of_one_that_lives_and_could_serve() {
    const DRIFT: u64 = 400_000;
    let (n, term) = (names(2), Term::for_test(WALL, None, 1));
    let at = |ms: u64| mycelium_core::hlc::pack(WALL + ms, 0);
    for drift_ms in [DRIFT, 0] {
        let mut sight = Sight::new(n[0].clone(), LOOK).drift(drift_ms);
        let mut look = |by: u64, other: u64, claim: &dyn Fn(Claim) -> Claim, round: u64| {
            let (mine, theirs) = (advert(&n[0], at(other + by), Serving, term), advert(&n[1], at(other), Mirrors, term));
            let theirs = Advert { claim: claim(Claim { whole: true, ..theirs.claim }), ..theirs };
            sight.look(vec![mine, theirs], Some(term), false, 2 * LOOK, round * LOOK).ahead_of.map(|a| a.1)
        };
        let plain = |c: Claim| c;
        let on = |ms: u64| (drift_ms > 0).then_some(ms);
        assert_eq!(look(390_000, 1, &plain, 0), None, "seen once, it may be dead");
        assert_eq!(look(300_000, 2, &plain, 1), None);
        assert_eq!(look(300_001, 3, &plain, 2), on(300_001));
        assert_eq!(look(200_001, 4, &plain, 3), on(200_001), "it does not come and go");
        assert_eq!(look(200_000, 5, &plain, 4), None);
        assert_eq!(look(290_000, 6, &plain, 5), None);
        assert_eq!(look(390_000, 7, &|c| Claim { accepts: false, ..c }, 6), None, "that one can take in no work");
        assert_eq!(look(390_000, 8, &|c| Claim { whole: false, ..c }, 7), None, "nor can one that is damaged");
        assert_eq!(look(390_000, 9, &plain, 8), on(390_000));
    }
    let mut behind = Sight::new(n[1].clone(), LOOK).drift(DRIFT);
    for round in 0..3 {
        let all = vec![advert(&n[0], at(900_000 + round), Serving, term), advert(&n[1], at(round), Mirrors, term)];
        assert!(behind.look(all, Some(term), false, 2 * LOOK, round * LOOK).ahead_of.is_none());
    }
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

// ── the second review ──

fn claim(net: &Net, i: usize) -> Claim {
    net.here(i, |m, h| m.claim(h))
}

/// "Ended" is true, or it is not said.
fn ended_is_true(net: &Net, mirror: usize, primary: usize) -> bool {
    let (m, p) = (&net.nodes[mirror], &net.nodes[primary]);
    claim(net, mirror).ended != Some(p.ids.term()) || m.ledger.live().all(|(t, _)| p.ledger.value(t.at.id) >= m.ledger.value(t.at.id))
}

/// B2: a caller's write lands at a mirror during its pass (its doors were open when the write began). The pass does not bring
/// it, so the mirror does not say "ended", and makes another at once.
#[test]
fn a_write_that_lands_during_a_pass_takes_its_end_back() {
    let mut net = Net::new(&[Part::Primary, Part::Mirror], |_, c| {
        c.start_empty = true;
        c.limits = Limits::new(1, 1024);
    });
    net.run(1);
    net.put_many(0, 0..4);
    net.reopen(1, Part::Mirror, None, |c| c.limits = Limits::new(1, 1024));
    net.look(1);
    let (mut asked, mut late) = (0, None);
    while let Some((from, to, call, request, _)) = net.queue.pop_front() {
        asked += usize::from(matches!(request, Request::Compare { .. }));
        let who = net.nodes[from].id.clone();
        let reply = net.step(to, Input::Request { token: call, from: who, request }).pop();
        net.step(from, Input::Reply { call, reply });
        if asked == 3 && late.is_none() {
            // an id that sorts before the place where the pass is
            let id = ItemId::new(Term::for_test(5, None, 5), 0).unwrap();
            let _ = net.nodes[1].ledger.apply(Change::Live { at: ItemRef { id, hop: 0 }, body: Blob(1) });
            net.step(1, Input::Changed(vec![id]));
            late = Some(id);
        }
        assert!(ended_is_true(&net, 1, 0));
    }
    assert!(net.nodes[0].ledger.value(late.unwrap()).is_some() && net.equal(), "all of it before the next look");
    assert_eq!(claim(&net, 1).ended, Some(net.nodes[0].ids.term()));
}

/// B2: what the former primary sent is written after the mirror has turned to another. The new one lacks it.
#[test]
fn a_write_of_the_former_primary_that_lands_late_takes_the_end_back() {
    let mut net = Net::new(&[Part::Mirror, Part::Mirror, Part::Mirror], |_, _| {});
    let node = |net: &Net, i: usize| net.nodes[i].id.clone();
    let (first, second) = (node(&net, 1), node(&net, 2));
    let (t1, t2, me) = (net.nodes[1].ids.term(), net.nodes[2].ids.term(), net.nodes[0].ids.term());
    let serving = |term: Term| Claim { stand: Serving, term: Some(term), whole: true, accepts: true, ..Claim::opening(false) };
    // one step of node 0 alone; what it asks is answered by hand
    let step = |net: &mut Net, input: Input<Blob>| {
        let n = &mut net.nodes[0];
        let here = Here { ledger: &n.ledger, ids: &n.ids, leases: &n.leases, log_accepts: true, incomplete: false, now_ms: net.now, wall_ms: WALL };
        n.machine.step(&here, input)
    };
    let look = |of: &NodeId, term: Term| Input::Look(Look { others: vec![(of.clone(), serving(term), 1)], heard: true, alone: false, settle_ms: 1, sees_itself: true, ahead_of: None });
    let call = |out: &[Effect<Blob>]| out.iter().rev().find_map(|e| if let Effect::Send { call, .. } = e { Some(*call) } else { None }).expect("it asks");
    let state = |term: Term| Some(Reply::State { claim: serving(term), list: Some(1) });
    // it follows one that holds nothing, and has compared
    let follow = |net: &mut Net, of: &NodeId, term: Term| {
        let out = step(net, look(of, term));
        let out = step(net, Input::Reply { call: call(&out), reply: state(term) });
        let Some(Effect::Send { request: Request::Compare { ask, .. }, .. }) = out.last() else { panic!("a pass: {out:?}") };
        let answer = crate::item_ledger::Answer::new(term, ask.from, ask.to);
        let out = step(net, Input::Reply { call: call(&out), reply: Some(Reply::Compare(answer)) });
        step(net, Input::Reply { call: call(&out), reply: state(term) });
        assert_eq!(claim(net, 0).ended, Some(term));
    };
    follow(&mut net, &first, t1);
    // a change of the first is on its way to the disk as the first goes and the second serves
    let at = ItemRef { id: ItemId::new(t1, 0).unwrap(), hop: 0 };
    let change = Change::Live { at, body: Blob(1) };
    let out = step(&mut net, Input::Request { token: 9, from: first.clone(), request: Request::Values { to: me, of: t1, changes: vec![change.clone()], leases: vec![] } });
    let Some(Effect::Write { write, .. }) = out.into_iter().find(|e| matches!(e, Effect::Write { .. })) else { panic!("it writes") };
    follow(&mut net, &second, t2);
    // now it lands
    let _ = net.nodes[0].ledger.apply(change);
    step(&mut net, Input::Written { write, ok: true });
    assert_eq!(claim(&net, 0).ended, None, "the second lacks it");
    let out = step(&mut net, look(&second, t2));
    let out = step(&mut net, Input::Reply { call: call(&out), reply: state(t2) });
    assert!(out.iter().any(|e| matches!(e, Effect::Send { request: Request::Compare { .. }, .. })), "a pass at once");
}

/// B3: a primary steps down for its log. What is out with a worker there is not given to another by the one that takes over,
/// whichever of the mirrors that is.
#[test]
fn a_primary_that_steps_down_for_its_log_hands_its_leases_on() {
    for heir_dies in [false, true] {
        let mut net = Net::new(&[Part::Primary, Part::Mirror, Part::Mirror], |_, c| c.start_empty = true);
        net.run(1);
        let (out, free) = (net.put(0, 1), net.put(0, 1));
        net.run(3);
        net.grant(0, out, 900_000);
        net.nodes[0].log_accepts = false;
        let mut looks = 0;
        while net.stands()[0] == Serving {
            net.run(1);
            looks += 1;
            assert!(looks < 6);
        }
        let Some(Warning::SteppedDown { for_node }) = net.nodes[0].warned.last().cloned() else { panic!("{:?}", net.nodes[0].warned) };
        let heir = net.nodes.iter().position(|n| n.id == for_node).unwrap();
        net.nodes[heir].gone = heir_dies;
        // as it begins to serve, and not when the pass of the one that stepped down has brought them
        let took = 'takes: loop {
            net.now += LOOK;
            for i in 0..3 {
                net.look(i);
                if let Some(took) = (0..3).find(|i| net.stands()[*i] == Serving && !net.nodes[*i].gone) {
                    break 'takes took;
                }
                net.drain();
            }
        };
        assert_eq!(took == heir, !heir_dies);
        let leases = &net.nodes[took].leases.0;
        assert!(leases.contains_key(&out) && !leases.contains_key(&free), "{leases:?}");
    }
}

/// The heir dies, and the mirror that takes over instead was behind: it did not hold the item that is out with a worker. The item
/// comes with its lease, however many there are and however little a message takes.
#[test]
fn a_lease_brings_its_item_to_a_mirror_that_was_behind() {
    let mut net = Net::new(&[Part::Primary, Part::Mirror, Part::Mirror], |_, c| {
        c.start_empty = true;
        c.limits = Limits::new(2, 1024);
    });
    net.run(4);
    // nothing that changes gets to the last one
    net.carries = Box::new(|_, to, r| to != 2 || matches!(r, Request::State { .. }));
    let out: Vec<ItemRef> = (0..5).map(|_| net.put(0, 1)).collect();
    let free = net.put(0, 1);
    net.run(3);
    out.iter().for_each(|at| net.grant(0, *at, 900_000));
    assert_eq!((net.nodes[1].ledger.live_len(), net.nodes[2].ledger.live_len()), (6, 0));
    net.nodes[0].log_accepts = false;
    net.carries = Box::new(|_, _, r| !matches!(r, Request::Values { leases, .. } if leases.is_empty()));
    net.sent.clear();
    while net.stands()[0] == Serving {
        net.run(1);
    }
    let messages: Vec<usize> = net.sent.iter().filter(|s| (s.0, s.1, s.2) == (0, 2, "values")).map(|s| s.3).collect();
    assert!(messages.iter().all(|n| *n <= 2) && messages.iter().sum::<usize>() >= 5, "five items, two to a message: {messages:?}");
    assert!(out.iter().all(|at| net.nodes[2].ledger.body(*at).is_some() && net.nodes[2].leases.0.contains_key(at)), "{:?}", net.nodes[2].leases.0);
    assert!(!net.nodes[2].leases.0.contains_key(&free));
}

/// What goes to the mirrors beside the heir may get lost. Each message is sent until it is answered, three times at most.
#[test]
fn the_other_mirrors_are_told_until_they_answer() {
    for lost in [2, 3, usize::MAX] {
        let mut net = Net::new(&[Part::Primary, Part::Mirror, Part::Mirror], |_, c| c.start_empty = true);
        net.run(1);
        let at = net.put(0, 1);
        net.run(3);
        net.grant(0, at, 9_000_000);
        net.nodes[0].log_accepts = false;
        let count = std::rc::Rc::new(std::cell::Cell::new(0));
        let sent = std::rc::Rc::clone(&count);
        net.carries = Box::new(move |_, to, r| {
            let told = to == 2 && matches!(r, Request::Values { leases, .. } if !leases.is_empty());
            sent.set(sent.get() + usize::from(told));
            !told || sent.get() > lost
        });
        while net.stands()[0] == Serving {
            net.run(1);
        }
        assert_eq!((count.get(), net.nodes[2].leases.0.contains_key(&at)), (3, lost == 2), "{lost} lost");
    }
}

/// The item that goes along with its lease is on its way for long. Meanwhile it is completed: by its worker at the new primary, or
/// at the old one, in a write that began before the doors shut. It does not come back.
#[test]
fn an_item_that_goes_with_its_lease_does_not_undo_a_completion() {
    for done_at_the_old_one in [false, true] {
        let mut net = Net::new(&[Part::Primary, Part::Mirror, Part::Mirror], |_, c| c.start_empty = true);
        net.run(4);
        net.carries = Box::new(|_, to, r| to != 2 || matches!(r, Request::State { .. }));
        let at = net.put(0, 1);
        net.run(3);
        net.grant(0, at, 900_000);
        net.nodes[0].log_accepts = false;
        let mut late = None;
        while net.stands()[0] == Serving {
            net.now += LOOK;
            for i in 0..3 {
                net.look(i);
                let with_its_lease = |r: &Request<Blob>| matches!(r, Request::Values { changes, leases, .. } if !changes.is_empty() && !leases.is_empty());
                if let Some(q) = net.queue.iter().position(|q| q.1 == 2 && with_its_lease(&q.3)) {
                    late = net.queue.remove(q);
                }
                net.drain();
            }
        }
        let (_, _, _, late, _) = late.expect("it is sent to the one that was behind");
        let (old, term) = (net.nodes[0].id.clone(), net.nodes[2].ids.term());
        net.nodes[0].log_accepts = true;
        if done_at_the_old_one {
            net.finish(0, at);
            // it arrives before anything else does: the item is held, and leased, so nobody is given it
            let before = net.step(2, Input::Request { token: 1, from: old.clone(), request: late.clone() });
            assert!(matches!(before[..], [Reply::Values(_)]) && net.nodes[2].leases.0.contains_key(&at), "{before:?}");
        }
        net.carries = Box::new(|_, _, _| true);
        net.run(6);
        let new = net.stands().iter().position(|s| *s == Serving).unwrap();
        if !done_at_the_old_one {
            net.finish(new, at);
            net.run(1);
        }
        let done = |net: &Net| net.nodes.iter().all(|n| n.ledger.live_len() == 0 && n.ledger.value(at.id).is_some());
        assert!(net.equal() && done(&net));
        // and however often it arrives now, at whichever node, in whichever of its lives
        for i in 1..3 {
            for to in [term, net.nodes[i].ids.term()] {
                let Request::Values { of, changes, leases, .. } = late.clone() else { unreachable!() };
                net.step(i, Input::Request { token: 1, from: old.clone(), request: Request::Values { to, of, changes, leases } });
                assert!(done(&net) && !net.nodes[i].leases.0.contains_key(&at) || net.nodes[i].ledger.live_len() == 0, "node {i}");
            }
        }
        net.run(3);
        assert!(net.equal() && done(&net));
    }
}

/// It steps down only for one to which nothing is on its way any more: a lease on an item that is not there yet is lost.
#[test]
fn a_primary_steps_down_once_its_list_for_the_heir_is_through() {
    let mut net = Net::new(&[Part::Primary, Part::Mirror], |_, c| c.start_empty = true);
    net.run(3);
    net.carries = Box::new(|_, _, r| !matches!(r, Request::Values { .. }));
    let at = net.put(0, 1);
    net.grant(0, at, 900_000);
    net.nodes[0].log_accepts = false;
    net.run(REFUSED_LOOKS as usize + 3);
    assert_eq!(net.stands()[0], Serving, "the mirror lacks an item");
    net.carries = Box::new(|_, _, _| true);
    net.run(8);
    assert_eq!(net.stands(), [Mirrors, Serving]);
    assert!(net.nodes[1].leases.0.contains_key(&at));
}

/// B4: only the better one of two that serve sees the other. It says so, the other gives way, and does not take the role back
/// though no advertisement ever gets there.
#[test]
fn one_that_is_not_seen_by_the_other_tells_it() {
    let mut net = two_that_serve();
    net.blind.insert(1); // sees no advertisement, and messages get through
    let look = |net: &mut Net| {
        // it finds its own: only the others' are missing
        net.now += LOOK;
        net.look(0);
        net.drain();
        net.step(1, Input::Look(Look { others: vec![], heard: true, alone: false, settle_ms: 2 * LOOK, sees_itself: true, ahead_of: None }));
        net.drain();
    };
    let mut looks = 0;
    while net.stands()[1] == Serving {
        look(&mut net);
        looks += 1;
        assert!(looks <= 2 * TELL_LOOKS, "two serve");
    }
    assert!(looks >= TELL_LOOKS, "it is given time to see for itself");
    for _ in 0..30 {
        look(&mut net);
        assert_eq!(net.stands(), [Serving, Mirrors]);
    }
    assert!(net.equal());
}

/// One that stopped has withdrawn its advertisement. That it spoke shortly before does not make it count as there.
#[test]
fn what_a_node_said_before_it_withdrew_counts_for_nothing() {
    let mut net = Net::new(&[Part::Primary, Part::Mirror], |_, c| c.start_empty = true);
    net.run(4);
    net.nodes[0].gone = true;
    net.run(GONE_LOOKS as usize - 1);
    assert_eq!(net.stands()[1], Mirrors);
    net.run(1);
    assert_eq!(net.stands()[1], Serving);
}

/// A primary that is out of sight for one look at a time is not gone.
#[test]
fn looks_without_a_primary_count_only_in_a_row() {
    let mut net = Net::new(&[Part::Primary, Part::Mirror], |_, c| c.start_empty = true);
    net.run(3);
    for _ in 0..4 {
        net.nodes[0].gone = true;
        net.run(GONE_LOOKS as usize - 1);
        assert_eq!(net.stands()[1], Mirrors);
        net.nodes[0].gone = false;
        net.run(1);
        assert_eq!(net.stands(), [Serving, Mirrors]);
    }
}

/// So do the looks at which a log refuses.
#[test]
fn a_log_that_refuses_now_and_then_does_not_cost_the_role() {
    let mut net = Net::new(&[Part::Primary, Part::Mirror], |_, c| c.start_empty = true);
    net.run(3);
    for _ in 0..4 {
        net.nodes[0].log_accepts = false;
        net.run(REFUSED_LOOKS as usize - 1);
        net.nodes[0].log_accepts = true;
        net.run(1);
    }
    assert_eq!((net.stands(), net.status(0).counters.stepped_down), (vec![Serving, Mirrors], 0));
}

/// #1181 again: the time to fill counts from the last progress, or a large store on a slow disk serves with a part of it.
#[test]
fn a_store_that_is_being_filled_is_not_late() {
    let small = |c: &mut RoleConfig| c.limits = Limits::new(1, 1024);
    let mut net = Net::new(&[Part::Primary, Part::Mirror], |_, c| {
        c.start_empty = true;
        small(c);
    });
    net.run(1);
    net.put_many(0, 0..40);
    net.run(3);
    net.nodes[0].ledger = Ledger::new();
    net.reopen(0, Part::Primary, None, small);
    // a page takes a look: 40 looks, four times the limit
    net.page_ms = LOOK;
    let mut looks = 0;
    while net.stands()[0] != Serving {
        net.now += LOOK;
        (0..2).for_each(|i| net.look(i));
        for _ in 0..4 {
            let Some((from, to, call, request, _)) = net.queue.pop_front() else { break };
            net.now += if matches!(request, Request::Compare { .. }) { net.page_ms } else { 0 };
            let who = net.nodes[from].id.clone();
            let reply = net.step(to, Input::Request { token: call, from: who, request }).pop();
            net.step(from, Input::Reply { call, reply });
        }
        looks += 1;
        assert!(looks < 200);
    }
    assert!(looks > FILL_LOOKS, "{looks}");
    assert_eq!((net.nodes[0].ledger.live_len(), net.status(0).counters.fill_limit_reached), (40, 0));
}

/// The answer to a question of an earlier look says nothing of who has come into sight since.
#[test]
fn an_answer_to_an_older_looks_question_does_not_open_the_doors() {
    let mut net = Net::new(&[Part::Primary, Part::Mirror, Part::Mirror], |_, _| {});
    net.nodes[2].gone = true;
    let at = ItemRef { id: ItemId::new(Term::for_test(5, None, 5), 0).unwrap(), hop: 0 };
    let _ = net.nodes[2].ledger.apply(Change::Live { at, body: Blob(1) });
    let other = ItemRef { id: ItemId::new(Term::for_test(6, None, 5), 0).unwrap(), hop: 0 };
    let _ = net.nodes[1].ledger.apply(Change::Live { at: other, body: Blob(1) });
    // it fills, and the first mirror has ended
    loop {
        net.now += LOOK;
        net.look(1);
        net.drain();
        net.look(0);
        if net.stands()[0] == Filling && claim(&net, 1).ended.is_some() && !net.queue.is_empty() {
            break;
        }
        net.drain();
    }
    let asked = net.queue.iter().position(|q| q.0 == 0 && q.1 == 1).expect("it asks once more");
    let (_, _, call, request, _) = net.queue.remove(asked).unwrap();
    net.queue.clear();
    let who = net.nodes[0].id.clone();
    let reply = net.step(1, Input::Request { token: call, from: who, request }).pop();
    // before the answer is there the second mirror comes into sight, with an item
    net.nodes[2].gone = false;
    net.now += LOOK;
    net.look(0);
    net.queue.clear();
    net.step(0, Input::Reply { call, reply });
    assert_eq!(net.stands()[0], Filling, "the second may hold what it lacks");
    net.run(5);
    assert!(net.stands()[0] == Serving && net.nodes[0].ledger.live_len() == 2);
}

/// The last question got lost, and by the next look another mirror is in sight, whose pass is not over. It says in a message that it
/// is. The question that will never be answered holds nothing up: the doors open with these messages, and not at a later look.
#[test]
fn a_question_that_got_lost_holds_nothing_up() {
    let mut net = Net::new(&[Part::Primary, Part::Mirror, Part::Mirror], |_, c| c.start_empty = true);
    net.run(1);
    net.put(0, 1);
    net.run(4);
    net.reopen(0, Part::Primary, None, |_| {});
    net.nodes[2].gone = true;
    let term = net.nodes[0].ids.term();
    net.now += LOOK;
    net.look(0);
    while !net.queue.iter().any(|q| q.0 == 0 && matches!(q.3, Request::State { .. })) || claim(&net, 1).ended != Some(term) {
        assert!(deliver(&mut net, |_, _| true), "{:?}", net.stands());
    }
    net.queue.clear();
    net.nodes[2].gone = false;
    net.now += LOOK;
    net.look(0);
    assert!(net.stands()[0] == Filling && net.status(0).waiting_for.contains(&net.nodes[2].id));
    net.drain();
    assert_eq!(net.stands()[0], Serving);
}

/// Every log refuses. A primary that comes back empty is given all, page after page, and can keep none of it: that is no progress.
/// Its mirror holds everything, and serves.
#[test]
fn an_empty_store_that_can_keep_nothing_leaves_the_role_to_its_mirror() {
    for parts in [&[Part::Primary, Part::Mirror][..], &[Part::Primary, Part::Mirror, Part::Mirror]] {
        let mut net = Net::new(parts, |_, c| c.start_empty = true);
        net.run(1);
        net.put(0, 1);
        net.run(4);
        net.nodes[0].ledger = Ledger::new();
        net.reopen(0, Part::Primary, None, |c| c.start_empty = false);
        (0..parts.len()).for_each(|i| net.nodes[i].log_accepts = false);
        let mut looks = 0;
        while !net.stands().contains(&Serving) {
            net.run(1);
            looks += 1;
            assert!(looks <= 2 * FILL_LOOKS, "nobody serves: {:?}", net.stands());
        }
        assert_eq!((net.stands()[0], net.nodes.iter().zip(net.stands()).find(|n| n.1 == Serving).unwrap().0.ledger.live_len()), (Mirrors, 1));
    }
}

/// What is asked to be written is no progress until it is.
#[test]
fn what_the_log_refuses_is_no_progress() {
    // the mirror advertises nothing that could take the role, so the empty one goes on
    let mut net = Net::new(&[Part::Primary, Part::Mirror], |_, _| {});
    let at = ItemRef { id: ItemId::new(Term::for_test(5, None, 5), 0).unwrap(), hop: 0 };
    net.nodes[0].log_accepts = false;
    let start = net.now;
    net.look(0);
    while net.stands()[0] != Serving {
        net.now += LOOK;
        net.look(0);
        let (from, term) = (net.nodes[1].id.clone(), net.nodes[0].ids.term());
        let changes = vec![Change::Live { at, body: Blob(1) }];
        net.step(0, Input::Request { token: 1, from, request: Request::Values { to: term, of: net.nodes[1].ids.term(), changes, leases: vec![] } });
        net.queue.clear();
        assert!(net.now - start < 40 * LOOK, "it fills for ever");
    }
}

/// A mirror that was silent for long is not one that has compared. It comes back, and reads its log.
#[test]
fn a_mirror_that_was_silent_for_long_has_to_compare_again() {
    let mut net = Net::new(&[Part::Primary, Part::Mirror], |_, c| c.start_empty = true);
    net.run(4);
    net.nodes[1].gone = true;
    net.run(SILENT_LOOKS as usize + 1);
    net.nodes[1].gone = false;
    net.says.insert(1, Claim::opening(false));
    net.run(1);
    assert_eq!(net.status(0).waiting_for, [net.nodes[1].id.clone()]);
}

/// Stores that no pass brings into step: the primary refuses a completion that is dated far ahead. The mirror tries less and
/// less often, and as often as ever once they were equal again.
#[test]
fn a_mirror_that_passes_do_not_help_makes_fewer_of_them() {
    let mut net = Net::new(&[Part::Primary, Part::Mirror], |_, c| c.start_empty = true);
    net.run(3);
    let far = ItemId::new(Term::for_test(WALL + 1_000 * crate::item_ledger::FAR_AHEAD_MS, None, 5), 0).unwrap();
    let _ = net.nodes[1].ledger.apply(Change::Done(Run::one(ItemRef { id: far, hop: 0 })));
    let passes = |net: &mut Net, count: usize| {
        let mut at = Vec::new();
        let mut look = 0;
        while at.len() < count {
            net.sent.clear();
            net.run(1);
            look += 1;
            assert!(look < 1_000);
            if net.sent.iter().any(|s| s.2 == "compare") {
                at.push(look);
            }
        }
        at.windows(2).map(|w| w[1] - w[0]).collect::<Vec<u64>>()
    };
    let every = |n: u32| COMPARE_LOOKS * u64::from(n);
    let between = passes(&mut net, 6);
    let close = |got: &[u64], want: &[u64]| got.iter().zip(want).all(|(a, b)| a.abs_diff(*b) <= COMPARE_LOOKS);
    assert!(close(&between, &[every(8), every(16), every(32), every(32), every(32)]), "{between:?}");
    net.nodes[1].ledger = net.nodes[0].ledger.clone();
    net.run(COMPARE_LOOKS as usize + 1);
    let _ = net.nodes[1].ledger.apply(Change::Done(Run::one(ItemRef { id: far, hop: 0 })));
    let between = passes(&mut net, 2);
    assert!(close(&between, &[every(8)]), "{between:?}");
}

/// While a mirror answers, its list is kept, though nothing that it says of itself arrives. A pass that takes long is a sign of
/// life too.
#[test]
fn a_list_is_kept_for_a_mirror_that_is_at_work() {
    let small = |c: &mut RoleConfig| {
        c.start_empty = true;
        c.limits = Limits::new(1, 1024);
    };
    let begun = |net: &Net| net.sent.iter().filter(|s| (s.0, s.2) == (1, "compare")).count();
    let mut net = Net::new(&[Part::Primary, Part::Mirror], |_, c| small(c));
    net.run(4);
    net.carries = Box::new(|from, _, _| from == 0);
    for _ in 0..2 * SILENT_LOOKS {
        net.put(0, 1);
        net.run(1);
    }
    net.carries = Box::new(|_, _, _| true);
    net.sent.clear();
    net.run(5);
    assert!(net.equal() && begun(&net) == 0, "its list was not given up, so no pass is needed");

    // equal stores, and each page takes two looks
    net.reopen(1, Part::Mirror, None, small);
    net.sent.clear();
    net.look(1);
    let mut asked = 0;
    while let Some((from, to, call, request, _)) = net.queue.pop_front() {
        asked += usize::from(matches!(request, Request::Compare { .. }));
        let who = net.nodes[from].id.clone();
        let reply = net.step(to, Input::Request { token: call, from: who, request }).pop();
        for _ in 0..2 {
            net.now += LOOK;
            net.look(0);
            net.look(1);
        }
        net.step(from, Input::Reply { call, reply });
        assert!(asked <= 30, "one pass: 24 items, one at a time");
    }
    assert!(asked > SILENT_LOOKS as usize && claim(&net, 1).ended.is_some(), "{asked}");
    net.sent.clear();
    net.run(2 * asked);
    assert_eq!(begun(&net), 0, "and no other");
}

/// A mirror whose list was given up lacks something. Its primary dies: it does not take itself for one that has everything.
#[test]
fn a_mirror_whose_list_was_given_up_does_not_say_that_it_knew_its_primary() {
    let mut net = Net::new(&[Part::Primary, Part::Mirror], |_, c| c.start_empty = true);
    net.run(4);
    let at = net.put(0, 1);
    net.drain();
    let knew = |net: &Net| claim(net, 1).knows.iter().any(|k| k.term.is_some());
    assert!(knew(&net));
    net.carries = Box::new(|_, _, r| matches!(r, Request::State { .. }));
    // more than a list holds, finished in one run
    let first = net.nodes[0].ids.upcoming().unwrap();
    let run = Run::new(first, LIST_IDS as u32 + 1, 0).unwrap();
    net.nodes[0].ids.step_over(run.last());
    let _ = net.nodes[0].ledger.apply(Change::Done(run));
    let ids = (0..run.count()).map(|k| ItemId::new(first.term(), first.counter() + k).unwrap()).collect();
    net.step(0, Input::Changed(ids));
    net.finish(0, at);
    net.run(COMPARE_LOOKS as usize);
    assert!(!knew(&net));
    net.nodes[0].gone = true;
    net.run(GONE_LOOKS as usize + 1);
    assert_eq!((net.stands()[1], net.status(1).waiting_for), (Filling, vec![net.nodes[0].id.clone()]), "an item it holds is done there");
}

/// A driver that speaks too soon: the item is not held. Nothing is sent for it, and nothing waits.
#[test]
fn a_change_of_something_that_is_not_held_is_passed_over() {
    let mut net = Net::new(&[Part::Primary, Part::Mirror], |_, c| c.start_empty = true);
    net.run(4);
    let id = net.nodes[0].ids.issue().unwrap();
    net.sent.clear();
    net.step(0, Input::Changed(vec![id]));
    net.drain();
    net.run(4);
    assert!(net.sent.iter().all(|s| s.2 != "values"), "{:?}", net.sent);
}

/// The next message is answered, or the first that `which` picks.
fn deliver(net: &mut Net, which: impl Fn(usize, &Request<Blob>) -> bool) -> bool {
    let Some(q) = net.queue.iter().position(|q| which(q.0, &q.3)) else { return false };
    let (from, to, call, request, _) = net.queue.remove(q).unwrap();
    let who = net.nodes[from].id.clone();
    let reply = net.step(to, Input::Request { token: call, from: who, request }).pop();
    net.step(from, Input::Reply { call, reply });
    true
}

/// Two that serve, and the second has copied to the first: it is about to ask whether that one still serves.
fn about_to_give_way() -> Net {
    let mut net = two_that_serve();
    net.look(1);
    let copied = |net: &Net| net.sent.iter().any(|s| (s.0, s.2) == (1, "compare")) && net.queue.iter().any(|q| q.0 == 1 && matches!(q.3, Request::State { .. }));
    while !copied(&net) {
        assert!(deliver(&mut net, |_, _| true));
    }
    net
}

/// S6 of the review: the better one dies as the other gives way. What waits for it is counted in looks, and the one that is
/// left has just copied all of it, so it serves again soon.
#[test]
fn when_the_heir_dies_the_one_that_gave_way_serves_again_soon() {
    let mut net = about_to_give_way();
    let at = net.nodes[1].ledger.live().next().unwrap().0.at;
    net.grant(1, at, 900_000);
    assert!(deliver(&mut net, |_, _| true));
    assert!(matches!(net.nodes[1].doors, Some(Doors::Shut { .. })) && net.stands()[1] == Serving, "its last lease is on its way");
    net.nodes[0].gone = true;
    net.queue.clear(); // and no timeout is reported either: the looks alone end it
    let mut looks = 0;
    while net.stands()[1] != Serving || net.nodes[1].doors != Some(Doors::Open) {
        net.run(1);
        looks += 1;
        assert!(looks <= 2 + GONE_LOOKS + 1, "{:?}", net.stands());
    }
    assert_eq!((net.nodes[1].ledger.live_len(), net.status(1).counters.fills), (2, 0));
}

/// The last lease overtakes the item it is on. It goes again once the item is there, and before this node says that it is a
/// mirror.
#[test]
fn a_lease_that_overtakes_its_item_goes_again() {
    let mut net = about_to_give_way();
    let at = net.put(1, 1);
    net.grant(1, at, 900_000);
    while net.stands()[1] == Serving {
        let leases = |r: &Request<Blob>| matches!(r, Request::Values { changes, .. } if changes.is_empty());
        let slow = |r: &Request<Blob>| matches!(r, Request::Values { changes, .. } if !changes.is_empty());
        assert!(deliver(&mut net, |_, r| leases(r)) || deliver(&mut net, |_, r| !slow(r)) || deliver(&mut net, |_, _| true));
    }
    assert!(net.nodes[0].leases.0.contains_key(&at));
}

/// A primary steps down, its heir dies, and its log is well again. It holds everything, and waits for nobody.
#[test]
fn one_that_stepped_down_takes_the_role_back_when_its_heir_dies() {
    let mut net = Net::new(&[Part::Primary, Part::Mirror], |_, c| c.start_empty = true);
    net.run(1);
    net.put(0, 1);
    net.run(3);
    net.nodes[0].log_accepts = false;
    while net.stands()[0] == Serving {
        net.run(1);
    }
    net.nodes[1].gone = true;
    net.nodes[0].log_accepts = true;
    net.run(NEVER_SEEN_LOOKS as usize + 1);
    assert_eq!((net.stands()[0], net.status(0).counters.fills), (Serving, 0));
}

/// The primary's advertisements stop arriving, at whatever moment between two compares. It is asked, and answers.
#[test]
fn a_primary_that_is_out_of_sight_and_answers_is_not_gone() {
    for after in 3..3 + 2 * COMPARE_LOOKS as usize {
        let mut net = Net::new(&[Part::Primary, Part::Mirror], |_, c| c.start_empty = true);
        net.run(after);
        for _ in 0..30 {
            net.now += LOOK;
            net.look(0);
            net.drain();
            net.step(1, Input::Look(Look { others: vec![], heard: true, alone: false, settle_ms: 2 * LOOK, sees_itself: true, ahead_of: None }));
            net.drain();
            assert_eq!(net.stands(), [Serving, Mirrors], "after {after}");
        }
    }
}

/// The last leases go once when they are answered, and three times when they are not.
#[test]
fn the_last_leases_go_once_when_they_are_answered() {
    for (answered, times) in [(true, 1), (false, 3)] {
        let mut net = about_to_give_way();
        let at = net.nodes[1].ledger.live().next().unwrap().0.at;
        net.grant(1, at, 900_000);
        let last = |r: &Request<Blob>| matches!(r, Request::Values { changes, leases, .. } if changes.is_empty() && !leases.is_empty());
        let mut sent = 0;
        while net.stands()[1] == Serving {
            let Some(q) = net.queue.iter().position(|q| q.0 == 1 && last(&q.3)) else {
                assert!(deliver(&mut net, |_, _| true));
                continue;
            };
            sent += 1;
            if answered {
                assert!(deliver(&mut net, |from, r| from == 1 && last(r)));
            } else {
                let (from, _, call, ..) = net.queue.remove(q).unwrap();
                net.step(from, Input::Reply { call, reply: None });
            }
        }
        assert_eq!(sent, times);
    }
}

/// A copy that a log's refusal stopped goes on from its place at the next look, also at a primary that gives way.
#[test]
fn a_copy_that_was_stopped_goes_on_at_the_next_look() {
    let mut net = two_that_serve();
    net.put_many(1, 0..3);
    net.refuse.insert(0, 1);
    net.sent.clear();
    net.look(1);
    net.drain();
    assert_eq!(net.stands()[1], Serving);
    net.look(1);
    net.drain();
    assert!(net.stands() == [Serving, Mirrors] && net.nodes[0].ledger.live_len() >= 3);
    assert_eq!(net.sent.iter().filter(|s| (s.0, s.2) == (1, "state")).count(), 4, "asked once before the copy and once after it, and as a mirror before its pass and after it");
}

/// Pages get large again on a link that has become fast.
#[test]
fn pages_grow_again_after_eight_answers() {
    let mut net = Net::new(&[Part::Primary, Part::Mirror], |_, c| c.start_empty = true);
    net.run(1);
    net.put_many(0, 0..200);
    let n = std::cell::Cell::new(0);
    net.carries = Box::new(move |_, _, r| {
        n.set(n.get() + u32::from(matches!(r, Request::Compare { .. })));
        !matches!(r, Request::Compare { .. }) || n.get() > 10
    });
    net.reopen(1, Part::Mirror, None, |_| {});
    net.nodes[1].ledger = Ledger::new();
    net.sent.clear();
    net.look(1);
    net.drain();
    let sizes: Vec<usize> = net.sent.iter().filter(|s| s.2 == "compare").map(|s| s.3).collect();
    let least = sizes.iter().copied().min().unwrap();
    assert!(least < 200 && *sizes.last().unwrap() > least, "{sizes:?}");
    assert!(net.equal());
}

/// Whoever it waited for has compared, and is not named for ever.
#[test]
fn one_that_was_waited_for_and_came_is_not_named_any_more() {
    let mut net = Net::new(&[Part::Primary, Part::Mirror], |_, c| c.start_empty = true);
    net.carries = Box::new(|_, _, r| !matches!(r, Request::Compare { .. }));
    net.run(1);
    net.put(0, 1);
    net.run(1);
    let id = net.nodes[0].ledger.live().next().unwrap().0.at;
    let _ = net.nodes[1].ledger.apply(Change::Live { at: id, body: Blob(1) });
    net.nodes[0].gone = true;
    net.run(GONE_LOOKS as usize + 1);
    assert_eq!(net.stands()[1], Filling);
    net.carries = Box::new(|_, _, _| true);
    net.reopen(0, Part::Mirror, None, |_| {});
    net.run(5);
    assert_eq!((net.stands()[1], net.status(1).waiting_for), (Serving, vec![]));
    net.nodes[0].gone = true;
    net.run(SILENT_LOOKS as usize + 2);
    assert_eq!(net.status(1).waiting_for, []);
}

/// It knew an earlier life of its primary, and has not compared with the present one, which has finished an item since.
#[test]
fn a_mirror_that_knew_only_an_earlier_life_of_its_primary_waits_for_it() {
    let mut net = Net::new(&[Part::Primary, Part::Mirror], |_, c| c.start_empty = true);
    net.run(1);
    let at = net.put(0, 1);
    net.run(2);
    net.reopen(0, Part::Primary, None, |c| c.start_empty = true);
    net.carries = Box::new(|_, _, _| false);
    // it opens when the limit is over, and the mirror has not compared
    while net.stands()[0] != Serving {
        net.now += LOOK;
        (0..2).for_each(|i| net.look(i));
        net.queue.clear();
    }
    net.finish(0, at);
    net.queue.clear();
    net.look(1);
    net.drain();
    net.nodes[0].gone = true;
    net.run(GONE_LOOKS as usize + 1);
    assert_eq!((net.stands()[1], net.status(1).waiting_for), (Filling, vec![net.nodes[0].id.clone()]));
}

/// It knew one that serves, turned to another, and the first went on taking in work. That one comes back with a damaged log:
/// what it took in since is not known here, and may be gone.
#[test]
fn what_was_known_of_a_store_that_is_not_followed_any_more_is_not_all_of_it() {
    let mut net = Net::new(&[Part::Mirror, Part::Auto, Part::Auto], |_, c| c.start_empty = true);
    net.nodes[1].gone = true;
    net.run(4);
    net.put(2, 1);
    net.run(4);
    assert_eq!((net.stands()[0], net.stands()[2]), (Mirrors, Serving));
    assert!(claim(&net, 0).knows.iter().any(|k| k.node == net.nodes[2].id && k.term.is_some()));
    // the better one serves as well; the mirror turns to it, and nothing passes between the two that serve
    net.nodes[0].gone = true;
    net.nodes[2].gone = true;
    net.nodes[1].gone = false;
    net.run(4);
    net.put(1, 1);
    net.nodes[0].gone = false;
    net.nodes[2].gone = false;
    net.carries = Box::new(|from, to, _| from + to != 3);
    net.run(4);
    assert_eq!((net.stands(), net.status(0).follows), (vec![Mirrors, Serving, Serving], Some(net.nodes[1].id.clone())));
    net.put(2, 1);
    net.nodes[2].ledger = Ledger::new();
    net.reopen(2, Part::Auto, Some("damaged-0000000000000001"), |_| {});
    net.carries = Box::new(|_, _, _| true);
    net.nodes[1].gone = true;
    net.run(20);
    assert_eq!(net.stands()[0], Serving);
    assert_eq!(net.status(0).lost_at, [net.nodes[2].id.clone()]);
}

// ── the third review ──

/// A rolling restart: the primary is back at once with a log that lacks its last seconds, and its mirror has them. One pass before
/// the doors open, and no finished item is offered again. It takes the time of its messages, not looks.
#[test]
fn a_node_with_an_old_log_makes_one_pass_before_it_opens() {
    for part in [Part::Primary, Part::Auto] {
        let mut net = Net::new(&[part, Part::Mirror], |_, c| c.start_empty = true);
        net.run(1);
        let items: Vec<ItemRef> = (0..40).map(|_| net.put(0, 1)).collect();
        net.run(3);
        let old = net.nodes[0].ledger.clone();
        items[..30].iter().for_each(|at| net.finish(0, *at));
        net.drain();
        assert!(net.equal());
        net.nodes[0].ledger = old;
        // left on by the operator: it speaks of an empty store
        net.reopen(0, part, None, |c| c.start_empty = true);
        let mut opened = 0;
        for look in 1..8 {
            net.now += LOOK;
            for i in 0..2 {
                net.look(i);
                while deliver(&mut net, |_, _| true) {
                    let open = net.nodes[0].doors == Some(Doors::Open);
                    assert!(!open || net.nodes[0].ledger.live_len() == 10, "{part:?}: it offers what is finished");
                }
            }
            if opened == 0 && net.nodes[0].doors == Some(Doors::Open) {
                opened = look;
            }
        }
        assert_eq!((net.stands(), net.status(0).counters.fill_limit_reached), (vec![Serving, Mirrors], 0));
        let waits = if part == Part::Primary { 1 } else { 4 }; // an `Auto` node looks twice at who is there before anything else
        assert!((1..=waits).contains(&opened), "{part:?}: it opened at look {opened}");
    }
}

/// The mirror is there and does not answer. The node opens after the limit, with what it has, and says who was missing.
#[test]
fn a_node_with_a_history_does_not_wait_for_a_mirror_for_ever() {
    let mut net = Net::new(&[Part::Primary, Part::Mirror], |_, c| c.start_empty = true);
    net.run(1);
    net.put(0, 1);
    net.run(3);
    net.reopen(0, Part::Primary, None, |_| {});
    net.carries = Box::new(|_, _, _| false);
    let mut looks = 0;
    while net.stands()[0] != Serving {
        net.now += LOOK;
        net.look(0);
        net.queue.clear();
        looks += 1;
        assert!(looks <= FILL_LOOKS + 2, "{:?}", net.status(0));
    }
    assert!(looks >= FILL_LOOKS);
    let missing = vec![net.nodes[1].id.clone()];
    assert!(net.nodes[0].warned.contains(&Warning::FillLimit { missing: missing.clone() }));
    assert_eq!(net.status(0).waiting_for, missing);
}

/// All come back together, each with a log of its own. They do not wait for one another for ever, and none offers what another
/// knows to be done.
#[test]
fn nodes_that_come_back_together_open_soon() {
    for parts in [[Part::Primary, Part::Mirror, Part::Mirror], [Part::Auto; 3], [Part::Primary, Part::Primary, Part::Auto]] {
        let mut net = Net::new(&parts, |_, _| {});
        net.run(8);
        let p = net.stands().iter().position(|s| *s == Serving).unwrap();
        let items: Vec<ItemRef> = (0..6).map(|_| net.put(p, 1)).collect();
        net.run(4);
        // each has the end of another item
        for (i, at) in (0..3).zip(&items) {
            let _ = net.nodes[i].ledger.apply(Change::Done(Run::one(*at)));
        }
        for (i, part) in parts.into_iter().enumerate() {
            net.reopen(i, part, None, |_| {});
        }
        net.queue.clear();
        let mut looks = 0;
        while !net.nodes.iter().any(|n| n.machine.stand() == Serving) {
            net.run(1);
            looks += 1;
            assert!(looks <= 6, "{parts:?}: {:?}", net.stands());
        }
        let one = net.stands().iter().position(|s| *s == Serving).unwrap();
        assert_eq!((net.nodes[one].ledger.live_len(), net.status(one).counters.fill_limit_reached), (3, 0), "{parts:?}");
    }
}

/// A damaged node that served may have taken in something in its last moments, whatever this one knew of it. One that was this
/// node's mirror, and had given it all it had, cannot have lost anything that is not here.
#[test]
fn a_damaged_former_primary_is_named_and_a_damaged_mirror_is_not() {
    let file = "damaged-0000000000000003";
    let mut net = Net::new(&[Part::Primary, Part::Mirror], |_, c| c.start_empty = true);
    net.run(1);
    net.put(0, 1);
    net.run(4);
    // the mirror's log
    net.reopen(1, Part::Mirror, Some(file), |_| {});
    net.run(8);
    assert_eq!((net.status(0).lost_at, net.stands()), (vec![], vec![Serving, Mirrors]));
    // the primary's: the mirror knew it to the last that it heard
    net.reopen(0, Part::Primary, Some(file), |_| {});
    net.run(8);
    assert_eq!((net.status(1).lost_at, net.stands()), (vec![net.nodes[0].id.clone()], vec![Mirrors, Serving]));
    assert_eq!(net.nodes[1].warned.iter().filter(|w| matches!(w, Warning::Lost { .. })).count(), 1, "once");
}

/// It brings what it has left, and that pass ends, while another mirror is still waited for. It is named all the same: what it had
/// left is not what it had.
#[test]
fn a_damaged_former_primary_is_named_though_it_gave_what_was_left() {
    for slow in [1, 2] {
        let mut net = Net::new(&[Part::Primary, Part::Mirror, Part::Mirror], |_, c| c.start_empty = true);
        net.run(1);
        net.put(0, 1);
        net.run(4);
        net.reopen(0, Part::Primary, Some("damaged-0000000000000003"), |_| {});
        net.carries = Box::new(move |from, _, _| from != slow);
        net.run(6);
        net.carries = Box::new(|_, _, _| true);
        net.run(8);
        let serves = net.stands().iter().position(|s| *s == Serving).unwrap();
        assert_ne!(serves, 0);
        assert_eq!(net.status(serves).lost_at, [net.nodes[0].id.clone()], "{slow} was slow, {serves} serves");
    }
}

/// Its advertisement is all that is seen of it: it is named by that.
#[test]
fn a_damaged_node_that_sends_nothing_is_named_too() {
    let mut net = Net::new(&[Part::Primary, Part::Mirror], |_, c| c.start_empty = true);
    net.carries = Box::new(|_, _, _| false);
    let first = Claim { stand: Stand::Opening, ..net.here(1, |m, h| m.claim(h)) };
    net.says.insert(1, first);
    net.run(12);
    assert_eq!((net.stands()[0], net.status(0).lost_at), (Serving, vec![]));
    let damaged = Claim { stand: Filling, whole: false, ..net.here(1, |m, h| m.claim(h)) };
    net.says.insert(1, damaged);
    net.run(1);
    assert_eq!(net.status(0).lost_at, [net.nodes[1].id.clone()]);
}

/// It had given all it had to this node, and then served by itself for a while: what it took in then may be lost.
#[test]
fn one_that_served_after_it_gave_all_is_named_when_it_is_damaged() {
    let mut net = Net::new(&[Part::Primary, Part::Mirror], |_, c| c.start_empty = true);
    net.run(1);
    net.put(0, 1);
    net.run(4);
    let serves = Claim { stand: Serving, follows: None, ended: None, ..net.here(1, |m, h| m.claim(h)) };
    net.says.insert(1, serves);
    net.now += LOOK;
    net.look(0);
    net.says.clear();
    net.queue.clear();
    net.reopen(1, Part::Mirror, Some("damaged-0000000000000003"), |_| {});
    net.run(8);
    assert_eq!((net.stands(), net.status(0).lost_at), (vec![Serving, Mirrors], vec![net.nodes[1].id.clone()]));
}

/// It comes back, copies from the one that serves and is whole again, all between two looks of that one. It is named all the same.
#[test]
fn a_damaged_former_primary_that_is_whole_before_the_next_look_is_named() {
    let mut net = Net::new(&[Part::Primary, Part::Mirror], |_, c| c.start_empty = true);
    net.run(1);
    net.put(0, 1);
    net.run(4);
    net.nodes[0].gone = true;
    net.run(8);
    assert_eq!((net.stands()[1], net.status(1).lost_at), (Serving, vec![]));
    net.nodes[0].gone = false;
    net.reopen(0, Part::Mirror, Some("damaged-0000000000000003"), |_| {});
    for _ in 0..6 {
        net.now += 10;
        net.look(0);
        net.drain();
    }
    assert!(net.here(0, |m, h| m.claim(h)).whole, "it is whole again");
    net.run(3);
    assert_eq!(net.status(1).lost_at, [net.nodes[0].id.clone()]);
}

/// Many large items are out with workers when a primary steps down. A mirror that holds them gets the leases alone; one that is
/// behind gets the items it lacks, a message at a time.
#[test]
fn a_step_down_sends_only_the_items_that_a_mirror_lacks_and_one_message_at_a_time() {
    let mut net = Net::new(&[Part::Primary, Part::Mirror, Part::Mirror], |_, c| {
        c.start_empty = true;
        c.limits = Limits::new(4, 4096);
    });
    net.run(1);
    let mut out: Vec<ItemRef> = (0..50).map(|_| net.put(0, 1500)).collect();
    net.run(4);
    net.carries = Box::new(|_, to, r| to != 2 || !matches!(r, Request::Values { changes, .. } if !changes.is_empty()));
    out.extend((0..6).map(|_| net.put(0, 1500)));
    net.drain();
    assert_eq!((net.nodes[1].ledger.live_len(), net.nodes[2].ledger.live_len()), (56, 50));
    out.iter().for_each(|at| net.grant(0, *at, 900_000));
    net.nodes[0].log_accepts = false;
    // the list itself goes on being held up: the step-down has to bring them
    let lists = |to: usize, r: &Request<Blob>| to == 2 && matches!(r, Request::Values { changes, leases, .. } if !changes.is_empty() && leases.is_empty());
    net.carries = Box::new(move |_, to, r| !lists(to, r));
    let (mut items, mut most, mut fullest) = (0, 0, 0);
    while net.stands()[0] == Serving {
        net.now += LOOK;
        for i in 0..3 {
            net.look(i);
            loop {
                while let Some(i) = net.queue.iter().position(|q| lists(q.1, &q.3)) {
                    let (from, _, call, ..) = net.queue.remove(i).unwrap();
                    net.step(from, Input::Reply { call, reply: None });
                }
                let told = |q: &(usize, usize, u64, Request<Blob>, u64)| q.0 == 0 && q.1 == 2 && matches!(&q.3, Request::Values { leases, .. } if !leases.is_empty());
                most = most.max(net.queue.iter().filter(|q| told(q)).count());
                if let Some(q) = net.queue.front().filter(|q| told(q)) {
                    let Request::Values { changes, .. } = &q.3 else { unreachable!() };
                    items += changes.len();
                    fullest = fullest.max(changes.len());
                }
                if !deliver(&mut net, |_, _| true) {
                    break;
                }
            }
        }
    }
    net.drain();
    assert_eq!((most, items), (1, 6), "one at a time, and the six that it lacked");
    assert_eq!(fullest, 2, "4096 bytes hold two of 1500");
    assert!(out.iter().all(|at| net.nodes[2].leases.0.contains_key(at) && net.nodes[1].leases.0.contains_key(at)));
}

/// The mirror was about to take the role when the primary came back with a log some seconds old: it stands at `Filling`, and knows
/// more. It will follow, so it is waited for like a mirror.
#[test]
fn one_that_fills_with_a_history_is_waited_for() {
    let mut net = Net::new(&[Part::Primary, Part::Mirror], |_, _| {});
    let at = net.put(0, 10);
    net.run(3);
    let old = net.nodes[0].ledger.clone();
    net.finish(0, at);
    net.drain();
    net.nodes[0].ledger = old;
    net.reopen(0, Part::Primary, None, |_| {});
    let fills = Claim { stand: Filling, follows: None, ended: None, ..net.here(1, |m, h| m.claim(h)) };
    net.says.insert(1, fills);
    for _ in 0..4 {
        net.now += LOOK;
        net.look(0);
        net.drain();
        assert!(net.stands()[0] != Serving || net.nodes[0].ledger.live_len() == 0, "it opened with an item that is finished");
    }
    net.says.clear();
    net.run(3);
    assert_eq!((net.stands(), net.equal(), net.status(0).counters.fill_limit_reached), (vec![Serving, Mirrors], true, 0));
}

/// Its log refuses what it is told: it may accept at the next look, and is told again, like one that does not answer.
#[test]
fn a_mirror_whose_log_refuses_a_leased_item_is_told_again() {
    let mut net = Net::new(&[Part::Primary, Part::Mirror, Part::Mirror], |_, c| c.start_empty = true);
    net.run(4);
    net.carries = Box::new(|_, to, r| to != 2 || matches!(r, Request::State { .. }));
    let at = net.put(0, 1);
    net.run(3);
    net.grant(0, at, 9_000_000);
    net.nodes[0].log_accepts = false;
    net.carries = Box::new(|_, to, r| to != 2 || !matches!(r, Request::Values { leases, .. } if leases.is_empty()));
    net.nodes[2].log_accepts = false;
    while net.stands()[0] == Serving {
        net.run(1);
    }
    assert!(!net.nodes[2].leases.0.contains_key(&at));
    net.nodes[2].log_accepts = true;
    net.run(1);
    assert!(net.nodes[2].leases.0.contains_key(&at) && net.nodes[2].ledger.body(at).is_some());
}

// ── the fourth review ──

/// Every mirror has ended, and one no longer answers: its messages stop, and its advertisement goes on. The limit holds for the
/// last question too. **The model cannot show this:** there the limit may be over at any moment.
#[test]
fn the_limit_holds_for_the_last_question_too() {
    let mut net = Net::new(&[Part::Primary, Part::Mirror], |_, c| c.start_empty = true);
    net.run(1);
    net.put(0, 1);
    net.run(4);
    net.reopen(0, Part::Primary, None, |_| {});
    let term = net.nodes[0].ids.term();
    let ended = Claim { follows: Some(net.nodes[0].id.clone()), ended: Some(term), ..net.here(1, |m, h| m.claim(h)) };
    net.says.insert(1, ended);
    net.carries = Box::new(|from, _, _| from == 1); // what goes to it is lost
    let mut looks = 0;
    while net.stands()[0] != Serving {
        net.now += LOOK;
        net.look(0);
        net.drain();
        looks += 1;
        assert!(looks < 40, "it fills for ever");
    }
    let missing = vec![net.nodes[1].id.clone()];
    assert_eq!(net.nodes[0].warned.iter().filter(|w| **w == Warning::FillLimit { missing: missing.clone() }).count(), 1, "{:?}", net.nodes[0].warned);
}

/// The primary comes back, and its log refuses. Its mirror is sound: the primary says what it is, and follows.
#[test]
fn one_whose_log_refuses_leaves_the_role_to_a_sound_mirror() {
    for parts in [&[Part::Primary, Part::Mirror][..], &[Part::Primary, Part::Mirror, Part::Mirror], &[Part::Auto, Part::Auto]] {
        let mut net = Net::new(parts, |_, c| c.start_empty = true);
        net.run(4);
        let was = net.stands().iter().position(|s| *s == Serving).unwrap();
        net.put(was, 1);
        net.run(4);
        net.reopen(was, parts[was], None, |_| {});
        net.nodes[was].log_accepts = false;
        let mut looks = 0;
        while !(0..parts.len()).any(|i| i != was && net.stands()[i] == Serving) {
            net.run(1);
            looks += 1;
            assert!(looks <= 6, "{looks} looks: {:?}", net.stands());
        }
        net.run(6);
        assert_eq!((net.stands()[was], net.stands().iter().filter(|s| **s == Serving).count()), (Mirrors, 1));
    }
    // beside one that holds nothing it serves: what it has can at least be taken and finished
    let mut net = Net::new(&[Part::Primary, Part::Mirror], |_, c| c.start_empty = true);
    net.run(1);
    net.nodes[1].gone = true;
    net.put(0, 1);
    net.reopen(0, Part::Primary, None, |_| {});
    net.nodes[0].log_accepts = false;
    net.nodes[1].gone = false;
    net.run(1);
    assert_eq!(net.stands()[0], Serving);
}

/// It tells that mirror at once what it is, and as long as it sees it, it does not draw one term after another.
#[test]
fn one_whose_log_refuses_says_so_and_rests() {
    let mut net = Net::new(&[Part::Primary, Part::Mirror], |_, c| c.start_empty = true);
    net.run(1);
    net.put(0, 1);
    net.run(4);
    net.reopen(0, Part::Primary, None, |_| {});
    net.nodes[0].log_accepts = false;
    net.sent.clear();
    net.now += LOOK;
    net.look(0);
    assert_eq!((net.stands()[0], net.sent.iter().map(|s| (s.0, s.1, s.2)).collect::<Vec<_>>()), (Mirrors, vec![(0, 1, "state")]));
    let term = net.nodes[0].ids.term();
    for _ in 0..20 {
        net.now += LOOK;
        net.look(0); // the other one does nothing
    }
    assert_eq!((net.status(0).counters.promoted, net.nodes[0].ids.term()), (0, term));
}

/// One mirror is asked for the last time when another is heard of that holds more. The doors stay shut until that one has ended.
#[test]
fn one_that_is_heard_of_at_the_last_moment_is_waited_for() {
    let mut net = Net::new(&[Part::Primary, Part::Mirror, Part::Mirror], |_, c| c.start_empty = true);
    net.run(1);
    let at = net.put(0, 1);
    net.run(4);
    let old = net.nodes[0].ledger.clone();
    net.carries = Box::new(|_, to, _| to != 1); // only the last one hears of it
    net.finish(0, at);
    net.drain();
    net.carries = Box::new(|_, _, _| true);
    net.nodes[0].ledger = old;
    net.reopen(0, Part::Primary, None, |_| {});
    net.nodes[2].gone = true;
    // up to the last question, whose answer is under way
    let asks = |net: &Net| net.queue.iter().any(|q| q.0 == 0 && matches!(q.3, Request::State { .. })) && net.here(1, |m, h| m.claim(h)).ended == Some(net.nodes[0].ids.term());
    net.now += LOOK;
    net.look(0);
    while !asks(&net) {
        assert!(deliver(&mut net, |_, _| true), "{:?}", net.stands());
    }
    net.nodes[2].gone = false;
    let from = net.nodes[2].id.clone();
    let claim = net.here(2, |m, h| m.claim(h));
    net.step(0, Input::Request { token: 999, from, request: Request::State { claim, list: false } });
    while net.stands()[0] != Serving {
        if !deliver(&mut net, |_, _| true) {
            net.now += LOOK;
            (0..3).for_each(|i| net.look(i));
        }
    }
    assert!(net.nodes[0].ledger.body(at).is_none(), "it opened with an item that is finished");
}

/// A mirror that holds nothing has nothing to give: a primary with its log does not wait for it.
#[test]
fn an_empty_mirror_is_not_waited_for() {
    let mut net = Net::new(&[Part::Primary, Part::Mirror], |_, c| c.start_empty = true);
    net.nodes[1].gone = true;
    net.run(2);
    (0..5).for_each(|_| {
        net.put(0, 1);
    });
    net.reopen(0, Part::Primary, None, |_| {});
    net.nodes[1].gone = false;
    net.carries = Box::new(|_, _, r| matches!(r, Request::State { .. })); // and its pass gets nowhere
    net.now += LOOK;
    net.look(0);
    net.drain();
    assert_eq!((net.stands()[0], net.nodes[1].ledger.live_len()), (Serving, 0));
}

/// A mirror that is far behind takes page after page, and gives nothing. That is no progress for the one that waits.
#[test]
fn what_a_mirror_takes_does_not_keep_the_doors_shut() {
    let mut net = Net::new(&[Part::Primary, Part::Mirror], |_, c| {
        c.start_empty = true;
        c.limits = Limits::new(1, 1024);
    });
    net.run(1);
    net.put(0, 1);
    net.run(4);
    net.nodes[1].gone = true;
    for _ in 0..60 {
        net.put(0, 1);
    }
    net.reopen(0, Part::Primary, None, |_| {});
    net.nodes[1].gone = false;
    net.page_ms = LOOK;
    let start = net.now;
    net.look(0);
    while net.stands()[0] != Serving {
        if !deliver(&mut net, |_, _| true) {
            net.now += 1;
        } else {
            net.now += LOOK / 2;
        }
        if (net.now - start) % LOOK < LOOK / 2 {
            net.look(0);
        }
        assert!(net.now - start < 40 * LOOK);
    }
    assert!(net.now - start <= (FILL_LOOKS + 2) * LOOK, "{} ms", net.now - start);
}

/// It gives, and goes on giving. An empty store waits for all of it; one with a history opens when the total limit is over.
#[test]
fn a_store_with_a_history_opens_after_the_total_limit() {
    for empty in [true, false] {
        let mut net = Net::new(&[Part::Primary, Part::Mirror], |_, c| {
            c.start_empty = true;
            c.limits = Limits::new(1, 1024);
        });
        net.run(1);
        let first = net.put(0, 1);
        (0..FILL_TOTAL_LOOKS + 20).for_each(|_| {
            net.put(0, 1);
        });
        net.run(4);
        assert!(net.equal());
        let body = net.nodes[0].ledger.body(first).unwrap().clone();
        net.nodes[0].ledger = Ledger::new();
        if !empty {
            let _ = net.nodes[0].ledger.apply(Change::Live { at: first, body });
        }
        net.reopen(0, Part::Primary, None, |c| c.start_empty = false);
        let start = net.now;
        while net.stands()[0] != Serving {
            net.now += LOOK;
            (0..2).for_each(|i| net.look(i));
            // one exchange a look
            for _ in 0..3 {
                deliver(&mut net, |_, _| true);
            }
            assert!(net.now - start < 1000 * LOOK);
        }
        let limits = net.status(0).counters.fill_limit_reached;
        assert_eq!((limits, net.equal()), if empty { (0, true) } else { (1, false) }, "empty {empty}, after {} looks", (net.now - start) / LOOK);
    }
}

/// A message of an earlier life comes late: what is known of the present one stays.
#[test]
fn a_late_message_of_an_earlier_life_changes_nothing() {
    let mut net = Net::new(&[Part::Primary, Part::Mirror], |_, c| c.start_empty = true);
    net.run(1);
    let at = net.put(0, 1);
    net.run(4);
    let early = net.here(1, |m, h| m.claim(h));
    let early = Claim { stand: Filling, empty: true, term: Some(Term::for_test(1, None, 1)), ..early };
    let old = net.nodes[0].ledger.clone();
    net.finish(0, at);
    net.drain();
    net.nodes[0].ledger = old;
    net.reopen(0, Part::Primary, None, |_| {});
    net.carries = Box::new(|from, _, _| from == 0);
    net.now += LOOK;
    net.look(0);
    net.drain();
    assert_eq!(net.stands()[0], Filling);
    let from = net.nodes[1].id.clone();
    net.step(0, Input::Request { token: 999, from: from.clone(), request: Request::State { claim: early, list: false } });
    assert_eq!(net.status(0).waiting_for, [from], "it is a mirror, and still missing");
    net.carries = Box::new(|_, _, _| true);
    net.run(4);
    assert_eq!((net.stands()[0], net.nodes[0].ledger.body(at).is_none()), (Serving, true));
}

/// A node without a log comes back with its clock set back, so its new term is a lower one. A message with it is refused, as one of an
/// earlier life would be. But it writes its advertisement again, and that no life does that is over: from then on it is believed.
#[test]
fn a_node_whose_clock_was_set_back_is_believed_once_it_writes_again() {
    let mut net = Net::new(&[Part::Primary, Part::Mirror], |_, c| c.start_empty = true);
    net.run(4);
    let lower = Claim { term: Some(Term::for_test(1, None, 1)), ..net.here(1, |m, h| m.claim(h)) };
    net.says.insert(1, lower.clone());
    net.carries = Box::new(|_, _, _| false);
    net.run(1);
    assert_eq!(net.nodes[0].machine.sees().len(), 0, "an old one, for all it knows");
    net.run(1);
    assert_eq!(net.nodes[0].machine.sees().len(), 1);
    // and its messages count too
    let from = net.nodes[1].id.clone();
    net.step(0, Input::Request { token: 999, from, request: Request::State { claim: Claim { held: 77, ..lower }, list: false } });
    assert_eq!(net.nodes[0].machine.sees()[0].1.held, 77);
    // one that is there and is not written again stays refused, until the higher one is forgotten
    let mut net = Net::new(&[Part::Primary, Part::Mirror], |_, c| c.start_empty = true);
    net.run(4);
    let lower = Claim { term: Some(Term::for_test(1, None, 1)), ..net.here(1, |m, h| m.claim(h)) };
    let id = net.nodes[1].id.clone();
    for look in 1..=SILENT_LOOKS + 1 {
        net.now += LOOK;
        net.step(0, Input::Look(Look { others: vec![(id.clone(), lower.clone(), 7)], heard: true, alone: false, settle_ms: 2 * LOOK, sees_itself: true, ahead_of: None }));
        net.queue.clear();
        assert_eq!(net.nodes[0].machine.sees().len(), usize::from(look > SILENT_LOOKS), "look {look}");
    }
}

/// What tells a life that goes on from one that is over is its advertisement, written again: never a message. Old messages may be
/// repeated as often as anybody likes.
#[test]
fn old_messages_in_a_row_are_no_life_that_goes_on() {
    let mut net = Net::new(&[Part::Primary, Part::Mirror], |_, c| c.start_empty = true);
    net.run(4);
    let (from, present) = (net.nodes[0].id.clone(), net.nodes[0].ids.term());
    for held in 1..=5 {
        let old = Claim { stand: Filling, term: Some(Term::for_test(1, None, 1)), held, ..net.here(0, |m, h| m.claim(h)) };
        net.step(1, Input::Request { token: 900 + held, from: from.clone(), request: Request::State { claim: old, list: false } });
        let sees = net.nodes[1].machine.sees();
        assert_eq!((sees[0].1.stand, sees[0].1.term), (Serving, Some(present)), "message {held}");
        net.run(1);
    }
    assert_eq!((net.stands(), net.status(1).follows), (vec![Serving, Mirrors], Some(from)));
}

/// Two advertisements of a life that is over arrive late, one after the other, and the second looks like that life writing again.
/// Beside the present life, which writes at each look, they change nothing. Where that one misses its turn they are believed, until
/// it writes: at that very look its higher term counts again.
#[test]
fn old_advertisements_in_a_row_deceive_until_the_present_life_writes() {
    for (misses, deceived) in [(false, vec![false; 5]), (true, vec![false, false, true, false, false])] {
        let mut net = Net::new(&[Part::Primary, Part::Mirror], |_, c| c.start_empty = true);
        net.run(4);
        let (other, me) = (net.nodes[0].id.clone(), net.nodes[1].id.clone());
        let (now, term) = (net.here(0, |m, h| m.claim(h)), net.nodes[1].ids.term());
        let old = Claim { stand: Filling, term: Some(Term::for_test(1, None, 1)), ..now.clone() };
        let mut sight = Sight::new(me.clone(), LOOK);
        let mut seen = Vec::new();
        for look in 0..5u64 {
            net.now += LOOK;
            // the present life misses its turn at the second look and the third
            let stamp = if misses && (1..=2).contains(&look) { 1_000 } else { 1_000 + look };
            let mut adverts = vec![Advert { node: me.clone(), stamp: look, claim: net.here(1, |m, h| m.claim(h)) }, Advert { node: other.clone(), stamp, claim: now.clone() }];
            if look >= 1 {
                adverts.push(Advert { node: other.clone(), stamp: 10 + look.min(2), claim: old.clone() });
            }
            let input = sight.look(adverts, Some(term), false, 2 * LOOK, net.now);
            net.step(1, Input::Look(input));
            net.queue.clear();
            seen.push(net.nodes[1].machine.sees().iter().any(|(n, c)| *n == other && c.term == old.term));
        }
        assert_eq!(seen, deceived, "the present life misses its turn: {misses}");
    }
}

// ── a store that stops ──

/// A primary and two mirrors that hold the same.
fn three() -> Net {
    let mut net = Net::new(&[Part::Primary, Part::Mirror, Part::Mirror], |_, c| c.start_empty = true);
    net.run(1);
    for _ in 0..5 {
        net.put(0, 1);
    }
    net.run(5);
    assert!(net.equal() && net.stands() == [Serving, Mirrors, Mirrors]);
    net
}

/// The best mirror serves without a look, with the lease that runs and without what was finished last; the other follows it.
#[test]
fn a_primary_that_stops_hands_the_role_over_in_messages() {
    let mut net = three();
    let items: Vec<ItemRef> = net.nodes[0].ledger.live().map(|(t, _)| t.at).collect();
    net.grant(0, items[0], 900_000);
    net.finish(0, items[1]);
    let before = net.now;
    net.step(0, Input::Stop);
    net.drain();
    assert!(net.nodes[0].machine.has_left());
    let mut stands = net.stands()[1..].to_vec();
    stands.sort_by_key(|s| *s != Serving);
    assert_eq!((stands, net.now - before), (vec![Serving, Mirrors], 0));
    let heir = net.stands().iter().rposition(|s| *s == Serving).unwrap();
    assert!(net.nodes[heir].leases.0.contains_key(&items[0]) && net.nodes[heir].ledger.body(items[1]).is_none());
    let (heir, other) = (net.nodes[heir].id.clone(), 3 - heir);
    assert_eq!((net.status(other).follows, net.nodes[other].leases.0.contains_key(&items[0])), (Some(heir), true));
    // its advertisement is still about for a look, and misleads nobody
    net.look(1);
    net.look(2);
    net.drain();
    assert_eq!(net.stands()[1..].iter().filter(|s| **s == Serving).count(), 1);
}

/// Something that was finished got to neither mirror. Then nobody is asked, and they wait as after a death: it may be back.
#[test]
fn one_that_stops_asks_nobody_who_lacks_something() {
    let mut net = three();
    net.carries = Box::new(|_, _, r| !matches!(r, Request::Values { changes, .. } if !changes.is_empty()));
    let at = net.nodes[0].ledger.live().next().unwrap().0.at;
    net.finish(0, at);
    net.step(0, Input::Stop);
    for _ in 0..4 {
        net.drain();
        net.now += STOP_WAITS_MS;
        net.look(0);
    }
    net.drain();
    assert!(net.nodes[0].machine.has_left());
    assert_eq!(net.sent.iter().filter(|s| s.2 == "serve").count(), 0);
    net.nodes[0].gone = true;
    net.run(1);
    assert_eq!(net.stands()[1..], [Mirrors, Mirrors]);
    net.run(4);
    assert_eq!(net.stands()[1..].iter().filter(|s| **s == Serving).count(), 1);
}

/// The one that is asked first stops too: it says no, and the other one is asked.
#[test]
fn an_heir_that_stops_itself_says_no() {
    for stops in [1, 2] {
        let mut net = three();
        net.step(stops, Input::Stop);
        net.drain();
        assert!(net.nodes[stops].machine.has_left(), "a mirror has nothing to say");
        net.step(0, Input::Stop);
        net.drain();
        assert_eq!((net.stands()[stops], net.stands()[3 - stops]), (Mirrors, Serving));
    }
    // both mirrors stop: nobody serves, and nothing goes on for ever
    let mut net = three();
    for i in [1, 2, 0] {
        net.step(i, Input::Stop);
    }
    net.drain();
    net.run(5);
    assert_eq!((net.stands(), net.nodes[0].machine.has_left()), (vec![Serving, Mirrors, Mirrors], true));
}

/// It is told to stop while it fills, and then the last answer comes. It does not open for the moment that it is still there.
#[test]
fn one_that_stops_while_it_fills_does_not_open() {
    let mut net = Net::new(&[Part::Primary, Part::Mirror], |_, c| c.start_empty = true);
    net.run(1);
    net.put(0, 1);
    net.run(4);
    net.reopen(0, Part::Primary, None, |_| {});
    let term = net.nodes[0].ids.term();
    net.now += LOOK;
    net.look(0);
    while !net.queue.iter().any(|q| q.0 == 0 && matches!(q.3, Request::State { .. })) || claim(&net, 1).ended != Some(term) {
        assert!(deliver(&mut net, |_, _| true), "{:?}", net.stands());
    }
    assert_eq!(net.stands()[0], Filling);
    net.step(0, Input::Stop);
    net.drain();
    net.run(3);
    assert!(net.nodes[0].machine.has_left() && net.stands()[0] == Filling);
    net.nodes[0].gone = true;
    net.run(6);
    assert_eq!(net.stands()[1], Serving);
}

/// Whether one that does not answer serves by now, nobody knows. No other is asked, or there might be two.
#[test]
fn an_heir_that_does_not_answer_has_no_second() {
    let mut net = three();
    net.carries = Box::new(|_, _, r| !matches!(r, Request::Leaves { you: true, .. }));
    net.step(0, Input::Stop);
    net.drain();
    assert_eq!(net.sent.iter().filter(|s| s.2 == "serve").count(), 1);
    assert!(net.nodes[0].machine.has_left() && net.stands()[1..] == [Mirrors, Mirrors]);
    net.nodes[0].gone = true;
    net.run(5);
    assert_eq!(net.stands()[1..].iter().filter(|s| **s == Serving).count(), 1, "as after a death");
}

/// The last message comes twice, and once more when that node is back in another life.
#[test]
fn the_last_message_counts_once_and_for_its_life() {
    let mut net = Net::new(&[Part::Primary, Part::Mirror], |_, c| c.start_empty = true);
    net.run(1);
    net.put(0, 1);
    net.run(4);
    let (old, from) = (net.nodes[0].ids.term(), net.nodes[0].id.clone());
    let leaves = || Request::Leaves { of: old, you: true };
    for token in [901, 902] {
        let answer = net.step(1, Input::Request { token, from: from.clone(), request: leaves() }).pop();
        assert!(matches!(answer, Some(Reply::State { .. })), "{answer:?}");
    }
    assert_eq!((net.stands()[1], net.status(1).counters.promoted), (Serving, 1));
    // the other one is back, takes over from this one, and this one follows it
    net.reopen(0, Part::Primary, None, |_| {});
    net.run(4);
    net.nodes[1].gone = true;
    net.run(10);
    net.reopen(1, Part::Mirror, None, |_| {});
    net.nodes[1].gone = false;
    net.run(5);
    assert_eq!(net.stands(), [Serving, Mirrors]);
    let answer = net.step(1, Input::Request { token: 903, from, request: leaves() }).pop();
    assert!(matches!(answer, Some(Reply::No(_))), "{answer:?}");
    assert_eq!(net.nodes[1].machine.sees().first().map(|s| s.1.stand), Some(Serving), "the present life is in sight as before");
    net.run(1);
    assert_eq!((net.stands(), net.status(1).counters.promoted), (vec![Serving, Mirrors], 0));
}

/// Beside another that serves, one that stops asks nobody, though a mirror holds all of it: the mirrors follow that other one.
#[test]
fn of_two_that_serve_one_that_stops_asks_nobody() {
    let mut net = three();
    let serves = Claim { stand: Serving, follows: None, ended: None, ..claim(&net, 1) };
    net.says.insert(1, serves);
    net.look(0);
    net.drain();
    net.sent.clear();
    net.step(0, Input::Stop);
    net.drain();
    let sent: Vec<&str> = net.sent.iter().map(|s| s.2).filter(|k| ["serve", "leaves"].contains(k)).collect();
    assert_eq!((sent, net.nodes[0].machine.has_left()), (vec!["leaves", "leaves"], true));
}

/// The other mirror hears of the heir before it hears that its primary leaves, and takes its word for nothing as long as it follows
/// that one. With the last message it follows the heir at once, which waits for it.
#[test]
fn a_mirror_that_hears_the_last_message_late_follows_the_heir_at_once() {
    let mut net = three();
    net.step(0, Input::Stop);
    let late = net.queue.iter().position(|q| matches!(q.3, Request::Leaves { you: false, .. })).expect("one is only told");
    let (from, to, call, request, _) = net.queue.remove(late).unwrap();
    net.drain();
    let heir = 3 - to;
    assert_eq!((net.stands()[heir], net.stands()[to]), (Filling, Mirrors), "it may know more, and is waited for");
    let who = net.nodes[from].id.clone();
    let reply = net.step(to, Input::Request { token: call, from: who, request }).pop();
    net.step(from, Input::Reply { call, reply });
    net.drain();
    assert_eq!((net.stands()[heir], net.status(to).follows), (Serving, Some(net.nodes[heir].id.clone())));
}

/// What is meant as a time does not shrink with the look. What counts advertisements that were missed does.
#[test]
fn a_shorter_look_shortens_no_time() {
    for look_ms in [2_000, 3_000, 10_000] {
        let mut net = Net::new(&[Part::Primary, Part::Mirror], |_, c| {
            c.start_empty = true;
            c.look_ms = look_ms;
        });
        // how long, and how many looks: a message that is lost takes its time here
        let run = |net: &mut Net, until: &dyn Fn(&Net) -> bool, who: &[usize]| {
            let (start, mut looks) = (net.now, 0);
            while !until(net) {
                looks += 1;
                net.now += look_ms;
                who.iter().for_each(|i| net.look(*i));
                net.drain();
                assert!(net.now - start < 1_000_000);
            }
            (net.now - start, looks)
        };
        run(&mut net, &|n| n.stands()[0] == Serving, &[0, 1]);
        net.put(0, 1);
        run(&mut net, &|n| n.equal(), &[0, 1]);
        run(&mut net, &|n| n.status(0).waiting_for.is_empty(), &[0, 1]);
        // the primary comes back, and its mirror advertises and does not answer
        net.reopen(0, Part::Primary, None, |c| c.look_ms = look_ms);
        let mirror = Claim { ended: None, ..net.here(1, |m, h| m.claim(h)) };
        net.says.insert(1, mirror);
        net.carries = Box::new(|_, _, _| false);
        let (filled, _) = run(&mut net, &|n| n.stands()[0] == Serving, &[0]);
        assert!((FILL_MS..FILL_MS + 3 * look_ms + 20_000).contains(&filled), "a look of {look_ms}: {filled} ms");
        // and a mirror that sees nobody takes over after so many looks
        net.says.clear();
        net.carries = Box::new(|_, _, _| true);
        run(&mut net, &|n| n.status(0).waiting_for.is_empty() && n.equal(), &[0, 1]);
        net.nodes[0].gone = true;
        let (_, gone) = run(&mut net, &|n| n.stands()[1] == Serving, &[1]);
        assert_eq!(gone, GONE_LOOKS);
    }
}

/// One step of node 0 alone; what it asks is answered by hand.
fn step_alone(net: &mut Net, mut input: Input<Blob>) -> Vec<Effect<Blob>> {
    loop {
        let n = &mut net.nodes[0];
        let here = Here { ledger: &n.ledger, ids: &n.ids, leases: &n.leases, log_accepts: true, incomplete: false, now_ms: net.now, wall_ms: WALL };
        let out = n.machine.step(&here, input);
        if !out.iter().any(|e| matches!(e, Effect::NewTerm)) {
            return out;
        }
        net.draw(0);
        input = Input::Drawn;
    }
}

/// Two questions are under way to the mirror: the later has the answer that its pass is over, the earlier then that it is not. Whose answer is
/// the newer is not known, so the next look opens nothing, and asks again.
#[test]
fn a_no_to_an_earlier_question_takes_the_yes_back() {
    for no_comes in [false, true] {
        let mut net = Net::new(&[Part::Auto, Part::Mirror], |_, _| {});
        let at = ItemRef { id: net.nodes[0].ids.issue().unwrap(), hop: 0 };
        let _ = net.nodes[0].ledger.apply(Change::Live { at, body: Blob(1) });
        let [me, mirror] = [0, 1].map(|i| net.nodes[i].id.clone());
        let over = |net: &Net| Claim { stand: Mirrors, term: Some(net.nodes[1].ids.term()), follows: Some(me.clone()), ended: Some(net.nodes[0].ids.term()), logged: false, whole: true, accepts: true, empty: false, held: 1, ..Claim::opening(false) };
        let look = |net: &mut Net| {
            net.now += LOOK;
            let look = Look { others: vec![(mirror.clone(), over(net), 1)], heard: true, alone: false, settle_ms: 1, sees_itself: true, ahead_of: None };
            let out = step_alone(net, Input::Look(look));
            out.iter().rev().find_map(|e| if let Effect::Send { call, to, .. } = e { (*to == mirror).then_some(*call) } else { None }).filter(|_| net.stands()[0] == Filling)
        };
        let earlier = (0..40).find_map(|_| look(&mut net)).expect("it fills, and asks for the last yes");
        let later = look(&mut net).expect("no answer came, so it asks again");
        let (yes, no) = (over(&net), Claim { ended: None, ..over(&net) });
        step_alone(&mut net, Input::Reply { call: later, reply: Some(Reply::State { claim: yes, list: None }) });
        if no_comes {
            step_alone(&mut net, Input::Reply { call: earlier, reply: Some(Reply::State { claim: no, list: None }) });
        }
        let again = look(&mut net);
        assert_eq!((net.stands()[0], again.is_some()), if no_comes { (Filling, true) } else { (Serving, false) });
    }
}

/// A store that fills has asked its mirror for the last "yes", and hears meanwhile that another serves, one that stands after it. It does
/// not open beside that one when the answer comes: it looks again, and follows.
#[test]
fn one_that_hears_of_a_primary_before_the_last_answer_does_not_open_beside_it() {
    for (empty, better) in [(true, false), (false, false), (true, true)] {
        let mut net = Net::new(&[Part::Auto, Part::Mirror, Part::Auto], |_, _| {});
        let at = ItemRef { id: net.nodes[0].ids.issue().unwrap(), hop: 0 };
        let _ = net.nodes[0].ledger.apply(Change::Live { at, body: Blob(1) });
        let [me, mirror, other] = [0, 1, 2].map(|i| net.nodes[i].id.clone());
        let other_term = net.nodes[2].ids.term();
        let holds = |stand: Stand, term: Term| Claim { stand, term: Some(term), logged: false, whole: true, accepts: true, empty: false, held: 1, ..Claim::opening(false) };
        let mirrors = |net: &Net| Claim { follows: Some(me.clone()), ended: Some(net.nodes[0].ids.term()), ..holds(Mirrors, net.nodes[1].ids.term()) };
        let call = |out: &[Effect<Blob>]| out.iter().rev().find_map(|e| if let Effect::Send { call, to, .. } = e { (*to == mirror).then_some(*call) } else { None });
        let mut asked = None;
        for _ in 0..40 {
            net.now += LOOK;
            let look = Look { others: vec![(mirror.clone(), mirrors(&net), 1)], heard: true, alone: false, settle_ms: 1, sees_itself: true, ahead_of: None };
            asked = call(&step_alone(&mut net, Input::Look(look))).filter(|_| net.stands()[0] == Filling);
            if asked.is_some() {
                break;
            }
        }
        let asked = asked.expect("it fills, and asks for the last yes");
        // ranked after node 0 by the ring, or because it holds nothing
        let claim = if better { Claim { configured: true, ..holds(Serving, other_term) } } else { Claim { empty, held: u64::from(!empty), ..holds(Serving, other_term) } };
        step_alone(&mut net, Input::Request { token: 1, from: other.clone(), request: Request::State { claim: claim.clone(), list: false } });
        let yes = Some(Reply::State { claim: mirrors(&net), list: None });
        let out = step_alone(&mut net, Input::Reply { call: asked, reply: yes });
        assert_eq!(out.iter().any(|e| matches!(e, Effect::Look)), !better, "it asks for a look, unless it follows already");
        assert_ne!(net.stands()[0], Serving, "empty {empty}, before it {better}");
        net.now += LOOK;
        let look = Look { others: vec![(mirror.clone(), mirrors(&net), 2), (other.clone(), claim, 1)], heard: true, alone: false, settle_ms: 1, sees_itself: true, ahead_of: None };
        step_alone(&mut net, Input::Look(look));
        assert_eq!(net.stands()[0], Mirrors);
    }
}

// ── a primary that slept ──

/// Either clock is enough. The steady one stands still while the machine sleeps, and the wall clock may be set back meanwhile.
#[test]
fn one_clock_is_enough_to_say_that_a_look_is_late() {
    for (steady, wall, late) in [(5, 5, true), (0, 5, true), (5, 0, true), (1, 1, false), (0, -5, false)] {
        let mut net = three();
        net.now += steady * LOOK;
        net.slept = (wall - steady as i64) * LOOK as i64;
        net.look(0);
        assert_eq!(net.stands()[0] != Serving, late, "{steady} looks by the steady clock, {wall} by the wall");
    }
}

/// It wakes after more than an advertisement counts. Its mirror serves by now, or has heard of it: before it hands out again it asks.
#[test]
fn a_primary_that_wakes_late_asks_before_it_goes_on() {
    for taken_over in [false, true] {
        for by_the_wall in [false, true] {
            let mut net = three();
            let at = net.nodes[0].ledger.live().next().unwrap().0.at;
            if taken_over {
                (net.nodes[0].gone, net.asleep) = (true, true);
                net.now += 2 * LOOK; // until its advertisement lapses
                while !net.stands()[1..].contains(&Serving) {
                    net.now += LOOK;
                    net.look(1);
                    net.look(2);
                    net.drain();
                }
                let other = net.stands().iter().rposition(|s| *s == Serving).unwrap();
                net.finish(other, at);
                net.drain();
                net.nodes[0].gone = false;
            } else {
                net.now += 5 * LOOK;
            }
            if by_the_wall {
                // the machine slept, and its steady clock with it
                net.slept = 5 * LOOK as i64;
            }
            net.look(0);
            assert!(net.stands()[0] != Serving, "taken over {taken_over}, by the wall {by_the_wall}");
            net.drain();
            if taken_over {
                net.run(2);
                assert_eq!((net.stands()[0], net.nodes[0].ledger.body(at).is_none()), (Mirrors, true));
            } else {
                assert_eq!(net.stands()[0], Serving, "its mirrors had nothing new, and it took their messages and no look");
            }
        }
    }
}

/// Alone it has nobody to ask, and a look that is a little late is nothing.
#[test]
fn one_that_wakes_alone_or_a_little_late_goes_on() {
    let mut net = three();
    net.now += LAPSE_LOOKS * LOOK;
    net.look(0);
    assert_eq!(net.stands()[0], Serving);
    let mut net = Net::new(&[Part::Primary], |_, c| c.start_empty = true);
    net.alone = true;
    net.run(3);
    net.put(0, 1);
    net.now += 50 * LOOK;
    net.look(0);
    assert_eq!(net.stands()[0], Serving);
}

/// The count of a node's writings never falls, also when what an earlier life wrote is removed.
#[test]
fn a_node_has_written_as_often_as_it_has() {
    let net = three();
    let (me, other) = (net.nodes[0].id.clone(), net.nodes[1].id.clone());
    let (new, old) = (claim(&net, 1), Claim { term: Some(Term::for_test(1, None, 1)), ..claim(&net, 1) });
    let mut sight = Sight::new(me, LOOK);
    let (mut now, mut last) = (0, 0);
    let mut look = |adverts: Vec<(u64, &Claim)>| {
        now += LOOK;
        let adverts = adverts.into_iter().map(|(stamp, c)| Advert { node: other.clone(), stamp, claim: c.clone() }).collect();
        let writes = sight.look(adverts, None, false, 2 * LOOK, now).others[0].2;
        assert!(writes >= last, "{writes} after {last}");
        last = writes;
    };
    (1..8).for_each(|k| look(vec![(k, &old)]));
    look(vec![(8, &old), (9, &new)]);
    look(vec![(10, &new)]);
    look(vec![(11, &new)]);
}

