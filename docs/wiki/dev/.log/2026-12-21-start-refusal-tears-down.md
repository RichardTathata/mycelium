## [2026-12-21] ingest | a refused start leaves the agent as it was before the call

**What (#1069, follow-up to #1062):** `GossipAgent::start` is split in two. `start_prepare` runs every step that can
refuse — preflight, the boundary and profile check, the state taken, the persistence directory and its ownership, the
binds, replay and the grant journals, the TLS identity's fallible steps (`prepare_identity`: load, key history, the
revocation and client-certificate journals, the revoked-own-key refusal, the CA commitment's pin), the bulk client
(`bulk::prepare_bulk_trust`), the gateway's `PreparedGateway::ready`, and last the WAL writer with its startup snapshot.
`start_commit` cannot fail (it returns `()`): it installs the WAL and the identity in their `OnceLock`s, publishes the
identity records, installs the bulk client and spawns every loop, the identity watcher and maintenance task included.
A `StartGuard` owns what the prepare took — the `Idle` → `Running` transition (only when this call made it), the WAL
writer before the snapshot, the four journals — and gives it back on every `Err`: awaited by `start()` (the writer
stopped and each journal's last handle gone, bounded at 5 s on the timer seam, then `Idle`), or by `Drop` if the start's
future is dropped. Pages touched: `architecture/runtime-invariants.md` (Persistence, invariant 4).

**Durable knowledge:**
- **A refused start leaves the agent as it was before the call**: `Idle`, the boundary unmarked, no task in the set,
  no writer or journal owning a file, nothing installed in a `OnceLock` and nothing published — so a retry behaves
  like a first start. Two effects of earlier steps outlive a refusal by design: the host-policy seal (SR3) and, with
  `gateway` + `tls`, the run-once call-issuer loops.
- **A `OnceLock` set during `start()` is a point of no return.** `task_ctx.wal` and `task_ctx.tls` cannot be unset
  through `&self`; a refusal after either was set left a retry running on the dead writer (the new handle's `set` is
  ignored, `let _ =`). So every refusal must precede both — the reason for the split rather than a guard alone.
- **A journal's lock is not released by `close_journal` alone**: an append task holds its own `Arc<Journal>` until it
  settles (the revocation fold journals this node's own anchor during `own_key_revoked`), so the lock goes only with the
  last handle. `close_journal` now returns the handle so a caller can wait for it; the start guard does.
  **Not done here:** `shutdown()` closes the journals without that wait, so a restart in the same process straight
  after a shutdown can still meet a journal an in-flight append holds.
- Tests: `src/agent/start_refusal_tests.rs`, one per refusal class (replay, a grant journal, the startup snapshot, an
  identity journal, the CA commitment, the bulk trust); the gateway's `ready` refusal is not reachable by
  configuration. All six failed on the unfixed code (state left `Running`); with only an `Idle` reset planted, five
  still failed (a journal or `wal.bin` still owned, the identity records already published, two identity tasks left).
