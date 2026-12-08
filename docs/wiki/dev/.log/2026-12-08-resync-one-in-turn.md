## [2026-12-08] ingest | #937's review: without SWIM, one periodic pull per window, in turn

- Finding: #927's first fix re-synced every forwarding member per window without SWIM, but without SWIM nothing de-pins
  the bootstrap peers, so a shared seed answered about N full-digest pulls per window. Now one live member per window,
  round-robin (`next_in_turn`, `src/agent/tasks.rs`), plus a newly added member at once; SWIM unchanged. The window
  restarts only on a queued request (`request_state` returns `bool`).
- Restated the repair bound: about one window plus a tick after a pull that is answered, from a member that holds the
  value; the repair arrives unsigned by anti-entropy and is verified at read (owner-signed rule). The store's cap
  warning is rate-limited (a capped node takes a near-full re-send each window).
- Fail-first: `lib_tests::swim_off_the_periodic_resync_pulls_one_member_per_window_in_turn` saw 9 pulls in 3.5
  windows, three per tick, on #937's first head `26e4c27d`.
- Pages touched: `architecture/runtime-invariants.md` (§ every receive-side drop); outside the wiki,
  `docs/features/gossip-kv.md`, `docs/guide/deprecations.md` §202, `docs/reference/configuration.md`.
