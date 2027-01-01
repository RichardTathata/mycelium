use mycelium::{GossipAgent, NodeId};
use mycelium::config::GossipConfig;
use mycelium::error::GossipError;
use std::path::PathBuf;
use std::{error::Error, sync::Arc};

/// The node binary's log filter: `RUST_LOG`'s directives when it holds any valid one, otherwise `default` —
/// INFO for the node, WARN for `mycelium test`. A valid `RUST_LOG` **replaces** the default rather than adding to
/// it, as `EnvFilter` reads one: a target it does not name is off, so `RUST_LOG=mycelium_core=debug` hides the
/// node's own INFO lines and a typo that parses as a target (`RUST_LOG=inf`) silences everything; name the default
/// too (`info,mycelium_core=debug`). The binary once set a fixed maximum level, so `RUST_LOG` did nothing (the
/// review of #730).
fn log_filter(default: tracing::Level, rust_log: Option<&str>) -> tracing_subscriber::EnvFilter {
    tracing_subscriber::EnvFilter::builder()
        .with_default_directive(tracing_subscriber::filter::LevelFilter::from_level(default).into())
        .parse_lossy(rust_log.unwrap_or(""))
}

/// Whether `args` holds `--format json`.
fn asks_for_json(args: &[String]) -> bool {
    args.windows(2).any(|w| w[0] == "--format" && w[1] == "json")
}

/// `--format text|json` for `explain`, `declare` and `tls` (identity-and-lifecycle N3): `Ok(true)` for json; the flag's
/// value is required and must be one of the two.
fn parse_format(value: Option<String>) -> Result<bool, String> {
    match value.as_deref() {
        Some("json") => Ok(true),
        Some("text") => Ok(false),
        Some(other) => Err(format!("--format must be text or json, not `{other}`")),
        None => Err("--format needs a value: text or json".into()),
    }
}

/// The value of an option that takes one (engineering review ER47): the next argument, unless there is none or it is
/// itself an option, which is a usage error naming the option — never a run without the value. An argument is an
/// option when it begins with `--`, or is `-` and one ASCII letter (`-c`, `-h`; #862's review, M2); a negative number
/// and a lone `-` are values. Every option parser in this binary takes its values through here or [`secret_value`].
fn option_value(it: &mut impl Iterator<Item = String>, flag: &str) -> Result<String, String> {
    match it.next() {
        Some(v) if !is_option(&v) => Ok(v),
        Some(v) => Err(format!("{flag} needs a value, not the option `{v}`")),
        None => Err(format!("{flag} needs a value")),
    }
}

/// Whether an argument is an option rather than a value: `--…`, or `-` and exactly one ASCII letter.
fn is_option(v: &str) -> bool {
    v.starts_with("--") || matches!(v.as_bytes(), [b'-', c] if c.is_ascii_alphabetic())
}

/// [`option_value`] for a bearer token, whose value may begin with `--` (a base64url string can): only a missing value
/// is refused.
fn secret_value(it: &mut impl Iterator<Item = String>, flag: &str) -> Result<String, String> {
    it.next().ok_or_else(|| format!("{flag} needs a value"))
}

/// Print one JSON document on stdout, pretty, as `doctor` and `test --faults` print theirs.
fn print_json(v: &serde_json::Value) {
    println!("{}", serde_json::to_string_pretty(v).unwrap_or_else(|_| v.to_string()));
}

fn main() -> Result<(), Box<dyn Error>> {
    // This process's rustls default is Mycelium's provider (hybrid X25519MLKEM768 first, post-quantum PQ1), for any
    // rustls client here that reads the default. Mycelium's own configs name the provider anyway, and the reqwest clients
    // (the CLI's calls to its gateway, the node's LLM, A2A, MCP, egress, OIDC) run on native-tls, which this does not
    // reach — plan row PQ1b.
    #[cfg(feature = "tls")]
    let _ = mycelium_core::tls::install_process_default();
    // `mycelium doctor` prints its report on stdout — JSON when asked — so its log lines go to stderr;
    // the node keeps its logs on stdout as before (#665's review, D1). `mycelium test` likewise, and at
    // WARN: its fleet's nodes would otherwise print every start-up block over the report.
    let command = std::env::args().nth(1);
    let (doctor, test) = (command.as_deref() == Some("doctor"), command.as_deref() == Some("test"));
    // `audit` prints a document or the evidence file itself, which a log line would break: `verify` refuses such a file.
    let audit = command.as_deref() == Some("audit");
    // `explain`, `declare` and `tls` with `--format json` (identity-and-lifecycle N3): stdout is the document, so the
    // logs go to stderr there too.
    let json_out = matches!(command.as_deref(), Some("explain" | "declare" | "tls" | "identity" | "authority")) && asks_for_json(&std::env::args().collect::<Vec<_>>());
    // `tls` prints what it made and what to do next; its log beside that said the same twice.
    let tls = command.as_deref() == Some("tls");
    let default = if test || tls { tracing::Level::WARN } else { tracing::Level::INFO };
    let logs = tracing_subscriber::fmt().with_env_filter(log_filter(default, std::env::var("RUST_LOG").ok().as_deref()));
    if doctor || test || audit || tls || json_out { logs.with_writer(std::io::stderr).init(); } else { logs.init(); }

    // `mycelium wire-check <units-dir> …` — the offline check over a directory of unit files
    // (docs/plans/design-time-tooling.md §4). A pure function over declarations; it starts no
    // node and reads no mesh, so it runs before the runtime is built.
    if std::env::args().nth(1).as_deref() == Some("wire-check") {
        std::process::exit(wire_check_cli(std::env::args().skip(2).collect()));
    }
    // `mycelium rules` and `mycelium explain` — the rule catalogue this binary registers, and a
    // decision trace rendered as an explanation (docs/plans/guarantees-and-rule-catalogue.md I6).
    // Both are pure over files; neither starts a node.
    match std::env::args().nth(1).as_deref() {
        // `mycelium --version`: the crate's version and nothing more, the line the release workflow's
        // clean-container smoke compares against the tag (docs/plans/adopter-surface.md, X0).
        Some("-V" | "--version") => { println!("{}", version_line()); std::process::exit(0) }
        // `mycelium doctor [config.toml] [--units <dir>] [--format text|json]` — what `start()` would print
        // and whether it would refuse, from the configuration and the environment alone; no port, no disk
        // (docs/plans/adopter-surface.md, X1).
        Some("doctor") => std::process::exit(doctor_cli(std::env::args().skip(2).collect())),
        // `mycelium init <dir> [--template <name>]` — a scaffold, written from the templates this binary embeds
        // (docs/plans/adopter-surface.md, X2). Pure over files; starts no node.
        Some("init") => std::process::exit(init_cli(std::env::args().skip(2).collect())),
        // `mycelium declare [project-dir] [--watch]` — the project's units and skills, declared to a gateway once or
        // kept current as the files change (docs/plans/adopter-surface.md, X10). Starts no node.
        #[cfg(feature = "gateway")]
        Some("declare") => std::process::exit(declare_cli(std::env::args().skip(2).collect())),
        #[cfg(not(feature = "gateway"))]
        Some("declare") => { eprintln!("declare talks to a gateway, which only a build with the `gateway` feature has"); std::process::exit(2) }
        // `mycelium identity revocations | revoke` — the keys a fleet's nodes have ended, asked of a gateway. Starts no node.
        #[cfg(feature = "gateway")]
        Some("identity") => std::process::exit(identity_cli(std::env::args().skip(2).collect())),
        #[cfg(not(feature = "gateway"))]
        Some("identity") => { eprintln!("identity talks to a gateway, which only a build with the `gateway` feature has"); std::process::exit(2) }
        // `mycelium audit evidence | note | branch | verify` — an audit log as a file, and its check, which reads the file and the CA's certificate and
        // nothing else.
        #[cfg(feature = "compliance")]
        Some("audit") => std::process::exit(audit_cli(std::env::args().skip(2).collect())),
        #[cfg(not(feature = "compliance"))]
        Some("audit") => { eprintln!("audit logs are in a build with the `compliance` feature"); std::process::exit(2) }
        // `mycelium authority keygen | remove-member | capability-policy | sign-again | show | carry` — an authority's key and what
        // it signs. All but `carry` work on files alone.
        Some("authority") => std::process::exit(authority_cli(std::env::args().skip(2).collect())),
        Some("rules") => std::process::exit(rules_cli(std::env::args().skip(2).collect())),
        Some("test") => std::process::exit(test_cli(std::env::args().skip(2).collect())),
        Some("explain") => std::process::exit(explain_cli(std::env::args().skip(2).collect())),
        // `mycelium tls issue` — a node certificate signed where the CA key is, so the node never
        // holds it (`id.ca_key_off_node`). Runs on the issuer's host, starts no node.
        Some("tls") => std::process::exit(tls_cli(std::env::args().skip(2).collect())),
        // `mycelium effects new | import` — where the history of a node's external effects begins. Files alone; starts no node.
        Some("effects") => std::process::exit(mycelium::effects::history::cli(&std::env::args().skip(2).collect::<Vec<_>>())),
        // `mycelium skills list | get <name>` — the agent guide this binary embeds (identity-and-lifecycle N5).
        // Pure over the embedded text; reads no file and starts no node.
        Some("skills") => std::process::exit(skills_cli(std::env::args().skip(2).collect())),
        // `mycelium dev consent key | enrol | approve | revoke` — the developer's consent key and its signer
        // (identity-and-lifecycle I7, PR 3a). Starts no node; behind the provisional gate.
        Some("dev") => std::process::exit(dev_cli(std::env::args().skip(2).collect())),
        _ => {}
    }

    let config = parse_args()?;

    // `GOSSIP_RECORD_BUNDLE_DIR` (builds with `sim` only): run under the replay seams on a
    // current-thread runtime and write a bundle at shutdown — the operator's capture path that
    // diagnostics.md used to imply and the tree did not have (doc-coverage run 17, code gap 3).
    #[cfg(feature = "sim")]
    if let Ok(dir) = std::env::var("GOSSIP_RECORD_BUNDLE_DIR") {
        return record::run_recorded(config, std::path::PathBuf::from(dir));
    }

    tokio::runtime::Builder::new_multi_thread().enable_all().build()?.block_on(run(config, None))
}

async fn run(config: GossipConfig, trace: Option<Arc<mycelium::decision::DecisionSink>>) -> Result<(), Box<dyn Error>> {
    let node_id = config.node_id()?;

    let agent = Arc::new(GossipAgent::new(node_id, config));
    // A recording carries the decision trace (plan I6): attached before start(), written into the
    // bundle as `decisions.jsonl` beside `coverage.json` when the run ends.
    if let Some(sink) = trace {
        agent.with_decision_trace(sink);
    }

    // The stop signals are installed before the node binds, so a SIGTERM during startup is an orderly
    // shutdown — the bundle written — rather than the default action's kill. Not in interactive mode,
    // whose Ctrl-C must keep its default (a handler nobody awaits would swallow it).
    let interactive = std::env::args().any(|a| a == "-i" || a == "--interactive");
    let shutdown = if interactive { None } else { Some(mycelium::shutdown::ShutdownSignal::install()?) };

    // `gateway_a2a = true` (a build with `a2a`, as the published binary is) mounts the card and `/a2a` inside `start()`,
    // as `with_a2a()` would here — so an embedder, the stem and this binary honour the one switch the same way, and a
    // build without `a2a` refuses it there by name.
    agent.start().await?;
    // The node votes. A node that never started a listener answered every quorum it was asked to join
    // with silence, so a fleet of `mycelium` binaries timed out on each consistent write, lock and
    // election its own gateway serves (`/gateway/overlay/{consistent/set,lock/acquire,elect}`) — only
    // an embedder that called `start_consensus_listener` itself had a working quorum (found 2026-10-17,
    // post-360 row O). Held until shutdown; dropping the handle stops the voter.
    #[cfg(feature = "consensus")]
    let _voter = agent.consensus().start_consensus_listener(mycelium::ConsensusConfig::default());

    match shutdown {
        None => run_interactive(Arc::clone(&agent)).await?,
        Some(signal) => signal.wait().await?,
    }

    tracing::info!("Shutting down...");
    agent.shutdown().await;

    Ok(())
}

/// Parses CLI arguments and returns the resolved config.
/// Bootstrap peers from `--peers` are stored in `config.bootstrap_peers`.
fn parse_args() -> Result<GossipConfig, GossipError> {
    let mut args = std::env::args().skip(1);

    let mut config_path: Option<String> = None;
    let mut bind_port:   Option<u16>    = None;
    let mut bind_host:   Option<String> = None;
    let mut peers_arg:   Option<String> = None;

    // ER47: a missing value, or an option where the value should be, is refused naming the option.
    fn value(args: &mut impl Iterator<Item = String>, field: &'static str) -> Result<String, GossipError> {
        option_value(args, field).map_err(|reason| GossipError::InvalidField { field, reason })
    }
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-c" | "--config" => config_path = Some(value(&mut args, "-c/--config")?),
            "-p" | "--port" => bind_port = Some(value(&mut args, "-p/--port")?.parse().map_err(GossipError::Parse)?),
            "--host" => bind_host = Some(value(&mut args, "--host")?),
            "-r" | "--peers" => peers_arg = Some(value(&mut args, "-r/--peers")?),
            "-i" | "--interactive" => {} // handled in main
            "-h" | "--help" => {
                print_usage();
                std::process::exit(0);
            }
            "-V" | "--version" => {
                println!("{}", version_line());
                std::process::exit(0);
            }
            _ => return Err(GossipError::InvalidField { field: "argument", reason: format!("unknown argument: {arg}") }),
        }
    }

    let mut config = if let Some(path) = config_path {
        GossipConfig::load_from_file(path)?
    } else {
        let mut cfg = GossipConfig::default();
        cfg.apply_env_overrides()?;
        cfg
    };

    if let Some(port) = bind_port {
        config.bind_port = port;
    }
    if let Some(host) = bind_host {
        config.bind_address = host;
    }

    // CLI --peers overrides config-file bootstrap_peers.
    if let Some(peers_str) = peers_arg {
        config.bootstrap_peers = peers_str
            .split(',')
            .map(|s| s.trim().parse::<NodeId>())
            .collect::<Result<_, _>>()?;
    }
    // Self-filtering happens inside GossipAgent::new.

    config.validate()?;
    Ok(config)
}


/// `mycelium wire-check <units-dir> [--library <artifacts-dir>] [--format text|json|dot]
/// [--strict-deployed] [--revision <rev>]`. Reads every `*.toml` in `units-dir` as a unit (its
/// file stem is the unit's name) and every `*.toml` in `artifacts-dir` as an artifact description,
/// runs [`mycelium::wire_check::check`], prints the report, and exits 0 with no errors, 1 with
/// any, 2 when a file does not load. The revision defaults to `git rev-parse HEAD` in `units-dir`
/// when that succeeds, so the JSON document names the commit it describes.
fn wire_check_cli(args: Vec<String>) -> i32 {
    use mycelium::wire_check::{check, ArtifactDescription, CheckOptions, Unit};

    let mut dir: Option<String> = None;
    let mut library: Option<String> = None;
    let mut schemas: Option<String> = None;
    let mut format = "text".to_string();
    let mut opts = CheckOptions::default();
    let mut it = args.into_iter();
    while let Some(a) = it.next() {
        let value = |it: &mut std::vec::IntoIter<String>| option_value(it, &a).map_err(|e| { eprintln!("wire-check: {e}"); 2 });
        match a.as_str() {
            "--library" => match value(&mut it) { Ok(v) => library = Some(v), Err(c) => return c },
            "--format" => match value(&mut it) { Ok(v) => format = v, Err(c) => return c },
            "--strict-deployed" => opts.strict_deployed = true,
            "--no-authority" => opts.authority = false,
            "--revision" => match value(&mut it) { Ok(v) => opts.revision = Some(v), Err(c) => return c },
            "--schemas" => match value(&mut it) { Ok(v) => schemas = Some(v), Err(c) => return c },
            "-h" | "--help" => {
                eprintln!("Usage: mycelium wire-check <units-dir> [--library <artifacts-dir>] [--schemas <schemas-dir>] [--format text|json|dot] [--strict-deployed] [--no-authority] [--revision <rev>]\n\
                           \n\
                           Applies the mesh's own match rule (CapFilter::matches) to a directory of unit files and reports\n\
                           what could not bind. It says *would bind under these declarations*, never *is bound*: liveness,\n\
                           ranking over runtime attributes, locality, membership now, a mandate's currency and load are\n\
                           runtime facts the mesh reports itself. Exit 0 with no errors, 1 with any, 2 if a file does not load.");
                return 0;
            }
            other if other.starts_with('-') => {
                eprintln!("wire-check: unknown option {other}");
                return 2;
            }
            other => dir = Some(other.to_string()),
        }
    }
    let Some(dir) = dir else {
        eprintln!("wire-check: a units directory is required");
        return 2;
    };
    if !matches!(format.as_str(), "text" | "json" | "dot") {
        eprintln!("wire-check: --format must be text, json or dot");
        return 2;
    }

    fn toml_files(dir: &str) -> Result<Vec<(String, std::path::PathBuf)>, String> {
        let mut files: Vec<(String, std::path::PathBuf)> = std::fs::read_dir(dir)
            .map_err(|e| format!("{dir}: {e}"))?
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.extension().is_some_and(|x| x == "toml"))
            .filter_map(|p| p.file_stem().map(|s| (s.to_string_lossy().into_owned(), p.clone())))
            .collect();
        files.sort();
        Ok(files)
    }

    let units: Vec<Unit> = match toml_files(&dir) {
        Ok(files) => {
            let mut units = Vec::new();
            for (name, path) in files {
                match mycelium::NodeCapabilityConfig::load_from_file(&path) {
                    Ok(config) => units.push(Unit { name, config }),
                    Err(e) => {
                        eprintln!("wire-check: {}: {e}", path.display());
                        return 2;
                    }
                }
            }
            units
        }
        Err(e) => {
            eprintln!("wire-check: {e}");
            return 2;
        }
    };
    let mut artifacts = Vec::new();
    if let Some(lib) = &library {
        match toml_files(lib) {
            Ok(files) => {
                for (name, path) in files {
                    let text = match std::fs::read_to_string(&path) {
                        Ok(t) => t,
                        Err(e) => {
                            eprintln!("wire-check: {}: {e}", path.display());
                            return 2;
                        }
                    };
                    match ArtifactDescription::from_toml_str(&text) {
                        Ok(a) => artifacts.push((name, a)),
                        Err(e) => {
                            eprintln!("wire-check: {}: {e}", path.display());
                            return 2;
                        }
                    }
                }
            }
            Err(e) => {
                eprintln!("wire-check: {e}");
                return 2;
            }
        }
    }
    if let Some(dir) = &schemas {
        // Guide 12's rule: each `.json` file's path relative to the directory, without the extension.
        fn walk(root: &std::path::Path, dir: &std::path::Path, out: &mut std::collections::BTreeSet<String>) -> Result<(), String> {
            for entry in std::fs::read_dir(dir).map_err(|e| format!("{}: {e}", dir.display()))? {
                let path = entry.map_err(|e| format!("{}: {e}", dir.display()))?.path();
                if path.is_dir() {
                    walk(root, &path, out)?;
                } else if path.extension().is_some_and(|x| x == "json")
                    && let Ok(rel) = path.strip_prefix(root)
                {
                    let id = rel.with_extension("").components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect::<Vec<_>>().join("/");
                    out.insert(id);
                }
            }
            Ok(())
        }
        let root = std::path::Path::new(dir);
        let mut ids = std::collections::BTreeSet::new();
        if let Err(e) = walk(root, root, &mut ids) {
            eprintln!("wire-check: {e}");
            return 2;
        }
        opts.known_schemas = Some(ids);
    }
    if opts.revision.is_none() {
        opts.revision = git_revision(&dir);
    }

    let report = check(&units, &artifacts, &opts);
    match format.as_str() {
        "json" => println!("{}", report.render_json()),
        "dot" => print!("{}", report.render_dot()),
        _ => print!("{}", report.render_text()),
    }
    report.exit_code()
}

