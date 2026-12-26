//! Hand-over between two holders of one single-writer role (issue #1176) — **how a companion's store that should not
//! have been a second primary gives what it holds to the first, and joins it**.
//!
//! [`crate::election`] says who holds a ring; this module is what the loser does next. It is the shared half of
//! `mycelium-blackboard` and `mycelium-tuple-space`: item identity across two id spaces ([`Lineage`]), the role's phases
//! and the gate in front of its writes ([`Gate`]), and the exchange itself ([`round`]). The items, their storage and
//! their wire form stay in each crate.
//!
//! # Identity: a term, not a number
//!
//! A companion's item id is a number its primary issued. Two primaries issue from two id spaces, so one number can name
//! two items, and after a failover one item can be held under the same number by two stores. Neither can be told from
//! the number. So a store names each span of ids by the **term** that issued it — a random token drawn when a store
//! begins, and again each time it takes over as primary — and a mirror takes its primary's terms. Two stores hold the
//! same item exactly when id *and* term agree ([`Origin`]).
//!
//! # The exchange
//!
//! The loser *offers* the names of what it holds and of what it completed; the winner answers each live one
//! ([`Verdict`]): held here, completed here, or wanted under a given id. The loser sends the wanted ones, and offers
//! again. It is finished when a whole round answers *held* for everything. Every step can be repeated: a wanted item
//! keeps the id it was first given, so a lost answer costs a round, not a second copy. A completed item is told, never
//! inferred from its absence.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, AtomicUsize, Ordering};
use std::time::Duration;

use bytes::Bytes;

use crate::{GossipAgent, NodeId};

/// Terms a store keeps. Past it the two oldest are read as one, so an item of the oldest can be handed over as new: a
/// duplicate, never a loss.
const MAX_TERMS: usize = 64;
/// Items taken over under a new id that a store remembers by their old name, oldest forgotten first.
const MAX_LINKS: usize = 100_000;
/// Names in one offer.
const OFFER_NAMES: usize = 4_096;
/// How long an offer or an adopt waits for its answer.
const CALL_TIMEOUT: Duration = Duration::from_secs(5);

/// First byte of an answer: done.
pub const ST_OK: u8 = 0;
/// First byte of an answer: this node does not hold the role, or is giving it up. Nothing was done; ask again.
pub const ST_NOT_SERVING: u8 = 5;

/// One item's identity across stores: the term that issued its id, and the id.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Origin {
    pub term: u64,
    pub id: u64,
}

/// A span of ids one term issued: `start..end`, `end` being `u64::MAX` while the term is current.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Term {
    pub token: u64,
    pub start: u64,
    pub end: u64,
}

/// What a store calls an item: its own name for it, and the name another store knows it by, when it moved.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Name {
    pub native: Origin,
    pub alias: Option<Origin>,
}

/// The winner's answer for one offered item.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    /// Live here, under this name.
    Held(Origin),
    /// Completed here (or known to be): it must not be served again.
    Completed,
    /// Not here: send it under this name. `never_seen` says this store certainly never had it; otherwise it may have
    /// completed it longer ago than it remembers.
    Wanted { at: Origin, never_seen: bool },
}

/// Where a name leads in one store.
enum Found {
    Local(u64),
    Completed,
    Unknown,
}

/// What [`Lineage::judge`] says of an offered item.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Judged {
    Answer(Verdict),
    /// Unknown: the store issues an id for it, [`Lineage::take_over`]s it, and answers `Wanted` with that id.
    Foreign,
}

/// The terms a store's ids came from, and the items it knows by another store's name. Plain data: it lives under the
/// lock its store already has.
#[derive(Debug, Clone)]
pub struct Lineage {
    terms: Vec<Term>,
    /// Another store's name → this store's id; `None` once that store told it the item is completed.
    by_origin: HashMap<Origin, Option<u64>>,
    by_id: HashMap<u64, Origin>,
    order: VecDeque<Origin>,
}

fn fresh_token() -> u64 {
    crate::sim_seam::rng_u64_below("ring-handover/term", u64::MAX) + 1
}

impl Default for Lineage {
    fn default() -> Self {
        Self::of(vec![Term { token: fresh_token(), start: 0, end: u64::MAX }])
    }
}

