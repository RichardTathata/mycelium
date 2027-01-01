# Opacity and stigmergic routing

## What it is

[Opacity](../guide/00-concepts.md#opacity) is a node reporting its own saturation and nothing else. An opacity governor
watches how full the node's inbound channel for a kind is; past a threshold it writes a pheromone under
`sys/load/{node}/{kind}` and emits a boundary-opaque signal, and once the fill falls a full hysteresis below the
threshold it clears both. Other nodes read the trail and route around a busy node on their own — no coordinator, no
message to the dispatcher, no failure detector. A reader passes the age past which a peer's mark no longer counts
(`is_node_opaque`'s `max_age`); this node's own `is_opaque` reads its mark unaged. An Individual-scoped signal is
delivered to an opaque node regardless.

## When to use it, and when not

- **Use it when** several providers of one kind share load and callers should choose among them by how busy each is,
  without a load balancer.
- **Not when** you need a hard admission limit at the provider: opacity informs choices, and a caller that ignores the
  trail still reaches the node ([admission control](../operations/admission-control.md) bounds the companions' queues).

## Turn it on

This feature is turned on in code.

- [`manage_opacity`](../../src/agent/opacity.rs) with an [`OpacityHint`](../../mycelium-core/src/signal.rs): start the
  governor for a kind — `threshold` (clamped to `[0.4, 0.95]`), `hysteresis`, and `release_spacing_ms`; dropping the
  handle stops it and lowers its mark, also while the node is full. Of two governors of one kind the newest holds the mark.
- [`is_node_opaque`](../../src/agent/capability_handle.rs), [`peer_load`](../../src/agent/opacity.rs) and
  [`suggest_leader`](../../src/agent/capability_handle.rs): read the trail when choosing a provider.
- [`set_control_profile`](../../src/agent/control_profile.rs): a release inside its spacing is held only under
  `EnforceLocal` or above, counted under `Observe`, and not consulted under `Legacy`, the default; a shed is never
  held ([adaptive stability](adaptive-stability.md)).
- `opacity_clears_only_after_fill_falls_a_full_hysteresis_below_threshold`, in
  [`src/agent/opacity.rs`](../../src/agent/opacity.rs).

## See it work

The [example index](../../examples/README.md#the-capability-matrix) lists
[`stigmergy`](../../examples/README.md#the-capability-matrix): three depots run opacity governors over their intake, a
dispatcher reads the trail and routes around the busy one, and the depot rejoins when its queue drains. CI runs it;
[`stigmergy_viz`](../../examples/README.md#the-capability-matrix) is the browser view.

## What it guarantees, and what it does not

- No guarantee or rule id of its own: the governor's spacing is the control contract's
  ([adaptive stability](adaptive-stability.md)). Resolution does not skip an opaque provider —
  [`cap.match`](../reference/rule-catalogue.md#capmatch) does not consult opacity — so routing around one is the
  reader's own choice, made with `is_node_opaque` or `peer_load`.
- **A node that stays full reads as full for as long as it is** (the governor's mark, a requirement's and a group
  requirement's): whoever holds the mark stamps it again every third of the shortest bound the library's own readers use
  — ten seconds, two `health_check_interval_secs`, `signal_window_secs` — so about every 3.3 s at the defaults, with no
  second boundary-opaque signal. That is one gossiped KV write per held mark each time: a hundred nodes full for one kind
  write thirty a second across the fleet. A node that died full is not renewed and ages out. **Give `max_age` no less
  than that bound** (ten seconds at the defaults), and allow for the skew between the two nodes' clocks: below it a full
  node can read as free between two renewals. A snapshot's own mark is stamped once; a snapshot longer than the bound
  reads as over at the peers.
- **A restarted node does not replay its own marks from its own disk**: at start, once persistence has replayed, it
  clears its own `sys/load/{self}/…` marks and its watchers and governor derive them again; another node's marks are
  left alone (the ER11 enumeration's F1, the maintainer's decision of 2026-11-28). The requirement watcher reconciles
  on every pass — writes a mark it wants that is absent, clears one it does not want that is present — so a
  requirement declared before `start()` keeps its mark.
- **Not built:** a mark no watcher on this node holds can still come back from a peer — anti-entropy repairing an old
  `sys/load/{self}/…` onto a node that did not raise it in this process (with or without persistence) — and the node
  then reads itself opaque until something lowers it. Closing it needs every own-mark writer registered with one
  reconciler that clears unheld marks (F1's review, finding b).
- **Not built:** the pheromone is self-reported, so a node can under- or over-report; the trail is as fresh as gossip;
  a reader's routing is a hint it may ignore. Opacity is not inhibition: forwarding never stops
  ([signal mesh](signal-mesh.md)).
- **Evidence:** the [what-is-proven](../operations/what-is-proven.md) ledger has no row for opacity on its own; the
  [hysteresis row](../operations/what-is-proven.md#hysteresis-control-loops-load-bearing) is about the control loops
  together, in scenario C's bounded sense.

## Go deeper

- **Guide:** [03 § Reference — the signal mesh in depth](../guide/03-signals.md#reference--the-signal-mesh-in-depth)
  (opacity versus inhibition, signals versus pheromone trails); [11, semantic coordination](../guide/11-semantic-coordination.md).
- **Runbook:** [admission control](../operations/admission-control.md).
- **Design:** [`adaptive-stability.md`](../design/adaptive-stability.md) for the release spacing.
- **Code:** [`src/agent/opacity.rs`](../../src/agent/opacity.rs) and `OpacityHint` in
  [`mycelium-core/src/signal.rs`](../../mycelium-core/src/signal.rs).
