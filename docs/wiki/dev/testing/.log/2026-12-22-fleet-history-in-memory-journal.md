## [2026-12-22] ingest | The fleet-history tests' evidence journal goes in memory (#926)

The last sites #926 listed as exposed: `src/agent/fleet_history_tests.rs` opened a real-disk `Strict` evidence journal
on multi-thread runtimes (`node_with`, the MCP door test's `start`, the k2-bounds node).

- **Why the earlier answers did not fit:** a history-limited verdict is decided on the journal's acknowledged records.
  Under `Lenient` a lost acknowledgement marks the history lost (`HistoryIndex::note_lost`) and the next limited call
  decides `Indeterminate`, so neither profile takes the disk out; one thread would freeze the 2–3-node consensus
  ballots behind a blocking fsync.
- **Fix:** a test-only `Journal::in_memory` (`src/agent/journal.rs`) whose writer stores each record and acknowledges it
  at once, in order, and `EvidenceJournal::in_memory_for_test` / `records_for_test` over it
  (`src/agent/evidence_journal.rs`). The records live in a test-only papaya registry keyed by the journal's unique
  `<in-memory:N>` path, so the production struct is untouched. The fleet tests keep `Strict`.
- **The two tests that read `node_with`'s records from disk** (`an_abandoned_check_records_nothing_and_counts_nothing`,
  `an_abort_after_the_record_keeps_the_permit_counted`) read `records_for_test` instead; the second read through
  `unwrap_or_default`, so missing it would have failed as a 10 s timeout, not a read error.
- **Boundary:** the double's `OnDisk` acknowledgement is a stand-in. Durability, on-disk order and the lost
  acknowledgement stay tested on real files in `journal.rs` and with `EvidenceJournal::stalled`.
- **Coupling recorded in testing.md:** the current-thread answer relies on the writer running its blocking `sync_data`
  on an async worker; moving it to `spawn_blocking` would expose every current-thread `Strict` test.
- **A race it exposed:** `a_forged_time_in_a_live_members_entry_is_scrubbed_by_its_owner` failed 1 of 4 module runs
  once the post answered sooner: it forged before the owner's entry reached the forger, so the forgery could carry the
  earlier HLC stamp and lose LWW at both nodes. It now waits for the owner's entry at the forger first (0 of 6 after).
- **Fail-first:** a 6 s stall planted before each real journal's first append failed 31 of 54 module tests before and
  none after. The record readers still catch their subjects: the abort test fails with the permit disarmed after the
  record, the abandoned-check test with `abandon` detaching instead of aborting; the double's unit test fails with its
  acknowledgement dropped.