impl Lineage {
    /// A lineage of known terms — a primary's, taken by its mirror, or a log's. An empty list begins a new one.
    pub fn of(mut terms: Vec<Term>) -> Self {
        terms.retain(|t| t.token != 0);
        terms.sort_by_key(|t| t.start);
        let Some(first) = terms.first_mut() else { return Self::default() };
        first.start = 0;
        Self { terms, by_origin: HashMap::new(), by_id: HashMap::new(), order: VecDeque::new() }
    }

    pub fn terms(&self) -> &[Term] {
        &self.terms
    }

    /// The token of the term now issuing ids.
    pub fn current(&self) -> u64 {
        self.terms.last().map_or(0, |t| t.token)
    }

    /// Begin a new term at `start`; the one before it issued nothing at or past `next_id`.
    pub fn begin(&mut self, start: u64, next_id: u64) {
        if let Some(last) = self.terms.last_mut() {
            last.end = last.end.min(next_id);
        }
        self.terms.push(Term { token: fresh_token(), start, end: u64::MAX });
        while self.terms.len() > MAX_TERMS {
            self.terms.remove(0);
            self.terms[0].start = 0;
        }
    }

    fn term_of(&self, id: u64) -> Term {
        let i = self.terms.partition_point(|t| t.start <= id);
        self.terms[i.saturating_sub(1)]
    }

    /// This store's own name for `id`.
    pub fn origin(&self, id: u64) -> Origin {
        Origin { term: self.term_of(id).token, id }
    }

    pub fn name(&self, id: u64) -> Name {
        Name { native: self.origin(id), alias: self.by_id.get(&id).copied() }
    }

    /// Whether `at` means here what it means where it was issued.
    pub fn knows(&self, at: Origin) -> bool {
        self.term_of(at.id).token == at.term
    }

    /// Whether every term here is one of `other`'s: this store's numbers then name the same items there.
    pub fn within(&self, other: &[Term]) -> bool {
        self.terms.iter().all(|t| other.iter().any(|o| o.token == t.token))
    }

    fn find(&self, name: &Name) -> Found {
        for at in std::iter::once(name.native).chain(name.alias) {
            if self.knows(at) {
                return Found::Local(at.id);
            }
            match self.by_origin.get(&at) {
                Some(Some(id)) => return Found::Local(*id),
                Some(None) => return Found::Completed,
                None => {}
            }
        }
        Found::Unknown
    }

    /// Remember that `at`, another store's name, is this store's `id` — or, with `None`, an item completed elsewhere.
    pub fn link(&mut self, at: Origin, id: Option<u64>) {
        if let Some(id) = id {
            if self.knows(at) {
                return;
            }
            self.by_id.insert(id, at);
        }
        if self.by_origin.insert(at, id).is_none() {
            self.order.push_back(at);
        }
        while self.order.len() > MAX_LINKS {
            if let Some(oldest) = self.order.pop_front()
                && let Some(Some(id)) = self.by_origin.remove(&oldest)
                && self.by_id.get(&id) == Some(&oldest)
            {
                self.by_id.remove(&id);
            }
        }
    }

    /// Take an unknown item under `id`, so the next offer of it — by either name — finds that id.
    pub fn take_over(&mut self, name: &Name, id: u64) -> Verdict {
        if let Some(alias) = name.alias {
            self.link(alias, Some(id));
        }
        self.link(name.native, Some(id));
        Verdict::Wanted { at: self.origin(id), never_seen: true }
    }

    /// The answer for one offered item, given what is live and what is remembered completed here, and the next id.
    pub fn judge(&self, name: &Name, next_id: u64, live: impl Fn(u64) -> bool, completed: impl Fn(u64) -> bool) -> Judged {
        let id = match self.find(name) {
            Found::Local(id) => id,
            Found::Completed => return Judged::Answer(Verdict::Completed),
            Found::Unknown => return Judged::Foreign,
        };
        let at = self.origin(id);
        Judged::Answer(if live(id) {
            Verdict::Held(at)
        } else if completed(id) {
            Verdict::Completed
        } else {
            // Past the last id this store saw of the term, or an id it gave the item and never received it under.
            let never_seen = id >= self.term_of(id).end.min(next_id) || self.by_id.contains_key(&id);
            Verdict::Wanted { at, never_seen }
        })
    }

