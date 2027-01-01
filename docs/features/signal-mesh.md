# Signal mesh: admission, forwarding, suppression

## What it is

Layer II: a [signal](../guide/00-concepts.md#signal) is an ephemeral event of a kind, addressed to a scope — the whole
cluster, a group, or one node — that spreads epidemically through the mesh. Forwarding is unconditional: every node
relays a signal with hops left whether or not it acts on it; the two carve-outs are a frame addressed to this node,
which terminates here, and a removed member's frames, dropped at the connection (each counted: `removed_member_frames_refused`
by frame, `mesh_handshakes_refused` and `sessions_closed_by_removal` on TLS — [observability](../operations/observability.md#reading-stats)).
A node of another wire version is no peer at all: its connection is closed at the first frame
([deployment § Rolling upgrades](../operations/deployment.md#rolling-upgrades)).
What a node acts on is decided by its [boundary](../guide/00-concepts.md#boundary), the groups it has joined:
admission is scoped, and under load a node sheds group and cluster signals before they reach its handlers, never an
individual one and never one of the four consensus kinds (below). A node can suppress a kind for a while: until then its signals are dropped at delivery, not held.

## When to use it, and when not

- **Use it when** nodes should react to events — work available, a request for one provider, a state change —
  without a broker, and an event that is missed can be missed.
- **Not when** the event must be delivered once and in order whatever happens: that is the [mailbox](mailbox.md).
  Admission filters action, not dissemination, so a signal reaches nodes outside its scope as a relay.

## Turn it on

This feature is turned on in code: every node has it, from [`mesh`](../../src/agent/mod.rs) on the agent.

- [`emit`](../../mycelium-core/src/mesh_handle.rs): send a signal of a kind to a [`SignalScope`](../../mycelium-core/src/signal.rs)
  — `Cluster`, `Group` or `Individual`.
- [`signal_rx`](../../mycelium-core/src/mesh_handle.rs): receive a kind this node admits.
- [`join_group`](../../mycelium-core/src/mesh_handle.rs) and [`leave_group`](../../mycelium-core/src/mesh_handle.rs):
  change this node's boundary.
- [`suppress`](../../mycelium-core/src/mesh_handle.rs) and [`unsuppress`](../../mycelium-core/src/mesh_handle.rs):
  drop a kind's signals at delivery for a duration — counted, never delivered later — while the sender log and the
  last-signal time still record them, so quorum counting sees them.
- `quorum_persistent` (on the KV handle) and [`last_signal_persistent`](../../mycelium-core/src/mesh_handle.rs): read the
  `sys/quorum/{kind}/{sender}` evidence a node writes when it delivers a signal of a kind it works on or was asked
  about — one it received, or one it emitted and delivered to itself (ER38, R10-10;
  `a_local_delivery_writes_its_quorum_evidence`). A relay writes none.
- [`default_ttl`](../reference/configuration.md#default_ttl): how many hops a signal is forwarded — the hops this node
  gives a signal it emits, and the most it relays a received one: a signal that arrives asking for more is relayed
  with this node's own budget, as a KV write is (#960, [deprecations §212](../guide/deprecations.md)), counted in
  `/stats` `signal_ttl_clamped`. Give every node of a fleet the same value: a sender with a larger one loses reach
  at the first smaller hop, and an `Individual` frame past that horizon with no direct route does not arrive.
- [`control_lane`](../reference/configuration.md#control_lane) (on by default): the [control
  lane](../guide/00-concepts.md#control-lane), a second connection per peer for a closed set of control kinds (below).
- `test_signal_two_node_propagation`, in [`src/lib_tests.rs`](../../src/lib_tests.rs).

## See it work

The [example index](../../examples/README.md#the-capability-matrix) lists
[`mailbox_llm`](../../examples/README.md#the-capability-matrix), guide 3's example: an Individual-scoped request reaches
one provider through the mesh, whose boundary admits it. CI runs it; it relies on the mesh rather than showing scope,
since an Individual request reaches its target whatever the boundaries say. What scope and admission do are tests in
[`src/lib_tests.rs`](../../src/lib_tests.rs): `test_group_signal_only_reaches_members` (a Group signal fires on its
members' handlers and not on a non-member's), and `forwarding_is_unconditional_through_non_member_relay` (forwarding
does not depend on membership).

## What it guarantees, and what it does not

- **Rules:** [`signal.admission`](../reference/rule-catalogue.md#signaladmission) — admitted, `scope_not_admitted`,
  or `shed_under_load` (never Individual, never a boundary transition);
  [`signal.forwarding`](../reference/rule-catalogue.md#signalforwarding) — forwarded, or `ttl_exhausted`,
  `terminates_here`, `seen`; [`signal.suppression`](../reference/rule-catalogue.md#signalsuppression) — `suppressed` (dropped) or
  `delivered`, rev 2 (rev 1 described a hold the code does not have), never changing forwarding.
- **A consensus vote is `Individual` where that is cheaper** ([upgrade
  note](../guide/deprecations.md#262-consensus_votes_to_proposer-is-removed-a-vote-always-goes-where-2440s-default-sent-it-and-there-is-one-vote-form-300-874)): a node addresses its phase-2 votes to the proposer, as its promises and refusals already are, instead of to the
  proposal's scope — for a `Cluster` or `Groups` proposal, and for a `Group` proposal of a verified electorate it holds
  when a route can carry the vote (at most `k` members, or a proposer already a forwarding target or pinned); a plain
  group's votes, and an electorate's larger than `k` without a direct route, stay at the group's scope (`ConsensusEngine::phase2_vote_scope`). Only the address changes: a vote with no direct route to its proposer floods and is relayed without
  being admitted, like every `Individual` frame, and `individual_flood_fallbacks` counts it.
- **A call goes straight to its target, in the forwarding set or not**, with [`group_aware_forwarding`](../reference/configuration.md#group_aware_forwarding)
  on or off. For a request or a reply of its own to a node outside the
  set, a node opens a link, which closes after 2 s without a frame ([`connect_peer`](../operations/tuning.md#rpc-heavy-pairs--the-topology-pressure-warn)
  keeps one open); 64 at most, beside those that are closing, the one idle longest making room and one used within the last second never. When no link may be
  opened, or the peer turns this node's dial away, the call goes by relay (`left_to_relays`); so it does when the dial has had no answer
  for 500 ms, while the dial goes on. For a peer in the set the call waits for the next dial (below),
  unless this process has never connected to it and nothing answers the dial.
- **A link is opened only to a node this one has reason to know**: a member; one that was a member in this process and was not
  removed; and one that is configured (`bootstrap_peers`) or pinned. The target of a call can be named by a client of the gateway, and a
  link to any address would tell the client what listens where this node can reach. A reply also goes straight to whoever has just
  called, if the call came on its own connection: under TLS the connection's certificate names it, in plaintext it came from the
  address it names, which says the host and not the port. A caller behind address translation, in plaintext and not yet a member, has
  its reply by relay. **So in plaintext a caller chooses the port on its own host that the reply goes to.** Behind a proxy, or with several nodes on one
  machine, that host is this node's own: use `[tls]` where callers are not trusted.
- A former member never expires: a call may open a link to it for as long as this process runs. Only the first 4,096 are remembered; a later one is
  called by relay until it is a member again.
- **The first call to a peer outside the set that has just restarted can end as `CalleeRestarted`** though nothing ran it, until the name of its new process has
  spread ([what a caller does then](service-calls.md#a-request-the-node-could-not-send)).
- **An `Individual` frame skips a direct route whose writer is backing off** ([deprecations §226](../guide/deprecations.md)):
  a frame to a forwarding target or a pinned peer (`connect_peer`) goes to that peer's writer alone, as before, while
  the writer is connected or still dialling (a first contact does not flood, unless nothing answers its dial for 500 ms), and also when its last try found the peer's
  process gone: its port refused or reset the dial, it closed the connection, or it cut one TLS handshake off. When the last dial ended any other way — it timed out, or the
  handshake was refused or cut off a second time running, as by a peer at its connection cap — the peer may be alive and reached by others, so the frame floods to every forwarding target and
  `individual_flood_fallbacks` counts it; the peer's writer is given a `Ping` to redial for, or the frame itself when no relay
  took it. A peer passes for gone as long as this node may take to declare it dead (29 s at the defaults, 50 s without SWIM);
  one that is still a member after that refuses only this node, and its frames flood too. **So a peer that turns away this
  node alone** — its port refuses, or it closes each connection, as one at `max_connections` or `max_connections_per_source`
  does — **costs this node's calls to it that time before they go by relay** (#1198; half a minute and more: 29 to 37 s measured with a health tick of 10 s, longer with a longer one), and the time starts again when the
  writer is replaced. Under TLS a peer at its cap cuts the handshake off, and passes for gone for one dial only, two
  to three seconds; one that refuses the port, or closes after the handshake as it refuses this node's certificate, for the whole time.
  A call made just after a handshake was cut off by a node that was stopping waits for the next dial, two to three seconds. A pin is still a route when
  this node has no forwarding targets at all. A
  backing-off writer does not close on idle, so sparse traffic keeps redialling. A dial that is refused loses the
  frames that waited when it began; one that times out or is refused in the handshake loses every frame taken while it dialled
  (up to `handshake_timeout_ms` of them); each is counted; a failed write loses its batch.
- **A frame to a peer that restarted goes to its new process.** A node watches each connection it writes on, sees the peer
  close it, and dials again for the next frame. While the peer is still down, an `Individual` frame (or a `Ping` or
  anti-entropy frame) makes the writer dial again, whatever is left of `reconnect_backoff_secs`: after about 100 ms, then at
  gaps that grow to about a second. A write waits the backoff out and is repaired by anti-entropy. Nothing already written
  is sent again, because the old process may have acted on it. A frame it relays goes on as well: it names the process it is for,
  and another refuses it ([service calls](service-calls.md#a-request-the-node-could-not-send)).
- **A signal to a group or to all can reach a member twice when that member restarts:** its new process has not seen it, and it names no
  process. Whoever acts on one must be able to take it again.
- **An `Individual` frame with no peer to go to is held** by the node that emitted it, and goes out when the node learns of
  one: a reply to a caller the node has not yet heard from, or a first call after a restart. A request is held while its
  caller waits, anything else for up to 10 s; up to 64 frames or 1 MiB per gossip shard.
- **So is one that can go by relays only, while the node does not know which process of the target it is for.** By relays it leaves in several
  copies, and without a name one of them could run in the target's next process as well. The node asks the target as long as it holds
  the signal, after a quarter of a second and then ever later, up to two seconds, and takes the target's record if that comes first; most often it knows the name already, from the record or
  from any signal of the target's. The signals of one kind to one target leave in the order they were sent; by two relays they can arrive in another, as any signal can. One whose target is not heard from in
  ten seconds is lost, and counted `unnamed` in `individual_frames_dropped`. Of the 64 places of a shard
  such signals take 48 at most, and those for one target 16; when the 48 are taken, the oldest gives way to a newcomer. A target with a direct link
  is sent to at once. **So a burst of more than 16 signals to one node not yet heard from can lose the rest**, if the name has not come by then. It takes
  milliseconds in a healthy fleet, where the record is usually there already. Make a call first, or spread the burst, where each signal counts.
- **A copy of a request, reply or vote this node drops is counted by name**: `individual_frames_dropped` on `GET /stats`,
  by door ([observability](../operations/observability.md)). What a peer had not read when it closed a connection is not
  known here, and is not among them.
- **An electorate route is a third kind of direct route** (2.44.0, [deprecations §227](../guide/deprecations.md)):
  a node's consensus listener opens a route to a proposer whose `Group`
  proposal of a verified electorate it admitted, in a group of at most `k` members (its fan-out), and holds at most `k` of them. An `Individual`
  frame to a peer that is only routed goes to that peer's writer alone only while the writer is connected; dialling or
  backing off, it floods (counted in `electorate_route_floods` too) and the writer is made to redial, as a pin's is.
  Forwarding targets and pins keep §226's rule. A
  route is not a forwarding target: it carries only frames addressed to its peer, so relays never fan out to it, and
  forwarding stays unconditional. With `group_aware_forwarding` off routes carry nothing.
- **Consensus messages are never shed** (2.41.0; [deprecations §183](../guide/deprecations.md)):
  [`never_shed`](../../mycelium-core/src/signal.rs) exempts the four `consensus.*` kinds, exactly, from the load-shed at
  the receiver and in an emitter's own delivery, as boundary transitions are exempt from the emitter's. An electorate is
  fixed, so shedding its message moves no work to another node and costs the proposer a ballot. A full channel still
  drops one, counted: on defaults an overloaded acceptor fills its listener queue (512 proposals, 256 commits) and drops
  there (`handler_full`). The opt-in way for an acceptor to step out, `abstain_when_opaque` (off by default), needs
  this node's own `sys/load` opacity marks (an opacity governor or a requirement watcher must be running) and is silent
  to the proposer: only the local `abstained` counter rises. `consensus_signal_drops.*.shed_inbound` and `.shed_local`
  are now structurally 0; the totals `signals_shed_inbound` and `signals_shed_local` still count other kinds.
  Tests: `under_a_forced_shed_a_consensus_proposal_and_vote_are_delivered_and_another_kind_is_shed`,
  `a_consensus_signal_emitted_into_a_full_shard_is_delivered_locally_and_counted_unqueued` (`src/consensus_drop_tests.rs`).
- **Every loss on a node is counted, by door** (2.41.0; the consensus drop counters): shed on receipt
  (`signals_shed_inbound` — the shed comes after the seen-set, so a relayed copy of a shed signal is dropped as a
  duplicate), shed on emit (`signals_shed_local`), a relay refused by a full gossip shard (`signal_forwards_dropped`),
  a full subscriber (`signal_handler_drops`), an emit not queued (`signal_emits_unqueued`) — on `SystemStats` and
  `GET /stats`, with a per-door tally for the kinds an upper layer watches (`watch_drops`; Layer III watches its four,
  `/stats` `consensus_signal_drops`). Counting changes no decision. Tests: `src/consensus_drop_tests.rs`,
  `a_relay_refused_by_a_full_shard_is_counted_by_door_and_kind` (`mycelium-core/src/connection.rs`).
- **A relay lost past the full-shard door is counted too** (2.43.0, #953): a relay refused by a dead gossip
  shard (door `forward_closed`, `/stats` total `signal_forwards_closed`), a write (local or a received one's forward)
  its shard refuses, and a shard's copy no peer writer takes (all `dropped_frames`). A signal that arrives with its hop
  budget spent (TTL ≤ 1) is delivered and relayed to no one — for a Cluster or Group signal not a loss when other routes
  cover the rest, for an Individual frame addressed elsewhere possibly its only copy — and counted apart
  (`SignalHandlers::relays_hops_spent`, `/stats` `signal_relays_hops_spent`) so the member that did not relay is
  named. The two totals are on `/stats` only, not `SystemStats` fields; `forward_closed` per watched kind is also on
  `SystemStats::consensus_signal_drops` (read with `WatchedSignalDrops::at`). A shard closed because the node is
  stopping counts nothing (`deprecations.md` §210). Tests: `a_relay_refused_by_a_stopped_shard_is_counted_by_door_and_kind`,
  `a_kv_forward_refused_by_its_shard_is_counted_in_dropped_frames` (`connection.rs`); the three `door_handler` tests in
  `src/lib_tests.rs`; `a_shard_copy_no_writer_takes_is_counted_in_dropped_frames` (`src/agent/tasks.rs`).
- **A later copy with more hops than the first is counted** (2.44.0, RG5 step 1; detection only — the relay is
  unchanged). Only a signal's first copy decides its relay; every later copy is dropped at the seen-set. A message a
  later copy of which carried more hops left (clamped budgets compared) than the copy this node first passed on is
  counted once, in `/stats` `signal_later_copies_more_hops` (`SignalHandlers::later_copies_more_hops`), and the share
  whose first copy had no hops left — delivered here, relayed to no one, as #1008's full mesh showed — in
  `signal_later_copies_more_hops_spent_first`; metric `gossip_signal_later_copies_more_hops_total{first}`. Distinct from
  `signal_relays_hops_spent`. The budget is kept in the nonce's seen-set entry and evicted with it; a local emit's echo
  and a frame addressed to this node are not counted. Tests: `a_later_copy_with_more_hops_than_the_first_is_counted`,
  `a_later_copy_on_another_connection_is_counted`,
  `a_later_copy_with_hops_left_after_a_spent_first_copy_is_counted_as_spent_first`,
  `a_later_copy_with_no_more_hops_is_not_counted`, `the_origins_own_echo_is_not_counted` (`src/lib_tests.rs`);
  `the_recorded_budget_is_evicted_with_its_nonce` (`mycelium-core/src/seen.rs`).
- **A relay's reach is the relaying node's own** (#960, [deprecations §212](../guide/deprecations.md)): a received
  signal is relayed with its hop budget clamped to this node's `default_ttl`, at every scope alike — the clamp limits
  reach, it filters no scope, so forwarding stays unconditional — and each clamp is counted (`signal_ttl_clamped`,
  `gossip_signal_ttl_clamped_total`). It never binds in a fleet that shares one `default_ttl`. Tests:
  `a_received_signal_is_relayed_with_its_ttl_clamped_to_this_nodes_default_ttl`,
  `a_signal_within_this_nodes_ttl_is_relayed_as_before_and_not_counted` (`src/lib_tests.rs`).
- **A bootstrap peer keeps an inbound route through the de-pin** (2.42.0, #917;
  [deprecations §199](../guide/deprecations.md)). A relay and the Individual flood fallback send only to a node's
  forwarding set, so a node in no one's set receives nothing of any scope. Under SWIM a node that knows more than
  `k + k/3` peers drops its bootstrap peers from that set (the de-pin, which keeps a shared seed from carrying `O(N)`
  connections); before 2026-12-06 every node dropped them, and a seed they all named received no signal and could not
  commit a ballot it proposed. Now three members per bootstrap peer keep it, chosen by a rendezvous rank each node
  computes from its own view: exactly three with agreeing views (fewer when the cap binds (k − 1 < the node's kept bootstrap peers: several shared seeds and a small k, where each node keeps its best positions across all its seeds)), and at least one while one of the three
  nearest-ranked members still holds the seed in its own view. When all three have lost it, the in-degree can be 0
  (about 0.1% when one view in ten has lost the seed, 12.5% when half have). The seed reads that on
  `inbound_signal_silent_rounds` (`SystemStats`, `/stats`): consecutive health ticks with no signal frame from a peer.
  **A node that nobody forwards to asks for a route**: after three health ticks without a forwarded frame, when a state pull
  has brought something written meanwhile, it asks three members, each of which forwards to it for 6 ticks. It asks for 12, 24 and 48
  when it needs the route again soon after, and renews at half time once 48 are not enough. A member keeps three such peers at
  most, and only one that asks for itself, on its own connection; one that never stops asking gives its place up after 48 ticks if another asks. **Without SWIM**
  (`swim_failure_detector = false`) nothing is shuffled, and it is a node that joined when every set was full that stands in none: it asks as soon as it
  knows more peers than a set holds, and later when a whole tick brings no `Ping`, since whoever forwards to it Pings it at every tick. A configured peer is the last to leave a set for it. `inbound_route` on `/stats` says that it asked and whether it helped.
  A node keeps at most `k − 1` bootstrap peers, the ones that asked among them, and none at `k = 1`. Test:
  `a_shared_seed_receives_signals_and_commits_its_ballot_after_the_depin` (`src/seed_inbound_tests.rs`). **Not
  built:** a check of a seed's inbound path in the Docker scale suite; when all three keepers fail at once, the seed
  is unreachable until SWIM declares them dead and the next three take over.
- **Not built:** delivery guarantees — a signal can be shed, dropped by a full receiver or missed by a node that was
  down; a node whose first copy of a Group or Cluster frame arrives with its hop budget spent relays nothing, even if
  a later copy with budget left arrives (the seen-set drops it), and a signal has no anti-entropy, so that miss is final
  — nodes few others forward to are the most exposed, such as a seed with few keepers (#917); a boundary is self-imposed, so it does not stop a node acting on what it relays (a
  [guardrail](guardrails.md)'s Tier A); a signal's `sender` field is not signed, so a handler should not authorise on
  it.
- **At the gateway, a client's kinds are not the substrate's.** The doors that take a kind from an HTTP caller — the
  two signal streams, the serve stream, the mailbox stream and the six raw send routes — refuse the substrate's own
  kinds (`consensus.propose`, `consensus.vote`, `consensus.commit`, `consensus.nack`, `sys.explain`,
  `sys.replica-sync.v1`, `sys.call-cancel.v1`, `sys.process-ask.v1`, `sys.process-is.v1`, `sys.call-busy.v1`, `invoke.bulk`, and any kind starting `consensus.` or `sys.`) `403 protected_kind` for
  `sys.replica-sync.v1`, `sys.call-cancel.v1`, `sys.process-ask.v1`, `sys.process-is.v1`, `sys.route-ask.v1`, `invoke.bulk`, and any kind starting `consensus.` or `sys.`) `403 protected_kind` for
  every token; the send routes refuse the RPC reply kinds, and the streams and the send routes a hosted
  capability's `cap.invoke/…`
  ([deprecations §103](../guide/deprecations.md), `src/agent/http/substrate_kind_tests.rs`). A member in the mesh
  is not held to this: Layer II forwards and delivers every kind. **Not built:** a signature or a scope on the
  supervisor signals — any `mesh:write` holder can emit `agent.veto` (it fails closed); the other kinds the library
  speaks (`boundary.*`, `agent.state`, `artifact.*`, `reason.blob.fetch`) are observable under `mesh:read` and
  sendable under `mesh:write`, each open by a recorded decision, and a kind outside every list is open
  ([rbac.md](../operations/rbac.md)).
- **The control lane** ([concept](../guide/00-concepts.md#control-lane), `docs/design/control-lane.md`, B1). A frame of
  the closed set [`CONTROL_KINDS`](../../mycelium-core/src/control_lane.rs) — `sys.call-cancel.v1` and its reply — is
  sent by [`emit_signal_control`](../../mycelium-core/src/ops.rs): the shared copy takes the path every signal takes,
  and the same encoded frame (the same nonce) is offered to a second connection to its target, with its own writer,
  its own 64-frame channel and, at the receiver, its own reader. The receiver's seen-set drops the copy that arrives
  second. So a control frame does not wait behind gossip in this node's writer or the peer's reader, and a lane that
  is down, full or refused costs only the speed-up — forwarding stays unconditional, and **a relay never puts a frame
  it received on a lane**. A lane opens only while the peer's data writer is connected (or none exists), yields
  within a quarter of the reconnect backoff when the data writer is not connected (so under a per-source cap of 1 it
  can cost each new data writer one refused connect and one reconnect backoff), is never opened to a removed member
  or, for a reply, to a peer this node does not know, and after a refused
  handshake is not tried for 300 s (after a failed TCP connect, only the reconnect backoff); it costs one
  more inbound connection at the peer, so a [`max_connections_per_source`](../reference/configuration.md#max_connections_per_source)
  cap must allow 2 per node behind one address ([deprecations §126](../guide/deprecations.md)). Counted in
  `SystemStats::control_lane_*` and `control_late_duplicates`; never in `cached_connections` or
  `gossip_peers_connected`. Tests: [`src/control_lane_tests.rs`](../../src/control_lane_tests.rs). **What rides it:** the
  cancel-forward and its answer ([mandates](mandates.md), [deprecations §169](../guide/deprecations.md#169-the-cancel-forward-and-its-reply-ride-the-control-lane-a-gateways-cancel-opens-a-second-connection-to-the-provider-2410-b1-pr-2)); the
  answer only for a request that passed the receive boundary signed as its own sender. **A gateway opens the lane when
  it dispatches a cancellable call** ([`ControlLane::warm`](../../mycelium-core/src/control_lane.rs), #952,
  [deprecations §209](../guide/deprecations.md#209-a-gateway-opens-its-control-lane-to-a-provider-when-it-dispatches-a-cancellable-call-not-at-the-calls-cancel-2430-952)):
  only beside a connected data writer to the provider and where no lane writer is live, it spawns the lane writer
  flagged to connect at once — no queued frame, no slot of the 64, nothing counted — and the lane's first frame is an
  empty `StateResponse` (a receiver closes a connection whose first frame has not begun within `handshake_timeout_ms`;
  this frame changes nothing there but its anti-entropy round counter). So the cancel's frame does not wait for the
  lane's TCP and mTLS handshake, which on a runtime saturated by the gateway's own work took seconds inside bound 1.
  Not covered: a lane closed for want of a cancellable dispatch to its provider (warm-ups hold it open while calls keep coming; it closes between 30 and 60 s after the last warm-up), no connected data writer at the dispatch, or a cancel
  asked before the warm-up's connect completes — then the cancel's frame meets the connect, as before.
- **Evidence:** the ledger rows
  [one stalled subscriber does not veto its kind, and the signal log is bounded](../operations/what-is-proven.md#silent-slow-stalled-peers-closed-stalled)
  and the [hot-path costs](../operations/what-is-proven.md#hot-path-cost), which give the signal fan-out.

## Go deeper

- **Guide:** [03, signals and boundaries](../guide/03-signals.md).
- **Runbook:** [admission control](../operations/admission-control.md) and [observability](../operations/observability.md).
- **Design:** the [runtime invariants](../wiki/dev/architecture/runtime-invariants.md): individual-scope forwarding is
  unconditional, and its two carve-outs.
- **Code:** [`mycelium-core/src/signal.rs`](../../mycelium-core/src/signal.rs) (scopes, boundaries, suppression),
  [`mycelium-core/src/ops.rs`](../../mycelium-core/src/ops.rs) (emit, forward, deliver),
  [`mycelium-core/src/mesh_handle.rs`](../../mycelium-core/src/mesh_handle.rs).
