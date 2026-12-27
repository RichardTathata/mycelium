//! `mycelium-artifact keygen | publish | list | verify | accept` — the artifact tool
//! (`docs/plans/design-time-tooling.md` §10, D10 / A1; §11 S2 for a store URL; the functions
//! are in `mycelium_wasm_host`).
//!
//! ```text
//! mycelium-artifact keygen  --out <key-file> [--fleet-ca <ca-cert.pem>]
//! mycelium-artifact publish <description.toml> --library <dir|url> (--key <key-file> | --key-env <VAR>) [--expires-in-days <n>]
//! mycelium-artifact list    <library-dir|url>
//! mycelium-artifact verify  <library-dir|url> [--trusted pair:<hex>]... [--reviewer pair:<hex>]... [--fleet-ca <ca-cert.pem>] [--descriptions <dir>]
//! mycelium-artifact verify  <library-dir|url> --unit <unit.toml> [--fleet-ca <ca-cert.pem>] [--descriptions <dir>]
//! mycelium-artifact accept  <library-dir|url> <ns/name | artifact-hex> (--key <key-file> | --key-env <VAR>)
//!                           [--for <ca-cert.pem>]... | [--any-fleet]
//! ```
//!
//! `keygen` makes a publisher's or a reviewer's key pair, writes it for its owner alone, and prints the line a unit file names
//! it by. `--fleet-ca` records the fleet it is for, which `accept` then accepts for by default.
//!
//! `publish` signs a line good for a year, or for `--expires-in-days`. Publishing the same content again leaves the line and its
//! acceptance alone, until thirty days before the line expires; then it signs it anew.
//!
//! `accept` is D20's review step: a description with `proposed = true` publishes an entry that a
//! provisioner loads only into a shadow lane; a reviewer's `accept` co-signs it, and it then loads
//! for real on hosts that list the reviewer, in the fleets the acceptance names: the one the key was made for, those of
//! `--for`, or every fleet with `--any-fleet`. With none of the three it is refused. A forged acceptance fails `verify` by name.
//!
//! A library is a directory, or — built with the `object_store` feature — a store URL:
//! `s3://bucket/prefix`, `gs://bucket/prefix` or `file:///dir` (an `https://` URL only where
//! `object_store` reads it as S3: a host ending `amazonaws.com` or `r2.cloudflarestorage.com`),
//! with the builders' credentials taken from the environment. Azure and plain HTTPS stores are not
//! built (ER22): such a URL is refused when the store is opened. The signed manifest stays the
//! library's truth (in the store, at `<prefix>/manifest`); the description is what a reviewer
//! reads, and this tool derives the one from the other. `verify` exits 1 with every problem named.
//!
//! `verify --unit` (#1081) checks the lines against one node's unit file instead of keys typed beside it: its `[hosts]`
//! trusted publishers and reviewers, and its publisher bindings (`[hosts].publisher_namespaces`, SR5). A line that node
//! refuses — `namespace_not_bound`, `reserved_namespace`, `shadow_name`, `shadow_namespace` — and each accepted proposal
//! the unit does not promote is a problem, by the rule the node reads. `--unit` beside `--trusted` or `--reviewer`, or a
//! second `--unit`, is a usage error: a node reads only its unit, and one run checks one node. Without `--unit`,
//! a note on stderr says only provenance was checked.

use std::path::PathBuf;

use mycelium_wasm_host::{
    accept_entry, audience, fleet_of_ca_file, key_name, list_manifest, publish_artifact, publisher_from_str, verify_library,
    verify_library_against_unit, SigningFile, UnitTrust, VerifyReport,
};

fn usage() -> ! {
    eprintln!(
        "Usage:\n\
         \x20 mycelium-artifact keygen  --out <key-file> [--fleet-ca <ca-cert.pem>]\n\
         \x20 mycelium-artifact publish <description.toml> --library <dir|url> (--key <key-file> | --key-env <VAR>) [--expires-in-days <n>]\n\
         \x20 mycelium-artifact list    <library-dir|url>\n\
         \x20 mycelium-artifact verify  <library-dir|url> [--trusted pair:<hex>]... [--reviewer pair:<hex>]... [--fleet-ca <ca-cert.pem>] [--descriptions <dir>]\n\
         \x20 mycelium-artifact verify  <library-dir|url> --unit <unit.toml> [--fleet-ca <ca-cert.pem>] [--descriptions <dir>]\n\
         \x20 mycelium-artifact accept  <library-dir|url> <ns/name | artifact-hex> (--key <key-file> | --key-env <VAR>)\n\
         \x20                           [--for <ca-cert.pem>]... | [--any-fleet]\n\
         \x20 mycelium-artifact --version\n\
         \n\
         A library is a directory or, with the object_store feature, a store URL (s3://, gs://, file://)\n\
         whose credentials come from the environment; Azure and plain HTTPS stores are not built. A signing key is the file `keygen` writes, or its text in a variable.\n\
         Exit 0 on success, 1 when verify finds a problem, 2 on a usage or file error."
    );
    std::process::exit(2)
}