    /// An item another store completed: the id to complete here, if this store knows it. An unknown one is remembered,
    /// so a third store's copy of it is not taken in later.
    pub fn completed_elsewhere(&mut self, name: &Name) -> Option<u64> {
        match self.find(name) {
            Found::Local(id) => Some(id),
            Found::Completed => None,
            Found::Unknown => {
                self.link(name.native, None);
                if let Some(alias) = name.alias {
                    self.link(alias, None);
                }
                None
            }
        }
    }
}

// ── Phases ───────────────────────────────────────────────────────────────────

/// What a node is doing for its ring.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum Phase {
    /// Not serving: a client, or a candidate.
    Idle = 0,
    /// The primary.
    Serving = 1,
    /// A primary giving way: it takes nothing new, finishes the claims it handed out, and hands over the rest.
    Draining = 2,
    /// A mirror.
    Mirroring = 3,
    /// Between two of these, for the length of one synchronous step.
    Changing = 4,
}

/// The phase, and the operations now running under it. An operation enters before it touches the store, so a change of
/// phase followed by [`quiesce`](Gate::quiesce) means no operation the old phase admitted is still running: nothing can
/// be accepted into a store that has already been handed over.
#[derive(Debug)]
pub struct Gate {
    phase: AtomicU8,
    active: AtomicUsize,
}

/// One admitted operation. Dropped when it is done.
#[derive(Debug)]
pub struct Pass<'a>(&'a Gate);

impl Drop for Pass<'_> {
    fn drop(&mut self) {
        self.0.active.fetch_sub(1, Ordering::SeqCst);
    }
}

impl Default for Gate {
    fn default() -> Self {
        Self { phase: AtomicU8::new(Phase::Idle as u8), active: AtomicUsize::new(0) }
    }
}

impl Gate {
    pub fn phase(&self) -> Phase {
        match self.phase.load(Ordering::SeqCst) {
            1 => Phase::Serving,
            2 => Phase::Draining,
            3 => Phase::Mirroring,
            4 => Phase::Changing,
            _ => Phase::Idle,
        }
    }

    pub fn set(&self, to: Phase) {
        self.phase.store(to as u8, Ordering::SeqCst);
    }

    /// Move from `from` to `to`, or change nothing and answer `false`.
    pub fn shift(&self, from: Phase, to: Phase) -> bool {
        self.phase.compare_exchange(from as u8, to as u8, Ordering::SeqCst, Ordering::SeqCst).is_ok()
    }

    /// Enter for an operation that takes something new, or reads: the primary's alone.
    pub fn enter(&self) -> Option<Pass<'_>> {
        self.enter_if(|p| p == Phase::Serving)
    }

    /// Enter to finish something already claimed: also honoured while giving way.
    pub fn enter_to_finish(&self) -> Option<Pass<'_>> {
        self.enter_if(|p| matches!(p, Phase::Serving | Phase::Draining))
    }

    /// Enter to apply a primary's record to a mirror.
    pub fn enter_to_mirror(&self) -> Option<Pass<'_>> {
        self.enter_if(|p| p == Phase::Mirroring)
    }

    fn enter_if(&self, allowed: impl Fn(Phase) -> bool) -> Option<Pass<'_>> {
        // Counted first, then checked, both `SeqCst`: a phase change either is seen here or sees this count.
        self.active.fetch_add(1, Ordering::SeqCst);
        let pass = Pass(self);
        allowed(self.phase()).then_some(pass)
    }

    /// Wait until no operation is running.
    pub async fn quiesce(&self) {
        while self.active.load(Ordering::SeqCst) != 0 {
            tokio::task::yield_now().await;
        }
    }
}

// ── Counters ─────────────────────────────────────────────────────────────────

