//! One pass over another store, in the steps of its messages.
//!
//! A log that refuses changes makes it one-sided, and it goes on: what a store holds it can always send.

use super::claim::{Lease, Refusal, Reply, Request};
use super::machine::{Effect, Here};
use crate::NodeId;
use crate::item_ledger::{Ack, Ask, Body, Change, ItemId, ItemRef, Limits, PageError, Pass, Standing, Unconfirmed};
use std::collections::{HashSet, VecDeque};

/// The longest wait for one answer: where a page is one item already, only more time can help.
pub const LONGEST_WAIT_MS: u64 = 60_000;
/// Answers in a row before a page grows again.
const STEADY: u32 = 8;

/// How much is asked for at once, and for how long. A link that is too slow gets half; down at one entry, more time.
#[derive(Clone, Debug)]
pub(super) struct Pace {
    pub limits: Limits,
    pub wait_ms: u64,
    most: Limits,
    least_wait_ms: u64,
    steady: u32,
}

impl Pace {
    pub fn new(most: Limits, wait_ms: u64) -> Pace {
        Pace { limits: most, wait_ms, most, least_wait_ms: wait_ms, steady: 0 }
    }

    pub fn answered(&mut self) {
        self.steady += 1;
        if self.steady >= STEADY {
            self.steady = 0;
            self.wait_ms = (self.wait_ms / 2).max(self.least_wait_ms);
            self.limits = Limits::new((self.limits.entries * 2).min(self.most.entries), (self.limits.bytes * 2).min(self.most.bytes));
        }
    }

    pub fn unanswered(&mut self) {
        self.steady = 0;
        if self.at_least() {
            self.wait_ms = (self.wait_ms * 2).min(LONGEST_WAIT_MS);
        } else {
            self.limits = Limits::new((self.limits.entries / 2).max(1), (self.limits.bytes / 2).max(1));
        }
    }

    /// One entry at a time.
    pub fn at_least(&self) -> bool {
        self.limits.entries <= 1
    }
}

/// The leases that one life of a store has been told of. Told once: that store may since have given the item back.
#[derive(Debug, Default)]
pub(super) struct Told(HashSet<ItemRef>);

impl Told {
    /// Every lease that runs here and that life has not been told of.
    pub fn running<B>(&self, here: &Here<'_, B>) -> Vec<Lease> {
        here.leases.running().into_iter().filter(|(at, _)| !self.0.contains(at)).collect()
    }

    fn untold<B>(&self, here: &Here<'_, B>, items: impl Iterator<Item = ItemRef>) -> Vec<Lease> {
        items.filter(|at| !self.0.contains(at)).filter_map(|at| here.leases.left_ms(at).map(|ms| (at, ms))).collect()
    }

    pub fn told<'l>(&mut self, leases: impl Iterator<Item = &'l Lease>) {
        self.0.extend(leases.map(|l| l.0));
    }
}

#[derive(Debug)]
enum Stage<B> {
    Asked { call: u64, ask: Ask, leases: Vec<Lease> },
    Writing { write: u64, then: Unconfirmed, send: VecDeque<Vec<Change<B>>> },
    Sending { call: u64, then: Unconfirmed, leases: Vec<Lease>, left: VecDeque<Vec<Change<B>>>, acks: Vec<Ack> },
    /// Between two steps, or stopped at one: [`Copy::go_on`] asks again from the same place.
    Still,
}

/// How a copy stands after a step.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Went {
    On,
    /// It is stopped at a place, and may go on from there later.
    Stopped,
    Over,
    /// The other store has begun another life, or does not serve: begin a new one.
    Lost,
}

/// A pass and the message or the write it waits for: one at a time.
#[derive(Debug)]
pub(super) struct Copy<B> {
    pub of: NodeId,
    pub pass: Pass,
    pub pace: Pace,
    /// Where it is, and whether anything got through since it came there.
    pub at: ItemId,
    pub stuck: bool,
    /// This store has taken in all that the other had to give so far, and the other all that this one had.
    pub took: bool,
    pub gave: bool,
    stage: Stage<B>,
}

impl<B: Body> Copy<B> {
    pub fn new(of: NodeId, pass: Pass, pace: Pace) -> Copy<B> {
        Copy { of, pass, pace, at: ItemId::FIRST, stuck: false, took: true, gave: true, stage: Stage::Still }
    }

    pub fn is_still(&self) -> bool {
        matches!(self.stage, Stage::Still)
    }

    /// Ask about the next range, unless something is under way.
    pub fn go_on(&mut self, here: &Here<'_, B>, told: &Told, next: &mut u64, out: &mut Vec<Effect<B>>) -> Went {
        if !self.is_still() {
            return Went::On;
        }
        let Some(mut ask) = self.pass.ask(here.ledger, &self.pace.limits) else { return Went::Over };
        if !self.gave {
            ask.done.clear(); // its log refuses them: without them it can answer
        }
        self.at = ask.from;
        let leases = told.untold(here, ask.live.iter().map(|t| t.at));
        *next += 1;
        out.push(Effect::Send { call: *next, to: self.of.clone(), request: Request::Compare { ask: ask.clone(), leases: leases.clone() }, wait_ms: self.pace.wait_ms });
        self.stage = Stage::Asked { call: *next, ask, leases };
        Went::On
    }

