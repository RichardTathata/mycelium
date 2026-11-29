## [2026-11-29] ingest | ER39: a Git store's publish keeps its removals

Engineering review R23 (wiki). `GitStore::publish`'s non-fast-forward retry seeded a private index with the remote
head's tree and laid this store's scope over it with `update-index --index-info`. An overlay can only add or replace,
so a page `remove_page` had erased came back at the tip whenever another group published first — the erasure verb
undone, with `publish` returning `Ok` and the ancestry tripwire blind to it. The durable finding: **a merge a store
writes must carry what it removed, not only what it holds** — a store promises its own part of the tree. Fix
(`splice_changes`): a scoped store removes every remote path under its `subdir` before laying its files (exact, needs
no ancestor, so cold-start roots still splice); a whole-tree store carries the diff since the merge base (additions,
edits, removals), which also stops it reverting another writer's edit of a page it did not touch (a sibling found
while building). The git mirror (`sink.rs`) has no merge path: a non-fast-forward push there fails, best-effort.

Pages: `companions/wiki.md` (the P6.3 failover line). Outside the wiki: the feature page `wiki-substrate.md`;
`deprecations.md` §TBD-ER39; `CHANGELOG.md`.