/// What a node saw and did about a second primary of its namespace. Cumulative but for `rivals`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RivalStats {
    /// Other primaries of the namespace this node, a primary, resolves now.
    pub rivals: u64,
    /// Times it began to see one.
    pub detected: u64,
    /// Of those, the times both were configured `Primary`: neither gives way, and an operator must choose.
    pub pinned_conflicts: u64,
    /// Times this node gave way and became a mirror.
    pub stepped_down: u64,
    /// Hand-overs given up — the winner went away — after which this node served again.
    pub abandoned: u64,
    /// Items this node sent to a winner.
    pub handed_over: u64,
    /// Items this node took in from another.
    pub taken_over: u64,
}

/// [`RivalStats`], counted.
#[derive(Debug, Default)]
pub struct RivalCounters {
    pub rivals: std::sync::atomic::AtomicU64,
    pub detected: std::sync::atomic::AtomicU64,
    pub pinned_conflicts: std::sync::atomic::AtomicU64,
    pub stepped_down: std::sync::atomic::AtomicU64,
    pub abandoned: std::sync::atomic::AtomicU64,
    pub handed_over: std::sync::atomic::AtomicU64,
    pub taken_over: std::sync::atomic::AtomicU64,
}

impl RivalCounters {
    pub fn read(&self) -> RivalStats {
        let r = |a: &std::sync::atomic::AtomicU64| a.load(Ordering::Relaxed);
        RivalStats {
            rivals: r(&self.rivals),
            detected: r(&self.detected),
            pinned_conflicts: r(&self.pinned_conflicts),
            stepped_down: r(&self.stepped_down),
            abandoned: r(&self.abandoned),
            handed_over: r(&self.handed_over),
            taken_over: r(&self.taken_over),
        }
    }
}

// ── Who claimed what, at a client ────────────────────────────────────────────

/// Where each claim this handle made was granted, so its ack goes there and not to whoever is primary by then. Bounded,
/// oldest forgotten first; a forgotten claim's ack goes to the primary, as one made through another handle does.
#[derive(Debug, Default)]
pub struct ClaimBook {
    /// `None`: two stores granted this number to this handle at once, so it names neither claim.
    held: HashMap<u64, Option<(NodeId, u64)>>,
    order: VecDeque<u64>,
}

/// What a [`ClaimBook`] knows of an id.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClaimedAt {
    Unknown,
    /// Granted by this node, under this term.
    Node(NodeId, u64),
    Ambiguous,
}

impl ClaimBook {
    pub fn record(&mut self, id: u64, node: &NodeId, term: u64) {
        let here = Some((node.clone(), term));
        match self.held.get_mut(&id) {
            Some(prior) if *prior == here => {}
            Some(prior) => *prior = None,
            None => {
                self.held.insert(id, here);
                self.order.push_back(id);
            }
        }
        while self.order.len() > MAX_LINKS {
            if let Some(oldest) = self.order.pop_front() {
                self.held.remove(&oldest);
            }
        }
    }

    pub fn of(&self, id: u64) -> ClaimedAt {
        match self.held.get(&id) {
            None => ClaimedAt::Unknown,
            Some(None) => ClaimedAt::Ambiguous,
            Some(Some((n, t))) => ClaimedAt::Node(n.clone(), *t),
        }
    }

    /// The claim ended. The queue entry goes when the queue is compacted, so finishing a claim is constant-time.
    pub fn finished(&mut self, id: u64) {
        self.held.remove(&id);
        if self.order.len() > 1_024 && self.order.len() > self.held.len() * 2 {
            let held = &self.held;
            let mut seen = HashSet::new();
            self.order.retain(|id| held.contains_key(id) && seen.insert(*id));
        }
    }
}

// ── Wire ─────────────────────────────────────────────────────────────────────

fn put_origin(buf: &mut Vec<u8>, at: Origin) {
    buf.extend_from_slice(&at.term.to_le_bytes());
    buf.extend_from_slice(&at.id.to_le_bytes());
}

