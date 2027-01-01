---
theme: develop
---

# Know what an answer means

```mermaid
flowchart LR
  accTitle: Ask for as much certainty as you need
  accDescr: A plain write says only that it was handed on. With a receipt you learn what happened at this node. You can ask for the disk of this node, or for the disks of others. Only the destination can say that something was done. Silence is never a no.
  W["set"] -->|"handed on"| R["set_with_receipt"]
  R -->|"what this node knows"| D["set_requiring_sync"]
  D -->|"on this disk, or refused"| P["set_with_replica_sync"]
  P -->|"on whose disks"| E["an effect at<br/>its destination"]
```

## What it is

Every call that changes something gives you an answer, and answers differ in what they promise. This page helps you to choose the call whose answer is good enough for what you do
next, and to do the right thing when no answer comes.

## Why it matters

The pantry wrote "eleven crates promised to the school" and got `true`. Then the power went out. The `true` was honest: the write had been handed on to the other nodes. That it was on a
disk, nobody had asked, and nobody had said.

## When to use it, and when not

- **Use this page** before you act on the strength of a write: promise something, pay, throw something away.
- **For ordinary facts** that are soon written again, plain `set` is enough ([share state](sharing-state.md)).
- **To judge somebody else's "ok",** read [what an "ok" proves](../audit/what-an-ack-proves.md).

## How

### Choose the call

| You need to know | Call | Cost |
|---|---|---|
| nothing | `set` | none |
| how far the write came at this node | `set_with_receipt` | waits for the node's own log |
| that it is on this node's disk | `set_requiring_sync` | waits for the disk, about a millisecond on an SSD |
| which other nodes have it on their disk | `set_with_replica_sync` | waits for their answers, as long as you say |
| that one value was decided by several | [an agreement](agreeing.md) | a round of votes |
| that something outside was done once | [an effect at its destination](#do-something-outside-once) | a transaction there |

This one is on the disk, or it is refused and was sent to nobody:

<!-- snippet: examples/receipt_ladder.rs#on-disk -->
```rust title="examples/receipt_ladder.rs"
let op = OperationId::new("ladder/ondisk");
let receipt = keeper
    .kv()
    .set_requiring_sync(&op, "ladder/ondisk", bytes::Bytes::from_static(b"ondisk"))
    .await
    .expect("the node can sync, so the contract is honoured");
```

This one asks the others:

<!-- snippet: examples/receipt_ladder.rs#replicas -->
```rust title="examples/receipt_ladder.rs"
let receipt = keeper
    .set_with_replica_sync("ladder/replicated", bytes::Bytes::from_static(b"replicated"), Duration::from_secs(3))
    .await
    .expect("the local write succeeds");
show(&receipt);
for n in &receipt.replica_sync.persisted_by {
    note(format!("  holds it : {n}"));
}
```

`receipt.replica_sync.missing` names those that have not shown that they have it. Treat them as "unknown" and not as "no".

### Give the thing you do a name

An operation has an id, `OperationId`. You choose it, and it stays the same when you try again. Take it from the thing itself: `"pickup-2027-01-04-school"`. `OperationId::generate` makes one for you. It is different each time,
so keep it if you may want to try again later.

**The id is for the place where the work takes effect.** That place remembers the ids, recognises a repeat, and refuses the same id with another content as a `Conflict`.

**The shared state does not remember ids.** If you call `set_with_receipt` twice with one id, these are two writes. To write the same thing again, hand over what you got the first time, as the next section says. Only then is another content
noticed, as a `Conflict`.

### When no answer comes

**A timeout is not a no.** The work may have been done, and only the answer was lost. So there are two questions, and no third one:

- **Does a repeat do no harm?** Then repeat it: an effect with the same id, a write as below.
- **Would it do harm?** Then ask first. Read the value, or ask the one who should have done it.

Repeat a write with `retry_with_receipt`, and give it the receipt you have. Do not simply call `set_with_receipt` again: that is a new write with a new time, and could win over something that
somebody else wrote in between.

If your own program may stop in the middle, prepare the write first:

1. `kv.prepare_write(&op, key, value)` gives you a small record. Nothing is sent yet.
2. Keep this record where your program will find it after a start.
3. `kv.commit_prepared(&prepared, value)` does the write. After a restart, call it again with the same record.

### Wait long enough

A node waits up to five seconds for its disk, and two for room in its queues. **A client that gives up sooner takes a slow disk for a lost request.** The client for Python waits 15 seconds, and
the one for TypeScript 30. Leave that as it is, or go not below ten.

### Do something outside, once

No message system can promise that something happens exactly once. It can only be done by the place where it happens: if that place remembers the id together with the change, a second try changes
nothing.

| The destination | Use |
|---|---|
| a database of yours | `mycelium-effects`: the change and the id go into one transaction. A repeat is answered `Replayed` |
| a service that takes an id for repeats, as many payment services do | [the side-effect contract](../features/side-effects.md), and say that it is idempotent |
| a service where you can undo | the same, and name the action that undoes it |
| a service that can do neither | the same, and say so. Then an unknown outcome stays an open question for a person, and is never tried blindly |

**Say which of these it is before the first call.** Afterwards, with a lost answer on your hands, is the wrong moment to think about it.

### Over HTTP, in Python and TypeScript

A write answers with `local_durability`, one of `on_disk`, `buffered`, `not_configured`, `failed` and `unknown`
([what each one means](../audit/what-an-ack-proves.md#read-the-state-of-the-disk)). Compare these words and not the text beside them: the words stay the same.

## Limitations

- **Limitation:** "on this disk" depends on the disk telling the truth ([persistence](../features/persistence.md#what-it-guarantees-and-what-it-does-not)).
- **Limitation:** a write that was refused because the disk failed can still show up after a restart, if a part of it had been written
  ([durability receipts](../features/durability-receipts.md)).
- **Limitation:** a receipt tells you about one write. Two writes are not one step: another node can see the first without the second
  ([shared state](../features/gossip-kv.md)).

## Examples that show this

- [The index](../../examples/README.md#the-capability-matrix): `receipt_ladder` makes the same write in several ways, and then takes a node away. `destination_commit` does one thing at a database
  once, and tries it again.
- [Keep one list with three fridges](../examples/fridge-board.md): what is there after the power was off.

## Reference

- [Durability receipts](../features/durability-receipts.md), [destination commit](../features/destination-commit.md), [side effects](../features/side-effects.md),
  [when an answer was lost](../features/selective-recovery.md).
- [Every error, and whether it was done](building-on-it.md#read-an-error).
- [Why it is made like this](../design/contracts-receipts.md).
