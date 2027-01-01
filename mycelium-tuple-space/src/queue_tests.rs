//! The queues over a store of this process alone. That a store survives a crash, and that two become one, is the ledger's to show
//! (`src/item_ledger/`); here it is who gets which item, in what order, and that the counts are right.

use crate::queues::{Handed, Item, Queues, StageView, max_payload};
use crate::{Miss, TupleError};
use bytes::Bytes;
use mycelium::item_ledger::driver::Companion;
use mycelium::item_ledger::role::{Doors, Stand};
use mycelium::item_ledger::{Body, Change, ItemRef, Run, Store, Stored};
use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::Duration;

const SOON: Duration = Duration::from_millis(50);
const LONG: Duration = Duration::from_secs(20);

struct Space {
    queues: Queues,
    store: Store<Item>,
}

fn space_with(watermark: u32, lease: Duration) -> Arc<Space> {
    let store = Store::open("n:1", None).unwrap().0;
    let queues = Queues::new("q".into(), watermark, lease);
    queues.doors(&store, &Doors::Open);
    Arc::new(Space { queues, store })
}

fn space() -> Arc<Space> {
    space_with(500, LONG)
}

impl Space {
    fn put(&self, stage: &str, key: Option<&str>, what: &str) -> ItemRef {
        self.queues.put(&self.store, Item::new(stage, key, Bytes::from(what.to_string()))).ok().unwrap()
    }
    async fn take(&self, stage: &str, key: Option<&str>, timeout: Duration) -> Result<Handed, Miss> {
        self.queues.take(&self.store, stage, key, timeout).await
    }
    async fn got(&self, stage: &str, key: Option<&str>) -> ItemRef {
        self.take(stage, key, SOON).await.expect("an item").0
    }
    fn ack(&self, at: ItemRef) {
        self.queues.ack(&self.store, at).ok().unwrap();
    }
    fn on(&self, stage: &str, next: &str, at: ItemRef, key: Option<&str>) -> Result<ItemRef, Miss> {
        self.queues.complete(&self.store, at, Item::new(next, key, Bytes::from(format!("from {stage}"))))
    }
    fn stage(&self, name: &str) -> StageView {
        self.queues.view(Some(name)).pop().expect("the stage is known")
    }
    fn counts(&self, name: &str) -> (u32, u32, u32) {
        let s = self.stage(name);
        (s.depth, s.waiters, s.inflight)
    }
    async fn parked(&self, stage: &str, n: u32) {
        for _ in 0..500 {
            if self.queues.view(Some(stage)).first().is_some_and(|s| s.waiters == n) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
        panic!("{n} do not wait at {stage}");
    }
}

fn park(space: &Arc<Space>, stage: &'static str, key: Option<&'static str>, timeout: Duration) -> tokio::task::JoinHandle<Result<Handed, Miss>> {
    let space = Arc::clone(space);
    tokio::spawn(async move { space.take(stage, key, timeout).await })
}

#[tokio::test]
async fn a_lane_serves_in_the_order_of_arrival() {
    let s = space();
    let put: Vec<_> = (0..5).map(|i| s.put("s", None, &i.to_string())).collect();
    let mut got = Vec::new();
    for _ in 0..5 {
        got.push(s.got("s", None).await);
    }
    assert_eq!(got, put);
    assert!(matches!(s.take("s", None, SOON).await, Err(Miss::Error(TupleError::Timeout))));
}

/// Items under one key are claimed in order, each once; the plain lane and every other key are apart.
#[tokio::test]
async fn keys_and_the_plain_lane_do_not_mix() {
    let s = space();
    let (a, plain, b, other) = (s.put("s", Some("k"), "a"), s.put("s", None, "p"), s.put("s", Some("k"), "b"), s.put("s", Some("j"), "o"));
    let empty = s.put("s", Some(""), "the empty key is a key");
    assert_eq!((s.got("s", Some("k")).await, s.got("s", Some("k")).await), (a, b));
    assert!(s.take("s", Some("k"), SOON).await.is_err());
    assert_eq!((s.got("s", None).await, s.got("s", Some("j")).await, s.got("s", Some("")).await), (plain, other, empty));
    assert_eq!(s.counts("s"), (0, 0, 5));
}

/// Parked workers are served in the order they came, and an item goes past one that gave up.
#[tokio::test]
async fn parked_workers_are_served_in_order() {
    let s = space();
    for key in [None, Some("k")] {
        let first = park(&s, "s", key, LONG);
        s.parked("s", 1).await;
        let gone = park(&s, "s", key, LONG);
        s.parked("s", 2).await;
        let second = park(&s, "s", key, LONG);
        s.parked("s", 3).await;
        gone.abort();
        assert!(gone.await.is_err());
        s.parked("s", 2).await;
        let (a, b) = (s.put("s", key, "a"), s.put("s", key, "b"));
        assert_eq!(first.await.unwrap().ok().unwrap().0, a);
        assert_eq!(second.await.unwrap().ok().unwrap().0, b);
        s.ack(a);
        s.ack(b);
        assert_eq!(s.counts("s"), (0, 0, 0));
    }
    assert_eq!(s.stage("s").hot_total, 4, "each went straight to a worker");
}

/// An item that reaches a take in the moment it is given up goes back to the front, and not away until its lease ends.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_take_that_is_given_up_keeps_no_item() {
    let s = space();
    for _ in 0..400 {
        let taker = park(&s, "s", None, Duration::from_micros(300));
        let killer = park(&s, "s", None, LONG);
        let at = s.put("s", None, "x");
        killer.abort();
        let taken = taker.await.unwrap();
        let killed = killer.await;
        let at_last = match (taken, killed) {
            (Ok((got, _)), _) | (_, Ok(Ok((got, _)))) => got,
            _ => s.got("s", None).await,
        };
        assert_eq!(at_last, at);
        s.ack(at);
        assert_eq!(s.counts("s"), (0, 0, 0));
    }
}

