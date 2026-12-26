//! This crate's settings types are built from outside it by the documented pattern (`docs/guide/deprecations.md` §266).
//! That they keep `#[non_exhaustive]` is checked in the root crate's `tests/settings_types.rs`.

#[cfg(feature = "control-plane")]
#[test]
fn the_control_planes_settings_are_built_by_the_pattern() {
    let mut cfg = mycelium_wiki::WikiConfig::new("ops");
    cfg.drain_interval = std::time::Duration::from_millis(50);
    assert_eq!(&*cfg.group, "ops");
    let mut brain = mycelium_wiki::CuratorBrain::default();
    brain.semantic_lint = None;
    assert!(brain.change_sink.is_none() && brain.batch_source.is_none());
}

#[cfg(feature = "git-store")]
#[test]
fn a_git_store_config_is_built_by_assignment() {
    let mut cfg = mycelium_wiki::GitStoreConfig::default();
    cfg.dir = "repo".into();
    assert_eq!(cfg.branch, "main");
}

#[cfg(feature = "git-mirror")]
#[test]
fn a_git_mirror_config_is_built_by_assignment() {
    let mut cfg = mycelium_wiki::GitMirrorConfig::default();
    cfg.dir = "mirror".into();
    assert_eq!(cfg.branch, "main");
}
