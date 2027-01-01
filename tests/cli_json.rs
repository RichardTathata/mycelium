//! Identity-and-lifecycle N3: `--format json` for `explain`, `declare` and `tls`. The row's exit is *every subcommand's
//! JSON parsed against its golden*: each case runs the built `mycelium` binary, parses its stdout as JSON (one document;
//! `declare` one line per event), and compares it with its golden under `tests/fixtures/cli/`.
//!
//! **The goldens.** A golden is the document itself. Where a value differs from run to run, the golden says how:
//! `${CA}`, `${OUT}` and `${GATEWAY}` inside a string are replaced by this run's CA directory, output directory and
//! gateway URL before the string is compared exactly; `"<sha256>"` is 64 lowercase hex characters (a fingerprint of a
//! freshly generated key, cross-checked against `tls pin` by the test); `"<contains:TEXT>"` is a string holding `TEXT`;
//! `"<days>"` is a whole number of days above 0, `"<ms>"` a time in the last hour, ms since 1970, and
//! `"<a year>"` and `"<ten years>"` one as far ahead, which is how long a certificate and a CA last.
//! Every other value, and every object's set of keys and every array's length, must be equal: a key added, dropped or
//! renamed fails here before it surprises a reader.
#![cfg(feature = "cli")]

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use serde_json::Value;

fn mycelium() -> Command {
    Command::new(env!("CARGO_BIN_EXE_mycelium"))
}

fn run(args: &[&str]) -> Output {
    mycelium().args(args).output().expect("the mycelium binary runs")
}

fn stdout(o: &Output) -> String {
    String::from_utf8(o.stdout.clone()).expect("stdout is UTF-8")
}

fn golden(name: &str) -> Value {
    let path = Path::new("tests/fixtures/cli").join(name);
    serde_json::from_str(&std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display())))
        .unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

/// This run's values for `${CA}`, `${OUT}` and `${GATEWAY}`.
type Vars<'a> = &'a [(&'a str, &'a str)];

/// Compare `got` with `want` as the module doc describes, naming the first difference by its JSON pointer.
fn matches(want: &Value, got: &Value, at: &str, vars: Vars<'_>) -> Result<(), String> {
    match (want, got) {
        (Value::String(w), _) if w == "<days>" => match got.as_i64() {
            Some(1..) => Ok(()),
            _ => Err(format!("{at}: {got} is not a number of days to come")),
        },
        (Value::String(w), _) if w == "<ms>" => {
            let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as u64;
            match got.as_u64() {
                Some(at) if at <= now && now - at < 3_600_000 => Ok(()),
                _ => Err(format!("{at}: {got} is not a time in the last hour")),
            }
        }
        (Value::String(w), _) if w == "<a year>" || w == "<ten years>" => {
            let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as u64;
            let (days, to_come) = (if w == "<a year>" { 365 } else { 3_652 }, got.as_u64().unwrap_or(0).saturating_sub(now));
            if (days * 86_400_000 - 3_600_000..=days * 86_400_000).contains(&to_come) { Ok(()) } else { Err(format!("{at}: {got} is not {w} from now")) }
        }
        (Value::String(w), _) if w.starts_with('<') && w.ends_with('>') => {
            let g = got.as_str().ok_or_else(|| format!("{at}: want a string for {w}, got {got}"))?;
            let ok = match w.as_str() {
                "<sha256>" => g.len() == 64 && g.chars().all(|c| c.is_ascii_digit() || ('a'..='f').contains(&c)),
                p if p.starts_with("<contains:") => g.contains(&p["<contains:".len()..p.len() - 1]),
                other => return Err(format!("{at}: unknown placeholder {other}")),
            };
            if ok { Ok(()) } else { Err(format!("{at}: {g:?} is not {w}")) }
        }
        (Value::String(w), Value::String(g)) if w.contains("${") => {
            let want = vars.iter().fold(w.clone(), |acc, (k, v)| acc.replace(&format!("${{{k}}}"), v));
            if want.contains("${") {
                return Err(format!("{at}: {w} names a variable this test does not set"));
            }
            if *g == want { Ok(()) } else { Err(format!("{at}: {g:?}, the golden has {want:?}")) }
        }
        (Value::Object(w), Value::Object(g)) => {
            let (wk, gk): (Vec<_>, Vec<_>) = (w.keys().collect(), g.keys().collect());
            if wk != gk {
                return Err(format!("{at}: keys {gk:?}, the golden has {wk:?}"));
            }
            w.iter().try_for_each(|(k, v)| matches(v, &g[k], &format!("{at}/{k}"), vars))
        }
        (Value::Array(w), Value::Array(g)) => {
            if w.len() != g.len() {
                return Err(format!("{at}: {} element(s), the golden has {}", g.len(), w.len()));
            }
            w.iter().zip(g).enumerate().try_for_each(|(i, (w, g))| matches(w, g, &format!("{at}/{i}"), vars))
        }
        _ if want == got => Ok(()),
        _ => Err(format!("{at}: {got}, the golden has {want}")),
    }
}

fn assert_golden(name: &str, got: &Value, vars: Vars<'_>) {
    if let Err(e) = matches(&golden(name), got, "", vars) {
        panic!("{name}: {e}\n{}", serde_json::to_string_pretty(got).unwrap());
    }
}

/// One JSON document on stdout, exit 0.
fn document(args: &[&str]) -> Value {
    let o = run(args);
    assert!(o.status.success(), "{args:?}: {:?}\n{}", o.status, String::from_utf8_lossy(&o.stderr));
    serde_json::from_str(&stdout(&o)).unwrap_or_else(|e| panic!("{args:?}: stdout is not one JSON document ({e}):\n{}", stdout(&o)))
}

/// The matcher itself refuses what it should: a changed value, an added key, a shorter array, a placeholder whose
/// value does not fit — so a golden comparison that passes is one that could have failed.
#[test]
fn the_golden_matcher_refuses_a_shape_change() {
    let want = serde_json::json!({ "a": 1, "h": "<sha256>", "p": "${OUT}/x.pem", "r": "<contains:nobody>", "l": [1, 2] });
    let vars: Vars<'_> = &[("OUT", "/tmp/o")];
    let good = || serde_json::json!({ "a": 1, "h": "0".repeat(64), "p": "/tmp/o/x.pem", "r": "error: nobody offers", "l": [1, 2] });
    assert!(matches(&want, &good(), "", vars).is_ok());
    let mut bads = Vec::new();
    for (k, v) in [("a", serde_json::json!(2)), ("h", serde_json::json!("XYZ")), ("p", serde_json::json!("/elsewhere/o/x.pem")),
                   ("r", serde_json::json!("error: someone")), ("l", serde_json::json!([1])), ("extra", serde_json::json!(0))] {
        let mut b = good();
        b[k] = v;
        bads.push(b);
    }
    for bad in bads {
        assert!(matches(&want, &bad, "", vars).is_err(), "{bad}");
    }
    assert!(matches(&want, &good(), "", &[]).is_err(), "a variable the test does not set fails, never passes");
}

/// `explain <trace> --format json`: the targets, steps, rules and counts of the text form, as one document.
#[test]
fn explain_a_trace_as_json_matches_its_golden() {
    let doc = document(&["explain", "tests/fixtures/cli/trace.jsonl", "--catalogue", "tests/fixtures/cli/catalogue.json", "--format", "json"]);
    assert_golden("explain.json", &doc, &[]);
    let only = document(&["explain", "tests/fixtures/cli/trace.jsonl", "--target", "route/optimize", "--format", "json"]);
    assert_golden("explain-target.json", &only, &[]);
    // `--format text` is the text form, unchanged; anything else is a usage error with no document.
    let text = run(&["explain", "tests/fixtures/cli/trace.jsonl", "--format", "text"]);
    assert!(text.status.success() && stdout(&text).starts_with("text/echo\n"), "{}", stdout(&text));
    let bad = run(&["explain", "tests/fixtures/cli/trace.jsonl", "--format", "yaml"]);
    assert_eq!(bad.status.code(), Some(2));
    assert!(bad.stdout.is_empty());
}

/// `explain --correlation <id> --format json` and `explain --closure <hash> --format json` keep the closure reader's
/// schema id, `mycelium.closure/1`, with `view` saying which.
#[test]
fn explain_a_correlation_and_a_closure_as_json_match_their_goldens() {
    let chain = document(&["explain", "--correlation", "run-1", "tests/fixtures/cli/records.jsonl", "--format", "json"]);
    assert_golden("explain-correlation.json", &chain, &[]);
    // The prefix a chain prints, as the text form takes it.
    let root = chain["records"][0]["hash"].as_str().unwrap().to_string();
    let closure = document(&["explain", "--closure", &root[..12], "tests/fixtures/cli/records.jsonl", "--fleet", "2", "--format", "json"]);
    assert_golden("explain-closure.json", &closure, &[]);
    let missing = document(&["explain", "--closure", &"0".repeat(64), "tests/fixtures/cli/records.jsonl", "--format", "json"]);
    assert_golden("explain-closure-missing.json", &missing, &[]);
    let refused = run(&["explain", "--closure", "0123", "tests/fixtures/cli/records.jsonl", "--format", "json"]);
    assert_eq!(refused.status.code(), Some(2), "a prefix too short is refused, as in the text form");
    assert!(refused.stdout.is_empty());
}

#[cfg(feature = "tls")]
mod tls {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("mycelium-cli-json-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    fn hex(b: &[u8]) -> String {
        b.iter().map(|x| format!("{x:02x}")).collect()
    }

    /// Every string the document holds, at any depth.
    fn strings(v: &Value, out: &mut Vec<String>) {
        match v {
            Value::String(s) => out.push(s.clone()),
            Value::Array(a) => a.iter().for_each(|v| strings(v, out)),
            Value::Object(o) => o.values().for_each(|v| strings(v, out)),
            _ => {}
        }
    }