/// The item was on its way to a take that is given up at that moment: it is free again at once, before those that came after it.
#[tokio::test]
async fn an_item_on_its_way_to_a_take_that_is_given_up_goes_back_to_the_front() {
    let s = space();
    let mut take = Box::pin(s.queues.take(&s.store, "s", None, LONG));
    assert!(std::future::poll_fn(|cx| std::task::Poll::Ready(take.as_mut().poll(cx).is_pending())).await);
    let (first, second) = (s.put("s", None, "1"), s.put("s", None, "2"));
    assert_eq!(s.counts("s"), (1, 0, 1));
    drop(take);
    assert_eq!(s.counts("s"), (2, 0, 0));
    assert_eq!([s.got("s", None).await, s.got("s", None).await], [first, second]);
}

/// Workers and producers at once: each item goes to one worker.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn each_item_goes_to_one_worker() {
    let s = space_with(10_000, LONG);
    let takers: Vec<_> = (0..200).map(|_| park(&s, "s", None, LONG)).collect();
    let putters: Vec<_> = (0..4)
        .map(|p| {
            let s = Arc::clone(&s);
            tokio::spawn(async move { (0..50).map(|i| s.put("s", None, &format!("{p}-{i}"))).collect::<Vec<_>>() })
        })
        .collect();
    let (mut put, mut got) = (BTreeSet::new(), BTreeSet::new());
    for p in putters {
        put.extend(p.await.unwrap());
    }
    for t in takers {
        let (at, _) = t.await.unwrap().ok().unwrap();
        assert!(got.insert(at), "{at} went to two");
    }
    assert_eq!(got, put);
}

/// The item keeps its id and goes up a hop; the hop before is over.
#[tokio::test]
async fn a_completed_item_goes_on_under_its_id() {
    let s = space();
    let at = s.put("a", None, "x");
    assert_eq!(s.got("a", None).await, at);
    let next = s.on("a", "b", at, Some("k")).ok().unwrap();
    assert_eq!((next.id, next.hop), (at.id, 1));
    assert_eq!((s.counts("a"), s.counts("b")), ((0, 0, 0), (1, 0, 0)));
    for again in [s.on("a", "b", at, None).err(), s.queues.ack(&s.store, at).err()] {
        assert!(matches!(again, Some(Miss::Error(TupleError::NotFound))));
    }
    let (got, payload) = s.take("b", Some("k"), SOON).await.ok().unwrap();
    assert_eq!((got, &payload[..]), (next, &b"from a"[..]));
    s.ack(next);
    assert_eq!(s.counts("b"), (0, 0, 0));
}

