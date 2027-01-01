---
theme: audit
---

# Show how a right ended

```mermaid
flowchart TB
  accTitle: A right can end in four ways, and each leaves other traces
  accDescr: A right ends because its time is over, because its issuer takes it back, because a new round begins, or because the one who asked cancels the call. The next call under it is refused, and work that is running is stopped.
  T["its time is over"] --> E(["the right has ended"])
  W["its issuer takes it back"] --> E
  N["a new round begins"] --> E
  C["the caller cancels"] --> E
  E --> R["the next call is refused,<br/>and that is recorded"]
  E --> S["running work is stopped,<br/>and the node can say when"]
```

## What it is

A [mandate](../features/mandates.md) is a right for a time: this holder, these operations, on this resource. It can run out, be taken
back, or be replaced. Afterwards somebody may ask: did it still count when this was done? And if not, who ended it? This page says where
each answer stands, and what you have to write down yourself.

## Why it matters

Dana's right to open the cold store ended at four o'clock. At ten past four the door was opened. Was the right over because the shift was,
or because the office took it back, after something had happened? The first is a matter of the timetable. The second is a question to a
person.

## When to use it, and when not

- **Use it** when work was done near the end of a right, or after it.
- **Use it before that,** to decide what your office should write down when it gives and takes rights.
- **Not** to set up mandates: [mandates](../features/mandates.md).

## How

### Tell the endings apart

| It ended because | Where that stands | What the next call gets |
|---|---|---|
| its time was over | in the right itself: `valid_until_ms` | `deny`: *outside the mandate's window* |
| a new round began | on the disk of the node that guards the resource, if it keeps its rounds there (`DurableEpochs`) | `deny`: *mandate superseded*, with both rounds |
| the issuer took it back | in the signed list that the issuer sends out, the checkpoint | `indeterminate`: authority could not be established |
| the one who asked cancelled the call | in the gateway's own journal, and in a signed record about this call | the call ends, and says so to the one who asked |

The first three stand in the [evidence journal](decisions-and-evidence.md) with the reason in words. The record also holds the hash of the
right, in `mandate_digest`. With it you find the right itself, and the issuer's list.

### Find out who ended it

The issuer's list is signed by the issuer, for example an office. It holds the ids of the rights that were taken back. It names no person and
no reason.

**So let the office write that down.** When your program signs such a list, seal a record in [the audit log](the-audit-trail.md) in the same
step: which right, who decided, and why in a word or two. The library does not do this by itself.

### Show that running work was stopped

To refuse the next call is one thing. Work that had begun is another. The node that does the work keeps three times for each stop: when it
was asked for, when the work heard it, and when it was confirmed to be over.

<!-- snippet: examples/authority_drain.rs#measure -->
```rust title="examples/authority_drain.rs"
let begun = cold.watches.lock().unwrap().clone();
let stops = cold.authority.stop_records();
let report = drain_report(ended_at, &begun, &stops);
let promise = StopContract {
    continuation: Continuation::ReauthorizeAt { interval_ms: cold.authority.sweep_interval_ms() },
    cancellation_latency_ms: Some(50), // ours to say: how long this work needs to notice
    confirmation_latency_ms: Some(50), // and to be gone
};
let DrainBound::Bounded(bound) = promise.drain_bound(ClockModel { skew_ms: SKEW_MS }, 0) else {
    panic!("work that can be stopped has a bound");
};
```

An entry without the third time means **not confirmed**. It does not mean "stopped". Never report it as that.

These times are in the node's memory, and are gone after a restart. If you will have to show them, write them into the audit log too, once the
stop is over. [The example](../examples/authority-drain.md) does the whole thing and compares the time with what was to be expected.

### Show that a right does not come back

A restart must not bring an old right to life again. With `DurableEpochs`, the node writes each new round to its disk before it counts.
Without it, the node goes back to the round in its configuration. `GET /gateway/guarantees` tells you which of the two it is, under
`authz.durable_epochs`.

If a backup is put back, this file must be at least as new as the last round ([back up](../operate/persistence-and-recovery.md#back-up)).

### When a write was refused because somebody else holds the office now

For a wiki with an appointed curator, the error is `MandateRevoked`, with what was expected and what was found. **It is not a conflict.** A
program that treats it as one reads again, tries again, and is refused for ever. If a curator's writes stop, look for a new appointment first
([a curator hands over](../examples/curator-handover.md)).

A successor can also wait for a while with `eligibility unknown`. This is no refusal. It says that the history of the office could not be read
here. `not eligible` is the refusal, and names the rule.

## Limitations

- **Limitation:** the library keeps no list of the rights that an office has given. Keep each one where your office keeps its papers
  ([mandates](../features/mandates.md)).
- **Limitation:** a node that is cut off does not hear that a right was taken back. It stops trusting any right of that issuer when the last
  list is too old. Until then, it can permit calls that the office no longer wants
  ([mandates](../features/mandates.md#what-it-guarantees-and-what-it-does-not)).
- **Limitation:** what the work had already done stays done ([side effects](../features/side-effects.md)).

## Examples that show this

- [A right ends while work runs under it](../examples/authority-drain.md): taken back, replaced, restarted and cancelled.
- [A curator hands over](../examples/curator-handover.md): the write of the former curator is refused.

## Reference

- [Mandates and authority drain](../features/mandates.md), [grants for one call](../features/grants.md).
- [The design record](../design/authority-at-execution.md): what the two times mean.
