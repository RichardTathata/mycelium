//! The driver on real nodes, over loopback. Each node has a runtime of its own, so that it can be killed: its sockets close,
//! its advertisement stays, and nobody is told.

use super::driver::*;
use super::log_tests::{Fault, Left, Mem, Text, try_open};
use super::role::{Claim, Doors, Part, Reply, Request, Stand, Status, Warning, advert};
use super::*;
use crate::{GossipAgent, GossipConfig, NodeId};
use std::collections::BTreeSet;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::runtime::Runtime;

const LOOK: Duration = Duration::from_millis(300);
/// What takes ten looks by default takes as many here.
const HURRY: u64 = 33;

/// A companion with one lane.
#[derive(Default)]
struct Shop {
    lane: Mutex<Lane>,
    doors: Mutex<Vec<Doors>>,
    warned: Mutex<Vec<Warning>>,
    conflicts: Mutex<Vec<Conflict>>,
}

impl Companion<Text> for Shop {
    fn doors(&self, store: &Store<Text>, doors: &Doors) {
        let lane = if *doors == Doors::Open { Lane::in_id_order(store.waiting().into_iter().map(|w| w.0)) } else { Lane::default() };
        *self.lane.lock().unwrap() = lane;
        self.doors.lock().unwrap().push(doors.clone());
    }
    fn arrived(&self, _: &Store<Text>, tickets: Vec<Ticket>, _: Vec<ItemId>) {
        self.lane.lock().unwrap().join(tickets);
    }
    fn conflicts(&self, conflicts: Vec<Conflict>) {
        self.conflicts.lock().unwrap().extend(conflicts);
    }
    fn warned(&self, warning: &Warning) {
        self.warned.lock().unwrap().push(warning.clone());
    }
}

struct One {
    id: NodeId,
    runtime: Option<Runtime>,
    agent: Arc<GossipAgent>,
    driver: Option<StoreDriver<Text>>,
    shop: Arc<Shop>,
    caller: super::caller::Caller,
}

fn id() -> NodeId {
    NodeId::new("127.0.0.1", crate::test_util::alloc_port()).unwrap()
}

/// How a node is started.
struct Start {
    peers: Vec<NodeId>,
    part: Part,
    disk: Option<Mem>,
    /// Its wall clock is ahead by this much.
    ahead_ms: i64,
    /// Its node's health interval. Of itself it asks nobody for state for up to half of it.
    health_secs: u64,
    /// Its store starts once the advertisement of this node is there.
    after: Option<NodeId>,
    /// A node without a store.
    caller: bool,
    config: Box<dyn Fn(&mut DriverConfig)>,
    node: Box<dyn Fn(&mut GossipConfig)>,
}

impl Start {
    fn new(part: Part, peers: &[&NodeId]) -> Start {
        Start { peers: peers.iter().map(|p| (*p).clone()).collect(), part, disk: None, ahead_ms: 0, health_secs: 10, after: None, caller: false, config: Box::new(|_| {}), node: Box::new(|_| {}) }
    }
    fn caller(self) -> Start {
        Start { caller: true, ..self }
    }
    fn disk(self, disk: &Mem) -> Start {
        Start { disk: Some(disk.clone()), ..self }
    }
    fn config(self, config: impl Fn(&mut DriverConfig) + 'static) -> Start {
        Start { config: Box::new(config), ..self }
    }
}

