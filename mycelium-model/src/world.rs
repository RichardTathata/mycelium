//! **The code, held to the model**: two or three of `mycelium::item_ledger::role::Machine` on a simulated network, each of
//! whose steps must be steps of [`crate::store`].
//!
//! # How they are tied
//!
//! A run is random: messages arrive late, twice or never, a node looks at advertisements of an earlier moment, logs refuse,
//! nodes hang, crash and come back with all, a part or nothing of their log, and callers put, take, advance and finish items at
//! any node whose doors are open. After each event the world is read as a state of the model ([`World::read`]). **The model
//! has to reach that state from the one before in at most [`STEPS`] of its own actions**, and each of its properties has to
//! hold there. When the outside then keeps still, the world comes to rest: one node serves, and all hold the same.
//!
//! # What is read, and what is given
//!
//! - *Compared:* each node's role, what it holds under each item, whether its log refuses, whether it hangs, whether its
//!   history is incomplete, and with whose present life its pass has ended.
//! - *Given to the model,* since the machine knows them from its own messages: what a node last saw of the others, and that its
//!   copy is over, with what it held when that began. That such a view can occur is the model's own `stale=1`; that a finished
//!   copy means what it says is checked here directly.
//! - *Not compared:* leases. That no item is granted twice under a lease is checked here at rest.

use crate::store::{Action, Fault, K, N, NOBODY, Node, Role, State, StoreModel, Walk, done, live};
use mycelium::NodeId;
use mycelium::item_ledger::role::{Claim, Doors, Effect, Here, Input, Lease, Leases, Look, Machine, Part, Reply, Request, RoleConfig, Stand, Status, Warning};
use mycelium::item_ledger::{Body, Change, Fingerprint, IdSource, ItemId, ItemRef, Ledger, Limits, Run, Standing, Term};
use stateright::Model;
use std::collections::{HashMap, VecDeque};
use std::time::Duration;

/// The most actions of the model that one event may take: a value for each item at one node (3), a mirror's "ended", a change
/// of role, and what follows from it at once.
pub const STEPS: usize = 8;
/// Between two looks.
const LOOK: u64 = 10_000;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Content(pub u8);
impl Body for Content {
    fn fingerprint(&self) -> Fingerprint {
        Fingerprint([self.0; 16]) // ordered as the model orders contents
    }
    fn size(&self) -> usize {
        1
    }
}

#[derive(Default)]
struct Table(HashMap<ItemRef, u64>, u64);
impl Leases for Table {
    fn left_ms(&self, at: ItemRef) -> Option<u64> {
        self.0.get(&at).and_then(|until| until.checked_sub(self.1)).filter(|ms| *ms > 0)
    }
    fn running(&self) -> Vec<Lease> {
        let mut all: Vec<Lease> = self.0.keys().filter_map(|at| self.left_ms(*at).map(|ms| (*at, ms))).collect();
        all.sort_unstable();
        all
    }
}

pub struct Setup {
    pub parts: Vec<Part>,
    /// What a crash leaves of each node's log, as in the model: `n`othing, the `w`hole, a `p`art, a `d`amaged file.
    pub logs: Vec<char>,
    pub items: usize,
    pub hops: u8,
    pub crashes: u8,
    pub sick: bool,
    pub hang: bool,
    /// Most entries in one page: 1 makes the most steps.
    pub page: usize,
    pub events: usize,
    /// Stores are stopped too, and not only killed. Off, a seed is the run it was before there were stops.
    pub stops: bool,
}

struct Station {
    id: NodeId,
    up: bool,
    opening: bool,
    hung: bool,
    sick: bool,
    hurt: bool,
    /// Its callers are shut out, and it has been told to stop.
    stops: bool,
    machine: Option<Machine<Content>>,
    ledger: Ledger<Content>,
    ids: IdSource,
    log: Vec<Change<Content>>,
    leases: Table,
    open_doors: bool,
    /// What the driver has under way.
    under_way: VecDeque<Later>,
    /// Every advertisement so far, and of each other node the one last received.
    adverts: Vec<Option<Claim>>,
    received: Vec<Option<usize>>,
    /// What the machine was last shown, in the model's terms.
    saw: [Option<(Role, bool, bool, bool)>; N],
    /// What it held when its copy began, and to whom.
    copy: Option<(u8, [u8; K])>,
    /// The last other store that this one asked to begin a pass: it and its life, and what both held then.
    began: Option<(usize, u64, [u8; K], [u8; K])>,
    /// The life its pass was last seen to have ended with.
    ended: Option<Term>,
    /// The nodes that said, since its last look, that a pass with its present life had ended.
    told_ended: Vec<usize>,
    lives: u64,
}

/// A write that is on its way to the disk, or a term that is being drawn. **A write is applied and told to the machine in one
/// step, and that may be long after it was asked for:** the role, and the store that is followed, may have changed.
#[derive(Clone, Debug)]
enum Later {
    Write { write: u64, changes: Vec<Change<Content>> },
    /// A caller's, begun while the doors were open.
    Work { change: Change<Content>, k: usize },
    Drawn,
}

struct Flight {
    from: usize,
    to: usize,
    call: u64,
    life: u64,
    message: Message,
    /// An answer: what the store that gave it held then.
    held: [u8; K],
}

