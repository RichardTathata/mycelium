//! What waits in each stage, and who waits for it.
//!
//! **The store says what is true, this says in what order.** An item is live, leased or done in the [`Store`] alone. Here are the
//! tickets of the live ones, a lane for each stage and each key in it, the takes that wait, and the counts. A ticket whose item has
//! gone on meanwhile is passed over when it comes up.
//!
//! Kept on a mirror too, so that it can serve at once, but nobody takes there.
//!
//! **One lock, and the store's is taken under it, never the other way round.** Nothing waits or reads a file while it is held.

use bytes::Bytes;
use mycelium::item_ledger::driver::Companion;
use mycelium::item_ledger::role::{Doors, Warning};
use mycelium::item_ledger::{Body, Conflict, Fingerprint, ItemId, ItemRef, LARGEST_BODY, Lane, Offer, Placed, Store, StoreError, Stored, Ticket, TooLong, put_part, take_part};
use parking_lot::Mutex;
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::time::{Duration, Instant};
use tokio::sync::oneshot;

use crate::{Miss, TupleError};

/// An item at its hop: where it is, and what it carries.
#[derive(Clone, Debug)]
pub(crate) struct Item {
    pub stage: Arc<str>,
    pub key: Option<Arc<str>>,
    pub payload: Bytes,
    print: Fingerprint,
}

/// The lengths of the three parts, and whether there is a key.
const ITEM_OVERHEAD: usize = 13;

impl Item {
    pub fn new(stage: &str, key: Option<&str>, payload: Bytes) -> Item {
        let print = Fingerprint::of(&[stage.as_bytes(), &[u8::from(key.is_some())], key.unwrap_or_default().as_bytes(), &payload]);
        Item { stage: stage.into(), key: key.map(Arc::from), payload, print }
    }
}

impl Body for Item {
    fn fingerprint(&self) -> Fingerprint {
        self.print
    }
    fn size(&self) -> usize {
        ITEM_OVERHEAD + self.stage.len() + self.key.as_ref().map_or(0, |k| k.len()) + self.payload.len()
    }
}

impl Stored for Item {
    fn encode(&self, out: &mut Vec<u8>) -> Result<(), TooLong> {
        put_part(out, self.stage.as_bytes())?;
        out.push(u8::from(self.key.is_some()));
        put_part(out, self.key.as_deref().unwrap_or_default().as_bytes())?;
        put_part(out, &self.payload)
    }

    fn decode(mut bytes: &[u8], print: Fingerprint) -> Option<Item> {
        let stage = Arc::from(std::str::from_utf8(take_part(&mut bytes)?).ok()?);
        let (keyed, rest) = bytes.split_first()?;
        bytes = rest;
        let key = std::str::from_utf8(take_part(&mut bytes)?).ok()?;
        let key = match keyed {
            0 if key.is_empty() => None,
            1 => Some(Arc::from(key)),
            _ => return None,
        };
        let payload = Bytes::copy_from_slice(take_part(&mut bytes)?);
        bytes.is_empty().then_some(Item { stage, key, payload, print })
    }
}

/// The largest payload at `stage`, under `key`: what one message between two stores carries.
pub(crate) fn max_payload(stage: &str, key: Option<&str>) -> usize {
    LARGEST_BODY.saturating_sub(ITEM_OVERHEAD + stage.len() + key.map_or(0, str::len))
}

/// The last queue waits that are kept for the 99th percentile. Those of items handed straight to a waiting worker are not among
/// them: they would hide what queueing costs.
const QUEUE_WAIT_SAMPLES: usize = 1000;

pub(crate) type Handed = (ItemRef, Bytes);

/// One lane, and the takes parked on it, in the order they came.
#[derive(Default)]
struct Row {
    lane: Lane,
    waiters: VecDeque<(u64, oneshot::Sender<Handed>)>,
}

#[derive(Default)]
struct Stage {
    /// By correlation key; `None` is the plain lane. A row goes when nothing is left in it.
    rows: HashMap<Option<Arc<str>>, Row>,
    depth: u32,
    out: u32,
    put_total: u64,
    take_total: u64,
    hot_total: u64,
    rejected_total: u64,
    waits_us: VecDeque<u32>,
}

