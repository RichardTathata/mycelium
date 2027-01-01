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
- [`consensus_record_acceptance_group`](../reference/configuration.md#consensus_record_acceptance_group): write the
  group each acceptance is made in, and have this node's own carry ask for it, so a migration between electorates
  that share a member carries only what the predecessor decided. Off by default in 2.41.0; turn it on once every
  node runs 2.41.0 or later — on the node that completes the migration and on every member of both electorates —
  before migrating.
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
  ([tuning § electorate routes](#electorate-routes)). To give a plain group one-send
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
  (`distributed_lock`, `try_lock`, the gateway's lock route) wait at most 1 s in all; a free lock nobody else wants, and one
  that is held, cost no wait. `LockService::lock` waits, and tries again after a contended `Timeout`, within its own
  `wait`. An own decision that is over, or that a later one replaced, is never reported as committed. **A lease renewal that
  was not decided is `Timeout`**, although the earlier term still stands: a leader that is told so keeps its lease's end.
- **`Committed` rests on one of two things**: this node counted the votes, or its own acceptor accepted the proposal and a
  gossiped record says that another proposer carried it through. A record carries no votes and is not signed, so a member
  that heard the proposal could have written it. `elect_leader_receipt` answers `Decided` for counted votes only
  (`Observed` otherwise), and a fleet-history seat and `set_capability_authz_via_consensus` take effect for counted votes
  only. The locks grant for either; the fencing token at the resource is what makes a lock exclusive.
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
  recorded, is on `commit_conflicts` alone ([diagnostics](#two-live-decisions-for-one-slot);
  [upgrade note](../guide/deprecations.md#257-a-split-decision-under-consensuslife-is-detected-counted-and-kept-2450-1133)).

- **Guarantee:** [`cons.safety_profile`](../reference/guarantee-catalogue.md#cons.safety_profile) — an exclusive
  outcome is decided only by an electorate group.
- **Rule:** [`cons.acceptor_memory`](../reference/rule-catalogue.md#consacceptor_memory) — detection, not
  prevention: an electorate member without `[persistence]` is refused, one restarted over an empty store is warned
  once its genesis is known, and a forgotten promise withholds the slot only when a peer's copy of this node's record
  arrives before the next higher ballot. A member restarted over an empty or older store is otherwise not detected
  ([what-is-proven § disaster recovery](../operations/what-is-proven.md#disaster-recovery-electorate-lost-majority)).
- **Does not hold by default:** a successor electorate that shares a member with its predecessor can decide a
  value the predecessor outvoted, unless the node completing the migration has
  `consensus_record_acceptance_group` on and every acceptance its carry hears of names its group — detected (the
  completion reports the conflict), not prevented
  ([ledger](../operations/what-is-proven.md#carry-across-overlapping-electorates-keeps-value)). Where the carrier
  holds the decision's record, the carry decides nothing new but can leave the outvoted value accepted by a majority
  of the successor. The run then returns *not decided*, or completes with the slot counted as a conflict, including
  when the record is the value it set out to carry ([deprecations §228](../guide/deprecations.md)).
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

### When it does not decide

- **Means:** proposals are timing out without committing — fewer than `⌊n/2⌋+1` voters of the
  consensus group are contributing. Consensus is **CP**: the overlay *blocks* rather than lie — a
  `propose` returns `ConsensusResult::Timeout` and a `consistent_get` serves the last committed
  value; neither fabricates a commit. This is the common production failure (distinct from a
  *commit conflict*, which is the opposite — two commits, not zero).
- **Read:** counter `mycelium_consensus_timeouts_total` by `reason`, which counts what **other**
  acceptors answered on the last attempt — `no_voters` ⇒ **none did**: a **partition**; `promise_short` ⇒ some promised,
  too few (a partial partition); `contended` ⇒ another proposer holds
  a higher ballot — contention, not failure; `blocked` ⇒ the slot's top acceptance is known only by digest; `quorum_short` ⇒ members heard but **quorum not met**
  (overloaded members, or the quorum set is larger than live membership); `all_opaque` ⇒ every
  member is shedding load (cross-check [fleet-opacity storm](../operate/diagnosing.md#many-nodes-are-too-busy));
  `unrecorded` ⇒ this node could not make its own promise or vote durable before sending it (a persistence fault —
  read `/health`'s `persistence` block), `ballot_exhausted` ⇒ the slot's decided floor sits at the ballot ceiling,
  which no history reaches — a forged floor (`/stats` `consensus_decided_floor_anomalies`). Dev-side, the
  returned `ConsensusResult::Timeout { ballots_tried, votes_last_ballot, quorum_required }` does **not**
  carry the label: in a single-group proposal `votes_last_ballot` counts the votes of the latest attempt whose vote
  phase ran out, the proposer's own included (`0` if none did), so a timeout whose last attempt ended earlier —
  in the prepare phase (a partition, a promise shortfall) or refused — reads `0` or an earlier attempt's count. In a
  cross-group proposal both are totals: `votes_last_ballot` sums each group's accepts and `quorum_required` each group's
  quorum, so neither names the group that fell short. The
  metric's `reason` is the per-cause signal.
- **Do:** for `contended`, nothing is broken — other proposers kept taking the
  higher ballot and none of them had a decision by the time this one stopped waiting for it: try again, or have fewer
  concurrent proposers for the slot; for
  `no_voters`, restore member reachability / heal the partition (membership is
  peer-exchange + CA admission — check both); for `quorum_short`, add capacity or confirm the
  quorum is `⌊n/2⌋+1` of the **consensus group**, not the whole cluster; for `all_opaque`, relieve
  load. A **leased** commit self-heals on the next round once quorum returns — no manual repair.

### Refused: `topology_unsatisfied`

- **Means:** a Hard-topology group (`topology_policies`) had quorum by headcount, but its voters did not
  span `spread_min_distinct` domains at `spread_depth`; nothing was committed. Seen as `ConsensusResult::TopologyUnsatisfied` from `group_propose`, `CommitError::TopologyUnsatisfied` from `group_propose_receipt`, `ConsistencyError::TopologyUnsatisfied` from `elect_leader` / `elect_leader_with`, and from `consistent_set` and `distributed_lock` when their `exclusive_propose` goes to an exclusive electorate group (`group_propose`) whose name has a policy; over HTTP, **409** `topology_unsatisfied` from `POST /gateway/overlay/elect`, and from `/overlay/lock/acquire` and `/overlay/consistent/set` in the same electorate case — the gateway reads the same `topology_policies[group]` (`overlay_make_engine`, `src/agent/http/overlay.rs`; [locality](../features/locality.md)).
- **Read:** `GET /gateway/mesh/group?group=G` for the roster this node sees; `GET /gateway/govern`
  (`govern:read`) for whether an override is in force — `topology_overrides` lists the groups whose override is
  engaged on this node's view (the raw KV routes refuse `sys/`).
  The override is an unsigned record any admitted member can write or tombstone, reported as the gate reads it: a
  group listed here that no operator engaged (the audit trail has no `sys/topology-override/G` record) was
  written by a member, not through the route.
- **A log-group subscription that delivers nothing** (`GET /gateway/overlay/log/group/subscribe`) can be this
  refusal with no error to show for it, when the fleet's exclusive electorate group has a `Hard` policy whose
  domains are missing: the single-consumer claim is refused, each attempt taking `max_ballots × phase1_timeout`
  (about 15 s), and the subscriber retries without end while its stream stays open and empty. A holder whose
  renewals start being refused keeps delivering until its 30 s lease lapses (about 35 s in), then its stream ends.
- **Do:** restore nodes in the missing domains. If the group must commit meanwhile, `POST
  /gateway/govern/topology-override` with `{"group":"G","override":true}` (`govern:write`, `Content-Type:
  application/json`). It does **not** lapse — unlike a governance intent it has no lease — so release it with
  `"override": false` once the domains are back ([tuning and scaling](../operate/tuning-and-scaling.md) § Operator surface).

### Refused: `electorate_unavailable`

`POST /gateway/overlay/elect` answering **409 `electorate_unavailable`** means the node **did not
decide**, deliberately. Two shapes, and the body tells you which:

```json
{"ok": false, "error": "electorate_unavailable", "observed_members": 0, "declared_min": 0}
```

- **`observed_members: 0`** — this node sees **no members** in the group. Either nobody has joined
  it, or the group name is wrong. Join it and retry:

  ```bash
  curl -s -X POST -H 'content-type: application/json' \
       -d '{"group":"G"}' localhost:PORT/gateway/mesh/group
  curl -s 'localhost:PORT/gateway/mesh/group?group=G'   # roster + declared_min
  ```

- **`observed_members` below `declared_min`** — the group is governed (under a membership intent), so a node joins it
  through `POST /gateway/govern/group` (`govern:write`) — `/gateway/mesh/group` refuses a governed group 403
  `governed_group`. A fresh `MembershipIntent` (fresh = written within
  the last **30 s**, `ELECTORATE_INTENT_TTL_MS`; the governor's own TTL on the same key is 5 min)
  says the group should hold at least `declared_min` and this node sees fewer, so its **view is
  partial**. Wait for the
  roster to converge (check `GET /gateway/mesh/group` on each node), or investigate why members are
  missing — a partition, or nodes that have not joined yet.

**This is not a fault to route around.** If an empty roster counted as one member, every node would elect itself. A refusal
is the honest answer to a question that has no answer yet.

**An explicit one-member group elects normally** — what is refused is inferring authority from
absence, never solo authority somebody actually established.

### Refused: `not_a_member`

`POST /gateway/overlay/elect` answering **403 `not_a_member`** means this node is **not in the group's roster**,
so it did not propose: a proposer counts its own vote toward a quorum drawn from the roster, and from outside it
that vote is one the electorate does not contain. The body names the group; join it and retry — `POST /gateway/mesh/group`, or
`POST /gateway/govern/group` (`govern:write`) for a governed group.

```json
{"ok": false, "error": "not_a_member", "group": "G", "detail": "…"}
```

### Refused: `electorate_not_governed`, `electorate_mismatch` and the rest

`POST /gateway/overlay/elect`, `/overlay/lock/acquire` or `/overlay/consistent/set` answering **403
`electorate_not_governed`** means this node requires an **electorate group** for an exclusive outcome
(`consensus_require_electorate`, required by `secure-single-domain` rev 4) and the scope was not one — `"group"` names
an undeclared group, or is `null` for the whole cluster. Nothing was proposed. Declare the group
(`POST /gateway/govern/electorate {"group":"G"}`, `govern:write`, from a member, every member running the consensus
listener), and for the lock and consistent-write routes mark one group `"exclusive_default": true`; this node must be
a member of it ([agree where only one answer may stand](../develop/agreeing.md#fix-who-may-vote)).

```json
{"ok": false, "error": "electorate_not_governed", "group": null, "detail": "…"}
```

**409 `electorate_mismatch`** — the electorate and this node's view disagree; `detail` says how. Most often the group
roster differs from the members (`GET /gateway/govern` lists each electorate's `members`;
`GET /gateway/mesh/group?group=G` the roster): a node joined or left an electorate, whose membership is fixed at
genesis — undo the move, or migrate the group (declare a successor naming it, `retire_to`, `complete`:
[agree where only one answer may stand](../develop/agreeing.md#fix-who-may-vote)). `mycelium::electorate_roster_mismatches` counts
these. During a migration `detail` names the step: *waiting for its predecessor …'s retirement* (the successor's
members have not seen it — gossip, retry), *the carry is not complete here — complete the migration* (run
`{"group": "G2", "complete": true}` on a member of the successor), *cannot retire: its predecessor …'s retirement to
it is not visible / retired to …* (complete the carry, or `{"group": "G2", "drop_predecessor": "P"}` for one that
will never retire), *is retired; its successor is …* (propose there),
*is closing: this node promised its retirement* (a retirement attempt in flight or abandoned — `retire_to` again from
any member completes it; `mycelium::electorate_retirements_undecided` counts the abandoned ones). An acceptor that
refuses for the same reasons counts `mycelium::electorate_waiting_refusals`; `GET /gateway/govern` shows each
electorate's `predecessors`, `retired_to` and `migration` (`waiting` · `closed` · `carrying` with `carried`/`total` ·
`complete`); `mycelium::migration_slots_carried`, `migration_completions` and `migration_manifest_pages` count the
carry. A completion whose `conflicts` is not zero names slots the carry found already decided to another value in the
successor — two values chosen for one slot (a forced drop that raced a retirement, two merged
defaults); each is counted on `commit_conflicts` (`SystemStats`) and `mycelium_electorate_carry_conflicts_total` and logged;
the successor's value stands. The counter is a tripwire, the completion record the count: a completion run that is
retried re-carries the slot and counts the conflict again, while the completion's `conflicts` stays exact. **409 `electorate_stale`** — a member holds a later electorate than this proposer (a superseded genesis);
retry. **409 `membership_frozen`** from `/gateway/govern/electorate` — the roster differs from an adopted electorate.
**409 `refused`** — a second default while one is held, or a door refusal. **409 `persistence_required`** — this
node would be a member and has no `[persistence]`: configure it (an electorate member's promises must survive a
restart; `mycelium::electorate_persistence_refused` counts every door's refusal). **409 `not_decided` on a genesis
whose members all look live** — one of them may lack `[persistence]`: such a member answers nothing to a genesis and
the declarer only times out; the refusal is on *that* member's log and its `electorate_persistence_refused` counter.
A rising
`mycelium_electorate_records_refused_total` means an electorate record arrived that did not come through consensus —
a forgery, or a write by hand.

**The acceptor's memory guard** (`GET /stats` → `electorate_persistence_refused`,
`acceptor_memory_empty_for_electorate`, `acceptor_promises_forgotten`; `mycelium_acceptor_guard_total{event}`). The
event `group_rewritten` (the metric only) counts a copy of this node's own acceptor record that named another
electorate group for an acceptance the node holds — a record it did not write, since an acceptor record is unsigned
and any member can overwrite it; the node writes its record back from memory and withholds nothing (on a slot already withheld it writes nothing:
the record there is the repaired one). That write is last-writer-wins like any other, so a copy stamped ahead of this
node's clock, within the drift bound, outlasts it until the clock catches up — watch
`mycelium_kv_future_stamps_total` beside it. A
non-zero `acceptor_memory_empty_for_electorate` means this node is a member of a decided electorate and holds no
acceptor record for its genesis — it is running over an **empty or older** store than the fleet's record of it: stop
it, restore `{persistence.base_path}/{node_id}/kv/` at its latest state, or retire it onto the removal ledger
([agree where only one answer may stand](../develop/agreeing.md)). A non-zero `acceptor_promises_forgotten`
means a peer's copy of this node's own acceptor record carried a promise or acceptance the node had forgotten; the
named slot is **withheld** — no answer, no vote, no proposal from this node — until the next start, which reads the
repaired record (the merged record is written to the node's own key at detection, so that start holds it). A peer
writing a forged copy with a higher ballot trips the same wire (one slot, liveness; counted as a `sys/` namespace
violation). A proposal on a withheld slot ends `Timeout` (`mycelium_consensus_timeouts_total{reason="acceptor_withheld"}`).

### Two live decisions for one slot

- **Means:** this node holds two live decided values for one `consensus/life/` slot. The node does not
  say who lied. Read the kind and the cause hint first:
  - `above_live`: a record of another value above a lower record that no release marker ends and that was live when
    the higher one arrived here. Live means permanent, or a lease with more than `max_clock_drift_ms` left by this
    node's clock. It is confirmed only after a grace, the anti-entropy resync window plus the drift bound and at least
    60 s, so a marker in flight resolves it.
  - `same_ballot` and `against_own_acceptance`: one ballot, two decisions, on an electorate's slot. No marker makes
    these honest, so they confirm at once.
  - `outside_safety_profile`: the same on a slot that is not an electorate's. A healed partition or two views of a
    changing roster produce it with no member lying.
- **The lease rule, stated plainly**, with `t` this node's arrival time of the higher record and `d` its
  `max_clock_drift_ms`. A lower lease is:
  - **live** when `t + d < expiry`, which may confirm;
  - **lapsed** when `t − d > expiry`, which is no split;
  - **otherwise undeterminable**, counted once, evidence kept, never confirmed.

  In the undeterminable window an honest handoff and a plant look alike. With the default 300 s bound, that is every
  plant over a 30 s leadership lease or a lock with under five minutes left. It is reported on
  `consensus_split_undeterminable`, and is **not** on the split gauge or its alert. Honest failovers after a holder died without releasing land there too, so read that counter as a report.
  A smaller `max_clock_drift_ms` narrows the window.
- **Expected trips that are not lies:**
  - two merged defaults, and the carry gap with `consensus_record_acceptance_group` off, wherever
    this node holds both records;
  - a partition longer than the grace (the row notes the marker if it comes later; the count stands);
  - this node's clock lagging its peers by more than `max_clock_drift_ms`. Each row carries the drift bound and this
    node's `kv_future_stamps`.

  A carry conflict whose other value was only accepted in the predecessor, never recorded (a forced drop racing a
  retirement), leaves no second record: it shows on `commit_conflicts` and not here.
- **Read:**
  - `/stats` `consensus_split_decisions`, `consensus_split_decisions_by_kind` and `consensus_split_decisions_pending`;
  - the gauge `mycelium_consensus_split_decisions{kind}`;
  - the `warn!` naming the slot, both ballots, the door each record came through and the quorum basis;
  - `consensus_split_undeterminable`, the rows this node could not judge (above; a replay of a record its own
    collector already collected, and an acceptance known only by digest, count there too);
  - `consensus_same_value_other_identity`, the same value under another proposer or lineage above a live record. It is
    not a split and has its own gauge outside the alert, but the lower holder's release cannot end it;
  - `consensus_split_evidence_dropped` and `_by_bound`, which mean a bound left detection incomplete. `deferred` is a
    slot over 256 keys, judged by the collector's pass rather than on every arriving copy.
- **What the doors in the `warn!` mean:**
  - `Proposed`: this node committed it.
  - `Committed`: a COMMIT this node verified, kept verbatim. It proves its signer committed that envelope once, not
    that it lied.
  - `SignedCopy`: the node that signed that gossip copy, which is the first holder seen and never the author.
  - `AntiEntropy`: no writer.
  - `Unsigned`: the sender a frame without `[tls]` claims.
  - `Restored`: a local write or WAL replay, seen by the collector.

  The evidence is in memory, bounded, and lost at a restart; the collector finds a split again while both records
  survive. This release has no route to read it.
- **Do:** compare across nodes. The counter is per node and partial: the collector tombstones the lower record within
  a minute, so only a node that held both records, or accepted at that ballot, counts it. Check whether the slot's
  roster changed or the cluster recently healed, check `kv_future_stamps` for clock skew, and confirm the work the
  slot guards is fenced on its token. Do not quarantine a member on this count alone: this count does not say which
  member wrote the record, and nothing here attributes it yet.

### Electorate routes

A node's phase-2 votes go `Individual` to the proposer for a `Cluster` or `Groups`
proposal and for a verified electorate's `Group` proposal when a route can carry them — at most `k` members, or a
proposer already a forwarding target or pinned (a plain group's stay at the group's scope, and so do those of an
electorate larger than `k` at a voter with no direct route, [not shown cheaper](../operations/what-is-proven.md#unrouted-vote-above-group-scope-past-k)),
so in a partial mesh they would pay the flood above. Its
consensus listener therefore opens an **electorate route** to the proposer of each `Group(g)` proposal of a verified
electorate it admits, when `g` is no larger than its resolved fan-out `k` and the proposer is a member, is in
its `peers`, and is neither a forwarding target nor pinned.
No pinning is needed for consensus. A node holds at most `k` routes; they sit outside `max_active_connections`, and
each proposer gains up to `g − 1` inbound connections per group it proposes in. `/stats` shows `electorate_routes`
(the set's size) and `electorate_route_floods`; the metrics are `gossip_electorate_routes` and
`gossip_electorate_route_floods_total` ([metrics.md](../operations/metrics.md)).

A route is used only while its writer is **connected**. Otherwise the frame floods, is counted in both
`individual_flood_fallbacks` and `electorate_route_floods`, and the writer is handed its copy so it connects or
redials. A few route floods as each route warms are expected: the warm happens when the proposal is admitted, and the
promise usually leaves while the dial is still in flight.

**A rising `electorate_route_floods`** means the routes are not holding: this node keeps routes to proposers it cannot
keep a connection to. Check:

- **Undialable proposers.** The proposer is down, its address in `peers` is wrong, or the path is asymmetric (relays
  reach it, this node does not). The writer's failed-connect warnings (`…; 1 frame dropped`, `Connect to X timed
  out …`) name it. A route whose writer is backing off stays, and
  redials about once per reconnect backoff while votes flow; its copies dropped in the backoff are counted in
  `dropped_frames` and `peer_drop_counts`, which overstates loss — the relays carried the frame.
- **Connection caps at the proposer.** Every voter of a group of `g` members opens one to it. A proposer near
  `max_connections`, or behind one address with `max_connections_per_source` set, refuses some of them: read
  `gossip_inbound_per_source_refused_total` there, and raise the cap or the per-source limit.
- **A certificate refusal** on the proposer's side under `[tls]` (`gossip_mesh_handshakes_refused_total` there).

**What it costs when routes do not hold.** Every vote floods. Measured (30 nodes, a group of 5): a proposer
all four voters cannot dial cost about 21 700 sends over 12 ballots against 12 527 at the group's scope, **about
1.7×**, the scope arm unpaired; a full route set (the Cap cell, cap forced to 2) cost 1 646 sends a ballot against
1 585, about 4 % more. Those runs sent two frames a vote; a node
sends one, so read the ratios, not the counts. No setting turns this off: fix the cause above, or move the proposing to
a member the others can dial.

**How it reads beside `individual_flood_fallbacks`.** With routes holding, `individual_flood_fallbacks`
stays low for consensus traffic. Every route flood is also a fallback.
`individual_flood_fallbacks − electorate_route_floods` counts the rest, which is more than the frames with no route:
- frames with no direct route at all: votes in groups larger than `k` (the fleet-wide `consensus_electorate`
  included), `Cluster` and `Groups` proposals, votes whose route was refused because the set was full
  (`gossip_electorate_routes` held at `k`), and RPC between unpinned pairs;
- frames to a forwarding target or a pin, not routed, whose writer is backing off (the same branch, `src/agent/tasks.rs`, counts these and route
  floods);
- frames sent while this node has **no forwarding targets at all**: each `Individual` frame is counted a fallback (with
  no route flood, even to a routed peer) unless its target is pinned and that pin's writer is not backing off; it is
  not flooded — it is handed to a pin's writer, or dropped (above).

So a rising fallback count with route floods flat does not by itself say which: an undialable target or pin gives the
same signature as a missing route. Read the `warn` lines, which name the target and say which branch counted it. They are sampled from the
one shared count (the first and every 256th fallback overall, not per kind), so a rarer kind may not be logged; and the
"direct route is in its reconnect backoff; flooding via relay" line covers both a target or pin backing off and a route
whose writer is not yet connected. Both
counters include frames this node **relays** to a peer it routes to, not only its own.

## Go deeper

- **Guide:** [agree where only one answer may stand](../develop/agreeing.md), including
  [§ What a successful election means](../develop/agreeing.md#choose-a-leader) and
  [§ The distributed lock service](../develop/agreeing.md#be-alone-with-something).
- **Runbook:** [cert rotation § A member that goes down](../operations/cert-rotation.md#a-member-that-goes-down-restore-it-with-its-state-or-retire-it--never-reissue-it-empty).
- **Design:** [`consensus-electorate.md`](../design/consensus-electorate.md).
- **Code:** [`src/consensus.rs`](../../src/consensus.rs), [`src/agent/consensus_handle.rs`](../../src/agent/consensus_handle.rs),
  [`src/agent/electorate.rs`](../../src/agent/electorate.rs), [`src/agent/acceptor_guard.rs`](../../src/agent/acceptor_guard.rs).
