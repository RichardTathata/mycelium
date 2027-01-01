---
theme: develop
---

# Share state between nodes

```mermaid
flowchart LR
  accTitle: Every node holds its own copy of the shared state
  accDescr: The north pantry writes a value into its own copy. The copy passes it on to the two other nodes. Each program reads from the copy in its own node, so a read crosses no network.
  W(("north pantry")) -->|"set"| A[("copy")]
  A -->|"gossip"| B[("copy")]
  A -->|"gossip"| C[("copy")]
  B -->|"get"| R1(("van"))
  C -->|"get"| R2(("kitchen"))
```

## What it is

Every node holds a full copy of one key-value store. You write to the copy in your own node, and the nodes pass the
change on to each other until all of them have it; this is called gossip. You read from your own copy, so a read asks
nobody and works while the network is down.

When two nodes write one key, the later write wins. Each write carries a stamp, and the stamp decides which is later. It is
the time of the writer, moved on past every stamp the writer has seen. So a write you make after you read a value is later
than that value, unless that value's stamp lies more than five minutes in the future.

## Why it matters

The pantries of Riverside want to know how many shelves each of them has free. With one server for that list, a pantry
that cannot reach the server knows nothing, not even what it knew a minute ago. Here each pantry has the whole list, and
only its freshness depends on the network.

## When to use it, and when not

- **Use it** for facts that every node should see and that may be a moment old: who is present, free space, settings.
- **Not** when two nodes must not both win, such as one van for one job. One of the two writes would vanish and nobody
  would be told. Use [agreement](agreeing.md).