    /// Each private key file in `dirs`, as hex: every block of it whole and its Ed25519 seed; and apart from these the raw public key that
    /// derives — the values a leaked key would print as (#767's review, L3).
    fn key_hexes(dirs: &[&Path]) -> (Vec<String>, Vec<String>) {
        use base64::Engine as _;
        use ed25519_dalek::pkcs8::DecodePrivateKey as _;
        let (mut out, mut public) = (Vec::new(), Vec::new());
        for dir in dirs {
            for entry in std::fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                let text = std::fs::read_to_string(&path).unwrap();
                if !text.contains("PRIVATE KEY-----") {
                    continue;
                }
                for block in text.split("-----BEGIN ").skip(1) {
                    let b64: String = block.lines().skip(1).take_while(|l| !l.starts_with("-----")).collect();
                    let bytes = base64::engine::general_purpose::STANDARD.decode(b64).unwrap();
                    if block.starts_with("PRIVATE KEY") {
                        let key = ed25519_dalek::SigningKey::from_pkcs8_der(&bytes).unwrap();
                        out.push(hex(&key.to_bytes()));
                        public.push(hex(&key.verifying_key().to_bytes()));
                    }
                    out.push(hex(&bytes));
                }
            }
        }
        assert!(!out.is_empty(), "the directories hold the keys just written");
        (out, public)
    }

    /// **No secrets.** A `tls` document names files and fingerprints only: no PEM block of any kind, no line of any
    /// key or certificate file written, no hex form of a key's DER, seed or raw public key, and every string a path, a
    /// 64-hex fingerprint, or one of the names the command was given. **One public key may be there:** a node's, in the `public_key` of
    /// its certificate under `tls show`, which an operator names to revoke it. No other field, no CA's or client's, and none of a key file.
    fn assert_no_secrets(doc: &Value, raw: &str, dirs: &[&Path], given: &[&str]) {
        assert!(!raw.contains("-----BEGIN") && !raw.contains("PRIVATE KEY"), "a PEM block in the output:\n{raw}");
        for dir in dirs {
            for entry in std::fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                if path.extension().is_some_and(|e| e == "json") {
                    continue; // the public file beside a client's key
                }
                let text = std::fs::read_to_string(path).unwrap();
                for line in text.lines().filter(|l| !l.starts_with("-----") && l.len() >= 16) {
                    assert!(!raw.contains(line), "a line of a written file is in the output: {line}");
                }
            }
        }
        let (secret, public) = key_hexes(dirs);
        for k in secret {
            assert!(!raw.contains(&k), "a private key's hex form is in the output: {k}");
        }
        let shown: Vec<&Value> = doc["files"].as_array().into_iter().flatten().collect();
        assert!(shown.iter().all(|f| f["kind"] == "node" || f.get("public_key").is_none()), "a public key beside a node's: {raw}");
        let named = shown.iter().filter_map(|f| f["public_key"].as_str()).fold(raw.to_string(), |raw, k| raw.replacen(&format!("\"public_key\": \"{k}\""), "", 1));
        for k in public {
            assert!(!named.contains(&k), "a public key's hex form is in the output: {k}");
        }
        let mut all = Vec::new();
        strings(doc, &mut all);
        for s in all {
            let hex = s.len() == 64 && s.chars().all(|c| c.is_ascii_hexdigit());
            let path = dirs.iter().any(|d| s.starts_with(&d.display().to_string()));
            let named = given.contains(&s.as_str()) || ["mycelium.tls/1", "ca", "issue", "pin", "node", "client"].contains(&s.as_str());
            assert!(hex || path || named, "a string that is neither a path, a fingerprint nor a given name: {s:?}");
        }
    }

    /// `tls ca`, `tls issue --node`, `tls issue --client` and `tls pin`, each with `--format json`: the files written
    /// and each certificate's SPKI SHA-256, matching the goldens; each issued fingerprint is the one `tls pin` prints;
    /// and no document carries key material.
    #[test]
    fn each_tls_subcommand_as_json_matches_its_golden_and_carries_no_secret() {
        let (ca, out) = (scratch("ca"), scratch("out"));
        let (ca_s, out_s) = (ca.display().to_string(), out.display().to_string());
        let vars: Vars<'_> = &[("CA", &ca_s), ("OUT", &out_s)];
        let check = |args: &[&str], golden_name: &str, given: &[&str]| -> Value {
            let o = run(args);
            assert!(o.status.success(), "{args:?}: {}", String::from_utf8_lossy(&o.stderr));
            let raw = stdout(&o);
            let doc: Value = serde_json::from_str(&raw).unwrap_or_else(|e| panic!("{args:?}: not one JSON document ({e}):\n{raw}"));
            assert_golden(golden_name, &doc, vars);
            let dirs: Vec<&Path> = [ca.as_path(), out.as_path()].into_iter().filter(|d| d.exists()).collect();
            assert_no_secrets(&doc, &raw, &dirs, given);
            doc
        };
        let minted = check(&["tls", "ca", "--out", &ca_s, "--format", "json"], "tls-ca.json", &[]);
        let node = check(&["tls", "issue", "--ca-dir", &ca_s, "--node", "127.0.0.1:7971", "--out", &out_s, "--format", "json"], "tls-issue-node.json", &["127.0.0.1:7971"]);
        assert_eq!(node["ca_spki_sha256"], minted["spki_sha256"], "the CA the node was issued under");
        // `--format` before the subcommand's own flags, too.
        let client = check(&["tls", "--format", "json", "issue", "--ca-dir", &ca_s, "--client", "svc", "--issuer", "fleet", "--out", &out_s], "tls-issue-client.json", &["svc", "fleet", "token:fleet/svc"]);
        // The public file a client reads its fleet from: what the command said, and nothing else.
        let about: Value = serde_json::from_str(&std::fs::read_to_string(client["client_file"].as_str().unwrap()).unwrap()).unwrap();
        assert_eq!(about, serde_json::json!({ "schema": "mycelium.client/1", "principal": "token:fleet/svc", "fleet_id": minted["fleet_id"] }));
        assert_eq!(node["fleet_id"], minted["fleet_id"], "one fleet, the CA's");
        let cert = node["cert"].as_str().unwrap().to_string();
        let pinned = check(&["tls", "pin", &cert, "--format", "json"], "tls-pin.json", &[]);
        assert_eq!(pinned["spki_sha256"], node["spki_sha256"], "issue's fingerprint is the pin");
        let text = run(&["tls", "pin", &cert]);
        assert_eq!(stdout(&text).trim(), node["spki_sha256"].as_str().unwrap(), "and the text form's line");
        // The client's fingerprint is its certificate's pin too (#767's review, L3).
        let client_pin = run(&["tls", "pin", client["cert"].as_str().unwrap()]);
        assert!(client_pin.status.success(), "{}", String::from_utf8_lossy(&client_pin.stderr));
        assert_eq!(stdout(&client_pin).trim(), client["spki_sha256"].as_str().unwrap(), "the client's fingerprint is its pin");
        assert_ne!(client["spki_sha256"], node["spki_sha256"]);
        // A refusal is on stderr with its exit code, and no document: a second CA, a key issued over without --force.
        for args in [
            vec!["tls", "ca", "--out", &ca_s, "--format", "json"],
            vec!["tls", "issue", "--ca-dir", &ca_s, "--node", "127.0.0.1:7971", "--out", &out_s, "--format", "json"],
            vec!["tls", "pin", &format!("{ca_s}/ca-cert.pem"), "--format", "json"],
            vec!["tls", "pin", &cert, "--format"],
        ] {
            let o = run(&args);
            assert_eq!(o.status.code(), Some(2), "{args:?}");
            assert!(o.stdout.is_empty(), "{args:?}: {}", stdout(&o));
        }
        let _ = (std::fs::remove_dir_all(&ca), std::fs::remove_dir_all(&out));
    }

    /// **`tls commit --format json` matches its golden** (identity-and-lifecycle I2; `docs/reference/cli-json.md`): the
    /// commitment's path, the successor's certificate and key paths and the successor's SPKI SHA-256 (not a pin: `tls
    /// pin` refuses a CA certificate), and no key material. Built with and without `provisional-ca-generation`: since the
    /// registered IANA PEN 67762 the binary commits (`deprecations.md` §196); it had no golden while the binary refused.
    /// A second commit is refused, exit 2, with no document.
    #[test]
    fn tls_commit_as_json_matches_its_golden_and_carries_no_secret() {
        let (ca, out) = (scratch("commit-ca"), scratch("commit-successor"));
        let (ca_s, out_s) = (ca.display().to_string(), out.display().to_string());
        let vars: Vars<'_> = &[("CA", &ca_s), ("OUT", &out_s)];
        assert!(run(&["tls", "ca", "--out", &ca_s]).status.success());
        let o = run(&["tls", "commit", "--ca-dir", &ca_s, "--successor", &out_s, "--format", "json"]);
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
        let raw = stdout(&o);
        let doc: Value = serde_json::from_str(&raw).unwrap_or_else(|e| panic!("not one JSON document ({e}):\n{raw}"));
        assert_golden("tls-commit.json", &doc, vars);
        assert_no_secrets(&doc, &raw, &[ca.as_path(), out.as_path()], &["commit"]);
        let again = run(&["tls", "commit", "--ca-dir", &ca_s, "--successor", &format!("{out_s}-2"), "--format", "json"]);
        assert_eq!(again.status.code(), Some(2), "a CA commits once");
        assert!(again.stdout.is_empty(), "no document for a refusal: {}", stdout(&again));
        let _ = (std::fs::remove_dir_all(&ca), std::fs::remove_dir_all(&out), std::fs::remove_dir_all(format!("{out_s}-2")));
    }

    /// **`tls show --format json` matches its golden** over a CA and what it issued, and names no secret; a directory
    /// holding a 2.x file exits 1 with the file listed and why, and a path that is not there is exit 2 with no document.
    #[test]
    fn tls_show_as_json_matches_its_golden_and_a_2x_file_exits_1() {
        let dir = scratch("show");
        let dir_s = dir.display().to_string();
        assert!(run(&["tls", "ca", "--out", &dir_s]).status.success());
        assert!(run(&["tls", "issue", "--ca-dir", &dir_s, "--node", "127.0.0.1:7973", "--out", &dir_s]).status.success());
        assert!(run(&["tls", "issue", "--ca-dir", &dir_s, "--client", "svc", "--issuer", "fleet", "--out", &dir_s]).status.success());
        let o = run(&["tls", "show", &dir_s, "--format", "json"]);
        assert_eq!(o.status.code(), Some(0), "{}", String::from_utf8_lossy(&o.stderr));
        let raw = stdout(&o);
        let doc: Value = serde_json::from_str(&raw).unwrap_or_else(|e| panic!("not one JSON document ({e}):\n{raw}"));
        assert_golden("tls-show.json", &doc, &[("CA", &dir_s)]);
        let fleet = doc["files"][2]["fleet_id"].as_str().unwrap();
        let named = format!("Mycelium fleet {} CA generation 0", &fleet[..16]);
        assert_no_secrets(&doc, &raw, &[dir.as_path()], &["show", "key", "client_key", "issue_list", "valid", "127.0.0.1:7973", "token:fleet/svc", &named]);

        // A directory that holds nothing, and one that holds two fleets', is no fleet's. Seen failing first: exit 0 for both.
        let other = scratch("show-other");
        std::fs::create_dir_all(&other).unwrap();
        let other_s = other.display().to_string();
        let problem = |json: bool| {
            let mut args = vec!["tls", "show", other_s.as_str()];
            if json { args.extend(["--format", "json"]); }
            let o = run(&args);
            let said = if json { serde_json::from_str::<Value>(&stdout(&o)).unwrap()["problem"].as_str().unwrap_or_default().to_string() } else { String::from_utf8_lossy(&o.stderr).into_owned() };
            (o.status.code(), said)
        };
        for json in [false, true] {
            let (code, said) = problem(json);
            assert!(code == Some(1) && said.contains("no certificate"), "empty: {code:?} {said}");
        }
        assert!(run(&["tls", "ca", "--out", &other_s]).status.success());
        std::fs::copy(dir.join("127_0_0_1_7973.cert.pem"), other.join("node.pem")).unwrap();
        for json in [false, true] {
            let (code, said) = problem(json);
            assert!(code == Some(1) && said.contains("2 fleets") && said.contains(&fleet[..16]), "two fleets: {code:?} {said}");
        }
        let _ = std::fs::remove_dir_all(&other);

        std::fs::write(dir.join("ca-cert.pem"), include_str!("../mycelium-core/tests/fixtures/certs/2x/fleet/ca-cert.pem")).unwrap();
        let old = run(&["tls", "show", &format!("{dir_s}/ca-cert.pem")]);
        assert_eq!(old.status.code(), Some(1), "a 2.x CA");
        assert!(stdout(&old).contains("REFUSED") && stdout(&old).contains("not made for Mycelium 3.0"), "{}", stdout(&old));
        let absent = run(&["tls", "show", &format!("{dir_s}/nothing.pem"), "--format", "json"]);
        assert_eq!((absent.status.code(), absent.stdout.is_empty()), (Some(2), true));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// **`tls issue --consent --format json` matches its golden** (identity-and-lifecycle I7, `kind: "consent"`; #800's
    /// review, finding 7): the principal, the grade beside `grade_source: "operator"` (what the operator vouches for),
    /// the certificate's path and SPKI SHA-256, and **no `key`** — none is written, and nothing secret is printed. Seen
    /// failing first with the golden expecting `grade_source` before the binary printed it.
    #[test]
    fn tls_issue_consent_as_json_matches_its_golden_and_names_no_key() {
        let (ca, out, keys) = (scratch("consent-ca"), scratch("consent-out"), scratch("consent-keys"));
        let (ca_s, out_s) = (ca.display().to_string(), out.display().to_string());
        let vars: Vars<'_> = &[("CA", &ca_s), ("OUT", &out_s)];
        assert!(run(&["tls", "ca", "--out", &ca_s]).status.success());
        std::fs::create_dir_all(&keys).unwrap();
        let pem = keys.join("pub.pem");
        std::fs::write(&pem, rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).unwrap().public_key_pem()).unwrap();
        let pem_s = pem.display().to_string();
        let o = run(&["tls", "issue", "--ca-dir", &ca_s, "--client", "dev", "--consent", "--public-key", &pem_s, "--grade", "tty",
            "--issuer", "fleet", "--out", &out_s, "--format", "json"]);
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
        let raw = stdout(&o);
        let doc: Value = serde_json::from_str(&raw).unwrap_or_else(|e| panic!("not one JSON document ({e}):\n{raw}"));
        assert_golden("tls-issue-consent.json", &doc, vars);
        assert!(doc.get("key").is_none(), "a consent issue names no key file");
        assert_no_secrets(&doc, &raw, &[ca.as_path(), out.as_path()], &["dev", "fleet", "consent:fleet/dev", "tty", "consent", "operator"]);
        let _ = (std::fs::remove_dir_all(&ca), std::fs::remove_dir_all(&out), std::fs::remove_dir_all(&keys));
    }

    /// A directory another local user can write is named in `warnings` by `issue --client` as by `issue --node`
    /// (#767's review, L2). Seen failing first: `--client` printed `"warnings": []`.
    #[cfg(unix)]
    #[test]
    fn issue_client_warns_of_a_directory_others_can_write() {
        use std::os::unix::fs::PermissionsExt;
        let (ca, out) = (scratch("warn-ca"), scratch("warn-out"));
        let (ca_s, out_s) = (ca.display().to_string(), out.display().to_string());
        assert!(run(&["tls", "ca", "--out", &ca_s]).status.success());
        std::fs::create_dir_all(&out).unwrap();
        std::fs::set_permissions(&out, std::fs::Permissions::from_mode(0o777)).unwrap();
        for (args, what) in [
            (vec!["tls", "issue", "--ca-dir", &ca_s, "--client", "svc", "--issuer", "fleet", "--out", &out_s, "--format", "json"], "client"),
            (vec!["tls", "issue", "--ca-dir", &ca_s, "--node", "127.0.0.1:7972", "--out", &out_s, "--format", "json"], "node"),
        ] {
            let o = run(&args);
            assert!(o.status.success(), "{what}: {}", String::from_utf8_lossy(&o.stderr));
            let doc: Value = serde_json::from_str(&stdout(&o)).unwrap();
            let warnings = doc["warnings"].as_array().unwrap();
            assert_eq!(warnings.len(), 1, "{what}: {doc:#}");
            assert!(warnings[0].as_str().unwrap().contains("writable by group or others"), "{what}: {doc:#}");
        }
        let text = run(&["tls", "issue", "--ca-dir", &ca_s, "--client", "svc", "--issuer", "fleet", "--out", &out_s, "--force"]);
        assert!(String::from_utf8_lossy(&text.stderr).contains("warning: TLS:"), "the text form warns on stderr");
        let _ = (std::fs::remove_dir_all(&ca), std::fs::remove_dir_all(&out));
    }
}

