# Runtime invariants — do not "fix" these

↑ [architecture](architecture.md) · siblings: [layers-and-crates](layers-and-crates.md)

Invariants that look like bugs or optimization targets and are neither. Each has burned a
session or shipped a regression before being written down.

## Layer III posture: detection, not prevention

The substrate never enforces the `consensus/` prefix — a rogue writer can clobber
`consensus/committed/{slot}` and LWW accepts it. The deliberate response is the
**commit-conflict tripwire** (since row A: a COMMIT of a newer decision of another identity above a live
one is written — at its own ballot key, so it endorses nothing over another decision — `warn!`ed and counted in
`SystemStats::commit_conflicts`, because a legitimate handoff whose release marker lags looks the same). Do **not** add a `consensus/`-prefix write guard
to `apply_and_notify` — that teaches Layer I a Layer III law and inverts the dependency.
The same posture governs the `sys/` namespace tripwire (`sys_namespace_violations`, see
[security](../security.md)) and the RBAC design generally.

**The HLC orders writes and decides nothing** (2027-01-01). It follows other nodes' stamps, which their writers choose. What has ended, begun or may be
forgotten, and the time in what this node signs, come from `Hlc::moment` (`mycelium-core/src/decision_clock.rs`), which reads this node's wall clock
alone. A new check takes the field that fits the question, and not `current()`.

**The future-stamp tripwire** (2026-11-13; critique plan CR13, step 1) is the same posture at Layer I's own
bound: an inbound KV entry whose stamp is beyond this node's wall clock plus `max_clock_drift_ms` is counted at
the door it came through — the anti-entropy `StateResponse`, `Data` and `SignedData` arms of
`mycelium-core/src/connection.rs`, on `TransportBounds::count_future_stamp` — and **applied, forwarded and
appended to the WAL as before**. The verdict is the clamp's own (`Hlc::observe_reporting`,
`hlc::beyond_drift_bound`): strict, on physical time, one clock read, nothing counted when the bound is 0. It
reads no prefix and no owner. `GET /stats` `kv_future_stamps` (+ `kv_future_stamps_by_door`),
`SystemStats::kv_future_stamps`, `mycelium_kv_future_stamps_total{door}`. **The count is evidence that a
far-future stamp is in circulation, not of who sent it.** It rises for a peer whose clock is ahead; for a
receiver whose own clock is behind (`a_node_whose_clock_is_behind_counts_the_fleets_ordinary_entries`,
`src/lib_tests.rs`); and — #782's review — for **honest senders with good clocks**: a node that observes a stamp
at or past its limit is left with its clock on the limit, one step past the stamp's logical counter. When that
counter is full (`u64::MAX`, or a member's choice of `0xFFFF`) `tick` carries and its next local write is one
millisecond past the limit, counted by every same-clock peer; with a lower counter (`pack(limit + 1, 0)` leaves
`pack(limit, 1)`) the next writes are on the limit, not counted by a same-clock peer and counted by one even a
millisecond behind. A stamp exactly on the
limit with a full counter does the first and is itself not counted, so a member can make a fleet count its own
honest writes without sending one counted frame
(`an_honest_write_after_an_observed_future_stamp_is_reported_by_a_peer`, `mycelium-core/src/hlc.rs`;
`an_honest_write_after_a_stamp_on_the_bound_is_counted_at_a_same_clock_peer`, `src/lib_tests.rs`). It is also
entries, not incidents: anti-entropy sends a differing bucket whole, so a held entry is recounted while its
bucket differs, and a member can raise the figure at will. Not counted: a frame refused before the clamp; WAL
and snapshot replay at start (`src/agent/lifecycle.rs`); a signal's `hlc_seq`; a consensus token. **Not a carve-out and not a refusal**: whether Layer I may decline such an entry
is the plan's D16, and step 2 is not buildable until a release of counting.

**What detection does not give a reader** (2026-11-12). The tripwires count; they do not make a record
trustworthy to the node that reads it. The decision records under `consensus/life/{slot}/…` and the legacy
`consensus/committed/` reading are unsigned, and a record a member plants is read — the rows are in
[owner-signed-records](../owner-signed-records.md) § *Consensus, electorates and exclusivity*. That page's rule (a
security-bearing record is signed by its owner and verified at read) constrains the reader and adds no write
guard, so it leaves this posture as it is.

**Epoch-leased commitments** (`ConsensusConfig::committed_lease_secs`, default `None` =
permanent): when set, readers apply the capability-style read-side freshness convention —
expired lease reads as not-committed and the slot reopens. Renewal = re-proposing the *same*
value; a different value while live returns `Superseded`. `consensus_rx` stays the raw KV view.

**Listener handlers register synchronously.** `start_consensus_listener` registers
PROPOSE/COMMIT receivers *before* spawning the voter task. Registration inside the task's
first poll silently dropped proposals racing startup (single-node tests self-quorum and never
notice). Keep it synchronous through any refactor.

**The acceptor's record and the decided floor are on stable storage before the answer leaves** (2.32.0). Until
then `persist_acceptor` and `record_decided` wrote through the consensus task's `kv_set` — store + gossip, no WAL —
so a crash after a promise or a vote restarted the node with no memory of it; `prewarm_accepted` reads what the
snapshot and WAL restore, and only the committed slot and lease were there. Now `kv_set_returning` + `persist_sync`
(`append_sync`, fsynced) on every acceptor path — the voter's `answer_prepare` and vote, the proposer's own promise
and claim in `prepare_phase`, `propose_inner`, `cross_propose_inner` — and the floor at every commit and at the
learner; on failure the acceptor **does not answer** and a proposer returns `Timeout { reason = unrecorded }`. The
test is a crash copy of the files, as R2's (`an_acceptors_record_survives_a_crash_without_a_snapshot`): an orderly
`shutdown()` snapshots the *store* and cannot show the gap. Still on the gossip-only path, deliberately: the
learner's `consensus/committed/` re-stamp (anti-entropy re-supplies it; absent reads as *not yet arrived*) and
`LockGuard`'s release tombstones (bounded by the lease, which is on disk).

