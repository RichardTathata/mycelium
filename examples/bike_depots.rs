//! **Riverside's bike depots**: what should be there is in files, and the fleet is compared with them.
//!
//! Three depots, each with a unit file in `examples/units/bike_depots/`. They share one evening round. What this
//! program asserts:
//!
//!   1. The files are checked before anything starts, and a round that no depot could take is found.
//!   2. Three depots start from their files, and every one of them is seen.
//!   3. A depot takes the round. When it stops, another one goes on. The book of this program writes a round down
//!      once, by the key that the library gives it, also when it comes a second time.
//!   4. What is in the files and not in the fleet is named: the depot that stopped.
//!   5. A file that is changed while the fleet runs is declared again, and a file with a mistake changes nothing.
//!
//! What it does not show:
//!
//!   * A round in a cut network. Each half would have a depot that takes it, and only the key keeps the book right.
//!   * A depot that fails. Here it takes its leave, and the next one goes on at once.
//!   * A round every evening. Here one is due every two seconds.
//!   * Who starts a depot that is missing. Nobody does here: the comparison only names it.
//!   * The command `mycelium declare --watch`. This program uses the same code, and calls it by hand.
//!
//! Run:  cargo run --example bike_depots

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use mycelium::capability::CapValue;
use mycelium::declare::{Tick, Watch, WatchConfig};
use mycelium::schedule::ScheduleHandle;
use mycelium::wire_check::{CheckOptions, Unit, check};
use mycelium::{CapFilter, GossipAgent, GossipConfig, NodeCapabilityConfig, NodeId, run_capability_probes};

const UNITS: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/examples/units/bike_depots");

#[path = "../tests/support/ports.rs"]
mod ports;

/// The book of rounds: one entry for each round, whoever writes it, and however often.
type Book = Arc<Mutex<BTreeMap<String, (String, u64)>>>;

/// Write a round down, unless it is there already. `true` if it was new.
// ANCHOR: book
fn write_down(book: &Book, round: String, who: &str, slot: u64) -> bool {
    let mut book = book.lock().unwrap();
    if book.contains_key(&round) {
        return false;
    }
    book.insert(round, (who.to_string(), slot));
    true
}
// ANCHOR_END: book

struct Depot {
    agent: Arc<GossipAgent>,
    round: ScheduleHandle,
    offers: tokio::task::JoinHandle<()>,
}

async fn node(peer: Option<&GossipAgent>, http: Option<u16>) -> Arc<GossipAgent> {
    let port = ports::alloc_port();
    let mut cfg = GossipConfig::default();
    cfg.bind_port = port;
    cfg.http_port = http;
    cfg.bootstrap_peers = peer.map(|p| p.node_id().clone()).into_iter().collect();
    let agent = Arc::new(GossipAgent::new(NodeId::new("127.0.0.1", port).unwrap(), cfg));
    agent.start().await.expect("the node starts");
    agent
}

/// A depot as its file describes it: what it offers, and the round it may take.
// ANCHOR: depot
async fn depot(unit: &Unit, office: &GossipAgent, book: &Book) -> Depot {
    let agent = node(Some(office), None).await;
    let paused = Arc::new(AtomicBool::new(false));
    let offers = tokio::spawn(run_capability_probes(Arc::clone(&agent), unit.config.clone(), paused, |_| {}));
    let (name, book) = (unit.name.clone(), Arc::clone(book));
    let round = agent
        .run_schedule(&unit.config.schedules[0], move |run| {
            let (name, book) = (name.clone(), Arc::clone(&book));
            async move {
                write_down(&book, run.operation_id().to_string(), &name, run.slot);
                Ok(())
            }
        })
        .expect("the round is declared well");
    Depot { agent, round, offers }
}
// ANCHOR_END: depot

fn units(dir: &Path) -> Vec<Unit> {
    let mut files: Vec<_> = std::fs::read_dir(dir).unwrap().map(|f| f.unwrap().path()).collect();
    files.sort();
    files
        .iter()
        .map(|f| Unit {
            name: f.file_stem().unwrap().to_string_lossy().into_owned(),
            config: NodeCapabilityConfig::load_from_file(f).expect("the unit file loads"),
        })
        .collect()
}

/// The depots that a node sees, by the name each one gives.
fn seen(at: &GossipAgent) -> BTreeSet<String> {
    let depots = at.capabilities().resolve(&CapFilter::new("bikes", "depot"));
    depots
        .iter()
        .filter_map(|(_, cap)| match cap.attributes.get("depot") {
            Some(CapValue::Text(name)) => Some(name.to_string()),
            _ => None,
        })
        .collect()
}