/// `mycelium authority` ([`mycelium::authority`]).
fn authority_cli(args: Vec<String>) -> i32 {
    const USAGE: &str = "Usage: mycelium authority keygen --ca <ca-cert.pem> --out <dir> [--format text|json]
       mycelium authority remove-member --authority <dir> --node <ip:port> --reason <text> [--cert <file>]... [--key <64 hex digits>]... --out <file>
       mycelium authority capability-policy --authority <dir> --capability <namespace/name> (--role <role>... | --open) --reason <text> --out <file>
       mycelium authority sign-again --authority <new dir> --from <old dir> --out <dir>
       mycelium authority show <file>
       mycelium authority carry <file> [--gateway <url>] [--token <bearer>]
  keygen             make an authority's key, for the fleet of the CA, and print the line that every node's configuration needs
  remove-member      sign that a node is no member any more. It cannot be undone. --cert, --key: keys the node is known to have had
  capability-policy  sign which roles a node needs to provide a capability; --open: none, which lifts an earlier policy
  sign-again         sign with a new key what an old one said that still stands; needs the old directory's list, not its key
  show               what a file says, and whether its text and its record agree
  carry              hand a file to the gateway's node, which takes it if its configuration lists the key, and spreads it
All but `carry` work on files alone: keep the authority's directory where no node runs.";
    let mut it = args.into_iter();
    let verb = it.next().unwrap_or_default();
    if matches!(verb.as_str(), "-h" | "--help") { eprintln!("{USAGE}"); return 0; }
    if !matches!(verb.as_str(), "keygen" | "remove-member" | "capability-policy" | "sign-again" | "show" | "carry") { eprintln!("{USAGE}"); return 2; }
    let (mut one, mut many): (std::collections::HashMap<String, String>, Vec<(String, String)>) = Default::default();
    let (mut file, mut token, mut open, mut json) = (None, std::env::var("MYCELIUM_GATEWAY_TOKEN").ok(), false, false);
    while let Some(a) = it.next() {
        let takes: &[&str] = match verb.as_str() {
            "keygen" => &["--ca", "--out"],
            "remove-member" => &["--authority", "--node", "--reason", "--out"],
            "capability-policy" => &["--authority", "--capability", "--reason", "--out"],
            "sign-again" => &["--authority", "--from", "--out"],
            "carry" => &["--gateway"],
            _ => &[],
        };
        let repeats: &[&str] = match verb.as_str() { "remove-member" => &["--cert", "--key"], "capability-policy" => &["--role"], _ => &[] };
        match a.as_str() {
            "-h" | "--help" => { eprintln!("{USAGE}"); return 0; }
            "--format" => match parse_format(it.next()) { Ok(j) => json = j, Err(e) => { eprintln!("{e}\n{USAGE}"); return 2; } },
            "--open" if verb == "capability-policy" => open = true,
            "--token" if verb == "carry" => match secret_value(&mut it, "--token") { Ok(v) => token = Some(v), Err(e) => { eprintln!("{e}\n{USAGE}"); return 2; } },
            flag if takes.contains(&flag) || repeats.contains(&flag) => match option_value(&mut it, flag) {
                Ok(v) if repeats.contains(&flag) => many.push((flag.to_string(), v)),
                Ok(v) => if one.insert(flag.to_string(), v).is_some() { eprintln!("{flag} is given twice\n{USAGE}"); return 2; },
                Err(e) => { eprintln!("{e}\n{USAGE}"); return 2; }
            },
            f if matches!(verb.as_str(), "show" | "carry") && file.is_none() && !f.starts_with("--") => file = Some(f.to_string()),
            _ => { eprintln!("unknown argument `{a}` for `authority {verb}`\n{USAGE}"); return 2; }
        }
    }
    #[cfg(feature = "tls")]
    {
        match authority_run(&verb, &one, &many, file, token, open, json) {
            Ok(()) => 0,
            Err(e) => { eprintln!("authority {verb}: {e}"); 2 }
        }
    }
    #[cfg(not(feature = "tls"))]
    {
        let _ = (one, many, file, token, open, json);
        eprintln!("mycelium authority needs a binary built with the `tls` feature");
        2
    }
}

#[cfg(feature = "tls")]
fn authority_run(
    verb: &str, one: &std::collections::HashMap<String, String>, many: &[(String, String)], file: Option<String>, token: Option<String>, open: bool, json: bool,
) -> Result<(), String> {
    use mycelium::authority::{document, record_json, sign_again, Authority};
    use mycelium::{CapabilityPolicy, MemberRemoval, StandingRecord, Statement};
    use std::path::Path;
    let need = |flag: &str| one.get(flag).map(String::as_str).ok_or_else(|| format!("{flag} is required; see `mycelium authority --help`"));
    let given = |flag: &str| many.iter().filter(|(f, _)| f == flag).map(|(_, v)| v.clone()).collect::<Vec<_>>();
    let not_yet = |file: &str| println!("NOT IN FORCE YET: read it, then hand it to any member with `mycelium authority carry {file} --gateway <url>`");
    let written = |record: &StandingRecord, out: &str| {
        if json {
            let mut said = record_json(record);
            said["file"] = out.into();
            print_json(&document(verb, serde_json::json!({ "record": said })));
        } else {
            let text = record.to_text();
            println!("{out}:\n{}", text[..text.find("-----BEGIN").unwrap_or(text.len())].trim_end());
            println!();
            not_yet(out);
        }
    };
    match verb {
        "keygen" => {
            let dir = need("--out")?;
            let made = Authority::make(Path::new(dir), Path::new(need("--ca")?))?;
            if json {
                print_json(&document(verb, serde_json::json!({ "directory": dir, "authority": made.line(), "fleet_id": made.fleet.to_string() })));
            } else {
                println!("{dir}: an authority over fleet {}", made.fleet);
                println!("Every node needs one line, or both, and a restart:");
                println!("  membership_authorities = [\"{}\"]   # it may remove members", made.line());
                println!("  capability_authorities = [\"{}\"]   # it may say who provides a capability", made.line());
                println!("Keep the directory where no node runs, with a copy: whoever has the key in it can remove any member for good.");
            }
        }
        "remove-member" => {
            let node: mycelium::NodeId = need("--node")?.parse().map_err(|e| format!("--node: {e}"))?;
            let mut keys = Vec::new();
            for hex in given("--key") {
                let id = mycelium_core::sig::KeyId::from_hex(&hex.to_ascii_lowercase()).ok_or_else(|| format!("--key {hex}: it is 64 hex digits, the Ed25519 half of a key"))?;
                keys.push(*id.as_bytes());
            }
            for path in given("--cert") {
                let text = read_cert_file(Path::new(&path)).map_err(|e| format!("{path}: {e}"))?;
                let record = mycelium_core::tls::node_record::from_pem(&text).map_err(|e| format!("{path}: {e}"))?;
                keys.push(mycelium_core::tls::NodeRecord::parse(&record).map_err(|e| format!("{path}: {e}"))?.identity.key);
            }
            let out = need("--out")?;
            let statement = Statement::Removal(MemberRemoval { node, keys, issued_at_ms: 0, reason: need("--reason")?.to_string() });
            let record = Authority::open(Path::new(need("--authority")?))?.sign(statement, Path::new(out))?;
            eprintln!("This removal cannot be undone once a member has it. The name joins this fleet never again.");
            written(&record, out);
        }
        "capability-policy" => {
            let (namespace, name) = need("--capability")?.split_once('/').ok_or("--capability: it is <namespace/name>")?;
            let roles = given("--role");
            if roles.is_empty() != open {
                return Err("give the roles with --role, or --open to lift an earlier policy, and not both".into());
            }
            let out = need("--out")?;
            let statement = Statement::Policy(CapabilityPolicy {
                namespace: namespace.into(), name: name.into(), required_roles: roles, issued_at_ms: 0, reason: need("--reason")?.to_string(),
            });
            let record = Authority::open(Path::new(need("--authority")?))?.sign(statement, Path::new(out))?;
            written(&record, out);
        }
        "sign-again" => {
            let new = Authority::open(Path::new(need("--authority")?))?;
            let made = sign_again(&new, Path::new(need("--from")?), Path::new(need("--out")?))?;
            if json {
                let records: Vec<_> = made.iter().map(|(file, r)| { let mut said = record_json(r); said["file"] = file.display().to_string().into(); said }).collect();
                print_json(&document(verb, serde_json::json!({ "authority": new.line(), "records": records })));
            } else {
                for (file, r) in &made {
                    println!("{}: {}", file.display(), r.to_text().lines().next().unwrap_or_default());
                }
                println!("{} signed by {}. Hand each to a member with `mycelium authority carry`; take the old key off the nodes' lists after that.", made.len(), new.line());
            }
        }
        "show" => {
            let path = file.ok_or("give the file")?;
            let text = std::fs::read_to_string(&path).map_err(|e| format!("{path}: {e}"))?;
            let record = StandingRecord::from_text(&text).map_err(|e| format!("{path}: {e}"))?;
            if json { print_json(&document(verb, serde_json::json!({ "record": record_json(&record) }))); }
            else {
                print!("{}", &text[..text.find("-----BEGIN").unwrap_or(text.len())]);
                println!("The text is what the record says. Whether it counts, a node decides: by its list, and by the signature.");
            }
        }
        _ => {
            let path = file.ok_or("give the file")?;
            let text = std::fs::read_to_string(&path).map_err(|e| format!("{path}: {e}"))?;
            StandingRecord::from_text(&text).map_err(|e| format!("{path}: {e}"))?;
            #[cfg(feature = "gateway")]
            {
                let gateway = one.get("--gateway").map_or("http://127.0.0.1:8300", String::as_str);
                let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(|e| e.to_string())?;
                let said = rt.block_on(mycelium::identity_cli::Gateway::new(gateway, token)?.carry_standing(text))?;
                if json { print_json(&document(verb, serde_json::json!({ "record": said }))); }
                else if said["in_force"] == false { println!("{path}: known at {gateway}, where a later record of the same key about the same stands"); }
                else { println!("{path}: in force at {gateway}, and on its way to every member. See there that it arrived: `mycelium identity revocations --format json`, under `standing`"); }
                if said["stored"] == false {
                    eprintln!("{path}: **{gateway} could not put it in the shared store** (is it full?), so no other node learns of it from there: carry the file to each node");
                }
            }
            #[cfg(not(feature = "gateway"))]
            {
                let _ = token;
                return Err("it talks to a gateway, which only a build with the `gateway` feature has".into());
            }
        }
    }
    Ok(())
}

/// `mycelium identity revocations` and `mycelium identity revoke` ([`mycelium::identity_cli`]).
#[cfg(feature = "gateway")]
fn identity_cli(args: Vec<String>) -> i32 {
    use mycelium::identity_cli as id;
    const USAGE: &str = "Usage: mycelium identity revocations [--node <host:port>] [--records] [--gateway <url>] [--token <bearer>] [--format text|json]
       mycelium identity revoke --key <64 hex digits> --stolen-since <time> [--reason <text>] [--yes] [--gateway <url>] [--token <bearer>] [--format text|json]
       mycelium identity carry <file> [--gateway <url>] [--token <bearer>] [--format text|json]
  revocations  the keys that have ended: retired, when a newer key replaced it, or stolen; --records adds each signed record,
               which `mycelium tls renew --revocations` needs
  carry        hand a revocation the fleet's CA made (`mycelium tls revoke`) to the gateway's node, which spreads it
  revoke       call an earlier key of the gateway's node stolen; <time> is UTC, as 2026-12-26T09:30Z. It says whose key it is, since
               when it stands and whether the node uses it now, before it asks. --key takes the `public key` that `mycelium tls
               show` prints, or the key's id; without --key it lists the node's keys";
    let mut it = args.into_iter();
    let verb = it.next().unwrap_or_default();
    if matches!(verb.as_str(), "-h" | "--help") { eprintln!("{USAGE}"); return 0; }
    if !matches!(verb.as_str(), "revocations" | "revoke" | "carry") { eprintln!("{USAGE}"); return 2; }
    let (mut gateway, mut token) = ("http://127.0.0.1:8300".to_string(), std::env::var("MYCELIUM_GATEWAY_TOKEN").ok());
    let (mut file, mut records) = (None, false);
    let (mut node, mut key, mut since, mut reason, mut yes, mut json) = (None, None, None, None, false, false);
    while let Some(a) = it.next() {
        let mut value = |flag: &str| option_value(&mut it, flag).map_err(|e| { eprintln!("{e}\n{USAGE}"); 2 });
        match (verb.as_str(), a.as_str()) {
            (_, "-h" | "--help") => { eprintln!("{USAGE}"); return 0; }
            (_, "--gateway") => match value("--gateway") { Ok(v) => gateway = v, Err(c) => return c },
            (_, "--token") => match secret_value(&mut it, "--token") { Ok(v) => token = Some(v), Err(e) => { eprintln!("{e}\n{USAGE}"); return 2; } },
            (_, "--format") => match parse_format(it.next()) { Ok(j) => json = j, Err(e) => { eprintln!("{e}\n{USAGE}"); return 2; } },
            ("revocations", "--records") => records = true,
            ("revocations", "--node") => match value("--node") { Ok(v) => node = Some(v), Err(c) => return c },
            ("revoke", "--key") => match value("--key") { Ok(v) => key = Some(v.to_ascii_lowercase()), Err(c) => return c },
            ("revoke", "--stolen-since") => match value("--stolen-since") { Ok(v) => since = Some(v), Err(c) => return c },
            ("revoke", "--reason") => match value("--reason") { Ok(v) => reason = Some(v), Err(c) => return c },
            ("revoke", "--yes") => yes = true,
            ("carry", f) if file.is_none() && !f.starts_with("--") => file = Some(f.to_string()),
            _ => { eprintln!("unknown argument `{a}` for `identity {verb}`\n{USAGE}"); return 2; }
        }
    }
    let rt = match tokio::runtime::Builder::new_current_thread().enable_all().build() {
        Ok(rt) => rt,
        Err(e) => { eprintln!("identity {verb}: {e}"); return 1; }
    };
    let gw = match id::Gateway::new(&gateway, token) {
        Ok(g) => g,
        Err(e) => { eprintln!("identity {verb}: {e}"); return 1; }
    };
    if verb == "revocations" {
        return match rt.block_on(gw.revocations(node.as_deref(), records)) {
            Ok(answer) if json => { print_json(&id::document("revocations", answer)); 0 }
            Ok(answer) => { print!("{}", id::list_text(answer["revocations"].as_array().map(Vec::as_slice).unwrap_or_default())); 0 }
            Err(e) => { eprintln!("identity revocations: {e}"); 1 }
        };
    }
    if verb == "carry" {
        let Some(file) = file else { eprintln!("{USAGE}"); return 2; };
        let text = match std::fs::read_to_string(&file) { Ok(t) => t, Err(e) => { eprintln!("{file}: {e}"); return 2; } };
        return match rt.block_on(gw.carry(text)) {
            Ok(r) if json => { print_json(&id::document("carry", serde_json::json!({ "revocation": r }))); 0 }
            Ok(r) => { print!("in force at {gateway}, and on its way to every member:\n{}", id::list_text(&[r])); 0 }
            Err(e) => { eprintln!("identity carry: {e}"); 1 }
        };
    }
    const WHICH: &str = "the `public key` that `mycelium tls show` prints for the old certificate, or the key as `mycelium identity revocations` lists it";
    let Some(key) = key else {
        eprintln!("identity revoke: --key is required: 64 hex digits, {WHICH}");
        match rt.block_on(gw.own_keys()) {
            Ok(own) => eprint!("{}", own.text()),
            Err(e) => eprintln!("{e}\n{USAGE}"),
        }
        return 2;
    };
    if key.len() != 64 || !key.bytes().all(|b| b.is_ascii_hexdigit()) {
        eprintln!("--key: 64 hex digits, {WHICH}");
        return 2;
    }
    let Some(since) = since else {
        eprintln!("identity revoke: --stolen-since is required, and has no default.\n{}", id::COST_OF_THE_TIME);
        return 2;
    };
    let since_ms = match id::parse_time(&since) {
        Ok(ms) => ms,
        Err(e) => { eprintln!("--stolen-since: {e}"); return 2; }
    };
    let own = match rt.block_on(gw.own_keys()) {
        Ok(own) => own,
        Err(e) => { eprintln!("identity revoke: {e}"); return 1; }
    };
    let Some(named) = own.named(&key) else {
        eprint!("identity revoke: nothing was sent: {key} is no key of {}, the node behind {gateway}, and a node revokes only its own.\n{}", own.node, own.text());
        return 1;
    };
    // The node refuses it too. Said here, with the other keys: after `tls issue --force` the file shows the new key, not the one it replaced.
    if named.in_use {
        eprint!("identity revoke: nothing was sent: {} is the key {} signs with NOW (certified {}), and without it no peer would trust the node.\n\
                 If an earlier key was stolen, name that one. Is it this one? Replace it first (`mycelium tls issue --force` on the CA's host, copy both files,\n\
                 restart the node), and then call it stolen.\n{}", named.revoked_key, own.node, mycelium_core::tls::utc(named.first_issued_ms), own.text());
        return 1;
    }
    if own.keys.iter().any(|k| k.in_use && k.first_issued_ms <= named.first_issued_ms) {
        eprint!("identity revoke: nothing was sent: the CA certified that key after the one the node signs with, so the node cannot end it. The CA can: \
                 `mycelium tls revoke` on its host.\n{}", own.text());
        return 1;
    }
    let in_use = own.keys.iter().find(|k| k.in_use).map(|k| format!("The node signs with {} now.", k.revoked_key)).unwrap_or_default();
    eprintln!("{}\n\nThis calls an EARLIER key of {} stolen since {}:\n  {}  {}\n{in_use}\nIt cannot be taken back.", id::COST_OF_THE_TIME, own.node,
        mycelium_core::tls::utc(since_ms), named.revoked_key, named.standing());
    let key = named.revoked_key.clone();
    if !yes {
        eprint!("Type `stolen` to go on: ");
        let mut typed = String::new();
        if std::io::stdin().read_line(&mut typed).is_err() || typed.trim() != "stolen" {
            eprintln!("\nidentity revoke: nothing was changed (without a terminal, pass --yes)");
            return 2;
        }
    }
    match rt.block_on(gw.revoke(&key, since_ms, reason.as_deref())) {
        Ok(holds) => {
            if json { print_json(&id::document("revoke", serde_json::json!({ "node": own.node, "revoked_key": key, "stolen_since_ms": holds }))); }
            else if holds == since_ms { println!("key {key} is stolen since {}", mycelium_core::tls::utc(holds)); }
            else { println!("key {key} was called stolen since {} before, and the earlier time stands", mycelium_core::tls::utc(holds)); }
            0
        }
        Err(e) => { eprintln!("identity revoke: {e}"); 1 }
    }
}

