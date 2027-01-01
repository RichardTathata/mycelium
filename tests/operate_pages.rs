//! The files and the code on the pages of `docs/operate/` that no example carries. `scripts/sync-snippets.py` copies each
//! marked region onto its page. The nodes here are made and never started.

use mycelium::control::Profile;
use mycelium::{GossipAgent, GossipConfig, NodeId};

fn read(text: &str) -> GossipConfig {
    let (config, unknown) = GossipConfig::parse_file_text(text).expect("it parses");
    assert!(unknown.is_empty(), "the node does not read {unknown:?}");
    config.validate().expect("a node takes it");
    config
}

#[test]
fn the_configuration_on_the_page_is_read_whole() {
    let config = read(include_str!("fixtures/pages/node.toml"));
    assert_eq!((config.bind_port, config.http_port), (7946, Some(8300)));
    assert_eq!(config.bootstrap_peers.len(), 2);
    assert!(config.persistence.is_some());
}

/// The rules the tuning page states, on the file it shows.
#[test]
fn the_configuration_for_hundreds_of_nodes_keeps_the_pages_rules() {
    let c = read(include_str!("fixtures/pages/hundreds-of-nodes.toml"));
    assert!(c.reconnect_backoff_secs < c.health_check_interval_secs - 2);
    assert!(c.propagation_window_secs >= c.health_check_interval_secs * c.peer_eviction_intervals);
    assert!(2u64.pow(u32::from(c.default_ttl)) >= 1000);
}

#[tokio::test]
async fn a_running_node_takes_new_settings() -> Result<(), Box<dyn std::error::Error>> {
    let agent = GossipAgent::new(NodeId::new("127.0.0.1", 7946)?, GossipConfig::default());
    // ANCHOR: live-tuning
    agent.set_writer_channel_depth(4096);                  // for connections made from now on
    agent.set_max_inbound_frames_per_sec(500);             // from each peer; 0 is no limit
    agent.set_health_check_interval_secs(30)?;             // refused above 3600, and then nothing changes
    agent.set_reconnect_backoff_secs(10)?;                 // refused above 300
    // ANCHOR_END: live-tuning
    assert_eq!(agent.hot_tunables().1, 4096);
    assert_eq!(agent.timing_tunables(), (30, 10));
    assert!(agent.set_reconnect_backoff_secs(301).is_err());
    assert_eq!(agent.timing_tunables(), (30, 10));
    Ok(())
}

#[tokio::test]
async fn a_control_profile_is_stepped() {
    let agent = GossipAgent::new(NodeId::new("127.0.0.1", 7946).unwrap(), GossipConfig::default());
    assert_eq!(agent.control_profile(), Profile::Legacy);
    // ANCHOR: observe
    agent.set_control_profile(Profile::Observe);      // act as before, and count what would have waited
    let would_have_waited = agent.control_would_hold_count();
    // ANCHOR_END: observe
    assert_eq!((agent.control_profile(), would_have_waited), (Profile::Observe, 0));
}

/// The two unit files fit each other, and a changed name is found before anything runs.
#[test]
fn the_unit_files_on_the_page_fit_and_a_changed_name_does_not() {
    use mycelium::wire_check::{check, CheckOptions, Unit};
    use mycelium::NodeCapabilityConfig;
    let unit = |name: &str, text: &str| Unit { name: name.into(), config: NodeCapabilityConfig::from_toml_str(text).expect(name) };
    let (scales, kitchen) = (include_str!("fixtures/pages/garden/scales.toml"), include_str!("fixtures/pages/garden/kitchen.toml"));

    let report = check(&[unit("scales", scales), unit("kitchen", kitchen)], &[], &CheckOptions::default());
    assert_eq!(report.exit_code(), 0, "{}", report.render_text());

    let renamed = scales.replace("\"weigh\"", "\"scale\"");
    let report = check(&[unit("scales", &renamed), unit("kitchen", kitchen)], &[], &CheckOptions::default());
    assert_eq!(report.exit_code(), 1);
    assert!(report.render_text().contains("unwired requirement"), "{}", report.render_text());
}

#[test]
fn the_schedule_on_the_page_is_read() {
    let unit = mycelium::NodeCapabilityConfig::from_toml_str(include_str!("fixtures/pages/schedule.toml")).expect("it parses");
    unit.validate().expect("a node takes it");
}
