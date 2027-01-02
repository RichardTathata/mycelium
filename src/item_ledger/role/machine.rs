//! The machine: one node's role, as a function of what it is told.

use super::claim::{Act, Claim, Knows, LEASE_BYTES, Lease, Refusal, Reply, Request, Stand, first, may, stands_before};
use super::copy::{Copy, Pace, Told, Went, ends, that_hold};
use super::list::{LIST_IDS, List};
use super::peers::Peers;
use super::sight::{LAPSE_LOOKS, view_counts_ms};
use super::status::{Behind, Counters, Status, Warning};
use crate::NodeId;
use crate::election::{FirstLook, RivalWatch};
use crate::item_ledger::{Body, Change, ENTRY_BYTES, IdSource, ItemId, ItemRef, Judge, Ledger, Limits, Pass, Term};
use std::collections::{BTreeSet, HashMap, VecDeque};
use std::time::Duration;

/// A configured node with a history listens this long at most before it serves. Not longer with a longer look: what counts is
/// the first exchange with the first peer, which brings the others' advertisements, and each such start waits for it. It is
/// the floor that the first election's settling has too.
pub const FIRST_HEARING_MS: u64 = 2_000;
// Two kinds of limits. **In looks:** what counts is how many times an advertisement was not renewed, or was seen. A shorter look
// makes these shorter, which is what it is for. **In milliseconds:** how long a store may take to do something, or how often a
// question that costs something is asked. A shorter look does not change these.

/// A store that fills serves after this long without progress, whoever is missing.
pub const FILL_MS: u64 = 100_000;
/// And one that has a history of its own after this long in all, though it is still given something: it can serve, and what it
/// is given then comes while it does.
pub const FILL_TOTAL_MS: u64 = 300_000;
/// A primary that is not seen for this many looks in a row is gone.
pub const GONE_LOOKS: u32 = 2;
/// One that was never seen may only be late: how long a mirror waits for the first one.
pub const NEVER_SEEN_MS: u64 = 100_000;
/// A mirror that sees a better one waits this much longer before it takes the role.
pub const BETTER_MIRROR_LOOKS: u32 = 2;
/// A store that stops goes on with the mirrors that have answered when others have not for this long.
pub const STOP_WAITS_MS: u64 = 700;
/// How often a mirror compares digests.
pub const COMPARE_MS: u64 = 30_000;
/// Differences in a row before a pass. A store under work differs at any one moment.
pub const DIFFERENCES: u32 = 4;
/// The most differences in a row that a mirror asks for, once passes did not bring it into step.
pub const MOST_DIFFERENCES: u32 = 32;
/// A primary whose log refuses changes for this long lets a mirror take over.
pub const REFUSED_MS: u64 = 30_000;
/// How often the last leases are sent before a node that gives way goes on without an answer, and how many looks it waits in
/// all: while it does, nobody may be serving.
const LEAVE_TRIES: u32 = 3;
const LEAVE_LOOKS: u64 = 2;
/// A primary that sees another serve for this many looks, one that should give way, tells it: that one may not see this one.
pub const TELL_LOOKS: u32 = 3;
/// How many stores a mirror remembers to have taken in whole.
const KNOWS: usize = 4;
/// A node that is not heard for this long counts for nothing: four compares.
pub const SILENT_MS: u64 = 4 * COMPARE_MS;

/// What the operator asked this node to be.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    Auto,
    Primary,
    Mirror,
}

#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct RoleConfig {
    pub node: NodeId,
    /// The namespace's election ring, e.g. `tuple/orders.primary`.
    pub ring: String,
    pub part: Part,
    /// The store keeps a log.
    pub logged: bool,
    /// Serve at once though the store is empty: a new namespace.
    pub start_empty: bool,
    /// Between two looks: the advertisement's refresh.
    pub look_ms: u64,
    /// How long to wait for an answer at first.
    pub wait_ms: u64,
    /// **1, but in a test**, which cannot wait for minutes: every limit that is a time is divided by it.
    pub hurry: u64,
    pub limits: Limits,
    /// The damaged file that the operator accepts as lost, by the name it was kept under (`damaged-<16 digits>`). The next
    /// damage has another name, so a setting that was left on accepts nothing new.
    pub accept_incomplete: Option<String>,
}

impl RoleConfig {
    pub fn new(node: NodeId, ring: impl Into<String>, part: Part, look: Duration) -> RoleConfig {
        let look_ms = look.as_millis() as u64;
        RoleConfig {
            node,
            ring: ring.into(),
            part,
            logged: false,
            start_empty: false,
            look_ms,
            wait_ms: look_ms.clamp(1_000, 5_000),
            hurry: 1,
            limits: Limits::default(),
            accept_incomplete: None,
        }
    }
}

/// Who has which item, as the companion knows it.
pub trait Leases {
    /// How long the item is still leased, if it is.
    fn left_ms(&self, at: ItemRef) -> Option<u64>;

    /// Every lease that runs.
    fn running(&self) -> Vec<Lease>;
}

/// What the machine may read in a step. It changes none of it.
pub struct Here<'a, B> {
    pub ledger: &'a Ledger<B>,
    pub ids: &'a IdSource,
    pub leases: &'a dyn Leases,
    pub log_accepts: bool,
    /// The log says that part of the history is lost.
    pub incomplete: bool,
    /// A clock that only goes forward, and the wall clock.
    pub now_ms: u64,
    pub wall_ms: u64,
}

impl<B> Here<'_, B> {
    pub(super) fn judge(&self) -> Judge<'_> {
        Judge::new(self.wall_ms, self.ids)
    }
}

#[derive(Debug)]
pub enum Input<B> {
    /// Once a [`RoleConfig::look_ms`], and at once when the first other node is heard.
    Look(Look),
    Request { token: u64, from: NodeId, request: Request<B> },
    /// The answer to an [`Effect::Send`], or `None` when it did not come in time. Once for each.
    Reply { call: u64, reply: Option<Reply<B>> },
    /// An [`Effect::Write`] is logged and applied, or refused and neither.
    Written { write: u64, ok: bool },
    /// These items changed here by a caller's work: given **after** the change was applied. Not for an [`Effect::Write`].
    Changed(Vec<ItemId>),
    /// The new term is drawn.
    Drawn,
    /// This store stops: callers are shut out for good, and no write of theirs is under way. See [`Machine::has_left`].
    Stop,
}

/// What a node sees of the others. [`Sight`](super::Sight) makes it.
#[derive(Clone, Debug, Default)]
pub struct Look {
    /// Every other node whose advertisement counts now, and how often it has been seen to be written.
    pub others: Vec<(NodeId, Claim, u64)>,
    /// Another node was heard in this run, or there is none to hear (`election::has_peers`).
    pub heard: bool,
    /// There is none to hear.
    pub alone: bool,
    /// How long a first view has to settle, as things are now (`election::settle`).
    pub settle_ms: u64,
    /// This node finds its own advertisement, of its present life. If not, that it sees nobody says nothing.
    pub sees_itself: bool,
    /// A store that could serve and may not see this one, whose stamps are this many milliseconds ahead of its own.
    pub ahead_of: Option<(NodeId, u64)>,
}

/// What the driver does, in this order, before it gives the machine anything else but [`Input::Reply`] and
/// [`Input::Written`].
#[derive(Debug)]
pub enum Effect<B> {
    Send { call: u64, to: NodeId, request: Request<B>, wait_ms: u64 },
    Answer { token: u64, reply: Reply<B> },
    /// Log these changes and apply them, all or none.
    Write { write: u64, changes: Vec<Change<B>> },
    /// Draw a new term for this store's ids, then [`Input::Drawn`].
    NewTerm,
    /// Tell the log that the history is whole again. Asked for in each step until [`Here::incomplete`] says so.
    MadeWhole,
    /// [`Machine::claim`] has changed: write it now, not at the next refresh.
    Advertise,
    Doors(Doors),
    /// Another store granted this item, and that lease still runs: do not grant it before it ends. Where a lease of this
    /// store runs too, the longer one counts.
    Lease(Lease),
    Warn(Warning),
    /// Something was said that may open this store. Read the messages that wait, and then look at once: **a store that fills opens in a look
    /// alone**, for another may serve by now, and have said so.
    Look,
}

/// Whether callers are served.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Doors {
    Open,
    /// Parked callers are woken, and told where to go if that is known.
    Shut { why: Stand, ask_instead: Option<NodeId> },
}

#[derive(Debug)]
enum Way<B> {
    /// Nobody stands before this node.
    None,
    Asking { call: u64, to: NodeId },
    Copying(Box<Copy<B>>),
    /// The copy is over: does it still serve?
    Again { call: u64, to: NodeId },
    /// The doors are shut. What changed since, and every lease that runs, go to the one that takes over, if there is one.
    /// `serves`: it serves already, and this node will follow it; if not, it is a mirror that will take the role. `early`: the
    /// leases went while changes were still on their way. One of an item that is not there yet is not taken: they go again.
    Leaving { call: Option<u64>, to: Option<NodeId>, serves: bool, early: bool, tries: u32, since: u64 },
}

#[derive(Debug)]
struct Fill {
    since_ms: u64,
    /// Something came that this store did not hold. What a mirror takes is no progress: this store is as ready without.
    progress_ms: u64,
    /// It held something when it began.
    history: bool,
    first: Option<FirstLook>,
    /// The mirrors asked once more: each with its call, and whether it said yes.
    asked: Peers<(u64, bool)>,
}

impl Fill {
    /// When it opens, whoever is missing.
    fn limit_ms(&self, hurry: u64) -> u64 {
        let given = self.progress_ms + FILL_MS / hurry;
        if self.history { given.min(self.since_ms + FILL_TOTAL_MS / hurry) } else { given }
    }
}

#[derive(Debug)]
enum Phase<B> {
    Idle,
    Asking(u64),
    Copying(Box<Copy<B>>),
}

#[derive(Debug)]
struct Follow<B> {
    of: Option<NodeId>,
    term: Option<Term>,
    seen_one: bool,
    missing: u32,
    drawing: bool,
    phase: Phase<B>,
    /// The number of the list that the primary keeps for this node, and since which look.
    list: Option<(u64, u64)>,
    ended: Option<Term>,
    needs_pass: bool,
    /// No pass before this time.
    due_ms: u64,
    /// When the present pass began, and how long the last one took: after it the mirror rests as long.
    began_ms: u64,
    took_ms: u64,
    /// The last pass over this life of the primary took in all it held.
    took: bool,
    /// Something landed here since the present pass began, or since the last one, that did not come from the store this node
    /// follows, in the life it follows: that store may lack it.
    foreign: bool,
    compare_at: u64,
    differed: u32,
    patience: u32,
}

