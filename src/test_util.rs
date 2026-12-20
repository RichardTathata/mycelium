//! Shared, test-only helpers. Crate-internal for the core's own tests, and additionally
//! exposed under the `test-util` cargo feature so companion integration tests can share the
//! bind-verified port allocator (retiring the `free_port` TOCTOU flake class).

use std::net::TcpListener;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::OnceLock;

/// Allocate a loopback port that **no other test in this process will target**.
///
/// The per-module helpers this replaces bound `127.0.0.1:0`, took the OS-assigned port, and dropped
/// the socket — but the OS readily hands the *same* just-freed port to a concurrent caller, so two
/// parallel `#[tokio::test]`s raced to bind it and one died with `AddrInUse` (errno 48/98). That was
/// the recurring CI flake family (`scatter_gather_two_of_two`, `test_gateway_port_closes_on_shutdown`,
/// the forwarding relay, …).
///
/// This hands out **process-unique** candidates from a shared atomic counter — seeded per-process
/// (by pid) so parallel `cargo test` binaries start in different windows — and bind-verifies each.
/// Because every test gets a distinct number, no sibling test is chasing the same number when the
/// agent finally binds it.
///
/// **The candidate range is kept strictly below the OS ephemeral floor** (Linux
/// `ip_local_port_range` default 32768, macOS/Windows 49152). This closes the last residual race
/// (analysis Run 27, finding: `test_wsc_m8_auto_config_cluster_converges` flaking ~1/3 under
/// parallel load): an agent under test opens *many* outbound gossip/RPC connections, and the OS
/// assigns those an ephemeral *source* port — which, with the old 20000..60000 range, could land on
/// a port `alloc_port` had returned but whose agent had not yet bound, so `start()` died with
/// `AddrInUse`. Confining candidates to 16000..32000 (all `< 32768`) means the OS never
/// auto-assigns a colliding port; the only remaining loss is an unrelated process holding a port,
/// which bind-verify skips.
///
/// **Another test process is never handed the same number** (#1061). The pid-derived windows of two
/// concurrent test processes (two `cargo test` runs side by side, or two worktrees' suites on one host)
/// can overlap, and a number is free between the bind-verify and the node's own bind — for a
/// multi-node harness, across every earlier node's whole start. The node's listener sets
/// `SO_REUSEADDR` + `SO_REUSEPORT`, so both processes' nodes then bind it silently, and every test
/// directory keyed by the port (`mycelium-votes2p-{port}`, `k2-fleet-{port}`, …) is shared: one
/// process's `remove_dir_all` or WAL ownership lock refuses the other's `start()` with
/// `field 'persistence'`. So the band is leased in blocks of [`LEASE_BLOCK`] ports: a process takes an
/// OS lock on `<temp>/mycelium-port-leases/block-N.lock` before handing out a number from block `N`,
/// holds it until it exits (the OS drops it then, even on a crash), and skips every block another
/// process holds. A lock file that cannot be opened or locked for any reason but another holder
/// falls back to bind-verify alone, as before.
pub fn alloc_port() -> u16 {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    static LEASES: [OnceLock<bool>; LEASE_BLOCKS] = [const { OnceLock::new() }; LEASE_BLOCKS];
    // Seed once per process into a pid-derived window so parallel test binaries start apart.
    let seed = (std::process::id().wrapping_mul(2_654_435_761) % BAND_SPAN) + 1; // never 0 (the sentinel)
    let _ = NEXT.compare_exchange(0, seed, Ordering::Relaxed, Ordering::Relaxed);
    let dir = std::env::temp_dir().join("mycelium-port-leases");
    alloc_port_leased(&dir, &NEXT, &LEASES)
        .unwrap_or_else(|| panic!("no free loopback port found in a block this process holds or could lease"))
}

/// `alloc_port`'s band: 16000..32000, wholly below the OS ephemeral floor (32768).
const BAND_LO: u32 = 16_000;
const BAND_SPAN: u32 = 16_000;
/// The ports one lease covers (#1061): one lock file, held open, per block a process uses.
const LEASE_BLOCK: u32 = 64;
const LEASE_BLOCKS: usize = (BAND_SPAN / LEASE_BLOCK) as usize;

/// The next number from `next`'s cursor that lies in a block this process holds (or can lease now, under `dir`)
/// and binds; `None` once the whole band has been walked. `leases[b]` records whether block `b` is this process's.
fn alloc_port_leased(dir: &std::path::Path, next: &AtomicU32, leases: &[OnceLock<bool>]) -> Option<u16> {
    for _ in 0..BAND_SPAN {
        let offset = next.fetch_add(1, Ordering::Relaxed) % BAND_SPAN;
        let block = (offset / LEASE_BLOCK) as usize;
        if !*leases[block].get_or_init(|| lease_block(dir, block)) {
            continue; // another process holds it
        }
        let p = (BAND_LO + offset) as u16;
        if TcpListener::bind(("127.0.0.1", p)).is_ok() {
            return Some(p);
        }
    }
    None
}

