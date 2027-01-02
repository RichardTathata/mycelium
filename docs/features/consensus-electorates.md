# Consensus, electorates, locks and leadership

## What it is

Layer III: [consensus](../guide/00-concepts.md#consensus) proposes a value for a slot to the whole cluster, or to a
group, and commits it once a quorum accepts, with a prepare phase so two concurrent proposers cannot commit different
values. A lock, a lease and a leadership are one decision record over it, leadership leased by default. For an
exclusive outcome — a lock, a leader, a consistent write, an award — an electorate makes it safe against a roster a
node cannot see: a group pinned by member identity at genesis, decided only by the members it names, changed only by
a migration that terminates. An electorate member must have `[persistence]` for its acceptor memory: without it the
member's adoption, declaration, proposal and genesis answer are refused by name (`409 persistence_required`).

## When to use it, and when not

- **Use it when** a fleet must agree on one value — who holds a lock, who leads, which bid won — and a stale answer
  must be detectable by its fencing token.
- **Not when** last-writer-wins is enough: gossip KV is cheaper; and not when the group may lose its majority for
  good, because a minority cannot authorise its own repair
  ([what-is-proven § disaster recovery](../operations/what-is-proven.md#disaster-recovery-electorate-lost-majority)).

## Turn it on

This feature is turned on in code: `consensus` is a default feature of `mycelium`. Every voting node runs a listener.

- [`start_consensus_listener`](../../src/agent/consensus_handle.rs): registers synchronously; a node with none does
  not vote.
- [`cluster_propose`](../../src/agent/consensus_handle.rs), [`group_propose`](../../src/agent/consensus_handle.rs) and
  [`elect_leader`](../../src/agent/consensus_handle.rs); [`LockService`](../../src/agent/lock_service.rs) for locks.
- Form the group first — every member joins it ([`join_group`](../../mycelium-core/src/mesh_handle.rs), or a
  [membership intent](governed-membership.md)) — then [`declare_electorate`](../../src/agent/electorate.rs) from a
  member: it reads the roster as that node sees it and proposes a genesis every named member must decide. Mark one
  `exclusive_default` for the cluster-scoped exclusive verbs.
- [`consensus_require_electorate`](../reference/configuration.md#consensus_require_electorate): refuse a
  safety-sensitive proposal outside an electorate.
- [`persistence`](../reference/configuration.md#persistence): required on an electorate member.
- **Where a vote goes** needs no setting (upgrading from a release that had one:
  [upgrade note](../guide/deprecations.md#262-consensus_votes_to_proposer-is-removed-a-vote-always-goes-where-2440s-default-sent-it-and-there-is-one-vote-form-300-874)): this node sends its phase-2 vote `Individual` to the proposer,
  as its promises and refusals already go, **only for a `Cluster` or `Groups` proposal, or a `Group` proposal of a
  verified electorate it holds whose vote a route can carry** (at most `k` members, or a proposer already a forwarding
  target or pinned); a plain group's votes, and those of an electorate larger than `k` with no direct route, stay at the
  group's scope, where an unrouted vote measured dearer or not shown cheaper
  ([design note §9](../design/consensus-votes-individual.md)). Where a vote goes `Individual` it saves admissions and
  signature checks at every other member, and in a full mesh most of a vote's sends. In a partial mesh, a vote with no
  direct route floods, and an electorate few nodes forward to paid more sends than at the group's scope
  ([design note § Measured](../design/consensus-votes-individual.md#810-measured-pr-3b-2026-12-16)). So a voter opens an
  **electorate route** to a proposer it heard: when it admits a
  `Group` proposal of a **verified electorate** (a plain group opens none: its scope is not signed and a proposal
  carries no freshness), whose group is no larger than its fan-out `k`, from a member in its `peers` that is not already
  one of its forwarding targets or pinned. The route
  carries every `Individual` frame to that proposer by the
  [`signal.forwarding`](../reference/rule-catalogue.md#signalforwarding) rule's direct path: one send per vote while
  its writer is connected. A node holds at most `k` routes. While the route's writer is dialling or backing off (the
  proposer down, restarting, or refusing this node), its frames flood through relays, as they did before routes, and
  the writer is handed a copy, so it connects or redials once its backoff ends and is direct again when the proposer
  answers
  ([deprecations §226](../guide/deprecations.md)). `Cluster` and `Groups` proposals get no route: their votes
  flood, except to a proposer already a forwarding target or pinned, which carries them direct. A verified electorate larger than `k`, the fleet-wide `consensus_electorate` included, gets no route either,
  but its votes do not flood: they go at the group's scope, except where the proposer is already a forwarding target or
  pinned, which carries them `Individual` (`ConsensusEngine::phase2_vote_scope`). Pinning (`connect_peer`) is no
  longer needed for this; a pin still works, and a pinned proposer needs no route. `/stats` shows `electorate_routes`
  and `electorate_route_floods`. A failed dial still loses the votes it took while dialling: up to
  `handshake_timeout_ms` of them, unless the vote is to a proposer that is only routed: those flood until the writer
  is connected. **The degraded cases:** a proposer its voters cannot dial pays the flood for every vote, which cost
  about 1.7× the group's scope in the design note's §8.10 (about 21 700 sends against 12 527; the scope arm on a mesh
  of its own, unpaired), and a full route set cost 1 646 sends a ballot against 1 585 (the Cap cell). There is
  no opt-out: make the proposer reachable from its voters
  ([tuning § electorate routes](../operations/tuning.md#electorate-routes)). To give a plain group one-send
  votes, declare it an electorate.
- `a_safety_sensitive_proposal_is_decided_only_by_an_electorate_group`, in [`src/lib_tests.rs`](../../src/lib_tests.rs):
  a leadership outside an electorate is refused, then the group is joined, declared and decides.

## See it work

The [example index](../../examples/README.md#the-capability-matrix) lists
[`coordination_integrity`](../../examples/README.md#the-capability-matrix): what a successful election means, and what
it does not, run in CI. [`consensus`](../../examples/README.md#the-capability-matrix) (co-op) and
[`distributed_lock`](../../examples/README.md#the-capability-matrix) are the other two. None of the three declares an
electorate; the electorate's run is the test named above, `a_safety_sensitive_proposal_is_decided_only_by_an_electorate_group`,
in [`src/lib_tests.rs`](../../src/lib_tests.rs).

## What it guarantees, and what it does not

- **A vote of the whole cluster counts every peer, also those that do not vote.** A node whose build has no `consensus` feature, as a stem, passes the messages on and never votes, and its peers count it
  for the majority all the same. In a fleet with many stems such a vote may not be reachable: let an electorate decide, with members that vote.
- **A re-proposal of the decided value is `AlreadyDecided`**, not `Superseded` (which means another value won) and
  not `Committed` (no ballot ran); the locks, `consistent_set` and the receipt path read it as they read
  `Superseded` (engineering review ER29).
- **A proposer that loses a ballot stands back for the one it lost to**, before it draws its next: while that rival
  is ahead and no decision is seen, for at most 500 ms. Its own acceptor's promise says who is ahead, and between proposers
  of the same ballot their node ids do. It changes only when a ballot is drawn, never what
  an acceptor answers. A rival that died costs those 500 ms for each ballot but the last.
- **A proposal that runs out of ballots reads the slot before it answers `Timeout`.** A live decision of its own
  proposal, which another proposer adopted and committed, is `Committed`; one of the same value from another proposal
  is `AlreadyDecided`; one of another value is `Superseded`. If its last ballot was refused, it waits for that decision up
  to `phase1_timeout`. `ConsensusConfig::rival_wait` bounds both waits together. The single tries of a lock
  (`distributed_lock`, `try_lock`, the gateway's lock route) wait for others at most 1 s in all, 1.5 s with the pauses between their ballots; a free lock nobody else wants, and one
  that is held, cost no wait. `LockService::lock` waits, and tries again after a contended `Timeout`, within its own
  `wait`. An own decision that is over, or that a later one replaced, is never reported as committed. **A lease renewal that
  was not decided is `Timeout`**, although the earlier term still stands: a leader that is told so keeps its lease's end.
- **`Committed` rests on one of two things**: this node counted the votes, or its own acceptor accepted the proposal and a
  gossiped record says that another proposer carried it through. A record carries no votes and is not signed, so a member
  that heard the proposal could have written it. `elect_leader_receipt` answers `Decided` for counted votes only
  (`Observed` otherwise), and a fleet-history seat takes effect for counted votes only. The locks grant for either; the fencing token at the resource is what makes a lock exclusive.
- **A leadership says when it ends.** `Leadership::deadline`, and `lease_ends_in_ms` in the elect route's answer, are not
  past the end of the lease that was decided, by the answering node's clock, unless that clock was set back during the call; for a
  client, unless its machine slept since. That lease can be an earlier call's. An election that
  another member's acceptor ended names the winner by that acceptor's word, not an earlier leader whose record came first. One
  that this node's own reading ended names whom this node reads. The
  gateway's log-group consumer stops at the end of its own: it ends the stream, though a renewal is still running.
- **A lock's guard ends with the lease that was decided.** `LockService::lock` may win by an earlier try's envelope, whose
  lease began earlier; it renews it when under half is left. An acquire that gives up, or whose future is dropped, releases
  a lock it sees decided for itself. One that another node carries through later is held by nobody until its lease ends.
- **A lock acquire that did not commit is read against the slot** (#1116): on `Timeout`, `Superseded` or
  `AlreadyDecided`, `distributed_lock` (so `try_lock` and `LockService::lock`) and `POST /gateway/overlay/lock/acquire`
  grant the lock when this node's own acceptor accepted this acquire's envelope and the slot's live decision is that
  envelope — its proposer this node, its value this acquire's nonce, its token the one accepted locally — which a
  rival's phase 1 adopted and committed after this node's ballots were spent. An earlier acquire's lease from the same
  node is not this acquire's. Decision records are unsigned and the value is broadcast, so a member can still forge a
  matching record for an acquire that accepted its envelope
  ([upgrade note](../guide/deprecations.md#256-a-lock-acquire-whose-own-envelope-a-rival-committed-is-granted-not-reported-failed-2450-1116)).
- **Two live decisions for one slot are detected, not prevented** (#1133 step 1). A node counts it
  (`consensus_split_decisions`, by kind) and keeps both records with the door each arrived by when it holds:
  - a decision record of another value above a live one;
  - two decisions at one ballot;
  - a record at a ballot its own acceptor accepted another envelope at.

  It looks where a record arrives (its own commit, a verified COMMIT, a gossip frame, an anti-entropy entry) and in the
  collector before it tombstones anything. Nothing is refused, and the evidence names doors, not authors. Same-ballot
  splits count as their own kind only on an electorate's slot; elsewhere they are `outside_safety_profile`, which a
  healed partition produces honestly.

  **The limit, the lease rule** (with `t` this node's arrival time of the higher record and `d` its
  `max_clock_drift_ms`): a lower lease is **live** when `t + d < expiry`, which may confirm; **lapsed** when
  `t − d > expiry`, which is no split; and **otherwise undeterminable**, counted once, evidence kept, never confirmed.
  With the default 300 s bound, a plant over a 30 s leadership lease or a short lock is undeterminable. A carry conflict whose other value was only accepted, never
  recorded, is on `commit_conflicts` alone ([diagnostics](../operations/diagnostics.md#consensus-split-decision);
  [upgrade note](../guide/deprecations.md#257-a-split-decision-under-consensuslife-is-detected-counted-and-kept-2450-1133)).

- **Guarantee:** [`cons.safety_profile`](../reference/guarantee-catalogue.md#cons.safety_profile) — an exclusive
  outcome is decided only by an electorate group.
- **Rule:** [`cons.acceptor_memory`](../reference/rule-catalogue.md#consacceptor_memory) — detection, not
  prevention: an electorate member without `[persistence]` is refused, one restarted over an empty store is warned
  once its genesis is known, and a forgotten promise withholds the slot only when a peer's copy of this node's record
  arrives before the next higher ballot. A member restarted over an empty or older store is otherwise not detected
  ([what-is-proven § disaster recovery](../operations/what-is-proven.md#disaster-recovery-electorate-lost-majority)).
- <a id="what-a-migration-does-not-cover"></a>**What a migration does not cover.** A member of both groups may still hold a value
  that the old group outvoted. Every node writes down the group each of its acceptances was made in, and the node that completes a
  migration asks for it, so such a value is set aside. Three cases are left:
  - **Something was accepted for the slot outside both groups.** One acceptance was made outside every electorate, as before
    the fleet declared its first, or in a group the new one does not descend from. The completing node then cannot tell which
    values count, listens to all of them, and can carry one that was outvoted.
  - **Somebody rewrote the record.** A node's own record of what it accepted is not signed, so a member of the fleet can change the
    group it names. A node that is running notices, counts it and writes the record back; one that is down believes it
    at its next start.
  - **Two migrations followed each other closely.** A node that has not heard yet what the group before the last one came from, or that it
    retired, can listen to too much, or let a value of that group replace one the new group had accepted. After two migrations in a
    row, wait until the first has reached every node.

  A migration that carried another value than the old group's is counted, and the completion names the slot under `conflicts`: it is
  detected, not prevented ([ledger](../operations/what-is-proven.md#carry-across-overlapping-electorates-keeps-value)). Where the
  completing node holds the decision's record, nothing new is decided, but most of the new group can be left holding the
  outvoted value. The run then returns *not decided*, or completes with the slot counted as a conflict.
- **Consensus messages are never shed under load; a full queue can still drop one, counted** (2.41.0;
  [deprecations §183](../guide/deprecations.md), provisional). The signal mesh's load-shed exempts the four
  `consensus.*` kinds: an electorate is fixed, so shedding a prepare, proposal or vote moves no work to another node
  — it costs the proposer the ballot. On defaults an overloaded acceptor fills its listener queue (512 proposals, 256
  commits) and drops there, counted `handler_full`. Its opt-in way to step out, `abstain_when_opaque` (off by default),
  needs this node's own `sys/load` opacity marks — written only while an opacity governor or a requirement watcher
  runs — and is silent to the proposer: only the local `abstained` counter rises. A full listener or proposer channel,
  a full gossip shard, or a writer in backoff still drops a message; nothing re-sends it inside its ballot, the proposer's next ballot after its phase timeout is the recovery, so
  `max_ballots = 1` turns such a loss into a `Timeout`. Counted on `/stats`: `consensus_signal_drops` by kind and door,
  and `consensus_messages_refused` (`unverified`, `abstained`) ([signal mesh](signal-mesh.md),
  [metrics](../operations/metrics.md)).
- **Who receives a vote.** Only the proposer counts a phase-2 vote, and nothing else reads one: a learner learns
  from the commit and the decision record. A vote on a
  `Cluster` or `Groups` proposal, or on a verified electorate's that a route can carry, goes to the proposer alone; a
  plain group's vote goes at the proposal's scope, so every member admits it. A voter sends one vote, bound to its
  value's digest, so a vote that reaches another proposer is never counted for a different value
  (`src/consensus_votes_to_proposer_tests.rs`; [design note](../design/consensus-votes-individual.md)).
- **With `[tls]`, a message counts in its own fleet only.** Each is signed in the
  [signing envelope](../reference/signatures.md) as `consensus/message`, and a vote or a proposal by the node it names. A vote
  made in another fleet is refused, even by a node with the same key and address, and counted in
  `consensus_messages_refused` (`unverified`). **A replay within the fleet is not stopped:** the signed bytes hold no scope
  and no time ([ledger](../operations/what-is-proven.md#signed-consensus-frame-replay)).
- **Not built:** leadership is not an exclusive grant that stays true — exclusivity is enforced at the resource, by
  refusing a stale fencing token; single-decree safety is not a proof of the whole protocol; an electorate's
  members cannot change except by migration, and a group that lost its majority stays stopped.
- **Evidence:** the ledger rows
  [an exclusive outcome is decided only by an electorate group](../operations/what-is-proven.md#exclusive-outcome-decided-only-electorate-group),
  [an electorate's members change by a migration that terminates](../operations/what-is-proven.md#electorate-s-members-change-migration-terminates)
  and [a lock, a lease and a leadership end where every node can see it](../operations/what-is-proven.md#lock-lease-leadership-end-where-node).

## Go deeper

- **Guide:** [04, consensus](../guide/04-consensus.md), including
  [§ What a successful election means](../guide/04-consensus.md#what-a-successful-election-means) and
  [§ The distributed lock service](../guide/04-consensus.md#the-distributed-lock-service).
- **Runbook:** [cert rotation § A member that goes down](../operations/cert-rotation.md#a-member-that-goes-down-restore-it-with-its-state-or-retire-it--never-reissue-it-empty).
- **Design:** [`consensus-electorate.md`](../design/consensus-electorate.md).
- **Code:** [`src/consensus.rs`](../../src/consensus.rs), [`src/agent/consensus_handle.rs`](../../src/agent/consensus_handle.rs),
  [`src/agent/electorate.rs`](../../src/agent/electorate.rs), [`src/agent/acceptor_guard.rs`](../../src/agent/acceptor_guard.rs).
