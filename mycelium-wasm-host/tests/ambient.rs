//! SR3 (`docs/plans/external-security-review-2026-12-17.md`, decided 2026-12-18): **what a hosted component is
//! granted beyond its host functions, pinned.** The WASI context a component runs in (`HostState::new`,
//! `WasiCtxBuilder::new().build()`) grants no filesystem, environment, arguments or network — until now that was true
//! by the dependency's defaults, and no test said so — and it grants the wall and monotonic clocks and the secure random
//! source, which `host.component_no_ambient` states rather than narrows. A change to either side changes a test here,
//! in the open.
//!
//! The guest is `tests/fixtures/ambient_probe_component.wasm`, built from `tests/fixtures/ambient-probe-component/`
//! (committed, so CI needs no wasm toolchain; regenerate with its `build.sh`). It answers one line per probe,
//! `name=ok:<detail>` or `name=err:<detail>`.

use mycelium::{GossipAgent, GossipConfig, NodeId};
use mycelium_wasm_host::{HostState, WasmHost};
use std::collections::BTreeMap;
use std::sync::Arc;

const AMBIENT_PROBE: &[u8] = include_bytes!("fixtures/ambient_probe_component.wasm");

async fn live_agent() -> Arc<GossipAgent> {
    for _ in 0..16 {
        let port = mycelium::test_util::alloc_port();
        let id = NodeId::new("127.0.0.1", port).unwrap();
        let mut cfg = GossipConfig::default();
        cfg.bind_port = port;
        let agent = Arc::new(GossipAgent::new(id, cfg));
        if agent.start().await.is_ok() {
            return agent;
        }
    }
    panic!("could not bind a gossip port after 16 attempts");
}

/// Run the probe once in a fresh instance, with `port` as the loopback port it tries to connect to — on a blocking
/// thread, as the serve loop runs a guest call (a granted WASI filesystem or socket call blocks on its own runtime).
async fn probe(agent: &Arc<GossipAgent>, port: u16) -> BTreeMap<String, (bool, String)> {
    let agent = Arc::clone(agent);
    tokio::task::spawn_blocking(move || probe_blocking(&agent, port)).await.expect("the probe thread")
}

fn probe_blocking(agent: &GossipAgent, port: u16) -> BTreeMap<String, (bool, String)> {
    let host = WasmHost::new().expect("engine");
    let state = HostState::new(agent.node_id().clone(), "probe", agent.kv(), agent.mesh());
    let mut instance = host.instantiate(AMBIENT_PROBE, state).expect("the probe instantiates");
    let out = instance.invoke("probe", port.to_string().into_bytes()).expect("no host trap").expect("the probe answers");
    String::from_utf8(out)
        .expect("utf-8")
        .lines()
        .map(|l| {
            let (name, rest) = l.split_once('=').expect("name=…");
            let (state, detail) = rest.split_once(':').expect("ok|err:…");
            (name.to_string(), (state == "ok", detail.to_string()))
        })
        .collect()
}

/// SR3, planned test: a guest that lists `/`, reads a file, reads its environment or arguments, connects a TCP socket
/// to a loopback port that is listening, or resolves a name, gets nothing — and the listener sees no connection.
/// Seen failing first against plants in `HostState::new`'s builder, each copied back after: `.inherit_env()` (`env`
/// read the host's variables); `.preopened_dir(…, "/", FsPerms::ReadOnly)` over a directory holding
/// `ambient-probe.txt` (`readdir` and `file` succeeded); `.inherit_network().allow_tcp(true)` (`tcp` connected); and
/// `.inherit_network().allow_ip_name_lookup(true)` (`dns` resolved). The network has **two** locks in wasmtime-wasi 51:
/// the address check (`inherit_network` opens it) and the TCP use (`allow_tcp`); with either alone the connect is still
/// refused, so neither plant on its own fails this test.
#[tokio::test]
async fn a_guest_opening_a_file_or_socket_or_reading_env_gets_nothing() {
    let agent = live_agent().await;
    let port = mycelium::test_util::alloc_port();
    let listener = std::net::TcpListener::bind(("127.0.0.1", port)).expect("a loopback listener on an allocated port");
    listener.set_nonblocking(true).unwrap();

    let r = probe(&agent, port).await;
    for name in ["readdir", "file", "env", "args", "tcp", "dns"] {
        let (ok, detail) = r.get(name).unwrap_or_else(|| panic!("the probe reports {name}: {r:?}"));
        assert!(!ok, "a guest was granted `{name}` ({detail}); the context grants no ambient authority: {r:?}");
    }
    match listener.accept() {
        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {}
        other => panic!("the guest's connect reached the listener: {other:?}"),
    }
    agent.shutdown().await;
}

/// SR3, planned test (decided 2026-12-18: the grant is **stated, not narrowed**): a guest reads the wall clock (a
/// time after 2020), the monotonic clock, and the secure random source (16 bytes, different on a second instance).
/// Outside the sim seam, so a guest's own time and entropy do not replay. A narrowing or a widening of this grant fails
/// here, which is the point: it changes a pinned test in the open.
#[tokio::test]
async fn the_clocks_and_randomness_grant_is_as_stated() {
    let agent = live_agent().await;
    let (a, b) = (probe(&agent, 0).await, probe(&agent, 0).await);
    let (ok, secs) = &a["wall_clock"];
    assert!(*ok && secs.parse::<u64>().is_ok_and(|s| s > 1_577_836_800), "the wall clock is granted: {secs}");
    assert!(a["monotonic_clock"].0, "the monotonic clock is granted: {:?}", a["monotonic_clock"]);
    let (ok_a, bytes_a) = &a["random"];
    let (ok_b, bytes_b) = &b["random"];
    assert!(*ok_a && *ok_b, "the random source is granted: {a:?}");
    assert_eq!(bytes_a.len(), 32, "16 bytes, hex");
    assert_ne!(bytes_a, bytes_b, "two draws differ");
    agent.shutdown().await;
}