/// Take block `block`'s lease for the rest of this process: `false` only when another holder has it. The file is
/// leaked on purpose, so the lock outlives every caller; the OS releases it when the process exits.
fn lease_block(dir: &std::path::Path, block: usize) -> bool {
    let opened = std::fs::create_dir_all(dir).and_then(|()| {
        std::fs::OpenOptions::new().create(true).write(true).truncate(false).open(dir.join(format!("block-{block}.lock")))
    });
    let Ok(file) = opened else { return true }; // no lease to be had: bind-verify alone, as before #1061
    match file.try_lock() {
        Ok(()) => {
            std::mem::forget(file);
            true
        }
        Err(std::fs::TryLockError::WouldBlock) => false,
        Err(std::fs::TryLockError::Error(_)) => true, // a filesystem without locks: bind-verify alone
    }
}

/// The refusing band, 15700..15800 (testing.md § Ports): nothing listens there. No allocator walks it (`alloc_port`
/// is 16000..32000), no harness hard-codes a listener in it, and it is below every OS ephemeral floor, so neither a
/// `bind(:0)` nor an outbound connection's source port lands on it.
pub const REFUSING_BAND: std::ops::Range<u16> = 15_700..15_800;

/// A loopback port a connect to is **refused at once**: a ghost or dead peer a test dials (#904). From
/// [`REFUSING_BAND`], skipping a port anything listens on, on any address (`nothing_listens_on`), so a foreign
/// listener there is never dialled; two tests sharing a number is harmless, since both only dial it. The same rule as
/// `mycelium-core/src/writer.rs::refusing_port`, which the core's own tests use (the core cannot depend on this crate).
///
/// Not a port in `alloc_port`'s band: an `alloc_port` caller in a concurrent test can be handed that number and turn
/// the ghost live, and the node's listener sets `SO_REUSEADDR` + `SO_REUSEPORT`, so a listener hard-coded there can
/// share it silently. Not a released `:0` port either (#897).
pub fn refusing_port() -> u16 {
    let (lo, span) = (u32::from(REFUSING_BAND.start), u32::from(REFUSING_BAND.end - REFUSING_BAND.start));
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let _ = NEXT.compare_exchange(0, std::process::id() % span + 1, Ordering::Relaxed, Ordering::Relaxed);
    for _ in 0..span {
        let p = (lo + NEXT.fetch_add(1, Ordering::Relaxed) % span) as u16;
        if nothing_listens_on(p) {
            return p;
        }
    }
    panic!("every port in the refusing band 15700..15800 is taken");
}

/// Whether nothing listens on `p` on **any** address: a bind of `0.0.0.0` and then of `[::]`, each **without**
/// `SO_REUSEADDR`, fails beside a listener on that wildcard or on any one address of its family (and, on a dual-stack
/// host, beside a `[::]` listener for the IPv4 bind). A `std` bind of 127.0.0.1 sets `SO_REUSEADDR`, and on macOS
/// it succeeds beside a `0.0.0.0` listener, which then accepts the "refused" connect (#914's review). Neither probe
/// listens, so neither leaves a TIME_WAIT. A host with no IPv6 cannot hold a `[::]` listener: there only `AddrInUse`
/// counts as held.
fn nothing_listens_on(p: u16) -> bool {
    use socket2::{Domain, Socket, Type};
    let probe = |domain: Domain, addr: std::net::SocketAddr| {
        Socket::new(domain, Type::STREAM, None).and_then(|s| s.bind(&addr.into()))
    };
    if probe(Domain::IPV4, std::net::SocketAddr::from(([0, 0, 0, 0], p))).is_err() {
        return false;
    }
    !matches!(probe(Domain::IPV6, std::net::SocketAddr::from(([0u16; 8], p))),
        Err(e) if e.kind() == std::io::ErrorKind::AddrInUse)
}