/// `mycelium audit evidence | note | branch | verify` ([`mycelium::audit_cli`]). `verify` opens the files it is named and nothing else.
#[cfg(feature = "compliance")]
fn audit_cli(args: Vec<String>) -> i32 {
    use mycelium::{audit_cli as au, identity_cli::Gateway};
    const USAGE: &str = "Usage: mycelium audit verify <file> --ca <ca-cert.pem> [--ca <earlier-ca-cert.pem>]... [--max-mib <n>] [--format text|json]
       mycelium audit evidence [--node <host:port>] [--out <file>] [--gateway <url>] [--token <bearer>]
       mycelium audit note [--gateway <url>] [--token <bearer>] [--format text|json]
       mycelium audit branch --seq <n> --hash <64 hex> [--seq <n> --hash <64 hex>]... --reason <text> [--gateway <url>] [--token <bearer>] [--format text|json]
  verify    check an evidence file. It reads the file and the CA certificates, and nothing else: no node, no network
            exit 0: every record stands and follows on from the one before it; 3: so they do, and the node explains a second history;
            1: not all do, or some are missing; 2: it cannot be read
            a file over 256 MiB needs --max-mib <n>: it is read into memory whole
  evidence  a node's audit log, the gateway's own by default, with all that `verify` needs beside the CA's certificate
  note      ask three other nodes to note the gateway's node's log now, as before planned work
  branch    end a conflict you can explain: the gateway's node says in its log that the history through each point was its own too, and why
            the points are `conflict_points` of `GET /gateway/audit` at the node that reports the conflict; the record stays for good";
    let mut it = args.into_iter();
    let verb = it.next().unwrap_or_default();
    if matches!(verb.as_str(), "-h" | "--help") { eprintln!("{USAGE}"); return 0; }
    if !matches!(verb.as_str(), "verify" | "evidence" | "note" | "branch") { eprintln!("{USAGE}"); return 2; }
    let (mut gateway, mut token) = ("http://127.0.0.1:8300".to_string(), std::env::var("MYCELIUM_GATEWAY_TOKEN").ok());
    let (mut file, mut cas, mut node, mut out, mut json) = (None, Vec::new(), None, None, false);
    let mut max_mib = au::FILE_MAX_MIB;
    let (mut seqs, mut hashes, mut reason) = (Vec::<u64>::new(), Vec::new(), None);
    while let Some(a) = it.next() {
        let mut value = |flag: &str| option_value(&mut it, flag).map_err(|e| { eprintln!("{e}\n{USAGE}"); 2 });
        match (verb.as_str(), a.as_str()) {
            (_, "-h" | "--help") => { eprintln!("{USAGE}"); return 0; }
            ("evidence" | "note" | "branch", "--gateway") => match value("--gateway") { Ok(v) => gateway = v, Err(c) => return c },
            ("evidence" | "note" | "branch", "--token") => match secret_value(&mut it, "--token") { Ok(v) => token = Some(v), Err(e) => { eprintln!("{e}\n{USAGE}"); return 2; } },
            ("verify" | "note" | "branch", "--format") => match parse_format(it.next()) { Ok(j) => json = j, Err(e) => { eprintln!("{e}\n{USAGE}"); return 2; } },
            ("branch", "--seq") => match value("--seq") {
                Ok(v) => match v.parse() { Ok(seq) => seqs.push(seq), Err(_) => { eprintln!("--seq takes a number, not `{v}`\n{USAGE}"); return 2; } },
                Err(c) => return c,
            },
            ("branch", "--hash") => match value("--hash") { Ok(v) => hashes.push(v), Err(c) => return c },
            ("branch", "--reason") => match value("--reason") { Ok(v) => reason = Some(v), Err(c) => return c },
            ("evidence", "--node") => match value("--node") { Ok(v) => node = Some(v), Err(c) => return c },
            ("evidence", "--out") => match value("--out") { Ok(v) => out = Some(v), Err(c) => return c },
            ("verify", "--max-mib") => match value("--max-mib") {
                Ok(v) => match v.parse() { Ok(n) => max_mib = n, Err(_) => { eprintln!("--max-mib takes a number, not `{v}`\n{USAGE}"); return 2; } },
                Err(c) => return c,
            },
            ("verify", "--ca") => match value("--ca") { Ok(v) => cas.push(v), Err(c) => return c },
            ("verify", f) if file.is_none() && !is_option(f) => file = Some(f.to_string()),
            _ => { eprintln!("unknown argument `{a}` for `audit {verb}`\n{USAGE}"); return 2; }
        }
    }
    if verb == "verify" {
        let Some(file) = file else { eprintln!("{USAGE}"); return 2; };
        let read = |path: &str| au::read_file(path, max_mib);
        let checked = read(&file).and_then(|text| {
            let cas = cas.iter().map(|c| Ok((c.clone(), read(c)?))).collect::<Result<Vec<_>, String>>()?;
            au::check(&text, &cas)
        });
        return match checked {
            Ok(report) => {
                let holds = report.holds();
                if json { print_json(&au::document("verify", serde_json::json!({ "holds": holds, "report": &report }))); } else { print!("{}", report.text()); }
                au::exit_code(&report)
            }
            Err(e) => { eprintln!("audit verify: {e}"); 2 }
        };
    }
    if verb == "branch" && (reason.is_none() || seqs.is_empty() || seqs.len() != hashes.len()) {
        eprintln!("audit branch: give a --reason, and a --hash with each --seq\n{USAGE}");
        return 2;
    }
    let rt = match tokio::runtime::Builder::new_current_thread().enable_all().build() {
        Ok(rt) => rt,
        Err(e) => { eprintln!("audit {verb}: {e}"); return 1; }
    };
    let gw = match Gateway::new(&gateway, token) {
        Ok(g) => g,
        Err(e) => { eprintln!("audit {verb}: {e}"); return 1; }
    };
    if verb == "evidence" {
        return match rt.block_on(au::evidence(&gw, node.as_deref())) {
            Ok(text) => match out {
                Some(path) => match std::fs::write(&path, &text) {
                    Ok(()) => { eprintln!("{}\nwrote {path}: check it with `mycelium audit verify {path} --ca <ca-cert.pem>`", au::LEAVES_THE_FLEET); 0 }
                    Err(e) => { eprintln!("{path}: {e}"); 1 }
                },
                None => { eprintln!("{}", au::LEAVES_THE_FLEET); print!("{text}"); 0 }
            },
            Err(e) => { eprintln!("audit evidence: {e}"); 1 }
        };
    }
    if verb == "branch" {
        let points: Vec<(u64, String)> = seqs.into_iter().zip(hashes).collect();
        return match rt.block_on(au::branch(&gw, &points, reason.as_deref().unwrap_or_default())) {
            Ok(v) => {
                if json { print_json(&au::document("branch", v)); }
                else if v["waiting"] == true { println!("the node has just started and is fetching its log: it says so after that"); }
                else { println!("said, in record {}", v["content_hash"].as_str().unwrap_or("?")); }
                0
            }
            Err(e) => { eprintln!("audit branch: {e}"); 1 }
        };
    }
    match rt.block_on(au::note(&gw)) {
        Ok(v) => {
            let noted = v["noted_by"].as_u64().unwrap_or(0);
            if json { print_json(&au::document("note", v)); } else { print!("{}", au::note_text(&v)); }
            i32::from(noted == 0)
        }
        Err(e) => { eprintln!("audit note: {e}"); 1 }
    }
}

/// `mycelium declare [project-dir] [--gateway <url>] [--token <bearer>] [--watch] [--poll-ms <n>]
/// [--interval-secs <n>] [--lease-secs <n>]`: declare the project's `units/*.toml` (and `skills/<ns>/<name>.md`) to
/// a gateway, once (exit 0, or 1 when wire-check or the gateway refused) or kept current under `--watch` until
/// Ctrl-C (which retracts). The token defaults to `MYCELIUM_GATEWAY_TOKEN`. Once, no lease is sent and the
/// declaration lives until the node stops or it is retracted; under `--watch` a lease (default 90 s) is sent and
/// heartbeated, so a watch that dies is retracted by the node, and the poll must be shorter than a third of it.
#[cfg(feature = "gateway")]
fn declare_cli(args: Vec<String>) -> i32 {
    const USAGE: &str = "Usage: mycelium declare [project-dir] [--gateway <url>] [--token <bearer>] [--watch] [--poll-ms <n>] [--interval-secs <n>] [--lease-secs <n>] [--format text|json]";
    let mut project = std::path::PathBuf::from(".");
    let mut gateway = "http://127.0.0.1:8300".to_string();
    let mut token = std::env::var("MYCELIUM_GATEWAY_TOKEN").ok();
    let (mut watch, mut poll_ms, mut interval_secs, mut lease_secs) = (false, 500u64, 30u64, 90u64);
    let mut it = args.into_iter();
    let mut seen_dir = false;
    let mut format = mycelium::declare::Format::Text;
    while let Some(a) = it.next() {
        let mut value = |flag: &str| option_value(&mut it, flag).map_err(|e| { eprintln!("{e}\n{USAGE}"); 2 });
        match a.as_str() {
            "-h" | "--help" => { eprintln!("{USAGE}"); return 0; }
            "--watch" => watch = true,
            "--format" => match value("--format").map(|v| parse_format(Some(v))) {
                Ok(Ok(json)) => format = if json { mycelium::declare::Format::Json } else { mycelium::declare::Format::Text },
                Ok(Err(e)) => { eprintln!("{e}\n{USAGE}"); return 2; }
                Err(c) => return c,
            },
            "--gateway" => match value("--gateway") { Ok(v) => gateway = v, Err(c) => return c },
            "--token" => match secret_value(&mut it, "--token") { Ok(v) => token = Some(v), Err(e) => { eprintln!("{e}\n{USAGE}"); return 2; } },
            "--poll-ms" | "--interval-secs" | "--lease-secs" => {
                let v = match value(&a) { Ok(v) => v, Err(c) => return c };
                let Ok(n) = v.parse::<u64>() else { eprintln!("{a}: not a number: {v}\n{USAGE}"); return 2; };
                if n == 0 { eprintln!("{a}: must be at least 1\n{USAGE}"); return 2; }
                match a.as_str() { "--poll-ms" => poll_ms = n, "--interval-secs" => interval_secs = n, _ => lease_secs = n }
            }
            _ if a.starts_with('-') => { eprintln!("unknown option `{a}`\n{USAGE}"); return 2; }
            _ if !seen_dir => { project = std::path::PathBuf::from(a); seen_dir = true; }
            _ => { eprintln!("{USAGE}"); return 2; }
        }
    }
    if watch && poll_ms >= lease_secs * 1000 / 3 {
        eprintln!("--poll-ms {poll_ms} is not shorter than a third of --lease-secs {lease_secs}: the declaration would lapse between heartbeats\n{USAGE}");
        return 2;
    }
    let mut cfg = mycelium::declare::WatchConfig::new(gateway, project);
    cfg.token = token;
    cfg.interval_secs = interval_secs;
    cfg.lease_secs = watch.then_some(lease_secs);
    let rt = match tokio::runtime::Builder::new_current_thread().enable_all().build() {
        Ok(rt) => rt,
        Err(e) => { eprintln!("declare: {e}"); return 2; }
    };
    rt.block_on(mycelium::declare::run_with(cfg, watch, std::time::Duration::from_millis(poll_ms), format))
}

/// `mycelium init <dir> [--template <name>]`: write a template into a new or empty directory; `--list` names
/// the templates. Exit 0 when written, 1 when refused (the directory is not empty, the name is unknown), 2 on
/// a usage error.
fn init_cli(args: Vec<String>) -> i32 {
    const USAGE: &str = "Usage: mycelium init <dir> [--template <name>]\n       mycelium init --list";
    let mut dest: Option<std::path::PathBuf> = None;
    let mut name = "governed-call".to_string();
    let mut it = args.into_iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "-h" | "--help" => { eprintln!("{USAGE}"); return 0; }
            "--list" => {
                for t in mycelium::init::TEMPLATES { println!("{:<18} {}", t.name, t.about); }
                return 0;
            }
            "--template" => match option_value(&mut it, "--template") { Ok(n) => name = n, Err(e) => { eprintln!("{e}\n{USAGE}"); return 2; } },
            _ if a.starts_with('-') => { eprintln!("unknown option `{a}`\n{USAGE}"); return 2; }
            _ if dest.is_none() => dest = Some(std::path::PathBuf::from(a)),
            _ => { eprintln!("{USAGE}"); return 2; }
        }
    }
    let Some(dest) = dest else { eprintln!("{USAGE}"); return 2; };
    let Some(template) = mycelium::init::template(&name) else {
        eprintln!("no template named `{name}`; `mycelium init --list` names them");
        return 1;
    };
    match mycelium::init::write(template, &dest) {
        Ok(written) => {
            println!("wrote {} ({} files, pinned to {}):", dest.display(), written.len(), mycelium::init::tag());
            for p in &written { println!("  {}", p.strip_prefix(&dest).unwrap_or(p).display()); }
            println!("next: see {}/README.md", dest.display());
            0
        }
        Err(e) => { eprintln!("init: {e}"); 1 }
    }
}

/// `mycelium doctor`: exit 0 when `start()` would start (and, with `--units`, `wire-check` finds no
/// error), 1 when it would refuse or the units do not bind, 2 on a usage error or a file wire-check
/// cannot read (its own 2). The report is the library's `doctor::run`, printed as text or JSON;
/// `--units` then runs the same `wire-check` the `wire-check` subcommand runs, so the two never
/// disagree. `--format json` with `--units` is refused: the JSON on stdout is one document, and
/// wire-check has its own `--format json` (#665's review, D1).
fn doctor_cli(args: Vec<String>) -> i32 {
    const USAGE: &str = "Usage: mycelium doctor [config.toml] [--units <dir> [--library <dir>] [--schemas <dir>]] [--format text|json]";
    let mut config: Option<std::path::PathBuf> = None;
    let mut units: Vec<String> = Vec::new();
    let mut format = "text".to_string();
    let mut it = args.into_iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "-h" | "--help" => { eprintln!("{USAGE}"); return 0; }
            "--format" => match option_value(&mut it, "--format") { Ok(f) => format = f, Err(e) => { eprintln!("{e}\n{USAGE}"); return 2; } },
            "--units" | "--library" | "--schemas" => match option_value(&mut it, &a) {
                Ok(v) => { units.push(a.clone()); units.push(v); }
                Err(e) => { eprintln!("{e}\n{USAGE}"); return 2; }
            },
            _ if a.starts_with('-') => { eprintln!("unknown option `{a}`\n{USAGE}"); return 2; }
            _ if config.is_none() => config = Some(std::path::PathBuf::from(a)),
            _ => { eprintln!("{USAGE}"); return 2; }
        }
    }
    if format != "text" && format != "json" { eprintln!("{USAGE}"); return 2; }
    // Usage is settled before anything runs (#665's review, D6): a flag that needs `--units` without it,
    // and the JSON form with `--units`, are refused here rather than after a printed report.
    let units_dir = units.chunks(2).find(|p| p[0] == "--units").map(|p| p[1].clone());
    if !units.is_empty() && units_dir.is_none() { eprintln!("--library/--schemas need --units\n{USAGE}"); return 2; }
    if format == "json" && units_dir.is_some() {
        eprintln!("--format json with --units is not supported: the JSON on stdout is one document; run `mycelium wire-check <dir> --format json` separately\n{USAGE}");
        return 2;
    }
    // `GossipAgent::new` is built inside a runtime context, as the node binary builds it.
    let rt = match tokio::runtime::Builder::new_current_thread().enable_all().build() {
        Ok(rt) => rt,
        Err(e) => { eprintln!("doctor: {e}"); return 2; }
    };
    let report = rt.block_on(async { mycelium::doctor::run(config.as_deref()) });
    if format == "json" {
        match serde_json::to_string_pretty(&report) {
            Ok(s) => println!("{s}"),
            Err(e) => { eprintln!("doctor: {e}"); return 2; }
        }
    } else {
        print!("{}", report.render());
    }
    let mut code = if report.refusal.is_some() { 1 } else { 0 };
    if let Some(dir) = units_dir {
        // `--units <dir> [--library ..] [--schemas ..]`: the directory is wire-check's positional argument;
        // its exit code is kept (1: a finding; 2: a file it could not read), never flattened to 1.
        let mut wc: Vec<String> = vec![dir];
        for pair in units.chunks(2) {
            if pair[0] != "--units" { wc.push(pair[0].clone()); wc.push(pair[1].clone()); }
        }
        println!();
        code = code.max(wire_check_cli(wc));
    }
    code
}