/// Where a live item is counted.
struct Place {
    hop: u32,
    print: Fingerprint,
    stage: Arc<str>,
    key: Option<Arc<str>>,
    since: Instant,
    /// Somebody has it.
    out: bool,
    /// Somebody has had it, or this node cannot know: it came from another store or from the log.
    had: bool,
}

#[derive(Default)]
struct Inner {
    stages: BTreeMap<Arc<str>, Stage>,
    places: HashMap<ItemId, Place>,
    open: bool,
    /// The store would not hand out, and somebody waits: its log took no change. Tried again with the next [`lapse`](Queues::lapse).
    refused: bool,
    next_wait: u64,
}

pub(crate) struct Queues {
    inner: Mutex<Inner>,
    high_watermark: u32,
    lease_ms: u64,
    ns: Arc<str>,
    conflicts: AtomicU64,
}

pub(crate) struct StageView {
    pub stage: Arc<str>,
    pub depth: u32,
    pub waiters: u32,
    pub inflight: u32,
    pub put_total: u64,
    pub take_total: u64,
    pub hot_total: u64,
    pub rejected_total: u64,
    pub queue_p99_us: u32,
}

impl Stage {
    fn p99(&self) -> u32 {
        let mut samples: Vec<u32> = self.waits_us.iter().copied().collect();
        samples.sort_unstable();
        samples.len().checked_sub(1).map_or(0, |last| samples[last * 99 / 100])
    }
}

impl Inner {
    /// Count `ticket` no longer, wherever it was.
    fn forget(&mut self, id: ItemId) {
        if let Some(place) = self.places.remove(&id)
            && let Some(stage) = self.stages.get_mut(&place.stage)
        {
            *(if place.out { &mut stage.out } else { &mut stage.depth }) -= 1;
        }
    }

    /// The item of `ticket` is live. Count it, and queue it unless it is there or somebody has it.
    fn arrive(&mut self, ticket: Ticket, item: &Item, out: bool, had: bool) {
        match self.places.get(&ticket.at.id) {
            Some(place) if (place.hop, place.print) == (ticket.at.hop, ticket.print) || place.hop > ticket.at.hop => return,
            _ => self.forget(ticket.at.id),
        }
        let stage = self.stages.entry(Arc::clone(&item.stage)).or_default();
        *(if out { &mut stage.out } else { &mut stage.depth }) += 1;
        if !out {
            stage.rows.entry(item.key.clone()).or_default().lane.arrive(ticket);
        }
        self.places.insert(ticket.at.id, Place { hop: ticket.at.hop, print: ticket.print, stage: Arc::clone(&item.stage), key: item.key.clone(), since: Instant::now(), out, had });
    }

    /// Nobody has the item of `ticket` any more: to the back of its lane, or to the front if it was never seen by anyone.
    fn back(&mut self, ticket: Ticket, front: bool) -> Option<RowName> {
        let place = self.places.get_mut(&ticket.at.id).filter(|p| p.out && (p.hop, p.print) == (ticket.at.hop, ticket.print))?;
        (place.out, place.since) = (false, Instant::now());
        let row = (Arc::clone(&place.stage), place.key.clone());
        let stage = self.stages.get_mut(&row.0)?;
        (stage.out, stage.depth) = (stage.out - 1, stage.depth + 1);
        let lane = &mut stage.rows.entry(row.1.clone()).or_default().lane;
        if front { lane.put_back(ticket) } else { lane.arrive(ticket) }
        Some(row)
    }

    fn tidy(&mut self, row: &RowName) {
        if let Some(stage) = self.stages.get_mut(&row.0)
            && stage.rows.get(&row.1).is_some_and(|r| r.waiters.is_empty() && r.lane.tickets() == 0)
        {
            stage.rows.remove(&row.1);
        }
    }
}

/// A lane's name: its stage and key.
type RowName = (Arc<str>, Option<Arc<str>>);

/// A parked take. However it ends, its place among the waiters goes, and an item that came too late for it goes back to the front.
struct Wait<'a> {
    queues: &'a Queues,
    store: &'a Store<Item>,
    row: RowName,
    token: u64,
    handed: oneshot::Receiver<Handed>,
    done: bool,
}

