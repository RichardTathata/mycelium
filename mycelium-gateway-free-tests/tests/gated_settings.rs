//! **A setting that this build cannot honour is refused, or stands on a list that says why it does no harm.**
//!
//! `mycelium` is built here with none of its features. `docs/reference/configuration.md` says of each field which feature it needs; every field that
//! needs one is in exactly one of the two lists below, and each of the first is set and refused by its name. So a new field with a feature in
//! its row fails this test until somebody has decided which it is.

use mycelium::{GossipAgent, GossipConfig, GossipError, NodeId};
use std::collections::BTreeSet;

/// The field, and a configuration that sets it, in the file's own form.
const REFUSED: &[(&str, &str)] = &[
    ("http_port", "http_port = 8300"),
    ("gateway_tls", "[gateway_tls]\ncert_pem_path = \"c.pem\"\nkey_pem_path = \"k.pem\""),
    ("gateway_scoped_tokens", "[[gateway_scoped_tokens]]\ntoken = \"t\"\nscopes = [\"*\"]"),
    ("gateway_named_tokens", "[[gateway_named_tokens]]\nname = \"ops\"\ntoken = \"t\"\nscopes = [\"*\"]"),
    ("gateway_consent_principals", "[[gateway_consent_principals]]\nname = \"decider\"\nscopes = [\"grant:issue\"]\nsigned_with = \"tty\""),
    ("gateway_a2a", "gateway_a2a = true"),
    ("gateway_a2a_default_skill", "gateway_a2a_default_skill = \"depot/dispatch\""),
    ("protected_rpc_kinds", "protected_rpc_kinds = [\"depot.custom\"]"),
    ("gateway_mint_call_mandates", "gateway_mint_call_mandates = true"),
    ("consensus_require_electorate", "consensus_require_electorate = true"),
    ("consensus_electorate", "consensus_electorate = \"council\""),
    ("authority", "[authority]\ndeclarations = \"units\"\nunit = \"purchaser\"\njournal = \"evidence.journal\""),
    ("egress_credentials", "[[egress_credentials]]\nname = \"api\"\nhost = \"api.example\"\nform = \"bearer\"\nvalue_env = \"API_TOKEN\""),
    ("mcp_bridge", "[[mcp_bridge]]\nurl = \"http://127.0.0.1:9000/mcp\""),
    ("oidc", "[oidc]\nissuer = \"https://idp.example\"\naudience = \"mycelium\""),
    ("tls", "[tls]\nauto_cert_dir = \"tls\""),
    ("membership_authorities", "membership_authorities = [\"pair:abababababababababababababababababababababababababababababababab\"]"),
    ("capability_authorities", "capability_authorities = [\"pair:abababababababababababababababababababababababababababababababab\"]"),
];

/// Read and without effect in a build that lacks the feature, and why nobody is less safe for it.
const HARMLESS: &[(&str, &str)] = &[
    ("evidence_ack_timeout_ms", "a wait; no evidence journal in this build"),
    ("audit_witness_secs", "how often this node notes how far others' audit streams go; set by default, and this build keeps no audit log"),
    ("evidence_refusals_per_minute", "a bound on records that this build does not write"),
    ("topology_policies", "shapes proposals, which this build does not make"),
    ("http_addr", "no gateway listens"),
    ("bulk_fetch_timeout_secs", "nothing is fetched"),
    ("max_concurrent_bulk_handlers", "nothing is served"),
    ("gateway_auth_token", "no gateway to close"),
    ("gateway_allow_unauthenticated", "no gateway to open"),
    ("gateway_cors_origins", "no gateway; refused without `http_port` in any build"),
    ("gateway_max_connections", "no gateway"),
    ("gateway_accept_unnamed_decisions", "no door that takes a decision"),
    ("gateway_identity_issuer", "names principals of a gateway that is not there"),
    ("require_identity_proofs", "true by default; without `[tls]` there is no identity to prove, and the start says that gossip is plaintext"),
    ("call_mandate_ttl_secs", "a span of mandates, which are refused here"),
    ("cancel_answer_timeout_ms", "a wait for an answer that nobody asks"),
    ("max_drain_secs", "a span of mandates, which are refused here"),
    ("grant_retention_secs", "a span of records that this build does not write"),
    ("collect_expired_records", "collects records that this build does not write"),
    ("consensus_record_acceptance_group", "the form of a record that this build does not write"),
    ("egress", "every outbound client is the gateway feature's"),
];

fn gated() -> BTreeSet<String> {
    let doc = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../docs/reference/configuration.md")).unwrap();
    doc.lines()
        .filter(|l| l.contains("<a id=\""))
        .filter_map(|l| {
            let mut cells = l.trim_start_matches('|').split('|').map(str::trim);
            let (field, _, feature) = (cells.next()?, cells.next()?, cells.next()?);
            (!feature.starts_with('—') && !field.contains('.')).then(|| field.to_string())
        })
        .collect()
}

#[test]
fn every_field_that_needs_a_feature_is_refused_or_says_why_not() {
    let gated = gated();
    assert!(gated.len() > 30, "the table is read: {gated:?}");
    let listed: Vec<String> = REFUSED.iter().chain(HARMLESS).map(|(f, _)| f.to_string()).collect();
    let set: BTreeSet<String> = listed.iter().cloned().collect();
    assert_eq!(listed.len(), set.len(), "a field stands in one list, once");
    assert_eq!(gated.difference(&set).collect::<Vec<_>>(), Vec::<&String>::new(), "fields that need a feature, in neither list");
    assert_eq!(set.difference(&gated).collect::<Vec<_>>(), Vec::<&String>::new(), "listed, and their rows name no feature");
}

#[tokio::test]
async fn each_setting_this_build_cannot_honour_refuses_the_start_by_its_name() {
    let mut wrong = Vec::new();
    for (field, text) in REFUSED {
        let port = mycelium::test_util::alloc_port();
        let cfg: GossipConfig = match GossipConfig::parse_file_text(&format!("bind_port = {port}\n{text}\n")) {
            Ok((cfg, unknown)) => { assert!(unknown.is_empty(), "{field}: {unknown:?}"); cfg }
            Err(e) => { wrong.push(format!("{field}: does not parse: {e}")); continue }
        };
        let agent = GossipAgent::new(NodeId::new("127.0.0.1", port).unwrap(), cfg);
        match agent.start().await {
            Err(GossipError::InvalidField { field: f, .. }) if f == *field => {}
            other => wrong.push(format!("{field}: {other:?}")),
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}