impl<B> Follow<B> {
    fn new(of: Option<NodeId>) -> Follow<B> {
        Follow { seen_one: of.is_some(), of, term: None, missing: 0, drawing: false, phase: Phase::Idle, list: None, ended: None, needs_pass: true, due_ms: 0, began_ms: 0, took_ms: 0, took: false, foreign: false, compare_at: 0, differed: 0, patience: DIFFERENCES }
    }
}

#[derive(Debug)]
enum Role<B> {
    /// A configured node: does somebody serve already?
    Hearing { since_ms: u64 },
    Candidate { since_ms: u64, first: FirstLook },
    Filling(Fill),
    Serving { way: Way<B>, refused: u32 },
    Mirror(Follow<B>),
}

/// A write that somebody waits for: what to answer when it is made.
#[derive(Debug)]
struct Owed<B> {
    token: u64,
    reply: Reply<B>,
    leases: Vec<Lease>,
}

/// What a node that steps down tells a mirror that is not its heir: which items are out with workers. One message at a time, each
/// until it is answered.
#[derive(Debug)]
struct Telling {
    to: NodeId,
    life: Term,
    /// The message under way. `None`: the next look sends it again.
    call: Option<u64>,
    tries: u32,
    /// Still to be told, and how many of the first the message under way carries.
    left: VecDeque<ItemRef>,
    carries: usize,
    /// Of those, the items that this mirror had not been sent: a lease on what it does not hold is dropped, so they go along.
    behind: BTreeSet<ItemId>,
}

/// One node's role in its namespace (issues #1176 and #1181): who serves, who mirrors, and how two stores become one.
///
/// **A pure function.** [`step`](Self::step) is told what happened and says what to do. It has no clock, network, log or
/// store of its own, so a test can run any number of them against any schedule. `mycelium-model` holds the design as a model
/// (`store`), and checks this machine against it step by step.
///
/// # The rules
///
/// - **Look before serving.** A configured node with a history listens for its first peer, [`FIRST_HEARING_MS`] at most. An
///   `Auto` node waits for a view that holds still.
/// - **Fill before serving.** A node that takes the role sees who is there. If one of them may know more, it serves only when
///   each has ended a pass with its present term and has said so once more when asked; or after [`FILL_MS`] in which nothing
///   new came, and then it names who is missing. It tells them at once, so that this takes the time of the messages and not of
///   looks. **Also with a history:** a log that is some seconds old offers what was finished since. Then there is a limit in all
///   too, [`FILL_TOTAL_MS`]. It keeps its term when it starts to serve: another would void those passes. A mirror that has
///   not taken in the primary it followed waits for that one too.
/// - **One whose log refuses leaves the role** to one that lost nothing, holds something and can take in work, if it sees one.
/// - **One that stops says so, and asks a mirror to serve.** It sends what they lack and every lease first. The one it asks holds
///   all of it, and takes the role at once. If none does, it asks nobody: they take over after [`GONE_LOOKS`], as after a death,
///   and until then it may be back with what they lack.
/// - **A store that lost part of its log does not serve.** One that lost nothing and holds something does not follow it, but
///   takes the role, and the damaged one follows that one and brings what it has left. Until there is such a one it waits,
///   and only the operator can say otherwise. Who serves names what it cannot make up for ([`Status::lost_at`]).
/// - **Copy, then give way.** A primary that sees one that [stands before](stands_before) it copies to it while it goes on
///   serving, asks again, and only then shuts its doors.
/// - **List first, then the end.** Who is asked for a pass begins to list what changes, and then reads its newest id, in
///   one step.
/// - **A mirror takes changes only from the store it follows, in the life it agreed with.** A message is from one life of a
///   store and for one life of another. Otherwise what a primary sent before it lost its log would make a mirror hold more
///   than "ended" says.
///
/// # What "ended with term T" means
///
/// Everything that this mirror held when that pass began, the store whose life is T holds too, or something further on for
/// the same id, except for completions that it refused and counted. Nothing else: not that the two are equal, not that the
/// mirror holds what the primary does, nothing of another mirror, nor that anything is on a disk.
#[derive(Debug)]
pub struct Machine<B> {
    config: RoleConfig,
    role: Role<B>,
    /// The history is incomplete, and nothing has made up for it.
    hurt: Option<String>,
    /// A pass has made up for what was lost: the log is to say so.
    vouched: bool,
    view: Peers<Claim>,
    looks: u64,
    next: u64,
    lists: Peers<List>,
    list_numbers: u64,
    /// The mirrors whose pass has ended with this life, and the look at which they were last heard.
    compared: Peers<u64>,
    /// Every node that had given all it had to this life before its log was damaged: what it loses is here.
    gave_all: Vec<NodeId>,
    owed: HashMap<u64, Owed<B>>,
    telling: Vec<Telling>,
    /// The items of each write under way, who sent them, and in which life if that is known.
    writing: HashMap<u64, (Vec<ItemId>, NodeId, Option<Term>)>,
    told: (Option<Term>, Told),
    /// Whose stores this one has taken in whole, the last one last.
    knows: Vec<Knows>,
    /// The primary that this node followed and had not taken in when it was gone. Something may be completed there that this
    /// store would offer again.
    lacks: Option<NodeId>,
    /// Nodes that lost something for good: [`Status::lost_at`](super::Status::lost_at).
    lost_at: Vec<NodeId>,
    /// The look at which each other node's advertisement was last there.
    advertised: Peers<u64>,
    /// What others said of themselves in a message, and at which look. **It counts only if it came after the advertisement was
    /// gone:** then that node lives, and a link carries in one direction. One that stops withdraws, and says nothing more.
    said_to_me: Peers<(Claim, u64)>,
    /// The others that serve and should give way to this node, and for how many looks they have been seen.
    lower: Peers<u32>,
    /// The highest term heard of each other node, and at which look. What is below it is of an earlier life, and late. **But a
    /// node without a log whose clock was set back draws a lower term for its present life:** see [`Machine::writes_again`]. And it is
    /// forgotten after [`SILENT_MS`].
    terms: Peers<(Term, u64)>,
    /// Advertisements with a lower term, and how often they had been written when they were first seen so.
    doubted: Peers<(Term, u64)>,
    watch: RivalWatch,
    blind: bool,
    /// As [`Look::ahead_of`]. **Such a store is for the others one that can take in no work**: it stands last, and leaves the role to one that can.
    ahead_of: Option<(NodeId, u64)>,
    counters: Counters,
    since_ms: u64,
    said: Option<(Claim, Doors)>,
    stop: Stop,
    /// When it last looked, by the steady clock and by the wall's.
    looked_at: Option<(u64, u64)>,
    /// Lives that said they have left. Their advertisements may still be about.
    gone: Peers<Term>,
}

/// How far a store that stops has got.
#[derive(Debug)]
enum Stop {
    No,
    /// Its mirrors are being sent what they lack.
    Drain { since_ms: u64 },
    /// They are being told what is out with workers.
    Leases { since_ms: u64 },
    /// They have been told that it leaves. The calls that wait for an answer, with the one that was asked to serve; and who was
    /// asked before and could not.
    Said { calls: Vec<u64>, heir: Option<(u64, NodeId)>, not: Vec<NodeId> },
}

impl<B: Body> Machine<B> {
    /// The store is open. `incomplete`: the damaged file that part of its history was lost with, by the name it was kept under.
    pub fn new(config: RoleConfig, incomplete: Option<String>, now_ms: u64) -> Machine<B> {
        let role = match config.part {
            Part::Primary => Role::Hearing { since_ms: now_ms },
            Part::Auto => Role::Candidate { since_ms: now_ms, first: FirstLook::default() },
            Part::Mirror => Role::Mirror(Follow::new(None)),
        };
        let hurt = incomplete.filter(|name| config.accept_incomplete.as_ref() != Some(name));
        Machine {
            config,
            role,
            hurt,
            vouched: false,
            view: Peers::default(),
            looks: 0,
            next: 0,
            lists: Peers::default(),
            list_numbers: 0,
            compared: Peers::default(),
            gave_all: Vec::new(),
            owed: HashMap::new(),
            telling: Vec::new(),
            writing: HashMap::new(),
            told: (None, Told::default()),
            knows: Vec::new(),
            lacks: None,
            lost_at: Vec::new(),
            advertised: Peers::default(),
            terms: Peers::default(),
            doubted: Peers::default(),
            said_to_me: Peers::default(),
            lower: Peers::default(),
            watch: RivalWatch::default(),
            blind: false,
            ahead_of: None,
            counters: Counters::default(),
            since_ms: now_ms,
            said: None,
            stop: Stop::No,
            looked_at: None,
            gone: Peers::default(),
        }
    }

    /// Take in one thing that happened.
    pub fn step(&mut self, here: &Here<'_, B>, input: Input<B>) -> Vec<Effect<B>> {
        let mut out = Vec::new();
        match input {
            Input::Look(look) => self.look(here, look, &mut out),
            Input::Request { token, from, request } => self.request(here, token, from, request, &mut out),
            Input::Reply { call, reply } => self.replied(here, call, reply, &mut out),
            Input::Written { write, ok } => self.written(here, write, ok, &mut out),
            Input::Changed(ids) => {
                self.landed(None, None); // of a mirror: written as the doors shut
                self.list(here, ids, None, &mut out);
            }
            Input::Stop => self.stop = Stop::Drain { since_ms: here.now_ms },
            Input::Drawn => {
                if self.stops() {
                    self.follow(here, None, &mut out); // the role is not for one that leaves
                } else if matches!(&self.role, Role::Mirror(f) if f.drawing) {
                    // one may have come into sight meanwhile
                    match self.leader(here) {
                        Some((node, _)) => self.follow(here, Some(node), &mut out),
                        None => self.begin(here, true, &Look { heard: true, sees_itself: true, ..Look::default() }, &mut out),
                    }
                }
            }
        }
        if out.iter().any(|e| matches!(e, Effect::NewTerm)) {
            return out; // whatever else there is to say waits for the term
        }
        if self.vouched && here.incomplete && here.log_accepts {
            out.push(Effect::MadeWhole); // again, should the log refuse it now
        }
        self.send_lists(here, &mut out);
        self.stop_on(here, &mut out);
        let said = (self.claim(here), self.doors());
        let same = |a: &Claim, b: &Claim| (a.stand, a.term, a.accepts, a.empty, &a.follows, a.ended, a.whole, &a.knows) == (b.stand, b.term, b.accepts, b.empty, &b.follows, b.ended, b.whole, &b.knows);
        if self.said.as_ref().is_none_or(|s| s.1 != said.1) {
            out.push(Effect::Doors(said.1.clone()));
        }
        if self.said.as_ref().is_none_or(|s| !same(&s.0, &said.0)) {
            out.push(Effect::Advertise);
        }
        self.said = Some(said);
        out
    }