impl Drop for Wait<'_> {
    fn drop(&mut self) {
        if self.done {
            return;
        }
        let mut inner = self.queues.inner.lock();
        if let Some(row) = inner.stages.get_mut(&self.row.0).and_then(|s| s.rows.get_mut(&self.row.1)) {
            row.waiters.retain(|(token, _)| *token != self.token);
        }
        if let Ok((at, _)) = self.handed.try_recv()
            && let Some(ticket) = self.store.give_back(at)
            && let Some(row) = inner.back(ticket, true)
        {
            self.queues.serve(&mut inner, self.store, &row, None);
        }
        inner.tidy(&self.row);
    }
}

impl Queues {
    pub fn new(ns: Arc<str>, high_watermark: u32, lease: Duration) -> Queues {
        Queues { inner: Mutex::default(), high_watermark, lease_ms: lease.as_millis() as u64, ns, conflicts: AtomicU64::new(0) }
    }

    /// Hand what the lane has to those who wait for it. `hot`: the item that has just come.
    fn serve(&self, inner: &mut Inner, store: &Store<Item>, row: &RowName, hot: Option<ItemId>) {
        if !inner.open {
            return;
        }
        loop {
            let Some(r) = inner.stages.get_mut(&row.0).and_then(|s| s.rows.get_mut(&row.1)) else { return };
            while r.waiters.front().is_some_and(|(_, w)| w.is_closed()) {
                r.waiters.pop_front();
            }
            if r.waiters.is_empty() {
                return;
            }
            let (mut passed, mut shut) = (Vec::new(), false);
            let next = r.lane.next(|t| {
                let offer = if shut { Ok(Offer::Keep) } else { store.lease(t, self.lease_ms) };
                match offer {
                    Ok(Offer::Drop) => passed.push(*t),
                    Ok(_) => {}
                    Err(_) => shut = true, // the doors are about to say so, or the log takes no change now
                }
                offer.unwrap_or(Offer::Keep)
            });
            inner.refused |= shut;
            for t in passed {
                self.look_again(inner, store, t);
            }
            let Some(t) = next else { return };
            let body = store.body(t.at);
            let Some(stage) = inner.stages.get_mut(&row.0) else { return };
            let (Some(place), Some(body)) = (inner.places.get_mut(&t.at.id), body) else {
                inner.forget(t.at.id); // done meanwhile, at another store
                continue;
            };
            (place.out, place.had) = (true, true);
            (stage.depth, stage.out) = (stage.depth - 1, stage.out + 1);
            stage.take_total += 1;
            if hot == Some(t.at.id) {
                stage.hot_total += 1;
            } else {
                if stage.waits_us.len() == QUEUE_WAIT_SAMPLES {
                    stage.waits_us.pop_front();
                }
                stage.waits_us.push_back(u32::try_from(place.since.elapsed().as_micros()).unwrap_or(u32::MAX));
            }
            let Some((_, waiter)) = stage.rows.get_mut(&row.1).and_then(|r| r.waiters.pop_front()) else { return };
            // a take that ends now takes its item back itself: it waits for this lock
            let _ = waiter.send((t.at, body.payload));
        }
    }

    /// `ticket` was passed over in its lane. It is counted where its item is now.
    fn look_again(&self, inner: &mut Inner, store: &Store<Item>, ticket: Ticket) {
        let Some(place) = inner.places.get_mut(&ticket.at.id).filter(|p| !p.out && (p.hop, p.print) == (ticket.at.hop, ticket.print)) else { return };
        if store.offer(&ticket, false) == Offer::Drop {
            return inner.forget(ticket.at.id);
        }
        // live as it was, so somebody has it: a lease that came from the former primary
        (place.out, place.had) = (true, true);
        if let Some(stage) = inner.stages.get_mut(&place.stage) {
            (stage.depth, stage.out) = (stage.depth - 1, stage.out + 1);
        }
    }

    /// Read all from the store: as this node begins to serve or to mirror. Right at any moment, as nothing here is newer.
    fn read_all(&self, inner: &mut Inner, store: &Store<Item>) {
        inner.places.clear();
        for stage in inner.stages.values_mut() {
            (stage.depth, stage.out) = (0, 0);
            stage.rows.retain(|_, row| {
                row.lane = Lane::default();
                !row.waiters.is_empty()
            });
        }
        for (ticket, item) in store.handed_out() {
            inner.arrive(ticket, &item, true, true);
        }
        for (ticket, item) in store.waiting() {
            inner.arrive(ticket, &item, false, true);
        }
    }

    pub fn start(&self, store: &Store<Item>) {
        self.read_all(&mut self.inner.lock(), store);
    }

