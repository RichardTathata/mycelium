---
source: examples/ride_share_signals.rs
scene: docs/examples/scenes/ride-share-signals.scene.jsonl
chapter: 3
themes: [develop]
capabilities: [SG1, SG7, SG9]
patterns: [P4, P5, P11]
ci: "✓"
---

# Tell everybody, some, or one, and know who confirmed

## In brief

A pantry in Riverside gets food that must be fetched today, and volunteers drive it. Some news is for every driver, some
only for those in the north of the town, and some for one person. Without help, somebody at the pantry keeps a list of
who drives where, and the list is always a day old.

Here each driver's own node knows where that driver belongs. The pantry only says who a message is meant for.

In this example you will:

- send a message to everybody, to a group, and to one driver, and see that nobody else hears it;
- learn why a message to many can go missing, and send it again;
- ask for a confirmation, and see what "no answer" does and does not tell you;
- send two messages about one order, and see both reach the same driver, without having chosen one.

<div class="flow-player" id="ride-flow"
     data-flow-renderer="generic"
     data-flow-scene="examples/scenes/ride-share-signals.scene.jsonl"
     data-flow-label="A pantry tells all drivers, some, and one; asks two to confirm; and sends one order to one driver">
<p>On the documentation site an animated diagram plays here. The figure below shows the same five steps.</p>
</div>

```mermaid
flowchart LR
  accTitle: A pantry tells its drivers: all, some, or one
  accDescr: The pantry sends one signal to everybody, one to the drivers in the north, and one to a single driver. Then it asks two drivers to confirm, and one does not answer. At last it sends two messages about one order, and both reach the same driver.
  subgraph c_g["group: north"]
    c_d(("dana"))
    c_e(("eli"))
  end
  c_p(("pantry"))
  c_f(("fay"))
  c_p -->|"① to everybody"| c_d
  c_p -->|"① to everybody"| c_e
  c_p -->|"① to everybody"| c_f
  c_p -->|"② to a group"| c_d
  c_p -->|"② to a group"| c_e
  c_p -->|"② to a group"| c_f
  c_p -->|"③ to one"| c_f
  c_p -->|"④ who confirmed?"| c_d
  c_d -->|"④ who confirmed?"| c_p
  c_p -.->|"④ who confirmed? (no answer: unknown)"| c_e
  c_p -->|"⑤ one order, one driver"| c_e
```

[How to read the diagrams](reading-the-diagrams.md) explains the shapes and colours.

## Run it

You need a Rust toolchain (the repository pins it in `rust-toolchain.toml`) and permission to open loopback sockets.
From the repository root:

```bash
cargo run --example ride_share_signals
```

**You should see:**

<!-- output: examples::ride_share_signals -->
```text
[ready] the pantry and three drivers know each other
[dana] heard: six crates at the north market · the pantry is open
[eli] heard: six crates at the north market · the pantry is open
[fay] heard: a small box round the corner · the pantry is open
[pantry] dana: confirmed
[pantry] eli: no answer, so nobody knows
[pantry] order-17: both messages went to the same driver, who has a cool box
All assertions passed: everybody heard what was meant for them, and a silence was not taken for a yes.
```

The program sorts what a driver heard by the alphabet, since signals may arrive in another order than they were sent.

## What this run shows, and what it does not

**What it asserts.** The run stops with an error unless each of these holds. Every driver hears exactly the two messages
that are meant for them, and no third one within half a second. Dana's confirmation arrives, and eli's does not. Two
messages about one order go to one driver, who has a cool box, and the other two hear nothing of the order.

**What is a stand-in.** The four nodes run in one process, each with its own port. Nobody drives: a driver is a node that
writes down what it hears.

**What was in force.** The nodes talk without certificates, on one machine. The library's own settings are used. The
pantry waits up to ten seconds for dana's confirmation, and two for eli's.

**What it does not exercise.**

