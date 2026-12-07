## [2026-12-07] ingest | #927, a frame dropped between settled peers is repaired with SWIM off

- Root cause: without SWIM the health monitor pulled state only on events (startup, a first ping, a bootstrap peer
  appearing, a forwarding-set add); the periodic re-sync of settled forwarding members ran only in the SWIM branch.
  Every receive-side drop that relies on a later pull (unknown signer, reconnect backoff, a full queue, an ignored
  `StateRequest`, `kv_write_local`) was therefore permanent between settled peers. The federation suite's gateway lost
  a provider's caller-context marker this way.
- Fix: the non-SWIM branch runs the same once-per-resync-window pull (`run_health_monitor`, `src/agent/tasks.rs`),
  keeping the on-add pull. Fail-first: `lib_tests::swim_off_a_frame_dropped_between_settled_peers_is_repaired_by_anti_entropy`
  failed on main `1f62e816` ("B never received the dropped write") and passes with the fix.
- Pages touched: `architecture/runtime-invariants.md` (new section), `architecture/architecture.md` (folder note);
  outside the wiki, `docs/features/gossip-kv.md` and `docs/guide/deprecations.md` §202.