    /// Queue what was placed, and hand it out if somebody waits. Its store held it before.
    fn placed(&self, store: &Store<Item>, before: Option<ItemRef>, placed: &Placed, item: &Item) {
        self.count_conflicts(placed.conflict.iter().count());
        let mut inner = self.inner.lock();
        if let Some(before) = before
            && inner.places.get(&before.id).is_some_and(|p| p.hop == before.hop)
        {
            inner.forget(before.id);
        }
        inner.stages.entry(Arc::clone(&item.stage)).or_default().put_total += 1;
        if let Some(ticket) = placed.ticket
            && store.offer(&ticket, false) != Offer::Drop
        {
            inner.arrive(ticket, item, false, false);
            self.serve(&mut inner, store, &(Arc::clone(&item.stage), item.key.clone()), Some(ticket.at.id));
        }
    }

    pub fn put(&self, store: &Store<Item>, item: Item) -> Result<ItemRef, Miss> {
        {
            let mut inner = self.inner.lock();
            let stage = inner.stages.entry(Arc::clone(&item.stage)).or_default();
            if stage.depth >= self.high_watermark {
                stage.rejected_total += 1;
                return Err(TupleError::Backpressure { retry_after_ms: 500 }.into());
            }
        }
        let placed = store.put(item.clone()).map_err(missed)?;
        self.placed(store, None, &placed, &item);
        Ok(placed.at)
    }

    pub fn complete(&self, store: &Store<Item>, at: ItemRef, next: Item) -> Result<ItemRef, Miss> {
        self.was_handed_out(store, at)?;
        let placed = store.advance(at, next.clone()).inspect_err(|_| self.not_finished(store, at)).map_err(missed)?;
        self.placed(store, Some(at), &placed, &next);
        Ok(placed.at)
    }

    /// An item that nobody has had is nobody's to finish: its id is known to whoever put it, and to the worker of the stage before. Another
    /// store may have handed it out while both served: when that one gave way its leases came here.
    fn was_handed_out(&self, store: &Store<Item>, at: ItemRef) -> Result<(), Miss> {
        let inner = self.inner.lock();
        if inner.places.get(&at.id).is_some_and(|p| p.hop == at.hop && !p.had) && !store.is_out(at) { Err(TupleError::NotFound.into()) } else { Ok(()) }
    }

    pub fn ack(&self, store: &Store<Item>, at: ItemRef) -> Result<(), Miss> {
        self.was_handed_out(store, at)?;
        store.finish(at).inspect_err(|_| self.not_finished(store, at)).map_err(missed)?;
        let mut inner = self.inner.lock();
        if inner.places.get(&at.id).is_some_and(|p| p.hop == at.hop) {
            inner.forget(at.id);
        }
        Ok(())
    }

    /// A change of the item was not made. If its lease was over, a take may have passed it over meanwhile.
    fn not_finished(&self, store: &Store<Item>, at: ItemRef) {
        let mut inner = self.inner.lock();
        let Some(row) = inner.places.get(&at.id).filter(|p| !p.out).map(|p| (Arc::clone(&p.stage), p.key.clone())) else { return };
        self.serve(&mut inner, store, &row, None);
    }

    /// The oldest item of the lane, or the next that comes until `timeout`. Takes of one lane are served in the order they came.
    pub async fn take(&self, store: &Store<Item>, stage: &str, key: Option<&str>, timeout: Duration) -> Result<Handed, Miss> {
        let row: RowName = (stage.into(), key.map(Arc::from));
        let mut wait = {
            let mut inner = self.inner.lock();
            if !inner.open {
                return Err(Miss::Moved(None));
            }
            inner.next_wait += 1;
            let (token, (tell, handed)) = (inner.next_wait, oneshot::channel());
            inner.stages.entry(Arc::clone(&row.0)).or_default().rows.entry(row.1.clone()).or_default().waiters.push_back((token, tell));
            self.serve(&mut inner, store, &row, None);
            Wait { queues: self, store, row, token, handed, done: false }
        };
        let handed = tokio::select! { biased;
            handed = &mut wait.handed => handed.map_err(|_| Miss::Moved(None)), // the doors were shut
            _ = tokio::time::sleep(timeout) => Err(TupleError::Timeout.into()),
        };
        wait.done = handed.is_ok();
        if wait.done {
            let row = wait.row.clone();
            self.inner.lock().tidy(&row);
        }
        handed
    }

