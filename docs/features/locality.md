# Topology locality

## What it is

A node can declare where it sits as a path of opaque segments from coarse to fine — region, zone, rack, host, or
whatever a deployment models ([`LocalityPath`](../../mycelium-core/src/locality.rs)). The node writes that path under
`cap/{self}/locality/self`, every node caches the paths it holds, and three things read them: the
locality-aware resolve and wiring calls, which rank providers by how many leading segments they share with the
caller; the choice of the extra non-member peers a group-scoped frame is forwarded to; and a group's *Hard* topology
gate, which refuses a commit whose voters do not span enough distinct domains at a stated depth. This is not the
data-class [locality](../guide/00-concepts.md#data-class) of inference routing, which is a model provider's
`in_domain` / `external` declaration.

## When to use it, and when not

- **Use it when** callers should prefer a nearby provider, or a group's commits must be voted across failure domains
  (two zones, say) or not made at all.
- **Not when** the path must be trusted: it is each node's own declaration, unsigned in the KV, and nothing checks it
  against where the node runs (*What it guarantees* below).

## Turn it on

A node declares its path in configuration; the ranking and the gate are asked for in code and in configuration.

- [`locality_path`](../reference/configuration.md#locality_path): the segments, coarse to fine; empty (the default)
  declares none. An empty segment is refused at `validate()`. The environment form `GOSSIP_LOCALITY_PATH` separates
  segments with `/`.
- [`topology_policies`](../reference/configuration.md#topology_policies): per group, `spread_depth`,
  `spread_min_distinct` and `enforcement` (`Soft` or `Hard`); `Hard` needs a `spread_depth` and a
  `spread_min_distinct` of at least 2.
- The node writes its path at start in
  [`advertise_locality`](../../src/agent/lifecycle.rs) and, with none configured, withdraws any record
  left under its key through [`withdraw_own_locality`](../../src/agent/lifecycle.rs).
- The calls that rank by it:
  [`CapabilitiesHandle::resolve_with_locality`](../../src/agent/capability_handle.rs),
  [`CapabilitiesHandle::resolve_wiring_with_locality`](../../src/agent/capability_handle.rs) and
  [`CapabilitiesHandle::signal_wired_via_locality`](../../src/agent/capability_handle.rs), each taking a
  [`LocalityPreference`](../../mycelium-core/src/locality.rs).
- `a_restart_without_a_locality_retracts_the_one_it_left_behind`, in [`src/lib_tests.rs`](../../src/lib_tests.rs),
  starts a node with and without a configured path and reads what it wrote.

## See it work

[Ask one library or all of them](../examples/seed-exchange-calls.md) ranks three providers by what their paths share, in
the code of [`seed_exchange_calls`](../../examples/README.md#the-capability-matrix), which CI runs on every change. The tests run each part on its own:
`a_restart_without_a_locality_retracts_the_one_it_left_behind` and
`a_stale_locality_arriving_after_a_restart_without_persistence_is_withdrawn`, in
[`src/lib_tests.rs`](../../src/lib_tests.rs), write and withdraw a node's path at a started node;
`apply_locality_pref_strict_filters_and_sorts`, in [`src/agent/wiring.rs`](../../src/agent/wiring.rs), ranks and
filters providers by shared depth; `evaluate_gate_hard_requires_distinct_domains`, in
[`src/consensus.rs`](../../src/consensus.rs), refuses two voters in one zone and passes once a third votes from
another; `the_gateway_applies_the_nodes_topology_gate_as_the_library_does` and
`the_elect_route_answers_topology_unsatisfied_under_a_hard_policy`, in
[`src/agent/http/http_tests.rs`](../../src/agent/http/http_tests.rs), refuse a one-domain voter set for a Hard group
in process and through the gateway alike, and `the_gateway_self_vote_carries_this_nodes_locality_into_the_gate`
commits a two-node, two-zone vote through the gateway whose proposer runs no listener.

## What it guarantees, and what it does not

- **Ranking.** `PreferShared` sorts providers by shared prefix length, deepest first, and keeps every one; its number is
  not read. `Strict(depth)` keeps only providers sharing at least `depth` segments, so it can return none; `Any` leaves
  the scan order. A provider whose path this node does not hold scores 0, and for a group the deepest contributor
  counts ([`locality_depth`](../../src/agent/wiring.rs), [`apply_locality_pref`](../../src/agent/wiring.rs)). The
  plain `resolve`, `resolve_wiring` and `signal_wired_via` do not rank by locality.
- **Forwarding.** Only with [`group_aware_forwarding`](../reference/configuration.md#group_aware_forwarding) on (the
  default), and only within this node's bounded target set (at most
  [`max_forwarding_peers`](../reference/configuration.md#max_forwarding_peers), the sender excluded): a group-scoped
  frame goes to every member in that set, and to up to `epidemic_extra_peers` non-members from it; with a path
  configured on this node, those non-members are shuffled and then ordered by shared prefix, nearest first
  ([`src/agent/tasks.rs`](../../src/agent/tasks.rs)). Nothing else in forwarding reads locality.
- **The Hard gate.** Under `enforcement = "Hard"`, a `group_propose` whose quorum is met but whose voters
  show fewer than `spread_min_distinct` distinct segments at `spread_depth` is not committed: it ends
  `TopologyUnsatisfied` (`CommitError::TopologyUnsatisfied` from the receipt form;
  [agree where only one answer may stand](../develop/agreeing.md#ask-for-a-spread)). The gateway's group proposals read the same
  `topology_policies[group]` (`overlay_make_engine`, [`src/agent/http/overlay.rs`](../../src/agent/http/overlay.rs)):
  `POST /gateway/overlay/elect`, and the lock and consistent-write routes when they decide in an electorate group
  with a policy, answer **409** `topology_unsatisfied`
  ([§224](../guide/deprecations.md#224-the-gateways-group-consensus-routes-apply-the-nodes-topology-gate-2430)). The gate compares only the one segment at
  `spread_depth`, not the path up to it, so `["eu","az1"]` and `["us","az1"]` count as one domain at depth 1. It counts
  the locality each voter put in its own bound vote (`VoteForValue`, signed with the vote on a TLS node), not the KV
  record; a voter with none, or a path too short, adds no domain. `sys/topology-override/{group}` set to exactly
  `true` lifts the gate for that group, with no lease, and any member can write that key
  ([owner-signed-records](../wiki/dev/owner-signed-records.md)). `cluster_propose` carries no topology policy, nor does
  `cross_group_propose`, in process or over HTTP.
- **The record is soft.** `cap/{node}/locality/self` is not signed and not checked at read: a member that writes
  another node's key changes how every reader ranks that node and whether it picks it as an extra forwarding peer, and nothing detects it while the
  owner has a path configured — *bounded, not detected*
  ([owner-signed-records](../wiki/dev/owner-signed-records.md)). An owner with **no** path withdraws any live record
  under its own key, at start and whenever one lands, with a tombstone stamped after the record; each withdrawal the
  store applies is counted on `/stats` `locality_withdrawals` ([reading /stats](../operations/metrics.md#reading-stats))
  and `mycelium_locality_withdrawals_total`. The start-time withdrawal comes before the metrics recorder is installed,
  so it shows on `/stats` only, and the metric is summed over every node in the process
  ([metrics.md § Node lifecycle](../operations/metrics.md#node-lifecycle);
  [§220](../guide/deprecations.md#220-a-withdrawal-of-this-nodes-own-locality-is-counted-and-its-log-line-rate-limited-2430-housekeeping-after-er38)).
  The path is written once at start and not refreshed; a clean shutdown tombstones it.
- **Not built:** `prefer_shared_depth` in a topology policy is parsed and
  type-checked but read by nothing — it biases neither fan-out
  nor leader selection; a `Soft` policy therefore has no effect. A
  group definition's own `topology_policy` (`[[group]]` in a unit file, [unit-file § group](../reference/unit-file.md#group))
  is gossiped with the definition but never reaches the gate, which reads only the node's `topology_policies`. No
  multi-node test runs locality-aware resolution end to end, and the Hard gate's only multi-node test is the
  two-node commit above (no multi-node refusal).
  Nothing verifies a declared path against where a node runs.

## Go deeper

- The guide: [call a service by what it does](../develop/service-calls.md#prefer-somebody-near) and the Hard
  topology note in [agree where only one answer may stand](../develop/agreeing.md#ask-for-a-spread); the operator's runbook for a refused commit,
  [diagnosing](../operate/diagnosing.md#consensus-refused--topology_unsatisfied).
- The withdrawal's plan row: [external-engineering-review-2026-11-26](../plans/external-engineering-review-2026-11-26.md)
  (ER38, R11-05). No design record; the code is the record.
- Code: [`locality.rs`](../../mycelium-core/src/locality.rs), the cache in
  [`store.rs`](../../mycelium-core/src/store.rs), [`wiring.rs`](../../src/agent/wiring.rs), the gate in
  [`consensus.rs`](../../src/consensus.rs) ([`evaluate_topology_gate`](../../src/consensus.rs)).
