## [2026-11-28] ingest | ER15's siblings: the opacity loops wake at an expiry too

Found while building ER15 and fixed in the bucket under the maintainer's amended rule (significant: a wrong decision,
a doc promise not kept). `run_consolidated_opacity_watcher` (`src/agent/capability_ops.rs`, a requirement's opacity)
and an emergent group's `requires` loop (`src/agent/emergent_groups.rs`) judged satisfaction at read and woke only on
a key change. The group loop's reassert ticker does not re-judge. So a need whose last provider went quiet stayed
non-opaque, which demand-driven provisioning reads, until someone wrote. Both now take the same
`next_freshness_change_ms` wake as the four watches (streams `requirement/opacity-expiry`, `group/requires-expiry`).
This supersedes the "siblings left" paragraph of `2026-11-28-er15-watch-expiry.md`.
