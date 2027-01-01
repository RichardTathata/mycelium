---
theme: audit
---

# What an "ok" proves

```mermaid
flowchart LR
  accTitle: Four things an answer can prove, each apart
  accDescr: A write can be taken by the node, be on the node's disk, be on the disks of other nodes, or be done at its destination. Each is a statement of its own, and none follows from another.
  A["taken<br/>by this node"] -.-> B["on this<br/>node's disk"] -.-> C["on other<br/>nodes' disks"] -.-> D["done at<br/>its destination"]
```

## What it is

When a program writes something, it can ask for a receipt. The receipt says how far the write had come, and claims nothing beyond
that. There are four steps, and **no step follows from another one.** A write can be on three disks and still have moved no money.

| Step | It proves | It does not prove |
|---|---|---|
| `LocalApplication` | this node has taken the write into its memory | that it is still there after a restart |
| `LocalDurability` | what is known of this node's disk | that any other node has it |
| `ReplicaSync` | which other nodes have said that it is on their disks | anything about those that did not answer |
| `DestinationCommit` | the destination has done the thing, once | |

## Why it matters

The ledger of the bike workshop says "paid, ok". The supplier says that nothing has arrived. Both can be right: the "ok" came from the
node that took the order, and the order was lost with its disk. Whoever checks such a case has to ask **whose** "ok" it was, and about
what.

## When to use it, and when not

- **Use this page** to judge a claim that something was stored or done.
- **If you write the program,** read the same thing from the other side in
  [contracts and receipts](../guide/18-contracts-and-receipts.md).
- **Not** for who was allowed to do it: that is in [the decisions](decisions-and-evidence.md).

## How

### Read the state of the disk

Over HTTP and in the SDKs, a receipt has the field `local_durability`, with one of five words:

| It says | Meaning | If the power went out right then |
|---|---|---|
| `on_disk` | forced to the disk, and the disk said yes | it is there |
| `buffered` | the operating system has it, the disk perhaps not | it may be gone. It survives if only the program crashed |
| `not_configured` | this node keeps nothing on a disk | gone here, unless other nodes have it |
| `failed` | the disk did not take it, or the node could not write to its log at all | unknown: a part may have been written, and can come back at a restart |
| `unknown` | the disk had not answered in time | unknown: it may have been written after that |

**`failed` and `unknown` do not say that nothing was stored.** They say that nobody can promise it was.

A write without a receipt answers only `true` or `false`. `true` means that it was handed on to the other nodes, and nothing else. For a
check it is worth nothing.

### Read the answer of other nodes

`ReplicaSync` has two lists: `persisted_by` and `missing`. A node in `missing` has not shown that the record is on its disk. Perhaps it did not
answer in time, and has it all the same. Perhaps it said that it has not got it, or that it keeps nothing on a disk. The list does not say which.

### Read silence

No call in this library ever answers "nothing happened" when it does not know. A receipt says `DeliveryUnknown`, and names how far it had come. A call to
another node says `Timeout`, and means the same.
So in a report, a lost answer is **not** a failed action. To find out, the program asks again: a destination with the same operation id, the shared state with the receipt it got.

### Look for the operation id

Each operation has an id that its caller chose, and keeps it when it is tried again. So two records with one id are two attempts at
**one** thing, as its caller says. The destination holds the caller to it: the same id with another content is refused there as a
conflict. The shared state does not.

The id is a name, and no proof of who asked. Who asked is in the [decision](decisions-and-evidence.md), from the checked
identity of the caller.

### Know who can say "done"

Only the destination can. If it is a database of yours, `mycelium-effects` writes the change and the id in one transaction, and a
second attempt is answered `Replayed` and changes nothing.

If it is somebody else's service, there is no such transaction. Then a program declares before the call what may be done if the answer
is lost: ask, and try once more; take it back with a second action; or keep the question open. Each of these is on the record, and an
open question stays visible as `unresolved` ([side effects](../features/side-effects.md)).

### What to ask for

| The claim | Ask for |
|---|---|
| "We stored it" | the receipt, and its `local_durability` |
| "It survives the loss of a machine" | the names in `persisted_by` |
| "It was paid" | what the destination says, under this operation id |
| "It did not go through" | on what this rests. Silence is not enough |
| "It was allowed" | the [decision](decisions-and-evidence.md) |

## Limitations

- **Limitation:** a disk can say yes and lose the data. No receipt can know that
  ([persistence](../features/persistence.md#what-it-guarantees-and-what-it-does-not)).
- **Limitation:** a receipt goes to the one who asked, and the library does not keep it. What should be shown later, your program has to
  keep ([durability receipts](../features/durability-receipts.md)).
- **Limitation:** `Replayed` is as good as the ids. Whoever gives two different things the same id and the same content gets one of them
  done ([destination commit](../features/destination-commit.md)).

## Examples that show this

- [The index](../../examples/README.md#the-capability-matrix): `receipt_ladder` makes one write in several ways and prints what each
  receipt claims, also after another node has gone. `destination_commit` shows the last step.
- [Six food pickups](../examples/redistribution-cn.md): a promise, its work, and the one who signs it off.

## Reference

- [Durability receipts](../features/durability-receipts.md), [destination commit](../features/destination-commit.md),
  [side effects](../features/side-effects.md).
- [Keep state on disk](../operate/persistence-and-recovery.md): what decides which word you get.
