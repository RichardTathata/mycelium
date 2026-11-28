## [2026-11-28] ingest | ER15: a standing watch learns of an expiry

R10-07 (`docs/plans/external-engineering-review-2026-11-26.md` §4, tier 2). Freshness is a judgement at read, so the
watch loops in `src/agent/capability_handle.rs` reached a provider's expiry only through someone else's write. The
four loops (`watch_capabilities`, `watch_requirement`, `watch_wiring`, `watch_demand`) now select on a third arm: a
`sim_seam::sleep_ms` to the next freshness change among the entries they read
(`capability_ops::next_freshness_change_ms`).

The durable rule: **a reader that judges time-dependent state at read, and pushes its judgement, needs a wake at the
judgement's next boundary as well as on change.** The boundary is computed from the data, never polled. It goes
through the timer seam and is floored and capped. A timer wake publishes only what changed.

Siblings found and left, stated on the feature page: `run_consolidated_opacity_watcher` (a requirement's opacity) and
an emergent group's `requires` opacity loop (`emergent_groups.rs`) re-read only on a key change. The latter has a
reassert ticker that does not re-judge.

Pages: none in the wiki. Outside it: `docs/features/capability-discovery.md`, `docs/guide/deprecations.md`
§TBD-ER15, `CHANGELOG.md`.
