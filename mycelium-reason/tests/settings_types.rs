//! This crate's settings types are built from outside it by the documented pattern (`docs/guide/deprecations.md` §266).
//! That they keep `#[non_exhaustive]` is checked in the root crate's `tests/settings_types.rs`.

#[test]
fn a_router_config_is_built_by_assignment() {
    let mut cfg = mycelium_reason::RouterConfig::default();
    cfg.max_attempts = 2;
    assert_eq!(cfg.call_timeout, std::time::Duration::from_secs(30));
}

#[cfg(feature = "llm")]
#[test]
fn a_model_profile_takes_the_model_in_new() {
    let mut profile = mycelium_reason::ModelProfile::new("m");
    profile.ctx_window = Some(8192);
    assert!(profile.family.is_none() && profile.extra.is_empty());
}
