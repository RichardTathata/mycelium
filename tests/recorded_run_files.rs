//! The files of a recorded run of the node: they hold what the node held.
#![cfg(all(feature = "sim", feature = "cli", unix))]

use std::os::unix::fs::PermissionsExt as _;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// **Each is the node's user's alone to read**, in a directory that was there and that everybody may enter. Seen failing first: 0644.
#[test]
fn a_recorded_runs_files_are_its_users_alone_to_read() {
    let port = mycelium::test_util::alloc_port();
    let dir = std::env::temp_dir().join(format!("recorded-run-{}-{port}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mut node = Command::new(env!("CARGO_BIN_EXE_mycelium"))
        .env("GOSSIP_RECORD_BUNDLE_DIR", &dir)
        .env("GOSSIP_BIND_PORT", port.to_string())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let by = |secs| Instant::now() + Duration::from_secs(secs);
    let up = by(30);
    while std::net::TcpStream::connect(("127.0.0.1", port)).is_err() && Instant::now() < up {
        std::thread::sleep(Duration::from_millis(50));
    }
    // Once: it takes the signal as its own before it listens, and a second one ends it where it stands.
    let _ = Command::new("kill").args(["-TERM", &node.id().to_string()]).status();
    let (end, mut exit) = (by(60), None);
    while exit.is_none() && Instant::now() < end {
        std::thread::sleep(Duration::from_millis(50));
        exit = node.try_wait().unwrap();
    }
    let _ = node.kill();
    let _ = node.wait();
    let files: Vec<_> = std::fs::read_dir(&dir).unwrap().flatten().filter(|e| e.path().is_file()).map(|e| (e.file_name(), e.metadata().unwrap().permissions().mode() & 0o777)).collect();
    let _ = std::fs::remove_dir_all(&dir);
    assert!(files.iter().any(|(name, _)| name == "decisions.jsonl"), "exit {exit:?}: {files:?}");
    assert!(files.iter().all(|(_, mode)| *mode == 0o600), "{files:?}");
}