/// `mycelium test --faults [<class>[,<class>…]] <units-dir> [--config <node.toml>] [--against <units-dir>]
/// [--library <dir>] [--schemas <dir>] [--format text|json]` — the existing proofs against an adopter's
/// declaration (adopter-surface X6, `mycelium::faults`). `--faults` alone runs every class; a class list
/// (`revoke`, `restart`, `partition`, `replay`, `policy-diff`, `recovery`, `grant`) runs those and fails the run if one of them
/// cannot run here (`not_in_build`, `not_configured`, `not_applicable`). Exit 0 when every class that ran
/// passed; 1 when a check did not hold, a named class could not run, a class's fleet refused to build or
/// start (`refused`, asked or not), or `wire-check` refused the declaration (its findings printed, the same
/// words); 2 on a usage error or a file that does not load.
fn test_cli(args: Vec<String>) -> i32 {
    use mycelium::faults::{self, Class, Options, Refused};
    use mycelium::wire_check::{ArtifactDescription, CheckOptions};
    const USAGE: &str = "Usage: mycelium test --faults [<class>[,<class>…]] <units-dir> [--config <node.toml>] [--against <units-dir>] [--decisions <evidence.log>]… [--library <dir>] [--schemas <dir>] [--seed <n>] [--keep] [--format text|json]\n\
       classes: revoke · restart · partition · replay (needs a binary built with --features cli,sim) · policy-diff (needs --against) · recovery (needs [persistence] and a tls build) · grant (needs [tls], [persistence], a compliance build and a [[rule]] with requires_grant)\n\
       a units directory named like a class is written ./<name>; --config replaces the environment (GOSSIP_*) as -c does; --keep leaves the run's directory in place";
    let (mut faults, mut dir, mut config, mut against, mut library, mut schemas) = (false, None::<String>, None::<PathBuf>, None::<String>, None::<String>, None::<String>);
    let (mut classes, mut format, mut seed, mut keep, mut decisions) = (Vec::<Class>::new(), "text".to_string(), 0x5eed_u64, false, Vec::<PathBuf>::new());
    let mut it = args.into_iter().peekable();
    while let Some(a) = it.next() {
        match a.as_str() {
            "-h" | "--help" => { eprintln!("{USAGE}"); return 0; }
            "--faults" => {
                faults = true;
                // A class list follows when a comma-separated token is a class name; a list with a stranger in it
                // is refused naming it (#675's review); a token that is no class is the directory.
                if let Some(next) = it.peek().filter(|n| !n.starts_with('-')) {
                    match Class::parse_list(next) {
                        Ok(Some(list)) => { classes.extend(list); it.next(); }
                        Ok(None) => {}
                        Err(e) => { eprintln!("test: {e}\n{USAGE}"); return 2; }
                    }
                }
            }
            "--keep" => keep = true,
            "--decisions" => match option_value(&mut it, "--decisions") { Ok(v) => decisions.push(PathBuf::from(v)), Err(e) => { eprintln!("{e}\n{USAGE}"); return 2; } },
            "--config" => match option_value(&mut it, "--config") { Ok(v) => config = Some(PathBuf::from(v)), Err(e) => { eprintln!("{e}\n{USAGE}"); return 2; } },
            "--against" => match option_value(&mut it, "--against") { Ok(v) => against = Some(v), Err(e) => { eprintln!("{e}\n{USAGE}"); return 2; } },
            "--library" => match option_value(&mut it, "--library") { Ok(v) => library = Some(v), Err(e) => { eprintln!("{e}\n{USAGE}"); return 2; } },
            "--schemas" => match option_value(&mut it, "--schemas") { Ok(v) => schemas = Some(v), Err(e) => { eprintln!("{e}\n{USAGE}"); return 2; } },
            "--format" => match option_value(&mut it, "--format") { Ok(v) => format = v, Err(e) => { eprintln!("{e}\n{USAGE}"); return 2; } },
            "--seed" => match option_value(&mut it, "--seed").map(|v| v.parse()) {
                Ok(Ok(v)) => seed = v,
                Ok(Err(_)) => { eprintln!("--seed takes a number\n{USAGE}"); return 2; }
                Err(e) => { eprintln!("{e}\n{USAGE}"); return 2; }
            },
            _ if a.starts_with('-') => { eprintln!("unknown option `{a}`\n{USAGE}"); return 2; }
            _ if dir.is_none() => dir = Some(a),
            _ => { eprintln!("{USAGE}"); return 2; }
        }
    }
    if !faults { eprintln!("test runs fault classes only: pass --faults\n{USAGE}"); return 2; }
    let Some(dir) = dir else { eprintln!("a units directory is required\n{USAGE}"); return 2; };
    if format != "text" && format != "json" { eprintln!("{USAGE}"); return 2; }
    let units = match faults::load_units(std::path::Path::new(&dir)) {
        Ok(u) => u,
        Err(e) => { eprintln!("test: {e}"); return 2; }
    };
    let against = match against {
        None => None,
        Some(d) => match faults::load_units(std::path::Path::new(&d)) {
            Ok(u) => Some(u),
            Err(e) => { eprintln!("test: --against {e}"); return 2; }
        },
    };
    let mut artifacts = Vec::new();
    if let Some(lib) = &library {
        let files = match std::fs::read_dir(lib) {
            Ok(d) => d.filter_map(|e| e.ok().map(|e| e.path())).filter(|p| p.extension().is_some_and(|x| x == "toml")).collect::<Vec<_>>(),
            Err(e) => { eprintln!("test: {lib}: {e}"); return 2; }
        };
        for path in files {
            let name = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
            match std::fs::read_to_string(&path).map_err(|e| e.to_string()).and_then(|t| ArtifactDescription::from_toml_str(&t).map_err(|e| e.to_string())) {
                Ok(a) => artifacts.push((name, a)),
                Err(e) => { eprintln!("test: {}: {e}", path.display()); return 2; }
            }
        }
    }
    let mut check_opts = CheckOptions::default();
    check_opts.revision = git_revision(&dir);
    if let Some(dir) = &schemas {
        match schema_ids(std::path::Path::new(dir)) {
            Ok(ids) => check_opts.known_schemas = Some(ids),
            Err(e) => { eprintln!("test: {e}"); return 2; }
        }
    }
    let mut opts = Options::default();
    opts.classes = classes;
    opts.config = config;
    opts.against = against;
    opts.seed = seed;
    opts.keep = keep;
    opts.decisions = decisions;
    // Every node is built inside a runtime context of its own; the command itself needs none.
    let report = match faults::run(&units, &artifacts, &check_opts, &opts) {
        Ok(r) => r,
        Err(Refused::WireCheck(r)) => {
            let r = *r;
            eprintln!("test: wire-check refused the declaration; nothing ran");
            if format == "json" { println!("{}", r.render_json()) } else { print!("{}", r.render_text()) }
            return 1;
        }
        Err(Refused::Config { path, reason }) => {
            eprintln!("test: the configuration {}: {reason}", path.map(|p| p.display().to_string()).unwrap_or_else(|| "(defaults and the environment)".into()));
            return 2;
        }
    };
    if format == "json" {
        match serde_json::to_string_pretty(&report) {
            Ok(s) => println!("{s}"),
            Err(e) => { eprintln!("test: {e}"); return 2; }
        }
    } else {
        print!("{}", report.render());
    }
    report.exit_code()
}

/// The revision `wire-check` stamps on its document when none is given: `git rev-parse HEAD` in the units directory,
/// or none. `test` stamps the same, so its refusal prints the same report, word for word.
fn git_revision(dir: &str) -> Option<String> {
    std::process::Command::new("git")
        .args(["-C", dir, "rev-parse", "HEAD"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .filter(|s| !s.is_empty())
}

/// Guide 12's rule for a schema directory: each `.json` file's path relative to the directory, without the
/// extension — the same ids `wire-check --schemas` reads.
fn schema_ids(root: &std::path::Path) -> Result<std::collections::BTreeSet<String>, String> {
    fn walk(root: &std::path::Path, dir: &std::path::Path, out: &mut std::collections::BTreeSet<String>) -> Result<(), String> {
        for entry in std::fs::read_dir(dir).map_err(|e| format!("{}: {e}", dir.display()))? {
            let path = entry.map_err(|e| format!("{}: {e}", dir.display()))?.path();
            if path.is_dir() {
                walk(root, &path, out)?;
            } else if path.extension().is_some_and(|x| x == "json")
                && let Ok(rel) = path.strip_prefix(root)
            {
                out.insert(rel.with_extension("").components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect::<Vec<_>>().join("/"));
            }
        }
        Ok(())
    }
    let mut ids = std::collections::BTreeSet::new();
    walk(root, root, &mut ids)?;
    Ok(ids)
}

/// `mycelium rules [--format md|json]` — the rule catalogue this binary registers
/// (`mycelium::rules::RULES`), generated from the descriptors. The fleet's whole catalogue, with the
/// stem host's provisioning rules, is the checked-in `docs/reference/rule-catalogue.md`.
fn rules_cli(args: Vec<String>) -> i32 {
    use mycelium::rule::Catalogue;
    const USAGE: &str = "Usage: mycelium rules [--format md|json]";
    let mut format = "md".to_string();
    let mut it = args.into_iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--format" => match option_value(&mut it, "--format") { Ok(v) => format = v, Err(e) => { eprintln!("{e}\n{USAGE}"); return 2; } },
            "-h" | "--help" => { eprintln!("{USAGE}"); return 0; }
            _ => { eprintln!("{USAGE}"); return 2; }
        }
    }
    let (cat, external) = match Catalogue::gather_partial(&[mycelium::rules::RULES]) {
        Ok(c) => c,
        Err(errs) => { for e in errs { eprintln!("{e}"); } return 1; }
    };
    if !external.is_empty() {
        eprintln!("note: {} relation(s) name rules another crate registers (the stem host's provisioning rules); the fleet's whole catalogue is docs/reference/rule-catalogue.md", external.len());
    }
    match format.as_str() {
        "json" => println!("{}", cat.to_json()),
        "md" => print!("{}", cat.to_markdown()),
        other => { eprintln!("unknown format `{other}` (md|json)"); return 2; }
    }
    0
}

/// `mycelium explain <decisions.jsonl> [--catalogue <rule-catalogue.json>] [--target <t>]` — a
/// decision trace (a stem's `--trace-dir`, or a bundle's `decisions.jsonl`) rendered as what each
/// target went through: the round, the rule, how it ended and why, what it read and caused; with a
/// catalogue, each rule used summarised. Exits 2 when a file does not load.
///
/// `mycelium explain --correlation <id> <files…>` renders one run's records as one chain across evidence journals
/// and decision traces; `--closure <hash> <files…> [--fleet <n>]` the dependency closure of one record
/// (adopter-surface X4, `mycelium::closure`).
fn explain_cli(args: Vec<String>) -> i32 {
    const USAGE: &str = "Usage: mycelium explain <decisions.jsonl> [--catalogue <rule-catalogue.json>] [--target <target>] [--format text|json]
       mycelium explain --correlation <id> <evidence.log|decisions.jsonl>… [--format text|json]
       mycelium explain --closure <sha256 or a unique prefix of 8+> <evidence.log|decisions.jsonl>… [--fleet <nodes>] [--format text|json]";
    let (mut file, mut catalogue, mut target): (Option<String>, Option<String>, Option<String>) = (None, None, None);
    let mut json = false;
    let (mut correlation, mut closure, mut fleet): (Option<String>, Option<String>, Option<String>) = (None, None, None);
    let mut files: Vec<String> = Vec::new();
    let mut it = args.into_iter();
    while let Some(a) = it.next() {
        let slot = match a.as_str() {
            "--catalogue" => Some(&mut catalogue),
            "--target" => Some(&mut target),
            "--correlation" => Some(&mut correlation),
            "--closure" => Some(&mut closure),
            "--fleet" => Some(&mut fleet),
            _ => None,
        };
        if let Some(slot) = slot {
            match option_value(&mut it, &a) { Ok(v) => *slot = Some(v), Err(e) => { eprintln!("{e}\n{USAGE}"); return 2; } }
            continue;
        }
        match a.as_str() {
            "--format" => match option_value(&mut it, "--format").and_then(|v| parse_format(Some(v))) { Ok(j) => json = j, Err(e) => { eprintln!("{e}\n{USAGE}"); return 2; } },
            "-h" | "--help" => { eprintln!("{USAGE}"); return 0; }
            _ if correlation.is_some() || closure.is_some() => files.push(a),
            _ if file.is_none() => file = Some(a),
            _ => { eprintln!("{USAGE}"); return 2; }
        }
    }
    if correlation.is_some() || closure.is_some() {
        if (correlation.is_some() && closure.is_some()) || files.is_empty() || file.is_some() || catalogue.is_some() || target.is_some() {
            eprintln!("{USAGE}");
            return 2;
        }
        let fleet = match fleet.map(|f| f.parse::<usize>()) {
            None => None,
            Some(Ok(n)) if n > 0 => Some(n),
            Some(_) => { eprintln!("--fleet takes a positive count of nodes"); return 2; }
        };
        let paths: Vec<std::path::PathBuf> = files.iter().map(std::path::PathBuf::from).collect();
        let corpus = match mycelium::closure::Corpus::load(&paths) {
            Ok(c) => c,
            Err(e) => { eprintln!("{e}"); return 2; }
        };
        // A full hash, or the unique prefix `--correlation`'s chain prints (doc-coverage run 24, gap 1).
        match (correlation, closure) {
            (Some(id), _) if json => print_json(&corpus.chain_json(&id)),
            (Some(id), _) => print!("{}", corpus.chain(&id)),
            (_, Some(h)) if json => match corpus.closure_json_for(&h, fleet) {
                Ok(doc) => print_json(&doc),
                Err(e) => { eprintln!("--closure: {e}"); return 2; }
            },
            (_, Some(h)) => match corpus.closure_for(&h, fleet) {
                Ok(out) => print!("{out}"),
                Err(e) => { eprintln!("--closure: {e}"); return 2; }
            },
            _ => unreachable!(),
        }
        return 0;
    }
    let Some(file) = file else { eprintln!("{USAGE}"); return 2; };
    let jsonl = match std::fs::read_to_string(&file) {
        Ok(s) => s,
        Err(e) => { eprintln!("{file}: {e}"); return 2; }
    };
    let catalogue = match catalogue.map(std::fs::read_to_string) {
        None => None,
        Some(Ok(s)) => Some(s),
        Some(Err(e)) => { eprintln!("catalogue: {e}"); return 2; }
    };
    if json {
        let mut doc = mycelium::decision::explain_json(&jsonl, catalogue.as_deref(), target.as_deref());
        doc["file"] = serde_json::json!(file);
        print_json(&doc);
    } else {
        print!("{}", mycelium::decision::explain(&jsonl, catalogue.as_deref(), target.as_deref()));
    }
    0
}

/// `mycelium tls issue --ca-dir <dir> --node <ip:port> --out <dir> [--force]` — issue a node certificate off-node:
/// the CA (`ca-cert.pem` + `ca-key.pem`) stays in `--ca-dir` on this host; `<out>/<node>.cert.pem` and
/// `<out>/<node>.key.pem` go to the node, with `ca-cert.pem` (the certificate only), as `[tls]
/// cert_pem` / `key_pem`. Refuses to replace a node key it issued before unless `--force`. Exits 2 on usage or a
/// file that does not load.
///
/// `mycelium tls ca --out <dir>` — mint the fleet CA on the issuer's host (`ca-cert.pem` + `ca-key.pem`), the step
/// before the first `issue`; refused when `<dir>` already holds a CA, names a mint that was interrupted, and needs a
/// filesystem with hard links. Only `ca-cert.pem` ever goes to a node.
///
/// `mycelium tls commit --ca-dir <dir> --successor <dir>` — the fleet CA commits to its successor ([`tls_commit`]).
///
/// `mycelium tls pin <cert.pem>` — the hex SHA-256 of a certificate's `SubjectPublicKeyInfo`, read from its
/// structural position: the value a partner's federation client pins (`PartnerTrust::tls_spki_sha256`) for a
/// gateway that serves this certificate's key. An operator hands the partner this line, never the key
/// (adopter-surface Y8). Exits 2 on usage or a file that is not one PEM certificate.
///
/// `mycelium tls show <file or dir>` — what each certificate and key file is ([`tls_show`]).
///
/// Each takes `--format json` (identity-and-lifecycle N3): one document on stdout, schema `mycelium.tls/1`, naming the
/// files written and the SHA-256 of each certificate's `SubjectPublicKeyInfo` — **paths and fingerprints only**: no key
/// material, no certificate body. The warnings `tls_writable_by_others` gives go into the document's `warnings`
/// rather than to stderr; a refusal is on stderr with its exit code and no document.
fn tls_cli(args: Vec<String>) -> i32 {
    const USAGE: &str = "Usage: mycelium tls ca --out <dir> [--format text|json]\n       mycelium tls commit --ca-dir <dir> --successor <dir> [--format text|json]\n       mycelium tls issue --ca-dir <dir> --node <ip:port> --out <dir> [--force] [--format text|json]\n       mycelium tls issue --ca-dir <dir> --client <name> --issuer <issuer> --out <dir> [--force] [--format text|json]\n       mycelium tls issue --ca-dir <dir> --client <name> --consent --public-key <spki.pem> --grade <grade> --issuer <issuer> --out <dir> [--force] [--format text|json]\n         (--grade: what the enrolment told you about where the key lives; you vouch for it, and no node can check it)\n       mycelium tls pin <cert.pem> [--format text|json]\n       mycelium tls renew --ca-dir <dir> <cert.pem or directory> --out <dir> (--revocations <file> | --without-revocations) [--format text|json]\n       mycelium tls revoke --ca-dir <dir> --node <ip:port> (--key <64 hex digits> | --cert <cert.pem>) (--stolen-since <time> | --replaced-at <time>) [--reason <text>] [--yes] --out <file> [--format text|json]\n       mycelium tls show <file or directory> [--format text|json]";
    // `--format` is the one flag every subcommand takes; read it out first, so each keeps its own parsing.
    let mut json = false;
    let mut rest = Vec::with_capacity(args.len());
    let mut it = args.into_iter();
    while let Some(a) = it.next() {
        if a == "--format" {
            match option_value(&mut it, "--format").and_then(|v| parse_format(Some(v))) { Ok(j) => json = j, Err(e) => { eprintln!("{e}\n{USAGE}"); return 2; } }
        } else {
            rest.push(a);
        }
    }
    let mut it = rest.into_iter();
    match it.next().as_deref() {
        // `--help` anywhere in a `tls` command line is help, exit 0, as it is for every other subcommand (R26).
        Some("-h" | "--help") => { eprintln!("{USAGE}"); return 0; }
        Some("issue") => {}
        Some("pin") => return tls_pin(it.collect(), json),
        Some("show") => return tls_show(it.collect(), json),
        Some("ca") => return tls_ca(it.collect(), json),
        Some("commit") => return tls_commit(it.collect(), json),
        Some("revoke") => return tls_revoke(it.collect(), json),
        Some("renew") => return tls_renew(it.collect(), json),
        _ => { eprintln!("{USAGE}"); return 2; }
    }
    let (mut ca_dir, mut node, mut out): (Option<String>, Option<String>, Option<String>) = (None, None, None);
    let (mut client, mut issuer): (Option<String>, Option<String>) = (None, None);
    let (mut consent, mut public_key, mut grade): (bool, Option<String>, Option<String>) = (false, None, None);
    let mut force = false;
    while let Some(a) = it.next() {
        let slot = match a.as_str() {
            "--public-key" => Some(&mut public_key),
            "--grade" => Some(&mut grade),
            "--ca-dir" => Some(&mut ca_dir),
            "--node" => Some(&mut node),
            "--client" => Some(&mut client),
            "--issuer" => Some(&mut issuer),
            "--out" => Some(&mut out),
            _ => None,
        };
        if let Some(slot) = slot {
            match option_value(&mut it, &a) { Ok(v) => *slot = Some(v), Err(e) => { eprintln!("{e}\n{USAGE}"); return 2; } }
            continue;
        }
        match a.as_str() {
            "--force" => force = true,
            "--consent" => consent = true,
            "-h" | "--help" => { eprintln!("{USAGE}"); return 0; }
            _ => { eprintln!("{USAGE}"); return 2; }
        }
    }
    // Identity-and-lifecycle I1: a client certificate for a service's process — `--client` and `--issuer` instead of
    // `--node`, never both.
    // Identity-and-lifecycle I7: `--consent` issues a developer's consent certificate over a public key alone;
    // `--public-key` and `--grade` belong to it and are refused without it.
    if !consent && (public_key.is_some() || grade.is_some()) {
        eprintln!("--public-key and --grade are for --consent only\n{USAGE}");
        return 2;
    }
    // #800's review, finding 3: `--consent` belongs to `--client` alone. With `--node` (or with neither) it would be
    // ignored and a node certificate and key written — a mesh identity minted where a public key was meant.
    if consent && (node.is_some() || client.is_none()) {
        eprintln!("--consent, --public-key and --grade go with --client <name> --issuer <issuer>, never with --node\n{USAGE}");
        return 2;
    }
    match (&node, &client, &issuer) {
        (None, Some(name), Some(iss)) if consent => {
            let (Some(ca_dir), Some(out)) = (ca_dir, out) else { eprintln!("{USAGE}"); return 2; };
            let Some(public_key) = public_key else { eprintln!("--consent needs --public-key <spki.pem>: the developer's P-256 public key, as SPKI PEM"); return 2; };
            let Some(grade) = grade else {
                eprintln!(
                    "--consent needs --grade: what the enrolment told you about where the key lives — os_presence(macos, unbound), \
                     tty or recording. You vouch for it, and no node can check it"
                );
                return 2;
            };
            return tls_issue_consent(&ca_dir, iss, name, &public_key, &grade, &out, force, json);
        }
        (None, Some(name), Some(iss)) => {
            let (Some(ca_dir), Some(out)) = (ca_dir, out) else { eprintln!("{USAGE}"); return 2; };
            return tls_issue_client(&ca_dir, iss, name, &out, force, json);
        }
        (Some(_), None, None) => {}
        _ => { eprintln!("{USAGE}"); return 2; }
    }
    let (Some(ca_dir), Some(node), Some(out)) = (ca_dir, node, out) else { eprintln!("{USAGE}"); return 2; };
    #[cfg(feature = "tls")]
    {
        let node_id: mycelium::NodeId = match node.parse() { Ok(n) => n, Err(e) => { eprintln!("--node: {e}"); return 2; } };
        // A node key already issued is an identity in use: a partner may pin it, a node may run on it. Issuing over
        // it replaces both, so it takes `--force` (#695's review, finding 5; deprecations § 69).
        let existing = std::path::Path::new(&out).join(format!("{}.key.pem", node_id.as_str().replace([':', '.'], "_")));
        if existing.exists() && !force {
            eprintln!(
                "{} exists: issuing over it replaces this node's key, so a node running on it must restart, and every \
                 partner that pins its gateway must be given the new pin (`mycelium tls pin`); pass --force to issue anyway",
                existing.display()
            );
            return 2;
        }
        // The file is the last place many an operator has the old key's name, and it is written over.
        let replaced = mycelium::tls_show::show(&existing.with_file_name(format!("{}.cert.pem", node_id.as_str().replace([':', '.'], "_"))))
            .ok().and_then(|files| files.into_iter().find_map(|f| f.public_key));
        match mycelium::issue_node_cert(std::path::Path::new(&ca_dir), &node_id, std::path::Path::new(&out)) {
            Ok((cert, key)) => {
                let warnings = issue_warnings(std::path::Path::new(&ca_dir), std::path::Path::new(&out), &cert);
                if json {
                    let ca_cert = std::path::Path::new(&ca_dir).join("ca-cert.pem");
                    let mut doc = serde_json::json!({
                        "command": "issue", "kind": "node", "node": node_id.as_str(),
                        "cert": cert.display().to_string(), "key": key.display().to_string(),
                        "ca_cert": ca_cert.display().to_string(), "warnings": warnings,
                        "fleet_id": fleet_of(&ca_cert),
                    });
                    if let Some(old) = replaced {
                        doc["replaced_key"] = old.into();
                    }
                    return tls_json(doc, &[("spki_sha256", &cert), ("ca_spki_sha256", &ca_cert)]);
                }
                println!("issued {} and {}", cert.display(), key.display());
                if let Some(old) = replaced {
                    println!("it replaces the key {old}\nif that one was stolen: restart the node with the new files, then `mycelium identity revoke --key {old} --stolen-since <time>` at its gateway");
                }
                println!("fleet {}", fleet_of(&std::path::Path::new(&ca_dir).join("ca-cert.pem")).unwrap_or_default());
                println!("copy both to the node with {ca_dir}/ca-cert.pem (the certificate only — never ca-key.pem), and set [tls] cert_pem / key_pem");
                for said in warnings {
                    eprintln!("warning: {said}");
                }
                0
            }
            Err(e) => { eprintln!("{e}"); 2 }
        }
    }
    #[cfg(not(feature = "tls"))]
    {
        let _ = (ca_dir, node, out, force, json);
        eprintln!("mycelium tls issue needs a binary built with the `tls` feature");
        2
    }
}

