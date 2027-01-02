//! What a node says of itself, what nodes say to one another, and what a member may do.

use crate::item_ledger::{Ack, Answer, Ask, Body, Change, ItemId, ItemRef, PageError, Term};
use crate::election::{self, Rule};
use crate::NodeId;

/// What a node does in its namespace.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Stand {
    /// Its log is being read. It may hold something that nobody else does.
    Opening,
    /// It looks at who is there before it takes a role.
    Candidate,
    /// It will serve, once it holds what its mirrors hold.
    Filling,
    Serving,
    Mirror,
}

/// What a node says of itself, in its advertisement and in [`Request::State`]. Small: about 200 bytes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Claim {
    pub stand: Stand,
    /// The name of its present life, once its store is open.
    pub term: Option<Term>,
    pub configured: bool,
    /// It keeps a log.
    pub logged: bool,
    /// It can take in work: its log takes changes, or it has none; and no store that could serve is blind to it, its stamps being too far ahead.
    pub accepts: bool,
    /// It knows nothing: neither an item nor a completion.
    pub empty: bool,
    pub held: u64,
    pub newest: Option<ItemId>,
    pub digest: u128,
    /// A mirror: whom it follows, and the life of that store its last pass ended with. See [`Machine`](super::Machine) for
    /// what may be concluded from it.
    pub follows: Option<NodeId>,
    pub ended: Option<Term>,
    /// The id it issues next.
    pub upcoming: Option<ItemId>,
    /// Its history is complete: nothing was lost with a damaged log, or that has been made up for.
    pub whole: bool,
    /// Whose stores it has taken in whole, a few at most.
    pub knows: Vec<Knows>,
}

/// A mirror took in all that `node` held, in its life `term` if the last pass over that one was whole; and, if `before`, in an
/// earlier one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Knows {
    pub node: NodeId,
    pub term: Option<Term>,
    pub before: bool,
}

impl Claim {
    /// What the driver advertises while it reads the log, before there is a machine.
    pub fn opening(configured: bool) -> Claim {
        Claim { stand: Stand::Opening, term: None, configured, logged: true, accepts: false, empty: true, held: 0, newest: None, digest: 0, follows: None, ended: None, upcoming: None, whole: false, knows: Vec::new() }
    }

    /// It has taken in all that the store of `node` holds in its life `term`.
    pub(super) fn holds_all_of(&self, node: &NodeId, term: Term) -> bool {
        self.knows.iter().any(|k| k.node == *node && k.term == Some(term))
    }

    /// It lost nothing, and holds something: a store that can serve as it is.
    pub(super) fn is_sound(&self) -> bool {
        self.whole && !self.empty
    }

    /// It is a mirror of `node` whose pass has ended with the life `term`.
    pub(super) fn has_ended(&self, node: &NodeId, term: Term) -> bool {
        self.stand == Stand::Mirror && self.follows.as_ref() == Some(node) && self.ended == Some(term)
    }
}

/// **Who stands**, of two nodes of `ring`: one whose log accepts before one whose log refuses; one that lost nothing and holds
/// something, before one with a damaged log, before an empty one; of two mirrors, one that lost nothing and has taken in a
/// primary's whole store before one that has not; a configured one before another; one with a log before one without; then the
/// ring's own order. Every node ranks alike.
///
/// An empty store stands after a damaged one because it would serve without what that one still has, and nobody would hear of
/// the loss.
pub fn stands_before(ring: &str, a: (&NodeId, &Claim), b: (&NodeId, &Claim)) -> bool {
    let mirrors = a.1.stand == Stand::Mirror && b.1.stand == Stand::Mirror;
    let class = |c: &Claim| if c.is_sound() { 0 } else if c.whole { 2 } else { 1 };
    let key = |c: &Claim| (!c.accepts, if mirrors { 0 } else { class(c) }, mirrors && !c.whole, mirrors && c.knows.is_empty(), c.empty, !c.configured, !c.logged);
    match key(a.1).cmp(&key(b.1)) {
        std::cmp::Ordering::Equal => a.0 != b.0 && election::winner(ring, &[a.0.clone(), b.0.clone()], Rule::Rendezvous) == Some(a.0),
        order => order.is_lt(),
    }
}

/// The node a caller should go to: the one that stands first of those that serve.
pub fn choose<'v>(ring: &str, view: impl IntoIterator<Item = (&'v NodeId, &'v Claim)>) -> Option<&'v NodeId> {
    first(ring, view, |c| c.stand == Stand::Serving).map(|(n, _)| n)
}

