## [2026-11-29] ingest | ER39 review round 1: a scoped splice carries its diff, not its subtree

The independent review of ER39 found that the first cut's scoped rule — clear the subtree in the remote's tree, then
lay ours — removed for good a page a second writer to the same scope had added (a stale curator publishing beside its
successor): its proposals had been tombstoned after apply, so nothing re-drained them. The durable finding: **"the
subtree is mine" is a topology promise, not one the merge can lean on** — a store states its changes since the common
ancestor, and only with no ancestor (unrelated roots) its whole subtree. `splice_changes` now takes the scoped diff
whenever a merge base exists.

Pages: `companions/wiki.md`. Outside the wiki: the feature page, `deprecations.md` §TBD-ER39, `CHANGELOG.md`.