impl One {
    fn start(id: &NodeId, start: Start) -> One {
        let ahead = start.ahead_ms;
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .on_thread_start(move || if ahead != 0 { mycelium_core::sim_seam::step_wall_clock_for_test(ahead) })
            .build()
            .unwrap();
        let shop = Arc::new(Shop::default());
        let mut config = GossipConfig::default();
        config.bind_address = "127.0.0.1".into();
        config.bind_port = id.to_socket_addr().port();
        config.bootstrap_peers = start.peers;
        config.reconnect_backoff_secs = 1;
        config.health_check_interval_secs = start.health_secs;
        (start.node)(&mut config);
        // on a thread whose clock is the node's: its hybrid clock begins there
        let me = id.clone();
        let agent = Arc::new(runtime.block_on(runtime.spawn(async move { GossipAgent::new(me, config) })).unwrap());
        let mut store = DriverConfig::new("shop", "orders", start.part);
        store.look = LOOK;
        store.hurry = HURRY;
        (start.config)(&mut store);
        let (a, s, name) = (Arc::clone(&agent), Arc::clone(&shop) as Arc<dyn Companion<Text>>, id.to_string());
        let task = runtime.spawn(async move {
            a.start().await.unwrap();
            if start.caller {
                return Ok(None);
            }
            // what a companion does
            let asked = Arc::clone(&a);
            tokio::spawn(async move {
                let mut requests = asked.service().rpc_rx("shop.orders.reach");
                while let Some(request) = requests.recv().await {
                    asked.service().rpc_respond(&request, bytes::Bytes::new());
                }
            });
            while start.after.as_ref().is_some_and(|other| !crate::agent::capability_ops::entries_of(&a.task_ctx.kv_state, "shop", |n| advert::is_of("orders", n)).iter().any(|e| e.0 == *other)) {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            let driver = match start.disk {
                Some(disk) => StoreDriver::start_with(a, store, s, move || try_open(&disk)).await,
                None => StoreDriver::start_with(a, store, s, move || Store::open(&name, None)).await,
            };
            driver.map(Some)
        });
        let driver = runtime.block_on(task).unwrap().unwrap();
        let caller = super::caller::Caller::new(Arc::clone(&agent), "shop", "orders");
        One { id: id.clone(), runtime: Some(runtime), agent, driver, shop, caller }
    }

    fn store(&self) -> &Arc<Store<Text>> {
        self.driver.as_ref().unwrap().store()
    }

    /// The process is gone.
    fn kill(&mut self) {
        // what a dying process does not do: withdraw the advertisement, or send anything more
        self.agent.task_ctx.core.soft_state_gate.close();
        if let Some(driver) = self.driver.take() {
            std::mem::forget(driver);
        }
        self.runtime.take().unwrap().shutdown_timeout(Duration::from_millis(500));
    }

    /// The two learn of each other.
    fn meet(&self, other: &One) {
        for (one, peer) in [(self, other), (other, self)] {
            let _in = one.runtime.as_ref().unwrap().enter();
            one.agent.connect_peer(peer.id.clone());
        }
    }

    /// Whom a caller here is sent to, by one look.
    fn finds(&self) -> Option<NodeId> {
        let at = self.runtime.as_ref().unwrap().block_on(async { self.caller.search(None, Duration::ZERO).next().await });
        at.map(|at| if let super::caller::At::There(node) = at { node } else { self.id.clone() })
    }

    fn status(&self) -> Status {
        self.runtime.as_ref().unwrap().block_on(self.driver.as_ref().unwrap().status()).expect("the driver runs")
    }

    fn stand(&self) -> Stand {
        self.status().stand
    }

    fn put(&self, text: &str) -> ItemId {
        let placed = self.store().put(Text(text.into())).unwrap();
        self.shop.lane.lock().unwrap().arrive(placed.ticket.unwrap());
        placed.at.id
    }

    fn take(&self, for_ms: u64) -> Option<ItemRef> {
        let mut lane = self.shop.lane.lock().unwrap();
        lane.next(|t| self.store().lease(t, for_ms).unwrap_or(Offer::Keep)).map(|t| t.at)
    }

    fn live(&self) -> BTreeSet<ItemId> {
        self.store().read(|l, _| l.live().map(|(t, _)| t.at.id).collect())
    }

    /// Whatever is advertised as this node has it: by whom, what, and the stamp.
    fn adverts(&self) -> Vec<(NodeId, Claim, u64)> {
        let all = crate::agent::capability_ops::entries_of(&self.agent.task_ctx.kv_state, "shop", |n| advert::is_of("orders", n));
        all.into_iter().map(|(node, _, cap, stamp)| (node, Claim::from_capability("orders", &cap.unwrap()).unwrap(), stamp)).collect()
    }

    fn sees(&self, other: &NodeId) -> Option<Claim> {
        let mine = self.adverts().into_iter().filter(|a| a.0 == *other);
        mine.max_by_key(|a| a.2).map(|a| a.1)
    }
}

impl Drop for One {
    fn drop(&mut self) {
        if self.runtime.is_some() {
            self.kill();
        }
    }
}

/// Until it is so, for 30 s at most. The time it took.
#[track_caller]
fn wait(what: &str, mut so: impl FnMut() -> bool) -> Duration {
    let begun = Instant::now();
    while !so() {
        assert!(begun.elapsed() < Duration::from_secs(30), "not in 30 s: {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
    begun.elapsed()
}

fn same(a: &One, b: &One) -> bool {
    a.store().read(|l, _| l.digest()) == b.store().read(|l, _| l.digest())
}

/// A primary that serves and a mirror that has compared with it.
fn pair(primary: Start, mirror: impl FnOnce(&NodeId) -> Start) -> (One, One) {
    let (a, b) = (id(), id());
    let a = One::start(&a, primary);
    wait("the first serves", || a.stand() == Stand::Serving);
    let b = One::start(&b, mirror(&a.id));
    wait("the second has compared", || b.stand() == Stand::Mirror && a.sees(&b.id).is_some_and(|c| c.ended.is_some()));
    (a, b)
}

/// Two looks take longer than the first hearing of a primary that restarts: its mirror does not take over meanwhile.
fn slow(c: &mut DriverConfig) {
    c.look = Duration::from_secs(3);
    c.hurry = 3;
}
fn slow_empty(c: &mut DriverConfig) {
    slow(c);
    empty(c);
}
fn empty(c: &mut DriverConfig) {
    c.start_empty = true;
}

// ── being together ──

#[test]
fn a_mirror_follows_what_callers_do_and_refuses_them() {
    let (a, b) = pair(Start::new(Part::Primary, &[]).config(empty), |a| Start::new(Part::Mirror, &[a]));
    let ids: Vec<ItemId> = (0..50).map(|i| a.put(&format!("order {i}"))).collect();
    let first = a.take(60_000).unwrap();
    assert_eq!(first.id, ids[0]);
    a.store().finish(first).unwrap();
    wait("the mirror has the same", || same(&a, &b) && b.live().len() == 49);
    let refused = b.store().put(Text("no".into())).unwrap_err();
    assert!(matches!(&refused, StoreError::Shut { why: Stand::Mirror, ask_instead: Some(n) } if *n == a.id), "{refused:?}");
    let next = ItemRef { id: ids[1], hop: 0 };
    assert!(matches!(b.store().finish(next), Err(StoreError::Shut { .. })));
    let ticket = b.store().waiting()[0].0;
    assert!(matches!(b.store().lease(&ticket, 1), Err(StoreError::Shut { .. })));
    assert_eq!(a.shop.doors.lock().unwrap().last(), Some(&Doors::Open));
    assert_eq!(b.shop.doors.lock().unwrap().last(), Some(&Doors::Shut { why: Stand::Mirror, ask_instead: Some(a.id.clone()) }));
    // each finds its own advertisement at every look
    std::thread::sleep(LOOK * 8);
    assert_eq!((a.status().counters.blind, b.status().counters.blind), (0, 0));
    let status = b.status();
    assert_eq!((status.held, status.follows), (49, Some(a.id.clone())));
}

/// #1176: started at one moment, the two elect one.
#[test]
fn two_auto_nodes_that_start_together_become_one_primary_and_a_mirror() {
    let (x, y) = (id(), id());
    let (sx, sy) = (Start::new(Part::Auto, &[&y]), Start::new(Part::Auto, &[&x]));
    let (a, b) = std::thread::scope(|s| {
        let b = s.spawn(|| One::start(&y, Start { config: Box::new(|_| {}), ..Start::new(Part::Auto, &sy.peers.iter().collect::<Vec<_>>()) }));
        (One::start(&x, sx), b.join().unwrap())
    });
    let mut served = BTreeSet::new();
    wait("one serves and one mirrors", || {
        let stands = [a.stand(), b.stand()];
        served.extend(stands.iter().enumerate().filter(|(_, s)| **s == Stand::Serving).map(|(i, _)| i));
        stands.contains(&Stand::Serving) && stands.contains(&Stand::Mirror)
    });
    assert_eq!(served.len(), 1, "never two");
}

/// #1176: each served alone, each has items; they meet, and nothing is lost or offered twice.
#[test]
fn two_primaries_that_meet_become_one_with_all_the_items() {
    let (x, y) = (id(), id());
    let (a, b) = (One::start(&x, Start::new(Part::Auto, &[])), One::start(&y, Start::new(Part::Auto, &[])));
    wait("both serve", || a.stand() == Stand::Serving && b.stand() == Stand::Serving);
    let mut all: BTreeSet<ItemId> = (0..200).map(|i| a.put(&format!("a{i}"))).chain((0..200).map(|i| b.put(&format!("b{i}")))).collect();
    // one of each is out with a worker, and one of each is done
    let out = [a.take(60_000).unwrap(), b.take(60_000).unwrap()];
    for n in [&a, &b] {
        let done = n.take(60_000).unwrap();
        n.store().finish(done).unwrap();
        all.remove(&done.id);
    }
    a.meet(&b);
    wait("one serves and one mirrors", || {
        let mut s = [a.stand(), b.stand()];
        s.sort_by_key(|s| *s == Stand::Mirror);
        s == [Stand::Serving, Stand::Mirror]
    });
    wait("both hold the same", || same(&a, &b));
    let one = if a.stand() == Stand::Serving { &a } else { &b };
    assert_eq!(one.live(), all);
    let mut offered = BTreeSet::new();
    while let Some(at) = one.take(60_000) {
        assert!(offered.insert(at.id), "twice");
    }
    for at in out {
        assert!(!offered.contains(&at.id), "still leased by the one that gave way");
        one.store().finish(at).unwrap();
        offered.insert(at.id);
    }
    assert_eq!(offered, all);
}

/// #1176: work goes on at both while they become one.
#[test]
fn nothing_that_was_accepted_is_lost_while_two_become_one() {
    let (x, y) = (id(), id());
    let (a, b) = (One::start(&x, Start::new(Part::Auto, &[])), One::start(&y, Start::new(Part::Auto, &[])));
    wait("both serve", || a.stand() == Stand::Serving && b.stand() == Stand::Serving);
    let stop = std::sync::atomic::AtomicBool::new(false);
    let begun = Instant::now();
    let work = |n: &One| {
            let (mut live, mut done) = (BTreeSet::new(), BTreeSet::new());
            let mut i = 0;
            while !stop.load(std::sync::atomic::Ordering::SeqCst) && begun.elapsed() < Duration::from_secs(60) {
                i += 1;
                if let Ok(placed) = n.store().put(Text(format!("{}-{i}", n.id))) {
                    live.insert(placed.at.id);
                    if i % 3 == 0 && n.store().finish(placed.at).is_ok() {
                        live.remove(&placed.at.id);
                        done.insert(placed.at.id);
                    }
                }
                std::thread::sleep(Duration::from_micros(500));
            }
            (live, done)
    };
    let (work, first, second) = (&work, &a, &b);
    let accepted = std::thread::scope(|s| {
        let (wa, wb) = (s.spawn(move || work(first)), s.spawn(move || work(second)));
        std::thread::sleep(Duration::from_millis(300));
        a.meet(&b);
        wait("one gives way", || a.stand() == Stand::Mirror || b.stand() == Stand::Mirror);
        std::thread::sleep(LOOK * 3);
        stop.store(true, std::sync::atomic::Ordering::SeqCst);
        let ((la, da), (lb, db)) = (wa.join().unwrap(), wb.join().unwrap());
        (&la | &lb, &da | &db)
    });
    wait("both hold the same", || same(&a, &b));
    let live = a.live();
    assert_eq!(live, accepted.0, "live is what was accepted and not finished");
    assert!(live.is_disjoint(&accepted.1));
}

/// #1176: two nodes configured to serve. One gives way, and both are told what is wrong.
#[test]
fn of_two_configured_primaries_one_gives_way_and_says_so() {
    let (x, y) = (id(), id());
    let (a, b) = (One::start(&x, Start::new(Part::Primary, &[]).config(empty)), One::start(&y, Start::new(Part::Primary, &[]).config(empty)));
    wait("both serve", || a.stand() == Stand::Serving && b.stand() == Stand::Serving);
    let all: BTreeSet<ItemId> = [a.put("a"), b.put("b")].into();
    a.meet(&b);
    wait("one mirrors", || a.stand() == Stand::Mirror || b.stand() == Stand::Mirror);
    let (one, other) = if a.stand() == Stand::Mirror { (&b, &a) } else { (&a, &b) };
    wait("both hold the same", || same(&a, &b));
    assert_eq!(one.live(), all);
    assert!(other.shop.warned.lock().unwrap().iter().any(|w| matches!(w, Warning::TwoConfigured { other } if *other == one.id)));
    assert_eq!(other.status().counters.gave_way_configured, 1);
    assert!(other.status().configured_as_mirror);
}

// ── a primary dies, and comes back ──

#[test]
fn a_mirror_takes_over_from_one_that_was_killed_and_offers_what_is_left() {
    let (mut a, b) = pair(Start::new(Part::Primary, &[]).config(empty), |a| Start::new(Part::Mirror, &[a]));
    let mut left: BTreeSet<ItemId> = (0..20).map(|i| a.put(&format!("{i}"))).collect();
    for _ in 0..5 {
        let at = a.take(60_000).unwrap();
        a.store().finish(at).unwrap();
        left.remove(&at.id);
    }
    wait("the mirror has the same", || same(&a, &b));
    let term = |n: &One| n.store().read(|_, ids| ids.term());
    let before = term(&b);
    a.kill();
    assert!(b.sees(&a.id).is_some(), "nobody withdrew the advertisement");
    let took = wait("the mirror serves", || b.stand() == Stand::Serving);
    assert!(took >= LOOK * role::LAPSE_LOOKS as u32, "not before the advertisement lapsed: {took:?}");
    let mut offered = BTreeSet::new();
    while let Some(at) = b.take(60_000) {
        offered.insert(at.id);
    }
    assert_eq!(offered, left);
    let new = b.put("new");
    assert!(offered.iter().all(|old| new > *old) && term(&b) > before, "ids of a new term");
    let mine: Vec<Claim> = b.adverts().into_iter().filter(|x| x.0 == b.id).map(|x| x.1).collect();
    assert_eq!(mine.len(), 1, "what it said in its life as a mirror is withdrawn: {mine:?}");
}

/// #1181: a primary without a log restarts under its address, empty. Its mirror holds everything.
#[test]
fn a_primary_that_restarts_empty_fills_from_its_mirror_before_it_serves() {
    for part in [Part::Primary, Part::Auto] {
        let (mut a, b) = pair(Start::new(part, &[]).config(empty), |a| Start::new(Part::Mirror, &[a]));
        let ids: Vec<ItemId> = (0..300).map(|i| a.put(&format!("{i}"))).collect();
        let at = a.take(60_000).unwrap();
        a.store().finish(at).unwrap();
        wait("the mirror has the same", || same(&a, &b));
        a.kill();
        let a = One::start(&a.id.clone(), Start::new(part, &[&b.id]));
        let mut empty_and_open = false;
        wait("one of them serves", || {
            empty_and_open |= a.stand() == Stand::Serving && a.live().is_empty();
            let stands = [a.stand(), b.stand()];
            stands.contains(&Stand::Serving) && stands.contains(&Stand::Mirror)
        });
        assert!(!empty_and_open, "{part:?}: it served with nothing");
        wait("both hold the same", || same(&a, &b));
        assert_eq!(a.live(), ids[1..].iter().copied().collect(), "{part:?}: all of it, and not the one that is done");
        assert!(a.status().counters.fill_limit_reached == 0);
    }
}

/// #1181: with its log the primary is back at once, and brings what it held.
#[test]
fn a_primary_that_restarts_with_its_log_serves_after_the_first_hearing() {
    let disk = Mem::new();
    // the restart is over before the advertisement of the earlier life is
    let (mut a, b) = pair(Start::new(Part::Primary, &[]).disk(&disk).config(slow_empty), |a| Start::new(Part::Mirror, &[a]).config(slow));
    let ids: BTreeSet<ItemId> = (0..50).map(|i| a.put(&format!("{i}"))).collect();
    wait("the mirror has the same", || same(&a, &b));
    let left = disk.after_a_kill();
    a.kill();
    let a = One::start(&a.id.clone(), Start::new(Part::Primary, &[&b.id]).disk(&left).config(slow));
    wait("it serves", || a.stand() == Stand::Serving);
    assert_eq!(a.live(), ids);
    wait("the mirror follows its new life", || b.status().follows == Some(a.id.clone()) && same(&a, &b) && b.stand() == Stand::Mirror);
}

/// A rolling restart: what the primary finished last is not in the log that it comes back with. Its mirror knows, and the primary
/// opens only once it has it.
#[test]
fn a_primary_that_restarts_with_an_older_log_does_not_offer_what_was_finished() {
    let disk = Mem::new();
    let (mut a, b) = pair(Start::new(Part::Primary, &[]).disk(&disk).config(slow_empty), |a| Start::new(Part::Mirror, &[a]).config(slow));
    for i in 0..50 {
        a.put(&format!("{i}"));
    }
    wait("the mirror has the same", || same(&a, &b));
    let older = disk.after_a_kill();
    let holds = |disk: &Mem, id: ItemId| try_open(disk).unwrap().0.read(|l, _| l.live().any(|(t, _)| t.at.id == id));
    let last = a.take(60_000).unwrap();
    a.store().finish(last).unwrap();
    wait("the mirror has the same", || same(&a, &b) && !b.live().contains(&last.id));
    a.kill();
    assert!(holds(&older.after_a_kill(), last.id), "that log is older");
    // the node itself would ask the other one much later than the store listens
    let a = One::start(&a.id.clone(), Start { health_secs: 120, ..Start::new(Part::Primary, &[&b.id]).disk(&older).config(slow) });
    let mut offered = false;
    let took = wait("it serves", || {
        offered |= a.stand() == Stand::Serving && a.live().contains(&last.id);
        a.stand() == Stand::Serving
    });
    assert!(!offered && !a.live().contains(&last.id), "it opened with an item that is finished");
    assert_eq!((a.live().len(), a.status().counters.fill_limit_reached), (49, 0), "after {took:?}");
}

/// What callers saw while three nodes were restarted.
#[derive(Default)]
struct Seen {
    accepted: BTreeSet<ItemId>,
    finished: BTreeSet<ItemId>,
    handed_out: Vec<ItemRef>,
    /// Handed out though it was finished.
    again: usize,
    longest_without: Duration,
}

/// Three nodes restart one after the other while callers put, take and finish, wherever a store serves.
fn restart_each_under_work(stop: bool) -> Seen {
    type Node = (Arc<Store<Text>>, Arc<Shop>);
    let ids = [id(), id(), id()];
    let mut disks = [Mem::new(), Mem::new(), Mem::new()];
    let start = |i: usize, disk: &Mem, first: bool| {
        let peers: Vec<&NodeId> = ids.iter().filter(|n| **n != ids[i]).collect();
        One::start(&ids[i], Start::new(Part::Auto, &peers).disk(disk).config(move |c| c.start_empty = first))
    };
    let mut nodes: Vec<One> = (0..3).map(|i| start(i, &disks[i], true)).collect();
    let at_rest = |nodes: &[One]| {
        let Some(one) = nodes.iter().find(|n| n.stand() == Stand::Serving) else { return false };
        let life = one.sees(&one.id).and_then(|c| c.term);
        nodes.iter().filter(|n| n.id != one.id).all(|n| n.stand() == Stand::Mirror && life.is_some() && one.sees(&n.id).is_some_and(|c| c.ended == life))
    };
    wait("one of three serves", || at_rest(&nodes));
    let shared: Mutex<Vec<Option<Node>>> = Mutex::new(nodes.iter().map(|n| Some((Arc::clone(n.store()), Arc::clone(&n.shop)))).collect());
    let (seen, over) = (Mutex::new(Seen::default()), std::sync::atomic::AtomicBool::new(false));
    std::thread::scope(|scope| {
        let work = scope.spawn(|| {
            let mut last = Instant::now();
            let mut done: Vec<ItemRef> = Vec::new();
            while !over.load(std::sync::atomic::Ordering::Relaxed) {
                for (store, shop) in shared.lock().unwrap().iter().flatten() {
                    let mut seen = seen.lock().unwrap();
                    // a worker that was refused tells the next one that serves
                    done.retain(|at| match store.finish(*at) {
                        Ok(()) => {
                            seen.finished.insert(at.id);
                            false
                        }
                        Err(_) => true,
                    });
                    if let Ok(placed) = store.put(Text("work".into())) {
                        seen.longest_without = seen.longest_without.max(last.elapsed());
                        last = Instant::now();
                        seen.accepted.insert(placed.at.id);
                        shop.lane.lock().unwrap().arrive(placed.ticket.unwrap());
                    }
                    let next = shop.lane.lock().unwrap().next(|t| store.lease(t, 60_000).unwrap_or(Offer::Keep));
                    if let Some(ticket) = next {
                        seen.again += usize::from(seen.finished.contains(&ticket.at.id));
                        seen.handed_out.push(ticket.at);
                        done.push(ticket.at);
                    }
                }
                std::thread::sleep(Duration::from_millis(2));
            }
        });
        for i in 0..3 {
            std::thread::sleep(Duration::from_millis(500));
            let node = &mut nodes[i];
            if stop {
                let driver = node.driver.take().unwrap();
                node.runtime.as_ref().unwrap().block_on(driver.stop());
            }
            // from here on no caller reaches it
            let mut to = shared.lock().unwrap();
            to[i] = None;
            disks[i] = disks[i].after_a_kill();
            drop(to);
            node.kill();
            nodes[i] = start(i, &disks[i], false);
            shared.lock().unwrap()[i] = Some((Arc::clone(nodes[i].store()), Arc::clone(&nodes[i].shop)));
            wait("it is back, and one serves", || at_rest(&nodes));
        }
        std::thread::sleep(Duration::from_millis(500));
        over.store(true, std::sync::atomic::Ordering::Relaxed);
        work.join().unwrap();
    });
    wait("all hold the same", || same(&nodes[0], &nodes[1]) && same(&nodes[1], &nodes[2]));
    let seen = seen.into_inner().unwrap();
    let left = nodes[0].live();
    let lost: Vec<&ItemId> = seen.accepted.iter().filter(|id| !seen.finished.contains(id) && !left.contains(id)).collect();
    assert_eq!(lost, Vec::<&ItemId>::new(), "of {} accepted", seen.accepted.len());
    seen
}

/// A rolling restart, each node stopped properly: nothing is lost, and nothing that was finished is offered again.
#[test]
fn a_rolling_restart_under_work_loses_nothing_and_repeats_nothing() {
    let seen = restart_each_under_work(true);
    let distinct: BTreeSet<ItemRef> = seen.handed_out.iter().copied().collect();
    eprintln!("stopped: {} accepted, {} handed out, {} of them twice, {} after they were finished, nobody served for up to {:?}", seen.accepted.len(), seen.handed_out.len(), seen.handed_out.len() - distinct.len(), seen.again, seen.longest_without);
    assert_eq!((seen.again, seen.handed_out.len() - distinct.len()), (0, 0));
}

/// The same with each node killed: what the killed one did last may be done twice, and nothing is lost.
#[test]
fn three_nodes_killed_one_after_the_other_under_work_lose_nothing() {
    let seen = restart_each_under_work(false);
    let distinct: BTreeSet<ItemRef> = seen.handed_out.iter().copied().collect();
    eprintln!("killed: {} accepted, {} handed out, {} of them twice, {} after they were finished, nobody served for up to {:?}", seen.accepted.len(), seen.handed_out.len(), seen.handed_out.len() - distinct.len(), seen.again, seen.longest_without);
}

/// #1181: the log is damaged. The mirror lost nothing and had taken in all of it: it takes the role, and the damaged one follows
/// it and is whole again. Alone the damaged one does not serve, says why, and leaves it to the operator.
#[test]
fn beside_a_primary_with_a_damaged_log_the_whole_mirror_serves() {
    let disk = Mem::new();
    let (mut a, mut b) = pair(Start::new(Part::Primary, &[]).disk(&disk).config(slow_empty), |a| Start::new(Part::Mirror, &[a]).config(slow));
    let ids: BTreeSet<ItemId> = (0..200).map(|i| a.put(&format!("order {i}"))).collect();
    wait("the mirror has the same", || same(&a, &b) && a.sees(&b.id).is_some_and(|c| !c.knows.is_empty()));
    a.store().maintain().unwrap(); // a mark behind the records: damage before it is a fault, and not a crash
    let damaged = disk.after_a_kill().with_a_byte_changed(600);
    let alone = damaged.after_a_kill();
    a.kill();
    let name = a.id.clone();
    let mut a = One::start(&name, Start::new(Part::Primary, &[&b.id]).disk(&damaged).config(slow));
    assert!(a.live().len() < ids.len() && a.driver.as_ref().unwrap().opening().history == History::Incomplete);
    let mut offered_less = false;
    wait("the mirror takes the role", || {
        offered_less |= a.stand() == Stand::Serving;
        b.stand() == Stand::Serving && a.stand() == Stand::Mirror
    });
    assert!(!offered_less && b.live() == ids, "nothing is lost, and nothing was hidden");
    assert_eq!(b.status().lost_at, [a.id.clone()], "the mirror cannot know that");
    wait("both hold the same", || same(&a, &b));
    assert!(a.status().configured_as_mirror);
    wait("the log knows", || a.status().incomplete.is_none() && !a.store().log().unwrap().is_incomplete());
    a.kill();
    b.kill();

    let mut a = One::start(&name, Start::new(Part::Primary, &[]).disk(&alone));
    wait("it fills", || a.stand() == Stand::Filling);
    std::thread::sleep(Duration::from_millis(role::FILL_MS / HURRY) + 3 * LOOK);
    let status = a.status();
    assert_eq!((status.stand, status.needs_a_whole_store), (Stand::Filling, true));
    let left = alone.after_a_kill();
    a.kill();
    // in another life the name is still known, and another name accepts nothing
    let mut a = One::start(&name, Start::new(Part::Primary, &[]).disk(&left).config(|c| c.accept_incomplete = Some("damaged-0000000000000007".into())));
    wait("it fills", || a.stand() == Stand::Filling);
    let lost_with = a.status().incomplete.expect("the damaged file is named");
    assert_eq!(Some(&lost_with), status.incomplete.as_ref());
    let left = left.after_a_kill();
    a.kill();
    let a = One::start(&name, Start::new(Part::Primary, &[]).disk(&left).config(move |c| c.accept_incomplete = Some(lost_with.clone())));
    wait("it serves what is left", || a.stand() == Stand::Serving);
    assert_eq!(a.live().len(), ids.len() - 1);
}

/// From the review of #1182: the mirror was away while an item was completed. The primary is seen, does
/// not answer, and dies before the two have compared again.
#[test]
fn a_mirror_that_did_not_compare_again_does_not_offer_what_was_done() {
    let (disk, mirror_disk) = (Mem::new(), Mem::new());
    let on = mirror_disk.clone();
    let (mut a, mut b) = pair(Start::new(Part::Primary, &[]).disk(&disk).config(empty), move |a| Start::new(Part::Mirror, &[a]).disk(&on));
    let done = a.put("done while the mirror is away");
    wait("the mirror has it", || b.live().contains(&done));
    let left = mirror_disk.after_a_kill();
    b.kill();
    let at = a.take(60_000).unwrap();
    a.store().finish(at).unwrap();
    a.driver.as_ref().unwrap().deafen();
    let b = One::start(&b.id.clone(), Start::new(Part::Mirror, &[&a.id]).disk(&left));
    wait("it sees its primary", || b.status().follows == Some(a.id.clone()));
    let left_by_a = disk.after_a_kill();
    a.kill();
    wait("it takes a role", || b.stand() != Stand::Mirror);
    assert_eq!((b.stand(), b.status().waiting_for), (Stand::Filling, vec![a.id.clone()]), "it waits for the one it had not taken in");
    assert!(b.live().contains(&done) && b.store().waiting().len() == 1 && b.take(1).is_none(), "it does not offer what it holds");
    let a = One::start(&a.id.clone(), Start::new(Part::Primary, &[&b.id]).disk(&left_by_a));
    wait("it has learned that the item is done", || b.live().is_empty() && a.live().is_empty());
    wait("one serves and one mirrors", || {
        let s = [a.stand(), b.stand()];
        s.contains(&Stand::Serving) && s.contains(&Stand::Mirror)
    });
}

/// Three nodes: of two mirrors one takes over, and the other follows it.
#[test]
fn of_two_mirrors_one_takes_over_and_the_other_follows_it() {
    let (mut a, b) = pair(Start::new(Part::Auto, &[]).config(empty), |a| Start::new(Part::Auto, &[a]));
    let c = One::start(&id(), Start::new(Part::Auto, &[&a.id, &b.id]));
    let ids: BTreeSet<ItemId> = (0..100).map(|i| a.put(&format!("{i}"))).collect();
    wait("all hold the same", || c.stand() == Stand::Mirror && same(&a, &b) && same(&a, &c));
    a.kill();
    let mut both = false;
    wait("one serves and the other follows it", || {
        let s = [b.status(), c.status()];
        both |= s.iter().all(|s| s.stand == Stand::Serving);
        s[0].stand == Stand::Serving && s[1].follows.as_ref() == Some(&b.id) || s[1].stand == Stand::Serving && s[0].follows.as_ref() == Some(&c.id)
    });
    assert!(!both, "never two");
    let one = if b.stand() == Stand::Serving { &b } else { &c };
    let new = one.put("new");
    wait("both hold the same", || same(&b, &c) && b.live().contains(&new));
    assert_eq!(&b.live() - &[new].into(), ids);
}

/// While a node reads its log it says so, and a node that fills waits for it.
#[test]
fn a_node_that_reads_its_log_is_seen_and_waited_for() {
    let (x, y) = (id(), id());
    let disk = Mem::new();
    let item = {
        let (store, _) = try_open(&disk).unwrap();
        store.put(Text("only here".into())).unwrap().at.id
    };
    let (go, wait_for) = std::sync::mpsc::channel::<()>();
    let wait_for = Mutex::new(wait_for);
    // the first change of a file, as the store is opened, waits here
    disk.hook(move |_| {
        let _ = wait_for.lock().unwrap().recv();
    });
    let a = One::start(&x, Start::new(Part::Auto, &[]));
    let reads = std::thread::spawn(move || One::start(&y, Start::new(Part::Mirror, &[&x]).disk(&disk)));
    wait("it is seen", || {
        a.adverts().iter().any(|(n, claim, _)| *n != a.id && claim.stand == Stand::Opening)
    });
    assert_ne!(a.stand(), Stand::Serving);
    wait("it fills", || a.stand() == Stand::Filling && a.status().waiting_for.len() == 1);
    drop(go);
    let b = reads.join().unwrap();
    wait("it serves with what the other brought", || a.stand() == Stand::Serving);
    assert_eq!(a.live(), [item].into());
    assert_eq!(a.status().counters.fill_limit_reached, 0);
    assert_eq!(b.stand(), Stand::Mirror);
}

/// An item as large as one may be, and more of them than one message holds.
#[test]
fn what_does_not_fit_one_message_crosses_in_several() {
    let (a, b) = pair(Start::new(Part::Primary, &[]).config(empty), |a| Start::new(Part::Mirror, &[a]).config(slow));
    let large = a.store().put(Text("x".repeat(LARGEST_BODY))).unwrap();
    let over = a.store().put(Text("x".repeat(LARGEST_BODY + 1)));
    assert!(matches!(over, Err(StoreError::TooLong(_))));
    for i in 0..6_000 {
        a.put(&format!("{i}{}", "y".repeat(300)));
    }
    wait("the mirror has all of it", || same(&a, &b));
    assert!(b.live().contains(&large.at.id) && b.live().len() == 6_001);
}

// ── faults ──

/// A primary whose disk is full steps down for a mirror that has all it holds.
#[test]
fn a_primary_whose_log_refuses_lets_its_mirror_take_over() {
    let disk = Mem::new();
    let (a, b) = pair(Start::new(Part::Primary, &[]).disk(&disk).config(empty), |a| Start::new(Part::Mirror, &[a]));
    let ids: BTreeSet<ItemId> = (0..20).map(|i| a.put(&format!("{i}"))).collect();
    wait("the mirror has the same", || same(&a, &b));
    disk.plan(|_, _| Fault::Fails);
    assert!(a.store().put(Text("no room".into())).is_err());
    wait("the mirror serves", || b.stand() == Stand::Serving && a.stand() == Stand::Mirror);
    assert_eq!(b.live(), ids);
    let status = a.status();
    assert_eq!((status.log_accepts, status.counters.stepped_down), (false, 1));
}

/// A full disk: what does not fit fails, and is taken back. Nothing is wrong with the file, and no work can be taken in. The mirror has
/// room, and takes over. Small writes still fit, and change nothing about that.
#[test]
fn a_primary_whose_disk_is_full_lets_its_mirror_take_over() {
    let disk = Mem::new();
    let (a, b) = pair(Start::new(Part::Primary, &[]).disk(&disk).config(empty), |a| Start::new(Part::Mirror, &[a]));
    let ids: BTreeSet<ItemId> = (0..20).map(|i| a.put(&format!("{i}"))).collect();
    wait("the mirror has the same", || same(&a, &b));
    disk.full(Some(200));
    let large = || Text("x".repeat(1_000));
    assert!(a.store().put(large()).is_err());
    wait("the mirror serves", || {
        let _ = a.store().put(large());
        b.stand() == Stand::Serving && a.stand() == Stand::Mirror
    });
    assert_eq!((b.live(), a.status().log_accepts, a.status().counters.stepped_down), (ids, false, 1));
    b.store().put(large()).unwrap();
    // room again: it says so without anybody trying to write
    disk.full(None);
    wait("its log accepts again", || a.status().log_accepts);
    wait("and it has what came meanwhile", || same(&a, &b));
}

/// Both disks are full. The role moves once at most, as the mirror has not tried yet, and not to and fro.
#[test]
fn two_full_disks_do_not_pass_the_role_to_and_fro() {
    let (one, two) = (Mem::new(), Mem::new());
    let (a, b) = pair(Start::new(Part::Primary, &[]).disk(&one).config(empty), |a| Start::new(Part::Mirror, &[a]).disk(&two));
    a.put("one");
    wait("the mirror has the same", || same(&a, &b));
    one.full(Some(200));
    two.full(Some(200));
    let begun = Instant::now();
    while begun.elapsed() < 30 * LOOK {
        for store in [a.store(), b.store()] {
            let _ = store.put(Text("x".repeat(1_000)));
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let moved = a.status().counters.stepped_down + b.status().counters.stepped_down;
    assert!(moved <= 1, "{moved} times");
    assert_eq!([&a, &b].iter().filter(|n| n.stand() == Stand::Serving).count(), 1);
}

// ── one clock is wrong: past twice the drift bound a node does not take what another writes, and the two see each other one way only ──

const HOUR: i64 = 3_600_000;

/// In the end, and for twenty looks from then, one of `all` serves, which is `who` if that is said, and the rest mirror it; and a node without a store finds it.
fn one_serves(what: &str, who: Option<&NodeId>, all: &[&One], caller: &One) -> NodeId {
    let serving = || all.iter().filter(|n| n.stand() == Stand::Serving).map(|n| n.id.clone()).collect::<Vec<_>>();
    let settled = || serving().len() == 1 && all.iter().filter(|n| n.stand() == Stand::Mirror).count() == all.len() - 1;
    let took = wait(what, || settled() && who.is_none_or(|who| serving() == std::slice::from_ref(who)));
    let who = serving().remove(0);
    for _ in 0..20 {
        assert_eq!(serving(), std::slice::from_ref(&who), "{what}");
        std::thread::sleep(LOOK);
    }
    assert!(all.iter().all(|n| !n.status().blind));
    let found = wait(&format!("a caller is there: {what}"), || caller.finds() == Some(who.clone()));
    eprintln!("{what}: settled after {took:?}, found after {found:?}");
    assert!(found < Duration::from_secs(5), "{what}: {found:?}");
    who
}

/// One clock is an hour ahead, or a day: the store beside it serves, and the one that is ahead says which clock to look at.
#[test]
fn a_clock_far_ahead_makes_nobody_blind() {
    for ahead_ms in [HOUR, 24 * HOUR] {
        let (x, y, z) = (id(), id(), id());
        let a = One::start(&x, Start { ahead_ms, ..Start::new(Part::Auto, &[&y]) });
        let b = One::start(&y, Start::new(Part::Auto, &[&x]));
        let c = One::start(&z, Start::new(Part::Auto, &[&x, &y]).caller());
        one_serves("the right one", Some(&y), &[&a, &b], &c);
        let (of, by) = a.status().ahead_of.expect("it says so");
        assert!(of == y && by > ahead_ms as u64 / 2 && b.status().ahead_of.is_none());
        assert!(a.shop.warned.lock().unwrap().iter().any(|w| matches!(w, Warning::ClockAhead { of, .. } if *of == y)));
    }
}

/// One clock is an hour behind: that store serves, since it alone cannot see the other. Callers whose clock is right do not find it fresh, and ask it.
#[test]
fn a_store_whose_clock_is_behind_serves_and_is_found() {
    let (x, y, z) = (id(), id(), id());
    let a = One::start(&x, Start::new(Part::Auto, &[&y]));
    let b = One::start(&y, Start { ahead_ms: -HOUR, ..Start::new(Part::Auto, &[&x]) });
    let mut c = One::start(&z, Start::new(Part::Auto, &[&x, &y]).caller());
    one_serves("the one that is behind", Some(&y), &[&a, &b], &c);
    assert!(who_serves(&c.agent, "shop", "orders").is_none(), "by the clock nobody does");
    assert!(c.caller.went_by_renewal());
    // it dies: what it wrote last still lies there, and nobody is sent to it
    let mut b = b;
    b.kill();
    wait("the other serves", || a.stand() == Stand::Serving);
    wait("and is found", || c.finds() == Some(x.clone()));
    c.kill();
}

/// A configured primary comes back with a clock that is an hour ahead, and its mirror is started again too. The primary leaves the role to it and
/// tells it so, and the mirror serves, with every item.
#[test]
fn a_primary_that_comes_back_ahead_leaves_the_role_to_its_mirror() {
    let (disk, mirror_disk) = (Mem::new(), Mem::new());
    let on = mirror_disk.clone();
    let (mut a, mut b) = pair(Start::new(Part::Primary, &[]).disk(&disk).config(empty), move |a| Start::new(Part::Mirror, &[a]).disk(&on));
    let ids: BTreeSet<ItemId> = (0..50).map(|i| a.put(&format!("{i}"))).collect();
    wait("the mirror has them", || b.live() == ids);
    let (left, mirror_left) = (disk.after_a_kill(), mirror_disk.after_a_kill());
    a.kill();
    b.kill();
    let (x, y) = (a.id.clone(), b.id.clone());
    let a = One::start(&x, Start { ahead_ms: HOUR, ..Start::new(Part::Primary, &[&y]).disk(&left) });
    let b = One::start(&y, Start::new(Part::Mirror, &[&x]).disk(&mirror_left));
    let c = One::start(&id(), Start::new(Part::Auto, &[&x, &y]).caller());
    one_serves("the mirror", Some(&y), &[&a, &b], &c);
    assert_eq!((a.live(), b.live()), (ids.clone(), ids));
}

/// What a store's node has, next to its clock: `[tls]` with the fleet's certificates, and an HTTP port, as one that serves a companion's gateway.
#[cfg(feature = "gateway")]
fn on_a_node_with(certs: Option<std::path::PathBuf>, port: bool, start: Start) -> Start {
    let node = move |config: &mut GossipConfig| {
        #[cfg(feature = "tls")]
        if let Some(certs) = &certs {
            let mut tls = crate::TlsConfig::default();
            tls.auto_cert_dir = certs.clone();
            config.tls = Some(tls);
        }
        #[cfg(not(feature = "tls"))]
        let _ = &certs;
        if port {
            config.http_port = Some(crate::test_util::alloc_port());
        }
    };
    Start { node: Box::new(node), ..start }
}

/// A place for the certificates of one scene, if it has any.
#[cfg(feature = "gateway")]
fn certs_for(scene: &str, tls: bool) -> Option<std::path::PathBuf> {
    let dir = std::env::temp_dir().join(format!("ledger-apart-{scene}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    (tls && cfg!(feature = "tls")).then_some(dir)
}

/// **Where two stores an hour apart can hand over, and where not** (`docs/operations/companions.md`, "When a clock is wrong"). A store with items serves, and an empty one
/// joins it. Under `[tls]`, or from a node with an HTTP port, a call says when it was made and by whom, and the other store refuses it: beside a slow store both serve, and a fast one is no copy. In each the one that is ahead
/// says so, and a caller finds the one that has the items or has been given them.
#[cfg(feature = "gateway")]
fn stores_an_hour_apart(tls: bool, port: bool, hands_over: bool) {
    for off in [-HOUR, HOUR] {
        let what = format!("{off} ms, tls {tls}, port {port}");
        let certs = certs_for(&format!("joins-{tls}-{port}-{off}"), tls);
        let on = |start: Start| on_a_node_with(certs.clone(), port, start);
        let (x, y, z) = (id(), id(), id());
        let a = One::start(&x, on(Start::new(Part::Auto, &[])));
        wait("it serves alone", || a.stand() == Stand::Serving);
        let ids: BTreeSet<ItemId> = (0..500).map(|i| a.put(&format!("{i}"))).collect();
        let b = One::start(&y, on(Start { ahead_ms: off, ..Start::new(Part::Auto, &[&x]) }));
        let c = One::start(&z, on(Start::new(Part::Auto, &[&x, &y]).caller()));
        let (behind, ahead) = if off < 0 { (&b, &a) } else { (&a, &b) };
        if hands_over {
            one_serves(&what, Some(&behind.id), &[&a, &b], &c);
            wait("both hold everything", || a.live() == ids && b.live() == ids);
            let more = behind.put("one more");
            wait("the other hears of it", || ahead.live().contains(&more));
        } else {
            let stands = if off < 0 { [Stand::Serving, Stand::Serving] } else { [Stand::Serving, Stand::Mirror] };
            wait(&format!("the two stand so: {what}"), || [a.stand(), b.stand()] == stands && ahead.status().ahead_of.is_some());
            wait("the one that is behind refuses the other's calls for their date", || behind.agent.task_ctx.caller_refusals.to_json().get("stale").is_some());
            for _ in 0..20 {
                assert_eq!([a.stand(), b.stand()], stands, "{what}");
                assert!(a.live() == ids && b.live().is_empty(), "{what}");
                std::thread::sleep(LOOK);
            }
            wait("a caller finds the one with the items", || c.finds() == Some(x.clone()));
            eprintln!("{what}: refused by a {}, by b {}", a.agent.task_ctx.caller_refusals.to_json(), b.agent.task_ctx.caller_refusals.to_json());
        }
        assert!(ahead.status().ahead_of.is_some_and(|(of, _)| of == behind.id) && behind.status().ahead_of.is_none(), "{what}");
        assert!(ahead.shop.warned.lock().unwrap().iter().any(|w| matches!(w, Warning::ClockAhead { .. })), "{what}");
        if let Some(certs) = certs {
            let _ = std::fs::remove_dir_all(certs);
        }
    }
}

#[cfg(all(feature = "gateway", feature = "tls"))]
#[test]
fn stores_an_hour_apart_under_tls_do_not_hand_over() {
    stores_an_hour_apart(true, false, false);
}

#[cfg(feature = "gateway")]
#[test]
fn stores_an_hour_apart_on_plain_nodes_keep_every_item_and_one_serves() {
    stores_an_hour_apart(false, false, true);
}

#[cfg(feature = "gateway")]
#[test]
fn stores_an_hour_apart_on_nodes_with_an_http_port_do_not_hand_over() {
    stores_an_hour_apart(false, true, false);
}

#[cfg(all(feature = "gateway", feature = "tls"))]
#[test]
fn stores_an_hour_apart_under_tls_with_an_http_port_do_not_hand_over() {
    stores_an_hour_apart(true, true, false);
}

/// Two stores with logs that both served, since one clock was wrong, become one when that clock is right and its node has been started again. Each item that either took
/// is there, and what one of the two finished is done in both, though the other had handed it out as well.
#[cfg(feature = "gateway")]
fn two_that_both_served_become_one(tls: bool, off: i64) {
    let what = format!("{off} ms, tls {tls}");
    let certs = certs_for(&format!("again-{tls}-{off}"), tls);
    let on = |start: Start| on_a_node_with(certs.clone(), true, start);
    let (x, y, z) = (id(), id(), id());
    let (disk, other_disk) = (Mem::new(), Mem::new());
    let mut a = One::start(&x, on(Start::new(Part::Auto, &[]).disk(&disk)));
    wait("the first serves", || a.stand() == Stand::Serving);
    let mut b = One::start(&y, on(Start::new(Part::Auto, &[&x]).disk(&other_disk)));
    let both: Vec<ItemId> = (0..20).map(|i| a.put(&format!("{i}"))).collect();
    wait("the second has them", || b.stand() == Stand::Mirror && b.live().len() == both.len());
    // both are started again, and the clock of one is wrong now. The one that is behind does not see the other, and serves beside it or alone
    let (left, other_left) = (disk.after_a_kill(), other_disk.after_a_kill());
    a.kill();
    b.kill();
    let a = One::start(&x, on(Start::new(Part::Auto, &[&y]).disk(&left)));
    wait("the right one serves", || a.stand() == Stand::Serving);
    let mut b = One::start(&y, on(Start { ahead_ms: off, ..Start::new(Part::Auto, &[&x]).disk(&other_left) }));
    let mut all: BTreeSet<ItemId> = both.iter().copied().collect();
    if off < 0 {
        wait(&format!("both serve: {what}"), || a.stand() == Stand::Serving && b.stand() == Stand::Serving);
        let (one, same) = (a.take(600_000).unwrap(), b.take(600_000).unwrap());
        assert_eq!(one.id, same.id, "handed out twice");
        a.store().finish(one).unwrap();
        all.remove(&one.id);
        all.insert(b.put("only there"));
    } else {
        wait(&format!("the fast one mirrors: {what}"), || b.stand() == Stand::Mirror && b.status().ahead_of.is_some());
    }
    all.insert(a.put("only here"));
    std::thread::sleep(LOOK * 20);
    assert!(a.live() != b.live(), "neither has heard of the other's: {what}");
    let again = other_left.after_a_kill();
    b.kill();
    let b = One::start(&y, on(Start::new(Part::Auto, &[&x]).disk(&again)));
    let c = One::start(&z, on(Start::new(Part::Auto, &[&x, &y]).caller()));
    one_serves(&format!("the clock is right again: {what}"), None, &[&a, &b], &c);
    wait(&format!("both hold the items of both: {what}"), || a.live() == all && b.live() == all);
    if let Some(certs) = certs {
        let _ = std::fs::remove_dir_all(certs);
    }
}

#[cfg(feature = "gateway")]
#[test]
fn two_that_both_served_become_one_once_the_clock_is_right() {
    for off in [-HOUR, HOUR] {
        two_that_both_served_become_one(false, off);
    }
}

#[cfg(all(feature = "gateway", feature = "tls"))]
#[test]
fn two_that_both_served_under_tls_become_one_once_the_clock_is_right() {
    for off in [-HOUR, HOUR] {
        two_that_both_served_become_one(true, off);
    }
}

/// Where the clocks agree a caller goes by them alone, from the first time that somebody serves, and through a change of the one that does.
#[test]
fn a_caller_whose_clock_agrees_never_goes_by_renewal() {
    let (mut a, b) = pair(Start::new(Part::Auto, &[]), |a| Start::new(Part::Auto, &[a]));
    let c = One::start(&id(), Start::new(Part::Auto, &[&a.id, &b.id]).caller());
    wait("it finds the first", || c.finds() == Some(a.id.clone()));
    let store = a.driver.take().unwrap();
    a.runtime.as_ref().unwrap().block_on(store.stop());
    wait("it finds the other", || c.finds() == Some(b.id.clone()));
    assert!(!c.caller.went_by_renewal());
}

/// Two are ahead together: the third serves, and one of the two when that one is gone.
#[test]
fn of_two_that_are_ahead_neither_serves_until_the_third_is_gone() {
    let (x, y, z, w) = (id(), id(), id(), id());
    let a = One::start(&x, Start { ahead_ms: HOUR, ..Start::new(Part::Auto, &[&y, &z]) });
    let b = One::start(&y, Start { ahead_ms: HOUR, ..Start::new(Part::Auto, &[&x, &z]) });
    let mut c = One::start(&z, Start::new(Part::Auto, &[&x, &y]));
    let d = One::start(&w, Start { ahead_ms: HOUR, ..Start::new(Part::Auto, &[&x, &y, &z]).caller() });
    one_serves("the third", Some(&z), &[&a, &b, &c], &d);
    c.kill();
    wait("one of the two", || [&a, &b].iter().any(|n| n.stand() == Stand::Serving));
    one_serves("one of the two, and it stays", None, &[&a, &b], &d);
}

/// The one that is ahead alone holds the items, some out with a worker. An empty one comes that cannot see it: that one serves in the end, with every item.
#[test]
fn a_store_that_is_ahead_gives_all_it_holds_to_an_empty_one() {
    for part in [Part::Auto, Part::Mirror] {
        let (x, y, z) = (id(), id(), id());
        let a = One::start(&x, Start { ahead_ms: HOUR, ..Start::new(Part::Auto, &[]) });
        wait("it serves alone", || a.stand() == Stand::Serving);
        let ids: BTreeSet<ItemId> = (0..2_000).map(|i| a.put(&format!("{i}"))).collect();
        let out = a.take(600_000).unwrap();
        let b = One::start(&y, Start::new(part, &[&x]));
        let c = One::start(&z, Start::new(Part::Auto, &[&x, &y]).caller());
        one_serves("the one that was empty", Some(&y), &[&a, &b], &c);
        assert_eq!(b.live(), ids, "nothing is lost");
        assert_eq!(a.live(), ids);
        assert_ne!(b.take(1_000).unwrap().id, out.id, "what is out with a worker is not given to another");
    }
}

/// A node without a store that plays one: it says what it is told to, and hands the test what it is asked.
struct Played {
    id: NodeId,
    runtime: Runtime,
    agent: Arc<GossipAgent>,
    asked: std::sync::mpsc::Receiver<crate::RpcRequest>,
    claim: Claim,
}

impl Played {
    fn start(claim: Claim, peers: &[&NodeId]) -> Played {
        let id = id();
        let runtime = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
        let mut config = GossipConfig::default();
        config.bind_address = "127.0.0.1".into();
        config.bind_port = id.to_socket_addr().port();
        config.bootstrap_peers = peers.iter().map(|p| (*p).clone()).collect();
        config.reconnect_backoff_secs = 1;
        let agent = Arc::new(GossipAgent::new(id.clone(), config));
        let (tell, asked) = std::sync::mpsc::channel();
        let a = Arc::clone(&agent);
        runtime.block_on(async move {
            a.start().await.unwrap();
            let mut requests = a.service().rpc_rx("shop.orders.store");
            tokio::spawn(async move {
                while let Some(request) = requests.recv().await {
                    let _ = tell.send(request);
                }
            });
        });
        Played { id, runtime, agent, asked, claim }
    }

    fn advertise(&self) {
        let entry = crate::capability::CapEntry { capability: self.claim.to_capability("shop", "orders"), refresh_interval_ms: 60_000 };
        let key = format!("cap/{}/shop/{}", self.id, advert::name_of("orders", self.claim.term));
        let _in = self.runtime.enter();
        let _ = self.agent.kv().set(key, entry.encode());
    }

    /// Tell `to` what this one is.
    fn tell(&self, to: &NodeId) {
        let message = wire::request::<Text>(&Request::State { claim: self.claim.clone(), list: false }).unwrap();
        let (agent, to) = (Arc::clone(&self.agent), to.clone());
        self.runtime.spawn(async move { agent.service().rpc_call(to, "shop.orders.store", message, Duration::from_secs(5)).await });
    }

    /// The next question what this one is, in less than half a look of the store that asks.
    fn is_asked(&self, what: &str) -> crate::RpcRequest {
        let by = Instant::now() + RARE / 2;
        loop {
            let request = self.asked.recv_timeout(by.saturating_duration_since(Instant::now())).unwrap_or_else(|_| panic!("not before the next regular look: {what}"));
            if let Some(Request::State { .. }) = wire::read_request::<Text>(&request.payload()) {
                return request;
            }
        }
    }

    fn answer(&self, request: &crate::RpcRequest) {
        let reply = wire::reply::<Text>(&Reply::State { claim: self.claim.clone(), list: None }).unwrap();
        self.agent.service().rpc_respond(request, reply);
    }
}

/// Between two regular looks there is time for everything else.
const RARE: Duration = Duration::from_secs(20);

/// A store with a history that fills beside a played mirror, which has ended its pass: the last question to that one is out.
fn asks_for_the_last_yes() -> (One, Played, crate::RpcRequest) {
    let disk = Mem::new();
    try_open(&disk).unwrap().0.put(Text("kept".into())).unwrap();
    let holds = Claim { stand: Stand::Mirror, term: Some(Term::for_test(1_000, None, 1)), accepts: true, empty: false, held: 1, whole: true, ..Claim::opening(false) };
    let mut mirror = Played::start(holds, &[]);
    mirror.advertise();
    let start = Start::new(Part::Primary, &[&mirror.id]).disk(&disk.after_a_kill()).config(|c| c.look = RARE);
    let a = One::start(&id(), Start { after: Some(mirror.id.clone()), ..start });
    // as a mirror does, this one learns from the advertisement that the store fills
    wait("it fills", || a.sees(&a.id).is_some_and(|c| c.stand == Stand::Filling));
    (mirror.claim.follows, mirror.claim.ended) = (Some(a.id.clone()), Some(a.store().read(|_, ids| ids.term())));
    mirror.advertise();
    wait("it is seen", || a.sees(&mirror.id).is_some_and(|c| c.ended.is_some()));
    // what it was asked before is no last question: the store may have asked as it began to fill
    while let Ok(earlier) = mirror.asked.recv_timeout(LOOK) {
        mirror.answer(&earlier);
    }
    mirror.tell(&a.id);
    let last = mirror.is_asked("whether it is still so");
    (a, mirror, last)
}

/// The machine asks for a look as the last yes comes, and the driver looks then, and not when the next look is due.
#[test]
fn a_store_that_fills_opens_at_the_last_yes_and_not_at_the_next_regular_look() {
    let (a, mirror, last) = asks_for_the_last_yes();
    assert_eq!(a.stand(), Stand::Filling);
    let begun = Instant::now();
    mirror.answer(&last);
    wait("it serves", || a.stand() == Stand::Serving);
    assert!(begun.elapsed() < RARE / 2, "{:?}", begun.elapsed());
}

/// As the last yes comes, a message lies there unread: another serves, which this node sees no advertisement of. It reads that first, and follows.
#[test]
fn what_lies_unread_is_read_before_a_store_opens() {
    let (a, mirror, last) = asks_for_the_last_yes();
    let serves = Claim { stand: Stand::Serving, term: Some(Term::for_test(2_000, None, 2)), accepts: true, whole: true, ..Claim::opening(false) };
    let other = Played::start(serves, &[&a.id]);
    wait("they have met", || !other.agent.peers().is_empty());
    let held = a.driver.as_ref().unwrap().hold();
    other.tell(&a.id);
    std::thread::sleep(Duration::from_millis(500));
    mirror.answer(&last);
    std::thread::sleep(Duration::from_millis(500));
    drop(held);
    wait("it follows the other", || a.status().follows == Some(other.id.clone()));
    assert!(!a.shop.doors.lock().unwrap().contains(&Doors::Open), "it opened beside one that serves");
}

/// A stop is not a death: what was accepted last goes to the mirror first, and the advertisement is withdrawn.
#[test]
fn a_store_that_stops_sends_what_its_mirror_lacks_and_withdraws() {
    let (mut a, b) = pair(Start::new(Part::Primary, &[]).config(empty), |a| Start::new(Part::Mirror, &[a]));
    let ids: BTreeSet<ItemId> = (0..5_000).map(|i| a.put(&format!("{i}"))).collect();
    let store = Arc::clone(a.store());
    let driver = a.driver.take().unwrap();
    a.runtime.as_ref().unwrap().block_on(driver.stop());
    assert!(matches!(store.put(Text("late".into())), Err(StoreError::Shut { .. })));
    assert_eq!(b.live(), ids, "all of it is there when the stop returns");
    wait("the advertisement is gone", || b.sees(&a.id).is_none());
    wait("the mirror serves", || b.stand() == Stand::Serving);
}

/// The mirror is asked to serve, and does so in much less than a look, with what is out with a worker.
#[test]
fn a_store_that_stops_hands_the_role_over_at_once() {
    let (mut a, b) = pair(Start::new(Part::Primary, &[]).config(slow_empty), |a| Start::new(Part::Mirror, &[a]).config(slow));
    let ids: BTreeSet<ItemId> = (0..50).map(|i| a.put(&format!("{i}"))).collect();
    let out = a.take(60_000).unwrap();
    let driver = a.driver.take().unwrap();
    a.runtime.as_ref().unwrap().block_on(driver.stop());
    let took = wait("the mirror serves", || b.stand() == Stand::Serving);
    assert!(took < Duration::from_secs(1), "a look is 3 s, and it took {took:?}");
    assert_eq!(b.live(), ids);
    let next: Vec<ItemRef> = std::iter::from_fn(|| b.take(60_000)).collect();
    assert!(next.len() == 49 && !next.contains(&out), "it is still out with its worker");
    b.store().finish(out).unwrap();
}

/// A put is on its way to a slow disk when the store stops. The caller is told that it is accepted, so the mirror gets it.
#[test]
fn a_store_that_stops_waits_for_a_write_under_way() {
    let disk = Mem::new();
    let (mut a, b) = pair(Start::new(Part::Primary, &[]).disk(&disk).config(empty), |a| Start::new(Part::Mirror, &[a]));
    let (go, wait_for) = std::sync::mpsc::channel::<()>();
    let (wrote, writes) = std::sync::mpsc::channel();
    let gate = Mutex::new((wait_for, wrote));
    disk.hook(move |what| {
        if what.starts_with("write") {
            let gate = gate.lock().unwrap();
            let _ = gate.1.send(());
            let _ = gate.0.recv_timeout(Duration::from_millis(700));
        }
    });
    let store = Arc::clone(a.store());
    let put = std::thread::spawn(move || store.put(Text("just before".into())).unwrap().at.id);
    writes.recv_timeout(Duration::from_secs(5)).unwrap();
    let driver = a.driver.take().unwrap();
    a.runtime.as_ref().unwrap().block_on(driver.stop());
    drop(go);
    assert!(b.live().contains(&put.join().unwrap()));
    // and what was accepted is on the disk
    let (store, _) = try_open(&disk.after_power_loss(Left::Nothing)).unwrap();
    assert_eq!(store.read(|l, _| l.live_len()), 1);
}

/// Changes and changes of state do not wait for the next look.
#[test]
fn what_happens_is_told_at_once_and_not_at_the_next_look() {
    let at_once = Duration::from_millis(1_500); // a look is 3 s
    let a = One::start(&id(), Start::new(Part::Primary, &[]).config(slow_empty));
    wait("it serves", || a.stand() == Stand::Serving);
    assert!(wait("and says so", || a.sees(&a.id).is_some_and(|c| c.stand == Stand::Serving)) < at_once);
    let b = One::start(&id(), Start::new(Part::Mirror, &[&a.id]).config(slow));
    wait("the other has compared", || a.sees(&b.id).is_some_and(|c| c.ended.is_some()));
    for i in 0..3 {
        let item = a.put(&format!("{i}"));
        assert!(wait("the mirror has it", || b.live().contains(&item)) < at_once);
        let at = a.take(60_000).unwrap();
        a.store().finish(at).unwrap();
        assert!(wait("and hears that it is done", || !b.live().contains(&item)) < at_once);
    }
}

/// A configured primary with a history looks when it hears another node, and when two seconds are over, not at the next look.
#[test]
fn the_first_hearing_ends_when_somebody_is_heard_or_after_two_seconds() {
    let rare = |c: &mut DriverConfig| c.look = Duration::from_secs(20);
    let held = || {
        let disk = Mem::new();
        try_open(&disk).unwrap().0.put(Text("kept".into())).unwrap();
        disk.after_a_kill()
    };
    // nobody answers at the address it was given
    let begun = Instant::now();
    let a = One::start(&id(), Start::new(Part::Primary, &[&id()]).disk(&held()).config(rare));
    wait("it serves", || a.stand() == Stand::Serving);
    let took = begun.elapsed();
    assert!(took >= Duration::from_secs(2) && took < Duration::from_secs(5), "{took:?}");
    // a node of another store is there
    let other = One::start(&id(), Start::new(Part::Primary, &[]).config(|c| {
        c.name = "returns".into();
        empty(c);
    }));
    wait("the other serves", || other.stand() == Stand::Serving);
    let b = One::start(&id(), Start::new(Part::Primary, &[&other.id]).disk(&held()).config(rare));
    let since = b.status().since_ms;
    wait("it serves", || b.stand() == Stand::Serving);
    let took = b.status().since_ms - since;
    assert!(took < 1_900, "it was heard: {took} ms");
}

/// An earlier life of the node, with a clock that was three minutes ahead, left its advertisement at a peer. It stands in nobody's way.
#[test]
fn the_advertisement_of_an_earlier_life_with_a_clock_ahead_blinds_nobody() {
    let (x, y) = (id(), id());
    let b = One::start(&y, Start::new(Part::Mirror, &[&x]).config(slow));
    let mut a = One::start(&x, Start { ahead_ms: 180_000, ..Start::new(Part::Primary, &[&y]).config(slow_empty) });
    wait("the mirror follows it", || b.status().follows == Some(x.clone()));
    a.kill();
    let a = One::start(&x, Start::new(Part::Primary, &[&y]).config(slow));
    wait("it serves in its new life", || a.stand() == Stand::Serving && b.status().follows == Some(x.clone()));
    let term = a.store().read(|_, ids| ids.term());
    wait("the mirror sees that life", || b.adverts().iter().any(|(n, c, _)| *n == x && c.term == Some(term)));
    assert!(!a.status().blind);
}

/// The node is shut down and nobody stops the store. The log's upkeep ends with the node, and syncs before it does.
#[test]
fn the_log_is_synced_when_only_the_node_is_shut_down() {
    let disk = Mem::new();
    let a = One::start(&id(), Start::new(Part::Primary, &[]).disk(&disk).config(empty));
    wait("it serves", || a.stand() == Stand::Serving);
    let ids: BTreeSet<ItemId> = (0..20).map(|i| a.put(&format!("{i}"))).collect();
    a.runtime.as_ref().unwrap().block_on(a.agent.shutdown());
    let on_the_disk = || try_open(&disk.after_power_loss(Left::Nothing)).unwrap().0.read(|l, _| l.live().map(|(t, _)| t.at.id).collect::<BTreeSet<ItemId>>());
    wait("it is on the disk", || on_the_disk() == ids);
}

/// A task that is gone leaves no open door.
#[test]
fn a_store_that_nobody_drives_does_not_serve() {
    let a = One::start(&id(), Start::new(Part::Primary, &[]).config(empty));
    wait("it serves", || a.stand() == Stand::Serving);
    let store = Arc::clone(a.store());
    let mut a = a;
    drop(a.driver.take());
    wait("the doors are shut", || matches!(store.put(Text("x".into())), Err(StoreError::Shut { .. })));
}

#[test]
fn only_a_store_that_serves_counts_as_a_single_writer() {
    let claim = |stand| Claim { stand, ..Claim::opening(false) }.to_capability("tuple", "orders");
    assert!(advert::serves(&claim(Stand::Serving)));
    assert!([Stand::Opening, Stand::Candidate, Stand::Filling, Stand::Mirror].into_iter().all(|s| !advert::serves(&claim(s))));
}

// ── its names ──

/// What an earlier life said, read back from the node's own log, is removed as the store starts.
#[test]
fn what_an_earlier_life_said_is_gone_when_the_store_starts() {
    let a = One::start(&id(), Start::new(Part::Primary, &[]).config(empty));
    wait("it serves", || a.stand() == Stand::Serving);
    let ctx = Arc::clone(&a.agent.task_ctx);
    let early = Claim { term: Some(Term::for_test(1, None, 1)), ..a.sees(&a.id).unwrap() };
    let entry = crate::capability::CapEntry { capability: early.to_capability("shop", "returns"), refresh_interval_ms: 60_000 };
    let key = format!("cap/{}/shop/{}", a.id, advert::name_of("returns", early.term));
    assert!(mycelium_core::ops::kv_set(&ctx.core, key.into(), entry.encode()));
    let said = || crate::agent::capability_ops::entries_of(&ctx.kv_state, "shop", |n| advert::is_of("returns", n));
    assert_eq!(said().len(), 1);
    let mut config = DriverConfig::new("shop", "returns", Part::Primary);
    empty(&mut config);
    let (agent, shop) = (Arc::clone(&a.agent), Arc::clone(&a.shop) as Arc<dyn Companion<Text>>);
    let start = async move { StoreDriver::start_with(agent, config, shop, || Store::open("a", None)).await };
    let driver = a.runtime.as_ref().unwrap().block_on(start).unwrap();
    let term = driver.store().read(|_, ids| ids.term());
    wait("its own is there", || said().iter().any(|e| e.1.ends_with(&advert::name_of("returns", Some(term)))));
    assert_eq!(said().len(), 1, "and only that");
}

/// No client writes what says who serves: the handle refuses the name, as the gateway and a unit file do.
#[test]
fn a_client_cannot_advertise_the_state_of_a_store() {
    let a = One::start(&id(), Start::new(Part::Primary, &[]).config(empty));
    let _in = a.runtime.as_ref().unwrap().enter();
    let handle = a.agent.capabilities();
    let _refused = handle.advertise_capability(crate::capability::Capability::new("shop", "theirs.store"), Duration::from_secs(10));
    let _taken = handle.advertise_capability(crate::capability::Capability::new("shop", "theirs"), Duration::from_secs(10));
    let names = || crate::agent::capability_ops::entries_of(&a.agent.task_ctx.kv_state, "shop", |n| n.starts_with("theirs")).into_iter().map(|e| e.1.to_string()).collect::<Vec<_>>();
    wait("the other one is there", || names().iter().any(|k| k.ends_with("/theirs")));
    assert!(!names().iter().any(|k| k.ends_with(".store")), "{:?}", names());
}

/// A node that dies leaves what it said at its peers, under the name of that life. Back again it removes that, once it has not been
/// written for as long as an advertisement counts; and its mirror, that saw the old one written many times, knows the new life at once.
#[test]
fn what_dead_lives_said_does_not_pile_up() {
    let y = id();
    let (mut a, mut b) = {
        let a = One::start(&id(), Start::new(Part::Primary, &[&y]).config(empty));
        wait("it serves", || a.stand() == Stand::Serving);
        let b = One::start(&y, Start::new(Part::Mirror, &[&a.id]));
        wait("the mirror has compared", || a.sees(&b.id).is_some_and(|c| c.ended.is_some()));
        (a, b)
    };
    std::thread::sleep(10 * LOOK);
    for _ in 0..3 {
        a.kill();
        a = One::start(&a.id.clone(), Start::new(Part::Primary, &[&y]));
        let term = a.store().read(|_, ids| ids.term());
        let took = wait("the mirror knows that life", || b.sees(&a.id).is_some_and(|c| c.term == Some(term)));
        assert!(took < 8 * LOOK, "{took:?}");
    }
    let of_a = |n: &One| n.adverts().iter().filter(|x| x.0 == a.id).count();
    wait("one is left at each", || of_a(&a) == 1 && of_a(&b) == 1);
    wait("one serves and the other has compared", || [&a, &b].iter().filter(|n| n.stand() == Stand::Serving).count() == 1 && same(&a, &b));
    // what another node said is not this one's to remove, however long ago
    b.kill();
    std::thread::sleep(10 * LOOK);
    assert_eq!(a.adverts().iter().filter(|x| x.0 == b.id).count(), 1);
}

/// A store of one name has one driver on a node. The second is refused by name, and when the first is gone it may start.
#[test]
fn a_second_driver_of_one_store_is_refused() {
    let mut a = One::start(&id(), Start::new(Part::Primary, &[]).config(empty));
    wait("it serves", || a.stand() == Stand::Serving);
    let second = |name: &str| {
        let mut config = DriverConfig::new("shop", name, Part::Primary);
        empty(&mut config);
        let (agent, shop) = (Arc::clone(&a.agent), Arc::clone(&a.shop) as Arc<dyn Companion<Text>>);
        a.runtime.as_ref().unwrap().block_on(async move { StoreDriver::start_with(agent, config, shop, || Store::open("a", None)).await })
    };
    let why = second("orders").err().expect("one runs already").to_string();
    assert!(why.contains("shop/orders") && why.contains("already"), "{why}");
    assert!(second("returns").is_ok(), "another name is another store");
    let first = a.driver.take().unwrap();
    a.runtime.as_ref().unwrap().block_on(first.stop());
    let mut config = DriverConfig::new("shop", "orders", Part::Primary);
    empty(&mut config);
    let (agent, shop) = (Arc::clone(&a.agent), Arc::clone(&a.shop) as Arc<dyn Companion<Text>>);
    let again = a.runtime.as_ref().unwrap().block_on(async move { StoreDriver::start_with(agent, config, shop, || Store::open("a", None)).await });
    assert!(again.is_ok(), "{:?}", again.err());
}

/// A policy on `{name}.store`, signed by an authority that the nodes list, says who may serve. A store of a node without the role is asked by
/// nobody and followed by nobody. What any member writes there changes nothing, whether a signed policy stands or none.
#[cfg(all(feature = "compliance", feature = "tls"))]
#[test]
fn a_policy_on_the_stores_name_says_who_may_serve() {
    use crate::test_util::{authority_line, policy_by};
    let certs = std::env::temp_dir().join(format!("ledger-policy-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&certs);
    let listed = |start: Start| {
        let certs = certs.clone();
        let node = move |config: &mut GossipConfig| {
            let mut tls = crate::TlsConfig::default();
            tls.auto_cert_dir = certs.clone();
            config.tls = Some(tls);
            config.capability_authorities = vec![authority_line(7)];
        };
        Start { node: Box::new(node), ..start }
    };
    let (a, b) = pair(listed(Start::new(Part::Auto, &[])), |a| listed(Start::new(Part::Auto, &[a])));
    let policy = |name: &str, roles: &[&str], ms: u64| {
        let _in = b.runtime.as_ref().unwrap().enter();
        let record = policy_by(7, b.agent.fleet_id().unwrap(), ("shop", name), roles, ms);
        assert!(b.agent.carry_standing_record(&record.to_text()).unwrap().in_force);
    };
    let asked = |n: &One| who_serves(&n.agent, "shop", "orders");
    let one_again = || (a.stand() == Stand::Serving) != (b.stand() == Stand::Serving) && asked(&a).is_some() && asked(&a) == asked(&b);
    wait("the mirror's node knows whom to ask", || asked(&b) == Some(a.id.clone()));
    // what any member may write, and no listed authority signed
    let junk = |name: &str| {
        let _in = b.runtime.as_ref().unwrap().enter();
        let key = format!("{}shop/{name}/x", mycelium_core::tls::standing::CAPABILITY_POLICY_PREFIX);
        assert!(b.agent.kv().set(key.clone(), bytes::Bytes::from_static(b"anything")));
        wait("it is there", || a.agent.kv().get(&key).is_some());
    };
    junk("orders.store");
    junk("orders.primary");
    for _ in 0..6 {
        std::thread::sleep(LOOK);
        assert_eq!((a.stand(), b.stand(), asked(&b)), (Stand::Serving, Stand::Mirror, Some(a.id.clone())), "no member shuts a store out");
    }
    assert!([&a, &b].iter().all(|n| n.shop.warned.lock().unwrap().iter().all(|w| !matches!(w, Warning::MayNotServe | Warning::OldPolicy { .. }))));
    // A listed authority signed this one, and dated it ahead: until then, or until it signs another, nobody may serve, and each serves its own callers
    let early = policy_by(7, b.agent.fleet_id().unwrap(), ("shop", "orders.store"), &[], mycelium_core::sim_seam::wall_now_ms() + 3_600_000);
    {
        let _in = b.runtime.as_ref().unwrap().enter();
        assert!(b.agent.kv().set(early.path(), early.encode()));
    }
    wait("each takes the role for itself", || asked(&a).is_none() && asked(&b).is_none() && a.stand() == Stand::Serving && b.stand() == Stand::Serving);
    policy("orders.store", &[], 500);
    wait("one again, by a policy in force", one_again);
    policy("orders.store", &["operator"], 1_000);
    wait("one that may not serve is not asked", || asked(&b).is_none());
    wait("nor followed", || b.stand() == Stand::Serving);
    assert!(!may_serve(&b.agent, "shop", "orders"));
    wait("each says so of itself", || [&a, &b].iter().all(|n| n.shop.warned.lock().unwrap().contains(&Warning::MayNotServe)));
    policy("orders.store", &[], 2_000);
    wait("one again", one_again);
    // one of 2.x, on a name that nobody advertises now
    policy("orders.primary", &["operator"], 1_000);
    let old = Warning::OldPolicy { on: "orders.primary".into() };
    wait("it is named", || [&a, &b].iter().all(|n| n.shop.warned.lock().unwrap().contains(&old)));
    assert!(asked(&b).is_some(), "and decides nothing");
    junk("orders.store");
    std::thread::sleep(6 * LOOK);
    wait("still one", one_again);
    let _ = std::fs::remove_dir_all(&certs);
}
