//! Engineering review ER47 (R24): **an option that takes a value and has none is a usage error** in the wasm host's
//! binaries too — exit 2, naming the option. `mycelium-artifact verify <lib> --descriptions` used to verify without the
//! descriptions; the others ended on the generic usage text. A value that is itself an option is missing too. Each
//! case exits while parsing its arguments: no stem starts, nothing is read or written.
#![cfg(feature = "stem")]

use std::process::Command;

fn refused(bin: &str, args: &[&str], flag: &str) {
    let o = Command::new(bin).args(args).output().expect("the binary runs");
    let err = String::from_utf8_lossy(&o.stderr);
    assert_eq!(o.status.code(), Some(2), "{args:?}: exit {:?}\n{err}", o.status.code());
    assert!(err.contains(&format!("{flag} needs a value")), "{args:?}: the refusal names {flag}:\n{err}");
}

/// Seen failing first: `verify <lib> --descriptions` verified the library without them; every other line exited 2
/// on the usage text without naming the option.
#[test]
fn mycelium_artifact_refuses_an_option_without_its_value() {
    let bin = env!("CARGO_BIN_EXE_mycelium-artifact");
    let lib = std::env::temp_dir().join(format!("artifact-options-{}", std::process::id()));
    let lib = lib.to_str().unwrap();
    refused(bin, &["verify", lib, "--descriptions"], "--descriptions");
    refused(bin, &["verify", lib, "--trusted"], "--trusted");
    refused(bin, &["verify", lib, "--reviewer"], "--reviewer");
    refused(bin, &["verify", lib, "--unit"], "--unit");
    refused(bin, &["verify", lib, "--unit", "--trusted", "ed25519:00"], "--unit");
    refused(bin, &["verify", lib, "--descriptions", "--trusted", "ed25519:00"], "--descriptions");
    refused(bin, &["verify", lib, "--descriptions", "-x"], "--descriptions");
    refused(bin, &["publish", "d.toml", "--library"], "--library");
    refused(bin, &["publish", "d.toml", "--library", lib, "--key"], "--key");
    refused(bin, &["accept", lib, "ns/name", "--key-env"], "--key-env");
    assert!(!std::path::Path::new(lib).exists(), "nothing was written");
}

/// #1081: `--unit` takes the trusted keys and reviewers from the unit, so `--trusted` or `--reviewer` beside it is a
/// usage error, exit 2 — a node reads only its unit — before the unit or the library is read.
#[test]
fn mycelium_artifact_refuses_unit_beside_trusted_or_reviewer() {
    let bin = env!("CARGO_BIN_EXE_mycelium-artifact");
    let lib = std::env::temp_dir().join(format!("artifact-unit-{}", std::process::id()));
    let lib = lib.to_str().unwrap();
    let key = format!("ed25519:{}", "11".repeat(32));
    for extra in [["--trusted", key.as_str()], ["--reviewer", key.as_str()]] {
        let mut args = vec!["verify", lib, "--unit", "no-such-unit.toml"];
        args.extend(extra);
        let o = Command::new(bin).args(&args).output().expect("the binary runs");
        let err = String::from_utf8_lossy(&o.stderr);
        assert_eq!(o.status.code(), Some(2), "{args:?}: exit {:?}\n{err}", o.status.code());
        assert!(err.contains("drop --trusted and --reviewer"), "{args:?}:\n{err}");
    }
    // Review round 1, L2: one run checks one node, so a second `--unit` is refused before either is read.
    let o = Command::new(bin).args(["verify", lib, "--unit", "a.toml", "--unit", "b.toml"]).output().expect("the binary runs");
    let err = String::from_utf8_lossy(&o.stderr);
    assert_eq!(o.status.code(), Some(2), "a second --unit: exit {:?}\n{err}", o.status.code());
    assert!(err.contains("--unit is given once"), "{err}");
    assert!(!std::path::Path::new(lib).exists(), "nothing was written");
    // The tool reads the unit file itself (the library takes its text): a missing file and a unit with no `[hosts]`
    // are each refused naming the path, before the library is read.
    let dir = std::env::temp_dir().join(format!("artifact-unit-files-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let absent = dir.join("absent.toml");
    let bare = dir.join("no-hosts.toml");
    std::fs::write(&bare, "[[capability]]\nns = \"text\"\nname = \"echo\"\n").unwrap();
    for (unit, says) in [(&absent, None), (&bare, Some("no [hosts]"))] {
        let o = Command::new(bin).args(["verify", lib, "--unit", unit.to_str().unwrap()]).output().expect("the binary runs");
        let err = String::from_utf8_lossy(&o.stderr);
        assert_eq!(o.status.code(), Some(2), "{}: exit {:?}\n{err}", unit.display(), o.status.code());
        assert!(err.contains(unit.to_str().unwrap()), "the refusal names the path:\n{err}");
        if let Some(says) = says {
            assert!(err.contains(says), "{err}");
        }
    }
    assert!(!std::path::Path::new(lib).exists(), "nothing was written");
    let _ = std::fs::remove_dir_all(&dir);
}

/// Seen failing first: each exited 2 on the usage text without naming the option (`--units --config` read `--config`
/// as the unit file's path and failed loading it).
#[test]
fn mycelium_stem_refuses_an_option_without_its_value() {
    let bin = env!("CARGO_BIN_EXE_mycelium-stem");
    refused(bin, &["--units"], "--units");
    refused(bin, &["--units", "--config", "g.toml"], "--units");
    refused(bin, &["--units", "u.toml", "--trace-dir"], "--trace-dir");
    refused(bin, &["--units", "u.toml", "-p"], "-p");
    // A short flag where the value should be (#862's review, M2).
    refused(bin, &["--units", "-c", "g.toml"], "--units");
    refused(bin, &["--units", "u.toml", "--library", "-r"], "--library");
}
