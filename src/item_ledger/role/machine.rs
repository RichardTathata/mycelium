//! The machine: one node's role, as a function of what it is told.

use super::claim::{Act, Claim, Knows, Lease, Refusal, Reply, Request, Stand, first, may, stands_before};
use super::copy::{Copy, Pace, Told, Went, that_hold};
use super::list::{LIST_IDS, List};
use super::peers::Peers;
use super::status::{Behind, Counters, Status, Warning};
use crate::NodeId;
use crate::election::{FirstLook, RivalWatch};
use crate::item_ledger::{Body, Change, IdSource, ItemId, ItemRef, Judge, Ledger, Limits, Pass, Term};
use std::collections::HashMap;
use std::time::Duration;

/// A configured node with a history listens this long at most before it serves. Not longer with a longer look: what counts is
/// the first exchange with the first peer, which brings the others' advertisements, and each such start waits for it. It is
/// the floor that the first election's settling has too.
pub const FIRST_HEARING_MS: u64 = 2_000;
/// A store that fills serves after this many looks, whoever is missing.
pub const FILL_LOOKS: u64 = 10;
/// A primary that is not seen for this many looks in a row is gone; one that was never seen may only be late.
pub const GONE_LOOKS: u32 = 2;
pub const NEVER_SEEN_LOOKS: u32 = 10;
/// A mirror that sees a better one waits this much longer before it takes the role.
pub const BETTER_MIRROR_LOOKS: u32 = 2;
/// A mirror compares digests every this many looks.
pub const COMPARE_LOOKS: u64 = 3;
/// Differences in a row before a pass. A store under work differs at any one moment.
pub const DIFFERENCES: u32 = 4;
/// The most differences in a row that a mirror asks for, once passes did not bring it into step.
pub const MOST_DIFFERENCES: u32 = 32;
/// A primary whose log refuses changes for this many looks lets a mirror take over.
pub const REFUSED_LOOKS: u32 = 3;
/// How often the last leases are sent before a node that gives way goes on without an answer.
const LEAVE_TRIES: u32 = 3;
/// How many stores a mirror remembers to have taken in whole.
const KNOWS: usize = 4;
/// A node that is not heard for this many looks counts for nothing: four compares.
pub const SILENT_LOOKS: u64 = 4 * COMPARE_LOOKS;

/// What the operator asked this node to be.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    Auto,
    Primary,
    Mirror,
}

#[derive(Clone, Debug)]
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
}

/// What a node sees of the others. [`Sight`](super::Sight) makes it.
#[derive(Clone, Debug, Default)]
pub struct Look {
    /// Every other node whose advertisement counts now, and how often it has been seen to be written.
    pub others: Vec<(NodeId, Claim, u64)>,
    /// Another node was heard in this run, or there is none to hear ([`election::has_peers`](crate::election::has_peers)).
    pub heard: bool,
    /// There is none to hear.
    pub alone: bool,
    /// How long a first view has to settle, as things are now ([`election::settle`](crate::election::settle)).
    pub settle_ms: u64,
    /// This node finds its own advertisement, of its present life. If not, that it sees nobody says nothing.
    pub sees_itself: bool,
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
    Leaving { call: Option<u64>, to: Option<NodeId>, tries: u32 },
}

#[derive(Debug)]
struct Fill {
    since_ms: u64,
    first: Option<FirstLook>,
    /// The mirrors asked once more: each with its call, whether it said yes, and whether it can vouch for a damaged store.
    asked: Peers<(u64, bool, bool)>,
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
    /// The primary has lost nothing, and knew this store in an earlier life.
    vouched_for: bool,
    compare_at: u64,
    differed: u32,
    patience: u32,
}

