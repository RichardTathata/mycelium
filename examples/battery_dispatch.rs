//! **Battery dispatch** — three nodes agree who steers the town's battery, and the battery checks for itself.
//!
//! ```text
//! cargo run --example battery_dispatch
//! ```
//!
//! Three nodes of Riverside's power co-op: the school's roof, the bakery and the kitchen. They form a council with a fixed list
//! of voters, choose a dispatcher, share one lock, agree on a limit, and let two feeders decide together. At the end one of them
//! stops, and the other two still decide. The page that walks through the run is `docs/examples/battery-dispatch.md`.
//!
//! The run panics if something is decided without the council, if two nodes hold the lock, or if the battery obeys an order that
//! is out of date.

use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use mycelium::{
    ConsensusConfig, ConsensusListenerHandle, ConsensusResult, ConsistencyError, GossipAgent, GossipConfig, GroupQuorum, Leadership, LeadershipBasis,
    NodeId, PersistenceConfig,
};

#[path = "../tests/support/ports.rs"]
mod ports;

type Error = Box<dyn std::error::Error>;

const COUNCIL: &str = "council";

// ANCHOR: battery
/// The battery. It trusts nobody's word that they are in charge: it remembers the highest number it has seen.
#[derive(Default)]
struct Battery {
    highest: u64,
    orders:  Vec<&'static str>,
}

