## [2026-12-10] ingest | ER26: one reading of a cancelled A2A task; a stream's `working` is what a poll reads; D13

`docs/wiki/dev/security.md` gains the paragraph *One reading of an A2A task*, after *Three generations of A2A*. Plan:
`docs/plans/external-engineering-review-2026-11-26.md` row ER26 (*closed on evidence*, with rule 1's enumeration and
what is *not built*). `deprecations.md` §208; feature page `docs/features/a2a.md`; the adapter contract's A2A and SDK
cancellation cells.

- **The defect family.** A task's state had several writers and the senders did not read the record back:
  `TaskReservation::complete` returned nothing, so a send whose write was refused (a cancel had removed the record)
  still answered `completed` with the stop's text; `tasks/get` answered `-32001`; a stream said `working` while the
  record said `submitted`. Three readings of one task.
- **The rule now.** The task table is the gateway's one record; every answer is read from it after the write that
  decides it. `settle` replaced `complete` and is run on every exit after the reservation (unary and stream); the
  cancel's record `canceled` stays; a stream records a state before saying it (`TaskMark`).
- **The design choice** (each party promises only about itself): a send whose answer arrives once a cancel began
  waits for the cancel's decision (`CallSink::decide`/`decision`, a drop guard deciding `Undecided`), so it is never
  told something the gateway's record contradicts. Cost: a send may wait for the cancel's durable write plus the
  forward's answer (≤ 6 s). An unknown outcome is `-32603` to both parties, never a negative.
- **D13.** `configuration.blocking: false` / `returnImmediately: true` refused `-32004` by name.
- **Tests,** each seen failing first on main (1d718dcc) — three end to end in `call_cancel_tests.rs`, the send's
  answer in the disk-refuses test, two handler tests in `a2a_er26_tests.rs`; the `settle` test against a plant.
- **Not built:** a unary task reads `submitted` until it ends; `pushNotificationConfig` not refused; the 1.0 spelling
  `TASK_STATE_CANCELED` unchecked against the 1.0 enum.
