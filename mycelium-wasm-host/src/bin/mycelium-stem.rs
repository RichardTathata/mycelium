//! `mycelium-stem` — a stem node: starts a Mycelium node from a config file, declares
//! everything in a **unit file**, and provisions what the declarations call for
//! (`docs/plans/design-time-tooling.md` §13; `Stem` in this crate).
//!
//! ```text
//! mycelium-stem --units <unit.toml> [-c <gossip.toml>] [-p <port>] [--host <ip>] [-r <peers>]
//!               [--library <dir>] [--librarian <manifest> --publisher pair:<hex>]
//!               [--tick-ms <n>] [--self-elect <p>] [--trace-dir <dir>]
//! ```
//!
//! With `--library` the node reads artifact bytes from that directory (a mounted volume, or its
//! own store); without it, bytes are pulled over the mesh from a librarian discovered through
//! the capability ring. With `--librarian` the node also **takes the librarian role** over that
//! library and manifest, serving the bytes and reconciling the manifest to the gossiped
//! catalogue — one image, every role.

use std::sync::Arc;
use std::time::Duration;

use mycelium::{GossipAgent, GossipConfig, NodeCapabilityConfig, NodeId};
use mycelium_wasm_host::{spawn_librarian, FsLibrarySource, LibrarianConfig, Stem, StemOptions, StemSource};

fn usage() -> ! {
    eprintln!(
        "Usage: mycelium-stem --units <unit.toml> [-c <gossip.toml>] [-p <port>] [--host <ip>] [-r <peers>]\n\
         \n\
         Options:\n\
             --units <file>             the unit file to declare from (required)\n\
         -V, --version                  print `mycelium-stem <version>` and exit\n\
         -c, --config <file>            GossipConfig TOML (default: env overrides on defaults)\n\
         -p, --port <port>              bind port\n\
             --host <ip>                bind address\n\
         -r, --peers <ip:port,…>        bootstrap peers\n\
             --library <dir | url>      read artifact bytes from this directory, or from an object store by URL\n\
                                        (s3://…, gs://…, file:///…; needs the object_store feature; default: mesh pull)\n\
             --manifest-source <url>    with --librarian: read the manifest from the store at this URL, not a file\n\
             --stage-dir <dir>          where a mesh pull stages what it fetches (default: <placement_root>/stage-<node>; a\n\
                                        librarian over a store: $TMPDIR/mycelium-librarian-stage-<node>). One stage\n\
                                        directory per process: opening it removes an earlier run's half-written files\n\
             --stage-limit-gib <n>      the most a stem's stage holds in all (default 256); a librarian's mirror is not limited\n\
             --stage-least-kib-per-sec <n>  give up a pull that comes in slower (default 256); lower it on a slow line\n\
             --librarian <manifest>     also take the librarian role over --library and this manifest\n\
             --publisher pair:<hex>  the manifest's publisher key (with --librarian)\n\
             --tick-ms <n>              provisioner tick (default 500)\n\
             --self-elect <p>           self-election probability per round (default 0.5)\n\
             --trace-dir <dir>          write the decision trace (decisions.jsonl + its counters) there on shutdown\n\
             --doctor                   print the readiness report this stem would start with, and exit (1 if refused)\n\
         -h, --help"
    );
    std::process::exit(2)
}

