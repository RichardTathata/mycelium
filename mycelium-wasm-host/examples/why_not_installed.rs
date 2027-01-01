//! **Why did the branch not install it?** Ask the host for its decisions, and read them.
//!
//! Every branch of a seed library should hold the planting calendar. Two branches do not install it, each for a
//! reason of its own, and no error appears anywhere. Each host keeps a trace of what it decided. What this asserts:
//!
//!   1. The north branch says that it does not trust whoever signed the calendar. It does not say which key that was.
//!   2. The south branch says that the file is larger than what it may install.
//!   3. The trace, written as lines of JSON, is turned into sentences, with what each rule is for. It also says how
//!      many decisions looked at something that other nodes had told the host.
//!   4. With the right key in its unit file the north branch installs the calendar.
//!   5. Then the south branch decides differently, although nothing changed there: one copy is enough.
//!
//! What it does not show:
//!
//!   * A trace that lasts. It is in memory and has a limit, and when it is full the newest are lost. The program writes it down, and a stem does
//!     so at its end.
//!   * A proof. The trace is what a host says of itself, and nobody has signed it.
//!   * Who was allowed to do what. That is in the audit trail, which is something else.
//!
//! Run:  cargo run -p mycelium-wasm-host --example why_not_installed

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use mycelium::decision::{DecisionSink, explain, explain_json};
use mycelium::test_util::alloc_port;
use mycelium::{CapFilter, Capability, GossipAgent, GossipConfig, NodeCapabilityConfig, NodeId, PairKey};
use mycelium_wasm_host::{
    ArtifactKind, FsLibrarySource, InstallableEntry, LibrarianConfig, MANIFEST_FILE, Manifest, Stem, StemOptions,
    StemSource, attach_before_start, spawn_librarian,
};

const CALENDAR: &str = "March: sow leeks indoors\nApril: plant potatoes\nMay: sow beans outdoors\n";
const CATALOGUE: &str = include_str!("../../docs/reference/rule-catalogue.json");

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

struct Branch {
    agent: Arc<GossipAgent>,
    stem: Stem,
    decisions: Arc<DecisionSink>,
}

/// A branch of the library: it trusts one key, may install so many bytes, and wants one calendar in the fleet.
async fn branch(peer: &GossipAgent, dir: &Path, trusts: &PairKey, budget: usize) -> Branch {
    std::fs::create_dir_all(dir).unwrap();
    // ANCHOR: unit
    let units = format!(
        r#"[hosts]
kinds = ["blob"]
trusted_publishers = ["pair:{key}"]
publisher_namespaces = {{ "pair:{key}" = ["seeds"] }}
install_budget_bytes = {budget}
placement_root = "{dir}"

[[presence]]
ns = "seeds"
name = "calendar"
min_providers = 1
"#,
        key = trusts.id(),
        dir = dir.display(),
    );
    // ANCHOR_END: unit
    let units = NodeCapabilityConfig::from_toml_str(&units).expect("the unit file loads");
    let agent = node(Some(peer), Some(&units)).await;
    // ANCHOR: trace
    let decisions = Arc::new(DecisionSink::default());
    let mut opts = StemOptions::default();
    opts.trace = Some(Arc::clone(&decisions));
    // ANCHOR_END: trace
    opts.source = StemSource::Mesh { timeout: Duration::from_secs(5) };
    opts.tick = Duration::from_millis(300);
    opts.self_elect_p = 1.0;
    opts.declare_interval = Duration::from_secs(2);
    let stem = Stem::start(Arc::clone(&agent), &units, opts).expect("the stem starts");
    Branch { agent, stem, decisions }
}

impl Branch {
    /// Did this host decide so, under this rule?
    fn decided(&self, rule: &str, reason: &str) -> bool {
        self.decisions.snapshot().iter().any(|d| d.rule == rule && d.reason == reason)
    }

