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
    refused(bin, &["verify", lib, "--unit", "--trusted", "pair:00"], "--unit");
    refused(bin, &["verify", lib, "--descriptions", "--trusted", "pair:00"], "--descriptions");
    refused(bin, &["verify", lib, "--descriptions", "-x"], "--descriptions");
    refused(bin, &["publish", "d.toml", "--library"], "--library");
    refused(bin, &["publish", "d.toml", "--library", lib, "--key"], "--key");
    refused(bin, &["accept", lib, "ns/name", "--key-env"], "--key-env");
    refused(bin, &["accept", lib, "ns/name", "--for"], "--for");
    refused(bin, &["publish", "d.toml", "--expires-in-days"], "--expires-in-days");
    refused(bin, &["keygen", "--out"], "--out");
    refused(bin, &["keygen", "--out", "--fleet-ca"], "--out");
    refused(bin, &["verify", lib, "--fleet-ca"], "--fleet-ca");
    assert!(!std::path::Path::new(lib).exists(), "nothing was written");
}

/// #1081: `--unit` takes the trusted keys and reviewers from the unit, so `--trusted` or `--reviewer` beside it is a
/// usage error, exit 2 — a node reads only its unit — before the unit or the library is read.
#[test]
fn mycelium_artifact_refuses_unit_beside_trusted_or_reviewer() {
    let bin = env!("CARGO_BIN_EXE_mycelium-artifact");
    let lib = std::env::temp_dir().join(format!("artifact-unit-{}", std::process::id()));
    let lib = lib.to_str().unwrap();
    let key = format!("pair:{}", "11".repeat(32));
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

/// The runbook's commands (`docs/operations/artifacts.md`, keys, fleets and expiry), as an operator types them: a publisher and a
/// reviewer make a key each, a proposal is published, accepted for the reviewer's fleet and checked against that fleet and
/// another.
#[test]
fn the_runbooks_commands_publish_and_accept_for_one_fleet() {
    let bin = env!("CARGO_BIN_EXE_mycelium-artifact");
    let dir = std::env::temp_dir().join(format!("artifact-runbook-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    for fleet in ["ours", "theirs"] {
        mycelium::mint_ca(&dir.join(fleet)).unwrap();
    }
    std::fs::write(dir.join("w.bin"), b"weights").unwrap();
    std::fs::write(dir.join("w.toml"), "kind = \"blob\"\nproposed = true\nbytes = \"w.bin\"\n[provides]\nns = \"llm\"\nname = \"weights\"\n").unwrap();
    let run = |code: i32, args: &[&str]| {
        let o = Command::new(bin).args(args).current_dir(&dir).env("KEY", std::fs::read_to_string(dir.join("publisher.key")).unwrap_or_default()).output().expect("the binary runs");
        let said = format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
        assert_eq!(o.status.code(), Some(code), "{args:?}:\n{said}");
        said
    };
    let id = |said: &str| said.split('"').find(|w| w.starts_with("pair:")).expect("a key id").to_string();

    let publisher = id(&run(0, &["keygen", "--out", "publisher.key"]));
    assert!(run(2, &["keygen", "--out", "publisher.key"]).contains("publisher.key"), "a key is never written over");
    let said = run(0, &["keygen", "--out", "reviewer.key", "--fleet-ca", "ours/ca-cert.pem"]);
    let reviewer = id(&said);
    assert!(said.contains("accepts for fleet"), "{said}");
    assert!(run(2, &["keygen", "--out", "x.key", "--fleet-ca", "ours/ca-key.pem"]).contains("CERTIFICATE"));

    run(0, &["publish", "w.toml", "--library", "lib", "--key-env", "KEY"]);
    assert!(run(0, &["publish", "w.toml", "--library", "lib", "--key", "publisher.key"]).contains("unchanged"));
    assert!(run(2, &["publish", "w.toml", "--library", "lib", "--key", "publisher.key", "--expires-in-days", "0"]).contains("at least 1"));
    // The publisher's key was made for no fleet, so accepting with it has to say which.
    let e = run(2, &["accept", "lib", "llm/weights", "--key", "publisher.key"]);
    assert!(e.contains("--for") && e.contains("--any-fleet"), "{e}");
    run(0, &["accept", "lib", "llm/weights", "--key", "reviewer.key"]);
    let checked = |fleet: &str, code: i32| {
        run(code, &["verify", "lib", "--trusted", &publisher, "--reviewer", &reviewer, "--fleet-ca", &format!("{fleet}/ca-cert.pem")])
    };
    checked("ours", 0);
    assert!(checked("theirs", 1).contains("acceptance_not_for_this_fleet"));
    run(0, &["accept", "lib", "llm/weights", "--key", "reviewer.key", "--for", "ours/ca-cert.pem", "--for", "theirs/ca-cert.pem"]);
    checked("theirs", 0);
    assert!(run(0, &["accept", "lib", "llm/weights", "--key", "reviewer.key", "--any-fleet"]).contains("for any fleet"));

    // #1130: refused by name, where a character across two digits stopped the tool with a panic.
    for key in [format!("pair:\u{20ac}{}", "a".repeat(61)), format!("pair:+f{}", "ab".repeat(31)), format!("ed25519:{}", "ab".repeat(32))] {
        assert!(!run(2, &["verify", "lib", "--trusted", &key]).contains("panicked"), "{key}");
    }
    std::fs::remove_dir_all(&dir).unwrap();
}
