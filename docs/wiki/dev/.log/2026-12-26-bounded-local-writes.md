## [2026-12-26] ingest | A local write's waits are bounded; the journals' syncs leave the runtime (#1152, #1160)

- The WAL's acknowledgement and room in a gossip shard were waited for without a bound. Both end now
  (`wal_ack_timeout_ms` 5 000, `gossip_room_timeout_ms` 2 000), and the receipt says `LocalDurability::Unknown`.
- **The bound ends the wait, not the write.** What the store, the log's order, a later write, a required sync and a commit do
  after it is in runtime-invariants § Persistence, with the rules a change must keep.
- **Moving the journal's sync off the worker removed what kept one-thread tests off the disk**: the writer blocking the only
  thread. `bound_outside_one_thread_tests` says it outright instead (testing.md, *A `Strict` evidence journal…*).
- **A journal's lock is held by its messages too**: with the write on another thread, a handle dropped mid-write freed the file
  under it. Seen failing on the old writer: the second open succeeded.
- **A diagnostic's clock reading is a choice in a trace.** Timing the journal's append through the clock seam made the
  checked-in recovery recording diverge, and the diverged replay hung in the fleet's shutdown instead of failing. The
  reading is off the kernel now. Run `--features sim,test-util,tls --test faults_recovery_replay` after touching a journal.
- **The evidence journal's bound is a setting** (`evidence_ack_timeout_ms`, applied at attach), and a slow append says whether
  the write and sync calls held it or the process did. An example refused in CI on a slow disk is why; the examples and
  templates name 20 s.
- **#1149 stays open.** If its stall was at the log or a shard, the next one answers and names the wait; the evidence of
  2026-12-23 points elsewhere, and nothing here shows a cause.

Pages: `dev/architecture/runtime-invariants.md` (§ Persistence), `dev/testing/testing.md`.