    pub fn stand(&self) -> Stand {
        match &self.role {
            Role::Hearing { .. } | Role::Candidate { .. } => Stand::Candidate,
            Role::Filling(_) => Stand::Filling,
            Role::Serving { .. } => Stand::Serving,
            Role::Mirror(_) => Stand::Mirror,
        }
    }

    /// Whom this node sees, by advertisements and messages: for the tie to the model.
    #[cfg(any(test, feature = "test-util"))]
    pub fn sees(&self) -> Vec<(NodeId, Claim)> {
        self.view.iter().map(|(n, c)| (n.clone(), c.clone())).collect()
    }

    /// What this node says of itself now.
    pub fn claim(&self, here: &Here<'_, B>) -> Claim {
        let follow = if let Role::Mirror(f) = &self.role { Some(f) } else { None };
        Claim {
            stand: self.stand(),
            term: Some(here.ids.term()),
            configured: self.config.part == Part::Primary,
            logged: self.config.logged,
            accepts: self.takes_work(here),
            empty: here.ledger.is_empty(),
            held: here.ledger.live_len() as u64,
            newest: here.ledger.newest(),
            digest: here.ledger.digest(),
            follows: follow.and_then(|f| f.of.clone()),
            ended: follow.and_then(|f| f.ended),
            upcoming: here.ids.upcoming(),
            whole: self.hurt.is_none(),
            knows: self.knows.clone(),
        }
    }

    pub fn doors(&self) -> Doors {
        match &self.role {
            Role::Serving { way: Way::Leaving { to, .. }, .. } => Doors::Shut { why: Stand::Serving, ask_instead: to.clone() },
            Role::Serving { .. } => Doors::Open,
            Role::Mirror(f) => Doors::Shut { why: Stand::Mirror, ask_instead: f.of.clone() },
            _ => Doors::Shut { why: self.stand(), ask_instead: None },
        }
    }

    /// How many changes its mirrors have yet to be sent or to answer.
    pub fn unsent(&self) -> usize {
        if self.stand() == Stand::Serving { self.lists.iter().map(|(_, l)| l.len()).sum() } else { 0 }
    }

    /// When the driver should look again though a look is not due: the end of the first hearing.
    pub fn look_at_ms(&self) -> Option<u64> {
        if let Role::Hearing { since_ms } = self.role { Some(since_ms + FIRST_HEARING_MS) } else { None }
    }

    pub fn status(&self, here: &Here<'_, B>) -> Status {
        let copy = match &self.role {
            Role::Serving { way: Way::Copying(c), .. } | Role::Mirror(Follow { phase: Phase::Copying(c), .. }) => Some(c),
            _ => None,
        };
        let waiting_for = if matches!(self.role, Role::Filling(_) | Role::Serving { .. }) { self.waiting_for() } else { Vec::new() };
        Status {
            stand: self.stand(),
            since_ms: self.since_ms,
            limit_at_ms: if let Role::Filling(f) = &self.role { self.hurt.is_none().then_some(f.limit_ms(self.config.hurry)) } else { None },
            expected: self.view.iter().filter(|(n, _)| waiting_for.contains(n)).map(|(_, c)| c.held).sum(),
            waiting_for,
            held: here.ledger.live_len() as u64,
            done_runs: here.ledger.done_runs() as u64,
            follows: if let Role::Mirror(f) = &self.role { f.of.clone() } else { None },
            giving_way_to: match &self.role {
                Role::Serving { way: Way::Asking { to, .. } | Way::Again { to, .. }, .. } => Some(to.clone()),
                Role::Serving { way: Way::Leaving { to, .. }, .. } => to.clone(),
                Role::Serving { way: Way::Copying(c), .. } => Some(c.of.clone()),
                _ => None,
            },
            stuck_at: copy.filter(|c| c.stuck).map(|c| c.at),
            behind: self
                .lists
                .iter()
                .filter_map(|(n, l)| l.given_up.map(|(look, times)| Behind { node: n.clone(), looks: self.looks - look, lists_dropped: times, waiting: l.len() as u64 }))
                .collect(),
            configured_as_mirror: self.config.part == Part::Primary && self.stand() == Stand::Mirror,
            needs_a_whole_store: self.hurt.is_some() && matches!(self.role, Role::Filling(_)) && !self.view.iter().any(|(_, c)| c.is_sound()),
            lost_at: self.lost_at.clone(),
            incomplete: self.hurt.clone(),
            log_accepts: here.log_accepts,
            ahead_of: self.ahead_of.clone(),
            blind: self.blind,
            rivals: self.watch.stats(),
            counters: self.counters,
        }
    }

    // ── looking ──

    fn look(&mut self, here: &Here<'_, B>, look: Look, out: &mut Vec<Effect<B>>) {
        let Look { others, sees_itself, .. } = &look;
        self.looks += 1;
        let looks_now = self.looks;
        self.wake_up(here);
        if let (None, Some((of, by_ms))) = (&self.ahead_of, &look.ahead_of) {
            out.push(Effect::Warn(Warning::ClockAhead { of: of.clone(), by_ms: *by_ms }));
        }
        self.ahead_of = look.ahead_of.clone();
        self.view.clear();
        let silent = self.looks_in(SILENT_MS);
        self.terms.retain(|_, (_, heard)| looks_now - *heard <= silent);
        let me = self.config.node.clone();
        for (node, claim, writes) in others.iter().filter(|(n, ..)| *n != me && may(n, Act::Claim)) {
            if self.is_of_an_earlier_life(node, claim) && !self.writes_again(node, claim, *writes) {
                continue;
            }
            if claim.term.is_some() && self.gone.get(node) == claim.term.as_ref() {
                continue; // it has said that it leaves
            }
            self.view.set(node, claim.clone());
            self.advertised.set(node, self.looks);
        }
        let looks = self.looks;
        let advertised = &self.advertised;
        self.said_to_me.retain(|n, (_, at)| looks - *at <= LAPSE_LOOKS && advertised.get(n).is_none_or(|last| *at > *last));
        for (node, (claim, _)) in self.said_to_me.iter() {
            if !self.view.has(node) {
                self.view.set(node, claim.clone());
            }
        }
        self.tell_on(here, out);
        self.forget_what_is_over();
        self.lists.retain(|_, l| looks - l.heard <= silent);
        self.compared.retain(|_, heard| looks - *heard <= silent);
        if !sees_itself {
            // Its own advertisement is missing, or is of an earlier life: write it again. Until it is there, that it sees
            // nobody does not mean that nobody is there, so it takes no role. It keeps the one it has.
            out.push(Effect::Advertise);
            if !self.blind {
                self.counters.blind += 1;
                out.push(Effect::Warn(Warning::Blind));
            }
        }
        self.blind = !*sees_itself;
        if self.stops() {
            return; // it takes no role, and gives none up but by leaving
        }
        let nobody_leads = !self.view.iter().any(|(_, c)| matches!(c.stand, Stand::Serving | Stand::Filling));
        if self.blind && nobody_leads && !matches!(self.role, Role::Serving { .. }) {
            return;
        }
        match &self.role {
            Role::Hearing { .. } => self.look_hearing(here, &look, out),
            Role::Candidate { .. } => self.look_candidate(here, &look, out),
            Role::Filling(_) => self.look_filling(here, &look, out),
            Role::Serving { .. } => self.look_serving(here, &look, out),
            Role::Mirror(_) => self.look_mirror(here, out),
        }
    }

    /// A look that is later than an advertisement counts: the process was stopped, or its machine slept. A mirror may serve by now, and
    /// may have finished what this store would hand out. So a primary goes back to where a start is: it makes one pass over those
    /// in sight before it opens again. Its term stays, and with it the passes that have ended. **Both clocks are asked:** the steady
    /// one may stand still while a machine sleeps, and one that is set forward costs a pass.
    fn wake_up(&mut self, here: &Here<'_, B>) {
        let counts = view_counts_ms(self.config.look_ms);
        let before = self.looked_at.replace((here.now_ms, here.wall_ms));
        let late = before.is_some_and(|(now, wall)| here.now_ms - now > counts || here.wall_ms.saturating_sub(wall) > counts);
        if late && !self.stops() && matches!(self.role, Role::Serving { way: Way::None | Way::Asking { .. } | Way::Copying(_) | Way::Again { .. }, .. }) {
            self.counters.woke_late += 1;
            self.since_ms = here.now_ms;
            self.compared.clear();
            self.role = Role::Filling(Fill { since_ms: here.now_ms, progress_ms: here.now_ms, history: !here.ledger.is_empty(), first: None, asked: Peers::default() });
        }
    }

    fn is_of_an_earlier_life(&mut self, node: &NodeId, claim: &Claim) -> bool {
        let Some(term) = claim.term else { return false };
        let looks = self.looks;
        match self.terms.get(node) {
            Some((highest, _)) if term < *highest => true,
            _ => {
                self.terms.set(node, (term, looks));
                false
            }
        }
    }

    /// Its advertisement has a term below one that was heard of it. Written again since it was first seen so, it is of a life that goes
    /// on: the node's clock was set back.
    fn writes_again(&mut self, node: &NodeId, claim: &Claim, writes: u64) -> bool {
        let Some(term) = claim.term else { return false };
        match self.doubted.get(node) {
            Some((t, before)) if *t == term && writes > *before => {
                self.doubted.remove(node);
                self.terms.set(node, (term, self.looks));
                true
            }
            Some((t, _)) if *t == term => false,
            _ => {
                self.doubted.set(node, (term, writes));
                false
            }
        }
    }

    fn best(&self, stand: Stand) -> Option<(NodeId, Claim)> {
        first(&self.config.ring, self.view.iter(), |c| c.stand == stand).map(|(n, c)| (n.clone(), c.clone()))
    }

    /// The one to follow: that serves, or else fills. **Not a damaged one that fills, for a node that lost nothing and holds
    /// something:** neither would ever serve. This node takes the role, and the damaged one follows it.
    fn leader(&self, here: &Here<'_, B>) -> Option<(NodeId, Claim)> {
        let sound = self.hurt.is_none() && !here.ledger.is_empty();
        self.best(Stand::Serving).or_else(|| first(&self.config.ring, self.view.iter(), |c| c.stand == Stand::Filling && (c.whole || !sound)).map(|(n, c)| (n.clone(), c.clone())))
    }

