---
source: examples/fridge_board.rs
scene: docs/examples/scenes/fridge-board.scene.jsonl
chapter: 2
spine: 2
themes: [develop, operate]
capabilities: [ST1, KV1, KV2, KV3, KV4, KV11, KV12]
patterns: [P1, P2, P3, P7]
ci: "✓"
---

# Three fridges, one list

## In brief

Three community fridges in Riverside keep one list of what is in them: the one at the church, the one at the library and
the one at the station. There is no server for the list. Each fridge holds all of it, and when one changes an entry, the
others hear of it. Reading is fast, and the list outlives a fridge that fails. In return a fridge can be a moment behind,
and this example shows what that is like.

In this example you will:

- start three nodes that find each other from one address;
- write an entry, and change it from two places;
- let an offer grow old, and try to write one that is too large;
- switch a fridge off and on, and then cut its power.

<div class="flow-player" id="fridge-flow"
     data-flow-renderer="generic"
     data-flow-scene="examples/scenes/fridge-board.scene.jsonl"
     data-flow-label="Three fridges keep one list">
<p>On the documentation site, an animated diagram plays here. The diagram below shows the same steps.</p>
</div>

```mermaid
flowchart LR
  accTitle: Three fridges, one list
  accDescr: Three fridges each hold the whole list. A change spreads, the later of two changes wins, an old offer is left out by its reader, a photo that is too large is refused, a fridge that was off catches up, and one that loses power is missed.
  c_church(("church"))
  c_library(("library"))
  c_station(("station"))
  c_church -->|"① find"| c_library
  c_church -->|"① find"| c_station
  c_church -->|"② spread: write"| c_church
  c_church -->|"② spread: gossip"| c_library
  c_church -->|"② spread: gossip"| c_station
  c_library -->|"③ later wins: write"| c_library
  c_library -->|"③ later wins: gossip"| c_church
  c_church -->|"③ later wins: write"| c_church
  c_church -->|"③ later wins: gossip"| c_library
  c_church -->|"③ later wins: gossip"| c_station
  c_library -->|"④ grow old"| c_church
  c_church -->|"⑤ too large"| c_church
  c_library -->|"⑥ off and on: write"| c_library
  c_library -->|"⑥ off and on: compare"| c_station
  c_church -.->|"⑦ power cut (no answer: unknown)"| c_station
  c_library -.->|"⑦ power cut (no answer: unknown)"| c_station
```

## Run it

You need the repository and a Rust toolchain. From the repository root:

```bash
cargo run --example fridge_board
```

**You should see**:

<!-- output: examples::fridge_board -->
```text
found      the library and the station were told of the church only, and all three know each other
spread     the station reads from its own copy: church has 5 loaves
later wins two fridges changed the bread: all three now read 3 loaves, the later change
too old    the soup offer has run out: the entry is still there, and the reader leaves it out
too large  a photo over the limit is refused, and nothing of it is kept
back again the station has the bread as soon as it starts: 3 loaves
caught up  and hears of the milk, written while it was off: 2 bottles
power cut  the station is gone without a word: the other two notice, and still have the whole list

fridge_board: PASS
```

## What this run shows, and what it does not

**What it asserts.** The program stops with an error unless: all three nodes know each other, though two were given one
address only; the station reads the church's bread from its own copy; all three read the later of two changes; the large
photo is refused and not stored; the station has the bread as soon as it starts again, and the milk within a minute; and
the other two no longer count the station within ninety seconds after its power is cut.

**What is a stand-in.** All three nodes run in one process, on loopback. The station's power cut is the end of its runtime:
its connections close at once and it says nothing. A real machine that loses power leaves its connections open for a while.

**What was in force.** The default settings, with each node's copy on disk (`SyncMode::Flush`). No certificates: any program
that reaches the ports could join and write.

**What it does not exercise.**

- **Limitation:** that the bread came from the disk after the restart. The neighbours have it too, and the run does not tell
  the two apart ([persistence](../features/persistence.md)).