/// What to warn of beside a certificate just issued to `cert`: a directory others may write to, and dates that look wrong.
#[cfg(feature = "tls")]
fn issue_warnings(ca_dir: &std::path::Path, out: &std::path::Path, cert: &std::path::Path) -> Vec<String> {
    let ends = std::fs::read_to_string(cert).ok().and_then(|pem| mycelium::tls_renew::ends_ms(&pem));
    [ca_dir, out].into_iter().flat_map(mycelium::tls_writable_by_others)
        .chain(ends.into_iter().flat_map(|ends| mycelium::tls_renew::doubts(ca_dir, ends)))
        .collect()
}

/// `mycelium tls issue --ca-dir <dir> --client <name> --issuer <issuer> --out <dir> [--force]` — issue a **client
/// certificate** (identity-and-lifecycle I1) for the gateway principal `token:{issuer}/{name}`, where `issuer` is the
/// fleet's `gateway_identity_issuer`. Writes `<out>/client-{issuer}-{name}.cert.pem` and `.key.pem`: the key goes to
/// the service's process (an environment variable or a file — an agent's shell inherits either), the certificate to
/// `POST /gateway/identity/client-cert`. Issuing again supersedes the earlier key, so replacing a key file takes
/// `--force`. Exits 2 on usage or a CA that does not load.
fn tls_issue_client(ca_dir: &str, issuer: &str, name: &str, out: &str, force: bool, json: bool) -> i32 {
    #[cfg(feature = "tls")]
    {
        if !mycelium::valid_client_segment(issuer) || !mycelium::valid_client_segment(name) {
            eprintln!("--issuer and --client are each 1-128 of A-Z a-z 0-9 - _ . (got {issuer:?} and {name:?})");
            return 2;
        }
        let existing = std::path::Path::new(out).join(format!("client-{issuer}-{name}.key.pem"));
        if existing.exists() && !force {
            eprintln!(
                "{} exists: issuing over it replaces this service's key, and once the new certificate is published the old \
                 key is superseded at every node; pass --force to issue anyway",
                existing.display()
            );
            return 2;
        }
        match mycelium::issue_client_cert(std::path::Path::new(ca_dir), issuer, name, std::path::Path::new(out)) {
            Ok((cert, key)) => {
                // The same directories `--node` checks: the CA's, and the one the key was written to (#767's review, L2).
                let warnings = issue_warnings(std::path::Path::new(ca_dir), std::path::Path::new(out), &cert);
                let about = std::path::Path::new(out).join(mycelium::client_file_name(issuer, name));
                let fleet = fleet_of(&std::path::Path::new(ca_dir).join("ca-cert.pem"));
                if json {
                    return tls_json(serde_json::json!({
                        "command": "issue", "kind": "client", "principal": format!("token:{issuer}/{name}"),
                        "issuer": issuer, "name": name,
                        "cert": cert.display().to_string(), "key": key.display().to_string(), "client_file": about.display().to_string(),
                        "fleet_id": fleet, "warnings": warnings,
                    }), &[("spki_sha256", &cert)]);
                }
                println!("issued {} and {}", cert.display(), key.display());
                println!("fleet {} (also in {}, which is public: give it to the service with its key)", fleet.unwrap_or_default(), about.display());
                println!("principal token:{issuer}/{name}: give the key to the service's process only, and publish the certificate with POST /gateway/identity/client-cert");
                for said in warnings {
                    eprintln!("warning: {said}");
                }
                0
            }
            Err(e) => { eprintln!("{e}"); 2 }
        }
    }
    #[cfg(not(feature = "tls"))]
    {
        let _ = (ca_dir, issuer, name, out, force, json);
        eprintln!("mycelium tls issue needs a binary built with the `tls` feature");
        2
    }
}

/// `mycelium tls issue --ca-dir <dir> --client <name> --consent --public-key <spki.pem> --grade <grade> --issuer
/// <issuer> --out <dir> [--force]` — issue a **consent certificate** (identity-and-lifecycle I7) for the principal
/// `consent:{issuer}/{name}`, over the developer's P-256 public key alone: writes `<out>/consent-{issuer}-{name}.cert.pem`,
/// the public `consent-{issuer}-{name}.json` that names the fleet the developer signs for, and **no key file**. `--grade` is the operator's statement of what the enrolment told it — `os_presence(macos,
/// unbound)`, `tty` or `recording`; `service` is refused, being no consent grade. Once published the new certificate
/// supersedes the consent principal's earlier key, so replacing an existing `.cert.pem` takes `--force`. Exits 2 on
/// usage, a refused key or grade, or a CA that does not load. **While the grade extension's OID is provisional, a
/// shipped binary refuses here** (the library's issuer refuses outside a test build).
#[allow(clippy::too_many_arguments)]
fn tls_issue_consent(ca_dir: &str, issuer: &str, name: &str, public_key: &str, grade: &str, out: &str, force: bool, json: bool) -> i32 {
    #[cfg(feature = "tls")]
    {
        if !mycelium::valid_client_segment(issuer) || !mycelium::valid_client_segment(name) {
            eprintln!("--issuer and --client are each 1-128 of A-Z a-z 0-9 - _ . (got {issuer:?} and {name:?})");
            return 2;
        }
        let Some(grade) = mycelium::ConsentGrade::parse(grade) else {
            let why = if grade == "service" { "service is the grade of a service's own key, never a consent grade" } else { "not a consent grade" };
            eprintln!("--grade {grade:?}: {why}; one of os_presence(macos, unbound), tty, recording (what the enrolment told you, which you vouch for)");
            return 2;
        };
        let existing = std::path::Path::new(out).join(format!("consent-{issuer}-{name}.cert.pem"));
        if existing.exists() && !force {
            eprintln!(
                "{} exists: once published, a new consent certificate supersedes this person's earlier consent key at every \
                 node; pass --force to issue anyway",
                existing.display()
            );
            return 2;
        }
        // The one file reader `tls` already uses (`read_cert_file`), so no new filesystem site.
        let spki = match read_cert_file(std::path::Path::new(public_key)) {
            Ok(s) => s,
            Err(e) => { eprintln!("--public-key {public_key}: {e}"); return 2; }
        };
        match mycelium::issue_consent_cert(std::path::Path::new(ca_dir), issuer, name, &spki, grade, std::path::Path::new(out)) {
            Ok(cert) => {
                let warnings = issue_warnings(std::path::Path::new(ca_dir), std::path::Path::new(out), &cert);
                let about = std::path::Path::new(out).join(mycelium::consent_file_name(issuer, name));
                let fleet = fleet_of(&std::path::Path::new(ca_dir).join("ca-cert.pem"));
                if json {
                    return tls_json(serde_json::json!({
                        "command": "issue", "kind": "consent", "principal": format!("consent:{issuer}/{name}"),
                        "issuer": issuer, "name": name, "grade": grade.as_str(), "grade_source": "operator",
                        "cert": cert.display().to_string(), "client_file": about.display().to_string(), "fleet_id": fleet, "warnings": warnings,
                    }), &[("spki_sha256", &cert)]);
                }
                println!("issued {} (no key file: the private key stays on the developer's device)", cert.display());
                println!(
                    "principal consent:{issuer}/{name}: the certificate states grade {grade} as what you were told at enrolment, and you vouch \
                     for it (no node can check it); copy it back to the developer, who publishes it with POST /gateway/identity/client-cert"
                );
                println!("fleet {} (also in {}, which is public: send it with the certificate, for the developer signs for that fleet)", fleet.unwrap_or_default(), about.display());
                for said in warnings {
                    eprintln!("warning: {said}");
                }
                0
            }
            Err(e) => { eprintln!("{e}"); 2 }
        }
    }
    #[cfg(not(feature = "tls"))]
    {
        let _ = (ca_dir, issuer, name, public_key, grade, out, force, json);
        eprintln!("mycelium tls issue needs a binary built with the `tls` feature");
        2
    }
}

fn tls_ca(args: Vec<String>, json: bool) -> i32 {
    const USAGE: &str = "Usage: mycelium tls ca --out <dir> [--format text|json]";
    let mut out = None;
    let mut it = args.into_iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "-h" | "--help" => { eprintln!("{USAGE}"); return 0; }
            "--out" if out.is_none() => match option_value(&mut it, "--out") { Ok(v) => out = Some(v), Err(e) => { eprintln!("{e}\n{USAGE}"); return 2; } },
            _ => { eprintln!("{USAGE}"); return 2; }
        }
    }
    let Some(dir) = out else { eprintln!("{USAGE}"); return 2; };
    let dir = dir.as_str();
    #[cfg(feature = "tls")]
    match mycelium::mint_ca(std::path::Path::new(dir)) {
        Ok(cert) => {
            let warnings = mycelium::tls_writable_by_others(std::path::Path::new(dir));
            if json {
                let key = std::path::Path::new(dir).join("ca-key.pem");
                return tls_json(serde_json::json!({
                    "command": "ca", "cert": cert.display().to_string(), "key": key.display().to_string(), "fleet_id": fleet_of(&cert), "warnings": warnings,
                }), &[("spki_sha256", &cert)]);
            }
            println!("minted the fleet CA: {} and {dir}/ca-key.pem", cert.display());
            println!("fleet {}", fleet_of(&cert).unwrap_or_default());
            println!("keep ca-key.pem on this host; a node gets ca-cert.pem only, with a certificate from `mycelium tls issue`");
            for said in warnings {
                eprintln!("warning: {said}");
            }
            0
        }
        Err(e) => { eprintln!("{e}"); 2 }
    }
    #[cfg(not(feature = "tls"))]
    {
        let _ = (dir, json);
        eprintln!("mycelium tls ca needs a binary built with the `tls` feature");
        2
    }
}

/// `mycelium tls commit --ca-dir <dir> --successor <dir>` — on the issuer's host, the fleet CA in `<ca-dir>` commits to
/// its successor (identity-and-lifecycle I2): a successor CA is minted into `<successor>` (the same fleet, the next
/// generation) and `<ca-dir>/ca-commit.pem` is written, signed with the **old** CA's key. An operator copies that one
/// file into each node's certificate directory; a node pins the first commitment it is given and refuses another, so a
/// CA commits once and a second run is refused. Neither CA key ever goes to a node. Exits 2 on usage or a refusal (a
/// refusal writes nothing). The successor carries `caGeneration` under the registered arc `1.3.6.1.4.1.67762.2.1`, so a
/// shipped build commits (`deprecations.md` §196).
fn tls_commit(args: Vec<String>, json: bool) -> i32 {
    const USAGE: &str = "Usage: mycelium tls commit --ca-dir <dir> --successor <dir> [--format text|json]";
    let (mut ca_dir, mut successor) = (None, None);
    let mut it = args.into_iter();
    while let Some(a) = it.next() {
        let slot = match a.as_str() {
            "-h" | "--help" => { eprintln!("{USAGE}"); return 0; }
            "--ca-dir" => &mut ca_dir,
            "--successor" => &mut successor,
            _ => { eprintln!("{USAGE}"); return 2; }
        };
        match option_value(&mut it, &a) { Ok(v) => *slot = Some(v), Err(e) => { eprintln!("{e}\n{USAGE}"); return 2; } }
    }
    let (Some(ca_dir), Some(successor)) = (ca_dir, successor) else {
        eprintln!("{USAGE}");
        return 2;
    };
    #[cfg(feature = "tls")]
    match mycelium::commit_successor(std::path::Path::new(&ca_dir), std::path::Path::new(&successor)) {
        Ok((commitment, cert)) => {
            let warnings = mycelium::tls_writable_by_others(std::path::Path::new(&successor));
            if json {
                return tls_json(serde_json::json!({
                    "command": "commit", "commitment": commitment.display().to_string(), "successor_cert": cert.display().to_string(),
                    "successor_key": std::path::Path::new(&successor).join("ca-key.pem").display().to_string(), "fleet_id": fleet_of(&cert), "warnings": warnings,
                }), &[("successor_spki_sha256", &cert)]);
            }
            println!("committed: {} names the successor CA in {successor}", commitment.display());
            println!("fleet {}: the successor has new keys and keeps the fleet's id", fleet_of(&cert).unwrap_or_default());
            println!("copy {} into each node's certificate directory (`[tls] auto_cert_dir`); a node pins the first commitment it is given", commitment.display());
            println!("keep both ca-key.pem files on this host; a CA commits once");
            for said in warnings {
                eprintln!("warning: {said}");
            }
            0
        }
        Err(e) => { eprintln!("{e}"); 2 }
    }
    #[cfg(not(feature = "tls"))]
    {
        let _ = (ca_dir, successor, json);
        eprintln!("mycelium tls commit needs a binary built with the `tls` feature");
        2
    }
}

fn tls_pin(args: Vec<String>, json: bool) -> i32 {
    const USAGE: &str = "Usage: mycelium tls pin <cert.pem> [--format text|json]";
    if args.iter().any(|a| a == "-h" || a == "--help") { eprintln!("{USAGE}"); return 0; }
    let [path] = args.as_slice() else { eprintln!("{USAGE}"); return 2; };
    #[cfg(feature = "tls")]
    {
        let pem = match read_cert_file(std::path::Path::new(path)) { Ok(p) => p, Err(e) => { eprintln!("{path}: {e}"); return 2; } };
        match pin_of_pem(&pem) {
            Ok(pin) if json => { print_json(&tls_doc(serde_json::json!({ "command": "pin", "cert": path, "spki_sha256": pin }))); 0 }
            Ok(pin) => { println!("{pin}"); 0 }
            Err(e) => { eprintln!("{path}: {e}"); 2 }
        }
    }
    #[cfg(not(feature = "tls"))]
    {
        let _ = (path, json);
        eprintln!("mycelium tls pin needs a binary built with the `tls` feature");
        2
    }
}

/// `mycelium tls renew` — certify keys again before their certificates end ([`mycelium::tls_renew`]): at the CA's directory, from
/// the certificates alone, one file or every certificate in a directory. The key and its first issue stay, so nothing is retired
/// and no key file moves. Exits 1 when a certificate was refused, or there was none.
fn tls_renew(args: Vec<String>, json: bool) -> i32 {
    const USAGE: &str = "Usage: mycelium tls renew --ca-dir <dir> <cert.pem or directory> --out <dir> (--revocations <file> | --without-revocations) [--format text|json]
  --revocations          what the fleet revoked and removed, from any gateway of the fleet:
                         mycelium identity revocations --records --format json --gateway <url> > ended.json
  --without-revocations  renew without looking, as where no node of the fleet runs to ask. A revoked key and a removed
                         member then get a certificate as well, which the fleet refuses all the same";
    let (mut ca_dir, mut out, mut ended, mut without, mut path) = (None, None, None, false, None);
    let mut it = args.into_iter();
    while let Some(a) = it.next() {
        let slot = match a.as_str() {
            "-h" | "--help" => { eprintln!("{USAGE}"); return 0; }
            "--without-revocations" => { without = true; continue; }
            "--ca-dir" => &mut ca_dir,
            "--out" => &mut out,
            "--revocations" => &mut ended,
            f if !f.starts_with("--") && path.is_none() => { path = Some(a); continue; }
            _ => { eprintln!("unknown argument `{a}` for `tls renew`\n{USAGE}"); return 2; }
        };
        match option_value(&mut it, &a) { Ok(v) => *slot = Some(v), Err(e) => { eprintln!("{e}\n{USAGE}"); return 2; } }
    }
    let (Some(ca_dir), Some(out), Some(path)) = (ca_dir, out, path) else { eprintln!("{USAGE}"); return 2; };
    if ended.is_some() == without {
        eprintln!("tls renew: this host cannot see which keys the fleet revoked. Give --revocations <file>, or say --without-revocations\n{USAGE}");
        return 2;
    }
    #[cfg(feature = "tls")]
    {
        use mycelium::tls_renew::{certificates, doubts, renew, Ended, Outcome};
        use mycelium_core::tls::utc;
        let (ca_dir, out) = (std::path::Path::new(&ca_dir), std::path::Path::new(&out));
        let ended = match ended.map(|f| Ended::read(std::path::Path::new(&f), ca_dir)).transpose() {
            Ok(e) => e.unwrap_or_default(),
            Err(e) => { eprintln!("--revocations {e}"); return 2; }
        };
        if !without { eprintln!("{}", ended.age(mycelium_core::sim_seam::wall_now_ms())); }
        if ended.unproven > 0 { eprintln!("warning: {} revocations in the file prove nothing under this CA and are passed over", ended.unproven); }
        if without {
            eprintln!("renewing without the fleet's list: a revoked key or a removed member among these gets a certificate too. The fleet refuses it all the same; take out what should be gone");
        }
        let files = match certificates(std::path::Path::new(&path)) { Ok(f) => f, Err(e) => { eprintln!("{path}: {e}"); return 2; } };
        if files.is_empty() { eprintln!("{path}: no certificate here to renew"); return 1; }
        let (mut listed, mut refused, mut written, mut doubted) = (Vec::new(), 0, 0, std::collections::BTreeSet::new());
        for file in &files {
            let from = file.display().to_string();
            match renew(ca_dir, file, out, &ended) {
                Outcome::Renewed { to, made } => {
                    written += 1;
                    doubted.extend(doubts(ca_dir, made.ends_ms));
                    if json {
                        listed.push(serde_json::json!({ "from": from, "outcome": "renewed", "names": made.name, "to": to.display().to_string(), "ended_ms": made.ended_ms, "ends_ms": made.ends_ms, "first_issued_ms": made.first_issued_ms }));
                    } else {
                        let was = if made.ended_ms <= mycelium_core::sim_seam::wall_now_ms() { "HAD ENDED" } else { "ends" };
                        println!("{}: {}, until {} (the one before {was} {})", to.display(), made.name, utc(made.ends_ms), utc(made.ended_ms));
                    }
                }
                Outcome::Kept { name, ends_ms } => {
                    if json { listed.push(serde_json::json!({ "from": from, "outcome": "kept", "names": name, "ends_ms": ends_ms })); }
                    else { println!("{from}: {name} ends {}, as late as a new one would: nothing written", utc(ends_ms)); }
                }
                Outcome::Refused(why) => {
                    refused += 1;
                    if json { listed.push(serde_json::json!({ "from": from, "outcome": "refused", "reason": why })); }
                    eprintln!("{from}: REFUSED: {why}");
                }
            }
        }
        if json { print_json(&tls_doc(serde_json::json!({ "command": "renew", "certificates": listed }))); }
        else if written > 0 { println!("put each file in the place of the old one: a running node takes it within a few minutes, and no key file changes. Keep the old files until every node has taken its new one"); }
        for said in doubted { eprintln!("warning: {said}"); }
        i32::from(refused > 0)
    }
    #[cfg(not(feature = "tls"))]
    {
        let _ = (ca_dir, out, path, json);
        eprintln!("mycelium tls renew needs a binary built with the `tls` feature");
        2
    }
}

