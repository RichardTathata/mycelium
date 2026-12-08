## [2026-12-08] ingest | #937's last round: spread the non-SWIM re-sync's starts

- Nodes started together walked their forwarding members from the lowest address in step, so a seed that sorts first
  took about N pulls in one window every k windows; N/k is the average. Each node's first turn is now at a random
  member drawn through the replay seam (`first_turn`, `SELECT_STREAM`), then in order. Unit test:
  `reconcile_tests::the_resync_turn_starts_at_the_drawn_offset`.
- `request_state`'s `()` → `bool` is recorded as a source change the compiler names (§202); the cap warning's rate limit
  is stated as process-wide (it names the key, not the node: the store holds no node id).
- Page touched: `architecture/runtime-invariants.md`.
