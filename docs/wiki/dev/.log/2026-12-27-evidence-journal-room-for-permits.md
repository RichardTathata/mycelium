## [2026-12-27] ingest | refusals leave room for permits in the evidence journal

- **#1079, first half.** The journal's queue was first come, first served, so a flood of refusals filled it and the strict profile then
  refused other callers' permits. Now at most 128 of the 1,024 places go to refusals (`Journal::append_where_there_is_room`).
- **A place in a queue is not enough.** With 768 refusals ahead a permit had its place and was refused all the same: one sync each took
  longer than the five seconds its record may wait. The number follows from that bound and the time of a sync, not from the
  queue's length.
- **What waits for a record decides its place**, not its verdict: `Recording::Awaited` for a permit, an execution, and what a door
  on the shadow rung admits; `Recording::OfRefusal` for the rest.
- **A refusal without a place is answered as itself.** Before, a full queue turned it into `evidence_not_recorded`.
- Whether there was room is not a function of the inputs, and it decides what is chained and gossiped, so it goes through the replay
  seam as the send's own verdict (`chan_try_send_leaving`).
- The rate of refusals for each presenter is the second half.
- Pages: `docs/features/evidence-journal.md`, `docs/operations/audit.md`, `docs/operations/metrics.md`, `docs/guide/deprecations.md` §254.