/// `mycelium tls revoke` — end one of a node's keys, as the fleet's CA: at the CA's directory, offline. It writes a file that
/// proves itself and a line on the CA's issue list; `mycelium identity carry` hands the file to a member. For a key that its
/// own node cannot revoke: the one it signs with, one a thief uses, one the CA certified later or under a wrong date.
fn tls_revoke(args: Vec<String>, json: bool) -> i32 {
    const USAGE: &str = "Usage: mycelium tls revoke --ca-dir <dir> --node <ip:port> (--key <64 hex digits> | --cert <cert.pem>) (--stolen-since <time> | --replaced-at <time>) [--reason <text>] [--yes] --out <file> [--format text|json]
  --key           the key's id, as `mycelium tls show` and the CA's issue list have it, or its Ed25519 half, as `mycelium identity revocations` has it
  --cert          the node's certificate file, for a key that is not on the issue list
  --stolen-since  somebody else may have used it since; --replaced-at: nobody did, and it signs no more from then on
  <time>          UTC, as 2026-12-26T09:30Z
  --yes           do not ask, where the key is the newest on the CA's list for the node: the one it may sign with now";
    let (mut ca_dir, mut node, mut key, mut cert, mut yes) = (None, None, None, None, false);
    let (mut stolen, mut replaced, mut reason, mut out) = (None, None, None, None);
    let mut it = args.into_iter();
    while let Some(a) = it.next() {
        let slot = match a.as_str() {
            "-h" | "--help" => { eprintln!("{USAGE}"); return 0; }
            "--yes" => { yes = true; continue; }
            "--ca-dir" => &mut ca_dir,
            "--node" => &mut node,
            "--key" => &mut key,
            "--cert" => &mut cert,
            "--stolen-since" => &mut stolen,
            "--replaced-at" => &mut replaced,
            "--reason" => &mut reason,
            "--out" => &mut out,
            _ => { eprintln!("unknown argument `{a}` for `tls revoke`\n{USAGE}"); return 2; }
        };
        match option_value(&mut it, &a) { Ok(v) => *slot = Some(v), Err(e) => { eprintln!("{e}\n{USAGE}"); return 2; } }
    }
    #[cfg(feature = "tls")]
    {
        use mycelium::{cost_of_the_time::{parse_time, COST_OF_THE_TIME}, RevocationKind, RevokedKey};
        let (Some(ca_dir), Some(node), Some(out)) = (ca_dir, node, out) else { eprintln!("{USAGE}"); return 2; };
        let (kind, flag, time) = match (stolen, replaced) {
            (Some(t), None) => (RevocationKind::Stolen, "--stolen-since", t),
            (None, Some(t)) => (RevocationKind::Retired, "--replaced-at", t),
            _ => { eprintln!("tls revoke: give --stolen-since or --replaced-at, one of them; neither has a default.\n{COST_OF_THE_TIME}"); return 2; }
        };
        let since_ms = match parse_time(&time) { Ok(ms) => ms, Err(e) => { eprintln!("{flag}: {e}"); return 2; } };
        let node_id: mycelium::NodeId = match node.parse() { Ok(n) => n, Err(e) => { eprintln!("--node: {e}"); return 2; } };
        let text = match (&key, &cert) {
            (Some(k), None) => k.to_ascii_lowercase(),
            (None, Some(path)) => match read_cert_file(std::path::Path::new(path)) { Ok(t) => t, Err(e) => { eprintln!("{path}: {e}"); return 2; } },
            _ => { eprintln!("tls revoke: give --key or --cert, one of them\n{USAGE}"); return 2; }
        };
        let key = if key.is_some() { RevokedKey::Named(&text) } else { RevokedKey::Certificate(&text) };
        let out = std::path::Path::new(&out);
        if out.exists() { eprintln!("{} exists: give --out another name", out.display()); return 2; }
        // Before the CA notes anything: what it has revoked it never certifies again.
        let newest = newest_key(std::path::Path::new(&ca_dir), &node_id, &key);
        if let Some(first) = newest {
            eprintln!("THIS IS THE NEWEST KEY on the CA's list for {node_id}, certified {}. If the node signs with it, every member refuses the node once\n\
                       the revocation is carried in, until it starts with a new key. After `mycelium tls issue --force` the certificate file shows the new key: the one\n\
                       it replaced was printed then, and `mycelium identity revocations` lists it. The CA never certifies a revoked key again.", mycelium_core::tls::utc(first));
            if !yes {
                eprint!("Type `revoke` to end this key: ");
                let mut typed = String::new();
                if std::io::stdin().read_line(&mut typed).is_err() || typed.trim() != "revoke" {
                    eprintln!("\ntls revoke: nothing was changed (without a terminal, pass --yes)");
                    return 2;
                }
            }
        }
        let signed = match mycelium::revoke_node_key(std::path::Path::new(&ca_dir), &node_id, key, kind, since_ms, reason) {
            Ok(r) => r,
            Err(e) => { eprintln!("{e}"); return 2; }
        };
        let written = std::fs::OpenOptions::new().write(true).create_new(true).open(out)
            .and_then(|mut f| std::io::Write::write_all(&mut f, signed.to_pem().as_bytes()));
        if let Err(e) = written {
            eprintln!("{}: {e}. The revocation is on the CA's issue list, and is in force nowhere: run the command again", out.display());
            return 2;
        }
        // A time before the key was made is raised to that ([`mycelium::revoke_node_key`]).
        let (given_ms, since_ms) = (since_ms, mycelium_core::hlc::physical_ms(signed.revocation.cut_off));
        if since_ms > given_ms {
            eprintln!("the CA first certified this key {}, so it cannot have been stolen or replaced before: that is the time in the record, not {}",
                mycelium_core::tls::utc(since_ms), mycelium_core::tls::utc(given_ms));
        }
        let revoked: String = signed.revocation.revoked_key.iter().map(|b| format!("{b:02x}")).collect();
        if newest.is_none() {
            eprintln!("a newer key stands on the CA's list. If {node_id} has not been restarted with it yet, every member refuses the node from the moment this is carried in");
        }
        if json {
            print_json(&tls_doc(serde_json::json!({
                "command": "revoke", "node": node_id.as_str(), "revoked_key": revoked, "kind": kind.as_str(), "cut_off_ms": since_ms,
                "revocation": out.display().to_string(),
            })));
            return 0;
        }
        println!("{}: the fleet's CA ends key {revoked} of {node_id}, {} {}", out.display(),
            if kind == RevocationKind::Stolen { "stolen since" } else { "replaced at" }, mycelium_core::tls::utc(since_ms));
        println!("NOT IN FORCE YET: hand it to any member with `mycelium identity carry {} --gateway <url>`", out.display());
        0
    }
    #[cfg(not(feature = "tls"))]
    {
        let _ = (ca_dir, node, key, cert, stolen, replaced, reason, out, yes, json);
        eprintln!("mycelium tls revoke needs a binary built with the `tls` feature");
        2
    }
}

/// When the CA first certified `key`, where no key of `node` that stands is newer on its issue list: the one the node may sign with now. `None` for an older
/// one, and for one that is neither on the list nor a certificate, which the revocation itself refuses.
#[cfg(feature = "tls")]
fn newest_key(ca_dir: &std::path::Path, node: &mycelium::NodeId, key: &mycelium::RevokedKey<'_>) -> Option<u64> {
    use mycelium_core::tls::{issue_list, node_record, NodeRecord};
    let (list, name) = (issue_list::read(ca_dir).unwrap_or_default(), format!("node:{node}"));
    let first = match key {
        mycelium::RevokedKey::Named(text) => list.iter().find(|i| i.name == name && (i.key_id == *text || i.ed25519.as_deref() == Some(*text)))?.first_issued_ms,
        mycelium::RevokedKey::Certificate(text) => NodeRecord::parse(&node_record::from_pem(text).ok()?).ok()?.first_issued_ms,
    };
    // A newer one that is revoked itself is none the node signs with.
    let ended = |id: &str| list.iter().any(|i| i.key_id == id && i.revoked.is_some());
    let newer = list.iter().any(|i| i.name == name && i.first_issued_ms > first && !ended(&i.key_id));
    (!newer).then_some(first)
}

/// `mycelium tls show <file or dir>` — each certificate, CA and key file: what it is, its fleet, its key's id, when it
/// ends (`mycelium::tls_show`). A directory's `.pem` and `.key` files, by name, not the directories in it. A 2.x or a
/// damaged file is listed with the reason a node would refuse it. It writes nothing and prints no private key. Exit 0;
/// 1 when a file is one Mycelium 3.0 refuses; 2 on usage or a path that cannot be read.
fn tls_show(args: Vec<String>, json: bool) -> i32 {
    const USAGE: &str = "Usage: mycelium tls show <file or directory> [--format text|json]";
    if args.iter().any(|a| a == "-h" || a == "--help") { eprintln!("{USAGE}"); return 0; }
    let [path] = args.as_slice() else { eprintln!("{USAGE}"); return 2; };
    #[cfg(feature = "tls")]
    {
        let files = match mycelium::tls_show::show(std::path::Path::new(path)) { Ok(f) => f, Err(e) => { eprintln!("{path}: {e}"); return 2; } };
        let problem = mycelium::tls_show::problem(&files);
        if json {
            let mut doc = serde_json::json!({ "command": "show", "path": path, "files": files });
            if let Some(p) = &problem {
                doc["problem"] = p.as_str().into();
            }
            print_json(&tls_doc(doc));
        } else {
            for file in &files {
                print!("{}", file.render());
            }
            if let Some(p) = &problem {
                eprintln!("{path}: {p}");
            }
        }
        i32::from(problem.is_some() || files.iter().any(|f| f.refused.is_some()))
    }
    #[cfg(not(feature = "tls"))]
    {
        let _ = (path, json);
        eprintln!("mycelium tls show needs a binary built with the `tls` feature");
        2
    }
}

/// The id of the fleet the CA certificate at `path` names, as hex.
#[cfg(feature = "tls")]
fn fleet_of(path: &std::path::Path) -> Option<String> {
    let der = read_cert_file(path).and_then(|pem| der_of_pem(&pem)).ok()?;
    mycelium::fleet_profile(&der).ok().map(|p| p.fleet.to_string())
}

/// The pin of the one certificate in `pem`, as hex: its `SubjectPublicKeyInfo`'s SHA-256, read structurally. Refused:
/// no certificate or more than one, a file that also carries a private key (what is handed to a partner must hold
/// none), and a CA certificate — no gateway presents the CA's key, so its pin admits nothing (#695's review, finding 6).
#[cfg(feature = "tls")]
fn pin_of_pem(pem: &str) -> Result<String, String> {
    if pem.contains("PRIVATE KEY-----") {
        return Err("the file carries a private key: pin the certificate alone, and hand the partner only the pin".into());
    }
    let der = der_of_pem(pem)?;
    let pin = spki_hex(&der)?;
    if mycelium_core::tls::is_ca_certificate(&der).ok_or("the certificate's extensions could not be read")? {
        return Err("a CA certificate (basicConstraints cA): pin the gateway's own certificate, which the CA issued".into());
    }
    Ok(pin)
}

/// A certificate file's text: the one read `tls pin` and the `--format json` fingerprints make (outside every
/// recording — `docs/design/replay-nondeterminism-inventory.md` §2).
#[cfg(feature = "tls")]
fn read_cert_file(path: &std::path::Path) -> Result<String, String> {
    read_text(path).map_err(|e| e.to_string())
}

/// The one file reader `tls` and `dev consent` use.
#[cfg(feature = "tls")]
fn read_text(path: &std::path::Path) -> std::io::Result<String> {
    std::fs::read_to_string(path)
}

/// The DER of the one PEM certificate in `pem`.
#[cfg(feature = "tls")]
fn der_of_pem(pem: &str) -> Result<Vec<u8>, String> {
    let blocks: Vec<&str> = pem.split("-----BEGIN CERTIFICATE-----").skip(1).collect();
    let [block] = blocks.as_slice() else {
        return Err(format!("expected exactly one PEM certificate, found {}", blocks.len()));
    };
    let b64: String = block.split("-----END CERTIFICATE-----").next().unwrap_or("").split_whitespace().collect();
    base64::Engine::decode(&base64::engine::general_purpose::STANDARD, b64).map_err(|e| format!("the certificate is not base64: {e}"))
}

/// The hex SHA-256 of a DER certificate's `SubjectPublicKeyInfo`, read structurally — what `tls pin` prints.
#[cfg(feature = "tls")]
fn spki_hex(der: &[u8]) -> Result<String, String> {
    let pin = mycelium::federation::pinning::spki_sha256(der).ok_or("not an X.509 certificate this build can read")?;
    Ok(pin.iter().map(|b| format!("{b:02x}")).collect())
}

/// The schema id of every `mycelium tls … --format json` document (identity-and-lifecycle N3).
#[cfg(feature = "tls")]
const TLS_SCHEMA: &str = "mycelium.tls/1";

/// A `tls` document: `fields` with the schema id first.
#[cfg(feature = "tls")]
fn tls_doc(fields: serde_json::Value) -> serde_json::Value {
    let mut doc = serde_json::json!({ "schema": TLS_SCHEMA });
    if let (Some(d), serde_json::Value::Object(f)) = (doc.as_object_mut(), fields) {
        d.extend(f);
    }
    doc
}

/// Print a `tls` document after adding, for each `(field, certificate file)`, that certificate's SPKI SHA-256 — read
/// back from the file just written, so the fingerprint is of what is on disk. Exit 0, or 2 when a certificate cannot be
/// read (the files are written; the document is not printed).
#[cfg(feature = "tls")]
fn tls_json(fields: serde_json::Value, certs: &[(&str, &std::path::Path)]) -> i32 {
    let mut doc = tls_doc(fields);
    for (field, path) in certs {
        match read_cert_file(path).and_then(|p| der_of_pem(&p)).and_then(|d| spki_hex(&d)) {
            Ok(hex) => doc[*field] = serde_json::json!(hex),
            Err(e) => { eprintln!("{}: {e}", path.display()); return 2; }
        }
    }
    print_json(&doc);
    0
}

/// `mycelium dev consent …` — the developer's side of a consent decision (identity-and-lifecycle I7, PR 3a;
/// `mycelium::dev_consent` says who promises what):
///
/// - `key --issuer <issuer> --name <name> [--force]` creates a software P-256 consent key, `0600` in a `0700`
///   directory under the user's home (never the directory `dev` runs in; never a directory whose real path, links
///   resolved, has `.git` at or above it), and prints where its public half is and **the grade that describes it:
///   `tty`**. The private half is never printed.
/// - `enrol --issuer <issuer> --name <name> --cert <cert.pem> [--ca-dir <dir>] [--gateway <url>] [--token <bearer>]` takes the
///   certificate the fleet CA's holder issued over that public key, refuses one that names another principal, another
///   key or any grade but `tty`, or that has expired, keeps the certificate alone beside the key, and with `--gateway`
///   publishes it through the client-certificate door (`identity:write`).
/// - `approve --issuer <issuer> --name <name> [--gateway <url>] [--token <bearer>] [--ttl-secs <n>] <request>… | -`
///   takes request **ids** (from the command line, or one per line on a piped standard input with `-`), reads each
///   one's record from the gateway (`grant:read`), checks that its arguments hash to its digest, shows it at the
///   terminal (`/dev/tty`), and signs what is typed there after the prompt: `approve` signs an issue, `refuse` a
///   refusal, anything else signs nothing. The key and its certificate are read again before every prompt. The signed
///   decision goes to the gateway under the bearer (`grant:relay`). At most `QUEUE_BOUND` requests wait; one more is
///   answered `busy` — ids on the command line are all queued before the first prompt, so past the bound they are
///   `busy`. One JSON line per request on stdout (`mycelium.dev.consent/1`).
///
/// - `revoke --issuer <issuer> --name <name> [--gateway <url>] [--token <bearer>] <request>… | -` takes the same ids for
///   grants that were issued: it reads the signed grant from the node that issued it (`grant:read`), shows what it lets its holder
///   do, and signs only `revoke`, typed at the terminal. One that is not found, has ended or is revoked is said so, with no prompt.
///
/// Exit 0 when everything asked was done (for `approve` and `revoke`: everything signed and admitted by the gateway), 1 when
/// some request was not (busy, dismissed, unknown, refused by the gateway), 2 on usage or a refusal by name —
/// `consent_grade_oid_provisional` in every build that reads no consent certificate, before anything is touched.
fn dev_cli(args: Vec<String>) -> i32 {
    const USAGE: &str = "Usage: mycelium dev consent key --issuer <issuer> --name <name> [--force]\n       mycelium dev consent enrol --issuer <issuer> --name <name> --cert <cert.pem> [--ca-dir <dir>] [--gateway <url>] [--token <bearer>]\n       mycelium dev consent approve --issuer <issuer> --name <name> [--gateway <url>] [--token <bearer>] [--ttl-secs <n>] <request>... | -\n       mycelium dev consent revoke --issuer <issuer> --name <name> [--gateway <url>] [--token <bearer>] <request>... | -";
    // `--help` anywhere is help, exit 0 — in every build, including one without the features `dev consent` needs (R26).
    if args.iter().any(|a| a == "-h" || a == "--help") { eprintln!("{USAGE}"); return 0; }
    let mut it = args.into_iter();
    match (it.next().as_deref(), it.next()) {
        (Some("consent"), Some(verb)) => dev_consent_cli(&verb, it.collect(), USAGE),
        _ => { eprintln!("{USAGE}"); 2 }
    }
}

#[cfg(not(all(feature = "tls", feature = "gateway")))]
fn dev_consent_cli(_verb: &str, _args: Vec<String>, _usage: &str) -> i32 {
    eprintln!("dev consent keeps a certified key and talks to a gateway, which only a build with the `tls` and `gateway` features has");
    2
}

