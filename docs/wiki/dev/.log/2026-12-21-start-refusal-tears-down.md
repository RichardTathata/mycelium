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
  `shutdown()` waits for it too (`released_within`, shared with the refused start's `undo`, bounded on the timer seam:
  5 s for a refused start, `min(timeout, 5 s)` for a shutdown).
- **A journal file's existence is not memory.** The grant-decision journal read `existed = path.exists()` to decide
  whether this node remembers its earlier answers (#886 F1, the start fence). A refused first start that created the
  file empty made the retry — and the next process — skip the fence. Deleting the file was tried and dropped (review
  round 2): the identity journals live under `base_path/identity/`, shared by every node id on one `base_path`, so a
  start refused for another agent's lock would unlink that agent's live journal; and a file removed after its lock is
  released can be opened by another process in the gap. **Nothing is deleted.** `grant_spent::open_journal` now
  remembers only when the journal existed, held at least one entry and every entry decoded; an empty one pays one
  fence window (fails closed). The other three journals (grant uses, revocations, client certificates) fold their
  entries and never read existence; `[authority]`'s evidence journal and durable epochs neither.
- **Guard flags: `released` and `disarmed`, not one `done`.** A start's future dropped while `undo` awaited (a caller's
  `timeout`, a `select!` against ctrl-c) used to find the guard "done" and skip the state's give-back: `Running` for
  good. `Drop` now gives the state back unless the start passed.
- **The state is taken before the boundary is marked**, and the bind address and node id are checked with the
  configuration, before either: a start that loses the CAS never touches `started`, so it cannot un-mark the boundary
  of the start that won (the hand-rolled reset after `profile_check` is gone; that refusal is the guard's now).
- **A `shutdown()` overtaking the prepare** is seen after it (the state no longer `Running`): `start()` undoes and
  answers `Shutdown` instead of committing loops behind a stopped agent (`TEST_BEFORE_COMMIT` is the test's seam).
- **#995's audit head journal (#1073) is a prepare step.** #1073 added its read and open — each a refusal, which set
  `Idle` by hand — after the identity was installed; in the split they are `start_prepare`'s, just before the WAL writer,
  and the opened `HeadJournal` reaches the sink drain through `Prepared`, the same handle as before. A refusal after it
  (the startup snapshot) drops it with the prepare; nothing is deleted. `shutdown()`'s journal wait does not need it:
  the drain task owns it and awaits every append, so it goes when the task set is drained.
- What outlives a refusal is listed in `GossipAgent::start`'s rustdoc (the replayed store in memory, a generated key
  or CA, the CA commitment's per-attempt counters, `wal.bin` while a dropped start's writer exits).
- Tests: `src/agent/start_refusal_tests.rs`, one per refusal class (replay, a grant journal, the startup snapshot, an
  identity journal, the CA commitment, the bulk trust); the gateway's `ready` refusal is not reachable by
  configuration. All six failed on the unfixed code (state left `Running`); with only an `Idle` reset planted, five
  still failed (a journal or `wal.bin` still owned, the identity records already published, two identity tasks left).
