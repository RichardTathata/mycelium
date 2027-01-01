//! The files on the pages of `docs/operate/`, read as a node reads them. `scripts/sync-snippets.py` copies each marked
//! region onto its page.

use mycelium::GossipConfig;

#[test]
fn the_configuration_on_the_page_is_read_whole() {
    let text = include_str!("fixtures/pages/node.toml");
    let (config, unknown) = GossipConfig::parse_file_text(text).expect("it parses");
    assert!(unknown.is_empty(), "the node does not read {unknown:?}");
    config.validate().expect("a node takes it");
    assert_eq!((config.bind_port, config.http_port), (7946, Some(8300)));
    assert_eq!(config.bootstrap_peers.len(), 2);
    assert!(config.persistence.is_some());
}
