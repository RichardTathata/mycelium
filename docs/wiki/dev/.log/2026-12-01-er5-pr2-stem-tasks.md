## [2026-12-01] ingest | ER5 PR 2: a dropped stem ends its own tasks; an aborted re-probe round starts no queued probe

The second half of ER5 (`docs/plans/engineering-review-urgent-fixes.md` §7, items 5–7). A tokio `JoinHandle` dropped
detaches its task, so a `Stem` field of that type is an ownership claim the drop does not keep: only `stop()` aborted the
re-probe, `[[serve]]` and peer-serve tasks. They are now held by a crate-private `AbortOnDrop` (`mycelium-wasm-host/src/task.rs`,
moved from the egress proxy), so a drop and a stop are the same by construction. The same shape inside the re-probe
round: each entry's task was a detached `JoinHandle`, so aborting the round left queued probes to start on the freed
slots; a `JoinSet` owned by the round aborts them with it — **after closing the slots**, because an abort is not
immediate: a slot freed by an aborted holder could wake a queued task whose own abort had not landed (the test caught
it once under load). Abort a group of tasks that share a semaphore by closing the semaphore first. A probe already on the blocking pool is not cancellable and
ends at its own timeout (stated *not built*).

The lesson worth keeping: **a task whose life belongs to an owner is held by a guard that aborts it, never by a bare
`JoinHandle` field** — the enumeration grep (`tokio::spawn|spawn_blocking|JoinHandle|JoinSet|abort\(\)|impl Drop|AbortOnDrop`)
finds the rest. The binary's store mirror task lives for the process and is not a stem task (determined by reading).

No lock or lock-order change. Outside the wiki: `docs/features/stem.md`, `declared-activation.md`,
`docs/guide/deprecations.md` §179 (provisional), `CHANGELOG.md`, the plan's §7 closure.