/// The first in rank of those in `view` that `which` picks.
pub(super) fn first<'v>(ring: &str, view: impl IntoIterator<Item = (&'v NodeId, &'v Claim)>, which: impl Fn(&Claim) -> bool) -> Option<(&'v NodeId, &'v Claim)> {
    view.into_iter().filter(|(_, c)| which(c)).reduce(|a, b| if stands_before(ring, b, a) { b } else { a })
}

/// How long an item is still leased, in milliseconds from now: clocks are not shared, so a message that is late lengthens a
/// lease by as much. Each life of a store is told once.
pub type Lease = (ItemRef, u64);

/// One message. Each has an answer of its own, matched by a random nonce.
#[derive(Clone, Debug)]
pub enum Request<B> {
    /// What the sender is, asking the same. `list`: from now on keep what changes and send it to me.
    State { claim: Claim, list: bool },
    /// A question of a pass, with the leases the asker has on the items it lists.
    Compare { ask: Ask, leases: Vec<Lease> },
    /// Changes: the sending half of a pass, or a list's. `to`: the life of the store they are for. `of`: the life of the store
    /// that sends them. A primary that lost its log may have sent some before it did, and its mirror must not take those for
    /// something that the primary holds.
    Values { to: Term, of: Term, changes: Vec<Change<B>>, leases: Vec<Lease> },
    /// The sender's store, in its life `of`, stops. `you`: it asks the receiver to serve from now on. The answer is what the
    /// receiver is, or no.
    Leaves { of: Term, you: bool },
}

#[derive(Clone, Debug)]
pub enum Reply<B> {
    /// `list`: the number of the list kept for the asker, if there is one. Another number: a list was given up in between.
    State { claim: Claim, list: Option<u64> },
    Compare(Answer<B>),
    Values(Ack),
    No(Refusal),
}

/// Why a request was refused. Nothing was done.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// This node does not serve, or does not follow the sender.
    NotMine(Stand),
    /// It was for another life of this store.
    OtherLife,
    /// This mirror has not agreed with that life of its primary yet: send it again.
    NotYet,
    /// The log did not take the changes.
    Log,
    /// The message breaks a rule of the pages.
    Page(PageError),
    /// A member that may not do this. See [`Act`].
    NotAllowed,
}

/// What a node may be asked to let another do.
///
/// **Every member may do all of it: claims of a role are not signed.** One function in this module decides, and nothing else.
///
/// So any member of the fleet can
///
/// - advertise that it serves, is configured and holds something: callers go to it, and honest primaries copy all their items
///   to it and give way. It can then answer nothing, or falsely;
/// - advertise as a mirror or as opening and never compare: a node that fills waits for it up to the limit, at each start;
///   ask for one page after another and never end, and it waits for as long;
/// - say that its pass has ended when it has not: that node then serves without what the member holds;
/// - read every item with its content ([`Act::Compare`]);
/// - send false completions, which delete items at every node, items that nobody put, another content for an item, which may
///   stand in the place of the first, or a content under a fingerprint that is not its own, which two stores do not notice, and leases, which hold items back until they run out ([`Act::Values`]).
///
/// It cannot use up a store's ids, win against a working store while it says that it is empty, or make a store take back an
/// item that it knows completed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Act {
    /// Be believed in what it advertises and says of itself.
    Claim,
    /// Read every item, by a pass.
    Compare,
    /// Change what this store holds.
    Values,
}

/// The one place that decides what a member may do, for now with yes: see [`Act`] for what follows from that.
pub(super) fn may(_node: &NodeId, _act: Act) -> bool {
    true
}

/// The most a message may take on the wire, by its parts: an entry for each item, run or lease.
impl<B: Body> Request<B> {
    pub fn size(&self) -> usize {
        let of = |changes: &[Change<B>]| changes.iter().map(|c| crate::item_ledger::ENTRY_BYTES + if let Change::Live { body, .. } = c { body.size() } else { 0 }).sum::<usize>();
        match self {
            Request::State { .. } | Request::Leaves { .. } => 512,
            Request::Compare { ask, leases } => ask.size() + LEASE_BYTES * leases.len(),
            Request::Values { changes, leases, .. } => of(changes) + LEASE_BYTES * leases.len(),
        }
    }
}

/// An id, a hop and a time.
pub const LEASE_BYTES: usize = 16 + 4 + 8;
