//! Falsification probes (mycelium-analysis Run 26, M2). Adversarial inputs against the WS-F
//! self-certification surface: `verify()` on hostile/malformed bytes must return `false`, never
//! panic, and never accept a key/signature substitution. Kept as a permanent regression test.

use base64::Engine as _;
use mycelium_agentfacts::{read_verified_fields, FactsRefused, SignedField};
use serde_json::json;

/// A field with a malformed signature is not read, and one with a well-formed signature that nobody made verifies under no
/// key, sound or not. Nothing panics.
#[test]
fn signed_field_verify_survives_hostile_inputs() {
    let with = |signature: Vec<u8>| {
        let signature = base64::engine::general_purpose::STANDARD.encode(signature);
        SignedField::from_served(&json!({
            "field": "x", "value": "v", "issued_at_ms": 1, "node": "127.0.0.1:9000", "fleet": "07".repeat(32), "signature": signature,
        }))
    };
    // Empty, a header alone, a 2.x signature's 64 raw bytes, and one longer than any suite's.
    for hostile in [vec![], vec![1; 9], vec![0; 64], vec![1; 10_000]] {
        assert_eq!(with(hostile.clone()).unwrap_err(), FactsRefused::Malformed, "{} bytes", hostile.len());
    }
    // Suite 1 and too short, too long, or all zero, against a zero, a small-order and an arbitrary key.
    let mut identity = [0u8; 32];
    identity[0] = 1;
    for length in [1, 63, 64, 65] {
        let field = with([vec![1], vec![0; 8 + length]].concat()).expect("read");
        for key in [[0u8; 32], identity, [7u8; 32]] {
            assert!(!field.verified_as_stated("127.0.0.1:9000", &[key]).is_ok(), "{length} zero bytes verified under {key:?}");
        }
    }
}

/// `read_verified_fields` for an unknown node (no learned identity key) yields an empty map —
/// never a panic, never an unverified field. Runs without a live agent only insofar as the API
/// is total; here we just assert the no-identity branch is safe by constructing a throwaway agent.
#[tokio::test]
async fn read_verified_fields_for_unknown_node_is_empty_not_panic() {
    use mycelium::{GossipAgent, GossipConfig, NodeId};
    use std::sync::Arc;
    use std::time::Duration;

    // Bind-verified, process-unique loopback port (retires the free_port TOCTOU flake class).
    let port = mycelium::test_util::alloc_port();
    let cert_dir = std::env::temp_dir().join(format!("myc-fals26-{port}"));
    let _ = std::fs::remove_dir_all(&cert_dir);
    let mut cfg = GossipConfig::default();
    cfg.bind_port = port;
    cfg.tls = Some({
        let mut tls = mycelium::config::TlsConfig::default();
        tls.auto_cert_dir = cert_dir.clone();
        tls
    });
    let agent = Arc::new(GossipAgent::new(NodeId::new("127.0.0.1", port).unwrap(), cfg));
    agent.start().await.unwrap();

    // A node we have never heard of: no identity key learned ⇒ empty map, no panic.
    let fields = read_verified_fields(&agent, "10.255.255.1:65000", 60_000);
    assert!(fields.is_empty(), "unknown-node fields are empty, not forged-through");

    agent.shutdown_with_timeout(Duration::from_secs(5)).await;
    let _ = std::fs::remove_dir_all(&cert_dir);
}