#[cfg(all(feature = "tls", feature = "gateway"))]
fn dev_consent_cli(verb: &str, args: Vec<String>, usage: &str) -> i32 {
    use mycelium::dev_consent as dc;
    let (mut issuer, mut name, mut cert, mut ca_dir, mut gateway, mut token) = (None, None, None, None::<String>, None::<String>, std::env::var("MYCELIUM_GATEWAY_TOKEN").ok());
    let (mut force, mut ttl_secs, mut requests, mut from_stdin) = (false, dc::DEFAULT_TTL_SECS, Vec::new(), false);
    let mut it = args.into_iter();
    while let Some(a) = it.next() {
        let mut value = |flag: &str| option_value(&mut it, flag).map_err(|e| { eprintln!("{e}\n{usage}"); 2 });
        match (verb, a.as_str()) {
            (_, "-h" | "--help") => { eprintln!("{usage}"); return 0; }
            (_, "--issuer") => match value("--issuer") { Ok(v) => issuer = Some(v), Err(c) => return c },
            (_, "--name") => match value("--name") { Ok(v) => name = Some(v), Err(c) => return c },
            ("key", "--force") => force = true,
            ("enrol", "--cert") => match value("--cert") { Ok(v) => cert = Some(v), Err(c) => return c },
            ("enrol", "--ca-dir") => match value("--ca-dir") { Ok(v) => ca_dir = Some(v), Err(c) => return c },
            ("enrol" | "approve" | "revoke", "--gateway") => match value("--gateway") { Ok(v) => gateway = Some(v), Err(c) => return c },
            ("enrol" | "approve" | "revoke", "--token") => match secret_value(&mut it, "--token") { Ok(v) => token = Some(v), Err(e) => { eprintln!("{e}\n{usage}"); return 2; } },
            ("approve", "--ttl-secs") => match value("--ttl-secs").map(|v| v.parse::<u64>()) {
                Ok(Ok(n)) if (1..=3_600).contains(&n) => ttl_secs = n,
                Ok(_) => { eprintln!("--ttl-secs is a number of seconds from 1 to 3600\n{usage}"); return 2; }
                Err(c) => return c,
            },
            ("approve" | "revoke", "-") => from_stdin = true,
            (_, flag) if flag.starts_with('-') => { eprintln!("unknown option `{flag}` for `dev consent {verb}`\n{usage}"); return 2; }
            ("approve" | "revoke", _) => requests.push(a),
            _ => { eprintln!("{usage}"); return 2; }
        }
    }
    if !matches!(verb, "key" | "enrol" | "approve" | "revoke") {
        eprintln!("{usage}");
        return 2;
    }
    let (Some(issuer), Some(name)) = (issuer, name) else { eprintln!("--issuer and --name are required\n{usage}"); return 2; };
    let refused = |r: &dyn std::fmt::Display, code: &str| { eprintln!("dev consent {verb}: refused ({code}): {r}"); 2 };
    // The process's environment names the home directory; nothing else is read from it but the bearer above.
    let store = match dc::Store::open(&|var| std::env::var(var).ok(), &issuer, &name) {
        Ok(s) => s,
        Err(r) => return refused(&r, r.code()),
    };
    match verb {
        "key" => match store.create_key(force) {
            Ok(key) => {
                let fingerprint: String = <sha2::Sha256 as sha2::Digest>::digest(key.point()).iter().map(|b| format!("{b:02x}")).collect();
                println!("created a software consent key for {}", store.principal());
                println!("  key         {} (mode 0600, yours; dev never prints it or sends it anywhere)", store.key_path().display());
                if cfg!(target_os = "macos") {
                    println!("              the mode is all dev checks: on macOS an ACL is not read. `ls -le` shows a `+` after the mode when one is present; `chmod -N` removes it");
                }
                println!("  public key  {}", store.public_key_path().display());
                println!("  fingerprint sha256:{fingerprint} (of the public point)");
                println!("This is a software key in a file: any process running as you can sign with it, with no terminal. The grade that describes it is `tty`.");
                println!("Send the public key to whoever holds the fleet CA's key, and ask them to run:");
                println!("  mycelium tls issue --client {name} --consent --public-key <the public key> --grade tty --issuer {issuer} --ca-dir <dir> --out <dir>");
                println!("Then, with the certificate and the .json file beside it: mycelium dev consent enrol --issuer {issuer} --name {name} --cert <the certificate>");
                if let Some(old) = store.old_key() {
                    println!("The key a 2.x release kept at {} is not used any more, and is left as it is.", old.display());
                }
                0
            }
            Err(r) => refused(&r, r.code()),
        },
        "enrol" => {
            let Some(cert) = cert else { eprintln!("--cert is required\n{usage}"); return 2; };
            // The one file reader `tls` already uses (`read_cert_file`), so no new filesystem site.
            let pem = match read_cert_file(std::path::Path::new(&cert)) {
                Ok(p) => p,
                Err(e) => { eprintln!("--cert {cert}: {e}"); return 2; }
            };
            // The fleet to sign for: from the CA certificate of a directory that is named, else from the file the issuer wrote
            // beside the certificate. Never from the gateway.
            let fleet = match ca_dir {
                Some(dir) => {
                    let ca = std::path::Path::new(&dir).join("ca-cert.pem");
                    let ca_der = read_cert_file(&ca).and_then(|pem| der_of_pem(&pem)).ok();
                    let Some((ca_der, fleet)) = ca_der.and_then(|der| mycelium::fleet_profile(&der).ok().map(|p| (der, p.fleet))) else {
                        eprintln!("--ca-dir {dir}: {} is not a fleet's CA certificate", ca.display());
                        return 2;
                    };
                    // Else dev would sign for this fleet under a certificate no node of it takes.
                    if !der_of_pem(&pem).is_ok_and(|der| mycelium::issued_by_ca(&ca_der, &der, mycelium_core::sim_seam::wall_now_ms())) {
                        eprintln!("--ca-dir {dir}: the CA there did not issue {cert}, or the certificate is not valid now. Name the directory of the CA that issued it");
                        return 2;
                    }
                    fleet
                }
                None => {
                    let file = std::path::Path::new(&cert).with_file_name(mycelium::consent_file_name(&issuer, &name));
                    match store.fleet_in(&file, read_text(&file)) {
                        Ok(fleet) => fleet,
                        Err(r) => return refused(&r, r.code()),
                    }
                }
            };
            let enrolment = match store.enrol(&pem, fleet) {
                Ok(e) => e,
                Err(r) => return refused(&r, r.code()),
            };
            println!("enrolled {}: the certificate names this key and the grade `{}`; kept at {}", enrolment.principal(), enrolment.grade(), store.cert_path().display());
            println!("it signs for the fleet {} (kept at {})", enrolment.fleet(), store.fleet_path().display());
            let Some(gateway) = gateway else {
                println!("not published: pass --gateway (and a bearer holding identity:write) to publish it through POST /gateway/identity/client-cert");
                return 0;
            };
            let published = dev_runtime().and_then(|rt| rt.block_on(async { dc::Gateway::new(&gateway, token).map_err(|r| r.to_string())?.publish(enrolment.cert_pem()).await }));
            match published {
                Ok((status, answer)) if (200..300).contains(&status) => { println!("published at {gateway}: {answer}"); 0 }
                Ok((status, answer)) => { eprintln!("dev consent enrol: {gateway} did not publish the certificate (HTTP {status}): {answer}"); 1 }
                Err(e) => { eprintln!("dev consent enrol: {e}"); 1 }
            }
        }
        _ => {
            if !requests.is_empty() && from_stdin {
                eprintln!("request ids come from the command line or from standard input (`-`), not both\n{usage}");
                return 2;
            }
            if requests.is_empty() && !from_stdin { eprintln!("name at least one request id, or `-` to read them from standard input\n{usage}"); return 2; }
            // `-` reads ids from standard input while the answers are read from the terminal: when standard input IS
            // the terminal the two read the same keyboard, and a typed answer is taken as an id (#813's review, F10).
            if from_stdin && std::io::IsTerminal::is_terminal(&std::io::stdin()) {
                eprintln!("dev consent {verb}: refused (requests_from_a_terminal): `-` reads request ids from standard input, and standard input is this terminal, where the answers are typed; pipe the ids in, or name them on the command line");
                return 2;
            }
            // Checked before anything is asked — and again before every prompt (`serve`): the key, its certificate,
            // and that the certificate still names this key.
            if let Err(r) = store.enrolment() {
                return refused(&r, r.code());
            }
            let gateway = match dc::Gateway::new(gateway.as_deref().unwrap_or("http://127.0.0.1:8300"), token) {
                Ok(g) => g,
                Err(r) => return refused(&r, r.code()),
            };
            let say = |request: &str, answer: &dc::Answer| println!("{}", answer.line(request));
            let (handle, queue) = dc::queue(dc::QUEUE_BOUND);
            let unqueued = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
            let offer = { let unqueued = std::sync::Arc::clone(&unqueued); move |handle: &dc::QueueHandle, request: &str| if handle.offer(request).is_err() {
                unqueued.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                println!("{}", dc::Answer::Busy.line(request));
            } };
            if from_stdin {
                // Ids arrive while a prompt is up: a reader thread offers each line and answers `busy` itself. A line
                // is bounded (`REQUEST_ID_MAX`): a longer one is no id, and is answered so.
                let unqueued = std::sync::Arc::clone(&unqueued);
                std::thread::spawn(move || {
                    let stdin = std::io::stdin();
                    let mut input = stdin.lock();
                    while let Some(line) = dc::read_request_id(&mut input) {
                        match line {
                            Ok(request) if request.is_empty() => {}
                            Ok(request) => offer(&handle, &request),
                            Err(start) => {
                                unqueued.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                                println!("{}", dc::Answer::IdTooLong.line(&start));
                            }
                        }
                    }
                });
            } else {
                // Every id on the command line is offered before the first prompt: past the bound they are `busy`.
                for request in &requests { offer(&handle, request); }
                drop(handle);
            }
            let asked = if verb == "revoke" { dc::Asked::Revocations } else { dc::Asked::Requests { ttl_secs } };
            let served = dev_runtime().map(|rt| rt.block_on(dc::serve(&gateway, &store, &mut dc::TtyApprover, queue, asked, &mut |r, a| say(r, a))));
            match served {
                Ok((_, not)) => i32::from(not + unqueued.load(std::sync::atomic::Ordering::Relaxed) > 0),
                Err(e) => { eprintln!("dev consent {verb}: {e}"); 2 }
            }
        }
    }
}

#[cfg(all(feature = "tls", feature = "gateway"))]
fn dev_runtime() -> Result<tokio::runtime::Runtime, String> {
    tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(|e| e.to_string())
}

/// `mycelium skills list | get <name> [--format text|json]` — the agent guide the binary serves
/// (identity-and-lifecycle N5, `mycelium::agent_guide`). `get` prints the guide's Markdown as embedded, with the
/// binary's release tag filled in; `--format json` prints one `mycelium.skills/1` document. An unknown name is
/// refused on stderr naming the guides there are, exit 2, with nothing on stdout.
fn skills_cli(args: Vec<String>) -> i32 {
    use mycelium::agent_guide::{get, get_json, list_json, SKILLS};
    const USAGE: &str = "Usage: mycelium skills list [--format text|json]\n       mycelium skills get <name> [--format text|json]\n\nAgent guides: Markdown this binary embeds for a coding agent. Not the prompt skills a node serves.";
    let (mut words, mut json) = (Vec::new(), false);
    let mut it = args.into_iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--format" => match option_value(&mut it, "--format").and_then(|v| parse_format(Some(v))) { Ok(j) => json = j, Err(e) => { eprintln!("{e}\n{USAGE}"); return 2; } },
            "-h" | "--help" => { eprintln!("{USAGE}"); return 0; }
            flag if flag.starts_with('-') => { eprintln!("{USAGE}"); return 2; }
            _ => words.push(a),
        }
    }
    let names = || SKILLS.iter().map(|s| s.name).collect::<Vec<_>>().join(", ");
    match words.iter().map(String::as_str).collect::<Vec<_>>().as_slice() {
        ["list"] if json => print_json(&list_json()),
        ["list"] => SKILLS.iter().for_each(|s| println!("{}  {}", s.name, s.about)),
        ["get", name] => match get(name) {
            Some(skill) if json => print_json(&get_json(skill)),
            Some(skill) => print!("{}", skill.text()),
            None => { eprintln!("no guide named `{name}`; this binary serves: {}", names()); return 2; }
        },
        _ => { eprintln!("{USAGE}"); return 2; }
    }
    0
}

fn print_usage() {
    eprintln!(
        "Usage: mycelium [OPTIONS]\n       mycelium init <dir> [--template <name>] | --list\n       mycelium declare [project-dir] [--gateway <url>] [--token <bearer>] [--watch] [--format text|json]\n       mycelium doctor [config.toml] [--units <dir>] [--format text|json]\n       mycelium wire-check <units-dir> [--library <dir>] [--schemas <dir>] [--format text|json|dot] [--strict-deployed] [--no-authority]\n       mycelium rules [--format md|json]\n       mycelium effects new <ledger>\n       mycelium effects import <2.x ledger> <new ledger> [--dry-run]\n       mycelium test --faults [<class>,…] <units-dir> [--config <node.toml>] [--against <units-dir>] [--format text|json]\n       mycelium explain <decisions.jsonl> [--catalogue <rule-catalogue.json>] [--target <target>] [--format text|json]\n       mycelium explain --correlation <id> <files…> | --closure <sha256> <files…> [--fleet <n>] [--format text|json]\n       mycelium tls ca --out <dir> | issue --ca-dir <dir> (--node <ip:port> | --client <name> --issuer <issuer> [--consent --public-key <spki.pem> --grade <grade>]) --out <dir> [--force] | pin <cert.pem> | renew --ca-dir <dir> <cert.pem or dir> --out <dir> --revocations <file> | revoke --ca-dir <dir> --node <ip:port> --key <hex> --stolen-since <time> --out <file> | show <file or dir>  [--format text|json]\n       mycelium identity revocations [--node <ip:port>] | revoke --key <hex> --stolen-since <time> | carry <file>  [--gateway <url>] [--token <bearer>] [--format text|json]\n       mycelium audit verify <file> --ca <ca-cert.pem>… | evidence [--node <ip:port>] [--out <file>] | note | branch --seq <n> --hash <hex> --reason <text>  [--gateway <url>] [--token <bearer>] [--format text|json]  (the `compliance` feature)\n       mycelium authority keygen | remove-member | capability-policy | sign-again | show <file> | carry <file>  (who may remove a member, or say who provides a capability)\n       mycelium skills list | get <name> [--format text|json]  (agent guides)\n       mycelium dev consent key | enrol --cert <cert.pem> | approve <request>… | revoke <request>…  --issuer <issuer> --name <name>  (a developer's consent key)\n\
         \n\
         Options:\n\
         -c, --config <file>      Load configuration from a TOML file\n\
         -p, --port <port>        Bind port (default: 8080)\n\
             --host <ip>          Bind IP address (default: 127.0.0.1)\n\
         -r, --peers <list>       Comma-separated bootstrap peers (IP:port,...)\n\
         -i, --interactive        Start an interactive REPL\n\
         -V, --version            Print `mycelium <version>` and exit\n\
         -h, --help               Show this message\n\
         \n\
         Profiles (the config's `profile`, or GOSSIP_PROFILE): `dev` is the default and requires nothing,\n\
         loudly; `secure-single-domain` refuses to start unless every guarantee it requires resolves on\n\
         this node, naming each unmet one; `secure-multi-domain` adds the federation family (`fed.*`). The report: GET /gateway/guarantees, and one log block at\n\
         start. Catalogue: docs/reference/guarantee-catalogue.md"
    );
}

async fn run_interactive(agent: Arc<GossipAgent>) -> Result<(), GossipError> {
    use tokio::io::{AsyncBufReadExt, BufReader};

    println!("Interactive mode. Commands:");
    println!("  set <key> <value>   store and gossip a value");
    println!("  get <key>           retrieve a local value");
    println!("  delete <key>        remove and gossip a tombstone");
    println!("  stats               show protocol state");
    println!("  exit                shut down");

    let mut lines = BufReader::new(tokio::io::stdin()).lines();

    loop {
        print!("> ");
        std::io::Write::flush(&mut std::io::stdout()).map_err(GossipError::Io)?;

        let line = match lines.next_line().await.map_err(GossipError::Io)? {
            Some(l) => l,
            None    => break,
        };

        let mut parts = line.split_whitespace();
        let cmd = match parts.next() {
            Some(c) => c,
            None => continue,
        };

        match cmd.to_lowercase().as_str() {
            "set" => {
                let key = match parts.next() {
                    Some(k) => k,
                    None => { println!("Usage: set <key> <value>"); continue; }
                };
                let value = parts.collect::<Vec<_>>().join(" ");
                if agent.kv().set(key, value.into_bytes()) {
                    println!("Stored and queued for gossip.");
                } else {
                    println!("Stored locally (gossip channel full or not running).");
                }
            }
            "get" => {
                let key = match parts.next() {
                    Some(k) => k,
                    None => { println!("Usage: get <key>"); continue; }
                };
                match agent.kv().get(key) {
                    Some(v) => println!("{}", String::from_utf8_lossy(&v)),
                    None    => println!("(not found)"),
                }
            }
            "delete" => {
                let key = match parts.next() {
                    Some(k) => k,
                    None => { println!("Usage: delete <key>"); continue; }
                };
                if agent.kv().delete(key) {
                    println!("Deleted and tombstone queued for gossip.");
                } else {
                    println!("Deleted locally (gossip channel full or not running).");
                }
            }
            "stats" => {
                let s = agent.system_stats();
                println!("Peers        : {}", s.peers);
                println!("Entries      : {}", s.store_entries);
                println!("Conns        : {}", s.cached_connections);
                println!("Dead shards  : {}", s.dead_shards);
                println!("GC alive     : {}", s.gc_alive);
                println!("Monitor alive: {}", s.health_monitor_alive);
                println!("Intern pool  : {}", s.intern_pool_size);
                println!("Task count   : {}", s.task_count);
                let depths: Vec<String> = s.gossip_shard_queue_depths
                    .iter()
                    .enumerate()
                    .map(|(i, d)| format!("[{}]={}", i, d))
                    .collect();
                println!("Shard queues : {}", depths.join(" "));
            }
            "exit" => break,
            "" => {}
            _ => println!("Unknown command. Try: set, get, delete, stats, exit"),
        }
    }

    Ok(())
}

/// The recorded run. Off in every shipped build: the seams route through the kernel only under
/// `sim`, and this module exists only then.
#[cfg(feature = "sim")]
mod record {
    use super::*;
    use mycelium::sim_seam::{install, take, SimContext};
    use mycelium_sim::{Bundle, Kernel, Sources};

    /// Install the seams for this node, run it to shutdown on a **current-thread** runtime (the
    /// kernel is per thread; a multi-thread runtime would record a fraction of the choices), then
    /// write the bundle. The bundle has **no witness**: it reproduces the run's timing, and whoever
    /// debugs it adds the assertion that failed (`Bundle::witnessed_by`) before trusting a replay.
    pub(super) fn run_recorded(config: GossipConfig, dir: std::path::PathBuf) -> Result<(), Box<dyn Error>> {
        let seed: u64 = std::env::var("GOSSIP_RECORD_SEED").ok().and_then(|s| s.parse().ok()).unwrap_or(0x5eed);
        // Through the seam, read *before* `install` so it is the real wall clock: the recording's
        // `Sources` are seeded from it, and every later read is routed and recorded.
        let wall_ms = mycelium::sim_seam::wall_now_ms();
        let node = format!("{}:{}", config.bind_address, config.bind_port);
        install(SimContext {
            kernel:  Kernel::recording(),
            sources: Sources::seeded(seed, wall_ms),
            node,
            offsets: Default::default(),
        });
        tracing::info!(dir = %dir.display(), seed, "recording this run into a replay bundle (current-thread runtime)");

        let sink = Arc::new(mycelium::decision::DecisionSink::default());
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
        let outcome = rt.block_on(run(config, Some(Arc::clone(&sink))));
        drop(rt);

        match take() {
            Some(ctx) => {
                let coverage = mycelium::rule::Catalogue::gather_partial(&[mycelium::rules::RULES])
                    .map(|(cat, _)| mycelium::decision::coverage_manifest(&cat.rules))
                    .unwrap_or_else(|_| "{}".into());
                Bundle::new(ctx.kernel.trace().clone())
                    .with_attachment(mycelium_sim::bundle::DECISION_ATTACHMENT, sink.to_jsonl().into_bytes())
                    .with_attachment(mycelium_sim::bundle::COVERAGE_MANIFEST, coverage.into_bytes())
                    .with_attachment("decisions.stats.json", sink.stats_json().into_bytes())
                    // It holds what the node held.
                    .write_with(&dir, &mycelium::owner_only::write)
                    .map_err(|e| format!("writing the bundle: {e:?}"))?;
                tracing::info!(dir = %dir.display(), "bundle written — add a witness before you trust a replay");
            }
            None => tracing::warn!("no recording context to write"),
        }
        outcome
    }
}


