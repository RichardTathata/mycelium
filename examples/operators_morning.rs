//! **An operator's morning** — look after a small fleet with what it says about itself.
//!
//! ```text
//! cargo run --example operators_morning --features tls,metrics
//! ```
//!
//! Riverside's power co-op runs three nodes: a battery, the panels on the school's roof, and a kitchen that needs both. The
//! operator checks the configuration before anything starts, asks the running nodes how they are, finds out why one of them did
//! nothing, and then tries the fleet with two faults. The page that walks through the run is `docs/examples/operators-morning.md`.
//!
//! With `-- --stay` the fleet stays up after the checks, for the Ops Console: the run prints the address to open.
//!
//! The run panics if a check does not hold.

use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use mycelium::decision::{DecisionSink, SinkConfig};
use mycelium::faults::{self, Class, ClassState};
use mycelium::span_export::{RecordSpan, SpanCollector};
use mycelium::wire_check::CheckOptions;
use mycelium::{doctor, CapFilter, Capability, GossipAgent, GossipConfig, NodeId, SignalScope};

#[path = "../tests/support/ports.rs"]
mod ports;

type Error = Box<dyn std::error::Error>;

const NODE_FILE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/examples/operators_morning/node.toml");
const UNITS: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/examples/units/operators_morning");
/// Where the Ops Console is served from, for `--stay`.
const CONSOLE: &str = "http://127.0.0.1:8099";

struct Node {
    name:  String,
    agent: Arc<GossipAgent>,
    /// What this node decided, for the operator to read,
    decisions: Arc<DecisionSink>,
    /// and the same as spans, for a tracing system.
    trace: SpanCollector,
    http:  u16,
    /// What it offers, for as long as these are kept.
    _offers: Vec<mycelium::CapabilityReg>,
}

#[tokio::main]
async fn main() -> Result<(), Error> {
    // ── 1. before anything starts ───────────────────────────────────────────────────────────────
    // ANCHOR: doctor
    let today = doctor::run(Some(Path::new(NODE_FILE)));
    assert!(today.refusal.is_none(), "a node with this file starts");
    assert!(today.unknown_keys.is_empty(), "and it reads every key in it");
    let report = today.report.as_ref().ok_or("the doctor built a node, so it has a report")?;
    println!("[doctor] node.toml: the node would start");
    println!("[doctor] this program was built with: {}", report.features.join(", "));
    for id in ["persist.configured", "mesh.tls", "audit.chain"] {
        println!("[doctor]   {id}: {}", report.entry(id).ok_or("a guarantee of the catalogue")?.resolution.state());
    }
    // ANCHOR_END: doctor

    // ANCHOR: profile
    let scratch = std::env::temp_dir().join(format!("operators-morning-{}", std::process::id()));
    std::fs::create_dir_all(&scratch)?;
    let strict = scratch.join("strict.toml");
    std::fs::write(&strict, format!("profile = \"secure-single-domain\"\n{}", std::fs::read_to_string(NODE_FILE)?))?;
    let refusal = doctor::run(Some(&strict)).refusal.ok_or("the strict profile must refuse this file")?;
    assert_eq!(refusal.stage, "profile");
    assert!(refusal.reason.contains("mesh.tls"), "the refusal names what is missing: {}", refusal.reason);
    println!("[doctor] with the strict profile: refused, and mesh.tls is among the reasons");
    // ANCHOR_END: profile

    // ── 2. how are you? ─────────────────────────────────────────────────────────────────────────
    let units = faults::load_units(Path::new(UNITS))?;
    let mut fleet = start_fleet(&units).await?;
    let client = reqwest::Client::new();
    // ANCHOR: ask
    for node in &fleet {
        let base = format!("http://127.0.0.1:{}", node.http);
        let ready = client.get(format!("{base}/ready")).send().await?.status();
        let stats: serde_json::Value = client.get(format!("{base}/stats")).send().await?.json().await?;
        let guarantees: serde_json::Value = client.get(format!("{base}/gateway/guarantees")).send().await?.json().await?;
        assert!(ready.is_success(), "{} is ready", node.name);
        assert_eq!(stats["peers"], 2, "{} sees the other two", node.name);
        assert_eq!(stats["wire_version_refused"], 0, "{} has met no node of another release", node.name);
        assert_eq!(guarantees["started"], true, "the report is the running node's own");
        println!("[{}] ready, sees 2 peers, met no other release", node.name);
    }
    let metrics = client.get(format!("http://127.0.0.1:{}/metrics", fleet[0].http)).send().await?.text().await?;
    assert!(metrics.lines().any(|l| l.starts_with("gossip_peers_connected")), "the numbers for the dashboard are there");
    // ANCHOR_END: ask

    // ── 3. why did it do nothing? ───────────────────────────────────────────────────────────────
    // ANCHOR: why
    let battery = &mut fleet[0];
    // What the battery's own program does every evening.
    let _ = battery.agent.mesh().emit("grid/charge", SignalScope::Group("batteries".into()), "charge until noon");
    let limit = Instant::now() + Duration::from_secs(20);
    let decision = loop {
        if let Some(record) = battery.decisions.snapshot().into_iter().find(|r| r.target.as_deref() == Some("grid/charge")) {
            break record;
        }
        assert!(Instant::now() < limit, "the battery's own record says why it did not charge");
        tokio::time::sleep(Duration::from_millis(50)).await;
    };
    assert_eq!((decision.rule.as_str(), decision.reason.as_str()), ("signal.admission", "scope_not_admitted"));
    assert!(battery.trace.collect()?.spans.contains(&RecordSpan::from_decision(&decision)), "a tracing system would be told the same");
    println!("[battery] did not charge: {} said {}", decision.rule, decision.reason);
    // ANCHOR_END: why

    // ── 4. what does the fleet advise? ──────────────────────────────────────────────────────────
    // ANCHOR: advice
    fleet[0].agent.start_cluster_tuner(Duration::from_secs(1), mycelium::reject_all());
    let advice = "sys/config/writer_channel_depth";
    until("the kitchen has read the advice", || fleet[1].agent.kv().get(advice).is_some()).await;
    let depth = fleet[1].agent.kv().get(advice).and_then(|b| b[..].try_into().ok()).map(u64::from_le_bytes).ok_or("a number")?;
    println!("[battery] advises for a fleet of this size: writer_channel_depth = {depth}");
    // ANCHOR_END: advice

    if std::env::args().any(|a| a == "--stay") {
        let nodes: Vec<String> = fleet.iter().map(|n| format!("127.0.0.1:{}", n.http)).collect();
        println!("[console] python3 -m http.server 8099 --bind 127.0.0.1 -d examples/ops_console");
        println!("[console] then open {CONSOLE}/?nodes={} — Ctrl-C ends the fleet", nodes.join(","));
        mycelium::shutdown::ShutdownSignal::install()?.wait().await?;
    }
    for node in &fleet {
        node.agent.shutdown().await;
    }

    // ── 5. what if? ─────────────────────────────────────────────────────────────────────────────
    // ANCHOR: faults
    let mut options = faults::Options::default();
    options.config = Some(NODE_FILE.into());
    options.classes = vec![Class::Restart, Class::Partition];
    // A fleet of its own, built from the same files. It brings its own runtime, so it gets its own thread.
    let tried = std::thread::spawn(move || faults::run(&units, &[], &CheckOptions::default(), &options))
        .join()
        .map_err(|_| "the fault run panicked")?
        .map_err(|e| format!("the files were refused: {e:?}"))?;
    for class in &tried.classes {
        let held = class.checks.iter().filter(|c| c.ok == Some(true)).count();
        println!("[what if] {}: {held} of {} checks held", class.class.name(), class.checks.len());
        assert!(matches!(class.state, ClassState::Passed), "{class:#?}");
    }
    assert_eq!(tried.exit_code(), 0);
    // ANCHOR_END: faults

    let _ = std::fs::remove_dir_all(&scratch);
    println!("All assertions passed: every answer came from the nodes themselves.");
    Ok(())
}

