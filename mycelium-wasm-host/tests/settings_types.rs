//! This crate's settings types are built from outside it by the documented pattern (`docs/guide/deprecations.md` §266).
//! That they keep `#[non_exhaustive]` is checked in the root crate's `tests/settings_types.rs`.

use mycelium_wasm_host::activation_egress::{ProxyLimits, ProxyOptions};
use mycelium_wasm_host::{FuelPolicy, LibrarianConfig, RuntimeCtx, StemOptions, SupervisionPolicy};
use std::time::Duration;

#[test]
fn the_stems_defaulted_settings_are_built_by_assignment() {
    let mut opts = StemOptions::default();
    opts.self_elect_p = 1.0;
    assert_eq!(opts.max_stage_bytes, mycelium_wasm_host::DEFAULT_MAX_STAGE_BYTES);
    assert_eq!(opts.max_stage_total_bytes, mycelium_wasm_host::DEFAULT_MAX_STAGE_TOTAL_BYTES);
    assert_eq!(opts.least_pull_bytes_per_sec, mycelium_wasm_host::DEFAULT_LEAST_PULL_BYTES_PER_SEC);
    let mut fuel = FuelPolicy::default();
    fuel.agent_budget = Some(10);
    assert_eq!(fuel.budget_for(None), Some(10));
    let mut limits = ProxyLimits::default();
    limits.max_connections = 2;
    assert_eq!(limits.max_open, 256);
}

#[test]
fn the_stems_required_choices_are_taken_in_new() {
    let mut librarian = LibrarianConfig::new("lib/manifest", mycelium::sig::KeyId::from_bytes([1; 32]), Duration::from_secs(5));
    assert!(librarian.manifest_source.is_none());
    librarian.sync_interval = Duration::from_secs(1);

    let mut keep = SupervisionPolicy::new(mycelium::CapFilter::new("llm", "m"), 2);
    assert_eq!((keep.min_providers, keep.max_providers), (2, None));
    keep.max_providers = Some(3);

    let id = mycelium::NodeId::new("127.0.0.1", 1).unwrap();
    let agent = std::sync::Arc::new(mycelium::GossipAgent::new(id, mycelium::GossipConfig::default()));
    let mut install = RuntimeCtx::new(agent, 7);
    assert!(install.install_token == 7 && install.trace.is_none() && !install.shadow, "a real install unless it says so");
    install.shadow = true;

    let (decl, egress) = (mycelium::EgressDecl::default(), mycelium::EgressPolicy::default());
    let mut proxy = ProxyOptions::new("data/pack", &decl, &egress);
    assert!(proxy.bind.ip().is_loopback() && proxy.bind.port() == 0);
    assert!(proxy.limits == ProxyLimits::default() && proxy.peer_uid.is_none() && proxy.fd_budget.is_none());
    proxy.limits.max_connections = 1;
}
