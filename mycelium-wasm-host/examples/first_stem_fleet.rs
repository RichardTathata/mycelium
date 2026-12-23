//! First stem fleet: a signed, checked-in echo component, three generic hosts,
//! a floor of two providers, invocation by discovery, and graceful recovery.
//! Run: cargo run -p mycelium-wasm-host --example first_stem_fleet [-- [--record <trace.jsonl>] [<export-dir>]]
//! Tutorial: docs/guide/tutorials/01-first-stem-fleet.md · docs page: docs/examples/first-stem-fleet.md
//!
//! `--record <path>` also writes the run as a flow trace (version 2 of `docs/examples/traces/FORMAT.md`) for the
//! docs page's animated diagram, and exits non-zero unless the run showed what the page says: the floor met, a
//! provider stopped, the floor met again by another stem, and every walkthrough step reached in order. It reads
//! only what the example can already observe: each stem's provisioning decisions (a `DecisionSink` tapped per
//! stem, `StemOptions::trace`), the catalogue entries in each stem's KV, and the providers the seed resolves. The
//! `--8<--` section comments mark the regions the docs page quotes.
use ed25519_dalek::SigningKey;
use mycelium::test_util::alloc_port;
use mycelium::{CapFilter, Capability, GossipAgent, NodeCapabilityConfig, NodeId};
use mycelium_wasm_host::{
    FsLibrarySource, InstallableEntry, LibrarianConfig, MANIFEST_FILE, Manifest, Stem, StemOptions,
    StemSource, cap_invoke_kind, spawn_librarian,
};
use std::sync::{Arc, Mutex};
use std::time::Duration;
const ECHO_COMPONENT: &[u8] = include_bytes!("../tests/fixtures/echo_component.wasm");
/// A node; a stem's is given its `units`, so its pre-start attachment (SR3: the host policy and the activation
/// assessor its guarantee report reads) is made before `start()`, as `mycelium-stem` makes it.
async fn agent(port: u16, bootstrap: Option<u16>, stem: Option<&mycelium::NodeCapabilityConfig>) -> Arc<GossipAgent> {
    let id = NodeId::new("127.0.0.1", port).unwrap();
    let mut cfg = mycelium::GossipConfig::default();
    cfg.bind_port = port;
    cfg.bootstrap_peers = bootstrap
        .map(|b| vec![NodeId::new("127.0.0.1", b).unwrap()])
        .unwrap_or_default();
    cfg.health_check_interval_secs = 2;
    let a = Arc::new(GossipAgent::new(id, cfg));
    if let Some(units) = stem {
        mycelium_wasm_host::attach_before_start(&a, units).expect("attached before start");
    }
    a.start().await.expect("agent start");
    a
}

