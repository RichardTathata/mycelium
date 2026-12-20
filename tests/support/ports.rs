//! The loopback port allocator for this crate's integration tests and examples, which build without the
//! `test-util` feature `mycelium::test_util::alloc_port` sits behind. Included by path
//! (`#[path = "support/ports.rs"] mod ports;`), so it is one copy, not one per file.
//!
//! Never pick a port by binding `127.0.0.1:0`, reading the port and dropping the listener (#897): the port that
//! comes back is in the OS ephemeral range, which is where every outbound connection on the host draws its
//! source port, and once the listener is dropped any such connection (or another `bind(:0)`) can take it before
//! the node binds it, so the node's start fails with `AddrInUse`. This allocator stays below the ephemeral floor
//! (16000..32000; Linux's floor is 32768, macOS's 49152), hands each caller in the process a different number,
//! and bind-verifies it — the rule in `src/test_util.rs::alloc_port`, which this mirrors. Its cross-process block
//! leases (#1061) are the same code: `port_lease.rs` beside this file, included by both.

#[path = "port_lease.rs"]
mod port_lease;

/// A loopback port below the OS ephemeral range that no other caller in this process, and no other test process
/// on this host, will be handed.
pub fn alloc_port() -> u16 {
    static LEASES: std::sync::OnceLock<port_lease::Leases> = std::sync::OnceLock::new();
    let leases = LEASES.get_or_init(|| {
        let first = std::process::id().wrapping_mul(2_654_435_761) as usize;
        port_lease::Leases::new(std::env::temp_dir().join("mycelium-port-leases"), first)
    });
    leases.alloc(|p| std::net::TcpListener::bind(("127.0.0.1", p)).is_ok()).unwrap_or_else(|e| panic!("{e}"))
}