async fn until(what: &str, mut cond: impl FnMut() -> bool) {
    for _ in 0..600 {
        if cond() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("not within 60 s: {what}");
}

#[tokio::main]
async fn main() {
    // ── 1. Check the files ──
    // ANCHOR: check
    let declared = units(Path::new(UNITS));
    let report = check(&declared, &[], &CheckOptions::default());
    assert_eq!(report.exit_code(), 0, "{}", report.render_text());
    // ANCHOR_END: check
    // ANCHOR: mistake
    let mut nobody_can = declared.clone();
    for unit in &mut nobody_can {
        unit.config.schedules[0].holders.name = "workshop".into();
    }
    let report = check(&nobody_can, &[], &CheckOptions::default());
    assert_ne!(report.exit_code(), 0);
    assert!(report.findings.iter().any(|f| f.kind == "schedule without holders"), "{}", report.render_text());
    // ANCHOR_END: mistake
    println!("1. three files checked; a round for a workshop that nobody has is found: schedule without holders");

    // ── 2. Start what they describe ──
    let http = ports::alloc_port();
    let office = node(None, Some(http)).await;
    let book = Book::default();
    let mut depots = BTreeMap::new();
    for unit in &declared {
        depots.insert(unit.name.clone(), depot(unit, &office, &book).await);
    }
    let names: BTreeSet<String> = declared.iter().map(|u| u.name.clone()).collect();
    until("the office sees every depot", || seen(&office) == names).await;
    println!("2. the office sees the depots {}", names.iter().cloned().collect::<Vec<_>>().join(", "));

    // ── 3. The round, and who takes it ──
    // ANCHOR: holder
    let newest = |book: &Book| {
        let mut rounds: Vec<(u64, String)> = book.lock().unwrap().values().map(|(who, slot)| (*slot, who.clone())).collect();
        rounds.sort();
        rounds.into_iter().rev().take(3).map(|(_, who)| who).collect::<Vec<_>>()
    };
    until("the last three rounds by one depot", || {
        let who = newest(&book);
        who.len() == 3 && who.iter().all(|w| *w == who[0])
    })
    .await;
    let first = newest(&book)[0].clone();
    // ANCHOR_END: holder
    // ANCHOR: stop
    let Depot { agent, round, offers } = depots.remove(&first).unwrap();
    drop(round);
    offers.abort();
    agent.shutdown_with_timeout(Duration::from_secs(5)).await;
    // ANCHOR_END: stop
    let last = book.lock().unwrap().values().map(|(_, slot)| *slot).max().unwrap();
    until("two later rounds by another depot", || {
        book.lock().unwrap().values().filter(|(name, slot)| *name != first && *slot > last).count() >= 2
    })
    .await;
    // ANCHOR: one-each
    let (round, (who, slot)) = book.lock().unwrap().first_key_value().map(|(k, v)| (k.clone(), v.clone())).unwrap();
    assert!(!write_down(&book, round.clone(), "somebody else", slot), "the book has this round already");
    assert_eq!(book.lock().unwrap()[&round].0, who, "and the first entry stays");
    // ANCHOR_END: one-each
    println!("3. one depot takes the round; it stops, and another goes on; a round that comes twice is in the book once");

    // ── 4. Compare ──
    // ANCHOR: compare
    until("the office no longer sees it", || !seen(&office).contains(&first)).await;
    let missing: Vec<String> = names.difference(&seen(&office)).cloned().collect();
    assert_eq!(missing, std::slice::from_ref(&first), "declared, and not there");
    // ANCHOR_END: compare
    println!("4. declared and not seen: one depot, the one that stopped");

    // ── 5. Change a file while the fleet runs ──
    let project = std::env::temp_dir().join(format!("bike-office-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&project);
    std::fs::create_dir_all(project.join("units")).unwrap();
    let write = |opens: &str, rest: &str| {
        let text = format!(
            "principal = \"office\"\n[[capability]]\nns = \"bikes\"\nname = \"helpline\"\nttl_secs = 5\n[capability.attrs]\nopens = \"{opens}\"\n{rest}"
        );
        std::fs::write(project.join("units/office.toml"), text).unwrap();
    };
    let north = depots.values().next().unwrap();
    let opens = || {
        let found = north.agent.capabilities().resolve(&CapFilter::new("bikes", "helpline"));
        found.first().and_then(|(_, cap)| match cap.attributes.get("opens") {
            Some(CapValue::Text(t)) => Some(t.to_string()),
            _ => None,
        })
    };
    // ANCHOR: declare
    let mut watch = Watch::new(WatchConfig::new(format!("http://127.0.0.1:{http}"), &project));
    write("nine", "");
    assert!(matches!(watch.tick().await, Ok(Tick::Declared { units: 1, .. })));
    until("the helpline is known", || opens().as_deref() == Some("nine")).await;

    write("half past eight", "");
    assert!(matches!(watch.tick().await, Ok(Tick::Declared { units: 1, .. })));
    until("the new time is known", || opens().as_deref() == Some("half past eight")).await;
    // ANCHOR_END: declare
    // ANCHOR: refused
    write("seven", "[[requirement]]\nns = \"bikes\"\nname = \"workshop\"\n");
    assert!(matches!(watch.tick().await, Ok(Tick::Refused { .. })), "nobody offers a workshop");
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert_eq!(opens().as_deref(), Some("half past eight"), "a second later the last good hours still stand");
    // ANCHOR_END: refused
    println!("5. a changed file is declared again; a file with a mistake changes nothing");

    watch.retract().await;
    for d in depots.into_values() {
        drop(d.round);
        d.offers.abort();
        d.agent.shutdown_with_timeout(Duration::from_secs(5)).await;
    }
    office.shutdown_with_timeout(Duration::from_secs(5)).await;
    let _ = std::fs::remove_dir_all(&project);
    println!("All assertions passed.");
}