- **Limitation:** a way to learn that a message to many went missing. Here the drivers are in the same program, so it can look.
  A real pantry cannot: for news that must arrive it needs a confirmation from each, or a mailbox
  ([leave a busy node alone](../develop/events-and-scopes.md#leave-a-busy-node-alone)).
- **Limitation:** a driver who reads the message. "Confirmed" says that the program on dana's node answered, and not that
  dana has seen it or will drive ([events](../develop/events-and-scopes.md)).
- **Limitation:** a driver whose node is off when the signal is sent. Nothing is kept for them; use
  [a mailbox](mailbox-llm.md) for that ([events that must not be lost](../develop/events-and-scopes.md#when-it-must-not-be-lost)).
- **Limitation:** a driver who is not reached directly, so that another node must pass the signal on. Here every node
  knows every other ([signals: what is guaranteed](../features/signal-mesh.md#what-it-guarantees-and-what-it-does-not)).
- **Limitation:** a change of drivers between two messages about one order. The second may then go to another driver
  ([service calls](../develop/service-calls.md)).
- **Limitation:** who really sent a signal. This run has no certificates, so a sender's name is only a name
  ([security in the library](../guide/09-security.md)).

## Walkthrough

### ① To everybody

<a class="flow-step" id="step-1" href="#ride-flow" data-flow-step="1">▶ Show this step</a>

Before the first message, each driver's node listens, and the drivers in the north join a group.

<!-- snippet: examples/ride_share_signals.rs#listen -->
```rust title="examples/ride_share_signals.rs"
let mut drivers = Vec::new();
for name in ["dana", "eli", "fay"] {
    let agent = start(ports::alloc_port(), Some(pantry_port)).await?;
    let news = agent.mesh().signal_rx(NEWS); // listen first: nothing is kept for a late listener
    let orders = agent.mesh().signal_rx(ORDER);
    if name != "fay" {
        agent.mesh().join_group("north");
    }
    drivers.push(Driver { name, agent, news, orders, heard: BTreeSet::new() });
}
```

Then the pantry sends three messages. The second argument says who each one is for; the last one is only for the check, and
names who should have heard.

<!-- snippet: examples/ride_share_signals.rs#scopes -->
```rust title="examples/ride_share_signals.rs"
tell(&pantry, SignalScope::Cluster, "the pantry is open", &mut drivers, &["dana", "eli", "fay"]).await;
tell(&pantry, SignalScope::Group("north".into()), "six crates at the north market", &mut drivers, &["dana", "eli"]).await;
tell(&pantry, SignalScope::Individual(fay), "a small box round the corner", &mut drivers, &["fay"]).await;
```

**A message to everybody or to a group may be turned down.** A node that still has messages waiting for this listener drops
some of the next ones, and the more are waiting, the more it drops. It begins with the first one that is unread, though
then it is rare. Nobody tells the sender. So the program lets everybody read before it sends the next, and sends again if
somebody has not heard:

<!-- snippet: examples/ride_share_signals.rs#tell -->
```rust title="examples/ride_share_signals.rs"
/// Sends one message and lets everybody read it before the next. A node that has messages waiting turns some down, and the
/// sender is not told. So this asks the drivers, who are all in this program, and sends again if one has not heard.
async fn tell(pantry: &GossipAgent, scope: SignalScope, message: &'static str, drivers: &mut [Driver], to: &[&str]) {
    for _ in 0..10 {
        let _ = pantry.mesh().emit(NEWS, scope.clone(), message);
        let limit = Instant::now() + Duration::from_secs(2);
        while Instant::now() < limit {
            drivers.iter_mut().for_each(Driver::read);
            if drivers.iter().filter(|d| to.contains(&d.name)).all(|d| d.heard.contains(message)) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }
    panic!("not everybody heard, in ten tries: {message}");
}
```

A message for one node is never turned down for this reason.

### ② To a group

<a class="flow-step" id="step-2" href="#ride-flow" data-flow-step="2">▶ Show this step</a>

The pantry names the group and not its members. A driver who joins tomorrow hears the next message, and nothing changes
at the pantry. The signal also reaches nodes outside the group, such as fay's, and each node decides for itself whether to act. **So a
group is no secret:** what must not be read by others does not belong in a signal.

### ③ To one

<a class="flow-step" id="step-3" href="#ride-flow" data-flow-step="3">▶ Show this step</a>

The third message is for fay's node alone. The program now compares what each driver heard:

<!-- snippet: examples/ride_share_signals.rs#heard -->
```rust title="examples/ride_share_signals.rs"
tokio::time::sleep(Duration::from_millis(500)).await; // time for a message that should not come
for (driver, expected) in drivers.iter_mut().zip([
    ["six crates at the north market", "the pantry is open"],
    ["six crates at the north market", "the pantry is open"],
    ["a small box round the corner", "the pantry is open"],
]) {
    driver.read();
    let heard: Vec<&str> = driver.heard.iter().map(String::as_str).collect();
    println!("[{}] heard: {}", driver.name, heard.join(" · "));
    assert_eq!(heard, expected, "{} hears what is meant for them, and nothing else", driver.name);
}
```

### ④ Who confirmed?

<a class="flow-step" id="step-4" href="#ride-flow" data-flow-step="4">▶ Show this step</a>

`emit` does not say whether anybody heard. `emit_reliable` waits for an answer, and the other side must give one:

<!-- snippet: examples/ride_share_signals.rs#confirm -->
```rust title="examples/ride_share_signals.rs"
let dana = Arc::clone(&drivers[0].agent);
let mut to_confirm = dana.service().rpc_rx(CONFIRM);
tokio::spawn(async move {
    while let Some(request) = to_confirm.recv().await {
        dana.service().rpc_respond(&request, Bytes::new());
    }
});
```

<!-- snippet: examples/ride_share_signals.rs#reliable -->
```rust title="examples/ride_share_signals.rs"
let mut answers = Vec::new();
for (driver, patience) in drivers[..2].iter().zip([10, 2]) {
    let to = driver.agent.node_id().clone();
    let answer = pantry.service().emit_reliable(to, CONFIRM, "ten crates of milk, before noon", Duration::from_secs(patience)).await;
    println!("[pantry] {}: {}", driver.name, match answer {
        AckResult::Acknowledged => "confirmed",
        _ => "no answer, so nobody knows",
    });
    answers.push(answer);
}
assert!(matches!(answers[0], AckResult::Acknowledged), "dana's program answers");
assert!(matches!(answers[1], AckResult::Timeout), "nobody answers on eli's node, and that is not a yes");
```

**`Timeout` is not a no.** Eli may have heard it and be on the way; only the answer is missing. If the milk would go
twice, ring eli before you send somebody else.

### ⑤ One order, one driver

<a class="flow-step" id="step-5" href="#ride-flow" data-flow-step="5">▶ Show this step</a>

Each driver says what they can do, and whether the van has a cool box.

<!-- snippet: examples/ride_share_signals.rs#offer -->
```rust title="examples/ride_share_signals.rs"
let _offers: Vec<_> = drivers
    .iter()
    .map(|d| {
        let offer = Capability::new("ride", "pickup").with("cool_box", CapValue::Bool(d.name != "fay"));
        d.agent.capabilities().advertise_capability(offer, Duration::from_secs(30))
    })
    .collect();
```

The pantry asks for what the order needs and not for a name. Among those who fit, the order's own name decides. Any node
that sees the same offers works out the same driver.

<!-- snippet: examples/ride_share_signals.rs#sharded -->
```rust title="examples/ride_share_signals.rs"
let with_cool_box = CapFilter::new("ride", "pickup").with("cool_box", CapConstraint::Eq(CapValue::Bool(true)));
let first = pantry.service().emit_sharded(ORDER, "order-17", &with_cool_box, "fetch 4 crates").await?;
let second = pantry.service().emit_sharded(ORDER, "order-17", &with_cool_box, "make that 5 crates").await?;
assert_eq!(first, second, "one order stays with one driver");
```

## What to try next

- Let fay join the group too. The run stops where it compares what fay heard.
- Send the second message about another order, `"order-18"`. It may go to the other driver, and then the run stops at the
  comparison of the two.
- Ask for a cool box that nobody has: `emit_sharded` answers `NoProviders`, and nothing is sent.

## Where this matters

- [Developer](../develop/README.md): reach the nodes that a message concerns, without a list of them.
- Go deeper: [signals, and who acts on them](../develop/events-and-scopes.md), and
  [the feature page on signals](../features/signal-mesh.md).
- Next: [pass over a depot that is full, without asking it](stigmergy.md).

## Tested by

- The CI job **Test (core, binaries, integration, examples)** runs this example on every change (✓), and fails when an assertion does.
- The diagram's names are checked against the code (`scripts/check-scene-names.py`), and the code on this page is a
  copy that is compared with the example (`scripts/sync-snippets.py`).
