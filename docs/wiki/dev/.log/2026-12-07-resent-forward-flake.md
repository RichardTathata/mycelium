## [2026-12-07] ingest | #929, the resent-forward flake: a far node's counter read once

- Root cause: `a_resent_forward_joins_the_providers_wait_and_does_not_overtake_its_answer` read the provider's join
  count once, as soon as the gateway's receipt returned. The joined repeat is counted by its own task, which the lead's
  answer wakes (`src/agent/exact_repeats.rs`, `src/agent/rpc.rs` `respond`). Nothing orders that count before the
  receipt. Seen once in CI (PR #921's run); not #921's.
- Fix: the test, and the storm test's `repeats(&p).0 >= 1`, poll the count with `until`. Fail-first: a 400 ms delay
  planted before the joiner's `note_answered` reproduced CI's panic exactly (every provider counter 0) on main's test.
  The fixed test passes with that plant. With the lookup planted off it still fails.
- Page touched: `testing/testing.md` § *The CI flake tier*, a paragraph on far-node counters read once.
