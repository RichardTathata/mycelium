//! Three community fridges keep one list of what is in them, and none of them is in charge of it.
//!
//! Every fridge has the whole list. It reads its own copy, and a change reaches the others by itself. The program shows what
//! that gives you and what it does not: a change that spreads, two changes of one entry, an offer that grows old, an entry
//! that is too large, a fridge that is switched off and catches up, and one that loses power.
//!
//! Page: docs/examples/fridge-board.md
//!
//! Run:  cargo run --example fridge_board

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use bytes::Bytes;
use mycelium::{GossipAgent, GossipConfig, NodeId, PersistenceConfig, SyncMode};

#[path = "../tests/support/ports.rs"]
mod ports;

// ANCHOR: start
/// A fridge at `port`, which knows the address of one other at most, and keeps its copy of the list under `dir`.
async fn fridge(port: u16, knows: Option<u16>, dir: &Path) -> Arc<GossipAgent> {
    let mut config = GossipConfig::default();
    config.bind_port = port;
    config.bootstrap_peers = knows.map(|p| NodeId::new("127.0.0.1", p).unwrap()).into_iter().collect();
    let mut disk = PersistenceConfig::new(dir.join(port.to_string()));
    disk.sync_mode = SyncMode::Flush;
    config.persistence = Some(disk);
    let agent = Arc::new(GossipAgent::new(NodeId::new("127.0.0.1", port).unwrap(), config));
    agent.start().await.expect("the fridge starts");
    agent
}
// ANCHOR_END: start

async fn wait_until(what: &str, secs: u64, mut cond: impl FnMut() -> bool) {
    let began = Instant::now();
    while began.elapsed() < Duration::from_secs(secs) {
        if cond() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("not within {secs} s: {what}");
}

fn read(fridge: &GossipAgent, key: &str) -> Option<String> {
    fridge.kv().get(key).map(|v| String::from_utf8_lossy(&v).into_owned())
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs()
}

// ANCHOR: fresh
/// An offer that says until when it is good: `<seconds since 1970>|<text>`. The reader decides, by its own clock.
fn good(offer: &str, now: u64) -> Option<&str> {
    let (until, text) = offer.split_once('|')?;
    (until.parse::<u64>().ok()? > now).then_some(text)
}
// ANCHOR_END: fresh

#[tokio::main]
async fn main() {
    let dir: PathBuf = std::env::temp_dir().join(format!("fridge-board-{}", std::process::id()));
    let p: Vec<u16> = (0..3).map(|_| ports::alloc_port()).collect();

    let church = fridge(p[0], None, &dir).await;
    let library = fridge(p[1], Some(p[0]), &dir).await;
    // The third runs on a runtime of its own, so that its power can be cut at the end.
    let power = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
    let start_station = |power: &tokio::runtime::Runtime| {
        let (dir, port, knows) = (dir.clone(), p[2], p[0]);
        power.spawn(async move { fridge(port, Some(knows), &dir).await })
    };
    let station = start_station(&power).await.unwrap();
    wait_until("all three know each other", 30, || [&church, &library, &station].iter().all(|f| f.peers().len() == 2)).await;
    println!("found      the library and the station were told of the church only, and all three know each other");

    // ── a change spreads ────────────────────────────────────────────────────
    // ANCHOR: write
    let accepted = church.kv().set("fridge/church/bread", Bytes::from_static(b"5 loaves"));
    assert!(accepted, "the change is queued for the others");
    // ANCHOR_END: write
    wait_until("the bread is known at the station", 30, || read(&station, "fridge/church/bread").is_some()).await;
    println!("spread     the station reads from its own copy: church has {}", read(&station, "fridge/church/bread").unwrap());

    // ── two changes of one entry ────────────────────────────────────────────
    // ANCHOR: later
    let _ = library.kv().set("fridge/church/bread", Bytes::from_static(b"4 loaves"));
    wait_until("the church knows", 30, || read(&church, "fridge/church/bread").as_deref() == Some("4 loaves")).await;
    let _ = church.kv().set("fridge/church/bread", Bytes::from_static(b"3 loaves"));
    // ANCHOR_END: later
    wait_until("all three agree", 30, || [&church, &library, &station].iter().all(|f| read(f, "fridge/church/bread").as_deref() == Some("3 loaves"))).await;
    println!("later wins two fridges changed the bread: all three now read 3 loaves, the later change");

    // ── an offer that grows old ─────────────────────────────────────────────
    // ANCHOR: offer
    let _ = library.kv().set("offer/library/soup", format!("{}|soup for four", now() + 3));
    // ANCHOR_END: offer
    wait_until("the offer is known at the church", 30, || read(&church, "offer/library/soup").is_some()).await;
    wait_until("the offer is old", 30, || good(&read(&church, "offer/library/soup").unwrap(), now()).is_none()).await;
    println!("too old    the soup offer has run out: the entry is still there, and the reader leaves it out");

    // ── an entry that is too large ──────────────────────────────────────────
    // ANCHOR: too-large
    let photo = vec![0u8; mycelium_core::framing::MAX_KV_WRITE_BYTES + 1];
    assert!(!church.kv().set("fridge/church/photo", photo));
    assert!(church.kv().get("fridge/church/photo").is_none(), "nothing was written, not even here");
    // ANCHOR_END: too-large
    println!("too large  a photo over the limit is refused, and nothing of it is kept");

    // ── switched off, and on again ──────────────────────────────────────────
    // ANCHOR: restart
    power.spawn(async move { station.shutdown().await }).await.unwrap();
    let _ = library.kv().set("fridge/library/milk", Bytes::from_static(b"2 bottles"));
    let station = start_station(&power).await.unwrap();
    let at_once = read(&station, "fridge/church/bread"); // before a neighbour is waited for
    // ANCHOR_END: restart
    assert_eq!(at_once.as_deref(), Some("3 loaves"));
    println!("back again the station has the bread as soon as it starts: {}", at_once.unwrap());
    wait_until("the station caught up", 60, || read(&station, "fridge/library/milk").is_some()).await;
    println!("caught up  and hears of the milk, written while it was off: {}", read(&station, "fridge/library/milk").unwrap());

    // ── the power is cut ────────────────────────────────────────────────────
    wait_until("the other two see the station again", 60, || church.peers().len() == 2 && library.peers().len() == 2).await;
    // ANCHOR: power
    drop(station);
    power.shutdown_background(); // no goodbye: its sockets are gone from one moment to the next
    let gone = NodeId::new("127.0.0.1", p[2]).unwrap();
    wait_until("the others miss it", 90, || !church.peers().contains(&gone) && !library.peers().contains(&gone)).await;
    // ANCHOR_END: power
    assert_eq!(read(&church, "fridge/church/bread").as_deref(), Some("3 loaves"));
    println!("power cut  the station is gone without a word: the other two notice, and still have the whole list");

    church.shutdown().await;
    library.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
    println!("\nfridge_board: PASS");
}