**A proposer counts itself only toward a roster it is in** (2.32.0). `propose_inner` inserts this node into its
promisers and voters unconditionally, and the quorum it needs is the caller's reading of `grp/{group}/`; so the
engine's door refuses a `SignalScope::Group` proposal when `grp/{group}/{self}` is absent (`ConsensusResult::
NotAMember`, 403 `not_a_member` at the gateway). A stranger's self-vote is one the electorate does not contain:
on a one-member group it decided alone, on a larger one two strangers with disjoint acceptors each reached quorum.
The check is at the engine, not the callers, so every door — `ConsensusHandle::group_propose`, the gateway's
`overlay_group_propose` (`/overlay/elect`) — reaches it. `cluster_propose` has no roster; `cross_propose` never
counts itself. Test: `a_non_member_cannot_propose_to_a_group_on_either_surface`, seen failing first.

**One record per decision** (row A, 2.32.0; design record [`docs/design/lock-lifecycle.md`](../../../design/lock-lifecycle.md)).
Three review rounds on PR #600 broke every reading rule over `committed` + `lease` + `decided`: three independent
LWW keys, so any node can hold any combination of their versions, and HLC order is not decision order. The fix is
structural. What Paxos decides is a **decision envelope** — the caller's value with its window (`Permanent`, or a
lease ending at an `expires_at_ms` fixed on the **original proposer's wall clock** at the first proposal), lineage,
original proposer and fencing token (`src/consensus_life.rs`, `Envelope`). Every acceptance, promise report and
adoption therefore carries the whole lifecycle: an adopter re-commits the holder's window, never its own (Q1). The
decision is written under `consensus/life/{escaped slot}/{ballot}` — one key per decided ballot, **the same bytes
from every writer**, so LWW never orders two decisions; a reader takes the **highest ballot** it holds (decisions
are decided at strictly increasing ballots). It is **ended** iff a release marker `…/end/{lineage}-{proposer}`
names it — a separate key no record write can remove — or the lease is past on **the reader's wall clock** (HLC
drift can only lengthen a lease). `consensus/decided/` is a refusal and draw floor only, never read for liveness.
The committer writes the record (fsynced) before it emits `CommitTerm`, which carries the whole envelope; an
learner writes the record from it; it is the only COMMIT there is. A release names its lineage and
proposer, no ballot, and tombstones nothing, so it ends that decision and every renewal of its lineage and nothing
else. Renewal is explicit: only the original proposer renews, keeping the lineage. Slots are escaped and record
remainders must match exactly, so a slot named `lock/a/<16 hex>` cannot inject a record into `lock/a`. A slot with
no record here is undecided, whatever its legacy keys say; its **sentinel** (`…/s`, written with the first record, never collected)
tells one that had records from one never decided. A reader fetches a slot's keys through Layer I's scope index (`KvStore::scope_index`, a read index for
`consensus/life/{esc}/`), O(the slot's keys). A renewal keeps its own envelope only when the highest reported
acceptance is its lineage; `decided` sets no acceptance aside, only the end of the top record does (the implementation reviews' D1 and D2). A `CommitTerm` above a live decision of another identity is written and counted (D5). The legacy keys are still written: electorates read `consensus/committed/electorate/…` with its
certificate, and nothing else decides by them.

**Acceptor memory is not erased on commit; it shrinks to a node-owned floor once its decision is over** (2.30.0,
#575; C2 in row A). The record under `sys/consensus-accepted/{node}/{slot}` holds the acceptor's **promise** as well
as its acceptance (since row A, an envelope acceptance is tagged `0x03`). Erasing it on commit dropped promises and
let a delayed lower-ballot `Propose` commit a second value (2026-10-08 review). **C2, the exact condition:** on the
collector's tick (`run_acceptor_collector`, its own task beside each listener, every 60 s, first pass one interval
after start, at most 64 slots, sorted then seam-rotated), a slot whose top decision record has **ended** at `e`, and
whose state promises nothing above `e` (re-checked inside the compare-and-set), is collected: the top record and
its marker are `append_sync`ed first, then memory and the durable record **shrink** to `{promised: e,
promised_to: sentinel}` — a floor that refuses a prepare and an accept at `e` and below, owned by this node and
fsynced (`persist_acceptor`, serialised by `acceptor_records`, lock-order row 56), never the shared `decided` key
that LWW can regress. Lower decision records are tombstoned (a learner never overwrites a tombstone; steady state per slot is the
sentinel, the top record and its marker); a lease's marker is collected after its expiry plus
`max_clock_drift_ms`; a permanent marker never. Code: `src/consensus.rs` (`collect_finished`, `shrink_acceptor`,
`collect_records`, `claim_envelope`, `prepare_slot`); tests: `src/agent/lock_lifecycle_tests.rs` (black-box, one per
§9 row) and `src/agent/lock_lifecycle_api_tests.rs`.

**`elect_leader` is leased** (row A, C1, 2.32.0): `DEFAULT_LEADER_LEASE` (30 s), renewed by calling again (the
renewal keeps the lineage), released by `release_leadership` (which also ends a renewal in flight); permanence is
`LeaderTerm::Permanent`, by explicit opt-in.

**Discovery is not an electorate; consensus is a protocol, not a service** (decided 2026-10-10 —
[`docs/design/consensus-electorate.md`](../../../design/consensus-electorate.md)). The rule itself is the
philosophy's: a protocol every member runs, never a service a named node provides, and **no shape — a profile, a
configuration default, a unit file, a governance route, a document — may make a named node set the place where
agreement happens** ([*The corrected litmus* → *A protocol, not a service*](../../../philosophy.md#the-corrected-litmus),
which also states what 2.32.0 enforces of it). Group rosters are discovery — dynamic, eventually consistent — and quorums are
counted from each proposer's view, so intersection across a roster change is not enforced; the supported profile
(threat model §7) is a **fixed electorate per decision**. Do not "fix" this by teaching Layer I a guard on `grp/` or
`consensus/`, and do not make a named node set "the consensus nodes". Enforced today: `resolve_electorate`
(`src/agent/helpers.rs`, empty or below `MembershipIntent.min` → `ElectorateUnavailable`), `NotAMember` (above), and
the gateway's `governed_group` refusal on `/gateway/mesh/group` with `/gateway/govern/group` as the audited route
(`src/agent/http/govern.rs`, `is_governed_group`). **Since P2 (2026-10-10, decision record §8):** an
**electorate group** (`src/agent/electorate.rs`) is pinned by member identity and **frozen** (the maintainer's
decision, 2026-10-11): a genesis on `electorate/{group}/{epoch}` decided by every member it names (the epoch counts
attempts — one that cannot complete is superseded by one keeping a strict majority of it), certified under
`consensus/electorate-cert/`, adopted only when the certificate verifies and through the gate
(`ConsensusEngine::electorate_view`). The proposer's door (`electorate_door`) refuses a roster that differs from the
member set by identity (`ElectorateMismatch`, roster tripwire), counts promises and votes only from the members, and
holds the quorum at a strict majority; every Prepare/Propose names the epoch and digest (`PrepareIn`/`ProposeIn`), and
an acceptor (`electorate_admits`) answers only its own — refusing `StaleElectorate` otherwise. Every genesis claim and
adoption passes one `compute` on the group's gate key (`claim_gated`, `FenceState`), which only decides; the claim runs
after it, and a refused claim raises nothing. **Membership is fixed at genesis; changing it is a migration that
terminates** (built after 2.32.0, decision record §8.3; `src/agent/migration.rs`): a successor's genesis names its
predecessors (`ElectorateDecl::predecessors`, inside the digest) and the successor decides nothing until each has
retired to it (`successor_ready`, door and acceptor); a retirement (`electorate/{g}/retire`, `Retirement`, certified
by a strict majority, `passes_default` checked at both ends) **closes** every member at its promise through the
gate's `Retire` kind — `FenceState { closed, inflight, closing }`: a close waits out every ordinary claim in flight and
refuses every later one, so no value of the retired group is chosen after the retirement; the acceptor memory is
**tagged with the group a claim passed through** (`AcceptorSlot::groups`, record tag `0x04`, restored at start), which
is what a retired member's **manifest** enumerates (`CarryManifestRequest`/`Page`, paged, after `close_for_carry`); a
successor member unions a strict majority's manifests into the carry set, carries each slot with one `propose_carry`
ballot (`CarryPrepare`/`CarryPropose`, admitted per predecessor, never stopping at a live record) and decides the
completion `electorate/{g}/carried/{p}` (`Completion`, certified), before which an ordinary proposal on the successor
is refused at the door and every acceptor (`migration_complete`) and after which the predecessor is never read. A
group retires only once every predecessor is complete or dropped (`retirable`, checked by every acceptor at the
retirement's **prepare**, which closes nothing otherwise — the review of #606, finding 1); a predecessor that never
retires is dropped (`electorate/{g}/drop/{p}`, `PredecessorDrop`, void if a retirement to the group is visible); a
verified completion stands as proof of the retirement (`predecessor_state`) and the predecessor's records are fsynced
on each successor member at completion (`sync_migration_records`); untagged slots are reported too, and skipped only
when the successor may not decide them at all. Nothing of a run's progress needs to survive: a restart re-enumerates.
**A carry hears only acceptances made in the successor — when every report names its group** (critique plan
CR30, 2026-11-14, #787): the acceptor memory is one record per slot whatever group asks, so a member of both
electorates holds its predecessor acceptance in the record it answers the successor from, and a carry adopted one
the predecessor had outvoted. `AcceptorSlot::made_in` (`MadeIn::{Unknown, NoGroup, Group}`) is set at every claim
on every node (`ConsensusEngine::made_in`, from the gate) and read in the promise's own `compute`
(`prepare_slot_tagged`). **The carrier decides, not the acceptor**: with `consensus_record_acceptance_group` a
carry sends `CarryPrepareTagged`, each promiser answers `PrepareAckTagged` with what it holds and where it was made,
and `carry_hears` runs over the whole quorum, the carrier's own memory included — every report made in a group of
the successor's lineage (`ConsensusEngine::lineage`: the successor and the ancestors whose verified electorates
the carrier holds): only the successor's; any unknown, outside every group, or naming a group outside the lineage:
all of them, as before. The switch also writes the group to
the record (tag `0x05`; a node at 2.40.1 or earlier reads it as no record, hence off by default in 2.41.0). Two shapes not to
return to: a rule on ballots at the proposer (ballots of two groups do not compare — counting the manifest's
acceptance as a report lets a re-carry replace the successor's own decision), and a filter at the acceptor (it
cannot see the other reports; hiding a recorded predecessor acceptance while an unrecorded one is heard decided
the outvoted value where the old rule did not — #787's review, F1). A carry that asks adopts nothing from a refusal
(the refusal of a proposal is a separate read of memory, and carries no group). A manifest still reports the
member's one record whichever group made it.
No lock was added — the caches are papaya maps and sets. A dead member lowers the group's fault tolerance until the
group is migrated, a lost majority stops it and cannot migrate, and a lost majority's repair (an operator-forced
genesis from the survivors' durable records) is not built. **A member comes back with its state or not at all** (2026-10-11,
correcting "replace hardware under the same identity"): its acceptor memory (`AcceptorSlot` per slot — promised
ballot, proposer, acceptance) is written as `sys/consensus-accepted/{node}/{slot}` (`accepted_key`) by
`persist_acceptor` with a forced fsync before a promise or vote leaves since 2.32.0 (the guards before the promise
and the vote in `src/consensus.rs`; under `[persistence]` only — without it `persist_sync` answers "no promise was
made" and the node votes with nothing on disk, so an electorate member must configure it), and restored **once, at
start**, by `prewarm_accepted` (`src/agent/lifecycle.rs`, after the WAL replay and before any listener answers) from
`{base_path}/{node_id}/kv/`; nothing refuses a start that finds no records. Anti-entropy does not close it: the
record is gossiped and a peer's copy of this node's own record is applied to a fresh store as a repair
(`mycelium-core/src/connection.rs`, `anti_entropy_repair_after_a_restart_is_not_a_namespace_violation`), but it
reaches the files, not the running acceptor, until the next restart — and the node's first own write overwrites it
by LWW. So a node started under its `NodeId` over an empty or older directory could re-promise below what it promised
and forget what it accepted — two decided values. **Detected, never prevented** (`src/agent/acceptor_guard.rs`,
2026-10-11): a member with no `[persistence]` is refused the electorate by name at every door
(`ElectorateError::PersistenceRequired`, counted); a member of a committed genesis holding no acceptor record for
its genesis slot is warned once (`acceptor_memory_empty_for_electorate`); and a peer's copy of the node's own record
arriving with a promise or acceptance above memory **withholds the slot until the next start**
(`acceptor_promises_forgotten`, `TaskCtx::acceptor_withheld`, read at `answer_prepare`, the listener's vote path,
`propose_inner` and `cross_propose_inner`). The copy reaches the agent through `CoreCtx::inbound_observer`, a seam
core calls from `connection::apply_inbound` for every inbound update under a prefix the agent named — core reports
the arrival and decides nothing (Layer I is not taught the acceptor's law). Do not "fix" the withheld slot by
refreshing memory from the store live: that races the acceptor's own writes; the restart reads the repaired record.
The limit: the third tripwire sees only a copy that arrives, and only before the node answers a higher ballot for
the slot. The operator rule: restore with the **latest** directory, or retire
onto the removal ledger (`sys/membership/removed/`, enforced by `NodeId` at the connection, monotonic — so removing
first forecloses the restore). The fleet's default is set once, at genesis (a second refused by
name, door and acceptor — `electorate::live_default`), and moves only by its holder's retirement to a successor
(`Retirement::passes_default`, `src/agent/electorate.rs`, #606; `deprecations.md` §34). The governor
and the emergent watcher leave an electorate group's membership alone (the watcher still projects the group's `provides` for a
member that matches its filter — ER9). An embedded `grp/` write, or a `POST /gateway/govern/group` move, is refused at the
next proposal, not prevented. Live reconfiguration (versioned electorates with joint consensus) is a later plan.

## Individual-scope routing: forwarding stays unconditional

`SignalScope::Individual` carries RPC and a consensus acceptor's phase-1 promises and refusals, and (#874; not
optional since 3.0.0, `deprecations.md` §229 and §262) its phase-2 votes on a `Cluster` or `Groups` proposal and on a verified electorate's `Group` proposal when a route can carry
them (at most `k` members, or a proposer already a forwarding target or pinned); a plain group's
votes, and a large electorate's without a direct route, go at the proposal's own scope (`src/consensus.rs`
`ConsensusEngine::phase2_vote_scope`, the one place the vote's scope is chosen; `docs/design/consensus-votes-individual.md` §9). **This chooses a vote's address, not its forwarding**: Layer III
picks the scope at emit, and a vote to a proposer with no direct route floods and is relayed without being admitted,
like any `Individual` frame; a proposer counts a vote whatever its scope. Do not read it as licence to route votes
any other way. The gossip loop sends directly to
a forwarding target or a pin (`connect_peer`) **unless that peer's data writer is backing off** — its last connect
or write failed (`WriterEntry::backing_off`) — and then **falls back to flooding**; the seen-set dedups, hop-TTL bounds
it. A connected writer, one still dialling and no writer at all take the direct route, so a first contact does not
flood: flooding every dial cost a full mesh's votes their one-send path (`consensus_vote_cost_tests`, #1005's review).
**An `Individual` frame no peer could be handed to is held, not dropped, if this node emitted it** (`src/agent/parked.rs`):
no other copy exists, so routing it when the forwarding set changes is its first sending. A request is held only while its
caller waits (`ForwardHint::Own`); sent later it would run for nobody. A relayed one is not held in the shard: other
relays have it, and a node that knows no peer has nobody to pass it to.
The price is the frames a failing dial takes (up to `handshake_timeout_ms` of them), lost and counted; the frames
after it flood. A writer backing off does not close on idle (#1005's review, R2-S1), or sparse traffic would respawn a
clear-flagged writer and lose each frame at its dial. It ends at eviction, removal, `disconnect_peer` or shutdown, so
there is at most one per peer this node cannot dial. A pin outside the
forwarding targets, and a forwarding target, is made to redial beside the flood (a writer dials only when it takes a
frame). With an empty forwarding set, a pin is still a
route (direct unless backing off, else handed the copy to redial, counted); only an unpinned frame is dropped there.
**A third kind of direct route, not a carve-out** (#874 PR 3a, `deprecations.md` §227): a node's consensus listener opens an **electorate route** to a proposer whose `Group` proposal it admitted, in a **verified electorate**
(`electorate_view`; a plain `grp/` group opens none) of at most `k` members, from a member in its `peers` that is not
already a forwarding target or pinned, at most `k` routes (`src/agent/electorate_routes.rs`). A peer that is only routed takes its route **only
while its writer is connected** (`route_connected!`), never while dialling: the route is warmed just ahead of the
promise, and a failed dial would otherwise lose what flooded before. Dialling, backing off or gone, the frame floods and
the route's writer is handed its copy, as a pin's is. A route is not a forwarding target: relays never fan out to it,
and nothing about the unconditional fallback changes. Gates: `consensus_votes_to_proposer_tests::` (the four route
tests) and `electorate_routes::`.
The shard judges the writer-table entry and sends into that entry's queue, replacing a cached sender of a writer since
replaced (`direct_route_usable!`, `src/agent/tasks.rs`). Until §226 (2026-12-15) a target or pin took the direct route
whatever its writer's state, and a writer in its backoff drops what it takes. So every Individual frame to a peer this
node could not dial was lost, though relays reached it: asymmetric reachability, or the peer's connection caps
refusing this node. SWIM's `BecameDead` and `evict_links` leave a pin in place, so a dead pinned peer now costs a
bounded flood per frame. Gates: `shard_drop_tests::` (`src/agent/tasks.rs`) and the §226 tests in
`src/request_room_tests.rs`. Pre-2026-06-12 the fallback was "optimized" to a
silent drop, which broke RPC and ballot voting in partial meshes. Only *admission* is scoped
(`Boundary::admits`); forwarding never is. Regression gates:
`test_individual_signal_reaches_unpeered_target_via_relay`,
`test_individual_consumers_over_random_partial_meshes` (both in `src/lib_tests.rs`); for votes to the proposer,
`a_vote_reaches_an_unpeered_proposer_through_a_relay_that_does_not_admit_it` and
`ballots_commit_over_random_partial_meshes_with_votes_to_the_proposer` (`src/consensus_votes_to_proposer_tests.rs`).

**The hop budget is the relaying node's own, and that is not a scope rule (#960, 2026-12-11).** The reader clamps a
received frame's TTL to this node's `default_ttl` before relaying it — `Data` and `SignedData` always, `Signal` since
#960 (`let fwd_ttl = ttl.min(max_ttl)` in each arm of `handle_connection`, `mycelium-core/src/connection.rs`; counted
for signals in `signal_ttl_clamped`). A node's `default_ttl` is its promise about how far it relays; a peer's TTL is a
request it may limit. The clamp bounds *reach* at every scope alike, with the same forward hint, and never asks what
the scope is — so it is not conditional forwarding and not precedent for it. In a fleet that shares one `default_ttl`
it never binds (every originator emits at its own `default_ttl`, `mycelium-core/src/ops.rs`); in a mixed fleet an
Individual frame past the smaller nodes' horizon with no direct route no longer arrives (`deprecations.md` §212).
The gossip shard forwards the bytes it is handed and reads no TTL. Gates:
`a_received_signal_is_relayed_with_its_ttl_clamped_to_this_nodes_default_ttl`,
`a_signal_within_this_nodes_ttl_is_relayed_as_before_and_not_counted` (`src/lib_tests.rs`).

**The first of two carve-outs, routing at the terminal: the frame's own target (2026-07-10, #162).** An Individual
frame addressed to *this* node has nowhere further to route — admission already delivered it
locally. Pre-fix it still entered the forward path (both self-emits like mailbox
deliver-to-self and relayed frames arriving at their destination traverse the gossip queue),
found no route to itself, and **flooded the cluster** until seen-set/TTL death — plus a
topology-pressure warn naming the node itself and spurious `individual_flood_fallbacks`
counts (this noise complicated the #161 diagnosis). The gossip shard now terminates
self-addressed Individual frames before any forwarding logic (`src/agent/tasks.rs`). This is
**routing at the terminal, not scope admission** — do not cite it as precedent for
conditional forwarding: any frame addressed *elsewhere* still forwards unconditionally.
Gate: `self_targeted_signal_does_not_flood` (`src/lib_tests.rs`, verified failing pre-fix).

**The second carve-out is keyed on origin, not on route: a removed member (closure plan C5,
2.15.0).** A frame whose sender is on the removal ledger — a `Ping`, a `Signal`, a `Data` or
`SignedData` write (for `SignedData`, the signer too) — is dropped at the connection before
admission or forwarding (`mycelium-core/src/connection.rs`, the `task_ctx.removed.is_node_removed` /
`is_hash_removed` checks in the `Ping`, `StateRequest`, `Signal`, `Data` and `SignedData` arms;
`docs/design/member-removal.md`). **The `StateRequest` arm had none until #936's review (2026-12-08):** it checked only
that the sender was in `peers`, so a removed member still listed there was sent an anti-entropy reply — the store —
for as long as it stayed in `peers`. Gate: `a_removed_members_state_request_gets_no_reply` (`src/lib_tests.rs`).
**Each of the five arms' refusals is counted at its frame** (2026-12-08, the follow-up to #936; detection, not
prevention — before it none was, while the UDP side counted in `SwimState::removed_refused`):
`TransportBounds::count_removed_member_frame(RemovedFrame::…)` (`mycelium-core/src/bounds.rs`), the `Ping` arm at its
check and at its re-check after the `peers` insert. `GET /stats` `removed_member_frames_refused` (+
`removed_member_frames_refused_by_frame`), `SystemStats::removed_member_frames_refused`,
`gossip_removed_member_frames_refused_total{frame}`. A new arm that refuses a removed member counts there too — add a
`RemovedFrame` (the `const` assert holds the counters to `RemovedFrame::ALL`). Gate:
`a_removed_members_refused_frames_are_counted_by_frame` (`src/lib_tests.rs`). **On a TLS mesh the first door is the
handshake:** both certificate verifiers refuse a removed member's key (`tls.rs`, `refuse_if_removed`, inside
`mesh_checks`), and every refusal of `mesh_checks` — `removed`, `no_identity_key`, `unreadable_names`, `client`,
`consent`, `revoked`; and `other_fleet`, a chain refused whose issuer is named as another fleet's CA, and `ended`, one that verifies as of its own issue and has ended since — is counted by reason on `KeyStanding::count_handshake_refusal` (`HandshakeRefusal`; the
verifiers already hold the node's `KeyStanding`): `GET /stats` `mesh_handshakes_refused` (+ `_by_reason`),
`SystemStats::mesh_handshakes_refused`, `gossip_mesh_handshakes_refused_total{reason}`. Any other chain the fleet CA
did not issue is rustls's refusal, not counted. Gate: `tls::ca_race_tests::every_mesh_handshake_refusal_is_counted_by_reason`.
**A removal closes the removed member's live TLS session** (#939's review, round 1): before it, an inbound session the
member opened before its removal stayed open while it kept sending (each frame refused at its arm, so the idle timeout
never fired). `handle_connection` keeps the key the handshake authenticated (`session_key`) and the removal generation it
last judged under; on the first frame after `RemovedSet::generation` moves (`Release` after the inserts, `Acquire` at
the read — no lock, no papaya closure) it closes a session whose **certificate's** key is removed, that frame
unprocessed, counted in `TransportBounds::sessions_closed_by_removal`. Never by a frame's origin — a member forwarding a
removed member's frame is not the removed member. A silent session is closed by the idle bound; a session without TLS
has no authenticated peer and is left. Gate: `a_removal_closes_the_removed_members_live_tls_session_and_no_other`.
This is **membership admission keyed on a KV-carried fact** (`sys/membership/removed/`,
monotonic), applied to the frame's *origin*: the node is not a member, so nothing it sends is a
frame of the mesh. It is not scope admission and not conditional forwarding — a frame from a member
still forwards unconditionally whatever its scope — and, like #162, **do not cite it as precedent**
for dropping a frame on its scope or its contents.

**The control lane is an extra copy, not a carve-out (B1, 2026-11-22).** A frame of the closed set
`CONTROL_KINDS` (`mycelium-core/src/control_lane.rs`) is sent by `ops::emit_signal_control`: the shared copy takes
exactly the path above (shard, direct route or flood), and the **same encoded bytes** — the same nonce — are also
offered to a second connection to the frame's target. The receiver's node-wide seen-set drops whichever copy is
second, before delivery and before relay. Nothing is dropped or routed differently on the shared path, so forwarding
stays unconditional; a lane that is down, full or refused costs only the speed-up. **A relay never puts a received
frame on a lane** (D7): the receive path forwards through the shard only. Do not cite the lane as precedent for
taking a frame *off* the shared path — that would be a carve-out, and it is the one thing the design refused
(`docs/design/control-lane.md` D3).

**A lane is opened before the frame whose delay is the promise (#952, 2026-12-10).** A lane's writer connects lazily, on the first frame it takes; that connect — a TCP dial and an mTLS handshake, several awaits — waits its turn behind every ready task on a saturated runtime, a hop each, while a frame handed to a connected lane's channel wakes its writer from the sender's worker (the LIFO slot) and costs no such wait. So a gateway opens the lane to a provider when it dispatches a cancellable call (`ControlLane::warm`). **A warm-up never occupies the lane's queue and never races the call it precedes** (the maintainer's decision on #955's review): it acts only beside a connected data writer to the provider and where no lane writer is live, spawns the writer flagged to connect at once (`take_warm_up`; nothing queued, nothing counted), and the lane's first frame is an empty `StateResponse` — a receiver closes an inbound connection whose first frame has not begun within `handshake_timeout_ms`, and that frame changes nothing there but its anti-entropy round counter, where a `Ping` would have written the SWIM-owned peers table. A warm-up on a live lane stamps it (`warm_stamps`, one atomic per peer); the lane's idle arm, finding a warm-up within its last idle window, writes a keepalive `StateResponse` and re-arms, so the lane stays open while cancellable calls keep coming and closes between 30 and 60 s after the last warm-up (a keepalive at the first idle deadline after it, a close at the next); `forget_warm_ups` drops the stamp and flag at evict, reap and the idle close. Do not move a connect back onto the path a bound is counted on; a new control kind whose delay is a promise opens its lane where the obligation begins.

**A node's own RPC request waits for room at a connected writer to its target; it is never dropped on that writer's
full queue (#864, 2026-12-01).** The shard's
hand-off to a peer writer is `try_send` and drops a frame on a full queue — right for gossip (anti-entropy repairs it)
and for frames a node relays, wrong for a request the node itself sends and waits on: the caller was told `Timeout`,
*unknown*, about a request that never left (a gateway's group-committed mints filled its writer to a provider and lost
client calls). `rpc::call_framed` now sends through `ops::emit_request`: to the target's live, **connected** data writer
directly, awaiting room up to the call's own timeout (cancel-safe, `WriterTx::send_counted_until`); with no such writer
— relays, a first contact, a writer in its backoff — through the shard, awaiting shard
room. **The shard floods it only since §226:** before, for a pinned or forwarding-target peer, the shard handed the
request straight back to the same unconnected writer, so it was dropped, and the caller got `Timeout`
(`a_request_to_a_pinned_peer_without_a_socket_is_relayed_and_served`, `src/request_room_tests.rs`). No queue by the timeout is `RpcError::NotSent` (`not_sent`, `-32028`): the one negative, because the fact is
the sender's own. Only the requester's task waits; the shard worker keeps its never-block property, and forwarding
stays unconditional (a request with no direct writer floods by relays exactly as before). Not covered: the shard
fallback's own hand-off (a request with no connected writer can still be dropped there, counted `writer_full`), `bulk_call`'s ticket
(`emit_signal`), replies (`rpc_respond`, PR 2) and every other best-effort signal — `docs/design/gateway-own-flood.md`.
One deadline bounds the whole wait, so a writer that closes mid-wait leaves the fallback only the time left.

**Forwarding unconditionally needs an inbound edge: the de-pin keeps one to every bootstrap peer (#917, 2026-12-06).**
The flood fallback and every relay send only to the shard's forwarding set (plus `pinned_peers`), which is the health
monitor's active set (`src/agent/tasks.rs`, `run_health_monitor`, the publish to `peer_list_tx`; the shard's rebuild
in `run_gossip_shard`; the receive path's relay in `mycelium-core/src/connection.rs`, `relay_signal`). So a node in
*no* node's forwarding set receives nothing of any scope, however unconditional each hop's forwarding is. SWIM's
continuous de-pin made exactly that node: once a node knows more than `k + k/3` peers it removed **all** its own
bootstrap peers from its active set and the reconcile pool, and when every node names the same seed, the seed's
in-degree went to 0 a few ticks after the mesh settled (N ≥ 12 on defaults) — no Cluster, Group or Individual frame
reached it, its own ballots timed out with no votes, and RPC to it was lost. The fix keeps the de-pin and exempts a
constant number of **keepers**: a node keeps a bootstrap peer in its set iff, by its own membership view, it is one
of `BOOTSTRAP_KEEPERS` (3) members nearest that peer by a SHA-256 rendezvous rank (`keeps_bootstrap_route`). Each node
promises only about its own forwarding; with agreeing views exactly three nodes keep the seed, fewer when the cap binds (k − 1 < the node's kept bootstrap peers: several shared seeds and a small k, where each node keeps its best positions across all its seeds). **No forwarder can
promise the collective "never 0", since none knows another's view.** The rule gives at least one keeper while one of
the three nearest-ranked members still holds the seed in its own view. When all three have lost it (a false death,
sparse membership), a member that holds it still defers to them and the in-degree can be 0. With each view losing the
seed independently, that is about 0.1% when one view in ten has lost it and 12.5% when half have. The one agent that
can assess its own inbound path is the seed: `inbound_signal_silent_rounds` (`SystemStats`, `/stats`) is its reading
of consecutive health ticks with no signal frame from a peer. **And it asks** (#922, `mycelium_core::route_ask`, the health monitor's side in `src/agent/inbound_route.rs`):
  - *When:* no forwarded frame for three ticks, **and** a pull brought an entry written **in this silence**. Silence alone is an idle
    fleet. An entry written before it is what the others wrote as they started (`sys/caller-context/`, the first `sys/ae-tally/` heartbeat):
    counted, it made nodes ask that were forwarded to. For the same reason the first three ticks with a peer are no silence. No age is asked for: a pull comes every tick, so nothing is a tick old, and
    with a writer whose clock is ahead nothing ever is.
  - *Clocks:* the silence's beginning stays while it goes on, so a clock that is behind delays the sign and does not prevent it.
  - *Who:* the frame's sender, on its sender's own connection, a member; the payload holds the time and no name.
  - *How it ends:* by itself. While it holds, the node cannot see whether it still needs it. A rule that stops when all is well swings.
  - *The cost:* three links for such a node, an idle fleet's seed included; a member keeps three askers. One that renews all the time yields after 48 ticks.
  - *Without SWIM* nothing de-pins and nothing shuffles, so it is a node that joined when every set was full (`reconcile_active_targets` only fills and trims).
    It asks at once when it knows more peers than a set holds; for whoever drops out later the sign is a tick without a `Ping`: whoever forwards Pings, and a peer not heard for three ticks leaves the list, so it has to ask at once. The member
    asked keeps it whether it is listed or not.

A
node keeps at most `k − 1` bootstrap peers (none at `k = 1`), so its active set stays within `k`. The seed's inbound load is three
forwarding writers and three anti-entropy pulls per cooldown with agreeing views (about `3/q` with views holding a
fraction *q* of the membership — near an ordinary node's `k` at the sparse Docker membership), not `O(N)`.
**Do not cite the de-pin, or any future load-shedding rule, as licence to empty a node's in-degree:** shed load by
bounding it, never to zero. Gate: `seed_inbound_tests::a_shared_seed_receives_signals_and_commits_its_ballot_after_the_depin`
(`src/seed_inbound_tests.rs`, seen failing first on main — it waits on `GossipAgent::depin_rounds`, since a signal sent
right after the mesh settles passes either way) and `bootstrap_keepers_are_exact_under_agreeing_views_and_nonzero_while_a_nearest_member_holds_the_seed`.

**Flood-relay is correct but slow for RPC — pin RPC-heavy pairs.** The direct-send path only
fires for a peer in the *forwarding-target set*, and that set **deliberately de-pins non-active
peers** (seed-scalability, WS-B M4: avoid O(N) pinning on shared seeds, a bounded number of keepers excepted since #917 — `src/agent/tasks.rs`,
the target rebuild on peer-list change). So an Individual-scoped frame to a peer that isn't a
current forwarding target degrades to flood-relay: fine for a one-shot signal, but a
request-response **RPC** pays a multi-hop round-trip and can miss its deadline (this was the S13
tuple-space flake — a secondary→primary `take` timing out at HTTP 408, grounded in node logs;
#150). The fix is **`GossipAgent::connect_peer(peer)` / `disconnect_peer(peer)`** (`src/agent/topology.rs`):
a `pinned_peers` set (papaya, lock-free — no lock-order row) that the flood-fallback honours
(`targets.contains(t) || pinned_peers.contains(t)`) on *every* rebuild, so a specifically-pinned
peer keeps a direct route without undoing the seed de-pinning. `connect_peer` also **actively
warms** the link — writers connect lazily on first frame (`mycelium-core/src/writer.rs`
`run_peer_writer`), so it spawns the writer and sends a Ping on call, establishing the connection
*ahead* of the first RPC rather than on its deadline. Call it a little ahead of the RPC (a
background keeper), not inline — the tuple-space secondary runs exactly such a warm-keeper in
`become_secondary` (`mycelium-tuple-space/src/lib.rs`). Any RPC-heavy relationship toward a
specific peer should pin it; general signalling should not (that is what the seed de-pinning
protects). Reusable lesson: **an Individual-scoped RPC's latency depends on whether its target is
a direct forwarding target — for a hot pair, pin the route and warm it, don't rely on flood-relay.**
Regression gate: integration scenario 13 (`make test`, `13_tuple_space.sh`) plus the hosted
cluster-suites CI workflow. *Correction (2026-07-10):* an earlier version of this note cited
`make test-overlay` S13 — a different scenario (consensus shared-log) that never exercised this
path; the flaky test was always **integration** S13. The pin+warm was also only half the fix:
the other half was the tuple-space spurious-promotion split-brain
([companions/tuple-space](../companions/tuple-space.md), #158) — flood-relay latency masked it
locally, the hosted 2-core runner exposed it.

**What the flood costs, measured (2026-12-06, #874 PR 1).** In a fresh SWIM partial mesh on defaults, an `Individual`
frame's cost is set by its target's **in-degree**, the number of nodes holding it as a forwarding target, and that is
skewed. Each active set fills from the peers learned first, then drifts by one swap a tick. The first nodes to start
were targets of 17–21 of 29 nodes at N = 30, and of 35–50 of 63 at N = 64; the last were targets of 5–9 (`k` = 10, 12).
One phase-2 vote frame from another member to a low-in-degree proposer cost 174–195 sends at N = 30 and 528–657 at
N = 64; to a high-in-degree one it cost 55–193. Per ballot, with the proposer's own two frames counted (`Group` pays for
them, `Individual` does not), `Individual` votes cost 1.2–1.5× `Group`'s sends at N = 30 and 2.9–3.2× at N = 64 for a
low-in-degree electorate, and 0.25–0.5× for a high one. These figures come from one unpaired run per cell, in a mesh
seconds old; the steady state was not measured. The figures and the command are in
`docs/design/consensus-votes-individual.md` §6 (`src/consensus_vote_cost_tests.rs`).

**A shared seed is deaf to signals (#917).** When every node bootstraps to one seed, the SWIM continuous de-pin takes
the seed out of every forwarding set and every reconcile pool. No frame is then sent to it, and nothing relays one to
it. Its KV stays current through its own anti-entropy pulls (`docs/plans/v2-wsb-scale-transport.md`); signals have no
such path. #874 PR 1's first run, at N = 30, saw the seed's ballot `Timeout` with 0 votes and its promises reach every
node but the seed. #916's review reproduced it at N = 14, where the seed received neither a `Cluster` nor an
`Individual` signal. A test of `Individual` traffic at N > `k + k/3` must not use a shared seed as a target, or must
give each node its own bootstrap, unless it waits for the seed to ask for a route (#922).

## A node can never observe its own write's propagation (2026-09-15)

Three mechanisms compose into a hard limit that is invisible from any single call site, and that
cost a shipped verb its entire success path:

1. **`GossipUpdate::sender` is the *originating* node, not the relayer.** The forward path carries it
   unchanged — `GossipUpdate { ttl: fwd_ttl - 1, ..update.clone() }` (`mycelium-core/src/connection.rs`),
   and the zero-copy branch only decrements the TTL byte in place. A peer relaying our write is
   therefore attributed to **us**.
2. **Fan-out excludes the origin, not the previous hop.** `try_send((data, update.sender, ForwardHint::All))`
   passes the *origin's* hash as the exclusion, so a relayed copy is never sent back to the node that
   wrote it. Echo suppression is by origin.
3. **Anti-entropy re-attributes what it delivers to the receiver.** The `StateResponse` arm rebuilds each
   entry with `sender: node_id.id_hash()` — the **local** node — so those apply as loopback too.

Each is correct on its own and each has a good reason. Together they mean **no inbound frame on this
substrate says "a peer holds your write"**, so any mechanism that watches inbound updates for evidence
of its own write's spread is watching a channel that structurally cannot carry it.

This is what `set_with_min_acks` did. Its tracker counted an inbound update from `sender != self` at or
after the write's HLC — which, given the three facts above, can only ever be **a different node
independently writing the same key**. Measured on two connected nodes with the peer demonstrably
holding the value: `set_with_min_acks(1) -> Err(Timeout { acks_received: 0 })`. The verb had shipped
for three years with only a zero-ack test and a no-peers-timeout test, so the success path was never
exercised. Pinned now by `a_peer_holding_the_write_still_produces_no_acknowledgement`
(`src/agent/kv_handle_tests.rs`), asserted as a **failure** because the documentation claims it; item 1
PR 4b's persisted-by-peer protocol is what flips it. Record:
[contracts-receipts](../../../design/contracts-receipts.md) §1a.

**The general rule this leaves.** Evidence that a peer holds something has to be *sent by that peer,
about that thing*. Inferring it from the gossip stream reads a channel whose addressing was designed
for propagation, not for attestation — and the two look identical from a call site.

**How it was closed (item 1 PR 4b, 2026-09-15).** By asking, since no predicate over inbound updates
could work. The origin sends each peer the operation's identity; the peer checks its own store for
that exact stamp and content, forces an `fdatasync`, and answers. It needs **no wire change** (the
exchange rides the existing RPC layer), **no retained operation status** (the peer answers from live
state), and **no per-entry durability tracking** (records append in order to one file, so one
`fdatasync` covers everything already appended — `WalHandle::sync`). The verb had to move up a layer
to do it: `KvHandle` holds only `CoreCtx`, and core knows nothing about RPC by design, so
`GossipAgent::set_with_replica_sync` replaced `set_with_min_acks` (removed at 3.0.0). A peer that does
not answer is **unknown**, never "does not hold it".

## KV floods the cluster — a group is not a data-isolation boundary

`WireMessage::Data` (the KV path) always forwards `ForwardHint::All`
(`mycelium-core/src/connection.rs` — the seen-set dedups, hop-TTL bounds it): **Layer-I KV
replicates to every node in the cluster, unconditionally.** `Boundary::admits` gates only
whether a node *acts on a Signal*; it never scopes KV propagation. Consequences a contributor
*will* get wrong (it was mis-stated once in the wiki design record and caught by this lint):

- A **capability group** (`join_group`, `gcap/`) organises *who participates* — it never
  scopes *what replicates*. Group-scoped state (e.g. a `wiki/{group}/…` namespace) is
  **namespaced and access-gated, not replication-isolated**: every cluster node holds the
  bytes regardless of membership. *(This invariant is why the `mycelium-wiki` plan moved its
  durable corpus **out** of KV to an external store — a group's wiki is not KV-isolated, so a
  large per-group corpus would flood every node; only its small evaporating proposal queue
  stays in KV. See `docs/plans/mycelium-wiki.md` → Architecture.)*
- Therefore an in-cluster access label (RBAC clearance on a key, an `authorized_callers`
  ACL) is a **served-path gate** — governance + audit (detection-not-prevention), never
  confidentiality. It withholds the *convenient* read path; it cannot un-replicate bytes a
  node already holds.
- The genuine **data-isolation boundary is the cluster/mesh** — peer admission (TLS
  mutual-auth: who you connect to and authenticate). Bytes that must never *reach* a node
  belong in a **separate cluster** (its KV never peers in). This is the domain-level
  self-election of
  [coordinator-free-recursion](../../domain/theory/coordinator-free-recursion.md) — the
  boundary that isolates *data* is one level up from the group.
- For "the bytes may *reach* a node but it must not *read* them" **within** one cluster, the
  answer is **application/envelope payload encryption** — the value is ciphertext before the
  KV write, so the substrate only ever holds opaque bytes and only key-holders decrypt. This
  is **not** WS3 `DataAtRestCipher`: WS3 is **on-disk only** (`mycelium-core/src/persistence.rs`
  — "data in memory is not [protected]"), one cluster-uniform cipher per node, so every node
  still holds the *plaintext in memory* — WS3 is disk-theft defence-in-depth, not a per-page
  or cross-node read boundary.

Worked examples (governance · cluster boundary · payload encryption vs WS3):
`docs/design/wiki-concurrent-edit.md`
§4.3.1–4.3.3.

## Fan-out activation is event-driven

The connection handler publishes the peer list the moment a new peer is inserted (Ping
receipt); waiting for the health monitor's next tick left inbound-only nodes (seeds, tuple
primaries) mute for live sends for up to 2× `health_check_interval`. The health monitor
remains the reconciler/evictor, not the activator.

Three corollaries hardened 2026-07-21 (the cold-start saga —
[full log](../.log/2026-07-21-mailbox-llm-flake.md)); each ships a regression when forgotten:

- **Peer learning is Ping-borne** — only `Ping` carries a full `NodeId`; `Data`/`SignedData`
  carry an id-hash and *cannot* admit or activate a peer. Both activation twins must stay in
  sync: the TCP Ping arm (`connection.rs`) and SWIM's `ApplyEffect::BecameAlive` (`swim.rs`).
  Gates: `test_cold_start_rpc_both_directions_before_first_tick_{swim,no_swim}` (health
  interval cranked so no tick can rescue the handshake).
- **Every Ping carries the peer-exchange sample** — startup pings and ping-backs included. An
  empty-`known_peers` ping breaks cluster *introduction*: a fresh trio whose hub dies pre-tick
  ends mutually unknown and staleness-evicts to total isolation (the failover regression).
- **Without SWIM, the ping-back answers a connection's first Ping, not only a sender new to `peers`**
  (2026-12-15, #1010). `peers` also fills from piggybacked `known_peers`, so "new to `peers`" is not
  "never heard from directly": a bootstrap that heard of its dialer second-hand first sent no
  ping-back, and the dialer lacked its bootstrap until the bootstrap's next health tick (10 s by
  default). Only the ping-back: activation and the state pull stay on a new sender, and under SWIM
  (where `connect_peer` still sends TCP Pings) a known sender's Ping is not answered, or every pin
  reconnect would cost two pulls. One answer per connection, so at most three Pings per connection.
  Gates: `a_ping_from_a_sender_known_only_second_hand_is_answered` (one answer for three Pings, no
  pull), `under_swim_a_known_senders_ping_is_not_answered`; seen on
  `test_individual_consumers_over_random_partial_meshes` (3 in 40 locally, once in CI).
- **Activation caps size by the union** (`known.max(current + 1)`), never the peers map alone —
  the watch is bootstrap-seeded before those peers surface in the map, and map-only sizing let
  an early activation refuse the only *live* member. Gate:
  `became_alive_activates_despite_bootstrap_seeded_watch`.
- Watch publishes are RMW-atomic (`send_if_modified` only) — rule + loom model in
  [lock-free-and-atomics](../concurrency/lock-free-and-atomics.md).
- **A suspect is still probed, and a dead bootstrap peer is re-probed** (#798, 2026-11-16). Under
  SWIM a restarted node starts with an empty table, and a seed (`bootstrap_peers = []`) contacts
  no one: it is found again only when someone probes it. The prober chose among `Alive` members
  only, so one probe that landed while the seed was down made it `Suspect`, the suspicion gossiped
  to every node, nobody contacted the seed again, it never heard the rumour to refute it, and
  `swim_suspicion_timeout_ms` later it was `Dead` everywhere — a permanent partition (the Eve
  fleet's gateway restart: node 1 logging `Ignoring StateRequest from unknown peer` while its
  writes reached no one). The prober now draws from `SwimMembership::probe_candidates` (`Alive`
  and `Suspect`, as SWIM specifies), each probe's gossip carries the prober's `Suspect`/`Dead`
  fact about its target (`gossip_sample_for`), and once a suspicion window (counted in protocol
  periods) it probes one bootstrap peer it holds `Dead` or has not heard of (`run_swim_prober`,
  `mycelium-core/src/swim.rs`). Two limits travel with it (#801's review). **Relays stay `Alive`
  only** (`relay_candidates`): a suspect is a target, never a relay, or a half-dead fleet falsely
  suspects live targets. **A removed member is shut out of SWIM** as of the TCP path: its datagrams
  dropped, never probed, relayed for or rejoined, and a `BecameAlive` for it kept out of `peers`
  (`SwimState::set_removed`, counted in `removed_refused`); the TCP Ping arm skips a removed member
  in `known_peers`, and every `peers` insert re-checks removal after inserting, with a `SeqCst` fence
  between its store and its load on both sides — the store-buffering pattern, see
  [lock-free-and-atomics](../concurrency/lock-free-and-atomics.md#memory-ordering-policy-for-atomics). **Not covered:** a node with no bootstrap
  peers that is in no one's `bootstrap_peers` and was declared `Dead` while down stays partitioned —
  rejoin follows bootstrap edges only. And the fix is on the prober's side: a fleet's *members* must
  run it. Gates: `a_restarted_seed_that_is_suspected_is_probed_and_refutes`,
  `a_restarted_seed_that_is_declared_dead_is_rejoined`,
  `a_dead_bootstrap_peer_that_is_gone_costs_one_ping_a_window_and_stays_dead`,
  `relays_are_alive_members_only`, `a_removed_member_is_never_probed_or_taken_back_into_peers`,
  `the_rumour_reaches_the_suspect_through_a_roster_larger_than_the_sample`.

- **An observer discounts its own late evidence; a suspect's traffic holds it from `Dead`** (identity-and-lifecycle
  §9 O15, #868, 2026-12-07). "X is dead" is the observer's assessment, not X's promise, and `BecameDead` closes the
  writer and the lane that carry the observer's own promises to X. Under CPU starvation a gateway read a live
  provider's ack late, suspected it (two nodes: no relay) and 4 s later declared it `Dead`, so a cancel's lane copies
  were dropped. Now the detector is Lifeguard-style (`mycelium-core/src/swim_health.rs`): a **local health score**
  0–3, settled once a period by the prober (up on a late tick or timeout — more than half a probe timeout past due —
  an ack after its probe timed out, or a self-refutation; down otherwise), multiplies the probe and suspicion timeouts
  by `1 + score`; and a **suspect whose frames are accepted** (stamped by `stamp_alive` on each arm's accept path in
  `handle_connection` — never a refused frame, a duplicate, a `StateResponse` or a removed member's) after the suspicion
  began and within the stretched window is not promoted. The prober measures its own tick **before** promoting, and a
  late round promotes only past `4·T_s` (#936's review: one long stall otherwise promoted on the pre-stall multiplier).
  **Another member's gossiped `Dead`** for a member this node accepted a frame from within its own window is held as
  its own suspicion — the writer and lane are this node's promises, the `Dead` is another's assessment. **Do not** let
  traffic *clear* a suspicion (only the suspect refutes, by incarnation), skip suspecting on a late probe (a node
  starved for good would never detect a dead peer), stretch without the cap (the bound below), or carve a lane out of
  `BecameDead` (M3 stands), or stamp before a frame's refusals. The bound: `4·T_s + P + 8·T_p` from the later of the
  suspicion and the last frame, 18.9 s at the defaults; a node on time detects as before. Gates:
  `a_starved_observer_does_not_declare_a_live_peer_dead_on_its_own_late_evidence`,
  `a_peer_that_is_gone_is_declared_dead_within_the_stated_bound`,
  `traffic_from_a_peer_whose_acks_are_lost_keeps_it_from_dead`,
  `a_long_stall_does_not_promote_in_the_round_that_wakes_from_it`,
  `a_gossiped_death_of_a_peer_this_node_hears_is_its_own_suspicion` (`mycelium-core/src/swim.rs`),
  `a_suspects_frames_are_stamped_as_evidence_of_life`, `a_refused_frame_naming_a_member_stamps_it_not`
  (`src/lib_tests.rs`).

## Anti-entropy is chunked; KV writes are size-gated (2026-07-02)

`StateResponse` is sent as multiple frames under a per-chunk byte budget
(`mycelium-core/src/connection.rs`), so a store larger than one frame can still bootstrap a
late joiner; an individually un-frameable legacy entry is skipped by name. Upstream,
`kv_set`/`kv_set_async` reject writes over `framing::MAX_KV_WRITE_BYTES` outright, and the
per-peer writer drops a `FrameTooLarge` frame *without* tearing down the connection. Gates:
`test_late_joiner_converges_past_frame_sized_store_via_chunked_anti_entropy`,
`test_oversized_value_is_rejected_outright_and_cluster_stays_healthy`. History: analysis
Run 28 Finding 1 (`docs/analysis/ratings.md`).

## Every receive-side drop is repaired by the periodic re-sync, with SWIM or without (2026-12-07, #927)

A frame the receive path drops is not re-sent by anyone: a `SignedData` whose signer's `sys/identity` has not yet
arrived (fail-closed, `mycelium-core/src/connection.rs`), a frame a writer takes during its reconnect backoff
(`mycelium-core/src/writer.rs`), a frame dropped on a full queue, a `StateRequest` ignored from a peer not yet known,
and a `kv_write_local` (`mycelium-core/src/ops.rs`), which is never gossiped at all. Each relies on a later
anti-entropy pull. **That pull is the receiver's own promise:** a writer promises its write once and cannot see
whether a peer refused it; only the receiver can keep itself current, so each node pulls on a resync window
(`health_check_interval_secs × peer_eviction_intervals`, 30 s at the defaults; `run_health_monitor`,
`src/agent/tasks.rs`):

- **Under SWIM**, from every member of its forwarding set once per window. The de-pin keeps a seed in only a few
  forwarding sets (#917), so a responder answers about `k` pulls per window. **And in a tick with no pull due, from one
  member, in turn**: every tick pulls from someone. A pull is queued, not answered. A node that restarts learns its peers
  from their SWIM acks before they have learned that it is back, and a node ignores a `StateRequest` from a peer it does not
  know, so its whole first round is lost; counted as made, it left an empty node without the fleet's state for 30 to 40 s.
  Until 2026-12-26 the shuffle did this by accident, forgetting the pull record of the member it evicted and picked again,
  but not in a fleet of two, nor for a bootstrap peer a node keeps. Gates: `src/late_joiner_tests.rs`, the in-process twin
  of the cluster suite's scenario 05.
- **Without SWIM** (#927; #937's review), from **one** live forwarding member per window, taken in turn (address order,
  `next_in_turn`), plus a newly added member at once (the v1 on-add trigger). Not every member: nothing de-pins the
  bootstrap peers without SWIM, so every node keeps its seed in its set, and a pull from every member made a shared seed
  answer about N full-digest pulls per window (about 99 every 30 s at 100 nodes). One in turn costs the requester one
  pull per window and a responder about N/k **on average**: each node starts its walk at a random member (drawn through
  the replay seam, `first_turn`), then goes in order, so nodes started together do not all reach the lowest address in
  the same window (which would hand a seed that sorts first about N pulls in one window every k). The window restarts only when a request was queued
  (`request_state` returns whether it was); the turn moves on either way.

**The bound is per answered pull, from a member that holds the value.** A queued pull is not an answered one: the
writer can drop it in its backoff or on a closed socket, and the responder skips it inside its per-connection cooldown
or with a reply to the same peer in flight. So a write dropped at a node arrives within about one window plus a tick
**after a pull that is answered, by a forwarding member that holds it**; without SWIM that member comes round once in
`k` windows if only one member holds it. A `kv_write_local` (held only by its writer) reaches only the nodes that
forward to its writer, and through them the rest. What the repair carries arrives by anti-entropy, unsigned
(`Origin::Unknown`): a reader of a security-bearing record verifies it under the
[owner-signed rule](../owner-signed-records.md), not the transport.

**Until #927 the non-SWIM pull ran only on events:** startup, a first ping, a bootstrap peer appearing, a
forwarding-set add. Without SWIM — which `domain_profile = "enforced"` requires, so every federation domain — a frame
dropped after them was lost for good: the federation suite's gateway dropped a provider's `sys/caller-context/{node}`
marker as "unknown signer", the provider re-asserts the marker only when its own store lacks it, and calls through
that gateway failed (#802's rule). **Do not "fix" a drop of this family by asking the writer to re-send**
(re-writing a marker with a fresh stamp each period, say): the writer cannot know who missed it, and the re-write is a
gossip round per node per period. **Cost at the store cap:** a node whose live entries reach `max_store_entries`
refuses new keys, so a bucket holding one stays divergent and is re-sent whole on every pull; that is now once per
window without SWIM too (the cap warning is rate-limited to one per ten seconds **per process**, across every node
the process runs, with the count it swallowed; it names the key and the cap, not the node — the store does not hold
its node's id). Gates: `lib_tests::swim_off_a_frame_dropped_between_settled_peers_is_repaired_by_anti_entropy` (the test
frame filter drops one gossip frame between settled peers; seen failing first on main),
`lib_tests::swim_off_a_signed_write_dropped_for_an_unknown_signer_is_repaired` (#927's own drop, with TLS),
`lib_tests::swim_off_the_periodic_resync_pulls_one_member_per_window_in_turn` (three raw peers count the pulls; seen
failing first with every member pulled per window) and `agent::tasks::reconcile_tests::the_resync_turn_cycles_through_every_member_and_wraps`.
Not built: a sooner trigger, such as a pull when a peer's identity is first accepted.

## Transport bounds: one socket, peer or kind holds a bounded share (2026-10-10, row B)

What a single participant can hold of a node's transport is bounded, and each bound is a named
setting or constant with a counter (`SystemStats`, `docs/operations/metrics.md`):

- **Accept path** — the TLS accept is under `handshake_timeout_ms` (`src/agent/tasks.rs`
  `serve_inbound`), then the read loop gives the first frame's **first byte** the same bound and an
  established connection `inbound_idle_timeout_secs` between frames (`mycelium-core/src/connection.rs`).
  A closed socket returns its `max_connections` permit. `validate()` keeps `inbound_idle_timeout_secs`
  above `writer_idle_timeout_secs` — **do not lower it below the fleet's writer idle**: the reader
  closing a link first costs the writer a new dial, and a frame already on its way is lost.
- **A writer reads its socket, to learn that its peer has gone** (#746, 2026-12-26). A gossip connection carries frames one
  way, and TCP takes a write to a process that has ended, so a writer that only wrote lost its first frame after every
  restart and learned of it at the second. `run_peer_writer` waits on the peer's close beside its queue, and asks the kernel
  (`is_closed_now`) with a frame in hand, since the runtime's own readiness can lag the close. Four rules go with it:
  - **What was written is never sent again**: the process that has gone may have acted on it, and the new one's seen-set is
    empty. A frame that has not left goes on the new connection. That is safe for this node's own straight call, whose only copy
    it is, and for a relayed one, which names the process it is for (next item).
  - **A close is not a failed connect, unless it repeats**: the second connection in a row that ends inside the backoff backs
    off, or a peer that accepts and closes would be dialled per frame. An addressed frame still asks it about once a second.
  - **The backoff holds writes, not frames addressed to the peer** (`framing::addressed_frame`): those dial again after a
    gap that grows from 100 ms to a second. A refused handshake waits two yield ticks of the control lane, or the writer
    would be refused twice past its own node's lane (M1). A failed dial drops the whole queue, so no frame outlives one failure
    after another and reaches the peer long after a copy that flooded.
  - **Nothing is inferred from an inbound frame**: a name on one is not authenticated, and an old connection still delivers
    the old process's frames.
- **A peer that only leaves the forwarding set is retired, not evicted** (`retire_peer_writer`, #990): the shuffle, the
  de-pin and a trimmed fan-out let the writer write what it accepted, within `handshake_timeout_ms`. And a member the
  shuffle draws and picks again keeps its link: with every member already a target, each tick closed a healthy connection
  and opened it again, with whatever call it carried (all of the calls a healthy fleet of three lost, measured).
- **A call in more than one copy names the process it is for** (`mycelium_core::process`; 2026-12-27). No rule at a relay can keep a copy from a
  callee's next process: a relay may be paused with the frame in a queue or a socket, and only the callee knows which process it is. The rules:
  - ***`to = 0` only on a frame that is the only copy of its call***, on every road. An envelope sent again (`CallName::Again`) names its process on
    the straight road too: replies are not signed, so a relay that carried the first copy can make up the refusal that draws the second. Two
    places send one again: `call_until_known`, and the cancel-forward, whose copies are always named.
  - *One name for one nonce.* It is chosen before the call is signed (`ops::name_for_call`) and travels in the envelope; the shard writes it
    on what relays get (`CallName`) and 0 on what the peer's own writer gets. **Never give a relay a copy with `to = 0`**; the shard sends a call that has no
    name straight or not at all.
  - *One check*, in the `Signal` arm of `connection.rs`, before the seen-set, any signature and any handler. A new road for a frame to one
    node needs no check of its own, and must not deliver around this one. The envelope's name is compared with the frame's before
    its signature: a process that does not know the key yet would answer `unknown_signer` and draw the envelope once more.
  - *A refusal is unknown to the caller* (`RpcError::CalleeRestarted`), never "nothing ran": the process it was for may have run it. No door may
    map it to a refusal, and nothing in the library sends the call again by itself. What does send again says why it is safe: `call_until_known` (each copy
    before was answered as not run), the cancel-forward and the tuple space's `replicate` (a repeat changes nothing).
  - *A wrong name costs an answer, never a second run.* An answer to one's own question or waiting call beats the record of the process it
    replaced; of two records the later start counts; a `from` in passing fills an empty place only; an answer nobody asked for changes
    nothing. Under `[tls]` the record is signed by its node (`identity/process`), or one member could cost every call its answer.
  - *Who holds a frame keeps the question going.* A signal nobody waits for is held by the shard until the name is there (`seek_name`); its
    emitter asks once, and that question or its answer may be lost. Look for the name at the top of the shard's loop, not in an arm of its
    `select!`: new frames come first there.
  - *Forwarding stays unconditional for every frame that names a process.* A relay ends one that names none, the third carve-out beside the frame
    at its target and the removed member's. A question or answer about names that is lost has a door of its own, `question`: nobody's work is lost with it.
  - *What waits for a name has its own share of the room* (`parked::NAMELESS_MAX`, `NAMELESS_PER_TARGET`), for anything can name a node that is not there; and an
    answer to a sender that names no process is not held at all, or one socket takes the room of a node's own signals.
  - *A frame draws no question*: a sender that names no process is answered without one, or made-up senders would flood the fleet.
- **A node keeps an eighth of `max_connections` for its members** (`InboundLinks`, `mycelium-core/src/bounds.rs`). An inbound
  connection is classed by what it has carried (`framing::carried`): nothing, calls to this node only, or a member's frames.
  When the last eighth is taken the idlest of the second class is asked to leave, and a caller accepted into it leaves after its first
  call: this side shuts its sending half and reads on
  for a second at most, so a call under way is served; the caller's writer sees a close and dials again. The certificate
  record that opens every connection under TLS, and the `Ping` a writer dials with, say nothing of the class: counted as a
  member's, they would leave no caller to choose. A close after `LIVED` (250 ms) is never a *quick* one, or a caller asked
  twice in a backoff's time would take a node that is there for gone.
- **A node's own call goes straight to its target, in the forwarding set or not** (#1194; `ForwardHint::{Own, Reply}`,
  `src/agent/tasks.rs`). Past about nine nodes a newcomer is in nobody's set until a health tick, and a call left to relays ended with
  them as duplicates, counted by no door. One road: the link, or the flood when none may be opened, never both.
  - **One door decides whom a link may be opened to** (`Calls::may_open`, `outbound::Known`): a gateway client names targets, and a
    request's `sender` is unauthenticated. Every call passes it, whichever route brought the target.
  - **Three doors send replies and must all say so** (`ops::emit_reply`): `rpc::respond`, `bulk_serve`, the gateway's `rpc/respond`.
    Sent as any signal, a reply to a newcomer is lost.
  - **For a member outside the set, what the writer has not written goes to the relays** (`Calls::is_outside`), whether this process
    reached it before or not: a call that finds no link floods, so nothing is concluded from a dial that fails, and `found_gone`
    is never set. Having met it is no reason to wait: one ping-back at the join is a meeting, and then a peer that refused this node
    alone lost it every call for half a minute and more. What is given up was never written, and one task does both. **It names
    its process** (`Calls::may_be_relayed`), or stays for the next dial: the shard names a call on the straight road too where its writer may
    have to give it up (`Calls::may_need_relays`).
  - **In the set the call waits**, as #746 has it: a peer that restarts is there again at the next dial, and no relay reaches it sooner. Except to a host that answers no dial and that
    this process has never reached (`Calls::is_silent_stranger`); a slow TLS handshake is a peer that is there.
  - **A refusal is also what a fleet's start looks like**: a configured node nobody has heard from is out of the set after a health
    tick, and no relay reaches it. Its calls wait (the first call after its start was lost in 13 runs of 13).
  - Test a join at twelve nodes and more: below nine every node is in every set.
- **`busy` is a negative, so it is said only where nothing took the call** (`mycelium_core::busy`). `SignalHandlers::deliver` returns `true` if each
  receiver that bears work was full; a tap's copy is no work. A new place that drops a call for want of room calls `busy::refuse`, **before** anything of it
  has begun. The caller sends again on it, so under `[tls]` it is signed; never map an unsigned word, or a timeout, to it. A later copy of an
  envelope that ends in `busy` says nothing of the copies before (`gateway_caller::Copies`).
  - *It names a frame, never a correlation nonce that a frame merely holds.* A call's frame has its correlation nonce as its own (`busy::correlation_nonce`), and a
    process takes one frame of a nonce: what else comes under it is a duplicate. Before, a relay that knew a call's nonce had the callee sign that the running
    call had not run. **A new way to send a call gives its frame that nonce**, or it is never told `busy`. Believed for `BELIEVED_FOR`, half the
    seen-set's least memory (`seen::AT_LEAST_MS`, a floor under any flood and setting; asserted at compile time).
  - *The seen-set's clock is monotonic and its own* (`seen::now_ms`). Marked with the HLC's last value, which stands still on a quiet node, and judged by the wall clock,
    a nonce was old when it came: a tick or a flood had it forgotten at once, and a second frame of it ran the call again.
  - *Where several servers are each given a call* (`bulk_serve`), one that has no room speaks only when all have read it and none took it.
- **Whether a frame for a backing-off peer floods depends on how the writer's last try ended** (`PeerLink::found_gone`,
  `direct_route_usable!` in `src/agent/tasks.rs`). **One copy either way, never a copy beside the flood.**
  - *The process was gone* — its port refused or reset the dial, it closed the connection, or it cut **one** TLS handshake off
    (a node that is stopping does that once; one that does it twice running is at its connection cap, alive): the frame goes to the writer alone, as while it
    is dialling, and waits for the next dial. No relay reaches a process that is not there. After a restart every node's
    writer is in this state, and flooding left the frame by each to the others: in fleets of four and six the first call to a
    restarted peer was lost 12 times of 12. Flooding *and* keeping a copy is worse: the copy waits out the gap and meets the
    next process after a relay has served the last (17 930 of 49 382 requests ran twice under a node that kept restarting).
  - *It may be alive* — the dial timed out, the handshake was refused with a reason or cut off again, a write stalled: the frame floods, since relays may
    reach it, and the writer gets a `Ping` to redial for (counted `left_to_relays`), or the frame when no relay took it.
  - A peer passes for gone as long as the configuration may take to declare it dead (`WriterTiming::gone_at_most`, from
    `declared_dead_within`): one that is down is removed by then, writer and all, and one that is still a member refuses only
    this node. A fixed five seconds lost the first call after an eight-second outage at four nodes and six, every time.
  - **Test a restart at four nodes and more, and with restarts in quick succession.** With two or three nodes the caller's or
    the one relay's copy always arrives; with one restart no copy waits long enough to meet a second process.
- **Writer idle is time since the writer's last activity** (#867) — the end of its last write or failed connect,
  or the last frame it took: `run_peer_writer` refreshes its idle deadline after every batch's write and every
  failed connect, not only when a batch's first frame is taken. A batch drains the queue for as long as it
  is refilled, so against a slow peer one batch can outlast `writer_idle_timeout_secs`; with the deadline set only
  at its first frame the writer closed a connection it had just written on (the next request found no live writer
  and took the shard; the control lane had to reconnect). **Do not measure idleness from a dequeue alone.** Gate:
  `a_writer_busy_past_its_idle_timeout_is_not_idle_when_its_batch_ends`; a connect slower than the idle timeout
  used to end the writer at once and lose its backoff: `a_connect_that_fails_past_the_idle_timeout_keeps_the_writer_for_its_backoff`
  (`mycelium-core/src/writer.rs`).
- **Progress, not frames** — a frame in flight, either direction, is under `StallGuard`
  (`mycelium-core/src/stall.rs`): no byte for `peer_read_stall_timeout_ms` (60 s) receiving, or for
  `peer_write_stall_timeout_ms` sending, and below `peer_min_rate_bytes_per_sec` (1 KiB/s, reads only,
  per connection — a joiner needs senders × floor of link) after the read stall window. **Do not bound
  a whole frame by a fixed time** — a frame is up to 10 MB, and #602's review found the first version
  cutting a slow but healthy link mid-frame on every attempt. The write bound must outlast a `flush`
  receiver's apply of a chunk, measured when it took one fsync per entry: **760 s** for the worst chunk a sender can build (~145 000 tombstones; 2.5 s under `async`; 2026-10-11, debug build, `worst_case_chunk_apply_with_an_fsync_wal`) — the default is 1.5 × that. Since identity-and-lifecycle §9 O11 a `flush` receiver batches those syncs, so the default is stale-high and to be re-measured in its own change.
- **Connection slots: the residual** — the accept path is bounded against *silent and slow* connections;
  a connection that **keeps talking** keeps its slot, so an attacker can hold the slots it got from free
  permits. Mitigations: mTLS (a non-member fails the handshake within `handshake_timeout_ms`) and the
  opt-in `max_connections_per_source` (exact IPs; an IPv6 /64 is not covered). Preemption was built in
  review rounds 3–4 and removed in round 5 (the maintainer's decision, 2026-10-11): each round found it
  could displace honest peers or be starved.
- **Outbound writer** — connect + TLS under `handshake_timeout_ms`, each batch of writes and its flush
  under the progress bound, and shutdown/eviction interrupt both (`mycelium-core/src/writer.rs`). They
  were polled only between frames, so a peer that accepts and never reads parked the task.
- **A dial that connects to itself is never a connection** (#895, 2026-12-06). On Linux a connect to a closed port on
  this host can return a socket joined to itself (the ephemeral source port equals the destination port: TCP
  simultaneous open). Kept, it holds the down peer's `ip:port` and the peer's restart fails `AddrInUse` whatever its
  `SO_REUSEADDR`. A node promises only about its own sockets, and both addresses belong to the socket in hand, so the
  check (`mycelium_core::self_connect::check(socket)`, which compares `local_addr` with `peer_addr`) needs nothing from
  the peer or the kernel: every dial that owns its socket passes it through `check` after the connect and before a byte
  is written, and `check` closes a self-connected socket with a reset (zero linger: a plain close leaves it in
  `CLOSING`/`TIME_WAIT`, still holding the port against a bind without its own reuse) — the peer writer and control lane
  (a connect failure, the reconnect backoff, `outbound_self_connects_refused`), the effects HTTP destination
  (`Failed`) and the activation egress proxy's `CONNECT` upstream (`502 self_connect`). The `reqwest` clients do not
  see their sockets; a self-connect there reads back its own request, which no HTTP or TLS client accepts, so it does
  not hang and is not pooled — but hyper closes the errored connection with a plain FIN, so the port is held for the
  request **plus `TIME_WAIT`** (about 60 s). The egress proxy's plain-HTTP forward is such a client: the same event
  answers `502 upstream_failed` there, not `self_connect`. A new outbound dial that owns its socket runs `check`.
  The guard is not the remedy for a down peer's port: a legitimate connection can still draw that port as its
  ephemeral source, and two writers can cross-connect. Keeping peer ports out of the ephemeral range is (#904).
- **A writer counts every frame it accepted and did not write, by what is known of it** (#867's enumeration,
  2026-12-02). An ack names its rung, and a timeout is unknown, never a negative: a frame that **never left** — taken
  during the reconnect backoff, held through a failed connect or a connect timeout, oversize, or queued (or in hand
  before any write) when the writer stops — is in `dropped_frames` and the entry's `dropped`, and the ones lost as
  it stops (eviction: SWIM, de-pin, shuffle, reconcile, staleness, C5; node shutdown; idle; a lost spawn race) also
  in `frames_dropped_on_evict`. A batch whose write failed (an I/O error, the write stall) or was interrupted may
  have partly arrived: it is **`frames_fate_unknown`** (node and entry), never `dropped_frames`. A control lane
  counts all of these once, in its own `dropped`. Three rules keep the counts whole: **the queue is closed before
  it is counted** (a frame sent in the instant of the stop is refused, not accepted and lost; `recv` after the
  close also takes a frame a sender held a permit for); **a stopping writer is never handed out** (the claim
  replaces an entry whose queue is closed, so a sender's one retry after `Closed` reaches a new writer); and **a
  writer that loses its spawn race is told to stop, not aborted** (an abort drops what callers queued on its pending
  channel uncounted). The idle exit counts what raced in rather than draining it: a drain would either keep the
  stopping writer in the map (a retry finds the same closed queue) or open a second connection beside it (the
  drained frames could arrive after later ones). Gates: the `#867's enumeration` tests in
  `mycelium-core/src/writer.rs`, one per row.
