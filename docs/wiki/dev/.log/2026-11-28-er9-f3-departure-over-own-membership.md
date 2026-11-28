## [2026-11-28] ingest | ER9-F3: the watcher leaves only the membership it projected

Engineering review ER9-F3 (pre-existing; ordering changed by ER9 round 1). The emergent-group watcher's `to_drop`
wrote a departure for any projected emergent group that stopped matching — a fresh tombstone over a membership the
application had already left, and, over a join made by hand in the same window, one that won LWW. The fix keeps the
`grp/{group}/{self}` stamp the projection began on (`GroupProjection::member_ts`) and leaves only while the entry
still carries it (`leave_if_ours`), at a mismatch and at the watcher's exit. Promise reading: the watcher withdraws
only the promise it made or took up — the same rule as ER10's registrations, by stamp instead of by table.

Pages: none in the wiki. Outside it: `features/governed-membership.md`, `deprecations.md` §TBD-ER9-F3, `CHANGELOG.md`.
