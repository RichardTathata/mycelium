## [2026-12-22] ingest | the doctor names an unreadable audit head journal

**What (#1074, follow-up to #995/#1073):** the audit head journal's unreadable-entry refusal moved from
`start_prepare` into `GossipAgent::preflight()`, gated as `start()` reads it (`compliance`, `[tls]` set, whatever the
sink). `mycelium doctor`, `mycelium-stem --doctor` and `doctor::run_attached` call `preflight()`, so they now report
it at stage `preflight`, field `persistence`, in `start()`'s words. The words come from one function,
`audit::head_journal_unreadable`; `start_prepare` still reads the journal for its value and maps a failure the same
way. Pages touched: `docs/features/doctor.md`, `docs/operations/diagnostics.md`, `docs/operations/audit.md`,
`docs/features/audit-trail.md`; `deprecations.md` §251.

**Durable knowledge:**
- **The doctor sees only refusals inside `preflight()` and `profile_check()`.** Any refusal `start()` makes elsewhere
  (in `start_prepare` after the state CAS) is invisible to it. A new refusal that a read-only check can reproduce
  belongs in `preflight()`, as `[authority]`'s `DurableEpochs::check` already did; a copy in `doctor.rs` would be a
  second promiser that can drift.
- **What stays with `start()`:** the head journal's open for writing (needs a sink attached in code), the WAL and the
  startup snapshot.
- Accepted edge: a second `start()` on a running agent now reads the live journal before it answers `AlreadyRunning`
  (detection only; `read_journal` tolerates a torn tail and compaction swaps by rename).
- Test: `the_doctor_names_an_unreadable_audit_head_journal_and_opens_nothing` (`src/doctor.rs`), seen failing on the
  unfixed code (the doctor reported no refusal).
