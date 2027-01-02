//! A node built without the `tls` feature (I1 audit findings `mesh.tls`, `gw.tls`, 2026-10-02).
//!
//! The TLS init and the gateway's HTTPS branch are compiled out of such a build, so a `[tls]` or `[gateway_tls]`
//! table used to be accepted and ignored: gossip ran unauthenticated and the gateway served bearer tokens in
//! cleartext, with no warning. `start()` now refuses each by name. This test lived in `src/lib_tests.rs` under
//! `#[cfg(not(feature = "tls"))]`, where it never ran: the root crate's dev-dependencies turn `tls` on.

use std::time::Duration;

use mycelium::{GatewayTlsConfig, GossipAgent, GossipConfig, GossipError, NodeId, TlsConfig};

fn free_port() -> u16 {
    mycelium::test_util::alloc_port()
}

/// Every other test here means something only if this holds.
#[test]
fn this_build_has_the_gateway_and_no_tls() {
    let port = free_port();
    let mut cfg = GossipConfig::default();
    cfg.bind_port = port;
    let r = GossipAgent::new(NodeId::new("127.0.0.1", port).unwrap(), cfg).guarantee_report();
    assert!(
        !r.features.contains(&"tls") && r.features.contains(&"gateway"),
        "`mycelium` was built with {:?}: run `cargo test -p mycelium-tls-free-tests` on its own, \
         not in one invocation with a crate that enables `tls`",
        r.features
    );
}

#[tokio::test]
async fn a_tls_table_this_build_cannot_enforce_refuses_to_start() {
    for field in ["tls", "gateway_tls"] {
        let port = free_port();
        let mut cfg = GossipConfig::default();
        cfg.bind_port = port;
        match field {
            "tls" => cfg.tls = Some({
                let mut tls_cfg = TlsConfig::default();
                tls_cfg.auto_cert_dir = std::env::temp_dir().join(format!("tls-{port}"));
                tls_cfg
            }),
            _ => {
                cfg.http_port = Some(free_port());
                cfg.gateway_tls = Some({
                    let mut gw_tls = GatewayTlsConfig::default();
                    gw_tls.cert_pem_path = Some("c.pem".into());
                    gw_tls.key_pem_path = Some("k.pem".into());
                    gw_tls
                });
            }
        }
        let agent = GossipAgent::new(NodeId::new("127.0.0.1", port).unwrap(), cfg);
        match agent.start().await {
            Err(GossipError::InvalidField { field: f, reason }) => {
                assert_eq!(f, field);
                assert!(reason.contains("`tls`"), "the refusal names the missing feature: {reason}");
            }
            other => {
                let _ = agent.shutdown_with_timeout(Duration::from_secs(5)).await;
                panic!("[{field}] without the `tls` feature must refuse to start, got {other:?}");
            }
        }
    }
}

/// **A setting of the provider's enforcement or of call mandates is refused by a build that has neither**, by name. Seen failing first: each was
/// read, and nothing was checked or minted.
#[tokio::test]
async fn a_security_setting_this_build_would_ignore_refuses_to_start() {
    type Set = fn(&mut GossipConfig);
    let cases: [(&str, Set); 2] = [
        ("protected_rpc_kinds", |c| c.protected_rpc_kinds = vec!["depot.custom".into()]),
        ("gateway_mint_call_mandates", |c| c.gateway_mint_call_mandates = true),
    ];
    for (name, set) in cases {
        let mut cfg = GossipConfig::default();
        cfg.bind_port = free_port();
        cfg.persistence = Some(mycelium::test_util::memory());
        set(&mut cfg);
        let agent = GossipAgent::new(NodeId::new("127.0.0.1", cfg.bind_port).unwrap(), cfg);
        match agent.start().await {
            Err(GossipError::InvalidField { field, reason }) => assert!(field == name && reason.contains("`tls`"), "{name}: {field}: {reason}"),
            other => panic!("{name} must refuse to start, got {other:?}"),
        }
    }
}
