//! **A node starts, reports and trusts by a 3.0 CA only**: `start()` and `doctor` refuse a 2.x CA or key in the same
//! words, before anything is written; and no key is trusted because a bare identity record carried it, under a first CA
//! as under any other.
use super::*;
use crate::test_util::alloc_port;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const OLD_CERT: &str = include_str!("../../mycelium-core/tests/fixtures/certs/2x/fleet/ca-cert.pem");
const OLD_KEY: &str = include_str!("../../mycelium-core/tests/fixtures/certs/2x/fleet/ca-key.pem");

fn fresh(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("myc-fleet-start-{tag}-{}-{}", std::process::id(), alloc_port()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn over(dir: &Path) -> (NodeId, GossipConfig) {
    let port = alloc_port();
    let mut cfg = GossipConfig::default();
    cfg.bind_port = port;
    let mut tls = crate::TlsConfig::default();
    tls.auto_cert_dir = dir.to_path_buf();
    cfg.tls = Some(tls);
    (NodeId::new("127.0.0.1", port).unwrap(), cfg)
}

/// Seen failing first: a 2.46 CA started a node, and `doctor` reported nothing against it.
#[tokio::test]
async fn a_node_over_a_2x_ca_or_key_does_not_start_and_doctor_says_the_same() {
    for case in ["ca", "node-key"] {
        let dir = fresh(case);
        let (id, mut cfg) = over(&dir.join("tls"));
        std::fs::create_dir_all(dir.join("tls")).unwrap();
        let file = if case == "ca" {
            std::fs::write(dir.join("tls/ca-cert.pem"), OLD_CERT).unwrap();
            std::fs::write(dir.join("tls/ca-key.pem"), OLD_KEY).unwrap();
            "ca-cert.pem".to_string()
        } else {
            crate::mint_ca(&dir.join("tls")).unwrap();
            let name = format!("{}.key", id.as_str().replace([':', '.'], "_"));
            std::fs::write(dir.join("tls").join(&name), [7u8; 32]).unwrap();
            name
        };
        let data = dir.join("data");
        cfg.persistence = Some(crate::config::PersistenceConfig {
            base_path: data.clone(),
            sync_mode: crate::config::SyncMode::Flush,
            snapshot_wal_threshold: 1_000,
            snapshot_interval_secs: 3_600,
            on_unreadable: crate::config::OnUnreadable::Refuse,
        });
        let toml = dir.join("node.toml");
        std::fs::write(&toml, format!("bind_port = {}\n[tls]\nauto_cert_dir = {:?}\n[persistence]\nbase_path = {data:?}\n", cfg.bind_port, dir.join("tls"))).unwrap();

        let doctor = crate::doctor::run(Some(&toml)).refusal;
        let agent = GossipAgent::new(id, cfg);
        let started = agent.start().await;
        agent.shutdown().await;
        let left = std::fs::read_dir(dir.join("tls")).unwrap().count();
        let wrote = data.exists();
        let _ = std::fs::remove_dir_all(&dir);
        let refused = started.expect_err("STARTED over a 2.x file").to_string();
        assert!(refused.contains(&file) && refused.contains("Mycelium 3.0") && refused.contains("§268"), "{case}: {refused}");
        assert_eq!(doctor.expect("doctor reports the refusal").reason, refused, "{case}: doctor in start()'s words");
        assert!(!wrote, "{case}: no store was opened");
        assert_eq!(left, if case == "ca" { 2 } else { 3 }, "{case}: nothing written beside it");
    }
}

/// Seen failing first: B trusted the stranger's key for a node it had never seen, on the word of a record any member can
/// write, and would have accepted that node's writes and votes under it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_node_seen_first_in_a_bare_identity_record_has_no_trusted_key() {
    let dir = fresh("first-sight");
    let started = |boot: Vec<NodeId>| {
        let (id, mut cfg) = over(&dir.join("tls"));
        cfg.bootstrap_peers = boot;
        cfg.health_check_interval_secs = 1;
        cfg.health_check_max_jitter_ms = 1;
        let a = GossipAgent::new(id.clone(), cfg);
        async move { a.start().await.unwrap(); (id, a) }
    };
    let (ia, a) = started(vec![]).await;
    let (_, b) = started(vec![ia.clone()]).await;
    let wait = |f: &dyn Fn() -> bool| { let t = Instant::now(); while !f() { if t.elapsed() > Duration::from_secs(20) { return false; } std::thread::sleep(Duration::from_millis(20)); } true };
    assert!(wait(&|| !b.task_ctx.trusted_keys(&ia).is_empty()), "plant: B trusts A by A's certificate record");

    // A whole, well-formed record set for a node nobody has seen: its key signs its own history.
    let ghost = NodeId::new("127.0.0.1", alloc_port()).unwrap();
    let sk = ed25519_dalek::SigningKey::from_bytes(&[0x33; 32]);
    let key = sk.verifying_key().to_bytes();
    let proof = super::helpers::encode_identity_proof(&key, &crate::tls::sign_bytes(&sk, &super::helpers::identity_proof_message(&key)));
    let put = |path: String, value: Vec<u8>| { let _ = a.kv().set(path, value); };
    put(format!("sys/identity-signed/{ghost}"), super::helpers::encode_sealed_identity(&key, &proof));
    put(format!("sys/identity-proof/{ghost}"), proof);
    put(format!("sys/identity/{ghost}"), key.to_vec());
    assert!(wait(&|| b.kv().get(&format!("sys/identity/{ghost}")).is_some()), "the records reach B");
    super::revocation::refresh_through_for_test(&b.task_ctx);
    tokio::time::sleep(Duration::from_millis(300)).await;
    let trusted = b.trusted_identity_keys(&ghost);
    a.shutdown().await;
    b.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
    assert!(trusted.is_empty(), "TRUSTED: a key from a bare identity record");
}
