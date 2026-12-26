//! The settings types an embedder builds are `#[non_exhaustive]` (`docs/guide/deprecations.md` §266), so a setting
//! added later breaks no caller. The attribute has no effect inside the crate that defines a type, so this is checked
//! from outside: the list below is read against the sources, and each type of `mycelium`, `mycelium-core`,
//! `mycelium-tuple-space` and `mycelium-blackboard` is built here by the documented pattern. The other companions'
//! types are built in their own `tests/settings_types.rs`.
//!
//! Second, that a type's constructor and its unit-file or configuration defaults are one thing: `X::new(required)`
//! equals the value read from a file naming only the required keys.

use std::path::{Path, PathBuf};
use std::time::Duration;

use mycelium::capability_config::ExposureDecl;
use mycelium::{
    ActivationDecl, AuthorityConfig, CapDecl, CapabilityProbeEntry, ConfineDecl, CredentialBinding, CredentialForm,
    EgressDecl, EgressPolicy, FilterDecl, GossipConfig, GroupDecl, GroupTopologyPolicy, HostsDecl,
    MandateDecl, NodeCapabilityConfig, PersistenceConfig, PresenceDecl, ServeDecl, SyncMode,
};

/// Every settings type, by the file that defines it. A new one is added here.
const SETTINGS: &[(&str, &[&str])] = &[
    (
        "mycelium-core/src/config.rs",
        &[
            "GossipConfig", "TlsConfig", "GatewayTlsConfig", "OidcConfig", "McpBridgeConfig", "GatewayConsentPrincipal",
            "PersistenceConfig", "AuthorityConfig", "GroupTopologyPolicy", "EgressPolicy", "CredentialBinding",
            "GatewayToken", "GatewayNamedToken",
        ],
    ),
    ("mycelium-core/src/decision.rs", &["SinkConfig"]),
    ("mycelium-core/src/signal.rs", &["OpacityHint"]),
    ("src/agent/action_evaluator.rs", &["Rule"]),
    ("src/agent/host_policy.rs", &["HostPolicy"]),
    ("src/agent/state_machine.rs", &["AgentPolicy"]),
    (
        "src/capability_config.rs",
        &[
            "NodeCapabilityConfig", "RuleDecl", "ExposureDecl", "HostsDecl", "ServeDecl", "ActivationDecl", "ConfineDecl",
            "EgressDecl", "ScheduleDecl", "PresenceDecl", "CapabilityProbeEntry", "FilterDecl", "CapDecl", "GroupDecl",
            "MandateDecl",
        ],
    ),
    ("src/consensus.rs", &["ConsensusConfig"]),
    ("src/control.rs", &["ConfidenceBound"]),
    ("src/declare.rs", &["WatchConfig"]),
    ("src/faults.rs", &["Options"]),
    ("src/federation.rs", &["PartnerTrust"]),
    ("src/federation/call.rs", &["CallPolicy"]),
    ("src/knowledge/resolution.rs", &["ReaderPolicy"]),
    ("src/mandate/handover.rs", &["IncumbencyRules"]),
    ("src/wire_check.rs", &["CheckOptions"]),
    ("mycelium-agentfacts/src/lib.rs", &["FactsOptions"]),
    ("mycelium-blackboard/src/lib.rs", &["BoardConfig"]),
    ("mycelium-reason/src/route.rs", &["RouterConfig", "ModelProfile"]),
    ("mycelium-tuple-space/src/lib.rs", &["TupleConfig"]),
    ("mycelium-wasm-host/src/activation_egress.rs", &["ProxyLimits", "ProxyOptions"]),
    ("mycelium-wasm-host/src/librarian.rs", &["LibrarianConfig"]),
    ("mycelium-wasm-host/src/provisioner.rs", &["SupervisionPolicy"]),
    ("mycelium-wasm-host/src/runtime.rs", &["FuelPolicy"]),
    ("mycelium-wasm-host/src/stem.rs", &["StemOptions"]),
    ("mycelium-wiki/src/agent.rs", &["WikiConfig", "CuratorBrain"]),
    ("mycelium-wiki/src/git_store.rs", &["GitStoreConfig"]),
    ("mycelium-wiki/src/sink.rs", &["GitMirrorConfig"]),
];

/// Is `pub struct {name}` in `source` under a `#[non_exhaustive]` line of its own? `None`: no such struct.
fn is_non_exhaustive(source: &str, name: &str) -> Option<bool> {
    let lines: Vec<&str> = source.lines().map(str::trim).collect();
    let declares = |l: &str| {
        l.strip_prefix("pub struct ")
            .and_then(|r| r.strip_prefix(name))
            .is_some_and(|r| r.starts_with([' ', '<', '{', '(', ';']))
    };
    let at = lines.iter().position(|l| declares(l))?;
    // The attributes and doc lines above it, up to the blank line or closing brace that ends the item before.
    Some(lines[..at].iter().rev().take_while(|l| !l.is_empty() && !l.starts_with('}')).any(|l| *l == "#[non_exhaustive]"))
}