/// What is not finished in time is offered again, at the back. The first worker may still finish it, once.
#[tokio::test]
async fn a_lease_that_ends_queues_the_item_again() {
    let s = space_with(500, Duration::from_millis(30));
    let (a, b) = (s.put("s", Some("k"), "a"), s.put("s", Some("k"), "b"));
    assert_eq!(s.got("s", Some("k")).await, a);
    tokio::time::sleep(SOON).await;
    assert_eq!(s.queues.lapse(&s.store), [a]);
    assert_eq!(s.counts("s"), (2, 0, 0));
    assert!(s.queues.lapse(&s.store).is_empty());
    s.ack(a); // late, and nobody else has it
    assert_eq!(s.counts("s"), (1, 0, 0));
    assert_eq!(s.got("s", Some("k")).await, b, "the finished one is passed over");

    // and a worker that waits gets it
    let waits = park(&s, "s", Some("k"), LONG);
    s.parked("s", 1).await;
    tokio::time::sleep(SOON).await;
    assert_eq!(s.queues.lapse(&s.store), [b]);
    assert_eq!(waits.await.unwrap().ok().unwrap().0, b);

    // two had it: the first to finish counts, and the other is told so
    s.ack(b);
    for second in [s.queues.ack(&s.store, b).err(), s.on("s", "t", b, None).err()] {
        assert!(matches!(second, Some(Miss::Error(TupleError::NotFound))));
    }
}

/// Whoever put an item, or completed it into a stage, knows its id, and cannot finish it before a worker has had it. Of an item from another store
/// or from the log nobody here can know, and a worker that had it there may finish it.
#[tokio::test]
async fn an_item_that_nobody_had_cannot_be_finished() {
    let s = space();
    let at = s.put("s", None, "x");
    let refused = |r: Option<Miss>| matches!(r, Some(Miss::Error(TupleError::NotFound)));
    assert!(refused(s.queues.ack(&s.store, at).err()) && refused(s.on("s", "t", at, None).err()));
    assert_eq!(s.got("s", None).await, at, "and it is still there");
    let next = s.on("s", "t", at, None).ok().unwrap();
    assert!(refused(s.queues.ack(&s.store, next).err()));
    s.queues.doors(&s.store, &Doors::Open); // as after a change of the primary
    s.ack(next);
    assert_eq!(s.counts("t"), (0, 0, 0));
    // put here and handed out by another store that served too: its lease came here, and may have run out
    for lapsed in [false, true] {
        let at = s.put("u", None, "y");
        let ticket = s.store.waiting().into_iter().map(|w| w.0).find(|t| t.at == at).unwrap();
        s.store.lease(&ticket, if lapsed { 10 } else { 60_000 }).unwrap();
        if lapsed {
            tokio::time::sleep(Duration::from_millis(30)).await;
            assert_eq!(s.queues.lapse(&s.store), [at]);
        }
        s.ack(at);
    }
}

#[tokio::test]
async fn a_full_stage_refuses_a_put_and_not_an_advance() {
    let s = space_with(2, LONG);
    let (a, _) = (s.put("s", None, "a"), s.put("s", Some("k"), "b"));
    let over = s.queues.put(&s.store, Item::new("s", None, Bytes::new()));
    assert!(matches!(over, Err(Miss::Error(TupleError::Backpressure { .. }))));
    assert_eq!(s.got("s", None).await, a);
    s.put("s", None, "there is room");
    s.on("s", "s", a, None).ok().unwrap();
    let v = s.stage("s");
    assert_eq!((v.depth, v.put_total, v.take_total, v.rejected_total), (3, 4, 1, 1));
}

