---
theme: develop
---

# Share out work

```mermaid
flowchart TB
  accTitle: Three ways for work to find a worker
  accDescr: In a queue, the next free worker takes the next item. On a board, a worker takes what fits it. With offers, workers say what they can do and one is chosen. In none of them does somebody hand out the work.
  W["work"] --> Q["a queue:<br/>who is free takes the next"]
  W --> B["a board:<br/>who fits takes it"]
  W --> O["offers:<br/>who says so, and is chosen"]
```

## What it is

There is work, and there are several who could do it. In many systems a program in the middle decides who gets what. It has to know who is free, and what it knows is always a little old. Here the
workers take the work themselves. There are three ways to do that, each a small library of its own on top of Mycelium.

| | The worker | Library |
|---|---|---|
| a queue | takes the next item when it is free | `mycelium-tuple-space` |
| a board | takes an item that fits it | `mycelium-blackboard` |
| offers | says what it can do and on what terms, and one is chosen | `mycelium-commitment` |

## Why it matters

On Mondays the Food-Rescue Co-op gets sixty crates, and on Tuesdays four. Whoever plans the sorters in advance has too many of them or too few. If the sorters take the crates, three more on a Monday are three more
hands, and nobody has to be told.

## When to use it, and when not

Ask who knows best who should do it:

- **Anybody will do:** a queue.
- **It depends on what the work is:** a board.
- **Only the workers know,** for example who is near, or has room in the van: offers. They cost a deadline, and a round of messages.
- **Exactly one may do it, for a while:** that is a lock or a leader ([agreement](agreeing.md)).
- **It is a question, and you wait for the answer:** [a call](service-calls.md).
- **Two nodes that always send to each other:** [a mailbox](events-and-scopes.md#when-it-must-not-be-lost).

## How

### A queue with stages

Work goes through stages, and each stage is a lane with a name. Somebody puts it in:

<!-- snippet: mycelium-tuple-space/examples/redistribution.rs#put -->
```rust title="mycelium-tuple-space/examples/redistribution.rs"
for i in 0..DONATIONS {
    ts.put("intake", Bytes::from(format!("donation-{i}"))).await.unwrap();
}
```

A worker takes one item, works, and passes it to the next lane:

<!-- snippet: mycelium-tuple-space/examples/redistribution.rs#take -->
```rust title="mycelium-tuple-space/examples/redistribution.rs"
match ts2.take(from, poll).await {
    Ok((id, payload)) => {
        // ... inspect / weigh / label the produce ...
        // Atomic advance: ack `id` on `from` AND enqueue on `to`.
        ts2.complete(id, to.unwrap(), payload).await.unwrap();
        mine += 1;
        empties = 0;
    }
    Err(_) => empties += 1, // Timeout: nothing queued right now
}
```

- `complete` does two things as one: the item leaves this stage and is in the next. At the last stage, call `ack`. **Write down the result first, and call `ack` after that.**
- A worker that stops has not called either. After a while (`worker_timeout_secs`, five minutes) the item is there again for another one. Set this to two or three times what the slowest step takes.
- A worker can look at all lanes with `depth` and take from the longest. Then the workers move to where work piles up, and nobody sends them.
- If several parts belong together, put them in with `put_keyed` and the same key, and fetch them with `take_by_key`.
- When a lane is full, `put` says `Backpressure` and how long to wait ([let a full queue say no](../operate/stability-and-control.md#let-a-full-queue-say-no)).

The lane is chosen by its name. The queue never looks into the item.

### A board

Everybody can read what is on the board. To take something, a worker says what it is looking for:

<!-- snippet: mycelium-blackboard/examples/microgrid.rs#post -->
```rust title="mycelium-blackboard/examples/microgrid.rs"
// ── The inverter posts finite surplus facts (gossiped to all readers). ──
for i in 0..SURPLUS_FACTS {
    let attrs = BTreeMap::from([
        ("kind".to_string(), "surplus".to_string()),
        ("feeder".to_string(), "4".to_string()),
        ("kwh".to_string(), format!("{:.1}", 1.0 + i as f64 * 0.3)),
    ]);
    bb.post(attrs, Bytes::from(format!("surplus-{i}"))).await.unwrap();
}
println!("inverter: posted {SURPLUS_FACTS} surplus facts on feeder 4");
```

`read(&looking_for)` shows all that match, and changes nothing. `claim(&looking_for)` takes one, and nobody else gets it meanwhile. When the work is done, `ack`; if you cannot do it after all, `release`. A claim that
nobody finishes comes back after five minutes.

**Nothing on a board gets old by itself.** What nobody takes stays there. Set `high_watermark`, so that a board that nobody empties says no at some point.

### Offers

Somebody announces what is needed, and until when offers are taken. Others offer. After the deadline one is chosen, by a rule that everybody can check:

<!-- snippet: mycelium-commitment/examples/redistribution_cn.rs#announce -->
```rust title="mycelium-commitment/examples/redistribution_cn.rs"
// Signed, and kept: every record that follows answers one of these texts.
let announced: Vec<_> = pickups.iter().enumerate().map(|(i, p)| {
    let terms = format!("{} crates from donor {i}", 1 + i % 3);
    hub.announce_signed(p, terms, "delivered to the pantry before close", t0 + WINDOW_MS, Some(&hub_key), t0).expect("announced")
}).collect();
```

<!-- snippet: mycelium-commitment/examples/redistribution_cn.rs#offer -->
```rust title="mycelium-commitment/examples/redistribution_cn.rs"
for (d, driver) in drivers.iter().enumerate() {
    for (i, announcement) in announced.iter().enumerate() {
        if i == 0 || i % drivers.len() == d {
            driver
                .offer_signed(announcement, format!("{} km", 2 + (i + d) % 5), Some(&driver_keys[d]), now_ms())
                .expect("announced");
            offers += 1;
        }
    }
}
```

<!-- snippet: mycelium-commitment/examples/redistribution_cn.rs#award -->
```rust title="mycelium-commitment/examples/redistribution_cn.rs"
let awarded = hub.award(p, AwardRule::LowestParticipant, now_ms()).await.expect("every pickup had an offer");
assert_eq!(awarded.receipt.application, LocalApplication::Applied, "the award is a receipt, not a hopeful write");
assert_eq!(awarded.receipt.operation_id.as_str(), format!("cn/{p}/award"));
```

Nobody gets an order here. An award only accepts what somebody has offered. Afterwards the one who did it says how it went, and others can say whether they agree.

Any member can write anything into the shared state, also an offer in somebody else's name. So for anything that matters:

- let everybody sign, and use the calls with `_verified` in their name, which check the signatures;
- **if the work must not be given to two,** use `commit_award_linearizable_verified`. It takes a vote;
- keep the announcement, the close and the award in your own program. After a restart, put them back with `announce_again`, `reassert_close` and `award_again`.

[The example](../examples/redistribution-cn.md) goes through all of it.

### Keep it when a node goes

A queue or a board lives on one node, its primary. Others can keep a copy, and one of them takes over. Give the role `Auto` to three nodes, and they settle it between them.

| What happens | What you notice |
|---|---|
| the primary is stopped in order | less than a second, and another one serves |
| the primary dies | about 13 seconds, on a busy machine up to 20. A `put` or `complete` waits for the next one. A `take` waits only as long as you told it, and `depth` not at all |
| the network was cut, and there were two | they become one again. Nothing that was finished comes back |

Set `persist` with a `wal_path` too, a folder for this alone. A copy and a disk protect from different things.

- **An item can be given out twice:** after a change of the primary, or when a worker was too slow. So give its id to the place where the work takes effect, and let that place refuse the second one
  ([do something outside, once](what-an-answer-means.md#do-something-outside-once)).
- **"Accepted" says that the primary has it,** and its disk if it has one. The copies get it a moment later. For work that must never be lost, let the one who put it in keep it until the work is done.
- A space that starts for the first time among others looks for an existing one, up to 20 seconds. If you know that it is new, set `start_empty`. Do not leave that set.

<!-- a store whose clock is ahead: the one rule of a721eab342db12bd2 goes here, when its branch is in -->

### See that not one node does everything

If each node runs each of these, one node can end up as the primary of all of them. Nothing is broken, and nobody notices until this node goes. `role_concentration_pct` on `/stats` shows it
([one node does everything](../operate/diagnosing.md#one-node-does-everything)).

## Limitations

- **Limitation:** nothing here does work exactly once. That is up to the place where it takes effect ([destination commit](../features/destination-commit.md)).
- **Limitation:** after a cut network, two workers can both have been told that their result counts. One of the two is then dropped, and the node logs it ([the tuple space](../features/tuple-space.md)).
- **Limitation:** the rule that chooses among offers is the same for everybody, and not fair: it takes the lowest name ([the contract net](../features/contract-net.md)).
- **Limitation:** who may serve a queue is up to you to say. Otherwise any member can offer to ([say who may provide a service](../secure/records-you-can-trust.md#say-who-may-provide-a-service)).

## Examples that show this

- [Share out six food pickups](../examples/redistribution-cn.md): offers, an award, and a second award that is refused.
- [A microgrid with nobody in charge](../examples/microgrid.md): a board, and two batteries that want the same surplus.
- [See one node end up with every job](../examples/coordinator-by-accretion.md): how it comes about, and how it is spread.
- [`fluid_pipeline`](../../examples/fluid_pipeline/README.md): ten workers in Python, and four stages. They move to the slowest one.

## Reference

- [The tuple space](../features/tuple-space.md), [the blackboard](../features/blackboard.md), [the contract net](../features/contract-net.md), [the mailbox](../features/mailbox.md).
- [How to run them](../operations/companions.md): settings, rights, numbers to watch.
