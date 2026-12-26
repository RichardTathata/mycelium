//! **A node, and every command that reads a CA or a key, takes a 3.0 one only.** Over the public functions a node's
//! start, `mycelium tls` and a rotation call. The 2.x files are 2.46's own (`tests/fixtures/certs/2x/`).
//!
//! Each refusal here was seen failing first: on the code before this change every one of these files was accepted.
#![cfg(feature = "tls")]

use mycelium_core::config::TlsConfig;
use mycelium_core::removal::RemovedSet;
use mycelium_core::tls::{self, NodeTls};
use mycelium_core::NodeId;
use std::path::{Path, PathBuf};
use std::sync::Arc;

const OLD_CAS: [(&str, &str, &str); 4] = [
    ("node-own", include_str!("fixtures/certs/2x/node-own/ca-cert.pem"), include_str!("fixtures/certs/2x/node-own/ca-key.pem")),
    ("fleet", include_str!("fixtures/certs/2x/fleet/ca-cert.pem"), include_str!("fixtures/certs/2x/fleet/ca-key.pem")),
    ("successor", include_str!("fixtures/certs/2x/successor/ca-cert.pem"), include_str!("fixtures/certs/2x/successor/ca-key.pem")),
    ("operator-rsa", include_str!("fixtures/certs/2x/operator-rsa/ca-cert.pem"), include_str!("fixtures/certs/2x/operator-rsa/ca-key.pem")),
];
const NEW_CA: &str = "mycelium tls ca --out";

fn fresh(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("myc-fleet-profile-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn id() -> NodeId {
    NodeId::new("127.0.0.1", 9000).unwrap()
}

fn start(cfg: &TlsConfig, id: &NodeId) -> Result<NodeTls, String> {
    tls::load_or_generate(cfg, id, Arc::new(RemovedSet::default()), Default::default()).map_err(|e| e.to_string())
}

fn over(dir: &Path) -> TlsConfig {
    let mut cfg = TlsConfig::default();
    cfg.auto_cert_dir = dir.to_path_buf();
    cfg
}

fn pre_issued(dir: &Path, cert: &Path, key: &Path) -> TlsConfig {
    let mut cfg = over(dir);
    (cfg.cert_pem, cfg.key_pem) = (Some(cert.to_path_buf()), Some(key.to_path_buf()));
    cfg
}

fn files(dir: &Path) -> Vec<(PathBuf, Vec<u8>)> {
    let mut all: Vec<_> = std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().path()).filter(|p| p.is_file()).collect();
    all.sort();
    all.into_iter().map(|p| { let b = std::fs::read(&p).unwrap(); (p, b) }).collect()
}

/// The refusal says which file, that it is not a 3.0 one, and the command that makes one.
fn refused_by_name<T>(r: Result<T, String>, file: &Path, what: &str) {
    match r {
        Ok(_) => panic!("{what}: a 2.x file was accepted"),
        Err(e) => {
            assert!(e.contains(file.file_name().unwrap().to_str().unwrap()), "{what}: names the file: {e}");
            assert!(e.contains("Mycelium 3.0"), "{what}: says what it is not: {e}");
        }
    }
}