    /// What this store knew of an earlier life of one that serves now is not all that one holds any more; nor is what it knew
    /// of one that serves and that it does not follow. A damaged one that fills has taken in nothing since: what was known of
    /// it stays. **It is what was known when this node last saw it serve:** what it took in out of sight nobody here can know.
    fn forget_what_is_over(&mut self) {
        let near = match &self.role {
            Role::Mirror(f) => f.of.as_ref(),
            Role::Serving { way: Way::Asking { to, .. } | Way::Again { to, .. } | Way::Leaving { to: Some(to), .. }, .. } => Some(to),
            Role::Serving { way: Way::Copying(copy), .. } => Some(&copy.of),
            _ => None,
        };
        for (node, claim) in self.view.iter().filter(|(_, c)| c.stand == Stand::Serving) {
            for k in self.knows.iter_mut().filter(|k| k.node == *node && k.term.is_some() && (k.term != claim.term || near != Some(node))) {
                (k.term, k.before) = (None, true);
            }
        }
    }

    /// Everything that `node` held in the last life in which it served is here.
    fn knew(&self, node: &NodeId) -> bool {
        self.knows.iter().any(|k| k.node == *node && k.term.is_some())
    }

    fn look_hearing(&mut self, here: &Here<'_, B>, look: &Look, out: &mut Vec<Effect<B>>) {
        if let Some((node, _)) = self.best(Stand::Serving) {
            self.counters.configured_as_mirror += 1;
            out.push(Effect::Warn(Warning::ConfiguredAsMirror { of: node.clone() }));
            return self.follow(here, Some(node), out);
        }
        let Role::Hearing { since_ms } = self.role else { return };
        // this very look has read the view after a peer was heard
        if look.heard || self.config.start_empty || here.now_ms >= since_ms + FIRST_HEARING_MS {
            self.begin(here, look.alone, look, out);
        }
    }

    fn look_candidate(&mut self, here: &Here<'_, B>, look: &Look, out: &mut Vec<Effect<B>>) {
        if let Some((node, _)) = self.leader(here) {
            return self.follow(here, Some(node), out);
        }
        let seen = self.view.iter().map(|(n, _)| n.clone()).collect();
        let mine = self.claim(here);
        let better = self.best(Stand::Candidate).is_some_and(|(n, c)| stands_before(&self.config.ring, (&n, &c), (&self.config.node, &mine)));
        let Role::Candidate { since_ms, first } = &mut self.role else { return };
        if first.ready(ms(here.now_ms - *since_ms), ms(look.settle_ms), look.heard, seen) && !better {
            self.begin(here, true, look, out);
        }
    }

    /// Take the role: serve with a history, fill without. `settled`: this node has looked long enough to know who is there.
    fn begin(&mut self, here: &Here<'_, B>, settled: bool, look: &Look, out: &mut Vec<Effect<B>>) {
        self.compared.clear();
        self.gave_all.clear();
        self.lists.clear();
        self.telling.clear(); // it was said in the life before
        self.since_ms = here.now_ms;
        if self.hurt.is_none() && self.leaves_it_to_another(here, out) {
            return;
        }
        let empty = here.ledger.is_empty();
        if self.hurt.is_none() && self.lacks.is_none() && !empty {
            // It takes in first what is left of a damaged one that fills: that one may have taken in something at the last.
            self.lacks = self.view.iter().find(|(_, c)| !c.whole && c.stand == Stand::Filling).map(|(n, _)| n.clone());
        }
        // A node that comes back holds what its log has. A mirror that is there may have more: what was finished since.
        let knows_more = self.view.iter().any(|(_, c)| may_know_more(c, !empty));
        let at_once = if empty { self.config.start_empty } else { !knows_more };
        if self.hurt.is_none() && self.lacks.is_none() && at_once {
            return self.serve(here, out);
        }
        self.counters.fills += 1;
        // With a history it is known whom to wait for: whoever is in sight.
        let settled = settled || !empty;
        let first = (!settled).then(FirstLook::default);
        self.role = Role::Filling(Fill { since_ms: here.now_ms, progress_ms: here.now_ms, history: !empty, first, asked: Peers::default() });
        if settled {
            self.look_filling(here, look, out);
        }
    }

    fn serve(&mut self, here: &Here<'_, B>, out: &mut Vec<Effect<B>>) {
        if self.stops() {
            return; // it was told so while it filled
        }
        self.role = Role::Serving { way: Way::None, refused: 0 };
        self.since_ms = here.now_ms;
        self.lower.clear();
        self.lost_at.clear();
        self.count_the_lost(out);
    }

    /// A damaged node that served may have taken in something in its last moments, and lost it, however well this one knew it. Not
    /// one that was this node's mirror and had given it all, unless it was seen to serve since. One that served unseen, across a cut,
    /// and was damaged there, is not named: nobody here can know.
    fn count_the_lost(&mut self, out: &mut Vec<Effect<B>>) {
        let lost = self.view.iter().filter(|(n, c)| !c.whole && c.stand != Stand::Opening && !self.gave_all.contains(n) && !self.lost_at.contains(n));
        let lost: Vec<NodeId> = lost.map(|(n, _)| n.clone()).collect();
        for at in lost {
            out.push(Effect::Warn(Warning::Lost { at: at.clone() }));
            self.lost_at.push(at);
        }
    }

    /// The mirrors and the nodes that read their log, as this node sees them, that have not compared with its present life; and
    /// the primary it had not taken in when that one was gone.
    fn waiting_for(&self) -> Vec<NodeId> {
        let history = if let Role::Filling(f) = &self.role { Some(f.history) } else { None };
        let waits = |c: &Claim| if let Some(history) = history { may_know_more(c, history) } else { matches!(c.stand, Stand::Mirror | Stand::Opening) };
        let seen = self.view.iter().filter(|(_, c)| waits(c)).map(|(n, _)| n);
        let gone = self.lacks.iter().filter(|n| !self.view.get(n).is_some_and(waits));
        seen.chain(gone).filter(|n| !self.compared.has(n)).cloned().collect()
    }

    fn look_filling(&mut self, here: &Here<'_, B>, look: &Look, out: &mut Vec<Effect<B>>) {
        if let Some((node, _)) = self.best(Stand::Serving) {
            return self.follow(here, Some(node), out);
        }
        let mine = self.claim(here);
        if let Some((node, claim)) = self.best(Stand::Filling)
            && stands_before(&self.config.ring, (&node, &claim), (&self.config.node, &mine))
        {
            return self.follow(here, Some(node), out);
        }
        if self.hurt.is_some() {
            return; // one that lost nothing serves, or the operator accepts the loss
        }
        if self.leaves_it_to_another(here, out) {
            return;
        }
        let seen: Vec<NodeId> = self.view.iter().map(|(n, _)| n.clone()).collect();
        let Role::Filling(fill) = &mut self.role else { return };
        let late = here.now_ms >= fill.limit_ms(self.config.hurry);
        let (confirmed, silent): (Vec<_>, Vec<_>) = fill.asked.iter().map(|(n, a)| (n.clone(), a.1)).partition(|(_, yes)| *yes);
        let names = |nodes: Vec<(NodeId, bool)>| nodes.into_iter().map(|(n, _)| n).collect::<Vec<NodeId>>();
        let (confirmed, silent) = (names(confirmed), names(silent));
        fill.asked.clear(); // what was answered counts in this look, and not in a later one
        if let Some(first) = &mut fill.first {
            if !first.ready(ms(here.now_ms - fill.since_ms), ms(look.settle_ms), look.heard, seen) {
                return;
            }
            fill.first = None;
        }
        // the limit first: one that has ended may not answer the last question either
        let mut missing = self.waiting_for();
        if !late && self.all_have_ended(here) {
            return self.open(here, confirmed, out);
        }
        if late {
            missing.extend(silent.into_iter().filter(|n| !missing.contains(n)).collect::<Vec<_>>());
            self.counters.fill_limit_reached += 1;
            out.push(Effect::Warn(Warning::FillLimit { missing }));
            return self.serve(here, out);
        }
        // An advertisement takes its time. Told, a mirror begins its pass at once.
        let claim = self.claim(here);
        for to in missing.into_iter().filter(|n| self.view.get(n).is_some_and(|c| c.stand != Stand::Opening)) {
            self.next += 1;
            out.push(Effect::Send { call: self.next, to, request: Request::State { claim: claim.clone(), list: false }, wait_ms: self.config.wait_ms });
        }
    }

    /// Filling: everybody in sight who may know more has given it to this life.
    fn all_have_ended(&self, here: &Here<'_, B>) -> bool {
        let history = matches!(&self.role, Role::Filling(f) if f.history);
        let ended = |n: &NodeId| self.view.get(n).is_some_and(|c| c.has_ended(&self.config.node, here.ids.term()));
        self.lacks.iter().all(ended) && self.view.iter().all(|(n, c)| !may_know_more(c, history) || ended(n))
    }

    /// The others that lost nothing, hold something and can take in work. An empty store that can take in nothing does not ask for
    /// the last: whoever holds something can at least hand it out.
    fn that_can_serve(&self, here: &Here<'_, B>) -> Vec<NodeId> {
        let empty = here.ledger.is_empty();
        let can = |c: &Claim| (c.accepts || empty) && c.is_sound() && matches!(c.stand, Stand::Mirror | Stand::Candidate | Stand::Filling);
        self.view.iter().filter(|(_, c)| can(c)).map(|(n, _)| n.clone()).collect()
    }

    /// Its log does, and no store that could serve is blind to this one.
    fn takes_work(&self, here: &Here<'_, B>) -> bool {
        here.log_accepts && self.ahead_of.is_none()
    }

    /// A node whose log refuses changes can take in no work. If another that lost nothing can, and holds something, the role is for
    /// that one: this node tells it at once, and is a mirror. Beside none it serves what it has, once it has waited to its limit for those that may
    /// know more.
    fn leaves_it_to_another(&mut self, here: &Here<'_, B>, out: &mut Vec<Effect<B>>) -> bool {
        let others = if self.takes_work(here) { Vec::new() } else { self.that_can_serve(here) };
        if others.is_empty() {
            return false;
        }
        self.follow(here, None, out);
        let claim = self.claim(here);
        for to in others {
            self.next += 1;
            out.push(Effect::Send { call: self.next, to, request: Request::State { claim: claim.clone(), list: false }, wait_ms: self.config.wait_ms });
        }
        true
    }

