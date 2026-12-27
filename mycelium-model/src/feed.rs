//! **How two stores of the item ledger come into step while both take in work** (`mycelium::item_ledger`): one makes a
//! pass over the ids up to an *end*, and each keeps a *list* of the ids that changed at it for the other.
//!
//! New ids sort last, so a pass without an end never catches a store that grows faster than it is read. With an end, an item
//! that is born after the end was taken is not read by the pass; the list has to bring it. The rule checked here is the
//! order: **a store begins its list first, and reads its newest id after that or in the same step.** At rest the two stores
//! are then equal. Each of [`Fault`]'s orders loses an item.
//!
//! A list's entry stays until its message is answered, so a lost message is sent again. What a store learns from the other is
//! not put on the list for it. What this leaves out: two contents, hops, refusals, leases and roles.

use stateright::{Model, Property};

/// How many ids there are. They are given out in order, to whichever store takes in the next item.
pub const IDS: usize = 4;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fault {
    None,
    /// The store that is asked reads its newest id, and begins its list in a later step.
    EndBeforeList,
    /// The asking store, which takes in work too, reads its newest id before it begins its list.
    OwnEndBeforeList,
    /// The asking store takes the other's newest id for the end, and does not look at its own.
    OnlyTheirEnd,
    /// A list that was dropped is not told to the store it was for.
    SilentDrop,
    /// An entry leaves the list when its message is sent, not when it is answered.
    EntryGoneWhenSent,
    /// An answer takes an entry away though the item has changed again since it was sent.
    AnswerTakesNewer,
    /// A begin that comes twice, or late, empties the list that there is.
    BeginClears,
}

