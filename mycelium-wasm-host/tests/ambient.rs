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

/// Run the probe once in a fresh instance — on a blocking thread, as the serve loop runs a guest call (a granted WASI
/// filesystem or socket call blocks on wasmtime-wasi's own runtime, which panics on a tokio worker). `ports` are, in
/// order: the TCP port it connects to, the UDP port it sends to, the port it tries to listen on, and the port it binds
/// its UDP socket on.
async fn probe(agent: &Arc<GossipAgent>, ports: [u16; 4]) -> BTreeMap<String, (bool, String)> {
    let agent = Arc::clone(agent);
    let payload = ports.map(|p| p.to_string()).join(" ");
    tokio::task::spawn_blocking(move || probe_blocking(&agent, payload)).await.expect("the probe thread")
}

fn probe_blocking(agent: &GossipAgent, payload: String) -> BTreeMap<String, (bool, String)> {
    let host = WasmHost::new().expect("engine");
    let state = HostState::new(agent.node_id().clone(), "probe", agent.kv(), agent.mesh());
    let mut instance = host.instantiate(AMBIENT_PROBE, state).expect("the probe instantiates");
    let out = instance.invoke("probe", payload.into_bytes()).expect("no host trap").expect("the probe answers");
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

/// SR3, planned test: a guest is granted **no preopened directory** (at any guest path: `get-directories` is asked
/// directly), cannot list `/` or read a file, reads no environment or arguments, and every network use — a TCP connect
/// to a listening loopback port, a TCP listener, a UDP datagram to a socket the test holds, a name lookup — is refused
/// **by the host** (`PermissionDenied`; a lookup refused at once as `permanent-resolver-failure`, which is how
/// wasmtime-wasi 51 reports `allow_ip_name_lookup` off), and nothing reaches the test's
/// sockets. **Stdio is not pinned here**: stdin empty and stdout/stderr discarded is wasmtime-wasi's default, unasserted.
///
/// Seen failing first against plants in `HostState::new`'s builder, each copied back after: `.inherit_env()` (`env`);
/// `.preopened_dir(…, "/data", FsPerms::ReadOnly)` (`preopens` 1 — `readdir /` and `file` still `NotFound`, which is
/// why the count is asked directly); `.inherit_network().allow_tcp(true)` (`tcp` connected); `.allow_tcp(true)` with
/// an address check refusing only `TcpConnect` (`tcp_listen` listened);
/// `.inherit_network().allow_udp(true)` (`udp` sent, the datagram arrived); `.allow_ip_name_lookup(true)` (`dns`
/// resolving); and the review's combined plant, `/data` preopened + `.inherit_network().allow_udp(true)` +
/// `.inherit_stdio()` (`preopens` 1). The network has **two** locks in wasmtime-wasi 51 — the address check (`inherit_network`) and each
/// protocol's use (`allow_tcp`, `allow_udp`, default off) — and either alone still refuses.
#[tokio::test]
async fn a_guest_opening_a_file_or_socket_or_reading_env_gets_nothing() {
    let agent = live_agent().await;
    let (tcp_port, udp_port, listen_port, udp_local) =
        (mycelium::test_util::alloc_port(), mycelium::test_util::alloc_port(), mycelium::test_util::alloc_port(), mycelium::test_util::alloc_port());
    let listener = std::net::TcpListener::bind(("127.0.0.1", tcp_port)).expect("a loopback listener on an allocated port");
    listener.set_nonblocking(true).unwrap();
    let udp = std::net::UdpSocket::bind(("127.0.0.1", udp_port)).expect("a loopback UDP socket on an allocated port");
    udp.set_nonblocking(true).unwrap();

    let r = probe(&agent, [tcp_port, udp_port, listen_port, udp_local]).await;
    let get = |name: &str| r.get(name).unwrap_or_else(|| panic!("the probe reports {name}: {r:?}")).clone();
    for name in ["preopens", "readdir", "file", "env", "args", "tcp", "tcp_listen", "udp", "dns"] {
        let (ok, detail) = get(name);
        assert!(!ok, "a guest was granted `{name}` ({detail}); the context grants no ambient authority: {r:?}");
    }
    assert_eq!(get("preopens").1, "0", "no preopened directory at any guest path");
    for name in ["tcp", "tcp_listen", "udp"] {
        let detail = get(name).1;
        assert!(detail.starts_with("PermissionDenied:"), "`{name}` failed for a reason other than the host's refusal: {detail}");
    }
    // wasmtime-wasi 51 refuses a disallowed lookup at once, from `resolve-addresses` itself, as
    // `permanent-resolver-failure` (`sockets/ip_name_lookup.rs`); a lookup it runs fails, if at all, on the stream.
    assert!(get("dns").1.contains("permanent-resolver-failure"), "name lookup is refused by the host: {:?}", get("dns"));
    match listener.accept() {
        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {}
        other => panic!("the guest's connect reached the listener: {other:?}"),
    }
    let mut buf = [0u8; 64];
    match udp.recv_from(&mut buf) {
        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {}
        other => panic!("the guest's datagram reached the test's socket: {other:?}"),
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
    let (a, b) = (probe(&agent, [0; 4]).await, probe(&agent, [0; 4]).await);
    let (ok, secs) = &a["wall_clock"];
    assert!(*ok && secs.parse::<u64>().is_ok_and(|s| s > 1_577_836_800), "the wall clock is granted: {secs}");
    // Two reads around some work: a frozen or absent clock reads the same twice (or zero).
    let (ok, reads) = &a["monotonic_clock"];
    let reads: Vec<u128> = reads.split_whitespace().take(2).map(|n| n.parse().expect("nanoseconds")).collect();
    assert!(*ok && reads[1] > reads[0], "the monotonic clock is granted and advances: {reads:?}");
    let (ok_a, bytes_a) = &a["random"];
    let (ok_b, bytes_b) = &b["random"];
    assert!(*ok_a && *ok_b, "the random source is granted: {a:?}");
    assert_eq!(bytes_a.len(), 32, "16 bytes, hex");
    assert_ne!(bytes_a, bytes_b, "two draws differ");
    agent.shutdown().await;
}
