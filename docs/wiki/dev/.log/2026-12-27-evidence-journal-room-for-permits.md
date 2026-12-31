## [2026-12-27] ingest | refusals leave room for permits in the evidence journal

- **#1079, first half.** The journal's queue was first come, first served, so a flood of refusals filled it and the strict profile then
  refused other callers' permits. At most 32 refusals wait for the disk now (`EvidenceJournal::append_refusal`).
- **A place in a queue is not enough.** A permit is written after those ahead of it, one sync each, and is refused once it has waited
  `evidence_ack_timeout_ms`. With 768 refusals ahead, and with 128 on a disk of 100 ms a sync, it had its place and was refused.
- **The limit counts refusals, not what waits.** Counting everything, callers of a *permitted* tool could keep the places taken and so
  hide other callers' refusals.
- **What waits for a record decides how it is handled**, not its verdict: `Recording::Awaited` for a permit, an execution, and what a door
  on the shadow rung admits; `Recording::OfRefusal` for the rest, answered at once.
- **"Every decision is recorded" was never what kept an action from running unrecorded.** The guarantee (rev 3) now says what does.
- Whether there was room is not a function of the inputs, and it decides what is chained and gossiped, so it goes through the replay
  seam as the send's own verdict (`chan_try_send_within`).
- **A wait that is over is not a record that has left the queue.** Giving a place back when the wait ran out let 32 more in every
  time, until the queue was full on a disk that stood still. The place goes back when the writer answers or drops the record.
- A test that reads a refusal's record waits for it.
- The limit for each presenter: `2026-12-27-refusals-by-presenter.md`.
- Pages: `docs/features/evidence-journal.md`, `docs/operations/audit.md`, `docs/operations/metrics.md`, `docs/guide/deprecations.md` §254.
