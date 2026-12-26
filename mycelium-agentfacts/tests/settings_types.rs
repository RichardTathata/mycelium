//! This crate's settings type is built from outside it by the documented pattern (`docs/guide/deprecations.md` §266).
//! That it keeps `#[non_exhaustive]` is checked in the root crate's `tests/settings_types.rs`.

#[test]
fn facts_options_are_built_by_assignment() {
    let mut opts = mycelium_agentfacts::FactsOptions::default();
    opts.ttl_secs = 300;
    opts.locality = Some("eu-west".into());
    assert!(opts.endpoints.is_empty() && opts.revocation.is_none());
}
