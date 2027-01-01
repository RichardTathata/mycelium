---
theme: operate
---

# Keep state on disk, and get it back

```mermaid
flowchart LR
  accTitle: What a node writes, and what a start reads
  accDescr: A write goes into memory and then into the log on disk. From time to time the node writes everything into a snapshot and empties the log. At the next start it reads the snapshot, then the log, and then hears from the other nodes what it missed.
  W["a write"] --> M["memory"] --> L["wal.bin<br/>the log"]
  L -->|"every 5 minutes,<br/>or 10 000 entries"| S["snapshot.bin<br/>everything"]
  S --> R["next start:<br/>snapshot, then log,<br/>then the other nodes"]
  L --> R
```

## What it is

Without more, a node keeps its state in memory, and the other nodes give it back after a restart. With a `[persistence]` table, it
also writes to its own disk. Then the state is there when the whole fleet has been off, and a node that votes still knows what it
voted.

## Why it matters

The power went out in all of Riverside, and every node with it. When it came back, there was no other node to ask. What the fleet
still knew was what stood on the disks, and that was decided months before, in one line of a file.

## When to use it, and when not

- **Use it** on every node that votes, grants something, or counts a limit. Use it on enough of the others that the data survives a
  moment when all are off.
- **Not** as your only copy. It protects against a restart, and not against the loss of the disk.
- **Not needed** on a node that only calls others and can begin empty.

## How

### Turn it on

Add a table `[persistence]` with `base_path = "/var/lib/mycelium"` to the node's file, as in
[the example of a node](get-and-start-a-node.md).

The node writes to `/var/lib/mycelium/<its name>/`. Only the user it runs as can read that. **Give each node a
`base_path` of its own.** Beside the directory with its name, a node with certificates keeps the list of revoked certificates in
`base_path` itself, and a second node there is refused. In Kubernetes, give every pod a volume of its own.

### Choose how sure a write must be

| `sync_mode` | After a power cut | Cost |
|---|---|---|
| `Async`, as it comes | the last writes may be gone | none |
| `Flush` | each write is forced to the disk. `set_async` and the calls with a receipt wait for that, five seconds at most. Plain `set` does not wait | about a millisecond for each write on an SSD |
| `Os` | the same as `Async` | none |

`secure-single-domain` asks for `Flush`. Decisions of a vote are forced to the disk in all three.

If only a few writes matter that much, leave `Async` and let those few ask for it. This one is on the disk, or it is refused:

<!-- snippet: examples/receipt_ladder.rs#on-disk -->
```rust title="examples/receipt_ladder.rs"
let op = OperationId::new("ladder/ondisk");
let receipt = keeper
    .kv()
    .set_requiring_sync(&op, "ladder/ondisk", bytes::Bytes::from_static(b"ondisk"))
    .await
    .expect("the node can sync, so the contract is honoured");
```

Only a receipt tells you what happened. After `set` and `set_async`, a full, broken or slow disk shows in the node's log and nowhere
else ([receipts](../features/durability-receipts.md)).

### Stop a node so that it can finish

Send `SIGTERM`, as `docker stop`, Kubernetes and systemd do. The node says goodbye to the others, ends its tasks and writes a last
snapshot. That takes up to ten seconds, and your program's own work comes on top, so give it thirty. A second signal ends it at once,
as if it had been killed.

### When a node does not start

| The message says | It is | Do |
|---|---|---|
| `cannot be created` | a wrong path, or no right to write | mend the path or the rights |
| `is owned by another handle or process`, `the revocation journal … cannot be opened` | a second process on the same `base_path` | stop the other one. **Do not delete the lock file;** it is free when its owner ends |
| `is corrupt`, `holds a corrupt record` | a damaged file, or the wrong key for encrypted files | try the right key first, then read on |
| `of a release before 3.0`, `of a later release` | the files of another release | start with an empty directory, or go back to that release |
| `the startup snapshot … failed` | no space, or no right to write | mend that |

**After a crash, the node starts by itself.** Unfinished writes at the end of the log are cut off. The node says in its log how many
entries it kept, and the other nodes give back what they hold of the rest.

**Anything else that does not read is damage,** and the node stops and names the file and the place. It does not start with half of
its state. If you want it to, set `on_unreadable = "quarantine"` **inside** the `[persistence]` table. It then moves the files aside
as `*.unreadable-1`, deletes nothing, and goes on with what it could read. Files of another release are refused even then.

