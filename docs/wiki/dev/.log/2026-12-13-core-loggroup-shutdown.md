## [2026-12-13] ingest | the in-process log-group task ends at shutdown (#978's core sibling)

#978 raced `src/`'s stream sends against shutdown, enumerating `src/` only; its adversarial review found the same
defect in `mycelium-core`: `KvHandle::subscribe_log_group` (`mycelium-core/src/kv_handle.rs`) never subscribed to
`ctx.shutdown_tx`, so with its receiver held it re-wrote `lock/clog/{stream}/{group}/claim` every 100 ms after
shutdown, and its `tx.send(..).await` on a full receiver waited for a reader. It now takes the ER8 shape of
`subscribe_log` beside it: shutdown checked at the top of each round, the send and the idle wait each in a `biased`
`select!` with shutdown first (the idle wait also on `tx.closed()`).

Durable knowledge:
- **Enumerate the family across every crate, not the one the first defect was in.** `mycelium-core/src` was
  searched the same way (`\.send\(.*\)\s*\.await`, the two-line `.send(` / `.await` form, `reserve` /
  `send_timeout`, spawned loops that sleep or tick); the group task was the only spawned loop with no shutdown arm.
  The others stop at shutdown (`subscribe_log`, `rate::run_rate_decider`, `kv_persist`'s persist loop, `mesh_handle`'s
  emit and staleness loops, SWIM's listener and prober, the peer writer) or end with their consumer (the WAL senders,
  the outbound queue sends, the fast-path and anti-entropy `StateResponse` sends, whose writer stops at shutdown), or
  are bounded by a deadline (`ops`' `send_counted_until`, SWIM's spawned single probes).
- The idle wait's `tokio::time::sleep` stays a direct call (it was already one of `kv_handle.rs`' three sim-seams
  baseline sites); the count is unchanged.

Tests: `an_idle_log_group_subscription_ends_at_shutdown` and
`a_log_group_subscription_parked_in_a_send_ends_at_shutdown` (`src/agent/kv_handle_tests.rs` — `mycelium-core` has no
test constructor for a `CoreCtx`). Pages: `docs/features/log-overlay.md` (the group consumer's end), `CHANGELOG.md`.