/// The value of an option that takes one (engineering review ER47): the next argument, unless there is none or it is
/// itself an option (`--…`, or `-` and one ASCII letter — #862's review, M2; a negative number and a lone `-` are
/// values) — a usage error naming the option, exit 2, never a run without the value.
fn option_value<'a>(it: &mut std::slice::Iter<'a, String>, flag: &str) -> &'a String {
    match it.next() {
        Some(v) if !(v.starts_with("--") || matches!(v.as_bytes(), [b'-', c] if c.is_ascii_alphabetic())) => v,
        Some(v) => {
            eprintln!("mycelium-artifact: {flag} needs a value, not the option `{v}`");
            std::process::exit(2)
        }
        None => {
            eprintln!("mycelium-artifact: {flag} needs a value");
            std::process::exit(2)
        }
    }
}

fn is_url(s: &str) -> bool {
    s.contains("://")
}

fn fail(e: impl std::fmt::Display) -> i32 {
    eprintln!("mycelium-artifact: {e}");
    2
}

/// Run an async store operation on a runtime built for the call.
#[cfg(feature = "object_store")]
fn block_on<T>(f: impl std::future::Future<Output = T>) -> T {
    tokio::runtime::Builder::new_current_thread().enable_all().build().expect("runtime").block_on(f)
}

#[cfg(feature = "object_store")]
fn open_store(url: &str) -> Result<mycelium_wasm_host::ObjectStoreFetcher, String> {
    let egress = std::env::var("MYCELIUM_EGRESS_ALLOW_HOSTS")
        .ok()
        .map(|v| {
            let mut egress = mycelium::EgressPolicy::default();
            egress.allow_hosts = v.split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect();
            egress
        })
        .unwrap_or_default();
    mycelium_wasm_host::ObjectStoreFetcher::from_url(url, egress)
}

#[cfg(not(feature = "object_store"))]
fn not_built(url: &str) -> i32 {
    fail(format!("{url}: a store URL needs a build with the object_store feature"))
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some(cmd) = args.first() else { usage() };
    let code = match cmd.as_str() {
        // One line, the crate's version: what the release workflow's smoke runs (adopter-surface X0).
        "-V" | "--version" => { println!("mycelium-artifact {}", env!("CARGO_PKG_VERSION")); 0 }
        "keygen" => keygen(&args[1..]),
        "publish" => publish(&args[1..]),
        "list" => list(&args[1..]),
        "verify" => verify(&args[1..]),
        "accept" => accept(&args[1..]),
        _ => usage(),
    };
    std::process::exit(code);
}

fn keygen(args: &[String]) -> i32 {
    let (mut out, mut fleet) = (None, None);
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--out" => out = Some(PathBuf::from(option_value(&mut it, a))),
            "--fleet-ca" => fleet = Some(ca_arg(option_value(&mut it, a))),
            _ => usage(),
        }
    }
    let Some(out) = out else { usage() };
    match mycelium_wasm_host::keygen(&out, fleet) {
        Ok(id) => {
            println!("wrote {}: private, and the only copy", out.display());
            println!("a publisher: trusted_publishers = [\"{0}\"], and its names in publisher_namespaces = {{ \"{0}\" = [\"<ns/name>\"] }}", key_name(&id));
            println!("a reviewer:  trusted_reviewers = [\"{}\"]", key_name(&id));
            match fleet {
                Some(f) => println!("accepts for fleet {f} unless told otherwise"),
                None => println!("names no fleet: `accept` with this key needs --for <ca-cert.pem> or --any-fleet"),
            }
            0
        }
        Err(e) => fail(e),
    }
}

/// The fleet of the CA certificate file an option names, or exit 2.
fn ca_arg(path: &str) -> mycelium::sig::FleetId {
    fleet_of_ca_file(std::path::Path::new(path)).unwrap_or_else(|e| std::process::exit(fail(e)))
}