    pub fn waits_for_call(&self, id: u64) -> bool {
        matches!(&self.stage, Stage::Asked { call, .. } | Stage::Sending { call, .. } if *call == id)
    }

    pub fn waits_for_write(&self, id: u64) -> bool {
        matches!(&self.stage, Stage::Writing { write, .. } if *write == id)
    }

    /// The reply to the message under way. `None`: none came.
    pub fn replied(&mut self, here: &Here<'_, B>, reply: Option<Reply<B>>, told: &mut Told, next: &mut u64, out: &mut Vec<Effect<B>>) -> Went {
        let stage = std::mem::replace(&mut self.stage, Stage::Still);
        match (stage, reply) {
            (_, None) => {
                self.stuck = self.pace.at_least();
                self.pace.unanswered();
                if self.stuck {
                    return Went::Stopped; // one item gets no answer: the next look asks again, and waits longer
                }
                self.go_on(here, told, next, out)
            }
            (_, Some(Reply::No(Refusal::OtherLife | Refusal::NotMine(_) | Refusal::NotAllowed))) => Went::Lost,
            (Stage::Asked { ask, .. }, Some(Reply::No(Refusal::Log))) if !ask.done.is_empty() => {
                self.gave = false;
                self.go_on(here, told, next, out)
            }
            (Stage::Sending { then, .. }, Some(Reply::No(Refusal::Log))) => {
                self.gave = false;
                self.confirm(here, then.unsent(), &[], told, next, out)
            }
            // it could not read this, or not yet: later, from the same place
            (_, Some(Reply::No(_))) => Went::Stopped,
            (Stage::Asked { ask, leases, .. }, Some(Reply::Compare(answer))) => {
                // On an item that the other store did not have, a lease goes with the item. What is behind the answer's end is
                // asked about again.
                told.told(leases.iter().filter(|(at, _)| answer.to.is_none_or(|to| at.id < to) && !answer.want.contains(at)));
                match self.pass.take(here.ledger, &ask, answer, &here.judge(), &self.pace.limits) {
                    Err(PageError::OtherLife) => Went::Lost,
                    Err(_) => Went::Stopped,
                    Ok(step) => {
                        self.pace.answered();
                        self.stuck = false;
                        let send: VecDeque<_> = step.send.into();
                        if step.changes.is_empty() {
                            return self.send(here, step.then, send, Vec::new(), told, next, out);
                        }
                        *next += 1;
                        out.push(Effect::Write { write: *next, changes: step.changes });
                        self.stage = Stage::Writing { write: *next, then: step.then, send };
                        Went::On
                    }
                }
            }
            (Stage::Sending { then, leases, left, mut acks, .. }, Some(Reply::Values(ack))) => {
                told.told(leases.iter());
                self.pace.answered();
                self.stuck = false;
                acks.push(ack);
                self.send(here, then, left, acks, told, next, out)
            }
            _ => Went::Stopped, // an answer to another question
        }
    }

    /// The write under way was made, or refused by the log.
    pub fn written(&mut self, here: &Here<'_, B>, ok: bool, told: &mut Told, next: &mut u64, out: &mut Vec<Effect<B>>) -> Went {
        match std::mem::replace(&mut self.stage, Stage::Still) {
            Stage::Writing { then, send, .. } => {
                self.took &= ok;
                self.send(here, then, send, Vec::new(), told, next, out)
            }
            _ => Went::Stopped,
        }
    }

    fn confirm(&mut self, here: &Here<'_, B>, then: Unconfirmed, acks: &[Ack], told: &Told, next: &mut u64, out: &mut Vec<Effect<B>>) -> Went {
        match self.pass.confirm(then, acks) {
            Ok(()) => self.go_on(here, told, next, out),
            Err(PageError::OtherLife) => Went::Lost,
            Err(_) => Went::Stopped,
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn send(&mut self, here: &Here<'_, B>, then: Unconfirmed, mut left: VecDeque<Vec<Change<B>>>, acks: Vec<Ack>, told: &Told, next: &mut u64, out: &mut Vec<Effect<B>>) -> Went {
        if !self.gave {
            return self.confirm(here, then.unsent(), &[], told, next, out);
        }
        let Some(changes) = left.pop_front() else {
            return self.confirm(here, then, &acks, told, next, out);
        };
        let leases = told.untold(here, changes.iter().filter_map(|c| if let Change::Live { at, .. } = c { Some(*at) } else { None }));
        *next += 1;
        out.push(Effect::Send { call: *next, to: self.of.clone(), request: Request::Values { to: self.pass.of(), of: here.ids.term(), changes, leases: leases.clone() }, wait_ms: self.pace.wait_ms });
        self.stage = Stage::Sending { call: *next, then, leases, left, acks };
        Went::On
    }
}

/// The leases of a message that hold here: of items that stand live at that hop.
pub(super) fn that_hold<B: Body>(here: &Here<'_, B>, leases: Vec<Lease>) -> impl Iterator<Item = Lease> {
    leases.into_iter().filter(|(at, _)| here.ledger.value(at.id).is_some_and(|v| v.hop == at.hop && matches!(v.standing, Standing::Live(_))))
}
