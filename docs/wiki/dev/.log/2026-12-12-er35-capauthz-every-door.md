## [2026-12-12] ingest | ER35 PR B: capability authorization at every resolver door

Round 1 of #969's review (finding 2, pre-existing, the same over-claim shape as R10-04): the `sys/capauthz/` policy
was enforced only in `resolve_for_caller`, while `capauthz.rs`'s module doc, `set_capability_authz`'s doc and the
shared-responsibility matrix promised every resolver. One gate, `capability_ops::capauthz_admits`, now serves every
door; each refusal is counted on `cap_authz_violations` (`deprecations.md` §216).

- Enumeration: `git grep -n "resolve_filter_against_kv(\|resolve_filter_at(\|wiring_snapshot(\|demand_snapshot(\|
  resolve_cap_providers(" -- src`. Gated: `resolve_filter_against_kv` (now takes `&TaskCtx`; the gateway's
  `resolve_cap_providers`, `/a2a`, sharding, `watch_requirement`, requirement opacity, `suggest_leader_with_requirements`,
  the state machine), `wiring_snapshot` (per `cap/` advertiser and per `gcap/` contributor), `demand_snapshot`
  (providers), `capability_watch_view` (extracted from `watch_capabilities`' loop). The membership governor's
  `eligible_set` and `detect_coverage_gaps` read `resolve_filter_admitted_at` (the coordinator's decision, round 2:
  a refused advertiser must not become eligible through the governor, and counting it would hide a real gap); both
  now take `&TaskCtx`. `resolve_filter_at` is the ungated scan every gated reader builds on; no door reads it bare.
- Tests: `src/agent/capauthz_door_tests.rs` (under `compliance`), one per door, each seen failing with the gate
  planted off.
- Pages touched: none in the wiki; `docs/operations/shared-responsibility-matrix.md` and
  `docs/features/capability-discovery.md` state the doors.
- **Round 2 of #971's review (B1–B4):** `sys/capauthz/` is unsigned, so widening its reach would have widened a
  forgery's. `set_capability_authz` (and the consensus path) now signs the record with this node's key, path bound
  (`capauthz::policy_record`); `read_policy` verifies it under `known_verifying_keys` (the role-claim trust root). Only a
  `Verified` policy reaches the widened doors; an `Unverified` one (legacy, forged, wrong key, copied path) applies at
  `resolve` only and is counted on `cap_authz_unsigned_policies` (refusal one MINOR later). The gate is `AuthzRead`
  (one read: policies read once, refusals counted once, at caller-facing `Door::Caller` reads only, warning
  rate-limited); background re-evaluations are silent. Also gated: the governor's own self-eligibility and the A2A
  card. `owner-signed-records.md`'s row now reads **Partly** (a tombstone still opens every door).
- **Round 3 (option B, the coordinator's decision):** verifying under the signer's own keys let any member sign a
  policy that reached every door. A policy now verifies only as one of this node's **configured capauthz authorities**
  (`CapAuthzAuthorities` in `src/capability.rs`, `with_capauthz_authorities`, the shape of `MembershipAuthorities`:
  `verify_signed_by` through configured keys, `Authenticity::Current`). No authorities configured (the default): every
  policy applies at `resolve` only, as before. A policy dated past the drift bound is refused and counted. Replay and
  tombstone-reopening stated *not built* (no regression from main). `watch_capabilities`' re-read keeps `resolve`'s
  reach silently (R2-3); `suggest_leader_with_requirements` and the state machine's Planning gate are caller-facing with
  one read per loop (R2-4). The matrix's "+ Prometheus" claim corrected: only `commit_conflicts` and `schema_mismatch`
  are exported.
