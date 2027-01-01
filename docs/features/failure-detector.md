# Failure detection (SWIM, local-health aware)

## What it is

Each node finds out which members are up by probing one of them every protocol period over UDP: a direct probe, then
an indirect one through other members, then a suspicion that gossips out and becomes `Dead` if the suspect does not
refute it in time. A member declared `Dead` is removed from the node's peers and loses its data connection and its
control lane together. The detector is Lifeguard-style: a node that measures its own timers running late stretches
its probe and suspicion timeouts, up to 4×, and a suspect whose frames this node still accepts is not declared `Dead`.
"X is dead" is the observer's assessment, so an observer discounts evidence its own starved scheduler gathered rather
than closing the links that carry its own promises — and it does not act on another member's assessment either while
it holds first-hand evidence the member is alive: a gossiped `Dead` for a member it heard within its own window becomes
its own suspicion, decided on its own evidence.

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
- [`swim_gossip_updates`](../reference/configuration.md#swim_gossip_updates): membership updates carried per probe, 12;
  below 2 is refused while the detector is on — half the slots are the most recent changes and half random members,
  and one slot leaves no random half (ER37, [§218](../guide/deprecations.md)).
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
  on time detects as SWIM always did (about 5 s). A frame's stamp is rewritten at most once a millisecond, so the
  declaration can come up to 1 ms early, never late.
- **Eviction is whole.** A member declared `Dead` loses its data writer and its control lane together (the control
  lane's rule, [design](../design/control-lane.md)); a removed member is refused at the connection and by SWIM. Traffic
  holds a suspicion back from `Dead`; only the suspect clears it, by refuting it at a higher incarnation, which wins on
  every node.
- **Only accepted frames count.** A frame the node refuses (a bad signer or signature, a removed member's), a
  duplicate, and an anti-entropy reply are no evidence of life. Nor, under `[tls]`, is an unsigned certificate or identity
  record that proves itself: anybody who holds it can send it.
- **Another member's `Dead`** about a member this node accepted a frame from within its own stretched suspicion
  timeout is held as this node's own suspicion — its links kept, no `Dead` re-gossiped on its account — and decided
  under the same bound; without such a frame it is applied, and a removed member's is never held.
- **A datagram of another version is dropped undecoded** and counted (`/stats` `wire_version_refused_by_door`, `datagram`), so
  a node of another wire version is never a member here, nor made one elsewhere by this node's gossip. One of this version
  that cannot be read is dropped and counted too (`wire_unreadable_by_door`).
- **Under `[tls]` a node that SWIM hears is a candidate until it is known to be of the fleet**: it is probed, and it is listed among
  the peers, counted for a quorum and sent work only when this node holds its certificate by the fleet's CA.
  A joiner's certificate comes to the others by gossip, so each lists it a little after it first hears it, at most a probe period
  after the certificate arrives (`a_joiner_that_names_the_seed_alone_becomes_a_peer_of_all`,
  `a_node_of_another_fleet_is_no_peer_though_swim_hears_it`, in [`src/lib_tests.rs`](../../src/lib_tests.rs)).
- **Until the record of a certificate has come, the connection serves**: a node lists one that it has dialled itself and that shows there a certificate of the fleet's CA for its own name, which is neither
  ended nor revoked nor a removed member's. So a joiner lists its bootstrap peer within a probe period, and what it writes goes out. That ends ten seconds after the connection does, and at once when the certificate is no longer
  good (`a_peer_listed_for_its_connection_goes_with_it_and_not_at_once`, `what_a_connection_shows_has_to_name_the_peer_and_to_hold`). The other members it lists once their records have come, by its bootstrap peer's answer at a tick.
- **A SWIM datagram does not prove who sent it**, under `[tls]` too. So with SWIM on, whoever can send to the port can
  - report a member dead. A node holds that back only if it accepted a frame of that member within `swim_suspicion_timeout_ms`, 4 s by default, so in a quiet fleet little is held back;
  - bring a member that is gone back among the peers, while its certificate is still held, and again each time it is declared dead;
  - have a node send UDP to addresses that the sender chooses. Nodes that nobody vouches for are bounded, 1 000 beyond the peers, but they are probed like members, so a member that died is found later;
  - push a member to the highest number there is, past which it can refute no report of its death.

  The first makes the count of peers too low and the second too high: a majority counted from that list is then a majority of too few, or cannot be reached. Where a lock or an election must be safe with SWIM on, give it
  an electorate with fixed members ([electorates](consensus-electorates.md)), which is not counted from the list, and let only the fleet's machines reach the port.
- **Views can disagree while frames flow.** A member that answers no probe but keeps sending accepted frames — its
  UDP blocked one way, its TCP up — stays `Suspect` at a node that hears it, while members that do not hear it hold it
  `Dead`. That lasts as long as its frames reach the node; the node declares it `Dead` one window after they stop.
- **A forged origin can hold off a `Dead` at this node.** Without TLS any frame can name any origin; on TLS an admitted
  member can still name another member as the sender of an unsigned `Signal` (signals are not signed), keeping that
  member `Suspect` here against another member's `Dead`. That is no more than forging `Alive` at a higher incarnation
  over the unauthenticated SWIM datagrams already allows (crash-fault model).
- **Counted:** `swim_local_health_multiplier`, `swim_suspicions_held_by_traffic` and `swim_gossiped_dead_held` on
  [`/stats`](../operations/observability.md#reading-stats), and their metrics in
  [metrics.md](../operations/metrics.md).
- **Not built:** Lifeguard's local health aware suspicion (a timeout that shrinks as other members confirm the
  suspicion), which needs the suspector's identity on the wire; a detector on its own runtime; authenticated SWIM
  datagrams. All three are stated in the plan row,
  [identity-and-lifecycle §9 O15](../plans/identity-and-lifecycle.md#9--open-items-tracked).

## Go deeper

- The plan row and its reasoning: [identity-and-lifecycle §9 O15](../plans/identity-and-lifecycle.md#9--open-items-tracked);
  the upgrade note, [`deprecations.md` §203](../guide/deprecations.md#203-a-swim-observer-that-measures-itself-late-stretches-its-timeouts-and-a-suspect-whose-frames-still-arrive-is-not-declared-dead-2420-868).
- The original staging: [`v2-wsb-scale-transport.md`](../plans/v2-wsb-scale-transport.md) (M4/M5).
- The invariants it keeps: the wiki's [runtime-invariants](../wiki/dev/architecture/runtime-invariants.md) page.
- Code: [`swim.rs`](../../mycelium-core/src/swim.rs), [`swim_health.rs`](../../mycelium-core/src/swim_health.rs),
  [`swim_membership.rs`](../../mycelium-core/src/swim_membership.rs).