- **Anti-entropy replies** — at most one per peer in flight: a `ReplySlot` (`mycelium-core/src/bounds.rs`)
  is held by every frame of a reply via `Bytes::from_owner` and released when the last is written or
  dropped. The per-connection cooldown alone was reset by a reconnect. The reply is the whole divergent
  dump, held for up to `peer_write_stall_timeout_ms` (or indefinitely by a peer reading a byte per window —
  there is no write rate floor), so the memory at stake is up to `max_peers` × the divergent store.
- **Admission fill** — `SignalHandlers::fill_ratio` is the **least** full open **work-bearing**
  subscriber (handlers, `rpc_rx`, the serve stream), not the most: one stalled subscriber loses its own
  signals (`signal_handler_drops`) instead of holding its kind at 1.0 for every subscriber. SSE streams
  register as **taps** (`register_tap`) and never count, so a fast observer cannot hide a saturated
  worker. Do not put the MAX back — load-shed is for a kind whose *every* worker is full.
- **Consensus messages are never shed** (2026-12-02, stacked on #873) — `signal::never_shed`, the four
  `signal_kind::CONSENSUS_KINDS` exactly, checked at **both** shed sites: the receiver's admission in `connection.rs`
  and `ops::deliver_locally` (which every `emit_signal*` variant goes through). An electorate is fixed, so a shed moves
  no work and costs the proposer a ballot. Full queues still drop them (counted): on defaults an overloaded acceptor
  fills its 512/256-deep listener queue and drops there (`handler_full`). `abstain_when_opaque` is opt-in (off by
  default), needs this node's own `sys/load` marks (an opacity governor or requirement watcher running) and is silent
  to the proposer (only the local `abstained` counter rises) — not a general way out. `consensus_signal_drops.*.shed_*`
  are structurally 0 from here on. The shed sites are found by `grep -rn "fill_ratio(\|SHED_STREAM\|fastrand::f32\|rng_f32("`; a
  new one must consult `never_shed`.
- **Every signal loss is counted, by door** (consensus drop counters, 2026-12-02) — `SignalDrops` in
  `mycelium-core/src/signal.rs`: `shed_inbound` (the receiver's shed in `connection.rs`, which runs **after**
  the seen-set mark, so a relayed copy of a shed signal is a duplicate and nothing re-delivers it),
  `shed_local` (`ops::deliver_locally`), `forward_full` and `forward_closed` (`connection::relay_signal`; the
  second since #953, which found the stopped-shard arm only logging), `handler_full`,
  `outbound_unqueued` (`emit_signal*`). Totals for every kind; a per-door tally only for kinds an upper layer
  registers with `watch_drops` (the agent registers the four `consensus.*` kinds, always — a node without the
  `consensus` feature still relays them), so the table is bounded by the node's own code. Counting is the
  whole change: no shed, relay or queue decision reads it. A new door that drops a signal adds its count.
  Past the reader, a relay's copy is lost where the shard hands it to a writer, counted in `dropped_frames`
  (`run_gossip_shard`'s `send_to_peer!`: a full writer, no writer, a respawned writer closed at once — the last two
  since #953) or by the writer itself (#867). **Two exceptions remain uncounted:** (a) a flood frame on a node whose
  forwarding set is empty (`targets.is_empty()`; an Individual one is counted in `individual_flood_fallbacks`), and
  (b) frames still queued in a shard when its task exits — on shutdown, or a panic (a dead shard, read in
  `dead_shards`; `CountedRx`'s drop releases their outbound count, counting no loss). A shard closed, or no writer,
  **because the node is stopping** is deliberately not counted (`GossipTxs::mark_stopping`, set before the shutdown
  signal, read by the reader doors and `dispatch_encoded_try_send`; the shard worker reads the node's stop signal itself; #953's review): a clean shutdown raises none of #953's doors, though a peer writer still counts the frames it holds when it stops (#867). A signal arriving at TTL ≤ 1 is not relayed:
  `SignalHandlers::relays_hops_spent` (#953) — not a loss for a Cluster or Group signal other routes cover, possibly
  the only copy of an Individual frame addressed elsewhere. **The budget bounds the chain of first arrivals, not the
  graph's distance** (2026-12-15): a node relays only its first copy (the seen-set drops the rest before the forward),
  so even in a full mesh a member whose direct copy is late, behind a busy writer queue, can first hear a frame through
  a chain of `default_ttl` links, admit it, relay it to no one, and drop the direct copy that had budget left. That
  chain visits distinct nodes (at most `n − 1` links), so a budget of `n` rules it out. The full-mesh vote-cost test
  sets that budget (`src/consensus_vote_cost_tests.rs`, `Mesh::start`). **A later copy carrying more hops than the
  first was passed on with is counted** (RG5 step 1, 2026-12-17; detection only, no forward changes):
  `ShardedSeen::mark_signal` records the first copy's clamped budget in the nonce's own seen-set entry (so the tick and
  the emergency trim evict it with the nonce), and one retry-safe `compute` raises a per-nonce flag the first time a
  later copy beats it — `SignalHandlers::later_copies_more_hops`, with the spent-first share (the case above)
  `later_copies_more_hops_spent_first`. A local emit's mark and a frame addressed to this node record no budget, so
  neither is counted. The doors were enumerated with
  `grep -n "ChanVerdict::\|continue;\|let _ = .*send" mycelium-core/src/connection.rs src/agent/tasks.rs`.
- **Sender log** — at most `SIGNAL_LOG_MAX_KINDS` (4096) sender-chosen kinds, each keeping one entry per
  sender up to `SIGNAL_LOG_MAX_SENDERS_PER_KIND` (1024). At either bound the least recently seen go, an
  eighth per pass, one evictor at a time — never a kind with a local **worker** (an SSE tap is not one) or
  one queried within the window (pins lapse). Eviction, trim and recording act on a kind under its log
  lock, removing a log only if it is still the table's. **`sys/quorum/` evidence is written only for a
  kind with a local worker or a live query pin** (the `*_persistent` reads pin), at most 1024 senders'
  keys per kind within the quorum window (a past-the-cap sender is skipped and counted; a slot frees once
  its evidence ages out) and 4096 writes a second overall. It is written wherever a signal is **delivered** —
  received (`connection.rs`, the `Signal` arm) or emitted and delivered here (`ops::deliver_here`, every emitter;
  ER38, R10-10) — never by a relay.
- **Serve loops end** — `RpcRequestRx::recv` selects on shutdown (its sender lives in the handler table
  the receiver's own `Arc<TaskCtx>` keeps alive, so the channel never closed); a stopped, dropped agent
  frees its `TaskCtx` (`a_stopped_agent_frees_its_task_context`).

The deadlines are real-socket timers outside the replay kernel, admitted in
`docs/design/replay-nondeterminism-inventory.md` §2.4. What is **not** bounded: connection slots held by
a peer that keeps talking (above), and `sys/quorum/` keys already written, which nothing collects (no
worse than any KV key a peer may write). Gates: `src/resource_bounds_tests.rs`,
`mycelium-core/src/signal.rs` `bound_tests`, `writer.rs` `a_peer_that_never_reads_*`.

## Register for a reply before emitting the request (2026-10-19)

A requester registers its claim on the reply **before** it emits the request: `rpc::PendingReply::register`, then
`emit_signal`, then `wait` (`src/agent/rpc.rs` `rpc_call_framed`; `src/agent/bulk.rs` `bulk_call_ctx`). The
registration is removed when the guard drops, so a cancelled call leaves nothing in `rpc_pending`. Never reorder
these on the reasoning that the caller "registers before its first yield". That holds on one thread only.
`emit_signal` hands a self-addressed request to the local provider's channel synchronously, so on a multi-threaded
runtime the provider's serve task can answer from another worker before the emit returns. A reply that finds no
registration is not claimed: it falls through to the local fan-out (`deliver_locally`, so a `signal_handlers`
subscriber to the result kind still sees it), but nothing stores it for a registration made later, so the caller then
waits out its timeout although the handler ran. This was the #642 `/mcp` door-test flake (four CI failures — at
`098f6f3c`, `518283e4`, `2c960486` (main run 39168422948) and #646's run 39181781180 — each `to_self=true`, the
handler run). The same rule holds wherever a reply is collected from a channel: `MeshHandle::request` and consensus's
`vote_rx` / `nack_rx` already register first, and a SWIM probe's `pending` entry is a guard too
(`mycelium-core/src/swim.rs` `PendingProbe`). A guard owns its entry and only its entry: `register` draws a nonce no
live call holds (re-drawing on a collision, never overwriting), and `Drop` removes the entry only if it still carries
the guard's registration id, so a guard whose reply was already claimed cannot remove a later call's entry under the
same nonce. Every local emitter runs the reply interceptor — `emit_signal`, `emit_signal_ordered` and, since #647,
`emit_signal_async` — so a co-located reply is claimed whichever emitter sends it. Gates (`src/agent/rpc.rs`,
`src/agent/bulk.rs`, `mycelium-core/src/swim.rs` tests): `a_reply_sent_before_the_caller_waits_still_reaches_it`
and `a_bulk_reply_sent_before_the_caller_waits_still_reaches_it` (a hook holds the caller after its emit until the
provider has answered), `test_rpc_timeout` and `a_cancelled_call_leaves_nothing_registered` (removal on timeout and
on cancellation), `a_registration_removes_only_its_own_entry` (a forced collision),
`a_reply_emitted_by_the_awaiting_emitter_reaches_a_caller_on_this_node`, and
`a_probe_dropped_mid_flight_leaves_nothing_pending`.

## A call sent again has the id of its first copy (2027-01-02)

Under `[tls]` a node's own call goes unsigned on its own connection, where the certificate shows the sender, and signed by any other road
(`gateway_caller::OwnCall`). Both forms carry one time and one id, and the provider admits those once per sender (`ReplayWindows::once`). **The refusal that
makes a caller send again is not proven**: answers are unsigned, and a relay can make one up after the call has run. So never let a copy go out under a new
id, and never send a form that the provider cannot hold against the first. The window compares frames, too: two receivers of a kind that read one frame both
have the call.

What decides is how the call came, not what it says: `Signal::straight` is set by the connection, and by the node's own call path for a call to itself. A signal
that `mesh().emit` sends is never `straight` on its own node, since its bytes can be somebody else's (a hosted component's). Tests: `src/own_connection_tests.rs`.

## A standing watch subscribes before its snapshot, and wakes from the clock read it judged at (2026-12-15)

Two orderings for every loop that publishes a view of the KV and re-reads it on a change or at a freshness boundary
(`watch_capabilities`, `watch_requirement`, `watch_wiring`, `watch_demand` in `src/agent/capability_handle.rs`;
`run_consolidated_opacity_watcher` in `src/agent/capability_ops.rs`; an emergent group's `requires` loop in
`src/agent/emergent_groups.rs`; `watch_mesh_states` in `src/agent/state_machine.rs`):

- **Subscribe, then take the snapshot.** A prefix subscription is a fresh `watch` channel
  (`mycelium_core::ops::kv_subscribe_prefix_with_predicate`, `store::subscribe_prefix_watch`), so a write between a
  snapshot and a later subscription fires nothing, and the view misses it until the entry's next write. Subscribed
  first, such a write is in the snapshot or fires `changed()`, or both — an extra re-read, never a miss. The same rule
  as registering for a reply before emitting the request, above.
- **Compute the next wake from a clock read at or before the judgement**, never a later one. Freshness is judged at
  read (`kv.expiry`), so a loop sleeps until `next_freshness_change_ms`. A boundary computed from a later instant can
  read an entry the view judged fresh as stale already — "never changes" — and arm no wake; one computed from an
  earlier instant is at worst in the past, which costs one wake at the 10 ms floor. This applies to the initial
  judgement too, which is taken before the loop's task is spawned. A loop with nothing to judge reads no clock (the
  group loop with no `requires`, #734's replay hazard).

Gates: `src/agent/watch_expiry_tests.rs` — `…however_late_it_computes_the_wake`,
`the_first_wake_comes_from_the_initial_judgement_however_late_it_computes_it` (the test-only `TEST_JUDGE_LAG_MS` lag
between judging and computing the wake), and `a_watch_hears_a_provider_advertised_just_after_its_initial_snapshot`,
`a_group_member_hears_a_provider_advertised_just_after_it_first_judged_its_requirement`,
`watch_mesh_states_hears_a_state_written_just_after_its_initial_scan` (`TEST_AFTER_SNAPSHOT` writes in the gap).

## A handle withdraws only its own registration of a name (2026-11-28, ER10)

Several handles on one node can register one name, and each writes the same key (`cap/{self}/…`, `req/{self}/…`,
`svc/{kind}/{self}`, `cap-group/{g}`, `tools/{name}/{self}`). **The key carries the newest live registration's value;
a withdrawn registration writes only what it leaves** — nothing under a newer one, the older one's value when it held
the key, a tombstone only as the last. The table is `CoreCtx::soft_state_holders`
(`mycelium_core::kv_persist::Registrations`, through `HeldKey`; lock-order row 83), and every soft-state writer that
tombstones on exit goes through it: a new caller of `run_kv_persist_task` does so for free, and a key written once
uses `HeldKey::register_written` and holds the `HeldKey` in its task. The update is stamped **under** the table's
lock, so the stamps' order is the decisions' order and last-writer-wins at every reader agrees with it; the apply,
signing and send run after. Registration happens when the task's future is built, not when it first runs, and a
`HeldKey` dropped without `withdraw` withdraws in `Drop`. A serving loop for the name (an MCP tool's) serves only
while it `holds()`. Node-local and above Layer I — `apply_and_notify` learns nothing (detection, not prevention), and
another member's write to the key is not looked at. A prompt skill's backend follows the same rule
(`TaskCtx::llm_skill_holders`) instead of comparing `Arc`s, which could not tell two registrations of one backend
object apart (R10-03).

## Shutdown retracts through the sweep, not through the tasks (2026-10-16)

A soft-state task tombstones its key when it exits, and it exits on the shutdown signal — which
`shutdown_with_timeout` (`src/agent/lifecycle.rs`) sends *after* `flush_outbound_before_shutdown`, and on which the
writers also stop. A tombstone built after the signal is not delivered. So **every family a node keeps alive under
its own id is tombstoned by the sweep, before the flush**: `cap/{self}/`, `req/{self}/`, `sys/load/{self}/…`,
`cap/{self}/locality/self`, and `svc/`, `tools/`, `gcap/` keys ending `/{self}`. A new soft-state family (a new
caller of `run_kv_persist_task`, or a task that tombstones on exit) adds itself to the sweep, or a peer keeps routing
to a stopped node until the entry's TTL. Excluded on purpose: `cap-group/{name}` (the fleet's, not its
definer's: `run_kv_persist_task_kept`, where only the handle's `KeptKey`, dropped before the gate closes, withdraws), `grp/` membership, and `sys/health/{self}` (a self-report, not routing state). **And the tasks are stopped first:**
shutdown closes `CoreCtx::soft_state_gate` before it sweeps, and every re-assert of a swept family writes through
`soft_state_gate.write(..)`, so no tick between the sweep and the signal can write a swept key live again. A new
periodic writer of a swept family goes through the gate too. (Without it, #627's review measured 20/20 shutdowns
undone at a 5 ms refresh.) **And the flush waits for the wire, not for empty queues** (2026-10-19). A frame a shard worker or a writer has
dequeued is in no queue, so a flush that reads queue emptiness can end with the sweep's last tombstone in a writer's
write or connect, or between a shard worker and a writer. The node counts every outbound frame
(`mycelium-core/src/outbound.rs`, `Unsent`). The count is raised before the enqueue (`GossipTxs` / `WriterTx`, whose
raw senders are not exposed). A shard worker raises it per hand-off before releasing its own copy. A writer lowers it
only after its socket flush, or when the frame is dropped by any path (`Held` and `CountedRx` release on drop, abort
included). `flush_outbound_before_shutdown` waits, bounded at 250 ms, for zero. **Rule:** a new consumer of either
queue keeps the `Held` until it has handed the frame on, and a new way of dropping a frame must release it. A leak does
not lose frames, but it makes every later shutdown wait its whole bound. An over-release saturates at zero and is
counted (`Unsent::underflows`), never wraps. Do not go back to reading queue capacity, and
do not deliver after the signal: nothing awaits the writers. Gate: `soft_state_with_a_live_handle_at_shutdown_is_retracted_at_the_peers`, `a_fast_reassert_does_not_undo_the_shutdown_sweep`,
`a_capability_retracted_at_shutdown_reaches_the_peers`, `a_frame_a_writer_holds_at_shutdown_still_reaches_the_peer`,
`a_frame_a_writer_holds_at_shutdown_is_written_before_shutdown_returns`, `a_frame_in_a_slow_connect_at_shutdown_still_reaches_the_peer`,
`a_frame_a_shard_worker_holds_at_shutdown_still_reaches_the_peer`, `frames_dropped_to_a_dead_peer_do_not_hold_shutdown`, `an_undeliverable_frame_holds_shutdown_only_for_the_bound`, `a_busy_pair_returns_its_outbound_count_to_zero` (a strict
CI step, by name)
([log](../.log/2026-10-16-shutdown-sweep-live-handles.md), [log](../.log/2026-10-19-shutdown-writer-in-hand.md)).

## `subscribe_log_group` is single-active — do NOT turn it into a load-balanced work queue (#149)

Two different patterns keep getting conflated because the word "consumer group" (and the S11
"task auction" framing) implies work-sharing. They are distinct, and the substrate has a
**separate correct primitive for each**:

- **Exact-once *ordered log consumption*** → `subscribe_log_group` / the gateway
  `/gateway/overlay/log/group/subscribe`. Contract: **at most one active consumer at a time**,
  failover on death. Achieved (`src/agent/http/overlay.rs`; gate: overlay S11) by a **leased consensus
  claim with converged-holder confirmation**: before 2.30.0 `cluster_propose` committed **optimistically
  against a node's *local* committed view** (`src/consensus.rs`), so two near-simultaneous proposers could
  both commit. The prepare phase (2.30.0, `ConsensusMsg::Prepare`) closes that when the two quorums
  intersect; they need not when the roster changes under a slot (guide 04 § *Changing an electorate*), so
  the return is still **not** trustworthy for mutual exclusion on its own. Commit-keys are
  LWW-by-HLC, so the *converged* holder is deterministic: after committing, read the converged
  committed holder (`live_committed_value`) and only that consumer (`{node}:{nonce}`, so two at one node are two) consumes; losers stand by **without
  releasing** (a tombstone would clear the winner's claim). The winner drains a **private** offset
  (exact-once by construction) and renews the lease → a standby takes over on death. The position is the
  last entry's **`(hlc, key)`** — an HLC-only offset skipped a same-HLC sibling for ever — and it is
  **recorded as the stream hands the entry on**, not when it is queued (post-360 row E,
  `mycelium-core/src/log_cursor.rs`; `clog/{stream}/{group}/cursor` beside the legacy `…/offset`).
  **Reusable lesson:** a consensus-backed lock is not mutually exclusive on the *propose return* —
  confirm via the converged committed value. The `mycelium-core` library
  `KvHandle::subscribe_log_group` is the **best-effort** version (LWW claim, no consensus — can
  double-deliver under contention; documented as such). **Its limit:** one persisted position skips an
  entry that replicates after the position has passed it — a same-stamp sibling with a lower key, or a
  lower stamp ([what-is-proven](../../../operations/what-is-proven.md#log-group-skips-a-late-row), ER8 D10c).
- **Every-entry-once *live* consumption** → `subscribe_log` / `GET /gateway/overlay/log/subscribe`. Contract
  (engineering review ER8, D10): every live entry at or after `since` once per subscription; the backlog and
  each batch in `(hlc, key)` order; a late entry delivered when it arrives, so across batches **arrival
  order** — a stamp can go down. `since` is a floor, not a resume token. Built on
  `mycelium-core/src/log_cursor.rs` `LiveCursor`, a task-local set of delivered key suffixes (forgotten
  when the entry is no longer live), **not** a position: any position, `hlc + 1` or `(hlc, key)`, skips what
  arrives late and sorts before it. Both loops `select!` on `tx.closed()`, the prefix watcher and node
  shutdown — no timer — so a dropped receiver or a disconnected client ends the task at once, not at the
  next write. **Do not** "optimise" the set into a position, or deliver from write notifications (the prefix
  watcher carries a counter, not keys).
- **Load-balanced exactly-once *work distribution*** (each item claimed by exactly one of many
  competing workers) → the **`mycelium-tuple-space`** companion (O(1) FIFO `take`, single-owner
  claim). `examples/fluid_pipeline` is the worked demo.

**The trap (do not re-attempt):** making the log-group *load-balance* by handing entries off
between consumers per-item. It cannot work with a single advancing offset. A **bare LWW offset**
lets a peer read stale and re-drain (double-delivery); a **consensus offset** can't be
re-advanced (a second `cluster_propose` to the same slot returns `Superseded`, not a new value)
and per-item consensus floods the engine (starves other consensus users — it broke overlay S12).
Competitive per-item consumption is the *tuple-space's* job, by design; don't rebuild it on a
log. History: #149 (the full got-10 → got-1 → got-10 dead-end is on the issue).

## Distributed locks — the same converged-holder discipline, and the HLC fencing token (#164–#166)

`ConsensusHandle::distributed_lock` (and its ergonomic layer `LockService`,
`agent.consensus().locks()` — blocking `lock`, scoped `with_lock`) was the reusable lesson
above **failing in shipping code**, found live #164 (probes, not review): (a) it returned on the
*local* optimistic commit → **no mutual exclusion** (two racers both got a guard, `winners == 2`);
(b) `do_release` tombstoned the plain `lock/{name}` key while the authoritative lock lives at
`consensus/committed/lock/{name}` → release was a **no-op** and the lock was permanently
unreleasable. Fixed #165 with the identical discipline: acquire confirms the converged committed
value before returning; release clears the **authoritative** slot + lease, guarded on the exact
committed value (`{holder}:{nonce}`) so a stale guard never clears a live holder's claim. The
`ttl` is now a real consensus **lease** (`committed_lease_secs`), not a decorative JSON field.

**The fencing token must be the commit HLC, not the ballot (#166).** A fencing token must be
**monotonic** across successive holders (Kleppmann). The consensus *ballot* is not: it is
per-node-local and gossip-lagged, so a later holder can commit at a *lower* ballot — the
`distributed_lock` example showed it regressing (a legitimate write wrongly fenced). `LockGuard::token`
is therefore the winning commit's **HLC** (`live_decision`) — strictly increasing across
holders, because each holder causally observes the prior release. The gateway returns it as a
**decimal string** (the HLC exceeds JS `MAX_SAFE_INTEGER`; the TS SDK already expected a string,
Python parses it to `int`). **Reusable lesson:** when you need a monotonic token out of consensus,
reach for the HLC of the commit, never the ballot. Gates: `distributed_lock_grants_single_holder_under_race`,
`distributed_lock_release_frees_for_reacquire`, `distributed_lock_stale_release_does_not_clobber`
(`src/agent/overlay_consistent.rs`), `fencing_token_is_monotonic_across_acquisitions`
(`src/agent/lock_service.rs`).
The runnable demo is `examples/distributed_lock.rs`.

**A lock acquire that did not commit is read against the slot (#1116).** A proposer can lose every ballot and still
have its value decided: once it has accepted its own envelope, a rival's phase 1 must carry that acceptance and commits
it under the rival's ballot, keeping the original proposer and value. So a door that hands out a releasable handle
cannot read `Timeout` (or `Superseded`, `AlreadyDecided`) as "not mine" — the slot may name it, with nobody holding the
guard, until the lease ends. `Acquiring::guard_after_refusal` (`src/agent/consensus_handle.rs`, used by `distributed_lock`
and the gateway's lock route) grants only on **local evidence first**: this node's own acceptor memory accepted this
acquire's envelope (the proposer notes the claimed envelope's token for a door's `OwnClaimWatch`, `src/consensus.rs`).
Only then is the slot read, polled for up to a second and stopping at a live decision that is not this acquire's, and
the live decision must carry this node, this acquire's `{holder}:{nonce}` and that token. The nonce keeps an earlier
acquire's lease from the same node from counting. It is **not a secret** (the value travels inline in the proposal), and
`consensus/life/` records are unsigned, so the record alone proves nothing (review round 1 of #1123; the residual is in
[owner-signed-records](../owner-signed-records.md)). Doors whose
value has no per-call identity (`elect_leader`, the log-group claim) re-propose the same value and renew instead; they
are not stranded. Gates: `an_acquire_whose_own_envelope_a_rival_committed_is_acquired`,
`an_earlier_acquires_lease_from_this_node_is_not_this_acquires` (`src/agent/lock_lifecycle_api_tests.rs`),
`the_lock_route_grants_a_lock_whose_own_envelope_a_rival_committed` (`src/agent/http/http_tests.rs`). The
interleaving is built with `hold_proposals` and `TEST_REFUSE_OWN_CLAIMS` (`src/consensus.rs`), not by load.

**A deadline comes from the envelope that was decided, never from the call that heard of it (#882).** A later proposal of
one value can commit an earlier one's envelope: phase 1 must carry it, and its window comes with it. A holder that counts
from its own call outlives the lease every reader judges by. `lease_deadline` (`src/consensus.rs`; a group's consumer waits for its two ends as two bounds, so that it replays) is the one rule, for a
lock's guard (`Acquiring::deadline`), a `Leadership` and the log-group consumer's claim (#1201). It reads the monotonic clock
before the wall clock. The elect route answers a duration counted from the request's arrival, so a client that adds it to the moment it
sent the request is early by the network's delay, and never late.

**A decision that stood before a proposal began is no answer to it (#882).** A renewal that was not decided finds its own
earlier term live. `ConsensusEngine::settle` leaves that decision out (`Ending::stood`) and answers `Timeout`. Gates:
`a_later_trys_guard_never_outlives_the_lease_that_was_decided`, `a_leader_whose_renewal_was_not_decided_is_told`.

## Persistence: the store is never behind the WAL, and a snapshot never discards a WAL record

Three durability invariants, written down after an external review (2026-09-05) reproduced three
P1 defects with deterministic probes — each had shipped in every tagged release with persistence
(`mycelium-core/src/persistence.rs` module doc is canon; gates in its `durability_tests`).

**1. Apply, then persist.** Every write site (`ops.rs` `kv_set*`/`kv_delete*`, `connection.rs`
gossip receive + anti-entropy + quorum evidence, `mailbox.rs`, gateway `kv_write`, the agent state machine's `write_owned_kv` — a grant's request; its `consumed` marker, the doors' `used/{door}` markers and a revocation's records go **persist → apply → gossip** through `kv_set_requiring_sync` under `contracts-receipts.md` §2.2's exception since the external review of 2026-10-31 (R3) —
and consensus's acceptor and decision writes in `src/consensus.rs`) calls
`apply_and_notify` *before* `WalHandle::append*`. Pre-fix the async paths awaited the Flush-mode
ack first, and the writer runs its threshold snapshot **in the same poll as the ack, with no yield**
— so the store scan lacked the acknowledged write and step 4 (WAL truncation) erased its only
copy. Do not "restore" WAL-first ordering for a durability-before-visibility feel: the sync path
never had it, and the snapshot is taken from the store.
**A refused apply stops the climb** (engineering review ER43, 2026-11-30). The live-entry cap can refuse a new
live key (`LocalApplication::Refused`); an own-write verb that applies first reads that answer and then neither
appends nor gossips (`ops.rs` `kv_set_reporting`/`kv_set_async`/`kv_set_with_receipt`/`kv_write_local`, gateway
`kv_write`, the state machine's `write_own`/`write_owned_kv`, `HeldKey::register_written`), the inbound path
(`connection::apply_inbound_then_append`) appends nothing the store refused, and the persist-first
`kv_set_requiring_sync` **holds a live-entry slot** (`store::reserve_slot`, `KvStore::reserved_slots`) from before its
WAL sync to its apply — every new-key apply takes its slot by the same atomic read-modify-write, so the record synced is
the one applied and a racing new key is the one refused (ER43's review, S1: a check-then-sync let a racing write take
the slot, and replay under the cap then kept the refused record and lost the acknowledged one). The receipt verbs answer
`ReceiptError::StoreFull`, the gateway `507 store_full`. **Replay applies no cap** (`store::apply_and_notify_uncapped`,
review round 2): an apply and its WAL append are not atomic across tasks, so a tombstone's record can land after the
record of the new key that took its slot, and replay under the cap in WAL order lost that acknowledged key. The cap is
a runtime admission rule; replay restores what the store applied (LWW per key commutes). Trade-offs, by design: a value
a substrate writer below appended though refused loads at restart (its peers hold it anyway), and a cap lowered between
runs is loaded over, new keys refused until the store falls below it. The cap can be exceeded by the overwrites in
flight whose key is deleted before their apply (`reserve_slot`'s doc). The fire-and-forget substrate writers that answer nothing
(mailbox, overlay, capability, opacity, consensus, emergent groups) are not yet held to it. The connection reader's
quorum evidence write is, since §9 O11's PR 2 (2026-12-10): evidence the store refuses at the cap is neither appended
nor gossiped (`quorum_evidence_the_store_refuses_at_its_cap_is_not_appended_or_gossiped`, `src/lib_tests.rs`).
**The apply-then-append window** (stated in #602's round 5, not changed): both the anti-entropy and the
inbound `Data` paths apply a record to the store and then hand it to the WAL, so between the two the
store holds a record its WAL does not yet — the window invariant 1 accepts; a crash inside it loses the
record from disk and anti-entropy re-sends it. Group-committing anti-entropy was tried in round 3 and
removed in round 5. **That was caller-side batching** — the path collected applied records and appended them
together, so each sat applied and un-enqueued for as long as its batch took to collect: it widened this window.
The writer's group commit (identity-and-lifecycle §9 O11, PR 1, 2026-11-21; invariant 6 below) is **behind the
channel**: the callers still apply and enqueue one record at a time, and `begin_inbound`'s window still closes at
the enqueue, so it does not. A row that proposes batching again says which side of the channel it is on.
What the window must not do is make a **replica-sync** answer claim the record (external review 2026-10-31, F3;
row R8, #720): all three inbound sites (`Data`, `SignedData`, the anti-entropy entry) now go through
`connection::apply_inbound_then_append`, which counts the record in flight from before the apply until it is on
the WAL's channel (`WalHandle::begin_inbound` / `append_inbound`), and `replica_sync::answer` declines while the
count is non-zero — loading it **before** `dropped_appends`, because an abandoned window counts its drop and then
releases the count. Enqueue is enough because the answer's `sync()` rides the same channel behind the record. The
window itself, and invariant 1, are unchanged.
**The reader does not wait for a received record's sync** (identity-and-lifecycle §9 O11, PR 2, 2026-12-10; the
maintainer's decision 3 of 2026-11-21; deprecations §207). Under `flush` the reader used to await each inbound record's
ack — and the quorum-evidence record's (`sys/quorum/…`, written in the signal arm) — before its next frame, with the
answer discarded: a serial producer that group commit cannot batch. Now both are queued without an ack — a received
record by `WalHandle::append_inbound`, the evidence record by `WalHandle::append_queued`, one body
(`queue_without_ack`); in a test build only the evidence path takes `hold_appends_under`'s hold, so a test's held
evidence acknowledgement never stops the reader at a record it received (#1030):
the reader takes a share of the **bounded inbound lead** — a `tokio::sync::Semaphore`, not a lock, shared by every reader
and sized to half the writer's channel — then a blocking send with no ack; the share travels with the record and the
writer drops it only after the record's batch has synced, failed or been refused (or with its channel, if the writer
is gone), so the readers stay within the lead of the disk and the other half of the channel stays free for the node's
own `append_try` writes, which would otherwise drop (round 1 of #948's review). The writer
syncs the record in its batch (under `flush` a batch holding an append is synced before any member is answered), and
counts and poisons on a failure as for any member. The evidence of a control kind or of `rpc.result` is not on this
path: since B1's M4 its append is spawned off the reader (`append`, awaited by the spawned task), unchanged. Kept:
apply-then-WAL, the window closing at enqueue, no receipt changed. **What changed:** a `flush` node may read, apply and
forward frames before the records ahead of them on that connection are on its disk — within the lead
(`2 × snapshot_wal_threshold`, at least 512: 20 000 by default, across all readers), where it was one record per
connection; a reader that reaches the lead waits, counted (`inbound_lead_waits`); a crash
there loses those records from this disk — other nodes' writes, which anti-entropy re-sends, and this node's quorum
evidence, which a later signal of the kind from that sender writes again. Nothing read the reader's pause as
durability: the quorum evidence is read from the store (`quorum_persistent`, `warm_quorum_from_layer1` after a
restart), and a replica-sync claim is made only by `sync()` behind the record. Pins:
`under_flush_the_reader_takes_another_origins_frame_while_a_burst_waits_for_its_sync` (`src/lib_tests.rs`, a test
standing in for the writer through `WalHandle::from_parts`, `test-support`),
`under_flush_every_record_the_reader_applied_is_on_disk_after_its_batchs_sync`,
`under_flush_a_writer_held_at_its_sync_holds_the_reader_at_its_bounded_lead_and_leaves_room_for_local_appends` and
`the_inbound_window_closes_at_enqueue_not_at_the_flush_ack` (`connection.rs`).
**A received record the store already holds is not to be re-appended** (the maintainer's decision, 2026-12-18, on the
question #1030 reported): when `apply_inbound` (`connection.rs`, through `store::apply_and_notify_reporting`) classifies
it `LocalApplication::AlreadyCurrent` or `Superseded`, the newer copy was appended when it was applied, so re-appending
costs disk work and, under `async` or `os`, can crowd out appends and degrade the replica-sync rung. **Not built:**
`apply_inbound_then_append` today skips only `Refused`, so an anti-entropy answer still re-appends (and under `flush`
takes lead units for) entries the node holds; correct under LWW replay, a cost only. **The build enumerates first**
every path that applies a record to the store without its WAL append landing: a received record's append dropped
under `async` or `os` when the writer's channel is full (`WalHandle::append_inbound` → `queue_without_ack`, a
`try_send`, `persistence.rs`); a local write's `append_try`, a `try_send` in every sync mode; a poisoned writer; the
spawned `wal.append` of a control kind's evidence (`append_evidence_off_caller`, `mycelium-core/src/ops.rs`); and an `append_sync` that fails
after its apply (`release_decision_durable` and `persist_sync`, `src/consensus.rs`). These drops are counted in `dropped_appends`, not silent, except a writer that has gone (`send_and_await` answers
`Err`, and nothing persists). The
periodic snapshot repairs such a record anyway: `snapshot_body` scans the whole store and merges the WAL tail, every
`snapshot_interval_secs` (300 by default, `mycelium-core/src/config.rs:1149`) or sooner at the WAL threshold. So a
later copy's re-append only narrows the crash window before the next snapshot; it is not the only repair. The build
states, for each path, what that narrower window costs once the re-append stops.

**The wait for the log is bounded, and the bound ends the wait, not the write** (#1152, 3.0.0; `WalHandle::handed_and_answered`,
`GossipConfig::wal_ack_timeout_ms`). `append` under `flush`, `append_acked`, `append_sync` and `sync` wait for room in the
writer's queue and its answer together. Rules a change here must keep:
- **A wait that ran out is told from the log's answer by a type** (`WaitRanOut` inside the `io::Error`, read by `wait_ran_out`),
  never by `ErrorKind::TimedOut`, which a network disk can answer itself. `LocalDurability::from_append_error` is the one mapping.
- **Nothing is taken back.** A handed-over record keeps its place, so channel order is still log order; a late failure still
  counts and poisons. Do not skip a record whose acknowledgement is closed: on every apply-first path the store holds it.
- **A record that found no room is a dropped append** if the store holds it (`append_sync_before_apply` says it does not), or a
  replica-sync answer would claim a record the log never had. **Counted before the abandoned send leaves the queue**
  (`OnItsWay`, declared after the send so dropped before it, on a timeout and on a cancelled caller alike): the peer's `sync`
  may be queued right behind it. `replica_sync::answer` reads the count before its sync and again after.
- **A snapshot covers the drops counted before it began** (`SnapshotMarks::around`): the value was applied before its drop was
  counted, with `Release` against the snapshot's `Acquire`, and the snapshot scans the store afterwards. A new drop count must
  come after the apply. `dropped_appends` is for the operator and never falls; `uncovered_drops` is what a claim rests on.
- **A required-sync record that was not established can still land, so its opposite must not be written until it is taken
  back** (`grants::take_back`, `taken_back`): a tombstone goes into the log behind it at once, and is made durable before a
  refusal follows an issue or an issue a refusal. The other required-sync records need none: a revocation, a cancellation, a
  use marker or a certificate landing late is what its writer wanted, and a call mint's two records authorise nothing without
  the mandate, which was never sent.
- **A snapshot runs on the writer**, so a wait behind it is the store's length. `WaitRanOut::snapshot` says when one ran.
- **After the first record not established, the rest of its set are handed over unawaited** (`append_sync_unawaited`;
  `ConsensusEngine::persist_next`, `release_decision_durable`), so a log that does not answer costs a commit one bound. One that answers each just inside it
  costs the sum.
- **An acceptor treats unknown as failed**: it does not answer. A reader of a receipt must not.
- Left unbounded on purpose: `trigger_snapshot` (as long as the store), `shutdown` (its caller bounds it), the readers' wait
  at the inbound lead and an anti-entropy reply's wait for its peer's writer (backpressure, not a local write).

The other local wait, room in a gossip shard (`GossipTxs::send_counted`, `gossip_room_timeout_ms`), raises the outbound count
**before** it waits, so a shutdown's flush waits for a frame that is waiting; giving up lowers it. It reads the clock only once
the shard is full.

**2. The snapshot merges the WAL tail before truncating.** `do_snapshot` reads `wal.bin` (every
record since the last truncation) and folds it into the store scan under the store's own
`lww_wins` (`sync_entry_wins`), so the persistence layer is correct **regardless of caller
ordering** — invariant 1 is defence in depth, this is the guarantee. The writer is single-task:
nothing lands between the read-back and the truncation. **A failed read-back aborts the snapshot**
(returns the error; nothing installed, nothing truncated) — treating it as an empty tail would turn a
transient read error into loss (found by the replay-design review the same day, fixed the same day;
gate `regression_snapshot_aborts_when_wal_tail_is_unreadable`). **The rename is made durable before the
WAL is truncated** (`fsync_dir` between steps 3 and 4): a file `sync_data` covers bytes, not the directory
entry, so a power loss after the truncation could otherwise leave the *old* `snapshot.bin` beside an *empty*
fsynced `wal.bin` — the whole inter-snapshot window lost. Process kills never show this (the page cache
writes the rename out), which is why the suite could not see it; the property is unobservable without a
filesystem adapter (replay plan, Phase 0) — `snapshot_install_syncs_the_directory` pins the wiring only. Cost: one bounded read (≤
`snapshot_wal_threshold` records) per snapshot. `wal_file.flush()` precedes the read-back because
tokio's `File::write_all` may still be in flight in `Async`/`Os` mode.

**3. Replay is LWW, not a watermark.** `replay` used to skip records with
`timestamp <= snapshot_hlc`, treating an HLC as a WAL *position*. A delayed remote update carries
an older HLC than the local clock at snapshot time yet is accepted and WAL-appended *after* the
snapshot — the filter dropped it on restart even for a key the snapshot lacked (anti-entropy
would repair it from peers eventually; a single node or a cold cluster restart lost it). Every
record is now replayed through `apply_fn` = `apply_and_notify`, whose LWW lets the snapshot's newer
entry win on its own. The snapshot's HLC stays on disk, in its first frame, informational only.

**4. The startup snapshot repairs the WAL's torn tail before the first acknowledged append, and the
WAL has one owner** (realignment repairs R2, 2026-10-04; the external review's F01). `replay` applies
the good prefix of a torn `wal.bin` and *leaves the tail on disk*; what removes it is the snapshot
`GossipAgent::start` triggers before the handle is installed (`lifecycle.rs`), whose step 4 truncates
the WAL. So the node binary never appends behind a torn frame — **unless that snapshot fails**, which
used to be discarded (`let _ =`) and is now a refusal at `start()` by name (or a warning under
`on_unreadable = "quarantine"`). A part of a header is `WalEnd::Torn`, not `Clean`; so is a hole among writes behind the last sync, which each frame says of itself (`persistence::Tail`, `frames::HEADER`).
`start()` also takes `OwnershipLock` on `wal.bin.lock` before replay and hands it to the **writer
task** (`WalHandle::hold_ownership`), which holds it until it exits — at `shutdown()`, which now stops
the writer last, or when the handle drops — so two agents on one `base_path`/node id cannot share a
WAL, and a handle clone that outlives the writer cannot keep the lock. **A refused start gives the lock back**
(#1069): the startup snapshot is the last step of `start_prepare` that can refuse, the writer is the guard's
(`StartGuard`, `lifecycle.rs`) until `start_commit` installs it in its `OnceLock`, and a refusal stops it before the
state reads `Idle` — so a retry in the same process is never refused as "one agent per persistence directory" by its
own earlier attempt. **A direct embedder of the public `replay`
+ `spawn_wal_writer` gets none of this unless it takes the lock and calls `trigger_snapshot()` before
its first append** — both rustdocs say so. The pin is
`a_torn_wal_tail_is_repaired_at_start_before_the_first_acknowledged_append` (seen failing with the
trigger toggled off); the refusal and the ownership each have their own witness. The node-local
`Journal` (`src/agent/journal.rs`) is a different file with the same two invariants since R1, enforced
in its `open` rather than by a snapshot. Its writes and syncs run on the blocking pool (#1160), **one group at a time**: the appends
already waiting behind one, at most `GROUP_RECORDS` or `GROUP_BYTES` of them, share its write and its sync (`gather`,
`Writer::append_all`). What a change there must keep: every answer after the sync that holds its record
(`no_append_of_a_group_is_answered_before_the_groups_sync`); one failed write fails the whole group and poisons the writer
(`a_failed_write_fails_its_whole_group_and_poisons_the_journal`); numbers in the order of the queue, so the evidence chain is
unaffected; a rewrite ends a group; nothing waits for a group to fill. **After its sync a group asks once whether the file of the journal's name is still its own**
(`there`, a `stat`), and is refused as after a failed write if not: a record in a file that was moved away is on a disk and in no
start's memory (`no_memory_keeps_a_record_in_a_file_moved_away`). **A group says where each of its frames stands
in it**, so that a start can tell the last group, which a power loss can leave with a hole of zeros in it, from one that was synced before a later one began
(`torn_tail_or_damage`): the first is cut, the second refused. The search for a later group takes for a frame only what begins with the marker, which
`frame_in_group` lets stand nowhere else, whoever chose the record. How large a group was is not recorded for a replay, because it
decides neither a number nor an answer. And **each message carries a share of the ownership lock**, let go before its answer: a write still at the
disk when the handle goes keeps the file owned, and a caller that has its answer and drops the handle finds it free. A shutdown closes every
journal the node opened itself (`Journal::close` where a handle can be kept), and leaves one the application attached. **One journal is compacted** (2026-11-17, I2's PR 2b-1): the identity
journal, whose consumer folds it as a set. `Journal::rewrite` writes the records its caller keeps to
`<journal>.compact`, syncs that file, renames it over the journal and syncs the directory — bytes durable before
the name, the rename made durable — with the choice made **inside the writer**, so it sees every acknowledged append
and none queued behind it. A failure before the rename changes nothing and `open` removes the temporary; one after
it poisons the writer, whose handle may name the replaced file (an append there would be acknowledged and lost:
`a_rewrite_keeps_the_chosen_records_and_later_appends_land_in_the_new_file`). The caller takes a record off its
"journaled" set **before** the frame is left out, never after, and **looks again** before leaving it out — the node
may re-append what is still on disk, and never believes durable what is not; a record whose append is still in flight
is kept (#812's review F2: an append settling after the rewrite put a record on the set that the file no longer
held). **A record is removed for what it no longer carries, not for being dead**: the last `Anchor` record of a peer
this node keeps nothing of is the memory that the peer was anchored — without it a restart reads the peer as legacy —
so it stays until a kept certificate of the peer is journaled (F1). `compact`'s doc in `src/agent/revocation.rs` lists
what is rebuilt from a record and argues each interleaving. Sequence numbers restart at the kept count, so **a journal whose records are
cited by position or chained by hash (the evidence journal, the rights ledger) is never rewritten**; `rewrite` is
`pub(crate)` with one caller (`src/agent/revocation.rs` `compact`). And a persistence directory that cannot be created **refuses
`start()`** (`InvalidField { field: "persistence" }`, R7, 2.24.0): it used to log and run **in memory**,
losing every write at the next restart, while `persist.configured` — resolved from the configuration
alone — still said `enforced` and `secure-single-domain` admitted the node.

**5. A failed append poisons the writer, and a failed snapshot lowers the mark it raised**
(2026-10-09; the review's P2 pair). A short write followed by an error leaves a torn frame at the
end of `wal.bin`; the writer used to forward the error to that caller and append the next record
*behind* it, where `decode_wal_records` read the torn length over it as `Corrupt` — a refusal at the
next start, and every snapshot before it aborted. Now `WriterState::poison` is set by the failed
append and every later `Append` is answered `Err` and counted in `dropped_appends()` — every path,
alongside the failed record itself: the store already holds each value (apply first, then the WAL)
with no WAL record, the replica-sync hole, and the repairing snapshot's store scan carries those
values into `snapshot.bin`; what the caller was told is that the ack established nothing —
`Sync` establishes nothing, and the writer tries a repairing snapshot at once and on every snapshot
after, un-poisoning only on success: the torn frame is the last thing in the file, so step 2b carries
the complete records and step 4 truncates it. Beside it, `do_snapshot`'s steps 2–4 are
`snapshot_body`, so **every** exit reaches step 5's lowering of `sys/load/{node}/persistence` — each
`?` used to return past it, leaving the node self-opaque, the timer branch deferring on the mark for
ever and the three callers discarding the error unlogged; a failed snapshot is now logged at `warn`
(a repeat at `debug`), and the deferral hook (`opacity::defer_snapshot_on_self_opacity`) ages the
`persistence` mark alone against the fleet's freshness bound (`opaque_freshness_ms`, two
health-check intervals, the static interval) — a requirement's or the governor's mark is a
transition its owner lowers, so `is_self_opaque` still reads those unaged and agrees with
`CapabilityHandle::is_opaque` (the adversarial review of #584). **A peer does age them, so whoever holds a mark
stamps it again** (`opacity::mark_renewal_ms`: a third of the shortest bound the library's readers use) — a new holder
of a `sys/load/{self}/…` mark renews it too, through `write_mark` or `HeldKey::reassert`, or a node still full reads as
free at its peers (`src/full_mark_tests.rs`). The writer's refusing state is on
`/health` (`persistence.wal_refusing_appends`) and in `gossip_wal_appends_refused_total`. Pins: `a_failed_append_poisons_the_writer_until_a_snapshot_truncates_the_torn_tail`
(`spawn_wal_writer_with_fault`, the WAL's `open_with_fault`),
`a_failed_snapshot_lowers_the_self_opacity_mark_and_the_next_timer_snapshot_runs`,
`a_stale_self_opacity_mark_does_not_read_as_opaque`. And `persist.sync_mode` resolves
`not_configured` for `Os` — the writer syncs on `force_sync || sync_mode == Flush`, nothing else.

**6. The writer commits what is queued under one sync — group commit, no batching window** (identity-and-lifecycle
§9 O11, PR 1, 2026-11-21; the maintainer's decisions of that day). `wal_writer_task` takes an append, drains what is
**already** on the channel behind it through `sim_seam::chan_drain` (at most `BATCH_MAX_RECORDS` = 4 096 appends or
`BATCH_MAX_BYTES` ≈ 4 MiB of keys and values; it never waits for more), and `commit_batch` writes every frame in
**one** `write_all` (separate writes cost several times more — the scoping bench), syncs once when any member needs it
(`force_sync`, `Flush`, or a `Sync` ending the batch), and **only then** answers each member. The rules a change here
must keep: **every ack after its batch's sync** (`concurrent_append_syncs_share_one_sync_and_none_is_acknowledged_before_it`
holds the sync at a gate and sees no answer); **a failed encode, write or sync fails, counts and poisons for every
member** — the complete frames before a tear too, so `Err` never means absent (`a_failed_sync_fails_and_counts_every_append_in_its_batch`,
`a_write_torn_inside_a_batch_fails_every_member_and_nothing_lands_behind_it`); **`Sync`, `TriggerSnapshot`, `Shutdown`
and `PoisonForTest` end a batch**, a `Sync` answered by its batch's sync (`each_boundary_message_ends_a_batch`); a
poisoned writer refuses a whole batch member by member, as it refused each append; the threshold snapshot runs at
the end of a batch, so it may fire up to a batch past `snapshot_wal_threshold`; **the bytes are the frames
concatenated** (`a_batch_writes_the_same_bytes_as_its_records_written_one_by_one`), so the golden fixtures and
replay are untouched. **A failed `Sync` poisons** (deprecations §170): after an `fsync` error a later one can succeed
without the data, so carrying on let a later replica-sync answer claim `Persisted` wrongly; and that sync now goes
through `fs_sync_data` like the append's (it was a bare `sync_data()` the seam gate's pattern does not match). **The
drain is a recorded choice** (`chan wal/drain`, recorded only when it took something, or always by a poisoned writer —
whose refusal records no file effect to separate it from the next drain (#824's review, M1) — so a lone append's trace is
what it was; `a_poisoned_batch_that_drained_nothing_replays_without_a_later_batchs_drain`; `a_drain_is_a_recorded_choice_and_a_lone_append_records_none`, `a_replay_that_drains_a_different_batch_diverges`;
the replay inventory §2.3). The tests' faults (`WalFaults`: a tear inside a batch, a failed or held sync, the sync and
batch counts) are `#[cfg(test)]` and absent from a shipped writer. **Not changed by it:** the node-local
journals, which got groups of their own later (above), and `PEER_WRITE_STALL_DEFAULT_MS` is still derived from the
per-record figure. The connection reader under `flush`, which still awaited each record's ack after PR 1, queues
without waiting since PR 2 (the apply-then-append paragraph above).

**The contract above the invariants (contracts axis item 1, ADR 2026-09-13).** What each public
acknowledgement proves — and does not — is inventoried site by site in
[`docs/design/contracts-receipts.md`](../../../design/contracts-receipts.md) §1, with the four receipts
(local application · local sync · replica sync · destination commit) it commits PRs 2–4 to return. The
**regression floor** pins today's meanings (`floor_a_commit_with_no_persistence_reads_not_configured`, which replaced the pin on `persisted: true` in 3.0.0, plus the
durability tests named here); the **golden on-disk fixtures** (`tests/fixtures/persistence/<format>/`, replayed by
`golden_fixture_replays_every_on_disk_format_of_this_major`) pin that every `wal.bin` /
`snapshot.bin` of this major still replays: one family, `kv-frames-1`. That of 1.0 to 2.x, `fixint-v1`, is refused by name. Persist-first on the strong path
(PR 3) is admissible **only** because invariant 2 holds; the two regression tests above are its pin.

**An ack is a durability claim — at the `WalHandle` level.** `append` (Flush), `append_sync`,
`trigger_snapshot` return `BrokenPipe` when the writer task is gone — never `Ok` by default. The
*public* `set_async`/`delete_async` do **not** propagate it: their `bool` is the gossip-queue result and
the WAL error is logged at `warn` (since Run 61, 2026-09-05 — it was silently discarded before; the
per-write receipt is the contracts plan's PR 2/3). Do not document `set_async`'s return as durability (`rx.await.unwrap_or(Ok(()))`
was the pre-fix shape). `append_sync` forces `fdatasync` in every `SyncMode` (its doc always
claimed so; the writer only synced in `Flush`). Consensus folds the result into
the commit receipt's `LocalDurability` (`commit_decision`) — `Failed` is *committed cluster-wide, not established on this
node's stable storage* (logged at `error`; gateway JSON `"local_durability"`). The
Async/Os-mode `append` and `append_try` remain fire-and-forget by documented design.

Gates (`persistence.rs::durability_tests`): `regression_snapshot_retains_wal_record_acked_before_local_apply`,
`regression_writer_threshold_snapshot_right_after_ack_keeps_write` (through the real writer task,
replay taken while it is alive — a clean shutdown would mask the loss), `snapshot_wal_merge_follows_store_lww`,
`regression_replay_keeps_wal_record_older_than_snapshot_watermark`,
`replay_without_watermark_still_lets_snapshot_win_same_key`, `regression_closed_writer_never_acks_success`,
`regression_writer_dying_mid_request_is_an_error`, `append_sync_fdatasyncs_in_async_mode`,
`a_failed_append_poisons_the_writer_until_a_snapshot_truncates_the_torn_tail`,
`a_failed_snapshot_lowers_the_self_opacity_mark_and_the_next_timer_snapshot_runs`.
A commit the WAL refuses, end to end: `a_commit_whose_wal_refuses_the_decision_is_failed_at_every_door`
(`src/lib_tests.rs`), which holds the voter, fails the proposer's WAL once its own acceptance is on disk, and lets the
vote through. Failing the WAL earlier ends the ballot `unrecorded` instead, and nothing commits.

## A key that must be unique across writers names its writer; a drain filters before it checks for empty (2026-11-27, ER1)

**An HLC stamp is unique per node, not per fleet.** Each node's `Hlc` is its own: two idle nodes ticking in one wall
millisecond hand out the same packed stamp. A key built from a stamp alone (`mailbox/{target}/{kind}/{hlc}` before
ER1) is one key for two writers, and LWW silently keeps one value while both writes report success. A key that must
be unique across writers puts the writer's id **after** the stamp — `…/{hlc:016x}/{node}`, the log route's and now the
mailbox's shape — so key order is still stamp order, and the tie-break is deterministic under replay (never a random
suffix). The bare `{hlc:016x}` grant request id (`src/agent/state_machine.rs`) has the same shape; whether it can
collide across nodes is not determined (`docs/plans/engineering-review-urgent-fixes.md` §14).

**A prefix scan of `{kind}/` also sees every kind that extends it with `/`.** A reader parses the remainder strictly
(`parse_suffix` in `src/agent/mailbox.rs`: sixteen lowercase hex digits, then nothing or one segment that parses as a
`NodeId`) and leaves what does not parse alone — another kind's, not its to deliver or delete.

**A drain loop that skips entries must drop them from the scan before its emptiness check.** `drain_prefix` loops
until a scan comes back empty; an entry it will never consume, left in the scan, makes the scan never empty and the
loop never end. The skip sits in the same pass as the in-flight filter, ahead of `if entries.is_empty() { break; }`
— `a_suffix_that_is_neither_shape_is_left_alone_and_the_drain_ends` calls the drain directly under a timeout
([log](../.log/2026-11-27-er1-mailbox-sender.md)).
## A writer must not keep what its reader refuses (2026-11-27, ER2)

When a reader filters what it counts, the writer that feeds it must filter by **the same predicate, shared in code,
not restated**. The schedule's writer of `sched/{id}/last/{node}` kept the larger of its own entry's slot and the slot
it ran, whatever period and phase the entry was written under; the reader (`fleet_last`) counts only entries of its
declaration, at most `MAX_AHEAD_SLOTS` ahead. After a period was lengthened the writer stamped a slot about 9e8 ahead
with the new declaration, no reader counted it, and the slot ran again every check interval — a loop, not a cache. A
phase change skipped a slot the same way. Now `counted` (`src/schedule.rs`) is the one rule both use, and `recorded`
keeps an entry only when `counted` would.

**What the rule cannot do:** override LWW. A node's own entry stamped past the receiver's drift bound holds its key
against the node's later writes ([`what-is-proven.md#far-future-stamp-holds-its-key`](../../../operations/what-is-proven.md#far-future-stamp-holds-its-key));
the writer then says `superseded` in its trace (it reads the local-application rung, `ops::kv_set_reporting`) and
the slot keeps re-running until the clock passes the stamp. Within the drift bound a corrected clock makes the node
silent instead (its own advertisements read as from the future) until it catches up. Pinned by
`a_replacement_that_loses_to_a_newer_stamp_is_traced_superseded_not_replaced` and
`a_clock_corrected_within_the_drift_bound_leaves_the_node_silent_until_it_catches_up` (`src/schedule_tests.rs`).
