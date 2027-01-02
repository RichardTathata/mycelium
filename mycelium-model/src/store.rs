//! **The roles of a companion's stores** (`mycelium::item_ledger`; issues #1176 and #1181): two or three nodes of one
//! namespace, which of them serves, and what each holds.
//!
//! An item keeps its id when it advances and its hop goes up by one. For each id a store holds one value, and merging two
//! stores takes the larger: `unknown < live@0 < done@0 < live@1 < done@1 …`; two contents at one hop are ordered by content.
//! A store that is opened without history fills from its mirrors before it serves.
//!
//! **The network is the worst there is.** Every value any node ever held may reach any node at any time, any number of times
//! ([`Action::Late`]), and every step may be put off for ever. So loss, delay, reordering, duplication, a refused append, a
//! cut pass and a request that arrives in another life need no budget. Views go blind as often as they like, and time limits
//! may run out at any moment. Only crashes are counted.
//!
//! `mycelium-model/tests/store.rs` pins the state counts of a few configurations and shows that each rule, taken out
//! ([`Fault`]), breaks a property. The whole list is `store-scope.txt`, run by the binary `store`.

use stateright::*;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

pub const fn live(h: u8, v: u8) -> u8 {
    3 * h + 1 + v
}
pub const fn done(h: u8) -> u8 {
    3 * h + 3
}
pub fn is_live(x: u8) -> bool {
    !x.is_multiple_of(3)
}
pub fn hop(x: u8) -> u8 {
    (x - 1) / 3
}
pub const K: usize = 3;
pub const N: usize = 3;
pub const NOBODY: u8 = 9;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Role {
    Down,
    Opening,
    Candidate,
    Follow,
    Fill,
    Serve,
}
use Role::*;
/// What one node believes of another: its role, whether it holds nothing, whether its log refuses, and whether its log was
/// damaged.
pub type View = Option<(Role, bool, bool, bool)>;
/// The same of itself, without the role.
type Told = (bool, bool, bool);
/// lease: 0 none, 1 granted here or taken over, 2 granted here and passed on. `ended`: the primary whose present life
/// this mirror's pass has ended with.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Node {
    pub role: Role,
    pub conf: bool,
    /// Set up as a mirror: it follows from the start, and takes the role only when it sees nobody.
    pub second: bool,
    pub sick: bool,
    /// Its clock is ahead, and another that could serve may not see it ([`StoreModel::ahead`]).
    pub ahead: bool,
    pub hung: bool,
    pub x: [u8; K],
    pub lease: [u8; K],
    pub view: [View; N],
    pub ended: u8,
    pub hurt: bool,
    /// The nodes with which this mirror has ended a pass in which it took in all they held (a bit each): with their present
    /// life, and with an earlier one.
    pub full: u8,
    pub knew: u8,
    pub walk: Walk,
    /// With `stale`: what this node has advertised so far, a bit for each role, held and empty.
    pub was: u32,
}
/// The pass a primary makes while it still serves, in the steps of its messages: 1 asked, 2 answered, 3 sending, 4 over.
/// `had`: what it held when it asked. `wire`: what the message under way carries. `want`: what the other asked for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Walk {
    pub to: u8,
    pub stage: u8,
    pub had: [u8; K],
    pub wire: [u8; K],
    pub want: u8,
}
impl Node {
    pub fn empty(&self) -> bool {
        self.x == [0; K]
    }
    fn told(&self) -> Told {
        (self.empty(), !self.takes_work(), self.hurt)
    }
    fn takes_work(&self) -> bool {
        !self.sick && !self.ahead
    }
    /// It lost nothing and holds something.
    fn sound(&self) -> bool {
        !self.hurt && !self.empty()
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct State {
    pub n: Vec<Node>,
    pub ever: [u16; K],
    pub crash: u8,
    pub bad: u16,
}
pub const LOST: u16 = 1;
pub const DOWN: u16 = 2;
pub const FALSE: u16 = 4;
pub const GRANT: u16 = 8;
pub const HIDE: u16 = 16;
pub const YIELD: u16 = 32;
pub const HASTE: u16 = 64;
pub const TWICE: u16 = 128;
pub const CLIFF: u16 = 256;
pub const GUESS: u16 = 512;
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Action {
    // the outside
    Put(u8, u8),
    Clone_(u8, u8),
    Take(u8, u8),
    Finish(u8, u8),
    Advance(u8, u8, u8),
    Expire(u8),
    Late(u8, u8, u8),
    Blind(u8, u8),
    /// An advertisement of an earlier moment arrives, or is still there: a role, and whether it held nothing.
    Stale(u8, u8, u8),
    /// A mirror takes its "ended" back: it has turned to another store and back, or begins again.
    Forget(u8),
    /// The "yes, I serve" that a primary acts on is of an earlier moment: who said it has left its view since, or stopped, or
    /// its log has begun to refuse.
    LateYes(u8, u8),
    /// A store with a damaged log had taken in all that one held which served then, and does not now.
    LateEnd(u8),
    /// With `lands`: a caller's write is done. It may have begun when the node still served.
    Land(u8, u8, u8),
    /// A mirror takes the role though a better one is there: it does not see it.
    Rash(u8),
    /// A node whose log refuses leaves the role to another. Whom it sees that could take it, a view does not keep for each role; to
    /// leave is safe at any time, so it may.
    Lean(u8),
    /// With `wakes`: a node that serves looks after a long time. It fills, in the same life: passes that have ended count on.
    Woke(u8),
    /// A primary whose log refuses steps down for a mirror that is gone since, or whose advertisement was of an earlier
    /// moment.
    LateStep(u8),
    /// A mirror that has not taken in the primary it followed fills before it serves: it waits for that one, or for the other
    /// mirrors. A mirror's view has neither here, so the model allows this at any time. A candidate waits
    /// for a damaged one likewise, or for another candidate that has a history.
    Wait(u8),
    Sick(u8),
    Hang(u8),
    Wake(u8),
    Crash(u8, [u8; K]),
    // the protocol
    Restart(u8),
    Opened(u8),
    Cure(u8),
    See(u8, u8),
    Elect(u8),
    Join(u8),
    Promote(u8),
    GiveWay(u8, u8),
    /// A primary whose log refuses stops serving: a mirror that has taken in all it holds, and whose log accepts, takes the
    /// role.
    StepDown(u8),
    Fall(u8),
    Filled(u8),
    Limit(u8),
    Pull(u8, u8, u8),
    Push(u8, u8, u8),
    End(u8, u8),
    /// A mirror has taken in all that this primary holds, though the primary's log may refuse what the mirror holds.
    Full(u8, u8),
    /// A store with a damaged log holds all that the one holds which serves: it is as good as that one.
    Mend(u8, u8),
    Silence(u8),
    Ask(u8, u8),
    Answer(u8),
    Read(u8),
    Sent(u8),
}
pub fn outside(a: &Action) -> bool {
    matches!(
        a,
        Action::Put(..)
            | Action::Clone_(..)
            | Action::Take(..)
            | Action::Finish(..)
            | Action::Advance(..)
            | Action::Expire(_)
            | Action::Late(..)
            | Action::Blind(..)
            | Action::Stale(..)
            | Action::Forget(_)
            | Action::LateYes(..)
            | Action::LateEnd(_)
            | Action::Land(..)
            | Action::Rash(_)
            | Action::Lean(_)
            | Action::Woke(_)
            | Action::LateStep(_)
            | Action::Wait(_)
            | Action::Sick(_)
            | Action::Hang(_)
            | Action::Wake(_)
            | Action::Crash(..)
    )
}
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Fault {
    None,
    DoneTop,
    HopUp,
    HopDown,
    Lww,
    KeepOwn,
    NoPush,
    NoPull,
    Absence,
    Superseded,
    OkRefused,
    LeaseNewOnly,
    NoLease,
    NoRank,
    AckAny,
    ConfStays,
    NoFill,
    NoLimit,
    ElectEmpty,
    YieldEmpty,
    EndedOld,
    PassedOld,
    StopFirst,
    SentAsAsked,
    HurtServes,
    OpeningUnseen,
    Resume,
    Silent,
    Hold,
    StepTwoOnly,
    ConfDeaf,
    OldLife,
    SickStays,
    AnyMirror,
    WholeWaits,
    LandKeeps,
    OldLog,
    AheadStays,
}
pub const FAULTS: [(&str, Fault); 37] = [
    ("donetop", Fault::DoneTop),
    ("hopup", Fault::HopUp),
    ("hopdown", Fault::HopDown),
    ("lww", Fault::Lww),
    ("keepown", Fault::KeepOwn),
    ("nopush", Fault::NoPush),
    ("nopull", Fault::NoPull),
    ("absence", Fault::Absence),
    ("superseded", Fault::Superseded),
    ("okrefused", Fault::OkRefused),
    ("leasenewonly", Fault::LeaseNewOnly),
    ("nolease", Fault::NoLease),
    ("norank", Fault::NoRank),
    ("ackany", Fault::AckAny),
    ("confstays", Fault::ConfStays),
    ("nofill", Fault::NoFill),
    ("nolimit", Fault::NoLimit),
    ("electempty", Fault::ElectEmpty),
    ("yieldempty", Fault::YieldEmpty),
    ("endedold", Fault::EndedOld),
    ("passedold", Fault::PassedOld),
    ("stopfirst", Fault::StopFirst),
    ("sentasasked", Fault::SentAsAsked),
    ("hurtserves", Fault::HurtServes),
    ("openingunseen", Fault::OpeningUnseen),
    ("resume", Fault::Resume),
    ("silent", Fault::Silent),
    ("hold", Fault::Hold),
    ("nogiveway", Fault::StepTwoOnly),
    ("confdeaf", Fault::ConfDeaf),
    ("oldlife", Fault::OldLife),
    ("sickstays", Fault::SickStays),
    ("anymirror", Fault::AnyMirror),
    ("wholewaits", Fault::WholeWaits),
    ("landkeeps", Fault::LandKeeps),
    ("oldlog", Fault::OldLog),
    ("aheadstays", Fault::AheadStays),
];
#[derive(Clone)]
pub struct StoreModel {
    pub init: State,
    pub items: usize,
    pub hops: u8,
    pub log: Vec<char>,
    pub m: Fault,
    pub sick: bool,
    pub clone: bool,
    pub late: bool,
    pub blind: bool,
    pub stale: bool,
    pub hang: bool,
    /// A log that refuses does so for good.
    pub forgood: bool,
    pub work: bool,
    pub takes: bool,
    pub two: bool,
    pub calm: bool,
    pub puts: bool,
    pub walk: bool,
    /// A caller's write may land after the doors were shut.
    pub lands: bool,
    /// A node that serves may have slept: it asks its mirrors before it goes on.
    pub wakes: bool,
    /// The clock of node 0 is ahead. 1: no other sees what it advertises; 2: one may all the same, for a while, by its messages.
    pub ahead: u8,
}
pub const COVER: [&str; 22] = [
    "a late value raises a node",
    "a late value is refused as older",
    "two contents at one hop meet",
    "done at one side, advanced at the other",
    "a late value reaches a node after a crash",
    "a crash loses part of a log",
    "a promotion beside a living primary",
    "three primaries at once",
    "giving way to a node that no longer serves",
    "a lease passed with a shared item",
    "a primary is filled by its mirror",
    "a primary stays: the other's log refuses",
    "a node fills, and then serves",
    "a filling node finds one serving, and joins it",
    "a primary whose log refuses for good steps down",
    "the limit runs out on an unfinished mirror",
    "an empty candidate sees a mirror and fills",
    "a configured primary gives way to a configured one",
    "two filling nodes meet",
    "an empty primary gives way to a working one",
    "a serving primary learns from the answer to its pass",
    "a wanted item moved before it was sent",
];
pub static COV: [AtomicU64; 22] = [const { AtomicU64::new(0) }; 22];
pub fn cov(i: usize) {
    COV[i].fetch_add(1, Relaxed);
}

fn believed(v: View) -> Told {
    v.map_or((true, true, true), |v| (v.1, v.2, v.3))
}
impl StoreModel {
    /// The larger of two values, as this build orders them.
    fn max(&self, a: u8, b: u8) -> u8 {
        let top = |x: u8| if self.m == Fault::DoneTop && x > 0 && x.is_multiple_of(3) { 100 + x } else { x };
        match self.m {
            Fault::Lww => b,
            Fault::KeepOwn if is_live(a) && is_live(b) && hop(a) == hop(b) => a,
            _ => {
                if top(b) > top(a) {
                    b
                } else {
                    a
                }
            }
        }
    }
    fn seen(s: &State, i: u8, r: Role) -> impl Iterator<Item = u8> {
        let v = s.n[i as usize].view;
        (0..N as u8).filter(move |j| v[*j as usize].is_some_and(|w| w.0 == r))
    }
    /// Who stands: a node whose log accepts before one whose log refuses, one that lost nothing and holds something before one
    /// with a damaged log before an empty one, a configured one before another, one with a log before one without, then the ring's order.
    pub fn rank(&self, s: &State, j: u8, (empty, sick, hurt): Told) -> (bool, u8, bool, bool, bool, u8) {
        let class = if hurt { 1 } else { 2 * u8::from(empty && self.m != Fault::YieldEmpty) };
        (sick && self.m != Fault::SickStays, class, empty && self.m != Fault::YieldEmpty, !s.n[j as usize].conf, self.log[j as usize] == 'n', j)
    }
    fn best(&self, s: &State, i: u8, r: Role) -> Option<u8> {
        let v = s.n[i as usize].view;
        Self::seen(s, i, r).min_by_key(|j| self.rank(s, *j, believed(v[*j as usize])))
    }
    /// The best one filling that this node would follow: not a damaged one, if this one lost nothing and holds something.
    fn filling(&self, s: &State, i: u8) -> Option<u8> {
        let me = &s.n[i as usize];
        let v = me.view;
        let follows = |j: &u8| !believed(v[*j as usize]).2 || !me.sound() || self.m == Fault::WholeWaits;
        Self::seen(s, i, Fill).filter(follows).min_by_key(|j| self.rank(s, *j, believed(v[*j as usize])))
    }
    /// Nobody makes a pass over a damaged store that fills: what it has left would look whole elsewhere.
    fn shut(&self, s: &State, j: u8) -> bool {
        let n = &s.n[j as usize];
        n.role == Fill && n.hurt && self.m != Fault::AnyMirror
    }
    /// A store with a damaged log waits for the operator: there is none that lost nothing and holds something.
    fn waits(s: &State) -> bool {
        s.n.iter().any(|n| n.hurt) && !s.n.iter().any(|n| n.sound() && !n.hung && n.role != Down)
    }
    /// The primary a mirror joins: the best one serving, else the best one filling.
    fn target(&self, s: &State, i: u8) -> Option<u8> {
        if self.m == Fault::Hold && Self::seen(s, i, Serve).count() > 1 {
            return None;
        }
        self.best(s, i, Serve).or_else(|| self.filling(s, i))
    }
    fn merge(&self, s: &mut State, i: u8, k: usize, e: u8) {
        let n = &mut s.n[i as usize];
        let old = n.x[k];
        if is_live(old) && is_live(e) && old != e && hop(old) == hop(e) {
            cov(2);
        }
        if old > 0 && e > 0 && ((!is_live(old) && is_live(e) && hop(e) > hop(old)) || (!is_live(e) && is_live(old) && hop(old) > hop(e))) {
            cov(3);
        }
        let mut new = self.max(old, e);
        if new == e && e != old && e > 0 && !is_live(e) {
            if self.m == Fault::HopUp && hop(e) + 1 < self.hops {
                new = done(hop(e) + 1);
            }
            if self.m == Fault::HopDown && hop(e) > 0 {
                new = done(hop(e) - 1);
            }
        }
        if self.m == Fault::Superseded && is_live(e) && new == e && is_live(old) && hop(e) > hop(old) {
            new = 0;
        } // told "it moved on", without the item
        if new != old {
            n.x[k] = new;
            n.lease[k] = 0;
        }
    }
    fn open(&self, s: &mut State, i: u8) {
        s.n[i as usize].role = if s.n[i as usize].second { Follow } else { Candidate };
    }
    /// Begin to serve: at once with a history and nobody in sight who may know more; else after filling.
    fn begin(&self, s: &mut State, i: u8) {
        if s.n.iter().any(|n| n.role == Serve) {
            cov(6);
        }
        let known = s.n[i as usize].view;
        let n = &mut s.n[i as usize];
        n.ended = NOBODY;
        // one that reads its log, or a mirror or one that is about to serve that holds something, may hold what was finished since
        let more = known.iter().flatten().any(|v| v.0 == Opening || v.0 == Follow && n.empty() || matches!(v.0, Follow | Candidate | Fill) && !v.1) && self.m != Fault::OldLog;
        n.role = if ((n.empty() || more) && self.m != Fault::NoFill) || (n.hurt && self.m != Fault::HurtServes) { Fill } else { Serve };
        self.anew(s, i);
        if s.n.iter().filter(|n| n.role == Serve).count() == 3 {
            cov(7);
        }
    }
    /// `i` begins a new life as a primary: a pass that ended with an earlier one, and a lease passed to it, count for nothing.
    fn anew(&self, s: &mut State, i: u8) {
        for n in &mut s.n {
            if n.full & 1 << i != 0 {
                n.full &= !(1 << i);
                n.knew |= 1 << i;
            }
        }
        for n in &mut s.n {
            if n.walk.stage != 0 && n.walk.to == i {
                n.walk = Walk::default();
            }
        }
        if self.m != Fault::EndedOld {
            for n in &mut s.n {
                if n.ended == i {
                    n.ended = NOBODY;
                }
            }
        }
        if self.m != Fault::PassedOld {
            for n in &mut s.n {
                for l in &mut n.lease {
                    if *l == 2 {
                        *l = 1;
                    }
                }
            }
        }
    }
    /// The leases that `i` has on what its message lists, for those items that stand the same at the store it copies to.
    fn pass_leases(&self, s: &mut State, i: u8, listed: [u8; K]) {
        let to = s.n[i as usize].walk.to as usize;
        for (k, listed) in listed.into_iter().enumerate() {
            if self.m != Fault::NoLease && s.n[i as usize].lease[k] == 1 && listed == s.n[to].x[k] && s.n[i as usize].x[k] == s.n[to].x[k] {
                s.n[to].lease[k] = s.n[to].lease[k].max(1);
                s.n[i as usize].lease[k] = 2;
            }
        }
    }
    /// The mirrors `i` sees that have not said their pass has ended, and those that fill with a history: they will follow.
    fn waiting(&self, s: &State, i: u8) -> bool {
        let holds = |j: u8| s.n[i as usize].view[j as usize].is_some_and(|v| !v.1);
        let empty = s.n[i as usize].empty();
        Self::seen(s, i, Follow).any(|j| (empty || holds(j)) && s.n[j as usize].role == Follow && s.n[j as usize].ended != i)
            || (self.m != Fault::OldLog
                && Self::seen(s, i, Fill).any(|j| {
                    let n = &s.n[j as usize];
                    holds(j) && (n.role == Fill || n.role == Follow && n.ended != i)
                }))
            || (self.m != Fault::OpeningUnseen && Self::seen(s, i, Opening).any(|j| s.n[j as usize].role == Opening))
    }
    /// What it says of itself: a mirror I see has not compared with my present life, so I may lack what it holds.
    fn short(&self, s: &State, i: u8) -> bool {
        self.m != Fault::Silent && self.waiting(s, i)
    }
    fn hides(&self, s: &mut State, i: u8) {
        let me = s.n[i as usize];
        // a store that holds something does not wait for a mirror that said it was empty, and cannot know if it is no more
        let told = |j: u8| !me.empty() && me.view[j as usize].is_some_and(|v| v.1);
        if !self.short(s, i) && Self::seen(s, i, Follow).any(|j| !told(j) && s.n[j as usize].role == Follow && (0..K).any(|k| s.n[j as usize].x[k] > me.x[k]))
            || (!self.short(s, i)
                && Self::seen(s, i, Opening).any(|j| s.n[j as usize].role == Opening && (0..K).any(|k| s.n[j as usize].x[k] > me.x[k])))
        {
            s.bad |= HIDE;
        }
    }
    /// What `i` makes of `j` when it looks: only what its own role ever asks about (the rest would only multiply states).
    fn looks(&self, s: &State, i: u8, j: u8) -> View {
        if self.ahead == 1 && j == 0 {
            return None;
        }
        let w = &s.n[j as usize];
        Self::shown(s.n[i as usize].role, w.role, w.told())
    }
    pub fn shown(me: Role, role: Role, (empty, sick, hurt): Told) -> View {
        (role != Down
            && match role {
                Follow | Opening => me != Follow,
                Candidate => me == Candidate,
                _ => true,
            })
        .then_some((role, role != Opening && !(role == Follow && me == Serve) && empty, !matches!(role, Follow | Opening) && sick, matches!(role, Fill | Candidate) && hurt))
    }
    /// Two reductions: views nobody asks about are dropped, and, once no crash is left, late values that can raise nobody.
    fn quotient(&self, s: &mut State) {
        for n in &mut s.n {
            if n.role != Serve {
                n.walk = Walk::default();
            }
            if !self.log.contains(&'d') && !self.forgood {
                (n.full, n.knew) = (u8::from(n.role == Follow && n.full | n.knew != 0), 0); // only whether, for the order
            }
        } // only a serving node walks
        for n in &mut s.n {
            let me = n.role;
            for v in &mut n.view {
                if let Some((Follow, empty, ..)) = v
                    && me == Serve
                {
                    *empty = false; // asked before a node serves, and not after
                }
                if let Some((r, ..)) = *v
                    && (matches!(r, Follow | Opening) && me == Follow || r == Candidate && me != Candidate)
                {
                    *v = None;
                }
            }
        }
        if s.crash == 0 || self.log.iter().take(s.n.len()).all(|l| *l == 'w') {
            for k in 0..self.items {
                let lo = s.n.iter().map(|n| n.x[k]).min().unwrap();
                if lo > 0 {
                    s.ever[k] &= !((1u16 << lo) - 1);
                }
            }
        }
    }
    fn rest(&self, s: &State) -> bool {
        let mut v = vec![];
        self.actions(s, &mut v);
        v.iter().all(outside)
    }
    fn top(s: &State, k: usize) -> u8 {
        s.n.iter().map(|n| n.x[k]).max().unwrap()
    }
    fn hung(s: &State) -> bool {
        s.n.iter().any(|n| n.hung)
    }
}
impl Model for StoreModel {
    type State = State;
    type Action = Action;
    fn init_states(&self) -> Vec<State> {
        vec![self.init.clone()]
    }
    fn actions(&self, s: &State, out: &mut Vec<Action>) {
        let c = s.n.len() as u8;
        let ks = 0..self.items as u8;
        for i in 0..c {
            let n = &s.n[i as usize];
            if n.role == Down {
                out.push(Action::Restart(i));
                continue;
            }
            if s.crash > 0 {
                let falls = |k: usize| -> Vec<u8> {
                    let x = n.x[k];
                    match self.log[i as usize] {
                        'n' => vec![0],
                        'w' => vec![x],
                        _ => (0..=x).filter(|e| *e == 0 || s.ever[k] & (1 << e) != 0).collect(),
                    }
                };
                for a in falls(0) {
                    for b in falls(1) {
                        for c in falls(2) {
                            out.push(Action::Crash(i, [a, b, c]));
                        }
                    }
                }
            }
            if n.hung {
                out.push(Action::Wake(i));
                if n.ended != NOBODY {
                    out.push(Action::Silence(i));
                }
                continue;
            } // advertised, and does nothing
            if self.hang && n.role == Follow {
                out.push(Action::Hang(i));
            }
            for j in (0..c).filter(|j| *j != i) {
                let is = self.looks(s, i, j);
                if self.stale {
                    out.extend((0..24).filter(|w| s.n[j as usize].was & 1 << w != 0).map(|w| Action::Stale(i, j, w)));
                }
                let blind = self.blind || self.ahead == 2 && j == 0;
                if is != n.view[j as usize] {
                    out.push(Action::See(i, j));
                } else if is.is_some() && blind {
                    out.push(Action::Blind(i, j));
                }
            }
            if n.sick {
                if !self.forgood {
                    out.push(Action::Cure(i));
                }
            } else if self.sick && self.log[i as usize] != 'n' {
                out.push(Action::Sick(i));
            }
            if self.late && !n.sick {
                for k in ks.clone() {
                    for e in 1..=3 * self.hops {
                        // A mirror takes changes only from the present life of the store it agreed with.
                        let of = s.n.get(n.ended as usize).filter(|j| n.role == Follow && matches!(j.role, Serve | Fill) && self.m != Fault::OldLife);
                        let known = of.is_none_or(|j| self.max(j.x[k as usize], e) == j.x[k as usize]);
                        if known && s.ever[k as usize] & (1 << e) != 0 && e != n.x[k as usize] {
                            out.push(Action::Late(i, k, e));
                        }
                    }
                }
            }
            if self.lands && !n.sick {
                for k in ks.clone() {
                    let ever = s.ever[k as usize];
                    // what it was made from was held at some time; `ever` keeps no value that can raise nobody any more
                    let was = |h: u8| ever >> live(h, 0) != 0;
                    for e in 1..=3 * self.hops {
                        let next = match hop(e) {
                            0 if is_live(e) => e == live(0, 0) && ever == 0,
                            h => was(h - u8::from(is_live(e))),
                        };
                        if next {
                            out.push(Action::Land(i, k, e));
                        }
                    }
                }
            }
            // calm: the settle time was long enough, so a node that decides to serve sees what there is
            if self.calm && matches!(n.role, Candidate | Fill) && (0..c).any(|j| j != i && self.looks(s, i, j) != n.view[j as usize]) {
                continue;
            }
            match n.role {
                Opening => out.push(Action::Opened(i)),
                Candidate => {
                    // a configured node listens first: it joins one that serves, and otherwise begins, whoever else is there
                    let serving = Self::seen(s, i, Serve).next().is_some() && !(n.conf && self.m == Fault::ConfDeaf);
                    if (self.log.contains(&'d') || self.lands) && n.sound() {
                        out.push(Action::Wait(i));
                    }
                    if serving || (!n.conf && self.filling(s, i).is_some()) {
                        out.push(Action::Join(i));
                    } else if n.conf || self.best(s, i, Candidate).is_none_or(|j| self.rank(s, i, n.told()) < self.rank(s, j, believed(n.view[j as usize]))) {
                        out.push(Action::Elect(i));
                    }
                }
                Serve => {
                    if self.wakes {
                        out.push(Action::Woke(i));
                    }
                    for k in ks.clone() {
                        let x = n.x[k as usize];
                        if self.puts && k > 0 && n.x[k as usize] == 0 && !n.sick {
                            if k == i + 1 && s.ever[k as usize] == 0 {
                                out.push(Action::Put(i, k));
                            }
                            if self.m == Fault::Resume && k <= 2 && k != i + 1 && s.ever[k as usize] == 1 << live(0, 0) && i < 2 {
                                out.push(Action::Clone_(i, k));
                            }
                        }
                        if self.work && !self.puts && s.ever[k as usize] == 0 && !n.sick {
                            out.push(Action::Put(i, k));
                        }
                        if self.clone && s.ever[k as usize] == 1 << live(0, 0) && x == 0 && !n.sick {
                            out.push(Action::Clone_(i, k));
                        }
                        if is_live(x) && n.lease[k as usize] == 0 && self.takes {
                            out.push(Action::Take(i, k));
                        }
                        if self.work
                            && (is_live(x) || (self.m == Fault::AckAny && s.ever[k as usize] != 0 && x == 0))
                            && (!n.sick || self.m == Fault::OkRefused)
                        {
                            out.push(Action::Finish(i, k));
                            if x > 0 && hop(x) + 1 < self.hops {
                                out.push(Action::Advance(i, k, 0));
                                if self.two {
                                    out.push(Action::Advance(i, k, 1));
                                }
                            }
                        }
                    }
                    for j in (0..c).filter(|j| *j != i && self.m != Fault::StepTwoOnly && !(self.m == Fault::ConfStays && n.conf)) {
                        let w = &s.n[j as usize];
                        // either log may have changed its mind since the answer that this node acts on
                        let refused = self.sick && self.log[i as usize] != 'n';
                        let before = self.m == Fault::NoRank || self.rank(s, j, (w.empty(), false, false)) < self.rank(s, i, (n.empty(), !n.takes_work() || refused, false));
                        if (n.empty() || (n.walk.stage == 4 && n.walk.to == j)) && (w.role != Serve || before) {
                            out.push(Action::LateYes(i, j));
                        }
                    }
                    let healthy = Self::seen(s, i, Serve).any(|j| s.n[j as usize].role == Serve && s.n[j as usize].takes_work());
                    // it may accept again by the time that its last leases are sent
                    if (!n.takes_work() || self.lands && self.sick && self.log[i as usize] != 'n') && self.m != Fault::SickStays {
                        out.push(Action::LateStep(i));
                    }
                    if !n.takes_work() && self.m != Fault::SickStays && !healthy {
                        let ready = |j: u8| s.n[j as usize].role == Follow && s.n[j as usize].full & 1 << i != 0 && s.n[j as usize].takes_work() && !s.n[j as usize].hung;
                        if Self::seen(s, i, Follow).any(ready) {
                            out.push(Action::StepDown(i));
                        }
                    }
                    if let Some(j) = self.best(s, i, Serve)
                        && self.m != Fault::StepTwoOnly
                    {
                        // asked: a node that serves answers for itself as it is now; one that has stopped may have answered before
                        let w = &s.n[j as usize];
                        let now = w.role == Serve;
                        let told = if now { w.told() } else { believed(n.view[j as usize]) };
                        if (self.m == Fault::NoRank || self.rank(s, j, told) < self.rank(s, i, n.told())) && !(self.m == Fault::ConfStays && n.conf) {
                            if now && w.sick {
                                cov(11);
                            } else if !now || n.empty() || self.m == Fault::StopFirst {
                                out.push(Action::GiveWay(i, j));
                            } else {
                                // step 5: copy while still serving, and stop once the pass is over. Work goes on between its steps
                                if self.walk {
                                    out.push(if n.walk.stage == 0 || n.walk.to != j {
                                        Action::Ask(i, j)
                                    } else {
                                        match n.walk.stage {
                                            1 => Action::Answer(i),
                                            2 => Action::Read(i),
                                            3 => Action::Sent(i),
                                            _ => Action::GiveWay(i, j),
                                        }
                                    });
                                    continue;
                                }
                                let mut more = false;
                                for k in ks.clone() {
                                    if self.max(w.x[k as usize], n.x[k as usize]) != w.x[k as usize] && self.m != Fault::NoPush {
                                        out.push(Action::Push(i, j, k));
                                        more = true;
                                    }
                                }
                                if !more {
                                    out.push(Action::GiveWay(i, j));
                                }
                            }
                        }
                    }
                }
                Fill => {
                    if !n.takes_work() && !n.hurt {
                        out.push(Action::Lean(i));
                    }
                    if Self::seen(s, i, Serve).next().is_some()
                        || self.best(s, i, Fill).is_some_and(|j| self.rank(s, j, believed(n.view[j as usize])) < self.rank(s, i, n.told()))
                    {
                        out.push(Action::Fall(i));
                    } else if !self.waiting(s, i) {
                        if !n.hurt {
                            out.push(Action::Filled(i));
                        }
                    } else if self.m != Fault::NoLimit && !n.hurt {
                        out.push(Action::Limit(i));
                    }
                }
                Follow => {
                    if n.ended != NOBODY {
                        out.push(Action::Forget(i));
                    }
                    if n.hurt && n.full | n.knew != 0 {
                        out.push(Action::LateEnd(i));
                    }
                    for j in (0..c).filter(|j| *j != i && n.hurt && n.full & 1 << j != 0) {
                        if s.n[j as usize].role == Serve || self.m == Fault::AnyMirror {
                            out.push(Action::Mend(i, j));
                        }
                    }
                    // A pass over `j` is over when `j` holds all that this mirror holds, though the mirror may already lack
                    // what came to `j` since. That stays true when `j` is out of sight or a log refuses.
                    let target = self.target(s, i);
                    for j in (0..c).filter(|j| *j != i && matches!(s.n[*j as usize].role, Serve | Fill) && !s.n[*j as usize].hung && !self.shut(s, *j)) {
                        let w = &s.n[j as usize];
                        let sent = (0..self.items).all(|k| self.max(w.x[k], n.x[k]) == w.x[k]);
                        if sent && n.ended != j && (target == Some(j) || n.ended == NOBODY) {
                            out.push(Action::End(i, j));
                        }
                    }
                    let Some(j) = target else {
                        if Self::seen(s, i, Serve).next().is_none() {
                            out.push(Action::Wait(i));
                            // the better mirror first: its log accepts, then it has taken in all that a primary held
                            let place = |n: &Node| (n.sick, n.hurt, n.full | n.knew == 0);
                            let better = s.n.iter().enumerate().any(|(j, m)| j != i as usize && m.role == Follow && !m.hung && place(m) < place(n));
                            out.push(if better && self.m != Fault::SickStays { Action::Rash(i) } else { Action::Promote(i) });
                        }
                        continue;
                    };
                    let w = &s.n[j as usize];
                    if !matches!(w.role, Serve | Fill) || self.shut(s, j) {
                        continue;
                    }
                    if w.sick && self.forgood && !n.sick && n.full & 1 << j == 0 && (0..self.items).all(|k| self.max(n.x[k], w.x[k]) == n.x[k]) {
                        out.push(Action::Full(i, j));
                    }
                    let mut more = false;
                    for k in ks.clone() {
                        let (a, b) = (n.x[k as usize], w.x[k as usize]);
                        if self.max(a, b) != a && self.m != Fault::NoPull && !n.sick {
                            out.push(Action::Pull(i, j, k));
                            more = true;
                        }
                        let shared = a == b && n.lease[k as usize] == 1 && !matches!(self.m, Fault::LeaseNewOnly | Fault::NoLease);
                        if ((self.max(b, a) != b && !w.sick) || shared) && self.m != Fault::NoPush {
                            out.push(Action::Push(i, j, k));
                            more = true;
                        }
                        if self.m == Fault::Absence && b == 0 && is_live(a) {
                            out.push(Action::Pull(i, j, k));
                        }
                    }
                    if !more && n.ended != j && matches!(self.m, Fault::NoPush | Fault::NoPull) {
                        out.push(Action::End(i, j));
                    }
                }
                Down => {}
            }
        }
        for k in ks {
            if s.n.iter().any(|n| n.lease[k as usize] != 0) {
                out.push(Action::Expire(k));
            }
        }
    }
    fn next_state(&self, last: &State, a: Action) -> Option<State> {
        let mut st = last.clone();
        let s = &mut st;
        let mut told = [0u8; K];
        match a {
            Action::Put(i, k) => {
                s.n[i as usize].x[k as usize] = live(0, 0);
                told[k as usize] = live(0, 0);
            }
            Action::Clone_(i, k) => {
                if self.m == Fault::Resume {
                    s.bad |= TWICE;
                }
                s.n[i as usize].x[k as usize] = live(0, 1);
                told[k as usize] = live(0, 1);
            }
            Action::Take(i, k) => {
                if s.n
                    .iter()
                    .enumerate()
                    .any(|(j, n)| j != i as usize && n.lease[k as usize] != 0 && n.x[k as usize] == s.n[i as usize].x[k as usize])
                    && self.rest(last)
                    && !Self::hung(last)
                    && last.n.iter().any(|n| !n.sick)
                {
                    s.bad |= GRANT;
                }
                s.n[i as usize].lease[k as usize] = 1;
            }
            Action::Finish(i, k) => {
                let n = &mut s.n[i as usize];
                let k = k as usize;
                let e = if n.x[k] == 0 { done(hop(15 - s.ever[k].leading_zeros() as u8)) } else { done(hop(n.x[k])) };
                told[k] = e;
                if !n.sick {
                    n.x[k] = e;
                }
                n.lease[k] = 0;
            }
            Action::Advance(i, k, v) => {
                let n = &mut s.n[i as usize];
                let k = k as usize;
                let e = live(hop(n.x[k]) + 1, v);
                told[k] = e;
                if !n.sick {
                    n.x[k] = e;
                }
                n.lease[k] = 0;
            }
            Action::Expire(k) => {
                for n in &mut s.n {
                    n.lease[k as usize] = 0;
                }
            }
            Action::Late(i, k, e) => {
                let o = s.n[i as usize].x[k as usize];
                self.merge(s, i, k as usize, e);
                if s.n[i as usize].x[k as usize] == o {
                    cov(1);
                    return None;
                }
                cov(0);
                if s.crash < self.init.crash {
                    cov(4);
                }
            }
            Action::Blind(i, j) => s.n[i as usize].view[j as usize] = None,
            Action::Stale(i, j, w) => {
                let role = [Down, Opening, Candidate, Follow, Fill, Serve][usize::from(w / 4)];
                let view = Self::shown(s.n[i as usize].role, role, (w % 2 == 1, w / 2 % 2 == 1, false));
                if view.is_none() || view == s.n[i as usize].view[j as usize] {
                    return None;
                }
                s.n[i as usize].view[j as usize] = view;
            }
            Action::See(i, j) => s.n[i as usize].view[j as usize] = self.looks(s, i, j),
            Action::Sick(i) => s.n[i as usize].sick = true,
            Action::Cure(i) => s.n[i as usize].sick = false,
            Action::Hang(i) => s.n[i as usize].hung = true,
            Action::Wake(i) => s.n[i as usize].hung = false,
            Action::Crash(i, x) => {
                s.crash -= 1;
                for k in 0..K {
                    if s.n[i as usize].lease[k] != 0 {
                        for n in &mut s.n {
                            n.lease[k] = 0;
                        }
                    }
                }
                if self.log[i as usize] == 'p' && x != s.n[i as usize].x {
                    cov(5);
                }
                let Node { conf, second, was, .. } = s.n[i as usize];
                s.n[i as usize] = Node {
                    role: Down,
                    conf,
                    second,
                    was,
                    sick: false,
                    ahead: false,
                    hung: false,
                    x,
                    lease: [0; K],
                    view: [None; N],
                    ended: NOBODY,
                    hurt: self.log[i as usize] == 'd',
                                full: 0,
                    knew: 0,
                    walk: Walk::default(),
                };
                self.anew(s, i);
            }
            Action::Restart(i) => {
                if self.log[i as usize] != 'n' {
                    s.n[i as usize].role = Opening;
                } else {
                    self.open(s, i);
                }
            }
            Action::Opened(i) => self.open(s, i),
            Action::Elect(i) => {
                let mirror = Self::seen(s, i, Follow).next().is_some();
                if s.n[i as usize].empty() && mirror {
                    cov(16);
                }
                self.begin(s, i);
                if self.m == Fault::ElectEmpty {
                    s.n[i as usize].role = Serve;
                    self.hides(s, i);
                }
            }
            Action::Join(i) => {
                let n = &mut s.n[i as usize];
                n.role = Follow;
                n.ended = NOBODY;
            }
            Action::StepDown(i) | Action::LateStep(i) => {
                cov(14);
                let n = &mut s.n[i as usize];
                (n.role, n.ended, n.walk) = (Follow, NOBODY, Walk::default());
            }
            Action::Promote(i) | Action::Rash(i) => self.begin(s, i),
            Action::Wait(i) => {
                self.begin(s, i);
                s.n[i as usize].role = Fill;
            }
            Action::LateEnd(i) => {
                s.n[i as usize].hurt = false;
            }
            Action::Forget(i) => s.n[i as usize].ended = NOBODY,
            Action::GiveWay(i, j) | Action::LateYes(i, j) => {
                let (me, w) = (s.n[i as usize], s.n[j as usize]);
                if w.role == Serve
                    && !me.sick
                    && (0..K).any(|k| if self.walk && me.walk.stage == 4 { w.x[k] < me.walk.had[k] } else { is_live(me.x[k]) && w.x[k] < me.x[k] })
                {
                    s.bad |= CLIFF;
                }
                if w.role != Serve {
                    cov(8);
                } else if !me.empty() && w.empty() {
                    s.bad |= YIELD;
                }
                if me.conf && w.conf {
                    cov(17);
                }
                if me.empty() && !w.empty() {
                    cov(19);
                }
                let n = &mut s.n[i as usize];
                n.role = Follow;
                n.ended = NOBODY;
                n.walk = Walk::default();
                s.n[i as usize].view[j as usize] = Self::shown(s.n[i as usize].role, s.n[j as usize].role, s.n[j as usize].told()); // the answer is newer than the view, and is used once
            }
            Action::Woke(i) => s.n[i as usize].role = Fill,
            Action::Lean(i) => {
                let n = &mut s.n[i as usize];
                n.role = Follow;
                n.ended = NOBODY;
            }
            Action::Fall(i) => {
                if Self::seen(s, i, Serve).next().is_some() {
                    cov(13);
                } else {
                    cov(18);
                }
                let n = &mut s.n[i as usize];
                n.role = Follow;
                n.ended = NOBODY;
            }
            Action::Filled(i) => {
                if !s.n[i as usize].empty() {
                    cov(12);
                }
                s.n[i as usize].role = Serve;
                self.hides(s, i);
            }
            Action::Limit(i) => {
                cov(15);
                let n = &mut s.n[i as usize];
                n.role = Serve;
                self.hides(s, i);
            }
            // a mirror that learns from another primary takes its "ended" back: its ad names whom it follows
            Action::Pull(i, j, k) => {
                if s.n[i as usize].ended != j && self.m != Fault::EndedOld {
                    s.n[i as usize].ended = NOBODY;
                }
                let e = s.n[j as usize].x[k as usize];
                if self.m == Fault::Absence && e == 0 {
                    s.n[i as usize].x[k as usize] = 0;
                } else {
                    self.merge(s, i, k as usize, e);
                }
            }
            Action::Push(i, j, k) => {
                let k = k as usize;
                let (e, l) = (s.n[i as usize].x[k], s.n[i as usize].lease[k]);
                if s.n[j as usize].role == Fill {
                    cov(10);
                }
                if s.n[j as usize].x[k] == e {
                    cov(9);
                }
                self.merge(s, j, k, e);
                if l != 0 && self.m != Fault::NoLease && s.n[j as usize].x[k] == e {
                    if s.n[j as usize].lease[k] == 0 {
                        s.n[j as usize].lease[k] = 1;
                    }
                    s.n[i as usize].lease[k] = 2;
                }
            }
            Action::End(i, j) => {
                s.n[i as usize].ended = j;
                let all = (0..self.items).all(|k| self.max(s.n[i as usize].x[k], s.n[j as usize].x[k]) == s.n[i as usize].x[k]);
                if all {
                    s.n[i as usize].full |= 1 << j;
                }
            }
            Action::Mend(i, j) => {
                if s.n[j as usize].role != Serve {
                    s.bad |= GUESS;
                }
                s.n[i as usize].hurt = false;
            }
            Action::Land(i, k, e) => {
                self.merge(s, i, k as usize, e);
                told[k as usize] = e;
                if s.n[i as usize].role == Follow && self.m != Fault::LandKeeps {
                    s.n[i as usize].ended = NOBODY; // its primary may lack it
                }
            }
            Action::Full(i, j) => s.n[i as usize].full |= 1 << j,
            Action::Ask(i, j) => {
                let n = &mut s.n[i as usize];
                n.walk = Walk { to: j, stage: 1, had: n.x, ..Walk::default() };
            }
            Action::Answer(i) => {
                self.pass_leases(s, i, s.n[i as usize].walk.had); // with the question
                let w = s.n[s.n[i as usize].walk.to as usize].x;
                let k = &mut s.n[i as usize].walk;
                k.stage = 2;
                k.wire = w;
                k.want = (0..K).filter(|q| k.had[*q] > w[*q]).fold(0, |a, q| a | 1 << q);
            }
            Action::Read(i) => {
                let k = s.n[i as usize].walk;
                // a store whose log refuses takes nothing in; what it holds it can send
                let takes = if s.n[i as usize].sick { 0 } else { self.items };
                for q in 0..takes {
                    self.merge(s, i, q, k.wire[q]);
                }
                let n = &mut s.n[i as usize];
                n.walk.stage = 3;
                if n.x != last.n[i as usize].x {
                    cov(20);
                }
                for q in 0..K {
                    let moved = n.x[q] != k.had[q];
                    let send = k.want & 1 << q != 0 && !(moved && self.m == Fault::SentAsAsked);
                    if send && moved {
                        cov(21);
                    }
                    n.walk.wire[q] = if send { n.x[q] } else { 0 };
                }
                n.walk.want = 0;
            }
            Action::Sent(i) => {
                let k = s.n[i as usize].walk;
                for q in 0..self.items {
                    self.merge(s, k.to, q, k.wire[q]);
                }
                self.pass_leases(s, i, k.wire); // with the items
                let n = &mut s.n[i as usize];
                n.walk.stage = 4;
                n.walk.wire = [0; K];
            }
            Action::Silence(i) => s.n[i as usize].ended = NOBODY, // the primary has not heard from it for four probes
        }
        for (k, told) in told.into_iter().enumerate().take(self.items) {
            let (was, now) = (Self::top(last, k), Self::top(s, k));
            // what a caller was told is accepted, and the furthest any node had got, is still held: only a crash lowers it
            if !matches!(a, Action::Crash(..)) && (now < was || now < told) {
                s.bad |= LOST;
            }
            for (o, n) in last.n.iter().zip(&s.n) {
                if !matches!(a, Action::Crash(..)) && n.x[k] < o.x[k] {
                    s.bad |= DOWN;
                }
            }
            if told != 0 {
                s.ever[k] |= 1 << told;
            }
            for (o, n) in last.n.iter().zip(&s.n) {
                if n.x[k] != 0 && n.x[k] != o.x[k] && s.ever[k] & (1 << n.x[k]) == 0 {
                    s.bad |= FALSE;
                }
            }
        }
        if self.calm && !self.late {
            for i in 0..s.n.len() {
                // a node that had its log, and one that had not
                let opened = s.n[i].role == Serve && last.n[i].role != Serve && !matches!(a, Action::Limit(_));
                let seen = |j: usize| last.n[i].view[j].is_some_and(|v| matches!(v.0, Follow | Fill) && !v.1);
                if opened
                    && s.n.iter().enumerate().any(|(j, o)| o.role == Follow && s.n[i].empty() && !o.empty() || matches!(o.role, Follow | Fill) && seen(j) && (0..K).any(|k| o.x[k] > s.n[i].x[k]))
                {
                    s.bad |= HASTE;
                }
            }
        }
        if self.stale {
            for n in s.n.iter_mut().filter(|n| n.role != Down) {
                n.was |= 1 << (4 * n.role as u32 + 2 * u32::from(n.sick) + u32::from(n.empty()));
            }
        }
        if self.ahead > 0 {
            let could = |n: &Node| !matches!(n.role, Down | Opening) && !n.sick && !n.hurt;
            s.n[0].ahead = self.m != Fault::AheadStays && s.n[1..].iter().any(could);
        }
        if self.m == Fault::None || !matches!(self.m, Fault::AckAny | Fault::Lww | Fault::DoneTop) {
            self.quotient(s);
        }
        if st == *last { None } else { Some(st) }
    }
    fn properties(&self) -> Vec<Property<Self>> {
        vec![
            Property::always("the furthest any caller was told is held somewhere", |_, s: &State| s.bad & LOST == 0),
            Property::always("a node never goes back but by a crash", |_, s: &State| s.bad & DOWN == 0),
            Property::always("no value that nobody made", |_, s: &State| s.bad & FALSE == 0),
            Property::always("a node that begins to serve lacks nothing a mirror it sees holds, or says so", |_, s: &State| s.bad & HIDE == 0),
            Property::always("what \"ended\" says: that store holds all that this mirror holds", |m: &StoreModel, s: &State| {
                s.n.iter().filter(|n| n.role == Follow).all(|n| {
                    s.n.get(n.ended as usize)
                        .is_none_or(|j| !matches!(j.role, Serve | Fill) || (0..m.items).all(|k| m.max(j.x[k], n.x[k]) == j.x[k]))
                })
            }),
            Property::always("nobody opens beside a mirror in sight that holds something further on, or empty beside one that holds anything, before the limit", |_, s: &State| s.bad & HASTE == 0),
            Property::always("an id names one put", |_, s: &State| s.bad & TWICE == 0),
            Property::always("nothing stops being offered because its node gave way", |_, s: &State| s.bad & CLIFF == 0),
            Property::always("a node whose log was damaged serves only after a mirror has compared", |_, s: &State| {
                s.n.iter().all(|n| n.role != Serve || !n.hurt)
            }),
            Property::always("a damaged store is whole again only beside one that serves", |_, s: &State| s.bad & GUESS == 0),
            Property::always("a working node never gives way to an empty one", |_, s: &State| s.bad & YIELD == 0),
            Property::always("at rest: no second grant under a lease", |_, s: &State| s.bad & GRANT == 0),
            Property::always("at rest: one primary, all equal", |m: &StoreModel, s: &State| {
                let well: Vec<&Node> = s.n.iter().filter(|n| !n.sick).collect();
                StoreModel::hung(s)
                    || well.is_empty()
                    || Self::waits(s)
                    || (s.n.iter().filter(|n| n.role == Serve).count() == 1 && well.iter().all(|n| n.x == well[0].x))
                    || !m.rest(s)
            }),
            Property::always("at rest: somebody serves", |m: &StoreModel, s: &State| {
                Self::waits(s) || s.n.iter().all(|n| n.hung) || s.n.iter().any(|n| n.role == Serve) || !m.rest(s)
            }),
            Property::always("at rest: who serves has a log that accepts, if a mirror that compared has one", |m: &StoreModel, s: &State| {
                let refuses = (0..s.n.len()).any(|i| {
                    let ready = |j: &Node| j.role == Follow && j.full & 1 << i != 0 && j.takes_work() && !j.hung;
                    s.n[i].role == Serve && !s.n[i].takes_work() && s.n.iter().any(ready)
                });
                !refuses || !m.rest(s)
            }),
            Property::always("at rest: no primary offers what another node at work knows completed", |m: &StoreModel, s: &State| {
                s.n.iter().all(|n| n.sick) || Self::waits(s) || (0..m.items)
                    .all(|k| s.n.iter().filter(|n| n.role == Serve && is_live(n.x[k])).all(|n| s.n.iter().all(|o| o.hung || o.x[k] <= n.x[k])))
                    || !m.rest(s)
            }),
            Property::always("at rest: what is live is offered, or the primary says who has not compared", |m: &StoreModel, s: &State| {
                Self::waits(s) || s.n.iter().all(|n| n.hung) || s.n.iter().all(|n| n.sick)
                    || (0..m.items).all(|k| {
                        let t = StoreModel::top(s, k);
                        !is_live(t)
                            || s.n.iter().any(|n| n.role == Serve && n.x[k] == t)
                            || (0..s.n.len()).any(|i| s.n[i].role == Serve && m.short(s, i as u8))
                    })
                    || !m.rest(s)
            }),
            Property::sometimes("rest", |m: &StoreModel, s: &State| m.rest(s)),
            Property::sometimes("rest after the last hop is done", |m: &StoreModel, s: &State| s.n.iter().any(|n| n.x[0] == done(m.hops - 1)) && m.rest(s)),
        ]
    }
}

/// A configuration by its name and settings, as `store-scope.txt` writes them: `pair crash=1 hops=3`.
pub fn build(args: &[String]) -> StoreModel {
    let g = |k: &str| args.iter().find_map(|a| a.strip_prefix(&format!("{k}="))).map(str::to_string);
    let v = |k: &str, d: u8| g(k).map_or(d, |x| x.parse().unwrap());
    let nd = |role, conf, a: u8, b: u8| Node {
        role,
        conf,
        second: false,
        was: 0,
        sick: false,
        ahead: false,
        hung: false,
        x: [a, b, 0],
        lease: [0; K],
        view: [None; N],
        ended: NOBODY,
        hurt: false,
        full: 0,
        knew: 0,
        walk: Walk::default(),
    };
    const L: u8 = live(0, 0);
    let (mut n, items): (Vec<Node>, usize) = match args[0].as_str() {
        "strangers" => (vec![nd(Serve, false, L, 0), nd(Serve, false, 0, L)], 2),
        "history" => (vec![nd(Serve, false, L, L), nd(Serve, false, L, L)], 2),
        "one" => (vec![nd(Serve, false, L, 0), nd(Serve, false, L, 0)], 1),
        "pair" => (vec![nd(Serve, false, L, 0), nd(Follow, false, L, 0)], 1),
        "pair2" => (vec![nd(Serve, false, L, 0), nd(Follow, false, L, 0)], 2),
        "cold" => (vec![nd(Down, false, 0, 0), nd(Down, false, 0, 0)], 1),
        "cold3" => (vec![nd(Down, false, 0, 0), nd(Down, false, 0, 0), nd(Down, false, 0, 0)], 1),
        // #1181: a configured primary and its mirror; with two mirrors, one behind
        "cpair" => (vec![nd(Serve, true, L, 0), nd(Follow, false, L, 0)], 1),
        // a configured primary and a node set up as its mirror, from nothing
        "csecond" => (vec![nd(Down, true, 0, 0), Node { second: true, ..nd(Down, false, 0, 0) }], 1),
        "cpair2" => (vec![nd(Serve, true, L, 0), nd(Follow, false, L, 0), nd(Follow, false, 0, 0)], 1),
        // #1181: Auto, a primary and two mirrors
        "auto3" => (vec![nd(Serve, false, L, 0), nd(Follow, false, L, 0), nd(Follow, false, L, 0)], 1),
        "three" => (vec![nd(Serve, false, 0, 0), nd(Serve, false, L, 0), nd(Serve, false, 0, L)], v("items", 1) as usize),
        "lmirror" => (vec![nd(Serve, false, 0, 0), nd(Serve, false, L, 0), nd(Follow, false, L, 0)], 1),
        "wmirror" => (vec![nd(Serve, false, L, 0), nd(Serve, false, 0, 0), nd(Follow, false, L, 0)], 1),
        "history3" => (vec![nd(Serve, false, L, 0), nd(Serve, false, L, 0), nd(Serve, false, L, 0)], 1),
        "conf2" => (vec![nd(Serve, true, 0, 0), nd(Serve, true, L, 0), nd(Follow, false, L, 0)], 1),
        "confconf" => (vec![nd(Serve, true, L, 0), nd(Serve, true, 0, L)], 2),
        "confauto" => (vec![nd(Serve, false, L, 0), nd(Serve, true, 0, 0), nd(Follow, false, L, 0)], 1),
        // #1182's review: two stores open from logs of one earlier life (0 was primary, 1 its mirror) and may not see each other; 2 mirrors
        "cfgone" => (vec![nd(Serve, false, L, 0), nd(Serve, true, 0, L)], 2), // review 3: an unconfigured and a configured primary, an item each
        "twolives" => (vec![nd(Down, false, done(0), 0), nd(Down, false, done(0), 0), nd(Follow, false, 0, 0)], 3),
        // a mirror restarts from its log beside a living primary it cannot hear
        "unheard" => (vec![nd(Serve, false, L, 0), nd(Down, false, L, 0), nd(Follow, false, L, 0)], 3),
        x => panic!("{x}"),
    };
    if args[0] == "three" && items == 1 {
        n[2].x = [0; K];
    }
    let f = match args[0].as_str() {
        "lmirror" | "conf2" => 1,
        _ => 0,
    };
    for i in 0..n.len() {
        if n[i].role == Follow && args[0] != "twolives" {
            n[i].view[f] = Some((Serve, false, false, false));
            n[i].ended = f as u8;
            n[f].view[i] = Some((Follow, false, false, false));
        }
    }
    let m = g("mut").map_or(Fault::None, |x| FAULTS.iter().find(|m| m.0 == x).expect("no such mutation").1);
    let mut ever = [0u16; K];
    for x in &n {
        for (values, x) in ever.iter_mut().zip(x.x) {
            if x != 0 {
                *values |= 1 << x;
            }
        }
    }
    let on = |k: &str, d: u8| v(k, d) == 1;
    StoreModel {
        init: State { n, ever, crash: v("crash", 0), bad: 0 },
        items,
        hops: v("hops", 2),
        log: g("log").unwrap_or("nnn".into()).chars().collect(),
        m,
        sick: on("sick", 0),
        clone: on("clone", 0),
        late: on("late", 1),
        blind: on("blind", 1),
        stale: on("stale", 0),
        hang: on("hang", 0),
        forgood: on("forgood", 0),
        work: on("work", 1),
        takes: on("takes", 1),
        two: on("two", 1),
        calm: on("calm", 0),
        puts: on("puts", 0),
        walk: on("walk", 1),
        lands: on("lands", 0),
        wakes: on("wakes", 0),
        ahead: v("ahead", 0),
    }
}

/// Left alone, does the protocol come to rest from every reachable state, in whatever order its steps are taken? The number
/// of states, and of those in a cycle of the protocol's own steps or behind one: 0 is yes. No fairness is assumed.
pub fn comes_to_rest(model: &StoreModel) -> (usize, usize) {
    use std::collections::hash_map::{DefaultHasher, Entry};
    use std::hash::{Hash, Hasher};
    let name = |s: &State| {
        let mut h = DefaultHasher::new();
        s.hash(&mut h);
        h.finish()
    };
    let mut met = std::collections::HashMap::from([(name(&model.init), 0u32)]);
    let mut left = std::collections::VecDeque::from([(0u32, model.init.clone())]);
    let mut steps: Vec<(u32, u32)> = Vec::new();
    while let Some((from, state)) = left.pop_front() {
        let mut actions = Vec::new();
        model.actions(&state, &mut actions);
        for action in actions {
            let Some(next) = model.next_state(&state, action) else { continue };
            let new = met.len() as u32;
            let to = match met.entry(name(&next)) {
                Entry::Occupied(e) => *e.get(),
                Entry::Vacant(e) => {
                    left.push_back((new, next));
                    *e.insert(new)
                }
            };
            if !outside(&action) {
                steps.push((from, to));
            }
        }
    }
    // take away, again and again, the states that no step of what is left leads to: what stays is in a cycle, or behind one
    let mut into = vec![0u32; met.len()];
    steps.iter().for_each(|(_, to)| into[*to as usize] += 1);
    steps.sort_unstable();
    let mut free: Vec<u32> = (0..met.len() as u32).filter(|s| into[*s as usize] == 0).collect();
    let mut taken = 0;
    while let Some(s) = free.pop() {
        taken += 1;
        for (_, to) in &steps[steps.partition_point(|e| e.0 < s)..steps.partition_point(|e| e.0 <= s)] {
            into[*to as usize] -= 1;
            if into[*to as usize] == 0 {
                free.push(*to);
            }
        }
    }
    (met.len(), met.len() - taken)
}
