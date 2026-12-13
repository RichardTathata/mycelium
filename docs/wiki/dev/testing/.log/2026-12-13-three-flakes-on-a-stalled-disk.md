## [2026-12-13] ingest | three flakes on one stalled CI disk (run 49096523411, PR #980), #926's family

One job's disk stalled and three tests failed that #980 could not reach. None is a product defect in #980.

- **The I4 soak** (`a_thousand_cancellable_calls_…`): `soak_node` opened its evidence journal `Strict`; an append past
  the journal's 5 s `ACK_TIMEOUT` refused a call `evidence_not_recorded`. The first observed flake at a site #926
  listed. Now `Lenient` (the tests are of cancellation; none reads the journal). Plant: 6 s before the evidence
  journal's fifth append, failing before and passing after.
- **The collector-backlog test** (`a_cancel_is_on_disk_inside_bound_1_…`): it collected at `n.now()` after a quiet phase
  of five mints, and a slow phase aged the quiet calls past their floors (1 002 against 1 000). Now it collects at the
  instant the backlog's wait ended. Plant: 2.5 s after the quiet revokes, 1 010 against 1 000 before, passing after.
- **The change-of-roots compaction test** (`a_change_of_roots_compacts_…`): a compaction rewrite past the 5 s ack
  counts `compaction.failed`, and `change_roots` answers `Ok` with the kept anchor not journaled. Its subject is that
  durability: no `Lenient`, no current-thread runtime (the re-fold needs a second worker), and no seam short of a wider
  timeout. Only the message changed: its durability assertions, and the file's siblings', print the ledger's journal
  counters. Plant: 6 s in the writer's rewrite arm; it still fails under it, now naming `compaction.failed 1`.

**Open question, for I2's PR 2b:** should `change_roots` answer `Ok` (a warning and a counter) when a kept anchor is
not durable, or refuse, or say how durable it is? I2's PR 2b is to persist a Narrowed phase on that answer
(`src/agent/mod.rs`, `change_roots`' R4 comment).
Page: [testing](../testing.md) § "A `Strict` evidence journal makes a test's verdict depend on the disk".
