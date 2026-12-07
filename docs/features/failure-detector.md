# Failure detection (SWIM, local-health aware)

## What it is

Each node finds out which members are up by probing one of them every protocol period over UDP: a direct probe, then
an indirect one through other members, then a suspicion that gossips out and becomes `Dead` if the suspect does not
refute it in time. A member declared `Dead` is removed from the node's peers and loses its data connection and its
control lane together. The detector is Lifeguard-style: a node that measures its own timers running late stretches
its probe and suspicion timeouts, up to 4×, and a suspect whose frames are still being read is not declared `Dead`.
"X is dead" is the observer's assessment, so an observer discounts evidence its own starved scheduler gathered rather
than closing the links that carry its own promises.

## When to use it, and when not

- **Use it when** a fleet should notice a member that has gone and stop sending to it, without a coordinator and
  without a TCP connection to every member: it is on by default.
- **Not when** members are federated domains or a profile forbids unauthenticated UDP: SWIM's datagrams are not
  signed, and `domain_profile = Enforced` refuses it ([`swim_failure_detector`](../reference/configuration.md#swim_failure_detector)).

## Turn it on

It is on by default; every node of one cluster must agree on it.

- [`swim_failure_detector`](../reference/configuration.md#swim_failure_detector): on (`true`) by default.
- [`swim_probe_interval_ms`](../reference/configuration.md#swim_probe_interval_ms): the protocol period, 500 ms.
- [`swim_probe_timeout_ms`](../reference/configuration.md#swim_probe_timeout_ms): 300 ms, stretched by local health.
- [`swim_suspicion_timeout_ms`](../reference/configuration.md#swim_suspicion_timeout_ms): 4 000 ms, stretched by local
  health and held while the suspect's frames arrive.
- [`swim_indirect_probes`](../reference/configuration.md#swim_indirect_probes) and
  [`swim_udp_port`](../reference/configuration.md#swim_udp_port): the relays asked, and the UDP port.
- The detector's state is [`SwimState`](../../mycelium-core/src/swim.rs), its loop
  [`run_swim_prober`](../../mycelium-core/src/swim.rs), its local health
  [`SwimHealth`](../../mycelium-core/src/swim_health.rs); `a_restarted_seed_that_is_suspected_is_probed_and_refutes`, in
  [`mycelium-core/src/swim.rs`](../../mycelium-core/src/swim.rs), runs the listener and the prober between live nodes.

## See it work

No runnable example exists. The tests run the detector's decisions as timelines, with no sleep: a starved observer
keeps a live peer (`a_starved_observer_does_not_declare_a_live_peer_dead_on_its_own_late_evidence`), a peer really
gone is declared `Dead` within the bound (`a_peer_that_is_gone_is_declared_dead_within_the_stated_bound`), and a peer
whose acks are lost but whose frames arrive is held (`traffic_from_a_peer_whose_acks_are_lost_keeps_it_from_dead`), all
in [`mycelium-core/src/swim.rs`](../../mycelium-core/src/swim.rs).

## What it guarantees, and what it does not

- **The bound.** A peer that is really gone is declared `Dead` within `4 × swim_suspicion_timeout_ms +
  swim_probe_interval_ms + 8 × swim_probe_timeout_ms` of the later of its suspicion and the last frame read from it —
  18.9 s at the defaults — however late this node's own timers run, provided they run at all. A node whose periods run
  on time detects as SWIM always did (about 5 s).
- **Eviction is whole.** A member declared `Dead` loses its data writer and its control lane together (the control
  lane's rule, [design](../design/control-lane.md)); a removed member is refused at the connection and by SWIM; a `Dead`
  gossiped by another member is applied whatever this node has read. Traffic holds a suspicion back from `Dead`; only
  the suspect clears it, by refuting it.
- **Counted:** `swim_local_health_multiplier` and `swim_suspicions_held_by_traffic` on
  [`/stats`](../operations/observability.md#reading-stats), and their metrics in
  [metrics.md](../operations/metrics.md).
- **Not built:** Lifeguard's local health aware suspicion (a timeout that shrinks as other members confirm the
  suspicion), which needs the suspector's identity on the wire; a detector on its own runtime; authenticated SWIM
  datagrams. All three are stated in the plan row,
  [identity-and-lifecycle §9 O15](../plans/identity-and-lifecycle.md#9--open-items-tracked).

## Go deeper

- The plan row and its reasoning: [identity-and-lifecycle §9 O15](../plans/identity-and-lifecycle.md#9--open-items-tracked);
  the upgrade note, [`deprecations.md` §202](../guide/deprecations.md#202-a-swim-observer-that-measures-itself-late-stretches-its-timeouts-and-a-suspect-whose-frames-still-arrive-is-not-declared-dead-unreleased-868).
- The original staging: [`v2-wsb-scale-transport.md`](../plans/v2-wsb-scale-transport.md) (M4/M5).
- The invariants it keeps: the wiki's [runtime-invariants](../wiki/dev/architecture/runtime-invariants.md) page.
- Code: [`swim.rs`](../../mycelium-core/src/swim.rs), [`swim_health.rs`](../../mycelium-core/src/swim_health.rs),
  [`swim_membership.rs`](../../mycelium-core/src/swim_membership.rs).