    /// They have said so in an advertisement or a message of some moment. Before the doors open each says it once more: those of
    /// `confirmed` have, since the last look.
    fn open(&mut self, here: &Here<'_, B>, confirmed: Vec<NodeId>, out: &mut Vec<Effect<B>>) {
        let history = matches!(&self.role, Role::Filling(f) if f.history);
        let mirrors: Vec<NodeId> = self.view.iter().filter(|(_, c)| c.stand == Stand::Mirror && may_know_more(c, history)).map(|(n, _)| n.clone()).collect();
        if mirrors.iter().all(|m| confirmed.contains(m)) {
            let looks = self.looks;
            confirmed.iter().for_each(|n| self.compared.set(n, looks));
            self.gave_all.extend(confirmed.into_iter().filter(|n| self.view.get(n).is_some_and(|c| c.whole)));
            self.lacks = None;
            return self.serve(here, out);
        }
        let claim = self.claim(here);
        let Role::Filling(fill) = &mut self.role else { return };
        fill.asked.clear();
        for node in mirrors {
            self.next += 1;
            fill.asked.set(&node, (self.next, false));
            out.push(Effect::Send { call: self.next, to: node, request: Request::State { claim: claim.clone(), list: false }, wait_ms: self.config.wait_ms });
        }
    }

    /// A node says in a message that it leads. One that has nobody to follow, or follows an earlier life of it, begins its pass
    /// now, and not when it looks again.
    fn told_who_leads(&mut self, here: &Here<'_, B>, from: &NodeId, claim: &Claim, out: &mut Vec<Effect<B>>) {
        let mine = self.claim(here);
        let first = self.leader(here).is_some_and(|(n, _)| n == *from);
        match &self.role {
            Role::Mirror(f) if first && !f.drawing => {
                if f.of.as_ref() != Some(from) {
                    self.follow(here, Some(from.clone()), out);
                } else if matches!(f.phase, Phase::Idle) && (f.term != claim.term || f.ended.is_none()) {
                    self.ask_primary(here, out);
                }
            }
            Role::Candidate { .. } if first => self.follow(here, Some(from.clone()), out),
            Role::Filling(_) if stands_before(&self.config.ring, (from, claim), (&self.config.node, &mine)) => self.follow(here, Some(from.clone()), out),
            _ => {}
        }
    }

    fn look_serving(&mut self, here: &Here<'_, B>, look: &Look, out: &mut Vec<Effect<B>>) {
        let term = here.ids.term();
        let node = self.config.node.clone();
        let looks = self.looks;
        self.count_the_lost(out); // first: a damaged one that has ended gave what was left, and not all
        for (n, c) in self.view.iter() {
            if c.has_ended(&node, term) {
                self.compared.set(n, looks);
                if !self.gave_all.contains(n) {
                    self.gave_all.push(n.clone());
                }
            } else if c.stand == Stand::Serving {
                self.gave_all.retain(|g| g != n); // what it takes in now is not here
            } else if c.stand == Stand::Mirror {
                self.compared.remove(n); // it has taken that back
            }
        }
        let serving = look.others.iter().filter(|(n, c, _)| c.stand == Stand::Serving && self.view.has(n)).map(|(n, _, writes)| (n.clone(), *writes));
        let rivals = self.watch.look(serving.collect());
        if !rivals.is_empty() {
            out.push(Effect::Warn(Warning::Rivals { others: rivals }));
        }
        let mine = self.claim(here);
        self.tell_the_lower(&mine, out);
        let better = first(&self.config.ring, self.view.iter(), |c| c.stand == Stand::Serving)
            .filter(|(n, c)| stands_before(&self.config.ring, (n, c), (&self.config.node, &mine)))
            .map(|(n, _)| n.clone());
        let healthy = self.view.iter().any(|(_, c)| c.stand == Stand::Serving && c.accepts);
        let heir = self.heir(term, &[]);
        let refused_looks = self.looks_in(REFUSED_MS);
        let takes_work = self.takes_work(here);
        let Role::Serving { way, refused } = &mut self.role else { return };
        *refused = if takes_work { 0 } else { *refused + 1 };
        if u64::from(*refused) >= refused_looks && !healthy && matches!(way, Way::None) && let Some((heir, life)) = heir {
            // It cannot take in work. A mirror can that holds all it holds: that one takes the role when it sees nobody serve.
            self.counters.stepped_down += 1;
            out.push(Effect::Warn(Warning::SteppedDown { for_node: heir.clone() }));
            // What is out with a worker here must not be given to another there. Every mirror is told: another one than the heir may
            // take the role. The heir holds every item; one that was behind gets those that it lacks.
            let mut left: Vec<ItemRef> = here.leases.running().into_iter().map(|l| l.0).collect();
            left.sort_unstable();
            for (to, list) in self.lists.iter().filter(|(n, _)| **n != heir) {
                let behind = left.iter().map(|at| at.id).filter(|id| list.has(*id)).collect();
                self.telling.push(Telling { to: to.clone(), life: list.to, call: None, tries: 0, left: left.iter().copied().collect(), carries: 0, behind });
            }
            self.told = (life, Told::default());
            *way = Way::Leaving { call: None, to: Some(heir), serves: false, early: false, tries: 0, since: looks };
            self.tell_on(here, out);
            return self.leave(here, out);
        }
        match (way, better) {
            (way @ Way::None, Some(to)) => {
                self.next += 1;
                *way = Way::Asking { call: self.next, to: to.clone() };
                out.push(Effect::Send { call: self.next, to, request: Request::State { claim: mine, list: true }, wait_ms: self.config.wait_ms });
            }
            (Way::Copying(copy), Some(to)) if copy.of == to => {
                // stopped by a log that refused, or by a message it could not use: from the same place
                let went = copy.go_on(here, &self.told.1, &mut self.next, out);
                self.serving_went(here, went, out);
            }
            (way @ Way::Copying(_), _) => *way = Way::None, // another stands first now, or none
            (Way::Leaving { .. }, _) => self.leave(here, out),
            _ => {}
        }
    }

    /// A link may carry in one direction only. Then the one that should give way sees nobody, and two would serve for ever.
    fn tell_the_lower(&mut self, mine: &Claim, out: &mut Vec<Effect<B>>) {
        let me = (&self.config.node, mine);
        let lower: Vec<NodeId> = self.view.iter().filter(|(n, c)| c.stand == Stand::Serving && stands_before(&self.config.ring, me, (n, c))).map(|(n, _)| n.clone()).collect();
        self.lower.retain(|n, _| lower.contains(n));
        for node in lower {
            let looks = self.lower.get(&node).map_or(1, |l| l + 1);
            self.lower.set(&node, looks);
            if looks >= TELL_LOOKS {
                self.next += 1;
                out.push(Effect::Send { call: self.next, to: node, request: Request::State { claim: mine.clone(), list: false }, wait_ms: self.config.wait_ms });
            }
        }
    }

    /// To each mirror that is being told, its next message, if none is under way.
    fn tell_on(&mut self, here: &Here<'_, B>, out: &mut Vec<Effect<B>>) {
        let limits = self.config.limits;
        for t in self.telling.iter_mut().filter(|t| t.call.is_none()) {
            let (mut changes, mut leases, mut used) = (Vec::new(), Vec::new(), 0);
            t.carries = 0;
            for at in &t.left {
                // given back, finished or gone on since: there is nothing to say of it
                if let (Some(left_ms), Some(body)) = (here.leases.left_ms(*at), here.ledger.body(*at)) {
                    let with = t.behind.contains(&at.id);
                    let cost = LEASE_BYTES + if with { ENTRY_BYTES + body.size() } else { 0 };
                    if !leases.is_empty() && (used + cost > limits.bytes || leases.len() >= limits.entries) {
                        break;
                    }
                    used += cost;
                    leases.push((*at, left_ms));
                    if with {
                        changes.push(Change::Live { at: *at, body: body.clone() });
                    }
                }
                t.carries += 1;
            }
            if leases.is_empty() {
                t.left.clear();
                continue;
            }
            self.next += 1;
            (t.call, t.tries) = (Some(self.next), t.tries + 1);
            let request = Request::Values { to: t.life, of: here.ids.term(), changes, leases };
            out.push(Effect::Send { call: self.next, to: t.to.clone(), request, wait_ms: self.config.wait_ms });
        }
        self.telling.retain(|t| !t.left.is_empty());
    }

    fn look_mirror(&mut self, here: &Here<'_, B>, out: &mut Vec<Effect<B>>) {
        let target = self.leader(here);
        let mine = self.claim(here);
        let better = self.best(Stand::Mirror).is_some_and(|(n, c)| stands_before(&self.config.ring, (&n, &c), (&self.config.node, &mine)));
        let looks = self.looks;
        // passed over by `leader`: it is there, and will not serve
        let damaged = self.best(Stand::Filling).is_some();
        let never_seen = self.looks_in(NEVER_SEEN_MS) as u32;
        let leaves_it = !self.takes_work(here) && !self.that_can_serve(here).is_empty();
        let Role::Mirror(f) = &mut self.role else { return };
        if f.drawing {
            return;
        }
        let Some((node, claim)) = target else {
            f.missing += 1;
            f.seen_one |= damaged;
            // out of sight is not gone: ask it, and an answer counts
            let ask = f.of.is_some() && matches!(f.phase, Phase::Idle);
            let enough = if f.seen_one { GONE_LOOKS } else { never_seen } + if better { BETTER_MIRROR_LOOKS } else { 0 };
            if f.missing >= enough && !leaves_it {
                self.take_the_role(out);
            } else if ask {
                self.ask_primary(here, out);
            }
            return;
        };
        if f.of.as_ref() != Some(&node) {
            return self.follow(here, Some(node), out);
        }
        (f.missing, f.seen_one) = (0, true);
        if claim.term.is_some() && claim.term != f.term && f.term.is_some() {
            f.compare_at = 0; // the same node in another life, or an old advertisement: ask it
        }
        match &mut f.phase {
            Phase::Copying(copy) => {
                if copy.is_still() {
                    let went = copy.go_on(here, &self.told.1, &mut self.next, out);
                    self.mirror_went(here, went, out);
                }
            }
            Phase::Idle if (f.needs_pass && here.now_ms >= f.due_ms) || looks >= f.compare_at => self.ask_primary(here, out),
            _ => {}
        }
    }

    // ── being a mirror ──

    /// Be a mirror, of `node` if one is known: doors shut, lists gone, and a pass at once.
    fn follow(&mut self, here: &Here<'_, B>, node: Option<NodeId>, out: &mut Vec<Effect<B>>) {
        self.role = Role::Mirror(Follow::new(node));
        self.lacks = None;
        self.lists.clear();
        self.compared.clear();
        self.since_ms = here.now_ms;
        self.ask_primary(here, out);
    }

