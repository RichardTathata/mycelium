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
  waits for the cancel's decision (as first built `CallSink::decide`/`decision`, a drop guard deciding `Undecided`; review round 1 replaced them with `begin_deciding`/`decided` and a read of the record), so it is never
  told something the gateway's record contradicts. Cost: a send may wait for the cancel's durable write (no timeout
  of its own) and the forward's answer (5 s and a second). An unknown outcome is `-32603` to both parties, never a negative.
- **D13.** `configuration.blocking: false` / `returnImmediately: true` refused `-32004` by name.
- **Tests,** each seen failing first on main (1d718dcc) — three end to end in `call_cancel_tests.rs`, the send's
  answer in the disk-refuses test, two handler tests in `a2a_er26_tests.rs`; the `settle` test against a plant.
- **Not built:** a unary task reads `submitted` until it ends; `pushNotificationConfig` not refused.
- **Review round 1 (same day).** The maintainer's rule: the send is answered exactly what the record says once the
  cancel has finished deciding; an unknown outcome is the canceller's `-32603`, task kept, never a terminal state. The
  one-shot decision became a count of deciding cancels (`CallSink::begin_deciding`/`decided`); each cancel answers from
  the record (`answer_from_record`); a lost forward answer no longer records the stop's text as `completed` (#821's
  confirm round did; its test changed in the open); a pre-0.2 re-send writes only over its own completed record; the
  SDKs raise `TaskCanceledError` for a cancelled send. Spec checked: 1.0 spells `TASK_STATE_CANCELED`, and has
  `returnImmediately`, not `blocking`.
- **Review round 2.** A later cancel reads its own forward's answer (`CallSink::forwarded` keeps each one, keyed by the
  order noted), so a cancel after a lost forward answer can still decide; `settle`'s `compute` closures build their
  value per attempt (papaya may retry); `TaskStatusUpdate.status?` named as a TypeScript source break; the two tests
  that raced a KV round trip hold the send before it parks (`HOLD_PARK`).
- **Review round 3.** A decisive forward answer is read before a newer undecisive one; a cancel after a decisive answer
  sends no forward; a call keeps at most 16 forward answers (oldest undecisive dropped, logged). Pre-existing, opened
  as #956: a repeated forward after the provider evicted its stop record reads a stopped task as `completed`.
