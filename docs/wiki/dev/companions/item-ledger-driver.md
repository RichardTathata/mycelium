# The driver of a companion's store

↑ [companions](companions.md) · siblings: [item-ledger](item-ledger.md) · [item-ledger-roles](item-ledger-roles.md)

Code: `src/item_ledger/driver.rs` (`StoreDriver`), `wire.rs` (the messages as bytes), `role/advert.rs` (what is advertised),
`lease.rs`. Tests: `driver_tests.rs`, on real nodes over loopback. The [tuple space](tuple-space.md) and the [blackboard](blackboard.md) run on it.

## The idea

**One task owns the machine**, and everything that happens comes to it one at a time. **Callers do not go through it.** They use
the `Store`, whose one lock holds the ledger, the leases and the doors. A step of the machine runs under that lock. So a door is
shut for all callers at one moment, and the leases that go to the next primary are all there are.

What the machine says is done after the step, in its order, before it is told anything else. Three things take effect in the step
itself: the doors, a lease from another store, a new term.

## Decisions, and why

- **The machine is told of a change after the store holds it.** Told before, it lists an id that has nothing to be sent.
- **A write that lands after the doors were shut is reported all the same.** Its caller is told that it is accepted. The machine
  then takes "ended" back and makes another pass.
- **Each life of a store has a key of its own**, `cap/{node}/{ns}/{name}.{term}.store`. Under one key, what an earlier life wrote
  with a clock that was ahead would win against all that the present one writes. The new key is written before the old one is
  withdrawn. A node that starts removes what its earlier lives left, by the stamps those entries have.
- **An advertisement that cannot be read hides its node**, and is logged once. A node is not taken for something it did not say.
- **A mirror and its primary keep a direct link**, both ways. A message that is relayed may come after its time.
- **A stop is not a death.** It shuts the doors, waits for the writes under way, sends the mirrors what they lack and the leases, asks
  one of them to serve, and withdraws, all in 2 s at most. See [item-ledger-roles](item-ledger-roles.md). **The machine's role goes on
  meanwhile, so the driver itself tells the companion that the doors are shut:** a take that is parked there would wait for its whole time.
  After the withdrawal the node answers for 250 ms more, for the requests that were on their way.
- **Who may serve is judged by a name that stays**, `{name}.store`: an advertised name has the store's life in it, and no policy can name
  that. `who_serves` and the driver's look ask the same function as `resolve` does. A node always sees its own store.
- **A caller goes by the clock first, and by renewal where that finds nobody.** With one clock wrong, the store that serves may be fresh for no caller. `Caller::renewed` takes one whose stamp
  it saw change, and only once it has answered `reach`; one that does not answer, or says that it does not serve, has to write again. While somebody is fresh nothing of this runs.
- **A node that starts asks at once for the others' state.** With the failure detector on, a node asks nobody before its first health
  tick, and that waits for up to half the health interval, 5 s, so that a fleet which starts together does not storm one seed. The
  first hearing is over after 2 s. A primary that came back with an older log heard nobody in most starts, and opened with work that
  was finished. So the driver asks the bootstrap peers itself, as only nodes with a store have to.
- **The end of the task shuts the doors**, also when it panics. A store that nobody drives does not serve.

## How long nobody serves

| | what happens | nobody serves for |
|---|---|---|
| the primary **stops** (`stop`) | it hands over, and its mirror serves | no longer than a pause without a stop: a few messages |
| the primary **dies** | its advertisement lapses after three looks, and the mirror acts after two more | three to six looks: 13 to 15 s (medians of two measurements) and up to 20 s with the look of 3 s that is the default |
| the primary dies and **is back at once**, with its log | it reads the log, makes one pass over its mirrors and serves | the time to read the log and the pass |

`DriverConfig::look` moves the second one, and only that. No setting is needed for the first.

## The look

A store's own, apart from the node's health tick, and 3 s unless it is set. What it costs and what it brings, on real nodes:

| look | nobody serves after a kill: median (range), runs | a stall of 5 / 8 / 15 s moves the role, and items done twice | sent by each node, for each store |
|---|---|---|---|
| 2 s | 9.3 s (7.0 to 10.9), 10 | never / 1 of 2, 8 / 2 of 2, 14 and 8 | 2.5 KB/s |
| **3 s** | 13.0 s (9.4 to 14.6), 10; on a busier machine 15.0 s (12.1 to 19.3) | never / never / 1 of 2, 8 | 1.4 KB/s |
| 10 s | 37.7 s (31.6 to 48.2), 6 | not run / not run / never, one run | 0.5 KB/s |

