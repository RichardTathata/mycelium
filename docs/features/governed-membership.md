# Groups and governed membership

## What it is

A [group](../guide/00-concepts.md#group) is a named set of nodes that join by a capability filter, declared in code or
as a unit file's `[[group]]`. A group can be governed: an operator publishes an evaporating membership intent — keep
between `min` and `max` members, drain these nodes — and each candidate node runs a membership governor that decides
for itself whether to join or leave, spacing and settling its moves, so the group holds the band without a controller
choosing who. The intent lives in gossip for a window; if the operator goes away the band still holds until it
evaporates. The group's definition is the fleet's too: it stays when the node that declared it stops or dies. Over HTTP, a governed group's membership moves only through `/gateway/govern/group`: the plain
`/gateway/mesh/group` routes refuse it (403 `governed_group`). In code, `mesh().join_group` and `leave_group` do not
check, and the governor never rolls an electorate group.

## When to use it, and when not

- **Use it when** a pool should hold a size — enough workers for a rush, no more — and members may fail, with nobody
  assigning them.
- **Not when** you need membership fixed by identity, as a consensus electorate is: a governed group is elected from
  whoever matches the filter ([consensus and electorates](consensus-electorates.md)).

## Turn it on

This feature is turned on in code. The co-op operator's unit file
[`examples/units/elastic_intent/coop-operator.toml`](../../examples/units/elastic_intent/coop-operator.toml), which
CI's wire-check reads, declares the group.

- `[[group]]` ([unit-file § group](../reference/unit-file.md#group)): `name`, `filter`, and optionally `topology_policy`, `provides` and
  `requires`; in code, [`define_capability_group`](../../src/agent/capability_handle.rs).
- [`publish_membership_intent`](../../src/agent/membership_governor.rs) with a
  [`MembershipIntent`](../../src/agent/membership_governor.rs): the band and the drain list; refresh it within
  `MEMBERSHIP_INTENT_TTL_MS` (five minutes) or it evaporates.
- [`start_membership_governor`](../../src/agent/membership_governor.rs): on every candidate node.
- [`set_control_profile`](../../src/agent/control_profile.rs): under `EnforceLocal` or above, a move waits for a
  confident view (enough peers heard, fresh enough); under `Legacy`, the default, the confidence bound is not
  consulted ([adaptive stability](adaptive-stability.md)).
- `test_membership_governor_converges_to_min`, in [`src/lib_tests.rs`](../../src/lib_tests.rs).

## See it work

The [example index](../../examples/README.md#the-capability-matrix) lists
[`elastic_intent`](../../examples/README.md#the-capability-matrix): an operator keeps `rush-pool` in `[2, 3]` depots,
goes offline, and a member is killed; the governors self-elect and heal the count. CI runs it.

## What it guarantees, and what it does not

- **Rule:** [`membership.governed`](../reference/rule-catalogue.md#membershipgoverned) — `join` or `leave`; deferred as
  `view_not_confident` (under an enforcing control profile), `settling` or `spacing`; otherwise `hold`.
- **Held at the gateway:** a governed group's filter cannot be redefined through `units/declare`, nor its membership
  changed through `/gateway/mesh/group` (both 403 `governed_group`).
- **A governed member projects what the group provides** (ER9): while `grp/{group}/{self}` is live and the node
  matches the definition's filter, it writes `gcap/{group}/…/{self}` for each `provides` and tracks each `requires` as
  opacity, as an emergent member does — whoever wrote the membership (the governor, `/gateway/govern/group`,
  `join_group`, a peer). A drained member stops projecting and clears its opacity; a member that does not match the
  filter does not project. The watcher never writes a governed group's `grp/` entry; when an intent evaporates it
  writes a matching, drained node back into the roster once. An emergent member that leaves (by hand, through the
  route, or by a peer's tombstone) stops projecting too, and is not rejoined until it is a member again, or the node
  restarts (the set is not persisted). A changed definition rebuilds the projection without a gap: its `gcap/` and
  opacity keys are registrations (ER10's `HeldKey`), so the old task's exit writes nothing over the new one's
  (ER9-F2); an own capability that ages out ends the projection when it does. `grp/` membership is the store's LWW
  truth for every reader — an entry with a value, whatever the value. When an emergent member stops matching, the
  watcher leaves only the membership its projection began on: one left, or joined again, by hand since is not
  rewritten (ER9-F3).
- **A governed member's group-requirement opacity reaches consensus only by opt-in:** under the default
  `ConsensusConfig` its votes are unaffected; under `abstain_when_opaque` a member with an unwired `requires` abstains
  on every ballot, an electorate group's included, up to `max_abstain_ballots`, and under `count_opaque_as_absent` it
  is counted out of a non-electorate group's quorum.
- **The definition outlives the node that declared it**, stopped or crashed; only dropping its handle while that node
  runs retracts it, and a stop right after still delivers the retraction. Nothing ages it out. The node's own
  requirements and capabilities go with it: withdrawn at a stop, aged out after a crash. To remove a definition nobody
  declares any more, declare a unit with a `[[group]]` of that name through `POST /gateway/units/declare` and delete the
  `handle_id` it returns (`DELETE /gateway/capability/{handle_id}`); while a band governs the group the first answers
  403 `governed_group`, so let the band evaporate first. In code: define the name and drop the handle.
- **With the band evaporated and the definition still there, the governors do nothing**: the group is emergent again,
  and every node that matches the filter is in it, with no upper bound. Keep the band published to keep the bound.
- **An inverted band governs nothing** (ER31, R9-10): `publish_membership_intent` refuses `min > max` (`false`,
  nothing published) and `POST /gateway/govern/membership` answers 400. Any member can write the key, so every reader
  reads such an intent as absent — the governor (which counts it, `membership_intents_inverted` on `/stats`), the
  governed-group check behind the gateway's refusals, the conflict detector, the fleet snapshot and the electorate
  floor (`an_inverted_membership_band_is_refused_and_read_as_absent`). Absent means not governed: a forged inverted
  intent ungoverns a group as a forged tombstone of the key would, which the soft state already permits.
- **A thrash is diagnosed per group** (ER31, R9-06): `diagnose_fleet` escalates a conflicting group to
  `governed_group_thrash` only on its own flapping pairs (`GroupStatus.flaps`), not on the fleet's
  (`only_the_flapping_group_is_escalated_to_a_thrash`). The `/stats` and Prometheus gauges stay fleet-wide totals, so an
  alert joining the two (`docs/operations/diagnostics.md`) can still pair one group's conflict with another's flaps.
- **Not built:** the band is a target the governors reach, not an invariant at every instant — a count can sit
  outside it while moves settle; a group is self-joined by filter, so a node that matches and misbehaves is not kept
  out; in-process `join_group` and `leave_group`, and in-process or gossiped `grp/` writes (the HTTP KV routes refuse `grp/`, 403 `protected_key`), are not checked against governance. The
  governor's eligibility counts fresh `cap/` advertisements only (rule `membership.governed` revision 3), so a dead
  node stops being eligible three refresh intervals after its last refresh.
- **Not built:** a reader does not check a `gcap/` contributor against `grp/` (ER9's second PR), so in a mixed fleet an
  older drained node that still projects is still routed to; `grp/` is unsigned, so a peer's forged membership write
  makes a matching node project, and a forged tombstone stops it ([owner-signed records](../wiki/dev/owner-signed-records.md)).
- **Evidence:** the [what-is-proven](../operations/what-is-proven.md) ledger's
  [hysteresis row](../operations/what-is-proven.md#hysteresis-control-loops-load-bearing), within scenario C's bounded
  sense.

## Go deeper

- **Guide:** [02, capabilities](../guide/02-capabilities.md) for groups;
  [22, stability and control](../guide/22-stability-and-control.md) for the governor.
- **Runbook:** [control profiles](../operations/control-profiles.md);
  [deployment § Rolling upgrades](../operations/deployment.md#rolling-upgrades) on `/gateway/govern/group`.
- **Design:** [`adaptive-stability.md`](../design/adaptive-stability.md).
- **Code:** [`src/agent/membership_governor.rs`](../../src/agent/membership_governor.rs).