- **Limitation:** two changes at the same moment. The two here follow each other. If they meet, one of them wins on every
  node, and the other is lost without a word
  ([what is proven: check, then act](../operations/what-is-proven.md#check-then-act-window)).
- **Limitation:** a network that is cut while all nodes run. Each side goes on alone, and they compare when the line is back
  ([membership](../operate/membership-and-topology.md#when-the-network-is-cut)).

## Walkthrough

### ① The fridges find each other

<a class="flow-step" id="step-1" href="#fridge-flow" data-flow-step="1">▶ Show this step</a>

A node needs the address of one other. It learns the rest from it.

<!-- snippet: examples/fridge_board.rs#start -->
```rust title="examples/fridge_board.rs"
/// A fridge at `port`, which knows the address of one other at most, and keeps its copy of the list under `dir`.
async fn fridge(port: u16, knows: Option<u16>, dir: &Path) -> Arc<GossipAgent> {
    let mut config = GossipConfig::default();
    config.bind_port = port;
    config.bootstrap_peers = knows.map(|p| NodeId::new("127.0.0.1", p).unwrap()).into_iter().collect();
    let mut disk = PersistenceConfig::new(dir.join(port.to_string()));
    disk.sync_mode = SyncMode::Flush;
    config.persistence = Some(disk);
    let agent = Arc::new(GossipAgent::new(NodeId::new("127.0.0.1", port).unwrap(), config));
    agent.start().await.expect("the fridge starts");
    agent
}
```

1. `bind_port` is where the node listens. Give the same port in its `NodeId`, since that is the address others are told.
2. `persistence` keeps the node's copy on disk. With `SyncMode::Flush` each change is synced to the disk as it is logged.

### ② A change spreads

<a class="flow-step" id="step-2" href="#fridge-flow" data-flow-step="2">▶ Show this step</a>

<!-- snippet: examples/fridge_board.rs#write -->
```rust title="examples/fridge_board.rs"
let accepted = church.kv().set("fridge/church/bread", Bytes::from_static(b"5 loaves"));
assert!(accepted, "the change is queued for the others");
```

1. `set` writes to this node's own copy and returns. It does not wait for the others.
2. `true` says that the change is queued for the others. It does not say that they have it, nor that it is
   on a disk.

The station reads with `get`, from its own copy. No message is sent for a read.

### ③ Two fridges change the same entry

<a class="flow-step" id="step-3" href="#fridge-flow" data-flow-step="3">▶ Show this step</a>

<!-- snippet: examples/fridge_board.rs#later -->
```rust title="examples/fridge_board.rs"
let _ = library.kv().set("fridge/church/bread", Bytes::from_static(b"4 loaves"));
wait_until("the church knows", 30, || read(&church, "fridge/church/bread").as_deref() == Some("4 loaves")).await;
let _ = church.kv().set("fridge/church/bread", Bytes::from_static(b"3 loaves"));
```

Every change carries a time stamp. Each node keeps the later one, in whatever order they arrive, so all end with the same
value. Nobody is asked, and nobody is told that a value was replaced.

### ④ An offer grows old

<a class="flow-step" id="step-4" href="#fridge-flow" data-flow-step="4">▶ Show this step</a>

An entry has no end of its own. If it is good for a time only, the time is part of the value:

<!-- snippet: examples/fridge_board.rs#offer -->
```rust title="examples/fridge_board.rs"
let _ = library.kv().set("offer/library/soup", format!("{}|soup for four", now() + 3));
```

The reader decides, by its own clock:

<!-- snippet: examples/fridge_board.rs#fresh -->
```rust title="examples/fridge_board.rs"
/// An offer that says until when it is good: `<seconds since 1970>|<text>`. The reader decides, by its own clock.
fn good(offer: &str, now: u64) -> Option<&str> {
    let (until, text) = offer.split_once('|')?;
    (until.parse::<u64>().ok()? > now).then_some(text)
}
```

### ⑤ An entry that is too large

<a class="flow-step" id="step-5" href="#fridge-flow" data-flow-step="5">▶ Show this step</a>

<!-- snippet: examples/fridge_board.rs#too-large -->
```rust title="examples/fridge_board.rs"
let photo = vec![0u8; mycelium_core::framing::MAX_KV_WRITE_BYTES + 1];
assert!(!church.kv().set("fridge/church/photo", photo));
assert!(church.kv().get("fridge/church/photo").is_none(), "nothing was written, not even here");
```

The limit is about ten megabytes for a key and its value. Put a picture in a file store and its address in the
list.

### ⑥ A fridge is switched off, and on again

<a class="flow-step" id="step-6" href="#fridge-flow" data-flow-step="6">▶ Show this step</a>

<!-- snippet: examples/fridge_board.rs#restart -->
```rust title="examples/fridge_board.rs"
power.spawn(async move { station.shutdown().await }).await.unwrap();
let _ = library.kv().set("fridge/library/milk", Bytes::from_static(b"2 bottles"));
let station = start_station(&power).await.unwrap();
let at_once = read(&station, "fridge/church/bread"); // before a neighbour is waited for
```

The station has the bread as soon as it starts. Then it compares its copy with its neighbours', part by part, and takes what it
lacks. That is how the milk arrives, which was written while it was off.

### ⑦ A fridge loses power

<a class="flow-step" id="step-7" href="#fridge-flow" data-flow-step="7">▶ Show this step</a>

<!-- snippet: examples/fridge_board.rs#power -->
```rust title="examples/fridge_board.rs"
drop(station);
power.shutdown_background(); // no goodbye: its sockets are gone from one moment to the next
let gone = NodeId::new("127.0.0.1", p[2]).unwrap();
wait_until("the others miss it", 90, || !church.peers().contains(&gone) && !library.peers().contains(&gone)).await;
```

Nodes ask each other for a sign of life. One that stays silent is suspected first. If nothing is heard of it for some time,
it is counted as gone. The list is whole without it.

## What to try next

- Set `swim_failure_detector = false` in `fridge`, and see how long the others take to miss the station.
- Take `persistence` out, and run it again. The program most likely stops at
  the bread: that is what the disk was for.
- Next in the journey: what the answer to a write proves, in
  [contracts and receipts](../guide/18-contracts-and-receipts.md).

## Where this matters

Use this for facts that many read and that may be a moment old: stock, positions, settings, who is there. Do not use it
where two must not both win, such as the last seat: [agree on it](../develop/agreeing.md) instead. For developers,
[share state](../develop/sharing-state.md) has the calls, and [the Developer pages](../develop/README.md) the rest. For
operators, [membership](../operate/membership-and-topology.md) has the settings, and
[the Operations pages](../operate/README.md) the rest.

## Tested by

CI runs this program on every change, in the job `Test`, and compares what it prints with this page.
