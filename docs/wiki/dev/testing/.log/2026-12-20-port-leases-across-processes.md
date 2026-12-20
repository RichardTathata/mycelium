## [2026-12-20] ingest | Two test processes shared a port and its directory (#1061)

Two `consensus_votes_to_proposer_tests` tests failed a full local lib run at `start().unwrap()`; alone they passed.

- **Error:** `start()` refused with `field 'persistence'`: `…/mycelium-votes2p-{port}/…/kv/wal.bin is owned by another
  handle or process`, or `syncing directory …/mycelium-votes2p-{port}: No such file or directory` (another process's
  `remove_dir_all`), or the grant-use journal could not be opened.
- **Cause:** `alloc_port` was process-unique only. Two concurrent test processes' pid-seeded windows can overlap, the
  number is free between bind-verify and the node's bind, and the listener's `SO_REUSEPORT` lets both processes bind
  it; the test's directory was keyed by the port alone. The page had recorded the gap as silent cross-talk.
- **Fix:** block leases (`tests/support/port_lease.rs`, included by `alloc_port` and `tests/support/ports.rs`): an
  OS lock per block of 64 ports, held for the process's life, other processes' blocks skipped. Fixes every port-keyed
  test directory at once rather than each of the ~200 sites.
- **Review round 1 (S1):** the first version cached a refused block for life and let its cursor wrap the band, so
  under contention a process re-entered its own blocks and reissued numbers after 64 × (blocks it got) allocations,
  the #1061 class inside one process. Now each number of a block is handed out once, refused blocks are retried when
  a new one is needed, and an exhausted process panics with the counts. A full lib run leases about 36 blocks, so
  about six full suites fit on one host. Also: the fallback is logged once (M1), and the lease file is opened
  read-only with a `1777` directory so a second user's run still leases (M2).
- **Review round 2:** a symlink planted at a lease file's name was followed by the create-on-`NotFound` open. Now
  the directory must be a real `1777` one (else unleased and logged), an existing lease file must be a regular file,
  and a missing one is created `O_CREAT | O_EXCL`. Fail-first: `a_symlink_planted_at_a_lease_file_is_not_followed`
  failed with the old open planted back (the symlink's target was created).
- **Fail-first:** with `alloc_port`'s seed planted to one constant, three concurrent runs of the module failed 16, 12
  and 13 of 17 tests with those errors; with the leases and the same plant, six concurrent runs (two rounds of three)
  passed 17/17. The unit tests failed with the lease planted to answer `true` (port 16000, in the held block), with a
  used-up block planted to start over (port 16320 handed out twice), and with a refused block planted to stay refused
  (the refusal named 244 other blocks, not 249).
Pages: `dev/testing/testing.md` (§ Ports, the paragraph *`alloc_port` is exclusive across processes, by lease*).
