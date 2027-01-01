---
theme: develop
---

# Send an event to the nodes it concerns

```mermaid
flowchart LR
  accTitle: A signal for a group, and only its members act on it
  accDescr: The hub sends a signal for the group drivers. Van one and van two are in the group and act on it. The kitchen is not in the group; it passes the signal on and does nothing else.
  H(("hub")) -->|"signal for drivers"| V1(("van 1<br/>in drivers, acts"))
  H -->|"signal for drivers"| K(("kitchen<br/>passes it on"))
  K -->|"passes it on"| V2(("van 2<br/>in drivers, acts"))
```

## What it is

A [signal](../guide/00-concepts.md#signal) is a short message of a named kind. It spreads from node to node and is stored
nowhere. Each one has a scope, which says who acts on it: the whole fleet, a group, or one node.

A node passes on the signals that it gets, also those it does not act on. One for a group goes to the members that are known, and
to a few other nodes that help to spread it. What a node acts on is its
[boundary](../guide/00-concepts.md#boundary): the groups it has joined.

## Why it matters

Six crates are left over at the market in Riverside at four o'clock. The drivers must hear it now; tomorrow nobody needs
to know. The hub does not hold a list of the drivers on duty. Each driver's node says "I am one of the drivers", and the
event finds them.

## When to use it, and when not

- **Use it** for "something happened" and "please do this now", when missing one is not a disaster.
- **Not** for a state that a node which starts later must know. Write [a key](sharing-state.md).
- **Not** when a node that is away must still get it. Use [a mailbox](#when-it-must-not-be-lost), below.
- **Not** when you need an answer. Use [a service call](../features/service-calls.md).

## How

### Listen, join, send

<!-- snippet: tests/develop_pages.rs#group-signal -->
```rust title="tests/develop_pages.rs"
const SURPLUS: &str = "coop/surplus";   // your own kind: put a name of yours before the slash

let mesh = agent.mesh();
let mut surplus = mesh.signal_rx(SURPLUS);   // listen first: nothing is kept for a late listener
mesh.join_group("drivers");                  // this node now acts on signals for the drivers

let _ = mesh.emit(SURPLUS, SignalScope::Group("drivers".into()), Bytes::from_static(b"6 crates"));
let _ = mesh.emit(SURPLUS, SignalScope::Group("cooks".into()), Bytes::from_static(b"2 crates"));

let heard = surplus.recv().await.expect("the channel is open");
assert_eq!(&heard.payload[..], b"6 crates");
assert!(surplus.try_recv().is_err(), "a signal for a group this node is not in is not delivered here");
```

| Scope | Who acts |
|---|---|
| `SignalScope::Cluster` | every node |
| `SignalScope::Group(name)` | the nodes that joined this group |
| `SignalScope::Groups(names)` | the nodes that joined any of these groups |
| `SignalScope::Individual(id)` | this one node |

`emit` returns at once. Its answer says whether the signal was queued for the other nodes, not that anyone heard it. If
the queue is full, `emit` gives up and `emit_async` waits for room.

Each listener has a queue of 256 signals. When it is full, the next signal is dropped and counted. If a whole group may
send at the same moment, ask for more with `signal_rx_with_capacity`.

### Leave a busy node alone

A node whose queue fills up drops a part of the signals for the fleet and for groups: at 60 per cent full, about 60 per
cent of them. It begins with the first message that is still unread: then the next one is lost about once in 256 times. So read
quickly, and do not rely on a single signal to many. Signals for that one node are never dropped for this reason, and neither are the messages of
[agreement](agreeing.md). Passing on never stops.

That protects the node, but the sender does not know. With `manage_opacity` a node also says that it is busy, as a mark
in the shared state that other nodes can look at before they send it work. This is called [opacity](../guide/00-concepts.md#opacity). In this example each depot watches its
own queue:

<!-- snippet: examples/coop/src/bin/stigmergy.rs#worker -->
```rust title="examples/coop/src/bin/stigmergy.rs"
// Hold an (undrained) queue for WORK so flooding it raises the fill ratio.
let work_rx = depot.agent.mesh().signal_rx_with_capacity(WORK, QUEUE_CAP);
// The adaptive governor: it writes the is_opaque pheromone once fill crosses threshold.
let _gov = depot.agent.capabilities().manage_opacity(WORK, SignalScope::Cluster, OpacityHint::default());
// Advertise the capability the dispatcher resolves.
let _advert = depot.agent.capabilities()
    .advertise_capability(Capability::new("depot", "intake"), Duration::from_secs(30));
```

The node that hands out work reads the marks in its own copy and asks nobody:

<!-- snippet: examples/coop/src/bin/stigmergy.rs#eligible -->
```rust title="examples/coop/src/bin/stigmergy.rs"
fn eligible(dispatch: &Arc<GossipAgent>, candidates: &[NodeId]) -> Vec<NodeId> {
    let providers = dispatch.capabilities().resolve(&CapFilter::new("depot", "intake"));
    let provider_ids: Vec<NodeId> = providers.into_iter().map(|(id, _)| id).collect();
    candidates
        .iter()
        .filter(|id| provider_ids.contains(id))
        .filter(|id| !dispatch.capabilities().is_node_opaque(id, WORK, Duration::from_secs(10)))
        .cloned()
        .collect()
}
```

The last argument of `is_node_opaque` is the age past which a mark does not count. By default a node marks itself at 75
per cent and takes the mark away when it is 20 points below that.

### Pause a kind on purpose

`suppress` stops one kind on this node for a time, for every scope. Use it after you have handled an event and do not
want the next one at once.

<!-- snippet: tests/develop_pages.rs#suppress -->
```rust title="tests/develop_pages.rs"
mesh.suppress("coop/surplus", Duration::from_secs(30));
let _ = mesh.emit("coop/surplus", SignalScope::Cluster, Bytes::from_static(b"1 crate"));
assert!(surplus.try_recv().is_err(), "dropped, and not kept for later");
assert!(mesh.last_signal_age("coop/surplus").is_some(), "but the node knows that it came");

mesh.unsuppress("coop/surplus");   // or wait for the time to pass
```

| | Opacity | `suppress` |
|---|---|---|
| Who starts it | the queue, by filling up | your code |
| What is dropped | a share that grows with the queue | everything of this kind |
| A signal for this one node | is delivered | is dropped |
| It ends | when the queue is empty enough | after the time you gave, or with `unsuppress` |
| Passing on to others | goes on | goes on |

### Notice that something has gone quiet

A node remembers, for each kind, which signals it was meant to act on.

- `last_signal_age(kind)` says how long ago the last one came.
- `watch(kind, threshold, on_stale)` calls you again and again while a kind has been silent for longer than that, also if
  it has never been heard.
- `quorum(kind, n, window)` says whether at least `n` different nodes sent it in this time.

The first and the last forget everything at a restart. `last_signal_persistent` on the same handle, and
`quorum_persistent` on `agent.kv()`, answer from the shared state instead; the second returns how many nodes. A node writes that record only for kinds it
listens to or has asked about.

### When it must not be lost

A mailbox is a queue for one node, kept in the shared state. An event waits there while the node is away. Events that
are there come out in the order in which they were written; one that arrives late comes late.

<!-- snippet: examples/coop/src/bin/mailbox_llm.rs#ask -->
```rust title="examples/coop/src/bin/mailbox_llm.rs"
for (id, items) in (1..).zip(ITEMS) {
    let donation = Donation::new(id, "borough-market", items, "southwark");
    let queued = intake.agent.service().deliver_event(&triage_id, "triage.ask", donation.to_bytes());
    println!("[{}] → asked triage to route {}  (queued={queued})", intake.name, donation.summary());
}
```

The other side opens it once and reads:

<!-- snippet: examples/coop/src/bin/mailbox_llm.rs#actor -->
```rust title="examples/coop/src/bin/mailbox_llm.rs"
let (_ask_mbox, mut ask_rx) = triage.agent.service().open_mailbox("triage.ask", 64);
let triage_agent = Arc::clone(&triage.agent);
let processor = tokio::spawn(async move {
    while let Some(ev) = ask_rx.recv().await {
        let Some(donation) = Donation::from_bytes(&ev.payload) else { continue };
        let advice = triage_agent.llm()
            .call_prompt_skill("routing", "suggest", &donation.summary(), HashMap::new(), Duration::from_secs(5))
            .await;
        let reply = match advice {
            Ok(out) => format!("[{}] {}", donation.id, out),
            Err(e)  => format!("[{}] triage error: {e}", donation.id),
        };
        triage_agent.service().deliver_event(&ev.sender, "triage.reply", reply.into_bytes());
    }
});
```

An event leaves the mailbox when it enters your channel. So two things can go wrong when your program crashes: events that
waited in the channel are lost, and an event you had already handled can come again. Keep the channel short, and handle events
in a way that bears a repeat. If not one may be lost, use [a log](logs-and-schemas.md) or
[a queue](README.md#which-way-to-share-work). An event for a node that never comes
back stays in every copy of the state until somebody deletes it. [The mailbox page](../features/mailbox.md) has the rest.

## Limitations

- **Limitation:** a signal can be lost. It is dropped at a full queue, and a node that is down when it is sent never gets
  it ([signal mesh](../features/signal-mesh.md#what-it-guarantees-and-what-it-does-not)).
- **Limitation:** a scope is not a secret. Nodes outside the group get some of its signals too and can read them, and a node decides for itself
  which groups it joins ([signal mesh](../features/signal-mesh.md#what-it-guarantees-and-what-it-does-not)).
- **Limitation:** the name of the sender is not signed. `signal_rx_from` keeps out other names, not a member that lies
  about its name. Do not grant a right because of it
  ([signal mesh](../features/signal-mesh.md#what-it-guarantees-and-what-it-does-not)).
- **Limitation:** a node reports its own load, and no caller has to look at the mark
  ([opacity](../features/opacity.md#what-it-guarantees-and-what-it-does-not)).
- **Limitation:** a signal for a group still travels through the whole fleet. Count that traffic when you plan
  ([hot-path costs](../operations/what-is-proven.md#hot-path-cost)).

## Examples that show this

- [Tell everybody, some, or one, and know who confirmed](../examples/ride-share-signals.md): a pantry and three drivers.
- [Three stems install a service](../examples/first-stem-fleet.md#step-4): the call in step 4 is a signal for one node,
  and its answer comes back the same way.
- [`stigmergy`](../../examples/coop/src/bin/stigmergy.rs): three depots, one of them busy. Work goes around it, and comes
  back to it later. Run `cargo run -p mycelium-coop-examples --bin stigmergy`.
- [`mailbox_llm`](../../examples/coop/src/bin/mailbox_llm.rs): donations go to a triage node through a mailbox, and the
  answers come back in order. Run `cargo run -p mycelium-coop-examples --bin mailbox_llm`.

## Reference

- [Signal mesh](../features/signal-mesh.md), [opacity](../features/opacity.md), [the mailbox](../features/mailbox.md).
- [`MeshHandle`](../../mycelium-core/src/mesh_handle.rs): every call, `advertise` for a repeated signal among them.
- The rules [`signal.admission`](../reference/rule-catalogue.md#signaladmission),
  [`signal.forwarding`](../reference/rule-catalogue.md#signalforwarding) and
  [`signal.suppression`](../reference/rule-catalogue.md#signalsuppression).
