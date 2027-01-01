# Capability discovery

## What it is

A [capability](../guide/00-concepts.md#capability) is a node saying "I provide `ns/name`", with a schema id and typed
attributes, written under `cap/` and refreshed on an interval. Any node resolves a filter against what it has seen,
by one matching rule shared with the offline check: namespace, name, schema id and attribute constraints. There is no
registry to ask: an advertisement its writer stops refreshing is discarded by every reader — `resolve`, the watch,
the A2A card, the gateway's lookups — once it is older than three refresh intervals, so a crashed provider evaporates
from resolution on its own. Resolution does not consult opacity: a caller that wants to route around a busy provider
reads its trail ([opacity](opacity.md)).

## When to use it, and when not

- **Use it when** callers should find a provider by what it does rather than where it is, and providers come and go.
- **Not when** you need to know a provider is up right now: resolution is as fresh as the gossip and the evaporation
  window allow, and a provider can be gone for up to three intervals before readers drop it.

## Turn it on

This feature is turned on in code, on the agent's [`capabilities`](../../src/agent/mod.rs) handle.

- [`advertise_capability`](../../src/agent/capability_handle.rs): advertise a [`Capability`](../../src/capability.rs)
  on an interval; dropping the returned handle retracts it with a tombstone — unless another handle on this node
  advertises the same name: the key carries the newest live registration's value, and only the last handle's drop
  tombstones it ([§137](../guide/deprecations.md)).
- [`resolve`](../../src/agent/capability_handle.rs) with a [`CapFilter`](../../src/capability.rs): the providers this
  node sees; [`watch_capabilities`](../../src/agent/capability_handle.rs) streams changes. A `CapFilter` prints as
  every constraint it matches on — `llm/chat where "context" >= 8000, schema_id = "chat/v2"`, names and text quoted,
  the ranking left out — which is how `RequiredCapabilityMissing`, the guardrail report and `wire-check` name a
  requirement (ER36, [§217](../guide/deprecations.md)).
- [`declare_requirement`](../../src/agent/capability_handle.rs): publish an unmet need, which a stem's
  demand-driven provisioning can answer. Two requirements of one name on a node publish one record: it stays, with its
  opacity, until the last of them drops; with different filters it carries the newest one's, and a unit that gives
  one name two different filters is refused by a stem and by `units/declare` ([§137](../guide/deprecations.md)).
- `authorized_callers` on an advertisement, in code or in `POST /gateway/capability/advertise`, decides who finds the capability and not who may call it: whoever knows the
  provider can call it. The application that serves it checks its callers itself, as [`request_authorized`](../../src/agent/gateway_caller.rs) does for a provider in Rust.
- A unit file's `[[capability]]` declares the same advertisement for `wire-check` and a stem.
- `test_wsd_capability_authz_routes_around_unauthorized_advertiser`, in [`src/lib_tests.rs`](../../src/lib_tests.rs):
  a second node resolves both providers' advertisements across the mesh before a policy narrows them.

## See it work

The [example index](../../examples/README.md#the-capability-matrix) lists
[`hello_capability`](../../examples/README.md#the-capability-matrix): one node advertises, another resolves it by filter;
CI compiles it and checks its declaration, and does not run it. That a retired advertisement leaves the view is
`test_capability_reg_drop_tombstones_advertisement`, in [`src/lib_tests.rs`](../../src/lib_tests.rs).

## What it guarantees, and what it does not

- **Rule:** [`cap.match`](../reference/rule-catalogue.md#capmatch) — matched, or `ns_or_name_differs`,
  `schema_id_differs`, `constraint_unmet` (revision 2 removed `opaque_skipped`, which no matcher does); every reader
  skips an advertisement older than three refresh intervals (revision 3, rule
  [`kv.expiry`](../reference/rule-catalogue.md#kvexpiry)), so a crashed provider is not resolved, routed to, listed
  on the A2A card or counted eligible.
- **Held:** a capability name is one key segment at every door. **One name, several handles on one node** (ER10): a
  handle withdraws only its own registration — nothing while a newer one is live, the older one's value at once when
  it held the key, a tombstone only as the last (`registration_tests`, in
  [`src/agent/registration_tests.rs`](../../src/agent/registration_tests.rs)). Node-local; another member's write to
  the key is not refused (detection, not prevention). Two advertisements of one name with different values are not
  refused either: the key carries the newest. So a gateway client with `cap:write` that advertises a name this node
  already advertises in process — or a librarian and a stem's cache on one node — replaces the node's own value until
  its handle drops, and the node's value returns at once. Each is the newer promise of the same node; what a caller
  may run is still decided where the work runs ([provider enforcement](provider-enforcement.md)). Across nodes
  nothing changes: `cap-group/{group}` is not node-scoped, so two nodes defining one group still withdraw each other.
- **A policy over who may provide a capability is read at every resolver door**:
  `resolve`, the gateway's lookups, `/a2a`, sharding, the requirement paths, wiring and wired dispatch (a group's
  contributors too), demand and the capability watch's re-reads go through one gate
  ([`AuthzRead`](../../src/agent/capability_ops.rs)); so do the A2A card, the membership governor's eligibility (this
  node's own included) and the coverage-gap detector. **Only a policy that a listed authority signed**
  (`capability_authorities`; `mycelium authority capability-policy`) is applied, at all of them alike. Where one stands that none did and
  no verified one is known, nobody qualifies; a node that lists no authority ignores every policy. Both are counted on
  `cap_authz_unsigned_policies` ([who may provide a capability](../operations/rbac.md#who-may-provide-a-capability); guarantee [`cap.provider_policy`](../reference/guarantee-catalogue.md#cap.provider_policy)). A caller-facing read counts each refused
  advertiser once on `cap_authz_violations`; background re-evaluations count nothing. `/mcp` tools are outside
  capauthz: an MCP tool is not a `cap/` advertisement. Tests:
  `the_shared_resolver_routes_around_an_unauthorised_advertiser`, `wiring_routes_around_an_unauthorised_advertiser_and_contributor`,
  `demand_counts_no_unauthorised_provider`, `a_capability_watch_reread_routes_around_an_unauthorised_advertiser`,
  `a_refused_advertiser_is_not_eligible_for_a_governed_group`, `a_requirement_served_only_by_a_refused_advertiser_is_a_coverage_gap`,
  `a_policy_signed_by_a_configured_authority_is_applied_at_every_door`, `a_policy_that_no_listed_authority_signed_closes_the_capability`,
  `a_node_that_lists_no_authority_ignores_every_policy`,
  `the_last_verified_policy_stands_whatever_is_written_over_it`,
  `a_leader_suggestion_counts_a_refused_advertiser_once`,
  `a_background_read_counts_nothing_and_a_caller_read_counts_each_refusal_once`,
  `this_node_without_the_role_is_not_eligible_for_a_governed_group`, `the_a2a_card_leaves_out_a_skill_only_a_refused_provider_serves`.
- **A standing watch hears of an expiry** (ER15): `watch_capabilities`, `watch_requirement`, `watch_wiring` and
  `watch_demand` re-read on a key change and when the next entry they read changes freshness, so a provider that goes
  quiet is reported gone once its window passes, with nothing written; a refresh moves the boundary. The filter's
  `max_age` boundary wakes every one of them too, and a requirement's opacity
  (`a_requirement_watch_follows_its_filters_max_age`, `every_standing_watch_follows_its_filters_max_age`). One timer per
  watch, through the sim seam, at least 10 ms apart (`watch_expiry_tests`, in
  [`src/agent/watch_expiry_tests.rs`](../../src/agent/watch_expiry_tests.rs)). A requirement's opacity
  (`declare_requirement`'s watcher) and an emergent group's `requires` opacity wake the same way, so a need whose last
  provider goes quiet turns opaque once its window passes
  (`a_requirements_opacity_follows_its_last_providers_expiry`, `a_groups_requirement_opacity_follows_its_providers_expiry`).
  Each of these six loops computes its next wake from the clock read before it judged its view, never from a later
  read, so an entry it judged fresh in the last millisecond of its window still wakes it at that window's end, however
  late the loop computes the wake, the first wake included (2026-12-15; `…however_late_it_computes_the_wake`,
  `the_first_wake_comes_from_the_initial_judgement_however_late_it_computes_it`, in the same file). Each subscribes to
  its keys before taking its initial snapshot, so a provider advertised in between is never missed
  (`a_watch_hears_a_provider_advertised_just_after_its_initial_snapshot`).
- **A filter's `max_age` is the caller's bound at every local entry point** (decision D12; ER35, R10-04,
  [§215](../guide/deprecations.md)): `resolve`, `resolve_wiring` and `signal_wired_via` (with or without locality),
  `demand` (its providers — a demanding node keeps its requirement's own freshness), the requirement paths and the four
  watches all skip a `cap/` advertisement older than it, by one rule (`past_max_age`,
  `src/agent/capability_ops.rs`); `every_snapshot_entry_point_honours_the_filters_max_age`. A group projection (`gcap/`)
  is judged against `max(max_age, 2 × its refresh interval)` (`past_group_max_age`): the library rewrites it every
  60 s, so its age inside that cycle is not a judgement on the member
  (`a_group_projection_is_judged_against_twice_its_own_cadence`). It is **not gossiped**: a
  stored requirement, a group's `requires` and a filter from a gateway request carry none, so a group member judges
  its `requires` by the three-interval window alone (`a_groups_requires_carries_no_max_age_to_its_members`).
- **Ranking** (ER14): a filter's ranking orders the matches totally — numbers by value, an `Integer` beside a
  `Float` included, in the requested direction; values of other types after them in a fixed order (versions, text,
  booleans); a `NaN` after every comparable value; a missing attribute last; ties in scan order. A constraint never
  matches across types, `ne` included (`cap.match` revision 4); `Integer` and `Float` are different types to a
  constraint, though not to a ranking ([§146](../guide/deprecations.md)). Tests: `src/agent/wiring.rs`
  (`the_ranking_comparator_is_a_total_order_on_a_wide_mix`, `an_integer_and_a_float_rank_by_value`).
- **Not built:** an advertisement is a claim, not proof the provider serves it or is authorised to — authority is
  checked where the work runs ([provider enforcement](provider-enforcement.md)); resolution is per node and can
  differ between nodes while gossip settles, and a crashed provider stays resolvable for up to three refresh
  intervals; an advertisement with a refresh interval of 0 (possible through the Rust API) reads as stale at once.
- **Evidence:** the ledger rows
  [a capability name is one key segment at every door](../operations/what-is-proven.md#capability-name-key-segment-door)
  and [a node that shuts down withdraws its soft state at its peers](../operations/what-is-proven.md#node-shuts-down-withdraws-soft-state).

## Go deeper

- **Guide:** [02, capabilities](../guide/02-capabilities.md).
- **Runbook:** [capability lifecycle](../operations/capability-lifecycle.md).
- **Design:** no design record; the capability model is the module doc of [`src/capability.rs`](../../src/capability.rs).
- **Code:** [`src/capability.rs`](../../src/capability.rs) (the capability, the filter, freshness) and
  [`src/agent/capability_handle.rs`](../../src/agent/capability_handle.rs).