/// A listener that answers every request with an HTTP redirect to `location`, using `status`
/// (301, 302, 303, 307 or 308). Bound on `127.0.0.1`; reach it as `http://localhost:{port}` so the
/// egress gate sees the host `localhost` while the redirect names `127.0.0.1` — two hosts an
/// allow-list can tell apart (realignment repairs R3).
pub async fn spawn_redirector(status: u16, location: String) -> u16 {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("bind redirector");
    let port = listener.local_addr().expect("addr").port();
    tokio::spawn(async move {
        loop {
            let Ok((mut sock, _)) = listener.accept().await else { return };
            let location = location.clone();
            tokio::spawn(async move {
                use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
                let mut buf = [0u8; 8192];
                let _ = sock.read(&mut buf).await;
                let reply = format!(
                    "HTTP/1.1 {status} Redirect\r\nLocation: {location}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                );
                let _ = sock.write_all(reply.as_bytes()).await;
            });
        }
    });
    port
}

/// A listener that counts every connection it accepts and answers each with `200` and `body`
/// (JSON). The count is the witness: a denied destination's listener must see **zero** connections,
/// and a plant through an allowed redirect must see at least one — which is what shows the denied
/// case reached the redirect rather than failing for some other reason.
pub async fn spawn_counting_listener(body: &'static str) -> (u16, std::sync::Arc<std::sync::atomic::AtomicUsize>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("bind counting listener");
    let port = listener.local_addr().expect("addr").port();
    let accepted = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let count = std::sync::Arc::clone(&accepted);
    tokio::spawn(async move {
        loop {
            let Ok((mut sock, _)) = listener.accept().await else { return };
            count.fetch_add(1, Ordering::SeqCst);
            tokio::spawn(async move {
                use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
                let mut buf = [0u8; 8192];
                let _ = sock.read(&mut buf).await;
                let reply = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = sock.write_all(reply.as_bytes()).await;
            });
        }
    });
    (port, accepted)
}

// ── The peer-ready predicate (testing.md § Structural polling) ──────────────────────────────────

/// `x` and `y` each hold the other in its **peers table** (membership's view, `GossipAgent::peers`). Poll it for
/// every pair an operation crosses, in both directions. `!x.peers().is_empty()` is weaker: it holds as soon as `x`
/// has *any* peer, so a third node satisfies it while the one the test needs is still unknown.
///
/// What it does **not** mean: that `x` and `y` hold a connection to each other. The table is also filled by hearsay
/// (peer exchange's `known_peers` in `mycelium-core/src/connection.rs`, SWIM's `BecameAlive`), so in a star A→C, B→C
/// it can hold for A and B before either has dialled the other. It is the right gate for a ballot, whose quorum is
/// computed from this same table. For a one-shot Individual send between nodes that share a neighbour, gate on the
/// transport instead (`GossipAgent::connected_peers`) or on a delivered marker exchange
/// (`consensus_votes_to_proposer_tests`' `markers`).
pub fn peered(x: &crate::GossipAgent, y: &crate::GossipAgent) -> bool {
    x.peers().contains(y.node_id()) && y.peers().contains(x.node_id())
}

// ── A restart that keeps only the WAL (external review 2026-10-31, R2) ──────────────────────────

/// Where a node's `kv/wal.bin` lives under a persistence base: `<base>/<node>/kv/`. Walked rather than spelt out so
/// the test does not pin the directory layout.
pub fn kv_dir_under(base: &std::path::Path) -> std::path::PathBuf {
    fn walk(p: &std::path::Path) -> Option<std::path::PathBuf> {
        if p.join("wal.bin").is_file() { return Some(p.to_path_buf()); }
        std::fs::read_dir(p).ok()?.flatten().filter(|e| e.path().is_dir()).find_map(|e| walk(&e.path()))
    }
    walk(base).unwrap_or_else(|| panic!("no wal.bin under {}", base.display()))
}

/// Make the next exit snapshot fail without touching the WAL: the install target becomes a directory, so the rename
/// of `snapshot.tmp` over it refuses and the WAL is **not** truncated (steps 3 and 4 of `do_snapshot`). The start
/// snapshot is kept aside and put back by [`restore_start_snapshot`], so the restart replays start snapshot + WAL tail —
/// a restart that keeps only what reached the WAL.
pub fn sabotage_exit_snapshot(kv_dir: &std::path::Path) {
    std::fs::rename(kv_dir.join("snapshot.bin"), kv_dir.join("snapshot.keep")).expect("the start snapshot is there");
    std::fs::create_dir(kv_dir.join("snapshot.bin")).unwrap();
}
pub fn restore_start_snapshot(kv_dir: &std::path::Path) {
    assert!(std::fs::metadata(kv_dir.join("wal.bin")).unwrap().len() > 0, "the exit snapshot must have failed before truncating the WAL");
    std::fs::remove_dir(kv_dir.join("snapshot.bin")).unwrap();
    let _ = std::fs::remove_file(kv_dir.join("snapshot.tmp"));
    std::fs::rename(kv_dir.join("snapshot.keep"), kv_dir.join("snapshot.bin")).unwrap();
}

#[cfg(test)]
mod tests {
    use super::alloc_port;

    /// **A block another process leases is never handed out** (#1061). The other process is stood in for by a lock
    /// on its own open of block 0's lease file (an OS file lock is per open file, so a second open in this process
    /// conflicts as another process's would), under a lease directory and cursor of this test's own, the cursor at
    /// block 0. The number handed out must lie past block 0, and the block it came from must now be held against a
    /// third taker. Seen failing first with `lease_block` planted to answer `true` without locking: port 16000, in
    /// the held block.
    #[test]
    fn a_port_block_another_process_leases_is_never_handed_out() {
        use super::{alloc_port_leased, LEASE_BLOCK, LEASE_BLOCKS, BAND_LO};
        use std::sync::{atomic::AtomicU32, OnceLock};
        let dir = std::env::temp_dir().join(format!("mycelium-port-lease-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("the lease directory");
        let open = |block: u32| std::fs::OpenOptions::new().create(true).write(true).truncate(false)
            .open(dir.join(format!("block-{block}.lock"))).expect("a lease file");
        let other = open(0);
        other.try_lock().expect("block 0 is free to the stand-in");

        let (next, leases) = (AtomicU32::new(0), (0..LEASE_BLOCKS).map(|_| OnceLock::new()).collect::<Vec<_>>());
        let p = alloc_port_leased(&dir, &next, &leases).expect("a port outside the held block");
        let block = (u32::from(p) - BAND_LO) / LEASE_BLOCK;
        assert!(block > 0, "port {p} is in block 0, which another process holds");
        assert!(matches!(open(block).try_lock(), Err(std::fs::TryLockError::WouldBlock)),
            "block {block}, which port {p} came from, is not leased");
        drop(other);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// **A wildcard listener holds a refusing-band port** (#914's review): a listener on `0.0.0.0` or `[::]` takes
    /// the connects to 127.0.0.1, so `refusing_port` must skip its port. A `std` bind of 127.0.0.1 sets
    /// `SO_REUSEADDR`, and on macOS that bind succeeds beside a wildcard listener.
    #[test]
    fn a_port_a_wildcard_listener_holds_is_not_refusing() {
        for wildcard in ["0.0.0.0", "::"] {
            // Held on a port the OS picks and kept for the whole check: never a refusing-band port, which another
            // test's `refusing_port` may have handed out and would then connect to (#914's review).
            let Ok(held) = std::net::TcpListener::bind((wildcard, 0)) else {
                assert_eq!(wildcard, "::", "no port could be held on 0.0.0.0");
                continue; // a host without IPv6
            };
            let p = held.local_addr().expect("the held listener's address").port();
            assert!(!super::nothing_listens_on(p), "port {p} is held on {wildcard}, and the probe called it free");
        }
    }
    use crate::{GossipAgent, GossipConfig, NodeId};

    /// **Pins the mechanism behind #897: a port another socket holds fails the node's start with `AddrInUse`.** A
    /// number picked by binding `:0` and releasing it is free to the next socket the OS hands it to — another test's
    /// listener, or on Linux an outbound connection's source port (#893) — and the node meant to have it then fails as
    /// `causal_closure` did in the v2.41.0 release gates (`Io(Os { code: 48, kind: AddrInUse })`). The kernel's choice
    /// cannot be scheduled, so the test plants the outcome: a listener on the node's number (picked by `alloc_port`, so
    /// the test does not itself use the idiom), and the start must fail with `AddrInUse`, not some other error.
    /// This is not the fail-first evidence for #897's fix — that is `scripts/check-port-release.py` run on the tree
    /// before it, which names every site that released a port.
    ///
    /// Seen failing with the plant removed: the start succeeds. A plant made by an outbound connection holding the
    /// number as its source port does not block the start on macOS (the node's listener sets `SO_REUSEADDR` and
    /// `SO_REUSEPORT`, which pass a connected socket there).
    #[tokio::test]
    async fn a_port_another_socket_listens_on_fails_the_node_start_with_addr_in_use() {
        let port = alloc_port();
        let _other = std::net::TcpListener::bind(("127.0.0.1", port)).expect("alloc_port's number is free");

        let mut cfg = GossipConfig::default();
        cfg.bind_port = port;
        let node = GossipAgent::new(NodeId::new("127.0.0.1", port).unwrap(), cfg);
        let e = node.start().await.expect_err("a port another socket listens on cannot be bound");
        assert!(format!("{e:?}").contains("AddrInUse"), "the start failed for another reason: {e:?}");
        node.shutdown().await;
    }
}