/// Reads little-endian fields off the front of a slice.
struct Cursor<'a>(&'a [u8]);
impl Cursor<'_> {
    fn u64(&mut self) -> Option<u64> {
        let (head, rest) = self.0.split_first_chunk::<8>()?;
        self.0 = rest;
        Some(u64::from_le_bytes(*head))
    }
    fn u32(&mut self) -> Option<u32> {
        let (head, rest) = self.0.split_first_chunk::<4>()?;
        self.0 = rest;
        Some(u32::from_le_bytes(*head))
    }
    fn u8(&mut self) -> Option<u8> {
        let (head, rest) = self.0.split_first()?;
        self.0 = rest;
        Some(*head)
    }
    fn origin(&mut self) -> Option<Origin> {
        Some(Origin { term: self.u64()?, id: self.u64()? })
    }
    /// `n` entries of at least `min` bytes: refused before anything is allocated for a count the bytes cannot hold.
    fn many<T>(&mut self, min: usize, mut one: impl FnMut(&mut Self) -> Option<T>) -> Option<Vec<T>> {
        let n = self.u32()? as usize;
        if n.checked_mul(min)? > self.0.len() {
            return None;
        }
        (0..n).map(|_| one(self)).collect()
    }
}

/// `[u32 n] n × ([u64 token][u64 start][u64 end])` — on the wire and in a companion's log.
pub fn put_terms(buf: &mut Vec<u8>, terms: &[Term]) {
    buf.extend_from_slice(&(terms.len() as u32).to_le_bytes());
    for t in terms {
        for v in [t.token, t.start, t.end] {
            buf.extend_from_slice(&v.to_le_bytes());
        }
    }
}

fn get_terms_at(c: &mut Cursor<'_>) -> Option<Vec<Term>> {
    c.many(24, |c| Some(Term { token: c.u64()?, start: c.u64()?, end: c.u64()? }))
}

/// Read what [`put_terms`] wrote; `None` unless it is the whole slice.
pub fn get_terms(p: &[u8]) -> Option<Vec<Term>> {
    let mut c = Cursor(p);
    get_terms_at(&mut c).filter(|_| c.0.is_empty())
}

fn put_names<'a>(buf: &mut Vec<u8>, names: impl ExactSizeIterator<Item = &'a Name>) {
    buf.extend_from_slice(&(names.len() as u32).to_le_bytes());
    for n in names {
        put_origin(buf, n.native);
        put_origin(buf, n.alias.unwrap_or(Origin { term: 0, id: 0 }));
    }
}

/// A decoded offer: what the sender completed, and what it holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Offer {
    pub completed: Vec<Name>,
    pub live: Vec<Name>,
}

impl Offer {
    fn encode(completed: &[Name], live: &[Name]) -> Bytes {
        let mut buf = Vec::with_capacity(8 + 32 * (completed.len() + live.len()));
        put_names(&mut buf, completed.iter());
        put_names(&mut buf, live.iter());
        Bytes::from(buf)
    }

    pub fn decode(p: &[u8]) -> Option<Offer> {
        let mut c = Cursor(p);
        let name = |c: &mut Cursor<'_>| {
            let native = c.origin()?;
            let alias = c.origin()?;
            Some(Name { native, alias: (alias.term != 0).then_some(alias) })
        };
        let completed = c.many(32, name)?;
        let live = c.many(32, name)?;
        c.0.is_empty().then_some(Offer { completed, live })
    }
}

/// The answer to an offer: `[ST_OK][terms][u32 n] n × ([u8 kind][u64 term][u64 id])`.
pub fn encode_answer(terms: &[Term], verdicts: &[Verdict]) -> Vec<u8> {
    let mut buf = vec![ST_OK];
    put_terms(&mut buf, terms);
    buf.extend_from_slice(&(verdicts.len() as u32).to_le_bytes());
    for v in verdicts {
        let (kind, at) = match *v {
            Verdict::Held(at) => (0, at),
            Verdict::Completed => (1, Origin { term: 0, id: 0 }),
            Verdict::Wanted { at, never_seen: true } => (2, at),
            Verdict::Wanted { at, never_seen: false } => (3, at),
        };
        buf.push(kind);
        put_origin(&mut buf, at);
    }
    buf
}

fn decode_answer(p: &[u8]) -> Option<(Vec<Term>, Vec<Verdict>)> {
    let mut c = Cursor(p.strip_prefix(&[ST_OK])?);
    let terms = get_terms_at(&mut c)?;
    let verdicts = c.many(17, |c| {
        let kind = c.u8()?;
        let at = c.origin()?;
        match kind {
            0 => Some(Verdict::Held(at)),
            1 => Some(Verdict::Completed),
            2 => Some(Verdict::Wanted { at, never_seen: true }),
            3 => Some(Verdict::Wanted { at, never_seen: false }),
            _ => None,
        }
    })?;
    Some((terms, verdicts))
}

