## [2026-12-20] ingest | Two test processes shared a port and its directory (#1061)

Two `consensus_votes_to_proposer_tests` tests failed a full local lib run at `start().unwrap()`; alone they passed.

- **Error:** `start()` refused with `field 'persistence'`: `…/mycelium-votes2p-{port}/…/kv/wal.bin is owned by another
  handle or process`, or `syncing directory …/mycelium-votes2p-{port}: No such file or directory` (another process's
  `remove_dir_all`), or the grant-use journal could not be opened.
- **Cause:** `alloc_port` was process-unique only. Two concurrent test processes' pid-seeded windows can overlap, the
  number is free between bind-verify and the node's bind, and the listener's `SO_REUSEPORT` lets both processes bind
  it; the test's directory was keyed by the port alone. The page had recorded the gap as silent cross-talk.
- **Fix:** block leases in `alloc_port` (and `tests/support/ports.rs`): an OS lock per block of 64 ports, held for
  the process's life, other processes' blocks skipped. Fixes every port-keyed test directory at once rather than
  each of the ~200 sites.
- **Fail-first:** with `alloc_port`'s seed planted to one constant, three concurrent runs of the module failed 16, 12
  and 13 of 17 tests with those errors; with the leases and the same plant, six concurrent runs (two rounds of three)
  passed 17/17. The unit test failed with `lease_block` planted to answer `true` (port 16000, in the held block).
Pages: `dev/testing/testing.md` (§ Ports, the paragraph *`alloc_port` is exclusive across processes, by lease*).
