//! The loopback port allocator for this crate's integration tests and examples, which build without the
//! `test-util` feature `mycelium::test_util::alloc_port` sits behind. Included by path
//! (`#[path = "support/ports.rs"] mod ports;`), so it is one copy, not one per file.
//!
//! Never pick a port by binding `127.0.0.1:0`, reading the port and dropping the listener (#897): the port that
//! comes back is in the OS ephemeral range, which is where every outbound connection on the host draws its
//! source port, and once the listener is dropped any such connection (or another `bind(:0)`) can take it before
//! the node binds it, so the node's start fails with `AddrInUse`. This allocator stays below the ephemeral floor
//! (16000..32000; Linux's floor is 32768, macOS's 49152), hands each caller in the process a different number,
//! and bind-verifies it — the rule in `src/test_util.rs::alloc_port`, which this mirrors, including its cross-process
//! block leases (#1061): a number is handed out only from a block of 64 this process holds an OS lock on, in the same
//! `<temp>/mycelium-port-leases/` directory, so a lib-test process and an integration-test process never share one.

/// A loopback port below the OS ephemeral range that no other caller in this process will be handed.
pub fn alloc_port() -> u16 {
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::sync::OnceLock;
    const LO: u32 = 16_000;
    const SPAN: u32 = 16_000;
    const BLOCK: u32 = 64;
    const BLOCKS: usize = (SPAN / BLOCK) as usize;
    static NEXT: AtomicU32 = AtomicU32::new(0);
    static LEASES: [OnceLock<bool>; BLOCKS] = [const { OnceLock::new() }; BLOCKS];
    // Block `b`'s lease, held (the file leaked) until the process exits; `false` only when another holder has it.
    let lease = |b: usize| {
        let dir = std::env::temp_dir().join("mycelium-port-leases");
        let opened = std::fs::create_dir_all(&dir).and_then(|()| {
            std::fs::OpenOptions::new().create(true).write(true).truncate(false).open(dir.join(format!("block-{b}.lock")))
        });
        let Ok(file) = opened else { return true };
        match file.try_lock() {
            Ok(()) => { std::mem::forget(file); true }
            Err(std::fs::TryLockError::WouldBlock) => false,
            Err(std::fs::TryLockError::Error(_)) => true,
        }
    };
    let seed = (std::process::id().wrapping_mul(2_654_435_761) % SPAN) + 1;
    let _ = NEXT.compare_exchange(0, seed, Ordering::Relaxed, Ordering::Relaxed);
    for _ in 0..SPAN {
        let offset = NEXT.fetch_add(1, Ordering::Relaxed) % SPAN;
        let b = (offset / BLOCK) as usize;
        if !*LEASES[b].get_or_init(|| lease(b)) { continue; }
        let p = (LO + offset) as u16;
        if std::net::TcpListener::bind(("127.0.0.1", p)).is_ok() {
            return p;
        }
    }
    panic!("no free loopback port below the ephemeral range");
}
