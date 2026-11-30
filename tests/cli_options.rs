//! Engineering review ER47 (R24 wire-check, R26 explain): **an option that takes a value and has none is a usage
//! error** — exit 2 (the node's own options: its error, exit 1), naming the option — never a run without the value.
//! A trailing `wire-check … --library` used to check without the library; a trailing `explain … --target` explained
//! every target. A value that is itself an option (`--library --strict-deployed`) is missing too. Every hand-rolled
//! option parser in `src/main.rs` takes its values through `option_value` (a bearer token through `secret_value`,
//! which only refuses a missing one); each line below runs the built binary.
//!
//! With it, R26: `--help` on a `tls` subcommand (and on `tls`, and `dev`) is help, exit 0 — it was exit 2.
#![cfg(feature = "cli")]

use std::process::{Command, Output};

fn run(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_mycelium")).args(args).output().expect("the mycelium binary runs")
}

const UNITS: &str = "tests/fixtures/units/unwired";

/// Each case: the command line, the option it names. Seen failing first (on the unfixed parsers): the wire-check,
/// explain, rules and tls-issue lines ran — exit 1 or 0 — or exited 2 on the generic usage line without naming the option.
#[test]
fn an_option_without_its_value_is_refused_naming_it() {
    let cases: &[(&[&str], &str)] = &[
        (&["wire-check", UNITS, "--library"], "--library"),
        (&["wire-check", UNITS, "--schemas"], "--schemas"),
        (&["wire-check", UNITS, "--revision"], "--revision"),
        (&["wire-check", UNITS, "--format"], "--format"),
        (&["wire-check", UNITS, "--library", "--strict-deployed"], "--library"),
        // A short flag where the value should be is missing too (#862's review, M2).
        (&["wire-check", UNITS, "--library", "-h"], "--library"),
        (&["explain", "decisions.jsonl", "--target", "-x"], "--target"),
        (&["doctor", "--format"], "--format"),
        (&["doctor", "--units"], "--units"),
        (&["doctor", "--units", UNITS, "--library"], "--library"),
        (&["explain", "decisions.jsonl", "--catalogue"], "--catalogue"),
        (&["explain", "decisions.jsonl", "--target"], "--target"),
        (&["explain", "--correlation"], "--correlation"),
        (&["explain", "--closure"], "--closure"),
        (&["explain", "--closure", "abcdef01", "x.log", "--fleet"], "--fleet"),
        (&["explain", "decisions.jsonl", "--format"], "--format"),
        (&["rules", "--format"], "--format"),
        (&["init", "dir", "--template"], "--template"),
        (&["test", "--faults", UNITS, "--config"], "--config"),
        (&["test", "--faults", UNITS, "--seed"], "--seed"),
        (&["skills", "list", "--format"], "--format"),
        (&["tls", "ca", "--out"], "--out"),
        (&["tls", "commit", "--ca-dir"], "--ca-dir"),
        (&["tls", "issue", "--ca-dir", "ca", "--node"], "--node"),
        (&["tls", "issue", "--ca-dir", "--out", "o"], "--ca-dir"),
        (&["tls", "pin", "c.pem", "--format"], "--format"),
        #[cfg(feature = "gateway")]
        (&["declare", ".", "--gateway"], "--gateway"),
        #[cfg(feature = "gateway")]
        (&["declare", ".", "--token"], "--token"),
    ];
    for (args, flag) in cases {
        let o = run(args);
        let err = String::from_utf8_lossy(&o.stderr);
        assert_eq!(o.status.code(), Some(2), "{args:?}: exit {:?}\n{err}", o.status.code());
        assert!(err.contains(&format!("{flag} needs a value")), "{args:?}: the refusal names {flag}:\n{err}");
        assert!(o.stdout.is_empty(), "{args:?}: a usage error leaves stdout empty");
    }
}

/// The node's own options (`mycelium -c …`) are refused the same way, by `main`'s error, exit 1, before any node is
/// built. Seen failing first: `-c --port` read `--port` as the configuration file's path.
#[test]
fn the_nodes_options_need_their_values_too() {
    for (args, flag) in [
        (&["-c"][..], "-c/--config"),
        (&["-c", "--port", "7000"], "-c/--config"),
        (&["--host"], "--host"),
        (&["-r"], "-r/--peers"),
        // A short flag where the value should be (#862's review, M2): `--host -c node.toml` read `-c` as the host.
        (&["--host", "-c", "node.toml"], "--host"),
        (&["-c", "-p", "7000"], "-c/--config"),
    ] {
        let o = run(args);
        let err = String::from_utf8_lossy(&o.stderr);
        assert_eq!(o.status.code(), Some(1), "{args:?}: {err}");
        assert!(err.contains(flag) && err.contains("needs a value"), "{args:?}: {err}");
    }
}

/// A bearer token may begin with `--`: `--token` takes the next argument whatever it is.
#[cfg(feature = "gateway")]
#[test]
fn a_token_that_begins_with_dashes_is_a_value() {
    // An unreachable gateway: the run gets past parsing to the declaration, which fails (exit 1), not a usage error.
    let o = run(&["declare", "tests/fixtures/units/does-not-exist", "--gateway", "http://127.0.0.1:9", "--token", "--abc"]);
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(!err.contains("needs a value"), "{err}");
}

/// R26: `--help` on `tls`, each `tls` subcommand and `dev` prints the usage and exits 0. Seen failing first: exit 2 for
/// `tls --help`, `tls ca --help`, `tls commit --help`, `tls pin --help` and (in a build without `tls`) `dev consent key --help`.
#[test]
fn help_on_tls_and_dev_subcommands_is_exit_0() {
    for args in [
        &["tls", "--help"][..],
        &["tls", "ca", "--help"],
        &["tls", "commit", "--help"],
        &["tls", "pin", "--help"],
        &["tls", "issue", "--help"],
        &["dev", "--help"],
        &["dev", "consent", "key", "--help"],
    ] {
        let o = run(args);
        let err = String::from_utf8_lossy(&o.stderr);
        assert_eq!(o.status.code(), Some(0), "{args:?}: {err}");
        assert!(err.contains("Usage:"), "{args:?}: {err}");
    }
}

/// #862's review, M2: only `-` and one ASCII letter reads as an option; a negative number and a lone `-` stay values.
/// `--seed -1` reaches the number check ("takes a number"), not "needs a value".
#[test]
fn a_negative_number_is_a_value_not_a_missing_one() {
    let o = run(&["test", "--faults", UNITS, "--seed", "-1"]);
    let err = String::from_utf8_lossy(&o.stderr);
    assert_eq!(o.status.code(), Some(2), "{err}");
    assert!(err.contains("--seed takes a number") && !err.contains("needs a value"), "{err}");
}

/// #862's review, M1: `skillrunner --skill` with no value, or a short flag in its place, is a usage error, exit 2 —
/// as every other binary's. Seen failing first: exit 1.
#[test]
fn skillrunner_refuses_skill_without_its_value_with_exit_2() {
    for args in [&["--skill"][..], &["-s", "-x"], &["--skill", "--other"]] {
        let o = Command::new(env!("CARGO_BIN_EXE_skillrunner")).args(args).output().expect("skillrunner runs");
        let err = String::from_utf8_lossy(&o.stderr);
        assert_eq!(o.status.code(), Some(2), "{args:?}: {err}");
        assert!(err.contains("needs a value"), "{args:?}: {err}");
    }
}
