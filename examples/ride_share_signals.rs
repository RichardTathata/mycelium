//! **Ride share** — a pantry tells volunteer drivers what there is to fetch: all of them, some of them, or one.
//!
//! ```text
//! cargo run --example ride_share_signals
//! ```
//!
//! Four nodes, each with its own port: the pantry, and the drivers dana, eli and fay. Dana and eli drive in the north of the
//! town and have a van with a cool box; fay rides a cargo bike. The page that walks through the run is
//! `docs/examples/ride-share-signals.md`.
//!
//! The run panics if a driver hears what was not meant for them, if a pickup is called confirmed that nobody confirmed, or if
//! two messages about one order reach two drivers.

use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use mycelium::{AckResult, CapConstraint, CapFilter, CapValue, Capability, GossipAgent, GossipConfig, NodeId, Signal, SignalScope};
use tokio::sync::mpsc::Receiver;

#[path = "../tests/support/ports.rs"]
mod ports;

type Error = Box<dyn std::error::Error>;

/// News for drivers. Each driver listens to this kind.
const NEWS: &str = "ride/news";
/// A pickup that must be confirmed. Only dana's program answers it.
const CONFIRM: &str = "ride/confirm";
/// A message about one order.
const ORDER: &str = "ride/order";

struct Driver {
    name:   &'static str,
    agent:  Arc<GossipAgent>,
    news:   Receiver<Signal>,
    orders: Receiver<Signal>,
    /// The news so far. A message that came twice is here once.
    heard:  BTreeSet<String>,
}

impl Driver {
    /// Reads all that is waiting.
    fn read(&mut self) {
        while let Ok(signal) = self.news.try_recv() {
            self.heard.insert(String::from_utf8_lossy(&signal.payload).into_owned());
        }
    }
}

#[tokio::main]
async fn main() -> Result<(), Error> {
    let pantry_port = ports::alloc_port();
    let pantry = start(pantry_port, None).await?;

    // ANCHOR: listen
    let mut drivers = Vec::new();
    for name in ["dana", "eli", "fay"] {
        let agent = start(ports::alloc_port(), Some(pantry_port)).await?;
        let news = agent.mesh().signal_rx(NEWS); // listen first: nothing is kept for a late listener
        let orders = agent.mesh().signal_rx(ORDER);
        if name != "fay" {
            agent.mesh().join_group("north");
        }
        drivers.push(Driver { name, agent, news, orders, heard: BTreeSet::new() });
    }
    // ANCHOR_END: listen

    // ANCHOR: offer
    let _offers: Vec<_> = drivers
        .iter()
        .map(|d| {
            let offer = Capability::new("ride", "pickup").with("cool_box", CapValue::Bool(d.name != "fay"));
            d.agent.capabilities().advertise_capability(offer, Duration::from_secs(30))
        })
        .collect();
    // ANCHOR_END: offer

    // Dana's program answers what must be confirmed. Eli's does not listen to it.
    // ANCHOR: confirm
    let dana = Arc::clone(&drivers[0].agent);
    let mut to_confirm = dana.service().rpc_rx(CONFIRM);
    tokio::spawn(async move {
        while let Some(request) = to_confirm.recv().await {
            dana.service().rpc_respond(&request, Bytes::new());
        }
    });
    // ANCHOR_END: confirm

    until("every node knows the other three", || {
        pantry.peers().len() == 3 && drivers.iter().all(|d| d.agent.peers().len() == 3)
    })
    .await;
    until("the pantry sees three offers", || {
        pantry.capabilities().resolve(&CapFilter::new("ride", "pickup")).len() == 3
    })
    .await;
    println!("[ready] the pantry and three drivers know each other");

    // ── everyone, a group, one ──────────────────────────────────────────────────────────────────
    let fay = drivers[2].agent.node_id().clone();
    // ANCHOR: scopes
    tell(&pantry, SignalScope::Cluster, "the pantry is open", &mut drivers, &["dana", "eli", "fay"]).await;
    tell(&pantry, SignalScope::Group("north".into()), "six crates at the north market", &mut drivers, &["dana", "eli"]).await;
    tell(&pantry, SignalScope::Individual(fay), "a small box round the corner", &mut drivers, &["fay"]).await;
    // ANCHOR_END: scopes

    // ANCHOR: heard
    tokio::time::sleep(Duration::from_millis(500)).await; // time for a message that should not come
    for (driver, expected) in drivers.iter_mut().zip([
        ["six crates at the north market", "the pantry is open"],
        ["six crates at the north market", "the pantry is open"],
        ["a small box round the corner", "the pantry is open"],
    ]) {
        driver.read();
        let heard: Vec<&str> = driver.heard.iter().map(String::as_str).collect();
        println!("[{}] heard: {}", driver.name, heard.join(" · "));
        assert_eq!(heard, expected, "{} hears what is meant for them, and nothing else", driver.name);
    }
    // ANCHOR_END: heard

    // ── a confirmation ──────────────────────────────────────────────────────────────────────────
    // ANCHOR: reliable
    let mut answers = Vec::new();
    for (driver, patience) in drivers[..2].iter().zip([10, 2]) {
        let to = driver.agent.node_id().clone();
        let answer = pantry.service().emit_reliable(to, CONFIRM, "ten crates of milk, before noon", Duration::from_secs(patience)).await;
        println!("[pantry] {}: {}", driver.name, match answer {
            AckResult::Acknowledged => "confirmed",
            _ => "no answer, so nobody knows",
        });
        answers.push(answer);
    }
    assert!(matches!(answers[0], AckResult::Acknowledged), "dana's program answers");
    assert!(matches!(answers[1], AckResult::Timeout), "nobody answers on eli's node, and that is not a yes");
    // ANCHOR_END: reliable

    // ── the same order, the same driver ─────────────────────────────────────────────────────────
    // ANCHOR: sharded
    let with_cool_box = CapFilter::new("ride", "pickup").with("cool_box", CapConstraint::Eq(CapValue::Bool(true)));
    let first = pantry.service().emit_sharded(ORDER, "order-17", &with_cool_box, "fetch 4 crates").await?;
    let second = pantry.service().emit_sharded(ORDER, "order-17", &with_cool_box, "make that 5 crates").await?;
    assert_eq!(first, second, "one order stays with one driver");
    // ANCHOR_END: sharded
    for driver in &mut drivers {
        let expected: &[&str] = if *driver.agent.node_id() == first { &["fetch 4 crates", "make that 5 crates"] } else { &[] };
        let heard = everything(&mut driver.orders, expected.len()).await;
        assert_eq!(heard, expected, "both messages about the order reach its driver, and nobody else");
        if !expected.is_empty() {
            assert_ne!(driver.name, "fay", "a driver without a cool box is not chosen");
            println!("[pantry] order-17: both messages went to the same driver, who has a cool box");
        }
    }

    for driver in &drivers {
        driver.agent.shutdown().await;
    }
    pantry.shutdown().await;
    println!("All assertions passed: everybody heard what was meant for them, and a silence was not taken for a yes.");
    Ok(())
}