#[cfg(feature = "gateway")]
#[path = "support/ports.rs"]
mod ports;

#[cfg(feature = "gateway")]
mod declare {
    use super::*;
    use std::io::{BufRead, BufReader, Read, Write};
    use std::sync::Arc;
    use std::time::Duration;

    use mycelium::{GossipAgent, GossipConfig, NodeId};

    /// The shared allocator (#904): `test_util` needs a feature this target's CI step does not enable.
    use crate::ports::alloc_port;

    async fn gateway_node() -> (Arc<GossipAgent>, String) {
        let (port, http) = (alloc_port(), alloc_port());
        let mut cfg = GossipConfig::default();
        cfg.bind_port = port;
        cfg.http_port = Some(http);
        cfg.gateway_auth_token = Some("s3cret".into());
        let agent = Arc::new(GossipAgent::new(NodeId::new("127.0.0.1", port).unwrap(), cfg));
        agent.start().await.expect("starts");
        let base = format!("http://127.0.0.1:{http}");
        let client = reqwest::Client::new();
        for _ in 0..100 {
            if client.get(format!("{base}/health")).send().await.is_ok_and(|r| r.status().is_success()) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        (agent, base)
    }

    fn project(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("mycelium-cli-json-declare-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("units")).unwrap();
        std::fs::write(dir.join("units/a.toml"), "principal = \"a\"\n\n[[capability]]\nns = \"demo\"\nname = \"thing\"\nttl_secs = 30\n").unwrap();
        dir
    }

    /// Each line of stdout, parsed as one JSON object — the `declare --format json` contract.
    fn lines(raw: &str) -> Vec<Value> {
        raw.lines().map(|l| serde_json::from_str(l).unwrap_or_else(|e| panic!("not one JSON object per line ({e}): {l}"))).collect()
    }

    fn declare_args(dir: &Path, gateway: &str, extra: &[&str]) -> Vec<String> {
        let mut a: Vec<String> = ["declare", &dir.display().to_string(), "--gateway", gateway, "--token", "s3cret", "--format", "json"]
            .iter().map(|s| s.to_string()).collect();
        a.extend(extra.iter().map(|s| s.to_string()));
        a
    }

    fn sigint(pid: u32) {
        assert!(Command::new("kill").args(["-INT", &pid.to_string()]).status().unwrap().success());
    }

    /// `declare --format json` once: one line, the `declared` event; a unit `wire-check` refuses: one line, the
    /// `refused` event, exit 1; `--watch`: the `declared` event, then at SIGINT `retracting` and `retracted`.
    #[tokio::test(flavor = "multi_thread")]
    async fn declare_as_json_matches_its_goldens_once_refused_and_watched() {
        let (agent, base) = gateway_node().await;
        let vars: Vars<'_> = &[("GATEWAY", &base)];
        let dir = project("once");
        let once = tokio::task::spawn_blocking({
            let a = declare_args(&dir, &base, &[]);
            move || mycelium().args(&a).output().unwrap()
        }).await.unwrap();
        assert!(once.status.success(), "{}", String::from_utf8_lossy(&once.stderr));
        let got = lines(&stdout(&once));
        assert_eq!(got.len(), 1, "once is one line");
        assert_golden("declare.json", &got[0], vars);

        let refused_dir = project("refused");
        std::fs::write(refused_dir.join("units/b.toml"), "principal = \"b\"\n\n[[requirement]]\nns = \"nobody\"\nname = \"offers\"\n").unwrap();
        let refused = tokio::task::spawn_blocking({
            let a = declare_args(&refused_dir, &base, &[]);
            move || mycelium().args(&a).output().unwrap()
        }).await.unwrap();
        assert_eq!(refused.status.code(), Some(1));
        let got = lines(&stdout(&refused));
        assert_eq!(got.len(), 1, "{got:?}");
        assert_golden("declare-refused.json", &got[0], vars);

        // Watched: the first event, then SIGINT, then the retraction. The child's stdout is read a line at a time on a
        // blocking thread so the node in this process keeps serving.
        let mut child = mycelium().args(declare_args(&dir, &base, &["--watch", "--poll-ms", "100", "--lease-secs", "3"])).stdout(std::process::Stdio::piped()).spawn().unwrap();
        let pid = child.id();
        let out = child.stdout.take().unwrap();
        let read = tokio::task::spawn_blocking(move || {
            let mut reader = BufReader::new(out);
            let mut first = String::new();
            reader.read_line(&mut first).unwrap();
            sigint(pid);
            let mut rest = String::new();
            reader.read_to_string(&mut rest).unwrap();
            let status = child.wait().unwrap();
            (first + &rest, status)
        });
        let (raw, status) = tokio::time::timeout(Duration::from_secs(30), read).await.expect("the watch stops at SIGINT").unwrap();
        assert!(status.success(), "{status:?}\n{raw}");
        let got = lines(&raw);
        assert_eq!(got.len(), 3, "{raw}");
        assert_golden("declare-watch-declared.json", &got[0], vars);
        assert_golden("declare-watch-retracting.json", &got[1], vars);
        assert_golden("declare-watch-retracted.json", &got[2], vars);

        agent.shutdown().await;
        let _ = (std::fs::remove_dir_all(&dir), std::fs::remove_dir_all(&refused_dir));
    }

    /// A gateway that answers `POST /gateway/units/declare` after `delay` with handle `h-1`, a heartbeat or a `DELETE`
    /// with `{}`, each on its own connection; with `stop_after_declare` it stops listening once it has answered the
    /// declaration, so the retraction finds no gateway. Each request line is sent on the channel as it arrives.
    fn fake_gateway(delay: Duration, stop_after_declare: bool) -> (String, std::sync::mpsc::Receiver<String>) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { continue };
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut head = String::new();
                let mut length = 0usize;
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                        break;
                    }
                    if let Some(v) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                        length = v.trim().parse().unwrap_or(0);
                    }
                    if head.is_empty() {
                        head = line.trim().to_string();
                    }
                }
                let mut body = vec![0u8; length];
                let _ = reader.read_exact(&mut body);
                let _ = tx.send(head.clone());
                let declare = head.starts_with("POST /gateway/units/declare");
                if declare {
                    std::thread::sleep(delay);
                }
                let reply = if declare { r#"{"handle_id":"h-1","not_enforced":[]}"# } else { "{}" };
                let _ = write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}", reply.len());
                let _ = stream.flush();
                if declare && stop_after_declare {
                    return; // the listener is dropped: a connection is refused from here on
                }
            }
        });
        (base, rx)
    }

    /// The watch's stdout and exit status, with SIGINT sent once `when` returns.
    fn watch_until(dir: &Path, gateway: &str, when: impl FnOnce(&mut BufReader<std::process::ChildStdout>) -> String) -> (String, std::process::ExitStatus) {
        let mut child = mycelium().args(declare_args(dir, gateway, &["--watch", "--poll-ms", "100", "--lease-secs", "90"]))
            .stdout(std::process::Stdio::piped()).spawn().unwrap();
        let mut reader = BufReader::new(child.stdout.take().unwrap());
        let before = when(&mut reader);
        sigint(child.id());
        let mut rest = String::new();
        reader.read_to_string(&mut rest).unwrap();
        (before + &rest, child.wait().unwrap())
    }

    /// **The gateway down at retract time** (#767's review, M1): `retracting` before the retraction, and `retracted`
    /// after it naming the unit whose DELETE nobody answered, exit 1 — never a count of declarations as if retracted.
    /// Seen failing first: the event said `"declarations": 1` before the retraction ran, and its error was discarded.
    #[test]
    fn a_retraction_the_gateway_does_not_answer_is_reported_failed() {
        let (base, _seen) = fake_gateway(Duration::ZERO, true);
        let dir = project("retract-down");
        let (raw, status) = watch_until(&dir, &base, |r| {
            let mut first = String::new();
            r.read_line(&mut first).unwrap();
            first
        });
        assert_eq!(status.code(), Some(1), "{status:?}\n{raw}");
        let got = lines(&raw);
        assert_eq!(got.len(), 3, "{raw}");
        assert_eq!(got[0]["event"], "declared", "{raw}");
        assert_eq!(got[1], serde_json::json!({ "schema": "mycelium.declare/1", "event": "retracting", "declarations": 1 }));
        assert_golden("declare-watch-retract-failed.json", &got[2], &[]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// **A Ctrl-C during the first tick** is a retraction (#767's review, L5): the SIGINT is sent while the gateway is
    /// still holding the first `POST`, and the watch finishes the tick, prints it, and retracts. Seen failing first: the
    /// handler was installed after the first tick, so the signal killed the process with nothing retracted.
    #[test]
    fn a_ctrl_c_during_the_first_tick_retracts() {
        let (base, seen) = fake_gateway(Duration::from_millis(1500), false);
        let dir = project("first-tick");
        let (raw, status) = watch_until(&dir, &base, |_| {
            let first = seen.recv_timeout(Duration::from_secs(30)).expect("the first tick's request reaches the gateway");
            assert!(first.starts_with("POST /gateway/units/declare"), "{first}");
            String::new()
        });
        assert!(status.success(), "{status:?}\n{raw}");
        let got = lines(&raw);
        assert_eq!(got.iter().map(|v| v["event"].as_str().unwrap()).collect::<Vec<_>>(), ["declared", "retracting", "retracted"], "{raw}");
        assert_eq!(got[2]["retracted"], serde_json::json!(["a"]));
        assert!(seen.recv_timeout(Duration::from_secs(5)).unwrap().starts_with("DELETE /gateway/capability/h-1"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// Identity-and-lifecycle N5: `skills list` and `skills get fleet` as `mycelium.skills/1`. `${GUIDE}` in the golden is
/// the guide's file with the binary's release tag filled in, so the document's `text` is the embedded guide, whole;
/// the text form prints the same bytes and nothing else.
#[test]
fn skills_as_json_match_their_goldens_and_the_text_form_is_the_guide() {
    let guide = std::fs::read_to_string("docs/reference/agent-skills/fleet.md")
        .expect("the guide")
        .replace("{{MYCELIUM_TAG}}", &format!("v{}", env!("CARGO_PKG_VERSION")));
    assert_golden("skills-list.json", &document(&["skills", "list", "--format", "json"]), &[]);
    assert_golden("skills-get.json", &document(&["skills", "get", "fleet", "--format", "json"]), &[("GUIDE", &guide)]);

    for args in [&["skills", "get", "fleet"][..], &["skills", "get", "fleet", "--format", "text"]] {
        let text = run(args);
        assert!(text.status.success() && text.stderr.is_empty(), "{:?}", text);
        assert_eq!(stdout(&text), guide, "the text form is the guide's bytes, the tag filled in");
    }
    assert!(!guide.contains("{{") && guide.contains(&format!("/tags/v{}.tar.gz", env!("CARGO_PKG_VERSION"))));
    let list = run(&["skills", "list"]);
    assert!(list.status.success() && stdout(&list).starts_with("fleet  "), "{:?}", list);
}

/// A refusal is stderr and a non-zero exit with nothing on stdout, in either format: a guide the binary does not
/// serve (named, with the ones it does), no verb, a verb it does not have, a bad `--format`. `--help` is exit 0.
#[test]
fn skills_refuses_on_stderr_with_nothing_on_stdout() {
    for args in [&["skills", "get", "nope"][..], &["skills", "get", "nope", "--format", "json"], &["skills"], &["skills", "get"],
                 &["skills", "put", "fleet"], &["skills", "get", "fleet", "--format", "yaml"], &["skills", "list", "--format"],
                 &["skills", "get", "fleet", "extra"], &["skills", "list", "--verbose"]] {
        let o = run(args);
        assert_eq!(o.status.code(), Some(2), "{args:?}");
        assert!(o.stdout.is_empty(), "{args:?}: {}", stdout(&o));
        assert!(!o.stderr.is_empty(), "{args:?}");
    }
    let unknown = run(&["skills", "get", "nope"]);
    let err = String::from_utf8_lossy(&unknown.stderr).to_string();
    assert!(err.contains("no guide named `nope`") && err.contains("fleet"), "{err}");
    let help = run(&["skills", "--help"]);
    assert!(help.status.success() && help.stdout.is_empty() && String::from_utf8_lossy(&help.stderr).contains("mycelium skills get <name>"));
    // The node's own usage lists it, so `--help` and the guide's table name the same subcommands.
    let usage = run(&["--help"]);
    assert!(String::from_utf8_lossy(&usage.stderr).contains("mycelium skills list | get <name> [--format text|json]  (agent guides)"), "{}", String::from_utf8_lossy(&usage.stderr));
    assert!(String::from_utf8_lossy(&help.stderr).contains("Not the prompt skills a node serves"), "the two senses of `skills` are told apart where the command is");
}

/// **The guide's output rule, against the binary** (#770's review, F1). The agent guide says a usage error leaves
/// stdout empty, and that a run that finds a problem still prints its document and exits 1. `doctor --format json`
/// over a configuration `start()` would refuse is the second: exit 1, one `mycelium.doctor/1` document on stdout
/// carrying the refusal. A usage error of the same command is the first: exit 2, nothing on stdout.
#[test]
fn a_doctor_that_would_refuse_prints_its_document_and_exits_1() {
    let dir = std::env::temp_dir().join(format!("mycelium-cli-json-doctor-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let config = dir.join("node.toml");
    // The secure profile with nothing it requires configured: `start()` refuses, naming each unmet guarantee.
    std::fs::write(&config, "profile = \"secure-single-domain\"\n").unwrap();
    let o = run(&["doctor", config.to_str().unwrap(), "--format", "json"]);
    assert_eq!(o.status.code(), Some(1), "{}", String::from_utf8_lossy(&o.stderr));
    let doc: Value = serde_json::from_str(&stdout(&o)).unwrap_or_else(|e| panic!("stdout is not one JSON document ({e}):\n{}", stdout(&o)));
    assert_eq!(doc["schema"], "mycelium.doctor/1");
    assert!(doc["refusal"].is_string() || doc["refusal"].is_object(), "the document carries the refusal: {}", doc["refusal"]);

    // `wire-check` likewise: a declaration with an error is exit 1 and its document, not an empty stdout.
    let wc = run(&["wire-check", "tests/fixtures/units/unwired", "--format", "json"]);
    assert_eq!(wc.status.code(), Some(1), "{}", String::from_utf8_lossy(&wc.stderr));
    let doc: Value = serde_json::from_str(&stdout(&wc)).unwrap_or_else(|e| panic!("wire-check's stdout is not one JSON document ({e}):\n{}", stdout(&wc)));
    assert_eq!(doc["schema"], "mycelium.design/declaration/1");

    let usage = run(&["doctor", "--format"]);
    assert_eq!(usage.status.code(), Some(2));
    assert!(usage.stdout.is_empty() && !usage.stderr.is_empty(), "a usage error leaves stdout empty");
    let _ = std::fs::remove_dir_all(&dir);
}

/// ER46 (engineering review R25): `doctor` names the layer that set a field, by presence. An environment override
/// whose value equals the default, or equals what the file says, is the environment's; a field the file writes at
/// its default value is the file's. Run against the binary, so the environment is the child's own and no test in this
/// process races it. Seen failing first: `bind_address` and `bind_port` read `default` and `file`, and
/// `max_connections` read `default`, while the source was found by comparing values.
#[test]
fn doctor_names_the_layer_that_set_a_field_even_at_the_same_value() {
    let dir = std::env::temp_dir().join(format!("mycelium-cli-json-doctor-sources-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let config = dir.join("node.toml");
    std::fs::write(&config, "bind_port = 7931\nmax_connections = 1024\n").unwrap();
    let mut cmd = mycelium();
    for (k, _) in std::env::vars_os() {
        if k.to_string_lossy().starts_with("GOSSIP_") {
            cmd.env_remove(&k);
        }
    }
    let o = cmd
        .args(["doctor", config.to_str().unwrap(), "--format", "json"])
        .env("GOSSIP_BIND_ADDRESS", "127.0.0.1") // the default's value
        .env("GOSSIP_BIND_PORT", "7931") // the file's value
        .output()
        .expect("the mycelium binary runs");
    let doc: Value = serde_json::from_str(&stdout(&o)).unwrap_or_else(|e| panic!("stdout is not one JSON document ({e}):\n{}\n{}", stdout(&o), String::from_utf8_lossy(&o.stderr)));
    let source = |key: &str| {
        doc["effective"].as_array().expect("effective").iter().find(|f| f["key"] == key).unwrap_or_else(|| panic!("no field {key}"))["source"].clone()
    };
    assert_eq!(source("bind_address"), "env", "an override equal to the default is the environment's");
    assert_eq!(source("bind_port"), "env", "an override equal to the file's value is the environment's");
    assert_eq!(source("max_connections"), "file", "a field the file writes at its default value is the file's");
    assert_eq!(source("default_ttl"), "default", "a field no layer sets is the default's");
    let _ = std::fs::remove_dir_all(&dir);
}

/// `deprecations.md` §221, the environment half: a `GOSSIP_*` variable no reader consumes is named by `doctor` in both
/// forms and refuses nothing; one `apply_env_overrides` reads and one the binary reads elsewhere (`GOSSIP_RECORD_SEED`)
/// are not named, and the warning `apply_env_overrides` logs is on stderr. Run against the binary, so the environment
/// is the child's own. Seen failing first with no `unknown_env_vars` field in the document, and (#984's review, S1)
/// with `apply_env_overrides`' warning loop stubbed out.
#[test]
fn doctor_names_an_unknown_gossip_env_var() {
    let dir = std::env::temp_dir().join(format!("mycelium-cli-json-doctor-env-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let config = dir.join("node.toml");
    std::fs::write(&config, "bind_port = 7932\n").unwrap();
    let doctor = |format: &[&str]| {
        let mut cmd = mycelium();
        for (k, _) in std::env::vars_os() {
            if k.to_string_lossy().starts_with("GOSSIP_") {
                cmd.env_remove(&k);
            }
        }
        cmd.args(["doctor", config.to_str().unwrap()])
            .args(format)
            .env("GOSSIP_BIND_PROT", "7001") // misspelt
            .env("GOSSIP_MAX_CONNECTIONS", "512") // read by apply_env_overrides
            .env("GOSSIP_RECORD_SEED", "1") // read by the binary itself
            .env_remove("RUST_LOG") // the binary's default filter, which shows `warn`
            .output()
            .expect("the mycelium binary runs")
    };
    let o = doctor(&["--format", "json"]);
    let doc: Value = serde_json::from_str(&stdout(&o)).unwrap_or_else(|e| panic!("stdout is not one JSON document ({e}):\n{}\n{}", stdout(&o), String::from_utf8_lossy(&o.stderr)));
    assert_eq!(doc["unknown_env_vars"], serde_json::json!(["GOSSIP_BIND_PROT"]), "the misspelt variable only");
    assert!(doc["refusal"].is_null() || doc["refusal"]["stage"] != "environment", "an unknown variable refuses nothing: {}", doc["refusal"]);
    let logs = String::from_utf8_lossy(&o.stderr);
    assert!(logs.contains("unknown environment variable") && logs.contains("`GOSSIP_BIND_PROT`"), "the node warns, on stderr:\n{logs}");
    assert!(!logs.contains("`GOSSIP_RECORD_SEED`") && !logs.contains("`GOSSIP_MAX_CONNECTIONS`"), "only about the unknown one:\n{logs}");
    let text = stdout(&doctor(&[]));
    assert!(text.contains("unknown environment variables (1, ignored — misspelt, or a newer release's): GOSSIP_BIND_PROT"), "{text}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// **A node asked for the removed node-as-caller gateway mode does not start** (3.0.0): from its file or its environment,
/// the binary exits non-zero naming `gateway_caller_profile` and what replaced it, and `doctor` reports the same refusal.
/// Run against the binary, so the environment is the child's own. Seen failing first on 2.46.0: `doctor` reported no
/// refusal.
#[test]
fn a_node_asked_for_the_removed_caller_profile_is_refused() {
    let dir = std::env::temp_dir().join(format!("mycelium-cli-json-caller-profile-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let (clean, legacy) = (dir.join("clean.toml"), dir.join("legacy.toml"));
    std::fs::write(&clean, "bind_port = 7933\n").unwrap();
    std::fs::write(&legacy, "bind_port = 7933\ngateway_caller_profile = \"legacy\"\n").unwrap();
    let run = |args: &[&str], env: Option<&str>| {
        let mut cmd = mycelium();
        for (k, _) in std::env::vars_os() {
            if k.to_string_lossy().starts_with("GOSSIP_") {
                cmd.env_remove(&k);
            }
        }
        if let Some(v) = env {
            cmd.env("GOSSIP_GATEWAY_CALLER_PROFILE", v);
        }
        cmd.args(args).output().expect("the mycelium binary runs")
    };
    for (config, env, stage) in [(&legacy, None, "load"), (&clean, Some("legacy"), "environment")] {
        let o = run(&["doctor", config.to_str().unwrap(), "--format", "json"], env);
        let doc: Value = serde_json::from_str(&stdout(&o)).unwrap_or_else(|e| panic!("stdout is not one JSON document ({e}):\n{}", stdout(&o)));
        assert_eq!(doc["refusal"]["stage"], stage, "{}", doc["refusal"]);
        let reason = doc["refusal"].to_string();
        assert!(reason.contains("gateway_caller_profile") && reason.contains("removed in 3.0.0"), "{reason}");
        // The node itself, reached only once `doctor` refuses: before the removal it would have started and stayed up.
        let o = run(&["-c", config.to_str().unwrap()], env);
        assert!(!o.status.success(), "{stage}: the node does not start");
        let said = format!("{}{}", stdout(&o), String::from_utf8_lossy(&o.stderr));
        assert!(said.contains("gateway_caller_profile") && said.contains("removed in 3.0.0"), "{stage}: {said}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// **A node does not start from a file or an environment that names a removed setting** (3.0.0, `deprecations.md`
/// §262): the binary's own three ways in — `-c` with the key, `-c` with a clean file and the variable set, and no
/// `-c` with the variable set — exit non-zero, naming the setting as it was written. `mycelium doctor` reports the
/// refusal, and does not also list the variable as ignored. A node that ignored the setting would run until killed, so
/// each run is given a bound and killed at it.
#[test]
fn a_node_does_not_start_while_a_removed_setting_is_named() {
    let dir = std::env::temp_dir().join(format!("mycelium-cli-removed-setting-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let (stale, clean) = (dir.join("stale.toml"), dir.join("clean.toml"));
    std::fs::write(&stale, "consensus_votes_to_proposer = false\n").unwrap();
    std::fs::write(&clean, "").unwrap();
    let (key, var) = ("consensus_votes_to_proposer", "GOSSIP_CONSENSUS_VOTES_TO_PROPOSER");
    let command = |args: &[&str], set: bool| {
        let mut cmd = mycelium();
        for (k, _) in std::env::vars_os() {
            if k.to_string_lossy().starts_with("GOSSIP_") {
                cmd.env_remove(&k);
            }
        }
        cmd.args(args).env_remove("RUST_LOG");
        if set {
            cmd.env(var, "true");
        }
        cmd
    };
    for (args, set, named) in [
        (vec!["-c", stale.to_str().unwrap()], false, key),
        (vec!["-c", clean.to_str().unwrap()], true, var),
        (vec![], true, var),
    ] {
        let mut child = command(&args, set)
            .stdin(std::process::Stdio::null()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped())
            .spawn().expect("the mycelium binary runs");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        while child.try_wait().unwrap().is_none() && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        let ran_on = child.try_wait().unwrap().is_none();
        let _ = child.kill();
        let o = child.wait_with_output().unwrap();
        let said = format!("{}{}", stdout(&o), String::from_utf8_lossy(&o.stderr));
        assert!(!ran_on, "{args:?}: the node started with {named} set:\n{said}");
        assert!(!o.status.success() && said.contains(named) && said.contains("removed in 3.0.0"), "{args:?}: {:?}\n{said}", o.status);
    }
    let o = command(&["doctor", clean.to_str().unwrap(), "--format", "json"], true).output().unwrap();
    let doc: Value = serde_json::from_str(&stdout(&o)).expect("one JSON document");
    assert!(doc["refusal"].to_string().contains(var), "the doctor names the refusal: {}", doc["refusal"]);
    assert_eq!(doc["unknown_env_vars"], serde_json::json!([]), "refused, so not listed as ignored");
    let _ = std::fs::remove_dir_all(&dir);
}

/// `mycelium identity`: the list and the revocation as JSON, and what `revoke` refuses to do unasked.
#[cfg(all(feature = "gateway", feature = "tls", feature = "compliance"))]
mod identity {
    use super::*;
    use crate::ports::alloc_port;
    use mycelium::{GossipAgent, GossipConfig, NodeId, TlsConfig};
    use std::time::Duration;

    #[tokio::test(flavor = "multi_thread")]
    async fn identity_as_json_matches_its_goldens_and_a_theft_needs_its_time() {
        let dir = std::env::temp_dir().join(format!("mycelium-cli-identity-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (port, http) = (alloc_port(), alloc_port());
        let mut cfg = GossipConfig::default();
        cfg.bind_port = port;
        cfg.http_port = Some(http);
        cfg.gateway_auth_token = Some("s3cret".into());
        let mut tls = TlsConfig::default();
        tls.auto_cert_dir = dir.clone();
        cfg.tls = Some(tls);
        let id = NodeId::new("127.0.0.1", port).unwrap();
        let agent = GossipAgent::new(id.clone(), cfg);
        agent.start().await.expect("starts");
        let hex = |k: [u8; 32]| k.iter().map(|b| format!("{b:02x}")).collect::<String>();
        let old = hex(agent.identity_public_key().unwrap());
        let new = hex(agent.rotate_identity(Duration::from_millis(10)).await.unwrap());
        let base = format!("http://127.0.0.1:{http}");
        let cli = async |args: &[&str]| {
            let mut all = vec!["identity".to_string()];
            all.extend(args.iter().map(|a| a.to_string()));
            all.extend(["--gateway".into(), base.clone(), "--token".into(), "s3cret".into()]);
            tokio::task::spawn_blocking(move || mycelium().args(&all).stdin(std::process::Stdio::null()).output().unwrap()).await.unwrap()
        };
        // The rotation's own record: polled, since the watcher's fold counts it.
        let mut list = Value::Null;
        for _ in 0..200 {
            list = serde_json::from_str(&stdout(&cli(&["revocations", "--format", "json"]).await)).unwrap();
            if !list["revocations"].as_array().unwrap().is_empty() { break; }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        let retired = list["revocations"][0]["cut_off"].clone();
        let no_time = cli(&["revoke", "--key", &old]).await;
        let not_confirmed = cli(&["revoke", "--key", &old, "--stolen-since", "2026-10-14T17:46:40Z"]).await;
        let still = cli(&["revocations"]).await;
        let said = cli(&["revoke", "--key", &old, "--stolen-since", "2026-10-14T17:46:40Z", "--reason", "lost laptop", "--yes", "--format", "json"]).await;
        let after = cli(&["revocations", "--node", id.as_str(), "--format", "json"]).await;
        let refused = cli(&["revoke", "--key", &new, "--stolen-since", "2026-10-14", "--yes"]).await;
        agent.shutdown().await;
        let _ = std::fs::remove_dir_all(&dir);
        let err = |o: &Output| String::from_utf8_lossy(&o.stderr).into_owned();
        assert_eq!((no_time.status.code(), stdout(&no_time).as_str()), (Some(2), ""));
        assert!(err(&no_time).contains("--stolen-since is required") && err(&no_time).contains("too late") && err(&no_time).contains("too early"), "{}", err(&no_time));
        assert_eq!(not_confirmed.status.code(), Some(2), "without a terminal and without --yes: {}", err(&not_confirmed));
        assert!(stdout(&still).contains("retired at") && !stdout(&still).contains("stolen"), "UNASKED: {}", stdout(&still));
        let mut after: Value = serde_json::from_str(&stdout(&after)).unwrap();
        // A number in the document, and a string where the golden names it.
        assert_eq!(after["revocations"][1]["cut_off"], retired);
        after["revocations"][1]["cut_off"] = Value::String(retired.to_string());
        let retired = retired.to_string();
        let vars: Vars<'_> = &[("NODE", id.as_str()), ("OLD", &old), ("NEW", &new), ("RETIRED", &retired)];
        assert_golden("identity-revoke.json", &serde_json::from_str(&stdout(&said)).unwrap_or_else(|e| panic!("{e}: {}", err(&said))), vars);
        assert_golden("identity-revocations.json", &after, vars);
        assert_eq!(refused.status.code(), Some(1));
        assert!(err(&refused).contains("Replace it first"), "{}", err(&refused));
    }
    /// **The emergency, walked once by what the commands print**: a key is stolen, the CA issues a new one over the same files, the node
    /// restarts, and the old key is called stolen. `tls show` prints the name `--key` takes, `tls issue --force` prints the key it replaces, and
    /// the file shows the new key from then on: `revoke` says that this is the one in use and sends nothing.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_stolen_key_is_replaced_and_revoked_by_what_the_commands_print() {
        let dir = std::env::temp_dir().join(format!("mycelium-cli-stolen-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (ca, out) = (dir.join("ca"), dir.join("node"));
        let (ca_dir, out_dir) = (ca.display().to_string(), out.display().to_string());
        let (port, http) = (alloc_port(), alloc_port());
        let id = NodeId::new("127.0.0.1", port).unwrap();
        let base = format!("http://127.0.0.1:{http}");
        let run = async |args: &[&str]| {
            let all: Vec<String> = args.iter().map(|a| a.to_string()).collect();
            tokio::task::spawn_blocking(move || mycelium().args(&all).stdin(std::process::Stdio::null()).output().unwrap()).await.unwrap()
        };
        let err = |o: &Output| String::from_utf8_lossy(&o.stderr).into_owned();
        let revoke = async |args: &[&str]| run(&[&["identity", "revoke", "--gateway", &base, "--token", "s3cret"], args].concat()).await;
        let stem = id.as_str().replace([':', '.'], "_");
        let cert = out.join(format!("{stem}.cert.pem"));
        let start = async || {
            let mut cfg = GossipConfig::default();
            cfg.bind_port = port;
            cfg.http_port = Some(http);
            cfg.gateway_auth_token = Some("s3cret".into());
            let mut tls = TlsConfig::default();
            tls.auto_cert_dir = dir.join("state");
            tls.ca_cert_pem = Some(ca.join("ca-cert.pem"));
            tls.cert_pem = Some(cert.clone());
            tls.key_pem = Some(out.join(format!("{stem}.key.pem")));
            cfg.tls = Some(tls);
            cfg.persistence = Some(mycelium::PersistenceConfig::new(dir.join("data")));
            let agent = GossipAgent::new(id.clone(), cfg);
            agent.start().await.expect("starts");
            agent
        };
        let issue = ["tls", "issue", "--ca-dir", &ca_dir, "--node", id.as_str(), "--out", &out_dir];
        // What `tls show` prints as the public key, read as a person would: the first word of that line.
        let public = |text: &str| text.lines().find_map(|l| l.trim().strip_prefix("public key")).and_then(|l| l.split_whitespace().next()).expect("a public key").to_string();
        assert!(run(&["tls", "ca", "--out", &ca_dir]).await.status.success());
        assert!(run(&issue).await.status.success());
        let cert_path = cert.display().to_string();
        let (before, as_json) = (stdout(&run(&["tls", "show", &cert_path]).await), run(&["tls", "show", &cert_path, "--format", "json"]).await);
        let old = public(&before);
        let old_id = serde_json::from_str::<Value>(&stdout(&as_json)).unwrap()["files"][0]["key_id"].as_str().unwrap().to_string();
        let agent = start().await;
        // The new key is issued over the files; until the node restarts it signs with the stolen one.
        let again = run(&[&issue[..], &["--force"]].concat()).await;
        let time = ["--stolen-since", "2026-10-14T17:46:40Z"];
        let not_restarted = revoke(&[&["--key", &old, "--yes"], &time[..]].concat()).await;
        agent.shutdown().await;
        let agent = start().await;
        let new = public(&stdout(&run(&["tls", "show", &cert_path]).await));
        let the_new_one = revoke(&[&["--key", &new, "--yes"], &time[..]].concat()).await;
        let a_strangers = revoke(&[&["--key", &"ab".repeat(32), "--yes"], &time[..]].concat()).await;
        let no_key = revoke(&time).await;
        let unasked = revoke(&[&["--key", &old], &time[..]].concat()).await;
        let list = async || stdout(&run(&["identity", "revocations", "--gateway", &base, "--token", "s3cret"]).await);
        let none_yet = list().await;
        // By its id, which `tls show` prints as well, in capitals.
        let said = revoke(&[&["--key", &old_id.to_ascii_uppercase(), "--yes", "--format", "json"], &time[..]].concat()).await;
        let after = list().await;
        let once_more: Value = serde_json::from_str(&stdout(&run(&[&issue[..], &["--force", "--format", "json"]].concat()).await)).unwrap();
        agent.shutdown().await;
        let _ = std::fs::remove_dir_all(&dir);
        for (what, o) in [("tls issue --force", &again), ("the key in use", &the_new_one), ("no --key", &no_key), ("unasked", &unasked)] {
            println!("== {what}\n{}{}", stdout(o), err(o));
        }

        assert_eq!(once_more["replaced_key"].as_str(), Some(&*new));
        assert_ne!(old, new);
        assert!(stdout(&again).contains(&format!("it replaces the key {old}")) && stdout(&again).contains(&format!("revoke --key {old}")), "{again:?}");
        for (what, refused, key) in [("NOT RESTARTED", &not_restarted, &old), ("THE NEW KEY", &the_new_one, &new)] {
            let text = err(refused);
            assert!(refused.status.code() == Some(1) && text.contains("nothing was sent") && text.contains(&format!("{key} is the key {id} signs with NOW")), "{what}: {text}");
        }
        for text in [err(&the_new_one), err(&a_strangers), err(&no_key)] {
            assert!(text.contains(&old) && text.contains("replaced, and retired at") && text.contains(&new) && text.contains("IN USE NOW"), "each key of the node, and which is which: {text}");
        }
        assert!(err(&a_strangers).contains(&format!("is no key of {id}")), "{}", err(&a_strangers));
        assert_eq!((a_strangers.status.code(), no_key.status.code(), unasked.status.code()), (Some(1), Some(2), Some(2)));
        assert!(err(&unasked).contains(&format!("an EARLIER key of {id}")) && err(&unasked).contains(&format!("signs with {new} now")), "{}", err(&unasked));
        assert!(!none_yet.contains("stolen"), "UNASKED: {none_yet}");
        let doc: Value = serde_json::from_str(&stdout(&said)).unwrap_or_else(|e| panic!("{e}: {}", err(&said)));
        assert_eq!((doc["node"].as_str(), doc["revoked_key"].as_str()), (Some(id.as_str()), Some(&*old)), "by its id: the same key");
        assert!(after.lines().any(|l| l.contains(&old) && l.contains("stolen since 2026-10-14T17:46:40Z")), "{after}");
    }
    /// **An authority, from its key to a member removed**: made and used offline, listed at a node, its file read by a person, carried
    /// in by any member, and its key replaced from the list of what it signed. A node takes no file whose text was changed.
    #[tokio::test(flavor = "multi_thread")]
    async fn an_authority_works_offline_and_its_files_are_carried_in() {
        let dir = std::env::temp_dir().join(format!("mycelium-cli-authority-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let at = |name: &str| dir.join(name).display().to_string();
        let run = async |args: &[&str]| {
            let all: Vec<String> = args.iter().map(|a| a.to_string()).collect();
            tokio::task::spawn_blocking(move || mycelium().args(&all).output().unwrap()).await.unwrap()
        };
        let err = |o: &Output| String::from_utf8_lossy(&o.stderr).into_owned();
        let json = |o: &Output| -> Value { serde_json::from_str(&stdout(o)).unwrap_or_else(|e| panic!("{e}: {}", err(o))) };
        let (ca, ops) = (at("ca"), at("ops"));
        assert!(run(&["tls", "ca", "--out", &ca]).await.status.success());
        let ca_pem = at("ca/ca-cert.pem");
        let made = json(&run(&["authority", "keygen", "--ca", &ca_pem, "--out", &ops, "--format", "json"]).await);
        let line = made["authority"].as_str().unwrap().to_string();
        let again = run(&["authority", "keygen", "--ca", &ca_pem, "--out", &ops]).await;

        let (port, http) = (alloc_port(), alloc_port());
        let mut cfg = GossipConfig::default();
        cfg.bind_port = port;
        cfg.http_port = Some(http);
        cfg.gateway_auth_token = Some("s3cret".into());
        let mut tls = TlsConfig::default();
        tls.auto_cert_dir = dir.join("ca");
        cfg.tls = Some(tls);
        cfg.membership_authorities = vec![line.clone()];
        cfg.capability_authorities = vec![line.clone()];
        let agent = GossipAgent::new(NodeId::new("127.0.0.1", port).unwrap(), cfg);
        agent.start().await.expect("starts");
        let base = format!("http://127.0.0.1:{http}");
        let gateway = ["--gateway", base.as_str(), "--token", "s3cret", "--format", "json"];

        let (key, removal, policy) = ("07".repeat(32), at("remove.txt"), at("policy.txt"));
        let remove = ["authority", "remove-member", "--authority", &ops, "--node", "10.0.0.9:7000", "--key", &key, "--reason", "its disk was sold", "--out", &removal];
        let plain = run(&remove).await;
        let over = run(&remove).await;
        let removed_json = at("remove-2.txt");
        let as_json = json(&run(&["authority", "remove-member", "--authority", &ops, "--node", "10.0.0.8:7000", "--key", &key, "--reason", "its disk was sold", "--out", &removed_json, "--format", "json"]).await);
        let neither = run(&["authority", "capability-policy", "--authority", &ops, "--capability", "grid/forecast", "--reason", "agreed", "--out", &policy]).await;
        let set = json(&run(&["authority", "capability-policy", "--authority", &ops, "--capability", "grid/forecast", "--role", "forecaster", "--reason", "agreed", "--out", &policy, "--format", "json"]).await);
        let nobody_yet = agent.removed_members();
        let shown = run(&["authority", "show", &removal]).await;
        let text = std::fs::read_to_string(&removal).unwrap();
        let forged = at("forged.txt");
        std::fs::write(&forged, text.replacen("10.0.0.9", "10.0.0.7", 1)).unwrap();
        let refused = [run(&["authority", "show", &forged]).await, run(&[&["authority", "carry", &forged], &gateway[..]].concat()).await];
        let carried = json(&run(&[&["authority", "carry", &removal], &gateway[..]].concat()).await);
        let policy_in = run(&[&["authority", "carry", &policy], &gateway[..]].concat()).await;
        let removed = agent.removed_members();
        let in_force = json(&run(&[&["identity", "revocations"], &gateway[..]].concat()).await);
        // Another authority, which no node lists yet.
        let (next, out) = (at("next"), at("again"));
        run(&["authority", "keygen", "--ca", &ca_pem, "--out", &next]).await;
        let signed_again = json(&run(&["authority", "sign-again", "--authority", &next, "--from", &ops, "--out", &out, "--format", "json"]).await);
        let first = signed_again["records"][0]["file"].as_str().unwrap().to_string();
        let unlisted = run(&[&["authority", "carry", &first], &gateway[..]].concat()).await;
        agent.shutdown().await;
        let _ = std::fs::remove_dir_all(&dir);

        let vars: Vars<'_> = &[("OUT", dir.to_str().unwrap()), ("BY", &line), ("FLEET", made["fleet_id"].as_str().unwrap()), ("KEY", &key), ("NEXT", signed_again["authority"].as_str().unwrap())];
        assert!(again.status.code() == Some(2) && err(&again).contains("exists"), "OVERWRITTEN: an authority's key: {}", err(&again));
        assert_golden("authority-keygen.json", &made, vars);
        assert_golden("authority-remove-member.json", &as_json, vars);
        assert_golden("authority-capability-policy.json", &set, vars);
        assert_golden("authority-carry.json", &carried, vars);
        assert_golden("authority-sign-again.json", &signed_again, vars);
        assert!(plain.status.success() && err(&plain).contains("cannot be undone") && stdout(&plain).contains("NOT IN FORCE YET") && stdout(&plain).contains("10.0.0.9:7000 is removed"), "{plain:?}");
        assert!(over.status.code() == Some(2) && err(&over).contains("exists"), "never written over: {}", err(&over));
        assert!(neither.status.code() == Some(2) && err(&neither).contains("--open"), "{}", err(&neither));
        assert!(nobody_yet.is_empty(), "NOT CARRIED: and already in force");
        assert!(shown.status.success() && stdout(&shown).contains("This cannot be undone"), "{}", stdout(&shown));
        for r in &refused {
            assert!(r.status.code() == Some(2) && err(r).contains("not what the signed record below it says"), "{}", err(r));
        }
        assert!(policy_in.status.success(), "{}", err(&policy_in));
        assert_eq!(removed, ["10.0.0.9:7000".parse::<NodeId>().unwrap()]);
        let by: Vec<_> = in_force["standing"].as_array().unwrap().iter().map(|r| (r["says"].as_str().unwrap(), r["authority"].as_str().unwrap())).collect();
        assert_eq!(by, [("capability_policy", line.as_str()), ("member_removed", line.as_str())], "each with the key it rests on");
        assert!(unlisted.status.code() == Some(2) && err(&unlisted).contains("422") && err(&unlisted).contains("does not list"), "{}", err(&unlisted));
    }
    /// The CA's own revocation, from its directory into the fleet: `tls revoke` writes a file and changes nothing at the node,
    /// `identity carry` puts it in force, and `identity revocations` lists it as the CA's.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_key_is_ended_from_the_cas_directory_and_carried_in() {
        let dir = std::env::temp_dir().join(format!("mycelium-cli-ca-revoke-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (ca, out) = (dir.join("ca"), dir.join("revoked.pem"));
        let (port, http) = (alloc_port(), alloc_port());
        let mut cfg = GossipConfig::default();
        cfg.bind_port = port;
        cfg.http_port = Some(http);
        cfg.gateway_auth_token = Some("s3cret".into());
        let mut tls = TlsConfig::default();
        tls.auto_cert_dir = ca.clone();
        cfg.tls = Some(tls);
        let agent = GossipAgent::new(NodeId::new("127.0.0.1", port).unwrap(), cfg);
        agent.start().await.expect("starts");
        let node = "127.0.0.1:9100";
        let run = async |args: &[&str]| {
            let all: Vec<String> = args.iter().map(|a| a.to_string()).collect();
            tokio::task::spawn_blocking(move || mycelium().args(&all).stdin(std::process::Stdio::null()).output().unwrap()).await.unwrap()
        };
        let (ca_dir, issued) = (ca.display().to_string(), dir.join("issued").display().to_string());
        let made = run(&["tls", "issue", "--ca-dir", &ca_dir, "--node", node, "--out", &issued]).await;
        assert!(made.status.success(), "{made:?}");
        let cert = dir.join("issued/127_0_0_1_9100.cert.pem").display().to_string();
        let shown: Value = serde_json::from_str(&stdout(&run(&["tls", "show", &cert, "--format", "json"]).await)).unwrap();
        let key = shown["files"][0]["key_id"].as_str().unwrap().to_string();
        let (file, base) = (out.display().to_string(), format!("http://127.0.0.1:{http}"));
        let revoke = ["tls", "revoke", "--ca-dir", &ca_dir, "--node", node, "--key", &key, "--out", &file];
        let no_time = run(&revoke).await;
        // Everything in the CA's directory, as bytes.
        let cas_files = || {
            let mut files: Vec<_> = std::fs::read_dir(&ca).unwrap().map(|e| e.unwrap().path()).filter(|p| p.is_file()).map(|p| (p.clone(), std::fs::read(p).unwrap())).collect();
            files.sort();
            files
        };
        let gateway = ["--gateway", base.as_str(), "--token", "s3cret", "--format", "json"];
        let listed = async || -> Value { serde_json::from_str(&stdout(&run(&[&["identity", "revocations", "--node", node], &gateway[..]].concat()).await)).unwrap() };
        let time = ["--stolen-since", "2026-10-14T17:46:40Z", "--reason", "lost laptop", "--format", "json"];
        // The newest key on the CA's list for the node: asked, and nothing noted after a no, by its id or by its certificate.
        let untouched = cas_files();
        let by_cert = ["tls", "revoke", "--ca-dir", &ca_dir, "--node", node, "--cert", &cert, "--out", &file];
        let asked = [run(&[&revoke[..], &time[..]].concat()).await, run(&[&by_cert[..], &time[..]].concat()).await];
        let after_no = (cas_files() == untouched, out.exists());
        let said = run(&[&revoke[..], &time[..], &["--yes"]].concat()).await;
        let over = run(&[&revoke[..], &time[..], &["--yes"]].concat()).await;
        // Another node, which has a newer key: its earlier one is ended by one command, and nobody is asked.
        let other = ["tls", "issue", "--ca-dir", &ca_dir, "--node", "127.0.0.1:9101", "--out", &issued, "--format", "json"];
        assert!(run(&other).await.status.success());
        let replaced: Value = serde_json::from_str(&stdout(&run(&[&other[..], &["--force"]].concat()).await)).unwrap();
        let older_file = dir.join("older.pem").display().to_string();
        let older = ["tls", "revoke", "--ca-dir", &ca_dir, "--node", "127.0.0.1:9101", "--key", replaced["replaced_key"].as_str().unwrap(), "--out", &older_file];
        let older = run(&[&older[..], &time[..]].concat()).await;
        let before = listed().await;
        let carried = run(&[&["identity", "carry", &file], &gateway[..]].concat()).await;
        let after = listed().await;
        std::fs::write(&out, "-----BEGIN CERTIFICATE-----\n-----END CERTIFICATE-----\n").unwrap();
        let not_one = run(&[&["identity", "carry", &file], &gateway[..]].concat()).await;
        let dir_shown = stdout(&run(&["tls", "show", &cert]).await);
        std::fs::copy(ca.join("issued.jsonl"), dir.join("issued/issued.jsonl")).unwrap();
        let marked = stdout(&run(&["tls", "show", &cert]).await);
        agent.shutdown().await;
        let _ = std::fs::remove_dir_all(&dir);
        let err = |o: &Output| String::from_utf8_lossy(&o.stderr).into_owned();
        assert!(no_time.status.code() == Some(2) && err(&no_time).contains("neither has a default") && err(&no_time).contains("too late"), "{}", err(&no_time));
        let json = |o: &Output| -> Value { serde_json::from_str(&stdout(o)).unwrap_or_else(|e| panic!("{e}: {}", err(o))) };
        for o in &asked {
            let text = err(o);
            assert!(o.status.code() == Some(2) && stdout(o).is_empty() && text.contains(&format!("THE NEWEST KEY on the CA's list for {node}")) && text.contains("nothing was changed") && text.contains("--yes"), "{text}");
        }
        assert_eq!(after_no, (true, false), "AFTER A NO: (the CA's files as they were, a revocation written)");
        assert!(older.status.success() && !err(&older).contains("NEWEST") && err(&older).contains("has not been restarted with it yet"), "AN OLDER KEY: {}", err(&older));
        // The key was made a moment ago, so the time given is raised to that, and the command says so.
        assert!(err(&said).contains("cannot have been stolen or replaced before"), "{}", err(&said));
        let (said, mut carried) = (json(&said), json(&carried));
        assert_eq!(carried["revocation"]["cut_off_ms"], said["cut_off_ms"]);
        assert_eq!(carried["revocation"]["cut_off"].as_u64().map(|c| c >> 16), said["cut_off_ms"].as_u64());
        let half = said["revoked_key"].as_str().unwrap().to_string();
        assert_eq!(before["revocations"], serde_json::json!([]), "NOT CARRIED: and already in force");
        assert_eq!(after["revocations"][0], carried["revocation"], "the list has what was carried");
        carried["revocation"]["cut_off"] = Value::String("the same, as a stamp".into());
        let vars: Vars<'_> = &[("OUT", &file), ("KEY", &half)];
        assert_golden("tls-revoke.json", &said, vars);
        assert_golden("identity-carry.json", &carried, vars);
        assert!(over.status.code() == Some(2) && err(&over).contains("exists"), "never written over: {}", err(&over));
        assert!(not_one.status.code() == Some(1) && err(&not_one).contains("422"), "{}", err(&not_one));
        assert!(!dir_shown.contains("REVOKED") && marked.contains("REVOKED"), "{marked}");
    }
    /// `tls renew` over a directory: the certificates that end are made again under their names in another directory, one of a key
    /// the fleet revoked is refused, one that ends as late as a new one would is left, and keys are passed over. It asks what the
    /// fleet revoked, takes that from the fleet's own gateway, and writes over nothing.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_directory_of_certificates_is_renewed_but_for_ended_keys() {
        let dir = std::env::temp_dir().join(format!("mycelium-cli-renew-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (ca, from, out) = (dir.join("ca"), dir.join("issued"), dir.join("renewed"));
        let (port, http) = (alloc_port(), alloc_port());
        let mut cfg = GossipConfig::default();
        cfg.bind_port = port;
        cfg.http_port = Some(http);
        cfg.gateway_auth_token = Some("s3cret".into());
        let mut tls = TlsConfig::default();
        tls.auto_cert_dir = ca.clone();
        cfg.tls = Some(tls);
        let agent = GossipAgent::new(NodeId::new("127.0.0.1", port).unwrap(), cfg);
        agent.start().await.expect("starts");
        let ends = 1_000 * (mycelium_core::sim_seam::wall_now_ms() / 1_000 + 3_600);
        let node = |p: u16| NodeId::new("127.0.0.1", p).unwrap();
        mycelium_core::tls::with_not_after_for_test(ends, || {
            for p in [9100, 9101] { mycelium::issue_node_cert(&ca, &node(p), &from).unwrap(); }
            mycelium::issue_client_cert(&ca, "fleet", "svc", &from).unwrap();
        });
        mycelium_core::tls::with_not_after_for_test(4_070_908_800_000, || mycelium::issue_node_cert(&ca, &node(9102), &from)).unwrap();
        let stolen = std::fs::read_to_string(from.join("127_0_0_1_9101.cert.pem")).unwrap();
        // Ended at the gateway alone: the CA's own list would refuse it by itself.
        let list = std::fs::read(ca.join("issued.jsonl")).unwrap();
        let word = mycelium::revoke_node_key(&ca, &node(9101), mycelium::RevokedKey::Certificate(&stolen), mycelium::RevocationKind::Stolen, 1, None).unwrap();
        std::fs::write(ca.join("issued.jsonl"), list).unwrap();
        agent.carry_ca_revocation(&word.to_pem()).unwrap();
        let run = async |args: &[&str]| {
            let all: Vec<String> = args.iter().map(|a| a.to_string()).collect();
            tokio::task::spawn_blocking(move || mycelium().args(&all).output().unwrap()).await.unwrap()
        };
        let text = |p: &std::path::Path| p.display().to_string();
        let (ca_dir, from_dir, out_dir, ended) = (text(&ca), text(&from), text(&out), text(&dir.join("ended.json")));
        let base = format!("http://127.0.0.1:{http}");
        let gateway = ["identity", "revocations", "--format", "json", "--gateway", &base, "--token", "s3cret"];
        let bare = stdout(&run(&gateway).await);
        let full = stdout(&run(&[&gateway[..], &["--records"]].concat()).await);
        let renew = ["tls", "renew", "--ca-dir", &ca_dir, &from_dir, "--out", &out_dir];
        let unasked = run(&renew).await;
        std::fs::write(&ended, &bare).unwrap();
        let no_records = run(&[&renew[..], &["--revocations", &ended]].concat()).await;
        std::fs::write(&ended, full.replace("\"fleet_id\": \"", "\"fleet_id\": \"0")).unwrap();
        let other_fleet = run(&[&renew[..], &["--revocations", &ended]].concat()).await;
        let of_one = stdout(&run(&[&gateway[..], &["--records", "--node", "127.0.0.1:9100"]].concat()).await);
        std::fs::write(&ended, of_one).unwrap();
        let of_one = run(&[&renew[..], &["--revocations", &ended]].concat()).await;
        let nothing_yet = !out.exists();
        std::fs::write(&ended, &full).unwrap();
        let with = [&renew[..], &["--revocations", &ended, "--format", "json"]].concat();
        let made = run(&with).await;
        let over = run(&with).await;
        // One that ends as late as a new one would: nothing is made, written or listed.
        let lines = || std::fs::read_to_string(ca.join("issued.jsonl")).unwrap().lines().count();
        let (far, elsewhere, before) = (text(&from.join("127_0_0_1_9102.cert.pem")), text(&dir.join("elsewhere")), lines());
        let kept = run(&["tls", "renew", "--ca-dir", &ca_dir, &far, "--out", &elsewhere, "--revocations", &ended]).await;
        let (after, no_file) = (lines(), !dir.join("elsewhere").exists());
        agent.shutdown().await;
        let names: Vec<String> = { let mut n: Vec<_> = std::fs::read_dir(&out).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect(); n.sort(); n };
        let same = std::fs::read_to_string(from.join("127_0_0_1_9101.cert.pem")).unwrap() == stolen;
        let _ = std::fs::remove_dir_all(&dir);
        let err = |o: &Output| String::from_utf8_lossy(&o.stderr).into_owned();
        assert!(unasked.status.code() == Some(2) && err(&unasked).contains("--without-revocations"), "{}", err(&unasked));
        assert!(no_records.status.code() == Some(2) && err(&no_records).contains("--records"), "{}", err(&no_records));
        assert!(other_fleet.status.code() == Some(2) && err(&other_fleet).contains("of fleet"), "{}", err(&other_fleet));
        assert!(of_one.status.code() == Some(2) && err(&of_one).contains("without --node"), "TAKEN FOR THE FLEET'S: {}", err(&of_one));
        assert!(nothing_yet, "a refused run wrote something");
        assert!(err(&made).contains("minutes ago"), "the list's age: {}", err(&made));
        assert!(kept.status.success() && stdout(&kept).contains("nothing written") && !stdout(&kept).contains("put each file"), "{}", stdout(&kept));
        assert!(no_file && before == after, "LISTED: a certificate that was not made, {before} {after}");
        assert_eq!(made.status.code(), Some(1), "one was refused: {}", err(&made));
        let mut doc: Value = serde_json::from_str(&stdout(&made)).unwrap();
        for c in doc["certificates"].as_array_mut().unwrap() {
            for field in ["first_issued_ms"] {
                if c[field].is_u64() { c[field] = Value::String("before".into()); }
            }
            if c["ended_ms"] == ends { c["ended_ms"] = Value::String("in an hour".into()); }
        }
        let vars: Vars<'_> = &[("FROM", &from_dir), ("OUT", &out_dir)];
        assert_golden("tls-renew.json", &doc, vars);
        assert_eq!(names, ["127_0_0_1_9100.cert.pem", "client-fleet-svc.cert.pem"]);
        assert!(same, "the old file was changed");
        assert!(over.status.code() == Some(1) && err(&over).contains("exists: give --out another directory"), "WRITTEN OVER: {}", err(&over));
    }
}