    /// Ask the primary what it is, and to list what changes for this node. That begins a pass, or compares.
    fn ask_primary(&mut self, here: &Here<'_, B>, out: &mut Vec<Effect<B>>) {
        let claim = self.claim(here);
        let compare = self.looks_in(COMPARE_MS);
        let Role::Mirror(f) = &mut self.role else { return };
        let Some(to) = f.of.clone() else { return };
        self.next += 1;
        f.phase = Phase::Asking(self.next);
        f.compare_at = self.looks + compare;
        out.push(Effect::Send { call: self.next, to, request: Request::State { claim, list: true }, wait_ms: self.config.wait_ms });
    }

    fn primary_said(&mut self, here: &Here<'_, B>, reply: Option<Reply<B>>, out: &mut Vec<Effect<B>>) {
        let looks = self.looks;
        let Role::Mirror(f) = &mut self.role else { return };
        f.phase = Phase::Idle;
        let Some(Reply::State { claim, list }) = reply else { return };
        let (Some(term), true, Some(of)) = (claim.term, matches!(claim.stand, Stand::Serving | Stand::Filling), f.of.clone()) else { return };
        if f.term != Some(term) {
            // another life, or the first: nothing that was agreed with an earlier one counts
            (f.term, f.ended, f.needs_pass, f.due_ms, f.list, f.took) = (Some(term), None, true, 0, list.map(|n| (n, looks)), false);
        } else if f.list.map(|l| l.0) != list {
            // the list was given up, and what was on it is only in a pass: this store does not hold all of that one's any more
            f.list = list.map(|n| (n, looks));
            f.took = false;
            self.knows.iter_mut().filter(|k| k.node == of).for_each(|k| k.term = None);
            self.knows.retain(|k| k.term.is_some() || k.before);
            // a pass that is planned is not put off again, or a list that is given up at each look would put it off for ever
            if !f.needs_pass {
                // As long as the last pass took, so that passes take at most half the time.
                f.needs_pass = true;
                f.due_ms = here.now_ms + f.took_ms.max(self.config.look_ms);
            }
        } else if !f.needs_pass {
            if claim.digest == here.ledger.digest() {
                (f.differed, f.patience) = (0, DIFFERENCES);
            } else {
                f.differed += 1;
                if f.differed >= f.patience {
                    (f.differed, f.patience) = (0, (f.patience * 2).min(MOST_DIFFERENCES));
                    f.needs_pass = true;
                }
            }
        }
        if claim.stand == Stand::Filling && !claim.whole {
            return; // It waits for a node that lost nothing. What it has would look whole here.
        }
        if !f.needs_pass || here.now_ms < f.due_ms {
            if claim.stand == Stand::Serving && f.took && self.hurt.is_some() {
                self.made_whole(); // it holds all that the one holds which serves: what is lost now is lost for all
            }
            return;
        }
        (f.began_ms, f.foreign) = (here.now_ms, false);
        if self.told.0 != Some(term) {
            self.told = (Some(term), Told::default());
        }
        // the primary read its newest id after it began the list; this store takes in nothing but from the primary
        let mut copy = Copy::new(of, pass(&claim, term, here), Pace::new(self.config.limits, self.config.wait_ms));
        let went = copy.go_on(here, &self.told.1, &mut self.next, out);
        f.phase = Phase::Copying(Box::new(copy));
        self.mirror_went(here, went, out);
    }

    fn mirror_went(&mut self, here: &Here<'_, B>, went: Went, out: &mut Vec<Effect<B>>) {
        let Role::Mirror(f) = &mut self.role else { return };
        match went {
            Went::On | Went::Stopped => {}
            Went::Lost => {
                (f.phase, f.term, f.ended, f.needs_pass, f.due_ms) = (Phase::Idle, None, None, true, here.now_ms + self.config.look_ms);
            }
            Went::Over => {
                let Phase::Copying(copy) = std::mem::replace(&mut f.phase, Phase::Idle) else { return };
                let (mine, theirs) = copy.pass.refused();
                self.counters.completions_refused_here += mine;
                self.counters.completions_refused_there += theirs;
                f.took_ms = here.now_ms - f.began_ms;
                // each direction by itself: a log that refuses stops only what would be written to it
                f.ended = f.term.filter(|_| copy.gave && !f.foreign);
                f.needs_pass = !(copy.gave && copy.took) || f.foreign;
                f.due_ms = if f.foreign { 0 } else { here.now_ms + f.took_ms.max(COMPARE_MS / self.config.hurry) };
                f.took = copy.took;
                self.remember(&copy);
                self.ask_primary(here, out); // and so tell it
            }
        }
    }

    /// A pass over that store is over: whether it was taken in whole.
    fn remember(&mut self, copy: &Copy<B>) {
        let term = copy.pass.of();
        let before = self.knows.iter().any(|k| k.node == copy.of && (k.before || k.term.is_some_and(|t| t != term)));
        self.knows.retain(|k| k.node != copy.of);
        if copy.took || before {
            if self.knows.len() == KNOWS {
                self.knows.remove(0);
            }
            self.knows.push(Knows { node: copy.of.clone(), term: copy.took.then_some(term), before });
        }
    }

    // ── giving way ──

    /// The one that stands before this node answered, before the copy or after it.
    fn better_said(&mut self, here: &Here<'_, B>, reply: Option<Reply<B>>, copied: bool, out: &mut Vec<Effect<B>>) {
        let mine = self.claim(here);
        let Role::Serving { way, .. } = &mut self.role else { return };
        let to = match std::mem::replace(way, Way::None) {
            Way::Asking { to, .. } | Way::Again { to, .. } => to,
            _ => return,
        };
        let Some(Reply::State { claim, .. }) = reply else { return };
        let Some(term) = claim.term else { return };
        if claim.stand != Stand::Serving || !stands_before(&self.config.ring, (&to, &claim), (&self.config.node, &mine)) {
            return;
        }
        if copied || mine.empty {
            if let Role::Serving { way, .. } = &mut self.role {
                *way = Way::Leaving { call: None, to: Some(to.clone()), serves: true, early: false, tries: 0, since: self.looks };
            }
            self.counters.gave_way += 1;
            if mine.configured && claim.configured {
                self.counters.gave_way_configured += 1;
                out.push(Effect::Warn(Warning::TwoConfigured { other: to.clone() }));
            }
            out.push(Effect::Warn(Warning::GaveWay { to }));
            return self.leave(here, out);
        }
        // This store goes on taking in work: its list first, then its newest id. The other did the same before it answered.
        self.keep_list(&to, term);
        if self.told.0 != Some(term) {
            self.told = (Some(term), Told::default());
        }
        let mut copy = Copy::new(to, pass(&claim, term, here), Pace::new(self.config.limits, self.config.wait_ms));
        let went = copy.go_on(here, &self.told.1, &mut self.next, out);
        if let Role::Serving { way, .. } = &mut self.role {
            *way = Way::Copying(Box::new(copy));
        }
        self.serving_went(here, went, out);
    }

    /// The doors are shut. First the last leases and changes go over, so that the one that takes over grants nothing twice; then
    /// this node is a mirror. If they do not get there, its pass as a mirror brings them.
    fn leave(&mut self, here: &Here<'_, B>, out: &mut Vec<Effect<B>>) {
        let Role::Serving { way: Way::Leaving { call, to, serves, early, tries, since }, .. } = &mut self.role else { return };
        let (to, late) = (to.clone(), self.looks >= *since + LEAVE_LOOKS);
        let then = to.clone().filter(|_| *serves);
        if call.is_some() && !late {
            return;
        }
        let leases = if to.is_some() { self.told.1.running(here) } else { Vec::new() };
        let listed = to.as_ref().and_then(|to| self.lists.get(to)).map_or(0, List::len);
        let (Some(node), Some(life), true) = (to, self.told.0, !late && *tries < LEAVE_TRIES && (listed > 0 || !leases.is_empty())) else {
            return self.follow(here, then, out);
        };
        if listed > 0 && (leases.is_empty() || *early) {
            return; // the list is on its way, and its answer comes back here
        }
        *early = listed > 0;
        *tries += 1;
        self.next += 1;
        *call = Some(self.next);
        let request = Request::Values { to: life, of: here.ids.term(), changes: Vec::new(), leases };
        out.push(Effect::Send { call: self.next, to: node, request, wait_ms: self.config.wait_ms });
    }

    fn left(&mut self, here: &Here<'_, B>, reply: Option<Reply<B>>, out: &mut Vec<Effect<B>>) {
        if let Role::Serving { way: Way::Leaving { call, early, tries, .. }, .. } = &mut self.role {
            *call = None;
            if matches!(reply, Some(Reply::Values(_))) && !*early {
                *tries = LEAVE_TRIES; // that was all
            }
        }
        self.leave(here, out);
    }

    fn serving_went(&mut self, here: &Here<'_, B>, went: Went, out: &mut Vec<Effect<B>>) {
        match went {
            Went::On | Went::Stopped => {}
            // if the other did not take all of it, nothing is given up: from the start at the next look
            Went::Over if matches!(&self.role, Role::Serving { way: Way::Copying(c), .. } if c.gave) => {
                if let Role::Serving { way, refused } = std::mem::replace(&mut self.role, Role::Serving { way: Way::None, refused: 0 }) {
                    if let Way::Copying(copy) = &way {
                        self.remember(copy);
                    }
                    self.role = Role::Serving { way, refused };
                }
                self.ask_again(here, out);
            }
            Went::Over | Went::Lost => {
                if let Role::Serving { way, .. } = &mut self.role {
                    *way = Way::None;
                }
            }
        }
    }

    fn ask_again(&mut self, here: &Here<'_, B>, out: &mut Vec<Effect<B>>) {
        let claim = self.claim(here);
        let Role::Serving { way, .. } = &mut self.role else { return };
        let Way::Copying(copy) = &*way else { return };
        let to = copy.of.clone();
        self.next += 1;
        *way = Way::Again { call: self.next, to: to.clone() };
        out.push(Effect::Send { call: self.next, to, request: Request::State { claim, list: true }, wait_ms: self.config.wait_ms });
    }

    /// A mirror says that its pass is over. If it was the last one, the next look is not waited for.
    fn told_of_an_end(&mut self, here: &Here<'_, B>, out: &mut Vec<Effect<B>>) {
        let ready = matches!(&self.role, Role::Filling(f) if f.first.is_none() && f.asked.iter().next().is_none());
        if ready && self.hurt.is_none() && self.all_have_ended(here) {
            out.push(Effect::Look);
        }
    }

    // ── lists ──

    /// Begin a list for that life of `node`'s store, or keep the one there is. Its number.
    fn keep_list(&mut self, node: &NodeId, term: Term) -> u64 {
        let looks = self.looks;
        if let Some(list) = self.lists.get_mut(node).filter(|l| l.to == term) {
            list.heard = looks;
            return list.number;
        }
        self.list_numbers += 1 << 32; // apart from every number an earlier list may have counted up to
        self.lists.set(node, List::new(term, self.list_numbers, looks, Pace::new(self.config.limits, self.config.wait_ms)));
        self.list_numbers
    }

