//! **The Repair Café's manuals**: publish a file, let a stem install it, and run its set-up command confined.
//!
//! A café publishes its repair manuals as a signed file. A shelf, a generic host (a stem), installs it, and runs a
//! command that makes an index of it. A visitor on another node asks the shelf for a manual. What this asserts:
//!
//!   1. The shelf installs the file that a publisher it trusts has signed, and offers it only once the index is there.
//!   2. The same publisher's other file, outside the names it is bound to, is refused by name and not installed.
//!   3. The set-up command runs confined: it reads the manuals and writes the index, and cannot read a file elsewhere.
//!   4. It reaches one parts list through the stem's proxy. Another address is refused there, and so is a direct
//!      connection past the proxy.
//!   5. A visitor finds the shelf by what it offers, and gets an answer from the index.
//!
//! What it does not show:
//!
//!   * A harmful command. Confinement limits what a command reaches; it does not make an untrusted one safe.
//!   * Limits on memory or processor time. Only the command's deadline is declared.
//!   * A key for the parts list, which the proxy could add without the command seeing it.
//!   * Publishing with the tool (`mycelium-artifact`) or through a gateway: this program writes the library itself.
//!
//! It needs macOS, or Linux 6.7 or later with Landlock, and `python3`.
//!
//! Run:  cargo run -p mycelium-wasm-host --example repair_manuals

use std::io::{Read as _, Write as _};
use std::net::TcpListener;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use mycelium::decision::DecisionSink;
use mycelium::test_util::alloc_port;
use mycelium::{CapFilter, Capability, GossipAgent, GossipConfig, NodeCapabilityConfig, NodeId, PairKey};
use mycelium_wasm_host::{
    ArtifactKind, Confinement, FsLibrarySource, InstallableEntry, LibrarianConfig, MANIFEST_FILE, Manifest, Stem,
    StemOptions, StemSource, activation_sandbox, attach_before_start, spawn_librarian,
};

const MANUALS: &str = "toaster: clean the crumb tray, then test the element\n\
                       bicycle chain: remove, clean, oil, refit\n\
                       lamp: check the fuse before the cable\n";

/// What the shelf runs when the manuals have arrived. It notes what it could reach, so that the run can check it.
// ANCHOR: command
const MAKE_INDEX: &str = r#"
import socket, sys, urllib.request
placed, out, private, parts, other, other_port = sys.argv[1:7]

def attempt(what):
    try:
        return what()
    except OSError:
        return 'refused'

def fetch(url):
    return urllib.request.urlopen(url, timeout=10).read().decode()

lines = sorted(open(placed).read().splitlines())
open(out + '/reached.txt', 'w').write('\n'.join([
    'private file: ' + attempt(lambda: open(private).read()),
    'parts list: ' + attempt(lambda: fetch(parts)),
    'other address: ' + attempt(lambda: fetch(other)),
    'past the proxy: ' + attempt(lambda: str(socket.create_connection(('127.0.0.1', int(other_port)), 5))),
]))
open(out + '/index.txt', 'w').write('\n'.join(lines))
"#;
// ANCHOR_END: command

/// Where this machine's `python3` keeps its own files. The profile names it, because nothing outside the system's
/// directories can be read otherwise.
fn python_home() -> String {
    let out = std::process::Command::new("python3").args(["-c", "import os, sys; print(os.path.realpath(sys.base_prefix))"]).output();
    String::from_utf8(out.expect("python3 is installed").stdout).unwrap().trim().to_string()
}

