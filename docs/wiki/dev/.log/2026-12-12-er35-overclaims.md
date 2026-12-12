## [2026-12-12] ingest | ER35: sentences that over-claim, and `max_age` at every local entry point (R10-04, D12)

Engineering review row ER35. Eight tickets, each a sentence that promised more than the code; one (R10-04) closed by
changing the code to the stated contract, the rest by correcting the sentence against the code.

- **R10-04, behaviour (`deprecations.md` §213).** `CapFilter::max_age` is the caller's bound at every local entry
  point and is never gossiped (decision D12). One rule, `past_max_age` (`src/agent/capability_ops.rs`), now read by
  `resolve`, `resolve_filter_at`, `wiring_snapshot` (so `resolve_wiring`, `watch_wiring`, `signal_wired_via`, their
  locality variants and a group's `requires` evaluation), `demand_snapshot` (providers only) and
  `watch_capabilities`' re-read; the three watches and the group `requires` loop pass the bound to
  `next_freshness_change_ms`, so they wake at it. Enumeration: `grep -rn "wiring_snapshot(\|demand_snapshot(\|
  resolve_filter_at(\|resolve_filter_against_kv(\|scan_prefix_kv_with_ts(.*\"cap/\"\|\"gcap/\")" src` — the
  remaining `cap/` scanners (`scan_fresh_caps`, `detect_role_concentration`, `own_live_caps`) take no filter.
  A group's `requires` arrives from `cap-group/` decoded, so it carries no `max_age`: stated on
  `CapabilityGroupDef::requires`, pinned by `a_groups_requires_carries_no_max_age_to_its_members`.
- **Documentation only:** R7-10 (a condensation can expire before its sources: never fresher, not always as fresh),
  R8-08 (`domain.json`'s `max-age` bounds the cache, not the fields), R9-09 (a correlated record's parent is linked in
  its own trace unchecked), R13-04 (the mesh fetchers answer no `Err`), R13-08 + R19 (a zero-length range is no
  presence check, three fetchers), R18-01 (the unranked-departure counter is per stem and windowed at 20 s), R22 (a
  deleted prompt stays advertised while a serving handle lives). R26's chapter-24 item was already delivered by #898
  (`e3119c1b`, `mycelium-commitment/tests/guide_award.rs`).
- Pages touched: `dev/owner-signed-records.md` (the `prov-shed` row's indirect count is per stem and windowed).
