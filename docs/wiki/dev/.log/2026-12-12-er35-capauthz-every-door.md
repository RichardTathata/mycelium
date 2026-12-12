## [2026-12-12] ingest | ER35 PR B: capability authorization at every resolver door

Round 1 of #969's review (finding 2, pre-existing, the same over-claim shape as R10-04): the `sys/capauthz/` policy
was enforced only in `resolve_for_caller`, while `capauthz.rs`'s module doc, `set_capability_authz`'s doc and the
shared-responsibility matrix promised every resolver. One gate, `capability_ops::capauthz_admits`, now serves every
door; each refusal is counted on `cap_authz_violations` (`deprecations.md` §216).

- Enumeration: `git grep -n "resolve_filter_against_kv(\|resolve_filter_at(\|wiring_snapshot(\|demand_snapshot(\|
  resolve_cap_providers(" -- src`. Gated: `resolve_filter_against_kv` (now takes `&TaskCtx`; the gateway's
  `resolve_cap_providers`, `/a2a`, sharding, `watch_requirement`, requirement opacity, `suggest_leader_with_requirements`,
  the state machine), `wiring_snapshot` (per `cap/` advertiser and per `gcap/` contributor), `demand_snapshot`
  (providers), `capability_watch_view` (extracted from `watch_capabilities`' loop). Not gated, stated:
  `resolve_filter_at` as read by the membership governor's `eligible_set` and `detect_coverage_gaps`.
- Tests: `src/agent/capauthz_door_tests.rs` (under `compliance`), one per door, each seen failing with the gate
  planted off.
- Pages touched: none in the wiki; `docs/operations/shared-responsibility-matrix.md` and
  `docs/features/capability-discovery.md` state the doors.