    /// Queue again what nobody finished in time.
    pub fn lapse(&self, store: &Store<Item>) -> Vec<ItemRef> {
        let mut inner = self.inner.lock();
        let lapsed = store.lapsed();
        for ticket in &lapsed {
            if let Some(place) = inner.places.get_mut(&ticket.at.id).filter(|p| p.hop == ticket.at.hop) {
                place.had = true; // also where another store had handed it out
            }
            if let Some(row) = inner.back(*ticket, false) {
                self.serve(&mut inner, store, &row, None);
            }
        }
        if std::mem::take(&mut inner.refused) {
            let waited: Vec<RowName> = inner.stages.iter().flat_map(|(stage, s)| s.rows.iter().filter(|(_, r)| !r.waiters.is_empty()).map(|(key, _)| (Arc::clone(stage), key.clone()))).collect();
            for row in waited {
                self.serve(&mut inner, store, &row, None);
            }
        }
        lapsed.iter().map(|t| t.at).collect()
    }

    pub fn view(&self, stage: Option<&str>) -> Vec<StageView> {
        let inner = self.inner.lock();
        let picked = inner.stages.iter().filter(|(name, _)| stage.is_none_or(|s| s == &***name));
        picked
            .map(|(name, s)| StageView {
                stage: Arc::clone(name),
                depth: s.depth,
                waiters: s.rows.values().map(|r| r.waiters.len() as u32).sum(),
                inflight: s.out,
                put_total: s.put_total,
                take_total: s.take_total,
                hot_total: s.hot_total,
                rejected_total: s.rejected_total,
                queue_p99_us: s.p99(),
            })
            .collect()
    }

    /// Results that a caller was told are accepted and that were dropped here, since another stood at the same hop.
    pub fn results_dropped(&self) -> u64 {
        self.conflicts.load(Relaxed)
    }

    fn count_conflicts(&self, n: usize) {
        if n > 0 {
            self.conflicts.fetch_add(n as u64, Relaxed);
            metrics::counter!("mycelium_tuple_conflicts_total", "ns" => self.ns.to_string()).increment(n as u64);
        }
    }
}

impl Companion<Item> for Queues {
    fn doors(&self, store: &Store<Item>, doors: &Doors) {
        let mut inner = self.inner.lock();
        self.read_all(&mut inner, store);
        inner.open = *doors == Doors::Open;
        if !inner.open {
            for stage in inner.stages.values_mut() {
                stage.rows.values_mut().for_each(|r| r.waiters.clear()); // each asks the next primary
            }
        }
    }

    fn arrived(&self, store: &Store<Item>, tickets: Vec<Ticket>, ended: Vec<ItemId>) {
        let mut inner = self.inner.lock();
        for id in ended {
            let gone = inner.places.get(&id).is_some_and(|p| store.offer(&Ticket { at: ItemRef { id, hop: p.hop }, print: p.print }, false) == Offer::Drop);
            if gone {
                inner.forget(id);
            }
        }
        for ticket in tickets {
            let Some(item) = store.body(ticket.at).filter(|i| i.print == ticket.print) else { continue };
            let row = (Arc::clone(&item.stage), item.key.clone());
            inner.arrive(ticket, &item, false, true);
            self.serve(&mut inner, store, &row, Some(ticket.at.id));
        }
    }

    fn conflicts(&self, conflicts: Vec<Conflict>) {
        self.count_conflicts(conflicts.len());
    }

    fn warned(&self, warning: &Warning) {
        if let Warning::FillLimit { .. } | Warning::Lost { .. } = warning {
            metrics::counter!("mycelium_tuple_may_lack_items_total", "ns" => self.ns.to_string()).increment(1);
        }
    }
}

/// What the store's refusal is to a caller.
fn missed(e: StoreError) -> Miss {
    match e {
        StoreError::Shut { ask_instead, .. } => Miss::Moved(ask_instead),
        StoreError::Busy => Miss::Busy,
        StoreError::NotFound | StoreError::NotHere => TupleError::NotFound.into(),
        StoreError::TooLong(e) => TupleError::ItemTooLarge { size: e.bytes, limit: e.most }.into(),
        other => TupleError::Io(std::io::Error::other(other)).into(),
    }
}
