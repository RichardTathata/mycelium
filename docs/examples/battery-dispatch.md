---
source: examples/battery_dispatch.rs
scene: docs/examples/scenes/battery-dispatch.scene.jsonl
chapter: 4
themes: [develop, operate]
capabilities: [AG1, AG2, AG3, AG4, AG5]
patterns: [P8, P9]
ci: "✓"
---

# Agree who steers the battery, and let the battery check

## In brief

Riverside has one large battery. At noon the school's roof wants to fill it, and the bakery wants to save its charge for
the night. If both give orders, the battery does one thing and then the other, and is empty when the ovens start.

There is no boss to ask. The roof, the bakery and the kitchen each run a node, and the three nodes decide together. For
this they need to agree first on one thing: who has a vote.

In this example you will:

- see a lock refused, because nobody has said who decides;
- fix a list of three voters, and choose a dispatcher;
- hand a lock from one node to another, and see the battery refuse an order from before;
- let two feeders decide together, each with its own say;
- stop one of the three, and see the other two still decide.

<div class="flow-player" id="battery-flow"
     data-flow-renderer="generic"
     data-flow-scene="examples/scenes/battery-dispatch.scene.jsonl"
     data-flow-label="Three nodes form a council, choose a dispatcher, and the battery refuses an old order">
<p>On the documentation site an animated diagram plays here. The figure below shows the same six steps.</p>
</div>

```mermaid
flowchart LR
  accTitle: Three nodes decide who steers the battery
  accDescr: The bakery asks for the battery before anybody has said who decides, and is refused. The three nodes form a council and choose the roof. The roof holds the lock, then the bakery. The battery refuses an old order of the roof. At last the kitchen stops, and the other two still decide.
  c_r(("roof"))
  c_b(("bakery"))
  c_k(("kitchen"))
  c_x[("battery")]
  c_b --x|"① no council (refused: ElectorateNotGoverned)"| c_k
  c_r -->|"② the council: propose"| c_b
  c_r -->|"② the council: propose"| c_k
  c_b -->|"② the council: vote"| c_r
  c_k -->|"② the council: vote"| c_r
  c_r -->|"③ a dispatcher"| c_b
  c_r -->|"③ a dispatcher"| c_k
  c_r -->|"④ one at a time"| c_x
  c_b -->|"④ one at a time"| c_x
  c_r -.-x|"⑤ too late (superseded)"| c_x
  c_b -->|"⑥ two of three: propose"| c_r
  c_r -->|"⑥ two of three: vote"| c_b
```

[How to read the diagrams](reading-the-diagrams.md) explains the shapes and colours.

## Run it

You need a Rust toolchain (the repository pins it in `rust-toolchain.toml`) and permission to open loopback sockets.
From the repository root:

```bash
cargo run --example battery_dispatch
```

**You should see:**

<!-- output: examples::battery_dispatch -->
```text
[bakery] wanted the battery: refused, since nobody has said who decides
[council] 3 members, and the list is fixed
[council] the roof steers the battery, and the kitchen knows it
[battery] charge, then stop charging: two holders, one after the other
[battery] refused an order from before: this order is out of date
[kitchen] reads the limit: 40 kW
[feeders] north and south both agree to connect on Saturday
[council] the kitchen is off, and two of three still decide: reserve 10 kWh
All assertions passed: the council decided, and the battery checked.
```

## What this run shows, and what it does not

**What it asserts.** The run stops with an error unless each of these holds. Before the council exists, the lock is
refused. All three members accept the list. The kitchen is told the same dispatcher as the roof. While the roof holds the
lock, the bakery is told that somebody else has it, and the next holder has a higher number. The battery refuses the older number. The
kitchen reads the limit that the roof set. Both feeders agree. With the kitchen off, one more value is decided.

**What is a stand-in.** The three nodes run in one process, each with its own port and its own directory on disk. The
battery is a small object in the program that remembers one number.

**What was in force.** `consensus_require_electorate` is on, so nothing exclusive is decided outside the council.
Persistence is on, as a member of a council must not forget its votes. The nodes talk without certificates, on one machine.

**What it does not exercise.**

