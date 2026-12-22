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
/// **Another test process is never handed the same number, nor is this one twice** (#1061). The pid-derived
/// windows of two concurrent test processes (two `cargo test` runs side by side, or two worktrees' suites on one
/// host) can overlap, and a number is free between the bind-verify and the node's own bind — for a multi-node
/// harness, across every earlier node's whole start. The node's listener sets `SO_REUSEADDR` + `SO_REUSEPORT`, so
/// both processes' nodes then bind it silently, and every test directory keyed by the port
/// (`mycelium-votes2p-{port}`, `k2-fleet-{port}`, …) is shared: one process's `remove_dir_all` or WAL ownership lock
/// refuses the other's `start()` with `field 'persistence'`. So the band is leased in blocks of 64 ports
/// (`tests/support/port_lease.rs`, the one copy, which `tests/support/ports.rs` includes too): a number comes only
/// from a block this process holds an OS lock on (`<temp>/mycelium-port-leases/block-N.lock`, until it exits), and
/// each number of a block once. **The limit:** a process that has used up every block it could lease — 250 blocks
/// between all the test processes on the host — panics, naming the counts, rather than reissue a number. A lease
/// that cannot be taken for any reason but another holder leaves that block unleased (bind-verify alone), logged once.
pub fn alloc_port() -> u16 {
    static LEASES: OnceLock<port_lease::Leases> = OnceLock::new();
    // A pid-derived first block, so concurrent test binaries rarely try the same blocks.
    let leases = LEASES.get_or_init(|| {
        let first = std::process::id().wrapping_mul(2_654_435_761) as usize;
        port_lease::Leases::new(std::env::temp_dir().join("mycelium-port-leases"), first)
    });
    leases.alloc(|p| TcpListener::bind(("127.0.0.1", p)).is_ok()).unwrap_or_else(|e| panic!("{e}"))
}

#[path = "../tests/support/port_lease.rs"]
mod port_lease;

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

/// **A loaded runner at the top of shutdown, for a test** (#913's review, round 2): the recording's thread held for
/// `hold_ms` of wall time (a loaded runner; the replay's paused clock does not see it), then one unrecorded tokio wait of
/// `wait_ms` in both runs (a driver's poll), before the tally heartbeat's stop. That is the production plant under
/// which a build before #913 diverged 10/10 in the faults replay class. Set per thread, so a test arms only its own
/// node's runtime (a current-thread runtime on the test's thread); `None` disarms it. Only with `sim` and `test-util`.
#[cfg(all(feature = "sim", feature = "test-util"))]
pub fn hold_before_shutdown(plant: Option<(u64, u64)>) {
    SHUTDOWN_PLANT.with(|p| p.set(plant));
}

#[cfg(all(feature = "sim", feature = "test-util"))]
thread_local! {
    static SHUTDOWN_PLANT: std::cell::Cell<Option<(u64, u64)>> = const { std::cell::Cell::new(None) };
}

/// The plant [`hold_before_shutdown`] armed on this thread, if any — called first in `shutdown_with_timeout`.
#[cfg(all(feature = "sim", feature = "test-util"))]
pub(crate) async fn before_shutdown() {
    let Some((hold_ms, wait_ms)) = SHUTDOWN_PLANT.with(|p| p.get()) else { return };
    if !crate::sim_seam::is_replaying() {
        std::thread::sleep(std::time::Duration::from_millis(hold_ms));
    }
    tokio::time::sleep(std::time::Duration::from_millis(wait_ms)).await;
}

#[cfg(test)]
mod tests {
    use super::alloc_port;