#[test]
fn every_settings_type_is_non_exhaustive() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut wrong = Vec::new();
    for (file, names) in SETTINGS {
        let source = std::fs::read_to_string(root.join(file)).unwrap_or_else(|e| panic!("{file}: {e}"));
        for name in *names {
            match is_non_exhaustive(&source, name) {
                Some(true) => {}
                Some(false) => wrong.push(format!("{file}: {name} lost #[non_exhaustive]")),
                None => wrong.push(format!("{file}: no `pub struct {name}`: moved or renamed, so update this list")),
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn the_attribute_check_sees_a_missing_attribute() {
    let marked = "/// Doc.\n#[derive(Clone)]\n#[non_exhaustive]\npub struct A {\n}\n\npub struct AB {\n}\n";
    assert_eq!(is_non_exhaustive(marked, "A"), Some(true));
    assert_eq!(is_non_exhaustive(marked, "AB"), Some(false), "an attribute on the item above does not count");
    assert_eq!(is_non_exhaustive("// #[non_exhaustive]\npub struct A {\n}\n", "A"), Some(false), "nor does a comment");
    assert_eq!(is_non_exhaustive(marked, "B"), None);
}

/// `X::default()`, then assignment.
#[test]
fn a_type_with_a_default_is_built_by_assignment() {
    let mut topology = GroupTopologyPolicy::default();
    topology.spread_depth = Some(1);
    let mut egress = EgressPolicy::default();
    egress.allow_hosts = vec![".internal".into()];
    let mut sink = mycelium::decision::SinkConfig::default();
    sink.max_records = 16;
    let mut hint = mycelium::signal::OpacityHint::default();
    hint.threshold = 0.5;
    let mut agent = mycelium::AgentPolicy::default();
    agent.max_turns = Some(3);
    let mut calls = mycelium::federation::call::CallPolicy::default();
    calls.max_in_flight_per_partner = 4;
    let mut bound = mycelium::control::ConfidenceBound::default();
    bound.min_peers_heard = 2;
    let mut incumbency = mycelium::mandate::handover::IncumbencyRules::default();
    incumbency.max_consecutive_terms = Some(2);
    let mut check = mycelium::wire_check::CheckOptions::default();
    check.strict_deployed = true;
    let mut faults = mycelium::faults::Options::default();
    faults.seed = 7;
    let mut tuples = mycelium_tuple_space::TupleConfig::default();
    tuples.high_watermark = 8;
    let mut board = mycelium_blackboard::BoardConfig::default();
    board.high_watermark = Some(8);

    let _ = (sink, hint, agent, calls, bound, incumbency, check, faults, tuples, board);

    let mut egress_table = EgressDecl::default();
    egress_table.hosts = vec!["https://api.example.com".into()];
    let mut confine = ConfineDecl::default();
    confine.egress = Some(egress_table);
    let mut hosts = HostsDecl::default();
    hosts.kinds = vec!["blob".into()];
    let mut exposure = ExposureDecl::default();
    exposure.max_unresolved = Some(1);
    let mut unit = NodeCapabilityConfig::default();
    unit.hosts = Some(hosts);
    assert!(unit.capabilities.is_empty() && confine.egress.is_some() && exposure.max_unresolved == Some(1));

    let mut node = GossipConfig::default();
    node.egress = egress;
    node.topology_policies.insert("g".into(), topology);
    assert!(node.egress.permits_host("a.internal") && !node.egress.permits_host("example.com"));
}

/// Those behind a feature.
#[cfg(feature = "consensus")]
#[test]
fn a_consensus_round_is_built_by_assignment() {
    let mut round = mycelium::ConsensusConfig::default();
    round.max_ballots = 6;
    assert_eq!(round.quorum_size, 0);
}

#[cfg(feature = "gateway")]
#[test]
fn a_declaration_takes_its_gateway_and_project_in_new() {
    let mut watch = mycelium::declare::WatchConfig::new("http://127.0.0.1:8300", "project");
    assert_eq!((watch.token.as_deref(), watch.interval_secs, watch.lease_secs), (None, 30, None), "as `mycelium declare`");
    watch.lease_secs = Some(90);
    let _ = watch;
}

#[cfg(feature = "tls")]
#[test]
fn a_tls_builds_settings_are_built_by_the_pattern() {
    let mut reader = mycelium::knowledge::resolution::ReaderPolicy::default();
    reader.min_supporting = 2;
    assert_eq!(reader.min_independent, 1);
}

/// `X::new(required)`, then assignment: a partner is trusted as `TrustBundle::trusting` trusts one.
#[test]
fn a_type_with_a_required_choice_takes_it_in_new() {
    use mycelium::federation::{DomainId, PartnerTrust, TrustBundle};
    let domain = DomainId::new("beta.example").unwrap();
    let mut partner = PartnerTrust::new(domain.clone(), [7; 32]);
    assert_eq!(TrustBundle::trusting([(domain, [7; 32])]).partners, vec![partner.clone()]);
    partner.tls_spki_sha256 = vec![[9; 32]];
    assert!(!partner.revoked);
}

/// `file`, a TOML table naming only the required keys, reads as `built` — compared as printed, since not every type has
/// `PartialEq`. (Two of them redact a secret's value in `Debug`, never whether it is set, and none is set here.)
fn reads_as<T: serde::de::DeserializeOwned + std::fmt::Debug>(file: &str, built: T) {
    let read: T = toml::from_str(file).unwrap_or_else(|e| panic!("{file}: {e}"));
    assert_eq!(format!("{read:?}"), format!("{built:?}"), "a file naming only the required keys: {file}");
}

#[test]
fn a_constructors_defaults_are_the_files_defaults() {
    reads_as("base_path = \"/data\"", PersistenceConfig::new("/data"));
    reads_as("declarations = \"units\"\nunit = \"node\"\njournal = \"j\"", AuthorityConfig::new("units", "node", "j"));
    reads_as("name = \"m\"\nhost = \"h\"\nform = \"bearer\"", CredentialBinding::new("m", "h", CredentialForm::Bearer));
    let filter = || FilterDecl::new("a", "b");
    reads_as("token = \"t\"\nscopes = [\"kv:read\"]", mycelium::GatewayToken::new("t", vec!["kv:read".into()]));
    reads_as(
        "name = \"n\"\ntoken = \"t\"\nscopes = [\"kv:read\"]",
        mycelium::GatewayNamedToken::new("n", "t", vec!["kv:read".into()]),
    );
    reads_as("ns = \"a\"\nname = \"b\"", filter());
    reads_as("ns = \"a\"\nname = \"b\"", CapDecl::new("a", "b"));
    reads_as("ns = \"a\"\nname = \"b\"", CapabilityProbeEntry::new("a", "b"));
    reads_as("name = \"g\"\n[filter]\nns = \"a\"\nname = \"b\"", GroupDecl::new("g", filter()));
    reads_as("holder = \"h\"\nscope = \"s\"", MandateDecl::new("h", "s"));
    reads_as("ns = \"a\"\nname = \"b\"\nmin_providers = 2", PresenceDecl::new(filter(), 2));
    reads_as("name = \"m\"\nendpoint = \"http://e\"\nmodel = \"x\"", ServeDecl::new("m", "http://e", "x"));
    reads_as("ns = \"a\"\nname = \"b\"\ncommand = [\"true\"]", ActivationDecl::new("a", "b", vec!["true".into()]));
    reads_as(
        "id = \"s\"\nperiod_secs = 60\n[holders]\nns = \"a\"\nname = \"b\"",
        mycelium::capability_config::ScheduleDecl::new("s", 60, filter()),
    );
    // And the types built from `default()` that a file also fills: an empty table is the default.
    reads_as("", GroupTopologyPolicy::default());
    reads_as("", EgressPolicy::default());
    reads_as("", ConfineDecl::default());
    reads_as("", EgressDecl::default());
    reads_as("", HostsDecl::default());
    reads_as("", NodeCapabilityConfig::default());
    reads_as("", ExposureDecl::default());
}

/// An exposure rule written in Rust by the pattern, with only a threshold assigned, is one the policy accepts.
#[test]
fn an_exposure_rule_from_the_default_is_built() {
    let mut exposure = ExposureDecl::default();
    exposure.max_unresolved = Some(1);
    let mut rule = mycelium::RuleDecl::new("*", "*", "*");
    rule.exposure = Some(exposure);
    let built = rule.to_exposure_rule().expect("an exposure rule").expect("a scope the policy counts at");
    assert_eq!(built.limit, mycelium::exposure::ExposureLimit::new(Some(1), None, "enforcement_point").unwrap());
}

/// The values themselves, so a default moved in both places at once is still seen.
#[test]
fn the_required_choice_constructors_default_values() {
    let mut p = PersistenceConfig::new("/data");
    assert_eq!(p.base_path, PathBuf::from("/data"));
    assert_eq!((p.sync_mode, p.snapshot_wal_threshold, p.snapshot_interval_secs), (SyncMode::Async, 10_000, 300));
    assert_eq!(p.on_unreadable, mycelium::config::OnUnreadable::Refuse);
    p.sync_mode = SyncMode::Flush;
    let a = AuthorityConfig::new("units", "node", "j");
    assert_eq!((a.freshness_ms, a.skew_ms, a.scope), (120_000, 1_000, None));
    assert_eq!(Duration::from_secs(CapabilityProbeEntry::new("a", "b").ttl_secs), Duration::from_secs(30));
}