impl Battery {
    fn order(&mut self, token: u64, what: &'static str) -> Result<(), &'static str> {
        if token < self.highest {
            return Err("this order is out of date");
        }
        self.highest = token;
        self.orders.push(what);
        Ok(())
    }
}
// ANCHOR_END: battery

#[tokio::main]
async fn main() -> Result<(), Error> {
    let disk = std::env::temp_dir().join(format!("battery-dispatch-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&disk);
    let names = ["roof", "bakery", "kitchen"];
    let (nodes, _listeners) = start_three(&names, &disk).await?;
    let (roof, bakery, kitchen) = (&nodes[0], &nodes[1], &nodes[2]);

    // ── 1. no council yet ───────────────────────────────────────────────────────────────────────
    // ANCHOR: refused
    let early = bakery.consensus().distributed_lock("battery", Duration::from_secs(20)).await;
    assert!(matches!(early, Err(ConsistencyError::ElectorateNotGoverned { .. })), "no council, no lock");
    println!("[bakery] wanted the battery: refused, since nobody has said who decides");
    // ANCHOR_END: refused

    // ── 2. the council ──────────────────────────────────────────────────────────────────────────
    // ANCHOR: council
    for node in &nodes {
        node.mesh().join_group(COUNCIL);
    }
    until("each node sees three members", || nodes.iter().all(|n| n.mesh().group_members(COUNCIL).len() == 3)).await;
    let council = roof.declare_electorate(COUNCIL, true).await?;
    assert_eq!(council.members.len(), 3, "every member has accepted the list");
    println!("[council] {} members, and the list is fixed", council.members.len());
    // ANCHOR_END: council
    until("each node knows the council", || nodes.iter().all(|n| n.electorate(COUNCIL).is_some())).await;

    // ── 3. a dispatcher ─────────────────────────────────────────────────────────────────────────
    // ANCHOR: leader
    let chosen = leader(roof).await?;
    let seen = leader(kitchen).await?;
    assert_eq!((&chosen.leader, chosen.basis), (roof.node_id(), LeadershipBasis::Decided));
    assert_eq!(seen.leader, chosen.leader, "the kitchen asks later and is told the same name");
    println!("[council] the roof steers the battery, and the kitchen knows it");
    // ANCHOR_END: leader

    // ── 4. one at a time, and the battery checks ────────────────────────────────────────────────
    let mut battery = Battery::default();
    // ANCHOR: lock
    let locks = roof.consensus().locks();
    let first = locks.lock("battery", Duration::from_secs(60), Duration::from_secs(20)).await?;
    let second = loop {
        match bakery.consensus().distributed_lock("battery", Duration::from_secs(20)).await {
            Err(ConsistencyError::Timeout { .. }) => continue, // nobody knows: ask again
            other => break other,
        }
    };
    assert!(matches!(second, Err(ConsistencyError::Superseded)), "the roof has the lock, so the bakery does not");
    let old = first.token;
    battery.order(old, "charge")?;
    first.release();

    let next = bakery.consensus().locks().lock("battery", Duration::from_secs(20), Duration::from_secs(20)).await?;
    assert!(next.token > old, "a later holder has a higher number");
    battery.order(next.token, "stop charging")?;
    // ANCHOR_END: lock
    println!("[battery] charge, then stop charging: two holders, one after the other");

    // ANCHOR: late
    let late = battery.order(old, "charge at full power");
    assert_eq!(late, Err("this order is out of date"));
    assert_eq!(battery.orders, ["charge", "stop charging"]);
    println!("[battery] refused an order from before: {}", late.unwrap_err());
    // ANCHOR_END: late
    next.release();

    // ── 5. a limit that everybody reads the same ────────────────────────────────────────────────
    // ANCHOR: limit
    decide(roof, "battery/limit", "40 kW").await?;
    until("the kitchen reads the limit", || kitchen.consensus().consistent_get("battery/limit").is_some()).await;
    assert_eq!(kitchen.consensus().consistent_get("battery/limit").as_deref(), Some(&b"40 kW"[..]));
    println!("[kitchen] reads the limit: 40 kW");
    // ANCHOR_END: limit

    // ── 6. two feeders, each with its own say ───────────────────────────────────────────────────
    roof.mesh().join_group("feeder-north");
    bakery.mesh().join_group("feeder-north");
    kitchen.mesh().join_group("feeder-south");
    until("the members of both feeders are known", || {
        nodes.iter().all(|n| n.mesh().group_members("feeder-north").len() == 2 && n.mesh().group_members("feeder-south").len() == 1)
    })
    .await;
    // ANCHOR: feeders
    let both = vec![
        GroupQuorum { group: "feeder-north".into(), quorum: 0.5, veto: false },
        GroupQuorum { group: "feeder-south".into(), quorum: 0.5, veto: false },
    ];
    let joined = roof.consensus().cross_group_propose("feeders/saturday", "connect them".into(), both, patient()).await;
    assert!(matches!(joined, ConsensusResult::Committed { .. }), "both feeders agree: {joined:?}");
    println!("[feeders] north and south both agree to connect on Saturday");
    // ANCHOR_END: feeders

    // ── 7. one member stops ─────────────────────────────────────────────────────────────────────
    // ANCHOR: two-of-three
    kitchen.shutdown().await;
    decide(bakery, "battery/reserve", "10 kWh").await?;
    println!("[council] the kitchen is off, and two of three still decide: reserve 10 kWh");
    // ANCHOR_END: two-of-three

    roof.shutdown().await;
    bakery.shutdown().await;
    let _ = std::fs::remove_dir_all(&disk);
    println!("All assertions passed: the council decided, and the battery checked.");
    Ok(())
}

// ANCHOR: decide
/// Decides `value`, and asks again when nobody knows whether it was decided. Asking for the same value again does no harm.
async fn decide(node: &GossipAgent, key: &str, value: &'static str) -> Result<(), ConsistencyError> {
    for _ in 0..5 {
        match node.consensus().consistent_set(key, value).await {
            Err(ConsistencyError::Timeout { .. }) => continue,
            other => return other,
        }
    }
    node.consensus().consistent_set(key, value).await
}
// ANCHOR_END: decide

/// Who leads the council, asked again when nobody knows.
async fn leader(node: &GossipAgent) -> Result<Leadership, ConsistencyError> {
    for _ in 0..5 {
        match node.consensus().elect_leader_receipt(COUNCIL).await {
            Err(ConsistencyError::Timeout { .. }) => continue,
            other => return other,
        }
    }
    node.consensus().elect_leader_receipt(COUNCIL).await
}

/// More rounds than the three that are usual, for a slow machine.
fn patient() -> ConsensusConfig {
    let mut config = ConsensusConfig::default();
    config.max_ballots = 6;
    config
}

/// Three nodes that know each other. Each keeps its votes on a disk of its own, and each votes.
async fn start_three(names: &[&str], disk: &Path) -> Result<(Vec<Arc<GossipAgent>>, Vec<ConsensusListenerHandle>), Error> {
    let (mut nodes, mut listeners): (Vec<Arc<GossipAgent>>, Vec<_>) = (Vec::new(), Vec::new());
    for name in names {
        // ANCHOR: node
        let port = ports::alloc_port();
        let mut config = GossipConfig::default();
        config.bind_port = port;
        config.bootstrap_peers = nodes.iter().map(|n| n.node_id().clone()).collect();
        config.persistence = Some(PersistenceConfig::new(disk.join(name))); // a vote must not be forgotten
        config.consensus_require_electorate = true; // no lock, leader or value without a council
        let node = Arc::new(GossipAgent::new(NodeId::new("127.0.0.1", port)?, config));
        node.start().await?;
        listeners.push(node.consensus().start_consensus_listener(ConsensusConfig::default())); // this node votes
        // ANCHOR_END: node
        nodes.push(node);
    }
    until("every node knows the other two", || nodes.iter().all(|n| n.peers().len() == 2)).await;
    Ok((nodes, listeners))
}

/// Looks again and again until `ready`, for half a minute at most.
async fn until(what: &str, ready: impl Fn() -> bool) {
    let limit = Instant::now() + Duration::from_secs(30);
    while !ready() {
        assert!(Instant::now() < limit, "waited half a minute in vain: {what}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}
