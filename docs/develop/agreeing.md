---
theme: develop
---

# Agree where only one answer may stand

```mermaid
sequenceDiagram
  accTitle: Three nodes agree on one leader, and a number protects the work
  accDescr: The north depot asks the members of its group to agree that it leads. Two of three agree, so it is decided, and it gets a number. It works with that number. Later another depot leads with a higher number, and the work refuses the old one.
  participant N as north depot
  participant G as the group, 3 members
  participant W as the van's diary
  N->>G: may I lead?
  G->>N: decided, number 41
  N->>W: write, number 41
  Note over G: later the south depot leads, number 57
  W-->>N: a late write with 41 is refused
```

## What it is

Most of Mycelium does not wait for anyone. Where only one answer may stand, you can ask a group of nodes to agree, and the
answer counts when more than half of them have taken it. This is called
[consensus](../guide/00-concepts.md#consensus). There is no special server for it. The members of the group do it
themselves, for each question on its own.

On top of it are three things you will use: a value that is decided, a leader, and a lock.

## Why it matters

Two depots in Riverside both send van 3 out on Saturday at nine. With [shared state](sharing-state.md) alone, both would
write their plan, the later one would win, and the first driver would not be told. With a lock, one depot gets the van and
the other hears that it is taken.

## When to use it, and when not

| You want | Use |
|---|---|
| one value that everybody will accept | `consistent_set` |
| one leader for a group | `elect_leader_receipt` |
| to be alone with something for a short time | `locks().with_lock` |
| to take it now or go on without it | `locks().try_lock` |
| each job done by one of many workers | [a queue or a board](README.md#which-way-to-share-work), not a lock |
| state that may be a moment old | [shared state](sharing-state.md) |
| many entries in an order | [a log](logs-and-schemas.md) |

It costs several messages and up to a second or so each time. It is made for choosing a leader or changing a setting, not
for something you do a hundred times a second. And when more than half of the group cannot be reached, it decides nothing.
Shared state goes on in that case.

## How

### Let every node take part

A node votes only if it listens. Call this once after `start()`, and keep the handle:
`agent.consensus().start_consensus_listener(ConsensusConfig::default())`. The `mycelium` program does it for you.

### Know who votes

| For | Who votes |
|---|---|
| a leader | the members of the group you name |
| a value or a lock | [the fixed list of voters](#fix-who-may-vote) if the fleet has one; otherwise every node that the caller sees at that moment |

### Decide a value

<!-- snippet: tests/develop_pages.rs#agree-value -->
```rust title="tests/develop_pages.rs"
use mycelium::ConsistencyError;

match agent.consensus().consistent_set("market/opening", Bytes::from_static(b"09:00")).await {
    Ok(()) => {}                                // this value was decided
    Err(ConsistencyError::Superseded) => {}     // another value was decided: read it
    Err(ConsistencyError::Timeout { .. }) => {} // nobody knows: it may still be decided. Read, then try again
    Err(other) => return Err(other.into()),     // nothing was decided, and the error says why
}
let opening = agent.consensus().consistent_get("market/opening");
```

`consistent_get` reads your own copy. It can be a moment behind.

### Choose a leader

The members of a group choose, so join it first. A group that nobody has joined is refused; a node never decides alone
because it cannot see the others.

<!-- snippet: examples/coordination_integrity.rs#elect -->
```rust title="examples/coordination_integrity.rs"
agent.mesh().join_group(RING);

let leadership = agent.consensus().elect_leader_receipt(RING).await
    .expect("an established electorate elects");
```

The answer says more than a name:

- `basis` is `Decided` if this node's own proposal was accepted, and `Observed` if it read the result of another. To follow
  a leader, both are good.
- `epoch` is a number that only rises from one leader to the next.
- `deadline` is when it ends. A leader leads for 30 seconds unless you ask for another time. To stay, ask again well
  before that, every ten seconds for example. Look at `is_over()` while you work, and do not count from your own call.

`release_leadership` steps down at once. `LeaderTerm::Permanent` gives a leadership with no end: if that node dies, it is
named as leader until somebody releases it.

### Be alone with something

<!-- snippet: tests/develop_pages.rs#lock -->
```rust title="tests/develop_pages.rs"
let locks = agent.consensus().locks();
let lease = Duration::from_secs(30);      // the lock ends by itself after this time
let patience = Duration::from_secs(10);   // how long to wait for it

let token = locks.with_lock("van-3", lease, patience, |guard| {
    let token = guard.token;              // give this number to whatever the work writes to
    async move { token }
})
.await?;
```

The lock is given back when the work ends, also when it fails. If the node dies, the lock ends after the lease. Choose a
lease well above the time the work needs.

### Protect the thing itself

A program can stop for a minute and wake up in the belief that it still leads. No lock can prevent that. So give the number
(`epoch` or `token`) with every write, and let the thing that is written to refuse a lower one. This is the step that makes
it safe, and it is in your code:

<!-- snippet: examples/coordination_integrity.rs#fenced-resource -->
```rust title="examples/coordination_integrity.rs"
struct FencedResource {
    highest_seen: u64,
    writes:       Vec<String>,
}

impl FencedResource {
    fn new() -> Self { Self { highest_seen: 0, writes: Vec::new() } }

    /// Accept a write only from a token at least as high as the highest honoured so far.
    fn write_fenced(&mut self, token: u64, what: &str) -> Result<(), String> {
        if token < self.highest_seen {
            return Err(format!(
                "refused: token {token} is stale (already honoured {})", self.highest_seen));
        }
        self.highest_seen = token;
        self.writes.push(what.to_string());
        Ok(())
    }
}
```

Then a late writer is stopped:

<!-- snippet: examples/coordination_integrity.rs#stale -->
```rust title="examples/coordination_integrity.rs"
let stale = leadership.epoch - 1;
match resource.write_fenced(stale, "dispatch: van-3 → SOUTH depot") {
    Err(why) => println!("   {why}"),
    Ok(()) => panic!("REGRESSION: a stale token was honoured — the resource is not fenced"),
}
```

### Let two groups both agree

Some decisions need the consent of several groups. Here more than half of the north depots and more than half of the south depots must
agree (`0.5` means more than half):

<!-- snippet: examples/coop/src/bin/consensus.rs#two-groups -->
```rust title="examples/coop/src/bin/consensus.rs"
let both = vec![
    GroupQuorum { group: "north".into(), quorum: 0.5, veto: false },
    GroupQuorum { group: "south".into(), quorum: 0.5, veto: false },
];
let r1 = depots[0].agent.consensus()
    .cross_group_propose("donation/cross-bloc-42", Bytes::from_static(b"accept:5000kg"),
                         both, robust())
    .await;
```

With `ConsensusConfig::committed_lease_secs` a decision ends by itself after a time, and the question is open again.

### Ask for a spread

A group can require that its votes come from several places, such as two zones. Set it in
[`topology_policies`](../reference/configuration.md#topology_policies) with `enforcement = "Hard"`. If the votes come from
too few places, the answer is `TopologyUnsatisfied`. An operator can lift this rule for a group
([what to do](../operate/diagnosing.md#consensus-refused--topology_unsatisfied)).

### Fix who may vote

A plain group changes as nodes come and go. Each node counts the members that it sees, and two nodes that see different
members can each find a majority. If a second winner would do real harm, fix the list of voters. Such a list is called an
electorate.

1. Turn on [`persistence`](../reference/configuration.md#persistence) on every member. Without it a node is refused, since
   it would forget its votes at a restart.
2. Let each member join the group and listen.
3. On one member, call `declare_electorate("ledger-council", true)`. Every member must accept. `true` makes this
   list the one that decides every lock and every value in the fleet; only one group can be that.
4. Set [`consensus_require_electorate`](../reference/configuration.md#consensus_require_electorate)` = true` on every node.
   Then a lock, a leader or a value outside an electorate is refused.

From then on the list does not change. A group of three can lose one member, and a group of five can lose two. One that has
lost more than that decides nothing again, and there is no repair. To change the members, move to a new group while the old
one still has its majority:

| Step | On | Call | Over HTTP: `POST /gateway/govern/electorate` with |
|---|---|---|---|
| 1. Name the new group and the old one | a member of the new group | `declare_successor_electorate(new, &[old])` | `group`, `predecessors` |
| 2. Close the old group | a member of the old group | `retire_electorate(old, new)` | `group`, `retire_to` |
| 3. Carry its decisions over | a member of the new group | `complete_migration(new)` | `group`, `complete` |

The new group decides nothing until step 3 is done. If step 3 is cut off, run it again. If the two groups share a member,
first set [`consensus_record_acceptance_group`](../reference/configuration.md#consensus_record_acceptance_group)` = true` on
every member of both. An old group that has moved into another group instead can be left behind with
`drop_predecessor`; nothing of it is carried over. With `force` the same call also gives up a group whose majority is gone.
Then you vouch for that yourself: if the old majority is alive after all, two values can be decided.

**A member whose disk is lost must never come back empty under the same name.** It would have forgotten its votes, and a
second value could be decided. Bring it back with its latest data, or remove it for good
([the two ways](../operations/cert-rotation.md#a-member-that-goes-down-restore-it-with-its-state-or-retire-it--never-reissue-it-empty)).

## Limitations

- **Limitation:** to win is not to stay alone. Another node can lead while you still believe that you do. Only the
  [number at the resource](#protect-the-thing-itself) prevents a double effect
  ([the supported profile](../threat-model.md#7-safety-sensitive-agreement-the-supported-profile)).
- **Limitation:** outside an electorate, two values can be decided for one question while the members of a group change
  ([the supported profile](../threat-model.md#7-safety-sensitive-agreement-the-supported-profile)).
- **Limitation:** an electorate that has lost its majority cannot be repaired
  ([what is proven: a lost majority](../operations/what-is-proven.md#disaster-recovery-electorate-lost-majority)).
- **Limitation:** `Timeout` does not mean that your value lost. It may have been decided, or may still be. For a lock or a
  leader, try again. For a value, read first
  ([consensus](../features/consensus-electorates.md#what-it-guarantees-and-what-it-does-not)).
- **Limitation:** a lease is judged by the clocks of the nodes. Keep them together
  ([what is proven: leases and clocks](../operations/what-is-proven.md#lease-holds-under-clock-skew)).

## Examples that show this

- [Agree who steers the battery](../examples/battery-dispatch.md): three nodes fix who may vote, choose a leader, share a lock, and
  lose a member.
- [Six food pickups](../examples/redistribution-cn.md#step-5): each pickup is given once, and a second award is refused. One
  hub decides there, so no vote is needed; that page says what two hubs would need.
- <a id="coordination-integrity"></a>[`coordination_integrity`](../../examples/coordination_integrity.rs): a group without
  members is refused, a leader is chosen, and a late writer is stopped. Run `cargo run --example coordination_integrity`.
- [`distributed_lock`](../../examples/distributed_lock.rs): three nodes want one lock, and the thing they write to checks the
  number. Run `cargo run --example distributed_lock`.
- [`consensus`](../../examples/coop/src/bin/consensus.rs): two groups agree, a group without voters does not, and a decision
  ends by itself. Run `cargo run -p mycelium-coop-examples --bin consensus`.
- [`tests/overlay`](../../tests/overlay/README.md): the same calls over HTTP, from Python, against three nodes. Run
  `make test-overlay`; it needs Docker.

## Reference

- [Consensus, electorates, locks and leadership](../features/consensus-electorates.md): every outcome, its counters and its
  settings.
- [`ConsensusHandle`](../../src/agent/consensus_handle.rs) and [`LockService`](../../src/agent/lock_service.rs): every call.
- [Why the library's own queue, board and wiki do not use this lock](../design/coordination-approaches.md).
