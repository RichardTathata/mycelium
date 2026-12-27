## [2026-12-27] ingest | the audit head journal starts anew after a failed append

- **#1088, second half.** The sink's drain retries a poisoned or lost head journal with the first record that comes 1 s after the
  failure, doubling to 60 s. The flag clears on the first acknowledged append, not on the reopen.
- **After a failed fsync the file is not a source.** The system may drop the pages it could not write and call them clean, so a frame can
  read back and be gone after a power loss. `Journal::open_anew` writes a fresh file with what its consumer knows (here the last
  acknowledged entry) and never reads the old one. A restart still repairs by scanning, which does not have this protection.
- **Why it is safe:** the drain is the writer's only sender, the queue is in order, and the refusal is the writer's last word on all
  that was sent before. The journal's lock keeps a second writer out while a hung reopen still holds a thread.
- With no new audit record nothing is retried.
- Pages: `docs/operations/audit.md`, `docs/features/audit-trail.md`, `docs/guide/deprecations.md` §245, `docs/operations/what-is-proven.md`.