fn report_publish(out: mycelium_wasm_host::PublishOutcome) -> i32 {
    let until = mycelium_wasm_host::utc(out.expires_at_ms);
    if out.unchanged {
        println!(
            "unchanged {}/{} as {}: the library holds this content already, signed by {}, good until {until}; its line and any acceptance stand",
            out.provides.namespace, out.provides.name, out.artifact.to_hex(), out.signer
        );
        return 0;
    }
    if out.acceptance_dropped {
        eprintln!("note: the line this replaces was accepted by a reviewer; the new line is not, and needs `mycelium-artifact accept`");
    }
    println!(
        "published {}/{} as {} ({} B, {}) signed by {}, good until {until}{}",
        out.provides.namespace,
        out.provides.name,
        out.artifact.to_hex(),
        out.size_bytes,
        mycelium_wasm_host::kind_name(out.kind),
        out.signer,
        if out.proposed { " — proposed: loads only into a shadow lane until a reviewer accepts it" } else { "" }
    );
    0
}

/// `--key <key-file>` / `--key-env <VAR>` → the key file's text, shared by publish and accept.
fn key_arg(flag: &str, it: &mut std::slice::Iter<'_, String>) -> Option<String> {
    match flag {
        "--key" => {
            let path = option_value(it, flag);
            Some(std::fs::read_to_string(path).unwrap_or_else(|e| {
                eprintln!("mycelium-artifact: {path}: {e}");
                std::process::exit(2)
            }))
        }
        "--key-env" => {
            let var = option_value(it, flag);
            Some(std::env::var(var).unwrap_or_else(|_| {
                eprintln!("mycelium-artifact: ${var} is not set");
                std::process::exit(2)
            }))
        }
        _ => None,
    }
}

fn accept(args: &[String]) -> i32 {
    let mut positional: Vec<String> = Vec::new();
    let (mut fleets, mut any_fleet) = (Vec::new(), false);
    let mut key_text: Option<String> = None;
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--key" | "--key-env" => key_text = key_arg(a, &mut it),
            "--for" => fleets.push(ca_arg(option_value(&mut it, a))),
            "--any-fleet" => any_fleet = true,
            other if other.starts_with('-') => usage(),
            other => positional.push(other.to_string()),
        }
    }
    let ([library, selector], Some(key_text)) = (positional.as_slice(), key_text) else { usage() };
    let key = match SigningFile::parse(&key_text) {
        Ok(k) => k,
        Err(e) => return fail(format!("key: {e}")),
    };
    let audience = match audience(fleets, any_fleet, key.fleet) {
        Ok(a) => a,
        Err(e) => return fail(e),
    };
    let key = key.pair;
    let report = |out: mycelium_wasm_host::AcceptOutcome| {
        println!(
            "accepted {}/{} ({}) published by {} — reviewer {}, for {}",
            out.provides.namespace, out.provides.name, out.artifact.to_hex(), out.signer, out.reviewer, out.audience
        );
        if any_fleet {
            eprintln!("mycelium-artifact: this acceptance is good in every fleet that lists this reviewer, and cannot be taken back: it stands until the line expires. A later one, for fewer fleets, does not end it");
        }
        0
    };
    if is_url(library) {
        #[cfg(feature = "object_store")]
        {
            return match open_store(library).and_then(|store| block_on(mycelium_wasm_host::accept_in_store(&store, selector, &key, audience))) {
                Ok(out) => report(out),
                Err(e) => fail(e),
            };
        }
        #[cfg(not(feature = "object_store"))]
        return not_built(library);
    }
    match accept_entry(std::path::Path::new(library), selector, &key, audience) {
        Ok(out) => report(out),
        Err(e) => fail(e),
    }
}

fn publish(args: &[String]) -> i32 {
    let mut description: Option<PathBuf> = None;
    let mut library: Option<String> = None;
    let mut days: Option<u32> = None;
    let mut key_text: Option<String> = None;
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--library" => library = Some(option_value(&mut it, a).clone()),
            "--key" | "--key-env" => key_text = key_arg(a, &mut it),
            "--expires-in-days" => {
                let value = option_value(&mut it, a);
                match value.parse() {
                    Ok(n) if n > 0 => days = Some(n),
                    _ => return fail(format!("--expires-in-days takes a number of days, at least 1, not {value:?}")),
                }
            }
            other if other.starts_with('-') => usage(),
            other => description = Some(PathBuf::from(other)),
        }
    }
    let (Some(description), Some(library), Some(key_text)) = (description, library, key_text) else { usage() };
    let key = match SigningFile::parse(&key_text) {
        Ok(k) => k.pair,
        Err(e) => return fail(format!("key: {e}")),
    };
    if is_url(&library) {
        #[cfg(feature = "object_store")]
        {
            return match open_store(&library) {
                Ok(store) => match block_on(mycelium_wasm_host::publish_to_store(&description, &store, &key, days)) {
                    Ok(out) => report_publish(out),
                    Err(e) => fail(e),
                },
                Err(e) => fail(e),
            };
        }
        #[cfg(not(feature = "object_store"))]
        return not_built(&library);
    }
    match publish_artifact(&description, std::path::Path::new(&library), &key, days) {
        Ok(out) => report_publish(out),
        Err(e) => fail(e),
    }
}

