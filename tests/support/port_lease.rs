//! Cross-process leases on the test port band (#1061): the one copy behind `mycelium::test_util::alloc_port` and
//! `tests/support/ports.rs`, each of which includes this file by `#[path]`. Standard library only.
//!
//! The band 16000..32000 is cut into [`LEASE_BLOCKS`] blocks of [`LEASE_BLOCK`] ports. A process hands out a number
//! only from a block it holds an OS lock on (`<dir>/block-N.lock`, held until the process exits; the OS releases it
//! then, even on a crash), and hands out each number of a block **once**: a block whose numbers are used up is never
//! re-entered. When every block it holds is used up it leases another, retrying every block another process held
//! before (that process may have exited). When no block is left — every one used up here or held elsewhere — it
//! fails, naming both counts, rather than reissue a number.
//!
//! A lease file that cannot be opened or locked for any reason but another holder is used unleased (bind-verify
//! alone, as before #1061), for that block only, and logged once. The file is opened read-only, so a lease directory
//! another user created still serves (an OS file lock needs no write access); a directory this process creates is
//! made `1777`, like `/tmp`. A lock is advisory and local: on a network filesystem two hosts do not exclude each
//! other, which does not matter for loopback ports.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU8, Ordering};

/// The band: 16000..32000, wholly below the OS ephemeral floor (32768).
pub const BAND_LO: u32 = 16_000;
pub const BAND_SPAN: u32 = 16_000;
/// The numbers one lease covers.
pub const LEASE_BLOCK: u32 = 64;
pub const LEASE_BLOCKS: usize = (BAND_SPAN / LEASE_BLOCK) as usize;

const FREE: u8 = 0; // not this process's (never leased, or another process held it when last tried)
const CLAIMING: u8 = 1; // a thread of this process is trying its lease
const OURS: u8 = 2; // leased (or used unleased) by this process

/// One process's leases under one directory.
pub struct Leases {
    dir:   PathBuf,
    first: usize,
    state: Vec<AtomicU8>,
    used:  Vec<AtomicU32>,
}

impl Leases {
    /// Leases under `dir`, walked from block `first` (a per-process start, so processes rarely contend).
    pub fn new(dir: PathBuf, first: usize) -> Self {
        Self {
            dir,
            first: first % LEASE_BLOCKS,
            state: (0..LEASE_BLOCKS).map(|_| AtomicU8::new(FREE)).collect(),
            used: (0..LEASE_BLOCKS).map(|_| AtomicU32::new(0)).collect(),
        }
    }

    fn block(&self, i: usize) -> usize {
        (self.first + i) % LEASE_BLOCKS
    }

    /// A number no other caller of this `Leases` has been handed, from a block this process holds, for which `free`
    /// answers `true`; `Err` naming the cause when no block is left.
    pub fn alloc(&self, free: impl Fn(u16) -> bool) -> Result<u16, String> {
        loop {
            for i in 0..LEASE_BLOCKS {
                let b = self.block(i);
                if self.state[b].load(Ordering::Acquire) != OURS {
                    continue;
                }
                loop {
                    let k = self.used[b].fetch_add(1, Ordering::Relaxed);
                    if k >= LEASE_BLOCK {
                        break; // used up: never re-entered
                    }
                    let p = (BAND_LO + b as u32 * LEASE_BLOCK + k) as u16;
                    if free(p) {
                        return Ok(p);
                    }
                }
            }
            // Every held block is used up: lease another, retrying the blocks other processes held before.
            let (mut again, mut refused) = (false, 0usize);
            for i in 0..LEASE_BLOCKS {
                let b = self.block(i);
                match self.state[b].compare_exchange(FREE, CLAIMING, Ordering::AcqRel, Ordering::Acquire) {
                    Ok(_) => {
                        if lease_block(&self.dir, b) {
                            self.state[b].store(OURS, Ordering::Release);
                            again = true;
                            break;
                        }
                        self.state[b].store(FREE, Ordering::Release);
                        refused += 1;
                    }
                    // Another thread is claiming it, or claimed it after the pass above with numbers left: look again.
                    Err(CLAIMING) => again = true,
                    Err(OURS) => again |= self.used[b].load(Ordering::Relaxed) < LEASE_BLOCK,
                    Err(_) => {}
                }
            }
            if again {
                std::thread::yield_now();
                continue;
            }
            let ours = self.state.iter().filter(|s| s.load(Ordering::Acquire) == OURS).count();
            return Err(format!(
                "no loopback port left to hand out (#1061): this process has used every number of the {ours} port \
                 block(s) it leased ({} numbers), and other processes hold the other {refused} of {LEASE_BLOCKS} blocks \
                 (lease files in {}). Too many test processes are running at once on this host; run fewer.",
                ours as u32 * LEASE_BLOCK,
                self.dir.display()
            ));
        }
    }
}

/// Take block `block`'s lease for the rest of the process: `false` only when another holder has it. On any other
/// failure the block is used unleased, and the first such failure is logged.
fn lease_block(dir: &Path, block: usize) -> bool {
    let path = dir.join(format!("block-{block}.lock"));
    let file = std::fs::File::open(&path).or_else(|e| {
        if e.kind() != std::io::ErrorKind::NotFound {
            return Err(e);
        }
        if !dir.exists() {
            std::fs::create_dir_all(dir)?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt as _;
                let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o1777));
            }
        }
        std::fs::OpenOptions::new().read(true).write(true).create(true).truncate(false).open(&path)
    });
    let failed = match file {
        Ok(file) => match file.try_lock() {
            Ok(()) => {
                std::mem::forget(file); // the lock lives until the process exits
                return true;
            }
            Err(std::fs::TryLockError::WouldBlock) => return false,
            Err(std::fs::TryLockError::Error(e)) => e,
        },
        Err(e) => e,
    };
    static WARNED: AtomicBool = AtomicBool::new(false);
    if !WARNED.swap(true, Ordering::Relaxed) {
        eprintln!(
            "alloc_port: the port lease {} cannot be taken ({failed}); this block is used without one, so another \
             test process may be handed its numbers (#1061). Further failures are not logged.",
            path.display()
        );
    }
    true
}