/// One node for each unit file, each with a gateway on loopback and a record of what it decides.
async fn start_fleet(units: &[mycelium::wire_check::Unit]) -> Result<Vec<Node>, Error> {
    let mut fleet: Vec<Node> = Vec::new();
    let first = ports::alloc_port();
    for (i, unit) in units.iter().enumerate() {
        // ANCHOR: node
        let (port, http) = (if i == 0 { first } else { ports::alloc_port() }, ports::alloc_port());
        let mut config = GossipConfig::load_from_file(NODE_FILE)?;
        config.bind_port = port;
        config.http_port = Some(http);
        config.gateway_cors_origins = vec![CONSOLE.into()];
        config.persistence = None; // the directory in the file is a server's
        if i > 0 {
            config.bootstrap_peers.push(NodeId::new("127.0.0.1", first)?);
        }
        let agent = Arc::new(GossipAgent::new(NodeId::new("127.0.0.1", port)?, config));
        let decisions = Arc::new(DecisionSink::new(SinkConfig::default()));
        agent.with_decision_trace(Arc::clone(&decisions));
        let trace = SpanCollector::new().with_decision_sink(Arc::clone(&decisions), 1024).map_err(|_| "one collector for each sink")?;
        // ANCHOR_END: node
        agent.start().await?;
        let offers = unit.config.capabilities.iter().map(|c| {
            agent.capabilities().advertise_capability(Capability::new(c.ns.as_str(), c.name.as_str()), Duration::from_secs(c.ttl_secs))
        });
        let _offers = offers.collect();
        fleet.push(Node { name: unit.name.clone(), agent, decisions, trace, http, _offers });
    }
    until("every node sees the other two, and the kitchen finds both", || {
        let kitchen = &fleet[1].agent;
        fleet.iter().all(|n| n.agent.peers().len() == fleet.len() - 1)
            && ["generate", "store"].iter().all(|what| !kitchen.capabilities().resolve(&CapFilter::new("grid", *what)).is_empty())
    })
    .await;
    Ok(fleet)
}

/// Looks again and again until `ready`, for half a minute at most.
async fn until(what: &str, ready: impl Fn() -> bool) {
    let limit = Instant::now() + Duration::from_secs(30);
    while !ready() {
        assert!(Instant::now() < limit, "waited half a minute in vain: {what}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}