    /// These items changed here, `from` whom: it has them.
    fn list(&mut self, here: &Here<'_, B>, mut ids: Vec<ItemId>, from: Option<&NodeId>, out: &mut Vec<Effect<B>>) {
        let looks = self.looks;
        // One that is not held has nothing to be sent, and would never leave the list.
        ids.retain(|id| here.ledger.value(*id).is_some());
        for (node, list) in self.lists.iter_mut().filter(|(n, _)| Some(*n) != from) {
            let first = list.given_up.is_none();
            if list.add(ids.iter().copied(), looks) {
                self.counters.lists_dropped += 1;
                if first {
                    out.push(Effect::Warn(Warning::Behind { node: node.clone() }));
                }
            }
        }
    }

    fn send_lists(&mut self, here: &Here<'_, B>, out: &mut Vec<Effect<B>>) {
        if !matches!(self.role, Role::Serving { .. } | Role::Filling(_)) {
            return;
        }
        for (node, list) in self.lists.iter_mut() {
            if let Some(request) = list.next(here.ledger, here.ids.term(), self.next + 1, self.looks) {
                self.next += 1;
                out.push(Effect::Send { call: self.next, to: node.clone(), request, wait_ms: list.wait_ms() });
            }
        }
    }

    // ── messages ──

    fn replied(&mut self, here: &Here<'_, B>, id: u64, reply: Option<Reply<B>>, out: &mut Vec<Effect<B>>) {
        if matches!(&self.stop, Stop::Said { calls, .. } if calls.contains(&id)) {
            return self.heard_it_leaves(here, id, reply, out);
        }
        if let Some(i) = self.telling.iter().position(|t| t.call == Some(id)) {
            let t = &mut self.telling[i];
            t.call = None;
            match reply {
                Some(Reply::Values(_)) => {
                    t.left.drain(..t.carries);
                    t.tries = 0;
                }
                None if t.tries < LEAVE_TRIES => {}
                // it may accept at the next look
                Some(Reply::No(Refusal::Log)) if t.tries < LEAVE_TRIES => return,
                _ => t.left.clear(), // it follows another, or cannot be reached
            }
            return self.tell_on(here, out);
        }
        enum To {
            Confirmed,
            Better(bool),
            Left,
            ServingCopy,
            Primary,
            MirrorCopy,
            List,
        }
        let to = match &self.role {
            Role::Filling(f) if f.asked.iter().any(|(_, a)| a.0 == id) => To::Confirmed,
            Role::Serving { way: Way::Asking { call, .. }, .. } if *call == id => To::Better(false),
            Role::Serving { way: Way::Again { call, .. }, .. } if *call == id => To::Better(true),
            Role::Serving { way: Way::Copying(c), .. } if c.waits_for_call(id) => To::ServingCopy,
            Role::Serving { way: Way::Leaving { call: Some(call), .. }, .. } if *call == id => To::Left,
            Role::Mirror(Follow { phase: Phase::Asking(call), .. }) if *call == id => To::Primary,
            Role::Mirror(Follow { phase: Phase::Copying(c), .. }) if c.waits_for_call(id) => To::MirrorCopy,
            _ => To::List,
        };
        let asked = match &self.role {
            Role::Serving { way: Way::Asking { to, .. } | Way::Again { to, .. }, .. } => Some(to.clone()),
            Role::Mirror(f) => f.of.clone(),
            _ => None,
        };
        if let (To::Better(_) | To::Primary, Some(node), Some(Reply::State { claim, .. })) = (&to, asked, &reply) {
            self.said_to_me.set(&node, (claim.clone(), self.looks));
        }
        match to {
            To::Confirmed => self.mirror_confirmed(here, id, reply, out),
            To::Better(copied) => self.better_said(here, reply, copied, out),
            To::Primary => self.primary_said(here, reply, out),
            To::Left => self.left(here, reply, out),
            To::ServingCopy | To::MirrorCopy => {
                let went = match &mut self.role {
                    Role::Serving { way: Way::Copying(c), .. } | Role::Mirror(Follow { phase: Phase::Copying(c), .. }) => c.replied(here, reply, &mut self.told.1, &mut self.next, out),
                    _ => return,
                };
                self.remember_writes(out);
                if matches!(to, To::ServingCopy) { self.serving_went(here, went, out) } else { self.mirror_went(here, went, out) }
            }
            To::List => {
                // to another question than the last one: a mirror whose pass is not over, or not any more. Whose answer came first is not known.
                if let (Role::Filling(fill), Some(Reply::State { claim, .. })) = (&mut self.role, &reply)
                    && !claim.has_ended(&self.config.node, here.ids.term())
                {
                    fill.asked.clear(); // the next look asks again
                }
                let looks = self.looks;
                let mut gone = None;
                if let Some((node, list)) = self.lists.iter_mut().find(|(_, l)| l.is_waiting_for(id)) {
                    match reply {
                        Some(Reply::Values(_)) => {
                            list.heard = looks;
                            list.answered(here.ledger);
                        }
                        Some(Reply::No(Refusal::OtherLife | Refusal::NotMine(_) | Refusal::NotAllowed)) => gone = Some(node.clone()),
                        None => list.unanswered(looks),
                        Some(_) => list.refused(looks),
                    }
                }
                gone.iter().for_each(|n| self.lists.remove(n));
                if matches!(self.role, Role::Serving { way: Way::Leaving { call: None, .. }, .. }) {
                    self.leave(here, out);
                }
            }
        }
    }

    fn made_whole(&mut self) {
        self.vouched |= self.hurt.take().is_some();
    }

    fn mirror_confirmed(&mut self, here: &Here<'_, B>, id: u64, reply: Option<Reply<B>>, out: &mut Vec<Effect<B>>) {
        let term = here.ids.term();
        let Role::Filling(fill) = &mut self.role else { return };
        let yes = matches!(&reply, Some(Reply::State { claim, .. }) if claim.has_ended(&self.config.node, term));
        if !yes || !here.log_accepts {
            return fill.asked.clear(); // the next look decides again, by what this node is then
        }
        fill.asked.iter_mut().filter(|(_, a)| a.0 == id).for_each(|(_, a)| *a = (id, true));
        if fill.asked.iter().all(|(_, a)| a.1) {
            out.push(Effect::Look); // one that knows more, or that serves, may have come into sight since they were asked
        }
    }

    fn request(&mut self, here: &Here<'_, B>, token: u64, from: NodeId, request: Request<B>, out: &mut Vec<Effect<B>>) {
        let primary = matches!(self.role, Role::Serving { .. } | Role::Filling(_));
        let no = |why| Effect::Answer { token, reply: Reply::No(why) };
        let looks = self.looks;
        // It is there and works, however long its pass takes.
        self.lists.get_mut(&from).into_iter().for_each(|l| l.heard = looks);
        self.compared.get_mut(&from).into_iter().for_each(|heard| *heard = looks);
        match request {
            Request::State { claim, list } => {
                let mut number = None;
                let early = self.is_of_an_earlier_life(&from, &claim);
                if may(&from, Act::Claim) && claim.term.is_some() && !early {
                    self.said_to_me.set(&from, (claim.clone(), looks));
                    self.view.set(&from, claim.clone()); // newer than its advertisement
                    if primary && matches!(self.role, Role::Serving { .. }) {
                        self.count_the_lost(out); // by the next look it may be whole again
                    }
                    if matches!(claim.stand, Stand::Serving | Stand::Filling) {
                        self.told_who_leads(here, &from, &claim, out);
                    } else if claim.has_ended(&self.config.node, here.ids.term()) {
                        self.told_of_an_end(here, out);
                    }
                }
                if primary && may(&from, Act::Claim) && !early {
                    if matches!(self.role, Role::Serving { .. }) && claim.has_ended(&self.config.node, here.ids.term()) {
                        self.compared.set(&from, self.looks);
                    }
                    if let (true, Some(term)) = (list, claim.term) {
                        number = Some(self.keep_list(&from, term)); // and only then is the newest id read, below
                    }
                }
                out.push(Effect::Answer { token, reply: Reply::State { claim: self.claim(here), list: number } });
            }
            Request::Leaves { .. } if !may(&from, Act::Claim) => out.push(no(Refusal::NotAllowed)),
            Request::Leaves { of, you } => self.it_leaves(here, token, &from, of, you, out),
            Request::Compare { .. } if !may(&from, Act::Compare) => out.push(no(Refusal::NotAllowed)),
            Request::Compare { .. } if !primary => out.push(no(Refusal::NotMine(self.stand()))),
            Request::Compare { ask, leases } => match here.ledger.answer(&ask, &here.judge(), &self.config.limits) {
                Ok((answer, changes)) => {
                    let leases = leases.into_iter().filter(|(at, _)| answer.to.is_none_or(|to| at.id < to)).collect();
                    self.owe(here, token, (from, None), Reply::Compare(answer), changes, leases, out)
                }
                Err(crate::item_ledger::PageError::OtherLife) => out.push(no(Refusal::OtherLife)),
                Err(e) => out.push(no(Refusal::Page(e))),
            },
            Request::Values { .. } if !may(&from, Act::Values) => out.push(no(Refusal::NotAllowed)),
            Request::Values { to, .. } if to != here.ids.term() => out.push(no(Refusal::OtherLife)),
            Request::Values { of, changes, leases, .. } => {
                match &self.role {
                    _ if primary => {}
                    Role::Mirror(f) if f.of.as_ref() == Some(&from) && !f.drawing => {
                        if f.term != Some(of) {
                            return out.push(no(Refusal::NotYet));
                        }
                    }
                    _ => return out.push(no(Refusal::NotMine(self.stand()))),
                }
                match here.ledger.receive(changes, &here.judge()) {
                    Ok(got) => self.owe(here, token, (from, Some(of)), Reply::Values(got.ack), got.take, leases, out),
                    Err(e) => out.push(no(Refusal::Page(e))),
                }
            }
        }
    }

    /// Answer now, or when what the message changes is written.
    #[allow(clippy::too_many_arguments)]
    fn owe(&mut self, here: &Here<'_, B>, token: u64, from: (NodeId, Option<Term>), reply: Reply<B>, changes: Vec<Change<B>>, leases: Vec<Lease>, out: &mut Vec<Effect<B>>) {
        if self.told.0.is_some() && self.lists.get(&from.0).is_some_and(|l| Some(l.to) == self.told.0) {
            self.told.1.told(ends(here, &leases).into_iter()); // it has them: not to be sent back
        }
        if changes.is_empty() {
            out.extend(that_hold(here, leases).map(Effect::Lease));
            return out.push(Effect::Answer { token, reply });
        }
        self.next += 1;
        self.writing.insert(self.next, (ids_of(&changes), from.0, from.1));
        self.owed.insert(self.next, Owed { token, reply, leases });
        out.push(Effect::Write { write: self.next, changes });
    }

