## [2027-01-01] ingest | an answer that was sent is not taken back

- **The review of #1219, J1.** A member held `grant/…/issued` with the latest stamp there is. The issue answered `503 superseded` and was forgotten, though each
  try had sent the signed grant: the holder had it, and the node could neither revoke it nor issue it again.
- **A write has two failures, and only one may be forgotten.** One the log did not take was never applied or sent. One that was written over was sent each time.
  The arms that forget (`SpentDecisions::withdraw`, `take_back`) are for the first alone.
- **A caller that is gone takes nothing back:** the journal has the answer before anything is sent, and a dropped handler undoes none of it.
- **The same at the client:** `mycelium dev consent` tells a request that never left from one whose answer was lost (`outcome_unknown`).
- **A verdict is kept with what it was given on** (`grant_refusals::verified`: the record's bytes and the node's keys), so the lists verify each refusal once.
- Pages: `docs/features/grants.md`, `docs/features/consent-certificates.md`, `docs/guide/deprecations.md` §295.