// ── The loser's side ─────────────────────────────────────────────────────────

/// A store that can hand over what it holds.
pub trait HandOver: Send + Sync {
    /// Every item held, in the order it should be served, and whether it can move now (`false`: a consumer has it).
    fn held(&self) -> Vec<(u64, bool)>;
    /// The ids remembered completed.
    fn completed(&self) -> Vec<u64>;
    fn name(&self, id: u64) -> Name;
    /// The winner knows `id` as `at`.
    fn known_as(&self, id: u64, at: Origin);
    /// The items, in batches small enough to send; an item no longer here is left out.
    fn batches(&self, items: &[(u64, Origin)]) -> Vec<Bytes>;
}

/// What a round may do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reach {
    /// A mirror joining a primary it shares its history with: say nothing of completions, and send only what the
    /// primary certainly never had. What it may have completed and forgotten stays here, as it always did.
    Join,
    /// A store that will be emptied: everything goes.
    All,
}

/// What one round found.
#[derive(Debug, Default)]
pub struct Round {
    /// The winner's terms.
    pub terms: Vec<Term>,
    /// Items the winner holds.
    pub settled: HashSet<u64>,
    /// Items the winner says are completed: complete them here.
    pub completed: Vec<u64>,
    /// Items sent, and accepted, in this round.
    pub sent: usize,
    /// Every item is with the winner, and it has been told every completion.
    pub done: bool,
}

/// The kinds a companion serves the exchange on.
#[derive(Debug, Clone)]
pub struct Kinds {
    pub offer: Arc<str>,
    pub adopt: Arc<str>,
}

/// Why a round stopped. What it had done stands; the next round continues from it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RoundError {
    /// No answer, or one that does not decode.
    NoAnswer,
    /// It is not (or no longer) the primary.
    NotServing,
    /// It could not store an item it was sent.
    Refused,
}

async fn call(agent: &GossipAgent, to: &NodeId, kind: &Arc<str>, body: Bytes) -> Result<Bytes, RoundError> {
    let resp = agent.service().rpc_call(to.clone(), Arc::clone(kind), body, CALL_TIMEOUT).await.map_err(|_| RoundError::NoAnswer)?;
    match resp.first() {
        Some(&ST_OK) => Ok(resp),
        Some(&ST_NOT_SERVING) => Err(RoundError::NotServing),
        _ => Err(RoundError::Refused),
    }
}

/// Ask `to` whether it is the ring's primary; its terms if so.
pub async fn hello(agent: &GossipAgent, kinds: &Kinds, to: &NodeId) -> Result<Vec<Term>, RoundError> {
    let resp = call(agent, to, &kinds.offer, Offer::encode(&[], &[])).await?;
    decode_answer(&resp).map(|(terms, _)| terms).ok_or(RoundError::NoAnswer)
}

