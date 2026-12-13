## [2026-12-13] ingest | housekeeping (core): shutdown-raced stream sends, and review nits as tests

- **Un-raced sends at shutdown (#969's sibling family).** Enumerated with
  `grep -rnE '\.send\(.*\)\s*\.await' src mycelium-core/src` (plus a multi-line `rg -U` for `.send(..)` / `.await` on two lines, which
  found only reqwest calls). Bounded-channel sends in spawned tasks, now raced against shutdown through
  `capability_ops::send_unless_shutdown` (shutdown polled first): the grant stream (`http/grants.rs`, three sends and
  its wait), the log-group stream (`http/overlay.rs`; also stops at shutdown while acquiring or idle), the schedule run
  stream's work (`http/schedules.rs`, `hand_run`: the send and the answer wait), the A2A streamed send (`a2a.rs`,
  `send_all` and the grant watcher's two sends); `watch_capabilities` keeps #969's inline race. Already safe or not a
  spawned task: `mailbox.rs` (raced per drain, `drain_or_stop`, ER38 R7-04), `http/overlay.rs`' plain log subscribe
  (already raced); the mycelium-core sibling `KvHandle::subscribe_log_group` (the in-process log group, found by
  #978's adversarial review) is fixed in its own PR; `http/mesh.rs` `pull_tx.send` (in the response stream, not a task), `http/schedules.rs`
  `answer.send` (a handler; the one-slot channel is empty by construction), `llm.rs` `LlmBackend::stream`'s default
  (the caller owns both ends). Tests: one per shape, each awaiting the task's `JoinHandle` under a bound.
- **Review nits closed as tests:** the Planning gate is a caller-facing capauthz door (#971); `Drop for GossipAgent`
  marks the queues stopping (#959); #973's drained shard is shown non-empty before the drain (N1); a held `/mcp`
  table clock is an RAII guard (#961); the #917 seed test re-sends a Cluster signal per round (admission is a roll
  under fill, see [testing](../testing/testing.md)).
- **A transition counts what its Planning gate met once.** `transition` runs `check_sync_guards` at its snapshot and
  again at the commit (and on each retry); each run built its own `AuthzRead`, so a successful transition counted an
  unsigned capauthz policy twice, against #971's once-per-read. One read now spans the transition
  (`transition`, `commit_invoking_granted`; `transition_invoking`'s pre-check builds its own, for an `Invoking`
  target the gate never reads).
