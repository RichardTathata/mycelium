## [2026-12-26] ingest | two primaries of one tuple-space or blackboard namespace become one (3.0.0, #1176)

- **The fault was permanent, not brief:** a primary never looked for another, in both crates. `companions.md` said
  "brief split-brain".
- Shared half in `src/ring_handover.rs` (terms, the gate, the offer/adopt round) and `election::standing` / `preferred`;
  each crate has its own `watch_rivals`, `give_way`, `join`. The five rules are on
  [companions/tuple-space](../companions/tuple-space.md).
- **A mirror that promoted beside a live primary went on from the same id fence**, so both gave the next number to
  different items. Found while designing the merge; a promotion now begins a term and jumps its ids.
- **A node restarted under its old address sends at once and is sent nothing** until its peers' reconnect backoff ends
  (5 s by default). It elected itself beside a serving primary every time in one test. `connected_peers()` does not show
  it: that is the outbound side. The election now waits until it has *heard* an advertisement, for a bounded time.
- Pages: the two companion pages, [lock-order](../concurrency/lock-order.md) rows 24, 26, 27, 29,
  `docs/operations/companions.md`, both feature pages, `what-is-proven.md`.