/// 0: unknown; 1: live; 2: done.
type Values = [u8; IDS];

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct State {
    /// What each store holds. Store 0 asks.
    pub holds: [Values; 2],
    /// Ids given out.
    pub born: u8,
    /// The ids that changed at each store and are to be sent to the other, once the store has a list.
    pub list: [Option<[bool; IDS]>; 2],
    /// The message under way from each store's list: an id, and what stood under it when it was sent.
    pub sent: [Option<(u8, u8)>; 2],
    /// How often store 1 dropped its list, and which of its lists store 0's pass belongs to.
    pub dropped: u8,
    pub lost: u8,
    pub pass_of: u8,
    pub pass: Pass,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Pass {
    /// Not begun.
    None,
    /// The other store has read its newest id (`end`: one past it); the reply is under way.
    Asked { end: u8 },
    /// Walking: `at` is the next id, `read` what both held under it when it was asked about.
    At { at: u8, end: u8, read: Option<(u8, u8)> },
    Over,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    /// A store takes in an item, or finishes one: the outside.
    Birth(usize),
    Finish(usize, usize),
    /// The rest is the protocol's.
    Ask,
    ListLate(usize),
    Begin,
    Read,
    Apply,
    Send(usize, usize),
    Arrive(usize),
    /// Store 1 gives up its list, which grew too long.
    Drop,
    /// A list's message is lost, and its sender gives up waiting: the outside.
    Lose(usize),
    Again,
    /// The message that asks for a list arrives once more.
    AskedTwice,
}

pub struct FeedModel {
    pub fault: Fault,
    /// Which stores take in work once the pass may have begun.
    pub works: [bool; 2],
    pub drops: u8,
    pub losses: u8,
}

fn newest(values: &Values) -> u8 {
    values.iter().rposition(|v| *v > 0).map_or(0, |i| i as u8 + 1)
}

impl FeedModel {
    /// The other store's value: held if it is larger, and not listed, for the other has it.
    fn learn(s: &mut State, at: usize, id: usize, value: u8) {
        s.holds[at][id] = s.holds[at][id].max(value);
    }

    fn change(&self, s: &mut State, at: usize, id: usize, value: u8) {
        if value > s.holds[at][id] {
            s.holds[at][id] = value;
            if let Some(list) = &mut s.list[at] {
                list[id] = true;
            }
        }
    }

    fn protocol(&self, s: &State) -> Vec<Action> {
        let mut out = Vec::new();
        match &s.pass {
            Pass::None => out.push(Action::Ask),
            Pass::Asked { .. } => out.push(Action::Begin),
            Pass::At { at, end, read: None } if at < end => out.push(Action::Read),
            Pass::At { .. } => out.push(Action::Apply),
            Pass::Over => {
                if s.pass_of != s.dropped && self.fault != Fault::SilentDrop {
                    out.push(Action::Again);
                }
            }
        }
        for from in 0..2 {
            if s.list[from].is_none() && s.pass != Pass::None {
                out.push(Action::ListLate(from));
            }
            match s.sent[from] {
                Some(_) => out.push(Action::Arrive(from)),
                None => out.extend((0..IDS).filter(|id| s.list[from].is_some_and(|l| l[*id])).map(|id| Action::Send(from, id))),
            }
        }
        out
    }

    /// Nothing is left for the two stores to do.
    pub fn at_rest(&self, s: &State) -> bool {
        self.protocol(s).is_empty()
    }
}

impl Model for FeedModel {
    type State = State;
    type Action = Action;

    fn init_states(&self) -> Vec<State> {
        // each store holds one item that the other does not know
        vec![State { holds: [[1, 0, 0, 0], [0, 1, 0, 0]], born: 2, list: [None; 2], sent: [None; 2], dropped: 0, lost: 0, pass_of: 0, pass: Pass::None }]
    }

    fn actions(&self, s: &State, out: &mut Vec<Action>) {
        for at in (0..2).filter(|at| self.works[*at]) {
            if usize::from(s.born) < IDS {
                out.push(Action::Birth(at));
            }
            out.extend((0..IDS).filter(|id| s.holds[at][*id] == 1).map(|id| Action::Finish(at, id)));
        }
        if s.dropped < self.drops && s.list[1].is_some_and(|l| l.contains(&true)) {
            out.push(Action::Drop);
        }
        if s.lost < self.losses {
            out.extend((0..2).filter(|from| s.sent[*from].is_some()).map(Action::Lose));
        }
        // seen once is seen as often as it may come: a list that is kept does not change by it
        if self.fault == Fault::BeginClears && s.list[1].is_some_and(|l| l.contains(&true)) {
            out.push(Action::AskedTwice);
        }
        out.extend(self.protocol(s));
    }

    fn next_state(&self, last: &State, action: Action) -> Option<State> {
        let mut s = last.clone();
        match action {
            Action::Birth(at) => {
                let id = usize::from(s.born);
                s.born += 1;
                self.change(&mut s, at, id, 1);
            }
            Action::Finish(at, id) => self.change(&mut s, at, id, 2),
            Action::Ask | Action::Again => {
                // the asking store takes in work of its own: its list first
                if self.fault != Fault::OwnEndBeforeList {
                    s.list[0].get_or_insert_default();
                }
                // one step at the other store: its list, then its newest id, and the number of the list
                if self.fault != Fault::EndBeforeList {
                    s.list[1].get_or_insert_default();
                }
                s.pass_of = s.dropped;
                s.pass = Pass::Asked { end: newest(&s.holds[1]) };
            }
            Action::ListLate(at) => {
                s.list[at] = Some(Default::default());
            }
            Action::Begin => {
                let Pass::Asked { end } = s.pass else { return None };
                let own = if self.fault == Fault::OnlyTheirEnd { 0 } else { newest(&s.holds[0]) };
                s.pass = Pass::At { at: 0, end: end.max(own), read: None };
            }
            Action::Read => {
                let Pass::At { at, read, .. } = &mut s.pass else { return None };
                *read = Some((last.holds[0][usize::from(*at)], last.holds[1][usize::from(*at)]));
            }
            Action::Apply => {
                let Pass::At { at, end, read } = s.pass.clone() else { return None };
                if let Some((ours, theirs)) = read {
                    let id = usize::from(at);
                    Self::learn(&mut s, 0, id, theirs);
                    Self::learn(&mut s, 1, id, ours);
                    s.pass = Pass::At { at: at + 1, end, read: None };
                } else {
                    s.pass = Pass::Over;
                }
            }
            Action::Send(from, id) => {
                s.sent[from] = Some((id as u8, s.holds[from][id]));
                if self.fault == Fault::EntryGoneWhenSent
                    && let Some(list) = &mut s.list[from]
                {
                    list[id] = false;
                }
            }
            Action::Arrive(from) => {
                let (id, value) = s.sent[from].take()?;
                let id = usize::from(id);
                Self::learn(&mut s, 1 - from, id, value);
                // answered: the entry goes, unless the item changed again meanwhile
                if self.fault != Fault::EntryGoneWhenSent
                    && (s.holds[from][id] == value || self.fault == Fault::AnswerTakesNewer)
                    && let Some(list) = &mut s.list[from]
                {
                    list[id] = false;
                }
            }
            Action::AskedTwice => s.list[1] = Some(Default::default()),
            Action::Lose(from) => {
                s.sent[from] = None;
                s.lost += 1;
            }
            Action::Drop => {
                s.dropped += 1;
                s.list[1] = Some(Default::default());
                // a message under way from the old list may still arrive
            }
        }
        Some(s)
    }

    fn properties(&self) -> Vec<Property<Self>> {
        vec![
            Property::always(EQUAL, |m: &FeedModel, s: &State| !m.at_rest(s) || s.holds[0] == s.holds[1]),
            Property::always("nothing is held that was not born", |_, s: &State| {
                s.holds.iter().all(|h| h[usize::from(s.born)..].iter().all(|v| *v == 0))
            }),
            Property::sometimes(LATE, |m: &FeedModel, s: &State| {
                m.at_rest(s) && usize::from(s.born) == IDS && s.holds[0][IDS - 1] == 2
            }),
        ]
    }
}

/// At rest the two stores hold the same.
pub const EQUAL: &str = "at rest: the two stores are equal";
/// Reached: rest with an item that was born last and is finished.
pub const LATE: &str = "rest with the last item born and finished";