#[test]
fn a_2x_ca_starts_no_node_and_issues_nothing_and_no_file_is_touched() {
    for (name, cert, key) in OLD_CAS {
        let dir = fresh(&format!("old-ca-{name}"));
        std::fs::write(dir.join("ca-cert.pem"), cert).unwrap();
        std::fs::write(dir.join("ca-key.pem"), key).unwrap();
        let before = files(&dir);
        let (ca, out) = (dir.join("ca-cert.pem"), dir.join("out"));
        let text = |e: mycelium_core::error::GossipError| e.to_string();

        let refusal = start(&over(&dir), &id()).map(|_| ());
        assert!(refusal.as_ref().is_err_and(|e| e.contains(NEW_CA)), "{name}: says what to type: {refusal:?}");
        refused_by_name(refusal, &ca, &format!("{name}: a node's start"));
        refused_by_name(tls::issue_node_cert(&dir, &id(), &out).map_err(text), &ca, &format!("{name}: tls issue --node"));
        refused_by_name(tls::issue_client_cert(&dir, "fleet", "svc", &out).map_err(text), &ca, &format!("{name}: tls issue --client"));
        refused_by_name(tls::commit_successor(&dir, &dir.join("next")).map_err(text), &ca, &format!("{name}: tls commit"));
        refused_by_name(
            tls::generate_rotation(&over(&dir), &id(), Arc::new(RemovedSet::default()), Default::default()).map(|_| ()).map_err(text),
            &ca, &format!("{name}: a rotation"),
        );
        assert!(!out.exists() && !dir.join("next").exists(), "{name}: nothing issued");
        assert_eq!(files(&dir), before, "{name}: the directory is as it was");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

/// A node given its certificate reads the CA's certificate alone, from either place: both are checked.
#[test]
fn a_pre_issued_node_refuses_a_2x_ca_certificate_wherever_it_is_named() {
    let dir = fresh("old-root");
    let ca = dir.join("ca");
    tls::mint_ca(&ca).unwrap();
    let (cert, key) = tls::issue_node_cert(&ca, &id(), &dir.join("out")).unwrap();
    let node = dir.join("node");
    std::fs::create_dir_all(&node).unwrap();
    std::fs::write(node.join("ca-cert.pem"), OLD_CAS[1].1).unwrap();
    let mut cfg = pre_issued(&node, &cert, &key);
    refused_by_name(start(&cfg, &id()).map(|_| ()), &node.join("ca-cert.pem"), "beside the node's certificate");
    let elsewhere = dir.join("root.pem");
    std::fs::rename(node.join("ca-cert.pem"), &elsewhere).unwrap();
    cfg.ca_cert_pem = Some(elsewhere.clone());
    refused_by_name(start(&cfg, &id()).map(|_| ()), &elsewhere, "named by ca_cert_pem");
    std::fs::remove_dir_all(&dir).unwrap();
}

/// A 2.x node key is 32 raw bytes (a node's own) or a lone `PRIVATE KEY` block (`tls issue`'s).
#[test]
fn a_2x_node_key_file_is_refused_by_name_and_left_alone() {
    let dir = fresh("old-node-key");
    let ca = dir.join("ca");
    tls::mint_ca(&ca).unwrap();

    let own = ca.join("127_0_0_1_9000.key");
    std::fs::write(&own, [7u8; 32]).unwrap();
    refused_by_name(start(&over(&ca), &id()).map(|_| ()), &own, "a raw key at a node's start");
    refused_by_name(
        tls::generate_rotation(&over(&ca), &id(), Arc::new(RemovedSet::default()), Default::default()).map(|_| ()).map_err(|e| e.to_string()),
        &own, "a rotation, which writes there",
    );
    assert_eq!(std::fs::read(&own).unwrap(), [7u8; 32], "not overwritten");

    let (cert, key) = tls::issue_node_cert(&ca, &id(), &dir.join("out")).unwrap();
    let pem = std::fs::read_to_string(&key).unwrap();
    let one_block = pem.split_inclusive("-----END PRIVATE KEY-----\n").next().unwrap();
    let old = dir.join("old.key.pem");
    std::fs::write(&old, one_block).unwrap();
    let cfg = pre_issued(&ca, &cert, &old);
    refused_by_name(start(&cfg, &id()).map(|_| ()), &old, "key_pem with one block");
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Issued again into the directory that holds it, with `--force` or without, a 2.x node key is kept.
#[test]
fn a_2x_node_key_is_never_written_over() {
    let dir = fresh("keep-old-key");
    let ca = dir.join("ca");
    tls::mint_ca(&ca).unwrap();
    let out = dir.join("out");
    let (_, key) = tls::issue_node_cert(&ca, &id(), &out).unwrap();
    let pem = std::fs::read_to_string(&key).unwrap();
    std::fs::write(&key, pem.split_inclusive("-----END PRIVATE KEY-----\n").next().unwrap()).unwrap();
    let before = files(&out);
    let e = tls::issue_node_cert(&ca, &id(), &out).unwrap_err().to_string();
    assert!(e.contains("not written over") && e.contains("new directory"), "{e}");
    assert_eq!(files(&out), before);
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Nor is any file there that is not a 3.0 key or a certificate, whatever it is. Seen failing first: each was replaced.
#[test]
fn issuing_again_keeps_a_file_it_cannot_read() {
    let dir = fresh("keep-unread");
    let ca = dir.join("ca");
    tls::mint_ca(&ca).unwrap();
    let out = dir.join("out");
    let (cert, key) = tls::issue_node_cert(&ca, &id(), &out).unwrap();
    for file in [&key, &cert] {
        let was = std::fs::read(file).unwrap();
        std::fs::write(file, b"an operator's notes").unwrap();
        let before = files(&out);
        let issued = tls::issue_node_cert(&ca, &id(), &out).map_err(|e| e.to_string());
        assert_eq!(files(&out), before, "{file:?} REPLACED");
        assert!(issued.is_err_and(|e| e.contains("not written over") && e.contains(file.file_name().unwrap().to_str().unwrap())));
        std::fs::write(file, was).unwrap();
    }
    assert!(tls::issue_node_cert(&ca, &id(), &out).is_ok(), "plant: over its own files it issues");

    let client = || tls::issue_client_cert(&ca, "fleet", "svc", &out).map_err(|e| e.to_string());
    let (cert, key) = client().unwrap();
    for file in [&key, &cert, &out.join("client-fleet-svc.json")] {
        let was = std::fs::read(file).unwrap();
        std::fs::write(file, b"an operator's notes").unwrap();
        let before = files(&out);
        let issued = client();
        assert_eq!(files(&out), before, "{file:?} REPLACED");
        assert!(issued.is_err_and(|e| e.contains("not written over")));
        std::fs::write(file, was).unwrap();
    }
    assert!(client().is_ok(), "plant: over its own files it issues");
    std::fs::remove_dir_all(&dir).unwrap();
}

/// A certificate another fleet's CA issued, beside this fleet's CA: refused at the start, naming both.
#[test]
fn a_node_certificate_of_another_fleet_is_refused_at_start() {
    let dir = fresh("other-cert");
    let (a, b) = (dir.join("a"), dir.join("b"));
    tls::mint_ca(&a).unwrap();
    tls::mint_ca(&b).unwrap();
    let (cert, key) = tls::issue_node_cert(&b, &id(), &dir.join("out")).unwrap();
    let e = start(&pre_issued(&a, &cert, &key), &id()).map(|_| ()).expect_err("STARTED on another fleet's certificate");
    assert!(e.contains("127_0_0_1_9000.cert.pem") && e.matches("Mycelium fleet ").count() == 2, "{e}");
    assert!(start(&pre_issued(&b, &cert, &key), &id()).is_ok(), "plant: under its own CA it starts");
    std::fs::remove_dir_all(&dir).unwrap();
}

/// The CA's certificate is a 3.0 one, and its key file is another's, or a 2.x one.
#[test]
fn a_ca_key_file_that_is_not_the_certificates_is_refused() {
    let dir = fresh("ca-key");
    let (a, b) = (dir.join("a"), dir.join("b"));
    tls::mint_ca(&a).unwrap();
    tls::mint_ca(&b).unwrap();
    let key = a.join("ca-key.pem");
    let own = std::fs::read_to_string(&key).unwrap();

    std::fs::copy(b.join("ca-key.pem"), &key).unwrap();
    let e = tls::issue_node_cert(&a, &id(), &dir.join("out")).unwrap_err().to_string();
    assert!(e.contains("ca-key.pem") && e.contains("not the key of"), "another CA's key: {e}");
    assert!(start(&over(&a), &id()).is_err(), "nor does a node start on it");

    std::fs::write(&key, own.split_inclusive("-----END PRIVATE KEY-----\n").next().unwrap()).unwrap();
    refused_by_name(tls::issue_node_cert(&a, &id(), &dir.join("out")).map_err(|e| e.to_string()), &key, "a CA key of one block");
    assert!(!dir.join("out").exists());
    std::fs::remove_dir_all(&dir).unwrap();
}

/// `ca_cert_pem` names the fleet's CA; with no key beside it there is nothing to sign with, and a new CA made in its
/// place would be another fleet's.
#[test]
fn a_node_with_a_named_ca_never_founds_a_fleet_of_its_own() {
    let dir = fresh("named-ca");
    let ca = dir.join("ca");
    tls::mint_ca(&ca).unwrap();
    let node = dir.join("node");
    let mut cfg = over(&node);
    cfg.ca_cert_pem = Some(ca.join("ca-cert.pem"));
    let e = start(&cfg, &id()).map(|_| ()).expect_err("no key to sign its certificate with");
    assert!(e.contains("ca_cert_pem") && e.contains("tls issue"), "{e}");
    assert!(!node.join("ca-cert.pem").exists() && !node.join("ca-key.pem").exists(), "no CA made");
    std::fs::remove_dir_all(&dir).unwrap();
}

/// **A key file that is a link stays one, and the file it names is the one replaced.** A new file in the link's place would
/// leave the old key where the operator keeps it.
///
/// Seen failing first: the link was replaced, and the old key stayed at its target. A link to nothing is refused.
#[cfg(unix)]
#[test]
fn a_linked_key_file_is_replaced_at_its_target() {
    let dir = fresh("linked");
    let (tls_dir, kept) = (dir.join("tls"), dir.join("kept"));
    std::fs::create_dir_all(&kept).unwrap();
    start(&over(&tls_dir), &id()).unwrap();
    let (link, target) = (tls_dir.join("127_0_0_1_9000.key"), kept.join("node.key"));
    std::fs::rename(&link, &target).unwrap();
    std::os::unix::fs::symlink("../kept/node.key", &link).unwrap();
    let was = std::fs::read(&target).unwrap();
    let rotate = || tls::generate_rotation(&over(&tls_dir), &id(), Arc::new(RemovedSet::default()), Default::default()).map(|_| ()).map_err(|e| e.to_string());
    rotate().unwrap();
    assert!(std::fs::symlink_metadata(&link).unwrap().is_symlink(), "THE LINK IS GONE");
    assert!(std::fs::read(&target).unwrap() != was, "THE OLD KEY IS STILL AT ITS PLACE");
    assert_eq!(std::fs::read_dir(&kept).unwrap().count(), 1, "nothing left beside it");
    start(&over(&tls_dir), &id()).expect("and the node starts on it");

    std::fs::remove_file(&target).unwrap();
    let refused = rotate().unwrap_err();
    assert!(refused.contains("127_0_0_1_9000.key") && refused.contains("link"), "{refused}");
    std::fs::remove_dir_all(&dir).unwrap();
}
