## [2026-11-28] ingest | ER31: the governors replace, diagnose per group, and refuse an inverted band

R9-03, R9-06 and R9-10 (`docs/plans/external-engineering-review-2026-11-26.md` §4, tier 2).

The durable rules:

- **A fleet intent replaces its predecessor; it does not merge.** Merging is the reading `docs/operations/tuning.md`
  denies. An unnamed field takes the value an evaporated intent leaves. This holds for both `apply_fleet`
  (`tuning_governor.rs`) and the timing `apply`. Promise reading: the publisher states the whole of what it intends
  now, and the node applies only that, sovereign where it pinned.
- **A diagnosis about one entity reads that entity's evidence.** The flap tracker counts per group
  (`flapping_by_group`), the detector loop keeps a per-group map (`TaskCtx::membership_flaps_by_group`, papaya, no
  lock), and `diagnose_fleet` reads `GroupStatus.flaps`. The gauges stay fleet-wide totals, for cardinality.
- **A record any member can write is checked where it is read, not only where it is published.** The two publishers
  refuse an inverted band. All five readers (`fresh_intent_groups`, `converge`, `declared_electorate_min`,
  `detect_governed_group_conflicts`, `governed_group_statuses`) read one as absent through
  `MembershipIntent::band_is_valid`. The governor counts it (`membership_intents_inverted`).

Pages: `docs/wiki/dev/diagnostics.md` is unchanged (P2 is still the fleet gauge). Outside the wiki: `docs/operations/diagnostics.md`,
`docs/operations/tuning.md`, `docs/features/governed-membership.md`, `docs/guide/deprecations.md` §TBD-ER31,
`CHANGELOG.md`.