    /// A lease directory of the test's own, with a stand-in for another process holding the blocks `held`: a lock on
    /// its own open of each lease file (an OS file lock is per open file, so it conflicts within this process as
    /// another process's would). Dropping a returned file is that process exiting.
    fn stand_in(tag: &str, held: impl Iterator<Item = usize>) -> (std::path::PathBuf, std::collections::BTreeMap<usize, std::fs::File>) {
        let dir = std::env::temp_dir().join(format!("mycelium-port-lease-test-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("the lease directory");
        let files = held.map(|b| {
            let f = std::fs::OpenOptions::new().read(true).write(true).create(true).truncate(false)
                .open(dir.join(format!("block-{b}.lock"))).expect("a lease file");
            f.try_lock().expect("the block is free to the stand-in");
            (b, f)
        }).collect();
        (dir, files)
    }

    /// **A block another process leases is never handed out** (#1061). The walk starts at block 0, which the stand-in
    /// holds; the number handed out lies past it, and the block it came from is now held against a third taker.
    /// Seen failing first with the lease planted to answer `true` without locking: port 16000, in the held block.
    #[test]
    fn a_port_block_another_process_leases_is_never_handed_out() {
        use super::port_lease::{Leases, BAND_LO, LEASE_BLOCK};
        let (dir, other) = stand_in("held", std::iter::once(0));
        let p = Leases::new(dir.clone(), 0).alloc(|_| true).expect("a port outside the held block");
        let block = (u32::from(p) - BAND_LO) / LEASE_BLOCK;
        assert!(block > 0, "port {p} is in block 0, which another process holds");
        let third = std::fs::File::open(dir.join(format!("block-{block}.lock"))).expect("the lease file");
        assert!(matches!(third.try_lock(), Err(std::fs::TryLockError::WouldBlock)),
            "block {block}, which port {p} came from, is not leased");
        drop(other);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// **A process never hands out a number twice, even when other processes hold every other block, and takes a
    /// block back once its holder exits** (#1061's review, S1). The stand-in holds every block but 5: the process
    /// hands out block 5's 64 numbers, each once, and then refuses by name instead of wrapping into block 5 again.
    /// The stand-in then releases block 7, and the next number comes from block 7. Seen failing first with the
    /// used-up block planted to start over (its count reset when it runs out): port 16320 handed out twice; and with a
    /// refused block planted to stay refused: the refusal named 244 other blocks, not 249 (the five refused before
    /// block 5 was leased were never tried again).
    #[test]
    fn a_process_never_reissues_a_port_and_retries_a_released_block() {
        use super::port_lease::{Leases, BAND_LO, LEASE_BLOCK, LEASE_BLOCKS};
        let (dir, mut other) = stand_in("full", (0..LEASE_BLOCKS).filter(|&b| b != 5));
        let leases = Leases::new(dir.clone(), 0);
        let mut seen = std::collections::BTreeSet::new();
        let refusal = loop {
            match leases.alloc(|_| true) {
                Ok(p) => {
                    assert!(seen.insert(p), "port {p} handed out twice");
                    assert_eq!((u32::from(p) - BAND_LO) / LEASE_BLOCK, 5, "port {p} is outside the one free block");
                    assert!(seen.len() <= LEASE_BLOCK as usize, "more numbers than one block holds");
                }
                Err(e) => break e,
            }
        };
        assert_eq!(seen.len(), LEASE_BLOCK as usize, "block 5's numbers were not all handed out");
        assert!(refusal.contains("1 port block(s)") && refusal.contains(&format!("other {} of {LEASE_BLOCKS}", LEASE_BLOCKS - 1)),
            "the refusal names neither count: {refusal}");

        drop(other.remove(&7));
        let p = leases.alloc(|_| true).expect("block 7, released by its holder, is leased again");
        assert_eq!((u32::from(p) - BAND_LO) / LEASE_BLOCK, 7, "port {p} is not from the released block");
        drop(other);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// **A symlink planted at a lease file's name is never followed** (#1065's review, round 2). Another user on a
    /// shared `/tmp` places `block-0.lock` as a dangling symlink to a path of their choosing; taking block 0's lease
    /// must not create that file. The block is then used unleased (logged), so the number still comes from block 0.
    /// Seen failing first with the open planted back to `File::open`, then `create(true)` on `NotFound`: the target
    /// was created.
    #[cfg(unix)]
    #[test]
    fn a_symlink_planted_at_a_lease_file_is_not_followed() {
        use super::port_lease::{Leases, BAND_LO, LEASE_BLOCK};
        let (dir, _none) = stand_in("symlink", std::iter::empty());
        let target = dir.join("planted-target");
        std::os::unix::fs::symlink(&target, dir.join("block-0.lock")).expect("the planted symlink");
        let p = Leases::new(dir.clone(), 0).alloc(|_| true).expect("a port");
        assert!(!target.exists(), "taking the lease created the file the symlink names");
        assert_eq!((u32::from(p) - BAND_LO) / LEASE_BLOCK, 0, "port {p}: block 0 is used unleased, not skipped");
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