// ANCHOR: tell
/// Sends one message and lets everybody read it before the next. A node that has messages waiting turns some down, and the
/// sender is not told. So this asks the drivers, who are all in this program, and sends again if one has not heard.
async fn tell(pantry: &GossipAgent, scope: SignalScope, message: &'static str, drivers: &mut [Driver], to: &[&str]) {
    for _ in 0..10 {
        let _ = pantry.mesh().emit(NEWS, scope.clone(), message);
        let limit = Instant::now() + Duration::from_secs(2);
        while Instant::now() < limit {
            drivers.iter_mut().for_each(Driver::read);
            if drivers.iter().filter(|d| to.contains(&d.name)).all(|d| d.heard.contains(message)) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }
    panic!("not everybody heard, in ten tries: {message}");
}
// ANCHOR_END: tell

/// Every message that comes, in alphabetical order: it waits for `expected` of them, then a moment longer for one too many.
async fn everything(from: &mut Receiver<Signal>, expected: usize) -> Vec<String> {
    let mut heard = Vec::new();
    loop {
        let wait = if heard.len() < expected { Duration::from_secs(10) } else { Duration::from_millis(500) };
        match tokio::time::timeout(wait, from.recv()).await {
            Ok(Some(signal)) => heard.push(String::from_utf8_lossy(&signal.payload).into_owned()),
            _ => break,
        }
    }
    heard.sort();
    heard
}

async fn start(port: u16, first_contact: Option<u16>) -> Result<Arc<GossipAgent>, Error> {
    let mut config = GossipConfig::default();
    config.bind_port = port;
    if let Some(contact) = first_contact {
        config.bootstrap_peers.push(NodeId::new("127.0.0.1", contact)?);
    }
    let agent = Arc::new(GossipAgent::new(NodeId::new("127.0.0.1", port)?, config));
    agent.start().await?;
    Ok(agent)
}

/// Looks again and again until `ready`, for half a minute at most.
async fn until(what: &str, ready: impl Fn() -> bool) {
    let limit = Instant::now() + Duration::from_secs(30);
    while !ready() {
        assert!(Instant::now() < limit, "waited half a minute in vain: {what}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}
