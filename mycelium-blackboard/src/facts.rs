//! A board's facts in its store: posting, reading and claiming at the node that serves.
//!
//! There are no lanes. A claim takes the first fact, in the order of posting, that its predicate matches and that nobody has. Who has which, and
//! whether a fact is live at all, the [`Store`] says.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::time::Duration;

use bytes::Bytes;
use mycelium::item_ledger::driver::Companion;
use mycelium::item_ledger::role::{Doors, Warning};
use mycelium::item_ledger::{Body, Conflict, Fingerprint, ItemId, ItemRef, LARGEST_BODY, Store, StoreError, Stored, Ticket, TooLong, put_part, take_part};

use crate::{BlackboardError, BoardDepth, BoardStats, ClaimId, Claimed, Fact, Miss, Predicate};

/// What the store keeps of a fact. It is never advanced, so it stays at hop 0 for life, and its id alone names it.
#[derive(Clone, Debug)]
pub(crate) struct Content {
    attributes: Arc<BTreeMap<String, String>>,
    payload: Bytes,
    print: Fingerprint,
}

impl Content {
    pub fn new(attributes: BTreeMap<String, String>, payload: Bytes) -> Content {
        let mut parts: Vec<&[u8]> = Vec::with_capacity(attributes.len() * 2 + 1);
        parts.extend(attributes.iter().flat_map(|(k, v)| [k.as_bytes(), v.as_bytes()]));
        parts.push(&payload);
        let print = Fingerprint::of(&parts);
        Content { attributes: Arc::new(attributes), payload, print }
    }

    /// What a fact of these attributes and this payload takes.
    pub fn size_of(attributes: &BTreeMap<String, String>, payload: usize) -> usize {
        8 + payload + attributes.iter().map(|(k, v)| 8 + k.len() + v.len()).sum::<usize>()
    }

    fn fact(&self, id: ItemId) -> Fact {
        Fact { id, attributes: (*self.attributes).clone(), payload: self.payload.clone() }
    }
}

impl Body for Content {
    fn fingerprint(&self) -> Fingerprint {
        self.print
    }
    fn size(&self) -> usize {
        Self::size_of(&self.attributes, self.payload.len())
    }
}

impl Stored for Content {
    fn encode(&self, out: &mut Vec<u8>) -> Result<(), TooLong> {
        let n = u32::try_from(self.attributes.len()).map_err(|_| TooLong { bytes: self.size(), most: LARGEST_BODY })?;
        out.extend_from_slice(&n.to_le_bytes());
        for (k, v) in self.attributes.iter() {
            put_part(out, k.as_bytes())?;
            put_part(out, v.as_bytes())?;
        }
        put_part(out, &self.payload)
    }

    fn decode(mut bytes: &[u8], print: Fingerprint) -> Option<Content> {
        let n = u32::from_le_bytes(*bytes.first_chunk()?);
        bytes = &bytes[4..];
        let mut attributes = BTreeMap::new();
        for _ in 0..n {
            let k = std::str::from_utf8(take_part(&mut bytes)?).ok()?;
            let v = std::str::from_utf8(take_part(&mut bytes)?).ok()?;
            if attributes.insert(k.to_string(), v.to_string()).is_some() {
                return None; // written from a map: a name comes once
            }
        }
        let payload = Bytes::copy_from_slice(take_part(&mut bytes)?);
        bytes.is_empty().then(|| Content { attributes: Arc::new(attributes), payload, print })
    }
}

/// What this node knows of who has which fact.
#[derive(Default)]
struct Claims {
    /// The claims that run, as this node gave them out. One that came from the former primary is not here.
    running: HashMap<ItemId, u64>,
    /// Posted here, and claimed by nobody since. Of a fact that is not here, this node cannot say so: it came from the log or from another node.
    untouched: HashSet<ItemId>,
}

/// The board's counters, since this node started, and its admission bound.
pub(crate) struct Facts {
    ns: Arc<str>,
    high_watermark: Option<u64>,
    lease_ms: u64,
    /// The number that the next claim gets. It begins at random, so that a claim of another life or another node is not one of this.
    next_claim: AtomicU64,
    /// **The store's lock is taken under this one.**
    claims: parking_lot::Mutex<Claims>,
    posted: AtomicU64,
    claimed: AtomicU64,
    acked: AtomicU64,
    released: AtomicU64,
    requeued: AtomicU64,
    rejected: AtomicU64,
    dropped: AtomicU64,
}

/// A fact's place in the store.
fn at(id: ItemId) -> ItemRef {
    ItemRef { id, hop: 0 }
}

impl Facts {
    pub fn new(ns: Arc<str>, high_watermark: Option<u64>, lease: Duration) -> Facts {
        let zero = || AtomicU64::new(0);
        Facts { ns, high_watermark, lease_ms: lease.as_millis() as u64, next_claim: AtomicU64::new(mycelium::sim_seam::rng_u64_below("blackboard/claims", u64::MAX)), claims: Default::default(), posted: zero(), claimed: zero(), acked: zero(), released: zero(), requeued: zero(), rejected: zero(), dropped: zero() }
    }

    /// The bound is the board's own and not a hard one: the check and the post are two steps.
    pub fn post(&self, store: &Store<Content>, content: Content) -> Result<ItemId, Miss> {
        if let Some(high_watermark) = self.high_watermark {
            let available = store.counts().0 as u64;
            if available >= high_watermark {
                self.rejected.fetch_add(1, Relaxed);
                return Err(BlackboardError::Backpressure { available, high_watermark }.into());
            }
        }
        let placed = store.put(content).map_err(missed)?;
        let mut claims = self.claims.lock();
        // it may have been claimed already, and that is known by the lease; or even be acked
        if store.body(placed.at).is_some() {
            claims.untouched.insert(placed.at.id);
        }
        self.posted.fetch_add(1, Relaxed);
        Ok(placed.at.id)
    }

