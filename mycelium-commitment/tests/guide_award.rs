//! Chapter 24's award example (`docs/guide/24-commitments.md`, "And a pure rule over forgeable inputs checks
//! nothing"), compiled and run. The chapter quotes the region between the `guide:24` markers byte for byte, and
//! `the_chapter_quotes_the_compiled_example` holds it to that: a change to the API that breaks the example breaks
//! this build, and a change to the chapter's block that this file does not carry fails the test (the engineering
//! review's §9 low batch, R26: the block did not compile and did not use the checked path).

use std::sync::Arc;

use mycelium::{GossipAgent, GossipConfig, NodeId};
use mycelium_commitment::{Offer, verify_award};

// guide:24:begin
use std::collections::HashMap;

use ed25519_dalek::SigningKey;
use mycelium_commitment::{AwardRule, Awarded, CommitmentRefusal, ContractNet};

/// `hub` announces a pickup, `driver` offers on it, and `hub` awards it on the checked path. `directory` maps a
/// participant to the key it signs with; where that comes from is the identity layer's question.
async fn award_pickup(
    hub: &ContractNet, hub_key: &SigningKey,
    driver: &ContractNet, driver_key: &SigningKey,
    directory: &HashMap<String, [u8; 32]>, now: u64, deadline: u64,
) -> Result<Awarded, CommitmentRefusal> {
    // Keep what this returns: the close and the award are about this text, and so is the declarer after a restart.
    let pickup = hub.announce_signed("pickup-9", "2 crates", "delivered before 15:00", deadline, Some(hub_key), now)?;

    // The participant reads the announcement the hub signed, judges its terms, and signs an offer on that text.
    let seen = driver.announcement_of_verified("pickup-9", "hub", |p| directory.get(p).copied())
        .ok_or(CommitmentRefusal::AnnouncementUnproven)?;
    driver.offer_signed(&seen, "2 km", Some(driver_key), now)?;

    // At or after the deadline the declarer closes, signed: the close names the offers that arrived in time.
    hub.close(&pickup, Some(hub_key), deadline)?;
    // The checked path: the announcement you hold and the close must verify under the key of the declarer *you* name
    // ("hub"), only offers on it that their participants signed are candidates, and only an award "hub" signed counts.
    let plan = hub.plan_award_verified(&pickup, AwardRule::LowestParticipant, deadline, "hub",
        |p| directory.get(p).copied())?;
    let fleet = hub.fleet_id()?;                        // every signature is for one fleet: this node's
    hub.commit_award(plan.signed(fleet, hub_key)).await   // signed too, so `verify_award` can check the declarer
}
// guide:24:end

const CHAPTER: &str = include_str!("../../docs/guide/24-commitments.md");
const THIS_FILE: &str = include_str!("guide_award.rs");

#[test]
fn the_chapter_quotes_the_compiled_example() {
    let begin = THIS_FILE.find("// guide:24:begin\n").expect("the begin marker") + "// guide:24:begin\n".len();
    let end = THIS_FILE.find("// guide:24:end").expect("the end marker");
    let quoted = format!("```rust\n{}```", &THIS_FILE[begin..end]);
    assert!(
        CHAPTER.contains(&quoted),
        "docs/guide/24-commitments.md must carry this file's guide:24 region as one ```rust block, byte for byte:\n{quoted}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_example_awards_the_signed_offer_and_not_a_forged_one() {
    let port = mycelium::test_util::alloc_port();
    let mut cfg = GossipConfig::default();
    cfg.bind_port = port;
    let cert_dir = std::env::temp_dir().join(format!("myc-cn-guide-{port}"));
    let _ = std::fs::remove_dir_all(&cert_dir);
    let mut tls = mycelium::config::TlsConfig::default();
    tls.auto_cert_dir = cert_dir.clone();
    cfg.tls = Some(tls);   // a signature is made in a fleet, which the node's CA certificate names
    let agent = Arc::new(GossipAgent::new(NodeId::new("127.0.0.1", port).unwrap(), cfg));
    agent.start().await.expect("the node starts");

    let hub = ContractNet::new(Arc::clone(&agent), "hub");
    let driver = ContractNet::new(Arc::clone(&agent), "driver-b");
    let (hub_key, driver_key) = (SigningKey::from_bytes(&[61u8; 32]), SigningKey::from_bytes(&[62u8; 32]));
    let directory: HashMap<String, [u8; 32]> = [
        ("hub".to_string(), hub_key.verifying_key().to_bytes()),
        ("driver-b".to_string(), driver_key.verifying_key().to_bytes()),
        ("driver-a".to_string(), SigningKey::from_bytes(&[63u8; 32]).verifying_key().to_bytes()),
    ]
    .into_iter()
    .collect();

    // A member posts an offer naming `driver-a` (who sorts lowest) under a key that is not driver-a's. It lands
    // before the close, so the close names it — and the checked path still does not award it.
    let (now, deadline) = (1_000, 2_000);
    let pickup = hub.announce_signed("pickup-9", "2 crates", "delivered before 15:00", deadline, Some(&hub_key), now).expect("announced");
    let o = Offer {
        requirement: "pickup-9".into(), announcement_sha256: pickup.sha256(), participant: "driver-a".into(), bid: "0 km".into(), offered_at_ms: now,
        signature: None,
    };
    let fleet = hub.fleet_id().expect("a [tls] node");
    let forged = o.signed(fleet, &SigningKey::from_bytes(&[99u8; 32]));
    agent.kv().append("cn/pickup-9/offers", serde_json::to_vec(&forged).unwrap());

    let awarded = award_pickup(&hub, &hub_key, &driver, &driver_key, &directory, now, deadline).await.expect("awarded");
    assert_eq!(awarded.award.participant, "driver-b", "only an offer its participant signed is a candidate");
    assert!(verify_award(&awarded.award, fleet, &hub_key.verifying_key().to_bytes()), "the award verifies under the hub's key");
    assert!(!awarded.award.close_sha256.is_empty(), "and names the close it was chosen from");
    agent.shutdown().await;
    let _ = std::fs::remove_dir_all(&cert_dir);
}
