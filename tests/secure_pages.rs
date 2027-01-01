//! The files on the pages of `docs/secure/` that no example carries. `scripts/sync-snippets.py` copies each marked region onto its
//! page. Nothing here starts a node.

use mycelium::GossipConfig;

fn read(text: &str) -> GossipConfig {
    let (config, unknown) = GossipConfig::parse_file_text(text).expect("it parses");
    assert!(unknown.is_empty(), "the node does not read {unknown:?}");
    config.validate().expect("a node takes it");
    config
}

#[test]
fn the_egress_list_on_the_page_lets_out_what_it_names() {
    let c = read(include_str!("fixtures/pages/secure/egress.toml"));
    for (url, may) in [
        ("https://api.weather.example/v1/today", true),
        ("https://depot.riverside.example/", true),
        ("https://riverside.example/", true),
        ("https://weather.example/", false),
        ("https://api.weather.example.evil.test/", false),
    ] {
        assert_eq!(c.egress.permits_url(url), may, "{url}");
    }
    assert_eq!(c.egress_credentials.len(), 1);
}

#[test]
fn the_hosts_table_on_the_page_is_read() {
    let unit = mycelium::NodeCapabilityConfig::from_toml_str(include_str!("fixtures/pages/secure/hosts.toml")).expect("it parses");
    unit.validate().expect("a stem takes it");
}

/// The two tokens, and that the page's gateway would not be open.
#[cfg(feature = "tls")]
#[test]
fn the_gateway_on_the_page_has_two_tokens_and_https() {
    let c = read(include_str!("fixtures/pages/secure/gateway.toml"));
    let named: Vec<_> = c.gateway_named_tokens.iter().map(|t| (t.name.as_str(), t.scopes.join(","))).collect();
    assert_eq!(named, [("orders", "mcp:invoke".to_string()), ("dashboard", "fleet:read".to_string())]);
    assert!(c.gateway_tls.is_some());
}

#[cfg(feature = "compliance")]
#[test]
fn the_sign_on_table_on_the_page_maps_two_groups() {
    let c = read(include_str!("fixtures/pages/secure/sign-on.toml"));
    let oidc = c.oidc.expect("the table is read");
    assert_eq!(oidc.group_scopes["auditors"], ["audit:read"]);
    assert_eq!(oidc.group_scopes.len(), 2);
}
