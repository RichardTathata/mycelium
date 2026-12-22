## [2026-12-22] ingest | a transient head-journal error no longer stops audit mirroring

**What (#1088, first half):** the audit sink drain (`start_commit` in `src/agent/lifecycle.rs`) set
`head_journal_failed` and logged "mirroring … is stopped … restart the node" on every `Err` from `HeadJournal::record`.
It now classifies the error with `HeadJournalError::of` (`src/agent/audit.rs`), an exhaustive match over
`JournalError` with no catch-all: `Failed` is `Poisoned`, `Closed` is `Closed` — both set the flag and log the
one-time `error` — and `Saturated` / `DeliveryUnknown` are `Transient`: counted in `audit_sink_unmirrored`, warned,
and mirroring continues. The flag stays sticky. Docs amended in place: `deprecations.md` §245 (unreleased),
`operations/audit.md`'s two troubleshooting rows, `operations/what-is-proven.md`'s #995 row.

**Not built (the issue's main request):** reopening and repairing the head journal in place after a poisoned writer,
without a restart, and clearing the flag once a reopened journal takes an append. It waits on the maintainer's
decisions (bounded backoff or an operator action; whether records withheld while the journal was down are journalled
and offered later; §245's "until a restart"). `HeadJournalError::Poisoned` is the variant that reopen will be gated on.

**Durable knowledge:**
- **Only a failed write poisons a `Journal`.** `Saturated` (a full queue, refused before the writer sees it) and
  `DeliveryUnknown` (an ack dropped or later than 5 s — an fsync that slow is the realistic case; the record may be on
  disk) leave the writer as it was. A consumer that reads every `JournalError` as permanent overstates the failure.
- **`Journal::stalled` never recovers; `Hooks.stall` does.** The new test-only count (`Journal::open_with_hooks`,
  `audit::test_hooks::HEAD_JOURNAL_STALL`) drops that many appends unanswered, writing nothing, then the writer goes
  on. It is checked before the poisoned refusal and before `fault`, so with both set a stalled append leaves the fault
  for the next append.
- **Restart recovery from a torn head journal is now witnessed** (`mirroring_resumes_after_a_restart_repairs_a_failed_head_journal`):
  a gap test, not a regression test — seen failing against a planted skip of the torn-tail truncation and a planted
  recovery that ignores the journaled head.