/// The stem's log filter: `RUST_LOG`'s directives when it holds any valid one, otherwise INFO. A valid
/// `RUST_LOG` replaces INFO rather than adding to it — a target it does not name is off — so name the default
/// too (`info,mycelium_wasm_host=debug`). The stem once set a fixed INFO level, so `RUST_LOG` did nothing (found
/// beside the review of #730; the node binary's `log_filter` is the same reading).
fn log_filter(rust_log: Option<&str>) -> tracing_subscriber::EnvFilter {
    tracing_subscriber::EnvFilter::builder()
        .with_default_directive(tracing_subscriber::filter::LevelFilter::INFO.into())
        .parse_lossy(rust_log.unwrap_or(""))
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    tracing_subscriber::fmt().with_env_filter(log_filter(std::env::var("RUST_LOG").ok().as_deref())).init();

    let mut units_path: Option<String> = None;
    let mut config_path: Option<String> = None;
    let mut port: Option<u16> = None;
    let mut host: Option<String> = None;
    let mut peers: Option<String> = None;
    let mut library: Option<String> = None;
    let mut librarian: Option<String> = None;
    let mut publisher: Option<String> = None;
    let mut tick_ms: u64 = 500;
    let mut self_elect: f64 = 0.5;
    let mut trace_dir: Option<String> = None;
    let mut manifest_source: Option<String> = None;
    let mut stage_dir: Option<String> = None;
    let mut stage_least = mycelium_wasm_host::DEFAULT_LEAST_PULL_BYTES_PER_SEC;
    let mut stage_limit = mycelium_wasm_host::DEFAULT_MAX_STAGE_TOTAL_BYTES;
    let mut doctor = false;

    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        // ER47: a missing value, or an option where the value should be (`--…`, or `-` and one ASCII letter — #862's
        // review, M2), is a usage error naming the option.
        let flag = a.clone();
        let mut val = || match args.next() {
            Some(v) if !(v.starts_with("--") || matches!(v.as_bytes(), [b'-', c] if c.is_ascii_alphabetic())) => v,
            got => {
                eprintln!("mycelium-stem: {flag} needs a value{}", got.map(|v| format!(", not the option `{v}`")).unwrap_or_default());
                std::process::exit(2)
            }
        };
        match a.as_str() {
            "--units" => units_path = Some(val()),
            "-c" | "--config" => config_path = Some(val()),
            "-p" | "--port" => port = Some(val().parse().unwrap_or_else(|_| usage())),
            "--host" => host = Some(val()),
            "-r" | "--peers" => peers = Some(val()),
            "--library" => library = Some(val()),
            "--librarian" => librarian = Some(val()),
            "--publisher" => publisher = Some(val()),
            "--tick-ms" => tick_ms = val().parse().unwrap_or_else(|_| usage()),
            "--self-elect" => self_elect = val().parse().unwrap_or_else(|_| usage()),
            "--trace-dir" => trace_dir = Some(val()),
            "--manifest-source" => manifest_source = Some(val()),

            "--stage-dir" => stage_dir = Some(val()),
            "--stage-least-kib-per-sec" => stage_least = val().parse::<u64>().ok().filter(|n| *n > 0).and_then(|n| n.checked_mul(1 << 10)).unwrap_or_else(|| usage()),
            "--stage-limit-gib" => stage_limit = val().parse::<u64>().ok().filter(|n| *n > 0).and_then(|n| n.checked_mul(1 << 30)).unwrap_or_else(|| usage()),
            "--doctor" => doctor = true,
            // One line, the crate's version: what the release workflow's smoke runs (adopter-surface X0).
            "-V" | "--version" => { println!("mycelium-stem {}", env!("CARGO_PKG_VERSION")); std::process::exit(0) }
            _ => usage(),
        }
    }
    let Some(units_path) = units_path else { usage() };
    let units = NodeCapabilityConfig::load_from_file(&units_path)?;
    // SR3 (#1044's review, M2): the readiness report of this stem, as its start would compute it — the node built from
    // `-c` (or the environment) and never started, with the stem's own pre-start attachment. `-p`, `--host` and `-r`
    // are not applied: the doctor reads the configuration file and the environment, as `mycelium doctor` does.
    if doctor {
        let d = tokio::runtime::Builder::new_multi_thread().enable_all().build()?.block_on(async {
            mycelium_wasm_host::activation_sandbox::settle_seatbelt().await;
            mycelium_wasm_host::stem_doctor(config_path.as_deref().map(std::path::Path::new), &units)
        });
        print!("{}", d.render());
        std::process::exit(if d.refusal.is_some() { 1 } else { 0 });
    }

    let mut config = match config_path {
        Some(p) => GossipConfig::load_from_file(p)?,
        None => {
            let mut c = GossipConfig::default();
            c.apply_env_overrides()?;
            c
        }
    };
    if let Some(p) = port {
        config.bind_port = p;
    }
    if let Some(h) = host {
        config.bind_address = h;
    }
    if let Some(p) = peers {
        config.bootstrap_peers = p.split(',').map(|s| s.trim().parse::<NodeId>()).collect::<Result<_, _>>()?;
    }
    config.validate()?;

    let source = match &library {
        Some(l) if l.contains("://") => StemSource::Store { url: l.clone() },
        Some(dir) => StemSource::Library(dir.into()),
        None => StemSource::Mesh { timeout: Duration::from_secs(5) },
    };
    // The decision trace (plan I5): off unless asked for; written as `decisions.jsonl` beside its
    // counters on shutdown, so a reader knows what the trace is missing.
    let sink = trace_dir.as_ref().map(|_| Arc::new(mycelium::decision::DecisionSink::default()));
    let mut opts = StemOptions::default();
    opts.source = source;
    opts.tick = Duration::from_millis(tick_ms.max(50));
    opts.self_elect_p = self_elect.clamp(0.0, 1.0);
    opts.trace = sink.clone();
    opts.stage_dir = stage_dir.as_ref().map(std::path::PathBuf::from);
    opts.max_stage_bytes = mycelium_wasm_host::DEFAULT_MAX_STAGE_BYTES;
    opts.max_stage_total_bytes = stage_limit;
    opts.least_pull_bytes_per_sec = stage_least;

    // The librarian's publisher key, parsed once: the librarian owns it, and (A3) the gateway
    // publish route refuses entries under it, since the librarian's manifest would tombstone them.
    let librarian_publisher: Option<mycelium::sig::KeyId> = match (&librarian, &publisher) {
        (Some(_), Some(p)) => {
            Some(mycelium_wasm_host::publisher_from_str(p).map_err(|e| format!("--publisher: {e}"))?)
        }
        (Some(_), None) => return Err("--librarian needs --publisher pair:<hex>".into()),
        _ => None,
    };

    tokio::runtime::Builder::new_multi_thread().enable_all().build()?.block_on(async move {
        // Before anything binds: a stop that arrives during startup is then an orderly shutdown too.
        let shutdown = mycelium::shutdown::ShutdownSignal::install()?;
        // Row M's live allow-list: SIGHUP re-reads the unit file and applies each activation's egress `hosts`.
        // Installed here, before anything slow and whatever the unit file says, so a SIGHUP never takes SIGHUP's
        // default (terminate) — one that arrives during startup waits in tokio's buffer and is handled once the
        // stem is up (#646's review, finding 1).
        #[cfg(unix)]
        let mut hup = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::hangup())?;
        tracing::info!(units = %units_path, "SIGHUP re-reads the unit file and applies each activation's egress hosts");
        let node = NodeId::new(&config.bind_address, config.bind_port)?;
        let agent = Arc::new(GossipAgent::new(node, config));
        // A3: the gateway publish route, before start(), from the hosts table's trusted keys.
        #[cfg(feature = "gateway")]
        if let Some(h) = &units.hosts {
            let trusted = h
                .trusted_publishers
                .iter()
                .map(|s| mycelium_wasm_host::publisher_from_str(s))
                .collect::<Result<Vec<_>, _>>()?;
            if !trusted.is_empty() {
                // SR5: the route refuses a line its signer's binding does not cover (403 namespace_not_bound), as the
                // provisioner does at both passes.
                let bindings = mycelium_wasm_host::PublisherBindings::from_hosts(h)?;
                agent.with_http_routes(mycelium_wasm_host::artifact_router_with_bindings(Arc::clone(&agent), trusted, bindings, librarian_publisher));
            }
        }
        // ER36 (R15-02): settle whether Seatbelt can apply a profile here — off the async runtime — before the
        // guarantees that read it are reported and the first activation is prepared.
        mycelium_wasm_host::activation_sandbox::settle_seatbelt().await;
        // SR3: the capability host's policy (from `[hosts]`, read from the host it configures) and the activation
        // assessor behind `stem.activation_confined` / `stem.activation_egress` — core guarantees, attached before
        // start(), the lifecycle boundary after which an attachment is refused. `--doctor` runs this same function.
        mycelium_wasm_host::attach_before_start(&agent, &units)?;
        agent.start().await?;

        let _librarian = match (&librarian, &library) {
            (Some(manifest), Some(l)) if l.contains("://") => {
                // Zero-gaps Z1: a librarian over a store — the manifest from the store, the bytes
                // mirrored to a stage by ranged pull and served from there (D1, Q1).
                #[cfg(feature = "object_store")]
                {
                    let publisher = librarian_publisher.expect("checked above");
                    let egress = agent.egress_policy().clone();
                    let store = Arc::new(mycelium_wasm_host::ObjectStoreFetcher::from_url(l, egress.clone())?);
                    // ER18, review round 1: the default is this node's own (its id in the name), so two stems on one host
                    // do not share a stage — opening a stage sweeps an earlier run's half-written parts, which in a
                    // shared directory would be the other stem's in-flight pull.
                    let stage_dir = stage_dir.clone().map(std::path::PathBuf::from).unwrap_or_else(|| {
                        let node: String = agent.node_id().to_string().chars().map(|c| if c.is_ascii_alphanumeric() || c == '.' || c == '-' { c } else { '_' }).collect();
                        std::env::temp_dir().join(format!("mycelium-librarian-stage-{node}"))
                    });
                    let staged = Arc::new(mycelium_wasm_host::DiskStagedSource::open(Arc::clone(&store) as Arc<_>, &stage_dir)?
                        .with_max_stage_bytes(mycelium_wasm_host::DEFAULT_MAX_STAGE_BYTES)
                        .with_least_bytes_per_sec(stage_least));
                    let manifest_url = manifest_source.clone().unwrap_or_else(|| l.clone());
                    let manifest_store: Arc<dyn mycelium_wasm_host::ManifestSource> =
                        Arc::new(mycelium_wasm_host::ObjectStoreFetcher::from_url(&manifest_url, egress)?);
                    // Mirror: every sync, stage what the manifest names, so this node answers for it. The manifest is
                    // read from the one source reconciliation reads (`--manifest-source`, else the library), so the
                    // stage holds what the catalogue announces (ER18, R13-01: it read the library's own manifest).
                    let (mirror_manifest, mirror_staged) = (Arc::clone(&manifest_store), Arc::clone(&staged));
                    tokio::spawn(async move {
                        // Through the timer seam (item 6), one stream for the mirror.
                        let mut tick = mycelium::sim_seam::interval_ms("librarian/mirror", 5_000, tokio::time::MissedTickBehavior::Skip);
                        loop {
                            tick.tick().await;
                            if let Ok(m) = mirror_manifest.load_manifest().await {
                                // Each under its entry's size hint and the stage's ceiling: the
                                // store's size answer is bounded before a byte is pulled.
                                let wanted: Vec<_> = m.entries().iter().map(|e| (e.artifact, e.size_bytes)).collect();
                                for (id, size_hint) in wanted {
                                    let _ = mirror_staged.stage_artifact_bounded(&id, size_hint).await;
                                }
                            }
                        }
                    });
                    Some(spawn_librarian(
                        Arc::clone(&agent),
                        staged as Arc<_>,
                        {
                            let mut librarian = LibrarianConfig::new(manifest, publisher, Duration::from_secs(5));
                            librarian.manifest_source = Some(manifest_store);
                            librarian
                        },
                    ))
                }
                #[cfg(not(feature = "object_store"))]
                {
                    let _ = manifest;
                    return Err("a store URL needs a stem built with the `object_store` feature".into());
                }
            }
            (Some(manifest), Some(dir)) => {
                let publisher = librarian_publisher.expect("checked above");
                let manifest_store: Option<Arc<dyn mycelium_wasm_host::ManifestSource>> = match &manifest_source {
                    #[cfg(feature = "object_store")]
                    Some(url) => Some(Arc::new(mycelium_wasm_host::ObjectStoreFetcher::from_url(url, agent.egress_policy().clone())?)),
                    #[cfg(not(feature = "object_store"))]
                    Some(_) => return Err("--manifest-source needs a stem built with the `object_store` feature".into()),
                    None => None,
                };
                Some(spawn_librarian(
                    Arc::clone(&agent),
                    Arc::new(FsLibrarySource::open(dir)?) as Arc<_>,
                    { let mut librarian = LibrarianConfig::new(manifest, publisher, Duration::from_secs(5)); librarian.manifest_source = manifest_store; librarian },
                ))
            }
            (Some(_), None) => return Err("--librarian needs --library".into()),
            _ => None,
        };

        let stem = Stem::start(Arc::clone(&agent), &units, opts)?;
        tracing::info!(units = %units_path, hosting = units.hosts.is_some(), "stem node up");
        // Nothing else in the file is re-read; a proxy the stem did not start at start (a table added later)
        // is refused by name, since a new table needs a restart.
        let wait = shutdown.wait();
        tokio::pin!(wait);
        loop {
            #[cfg(unix)]
            let hup_recv = hup.recv();
            #[cfg(not(unix))]
            let hup_recv = std::future::pending::<Option<()>>();
            tokio::select! {
                r = &mut wait => { r?; break; }
                _ = hup_recv => {
                    match NodeCapabilityConfig::load_from_file(&units_path) {
                        Ok(fresh) => {
                            let applied = stem.reload_egress_hosts(&fresh);
                            if applied.is_empty() {
                                tracing::info!(units = %units_path, "SIGHUP: no egress allow-list to apply (no running proxy, and the file names no [activation.confine.egress])");
                            }
                            for (at, applied) in applied {
                                match applied {
                                    Ok(hosts) => tracing::info!(activation = %at, ?hosts, "SIGHUP: egress allow-list applied"),
                                    Err(e) => tracing::warn!(activation = %at, error = %e, "SIGHUP: egress allow-list not applied"),
                                }
                            }
                        }
                        Err(e) => tracing::warn!(units = %units_path, error = %e, "SIGHUP: the unit file does not load; every egress allow-list stands"),
                    }
                }
            }
        }
        tracing::info!("shutting down");
        stem.stop().await;
        if let (Some(dir), Some(sink)) = (&trace_dir, &sink) {
            write_trace(std::path::Path::new(dir), sink)?;
            tracing::info!(dir, held = sink.stats().held, dropped = sink.dropped(), "decision trace written");
        }
        agent.shutdown().await;
        Ok::<(), Box<dyn std::error::Error>>(())
    })
}