    /// The best mirror that holds all that this store holds by now, once nothing more can change here: its list is through.
    fn heir(&self, term: Term, not: &[NodeId]) -> Option<(NodeId, Option<Term>)> {
        let through = self.view.iter().filter(|(n, _)| !not.contains(n) && self.lists.get(n).is_some_and(|l| l.len() == 0));
        first(&self.config.ring, through, |c| c.stand == Stand::Mirror && c.accepts && c.holds_all_of(&self.config.node, term)).map(|(n, c)| (n.clone(), c.term))
    }

    // ── a store that stops ──

    /// How many looks there are in a time, at least one.
    fn looks_in(&self, ms: u64) -> u64 {
        (ms / self.config.hurry).div_ceil(self.config.look_ms.max(1)).max(1)
    }

    fn stops(&self) -> bool {
        !matches!(self.stop, Stop::No)
    }

    /// It has sent all it had to, and may withdraw. Only a store that serves has something to say as it leaves: nobody waits
    /// for a mirror.
    pub fn has_left(&self) -> bool {
        self.stand() != Stand::Serving || matches!(&self.stop, Stop::Said { calls, .. } if calls.is_empty())
    }

    /// The changes, then the leases, then the last message. One that does not answer holds up the others for a while, and not
    /// for the whole time that a stop may take.
    fn stop_on(&mut self, here: &Here<'_, B>, out: &mut Vec<Effect<B>>) {
        if self.stand() != Stand::Serving {
            return;
        }
        if let Stop::Drain { since_ms } = self.stop {
            if self.unsent() > 0 && here.now_ms < since_ms + STOP_WAITS_MS {
                return;
            }
            let mut left: Vec<ItemRef> = here.leases.running().into_iter().map(|l| l.0).collect();
            left.sort_unstable();
            for (to, list) in self.lists.iter().filter(|(_, l)| l.len() == 0) {
                self.telling.push(Telling { to: to.clone(), life: list.to, call: None, tries: 0, left: left.iter().copied().collect(), carries: 0, behind: BTreeSet::new() });
            }
            self.tell_on(here, out);
            self.stop = Stop::Leases { since_ms: here.now_ms };
        }
        if let Stop::Leases { since_ms } = self.stop {
            if !self.telling.is_empty() && here.now_ms < since_ms + STOP_WAITS_MS {
                return;
            }
            // Beside another that serves nobody has to take the role. One that has not been told of every lease does not get it.
            let mut not: Vec<NodeId> = self.telling.iter().map(|t| t.to.clone()).collect();
            if self.best(Stand::Serving).is_some() {
                not.extend(self.lists.iter().map(|(n, _)| n.clone()));
            }
            let heir = self.heir(here.ids.term(), &not).map(|h| h.0);
            self.stop = Stop::Said { calls: Vec::new(), heir: None, not };
            let all: Vec<NodeId> = self.lists.iter().map(|(n, _)| n.clone()).collect();
            for to in all {
                let you = Some(&to) == heir.as_ref();
                self.say_it_leaves(here, to, you, out);
            }
        }
    }

    fn say_it_leaves(&mut self, here: &Here<'_, B>, to: NodeId, you: bool, out: &mut Vec<Effect<B>>) {
        let Stop::Said { calls, heir, .. } = &mut self.stop else { return };
        self.next += 1;
        calls.push(self.next);
        if you {
            *heir = Some((self.next, to.clone()));
        }
        out.push(Effect::Send { call: self.next, to, request: Request::Leaves { of: here.ids.term(), you }, wait_ms: self.config.wait_ms });
    }

    /// The answer to the last message. One that cannot serve says so, and the next one is asked. **Of one that does not answer
    /// nobody knows whether it serves by now:** then no other is asked, and they count looks as after a death.
    fn heard_it_leaves(&mut self, here: &Here<'_, B>, call: u64, reply: Option<Reply<B>>, out: &mut Vec<Effect<B>>) {
        let Stop::Said { calls, heir, not } = &mut self.stop else { return };
        calls.retain(|c| *c != call);
        if let (Some((_, node)), Some(Reply::No(_))) = (heir.take_if(|h| h.0 == call), reply) {
            not.push(node);
            let not = not.clone();
            if let Some((next, _)) = self.heir(here.ids.term(), &not) {
                self.say_it_leaves(here, next, true, out);
            }
        }
    }

    /// The store of `from` says that it leaves: its doors are shut for good in the life `of`. `you`: it asks this node to serve.
    /// Whether it does so is this node's own decision, by what it holds itself.
    fn it_leaves(&mut self, here: &Here<'_, B>, token: u64, from: &NodeId, of: Term, you: bool, out: &mut Vec<Effect<B>>) {
        self.gone.set(from, of);
        let same_life = |c: Option<&Claim>| c.is_none_or(|c| c.term == Some(of));
        if same_life(self.view.get(from)) {
            self.view.remove(from);
            self.said_to_me.remove(from);
        }
        let leads = self.leader(here);
        let holds_all = self.knows.iter().any(|k| k.node == *from && k.term == Some(of));
        let yes = match &self.role {
            _ if self.stops() || !here.log_accepts || self.hurt.is_some() => false,
            Role::Serving { .. } | Role::Filling(_) => true, // it does already: the message came twice
            Role::Mirror(f) => f.drawing || (holds_all && !f.foreign && f.of.as_ref() == Some(from) && f.term == Some(of) && leads.is_none()),
            _ => false,
        };
        let reply = if you && !yes { Reply::No(Refusal::NotMine(self.stand())) } else { Reply::State { claim: self.claim(here), list: None } };
        out.push(Effect::Answer { token, reply });
        if you && yes {
            self.take_the_role(out);
        } else if let (Some((node, _)), Role::Mirror(f)) = (leads, &self.role)
            && !f.drawing
            && f.of.as_ref() == Some(from)
        {
            self.follow(here, Some(node), out); // the one that serves now was faster than this message
        }
    }

    /// A mirror whose primary is gone: it draws a term, and begins with it.
    fn take_the_role(&mut self, out: &mut Vec<Effect<B>>) {
        let Role::Mirror(f) = &mut self.role else { return };
        if std::mem::replace(&mut f.drawing, true) {
            return;
        }
        f.phase = Phase::Idle;
        let of = f.of.clone();
        self.lacks = of.filter(|of| !self.knew(of));
        self.counters.promoted += 1;
        out.push(Effect::NewTerm);
    }

    /// The writes that a copy asked for: what they change goes on the lists for others when they are made.
    fn remember_writes(&mut self, out: &[Effect<B>]) {
        let of = match &self.role {
            Role::Serving { way: Way::Copying(c), .. } | Role::Mirror(Follow { phase: Phase::Copying(c), .. }) => (c.of.clone(), c.pass.of()),
            _ => return,
        };
        for e in out {
            if let Effect::Write { write, changes } = e {
                self.writing.entry(*write).or_insert_with(|| (ids_of(changes), of.0.clone(), Some(of.1)));
            }
        }
    }

    /// Something is held here now that was not before. `from` whom, and from which life of that store.
    ///
    /// A store that this node followed before, or served beside, may have sent it, and it may have been on its way to the disk
    /// while the role changed. Then the present primary may lack it, and "ended" is not true until another pass has brought it.
    fn landed(&mut self, from: Option<&NodeId>, life: Option<Term>) {
        if let Role::Mirror(f) = &mut self.role
            && (from.is_none() || from != f.of.as_ref() || life.is_none() || life != f.term)
        {
            (f.foreign, f.ended, f.needs_pass, f.due_ms) = (true, None, true, 0);
        }
    }

    fn written(&mut self, here: &Here<'_, B>, id: u64, ok: bool, out: &mut Vec<Effect<B>>) {
        if let Some((ids, from, life)) = self.writing.remove(&id).filter(|_| ok) {
            if let Role::Filling(fill) = &mut self.role {
                fill.progress_ms = here.now_ms; // now, and not when it was asked for: a log may refuse all that comes
            }
            self.landed(Some(&from), life);
            self.list(here, ids, Some(&from), out);
        }
        if let Some(owed) = self.owed.remove(&id) {
            if ok {
                out.extend(that_hold(here, owed.leases).map(Effect::Lease));
            }
            return out.push(Effect::Answer { token: owed.token, reply: if ok { owed.reply } else { Reply::No(Refusal::Log) } });
        }
        let serving = matches!(self.role, Role::Serving { .. });
        let went = match &mut self.role {
            Role::Serving { way: Way::Copying(c), .. } | Role::Mirror(Follow { phase: Phase::Copying(c), .. }) if c.waits_for_write(id) => c.written(here, ok, &mut self.told.1, &mut self.next, out),
            _ => return,
        };
        if serving { self.serving_went(here, went, out) } else { self.mirror_went(here, went, out) }
    }
}

/// It may hold what a store that fills does not: it mirrored one that served, reads its log, or was about to serve with one. Of two
/// that fill the lower one follows, so the other does not wait in vain. `history`: the store that fills held something when it
/// began. Then it does not wait for a mirror that says it holds nothing. An empty one does: that mirror may have been given
/// something since, and an empty store beside it would hide that.
fn may_know_more(c: &Claim, history: bool) -> bool {
    match c.stand {
        Stand::Opening => true, // what it holds is not known yet
        Stand::Mirror => !c.empty || !history,
        Stand::Candidate | Stand::Filling => !c.empty,
        Stand::Serving => false,
    }
}

fn ms(ms: u64) -> Duration {
    Duration::from_millis(ms)
}

/// A pass over the store that said `claim`, in its life `term`: to the newest id of either, and past what either has yet to issue.
fn pass<B: Body>(claim: &Claim, term: Term, here: &Here<'_, B>) -> Pass {
    let next: Vec<ItemId> = claim.upcoming.into_iter().chain(here.ids.upcoming()).collect();
    Pass::new(term, claim.newest.max(here.ledger.newest()), &next)
}

/// The ids in `changes`; of a run no more than would make a list be given up.
fn ids_of<B>(changes: &[Change<B>]) -> Vec<ItemId> {
    let mut out = Vec::new();
    for change in changes {
        match change {
            Change::Live { at, .. } => out.push(at.id),
            Change::Done(run) => out.extend((0..run.count()).map_while(|k| ItemId::new(run.first().term(), run.first().counter() + k)).take(LIST_IDS + 1)),
        }
    }
    out
}