/// At rest the counts are exact, whatever happened.
#[tokio::test]
async fn the_counts_add_up() {
    let s = space_with(500, Duration::from_millis(40));
    for _ in 0..3 {
        assert!(s.take("s", None, Duration::from_millis(5)).await.is_err());
    }
    for i in 0..8 {
        s.put("s", None, &i.to_string());
    }
    let mut taken = Vec::new();
    for _ in 0..4 {
        taken.push(s.got("s", None).await);
    }
    s.ack(taken[0]);
    s.on("s", "t", taken[1], None).ok().unwrap();
    tokio::time::sleep(SOON).await;
    assert_eq!(s.queues.lapse(&s.store).len(), 2);
    for (stage, n) in [("s", 6), ("t", 1)] {
        for _ in 0..n {
            let at = s.got(stage, None).await;
            s.ack(at);
        }
        assert_eq!(s.counts(stage), (0, 0, 0));
    }
    let (v, t) = (s.stage("s"), s.stage("t"));
    assert_eq!((v.put_total, v.take_total, v.hot_total), (8, 10, 0), "two went out twice");
    assert_eq!((t.put_total, t.take_total), (1, 1));
}

/// A node that stops serving sends its waiting workers on. One that begins has every item in the order of the first put.
#[tokio::test]
async fn the_doors_wake_the_workers_and_order_the_lanes() {
    let s = space();
    let (a, b, c) = (s.put("s", None, "a"), s.put("s", None, "b"), s.put("s", None, "c"));
    assert_eq!(s.got("s", None).await, a);
    s.store.give_back(a).unwrap();
    let waits = park(&s, "t", None, LONG);
    s.parked("t", 1).await;
    s.queues.doors(&s.store, &Doors::Shut { why: Stand::Mirror, ask_instead: None });
    assert!(matches!(waits.await.unwrap(), Err(Miss::Moved(None))));
    assert!(matches!(s.take("s", None, LONG).await, Err(Miss::Moved(None))));
    assert_eq!(s.counts("s"), (3, 0, 0));
    s.queues.doors(&s.store, &Doors::Open);
    assert_eq!([s.got("s", None).await, s.got("s", None).await, s.got("s", None).await], [a, b, c]);
}

/// What comes from another store is queued, counted once however often it comes, and no longer once it is done there.
#[tokio::test]
async fn what_comes_from_another_store_is_counted_once() {
    let (s, other) = (space(), space());
    let (a, b) = (other.put("s", None, "a"), other.put("s", None, "b"));
    let live = |at| Change::Live { at, body: other.store.body(at).unwrap() };
    let changes = vec![live(a), live(b)];
    for _ in 0..2 {
        let taken = s.store.carry(changes.clone()).unwrap();
        s.queues.arrived(&s.store, taken.tickets, taken.ended);
        assert_eq!(s.counts("s"), (2, 0, 0));
    }
    let taken = s.store.carry(vec![Change::Done(Run::one(a))]).unwrap();
    assert_eq!(taken.ended, [a.id]);
    s.queues.arrived(&s.store, taken.tickets, taken.ended);
    assert_eq!(s.counts("s"), (1, 0, 0));
    // the other went on over there: here it moves from one stage to the next
    assert_eq!([other.got("s", None).await, other.got("s", None).await], [a, b]);
    let gone_on = other.on("s", "t", b, None).ok().unwrap();
    let taken = s.store.carry(vec![live(gone_on)]).unwrap();
    s.queues.arrived(&s.store, taken.tickets, taken.ended);
    assert_eq!((s.counts("s"), s.counts("t")), ((0, 0, 0), (1, 0, 0)));
    assert!(s.take("s", None, SOON).await.is_err());
    assert_eq!(s.got("t", None).await, gone_on);
}

/// Two accepted results of one item: one is dropped, and counted.
#[tokio::test]
async fn a_dropped_result_is_counted() {
    let (s, other) = (space(), space());
    let at = s.put("s", None, "x");
    other.store.carry(vec![Change::Live { at, body: s.store.body(at).unwrap() }]).unwrap();
    assert_eq!(s.got("s", None).await, at);
    let here = s.on("one", "t", at, None).ok().unwrap();
    let there = other.on("two", "t", at, None).ok().unwrap();
    assert_eq!(here, there, "one item at one hop, with two contents");
    let taken = s.store.carry(vec![Change::Live { at: there, body: other.store.body(there).unwrap() }]).unwrap();
    assert_eq!(taken.conflicts.len(), 1);
    s.queues.conflicts(taken.conflicts);
    s.queues.arrived(&s.store, taken.tickets, taken.ended);
    assert_eq!(s.queues.results_dropped(), 1);
    assert_eq!(s.counts("t"), (1, 0, 0));
}