fn list(args: &[String]) -> i32 {
    let Some(library) = args.first() else { usage() };
    let listed = if is_url(library) {
        #[cfg(feature = "object_store")]
        {
            open_store(library).and_then(|store| block_on(mycelium_wasm_host::list_store(&store)))
        }
        #[cfg(not(feature = "object_store"))]
        return not_built(library);
    } else {
        list_manifest(std::path::Path::new(library))
    };
    match listed {
        Ok(text) => {
            print!("{text}");
            0
        }
        Err(e) => fail(e),
    }
}

fn report_verify(r: VerifyReport) -> i32 {
    r.notes.iter().for_each(|n| eprintln!("note: {n}"));
    if r.problems.is_empty() {
        println!("verified {} manifest line(s): ok", r.checked);
        0
    } else {
        for p in &r.problems {
            eprintln!("problem: {p}");
        }
        eprintln!("verified {} manifest line(s): {} problem(s)", r.checked, r.problems.len());
        1
    }
}

fn verify(args: &[String]) -> i32 {
    let mut library: Option<String> = None;
    let mut trusted = Vec::new();
    let mut reviewers = Vec::new();
    let mut descriptions: Option<PathBuf> = None;
    let mut unit: Option<PathBuf> = None;
    let mut fleet = None;
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--unit" => {
                let path = PathBuf::from(option_value(&mut it, a));
                if unit.replace(path).is_some() {
                    eprintln!("mycelium-artifact: --unit is given once: one run checks one node's unit");
                    std::process::exit(2)
                }
            }
            "--fleet-ca" => fleet = Some(ca_arg(option_value(&mut it, a))),
            "--trusted" => match publisher_from_str(option_value(&mut it, a)) {
                Ok(k) => trusted.push(k),
                Err(e) => return fail(e),
            },
            "--reviewer" => match publisher_from_str(option_value(&mut it, a)) {
                Ok(k) => reviewers.push(k),
                Err(e) => return fail(e),
            },
            "--descriptions" => descriptions = Some(PathBuf::from(option_value(&mut it, a))),
            other if other.starts_with('-') => usage(),
            other => library = Some(other.to_string()),
        }
    }
    let Some(library) = library else { usage() };
    // #1081: a node reads only its unit, so keys typed beside it would describe no node — refused, not merged.
    if unit.is_some() && !(trusted.is_empty() && reviewers.is_empty()) {
        eprintln!("mycelium-artifact: --unit takes the trusted publishers and reviewers from the unit's [hosts]; drop --trusted and --reviewer");
        std::process::exit(2)
    }
    // The tool reads the unit file here, at its own edge; the library takes the text (`UnitTrust::from_unit_str`).
    let read_unit = |path: &std::path::Path| {
        let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
        UnitTrust::from_unit_str(&text).map_err(|e| format!("{}: {e}", path.display()))
    };
    let unit = match unit.as_deref().map(read_unit).transpose() {
        Ok(u) => u,
        Err(e) => return fail(e),
    };
    match &unit {
        Some(u) => u.notes().iter().for_each(|n| eprintln!("note: {n}")),
        None => eprintln!("note: provenance only — pass --unit <unit.toml> to check what a node with that unit installs (its publisher bindings)"),
    }
    if fleet.is_none() {
        eprintln!("note: whom an acceptance is for is not checked — pass --fleet-ca <ca-cert.pem> to check it against that fleet");
    }
    if is_url(&library) {
        #[cfg(feature = "object_store")]
        {
            if descriptions.is_some() {
                eprintln!("mycelium-artifact: --descriptions is checked against a library directory; against a store, verify checks provenance and the streamed hash");
            }
            let verified = open_store(&library).and_then(|store| match &unit {
                Some(u) => block_on(mycelium_wasm_host::verify_store_against_unit(&store, u, fleet.as_ref())),
                None => block_on(mycelium_wasm_host::verify_store(&store, &trusted, &reviewers, fleet.as_ref())),
            });
            return match verified {
                Ok(r) => report_verify(r),
                Err(e) => fail(e),
            };
        }
        #[cfg(not(feature = "object_store"))]
        return not_built(&library);
    }
    let library = std::path::Path::new(&library);
    let verified = match &unit {
        Some(u) => verify_library_against_unit(library, u, fleet.as_ref(), descriptions.as_deref()),
        None => verify_library(library, &trusted, &reviewers, fleet.as_ref(), descriptions.as_deref()),
    };
    match verified {
        Ok(r) => report_verify(r),
        Err(e) => fail(e),
    }
}