#[derive(Clone, Debug)]
enum Message {
    Ask(Request<Content>),
    Answer(Reply<Content>),
}

pub struct World {
    pub setup: Setup,
    nodes: Vec<Station>,
    net: Vec<Flight>,
    /// Calls that wait for an answer: node, its life, call.
    waiting: Vec<(usize, u64, u64)>,
    tokens: HashMap<u64, (usize, u64, u64)>,
    next: u64,
    pub items: [Option<ItemId>; K],
    now: u64,
    model: StoreModel,
    pub state: State,
    random: u64,
    pub trace: Vec<String>,
    /// How often each kind of event happened, and which warnings were given.
    pub seen: std::collections::BTreeMap<String, u64>,
    quiet: bool,
    /// The nodes that said, in this event, that they open because their wait is over. Time is not in the model, which lets it run out
    /// at any moment: so without this it would accept a node that opens too soon.
    late: [bool; N],
    /// The node that has just looked.
    looked: Option<usize>,
}

type Broken = String;

impl World {
    /// `seed` is the whole of a run's chance.
    pub fn new(setup: Setup, seed: u64) -> World {
        let count = setup.parts.len();
        // the model ranks nodes by number: name them in the ring's order
        let mut ids: Vec<NodeId> = (0..count as u16).map(|i| NodeId::new("127.0.0.1", 40_000 + i).expect("an address")).collect();
        ids = mycelium::election::rank("tuple/w.primary", &ids.clone(), mycelium::election::Rule::Rendezvous).into_iter().cloned().collect();
        let nodes: Vec<Station> = ids
            .into_iter()
            .map(|id| Station {
                id,
                up: false,
                opening: false,
                hung: false,
                sick: false,
                hurt: false,
                machine: None,
                ledger: Ledger::new(),
                ids: IdSource::for_test(Term::for_test(1, None, 0)),
                log: Vec::new(),
                leases: Table::default(),
                open_doors: false,
                under_way: VecDeque::new(),
                adverts: Vec::new(),
                received: vec![None; count],
                saw: [None; N],
                stops: false,
                copy: None,
                began: None,
                ended: None,
                told_ended: Vec::new(),
                lives: 0,
            })
            .collect();
        let blank = Node { role: Role::Down, conf: false, second: false, sick: false, ahead: false, hung: false, x: [0; K], lease: [0; K], view: [None; N], ended: NOBODY, hurt: false, full: 0, knew: 0, walk: Walk::default(), was: 0 };
        let n = setup.parts.iter().map(|p| Node { conf: *p == Part::Primary, second: *p == Part::Mirror, ..blank }).collect();
        let state = State { n, ever: [0; K], crash: setup.crashes, bad: 0 };
        let model = StoreModel {
            init: state.clone(),
            items: setup.items,
            hops: setup.hops,
            log: setup.logs.clone(),
            m: Fault::None,
            sick: true,
            clone: false,
            late: true,
            blind: true,
            stale: false,
            hang: true,
            forgood: false,
            work: true,
            takes: false,
            two: true,
            calm: false,
            puts: false,
            walk: true,
            lands: true,
            wakes: true,
            ahead: 0,
        };
        World { setup, nodes, net: Vec::new(), waiting: Vec::new(), tokens: HashMap::new(), next: 0, items: [None; K], now: 1_000_000, model, state, random: seed, trace: Vec::new(), seen: Default::default(), quiet: false, late: [false; N], looked: None }
    }

    fn below(&mut self, n: usize) -> usize {
        self.random = self.random.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.random;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        ((z ^ (z >> 31)) % n as u64) as usize
    }

    fn wall(&self) -> u64 {
        1_800_000_000_000 + self.now
    }

    // ── the world as the model sees it ──

    /// A store's value for each item, in the model's numbers.
    fn holds(&self, i: usize) -> [u8; K] {
        std::array::from_fn(|k| match self.items[k].and_then(|id| self.nodes[i].ledger.value(id)) {
            None => 0,
            Some(v) => match v.standing {
                Standing::Live(print) => live(v.hop as u8, print.0[0]),
                Standing::Done => done(v.hop as u8),
            },
        })
    }

    fn role(&self, i: usize) -> Role {
        let node = &self.nodes[i];
        match &node.machine {
            _ if !node.up => Role::Down,
            None => Role::Opening,
            Some(m) => match m.stand() {
                Stand::Opening => Role::Opening,
                Stand::Candidate => Role::Candidate,
                Stand::Filling => Role::Fill,
                Stand::Serving => Role::Serve,
                Stand::Mirror => Role::Follow,
            },
        }
    }

    fn claim(&self, i: usize) -> Claim {
        let node = &self.nodes[i];
        match &node.machine {
            Some(m) => m.claim(&self.here(i)),
            None => Claim::opening(self.setup.parts[i] == Part::Primary),
        }
    }

