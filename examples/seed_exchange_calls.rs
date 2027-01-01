//! **Seed libraries ask each other**: the nearest first, one of them, all of them, and one that stops in the middle.
//!
//! A garden in Riverside looks for seeds. Three seed libraries offer some. What this program asserts:
//!
//!   1. The garden finds all three, and the one that shares most of its address comes first.
//!   2. A call to one library gets one answer.
//!   3. A call to all of them says who answered. When one is silent, two answers are enough if two were asked for, and
//!      an error if three were.
//!   4. A catalogue that is too large for a message arrives whole.
//!   5. A library stops after it has noted a loan and before it has answered. The garden learns "unknown", and not
//!      "failed": the loan is in the book. The library starts again at the same address, and the garden asks once more,
//!      because the library recognises a loan it has noted.
//!
//! What it does not show:
//!
//!   * A call that is passed on by other nodes. Here every node has a direct line to every other.
//!   * A library that fails without a word. Here it is shut down in order.
//!   * Who may call. Every member of the fleet may, and nothing here asks for a right.
//!
//! Run:  cargo run --example seed_exchange_calls

use std::collections::{BTreeMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use bytes::Bytes;
use mycelium::{
    CapFilter, Capability, GossipAgent, GossipConfig, LocalityPreference, NodeId, RpcError, ScatterError,
};
use tokio::task::JoinHandle;

#[path = "../tests/support/ports.rs"]
mod ports;

const STOCK: &str = "seeds.stock";
const LOAN: &str = "seeds.loan";
const CATALOGUE: &str = "seeds.catalogue";

/// The loans that a library has noted, by their number. It outlives the node, as a file would.
type Book = Arc<Mutex<BTreeMap<String, String>>>;

async fn node(port: u16, peers: &[u16], place: &[&str]) -> Arc<GossipAgent> {
    let mut cfg = GossipConfig::default();
    cfg.bind_port = port;
    cfg.http_port = Some(ports::alloc_port());
    cfg.bootstrap_peers = peers.iter().map(|p| NodeId::new("127.0.0.1", *p).unwrap()).collect();
    // ANCHOR: place
    cfg.locality_path = place.iter().map(|s| s.to_string()).collect();
    // ANCHOR_END: place
    let agent = Arc::new(GossipAgent::new(NodeId::new("127.0.0.1", port).unwrap(), cfg));
    agent.start().await.expect("the node starts");
    agent
}

/// Answer the question how many packets of a seed there are.
// ANCHOR: serve
fn answer_stock(library: &GossipAgent, packets: u32) -> JoinHandle<()> {
    let mut questions = library.service().rpc_rx(STOCK);
    let service = library.service();
    tokio::spawn(async move {
        while let Some(question) = questions.recv().await {
            service.rpc_respond(&question, format!("{packets} packets"));
        }
    })
}
// ANCHOR_END: serve

/// Note a loan in the book, once for each number, and answer. With `stuck`, the answer never goes out.
// ANCHOR: loans
fn note_loans(library: &GossipAgent, book: &Book, stuck: bool) -> JoinHandle<()> {
    let mut requests = library.service().rpc_rx(LOAN);
    let (service, book) = (library.service(), Arc::clone(book));
    tokio::spawn(async move {
        while let Some(request) = requests.recv().await {
            let text = String::from_utf8_lossy(&request.payload()).to_string();
            let (number, what) = text.split_once(' ').expect("a number and a seed");
            let before = book.lock().unwrap().insert(number.to_string(), what.to_string());
            if !stuck {
                service.rpc_respond(&request, if before.is_some() { "noted before" } else { "noted" });
            }
        }
    })
}
// ANCHOR_END: loans

async fn until(what: &str, mut cond: impl FnMut() -> bool) {
    for _ in 0..300 {
        if cond() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("not within 30 s: {what}");
}

#[tokio::main]
async fn main() {
    let second = Duration::from_secs(1);
    let garden_port = ports::alloc_port();
    let garden = node(garden_port, &[], &["riverside", "north", "garden"]).await;
    let north = node(ports::alloc_port(), &[garden_port], &["riverside", "north", "library"]).await;
    let south = node(ports::alloc_port(), &[garden_port], &["riverside", "south", "library"]).await;
    let harbour_port = ports::alloc_port();
    let harbour = node(harbour_port, &[garden_port], &["harbour", "quay", "library"]).await;

    let _answers = [answer_stock(&north, 12), answer_stock(&south, 40)]; // the harbour never answers this question
    let offer = |library: &GossipAgent| {
        library.capabilities().advertise_capability(Capability::new("seeds", "library"), Duration::from_secs(5))
    };
    let _offers = [offer(&north), offer(&south), offer(&harbour)];

    // ── 1. The nearest first ──
    // ANCHOR: nearest
    let libraries = CapFilter::new("seeds", "library");
    let near_first = || garden.capabilities().resolve_with_locality(&libraries, LocalityPreference::PreferShared(1));
    let shared = || near_first().into_iter().map(|(_, _, shared)| shared).collect::<Vec<_>>();
    until("three libraries, and where they are", || shared() == [2, 1, 0]).await;
    let found: Vec<NodeId> = near_first().into_iter().map(|(id, _, _)| id).collect();
    assert_eq!(found, [north.node_id().clone(), south.node_id().clone(), harbour.node_id().clone()]);
    // ANCHOR_END: nearest
    println!("1. three libraries found; they share 2, 1 and 0 parts of the garden's address");

    // ── 2. Ask one ──
    // ANCHOR: one
    let answer = garden.service().rpc_call(found[0].clone(), STOCK, "beans", 10 * second).await;
    assert_eq!(answer, Ok(Bytes::from("12 packets")));
    // ANCHOR_END: one
    println!("2. the nearest library has 12 packets");

    // ── 3. Ask all ──
    // ANCHOR: many
    let two = garden.service().scatter_gather(found.clone(), STOCK, "beans", 10 * second, 2).await;
    let who: HashSet<NodeId> = two.expect("two answers are enough").into_iter().map(|a| a.node_id).collect();
    assert_eq!(who, HashSet::from([north.node_id().clone(), south.node_id().clone()]), "each answer says who gave it");

    let three = garden.service().scatter_gather(found.clone(), STOCK, "beans", 3 * second, 3).await;
    assert!(matches!(three, Err(ScatterError::InsufficientReplies { got: 2, needed: 3 })), "{three:?}");
    // ANCHOR_END: many
    println!("3. two of three answer: enough for two, and an error when three are needed");

    // ── 4. Move a catalogue ──
    // ANCHOR: receive
    let _receiving = north.service().bulk_serve(CATALOGUE, |_from, bytes: Bytes| async move {
        let lines = bytes.iter().filter(|b| **b == b'\n').count();
        Bytes::from(format!("{lines} lines, {} bytes", bytes.len()))
    });
    // ANCHOR_END: receive
    // ANCHOR: move
    let catalogue = "beans, climbing, sow in May, keep three years\n".repeat(300_000);
    assert!(catalogue.len() > mycelium_core::framing::MAX_FRAME_BYTES, "no single message can carry it");
    let expected = format!("300000 lines, {} bytes", catalogue.len());
    let receipt = garden.service().bulk_call(north.node_id().clone(), CATALOGUE, catalogue, 30 * second).await;
    assert_eq!(receipt, Ok(Bytes::from(expected)));
    // ANCHOR_END: move
    println!("4. a catalogue of 300000 lines has arrived whole");

    // ── 5. A library stops in the middle ──
    let book = Book::default();
    let _stuck = note_loans(&harbour, &book, true);
    // ANCHOR: stops
    let (service, to) = (garden.service(), harbour.node_id().clone());
    let asking = tokio::spawn(async move { service.rpc_call(to, LOAN, "17 beans", 10 * second).await });
    until("the loan is in the book", || book.lock().unwrap().contains_key("17")).await;
    harbour.shutdown_with_timeout(5 * second).await;
    let harbour = node(harbour_port, &[garden_port], &["harbour", "quay", "library"]).await;
    let _loans = note_loans(&harbour, &book, false);

    let ended = asking.await.unwrap();
    assert!(matches!(ended, Err(RpcError::Timeout | RpcError::CalleeRestarted)), "unknown: {ended:?}");
    assert_eq!(book.lock().unwrap().len(), 1, "no answer came, and the loan was noted all the same");
    // ANCHOR_END: stops
    println!("5. no answer from the harbour, and the loan is in its book: the garden did not know");

    // ANCHOR: again
    let mut answer = Err(RpcError::Timeout);
    for _ in 0..5 {
        answer = garden.service().rpc_call(harbour.node_id().clone(), LOAN, "17 beans", 5 * second).await;
        if answer.is_ok() {
            break;
        }
    }
    assert_eq!(answer, Ok(Bytes::from("noted before")));
    assert_eq!(book.lock().unwrap().len(), 1, "asked again, and noted once");
    // ANCHOR_END: again
    println!("   asked again: noted before. One loan, and not two");

    for agent in [garden, north, south, harbour] {
        agent.shutdown_with_timeout(5 * second).await;
    }
    println!("All assertions passed.");
}