/// A small web server on loopback that gives one answer and counts who asked.
fn web(answer: &'static str) -> (u16, Arc<AtomicUsize>) {
    let listener = TcpListener::bind(("127.0.0.1", alloc_port())).expect("a loopback port");
    let port = listener.local_addr().unwrap().port();
    let asked = Arc::new(AtomicUsize::new(0));
    let count = Arc::clone(&asked);
    std::thread::spawn(move || {
        for sock in listener.incoming() {
            let Ok(mut sock) = sock else { return };
            count.fetch_add(1, Ordering::SeqCst);
            let _ = sock.read(&mut [0u8; 4096]);
            let _ = write!(sock, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{answer}", answer.len());
        }
    });
    (port, asked)
}

async fn node(peer: Option<&GossipAgent>, units: Option<&NodeCapabilityConfig>) -> Arc<GossipAgent> {
    let port = alloc_port();
    let mut cfg = GossipConfig::default();
    cfg.bind_port = port;
    cfg.bootstrap_peers = peer.map(|p| p.node_id().clone()).into_iter().collect();
    let agent = Arc::new(GossipAgent::new(NodeId::new("127.0.0.1", port).unwrap(), cfg));
    if let Some(units) = units {
        attach_before_start(&agent, units).expect("the stem's checks are attached before the node starts");
    }
    agent.start().await.expect("the node starts");
    agent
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

fn read(path: &Path) -> String {
    std::fs::read_to_string(path).unwrap_or_default()
}

#[tokio::main]
async fn main() {
    let dir = std::env::temp_dir().join(format!("repair-manuals-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let (library, shelf_dir) = (dir.join("library"), dir.join("shelf"));
    std::fs::create_dir_all(&shelf_dir).unwrap();
    let private = dir.join("members.txt");
    std::fs::write(&private, "the members' telephone numbers").unwrap();
    assert!(read(&private).contains("telephone"), "without the profile this file can be read");

    // ── 1. Publish ──
    // ANCHOR: publish
    let cafe = PairKey::for_demo(21);
    let lib = Arc::new(FsLibrarySource::open(&library).unwrap());
    let publish = |ns: &str, name: &str, text: &str| {
        let id = lib.store(text.as_bytes()).unwrap();
        InstallableEntry::new(Capability::new(ns, name), id)
            .with_kind(ArtifactKind::Blob)
            .with_cost(text.len() as u64, 1)
            .valid_for_days(30)
            .signed_by(&cafe)
            .unwrap()
    };
    let entries = vec![publish("repair", "manuals", MANUALS), publish("kitchen", "recipes", "soup: water, and time")];
    Manifest::from_entries(entries).save(&library.join(MANIFEST_FILE)).unwrap();
    // ANCHOR_END: publish
    let desk = node(None, None).await;
    let _librarian = spawn_librarian(
        Arc::clone(&desk),
        Arc::clone(&lib) as Arc<_>,
        LibrarianConfig::new(library.join(MANIFEST_FILE), cafe.id(), Duration::from_millis(200)),
    );
    println!("1. the café has published two signed files: repair/manuals and kitchen/recipes");

    // ── 2. Declare what the shelf holds ──
    let (parts, parts_asked) = web("chains in stock: 4");
    let (other, other_asked) = web("anything else");
    // ANCHOR: unit
    let units = format!(
        r#"principal = "shelf"

[hosts]
kinds = ["blob"]
trusted_publishers = ["pair:{cafe}"]
publisher_namespaces = {{ "pair:{cafe}" = ["repair"] }}
placement_root = "{shelf}"

[[presence]]
ns = "repair"
name = "manuals"
min_providers = 1

[[presence]]
ns = "kitchen"
name = "recipes"
min_providers = 1

[[activation]]
ns = "repair"
name = "manuals"
command = ["python3", "-I", "-S", "-c", '''{MAKE_INDEX}''', "{{path}}", "{{dir}}", "{private}",
           "http://127.0.0.1:{parts}/", "http://127.0.0.1:{other}/", "{other}"]
probe = ["test", "-s", "{{dir}}/index.txt"]
timeout_secs = 60

[activation.confine]
read = ["{python}"]
write = ["{{dir}}"]

[activation.confine.egress]
hosts = ["http://127.0.0.1:{parts}"]
"#,
        cafe = cafe.id(),
        shelf = shelf_dir.display(),
        private = private.display(),
        python = python_home(),
    );
    // ANCHOR_END: unit
    let units = NodeCapabilityConfig::from_toml_str(&units).expect("the unit file loads");

    // ── 3. Start the shelf ──
    // On macOS the library asks the system once whether it can confine; settle that before the first use.
    activation_sandbox::settle_seatbelt().await;
    let shelf = node(Some(&desk), Some(&units)).await;
    let decisions = Arc::new(DecisionSink::default());
    let mut opts = StemOptions::default();
    opts.source = StemSource::Mesh { timeout: Duration::from_secs(5) };
    opts.tick = Duration::from_millis(300);
    opts.self_elect_p = 1.0;
    opts.declare_interval = Duration::from_secs(2);
    opts.trace = Some(Arc::clone(&decisions));
    // ANCHOR: start
    let stem = Stem::start(Arc::clone(&shelf), &units, opts).expect("the shelf starts");
    let confined = stem.activation_confinement();
    assert!(
        matches!(confined.as_slice(), [(what, Confinement::Confined { .. })] if what == "repair/manuals"),
        "this machine can confine the command: {confined:?}"
    );
    // ANCHOR_END: start
    let visitor = node(Some(&desk), None).await;
    let manuals = CapFilter::new("repair", "manuals");
    // ANCHOR: installed
    until("the shelf offers the manuals", || visitor.capabilities().resolve(&manuals).len() == 1).await;
    assert!(read(&shelf_dir.join("index.txt")).starts_with("bicycle chain"), "offered only once the index is there");
    // ANCHOR_END: installed
    println!("2. the shelf has installed repair/manuals, and its index is made");

    // ANCHOR: not-bound
    until("the other file is refused by name", || {
        decisions.snapshot().iter().any(|d| d.reason == "namespace_not_bound")
    })
    .await;
    until("the shelf holds the manuals", || stem.hosted_count() == 1).await;
    assert!(visitor.capabilities().resolve(&CapFilter::new("kitchen", "recipes")).is_empty());
    // ANCHOR_END: not-bound
    println!("3. kitchen/recipes is refused: namespace_not_bound");

    // ── 4. What the command reached ──
    let reached = read(&shelf_dir.join("reached.txt"));
    for line in reached.lines() {
        println!("4. {line}");
    }
    // ANCHOR: reached
    assert_eq!(
        reached.lines().collect::<Vec<_>>(),
        ["private file: refused", "parts list: chains in stock: 4", "other address: refused", "past the proxy: refused"],
    );
    assert!(parts_asked.load(Ordering::SeqCst) >= 1, "the parts list was asked");
    assert_eq!(other_asked.load(Ordering::SeqCst), 0, "the other address never heard of it");
    // ANCHOR_END: reached

    // ── 5. Ask for a manual ──
    // ANCHOR: answer
    let index = shelf_dir.join("index.txt");
    let mut questions = shelf.service().rpc_rx("repair.search");
    let answering = Arc::clone(&shelf);
    let answers = tokio::spawn(async move {
        while let Some(q) = questions.recv().await {
            let word = String::from_utf8_lossy(&q.payload()).to_string();
            let found = read(&index).lines().filter(|l| l.contains(&word)).collect::<Vec<_>>().join("\n");
            answering.service().rpc_respond(&q, found.into_bytes());
        }
    });
    // ANCHOR_END: answer
    // ANCHOR: ask
    let (who, _) = visitor.capabilities().resolve(&manuals).remove(0);
    let service = visitor.service();
    let ask = service.rpc_call(who, "repair.search", b"chain".to_vec(), Duration::from_secs(10));
    let found = ask.await.expect("an answer");
    assert_eq!(found.as_ref(), b"bicycle chain: remove, clean, oil, refit");
    // ANCHOR_END: ask
    println!("5. a visitor asks for \"chain\" and gets: {}", String::from_utf8_lossy(&found));

    answers.abort();
    stem.stop().await;
    for a in [visitor, shelf, desk] {
        a.shutdown_with_timeout(Duration::from_secs(5)).await;
    }
    let _ = std::fs::remove_dir_all(&dir);
    println!("All assertions passed.");
}