    fn here(&self, i: usize) -> Here<'_, Content> {
        let node = &self.nodes[i];
        Here { ledger: &node.ledger, ids: &node.ids, leases: &node.leases, log_accepts: !node.sick, incomplete: node.hurt, now_ms: self.now, wall_ms: self.wall() }
    }

    /// This world as a state of the model.
    pub fn read(&self) -> State {
        let mut s = self.state.clone();
        for i in 0..self.nodes.len() {
            let claim = self.claim(i);
            let ended = claim.follows.as_ref().and_then(|f| self.nodes.iter().position(|n| n.id == *f)).filter(|j| {
                self.nodes[*j].machine.is_some() && claim.ended == Some(self.nodes[*j].ids.term())
            });
            let node = &self.nodes[i];
            let n = &mut s.n[i];
            n.role = self.role(i);
            n.x = self.holds(i);
            (n.sick, n.hung) = (node.sick, node.hung);
            n.hurt = node.machine.as_ref().map_or(node.hurt, |m| m.status(&self.here(i)).incomplete.is_some());
            n.ended = ended.map_or(NOBODY, |j| j as u8);
        }
        s
    }

    fn give_views(&self, s: &mut State) {
        for (i, node) in self.nodes.iter().enumerate() {
            let me = s.n[i].role;
            s.n[i].view = node.saw.map(|v| v.and_then(|(role, empty, sick, hurt)| StoreModel::shown(me, role, (empty, sick, hurt))));
            let claim = self.claim(i);
            let known = |before: bool| {
                let bits = claim.knows.iter().filter_map(|k| {
                    let j = self.nodes.iter().position(|n| n.id == k.node)?;
                    let present = self.nodes[j].machine.is_some() && Some(self.nodes[j].ids.term()) == k.term;
                    (if before { k.before || (k.term.is_some() && !present) } else { present }).then_some(1 << j)
                });
                bits.fold(0, |a, b| a | b)
            };
            (s.n[i].full, s.n[i].knew) = (known(false), known(true));
            s.n[i].walk = match node.copy {
                Some((to, had)) if me == Role::Serve => Walk { to, stage: 4, had, ..Walk::default() },
                _ => Walk::default(),
            };
        }
    }

    fn same(a: &State, b: &State) -> bool {
        // "ended" with a store that no longer serves counts for nothing: should it serve again, it is under a new term
        let ended = |s: &State, n: &Node| s.n.get(n.ended as usize).filter(|j| matches!(j.role, Role::Serve | Role::Fill)).map(|_| n.ended);
        a.n.iter().zip(&b.n).all(|(x, y)| (x.role, x.x, x.sick, x.hung, x.hurt, ended(a, x)) == (y.role, y.x, y.sick, y.hung, y.hurt, ended(b, y)))
    }

    /// Each mirror in the sight of `i` that may know more has answered its present question so: a pass with this life had ended.
    /// Such an answer takes its time, and the mirror may follow another by now. **No more than that:** one that had ended once, and
    /// was given something since, has taken it back, and a node that opens all the same is wrong.
    fn had_ended(&self, s: &State, i: usize) -> bool {
        let view = s.n[i].view;
        (0..s.n.len()).all(|j| match view[j] {
            Some((Role::Opening, ..)) => false,
            Some((role @ (Role::Follow | Role::Fill), empty, ..)) => empty && (role == Role::Fill || !s.n[i].empty()) || self.nodes[i].told_ended.contains(&j),
            _ => true,
        })
    }

    /// The model has to follow: by `exact` first, if the event is one of the outside's, and then in its own steps.
    fn follow(&mut self, what: &str, exact: Option<Action>) -> Result<(), Broken> {
        let goal = self.read();
        let late = std::mem::take(&mut self.late);
        let mut start = self.state.clone();
        self.give_views(&mut start);
        if let Some(action) = exact {
            let mut allowed = Vec::new();
            self.model.actions(&start, &mut allowed);
            if !allowed.contains(&action) {
                return Err(self.failure(what, &start, &goal, &format!("the model does not allow {action:?}")));
            }
            start = self.model.next_state(&start, action).unwrap_or(start);
            self.give_views(&mut start);
        }
        let mut found = Self::same(&start, &goal).then(|| start.clone());
        // Two of the model's steps may lead to one state, one of them where a rule forbids it: the way that breaks nothing counts.
        let mut broken = None;
        let (mut front, mut met) = (vec![start.clone()], std::collections::HashSet::from([start.clone()]));
        for _ in 0..STEPS {
            if found.is_some() || front.is_empty() {
                break;
            }
            let mut after = Vec::new();
            for s in &front {
                let mut actions = Vec::new();
                self.model.actions(s, &mut actions);
                for a in actions {
                    let mine = match a {
                        Action::Late(i, k, e) => goal.n[i as usize].x[k as usize] >= e && s.n[i as usize].x[k as usize] < e,
                        Action::See(..) => false,
                        // or its mirrors had ended with this very life, and one follows another since it said so
                        Action::Limit(i) => late[i as usize] || self.had_ended(s, i as usize),
                        Action::Forget(_) | Action::LateYes(..) | Action::LateEnd(_) | Action::Rash(_) | Action::Lean(_) | Action::Woke(_) | Action::LateStep(_) | Action::Wait(_) => true,
                        _ => !crate::store::outside(&a),
                    };
                    if !mine {
                        continue;
                    }
                    let Some(n) = self.model.next_state(s, a) else { continue };
                    // no way back: a value past the goal's stays past it
                    if n.n.iter().zip(&goal.n).any(|(a, b)| (0..K).any(|k| a.x[k] > b.x[k])) || !met.insert(n.clone()) {
                        continue;
                    }
                    if Self::same(&n, &goal) {
                        if n.bad == start.bad {
                            found = Some(n);
                            break;
                        }
                        broken = broken.or(Some(n));
                        continue;
                    }
                    after.push(n);
                }
                if found.is_some() {
                    break;
                }
            }
            front = after;
        }
        let Some(mut state) = found.or(broken) else {
            return Err(self.failure(what, &start, &goal, &format!("not reached in {STEPS} of the model's steps, {} states tried", met.len())));
        };
        self.give_views(&mut state);
        for property in self.model.properties() {
            if property.expectation == stateright::Expectation::Always && !property.name.starts_with("at rest") && !(property.condition)(&self.model, &state) {
                return Err(self.failure(what, &start, &state, property.name));
            }
        }
        self.state = state;
        Ok(())
    }

    fn failure(&self, what: &str, from: &State, to: &State, why: &str) -> Broken {
        // the whole run, if asked for
        let tail = std::env::var("MYCELIUM_WORLD_TAIL").ok().and_then(|n| n.parse().ok()).unwrap_or(60);
        let mut could = Vec::new();
        self.model.actions(from, &mut could);
        could.retain(|a| !crate::store::outside(a));
        let show = |s: &State| s.n.iter().enumerate().map(|(i, n)| format!("\n    {i}: {n:?}")).collect::<String>();
        let tail = self.trace[self.trace.len().saturating_sub(tail)..].join("\n    ");
        format!("{why}\n  event: {what}\n  before (crashes left {}, values made {:?}):{}\n  after:{}\n  the model could do instead: {could:?}\n  the run:\n    {tail}", from.crash, from.ever, show(from), show(to))
    }

    // ── the driver ──

    fn step(&mut self, i: usize, input: Input<Content>) {
        let Some(mut machine) = self.nodes[i].machine.take() else { return };
        self.nodes[i].leases.1 = self.now;
        let effects = machine.step(&self.here(i), input);
        self.nodes[i].machine = Some(machine);
        self.note_the_view(i);
        for e in effects {
            self.perform(i, e);
        }
    }

    /// What the machine sees now: a message changes it too.
    fn note_the_view(&mut self, i: usize) {
        let mut saw = [None; N];
        for (node, claim) in self.nodes[i].machine.as_ref().map(Machine::sees).unwrap_or_default() {
            let role = match claim.stand {
                Stand::Opening => Role::Opening,
                Stand::Candidate => Role::Candidate,
                Stand::Filling => Role::Fill,
                Stand::Serving => Role::Serve,
                Stand::Mirror => Role::Follow,
            };
            if let Some(j) = self.nodes.iter().position(|n| n.id == node) {
                saw[j] = Some((role, claim.empty, !claim.accepts, !claim.whole));
            }
        }
        self.nodes[i].saw = saw;
    }

    fn perform(&mut self, i: usize, effect: Effect<Content>) {
        let life = self.nodes[i].lives;
        match effect {
            Effect::Send { call, to, request, .. } => {
                let to = self.nodes.iter().position(|n| n.id == to).expect("a node of this world");
                *self.seen.entry(format!("sent {}", match &request {
                    Request::State { .. } => "state",
                    Request::Compare { .. } => "compare",
                    Request::Values { .. } => "values",
                    Request::Leaves { you: true, .. } => "leaves, serve",
                    Request::Leaves { .. } => "leaves",
                })).or_default() += 1;
                self.waiting.push((i, life, call));
                self.net.push(Flight { from: i, to, call, life, message: Message::Ask(request), held: [0; K] });
            }
            Effect::Answer { token, reply } => {
                let Some((to, life, call)) = self.tokens.remove(&token) else { panic!("answered twice") };
                let held = self.holds(i);
                self.net.push(Flight { from: i, to, call, life, message: Message::Answer(reply), held });
            }
            Effect::Write { write, changes } => {
                self.nodes[i].under_way.push_back(Later::Write { write, changes });
            }
            Effect::NewTerm => {
                self.draw(i);
                self.nodes[i].under_way.push_back(Later::Drawn);
            }
            Effect::MadeWhole => self.nodes[i].hurt &= self.nodes[i].sick,
            Effect::Advertise => {
                let claim = self.claim(i);
                self.nodes[i].adverts.push(Some(claim));
            }
            Effect::Doors(doors) => self.nodes[i].open_doors = doors == Doors::Open,
            // a look comes when it comes: whatever lies between is what this is about
            Effect::Look => *self.seen.entry("asked for a look".into()).or_default() += 1,
            Effect::Lease((at, ms)) => {
                let until = self.now + ms;
                let lease = self.nodes[i].leases.0.entry(at).or_insert(until);
                *lease = until.max(*lease);
            }
            Effect::Warn(w) => {
                self.late[i] |= matches!(w, Warning::FillLimit { .. });
                let name = match w {
                    Warning::FillLimit { .. } => "warned: fill limit",
                    Warning::Rivals { .. } => "warned: rivals",
                    Warning::GaveWay { .. } => "warned: gave way",
                    Warning::TwoConfigured { .. } => "warned: two configured",
                    Warning::SteppedDown { .. } => "warned: stepped down",
                    Warning::ConfiguredAsMirror { .. } => "warned: configured as mirror",
                    _ => "warned: other",
                };
                *self.seen.entry(name.into()).or_default() += 1;
            }
        }
    }

    fn apply(&mut self, i: usize, change: Change<Content>) {
        if let Change::Live { at, .. } = &change {
            self.nodes[i].ids.step_over(at.id);
        }
        self.nodes[i].log.push(change.clone());
        let _ = self.nodes[i].ledger.apply(change);
    }

    fn draw(&mut self, i: usize) {
        let random = self.below(1 << 40) as u64;
        let newest = self.nodes[i].ledger.newest_term();
        self.nodes[i].ids = IdSource::for_test(Term::for_test(self.wall(), newest, random));
    }

    // ── events ──

    /// One random event. Too few of a kind to choose from is no event.
    pub fn event(&mut self) -> Result<(), Broken> {
        self.now += self.below(LOOK as usize / 8) as u64;
        let i = self.below(self.nodes.len());
        let mut exact = None;
        let what = match self.below(100) {
            0..22 => self.look(i),
            22..32 => self.receive_advert(i),
            32..62 => self.deliver(),
            62..74 => self.finish(i, &mut exact),
            74..79 => self.give_up(),
            79..94 => self.work(i),
            _ => self.fault(i, &mut exact),
        };
        let Some(what) = what else { return Ok(()) };
        self.done(what, exact)
    }

    fn done(&mut self, what: String, exact: Option<Action>) -> Result<(), Broken> {
        self.trace.push(what.clone());
        *self.seen.entry(what.split([' ', '(']).next().unwrap_or_default().to_string()).or_default() += 1;
        self.passes_kept_their_promise(&what)?;
        // where only "ended" says that a store that fills still lacks something: to take "it has taken in all" for it is seen here
        let took_only = |i: usize, j: usize| {
            let (term, claim) = (self.nodes[i].ids.term(), self.claim(j));
            let (mine, theirs) = (self.holds(i), self.holds(j));
            i != j && (0..K).any(|k| theirs[k] > mine[k]) && self.role(i) == Role::Fill && self.role(j) == Role::Follow && claim.ended != Some(term) && claim.knows.iter().any(|k| k.term == Some(term))
        };
        let nodes = 0..self.nodes.len();
        if nodes.clone().any(|i| nodes.clone().any(|j| took_only(i, j))) {
            *self.seen.entry("a mirror took all and holds more".into()).or_default() += 1;
        }
        self.follow(&what, exact)?;
        // what was answered since the last look counted in this one, and in none after it
        if let Some(i) = self.looked.take() {
            self.nodes[i].told_ended.clear();
        }
        Ok(())
    }

    /// When a mirror says "ended", each store holds what the other held when the pass began, or something further on.
    fn passes_kept_their_promise(&mut self, what: &str) -> Result<(), Broken> {
        for i in 0..self.nodes.len() {
            let ended = self.claim(i).ended;
            if ended.is_some() && ended != self.nodes[i].ended {
                let (j, life, mine, theirs) = self.nodes[i].began.expect("it asked");
                let (now, there) = (self.holds(i), self.holds(j));
                let all = self.claim(i).knows.iter().any(|k| k.node == self.nodes[j].id && k.term == ended);
                if (all && (0..K).any(|k| now[k] < theirs[k])) || (self.nodes[j].lives == life && (0..K).any(|k| there[k] < mine[k])) {
                    return Err(self.failure(what, &self.state, &self.read(), &format!("{i} ended a pass with {j}: they held {mine:?} and {theirs:?}, and hold {now:?} and {there:?}")));
                }
            }
            self.nodes[i].ended = ended;
        }
        Ok(())
    }

    fn look(&mut self, i: usize) -> Option<String> {
        if self.nodes[i].machine.is_none() || self.nodes[i].hung {
            return None;
        }
        let mut others = Vec::new();
        for j in (0..self.nodes.len()).filter(|j| *j != i) {
            if let Some(claim) = self.nodes[i].received[j].and_then(|v| self.nodes[j].adverts[v].clone()) {
                others.push((self.nodes[j].id.clone(), claim, self.nodes[i].received[j].unwrap_or(0) as u64));
            }
        }
        let heard = !others.is_empty();
        let sees_itself = self.quiet || self.below(16) > 0;
        self.step(i, Input::Look(Look { others, heard, alone: false, settle_ms: 2 * LOOK, sees_itself, ahead_of: None }));
        self.looked = Some(i);
        let saw = self.nodes[i].saw;
        Some(format!("look {i}: saw {saw:?}"))
    }

    /// An advertisement arrives: the newest, or one between that and the last one received.
    fn receive_advert(&mut self, i: usize) -> Option<String> {
        let j = self.below(self.nodes.len());
        let last = self.nodes[j].adverts.len().checked_sub(1)?;
        let have = self.nodes[i].received[j].unwrap_or(0);
        if i == j || !self.nodes[i].up || (self.nodes[i].received[j] == Some(last)) {
            return None;
        }
        let v = if self.quiet || self.below(3) > 0 { last } else { have + self.below(last - have + 1) };
        self.nodes[i].received[j] = Some(v);
        Some(format!("advert {j} -> {i}: {:?}", self.nodes[j].adverts[v].as_ref().map(|c| c.stand)))
    }

    fn deliver(&mut self) -> Option<String> {
        if self.net.is_empty() {
            return None;
        }
        let f = if self.quiet { 0 } else { self.below(self.net.len()) };
        // what arrives may arrive again
        let again = !self.quiet && self.below(8) == 0;
        let (from, to, call, life, message) = (self.net[f].from, self.net[f].to, self.net[f].call, self.net[f].life, self.net[f].message.clone());
        let held = self.net[f].held;
        if self.nodes[to].hung {
            return None;
        }
        if !again {
            self.net.remove(f);
        }
        let what = format!("deliver {from} -> {to}: {}", format!("{message:?}").chars().take(160).collect::<String>());
        match message {
            Message::Ask(request) => {
                self.nodes[to].machine.as_ref()?;
                self.next += 1;
                self.tokens.insert(self.next, (from, life, call));
                let (token, from) = (self.next, self.nodes[from].id.clone());
                self.step(to, Input::Request { token, from, request });
            }
            Message::Answer(reply) => {
                let at = self.waiting.iter().position(|w| *w == (to, life, call))?;
                self.waiting.remove(at);
                if self.nodes[to].lives != life {
                    return None;
                }
                if let Reply::State { claim, .. } = &reply {
                    let me = &self.nodes[to];
                    let ended = claim.follows.as_ref() == Some(&me.id) && claim.ended == Some(me.ids.term());
                    self.nodes[to].told_ended.retain(|n| *n != from);
                    if ended {
                        self.nodes[to].told_ended.push(from);
                    }
                }
                let (state, asked) = (matches!(&reply, Reply::State { .. }), self.seen.get("sent compare").copied());
                self.step(to, Input::Reply { call, reply: Some(reply) });
                if state && self.seen.get("sent compare").copied() != asked {
                    self.nodes[to].began = Some((from, self.nodes[from].lives, self.holds(to), held)); // it acted on this one
                }
                self.watch_copy(to);
            }
        }
        Some(what)
    }

    /// Something that the driver has under way is done, in any order, and the machine is told.
    fn finish(&mut self, i: usize, exact: &mut Option<Action>) -> Option<String> {
        if self.nodes[i].hung || self.nodes[i].under_way.is_empty() {
            return None;
        }
        let which = if self.quiet { 0 } else { self.below(self.nodes[i].under_way.len()) };
        let later = self.nodes[i].under_way.remove(which)?;
        let what = format!("done {i}: {later:?}");
        let ok = !self.nodes[i].sick;
        match later {
            Later::Write { write, changes } => {
                if ok {
                    changes.into_iter().for_each(|c| self.apply(i, c));
                }
                self.step(i, Input::Written { write, ok });
            }
            Later::Work { change, k } if ok => {
                let (at, value) = match &change {
                    Change::Live { at, body } => (*at, live(at.hop as u8, body.0)),
                    Change::Done(run) => (ItemRef { id: run.first(), hop: run.hop() }, done(run.hop() as u8)),
                };
                self.apply(i, change);
                self.nodes[i].leases.0.remove(&match value {
                    v if crate::store::is_live(v) && at.hop > 0 => ItemRef { hop: at.hop - 1, ..at },
                    _ => at,
                });
                *exact = Some(Action::Land(i as u8, k as u8, value));
                self.step(i, Input::Changed(vec![at.id]));
            }
            Later::Work { .. } => return None, // refused, and the caller is told so
            Later::Drawn => self.step(i, Input::Drawn),
        }
        self.watch_copy(i);
        Some(what)
    }

    /// No answer came in time.
    fn give_up(&mut self) -> Option<String> {
        if self.waiting.is_empty() {
            return None;
        }
        let w = self.below(self.waiting.len());
        let (i, life, call) = self.waiting[w];
        if self.nodes[i].hung {
            return None;
        }
        self.waiting.remove(w);
        if self.nodes[i].lives != life {
            return None;
        }
        self.step(i, Input::Reply { call, reply: None });
        Some(format!("timeout {i}: call {call}"))
    }

    /// Follow a serving node's copy: what it held when it began.
    fn watch_copy(&mut self, i: usize) {
        let status = self.nodes[i].machine.as_ref().map(|m| m.status(&self.here(i)));
        let to = status.and_then(|s| s.giving_way_to).and_then(|n| self.nodes.iter().position(|m| m.id == n));
        match (to, self.nodes[i].copy) {
            (Some(j), Some((was, _))) if was as usize == j => {}
            (Some(j), _) => self.nodes[i].copy = Some((j as u8, self.holds(i))),
            (None, _) if self.role(i) == Role::Serve => self.nodes[i].copy = None,
            _ => {}
        }
    }

    fn work(&mut self, i: usize) -> Option<String> {
        let node = &self.nodes[i];
        if !node.up || node.hung || node.sick || !node.open_doors || node.stops {
            return None;
        }
        let k = self.below(self.setup.items);
        let (change, action) = match self.items[k] {
            None => {
                let id = self.nodes[i].ids.issue().expect("an id");
                self.items[k] = Some(id);
                (Change::Live { at: ItemRef { id, hop: 0 }, body: Content(0) }, format!("puts {k}"))
            }
            Some(id) => {
                let v = self.nodes[i].ledger.value(id)?;
                let at = ItemRef { id, hop: v.hop };
                if v.standing == Standing::Done {
                    return None;
                }
                match self.below(4) {
                    0 | 1 => {
                        if self.nodes[i].leases.left_ms(at).is_some() {
                            return None;
                        }
                        let until = self.now + LOOK * 1_000_000;
                        self.nodes[i].leases.0.insert(at, until);
                        return Some(format!("take {i}: item {k}"));
                    }
                    2 if v.hop + 1 < u32::from(self.setup.hops) => {
                        let v = self.below(2) as u8;
                        (Change::Live { at: at.next()?, body: Content(v) }, format!("advances {k}"))
                    }
                    _ => (Change::Done(Run::one(at)), format!("finishes {k}")),
                }
            }
        };
        self.nodes[i].under_way.push_back(Later::Work { change, k });
        Some(format!("work {i}: {action}"))
    }

    fn fault(&mut self, i: usize, exact: &mut Option<Action>) -> Option<String> {
        let me = i as u8;
        // a stop ends as a crash does, so it needs one of them
        let stopping = self.nodes.iter().filter(|n| n.stops).count();
        let spare = usize::from(self.state.crash) > stopping;
        let left = self.nodes[i].stops && self.nodes[i].machine.as_ref().is_some_and(Machine::has_left);
        let works = self.nodes[i].under_way.iter().any(|l| matches!(l, Later::Work { .. }));
        match self.below(6) {
            0 if left || (self.nodes[i].stops && self.below(4) == 0) => {
                *exact = Some(Action::Crash(me, self.crash(i)));
                Some(format!("{} {i}: with {:?}", if left { "left" } else { "killed-as-it-stops" }, self.holds(i)))
            }
            0 if self.setup.stops && spare && !self.nodes[i].stops && !works && !self.nodes[i].hung && self.nodes[i].machine.is_some() && self.below(2) == 0 => {
                self.nodes[i].stops = true;
                self.step(i, Input::Stop);
                Some(format!("stop {i}"))
            }
            0 if self.nodes[i].up && spare && !self.nodes[i].stops => {
                *exact = Some(Action::Crash(me, self.crash(i)));
                Some(format!("crash {i}: left with {:?}", self.holds(i)))
            }
            1 | 2 => self.start(i),
            3 if self.setup.sick && self.nodes[i].machine.is_some() && !self.nodes[i].hung && self.setup.logs[i] != 'n' => {
                self.nodes[i].sick = !self.nodes[i].sick;
                *exact = Some(if self.nodes[i].sick { Action::Sick(me) } else { Action::Cure(me) });
                Some(format!("log {i}: refuses {}", self.nodes[i].sick))
            }
            4 if self.setup.hang && self.nodes[i].machine.is_some() && (self.nodes[i].hung || self.role(i) == Role::Follow) => {
                self.nodes[i].hung = !self.nodes[i].hung;
                *exact = Some(if self.nodes[i].hung { Action::Hang(me) } else { Action::Wake(me) });
                Some(format!("hang {i}: {}", self.nodes[i].hung))
            }
            // its advertisements lapse at one of the others
            5 => {
                let j = self.below(self.nodes.len());
                if i == j || self.nodes[i].received[j].is_none() || (self.quiet && self.nodes[j].up) {
                    return None;
                }
                self.nodes[i].received[j] = None;
                Some(format!("lapse {i}: no longer sees {j}"))
            }
            _ => None,
        }
    }

    /// The store is gone from memory. What is left of its log, by kind.
    fn crash(&mut self, i: usize) -> [u8; K] {
        let len = self.nodes[i].log.len();
        let mut log = std::mem::take(&mut self.nodes[i].log);
        match self.setup.logs[i] {
            'n' => log.clear(),
            'w' => {}
            'p' => log.truncate(self.below(len + 1)),
            _ => {
                let lost = self.below(len + 1);
                let mut at = 0;
                log.retain(|_| {
                    at += 1;
                    at != lost
                });
            }
        }
        let node = &mut self.nodes[i];
        node.ledger = Ledger::new();
        for c in &log {
            let _ = node.ledger.apply(c.clone());
        }
        node.log = log;
        (node.up, node.opening, node.machine, node.sick, node.hung) = (false, false, None, false, false);
        node.hurt = self.setup.logs[i] == 'd';
        (node.open_doors, node.copy, node.saw) = (false, None, [None; N]);
        (node.began, node.ended, node.stops) = (None, None, false);
        node.told_ended.clear();
        node.lives += 1;
        node.leases = Table::default();
        node.under_way.clear();
        node.received.iter_mut().for_each(|r| *r = None);
        self.waiting.retain(|w| w.0 != i);
        self.holds(i)
    }

    /// A stopped node starts and advertises that it reads its log; one that reads it is done.
    fn start(&mut self, i: usize) -> Option<String> {
        if !self.nodes[i].up {
            self.nodes[i].up = true;
            if self.setup.logs[i] != 'n' {
                self.nodes[i].opening = true;
                let claim = self.claim(i);
                self.nodes[i].adverts.push(Some(claim));
                return Some(format!("start {i}"));
            }
        } else if !self.nodes[i].opening {
            return None;
        }
        self.nodes[i].opening = false;
        self.draw(i);
        let node = &self.nodes[i];
        let mut config = RoleConfig::new(node.id.clone(), "tuple/w.primary", self.setup.parts[i], Duration::from_millis(LOOK));
        config.logged = self.setup.logs[i] != 'n';
        config.limits = Limits::new(self.setup.page, 1024);
        let machine = Machine::new(config, node.hurt.then(|| "damaged-0000000000000001".into()), self.now);
        self.nodes[i].machine = Some(machine);
        let claim = self.claim(i);
        self.nodes[i].adverts.push(Some(claim));
        Some(format!("open {i}"))
    }

    // ── rest ──

    /// The outside keeps still, every node is well, and what is sent arrives: the world comes to rest, and is as it should be.
    pub fn settle(&mut self) -> Result<(), Broken> {
        self.quiet = true;
        for i in 0..self.nodes.len() {
            if self.nodes[i].stops {
                let left = self.crash(i); // the stop is over, wherever it had got to
                self.done(format!("stopped {i}: with {left:?}"), Some(Action::Crash(i as u8, left)))?;
            }
            if self.nodes[i].hung {
                self.nodes[i].hung = false;
                self.done(format!("hang {i}: false"), Some(Action::Wake(i as u8)))?;
            }
            if self.nodes[i].sick {
                self.nodes[i].sick = false;
                self.done(format!("log {i}: well"), Some(Action::Cure(i as u8)))?;
            }
        }
        for round in 0..80 {
            self.now += LOOK;
            for i in 0..self.nodes.len() {
                while let Some(what) = self.start(i) {
                    self.done(what, None)?;
                }
                for j in 0..self.nodes.len() {
                    if let Some(last) = self.nodes[j].adverts.len().checked_sub(1).filter(|_| i != j) {
                        self.nodes[i].received[j] = Some(last);
                    }
                }
                if let Some(what) = self.look(i) {
                    self.done(what, None)?;
                }
                self.drain()?;
            }
            // calls whose message was lost: a crash or a hang took it
            for (i, life, call) in std::mem::take(&mut self.waiting) {
                if self.nodes[i].lives == life {
                    self.step(i, Input::Reply { call, reply: None });
                    self.done(format!("timeout {i}: call {call}"), None)?;
                }
            }
            self.drain()?;
            // a damaged store, and none that lost nothing and holds something: it waits for the operator
            let sound = |i: usize| !self.claim(i).empty && self.claim(i).whole;
            let waits = (0..self.nodes.len()).any(|i| self.role(i) == Role::Fill && self.status(i).needs_a_whole_store) && !(0..self.nodes.len()).any(sound);
            if round > 40 && self.net.is_empty() && waits {
                *self.seen.entry("rest: waits for the operator".into()).or_default() += 1;
                return Ok(());
            }
            if round > 40 && self.net.is_empty() && self.is_still() {
                return self.at_rest();
            }
        }
        Err(self.failure("80 looks of quiet", &self.state, &self.read(), "it does not come to rest"))
    }

    fn drain(&mut self) -> Result<(), Broken> {
        for _ in 0..20_000 {
            let mut any = false;
            for i in 0..self.nodes.len() {
                let mut exact = None;
                while let Some(what) = self.finish(i, &mut exact) {
                    any = true;
                    self.done(what, exact.take())?;
                }
            }
            if !self.net.is_empty() {
                any = true;
                if let Some(what) = self.deliver() {
                    self.done(what, None)?;
                }
            }
            if !any {
                return Ok(());
            }
        }
        Err(self.failure("20,000 messages", &self.state, &self.read(), "the machines never stop talking"))
    }

    pub fn status(&self, i: usize) -> Status {
        self.nodes[i].machine.as_ref().expect("it is up").status(&self.here(i))
    }

    fn is_still(&self) -> bool {
        let serving = (0..self.nodes.len()).filter(|i| self.role(*i) == Role::Serve).count();
        serving == 1 && (0..self.nodes.len()).all(|i| self.role(i) != Role::Fill && self.role(i) != Role::Candidate)
    }

    fn at_rest(&self) -> Result<(), Broken> {
        let fail = |why: &str| Err(self.failure("rest", &self.state, &self.read(), why));
        let Some(p) = (0..self.nodes.len()).find(|i| self.role(*i) == Role::Serve) else { return fail("nobody serves") };
        if (0..self.nodes.len()).any(|i| self.holds(i) != self.holds(p)) {
            return fail("at rest: not all equal");
        }
        let status = self.status(p);
        if !status.waiting_for.is_empty() || status.giving_way_to.is_some() || status.incomplete.is_some() {
            return fail(&format!("at rest the primary says {status:?}"));
        }
        for (i, node) in self.nodes.iter().enumerate() {
            for (at, _) in node.leases.0.iter().filter(|(_, until)| **until > self.now) {
                let stands = self.nodes[p].ledger.value(at.id).is_some_and(|v| v.hop == at.hop && v.standing != Standing::Done);
                if stands && !self.nodes[p].leases.0.get(at).is_some_and(|u| *u > self.now) {
                    return fail(&format!("at rest: node {i} granted {at}, and the primary would grant it again"));
                }
            }
        }
        Ok(())
    }

    /// `events` of chance, then rest.
    pub fn run(&mut self) -> Result<(), Broken> {
        for _ in 0..self.setup.events {
            self.event()?;
        }
        self.settle()
    }
}