#[test]
fn an_item_reads_back_as_it_was_and_nothing_else_reads() {
    for (key, payload) in [(None, "p"), (Some("k"), ""), (Some(""), "x")] {
        let item = Item::new("stage", key, Bytes::from(payload));
        let mut bytes = Vec::new();
        item.encode(&mut bytes).unwrap();
        assert_eq!(bytes.len(), item.size(), "the size is what it takes");
        let back = Item::decode(&bytes, item.fingerprint()).unwrap();
        assert_eq!((&*back.stage, back.key.as_deref(), &back.payload), ("stage", key, &item.payload));
        for cut in 0..bytes.len() {
            assert!(Item::decode(&bytes[..cut], item.fingerprint()).is_none());
        }
        bytes.push(0);
        assert!(Item::decode(&bytes, item.fingerprint()).is_none());
    }
    assert_ne!(Item::new("s", None, Bytes::new()).fingerprint(), Item::new("s", Some(""), Bytes::new()).fingerprint());
    let largest = Item::new("s", Some("key"), vec![0; max_payload("s", Some("key"))].into());
    assert_eq!(largest.size(), mycelium::item_ledger::LARGEST_BODY);
}

/// Random work beside the plain rule written out: a queue for each stage and key, and who has what. Order and counts agree after every step.
#[tokio::test]
async fn a_random_run_agrees_with_the_plain_rule() {
    use std::collections::{BTreeMap, VecDeque};
    const STAGES: [&str; 2] = ["a", "b"];
    const KEYS: [Option<&str>; 3] = [None, Some("k"), Some("j")];
    for seed in 1..=200u64 {
        let s = space_with(6, LONG);
        let mut state = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15);
        let mut draw = |n: usize| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state % n as u64) as usize
        };
        let mut queued: BTreeMap<(usize, usize), VecDeque<ItemRef>> = BTreeMap::new();
        let mut out: Vec<(usize, ItemRef)> = Vec::new();
        for step in 0..60 {
            let (stage, key) = (draw(2), draw(3));
            let depth = |q: &BTreeMap<(usize, usize), VecDeque<ItemRef>>, at: usize| (0..3).filter_map(|k| q.get(&(at, k))).map(VecDeque::len).sum::<usize>();
            match draw(5) {
                0 | 1 => match s.queues.put(&s.store, Item::new(STAGES[stage], KEYS[key], Bytes::new())) {
                    Ok(at) => queued.entry((stage, key)).or_default().push_back(at),
                    Err(_) => assert!(depth(&queued, stage) >= 6),
                },
                2 => {
                    let got = s.take(STAGES[stage], KEYS[key], Duration::ZERO).await.ok().map(|h| h.0);
                    assert_eq!(got, queued.entry((stage, key)).or_default().pop_front(), "seed {seed}, step {step}");
                    out.extend(got.map(|at| (stage, at)));
                }
                n if !out.is_empty() => {
                    let (_, at) = out.swap_remove(draw(out.len()));
                    if n == 3 {
                        s.ack(at);
                    } else {
                        let next = s.on("x", STAGES[stage], at, KEYS[key]).ok().unwrap();
                        queued.entry((stage, key)).or_default().push_back(next);
                    }
                }
                _ => {}
            }
            for (i, name) in STAGES.iter().enumerate() {
                let (held, had) = (depth(&queued, i) as u32, out.iter().filter(|o| o.0 == i).count() as u32);
                let counts = s.queues.view(Some(name)).first().map_or((0, 0, 0), |v| (v.depth, v.waiters, v.inflight));
                assert_eq!(counts, (held, 0, had), "seed {seed}, step {step}, stage {name}");
            }
        }
    }
}