- **Limitation:** a dispatcher with power. The battery obeys whoever holds the lock, leader or not. The run chooses a leader and
  does not use it for the battery ([choose a leader](../develop/agreeing.md#choose-a-leader)).
- **Limitation:** a proof of who voted how. The record of a decision carries no votes, and a member of the fleet could
  write a false one ([agreement: what it guarantees](../features/consensus-electorates.md#what-it-guarantees-and-what-it-does-not)).
  The battery's own check is what protects it.
- **Limitation:** a council that loses two of its three members. It decides nothing again, and cannot be repaired
  ([what is proven: a lost majority](../operations/what-is-proven.md#disaster-recovery-electorate-lost-majority)).
- **Limitation:** a change of members. That is a move to a new council
  ([fix who may vote](../develop/agreeing.md#fix-who-may-vote)).
- **Limitation:** a network that is cut in two ([agreement](../develop/agreeing.md#limitations)).

## Walkthrough

### ① No council, no decision

<a class="flow-step" id="step-1" href="#battery-flow" data-flow-step="1">▶ Show this step</a>

Each node is told to refuse what only one may have, unless a fixed list of voters decides it:

<!-- snippet: examples/battery_dispatch.rs#node -->
```rust title="examples/battery_dispatch.rs"
let port = ports::alloc_port();
let mut config = GossipConfig::default();
config.bind_port = port;
config.bootstrap_peers = nodes.iter().map(|n| n.node_id().clone()).collect();
config.persistence = Some(PersistenceConfig::new(disk.join(name))); // a vote must not be forgotten
config.consensus_require_electorate = true; // no lock, leader or value without a council
let node = Arc::new(GossipAgent::new(NodeId::new("127.0.0.1", port)?, config));
node.start().await?;
listeners.push(node.consensus().start_consensus_listener(ConsensusConfig::default())); // this node votes
```

So the bakery's own node says no, before anything is sent:

<!-- snippet: examples/battery_dispatch.rs#refused -->
```rust title="examples/battery_dispatch.rs"
let early = bakery.consensus().distributed_lock("battery", Duration::from_secs(20)).await;
assert!(matches!(early, Err(ConsistencyError::ElectorateNotGoverned { .. })), "no council, no lock");
println!("[bakery] wanted the battery: refused, since nobody has said who decides");
```

### ② The council

<a class="flow-step" id="step-2" href="#battery-flow" data-flow-step="2">▶ Show this step</a>

Such a list of voters is called an electorate. Every member must accept it. The `true` says that this council also
decides every lock and every shared value of the fleet.

<!-- snippet: examples/battery_dispatch.rs#council -->
```rust title="examples/battery_dispatch.rs"
for node in &nodes {
    node.mesh().join_group(COUNCIL);
}
until("each node sees three members", || nodes.iter().all(|n| n.mesh().group_members(COUNCIL).len() == 3)).await;
let council = roof.declare_electorate(COUNCIL, true).await?;
assert_eq!(council.members.len(), 3, "every member has accepted the list");
println!("[council] {} members, and the list is fixed", council.members.len());
```

### ③ A dispatcher

<a class="flow-step" id="step-3" href="#battery-flow" data-flow-step="3">▶ Show this step</a>

<!-- snippet: examples/battery_dispatch.rs#leader -->
```rust title="examples/battery_dispatch.rs"
let chosen = leader(roof).await?;
let seen = leader(kitchen).await?;
assert_eq!((&chosen.leader, chosen.basis), (roof.node_id(), LeadershipBasis::Decided));
assert_eq!(seen.leader, chosen.leader, "the kitchen asks later and is told the same name");
println!("[council] the roof steers the battery, and the kitchen knows it");
```

The roof leads for thirty seconds and would have to ask again to stay. Two things are decided in the same way. One is a
limit that every node reads the same:

<!-- snippet: examples/battery_dispatch.rs#limit -->
```rust title="examples/battery_dispatch.rs"
decide(roof, "battery/limit", "40 kW").await?;
until("the kitchen reads the limit", || kitchen.consensus().consistent_get("battery/limit").is_some()).await;
assert_eq!(kitchen.consensus().consistent_get("battery/limit").as_deref(), Some(&b"40 kW"[..]));
println!("[kitchen] reads the limit: 40 kW");
```

The other needs the consent of two groups. `0.5` means more than half of each:

<!-- snippet: examples/battery_dispatch.rs#feeders -->
```rust title="examples/battery_dispatch.rs"
let both = vec![
    GroupQuorum { group: "feeder-north".into(), quorum: 0.5, veto: false },
    GroupQuorum { group: "feeder-south".into(), quorum: 0.5, veto: false },
];
let joined = roof.consensus().cross_group_propose("feeders/saturday", "connect them".into(), both, patient()).await;
assert!(matches!(joined, ConsensusResult::Committed { .. }), "both feeders agree: {joined:?}");
println!("[feeders] north and south both agree to connect on Saturday");
```

### ④ One at a time

<a class="flow-step" id="step-4" href="#battery-flow" data-flow-step="4">▶ Show this step</a>

A lock comes with a number, and each later holder gets a higher one. The holder sends it along with every order.

<!-- snippet: examples/battery_dispatch.rs#lock -->
```rust title="examples/battery_dispatch.rs"
let locks = roof.consensus().locks();
let first = locks.lock("battery", Duration::from_secs(60), Duration::from_secs(20)).await?;
let second = loop {
    match bakery.consensus().distributed_lock("battery", Duration::from_secs(20)).await {
        Err(ConsistencyError::Timeout { .. }) => continue, // nobody knows: ask again
        other => break other,
    }
};
assert!(matches!(second, Err(ConsistencyError::Superseded)), "the roof has the lock, so the bakery does not");
let old = first.token;
battery.order(old, "charge")?;
first.release();

let next = bakery.consensus().locks().lock("battery", Duration::from_secs(20), Duration::from_secs(20)).await?;
assert!(next.token > old, "a later holder has a higher number");
battery.order(next.token, "stop charging")?;
```

### ⑤ The battery checks

<a class="flow-step" id="step-5" href="#battery-flow" data-flow-step="5">▶ Show this step</a>

A program can stop for a minute and wake up in the belief that it still holds the lock. No vote can prevent that. So the
battery looks at the number itself:

<!-- snippet: examples/battery_dispatch.rs#battery -->
```rust title="examples/battery_dispatch.rs"
/// The battery. It trusts nobody's word that they are in charge: it remembers the highest number it has seen.
#[derive(Default)]
struct Battery {
    highest: u64,
    orders:  Vec<&'static str>,
}

impl Battery {
    fn order(&mut self, token: u64, what: &'static str) -> Result<(), &'static str> {
        if token < self.highest {
            return Err("this order is out of date");
        }
        self.highest = token;
        self.orders.push(what);
        Ok(())
    }
}
```

<!-- snippet: examples/battery_dispatch.rs#late -->
```rust title="examples/battery_dispatch.rs"
let late = battery.order(old, "charge at full power");
assert_eq!(late, Err("this order is out of date"));
assert_eq!(battery.orders, ["charge", "stop charging"]);
println!("[battery] refused an order from before: {}", late.unwrap_err());
```

### ⑥ Two of three

<a class="flow-step" id="step-6" href="#battery-flow" data-flow-step="6">▶ Show this step</a>

<!-- snippet: examples/battery_dispatch.rs#two-of-three -->
```rust title="examples/battery_dispatch.rs"
kitchen.shutdown().await;
decide(bakery, "battery/reserve", "10 kWh").await?;
println!("[council] the kitchen is off, and two of three still decide: reserve 10 kWh");
```

A decision can end with `Timeout`. Then nobody knows whether it was made. For a value, the program simply asks for the
same one again:

<!-- snippet: examples/battery_dispatch.rs#decide -->
```rust title="examples/battery_dispatch.rs"
/// Decides `value`, and asks again when nobody knows whether it was decided. Asking for the same value again does no harm.
async fn decide(node: &GossipAgent, key: &str, value: &'static str) -> Result<(), ConsistencyError> {
    for _ in 0..5 {
        match node.consensus().consistent_set(key, value).await {
            Err(ConsistencyError::Timeout { .. }) => continue,
            other => return other,
        }
    }
    node.consensus().consistent_set(key, value).await
}
```

## What to try next

- Leave out the check in `order`. The run stops where it expects the old order to be refused.
- Stop the bakery instead of the kitchen before the last step, and let the kitchen decide. Any two of the three are enough.
- Take away the persistence. The council is refused, since its members would forget their votes at a restart.

## Where this matters

- [Developer](../develop/README.md): have one owner at a time, and protect the thing that is owned.
- [Operations](../operate/README.md): know how many members you can lose, and what to do when one is gone.
- Go deeper: [agree where only one answer may stand](../develop/agreeing.md), and
  [the feature page on agreement](../features/consensus-electorates.md).
- Next: [a coordinator that nobody declared](coordinator-by-accretion.md).

## Tested by

- The CI job **Test (core, binaries, integration, examples)** runs this example on every change (✓), and fails when an assertion does.
- The diagram's names are checked against the code (`scripts/check-scene-names.py`), and the code on this page is a
  copy that is compared with the example (`scripts/sync-snippets.py`).