    async fn stop(self) {
        self.stem.stop().await;
        self.agent.shutdown_with_timeout(Duration::from_secs(5)).await;
    }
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
    let dir = std::env::temp_dir().join(format!("why-not-installed-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let library = dir.join("library");
    std::fs::create_dir_all(&library).unwrap();

    let (publisher, former_publisher) = (PairKey::for_demo(21), PairKey::for_demo(22));
    let lib = Arc::new(FsLibrarySource::open(&library).unwrap());
    let calendar = InstallableEntry::new(Capability::new("seeds", "calendar"), lib.store(CALENDAR.as_bytes()).unwrap())
        .with_kind(ArtifactKind::Blob)
        .with_cost(CALENDAR.len() as u64, 1)
        .valid_for_days(30)
        .signed_by(&publisher)
        .unwrap();
    Manifest::from_entries(vec![calendar]).save(&library.join(MANIFEST_FILE)).unwrap();
    let desk = node(None, None).await;
    let _librarian = spawn_librarian(
        Arc::clone(&desk),
        Arc::clone(&lib) as Arc<_>,
        LibrarianConfig::new(library.join(MANIFEST_FILE), publisher.id(), Duration::from_millis(200)),
    );

    // ── 1 and 2. Two branches, and no calendar ──
    // ANCHOR: branches
    let north = branch(&desk, &dir.join("north"), &former_publisher, 1_000).await;
    let south = branch(&desk, &dir.join("south"), &publisher, 10).await;
    // ANCHOR_END: branches
    // ANCHOR: north
    until("the north branch gives its reason", || north.decided("prov.presence_floor", "provenance_rejected")).await;
    // ANCHOR_END: north
    println!("1. north did not install it: provenance_rejected");
    // ANCHOR: south
    until("the south branch gives its reason", || south.decided("prov.eligible", "budget")).await;
    // ANCHOR_END: south
    println!("2. south did not install it: budget");
    assert_eq!((north.stem.hosted_count(), south.stem.hosted_count()), (0, 0));

    // ── 3. Read the trace ──
    // ANCHOR: write
    let file = dir.join("decisions.jsonl");
    std::fs::write(&file, north.decisions.to_jsonl()).unwrap();
    // ANCHOR_END: write
    // ANCHOR: explain
    let trace = std::fs::read_to_string(&file).unwrap();
    let text = explain(&trace, Some(CATALOGUE), Some("seeds/calendar"));
    assert!(text.contains("prov.presence_floor → refusal provenance_rejected"), "{text}");
    assert!(text.contains("\n  prov.presence_floor — "), "the catalogue says what the rule is for: {text}");
    // ANCHOR_END: explain
    // ANCHOR: told
    let counts = explain_json(&trace, None, Some("seeds/calendar"))["counts"].clone();
    assert!(counts["unattributable"].as_u64().unwrap() > 0, "how many copies there are is what others have told it");
    // ANCHOR_END: told
    let said = text.lines().find(|l| l.contains("prov.presence_floor → refusal provenance_rejected")).unwrap();
    println!("3. in words:{}", said.trim_start_matches(' ').split_once(" · ").map(|(_, s)| format!(" {s}")).unwrap());

    // ── 4. Mend the unit file ──
    north.stop().await;
    // ANCHOR: mended
    let north = branch(&desk, &dir.join("north-again"), &publisher, 1_000).await;
    until("the north branch has installed it", || north.stem.hosted_count() == 1).await;
    // ANCHOR_END: mended
    println!("4. with the right key in its file, north installs it");

    // ── 5. The other branch ──
    // ANCHOR: enough
    until("the south branch sees the copy", || south.decided("prov.presence_floor", "floor_met")).await;
    let last = south.decisions.snapshot().into_iter().rev().find(|d| d.rule == "prov.presence_floor").unwrap();
    assert_eq!(last.reason, "floor_met", "one copy was asked for, and there is one");
    assert_eq!(south.stem.hosted_count(), 0);
    // ANCHOR_END: enough
    assert_eq!(south.agent.capabilities().resolve(&CapFilter::new("seeds", "calendar")).len(), 1);
    println!("5. south still has none, and now for another reason: floor_met");

    north.stop().await;
    south.stop().await;
    desk.shutdown_with_timeout(Duration::from_secs(5)).await;
    let _ = std::fs::remove_dir_all(&dir);
    println!("All assertions passed.");
}