/// `mycelium --version`: `mycelium <crate version>`, one line, so a script can compare it to a tag.
fn version_line() -> String {
    format!("mycelium {}", env!("CARGO_PKG_VERSION"))
}

/// Adopter-surface Y8: the issuer host's three steps — a CA, a node certificate, the pin a partner is handed.
#[cfg(all(test, feature = "tls"))]
mod tls_cli_tests {
    use super::*;

    fn scratch(name: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("mycelium-tls-cli-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    /// Identity-and-lifecycle I2 (PR 2b), decision (e), since the registered PEN arc (2026-11-24): **`tls commit`, in
    /// the binary as it ships, commits** — the successor's directory and the old CA's `ca-commit.pem` are written, and
    /// the successor carries the `caGeneration` extension under `1.3.6.1.4.1.67762.2.1` (generation 1), never the
    /// retired documentation-PEN arc; a second commit, and a usage error, are exit 2. Built with and without the
    /// test-only `provisional-ca-generation` alike: the gate is open in both. Seen failing first with
    /// `CA_GENERATION_OID_IS_PROVISIONAL = true` planted back (refused, exit 2, nothing written).
    #[test]
    fn tls_commit_in_the_binary_as_it_ships_commits_under_the_registered_arc() {
        use rustls::pki_types::{pem::PemObject, CertificateDer};
        let (ca, successor) = (scratch("commit-ca"), scratch("commit-successor"));
        assert_eq!(tls_ca(vec!["--out".into(), ca.display().to_string()], false), 0);
        let args = |ca: &std::path::Path, s: &std::path::Path| vec!["--ca-dir".to_string(), ca.display().to_string(), "--successor".to_string(), s.display().to_string()];
        assert_eq!(tls_commit(args(&ca, &successor), false), 0, "committed");
        assert!(successor.join("ca-cert.pem").exists(), "the successor CA");
        assert!(ca.join("ca-commit.pem").exists(), "the commitment");
        let der = CertificateDer::from_pem_file(successor.join("ca-cert.pem")).unwrap();
        assert_eq!(mycelium_core::tls::ca_generation(der.as_ref()), Ok(1), "generation 1");
        let has = |oid: &[u8]| der.as_ref().windows(oid.len()).any(|w| w == oid);
        // `06 0A` + the arcs' DER: 1.3.6.1.4.1.67762.2.1, and the retired 1.3.6.1.4.1.32473.2.1.
        assert!(has(&[0x06, 0x0A, 0x2B, 0x06, 0x01, 0x04, 0x01, 0x84, 0x91, 0x32, 0x02, 0x01]), "the registered arc");
        assert!(!has(&[0x06, 0x0A, 0x2B, 0x06, 0x01, 0x04, 0x01, 0x81, 0xFD, 0x59, 0x02, 0x01]), "WRITTEN: the retired arc");
        let again = scratch("commit-successor-2");
        assert_eq!(tls_commit(args(&ca, &again), false), 2, "a CA commits once");
        assert!(!again.exists(), "no second successor");
        assert_eq!(tls_commit(vec!["--ca-dir".into(), ca.display().to_string()], false), 2, "usage: no successor");
        assert_eq!(tls_commit(vec!["--successor".into()], false), 2, "usage: a flag without its value");
        let _ = (std::fs::remove_dir_all(&ca), std::fs::remove_dir_all(&successor));
    }

    /// `tls ca` mints a CA `tls issue` can sign with, and refuses a second over it; `tls pin` of the issued
    /// certificate is the pin a partner's client must hold for a gateway serving that node's key — the value
    /// `ed25519_spki_sha256` computes from the key alone, so the line an operator hands over is the one that admits.
    #[test]
    fn ca_issue_and_pin_are_the_issuers_three_steps() {
        let (ca, out) = (scratch("ca"), scratch("out"));
        assert_eq!(tls_ca(vec!["--out".into(), ca.display().to_string()], false), 0);
        assert!(ca.join("ca-cert.pem").exists() && ca.join("ca-key.pem").exists());
        assert_eq!(tls_ca(vec!["--out".into(), ca.display().to_string()], false), 2, "a second CA over the first is refused");
        assert_eq!(tls_ca(vec!["--out".into()], false), 2, "usage");
        let node: mycelium::NodeId = "127.0.0.1:7961".parse().expect("node id");
        let (cert, key) = mycelium::issue_node_cert(&ca, &node, &out).expect("issued from the minted CA");
        let pin = pin_of_pem(&std::fs::read_to_string(&cert).expect("cert")).expect("a pin");
        let file = mycelium_core::tls::key_file::PairKey::parse(&std::fs::read(&key).expect("key")).expect("a node's key file");
        let from_key = mycelium::federation::pinning::ed25519_spki_sha256(&file.ed25519().verifying_key().to_bytes());
        assert_eq!(pin, from_key.iter().map(|b| format!("{b:02x}")).collect::<String>(), "the pin is the node key's");
        assert_eq!(tls_pin(vec![cert.display().to_string()], false), 0);
        assert!(pin_of_pem("").is_err() && pin_of_pem(&format!("{0}{0}", std::fs::read_to_string(&cert).unwrap())).is_err(),
            "no certificate, or two, is refused");
        // A CA certificate pins no gateway, and a bundle with a key is not something to hand a partner. Seen failing
        // first: both printed a pin.
        let ca_pem = std::fs::read_to_string(ca.join("ca-cert.pem")).unwrap();
        assert!(pin_of_pem(&ca_pem).unwrap_err().contains("CA certificate"), "the CA's certificate is refused");
        let bundle = format!("{}{}", std::fs::read_to_string(&cert).unwrap(), std::fs::read_to_string(&key).unwrap());
        assert!(pin_of_pem(&bundle).unwrap_err().contains("private key"), "a bundle with its key is refused");
        let _ = (std::fs::remove_dir_all(&ca), std::fs::remove_dir_all(&out));
    }

    /// `tls issue` over a node's existing key is refused unless `--force`: the key is an identity in use, and a pin a
    /// partner holds stops matching once it is replaced. With `--force` it is replaced and the pin changes. Seen
    /// failing first: the second issue replaced the key silently (exit 0).
    #[test]
    fn issuing_over_an_existing_node_key_needs_force() {
        let (ca, out) = (scratch("reissue-ca"), scratch("reissue-out"));
        assert_eq!(tls_ca(vec!["--out".into(), ca.display().to_string()], false), 0);
        let issue = |extra: &[&str]| {
            let mut a: Vec<String> = ["issue", "--ca-dir", &ca.display().to_string(), "--node", "127.0.0.1:7962", "--out", &out.display().to_string()]
                .iter().map(|s| s.to_string()).collect();
            a.extend(extra.iter().map(|s| s.to_string()));
            tls_cli(a)
        };
        let cert = out.join("127_0_0_1_7962.cert.pem");
        assert_eq!(issue(&[]), 0);
        let before = pin_of_pem(&std::fs::read_to_string(&cert).unwrap()).unwrap();
        assert_eq!(issue(&[]), 2, "a second issue over the key is refused");
        assert_eq!(pin_of_pem(&std::fs::read_to_string(&cert).unwrap()).unwrap(), before, "and changes nothing");
        assert_eq!(issue(&["--force"]), 0);
        assert_ne!(pin_of_pem(&std::fs::read_to_string(&cert).unwrap()).unwrap(), before, "--force replaces the key, and the pin with it");
        let _ = (std::fs::remove_dir_all(&ca), std::fs::remove_dir_all(&out));
    }

    /// **I7 exit 1, the consent issue flow at the CLI.** `tls issue --client <name> --consent --public-key <spki.pem>
    /// --grade <grade>` issues `consent-{issuer}-{name}.cert.pem` over the public key alone and writes no key file; it
    /// refuses a missing `--grade` or `--public-key`, a grade of `service` or outside the set, a non-P-256 SPKI, raw
    /// X9.63, `--public-key`/`--grade` without `--consent`, and an existing `.cert.pem` without `--force` (which then
    /// replaces it). Seen failing first with the `--force` guard keyed on a key file (the second issue replaced the
    /// certificate silently, exit 0).
    /// **`--consent` goes with `--client` alone** (#800's review, finding 3). `tls issue --node … --consent --public-key
    /// --grade`, and `--consent` with neither `--node` nor `--client`, are refused before anything is written; the
    /// plant, the same `--node` issue without the consent flags, writes its node certificate. Seen failing first: the
    /// `--node` arm ignored the three flags and wrote a node certificate and key, exit 0.
    #[test]
    fn consent_flags_are_refused_outside_client_before_anything_is_written() {
        let (ca, out, keys) = (scratch("consent-node-ca"), scratch("consent-node-out"), scratch("consent-node-keys"));
        assert_eq!(tls_ca(vec!["--out".into(), ca.display().to_string()], false), 0);
        std::fs::create_dir_all(&keys).unwrap();
        let pem = keys.join("pub.pem");
        let kp = rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).unwrap();
        std::fs::write(&pem, kp.public_key_pem()).unwrap();
        let run = |extra: &[&str]| {
            let mut a: Vec<String> = ["issue", "--ca-dir", &ca.display().to_string(), "--out", &out.display().to_string()].iter().map(|s| s.to_string()).collect();
            a.extend(extra.iter().map(|s| s.to_string()));
            tls_cli(a)
        };
        let consent = ["--consent", "--public-key", &pem.display().to_string(), "--grade", "tty"].map(str::to_string);
        let consent: Vec<&str> = consent.iter().map(String::as_str).collect();
        let mut with_node = vec!["--node", "127.0.0.1:7963"];
        with_node.extend(&consent);
        assert_eq!(run(&with_node), 2, "--consent with --node");
        assert!(!out.exists(), "WRITTEN: --consent with --node issued into --out");
        let mut alone = vec!["--issuer", "fleet"];
        alone.extend(&consent);
        assert_eq!(run(&alone), 2, "--consent with neither --node nor --client");
        assert!(!out.exists(), "WRITTEN: --consent alone");
        assert_eq!(run(&["--node", "127.0.0.1:7963"]), 0, "plant: the node issue itself");
        assert!(out.join("127_0_0_1_7963.cert.pem").exists());
        let _ = (std::fs::remove_dir_all(&ca), std::fs::remove_dir_all(&out), std::fs::remove_dir_all(&keys));
    }

    #[test]
    fn the_consent_issue_flow_refuses_by_name_and_needs_force_over_an_existing_certificate() {
        let (ca, out, keys) = (scratch("consent-ca"), scratch("consent-out"), scratch("consent-keys"));
        assert_eq!(tls_ca(vec!["--out".into(), ca.display().to_string()], false), 0);
        std::fs::create_dir_all(&keys).unwrap();
        let write = |name: &str, body: String| {
            let p = keys.join(name);
            std::fs::write(&p, body).unwrap();
            p.display().to_string()
        };
        let p256 = || {
            let kp = rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).unwrap();
            let point: [u8; 65] = kp.public_key_raw().try_into().unwrap();
            point
        };
        let point = p256();
        let good = write("good.pem", mycelium::p256_spki_pem(&point));
        let ed = write("ed.pem", {
            let mut der = vec![0x30, 0x2A, 0x30, 0x05, 0x06, 0x03, 0x2B, 0x65, 0x70, 0x03, 0x21, 0x00];
            der.extend([9u8; 32]);
            format!("-----BEGIN PUBLIC KEY-----\n{}\n-----END PUBLIC KEY-----\n", base64::Engine::encode(&base64::engine::general_purpose::STANDARD, der))
        });
        let raw = write("raw.x963", point.iter().map(|b| format!("{b:02x}")).collect());
        let issue = |extra: &[&str]| {
            let mut a: Vec<String> = ["issue", "--ca-dir", &ca.display().to_string(), "--client", "richard", "--issuer", "fleet", "--out", &out.display().to_string()]
                .iter().map(|s| s.to_string()).collect();
            a.extend(extra.iter().map(|s| s.to_string()));
            tls_cli(a)
        };
        let cert = out.join("consent-fleet-richard.cert.pem");
        assert_eq!(issue(&["--consent", "--public-key", &good]), 2, "a missing --grade");
        assert_eq!(issue(&["--consent", "--grade", "tty"]), 2, "a missing --public-key");
        assert_eq!(issue(&["--consent", "--public-key", &good, "--grade", "service"]), 2, "service is no consent grade");
        assert_eq!(issue(&["--consent", "--public-key", &good, "--grade", "os_presence(macos)"]), 2, "a grade outside the set");
        assert_eq!(issue(&["--consent", "--public-key", &ed, "--grade", "tty"]), 2, "an Ed25519 SPKI");
        assert_eq!(issue(&["--consent", "--public-key", &raw, "--grade", "tty"]), 2, "raw X9.63");
        assert_eq!(issue(&["--public-key", &good, "--grade", "tty"]), 2, "--public-key and --grade without --consent");

        assert!(!cert.exists(), "no refusal wrote a certificate");
        assert_eq!(issue(&["--consent", "--public-key", &good, "--grade", "os_presence(macos, unbound)"]), 0);
        let mut written: Vec<_> = std::fs::read_dir(&out).unwrap().flatten().map(|e| e.file_name().into_string().unwrap()).collect();
        written.sort();
        assert_eq!(written, ["consent-fleet-richard.cert.pem", "consent-fleet-richard.json"], "the certificate, the public file that names the fleet, and no key file");
        let before = std::fs::read_to_string(&cert).unwrap();
        let id = mycelium::consent_identity(&der_of_pem(&before).unwrap()).unwrap();
        assert_eq!((id.principal(), id.point, id.grade), ("consent:fleet/richard".to_string(), point, mycelium::ConsentGrade::OsPresenceMacosUnbound));
        let other = write("other.pem", mycelium::p256_spki_pem(&p256()));
        assert_eq!(issue(&["--consent", "--public-key", &other, "--grade", "tty"]), 2, "an existing .cert.pem without --force");
        assert_eq!(std::fs::read_to_string(&cert).unwrap(), before, "and changes nothing");
        assert_eq!(issue(&["--consent", "--public-key", &other, "--grade", "tty", "--force"]), 0);
        assert_ne!(std::fs::read_to_string(&cert).unwrap(), before, "--force replaces the certificate");
        let _ = (std::fs::remove_dir_all(&ca), std::fs::remove_dir_all(&out), std::fs::remove_dir_all(&keys));
    }
}

#[cfg(test)]
mod version_tests {
    /// `mycelium --version` is what the release workflow's clean-container smoke compares against the tag
    /// (`.github/workflows/release.yml`): the line is the crate's version, nothing more, so a tag cut out
    /// of order (RELEASING.md § 4 before § 7) is caught by the string and not by a reader.
    #[test]
    fn version_line_names_the_crate_version() {
        // Read from the manifest, not from the same `env!` the function uses, so a function that printed another
        // crate's version, a prefix, or a build-time string would fail here.
        let manifest = include_str!("../Cargo.toml");
        let declared = manifest
            .lines()
            .find_map(|l| l.strip_prefix("version").and_then(|r| r.trim_start().strip_prefix('=')))
            .map(|r| r.trim().trim_matches('"').to_string())
            .expect("Cargo.toml declares a version");
        let line = super::version_line();
        assert_eq!(line, format!("mycelium {declared}"));
        let v = line.strip_prefix("mycelium ").expect("the crate name, a space, the version");
        assert_eq!(v.split('.').count(), 3, "three dotted components: {v}");
        assert!(v.split('.').all(|c| !c.is_empty() && c.chars().all(|ch| ch.is_ascii_digit() || ch == '-' || ch.is_ascii_alphanumeric())), "{v}");
    }
}

#[cfg(test)]
mod log_filter_tests {
    use super::log_filter;
    use tracing_subscriber::filter::LevelFilter;

    /// **`RUST_LOG` is read** (the review of #730): the node binary set a fixed maximum level, so
    /// `RUST_LOG=mycelium=debug` did nothing. Unset or empty, the default stands (INFO for the node,
    /// WARN for `mycelium test`), as it is when `RUST_LOG` holds no valid directive; set, its directives
    /// decide alone.
    #[test]
    fn the_log_filter_reads_rust_log_and_keeps_the_default_when_unset() {
        let hint = |default, rust_log| log_filter(default, rust_log).max_level_hint();
        assert_eq!(hint(tracing::Level::INFO, None), Some(LevelFilter::INFO));
        assert_eq!(hint(tracing::Level::INFO, Some("")), Some(LevelFilter::INFO));
        assert_eq!(hint(tracing::Level::WARN, None), Some(LevelFilter::WARN));
        assert_eq!(hint(tracing::Level::INFO, Some("mycelium=debug")), Some(LevelFilter::DEBUG), "RUST_LOG ignored");
        assert_eq!(hint(tracing::Level::INFO, Some("error")), Some(LevelFilter::ERROR), "RUST_LOG ignored");
        assert_eq!(hint(tracing::Level::INFO, Some("mycelium=lolwut")), Some(LevelFilter::INFO), "an invalid RUST_LOG keeps the default");
    }

    /// **A valid `RUST_LOG` replaces the default; it does not add to it** (#734's review, finding 4) — the
    /// behaviour the docs state. A directive naming one target turns every other target off, the node's own
    /// INFO lines included; naming the default too keeps them.
    #[test]
    fn a_target_specific_rust_log_turns_every_other_target_off() {
        use std::io::Write;
        use std::sync::{Arc, Mutex};
        #[derive(Clone, Default)]
        struct Buf(Arc<Mutex<Vec<u8>>>);
        impl Write for Buf {
            fn write(&mut self, b: &[u8]) -> std::io::Result<usize> { self.0.lock().unwrap().extend_from_slice(b); Ok(b.len()) }
            fn flush(&mut self) -> std::io::Result<()> { Ok(()) }
        }
        let logged = |rust_log: &str| {
            let buf = Buf::default();
            let sink = buf.clone();
            let subscriber = tracing_subscriber::fmt()
                .with_env_filter(log_filter(tracing::Level::INFO, Some(rust_log)))
                .with_writer(move || sink.clone())
                .finish();
            tracing::subscriber::with_default(subscriber, || {
                tracing::info!(target: "mycelium", "node-info-line");
                tracing::debug!(target: "mycelium_core", "core-debug-line");
            });
            String::from_utf8(buf.0.lock().unwrap().clone()).unwrap()
        };
        let only_core = logged("mycelium_core=debug");
        assert!(only_core.contains("core-debug-line"));
        assert!(!only_core.contains("node-info-line"), "a target-specific RUST_LOG kept the default: {only_core}");
        let with_default = logged("info,mycelium_core=debug");
        assert!(with_default.contains("core-debug-line") && with_default.contains("node-info-line"), "{with_default}");
        assert!(logged("inf").is_empty(), "a typo that parses as a target silences everything");
    }
}