- **Not** for an event that matters only now. Use [a signal](events-and-scopes.md).
- **Not** for work that one worker takes from many. Use [a queue or a board](README.md#which-way-to-share-work).
- **Not** for large files. A key and its value together may not pass 10 MiB less 64 KiB. Send them with
  [a bulk call](../features/service-calls.md).

## How

### Read and write

<!-- snippet: tests/develop_pages.rs#write-and-read -->
```rust title="tests/develop_pages.rs"
let kv = agent.kv();

// Write. This node has the value at once; its peers get it by gossip.
let queued = kv.set("pantry/north/shelves", Bytes::from_static(b"12"));
assert!(queued, "the write is queued for the peers");

// Read from this node's own copy. No message is sent.
assert_eq!(kv.get("pantry/north/shelves").as_deref(), Some(&b"12"[..]));

// Read every live key under a prefix.
let _ = kv.set("pantry/south/shelves", Bytes::from_static(b"7"));
assert_eq!(kv.scan_prefix("pantry/").len(), 2);

// Delete. Every node that hears of it drops the value too.
let _ = kv.delete("pantry/south/shelves");
assert!(kv.get("pantry/south/shelves").is_none());
```

`set` answers `false` in two different cases. If the value is too large, or the store is at its
[limit of entries](../reference/configuration.md#max_store_entries), nothing was written. If the queue to the peers was
full, the value is in your own copy and the peers get it at a later repair. The answer never says that another node has
the value, or that it is on disk. To ask for that, see
[what an answer proves](../guide/18-contracts-and-receipts.md).

`set_async` and `delete_async` wait for room in the queue. Their `true` is no receipt either. To know that a value is on this
node's disk, use `set_with_receipt`, or `set_requiring_sync`, which refuses if it cannot be.

### Follow changes

<!-- snippet: tests/develop_pages.rs#watch -->
```rust title="tests/develop_pages.rs"
let mut shelves = kv.subscribe("pantry/north/shelves");   // one key: the receiver holds its value
let mut pantries = kv.subscribe_prefix("pantry/");        // a prefix: the receiver holds a count of changes
assert!(shelves.borrow().is_none(), "nothing is written yet");

let _ = kv.set("pantry/north/shelves", Bytes::from_static(b"11"));

shelves.changed().await.expect("the node is running");
assert_eq!(shelves.borrow_and_update().as_deref(), Some(&b"11"[..]));
pantries.changed().await.expect("the node is running");
assert_eq!(kv.scan_prefix("pantry/").len(), 1);           // read again: the watch says that, not what
```

A watch tells you that something changed, not each change. Two quick writes may wake you once. If every step counts, use
[a log](logs-and-schemas.md).

### Name your keys

Start each key with a name of your own and a slash: `pantry/north/shelves`. End a prefix that you scan with a slash as
well. `pantry/` reads one part of the store; `pan` reads all of it.

The library keeps its own records in the same store, under prefixes such as `sys/`, `cap/` and `consensus/`. Do not write
there. [The list of reserved prefixes](../guide/building-on-mycelium.md) is short.

### Let a fact grow old

A key has no lifetime. It stays until somebody overwrites or deletes it. If a fact is true only while its writer lives,
write the time into the value, write it again at a fixed interval, and let the reader ignore what is too old. For "this
node can do X" the library does this for you: see [capabilities](service-calls.md).

The setting [`default_ttl`](../reference/configuration.md#default_ttl) is not a lifetime. It is the number of hops a
change is passed on.

### Keep it over a restart

The store is in memory unless you set [`persistence`](../features/persistence.md). Without it, a node that restarts gets
the state back from its peers, and a fleet that stops as a whole loses it. With it, a node writes to the disk a moment later
(`sync_mode = "Async"`), so a power failure can still cost the last writes.

### Take only this layer

The store and the signals are in a crate of their own, `mycelium-core`, without the HTTP gateway, agreement or
capabilities. `mycelium` contains the same code and the same calls. Take the small one if you need nothing more.

## Limitations

- **Limitation:** a read can be old. Nothing tells you that a newer value is on its way
  ([gossip KV](../features/gossip-kv.md#what-it-guarantees-and-what-it-does-not)).
- **Limitation:** reading, deciding and then writing is not one step. Another node can write in between
  ([what is proven: check, then act](../operations/what-is-proven.md#check-then-act-window)).
- **Limitation:** every member can write and delete every key, and a copy that a peer repairs does not carry the name of
  its writer. Do not decide who may do what from a plain key
  ([what is proven: repaired entries](../operations/what-is-proven.md#anti-entropy-entries-authenticated)).
- **Limitation:** a value written by a node whose clock is far ahead holds its key until real time has caught up
  ([what is proven: a stamp in the future](../operations/what-is-proven.md#far-future-stamp-holds-its-key)).
- **Limitation:** the mark that a key was deleted is kept for about 50 minutes at the default settings. A node that was
  cut off for longer, and still has the old value, can bring it back
  ([`propagation_window_secs`](../reference/configuration.md#propagation_window_secs)).

## Examples that show this

- [Three fridges, one list](../examples/fridge-board.md): a change that spreads, two changes of one entry, an offer that
  grows old, an entry that is too large, and a node that was off.
- [Three stems install a service](../examples/first-stem-fleet.md#step-1): a signed entry is written on one node, and
  three others read it from their own copy.
- [`hello_mesh`](../../examples/hello_mesh.rs): one node writes a key, and a second one, which knows only the first
  one's address, reads it. Run `cargo run --example hello_mesh`.
- <a id="conway"></a>[`conway`](../../examples/conway.rs): 256 nodes in one process, one cell of the Game of Life each.
  Every node reads its neighbours from its own copy. Run `cargo run --example conway`, open
  <http://localhost:8090> and choose "Live (Rust)". It needs several hundred open files and raises that limit itself.

## Reference

- [Gossip KV](../features/gossip-kv.md): the feature, its settings and its rules.
- [`KvHandle`](../../mycelium-core/src/kv_handle.rs): every call.
- [`/stats`](../operations/metrics.md#reading-stats): `store_entries`, `dropped_frames` and the other numbers that
  show whether changes spread.
