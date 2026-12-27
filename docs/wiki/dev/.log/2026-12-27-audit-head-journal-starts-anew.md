## [2026-12-27] ingest | the audit head journal starts anew after a failed append

- **#1088, second half.** The sink's drain retries a poisoned or lost head journal with the first record that comes 1 s after the
  failure, doubling to 60 s. The flag clears on the first acknowledged append, not on the reopen.
- **After a failed fsync the file is not a source.** The system may drop the pages it could not write and call them clean, so a frame can
  read back and be gone after a power loss. `Journal::open_anew` writes a fresh file with what its consumer knows (here the last
  acknowledged entry) and never reads the old one. A restart still repairs by scanning, which does not have this protection.
- **Why it is safe:** the drain is the writer's only sender, the queue is in order, and the refusal is the writer's last word on all
  that was sent before.
- **After review.** (1) It made missing directories: with the volume unmounted a second journal began in the empty mount point, and the
  first, back again and older, let a seq be signed twice. It starts anew only over a journal that is there. (2) A lock does not
  bound what can hang before it: the lock file's own open can. One try at a time, its handle kept, and one that wakes after its
  owner has gone asks before it renames. (3) A wait on this host's disk does not belong in a recording: inside a `select!` the
  recorded sleep takes a place in the trace even when it did not run out. (4) Two seals can reach the drain swapped, so a range is a
  lowest and a highest, not a first and a last.
- **A path does not say which file.** A start without its volume leaves a journal under the mount point, and "there" was true of it. The
  journal remembers its device and inode, taken again at each rename of its own, the moment it is done: a start that fails after its
  rename must know its own file at the next try. A compaction asks the same before it replaces anything, for every journal.
- With no new audit record nothing is retried.
- **A captured warning can go missing in a full test run:** with one subscriber registered, `tracing` asks the thread that reaches a call
  site first, and another test's thread has none, which switches the site off for all. `test_util::Warnings` registers a second.
- Pages: `docs/operations/audit.md`, `docs/features/audit-trail.md`, `docs/guide/deprecations.md` §245, `docs/operations/what-is-proven.md`.