/// The decision trace, its counters and the coverage manifest (G8: which rules this stem could have recorded), this user's alone to read.
fn write_trace(dir: &std::path::Path, sink: &mycelium::decision::DecisionSink) -> std::io::Result<()> {
    use mycelium::owner_only;
    owner_only::create_dir_all(dir)?;
    owner_only::write(&dir.join(mycelium::decision::DECISION_ATTACHMENT), sink.to_jsonl().as_bytes())?;
    owner_only::write(&dir.join("decisions.stats.json"), sink.stats_json().as_bytes())?;
    if let Ok(cat) = mycelium::rule::Catalogue::gather(&[mycelium::rules::RULES, mycelium_wasm_host::rules::RULES]) {
        owner_only::write(&dir.join("coverage.json"), mycelium::decision::coverage_manifest(&cat.rules).as_bytes())?;
    }
    Ok(())
}

/// A decision trace is its user's alone to read, each file of it. Seen failing first: 0644.
#[cfg(all(test, unix))]
#[test]
fn a_decision_trace_is_its_users_alone_to_read() {
    use std::os::unix::fs::PermissionsExt as _;
    let dir = std::env::temp_dir().join(format!("stem-trace-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    write_trace(&dir, &mycelium::decision::DecisionSink::default()).unwrap();
    let mode = |m: std::fs::Metadata| m.permissions().mode() & 0o777;
    let files: Vec<u32> = std::fs::read_dir(&dir).unwrap().map(|e| mode(e.unwrap().metadata().unwrap())).collect();
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(files, vec![0o600; 3]);
}

#[cfg(test)]
mod log_filter_tests {
    use super::log_filter;
    use tracing_subscriber::filter::LevelFilter;

    /// **`RUST_LOG` is read** (found beside the review of #730): the stem set a fixed INFO level, so
    /// `RUST_LOG=mycelium_wasm_host=debug` did nothing. Unset, empty or holding no valid directive,
    /// INFO stands; set, its directives decide alone.
    #[test]
    fn the_stems_log_filter_reads_rust_log_and_keeps_info_when_unset() {
        let hint = |rust_log| log_filter(rust_log).max_level_hint();
        assert_eq!(hint(None), Some(LevelFilter::INFO));
        assert_eq!(hint(Some("")), Some(LevelFilter::INFO));
        assert_eq!(hint(Some("mycelium_wasm_host=lolwut")), Some(LevelFilter::INFO), "an invalid RUST_LOG keeps the default");
        assert_eq!(hint(Some("mycelium_wasm_host=debug")), Some(LevelFilter::DEBUG), "RUST_LOG ignored");
        assert_eq!(hint(Some("warn")), Some(LevelFilter::WARN), "RUST_LOG ignored");
    }
}