/// One round of the exchange with `to`: offer everything, send what is wanted. `told` holds the completions already
/// delivered to this winner, and gains the ones delivered now.
pub async fn round<S: HandOver + ?Sized>(
    agent: &GossipAgent,
    kinds: &Kinds,
    to: &NodeId,
    store: &S,
    told: &mut HashSet<u64>,
    reach: Reach,
) -> Result<Round, RoundError> {
    let mut out = Round { terms: hello(agent, kinds, to).await?, ..Round::default() };
    // Live first, then completed: an item completed between the two is offered live and told completed, in that order.
    let held = store.held();
    let news: Vec<u64> = match reach {
        Reach::All => store.completed().into_iter().filter(|id| !told.contains(id)).collect(),
        Reach::Join => Vec::new(),
    };
    for ids in news.chunks(OFFER_NAMES) {
        let names: Vec<Name> = ids.iter().map(|id| store.name(*id)).collect();
        call(agent, to, &kinds.offer, Offer::encode(&names, &[])).await?;
        told.extend(ids);
    }
    let mut wanted: Vec<(u64, Origin)> = Vec::new();
    let mut waiting = false;
    for items in held.chunks(OFFER_NAMES) {
        let names: Vec<Name> = items.iter().map(|(id, _)| store.name(*id)).collect();
        let resp = call(agent, to, &kinds.offer, Offer::encode(&[], &names)).await?;
        let (_, verdicts) = decode_answer(&resp).filter(|(_, v)| v.len() == items.len()).ok_or(RoundError::NoAnswer)?;
        for ((id, movable), verdict) in items.iter().zip(verdicts) {
            waiting |= !movable;
            match verdict {
                Verdict::Held(at) => {
                    store.known_as(*id, at);
                    out.settled.insert(*id);
                }
                Verdict::Completed => out.completed.push(*id),
                Verdict::Wanted { at, never_seen } => {
                    store.known_as(*id, at);
                    if *movable && (never_seen || reach == Reach::All) {
                        wanted.push((*id, at));
                    }
                }
            }
        }
    }
    let asked = wanted.len();
    for batch in store.batches(&wanted) {
        let resp = call(agent, to, &kinds.adopt, batch).await?;
        let took = resp.get(1..5).and_then(|b| b.try_into().ok()).map(u32::from_le_bytes).ok_or(RoundError::NoAnswer)?;
        out.sent += took as usize;
    }
    out.done = match reach {
        // An item sent in this round is confirmed by the next one's verdict.
        Reach::All => news.is_empty() && !waiting && out.settled.len() + out.completed.len() == held.len(),
        Reach::Join => asked == 0,
    };
    Ok(out)
}