    /// A claimed fact is not among them: it is being consumed, and is back if its claim ends.
    pub fn read(&self, store: &Store<Content>, predicate: &Predicate) -> Vec<Fact> {
        store.waiting_where(|c| predicate.matches(&c.attributes)).into_iter().map(|(t, c)| c.fact(t.at.id)).collect()
    }

    pub fn claim(&self, store: &Store<Content>, predicate: &Predicate) -> Result<Option<Claimed>, Miss> {
        let mut claims = self.claims.lock();
        let Some((ticket, content)) = store.lease_first(|c| predicate.matches(&c.attributes), self.lease_ms).map_err(missed)? else { return Ok(None) };
        let fact = content.fact(ticket.at.id);
        let claim = ClaimId { fact: fact.id, number: self.next_claim.fetch_add(1, Relaxed).max(1) };
        claims.running.insert(fact.id, claim.number);
        claims.untouched.remove(&fact.id);
        self.claimed.fetch_add(1, Relaxed);
        Ok(Some(Claimed { claim, fact }))
    }

    /// Also by a claim whose time was up, and beside another that runs: the work is done, and the first ack counts.
    pub fn ack(&self, store: &Store<Content>, claim: ClaimId) -> Result<(), Miss> {
        // Nobody has claimed it: the number is made up. Another store may have given it out while both served, and its leases came here.
        if self.claims.lock().untouched.contains(&claim.fact) && !store.is_out(at(claim.fact)) {
            return Err(BlackboardError::NotFound.into());
        }
        store.finish(at(claim.fact)).map_err(missed)?;
        let mut claims = self.claims.lock();
        claims.running.remove(&claim.fact);
        claims.untouched.remove(&claim.fact);
        self.acked.fetch_add(1, Relaxed);
        Ok(())
    }

    /// Not by a claim whose time was up, where another runs: that one's claimer has the fact.
    pub fn release(&self, store: &Store<Content>, claim: ClaimId) -> Result<(), Miss> {
        let mut claims = self.claims.lock();
        if claims.running.get(&claim.fact).is_some_and(|number| *number != claim.number) {
            return Err(BlackboardError::NotFound.into());
        }
        store.give_back(at(claim.fact)).ok_or(BlackboardError::NotFound)?;
        claims.running.remove(&claim.fact);
        claims.untouched.remove(&claim.fact);
        self.released.fetch_add(1, Relaxed);
        Ok(())
    }

    /// Claims that nobody acked in time. The fact can be claimed again without this; it is for the count and the log.
    pub fn lapse(&self, store: &Store<Content>) -> Vec<ItemId> {
        let mut claims = self.claims.lock();
        let lapsed: Vec<ItemId> = store.lapsed().iter().map(|t| t.at.id).collect();
        claims.running.retain(|id, _| store.is_leased(at(*id)));
        lapsed.iter().for_each(|id| _ = claims.untouched.remove(id)); // also where another store gave it out
        self.requeued.fetch_add(lapsed.len() as u64, Relaxed);
        lapsed
    }

    pub fn depth(store: &Store<Content>) -> BoardDepth {
        let (available, inflight) = store.counts();
        BoardDepth { available: available as u64, inflight: inflight as u64 }
    }

    pub fn stats(&self) -> BoardStats {
        let n = |c: &AtomicU64| c.load(Relaxed);
        BoardStats { posted: n(&self.posted), claimed: n(&self.claimed), acked: n(&self.acked), released: n(&self.released), requeued: n(&self.requeued), rejected: n(&self.rejected) }
    }

    pub fn dropped(&self) -> u64 {
        self.dropped.load(Relaxed)
    }
}

impl Companion<Content> for Facts {
    /// Nothing waits here and nothing is queued: a claim reads the store. Where the role has moved, another may have given out what was posted here.
    fn doors(&self, _: &Store<Content>, _: &Doors) {
        self.claims.lock().untouched.clear();
    }

    fn arrived(&self, _: &Store<Content>, _: Vec<Ticket>, ended: Vec<ItemId>) {
        let mut claims = self.claims.lock();
        for id in ended {
            claims.untouched.remove(&id);
            claims.running.remove(&id);
        }
    }

    /// A fact is posted once and never changed, so this takes two boards that gave out one id: a copied virtual machine.
    fn conflicts(&self, conflicts: Vec<Conflict>) {
        self.dropped.fetch_add(conflicts.len() as u64, Relaxed);
        metrics::counter!("mycelium_blackboard_conflicts_total", "ns" => self.ns.to_string()).increment(conflicts.len() as u64);
    }

    fn warned(&self, warning: &Warning) {
        if let Warning::FillLimit { .. } | Warning::Lost { .. } = warning {
            metrics::counter!("mycelium_blackboard_may_lack_facts_total", "ns" => self.ns.to_string()).increment(1);
        }
    }
}

/// What the store's refusal is to a caller.
fn missed(e: StoreError) -> Miss {
    match e {
        StoreError::Shut { ask_instead, .. } => Miss::Moved(ask_instead),
        StoreError::Busy => Miss::Busy,
        StoreError::NotFound | StoreError::NotHere => BlackboardError::NotFound.into(),
        StoreError::TooLong(e) => BlackboardError::FactTooLarge { size: e.bytes, limit: e.most }.into(),
        other => BlackboardError::Io(std::io::Error::other(other)).into(),
    }
}
