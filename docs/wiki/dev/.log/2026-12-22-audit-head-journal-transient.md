## [2026-12-22] ingest | a transient head-journal error no longer stops audit mirroring

**What (#1088, first half):** the audit sink drain (`start_commit` in `src/agent/lifecycle.rs`) set
`head_journal_failed` and logged "mirroring … is stopped … restart the node" on every `Err` from `HeadJournal::record`.
It now classifies the error with `HeadJournalError::of` (`src/agent/audit.rs`), an exhaustive match over
`JournalError` with no catch-all: `Failed` is `Poisoned`, `Closed` is `Closed` — both set the flag and log the
one-time `error` — and `Saturated` / `DeliveryUnknown` are `Transient`: counted in `audit_sink_unmirrored`, warned,
and mirroring continues. The flag stays sticky. A hung disk (every append times out, then the queue fills) reads
transient record by record, so the drain counts records in a row not acknowledged since the last `Ok`
(`/stats` `audit_head_journal_unacknowledged_streak`) and at 3 sets `audit_head_journal_stalled` with one `error`; the
next `Ok` clears both — without it this PR would have hidden a hung disk the old flag raised at the first timeout.
Docs amended in place: `deprecations.md` §245 (unreleased), `operations/audit.md`'s troubleshooting rows (a new row
for the stall), `operations/what-is-proven.md`'s #995 row, a CHANGELOG bullet for the two new `/stats` fields.

**Not built yet (the issue's main request, decided for PR 2):** an automatic reopen of the head journal in place,
gated on `HeadJournalError::Poisoned` or `Closed`; the reopen rewrites a fresh file; retries back off from 1 s to
60 s; the range of seqs not offered while it was down is logged at resume; a hung disk is detected (this PR's
`audit_head_journal_stalled`) and not reopened. The flag is cleared once a reopened journal takes an append.

**Durable knowledge:**
- **Only a failed write poisons a `Journal`.** `Saturated` (a full queue, refused before the writer sees it) and
  `DeliveryUnknown` (an ack dropped or later than 5 s — an fsync that slow is the realistic case; the record may be on
  disk) leave the writer as it was. A consumer that reads every `JournalError` as permanent overstates the failure.
- **`Journal::stalled` never recovers; `Hooks.stall` does.** The new test-only count (`Journal::open_with_hooks`,
  `audit::test_hooks::HEAD_JOURNAL_STALL`) drops that many appends unanswered, writing nothing, then the writer goes
  on. It is checked before the poisoned refusal and before `fault`, so with both set a stalled append leaves the fault
  for the next append.
- **A lost acknowledgement can hide a poisoning on the same append** (the write failed, its answer came late); the
  next record's append is then refused as `Failed`, which raises the flag.
- **Restart recovery from a torn head journal is now witnessed** (`mirroring_resumes_after_a_restart_repairs_a_failed_head_journal`):
  a gap test, not a regression test — seen failing against a planted skip of the torn-tail truncation and a planted
  recovery that ignores the journaled head. Its first pass removes the store so that the journal, not the store,
  decides the seq; its second keeps the store (the next seal is seq 2, past the record sealed while the journal was
  failed).