/// The answer to an adopt: how many of the batch's items the store now holds, or knows completed.
pub fn encode_adopted(n: usize) -> Vec<u8> {
    let mut buf = vec![ST_OK];
    buf.extend_from_slice(&(n as u32).to_le_bytes());
    buf
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(term: u64, id: u64) -> Origin {
        Origin { term, id }
    }
    fn plain(term: u64, id: u64) -> Name {
        Name { native: at(term, id), alias: None }
    }
    fn lineage(terms: &[(u64, u64, u64)]) -> Lineage {
        Lineage::of(terms.iter().map(|&(token, start, end)| Term { token, start, end }).collect())
    }
    const NONE: fn(u64) -> bool = |_| false;

    /// One number, two terms: two items. The same number in the same term: one.
    #[test]
    fn a_number_is_the_same_item_only_in_the_same_term() {
        let w = lineage(&[(7, 0, u64::MAX)]);
        assert_eq!(w.judge(&plain(8, 5), 10, |_| true, NONE), Judged::Foreign, "live here under another term");
        assert_eq!(w.judge(&plain(8, 5), 10, NONE, |_| true), Judged::Foreign, "completed here under another term");
        assert_eq!(w.judge(&plain(7, 5), 10, |_| true, NONE), Judged::Answer(Verdict::Held(at(7, 5))));
        assert_eq!(w.judge(&plain(7, 5), 10, NONE, |_| true), Judged::Answer(Verdict::Completed));
    }

    /// A shared term's id this store neither holds nor remembers: certain only past the last one it saw.
    #[test]
    fn never_seen_is_certain_only_past_the_terms_end() {
        let w = lineage(&[(7, 0, 100), (9, 1_000, u64::MAX)]);
        let never = |n: Name| match w.judge(&n, 1_005, NONE, NONE) {
            Judged::Answer(Verdict::Wanted { never_seen, .. }) => never_seen,
            other => panic!("{other:?}"),
        };
        assert!(!never(plain(7, 99)));
        assert!(never(plain(7, 100)), "issued by term 7 after this store left it");
        assert!(!never(plain(9, 1_004)));
        assert!(never(plain(9, 1_005)));
    }

    /// An item taken over keeps the id it was first given, by either of its names, until it is completed.
    #[test]
    fn a_taken_over_item_keeps_its_id() {
        let mut w = lineage(&[(7, 0, u64::MAX)]);
        let name = Name { native: at(8, 5), alias: Some(at(6, 2)) };
        assert_eq!(w.take_over(&name, 40), Verdict::Wanted { at: at(7, 40), never_seen: true });
        for n in [plain(8, 5), plain(6, 2)] {
            assert_eq!(w.judge(&n, 41, NONE, NONE), Judged::Answer(Verdict::Wanted { at: at(7, 40), never_seen: true }));
            assert_eq!(w.judge(&n, 41, |id| id == 40, NONE), Judged::Answer(Verdict::Held(at(7, 40))));
        }
        assert_eq!(w.completed_elsewhere(&plain(8, 5)), Some(40));
        assert_eq!(w.completed_elsewhere(&plain(8, 6)), None);
        assert_eq!(w.judge(&plain(8, 6), 41, NONE, NONE), Judged::Answer(Verdict::Completed), "told, though never held here");
    }

    #[test]
    fn terms_and_links_are_bounded_and_every_id_has_a_term() {
        let mut l = Lineage::default();
        for i in 1..=(MAX_TERMS as u64 * 3) {
            l.begin(i * 100, i * 100 - 50);
        }
        assert_eq!(l.terms().len(), MAX_TERMS);
        assert_eq!(l.origin(0).term, l.terms()[0].token);
        for i in 0..(MAX_LINKS as u64 + 10) {
            l.link(at(1, i), Some(i));
        }
        assert_eq!((l.by_origin.len(), l.by_id.len(), l.order.len()), (MAX_LINKS, MAX_LINKS, MAX_LINKS));
    }

    #[test]
    fn the_exchange_round_trips_and_refuses_what_is_short() {
        let names = [plain(1, 2), Name { native: at(3, 4), alias: Some(at(5, 6)) }];
        let offer = Offer::encode(&names[..1], &names);
        assert_eq!(Offer::decode(&offer), Some(Offer { completed: names[..1].to_vec(), live: names.to_vec() }));
        assert_eq!(Offer::decode(&offer[..offer.len() - 1]), None);
        assert_eq!(Offer::decode(&u32::MAX.to_le_bytes()), None, "a count its bytes cannot hold");
        let terms = [Term { token: 9, start: 0, end: 7 }];
        let verdicts = [
            Verdict::Held(at(1, 2)),
            Verdict::Completed,
            Verdict::Wanted { at: at(3, 4), never_seen: true },
            Verdict::Wanted { at: at(3, 4), never_seen: false },
        ];
        let answer = encode_answer(&terms, &verdicts);
        assert_eq!(decode_answer(&answer), Some((terms.to_vec(), verdicts.to_vec())));
        assert_eq!(decode_answer(&answer[..answer.len() - 1]), None);
    }

    /// The gate: nothing new once the phase changed, what was claimed can still finish, and a change waits for both.
    #[tokio::test]
    async fn the_gate_admits_by_phase_and_drains() {
        let g = Gate::default();
        assert!(g.enter().is_none());
        g.set(Phase::Serving);
        let pass = g.enter().unwrap();
        assert!(g.shift(Phase::Serving, Phase::Draining));
        assert!(g.enter().is_none());
        assert!(g.enter_to_finish().is_some());
        assert!(tokio::time::timeout(Duration::from_millis(20), g.quiesce()).await.is_err(), "an operation is still running");
        drop(pass);
        g.quiesce().await;
        assert!(!g.shift(Phase::Serving, Phase::Changing));
    }

    /// Two stores granted one handle the same number: it names neither claim, so neither is completed by mistake.
    #[test]
    fn a_number_claimed_from_two_stores_is_ambiguous() {
        let (a, b) = (NodeId::new("127.0.0.1", 1).unwrap(), NodeId::new("127.0.0.1", 2).unwrap());
        let mut book = ClaimBook::default();
        book.record(5, &a, 1);
        book.record(5, &a, 1);
        assert_eq!(book.of(5), ClaimedAt::Node(a.clone(), 1));
        book.record(5, &b, 2);
        assert_eq!(book.of(5), ClaimedAt::Ambiguous);
        book.finished(5);
        assert_eq!(book.of(5), ClaimedAt::Unknown);
        for id in 0..5_000 {
            book.record(id, &a, 1);
            book.finished(id);
        }
        assert!(book.order.len() <= 1_025, "{} queue entries for no claims", book.order.len());
    }
}