- **A primary that is killed and back at once keeps the role**, at 2 s and at 3 s, in 10 runs of 10 each.
- **No stall lost an item**, and both stores were equal afterwards, in all 13 runs. 
- **A stall that moved the role has work done twice:** whatever the mirror had not heard of when it took over. That is a handful where
  little was waiting, and grows with the work under way; there is no bound. The primary that wakes finds that its look is late by more
  than an advertisement counts, and asks its mirrors before it hands anything out again, so the two no longer serve side by side for a look.
  A stall of 15 s with a backlog had 5 to 12 items handed out twice, and none after it was finished. **What the asking can cost:** a mirror
  that died during the stall holds the primary up for about 11 s, and one that advertises and does not answer for up to the fill limit, 100 s.
- **A partition is not helped by this, and cannot be.** Both sides look on time and see nobody, so both serve until they meet again. With
  one of 25 s 229 items were handed out twice, 35 of them after they had been finished on the other side.
- **Without a log a node that never comes back leaves its last key**, and those of its earlier lives that it had not removed yet: only the
  node itself removes them.
- **Of two results for one item one is dropped.** Both that had it may hand in a next hop, and callers of both were told that it is
  accepted. When the stores meet, one content stands in both, and the other is reported to the companion as a `Conflict`.
- **The traffic is the price.** Every node is told of every store, so each node sends about **1.4 KB/s for each store in the fleet**,
  idle: measured with 100 empty stores, each on two of 20 nodes, all 20 in one process over loopback. Work that is replicated comes on top.
  With hundreds of stores take a longer look.
- **What is a time stays one.** Only what counts missed advertisements goes by looks: an advertisement lapses after 3, a primary is gone
  after 2 more, a worse mirror waits 2 longer, one that gives way waits 2, and one that is not seen is told after 3. In seconds are:
  100 s to fill without progress and 300 s in all, 100 s for a primary that was never seen, 30 s between two compares, 30 s for a log
  that refuses, 120 s until a silent node counts for nothing.

Three nodes with logs, 10,000 items waiting, each stopped, down for 1 s and started again in turn, while a caller puts, takes and
finishes: 22,004 items handed out with a look of 10 s, none twice, none lost, and the longest pause was 0.5 s; with a look of 1 s
6,390 items and 0.4 s. One run each, on a machine under load, which makes such pauses by itself.

## What a restart costs

The pass, by the time that a message and its answer take (one or two runs each, a log and one mirror, items of 200 bytes):

| items | at 1 ms | at 50 ms |
|---|---|---|
| 100,000 | 0.1 s | 1.5 s |
| 1,000,000 | 0.8 s | 13.5 s |

**Reading the log** of a million such items, 244 MB, is 0.4 s of computing. With the file in the system's cache, as after a restart of
the process, it took 0.6 s; after other files had pushed it out, as after a restart of the machine, 7 to 10 s on the disk used here.
That is the disk's speed, and grows with the log.

## What is slow, and what is not

A step does not grow with the store: with a million items and four mirrors a look takes 0.8 µs of computing, the status 0.1 µs, and the
advertisement 1.5 µs (medians), and with a thousand items no less. A pass does, and reading the log.

## A disk that is full

A write that does not fit fails, is taken back, and its caller is told. The log then says that it does not accept, until a write as
large as the largest that failed fits again; the upkeep tries that about every second. Smaller writes may still fit and change
nothing about it. After 30 s the role goes to a mirror that holds everything and accepts. A mirror that has not tried does not know
that its own disk is full, so the role may move once more than it helps, and not to and fro.

## Limits

- One node runs one store of a name. A second driver of it is refused by name.
- **Two processes must not run under one node id.** For every other node they are two lives of one, and neither sees the other. Without
  logs both serve, their mirror goes from one to the other, and nothing comes to rest: work that was accepted is lost. Nothing
  detects it. With a log in one folder the second does not start.
- What a caller was told is accepted is not on a disk yet: the log is synced about every second.
- With a look of 1 s or less, a primary that restarts may lose the role to its mirror.
- **A mirror that joins for the first time may start to copy a look later:** it follows a primary once it has seen its advertisement.
- The rolling restarts were measured with callers in the same process. Callers over the network are not covered.
- With a bootstrap peer that does not answer, a node that starts hears the others up to 5 s later, and a primary with an older log may
  open before.
- A member can send whatever it likes: the doc of `Act` lists what follows.

## How it is tested

Each node of a test has a runtime of its own, so it can be killed: its sockets close, and nobody is told. **Blocking a worker
thread to make a node hang does not work:** tasks that wait in that thread's own queue are stranded with it, and unrelated parts
of the node stop. A test asks the driver to stop answering instead.