async fn wait_until(secs: u64, mut cond: impl FnMut() -> bool) -> bool {
    let deadline = std::time::Instant::now() + Duration::from_secs(secs);
    while std::time::Instant::now() < deadline {
        if cond() {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    cond()
}

/// `[--record <path>] [<export-dir>]`, in either order.
fn parse_args() -> (Option<std::path::PathBuf>, Option<std::path::PathBuf>) {
    let (mut record, mut export) = (None, None);
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        if a == "--record" {
            record = Some(args.next().expect("--record needs a path").into());
        } else if export.is_none() {
            export = Some(a.into());
        } else {
            panic!("usage: first_stem_fleet [--record <trace.jsonl>] [<export-dir>]");
        }
    }
    (record, export)
}

#[tokio::main]
async fn main() {
    let (record_path, export_dir) = parse_args();
    let recorder = record_path.as_ref().map(|_| Arc::new(Mutex::new(flow::Recorder::new())));
    // ── the library and its librarian ───────────────────────────────────────
    // --8<-- [start:library]
    let lib_dir = std::env::temp_dir().join(format!(
        "mycelium-first-fleet-{}-{}",
        std::process::id(),
        alloc_port()
    ));
    let lib = Arc::new(FsLibrarySource::open(&lib_dir).unwrap());
    let key = SigningKey::from_bytes(&[7u8; 32]);
    let artifact = lib.store(ECHO_COMPONENT).unwrap();
    let entry = InstallableEntry::new(Capability::new("demo", "echo"), artifact)
        .with_cost(ECHO_COMPONENT.len() as u64, 1)
        .signed_by(&key);
    Manifest::from_entries(vec![entry])
        .save(&lib_dir.join(MANIFEST_FILE))
        .unwrap();
    let seed = agent(alloc_port(), None, None).await;
    let _librarian = spawn_librarian(
        Arc::clone(&seed),
        Arc::clone(&lib) as Arc<_>,
        LibrarianConfig {
            manifest_path: lib_dir.join(MANIFEST_FILE),
            publisher: key.verifying_key().to_bytes(),
            sync_interval: Duration::from_millis(200),
            manifest_source: None,
        },
    );
    // --8<-- [end:library]
    let publisher_hex: String = key
        .verifying_key()
        .to_bytes()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();

    // ── one unit file, three stems ──────────────────────────────────────────
    // --8<-- [start:declare]
    let units_toml = format!(
        r#"principal = "stem"

[hosts]
kinds = ["wasm-component"]
trusted_publishers = ["ed25519:{publisher_hex}"]
publisher_namespaces = {{ "ed25519:{publisher_hex}" = ["demo/echo"] }}

[[presence]]
ns = "demo"
name = "echo"
min_providers = 2
max_providers = 2

[[requirement]]
ns = "demo"
name = "echo"
"#
    );
    // --8<-- [end:declare]
    println!("Declaration (demo key; never use in production):\n{units_toml}");
    let units = NodeCapabilityConfig::from_toml_str(&units_toml).unwrap();
    // --8<-- [start:stems]
    let opts = StemOptions {
        source: StemSource::Mesh {
            timeout: Duration::from_secs(5),
        },
        tick: Duration::from_millis(300),
        self_elect_p: 1.0,
        declare_interval: Duration::from_secs(2),
        reprobe_every: Duration::from_secs(1),
        trace: None,
        stage_dir: None,
        max_stage_bytes: mycelium_wasm_host::DEFAULT_MAX_STAGE_BYTES,
    };
    let mut fleet: Vec<(Arc<GossipAgent>, Stem)> = Vec::new();
    for _ in 0..3 {
        let a = agent(alloc_port(), Some(seed.node_id().to_socket_addr().port()), Some(&units)).await;
        let mut stem_opts = opts.clone();
        // With --record, each stem's provisioning decisions go to a sink the recorder taps.
        if let Some(r) = &recorder {
            stem_opts.trace = Some(r.lock().unwrap().stem(&a));
        }
        let s = Stem::start(Arc::clone(&a), &units, stem_opts).unwrap();
        fleet.push((a, s));
    }
    // --8<-- [end:stems]
    let filter = CapFilter::new("demo", "echo");
    let watcher = recorder.as_ref().map(|r| flow::watch(Arc::clone(r), Arc::clone(&seed), filter.clone()));
    let live = |n: &Arc<GossipAgent>| n.capabilities().resolve(&filter).len();

    // --8<-- [start:floor]
    let converged = wait_until(90, || live(&seed) == 2).await;
    assert!(
        converged,
        "the fleet converges to the presence floor: {} live",
        live(&seed)
    );
    // --8<-- [end:floor]
    // A stem publishes its hosted count on its own tick, after the advertisement the seed
    // already saw — so this is waited for too, not read once.
    let hosts_of = |fleet: &Vec<(Arc<GossipAgent>, Stem)>| -> Vec<usize> {
        fleet
            .iter()
            .enumerate()
            .filter(|(_, (_, s))| s.hosted_count() > 0)
            .map(|(i, _)| i)
            .collect()
    };
    assert!(
        wait_until(30, || hosts_of(&fleet).len() == 2).await,
        "exactly two stems host: {:?}",
        hosts_of(&fleet)
    );
    // The band can overshoot — stems that self-elect together all install, then the shed trims back to
    // two — so "two live" and "two hosting" can each be true for an instant while an install or a
    // withdrawal is still in flight, and a later read sees three (#545). Take the snapshot only once the
    // observer's providers are exactly the stems that host, two of them, unchanged for a full declare-
    // and-tick cycle: by then no stem is mid-change, and nothing below reads the set again.
    let settle = opts.declare_interval + opts.tick;
    let settled = {
        let deadline = std::time::Instant::now() + Duration::from_secs(60);
        let mut last: Option<(Vec<NodeId>, std::time::Instant)> = None;
        loop {
            let mut seen: Vec<NodeId> = seed.capabilities().resolve(&filter).into_iter().map(|(n, _)| n).collect();
            seen.sort_by_key(|n| n.to_string());
            let mut hosting_ids: Vec<NodeId> =
                hosts_of(&fleet).into_iter().map(|i| fleet[i].0.node_id().clone()).collect();
            hosting_ids.sort_by_key(|n| n.to_string());
            let agrees = seen.len() == 2 && seen == hosting_ids;
            last = match last {
                Some((prev, since)) if agrees && prev == seen => {
                    if since.elapsed() >= settle {
                        break Some(seen);
                    }
                    Some((prev, since))
                }
                _ if agrees => Some((seen, std::time::Instant::now())),
                _ => None,
            };
            if std::time::Instant::now() >= deadline {
                break None;
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
    };
    let settled = settled.unwrap_or_else(|| {
        panic!("the observer's providers never settled on the two hosting stems: seen {} live, hosting {:?}", live(&seed), hosts_of(&fleet))
    });
    let hosting = hosts_of(&fleet);
    println!("PASS: two generic hosts installed demo/echo; one remains available");
    // --8<-- [start:call]
    let provider = settled[0].clone();
    if let Some(r) = &recorder {
        // Take every decision made so far first, so none made before the call is stamped after it.
        let mut r = r.lock().unwrap();
        r.observe(&seed, &filter);
        r.push(flow::Obs::Call(provider.clone()));
    }
    let reply = seed
        .service()
        .rpc_call(
            provider.clone(),
            cap_invoke_kind("demo", "echo"),
            b"hello stem".to_vec(),
            Duration::from_secs(5),
        )
        .await
        .unwrap();
    assert_eq!(reply.as_ref(), b"hello stem");
    // --8<-- [end:call]
    if let Some(r) = &recorder {
        r.lock().unwrap().push(flow::Obs::Reply(provider));
    }
    println!("PASS: discovered provider echoed hello stem");

    // ── the declared-versus-observed comparison ─────────────────────────────
    let description = mycelium::wire_check::ArtifactDescription::from_toml_str(
        "kind=\"wasm-component\"\n[provides]\nns=\"demo\"\nname=\"echo\"\n",
    )
    .unwrap();
    let declared: Vec<mycelium::wire_check::Unit> = (0..3)
        .map(|i| mycelium::wire_check::Unit {
            name: format!("stem-{i}"),
            config: units.clone(),
        })
        .collect();
    let report = mycelium::wire_check::check(
        &declared,
        &[("echo-component".to_string(), description)],
        &mycelium::wire_check::CheckOptions::default(),
    );
    assert_eq!(
        report.exit_code(),
        0,
        "the declarations say the floor is hostable: {}",
        report.render_text()
    );
    let mut observed = Vec::new();
    for node in &settled {
        let (i, _) = fleet
            .iter()
            .enumerate()
            .find(|(_, (a, _))| a.node_id() == node)
            .expect("a provider is one of the stems");
        observed.push(serde_json::json!({"node":node.to_string(), "unit":format!("stem-{i}"), "capability":"demo/echo"}));
        assert!(
            report.units[i]
                .hosts_kinds
                .contains(&"wasm-component".to_string()),
            "what bound was declared hostable"
        );
    }

    // Optional explicit export for the consumer tutorial. Refuse an existing directory.
    if let Some(dir) = export_dir {
        std::fs::create_dir(&dir).expect("export directory must not exist");
        std::fs::write(dir.join("declared.json"), report.render_json()).unwrap();
        std::fs::write(
            dir.join("observed.json"),
            serde_json::to_vec_pretty(&observed).unwrap(),
        )
        .unwrap();
        println!(
            "Exported declarations and one observer's snapshot to {}",
            dir.display()
        );
    }
    println!("PASS: observed providers map to units that declare WASM hosting");

    // ── stop one host: the standby brings the floor back ────────────────────
    // --8<-- [start:stop]
    let victim = hosting[0];
    let (dead_agent, dead_stem) = fleet.remove(victim);
    let removed = dead_agent.node_id().clone();
    if let Some(r) = &recorder {
        // Take every decision made before the stop first, so none can be read as the standby's answer to it.
        let mut r = r.lock().unwrap();
        r.observe(&seed, &filter);
        r.push(flow::Obs::Stopped(removed.clone()));
    }
    dead_stem.stop().await;
    dead_agent.shutdown().await;
    // --8<-- [end:stop]
    // --8<-- [start:reheal]
    // Recovery may happen between observations; do not require seeing a transient gap.
    let rehealed = wait_until(90, || {
        let providers = seed.capabilities().resolve(&filter);
        providers.len() == 2 && providers.iter().all(|(node, _)| node != &removed)
    })
    .await;
    assert!(rehealed, "the standby re-provisions: {} live", live(&seed));
    // --8<-- [end:reheal]
    assert!(
        wait_until(30, || hosts_of(&fleet).len() == 2).await,
        "both remaining stems now host: {:?}",
        hosts_of(&fleet)
    );

    println!("PASS: remaining hosts restored the declared floor after graceful removal");
    if let (Some(r), Some(path)) = (&recorder, &record_path) {
        if let Some(w) = watcher {
            w.abort();
        }
        let mut r = r.lock().unwrap();
        r.observe(&seed, &filter);
        match r.finish(path) {
            Ok(summary) => println!("PASS: recorded the run to {}: {summary}", path.display()),
            Err(why) => panic!("the recording does not show what the docs page claims: {why}"),
        }
    }
    for (a, s) in fleet {
        s.stop().await;
        a.shutdown().await;
    }
    seed.shutdown().await;
    let _ = std::fs::remove_dir_all(&lib_dir);
}

/// The record mode: observes the run from outside the library and writes it as a version-2 flow trace.
///
/// Times: the provisioning rounds read no clock (their decision records carry no `at_ms`), so the recorder keeps
/// its own elapsed time at each observation as `obs_ms`, and lays the observations out on scene time in the order
/// it saw them, at the visual vocabulary's timings (a 750 ms glide, a 120 ms fan-out stagger, a 1.2 s hold per
/// step). This clock is the example's, outside the library and the directories the sim-seam gate scans.
mod flow {
    use mycelium::decision::{DecisionRecord, DecisionSink, MAX_TAP_CAPACITY, SinkConfig};
    use mycelium::{CapFilter, GossipAgent, NodeId};
    use mycelium_wasm_host::INSTALLABLE_PREFIX;
    use serde_json::{Value, json};
    use std::collections::BTreeSet;
    use std::path::Path;
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};
    use tokio::sync::mpsc::Receiver;

    const GLIDE_MS: u64 = 750;
    const STAGGER_MS: u64 = 120;
    const STATE_GAP_MS: u64 = 300;
    const HOLD_MS: u64 = 1200;
    /// The authored scene the recording takes its layout and step labels from, so the two share a picture.
    const SCENE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../docs/examples/scenes/first-stem-fleet.scene.jsonl");
    const CATALOGUE_KEY: &str = "installable/demo/echo/{artifact-hex}";
    const ADVERT_KEY: &str = "cap/{node_id}/demo/echo";

    /// What the recorder saw, in the order it saw it.
    #[derive(Clone, Debug)]
    pub enum Obs {
        /// A stem's KV first holds the catalogue entry.
        Catalogue(usize),
        /// A provisioning decision a stem recorded (only the ones the scene draws are kept).
        Decision { stem: usize, rule: String, reason: String },
        /// The stems the seed resolves as `demo/echo` providers changed.
        Providers(Vec<usize>),
        /// The example calls `demo/echo` on this node, and the reply arrives.
        Call(NodeId),
        Reply(NodeId),
        /// The example stops this stem.
        Stopped(NodeId),
    }

    pub struct Recorder {
        start: Instant,
        stems: Vec<(NodeId, Arc<GossipAgent>)>,
        taps: Vec<Receiver<DecisionRecord>>,
        catalogue: Vec<bool>,
        providers: Vec<usize>,
        obs: Vec<(u64, Obs)>,
        decisions_seen: u64,
    }

    /// The decisions the scene draws: an election, a start, an install's end, a probe's change, a shed.
    fn drawn(rule: &str, reason: &str) -> bool {
        matches!(
            (rule, reason),
            ("prov.self_election", "elected")
                | ("prov.presence_floor", "below_floor")
                | ("prov.demand_response", "unmet_demand_live")
                | ("prov.install", _)
                | ("prov.probe", _)
                | ("prov.shed", "above_ceiling")
        )
    }
    fn is_start(rule: &str, reason: &str) -> bool {
        matches!((rule, reason), ("prov.presence_floor", "below_floor") | ("prov.demand_response", "unmet_demand_live"))
    }

    impl Default for Recorder {
        fn default() -> Self {
            Self::new()
        }
    }

    impl Recorder {
        pub fn new() -> Self {
            Recorder { start: Instant::now(), stems: Vec::new(), taps: Vec::new(), catalogue: Vec::new(), providers: Vec::new(), obs: Vec::new(), decisions_seen: 0 }
        }

        /// Register the next stem, and return the decision sink its options carry. The recorder reads the sink
        /// through a tap, which never takes the ring's lock, so recording drops no decision as contended.
        pub fn stem(&mut self, agent: &Arc<GossipAgent>) -> Arc<DecisionSink> {
            let sink = Arc::new(DecisionSink::new(SinkConfig { max_records: 1 << 16, max_bytes: 64 << 20, ..SinkConfig::default() }));
            self.taps.push(sink.tap(MAX_TAP_CAPACITY).expect("a new sink has no tap"));
            self.stems.push((agent.node_id().clone(), Arc::clone(agent)));
            self.catalogue.push(false);
            sink
        }

        fn index(&self, id: &NodeId) -> Option<usize> {
            self.stems.iter().position(|(n, _)| n == id)
        }

        fn now(&self) -> u64 {
            u64::try_from(self.start.elapsed().as_millis()).unwrap_or(u64::MAX)
        }

        pub fn push(&mut self, o: Obs) {
            let at = self.now();
            self.obs.push((at, o));
        }

        /// One look: the catalogue in each stem's KV, the decisions each stem made since, the seed's providers.
        pub fn observe(&mut self, seed: &GossipAgent, filter: &CapFilter) {
            let at = self.now();
            for i in 0..self.stems.len() {
                if !self.catalogue[i] && !self.stems[i].1.kv().scan_prefix(INSTALLABLE_PREFIX).is_empty() {
                    self.catalogue[i] = true;
                    self.obs.push((at, Obs::Catalogue(i)));
                }
            }
            for (stem, tap) in self.taps.iter_mut().enumerate() {
                while let Ok(r) = tap.try_recv() {
                    self.decisions_seen += 1;
                    if drawn(&r.rule, &r.reason) {
                        self.obs.push((at, Obs::Decision { stem, rule: r.rule, reason: r.reason }));
                    }
                }
            }
            let mut now: Vec<usize> = seed.capabilities().resolve(filter).iter().filter_map(|(n, _)| self.index(n)).collect();
            now.sort_unstable();
            if now != self.providers {
                self.providers = now.clone();
                self.obs.push((at, Obs::Providers(now)));
            }
        }

        /// Lay the observations out as a trace, check it shows what the page claims, and write it to `path`, through
        /// a temporary file renamed into place only once every check has passed.
        pub fn finish(&self, path: &Path) -> Result<String, String> {
            let ids: Vec<NodeId> = self.stems.iter().map(|(n, _)| n.clone()).collect();
            let run = compose(&self.obs, &ids)?;
            let scene = std::fs::read_to_string(SCENE).map_err(|e| format!("{SCENE}: {e}"))?;
            let mut header: Value = serde_json::from_str(scene.lines().next().unwrap_or("")).map_err(|e| format!("{SCENE}: line 1: {e}"))?;

            let (steps, alts) = (&run.steps, &run.alts);
            let authored = header["steps"].as_array().cloned().unwrap_or_default();
            let label = |n: u32| authored.get(n as usize - 1).and_then(|s| s["label"].as_str()).unwrap_or("step").to_string();
            header["steps"] = Value::Array(steps.iter().map(|(n, t, at)| json!({"n": n, "label": label(*n), "t": t, "at": at, "alt": alts[*n as usize - 1]})).collect());
            header["source"] = json!("recorded");
            header["title"] = json!("A stem fleet grows the capability it lacks, and re-heals it (one recorded run)");
            header["build"] = json!({
                "commit": sha_env("MYCELIUM_TRACE_GIT_SHA").or_else(|| sha_env("GITHUB_SHA")),
                "pr_head": sha_env("MYCELIUM_TRACE_PR_HEAD_SHA"),
                "version": env!("CARGO_PKG_VERSION"),
                "features": features(),
                "target": format!("{}-{}", std::env::consts::ARCH, std::env::consts::OS),
                "rustc": Value::Null,
            });
            header["config"] = json!({
                "stems": self.stems.len().to_string(), "floor": "2", "ceiling": "2", "tick_ms": "300", "self_elect_p": "1.0",
                "decisions_recorded": self.decisions_seen.to_string(), "observations": self.obs.len().to_string(),
                "time": "observation order, laid out at the vocabulary's timings; obs_ms is the recorder's elapsed ms at each observation",
            });
            header["run"] = json!(format!("cargo run -p mycelium-wasm-host --example first_stem_fleet -- --record {}", path.display()));
            let events = &run.events;
            let duration = events.last().map_or(0, |e| e["t"].as_u64().unwrap_or(0)) + GLIDE_MS + HOLD_MS;
            header["duration_ms"] = json!(duration);
            let mut out = serde_json::to_string(&header).map_err(|e| e.to_string())?;
            out.push('\n');
            for e in events {
                out.push_str(&serde_json::to_string(e).map_err(|e| e.to_string())?);
                out.push('\n');
            }
            write_atomically(path, &out)?;
            Ok(format!("{} events over {:.1} s of scene time, from {} observations and {} decisions", events.len(), duration as f64 / 1000.0, self.obs.len(), self.decisions_seen))
        }
    }

    /// What one run of observations shows, laid out as events, with the page's claims checked. Pure: the tests
    /// below feed it runs that go wrong.
    #[derive(Debug)]
    pub struct Run {
        pub steps: Vec<(u32, u64, String)>,
        pub alts: Vec<String>,
        pub events: Vec<Value>,
    }

    pub fn compose(obs: &[(u64, Obs)], stems: &[NodeId]) -> Result<Run, String> {
        let index = |n: &NodeId| stems.iter().position(|s| s == n);
        let victim = obs
            .iter()
            .find_map(|(_, o)| if let Obs::Stopped(n) = o { index(n) } else { None })
            .ok_or("no stem was stopped")?;
        let names: Vec<String> = (0..stems.len()).map(|i| format!("stem-{i}")).collect();
        let id = |i: usize| format!("s{i}");

        let mut lay = Lay::default();
        let mut step = 1u32;
        let mut steps: Vec<(u32, u64, String)> = vec![(1, 0, "cat".into())];
        lay.push(0, json!({"ev": "step", "n": 1}), 0);
        let (mut elected, mut providers, mut floor_met_before_stop, mut stopped) = (vec![false; stems.len()], Vec::<usize>::new(), false, false);
        let (mut saw_catalogue, mut lowest_after_stop, mut reheal_by) = (Vec::new(), None::<usize>, None::<usize>);
        let mut rules = BTreeSet::new();
        let (mut first_elected, mut start_rule, mut reheal_rule) = (String::new(), String::new(), String::new());
        let mut reheal_elected = victim;
        for (ms, o) in obs {
            let ms = *ms;
            // A step begins at the first observation of what it shows, in order; one out of order ends no step,
            // so a run that skips a step fails the check below.
            let next = match o {
                Obs::Decision { rule, reason, .. } if step == 1 && rule == "prov.self_election" && reason == "elected" => Some(2),
                Obs::Decision { rule, reason, .. } if step == 2 && is_start(rule, reason) => Some(3),
                Obs::Decision { rule, reason, .. } if step == 3 && rule == "prov.install" && reason == "completed" => Some(4),
                Obs::Stopped(_) if step == 4 => Some(5),
                Obs::Decision { stem, rule, reason } if step == 5 && *stem != victim && rule == "prov.self_election" && reason == "elected" => Some(6),
                _ => None,
            };
            if let (Some(6), Obs::Decision { stem, .. }) = (next, o) {
                reheal_elected = *stem;
            }
            if let Some(n) = next {
                let at = match o { Obs::Decision { stem, .. } => id(*stem), Obs::Stopped(_) => id(victim), _ => "seed".into() };
                let t = lay.begin_step();
                lay.push(t, json!({"ev": "step", "n": n}), ms);
                steps.push((n, t, at));
                step = n;
            }
            match o {
                Obs::Catalogue(i) => {
                    if step == 1 { saw_catalogue.push(names[*i].clone()); }
                    lay.msg("gossip", "cat", &id(*i), json!({"label": CATALOGUE_KEY}), ms);
                }
                Obs::Decision { stem, rule, reason } => {
                    rules.insert(rule.clone());
                    let on = id(*stem);
                    if rule == "prov.self_election" {
                        if elected[*stem] { continue; }
                        elected[*stem] = true;
                        if first_elected.is_empty() { first_elected = names[*stem].clone(); }
                        lay.state(&on, json!({"set": {"elected": true}, "rule": rule, "reason": reason}), ms);
                    } else if is_start(rule, reason) {
                        if step == 3 && start_rule.is_empty() { start_rule = format!("{rule}: {reason}"); }
                        if step == 6 && reheal_rule.is_empty() { reheal_rule = format!("{rule}: {reason}"); }
                        let t = lay.msg("install", "cat", &on, json!({"label": "demo/echo", "rule": rule, "reason": reason}), ms);
                        lay.push(t + GLIDE_MS, json!({"ev": "state", "on": on, "deco": "chip", "set": {"fill": "installing"}}), ms);
                    } else if rule == "prov.install" {
                        let fill = if reason == "completed" { "filled" } else { "none" };
                        if stopped && reason == "completed" && *stem != victim { reheal_by.get_or_insert(*stem); }
                        lay.state(&on, json!({"deco": "chip", "set": {"fill": fill}, "rule": rule, "reason": reason}), ms);
                    } else if rule == "prov.shed" {
                        elected[*stem] = false;
                        lay.state(&on, json!({"set": {"elected": false}, "rule": rule, "reason": reason}), ms);
                        lay.state(&on, json!({"deco": "chip", "set": {"fill": "none"}}), ms);
                    } else {
                        lay.state(&on, json!({"rule": rule, "reason": reason}), ms);
                    }
                }
                Obs::Providers(now) => {
                    let mut last = None;
                    for j in now.iter().filter(|j| !providers.contains(j)) {
                        last = Some(lay.msg("gossip", &id(*j), "seed", json!({"label": ADVERT_KEY}), ms));
                    }
                    let t = last.map_or_else(|| lay.cursor(), |t| t + GLIDE_MS);
                    lay.push(t, json!({"ev": "state", "on": "stems", "deco": "floor", "set": {"count": now.len()}}), ms);
                    providers = now.clone();
                    if !stopped && providers.len() >= 2 { floor_met_before_stop = true; }
                    if stopped { lowest_after_stop = Some(lowest_after_stop.map_or(providers.len(), |l: usize| l.min(providers.len()))); }
                }
                Obs::Call(n) => {
                    let to = index(n).map(id).ok_or("the called node is not a stem")?;
                    lay.msg("call", "seed", &to, json!({"label": "hello stem"}), ms);
                }
                Obs::Reply(n) => {
                    let from = index(n).map(id).ok_or("the called node is not a stem")?;
                    lay.msg("receipt", &from, "seed", json!({"label": "hello stem"}), ms);
                }
                Obs::Stopped(_) => {
                    stopped = true;
                    elected[victim] = false;
                    lay.state(&id(victim), json!({"set": {"dead": true, "elected": false}}), ms);
                    lay.push(lay.cursor(), json!({"ev": "state", "on": id(victim), "deco": "chip", "set": {"fill": "none"}}), ms);
                }
            }
        }

        // ── what the page claims, checked against what was seen ──
        if step != 6 {
            return Err(format!("the run reached step {step} of 6 in order ({} observations)", obs.len()));
        }
        if !floor_met_before_stop {
            return Err("the seed never resolved two providers before a stem stopped".into());
        }
        let Some(standby) = reheal_by else {
            return Err("after the stop, no other stem completed an install".into());
        };
        if providers.len() != 2 || providers.contains(&victim) {
            return Err(format!("at the end the seed resolves {providers:?}, not two providers without the stopped stem"));
        }
        for r in &rules {
            if !mycelium_wasm_host::rules::RULES.iter().any(|d| d.id == r) {
                return Err(format!("{r} is not in the wasm host's rule table"));
            }
        }

        // ── each step's text, from what this run showed ──
        let gap = match lowest_after_stop {
            Some(n) if n < 2 => format!("the seed's view dropped to {n} provider{}", if n == 1 { "" } else { "s" }),
            _ => "the standby recovered between the recorder's looks, so no gap was seen".into(),
        };
        let alts = [
            format!("The seed's librarian publishes the signed demo/echo entry, and it reached the KV of {} as {CATALOGUE_KEY} during this step.", list(&saw_catalogue)),
            format!("No provider is live, so the fleet is below its floor of two; {first_elected} elects itself first (prov.self_election: elected)."),
            format!("An elected stem starts installing demo/echo from the signed catalogue ({start_rule}). The unit file declares a requirement for demo/echo as well as the floor, so either pass may start it: the demand pass (prov.demand_response) while no provider is live, the floor pass (prov.presence_floor) while fewer than two are. The chip is dashed while it installs."),
            "An install completes (prov.install: completed), its advertisement reaches the seed, and the seed calls demo/echo by discovery and gets hello stem back. The seed resolved two providers before the next step.".to_string(),
            format!("The example stops {}; {gap}.", names[victim]),
            if reheal_elected == standby {
                format!("{} elects itself and installs the same signed entry ({reheal_rule}); the seed resolves two providers again, neither of them {}.", names[standby], names[victim])
            } else {
                format!("{} elects itself, and {} completes an install of the same signed entry ({reheal_rule}); the seed resolves two providers again, neither of them {}.", names[reheal_elected], names[standby], names[victim])
            },
        ];
        Ok(Run { steps, alts: alts.to_vec(), events: lay.finish() })
    }

    /// A commit id from the environment, if it is set and looks like one.
    fn sha_env(name: &str) -> Option<String> {
        std::env::var(name).ok().filter(|v| !v.is_empty() && v.bytes().all(|b| b.is_ascii_hexdigit()))
    }

    /// The crate features this example was built with (the ones the wasm host declares).
    fn features() -> Vec<&'static str> {
        [
            ("stem", cfg!(feature = "stem")),
            ("gateway", cfg!(feature = "gateway")),
            ("llm", cfg!(feature = "llm")),
            ("object_store", cfg!(feature = "object_store")),
            ("compliance", cfg!(feature = "compliance")),
        ]
        .into_iter()
        .filter_map(|(f, on)| on.then_some(f))
        .collect()
    }

    /// Write `path` through a temporary file beside it, renamed into place; a failure leaves nothing at `path`.
    pub fn write_atomically(path: &Path, text: &str) -> Result<(), String> {
        if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
            std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        }
        let name = path.file_name().ok_or("--record needs a file name")?.to_string_lossy();
        let tmp = path.with_file_name(format!(".{name}.tmp"));
        std::fs::write(&tmp, text).map_err(|e| format!("{}: {e}", tmp.display()))?;
        std::fs::rename(&tmp, path).map_err(|e| {
            let _ = std::fs::remove_file(&tmp);
            format!("{}: {e}", path.display())
        })
    }

    fn list(names: &[String]) -> String {
        match names {
            [] => "no stem".into(),
            [one] => one.clone(),
            [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
        }
    }

    /// Observe every 100 ms until aborted. The lock is never held across an await.
    pub fn watch(r: Arc<Mutex<Recorder>>, seed: Arc<GossipAgent>, filter: CapFilter) -> tokio::task::JoinHandle<()> {
        tokio::spawn(async move {
            loop {
                r.lock().unwrap().observe(&seed, &filter);
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        })
    }

    /// Scene time: a cursor that advances by the vocabulary's timings as events are laid down.
    #[derive(Default)]
    struct Lay {
        events: Vec<(u64, usize, Value)>,
        t: u64,
        end: u64,
        last_msg: Option<(String, String, u64)>,
    }

    impl Lay {
        fn cursor(&self) -> u64 { self.t }

        fn push(&mut self, t: u64, mut e: Value, obs_ms: u64) {
            e["t"] = json!(t);
            e["obs_ms"] = json!(obs_ms);
            self.end = self.end.max(t);
            let n = self.events.len();
            self.events.push((t, n, e));
        }

        /// A glide; one from the same sender as the glide before it, of the same kind, fans out 120 ms later.
        fn msg(&mut self, kind: &str, from: &str, to: &str, extra: Value, obs_ms: u64) -> u64 {
            let t = match &self.last_msg {
                Some((k, f, lt)) if k == kind && f == from => lt + STAGGER_MS,
                _ => self.t,
            };
            let mut e = json!({"ev": "msg", "kind": kind, "from": from, "to": to});
            if let (Some(m), Some(x)) = (e.as_object_mut(), extra.as_object()) {
                m.extend(x.clone());
            }
            self.push(t, e, obs_ms);
            self.last_msg = Some((kind.into(), from.into(), t));
            self.t = self.t.max(t + GLIDE_MS);
            self.end = self.end.max(t + GLIDE_MS);
            t
        }

        fn state(&mut self, on: &str, extra: Value, obs_ms: u64) {
            let mut e = json!({"ev": "state", "on": on});
            if let (Some(m), Some(x)) = (e.as_object_mut(), extra.as_object()) {
                m.extend(x.clone());
            }
            let t = self.t;
            self.push(t, e, obs_ms);
            self.t += STATE_GAP_MS;
            self.last_msg = None;
        }

        /// The next step starts once every motion has ended and the last beat has been held.
        fn begin_step(&mut self) -> u64 {
            let t = self.t.max(self.end) + HOLD_MS;
            self.t = t + 100;
            self.last_msg = None;
            t
        }

        /// Events in time order (ties in the order laid down), numbered by `seq`.
        fn finish(mut self) -> Vec<Value> {
            self.events.sort_by_key(|(t, n, _)| (*t, *n));
            self.events.into_iter().enumerate().map(|(i, (_, _, mut e))| { e["seq"] = json!(i + 1); e }).collect()
        }
    }
}

#[cfg(test)]
mod tests {
    //! The recorder's checks, fed runs that go wrong (`cargo test -p mycelium-wasm-host --examples`; no node
    //! starts). Each would let a broken run through if its check were missing.
    use super::flow::{Obs, compose, write_atomically};
    use mycelium::NodeId;

    fn stems() -> Vec<NodeId> {
        (0..3).map(|i| NodeId::new("127.0.0.1", 9100 + i).unwrap()).collect()
    }
    fn d(stem: usize, rule: &str, reason: &str) -> Obs {
        Obs::Decision { stem, rule: rule.into(), reason: reason.into() }
    }
    /// A run that shows what the page claims: stem-0 and stem-1 install, stem-0 stops, stem-2 restores the floor.
    fn good() -> Vec<Obs> {
        let n = stems();
        vec![
            Obs::Catalogue(0), Obs::Catalogue(1), Obs::Catalogue(2),
            d(0, "prov.self_election", "elected"), d(0, "prov.demand_response", "unmet_demand_live"),
            d(1, "prov.self_election", "elected"), d(1, "prov.demand_response", "unmet_demand_live"),
            d(0, "prov.install", "completed"), d(1, "prov.install", "completed"),
            Obs::Providers(vec![0, 1]), Obs::Call(n[0].clone()), Obs::Reply(n[0].clone()),
            Obs::Stopped(n[0].clone()), Obs::Providers(vec![1]),
            d(2, "prov.self_election", "elected"), d(2, "prov.presence_floor", "below_floor"),
            d(2, "prov.install", "completed"), Obs::Providers(vec![1, 2]),
        ]
    }
    fn run(obs: Vec<Obs>) -> Result<super::flow::Run, String> {
        let timed: Vec<(u64, Obs)> = obs.into_iter().enumerate().map(|(i, o)| (i as u64 * 100, o)).collect();
        compose(&timed, &stems())
    }

    #[test]
    fn a_run_that_shows_every_step_passes() {
        let r = run(good()).unwrap();
        assert_eq!(r.steps.iter().map(|s| s.0).collect::<Vec<_>>(), [1, 2, 3, 4, 5, 6]);
        assert!(r.alts[2].contains("prov.demand_response: unmet_demand_live"), "{}", r.alts[2]);
        assert!(r.alts[5].contains("prov.presence_floor: below_floor"), "{}", r.alts[5]);
    }

    #[test]
    fn a_run_with_no_stop_fails() {
        let obs: Vec<Obs> = good().into_iter().filter(|o| !matches!(o, Obs::Stopped(_))).collect();
        assert!(run(obs).unwrap_err().contains("no stem was stopped"));
    }

    #[test]
    fn a_run_where_no_other_stem_reinstalls_fails() {
        let mut obs = good();
        obs.truncate(obs.len() - 2); // stem-2 elects and starts, but never completes
        obs.push(Obs::Providers(vec![1, 2]));
        assert!(run(obs).unwrap_err().contains("no other stem completed an install"));
    }

    #[test]
    fn a_run_whose_steps_come_out_of_order_fails() {
        // The stop is seen before any install completes: step 5 would come before step 4.
        let mut obs = good();
        let stop = obs.iter().position(|o| matches!(o, Obs::Stopped(_))).unwrap();
        let stopped = obs.remove(stop);
        obs.insert(7, stopped);
        assert!(run(obs).unwrap_err().contains("reached step 4 of 6"));
    }

    #[test]
    fn a_run_that_ends_with_the_stopped_stem_still_resolved_fails() {
        let mut obs = good();
        *obs.last_mut().unwrap() = Obs::Providers(vec![0, 2]);
        assert!(run(obs).unwrap_err().contains("not two providers without the stopped stem"));
    }

    #[test]
    fn a_run_that_never_met_the_floor_before_the_stop_fails() {
        let obs: Vec<Obs> = good().into_iter().map(|o| match o {
            Obs::Providers(p) if p == [0, 1] => Obs::Providers(vec![0]),
            o => o,
        }).collect();
        assert!(run(obs).unwrap_err().contains("never resolved two providers before a stem stopped"));
    }

    #[test]
    fn an_election_before_the_stop_is_not_the_re_heal() {
        // stem-2 elects before the stop and never again: step 6 must not be reached by it.
        let mut obs = good();
        let stop = obs.iter().position(|o| matches!(o, Obs::Stopped(_))).unwrap();
        let late: Vec<Obs> = obs.drain(stop + 2..).collect();
        obs.insert(stop, late[0].clone());
        obs.push(Obs::Providers(vec![1, 2]));
        assert!(run(obs).unwrap_err().contains("reached step 5"));
    }

    #[test]
    fn a_rule_the_wasm_host_does_not_have_fails() {
        let mut obs = good();
        obs.insert(3, d(1, "prov.no_such_rule", "made_up"));
        assert!(run(obs).unwrap_err().contains("prov.no_such_rule is not in the wasm host's rule table"));
    }

    #[test]
    fn a_trace_is_written_whole_or_not_at_all() {
        let dir = std::env::temp_dir().join(format!("first-stem-fleet-test-{}", std::process::id()));
        let path = dir.join("trace.jsonl");
        write_atomically(&path, "one\n").unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "one\n");
        // A path that cannot be written: nothing is left behind, not even the temporary file.
        let blocked = dir.join("blocked");
        std::fs::create_dir_all(blocked.join("x")).unwrap();
        assert!(write_atomically(&blocked, "two\n").is_err());
        let left: Vec<_> = std::fs::read_dir(&dir).unwrap().map(|e| e.unwrap().file_name()).collect();
        assert_eq!(left.len(), 2, "only the trace and the blocking directory remain: {left:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
