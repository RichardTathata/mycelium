# 04 — Consensus: quorum agreement on demand

> **Read this before using it for anything exclusive.** Layer III gives you value-bound votes, a
> leased commit and a fencing token — *agreement*, not the textbook "strong consistency". The quorum
> is `floor(n/2)+1` over the members **this node observes**, so two nodes with different views can
> each count a majority. The **supported profile** for a lock, a leader or a single writer is stated
> once, in the [threat model §7](../threat-model.md#7-safety-sensitive-agreement-the-supported-profile),
> and checked in [production-readiness.md](../operations/production-readiness.md): fixed
> `quorum_size`, `use_trust_slices` with every voter declaring the same set, opacity not counted as
> absence, membership changes outside the profile — and exclusivity enforced **at the resource** by
> refusing a stale fencing token. Everything below is the mechanism; that paragraph is the contract.

## Concept

Mycelium's default is eventual consistency: fast, partition-tolerant, no
coordinator. But some operations need ballot-serialized ordering — a counter that must not
tick twice, a lock that must be held by exactly one node, a leader election
that must produce exactly one winner.

Rather than making the whole system pay for consensus, Mycelium provides a
thin **consistency overlay** that builds ballot-serialized operations on top
of the eventual-consistency substrate. You pay for consensus only where you actually
need it — and everything outside the overlay keeps its gossip-speed
performance.

The overlay uses epidemic voting: a proposer broadcasts to the group, each
node votes, and the proposal commits when a quorum of votes accumulate in the
KV store. There is no distinguished leader for the consensus protocol itself
(though `elect_leader` can nominate one for your application logic).

```mermaid
sequenceDiagram
    participant P as Proposer
    participant A as Voter A
    participant B as Voter B
    participant C as Voter C

    P->>A: Prepare(slot=42, ballot=b)
    P->>B: Prepare(slot=42, ballot=b)
    P->>C: Prepare(slot=42, ballot=b)
    Note over A,C: Prepare goes to the whole scope,<br/>each answer goes back to P alone
    A-->>P: promise(ballot=b, accepted so far: none)
    B-->>P: promise(ballot=b, accepted so far: none)
    Note over P: P counts itself — with A and B a quorum (3 of 4) promised,<br/>nothing accepted, so P may carry its own value "x"<br/>(else the highest-ballot accepted value)
    P->>A: Propose(slot=42, ballot=b, value="x")
    P->>B: Propose(slot=42, ballot=b, value="x")
    P->>C: Propose(slot=42, ballot=b, value="x")
    A-->>P: Vote(b, digest("x"))
    C-->>P: Vote(b, digest("x"))
    Note over A,C: votes are broadcast to the group,<br/>only the proposer counts them
    Note over P: P's own vote, A and C — 3 of 4, bound to "x"
    P->>A: Commit(slot=42, b, "x")
    P->>B: Commit(slot=42, b, "x")
    P->>C: Commit(slot=42, b, "x")
    Note over A,C: committed/42 and decided/42 written to KV<br/>acceptor memory kept until the decision is over (2.32.0)
```

**Available operations**

| Operation | Handle | Description |
|-----------|--------|-------------|
| `consistent_set(key, value)` | `consensus()` | Ballot-serialized write — committed only after quorum accept; quorum is a majority of current peers |
| `consistent_get(key)` | `consensus()` | Read latest ballot-committed value visible to this node (local, lease-aware) |
| `append(stream, entry)` | `kv()` | Append to an ordered log — entries keyed by HLC, so ordering is causal and cluster-wide unique |
| `scan_log(stream, from, to)` | `kv()` | Range scan the log by HLC window |
| `distributed_lock(name, ttl)` | `consensus()` | Acquire an exclusive lock (returns a `LockGuard`); TTL prevents deadlock |
| `elect_leader(group)` | `consensus()` | Nominate one node as leader — returns the id only, so it cannot tell you *how* it knows. **Leased** (30 s by default, since 2.32.0): call again to renew |
| `elect_leader_receipt(group)` | `consensus()` | **Prefer this.** Returns `Leadership { leader, epoch, basis, expires_at_ms, deadline }` — the rung the answer reached, a fencing token, and when the leader must stop |
| `elect_leader_with(group, term)` | `consensus()` | The same, with a `LeaderTerm`: `Lease(d)`, or `Permanent` by explicit opt-in |
| `release_leadership(group)` | `consensus()` | Step down: the group reads as leaderless at once, and the next election does not re-elect you from the acceptors' memory |
| `join_group(name)` / `leave_group(name)` | `mesh()` | Join or leave a group. **An election needs an electorate**: a group nobody has joined is refused, not decided alone |
| `emit_reliable(kind, scope, payload)` | `service()` | Signal with explicit ACK |

---

## What a successful election means

**An election needs an electorate.** A group whose roster this node cannot see — unknown, or one
nobody joined — is **refused** (`ElectorateUnavailable`), not decided alone. **And the proposer must be in it**: a
node that is not in the group's roster is refused by name (`NotAMember`, 2.32.0) rather than counting its own vote
toward a quorum the roster does not contain. Join the group first:

```rust
agent.mesh().join_group("my-group");            // embedded
// or over HTTP: POST /gateway/mesh/group {"group":"my-group"} (mesh:write) — or, for a group under a membership
// intent (a governed group), POST /gateway/govern/group (govern:write); the mesh route refuses it 403.
```

Before 2026-09-24 an empty roster counted as one member with a quorum of one, satisfied by the
proposer's own vote — so every node committed its own candidate and the fleet agreed only if gossip
happened to reconcile before anyone looked. *"I cannot see members"* must not mean *"I have
authority to decide alone."* An **explicit** one-member group still elects normally; what is refused
is inferring authority from absence.

**Then read the rung, not just the name:**

```rust
let l = agent.consensus().elect_leader_receipt("my-group").await?;
match l.basis {
    LeadershipBasis::Decided  => { /* a quorum chose us, at this ballot, bound by digest */ }
    LeadershipBasis::Observed => { /* this is what our replica says; fine for following */ }
}
```

**Neither rung is an exclusive grant that stays true**, and no coordinator-free protocol can offer
one — leadership can be superseded at any later ballot. If you need exclusivity, **fence on
`l.epoch`** at the resource: it is the commit's HLC, monotonic across successive holders, so a
resource that refuses a lower token is genuinely fenced. Do not fence on the ballot, which regresses
under gossip lag.

The distinction is not pedantry. LWW can decide which *record* survives; it cannot undo work two
callers each performed after being told they had won. *Convergent leader preference* and *exclusive
ownership* are two capabilities, and only the second needs a fence.

**Changing an electorate.** The prepare phase makes every later proposer learn what a quorum
accepted — *provided its promise quorum shares an acceptor with that accept quorum*. Quorums are
counted, not agreed: each proposer computes its quorum from the roster it sees and counts any
member's promise or vote, including a node that has just joined and is in nobody's roster yet. Two
quorums must share an acceptor only if together they exceed the number of nodes that can answer.
Views that differ by two or more members (a swap counts as two), an unannounced joiner, or a fixed
`quorum_size` at or below half the group can each break that, and then two proposers can commit
different values. That is why the [supported profile](../threat-model.md#7-safety-sensitive-agreement-the-supported-profile)
fixes the membership for the life of a slot and the quorum as a strict majority of it. If you
change a governed group anyway: one node at a time, letting the roster converge on **every** node
(`GET /gateway/mesh/group?group=G` answers for the node you ask) before the next change; and fence
exclusive work on the epoch, with the resource refusing any token not greater than the last it
accepted. A conflict that does happen is counted in `commit_conflicts` by a member that receives the
second COMMIT while holding the first — check every node; one that learned both values by gossip
counts nothing — and LWW converges every node to whichever value was re-stamped last. Both
proposers may have been told they won. A versioned electorate (membership epochs, joint-consensus
transitions) is recorded as protocol work for a later plan, not built — see *Discovery is not an
electorate* below.

**Run it.** All three claims as one narrative, each act asserting:

```bash
cargo run --example coordination_integrity
```

It elects on a group nobody joined (refused), joins and elects (`Decided`, with an epoch), then has
a *stale* holder — one whose own call also returned `Ok` and which never learned it was
superseded — try to write. The fence stops it. The election did not, and was never going to: those
are different jobs.

---

## Discovery is not an electorate

Two capabilities that are easy to conflate, and Mycelium keeps apart **by design**
([decision record](../design/consensus-electorate.md)):

- **Discovery** — gossip membership, capability groups, emergent groups, the elastic membership
  governor — answers *who is here and what can it do*. It is dynamic and eventually consistent:
  nodes join and leave without anyone's permission.
- **The electorate** answers *whose votes decide this slot*. For a lock, a leader or any exclusive
  outcome it is a **fixed set for the life of the decision** — the
  [supported profile](../threat-model.md#7-safety-sensitive-agreement-the-supported-profile).
  Quorum intersection is a property of that set, never of discovery converging.

A group's roster serves as the electorate only while you hold it still. What the code enforces:
a roster this node cannot see, or one below a fresh `MembershipIntent.min`, is refused
(`ElectorateUnavailable`); a proposer outside the group is refused (`NotAMember`); and a
**governed group** — one under a live membership intent — moves only through
`POST`/`DELETE /gateway/govern/group` (`govern:write`, audited), while `/gateway/mesh/group` refuses
it `403 governed_group`.

**An electorate group** (post-360 plan row P2) is the governed group made fixed — by identity, decided
by every member it names, and **frozen** once decided. Declare it from its roster:

```rust
// every member joined first (mesh().join_group / POST /gateway/govern/group), each running the listener
let e = agent.declare_electorate("ledger-council", true).await?;   // or POST /gateway/govern/electorate
assert_eq!(e.epoch, 1);                                              // {"group":"ledger-council","exclusive_default":true}
```

The declaration is **genesis**: the roster this node sees becomes the member set, and every member
must accept it — each checks the set against the roster it sees. Its record carries a certificate of
the votes that decided it, and a node adopts it only when the certificate verifies — a record written
straight into the store is not adopted (`electorate_records_refused` counts it). An undecided attempt
is retried with a bounded backoff (eight tries, 250 ms doubling to 4 s) before `NotDecided` is
returned. If a genesis was accepted by some members and can no longer complete — a member it names is
gone — declare the live roster again **from a member that holds it**: the new genesis supersedes the
pending one at the next epoch, provided it keeps a strict majority of its members.

From genesis on: the membership governor does not roll on the group and the emergent watcher does
not join or leave it; a proposal to it is **refused unless the roster equals the members by identity**
(`ElectorateMismatch`, counted by `electorate_roster_mismatches` — a swap included, and an embedded
`join_group` or `grp/` write is refused at the next proposal, not prevented); promises and votes count
only from the members; the quorum is at least a strict majority, whatever `quorum_size` or opacity say;
and every member answers only a proposal naming its own electorate (`ElectorateStale` otherwise).
Declaring a changed roster decides nothing: `MembershipFrozen` (`409 membership_frozen`).

**Changing the members is a migration — successor first, and it terminates** (decision record
[§8.3](../design/consensus-electorate.md#83-changing-an-electorates-members-is-a-migration--close-enumerate-carry-complete--and-why-it-is-safe)).
Membership is fixed at genesis; to change who decides, move the group's decisions into a successor group
with the members you want, in three calls — the **retire the group** branch of the fork below:

```rust
// 1. Form the successor's roster (join_group / POST /gateway/govern/group on each new member), then, on one of them:
let g = agent.declare_successor_electorate("ledger-council-2", &["ledger-council"]).await?;
//    POST /gateway/govern/electorate {"group":"ledger-council-2","predecessors":["ledger-council"]}
assert!(g.predecessors.contains("ledger-council"));   // it decides nothing until ledger-council retires to it

// 2. On a member of the old group — a decision of a strict majority of its members, which closes it:
let r = agent.retire_electorate("ledger-council", "ledger-council-2").await?;
//    POST /gateway/govern/electorate {"group":"ledger-council","retire_to":"ledger-council-2"}
assert!(r.passes_default);   // when the old group held the fleet's default, the successor holds it from here on

// 3. On a member of the successor — enumerate the old group, carry every slot, decide the completion:
let states = successor.complete_migration("ledger-council-2").await?;
//    POST /gateway/govern/electorate {"group":"ledger-council-2","complete":true}
assert!(matches!(states[0].phase, mycelium::MigrationPhase::Complete { .. }));
```

The successor **decides nothing** — no slot, at any proposer or acceptor — until the old group's
retirement to it is visible there (`ElectorateMismatch` "waiting for its predecessor …"), and outside the
carried slots nothing until the carry is **complete** (`… the carry is not complete here — complete the
migration …`). The retirement **closes** the old group at every member's promise, durably; once it is
decided the old group decides nothing again. The completion asks a strict majority of the old group for a
**manifest** of every slot each holds state for in it, carries each with one ballot of the successor —
the decision envelope whole, so a lock keeps its holder's window and a released lock stays released — and
decides `electorate/{successor}/carried/{old}`. After it the successor decides anything without the old
group, the old members can be put on the removal ledger, and `GET /gateway/govern` shows the migration
`complete` (before: `waiting` · `closed` · `carrying` *n* of |S|; or `dropped`). Naming two or more
predecessors is a **merge**. When the old group held the fleet's exclusive default, the retirement passes
it. **What it needs:** a reachable strict majority of the old group — to retire it and to enumerate it —
and of the successor; a group that lost its majority cannot migrate (its repair is the disaster-recovery
procedure, not built). **When the successor shares a member with the old group** — replacing one member is
exactly that — set `consensus_record_acceptance_group = true` first, on the node that will complete the migration
and on every member of both groups (2.41.0 on; off by default for one release, because a node at 2.40.1 or earlier cannot read
the record it writes or answer the question it asks): without it the successor can decide a value the old group
outvoted, which the completion reports under `conflicts` and does not prevent. With it the carry is right whenever
every acceptance it hears of was made, and kept, under 2.41.0 ([deprecations §107](deprecations.md)). A completion run interrupted by a restart is simply run again. A group retires only
once every predecessor it names is complete — a retirement not yet visible counts as incomplete, and every
acceptor checks this at the prepare before it closes anything. **A predecessor that cannot retire into
the successor any more** — its retirement to another successor is visible (you declared two successors
and the other won) — is **dropped**: `successor.drop_predecessor("ledger-council-2", "ghost", false)` /
`{"group":"ledger-council-2","drop_predecessor":"ghost"}` — a decision of the successor's majority;
afterwards the successor no longer waits on it and nothing of it is carried. For a predecessor whose
majority is **gone for good**, `force: true` / `"force": true` is your assertion — outside the protocol's
guarantee, audited, refused without it while the predecessor may still retire: if its majority is in fact
alive and retires into the successor before the drop reaches it, the slots the successor decided meanwhile
are reported as `conflicts` in the completion (counted on `commit_conflicts`), never prevented — the
disaster-recovery residual.

What membership being fixed at genesis still means:

- **A dead member lowers the group's fault tolerance.** A group of `n` tolerates `⌊(n − 1)/2⌋` members
  down, and a dead member uses one for good. Size the electorate for the failures it must survive for
  its whole life — three members tolerate one, five tolerate two — or migrate it while it still has its
  majority.
- **A lost majority stops the group.** It decides nothing again, and cannot be migrated either.
  Repairing it is a disaster-recovery procedure — the survivors' durable acceptor records read off their
  disks, a genesis forced by an operator, and every decision only the lost members had accepted stated
  as possibly lost — which ordinary consensus cannot authorise for itself and which is **not built**
  ([what-is-proven.md](../operations/what-is-proven.md), the third table).
- **A member that goes down comes back one of two ways — restored with its state, or retired. Never
  reissue its identity over an empty store.** A member is its `NodeId`, and its acceptor memory — the
  ballot it promised, to whom (since 2.30.0), and the value it accepted, per slot — is on its own disk
  (`sys/consensus-accepted/{node}/{slot}`, in the WAL under `{persistence.base_path}/{node_id}/kv/`,
  fsynced before the promise or vote leaves since 2.32.0) and is read back once at start, by
  `prewarm_accepted`. **An electorate member must configure `[persistence]`**, and the node refuses to be
  one without it: `declare_electorate` returns `ElectorateError::PersistenceRequired` (`409
  persistence_required` at the gateway), the genesis is refused at the proposer's door and not answered
  at the acceptor's, and a committed electorate naming the node is not adopted — each counted on
  `electorate_persistence_refused`. Without persistence nothing would be on disk and the node would
  still answer (`persist_sync` reports "no promise was made"), so the hazard below would recur on
  *every* restart, not only a reissue. **The declarer does not learn why** when *another* member lacks
  persistence: that member answers nothing to the genesis, so the declaration retries and ends
  `NotDecided` (a timeout, 409 `not_decided` at the gateway) — the reason is on the silent member's own
  log and `electorate_persistence_refused` counter. Check every member's `[persistence]` before
  declaring.
  Nothing checks that the store it reads is the one the member had: a node started under the old
  `NodeId` with an **empty or older** store starts with an empty or older memory, and can promise a
  ballot it had already promised past, or report no acceptance where it had accepted — a quorum that
  counts it can decide a **second value** for the slot, the one thing the protocol must never do.
  Two tripwires make it legible, by name (**detection, not prevention** — the fork below is still
  yours): a member of a decided electorate that holds no acceptor record for the group's genesis slot
  — every member accepted it, and the collector keeps the promise — is **warned once** when the
  committed genesis is found, at start or on arrival (`acceptor_memory_empty_for_electorate`); and
  when a peer's copy of the node's **own** acceptor record comes back by gossip carrying a promise or
  acceptance above the node's memory, the node **withholds every answer for that slot until its next
  start** (`acceptor_promises_forgotten`) — the repaired record is read then. That second tripwire only
  sees a copy that arrives, and only before the node answers a higher ballot for the slot; between the
  restart and the repair the hazard is open ([the design record
  §8.5](../design/consensus-electorate.md)).
  - **Restore:** the same `NodeId`, the same certificate (or one reissued off-node — `mycelium tls
    issue`), **and its persistence directory at its latest state** — `{persistence.base_path}/{node_id}/kv/`
    (`snapshot.bin` + `wal.bin`), copied quiesced
    ([deployment.md § Backup & restore](../operations/deployment.md#backup--restore)). Safe; nothing to
    migrate. An **older copy is the empty-store hazard with a shorter reach** — every promise and vote
    after the copy is forgotten. Anti-entropy does not close it: the record is gossiped, and a peer's
    copy of this node's own record does reach a fresh **store** — but the acceptor's memory is loaded
    once, at start, so the copy is not in the running acceptor until the next restart, and the node's
    first own answer overwrites it by LWW. What the arriving copy does do is **withhold the slot** when
    it holds more than the memory (above), so the node stops answering for it rather than contradicting
    itself — restart it over the repaired store. The arriving copy also **repairs the record on disk**:
    the node writes the merged record (the higher promise, the higher acceptance) to its own key, so the
    next start reads the forgotten answers back even where the node's own newer write had beaten the
    copy by LWW. Memory is not refreshed live — a withheld slot never resumes without a restart.
  - **Retire:** the directory is gone, or you cannot show it is the latest — put the `NodeId` on the
    removal ledger (`sys/membership/removed/`,
    [cert-rotation.md § Removing a member](../operations/cert-rotation.md)) and count the group one
    member smaller for good — and **leave its `grp/` entry alone**: the proposer's door compares the
    live group roster to the electorate's member set and refuses every proposal on a group whose roster
    has moved (`ElectorateMismatch`), so tidying the dead member out of the group stops the group.
    Migrating the group into a successor — **retire the group** — is the third branch of the fork: the
    three calls above, while the group still has its majority.
  - **Removal is permanent and fleet-wide.** A removed `NodeId` is dropped at every connection whatever
    certificate it presents, and there is no un-removal — so **removing first forecloses the restore**.
    Decide which it is before you sign.
- **The fleet's exclusive default is declared once, at genesis, and moves only by retirement.** A second
  `exclusive_default` genesis is refused by name while one is held; retiring the holder passes the default
  to its successor, which holds it from that decision on whatever its own flag says — the cluster-scoped
  exclusive verbs decide there once the retirement is visible, and are refused by name (fail closed) on a
  node that sees the retirement but not the successor yet.

**Requiring it.** Set `consensus_require_electorate = true` (env `GOSSIP_CONSENSUS_REQUIRE_ELECTORATE`;
the `secure-single-domain` profile requires it, rev 4). A **safety-sensitive** proposal — flagged
`ConsensusConfig::safety_sensitive`, or in the `lock/`, `leader/`, `consistent/` families that
`distributed_lock`, `LockService`, `elect_leader`, `consistent_set` and their gateway routes use — is
then refused `ElectorateNotGoverned` (gateway `403 electorate_not_governed`) unless its scope is an
electorate group. The cluster-scoped exclusive verbs (locks, `consistent_set`, the log claim,
`mycelium-commitment`'s award) decide in the live default — the
group that declared `exclusive_default`, or the successor it retired to: a fleet record, so every node
agrees; `consensus_electorate` may only restate
it, and a node whose setting disagrees refuses them by name. Those slots have one home: a `lock/`,
`consistent/`, commitment-award or log-claim slot proposed on any other group — and a
`leader/{g}` slot on any group but `g` — is refused `ElectorateMismatch`. The proposer must be a member, so a lock
is taken by an electorate member (a non-member asks through a member's gateway). Off — the default —
nothing changes, and such a proposal is counted (`mycelium_consensus_ungoverned_safety_total`). So for
exclusive work: declare the electorate, require it, and fence at the resource.

Consensus here is a **protocol run by whichever nodes are in the group**, never a service: no
deployment shape makes a named node set "the consensus nodes". Versioned electorates with
joint-consensus transitions — an electorate that can change under a live slot — are a later plan,
not built.

---

## The Example

`examples/three_node_demo.rs` includes an `overlay` role that exposes all
consensus operations as HTTP endpoints. The `tests/overlay/` directory
contains Python scripts that exercise consistent_set, distributed_lock, and
elect_leader against a live three-node cluster.

**Prerequisites**

```bash
cargo build --example three_node_demo
```

**Run — 3-node overlay cluster**

```bash
# Terminal 1
MYCELIUM_ROLE=overlay MYCELIUM_PORT=57010 MYCELIUM_HTTP_PORT=8400 \
  MYCELIUM_PEERS="127.0.0.1:57011,127.0.0.1:57012" \
  cargo run --example three_node_demo

# Terminal 2
MYCELIUM_ROLE=overlay MYCELIUM_PORT=57011 MYCELIUM_HTTP_PORT=8401 \
  MYCELIUM_PEERS="127.0.0.1:57010,127.0.0.1:57012" \
  cargo run --example three_node_demo

# Terminal 3
MYCELIUM_ROLE=overlay MYCELIUM_PORT=57012 MYCELIUM_HTTP_PORT=8402 \
  MYCELIUM_PEERS="127.0.0.1:57010,127.0.0.1:57011" \
  cargo run --example three_node_demo
```

**Exercise the overlay**

```bash
# Ballot-serialized write — single-decree agreement on a stable roster, not linearizable
curl -X POST http://localhost:8400/gateway/overlay/consistent/set \
  -H 'Content-Type: application/json' \
  -d '{"key":"counter","value_b64":"MQ=="}'   # "1"; a cluster-wide round — the route takes no group

# Read committed value
curl http://localhost:8400/gateway/overlay/consistent/get?key=counter

# Acquire a distributed lock (TTL 10s)
curl -X POST http://localhost:8400/gateway/overlay/lock/acquire \
  -H 'Content-Type: application/json' \
  -d '{"name":"my-lock","ttl_secs":10}'

# Append to a log stream
curl -X POST http://localhost:8400/gateway/overlay/log/append \
  -H 'Content-Type: application/json' \
  -d '{"stream":"events","value_b64":"aGVsbG8="}'   # "hello"
```

The key is yours to choose except under `sys/` and `consensus/`, which the substrate owns: those answer **403**
`protected_key` (2.26.0); since 2.27.0 every namespace the substrate or a companion owns is refused the same way, and the topology override has its own route (below).

**What to observe**

- Kill one overlay node and re-run the consistent_set — it still succeeds
  (2-of-3 quorum). Kill two and it blocks (no quorum).
- Watch `ballot/` keys appear in the KV dump (`curl
  http://localhost:8400/gateway/kv/keys?prefix=consensus/`) as votes propagate.
- Run two writes of **different** values to the same key at once from different nodes: at most one answers
  `{"ok": true, …}`; the other **409** `{"ok": false, "error": "superseded"}` — the later proposer found the
  earlier's value already committed, or accepted by a quorum, which it then committed in its own place (2.30.0)
  — or **504** on a timeout, which does not mean its value lost (read the key).

---

## How It Works

From within Rust code, the overlay operations are accessed via the consensus handle:

```rust
// Consistent write via ConsensusHandle
agent.consensus().consistent_set("config/feature-flag", &b"true"[..]).await?;

// Acquire a lock — returns a guard; drop the guard to release
let guard = agent.consensus().distributed_lock("migration-lock", Duration::from_secs(30)).await?;
// ... do the critical section ...
drop(guard);  // or let it expire after 30s

// Elect a leader for a group
let leader_id = agent.consensus().elect_leader("workers").await?;

// Append to an ordered log — synchronous; returns the entry's HLC stamp
let hlc = agent.kv().append("audit-log", entry_bytes);
let entries = agent.kv().scan_log("audit-log", 0, u64::MAX); // [from, to) HLC window
```

Voting blocs are **emergent groups**: a `CapabilityGroupDef` names a filter,
and every node that matches self-joins — `group_propose` then computes its
quorum from the group's current membership. No coordinator registers members:

```rust
// Each node evaluates this for itself; matching nodes join "overlay".
let _grp = agent.capabilities().define_capability_group(
    "overlay",
    CapabilityGroupDef {
        filter: CapFilter::new("role", "overlay"),
        topology_policy: None,    // or Some(a GroupTopologyPolicy)
        provides: vec![],
        requires: vec![],
    },
    Duration::from_secs(30),
);

// Propose to the group's quorum (a ConsensusResult, not a Result — match it):
let outcome = agent.consensus()
    .group_propose("overlay", "config/epoch", value, ConsensusConfig::default())
    .await;
```

Topology constraints (e.g. "votes must span ≥ 2 availability zones") are
declared per group in `GossipConfig::topology_policies`, the only policy the gate reads: a group
definition's own `topology_policy` is carried with the definition and not read by the gate (not built;
[feature page](../features/locality.md)).

---

## Leased commits — decisions that expire

By default a commit is **permanent**: the value stays authoritative until it is released (a lock
release tombstones it); a different value proposed against it returns `Superseded`. Set `ConsensusConfig::committed_lease_secs` to make it **self-expiring** — the commit
carries an epoch-lease window (written to `consensus/lease/{slot}`, gossiped like any entry), and
once it lapses the slot **reopens**: the value stops being served and the next proposer wins a
fresh round.

```rust
let mut cfg = ConsensusConfig::default();
cfg.committed_lease_secs = Some(30);
agent.consensus().group_propose("workers", "epoch/leader", value, cfg).await;
```

The read side is **lease-aware**: `consistent_get` / `live_committed_value` return `None` once the
lease has lapsed — even though the raw committed entry lingers in KV until anti-entropy GCs it (the
`GET /consensus/{slot}` endpoint — bearer-gated when a token is set, scope `consensus:read` —
distinguishes the two with `lease_expired: true`; it reads an application's slots, a lock's and a leader's,
and refuses a component's `403 protected_slot`, [deprecations.md §102](deprecations.md)). Leases are the
basis for the [distributed lock](#the-distributed-lock-service)'s `ttl` — a crashed holder's lock
clears when its commit lease lapses — and for any "reopen after N seconds" pattern (time-boxed
config epochs, auto-reopening leader election). A permanent commit (`None`, the default) never
reopens.

---

### The proposer's clock must agree with the others'

The end of a lease and its fencing token come from the clock of the node that proposes. So before a node proposes a value of its own it compares clocks: each acceptor
says with its promise what time it has, and a quorum must be within **five minutes** of the proposer, which counts itself ([`max_clock_drift_ms`](../reference/configuration.md#max_clock_drift_ms)).
Otherwise nothing is proposed, and the call returns `ClockApart` (HTTP **503** `clock_apart`), which names the node it differs from and by how much, and so does a warning in the log. **Set the wrong clock right.** Once the clocks agree the next call goes through. Only a node whose
clock was more than ten minutes ahead must be restarted too, for its tokens stay ahead.

- From a clock that is ahead a lock would be held until that time. From one that is behind it has ended for everybody else when it is granted, and two nodes hold it.
- **A node with a right clock waits for nothing**: it goes on at the first quorum. Where that quorum holds an acceptor with a wrong clock it hears one more.
- The node with the wrong clock is told at once where a quorum disagrees with it.
- **As many wrong clocks as leave no quorum that agrees stop every lease**, from a difference of five minutes on: one of two nodes, two of three, three of five. In a fleet of two both nodes are told, each after
  `phase1_timeout`, 5 s by default, for neither can tell whose clock is wrong. The same in a fleet of three with one node
  down and another's clock wrong: the healthy one waits 5 s and is told `ClockApart` too.
- A lease that it holds already goes on to its end; it cannot renew it.
- A value that another node proposed it carries on as before, and so it does a value of its own that it has accepted already. The founding of an
  [electorate](#discovery-is-not-an-electorate) and a migration are not checked.

**What this does not cover: clocks that differ by less than five minutes.** Most leases are shorter than that, a leader's is 30 s by default. A node that is two minutes behind
passes the check, and a 30 s lock that it gets has already ended for everybody else: **two nodes can hold it.** A lease is only as good as the clocks are close. Keep them within a small part of your
shortest lease (NTP), or set `max_clock_drift_ms` lower, and let the resource check the [fencing token](#dev-notes).

Nor does it cover these. A quorum whose clocks are wrong together agrees. A node that is its own quorum asks nobody. A member that lies can write any end, and may ask for a long lease
openly: a lease's length has no limit outside the gateway's routes. After a token from a clock that was ahead, the next holder's can be lower; a resource that remembers the highest one
refuses it until time has caught up. With `max_clock_drift_ms = 0` nothing is compared.

## The distributed lock service

`agent.consensus().distributed_lock(name, ttl)` is the raw **try-lock**. Most callers want the
ergonomic layer, `agent.consensus().locks()` — a [`LockService`](../../src/agent/lock_service.rs)
that adds **blocking acquire** and a **scoped critical section**:

```rust
let locks = agent.consensus().locks();

// Blocking: wait up to 10 s for the lock, hold it for at most 30 s.
let guard = locks.lock("shard-7", Duration::from_secs(30), Duration::from_secs(10)).await?;
do_exclusive_work(guard.token);   // stamp resource writes with the fencing token (below)
drop(guard);                       // release (or let the 30 s lease expire)

// Recommended: scoped — release is guaranteed on every exit path (return, `?`, panic).
locks.with_lock("shard-7", Duration::from_secs(30), Duration::from_secs(10), |g| async move {
    do_exclusive_work(g.token);
}).await?;
```

**Runnable:** [`examples/distributed_lock.rs`](../../examples/distributed_lock.rs) — three nodes
contend for one lock and fence a shared resource (`cargo run --example distributed_lock`).

### The two rules that make it correct

1. **It's a *leased* lock.** You hold it for `ttl`, then it auto-expires — the safety net so a
   crashed holder never wedges the cluster. Pick `ttl` comfortably larger than your critical
   section; keep the section short.
2. **Fence the resource with the token.** A leased lock can't promise you *still* hold it at the
   instant you touch the resource (a pause can outlast the lease). `LockGuard::token` is a
   **monotonic fencing token** (the commit's HLC — strictly increasing across successive
   holders). Stamp every write to the protected resource with it and have the resource **reject a
   token lower than the highest it has seen.** Then a stale holder's late write is refused. This
   is the standard leased-lock discipline (Kleppmann).

### Which primitive? (don't reach for a lock when you want something else)

| You want… | Use |
|---|---|
| Exclusive access to a named resource, willing to wait | `locks().lock` / `with_lock` |
| Take-it-now-or-move-on | `locks().try_lock` / `distributed_lock` |
| Elect one leader/owner for a group | `elect_leader` |
| Hand each **work item** to exactly one of many workers | `mycelium-tuple-space` (`take`) — a lock *serialises*, a queue *distributes*; don't build a queue from one lock |
| One active consumer of an ordered log | `subscribe_log_group` |
| Agree a **value** under contention (config, a decision) | `consistent_set` |

Coarse-grained by design — a consensus round per acquire (~1 s to converge) — so it fits leader
election, shard/config ownership, and migrations, **not** high-rate fine-grained locking.

> **Deciding lock-vs-ring?** The lock is **CP** (blocks without quorum); the capability ring is
> **AP** (always elects). Mycelium's own companions — tuple space, blackboard, wiki — each need a
> single writer and **deliberately don't use the lock**, choosing the ring so they stay
> partition-available. When to reach for the lock and when not, and why each companion chose as it
> did: **[design/coordination-approaches.md](../design/coordination-approaches.md)**.

---

## Dev Notes

**Quorum sizing.** Quorum is always a majority — `floor(n/2)+1` — computed
from live membership at proposal time: `cluster_propose`/`consistent_set` count
`peers + self`, `group_propose` counts the emergent group's current members.
For a 3-node cluster that's 2; for 5, it's 3. There is no "any-1" escape
hatch by design: if you can tolerate non-majority confirmation you want
`set_with_replica_sync` (item 1 PR 4b, Layer III-flavoured — it **asks** each peer whether it holds the
operation and returns a receipt naming who answered and who is unknown), not consensus.

**When to use `consistent_set` vs gossip `set`.**

| Scenario | Use |
|----------|-----|
| Config that must not be applied twice | `consistent_set` |
| Heartbeats, presence, capability ads | `set` (gossip) |
| Work assignment that must not be double-issued | `distributed_lock` + gossip `set` |
| Ordered event log | `append` |
| Counter increments | `append` (derive count from sequence) or `consistent_set` with read-modify-write |

**`append` vs `consistent_set` for sequencing.** `append` is cheaper for
ordered-log use cases because it doesn't require a read-modify-write cycle.
Each call gets a monotonically increasing sequence number. Use `append` for
audit logs, event sourcing, and task queues. Use `consistent_set` for config
that has a well-defined key.

**`distributed_lock` TTL + fencing.** The `ttl` is the lease — a safety net for crashes, not a
renewal mechanism — so set it *longer* than your operation (5 s work → 10–15 s ttl). Because a
lease can still lapse under a pause, correctness comes from the **fencing token** (`LockGuard::token`,
a monotonic HLC): stamp resource writes with it and reject stale tokens. Prefer the
[lock service](#the-distributed-lock-service) (`agent.consensus().locks()`) for blocking acquire +
a scoped `with_lock` that guarantees release.

**A lock can be won too late.** If the other nodes answer so slowly that the lease has run out before the lock is decided, nobody holds it, and the call returns
`ExpiredBeforeGrant` (HTTP **409** `expired_before_grant`). Nobody else took it: try again, or ask for a longer `ttl`. A node whose clock is behind can see the lock as held for a moment longer, until it has heard that it was given back. `locks().lock` tries again by itself within its `wait`.
An election says the same.

**Hard topology.** `TopologyEnforcement::Hard` (in a group's
`GroupTopologyPolicy`) rejects a quorum whose votes don't satisfy the
declared locality spread — e.g. `spread_min_distinct: 2` at `spread_depth:
Some(1)` demands voters from at least two availability zones. Use it when
correctness depends on failure-domain diversity (compliance, split-brain
resistance). The operator can relax a live group as an escape hatch:
`POST /gateway/govern/topology-override {"group": "G", "override": true}` (scope `govern:write`, audited in a `compliance` build with `[tls]`;
`"override": false` releases it). It writes `sys/topology-override/{group}`, which the gate reads as active only
when its value is exactly `true`; the raw KV routes refuse that key since 2.27.0. An embedded node sets the
same key directly (`agent.kv().set("sys/topology-override/G", &b"true"[..])`). The override has **no lease**: it
stays until released. A group commit the gate refuses is: `ConsensusResult::TopologyUnsatisfied` from `group_propose`, `CommitError::TopologyUnsatisfied` from `group_propose_receipt`, `ConsistencyError::TopologyUnsatisfied` from `elect_leader` / `elect_leader_with`, and from `consistent_set` and `distributed_lock` when their `exclusive_propose` goes to an exclusive electorate group (`group_propose`) whose name has a policy; over HTTP, **409** `topology_unsatisfied` from `POST /gateway/overlay/elect`, and from `/overlay/lock/acquire` and `/overlay/consistent/set` in the same electorate case — the gateway reads the same `topology_policies[group]` (`overlay_make_engine`, `src/agent/http/overlay.rs`; [§224](deprecations.md#224-the-gateways-group-consensus-routes-apply-the-nodes-topology-gate-2430); [feature page](../features/locality.md)); the operator's runbook
is [diagnostics.md § Consensus refused](../operations/diagnostics.md#consensus-refused--topology_unsatisfied).

**Consensus and partition tolerance.** The overlay is CP (consistent,
partition-tolerant) within the quorum group — it blocks, not fails, when
quorum is unavailable. Gossip KV is AP — it continues under partitions.
Design your system so only the operations that truly need it use the overlay;
the rest uses gossip.

→ Next: [05-skills.md](05-skills.md) — LLM agents as first-class mesh citizens.

---

## Reference — Layer III protocol & API

*Moved from the repo README (2026-07-10).*

Single-decree Paxos built directly on top of the signal mesh — no extra wire format, no separate
consensus port. All consensus messages ride existing `Signal` frames.

#### Protocol sketch

```
Prepare → (promises, each reporting what it accepted) →
  Propose (the highest-ballot reported value, or the proposer's own) →
  (votes bound to that value) → Commit → KV committed/{slot}
```

**Phase 1 (2.30.0).** Before proposing, a proposer asks for promises; each acceptor that promises
reports what it has accepted, and the proposer must carry the highest-ballot value its promise
quorum reports. When the promise quorum shares an acceptor with an accept quorum — a fixed roster
and a strict-majority quorum guarantee that — a value that quorum accepted reaches the later
proposer before it may propose anything (proposers older than 2.30.0 skip this, and carry no such
guarantee). A proposal that ends up carrying another caller's value returns `Superseded`, not
`Committed`. Before 2.30.0 a proposer learned an accepted value only
from a refusal, and a strictly higher ballot is never refused: on a stable roster, two concurrent
proposers could each commit a different value for one slot, and both were told they had won.

Three rules keep it so. Ballots are drawn from a shared key, so an acceptor promises a ballot to one
proposing **node**, and a node proposes one value per ballot — its own acceptor is the gate every
proposal from it passes, however many it runs for the slot at once. An acceptor **never forgets** a
promise: its memory outlives the commit. And a commit records the ballot it was decided at
(`consensus/decided/{slot}`); a ballot at or below it is refused, and once a node sees that decision
is over — its lease expired, or a lock released it — a new decision ignores acceptances at or below
it, the previous decision's. A node that has the floor but not yet the commit ignores nothing.

Committed values are written to `consensus/committed/{slot}` and anti-entropy-synced to
late joiners automatically via the existing KV mechanism.

#### API

```rust
use mycelium::{ConsensusConfig, ConsensusResult, LocalDurability};
use bytes::Bytes;

// Every node that should vote calls this once (the `mycelium` binary does, after `start()`).
let _listener = agent.consensus().start_consensus_listener(ConsensusConfig::default());

// Propose within a group — blocks until quorum or timeout.
let mut cfg = ConsensusConfig::default();
cfg.max_ballots = 5;   // quorum_size stays 0: a majority of the group
match agent.consensus().group_propose("workers", "coordinator", Bytes::from("node-7"), cfg).await {
    ConsensusResult::Committed { slot, value, ballot, .. } => {
        println!("committed: {} = {:?} @ ballot {}", slot, value, ballot);
    }
    ConsensusResult::Timeout { ballots_tried, votes_last_ballot, quorum_required, .. } => {
        println!("no quorum after {} ballots; last ballot got {}/{} votes",
                 ballots_tried, votes_last_ballot, quorum_required);
    }
    ConsensusResult::Superseded { slot, ballot } => {
        // The slot was decided for another value — another proposer committed first, or this
        // proposal carried a value a quorum had already accepted (2.30.0). Read what was decided:
        if let Some(v) = agent.consensus().consensus_get(&slot) {
            println!("superseded at ballot {}: {:?}", ballot, v);
        }
    }
    ConsensusResult::ElectorateUnavailable { observed_members, declared_min, .. } => {
        // This node cannot see an established electorate (2.14.0): an empty roster, or fewer
        // members than a fresh MembershipIntent declares. Not a vote against — no ballot ran.
        eprintln!("no electorate: saw {observed_members}, declared min {declared_min}");
    }
    // `ConsensusResult` is `#[non_exhaustive]` (2.14.0). A variant this build does not know
    // is *not committed* — fail closed, never treat the unknown arm as success.
    _ => eprintln!("consensus: unrecognised outcome — treating as not committed"),
}

// `Committed` says what the electorate decided, not what is on this node's disk. Ask a receipt verb for that —
// `cluster_propose_receipt`, `group_propose_receipt`, `cross_group_propose_receipt`, `exclusive_propose_receipt`:
let cfg = ConsensusConfig::default();
match agent.consensus().group_propose_receipt("workers", "shift", Bytes::from("early"), cfg).await {
    Ok(receipt) => match receipt.local_durability {
        LocalDurability::OnDisk => {}            // forced to fdatasync, in every SyncMode
        LocalDurability::NotConfigured => {}     // no [persistence] here: nothing was promised
        LocalDurability::Unknown(_) => {}        // this node's log has not answered yet: neither durable nor failed
        // Committed cluster-wide and applied here, but this node did not establish it on disk
        // (writer stopped, disk error; logged at error). After a restart its peers repair it.
        other => eprintln!("slot {} committed, not on this node's disk: {other:?}", receipt.slot),
    },
    Err(refused) => eprintln!("not committed, or unknown: {refused}"),
}
// The gateway's `consistent/set` and `cross_group_propose` answer the same receipt as "local_durability":
// "on_disk" · "not_configured" · "failed" (+ "local_durability_error") · "unknown" (+ "local_durability_detail").

// System-wide proposal (all known peers vote).
let _ = agent.consensus().cluster_propose("global/epoch", Bytes::from("42"), ConsensusConfig::default()).await;

// Watch a slot: holds what `consensus_get` reads, and fires on a decision, a renewal and a release (not at a lease's end).
let mut rx = agent.consensus().consensus_rx("coordinator");

// Quorum trust slices (SCP §3.1). With `use_trust_slices: true` this proposer counts only
// votes from the declared set — the fixed eligible voter set a safety-sensitive profile needs.
// (The quorum *size* is unchanged; slice-based intersection is not implemented.)
agent.consensus().declare_trust("workers", &[peer_a, peer_b]);
let slices = agent.consensus().group_trust("workers");
```

#### Key design decisions

| Decision | Rationale |
|---|---|
| Ballot numbering (SCP §6.2) | Monotonic counter at `consensus/ballot/{slot}`, kept across commits; `consensus/decided/{slot}` records the ballot a commit was decided at — a floor acceptors refuse at or below (2.30.0) |
| Prepare phase (2.30.0) | A proposer asks a quorum what it has accepted before proposing, and carries the highest-ballot value reported — the property that keeps two concurrent proposers from committing different values |
| Group-scoped votes | Votes are broadcast to the group, but only the proposer counts them and commits. If it crashes after a quorum accepted, the next proposer's prepare phase learns the accepted value and finishes it |
| Proposer self-votes | Proposer always counts as one voter; no listener required for single-node quorum |
| LWW commit idempotency | Two simultaneous commits of the same value are safe; higher-ballot commit wins via LWW timestamp |
| Optimistic commit / converged-holder | Before 2.30.0 `group_propose` committed against a node's *local* committed view, so under gossip lag two proposers could both return `Committed`; the prepare phase prevents that when the two quorums intersect, and it remains possible across an electorate change ([§ What a successful election means](#what-a-successful-election-means)). Only the LWW-by-HLC **converged** value (`live_committed_value`) is authoritative — confirm the holder there; don't treat a `Committed` return as exclusive on its own. This is why locks fence on the commit HLC (see [the two rules](#the-two-rules-that-make-it-correct)) |
| No ordering log | Each slot is an independent KV entry (CASPaxos-style); no WAL required |
| Signing | With `tls` feature: all consensus payloads are Ed25519-signed; forged ballots are dropped. Without: trusted-domain only; Byzantine fault tolerance is out of scope |

`quorum_size = 0` uses `floor(N/2) + 1` (simple majority). `phase1_timeout` is tunable via
`ConsensusConfig`. So is `rival_wait`: how long, in all, a proposal may wait for other proposers. Give it what is left
of your own deadline; the `max_peers` cap is a `GossipConfig` field.

---

## Reference — the opt-in consistency & ordering overlay

*Moved from the repo README (2026-07-10): `consistent_set`/`consistent_get`, the distributed lock, leader election, the durable log + consumer groups, reliable delivery.*

Mycelium's thesis is **consistency as a service, not a foundation** — the epidemic substrate
is always fast; stronger guarantees are opt-in per operation. The overlay layer surfaces these
as first-class APIs without touching the gossip core.

#### When several propose at once

A proposer that loses a ballot to another stands back, for at most half a second, so that the other can finish. One that
has no ballot left reads the slot, and waits up to `phase1_timeout` (5 s by default) to hear what the other decided. So of
several callers of `elect_leader` or `consistent_set`, one wins and the rest are told who, or what, did.

`Timeout` (`504` from the gateway) is what is left when nobody was decided in that time. It is rare, less so on overloaded
machines, and takes about 5 s to arrive. A leader whose renewal was not decided hears it too, and leads until its earlier lease ends. It means nobody is known to have won. It does not mean your value lost. **Trying again is right**: for an election
or a lock nothing else is needed, and for a value of yours, read the slot first. A caller that cannot wait that long sets
`rival_wait` in `ConsensusConfig`, and then hears `Timeout` more often. `LockService::lock` tries again for you, within its
`wait`. A single try (`try_lock`, `distributed_lock`, the gateway's lock route) waits for other acquirers at most 1 s in
all, 1.5 s with the pauses between its ballots. When many try at the same moment, each of them can hear `Timeout` and nobody hold the lock: try again, or use `lock` with a `wait`.

#### Consensus KV (`consistent_set` / `consistent_get`)

Runs a prepare and a voting round before writing. When two callers race with **different** values for one key
and their quorums intersect, at most one sees `Ok(())`; the other gets `Err(Superseded)` — the later proposer
found the earlier's value already committed, or accepted by a quorum, which it then committed in its own place —
or `Err(Timeout)`. A timeout does not mean your value lost: before it answers one, a proposal reads the slot, and a
value of yours that another proposer committed is `Ok(())`; but the decision may still land later, so read
`consistent_get`. Two callers writing the **same** value can both see `Ok(())`. Across an electorate change,
or against proposers older than 2.30.0, none of this is guaranteed
([§ What a successful election means](#what-a-successful-election-means)).

`consistent_get` is a **local read** — it returns the latest committed value that has
anti-entropy-propagated to this node, which may lag by up to one gossip round. This is
suitable for leader election and distributed locks where HLC-based fencing tokens protect
against lower-ballot writers; it is not a substitute for linearizable reads.

```rust
// Any node can write — Ok(()) only if YOUR value was decided; Err(Superseded) means another caller's was
agent.consensus().consistent_set("config/endpoint", &b"https://api.v2/"[..]).await?;
let val = agent.consensus().consistent_get("config/endpoint"); // local read, eventually consistent
```

#### Distributed Lock (`distributed_lock`)

Consensus-backed named lock. The returned `LockGuard` releases (tombstones the lock key)
on drop. The `token` field is a monotonic fencing token drawn from the commit's HLC (not the
ballot, which can regress under gossip lag — see the fencing-token discipline above).

```rust
let guard = agent.consensus().distributed_lock("job-42", Duration::from_secs(30)).await?;
println!("fencing token: {}", guard.token);
// exclusive work here
drop(guard); // or guard.release()
```

#### Leader Election (`elect_leader`)

Election per group. If this node loses it reads the committed winner and returns
that `NodeId` — so all nodes converge on the same answer.

```rust
let leader = agent.consensus().elect_leader("shard-0").await?;
if leader == *agent.node_id() {
    // I won — start serving shard-0, and call elect_leader again every ~10 s to renew
}
```

**A leadership is leased, not permanent** (since 2.32.0). It lapses
`DEFAULT_LEADER_LEASE` (30 s) after its commit unless the leader calls again — re-electing while the
lease is live re-commits the same value and refreshes it — so a leader that dies stops being reported
once its lease runs out, and the next election decides afresh. Until 2.32.0 the commit was permanent and
a dead leader was named for ever: a role that escaped evaporation, which the philosophy's corrected
litmus rules out. 30 s is the default anti-entropy interval (a lease shorter than that can lapse on a
node before the node has seen it) and the lease the log-consumer claim and the gateway lock default to.

**Lead until `deadline`, and not for a term counted from your call.** The lease may have begun with an earlier call: when a
first one ended in `Timeout`, a second can commit what the first proposed, and its lease counts from the first.
`Leadership::deadline`, from `elect_leader_receipt`, is a monotonic instant that is never past the end of the lease that was
decided; `is_over()` reads it, and `expires_at_ms` is that end on the wall clock.

```rust
let l = agent.consensus().elect_leader_receipt("shard-0").await?;
while l.leader == *agent.node_id() && !l.is_over() { /* one unit of work, fenced on l.epoch; renew well before */ }
```

```rust
use mycelium::LeaderTerm;
use std::time::Duration;
let c = agent.consensus();
let l = c.elect_leader_with("shard-0", LeaderTerm::Lease(Duration::from_secs(10))).await?; // a shorter term
c.release_leadership("shard-0").await;                                 // step down deliberately
c.elect_leader_with("ledger", LeaderTerm::Permanent).await?;          // permanence, by asking for it
```

`release_leadership` writes a **release marker** for the leadership's lineage: every node reads the group
as leaderless, the next election sets the old leader's acceptance aside instead of re-electing it from the
acceptors' memory, and a renewal of that leadership still in flight is ended too (a renewal keeps its lineage).
A permanent leadership has the release path too; what it lacks is a lapse. `release_leadership` is awaited and
returns `true` once the marker is **on stable storage**; it returns `false`, writing nothing, when this node does
not read a live leadership of its own (one it originally proposed). A release can never end another node's
leadership, or a later one of this node's: it names its lineage, not a ballot.

**Locks know their deadline.** A `LockGuard` exposes `expires_at_ms()` — the lease's end on the wall clock every
node judges it by — and `deadline()` / `is_expired()`, a **monotonic** local bound (the end of the lease
that was decided, by the rule a `Leadership` has) by which the holder must stop whatever any clock says. A guard is never issued past its deadline. Fence the
resource on `token` regardless. How a decision, its window and its end are recorded is in
[`docs/design/lock-lifecycle.md`](../design/lock-lifecycle.md): one record per decided ballot, read by the highest
ballot, so a window always travels with its decision and an adoption keeps the holder's window.

Over HTTP: `POST /gateway/overlay/elect` takes `ttl_secs` (default 30, clamped to 1–3600) or `"permanent": true`. It
answers `leader`, `epoch` (a decimal string), `basis`, `expires_at_ms` and `lease_ends_in_ms`. The last counts **from when the
node received the request**: add it to the moment you sent it, and the sum is not past the lease's end, with two exceptions: the
node's clock was set back while it answered, or the client's machine slept since, which stops a monotonic clock on most systems. Both are `null` for
a permanent leadership. In the SDKs: `elect_leader_receipt`, `electLeaderReceipt`.
`DELETE /gateway/overlay/elect/{group}` steps the gateway's node down (`200 {"ok": true}` once durable, `404
not_leader` when nothing was released, `500 release_unrecorded` when the release was applied and gossiped but the
WAL did not acknowledge it). Both need `consensus:write`, which is **node-wide**: any principal holding it can step this
node down from any group it leads, or make its leadership permanent.

#### Ordered Durable Log (`append` / `scan_log` / `subscribe_log`)

HLC-keyed entries written to the gossip KV under `log/{stream}/{hlc:016x}`. Lexicographic
key order equals causal time order.

```rust
// Producer
let cursor = agent.kv().append("events", b"order-placed");

// Consumer — one-shot scan
let entries = agent.kv().scan_log("events", 0, u64::MAX);

// Live subscriber — mpsc channel, each entry handed on as it lands in this node's store
let mut rx = agent.kv().subscribe_log("events", 0);
while let Some(entry) = rx.recv().await {
    println!("{} {:?}", entry.hlc, entry.value);
}

// Trim old entries
agent.kv().compact_log("events", checkpoint_hlc);
```

A live subscription hands on **every entry at or after `since` once**. The backlog, and each batch after it,
is in `(hlc, key)` order; an entry that arrives late — a peer's append at the same stamp, or one stamped below
the last delivered, from a lagging writer or a healed partition — is delivered when it arrives, so across batches
the order is arrival order and a stamp can be lower than the one before (engineering review ER8; until it, both
were skipped). `since` is a floor, not a resume token: resume from the highest stamp you handled, inclusive, and
expect its entries again. The subscription ends when its receiver is dropped or the node shuts down; it holds one
key suffix per live entry at or after `since`, which `compact_log` shrinks. A group consumer has a persisted
position instead and does not deliver a late entry that sorts before it
([what is proven](../operations/what-is-proven.md#log-group-skips-a-late-row)).

#### Consumer Groups (`subscribe_log_group`)

At most one consumer per group advances at a time. The group's position — the last entry handed on, as
`(hlc, key)`, the order `scan_log` sorts by, so two entries sharing an HLC are both delivered — is persisted in
the gossip KV (`clog/{stream}/{group}/cursor`, with an HLC one below the entry's at `clog/{stream}/{group}/offset` for older
nodes) so any node can take over if the current holder fails. It is recorded **after** the entry is handed on:
in process, once the entry is in the receiver's channel (capacity 64, so entries queued when the receiver is
dropped are lost to the group); at the gateway, once its stream hands the entry to the HTTP connection (post-360
row E).

```rust
let mut rx = agent.kv().subscribe_log_group("events", "workers").await;
while let Some(entry) = rx.recv().await {
    process(&entry);
    // the position was recorded when this entry entered the channel, not when process() returned
}
```

**A group has one active consumer, on one node or on several.** At the gateway a stream **ends when its consumer's lease does**,
without an error, and the worker subscribes again ([the loop](10-language-bridges.md)). Two things to know: for up to 30 s after a
renewal was cut off nobody may hold the claim, and no entry is delivered; and the position says what was handed to the connection,
so an entry lost on the way to a client is not delivered again. A consumer that goes, or whose node shuts down, releases its claim. A
shutdown waits for a claim that is just being decided: a second at most, and never more than half of the shutdown's timeout. What
it waits is taken from the time the write-ahead log and the journals have at the end. One that takes longer, which a timeout under 2 s makes
likelier, can be carried through by another node's proposer after the node has gone, and stands for its lease then, up to 30 s. Of two
nodes, the one left has no majority until it has given the other up (17 s in a test, where three nodes took 1.3 s to hand over): run three
where the next consumer has to take over quickly.
**A client that vanishes without closing its connection** holds it until the gateway's system gives the connection up, on Linux about
15 minutes by default, and the position moves past what is sent to it meanwhile. After a hand-over the next consumer starts from the position **its**
node has: one that has not reached it yet repeats entries. Make the work idempotent by the entry's key, and read what must not be
missed with `scan_log`.

#### Reliable Delivery (`emit_reliable`)

Send a payload to a specific node and wait for an explicit application-level ACK (the
receiver calls `rpc_respond`). Returns `AckResult::Acknowledged` or `AckResult::Timeout`.

```rust
let ack = agent.service().emit_reliable(target, "task.assign", payload, Duration::from_secs(5)).await;
```
