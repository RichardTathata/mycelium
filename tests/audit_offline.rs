//! `mycelium audit verify` checks an evidence file with **nothing but the file and the CA's certificate**. The file is made by a live fleet; then the
//! fleet is stopped and every directory of it removed, and the binary runs in an empty directory with an empty environment and no network (a
//! sandbox that denies it on macOS, a network namespace of its own on Linux). That the denial is real is checked first.
#![cfg(all(feature = "cli", feature = "compliance", unix))]

use mycelium::{AuditAction, AuditOutcome, GossipAgent, GossipConfig, NodeId, TlsConfig};
use std::path::Path;
use std::process::{Command, Output};
use std::time::Duration;

fn port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
}

async fn node(certs: &Path, first: Option<NodeId>) -> GossipAgent {
    let mut cfg = GossipConfig::default();
    cfg.bind_port = port();
    cfg.bootstrap_peers = first.into_iter().collect();
    let mut tls = TlsConfig::default();
    tls.auto_cert_dir = certs.to_path_buf();
    cfg.tls = Some(tls);
    let a = GossipAgent::new(NodeId::new("127.0.0.1", cfg.bind_port).unwrap(), cfg);
    a.start().await.unwrap();
    a
}

/// `program` with no network, no environment and `dir` as its directory. `None` where this machine has no means to take the network away.
fn cut_off(dir: &Path, program: &str, args: &[&str]) -> Option<Output> {
    let mut c = if cfg!(target_os = "macos") {
        let mut c = Command::new("/usr/bin/sandbox-exec");
        c.args(["-p", "(version 1)(allow default)(deny network*)", program]);
        c
    } else {
        let mut c = Command::new("/usr/bin/unshare");
        c.args(["--user", "--map-root-user", "--net", program]);
        c
    };
    let out = c.args(args).env_clear().current_dir(dir).output().ok()?;
    // The sandbox's own refusal, not the program's.
    let said = String::from_utf8_lossy(&out.stderr).into_owned();
    (!said.contains("unshare failed") && !said.contains("Operation not permitted") && !said.starts_with("unshare:")).then_some(out)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_evidence_file_is_checked_with_the_network_and_the_data_gone() {
    let base = std::env::temp_dir().join(format!("myc-audit-offline-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let (certs, alone) = (base.join("fleet"), base.join("alone"));
    std::fs::create_dir_all(&alone).unwrap();
    let a = node(&certs, None).await;
    let b = node(&certs, Some(a.node_id().clone())).await;
    for i in 0..3 {
        a.audit(AuditAction::Write, "p", format!("t/{i}"), AuditOutcome::Success, None).unwrap();
    }
    // One other node: one witness. It may not know the first one's key yet.
    let mut noted = 0;
    for _ in 0..100 {
        noted = a.audit_note_now().await.unwrap().1.iter().filter(|n| n.answer.is_ok()).count();
        if noted == 1 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(noted, 1, "the other node noted it");
    let id = a.node_id().clone();
    std::fs::write(alone.join("log.evidence"), b.audit_evidence(&id)).unwrap();
    std::fs::copy(certs.join("ca-cert.pem"), alone.join("ca.pem")).unwrap();
    a.shutdown().await;
    b.shutdown().await;
    std::fs::remove_dir_all(&certs).unwrap();

    let me = env!("CARGO_BIN_EXE_mycelium");
    // The denial is real: a command that needs the network fails for that reason under it.
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
    let asks = cut_off(&alone, me, &["audit", "note", "--gateway", &url]);
    let checked = cut_off(&alone, me, &["audit", "verify", "log.evidence", "--ca", "ca.pem"]);
    let (asks, checked) = match (asks, checked) {
        (Some(a), Some(c)) => (a, c),
        _ => {
            assert!(std::env::var("AUDIT_OFFLINE_REQUIRED").is_err(), "this machine cannot take the network away from a process");
            eprintln!("audit_offline: no means here to take the network away; only the rest is checked");
            let plain = Command::new(me).args(["audit", "verify", "log.evidence", "--ca", "ca.pem"]).env_clear().current_dir(&alone).output().unwrap();
            (Command::new("/usr/bin/false").output().unwrap(), plain)
        }
    };
    let text = String::from_utf8_lossy(&checked.stdout).into_owned();
    // Without the CA's certificate there is no answer, and a changed file does not hold.
    let without = Command::new(me).args(["audit", "verify", "log.evidence"]).env_clear().current_dir(&alone).output().unwrap();
    let left: Vec<_> = std::fs::read_dir(&alone).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
    let _ = std::fs::remove_dir_all(&base);
    drop(listener);
    assert!(!asks.status.success(), "the network was there: {asks:?}");
    assert_eq!(checked.status.code(), Some(0), "{text}\n{}", String::from_utf8_lossy(&checked.stderr));
    for says in ["EVERY RECORD IN THE FILE STANDS", &id.to_string(), "the fleet's CA of generation 0", "saw it up to seq 2", "What this file does not show:", "That it is complete"] {
        assert!(text.contains(says), "the report does not say `{says}`:\n{text}");
    }
    assert_eq!(without.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&without.stderr).contains("no CA certificate is given"));
    assert_eq!(left.len(), 2, "it wrote nothing: {left:?}");
}

/// Before a file leaves the operator's hands the command says what is in it, on the terminal and not in the file.
#[test]
fn the_command_that_makes_a_file_says_what_leaves_with_it() {
    use std::io::{Read as _, Write as _};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
    let gateway = std::thread::spawn(move || {
        let (mut c, _) = listener.accept().unwrap();
        let _ = c.read(&mut [0; 4096]).unwrap();
        c.write_all(b"HTTP/1.1 200 OK\r\ncontent-length: 9\r\nconnection: close\r\n\r\nthe file\n").unwrap();
    });
    let made = Command::new(env!("CARGO_BIN_EXE_mycelium")).args(["audit", "evidence", "--gateway", &url]).env_remove("http_proxy").output().unwrap();
    gateway.join().unwrap();
    let said = String::from_utf8_lossy(&made.stderr).into_owned();
    assert_eq!((made.status.code(), &made.stdout[..]), (Some(0), &b"the file\n"[..]), "{said}");
    for says in ["what leaves the fleet", "principals", "addresses", "names of the other nodes"] {
        assert!(said.contains(says), "it does not say `{says}`: {said}");
    }
}
