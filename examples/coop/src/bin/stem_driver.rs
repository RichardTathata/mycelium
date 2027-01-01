//! The stem-examples driver (design-time-tooling.md §16, X2): the roles a co-op demo keeps as code
//! when its dynamic roles are stem nodes fed the demo's declaration directory — the buffer, the
//! seeder, the worker, and the asserts. It prints the **same markers** the code run prints, so
//! `make examples-both-ways` can grep one contract twice.
//!
//! It is also the fleet's bootstrap seed (the stems are started with `-r <driver>:57000`), a plain
//! node on the suite's private network — no TLS, unlike the co-op's `spawn_depot`, which binds
//! 127.0.0.1 under a shared CA and cannot join a container fleet.
//!
//! Run by `docker/docker-compose.stem-examples.yml`; not meant to be run by hand.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use coop::common::Donation;
use mycelium::{CapFilter, GossipAgent, GossipConfig, NodeId};
use mycelium_tuple_space::{TupleConfig, TupleRole, TupleSpace};

const LANE: &str = "optimize";
const DONE: &str = "done";
const N: u64 = 4;
const INVOKE: &str = "cap.invoke/route/optimize";

async fn wait_until(secs: u64, mut cond: impl FnMut() -> bool) -> bool {
    let deadline = std::time::Instant::now() + Duration::from_secs(secs);
    while std::time::Instant::now() < deadline {
        if cond() {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    cond()
}

/// Start a stem as the container `name`, on the demo's network, which is private: so it is told that gossip without certificates is meant there, as the
/// compose file tells the others.
fn run_stem(name: &str, ip: &str, docker: &[&str], stem: &[&str]) -> std::io::Result<()> {
    let st = std::process::Command::new("docker")
        .args(["run", "-d", "--name", name, "--network", "mycelium-stem-net", "--ip", ip, "-e", "GOSSIP_ALLOW_PLAINTEXT_MESH=1"])
        .args(docker)
        .arg("mycelium-stem:test")
        .args(stem)
        .args(["--host", ip, "-p", "57000", "--tick-ms", "300"])
        .status()?;
    assert!(st.success(), "docker run {name}");
    Ok(())
}

/// [`wait_until`] for what the container `name` is to bring about. A container that has ended is not waited for, and if it does not come, its log says why.
async fn wait_for_stem(name: &str, secs: u64, what: &str, mut cond: impl FnMut() -> bool) {
    let ended = || {
        let out = std::process::Command::new("docker").args(["inspect", "-f", "{{.State.Running}}", name]).output();
        out.is_ok_and(|o| String::from_utf8_lossy(&o.stdout).trim() == "false")
    };
    let deadline = std::time::Instant::now() + Duration::from_secs(secs);
    while !cond() {
        let gone = ended();
        if gone || std::time::Instant::now() >= deadline {
            println!("── the log of {name} ──");
            let _ = std::process::Command::new("docker").args(["logs", "--tail", "60", name]).status();
            panic!("{what}: {}", if gone { format!("{name} has ended") } else { format!("not within {secs} s") });
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
}

fn live_optimizers(agent: &GossipAgent) -> Vec<NodeId> {
    let mut ids: Vec<NodeId> = agent
        .capabilities()
        .resolve(&CapFilter::new("route", "optimize").with_max_age(Duration::from_secs(20)))
        .into_iter()
        .map(|(id, _)| id)
        .collect();
    ids.sort_by_key(|id| id.to_string());
    ids
}

async fn optimize(agent: &Arc<GossipAgent>, node: &NodeId, payload: Bytes) -> Result<Bytes, Box<dyn std::error::Error>> {
    let mut last = None;
    for attempt in 1..=5u32 {
        match agent.service().rpc_call(node.clone(), INVOKE, payload.clone(), Duration::from_secs(5)).await {
            Ok(b) => return Ok(b),
            Err(e) => {
                println!("[driver] optimize attempt {attempt} failed ({e}); retrying");
                last = Some(e);
                tokio::time::sleep(Duration::from_millis(500)).await;
            }
        }
    }
    Err(last.expect("an error").into())
}

#[tokio::main(flavor = "multi_thread", worker_threads = 4)]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    tracing_subscriber::fmt().with_max_level(tracing::Level::WARN).init();
    let demo = std::env::args().nth(1).unwrap_or_default();
    let host = std::env::var("STEM_DRIVER_HOST").unwrap_or_else(|_| "127.0.0.1".into());
    let port: u16 = std::env::var("STEM_PORT").ok().and_then(|p| p.parse().ok()).unwrap_or(57000);
    let mut cfg = GossipConfig::default();
    cfg.apply_env_overrides()?;
    cfg.bind_address = host.clone();
    cfg.bind_port = port;
    let agent = Arc::new(GossipAgent::new(NodeId::new(&host, port)?, cfg));
    agent.start().await?;
    println!("[driver] up at {host}:{port} — the fleet's bootstrap seed; demo {demo:?}");

    match demo.as_str() {
        "provisioning" => provisioning(agent).await,
        "catalog" => catalog(agent).await,
        "catalog_store" => catalog_store(agent).await,
        "mcp_toolgrowth" => mcp_toolgrowth(agent).await,
        "model_deploy" => model_deploy(agent).await,
        "reheal_deploy" => reheal_deploy(agent).await,
        "llm_agent" => llm_agent(agent).await,
        other => Err(format!("unknown demo {other:?} (provisioning | catalog | mcp_toolgrowth)").into()),
    }
}

/// The provisioning demo with provider-a and provider-b as stem nodes: buffer, seed, drain, kill
/// the active provider for real, drain again. Same markers as `examples/coop/src/bin/provisioning.rs`.
async fn provisioning(agent: Arc<GossipAgent>) -> Result<(), Box<dyn std::error::Error>> {
    let providers: HashMap<String, String> = std::env::var("STEM_PROVIDERS")
        .unwrap_or_default()
        .split(',')
        .filter_map(|kv| kv.split_once('=').map(|(ip, name)| (ip.to_string(), name.to_string())))
        .collect();
    let ts = TupleSpace::new(Arc::clone(&agent), {
        let mut tuples = TupleConfig::default();
        tuples.namespace = Arc::from("rescue");
        tuples.role = TupleRole::Primary;
        tuples.persist = false;
        tuples
    }).await?;
    assert!(wait_until(60, || agent.peers().len() >= 2).await, "both provider stems must peer with the driver");
    println!("[phase 1] two stem providers peered; seeding {N} donations into lane '{LANE}' — no route/optimize provider exists yet");
    for id in 1..=N {
        ts.put(LANE, Donation::new(id, "borough-market", "surplus produce", "southwark").to_bytes()).await?;
    }
    let _req = agent.capabilities().declare_requirement(CapFilter::new("route", "optimize"), Duration::from_secs(600));
    assert!(wait_until(90, || !live_optimizers(&agent).is_empty()).await, "a stem must self-provision route/optimize from the declared requirement");
    println!("[phase 2] route/optimize self-provisioned by a stem node (WASM pulled from the library, verified, serving)");
    for _ in 0..N {
        let (id, payload) = ts.take(LANE, Duration::from_secs(10)).await?;
        let node = live_optimizers(&agent).into_iter().next().ok_or("no route/optimize provider")?;
        let out = optimize(&agent, &node, payload.clone()).await?;
        assert_eq!(out, payload, "the optimizer echoes (the fixture component)");
        ts.complete(id, DONE, out).await?;
    }
    let done1 = ts.depth(Some(DONE)).await?.first().map(|s| s.depth).unwrap_or(0);
    assert_eq!(done1 as u64, N, "wave 1 fully optimized");
    println!("[phase 2] worker drained wave 1 → {done1} donations optimized");

    let active = live_optimizers(&agent).into_iter().next().expect("a live optimizer");
    let active_ip = active.to_socket_addr().ip().to_string();
    let container = providers.get(&active_ip).cloned().unwrap_or_else(|| panic!("no container mapped for {active_ip} in STEM_PROVIDERS"));
    println!("[phase 3] killing the active optimizer ({container}); its capability evaporates …");
    let st = std::process::Command::new("docker").args(["kill", &container]).status()?;
    assert!(st.success(), "docker kill {container}");
    for id in (N + 1)..=(2 * N) {
        ts.put(LANE, Donation::new(id, "spitalfields", "surplus bread", "tower-hamlets").to_bytes()).await?;
    }
    assert!(wait_until(120, || live_optimizers(&agent).iter().any(|id| *id != active)).await,
        "the standby stem must re-provision route/optimize after the active one dies");
    println!("[phase 3] standby re-provisioned route/optimize — capability restored with no coordinator");
    for _ in 0..N {
        let (id, payload) = ts.take(LANE, Duration::from_secs(10)).await?;
        let node = live_optimizers(&agent).into_iter().find(|n| *n != active).ok_or("no live standby")?;
        let out = optimize(&agent, &node, payload).await?;
        ts.complete(id, DONE, out).await?;
    }
    let done2 = ts.depth(Some(DONE)).await?.first().map(|s| s.depth).unwrap_or(0);
    assert_eq!(done2 as u64, 2 * N, "both waves fully optimized across the failover");
    println!("[phase 3] worker drained wave 2 → {done2} donations optimized in total");

    wave3(&agent, &ts, &providers, &active).await?;
    println!("\nAll assertions passed — buffered, self-provisioned (WASM, from stem nodes fed the declaration directory), drained, self-healed across a provider death, and a proposed v2 shadowed then accepted (D20).");
    agent.shutdown().await;
    Ok(())
}

/// Wave 3 (D20) as stems: an agent proposes v2, the stems shadow it, a stranger's acceptance
/// changes nothing, the reviewer's promotes it, the operator retires v1, the incumbents die, and
/// the late provider-c serves the accepted v2.
async fn wave3(
    agent: &Arc<GossipAgent>,
    ts: &TupleSpace,
    providers: &HashMap<String, String>,
    killed: &NodeId,
) -> Result<(), Box<dyn std::error::Error>> {
    use mycelium::PairKey;
    use mycelium::Capability;
    use mycelium_wasm_host::{Audience, publish_installable, shadow_name, ArtifactId, FsLibrarySource, InstallableEntry, Manifest, MANIFEST_FILE};
    const V1: &[u8] = include_bytes!("../../../../mycelium-wasm-host/tests/fixtures/echo_component.wasm");
    const V2: &[u8] = include_bytes!("../../../../mycelium-wasm-host/tests/fixtures/unit_convert_component.wasm");
    let (agent_key, reviewer, stranger) =
        (PairKey::for_demo(0x43), PairKey::for_demo(0x44), PairKey::for_demo(0x45));
    let lib = std::path::Path::new("/lib");

    // Settle: the killed provider's advertisement ages out; what remains are the incumbents.
    assert!(wait_until(60, || !live_optimizers(agent).contains(killed)).await, "the killed provider ages out");
    let incumbents = live_optimizers(agent);
    assert!(!incumbents.is_empty(), "an incumbent serves route/optimize");
    let c_ip = std::env::var("STEM_PROVIDER_C_IP").unwrap_or_else(|_| "172.40.0.14".into());
    let c_node = NodeId::new(&c_ip, 57000)?;
    println!("[phase 4] incumbent(s): {}; provider-c comes online …", incumbents.iter().map(|n| n.to_string()).collect::<Vec<_>>().join(", "));
    run_stem("mycelium-stem-provider-c", &c_ip, &["-v", "mycelium-stem-lib:/lib"],
        &["--units", "/repo/examples/units/provisioning/provider-c.toml", "--library", "/lib",
          "-r", &format!("{}:57000", std::env::var("STEM_DRIVER_HOST").unwrap_or_default())])?;
    wait_for_stem("mycelium-stem-provider-c", 60, "provider-c peers", || agent.peers().contains(&c_node)).await;

    // The agent's proposal: the bytes into the library (blobs only — the manifest is the
    // operator's), the signed proposed line into the catalogue.
    let v2_id = FsLibrarySource::open(lib)?.store(V2)?;
    assert_eq!(v2_id, ArtifactId::of(V2));
    let proposal = InstallableEntry::new(Capability::new("route", "optimize"), v2_id)
        .with_cost(V2.len() as u64, 1)
        .as_proposed()
        .valid_for_days(365).signed_by(&agent_key).unwrap();
    assert!(publish_installable(&agent.kv(), &proposal));
    println!("[phase 4] an agent published a PROPOSED v2 under its own key");
    let shadow = CapFilter::new("route", shadow_name("optimize"));
    assert!(wait_until(60, || !agent.capabilities().resolve(&shadow).is_empty()).await,
        "the proposal loads into the shadow lane (route/optimize.shadow)");
    assert_eq!(live_optimizers(agent), incumbents, "route/optimize resolves the incumbent(s) only — a shadow is never a provider");
    println!("[phase 4] v2 is live in the shadow lane; route/optimize still resolves only the incumbent(s)");

    // Wave 3a: the incumbents serve the whole wave; the shadow is compared on a sample by name.
    for id in (2 * N + 1)..=(3 * N) {
        ts.put(LANE, Donation::new(id, "new-covent-garden", "surplus veg", "wandsworth").to_bytes()).await?;
    }
    let mut served = 0u64;
    for _ in 0..N {
        let (id, payload) = ts.take(LANE, Duration::from_secs(10)).await?;
        let node = live_optimizers(agent).into_iter().next().ok_or("no optimizer")?;
        assert!(incumbents.contains(&node));
        let out = optimize(agent, &node, payload).await?;
        ts.complete(id, DONE, out).await?;
        served += 1;
    }
    let (shadow_node, _) = agent.capabilities().resolve(&shadow).into_iter().next().expect("a shadow");
    let sample = Bytes::from_static(br#"{"kg": 1500}"#);
    let shadow_kind = format!("cap.invoke/route/{}", shadow_name("optimize"));
    let shadow_out = agent.service().rpc_call(shadow_node, shadow_kind, sample.clone(), Duration::from_secs(5)).await?;
    assert!(shadow_out.starts_with(b"{\"tonnes\""), "the shadow is the v2 component: {shadow_out:?}");
    println!("[phase 4] wave 3a: {served}/{N} served by the incumbent(s); the shadow answered a sample with {:?}", String::from_utf8_lossy(&shadow_out));

    // A stranger's acceptance changes nothing.
    assert!(publish_installable(&agent.kv(), &proposal.clone().accepted_by(&stranger, Audience::any_fleet())?));
    tokio::time::sleep(Duration::from_millis(2000)).await;
    assert_eq!(live_optimizers(agent), incumbents, "a forged acceptance does not promote the proposal");
    assert!(!agent.capabilities().resolve(&shadow).is_empty(), "still a shadow under a forged acceptance");
    println!("[phase 4] a stranger's acceptance was published: still a shadow, incumbent unchanged");

    // The reviewer's acceptance promotes it; the operator retires v1 from the manifest, and the
    // librarian tombstones its catalogue line.
    assert!(publish_installable(&agent.kv(), &proposal.clone().accepted_by(&reviewer, Audience::any_fleet())?));
    assert!(wait_until(30, || agent.capabilities().resolve(&shadow).is_empty()).await, "accepted: the shadow is withdrawn");
    let manifest_path = lib.join(MANIFEST_FILE);
    let m = Manifest::load(&manifest_path)?;
    let v1_id = ArtifactId::of(V1);
    let v1_key = m.entries().iter().find(|e| e.artifact == v1_id).map(|e| e.kv_key()).ok_or("v1 in the manifest")?;
    Manifest::from_entries(m.entries().iter().filter(|e| e.artifact != v1_id).cloned().collect()).save(&manifest_path)?;
    assert!(wait_until(30, || agent.kv().get(&v1_key).is_none()).await, "the librarian tombstones the retired v1 line");
    println!("[phase 4] the reviewer accepted v2 and the operator retired v1: shadow withdrawn; killing the incumbent(s) …");
    for node in &incumbents {
        let ip = node.to_socket_addr().ip().to_string();
        let name = providers.get(&ip).cloned().ok_or("no container mapped for an incumbent")?;
        let st = std::process::Command::new("docker").args(["kill", &name]).status()?;
        assert!(st.success(), "docker kill {name}");
    }

    // Wave 3b: only provider-c is left, and the only loadable entry is the accepted v2.
    for id in (3 * N + 1)..=(4 * N) {
        ts.put(LANE, Bytes::from(format!(r#"{{"kg": {}}}"#, id * 250))).await?;
    }
    assert!(wait_until(120, || live_optimizers(agent) == vec![c_node.clone()]).await,
        "provider-c must provision the ACCEPTED v2 to serve wave 3b");
    let mut tonnes = 0u64;
    for _ in 0..N {
        let (id, payload) = ts.take(LANE, Duration::from_secs(10)).await?;
        let out = optimize(agent, &c_node, payload).await?;
        if out.starts_with(b"{\"tonnes\"") {
            tonnes += 1;
        }
        ts.complete(id, DONE, out).await?;
    }
    assert_eq!(tonnes, N, "wave 3b is served by the accepted v2 — its replies say so");
    println!("[phase 4] wave 3b: {tonnes}/{N} served by the accepted v2 on provider-c — shadow-then-accept complete");
    Ok(())
}

/// The catalog demo with the librarian and the installer as stem nodes: the driver is the caller.
/// Phases 1–4 of `examples/coop/src/bin/catalog.rs`, then phase 6 as stems: the librarian is
/// killed and a late stem, started here on the suite's network, installs from the installer's
/// re-served cache.
async fn catalog(agent: Arc<GossipAgent>) -> Result<(), Box<dyn std::error::Error>> {
    assert!(wait_until(60, || agent.peers().len() >= 2).await, "the librarian and installer stems must peer with the driver");
    assert!(wait_until(60, || !agent.capabilities().resolve(&CapFilter::new("artifact", "librarian")).is_empty()).await,
        "the librarian stem advertises artifact/librarian");
    println!("[phase 1] librarian stem up (serving the signed library); installer stem up (hosting, no library of its own)");
    let _req = agent.capabilities().declare_requirement(CapFilter::new("route", "optimize"), Duration::from_secs(600));
    assert!(wait_until(120, || !live_optimizers(&agent).is_empty()).await,
        "the installer stem must discover the librarian, pull route/optimize over the mesh, verify and serve it");
    let node = live_optimizers(&agent).into_iter().next().expect("a provider");
    println!("[phase 2] route/optimize provisioned on {node} — pulled from the librarian over the mesh, verified by content address and provenance");
    let out = optimize(&agent, &node, Bytes::from_static(b"route me")).await?;
    assert_eq!(out.as_ref(), b"route me", "the installed component serves");
    println!("[phase 3] the caller invoked the installed optimizer and got its answer");

    // Phase 6 as stems: the origin dies, a late joiner installs from the peer's cache.
    let librarian = std::env::var("STEM_LIBRARIAN_CONTAINER").unwrap_or_else(|_| "mycelium-stem-librarian".into());
    let late_ip = std::env::var("STEM_LATE_IP").unwrap_or_else(|_| "172.40.0.23".into());
    let installer_ip = std::env::var("STEM_INSTALLER_IP").unwrap_or_else(|_| "172.40.0.22".into());
    // The installer advertises itself as a cache holder once its cache holds the bytes.
    assert!(wait_until(60, || agent.capabilities().resolve(&CapFilter::new("artifact", "librarian")).len() >= 2).await,
        "the installer stem re-serves its verified cache (a second artifact/librarian holder)");
    println!("[phase 4] killing the librarian ({librarian}); the installer's cache is the only holder left …");
    let st = std::process::Command::new("docker").args(["kill", &librarian]).status()?;
    assert!(st.success(), "docker kill {librarian}");
    run_stem("mycelium-stem-late", &late_ip, &[],
        &["--units", "/repo/examples/units/catalog/late.toml", "-r", &format!("{installer_ip}:57000")])?;
    println!("[phase 5] a late stem joined at {late_ip}, wanting a second optimizer");
    let late_node = NodeId::new(&late_ip, 57000)?;
    wait_for_stem("mycelium-stem-late", 120, "the late joiner must install route/optimize from the installer's peer cache",
        || live_optimizers(&agent).contains(&late_node)).await;
    let out = optimize(&agent, &late_node, Bytes::from_static(b"late route")).await?;
    assert_eq!(out.as_ref(), b"late route");
    println!("[late] joined after the origin died — installed from a peer cache and ran it");
    println!("\nAll assertions passed — runtime-read bytes → signed library → librarian stem → discovered pull → provisioned on an installer stem → served → origin killed → late stem installed from a peer cache.");
    agent.shutdown().await;
    Ok(())
}

/// The catalog demo with the library in an object store (zero-gaps Z1): the librarian stem reads
/// the manifest from the store, the installer stem's byte source is the store URL, and the caller
/// (this driver) gets the installed component's answer — no library directory on any node.
async fn catalog_store(agent: Arc<GossipAgent>) -> Result<(), Box<dyn std::error::Error>> {
    assert!(wait_until(60, || agent.peers().len() >= 2).await, "the librarian and installer stems must peer with the driver");
    assert!(wait_until(90, || !agent.capabilities().resolve(&CapFilter::new("artifact", "librarian")).is_empty()).await,
        "the librarian stem advertises artifact/librarian (its manifest read from the store)");
    println!("[phase 1] librarian stem up over the store; installer stem up, its source the store URL");
    let _req = agent.capabilities().declare_requirement(CapFilter::new("route", "optimize"), Duration::from_secs(600));
    assert!(wait_until(180, || !live_optimizers(&agent).is_empty()).await,
        "the installer stem must stage route/optimize from the store by ranged pull, verify and serve it");
    let node = live_optimizers(&agent).into_iter().next().expect("a provider");
    println!("[phase 2] route/optimize provisioned on {node} — pulled from the object store, verified by content address and provenance");
    let out = optimize(&agent, &node, Bytes::from_static(b"route me")).await?;
    assert_eq!(out.as_ref(), b"route me", "the installed component serves");
    println!("[phase 3] the caller invoked the installed optimizer and got its answer");
    println!("\nAll assertions passed — a library in an object store → a librarian reading the manifest from it → an installer whose source is the store → provisioned and served.");
    agent.shutdown().await;
    Ok(())
}

/// The llm_agent demo's subject with real artifacts: the driver is the agent. It finds the declared
/// units, declares its need for the vector-search dataset and watches n-1 install it through the
/// real loading tier, waits for n-2's served `llm/inference`, and routes a prompt.
async fn llm_agent(agent: Arc<GossipAgent>) -> Result<(), Box<dyn std::error::Error>> {
    use mycelium_reason::{InferenceRouter, ModelQuery, RouterConfig};
    assert!(wait_until(60, || agent.peers().len() >= 4).await, "n-0, n-1, n-2 and the librarian peer with the agent");
    for (ns, name) in [("data", "realtime"), ("compute", "cpu")] {
        assert!(wait_until(60, || !agent.capabilities().resolve(&CapFilter::new(ns, name)).is_empty()).await,
            "{ns}/{name} is advertised from its unit file");
    }
    println!("[agent] config-driven capabilities are up: data/realtime (n-0), compute/cpu (n-1)");
    // Zero-gaps Z4: the four tools are components the tool nodes host — they arrive over the mesh,
    // the runtime bridges them as MCP tools with the schema each describes, and the agent calls them.
    let tool_offered = |a: &GossipAgent, tool: &str| -> Option<NodeId> {
        a.kv().scan_prefix(&format!("tools/{tool}/")).into_iter().find_map(|(key, _)| key.strip_prefix(&format!("tools/{tool}/")).and_then(|n| n.parse().ok()))
    };
    for tool in ["weather", "ping", "search", "calculate"] {
        assert!(wait_until(120, || tool_offered(&agent, tool).is_some()).await, "the stem hosting tool/{tool} must install the component and bridge it as an MCP tool");
        if let Some(raw) = agent.kv().get(&format!("tools/{tool}/{}", tool_offered(&agent, tool).unwrap())) {
            let schema: serde_json::Value = serde_json::from_slice(&raw)?;
            // The value is the arguments' JSON Schema itself (ER23; it was a `{description, inputSchema}` envelope).
            assert!(schema["properties"].is_object() && !schema["properties"].as_object().unwrap().is_empty(),
                "tool/{tool} publishes the schema it describes for itself, not the generic one: {schema}");
        }
    }
    println!("[agent] all four tools are offered by stems, each with its own schema — calling two of them over MCP");
    let call_tool = |tool: &'static str, args: serde_json::Value| {
        let agent = Arc::clone(&agent);
        async move {
            let provider = tool_offered(&agent, tool).expect("a provider");
            let call = serde_json::json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": tool, "arguments": args}});
            let mut reply = None;
            for attempt in 1..=5u32 {
                match agent.service().rpc_call(provider.clone(), "mcp.invoke", call.to_string().into_bytes(), Duration::from_secs(10)).await {
                    Ok(r) => { reply = Some(r); break; }
                    Err(e) => { println!("[agent] {tool} attempt {attempt} failed ({e}); retrying"); tokio::time::sleep(Duration::from_millis(500)).await; }
                }
            }
            let resp: serde_json::Value = serde_json::from_slice(&reply.expect("an MCP reply")).expect("json");
            resp["result"]["content"][0]["text"].as_str().unwrap_or("").to_string()
        }
    };
    let calc = call_tool("calculate", serde_json::json!({"expression": "330 * 1024"})).await;
    assert!(calc.contains("337920"), "calculate must answer 330 × 1024 from inside the component — got {calc}");
    let weather = call_tool("weather", serde_json::json!({"city": "Bristol"})).await;
    assert!(weather.contains("Bristol") && weather.contains("temp_c"), "weather must answer for the city — got {weather}");
    println!("[agent] calculate → {calc}");
    println!("[agent] weather   → {weather}");

    // The dataset is wanted, not deployed: the demand pulls it in, and the loading tier says how far.
    let _need = agent.capabilities().declare_requirement(CapFilter::new("data", "vector-search"), Duration::from_secs(900));
    println!("[agent] declared a need for data/vector-search; watching the loading tier …");
    let mut seen_pct: Vec<i64> = Vec::new();
    let deadline = std::time::Instant::now() + Duration::from_secs(180);
    while agent.capabilities().resolve(&CapFilter::new("data", "vector-search")).is_empty() {
        for (_, cap) in agent.capabilities().resolve(&CapFilter::new("data", "loading")) {
            if let Some(mycelium::CapValue::Integer(p)) = cap.attributes.get("pct")
                && !seen_pct.contains(p)
            {
                seen_pct.push(*p);
                println!("[agent]   data/loading pct={p}");
            }
        }
        assert!(std::time::Instant::now() < deadline, "n-1 must install data/vector-search on demand");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    println!("[agent] data/vector-search is live — installed on demand from the library (loading steps seen: {seen_pct:?})");

    assert!(wait_until(300, || !agent.capabilities().resolve(&CapFilter::new("llm", "inference")).is_empty()).await,
        "n-2 must deploy the model into its Ollama and serve llm/inference");
    let router = InferenceRouter::new(Arc::clone(&agent), RouterConfig::default());
    let routed = router
        .call(&ModelQuery::new("inference"), "Once upon a time, a co-op agent planned the day's rescue runs,", &HashMap::new(), None)
        .await?;
    assert!(!routed.output.trim().is_empty(), "the served model generated real tokens");
    println!("[agent] llm/inference (n-2) answers: “{}”", routed.output.trim());
    println!("\nAll assertions passed — config-driven capabilities, a dataset installed on demand through the real loading tier, and a model deployed and served by declaration, used by the agent.");
    agent.shutdown().await;
    Ok(())
}

/// The reheal demo as stems: the origin deploys and serves `llm/storyteller`; the driver routes real
/// inference, starts the survivor, kills the origin, and routes again — the survivor reheals the
/// deployment into its own Ollama, serves the skill, and answers.
async fn reheal_deploy(agent: Arc<GossipAgent>) -> Result<(), Box<dyn std::error::Error>> {
    use mycelium_reason::{InferenceRouter, ModelQuery, RouterConfig};
    let (origin_ip, origin_name) = std::env::var("STEM_ORIGIN")?
        .split_once('=')
        .map(|(a, b)| (a.to_string(), b.to_string()))
        .ok_or("STEM_ORIGIN is ip=container")?;
    let survivor_ip = std::env::var("STEM_SURVIVOR_IP")?;
    let origin = NodeId::new(&origin_ip, 57000)?;
    let survivor = NodeId::new(&survivor_ip, 57000)?;
    let router = InferenceRouter::new(Arc::clone(&agent), RouterConfig::default());
    let q = ModelQuery::new("storyteller");
    let prompt = "Once upon a time, on the night of the great surplus-bread rescue,";

    assert!(wait_until(60, || agent.peers().len() >= 2).await, "the librarian and the origin peer with the driver");
    println!("[app] waiting for llm/storyteller: the origin places the weights and the profile, activates them into its Ollama, and serves …");
    assert!(wait_until(300, || agent.capabilities().resolve(&CapFilter::new("llm", "storyteller")).iter().any(|(n, _)| *n == origin)).await,
        "the origin must serve llm/storyteller");
    let first = router.call(&q, prompt, &HashMap::new(), None).await?;
    assert!(!first.output.trim().is_empty(), "the origin generated real tokens");
    assert_eq!(first.provider, origin, "the first story came from the origin");
    println!("[app] the origin speaks: “{}”", first.output.trim());

    // The survivor joins late: the floor is met, so it idles.
    run_stem("mycelium-stem-survivor", &survivor_ip, &["-v", "mycelium-stem-lib:/lib", "-e", "OLLAMA_HOST=http://172.40.0.56:11434"],
        &["--units", "/repo/examples/units/reheal_deploy/survivor.toml", "--library", "/lib",
          "-r", &format!("{}:57000", std::env::var("STEM_DRIVER_HOST").unwrap_or_default())])?;
    wait_for_stem("mycelium-stem-survivor", 60, "the survivor peers", || agent.peers().contains(&survivor)).await;
    println!("[app] the survivor joined and idles — one deployment is the floor, and the origin holds it");

    println!("[app] killing the origin ({origin_name}) …");
    let st = std::process::Command::new("docker").args(["kill", &origin_name]).status()?;
    assert!(st.success(), "docker kill {origin_name}");
    let deadline = std::time::Instant::now() + Duration::from_secs(360);
    let second = loop {
        if let Ok(r) = router.call(&q, prompt, &HashMap::new(), None).await
            && r.provider == survivor
            && !r.output.trim().is_empty()
        {
            break r;
        }
        assert!(std::time::Instant::now() < deadline,
            "the survivor must reheal the deployment (install, activate into its own Ollama, serve) and answer");
        tokio::time::sleep(Duration::from_secs(2)).await;
    };
    println!("[app] after the origin died, the survivor speaks: “{}”", second.output.trim());
    println!("\nAll assertions passed — a governed model deployed by a stem, served by declaration, rehealed onto the survivor after the origin died, and routed inference answered from both.");
    agent.shutdown().await;
    Ok(())
}

/// The model demo with the librarian and the model host as stems and a pinned Ollama: the driver
/// is the app. The capability goes live only once the model host's `[[activation]]` (D21) created
/// the model in Ollama; the driver checks the governed SYSTEM prompt and generates real tokens.
async fn model_deploy(agent: Arc<GossipAgent>) -> Result<(), Box<dyn std::error::Error>> {
    let ollama = std::env::var("OLLAMA_HOST").map_err(|_| "OLLAMA_HOST must name the suite's Ollama")?;
    let post = |path: &str, body: &str| -> Result<serde_json::Value, Box<dyn std::error::Error>> {
        let out = std::process::Command::new("curl")
            .args(["-sf", &format!("{ollama}{path}"), "-H", "Content-Type: application/json", "-d", body])
            .output()?;
        if !out.status.success() {
            return Err(format!("POST {path} failed: {}", String::from_utf8_lossy(&out.stderr)).into());
        }
        Ok(serde_json::from_slice(&out.stdout)?)
    };
    assert!(wait_until(60, || agent.peers().len() >= 2).await, "the librarian and model-host stems peer with the driver");
    let _req = agent.capabilities().declare_requirement(CapFilter::new("llm", "storyteller"), Duration::from_secs(900));
    println!("[app] needs llm/storyteller; the model host places the weights and the profile and activates them …");
    assert!(wait_until(300, || !agent.capabilities().resolve(&CapFilter::new("llm", "storyteller")).is_empty()).await,
        "llm/storyteller must go live: weights and profile placed, the profile rendered and created in Ollama, the probe passing");
    println!("[app] llm/storyteller is live — the model host's activation created the model in Ollama");
    let show = post("/api/show", r#"{"model":"coop-storyteller"}"#)?;
    let system = show["system"].as_str().unwrap_or_default().to_string();
    assert!(system.contains("newsletter storyteller"), "the deployed PROFILE's SYSTEM prompt is what Ollama runs: {show}");
    println!("[app] Ollama runs the governed SYSTEM prompt: {system:?}");
    let story = post(
        "/api/generate",
        r#"{"model":"coop-storyteller","prompt":"Once upon a time, on the night of the great surplus-bread rescue,","stream":false,"options":{"num_predict":48}}"#,
    )?;
    let text = story["response"].as_str().unwrap_or_default().trim().to_string();
    assert!(!text.is_empty(), "the deployed model generated real tokens: {story}");
    println!("\n[app] the deployed model speaks:\n      “{text}”\n");
    println!("All assertions passed — a real model (weights + governed profile) published, placed by a stem, activated into Ollama by its declaration, and generated real tokens.");
    agent.shutdown().await;
    Ok(())
}

/// The tool-growth demo with the library and the tool-host as stem nodes: the driver is the
/// agent. The installed `tool/unit-convert` component is bridged as an MCP tool by the stem's
/// runtime; the agent declares the need, finds the tool in KV, and calls it over `mcp.invoke`.
async fn mcp_toolgrowth(agent: Arc<GossipAgent>) -> Result<(), Box<dyn std::error::Error>> {
    const TOOL: &str = "unit-convert";
    assert!(wait_until(60, || agent.peers().len() >= 2).await, "the library and tool-host stems must peer with the driver");
    let tool_offered = |a: &GossipAgent| -> Option<NodeId> {
        a.kv().scan_prefix(&format!("tools/{TOOL}/")).into_iter().find_map(|(key, _)| {
            key.strip_prefix(&format!("tools/{TOOL}/")).and_then(|n| n.parse().ok())
        })
    };
    assert!(tool_offered(&agent).is_none(), "the tool is not offered before it's needed");
    println!("[llm-agent] '{TOOL}' is not in the fabric yet — declaring the requirement");
    let _req = agent.capabilities().declare_requirement(CapFilter::new("tool", TOOL), Duration::from_secs(600));
    assert!(wait_until(120, || tool_offered(&agent).is_some()).await,
        "the tool-host stem must install the component and bridge it as an MCP tool once demand appears");
    let provider = tool_offered(&agent).expect("a tool provider node");
    println!("[llm-agent] '{TOOL}' is now offered by {provider} — the converter code arrived over the mesh; invoking it over MCP");
    let call = serde_json::json!({
        "jsonrpc": "2.0", "id": 1, "method": "tools/call",
        "params": {"name": TOOL, "arguments": {"kg": 5000.0}},
    });
    let mut reply = None;
    for attempt in 1..=5u32 {
        match agent.service().rpc_call(provider.clone(), "mcp.invoke", call.to_string().into_bytes(), Duration::from_secs(10)).await {
            Ok(r) => { reply = Some(r); break; }
            Err(e) => { println!("[llm-agent] invoke attempt {attempt} failed ({e}); retrying"); tokio::time::sleep(Duration::from_millis(500)).await; }
        }
    }
    let reply = reply.ok_or("MCP invoke reply after retries")?;
    let resp: serde_json::Value = serde_json::from_slice(&reply)?;
    let text = resp["result"]["content"][0]["text"].as_str().unwrap_or("").to_string();
    println!("[llm-agent] MCP tool returned: {text}");
    assert!(text.contains('5') && text.contains("tonnes"), "the converter must report 5 tonnes for 5000 kg — got {resp}");
    println!("\nAll assertions passed — the tool was missing, the need was declared, a stem installed the component and bridged it as an MCP tool, and the agent used it.");
    agent.shutdown().await;
    Ok(())
}