**Do not use `quarantine` on a node that votes.** It would forget votes that it has given, and two different decisions could result.
The library does not stop you. Remove such a node and take in a new one.

### When no node starts

A power cut alone does not do this. Either every node has the wrong key, or the disks lost what they had said was written. With
`quarantine` everywhere at once, nobody would be left who has the data. So go slowly:

1. Change nothing yet. Copy the whole `base_path` of every node to another place.
2. Read which file each node names. If it is only `wal.bin`, its snapshot is whole, and only the time since then is missing.
3. Take the node with the newest whole `snapshot.bin`. Set `quarantine` on that one and start it. If no node has one, restore a
   backup there. Not on a node that votes, for the reason above: if a whole
   [fixed group of voters](../develop/agreeing.md#fix-who-may-vote) is in this state, that group decides nothing more, and you make a
   new one. The shared state is another matter: it comes back in these four steps.
4. Look at what it knows. Then start the others one by one, in the same way, while it runs. Take the setting out again.

### Back up

**Do not copy the files of a running node.** While it makes a snapshot, you can catch the old snapshot and the log that has just been
emptied. What was between them is then in neither. There are two safe ways:

- stop the node, copy, start it, or
- take one snapshot of the **one** volume that holds everything. Two volumes are two moments.

These belong together, from the same moment:

| What | Where | An older copy alone |
|---|---|---|
| state, and what the node voted | `base_path` | the votes are forgotten: two different decisions can result |
| its identity | `auto_cert_dir` | with another key, it is a stranger to the others |
| mandates that were taken back | the file your program gave to `DurableEpochs` | **they are good again** |
| what it did | the file given to `with_evidence_journal` | what came after the copy is missing. If a program reads this file and remembers its place, set that back too |
| rights to install, if your program counts them | the file given to `RightsLedger::open` | a right that was used up can be used again |
| queues, boards and wikis | the directories of [the companions](../operations/companions.md) | each has its own rule |

Run the copy as the user of the node, or as root.

### Restore

Stop the node. Put back **everything**, from the same moment. Start it, and check three things: `/ready` answers, `/stats` shows
peers, and a mandate that you had taken back is still refused.

**A node that votes needs its latest copy.** If you do not have it, [remove the node](../operations/cert-rotation.md) and take in a
new one. Do not start its old name with an old or empty directory.

### Watch the disk

| Number | Rises when | Do |
|---|---|---|
| `gossip_wal_append_failures_total` | the disk refuses a write, often because it is full | make room. The node then takes up writing again by itself |
| `gossip_wal_appends_refused_total` | writing has stopped after such an error | the same, now |
| `gossip_local_write_wait_timeouts_total` | the disk does not answer in time | see whether it is slow, or the state is large ([sizes](tuning-and-scaling.md#wal-ack-timeout-sizing)) |

No write waits for the disk longer than `wal_ack_timeout_ms`, five seconds. After that the receipt says `unknown`, and not "failed":
the entry may still get there.

## Limitations

- **Limitation:** no test makes a backup as described here and restores it. Try it with your own disks before you need it
  ([before you go live](before-go-live.md)).
- **Limitation:** on macOS, a power cut can take writes that were answered as being on the disk. Use it for development only
  ([persistence](../features/persistence.md#what-it-guarantees-and-what-it-does-not)).
- **Limitation:** if the disk damages the last writes later, that looks like a crash, and they are cut in the same way. The log says
  how many ([persistence](../features/persistence.md)).
- **Limitation:** the files are not encrypted unless your program brings the cipher
  ([encryption at rest](../operations/crown-jewel.md)).

## Examples that show this

- [The index](../../examples/README.md#the-capability-matrix): `receipt_ladder` makes the same write in several ways, stops the node,
  and starts it again over a log that ends in the middle.
- `mycelium test --faults units/ --config node.toml` restarts a node of your own fleet, and gives it files it cannot read
  ([the faults](../features/test-faults.md)).

## Reference

- [Persistence](../features/persistence.md), and [every setting](../reference/configuration.md#persistence).
- [What an answer proves](../guide/18-contracts-and-receipts.md).
- [A member that goes down](../operations/cert-rotation.md): restore it, or remove it.
