## [2026-11-28] ingest | ER9-F2: a group's projection keys are registrations; a rebuild leaves no gap

Engineering review ER9-F2 (pre-existing). A definition rebuild cancelled the old membership task and spawned the new
one; the old task's debounce window did not select on cancel, so it exited up to 50 ms later and tombstoned the
`gcap/` keys and cleared the opacity the new task had written. The durable finding: **a soft-state key written by
more than one task on a node is a registration, registered where the task is made** — ordering by first poll is not
an order. `gcap/` and group-requirement opacity now go through `HeldKey` (new `reassert`, `clear`); the debounce
selects on cancel and shutdown; the watcher arms a seam sleep for the first own capability's age-out while it
projects; `membership_governor::group_members` and `emergent::membership_snapshot` read `grp/` liveness as the store
does (an empty value is live), like the boundary, the watcher, `group_members_ctx` and consensus.

Pages: none in the wiki changed (the soft-state rule is ER10's, `owner-signed-records.md` unchanged). Outside the
wiki: `features/governed-membership.md`, `deprecations.md` §TBD-ER9-F2, `CHANGELOG.md`.