impl<B> Follow<B> {
    fn new(of: Option<NodeId>) -> Follow<B> {
        Follow { seen_one: of.is_some(), of, term: None, missing: 0, drawing: false, phase: Phase::Idle, list: None, ended: None, needs_pass: true, due_ms: 0, began_ms: 0, took_ms: 0, vouched_for: false, compare_at: 0, differed: 0, patience: DIFFERENCES }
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
/// - **Fill before serving.** A store that knows nothing, or lost part of its log, serves only when every mirror it sees has
///   ended a pass with its present term and has said so once more when asked; or after [`FILL_LOOKS`], and then it names who is
///   missing. It keeps its term when it starts to serve: another would void those passes. The same for a mirror that takes
///   the role before it has taken in the primary it followed: it waits for that one to come back, and names it.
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
    owed: HashMap<u64, Owed<B>>,
    /// The items of each write under way, and who sent them.
    writing: HashMap<u64, (Vec<ItemId>, NodeId)>,
    told: (Option<Term>, Told),
    /// Whose stores this one has taken in whole, the last one last.
    knows: Vec<Knows>,
    /// The primary that this node followed and had not taken in when it was gone. Something may be completed there that this
    /// store would offer again.
    lacks: Option<NodeId>,
    watch: RivalWatch,
    blind: bool,
    counters: Counters,
    since_ms: u64,
    said: Option<(Claim, Doors)>,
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
            owed: HashMap::new(),
            writing: HashMap::new(),
            told: (None, Told::default()),
            knows: Vec::new(),
            lacks: None,
            watch: RivalWatch::default(),
            blind: false,
            counters: Counters::default(),
            since_ms: now_ms,
            said: None,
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
                if let Role::Mirror(f) = &mut self.role {
                    // written as the doors shut: the primary does not have it, so "ended" is not true any more
                    (f.ended, f.needs_pass, f.due_ms) = (None, true, 0);
                }
                self.list(ids, None, &mut out);
            }
            Input::Drawn => {
                if matches!(&self.role, Role::Mirror(f) if f.drawing) {
                    // one may have come into sight meanwhile
                    match self.best(Stand::Serving).or_else(|| self.best(Stand::Filling)) {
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

    /// What this node says of itself now.
    pub fn claim(&self, here: &Here<'_, B>) -> Claim {
        let follow = if let Role::Mirror(f) = &self.role { Some(f) } else { None };
        Claim {
            stand: self.stand(),
            term: Some(here.ids.term()),
            configured: self.config.part == Part::Primary,
            logged: self.config.logged,
            accepts: here.log_accepts,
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
            limit_at_ms: if let Role::Filling(f) = &self.role { self.hurt.is_none().then_some(f.since_ms + FILL_LOOKS * self.config.look_ms) } else { None },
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
            needs_a_mirror_that_knew_it: self.hurt.is_some() && matches!(self.role, Role::Filling(_)) && !self.view.iter().any(|(_, c)| c.can_vouch_for(&self.config.node, here.ids.term())),
            incomplete: self.hurt.clone(),
            log_accepts: here.log_accepts,
            blind: self.blind,
            rivals: self.watch.stats(),
            counters: self.counters,
        }
    }

    // ── looking ──

    fn look(&mut self, here: &Here<'_, B>, look: Look, out: &mut Vec<Effect<B>>) {
        let Look { others, sees_itself, .. } = &look;
        self.looks += 1;
        self.view.clear();
        for (node, claim, _) in others.iter().filter(|(n, ..)| *n != self.config.node && may(n, Act::Claim)) {
            self.view.set(node, claim.clone());
        }
        let looks = self.looks;
        self.lists.retain(|_, l| looks - l.heard <= SILENT_LOOKS);
        self.compared.retain(|_, heard| looks - *heard <= SILENT_LOOKS);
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

    fn best(&self, stand: Stand) -> Option<(NodeId, Claim)> {
        first(&self.config.ring, self.view.iter(), |c| c.stand == stand).map(|(n, c)| (n.clone(), c.clone()))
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
        if let Some((node, _)) = self.best(Stand::Serving).or_else(|| self.best(Stand::Filling)) {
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
        self.lists.clear();
        self.since_ms = here.now_ms;
        if self.hurt.is_none() && self.lacks.is_none() && (self.config.start_empty || !here.ledger.is_empty()) {
            return self.serve(here);
        }
        self.counters.fills += 1;
        let first = (!settled).then(FirstLook::default);
        self.role = Role::Filling(Fill { since_ms: here.now_ms, first, asked: Peers::default() });
        if settled {
            self.look_filling(here, look, out);
        }
    }

    fn serve(&mut self, here: &Here<'_, B>) {
        self.role = Role::Serving { way: Way::None, refused: 0 };
        self.since_ms = here.now_ms;
    }

    /// The mirrors and the nodes that read their log, as this node sees them, that have not compared with its present life; and
    /// the primary it had not taken in when that one was gone.
    fn waiting_for(&self) -> Vec<NodeId> {
        let seen = self.view.iter().filter(|(_, c)| matches!(c.stand, Stand::Mirror | Stand::Opening)).map(|(n, _)| n);
        let gone = self.lacks.iter().filter(|n| !self.view.get(n).is_some_and(|c| matches!(c.stand, Stand::Mirror | Stand::Opening)));
        seen.chain(gone).filter(|n| !self.compared.has(n)).cloned().collect()
    }

    fn look_filling(&mut self, here: &Here<'_, B>, look: &Look, out: &mut Vec<Effect<B>>) {
        if let Some((node, _)) = self.best(Stand::Serving) {
            return self.follow(here, Some(node), out);
        }
        // of two that fill, neither is asked what it holds yet: the order without it
        let plain = |c: &Claim| Claim { empty: true, ..c.clone() };
        let mine = plain(&self.claim(here));
        let others: Vec<(NodeId, Claim)> = self.view.iter().filter(|(_, c)| c.stand == Stand::Filling).map(|(n, c)| (n.clone(), plain(c))).collect();
        if let Some((node, claim)) = first(&self.config.ring, others.iter().map(|(n, c)| (n, c)), |_| true)
            && stands_before(&self.config.ring, (node, claim), (&self.config.node, &mine))
        {
            return self.follow(here, Some(node.clone()), out);
        }
        let seen: Vec<NodeId> = self.view.iter().map(|(n, _)| n.clone()).collect();
        let term = here.ids.term();
        let node = self.config.node.clone();
        let wait_ms = self.config.wait_ms;
        let mirrors: Vec<NodeId> = self.view.iter().filter(|(_, c)| c.stand == Stand::Mirror).map(|(n, _)| n.clone()).collect();
        let lacking = self.lacks.as_ref().is_some_and(|n| !self.view.get(n).is_some_and(|c| c.has_ended(&node, term)));
        let all_said = !lacking
            && self.view.iter().all(|(_, c)| match c.stand {
                Stand::Mirror => c.has_ended(&node, term),
                stand => stand != Stand::Opening,
            });
        let missing = self.waiting_for();
        let (hurt, mine) = (self.hurt.is_some(), self.claim(here));
        let Role::Filling(fill) = &mut self.role else { return };
        let late = here.now_ms >= fill.since_ms + FILL_LOOKS * self.config.look_ms;
        fill.asked.clear(); // the answers to an earlier look's question are of an earlier view
        if let Some(first) = &mut fill.first {
            if !first.ready(ms(here.now_ms - fill.since_ms), ms(look.settle_ms), look.heard, seen) {
                return;
            }
            fill.first = None;
        }
        if all_said && mirrors.is_empty() && !hurt {
            return self.serve(here);
        }
        if all_said && !mirrors.is_empty() {
            for node in mirrors {
                self.next += 1;
                fill.asked.set(&node, (self.next, false, false));
                out.push(Effect::Send { call: self.next, to: node, request: Request::State { claim: mine.clone(), list: false }, wait_ms });
            }
        } else if late && !hurt {
            self.counters.fill_limit_reached += 1;
            out.push(Effect::Warn(Warning::FillLimit { missing }));
            self.serve(here);
        }
    }

    fn look_serving(&mut self, here: &Here<'_, B>, look: &Look, out: &mut Vec<Effect<B>>) {
        let term = here.ids.term();
        let node = self.config.node.clone();
        let looks = self.looks;
        for (n, c) in self.view.iter() {
            if c.has_ended(&node, term) {
                self.compared.set(n, looks);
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
        let better = first(&self.config.ring, self.view.iter(), |c| c.stand == Stand::Serving)
            .filter(|(n, c)| stands_before(&self.config.ring, (n, c), (&self.config.node, &mine)))
            .map(|(n, _)| n.clone());
        let healthy = self.view.iter().any(|(_, c)| c.stand == Stand::Serving && c.accepts);
        let heir = first(&self.config.ring, self.view.iter(), |c| c.stand == Stand::Mirror && c.accepts && c.holds_all_of(&node, term)).map(|(n, _)| n.clone());
        let Role::Serving { way, refused } = &mut self.role else { return };
        *refused = if here.log_accepts { 0 } else { *refused + 1 };
        if *refused >= REFUSED_LOOKS && !healthy && matches!(way, Way::None) && let Some(heir) = heir {
            // It cannot take in work. A mirror can that holds all it holds: that one takes the role when it sees nobody serve.
            self.counters.stepped_down += 1;
            out.push(Effect::Warn(Warning::SteppedDown { for_node: heir }));
            *way = Way::Leaving { call: None, to: None, tries: 0 };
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
            (Way::Leaving { call: None, .. }, _) => self.leave(here, out),
            _ => {}
        }
    }

    fn look_mirror(&mut self, here: &Here<'_, B>, out: &mut Vec<Effect<B>>) {
        let target = self.best(Stand::Serving).or_else(|| self.best(Stand::Filling));
        let mine = self.claim(here);
        let better = self.best(Stand::Mirror).is_some_and(|(n, c)| stands_before(&self.config.ring, (&n, &c), (&self.config.node, &mine)));
        let looks = self.looks;
        let Role::Mirror(f) = &mut self.role else { return };
        if f.drawing {
            return;
        }
        let Some((node, claim)) = target else {
            f.missing += 1;
            let enough = if f.seen_one { GONE_LOOKS } else { NEVER_SEEN_LOOKS } + if better { BETTER_MIRROR_LOOKS } else { 0 };
            if f.missing >= enough {
                f.drawing = true;
                self.lacks = f.of.clone().filter(|of| !self.knows.iter().any(|k| k.node == *of && k.term.is_some()));
                f.phase = Phase::Idle;
                self.counters.promoted += 1;
                out.push(Effect::NewTerm);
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
        let Role::Mirror(f) = &mut self.role else { return };
        let Some(to) = f.of.clone() else { return };
        self.next += 1;
        f.phase = Phase::Asking(self.next);
        f.compare_at = self.looks + COMPARE_LOOKS;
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
            (f.term, f.ended, f.needs_pass, f.due_ms, f.list) = (Some(term), None, true, 0, list.map(|n| (n, looks)));
        } else if f.list.map(|l| l.0) != list {
            // the list was given up, and what was on it is only in a pass
            f.list = list.map(|n| (n, looks));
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
        f.vouched_for = claim.can_vouch_for(&self.config.node, here.ids.term());
        if !f.needs_pass || here.now_ms < f.due_ms {
            return;
        }
        f.began_ms = here.now_ms;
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
                f.ended = f.term.filter(|_| copy.gave);
                f.needs_pass = !(copy.gave && copy.took);
                f.due_ms = here.now_ms + f.took_ms.max(COMPARE_LOOKS * self.config.look_ms);
                let vouched = f.vouched_for;
                let before = self.knows.iter().any(|k| k.node == copy.of && (k.before || k.term.is_some_and(|t| Some(t) != f.term)));
                self.knows.retain(|k| k.node != copy.of);
                if copy.took || before {
                    if self.knows.len() == KNOWS {
                        self.knows.remove(0);
                    }
                    self.knows.push(Knows { node: copy.of.clone(), term: f.term.filter(|_| copy.took), before });
                }
                if copy.took && vouched {
                    self.made_whole();
                }
                self.ask_primary(here, out); // and so tell it
            }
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
                *way = Way::Leaving { call: None, to: Some(to.clone()), tries: 0 };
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
        let Role::Serving { way: Way::Leaving { call, to, tries }, .. } = &mut self.role else { return };
        let to = to.clone();
        let leases = if to.is_some() { self.told.1.running(here) } else { Vec::new() };
        let listed = to.as_ref().and_then(|to| self.lists.get(to)).map_or(0, List::len);
        let (Some(node), Some(life), true) = (to.clone(), self.told.0, *tries < LEAVE_TRIES && (listed > 0 || !leases.is_empty())) else {
            return self.follow(here, to, out);
        };
        if listed > 0 && leases.is_empty() {
            return; // the list is on its way, and its answer comes back here
        }
        *tries += 1;
        self.next += 1;
        *call = Some(self.next);
        let request = Request::Values { to: life, of: here.ids.term(), changes: Vec::new(), leases };
        out.push(Effect::Send { call: self.next, to: node, request, wait_ms: self.config.wait_ms });
    }

    fn left(&mut self, here: &Here<'_, B>, reply: Option<Reply<B>>, out: &mut Vec<Effect<B>>) {
        if let Role::Serving { way: Way::Leaving { call, tries, .. }, .. } = &mut self.role {
            *call = None;
            if matches!(reply, Some(Reply::Values(_))) {
                // Once is enough. They do not count as told: a lease on an item that is still on the list is not taken there,
                // and the pass that follows brings both.
                *tries = LEAVE_TRIES;
            }
        }
        self.leave(here, out);
    }

    fn serving_went(&mut self, here: &Here<'_, B>, went: Went, out: &mut Vec<Effect<B>>) {
        match went {
            Went::On | Went::Stopped => {}
            // if the other did not take all of it, nothing is given up: from the start at the next look
            Went::Over if matches!(&self.role, Role::Serving { way: Way::Copying(c), .. } if c.gave) => self.ask_again(here, out),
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
    fn list(&mut self, ids: impl IntoIterator<Item = ItemId> + Clone, from: Option<&NodeId>, out: &mut Vec<Effect<B>>) {
        let looks = self.looks;
        for (node, list) in self.lists.iter_mut().filter(|(n, _)| Some(*n) != from) {
            let first = list.given_up.is_none();
            if list.add(ids.clone(), looks) {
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
        match to {
            To::Confirmed => self.mirror_confirmed(here, id, reply),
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

    fn mirror_confirmed(&mut self, here: &Here<'_, B>, id: u64, reply: Option<Reply<B>>) {
        let (term, looks) = (here.ids.term(), self.looks);
        let Role::Filling(fill) = &mut self.role else { return };
        let yes = matches!(&reply, Some(Reply::State { claim, .. }) if claim.has_ended(&self.config.node, term));
        if !yes || !here.log_accepts {
            return fill.asked.clear(); // the next look decides again, by what this node is then
        }
        let vouches = matches!(&reply, Some(Reply::State { claim, .. }) if claim.can_vouch_for(&self.config.node, term));
        fill.asked.iter_mut().filter(|(_, a)| a.0 == id).for_each(|(_, a)| *a = (id, true, vouches));
        if fill.asked.iter().all(|(_, a)| a.1) {
            // What a damaged log lost, only a mirror that knew this store before can say. Without one it goes on filling.
            if self.hurt.is_some() && !fill.asked.iter().any(|(_, a)| a.2) {
                return;
            }
            let nodes: Vec<NodeId> = fill.asked.iter().map(|(n, _)| n.clone()).collect();
            nodes.iter().for_each(|n| self.compared.set(n, looks));
            self.lacks = None;
            self.made_whole();
            self.serve(here);
        }
    }

    fn request(&mut self, here: &Here<'_, B>, token: u64, from: NodeId, request: Request<B>, out: &mut Vec<Effect<B>>) {
        let primary = matches!(self.role, Role::Serving { .. } | Role::Filling(_));
        let no = |why| Effect::Answer { token, reply: Reply::No(why) };
        match request {
            Request::State { claim, list } => {
                let mut number = None;
                if primary && may(&from, Act::Claim) {
                    if matches!(self.role, Role::Serving { .. }) && claim.has_ended(&self.config.node, here.ids.term()) {
                        self.compared.set(&from, self.looks);
                    }
                    if let (true, Some(term)) = (list, claim.term) {
                        number = Some(self.keep_list(&from, term)); // and only then is the newest id read, below
                    }
                }
                out.push(Effect::Answer { token, reply: Reply::State { claim: self.claim(here), list: number } });
            }
            Request::Compare { .. } if !may(&from, Act::Compare) => out.push(no(Refusal::NotAllowed)),
            Request::Compare { .. } if !primary => out.push(no(Refusal::NotMine(self.stand()))),
            Request::Compare { ask, leases } => match here.ledger.answer(&ask, &here.judge(), &self.config.limits) {
                Ok((answer, changes)) => {
                    let leases = leases.into_iter().filter(|(at, _)| answer.to.is_none_or(|to| at.id < to)).collect();
                    self.owe(here, token, from, Reply::Compare(answer), changes, leases, out)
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
                    Ok(got) => self.owe(here, token, from, Reply::Values(got.ack), got.take, leases, out),
                    Err(e) => out.push(no(Refusal::Page(e))),
                }
            }
        }
    }

    /// Answer now, or when what the message changes is written.
    #[allow(clippy::too_many_arguments)]
    fn owe(&mut self, here: &Here<'_, B>, token: u64, from: NodeId, reply: Reply<B>, changes: Vec<Change<B>>, leases: Vec<Lease>, out: &mut Vec<Effect<B>>) {
        if changes.is_empty() {
            out.extend(that_hold(here, leases).map(Effect::Lease));
            return out.push(Effect::Answer { token, reply });
        }
        self.next += 1;
        self.writing.insert(self.next, (ids_of(&changes), from));
        self.owed.insert(self.next, Owed { token, reply, leases });
        out.push(Effect::Write { write: self.next, changes });
    }

    /// The writes that a copy asked for: what they change goes on the lists for others when they are made.
    fn remember_writes(&mut self, out: &[Effect<B>]) {
        let of = match &self.role {
            Role::Serving { way: Way::Copying(c), .. } | Role::Mirror(Follow { phase: Phase::Copying(c), .. }) => c.of.clone(),
            _ => return,
        };
        for e in out {
            if let Effect::Write { write, changes } = e {
                self.writing.entry(*write).or_insert_with(|| (ids_of(changes), of.clone()));
            }
        }
    }

    fn written(&mut self, here: &Here<'_, B>, id: u64, ok: bool, out: &mut Vec<Effect<B>>) {
        if let Some((ids, from)) = self.writing.remove(&id).filter(|_| ok) {
            self.list(ids, Some(&from), out);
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
