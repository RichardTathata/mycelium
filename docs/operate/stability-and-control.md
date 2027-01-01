---
theme: operate
---

# Keep the fleet from overreacting

```mermaid
flowchart LR
  accTitle: Before a node acts for the fleet, it asks whether it sees enough
  accDescr: A node sees that something should change. If its view of the fleet is old or small, it waits with changes that can wait, and still does what cannot wait, such as shedding its own load or filling an empty group.
  S["something<br/>should change"] --> Q{"is my view<br/>good enough?"}
  Q -->|"yes"| ACT["act"]
  Q -->|"no, and it can wait"| HOLD["wait"]
  Q -->|"no, but it cannot wait"| ACT
```

## What it is

Parts of a node act for the fleet without being asked: they join or leave groups, change a setting, install or remove a
component, mark the node as busy. These parts are called [governors](../guide/00-concepts.md#governor). A control profile
says how careful they are. Queues and boards have a limit of their own, past which they turn work away.

## Why it matters

The line to one building in Riverside is cut. A node there hears nobody and concludes that it has to do everything. Or it
sees ten helpers that left an hour ago, believes that there are too many, and leaves as well. Each step makes sense for what
the node sees, and is wrong for the fleet.

## When to use it, and when not

- **Use it** when you run groups with a wished size, stems with limits, or automatic tuning, in a network that has
  interruptions.
- **Not** as a limit that nobody can pass. Only the highest step gives one, and only for installs that have rights.
- **Not** to decide who may do something. That is
  [authority](../guide/20-authorising-actions.md).

## How

### The four steps

| Profile | What happens |
|---|---|
| `legacy` | the node starts with this. The governors act as if their view were good |
| `observe` | the same, and the node counts each time it would have waited |
| `enforce-local` | the node waits. It also leaves some time between two changes of a setting, and before it says that it is free again |
| `enforce-allocated` | the same, and a stem installs only what it holds a right for: a number of installs that you gave it beforehand |

What waits when the view is poor, and what does not:

| Waits | Does not wait |
|---|---|
| adding members on a guess | shedding its own load: it knows that first-hand |
| leaving because there seem to be too many | joining a group that has nobody, or too few. One too many costs less than none |

A view is poor if the node has heard from too few others, or not recently enough. A node that hears nobody has a poor view,
not a fresh one. Two settings say what is enough:
[`control_min_peers_heard`](../reference/configuration.md#control_min_peers_heard) and
[`control_max_staleness_ms`](../reference/configuration.md#control_max_staleness_ms).

### Go up one step at a time

1. Put the counters on a screen first: `GET /gateway/govern` shows them under `control`.
2. Go to `observe`, and stay there through your longest cycle, such as a week with its weekend. Over HTTP it is
   `POST /gateway/govern/profile` with `{"profile":"observe"}`. It changes this node only, and lasts until the node restarts.
   **After a restart the node is back at `legacy`, and says nothing about it.** Set the profile each time a node starts.
3. Read `would_hold`. If it rises all the time, either the network is that bad, or your two limits are too strict. Loosen them
   because of what you saw, not by feeling.
4. Go to `enforce-local`. The same counters now count what did wait.
5. Go to `enforce-allocated` only where you have given rights to the stems. A stem without a right installs nothing
   ([the rights ledger](../features/adaptive-stability.md#the-rights-ledger)).

In your program:

<!-- snippet: tests/operate_pages.rs#observe -->
```rust title="tests/operate_pages.rs"
agent.set_control_profile(Profile::Observe);      // act as before, and count what would have waited
let would_have_waited = agent.control_would_hold_count();
```

To go back, set a lower step. Nothing is deleted, and rights that were given stay valid.

### Let a full queue say no

A queue or a board can refuse new work when it is full. This is better than taking work that nobody will do in time.

| | Limit | What the sender gets | Where to read it |
|---|---|---|---|
| The tuple space | `high_watermark`, 500 for each stage | `Backpressure`, with a time after which to try again | `admission(stage)` on the primary |
| The blackboard | `high_watermark`, none unless you set it | `Backpressure` | `stats()` on the primary |

If the number of refusals rises and the work done does too, add workers. If only the refusals rise, the sender does not
listen: it should wait as it is told.

## Limitations

- **Limitation:** `enforce-local` is a promise of each node about itself, not a limit for the fleet
  ([adaptive stability](../features/adaptive-stability.md#what-it-guarantees-and-what-it-does-not)).
- **Limitation:** rights are counted on one node, not across the fleet, and in units of work, not in money
  ([adaptive stability](../features/adaptive-stability.md#what-it-guarantees-and-what-it-does-not)).
- **Limitation:** several governors that are each steady could still swing together. This is not shown
  ([what is proven: combined feedback](../operations/what-is-proven.md#combined-feedback-oscillation)).
- **Limitation:** many senders at the same moment can push a board a little above its limit, and no sender has priority over
  another ([the blackboard](../features/blackboard.md)).

## Examples that show this

- <a id="control-envelope"></a>[`control_envelope_viz`](../../examples/README.md#the-capability-matrix): the same events with
  `observe` and with waiting, side by side in your browser. Run `cargo run --example control_envelope_viz`.
- <a id="admission"></a>[`admission`](../../mycelium-tuple-space/examples/admission.rs): a burst of work meets a full queue.
  The rest is refused and counted, and later work is taken again. Run
  `cargo run -p mycelium-tuple-space --example admission`.

## Reference

- [Adaptive stability](../features/adaptive-stability.md): the rules, the counters and the rights ledger.
- [Opacity](../features/opacity.md): how a node says that it is busy.
- [Four things called "profile"](../guide/00-concepts.md#profile-meanings): this one has nothing to do with
  `secure-single-domain`.
