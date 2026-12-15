## [2026-12-16] ingest | #874 PR 4: phase-2 votes to the proposer by default, electorate routes with them

`GossipConfig::consensus_votes_to_proposer` is `true` by default from 2.44.0 (`deprecations.md` §229, with §197 and
§227 amended to point to it; design note §9). Built on PR 3b (§8.10): routes follow the switch (§8.8, decision 1), so
the flip turns both on and there is no second default. Pages changed: [runtime-invariants](../architecture/runtime-invariants.md)
§ Individual-scope routing.

Durable knowledge:
- **A `GossipConfig` bool that defaults to `true` must not carry a field-level `#[serde(default)]`.** The struct is
  `#[serde(default)]`, which fills a missing key from `GossipConfig::default()`; a field-level `#[serde(default)]`
  overrides that with `bool::default()`, so a configuration file that never names the key reads `false` whatever the
  `Default` impl says. Flipping a default from `false` to `true` therefore means removing the field's attribute too, and
  a test that parses a file without the key (`a_file_without_the_votes_to_proposer_key_keeps_the_default_and_a_file_can_opt_out`).
  `consensus_record_acceptance_group`, the other switch announced as "`true` one MINOR later", carries the same
  attribute.
- **A test written for the old default pins it.** `test_individual_consumers_over_random_partial_meshes` relied on votes
  at the proposal's scope; it now sets the switch `false`, so both vote addresses keep a partial-mesh gate.
- **The default has a stated degraded case.** A proposer its voters cannot dial gets no route, and its votes flood:
  about 1.7× the group scope's sends in §8.10's run of record (about 21 700 against 12 527, unpaired). §229 discloses it
  with the opt-out; §8.10 and `what-is-proven.md` now give each Undialable run's ratio separately (about 1.15× in the
  earlier run with one voter dialable).
